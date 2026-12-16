// Sigma's output stage on the card (`sigma_out_gpu.rs`): counts (f32 RGB) → dehaze → tone equalizer and Fill Light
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
// tone equalizer gain as packed by `tone_eq::Apply::pack` (header indices `tone_eq::PACK_*`)
@group(0) @binding(6) var<storage, read> tq: array<f32>;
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

// ---- Classic output step (`classic_new::output`): constant tables after Sigma's gamma table (offsets of
// `classic_new::output::gpu`), its three tone tables after Sigma's tone table ----
const C_ROOT: u32 = 65536u;
const C_EXPONENT: u32 = 131072u;
const C_RUNS: u32 = 196608u;
const C_GAMMA: u32 = 229504u;
const C_INPUT: u32 = 295040u;
const C_CURVE: u32 = 360576u;
const C_BUCKETS: u32 = 361600u;
const C_ENC2003: u32 = 365696u;

fn c_root(i: i32) -> i32 { return bitcast<i32>(gamma[C_ROOT + (u32(i) & 0xffffu)]); }
fn c_exponent(i: i32) -> i32 { return bitcast<i32>(gamma[C_EXPONENT + (u32(i) & 0xffffu)]); }
// Rust's `f32::round` (half away from zero)
fn round_away(v: f32) -> f32 { return sign(v) * floor(abs(v) + 0.5); }

// `output::index_from_position`
fn c_index(lin: f32) -> i32 {
    let code = min(i32(round_away(lin)), 0x7fff);
    if (code >= -128) {
        let run = gamma[C_RUNS + u32(code + 128)];
        let start = i32(run & 0xffffu);
        let n = i32(run >> 16u);
        if (n > 1 && n <= 64) {
            let pos = i32(clamp(floor(((lin - f32(code)) + 0.5) * f32(n)), 0.0, f32(n - 1)));
            return start + pos;
        }
        if (n == 1) { return start; }
    }
    return c_root(code);
}

// `ColorSpace::encode_px`: the sampled sRGB curve inverted piecewise linearly, or Adobe's gamma
fn c_encode(y0: f32) -> u32 {
    let y = clamp(y0, 0.0, 1.0);
    var x: f32;
    if ((pu(102u) & 2u) != 0u) {
        x = pow(y, p[103]);
    } else {
        let v = y * 65535.0;
        let bucket = min(u32(y * 4096.0), 4095u);
        // `segment_end`
        var hi = clamp(gamma[C_BUCKETS + bucket], 1u, 1023u);
        loop {
            if (hi <= 1u || bitcast<f32>(gamma[C_CURVE + hi - 1u]) < v) { break; }
            hi -= 1u;
        }
        loop {
            if (hi >= 1023u || !(bitcast<f32>(gamma[C_CURVE + hi]) < v)) { break; }
            hi += 1u;
        }
        let a = bitcast<f32>(gamma[C_CURVE + hi - 1u]);
        let b = bitcast<f32>(gamma[C_CURVE + hi]);
        var f = 0.0;
        if (b > a) { f = (v - a) / (b - a); }
        x = (f32(hi - 1u) + f) / 1023.0;
    }
    return u32(min(x * 65535.0 + 0.5, 65535.0));
}

// `output::finish_2003`: the linear 13-bit matrix, the soft toe, the output curve table
fn c_finish_2003(t: vec3<i32>) -> vec3<u32> {
    var v: vec3<i32>;
    for (var r = 0u; r < 3u; r++) {
        v[r] = (bitcast<i32>(pu(83u + 3u * r + 2u)) * t.z + bitcast<i32>(pu(83u + 3u * r + 1u)) * t.y + bitcast<i32>(pu(83u + 3u * r)) * t.x + 0x1000) >> 13u;
    }
    if ((pu(102u) & 8u) != 0u) {
        // the colour separation of the look on the linear output values (`classic_separate_pixel`)
        let x = vec3<f32>(v) / 4096.0;
        if (min(x.x, min(x.y, x.z)) >= 0.0) {
            let g = vec3<f32>(p[114], p[115], p[116]);
            var y: vec3<f32>;
            if ((pu(102u) & 2u) != 0u) { y = l_separate_in(x, g, L_TO_XYZ_ADOBE, L_FROM_XYZ_ADOBE); } else { y = l_separate_in(x, g, L_TO_XYZ, L_FROM_XYZ); }
            v = vec3<i32>(floor(y * 4096.0 + 0.5));
        }
    }
    let top = max(v.x, max(v.y, v.z));
    let width = max(512 - (top >> 1u), 32);
    let limit = 512 - width;
    var o: vec3<u32>;
    for (var r = 0u; r < 3u; r++) {
        var c = v[r];
        if (c < limit) {
            let q = c + 512 + width;
            if (q < 0) { c = -width; } else { c = ((q * q) >> 11u) - width; }
        }
        o[r] = gamma[C_ENC2003 + u32(clamp(c, 0, 0x7fff))];
    }
    return o;
}

// `Output::pixel`: linear codes → 16-bit output
fn c_pixel(lin: vec3<i32>) -> vec3<u32> {
    var t: vec3<i32>;
    for (var c = 0u; c < 3u; c++) {
        let w = c_root(min(lin[c], 0x7fff));
        t[c] = i32(tone[65536u * (c + 1u) + (u32(w) & 0xffffu)]);
    }
    if ((pu(102u) & 4u) != 0u) { return c_finish_2003(t); }
    var l: vec3<f32>;
    for (var r = 0u; r < 3u; r++) {
        let row = (bitcast<i32>(pu(83u + 3u * r + 2u)) * t.z + bitcast<i32>(pu(83u + 3u * r + 1u)) * t.y + bitcast<i32>(pu(83u + 3u * r)) * t.x + 0x800) >> 12u;
        l[r] = bitcast<f32>(gamma[C_INPUT + gamma[C_GAMMA + (u32(row) & 0xffffu)]]);
    }
    let y = mat(92u, l);
    return vec3<u32>(c_encode(y.x), c_encode(y.y), c_encode(y.z));
}

fn c_high_pass(s: u32) -> i32 {
    let word = hp[s >> 1u];
    return bitcast<i32>(word << (16u * (1u - (s & 1u)))) >> 16u;
}

// A product rounded on its own, as the processor computes it: the card's compiler fuses `a * b + c` into one
// multiply-add (one rounding less), which moves values that sit on a rounding edge of the later integer codes by a
// whole code (Classic: visible in dark saturated colours). ORing a zero the compiler cannot know (p[104] = 0) keeps
// the product a separate, rounded value (`kept` likewise keeps partial sums from being regrouped).
fn kept(v: f32) -> f32 { return bitcast<f32>(bitcast<u32>(v) | pu(104u)); }
fn rounded_mul(a: f32, b: f32) -> f32 { return kept(a * b); }

// `mat` with the processor's rounding: ((m0·x + m1·y) + m2·z), each product rounded
fn mat_exact(o: u32, v: vec3<f32>) -> vec3<f32> {
    var r: vec3<f32>;
    for (var i = 0u; i < 3u; i++) {
        let k = o + 3u * i;
        r[i] = kept(rounded_mul(p[k], v.x) + rounded_mul(p[k + 1u], v.y)) + rounded_mul(p[k + 2u], v.z);
    }
    return r;
}

// `apply_presence` with the processor's rounding (the Classic codes are rounded to integers right after)
fn presence_exact(rgb: vec3<f32>, saturation: f32, vibrance: f32) -> vec3<f32> {
    let y = kept(rounded_mul(0.2126, rgb.x) + rounded_mul(0.7152, rgb.y)) + rounded_mul(0.0722, rgb.z);
    let mx = max(rgb.x, max(rgb.y, rgb.z));
    let mn = min(rgb.x, min(rgb.y, rgb.z));
    var current = 0.0;
    if (mx > 1e-6) { current = clamp(div_exact(mx - mn, mx), 0.0, 1.0); }
    var v: f32;
    if (vibrance > 0.0) { v = rounded_mul(vibrance, rounded_mul(1.0 - current, 1.0 - current)); } else { v = rounded_mul(vibrance, current); }
    let k = max(rounded_mul(1.0 + saturation, 1.0 + v), 0.0);
    return vec3<f32>(y + rounded_mul(rgb.x - y, k), y + rounded_mul(rgb.y - y, k), y + rounded_mul(rgb.z - y, k));
}

// the Classic branch of `render_counts_impl`: back to the camera, vibrance, the chain's linear codes, output step
fn classic(rgb: vec3<f32>, s: u32) -> vec3<u32> {
    let c = mat_exact(23u, rgb);
    var v = vec3<f32>(rounded_mul(c.x, p[32]), rounded_mul(c.y, p[33]), rounded_mul(c.z, p[34]));
    if (p[10] != 0.0) { v = presence_exact(v, 0.0, p[10]); }
    let lin = mat_exact(74u, v);
    let rounded = vec3<i32>(i32(round_away(lin.x)), i32(round_away(lin.y)), i32(round_away(lin.z)));
    if ((pu(102u) & 1u) == 0u) { return c_pixel(rounded); }
    // `pixel_with_sharpness`
    let h = c_high_pass(s);
    let d = ((h * bitcast<i32>(pu(101u))) >> 14u) - h;
    if (d == 0) { return c_pixel(rounded); }
    return c_pixel(vec3<i32>(c_exponent(c_index(lin.x) + d), c_exponent(c_index(lin.y) + d), c_exponent(c_index(lin.z) + d)));
}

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

// ---- tone equalizer: `tone_eq::Apply::gain` without the added table (the Sigma path has none), as `teq_parts` in
// rawdev/src/gpu_out.wgsl ----
fn teq_table(off: u32, len: u32, t: f32) -> f32 {
    let tt = clamp(t, 0.0, f32(len - 1u));
    let i = min(u32(tt), len - 2u);
    let f = tt - f32(i);
    return tq[off + i] + f * (tq[off + i + 1u] - tq[off + i]);
}
fn teq_coeff(off: u32, gw: i32, x0: i32, x1: i32, y0: i32, y1: i32, tx: f32, ty: f32) -> f32 {
    let top = tq[off + u32(y0 * gw + x0)] * (1.0 - tx) + tq[off + u32(y0 * gw + x1)] * tx;
    let bottom = tq[off + u32(y1 * gw + x0)] * (1.0 - tx) + tq[off + u32(y1 * gw + x1)] * tx;
    return top * (1.0 - ty) + bottom * ty;
}
fn teq_gain(x: u32, y: u32, c: vec3<f32>) -> f32 {
    let gw = i32(tq[0]);
    let gh = i32(tq[1]);
    let cell = tq[2];
    // `brightness`: Euclidean norm, grey keeps its value
    let lb = log2(max(sqrt((c.x * c.x + c.y * c.y + c.z * c.z) * (1.0 / 3.0)), tq[4]));
    let fx = clamp((tq[5] + (f32(x) + 0.5) * tq[7]) / cell - 0.5, 0.0, f32(gw - 1));
    let fy = clamp((tq[6] + (f32(y) + 0.5) * tq[7]) / cell - 0.5, 0.0, f32(gh - 1));
    let x0 = i32(fx);
    let y0 = i32(fy);
    let x1 = min(x0 + 1, gw - 1);
    let y1 = min(y0 + 1, gh - 1);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    let ca = teq_coeff(u32(tq[13]), gw, x0, x1, y0, y1, tx, ty);
    let cb = teq_coeff(u32(tq[14]), gw, x0, x1, y0, y1, tx, ty);
    let raw_zone = ca * lb + cb - tq[3] + tq[8];
    var zone = raw_zone;
    if (tq[9] > 0.5) { zone = (raw_zone + tq[10] + 4.0) * tq[11] - 4.0; }
    var ev = 0.0;
    if (tq[15] > 0.0) { ev += teq_table(u32(tq[15]), u32(tq[16]), (clamp(zone, -8.0, 0.0) + 8.0) * 512.0); }
    let a = tq[12];
    if (a != 0.0) {
        // `balance_ev`
        let pe = lb - tq[3] + tq[8];
        if (a > 0.0) {
            if (pe < -1.0 && zone < -1.0) { ev += a * (1.0 - sm(-4.5, -1.0, zone)) * (1.0 - sm(-4.0, -1.0, pe)); }
        } else {
            if (pe > -7.0 && zone > -6.5) { ev += a * sm(-6.5, -3.0, zone) * sm(-7.0, -4.0, pe); }
        }
    }
    if (ev == 0.0) { return 1.0; }
    return exp2(ev);
}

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

// The counts of output pixel `i` through dehaze, tone equalizer and Fill Light: the scaled colour (`rgb`), the
// colour before the Fill Light factor (`q`), the factor (`f`) and the index of the counts (`s`).
struct Head {
    rgb: vec3<f32>,
    q: vec3<f32>,
    f: f32,
    s: u32,
}

fn head(i: u32) -> Head {
    let flags = pu(5u);
    let w = pu(0u);
    let x = i % w;
    let yy = i / w;
    let s = (pu(4u) + yy) * pu(2u) + pu(3u) + x;
    var q = vec3<f32>(src[s * 3u], src[s * 3u + 1u], src[s * 3u + 2u]);
    if ((flags & F_DEHAZE) != 0u) { q = dehaze(q); }
    var f = 1.0;
    if ((flags & F_TEQ) != 0u) { f = teq_gain(pu(3u) + x, pu(4u) + yy, q); }
    if ((flags & F_FILL) != 0u) {
        // `FillLightCurve::factor`
        f = f * exp(p[12] * tanh(p[13] * fill[s]));
    }
    return Head(q * f, q, f, s);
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

// The colour steps between the Fill Light factor and the tone curve: remap, presence, highlight neutralisation,
// highlight gamut (counts in, counts out).
fn colour_steps(rgb0: vec3<f32>, q: vec3<f32>, f: f32) -> vec3<f32> {
    let flags = pu(5u);
    var rgb = rgb0;
    if ((flags & F_REMAP) != 0u) { rgb = mat(14u, rgb); }
    if ((flags & F_FOVEON_2003) != 0u) { rgb = foveon_2003_px(rgb); }
    if ((flags & F_PRESENCE) != 0u) { rgb = presence(rgb, p[9], p[10]); }
    if ((flags & F_NEUTRALIZE) != 0u) {
        // highlight neutralisation: sensor level from the counts back in camera space
        let cam = mat(23u, q * f);
        let lv = cam * vec3<f32>(p[71], p[72], p[73]);
        let level = 0.03125 * lv.x + 0.03125 * lv.y + 0.9375 * lv.z;
        let t = clamp((level - 0.62) / 0.24, 0.0, 1.0) * p[70];
        if (t > 0.0) {
            let v = cam * vec3<f32>(p[32], p[33], p[34]);
            let gray = 0.25 * v.x + 0.5 * v.y + 0.25 * v.z;
            rgb = rgb + t * (vec3<f32>(gray) - rgb);
        }
    }
    if ((flags & F_GAMUT) != 0u) { rgb = highlight_gamut(rgb, p[8]); }
    return rgb;
}

// one output pixel as three 16-bit values
fn pixel(i: u32) -> vec3<u32> {
    let flags = pu(5u);
    let hd = head(i);
    var rgb = hd.rgb;
    if ((flags & F_CLASSIC) != 0u) { return classic(rgb, hd.s); }
    let fine = (flags & F_FINE) != 0u;
    if ((flags & F_MONO) != 0u) {
        // `mono_luma` on the camera values
        let v = mat(23u, rgb) * vec3<f32>(p[32], p[33], p[34]);
        let l = clamp((p[35] * max(v.x, 0.0) + p[36] * max(v.y, 0.0) + p[37] * max(v.z, 0.0)) * p[11], 0.0, p[7]);
        var o: u32;
        if (fine) { o = gamma_fine(tone_fine(l)); } else { o = gamma[tone_at(l)]; }
        return vec3<u32>(o);
    }
    rgb = colour_steps(rgb, hd.q, hd.f);
    let mc = p[6];
    if (fine) {
        var t = vec3<f32>(tone_fine(clamp(rgb.x, 0.0, mc)), tone_fine(clamp(rgb.y, 0.0, mc)), tone_fine(clamp(rgb.z, 0.0, mc)));
        if ((flags & F_ADOBE) != 0u) { t = mat(47u, t); }
        return vec3<u32>(gamma_fine(t.x), gamma_fine(t.y), gamma_fine(t.z));
    }
    let t = vec3<u32>(tone_at(clamp(rgb.x, 0.0, mc)), tone_at(clamp(rgb.y, 0.0, mc)), tone_at(clamp(rgb.z, 0.0, mc)));
    if ((flags & F_Q12) == 0u) {
        return vec3<u32>(gamma[t.x], gamma[t.y], gamma[t.z]);
    }
    // `write_px` with the Q12 matrix: wrapping i32 sums, arithmetic shift
    var o: vec3<u32>;
    for (var r = 0u; r < 3u; r++) {
        var sum = 2048;
        for (var c = 0u; c < 3u; c++) {
            sum = sum + bitcast<i32>(pu(38u + 3u * r + c)) * i32(t[c]);
        }
        o[r] = gamma[u32(clamp(sum >> 12u, 0, 65535))];
    }
    return o;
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

// one output pixel of the wide-gamut output (`RowOut::Wide`): extended sRGB-encoded floats, unclipped (no Classic
// step, no monochrome, no Q12 matrix: they have no wide output)
fn pixel_wide(i: u32) -> vec3<f32> {
    let flags = pu(5u);
    let hd = head(i);
    let rgb = colour_steps(hd.rgb, hd.q, hd.f);
    let mc = p[6];
    let fine = (flags & F_FINE) != 0u;
    var t = vec3<f32>(tone_wide(rgb.x, mc, fine), tone_wide(rgb.y, mc, fine), tone_wide(rgb.z, mc, fine));
    if ((flags & F_ADOBE) != 0u) { t = mat(47u, t); }
    return vec3<f32>(encode_ext(t.x / 65536.0), encode_ext(t.y / 65536.0), encode_ext(t.z / 65536.0));
}

// the wide-gamut output: one thread per pair of pixels, three floats (as bits) per pixel
@compute @workgroup_size(256)
fn main_wide(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let pair = id.x + id.y * groups.x * 256u;
    let n = pu(0u) * pu(1u);
    for (var k = 0u; k < 2u; k++) {
        let i = pair * 2u + k;
        if (i >= n) { return; }
        let c = pixel_wide(i);
        dst[3u * i] = bitcast<u32>(c.x);
        dst[3u * i + 1u] = bitcast<u32>(c.y);
        dst[3u * i + 2u] = bitcast<u32>(c.z);
    }
}

// one thread per pair of pixels: six values, three words
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let pair = id.x + id.y * groups.x * 256u;
    let n = pu(0u) * pu(1u);
    let i = pair * 2u;
    if (i >= n) { return; }
    let a = pixel(i);
    var b = vec3<u32>(0u);
    if (i + 1u < n) { b = pixel(i + 1u); }
    dst[pair * 3u] = a.x | (a.y << 16u);
    dst[pair * 3u + 1u] = a.z | (b.x << 16u);
    if (i + 1u < n) { dst[pair * 3u + 2u] = b.y | (b.z << 16u); }
}
