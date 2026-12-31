//! Places of a stack worth a look ([`Survey::doubts`]): where the measures of the first pass speak against the choice
//! that was made. Three things are asked, all from what is already there:
//! a place taken from a single frame because something moved, though parts of it are in focus in another one;
//! a colour that changes between two frames which both have the place in focus (something moved too little for
//! [`crate::movement`]);
//! an edge where something near covers structure far behind it, which its blur lets through.
//! Few places that are worth it count for more than all of them: each needs evidence on an area.

use crate::survey::{Survey, BLOCK};
use crate::Plan;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// something moved
    Moved,
    /// something near covers what lies behind it
    Covered,
}

/// A round place, in fractions of the whole picture ([`crate::Report::whole`]), the radius of its short side (like the
/// strokes of a correction).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Doubt {
    pub at: [f32; 2],
    pub radius: f32,
    pub why: Why,
    /// the frames (first, last) to stack it from again: before or after what moved, or those that have in focus what
    /// covers the rest (which they blur: only its edge should come from them)
    pub frames: [usize; 2],
    /// these frames have all of the place in focus: it can be stacked again as a whole (else only by hand, where it helps)
    pub whole: bool,
}

/// Radius of a place (share of the short side of the block grid).
const RADIUS: f32 = 0.07;
/// Most places named.
const MOST: usize = 6;

/// What speaks against each block, 0 … 1 each, in the order of [`Why`].
pub(crate) fn evidence(s: &Survey, p: &Plan, restless: &[(f32, usize)]) -> [Vec<f32>; 2] {
    let moved = lost(s, p).iter().zip(&ghost(restless)).map(|(a, b)| a.max(*b)).collect();
    [moved, covered(s, p)]
}

fn cells(p: &Plan, b: usize, bw: usize, beyond: usize) -> impl Iterator<Item = usize> {
    let (w, h) = (p.depth.w, p.depth.h);
    let (x, y) = (b % bw, b / bw);
    let (x0, x1) = (x.saturating_sub(beyond) * BLOCK, ((x + beyond + 1) * BLOCK).min(w));
    let (y0, y1) = (y.saturating_sub(beyond) * BLOCK, ((y + beyond + 1) * BLOCK).min(h));
    (y0..y1).flat_map(move |y| (x0..x1).map(move |x| y * w + x))
}

/// Share of a moved block that is in focus elsewhere than in the frame it is taken from.
fn lost(s: &Survey, p: &Plan) -> Vec<f32> {
    let (w, h) = (s.coarse.w, s.coarse.h);
    (0..w * h)
        .map(|b| {
            let g = p.moved.group[b] as usize;
            if g == 0 {
                return 0.0;
            }
            let from = p.moved_from[g - 1] as f32;
            let n = cells(p, b, w, 0).filter(|i| p.depth.cells[*i].certain > 0.5 && (p.depth.cells[*i].at - from).abs() > 1.5 + p.depth.cells[*i].spread).count();
            n as f32 / (BLOCK * BLOCK) as f32
        })
        .collect()
}

/// Per block: the largest change of colour (EV) between two frames next to each other that both show the place almost
/// in focus, and the first of the two.
pub(crate) fn restless(s: &Survey, p: &Plan) -> Vec<(f32, usize)> {
    let (w, h, d) = (s.coarse.w, s.coarse.h, &p.depth);
    let used = p.used();
    (0..w * h)
        .into_par_iter()
        .map(|b| {
            // (a jump in depth changes the colour there by its blur alone)
            if s.glare[b] > 0.0 || cells(p, b, w, 0).filter(|i| d.cells[*i].mixed > 0.5).count() > BLOCK * BLOCK / 4 {
                return (0.0, 0);
            }
            let mut at: Vec<f32> = cells(p, b, w, 0).map(|i| &d.cells[i]).filter(|c| c.certain > 0.5).map(|c| c.at).collect();
            if at.len() < BLOCK * BLOCK / 2 {
                return (0.0, 0);
            }
            at.sort_unstable_by(f32::total_cmp);
            let (lo, hi) = (at[at.len() / 4] - 2.5, at[at.len() * 3 / 4] + 2.5);
            used.windows(2)
                .filter(|k| k[0] as f32 >= lo && k[1] as f32 <= hi)
                .map(|k| ((0..3).map(|c| (s.coarse.slices[k[0]][c][b] - s.coarse.slices[k[1]][c][b]).abs()).fold(0.0, f32::max), k[0]))
                .fold((0.0, 0), |a, b| if b.0 > a.0 { b } else { a })
        })
        .collect()
}

/// Colour that changes although the place is in focus, against what blocks of this stack do without movement.
fn ghost(r: &[(f32, usize)]) -> Vec<f32> {
    let mut v: Vec<f32> = r.iter().map(|r| r.0).filter(|v| *v > 0.0).collect();
    v.sort_unstable_by(f32::total_cmp);
    let limit = 0.15f32.max(3.0 * v.get(v.len() * 9 / 10).copied().unwrap_or(0.0));
    r.iter().map(|v| ((v.0 / limit - 1.0) * 2.0).clamp(0.0, 1.0)).collect()
}

/// Share of the block that something near covers, next to structure far behind it. Both have to be there as surfaces:
/// noise names any depth.
fn covered(s: &Survey, p: &Plan) -> Vec<f32> {
    let (w, h, d) = (s.coarse.w, s.coarse.h, &p.depth);
    let n = p.used().len() as f32;
    let far = (0.3 * n).max(3.0);
    (0..w * h)
        .into_par_iter()
        .map(|b| {
            let hides: Vec<f32> = cells(p, b, w, 0).map(|i| &d.cells[i]).filter(|c| c.hides).map(|c| c.at).collect();
            let sure: Vec<f32> = cells(p, b, w, 1).map(|i| &d.cells[i]).filter(|c| c.certain > 0.5).map(|c| c.at).collect();
            if hides.is_empty() || sure.len() < BLOCK * BLOCK {
                return 0.0;
            }
            let many = sure.len() / 5;
            let covers = |at: &&f32| {
                let near = sure.iter().filter(|a| (*a - **at).abs() <= 1.5).count();
                let mut behind: Vec<f32> = sure.iter().copied().filter(|a| (a - **at).abs() > far).collect();
                if near < many || behind.len() < many {
                    return false;
                }
                let m = behind.len() / 2;
                let middle = *behind.select_nth_unstable_by(m, f32::total_cmp).1;
                behind.iter().filter(|a| (*a - middle).abs() <= 1.0 + 0.1 * n).count() * 3 >= behind.len() * 2
            };
            hides.iter().filter(covers).count() as f32 / (BLOCK * BLOCK) as f32
        })
        .collect()
}

/// The range from `a` to `b` and a frame more on either side, of the frames that take part.
fn around(p: &Plan, a: f32, b: f32) -> [usize; 2] {
    let used = p.used();
    let place = |at: f32| used.iter().enumerate().min_by(|x, y| (*x.1 as f32 - at).abs().total_cmp(&(*y.1 as f32 - at).abs())).map_or(0, |x| x.0);
    [used[place(a).saturating_sub(1)], used[(place(b) + 1).min(used.len() - 1)]]
}

/// The middle half of `at`.
fn middle(mut at: Vec<f32>) -> Option<(f32, f32)> {
    at.sort_unstable_by(f32::total_cmp);
    (!at.is_empty()).then(|| (at[at.len() / 4], at[at.len() * 3 / 4]))
}

/// The frames that have `blocks` in focus before something moved, or after it.
fn still(s: &Survey, p: &Plan, blocks: &[usize], restless: &[(f32, usize)]) -> [usize; 2] {
    let at = |b: &usize| cells(p, *b, s.coarse.w, 0).map(|i| &p.depth.cells[i]).filter(|c| c.certain > 0.5).map(|c| c.at).collect::<Vec<_>>();
    let Some((a, b)) = middle(blocks.iter().flat_map(at).collect()) else { return around(p, 0.0, f32::MAX) };
    let [from, to] = around(p, a, b);
    let jump = blocks.iter().map(|i| restless[*i]).fold((0.0, 0), |a, b| if b.0 > a.0 { b } else { a }).1;
    if !(from..to).contains(&jump) || p.moved.group[blocks[0]] != 0 {
        [from, to]
    } else if 0.5 * (a + b) <= jump as f32 + 0.5 {
        [from, jump]
    } else {
        [p.used().into_iter().find(|i| *i > jump).unwrap_or(to), to]
    }
}

/// The frames that have in focus what covers `blocks`.
fn front(s: &Survey, p: &Plan, blocks: &[usize]) -> [usize; 2] {
    let at = |b: &usize| cells(p, *b, s.coarse.w, 0).map(|i| &p.depth.cells[i]).filter(|c| c.hides).map(|c| c.at).collect::<Vec<_>>();
    middle(blocks.iter().flat_map(at).collect()).map_or([0, 0], |(a, b)| around(p, a, b))
}

/// Are (nearly) all depths of `blocks` that are known within `frames`?
fn holds(p: &Plan, blocks: impl Iterator<Item = usize>, bw: usize, frames: [usize; 2]) -> bool {
    let known: Vec<f32> = blocks.flat_map(|b| cells(p, b, bw, 0)).map(|i| &p.depth.cells[i]).filter(|c| c.certain > 0.5).map(|c| c.at).collect();
    let inside = known.iter().filter(|at| (frames[0] as f32 - 0.5..=frames[1] as f32 + 0.5).contains(*at)).count();
    inside * 10 >= known.len() * 9
}

/// Share of a place that has to speak for it.
const ENOUGH: [f32; 2] = [0.08, 0.14];

impl Survey {
    /// The places of `plan` worth a look, the clearest first.
    pub fn doubts(&self, plan: &Plan) -> Vec<Doubt> {

        let (w, h) = (self.coarse.w, self.coarse.h);
        let size = (self.cell * BLOCK) as f32;
        let whole = plan.report.whole.map(|v| v as f32);
        let r = (RADIUS * w.min(h) as f32).max(2.0);
        let restless = restless(self, plan);
        let mut left = evidence(self, plan, &restless);
        let area = plan.area;
        let shown = |b: usize| {
            let (x, y) = ((b % w) as f32 * size, (b / w) as f32 * size);
            x >= area.x as f32 && y >= area.y as f32 && x + size <= (area.x + area.w) as f32 && y + size <= (area.y + area.h) as f32
        };
        for e in &mut left {
            e.iter_mut().enumerate().filter(|(b, _)| !shown(*b)).for_each(|(_, v)| *v = 0.0);
        }
        let near = |x: f32, y: f32, r: f32| {
            let (x0, x1) = ((x - r).max(0.0) as usize, ((x + r) as usize).min(w - 1));
            let (y0, y1) = ((y - r).max(0.0) as usize, ((y + r) as usize).min(h - 1));
            (y0..=y1).flat_map(move |v| (x0..=x1).map(move |u| (u, v))).filter(move |(u, v)| (*u as f32 - x).hypot(*v as f32 - y) <= r).map(move |(u, v)| v * w + u)
        };
        let mut out = Vec::new();
        while out.len() < MOST {
            let mut best = (0.0, 0, 0);
            for (k, e) in left.iter().enumerate() {
                let sum = |b: usize| near((b % w) as f32, (b / w) as f32, r).map(|i| e[i]).sum::<f32>() / (std::f32::consts::PI * r * r * ENOUGH[k]);
                let found = (0..w * h).into_par_iter().filter(|b| e[*b] > 0.0).map(|b| (sum(b), b)).reduce(|| (0.0, 0), |a, b| if b.0 > a.0 || b.0 == a.0 && b.1 < a.1 { b } else { a });
                if found.0 > best.0 {
                    best = (found.0, found.1, k);
                }
            }
            let (v, b, k) = best;
            if v < 1.0 {
                break;
            }
            // (the middle of what speaks for it)
            let (mut x, mut y, mut n) = (0.0, 0.0, 0.0);
            for i in near((b % w) as f32, (b / w) as f32, r) {
                let e = left[k][i];
                (x, y, n) = (x + e * (i % w) as f32, y + e * (i / w) as f32, n + e);
            }
            let (x, y) = (x / n, y / n);
            let blocks: Vec<usize> = near(x, y, r).filter(|i| left[k][*i] > 0.0).collect();
            let frames = match [Why::Moved, Why::Covered][k] {
                Why::Moved => still(self, plan, &blocks, &restless),
                Why::Covered => front(self, plan, &blocks),
            };
            let all = holds(plan, near(x, y, r), w, frames);
            for i in near(x, y, 2.0 * r).chain(near((b % w) as f32, (b / w) as f32, r)) {
                left.iter_mut().for_each(|e| e[i] = 0.0);
            }
            let at = [((x + 0.5) * size - whole[0]) / whole[2], ((y + 0.5) * size - whole[1]) / whole[3]];
            let radius = (r + 0.5) * size / whole[2].min(whole[3]);
            out.push(Doubt { at, radius, why: [Why::Moved, Why::Covered][k], frames, whole: all });
        }
        out
    }
}
