// The kernel for the older Foveon cameras: their own output step instead of Sigma's tone table.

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

fn pixel(i: u32) -> vec3<u32> {
    let hd = head(i);
    return classic(hd.rgb, hd.s);
}
