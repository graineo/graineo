//! graineo addition: highlight reconstruction of our own for the Merrill float frontend.
//!
//! Colour propagation, after the idea of RawTherapee's "Color propagation" highlight
//! reconstruction (E. Martinec, GPL-3.0): the colour of a clipped area is continued from the
//! unclipped surroundings by blurring, not looked up anywhere.
//!
//! 1. A camera-marked clipped sample counts only if a neighbour in the same layer is marked too.
//! 2. Reference is the bottom layer (it clips last). For the middle and top layer the ratio
//!    layer/bottom of unclipped pixels is averaged over growing square windows (8, 32, 128, 512 px),
//!    weighted by the brightness of the pixel; the smallest window with enough weight is used.
//! 3. A clipped sample becomes `max(value, bottom · ratio)`; pixels whose bottom layer is clipped
//!    as well are left to step 4.
//! 4. A soft desaturation towards the bottom layer. Weight: the larger of the pixel brightness
//!    (see [`highlight_brightness`]; smoothstep over 1000 counts above the threshold) and ¾ of a
//!    feathered clip mask (share of clipped pixels in a 9×9 window), so that blown areas end up
//!    neutral.
//!
//! No table indexed by colour ratios, no donor statistics per hue, no test of the reconstructed
//! value against a threshold, no choice between reconstruction and neutralisation (both always run,
//! one after the other).

use rayon::prelude::*;

use super::{HighlightRestoration, HighlightStats};
use crate::{Control, Error, Result};

/// Block size of the ratio grid.
const BLOCK: usize = 8;
/// Window radii in blocks (8, 32, 128, 512 px half-width).
const RADII: [usize; 4] = [1, 4, 16, 64];

impl HighlightRestoration {
    /// Highlight reconstruction (see the module documentation); `sat` is cleaned in place.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn restore_own(
        &self,
        data: &mut [f32],
        width: usize,
        height: usize,
        row_stride: usize,
        sat: &mut [u8],
        valid: [i32; 4],
        hook: Option<super::HighlightHook>,
        repaired: Option<&[u8]>,
        control: Control<'_>,
    ) -> Result<(HighlightStats, super::HighlightCapture)> {
        control.check()?;
        if width < 4 || height < 4 {
            return Err(Error::InvalidData("invalid Merrill highlight image size"));
        }
        if sat.len() != width * height * 3 {
            return Err(Error::InvalidData("invalid Merrill highlight map size"));
        }
        if row_stride < width * 3 || data.len() < row_stride * (height - 1) + width * 3 {
            return Err(Error::InvalidData("invalid Merrill highlight image layout"));
        }
        let (left, top, right, bottom) = (valid[0], valid[1], valid[2], valid[3]);
        if left < 0 || top < 0 || right < left || bottom < top || right as usize >= width || bottom as usize >= height {
            return Err(Error::InvalidData("invalid Merrill highlight rectangle"));
        }
        let mut stats = HighlightStats::default();
        let (left, top, right, bottom) = (left as usize, top as usize, right as usize, bottom as usize);

        let threshold = self.threshold();
        // graineo addition: a reconstruction registered by the application replaces the steps below; it gets every mark
        // of the camera (a glint of one pixel is clipped, too)
        if let Some(hook) = hook {
            let clipped: Vec<u8> = sat.par_chunks_exact(3).map(|s| (0..3).fold(0, |bits, c| bits | u8::from(s[c] != 0) << c)).collect();
            let mut input = super::HighlightInput { data, width, height, row_stride, clipped: &clipped, valid: [left, top, right, bottom], threshold, repaired };
            if let Some(capture) = hook(&mut input) {
                return Ok((stats, Some(capture)));
            }
        }
        // 1. Clipped = marked and a marked 8-neighbour in the same layer.
        let clipped = clean_saturation(sat, width, height, &mut stats);
        let mask = feathered_mask(&clipped, width, height);
        if clipped.iter().any(|&b| b & 0b110 != 0) {
            control.check()?;
            // 2. Ratio grid: per block the brightness-weighted sums of layer/bottom over unclipped pixels.
            let (bw, bh) = (width.div_ceil(BLOCK), height.div_ceil(BLOCK));
            let blocks: Vec<[f64; 3]> = (0..bh)
                .into_par_iter()
                .flat_map_iter(|by| {
                    let data = &*data;
                    let clipped = &clipped;
                    (0..bw).map(move |bx| {
                        let mut s = [0.0_f64; 3]; // weight, weight·r1, weight·r2
                        for y in by * BLOCK..((by + 1) * BLOCK).min(height) {
                            if y < top || y > bottom {
                                continue;
                            }
                            for x in bx * BLOCK..((bx + 1) * BLOCK).min(width) {
                                if x < left || x > right || clipped[y * width + x] != 0 {
                                    continue;
                                }
                                let p = &data[y * row_stride + 3 * x..y * row_stride + 3 * x + 3];
                                let b = f64::from(p[0]);
                                if b <= 1.0 {
                                    continue;
                                }
                                // brighter pixels tell more about the colour of the light
                                let w = (b / threshold).clamp(0.0, 1.0).powi(2);
                                s[0] += w;
                                s[1] += w * f64::from(p[1]) / b;
                                s[2] += w * f64::from(p[2]) / b;
                            }
                        }
                        s
                    })
                })
                .collect();
            // Summed-area table of the grid
            let mut sum = vec![[0.0_f64; 3]; (bw + 1) * (bh + 1)];
            for by in 0..bh {
                let mut row = [0.0_f64; 3];
                for bx in 0..bw {
                    for k in 0..3 {
                        row[k] += blocks[by * bw + bx][k];
                        sum[(by + 1) * (bw + 1) + bx + 1][k] = sum[by * (bw + 1) + bx + 1][k] + row[k];
                    }
                }
            }
            let window = |bx: usize, by: usize, r: usize| -> [f64; 3] {
                let (x0, y0) = (bx.saturating_sub(r), by.saturating_sub(r));
                let (x1, y1) = ((bx + r + 1).min(bw), (by + r + 1).min(bh));
                let at = |x: usize, y: usize| sum[y * (bw + 1) + x];
                let (a, b, c, d) = (at(x1, y1), at(x0, y1), at(x1, y0), at(x0, y0));
                std::array::from_fn(|k| a[k] - b[k] - c[k] + d[k])
            };
            // Ratio per block: smallest window with enough weight (a quarter of its pixels at full weight)
            let ratio: Vec<Option<[f32; 2]>> = (0..bh * bw)
                .into_par_iter()
                .map(|i| {
                    let (bx, by) = (i % bw, i / bw);
                    for r in RADII {
                        let s = window(bx, by, r);
                        // enough weight: 2 % of the window at full weight
                        let need = 0.02 * ((2 * r + 1) * BLOCK).pow(2) as f64;
                        if s[0] > need.max(4.0) {
                            return Some([(s[1] / s[0]) as f32, (s[2] / s[0]) as f32]);
                        }
                    }
                    None
                })
                .collect();
            control.check()?;
            // 3. Fill clipped middle/top samples from the bottom layer and the propagated ratio.
            let filled: usize = data
                .par_chunks_mut(row_stride)
                .enumerate()
                .filter(|(y, _)| (top..=bottom).contains(y))
                .map(|(y, row)| {
                    let mut n = 0;
                    for x in left..=right {
                        let bits = clipped[y * width + x];
                        if bits & 0b110 == 0 || bits & 1 != 0 {
                            continue;
                        }
                        let Some(r) = ratio[(y / BLOCK) * bw + x / BLOCK] else { continue };
                        let p = &mut row[3 * x..3 * x + 3];
                        for c in 1..3 {
                            if bits & (1 << c) != 0 {
                                let estimate = (p[0] * r[c - 1]).min(32767.0);
                                if estimate > p[c] {
                                    p[c] = estimate;
                                    n += 1;
                                }
                            }
                        }
                    }
                    n
                })
                .sum();
            stats.dense_pixels = filled as u32;
            stats.occupied = ratio.iter().filter(|r| r.is_some()).count() as u32;
            if std::env::var_os("X3F_HL_DEBUG").is_some() {
                let mut n = [0usize; 8];
                for &b in &clipped {
                    n[b as usize] += 1;
                }
                eprintln!("highlights own: threshold {threshold} filled {filled} clip patterns {n:?}");
            }
        }
        control.check()?;
        // 4. Desaturation by brightness and the feathered clip mask.
        self.desaturate(data, width, row_stride, &mask, &clipped, [left, top, right, bottom]);
        Ok((stats, None))
    }

    /// Glide towards the bottom layer: weight = max(smoothstep of [`highlight_brightness`] over
    /// 1000 counts above the threshold, ¾ · feathered clip mask).
    #[allow(clippy::too_many_arguments)]
    fn desaturate(
        &self,
        data: &mut [f32],
        width: usize,
        row_stride: usize,
        mask: &[f32],
        clipped: &[u8],
        rect: [usize; 4],
    ) {
        let [left, top, right, bottom] = rect;
        let threshold = self.threshold();
        data.par_chunks_mut(row_stride).enumerate().filter(|(y, _)| (top..=bottom).contains(y)).for_each(|(y, row)| {
            let row = &mut row[..width * 3];
            for x in left..=right {
                let p = &mut row[3 * x..3 * x + 3];
                let hi = highlight_brightness([p[0], p[1], p[2]], clipped[y * width + x]);
                let t = ((hi - threshold) / 1000.0).clamp(0.0, 1.0);
                let w = (t * t * (3.0 - 2.0 * t)).max(0.75 * f64::from(mask[y * width + x]));
                if w <= 0.0 {
                    continue;
                }
                let anchor = f64::from(p[0]);
                for v in p.iter_mut() {
                    *v = ((1.0 - w) * f64::from(*v) + w * anchor) as f32;
                }
            }
        });
    }
}

/// Weight of the smallest layer in [`highlight_brightness`] (the colour part counts with
/// `1 − GREY_WEIGHT`). Chosen from measurements on bright coloured flowers and lights: values from
/// 0.18 to 0.22 serve equally well; outside that range the worst colour errors grow quickly.
const GREY_WEIGHT: f64 = 0.2;

/// Brightness that drives the highlight desaturation of one pixel (`layers` after filling,
/// `clip_bits` = clipped layers of this pixel, bit c = layer c).
///
/// The pixel is split into a grey part (the smallest layer) and a colour part (largest − smallest),
/// as in HSV/HSL. The brightness is the grey part plus 80 % of the colour part, i.e.
/// `0.8 · largest + 0.2 · smallest`: a pixel is neutralised once it is bright as a whole, not
/// already when a single layer stands high because the colour is strong (bright red petals, coloured
/// lights). Where a layer of this pixel is clipped, its colour is only an estimate; there the
/// cautious measure, the largest layer, is kept.
pub(super) fn highlight_brightness(layers: [f32; 3], clip_bits: u8) -> f64 {
    let [a, b, c] = layers.map(f64::from);
    let largest = a.max(b).max(c);
    if clip_bits != 0 {
        return largest;
    }
    let smallest = a.min(b).min(c);
    largest - GREY_WEIGHT * (largest - smallest)
}

/// Step 1 of both reconstructions: a camera-marked clipped sample counts only if a neighbour in the
/// same layer is marked too. Cleans `sat` in place and returns the clip bits per pixel (bit c = layer c).
pub(super) fn clean_saturation(sat: &mut [u8], width: usize, height: usize, stats: &mut HighlightStats) -> Vec<u8> {
    // graineo: written by rows in parallel, the count as a reduction. Camera marks are sparse: rows without any mark
    // (found with one vectorised read per row) keep zero clip bits and need no rewrite, so only marked rows and their
    // neighbours are visited – the same result as visiting every pixel.
    let marked: Vec<bool> = sat.par_chunks(3 * width).map(|row| row.iter().any(|&s| s != 0)).collect();
    let mut clipped = vec![0u8; width * height];
    if !marked.iter().any(|&m| m) {
        return clipped;
    }
    {
        let sat = &*sat;
        clipped.par_chunks_mut(width).enumerate().for_each(|(y, out)| {
            if y == 0 || y + 1 >= height || !marked[y] {
                return;
            }
            for x in 1..width.saturating_sub(1) {
                let mut bits = 0u8;
                for c in 0..3 {
                    if sat[3 * (y * width + x) + c] == 0 {
                        continue;
                    }
                    let mut any = false;
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            if dx != 0 || dy != 0 {
                                let n = (y as i32 + dy) as usize * width + (x as i32 + dx) as usize;
                                any |= sat[3 * n + c] != 0;
                            }
                        }
                    }
                    if any {
                        bits |= 1 << c;
                    }
                }
                out[x] = bits;
            }
        });
    }
    let removed: u64 = sat
        .par_chunks_mut(3 * width)
        .zip(clipped.par_chunks(width))
        .zip(marked.par_iter())
        .map(|((s, cl), &marked)| {
            // a row without marks has no clip bits either: nothing to count or rewrite
            if !marked {
                return 0;
            }
            let mut n = 0u64;
            for (i, v) in s.iter_mut().enumerate() {
                let keep = cl[i / 3] & (1 << (i % 3)) != 0;
                n += u64::from(*v != 0 && !keep);
                *v = u8::from(keep);
            }
            n
        })
        .sum();
    stats.removed = stats.removed.wrapping_add(removed as u32);
    clipped
}

/// Share of clipped pixels (any layer) in a (2·4+1)² window. graineo: only rows within the window of a row with a
/// clipped pixel can be non-zero; the others stay zero without being visited (same values as the full passes).
fn feathered_mask(clipped: &[u8], width: usize, height: usize) -> Vec<f32> {
    const R: usize = 4;
    let any_row: Vec<bool> = clipped.par_chunks(width).map(|row| row.iter().any(|&b| b != 0)).collect();
    if !any_row.iter().any(|&a| a) {
        return vec![0.0; width * height];
    }
    // rows whose vertical window holds a clipped row
    let mut near = vec![false; height];
    for (y, _) in any_row.iter().enumerate().filter(|(_, a)| **a) {
        near[y.saturating_sub(R)..=(y + R).min(height - 1)].iter_mut().for_each(|n| *n = true);
    }
    let mut horiz = vec![0u8; width * height];
    horiz.par_chunks_mut(width).zip(clipped.par_chunks(width)).zip(any_row.par_iter()).for_each(|((out, row), &any)| {
        if !any {
            return;
        }
        for x in 0..width {
            let (a, b) = (x.saturating_sub(R), (x + R).min(width - 1));
            out[x] = row[a..=b].iter().filter(|&&v| v != 0).count() as u8;
        }
    });
    let mut out = vec![0f32; width * height];
    out.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
        if !near[y] {
            return;
        }
        let (a, b) = (y.saturating_sub(R), (y + R).min(height - 1));
        for x in 0..width {
            let mut n = 0u32;
            for yy in a..=b {
                n += u32::from(horiz[yy * width + x]);
            }
            row[x] = n as f32 / ((2 * R + 1) * (2 * R + 1)) as f32;
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::{HighlightRestoration, highlight_brightness};

    /// The application's reconstruction gets every mark of the camera, a glint of a single pixel included.
    #[test]
    fn the_hook_sees_lone_marks() {
        fn hook(input: &mut crate::float_front::HighlightInput<'_>) -> crate::float_front::HighlightCapture {
            let marks: Vec<(usize, u8)> = input.clipped.iter().copied().enumerate().filter(|(_, b)| *b != 0).collect();
            assert_eq!(marks, [(2 * 8 + 2, 0b100), (5 * 8 + 4, 0b110), (5 * 8 + 5, 0b100)]);
            Some(None)
        }
        let (w, h) = (8usize, 8usize);
        let mut sat = vec![0u8; w * h * 3];
        for (x, y, c) in [(2, 2, 2), (4, 5, 1), (4, 5, 2), (5, 5, 2)] {
            sat[3 * (y * w + x) + c] = 1;
        }
        let (_, capture) = HighlightRestoration { threshold: 7000.0 }
            .restore_own(&mut vec![1000.0; w * h * 3], w, h, 3 * w, &mut sat, [0, 0, 7, 7], Some(hook), None, crate::Control::default())
            .unwrap();
        assert!(matches!(capture, Some(None)), "the hook did not run");
    }

    /// The sequential form of `clean_saturation` (before the parallel one): clip bits and cleaned marks.
    fn clean_saturation_sequential(sat: &mut [u8], width: usize, height: usize) -> (Vec<u8>, u32) {
        let mut clipped = vec![0u8; width * height];
        for y in 1..height.saturating_sub(1) {
            for x in 1..width.saturating_sub(1) {
                for c in 0..3 {
                    if sat[3 * (y * width + x) + c] == 0 {
                        continue;
                    }
                    let mut any = false;
                    for dy in 0..3 {
                        for dx in 0..3 {
                            if dx != 1 || dy != 1 {
                                any |= sat[3 * ((y + dy - 1) * width + x + dx - 1) + c] != 0;
                            }
                        }
                    }
                    if any {
                        clipped[y * width + x] |= 1 << c;
                    }
                }
            }
        }
        let mut removed = 0;
        for (i, s) in sat.iter_mut().enumerate() {
            let keep = clipped[i / 3] & (1 << (i % 3)) != 0;
            removed += u32::from(*s != 0 && !keep);
            *s = u8::from(keep);
        }
        (clipped, removed)
    }

    #[test]
    fn sparse_feathered_mask_matches_the_full_passes() {
        let (w, h) = (31usize, 40usize);
        for marks in [vec![], vec![(0, 0)], vec![(5, 3), (30, 39)], vec![(12, 20), (13, 20), (2, 35)]] {
            let mut clipped = vec![0u8; w * h];
            for &(x, y) in &marks {
                clipped[y * w + x] = 0b101;
            }
            let got = super::feathered_mask(&clipped, w, h);
            for y in 0..h {
                for x in 0..w {
                    let mut n = 0u32;
                    for yy in y.saturating_sub(4)..=(y + 4).min(h - 1) {
                        for xx in x.saturating_sub(4)..=(x + 4).min(w - 1) {
                            n += u32::from(clipped[yy * w + xx] != 0);
                        }
                    }
                    assert_eq!(got[y * w + x].to_bits(), (n as f32 / 81.0).to_bits(), "{x},{y}");
                }
            }
        }
    }

    #[test]
    fn clean_saturation_matches_the_sequential_form() {
        let (w, h) = (37, 23);
        let mut seed = 0x9e37_79b9u32;
        for density in [0u32, 2, 20, 60, 100] {
            let mut sat: Vec<u8> = (0..w * h * 3)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    u8::from(seed % 100 < density) * (1 + (seed % 3) as u8)
                })
                .collect();
            let mut reference = sat.clone();
            let (want, removed) = clean_saturation_sequential(&mut reference, w, h);
            let mut stats = super::HighlightStats::default();
            let got = super::clean_saturation(&mut sat, w, h, &mut stats);
            assert_eq!(got, want, "density {density}");
            assert_eq!(sat, reference, "density {density}");
            assert_eq!(stats.removed, removed, "density {density}");
        }
    }

    #[test]
    fn brightness_without_clip_mixes_largest_and_smallest_layer() {
        let b = highlight_brightness([3864.0, 5827.0, 8831.0], 0);
        assert!((b - (0.8 * 8831.0 + 0.2 * 3864.0)).abs() < 1e-9, "{b}");
        // order of the layers does not matter
        assert_eq!(b, highlight_brightness([8831.0, 3864.0, 5827.0], 0));
    }

    #[test]
    fn brightness_with_clip_bit_is_largest_layer() {
        for bits in [0b001, 0b010, 0b100, 0b111] {
            assert_eq!(highlight_brightness([3864.0, 5827.0, 8831.0], bits), 8831.0);
        }
    }

    #[test]
    fn brightness_edge_cases() {
        assert_eq!(highlight_brightness([5000.0; 3], 0), 5000.0);
        assert_eq!(highlight_brightness([0.0; 3], 0), 0.0);
        assert_eq!(highlight_brightness([0.0; 3], 0b111), 0.0);
    }
}
