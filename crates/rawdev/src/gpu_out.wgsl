// Output stage on the GPU (crates/rawdev/src/render.rs: Params::pixel / ausgabe, Stufe::maske in doc.rs).
// Matches the CPU version (reference) step by step: white balance/matrix, exposure, shadows/highlights/
// whites/blacks via the soft luminance map, sigmoid with hue preservation, sRGB, standard look,
// presence, gamut, black & white, encoding, camera look; result 16 bit (two values per u32).
//
// Shared layout as in gpu.wgsl: p = parameters, a…f = buffers; f is atomic u32 here (output).

@group(0) @binding(0) var<storage, read> p: array<f32>;
@group(0) @binding(1) var<storage, read_write> a: array<f32>;
@group(0) @binding(2) var<storage, read_write> b: array<f32>;
@group(0) @binding(3) var<storage, read_write> c: array<f32>;
@group(0) @binding(4) var<storage, read_write> d: array<f32>;
@group(0) @binding(5) var<storage, read_write> e: array<f32>;
@group(0) @binding(6) var<storage, read_write> f: array<atomic<u32>>;

const MITTELGRAU: f32 = 0.1845;
const LOG_MIN: f32 = -16.0;
const LOG_MAX: f32 = 8.0;
const TON_N: f32 = 8192.0;

// ---- Luminance map (Stufe::maske) ----------------------------------------------------
// aus_mask_summe: a = RGB (camera, after detail stage) → b = mean of log2(luminance) per block
//   p[0], p[1] = image width/height; p[2] = block k; p[3], p[4] = grid width/height; p[5..8] = luminance weights
@compute @workgroup_size(16, 16)
fn aus_mask_summe(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = i32(p[0]);
    let h = i32(p[1]);
    let k = i32(p[2]);
    let sw = i32(p[3]);
    let sh = i32(p[4]);
    let bx = i32(g.x);
    let by = i32(g.y);
    if (bx >= sw || by >= sh) { return; }
    let x0 = bx * k;
    let y0 = by * k;
    let x1 = min(x0 + k, w);
    let y1 = min(y0 + k, h);
    var s = 0.0;
    for (var y = y0; y < y1; y++) {
        for (var x = x0; x < x1; x++) {
            let i = u32(y * w + x);
            let l = p[5] * a[3u * i] + p[6] * a[3u * i + 1u] + p[7] * a[3u * i + 2u];
            s += log2(max(l, 1e-7));
        }
    }
    b[u32(by * sw + bx)] = s / f32(max((x1 - x0) * (y1 - y0), 1));
}

// box_blur horizontal (radius 2, edge clamped, fixed window size): a → b; p[0], p[1] = grid size
@compute @workgroup_size(16, 16)
fn aus_box_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = i32(p[0]);
    let h = i32(p[1]);
    let x = i32(g.x);
    let y = i32(g.y);
    if (x >= w || y >= h) { return; }
    var acc = 0.0;
    for (var t = -2; t <= 2; t++) {
        acc += a[u32(y * w + clamp(x + t, 0, w - 1))];
    }
    b[u32(y * w + x)] = acc / 5.0;
}

// box_blur vertical (radius 2, window shortened at the edge): a → b
@compute @workgroup_size(16, 16)
fn aus_box_v(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = i32(p[0]);
    let h = i32(p[1]);
    let x = i32(g.x);
    let y = i32(g.y);
    if (x >= w || y >= h) { return; }
    let y0 = max(y - 2, 0);
    let y1 = min(y + 2, h - 1);
    var acc = 0.0;
    for (var yy = y0; yy <= y1; yy++) {
        acc += a[u32(yy * w + x)];
    }
    b[u32(y * w + x)] = acc / f32(y1 - y0 + 1);
}

// ---- Noise brake: base layer (develop/src/lift.rs base_layer) -----------------------------
// Edge-preserving base layer: guided filter of each channel with the luminance as guide, regularised by the
// luminance noise model (estimated on the CPU from the small luminance d). Above 4 MP at half size
// (2×2 mean, radius halved), interpolated back in aus_pixel. Vector buffers hold 4 values per pixel.

// aus_bb_klein: a = RGB (full) → b = (R, G, B, Y), c = (R·Y, G·Y, B·Y, Y·Y), d = Y; p[0], p[1] = small size,
// p[2] = full width, p[3] = factor (1 or 2)
@compute @workgroup_size(16, 16)
fn aus_bb_klein(@builtin(global_invocation_id) g: vec3<u32>) {
    let sw = u32(p[0]);
    let sh = u32(p[1]);
    let w = u32(p[2]);
    if (g.x >= sw || g.y >= sh) { return; }
    var v = vec3<f32>(0.0);
    if (p[3] > 1.5) {
        let i00 = (2u * g.y * w + 2u * g.x) * 3u;
        let i10 = i00 + 3u;
        let i01 = i00 + 3u * w;
        let i11 = i01 + 3u;
        // no writes at a variable index into local vectors (DirectX/FXC)
        v = vec3<f32>(
            0.25 * (a[i00] + a[i10] + a[i01] + a[i11]),
            0.25 * (a[i00 + 1u] + a[i10 + 1u] + a[i01 + 1u] + a[i11 + 1u]),
            0.25 * (a[i00 + 2u] + a[i10 + 2u] + a[i01 + 2u] + a[i11 + 2u]));
    } else {
        let i = (g.y * w + g.x) * 3u;
        v = vec3<f32>(a[i], a[i + 1u], a[i + 2u]);
    }
    let yl = 0.2126 * v.x + 0.7152 * v.y + 0.0722 * v.z;
    let o = g.y * sw + g.x;
    b[4u * o] = v.x;
    b[4u * o + 1u] = v.y;
    b[4u * o + 2u] = v.z;
    b[4u * o + 3u] = yl;
    c[4u * o] = v.x * yl;
    c[4u * o + 1u] = v.y * yl;
    c[4u * o + 2u] = v.z * yl;
    c[4u * o + 3u] = yl * yl;
    d[o] = yl;
}

// box mean horizontal / vertical of a vector buffer (window shortened at the edge): a → b; p[0], p[1] = size,
// p[2] = radius
@compute @workgroup_size(16, 16)
fn aus_bb_box_h(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = i32(p[0]);
    let h = i32(p[1]);
    let r = i32(p[2]);
    let x = i32(g.x);
    let y = i32(g.y);
    if (x >= w || y >= h) { return; }
    let x0 = max(x - r, 0);
    let x1 = min(x + r + 1, w);
    var acc = vec4<f32>(0.0);
    for (var t = x0; t < x1; t++) {
        let k = 4u * u32(y * w + t);
        acc += vec4<f32>(a[k], a[k + 1u], a[k + 2u], a[k + 3u]);
    }
    let o = 4u * u32(y * w + x);
    let m = acc / f32(x1 - x0);
    b[o] = m.x;
    b[o + 1u] = m.y;
    b[o + 2u] = m.z;
    b[o + 3u] = m.w;
}

@compute @workgroup_size(16, 16)
fn aus_bb_box_v(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = i32(p[0]);
    let h = i32(p[1]);
    let r = i32(p[2]);
    let x = i32(g.x);
    let y = i32(g.y);
    if (x >= w || y >= h) { return; }
    let y0 = max(y - r, 0);
    let y1 = min(y + r + 1, h);
    var acc = vec4<f32>(0.0);
    for (var t = y0; t < y1; t++) {
        let k = 4u * u32(t * w + x);
        acc += vec4<f32>(a[k], a[k + 1u], a[k + 2u], a[k + 3u]);
    }
    let o = 4u * u32(y * w + x);
    let m = acc / f32(y1 - y0);
    b[o] = m.x;
    b[o + 1u] = m.y;
    b[o + 2u] = m.z;
    b[o + 3u] = m.w;
}

// aus_bb_ab: coefficients of the guided filter, in place: a = box means (R, G, B, Y) → (aR, aG, aB, 0),
// b = box means (R·Y, G·Y, B·Y, Y·Y) → (bR, bG, bB, 0); p[0], p[1] = size, p[2] = k, p[3], p[4] = noise model a, b
@compute @workgroup_size(16, 16)
fn aus_bb_ab(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = u32(p[0]);
    let h = u32(p[1]);
    if (g.x >= w || g.y >= h) { return; }
    let o = 4u * (g.y * w + g.x);
    let mu = vec4<f32>(a[o], a[o + 1u], a[o + 2u], a[o + 3u]);
    let cy = vec4<f32>(b[o], b[o + 1u], b[o + 2u], b[o + 3u]);
    let var_y = max(cy.w - mu.w * mu.w, 0.0);
    let eps = p[2] * (p[3] * max(mu.w, 0.0) + p[4]);
    let ai = (cy.xyz - mu.xyz * mu.w) / (var_y + eps);
    let bi = mu.xyz - ai * mu.w;
    a[o] = ai.x;
    a[o + 1u] = ai.y;
    a[o + 2u] = ai.z;
    b[o] = bi.x;
    b[o + 1u] = bi.y;
    b[o + 2u] = bi.z;
    a[o + 3u] = 0.0;
    b[o + 3u] = 0.0;
}

// aus_bb_basis: base = mean(a)·Y + mean(b), in place into a; c = Y; p[0], p[1] = size
@compute @workgroup_size(16, 16)
fn aus_bb_basis(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = u32(p[0]);
    let h = u32(p[1]);
    if (g.x >= w || g.y >= h) { return; }
    let i = g.y * w + g.x;
    let o = 4u * i;
    let yl = c[i];
    for (var ch = 0u; ch < 3u; ch++) {
        a[o + ch] = a[o + ch] * yl + b[o + ch];
    }
}

// base layer at full-resolution pixel (x, y) from buffer e (4 values per pixel, size p[59] × p[60], factor p[58])
fn brake_base(x: i32, y: i32, w: i32) -> vec3<f32> {
    let sw = i32(p[59]);
    let sh = i32(p[60]);
    if (p[58] < 1.5) {
        let o = 4u * u32(y * w + x);
        return vec3<f32>(e[o], e[o + 1u], e[o + 2u]);
    }
    let fy = clamp((f32(y) - 0.5) / 2.0, 0.0, f32(sh - 1));
    let y0 = i32(floor(fy));
    let ty = fy - f32(y0);
    let y1 = min(y0 + 1, sh - 1);
    let fx = clamp((f32(x) - 0.5) / 2.0, 0.0, f32(sw - 1));
    let x0 = i32(floor(fx));
    let tx = fx - f32(x0);
    let x1 = min(x0 + 1, sw - 1);
    let k00 = 4u * u32(y0 * sw + x0);
    let k10 = 4u * u32(y0 * sw + x1);
    let k01 = 4u * u32(y1 * sw + x0);
    let k11 = 4u * u32(y1 * sw + x1);
    let top = vec3<f32>(e[k00], e[k00 + 1u], e[k00 + 2u]) * (1.0 - tx) + vec3<f32>(e[k10], e[k10 + 1u], e[k10 + 2u]) * tx;
    let bot = vec3<f32>(e[k01], e[k01 + 1u], e[k01 + 2u]) * (1.0 - tx) + vec3<f32>(e[k11], e[k11 + 1u], e[k11 + 2u]) * tx;
    return top * (1.0 - ty) + bot * ty;
}

// ---- Pixel ------------------------------------------------------------------------------

fn sm(a0: f32, b0: f32, x: f32) -> f32 {
    let t = clamp((x - a0) / (b0 - a0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn ton_eval(x: f32) -> f32 {
    // table in c (8193 values)
    if (x <= 0.0) { return c[0] * min(max(x, 0.0) / exp2(LOG_MIN), 1.0); }
    let l = log2(x);
    if (l <= LOG_MIN) { return c[0] * x / exp2(LOG_MIN); }
    let t = min((l - LOG_MIN) / (LOG_MAX - LOG_MIN) * TON_N, TON_N - 1e-3);
    let i = u32(t);
    let fr = t - f32(i);
    return c[i] * (1.0 - fr) + c[i + 1u] * fr;
}

fn desaturate_negative(v: vec3<f32>) -> vec3<f32> {
    let avg = max((v.x + v.y + v.z) / 3.0, 0.0);
    let mn = min(v.x, min(v.y, v.z));
    var fk = 1.0;
    if (mn < 0.0) { fk = -avg / (mn - avg); }
    return vec3<f32>(avg) + fk * (v - vec3<f32>(avg));
}

// (min, mid, max) as channel indices
fn channel_order(v: vec3<f32>) -> vec3<u32> {
    if (v.x >= v.y) {
        if (v.y > v.z) { return vec3<u32>(2u, 1u, 0u); }
        if (v.z > v.x) { return vec3<u32>(1u, 0u, 2u); }
        if (v.z > v.y) { return vec3<u32>(1u, 2u, 0u); }
        return vec3<u32>(2u, 1u, 0u);
    }
    if (v.x >= v.z) { return vec3<u32>(2u, 0u, 1u); }
    if (v.z > v.y) { return vec3<u32>(0u, 1u, 2u); }
    return vec3<u32>(0u, 2u, 1u);
}

fn preserve_hue_and_energy(pin: vec3<f32>, per: vec3<f32>, o3: vec3<u32>, hp: f32) -> vec3<f32> {
    let mn = o3.x;
    let md = o3.y;
    let mx = o3.z;
    let chroma = pin[mx] - pin[mn];
    var midscale = 0.0;
    if (chroma != 0.0) { midscale = (pin[md] - pin[mn]) / chroma; }
    let full = per[mn] + (per[mx] - per[mn]) * midscale;
    let naive_mid = (1.0 - hp) * per[md] + hp * full;
    let per_energy = per.x + per.y + per.z;
    let naive_energy = per[mn] + naive_mid + per[mx];
    let mm = pin[mn] + pin[md];
    var blend = 0.0;
    if (mm != 0.0) { blend = 2.0 * pin[mn] / mm; }
    let target_e = blend * per_energy + (1.0 - blend) * naive_energy;
    var wmn = 0.0;
    var wmd = 0.0;
    var wmx = 0.0;
    if (naive_mid <= per[md]) {
        let cm = ((1.0 - hp) * per[md] + hp * (midscale * per[mx] + (1.0 - midscale) * (target_e - per[mx]))) / (1.0 + hp * (1.0 - midscale));
        wmn = target_e - per[mx] - cm;
        wmd = cm;
        wmx = per[mx];
    } else {
        let cm = ((1.0 - hp) * per[md] + hp * (per[mn] * (1.0 - midscale) + midscale * (target_e - per[mn]))) / (1.0 + hp * midscale);
        wmn = per[mn];
        wmd = cm;
        wmx = target_e - per[mn] - cm;
    }
    // without writes at a variable index (DirectX/FXC on Windows cannot do that for local vectors)
    return vec3<f32>(kanal_wert(0u, mn, md, wmn, wmd, wmx), kanal_wert(1u, mn, md, wmn, wmd, wmx), kanal_wert(2u, mn, md, wmn, wmd, wmx));
}

fn kanal_wert(k: u32, mn: u32, md: u32, wmn: f32, wmd: f32, wmx: f32) -> f32 {
    return select(select(wmx, wmd, k == md), wmn, k == mn);
}

fn srgb_oetf(v: f32) -> f32 {
    if (v <= 0.0031308) { return 12.92 * v; }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

// 3D table d (standard look, 33³ absolute values, in square-root space) trilinear
fn std_look(cc: vec3<f32>) -> vec3<f32> {
    if (cc.x < 0.0 || cc.y < 0.0 || cc.z < 0.0 || cc.x > 1.0 || cc.y > 1.0 || cc.z > 1.0) { return cc; }
    let n = 33;
    let m = f32(n - 1);
    let pp = sqrt(cc) * m;
    let i = vec3<i32>(min(i32(pp.x), n - 2), min(i32(pp.y), n - 2), min(i32(pp.z), n - 2));
    let fr = pp - vec3<f32>(f32(i.x), f32(i.y), f32(i.z));
    var o = vec3<f32>(0.0);
    for (var ia = 0; ia < 2; ia++) {
        let wa = select(1.0 - fr.x, fr.x, ia == 1);
        for (var ib = 0; ib < 2; ib++) {
            let wb = select(1.0 - fr.y, fr.y, ib == 1);
            for (var id = 0; id < 2; id++) {
                let wd = select(1.0 - fr.z, fr.z, id == 1);
                let k = u32(((i.x + ia) * n + i.y + ib) * n + i.z + id) * 3u;
                let w = wa * wb * wd;
                o += w * vec3<f32>(d[k], d[k + 1u], d[k + 2u]);
            }
        }
    }
    return o;
}

// node of the camera look table at grid position (x, y, z), as a difference
fn kamera_look_node(off: u32, n: i32, x: i32, y: i32, z: i32) -> vec3<f32> {
    let k = u32((x * n + y) * n + z) * 3u;
    return vec3<f32>(d[off + k], d[off + k + 1u], d[off + k + 2u]);
}

// camera look (n³ differences, in d after the standard look from offset p[61]) on encoded sRGB; p[16] = n,
// p[62] = 1: tetrahedral interpolation (learned looks), otherwise trilinear
fn kamera_look(cc: vec3<f32>) -> vec3<f32> {
    let off = u32(p[61]);
    let n = i32(p[16]);
    let m = f32(n - 1);
    let pp = clamp(cc, vec3<f32>(0.0), vec3<f32>(1.0)) * m;
    let i = vec3<i32>(min(i32(pp.x), n - 2), min(i32(pp.y), n - 2), min(i32(pp.z), n - 2));
    let fr = pp - vec3<f32>(f32(i.x), f32(i.y), f32(i.z));
    if (p[62] > 0.5) {
        let c0 = clamp(cc, vec3<f32>(0.0), vec3<f32>(1.0));
        let r = fr.x;
        let g = fr.y;
        let b = fr.z;
        let n000 = kamera_look_node(off, n, i.x, i.y, i.z);
        let n111 = kamera_look_node(off, n, i.x + 1, i.y + 1, i.z + 1);
        var t = vec3<f32>(0.0);
        if (r >= g && g >= b) {
            t = (1.0 - r) * n000 + (r - g) * kamera_look_node(off, n, i.x + 1, i.y, i.z) + (g - b) * kamera_look_node(off, n, i.x + 1, i.y + 1, i.z) + b * n111;
        } else if (r >= b && b > g) {
            t = (1.0 - r) * n000 + (r - b) * kamera_look_node(off, n, i.x + 1, i.y, i.z) + (b - g) * kamera_look_node(off, n, i.x + 1, i.y, i.z + 1) + g * n111;
        } else if (b > r && r >= g) {
            t = (1.0 - b) * n000 + (b - r) * kamera_look_node(off, n, i.x, i.y, i.z + 1) + (r - g) * kamera_look_node(off, n, i.x + 1, i.y, i.z + 1) + g * n111;
        } else if (g > r && r >= b) {
            t = (1.0 - g) * n000 + (g - r) * kamera_look_node(off, n, i.x, i.y + 1, i.z) + (r - b) * kamera_look_node(off, n, i.x + 1, i.y + 1, i.z) + b * n111;
        } else if (g >= b && b > r) {
            t = (1.0 - g) * n000 + (g - b) * kamera_look_node(off, n, i.x, i.y + 1, i.z) + (b - r) * kamera_look_node(off, n, i.x, i.y + 1, i.z + 1) + r * n111;
        } else {
            t = (1.0 - b) * n000 + (b - g) * kamera_look_node(off, n, i.x, i.y, i.z + 1) + (g - r) * kamera_look_node(off, n, i.x, i.y + 1, i.z + 1) + r * n111;
        }
        return clamp(c0 + t, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    var o = cc;
    for (var ia = 0; ia < 2; ia++) {
        let wa = select(1.0 - fr.x, fr.x, ia == 1);
        for (var ib = 0; ib < 2; ib++) {
            let wb = select(1.0 - fr.y, fr.y, ib == 1);
            for (var id = 0; id < 2; id++) {
                let wd = select(1.0 - fr.z, fr.z, id == 1);
                let k = u32(((i.x + ia) * n + i.y + ib) * n + i.z + id) * 3u;
                let w = wa * wb * wd;
                o += w * vec3<f32>(d[off + k], d[off + k + 1u], d[off + k + 2u]);
            }
        }
    }
    return clamp(o, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Parameters (p): 0 w, 1 h, 2 k, 3 sw, 4 sh, 5..7 luminance of the camera map, 8 ev, 9 shadows, 10 highlights,
// 11 whites, 12 blacks, 13 saturation, 14 vibrance, 15 mono, 16 look_n (0 = no look), 17 look_amount,
// 18 has std look, 19 hue preservation, 20 saturation of the curve, 21..23 lum (working space), 24..32 M (row by row),
// 33..41 ws_srgb, 42 unused, 43 dehaze on, 44..46 white normalisation, 47..49 haze colour, 50 black point,
// 51 white point, 52 signed strength, 53 lower bound of the transmission, 84..86 white renormalisation, 87 exponent of the haze share,
// 54 noise brake on, 55/56 exponents of luminance/colour detail, 57 exposure slider (EV), 58 factor of the base
// layer (1 or 2), 59/60 its width/height, 61 offset of the camera look in d, 88 narrow shadows/highlights zones (process 3).
// 42 contrast of a finished image (with 93), 93 finished image: contrast around middle gray instead of the tone curve
// (render.rs contrast_finished), 94 input a holds only the rectangle the kernel covers (a window of the stage, see `at`),
// 95 offset of the Fill Light field in d (0 = off, see `fill_gain`).
// a = RGB (camera), b = map (grid; for the _teq entry points the packed tone equalizer), c = tone curve, d = standard look + camera look, e = noise-brake base layer,
// f = output

// exposure correction (EV) of the equalizer (render.rs Params::equalizer): xl = log2 luminance of the pixel relative
// to middle gray, mk = luminance map
fn equalizer(xl: f32, mk: f32) -> f32 {
    return equalizer_without_blacks(xl, mk) + blacks_ev(xl);
}

// the equalizer without the blacks slider (blacks_scale applies it)
fn equalizer_without_blacks(xl: f32, mk: f32) -> f32 {
    var ev = 0.0;
    if (p[9] != 0.0 || p[10] != 0.0) {
        let u = mk + p[8] - log2(MITTELGRAU);
        if (p[88] != 0.0) {
            // process 3: narrow zones (render.rs tone_zones)
            let ws = sm(-9.0, -5.0, u) * (1.0 - sm(-2.5, -0.3, u));
            let wh = sm(-0.3, 2.0, u);
            let gh = select(1.5, 2.5, p[10] < 0.0);
            ev += 1.6 * p[9] * ws + gh * p[10] * wh;
        } else {
            let ws = sm(-9.0, -5.0, u) * (1.0 - sm(-2.5, 0.5, u));
            let wh = sm(-0.8, 1.6, u);
            ev += 1.6 * p[9] * ws + 1.5 * p[10] * wh;
        }
    }
    if (p[11] != 0.0) { ev += 1.1 * p[11] * sm(0.3, 2.8, xl); }
    return ev;
}

// blacks: soft black-point offset (render.rs blacks_ev), slider p[12]
fn blacks_ev(xl: f32) -> f32 {
    if (p[12] == 0.0) { return 0.0; }
    let r = 0.12 * abs(p[12]) * exp2(-max(xl, -40.0)) * (1.0 - sm(-2.0, 1.0, xl));
    if (p[12] < 0.0) { return -log2(1.0 + r); }
    return log2(0.5 * (1.0 + sqrt(1.0 + 4.0 * r)));
}

// gain of the equalizer on the scene pixel v with the noise-robust blacks (blacks.rs scale): ev0 = EV without blacks.
// Lifted blacks amplify the colour of a pixel with a negative channel only like a pixel as bright as its noise.
fn blacks_scale(v: vec3<f32>, ev0: f32) -> vec3<f32> {
    let y = p[21] * v.x + p[22] * v.y + p[23] * v.z;
    let neg = max(-min(v.x, min(v.y, v.z)), 0.0);
    let k = ev0 + blacks_ev(log2(max(y, 1e-9) / MITTELGRAU));
    if (p[12] <= 0.0 || neg == 0.0) {
        if (k == 0.0) { return v; }
        return v * exp2(k);
    }
    let gc = exp2(ev0 + blacks_ev(log2(max(max(y, 0.0) + neg, 1e-9) / MITTELGRAU)));
    if (y <= 0.0) { return v * gc; }
    return v * gc + vec3<f32>((exp2(k) - gc) * y);
}

// ---- tone equalizer (develop/src/tone_eq.rs Apply::gain, packed by Apply::pack) ----
// b = [offset of the second pack (0 = none), first pack, second pack]: the tone equalizer's own sliders and/or
// Shadows/Highlights of process 3 (each with its own mask, render.rs ToneMasks); both gains from the same pixel.
// Header of a pack at o, indices as tone_eq.rs PACK_*: 0 gw, 1 gh, 2 cell, 3 log2 white, 4 brightness floor, 5 x0,
// 6 y0, 7 step, 8 exposure offset, 9 compensation on, 10 mask exposure, 11 mask contrast, 12 amount, 13 offset of a,
// 14 offset of b, 15 offset of the fine-adjustment table (0 = none), 16 its length, 17 offset of the added table
// (0 = none), 18 its length, 19 its lower end in EV, 20 offset of the cell means of the detail limit, 21 detail
// limit on, 22 its width σ, 23/24 range width τ and reach (cells) of its local mean, 25 the added table counts for
// the noise brake, 26 its 1/κ², 27 mid level on, 28–31 its σ, τ, reach (blocks) and 1/κ², 32 offset of the block
// means, 33/34 their grid size, 35 block size in analysed pixels, 36 offset of the block spreads, 37 their 1/κ², 38
// κ² of the mid level's texture gate, 39 coarse level on, 40–43 its σ, τ, reach (blocks) and 1/κ², 44 its inner 1/κ²,
// 45 offset of its block means, 46/47 their grid size, 48 block size in analysed pixels, 49 offset of its block
// spreads, 50 zone EV from which up the added table decides by the coarse level, 51 weight of the pixel itself in
// the coarse level's mean (offsets relative to o).
// Tables: 512 entries per EV.
fn teq_table(off: u32, len: u32, t: f32) -> f32 {
    let tt = clamp(t, 0.0, f32(len - 1u));
    let i = min(u32(tt), len - 2u);
    let f = tt - f32(i);
    return b[off + i] + f * (b[off + i + 1u] - b[off + i]);
}
// local mean of one level of the detail limit (tone_eq.rs Grid::local_mean; level 0 fine: cell means, 1 mid and 2
// coarse: block means): the means within the reach, tent over the distance times the likeness to the pixel,
// 1 / (1 + ((g − l)/τ)²)²; blocks a hard edge crosses hardly count; (mean, spread)
fn teq_local_mean(o: u32, level: u32, fx0: f32, fy0: f32, l: f32) -> vec2<f32> {
    // level parameters (tone_eq.rs Grid::scale; mid: blocks of MID_CELLS, coarse: COARSE_CELLS cells)
    var off = o + u32(b[o + 20u]);
    var gw = i32(b[o]);
    var gh = i32(b[o + 1u]);
    var cell = b[o + 2u];
    var r = b[o + 24u];
    var inv_tau = 1.0 / b[o + 23u];
    var spread_off = 0u;
    var inner = 0.0;
    var self_w = 0.0;
    if (level == 1u) {
        off = o + u32(b[o + 32u]);
        gw = i32(b[o + 33u]);
        gh = i32(b[o + 34u]);
        cell = b[o + 35u];
        r = b[o + 30u];
        inv_tau = 1.0 / b[o + 29u];
        spread_off = o + u32(b[o + 36u]);
        inner = b[o + 37u];
    } else if (level == 2u) {
        off = o + u32(b[o + 45u]);
        gw = i32(b[o + 46u]);
        gh = i32(b[o + 47u]);
        cell = b[o + 48u];
        r = b[o + 42u];
        inv_tau = 1.0 / b[o + 41u];
        spread_off = o + u32(b[o + 49u]);
        inner = b[o + 44u];
        self_w = b[o + 51u];
    }
    let fx = clamp(fx0 / cell - 0.5, 0.0, f32(gw - 1));
    let fy = clamp(fy0 / cell - 0.5, 0.0, f32(gh - 1));
    let xa = i32(max(ceil(fx - r), 0.0));
    let xb = min(i32(floor(fx + r)), gw - 1);
    let ya = i32(max(ceil(fy - r), 0.0));
    let yb = min(i32(floor(fy + r)), gh - 1);
    var sw = 0.0;
    var sg = 0.0;
    var sgg = 0.0;
    for (var cy = ya; cy <= yb; cy++) {
        let wy = 1.0 - abs(f32(cy) - fy) / r;
        if (wy <= 0.0) { continue; }
        for (var cx = xa; cx <= xb; cx++) {
            let wx = 1.0 - abs(f32(cx) - fx) / r;
            if (wx <= 0.0) { continue; }
            let g = b[off + u32(cy * gw + cx)];
            let t = (g - l) * inv_tau;
            let q = 1.0 / (1.0 + t * t);
            var w = wx * wy * q * q;
            if (level > 0u && inner > 0.0) {
                // blocks a hard edge crosses hardly count (tone_eq.rs DetailLevel::inner_inv_kappa2)
                let u = b[spread_off + u32(cy * gw + cx)] * inner;
                w = w / (1.0 + u * u);
            }
            sw += w;
            sg += w * g;
            sgg += w * g * g;
        }
    }
    // the pixel itself counts with its weight (coarse level, tone_eq.rs DetailLevel::self_weight)
    sw += self_w;
    sg += self_w * l;
    sgg += self_w * l * l;
    if (sw > 1e-6) {
        let m = sg / sw;
        return vec2<f32>(m, max(sgg / sw - m * m, 0.0));
    }
    return vec2<f32>(l, 0.0);
}
// the detail of l at one level (tone_eq.rs Grid::level_detail): deviation from the local mean, softly limited (width
// σ), divided by 1 + (spread/κ²)²; (detail, spread)
fn teq_level_detail(o: u32, level: u32, px: f32, py: f32, l: f32) -> vec2<f32> {
    let ms = teq_local_mean(o, level, px, py, l);
    let d = l - ms.x;
    var sigma = b[o + 22u];
    var inv_k2 = b[o + 26u];
    if (level == 1u) { sigma = b[o + 28u]; inv_k2 = b[o + 31u]; }
    if (level == 2u) { sigma = b[o + 40u]; inv_k2 = b[o + 43u]; }
    let t = d / sigma;
    let q = ms.y * inv_k2;
    return vec2<f32>((d / (1.0 + t * t)) / (1.0 + q * q), ms.y);
}
fn teq_coeff(off: u32, gw: i32, x0: i32, x1: i32, y0: i32, y1: i32, tx: f32, ty: f32) -> f32 {
    let top = b[off + u32(y0 * gw + x0)] * (1.0 - tx) + b[off + u32(y0 * gw + x1)] * tx;
    let bottom = b[off + u32(y1 * gw + x0)] * (1.0 - tx) + b[off + u32(y1 * gw + x1)] * tx;
    return top * (1.0 - ty) + bottom * ty;
}
// (x: whole correction, y: the added table alone) of the pack at o for pixel (x, y)
fn teq_ev(o: u32, x: i32, y: i32, cam: vec3<f32>) -> f32 {
    return teq_parts(o, x, y, cam).x;
}
fn teq_parts(o: u32, x: i32, y: i32, cam: vec3<f32>) -> vec2<f32> {
    let gw = i32(b[o]);
    let gh = i32(b[o + 1u]);
    let cell = b[o + 2u];
    // brightness: Euclidean norm, grey keeps its value (tone_eq.rs brightness)
    let lb = log2(max(sqrt((cam.x * cam.x + cam.y * cam.y + cam.z * cam.z) * (1.0 / 3.0)), b[o + 4u]));
    let fx = clamp((b[o + 5u] + (f32(x) + 0.5) * b[o + 7u]) / cell - 0.5, 0.0, f32(gw - 1));
    let fy = clamp((b[o + 6u] + (f32(y) + 0.5) * b[o + 7u]) / cell - 0.5, 0.0, f32(gh - 1));
    let x0 = i32(fx);
    let y0 = i32(fy);
    let x1 = min(x0 + 1, gw - 1);
    let y1 = min(y0 + 1, gh - 1);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let ca = teq_coeff(o + u32(b[o + 13u]), gw, x0, x1, y0, y1, tx, ty);
    let cb = teq_coeff(o + u32(b[o + 14u]), gw, x0, x1, y0, y1, tx, ty);
    let raw_zone = ca * lb + cb - b[o + 3u] + b[o + 8u];
    var zone = raw_zone;
    if (b[o + 9u] > 0.5) { zone = (raw_zone + b[o + 10u] + 4.0) * b[o + 11u] - 4.0; }
    var ev = 0.0;
    if (b[o + 15u] > 0.0) { ev += teq_table(o + u32(b[o + 15u]), u32(b[o + 16u]), (clamp(zone, -8.0, 0.0) + 8.0) * 512.0); }
    let a = b[o + 12u];
    if (a != 0.0) {
        // main slider (tone_eq.rs balance_ev)
        let pe = lb - b[o + 3u] + b[o + 8u];
        if (a > 0.0) {
            if (pe < -1.0 && zone < -1.0) { ev += a * (1.0 - sm(-4.5, -1.0, zone)) * (1.0 - sm(-4.0, -1.0, pe)); }
        } else {
            if (pe > -7.0 && zone > -6.5) { ev += a * sm(-6.5, -3.0, zone) * sm(-7.0, -4.0, pe); }
        }
    }
    var extra = 0.0;
    if (b[o + 17u] > 0.0) {
        // detail limit (tone_eq.rs Mask::ev_detail_limited): the pixel's deviation from the local mean (cell means),
        // softly limited, leaves the decision of the added table
        var decide = raw_zone;
        if (b[o + 21u] > 0.5) {
            // position in analysed pixels
            let px = b[o + 5u] + (f32(x) + 0.5) * b[o + 7u];
            let py = b[o + 6u] + (f32(y) + 0.5) * b[o + 7u];
            // tone_eq.rs Grid::limit_detail: fine level, then the mid level scaled by the texture gate
            let fd = teq_level_detail(o, 0u, px, py, lb);
            var dl = lb - fd.x;
            if (b[o + 27u] > 0.5) {
                let k2 = b[o + 38u];
                var gate = 1.0;
                if (k2 > 0.0) { gate = fd.y / (fd.y + k2); }
                dl = dl - teq_level_detail(o, 1u, px, py, dl).x * gate;
            }
            decide = ca * dl + cb - b[o + 3u] + b[o + 8u];
            if (b[o + 39u] > 0.5) {
                // coarse level above the split (tone_eq.rs ExtraCurve::ev_split): the table below the split by the
                // fine/mid decision, above it by the decision with the coarse level's detail taken out too
                let m = ca * dl + cb;
                let decide_c = m - teq_level_detail(o, 2u, px, py, m).x - b[o + 3u] + b[o + 8u];
                let s = b[o + 50u];
                let off = o + u32(b[o + 17u]);
                let n = u32(b[o + 18u]);
                let lo = b[o + 19u];
                extra = teq_table(off, n, (min(decide, s) - lo) * 512.0) + teq_table(off, n, (max(decide_c, s) - lo) * 512.0) - teq_table(off, n, (s - lo) * 512.0);
                ev += extra;
                return vec2<f32>(ev, extra);
            }
        }
        extra = teq_table(o + u32(b[o + 17u]), u32(b[o + 18u]), (decide - b[o + 19u]) * 512.0);
        ev += extra;
    }
    return vec2<f32>(ev, extra);
}
// brightening by the added tables that count for the noise brake (PACK_BRAKE, tone_eq.rs Apply::brightening_ev)
fn teq_brake_ev(x: i32, y: i32, cam: vec3<f32>) -> f32 {
    var e = 0.0;
    if (b[1u + 25u] > 0.5) { e += max(teq_parts(1u, x, y, cam).y, 0.0); }
    let o2 = u32(b[0]);
    if (o2 > 0u && b[o2 + 25u] > 0.5) { e += max(teq_parts(o2, x, y, cam).y, 0.0); }
    return e;
}
fn teq_gain(x: i32, y: i32, cam: vec3<f32>) -> f32 {
    var g = 1.0;
    let e1 = teq_ev(1u, x, y, cam);
    if (e1 != 0.0) { g = exp2(e1); }
    let o2 = u32(b[0]);
    if (o2 > 0u) {
        let e2 = teq_ev(o2, x, y, cam);
        if (e2 != 0.0) { g = g * exp2(e2); }
    }
    return g;
}

// ---- dehaze (develop/src/dehaze.rs, same operations) ----
const DH_EPS: f32 = 1.1920929e-7;
const DH_LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);
fn dh_saturation(v: vec3<f32>) -> f32 {
    let hi = max(v.x, max(v.y, v.z));
    if (hi <= 0.0) { return 0.0; }
    return max(0.0, hi - min(v.x, min(v.y, v.z))) / hi;
}
fn dh_soft_subtract(v: vec3<f32>, a: f32) -> vec3<f32> {
    let d = v - vec3<f32>(a);
    let knee = max(vec3<f32>(a) - abs(d), vec3<f32>(0.0));
    return max(d, vec3<f32>(0.0)) + knee * knee * knee / max(6.0 * a * a, DH_EPS);
}
fn dh_core(pixel: vec3<f32>) -> vec3<f32> {
    let s = p[52];
    var reference = max(vec3<f32>(p[47], p[48], p[49]), vec3<f32>(DH_EPS));
    var q = pixel;
    var residual = vec3<f32>(0.0);
    if (s > 0.0) {
        let sub = min(2.0 * s, 1.0) * p[50];
        reference = max(dh_soft_subtract(reference, sub), vec3<f32>(DH_EPS));
        let value = dh_soft_subtract(pixel, sub);
        var fraction = dot(reference, DH_LUMA) / max(dot(value + reference, DH_LUMA), DH_EPS);
        if (p[87] != 1.0) { fraction = pow(max(fraction, 0.0), 1.0 - (1.0 - p[87]) * (1.0 - min(5.0 * dh_saturation(pixel), 1.0))); }
        q = value * fraction;
        residual = value * (1.0 - fraction);
    }
    let ratios = q / reference;
    let raw_min = min(ratios.x, min(ratios.y, ratios.z));
    var transmission = clamp(raw_min, 0.0, 1.0);
    if (s > 0.0) {
        let nrm = length(q) + DH_EPS;
        let chroma = length(q - reference * raw_min) + DH_EPS;
        let gate = 1.0 / (1.0 + exp(4.0 * (0.5 - (3.0 * nrm - 8.0 * chroma) / nrm)));
        transmission *= gate;
        residual += q * (1.0 - gate);
        q *= gate;
    }
    var fl = 0.05;
    if (s > 0.0) { fl = p[53]; }
    let gain = 1.0 / max(1.0 - transmission * s, fl);
    var out = residual + reference + (q - reference) * gain;
    var limit = sqrt((2.0 * raw_min + 0.5) * (2.0 * raw_min + 0.5) + 1.0) * dh_saturation(q);
    if (s > 0.0) {
        let sp = dh_saturation(pixel);
        let bright = clamp(dot(pixel, DH_LUMA) / max(p[51], DH_EPS), 0.0, 1.0);
        let room = (1.0 - sp) * (1.0 - sp) * (1.0 - bright) * (1.0 - bright);
        limit = min(limit, sp + max(limit - sp, 0.0) * room);
    }
    let sat = dh_saturation(out);
    if (limit < sat) {
        let l = dot(out, DH_LUMA);
        out = vec3<f32>(l) + (out - vec3<f32>(l)) * (limit / sat);
    }
    return out;
}
fn dehaze(px: vec3<f32>) -> vec3<f32> {
    let nm = vec3<f32>(p[44], p[45], p[46]);
    let rgb = px * nm;
    var c = dh_core(max(rgb, vec3<f32>(0.0)));
    if (p[52] > 0.0) {
        c = c * vec3<f32>(p[84], p[85], p[86]) + min(rgb, vec3<f32>(0.0));
        let l3 = max(rgb - c, vec3<f32>(0.0)) / max(abs(rgb), vec3<f32>(1e-6));
        let loss = max(l3.x, max(l3.y, l3.z));
        if (loss > 0.0) { c = rgb + (c - rgb) * (1.0 / (1.0 + loss)); }
    } else {
        c += min(rgb, vec3<f32>(0.0));
    }
    return c / nm;
}

// ---- Fill Light (rawdev/src/fill_light.rs FillField::factor, develop/src/filllight.rs FillGrid::log_gain) ----
// d at o = p[95]: gw, gh, grid position = x·d[o+2] + d[o+3] and y·d[o+4] + d[o+5], scale to counts, luminance weights
// (3), curve s and k, then a and c (gw·gh each). Gain factor of the camera pixel `cam0` at stage position x, y.
fn fill_gain(x: i32, y: i32, cam0: vec3<f32>) -> f32 {
    let o = u32(p[95]);
    let gw = i32(d[o]);
    let gh = i32(d[o + 1u]);
    let fx = clamp(f32(x) * d[o + 2u] + d[o + 3u], 0.0, f32(gw - 1));
    let fy = clamp(f32(y) * d[o + 4u] + d[o + 5u], 0.0, f32(gh - 1));
    let x0 = i32(fx);
    let y0 = i32(fy);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let x1 = min(x0 + 1, gw - 1);
    let y1 = min(y0 + 1, gh - 1);
    let oa = o + 12u;
    let oc = oa + u32(gw * gh);
    let i00 = u32(y0 * gw + x0);
    let i01 = u32(y0 * gw + x1);
    let i10 = u32(y1 * gw + x0);
    let i11 = u32(y1 * gw + x1);
    let ga = (d[oa + i00] * (1.0 - tx) + d[oa + i01] * tx) * (1.0 - ty) + (d[oa + i10] * (1.0 - tx) + d[oa + i11] * tx) * ty;
    let gc = (d[oc + i00] * (1.0 - tx) + d[oc + i01] * tx) * (1.0 - ty) + (d[oc + i10] * (1.0 - tx) + d[oc + i11] * tx) * ty;
    let yl = d[o + 6u] * (d[o + 7u] * cam0.x + d[o + 8u] * cam0.y + d[o + 9u] * cam0.z);
    let l = 1024.0 * log(clamp(yl, 0.0, 32767.0) + 30.0);
    // only the lifting part (fill_light.rs FillField::factor); the darkening side (s < 0) starts with a soft ramp
    // (fill_light.rs soft_ramp, width 512)
    var g = max(clamp(ga * l + gc, -32767.0, 32767.0), 0.0);
    if (d[o + 10u] < 0.0) { g = select(g - 256.0, g * g / 1024.0, g < 512.0); }
    // tanh saturates long before ±20 (kept in range for the card's tanh)
    return exp(d[o + 10u] * tanh(clamp(d[o + 11u] * g, -20.0, 20.0)));
}

fn scene_m(cam: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        p[24] * cam.x + p[25] * cam.y + p[26] * cam.z,
        p[27] * cam.x + p[28] * cam.y + p[29] * cam.z,
        p[30] * cam.x + p[31] * cam.y + p[32] * cam.z);
}
// Scene-linear pixel in the working space (render.rs Params::scene): dehaze, luminance map, noise brake, matrix,
// exposure and equalizer. Shared by the encoded output (aus_pixel) and the scene output for the film (aus_szene).
fn scene_pixel(x: i32, y: i32, w: i32, h: i32, src: u32, teq: bool) -> vec3<f32> {
    let i = src;
    let cam0 = vec3<f32>(a[3u * i], a[3u * i + 1u], a[3u * i + 2u]);
    var cam = cam0;
    let brake = p[54] > 0.0;
    var base = vec3<f32>(0.0);
    if (brake) { base = brake_base(x, y, w); }
    // Fill Light gain of the pixel before dehaze (render.rs prepare); applied after the noise brake
    var fill = 1.0;
    if (p[95] > 0.0) { fill = fill_gain(x, y, cam0); }
    // dehaze (develop/src/dehaze.rs Dehaze::pixel): global, no map
    if (p[43] > 0.0) {
        cam = dehaze(cam);
        if (brake) { base = dehaze(base); }
    }
    // luminance map: smooth surroundings (bilinear from the grid) + some pixel contribution (of the pixel before
    // dehaze, as the map of the CPU stage)
    let k = f32(i32(p[2]));
    let sw = i32(p[3]);
    let sh = i32(p[4]);
    let lp = log2(max(p[5] * cam0.x + p[6] * cam0.y + p[7] * cam0.z, 1e-7));
    let fy = clamp((f32(y) + 0.5) / k - 0.5, 0.0, f32(sh - 1));
    let y0 = i32(fy);
    let ty = fy - f32(y0);
    let y1 = min(y0 + 1, sh - 1);
    let fx = clamp((f32(x) + 0.5) / k - 0.5, 0.0, f32(sw - 1));
    let x0 = i32(fx);
    let tx = fx - f32(x0);
    let x1 = min(x0 + 1, sw - 1);
    let ga = b[u32(y0 * sw + x0)] * (1.0 - tx) + b[u32(y0 * sw + x1)] * tx;
    let gc = b[u32(y1 * sw + x0)] * (1.0 - tx) + b[u32(y1 * sw + x1)] * tx;
    let glatt = ga * (1.0 - ty) + gc * ty;
    let mk = glatt + 0.35 * clamp(lp - glatt, -2.0, 2.0);
    // (the _teq kernels have no map in b; there mk is never used: Shadows/Highlights p[9], p[10] are 0 in process 3)
    // noise brake (render.rs prepare, lift.rs Brake::apply): the base layer receives the full brightening of
    // the pixel, luminance detail gain^p[55], colour detail gain^p[56]; pre-shrunk by the gain that follows
    if (brake) {
        let vb = scene_m(cam);
        let yb = max(p[21] * vb.x + p[22] * vb.y + p[23] * vb.z, 1e-9);
        var lift = max(p[57], 0.0) + max(equalizer(log2(yb / MITTELGRAU), mk), 0.0);
        // process 4: Shadows/Highlights through the tone equalizer count too (render.rs prepare)
        if (teq) { lift += teq_brake_ev(x, y, cam); }
        lift += max(log2(fill), 0.0);
        let gb = exp2(lift);
        if (gb > 1.0) {
            let dl = cam - base;
            let dy = 0.2126 * dl.x + 0.7152 * dl.y + 0.0722 * dl.z;
            let gl = select(pow(gb, p[55]), gb, p[55] == 1.0);
            let gc = select(pow(gb, p[56]), 1.0, p[56] == 0.0);
            let q = gb * base + vec3<f32>(gl * dy) + gc * (dl - vec3<f32>(dy));
            cam = q / gb;
        }
    }
    cam = cam * fill;
    // tone equalizer of process 3 with its Shadows/Highlights (render.rs prepare, tone_eq.rs Apply::gain): after
    // dehaze and noise brake, on the camera RGB. `teq` is a constant of the entry point (aus_pixel/aus_szene: false,
    // aus_pixel_teq/aus_szene_teq: true), so the kernels of processes 1 and 2 keep exactly their arithmetic
    if (teq) {
        cam = cam * teq_gain(x, y, cam);
    }
    // scene: matrix, exposure, equalizer
    var v = scene_m(cam);
    let yl = max(p[21] * v.x + p[22] * v.y + p[23] * v.z, 1e-9);
    v = blacks_scale(v, equalizer_without_blacks(log2(yl / MITTELGRAU), mk));
    // whites down: highlight roll (raw/src/tone.rs whites_roll), one gain on all channels
    if (p[63] > 0.0) {
        let mx = max(v.x, max(v.y, v.z));
        if (mx > 0.0) {
            let pull = roll_pull(log2(mx / p[64]), p[63]);
            if (pull > 0.0) { v = v * exp2(-pull); }
        }
    }
    return v;
}

fn roll_ramp(z: f32) -> f32 {
    if (z <= 0.0) { return 0.0; }
    if (z < 0.2) { return z * z / 0.4; }
    return z - 0.1;
}
fn roll_pull(t: f32, reach: f32) -> f32 {
    let knee = reach * 0.2 / 0.8;
    return 0.8 * (roll_ramp(t + knee + 0.1) - roll_ramp(t - reach + 0.1));
}

// The pixel kernels run over a rectangle of the stage: work size p[0] × p[1] (output index), offset p[89], p[90] in a
// stage of p[91] × p[92] (input buffer a, luminance map, noise brake, tone equalizer); the whole stage is the
// rectangle at 0, 0 of its own size.
// The input pixel is read at `src`: in the whole stage, or – with p[94] (a window, `gpu::output_window`) – in the
// rectangle's own pixels, at the output index.
struct At { x: i32, y: i32, w: i32, h: i32, i: u32, src: u32, ok: bool }
fn at(g: vec3<u32>) -> At {
    let rw = i32(p[0]);
    let rh = i32(p[1]);
    let x = i32(g.x);
    let y = i32(g.y);
    let sx = x + i32(p[89]);
    let sy = y + i32(p[90]);
    let sw = i32(p[91]);
    let i = u32(y * rw + x);
    return At(sx, sy, sw, i32(p[92]), i, select(u32(sy * sw + sx), i, p[94] > 0.5), x < rw && y < rh);
}

// Film (render.rs scene_linear): linear sRGB of the scene, negative parts cut, as f32 bits in f (three per pixel)
@compute @workgroup_size(16, 16)
fn aus_szene(@builtin(global_invocation_id) g: vec3<u32>) { scene_out(g, false); }
@compute @workgroup_size(16, 16)
fn aus_szene_teq(@builtin(global_invocation_id) g: vec3<u32>) { scene_out(g, true); }
fn scene_out(g: vec3<u32>, teq: bool) {
    let q = at(g);
    if (!q.ok) { return; }
    let i = q.i;
    let v = scene_pixel(q.x, q.y, q.w, q.h, q.src, teq);
    let s = vec3<f32>(
        p[33] * v.x + p[34] * v.y + p[35] * v.z,
        p[36] * v.x + p[37] * v.y + p[38] * v.z,
        p[39] * v.x + p[40] * v.y + p[41] * v.z);
    atomicStore(&f[3u * i], bitcast<u32>(max(s.x, 0.0)));
    atomicStore(&f[3u * i + 1u], bitcast<u32>(max(s.y, 0.0)));
    atomicStore(&f[3u * i + 2u], bitcast<u32>(max(s.z, 0.0)));
}

// Tone and colour of a scene pixel up to linear sRGB (render.rs Params::pixel before the gamut step): tone curve per
// channel with hue preservation, primaries, curve saturation, sRGB, standard look, presence.
fn tone_color(v: vec3<f32>) -> vec3<f32> {
    var t = v;
    if (p[93] > 0.5) { t = contrast_finished(v); } else { t = tone_curve(v); }
    var s = vec3<f32>(
        p[33] * t.x + p[34] * t.y + p[35] * t.z,
        p[36] * t.x + p[37] * t.y + p[38] * t.z,
        p[39] * t.x + p[40] * t.y + p[41] * t.z);
    if (p[18] > 0.5) { s = std_look(s); }
    if (p[13] != 0.0 || p[14] != 0.0) {
        let y2 = 0.2126 * s.x + 0.7152 * s.y + 0.0722 * s.z;
        let mx = max(s.x, max(s.y, s.z));
        let mn = min(s.x, min(s.y, s.z));
        var cur = 0.0;
        if (mx > 1e-6) { cur = clamp((mx - mn) / mx, 0.0, 1.0); }
        var vv = 0.0;
        if (p[14] > 0.0) { vv = p[14] * (1.0 - cur) * (1.0 - cur); } else { vv = p[14] * cur; }
        let kk = max((1.0 + p[13]) * (1.0 + vv), 0.0);
        s = vec3<f32>(y2) + (s - vec3<f32>(y2)) * kk;
    }
    return s;
}

// Contrast of a finished image (render.rs contrast_finished): slope in log space around middle gray with the
// contrast p[42], softly limited towards white; one factor on all channels.
fn contrast_finished(v: vec3<f32>) -> vec3<f32> {
    let c = p[42];
    if (c == 0.0) { return v; }
    let y = max(p[21] * v.x + p[22] * v.y + p[23] * v.z, 1e-6);
    let k = 1.0 + 0.6 * c;
    var y2 = MITTELGRAU * pow(y / MITTELGRAU, k);
    if (y2 > 1.0 && y <= 1.0) { y2 = 1.0 - max(1.0 - y, 0.0) * 0.5; }
    return v * (y2 / y);
}

// The tone curve of a RAW (raw/src/tone.rs ToneCurve::pixel): per channel with hue preservation, primaries, curve
// saturation.
fn tone_curve(v: vec3<f32>) -> vec3<f32> {
    var pd = desaturate_negative(v);
    // primaries handling (process 2): working → rendering in p[66..75], back in p[75..84]
    if (p[65] > 0.5) {
        pd = vec3<f32>(
            p[66] * pd.x + p[67] * pd.y + p[68] * pd.z,
            p[69] * pd.x + p[70] * pd.y + p[71] * pd.z,
            p[72] * pd.x + p[73] * pd.y + p[74] * pd.z);
    }
    let per = vec3<f32>(ton_eval(pd.x), ton_eval(pd.y), ton_eval(pd.z));
    var t = preserve_hue_and_energy(pd, per, channel_order(pd), p[19]);
    if (p[65] > 0.5) {
        t = vec3<f32>(
            p[75] * t.x + p[76] * t.y + p[77] * t.z,
            p[78] * t.x + p[79] * t.y + p[80] * t.z,
            p[81] * t.x + p[82] * t.y + p[83] * t.z);
    }
    if (p[20] != 1.0) {
        let yy = p[21] * t.x + p[22] * t.y + p[23] * t.z;
        t = vec3<f32>(yy) + p[20] * (t - vec3<f32>(yy));
    }
    return t;
}

// The rest of render.rs Params::pixel: gamut (negative components desaturated towards the luminance), black & white,
// encoding clipped to 0 … 1, camera look.
fn encoded_srgb(s0: vec3<f32>) -> vec3<f32> {
    var s = s0;
    let yg = 0.2126 * s.x + 0.7152 * s.y + 0.0722 * s.z;
    let mnn = min(s.x, min(s.y, s.z));
    if (mnn < 0.0 && yg > 0.0) {
        let fg = yg / (yg - mnn);
        s = vec3<f32>(yg) + fg * (s - vec3<f32>(yg));
    }
    if (p[15] > 0.5) { s = vec3<f32>(max(yg, 0.0)); }
    var enc = vec3<f32>(srgb_oetf(clamp(s.x, 0.0, 1.0)), srgb_oetf(clamp(s.y, 0.0, 1.0)), srgb_oetf(clamp(s.z, 0.0, 1.0)));
    if (p[16] > 0.5) {
        let o = kamera_look(enc);
        enc = enc + p[17] * (o - enc);
    }
    return enc;
}

@compute @workgroup_size(16, 16)
fn aus_pixel(@builtin(global_invocation_id) g: vec3<u32>) { pixel_out(g, false); }
@compute @workgroup_size(16, 16)
fn aus_pixel_teq(@builtin(global_invocation_id) g: vec3<u32>) { pixel_out(g, true); }
fn pixel_out(g: vec3<u32>, teq: bool) {
    let q = at(g);
    if (!q.ok) { return; }
    let i = q.i;
    let enc = encoded_srgb(tone_color(scene_pixel(q.x, q.y, q.w, q.h, q.src, teq)));
    let u = vec3<u32>(u32(clamp(enc.x, 0.0, 1.0) * 65535.0 + 0.5), u32(clamp(enc.y, 0.0, 1.0) * 65535.0 + 0.5), u32(clamp(enc.z, 0.0, 1.0) * 65535.0 + 0.5));
    // 16-bit values, two per word (index 3·i + channel)
    for (var ch = 0u; ch < 3u; ch++) {
        let el = 3u * i + ch;
        atomicOr(&f[el >> 1u], u[ch] << ((el & 1u) * 16u));
    }
}

// Wide-gamut display (render.rs Params::pixel_extended): extended sRGB-encoded floats, unclipped (values below 0 and
// above 1 stay), three per pixel in f. A camera look is a table on the sRGB cube: with it the pixel is the 16-bit one.
@compute @workgroup_size(16, 16)
fn aus_wide(@builtin(global_invocation_id) g: vec3<u32>) { wide_out(g, false); }
@compute @workgroup_size(16, 16)
fn aus_wide_teq(@builtin(global_invocation_id) g: vec3<u32>) { wide_out(g, true); }
fn wide_out(g: vec3<u32>, teq: bool) {
    let q = at(g);
    if (!q.ok) { return; }
    let i = q.i;
    let s = tone_color(scene_pixel(q.x, q.y, q.w, q.h, q.src, teq));
    var enc = vec3<f32>(0.0);
    if (p[16] > 0.5) {
        enc = encoded_srgb(s);
    } else if (p[15] > 0.5) {
        enc = vec3<f32>(srgb_oetf(0.2126 * s.x + 0.7152 * s.y + 0.0722 * s.z));
    } else {
        enc = vec3<f32>(srgb_oetf(s.x), srgb_oetf(s.y), srgb_oetf(s.z));
    }
    atomicStore(&f[3u * i], bitcast<u32>(enc.x));
    atomicStore(&f[3u * i + 1u], bitcast<u32>(enc.y));
    atomicStore(&f[3u * i + 2u], bitcast<u32>(enc.z));
}

// ---- False color suppression (X-Trans; false_color.rs is the reference) ------------------------------------
// Works in place on the finished 16-bit image f (two values per word): aus_fc_yuv computes luminance and the two
// color differences into a, b, c; aus_fc_median compares each pixel's color with the color median of its 5×5
// neighborhood and only rewrites the outliers. p[2] = strength 0 … 1, p[3] = layout of f: 0 = 16 bit (two values per
// word, clamped to 0 … 1), 1 = extended floats of the wide output (one per word, unclamped: values below 0 and above 1
// stay, the luminance of an outlier is kept exactly).

fn fc_value(el: u32) -> f32 {
    if (p[3] > 0.5) { return bitcast<f32>(atomicLoad(&f[el])); }
    let word = atomicLoad(&f[el >> 1u]);
    return f32((word >> ((el & 1u) * 16u)) & 0xFFFFu) / 65535.0;
}

@compute @workgroup_size(16, 16)
fn aus_fc_yuv(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = u32(p[0]);
    let h = u32(p[1]);
    if (g.x >= w || g.y >= h) { return; }
    let i = g.y * w + g.x;
    let r = fc_value(3u * i);
    let gg = fc_value(3u * i + 1u);
    let bb = fc_value(3u * i + 2u);
    let l = 0.299 * r + 0.587 * gg + 0.114 * bb;
    a[i] = l;
    b[i] = bb - l;
    c[i] = r - l;
}

// 16×16 pixels plus a margin of 2: the color differences of the 5×5 neighborhoods, loaded once per workgroup
var<workgroup> fc_u: array<f32, 400>;
var<workgroup> fc_v: array<f32, 400>;

fn fc_smooth(a0: f32, b0: f32, x: f32) -> f32 {
    let t = clamp((x - a0) / (b0 - a0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn fc_write(el: u32, v: f32) {
    if (p[3] > 0.5) {
        atomicStore(&f[el], bitcast<u32>(v));
        return;
    }
    let q = u32(clamp(v, 0.0, 1.0) * 65535.0 + 0.5);
    let sh = (el & 1u) * 16u;
    atomicAnd(&f[el >> 1u], ~(0xFFFFu << sh));
    atomicOr(&f[el >> 1u], q << sh);
}

@compute @workgroup_size(16, 16)
fn aus_fc_median(@builtin(global_invocation_id) g: vec3<u32>, @builtin(local_invocation_id) li: vec3<u32>, @builtin(workgroup_id) wg: vec3<u32>) {
    let w = i32(p[0]);
    let h = i32(p[1]);
    let ox = i32(wg.x) * 16 - 2;
    let oy = i32(wg.y) * 16 - 2;
    for (var k = li.y * 16u + li.x; k < 400u; k += 256u) {
        let gx = clamp(ox + i32(k % 20u), 0, w - 1);
        let gy = clamp(oy + i32(k / 20u), 0, h - 1);
        let j = u32(gy * w + gx);
        fc_u[k] = b[j];
        fc_v[k] = c[j];
    }
    workgroupBarrier();
    let x = i32(g.x);
    let y = i32(g.y);
    if (x < 2 || y < 2 || x + 2 >= w || y + 2 >= h) { return; }
    let i = u32(y * w + x);
    // exact median of 25 values without sorting: the value with at most 12 smaller and more than 12 smaller-or-equal
    // neighbors (ties give the same value as sorting)
    var mu = 0.0;
    var mv = 0.0;
    for (var ky = 0u; ky < 5u; ky++) {
        for (var kx = 0u; kx < 5u; kx++) {
            let kc = (li.y + ky) * 20u + li.x + kx;
            let cu = fc_u[kc];
            let cv = fc_v[kc];
            var ltu = 0u;
            var leu = 0u;
            var ltv = 0u;
            var lev = 0u;
            for (var jy = 0u; jy < 5u; jy++) {
                for (var jx = 0u; jx < 5u; jx++) {
                    let kj = (li.y + jy) * 20u + li.x + jx;
                    let ou = fc_u[kj];
                    let ov = fc_v[kj];
                    ltu += select(0u, 1u, ou < cu);
                    leu += select(0u, 1u, ou <= cu);
                    ltv += select(0u, 1u, ov < cv);
                    lev += select(0u, 1u, ov <= cv);
                }
            }
            if (ltu <= 12u && leu > 12u) { mu = cu; }
            if (ltv <= 12u && lev > 12u) { mv = cv; }
        }
    }
    let u = b[i];
    let v = c[i];
    let dev = sqrt((u - mu) * (u - mu) + (v - mv) * (v - mv));
    let colorful = sqrt(mu * mu + mv * mv);
    let t = fc_smooth(0.015, 0.05, dev) * (1.0 - fc_smooth(0.08, 0.2, colorful)) * p[2];
    if (t <= 0.0) { return; }
    let nu = u + (mu - u) * t;
    let nv = v + (mv - v) * t;
    let l = a[i];
    let r = l + nv;
    let bl = l + nu;
    let gr = (l - 0.299 * r - 0.114 * bl) / 0.587;
    fc_write(3u * i, r);
    fc_write(3u * i + 1u, gr);
    fc_write(3u * i + 2u, bl);
}
