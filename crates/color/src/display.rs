//! Display profile → transform for the last drawing step (Windows, Linux).
//!
//! macOS converts the window's sRGB content to the monitor profile itself (the layer is tagged sRGB). Elsewhere the
//! application has to do it: the framebuffer values go unchanged to the monitor, so on a wide-gamut monitor sRGB
//! colours appear oversaturated. [`DisplayTransform::from_icc`] turns a matrix/TRC monitor profile into a 3×3 matrix
//! (linear sRGB → linear display RGB) and an inverse transfer curve per channel, tabulated over sRGB-encoded linear
//! values ([`TABLE`] nodes, linear interpolation). The table is indexed by the sRGB encoding of the linear display
//! value, so a monitor that is sRGB gives the identity table and the transform switches itself off
//! ([`DisplayTransform::is_identity`]). Profiles that only carry LUTs (A2B/B2A) are not supported here (error; the
//! caller falls back to sRGB).
use crate::{eval_curve, inv, mul, pcs, srgb_decode, srgb_encode, Result, Space};
use moxcms::{ColorProfile, DataColorSpace, ParsingOptions};

/// Nodes of the inverse transfer table per channel.
pub const TABLE: usize = 64;
/// Floats of [`DisplayTransform::uniform`]: matrix rows (3 × vec4), flags (vec4), tables (3 × [`TABLE`]).
pub const UNIFORM_LEN: usize = 16 + 3 * TABLE;

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayTransform {
    /// linear sRGB → linear display RGB
    pub matrix: [[f32; 3]; 3],
    /// per channel: display encoding of the linear value `srgb_decode(i / (TABLE - 1))`
    pub table: [[f32; TABLE]; 3],
}

impl DisplayTransform {
    pub fn identity() -> Self {
        let mut table = [[0.0; TABLE]; 3];
        for t in &mut table {
            for (i, v) in t.iter_mut().enumerate() {
                *v = i as f32 / (TABLE - 1) as f32;
            }
        }
        Self { matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], table }
    }

    /// Reads a monitor profile (RGB, matrix/TRC).
    pub fn from_icc(icc: &[u8]) -> Result<Self> {
        let options = ParsingOptions { max_profile_size: 16 * 1024 * 1024, max_allowed_clut_size: 16 * 1024 * 1024, max_allowed_trc_size: 1_000_000 };
        let p = ColorProfile::new_from_slice_with_options(icc, options).map_err(|e| format!("ICC: {e}"))?;
        Self::from_profile(&p)
    }

    pub fn from_profile(p: &ColorProfile) -> Result<Self> {
        if p.color_space != DataColorSpace::Rgb {
            return Err("display profile is not RGB".into());
        }
        let curves = [p.red_trc.as_ref(), p.green_trc.as_ref(), p.blue_trc.as_ref()];
        let [Some(r), Some(g), Some(b)] = curves else { return Err("display profile has no matrix/TRC (LUT-only profiles are not supported)".into()) };
        let m = mul(inv(pcs(p))?, pcs(&Space::Srgb.profile()));
        let matrix = m.map(|row| row.map(|x| x as f32));
        let mut table = [[0.0; TABLE]; 3];
        for (c, curve) in [r, g, b].into_iter().enumerate() {
            // forward curve (encoded → linear) sampled densely, inverted by search (curves are monotone)
            const N: usize = 4096;
            let fwd: Vec<f32> = (0..N).map(|i| eval_curve(curve, i as f32 / (N - 1) as f32)).collect::<Result<_>>()?;
            for (i, v) in table[c].iter_mut().enumerate() {
                let lin = srgb_decode(i as f32 / (TABLE - 1) as f32);
                *v = invert(&fwd, lin);
            }
        }
        Ok(Self { matrix, table })
    }

    /// No visible change (sRGB monitor): within 1/1000 everywhere.
    pub fn is_identity(&self) -> bool {
        *self == Self::identity() || {
            let id = Self::identity();
            let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
            self.matrix.iter().flatten().zip(id.matrix.iter().flatten()).all(|(a, b)| close(*a, *b))
                && self.table.iter().flatten().zip(id.table.iter().flatten()).all(|(a, b)| close(*a, *b))
        }
    }

    /// Applies the transform to an sRGB-encoded colour (0..1); result display-encoded, clamped to 0..1.
    pub fn apply(&self, srgb: [f32; 3]) -> [f32; 3] {
        let l = srgb.map(srgb_decode);
        std::array::from_fn(|c| {
            let d = (self.matrix[c][0] * l[0] + self.matrix[c][1] * l[1] + self.matrix[c][2] * l[2]).clamp(0.0, 1.0);
            let t = srgb_encode(d) * (TABLE - 1) as f32;
            let i = (t as usize).min(TABLE - 2);
            let f = t - i as f32;
            self.table[c][i] * (1.0 - f) + self.table[c][i + 1] * f
        })
    }

    /// Layout for the shader uniform: rows of the matrix as vec4 (w unused), flags (x = on), then the three tables.
    pub fn uniform(&self) -> [f32; UNIFORM_LEN] {
        let mut u = [0.0; UNIFORM_LEN];
        for r in 0..3 {
            u[4 * r..4 * r + 3].copy_from_slice(&self.matrix[r]);
        }
        u[12] = if self.is_identity() { 0.0 } else { 1.0 };
        for c in 0..3 {
            u[16 + c * TABLE..16 + (c + 1) * TABLE].copy_from_slice(&self.table[c]);
        }
        u
    }
}

/// Encoded value whose forward curve gives `lin` (linear interpolation between the samples).
fn invert(fwd: &[f32], lin: f32) -> f32 {
    let n = fwd.len();
    if lin <= fwd[0] {
        return 0.0;
    }
    if lin >= fwd[n - 1] {
        return 1.0;
    }
    let k = fwd.partition_point(|&v| v < lin).clamp(1, n - 1);
    let (a, b) = (fwd[k - 1], fwd[k]);
    let f = if b > a { (lin - a) / (b - a) } else { 0.0 };
    ((k - 1) as f32 + f) / (n - 1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_monitor_is_identity() {
        let t = DisplayTransform::from_icc(&Space::Srgb.icc().unwrap()).unwrap();
        assert!(t.is_identity(), "{t:?}");
        assert_eq!(t.uniform()[12], 0.0);
        for c in [[0.2, 0.5, 0.9], [1.0, 0.0, 0.0], [0.5, 0.5, 0.5]] {
            let o = t.apply(c);
            for i in 0..3 {
                assert!((o[i] - c[i]).abs() < 2e-3, "{c:?} → {o:?}");
            }
        }
    }

    #[test]
    fn p3_monitor_desaturates_srgb_red() {
        let t = DisplayTransform::from_icc(&Space::DisplayP3.icc().unwrap()).unwrap();
        assert!(!t.is_identity());
        assert_eq!(t.uniform()[12], 1.0);
        // sRGB red in Display P3 (known value: about 0.917, 0.200, 0.139 encoded)
        let o = t.apply([1.0, 0.0, 0.0]);
        assert!((o[0] - 0.917).abs() < 5e-3 && (o[1] - 0.200).abs() < 5e-3 && (o[2] - 0.139).abs() < 5e-3, "{o:?}");
        // white and grey stay neutral (same white point, same transfer curve)
        for g in [0.0, 0.5, 1.0] {
            let o = t.apply([g, g, g]);
            assert!(o.iter().all(|v| (v - g).abs() < 2e-3), "{g} → {o:?}");
        }
    }

    #[test]
    fn adobe_rgb_monitor_uses_its_gamma() {
        let t = DisplayTransform::from_icc(&Space::AdobeRgb.icc().unwrap()).unwrap();
        // mid grey: linear 0.214 → Adobe RGB encoding 0.214^(1/2.2) ≈ 0.496
        let o = t.apply([0.5, 0.5, 0.5]);
        let want = srgb_decode(0.5).powf(1.0 / 2.19921875);
        assert!(o.iter().all(|v| (v - want).abs() < 3e-3), "{o:?} want {want}");
        // sRGB green in Adobe RGB: red channel clearly above 0 (Adobe green is wider)
        let g = t.apply([0.0, 1.0, 0.0]);
        assert!(g[0] > 0.5 && g[1] > 0.95 && g[2] < 0.3, "{g:?}");
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(DisplayTransform::from_icc(b"not a profile").is_err());
    }
}
