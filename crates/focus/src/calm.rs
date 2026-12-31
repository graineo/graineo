//! The depth map of a stack as it is looked at ([`calm`]). The map the stack is made with ([`crate::depth`]) tells for
//! every place on its own where it was sharpest: right for merging, but full of specks around highlights and random
//! where nothing is sharp. Here a surface gets one steady depth, near and far keep a sharp edge between them, and what
//! shows no sharpness says so instead of guessing. Made from the stored map and the small result alone, so stacks of
//! earlier days get it as well; the stored map stays what it is, and everything that asks where the picture came from
//! goes on reading that one.
//!
//! The means: places that hang together in depth are believed the more the larger they are; a smoothing that stops at
//! edges of the photo and at jumps of believed depth (weighted least squares along rows and columns; Min et al., "Fast
//! Global Image Smoothing Based on Weighted Least Squares", 2014) in which every place counts as far as it is believed.

use crate::depth::step;
use crate::Merged;
use rayon::prelude::*;

/// Certainty from which a place of the map is looked at at all.
const CERTAIN: f32 = 0.5;
/// Neighbours this close belong to one surface: in frames, and at least this share of the stack.
const ALIKE: (f32, f32) = (1.25, 0.04);
/// A surface is believed from this share of the picture on, a smaller one if it is long (share of the longest edge) and
/// thin (length against width): a twig, a bristle. The rest are specks.
const LARGE: (f32, f32) = (5e-4, 1.5e-3);
const LONG: (f32, f32) = (0.04, 0.07);
const THIN: (f32, f32) = (3.0, 6.0);
/// Belief below this is none.
const LEAST: f32 = 0.25;
/// Share of the picture from which a surface has its full say in the depth around it, and the least say of one.
const FULL_SAY: f32 = 0.02;
const SMALL_SAY: f32 = 0.03;
/// Fine contrast of the photo relative to its brightness: below the first nothing is sharp there, above the second
/// something is.
const DETAIL: (f32, f32) = (0.008, 0.018);
/// Difference in colour that counts as an edge of the photo (its bright parts are at [`BRIGHT`]), and the least hold
/// two places have on each other across one.
const EDGE: f32 = 12.0;
const BRIGHT: f32 = 200.0;
const HOLD: f32 = 1e-3;
/// Strength of the smoothing round by round; from the second on, what lies off the round before counts less.
const CALM: [(f64, f32); 3] = [(1000.0, 0.0), (300.0, 3.0), (60.0, 1.5)];
/// A hole in what is shown is closed up to the first share of the picture, up to the second if the photo has fine
/// contrast in it (at least the third).
const HOLES: (f32, f32, f32) = (1e-4, 2e-2, 0.35);

/// The map `map` ([`crate::Plan::depth_picture`]) of a stack of `frames` for looking at: red = depth, green = how much of
/// it is shown (0: nothing sharp there), blue as it was. `photo`: the result, at any size.
pub fn calm(map: &Merged, photo: Option<&Merged>, frames: usize) -> Merged {
    let g = Grid { w: map.w, h: map.h };
    let photo = photo.filter(|p| p.w >= g.w && p.h >= g.h).map(|p| raw::development::downscale(&p.px, p.w, p.h, g.w, g.h));
    let at: Vec<f32> = map.px.iter().map(|p| p[0]).collect();
    let alike = (ALIKE.0 / (frames.max(2) - 1) as f32).max(ALIKE.1);
    let detail = photo.as_ref().map_or_else(|| vec![1.0; at.len()], |p| g.detail(p));
    let (trust, say) = g.believed(map, &at, alike, &detail);
    let ties = g.ties(photo.as_deref(), &at, &trust, alike);
    let mut now: Vec<f32> = Vec::new();
    for (strength, off) in CALM {
        let weight: Vec<f32> = (0..at.len()).map(|i| {
            let off = if now.is_empty() { 0.0 } else { (at[i] - now[i]) / (alike * off) };
            say[i] / (1.0 + off * off) + 1e-8
        }).collect();
        now = g.smooth(&at, &weight, &ties, strength);
    }
    let shown = g.shown(&trust, &detail);
    Merged { px: now.iter().zip(&shown).zip(&map.px).map(|((d, s), p)| [d.clamp(0.0, 1.0), *s, p[2]]).collect(), w: g.w, h: g.h, noise: map.noise }
}

#[derive(Clone, Copy)]
struct Grid {
    w: usize,
    h: usize,
}

/// Places that hang together.
struct Part {
    count: f32,
    /// the longer side of the box around it
    long: f32,
    /// it reaches the border of the picture
    border: bool,
}

/// How strongly each place holds on to the one on its right and the one below.
struct Ties {
    right: Vec<f32>,
    down: Vec<f32>,
}

impl Grid {
    /// Mean over the square of `reach` around each place.
    fn mean(self, v: &[f32], reach: usize) -> Vec<f32> {
        // each pass goes along the rows and hands them on as columns: after two the picture stands upright again
        let pass = |v: &[f32], w: usize, h: usize| -> Vec<f32> {
            let mut rows = vec![0f32; w * h];
            rows.par_chunks_mut(w).zip(v.par_chunks(w)).for_each(|(out, line)| {
                let mut sum: f64 = line[..reach.min(w)].iter().map(|v| *v as f64).sum();
                for (x, o) in out.iter_mut().enumerate() {
                    sum += line.get(x + reach).map_or(0.0, |v| *v as f64) - if x > reach { line[x - reach - 1] as f64 } else { 0.0 };
                    *o = (sum / ((x + reach).min(w - 1) + 1 - x.saturating_sub(reach)) as f64) as f32;
                }
            });
            (0..w * h).into_par_iter().map(|k| rows[(k % h) * w + k / h]).collect()
        };
        pass(&pass(v, self.w, self.h), self.h, self.w)
    }

    /// The parts of the places `of`, neighbours in one joined by `joins`: per place its part (`u32::MAX`: none).
    fn parts(self, of: impl Fn(usize) -> bool, joins: impl Fn(usize, usize) -> bool) -> (Vec<u32>, Vec<Part>) {
        let Grid { w, h } = self;
        let (mut label, mut parts, mut open) = (vec![u32::MAX; w * h], Vec::new(), Vec::new());
        for start in 0..w * h {
            if label[start] != u32::MAX || !of(start) {
                continue;
            }
            label[start] = parts.len() as u32;
            open.push(start);
            let (mut count, mut low, mut high) = (0usize, [w, h], [0, 0]);
            while let Some(i) = open.pop() {
                let (x, y) = (i % w, i / w);
                count += 1;
                (low, high) = ([low[0].min(x), low[1].min(y)], [high[0].max(x), high[1].max(y)]);
                for j in [(x > 0).then(|| i - 1), (x + 1 < w).then_some(i + 1), (y > 0).then(|| i - w), (y + 1 < h).then_some(i + w)].into_iter().flatten() {
                    if label[j] == u32::MAX && of(j) && joins(i, j) {
                        label[j] = parts.len() as u32;
                        open.push(j);
                    }
                }
            }
            let border = low.contains(&0) || high[0] + 1 == w || high[1] + 1 == h;
            parts.push(Part { count: count as f32, long: (high[0] - low[0]).max(high[1] - low[1]) as f32 + 1.0, border });
        }
        (label, parts)
    }

    /// 0 … 1: is something sharp in the photo at each place?
    fn detail(self, photo: &[[f32; 3]]) -> Vec<f32> {
        let light: Vec<f32> = photo.iter().map(|p| (0.3 * p[0] + 0.6 * p[1] + 0.1 * p[2]).max(0.0).sqrt()).collect();
        let fine: Vec<f32> = light.iter().zip(&self.mean(&light, 1)).map(|(a, b)| (a - b).abs()).collect();
        self.mean(&fine, 3).iter().zip(&self.mean(&light, 3)).map(|(f, l)| step(f / (l + 0.01), DETAIL.0, DETAIL.1)).collect()
    }

    /// How far the depth of each place is believed, and how much it says about the places around.
    fn believed(self, map: &Merged, at: &[f32], alike: f32, detail: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let (label, parts) = self.parts(|i| map.px[i][1] > CERTAIN, |i, j| (at[i] - at[j]).abs() <= alike);
        let (all, edge) = (at.len() as f32, self.w.max(self.h) as f32);
        let of_part: Vec<(f32, f32)> = parts.iter().map(|p| {
            let thin = step(p.long * p.long / p.count, THIN.0, THIN.1) * step(p.long, LONG.0 * edge, LONG.1 * edge);
            (thin.max(step(p.count / all, LARGE.0, LARGE.1)), (p.count / (FULL_SAY * all)).sqrt().clamp(SMALL_SAY, 1.0))
        }).collect();
        label.iter().enumerate().map(|(i, l)| {
            let Some((believed, say)) = of_part.get(*l as usize) else { return (0.0, 0.0) };
            let t = map.px[i][1] * believed;
            let t = if t < LEAST { 0.0 } else { t * detail[i] };
            (t, t * say)
        }).unzip()
    }

    fn ties(self, photo: Option<&[[f32; 3]]>, at: &[f32], trust: &[f32], alike: f32) -> Ties {
        let guide: Option<[Vec<f32>; 3]> = photo.map(|p| {
            let root: Vec<[f32; 3]> = p.iter().map(|p| p.map(|v| v.max(0.0).sqrt())).collect();
            let mut green: Vec<f32> = root.iter().map(|p| p[1]).collect();
            let high = green.len() * 95 / 100;
            let scale = BRIGHT / green.select_nth_unstable_by(high, f32::total_cmp).1.max(1e-4);
            std::array::from_fn(|c| self.mean(&root.iter().map(|p| p[c] * scale).collect::<Vec<_>>(), 1))
        });
        let hold = |i: usize, j: usize| {
            let seen = guide.as_ref().map_or(1.0, |g| (-g.iter().map(|c| (c[i] - c[j]).abs()).fold(0.0, f32::max) / EDGE).exp().max(HOLD));
            // a jump between two places that are believed is an edge, whatever the photo says
            let jump = if trust[i].min(trust[j]) > 0.0 { (-((at[i] - at[j]) / alike).powi(2)).exp() } else { 1.0 };
            (seen * jump).max(1e-6)
        };
        let (w, h) = (self.w, self.h);
        Ties {
            right: (0..w * h).into_par_iter().map(|i| if i % w + 1 < w { hold(i, i + 1) } else { 0.0 }).collect(),
            down: (0..w * h).into_par_iter().map(|i| if i + w < w * h { hold(i, i + w) } else { 0.0 }).collect(),
        }
    }

    /// `v`, each place counting by its `weight`, smoothed along the `ties`.
    fn smooth(self, v: &[f32], weight: &[f32], ties: &Ties, strength: f64) -> Vec<f32> {
        const ROUNDS: i32 = 3;
        let Grid { w, h } = self;
        // (value · weight and weight side by side)
        let mut now: Vec<[f64; 2]> = v.iter().zip(weight).map(|(v, k)| [(v * k) as f64, *k as f64]).collect();
        for round in 0..ROUNDS {
            let pull = 1.5 * strength * 4f64.powi(ROUNDS - round - 1) / (4f64.powi(ROUNDS) - 1.0);
            now.par_chunks_mut(w).enumerate().for_each(|(y, row)| settle(row, |x| pull * ties.right[y * w + x] as f64));
            let mut turned: Vec<[f64; 2]> = (0..w * h).into_par_iter().map(|i| now[i % h * w + i / h]).collect();
            turned.par_chunks_mut(h).enumerate().for_each(|(x, column)| settle(column, |y| pull * ties.down[y * w + x] as f64));
            now = (0..w * h).into_par_iter().map(|i| turned[i % w * h + i / w]).collect();
        }
        now.into_iter().map(|[v, k]| (v / k) as f32).collect()
    }

    /// How much of each place is shown: where the depth is believed, and between such places where the photo is sharp.
    fn shown(self, trust: &[f32], detail: &[f32]) -> Vec<f32> {
        let (near, wide, far) = (self.mean(trust, 1), self.mean(trust, 6), self.mean(trust, 16));
        let mut shown: Vec<f32> = (0..trust.len()).map(|i| step(near[i], 0.3, 0.6).max(step(wide[i], 0.25, 0.45)).max(detail[i] * step(far[i], 0.12, 0.3))).collect();
        let (hole, holes) = self.parts(|i| shown[i] < 0.5, |_, _| true);
        let mut fine = vec![0f32; holes.len()];
        hole.iter().zip(detail).filter(|(k, _)| **k != u32::MAX).for_each(|(k, d)| fine[*k as usize] += d);
        let all = trust.len() as f32;
        let closed: Vec<bool> = holes.iter().zip(&fine).map(|(p, f)| !p.border && (p.count < HOLES.0 * all || p.count < HOLES.1 * all && f / p.count > HOLES.2)).collect();
        // (with its rim, which is half dark)
        let closed = self.mean(&hole.iter().map(|k| closed.get(*k as usize).is_some_and(|c| *c) as u8 as f32).collect::<Vec<_>>(), 3);
        shown.iter_mut().zip(&closed).for_each(|(s, c)| *s = s.max(step(*c, 0.0, 0.15)));
        shown
    }
}

/// One line of the smoothing: every place is pulled to the next one by `pull` (tridiagonal system).
fn settle(line: &mut [[f64; 2]], pull: impl Fn(usize) -> f64) {
    let n = line.len();
    let mut next = vec![0.0; n];
    let mut before = 0.0;
    for i in 0..n {
        let after = if i + 1 < n { pull(i) } else { 0.0 };
        let last = if i > 0 { next[i - 1] } else { 0.0 };
        // (`next` holds what the place takes from the one after it)
        let own = 1.0 + before + after - before * last;
        next[i] = after / own;
        for k in 0..2 {
            line[i][k] = (line[i][k] + if i > 0 { before * line[i - 1][k] } else { 0.0 }) / own;
        }
        before = after;
    }
    for i in (0..n.saturating_sub(1)).rev() {
        for k in 0..2 {
            line[i][k] += next[i] * line[i + 1][k];
        }
    }
}
