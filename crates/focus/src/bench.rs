//! Test benches with known truth for what the pictures of [`crate::synth::SCENES`] do not tell: how much faint texture a
//! stack keeps, whatever its number of frames, and what surrounds bright and dark discs, as a profile. The tables:
//! `cargo test --release -p focus bench_ -- --ignored --nocapture`, with `GRAINEO_FOCUS_FRAMES=12,100`,
//! `GRAINEO_FOCUS_SEEDS=3`, `GRAINEO_FOCUS_OUT=<folder>`.

use crate::compare::Comparer;
use crate::fuse::{Curve, Prior};
use crate::measure::smooth;
use crate::stack::{Band, Processor, Stacker};
use crate::synth::{grain, line, texture, Layer, Shot, Stack, WB};
use crate::tests::{fuse, quiet, save, whole};
use crate::{Control, Error, Method, Plan, Settings, Source};
use merge_core::align::Centre;
use merge_core::img::{max_filter, Lanczos};
use merge_core::pyramid::Plane;
use merge_core::render::{frame_rgb, sample_rgb};
use rayon::prelude::*;

type Picture = Vec<[f32; 3]>;

/// Low and high noise, as in `tests::measure`: name, gain, read.
const NOISES: [(&str, f64, f64); 2] = [("low", 0.0002, 5e-7), ("high", 0.003, 2e-5)];

/// The first pass; all but the scenes of `bench_scenes` are told how the frames lie, a large blown disc misleads the
/// alignment by many pixels.
fn plan(s: &Stack, settings: &Settings, ctl: &Control) -> Result<Plan, Error> {
    let mut by = Comparer::processor();
    by.known = Some(s.motion.clone());
    crate::plan::plan_with(s, settings, None, ctl, &mut by)
}

fn numbers(name: &str, default: &[usize]) -> Vec<usize> {
    std::env::var(format!("GRAINEO_FOCUS_{name}")).map_or(default.to_vec(), |v| v.split(',').filter_map(|v| v.parse().ok()).collect())
}

fn seeds(default: usize) -> std::ops::Range<u64> {
    0..numbers("SEEDS", &[default])[0] as u64
}

/// `GRAINEO_FOCUS_SCENE`: only these.
fn wanted(name: &str) -> bool {
    std::env::var("GRAINEO_FOCUS_SCENE").map_or(true, |o| o.split(',').any(|o| o == name))
}

/// Mean and standard deviation.
fn spread(v: &[f64]) -> (f64, f64) {
    let n = v.len().max(1) as f64;
    let mean = v.iter().sum::<f64>() / n;
    (mean, (v.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0)).sqrt())
}

/// What the eye sees of a picture: root of the brightness, blown is white.
pub(crate) fn seen(p: &[[f32; 3]]) -> Vec<f32> {
    p.par_iter().map(|p| p.map(|v| v.clamp(0.0, 1.0))).map(|p| (0.25 * p[0] + 0.5 * p[1] + 0.25 * p[2]).sqrt()).collect()
}

/// What a picture has over its 3 × 3 surroundings.
pub(crate) fn fine(v: &[f32], w: usize, h: usize) -> Vec<f32> {
    let low = smooth(&Plane { w, h, v: v.to_vec() });
    v.iter().zip(&low.v).map(|(a, b)| a - b).collect()
}

/// Share of the fine structure of the truth that is in a picture (regression, so that noise does not count as
/// structure), and the root mean square of the rest.
pub(crate) fn kept(truth: &[f32], px: &[f32], at: impl Iterator<Item = usize>) -> (f64, f64) {
    let (mut tp, mut tt, mut pp, mut n) = (0f64, 0f64, 0f64, 0f64);
    for i in at {
        let (t, p) = (truth[i] as f64, px[i] as f64);
        (tp, tt, pp, n) = (tp + t * p, tt + t * t, pp + p * p, n + 1.0);
    }
    let k = if tt > 0.0 { tp / tt } else { 0.0 };
    (k, ((pp - k * tp) / n.max(1.0)).max(0.0).sqrt())
}

/// The upper bound of a choice of frames: every pixel from the frame nearest to its true depth, laid onto the reference
/// as the merge does it.
fn best_frames(s: &Stack, p: &Plan) -> Picture {
    let (w, h, depth) = (s.shot.w, s.shot.h, s.depth());
    let (lanczos, centre) = (Lanczos::new(), Centre::of(w, h));
    let mut out = vec![[0f32; 3]; w * h];
    for i in 0..s.shot.n {
        let mine = |j: usize| depth[j].round().clamp(0.0, (s.shot.n - 1) as f32) as usize == i;
        if !(0..w * h).any(mine) {
            continue;
        }
        let rgb = frame_rgb(&mut s.load(i).unwrap(), p.wb, false, None, &|| Ok(())).unwrap();
        out.par_iter_mut().enumerate().filter(|(j, _)| mine(*j)).for_each(|(j, o)| {
            let (x, y) = p.motion[i].at((j % w) as f64, (j / w) as f64, &centre);
            let v = sample_rgb(&rgb, w, h, &lanczos, x.clamp(0.0, (w - 1) as f64), y.clamp(0.0, (h - 1) as f64));
            *o = std::array::from_fn(|c| v[c] * p.gain[i][c]);
        });
    }
    out
}

// ---------------------------------------------------------------- faint texture

/// Fine structure of the strips of the ladder in units of the noise of a single frame (standard deviations); the first
/// one is strong whatever the noise.
const STRENGTH: [f64; 6] = [f64::INFINITY, 2.0, 1.0, 0.5, 0.25, 0.0];
/// Fine structure of the strong strip in the root of the light.
const STRONG: f64 = 0.04;
/// Radius of the blur at the other end of the depth, whatever the number of frames.
const FARTHEST: f64 = 20.0;

/// Why a stack has many frames.
#[derive(Clone, Copy, Debug, PartialEq)]
enum More {
    /// the same depth in smaller steps
    Finer,
    /// the same steps over more depth: the plane is in focus within the same 11 frames in the middle, all others are
    /// for something else in the picture
    Deeper,
}

/// A plane from front to back with strips of texture of [`STRENGTH`].
fn ladder(n: usize, more: More, gain: f64, read: f64, seed: u64, strength: [f64; 6]) -> Stack {
    let shot = Shot { w: 720, h: 480, n, blur: if more == More::Finer { FARTHEST / (n - 1) as f64 } else { 1.4 }, breathing: 0.0, radial: 0.0, shake: 0.0, drift: 0.0, gain, read };
    let flat = || -> Vec<Layer> { vec![Layer { colour: Box::new(|_, _| [0.2; 3]), alpha: Box::new(|_, _| 1.0), depth: Box::new(|_, _| 0.0) }] };
    let deviation = |v: &[f32], w: usize| kept(&vec![0.0; v.len()], &fine(v, w, v.len() / w), 0..v.len()).1;
    let one = Stack::new(flat(), Shot { w: 192, h: 192, n: 2, ..shot }, 91);
    let noise = deviation(&seen(&frame_rgb(&mut one.sharp_frame(), WB, false, None, &|| Ok(())).unwrap()), 192);
    let pattern = move |x: f64, y: f64| texture(x, y, 3 + 10 * seed) - 0.5;
    let unit = deviation(&(0..256 * 256).map(|i| pattern((i % 256) as f64, (i / 256) as f64) as f32).collect::<Vec<_>>(), 256);
    let strip = move |x: f64| strength[((x / 120.0) as usize).min(5)];
    let last = (n - 1) as f64;
    let (from, over) = if more == More::Finer { (0.05 * last, 0.9 * last) } else { (0.5 * last - 5.0, 10.0) };
    let plane = Layer {
        colour: Box::new(move |x, y| [(0.2f64.sqrt() + pattern(x, y) / unit * if strip(x).is_finite() { strip(x) * noise } else { STRONG }).max(0.0).powi(2); 3]),
        alpha: Box::new(|_, _| 1.0),
        depth: Box::new(move |_, y| from + over * y / 480.0),
    };
    Stack::new(vec![plane], shot, 101 + seed)
}

/// Per strip: share of the texture kept and the rest, the latter in units of that of a single frame.
fn climb(s: &Stack, px: &[[f32; 3]], area: raw::Region) -> [(f64, f64); 6] {
    let (w, h) = (s.shot.w, s.shot.h);
    let (truth, px) = (fine(&seen(&s.truth()), w, h), fine(&seen(px), w, h));
    let one = fine(&seen(&frame_rgb(&mut s.sharp_frame(), WB, false, None, &|| Ok(())).unwrap()), w, h);
    let rows = area.y + 24..area.y + area.h - 24;
    std::array::from_fn(|k| {
        let at = || rows.clone().flat_map(|y| (120 * k + 20..120 * k + 100).map(move |x| y * w + x));
        let (keeps, rest) = kept(&truth, &px, at());
        (keeps, rest / kept(&truth, &one, at()).1)
    })
}

/// Table: texture kept, by number of frames, strength and noise.
#[test]
#[ignore]
fn bench_texture() {
    let out = std::env::var("GRAINEO_FOCUS_OUT").ok();
    let only = std::env::var("GRAINEO_FOCUS_MORE").ok();
    for (more, (noise, gain, read)) in [More::Finer, More::Deeper].into_iter().filter(|m| only.as_ref().is_none_or(|o| *o == format!("{m:?}"))).flat_map(|m| NOISES.map(|n| (m, n))) {
        for n in numbers("FRAMES", &[12, 25, 50, 100]) {
            let mut rows: [Vec<[(f64, f64); 6]>; 2] = Default::default();
            let mut sure = Vec::new();
            for seed in seeds(3) {
                let s = ladder(n, more, gain, read, seed, STRENGTH);
                quiet(|ctl| {
                    let p = plan(&s, &Settings { left_out: Some(Vec::new()), ..Default::default() }, ctl).unwrap();
                    let px = whole(&fuse(&s, &p, Method::Auto, None, ctl).unwrap(), p.area, s.shot.w, s.shot.h);
                    if let (Some(o), 0) = (&out, seed) {
                        save(&format!("{o}/ladder-{more:?}-{noise}-{n}.png"), &px, s.shot.w, s.shot.h);
                    }
                    rows[0].push(climb(&s, &px, p.area));
                    rows[1].push(climb(&s, &best_frames(&s, &p), p.area));
                    // how certain the depth map is, per strip
                    let d = &p.depth;
                    sure.push(std::array::from_fn::<f64, 6, _>(|k| {
                        let v: Vec<f64> = (0..d.w * d.h).filter(|i| (120 * k + 20..120 * k + 100).contains(&(i % d.w * d.cell))).map(|i| d.cells[i].certain as f64).collect();
                        spread(&v).0
                    }));
                });
            }
            for (name, r) in ["auto", "best"].iter().zip(&rows) {
                let text: Vec<String> = (0..6)
                    .map(|k| {
                        let (keeps, rest) = (spread(&r.iter().map(|r| r[k].0).collect::<Vec<_>>()), spread(&r.iter().map(|r| r[k].1).collect::<Vec<_>>()));
                        if k == 5 { format!("empty {:.3}±{:.3}", rest.0, rest.1) } else { format!("{:.3}±{:.3} ({:.2})", keeps.0, keeps.1, rest.0) }
                    })
                    .collect();
                println!("{more:?} {noise:4} {n:3} {name}  {}", text.join("  "));
            }
            println!("{more:?} {noise:4} {n:3} sure  {}", (0..6).map(|k| format!("{:.2}", spread(&sure.iter().map(|s| s[k]).collect::<Vec<_>>()).0)).collect::<Vec<_>>().join("  "));
        }
    }
}

/// Noise alone: the depth map claims nothing anywhere.
#[test]
fn noise_alone_has_no_depth() {
    for (noise, gain, read) in NOISES {
        for n in [12, 60] {
            let s = ladder(n, More::Finer, gain, read, 5, [0.0; 6]);
            let p = quiet(|ctl| plan(&s, &Settings { left_out: Some(Vec::new()), ..Default::default() }, ctl)).unwrap();
            let count = |least: f32| p.depth.cells.iter().filter(|c| c.certain > least).count();
            println!("{noise} {n}: of {} cells {} are more than 0.1 certain, {} more than 0.5", p.depth.cells.len(), count(0.1), count(0.5));
            // the highest of n values of noise grows with n; at 60 frames that is 0.2 % of the cells
            assert!(count(0.1) * 100 < 8 * p.depth.cells.len() && count(0.5) * 200 < p.depth.cells.len(), "{noise} {n}");
        }
    }
}

/// Texture as strong as the noise is kept in a stack of 60 frames as in one of 12. Before the far frames shared their
/// weight, 0.8 and 0.6 of it were left.
#[test]
fn a_long_stack_keeps_faint_texture() {
    let (_, gain, read) = NOISES[1];
    let of = |n| {
        let s = ladder(n, More::Deeper, gain, read, 1, STRENGTH);
        quiet(|ctl| {
            let p = plan(&s, &Settings { left_out: Some(Vec::new()), ..Default::default() }, ctl).unwrap();
            climb(&s, &whole(&fuse(&s, &p, Method::Auto, None, ctl).unwrap(), p.area, 720, 480), p.area).map(|k| k.0)
        })
    };
    let (short, long) = (of(12), of(60));
    println!("12 frames {short:.3?}, 60 frames {long:.3?}");
    assert!(long[2] > 0.88 * short[2] && long[3] > 0.75 * short[3], "{short:?} {long:?}");
}

// ---------------------------------------------------------------- discs as a profile

const DISC: f64 = 40.0;
/// Pixels to either side of the rim the profile covers.
const INSIDE: usize = 24;
const OUTSIDE: usize = 28;

const DISCS: [&str; 5] = ["blown", "bright", "dark", "blown green", "blown red"];

/// A disc in front of a textured ground.
pub(crate) fn disc(name: &str, gain: f64, read: f64, seed: u64) -> Stack {
    let shot = Shot { w: 480, h: 360, n: 16, blur: 1.1, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain, read };
    let (colour, ground) = match name {
        "blown" => ([4.0; 3], [0.05, 0.3]),
        "bright" => ([0.85, 0.85, 0.85], [0.05, 0.3]),
        "dark" => ([0.02; 3], [0.5, 0.85]),
        "blown green" => ([0.3, 1.6, 0.3], [0.05, 0.3]),
        "blown red" => ([3.2, 0.3, 0.2], [0.05, 0.3]),
        other => panic!("no disc {other}"),
    };
    let layers = vec![
        Layer { colour: Box::new(move |x, y| [ground[0] + (ground[1] - ground[0]) * texture(x, y, 7 + 10 * seed); 3]), alpha: Box::new(|_, _| 1.0), depth: Box::new(|_, _| 12.0) },
        Layer { colour: Box::new(move |_, _| colour), alpha: Box::new(|x, y| (DISC - (x - 240.0).hypot(y - 180.0) + 0.5).clamp(0.0, 1.0)), depth: Box::new(|_, _| 4.0) },
    ];
    Stack::new(layers, shot, 201 + seed)
}

/// What the profile over the rim of a disc says, against the truth. Lengths in pixels, light in its root × 1000.
#[derive(Clone, Copy, Debug, Default)]
struct Rim {
    /// largest deviation of the mean brightness 3 pixels and more outside the rim, with its sign, and inside
    outside: f64,
    inside: f64,
    /// steepness of the rim relative to the truth, and how much further out it lies
    steep: f64,
    shift: f64,
    /// turning points of the deviation of more than 8 · 10⁻³ (a ring has two)
    turns: usize,
    /// share of the texture kept 3 … 12 and 12 … 28 pixels outside
    near: f64,
    far: f64,
}

fn rim(truth: &[[f32; 3]], px: &[[f32; 3]], w: usize, h: usize) -> (Rim, Vec<f64>) {
    let (t, p) = (seen(truth), seen(px));
    let from = |i: usize| ((i % w) as f64 - 240.0).hypot((i / w) as f64 - 180.0) - DISC;
    let bins = INSIDE + OUTSIDE;
    let (mut a, mut b, mut n) = (vec![0f64; bins], vec![0f64; bins], vec![0f64; bins]);
    for i in 0..w * h {
        let k = (from(i) + INSIDE as f64).floor();
        if (0.0..bins as f64).contains(&k) {
            let k = k as usize;
            (a[k], b[k], n[k]) = (a[k] + t[i] as f64, b[k] + p[i] as f64, n[k] + 1.0);
        }
    }
    (0..bins).for_each(|k| (a[k], b[k]) = (a[k] / n[k], b[k] / n[k]));
    let off: Vec<f64> = (0..bins).map(|k| 1000.0 * (b[k] - a[k])).collect();
    let most = |r: std::ops::Range<usize>| r.map(|k| off[k]).fold(0.0, |m: f64, v| if v.abs() > m.abs() { v } else { m });
    let steepest = |v: &[f64]| (INSIDE - 5..INSIDE + 5).map(|k| (v[k + 1] - v[k]).abs()).fold(0.0, f64::max);
    // where the profile passes the middle between inside and outside of the truth
    let middle = |v: &[f64]| {
        let (within, beyond) = (a[INSIDE - 6], a[INSIDE + 5]);
        let half = 0.5 * (within + beyond);
        let up = within > beyond;
        (INSIDE - 6..INSIDE + 5).find(|&k| (v[k] > half) == up && (v[k + 1] > half) != up).map_or(f64::NAN, |k| k as f64 + (half - v[k]) / (v[k + 1] - v[k]))
    };
    let mut turns = 0;
    let (mut low, mut high, mut dir) = (off[0], off[0], 0);
    for (k, &v) in off.iter().enumerate().filter(|(k, _)| k.abs_diff(INSIDE) > 2) {
        (low, high) = (low.min(v), high.max(v));
        if k > 0 && dir != 1 && v - low > 8.0 {
            (turns, dir, high) = (turns + (dir != 0) as usize, 1, v);
        } else if k > 0 && dir != -1 && high - v > 8.0 {
            (turns, dir, low) = (turns + (dir != 0) as usize, -1, v);
        }
        if dir == 1 { low = high } else if dir == -1 { high = low }
    }
    let (ft, fp) = (fine(&t, w, h), fine(&p, w, h));
    let texture = |r: std::ops::Range<f64>| kept(&ft, &fp, (0..w * h).filter(|i| r.contains(&from(*i)))).0;
    (Rim { outside: most(INSIDE + 3..bins), inside: most(0..INSIDE - 3), steep: steepest(&b) / steepest(&a), shift: middle(&b) - middle(&a), turns, near: texture(3.0..12.0), far: texture(12.0..OUTSIDE as f64) }, off)
}

/// Which frame decides around the discs: per level its share of the weights, mean over a ring outside the rim.
#[test]
#[ignore]
fn bench_shares() {
    let name = std::env::var("GRAINEO_FOCUS_SCENE").unwrap_or("blown".into());
    let (_, gain, read) = NOISES[0];
    let s = disc(&name, gain, read, 0);
    quiet(|ctl| {
        let p = plan(&s, &Settings::default(), ctl).unwrap();
        let (w, h) = (p.area.w, p.area.h);
        let curve = Curve::of(p.noise);
        let levels = crate::fuse::levels_for(w, h);
        let noise = crate::fuse::noise_gain(&p, curve, levels).unwrap();
        let tight = Prior::new(Plane { w: p.depth.w, h: p.depth.h, v: p.depth.tight.clone() }, p.depth.cell);
        let (lanczos, frames) = (Lanczos::new(), p.used());
        let band = Band { sparing: false, plan: &p, method: Method::Auto, curve, noise: &noise, tight: Some(&tight), lanczos: &lanczos, centre: Centre::of(p.w, p.h), frames: &frames, x0: p.area.x, y0: p.area.y, w, h, keep: 0..h };
        let mut by = Processor::new(&band);
        let mut before: Vec<Plane> = (0..levels).map(|l| by.fuser.weights(l)).collect();
        // per level and ring: the weight of every frame, by the sum of all in the end
        let mut each: Vec<Vec<Vec<f32>>> = vec![Vec::new(); levels];
        for &i in &frames {
            let rgb = frame_rgb(&mut s.load(i).unwrap(), p.wb, false, None, &|| Ok(())).unwrap();
            by.add(i, rgb, &Prior::new(p.prior(i, &Method::Auto), p.depth.cell), ctl).unwrap();
            for l in 0..levels {
                let now = by.fuser.weights(l);
                each[l].push(now.v.iter().zip(&before[l].v).map(|(a, b)| a - b).collect());
                before[l] = now;
            }
        }
        let d = &p.depth;
        for (from, to) in [(-8.0, -3.0), (2.0, 5.0), (5.0, 9.0), (9.0, 14.0), (14.0, 22.0)] {
            let away = |x: f64, y: f64| (x - 240.0).hypot(y - 180.0) - DISC;
            let cells: Vec<_> = (0..d.w * d.h).filter(|i| (from..to).contains(&away(((i % d.w) * d.cell) as f64 + 1.5, ((i / d.w) * d.cell) as f64 + 1.5))).map(|i| d.cells[i]).collect();
            let mean = |f: &dyn Fn(&crate::depth::Peak) -> f32| cells.iter().map(f).sum::<f32>() / cells.len() as f32;
            println!("{from} … {to} px: depth {:.1}, certain {:.2}, lit {:.2}, hides {:.2}, mixed {:.2}", mean(&|c| c.at), mean(&|c| c.certain), mean(&|c| c.lit as u8 as f32), mean(&|c| c.hides as u8 as f32), mean(&|c| c.mixed));
            for l in 0..levels.min(6) {
                let px = (1 << l) as f64;
                let (lw, sums) = (before[l].w, &before[l].v);
                let at: Vec<usize> = (0..sums.len()).filter(|i| (from..to).contains(&away((i % lw) as f64 * px + p.area.x as f64, (i / lw) as f64 * px + p.area.y as f64))).collect();
                if !at.is_empty() {
                    println!("   level {l}: {}", each[l].iter().map(|e| format!("{:.2}", at.iter().map(|&i| e[i] / sums[i]).sum::<f32>() / at.len() as f32)).collect::<Vec<_>>().join(" "));
                }
            }
        }
    });
}

/// A ring that is put in is found, nothing is found on the picture of a camera that is sharp everywhere.
#[test]
fn a_ring_shows_in_the_profile() {
    for name in DISCS {
        let s = disc(name, 0.0004, 1e-6, 1);
        let (w, h, truth) = (s.shot.w, s.shot.h, s.truth());
        let mut px = frame_rgb(&mut s.sharp_frame(), WB, false, None, &|| Ok(())).unwrap();
        let clean = rim(&truth, &px, w, h).0;
        for (i, p) in px.iter_mut().enumerate() {
            if (6.0..8.0).contains(&(((i % w) as f64 - 240.0).hypot((i / w) as f64 - 180.0) - DISC)) {
                *p = p.map(|v| (v.max(0.0).sqrt() - 0.015).max(0.0).powi(2));
            }
        }
        let ring = rim(&truth, &px, w, h).0;
        println!("{name}: {clean:.2?}\n   ring {ring:.2?}");
        assert!(clean.outside.abs() < 6.0 && clean.inside.abs() < 6.0 && clean.turns == 0 && clean.steep > 0.7 && clean.shift.abs() < 0.5, "{name}: {clean:?}");
        assert!(ring.outside < -10.0 && ring.turns >= 1, "{name}: {ring:?}");
    }
}

// ---------------------------------------------------------------- where too much care around highlights does harm

pub(crate) const CROSSES: [&str; 3] = ["things", "wires", "crossing"];

/// `things`: small textured things in front of a large blown area and next to it. `wires`: thin dark lines there.
/// `crossing`: thin bright lines, not blown, that cross at different depths over a dark ground. Second value: is a place
/// one of those things?
pub(crate) fn cross(name: &str, gain: f64, read: f64, seed: u64) -> (Stack, Vec<bool>) {
    let shot = Shot { w: 480, h: 360, n: 16, blur: 1.1, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain, read };
    let one = || -> Box<dyn Fn(f64, f64) -> f64 + Sync> { Box::new(|_, _| 1.0) };
    let mut v = vec![Layer { colour: Box::new(move |x, y| [0.03 + 0.2 * texture(x, y, 7 + 10 * seed); 3]), alpha: one(), depth: Box::new(|_, _| 13.0) }];
    let blown = || Layer { colour: Box::new(|_, _| [4.0; 3]), alpha: Box::new(|x, y| (60.0 - (x - 240.0).abs().max((y - 180.0).abs() - 40.0) + 0.5).clamp(0.0, 1.0)), depth: Box::new(|_, _| 11.0) };
    match name {
        "things" => {
            v.push(blown());
            for k in 0..10 {
                let (cx, cy) = (150.0 + 20.0 * k as f64, 60.0 + 53.0 * (k % 5) as f64);
                v.push(Layer {
                    colour: Box::new(move |x, y| { let t = grain(x, y, 2.5, 70 + k); [0.04 + 0.4 * t, 0.05 + 0.3 * t, 0.03 + 0.1 * t] }),
                    alpha: Box::new(move |x, y| (9.0 - (x - cx).hypot(y - cy) + 0.5).clamp(0.0, 1.0)),
                    depth: Box::new(move |_, _| 2.0 + (k % 4) as f64),
                });
            }
        }
        "wires" => {
            v.push(blown());
            for k in 0..7 {
                v.push(Layer { colour: Box::new(|_, _| [0.02; 3]), alpha: Box::new(move |x, y| line(x, y, 240.0, 60.0 + 40.0 * k as f64, 0.1 * k as f64 - 0.3, 0.8)), depth: Box::new(move |_, _| 3.0 + (k % 3) as f64) });
            }
        }
        "crossing" => {
            for k in 0..12 {
                let (at, turn) = (if k % 2 == 0 { 0.5 } else { 2.3 }, 0.06 * k as f64);
                v.push(Layer { colour: Box::new(|_, _| [0.8, 0.8, 0.75]), alpha: Box::new(move |x, y| line(x, y, 40.0 + 36.0 * k as f64, 180.0, at + turn, 0.8)), depth: Box::new(move |_, _| 1.0 + (5 * k % 11) as f64) });
            }
        }
        other => panic!("no scene {other}"),
    }
    let from = if name == "crossing" { 1 } else { 2 };
    let there = (0..shot.w * shot.h).map(|i| v[from..].iter().any(|l| (l.alpha)((i % shot.w) as f64, (i / shot.w) as f64) > 0.2)).collect();
    (Stack::new(v, shot, 301 + seed), there)
}

/// Fine structure kept on the things (with the pixel around them) and next to them, and the error there.
fn harm(s: &Stack, there: &[bool], px: &[[f32; 3]], area: raw::Region) -> [f64; 3] {
    let (w, h) = (s.shot.w, s.shot.h);
    let (t, p) = (seen(&s.truth()), seen(px));
    let (ft, fp) = (fine(&t, w, h), fine(&p, w, h));
    let mask: Vec<f32> = there.iter().map(|v| *v as u8 as f32).collect();
    let (on, near) = (max_filter(&mask, w, h, 1), max_filter(&mask, w, h, 12));
    let inside = |i: &usize| (area.x + 16..area.x + area.w - 16).contains(&(i % w)) && (area.y + 16..area.y + area.h - 16).contains(&(i / w));
    let all: Vec<usize> = (0..w * h).filter(inside).filter(|i| on[*i] > 0.0).collect();
    let error = all.iter().map(|&i| (t[i] - p[i]).powi(2) as f64).sum::<f64>() / all.len() as f64;
    [kept(&ft, &fp, all.iter().copied()).0, kept(&ft, &fp, (0..w * h).filter(inside).filter(|i| on[*i] == 0.0 && near[*i] > 0.0)).0, 1000.0 * error.sqrt()]
}

/// Tables: the rim of the discs, and the scenes in which too much care does harm.
#[test]
#[ignore]
fn bench_highlights() {
    let out = std::env::var("GRAINEO_FOCUS_OUT").ok();
    for (noise, gain, read) in NOISES {
        for name in DISCS.into_iter().filter(|n| wanted(n)) {
            let (mut rims, mut bests, mut profiles) = (Vec::new(), Vec::new(), Vec::new());
            for seed in seeds(3) {
                let s = disc(name, gain, read, seed);
                quiet(|ctl| {
                    let p = plan(&s, &Settings::default(), ctl).unwrap();
                    let px = whole(&fuse(&s, &p, Method::Auto, None, ctl).unwrap(), p.area, s.shot.w, s.shot.h);
                    if let (Some(o), 0) = (&out, seed) {
                        save(&format!("{o}/disc-{}-{noise}.png", name.replace(' ', "-")), &px, s.shot.w, s.shot.h);
                    }
                    let (r, off) = rim(&s.truth(), &px, s.shot.w, s.shot.h);
                    rims.push(r);
                    profiles.push(off);
                    bests.push(rim(&s.truth(), &best_frames(&s, &p), s.shot.w, s.shot.h).0);
                });
            }
            for (tag, v) in [("auto", &rims), ("best", &bests)] {
                let of = |f: &dyn Fn(&Rim) -> f64| { let (m, d) = spread(&v.iter().map(f).collect::<Vec<_>>()); format!("{m:.2}±{d:.2}") };
                println!("{noise:4} {name:11} {tag}  outside {}  inside {}  steep {}  shift {}  turns {}  texture near {} far {}", of(&|r| r.outside), of(&|r| r.inside), of(&|r| r.steep), of(&|r| r.shift), of(&|r| r.turns as f64), of(&|r| r.near), of(&|r| r.far));
            }
            println!("      profile {}", (0..profiles[0].len()).map(|k| format!("{:.0}", spread(&profiles.iter().map(|p| p[k]).collect::<Vec<_>>()).0)).collect::<Vec<_>>().join(" "));
        }
        for name in CROSSES.into_iter().filter(|n| wanted(n)) {
            let mut rows: [Vec<[f64; 3]>; 2] = Default::default();
            for seed in seeds(3) {
                let (s, there) = cross(name, gain, read, seed);
                quiet(|ctl| {
                    let p = plan(&s, &Settings::default(), ctl).unwrap();
                    let px = whole(&fuse(&s, &p, Method::Auto, None, ctl).unwrap(), p.area, s.shot.w, s.shot.h);
                    if let (Some(o), 0) = (&out, seed) {
                        save(&format!("{o}/cross-{name}-{noise}.png"), &px, s.shot.w, s.shot.h);
                    }
                    rows[0].push(harm(&s, &there, &px, p.area));
                    rows[1].push(harm(&s, &there, &best_frames(&s, &p), p.area));
                });
            }
            for (tag, v) in ["auto", "best"].iter().zip(&rows) {
                let of = |k: usize| { let (m, d) = spread(&v.iter().map(|r| r[k]).collect::<Vec<_>>()); format!("{m:.3}±{d:.3}") };
                println!("{noise:4} {name:11} {tag}  kept on {}  next to {}  error {}", of(0), of(1), of(2));
            }
        }
    }
}

/// Table: the scenes of `tests::measure` over several seeds; the scatter says which change counts.
#[test]
#[ignore]
fn bench_scenes() {
    for n in numbers("FRAMES", &[16]) {
        for (noise, gain, read) in NOISES {
            for name in crate::synth::SCENES.iter().filter(|n| wanted(n)) {
                let mut v = Vec::new();
                for seed in seeds(5) {
                    // the blur over the whole depth stays, however many frames there are, or that of a step
                    let k = if std::env::var("GRAINEO_FOCUS_MORE").is_ok_and(|m| m == "Deeper") { 1.0 } else { 15.0 / (n - 1) as f64 };
                    let sh = Shot { w: 720, h: 480, n, blur: k * crate::synth::blur(name), breathing: 0.0025 * k, radial: 0.0004 * k, shake: 0.5 * k.sqrt(), drift: 0.02, gain, read };
                    let s = Stack::new(crate::synth::scene(name, &sh), sh, 7 + 2 * seed);
                    quiet(|ctl| {
                        let p = crate::tests::plan(&s, &Settings::default(), None, ctl).unwrap();
                        v.push(crate::synth::score(&s, &whole(&fuse(&s, &p, Method::Auto, None, ctl).unwrap(), p.area, sh.w, sh.h), p.area));
                    });
                }
                let of = |f: &dyn Fn(&crate::synth::Score) -> f64, d: usize| { let (m, s) = spread(&v.iter().map(f).collect::<Vec<_>>()); format!("{m:.d$}±{s:.d$}") };
                println!("   {name} by seed: psnr {:.2?} glare {:.1?}", v.iter().map(|s| s.psnr).collect::<Vec<_>>(), v.iter().map(|s| s.glare).collect::<Vec<_>>());
                println!("{n:3} {noise:4} {name:8} psnr {}  de00 {}  halo {}  noise {}  glare {}  seam {}", of(&|s| s.psnr, 2), of(&|s| s.de00, 2), of(&|s| s.halo, 1), of(&|s| s.noise, 2), of(&|s| s.glare, 1), of(&|s| s.seam, 3));
            }
        }
    }
}
