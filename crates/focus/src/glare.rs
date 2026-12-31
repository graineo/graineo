//! Depth around blown highlights. Their own sharpness says nothing (the clipped rim of a blurred highlight is as steep
//! as that of a sharp one, only further out), and what surrounds them takes that rim for structure of its own. Light
//! tells it instead: out of focus a highlight spreads over its surroundings and, as it was clipped before, brightens
//! the place as a whole. So the darkest frame in which it is still blown is the one in which it is in focus.

use crate::depth::Peak;
use crate::measure::smooth;
use merge_core::img::max_filter;
use merge_core::pyramid::Plane;
use rayon::prelude::*;

/// Cells of the depth map per light cell and side.
pub const PER: usize = 2;
/// Change of the light over the frames up to which a place still belongs to the highlight next to it.
const SPREADS: f32 = 1.12;
/// Furthest way of the spill from a blown place (light cells).
const FURTHEST: usize = 24;
/// Spill in the frame a place seems sharpest in, from which its own sharpness is not believed.
const SPILL: f32 = 1.1;
/// Darkest frame against the typical one (fraction): below the first nothing is said, above the second it is sure.
const TELLS: (f32, f32) = (0.08, 0.25);
/// Cells around the spill that take their depth from it as well: the coarse bands reach over its rim.
const AROUND: usize = 2;
/// Deviation of the depth that is claimed (frames).
const SPREAD: f32 = 0.75;

const STEP: f32 = 28.0;
const DARKEST: f32 = -8.0;

/// Brightness of all frames on a coarse grid in the geometry of the reference (log2 in steps of 1/[`STEP`]; 0: the
/// frame has no picture there).
pub struct Light {
    pub w: usize,
    pub h: usize,
    pub(crate) slices: Vec<Vec<u8>>,
    /// per frame: 1 where a photosite is blown
    pub(crate) blown: Vec<Vec<u8>>,
}

impl Light {
    pub fn new(w: usize, h: usize, n: usize) -> Light {
        Light { w, h, slices: vec![Vec::new(); n], blown: vec![vec![0; w * h]; n] }
    }

    pub(crate) fn bytes(&self) -> usize {
        self.slices.iter().chain(&self.blown).map(Vec::len).sum()
    }

    /// `p`: linear brightness (clipped at 1), 0 where there is no picture.
    pub fn set(&mut self, i: usize, p: &Plane) {
        self.slices[i] = p.v.par_iter().map(|&v| if v <= 0.0 { 0 } else { (1.0 + (v.log2() - DARKEST).max(0.0) * STEP).round().min(255.0) as u8 }).collect();
    }

    /// Frame `i`, set as it lies on the sensor, goes to where `place` puts it. `white`: its blown cells of the depth
    /// map there (> 0), `cw` in a row.
    pub fn place(&mut self, i: usize, place: &(dyn Fn(&Plane) -> Plane + Sync), white: &[f32], cw: usize) {
        let p = Plane { w: self.w, h: self.h, v: self.plane(i).iter().map(|v| if v.is_nan() { 0.0 } else { *v }).collect() };
        self.set(i, &place(&p));
        for (j, _) in white.iter().enumerate().filter(|(_, v)| **v > 0.0) {
            self.blown[i][(j / cw / PER).min(self.h - 1) * self.w + (j % cw / PER).min(self.w - 1)] = 1;
        }
    }

    fn plane(&self, i: usize) -> Vec<f32> {
        self.slices[i].par_iter().map(|&c| if c == 0 { f32::NAN } else { ((c as f32 - 1.0) / STEP + DARKEST).exp2() }).collect()
    }

    /// The places the light of blown highlights reaches: from `hot` on as long as the brightness changes with the focus.
    fn zone(&self, light: &[Vec<f32>], hot: &[f32]) -> Vec<f32> {
        let (w, h) = (self.w, self.h);
        // with enough frames a single odd one does not count
        let skip = (light.len() >= 5) as usize;
        let changes: Vec<bool> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let mut v: Vec<f32> = light.iter().map(|l| l[i]).filter(|v| !v.is_nan()).collect();
                v.sort_unstable_by(f32::total_cmp);
                v.len() > 2 * skip + 1 && v[v.len() - 1 - skip] > SPREADS * v[skip]
            })
            .collect();
        let mut zone = hot.to_vec();
        for _ in 0..FURTHEST {
            let next: Vec<f32> = max_filter(&zone, w, h, 1).iter().zip(&changes).zip(&zone).map(|((n, c), z)| if *c { n.max(*z) } else { *z }).collect();
            let grown = next != zone;
            zone = next;
            if !grown {
                break;
            }
        }
        zone
    }

    /// The highlight each place of `zone` takes its light from, the one next to it (`hot`: where they lie), and in which
    /// of the frames `ids` that one is blown (index into the second value; `u32::MAX`: outside). Not all that hang
    /// together through the zone: on a leaf full of drops that is the whole leaf, somewhere on it a drop is blown in every
    /// frame, and the darkest one is then the first or the last.
    fn blown_by(&self, zone: &[f32], hot: &[f32], ids: &[usize]) -> (Vec<u32>, Vec<Vec<bool>>) {
        let (w, h) = (self.w, self.h);
        let next = move |i: usize| {
            let (x, y) = (i % w, i / w);
            [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten()
        };
        let mut part = vec![u32::MAX; w * h];
        let mut blown = Vec::new();
        let mut rim = Vec::new();
        for start in 0..w * h {
            if hot[start] <= 0.0 || part[start] != u32::MAX {
                continue;
            }
            let id = blown.len() as u32;
            let mut frames = vec![false; ids.len()];
            part[start] = id;
            let mut open = vec![start];
            while let Some(i) = open.pop() {
                rim.push(i);
                frames.iter_mut().zip(ids).for_each(|(f, &k)| *f |= self.blown[k][i] > 0);
                for j in next(i).filter(|j| hot[*j] > 0.0) {
                    if part[j] == u32::MAX {
                        part[j] = id;
                        open.push(j);
                    }
                }
            }
            blown.push(frames);
        }
        // outwards from all of them at once
        while !rim.is_empty() {
            let mut further = Vec::new();
            for i in rim {
                for j in next(i).filter(|j| zone[*j] > 0.0) {
                    if part[j] == u32::MAX {
                        part[j] = part[i];
                        further.push(j);
                    }
                }
            }
            rim = further;
        }
        (part, blown)
    }

    /// Give the cells (`cw` × `ch`) that blown highlights light up the depth at which the highlight is in focus.
    /// `ids`: the frames taking part, ascending; `hot`: cells near blown photosites (> 0).
    pub fn correct(&self, cells: &mut [Peak], cw: usize, ch: usize, ids: &[usize], hot: &[f32]) {
        let (w, h, n) = (self.w, self.h, ids.len());
        if n < 3 || hot.iter().all(|v| *v <= 0.0) {
            return;
        }
        let mut near = vec![0f32; w * h];
        for (i, v) in hot.iter().enumerate() {
            let o = &mut near[(i / cw / PER).min(h - 1) * w + (i % cw / PER).min(w - 1)];
            *o = o.max(*v);
        }
        let light: Vec<Vec<f32>> = ids.iter().map(|&i| self.plane(i)).collect();
        let zone = self.zone(&light, &near);
        let (part, blown) = self.blown_by(&zone, &near, ids);
        // mean light of the zone around every place, per frame
        let around: Vec<Vec<f32>> = light
            .par_iter()
            .map(|l| {
                let part = |f: &(dyn Fn(usize) -> f32 + Sync)| smooth(&Plane { w, h, v: (0..w * h).map(|i| if zone[i] > 0.0 && !l[i].is_nan() { f(i) } else { 0.0 }).collect() }).v;
                part(&|i| l[i]).iter().zip(&part(&|_| 1.0)).map(|(a, b)| if *b > 0.0 { a / b } else { f32::NAN }).collect()
            })
            .collect();
        // per light cell: frame with fraction, how sure, light there in that frame
        let darkest: Vec<(f32, f32, f32)> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                if zone[i] <= 0.0 {
                    return (0.0, 0.0, f32::NAN);
                }
                let c: Vec<f32> = around.iter().map(|a| a[i]).collect();
                let mut sorted: Vec<f32> = c.iter().copied().filter(|v| !v.is_nan()).collect();
                if sorted.len() < 3 {
                    return (0.0, 0.0, f32::NAN);
                }
                sorted.sort_unstable_by(f32::total_cmp);
                let typical = sorted[sorted.len() / 2];
                let Some(blown) = blown.get(part[i] as usize) else { return (0.0, 0.0, f32::NAN) };
                let Some(k) = (0..n).filter(|&k| blown[k] && !c[k].is_nan()).min_by(|a, b| c[*a].total_cmp(&c[*b])) else { return (0.0, 0.0, f32::NAN) };
                let least = c[k];
                let sure = crate::depth::step((typical - least) / least.max(1e-6), TELLS.0, TELLS.1);
                let mut at = ids[k] as f32;
                if k > 0 && k + 1 < n && !c[k - 1].is_nan() && !c[k + 1].is_nan() {
                    let bend = c[k - 1] - 2.0 * least + c[k + 1];
                    let shift = if bend > 1e-6 && blown[k - 1] && blown[k + 1] { (0.5 * (c[k - 1] - c[k + 1]) / bend).clamp(-0.5, 0.5) } else { 0.0 };
                    let next = if shift >= 0.0 { ids[k + 1] } else { ids[k - 1] };
                    at += shift.abs() * (next as f32 - ids[k] as f32);
                }
                (at, sure, light[k][i])
            })
            .collect();
        let taken: Vec<Option<(f32, f32)>> = (0..cw * ch)
            .into_par_iter()
            .map(|i| {
                let j = (i / cw / PER).min(h - 1) * w + (i % cw / PER).min(w - 1);
                let (at, sure, there) = darkest[j];
                if sure <= 0.3 {
                    return None;
                }
                let own = &cells[i];
                let k = (0..n).min_by(|a, b| (ids[*a] as f32 - own.at).abs().total_cmp(&(ids[*b] as f32 - own.at).abs())).unwrap_or(0);
                (hot[i] > 0.0 || own.certain < 0.5 || light[k][j] > SPILL * there).then_some((at, sure))
            })
            .collect();
        // the rim: mean depth of what lies next to it
        let sums = |f: &(dyn Fn((f32, f32)) -> f32 + Sync)| {
            let mut p = Plane { w: cw, h: ch, v: taken.iter().map(|t| t.map_or(0.0, f)).collect() };
            for _ in 0..2 * AROUND {
                p = smooth(&p);
            }
            p.v
        };
        let (depth, weight) = (sums(&|t| t.0), sums(&|_| 1.0));
        let reached = max_filter(&taken.iter().map(|t| t.is_some() as u8 as f32).collect::<Vec<_>>(), cw, ch, AROUND);
        cells.par_iter_mut().enumerate().for_each(|(i, c)| {
            let (at, certain) = match taken[i] {
                Some((at, sure)) => (at, 0.95 * sure),
                None if reached[i] > 0.0 && weight[i] > 1e-6 => (depth[i] / weight[i], 0.9),
                None => return,
            };
            *c = Peak { at, certain, spread: SPREAD, lit: true, ..Default::default() };
        });
    }
}
