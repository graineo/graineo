// The own noise reduction of the Sigma preview on the card (denoise_gpu.rs); each kernel mirrors one step of
// denoise.rs (`denoise_scaled`). Bindings: gpu_kernels.rs.

// t = linear · sat · gain.  P: n, g0, g1, g2
@compute @workgroup_size(256)
fn dn_scale(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= u32(P[0])) { return; }
    for (var c = 0u; c < 3u; c++) { O[i * 3u + c] = A[i * 3u + c] * P[1u + c]; }
}

// Block means of the darkest channel.  P: w, h, block, bw, bh
@compute @workgroup_size(256)
fn dn_block_means(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    let b = u32(P[2]);
    let bw = u32(P[3]);
    if (i >= bw * u32(P[4])) { return; }
    let bx = i % bw;
    let by = i / bw;
    var s = 0.0;
    var n = 0u;
    for (var y = by * b; y < min((by + 1u) * b, h); y++) {
        for (var x = bx * b; x < min((bx + 1u) * b, w); x++) {
            let p = (y * w + x) * 3u;
            s += min(min(A[p], A[p + 1u]), A[p + 2u]);
            n += 1u;
        }
    }
    O[i] = s / f32(max(n, 1u));
}

// Window radius per block from the darkest 3 × 3 neighbourhood.  P: bw, bh, table[5], scale
@compute @workgroup_size(256)
fn dn_radii(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let bw = u32(P[0]);
    let bh = u32(P[1]);
    if (i >= bw * bh) { return; }
    let bx = i % bw;
    let by = i / bw;
    var m = 3.4028235e38;
    for (var yy = select(by - 1u, 0u, by == 0u); yy <= min(by + 1u, bh - 1u); yy++) {
        for (var xx = select(bx - 1u, 0u, bx == 0u); xx <= min(bx + 1u, bw - 1u); xx++) {
            m = min(m, A[yy * bw + xx]);
        }
    }
    var r = P[6];
    if (m < 150.0) { r = P[2]; } else if (m < 300.0) { r = P[3]; } else if (m < 500.0) { r = P[4]; } else if (m < 700.0) { r = P[5]; }
    let scale = u32(P[7]);
    O[i] = f32(max((u32(r) + scale - 1u) / scale, 1u));
}

fn noise_var(c: u32, v: f32, base: u32) -> f32 {
    return max(P[base + c] + P[base + 3u + c] * abs(v) + P[base + 6u + c] * v * v, 1e-3);
}

// Bilateral filter without spatial weight, rows first … first + rows.
// A = t, B = radii.  P: w, h, block, bw, ns, alpha, first, rows, nm[9] (k · 3 + c from 8)
@compute @workgroup_size(256)
fn dn_bilateral(@builtin(global_invocation_id) id: vec3<u32>) {
    let k = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    if (k >= w * u32(P[7])) { return; }
    let x = k % w;
    let y = u32(P[6]) + k / w;
    if (y >= h) { return; }
    let block = u32(P[2]);
    let r = u32(B[(y / block) * u32(P[3]) + x / block]);
    let ns = P[4];
    let ci = (y * w + x) * 3u;
    let c = vec3<f32>(A[ci], A[ci + 1u], A[ci + 2u]);
    let inv = vec3<f32>(ns / noise_var(0u, c.x, 8u), ns / noise_var(1u, c.y, 8u), ns / noise_var(2u, c.z, 8u));
    let sub = r > 3u;
    var acc = vec3<f32>(0.0);
    var ws = 0.0;
    let y0 = select(y - r, 0u, y < r);
    let x_start = select(x - r, 0u, x < r);
    let x_end = min(x + r, w - 1u);
    for (var yy = y0; yy <= min(y + r, h - 1u); yy++) {
        var xx = x_start;
        if (sub && (x_start + yy) % 2u != (x + y) % 2u) { xx = x_start + 1u; }
        for (; xx <= x_end; xx += select(1u, 2u, sub)) {
            let qi = (yy * w + xx) * 3u;
            let q = vec3<f32>(A[qi], A[qi + 1u], A[qi + 2u]);
            let d = q - c;
            let arg = d.x * d.x * inv.x + d.y * d.y * inv.y + d.z * d.z * inv.z;
            if (arg < 8.0) {
                let wt = exp(-arg);
                ws += wt;
                acc += wt * q;
            }
        }
    }
    let alpha = P[5];
    for (var ch = 0u; ch < 3u; ch++) {
        var v = c[ch];
        if (ws > 0.0) { v = acc[ch] / ws; }
        O[ci + ch] = alpha * v + (1.0 - alpha) * c[ch];
    }
}

fn med5(a0: f32, a1: f32, a2: f32, a3: f32, a4: f32) -> f32 {
    // median of five: the third smallest
    let lo1 = min(a0, a1);
    let hi1 = max(a0, a1);
    let lo2 = min(a2, a3);
    let hi2 = max(a2, a3);
    // drop the smallest of the four smaller-pair minima and the largest maxima
    let a = max(lo1, lo2);
    let b = min(hi1, hi2);
    // median of a, b, a4
    return max(min(a, b), min(max(a, b), a4));
}

fn shifted(x: u32, y: u32, c: u32, w: u32) -> f32 {
    return A[(y * w + x) * 3u + c] + P[2];
}

// Cross median per channel (border copied), values + lin_shift.  A = t.  P: w, h, shift
@compute @workgroup_size(256)
fn dn_median(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    if (i >= w * h) { return; }
    let x = i % w;
    let y = i / w;
    for (var c = 0u; c < 3u; c++) {
        if (x == 0u || y == 0u || x == w - 1u || y == h - 1u) {
            O[i * 3u + c] = shifted(x, y, c, w);
        } else {
            O[i * 3u + c] = med5(shifted(x, y, c, w), shifted(x - 1u, y, c, w), shifted(x + 1u, y, c, w), shifted(x, y - 1u, c, w), shifted(x, y + 1u, c, w));
        }
    }
}

// Edge strength from the medians (0 at the border).  A = med.  P: w, h, nm0[3], nm1[3]
@compute @workgroup_size(256)
fn dn_edges(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    if (i >= w * h) { return; }
    let x = i % w;
    let y = i / w;
    if (x == 0u || y == 0u || x == w - 1u || y == h - 1u) { O[i] = 0.0; return; }
    var gh = 0.0;
    var gv = 0.0;
    for (var c = 0u; c < 3u; c++) {
        let s = P[2u + c] + P[5u + c] * A[i * 3u + c];
        let dh = (A[(i - 1u) * 3u + c] - A[(i + 1u) * 3u + c]) / s;
        let dv = (A[(i - w) * 3u + c] - A[(i + w) * 3u + c]) / s;
        gh = max(gh, dh * dh);
        gv = max(gv, dv * dv);
    }
    O[i] = sqrt((gh + gv) / 2.0);
}

// Recursion factor per pixel.  A = e.  P: w, h, strength, locality, decay, scale
@compute @workgroup_size(256)
fn dn_factors(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    if (i >= w * h) { return; }
    let x = i % w;
    let y = i / w;
    var ee = A[i];
    if (!(x == 0u || y == 0u || x == w - 1u || y == h - 1u)) {
        ee = 0.2 * (A[i] + A[i - 1u] + A[i + 1u] + A[i - w] + A[i + w]);
    }
    let s = P[2];
    let base = P[4] * max((1.0 - tanh(P[3] * ee) - s) / (1.0 - s), 0.0);
    var v = 1.0;
    for (var k = 0u; k < u32(P[5]); k++) { v *= base; }
    O[i] = v;
}

// Edge-guided bidirectional recursive averaging along lines (one thread per line).
// A = image (3 ch), B = factors, O = result, O2 = forward normaliser.  P: length, lines, along stride, line stride
@compute @workgroup_size(256)
fn dn_lines(@builtin(global_invocation_id) id: vec3<u32>) {
    let line = lin(id);
    let n = u32(P[0]);
    if (line >= u32(P[1])) { return; }
    let along = u32(P[2]);
    let first = line * u32(P[3]);
    var pf = vec3<f32>(0.0);
    var pn = 0.0;
    for (var x = 0u; x < n; x++) {
        let p = first + x * along;
        let a = B[p];
        let nf = 1.0 + a * pn;
        pn = nf;
        O2[p] = nf;
        let f = vec3<f32>(A[p * 3u], A[p * 3u + 1u], A[p * 3u + 2u]) + a * pf;
        pf = f;
        O[p * 3u] = f.x;
        O[p * 3u + 1u] = f.y;
        O[p * 3u + 2u] = f.z;
    }
    var pb = vec3<f32>(0.0);
    var pnb = 0.0;
    for (var k = 0u; k < n; k++) {
        let p = first + (n - 1u - k) * along;
        let a = B[p];
        let nb = 1.0 + a * pnb;
        pnb = nb;
        let denom = O2[p] + nb - 1.0;
        let i = vec3<f32>(A[p * 3u], A[p * 3u + 1u], A[p * 3u + 2u]);
        let b = i + a * pb;
        pb = b;
        let f = vec3<f32>(O[p * 3u], O[p * 3u + 1u], O[p * 3u + 2u]);
        let r = (f + b - i) / denom;
        O[p * 3u] = r.x;
        O[p * 3u + 1u] = r.y;
        O[p * 3u + 2u] = r.z;
    }
}

// Luminance.  A = t.  P: n, wl[3]
@compute @workgroup_size(256)
fn dn_luma(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= u32(P[0])) { return; }
    O[i] = P[1] * A[i * 3u] + P[2] * A[i * 3u + 1u] + P[3] * A[i * 3u + 2u];
}

// One Perona-Malik step; P[2] = 1: conductivity from the noise model inm (P[3..6]), else 1 / (1 + d²/4).  A = l.
// P: w, h, mode, inm[3]
@compute @workgroup_size(256)
fn dn_diffuse(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    let w = u32(P[0]);
    let h = u32(P[1]);
    if (i >= w * h) { return; }
    let x = i % w;
    let y = i / w;
    let u = A[i];
    if (x == 0u || y == 0u || x == w - 1u || y == h - 1u) { O[i] = u; return; }
    let nb = array<f32, 4>(A[i - 1u], A[i + 1u], A[i - w], A[i + w]);
    var s = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let d = nb[k] - u;
        var g = 1.0 / (1.0 + d * d / 4.0);
        if (P[2] == 1.0) {
            let sd = P[3] + P[4] * u + P[5] * u * u;
            g = 1.0 / (1.0 + d * d / max(sd * sd, 1e-6));
        }
        s += g * d;
    }
    O[i] = u + 0.25 * s;
}

// Base × detail quotient back to linear values.  A = base, B = t, C = l_ad.
// P: n, wl[3], eps, mix, cmix, strength, sg[3]
@compute @workgroup_size(256)
fn dn_combine(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = lin(id);
    if (i >= u32(P[0])) { return; }
    let wl = vec3<f32>(P[1], P[2], P[3]);
    let eps = P[4];
    let mix_l = P[5];
    let cmix = P[6];
    let strength = P[7];
    let b = vec3<f32>(A[i * 3u], A[i * 3u + 1u], A[i * 3u + 2u]);
    let tp = vec3<f32>(B[i * 3u], B[i * 3u + 1u], B[i * 3u + 2u]);
    let lb = max(wl.x * b.x + wl.y * b.y + wl.z * b.z, 0.0) + eps;
    let r = (C[i] + eps) / lb;
    let r_raw = (max(wl.x * tp.x, 0.0) + max(wl.y * tp.y, 0.0) + max(wl.z * tp.z, 0.0) + eps) / lb;
    let m = mix_l * r + (1.0 - mix_l) * r_raw;
    for (var c = 0u; c < 3u; c++) {
        var x = m;
        if (cmix > 0.0) {
            let rcc = (3.0 * max(wl[c] * tp[c], 0.0) + eps) / (3.0 * wl[c] * b[c] + eps);
            x = cmix * rcc + (1.0 - cmix) * m;
        }
        O[i * 3u + c] = max(b[c], 0.0) * pow(max(x, 1e-6), strength) / P[8u + c];
    }
}
