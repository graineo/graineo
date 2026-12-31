//! The calm depth of the room of the merge area (`merge_space_sheets.rs`), for this view only: the depth map tells for
//! every place on its own which frame was sharpest, so on plain or glittering ground it is full of speckles. Here things
//! that look alike get one steady depth that follows the edges of the photo, and what has nothing sharp on it and runs
//! out of the picture fades away.
//!
//! The means: a smoothing that stops at edges of the photo (weighted least squares along rows and columns; Min et al.,
//! "Fast Global Image Smoothing Based on Weighted Least Squares", 2014), in which every place counts as far as it can be
//! trusted. Is the form of the picture known from a depth network, it stands in where the measurement cannot be trusted
//! (`merge_space_form.rs`).

use rayon::prelude::*;

#[path = "merge_space_form.rs"]
mod form;

/// Neighbouring places farther apart than this share of the stack (at least a frame) are two objects.
const JUMP: f32 = 0.08;
/// A change of so many jumps within a few places is the edge of an object, less a steep slope.
const CLIFF: f32 = 6.0;
/// Strength of the smoothing round by round; from the second on, what lies off the round before counts less.
const CALM: [f64; 3] = [2000.0, 600.0, 200.0];
/// Difference in colour (0 … 255) that counts as an edge: for the depth, for telling the thing from the ground, and for
/// the exact line between them.
const EDGE: [f64; 3] = [12.0, 10.0, 4.0];
const SPREAD: f64 = 300.0;
/// Fine contrast of a place relative to that of the sharpest ones: from here it is part of the thing; below, of the ground.
const SHARP: f32 = 0.3;
const PLAIN: f32 = 0.13;
/// How far around a place its contrast is looked at.
const AROUND: usize = 8;
/// Fine contrast (levels) the sharpest places need for a ground to be told at all.
const VISIBLE: f32 = 1.0;
/// Ground: at least this share of the picture. With less than that left it was none. Parts of the thing smaller than
/// this share of its largest one go with the ground.
const LARGE: f32 = 0.01;
const REST: f32 = 0.08;
/// Is less than this share of the subject ever sharp, the blur around that goes as well (a head around an eye).
const MOSTLY: f32 = 0.5;
const CRUMB: f32 = 0.02;
/// Band along the edge of the thing whose line is found anew (inside, outside); a place in it that is itself this sharp
/// stays (thin things are all edge).
const LINE: [usize; 2] = [14, 5];
const DETAIL: f32 = 0.6;
/// Depth close to that edge is mixed with the blur of what lies behind.
const RIM: f64 = 8.0;
/// Separate parts of a sheet smaller than this share of the thing go to the sheets around them.
const SPLINTER: f32 = 0.02;

/// What of the picture is there.
pub(crate) enum Extent {
    /// so much of each place
    Told(Vec<f32>),
    /// all but a ground with nothing sharp on it
    Sharp,
    Whole,
}

/// For every place (as the photo is shown) the frame that made it sharp, in between as fractions, and how much of it is there.
pub(crate) struct Field {
    pub at: Vec<f32>,
    /// 0 ground … 1 thing
    pub there: Vec<f32>,
    pub w: usize,
    pub h: usize,
    pub jump: f32,
}

impl Field {
    /// `raw`: frame and certainty of each place (`None`: beyond the picture). `slab`: which sheet a depth goes to, for
    /// the range (first, last) of depths there are. `near`: how near each place is as a depth network sees it.
    pub fn new(raw: &[Option<[f32; 2]>], photo: &[[u8; 3]], extent: Extent, near: Option<&[f32]>, w: usize, h: usize, last: f32, slab: impl Fn(f32, [f32; 2]) -> usize) -> Field {
        let g = Grid { w, h };
        let light: Vec<f32> = photo.iter().map(|p| 0.3 * p[0] as f32 + 0.6 * p[1] as f32 + 0.1 * p[2] as f32).collect();
        let soft = g.mean(&light, 2);
        let fine: Vec<f32> = light.iter().zip(&soft).map(|(a, b)| (a - b).abs()).collect();
        let guide = {
            let c: [Vec<f32>; 3] = std::array::from_fn(|k| g.mean(&photo.iter().map(|p| p[k] as f32).collect::<Vec<_>>(), 1));
            (0..w * h).map(|i| [c[0][i], c[1][i], c[2][i]]).collect::<Vec<_>>()
        };
        let blank: Vec<bool> = raw.iter().map(|r| r.is_none()).collect();
        let (thing, there) = match extent {
            Extent::Told(weight) if weight.iter().any(|t| *t >= 0.5) => {
                let soft = g.mean(&weight, 1);
                let there: Vec<f32> = soft.iter().zip(&blank).map(|(t, b)| if *b { 0.0 } else { *t }).collect();
                let subject: Vec<bool> = weight.iter().zip(&blank).map(|(t, b)| *t >= 0.5 && !b).collect();
                let (sharp, visible) = g.thing(&fine, &guide, &blank);
                let count = |of: &dyn Fn(usize) -> bool| (0..w * h).filter(|i| of(*i)).count() as f32;
                let both = count(&|i| subject[i] && sharp[i]);
                if both >= REST * (w * h) as f32 && both < MOSTLY * count(&|i| subject[i]) {
                    ((0..w * h).map(|i| subject[i] && sharp[i]).collect(), there.iter().zip(&visible).map(|(a, b)| a.min(*b)).collect())
                } else {
                    (subject, there)
                }
            }
            Extent::Whole => g.whole(&blank),
            _ => g.thing(&fine, &guide, &blank),
        };
        let jump = (JUMP * last).max(1.0);
        let measured = form::Measured { raw, fine: &fine, guide: &guide, thing: &thing, jump, last };
        let calm = g.calm(raw, &fine, &guide, &thing, jump, &slab);
        let at = near.and_then(|near| form::combined(g, &measured, near, form::needed(&measured, &calm)?, &slab)).unwrap_or_else(|| g.steps_at_jumps(&calm, CLIFF * jump));
        Field { at, there, w, h, jump }
    }

    /// The four places around a point (fractions of the picture) and how near it is to them.
    fn near(&self, u: f32, v: f32) -> ([usize; 4], [f32; 2]) {
        let place = |t: f32, n: usize| {
            let x = (t * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            (x as usize, (x as usize + 1).min(n - 1), x.fract())
        };
        let ((x0, x1, fx), (y0, y1, fy)) = (place(u, self.w), place(v, self.h));
        ([y0 * self.w + x0, y0 * self.w + x1, y1 * self.w + x0, y1 * self.w + x1], [fx, fy])
    }

    /// The frame there: between two places of an object in between, at an edge that of the nearest place.
    pub fn at(&self, u: f32, v: f32) -> f32 {
        let (k, f) = self.near(u, v);
        let a = k.map(|i| self.at[i]);
        let (lo, hi) = a.iter().fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(*x), h.max(*x)));
        if hi - lo > self.jump {
            return a[(f[0] > 0.5) as usize + 2 * (f[1] > 0.5) as usize];
        }
        between(a, f)
    }

    pub fn there(&self, u: f32, v: f32) -> f32 {
        let (k, f) = self.near(u, v);
        between(k.map(|i| self.there[i]), f)
    }

    /// The surfaces near a point: depths without a jump between them make one, given as (nearest, farthest, middle).
    pub fn surfaces(&self, u: f32, v: f32, reach: usize) -> Vec<[f32; 3]> {
        let g = Grid { w: self.w, h: self.h };
        let own = ((v * self.h as f32) as usize).min(self.h - 1) * self.w + ((u * self.w as f32) as usize).min(self.w - 1);
        let mut near: Vec<f32> = g.around(own, reach).filter(|j| self.there[*j] > 0.0).map(|j| self.at[j]).collect();
        near.sort_unstable_by(f32::total_cmp);
        near.chunk_by(|a, b| b - a <= self.jump).map(|c| [c[0], c[c.len() - 1], c.iter().sum::<f32>() / c.len() as f32]).collect()
    }
}

fn between(a: [f32; 4], [fx, fy]: [f32; 2]) -> f32 {
    (a[0] * (1.0 - fx) + a[1] * fx) * (1.0 - fy) + (a[2] * (1.0 - fx) + a[3] * fx) * fy
}

#[derive(Clone, Copy)]
struct Grid {
    w: usize,
    h: usize,
}

impl Grid {
    fn around(self, i: usize, reach: usize) -> impl Iterator<Item = usize> {
        let (x, y) = (i % self.w, i / self.w);
        let columns = x.saturating_sub(reach)..(x + reach + 1).min(self.w);
        (y.saturating_sub(reach)..(y + reach + 1).min(self.h)).flat_map(move |v| columns.clone().map(move |u| v * self.w + u))
    }

    fn is_edge(self, i: usize) -> bool {
        let (x, y) = (i % self.w, i / self.w);
        x == 0 || y == 0 || x + 1 == self.w || y + 1 == self.h
    }

    /// Mean over the square around each place.
    fn mean(self, a: &[f32], reach: usize) -> Vec<f32> {
        let Grid { w, h } = self;
        let rows: Vec<f32> = (0..w * h).into_par_iter().map(|i| {
            let (x, y) = (i % w, i / w);
            let r = &a[y * w + x.saturating_sub(reach)..y * w + (x + reach + 1).min(w)];
            r.iter().sum::<f32>() / r.len() as f32
        }).collect();
        (0..w * h).into_par_iter().map(|i| {
            let (x, y) = (i % w, i / w);
            let (from, to) = (y.saturating_sub(reach), (y + reach + 1).min(h));
            (from..to).map(|v| rows[v * w + x]).sum::<f32>() / (to - from) as f32
        }).collect()
    }

    /// The parts that hang together among the places `of` gives a label.
    fn parts(self, of: impl Fn(usize) -> Option<usize>) -> Vec<(usize, Vec<usize>)> {
        let mut seen = vec![false; self.w * self.h];
        let mut parts = Vec::new();
        for start in 0..seen.len() {
            let Some(own) = of(start).filter(|_| !seen[start]) else { continue };
            seen[start] = true;
            let (mut part, mut k) = (vec![start], 0);
            while let Some(&i) = part.get(k) {
                k += 1;
                for j in self.around(i, 1) {
                    if !seen[j] && of(j) == Some(own) {
                        seen[j] = true;
                        part.push(j);
                    }
                }
            }
            parts.push((own, part));
        }
        parts
    }

    /// Steps from each place to the nearest one of `to`, at most `most`.
    fn steps(self, to: impl Fn(usize) -> bool, most: usize) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.w * self.h).map(|i| if to(i) { 0 } else { most }).collect();
        let mut front: Vec<usize> = (0..out.len()).filter(|i| out[*i] == 0).collect();
        for step in 1..most {
            let mut next = Vec::new();
            for i in front {
                for j in self.around(i, 1) {
                    if out[j] == most {
                        out[j] = step;
                        next.push(j);
                    }
                }
            }
            front = next;
        }
        out
    }

    /// `a`, each place counting by its `weight`, smoothed up to the edges of `guide`.
    fn smooth<const N: usize>(self, a: impl Fn(usize) -> f64, weight: &[f64], guide: &[[f32; N]], strength: f64, edge: f64) -> Vec<f64> {
        const ROUNDS: i32 = 3;
        let Grid { w, h } = self;
        // (value · weight and weight side by side)
        let mut now: Vec<[f64; 2]> = weight.iter().enumerate().map(|(i, k)| [a(i) * k, *k]).collect();
        let alike = |i: usize, j: usize| (-(0..N).map(|k| (guide[i][k] - guide[j][k]).abs()).fold(0.0, f32::max) as f64 / edge).exp();
        for round in 0..ROUNDS {
            let pull = 1.5 * strength * 4f64.powi(ROUNDS - round - 1) / (4f64.powi(ROUNDS) - 1.0);
            now.par_chunks_mut(w).enumerate().for_each(|(y, row)| settle(row, |x| pull * alike(y * w + x, y * w + x + 1)));
            let mut turned: Vec<[f64; 2]> = (0..w * h).into_par_iter().map(|i| now[i % h * w + i / h]).collect();
            turned.par_chunks_mut(h).enumerate().for_each(|(x, column)| settle(column, |y| pull * alike(y * w + x, (y + 1) * w + x)));
            now = (0..w * h).into_par_iter().map(|i| turned[i % w * h + i / w]).collect();
        }
        now.into_iter().map(|[a, k]| a / k).collect()
    }

    fn whole(self, blank: &[bool]) -> (Vec<bool>, Vec<f32>) {
        blank.iter().map(|b| (!b, !b as u8 as f32)).unzip()
    }

    /// What of the picture is the thing: `true` for its places, and how much of each is there (soft at its edge).
    fn thing(self, fine: &[f32], guide: &[[f32; 3]], blank: &[bool]) -> (Vec<bool>, Vec<f32>) {
        let count = self.w * self.h;
        let contrast = self.mean(fine, AROUND);
        let mut sorted = contrast.clone();
        let sharp = *sorted.select_nth_unstable_by(count * 95 / 100, f32::total_cmp).1;
        if sharp < VISIBLE {
            return self.whole(blank);
        }
        // the sharp places are the thing, the plain ones the ground, and what looks like either goes with it
        let told = |i: usize| if blank[i] || contrast[i] < PLAIN * sharp { Some(0.0) } else if contrast[i] > SHARP * sharp { Some(1.0) } else { None };
        let weight: Vec<f64> = (0..count).map(|i| if told(i).is_some() { 1.0 } else { 1e-3 }).collect();
        let first = self.smooth(|i| told(i).unwrap_or(0.5), &weight, guide, SPREAD, EDGE[1]);
        let thing = self.whole_thing(|i| first[i] >= 0.5);
        // its line exactly: what is clearly inside and outside spreads up to the edge of the photo between them
        let inside = self.steps(|i| !thing[i], LINE[0] + 1);
        let outside = self.steps(|i| thing[i], LINE[1] + 1);
        let detail = self.mean(fine, 1);
        let told = |i: usize| if inside[i] > LINE[0] || thing[i] && detail[i] > DETAIL * sharp { Some(1.0) } else if outside[i] > LINE[1] { Some(0.0) } else { None };
        let weight: Vec<f64> = (0..count).map(|i| if told(i).is_some() { 1.0 } else { 1e-4 }).collect();
        let line = self.smooth(|i| told(i).unwrap_or(0.5), &weight, guide, SPREAD, EDGE[2]);
        let thing = self.whole_thing(|i| line[i] >= 0.5);
        let left = (0..count).filter(|i| thing[*i] && !blank[*i]).count();
        if left < (REST * count as f32) as usize {
            return self.whole(blank);
        }
        let beside = self.steps(|i| thing[i], 4);
        let there: Vec<f32> = (0..count).map(|i| {
            let t = ((line[i] as f32 - 0.25) / 0.5).clamp(0.0, 1.0);
            if blank[i] || beside[i] >= 4 { 0.0 } else if thing[i] { t.max(0.5) } else { t }
        }).collect();
        // (holes that were closed are there altogether)
        let deep = self.steps(|i| !thing[i], 4);
        let there: Vec<f32> = there.into_iter().zip(deep).map(|(t, d)| if d >= 4 { 1.0 } else { t }).collect();
        let soft = self.mean(&there, 1);
        ((0..count).map(|i| thing[i] && !blank[i]).collect(), (0..count).map(|i| if blank[i] { 0.0 } else { soft[i] }).collect())
    }

    /// Without holes (what is plain in the middle of it may be a smooth object) and without crumbs.
    fn whole_thing(self, is: impl Fn(usize) -> bool) -> Vec<bool> {
        let mut thing = vec![true; self.w * self.h];
        for (_, part) in self.parts(|i| (!is(i)).then_some(0)) {
            if part.len() as f32 >= LARGE * thing.len() as f32 && part.iter().any(|i| self.is_edge(*i)) {
                part.iter().for_each(|i| thing[*i] = false);
            }
        }
        let parts = self.parts(|i| thing[i].then_some(0));
        let largest = parts.iter().map(|p| p.1.len()).max().unwrap_or(0) as f32;
        for (_, part) in parts.iter().filter(|p| (p.1.len() as f32) < CRUMB * largest) {
            part.iter().for_each(|i| thing[*i] = false);
        }
        thing
    }

    /// Where the depth jumps, no place lies in the air between the two sides: each goes to the nearer one.
    fn steps_at_jumps(self, at: &[f32], jump: f32) -> Vec<f32> {
        (0..at.len()).into_par_iter().map(|i| {
            let [lo, hi] = self.around(i, 3).fold([f32::MAX, f32::MIN], |r, j| [r[0].min(at[j]), r[1].max(at[j])]);
            if hi - lo <= jump { at[i] } else if at[i] - lo < hi - at[i] { lo } else { hi }
        }).collect()
    }

    fn calm(self, raw: &[Option<[f32; 2]>], fine: &[f32], guide: &[[f32; 3]], thing: &[bool], jump: f32, slab: impl Fn(f32, [f32; 2]) -> usize) -> Vec<f32> {
        let count = self.w * self.h;
        let depth: Vec<f32> = raw.iter().map(|r| r.map_or(0.0, |r| r[0])).collect();
        let near = self.mean(fine, 2);
        let rim = self.steps(|i| !thing[i], RIM as usize);
        // trusted is what is certain, agrees with its neighbours, has something on it, and lies well within the thing
        let mut trust: Vec<f64> = (0..count).into_par_iter().map(|i| {
            let (same, all) = self.around(i, 3).fold((0, 0), |(s, a), j| (s + ((depth[j] - depth[i]).abs() < jump) as usize, a + 1));
            let agree = same as f64 / all as f64;
            let within = if thing[i] { (rim[i] as f64 / RIM).powi(2).max(0.02) } else { 1e-3 };
            raw[i].map_or(0.0, |r| r[1] as f64) * agree * agree * (near[i] as f64 / 3.0).clamp(0.02, 1.0) * within
        }).collect();
        let size = thing.iter().filter(|t| **t).count();
        let mut at = Vec::new();
        // splinters that remain have no say in the next turn: their places take the depth around them
        for turn in 0..4 {
            for (k, strength) in CALM.into_iter().enumerate() {
                let weight: Vec<f64> = (0..count).map(|i| {
                    let off = if k == 0 { 0.0 } else { (depth[i] as f64 - at[i]) / (jump as f64 * if k == 1 { 2.0 } else { 1.0 }) };
                    trust[i] / (1.0 + off * off) + 1e-6
                }).collect();
                at = self.smooth(|i| depth[i] as f64, &weight, guide, strength, EDGE[0]);
            }
            if turn == 3 {
                break;
            }
            let range = (0..count).filter(|i| thing[*i]).fold([f32::MAX, f32::MIN], |r, i| [r[0].min(at[i] as f32), r[1].max(at[i] as f32)]);
            let parts = self.parts(|i| thing[i].then(|| slab(at[i] as f32, range)));
            let mut largest = std::collections::HashMap::new();
            parts.iter().for_each(|(s, p)| { let l = largest.entry(*s).or_insert(0); *l = p.len().max(*l); });
            let splinters: Vec<usize> = parts.iter().filter(|(s, p)| (p.len() as f32) < SPLINTER * size as f32 && p.len() < largest[s]).flat_map(|p| p.1.iter().copied()).collect();
            if splinters.is_empty() {
                break;
            }
            let mut out = vec![false; count];
            splinters.into_iter().for_each(|i| out[i] = true);
            let beside = self.steps(|i| out[i], 6);
            trust.iter_mut().zip(beside).filter(|(_, b)| *b < 6).for_each(|(t, _)| *t = 0.0);
        }
        at.into_iter().map(|a| a as f32).collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoothing_stops_at_an_edge_of_the_photo() {
        let g = Grid { w: 60, h: 20 };
        let guide: Vec<[f32; 3]> = (0..1200).map(|i| [if i % 60 < 30 { 20.0 } else { 220.0 }; 3]).collect();
        let a = |i: usize| (if i % 60 < 30 { 2.0 } else { 8.0 }) + if i % 7 == 0 { 1.0 } else { 0.0 };
        let s = g.smooth(a, &vec![1.0; 1200], &guide, 200.0, 10.0);
        assert!((0..1200).all(|i| (s[i] - if i % 60 < 30 { 2.14 } else { 8.14 }).abs() < 0.2));
    }

    #[test]
    fn a_thin_part_of_the_thing_stays_and_the_plain_ground_goes() {
        let (w, h) = (300, 200);
        // a block with a leg five places wide
        let thing = |x: usize, y: usize| (80..160).contains(&x) && (60..140).contains(&y) || (160..230).contains(&x) && (98..103).contains(&y);
        let photo: Vec<[u8; 3]> = (0..w * h).map(|i| [if !thing(i % w, i / w) { 30 } else if (i % w + i / w) % 2 == 0 { 120 } else { 200 }; 3]).collect();
        let f = Field::new(&vec![Some([3.0, 1.0]); w * h], &photo, Extent::Sharp, None, w, h, 9.0, |_, _| 0);
        let there = |x: usize, y: usize| f.there[y * w + x];
        assert!(there(120, 100) > 0.99 && there(200, 100) > 0.9, "{} {}", there(120, 100), there(200, 100));
        assert!([(10, 10), (290, 190), (120, 40), (200, 120)].iter().all(|(x, y)| there(*x, *y) < 0.01));
    }

    #[test]
    fn the_blur_of_a_subject_goes_when_little_of_it_is_sharp() {
        let (w, h) = (300, 200);
        let there = |sharp: usize| {
            // the subject spans 200 places, sharp only on the first ones
            let inside = |i: usize| (50..250).contains(&(i % w)) && (20..180).contains(&(i / w));
            let photo: Vec<[u8; 3]> = (0..w * h).map(|i| [if inside(i) && i % w < 50 + sharp { if (i % w + i / w) % 2 == 0 { 120 } else { 200 } } else { 30 }; 3]).collect();
            let subject = (0..w * h).map(|i| inside(i) as u8 as f32).collect();
            let f = Field::new(&vec![Some([3.0, 1.0]); w * h], &photo, Extent::Told(subject), None, w, h, 9.0, |_, _| 0);
            [70, 230, 280].map(|x| f.there[100 * w + x])
        };
        assert_eq!(there(150), [1.0, 1.0, 0.0], "mostly sharp: the subject as it was found");
        let [sharp, blur, ground] = there(60);
        assert!(sharp > 0.99 && blur < 0.01 && ground == 0.0);
    }

    #[test]
    fn two_things_make_two_surfaces_and_a_slope_one() {
        let field = |at: fn(usize) -> f32| Field { at: (0..400).map(|i| at(i % 20)).collect(), there: vec![1.0; 400], w: 20, h: 20, jump: 1.0 };
        assert_eq!(field(|x| if x < 10 { 1.0 } else { 9.0 }).surfaces(0.5, 0.5, 4), [[1.0; 3], [9.0; 3]]);
        assert_eq!(field(|x| x as f32 * 0.5).surfaces(0.5, 0.5, 4).len(), 1);
    }
}
