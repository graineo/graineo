//! The coarse form a depth network sees in the finished picture, brought together with the depth measured from the
//! sharpness (`merge_space_depth.rs`), for the room of the merge area.
//!
//! The network knows nearer and farther, but no frames, and it is wrong in detail; the measurement knows the frame, but
//! is wrong on glints, on plain surfaces and beside bright edges. So the form is first put on the scale of the frames
//! (one rising curve for the picture, then a slope and an offset that change slowly across it), and what the measurement
//! says beyond that is smoothed and added: where it can be trusted it decides alone, elsewhere the form stays.
//! A form that explains too little of what was measured is not used at all ([`EXPLAINS`]), nor is any where the
//! measurement is of one piece already ([`AGREES`]).

use super::{Grid, CALM, EDGE, RIM};
use rayon::prelude::*;

/// Share of the spread of the measured depth the form has to explain to be used. A form that fits only so-so tears apart
/// what the measurement had right; it is worth that only where most of the measurement is wrong ([`LOST`]).
const EXPLAINS: f32 = 0.6;
const EXPLAINS_LOST: f32 = 0.2;
/// Below this share of the thing measured where the calm surface lies, the measurement is mostly wrong.
const LOST: f32 = 0.5;
/// From this share of the thing on, measured where the calm surface lies, the measurement needs no help.
const AGREES: f32 = 0.9;
/// The curve is found on the better places (at least half of them), in so many steps of equal count.
const STEPS: usize = 48;
/// Radius of the three means that make up "slowly across the picture" (a bell of about 40 places).
const WIDE: usize = 40;
/// Weight of the form as it stands against the measurement around (share of the mean trust), and at the place itself.
const FEW: f64 = 0.02;
const PULL: f64 = 0.05;
/// Sharpest in an end frame is often only the blur around something bright: this near the ends (share of the stack)
/// the trust falls to this rest.
const ENDS: f32 = 0.06;
const ENDS_REST: f32 = 0.05;
/// A jump of the form counts like so many edges of the photo.
const FORM_EDGE: f64 = 1.5;
/// Beyond so many jumps within a few places no place lies in between.
const CLIFF: f32 = 3.0;
/// Parts of a sheet smaller than this share of the thing join what is around them.
const CRUMB: f32 = 0.0015;

/// What was measured, on the places of the field.
pub(super) struct Measured<'a> {
    pub raw: &'a [Option<[f32; 2]>],
    pub fine: &'a [f32],
    pub guide: &'a [[f32; 3]],
    pub thing: &'a [bool],
    pub jump: f32,
    pub last: f32,
}

/// How much of the measured depth a form has to explain to help the calm surface `at`, made from the measurement alone;
/// `None`: that surface is what was measured nearly everywhere, a form could only make it worse.
pub(super) fn needed(m: &Measured, at: &[f32]) -> Option<f32> {
    let (same, all) = (0..at.len()).filter(|i| m.thing[*i]).fold((0, 0), |(s, a), i| (s + m.raw[i].is_some_and(|r| (r[0] - at[i]).abs() < m.jump) as usize, a + 1));
    let share = same as f32 / all.max(1) as f32;
    engine::log(&format!("merge space: {:.0} % measured where the surface lies", share * 100.0));
    (share < AGREES).then_some(if share < LOST { EXPLAINS_LOST } else { EXPLAINS })
}

/// The depth of both together; `None`: the form explains less than `needed` of what was measured. `form`: larger is nearer.
pub(super) fn combined(g: Grid, m: &Measured, form: &[f32], needed: f32, slab: impl Fn(f32, [f32; 2]) -> usize) -> Option<Vec<f32>> {
    let depth: Vec<f64> = m.raw.iter().map(|r| r.map_or(0.0, |r| r[0]) as f64).collect();
    let trust = trust(g, m, &depth);
    let (curve, rises) = on_frames(m, form, &depth, &trust, needed)?;
    let base = nearby(g, m, &curve, &depth, trust.clone());
    let jump = m.jump as f64;
    let guide: Vec<[f32; 4]> = (0..base.len()).map(|i| {
        let [r, g, b] = m.guide[i];
        [r, g, b, (base[i] / jump * EDGE[0] * FORM_EDGE) as f32]
    }).collect();
    let mut off: Vec<f64> = Vec::new();
    for (k, strength) in CALM.into_iter().enumerate() {
        let own: Vec<f64> = (0..base.len()).map(|i| {
            let far = if k == 0 { 0.0 } else { (depth[i] - base[i] - off[i]) / (jump * if k == 1 { 2.0 } else { 1.0 }) };
            trust[i] / (1.0 + far * far)
        }).collect();
        let weight: Vec<f64> = own.iter().map(|w| w + PULL).collect();
        off = g.smooth(|i| (depth[i] - base[i]) * own[i] / weight[i], &weight, &guide, strength, EDGE[0]);
    }
    let at: Vec<f32> = base.iter().zip(&off).map(|(a, b)| ((a + b) as f32).clamp(0.0, m.last)).collect();
    let at = g.edges_to_the_front(&g.steps_at_jumps(&at, CLIFF * m.jump), CLIFF * m.jump, rises);
    Some(crumbs(g, at, m.thing, slab))
}

/// How far each measured depth is believed.
fn trust(g: Grid, m: &Measured, depth: &[f64]) -> Vec<f64> {
    let near = g.mean(m.fine, 2);
    let rim = g.steps(|i| !m.thing[i], RIM as usize);
    (0..depth.len()).into_par_iter().map(|i| {
        let Some([_, certain]) = m.raw[i] else { return 0.0 };
        let (same, all) = g.around(i, 3).fold((0, 0), |(s, a), j| (s + ((depth[j] - depth[i]).abs() < m.jump as f64) as usize, a + 1));
        let agree = same as f64 / all as f64;
        // (a thin part is all rim: what counts is how deep within its own width)
        let within = if m.thing[i] {
            let most = g.around(i, RIM as usize).map(|j| rim[j]).max().unwrap_or(2).max(2);
            (rim[i] as f64 / most as f64).powi(2).max(0.02)
        } else {
            1e-3
        };
        let end = depth[i].min(m.last as f64 - depth[i]) as f32 / (ENDS * m.last).max(1e-3);
        certain as f64 * agree * agree * (near[i] as f64 / 3.0).clamp(0.02, 1.0) * within * (end + ENDS_REST).clamp(ENDS_REST, 1.0) as f64
    }).collect()
}

/// The form in frames: the rising or falling curve that suits the trusted places best, and whether it rises (the last
/// frame is the nearest).
fn on_frames(m: &Measured, form: &[f32], depth: &[f64], trust: &[f64], needed: f32) -> Option<(Vec<f64>, bool)> {
    let mut sorted: Vec<f64> = (0..trust.len()).filter(|i| m.thing[*i]).map(|i| trust[i]).collect();
    if sorted.len() < 20 * STEPS {
        return None;
    }
    sorted.sort_unstable_by(f64::total_cmp);
    // (more than half where more than half is good: not the plain ground alone)
    let least = sorted[sorted.len() / 2].min(0.5 * sorted[sorted.len() * 19 / 20]);
    let mut places: Vec<usize> = (0..trust.len()).filter(|i| m.thing[*i] && trust[*i] >= least.max(1e-9) && form[*i].is_finite()).collect();
    if places.len() < 10 * STEPS {
        return None;
    }
    places.sort_unstable_by(|a, b| form[*a].total_cmp(&form[*b]));
    let mut middle: Vec<f64> = places.iter().map(|i| depth[*i]).collect();
    middle.sort_unstable_by(f64::total_cmp);
    let range = middle[middle.len() - 1] - middle[0];
    if range <= 0.0 {
        return None;
    }
    // (a place far off is wrong, however far)
    let error = |at: &dyn Fn(usize) -> f64| {
        let (sum, all) = places.iter().fold((0.0, 0.0), |(s, a), i| (s + trust[*i] * (depth[*i] - at(*i)).abs().min(0.25 * range), a + trust[*i]));
        sum / all.max(1e-12)
    };
    let level = middle[middle.len() / 2];
    let flat = error(&|_| level);
    let best = [1.0, -1.0].map(|sign| { let c = Curve::rising(&places, form, depth, trust, sign, range); (error(&|i| c.at(form[i])), c, sign > 0.0) }).into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    let explained = 1.0 - best.0 / flat.max(1e-12);
    engine::log(&format!("merge space: the form explains {:.0} % of the measured depth", explained * 100.0));
    (explained as f32 >= needed).then(|| (form.iter().map(|f| best.1.at(*f)).collect(), best.2))
}

/// Depth over form, through points in between.
struct Curve(Vec<[f64; 2]>);

impl Curve {
    /// `places` ordered by form; `sign` 1: depth rises with the form, −1: falls.
    fn rising(places: &[usize], form: &[f32], depth: &[f64], trust: &[f64], sign: f64, range: f64) -> Curve {
        let mut weight: Vec<f64> = places.iter().map(|i| trust[*i]).collect();
        let part = places.len().div_ceil(STEPS);
        let mut curve = Curve(Vec::new());
        for _ in 0..5 {
            let mut points: Vec<[f64; 2]> = Vec::new();
            // (value, weight, number of points it stands for): neighbours in the wrong order become one
            let mut runs: Vec<(f64, f64, usize)> = Vec::new();
            for (p, w) in places.chunks(part).zip(weight.chunks(part)) {
                let all: f64 = w.iter().sum::<f64>() + 1e-12;
                let mean = |of: &dyn Fn(usize) -> f64| p.iter().zip(w).map(|(i, w)| of(*i) * w).sum::<f64>() / all;
                points.push([mean(&|i| form[i] as f64), 0.0]);
                runs.push((sign * mean(&|i| depth[i]), all, 1));
                while runs.len() > 1 && runs[runs.len() - 2].0 > runs[runs.len() - 1].0 {
                    let (Some(b), Some(a)) = (runs.pop(), runs.pop()) else { break };
                    runs.push(((a.0 * a.1 + b.0 * b.1) / (a.1 + b.1), a.1 + b.1, a.2 + b.2));
                }
            }
            let steps: Vec<f64> = runs.iter().flat_map(|r| std::iter::repeat_n(sign * r.0, r.2)).collect();
            // (a soft curve, no stairs)
            for (k, p) in points.iter_mut().enumerate() {
                let (sum, all) = (-9i32..=9).fold((0.0, 0.0), |(s, a), d| {
                    let w = (-(d * d) as f64 / 18.0).exp();
                    (s + w * steps[(k as i32 + d).clamp(0, steps.len() as i32 - 1) as usize], a + w)
                });
                p[1] = sum / all;
            }
            curve = Curve(points);
            let off: Vec<f64> = places.iter().map(|i| (depth[*i] - curve.at(form[*i])).abs()).collect();
            let spread = (off.iter().zip(&weight).map(|(o, w)| o * w).sum::<f64>() / weight.iter().sum::<f64>().max(1e-12)).max(0.03 * range);
            weight.iter_mut().enumerate().for_each(|(k, w)| *w = trust[places[k]] / (1.0 + (off[k] / (1.5 * spread)).powi(2)));
        }
        curve
    }

    fn at(&self, form: f32) -> f64 {
        let (x, p) = (form as f64, &self.0);
        let k = p.partition_point(|q| q[0] <= x);
        if k == 0 || k == p.len() {
            return p[k.min(p.len() - 1)][1];
        }
        let ([a, u], [b, v]) = (p[k - 1], p[k]);
        // (points of a plain surface are one but for rounding)
        u + (v - u) * ((x - a) / (b - a).max(1e-12)).clamp(0.0, 1.0)
    }
}

/// The curve with a slope and an offset of its own in each region, as far as there is something to go by.
fn nearby(g: Grid, m: &Measured, curve: &[f64], depth: &[f64], mut trust: Vec<f64>) -> Vec<f64> {
    let count = curve.len();
    let things = m.thing.iter().filter(|t| **t).count().max(1) as f64;
    let ones = g.wide(|_| 1.0);
    let (mut slope, mut offset) = (vec![0.0; count], vec![0.0; count]);
    for _ in 0..2 {
        let off = |i: usize| depth[i] - curve[i];
        let few = FEW * (0..count).filter(|i| m.thing[*i]).map(|i| trust[i]).sum::<f64>() / things;
        let all = g.wide(|i| trust[i]);
        let [c, o, cc, co] = [
            g.wide(|i| trust[i] * curve[i]),
            g.wide(|i| trust[i] * off(i)),
            g.wide(|i| trust[i] * curve[i] * curve[i]),
            g.wide(|i| trust[i] * curve[i] * off(i)),
        ];
        let own: Vec<[f64; 2]> = (0..count).map(|i| {
            let w = all[i] + 1e-9;
            let (c, o) = (c[i] / w, o[i] / w);
            let sure = w / (w + few);
            let slope = (sure * (co[i] / w - c * o) / ((cc[i] / w - c * c).max(0.0) + (0.7 * m.jump as f64).powi(2))).clamp(-1.0, 1.0);
            [slope, sure * (o - slope * c)]
        }).collect();
        let [s, t] = [0, 1].map(|k| g.wide(|i| own[i][k]));
        (0..count).for_each(|i| (slope[i], offset[i]) = (s[i] / ones[i], t[i] / ones[i]));
        trust.iter_mut().enumerate().for_each(|(i, t)| *t /= 1.0 + ((off(i) - slope[i] * curve[i] - offset[i]) / (2.0 * m.jump as f64)).powi(2));
    }
    (0..count).map(|i| curve[i] * (1.0 + slope[i]) + offset[i]).collect()
}

/// Tiny parts of a sheet take the depth of the nearest place beside them, and so does the soft edge around the thing
/// (the form is that of the ground there).
fn crumbs(g: Grid, mut at: Vec<f32>, thing: &[bool], slab: impl Fn(f32, [f32; 2]) -> usize) -> Vec<f32> {
    let least = CRUMB * thing.iter().filter(|t| **t).count() as f32;
    for _ in 0..3 {
        let range = (0..at.len()).filter(|i| thing[*i]).fold([f32::MAX, f32::MIN], |r, i| [r[0].min(at[i]), r[1].max(at[i])]);
        let mut open: Vec<bool> = thing.iter().map(|t| !t).collect();
        g.parts(|i| thing[i].then(|| slab(at[i], range))).iter().filter(|(_, p)| (p.len() as f32) < least).flat_map(|(_, p)| p).for_each(|i| open[*i] = true);
        g.from_beside(&mut at, open);
    }
    at
}

impl Grid {
    /// The outline of a thing belongs to it, not to what lies behind: at a jump the near side gets one place more
    /// (`rises`: the last frame is the nearest).
    fn edges_to_the_front(self, at: &[f32], jump: f32, rises: bool) -> Vec<f32> {
        (0..at.len()).into_par_iter().map(|i| {
            let near = self.around(i, 1).map(|j| at[j]).fold(at[i], if rises { f32::max } else { f32::min });
            if (near - at[i]).abs() > jump { near } else { at[i] }
        }).collect()
    }

    /// Every open place takes the value of the nearest one that is not.
    fn from_beside(self, at: &mut [f32], mut open: Vec<bool>) {
        let mut front: Vec<usize> = (0..at.len()).filter(|i| !open[*i]).collect();
        while !front.is_empty() {
            let mut next = Vec::new();
            for i in front {
                for j in self.around(i, 1) {
                    if open[j] {
                        (open[j], at[j]) = (false, at[i]);
                        next.push(j);
                    }
                }
            }
            front = next;
        }
    }

    /// Sum over a wide, soft surrounding of each place.
    fn wide(self, a: impl Fn(usize) -> f64) -> Vec<f64> {
        let Grid { w, h } = self;
        let mut now: Vec<f64> = (0..w * h).map(a).collect();
        for _ in 0..3 {
            now.par_chunks_mut(w).for_each(run);
            let mut turned: Vec<f64> = (0..w * h).into_par_iter().map(|i| now[i % h * w + i / h]).collect();
            turned.par_chunks_mut(h).for_each(run);
            now = (0..w * h).into_par_iter().map(|i| turned[i % w * h + i / w]).collect();
        }
        now
    }
}

/// Mean over [`WIDE`] places to both sides; beyond the ends there is nothing.
fn run(line: &mut [f64]) {
    let sums: Vec<f64> = std::iter::once(0.0).chain(line.iter().scan(0.0, |s, v| { *s += v; Some(*s) })).collect();
    let n = line.len();
    line.iter_mut().enumerate().for_each(|(i, v)| *v = (sums[(i + WIDE + 1).min(n)] - sums[i.saturating_sub(WIDE)]) / (2 * WIDE + 1) as f64);
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 160;
    const H: usize = 120;
    const LAST: f32 = 20.0;

    /// A ball on a leaning ground in a picture that is all thing: its true depth (0 … 20). (Ground and form level to the
    /// last digit bend the curve at the step; the form then explains too little and is left out.)
    fn ball(i: usize) -> f32 {
        let r = ((i % W) as f32 - 80.0).hypot((i / W) as f32 - 60.0) / 55.0;
        if r < 1.0 { 1.0 + 16.0 * (1.0 - (1.0 - r * r).sqrt()) } else { 19.0 - (i / W) as f32 * 0.06 }
    }

    /// Mean distance from the truth of what comes out for a measurement and a form.
    fn error(measured: impl Fn(usize) -> f32, form: impl Fn(usize) -> f32) -> Option<f32> {
        let raw: Vec<Option<[f32; 2]>> = (0..W * H).map(|i| Some([measured(i), 1.0])).collect();
        let m = Measured { raw: &raw, fine: &[4.0; W * H], guide: &[[90.0; 3]; W * H], thing: &[true; W * H], jump: 1.6, last: LAST };
        let form: Vec<f32> = (0..W * H).map(form).collect();
        let at = combined(Grid { w: W, h: H }, &m, &form, EXPLAINS, |_, _| 0)?;
        Some((0..W * H).map(|i| (at[i] - ball(i)).abs()).sum::<f32>() / (W * H) as f32)
    }

    /// A patch where the measurement jumps to the last frames, as beside a glint.
    fn wrong(i: usize) -> f32 {
        if (60..90).contains(&(i % W)) && (45..70).contains(&(i / W)) { 19.8 } else { ball(i) }
    }

    #[test]
    fn the_form_takes_over_where_the_measurement_is_wrong() {
        // (the network knows no frames: any falling curve of the depth, whichever end of the stack is near)
        let form = |i: usize| 100.0 / (4.0 + ball(i));
        let e = error(wrong, form).unwrap();
        assert!(e < 0.6, "{e}");
        let e = error(wrong, |i| -form(i)).unwrap();
        assert!(e < 0.6, "{e}");
    }

    #[test]
    fn the_measurement_corrects_a_form_that_is_off() {
        // leaning to one side
        let e = error(ball, |i| 30.0 - ball(i) - (i % W) as f32 * 0.03).unwrap();
        assert!(e < 0.6, "{e}");
    }

    #[test]
    fn a_measurement_of_one_piece_needs_no_form() {
        let asked = |measured: &dyn Fn(usize) -> f32| {
            let raw: Vec<Option<[f32; 2]>> = (0..W * H).map(|i| Some([measured(i), 1.0])).collect();
            needed(&Measured { raw: &raw, fine: &[4.0; W * H], guide: &[[90.0; 3]; W * H], thing: &[true; W * H], jump: 1.6, last: LAST }, &(0..W * H).map(ball).collect::<Vec<_>>())
        };
        assert_eq!(asked(&ball), None);
        assert_eq!(asked(&|i| if i % 5 == 0 { 0.0 } else { ball(i) }), Some(EXPLAINS));
        assert_eq!(asked(&|i| if i % 5 < 3 { 0.0 } else { ball(i) }), Some(EXPLAINS_LOST));
    }

    #[test]
    fn an_outline_goes_with_the_thing_in_front() {
        let g = Grid { w: 6, h: 1 };
        let at = [2.0, 2.0, 2.0, 9.0, 9.0, 9.0];
        assert_eq!(g.edges_to_the_front(&at, 3.0, false), [2.0, 2.0, 2.0, 2.0, 9.0, 9.0]);
        assert_eq!(g.edges_to_the_front(&at, 3.0, true), [2.0, 2.0, 9.0, 9.0, 9.0, 9.0]);
    }

    #[test]
    fn a_form_that_has_nothing_to_do_with_it_is_not_used() {
        assert!(error(ball, |i| ((i % W) as f32 * 0.7).sin() + ((i / W) as f32 * 0.9).cos()).is_none());
        assert!(error(ball, |_| 1.0).is_none());
    }
}
