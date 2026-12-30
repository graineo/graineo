// Sigma's output stage on the card (`sigma_out_gpu.rs`), what its kernels share. Each kernel is this text plus its own
// `pixel` (`sigma_out_gpu/counts.wgsl`, `classic.wgsl`, `own.wgsl`) and an entry (`entry.wgsl`, `entry_wide.wgsl`), compiled
// on its own: one kernel for everything takes the compiler of Direct3D a minute. For the counts of Sigma's base: counts (f32 RGB) → dehaze → tone equalizer and Fill Light
// factor → colour remap or monochrome luminance → saturation/vibrance → highlight neutralisation → highlight gamut →
// tone table → optional Q12 output matrix → gamma table, 16 bit per channel, two values per u32 word. Each step follows
// `render_counts_impl` / `RowOut` in lib.rs.

// p: parameters (see `sigma_out_gpu::Param`); u32 values are stored as bit patterns
@group(0) @binding(0) var<storage, read> p: array<f32>;
@group(0) @binding(1) var<storage, read> src: array<f32>;
@group(0) @binding(2) var<storage, read> fill: array<f32>;
@group(0) @binding(3) var<storage, read> tone: array<u32>;
@group(0) @binding(4) var<storage, read> gamma: array<u32>;
@group(0) @binding(5) var<storage, read_write> dst: array<u32>;
// tone equalizer packs: [offset of the second pack (0 = none), first pack, second pack], each as `tone_eq::Apply::pack`
// (header indices `tone_eq::PACK_*`); the second is Shadows/Highlights on its own mask
@group(0) @binding(6) var<storage, read> b: array<f32>;
// Classic: the high-pass of the sharpness, signed 16 bit, two per word, one per pixel of the counts
@group(0) @binding(7) var<storage, read> hp: array<u32>;

const F_REMAP: u32 = 1u;
const F_PRESENCE: u32 = 2u;
const F_GAMUT: u32 = 4u;
const F_Q12: u32 = 8u;
const F_FILL: u32 = 16u;
const F_MONO: u32 = 32u;
const F_FINE: u32 = 64u;
const F_ADOBE: u32 = 128u;
const F_DEHAZE: u32 = 256u;
const F_TEQ: u32 = 512u;
const F_NEUTRALIZE: u32 = 1024u;
const F_CLASSIC: u32 = 2048u;
const F_WIDE: u32 = 4096u;
const F_FOVEON_2003: u32 = 8192u;
const F_FOG: u32 = 16384u;
const F_RETURN: u32 = 32768u;
const F_VIEW: u32 = 65536u;

fn pu(i: u32) -> u32 { return bitcast<u32>(p[i]); }
fn mat(o: u32, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(p[o] * v.x + p[o + 1u] * v.y + p[o + 2u] * v.z,
                     p[o + 3u] * v.x + p[o + 4u] * v.y + p[o + 5u] * v.z,
                     p[o + 6u] * v.x + p[o + 7u] * v.y + p[o + 8u] * v.z);
}

// `sigma_out::tone_index`: +0.5, truncate, lower 16 bits (exact in f32 for 0 ≤ v < 2²³)
fn tone_at(v: f32) -> u32 { return tone[u32(v + 0.5) & 0xffffu]; }

// `tone_fine`: linear between the table entries
fn tone_fine(v0: f32) -> f32 {
    let v = max(v0, 0.0);
    let i = u32(v);
    if (i + 1u >= 65536u) { return f32(tone[65535]); }
    let f = v - f32(i);
    let a = f32(tone[i]);
    return a + f * (f32(tone[i + 1u]) - a);
}

// `gamma_fine`: exact sRGB encoding of a tone value (scale value / 65536)
fn gamma_fine(t: f32) -> u32 {
    let x = clamp(t / 65536.0, 0.0, 1.0);
    var e: f32;
    if (x <= 0.0031308) { e = x * 12.92; } else { e = 1.055 * pow(x, 1.0 / 2.4) - 0.055; }
    return u32(e * 65535.0 + 0.5) & 0xffffu;
}

fn soft(x: f32, a: f32) -> f32 {
    if (x <= a) { return x; }
    return a + (1.0 - a) * (1.0 - exp(-(x - a) / (1.0 - a)));
}

// `highlight_gamut` (lib.rs), constants GAMUT_SOFT 0.8, GAMUT_SHOULDER 0.9, GAMUT_KNEE 0.8
fn highlight_gamut(rgb: vec3<f32>, white: f32) -> vec3<f32> {
    let hi = max(rgb.x, max(rgb.y, rgb.z));
    let knee = 0.8 * white;
    if (hi <= knee) { return rgb; }
    let y = max(0.2126 * rgb.x + 0.7152 * rgb.y + 0.0722 * rgb.z, 0.0);
    let d = rgb - vec3<f32>(y);
    let d_hi = max(max(d.x, max(d.y, d.z)), 0.0);
    let d_lo = min(min(d.x, min(d.y, d.z)), 0.0);
    let span = d_hi - d_lo;
    let r = span / white;
    let inside = all(rgb >= vec3<f32>(0.0)) && all(rgb <= vec3<f32>(white));
    if (r <= 0.8 && inside) { return rgb; }
    var k = 1.0;
    if (r > 0.8) { k = soft(r, 0.8) / r; }
    let l = y / white;
    let c = min(r / 0.25, 1.0);
    let g = white * ((1.0 - c) * min(l, 1.0) + c * soft(l, 0.9));
    if (d_hi > 0.0) { k = min(k, (white - g) / d_hi); }
    if (d_lo < 0.0) { k = min(k, g / -d_lo); }
    let cl = clamp(rgb, vec3<f32>(0.0), vec3<f32>(white));
    let spread = max(cl.x, max(cl.y, cl.z)) - min(cl.x, min(cl.y, cl.z));
    if (k * span > spread) { k = spread / max(span, 1e-6); }
    k = max(k, 0.0);
    let fitted = vec3<f32>(g) + k * d;
    var t = clamp((hi - knee) / (white - knee), 0.0, 1.0);
    t = t * t * (3.0 - 2.0 * t);
    return rgb + t * (fitted - rgb);
}

// `a / b` correctly rounded like the processor's division: the card's fast division may be off by an ulp, which
// moves values that sit on a rounding edge of the later integer codes (Classic: a whole code, visible in dark saturated
// colours). One correction step with the exact remainder.
fn div_exact(a: f32, b: f32) -> f32 {
    let q = a / b;
    let r = fma(-q, b, a);
    return q + r / b;
}

// `apply_presence` (lib.rs)
fn presence(rgb: vec3<f32>, saturation: f32, vibrance: f32) -> vec3<f32> {
    let y = 0.2126 * rgb.x + 0.7152 * rgb.y + 0.0722 * rgb.z;
    let mx = max(rgb.x, max(rgb.y, rgb.z));
    let mn = min(rgb.x, min(rgb.y, rgb.z));
    var current = 0.0;
    if (mx > 1e-6) { current = clamp(div_exact(mx - mn, mx), 0.0, 1.0); }
    var v: f32;
    if (vibrance > 0.0) { v = vibrance * (1.0 - current) * (1.0 - current); } else { v = vibrance * current; }
    let k = max((1.0 + saturation) * (1.0 + v), 0.0);
    return vec3<f32>(y) + (rgb - vec3<f32>(y)) * k;
}

fn sm(a0: f32, b0: f32, x: f32) -> f32 {
    let t = clamp((x - a0) / (b0 - a0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// ---- tone equalizer: `teq_gain` (tone_eq_gpu.wgsl, appended at load) on the packs in `b` ----

// ---- dehaze: `dehaze::Dehaze::pixel`, as `dehaze` in rawdev/src/gpu_out.wgsl; parameters p[56 …] ----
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
    let s = p[56];
    var reference = max(vec3<f32>(p[60], p[61], p[62]), vec3<f32>(DH_EPS));
    var q = pixel;
    var residual = vec3<f32>(0.0);
    if (s > 0.0) {
        let sub = min(2.0 * s, 1.0) * p[63];
        reference = max(dh_soft_subtract(reference, sub), vec3<f32>(DH_EPS));
        let value = dh_soft_subtract(pixel, sub);
        let rl = dot(reference, DH_LUMA);
        var fraction = rl / max(dot(value, DH_LUMA) + rl, DH_EPS);
        if (p[69] != 1.0) { fraction = pow(max(fraction, 0.0), 1.0 - (1.0 - p[69]) * (1.0 - min(5.0 * dh_saturation(pixel), 1.0))); }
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
    if (s > 0.0) { fl = p[65]; }
    let gain = 1.0 / max(1.0 - transmission * s, fl);
    var out = residual + reference + (q - reference) * gain;
    var limit = sqrt((2.0 * raw_min + 0.5) * (2.0 * raw_min + 0.5) + 1.0) * dh_saturation(q);
    if (s > 0.0) {
        let sp = dh_saturation(pixel);
        let bright = clamp(dot(pixel, DH_LUMA) / max(p[64], DH_EPS), 0.0, 1.0);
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
    let nm = vec3<f32>(p[57], p[58], p[59]);
    let rgb = px * nm;
    var c = dh_core(max(rgb, vec3<f32>(0.0)));
    if (p[56] > 0.0) {
        c = c * vec3<f32>(p[66], p[67], p[68]) + min(rgb, vec3<f32>(0.0));
        let l3 = max(rgb - c, vec3<f32>(0.0)) / max(abs(rgb), vec3<f32>(1e-6));
        let loss = max(l3.x, max(l3.y, l3.z));
        if (loss > 0.0) { c = rgb + (c - rgb) * (1.0 / (1.0 + loss)); }
    } else {
        c += min(rgb, vec3<f32>(0.0));
    }
    return c / nm;
}

// ---- The look "Foveon 2003" of Merrill and Quattro (`foveon_2003.rs`): parameters p[105..112] = gains (3), chroma gains of
// the red, violet and green windows (3), weight of the green correction ----
const L_TO_XYZ = mat3x3<f32>(vec3<f32>(0.4124564, 0.2126729, 0.0193339), vec3<f32>(0.3575761, 0.7151522, 0.119192), vec3<f32>(0.1804375, 0.072175, 0.9503041));
const L_FROM_XYZ = mat3x3<f32>(vec3<f32>(3.2404548, -0.9692664, 0.05564342), vec3<f32>(-1.5371389, 1.8760109, -0.20402585), vec3<f32>(-0.49853155, 0.04155608, 1.0572252));
const L_TO_XYZ_ADOBE = mat3x3<f32>(vec3<f32>(0.5767309, 0.2973769, 0.0270343), vec3<f32>(0.185554, 0.6273491, 0.0706872), vec3<f32>(0.1881852, 0.0752741, 0.9911085));
const L_FROM_XYZ_ADOBE = mat3x3<f32>(vec3<f32>(2.041369, -0.9692661, 0.0134473), vec3<f32>(-0.5649465, 1.8760109, -0.1183897), vec3<f32>(-0.3446945, 0.041556, 1.0154096));
const L_WHITE = vec3<f32>(0.95047, 1.0, 1.08883);
fn lab_f(t: f32) -> f32 {
    if (t > 216.0 / 24389.0) { return pow(t, 1.0 / 3.0); }
    return (24389.0 / 27.0 * t + 16.0) / 116.0;
}
fn lab_f_inverse(f: f32) -> f32 {
    if (f > 6.0 / 29.0) { return f * f * f; }
    return 3.0 * (6.0 / 29.0) * (6.0 / 29.0) * (f - 4.0 / 29.0);
}
// raised-cosine window of +-35 degrees for an angle difference in degrees
fn l_window(delta: f32) -> f32 {
    let t = delta + 180.0;
    let d = abs(t - 360.0 * floor(t / 360.0) - 180.0);
    if (d < 35.0) { return 0.5 + 0.5 * cos(3.14159265 * d / 35.0); }
    return 0.0;
}
// `separate_in`: hue-selective chroma gain with the chroma gains `g` (red, violet, green) in the colour space of the matrices
fn l_separate_in(x: vec3<f32>, g: vec3<f32>, to_xyz: mat3x3<f32>, from_xyz: mat3x3<f32>) -> vec3<f32> {
    let xyz = (to_xyz * x) / L_WHITE;
    let fx = lab_f(xyz.x);
    let fy = lab_f(xyz.y);
    let fz = lab_f(xyz.z);
    let a = 500.0 * (fx - fy);
    let b = 200.0 * (fy - fz);
    let chroma = sqrt(a * a + b * b);
    if (chroma < 1e-4) { return x; }
    var hue = degrees(atan2(b, a));
    hue = hue - 360.0 * floor(hue / 360.0);
    let weight = g.x * l_window(hue - 30.0) + g.y * l_window(hue - 320.0) + g.z * l_window(hue - 140.0);
    let k = 1.0 + weight / (1.0 + (chroma / 70.0) * (chroma / 70.0));
    let fx2 = fy + (fx - fy) * k;
    let fz2 = fy - (fy - fz) * k;
    let xyz2 = vec3<f32>(lab_f_inverse(fx2), lab_f_inverse(fy), lab_f_inverse(fz2)) * L_WHITE;
    return from_xyz * xyz2;
}
fn l_separate(x: vec3<f32>) -> vec3<f32> {
    return l_separate_in(x, vec3<f32>(p[108], p[109], p[110]), L_TO_XYZ, L_FROM_XYZ);
}
fn l_raise_green(x: vec3<f32>, weight: f32) -> vec3<f32> {
    let red = 0.5293434 * x.x + 0.33019007 * x.y + 0.14057155 * x.z;
    let green = 0.09835133 * x.x + 0.8733934 * x.y + 0.02814843 * x.z;
    let r_root = pow(max(red, -0.008) + 0.008, 1.0 / 3.0);
    let g_root = pow(max(green, -0.008) + 0.008, 1.0 / 3.0);
    let d = (g_root - r_root) * 4096.0;
    if (d <= 0.0) { return x; }
    let raised = g_root + min(d, 200.0) * d * weight / 4096.0;
    let delta = raised * raised * raised - 0.008 - green;
    return x + vec3<f32>(-0.72768545, 1.2318428, -0.15327966) * delta;
}
// one pixel of counts; `p[6]` is the value of white
fn foveon_2003_px(rgb: vec3<f32>) -> vec3<f32> {
    let white = p[6];
    let x0 = rgb / white;
    // the gains act with an exponent that grows with the brightness (see `Look::pixel`)
    let y = clamp(0.2126 * x0.x + 0.7152 * x0.y + 0.0722 * x0.z, 0.0, 1.2);
    let e = p[112] + p[113] * sqrt(y);
    var x = x0 * pow(vec3<f32>(p[105], p[106], p[107]), vec3<f32>(e));
    if (min(x.x, min(x.y, x.z)) >= 0.0) {
        if (p[108] != 0.0 || p[109] != 0.0 || p[110] != 0.0) { x = l_separate(x); }
        if (p[111] != 0.0) { x = l_raise_green(x, p[111]); }
    }
    return x * white;
}

// ---- too bright highlights brought back (`highlight_return::Return`): pack at p[118] in `b`, header 0 strength, 1 knee,
// 2 top, 3 slope, 4 log2 of the end of the curve, 5 brightest count, 6/7 grid of the trust (0 = everything measured),
// 8/9 cell of the first pixel, 10/11 cells per pixel, 12 offset of the mask pack, 13 less darkening of a guess (0 = one top everywhere), 14 at the end of the slider; the trust cells, the
// share of the return and (13 set) the tops on the same grid follow the header ----
// brightness of the surroundings relative to the pixel's own (EV); `q`: the pixel as the mask knows it
fn back_around(o: u32, x: u32, y: u32, q: vec3<f32>) -> f32 {
    let t = o + u32(b[o + 12u]);
    let own = log2(max(sqrt((q.x * q.x + q.y * q.y + q.z * q.z) * (1.0 / 3.0)), b[t + 4u])) - b[t + 3u];
    return teq_parts(t, i32(x), i32(y), q).y - own;
}
// `sh_zones::SH_MAX_FALL`
const BACK_FALL: f32 = 0.7;
// `Return::shoulder`: knee, top, slope
fn back_curve(o: u32, x: u32, y: u32) -> vec3<f32> {
    if (b[o + 13u] == 0.0) { return vec3<f32>(b[o + 1u], b[o + 2u], b[o + 3u]); }
    let top = back_cells(o, o + 15u + 2u * u32(b[o + 6u]) * u32(b[o + 7u]), x, y);
    let knee = min(-0.3 - 0.35 * top, top * (1.0 - 1.0 / BACK_FALL) - 0.15);
    return vec3<f32>(knee, top, top / (top - knee - 0.15));
}
// `Shoulder::ev`
fn back_ev(c: vec3<f32>, z: f32) -> f32 {
    var t = max(min(z, c.y) - c.x, 0.0);
    if (t < 0.3) { t = t * t / 0.6; } else { t = t - 0.15; }
    return -c.z * t;
}
// `Shoulder::pixel`
fn back_shoulder(o: u32, c: vec3<f32>, v: vec3<f32>, around: f32, strength: f32) -> vec3<f32> {
    let z = log2(max(v, vec3<f32>(1.0))) + vec3<f32>(around - b[o + 4u]);
    let ev = vec3<f32>(back_ev(c, z.x), back_ev(c, z.y), back_ev(c, z.z));
    let least = min(ev.x, min(ev.y, ev.z));
    if (least == 0.0) { return v; }
    let second = min(max(z.x, z.y), min(max(z.x, z.z), max(z.y, z.z)));
    let along = sm(-2.2, 0.0, second);
    return v * exp2(strength * (ev + along * (vec3<f32>(least) - ev)));
}
// `Places::at`; `c`: first of the cells
fn back_cells(o: u32, c: u32, x: u32, y: u32) -> f32 {
    let gw = u32(b[o + 6u]);
    let gh = u32(b[o + 7u]);
    let u = clamp(b[o + 8u] + f32(x) * b[o + 10u], 0.0, f32(gw - 1u));
    let v = clamp(b[o + 9u] + f32(y) * b[o + 11u], 0.0, f32(gh - 1u));
    let x0 = u32(u);
    let y0 = u32(v);
    let x1 = min(x0 + 1u, gw - 1u);
    let y1 = min(y0 + 1u, gh - 1u);
    let top = mix(b[c + y0 * gw + x0], b[c + y0 * gw + x1], u - f32(x0));
    let bottom = mix(b[c + y1 * gw + x0], b[c + y1 * gw + x1], u - f32(x0));
    return mix(top, bottom, v - f32(y0));
}
// `Return::strength`
fn back_strength(o: u32, x: u32, y: u32) -> f32 {
    if (b[o + 6u] == 0.0) { return b[o]; }
    return b[o] * back_cells(o, o + 15u + u32(b[o + 6u]) * u32(b[o + 7u]), x, y);
}
// `Return::pixel`; `s`: index of the counts
fn back_pixel(rgb: vec3<f32>, q: vec3<f32>, s: u32) -> vec3<f32> {
    let o = pu(118u);
    let x = s % pu(2u);
    let y = s / pu(2u);
    let back = back_shoulder(o, back_curve(o, x, y), rgb, back_around(o, x, y, q), back_strength(o, x, y));
    if (b[o + 6u] == 0.0 || all(back == rgb)) { return back; }
    let sure = back_cells(o, o + 15u, x, y);
    if (sure >= 1.0) { return back; }
    let tint = min(rgb, vec3<f32>(b[o + 5u]));
    let k = min(sqrt(dot(back, back) / 3.0) / max(sqrt(dot(tint, tint) / 3.0), 1.0), 1.0);
    let k_up = k + (1.0 - k) * b[o + 13u];
    let guess = (1.0 - sure) * clamp((1.0 - sqrt(dot(back, back) / 3.0) / sqrt(dot(rgb, rgb) / 3.0)) * 30.0, 0.0, 1.0);
    return back * (1.0 - guess) + tint * k_up * guess;
}

// `highlight_return::view::colour` for the colours before and with the return, as 16-bit values
fn back_view(was_rgb: vec3<f32>, now_rgb: vec3<f32>, s: u32) -> vec3<u32> {
    let o = pu(118u);
    let was = log2(max(max(was_rgb.x, max(was_rgb.y, was_rgb.z)), 1.0)) - b[o + 4u];
    let now = log2(max(max(now_rgb.x, max(now_rgb.y, now_rgb.z)), 1.0)) - b[o + 4u];
    let ground = vec3<f32>(0.3 * exp2(min(was, 0.0) / 2.2));
    let over = sm(0.0, 0.05, was);
    var c = ground;
    if (over > 0.0) {
        var sure = 1.0;
        if (b[o + 6u] != 0.0) { sure = back_cells(o, o + 15u, s % pu(2u), s / pu(2u)); }
        let still = sm(0.0, 1.0, max(now, 0.0) / min(was, 0.15));
        let measured = mix(vec3<f32>(0.16, 0.5, 1.0), mix(vec3<f32>(1.0, 0.55, 0.08), vec3<f32>(1.0), b[o + 14u]), still);
        c = mix(ground, mix(measured, vec3<f32>(1.0), 1.0 - sm(0.35, 0.65, sure)), over);
    }
    return vec3<u32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)) * 65535.0 + 0.5);
}

// `tone_wide`: the tone curve over the whole real axis (inside 0 … max as the 16-bit output, above continued
// proportionally, below 0 point-symmetric)
fn tone_wide(v: f32, mc: f32, fine: bool) -> f32 {
    let a = abs(v);
    let x = min(a, mc);
    var t: f32;
    if (fine) { t = tone_fine(x); } else { t = f32(tone_at(x)); }
    if (a > mc) { t = t * a / max(mc, 1.0); }
    return select(t, -t, v < 0.0);
}

// exact sRGB encoding over the whole real axis (`graineo_color::srgb_encode`)
fn encode_ext(x: f32) -> f32 {
    if (x <= 0.0031308) { return x * 12.92; }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

// ---- the steps every kernel of this stage takes the same way ----

// A pixel on its way: the scaled colour (`rgb`), the colour before the factor (`q`, as the masks know it), the factor of
// tone equalizer and Fill Light (`f`) and the index of the pixel in the source (`s`).
struct Head {
    rgb: vec3<f32>,
    q: vec3<f32>,
    f: f32,
    s: u32,
}

// index of output pixel `i` in the source
fn source_index(i: u32) -> u32 { return (pu(4u) + i / pu(0u)) * pu(2u) + pu(3u) + i % pu(0u); }
fn source(s: u32) -> vec3<f32> { return vec3<f32>(src[s * 3u], src[s * 3u + 1u], src[s * 3u + 2u]); }

// dehaze, tone equalizer and Fill Light on the source pixel `s` of the value `q0`
fn adjusted(q0: vec3<f32>, s: u32) -> Head {
    let flags = pu(5u);
    var q = q0;
    if ((flags & F_DEHAZE) != 0u) { q = dehaze(q); }
    var f = 1.0;
    if ((flags & F_TEQ) != 0u) { f = teq_gain(i32(s % pu(2u)), i32(s / pu(2u)), q); }
    if ((flags & F_FILL) != 0u) {
        // `FillLightCurve::factor`
        f = f * exp(p[12] * tanh(p[13] * fill[s]));
    }
    return Head(q * f, q, f, s);
}

// the look "Foveon 2003" and saturation/vibrance
fn looks(rgb0: vec3<f32>) -> vec3<f32> {
    let flags = pu(5u);
    var rgb = rgb0;
    if ((flags & F_FOVEON_2003) != 0u) { rgb = foveon_2003_px(rgb); }
    if ((flags & F_PRESENCE) != 0u) { rgb = presence(rgb, p[9], p[10]); }
    return rgb;
}

// highlight neutralisation; `lv`: sensor levels of the pixel, `v`: its white-balanced layers
fn neutralised(rgb: vec3<f32>, lv: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    let level = 0.03125 * lv.x + 0.03125 * lv.y + 0.9375 * lv.z;
    let t = clamp((level - 0.62) / 0.24, 0.0, 1.0) * p[70];
    if (t <= 0.0) { return rgb; }
    let gray = 0.25 * v.x + 0.5 * v.y + 0.25 * v.z;
    return rgb + t * (vec3<f32>(gray) - rgb);
}

// the picture of what is brought back instead of the photo (F_VIEW)
fn shown(rgb: vec3<f32>, hd: Head) -> vec3<u32> { return back_view(rgb, back_pixel(rgb, hd.q, hd.s), hd.s); }
fn shown_wide(rgb: vec3<f32>, hd: Head) -> vec3<f32> { return vec3<f32>(shown(rgb, hd)) / 65535.0; }

// highlights brought back, highlight gamut
fn fitted(rgb0: vec3<f32>, hd: Head) -> vec3<f32> {
    let flags = pu(5u);
    var rgb = rgb0;
    if ((flags & F_RETURN) != 0u) { rgb = back_pixel(rgb, hd.q, hd.s); }
    if ((flags & F_GAMUT) != 0u) { rgb = highlight_gamut(rgb, p[8]); }
    return rgb;
}

// `mono_luma` of the white-balanced layers `v`, highlights brought back, tone curve and gamma
fn mono(v: vec3<f32>, hd: Head) -> vec3<u32> {
    let flags = pu(5u);
    var l = clamp((p[35] * max(v.x, 0.0) + p[36] * max(v.y, 0.0) + p[37] * max(v.z, 0.0)) * p[11], 0.0, p[7]);
    if ((flags & F_RETURN) != 0u) {
        let ro = pu(118u);
        let x = hd.s % pu(2u);
        let y = hd.s / pu(2u);
        let was = l;
        l = back_shoulder(ro, back_curve(ro, x, y), vec3<f32>(l), back_around(ro, x, y, hd.q), back_strength(ro, x, y)).x;
        if ((flags & F_VIEW) != 0u) { return back_view(vec3<f32>(was), vec3<f32>(l), hd.s); }
    }
    var o: u32;
    if ((flags & F_FINE) != 0u) { o = gamma_fine(tone_fine(l)); } else { o = gamma[tone_at(l)]; }
    return vec3<u32>(o);
}

// one row of the Q12 matrix on the toned values: the place in the gamma table
fn q12_row(r: u32, t: vec3<u32>) -> u32 {
    let m = vec3<i32>(bitcast<i32>(pu(38u + 3u * r)), bitcast<i32>(pu(39u + 3u * r)), bitcast<i32>(pu(40u + 3u * r)));
    let sum = 2048 + m.x * i32(t.x) + m.y * i32(t.y) + m.z * i32(t.z);
    return u32(clamp(sum >> 12u, 0, 65535));
}

// tone curve, output matrix and gamma: three 16-bit values
fn encoded(rgb: vec3<f32>) -> vec3<u32> {
    let flags = pu(5u);
    let mc = p[6];
    if ((flags & F_FINE) != 0u) {
        var t = vec3<f32>(tone_fine(clamp(rgb.x, 0.0, mc)), tone_fine(clamp(rgb.y, 0.0, mc)), tone_fine(clamp(rgb.z, 0.0, mc)));
        if ((flags & F_ADOBE) != 0u) { t = mat(47u, t); }
        return vec3<u32>(gamma_fine(t.x), gamma_fine(t.y), gamma_fine(t.z));
    }
    let t = vec3<u32>(tone_at(clamp(rgb.x, 0.0, mc)), tone_at(clamp(rgb.y, 0.0, mc)), tone_at(clamp(rgb.z, 0.0, mc)));
    if ((flags & F_Q12) == 0u) {
        return vec3<u32>(gamma[t.x], gamma[t.y], gamma[t.z]);
    }
    // `write_px` with the Q12 matrix: wrapping i32 sums, arithmetic shift
    // (each row by itself: see `hue_axes` in quattro_axes.wgsl)
    return vec3<u32>(gamma[q12_row(0u, t)], gamma[q12_row(1u, t)], gamma[q12_row(2u, t)]);
}

// the same for the wide-gamut output (`RowOut::Wide`): extended sRGB-encoded floats, unclipped
fn encoded_wide(rgb: vec3<f32>) -> vec3<f32> {
    let flags = pu(5u);
    let mc = p[6];
    let fine = (flags & F_FINE) != 0u;
    var t = vec3<f32>(tone_wide(rgb.x, mc, fine), tone_wide(rgb.y, mc, fine), tone_wide(rgb.z, mc, fine));
    if ((flags & F_ADOBE) != 0u) { t = mat(47u, t); }
    return vec3<f32>(encode_ext(t.x / 65536.0), encode_ext(t.y / 65536.0), encode_ext(t.z / 65536.0));
}
