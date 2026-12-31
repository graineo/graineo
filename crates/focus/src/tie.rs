//! Two frames of a stack compared: how one lies on the other, and how firmly the pictures say so. [`crate::settle`]
//! finds the motions of the whole stack from many of these.
//!
//! What misleads such a comparison is not noise but whole things that differ: blur that grows from frame to frame, a
//! lamp that flickers, an edge covering what is behind it. The first two are fitted along; the last shows as parts of
//! the picture that disagree, and makes the comparison count less.

use crate::compare::{Ask, Comparer, Model, Over};
use crate::compare_card::Copies;
use crate::geometry::{Breathing, Levels, FREE, NONE};
use merge_core::align::{Centre, Motion, Spot, Sums};
use merge_core::img::{max_filter, Img};
use merge_core::{Control, Error};

/// Frame `j` compared with frame `i`, which already lay in its place of the chain.
pub struct Tie {
    pub i: usize,
    pub j: usize,
    pub bond: Bond,
}

/// What two pictures say about how they lie on each other.
#[derive(Clone, Copy, Debug)]
pub struct Bond {
    pub m: Breathing,
    /// inverse of the covariance of the parameters
    pub firm: [[f64; FREE]; FREE],
}

/// Weight per sample that holds stretch and shear, and the light and blur terms, near zero: only so that a picture
/// without structure has an answer at all.
const HOLD: f64 = 1e-3;
const LIGHT: f64 = 0.01;
/// The light by which the frames differ (a factor: even, slope across and down, towards the corners), then the blur
/// (even, slope across and down).
const LIGHTS: usize = 4;
const OTHERS: usize = LIGHTS + 3;
/// The fit ends when a step moves less than this (pixels of the level).
const STILL: f64 = 0.02;
const STEPS: usize = 8;
/// Longest edge of the level compared (pixels). Finer detail shows only where a frame is sharp, which is elsewhere in
/// the next one; it adds noise and time.
pub const FINEST: usize = 800;
/// Pixels around a blown highlight that do not count.
const RIM: usize = 2;
/// Parts of the picture (across, down) asked one by one.
const PARTS: (usize, usize) = (12, 8);

/// One frame on another, with the light and the blur by which they differ.
#[derive(Clone, Copy)]
pub(crate) struct Comparison(Breathing);

impl Comparison {
    #[cfg(test)]
    pub fn of(m: Breathing) -> Comparison {
        Comparison(m)
    }

    pub fn motion(&self) -> &Breathing {
        &self.0
    }
}

impl Motion for Comparison {
    fn parameters(&self) -> usize {
        FREE + OTHERS
    }

    #[inline]
    fn map(&self, x: f64, y: f64, c: &Centre) -> (f64, f64) {
        self.0.at(x, y, c)
    }

    #[inline]
    fn gradient(&self, x: f64, y: f64, c: &Centre, s: &Spot, jq: &mut [f64]) {
        let (u, v) = ((x - c.cx) / c.s, (y - c.cy) / c.s);
        let (moved, others) = jq.split_at_mut(FREE);
        moved.copy_from_slice(&self.0.slopes(u, v, s.gx * c.s, s.gy * c.s));
        others.copy_from_slice(&[s.value, s.value * u, s.value * v, s.value * (u * u + v * v), s.bend, s.bend * u, s.bend * v]);
    }

    fn step(&mut self, d: &[f64]) {
        let p = self.0.parameters();
        self.0 = Breathing::of_parameters(&std::array::from_fn(|q| p[q] + d[q]));
    }

    fn arrived(&self, d: &[f64], c: &Centre) -> bool {
        d[..FREE].iter().map(|v| v.abs()).sum::<f64>() * c.s < STILL
    }

    fn prior(&self, q: usize) -> (f64, f64) {
        match q {
            4 | 5 => (HOLD, self.0.parameters()[q]),
            // found anew in every step
            _ if q >= FREE => (LIGHT, 0.0),
            _ => (0.0, 0.0),
        }
    }
}

/// What a comparison looks at of a picture: the finest level no larger than [`FINEST`] and the next one, without the rims
/// of blown highlights (above `hi`).
pub fn looked_at(l: &Levels, hi: f32) -> Levels {
    let first = l.first_within(FINEST);
    let (img, centre) = l.img[first..].iter().zip(&l.centre[first..]).take(2).enumerate().map(|(k, (i, c))| (without_rims(i, hi, RIM >> k), *c)).unzip();
    Levels { img, centre, px: l.px * (1usize << first) as f64, copies: Copies::default() }
}

/// Fit `m` onto each of `onto` from a `start` that is nearly right, on two levels (all [`looked_at`]). Values outside
/// `lo` … `hi` do not count.
pub(crate) fn bonds(by: &mut Comparer, onto: &[&Levels], m: &Levels, start: &Breathing, lo: f32, hi: f32, ctl: &Control) -> Result<Vec<Bond>, Error> {
    let mut asks: Vec<Ask> = onto.iter().map(|r| Ask { r: (r, 0), m: (m, 0), model: Model::Tie(Comparison(*start)), lo, hi, over: Over::All(1) }).collect();
    for level in [1, 0] {
        ctl.check()?;
        if m.img.len() > level && onto.iter().all(|r| r.img.len() > level) {
            asks.iter_mut().for_each(|a| (a.r.1, a.m.1) = (level, level));
            by.refine(&mut asks, STEPS);
        }
    }
    asks.iter_mut().for_each(|a| a.over = Over::Parts(PARTS.0, PARTS.1));
    let large = asks.iter().all(|a| a.reference().w >= 3 && a.reference().h >= 3);
    let sums = if large { by.sums(&asks) } else { vec![Vec::new(); asks.len()] };
    let bond = |(a, parts): (&Ask, Vec<Sums>)| {
        let Model::Tie(f) = a.model else { unreachable!("a comparison stays one") };
        Bond { m: f.0, firm: firmness(&parts, f.parameters()).unwrap_or_default() }
    };
    Ok(asks.iter().zip(sums).map(bond).collect())
}

/// Without what lies within `by` pixels of a blown highlight: its disc grows with the blur, and a rim that moves
/// outwards looks like another scale.
fn without_rims(i: &Img, hi: f32, by: usize) -> Img {
    let blown: Vec<f32> = i.p.iter().map(|v| if *v >= hi { 1.0 } else { 0.0 }).collect();
    let near = max_filter(&blown, i.w, i.h, by);
    Img { w: i.w, h: i.h, p: i.p.iter().zip(&near).map(|(p, n)| if *n > 0.0 { NONE } else { *p }).collect() }
}

/// How firmly two pictures hold the `n` parameters of a fit: from how much the `parts` of the picture pull in different
/// directions (sandwich estimate), never less scatter than plain noise has.
fn firmness(parts: &[Sums], n: usize) -> Option<[[f64; FREE]; FREE]> {
    if parts.is_empty() {
        return None;
    }
    let mut all = Sums::new(n);
    parts.iter().for_each(|p| all.add(p));
    let noise = all.e2 / all.count.max(1.0);
    let at = |s: &Sums, p: usize, q: usize| s.a[p * (n + 1) + q];
    let hold: Vec<f64> = (0..n * n).map(|i| at(&all, i / n, i % n) * if i / n == i % n { 1.0 + 1e-9 } else { 1.0 } + if i / n == i % n { 1e-12 } else { 0.0 }).collect();
    let pull: Vec<f64> = (0..n * n).map(|i| noise * at(&all, i / n, i % n) + parts.iter().map(|s| at(s, i / n, n) * at(s, i % n, n)).sum::<f64>()).collect();
    let loose = inverse(&hold, n)?;
    let times = |x: &[f64], y: &[f64]| -> Vec<f64> { (0..n * n).map(|i| (0..n).map(|k| x[i / n * n + k] * y[k * n + i % n]).sum()).collect() };
    let scatter = times(&times(&loose, &pull), &loose);
    let own: Vec<f64> = (0..FREE * FREE).map(|i| scatter[i / FREE * n + i % FREE] + if i / FREE == i % FREE { 1e-12 } else { 0.0 }).collect();
    let firm = inverse(&own, FREE)?;
    firm.iter().all(|v| v.is_finite()).then(|| std::array::from_fn(|p| std::array::from_fn(|q| 0.5 * (firm[p * FREE + q] + firm[q * FREE + p]))))
}

/// Inverse of an n × n matrix (Gauss-Jordan with row pivoting); `None`: there is none.
fn inverse(m: &[f64], n: usize) -> Option<Vec<f64>> {
    let mut a = m.to_vec();
    let mut b: Vec<f64> = (0..n * n).map(|i| if i / n == i % n { 1.0 } else { 0.0 }).collect();
    for c in 0..n {
        let pivot = (c..n).max_by(|&i, &j| a[i * n + c].abs().total_cmp(&a[j * n + c].abs()))?;
        let v = a[pivot * n + c];
        if v == 0.0 || !v.is_finite() {
            return None;
        }
        for x in [&mut a, &mut b] {
            for k in 0..n {
                x.swap(c * n + k, pivot * n + k);
                x[c * n + k] /= v;
            }
        }
        for r in (0..n).filter(|r| *r != c) {
            let f = a[r * n + c];
            for x in [&mut a, &mut b] {
                for k in 0..n {
                    x[r * n + k] -= f * x[c * n + k];
                }
            }
        }
    }
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_undoes() {
        let m = [0.0, 2.0, 1.0, 1.0, 0.0, 3.0, 4.0, 1.0, 0.0];
        let i = inverse(&m, 3).unwrap();
        for r in 0..3 {
            for c in 0..3 {
                let v: f64 = (0..3).map(|k| m[r * 3 + k] * i[k * 3 + c]).sum();
                assert!((v - if r == c { 1.0 } else { 0.0 }).abs() < 1e-12);
            }
        }
        assert!(inverse(&[1.0, 2.0, 2.0, 4.0], 2).is_none());
    }
}
