//! The embedded ICC profile of a finished picture, read once and applied to the samples as they are stored (8 bits,
//! 16 bits, floating point) → extended linear sRGB: what lies outside sRGB is a value below 0 or above 1. Profiles with
//! curves and a matrix are computed here, those with tables by moxcms.

use crate::{eval_curve, inv, mul, pcs, pixel, srgb_decode, LinearSpace, Matrix, Result, Space};
use moxcms::{ColorProfile, DataColorSpace, Layout, ParsingOptions, RenderingIntent, ToneReprCurve, TransformExecutor, TransformOptions};
use rayon::prelude::*;
use std::sync::Arc;

/// A sample as it is stored.
pub trait Sample: Copy + Send + Sync {
    /// Values it can have, where that is few enough for a table.
    const STEPS: Option<usize>;
    /// 0 … 1; floating point may lie outside.
    fn part(self) -> f32;
    fn step(self) -> usize;
}

impl Sample for u8 {
    const STEPS: Option<usize> = Some(1 << 8);
    fn part(self) -> f32 {
        self as f32 / 255.0
    }
    fn step(self) -> usize {
        self as usize
    }
}

impl Sample for u16 {
    const STEPS: Option<usize> = Some(1 << 16);
    fn part(self) -> f32 {
        self as f32 / 65535.0
    }
    fn step(self) -> usize {
        self as usize
    }
}

impl Sample for f32 {
    const STEPS: Option<usize> = None;
    fn part(self) -> f32 {
        self
    }
    fn step(self) -> usize {
        0
    }
}

pub enum Embedded {
    /// as good as sRGB, or none
    Srgb,
    Curves { curves: [ToneReprCurve; 3], matrix: Matrix },
    /// for pictures with one channel
    Grey(ToneReprCurve),
    /// to linear ProPhoto, which holds every colour a table can name, and from there on
    Tables { to_wide: Arc<dyn TransformExecutor<f32> + Send + Sync>, matrix: Matrix },
}

/// The curve beyond 0 … 1 (floating point): the slope of its nearest end goes on, a value the file holds is kept.
fn extended(curve: &ToneReprCurve, x: f32) -> Result<f32> {
    if (0.0..=1.0).contains(&x) {
        return eval_curve(curve, x);
    }
    if !x.is_finite() {
        return Ok(0.0);
    }
    const NEAR: f32 = 1.0 / 256.0;
    let (end, inner) = if x < 0.0 { (0.0, NEAR) } else { (1.0, 1.0 - NEAR) };
    let (a, b) = (eval_curve(curve, end)?, eval_curve(curve, inner)?);
    Ok(a + (b - a) / (inner - end) * (x - end))
}

impl Embedded {
    pub fn of(icc: &[u8]) -> Result<Embedded> {
        let options = ParsingOptions { max_profile_size: 16 << 20, max_allowed_clut_size: 16 << 20, max_allowed_trc_size: 1_000_000 };
        if icc.len() > options.max_profile_size {
            return Err("ICC profile exceeds 16 MiB".into());
        }
        let p = ColorProfile::new_from_slice_with_options(icc, options).map_err(|e| format!("ICC: {e}"))?;
        match p.color_space {
            DataColorSpace::Gray => {
                let curve = p.gray_trc.ok_or("grey profile without a curve")?;
                eval_curve(&curve, 0.5)?;
                return Ok(Embedded::Grey(curve));
            }
            DataColorSpace::Rgb => {}
            _ => return Err("neither an RGB nor a grey profile".into()),
        }
        let to_srgb = inv(pcs(&Space::Srgb.profile()))?;
        if p.lut_a_to_b_perceptual.is_some() || p.lut_a_to_b_colorimetric.is_some() {
            let wide = LinearSpace::ProPhoto.profile();
            let options = TransformOptions { rendering_intent: RenderingIntent::RelativeColorimetric, prefer_fixed_point: false, ..TransformOptions::default() };
            let to_wide = p.create_transform_f32(Layout::Rgb, &wide, Layout::Rgb, options).map_err(|e| format!("ICC: {e}"))?;
            return Ok(Embedded::Tables { to_wide, matrix: mul(to_srgb, pcs(&wide)) });
        }
        let matrix = mul(to_srgb, pcs(&p));
        let (Some(r), Some(g), Some(b)) = (p.red_trc, p.green_trc, p.blue_trc) else { return Err("RGB profile without curves".into()) };
        let curves = [r, g, b];
        // (the many profiles that say sRGB in slightly other words)
        let mut same = matrix.iter().enumerate().all(|(i, r)| r.iter().enumerate().all(|(j, v)| (v - (i == j) as u8 as f64).abs() < 2e-3));
        for c in &curves {
            for k in 0..=32 {
                let x = k as f32 / 32.0;
                same &= (eval_curve(c, x)? - srgb_decode(x)).abs() < 1e-3;
            }
        }
        Ok(if same { Embedded::Srgb } else { Embedded::Curves { curves, matrix } })
    }

    /// `rgb`: three samples a pixel (for a grey profile the same value three times).
    pub fn to_linear<T: Sample>(&self, rgb: &[T]) -> Result<Vec<[f32; 3]>> {
        if rgb.len() % 3 != 0 {
            return Err("Invalid RGB samples".into());
        }
        let srgb = |x: f32| Ok(srgb_decode(x));
        match self {
            Embedded::Srgb => through(rgb, [&srgb; 3], None),
            Embedded::Grey(c) => through(rgb, [&|x| extended(c, x); 3], None),
            Embedded::Curves { curves: [r, g, b], matrix } => through(rgb, [&|x| extended(r, x), &|x| extended(g, x), &|x| extended(b, x)], Some(matrix)),
            Embedded::Tables { to_wide, matrix } => {
                const AT_ONCE: usize = 3 << 14;
                let parts = rgb.par_chunks(AT_ONCE).map(|p| {
                    let from: Vec<f32> = p.iter().map(|v| v.part().clamp(0.0, 1.0)).collect();
                    let mut to = vec![0f32; from.len()];
                    to_wide.transform(&from, &mut to).map_err(|e| format!("ICC: {e}"))?;
                    Ok(to.chunks_exact(3).map(|p| pixel(*matrix, [p[0], p[1], p[2]])).collect::<Vec<_>>())
                });
                Ok(parts.collect::<Result<Vec<_>>>()?.concat())
            }
        }
    }
}

type Curve<'a> = &'a (dyn Fn(f32) -> Result<f32> + Sync);

/// Every channel through its curve, then the matrix.
fn through<T: Sample>(rgb: &[T], curves: [Curve; 3], matrix: Option<&Matrix>) -> Result<Vec<[f32; 3]>> {
    let turned = |p: [f32; 3]| matrix.map_or(p, |m| pixel(*m, p));
    let Some(n) = T::STEPS else {
        return rgb.par_chunks_exact(3).map(|p| Ok(turned([curves[0](p[0].part())?, curves[1](p[1].part())?, curves[2](p[2].part())?]))).collect();
    };
    let table = |c: Curve| (0..n).into_par_iter().map(|v| c(v as f32 / (n - 1) as f32)).collect::<Result<Vec<f32>>>();
    let [r, g, b] = [table(curves[0])?, table(curves[1])?, table(curves[2])?];
    Ok(rgb.par_chunks_exact(3).map(|p| turned([r[p[0].step()], g[p[1].step()], b[p[2].step()]])).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert_linear;

    const COLOURS: [f32; 15] = [0.2, 0.5, 0.8, 1.0, 0.0, 0.0, 0.5, 0.5, 0.5, 0.02, 0.9, 0.1, 1.0, 1.0, 1.0];

    #[test]
    fn every_depth_gives_the_colours_of_the_space() {
        for s in Space::ALL {
            let e = Embedded::of(&s.icc().unwrap()).unwrap();
            assert_eq!(matches!(e, Embedded::Srgb), s == Space::Srgb);
            let linear: Vec<f32> = COLOURS.iter().map(|v| s.decode(*v)).collect();
            let want = convert_linear(&linear, s, Space::Srgb).unwrap();
            let check = |got: Vec<[f32; 3]>, most: f32| got.iter().flatten().zip(&want).for_each(|(a, b)| assert!((a - b).abs() < most, "{s:?}: {a} {b}"));
            check(e.to_linear(&COLOURS).unwrap(), 2e-3);
            check(e.to_linear(&COLOURS.map(|v| (v * 65535.0).round() as u16)).unwrap(), 2e-3);
            check(e.to_linear(&COLOURS.map(|v| (v * 255.0).round() as u8)).unwrap(), 8e-3);
        }
    }

    #[test]
    fn light_above_white_stays_above_white() {
        for l in LinearSpace::ALL {
            let e = Embedded::of(&l.icc().unwrap()).unwrap();
            let got = e.to_linear(&[4.0f32, 4.0, 4.0, 0.18, 0.18, 0.18]).unwrap();
            assert!(got[0].iter().all(|v| (v - 4.0).abs() < 0.01) && got[1].iter().all(|v| (v - 0.18).abs() < 1e-3), "{l:?}: {got:?}");
        }
    }

    #[test]
    fn grey_profiles_and_damaged_ones() {
        let gamma = ColorProfile::new_gray_with_gamma(1.8).encode().unwrap();
        let got = Embedded::of(&gamma).unwrap().to_linear(&[128u8; 3]).unwrap();
        assert!((got[0][0] - (128f32 / 255.0).powf(1.8)).abs() < 1e-3 && got[0][0] == got[0][2], "{got:?}");
        assert!(Embedded::of(b"nothing").is_err());
        assert!(Embedded::of(&Space::AdobeRgb.icc().unwrap()[..200]).is_err());
    }
}
