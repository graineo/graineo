//! Merrill: the own highlight rebuild ([`crate::highlight_rebuild`]) in the float frontend of the exact pipeline.
//!
//! The frontend hands over its buffer after cleaning the camera's clip map ([`x3f_core::HighlightInput`]). When the
//! rebuild is on, it replaces the frontend's own filling and desaturation:
//! 1. The clip level of each layer is read from the clip map (low percentile of the marked values).
//! 2. The top layer (clips first) is rebuilt from the bottom and middle layer, then the middle layer from the bottom
//!    and the rebuilt top layer (gradient domain, global fit, see [`crate::highlight_rebuild`]).
//!    The rebuilt values stay above the clip level (the frontend's later stages take them). The image-wide fit of
//!    the top layer from the lower ones is a floor of the rebuilt top layer (see the comment there).
//! 3. Neutral where the scene is bright in every layer: weight = smoothstep of the smallest (white-balanced) layer
//!    over [`NEUTRAL_WIDTH`] counts above the frontend's threshold, so a white surface turns white while a bright
//!    coloured one (a red petal: its smallest layer stays low) keeps its colour; where nothing is measurable (the
//!    bottom layer clipped as well, or every layer at its clip level), by the share of such pixels in a 9 × 9 window;
//!    and where two or more layers are clipped, by the density of such pixels in a 5 × 5 window ([`DENSITY_RAMP`]):
//!    only the bottom layer measures there, so the colour of a specular highlight on brass or chrome is an estimate
//!    (the image-wide fit), which drifted to magenta. The pixel glides towards its bottom layer (neutral at its level).
//!
//! Without the rebuild the frontend's own steps run unchanged (the hook returns `None`). The hook is handed to the
//! preparation as a parameter ([`crate::merrill_source`]); its weight comes back with the preparation.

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

/// Percentile of the marked values taken as the clip level of a layer.
const LEVEL_PERCENTILE: f64 = 0.02;
/// Fewest marked values of a layer that make a clip level; fewer: the layer counts as never clipped.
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

/// The clip level of a layer from its marked values (any order, reordered here): the [`LEVEL_PERCENTILE`] of the
/// marks left after dropping those below `floor` ([`LEVEL_FLOOR`]) and stray ones ([`STRAY_SHARE`]); `None` when
/// fewer than [`MIN_MARKED`] remain (never clipped).
fn clip_level(marked: &mut Vec<f32>, floor: f32) -> Option<f32> {
    marked.retain(|v| *v >= floor);
    if marked.len() < MIN_MARKED {
        return None;
    }
    let mid = marked.len() / 2;
    let median = *marked.select_nth_unstable_by(mid, f32::total_cmp).1;
    marked.retain(|v| *v >= STRAY_SHARE * median);
    if marked.len() < MIN_MARKED {
        return None;
    }
    let k = ((marked.len() as f64 * LEVEL_PERCENTILE) as usize).min(marked.len() - 1);
    Some(*marked.select_nth_unstable_by(k, f32::total_cmp).1)
}
/// Width of the neutral ramp of step 3 (counts above the threshold).
const NEUTRAL_WIDTH: f64 = 1000.0;
/// Radius of the window of step 3 (pixels).
const NEUTRAL_RADIUS: usize = 4;

/// The hook handed to the preparation ([`x3f_core::Reader::spp_source`]); it checks itself whether the rebuild is on.
pub fn hook(input: &mut x3f_core::HighlightInput<'_>) -> Capture {
    if !crate::highlight_rebuild::enabled_merrill() {
        return None;
    }
    let t0 = sysdirs::clock::Instant::now();
    let [left, top, right, bottom] = input.valid;
    let (w, h) = (right + 1 - left, bottom + 1 - top);
    if w < 4 || h < 4 {
        return None;
    }
    let (stride, width) = (input.row_stride, input.width);
    let bits = |x: usize, y: usize| input.clipped[(y + top) * width + x + left];
    // Nothing to do (most photos): the bottom layer has no clipped mark, the other layers fewer than 16 (their level is
    // then "never clipped" below: no rebuild, nothing unmeasured) and no pixel reaches the neutral threshold (t = 0 in
    // step 3). The image stays as it is, without the planar copies and the passes below.
    {
        let counts = (0..h)
            .into_par_iter()
            .map(|y| {
                let row = &input.clipped[(y + top) * width + left..(y + top) * width + left + w];
                let mut n = [0usize; 3];
                for &b in row {
                    for (c, k) in n.iter_mut().enumerate() {
                        *k += usize::from(b & (1 << c) != 0);
                    }
                }
                n
            })
            .reduce(|| [0; 3], |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
        if counts[0] == 0 && counts[1] < 16 && counts[2] < 16 {
            let data: &[f32] = input.data;
            let max_lo = (0..h)
                .into_par_iter()
                .map(|y| {
                    let src = &data[(y + top) * stride + 3 * left..][..3 * w];
                    src.chunks_exact(3).map(|p| p[0].min(p[1]).min(p[2])).fold(f32::NEG_INFINITY, f32::max)
                })
                .reduce(|| f32::NEG_INFINITY, f32::max);
            if (max_lo as f64) <= input.threshold {
                return Some(None);
            }
        }
    }
    // 1. planar layers of the valid rectangle and the clip level per layer
    let data: &[f32] = input.data;
    let mut layers: [Vec<f32>; 3] = std::array::from_fn(|c| {
        let mut l = vec![0f32; w * h];
        l.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let src = &data[(y + top) * stride + 3 * left..];
            for (x, v) in row.iter_mut().enumerate() {
                *v = src[3 * x + c];
            }
        });
        l
    });
    let mut level = [0f32; 3];
    for c in 0..3 {
        let mut v: Vec<f32> = (0..w * h).into_par_iter().filter(|&i| bits(i % w, i / w) & (1 << c) != 0).map(|i| layers[c][i]).collect();
        // never clipped: above every value
        level[c] = clip_level(&mut v, (LEVEL_FLOOR * input.threshold) as f32).unwrap_or_else(|| layers[c].par_iter().copied().reduce(|| 0.0, f32::max) * 2.0 + 1.0);
    }
    let sat = level.map(|l| l / crate::highlight_rebuild::CLIP_SHARE);
    // nothing measurable in a pixel: its bottom layer is marked clipped, or every layer stands at its clip level (the
    // rebuild of step 2 needs a guide layer below its level and leaves such a pixel alone); taken before step 2
    let clip = sat.map(|s| s * crate::highlight_rebuild::CLIP_SHARE);
    let unmeasured: Vec<f32> = (0..w * h).into_par_iter().map(|i| f32::from(u8::from(unmeasured(bits(i % w, i / w), [layers[0][i], layers[1][i], layers[2][i]], clip)))).collect();
    let multi: Vec<f32> = (0..w * h).into_par_iter().map(|i| f32::from(u8::from(multi_clipped(bits(i % w, i / w), [layers[0][i], layers[1][i], layers[2][i]], clip)))).collect();
    let t_prep = t0.elapsed();
    // 2. top, then middle layer
    let variant = crate::highlight_rebuild::variant();
    // no grey floor here: the image-wide fit below is the floor of the top layer, and a grey floor whitened bright
    // yellow surfaces (stamens of a zinnia) without helping white ones
    // values the camera's defect lists repaired are interpolated: no colour evidence for the fit
    let no_evidence: Option<Vec<bool>> = input.repaired.map(|r| (0..w * h).into_par_iter().map(|i| r[(i / w + top) * width + i % w + left] != 0).collect());
    let options = crate::highlight_rebuild::Options { knee: false, neutral: None, grey: Some([1.0; 3]), no_evidence: no_evidence.as_deref() };
    let top_out = crate::highlight_rebuild::rebuild_layer_with(&mut layers, w, h, sat, 2, variant, options);
    // the global fit as a floor of the rebuilt top layer: the gradient-domain fill takes its level from the border of
    // a blown area, which is often another surface (a white bird against a darker fence, a blown sky above a wall);
    // its level stays near the clip there and the area turned yellow. The fit of the whole image never lies below.
    // Only where the top layer is (near) clipped itself: a measured value is no estimate. Applied over the whole seam
    // until 1.9.1, the fit (top ≈ middle layer) lifted the measured top layer of darker pixels around every highlight
    // on brass and chrome: magenta fringes (DP1 Merrill still life, 22 % of a 6 px ring magenta).
    if let Some(o) = top_out.as_ref() {
        let k = o.stats.weights;
        let floor_from = crate::highlight_rebuild::NEAR_CLIP * clip[2];
        for &(i, wt) in &o.weight {
            let i = i as usize;
            if layers[2][i] < floor_from {
                continue;
            }
            let g = k[0] * layers[0][i] + k[1] * layers[1][i];
            layers[2][i] = layers[2][i].max(layers[2][i] + wt * (g - layers[2][i]));
        }
    }
    let mid_out = crate::highlight_rebuild::rebuild_layer_with(&mut layers, w, h, sat, 1, variant, options);
    drop(no_evidence);
    let t_rebuild = t0.elapsed();
    // 3. neutral where the scene is white, nothing is measurable or several layers are clipped
    let share = box_share(&unmeasured, w, h, NEUTRAL_RADIUS);
    let density = box_share(&multi, w, h, DENSITY_RADIUS);
    drop(multi);
    let threshold = input.threshold;
    input.data.par_chunks_mut(stride).skip(top).take(h).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let i = y * w + x;
            let p = 3 * (x + left);
            let lo = layers[0][i].min(layers[1][i]).min(layers[2][i]) as f64;
            let r = ((lo - threshold) / NEUTRAL_WIDTH).clamp(0.0, 1.0);
            let d = ((density[i] - DENSITY_RAMP.0) / (DENSITY_RAMP.1 - DENSITY_RAMP.0)).clamp(0.0, 1.0);
            let t = share[i].max((r * r * (3.0 - 2.0 * r)) as f32).max(d * d * (3.0 - 2.0 * d));
            for c in 0..3 {
                let v = layers[c][i];
                row[p + c] = v + t * (layers[0][i] - v);
            }
        }
    });
    // weight of the rebuilt areas for the sliders ([`crate::highlight_post`])
    let capture = Some(merged_weight([top_out.as_ref(), mid_out.as_ref()], w * h).map(|v| x3f_core::HighlightWeight { width: w, height: h, data: std::sync::Arc::new(v) }));
    if std::env::var_os("X3F_HL_DEBUG").is_some() {
        eprintln!(
            "Merrill highlight rebuild: levels {level:?}, repaired {}, top {:?}, middle {:?}, {:.2?} (prepare {t_prep:.2?}, rebuild {:.2?}, neutral {:.2?})",
            input.repaired.map_or(0, |r| r.iter().filter(|v| **v != 0).count()),
            top_out.as_ref().map(|o| &o.stats),
            mid_out.as_ref().map(|o| &o.stats),
            t0.elapsed(),
            t_rebuild - t_prep,
            t0.elapsed() - t_rebuild
        );
    }
    capture
}

/// Weight of the rebuilt areas of the layers' outcomes (largest per pixel), `None` when nothing was rebuilt.
fn merged_weight(outcomes: [Option<&crate::highlight_rebuild::Outcome>; 2], n: usize) -> Option<Vec<f32>> {
    let mut weight: Option<Vec<f32>> = None;
    for o in outcomes.into_iter().flatten() {
        let wv = weight.get_or_insert_with(|| vec![0f32; n]);
        for &(i, wt) in &o.weight {
            wv[i as usize] = wv[i as usize].max(wt);
        }
    }
    weight
}

/// Step 3: does pixel `px` (layers bottom, middle, top; clip bits `bits`) carry nothing measurable? Its bottom layer is
/// marked clipped, or every layer stands at or above its clip level `clip` (the level is a low percentile of the
/// marked values, so a layer above it is clipped even where the camera did not mark it). Step 2 rebuilds a layer only
/// from a guide below its level; without this second case a blown sky whose bottom layer lay just above its level
/// but unmarked kept its clipped middle and top layers at their clip values: strongly magenta after the colour matrix.
fn unmeasured(bits: u8, px: [f32; 3], clip: [f32; 3]) -> bool {
    bits & 1 != 0 || px.iter().zip(clip).all(|(v, c)| *v >= c)
}

/// Radius of the window of the density of multiple clipping (pixels): 5 × 5.
const DENSITY_RADIUS: usize = 2;
/// Share of multiply clipped pixels in that window where the neutral ramp of step 3 starts and where it is full
/// (smoothstep). A single such pixel (1/25) stays below the start. Measured on the DP1 Merrill still life (0 EV, core of
/// the clipped speculars): magenta 13.3 % without the density, 11.6 % with (0, 0.5), 9.9 % with these values;
/// local detail unchanged.
const DENSITY_RAMP: (f32, f32) = (0.05, 0.25);

/// Two or more layers of the pixel clipped (marked or at their clip level).
fn multi_clipped(bits: u8, px: [f32; 3], clip: [f32; 3]) -> bool {
    (0..3).filter(|&c| bits & (1 << c) != 0 || px[c] >= clip[c]).count() >= 2
}

/// Mean of `v` (0 or 1 per pixel: the sums stay exact) over a `(2r + 1)²` window (edges clamped): sums over the
/// row window, then over the rows of the window, both in parallel by rows.
fn box_share(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut hs = vec![0f32; w * h];
    hs.par_chunks_mut(w).zip(v.par_chunks(w)).for_each(|(out, row)| {
        let mut s = row[..r.min(w)].iter().sum::<f32>();
        for x in 0..w {
            if x + r < w {
                s += row[x + r];
            }
            out[x] = s;
            if x >= r {
                s -= row[x - r];
            }
        }
    });
    let mut out = vec![0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, o)| {
        let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
        let mut s = vec![0f64; w];
        for yy in y0..y1 {
            for (a, b) in s.iter_mut().zip(&hs[yy * w..(yy + 1) * w]) {
                *a += *b as f64;
            }
        }
        for (x, (o, s)) in o.iter_mut().zip(s).enumerate() {
            let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
            *o = (s / ((x1 - x0) * (y1 - y0)) as f64) as f32;
        }
    });
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn unmeasured_where_every_layer_is_at_its_level() {
        let clip = [19872.0, 8152.0, 4480.0];
        // DP2M5548 (blown sky): bottom above its level but not marked, middle and top marked
        assert!(super::unmeasured(0b110, [20436.9, 9219.0, 6867.0], clip));
        // bottom marked: always
        assert!(super::unmeasured(0b001, [100.0, 100.0, 100.0], clip));
        // a guide below its level: left to the rebuild
        assert!(!super::unmeasured(0b110, [17456.4, 9231.5, 5289.9], clip));
        assert!(!super::unmeasured(0b100, [21000.0, 8000.0, 5000.0], clip));
    }

    #[test]
    fn clip_level_ignores_stray_marks() {
        // DP1 Merrill beach photo (top layer): 3 stray marks at 799, the real ones from ≈ 5480 to 6126
        let mut v = vec![799.07, 799.07, 799.13];
        v.extend((0..23).map(|i| 5478.0 + 28.0 * i as f32));
        assert_eq!(super::clip_level(&mut v, 2450.0), Some(5478.0));
        // too few real marks once the strays are gone: never clipped
        let mut v = vec![800.0; 4];
        v.extend((0..14).map(|i| 6000.0 + i as f32));
        assert_eq!(super::clip_level(&mut v, 2450.0), None);
        // no strays: the percentile of all marks, as before
        let mut v: Vec<f32> = (0..1000).map(|i| 18853.0 + i as f32).rev().collect();
        assert_eq!(super::clip_level(&mut v, 2450.0), Some(18873.0));
        // many stray marks and no real clip (hot pixels of a long exposure): the median is a stray value itself, the
        // floor from the threshold (0.35 · 7000) keeps the layer unclipped
        let mut v: Vec<f32> = (0..40).map(|i| 780.0 + i as f32).collect();
        assert_eq!(super::clip_level(&mut v, 2450.0), None);
        // the lowest real level seen (top layer of DP2M5548 at threshold 7000) stays
        let mut v: Vec<f32> = (0..100).map(|i| 4480.0 + i as f32).collect();
        assert_eq!(super::clip_level(&mut v, 2450.0), Some(4482.0));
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

    /// A scene for the hook: a large grey surface (top ≈ middle layer: the image-wide fit) and a brass plate (top far
    /// below the middle layer) with a specular highlight in its centre, top layer (or top and middle layer) clipped.
    fn brass_scene(w: usize, h: usize, mid_clipped: bool) -> (Vec<f32>, Vec<u8>) {
        let mut data = vec![0f32; w * h * 3];
        let mut clipped = vec![0u8; w * h];
        let (cx, cy) = (w as f32 * 0.75, h as f32 * 0.5);
        for y in 0..h {
            for x in 0..w {
                let p = 3 * (y * w + x);
                let g = 0.5 + 0.5 * x as f32 / w as f32;
                // grey: bottom, middle, top in the ratio of the white balance
                let mut px = [12000.0 * g, 5500.0 * g, 3200.0 * g];
                if x >= w / 2 {
                    // brass: the light falls off from the specular
                    let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                    let k = 6.0 * (-d / 10.0).exp() + 0.35;
                    px = [15000.0 * k, 7000.0 * k, 1500.0 * k];
                    let top_clip = 4800.0;
                    if px[2] >= top_clip {
                        px[2] = top_clip;
                        clipped[y * w + x] |= 0b100;
                    }
                    if mid_clipped && px[1] >= 8500.0 {
                        px[1] = 8500.0;
                        clipped[y * w + x] |= 0b010;
                    }
                }
                data[p..p + 3].copy_from_slice(&px);
            }
        }
        (data, clipped)
    }

    /// Regression (magenta fringes around highlights on brass, 1.9.2): the image-wide fit is a floor of the rebuilt
    /// top layer only where that layer is clipped; the measured top layer of the pixels around stays as it is.
    #[test]
    fn measured_top_layer_around_a_highlight_stays() {
        let (w, h) = (96usize, 64usize);
        let (mut data, clipped) = brass_scene(w, h, false);
        let before = data.clone();
        crate::highlight_rebuild::set_enabled_merrill(true);
        let mut input = x3f_core::HighlightInput { data: &mut data, width: w, height: h, row_stride: 3 * w, clipped: &clipped, valid: [0, 0, w - 1, h - 1], threshold: 7000.0, repaired: None };
        assert!(matches!(super::hook(&mut input), Some(Some(_))), "nothing rebuilt");
        let near = crate::highlight_rebuild::NEAR_CLIP * 4800.0;
        let changed = (0..w * h).filter(|&i| clipped[i] == 0 && before[3 * i + 2] < near && data[3 * i + 2] != before[3 * i + 2]).count();
        assert_eq!(changed, 0, "measured top layers around the highlight were lifted");
    }

    /// Where top and middle layer are clipped in a dense patch, only the bottom layer measures: the patch turns
    /// neutral (all layers at the bottom layer's level) instead of keeping an estimated colour.
    #[test]
    fn densely_double_clipped_patch_turns_neutral() {
        let (w, h) = (96usize, 64usize);
        let (mut data, clipped) = brass_scene(w, h, true);
        crate::highlight_rebuild::set_enabled_merrill(true);
        let mut input = x3f_core::HighlightInput { data: &mut data, width: w, height: h, row_stride: 3 * w, clipped: &clipped, valid: [0, 0, w - 1, h - 1], threshold: 30000.0, repaired: None };
        super::hook(&mut input);
        let (cx, cy) = (72usize, 32usize);
        assert_eq!(clipped[cy * w + cx], 0b110);
        let p = &data[3 * (cy * w + cx)..][..3];
        assert!(p.iter().all(|v| (v - p[0]).abs() < 1e-3 * p[0]), "{p:?}");
    }

    #[test]
    fn multi_clipped_counts_marks_and_levels() {
        let clip = [19000.0, 8600.0, 5000.0];
        assert!(super::multi_clipped(0b110, [10000.0, 100.0, 100.0], clip));
        assert!(super::multi_clipped(0b100, [10000.0, 8600.0, 100.0], clip));
        assert!(!super::multi_clipped(0b100, [10000.0, 8000.0, 5000.0], clip));
    }

    #[test]
    fn box_share_of_constant_is_constant() {
        let v = vec![1.0f32; 30];
        assert!(super::box_share(&v, 6, 5, 2).iter().all(|s| (s - 1.0).abs() < 1e-6));
        let mut v = vec![0.0f32; 25];
        v[12] = 1.0;
        let s = super::box_share(&v, 5, 5, 1);
        assert!((s[12] - 1.0 / 9.0).abs() < 1e-6 && s[0] == 0.0);
    }
}
