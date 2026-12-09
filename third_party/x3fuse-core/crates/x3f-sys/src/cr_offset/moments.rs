//! graineo addition: the patch fits of the row offset correction over row moments (the fast way of computing,
//! [`super::Fits::Moments`]).
//!
//! The reference fits a polynomial (`[x, y, 1]` for 31 px patches, `[x², y², xy, x, y, 1]` for 73 and 151 px) to every
//! patch and channel through a pseudoinverse, forms the residuals, their means, variances and cross covariances, and
//! accepts a patch when the channels correlate weakly; an accepted patch adds the mean residual of each patch row. That
//! takes three passes over the patch with long serial sums.
//!
//! The same quantities follow from one pass that collects, per patch row and channel, the sums `Σd`, `Σu·d`, `Σu²·d`
//! (`u` the normalised column coordinate) and, per patch, the six channel products `Σdᵢ·dⱼ`, all in f64:
//! - moments of the basis: `m = Bᵀd` from the row sums (`Σv^j·Σu^i·d` over the rows);
//! - coefficients: `c = G⁻¹·m`, with `G = BᵀB` fixed per patch size (the least squares solution the pseudoinverse
//!   gives for a full rank basis);
//! - residual (co)variances: `Σrᵢ·rⱼ = Σdᵢ·dⱼ − mᵢ·cⱼ` (the residual mean is zero: the basis holds the constant);
//! - mean residual of a patch row: `(Σd − Σₖ cₖ·Σ_x bₖ) / n`.
//!
//! The samples are taken relative to the first sample of the patch (the constant term absorbs the shift, residuals
//! are unchanged) and the coordinates are normalised to [−1, 1], which keeps the sums well conditioned. The result is
//! not bit-exact (the reference sums in f32 in a fixed order), but closer to the exact fit than the reference; the
//! acceptance decisions and row offsets agree (see the measurements in the test below).

use super::{worker_patches, PatchFit, SCALES};
use crate::control::{Control, Error, Result};

/// The fixed tables of one patch size.
struct Scale {
    n: usize,
    /// 3 or 6 polynomial terms, as the reference basis
    terms: usize,
    /// normalised column/row coordinate of each patch position, in [−1, 1]
    u: Vec<f64>,
    /// `u²`
    u2: Vec<f64>,
    /// `G⁻¹`, row-major `terms × terms`
    inverse_gram: [[f64; 6]; 6],
    /// `Σ_x u` and `Σ_x u²` over a patch row
    sum_u: f64,
    sum_u2: f64,
}

impl Scale {
    fn new(size: u32) -> Result<Self> {
        let n = size as usize;
        let terms = if size < 54 { 3 } else { 6 };
        let half = (n as f64 - 1.0) * 0.5;
        let center = (n as f64 + 1.0) * 0.5;
        let u: Vec<f64> = (0..n).map(|i| ((i + 1) as f64 - center) / half).collect();
        let u2: Vec<f64> = u.iter().map(|v| v * v).collect();
        let mut gram = [[0.0_f64; 6]; 6];
        for &v in &u {
            for &w in &u {
                let b = basis(terms, w, v);
                for k in 0..terms {
                    for l in 0..terms {
                        gram[k][l] += b[k] * b[l];
                    }
                }
            }
        }
        let inverse_gram = invert(gram, terms).ok_or(Error::InvalidData("singular Merrill offset basis"))?;
        Ok(Self { n, terms, sum_u: u.iter().sum(), sum_u2: u2.iter().sum(), u, u2, inverse_gram })
    }

    /// `Σ_x bₖ(x, y)` over patch row `y` (all columns).
    fn row_basis(&self, y: usize) -> [f64; 6] {
        let (v, n) = (self.u[y], self.n as f64);
        if self.terms == 3 {
            [self.sum_u, n * v, n, 0.0, 0.0, 0.0]
        } else {
            [self.sum_u2, n * v * v, v * self.sum_u, self.sum_u, n * v, n]
        }
    }
}

/// The basis at column coordinate `u`, row coordinate `v` (same terms and order as the reference basis).
fn basis(terms: usize, u: f64, v: f64) -> [f64; 6] {
    if terms == 3 {
        [u, v, 1.0, 0.0, 0.0, 0.0]
    } else {
        [u * u, v * v, u * v, u, v, 1.0]
    }
}

/// Gauss-Jordan inverse with partial pivoting of the leading `terms × terms` block.
fn invert(mut a: [[f64; 6]; 6], terms: usize) -> Option<[[f64; 6]; 6]> {
    let mut inv = [[0.0_f64; 6]; 6];
    for (i, row) in inv.iter_mut().enumerate().take(terms) {
        row[i] = 1.0;
    }
    for col in 0..terms {
        let pivot = (col..terms).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[pivot][col] == 0.0 || !a[pivot][col].is_finite() {
            return None;
        }
        a.swap(col, pivot);
        inv.swap(col, pivot);
        let p = a[col][col];
        for k in 0..terms {
            a[col][k] /= p;
            inv[col][k] /= p;
        }
        for row in 0..terms {
            if row != col {
                let f = a[row][col];
                for k in 0..terms {
                    a[row][k] -= f * a[col][k];
                    inv[row][k] -= f * inv[col][k];
                }
            }
        }
    }
    Some(inv)
}

/// The fits of all sizes (31, 73, 151) and workers 0..=7, in the documented order (as `super::reference_fits`).
pub(super) fn fits(data: &[f32], row_stride: usize, height: usize, x_limit: u16, rect: [i32; 4], control: Control<'_>) -> Result<Vec<PatchFit>> {
    use rayon::prelude::*;
    control.check()?;
    let scales = SCALES.iter().map(|&size| Scale::new(size)).collect::<Result<Vec<_>>>()?;
    let mut patches = Vec::new();
    for (index, &size) in SCALES.iter().enumerate() {
        for thread in 0..8 {
            patches.extend(worker_patches(size, rect, height, thread).into_iter().map(|(y0, x0, px)| (index, y0, x0, px)));
        }
    }
    let max_n = scales.iter().map(|s| s.n).max().unwrap_or(0);
    let results: Vec<Option<PatchFit>> = patches
        .par_iter()
        .map_init(
            || vec![[0.0_f64; 9]; max_n],
            |rows, &(index, y0, x0, px)| {
                if control.check().is_err() {
                    return None;
                }
                fit_patch(data, row_stride, &scales[index], y0, x0, px, x_limit, rows)
            },
        )
        .collect();
    control.check()?;
    results.into_iter().map(|r| r.ok_or(Error::Cancelled)).collect()
}

/// One patch: one pass for the row sums and channel products, then the closed-form fit. `rows`: scratch, per patch row
/// `[Σd, Σu·d, Σu²·d]` for the three channels.
#[allow(clippy::too_many_arguments)]
fn fit_patch(data: &[f32], row_stride: usize, scale: &Scale, y0: usize, x0: usize, px: u32, x_limit: u16, rows: &mut [[f64; 9]]) -> Option<PatchFit> {
    let n = scale.n;
    let first = y0 * row_stride + 3 * x0;
    let shift = [f64::from(data[first]), f64::from(data[first + 1]), f64::from(data[first + 2])];
    // channel products Σd0², Σd1², Σd2², Σd0·d1, Σd0·d2, Σd1·d2
    let mut products = [0.0_f64; 6];
    for (y, sums) in rows.iter_mut().enumerate().take(n) {
        let start = (y0 + y) * row_stride + 3 * x0;
        let line = &data[start..start + 3 * n];
        let mut s = [0.0_f64; 9];
        let mut p = [0.0_f64; 6];
        for x in 0..n {
            let (u, u2) = (scale.u[x], scale.u2[x]);
            let d0 = f64::from(line[3 * x]) - shift[0];
            let d1 = f64::from(line[3 * x + 1]) - shift[1];
            let d2 = f64::from(line[3 * x + 2]) - shift[2];
            s[0] += d0;
            s[1] = u.mul_add(d0, s[1]);
            s[2] = u2.mul_add(d0, s[2]);
            s[3] += d1;
            s[4] = u.mul_add(d1, s[4]);
            s[5] = u2.mul_add(d1, s[5]);
            s[6] += d2;
            s[7] = u.mul_add(d2, s[7]);
            s[8] = u2.mul_add(d2, s[8]);
            p[0] = d0.mul_add(d0, p[0]);
            p[1] = d1.mul_add(d1, p[1]);
            p[2] = d2.mul_add(d2, p[2]);
            p[3] = d0.mul_add(d1, p[3]);
            p[4] = d0.mul_add(d2, p[4]);
            p[5] = d1.mul_add(d2, p[5]);
        }
        *sums = s;
        for k in 0..6 {
            products[k] += p[k];
        }
    }
    fit_from_sums(scale, shift, rows, products, y0, px, x_limit, Some((data, row_stride, x0)))
}

/// graineo: the closed-form fit of one patch from its row sums (`rows`, per patch row `[Σd, Σu·d, Σu²·d]` of the three
/// channels) and channel products, `shift` the patch's first sample. `data` (image, row stride, first column) is read
/// only for a patch of which some but not all columns count; without it such a patch is `None`.
#[allow(clippy::too_many_arguments)]
fn fit_from_sums(
    scale: &Scale,
    shift: [f64; 3],
    rows: &[[f64; 9]],
    products: [f64; 6],
    y0: usize,
    px: u32,
    x_limit: u16,
    data: Option<(&[f32], usize, usize)>,
) -> Option<PatchFit> {
    let n = scale.n;
    // moments m = Bᵀd per channel, coefficients c = G⁻¹·m
    let terms = scale.terms;
    let mut moments = [[0.0_f64; 6]; 3];
    let mut raw = [0.0_f64; 3];
    for (y, sums) in rows.iter().enumerate().take(n) {
        let v = scale.u[y];
        for c in 0..3 {
            let (s0, s1, s2) = (sums[3 * c], sums[3 * c + 1], sums[3 * c + 2]);
            let m = &mut moments[c];
            raw[c] += s0;
            if terms == 3 {
                m[0] += s1;
                m[1] += v * s0;
                m[2] += s0;
            } else {
                m[0] += s2;
                m[1] += v * v * s0;
                m[2] += v * s1;
                m[3] += s1;
                m[4] += v * s0;
                m[5] += s0;
            }
        }
    }
    let mut coef = [[0.0_f64; 6]; 3];
    for c in 0..3 {
        for k in 0..terms {
            coef[c][k] = (0..terms).map(|l| scale.inverse_gram[k][l] * moments[c][l]).sum();
        }
    }
    let dot = |i: usize, j: usize| (0..terms).map(|k| moments[i][k] * coef[j][k]).sum::<f64>();
    let var = [(products[0] - dot(0, 0)).max(0.0), (products[1] - dot(1, 1)).max(0.0), (products[2] - dot(2, 2)).max(0.0)];
    let cov = [products[3] - dot(0, 1), products[4] - dot(0, 2), products[5] - dot(1, 2)];
    // acceptance exactly as the reference (comparisons, NaN for constant channels, thresholds)
    let rg = cov[0].abs() / (var[0].sqrt() * var[1].sqrt());
    let rb = cov[1].abs() / (var[0].sqrt() * var[2].sqrt());
    let gb = cov[2].abs() / (var[1].sqrt() * var[2].sqrt());
    let mut correlation = if gb > rb { gb } else { rb };
    if rg > correlation {
        correlation = rg;
    }
    let size_f = n as f32;
    let area = f64::from(size_f * size_f);
    let pixels = (n * n) as f64;
    let mean = |c: usize| (raw[c] + pixels * shift[c]) / area;
    let threshold = if mean(0) > 600.0 && mean(1) > 600.0 && mean(2) > 600.0 {
        f64::from_bits(0x3fb9_9999_a000_0000)
    } else {
        f64::from_bits(0x3fae_b851_e000_0000)
    };
    if !(correlation < threshold) {
        return Some(PatchFit::Rejected);
    }
    // the reference's column gate: patch column px*size + x < x_limit
    let valid = (0..n).take_while(|&x| (px as f32).mul_add(size_f, x as f32) < f32::from(x_limit)).count();
    let mut out = Vec::with_capacity(n);
    for (y, sums) in rows.iter().enumerate().take(n) {
        if valid == 0 {
            out.push(None);
            continue;
        }
        let mut row = [0.0_f32; 3];
        if valid == n {
            let rb = scale.row_basis(y);
            for c in 0..3 {
                let fit: f64 = (0..terms).map(|k| coef[c][k] * rb[k]).sum();
                row[c] = ((sums[3 * c] - fit) / n as f64) as f32;
            }
        } else {
            // only some columns count (never with the native geometry, kept for the general contract)
            let (data, row_stride, x0) = data?;
            let start = (y0 + y) * row_stride + 3 * x0;
            let v = scale.u[y];
            for c in 0..3 {
                let mut sum = 0.0_f64;
                for x in 0..valid {
                    let b = basis(terms, scale.u[x], v);
                    let fit: f64 = (0..terms).map(|k| coef[c][k] * b[k]).sum();
                    sum += f64::from(data[start + 3 * x + c]) - shift[c] - fit;
                }
                row[c] = (sum / valid as f64) as f32;
            }
        }
        out.push(Some(row));
    }
    Some(PatchFit::Accepted { y0, rows: out })
}

/// graineo addition: the patches of the moment fits for row sums computed elsewhere (the graphics card,
/// `crate::prepare_card`): per patch `[y0, x0, size, first row in the row sums, first coordinate]`, and the normalised
/// column coordinates of the sizes 31, 73 and 151 one after another.
pub(crate) struct Plan {
    pub patches: Vec<[u32; 5]>,
    pub coordinates: Vec<f32>,
    pub rows: usize,
    scales: Vec<Scale>,
    /// per patch: index of its size, patch column
    which: Vec<(usize, u32)>,
    x_limit: u16,
}

impl Plan {
    /// The plan of the fits of [`fits`]; `None` where a patch counts only some of its columns (never with the native
    /// geometry; the processor computes those).
    pub(crate) fn new(height: usize, x_limit: u16, rect: [i32; 4]) -> Result<Option<Plan>> {
        let scales = SCALES.iter().map(|&size| Scale::new(size)).collect::<Result<Vec<_>>>()?;
        let mut coordinates = Vec::new();
        let mut first = Vec::new();
        for s in &scales {
            first.push(coordinates.len() as u32);
            coordinates.extend(s.u.iter().map(|&u| u as f32));
        }
        let (mut patches, mut which, mut rows) = (Vec::new(), Vec::new(), 0usize);
        for (index, &size) in SCALES.iter().enumerate() {
            let size_f = size as f32;
            for thread in 0..8 {
                for (y0, x0, px) in worker_patches(size, rect, height, thread) {
                    let valid = (0..size).take_while(|&x| (px as f32).mul_add(size_f, x as f32) < f32::from(x_limit)).count();
                    if valid != 0 && valid != size as usize {
                        return Ok(None);
                    }
                    patches.push([y0 as u32, x0 as u32, size, rows as u32, first[index]]);
                    which.push((index, px));
                    rows += size as usize;
                }
            }
        }
        Ok(Some(Plan { patches, coordinates, rows, scales, which, x_limit }))
    }

    /// The fits from the row sums (15 per row: the nine row sums, then the six channel products, see `fit_patch`) and
    /// the first sample of every patch, in the order of [`fits`].
    pub(crate) fn fits(&self, sums: &[f32], first: &[f32]) -> Result<Vec<PatchFit>> {
        use rayon::prelude::*;
        if sums.len() < self.rows * 15 || first.len() < self.patches.len() * 3 {
            return Err(Error::InvalidData("incomplete Merrill offset sums"));
        }
        self.patches
            .par_iter()
            .zip(self.which.par_iter())
            .enumerate()
            .map_init(
                || vec![[0.0_f64; 9]; 151],
                |rows, (i, (patch, &(index, px)))| {
                    let n = patch[2] as usize;
                    let mut products = [0.0_f64; 6];
                    for y in 0..n {
                        let s = &sums[(patch[3] as usize + y) * 15..][..15];
                        rows[y] = std::array::from_fn(|k| f64::from(s[k]));
                        for k in 0..6 {
                            products[k] += f64::from(s[9 + k]);
                        }
                    }
                    let shift = [0, 1, 2].map(|c| f64::from(first[i * 3 + c]));
                    fit_from_sums(&self.scales[index], shift, rows, products, patch[0] as usize, px, self.x_limit, None)
                        .ok_or(Error::InvalidData("Merrill offset patch with partial columns"))
                },
            )
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{accumulate, reference_fits, row_offset, PatchFit};
    use crate::control::Control;

    /// Agreement of two fit lists: patches whose decision differs, the largest difference of a patch row mean and of
    /// a final row offset, rows whose offset is applied in one and not the other.
    struct Agreement {
        patches: usize,
        accepted: usize,
        flipped: usize,
        max_row_mean: f32,
        max_offset: f32,
        offset_switched: usize,
    }

    fn agreement(reference: &[PatchFit], test: &[PatchFit], height: usize, rect: [i32; 4], iso: f32, gains: [f64; 3]) -> Agreement {
        assert_eq!(reference.len(), test.len());
        let (mut flipped, mut accepted, mut max_row_mean) = (0, 0, 0.0_f32);
        for (a, b) in reference.iter().zip(test) {
            match (a, b) {
                (PatchFit::Accepted { y0, rows }, PatchFit::Accepted { y0: y1, rows: rows1 }) => {
                    assert_eq!(y0, y1);
                    accepted += 1;
                    for (r, t) in rows.iter().zip(rows1) {
                        match (r, t) {
                            (Some(r), Some(t)) => {
                                for c in 0..3 {
                                    max_row_mean = max_row_mean.max((r[c] - t[c]).abs());
                                }
                            }
                            (None, None) => {}
                            _ => panic!("valid columns differ"),
                        }
                    }
                }
                (PatchFit::Rejected, PatchFit::Rejected) => {}
                _ => flipped += 1,
            }
        }
        let offsets = |fits: &[PatchFit]| {
            let mut accum = vec![0.0_f32; height * 3];
            let mut counts = vec![0_u16; height];
            accumulate(fits, &mut accum, &mut counts);
            (0..(rect[3] - rect[1]) as usize).map(|y| row_offset(&accum, &counts, iso, gains, y)).collect::<Vec<_>>()
        };
        let (a, b) = (offsets(reference), offsets(test));
        let (mut max_offset, mut offset_switched) = (0.0_f32, 0);
        for (r, t) in a.iter().zip(&b) {
            for c in 0..3 {
                max_offset = max_offset.max((r[c] - t[c]).abs());
                offset_switched += usize::from((r[c] == 0.0) != (t[c] == 0.0));
            }
        }
        Agreement { patches: reference.len(), accepted, flipped, max_row_mean, max_offset, offset_switched }
    }

    /// Synthetic image: smooth gradients (fitted away), independent noise per channel, row offsets in one channel.
    #[test]
    fn moments_agree_with_the_reference_on_a_synthetic_image() {
        let (width, height) = (320_usize, 1300_usize);
        let stride = width * 3 + 6;
        let mut state = 0x2545_f491_u32;
        let mut noise = || {
            // sum of four uniforms: roughly normal, ±2
            (0..4)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    state as f32 / u32::MAX as f32 - 0.5
                })
                .sum::<f32>()
        };
        let mut data = vec![0.0_f32; stride * height];
        for y in 0..height {
            let offset = if y % 7 == 0 { 1.5 } else { 0.0 };
            for x in 0..width {
                let base = y * stride + 3 * x;
                let (fx, fy) = (x as f32, y as f32);
                data[base] = 800.0 + 0.3 * fx + 0.0002 * fy * fy + 4.0 * noise() + offset;
                data[base + 1] = 1200.0 - 0.1 * fx + 0.05 * fy + 6.0 * noise();
                data[base + 2] = 650.0 + 0.0004 * fx * fy + 3.0 * noise();
            }
        }
        let rect = [4, 4, 316, 1290];
        let x_limit = (rect[2] - rect[0]) as u16;
        let reference = reference_fits(&data, stride, height, x_limit, rect, Control::none()).unwrap();
        let moments = super::fits(&data, stride, height, x_limit, rect, Control::none()).unwrap();
        let a = agreement(&reference, &moments, height, rect, 100.0, [2.0, 2.0, 2.0]);
        assert!(a.accepted > a.patches / 2, "{} of {} accepted", a.accepted, a.patches);
        assert_eq!(a.flipped, 0);
        // the reference sums in f32 (relative error ≈ 1e-5 of values around 1000): differences of a few 0.001 counts
        assert!(a.max_row_mean < 0.02, "row mean differs by {}", a.max_row_mean);
        assert!(a.max_offset < 0.005, "offset differs by {}", a.max_offset);
        assert_eq!(a.offset_switched, 0);
    }

    /// Real Merrill files (`GRAINEO_TEST_MERRILL_PHOTOS`, separated by `:`; skipped otherwise): the prepared image
    /// before the offset stage, fitted by the reference and by the moments. Prints decisions, differences and times.
    #[test]
    fn moments_agree_with_the_reference_on_merrill_files() {
        let Some(list) = std::env::var_os("GRAINEO_TEST_MERRILL_PHOTOS") else {
            eprintln!("GRAINEO_TEST_MERRILL_PHOTOS not set, skipped");
            return;
        };
        let mut failed = Vec::new();
        for path in std::env::split_paths(&list) {
            let (data, width, height, stride, offset) = unsafe { prepared_before_offset(&path) };
            let _ = width;
            let x_limit = (offset.rect[2] - offset.rect[0]) as u16;
            let time = |f: &dyn Fn() -> Vec<PatchFit>| {
                let mut best = f64::MAX;
                let mut out = Vec::new();
                for _ in 0..3 {
                    let start = std::time::Instant::now();
                    out = f();
                    best = best.min(start.elapsed().as_secs_f64() * 1e3);
                }
                (out, best)
            };
            let (reference, t_ref) = time(&|| reference_fits(&data, stride, height, x_limit, offset.rect, Control::none()).unwrap());
            let (moments, t_mom) = time(&|| super::fits(&data, stride, height, x_limit, offset.rect, Control::none()).unwrap());
            let a = agreement(&reference, &moments, height, offset.rect, offset.iso, offset.gains);
            eprintln!(
                "{}: ISO {} patches {} accepted {} flipped {} | row mean max |Δ| {:.6} | row offset max |Δ| {:.6}, switched {} | reference {:.1} ms, moments {:.1} ms (×{:.1}, {} threads)",
                path.file_name().unwrap().to_string_lossy(),
                offset.iso,
                a.patches,
                a.accepted,
                a.flipped,
                a.max_row_mean,
                a.max_offset,
                a.offset_switched,
                t_ref,
                t_mom,
                t_ref / t_mom,
                rayon::current_num_threads()
            );
            if a.flipped * 1000 > a.patches || a.max_offset > 0.05 {
                failed.push(path.display().to_string());
            }
        }
        assert!(failed.is_empty(), "moments differ from the reference: {failed:?}");
    }

    /// The prepared float image of a Merrill file just before the offset stage, with the stage's parameters.
    unsafe fn prepared_before_offset(path: &std::path::Path) -> (Vec<f32>, usize, usize, usize, crate::process::MerrillCrOffset) {
        use crate::{x3f_get_camf, x3f_get_raw, x3f_load_data, x3f_new_from_file};
        let name = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        unsafe {
            let file = crate::sysabi::fopen(name.as_ptr(), c"rb".as_ptr());
            assert!(!file.is_null(), "{}", path.display());
            let x3f = x3f_new_from_file(file.cast());
            assert!(!x3f.is_null());
            assert_eq!(x3f_load_data(x3f, x3f_get_camf(x3f)), crate::x3f_return_e_X3F_OK);
            let prop = crate::x3f_get_prop(x3f);
            if !prop.is_null() {
                assert_eq!(x3f_load_data(x3f, prop), crate::x3f_return_e_X3F_OK);
            }
            assert_eq!(x3f_load_data(x3f, x3f_get_raw(x3f)), crate::x3f_return_e_X3F_OK);
            let wb = crate::x3f_get_wb(x3f);
            let mut before = Vec::new();
            let mut observe = |stage: &'static str, data: &[f32], _: String| {
                if stage == "despeckle" {
                    before = data.to_vec();
                }
            };
            // graineo: the despeckle strength of x3fuse-core's own derivation (the SPP render's calibrated one lives
            // in `x3f-spp` now); the test compares the two fits on the same prepared image either way.
            let despeckle = crate::process::merrill_despeckle_strength(x3f).unwrap();
            let prepared = crate::process::merrill_prepare_float(x3f, wb, true, true, Some(despeckle), Control::none(), &mut observe).unwrap();
            let offset = crate::process::merrill_cr_offset(x3f, wb, Control::none()).unwrap().expect("offset calibration");
            crate::x3f_delete(x3f);
            libc::fclose(file);
            (before, prepared.width, prepared.height, prepared.row_stride, offset)
        }
    }
}
