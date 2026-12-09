// Kernels of the iterative detail stages of the resident look chain (look_detail_gpu.rs): removing lens blur
// (`lens_deblur::apply`), the halo-free sharpening at full size (`detail_sharpen::halo_free`) and the removal of colour
// fringes (`defringe::apply`). Each iteration is one or two dispatches on resident buffers (ping-pong between two
// buffers); every kernel follows its processor reference step by step.

// ------------------------------------------------------------------ shared: neighbourhood range (`detail_sharpen::min_max`)

// Minimum and maximum over ±r along the row (window cut at the image edge). f0 → f1 (min), f2 (max).
// Parameters: 0 width, 1 height, 2 r.
@compute @workgroup_size(64, 4)
fn dt_minmax_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let r = min(pu(2u), 4096u);
    let x0 = select(g.x - r, 0u, g.x < r);
    let x1 = min(g.x + r, w - 1u);
    let row = g.y * w;
    var lo = f0[row + x0];
    var hi = lo;
    for (var x = x0 + 1u; x <= x1; x = x + 1u) {
        let v = f0[row + x];
        lo = min(lo, v);
        hi = max(hi, v);
    }
    f1[row + g.x] = lo;
    f2[row + g.x] = hi;
}

// The vertical pass of `dt_minmax_h`: f1 → f3 (min), f2 → f4 (max).
@compute @workgroup_size(64, 4)
fn dt_minmax_v(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let r = min(pu(2u), 4096u);
    let y0 = select(g.y - r, 0u, g.y < r);
    let y1 = min(g.y + r, h - 1u);
    var lo = f1[y0 * w + g.x];
    var hi = f2[y0 * w + g.x];
    for (var y = y0 + 1u; y <= y1; y = y + 1u) {
        lo = min(lo, f1[y * w + g.x]);
        hi = max(hi, f2[y * w + g.x]);
    }
    f3[g.y * w + g.x] = lo;
    f4[g.y * w + g.x] = hi;
}

// Gradient magnitude of f0 at (x, y) with clamped neighbours (the conductance of both iterations).
fn grad2(w: u32, h: u32, x: u32, y: u32) -> f32 {
    let gx = f0[y * w + min(x + 1u, w - 1u)] - f0[y * w + select(x - 1u, 0u, x == 0u)];
    let gy = f0[min(y + 1u, h - 1u) * w + x] - f0[select(y - 1u, 0u, y == 0u) * w + x];
    return gx * gx + gy * gy;
}

// ------------------------------------------------------------------ removing lens blur (`lens_deblur::apply`)

// Statistics of the photo for the deblurring, read back once (a few hundred kB, not the image):
// gradient magnitudes at every `step`-th pixel (`detail_sharpen::gradient_scale`) → f1.
// Parameters: 0 width, 1 height, 2 step, 3 samples.
@compute @workgroup_size(256)
fn db_grad_samples(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    if k >= pu(3u) {
        return;
    }
    let w = pu(0u);
    let i = k * pu(2u);
    f1[k] = sqrt(grad2(w, pu(1u), i % w, i / w));
}

// Mean and residual variance of 16 × 16 blocks (`lift::noise_model`: residual against the 3 × 3 mean cut at the image
// edge, × 9/8) → f2 (mean, variance per block, blocks row by row). Parameters: 0 width, 1 height, 2 blocks per row,
// 3 blocks.
@compute @workgroup_size(256)
fn db_blocks(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    if k >= pu(3u) {
        return;
    }
    let w = pu(0u);
    let h = pu(1u);
    let bx = (k % pu(2u)) * 16u;
    let by = (k / pu(2u)) * 16u;
    var s = 0.0;
    var s2 = 0.0;
    var sm = 0.0;
    for (var yy = by; yy < by + 16u; yy = yy + 1u) {
        let ya = select(yy - 1u, 0u, yy == 0u);
        let yb = min(yy + 1u, h - 1u);
        for (var xx = bx; xx < bx + 16u; xx = xx + 1u) {
            let xa = select(xx - 1u, 0u, xx == 0u);
            let xb = min(xx + 1u, w - 1u);
            var m = 0.0;
            for (var y = ya; y <= yb; y = y + 1u) {
                var row = 0.0;
                for (var x = xa; x <= xb; x = x + 1u) {
                    row = row + f0[y * w + x];
                }
                m = m + row / f32(xb - xa + 1u);
            }
            m = m / f32(yb - ya + 1u);
            let v = f0[yy * w + xx];
            let d = v - m;
            s = s + d;
            s2 = s2 + d * d;
            sm = sm + v;
        }
    }
    let n = 256.0;
    f2[2u * k] = sm / n;
    f2[2u * k + 1u] = (s2 / n - (s / n) * (s / n)) * 9.0 / 8.0;
}

// The 7-tap model blur (three box passes of radius 1: 1 3 6 7 6 3 1 / 27), horizontal. f0 → f1.
// Parameters: 0 width, 1 height.
@compute @workgroup_size(64, 4)
fn db_blur_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let row = g.y * w;
    let last = i32(w) - 1;
    let x = i32(g.x);
    let at = array<f32, 7>(
        f0[row + u32(clamp(x - 3, 0, last))], f0[row + u32(clamp(x - 2, 0, last))], f0[row + u32(clamp(x - 1, 0, last))],
        f0[row + g.x],
        f0[row + u32(clamp(x + 1, 0, last))], f0[row + u32(clamp(x + 2, 0, last))], f0[row + u32(clamp(x + 3, 0, last))],
    );
    f1[row + g.x] = (at[0] + at[6] + 3.0 * (at[1] + at[5]) + 6.0 * (at[2] + at[4]) + 7.0 * at[3]) * (1.0 / 27.0);
}

// One Van Cittert step: the vertical model blur of f1 (the horizontal pass of the current estimate f0), the
// conductance, the garrote at the noise level of the photo f2, limited to its neighbourhood range f3 … f4 → f5.
// Parameters: 0 width, 1 height, 2 β, 3 κ, 4 a, 5 b, 6 response, 7 noise factor.
@compute @workgroup_size(256)
fn db_step(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    let i = index(g);
    if i >= w * h {
        return;
    }
    let x = i % w;
    let y = i / w;
    let last = i32(h) - 1;
    let yy = i32(y);
    let b = (f1[u32(clamp(yy - 3, 0, last)) * w + x] + f1[u32(clamp(yy + 3, 0, last)) * w + x]
        + 3.0 * (f1[u32(clamp(yy - 2, 0, last)) * w + x] + f1[u32(clamp(yy + 2, 0, last)) * w + x])
        + 6.0 * (f1[u32(clamp(yy - 1, 0, last)) * w + x] + f1[u32(clamp(yy + 1, 0, last)) * w + x])
        + 7.0 * f1[i]) * (1.0 / 27.0);
    let kappa = pf(3u);
    let c = 1.0 / (1.0 + grad2(w, h, x, y) / (kappa * kappa));
    let yv = f2[i];
    let thr = pf(7u) * pf(6u) * sqrt(max(pf(4u) * max(yv, 0.0) + pf(5u), 0.0));
    let d = yv - b;
    var res = 0.0;
    if abs(d) > thr {
        res = d - thr * thr / d;
    }
    f5[i] = clamp(f0[i] + pf(2u) * (0.7 + 0.3 * c) * res, f3[i], f4[i]);
}

// ------------------------------------------------------------------ halo-free sharpening (`detail_sharpen::halo_free`)

// Edge mask of the sharpening (`detail_sharpen::edge_weight`) of f0 → f1. Parameters: 0 width, 1 height, 2 threshold.
@compute @workgroup_size(256)
fn hf_edge(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    let i = index(g);
    if i >= w * h {
        return;
    }
    let thr = pf(2u);
    f1[i] = clamp((sqrt(grad2(w, h, i % w, i / w)) - thr * 0.5) / max(thr, 1e-4), 0.0, 1.0);
}

// One step of the reversed diffusion: f0 current, f1 its detail blur, f2 … f3 the range of the unsharpened image,
// f4 edge mask → f5. Parameters: 0 width, 1 height, 2 k, 3 κ, 4 noise threshold on, 5 a, 6 b, 7 response, 8 factor,
// 9 edge mask on.
@compute @workgroup_size(256)
fn hf_step(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    let i = index(g);
    if i >= w * h {
        return;
    }
    let kappa = pf(3u);
    let c = 1.0 / (1.0 + grad2(w, h, i % w, i / w) / (kappa * kappa));
    let t = f0[i];
    var d = t - f1[i];
    if pu(4u) == 1u {
        let s = pf(8u) * pf(7u) * sqrt(max(pf(5u) * max(t, 0.0) + pf(6u), 0.0));
        d = select(-1.0, 1.0, d >= 0.0) * max(abs(d) - s, 0.0);
    }
    var m = 1.0;
    if pu(9u) == 1u {
        m = f4[i];
    }
    f5[i] = clamp(t + pf(2u) * m * (0.35 + 0.65 * c) * d, f2[i], f3[i]);
}

// ------------------------------------------------------------------ colour fringes (`defringe::apply`)

// Parameters of all fringe kernels: 0 width, 1 height, 2 r, 3 r2 (3 r), 4 bands, 5 … 7 lo, hi, strength of band 0,
// 8 … 10 of band 1, 11 t0, 12 t1, 13 norm. Packed words travel in float buffers as their bits (never computed with).

// 16-bit value number `k` of the packed image u0.
fn dt_v16(k: u32) -> u32 {
    let word = u0[k / 2u];
    return select(word & 0xffffu, word >> 16u, (k & 1u) == 1u);
}

fn df_px(k: u32) -> vec3<f32> {
    return vec3<f32>(f32(dt_v16(3u * k)), f32(dt_v16(3u * k + 1u)), f32(dt_v16(3u * k + 2u))) / 65535.0;
}

fn df_band_weight(b: u32, h0: f32) -> f32 {
    let lo = pf(5u + 3u * b);
    let hi = pf(6u + 3u * b);
    var h = h0;
    if h < 90.0 && hi > 300.0 {
        h = h + 360.0;
    }
    if h < lo {
        return max(1.0 - (lo - h) / 10.0, 0.0);
    }
    if h > hi {
        return max(1.0 - (h - hi) / 10.0, 0.0);
    }
    return 1.0;
}

// Membership (hue × chroma) and strength of the matching range (`defringe::membership`).
fn df_membership(c: vec3<f32>) -> vec2<f32> {
    let mx = max(max(c.x, c.y), c.z);
    let mn = min(min(c.x, c.y), c.z);
    let d = mx - mn;
    if d <= 1e-6 {
        return vec2<f32>(0.0);
    }
    var hue = 0.0;
    if mx == c.x {
        let q = (c.y - c.z) / d;
        hue = 60.0 * select(q, q + 6.0, q < 0.0);
    } else if mx == c.y {
        hue = 60.0 * ((c.z - c.x) / d + 2.0);
    } else {
        hue = 60.0 * ((c.x - c.y) / d + 4.0);
    }
    let cw = smoothstep_d(0.03, 0.10, d);
    if cw <= 0.0 {
        return vec2<f32>(0.0);
    }
    var best = vec2<f32>(0.0);
    for (var b = 0u; b < min(pu(4u), 2u); b = b + 1u) {
        let wt = df_band_weight(b, hue) * cw;
        if wt > best.x {
            best = vec2<f32>(wt, pf(7u + 3u * b));
        }
    }
    return best;
}

fn smoothstep_d(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn df_q(d: f32) -> u32 {
    return u32(clamp(rround(d * 127.0), -127.0, 127.0) + 128.0);
}

// Per pixel: luminance (bits 24–31), membership × 255 (16–23), colour differences B − Y and R − Y (0–15) → f1 (bits);
// the membership byte alone → f2.
@compute @workgroup_size(256)
fn df_pack(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) * pu(1u) {
        return;
    }
    let a = dt_v16(3u * i);
    let b = dt_v16(3u * i + 1u);
    let c = dt_v16(3u * i + 2u);
    let v = df_px(i);
    let l = 0.2126 * v.x + 0.7152 * v.y + 0.0722 * v.z;
    var m = 0u;
    if max(max(a, b), c) - min(min(a, b), c) > 1966u {
        m = u32(df_membership(v).x * 255.0 + 0.5);
    }
    let lum = min(u32(l * 255.0 + 0.5), 255u);
    f1[i] = bitcast<f32>((lum << 24u) | (m << 16u) | (df_q(v.z - l) << 8u) | df_q(v.x - l));
    f2[i] = f32(m);
}

// Running maximum and minimum over ±r along the row as `defringe::running` computes them (blocks of 2r + 1; at the
// image edge the window is the whole block) → f3 (max), f4 (min), as bits.
@compute @workgroup_size(64, 4)
fn df_run_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let r = min(pu(2u), 4096u);
    let k = 2u * r + 1u;
    let a = select(g.x - r, 0u, g.x < r);
    let b = min(g.x + r, w - 1u);
    var x0 = a;
    var x1 = b;
    if a / k == b / k {
        x0 = (a / k) * k;
        x1 = min(x0 + k - 1u, w - 1u);
    }
    let row = g.y * w;
    var mx = bitcast<u32>(f1[row + x0]);
    var mn = mx;
    for (var x = x0 + 1u; x <= x1; x = x + 1u) {
        let v = bitcast<u32>(f1[row + x]);
        mx = max(mx, v);
        mn = min(mn, v);
    }
    f3[row + g.x] = bitcast<f32>(mx);
    f4[row + g.x] = bitcast<f32>(mn);
}

// Horizontal sums of the membership over ±r2 (edges extended) → f5.
@compute @workgroup_size(64, 4)
fn df_sum_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let r2 = i32(min(pu(3u), 4096u));
    let row = g.y * w;
    let last = i32(w) - 1;
    var acc = 0.0;
    for (var j = -r2; j <= r2; j = j + 1) {
        acc = acc + f2[row + u32(clamp(i32(g.x) + j, 0, last))];
    }
    f5[row + g.x] = acc;
}

// The correction of one pixel (`defringe::apply`, step 2) of the colour `v` (encoded, 0 … 1 or extended): the new colour
// unclipped in xyz, w = 1 when it changed (w = 0: keep the pixel as it is).
fn df_fix_t(i: u32, v: vec3<f32>) -> vec4<f32> {
    let w = pu(0u);
    let h = pu(1u);
    if ((bitcast<u32>(f1[i]) >> 16u) & 0xffu) == 0u {
        return vec4<f32>(v, 0.0);
    }
    let x = i % w;
    let y = i / w;
    let r = min(pu(2u), 4096u);
    let ya = select(y - r, 0u, y < r);
    let yb = min(y + r, h - 1u);
    var mx = 0u;
    var mn = 0xffffffffu;
    for (var yy = ya; yy <= yb; yy = yy + 1u) {
        mx = max(mx, bitcast<u32>(f3[yy * w + x]));
        mn = min(mn, bitcast<u32>(f4[yy * w + x]));
    }
    let lmax = f32(mx >> 24u) / 255.0;
    let lmin = f32(mn >> 24u) / 255.0;
    let edge = smoothstep_d(pf(11u), pf(12u), lmax - lmin);
    if edge <= 0.0 {
        return vec4<f32>(v, 0.0);
    }
    let ext = f32(max((mx >> 16u) & 0xffu, (mn >> 16u) & 0xffu)) / 255.0;
    var protect = 1.0 - smoothstep_d(0.05, 0.3, ext);
    if protect <= 0.0 {
        return vec4<f32>(v, 0.0);
    }
    let r2 = i32(min(pu(3u), 4096u));
    var sum = 0.0;
    for (var dy = -r2; dy <= r2; dy = dy + 1) {
        sum = sum + f5[u32(clamp(i32(y) + dy, 0, i32(h) - 1)) * w + x];
    }
    protect = protect * (1.0 - smoothstep_d(0.3, 0.55, sum * pf(13u)));
    if protect <= 0.0 {
        return vec4<f32>(v, 0.0);
    }
    let mk = df_membership(v);
    let t = min(mk.y * mk.x * edge * protect, 1.0);
    if t <= 0.0 {
        return vec4<f32>(v, 0.0);
    }
    let l = 0.2126 * v.x + 0.7152 * v.y + 0.0722 * v.z;
    let u = clamp((l - lmin) / max(lmax - lmin, 1e-3), 0.0, 1.0);
    let cmax = vec2<f32>(f32((mx >> 8u) & 0xffu) - 128.0, f32(mx & 0xffu) - 128.0) / 127.0;
    let cmin = vec2<f32>(f32((mn >> 8u) & 0xffu) - 128.0, f32(mn & 0xffu) - 128.0) / 127.0;
    let goal = vec2<f32>(cmin.x + u * (cmax.x - cmin.x), cmin.y + u * (cmax.y - cmin.y));
    let cb0 = v.z - l;
    let cr0 = v.x - l;
    let cb = cb0 + t * (goal.x - cb0);
    let cr = cr0 + t * (goal.y - cr0);
    let rr = l + cr;
    let bb = l + cb;
    let gg = (l - 0.2126 * rr - 0.0722 * bb) / 0.7152;
    return vec4<f32>(rr, gg, bb, 1.0);
}

// [`df_fix_t`] on the 16-bit colour `o` (0 … 65535), clipped and rounded as the processor does.
fn df_fix(i: u32, o: vec3<u32>) -> vec3<u32> {
    let t = df_fix_t(i, vec3<f32>(o) / 65535.0);
    if t.w == 0.0 {
        return o;
    }
    return vec3<u32>(u32(clamp(t.x, 0.0, 1.0) * 65535.0 + 0.5), u32(clamp(t.y, 0.0, 1.0) * 65535.0 + 0.5), u32(clamp(t.z, 0.0, 1.0) * 65535.0 + 0.5));
}

// The corrected colours into the image u0: one thread per two pixels (three whole words, no word shared).
@compute @workgroup_size(256)
fn df_apply_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let j = index(g);
    let n = pu(0u) * pu(1u);
    if 2u * j >= n {
        return;
    }
    var v = array<u32, 6>(0u, 0u, 0u, 0u, 0u, 0u);
    for (var k = 0u; k < 6u; k = k + 1u) {
        if 6u * j + k < 3u * n {
            v[k] = dt_v16(6u * j + k);
        }
    }
    let a = df_fix(2u * j, vec3<u32>(v[0], v[1], v[2]));
    v[0] = a.x;
    v[1] = a.y;
    v[2] = a.z;
    if 2u * j + 1u < n {
        let b = df_fix(2u * j + 1u, vec3<u32>(v[3], v[4], v[5]));
        v[3] = b.x;
        v[4] = b.y;
        v[5] = b.z;
    }
    let words = (3u * n + 1u) / 2u;
    for (var k = 0u; k < 3u; k = k + 1u) {
        if 3u * j + k < words {
            u0[3u * j + k] = (v[2u * k] & 0xffffu) | (v[2u * k + 1u] << 16u);
        }
    }
}

// ------------------------------------------------------------------ colour fringes on extended floats (`defringe::wide`)

// [`df_pack`] of the float image f7 (3 extended encoded values per pixel).
@compute @workgroup_size(256)
fn df_pack_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) * pu(1u) {
        return;
    }
    let v = vec3<f32>(f7[3u * i], f7[3u * i + 1u], f7[3u * i + 2u]);
    let l = 0.2126 * v.x + 0.7152 * v.y + 0.0722 * v.z;
    var m = 0u;
    if max(max(v.x, v.y), v.z) - min(min(v.x, v.y), v.z) > 1966.0 / 65535.0 {
        m = u32(df_membership(v).x * 255.0 + 0.5);
    }
    let lum = min(u32(max(l * 255.0 + 0.5, 0.0)), 255u);
    f1[i] = bitcast<f32>((lum << 24u) | (m << 16u) | (df_q(v.z - l) << 8u) | df_q(v.x - l));
    f2[i] = f32(m);
}

// The corrected colours into the float image f7, unclipped (one thread per pixel).
@compute @workgroup_size(256)
fn df_apply_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) * pu(1u) {
        return;
    }
    let t = df_fix_t(i, vec3<f32>(f7[3u * i], f7[3u * i + 1u], f7[3u * i + 2u]));
    if t.w != 0.0 {
        f7[3u * i] = t.x;
        f7[3u * i + 1u] = t.y;
        f7[3u * i + 2u] = t.z;
    }
}
