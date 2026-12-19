// Kernels of the resident look stage (look_chain.rs): the steps with neighbourhoods that run between clarity/texture
// and the per-pixel loop, on images that stay on the card. Each follows its processor reference (named per kernel)
// step by step; the 16-bit image is packed two values per word (u0).

// 16-bit value number `k` of the packed image.
fn v16(k: u32) -> u32 {
    let word = u0[k / 2u];
    return select(word & 0xffffu, word >> 16u, (k & 1u) == 1u);
}

fn smoothstep_(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn modulo(x: f32, m: f32) -> f32 {
    return x - m * floor(x / m);
}

// ------------------------------------------------------------------ luminance block (`look::local_contrast`)

// Luminance of the 16-bit image (u0) → f1, as the processor: (0.2126 r + 0.7152 g + 0.0722 b) / 65535.
// Parameters: 0 pixels.
@compute @workgroup_size(256)
fn ch_luma_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let cr = f32(v16(3u * i));
    let cg = f32(v16(3u * i + 1u));
    let cb = f32(v16(3u * i + 2u));
    f1[i] = (0.2126 * cr + 0.7152 * cg + 0.0722 * cb) / 65535.0;
    f5[i] = max(cr, max(cg, cb)) / 65535.0;
}

// One box pass with fractional radius n + a (taps −n … n whole, ±(n + 1) with weight a; a = 0: the plain box of
// `look::blur`, `masks::refine` and `glow::box3`; a > 0: `detail_sharpen::box3_fraction`), edges clamped, interleaved
// channels 1 … 3. f0 → f1. Parameters: 0 width, 1 height, 2 channels, 3 n, 4 a.
fn box_at(p: u32, ch: u32, c: u32) -> f32 {
    return f0[p * ch + c];
}

@compute @workgroup_size(64, 4)
fn ch_box_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let ch = pu(2u);
    let n = i32(min(pu(3u), 1048576u));
    let a = pf(4u);
    let last = i32(w) - 1;
    let row = g.y * w;
    let norm = f32(2 * n + 1) + 2.0 * a;
    for (var c = 0u; c < ch; c = c + 1u) {
        var acc = 0.0;
        for (var j = -n; j <= n; j = j + 1) {
            acc = acc + box_at(row + u32(clamp(i32(g.x) + j, 0, last)), ch, c);
        }
        if a > 0.0 {
            acc = acc + a * (box_at(row + u32(clamp(i32(g.x) - n - 1, 0, last)), ch, c) + box_at(row + u32(clamp(i32(g.x) + n + 1, 0, last)), ch, c));
        }
        f1[(row + g.x) * ch + c] = acc / norm;
    }
}

@compute @workgroup_size(64, 4)
fn ch_box_v(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    if g.x >= w || g.y >= h {
        return;
    }
    let ch = pu(2u);
    let n = i32(min(pu(3u), 1048576u));
    let a = pf(4u);
    let last = i32(h) - 1;
    let norm = f32(2 * n + 1) + 2.0 * a;
    for (var c = 0u; c < ch; c = c + 1u) {
        var acc = 0.0;
        for (var j = -n; j <= n; j = j + 1) {
            acc = acc + box_at(u32(clamp(i32(g.y) + j, 0, last)) * w + g.x, ch, c);
        }
        if a > 0.0 {
            acc = acc + a * (box_at(u32(clamp(i32(g.y) - n - 1, 0, last)) * w + g.x, ch, c) + box_at(u32(clamp(i32(g.y) + n + 1, 0, last)) * w + g.x, ch, c));
        }
        f1[(g.y * w + g.x) * ch + c] = acc / norm;
    }
}

// Clarity of process 1 (`look::local_contrast`): f1 luminance, f2 its blur → f3 target. Parameters: 0 pixels, 1 k.
@compute @workgroup_size(256)
fn ch_clarity(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let l = f1[i];
    let m = clamp(4.0 * l * (1.0 - l), 0.0, 1.0);
    f3[i] = l + pf(1u) * m * (l - f2[i]);
}

// Sharpening (`detail_sharpen::apply`, classic, and the halo-free method in a reduced preview): f3 target, f2 its
// detail blur → f4. Parameters: 0 width, 1 height, 2 amount, 3 edge threshold (0: no edge mask), 4 noise threshold on,
// 5 a, 6 b, 7 response, 8 factor (noise model), 9 limit to the 3 × 3 range.
@compute @workgroup_size(256)
fn ch_sharpen(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = pu(0u);
    let h = pu(1u);
    let i = index(g);
    if i >= w * h {
        return;
    }
    let x = i % w;
    let y = i / w;
    let t = f3[i];
    var e = 1.0;
    let thr = pf(3u);
    if thr > 0.0 {
        let gx = f3[y * w + min(x + 1u, w - 1u)] - f3[y * w + select(x - 1u, 0u, x == 0u)];
        let gy = f3[min(y + 1u, h - 1u) * w + x] - f3[select(y - 1u, 0u, y == 0u) * w + x];
        e = clamp((sqrt(gx * gx + gy * gy) - thr * 0.5) / max(thr, 1e-4), 0.0, 1.0);
    }
    var d = t - f2[i];
    if pu(4u) == 1u {
        let s = pf(8u) * pf(7u) * sqrt(max(pf(5u) * max(t, 0.0) + pf(6u), 0.0));
        d = select(-1.0, 1.0, d >= 0.0) * max(abs(d) - s, 0.0);
    }
    var o = t + pf(2u) * e * d;
    if pu(9u) == 1u {
        var lo = t;
        var hi = t;
        for (var dy = -1; dy <= 1; dy = dy + 1) {
            for (var dx = -1; dx <= 1; dx = dx + 1) {
                let xx = u32(clamp(i32(x) + dx, 0, i32(w) - 1));
                let yy = u32(clamp(i32(y) + dy, 0, i32(h) - 1));
                let v = f3[yy * w + xx];
                lo = min(lo, v);
                hi = max(hi, v);
            }
        }
        o = clamp(o, lo, hi);
    }
    f4[i] = o;
}

// `look::luma_gain`: factor that carries the luminance change l → t to colours with the largest channel `peak`.
fn luma_gain(l: f32, t0: f32, peak: f32) -> f32 {
    let floor = 0.6 * peak;
    let t = max(t0, 0.0);
    var f = 1.0 + (t - l) / floor;
    if l >= floor {
        f = t / l;
    }
    return clamp(f, 0.0, 4.0);
}

// The luminance block applied to the colours (`look::local_contrast`): every value scaled by `luma_gain`.
// f1 luminance, f5 largest channel, f4 target, u0 the image (one thread per word). Parameters: 0 values.
@compute @workgroup_size(256)
fn ch_luma_apply_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    let n = pu(0u);
    if 2u * k >= n {
        return;
    }
    var word = u0[k];
    for (var j = 0u; j < 2u; j = j + 1u) {
        let vi = 2u * k + j;
        if vi >= n {
            break;
        }
        let p = vi / 3u;
        let l = f1[p];
        if l <= 1e-5 {
            continue;
        }
        let f = luma_gain(l, f4[p], f5[p]);
        let shift = 16u * j;
        let v = f32((word >> shift) & 0xffffu);
        let o = u32(clamp(v * f, 0.0, 65535.0));
        word = (word & ~(0xffffu << shift)) | (o << shift);
    }
    u0[k] = word;
}

// ------------------------------------------------------------------ glow (`glow::apply_encoded`)

// Bright light: linear colour times the soft knee around the threshold → f1 (3 per pixel). Parameters: 0 pixels,
// 1 knee start, 2 knee end (linear).
@compute @workgroup_size(256)
fn ch_glow_knee(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let c = vec3<f32>(srgb_decode(f32(v16(3u * i)) / 65535.0), srgb_decode(f32(v16(3u * i + 1u)) / 65535.0), srgb_decode(f32(v16(3u * i + 2u)) / 65535.0));
    let k0 = pf(1u);
    let k1 = pf(2u);
    let t = clamp((0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z - k0) / max(k1 - k0, 1e-6), 0.0, 1.0);
    let knee = t * t * (3.0 - 2.0 * t);
    f1[3u * i] = max(c.x, 0.0) * knee;
    f1[3u * i + 1u] = max(c.y, 0.0) * knee;
    f1[3u * i + 2u] = max(c.z, 0.0) * knee;
}

// Box average of the bright light f1 onto the reduced grid → f2 (one thread per cell). Parameters: 0 width, 1 height,
// 2 cell, 3/4 phase x/y, 5/6 grid width/height.
@compute @workgroup_size(256)
fn ch_glow_down(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    let sw = pu(5u);
    if k >= sw * pu(6u) {
        return;
    }
    let w = pu(0u);
    let h = pu(1u);
    let cell = min(pu(2u), 4096u);
    let sx = k % sw;
    let sy = k / sw;
    let x0 = max(sx * cell, pu(3u)) - pu(3u);
    let x1 = min((sx + 1u) * cell - pu(3u), w);
    let y0 = max(sy * cell, pu(4u)) - pu(4u);
    let y1 = min((sy + 1u) * cell - pu(4u), h);
    var acc = vec3<f32>(0.0);
    for (var y = y0; y < y1; y = y + 1u) {
        for (var x = x0; x < x1; x = x + 1u) {
            let i = (y * w + x) * 3u;
            acc = acc + vec3<f32>(f1[i], f1[i + 1u], f1[i + 2u]);
        }
    }
    let n = f32((y1 - y0) * (x1 - x0));
    f2[3u * k] = acc.x / n;
    f2[3u * k + 1u] = acc.y / n;
    f2[3u * k + 2u] = acc.z / n;
}

// f3 += f0 / 3 (the three scales of the glow). Parameters: 0 values.
@compute @workgroup_size(256)
fn ch_glow_add(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    f3[i] = f3[i] + f0[i] / 3.0;
}

// Screen blend of the spread light (f3 on the reduced grid, bilinear) in linear light, on the 16-bit image (one thread
// per word). Parameters: 0 values, 1 width, 2 height, 3 cell, 4/5 phase, 6/7 grid size, 8 strength.
@compute @workgroup_size(256)
fn ch_glow_apply_u16(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    let n = pu(0u);
    if 2u * k >= n {
        return;
    }
    let w = pu(1u);
    let cell = f32(pu(3u));
    let sw = pu(6u);
    let sh = pu(7u);
    var word = u0[k];
    for (var j = 0u; j < 2u; j = j + 1u) {
        let vi = 2u * k + j;
        if vi >= n {
            break;
        }
        let p = vi / 3u;
        let c = vi % 3u;
        let x = p % w;
        let y = p / w;
        let fy = clamp((f32(y + pu(5u)) + 0.5) / cell - 0.5, 0.0, f32(sh - 1u));
        let fx = clamp((f32(x + pu(4u)) + 0.5) / cell - 0.5, 0.0, f32(sw - 1u));
        let y0 = u32(floor(fy));
        let x0 = u32(floor(fx));
        let ty = fy - floor(fy);
        let tx = fx - floor(fx);
        let y1 = min(y0 + 1u, sh - 1u);
        let x1 = min(x0 + 1u, sw - 1u);
        let a00 = f3[(y0 * sw + x0) * 3u + c];
        let a10 = f3[(y0 * sw + x1) * 3u + c];
        let a01 = f3[(y1 * sw + x0) * 3u + c];
        let a11 = f3[(y1 * sw + x1) * 3u + c];
        let top = a00 + (a10 - a00) * tx;
        let bot = a01 + (a11 - a01) * tx;
        let spread = top + (bot - top) * ty;
        let shift = 16u * j;
        let lin = srgb_decode(f32((word >> shift) & 0xffffu) / 65535.0);
        let d = pf(8u) * spread * (1.0 - clamp(lin, 0.0, 1.0));
        if d != 0.0 {
            let o = u32(clamp(srgb_encode(max(lin + d, 0.0)), 0.0, 1.0) * 65535.0 + 0.5);
            word = (word & ~(0xffffu << shift)) | (o << shift);
        }
    }
    u0[k] = word;
}

// ------------------------------------------------------------------ colours before the per-pixel loop

// The 16-bit image as floats through the tone curve (`curve::CurveLut::apply`, f0: 3 × 4096) → f1. Parameters:
// 0 pixels, 1 curve on.
@compute @workgroup_size(256)
fn ch_pre(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    for (var k = 0u; k < 3u; k = k + 1u) {
        var v = f32(v16(3u * i + k)) / 65535.0;
        if pu(1u) == 1u {
            let f = clamp(v, 0.0, 1.0) * 4095.0;
            let j = min(u32(f), 4094u);
            let t = f - f32(j);
            let a = f0[k * 4096u + j];
            v = a + (f0[k * 4096u + j + 1u] - a) * t;
        }
        f1[3u * i + k] = v;
    }
}

// Oklab of an encoded sRGB colour (`skin::to_oklab`).
fn dec_signed(x: f32) -> f32 {
    let a = abs(x);
    var v = a / 12.92;
    if a > 0.04045 { v = pow((a + 0.055) / 1.055, 2.4); }
    return select(v, -v, x < 0.0);
}

fn enc_signed(x: f32) -> f32 {
    let a = abs(x);
    var v = a * 12.92;
    if a > 0.0031308 { v = 1.055 * pow(a, 1.0 / 2.4) - 0.055; }
    return select(v, -v, x < 0.0);
}

fn cbrt_(x: f32) -> f32 {
    return select(pow(abs(x), 1.0 / 3.0), -pow(abs(x), 1.0 / 3.0), x < 0.0);
}

fn oklab(e: vec3<f32>) -> vec3<f32> {
    let c = vec3<f32>(dec_signed(e.x), dec_signed(e.y), dec_signed(e.z));
    let l = cbrt_(0.4122214708 * c.x + 0.5363325363 * c.y + 0.0514459929 * c.z);
    let m = cbrt_(0.2119034982 * c.x + 0.6806995451 * c.y + 0.1073969566 * c.z);
    let s = cbrt_(0.0883024619 * c.x + 0.2817188376 * c.y + 0.6299787005 * c.z);
    return vec3<f32>(0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s, 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s);
}

fn from_oklab(lab: vec3<f32>) -> vec3<f32> {
    let l0 = lab.x + 0.39633778 * lab.y + 0.21580376 * lab.z;
    let m0 = lab.x - 0.105561346 * lab.y - 0.06385417 * lab.z;
    let s0 = lab.x - 0.08948418 * lab.y - 1.2914855 * lab.z;
    let l = l0 * l0 * l0;
    let m = m0 * m0 * m0;
    let s = s0 * s0 * s0;
    return vec3<f32>(
        enc_signed(4.0767417 * l - 3.3077116 * m + 0.23096994 * s),
        enc_signed(-1.268438 * l + 2.6097574 * m - 0.34131938 * s),
        enc_signed(-0.0041960863 * l - 0.7034186 * m + 1.7076147 * s),
    );
}

fn degrees_(r: f32) -> f32 {
    return r * 57.29577951308232;
}

// Skin weight and guide of every colour (`skin::weight_and_guide`): f1 colours → f2 weight, f3 guide. Parameters:
// 0 pixels, 2 … 13 the region (hue low, high, fade; chroma grey, full, high, zero; lightness black, dark, light, white).
@compute @workgroup_size(256)
fn ch_skin_weight(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let c = vec3<f32>(f1[3u * i], f1[3u * i + 1u], f1[3u * i + 2u]);
    f3[i] = clamp(0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z, 0.0, 1.5);
    let lab = oklab(c);
    let ch = length(lab.yz);
    if ch <= 1e-6 {
        f2[i] = 0.0;
        return;
    }
    let h = modulo(degrees_(atan2(lab.z, lab.y)), 360.0);
    let wh = smoothstep_(pf(2u) - pf(4u), pf(2u), h) * (1.0 - smoothstep_(pf(3u), pf(3u) + pf(4u), h));
    if wh <= 0.0 {
        f2[i] = 0.0;
        return;
    }
    let wc = smoothstep_(pf(5u), pf(6u), ch) * (1.0 - smoothstep_(pf(7u), pf(8u), ch));
    let wl = smoothstep_(pf(9u), pf(10u), lab.x) * (1.0 - smoothstep_(pf(11u), pf(12u), lab.x));
    f2[i] = wh * wc * wl;
}

// Guided filter of the weights (`masks::refine::guided`): products (f2 weight p, f3 guide I → f4 I·p, f5 I·I).
// Parameters: 0 pixels.
@compute @workgroup_size(256)
fn ch_gf_prep(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    f4[i] = f3[i] * f2[i];
    f5[i] = f3[i] * f3[i];
}

// Slopes: means f0 I, f1 p, f2 I·p, f3 I·I → f2 a, f3 b. Parameters: 0 pixels, 1 ε.
@compute @workgroup_size(256)
fn ch_gf_ab(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let mi = f0[i];
    let mp = f1[i];
    let v = max(f3[i] - mi * mi, 0.0);
    let a = (f2[i] - mi * mp) / (v + pf(1u));
    f2[i] = a;
    f3[i] = mp - a * mi;
}

// Result: f0 mean a, f1 mean b, f2 mean p, f3 guide, f4 weight → f5. Parameters: 0 pixels.
@compute @workgroup_size(256)
fn ch_gf_out(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let mp = f2[i];
    f5[i] = select(clamp(f0[i] * f3[i] + f1[i], 0.0, 1.0), f4[i], mp <= 0.0 || mp >= 1.0);
}

// Colour harmony (`harmony::apply_pixel`) on f1 colours in place; f0 the hue curve (shift, then chroma factor, `steps`
// each), f2 hold (skin protection) when parameter 2 is 1. Parameters: 0 pixels, 1 steps, 2 hold on, 3 chroma grey,
// 4 chroma full.
fn curve_at(base: u32, steps: u32, h: f32) -> f32 {
    let x = modulo(h, 360.0) * f32(steps) / 360.0;
    let i = min(u32(x), steps - 1u);
    let f = x - f32(i);
    let j = (i + 1u) % steps;
    return f0[base + i] + f * (f0[base + j] - f0[base + i]);
}

@compute @workgroup_size(256)
fn ch_harmony(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let c = vec3<f32>(f1[3u * i], f1[3u * i + 1u], f1[3u * i + 2u]);
    let lab = oklab(c);
    let ch = length(lab.yz);
    let h = modulo(degrees_(atan2(lab.z, lab.y)), 360.0);
    var hold = 0.0;
    if pu(2u) == 1u {
        hold = clamp(f2[i], 0.0, 1.0);
    }
    let w = smoothstep_(pf(3u), pf(4u), ch) * (1.0 - hold);
    if w <= 0.0 {
        return;
    }
    let steps = pu(1u);
    let dh = curve_at(0u, steps, h) * w;
    let k = 1.0 + (curve_at(steps, steps, h) - 1.0) * w;
    if dh == 0.0 && k == 1.0 {
        return;
    }
    let r = (h + dh) * 0.017453292519943295;
    let o = from_oklab(vec3<f32>(lab.x, ch * k * cos(r), ch * k * sin(r)));
    f1[3u * i] = o.x;
    f1[3u * i + 1u] = o.y;
    f1[3u * i + 2u] = o.z;
}

// ------------------------------------------------------------------ the same steps on extended floats (`look::wide`)
// The image f7 holds 3 encoded sRGB values per pixel, unclipped (wide-gamut display, HDR); each kernel follows its
// processor reference in `look_wide.rs` / `glow::apply_encoded` and never clips.

// Luminance of the float image f7 → f1. Parameters: 0 pixels.
@compute @workgroup_size(256)
fn ch_luma_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let cr = f7[3u * i];
    let cg = f7[3u * i + 1u];
    let cb = f7[3u * i + 2u];
    f1[i] = 0.2126 * cr + 0.7152 * cg + 0.0722 * cb;
    f5[i] = max(cr, max(cg, cb));
}

// The luminance block applied to the float colours f7 (`look::wide::local_contrast`). Parameters: 0 values.
@compute @workgroup_size(256)
fn ch_luma_apply_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let vi = index(g);
    if vi >= pu(0u) {
        return;
    }
    let p = vi / 3u;
    let l = f1[p];
    if l <= 1e-5 {
        return;
    }
    f7[vi] = f7[vi] * luma_gain(l, f4[p], f5[p]);
}

// [`ch_glow_knee`] of the float image f7. Parameters as there.
@compute @workgroup_size(256)
fn ch_glow_knee_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    let c = vec3<f32>(srgb_decode(f7[3u * i]), srgb_decode(f7[3u * i + 1u]), srgb_decode(f7[3u * i + 2u]));
    let k0 = pf(1u);
    let k1 = pf(2u);
    let t = clamp((0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z - k0) / max(k1 - k0, 1e-6), 0.0, 1.0);
    let knee = t * t * (3.0 - 2.0 * t);
    f1[3u * i] = max(c.x, 0.0) * knee;
    f1[3u * i + 1u] = max(c.y, 0.0) * knee;
    f1[3u * i + 2u] = max(c.z, 0.0) * knee;
}

// [`ch_glow_apply_u16`] on the float image f7, unclipped above (one thread per value). Parameters as there.
@compute @workgroup_size(256)
fn ch_glow_apply_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let vi = index(g);
    if vi >= pu(0u) {
        return;
    }
    let w = pu(1u);
    let cell = f32(pu(3u));
    let sw = pu(6u);
    let sh = pu(7u);
    let p = vi / 3u;
    let c = vi % 3u;
    let x = p % w;
    let y = p / w;
    let fy = clamp((f32(y + pu(5u)) + 0.5) / cell - 0.5, 0.0, f32(sh - 1u));
    let fx = clamp((f32(x + pu(4u)) + 0.5) / cell - 0.5, 0.0, f32(sw - 1u));
    let y0 = u32(floor(fy));
    let x0 = u32(floor(fx));
    let ty = fy - floor(fy);
    let tx = fx - floor(fx);
    let y1 = min(y0 + 1u, sh - 1u);
    let x1 = min(x0 + 1u, sw - 1u);
    let a00 = f3[(y0 * sw + x0) * 3u + c];
    let a10 = f3[(y0 * sw + x1) * 3u + c];
    let a01 = f3[(y1 * sw + x0) * 3u + c];
    let a11 = f3[(y1 * sw + x1) * 3u + c];
    let top = a00 + (a10 - a00) * tx;
    let bot = a01 + (a11 - a01) * tx;
    let spread = top + (bot - top) * ty;
    let lin = srgb_decode(f7[vi]);
    let d = pf(8u) * spread * (1.0 - clamp(lin, 0.0, 1.0));
    if d != 0.0 {
        f7[vi] = srgb_encode(lin + d);
    }
}

// [`ch_pre`] of the float image f7 (the curve clips its input as `CurveLut::apply`; without it the values pass
// unclipped). Parameters as there.
@compute @workgroup_size(256)
fn ch_pre_f32(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = index(g);
    if i >= pu(0u) {
        return;
    }
    for (var k = 0u; k < 3u; k = k + 1u) {
        var v = f7[3u * i + k];
        if pu(1u) == 1u {
            let f = clamp(v, 0.0, 1.0) * 4095.0;
            let j = min(u32(f), 4094u);
            let t = f - f32(j);
            let a = f0[k * 4096u + j];
            v = a + (f0[k * 4096u + j + 1u] - a) * t;
        }
        f1[3u * i + k] = v;
    }
}
