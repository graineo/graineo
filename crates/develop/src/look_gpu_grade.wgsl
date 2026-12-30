// Colour grading of one colour without the table (`color_balance::Grade::pixel`), for the colours the 65³ table does
// not cover (values below 0 or above 1: wide and HDR pictures). Follows the processor's formula step by step: lift,
// gain and power in grading RGB with the tonal masks, the global wheel in Oklab, then (when the fine sliders are set or
// the colour left the gamut) saturation, brilliance and the soft gamut limit in darktable UCS. Appended to
// `look_gpu_pixel.wgsl`; the parameters are a block of the table buffer `T` at `P[19]` (`Grade::gpu_block`).

// block layout (floats from P[19])
const GB_SHADOWS: u32 = 0u;     // 3
const GB_MIDTONES: u32 = 3u;    // 3
const GB_HIGHLIGHTS: u32 = 6u;  // 3
const GB_SATURATION: u32 = 9u;  // 3
const GB_BRILLIANCE: u32 = 12u; // 3
const GB_GLOBAL: u32 = 15u;     // on, a, b
const GB_MASK: u32 = 18u;       // sw, hw, mw, fulcrum
const GB_FINE: u32 = 22u;
const GB_GAMUT: u32 = 23u;      // LUT_ELEM values
const GB_LUT_ELEM: u32 = 512u;

const GR_PI: f32 = 3.14159265358979;
const GR_SQRT_2: f32 = 1.41421356237310;
const GR_LOG2_E: f32 = 1.44269504088896;
const GR_LN_2: f32 = 0.693147180559945;
const GR_TINY: f32 = 1.17549435e-38;
const MASK_GAMMA: f32 = 0.4101205819200422;
const L_STAR_RANGE: f32 = 2.098883786377;
const L_STAR_UPPER_LIMIT: f32 = 2.09885;

fn gb(k: u32) -> f32 {
    return T[P[19] + k];
}

fn gb3(k: u32) -> vec3<f32> {
    return vec3<f32>(gb(k), gb(k + 1u), gb(k + 2u));
}

// ---------------------------------------------------------------- `ucs::fpow` and its helpers, bit for bit
fn gr_round(x: f32) -> f32 {
    return sign(x) * floor(abs(x) + 0.5);
}

fn gr_exp2(v0: f32) -> f32 {
    let v = clamp(v0, -126.0, 127.0);
    let n = gr_round(v);
    let f = (v - n) * GR_LN_2;
    let p = 1.0 + f * (1.0 + f * (0.5 + f * (1.0 / 6.0 + f * (1.0 / 24.0 + f * (1.0 / 120.0 + f * (1.0 / 720.0 + f * (1.0 / 5040.0)))))));
    return p * bitcast<f32>(u32(i32(n) + 127) << 23u);
}

fn gr_log2(x: f32) -> f32 {
    let bits = bitcast<u32>(x);
    var e = i32((bits >> 23u) & 0xffu) - 127;
    var m = bitcast<f32>((bits & 0x007fffffu) | 0x3f800000u);
    if m > GR_SQRT_2 {
        m = m * 0.5;
        e = e + 1;
    }
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    let s = t * (2.0 + t2 * (2.0 / 3.0 + t2 * (0.4 + t2 * (2.0 / 7.0 + t2 * (2.0 / 9.0)))));
    return f32(e) + s * GR_LOG2_E;
}

fn fpow(x: f32, y: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    return gr_exp2(gr_log2(x) * y);
}

// The power of |x|. The logarithm looks only at exponent and mantissa, so `x` goes in with its sign: Direct3D's shader
// compiler (FXC) folds the bits of an `abs` into an instruction that has no such modifier (error X8000).
fn fpow_abs(x: f32, y: f32) -> f32 {
    if x == 0.0 {
        return 0.0;
    }
    return gr_exp2(gr_log2(x) * y);
}

// `ucs::decode` / `ucs::encode`: the sRGB curve, linear below 0 (decode) and clamped at 0 (encode)
fn gr_decode(x: f32) -> f32 {
    if x <= 0.04045 {
        return x / 12.92;
    }
    return pow((x + 0.055) / 1.055, 2.4);
}

fn gr_encode(x0: f32) -> f32 {
    let x = max(x0, 0.0);
    if x <= 0.0031308 {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

// ---------------------------------------------------------------- matrices (row-major as in the processor)
fn m3(r0: vec3<f32>, r1: vec3<f32>, r2: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(r0, v), dot(r1, v), dot(r2, v));
}

fn srgb_to_xyz(v: vec3<f32>) -> vec3<f32> {
    return m3(vec3<f32>(0.4124564, 0.3575761, 0.1804375), vec3<f32>(0.2126729, 0.7151522, 0.0721750), vec3<f32>(0.0193339, 0.1191920, 0.9503041), v);
}

fn xyz_to_srgb(v: vec3<f32>) -> vec3<f32> {
    return m3(vec3<f32>(3.2404542, -1.5371385, -0.4985314), vec3<f32>(-0.9692660, 1.8760108, 0.0415560), vec3<f32>(0.0556434, -0.2040259, 1.0572252), v);
}

fn xyz_to_lms(v: vec3<f32>) -> vec3<f32> {
    return m3(vec3<f32>(0.257085, 0.859943, -0.031061), vec3<f32>(-0.394427, 1.175800, 0.106423), vec3<f32>(0.064856, -0.076250, 0.559067), v);
}

fn lms_to_xyz(v: vec3<f32>) -> vec3<f32> {
    return m3(vec3<f32>(1.80794659, -1.29971660, 0.34785879), vec3<f32>(0.61783960, 0.39595453, -0.04104687), vec3<f32>(-0.12546960, 0.20478038, 1.74274183), v);
}

fn grading_to_lms(v: vec3<f32>) -> vec3<f32> {
    return m3(vec3<f32>(0.95, 0.38, 0.0), vec3<f32>(0.05, 0.62, 0.03), vec3<f32>(0.0, 0.0, 0.97), v);
}

fn lms_to_grading(v: vec3<f32>) -> vec3<f32> {
    return m3(vec3<f32>(1.08771930, -0.66666667, 0.02061856), vec3<f32>(-0.0877193, 1.66666667, -0.05154639), vec3<f32>(0.0, 0.0, 1.03092784), v);
}

// ---------------------------------------------------------------- darktable UCS (`ucs`)
fn xyz_to_xyy(xyz: vec3<f32>) -> vec3<f32> {
    let sum = xyz.x + xyz.y + xyz.z;
    if sum > 0.0 {
        return vec3<f32>(xyz.x / sum, xyz.y / sum, xyz.y);
    }
    return vec3<f32>(0.31271, 0.32902, xyz.y);
}

fn xyy_to_xyz(xyy: vec3<f32>) -> vec3<f32> {
    let y = max(xyy.y, 1e-12);
    return vec3<f32>(xyy.x * xyy.z / y, xyy.z, (1.0 - xyy.x - xyy.y) * xyy.z / y);
}

fn y_to_l_star(y: f32) -> f32 {
    let yh = fpow(max(y, 0.0), 0.631651345306265);
    return L_STAR_RANGE * yh / (yh + 1.12426773749357);
}

fn l_star_to_y(l: f32) -> f32 {
    return fpow(1.12426773749357 * l / (L_STAR_RANGE - l), 1.5831518565279648);
}

fn signed_div(a: f32, d: f32) -> f32 {
    return a / select(min(d, -GR_TINY), max(d, GR_TINY), d >= 0.0);
}

fn xyy_to_uv(xyy: vec3<f32>) -> vec2<f32> {
    let uvd = vec3<f32>(-0.783941002840055, 0.745273540913283, 0.318707282433486) * xyy.x
        + vec3<f32>(0.277512987809202, -0.205375866083878, 2.16743692732158) * xyy.y
        + vec3<f32>(0.153836578598858, -0.165478376301988, 0.291320554395942);
    let u = signed_div(uvd.x, uvd.z);
    let v = signed_div(uvd.y, uvd.z);
    let us = 1.39656225667 * u / (abs(u) + 1.49217352929);
    let vs = 1.4513954287 * v / (abs(v) + 1.52488637914);
    return vec2<f32>(-1.124983854323892 * us - 0.980483721769325 * vs, 1.86323315098672 * us + 1.971853092390862 * vs);
}

fn luv_to_jch(l_star: f32, l_white: f32, uv: vec2<f32>) -> vec3<f32> {
    let m2 = uv.x * uv.x + uv.y * uv.y;
    return vec3<f32>(l_star / l_white, 15.932993652962535 * fpow(max(l_star, 0.0), 0.6523997524738018) * fpow(m2, 0.6007557017508491) / l_white, atan2(uv.y, uv.x));
}

fn jch_to_xyy(jch: vec3<f32>, l_white: f32) -> vec3<f32> {
    let l_star = clamp(jch.x * l_white, 0.0, L_STAR_UPPER_LIMIT);
    var m = 0.0;
    if l_star != 0.0 {
        m = fpow(max(jch.y * l_white / (15.932993652962535 * fpow(l_star, 0.6523997524738018)), 0.0), 0.8322850678616855);
    }
    let up = m * cos(jch.z);
    let vp = m * sin(jch.z);
    let us = -5.037522385190711 * up - 2.504856328185843 * vp;
    let vs = 4.760029407436461 * up + 2.874012963239247 * vp;
    let u = -1.49217352929 * us / (abs(us) - 1.39656225667);
    let v = -1.52488637914 * vs / (abs(vs) - 1.4513954287);
    let xyd = vec3<f32>(0.167171472114775, -0.150959086409163, 0.940254742367256) * u
        + vec3<f32>(0.141299802443708, -0.155185060382272, 1.0) * v
        + vec3<f32>(-0.00801531300850582, -0.00843312433578007, -0.0256325967652889);
    return vec3<f32>(signed_div(xyd.x, xyd.z), signed_div(xyd.y, xyd.z), l_star_to_y(l_star));
}

const HCB_EXP: f32 = 1.33654221029386;

fn jch_to_hcb(jch: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(jch.z, jch.y, jch.x * (fpow(max(jch.y, 0.0), HCB_EXP) + 1.0));
}

fn hcb_to_jch(hcb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(hcb.z / (fpow(max(hcb.y, 0.0), HCB_EXP) + 1.0), hcb.y, hcb.x);
}

fn hsb_to_jch(hsb: vec3<f32>) -> vec3<f32> {
    let c = hsb.y * hsb.z;
    return vec3<f32>(hsb.z / (fpow(max(c, 0.0), HCB_EXP) + 1.0), c, hsb.x);
}

fn jch_to_hsb(jch: vec3<f32>) -> vec3<f32> {
    let b = jch.x * (fpow(max(jch.y, 0.0), HCB_EXP) + 1.0);
    return vec3<f32>(jch.z, select(0.0, jch.y / b, b > 0.0), b);
}

fn gamut_lookup(hue: f32) -> f32 {
    let n = f32(GB_LUT_ELEM);
    let x = n * (hue + GR_PI) / (2.0 * GR_PI);
    let xp = floor(x);
    let k = i32(GB_LUT_ELEM);
    let i = u32(((i32(xp) % k) + k) % k);
    let j = u32(((i32(xp) + 1) % k + k) % k);
    let f = x - xp;
    let a = gb(GB_GAMUT + i);
    if f == 0.0 {
        return a;
    }
    return a + f * (gb(GB_GAMUT + j) - a);
}

fn soft_clip(x: f32, soft: f32, hard: f32) -> f32 {
    let norm = hard - soft;
    if x > soft && norm > 0.0 {
        return soft + (1.0 - exp(-(x - soft) / norm)) * norm;
    }
    return x;
}

fn boundary_saturation(jch: vec3<f32>, l_white: f32) -> f32 {
    let max_m2 = gamut_lookup(jch.z);
    let max_c = 15.932993652962535 * fpow(max(jch.x * l_white, 0.0), 0.6523997524738018) * fpow(max(max_m2, 0.0), 0.6007557017508491) / l_white;
    return jch_to_hsb(vec3<f32>(jch.x, max_c, jch.z)).y;
}

// ---------------------------------------------------------------- Filmlight Yrg (`color_balance`)
fn lms_to_y(lms: vec3<f32>) -> f32 {
    return 0.68990272 * lms.x + 0.34832189 * lms.y;
}

fn opacities(x: f32) -> vec3<f32> {
    let sw = gb(GB_MASK);
    let hw = gb(GB_MASK + 1u);
    let mw = gb(GB_MASK + 2u);
    let fulcrum = gb(GB_MASK + 3u);
    let off = x - fulcrum;
    let norm = off / fulcrum;
    let alpha = 1.0 / (1.0 + exp(norm * sw));
    let beta = 1.0 / (1.0 + exp(-norm * hw));
    let gamma = exp(-off * off * mw / 4.0) * (1.0 - alpha) * (1.0 - alpha) * (1.0 - beta) * (1.0 - beta) * 8.0;
    return vec3<f32>(alpha, gamma, beta);
}

// `color_balance::global_apply`
fn global_apply(xyz: vec3<f32>) -> vec3<f32> {
    let rgb = xyz_to_srgb(xyz);
    var lab = to_oklab(vec3<f32>(gr_encode(rgb.x), gr_encode(rgb.y), gr_encode(rgb.z)));
    let w = smoothstep_(0.0, 0.12, lab.x) * (1.0 - smoothstep_(0.94, 1.0, lab.x));
    lab.y = lab.y + gb(GB_GLOBAL + 1u) * w;
    lab.z = lab.z + gb(GB_GLOBAL + 2u) * w;
    let enc = from_oklab(lab);
    return srgb_to_xyz(vec3<f32>(gr_decode(enc.x), gr_decode(enc.y), gr_decode(enc.z)));
}

// Lift, gain and power of one channel of the grading RGB.
fn grade_channel(g0: f32, op: vec3<f32>, sh: f32, hi: f32, mi: f32) -> f32 {
    let g = g0 * ((1.0 - op.z) * ((1.0 - op.x) + op.x * sh) + op.z * hi);
    return sign(g) * fpow_abs(g, mi);
}

// `color_balance::Grade::pixel`: one encoded colour → graded, encoded.
fn grade_direct(enc: vec3<f32>) -> vec3<f32> {
    let rgb = max(vec3<f32>(gr_decode(enc.x), gr_decode(enc.y), gr_decode(enc.z)), vec3<f32>(0.0));
    let lms = xyz_to_lms(srgb_to_xyz(rgb));
    // the Y of `lms_to_yrg`
    let y = max(lms_to_y(lms), 0.0);
    let op = opacities(fpow(y, MASK_GAMMA));
    var g = lms_to_grading(lms);
    let sh = gb3(GB_SHADOWS);
    let hi = gb3(GB_HIGHLIGHTS);
    let mi = gb3(GB_MIDTONES);
    g = vec3<f32>(grade_channel(g.x, op, sh.x, hi.x, mi.x), grade_channel(g.y, op, sh.y, hi.y, mi.y), grade_channel(g.z, op, sh.z, hi.z, mi.z));
    var xyz = lms_to_xyz(grading_to_lms(g));
    if gb(GB_GLOBAL) != 0.0 {
        xyz = global_apply(xyz);
    }
    if gb(GB_FINE) == 0.0 {
        let o = xyz_to_srgb(xyz);
        if all(o >= vec3<f32>(0.0)) && all(o <= vec3<f32>(1.0)) {
            return vec3<f32>(gr_encode(o.x), gr_encode(o.y), gr_encode(o.z));
        }
    }
    let white = y_to_l_star(1.0);
    let xyy = xyz_to_xyy(xyz);
    let jch = luv_to_jch(y_to_l_star(xyy.z), white, xyy_to_uv(xyy));
    let hcb = jch_to_hcb(jch);
    let radius = length(hcb.yz);
    var sin_t = 0.0;
    var cos_t = 0.0;
    if radius > 0.0 {
        sin_t = hcb.y / radius;
        cos_t = hcb.z / radius;
    }
    let p = max(hcb.y, GR_TINY);
    let wv = sin_t * hcb.y + cos_t * hcb.z;
    var a = max(1.0 + dot(op, gb3(GB_SATURATION)), 0.0);
    let b = max(1.0 + dot(op, gb3(GB_BRILLIANCE)), 0.0);
    let max_a = length(vec2<f32>(p, wv)) / p;
    a = soft_clip(a, 0.5 * max_a, max_a);
    let p2 = (a - 1.0) * p;
    let w2 = sqrt(max(p * p * (1.0 - a * a) + wv * wv, 0.0)) * b;
    let hcb2 = vec3<f32>(hcb.x, max(cos_t * p2 + sin_t * w2, 0.0), max(-sin_t * p2 + cos_t * w2, 0.0));
    let jch2 = hcb_to_jch(hcb2);
    let bs = boundary_saturation(jch2, white);
    var hsb = vec3<f32>(hcb2.x, select(0.0, hcb2.y / hcb2.z, hcb2.z > 0.0), hcb2.z);
    hsb.y = soft_clip(hsb.y, 0.8 * bs, bs);
    let o = xyz_to_srgb(xyy_to_xyz(jch_to_xyy(hsb_to_jch(hsb), white)));
    return vec3<f32>(gr_encode(o.x), gr_encode(o.y), gr_encode(o.z));
}
