// Per-pixel loop of the look stage on the GPU ([`crate::look_pixel`]): tone curve, colour mixer of process 1,
// skin tones (weights from the processor), colour grading (3D table of `color_balance::Grade`, colours outside it by
// the formula in `look_gpu_grade.wgsl`) or the legacy toning,
// vignette (crop coordinates from a coarse grid), grain (the same lattice hash in 64-bit arithmetic) and matte.
// Follows `look_pixel::cpu` step by step. One thread per pair of pixels: the six 16-bit values of a pair fill three
// whole words, so no two threads write the same word.
//
// Direct3D: its shader compiler (FXC) unrolls every loop that writes a vector component picked by the loop variable
// (`o[k] = …`), and with it all loops around it, and gives up on this shader. So the channels are written out here.

// parameter words (see `look_pixel::Plan::params`)
@group(0) @binding(0) var<storage, read> P: array<u32>;
// input and output: 16 bit per value, two values per word
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;
// colours after curve, colour mixer and harmony (process 2), 3 per pixel; a dummy when unused
@group(0) @binding(3) var<storage, read> pre: array<f32>;
// smoothed skin weights, 1 per pixel; a dummy when unused
@group(0) @binding(4) var<storage, read> skin_w: array<f32>;
// curve table (3 × 4096), grading table (65³ × 3), grading block (`look_gpu_grade.wgsl`), vignette grid (2 per node)
@group(0) @binding(5) var<storage, read> T: array<f32>;

const F_PRE: u32 = 1u;
const F_CURVE: u32 = 2u;
const F_HSL: u32 = 4u;
const F_SKIN: u32 = 8u;
const F_GRADE: u32 = 16u;
const F_LEGACY: u32 = 32u;
const F_VIG: u32 = 64u;
const F_GRAIN: u32 = 128u;

const CURVE_N: u32 = 4096u;
const GRADE_N: u32 = 65u;

fn pf(i: u32) -> f32 {
    return bitcast<f32>(P[i]);
}

fn smoothstep_(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn modulo(x: f32, m: f32) -> f32 {
    return x - m * floor(x / m);
}

// ---------------------------------------------------------------- tone curve (`curve::CurveLut::apply`)
fn curve_channel(c: f32, k: u32) -> f32 {
    let f = clamp(c, 0.0, 1.0) * f32(CURVE_N - 1u);
    let i = min(u32(f), CURVE_N - 2u);
    let t = f - f32(i);
    let a = T[k * CURVE_N + i];
    let b = T[k * CURVE_N + i + 1u];
    return a + (b - a) * t;
}

fn curve(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(curve_channel(c.x, 0u), curve_channel(c.y, 1u), curve_channel(c.z, 2u));
}

// ---------------------------------------------------------------- colour mixer of process 1 (`look::apply_hsl`)
const CENTERS = array<f32, 8>(0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 270.0, 300.0);

fn hsl_weight(h: f32, k: u32) -> f32 {
    let c = CENTERS[k];
    var left = 0.0;
    if k == 0u { left = c - (CENTERS[7] - 360.0); } else { left = c - CENTERS[k - 1u]; }
    var right = 0.0;
    if k == 7u { right = CENTERS[0] + 360.0 - c; } else { right = CENTERS[k + 1u] - c; }
    let d = modulo(h - c + 540.0, 360.0) - 180.0;
    var half = left;
    if d >= 0.0 { half = right; }
    half = half * clamp(pf(56u + k), 0.3, 3.0);
    return max(1.0 - abs(d) / half, 0.0);
}

fn hsl(c: vec3<f32>) -> vec3<f32> {
    let gb_hi = max(c.y, c.z);
    let gb_lo = min(c.y, c.z);
    let mx = max(c.x, gb_hi);
    let mn = min(c.x, gb_lo);
    let d = mx - mn;
    var h = 0.0;
    if d <= 1e-6 {
        h = 0.0;
    } else if mx == c.x {
        h = 60.0 * modulo((c.y - c.z) / d, 6.0);
    } else if mx == c.y {
        h = 60.0 * ((c.z - c.x) / d + 2.0);
    } else {
        h = 60.0 * ((c.x - c.y) / d + 4.0);
    }
    var s = 0.0;
    if mx > 1e-6 { s = d / mx; }
    let v = mx;
    if s < 0.01 {
        return c;
    }
    var dh = 0.0;
    var ds = 0.0;
    var dl = 0.0;
    let hh = modulo(h, 360.0);
    for (var i = 0u; i < 8u; i = i + 1u) {
        let w = hsl_weight(hh, i);
        dh = dh + w * pf(32u + i * 3u);
        ds = ds + w * pf(33u + i * 3u);
        dl = dl + w * pf(34u + i * 3u);
    }
    let strength = min(s * 2.5, 1.0);
    let h2 = h + dh * 30.0 * strength;
    let s2 = clamp(s * (1.0 + ds), 0.0, 1.0);
    let v2 = max(v * (1.0 + dl * 0.6 * strength), 0.0);
    // hsv → rgb
    let cc = v2 * s2;
    let hp = modulo(h2, 360.0) / 60.0;
    let x = cc * (1.0 - abs(modulo(hp, 2.0) - 1.0));
    var rgb = vec3<f32>(cc, 0.0, x);
    switch u32(hp) {
        case 0u: { rgb = vec3<f32>(cc, x, 0.0); }
        case 1u: { rgb = vec3<f32>(x, cc, 0.0); }
        case 2u: { rgb = vec3<f32>(0.0, cc, x); }
        case 3u: { rgb = vec3<f32>(0.0, x, cc); }
        case 4u: { rgb = vec3<f32>(x, 0.0, cc); }
        default: {}
    }
    return rgb + vec3<f32>(v2 - cc);
}

// ---------------------------------------------------------------- skin tones (`skin::apply_weighted`)
fn srgb_decode_s(x: f32) -> f32 {
    let a = abs(x);
    var v = a / 12.92;
    if a > 0.04045 { v = pow((a + 0.055) / 1.055, 2.4); }
    if x < 0.0 { return -v; }
    return v;
}

fn srgb_encode_s(x: f32) -> f32 {
    let a = abs(x);
    var v = a * 12.92;
    if a > 0.0031308 { v = 1.055 * pow(a, 1.0 / 2.4) - 0.055; }
    if x < 0.0 { return -v; }
    return v;
}

fn cbrt(x: f32) -> f32 {
    if x == 0.0 { return 0.0; }
    let r = pow(abs(x), 1.0 / 3.0);
    if x < 0.0 { return -r; }
    return r;
}

fn to_oklab(e: vec3<f32>) -> vec3<f32> {
    let c = vec3<f32>(srgb_decode_s(e.x), srgb_decode_s(e.y), srgb_decode_s(e.z));
    let l = cbrt(0.4122214708 * c.x + 0.5363325363 * c.y + 0.0514459929 * c.z);
    let m = cbrt(0.2119034982 * c.x + 0.6806995451 * c.y + 0.1073969566 * c.z);
    let s = cbrt(0.0883024619 * c.x + 0.2817188376 * c.y + 0.6299787005 * c.z);
    return vec3<f32>(
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    );
}

fn from_oklab(lab: vec3<f32>) -> vec3<f32> {
    var l = lab.x + 0.39633778 * lab.y + 0.21580376 * lab.z;
    var m = lab.x - 0.105561346 * lab.y - 0.06385417 * lab.z;
    var s = lab.x - 0.08948418 * lab.y - 1.2914855 * lab.z;
    l = l * l * l;
    m = m * m * m;
    s = s * s * s;
    return vec3<f32>(
        srgb_encode_s(4.0767417 * l - 3.3077116 * m + 0.23096994 * s),
        srgb_encode_s(-1.268438 * l + 2.6097574 * m - 0.34131938 * s),
        srgb_encode_s(-0.0041960863 * l - 0.7034186 * m + 1.7076147 * s),
    );
}

const MAX_HUE_SHIFT: f32 = 10.0;
const MAX_SAT: f32 = 0.5;

fn skin(c: vec3<f32>, w: f32) -> vec3<f32> {
    if w <= 0.0 {
        return c;
    }
    let lab = to_oklab(c);
    let ch = length(lab.yz);
    if ch <= 1e-6 {
        return c;
    }
    let h = degrees(atan2(lab.z, lab.y));
    let h2 = radians(h + clamp(pf(8u), -1.0, 1.0) * MAX_HUE_SHIFT * w);
    let c2 = ch * max(1.0 + clamp(pf(9u), -1.0, 1.0) * MAX_SAT * w, 0.0);
    return from_oklab(vec3<f32>(lab.x, c2 * cos(h2), c2 * sin(h2)));
}

// ---------------------------------------------------------------- colour grading (`color_balance::Grade::apply`)
fn grade(c: vec3<f32>) -> vec3<f32> {
    if !(all(c >= vec3<f32>(0.0)) && all(c <= vec3<f32>(1.0))) {
        // outside the table: the formula itself, as the processor does (`Grade::pixel`)
        return grade_direct(c);
    }
    let base = P[20];
    let n = GRADE_N;
    let f = c * f32(n - 1u);
    let i0 = min(vec3<u32>(f), vec3<u32>(n - 2u));
    let t = f - vec3<f32>(i0);
    var o = vec3<f32>(0.0);
    for (var dr = 0u; dr < 2u; dr = dr + 1u) {
        let wr = select(1.0 - t.x, t.x, dr == 1u);
        for (var dg = 0u; dg < 2u; dg = dg + 1u) {
            let wg = select(1.0 - t.y, t.y, dg == 1u);
            for (var db = 0u; db < 2u; db = db + 1u) {
                let wb = select(1.0 - t.z, t.z, db == 1u);
                let w = wr * wg * wb;
                if w > 0.0 {
                    let j = base + (((i0.x + dr) * n + i0.y + dg) * n + i0.z + db) * 3u;
                    o = o + w * vec3<f32>(T[j], T[j + 1u], T[j + 2u]);
                }
            }
        }
    }
    return o;
}

fn legacy_grade(c: vec3<f32>, l: f32) -> vec3<f32> {
    let pivot = pf(10u);
    let ws = 1.0 - smoothstep_(0.0, pivot, l);
    let wh = smoothstep_(pivot, 1.0, l);
    let wm = max(1.0 - ws - wh, 0.0);
    return c + ws * vec3<f32>(pf(22u), pf(23u), pf(24u)) + wm * vec3<f32>(pf(25u), pf(26u), pf(27u)) + wh * vec3<f32>(pf(28u), pf(29u), pf(30u));
}

// ---------------------------------------------------------------- grain (`look::value_noise`, 64-bit hash)
// a 64-bit value as (low, high) words
fn mul_wide(a: u32, b: u32) -> vec2<u32> {
    let a0 = a & 0xFFFFu;
    let a1 = a >> 16u;
    let b0 = b & 0xFFFFu;
    let b1 = b >> 16u;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 16u) + (p01 & 0xFFFFu) + (p10 & 0xFFFFu);
    return vec2<u32>((p00 & 0xFFFFu) | (mid << 16u), p11 + (p01 >> 16u) + (p10 >> 16u) + (mid >> 16u));
}

fn mul64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let w = mul_wide(a.x, b.x);
    return vec2<u32>(w.x, w.y + a.x * b.y + a.y * b.x);
}

fn shr64(a: vec2<u32>, k: u32) -> vec2<u32> {
    return vec2<u32>((a.x >> k) | (a.y << (32u - k)), a.y >> k);
}

fn widen(i: i32) -> vec2<u32> {
    return vec2<u32>(bitcast<u32>(i), select(0u, 0xFFFFFFFFu, i < 0));
}

fn lattice(ix: i32, iy: i32, seed: u32) -> f32 {
    var h = mul64(widen(ix), vec2<u32>(0x7F4A7C15u, 0x9E3779B9u)) ^ mul64(widen(iy), vec2<u32>(0x27D4EB4Fu, 0xC2B2AE3Du)) ^ vec2<u32>(seed, 0u);
    h = h ^ shr64(h, 31u);
    h = mul64(h, vec2<u32>(0x1CE4E5B9u, 0xBF58476Du));
    h = h ^ shr64(h, 29u);
    let a = f32(h.x & 0xFFFFu) / 65535.0;
    let b = f32((h.x >> 16u) & 0xFFFFu) / 65535.0;
    return a + b - 1.0;
}

fn value_noise(x: f32, y: f32, cell: f32, seed: u32) -> f32 {
    let fx = x / cell;
    let fy = y / cell;
    let ixf = floor(fx);
    let iyf = floor(fy);
    let tx = fx - ixf;
    let ty = fy - iyf;
    let ix = i32(ixf);
    let iy = i32(iyf);
    let a = lattice(ix, iy, seed);
    let b = lattice(ix + 1, iy, seed);
    let c = lattice(ix, iy + 1, seed);
    let d = lattice(ix + 1, iy + 1, seed);
    let top = a + (b - a) * tx;
    let bottom = c + (d - c) * tx;
    return top + (bottom - top) * ty;
}

// ---------------------------------------------------------------- one pixel (`look_pixel::cpu`)
fn value16(i: u32) -> f32 {
    let w = src[i >> 1u];
    return f32((w >> ((i & 1u) * 16u)) & 0xFFFFu) / 65535.0;
}

// The colour of pixel `p` after the loop, unclipped; `c0` its input colour (encoded, 0 … 1 or extended).
fn pixel_c(p: u32, c0: vec3<f32>) -> vec3<f32> {
    let flags = P[4];
    let w = P[0];
    let x = p % w;
    let y = p / w;
    let scale = pf(7u);
    let fx = pf(5u) + (f32(x) + 0.5) * scale;
    let fy = pf(6u) + (f32(y) + 0.5) * scale;
    var c = c0;
    if (flags & F_PRE) != 0u {
        c = vec3<f32>(pre[p * 3u], pre[p * 3u + 1u], pre[p * 3u + 2u]);
    } else if (flags & F_CURVE) != 0u {
        c = curve(c);
    }
    if (flags & F_HSL) != 0u {
        c = hsl(c);
    }
    if (flags & F_SKIN) != 0u {
        c = skin(c, skin_w[p]);
    }
    let l = 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
    if (flags & F_GRADE) != 0u {
        c = grade(c);
    }
    if (flags & F_LEGACY) != 0u {
        c = legacy_grade(c, l);
    }
    if (flags & F_VIG) != 0u {
        // crop coordinates of `geometry::Frame::from_src`, bilinear between grid nodes every `step` output pixels
        let step = P[18];
        let gw = P[17];
        let kx = x / step;
        let ky = y / step;
        let tx = f32(x % step) / f32(step);
        let ty = f32(y % step) / f32(step);
        let g = P[21];
        let n00 = g + (ky * gw + kx) * 2u;
        let n10 = n00 + 2u;
        let n01 = n00 + gw * 2u;
        let n11 = n01 + 2u;
        let top = mix(vec2<f32>(T[n00], T[n00 + 1u]), vec2<f32>(T[n10], T[n10 + 1u]), tx);
        let bottom = mix(vec2<f32>(T[n01], T[n01 + 1u]), vec2<f32>(T[n11], T[n11 + 1u]), tx);
        let u = mix(top, bottom, ty);
        let dx = (u.x - 0.5) * 2.0;
        let dy = (u.y - 0.5) * 2.0;
        let d = sqrt((dx * dx + dy * dy) * 0.5);
        let vig = pf(12u);
        let f = smoothstep_(pf(13u) * 0.8, 1.05, d);
        if vig < 0.0 {
            c = c * (1.0 + vig * f);
        } else {
            c = c + vig * f * (vec3<f32>(1.0) - c);
        }
    }
    if (flags & F_GRAIN) != 0u {
        let cell = pf(14u);
        let rough = pf(16u);
        var n = value_noise(fx, fy, cell, 0x5157u);
        if rough > 0.0 {
            n = n * (1.0 - 0.5 * rough) + rough * value_noise(fx, fy, cell * 0.5, 0xA11CEu);
        }
        let m = sqrt(clamp(4.0 * l * (1.0 - l), 0.0, 1.0)) * 0.85 + 0.15;
        c = c + vec3<f32>(n * pf(15u) * m);
    }
    let fade = pf(11u);
    if fade > 0.0 {
        c = vec3<f32>(fade) + c * (1.0 - fade);
    }
    return c;
}

// The 16-bit result of pixel `p` of the packed input.
fn pixel(p: u32) -> vec3<u32> {
    let c = pixel_c(p, vec3<f32>(value16(p * 3u), value16(p * 3u + 1u), value16(p * 3u + 2u)));
    return vec3<u32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)) * 65535.0 + 0.5);
}

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let pair = P[3] + id.x + id.y * groups.x * 256u;
    let n = P[2];
    let p = pair * 2u;
    if p >= n {
        return;
    }
    let a = pixel(p);
    var b = vec3<u32>(0u);
    if p + 1u < n {
        b = pixel(p + 1u);
    }
    let o = pair * 3u;
    dst[o] = a.x | (a.y << 16u);
    // the last word of an odd image holds one value and padding
    if p + 1u < n {
        dst[o + 1u] = a.z | (b.x << 16u);
        dst[o + 2u] = b.y | (b.z << 16u);
    } else {
        dst[o + 1u] = a.z;
    }
}

// The loop on extended floats (`look_pixel::cpu_f32`): input and output 3 floats per pixel (as bits), never clipped.
// One thread per pair of pixels as in `main`.
@compute @workgroup_size(256)
fn main_f32(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let pair = P[3] + id.x + id.y * groups.x * 256u;
    float_pixel(pair * 2u);
    float_pixel(pair * 2u + 1u);
}

fn float_pixel(p: u32) {
    if p >= P[2] {
        return;
    }
    let c = pixel_c(p, vec3<f32>(bitcast<f32>(src[3u * p]), bitcast<f32>(src[3u * p + 1u]), bitcast<f32>(src[3u * p + 2u])));
    dst[3u * p] = bitcast<u32>(c.x);
    dst[3u * p + 1u] = bitcast<u32>(c.y);
    dst[3u * p + 2u] = bitcast<u32>(c.z);
}
