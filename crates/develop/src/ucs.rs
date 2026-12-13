//! darktable UCS 22 (perceptual colour space by A. Pierre, 2022) and helpers shared by the colour kernels of process 2
//! ([`crate::color_eq`], [`crate::color_balance`]).
//!
//! Origin: conversions `xyY_to_dt_UCS_UV`, `dt_UCS_LUV_to_JCH`, `dt_UCS_JCH_to_xyY`, `dt_UCS_JCH_to_HSB`/`HCB` and back
//! (`src/common/colorspaces_inline_conversions.h`), gamut boundary `dt_UCS_22_build_gamut_LUT`, `lookup_gamut`,
//! `soft_clip`, `gamut_map_HSB` (`src/common/darktable_ucs_22_helpers.h`) ported from **darktable** master, commit
//! 974510a7 (2026-11-29), license **GPL-3.0-or-later**, Copyright (C) darktable developers (UCS by Aurélien Pierre).
//! Changes: Rust, the working space is fixed to linear sRGB / XYZ D65 (no ICC profile), `f32` throughout.

use std::f32::consts::PI;

/// Linear sRGB (D65) → XYZ D65.
pub const SRGB_TO_XYZ: [[f32; 3]; 3] = [[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750], [0.0193339, 0.1191920, 0.9503041]];
/// XYZ D65 → linear sRGB.
pub const XYZ_TO_SRGB: [[f32; 3]; 3] = [[3.2404542, -1.5371385, -0.4985314], [-0.9692660, 1.8760108, 0.0415560], [0.0556434, -0.2040259, 1.0572252]];

const D65_XY: [f32; 2] = [0.31271, 0.32902];
pub(crate) const L_STAR_RANGE: f32 = 2.098883786377;
pub(crate) const L_STAR_UPPER_LIMIT: f32 = 2.09885;
/// Number of hue steps of a gamut table (as darktable `LUT_ELEM`).
pub const LUT_ELEM: usize = 512;

#[inline]
pub fn mulv(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

#[inline]
pub fn xyz_to_xyy(xyz: [f32; 3]) -> [f32; 3] {
    let sum = xyz[0] + xyz[1] + xyz[2];
    if sum > 0.0 {
        [xyz[0] / sum, xyz[1] / sum, xyz[1]]
    } else {
        [D65_XY[0], D65_XY[1], xyz[1]]
    }
}

#[inline]
pub fn xyy_to_xyz(xyy: [f32; 3]) -> [f32; 3] {
    let y = xyy[1].max(1e-12);
    [xyy[0] * xyy[2] / y, xyy[2], (1.0 - xyy[0] - xyy[1]) * xyy[2] / y]
}

#[inline]
pub fn y_to_l_star(y: f32) -> f32 {
    let yh = fpow(y.max(0.0), 0.631651345306265);
    L_STAR_RANGE * yh / (yh + 1.12426773749357)
}

#[inline]
pub fn l_star_to_y(l: f32) -> f32 {
    fpow(1.12426773749357 * l / (L_STAR_RANGE - l), 1.5831518565279648)
}

#[inline]
pub fn xyy_to_uv(xyy: [f32; 3]) -> [f32; 2] {
    let xf = [-0.783941002840055f32, 0.745273540913283, 0.318707282433486];
    let yf = [0.277512987809202f32, -0.205375866083878, 2.16743692732158];
    let of = [0.153836578598858f32, -0.165478376301988, 0.291320554395942];
    let mut uvd = [0f32; 3];
    for c in 0..3 {
        uvd[c] = xf[c] * xyy[0] + yf[c] * xyy[1] + of[c];
    }
    let div = if uvd[2] >= 0.0 { uvd[2].max(f32::MIN_POSITIVE) } else { uvd[2].min(-f32::MIN_POSITIVE) };
    let (u, v) = (uvd[0] / div, uvd[1] / div);
    let us = 1.39656225667 * u / (u.abs() + 1.49217352929);
    let vs = 1.4513954287 * v / (v.abs() + 1.52488637914);
    [-1.124983854323892 * us - 0.980483721769325 * vs, 1.86323315098672 * us + 1.971853092390862 * vs]
}

/// L* and UV → JCH (lightness relative to `l_white`, chroma, hue in radians).
#[inline]
pub fn luv_to_jch(l_star: f32, l_white: f32, uv: [f32; 2]) -> [f32; 3] {
    let m2 = uv[0] * uv[0] + uv[1] * uv[1];
    [l_star / l_white, 15.932993652962535 * fpow(l_star.max(0.0), 0.6523997524738018) * fpow(m2, 0.6007557017508491) / l_white, uv[1].atan2(uv[0])]
}

#[inline]
pub fn jch_to_xyy(jch: [f32; 3], l_white: f32) -> [f32; 3] {
    let l_star = (jch[0] * l_white).clamp(0.0, L_STAR_UPPER_LIMIT);
    let m = if l_star != 0.0 { fpow((jch[1] * l_white / (15.932993652962535 * fpow(l_star, 0.6523997524738018))).max(0.0), 0.8322850678616855) } else { 0.0 };
    let (up, vp) = (m * jch[2].cos(), m * jch[2].sin());
    let us = -5.037522385190711 * up - 2.504856328185843 * vp;
    let vs = 4.760029407436461 * up + 2.874012963239247 * vp;
    let u = -1.49217352929 * us / (us.abs() - 1.39656225667);
    let v = -1.52488637914 * vs / (vs.abs() - 1.4513954287);
    let uf = [0.167171472114775f32, -0.150959086409163, 0.940254742367256];
    let vf = [0.141299802443708f32, -0.155185060382272, 1.0];
    let of = [-0.00801531300850582f32, -0.00843312433578007, -0.0256325967652889];
    let mut xyd = [0f32; 3];
    for c in 0..3 {
        xyd[c] = uf[c] * u + vf[c] * v + of[c];
    }
    let div = if xyd[2] >= 0.0 { xyd[2].max(f32::MIN_POSITIVE) } else { xyd[2].min(-f32::MIN_POSITIVE) };
    [xyd[0] / div, xyd[1] / div, l_star_to_y(l_star)]
}

#[inline]
pub fn jch_to_hsb(jch: [f32; 3]) -> [f32; 3] {
    let b = jch[0] * (fpow(jch[1].max(0.0), 1.33654221029386) + 1.0);
    [jch[2], if b > 0.0 { jch[1] / b } else { 0.0 }, b]
}

#[inline]
pub fn hsb_to_jch(hsb: [f32; 3]) -> [f32; 3] {
    let c = hsb[1] * hsb[2];
    [hsb[2] / (fpow(c.max(0.0), 1.33654221029386) + 1.0), c, hsb[0]]
}

#[inline]
pub fn jch_to_hcb(jch: [f32; 3]) -> [f32; 3] {
    [jch[2], jch[1], jch[0] * (fpow(jch[1].max(0.0), 1.33654221029386) + 1.0)]
}

#[inline]
pub fn hcb_to_jch(hcb: [f32; 3]) -> [f32; 3] {
    [hcb[2] / (fpow(hcb[1].max(0.0), 1.33654221029386) + 1.0), hcb[1], hcb[0]]
}

/// Linear sRGB → JCH (`l_white` = L* of the white).
#[inline]
pub fn srgb_to_jch(rgb: [f32; 3], l_white: f32) -> [f32; 3] {
    let xyy = xyz_to_xyy(mulv(&SRGB_TO_XYZ, rgb));
    luv_to_jch(y_to_l_star(xyy[2]), l_white, xyy_to_uv(xyy))
}

/// JCH → linear sRGB.
#[inline]
pub fn jch_to_srgb(jch: [f32; 3], l_white: f32) -> [f32; 3] {
    mulv(&XYZ_TO_SRGB, xyy_to_xyz(jch_to_xyy(jch, l_white)))
}

/// Smallest signed difference of two angles (radians), in [−π, π].
#[inline]
pub fn delta_h(a: f32, b: f32) -> f32 {
    let mut d = a - b;
    if d < -PI {
        d += 2.0 * PI;
    }
    if d > PI {
        d -= 2.0 * PI;
    }
    d
}

/// Gamut boundary of linear sRGB in darktable UCS: squared colourfulness M² of the boundary per hue (LUT_ELEM steps over
/// [−π, π)). Computed once per process.
pub fn srgb_gamut_lut() -> &'static [f32; LUT_ELEM] {
    static LUT: std::sync::OnceLock<[f32; LUT_ELEM]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let prim = |rgb: [f32; 3]| xyz_to_xyy(mulv(&SRGB_TO_XYZ, rgb));
        let (r, g, b) = (prim([1.0, 0.0, 0.0]), prim([0.0, 1.0, 0.0]), prim([0.0, 0.0, 1.0]));
        let ang = |p: [f32; 3]| (p[1] - D65_XY[1]).atan2(p[0] - D65_XY[0]);
        let (h_r, h_g, h_b) = (ang(r), ang(g), ang(b));
        let mut lut = [0f64; LUT_ELEM];
        let mut n = [0f64; LUT_ELEM];
        for i in 0..50 * LUT_ELEM {
            let angle = -PI + i as f32 / (50 * LUT_ELEM) as f32 * 2.0 * PI;
            let ta = angle.tan();
            let t1 = delta_h(angle, h_b) / delta_h(h_r, h_b);
            let t2 = delta_h(angle, h_r) / delta_h(h_g, h_r);
            let t3 = delta_h(angle, h_g) / delta_h(h_b, h_g);
            let seg = |p: [f32; 3], q: [f32; 3]| {
                let t = (D65_XY[1] - p[1] + ta * (p[0] - D65_XY[0])) / (q[1] - p[1] + ta * (p[0] - q[0]));
                (p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1]))
            };
            let (x, y) = if (0.0..=1.0).contains(&t1) {
                seg(b, r)
            } else if (0.0..=1.0).contains(&t2) {
                seg(r, g)
            } else if (0.0..=1.0).contains(&t3) {
                seg(g, b)
            } else {
                (0.0, 0.0)
            };
            let uv = xyy_to_uv([x, y, 1.0]);
            let hue = uv[1].atan2(uv[0]);
            let mut idx = ((LUT_ELEM - 1) as f32 * (hue + PI) / (2.0 * PI)).round() as i64;
            if idx < 0 {
                idx += LUT_ELEM as i64;
            }
            if idx >= LUT_ELEM as i64 {
                idx -= LUT_ELEM as i64;
            }
            lut[idx as usize] += (uv[0] * uv[0] + uv[1] * uv[1]) as f64;
            n[idx as usize] += 1.0;
        }
        std::array::from_fn(|k| (lut[k] / n[k].max(1.0)) as f32)
    })
}

/// Linear interpolation of a hue table (LUT_ELEM steps over [−π, π)) at `hue` (radians).
#[inline]
pub fn lookup(lut: &[f32; LUT_ELEM], hue: f32) -> f32 {
    let x = LUT_ELEM as f32 * (hue + PI) / (2.0 * PI);
    let xp = x.floor();
    let i = (xp as i64).rem_euclid(LUT_ELEM as i64) as usize;
    let j = (xp as i64 + 1).rem_euclid(LUT_ELEM as i64) as usize;
    let f = x - xp;
    if f == 0.0 {
        lut[i]
    } else {
        lut[i] + f * (lut[j] - lut[i])
    }
}

/// Exponential soft clipping above `soft` towards `hard`.
#[inline]
pub fn soft_clip(x: f32, soft: f32, hard: f32) -> f32 {
    let norm = hard - soft;
    if x > soft && norm > 0.0 {
        soft + (1.0 - (-(x - soft) / norm).exp()) * norm
    } else {
        x
    }
}

/// Saturation of the gamut boundary at the lightness and hue of `jch`.
#[inline]
pub fn boundary_saturation(jch: [f32; 3], lut: &[f32; LUT_ELEM], l_white: f32) -> f32 {
    let max_m2 = lookup(lut, jch[2]);
    let max_c = 15.932993652962535 * fpow((jch[0] * l_white).max(0.0), 0.6523997524738018) * fpow(max_m2.max(0.0), 0.6007557017508491) / l_white;
    jch_to_hsb([jch[0], max_c, jch[2]])[1]
}

/// Soft-clips the saturation of `hsb` at constant brightness into the sRGB gamut.
#[inline]
pub fn gamut_map_hsb(hsb: &mut [f32; 3], lut: &[f32; LUT_ELEM], l_white: f32) {
    let jch = hsb_to_jch(*hsb);
    let bs = boundary_saturation(jch, lut, l_white);
    hsb[1] = soft_clip(hsb[1], 0.8 * bs, bs);
}

/// Fast `x^y` for `x > 0` (relative error below 2e-6): log2 by an odd series around 1, exp2 by a degree-7 series.
#[inline]
pub fn fpow(x: f32, y: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    fexp2(flog2(x) * y)
}

#[inline]
pub fn flog2(x: f32) -> f32 {
    let bits = x.to_bits();
    let mut e = ((bits >> 23) & 0xff) as i32 - 127;
    let mut m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000);
    if m > std::f32::consts::SQRT_2 {
        m *= 0.5;
        e += 1;
    }
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    let s = t * (2.0 + t2 * (2.0 / 3.0 + t2 * (0.4 + t2 * (2.0 / 7.0 + t2 * (2.0 / 9.0)))));
    e as f32 + s * std::f32::consts::LOG2_E
}

#[inline]
pub fn fexp2(v: f32) -> f32 {
    let v = v.clamp(-126.0, 127.0);
    let n = v.round();
    let f = (v - n) * std::f32::consts::LN_2;
    let p = 1.0 + f * (1.0 + f * (0.5 + f * (1.0 / 6.0 + f * (1.0 / 24.0 + f * (1.0 / 120.0 + f * (1.0 / 720.0 + f * (1.0 / 5040.0)))))));
    p * f32::from_bits(((n as i32 + 127) as u32) << 23)
}

/// `e^x` through [`fexp2`] (relative error below 2e-6); branch-free, so loops over it vectorise.
#[inline(always)]
pub fn fexp(x: f32) -> f32 {
    fexp2(x * std::f32::consts::LOG2_E)
}

/// Sine and cosine (absolute error below 1e-6 for |x| < 100), branch-free: quadrant reduction and Taylor series to
/// the 9th/8th power on [−π/4, π/4].
#[inline(always)]
pub fn fsincos(x: f32) -> (f32, f32) {
    let q = (x * std::f32::consts::FRAC_2_PI).round();
    // π/2 in two parts, so the reduction stays exact for the hue range
    let r = (x - q * 1.570_796_4) + q * 4.371_139e-8;
    let r2 = r * r;
    let s = r + r * r2 * (-1.0 / 6.0 + r2 * (1.0 / 120.0 + r2 * (-1.0 / 5040.0 + r2 * (1.0 / 362_880.0))));
    let c = 1.0 + r2 * (-0.5 + r2 * (1.0 / 24.0 + r2 * (-1.0 / 720.0 + r2 * (1.0 / 40320.0))));
    let k = (q as i32) & 3;
    let (sv, cv) = if k & 1 == 1 { (c, s) } else { (s, c) };
    let sv = if k & 2 == 2 { -sv } else { sv };
    let cv = if (k + 1) & 2 == 2 { -cv } else { cv };
    (sv, cv)
}

/// `atan2(y, x)` (absolute error below 1e-6), branch-free: reduction to |t| ≤ tan(π/8) and an odd Taylor series.
#[inline(always)]
pub fn fatan2(y: f32, x: f32) -> f32 {
    let (ax, ay) = (x.abs(), y.abs());
    let (mn, mx) = (ax.min(ay), ax.max(ay));
    let a = if mx > 0.0 { mn / mx } else { 0.0 };
    let big = a > std::f32::consts::SQRT_2 - 1.0;
    let t = if big { (a - 1.0) / (a + 1.0) } else { a };
    let t2 = t * t;
    let p = t + t * t2 * (-1.0 / 3.0 + t2 * (1.0 / 5.0 + t2 * (-1.0 / 7.0 + t2 * (1.0 / 9.0 + t2 * (-1.0 / 11.0 + t2 * (1.0 / 13.0))))));
    let r = if big { std::f32::consts::FRAC_PI_4 + p } else { p };
    let r = if ay > ax { std::f32::consts::FRAC_PI_2 - r } else { r };
    let r = if x < 0.0 { PI - r } else { r };
    if y < 0.0 {
        -r
    } else {
        r
    }
}

/// sRGB encoding of a linear value through a table (65 536 steps over 0 … 1, linear interpolation; above 1 exact).
#[inline]
pub fn encode(v: f32) -> f32 {
    if v >= 1.0 {
        return graineo_color::srgb_encode(v);
    }
    let l = encode_table();
    let t = v.max(0.0) * 65536.0;
    let i = (t as usize).min(65535);
    let f = t - i as f32;
    l[i] + f * (l[i + 1] - l[i])
}

/// The table of [`encode`]: 65 537 values over 0 … 1.
pub(crate) fn encode_table() -> &'static [f32] {
    static LUT: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| (0..=65536).map(|i| graineo_color::srgb_encode(i as f32 / 65536.0)).collect())
}

/// sRGB decoding through a table (as [`encode`]; outside 0 … 1 exact).
#[inline]
pub fn decode(v: f32) -> f32 {
    if !(0.0..1.0).contains(&v) {
        return graineo_color::srgb_decode(v);
    }
    let l = decode_table();
    let t = v * 65536.0;
    let i = (t as usize).min(65535);
    let f = t - i as f32;
    l[i] + f * (l[i + 1] - l[i])
}

/// The table of [`decode`]: 65 537 values over 0 … 1.
pub(crate) fn decode_table() -> &'static [f32] {
    static LUT: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| (0..=65536).map(|i| graineo_color::srgb_decode(i as f32 / 65536.0)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_srgb_jch() {
        let lw = y_to_l_star(1.0);
        for rgb in [[0.18f32, 0.18, 0.18], [0.7, 0.2, 0.1], [0.05, 0.4, 0.9], [0.9, 0.9, 0.2]] {
            let back = jch_to_srgb(srgb_to_jch(rgb, lw), lw);
            for c in 0..3 {
                assert!((back[c] - rgb[c]).abs() < 2e-4, "{rgb:?} → {back:?}");
            }
            let jch = srgb_to_jch(rgb, lw);
            let back = jch_to_srgb(hsb_to_jch(jch_to_hsb(jch)), lw);
            for c in 0..3 {
                assert!((back[c] - rgb[c]).abs() < 2e-4, "hsb {rgb:?} → {back:?}");
            }
        }
    }

    #[test]
    fn fast_pow_is_accurate() {
        let mut worst = 0f32;
        for i in 1..20000 {
            let x = i as f32 * 0.0007;
            for y in [0.4101205819200422f32, 0.631651345306265, 0.6523997524738018, 1.33654221029386, 1.5831518565279648, 2.4] {
                let (a, b) = (fpow(x, y), x.powf(y));
                worst = worst.max(((a - b) / b).abs());
            }
        }
        assert!(worst < 2e-6, "{worst}");
        for i in 0..1000 {
            let v = i as f32 / 999.0;
            assert!((encode(v) - graineo_color::srgb_encode(v)).abs() < 2e-6);
            assert!((decode(v) - graineo_color::srgb_decode(v)).abs() < 2e-6);
        }
    }

    #[test]
    fn fast_trig_is_accurate() {
        let (mut e1, mut e2, mut e3) = (0f32, 0f32, 0f32);
        for i in -200_000..200_000 {
            let x = i as f32 * 2e-5 * 4.0;
            let (s, c) = fsincos(x);
            e1 = e1.max((s - x.sin()).abs()).max((c - x.cos()).abs());
            let (y, z) = ((i % 977) as f32 / 300.0 - 1.6, (i % 1013) as f32 / 330.0 - 1.5);
            let d = (fatan2(y, z) - y.atan2(z)).abs();
            e2 = e2.max(d.min((d - 2.0 * PI).abs()));
            e3 = e3.max(((fexp(x / 4.0) - (x / 4.0).exp()) / (x / 4.0).exp()).abs());
        }
        assert!(e1 < 1e-6 && e2 < 1e-6 && e3 < 3e-6, "{e1} {e2} {e3}");
        assert_eq!(fatan2(0.0, 0.0), 0.0);
    }

    #[test]
    fn gamut_lut_is_filled() {
        let lut = srgb_gamut_lut();
        assert!(lut.iter().all(|v| *v > 0.0 && v.is_finite()));
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    #[test]
    #[ignore]
    fn bench_conversions() {
        let lw = y_to_l_star(1.0);
        let lut = srgb_gamut_lut();
        let n = 1_000_000;
        let px: Vec<[f32; 3]> = (0..n).map(|i| { let v = (i % 997) as f32 / 997.0; [v, 0.8 * v, 1.0 - v] }).collect();
        let t = sysdirs::clock::Instant::now();
        let hsb: Vec<[f32; 3]> = px.iter().map(|c| jch_to_hsb(srgb_to_jch(c.map(decode), lw))).collect();
        eprintln!("forward {:.0} ns", t.elapsed().as_nanos() as f64 / n as f64);
        let t = sysdirs::clock::Instant::now();
        let mut acc = 0.0;
        for p in &hsb { let mut q = *p; gamut_map_hsb(&mut q, lut, lw); acc += q[1]; }
        eprintln!("gamut {:.0} ns {acc}", t.elapsed().as_nanos() as f64 / n as f64);
        let t = sysdirs::clock::Instant::now();
        for p in &hsb { let r = jch_to_srgb(hsb_to_jch(*p), lw); acc += encode(r[0].max(0.0)) + encode(r[1].max(0.0)) + encode(r[2].max(0.0)); }
        eprintln!("back {:.0} ns {acc}", t.elapsed().as_nanos() as f64 / n as f64);
    }
}
