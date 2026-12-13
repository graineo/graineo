//! Wide-gamut pixels for the photo display, computed in the core: extended sRGB-encoded RGBA f16 (alpha 1), HDR
//! previews from an 8-bit picture and a gain map, and the half-resolution level. The interface only turns them into
//! textures (`photo_display` in the app).

use half::f16;

/// Sign-preserving sRGB transfer (the encoding of extended sRGB).
pub fn encode(v: f32) -> f32 {
    let a = v.abs();
    let e = if a <= 0.0031308 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    e.copysign(v)
}

fn srgb_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The widest colours a window can show: the system converts the surface to the display and clips each channel there
/// (Display P3 on Apple displays). Colours beyond it are brought onto its edge before the upload
/// ([`graineo_color::gamut::Limit`]).
fn display_gamut() -> &'static graineo_color::gamut::Limit {
    static LIMIT: std::sync::OnceLock<graineo_color::gamut::Limit> = std::sync::OnceLock::new();
    LIMIT.get_or_init(|| graineo_color::gamut::Limit::new(graineo_color::Space::DisplayP3))
}

/// One pixel of graineo's extended sRGB encoding (negative values on the linear branch, [`graineo_color::srgb_encode`])
/// for a photo texture on the window surface: inside the display gamut, in the encoding the surface expects (extended
/// sRGB of macOS: the curve mirrored below 0, [`graineo_color::srgb_encode_mirrored`]), finite, within the range of f16.
/// Components >= 0 pass unchanged. Until 1.9.1 the values went up as they were: the surface read -7.8 (-0.6 linear red
/// of bright cyan in the Sigma wide output) as -124 linear, and clipping that in P3 took green along – dark rims and
/// posterised patches in saturated colours that the sRGB export did not have.
#[inline]
fn texel(p: &[f32], dither: f32) -> [f16; 3] {
    let p = [0, 1, 2].map(|c| if p[c].is_finite() { p[c] } else { 0.0 });
    let out = if p.iter().all(|&v| v >= 0.0) {
        p
    } else {
        let lin = display_gamut().linear(p.map(graineo_color::srgb_decode));
        std::array::from_fn(|c| if p[c] >= 0.0 { p[c] } else { graineo_color::srgb_encode_mirrored(lin[c]) })
    };
    out.map(|v| f16::from_f32((v + dither).clamp(-60000.0, 60000.0)))
}

/// Extended sRGB-encoded RGB values (f32, as the wide output stages deliver them) → RGBA f16 (alpha 1).
pub fn rgba_from_encoded(rgb: &[f32]) -> Vec<f16> {
    use rayon::prelude::*;
    let mut rgba = vec![f16::ONE; rgb.len() / 3 * 4];
    rgba.par_chunks_mut(4).zip(rgb.par_chunks(3)).for_each(|(o, p)| o[..3].copy_from_slice(&texel(p, 0.0)));
    rgba
}

/// [`rgba_from_encoded`] with triangular dither of ±1 step of an 8-bit display (fixed pattern from the pixel
/// position): a merged photo (HDR) has smooth, almost noise-free gradients that would otherwise show contour steps
/// where the display quantises to 8 bits. The mean stays the same.
pub fn rgba_from_encoded_dithered(rgb: &[f32]) -> Vec<f16> {
    use rayon::prelude::*;
    let hash = |mut x: u32| {
        x ^= x >> 16;
        x = x.wrapping_mul(0x7feb_352d);
        x ^= x >> 15;
        x = x.wrapping_mul(0x846c_a68b);
        x ^ (x >> 16)
    };
    let mut rgba = vec![f16::ONE; rgb.len() / 3 * 4];
    rgba.par_chunks_mut(4).zip(rgb.par_chunks(3)).enumerate().for_each(|(i, (o, p))| {
        let a = hash(i as u32 * 2 + 1) as f32 / u32::MAX as f32;
        let b = hash(i as u32 * 2 + 2) as f32 / u32::MAX as f32;
        let d = (a - b) / 255.0;
        o[..3].copy_from_slice(&texel(p, d));
    });
    rgba
}

/// Encoded pixels for a photo texture: dithered for a merged photo, as they are for every other photo.
pub fn rgba_for(doc: Option<&rawdev::RawDoc>, rgb: &[f32]) -> Vec<f16> {
    if doc.is_some_and(|d| d.merged.is_some()) && crate::env::var_os("GRAINEO_HDR_NO_DITHER").is_none() {
        rgba_from_encoded_dithered(rgb)
    } else {
        rgba_from_encoded(rgb)
    }
}

/// Half resolution (2×2 mean) of an RGBA f16 image: the level for strongly reduced views.
pub fn half_rgba(w: usize, h: usize, rgba: &[f16]) -> (usize, usize, Vec<f16>) {
    use rayon::prelude::*;
    let (hw, hh) = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
    let mut out = vec![f16::ONE; hw * hh * 4];
    out.par_chunks_mut(hw * 4).enumerate().for_each(|(y, row)| {
        let (y0, y1) = ((y * 2).min(h - 1), (y * 2 + 1).min(h - 1));
        for x in 0..hw {
            let (x0, x1) = ((x * 2).min(w - 1), (x * 2 + 1).min(w - 1));
            for c in 0..3 {
                let v = |xx: usize, yy: usize| rgba[(yy * w + xx) * 4 + c].to_f32();
                row[x * 4 + c] = f16::from_f32((v(x0, y0) + v(x1, y0) + v(x0, y1) + v(x1, y1)) * 0.25);
            }
        }
    });
    (hw, hh, out)
}

/// HDR preview: developed image (8 bit sRGB, `w`×`h`) × gain map with weight `k` → RGBA f16, extended
/// sRGB-encoded (values above 1 = brighter than SDR white).
pub fn hdr_rgba(rgb: &[u8], w: usize, h: usize, map: &rawdev::doc::HdrMap, k: f32) -> Vec<f16> {
    use rayon::prelude::*;
    let lin: Vec<f32> = (0..256).map(|i| srgb_linear(i as f32 / 255.0)).collect();
    let mut rgba = vec![f16::ONE; w * h * 4];
    rgba.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let ky = (y * map.h / h.max(1)).min(map.h - 1);
        for x in 0..w {
            let kx = (x * map.w / w.max(1)).min(map.w - 1);
            let g = (map.log2[ky * map.w + kx] * k).exp2();
            let i = (y * w + x) * 3;
            for c in 0..3 {
                row[x * 4 + c] = f16::from_f32(encode(lin[rgb[i + c] as usize] * g));
            }
        }
    });
    rgba
}

/// HDR crop: `region` of the sensor image at full resolution (8 bit sRGB) × gain map → RGBA f16, extended
/// sRGB-encoded. The map (at preview size) is laid bilinearly over the pixels of the crop; `full` = size of the
/// whole sensor image.
/// Returns the pixels and the largest gain (linear factor over SDR white) laid over the crop.
pub fn hdr_detail_rgba(rgb: &[u8], w: usize, h: usize, region: [usize; 4], map: &rawdev::doc::HdrMap, k: f32, full: [usize; 2]) -> (Vec<f16>, f32) {
    use rayon::prelude::*;
    let lin: Vec<f32> = (0..256).map(|i| srgb_linear(i as f32 / 255.0)).collect();
    let mut rgba = vec![f16::ONE; w * h * 4];
    let (sx, sy) = (region[2] as f32 / w.max(1) as f32, region[3] as f32 / h.max(1) as f32);
    let (kw, kh) = (map.w as f32 / full[0].max(1) as f32, map.h as f32 / full[1].max(1) as f32);
    let peak = rgba.par_chunks_mut(w * 4).enumerate().map(|(y, row)| {
        let mut peak = 1.0f32;
        let py = ((region[1] as f32 + (y as f32 + 0.5) * sy) * kh - 0.5).clamp(0.0, (map.h - 1) as f32);
        let (y0, ty) = (py.floor() as usize, py.fract());
        let y1 = (y0 + 1).min(map.h - 1);
        for x in 0..w {
            let px = ((region[0] as f32 + (x as f32 + 0.5) * sx) * kw - 0.5).clamp(0.0, (map.w - 1) as f32);
            let (x0, tx) = (px.floor() as usize, px.fract());
            let x1 = (x0 + 1).min(map.w - 1);
            let v = |xx: usize, yy: usize| map.log2[yy * map.w + xx];
            let a = v(x0, y0) + tx * (v(x1, y0) - v(x0, y0));
            let b = v(x0, y1) + tx * (v(x1, y1) - v(x0, y1));
            let g = ((a + ty * (b - a)) * k).exp2();
            peak = peak.max(g);
            let i = (y * w + x) * 3;
            for c in 0..3 {
                row[x * 4 + c] = f16::from_f32(encode(lin[rgb[i + c] as usize] * g));
            }
        }
        peak
    }).reduce(|| 1.0, f32::max);
    (rgba, peak)
}

/// A wide-gamut picture as the computing core returns it (extended sRGB-encoded RGBA f16). The core never touches the
/// GPU of the display: the interface turns these pixels into photo textures (`upload` in the app) when the result
/// reaches it – natively still on the worker thread that computed it (the job worker), in the browser in
/// the interface worker.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct WidePixels {
    pub width: usize,
    pub height: usize,
    #[serde(with = "crate::frame::bulk")]
    pub rgba: Vec<f16>,
    /// magnified pixels stay sharp (crops at full resolution)
    pub nearest: bool,
    /// one texture for the whole picture (previews) instead of tiles of at most the display's largest texture side
    pub whole: bool,
}

#[cfg(test)]
mod gamut_tests {
    use super::*;

    /// Bright cyan far beyond Display P3 (a Sigma label in the wide output: −7.8 encoded red, −0.6 linear) reaches the
    /// texture on the edge of P3 in the surface's mirrored encoding, not as −124 linear that the system clips channel by
    /// channel (dark rims, posterised patches); colours inside sRGB, HDR values and the dithered upload of merged photos
    /// keep their values; a colour beyond sRGB inside P3 keeps its colour.
    #[test]
    fn texture_stays_inside_the_display_gamut() {
        use graineo_color::{matrix, pixel, srgb_decode, srgb_decode_mirrored, srgb_encode, Space};
        let to_p3 = matrix(Space::Srgb, Space::DisplayP3).unwrap();
        let p3_green = pixel(matrix(Space::DisplayP3, Space::Srgb).unwrap(), [0.05, 0.7, 0.05]).map(srgb_encode);
        let mut rgb = vec![-7.8f32, 0.96, 0.96, 0.4, 0.7, 0.2, 1.8, 1.2, 0.9];
        rgb.extend_from_slice(&p3_green);
        for rgba in [rgba_from_encoded(&rgb), rgba_from_encoded_dithered(&rgb)] {
            let px: Vec<[f32; 3]> = rgba.chunks(4).map(|p| [0, 1, 2].map(|c| p[c].to_f32())).collect();
            let surface = |p: [f32; 3]| pixel(to_p3, p.map(srgb_decode_mirrored));
            let p3 = surface(px[0]);
            assert!(p3.iter().all(|&v| v > -2e-3), "{p3:?}");
            assert!(p3.iter().cloned().fold(f32::MAX, f32::min) < 0.01, "on the edge: {p3:?}");
            assert!((px[0][1] - 0.96).abs() < 0.01);
            for (i, p) in px.iter().enumerate().take(3).skip(1) {
                for c in 0..3 {
                    assert!((p[c] - rgb[i * 3 + c]).abs() < 0.006, "{p:?}");
                }
            }
            // P3 green: the surface shows the same colour graineo computed
            let want = pixel(to_p3, p3_green.map(srgb_decode));
            let got = surface(px[3]);
            assert!(want.iter().zip(got).all(|(a, b)| (a - b).abs() < 0.01), "{want:?} {got:?}");
        }
    }
}
