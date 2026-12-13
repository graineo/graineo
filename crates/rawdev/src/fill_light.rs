//! Fill Light for the other cameras (Bayer, X-Trans, DNG, finished images): the Retinex brightening of Sigma's
//! pipeline ([`develop::filllight`]) on the linear camera RGB of a stage, before the output stage.
//!
//! The map is one analysis of the whole picture ([`Grid`], from the preview stage, as dehaze and the tone equalizer),
//! a smooth field ([`develop::filllight::FillGrid`]) that every pixel reads with its own log luminance. Preview,
//! crops at full resolution, the export and the card therefore compute the same gain for the same image point.
//! Only the lifting part of the map acts (dark parts; the lights stay). The gain acts equally on R, G and B (colours kept), after dehaze and before the tone equalizer and the tone curve;
//! a brightening counts for the noise brake like exposure.

use std::sync::Arc;

use develop::filllight::{log_luma, FillGrid, FillLightCurve};
use rayon::prelude::*;

/// Long edge of the analysis grid (cells). The surround spans a large part of the picture, so the field changes
/// slowly; 512 cells keep edges between a window and a dark room sharp enough at any output size.
const GRID_EDGE: usize = 512;

/// Counts of the map's luminance scale at middle gray: Sigma's map puts its middle level at ln(740)·1024 (6761.44 in
/// [`develop::filllight`]), i.e. a middle gray of 740 counts. The camera RGB of a stage is scaled so that the middle gray
/// of the standard development (base exposure, without the exposure slider) lands there.
const COUNTS_AT_MIDDLE_GRAY: f32 = 740.0;

/// The whole-picture analysis: the field, the luminance weights on the camera RGB and the scale to counts.
pub struct Grid {
    pub fill: FillGrid,
    /// grid cells per image width and height (source width / cell size)
    cells: [f32; 2],
    lum: [f32; 3],
    scale: f32,
}

impl Grid {
    /// The analysis of a whole stage `px` (`w × h`, linear camera RGB, white = 1 before exposure) with luminance
    /// weights `lum` and the scale of [`scale_for`].
    pub fn of(px: &[[f32; 3]], w: usize, h: usize, lum: [f32; 3], scale: f32) -> Grid {
        let k = w.max(h).div_ceil(GRID_EDGE).max(1);
        let (gw, gh) = (w.div_ceil(k), h.div_ceil(k));
        let mut l = vec![0f32; gw * gh];
        l.par_chunks_mut(gw).enumerate().for_each(|(by, row)| {
            for (bx, o) in row.iter_mut().enumerate() {
                let (mut sum, mut n) = (0f32, 0f32);
                for y in by * k..((by + 1) * k).min(h) {
                    for p in &px[y * w + bx * k..y * w + ((bx + 1) * k).min(w)] {
                        sum += luma(p, lum, scale);
                        n += 1.0;
                    }
                }
                *o = sum / n.max(1.0);
            }
        });
        Grid { fill: FillGrid::from_log_luma(&l, gw, gh), cells: [w as f32 / k as f32, h as f32 / k as f32], lum, scale }
    }

    /// Was it made with these weights and this scale?
    pub fn fits(&self, lum: [f32; 3], scale: f32) -> bool {
        self.lum == lum && self.scale == scale
    }
}

/// Scale from camera RGB to the map's counts for a base exposure of `base_ev`.
pub fn scale_for(base_ev: f32) -> f32 {
    base_ev.exp2() * COUNTS_AT_MIDDLE_GRAY / raw::tone::MID_GRAY
}

#[inline]
fn luma(p: &[f32; 3], lum: [f32; 3], scale: f32) -> f32 {
    log_luma(scale * (lum[0] * p[0] + lum[1] * p[1] + lum[2] * p[2]))
}

/// Knee of the darkening side (units of ln/1024): the darkening reaches 76 % of its limit at a log gain of 2048.
const DARKEN_KNEE: f32 = 1800.0;
/// Strongest darkening at −2, in ln units (0.55 · 2 = 1.1, i.e. about −1.6 EV in the darkest surroundings).
const DARKEN_PER_STEP: f32 = 0.8;
/// Width of the soft start of the darkening side (units of ln/1024), see [`Curve::factor`].
const DARKEN_RAMP: f32 = 512.0;

/// The slider's curve on the lifting part of the map, `exp(s·tanh(k·g⁺))`.
///
/// + is Sigma's curve ([`FillLightCurve`]). − has its own, gentler form: Sigma's curve mirrored would darken the
/// darkest surroundings by up to 3.8 EV at −2 and, since the map falls with the pixel's own luminance, steepen the
/// tones there up to threefold (crushed shadows, coarse steps, noise). Here the darkening is limited to 1.1 ln
/// (≈ 1.6 EV) and its slope `s·k` grows with the slider, so the tone steepening stays below 1 + 0.55 (at −2); the
/// lifting part starts with a C¹ ramp instead of a kink (no visible tone edge where the map crosses 0).
#[derive(Clone, Copy)]
struct Curve {
    s: f32,
    k: f32,
}

impl Curve {
    fn new(amount: f32) -> Self {
        if amount >= 0.0 {
            let [s, k] = FillLightCurve::new(amount).params();
            Curve { s, k }
        } else {
            Curve { s: DARKEN_PER_STEP * amount, k: 1.0 / DARKEN_KNEE }
        }
    }

    #[inline]
    fn factor(&self, g: f32) -> f32 {
        let g = if self.s < 0.0 { soft_ramp(g) } else { g.max(0.0) };
        (self.s * (self.k * g).tanh()).exp()
    }
}

/// 0 below 0, `g²/(2r)` up to `r`, then `g − r/2` (continuous with its slope; `gpu_out.wgsl` `fill_gain` the same).
#[inline]
fn soft_ramp(g: f32) -> f32 {
    if g <= 0.0 {
        0.0
    } else if g < DARKEN_RAMP {
        g * g / (2.0 * DARKEN_RAMP)
    } else {
        g - 0.5 * DARKEN_RAMP
    }
}

/// Fill Light of a slider value for a rectangle of an image: pixel `x, y` of the rectangle reads the field at its
/// place in the whole picture.
pub struct FillField {
    grid: Arc<Grid>,
    curve: Curve,
    /// grid position = pixel · a + b, per axis
    a: [f32; 2],
    b: [f32; 2],
}

impl FillField {
    /// For the rectangle `region` (x, y, w, h) of an image of `full` pixels (any resolution of the picture).
    pub fn new(grid: Arc<Grid>, amount: f32, full: [usize; 2], region: [usize; 4]) -> Self {
        let a = [grid.cells[0] / full[0].max(1) as f32, grid.cells[1] / full[1].max(1) as f32];
        let b = [(region[0] as f32 + 0.5) * a[0] - 0.5, (region[1] as f32 + 0.5) * a[1] - 0.5];
        FillField { grid, curve: Curve::new(amount), a, b }
    }

    /// Gain factor (equal for R, G and B) of pixel `p` at `x, y` of the rectangle.
    #[inline]
    pub fn factor(&self, x: usize, y: usize, p: [f32; 3]) -> f32 {
        let g = &self.grid;
        let l = luma(&p, g.lum, g.scale);
        // only the lifting part of the map: Sigma's map also pulls large bright areas down (towards its middle level);
        // here Fill Light acts on the dark parts alone, the lights stay (Shadows/Highlights and the tone equalizer
        // handle those). With − the same parts are pushed down (gently, see [`Curve`]).
        self.curve.factor(g.fill.log_gain(x as f32 * self.a[0] + self.b[0], y as f32 * self.a[1] + self.b[1], l))
    }

    /// For the card's output stage (`gpu_out.wgsl` `fill_gain`): `[gw, gh, a.x, b.x, a.y, b.y, scale, lum (3), curve s, curve k,
    /// a (gw·gh), c (gw·gh)]`.
    pub fn pack(&self) -> Vec<f32> {
        let g = &self.grid;
        let Curve { s, k } = self.curve;
        let mut v = vec![g.fill.gw as f32, g.fill.gh as f32, self.a[0], self.b[0], self.a[1], self.b[1], g.scale, g.lum[0], g.lum[1], g.lum[2], s, k];
        v.extend_from_slice(&g.fill.a);
        v.extend_from_slice(&g.fill.c);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dark room with a bright window: the dark part is lifted, the window stays; a crop at full resolution reads
    /// the same gain as the preview at the same image point.
    #[test]
    fn lifts_the_dark_side_and_crops_match_the_preview() {
        let (w, h) = (400, 300);
        let px: Vec<[f32; 3]> = (0..w * h).map(|i| if i % w > 300 { [0.9; 3] } else { [0.01; 3] }).collect();
        let lum = [0.3, 0.6, 0.1];
        let grid = Arc::new(Grid::of(&px, w, h, lum, scale_for(0.0)));
        let f = FillField::new(grid.clone(), 1.0, [w, h], [0, 0, w, h]);
        assert!(f.factor(280, 150, [0.01; 3]) > 1.3, "{}", f.factor(280, 150, [0.01; 3]));
        assert!(f.factor(380, 150, [0.9; 3]) < 1.1, "{}", f.factor(380, 150, [0.9; 3]));
        // the same point in an image four times as large, read through a crop
        let crop = FillField::new(grid, 1.0, [4 * w, 4 * h], [1000, 500, 200, 200]);
        let (fx, fy) = (1120, 601);
        let a = crop.factor(fx - 1000, fy - 500, [0.01; 3]);
        let b = f.factor(fx / 4, fy / 4, [0.01; 3]);
        assert!((a - b).abs() < 0.01, "{a} vs {b}");
    }

    /// Fill Light − on a dark room next to a bright window: for every slider value from 0 to −2 the darkening is
    /// continuous in the slider and in the map's value, limited, keeps the order of tones (no crushed or inverted
    /// shadows) and leaves the window alone.
    #[test]
    fn minus_darkens_gently_continuously_and_keeps_the_tone_order() {
        let (w, h) = (400, 300);
        let px: Vec<[f32; 3]> = (0..w * h).map(|i| if i % w > 300 { [0.9; 3] } else { [0.01 + 0.03 * (i / w) as f32 / h as f32; 3] }).collect();
        let grid = Arc::new(Grid::of(&px, w, h, [0.3, 0.6, 0.1], scale_for(0.0)));
        let mut last = vec![1f32; 3];
        for step in 0..=40 {
            let amount = -0.05 * step as f32;
            let f = FillField::new(grid.clone(), amount, [w, h], [0, 0, w, h]);
            let now: Vec<f32> = [(150usize, 280usize), (150, 20), (150, 380)].iter().map(|&(y, x)| f.factor(x, y, px[y * w + x])).collect();
            for (n, l) in now.iter().zip(&last) {
                assert!(*n <= *l + 1e-6, "monotone in the slider at {amount}: {l} → {n}");
                assert!(*l - *n < 0.05, "no jump between steps at {amount}: {l} → {n}");
                assert!(*n >= (-1.6f32).exp(), "limited at {amount}: {n}");
            }
            assert!(now[2] > 0.99, "the window stays at {amount}: {}", now[2]);
            // brighter pixels at the same place stay brighter (the darkening never inverts tones)
            let mut prev = 0f32;
            for k in 1..200 {
                let v = 0.0005 * k as f32;
                let out = v * f.factor(150, 150, [v; 3]);
                assert!(out > prev, "tone order at {amount}, input {v}: {prev} → {out}");
                prev = out;
            }
            last = now;
        }
        assert!(last[0] < 0.9, "−2 darkens the room visibly: {}", last[0]);
        // the soft start is continuous with its slope
        assert!((soft_ramp(DARKEN_RAMP - 1e-3) - soft_ramp(DARKEN_RAMP + 1e-3)).abs() < 1e-2);
    }
}
