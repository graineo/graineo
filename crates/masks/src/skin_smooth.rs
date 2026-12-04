//! "Haut glätten": smooths skin inside a mask by damping the fine detail scales of the brightness, while the finest
//! scale (pores) is kept as far as the user asks.
//!
//! The brightness (log2 of the Rec.709 luminance) is split into detail bands with Gaussian-like low passes (three box
//! passes each) whose sizes follow the short edge of the whole image, so preview, crop and export agree:
//! band 0 (finest, pores) = L − G0, the skin texture and unevenness = G0 − G3, the rest = G3.
//! Strong edges (eyes, brows, lips, the outline of the face) are protected by an edge map: the local amount of
//! detail |L − G3|, spread over the reach of the coarsest low pass, gives `protect = exp(−(E/t)²)`; skin with its
//! small fluctuations gets nearly 1, the surroundings of an edge nearly 0, so the smoothing makes no halos there.
//! Removed: `protect × (smooth × (1 − pores) × band 0 + smooth × (G0 − G3))`.
//! The change is one gain per pixel on all three channels, so hue and saturation stay exactly as they were.
//!
//! The same code runs behind the processor and the GPU path (the GPU does the rest of the layer), so both agree.
use rayon::prelude::*;

/// Number of low passes.
const LEVELS: usize = 4;
/// Box radius of each low pass as a fraction of the short image edge.
const SCALES: [f32; LEVELS] = [0.0006, 0.0015, 0.003, 0.006];
/// Edge threshold in stops of the spread detail amount: well above it, nothing is smoothed.
const THRESHOLD: f32 = 0.25;
/// Box passes per low pass (three: close to a Gaussian).
const PASSES: usize = 3;

/// Box radii of the low passes for an image whose short edge is `short`, in pixels and fractional: the filter sizes
/// follow the image exactly, also in a small preview where they fall below one pixel (a radius 0.6 is a box of one
/// full pixel plus 0.6 of each neighbour). Rounding to whole pixels made the preview smooth relatively more than the
/// export.
pub(crate) fn radii(short: usize) -> [f32; LEVELS] {
    SCALES.map(|f| short as f32 * f)
}

/// Pixels the filter reads around a pixel (margin of a crop, see `correction::margin`): the coarsest low pass and
/// the spread of the edge map.
pub(crate) fn reach(short: usize) -> usize {
    2 * PASSES * (radii(short)[LEVELS - 1].ceil() as usize + 1)
}

/// Applies the smoothing to `data` (linear RGB, `w × h`) with the mask `weights` (already scaled by the strength of
/// the layer). `short`: the short edge of the whole image (filter sizes). `smooth`, `pores`: 0…1.
#[cfg(test)]
pub(crate) fn apply(data: &[f32], w: usize, h: usize, weights: &[f32], short: usize, smooth: f32, pores: f32) -> Vec<f32> {
    let mut out = data.to_vec();
    apply_in_place(&mut out, w, h, weights, 1.0, short, smooth, pores);
    out
}

/// [`apply`] on `out` itself (no copy of the picture); the weights are scaled by `amount` on the fly (the same
/// product as weights scaled before).
#[allow(clippy::too_many_arguments)]
fn apply_in_place(out: &mut [f32], w: usize, h: usize, weights: &[f32], amount: f32, short: usize, smooth: f32, pores: f32) {
    if smooth <= 0.0 || w == 0 || h == 0 {
        return;
    }
    // only the box around the mask (plus the reach of the filters) is computed; outside nothing changes. The filters
    // clamp at the image edge, so a box that reaches it gives the same values as the whole image.
    let Some([x0, y0, x1, y1]) = bounds(weights, w, h) else {
        return;
    };
    let m = reach(short);
    let (bx0, by0) = (x0.saturating_sub(m), y0.saturating_sub(m));
    let (bx1, by1) = ((x1 + m + 1).min(w), (y1 + m + 1).min(h));
    let (bw, bh) = (bx1 - bx0, by1 - by0);
    let lum: Vec<f32> = (0..bw * bh)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (bx0 + i % bw, by0 + i / bw);
            let p = &out[(y * w + x) * 3..(y * w + x) * 3 + 3];
            crate::luma(p).max(1e-6).log2()
        })
        .collect();
    let r = radii(short);
    let g0 = gauss(&lum, bw, bh, r[0]);
    let g3 = gauss(&lum, bw, bh, r[LEVELS - 1]);
    let detail: Vec<f32> = lum.par_iter().zip(&g3).map(|(l, g)| (l - g).abs()).collect();
    let edges = gauss(&detail, bw, bh, r[LEVELS - 1]);
    let fine = smooth * (1.0 - pores.clamp(0.0, 1.0));
    out.par_chunks_mut(w * 3).enumerate().skip(by0).take(bh).for_each(|(y, row)| {
        for x in bx0..bx1 {
            let wgt = weights[y * w + x];
            let wgt = if amount == 1.0 { wgt } else { wgt * amount };
            if wgt <= 0.0 {
                continue;
            }
            let i = (y - by0) * bw + (x - bx0);
            // removed brightness (stops), away from strong edges
            let e = edges[i] / THRESHOLD;
            let protect = (-e * e).exp();
            let removed = protect * (fine * (lum[i] - g0[i]) + smooth * (g0[i] - g3[i]));
            let gain = (-removed).exp2();
            for c in 0..3 {
                let v = row[x * 3 + c];
                row[x * 3 + c] = v + wgt * (v * gain - v);
            }
        }
    });
}

/// The smoothing of one layer on the picture it sees (`data`, `w`×`h`, a crop `view` of the whole), in place: the
/// weights of its mask (with the refined edge) times its strength. Returns the weights (without the strength) when
/// the layer's other sliders may use them again: only when they do not depend on the picture
/// ([`crate::Layer::weights_follow_image`]), since those sliders see the smoothed picture.
pub(crate) fn layer_in_place(data: &mut [f32], w: usize, h: usize, layer: &crate::Layer, view: crate::View) -> crate::Result<Option<Vec<f32>>> {
    let weights = layer.weights(crate::Image::new(w, h, data)?, view)?;
    let a = &layer.adjustments;
    apply_in_place(data, w, h, &weights, layer.amount, view.short(), a.skin_smooth, a.skin_pores);
    Ok((!layer.weights_follow_image()).then_some(weights))
}

/// Smallest box `[x0, y0, x1, y1]` (inclusive) of the weights above 0; `None`: the mask is empty.
fn bounds(weights: &[f32], w: usize, h: usize) -> Option<[usize; 4]> {
    let rows: Vec<Option<(usize, usize)>> = weights
        .par_chunks(w)
        .map(|row| {
            let first = row.iter().position(|&v| v > 0.0)?;
            let last = row.iter().rposition(|&v| v > 0.0)?;
            Some((first, last))
        })
        .collect();
    let y0 = rows.iter().position(Option::is_some)?;
    let y1 = rows.iter().rposition(Option::is_some)?;
    let x0 = rows.iter().flatten().map(|r| r.0).min()?;
    let x1 = rows.iter().flatten().map(|r| r.1).max()?;
    debug_assert!(y1 < h);
    Some([x0, y0, x1, y1])
}

/// Three box passes of radius `r` (separable, edges clamped).
fn gauss(data: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let mut v = data.to_vec();
    for _ in 0..PASSES {
        v = rows(&v, w, h, r);
        v = transpose(&v, w, h);
        v = rows(&v, h, w, r);
        v = transpose(&v, h, w);
    }
    v
}

/// Whole taps `n` and edge weight `a` of a box with fractional radius `r`: the weight is chosen so the box has the
/// variance of a continuous box of that radius, r(r + 1)/3 (exact for whole radii, where a = 0), so the blur scales
/// with the image (a quarter-size image with a quarter radius blurs alike).
fn fractional_taps(r: f32) -> (isize, f64) {
    let r = r.max(0.0) as f64;
    let n = r.floor();
    let v = r * (r + 1.0) / 3.0;
    let s = n * (n + 1.0) * (2.0 * n + 1.0) / 3.0;
    let a = ((v * (2.0 * n + 1.0) - s) / (2.0 * (n + 1.0).powi(2) - 2.0 * v)).clamp(0.0, 1.0);
    (n as isize, a)
}

/// Box filter along the rows with a fractional radius `r` = n + a: the full taps −n…n plus the two taps ±(n+1) with
/// weight a ([`fractional_taps`]); f64 running sums.
fn rows(data: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let mut out = vec![0.0; w * h];
    let (n, a) = fractional_taps(r);
    let norm = (2 * n + 1) as f64 + 2.0 * a;
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &data[y * w..(y + 1) * w];
        let at = |x: isize| src[x.clamp(0, w as isize - 1) as usize] as f64;
        let mut sum = 0.0f64;
        for dx in -n..=n {
            sum += at(dx);
        }
        for (x, o) in row.iter_mut().enumerate() {
            let x = x as isize;
            let edge = if a > 0.0 { a * (at(x - n - 1) + at(x + n + 1)) } else { 0.0 };
            *o = ((sum + edge) / norm) as f32;
            sum += at(x + n + 1) - at(x - n);
        }
    });
    out
}

fn transpose(data: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0; w * h];
    out.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        for (y, o) in col.iter_mut().enumerate() {
            *o = data[y * w + x];
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small deterministic noise in −1…1.
    fn noise(i: usize) -> f32 {
        let mut x = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
        x ^= x >> 29;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 32;
        (x as f64 / u64::MAX as f64 * 2.0 - 1.0) as f32
    }

    /// Synthetic skin: a skin tone with single-pixel pores (fine) and blotches of a few pixels (medium unevenness).
    pub(crate) fn skin(w: usize, h: usize) -> Vec<f32> {
        let base = [0.42f32, 0.27, 0.20];
        let mut v = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let pore = 0.06 * noise(y * w + x);
                let blotch = 0.10 * ((x as f32 * 0.35).sin() * (y as f32 * 0.29).cos());
                let g = (pore + blotch).exp2();
                v.extend(base.iter().map(|c| c * g));
            }
        }
        v
    }

    fn lum(d: &[f32], w: usize, x: usize, y: usize) -> f32 {
        crate::luma(&d[(y * w + x) * 3..(y * w + x) * 3 + 3]).log2()
    }

    /// Energy (mean square) of the finest band and of the medium bands in a window.
    fn energies(d: &[f32], w: usize, h: usize, short: usize) -> (f64, f64) {
        let l: Vec<f32> = (0..w * h).map(|i| lum(d, w, i % w, i / w)).collect();
        let r = radii(short);
        let g0 = gauss(&l, w, h, r[0]);
        let g3 = gauss(&l, w, h, r[3]);
        let (mut fine, mut mid, mut n) = (0.0f64, 0.0f64, 0.0f64);
        for y in 30..h - 30 {
            for x in 30..w - 30 {
                let i = y * w + x;
                fine += ((l[i] - g0[i]) as f64).powi(2);
                mid += ((g0[i] - g3[i]) as f64).powi(2);
                n += 1.0;
            }
        }
        (fine / n, mid / n)
    }

    /// Scale-true: the same skin rendered at full size and at a quarter (preview) loses the same share of its medium
    /// unevenness; the filter sizes are not rounded up to whole pixels in the small image.
    #[test]
    fn preview_and_full_size_smooth_alike() {
        assert_eq!(radii(1000), [0.6, 1.5, 3.0, 6.0]);
        // smooth blotches (no pores) on a coarse grid, downsampled by 4 for the preview
        let blotches = |w: usize, h: usize, s: f32| -> Vec<f32> {
            let mut v = Vec::with_capacity(w * h * 3);
            for y in 0..h {
                for x in 0..w {
                    let g = (0.12 * ((x as f32 * 0.09 * s).sin() * (y as f32 * 0.07 * s).cos())).exp2();
                    v.extend([0.42f32 * g, 0.27 * g, 0.20 * g]);
                }
            }
            v
        };
        let ratio = |w: usize, h: usize, s: f32| {
            let img = blotches(w, h, s);
            let ones = vec![1.0; w * h];
            let out = apply(&img, w, h, &ones, w.min(h), 0.6, 1.0);
            let var = |d: &[f32]| {
                let l: Vec<f64> = (0..w * h).map(|i| lum(d, w, i % w, i / w) as f64).collect();
                let m = l.iter().sum::<f64>() / l.len() as f64;
                l.iter().map(|v| (v - m).powi(2)).sum::<f64>() / l.len() as f64
            };
            var(&out) / var(&img)
        };
        let full = ratio(1600, 1200, 1.0);
        let preview = ratio(400, 300, 4.0);
        assert!((full - preview).abs() < 0.08, "variance kept: full {full:.3}, preview {preview:.3}");
    }

    #[test]
    fn smooths_medium_bands_and_keeps_pores_by_slider() {
        let (w, h) = (160, 160);
        let short = 1000;
        let img = skin(w, h);
        let ones = vec![1.0; w * h];
        let (f0, m0) = energies(&img, w, h, short);
        let keep = apply(&img, w, h, &ones, short, 1.0, 1.0);
        let (f1, m1) = energies(&keep, w, h, short);
        let drop = apply(&img, w, h, &ones, short, 1.0, 0.0);
        let (f2, m2) = energies(&drop, w, h, short);
        // medium unevenness clearly reduced either way
        assert!(m1 < 0.3 * m0, "medium {m0} -> {m1}");
        assert!(m2 < 0.3 * m0, "medium {m0} -> {m2}");
        // pores kept with "Poren erhalten" 1 (within 20 %: at this image size the finest low pass is 0.6 px, not a
        // whole pixel, so a little of the pore band falls into the smoothed medium band), removed with 0
        assert!((f1 / f0 - 1.0).abs() < 0.2, "fine kept {f0} -> {f1}");
        assert!(f2 < 0.3 * f0, "fine removed {f0} -> {f2}");
        // half way in between
        let half = apply(&img, w, h, &ones, short, 1.0, 0.5);
        let (f3, _) = energies(&half, w, h, short);
        assert!(f3 < f1 && f3 > f2, "{f2} < {f3} < {f1}");
    }

    #[test]
    fn acts_only_inside_the_mask() {
        let (w, h) = (120, 80);
        let img = skin(w, h);
        // left half masked, a soft band in the middle
        let weights: Vec<f32> = (0..w * h).map(|i| ((50.0 - (i % w) as f32) / 10.0).clamp(0.0, 1.0)).collect();
        let out = apply(&img, w, h, &weights, 1000, 1.0, 0.0);
        for i in 0..w * h {
            if weights[i] == 0.0 {
                assert_eq!(&out[i * 3..i * 3 + 3], &img[i * 3..i * 3 + 3]);
            }
        }
        assert!(out.iter().zip(&img).any(|(a, b)| a != b));
        // empty mask or no smoothing: bit for bit the input
        assert_eq!(apply(&img, w, h, &vec![0.0; w * h], 1000, 1.0, 0.0), img);
        assert_eq!(apply(&img, w, h, &weights, 1000, 0.0, 0.0), img);
    }

    #[test]
    fn keeps_hue_and_strong_edges() {
        let (w, h) = (120, 60);
        // two skin tones with a step of 2 stops (an edge such as an eyebrow) plus pores
        let mut img = skin(w, h);
        for y in 0..h {
            for x in 60..w {
                for c in 0..3 {
                    img[(y * w + x) * 3 + c] *= 0.25;
                }
            }
        }
        let ones = vec![1.0; w * h];
        let out = apply(&img, w, h, &ones, 1000, 1.0, 0.0);
        for i in 0..w * h {
            let (p, q) = (&img[i * 3..i * 3 + 3], &out[i * 3..i * 3 + 3]);
            // one gain for all three channels: ratios (hue, saturation) unchanged
            let g = q[0] / p[0];
            assert!((q[1] / p[1] - g).abs() < 1e-4 && (q[2] / p[2] - g).abs() < 1e-4);
        }
        // the step stays: mean brightness 6 pixels left and right of it differs by about 2 stops as before
        let mean = |d: &[f32], x: usize| (10..h - 10).map(|y| lum(d, w, x, y)).sum::<f32>() / (h - 20) as f32;
        let before = mean(&img, 54) - mean(&img, 66);
        let after = mean(&out, 54) - mean(&out, 66);
        assert!((before - after).abs() < 0.1, "edge {before} -> {after}");
        // and right at the edge the pixels next to it keep their contrast
        let step_before = mean(&img, 59) - mean(&img, 60);
        let step_after = mean(&out, 59) - mean(&out, 60);
        assert!(step_after > 0.85 * step_before, "step {step_before} -> {step_after}");
    }

    #[test]
    fn crop_of_the_box_matches_the_whole() {
        // a small mask in the middle: the result equals a run on a larger image with the same mask
        let (w, h) = (200, 150);
        let img = skin(w, h);
        let mut weights = vec![0.0; w * h];
        for y in 60..90 {
            for x in 80..120 {
                weights[y * w + x] = 1.0;
            }
        }
        let out = apply(&img, w, h, &weights, 1000, 0.8, 0.4);
        // reference: the same smoothing computed without the box (every pixel masked, then blended by hand)
        let all = apply(&img, w, h, &vec![1.0; w * h], 1000, 0.8, 0.4);
        for y in 60..90 {
            for x in 80..120 {
                for c in 0..3 {
                    let i = (y * w + x) * 3 + c;
                    assert!((out[i] - all[i]).abs() <= 1e-6 * all[i].abs().max(1.0), "{x},{y}");
                }
            }
        }
    }
}
