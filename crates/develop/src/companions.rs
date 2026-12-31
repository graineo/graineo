//! The whole-image analyses that travel with a picture ("companions"): Fill Light map, dehaze analysis and tone
//! equalizer grid. One owner for Sigma's base (`session::SppBase`) and the stages of the other formats
//! (`rawdev::doc::Stage`): each analysis is computed once per picture (the tone equalizer once per mask setting, the
//! last two kept) and shared by preview, crops and export.
//!
//! Every analysis runs on the card when it can (`analysis_gpu`) and on the processor otherwise; the processor
//! functions stay the reference. `GRAINEO_ANALYSIS_GPU=0` keeps them on the processor.

use std::sync::{Arc, Mutex, OnceLock};

use crate::analysis_gpu::{run_rgb, FillMap, HazeCells, ToneCells};
use crate::dehaze::HazeField;
use crate::tone_eq::{Grid, ToneEq};
use pools::compute_path;

/// Interleaved linear RGB of a whole picture.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    pub data: &'a [f32],
    pub width: usize,
    pub height: usize,
}

impl<'a> Picture<'a> {
    pub fn of(lin: &'a crate::Linear) -> Self {
        Picture { data: &lin.data, width: lin.width, height: lin.height }
    }
}

/// Fill Light log gain map of Sigma's counts ([`crate::filllight::log_gain_map_counts`]).
pub fn fill_map_counts(lin: &crate::Linear) -> Vec<f32> {
    fill_map(|| run_rgb(&FillMap { weights: FillMap::COUNTS }, &lin.data, lin.width, lin.height), || crate::filllight::log_gain_map_counts(lin))
}

/// Fill Light log gain map of the own pipeline ([`crate::filllight::log_gain_map`]).
pub fn fill_map_own(lin: &crate::Linear, cal: &crate::Calibration) -> Vec<f32> {
    fill_map(|| run_rgb(&FillMap { weights: FillMap::own(cal) }, &lin.data, lin.width, lin.height), || crate::filllight::log_gain_map(lin, cal))
}

/// A Fill Light map from the card or the processor; its test form exists on the processor only.
fn fill_map(card: impl FnOnce() -> Option<Vec<f32>>, processor: impl FnOnce() -> Vec<f32>) -> Vec<f32> {
    if x3f_core::merrill_new::active("filllight") {
        let _step = compute_path::on_processor(pools::Stage::Analysis, Some(compute_path::Cause::Planned("test form of Fill Light")));
        return processor();
    }
    analysis(card, processor)
}

/// An analysis on the card, else (the reference) on the processor, either way in the list of computing steps.
fn analysis<T>(card: impl FnOnce() -> Option<T>, processor: impl FnOnce() -> T) -> T {
    if let Some(done) = compute_path::on_card(pools::Stage::Analysis, card) {
        return done;
    }
    let _step = compute_path::on_processor(pools::Stage::Analysis, None);
    processor()
}

/// Dehaze analysis ([`HazeField::analyze`]).
pub fn haze(p: Picture<'_>) -> HazeField {
    let card = || {
        let cells = run_rgb(&HazeCells, p.data, p.width, p.height)?;
        let (gw, gh) = crate::analysis_gpu::haze_grid_size(p.width, p.height);
        Some(HazeField::from_cells(p.width, p.height, gw, gh, &cells))
    };
    analysis(card, || HazeField::analyze(p.data, p.width, p.height, 1.0))
}

/// Tone equalizer grid ([`Grid::analyze`]) for white `white` and the mask settings of `t`.
pub fn toneq(p: Picture<'_>, white: f32, t: &ToneEq) -> Grid {
    let card = || Some(Grid::from_cell_means(run_rgb(&ToneCells { white }, p.data, p.width, p.height)?, p.width, p.height, white, t));
    analysis(card, || Grid::analyze(p.data, p.width, p.height, white, t))
}

/// The analyses of one picture, each computed on first use and kept.
#[derive(Default)]
pub struct Companions {
    fill: OnceLock<Vec<f32>>,
    haze: OnceLock<Arc<HazeField>>,
    /// tone equalizer grids for the last two mask settings (the equalizer's own and the one of Shadows/Highlights)
    toneq: Mutex<Vec<Arc<Grid>>>,
    /// fog field ([`crate::fog`]) of this picture for one depth map
    fog: crate::fog::FogSlot,
}

impl Companions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fill Light map (computed once with `compute`, e.g. [`fill_map_counts`]).
    pub fn fill_map(&self, compute: impl FnOnce() -> Vec<f32>) -> &[f32] {
        self.fill.get_or_init(compute)
    }

    /// Dehaze analysis of `p` (computed once).
    pub fn haze<'a>(&self, p: impl FnOnce() -> Picture<'a>) -> &Arc<HazeField> {
        self.haze.get_or_init(|| Arc::new(haze(p())))
    }

    /// Fog field of this picture for the depth map named `key` (made once with `make`).
    pub fn fog(&self, key: &str, make: impl FnOnce() -> crate::fog::FogField) -> Arc<crate::fog::FogField> {
        self.fog.get_or_make(key, make)
    }

    /// Tone equalizer grid of `p` for the mask settings of `t` (computed once per setting, the last two kept).
    pub fn toneq(&self, p: Picture<'_>, white: f32, t: &ToneEq) -> Arc<Grid> {
        let mut g = self.toneq.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = g.iter().position(|g| g.fits(t)) {
            let grid = g.remove(i);
            g.push(grid.clone());
            return grid;
        }
        let grid = Arc::new(toneq(p, white, t));
        if g.len() >= 2 {
            g.remove(0);
        }
        g.push(grid.clone());
        grid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The analyses through the owner (card when there is one) match the processor reference in what they are used
    /// for: haze estimate, tone mask values and Fill Light gain.
    #[test]
    fn companions_match_the_reference() {
        let (w, h) = (900usize, 600usize);
        let data = crate::analysis_gpu::tests_scene(w, h);
        let p = Picture { data: &data, width: w, height: h };
        let norm = [1.0f32; 3];
        let a = haze(p).estimate(norm).map(|e| e.a);
        let b = HazeField::analyze(&data, w, h, 1.0).estimate(norm).map(|e| e.a);
        if let (Some(a), Some(b)) = (a, b) {
            for c in 0..3 {
                assert!((a[c] - b[c]).abs() < 1e-3, "{a:?} {b:?}");
            }
        }
        let t = ToneEq::default();
        let c = Companions::new();
        let g1 = c.toneq(p, 1.0, &t);
        let g2 = c.toneq(p, 1.0, &t);
        assert!(Arc::ptr_eq(&g1, &g2), "kept per mask setting");
        let reference = crate::tone_eq::Mask::full(Arc::new(Grid::analyze(&data, w, h, 1.0, &t)));
        let ours = crate::tone_eq::Mask::full(g1);
        let mut worst = 0f32;
        for y in (0..h).step_by(37) {
            for x in (0..w).step_by(41) {
                let i = (y * w + x) * 3;
                let px = [data[i], data[i + 1], data[i + 2]];
                worst = worst.max((reference.ev(x, y, px) - ours.ev(x, y, px)).abs());
            }
        }
        assert!(worst < 1e-3, "tone mask differs by {worst} EV");
    }
}
