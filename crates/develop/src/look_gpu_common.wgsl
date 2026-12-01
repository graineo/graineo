// Shared part of the look-stage GPU kernels (look_gpu.rs): bindings, parameters and the branch-free math of
// `ucs.rs` (fexp2, flog2, fsincos, fatan2) written out the same way, so the GPU follows the processor path closely.

// Parameters of one dispatch: 64 words, floats as bits (see `Params` in look_gpu.rs).
@group(0) @binding(0) var<uniform> P: array<vec4<u32>, 16>;
@group(0) @binding(1) var<storage, read_write> f0: array<f32>;
@group(0) @binding(2) var<storage, read_write> f1: array<f32>;
@group(0) @binding(3) var<storage, read_write> f2: array<f32>;
@group(0) @binding(4) var<storage, read_write> f3: array<f32>;
@group(0) @binding(5) var<storage, read_write> f4: array<f32>;
@group(0) @binding(6) var<storage, read_write> f5: array<f32>;
@group(0) @binding(7) var<storage, read_write> f6: array<f32>;
@group(0) @binding(8) var<storage, read_write> f7: array<f32>;
@group(0) @binding(9) var<storage, read_write> u0: array<u32>;

const WG: u32 = 256u;
const PI: f32 = 3.14159265358979;
const TAU: f32 = 6.28318530717959;
const LOG2_E: f32 = 1.44269504088896;
const LN_2: f32 = 0.693147180559945;
const SQRT_2: f32 = 1.41421356237310;
const TINY: f32 = 1.17549435e-38;

fn pu(i: u32) -> u32 {
    return P[i / 4u][i % 4u];
}

fn pf(i: u32) -> f32 {
    return bitcast<f32>(P[i / 4u][i % 4u]);
}

fn pi32(i: u32) -> i32 {
    return bitcast<i32>(P[i / 4u][i % 4u]);
}

// Thread index of a 1D job laid out as a 2D grid of workgroups (stride = groups in x · WG, parameter 15).
fn index(g: vec3<u32>) -> u32 {
    return g.x + g.y * pu(15u);
}

// Rust's `f32::round` (half away from zero); WGSL's `round` rounds half to even.
fn rround(x: f32) -> f32 {
    return sign(x) * floor(abs(x) + 0.5);
}

fn fexp2(v0: f32) -> f32 {
    let v = clamp(v0, -126.0, 127.0);
    let n = rround(v);
    let f = (v - n) * LN_2;
    let p = 1.0 + f * (1.0 + f * (0.5 + f * (1.0 / 6.0 + f * (1.0 / 24.0 + f * (1.0 / 120.0 + f * (1.0 / 720.0 + f * (1.0 / 5040.0)))))));
    return p * bitcast<f32>(u32(i32(n) + 127) << 23u);
}

fn flog2(x: f32) -> f32 {
    let bits = bitcast<u32>(x);
    var e = i32((bits >> 23u) & 0xffu) - 127;
    var m = bitcast<f32>((bits & 0x007fffffu) | 0x3f800000u);
    if m > SQRT_2 {
        m = m * 0.5;
        e = e + 1;
    }
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    let s = t * (2.0 + t2 * (2.0 / 3.0 + t2 * (0.4 + t2 * (2.0 / 7.0 + t2 * (2.0 / 9.0)))));
    return f32(e) + s * LOG2_E;
}

fn fexp(x: f32) -> f32 {
    return fexp2(x * LOG2_E);
}

// `ucs::fpow` / `color_eq::pow_v`: x^y for x > 0, else 0.
fn pow_v(x: f32, y: f32) -> f32 {
    let r = fexp2(flog2(max(x, TINY)) * y);
    return select(0.0, r, x > 0.0);
}

fn fsincos(x: f32) -> vec2<f32> {
    let q = rround(x * 0.636619772367581);
    let r = (x - q * 1.5707964) + q * 4.371139e-8;
    let r2 = r * r;
    let s = r + r * r2 * (-1.0 / 6.0 + r2 * (1.0 / 120.0 + r2 * (-1.0 / 5040.0 + r2 * (1.0 / 362880.0))));
    let c = 1.0 + r2 * (-0.5 + r2 * (1.0 / 24.0 + r2 * (-1.0 / 720.0 + r2 * (1.0 / 40320.0))));
    let k = i32(q) & 3;
    var sv = select(s, c, (k & 1) == 1);
    var cv = select(c, s, (k & 1) == 1);
    sv = select(sv, -sv, (k & 2) == 2);
    cv = select(cv, -cv, ((k + 1) & 2) == 2);
    return vec2<f32>(sv, cv);
}

fn fatan2(y: f32, x: f32) -> f32 {
    let ax = abs(x);
    let ay = abs(y);
    let mn = min(ax, ay);
    let mx = max(ax, ay);
    let a = select(0.0, mn / mx, mx > 0.0);
    let big = a > SQRT_2 - 1.0;
    let t = select(a, (a - 1.0) / (a + 1.0), big);
    let t2 = t * t;
    let p = t + t * t2 * (-1.0 / 3.0 + t2 * (1.0 / 5.0 + t2 * (-1.0 / 7.0 + t2 * (1.0 / 9.0 + t2 * (-1.0 / 11.0 + t2 * (1.0 / 13.0))))));
    var r = select(p, 0.785398163397448 + p, big);
    r = select(r, 1.5707963267949 - r, ay > ax);
    r = select(r, PI - r, x < 0.0);
    return select(r, -r, y < 0.0);
}

// Exact sRGB transfer (graineo_color), for values outside the tables.
fn srgb_decode(x: f32) -> f32 {
    if x <= 0.04045 {
        return x / 12.92;
    }
    return pow((x + 0.055) / 1.055, 2.4);
}

fn srgb_encode(x: f32) -> f32 {
    if x <= 0.0031308 {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}
