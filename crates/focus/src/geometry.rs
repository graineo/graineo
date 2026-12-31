//! How a frame of a focus stack lies on the reference: focusing changes the field of view ("focus breathing") and a
//! little of the distortion, the rest is what a tripod or a hand moves. Affine map with a radial term, fitted coarse to
//! fine: a similarity first, the full model on the finer levels, its extra terms held back by a weak prior so that a
//! frame with little structure does not bend. The idea to raise the model with the level follows what focus stackers do
//! in general (Hugin optimises field of view and distortion of a stack); the code is graineo's own.

use crate::compare::{Ask, Comparer, Model, Over};
use crate::compare_card::Copies;
use merge_core::align::{Centre, Motion, Spot};
use merge_core::img::Img;
use merge_core::{Control, Error};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Map from reference to frame in normalised coordinates (origin in the middle of the sensor, half the long edge = 1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Breathing {
    /// affine part minus identity: x' = (1 + a0)·x + a1·y + a2, y' = a3·x + (1 + a4)·y + a5
    pub a: [f64; 6],
    /// radial term, applied first: r → r·(1 + k·r²)
    pub k: f64,
}

/// Largest scale change against the reference, rotation (degrees) and shift (fraction of the long edge) of a frame of
/// one stack.
pub const MAX_SCALE: f64 = 1.25;
pub const MAX_ROTATION: f64 = 10.0;
pub const MAX_SHIFT: f64 = 0.2;

/// Number of parameters of a [`Breathing`].
pub const FREE: usize = 7;

impl Breathing {
    #[inline]
    pub fn apply(&self, u: f64, v: f64) -> (f64, f64) {
        let g = 1.0 + self.k * (u * u + v * v);
        let (uu, vv) = (u * g, v * g);
        ((1.0 + self.a[0]) * uu + self.a[1] * vv + self.a[2], self.a[3] * uu + (1.0 + self.a[4]) * vv + self.a[5])
    }

    /// Where the pixel position (x, y) of the reference lies in the frame.
    #[inline]
    pub fn at(&self, x: f64, y: f64, c: &Centre) -> (f64, f64) {
        let (u, v) = self.apply((x - c.cx) / c.s, (y - c.cy) / c.s);
        (c.cx + c.s * u, c.cy + c.s * v)
    }

    /// Scale of the frame against the reference (1 = the same field of view).
    pub fn scale(&self) -> f64 {
        let (a, b, c, d) = (1.0 + self.a[0], self.a[1], self.a[3], 1.0 + self.a[4]);
        (a * d - b * c).abs().sqrt()
    }

    pub fn rotation(&self) -> f64 {
        (self.a[3] - self.a[1]).atan2(2.0 + self.a[0] + self.a[4]).to_degrees()
    }

    pub fn plausible(&self) -> bool {
        let finite = self.a.iter().all(|v| v.is_finite()) && self.k.is_finite();
        let s = self.scale();
        finite && s < MAX_SCALE && s > 1.0 / MAX_SCALE && self.rotation().abs() < MAX_ROTATION && self.a[2].hypot(self.a[5]) < 2.0 * MAX_SHIFT && self.k.abs() < 0.1
    }

    /// As independent parameters: shift x, shift y, scale, rotation, stretch, shear, radial term.
    pub fn parameters(&self) -> [f64; FREE] {
        let a = &self.a;
        [a[2], a[5], 0.5 * (a[0] + a[4]), 0.5 * (a[3] - a[1]), 0.5 * (a[0] - a[4]), 0.5 * (a[1] + a[3]), self.k]
    }

    pub fn of_parameters(p: &[f64; FREE]) -> Breathing {
        Breathing { a: [p[2] + p[4], p[5] - p[3], p[0], p[3] + p[5], p[2] - p[4], p[1]], k: p[6] }
    }

    /// Change of the brightness found for the place (u, v) of the reference per change of every parameter, where the
    /// frame has the slope (gx, gy).
    #[inline]
    pub fn slopes(&self, u: f64, v: f64, gx: f64, gy: f64) -> [f64; FREE] {
        let r2 = u * u + v * v;
        let g = 1.0 + self.k * r2;
        let (uu, vv) = (u * g, v * g);
        let a = &self.a;
        let radial = r2 * (gx * ((1.0 + a[0]) * u + a[1] * v) + gy * (a[3] * u + (1.0 + a[4]) * v));
        [gx, gy, gx * uu + gy * vv, gy * uu - gx * vv, gx * uu - gy * vv, gx * vv + gy * uu, radial]
    }

    /// The motion the step from `before` to `self` would lead to when it goes on: the start of the next frame.
    pub fn onwards(&self, before: &Breathing) -> Breathing {
        Breathing { a: std::array::from_fn(|i| 2.0 * self.a[i] - before.a[i]), k: 2.0 * self.k - before.k }
    }
}

/// Weight per sample that holds stretch and shear near zero, and scale, rotation and radial term near their start (the
/// trend of the frames before): blurred frames and lines in one direction leave them open. The focus moves evenly, and
/// with it scale and radial term; a hand turns the camera as it likes.
const HOLD: f64 = 1.0;
const SCALE: f64 = 3.0;
const ROTATION: f64 = 0.3;
const RADIAL: f64 = 10.0;
/// The same for the light (log2) that changed unevenly between two frames, a flickering lamp: it is found along with
/// the motion and dropped. Without it the fit bends the frame until its shading matches.
const LIGHT: f64 = 0.01;
/// Even part, slope across and down, towards the corners.
const LIGHTS: usize = 4;

/// A frame laid onto its neighbour.
#[derive(Clone, Copy)]
pub(crate) struct Fit {
    m: Breathing,
    start: Breathing,
    full: bool,
}

impl Fit {
    /// Around `m`, with all parameters or without the ones only fine levels tell.
    pub fn of(m: Breathing, full: bool) -> Fit {
        Fit { m, start: m, full }
    }

    pub fn motion(&self) -> &Breathing {
        &self.m
    }

    /// How many of the parameters move the picture (the first ones); the others are light.
    pub fn moving(&self) -> usize {
        self.parameters() - LIGHTS
    }
}

impl Motion for Fit {
    fn parameters(&self) -> usize {
        LIGHTS + if self.full { FREE } else { 4 }
    }

    #[inline]
    fn map(&self, x: f64, y: f64, c: &Centre) -> (f64, f64) {
        self.m.at(x, y, c)
    }

    // parameters: shift x, shift y, scale, rotation, (stretch, shear, radial,) light
    #[inline]
    fn gradient(&self, x: f64, y: f64, c: &Centre, s: &Spot, jq: &mut [f64]) {
        let (u, v) = ((x - c.cx) / c.s, (y - c.cy) / c.s);
        let (moved, light) = jq.split_at_mut(jq.len() - LIGHTS);
        moved.iter_mut().zip(self.m.slopes(u, v, s.gx * c.s, s.gy * c.s)).for_each(|(j, l)| *j += l);
        light.iter_mut().zip([1.0, u, v, u * u + v * v]).for_each(|(j, l)| *j += l);
    }

    fn step(&mut self, d: &[f64]) {
        let a = &mut self.m.a;
        a[2] += d[0];
        a[5] += d[1];
        a[0] += d[2];
        a[4] += d[2];
        a[3] += d[3];
        a[1] -= d[3];
        if self.full {
            a[0] += d[4];
            a[4] -= d[4];
            a[1] += d[5];
            a[3] += d[5];
            self.m.k += d[6];
        }
    }

    fn prior(&self, q: usize) -> (f64, f64) {
        let (a, b) = (&self.m.a, &self.start.a);
        // the light is not kept between the steps: every one finds all of it
        if q + LIGHTS >= self.parameters() {
            return (LIGHT, 0.0);
        }
        match q {
            2 => (SCALE, 0.5 * (a[0] + a[4] - b[0] - b[4])),
            3 => (ROTATION, 0.5 * (a[3] - a[1] - b[3] + b[1])),
            4 => (HOLD, 0.5 * (a[0] - a[4])),
            5 => (HOLD, 0.5 * (a[1] + a[3])),
            6 => (RADIAL, self.m.k - self.start.k),
            _ => (0.0, 0.0),
        }
    }
}

/// Half the size without what the smaller picture cannot hold: averaging pairs alone lets a third of a pattern as fine as
/// its pixels through, as another, coarser pattern that moves its own way and leads the fit astray (cloth, a grid).
/// The six taps lie evenly around the middle of two pixels, so a pixel stays the block of four it stands for.
pub fn half(i: &Img) -> Img {
    const TAPS: [f32; 6] = [1.0 / 32.0, 5.0 / 32.0, 10.0 / 32.0, 10.0 / 32.0, 5.0 / 32.0, 1.0 / 32.0];
    let (w, h) = (i.w / 2, i.h / 2);
    let sum = |v: [f32; 6]| if v.iter().any(|v| *v <= MISSING) { NONE } else { v.iter().zip(TAPS).map(|(v, t)| v * t).sum::<f32>() };
    let mut across = vec![0f32; w * i.h];
    across.par_chunks_mut(w.max(1)).enumerate().for_each(|(y, row)| {
        let from = &i.p[y * i.w..(y + 1) * i.w];
        row.iter_mut().enumerate().for_each(|(x, o)| *o = sum(std::array::from_fn(|k| from[(2 * x + k).saturating_sub(2).min(i.w - 1)])));
    });
    let mut p = vec![0f32; w * h];
    p.par_chunks_mut(w.max(1)).enumerate().for_each(|(y, row)| {
        let from: [&[f32]; 6] = std::array::from_fn(|k| &across[(2 * y + k).saturating_sub(2).min(i.h - 1) * w..][..w]);
        row.iter_mut().enumerate().for_each(|(x, o)| *o = sum(std::array::from_fn(|k| from[k][x])));
    });
    Img { w, h, p }
}

/// Value of samples that do not exist (a warped image outside its frame), far below every brightness.
pub const NONE: f32 = -1.0e3;
/// Samples from here down have been mixed with such.
const MISSING: f32 = -1.0;

/// Image levels, each half the size of the one before, with their centres.
#[derive(Default)]
pub struct Levels {
    pub img: Vec<Img>,
    pub centre: Vec<Centre>,
    /// size of a pixel of the finest level in sensor pixels
    pub px: f64,
    /// those that are on the graphics card
    pub(crate) copies: Copies,
}

impl Levels {
    /// `px`: size of a pixel of `base` in sensor pixels; `w`, `h`: size of the sensor.
    pub fn new(base: Img, px: f64, w: usize, h: usize) -> Levels {
        let mut centre = vec![centre_of(w, h, px)];
        let mut img = vec![base];
        while img.last().is_some_and(|l| l.w.min(l.h) > 120) {
            let next = half(&img[img.len() - 1]);
            centre.push(centre_of(w, h, px * (1usize << img.len()) as f64));
            img.push(next);
        }
        Levels { img, centre, px, copies: Copies::default() }
    }

    /// Nothing of it is needed any more.
    pub fn clear(&mut self) {
        (self.img, self.centre) = (Vec::new(), Vec::new());
        self.copies.clear();
    }

    /// Every value times `k`.
    pub fn brighten(&mut self, k: f32) {
        for i in self.img.iter_mut() {
            i.p.par_iter_mut().for_each(|v| *v *= k);
        }
        self.copies.brighten(k);
    }

    /// The first (finest) level with no edge above `size`, or the coarsest.
    pub fn first_within(&self, size: usize) -> usize {
        self.img.iter().position(|l| l.w.max(l.h) <= size).unwrap_or(self.img.len() - 1)
    }

}

/// Centre of an image whose pixels are blocks of `px` sensor pixels a side (first block at the sensor's origin), in the
/// coordinates of that image.
pub fn centre_of(w: usize, h: usize, px: f64) -> Centre {
    let c = Centre::of(w, h);
    Centre { cx: (c.cx + 0.5) / px - 0.5, cy: (c.cy + 0.5) / px - 0.5, s: c.s / px }
}

/// `m` in the geometry of the reference (bilinear; [`NONE`] outside).
pub fn warp(m: &Img, motion: &Breathing, c: &Centre) -> Img {
    let mut p = vec![NONE; m.w * m.h];
    p.par_chunks_mut(m.w.max(1)).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let (xs, ys) = motion.at(x as f64, y as f64, c);
            if let Some(v) = m.sample(xs, ys) {
                *o = v;
            }
        }
    });
    Img { w: m.w, h: m.h, p }
}

/// Correlation of `r` with `m` under `motion`, over the samples between `lo` and `hi`; `None`: too little to tell.
pub fn agreement(r: &Img, m: &Img, motion: &Breathing, c: &Centre, lo: f32, hi: f32) -> Option<f64> {
    let (mut n, mut sa, mut sb, mut saa, mut sbb, mut sab) = (0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
    for y in 0..r.h {
        for x in 0..r.w {
            let a = r.at(x, y);
            let (xs, ys) = motion.at(x as f64, y as f64, c);
            let Some(b) = m.sample(xs, ys) else { continue };
            if a <= lo || a >= hi || b <= lo || b >= hi {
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
    if n < 0.05 * (r.w * r.h) as f64 || n < 64.0 {
        return None;
    }
    let (va, vb) = (saa / n - (sa / n).powi(2), sbb / n - (sb / n).powi(2));
    (va > 1e-9 && vb > 1e-9).then(|| ((sab / n - sa / n * sb / n) / (va * vb).sqrt()).clamp(-1.0, 1.0))
}

/// How differently two pictures look: mean difference of `r` and `m` under `motion`, moved by (dx, dy) pixels, over
/// about [`LOOKS`] samples between `lo` and `hi`; `None`: too little to tell.
#[allow(clippy::too_many_arguments)]
fn difference(r: &Img, m: &Img, motion: &Breathing, c: &Centre, (dx, dy): (f64, f64), lo: f32, hi: f32) -> Option<f64> {
    let step = ((r.p.len() as f64 / LOOKS as f64).sqrt() as usize).max(1);
    let (mut s, mut n) = (0f64, 0f64);
    // (every row begins elsewhere, so that a pattern does not meet the grid of the samples)
    for (k, y) in (2..r.h.saturating_sub(2)).step_by(step).enumerate() {
        for x in (2 + 3 * k % step..r.w.saturating_sub(2)).step_by(step) {
            let a = r.at(x, y);
            if a <= lo || a >= hi {
                continue;
            }
            let (xs, ys) = motion.at(x as f64, y as f64, c);
            if let Some(b) = m.sample(xs + dx, ys + dy).filter(|b| *b > lo && *b < hi) {
                s += (a - b).abs().min(1.0) as f64;
                n += 1.0;
            }
        }
    }
    (n >= 32.0).then(|| s / n)
}

/// Samples of one [`difference`].
const LOOKS: usize = 4000;
/// Pixels a picture is moved in every direction in the search.
const REACH: i32 = 8;
/// A place is better than another only when the pictures differ by this much less there.
const CLEARLY: f64 = 0.9;
/// The same for a place far from where the frame was expected, looked at in detail: on another repetition of a pattern
/// that is quite even the pictures differ 0.84 times as much as on the right one, by chance (`limits_repeating`).
const FAR_BETTER: f64 = 0.8;
/// Places from which the search goes on.
const CANDIDATES: usize = 24;

/// How the difference grows around `motion`, and where it falls again: (shift, difference), the smallest shift first.
fn valleys(r: &Img, m: &Img, motion: &Breathing, c: &Centre, lo: f32, hi: f32) -> (Vec<((i32, i32), f64)>, f64) {
    let side = 2 * REACH + 1;
    let at = |k: i32| (k % side - REACH, k / side - REACH);
    let d: Vec<f64> = (0..side * side).into_par_iter().map(|k| at(k)).map(|(x, y)| difference(r, m, motion, c, (x as f64, y as f64), lo, hi).unwrap_or(f64::MAX)).collect();
    let deep = |k: &i32| {
        let ((x, y), v) = (at(*k), d[*k as usize]);
        let around = (-1..=1).flat_map(|b| (-1..=1).map(move |a| (a, b))).filter(|p| *p != (0, 0));
        v < f64::MAX && x.abs().max(y.abs()) < REACH && around.into_iter().all(|(a, b)| d[((y + b + REACH) * side + x + a + REACH) as usize] >= v)
    };
    let mut found: Vec<((i32, i32), f64)> = (0..side * side).filter(deep).map(|k| (at(k), d[k as usize])).collect();
    found.sort_by_key(|((x, y), _)| x * x + y * y);
    let mut all: Vec<f64> = d.iter().copied().filter(|v| *v < f64::MAX).collect();
    all.sort_by(f64::total_cmp);
    (found, all.get(all.len() / 2).copied().unwrap_or(0.0))
}

/// Fit `m` onto `r` from `start`: a small search for a shift on the coarsest level, then refinement level by level.
/// Where several places fit alike (a pattern that repeats) the one next to `start` holds, and a coarse level that shows
/// too little to improve anything has no say.
pub(crate) fn fit(by: &mut Comparer, r: &Levels, m: &Levels, start: &Breathing, lo: f32, hi: f32, ctl: &Control) -> Result<Breathing, Error> {
    let top = r.img.len() - 1;
    let ask = |f: Fit, l: usize| Ask { r: (r, l), m: (m, l), model: Model::Chain(f), lo, hi, over: Over::All(if l == 0 { 2 } else { 1 }) };
    let of = |a: &Ask| if let Model::Chain(f) = a.model { f } else { unreachable!("a chain stays one") };
    let differ = |m0: &Breathing, l: usize| difference(&r.img[l], &m.img[l], m0, &r.centre[l], (0.0, 0.0), lo, hi).unwrap_or(f64::MAX);
    let s = r.centre[top].s;
    let moved = |(x, y): (i32, i32)| {
        let mut m0 = *start;
        m0.a[2] += x as f64 / s;
        m0.a[5] += y as f64 / s;
        Fit { start: *start, ..Fit::of(m0, false) }
    };
    let (mut from, _) = valleys(&r.img[top], &m.img[top], start, &r.centre[top], lo, hi);
    from.sort_by(|a, b| a.1.total_cmp(&b.1));
    from.truncate(CANDIDATES);
    let mut asks: Vec<Ask> = std::iter::once((0, 0)).chain(from.iter().map(|f| f.0)).map(|p| ask(moved(p), top)).collect();
    by.refine(&mut asks, 12);
    // as it is, then what the search led to, from near to far
    let far = |f: &Fit| (f.m.a[2] - start.a[2]).hypot(f.m.a[5] - start.a[5]);
    let mut found: Vec<Fit> = asks.iter().map(of).filter(|f| f.m.plausible()).collect();
    found.sort_by(|a, b| far(a).total_cmp(&far(b)));
    let (stay, mut least) = (moved((0, 0)), differ(start, top));
    let mut away = None;
    for c in found {
        let d = differ(&c.m, top);
        if d < CLEARLY * least {
            (away, least) = (Some(c), d);
        }
    }
    let mut finer = |mut f: Fit| -> Result<Breathing, Error> {
        for l in (0..top).rev() {
            ctl.check()?;
            f.full = true;
            let mut ask = [ask(f, l)];
            by.refine(&mut ask, 12);
            let better = of(&ask[0]);
            if l <= FINE || differ(&better.m, l) < CLEARLY * differ(&f.m, l) {
                f = better;
            }
        }
        Ok(f.m)
    };
    let Some(away) = away else { return finer(stay) };
    let there = finer(away)?;
    let pixels = (there.a[2] - start.a[2]).hypot(there.a[5] - start.a[5]) * s;
    if pixels < 1.0 {
        return Ok(there);
    }
    // whether it is worth going there only the detail tells
    let here = finer(stay)?;
    let l = FINE.min(top);
    Ok(if differ(&there, l) < FAR_BETTER * differ(&here, l) { there } else { here })
}

/// The levels that show enough to always be followed.
const FINE: usize = 1;

/// The shortest shift (pixels of the sensor) by which `m` fits onto `r` as well as it does under `motion`; `None`:
/// there is none, the picture does not repeat.
pub(crate) fn rival(r: &Levels, m: &Levels, motion: &Breathing, lo: f32, hi: f32) -> Option<f64> {
    (0..r.img.len()).filter_map(|l| {
        let (found, usual) = valleys(&r.img[l], &m.img[l], motion, &r.centre[l], lo, hi);
        let own = difference(&r.img[l], &m.img[l], motion, &r.centre[l], (0.0, 0.0), lo, hi)?;
        // a picture without structure fits everywhere
        if usual < 2.0 * own {
            return None;
        }
        found.iter().find(|((x, y), d)| x.abs().max(y.abs()) > 2 && CLEARLY * d < own).map(|((x, y), _)| (*x as f64).hypot(*y as f64) * (1usize << l) as f64 * r.px)
    }).fold(None, |a, b| Some(a.map_or(b, |a: f64| a.min(b))))
}
