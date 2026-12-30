//! Merrill: the own highlight rebuild in the float frontend of the exact pipeline.
//!
//! The frontend hands over its buffer and the camera's clip map ([`x3f_core::HighlightInput`]). When the
//! rebuild is on ([`crate::highlight_rebuild::enabled_merrill`]), it replaces the frontend's own filling and
//! desaturation:
//! 1. Per layer the marks that cannot be a real clip are dropped ([`clip_marks`]): stray marks of defective pixels.
//! 2. The clipped samples are estimated from the relation of the layers around them ([`crate::highlight_spread`]).
//!    What the sensor measured stays as it is, except on the rims of small lights
//!    ([`crate::highlight_fringe`]); a photo without clipped samples is not touched at all.
//!
//! Without the rebuild the frontend's own steps run unchanged (the hook returns `None`). The hook is handed to the
//! preparation as a parameter ([`crate::merrill_source`]); its weight comes back with the preparation.

use crate::highlight_spread::Frame;
use rayon::prelude::*;

/// Weight of the rebuilt areas of a preparation: `None` when the hook did not run (rebuild off), `Some(None)` when
/// nothing was rebuilt (see [`x3f_core::HighlightCapture`]).
pub type Capture = x3f_core::HighlightCapture;

/// The weight of a capture in the coordinates of a working image of `width × height` (the active area: the valid
/// rectangle shrunk evenly on both sides): the capture's own values, shared (not copied). `None`: the hook did not run
/// (rebuild off).
pub fn weight_of(capture: &Capture, width: usize, height: usize) -> Option<Option<crate::highlight_post::Weight>> {
    let c = capture.as_ref()?;
    Some(c.as_ref().and_then(|x3f_core::HighlightWeight { width: w, height: h, data: v }| crate::highlight_post::Weight::centred_in(v.clone(), *w, *h, width, height)))
}

/// Fewest marked values (of the full sensor) of a layer that make a real clip; fewer: the layer counts as never clipped.
const MIN_MARKED: usize = 16;
/// Marked values below this share of the median of a layer's marked values are stray marks (a defective pixel pair
/// the camera's clip map marks, not a clipped one): a real clip lies at the sensor's saturation, which the spatial
/// gain moves by far less than a factor of two across the frame. Without this a few strays decided the level when a
/// photo had only a handful of real marks (a DP1 Merrill beach photo: 3 of 26 marks at 799 counts, the real clip
/// at ≈ 6100), and 40 % of the frame was rebuilt as "clipped": pink skin and clouds.
const STRAY_SHARE: f32 = 0.5;

/// Share of the frontend's brightness threshold below which no mark can be a real clip. The threshold
/// ([`x3f_core::HighlightInput::threshold`], 4000 … 7000 counts from the camera's exposure data) is in the units of
/// the layers; real clip levels lie at 0.6 … 1.1 of it, the most sensitive (top) layer lowest (measured: DP2M5548
/// 4480 at 7000, DP1MhSLI0100 5044 at 7000, DP3M0454 6245, a DP1 Merrill beach photo ≈ 5480). The median filter of
/// [`STRAY_SHARE`] needs most marks to be real; with many stray marks and no real clip (hot pixels of a long exposure)
/// the median itself was a stray value (≈ 800 counts) and the whole frame counted as clipped. Marks below this floor
/// are dropped before the median.
const LEVEL_FLOOR: f64 = 0.35;

/// The value from which a mark of a layer is a real clip, from its marked values (any order, reordered here): what is
/// left after dropping those below `floor` ([`LEVEL_FLOOR`]) and the strays ([`STRAY_SHARE`] of the median); `None`
/// when fewer than `fewest` remain (never clipped).
fn real_from(marked: &mut Vec<f32>, floor: f32, fewest: usize) -> Option<f32> {
    marked.retain(|v| *v >= floor);
    if marked.len() < fewest {
        return None;
    }
    let mid = marked.len() / 2;
    let from = (STRAY_SHARE * *marked.select_nth_unstable_by(mid, f32::total_cmp).1).max(floor);
    (marked.iter().filter(|v| **v >= from).count() >= fewest).then_some(from)
}

/// Drops the stray marks of a frame; `false` when nothing is clipped. `floor`: see [`LEVEL_FLOOR`], in counts.
fn settle_marks(frame: &Frame<'_>, marks: &mut [u8], floor: f32) -> bool {
    let w = frame.width;
    if marks.par_iter().all(|m| *m == 0) {
        return false;
    }
    let fewest = MIN_MARKED.div_ceil(frame.scale * frame.scale);
    let values_of = |y: usize| &frame.data[frame.offset + y * frame.stride..][..3 * w];
    let from: [Option<f32>; 3] = std::array::from_fn(|c| {
        let mut marked: Vec<f32> = marks
            .par_chunks(w)
            .enumerate()
            .flat_map_iter(|(y, row)| row.iter().zip(values_of(y).chunks_exact(3)).filter(move |(m, _)| **m >> c & 1 == 1).map(move |(_, v)| v[c]))
            .collect();
        real_from(&mut marked, floor, fewest)
    });
    if from.iter().all(Option::is_none) {
        return false;
    }
    marks.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (m, v) in row.iter_mut().zip(values_of(y).chunks_exact(3)) {
            for c in 0..3 {
                if !from[c].is_some_and(|f| v[c] >= f) {
                    *m &= !(1 << c);
                }
            }
        }
    });
    true
}

/// Rebuilds the clipped samples of white-balanced layers in counts: `size` pixels in `data`, rows `at[0]` values apart
/// from `at[1]` on. Used by the exact preparation (`scale` 1) and by reduced pictures (every pixel the mean of
/// `scale × scale`, marked when one of them is clipped). `interpolated`: pixels whose values were not measured. Returns
/// the marks that count, or `None` when nothing was rebuilt.
pub(crate) fn rebuild(data: &mut [f32], at: [usize; 2], size: [usize; 2], scale: usize, mut marks: Vec<u8>, floor: f32, interpolated: impl Fn(usize, usize) -> bool + Sync) -> Option<Vec<u8>> {
    let ([stride, offset], [w, h]) = (at, size);
    let frame = Frame { data, stride, offset, width: w, height: h, scale };
    if !settle_marks(&frame, &mut marks, floor) {
        return None;
    }
    let _running = crate::highlight_rebuild::Running::start();
    let start = sysdirs::clock::Instant::now();
    let estimated = crate::highlight_spread::estimate(frame, &marks, interpolated);
    for (i, v) in &estimated {
        let i = *i as usize;
        data[offset + i / w * stride + 3 * (i % w)..][..3].copy_from_slice(v);
    }
    if crate::highlight_rebuild::debug() {
        eprintln!("Merrill highlight rebuild at 1/{scale}: {} of {} px, {:.2?}", estimated.len(), w * h, start.elapsed());
    }
    (!estimated.is_empty()).then_some(marks)
}

/// The hook handed to the preparation ([`x3f_core::Reader::spp_source`]); it checks itself whether the rebuild is on.
pub fn hook(input: &mut x3f_core::HighlightInput<'_>) -> Capture {
    if !crate::highlight_rebuild::enabled_merrill() {
        return None;
    }
    let [left, top, right, bottom] = input.valid;
    let (w, h) = (right + 1 - left, bottom + 1 - top);
    let width = input.width;
    let marks: Vec<u8> = (top..=bottom).flat_map(|y| &input.clipped[y * width + left..][..w]).copied().collect();
    // values the camera's defect lists replaced are interpolated: no evidence of colour
    let repaired = input.repaired;
    let at = [input.row_stride, top * input.row_stride + 3 * left];
    let Some(marks) = rebuild(input.data, at, [w, h], 1, marks, (LEVEL_FLOOR * input.threshold) as f32, |x, y| repaired.is_some_and(|r| r[(y + top) * width + x + left] != 0)) else {
        return Some(None);
    };
    // weight of the rebuilt areas for the sliders ([`crate::highlight_post`])
    let mask: Vec<bool> = marks.par_iter().map(|m| *m != 0).collect();
    let mut weight = vec![0f32; w * h];
    for (i, k) in crate::highlight_rebuild::seam_weight(&mask, w, h) {
        weight[i as usize] = k;
    }
    Some(Some(x3f_core::HighlightWeight { width: w, height: h, data: std::sync::Arc::new(weight) }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn stray_marks_are_no_clip() {
        // the marks kept of a layer at threshold 7000 (floor 2450)
        let kept = |marks: Vec<f32>| -> Vec<f32> {
            let from = super::real_from(&mut marks.clone(), 2450.0, super::MIN_MARKED);
            marks.into_iter().filter(|v| from.is_some_and(|f| *v >= f)).collect()
        };
        // DP1 Merrill beach photo (top layer): 3 stray marks at 799, the real ones from ≈ 5480 to 6126
        let real: Vec<f32> = (0..23).map(|i| 5478.0 + 28.0 * i as f32).collect();
        assert_eq!(kept([vec![799.07, 799.07, 799.13], real.clone()].concat()), real);
        // strays above the floor, far below the real clip
        assert_eq!(kept([vec![2600.0; 3], real.clone()].concat()), real);
        // too few real marks once the strays are gone: never clipped
        assert!(kept([vec![800.0; 4], (0..14).map(|i| 6000.0 + i as f32).collect()].concat()).is_empty());
        // no strays: every mark is real
        let all: Vec<f32> = (0..1000).map(|i| 18853.0 + i as f32).rev().collect();
        assert_eq!(kept(all.clone()), all);
        // many stray marks and no real clip (hot pixels of a long exposure): the median is a stray value itself, the
        // floor from the threshold keeps the layer unclipped
        assert!(kept((0..40).map(|i| 780.0 + i as f32).collect()).is_empty());
        // the lowest real level seen (top layer of DP2M5548) stays
        let low: Vec<f32> = (0..100).map(|i| 4480.0 + i as f32).collect();
        assert_eq!(kept(low.clone()), low);
    }

    /// Regression (pink skin and clouds, 1.9.1): a frame without a clipped top layer whose clip map marks a few stray
    /// pixels far below the real clip must not be rebuilt as a whole.
    #[test]
    fn stray_marks_do_not_rebuild_the_frame() {
        let (w, h) = (64usize, 64usize);
        // a smooth, unclipped scene: top layer 300 … 3000 counts, real clip marks only at its brightest pixels
        let mut data = vec![0f32; w * h * 3];
        let mut clipped = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let g = 0.1 + 0.9 * (x + y) as f32 / (w + h - 2) as f32;
                let p = 3 * (y * w + x);
                data[p..p + 3].copy_from_slice(&[10000.0 * g, 6000.0 * g, 3000.0 * g]);
                if x + y >= w + h - 8 {
                    clipped[y * w + x] = 0b100;
                }
            }
        }
        // three stray marks (a defective pixel pair and a neighbour) in a dark part
        for (x, y) in [(5, 5), (6, 5), (5, 6)] {
            clipped[y * w + x] = 0b100;
            data[3 * (y * w + x) + 2] = 800.0;
        }
        let before = data.clone();
        crate::highlight_rebuild::set_enabled_merrill(true);
        let mut input = x3f_core::HighlightInput { data: &mut data, width: w, height: h, row_stride: 3 * w, clipped: &clipped, valid: [0, 0, w - 1, h - 1], threshold: 7000.0, repaired: None };
        super::hook(&mut input);
        // everything below 90 % of the real clip (≈ 2700 counts) stays as it was
        let changed = (0..w * h).filter(|&i| before[3 * i + 2] < 2600.0 && (0..3).any(|c| data[3 * i + c] != before[3 * i + c])).count();
        assert_eq!(changed, 0, "pixels far below the clip were rebuilt");
    }
}
