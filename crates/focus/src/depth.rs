//! The depth map of a stack: per cell the frame (with fraction) in which it is sharpest, how certain that is, and a
//! second depth where the sharpness has two peaks (something thin in front of a ground, an edge between two depths).

use crate::glare::Light;
use crate::measure::smooth;
use merge_core::pyramid::Plane;
use merge_core::{Control, Error};
use rayon::prelude::*;

/// Sharpness of all frames, `log2(1 + sharpness)` in steps of 1/[`STEP`].
pub struct Volume {
    pub w: usize,
    pub h: usize,
    pub slices: Vec<Vec<u8>>,
    /// the frames run from far to near, as far as the files tell
    pub near_last: bool,
}

const STEP: f32 = 14.0;

fn code(v: f32) -> u8 {
    ((1.0 + v.max(0.0)).log2() * STEP).round().min(255.0) as u8
}

fn value(c: u8) -> f32 {
    (c as f32 / STEP).exp2() - 1.0
}

impl Volume {
    /// log2 of the sharpness (+ 1) of a code
    pub(crate) fn log(c: u8) -> f32 {
        c as f32 / STEP
    }

    pub fn new(w: usize, h: usize, n: usize) -> Volume {
        Volume { w, h, slices: vec![Vec::new(); n], near_last: false }
    }

    pub(crate) fn bytes(&self) -> usize {
        self.slices.iter().map(Vec::len).sum()
    }

    pub fn set(&mut self, i: usize, p: &Plane) {
        self.slices[i] = p.v.par_iter().map(|v| code(*v)).collect();
    }

    /// Frame `i`, set as it lies on the sensor, goes to where `place` puts it.
    pub fn place(&mut self, i: usize, place: &(dyn Fn(&Plane) -> Plane + Sync)) {
        let table: Vec<f32> = (0..=255).map(value).collect();
        let p = Plane { w: self.w, h: self.h, v: self.slices[i].par_iter().map(|c| table[*c as usize]).collect() };
        self.set(i, &place(&p));
    }

    /// Mean over blocks of 2 × 2 cells.
    fn half(&self) -> Volume {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let slices = self
            .slices
            .par_iter()
            .map(|s| {
                let mut o = Vec::with_capacity(w * h);
                for y in 0..h {
                    for x in 0..w {
                        let (x1, y1) = ((2 * x + 1).min(self.w - 1), (2 * y + 1).min(self.h - 1));
                        let at = |x: usize, y: usize| value(s[y * self.w + x]);
                        o.push(code(0.25 * (at(2 * x, 2 * y) + at(x1, 2 * y) + at(2 * x, y1) + at(x1, y1))));
                    }
                }
                o
            })
            .collect();
        Volume { w, h, slices, near_last: self.near_last }
    }
}

/// One estimate from the sharpness curve of a cell.
#[derive(Clone, Copy, Debug, Default)]
pub struct Peak {
    /// frame with fraction
    pub at: f32,
    /// 0 … 1
    pub certain: f32,
    /// frames to either side that are as sharp (deviation of the weight around `at`)
    pub spread: f32,
    /// a second peak and its height relative to the first (0: none)
    pub second: f32,
    pub height: f32,
    /// 0 … 1: other depths next to it, whose blur the grid cannot tell from its own sharpness
    pub mixed: f32,
    /// loss of sharpness (log2 of the energy) half way to the next frame
    pub half: f32,
    /// a blown highlight lights the place up in other frames: only those next to `at` may contribute
    pub lit: bool,
    /// the nearest place in focus, where a valley separates it from the rest (else as `at`)
    pub nearest: f32,
    /// something near hides what lies behind it: only the frames next to `at` may contribute, however sharp the
    /// ground shines through its blur in others
    pub hides: bool,
}

impl Peak {
    /// Is the cell sharpest between these two neighbours, clearly away from both?
    pub fn between(&self, before: usize, after: usize) -> bool {
        let t = (self.at - before as f32) / (after - before) as f32;
        self.certain > 0.5 && (0.25..=0.75).contains(&t) && self.half > GAP_LOSS
    }
}

/// Per cell: the depth and what it rests on.
#[derive(Clone)]
pub struct DepthMap {
    pub w: usize,
    pub h: usize,
    /// sensor pixels per cell
    pub cell: usize,
    pub cells: Vec<Peak>,
    /// 0 … 1: at a jump in depth, with structure enough to choose the frame on a small area
    pub tight: Vec<f32>,
    /// most weight a frame far from the depth gets ([`DepthMap::share_out`])
    far: Vec<f32>,
}

/// Scatter of the sharpness of a cell without structure, on the finest grid; half as much per coarser grid.
const SCATTER: f32 = 0.45;
/// Grids tried, each with cells twice as large: the finest one that is certain counts.
const GRIDS: usize = 4;
/// Loss of sharpness (log2 of the energy) at which a neighbouring frame still counts as sharp.
const AS_SHARP: f32 = 0.12;
pub const SPREAD: (f32, f32) = (0.5, 3.0);
/// How far around the depth the frames take part, in units of [`Peak::spread`].
const REACH: f32 = 3.0;
/// Difference in depth that counts as a jump, in the same units.
const JUMP: f32 = 4.0;
/// Weight of the frames far from the depth, each and all of them together relative to those near it: a clearly sharper
/// coefficient still gets through (thin things the grid of the depth map misses), blur does not. The sum is what the
/// first comes to in a stack of 16 frames with a narrow depth (16 · 0.05 / 3.8); without it the blurred frames of a
/// stack of 100 outweighed the sharp ones.
const FOREIGN: (f32, f32) = (5e-2, 0.2);
/// Cells around a jump in depth where the frames of all depths next to it take part.
const MIXED_REACH: usize = 3;
/// Around blown highlights ([`Peak::lit`]): deviation of the weight in frames, and what is left of it far away.
const LIT: (f32, f32) = (1.5, 1e-6);
/// Structure (log2 of the energy over the noise) from which the choice at a jump may be made on little area.
const TIGHT: (f32, f32) = (4.0, 8.0);
/// Cells around a place that all need that structure.
const TIGHT_REACH: usize = 2;

/// How far around a place the cells have to be in focus at the near depth for it to hide what is behind, and which
/// share of them.
const HIDE_REACH: usize = 3;
const HIDE_SHARE: f32 = 0.75;

/// Loss of sharpness half way between two frames from which a frame is missing there.
const GAP_LOSS: f32 = 0.25;
/// Share of the certain cells that has to lie in a gap.
const GAP_SHARE: f32 = 0.03;

pub(crate) fn step(x: f32, a: f32, b: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Weight of frame `i` at the distance from `at`, deviation `s` (frames).
fn bell(i: f32, at: f32, s: f32) -> f32 {
    (-0.5 * ((i - at) / s).powi(2)).exp()
}

/// The peak of one curve (`c`: sharpness per frame taking part, `ids`: which frame that is; `near_last`: from far to near).
fn peak(c: &[f32], ids: &[usize], near_last: bool, scatter: f32, sorted: &mut Vec<f32>) -> Peak {
    let n = c.len();
    let i0 = (0..n).fold(0, |b, i| if c[i] > c[b] { i } else { b });
    sorted.clear();
    sorted.extend_from_slice(c);
    sorted.sort_unstable_by(f32::total_cmp);
    let base = sorted[(n - 1) / 3];
    let top = c[i0];
    let certain = step((top - base) / scatter, 4.0, 9.0) * step((top + scatter) / (base + scatter), 1.15, 1.6);
    let log = |i: usize| c[i].max(scatter).log2();
    let l0 = log(i0);
    let (before, after) = (if i0 > 0 { Some(log(i0 - 1)) } else { None }, if i0 + 1 < n { Some(log(i0 + 1)) } else { None });
    let (shift, bend) = match (before, after) {
        (Some(a), Some(b)) => {
            let bend = (l0 - 0.5 * (a + b)).max(0.0);
            (if bend > 1e-3 { (0.25 * (b - a) / bend).clamp(-0.5, 0.5) } else { 0.0 }, bend)
        }
        (Some(a), None) | (None, Some(a)) => (0.0, (l0 - a).max(0.0)),
        _ => (0.0, 0.0),
    };
    let at = if shift >= 0.0 { ids[i0] as f32 + shift * (ids[(i0 + 1).min(n - 1)] - ids[i0]) as f32 } else { ids[i0] as f32 + shift * (ids[i0] - ids[i0.saturating_sub(1)]) as f32 };
    let spread = (AS_SHARP / bend.max(1e-3)).sqrt().clamp(SPREAD.0, SPREAD.1);
    // the highest place that a valley separates from the first peak
    let (mut second, mut height) = (0.0, 0.0);
    for dir in [-1isize, 1] {
        let mut valley = top;
        let mut i = i0 as isize + dir;
        while i >= 0 && (i as usize) < n {
            let v = c[i as usize];
            valley = valley.min(v);
            if v > height && (v + scatter) > 1.4 * (valley + scatter) && v - base > 5.0 * scatter && (i - i0 as isize).abs() >= 2 {
                height = v;
                second = ids[i as usize] as f32;
            }
            i += dir;
        }
    }
    Peak { at, certain, spread, second, height: height / top.max(scatter), mixed: 0.0, half: 0.25 * bend, lit: false, nearest: nearest(c, ids, near_last, base, scatter, i0).unwrap_or(at), hides: false }
}

/// The first place in focus from the front that a valley separates from the sharpest one (`i0`).
fn nearest(c: &[f32], ids: &[usize], near_last: bool, base: f32, scatter: f32, i0: usize) -> Option<f32> {
    // counted from the near end
    let at = |k: usize| if near_last { c.len() - 1 - k } else { k };
    let mut k = 0;
    for i in 1..at(i0) {
        let (v, top) = (c[at(i)], c[at(k)]);
        if v > top {
            k = i;
        } else if top + scatter > 1.4 * (v + scatter) && top - base.min(v) > 5.0 * scatter {
            return Some(ids[at(k)] as f32);
        }
    }
    None
}

fn estimate(v: &Volume, ids: &[usize], near_last: bool, scatter: f32, ctl: &Control) -> Result<Vec<Peak>, Error> {
    let table: Vec<f32> = (0..=255u8).map(value).collect();
    let mut out = vec![Peak::default(); v.w * v.h];
    out.par_chunks_mut(v.w).enumerate().for_each(|(y, row)| {
        let (mut c, mut sorted) = (vec![0f32; ids.len()], Vec::new());
        for (x, o) in row.iter_mut().enumerate().take_while(|(x, _)| x % 64 > 0 || ctl.goes_on()) {
            for (k, &i) in ids.iter().enumerate() {
                c[k] = table[v.slices[i][y * v.w + x] as usize];
            }
            *o = peak(&c, ids, near_last, scatter, &mut sorted);
        }
    });
    ctl.check()?;
    Ok(out)
}

/// Depth map from the sharpness of the frames `ids` (ascending). `hot`: cells near blown highlights (> 0), whose own
/// sharpness says nothing; `light` tells their depth. `near_last`: the frames run from far to near.
#[allow(clippy::too_many_arguments)]
pub fn depth_map(v: &Volume, ids: &[usize], near_last: bool, cell: usize, hot: &[f32], light: &Light, ctl: &Control) -> Result<DepthMap, Error> {
    let (w, h) = (v.w, v.h);
    let mut cells = estimate(v, ids, near_last, SCATTER, ctl)?;
    let mut coarse: Option<Volume> = None;
    for g in 1..GRIDS {
        let next = coarse.as_ref().unwrap_or(v).half();
        if next.w.min(next.h) < 4 {
            break;
        }
        let est = estimate(&next, ids, near_last, SCATTER / (1 << g) as f32, ctl)?;
        cells.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let e = est[(y >> g).min(next.h - 1) * next.w + (x >> g).min(next.w - 1)];
                // a coarser grid says less about the place
                let certain = e.certain * 0.9f32.powi(g as i32);
                if o.certain < 0.6 && certain > o.certain {
                    *o = Peak { certain, ..e };
                }
            }
        });
        coarse = Some(next);
    }
    cells.par_iter_mut().zip(hot).filter(|(_, h)| **h > 0.0).for_each(|(c, _)| *c = Peak { at: c.at, ..Default::default() });
    let mut map = DepthMap { w, h, cell, cells, tight: Vec::new(), far: Vec::new() };
    map.drop_outliers();
    ctl.check()?;
    map.fill();
    ctl.check()?;
    light.correct(&mut map.cells, w, h, ids, hot);
    ctl.check()?;
    map.let_near_hide(near_last);
    ctl.check()?;
    map.mark_mixed();
    map.mark_tight(v, ids);
    ctl.check()?;
    map.share_out(ids);
    Ok(map)
}

impl DepthMap {
    /// Neighbours of `used` between which part of the picture is sharp in neither.
    pub fn gaps(&self, used: &[usize]) -> Vec<(usize, usize)> {
        let certain = self.cells.iter().filter(|c| c.certain > 0.5).count();
        used.windows(2).map(|p| (p[0], p[1])).filter(|&(a, b)| self.cells.iter().filter(|c| c.between(a, b)).count() as f32 > GAP_SHARE * certain.max(1) as f32).collect()
    }

    /// A cell that contradicts its surroundings and is no more certain than they are is not believed.
    fn drop_outliers(&mut self) {
        let (w, h) = (self.w, self.h);
        let old = self.cells.clone();
        self.cells.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let mut near: Vec<(f32, f32)> = Vec::with_capacity(49);
            for (x, o) in row.iter_mut().enumerate() {
                near.clear();
                for yy in y.saturating_sub(3)..(y + 4).min(h) {
                    for xx in x.saturating_sub(3)..(x + 4).min(w) {
                        let c = &old[yy * w + xx];
                        near.push((c.at, c.certain));
                    }
                }
                let all: f32 = near.iter().map(|c| c.1).sum();
                let agree: f32 = near.iter().filter(|c| (c.0 - o.at).abs() <= 1.5 + o.spread).map(|c| c.1).sum();
                if all > 0.0 {
                    o.certain *= step(agree / all, 0.05, 0.2);
                }
            }
        });
    }

    /// What is in front hides what is behind it. Far out of focus a leaf lets the ground through, sharper than the leaf
    /// itself ever is; so a cell belongs to the nearest depth it was in focus at, if nearly all cells around were in
    /// focus there too. Beyond the edge of the leaf, where its sharpness reaches a few cells over the ground, too few of
    /// them are; so are they around thin lines, which stay with the choice per pixel.
    fn let_near_hide(&mut self, near_last: bool) {
        let (w, h) = (self.w, self.h);
        // depths below count from the near end: smaller is in front
        let d = if near_last { -1.0 } else { 1.0 };
        let near: Vec<f32> = self.cells.iter().map(|c| if c.lit || c.certain <= 0.5 { f32::NAN } else { (d * c.nearest).min(d * c.at) }).collect();
        self.cells.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                if o.lit {
                    continue;
                }
                let around = |r: usize| (y.saturating_sub(r)..(y + r + 1).min(h)).flat_map(move |y| (x.saturating_sub(r)..(x + r + 1).min(w)).map(move |x| y * w + x));
                // a hole in the leaf's own structure is closed from next door
                let nearest = around(1).map(|i| near[i]).fold(f32::NAN, f32::min);
                for at in [near[y * w + x], nearest] {
                    let behind = at + 1.5 < d * o.at || (o.height > 0.0 && d * o.second > at + 1.5);
                    let there = |i: &usize| (near[*i] - at).abs() <= 1.5;
                    if behind && around(HIDE_REACH).filter(there).count() as f32 >= HIDE_SHARE * around(HIDE_REACH).count() as f32 {
                        *o = Peak { at: d * at, hides: true, certain: o.certain.max(0.5), spread: SPREAD.0, second: 0.0, height: 0.0, ..*o };
                        break;
                    }
                }
            }
        });
    }

    /// Cells near a jump in depth ([`Peak::mixed`]).
    fn mark_mixed(&mut self) {
        let (w, h) = (self.w, self.h);
        let side = |f: &(dyn Fn(&Peak) -> f32 + Sync)| merge_core::img::max_filter(&self.cells.iter().map(f).collect::<Vec<_>>(), w, h, MIXED_REACH);
        let far = side(&|c| if c.certain > 0.5 { c.at } else { f32::MIN });
        let near = side(&|c| if c.certain > 0.5 { -c.at } else { f32::MIN });
        self.cells.par_iter_mut().zip(&far).zip(&near).for_each(|((c, far), near)| {
            let range = (far - c.at).max(near + c.at);
            c.mixed = step(range / (JUMP * c.spread), 1.0, 2.0);
        });
    }

    /// [`DepthMap::tight`] from the most structure any frame has in a cell, the least of the cells around.
    fn mark_tight(&mut self, v: &Volume, ids: &[usize]) {
        let (w, h) = (self.w, self.h);
        let most: Vec<f32> = (0..w * h).into_par_iter().map(|i| -(ids.iter().map(|&k| v.slices[k][i]).max().unwrap_or(0) as f32) / STEP).collect();
        let least = Plane { w, h, v: merge_core::img::max_filter(&most, w, h, TIGHT_REACH) };
        let least = smooth(&smooth(&least));
        self.tight = least.v.par_iter().zip(&self.cells).map(|(s, c)| step(-s, TIGHT.0, TIGHT.1) * c.mixed).collect();
    }

    /// Weights around the depth of a cell and, where it has one, its second depth.
    fn near(c: &Peak, i: f32) -> f32 {
        let own = bell(i, c.at, REACH * (c.spread * c.certain + 1.0 - c.certain));
        let other = if c.height > 0.0 { step(c.height, 0.0, 0.25) * bell(i, c.second, c.spread) } else { 0.0 };
        own.max(other)
    }

    /// The doubt about the depth of a cell is one share of the weight, divided among all frames `ids`. If every frame
    /// got the doubt as its weight, the blurred ones would count the more the longer the stack is. Where nothing at all
    /// is known all frames count alike: any of them may be right, and the mean has the least noise.
    fn share_out(&mut self, ids: &[usize]) {
        self.far = self
            .cells
            .par_iter()
            .map(|c| {
                let near: f32 = ids.iter().map(|&i| DepthMap::near(c, i as f32)).sum();
                let doubt = 1.0 - c.certain;
                let all = near * (doubt / c.certain.max(1e-6)).max(FOREIGN.1);
                (all / ids.len() as f32).min(doubt.max(FOREIGN.0))
            })
            .collect();
    }

    /// Depth for cells without one, from the certain cells around (pull-push over a pyramid of means).
    fn fill(&mut self) {
        let (w, h) = (self.w, self.h);
        let mut levels = vec![(
            Plane { w, h, v: self.cells.iter().map(|c| c.at * c.certain).collect() },
            Plane { w, h, v: self.cells.iter().map(|c| c.certain).collect() },
        )];
        while levels.last().is_some_and(|l| l.0.w.max(l.0.h) > 1) {
            let l = &levels[levels.len() - 1];
            levels.push((merge_core::pyramid::reduce(&l.0), merge_core::pyramid::reduce(&l.1)));
        }
        let top = &levels[levels.len() - 1];
        let mut d = Plane { w: top.0.w, h: top.0.h, v: top.0.v.iter().zip(&top.1.v).map(|(a, b)| a / b.max(1e-6)).collect() };
        for l in levels.iter().rev().skip(1) {
            let mut up = merge_core::pyramid::expand(&d, l.0.w, l.0.h);
            up.v.par_iter_mut().enumerate().for_each(|(i, o)| {
                let c = l.1.v[i];
                if c > 1e-6 {
                    let t = (c * 2.0).min(1.0);
                    *o += t * (l.0.v[i] / c - *o);
                }
            });
            d = up;
        }
        let d = smooth(&d);
        for (c, v) in self.cells.iter_mut().zip(&d.v) {
            c.at = v + c.certain * (c.at - v);
        }
    }

    /// Weight of frame `i` per cell before its sharpness is looked at.
    pub fn prior(&self, i: usize, method: &crate::Method) -> Plane {
        let i = i as f32;
        let weights = |f: &(dyn Fn(usize, &Peak) -> f32 + Sync)| -> Vec<f32> { self.cells.par_iter().enumerate().map(|(j, c)| f(j, c)).collect() };
        let v = match method {
            crate::Method::Sharpest => vec![1.0; self.cells.len()],
            crate::Method::Depth => weights(&|_, c| bell(i, c.at, 0.5).max(1e-9)),
            crate::Method::Only(k) => vec![(i == *k as f32) as u8 as f32; self.cells.len()],
            crate::Method::Auto => {
                // at a jump: the frames in focus at any of the depths around, not those in between
                let near = weights(&|_, c| if c.certain > 0.5 { bell(i, c.at, REACH * c.spread) } else { 0.0 });
                let near = merge_core::img::max_filter(&near, self.w, self.h, MIXED_REACH);
                weights(&|j, c| {
                    if c.lit || c.hides {
                        return bell(i, c.at, LIT.0).max(LIT.1);
                    }
                    DepthMap::near(c, i).max(self.far[j]).max(c.mixed * near[j])
                })
            }
        };
        Plane { w: self.w, h: self.h, v }
    }
}
