//! Places where something moved between the frames (a leaf, an insect): the colour of a coarse block jumps from one
//! frame to the next by more than defocus and noise explain. Such a place is taken from a single frame.

use merge_core::img::max_filter;
use merge_core::pyramid::Plane;
use merge_core::{Control, Error};
use rayon::prelude::*;

/// Colour (log2 per channel) of every frame on a coarse grid in the geometry of the reference; NaN where a frame has no
/// picture.
pub struct Coarse {
    pub w: usize,
    pub h: usize,
    pub slices: Vec<[Vec<f32>; 3]>,
}

/// Smallest jump that counts as movement (EV).
const JUMP: f32 = 0.2;
/// A jump that counts on its own, without the other end of the way (EV): an insect in one frame only.
const LONE: f32 = 1.0;
/// So many times the jump that counts it takes in a block without another one beside it: the blur of a blade of grass
/// changes the colour of single blocks, which then showed the blade out of focus.
const SINGLE: f32 = 2.0;
/// How far away (blocks) the other end of the way is looked for.
const TRAVEL: usize = 6;
/// More of the picture than this does not move: the light changed.
const MOST: f32 = 0.35;

/// Per block the group of blocks that moved together (0: nothing moved), and how many groups there are.
pub struct Moved {
    pub w: usize,
    pub h: usize,
    pub group: Vec<u16>,
    pub groups: usize,
    pub share: f32,
}

/// Share of a group in which something near hides the ground, but in focus in another frame than the group is taken from,
/// from which its jumps of colour are blur.
const BLUR: f32 = 0.05;

impl Moved {
    /// Where something near hides what is behind it, its growing blur changes the colour there and next to it: a group
    /// that would show it out of focus did not move. `from`: the frame of each group; `near`: the depth of what hides
    /// (`cw` cells across, `block` cells a block).
    pub fn forget_blur(&mut self, from: &mut Vec<usize>, near: &[Option<f32>], cw: usize, block: usize) {
        let mut count = vec![(0usize, 0usize); self.groups + 1];
        for (i, at) in near.iter().enumerate() {
            let g = self.group[(i / cw / block).min(self.h - 1) * self.w + (i % cw / block).min(self.w - 1)] as usize;
            let other = g != 0 && at.is_some_and(|at| (at - from[g - 1] as f32).abs() > 1.5);
            count[g] = (count[g].0 + 1, count[g].1 + other as usize);
        }
        let keep: Vec<bool> = count[1..].iter().map(|(all, other)| (*other as f32) < BLUR * *all as f32).collect();
        if keep.iter().all(|k| *k) {
            return;
        }
        let mut name = vec![0u16; self.groups + 1];
        self.groups = 0;
        for (n, _) in name[1..].iter_mut().zip(&keep).filter(|(_, k)| **k) {
            self.groups += 1;
            *n = self.groups as u16;
        }
        let mut k = keep.iter();
        from.retain(|_| *k.next().unwrap_or(&true));
        self.group.iter_mut().for_each(|g| *g = name[*g as usize]);
        self.share = self.group.iter().filter(|g| **g != 0).count() as f32 / self.group.len().max(1) as f32;
    }
}

impl Coarse {
    /// By how much `v` leaves the range of the blocks up to `reach` away from (x, y) in `s`, upwards and downwards:
    /// defocus carries values from next door, the further the more frames lie between.
    fn outside(&self, s: &[f32], x: usize, y: usize, v: f32, reach: usize) -> [f32; 2] {
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for yy in y.saturating_sub(reach)..(y + reach + 1).min(self.h) {
            for xx in x.saturating_sub(reach)..(x + reach + 1).min(self.w) {
                let p = s[yy * self.w + xx];
                if p.is_nan() {
                    return [0.0; 2];
                }
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        [(v - hi).max(0.0), (lo - v).max(0.0)]
    }

    /// How much moved between the frames `a` and `b`, per block. What moves is gone in one place and there in another
    /// one, with the same colour against its surroundings; detail that comes into focus or leaves it does only one of
    /// the two. So both ends are asked for, unless `alone` (next frames) and the jump is larger than defocus makes it.
    fn jump(&self, a: usize, b: usize, reach: usize, alone: bool) -> Vec<f32> {
        let (w, h) = (self.w, self.h);
        let mut out = vec![0f32; w * h];
        for (a, b) in self.slices[a].iter().zip(&self.slices[b]) {
            let side = |from: &[f32], to: &[f32]| -> Vec<[f32; 2]> { (0..w * h).map(|i| if a[i].is_nan() || b[i].is_nan() { [0.0; 2] } else { self.outside(from, i % w, i / w, to[i], reach) }).collect() };
            let (there, gone) = (side(a, b), side(b, a));
            for sign in 0..2 {
                let one = |v: &[[f32; 2]]| v.iter().map(|j| j[sign]).collect::<Vec<f32>>();
                let (there, gone) = (one(&there), one(&gone));
                let (near_there, near_gone) = (max_filter(&there, w, h, TRAVEL), max_filter(&gone, w, h, TRAVEL));
                for (i, o) in out.iter_mut().enumerate() {
                    *o = o.max(there[i].min(near_gone[i])).max(gone[i].min(near_there[i]));
                    let lone = there[i].max(gone[i]);
                    if alone && lone > LONE {
                        *o = o.max(lone);
                    }
                }
            }
        }
        out
    }

    /// `glare`: blocks (> 0) near a blown highlight, whose spill changes with the focus.
    pub fn moved(&self, ids: &[usize], glare: &[f32], ctl: &Control) -> Result<Moved, Error> {
        let (w, h) = (self.w, self.h);
        // next door for what jumps, further apart for what creeps: (frames between, blocks defocus reaches)
        let pairs = [(1, 1), (2, 1), (4, 2), (8, 3)].iter().flat_map(|&(d, reach)| (d..ids.len()).map(move |k| (ids[k - d], ids[k], reach, d == 1)));
        let pairs: Vec<(usize, usize, usize, bool)> = pairs.collect();
        let jumps: Vec<Vec<f32>> = pairs.par_iter().map(|&(a, b, reach, alone)| ctl.check().map(|_| self.jump(a, b, reach, alone))).collect::<Result<_, _>>()?;
        // the largest jump in terms of what its pair does without movement
        let mut jump = vec![0f32; w * h];
        for j in &jumps {
            let mut v = j.clone();
            v.sort_unstable_by(f32::total_cmp);
            // most blocks are 0: the 90th percentile stands for what this pair does without movement
            let limit = JUMP.max(4.0 * v.get(v.len() * 9 / 10).copied().unwrap_or(0.0));
            for ((o, d), g) in jump.iter_mut().zip(j).zip(glare) {
                if *g == 0.0 {
                    *o = o.max(d / limit);
                }
            }
        }
        let over: Vec<bool> = jump.iter().map(|j| *j > 1.0).collect();
        let beside = |i: usize| (-1..=1).any(|dy| (-1..=1).any(|dx| (dx, dy) != (0, 0) && at(&over, w, h, i, dx, dy)));
        let hit: Vec<bool> = (0..w * h).map(|i| over[i] && (jump[i] > SINGLE || beside(i))).collect();
        let grown: Vec<bool> = (0..w * h).into_par_iter().map(|i| (-1..=1).any(|dy| (-1..=1).any(|dx| at(&hit, w, h, i, dx, dy)))).collect();
        let mut group = vec![0u16; w * h];
        let mut groups = 0;
        let mut stack = Vec::new();
        for i in 0..w * h {
            if !grown[i] || group[i] != 0 || groups == u16::MAX as usize {
                continue;
            }
            groups += 1;
            stack.push(i);
            group[i] = groups as u16;
            while let Some(j) = stack.pop() {
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    if at(&grown, w, h, j, dx, dy) {
                        let k = (j as isize + dy * w as isize + dx) as usize;
                        if group[k] == 0 {
                            group[k] = groups as u16;
                            stack.push(k);
                        }
                    }
                }
            }
        }
        let share = group.iter().filter(|g| **g != 0).count() as f32 / (w * h).max(1) as f32;
        if share > MOST {
            return Ok(Moved { w, h, group: vec![0; w * h], groups: 0, share });
        }
        Ok(Moved { w, h, group, groups, share })
    }
}

fn at(m: &[bool], w: usize, h: usize, i: usize, dx: isize, dy: isize) -> bool {
    let (x, y) = ((i % w) as isize + dx, (i / w) as isize + dy);
    x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && m[y as usize * w + x as usize]
}

/// `log2` of a coarse brightness, dark blocks held at the noise floor.
pub fn level(p: &Plane, floor: f32) -> Vec<f32> {
    p.v.iter().map(|v| if v.is_nan() { f32::NAN } else { v.max(floor).log2() }).collect()
}
