// Colour mixer of processes 2 and 3 (`color_eq.rs`) on the GPU, one band of rows at a time: analysis (UCS chromaticity,
// prefilter, HSB, saturation gradient, covariance of the guide) and the slider-dependent part (corrections, their
// guided filter, gamut mapping and conversion back). The blurs are in look_gpu_blur.wgsl.
//
// Static tables (binding of the caller, `T`): decoding (65 537), encoding (65 537), gamut boundary (512),
// back-conversion table (256 × 64 × 64 × 3). Mixer tables (`E`): hue, saturation, brightness (512 each).

const DEC_OFF: u32 = 0u;
const ENC_OFF: u32 = 65537u;
const GAM_OFF: u32 = 131074u;
const BACK_OFF: u32 = 131586u;
const LUT_ELEM: u32 = 512u;
const BACK_H: u32 = 256u;
const BACK_S: u32 = 64u;
const BACK_B: u32 = 64u;
const BACK_MAX: f32 = 2.0;
const BACK_BLEND: f32 = 1.6;
const L_STAR_RANGE: f32 = 2.098883786377;
const L_STAR_UPPER_LIMIT: f32 = 2.09885;
const SAT_EFFECT: f32 = 2.0;
const BRIGHT_EFFECT: f32 = 8.0;
const MIN_BRIGHTNESS: f32 = 0.35;
const F32_EPSILON: f32 = 1.1920929e-7;
const DET_MIN: f32 = 4.0 * F32_EPSILON;

// --- tables (static tables in f7) ---

fn decode_t(v: f32) -> f32 {
    if !(v >= 0.0 && v < 1.0) {
        return srgb_decode(v);
    }
    let t = v * 65536.0;
    let i = min(u32(t), 65535u);
    let f = t - f32(i);
    return f7[DEC_OFF + i] + f * (f7[DEC_OFF + i + 1u] - f7[DEC_OFF + i]);
}

fn encode_t(v: f32) -> f32 {
    if v >= 1.0 {
        return srgb_encode(v);
    }
    let t = max(v, 0.0) * 65536.0;
    let i = min(u32(t), 65535u);
    let f = t - f32(i);
    return f7[ENC_OFF + i] + f * (f7[ENC_OFF + i + 1u] - f7[ENC_OFF + i]);
}

fn wrap(i: i32) -> u32 {
    return u32(((i % i32(LUT_ELEM)) + i32(LUT_ELEM)) % i32(LUT_ELEM));
}

// `ucs::lookup` of the gamut boundary.
fn gamut(hue: f32) -> f32 {
    let x = f32(LUT_ELEM) * (hue + PI) / (2.0 * PI);
    let xp = floor(x);
    let i = wrap(i32(xp));
    let j = wrap(i32(xp) + 1);
    let f = x - xp;
    let a = f7[GAM_OFF + i];
    if f == 0.0 {
        return a;
    }
    return a + f * (f7[GAM_OFF + j] - a);
}

fn satweight(s: f32) -> f32 {
    return 1.0 / (1.0 + fexp(-30.0 * clamp(s, -1.0, 1.0)));
}

// --- conversions (as color_eq.rs) ---

// Linear sRGB → (u, v, L*).
fn forward_px(r: f32, g: f32, b: f32) -> vec3<f32> {
    let x = 0.4124564 * r + 0.3575761 * g + 0.1804375 * b;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = 0.0193339 * r + 0.1191920 * g + 0.9503041 * b;
    let sum = x + y + z;
    var cx = 0.31271;
    var cy = 0.32902;
    if sum > 0.0 {
        cx = x / sum;
        cy = y / sum;
    }
    let ud = -0.783941002840055 * cx + 0.277512987809202 * cy + 0.153836578598858;
    let vd = 0.745273540913283 * cx - 0.205375866083878 * cy - 0.165478376301988;
    let dd = 0.318707282433486 * cx + 2.16743692732158 * cy + 0.291320554395942;
    let div = select(min(dd, -TINY), max(dd, TINY), dd >= 0.0);
    let u = ud / div;
    let v = vd / div;
    let us = 1.39656225667 * u / (abs(u) + 1.49217352929);
    let vs = 1.4513954287 * v / (abs(v) + 1.52488637914);
    let yh = pow_v(max(y, 0.0), 0.631651345306265);
    let l = L_STAR_RANGE * yh / (yh + 1.12426773749357);
    return vec3<f32>(-1.124983854323892 * us - 0.980483721769325 * vs, 1.86323315098672 * us + 1.971853092390862 * vs, l);
}

// L*, UV → HSB.
fn hsb_px(l: f32, u: f32, v: f32, lw: f32) -> vec3<f32> {
    let m2 = u * u + v * v;
    let j = l / lw;
    let c = 15.932993652962535 * pow_v(max(l, 0.0), 0.6523997524738018) * pow_v(m2, 0.6007557017508491) / lw;
    let b = j * (pow_v(max(c, 0.0), 1.33654221029386) + 1.0);
    return vec3<f32>(fatan2(v, u), select(0.0, c / b, b > 0.0), b);
}

// Gamut mapping and conversion back of one HSB pixel to linear sRGB (`color_eq::back_px`).
fn back_px(h: f32, s0: f32, b: f32, m2max: f32, lw: f32, lk: f32) -> vec3<f32> {
    let E_C = 1.33654221029386;
    let E_L = 0.6523997524738018;
    let E_M = 0.6007557017508491;
    let E_R = 0.8322850678616855;
    var c = s0 * b;
    var lc = flog2(max(c, TINY));
    var j = b / (select(0.0, fexp2(E_C * lc), c > 0.0) + 1.0);
    let jl = j * lw;
    let lmc = lk + E_L * flog2(max(jl, TINY)) + E_M * flog2(max(m2max, TINY));
    let ok = jl > 0.0 && m2max > 0.0;
    let max_c = select(0.0, fexp2(lmc), ok);
    let bb = j * (select(0.0, fexp2(E_C * lmc), ok) + 1.0);
    let bs = select(0.0, max_c / bb, bb > 0.0);
    let soft = 0.8 * bs;
    let norm = bs - soft;
    let clipped = soft + (1.0 - fexp(-(s0 - soft) / max(norm, TINY))) * norm;
    let s = select(s0, clipped, s0 > soft && norm > 0.0);
    c = s * b;
    lc = flog2(max(c, TINY));
    j = b / (select(0.0, fexp2(E_C * lc), c > 0.0) + 1.0);
    let l_star = clamp(j * lw, 0.0, L_STAR_UPPER_LIMIT);
    let m = select(0.0, fexp2(E_R * (lc - lk - E_L * flog2(max(l_star, TINY)))), l_star != 0.0 && c > 0.0);
    let sc = fsincos(h);
    let up = m * sc.y;
    let vp = m * sc.x;
    let us = -5.037522385190711 * up - 2.504856328185843 * vp;
    let vs = 4.760029407436461 * up + 2.874012963239247 * vp;
    let u = -1.49217352929 * us / (abs(us) - 1.39656225667);
    let v = -1.52488637914 * vs / (abs(vs) - 1.4513954287);
    let xd = 0.167171472114775 * u + 0.141299802443708 * v - 0.00801531300850582;
    let yd = -0.150959086409163 * u - 0.155185060382272 * v - 0.00843312433578007;
    let dd = 0.940254742367256 * u + v - 0.0256325967652889;
    let div = select(min(dd, -TINY), max(dd, TINY), dd >= 0.0);
    let x = xd / div;
    let y = yd / div;
    let q = 1.12426773749357 * l_star / (L_STAR_RANGE - l_star);
    let yy = select(0.0, fexp2(1.5831518565279648 * flog2(q)), q > 0.0);
    let ydv = max(y, 1e-12);
    let xyz = vec3<f32>(x * yy / ydv, yy, (1.0 - x - y) * yy / ydv);
    return vec3<f32>(
        3.2404542 * xyz.x - 1.5371385 * xyz.y - 0.4985314 * xyz.z,
        -0.9692660 * xyz.x + 1.8760108 * xyz.y + 0.0415560 * xyz.z,
        0.0556434 * xyz.x - 0.2040259 * xyz.y + 1.0572252 * xyz.z,
    );
}

fn back_at(hh: u32, ss: u32, b0: u32, tb: f32) -> vec3<f32> {
    let i = BACK_OFF + 3u * ((hh * BACK_S + ss) * BACK_B + b0);
    let p = vec3<f32>(f7[i], f7[i + 1u], f7[i + 2u]);
    let q = vec3<f32>(f7[i + 3u], f7[i + 4u], f7[i + 5u]);
    return p + tb * (q - p);
}

// Trilinear look-up of the back-conversion table (`color_eq::back_lookup`); the caller checks s, b ≤ BACK_MAX.
fn back_lookup(h: f32, s: f32, b: f32) -> vec3<f32> {
    var fh = (h + PI) * (f32(BACK_H) / TAU);
    fh = fh - floor(fh / f32(BACK_H)) * f32(BACK_H);
    let h0 = min(u32(fh), BACK_H - 1u);
    let h1 = (h0 + 1u) % BACK_H;
    let th = fh - f32(h0);
    let fs = sqrt(max(s / BACK_MAX, 0.0)) * f32(BACK_S - 1u);
    let s0 = min(u32(fs), BACK_S - 2u);
    let ts = fs - f32(s0);
    let fb = sqrt(max(b / BACK_MAX, 0.0)) * f32(BACK_B - 1u);
    let b0 = min(u32(fb), BACK_B - 2u);
    let tb = fb - f32(b0);
    let p0 = back_at(h0, s0, b0, tb);
    let p1 = back_at(h0, s0 + 1u, b0, tb);
    let q0 = back_at(h1, s0, b0, tb);
    let q1 = back_at(h1, s0 + 1u, b0, tb);
    let a = p0 + ts * (p1 - p0);
    let c = q0 + ts * (q1 - q0);
    return a + th * (c - a);
}

// Encoded sRGB of an HSB colour after gamut mapping in process 3 (`color_eq::back_steady`): the table, the exact
// conversion beyond it, blended by smoothstep between BACK_BLEND and BACK_MAX. Parameters 6, 7 of eq_output.
fn back_steady(h: f32, s: f32, b: f32) -> vec3<f32> {
    let x = clamp((max(s, b) - BACK_BLEND) / (BACK_MAX - BACK_BLEND), 0.0, 1.0);
    let t = x * x * (3.0 - 2.0 * x);
    var a = vec3<f32>(0.0);
    if t < 1.0 {
        a = back_lookup(h, s, b);
        if t <= 0.0 {
            return a;
        }
    }
    let r = back_px(h, s, b, gamut(h), pf(6u), pf(7u));
    let e = vec3<f32>(encode_t(max(r.x, 0.0)), encode_t(max(r.y, 0.0)), encode_t(max(r.z, 0.0)));
    if t >= 1.0 {
        return e;
    }
    return a + t * (e - a);
}

// 2 × 2 covariance plus eps, inverted, times the 2-vector pairs (`color_eq::slopes`); `steady` = process 3 (no
// determinant limit, at least eps²).
fn slopes(c0: f32, c1: f32, c2: f32, eps: f32, p: vec2<f32>, q: vec2<f32>, steady: bool) -> vec4<f32> {
    let s0 = c0 + eps;
    let s1 = c1;
    let s2 = c1;
    let s3 = c2 + eps;
    var det = s0 * s3 - s1 * s2;
    if steady {
        det = max(det, eps * eps);
    } else if abs(det) <= DET_MIN {
        return vec4<f32>(0.0);
    }
    let i0 = s3 / det;
    let i1 = -s1 / det;
    let i2 = -s2 / det;
    let i3 = s0 / det;
    return vec4<f32>(p.x * i0 + p.y * i1, p.x * i2 + p.y * i3, q.x * i0 + q.y * i1, q.x * i2 + q.y * i3);
}

// --- kernels; parameter 0 is always the number of pixels of the band ---
// Buffers of a band: HSB has four channels (hue, saturation, brightness, hue shift of the mixer).

// Encoded input (f0, 3 per pixel) → UV (f1), L* (f2), [saturation, legacy strength] (f3). Static tables in f7.
// Parameter 1 = 1: also the terms of the guide's mean (f4, 2) and covariance (f5, 3) for the chromaticity prefilter.
@compute @workgroup_size(256)
fn eq_input(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    if k >= pu(0u) {
        return;
    }
    let e = vec3<f32>(f0[3u * k], f0[3u * k + 1u], f0[3u * k + 2u]);
    let r = decode_t(e.x);
    let gg = decode_t(e.y);
    let b = decode_t(e.z);
    let emx = max(max(e.x, e.y), e.z);
    let emn = min(min(e.x, e.y), e.z);
    let strength = select(0.0, min(2.5 * (emx - emn) / emx, 1.0), emx > 1e-6);
    let mx = max(max(r, gg), b);
    let mn = min(min(r, gg), b);
    let sat = select(0.0, (mx - mn) / mx, mx > 1e-6 && mx - mn > 1e-6);
    let f = forward_px(r, gg, b);
    f1[2u * k] = f.x;
    f1[2u * k + 1u] = f.y;
    f2[k] = f.z;
    f3[2u * k] = sat;
    f3[2u * k + 1u] = strength;
    if pu(1u) == 1u {
        f4[2u * k] = f.x;
        f4[2u * k + 1u] = f.y;
        f5[3u * k] = f.x * f.x;
        f5[3u * k + 1u] = f.x * f.y;
        f5[3u * k + 2u] = f.y * f.y;
    }
}

// Covariance of the guide from its blurred mean and blurred products (as `color_eq::covariance`).
fn covariance(mu: f32, mv: f32, t0: f32, t1: f32, t2: f32) -> vec3<f32> {
    return vec3<f32>(t0 - mu * mu, t1 - mu * mv, t2 - mv * mv);
}

// Chromaticity prefilter, slopes of the guide on itself: blurred mean f1, blurred products f2 → a (f3, 4), b (f4, 2).
// Parameter 1 = 1: process 3 (no determinant limit, `color_eq::slopes`).
@compute @workgroup_size(256)
fn eq_prefilter_slopes(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    if k >= pu(0u) {
        return;
    }
    let mu = f1[2u * k];
    let mv = f1[2u * k + 1u];
    let c = covariance(mu, mv, f2[3u * k], f2[3u * k + 1u], f2[3u * k + 2u]);
    let s = slopes(c.x, c.y, c.z, 1e-5, vec2<f32>(c.x, c.y), vec2<f32>(c.y, c.z), pu(1u) == 1u);
    f3[4u * k] = s.x;
    f3[4u * k + 1u] = s.y;
    f3[4u * k + 2u] = s.z;
    f3[4u * k + 3u] = s.w;
    f4[2u * k] = mu - s.x * mu - s.y * mv;
    f4[2u * k + 1u] = mv - s.z * mu - s.w * mv;
}

// Prefiltered UV (f0, in place; parameter 1 = 1, else UV stays) from the blurred a (f3), b (f4), weighted by the
// blurred saturation (f5, channel 0), then HSB (f6, 4 per pixel) with L* (f2). Parameter 2: saturation shift, 3: L* of
// the white; parameter 4 = 1: the terms of the guide's mean (f1) and covariance (f7) for the guided filter.
@compute @workgroup_size(256)
fn eq_prefilter_hsb(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    if k >= pu(0u) {
        return;
    }
    var u = f0[2u * k];
    var v = f0[2u * k + 1u];
    if pu(1u) == 1u {
        let cu = f3[4u * k] * u + f3[4u * k + 1u] * v + f4[2u * k];
        let cv = f3[4u * k + 2u] * u + f3[4u * k + 3u] * v + f4[2u * k + 1u];
        let wgt = satweight(f5[2u * k] - pf(2u));
        u = u + wgt * (cu - u);
        v = v + wgt * (cv - v);
        f0[2u * k] = u;
        f0[2u * k + 1u] = v;
    }
    let h = hsb_px(f2[k], u, v, pf(3u));
    f6[4u * k] = h.x;
    f6[4u * k + 1u] = h.y;
    f6[4u * k + 2u] = h.z;
    if pu(4u) == 1u {
        f1[2u * k] = u;
        f1[2u * k + 1u] = v;
        f7[3u * k] = u * u;
        f7[3u * k + 1u] = u * v;
        f7[3u * k + 2u] = v * v;
    }
}

// Squared Scharr gradient of the blurred saturation (f0, channel 0 of 2) above a threshold → f1.
// Parameters: 0 pixels, 1 width, 2 height (both at least 3).
@compute @workgroup_size(256)
fn eq_scharr(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    if k >= pu(0u) {
        return;
    }
    let w = pu(1u);
    let h = pu(2u);
    let x = k % w;
    let y = k / w;
    let vy = clamp(y, 1u, h - 2u);
    let vx = clamp(x, 1u, w - 2u);
    let r0 = (vy - 1u) * w;
    let r1 = vy * w;
    let r2 = (vy + 1u) * w;
    let c47 = 47.0 / 255.0;
    let c162 = 162.0 / 255.0;
    let gx = c47 * (f0[2u * (r0 + vx - 1u)] - f0[2u * (r0 + vx + 1u)] + f0[2u * (r2 + vx - 1u)] - f0[2u * (r2 + vx + 1u)]) + c162 * (f0[2u * (r1 + vx - 1u)] - f0[2u * (r1 + vx + 1u)]);
    let gy = c47 * (f0[2u * (r0 + vx - 1u)] - f0[2u * (r2 + vx - 1u)] + f0[2u * (r0 + vx + 1u)] - f0[2u * (r2 + vx + 1u)]) + c162 * (f0[2u * (r0 + vx)] - f0[2u * (r2 + vx)]);
    let m = max(sqrt(gx * gx + gy * gy) - 0.02, 0.0);
    f1[k] = m * m;
}

// Corrections from the mixer tables (f6: hue, saturation, brightness, 512 each) at the hue of each pixel (HSB f3),
// scaled by the blurred legacy strength (f5, channel 1) → hue shift (f3, channel 3), saturation gain (f1),
// brightness (f2); parameter 1 = 1: the products with the guide (UV f4) for the guided filter (f7, 4 per pixel);
// parameter 2 = 1: process 3 (tables faded in on nearly neutral pixels, `color_eq::neutral_gate`).
@compute @workgroup_size(256)
fn eq_corrections(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    if k >= pu(0u) {
        return;
    }
    let hh = f3[4u * k];
    var hue = 0.0;
    var cs = 1.0;
    var bs = 0.0;
    let hs_hb = f3[4u * k + 1u] * f3[4u * k + 2u];
    let steady = pu(2u) == 1u;
    var gate = select(0.0, 1.0, hs_hb > 1e-6);
    if steady {
        gate = clamp(hs_hb * 1e6 - 1.0, 0.0, 1.0);
    }
    if gate > 0.0 {
        let x = f32(LUT_ELEM) * (hh + PI) / (2.0 * PI);
        let xp = floor(x);
        let i = wrap(i32(xp));
        let j = wrap(i32(xp) + 1);
        let f = x - xp;
        let strength = f5[2u * k + 1u];
        hue = (f6[i] + f * (f6[j] - f6[i])) * strength;
        cs = f6[LUT_ELEM + i] + f * (f6[LUT_ELEM + j] - f6[LUT_ELEM + i]);
        bs = (f6[2u * LUT_ELEM + i] + f * (f6[2u * LUT_ELEM + j] - f6[2u * LUT_ELEM + i]) - 1.0) * strength;
        if steady {
            hue = gate * hue;
            cs = 1.0 + gate * (cs - 1.0);
            bs = gate * bs;
        }
    }
    f3[4u * k + 3u] = hue;
    // process 3: the gain minus one (`color_eq::finish_band`, no cancellation in the cross covariance)
    if steady {
        cs = cs - 1.0;
    }
    f1[k] = cs;
    f2[k] = bs;
    if pu(1u) == 1u {
        let u = f4[2u * k];
        let v = f4[2u * k + 1u];
        f7[4u * k] = u * cs;
        f7[4u * k + 1u] = v * cs;
        f7[4u * k + 2u] = u * bs;
        f7[4u * k + 3u] = v * bs;
    }
}

// Guided-filter slopes of the corrections: blurred saturation (f1) and brightness (f2) corrections, blurred products
// (f3), blurred mean (f4) and products (f5) of the guide → a (f6, 4), b (f7, 2). Parameter 1 = 1: process 3.
@compute @workgroup_size(256)
fn eq_guide_slopes(@builtin(global_invocation_id) g: vec3<u32>) {
    let k = index(g);
    if k >= pu(0u) {
        return;
    }
    let mu = f4[2u * k];
    let mv = f4[2u * k + 1u];
    let cs = f1[k];
    let bs = f2[k];
    let p = vec2<f32>(f3[4u * k] - mu * cs, f3[4u * k + 1u] - mv * cs);
    let q = vec2<f32>(f3[4u * k + 2u] - mu * bs, f3[4u * k + 3u] - mv * bs);
    let c = covariance(mu, mv, f5[3u * k], f5[3u * k + 1u], f5[3u * k + 2u]);
    let s = slopes(c.x, c.y, c.z, 1e-6, p, q, pu(1u) == 1u);
    f6[4u * k] = s.x;
    f6[4u * k + 1u] = s.y;
    f6[4u * k + 2u] = s.z;
    f6[4u * k + 3u] = s.w;
    f7[2u * k] = cs - s.x * mu - s.y * mv;
    f7[2u * k + 1u] = bs - s.z * mu - s.w * mv;
}

// Output of the core rows: filtered corrections (guided filter with the blurred a f2 and b f5 and the guide UV in u0,
// or with parameter 8 = 0 the corrections f2 / f5 as they are), new HSB, gamut mapping, conversion back, encoding.
// Encoded input f0 (band), output f1 (core rows), [saturation, strength] f3 (2), gradient f4, HSB + hue shift f6 (4),
// static tables f7. Parameters: 0 pixels of the core, 1 width, 2 first core row, 3 shift, 4 brightness shift,
// 5 gradient amplitude, 6 L* of the white, 7 log2(K / white); 9 = 1: process 3, the change is added to the input
// (`color_eq::steady_row`).
@compute @workgroup_size(256)
fn eq_output(@builtin(global_invocation_id) g: vec3<u32>) {
    let o = index(g);
    if o >= pu(0u) {
        return;
    }
    let k = o + pu(2u) * pu(1u);
    var fs: f32;
    var fb: f32;
    if pu(8u) == 1u {
        let u = bitcast<f32>(u0[2u * k]);
        let v = bitcast<f32>(u0[2u * k + 1u]);
        fs = f2[4u * k] * u + f2[4u * k + 1u] * v + f5[2u * k];
        fb = f2[4u * k + 2u] * u + f2[4u * k + 3u] * v + f5[2u * k + 1u];
    } else {
        fs = f2[k];
        fb = f5[k];
    }
    let shift = pf(3u);
    let sat = f3[2u * k];
    let cs = 1.0 + (fs + select(0.0, 1.0, pu(9u) == 1u) - 1.0) * satweight(sat - shift);
    let cb = fb * (1.0 - clamp(pf(5u) * f4[k], 0.0, 1.0)) * satweight(sat - pf(4u));
    let hue = f6[4u * k + 3u];
    if abs(hue) < 1e-6 && abs(cs - 1.0) < 1e-6 && abs(cb) < 1e-7 {
        f1[3u * o] = f0[3u * k];
        f1[3u * o + 1u] = f0[3u * k + 1u];
        f1[3u * o + 2u] = f0[3u * k + 2u];
        return;
    }
    let ph = f6[4u * k] + hue;
    let ps = max(f6[4u * k + 1u] * (1.0 + SAT_EFFECT * (cs - 1.0)), 0.0);
    let pb = max(f6[4u * k + 2u] * max(1.0 + BRIGHT_EFFECT * cb, MIN_BRIGHTNESS), 0.0);
    if pu(9u) == 1u {
        let oh = f6[4u * k];
        let os = f6[4u * k + 1u];
        let ob = f6[4u * k + 2u];
        let tn = back_steady(ph, ps, pb);
        let to = back_steady(oh, os, ob);
        f1[3u * o] = max(f0[3u * k] + tn.x - to.x, min(f0[3u * k], 0.0));
        f1[3u * o + 1u] = max(f0[3u * k + 1u] + tn.y - to.y, min(f0[3u * k + 1u], 0.0));
        f1[3u * o + 2u] = max(f0[3u * k + 2u] + tn.z - to.z, min(f0[3u * k + 2u], 0.0));
        return;
    }
    if ps <= BACK_MAX && pb <= BACK_MAX {
        let v = back_lookup(ph, ps, pb);
        f1[3u * o] = v.x;
        f1[3u * o + 1u] = v.y;
        f1[3u * o + 2u] = v.z;
        return;
    }
    let rgb = back_px(ph, ps, pb, gamut(ph), pf(6u), pf(7u));
    f1[3u * o] = encode_t(max(rgb.x, 0.0));
    f1[3u * o + 1u] = encode_t(max(rgb.y, 0.0));
    f1[3u * o + 2u] = encode_t(max(rgb.z, 0.0));
}
