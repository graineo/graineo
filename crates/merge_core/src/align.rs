//! Global alignment of one frame onto the reference: coarse integer search on a ≈ 160 px pyramid level, then
//! coarse-to-fine Gauss-Newton on log-luma proxies (Lucas-Kanade family, Baker & Matthews 2004) for a similarity
//! model (translation, scale, rotation). Both proxies are clamped to the common valid range, so frames of different
//! exposure compare directly and clipped or noisy areas are flat and do not contribute.

use crate::img::Img;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Projective warp in normalised coordinates u = (x − cx)/s, s = max(w, h)/2, so the same parameters hold on every
/// pyramid level and at full resolution. Maps reference coordinates to frame coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Warp {
    pub p: [f64; 8],
}

impl Warp {
    #[inline]
    pub fn apply(&self, x: f64, y: f64, cx: f64, cy: f64, s: f64) -> (f64, f64) {
        let p = &self.p;
        let (u, v) = ((x - cx) / s, (y - cy) / s);
        let xx = (1.0 + p[0]) * u + p[1] * v + p[2];
        let yy = p[3] * u + (1.0 + p[4]) * v + p[5];
        let z = p[6] * u + p[7] * v + 1.0;
        (cx + s * xx / z, cy + s * yy / z)
    }

    /// d(x', y')/dp
    pub fn jac(&self, x: f64, y: f64, cx: f64, cy: f64, s: f64) -> ([f64; 8], [f64; 8]) {
        let p = &self.p;
        let (u, v) = ((x - cx) / s, (y - cy) / s);
        let xx = (1.0 + p[0]) * u + p[1] * v + p[2];
        let yy = p[3] * u + (1.0 + p[4]) * v + p[5];
        let z = p[6] * u + p[7] * v + 1.0;
        let iz = s / z;
        let jx = [u * iz, v * iz, iz, 0.0, 0.0, 0.0, -xx * u * iz / z, -xx * v * iz / z];
        let jy = [0.0, 0.0, 0.0, u * iz, v * iz, iz, -yy * u * iz / z, -yy * v * iz / z];
        (jx, jy)
    }

    pub fn is_identity(&self) -> bool {
        self.p.iter().all(|v| *v == 0.0)
    }

    /// Translation (pixels), rotation (degrees) and scale of a similarity warp for an image of size `w × h`.
    pub fn describe(&self, w: usize, h: usize) -> (f64, f64, f64, f64) {
        let s = w.max(h) as f64 / 2.0;
        let a = 1.0 + self.p[0];
        let b = self.p[3];
        (self.p[2] * s, self.p[5] * s, b.atan2(a).to_degrees(), (a * a + b * b).sqrt())
    }

    /// Largest displacement of the four image corners (pixels) – the size of the move this warp corrects.
    pub fn corner_shift(&self, w: usize, h: usize) -> f64 {
        let (cx, cy, s) = (w as f64 / 2.0, h as f64 / 2.0, w.max(h) as f64 / 2.0);
        [(0.0, 0.0), (w as f64, 0.0), (0.0, h as f64), (w as f64, h as f64)]
            .iter()
            .map(|&(x, y)| {
                let (a, b) = self.apply(x, y, cx, cy, s);
                ((a - x).powi(2) + (b - y).powi(2)).sqrt()
            })
            .fold(0.0, f64::max)
    }
}

/// Largest scale change, rotation (degrees) and corner shift (fraction of the long edge) a measured alignment may
/// have: frames of one bracket, from a tripod or hand-held. Beyond that the measurement went astray.
pub const MAX_SCALE: f64 = 1.25;
pub const MAX_ROTATION: f64 = 15.0;
pub const MAX_SHIFT: f64 = 0.35;

impl Warp {
    /// Can this be the alignment of two frames of one bracket (finite, within [`MAX_SCALE`], [`MAX_ROTATION`] and
    /// [`MAX_SHIFT`])?
    pub fn plausible(&self, w: usize, h: usize) -> bool {
        if !self.p.iter().all(|v| v.is_finite()) {
            return false;
        }
        let (_, _, rotation, scale) = self.describe(w, h);
        scale <= MAX_SCALE && scale >= 1.0 / MAX_SCALE && rotation.abs() <= MAX_ROTATION && self.corner_shift(w, h) <= MAX_SHIFT * w.max(h) as f64
    }
}

/// How well the frame proxy `m` under `warp` agrees with the reference proxy `r` (both log-clamped with the bounds
/// `lo`/`hi`, as for [`align`]): the correlation of the two on a coarse level (≈ 160 px), over the places both show
/// inside the common valid range. 1 = the same picture, about 0 = unrelated pictures. `None` when too little of
/// the two overlaps to tell (less than 5 % of the level) or one of them is flat there.
pub fn agreement(r: &Img, m: &Img, warp: &Warp, lo: f32, hi: f32) -> Option<f64> {
    let (llo, lhi) = (lo.log2() + 0.05, hi.log2() - 0.05);
    let (mut r, mut m) = (r.clone(), m.clone());
    while r.w.min(r.h) > 160 {
        r = r.half();
        m = m.half();
    }
    if r.w < 3 || r.h < 3 || (m.w, m.h) != (r.w, r.h) || !warp.p.iter().all(|v| v.is_finite()) {
        return None;
    }
    let (cx, cy, s) = (r.w as f64 / 2.0, r.h as f64 / 2.0, r.w.max(r.h) as f64 / 2.0);
    let (mut n, mut sa, mut sb, mut saa, mut sbb, mut sab) = (0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
    for y in 0..r.h {
        for x in 0..r.w {
            let a = r.at(x, y);
            if a <= llo || a >= lhi {
                continue;
            }
            let (xw, yw) = warp.apply(x as f64, y as f64, cx, cy, s);
            let Some(b) = m.sample(xw, yw) else { continue };
            if b <= llo || b >= lhi {
                continue;
            }
            let (a, b) = (a as f64, b as f64);
            n += 1.0;
            sa += a;
            sb += b;
            saa += a * a;
            sbb += b * b;
            sab += a * b;
        }
    }
    if n < 64.0 || n < 0.05 * (r.w * r.h) as f64 {
        return None;
    }
    let (va, vb) = (saa / n - (sa / n).powi(2), sbb / n - (sb / n).powi(2));
    if va <= 1e-9 || vb <= 1e-9 {
        return None;
    }
    Some(((sab / n - sa / n * sb / n) / (va * vb).sqrt()).clamp(-1.0, 1.0))
}

/// Motion model of the alignment.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    Translation,
    Similarity,
}

impl Model {
    fn n(self) -> usize {
        match self {
            Model::Translation => 2,
            Model::Similarity => 4,
        }
    }

    /// dp/dq as (p index, q index, factor)
    fn map(self) -> &'static [(usize, usize, f64)] {
        match self {
            Model::Translation => &[(2, 0, 1.0), (5, 1, 1.0)],
            Model::Similarity => &[(2, 0, 1.0), (5, 1, 1.0), (0, 2, 1.0), (4, 2, 1.0), (1, 3, -1.0), (3, 3, 1.0)],
        }
    }
}

/// The frame at the place where a pixel of the reference is looked for.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub value: f64,
    /// slope across and down (per pixel)
    pub gx: f64,
    pub gy: f64,
    /// the four neighbours less four times the place: what a little more blur would add
    pub bend: f64,
}

/// What the refinement ([`refine_level`]) fits: a map from reference to frame coordinates with parameters.
pub trait Motion: Copy + Sync {
    /// number of parameters fitted now
    fn parameters(&self) -> usize;
    /// where the reference position (x, y) lies in the frame
    fn map(&self, x: f64, y: f64, c: &Centre) -> (f64, f64);
    /// add the change of the residual per parameter q to `jq[q]`; for one that moves the place gx·dx'/dq + gy·dy'/dq
    fn gradient(&self, x: f64, y: f64, c: &Centre, s: &Spot, jq: &mut [f64]);
    /// add the solved step to the parameters
    fn step(&mut self, d: &[f64]);
    /// whether the step `d` was so small that no other is needed
    fn arrived(&self, d: &[f64], c: &Centre) -> bool {
        d.iter().map(|v| v.abs()).sum::<f64>() * c.s < 1e-3
    }
    /// pull of parameter q towards zero: (weight per sample, its value now)
    fn prior(&self, _q: usize) -> (f64, f64) {
        (0.0, 0.0)
    }
}

/// Centre and half long edge of an image, for the normalised coordinates of a [`Motion`].
#[derive(Clone, Copy, Debug)]
pub struct Centre {
    pub cx: f64,
    pub cy: f64,
    pub s: f64,
}

impl Centre {
    pub fn of(w: usize, h: usize) -> Centre {
        Centre { cx: w as f64 / 2.0, cy: h as f64 / 2.0, s: w.max(h) as f64 / 2.0 }
    }
}

/// A [`Warp`] fitted with one of the plain models.
#[derive(Clone, Copy)]
struct Fitted {
    warp: Warp,
    model: Model,
}

impl Motion for Fitted {
    fn parameters(&self) -> usize {
        self.model.n()
    }
    #[inline]
    fn map(&self, x: f64, y: f64, c: &Centre) -> (f64, f64) {
        self.warp.apply(x, y, c.cx, c.cy, c.s)
    }
    #[inline]
    fn gradient(&self, x: f64, y: f64, c: &Centre, s: &Spot, jq: &mut [f64]) {
        let (jx, jy) = self.warp.jac(x, y, c.cx, c.cy, c.s);
        for &(pi, qi, f) in self.model.map() {
            jq[qi] += f * (s.gx * jx[pi] + s.gy * jy[pi]);
        }
    }
    fn step(&mut self, d: &[f64]) {
        for &(pi, qi, f) in self.model.map() {
            self.warp.p[pi] += f * d[qi];
        }
    }
}

/// Gauss-Jordan solve of the augmented system `a` (n × (n+1)).
fn solve(mut a: Vec<Vec<f64>>) -> Option<Vec<f64>> {
    let n = a.len();
    for c in 0..n {
        let piv = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[piv][c].abs() < 1e-14 {
            return None;
        }
        a.swap(c, piv);
        for r in 0..n {
            if r != c {
                let f = a[r][c] / a[c][c];
                for k in c..=n {
                    a[r][k] -= f * a[c][k];
                }
            }
        }
    }
    Some((0..n).map(|i| a[i][n] / a[i][i]).collect())
}

/// The normal equations of a part of a picture.
#[derive(Clone, Debug)]
pub struct Sums {
    /// n rows of n + 1: the matrix and, last, the right side
    pub a: Vec<f64>,
    /// sum of the squared residuals
    pub e2: f64,
    /// samples that count
    pub count: f64,
}

impl Sums {
    pub fn new(n: usize) -> Sums {
        Sums { a: vec![0.0; n * (n + 1)], e2: 0.0, count: 0.0 }
    }

    pub fn add(&mut self, o: &Sums) {
        self.a.iter_mut().zip(&o.a).for_each(|(a, b)| *a += b);
        self.e2 += o.e2;
        self.count += o.count;
    }
}

/// Residual (units of the images) beyond which a sample counts less.
pub const HUBER: f64 = 0.15;

/// Every `step`-th pixel of `xs` × `ys` (inside, one pixel from the edge) of the reference `ri` against the frame `mi`
/// under `wp`, with Huber weights. Samples outside `llo` … `lhi` do not count; `c`: the centre of the level.
#[allow(clippy::too_many_arguments)]
pub fn gather<M: Motion>(ri: &Img, mi: &Img, wp: &M, c: &Centre, llo: f32, lhi: f32, xs: std::ops::Range<usize>, ys: std::ops::Range<usize>, step: usize) -> Sums {
    let n = wp.parameters();
    let mut o = Sums::new(n);
    let mut jq = vec![0f64; n];
    for y in ys.step_by(step) {
        for x in xs.clone().step_by(step) {
            let rv = ri.at(x, y);
            if rv <= llo || rv >= lhi {
                continue;
            }
            let (xw, yw) = wp.map(x as f64, y as f64, c);
            let (Some(mv), Some(l), Some(rr), Some(u), Some(d)) =
                (mi.sample(xw, yw), mi.sample(xw - 1.0, yw), mi.sample(xw + 1.0, yw), mi.sample(xw, yw - 1.0), mi.sample(xw, yw + 1.0))
            else {
                continue;
            };
            if mv <= llo || mv >= lhi {
                continue;
            }
            let spot = Spot { value: mv as f64, gx: 0.5 * (rr - l) as f64, gy: 0.5 * (d - u) as f64, bend: (l + rr + u + d - 4.0 * mv) as f64 };
            let res = (mv - rv) as f64;
            let wt = if res.abs() < HUBER { 1.0 } else { HUBER / res.abs() };
            jq.iter_mut().for_each(|v| *v = 0.0);
            wp.gradient(x as f64, y as f64, c, &spot, &mut jq);
            for (row, jp) in o.a.chunks_exact_mut(n + 1).zip(&jq) {
                let wj = wt * jp;
                row.iter_mut().zip(&jq).for_each(|(a, jq)| *a += wj * jq);
                row[n] -= wj * res;
            }
            o.e2 += res * res;
            o.count += 1.0;
        }
    }
    o
}

/// One step of Gauss-Newton from the sums of all samples: solve, move `wp`. `true`: no further step is needed (or none
/// can be found).
pub fn advance<M: Motion>(sums: &Sums, wp: &mut M, c: &Centre) -> bool {
    let (n, w0) = (wp.parameters(), *wp);
    let mut a: Vec<Vec<f64>> = sums.a.chunks_exact(n + 1).map(|r| r.to_vec()).collect();
    for (q, row) in a.iter_mut().enumerate() {
        let (weight, value) = w0.prior(q);
        if weight > 0.0 {
            row[q] += weight * sums.count;
            row[n] -= weight * sums.count * value;
        }
    }
    let Some(d) = solve(a) else { return true };
    wp.step(&d);
    w0.arrived(&d, c)
}

/// One pyramid level of Gauss-Newton with Huber weights; returns the RMS residual (units of the images). Samples
/// outside `llo` … `lhi` do not count; `c`: the centre of the level.
#[allow(clippy::too_many_arguments)]
pub fn refine_level<M: Motion>(ri: &Img, mi: &Img, wp: &mut M, c: &Centre, llo: f32, lhi: f32, step: usize, iters: usize) -> f64 {
    let n = wp.parameters();
    let mut rms = 0.0;
    if ri.w < 3 || ri.h < 3 {
        return rms;
    }
    for _ in 0..iters {
        let w0 = *wp;
        let rows: Vec<Sums> = (1..ri.h - 1).into_par_iter().step_by(step).map(|y| gather(ri, mi, &w0, c, llo, lhi, 1..ri.w - 1, y..y + 1, step)).collect();
        let mut sums = Sums::new(n);
        rows.iter().for_each(|r| sums.add(r));
        rms = (sums.e2 / sums.count.max(1.0)).sqrt();
        if advance(&sums, wp, c) {
            break;
        }
    }
    rms
}

/// Result of [`align`]: the warp and the RMS residual of the finest level (log2 units).
pub struct Aligned {
    pub warp: Warp,
    pub rms: f64,
}

/// Coarse-to-fine alignment of `m` onto `r` (both log-clamped proxies with the bounds `lo`/`hi` in linear units).
pub fn align(r: &Img, m: &Img, lo: f32, hi: f32, model: Model) -> Aligned {
    let (llo, lhi) = (lo.log2() + 0.05, hi.log2() - 0.05);
    let mut pr = vec![r.clone()];
    let mut pm = vec![m.clone()];
    while pr.last().map_or(0, |l| l.w.min(l.h)) > 160 {
        let a = pr.last().unwrap().half();
        let b = pm.last().unwrap().half();
        pr.push(a);
        pm.push(b);
    }
    let top = pr.len() - 1;
    let (rt, mt) = (&pr[top], &pm[top]);
    // integer search ±10 px on the top level (≈ ±640 px at full resolution of a 24 MP frame)
    let rad = 10i64.min(rt.w.min(rt.h) as i64 / 4);
    let best = (-rad..=rad)
        .into_par_iter()
        .flat_map_iter(|dy| (-rad..=rad).map(move |dx| (dx, dy)))
        .map(|(dx, dy)| {
            let (mut s, mut n) = (0f64, 0f64);
            for y in (rad as usize)..rt.h - rad as usize {
                for x in (rad as usize)..rt.w - rad as usize {
                    let a = rt.at(x, y);
                    let b = mt.at((x as i64 + dx) as usize, (y as i64 + dy) as usize);
                    s += (a - b).abs() as f64;
                    n += 1.0;
                }
            }
            (s / f64::max(n, 1.0), dx, dy)
        })
        .reduce(|| (f64::MAX, 0, 0), |a, b| if b.0 < a.0 || (b.0 == a.0 && (b.1.abs() + b.2.abs()) < (a.1.abs() + a.2.abs())) { b } else { a });
    let st = rt.w.max(rt.h) as f64 / 2.0;
    let mut warp = Warp::default();
    warp.p[2] = best.1 as f64 / st;
    warp.p[5] = best.2 as f64 / st;
    let mut fit = Fitted { warp, model };
    let mut rms = 0.0;
    for lv in (0..=top).rev() {
        let step = if lv == 0 { 2 } else { 1 };
        rms = refine_level(&pr[lv], &pm[lv], &mut fit, &Centre::of(pr[lv].w, pr[lv].h), llo, lhi, step, 12);
    }
    Aligned { warp: fit.warp, rms }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smooth test scene with structure at several scales.
    fn scene(x: f64, y: f64) -> f32 {
        let v: f64 = 0.3 + 0.12 * (x * 0.031).sin() * (y * 0.023).cos() + 0.08 * ((x + 2.0 * y) * 0.071).sin() + 0.05 * ((x * 0.13).cos() * (y * 0.11).sin());
        v.max(0.01) as f32
    }

    fn render(w: usize, h: usize, warp: &Warp, gain: f32) -> Img {
        let (cx, cy, s) = (w as f64 / 2.0, h as f64 / 2.0, w.max(h) as f64 / 2.0);
        // `warp` maps reference → frame, so the frame shows the scene at the inverse position: render the frame as
        // scene(warp⁻¹(x)); for small similarity warps the inverse is found by a fixed-point iteration
        let p = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f64, (i / w) as f64);
                let (mut u, mut v) = (x, y);
                for _ in 0..20 {
                    let (a, b) = warp.apply(u, v, cx, cy, s);
                    u += x - a;
                    v += y - b;
                }
                scene(u, v) * gain
            })
            .collect();
        Img { w, h, p }
    }

    #[test]
    fn recovers_known_similarity() {
        // wide, tall, square
        for (w, h) in [(640, 420), (420, 640), (512, 512)] {
            recovers(w, h);
        }
    }

    fn recovers(w: usize, h: usize) {
        let s = w.max(h) as f64 / 2.0;
        let a = 0.3f64.to_radians();
        let sc = 1.0005;
        let truth = Warp { p: [sc * a.cos() - 1.0, -sc * a.sin(), 7.3 / s, sc * a.sin(), sc * a.cos() - 1.0, -4.6 / s, 0.0, 0.0] };
        let r = render(w, h, &Warp::default(), 1.0);
        let m = render(w, h, &truth, 0.25);
        let (lo, hi) = (0.004, 0.9);
        let rr = r.log_clamped(1.0, lo, hi);
        let mm = m.log_clamped(0.25, lo, hi);
        let got = align(&rr, &mm, lo, hi, Model::Similarity);
        // compare the mapping of the corners
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let mut err: f64 = 0.0;
        for (x, y) in [(0.0, 0.0), (w as f64, 0.0), (0.0, h as f64), (w as f64, h as f64)] {
            let (a, b) = got.warp.apply(x, y, cx, cy, s);
            let (c, d) = truth.apply(x, y, cx, cy, s);
            err = err.max(((a - c).powi(2) + (b - d).powi(2)).sqrt());
        }
        println!("{w} x {h}: corner error {err:.3} px");
        assert!(err < 0.1, "{w} x {h}: corner error {err:.3} px");
    }
}
