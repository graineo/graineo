//! The criterion "visually indistinguishable": is a faster way of computing an image (graphics card, f32, other
//! summation order) as good as the reference for the eye?
//!
//! Both images are compared as finished 16-bit sRGB output at full resolution. The measures and their limits:
//!
//! | Measure | Limit | Catches |
//! |---|---|---|
//! | ΔE00 mean | ≤ 0.05 | a global shift |
//! | ΔE00 p99 / p99.9 | ≤ 0.3 / ≤ 1.0 | many slightly different pixels |
//! | share of pixels with ΔE00 > 2 | ≤ 0.001 % | more than isolated single pixels |
//! | ΔE00 averaged over 16×16 blocks, max | ≤ 0.5 | patterns, blotches, tile seams |
//! | signed ΔL* mean per row and per column, max | ≤ 0.05 | stripes (row offsets) |
//! | SSIM(L*, 8×8 blocks) mean / 0.1 percentile | ≥ 0.999 / ≥ 0.99 | structure |
//! | gradient and Laplacian energy in the 10 % most structured 32×32 blocks | 0.98–1.02 × reference | fine detail neither softer nor harder |
//! | L* standard deviation, Laplacian energy and a*/b* spread in the 10 % flattest midtone blocks (mean L* 15–85) | 0.95–1.05 × reference | grain and colour noise as strong and as fine |
//!
//! The pattern measures (blocks, rows, columns) matter: dropping the row offset correction passes every mean and
//! percentile but shows horizontal bands; only the row measure catches it. The last check stays with the eye:
//! 100 % crops of the most structured block, a flat block and the worst block ([`Report::crop_centres`]).
//!
//! Every faster way of computing a Sigma base is held to [`LIMITS`] against the bit-exact reference (tests, `graineo-dev
//! visual-eq`).

use rayon::prelude::*;

use crate::Rgb16;

/// Limits of the criterion (see the module comment).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub de_mean: f64,
    pub de_p99: f64,
    pub de_p999: f64,
    /// share (0…1) of pixels with ΔE00 > 2
    pub over2_share: f64,
    pub block16_max: f64,
    pub line_dl_max: f64,
    pub ssim_mean: f64,
    pub ssim_p001: f64,
    /// allowed band for the ratios of fine detail (gradient, Laplacian energy)
    pub structure: (f64, f64),
    /// allowed band for the ratios of noise in flat midtones (L*, Laplacian, a*/b*)
    pub noise: (f64, f64),
}

/// The limits agreed for "visually indistinguishable".
pub const LIMITS: Limits = Limits {
    de_mean: 0.05,
    de_p99: 0.3,
    de_p999: 1.0,
    over2_share: 0.00001,
    block16_max: 0.5,
    line_dl_max: 0.05,
    ssim_mean: 0.999,
    ssim_p001: 0.99,
    structure: (0.98, 1.02),
    noise: (0.95, 1.05),
};

/// Outcome of a comparison against the reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// every pixel equal
    BitIdentical,
    /// within [`LIMITS`]
    Indistinguishable,
    /// at least one limit broken
    Visible,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::BitIdentical => "bit-identical",
            Verdict::Indistinguishable => "visually indistinguishable",
            Verdict::Visible => "VISIBLE",
        }
    }
}

/// The measures of one comparison.
#[derive(Clone, Debug)]
pub struct Report {
    pub width: usize,
    pub height: usize,
    /// share (0…1) of pixels equal in all three channels
    pub identical: f64,
    pub de_mean: f64,
    pub de_p99: f64,
    pub de_p999: f64,
    pub de_max: f64,
    /// share (0…1) of pixels with ΔE00 > 2
    pub over2: f64,
    pub block16_max: f64,
    pub row_dl_max: f64,
    pub col_dl_max: f64,
    pub ssim_mean: f64,
    pub ssim_p001: f64,
    /// test/reference in the most structured blocks
    pub gradient: f64,
    pub laplace: f64,
    /// test/reference in the flattest midtone blocks
    pub noise_l: f64,
    pub noise_laplace: f64,
    pub noise_chroma: f64,
    /// pixel centres: most structured block, flattest midtone block, worst 16×16 block
    pub texture_at: (usize, usize),
    pub flat_at: (usize, usize),
    pub worst_at: (usize, usize),
}

impl Report {
    /// The limits this comparison breaks (empty: within the criterion).
    pub fn violations(&self, l: &Limits) -> Vec<String> {
        let mut v = Vec::new();
        let mut above = |name: &str, value: f64, limit: f64| {
            if !(value <= limit) {
                v.push(format!("{name} {value:.4} > {limit}"));
            }
        };
        above("ΔE00 mean", self.de_mean, l.de_mean);
        above("ΔE00 p99", self.de_p99, l.de_p99);
        above("ΔE00 p99.9", self.de_p999, l.de_p999);
        above("share ΔE00 > 2", self.over2, l.over2_share);
        above("16×16 block max", self.block16_max, l.block16_max);
        above("ΔL* per row", self.row_dl_max, l.line_dl_max);
        above("ΔL* per column", self.col_dl_max, l.line_dl_max);
        let mut below = |name: &str, value: f64, limit: f64| {
            if !(value >= limit) {
                v.push(format!("{name} {value:.5} < {limit}"));
            }
        };
        below("SSIM mean", self.ssim_mean, l.ssim_mean);
        below("SSIM p0.1", self.ssim_p001, l.ssim_p001);
        let mut band = |name: &str, value: f64, (lo, hi): (f64, f64)| {
            if !(lo..=hi).contains(&value) {
                v.push(format!("{name} ×{value:.4} outside {lo}–{hi}"));
            }
        };
        band("gradient energy", self.gradient, l.structure);
        band("Laplacian energy", self.laplace, l.structure);
        band("L* noise", self.noise_l, l.noise);
        band("noise Laplacian", self.noise_laplace, l.noise);
        band("colour noise", self.noise_chroma, l.noise);
        v
    }

    pub fn verdict(&self, l: &Limits) -> Verdict {
        if self.identical == 1.0 {
            Verdict::BitIdentical
        } else if self.violations(l).is_empty() {
            Verdict::Indistinguishable
        } else {
            Verdict::Visible
        }
    }

    /// One line with every measure (reports, test output).
    pub fn line(&self) -> String {
        format!(
            "same {:.3} % | ΔE00 mean {:.4} p99 {:.3} p99.9 {:.3} max {:.2} | >2 {:.5} % | block16 {:.3} | ΔL* row {:.4} col {:.4} | \
             SSIM {:.5}/{:.4} | structure ×{:.4}/×{:.4} | flat noise ×{:.4}/×{:.4}/×{:.4}",
            100.0 * self.identical,
            self.de_mean,
            self.de_p99,
            self.de_p999,
            self.de_max,
            100.0 * self.over2,
            self.block16_max,
            self.row_dl_max,
            self.col_dl_max,
            self.ssim_mean,
            self.ssim_p001,
            self.gradient,
            self.laplace,
            self.noise_l,
            self.noise_laplace,
            self.noise_chroma,
        )
    }

    /// Centres for the 100 % crops of the visual check: most structured block, flattest midtone block, worst block.
    pub fn crop_centres(&self) -> [(&'static str, (usize, usize)); 3] {
        [("structure", self.texture_at), ("flat", self.flat_at), ("worst", self.worst_at)]
    }
}

/// sRGB-encoded 16-bit value → linear.
fn linear(v: u16) -> f64 {
    let v = f64::from(v) / 65535.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// CIE L*a*b* (D65, the sRGB white) of a 16-bit sRGB pixel.
fn lab(p: &[u16]) -> [f64; 3] {
    let (r, g, b) = (linear(p[0]), linear(p[1]), linear(p[2]));
    let x = 0.4124564 * r + 0.3575761 * g + 0.1804375 * b;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = 0.0193339 * r + 0.1191920 * g + 0.9503041 * b;
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x / 0.95047), f(y), f(z / 1.08883));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// ΔE00 of two 16-bit sRGB pixels (0 when equal).
pub fn de00_srgb16(p: &[u16], q: &[u16]) -> f64 {
    if p == q { 0.0 } else { crate::color_checker::de00(lab(p), lab(q)) }
}

fn percentile(sorted: &[f32], q: f64) -> f64 {
    f64::from(sorted[((sorted.len() - 1) as f64 * q) as usize])
}

/// Ratio of two sums; two zeros are equal (×1).
fn ratio(test: f64, reference: f64) -> f64 {
    if reference == 0.0 {
        if test == 0.0 { 1.0 } else { f64::INFINITY }
    } else {
        test / reference
    }
}

/// Size of the blocks for structure and noise.
const BLOCK: usize = 32;

/// Gradient energy, Laplacian energy, L* standard deviation, mean L* and a*/b* spread of a 32×32 block (not at the
/// image border: the Laplacian reads one pixel around it).
fn block_stats(lab: &[[f64; 3]], w: usize, bx: usize, by: usize) -> [f64; 5] {
    let (mut g, mut lap, mut s1, mut s2) = (0f64, 0f64, 0f64, 0f64);
    let (mut a1, mut a2) = ([0f64; 2], [0f64; 2]);
    for y in 0..BLOCK {
        for x in 0..BLOCK {
            let i = (by * BLOCK + y) * w + bx * BLOCK + x;
            let c = lab[i][0];
            let gx = lab[i + 1][0] - c;
            let gy = lab[i + w][0] - c;
            g += gx * gx + gy * gy;
            let lp = 4.0 * c - lab[i - 1][0] - lab[i + 1][0] - lab[i - w][0] - lab[i + w][0];
            lap += lp * lp;
            s1 += c;
            s2 += c * c;
            for k in 0..2 {
                a1[k] += lab[i][k + 1];
                a2[k] += lab[i][k + 1] * lab[i][k + 1];
            }
        }
    }
    let n = (BLOCK * BLOCK) as f64;
    let spread = |s1: f64, s2: f64| (s2 / n - (s1 / n).powi(2)).max(0.0).sqrt();
    let chroma = (spread(a1[0], a2[0]) + spread(a1[1], a2[1])) / 2.0;
    [g / n, lap / n, spread(s1, s2), s1 / n, chroma]
}

/// Compares `test` with `reference` (16-bit sRGB, same size) by every measure of the criterion.
pub fn compare(reference: &Rgb16, test: &Rgb16) -> Result<Report, String> {
    let (w, h) = (reference.width, reference.height);
    if test.width != w || test.height != h || reference.data.len() != w * h * 3 || test.data.len() != w * h * 3 {
        return Err("images differ in size".into());
    }
    if w < 4 * BLOCK || h < 4 * BLOCK {
        return Err("image too small for the criterion".into());
    }
    let (ra, rb) = (&reference.data, &test.data);
    let la: Vec<[f64; 3]> = ra.par_chunks_exact(3).map(lab).collect();
    let lb: Vec<[f64; 3]> = rb.par_chunks_exact(3).map(lab).collect();
    let same = ra.par_chunks_exact(3).zip(rb.par_chunks_exact(3)).filter(|(p, q)| p == q).count();
    let de: Vec<f32> = la
        .par_iter()
        .zip(&lb)
        .map(|(p, q)| if p == q { 0.0 } else { crate::color_checker::de00(*p, *q) as f32 })
        .collect();
    let n = (w * h) as f64;
    let de_mean = de.par_iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let over2 = de.par_iter().filter(|&&v| v > 2.0).count() as f64 / n;
    let mut sorted = de.clone();
    sorted.par_sort_unstable_by(f32::total_cmp);

    // patterns: ΔE00 over 16×16 blocks, signed ΔL* per row and column
    const B16: usize = 16;
    let (nbx, nby) = (w / B16, h / B16);
    let blocks: Vec<f32> = (0..nbx * nby)
        .into_par_iter()
        .map(|i| {
            let (bx, by) = (i % nbx, i / nbx);
            let mut s = 0f32;
            for y in 0..B16 {
                for x in 0..B16 {
                    s += de[(by * B16 + y) * w + bx * B16 + x];
                }
            }
            s / (B16 * B16) as f32
        })
        .collect();
    let worst = (0..blocks.len()).max_by(|&i, &j| blocks[i].total_cmp(&blocks[j])).unwrap_or(0);
    let worst_at = ((worst % nbx) * B16 + B16 / 2, (worst / nbx) * B16 + B16 / 2);
    let rows = (0..h).into_par_iter().map(|y| ((0..w).map(|x| lb[y * w + x][0] - la[y * w + x][0]).sum::<f64>() / w as f64).abs());
    let row_dl_max = rows.reduce(|| 0.0, f64::max);
    let cols = (0..w).into_par_iter().map(|x| ((0..h).map(|y| lb[y * w + x][0] - la[y * w + x][0]).sum::<f64>() / h as f64).abs());
    let col_dl_max = cols.reduce(|| 0.0, f64::max);

    // SSIM on L*, 8×8 blocks with stride 8, constants for the range 100
    let (c1, c2) = ((0.01f64 * 100.0).powi(2), (0.03f64 * 100.0).powi(2));
    let (sx, sy) = (w / 8, h / 8);
    let mut ssim: Vec<f64> = (0..sx * sy)
        .into_par_iter()
        .map(|i| {
            let (bx, by) = (i % sx, i / sx);
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0f64, 0f64, 0f64, 0f64, 0f64);
            for y in 0..8 {
                for x in 0..8 {
                    let k = (by * 8 + y) * w + bx * 8 + x;
                    let (p, q) = (la[k][0], lb[k][0]);
                    sa += p;
                    sb += q;
                    saa += p * p;
                    sbb += q * q;
                    sab += p * q;
                }
            }
            let m = 64.0;
            let (ma, mb) = (sa / m, sb / m);
            let (va, vb, cov) = (saa / m - ma * ma, sbb / m - mb * mb, sab / m - ma * mb);
            ((2.0 * ma * mb + c1) * (2.0 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2))
        })
        .collect();
    let ssim_mean = ssim.iter().sum::<f64>() / ssim.len() as f64;
    ssim.par_sort_unstable_by(f64::total_cmp);
    let ssim_p001 = ssim[ssim.len() / 1000];

    // structure and noise in 32×32 blocks away from the border; ranked by the reference
    let (mx, my) = (w / BLOCK - 2, h / BLOCK - 2);
    let ids: Vec<(usize, usize)> = (1..=my).flat_map(|by| (1..=mx).map(move |bx| (bx, by))).collect();
    let sa: Vec<[f64; 5]> = ids.par_iter().map(|&(bx, by)| block_stats(&la, w, bx, by)).collect();
    let sb: Vec<[f64; 5]> = ids.par_iter().map(|&(bx, by)| block_stats(&lb, w, bx, by)).collect();
    let mut by_gradient: Vec<usize> = (0..ids.len()).collect();
    by_gradient.sort_by(|&i, &j| sa[i][0].total_cmp(&sa[j][0]));
    let texture = &by_gradient[by_gradient.len() - (by_gradient.len() / 10).max(1)..];
    let mid: Vec<usize> = by_gradient.iter().copied().filter(|&i| (15.0..=85.0).contains(&sa[i][3])).collect();
    let flat = if mid.is_empty() { &by_gradient[..1] } else { &mid[..(mid.len() / 10).max(1)] };
    let sum = |set: &[usize], s: &[[f64; 5]], k: usize| set.iter().map(|&i| s[i][k]).sum::<f64>();
    let centre = |i: usize| (ids[i].0 * BLOCK + BLOCK / 2, ids[i].1 * BLOCK + BLOCK / 2);

    Ok(Report {
        width: w,
        height: h,
        identical: same as f64 / n,
        de_mean,
        de_p99: percentile(&sorted, 0.99),
        de_p999: percentile(&sorted, 0.999),
        de_max: f64::from(sorted[sorted.len() - 1]),
        over2,
        block16_max: f64::from(blocks.iter().copied().fold(0f32, f32::max)),
        row_dl_max,
        col_dl_max,
        ssim_mean,
        ssim_p001,
        gradient: ratio(sum(texture, &sb, 0), sum(texture, &sa, 0)),
        laplace: ratio(sum(texture, &sb, 1), sum(texture, &sa, 1)),
        noise_l: ratio(sum(flat, &sb, 2), sum(flat, &sa, 2)),
        noise_laplace: ratio(sum(flat, &sb, 1), sum(flat, &sa, 1)),
        noise_chroma: ratio(sum(flat, &sb, 4), sum(flat, &sa, 4)),
        texture_at: centre(texture[texture.len() - 1]),
        flat_at: centre(flat[flat.len() / 2]),
        worst_at,
    })
}

/// The 100 % crop of `size` × `size` pixels around `centre` (clamped to the image), 8 bit sRGB.
pub fn crop8(img: &Rgb16, centre: (usize, usize), size: usize) -> (usize, usize, Vec<u8>) {
    let size = size.min(img.width).min(img.height);
    let x0 = centre.0.saturating_sub(size / 2).min(img.width - size);
    let y0 = centre.1.saturating_sub(size / 2).min(img.height - size);
    let mut out = Vec::with_capacity(size * size * 3);
    for y in y0..y0 + size {
        let row = &img.data[(y * img.width + x0) * 3..(y * img.width + x0 + size) * 3];
        // rounding as an 8-bit output would
        out.extend(row.iter().map(|&v| ((u32::from(v) * 255 + 32767) / 65535) as u8));
    }
    (x0, y0, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test image with structure (stripes, checks) and noise-like texture.
    fn image(w: usize, h: usize, f: impl Fn(usize, usize, usize) -> u16) -> Rgb16 {
        let data = (0..w * h * 3).map(|i| f((i / 3) % w, (i / 3) / w, i % 3)).collect();
        Rgb16 { width: w, height: h, data }
    }

    fn base(x: usize, y: usize, c: usize) -> u16 {
        let hash = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663) ^ c.wrapping_mul(83_492_791)) % 2000;
        (20_000 + (x / 7 % 2) * 9000 + (y % 50) * 100 + hash) as u16
    }

    #[test]
    fn identical_images_are_bit_identical() {
        let a = image(256, 192, base);
        let r = compare(&a, &image(256, 192, base)).unwrap();
        assert_eq!(r.verdict(&LIMITS), Verdict::BitIdentical);
        assert_eq!(r.de_max, 0.0);
    }

    #[test]
    fn rounding_noise_is_indistinguishable() {
        let a = image(256, 192, base);
        let b = image(256, 192, |x, y, c| base(x, y, c) + u16::from((x * 31 + y * 17 + c) % 97 == 0));
        let r = compare(&a, &b).unwrap();
        assert_eq!(r.verdict(&LIMITS), Verdict::Indistinguishable, "{}", r.line());
    }

    #[test]
    fn row_bands_are_visible() {
        // a faint band every 32 rows: tiny in the mean, but a stripe
        let a = image(256, 192, base);
        let b = image(256, 192, |x, y, c| base(x, y, c) + if y % 32 == 0 { 150 } else { 0 });
        let r = compare(&a, &b).unwrap();
        assert_eq!(r.verdict(&LIMITS), Verdict::Visible, "{}", r.line());
        assert!(r.violations(&LIMITS).iter().any(|v| v.contains("row")), "{:?}", r.violations(&LIMITS));
    }

    #[test]
    fn a_softer_image_is_visible() {
        let a = image(256, 192, base);
        // horizontal 1-2-1 blur
        let b = image(256, 192, |x, y, c| {
            let l = base(x.saturating_sub(1), y, c) as u32;
            let r = base((x + 1).min(255), y, c) as u32;
            ((l + 2 * base(x, y, c) as u32 + r) / 4) as u16
        });
        let r = compare(&a, &b).unwrap();
        assert_eq!(r.verdict(&LIMITS), Verdict::Visible, "{}", r.line());
    }
}
