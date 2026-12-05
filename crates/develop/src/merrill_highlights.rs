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
//!    coloured one (a red petal: its smallest layer stays low) keeps its colour; and where nothing is measurable (the
//!    bottom layer clipped as well, or every layer at its clip level), by the share of such pixels in a 9 × 9 window. The pixel glides towards
//!    its bottom layer (neutral at its level).
//!
//! Without the rebuild the frontend's own steps run unchanged (the hook returns `false`).

use rayon::prelude::*;
use std::cell::RefCell;

/// Weight of the rebuilt areas (valid rectangle: width, height, values) of the last hook call on this thread: `None`
/// before a call, `Some(None)` when nothing was rebuilt.
pub type Capture = Option<Option<(usize, usize, std::sync::Arc<Vec<f32>>)>>;

thread_local! {
    static CAPTURE: RefCell<Capture> = const { RefCell::new(None) };
}

/// Clears the weight of the last call (before developing a photo on this thread).
pub fn clear_capture() {
    CAPTURE.with(|c| *c.borrow_mut() = None);
}

/// The weight of the hook call since [`clear_capture`] in the coordinates of a working image of `width × height`
/// (the active area: the valid rectangle shrunk evenly on both sides). `None`: the hook did not run (rebuild off).
pub fn take_capture(width: usize, height: usize) -> Option<Option<crate::highlight_post::Weight>> {
    weight_of(&take_raw(), width, height)
}

/// The capture of the hook call since [`clear_capture`] as it is (kept with a preparation, see
/// [`crate::merrill_source`]), cleared on this thread.
pub fn take_raw() -> Capture {
    CAPTURE.with(|c| c.borrow_mut().take())
}

/// [`take_capture`] of a kept capture.
pub fn weight_of(capture: &Capture, width: usize, height: usize) -> Option<Option<crate::highlight_post::Weight>> {
    let c = capture.as_ref()?;
    Some(c.as_ref().and_then(|(w, h, v)| {
        let (w, h) = (*w, *h);
        let (ox, oy) = (w.checked_sub(width)? / 2, h.checked_sub(height)? / 2);
        let mut data = vec![0f32; width * height];
        data.par_chunks_mut(width).enumerate().for_each(|(y, row)| row.copy_from_slice(&v[(y + oy) * w + ox..(y + oy) * w + ox + width]));
        Some(crate::highlight_post::Weight { width, height, data })
    }))
}

/// Registers the hook in the frontend (once; the hook itself checks whether the rebuild is on).
pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| x3f_core::set_highlight_hook(Some(hook)));
}

/// Percentile of the marked values taken as the clip level of a layer.
const LEVEL_PERCENTILE: f64 = 0.02;
/// Width of the neutral ramp of step 3 (counts above the threshold).
const NEUTRAL_WIDTH: f64 = 1000.0;
/// Radius of the window of step 3 (pixels).
const NEUTRAL_RADIUS: usize = 4;

fn hook(input: &mut x3f_core::HighlightInput<'_>) -> bool {
    if !crate::highlight_rebuild::enabled_merrill() {
        return false;
    }
    let t0 = std::time::Instant::now();
    let [left, top, right, bottom] = input.valid;
    let (w, h) = (right + 1 - left, bottom + 1 - top);
    if w < 4 || h < 4 {
        return false;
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
                CAPTURE.with(|c| *c.borrow_mut() = Some(None));
                return true;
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
        level[c] = if v.len() < 16 {
            // never clipped: above every value
            layers[c].par_iter().copied().reduce(|| 0.0, f32::max) * 2.0 + 1.0
        } else {
            let k = ((v.len() as f64 * LEVEL_PERCENTILE) as usize).min(v.len() - 1);
            v.select_nth_unstable_by(k, f32::total_cmp);
            v[k]
        };
    }
    let sat = level.map(|l| l / crate::highlight_rebuild::CLIP_SHARE);
    // nothing measurable in a pixel: its bottom layer is marked clipped, or every layer stands at its clip level (the
    // rebuild of step 2 needs a guide layer below its level and leaves such a pixel alone); taken before step 2
    let clip = sat.map(|s| s * crate::highlight_rebuild::CLIP_SHARE);
    let unmeasured: Vec<f32> = (0..w * h).into_par_iter().map(|i| f32::from(u8::from(unmeasured(bits(i % w, i / w), [layers[0][i], layers[1][i], layers[2][i]], clip)))).collect();
    let t_prep = t0.elapsed();
    // 2. top, then middle layer
    let variant = crate::highlight_rebuild::variant();
    // no grey floor here: the image-wide fit below is the floor of the top layer, and a grey floor whitened bright
    // yellow surfaces (stamens of a zinnia) without helping white ones
    let neutral = None;
    let top_out = crate::highlight_rebuild::rebuild_layer_with(&mut layers, w, h, sat, 2, variant, false, neutral);
    // the global fit as a floor of the rebuilt top layer: the gradient-domain fill takes its level from the border of
    // a blown area, which is often another surface (a white bird against a darker fence, a blown sky above a wall);
    // its level stays near the clip there and the area turned yellow. The fit of the whole image never lies below.
    if let Some(o) = top_out.as_ref() {
        let k = o.stats.weights;
        for &(i, wt) in &o.weight {
            let i = i as usize;
            let g = k[0] * layers[0][i] + k[1] * layers[1][i];
            layers[2][i] = layers[2][i].max(layers[2][i] + wt * (g - layers[2][i]));
        }
    }
    let mid_out = crate::highlight_rebuild::rebuild_layer_with(&mut layers, w, h, sat, 1, variant, false, neutral);
    let t_rebuild = t0.elapsed();
    // 3. neutral where nothing is measurable
    let share = box_share(&unmeasured, w, h, NEUTRAL_RADIUS);
    let threshold = input.threshold;
    input.data.par_chunks_mut(stride).skip(top).take(h).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let i = y * w + x;
            let p = 3 * (x + left);
            let lo = layers[0][i].min(layers[1][i]).min(layers[2][i]) as f64;
            let r = ((lo - threshold) / NEUTRAL_WIDTH).clamp(0.0, 1.0);
            let t = share[i].max((r * r * (3.0 - 2.0 * r)) as f32);
            for c in 0..3 {
                let v = layers[c][i];
                row[p + c] = v + t * (layers[0][i] - v);
            }
        }
    });
    // weight of the rebuilt areas for the sliders ([`crate::highlight_post`])
    let mut weight: Option<Vec<f32>> = None;
    for o in [top_out.as_ref(), mid_out.as_ref()].into_iter().flatten() {
        let wv = weight.get_or_insert_with(|| vec![0f32; w * h]);
        for &(i, wt) in &o.weight {
            wv[i as usize] = wv[i as usize].max(wt);
        }
    }
    CAPTURE.with(|c| *c.borrow_mut() = Some(weight.map(|v| (w, h, std::sync::Arc::new(v)))));
    if std::env::var_os("X3F_HL_DEBUG").is_some() {
        eprintln!(
            "Merrill highlight rebuild: levels {level:?}, top {:?}, middle {:?}, {:.2?} (prepare {t_prep:.2?}, rebuild {:.2?}, neutral {:.2?})",
            top_out.as_ref().map(|o| &o.stats),
            mid_out.as_ref().map(|o| &o.stats),
            t0.elapsed(),
            t_rebuild - t_prep,
            t0.elapsed() - t_rebuild
        );
    }
    true
}

/// Step 3: does pixel `px` (layers bottom, middle, top; clip bits `bits`) carry nothing measurable? Its bottom layer is
/// marked clipped, or every layer stands at or above its clip level `clip` (the level is a low percentile of the
/// marked values, so a layer above it is clipped even where the camera did not mark it). Step 2 rebuilds a layer only
/// from a guide below its level; without this second case a blown sky whose bottom layer lay just above its level
/// but unmarked kept its clipped middle and top layers at their clip values: strongly magenta after the colour matrix.
fn unmeasured(bits: u8, px: [f32; 3], clip: [f32; 3]) -> bool {
    bits & 1 != 0 || px.iter().zip(clip).all(|(v, c)| *v >= c)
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
    fn box_share_of_constant_is_constant() {
        let v = vec![1.0f32; 30];
        assert!(super::box_share(&v, 6, 5, 2).iter().all(|s| (s - 1.0).abs() < 1e-6));
        let mut v = vec![0.0f32; 25];
        v[12] = 1.0;
        let s = super::box_share(&v, 5, 5, 1);
        assert!((s[12] - 1.0 / 9.0).abs() < 1e-6 && s[0] == 0.0);
    }
}
