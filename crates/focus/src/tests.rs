//! Synthetic stacks with known truth: alignment, depth, and the merge against the best single frame and the two plain
//! methods.

use super::*;
use crate::memory::Cut;
use crate::synth::{scene, score, Rng, Score, Shot, Stack};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn shot(n: usize) -> Shot {
    Shot { w: 720, h: 480, n, blur: 1.1, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain: 0.0004, read: 1e-6 }
}

/// The first pass by the reference, like the second in [`on_processor`]; `card_tests` compare the card with it.
pub(crate) fn plan(source: &dyn Source, settings: &Settings, preview: Option<&(dyn Fn(Merged) + Sync)>, ctl: &Control) -> Result<Plan, Error> {
    plan::plan_with(source, settings, preview, ctl, &mut compare::Comparer::processor())
}

/// The second pass as in the app, while no test of `card_tests` makes the card fail.
pub(crate) fn fuse(source: &dyn Source, p: &Plan, m: Method, demosaic: Option<&merge_core::render::DemosaicHook>, ctl: &Control) -> Result<Merged, Error> {
    let _shared = card_tests::CARD.read().unwrap_or_else(|e| e.into_inner());
    fuse::fuse(source, p, m, demosaic, ctl)
}

/// The reference, in `bands` bands.
fn on_processor(s: &Stack, p: &Plan, m: Method, bands: impl Into<Cut>, ctl: &Control) -> Result<Merged, Error> {
    fuse::fuse_with(s, p, m, None, ctl, bands, &mut card::Card::none())
}

pub(crate) fn quiet<T>(f: impl FnOnce(&Control) -> T) -> T {
    let cancel = AtomicBool::new(false);
    f(&Control { cancel: &cancel, progress: &|_| {} })
}

pub(crate) fn whole(m: &Merged, area: raw::Region, w: usize, h: usize) -> Vec<[f32; 3]> {
    let mut o = vec![[0f32; 3]; w * h];
    for y in 0..area.h {
        o[(area.y + y) * w + area.x..][..area.w].copy_from_slice(&m.px[y * area.w..][..area.w]);
    }
    o
}

pub(crate) fn save(path: &str, px: &[[f32; 3]], w: usize, h: usize) {
    let v: Vec<u8> = px.iter().flat_map(|p| p.map(|v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8)).collect();
    image::save_buffer(path, &v, w as u32, h as u32, image::ExtendedColorType::Rgb8).unwrap();
}

/// Largest error of the motion over the picture, per frame (pixels).
pub(crate) fn alignment_error(s: &Stack, p: &Plan) -> Vec<f64> {
    let (w, h) = (s.shot.w as f64, s.shot.h as f64);
    let c = merge_core::align::Centre::of(s.shot.w, s.shot.h);
    (0..s.shot.n)
        .map(|i| {
            let mut e = 0f64;
            for (x, y) in [(0.1, 0.1), (0.9, 0.1), (0.1, 0.9), (0.9, 0.9), (0.5, 0.5), (0.5, 0.1), (0.1, 0.5)] {
                let (a, b) = (s.motion[i].at(x * w, y * h, &c), p.motion[i].at(x * w, y * h, &c));
                e = e.max((a.0 - b.0).hypot(a.1 - b.1));
            }
            e
        })
        .collect()
}

/// Error of the depth in frames over the cells that claim to be certain: median, 95th percentile; and their share.
fn depth_error(s: &Stack, p: &Plan) -> (f32, f32, f32) {
    let d = s.depth();
    let mut e = Vec::new();
    let mut n = 0;
    for (i, c) in p.depth.cells.iter().enumerate() {
        let (x, y) = ((i % p.depth.w) * p.depth.cell + p.depth.cell / 2, (i / p.depth.w) * p.depth.cell + p.depth.cell / 2);
        if x < 40 || y < 40 || x + 40 > p.w || y + 40 > p.h {
            continue;
        }
        n += 1;
        if c.certain > 0.5 {
            e.push((c.at - d[y * p.w + x].min((s.shot.n - 1) as f32)).abs());
        }
    }
    e.sort_by(f32::total_cmp);
    let at = |q: f32| e.get(((e.len() as f32 * q) as usize).min(e.len().saturating_sub(1))).copied().unwrap_or(0.0);
    (at(0.5), at(0.95), e.len() as f32 / n as f32)
}

struct Compared {
    plan: Plan,
    single: Score,
    pyramid: Score,
    depth: Score,
    auto: Score,
    best: Score,
}

fn compare(name: &str, s: &Stack, out: Option<&str>) -> Compared {
    quiet(|ctl| {
        let plan = plan(s, &Settings::default(), None, ctl).unwrap();
        let (w, h) = (s.shot.w, s.shot.h);
        let run = |m: Method, tag: &str| {
            let r = fuse(s, &plan, m, None, ctl).unwrap();
            let px = whole(&r, plan.area, w, h);
            if let Some(o) = out {
                save(&format!("{o}/{name}-{tag}.png"), &px, w, h);
                // where it differs from the sharp scene (ten times)
                let off: Vec<[f32; 3]> = px.iter().zip(&s.truth()).map(|(a, b)| std::array::from_fn(|c| (10.0 * (a[c].clamp(0.0, 1.0).sqrt() - b[c].min(1.0).sqrt()).abs()).powi(2))).collect();
                save(&format!("{o}/{name}-{tag}-error.png"), &off, w, h);
            }
            score(s, &px, plan.area)
        };
        let single = (0..s.shot.n).step_by((s.shot.n / 3).max(1)).map(|i| run(Method::Only(i), "single")).fold(Score::default(), |b, c| if c.psnr > b.psnr { c } else { b });
        let (pyramid, depth, auto) = (run(Method::Sharpest, "pyramid"), run(Method::Depth, "depth"), run(Method::Auto, "auto"));
        let mut f = s.sharp_frame();
        let sharp = merge_core::render::frame_rgb(&mut f, synth::WB, false, None, &|| Ok(())).unwrap();
        if let Some(o) = out {
            save(&format!("{o}/{name}-sharp.png"), &sharp, w, h);
            let map = |f: &dyn Fn(&depth::Peak) -> f32| -> Vec<[f32; 3]> { plan.depth.cells.iter().map(|c| [f(c); 3]).collect() };
            save(&format!("{o}/{name}-map.png"), &map(&|c| c.at / s.shot.n as f32), plan.depth.w, plan.depth.h);
            save(&format!("{o}/{name}-certain.png"), &map(&|c| c.certain), plan.depth.w, plan.depth.h);
        }
        let best = score(s, &sharp, plan.area);
        Compared { plan, single, pyramid, depth, auto, best }
    })
}

/// Table over all scenes; `GRAINEO_FOCUS_OUT=<folder>` keeps the pictures.
#[test]
#[ignore]
fn measure() {
    let out = std::env::var("GRAINEO_FOCUS_OUT").ok();
    let only = std::env::var("GRAINEO_FOCUS_SCENE").ok();
    for (noise, gain, read) in [("low", 0.0002, 5e-7), ("high", 0.003, 2e-5)] {
        for name in synth::SCENES.iter().filter(|n| only.as_deref().is_none_or(|o| o == **n)) {
            let sh = Shot { gain, read, blur: synth::blur(name), ..shot(16) };
            let s = Stack::new(scene(name, &sh), sh, 7);
            let r = compare(&format!("{name}-{noise}"), &s, out.as_deref());
            let e = alignment_error(&s, &r.plan);
            let d = depth_error(&s, &r.plan);
            println!("{name} {noise}: align {:.1?}", e);
            println!("   max {:.2} px, depth median {:.2} p95 {:.2} certain {:.2}, breathing {:.3}, out {:?}, {:?}", e.iter().fold(0f64, |a, b| a.max(*b)), d.0, d.1, d.2, r.plan.report.breathing, r.plan.report.left_out, r.plan.report.warnings);
            for (t, v) in [("single", r.single), ("pyramid", r.pyramid), ("depth", r.depth), ("AUTO", r.auto), ("(sharp)", r.best)] {
                println!("   {t:8} psnr {:6.2}  de00 {:5.2}  halo {:6.1}  noise {:4.2}  glare {:6.1}  seam {:5.3}", v.psnr, v.de00, v.halo, v.noise, v.glare, v.seam);
            }
        }
    }
}

/// A long stack: field of view and distortion follow the focus in a curve, the stand gives way a little.
fn long(name: &str, n: usize, gain: f64, read: f64) -> Stack {
    let sh = Shot { blur: 24.0 / n as f64, breathing: 0.0, radial: 0.0, shake: 0.08, drift: 0.005, gain, read, ..shot(n) };
    let mut s = Stack::new(scene(name, &sh), sh, 7);
    for (i, m) in s.motion.iter_mut().enumerate() {
        let t = (i as f64 - s.reference as f64) / n as f64;
        let scale = -0.14 * (t + 0.3 * t * t);
        (m.a[0], m.a[4], m.k) = (scale, scale, 0.004 * (t - 1.2 * t * t));
    }
    s
}

/// What happens during a long stack: twice other light, a knock against the stand.
fn trouble(s: &mut Stack) {
    let n = s.shot.n as f64;
    s.lamp = vec![0.0; s.shot.n];
    for i in 0..s.shot.n {
        let t = i as f64 / n;
        if (0.53..0.56).contains(&t) || (0.21..0.23).contains(&t) {
            (s.lamp[i], s.exposure[i]) = (0.1, 1.08 * s.exposure[i]);
        } else if (0.84..0.89).contains(&t) {
            (s.lamp[i], s.exposure[i]) = (0.2, 1.22 * s.exposure[i]);
        }
    }
    s.knock((0.7 * n) as usize, 7.0, -4.0, 0.25);
}

/// Lines in one direction mislead every single step a little; over the stack that came to more than 20 px.
#[test]
fn long_stacks_do_not_drift() {
    let mut s = long("bristles", 40, 0.0002, 5e-7);
    trouble(&mut s);
    let p = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap();
    let e = alignment_error(&s, &p).iter().fold(0f64, |a, b| a.max(*b));
    println!("largest error {e:.2} px, {:?}", p.report.warnings);
    assert!(e < 3.0, "{e:.2} px");
}

/// Breathing, distortion and shake are found whatever the shape of the stored picture: wide, tall, square.
#[test]
fn frames_of_every_shape_lie_where_they_belong() {
    let mut worst = 0f64;
    for (w, h) in [(720, 480), (480, 720), (600, 600), (304, 1600)] {
        for name in ["steps", "relief"] {
            let sh = Shot { w, h, ..shot(8) };
            let s = Stack::new(scene(name, &sh), sh, 7);
            let p = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap();
            let e = alignment_error(&s, &p).iter().fold(0f64, |a, b| a.max(*b));
            println!("{w} x {h} {name}: {e:.3} px, {:?}", p.report.warnings);
            worst = worst.max(e);
        }
    }
    assert!(worst < 0.2, "{worst:.2} px");
}

/// Alignment of long stacks: `GRAINEO_FOCUS_SCENE`, `GRAINEO_FOCUS_FRAMES`.
#[test]
#[ignore]
fn measure_long() {
    let only = std::env::var("GRAINEO_FOCUS_SCENE").ok();
    let frames = std::env::var("GRAINEO_FOCUS_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(50);
    for name in synth::SCENES.iter().filter(|n| only.as_deref().is_none_or(|o| o.split(',').any(|o| o == **n))) {
        for (noise, gain, read) in [("low", 0.0002, 5e-7), ("high", 0.003, 2e-5)] {
            let mut s = long(name, frames, gain, read);
            for kind in ["calm", "trouble"] {
                if kind == "trouble" {
                    trouble(&mut s);
                    s.forget();
                }
                let t = std::time::Instant::now();
                let p = quiet(|ctl| crate::plan(&s, &Settings::default(), None, ctl)).unwrap();
                let e = alignment_error(&s, &p);
                let mut v = e.clone();
                v.sort_by(f64::total_cmp);
                println!("{name} {noise} {kind}: median {:.2} p90 {:.2} max {:.2} px, {:.0} s, {:?}", v[v.len() / 2], v[v.len() * 9 / 10], v[v.len() - 1], t.elapsed().as_secs_f64(), p.report.warnings);
                println!("   {:.1?}", e.iter().step_by(frames / 20).collect::<Vec<_>>());
                let k = |m: &[geometry::Breathing]| m.iter().step_by(frames / 10).map(|m| (1e4 * m.k).round()).collect::<Vec<_>>();
                println!("   radial x 1e4 {:?} of {:?}", k(&p.motion), k(&s.motion));
            }
        }
    }
}

fn small(n: usize) -> Shot {
    Shot { w: 480, h: 320, n, blur: 1.1, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain: 0.0004, read: 1e-6 }
}

/// The stack is clearly better than its best frame and not worse than the better one of the two plain methods.
fn holds(name: &str, slack: f64) {
    let sh = small(12);
    let s = Stack::new(scene(name, &sh), sh, 7);
    let r = compare(name, &s, std::env::var("GRAINEO_FOCUS_OUT").ok().as_deref());
    println!("{name}: {:?}", r.plan.report.warnings);
    let e = alignment_error(&s, &r.plan).iter().fold(0f64, |a, b| a.max(*b));
    let plain = r.pyramid.psnr.max(r.depth.psnr);
    println!("{name}: single {:.2} pyramid {:.2} depth {:.2} auto {:.2}, align {e:.2} px", r.single.psnr, r.pyramid.psnr, r.depth.psnr, r.auto.psnr);
    assert!(r.auto.psnr > r.single.psnr + 2.0, "{name}: no gain over a single frame");
    assert!(r.auto.psnr > plain - slack, "{name}: {:.2} < {plain:.2}", r.auto.psnr);
    assert!(r.auto.halo <= 1.05 * r.pyramid.halo.min(r.depth.halo), "{name}: halo {:.1}", r.auto.halo);
}

#[test]
fn slope_is_sharp_throughout() {
    holds("slope", 0.1);
}

#[test]
fn bristles_keep_their_ground() {
    holds("bristles", 0.3);
}

#[test]
fn steps_have_no_halos() {
    holds("steps", 0.2);
}

#[test]
fn smooth_areas_stay_smooth() {
    holds("smooth", 0.1);
}

#[test]
fn glints_do_not_spill() {
    // (the plain method by depth gains more from a better alignment here)
    holds("glint", 0.4);
}

/// The sand behind a leaf is sharper through its blur than the leaf's own structure: it must not show through, nor may
/// the growing blur pass for movement.
#[test]
fn a_near_leaf_hides_the_ground() {
    let sh = Shot { blur: synth::blur("leaf"), ..small(12) };
    let s = Stack::new(scene("leaf", &sh), sh, 7);
    quiet(|ctl| {
        let p = plan(&s, &Settings::default(), None, ctl).unwrap();
        let (depth, truth) = (s.depth(), s.truth());
        let near = |i: usize| depth[i] < 0.3 * (sh.n - 1) as f32;
        let error = |m: Method| {
            let px = whole(&fuse(&s, &p, m, None, ctl).unwrap(), p.area, sh.w, sh.h);
            let mut sum = (0f64, 0usize);
            for y in p.area.y + 8..p.area.y + p.area.h - 8 {
                for i in (y * sh.w + p.area.x + 8..y * sh.w + p.area.x + p.area.w - 8).filter(|i| near(*i)) {
                    sum = (sum.0 + (0..3).map(|c| (px[i][c].clamp(0.0, 1.0).sqrt() - truth[i][c].clamp(0.0, 1.0).sqrt()).powi(2) as f64).sum::<f64>() / 3.0, sum.1 + 1);
                }
            }
            -10.0 * (sum.0 / sum.1 as f64).log10()
        };
        let (front, plain, auto) = (error(Method::Only(1)), error(Method::Sharpest), error(Method::Auto));
        println!("on the leaf: frame 1 {front:.2} dB, pyramid {plain:.2}, auto {auto:.2}; {} groups moved", p.moved.groups);
        assert!(auto > plain + 1.5 && auto > front - 1.5, "{auto:.2} dB");
        assert_eq!(p.moved.groups, 0);
    });
}

/// A stack from last to first.
struct Backwards<'a> {
    of: &'a Stack,
    /// do the files tell the distances?
    told: bool,
}

impl Source for Backwards<'_> {
    fn len(&self) -> usize {
        self.of.len()
    }
    fn load(&self, i: usize) -> Result<merge_core::frames::Frame, Error> {
        self.of.load(self.len() - 1 - i)
    }
    fn distance(&self, i: usize) -> Option<f32> {
        self.told.then(|| 1.0 - 0.05 * i as f32)
    }
}

/// Taken from far to near a stack gives the picture it gives from near to far, if the files tell which end is near.
#[test]
fn far_to_near_gives_the_same_picture() {
    for name in ["leaf", "slope", "bristles"] {
        let sh = Shot { blur: synth::blur(name), ..small(13) };
        let s = Stack::new(scene(name, &sh), sh, 7);
        quiet(|ctl| {
            let run = |source: &dyn Source, far_first: Option<bool>| {
                let p = plan(source, &Settings { left_out: Some(Vec::new()), far_first, ..Default::default() }, None, ctl).unwrap();
                let hidden = p.depth.cells.iter().filter(|c| c.hides).count();
                (hidden, p.moved.groups, p.area, fuse::fuse_with(source, &p, Method::Auto, None, ctl, 1, &mut card::Card::none()).unwrap())
            };
            let forwards = run(&s, None);
            let off = |r: &(usize, usize, raw::Region, Merged)| {
                let (a, b) = (whole(&forwards.3, forwards.2, sh.w, sh.h), whole(&r.3, r.2, sh.w, sh.h));
                let area = forwards.2;
                let inner = (area.y + 8..area.y + area.h - 8).flat_map(|y| (area.x + 8..area.x + area.w - 8).map(move |x| y * sh.w + x));
                let d: Vec<f64> = inner.map(|i| (0..3).map(|c| (a[i][c].max(0.0).sqrt() - b[i][c].max(0.0).sqrt()).powi(2) as f64).sum::<f64>() / 3.0).collect();
                -10.0 * (d.iter().sum::<f64>() / d.len() as f64).max(1e-12).log10()
            };
            let (told, untold) = (run(&Backwards { of: &s, told: true }, None), run(&Backwards { of: &s, told: false }, None));
            println!("{name}: hidden cells {} forwards, {} backwards, {} not told; moved {} {} {}; unlike forwards {:.1} dB, not told {:.1} dB", forwards.0, told.0, untold.0, forwards.1, told.1, untold.1, off(&told), off(&untold));
            // (of two frames equally sharp the first is taken, which is another one backwards)
            assert!(told.0.abs_diff(forwards.0) * 500 <= sh.w / 4 * sh.h / 4, "{name}");
            assert_eq!(told.1, forwards.1, "{name}");
            assert!(off(&told) > 45.0, "{name}: {:.1} dB", off(&told));
            let set = run(&Backwards { of: &s, told: false }, Some(true));
            assert!(set.0 == told.0 && set.3.px == told.3.px, "{name}: said by hand it is the same as told by the files");
        });
    }
}

#[test]
fn the_near_end_comes_from_the_distances_only() {
    assert_eq!(near_first(Some(0.265), Some(0.325)), Some(true), "forwards");
    assert_eq!(near_first(Some(1000.0), Some(0.4)), Some(false), "backwards, from infinity");
    assert_eq!(near_first(Some(0.375), Some(0.375)), None, "the camera wrote the same everywhere");
    assert_eq!(near_first(Some(0.30), Some(0.31)), None, "rounded");
    assert_eq!(near_first(None, Some(0.3)), None);
    assert_eq!(near_first(None, None), None);
    assert_eq!(near_first(Some(0.0), Some(0.3)), None);
}

/// Bands of rows (little memory) give the same picture as one piece.
#[test]
fn bands_do_not_show() {
    let sh = small(5);
    let s = Stack::new(scene("steps", &sh), sh, 3);
    quiet(|ctl| {
        let p = plan(&s, &Settings::default(), None, ctl).unwrap();
        let whole = on_processor(&s, &p, Method::Auto, 1, ctl).unwrap();
        let parts = on_processor(&s, &p, Method::Auto, 3, ctl).unwrap();
        let d = whole.px.iter().zip(&parts.px).flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs())).fold(0f32, f32::max);
        println!("largest difference {d}");
        assert!(d < 2e-3, "{d}");
        // and with no frame read ahead and every picture given back
        let sparing = on_processor(&s, &p, Method::Auto, Cut { parts: 3, ahead: false }, ctl).unwrap();
        assert!(sparing.px == parts.px);
    });
}

/// Every k-th frame of a stack: from the step at which places lie between two frames unsharp in both, a frame is
/// reported missing; a complete stack never is.
#[test]
fn missing_frames_are_noticed() {
    let step = |k: usize, name: &str| {
        let n = 24 / k;
        let sh = Shot { blur: 0.8 * k as f64, breathing: 0.001 * k as f64, ..small(n) };
        let s = Stack::new(scene(name, &sh), sh, 5);
        let p = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap();
        let mut half: Vec<f32> = p.depth.cells.iter().filter(|c| c.certain > 0.5 && (0.25..=0.75).contains(&c.at.fract())).map(|c| c.half).collect();
        half.sort_by(f32::total_cmp);
        let at = |q: f32| half.get((half.len() as f32 * q) as usize).copied().unwrap_or(0.0);
        println!("{name}: every {k}. frame, blur next door {:.1} px: {} gaps; loss half way {:.2} {:.2} {:.2} of {}", 0.8 * k as f64, p.gaps.len(), at(0.1), at(0.5), at(0.9), half.len());
        p.gaps.len()
    };
    for name in ["slope", "relief"] {
        let gaps = [1, 2, 3, 4, 6].map(|k| step(k, name));
        assert_eq!(gaps[..2], [0, 0], "{name}");
        assert!(gaps[4] > 0, "{name}");
    }
}

/// Only the frames with something sharp count; the empty ones at the ends are proposed for leaving out.
#[test]
fn empty_ends_are_left_out() {
    let sh = small(16);
    let mut layers = scene("slope", &Shot { n: 7, ..sh });
    let inner = std::mem::replace(&mut layers[0].depth, Box::new(|_, _| 0.0));
    layers[0].depth = Box::new(move |x, y| 5.0 + inner(x, y));
    let s = Stack::new(layers, sh, 9);
    quiet(|ctl| {
        let p = plan(&s, &Settings::default(), None, ctl).unwrap();
        println!("{:?} {:?}", p.report.empty, p.report.share);
        assert!(p.report.empty.contains(&0) && p.report.empty.contains(&15) && !(5..=11).any(|i| p.report.empty.contains(&i)));
        assert_eq!(p.report.left_out, p.report.empty);
        // the user's choice counts
        let all = plan(&s, &Settings { left_out: Some(Vec::new()), ..Default::default() }, None, ctl).unwrap();
        assert!(all.report.left_out.is_empty() && !all.report.empty.is_empty());
    });
}

/// Something wanders through the picture: it is taken from one frame, not as a chain of ghosts.
#[test]
fn movement_comes_from_one_frame() {
    let sh = small(8);
    let mut s = Stack::new(scene("slope", &sh), sh, 11);
    s.wanderer = Some((0..8).map(|i| (130.0 + 28.0 * i as f64, 160.0, 20.0)).collect());
    quiet(|ctl| {
        let p = plan(&s, &Settings::default(), None, ctl).unwrap();
        assert!(p.report.warnings.iter().any(|w| matches!(w, Warning::Movement { .. })), "{:?}", p.report.warnings);
        let area = |m: Method| {
            let r = fuse(&s, &p, m, None, ctl).unwrap();
            if let Ok(o) = std::env::var("GRAINEO_FOCUS_OUT") {
                save(&format!("{o}/wander-{m:?}.png"), &r.px, r.w, r.h);
            }
            // the disc is red, nothing else in the scene is
            r.px.iter().filter(|c| c[0] > 2.0 * c[1]).count() as f64 / (std::f64::consts::PI * 400.0)
        };
        let (plain, auto) = (area(Method::Sharpest), area(Method::Auto));
        println!("{:?} groups, taken from {:?}", p.moved.groups, p.moved_from);
        println!("discs in the picture: pyramid {plain:.2}, auto {auto:.2}");
        assert!(auto < 1.3, "{auto}");
    });
}

/// Cropped to what every frame shows, or the whole picture of the reference.
#[test]
fn border_crop_and_fill() {
    let sh = Shot { breathing: 0.04, ..small(6) };
    let s = Stack::new(scene("slope", &sh), sh, 13);
    quiet(|ctl| {
        let early = std::sync::Mutex::new(None);
        let crop = plan(&s, &Settings::default(), Some(&|m| *early.lock().unwrap() = Some(m)), ctl).unwrap();
        let fill = plan(&s, &Settings { border: Border::Fill, ..Default::default() }, None, ctl).unwrap();
        assert!(fill.report.part().is_none());
        let (whole, r) = crop.report.part().unwrap();
        assert_eq!(whole, [464, 304]);
        assert!(r.w < 464 && r.h < 304 && r.w > 380 && r.h > 250, "{r:?}");
        // the early preview shows the same part (else the photo jumps when the result arrives)
        let early = early.into_inner().unwrap().unwrap();
        let by = r.w as f32 / early.w as f32;
        assert!((by - by.round()).abs() < 0.03 && (r.h as f32 / early.h as f32 - by).abs() < 0.05, "{} x {} of {r:?}", early.w, early.h);
        let m = fuse(&s, &fill, Method::Auto, None, ctl).unwrap();
        assert_eq!((m.w, m.h), (464, 304));
        assert!(m.px.iter().all(|p| p.iter().all(|v| v.is_finite())));
    });
}

#[test]
fn cancel_and_limits() {
    let sh = small(3);
    let s = Stack::new(scene("slope", &sh), sh, 1);
    let cancel = AtomicBool::new(true);
    let ctl = Control { cancel: &cancel, progress: &|_| {} };
    assert!(matches!(plan(&s, &Settings::default(), None, &ctl), Err(Error::Cancelled)));
    let one = Stack::new(scene("slope", &small(1)), small(1), 1);
    assert!(matches!(quiet(|c| plan(&one, &Settings::default(), None, c)), Err(Error::TooFewFrames { .. })));
}

/// Cancelled while a file is read, in either pass: no other file is read, nothing is merged.
#[test]
fn a_cancelled_stack_reads_no_other_file() {
    struct Ends<'a>(&'a Stack, usize, AtomicUsize, &'a AtomicBool);
    impl Source for Ends<'_> {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn load(&self, i: usize) -> Result<merge_core::frames::Frame, Error> {
            if self.2.fetch_add(1, Ordering::SeqCst) + 1 == self.1 {
                self.3.store(true, Ordering::SeqCst);
            }
            self.0.load(i)
        }
    }
    let sh = small(6);
    let s = Stack::new(scene("slope", &sh), sh, 1);
    for at in 1..=2 * sh.n {
        let cancel = AtomicBool::new(false);
        let ctl = Control { cancel: &cancel, progress: &|_| {} };
        let source = Ends(&s, at, AtomicUsize::new(0), &cancel);
        let settings = Settings { left_out: Some(Vec::new()), ..Default::default() };
        let r = plan(&source, &settings, Some(&|_| {}), &ctl).and_then(|p| fuse::fuse_with(&source, &p, Method::Auto, None, &ctl, 1, &mut card::Card::none()));
        assert!(matches!(r, Err(Error::Cancelled)), "file {at}");
        assert_eq!(source.2.into_inner(), at);
    }
}

/// Blown highlights keep no bright ring from the frames in which they are out of focus, and what is hardly blown is not
/// taken for one.
#[test]
fn blown_highlights_keep_no_ring() {
    let sh = shot(16);
    let r = compare("glint", &Stack::new(scene("glint", &sh), sh, 7), None);
    println!("glint: glare {:.1}, without the depth of the highlights {:.1}", r.auto.glare, r.pyramid.glare);
    assert!(r.auto.glare < 0.6 * r.pyramid.glare && r.auto.psnr > r.pyramid.psnr + 1.0);
}

/// Defects of the sensor stay in place while the picture grows: they are found, all of them and nothing else, and leave
/// no trail.
#[test]
fn defects_leave_no_trail() {
    for (name, gain, read) in [("slope", 0.0002, 5e-7), ("slope", 0.003, 2e-5), ("glint", 0.0002, 5e-7), ("bristles", 0.0002, 5e-7)] {
        let sh = Shot { gain, read, ..small(12) };
        let mut s = Stack::new(scene(name, &sh), sh, 17);
        let mut sites: Vec<(usize, f32)> = (0..12).map(|k| ((40 + 21 * k) * sh.w + 50 + 33 * k + k % 2, if k % 4 == 0 { 0.9 } else { 0.45 })).collect();
        quiet(|ctl| {
            let clean = plan(&s, &Settings::default(), None, ctl).unwrap();
            assert!(clean.defects.is_empty(), "{name}: {} found, none there", clean.defects.len());
            let without = fuse(&s, &clean, Method::Auto, None, ctl).unwrap();
            s.defects = std::mem::take(&mut sites);
            s.forget();
            let p = plan(&s, &Settings::default(), None, ctl).unwrap();
            let found = s.defects.iter().filter(|d| p.defects.contains(&(d.0 as u32))).count();
            println!("{name}: {found} of {} defects found, {} in all, area {:?} {:?}", s.defects.len(), p.defects.len(), p.area, clean.area);
            assert!(found + 1 >= s.defects.len() && p.defects.len() <= s.defects.len());
            let far = |p: &Plan| {
                let r = fuse(&s, p, Method::Auto, None, ctl).unwrap();
                without.px.iter().zip(&r.px).filter(|(a, b)| (0..3).any(|c| (a[c].max(0.0).sqrt() - b[c].max(0.0).sqrt()).abs() > 0.1)).count()
            };
            let healed = Plan { area: clean.area, ..p };
            let with = far(&healed);
            let left = far(&Plan { defects: Vec::new(), ..healed });
            println!("   pixels unlike the stack without defects: {with} healed, {left} left alone");
            // what lay under a defect at the edge of a bristle nobody knows
            assert!(left > 100 && 3 * with < left, "{name}: {with} of {left}");
        });
    }
}

/// Points of light as a lens draws them, on every kind of colour pattern: nowhere taken for defects, not even when the
/// camera and the picture stand still and all frames are sharp. Defects are found down to where they show.
#[test]
fn points_of_light_are_no_defects() {
    // Abramowitz and Stegun 7.1.27
    let erf = |x: f64| {
        let a = x.abs();
        x.signum() * (1.0 - 1.0 / (1.0 + 0.278393 * a + 0.230389 * a * a + 0.000972 * a.powi(3) + 0.078108 * a.powi(4)).powi(4))
    };
    for (sensor, spot, still) in [(raw::Sensor::Bayer, 0.35, true), (raw::Sensor::Bayer, 0.5, true), (raw::Sensor::Bayer, 0.5, false), (raw::Sensor::XTrans, 0.35, true), (raw::Sensor::XTrans, 0.5, false)] {
        let still_shot = Shot { breathing: 0.0, radial: 0.0, shake: 0.0, blur: 0.02, ..small(12) };
        let sh = if still { still_shot } else { small(12) };
        let mut rng = Rng(77);
        let points: Vec<(f64, f64, f64)> = (0..400).map(|k| (12.0 + 18.0 * (k % 24) as f64 + 4.0 * rng.unit(), 12.0 + 16.0 * (k / 24) as f64 + 4.0 * rng.unit(), 0.2 + 1.5 * rng.unit())).filter(|p| p.0 < sh.w as f64 - 12.0 && p.1 < sh.h as f64 - 12.0).collect();
        let mut ground = scene("slope", &sh);
        let (under, lights) = (std::mem::replace(&mut ground[0].colour, Box::new(|_, _| [0.0; 3])), points.clone());
        ground[0].colour = Box::new(move |x, y| {
            let part = |d: f64| 0.5 * (erf((d + 0.5) / (spot * 2f64.sqrt())) - erf((d - 0.5) / (spot * 2f64.sqrt())));
            let light: f64 = lights.iter().filter(|p| (p.0 - x).abs() < 4.0 && (p.1 - y).abs() < 4.0).map(|p| 4.0 * p.2 * part(x - p.0) * part(y - p.1)).sum();
            under(x, y).map(|v| 0.3 * v + light)
        });
        let mut s = Stack::new(ground, sh, 17);
        s.sensor = sensor;
        quiet(|ctl| {
            let clean = plan(&s, &Settings::default(), None, ctl).unwrap();
            println!("{sensor:?}, spot {spot}, still {still}: {} of {} points taken for defects", clean.defects.len(), points.len());
            // no lens draws a spot of 0.35 pixels in a stack that is stopped down
            assert!(clean.defects.len() <= if spot < 0.5 { points.len() / 8 } else { 0 });
            let without = fuse(&s, &clean, Method::Auto, None, ctl).unwrap();
            let sites: Vec<usize> = (0..60).map(|k| (20 + 30 * (k / 10)) * sh.w + 30 + 31 * (k % 10) + k % 3).collect();
            for over in [4.0, 8.0, 12.0, 20.0, 40.0f64] {
                let sigma = (sh.gain * 0.05 + sh.read).sqrt();
                s.defects = sites.iter().map(|&i| (i, (over * sigma) as f32)).collect();
                s.forget();
                let p = plan(&s, &Settings::default(), None, ctl).unwrap();
                let found = sites.iter().filter(|i| p.defects.contains(&(**i as u32))).count();
                let off = |p: &Plan| {
                    let r = fuse(&s, p, Method::Auto, None, ctl).unwrap();
                    if let (Some(dir), 20.0) = (std::env::var_os("GRAINEO_FOCUS_OUT"), over) {
                        save(&format!("{}/{sensor:?}-{spot}-{still}-{}.png", dir.display(), if p.defects.is_empty() { "left" } else { "healed" }), &r.px, r.w, r.h);
                    }
                    without.px.iter().zip(&r.px).filter(|(a, b)| (0..3).any(|c| (a[c].max(0.0).sqrt() - b[c].max(0.0).sqrt()).abs() > 0.03)).count()
                };
                let healed = Plan { area: clean.area, ..p };
                assert!(over < 20.0 || 3 * found >= 2 * sites.len(), "{found} found");
                println!("   defects of {over} sigma ({:.4}): {found} of {} found, {} others; pixels off {}, left alone {}", over * sigma, sites.len(), healed.defects.len() - found, off(&healed), off(&Plan { defects: Vec::new(), ..healed }));
            }
        });
    }
}

/// A lamp that flickers on one side does not bend the frames.
#[test]
fn uneven_light_does_not_bend() {
    let sh = small(12);
    for name in ["slope", "smooth", "bristles"] {
        let worst = |lamp: f64| {
            let mut s = Stack::new(scene(name, &sh), sh, 9);
            s.lamp = (0..sh.n).map(|i| lamp * (2.3 * i as f64).sin()).collect();
            quiet(|ctl| alignment_error(&s, &plan(&s, &Settings::default(), None, ctl).unwrap()).into_iter().fold(0f64, f64::max))
        };
        let (even, uneven) = (worst(0.0), worst(0.15));
        println!("{name}: align {even:.2} px in even light, {uneven:.2} px in uneven");
        assert!(uneven < even + 2.0, "{name}: {uneven:.2} px");
    }
}

/// A masked border stays black while the picture moves: it takes no part in the depth map or the stack.
#[test]
fn a_masked_border_is_no_structure() {
    const M: usize = 36;
    let sh = small(12);
    let mut s = Stack::new(scene("slope", &sh), sh, 5);
    quiet(|ctl| {
        let run = |s: &Stack| {
            let p = plan(s, &Settings::default(), None, ctl).unwrap();
            let r = fuse(s, &p, Method::Auto, None, ctl).unwrap();
            let wrong = p.depth.cells.iter().enumerate().filter(|(i, c)| {
                let (x, y) = (i % p.depth.w * p.depth.cell, i / p.depth.w * p.depth.cell);
                let a = p.area;
                x >= a.x && y >= a.y && x < a.x + a.w && y < a.y + a.h && c.certain > 0.5 && (c.at - s.depth()[y * sh.w + x]).abs() > 1.5
            });
            (alignment_error(s, &p).iter().fold(0f64, |a, b| a.max(*b)), wrong.count(), score(s, &whole(&r, p.area, sh.w, sh.h), p.area).psnr, p.area)
        };
        s.masked = M;
        let (align, wrong, psnr, area) = run(&s);
        println!("masked: align {align:.2} px, {wrong} wrong cells, psnr {psnr:.2}, area {area:?}");
        assert!(area.x >= M && area.y >= M && align < 1.0 && wrong < 60, "align {align:.2}, {wrong} wrong cells");
    });
}

/// Files on disk, one after the other.
pub(crate) struct Files(pub Vec<std::path::PathBuf>);

impl Source for Files {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn load(&self, i: usize) -> Result<merge_core::frames::Frame, Error> {
        merge_core::frames::load(&self.0[i])
    }
}

/// A real stack: `GRAINEO_FOCUS_FILES=<folder>` (all files in it by name, every `GRAINEO_FOCUS_STEP`-th),
/// `GRAINEO_FOCUS_OUT=<folder>` gets the merge, the depth map and the frames `GRAINEO_FOCUS_SINGLE=<i,…>` aligned the
/// same way; `GRAINEO_FOCUS_REVERSE=1` takes them from back to front; `GRAINEO_FOCUS_THREADS`,
/// `GRAINEO_FOCUS_BUDGET=<GB>` spare the computer.
#[test]
#[ignore]
fn real_stack() {
    let var = |n: &str| std::env::var(format!("GRAINEO_FOCUS_{n}")).ok();
    let number = |n: &str, d: f64| var(n).and_then(|v| v.parse::<f64>().ok()).unwrap_or(d);
    let (Some(folder), Some(out)) = (var("FILES"), var("OUT")) else { panic!("GRAINEO_FOCUS_FILES and GRAINEO_FOCUS_OUT") };
    let mut files: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    if var("REVERSE").is_some() {
        files.reverse();
    }
    let s = Files(files.into_iter().step_by(number("STEP", 1.0) as usize).collect());
    merge_core::set_memory_budget((number("BUDGET", 3.0) * 1e9) as u64);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(number("THREADS", 4.0) as usize).build().unwrap();
    pool.install(|| {
        quiet(|ctl| {
            let t = std::time::Instant::now();
            let p = crate::plan(&s, &Settings { left_out: var("ALL").map(|_| Vec::new()), ..Default::default() }, None, ctl).unwrap();
            println!("{} frames, plan {:.1} s, noise {:?}, cell {}, left out {:?}, warnings {:?}", s.len(), t.elapsed().as_secs_f64(), p.noise, p.depth.cell, p.report.left_out, p.report.warnings);
            println!("{} defects, crop {:?}, active {:?}, sensor {} x {}", p.defects.len(), p.info.crop, p.info.active, p.w, p.h);
            println!("area {:?} of {:?}, breathing {:.4}, moved groups {} from {:?}", p.report.area, p.report.whole, p.report.breathing, p.moved.groups, p.moved_from);
            for (i, (m, g)) in p.motion.iter().zip(&p.gain).enumerate() {
                println!("  {i:3} scale {:.4} shift {:6.1} {:6.1} px radial {:.5} gain {:.3} {:.3} {:.3} share {:.3}", m.scale(), m.a[2] * p.w as f64 / 2.0, m.a[5] * p.w as f64 / 2.0, m.k, g[0], g[1], g[2], p.report.share[i]);
            }
            let d = p.depth_picture();
            save(&format!("{out}/depth.png"), &d.px, d.w, d.h);
            let run = |m: Method, tag: String| {
                let t = std::time::Instant::now();
                let r = fuse(&s, &p, m, None, ctl).unwrap();
                println!("{tag}: {:.1} s, {} x {}", t.elapsed().as_secs_f64(), r.w, r.h);
                save(&format!("{out}/{tag}.png"), &r.px, r.w, r.h);
            };
            for i in var("SINGLE").iter().flat_map(|v| v.split(',')).filter_map(|v| v.parse().ok()) {
                run(Method::Only(i), format!("single-{i:03}"));
            }
            for m in var("METHODS").unwrap_or("Auto".into()).split(',') {
                match m {
                    "Auto" => run(Method::Auto, "auto".into()),
                    "Sharpest" => run(Method::Sharpest, "pyramid".into()),
                    "Depth" => run(Method::Depth, "depth-only".into()),
                    _ => {}
                }
            }
        })
    });
}

/// The noise the result tells is what its pixels have where there is structure, not that of a single frame.
#[test]
fn the_result_tells_its_own_noise() {
    let sh = Shot { w: 480, h: 320, n: 12, blur: 1.1, breathing: 0.0025, gain: 0.003, read: 2e-5, ..shot(12) };
    quiet(|ctl| {
        let mut takes = Vec::new();
        let mut told = (0.0, 0.0);
        let first = Stack::new(scene("slope", &sh), sh, 900);
        for t in 0..2 {
            let mut s = Stack::new(scene("slope", &sh), sh, 901 + t);
            (s.motion, s.exposure) = (first.motion.clone(), first.exposure.clone());
            let mut by = compare::Comparer::processor();
            by.known = Some(s.motion.clone());
            let p = plan::plan_with(&s, &Settings { border: Border::Fill, ..Default::default() }, None, ctl, &mut by).unwrap();
            let m = fuse(&s, &p, Method::Auto, None, ctl).unwrap();
            let one = fuse(&s, &p, Method::Only(6), None, ctl).unwrap().noise;
            told = (m.noise.a[1] as f64, one.a[1] as f64);
            takes.push(whole(&m, p.area, sh.w, sh.h));
        }
        let inside: Vec<usize> = (0..sh.w * sh.h).filter(|i| (40..440).contains(&(i % sh.w)) && (40..280).contains(&(i / sh.w))).collect();
        let n = inside.len() as f64;
        let light = inside.iter().map(|&i| takes[0][i][1] as f64).sum::<f64>() / n;
        let off = (inside.iter().map(|&i| (takes[0][i][1] - takes[1][i][1]).powi(2) as f64).sum::<f64>() / (2.0 * n)).sqrt();
        let (result, frame) = ((told.0 * light).sqrt() / off, (told.1 * light).sqrt() / off);
        println!("told over measured: result {result:.2}, single frame {frame:.2}");
        // a photosite is noisier than a developed pixel, by 1.4 for a single photo of these scenes
        assert!((0.8..2.2).contains(&result), "{result}");
        assert!(frame > 1.5 * result, "{frame} {result}");
    });
}

/// A pattern that repeats: every frame lies right, or the report names it as one that may not.
#[test]
fn cloth_lies_right_or_is_named() {
    // (unevenness of the threads, movement in pixels per frame, whether all frames can be laid right)
    for (uneven, shake, sure) in [(0.2, 0.5, true), (0.0, 0.5, true), (0.2, 12.0, false), (0.0, 12.0, false)] {
        let sh = Shot { w: 1200, h: 800, n: 9, shake, gain: 0.0002, read: 5e-7, ..shot(9) };
        let s = Stack::new(limits::cloth(&sh, 24.0, uneven), sh, 5);
        let p = quiet(|ctl| plan(&s, &Settings { left_out: Some(Vec::new()), ..Default::default() }, None, ctl)).unwrap();
        let off = limits::corners_off(&s, &p);
        let named: Vec<usize> = p.report.warnings.iter().flat_map(|w| if let Warning::Alignment { frames } = w { frames.clone() } else { Vec::new() }).collect();
        println!("uneven {uneven}, moved {shake}: off {off:.1?}, named {named:?}");
        assert!((0..sh.n).all(|i| off[i] < 1.0 || named.contains(&i)), "wrong and not named");
        assert!(!sure || named.is_empty() && off.iter().all(|o| *o < 1.0));
    }
}

/// A bright ground out of focus, hardly any noise: nothing is blown, so no colour is lifted (green came out twice as
/// bright).
#[test]
fn an_even_bright_ground_is_not_blown() {
    let s = bench::disc("dark", 1e-6, 1e-9, 0);
    let proven = merge_core::frames::proven_clip;
    let f = proven(s.load(4).unwrap());
    assert_eq!(f.clip, [0.97; 3]);
    // what is blown below the nominal white still counts
    let mut low = f.clone();
    low.mosaic.iter_mut().for_each(|v| *v = (*v * 1.6).min(0.8));
    let low = proven(merge_core::frames::from_mosaic(low.path, low.info, low.mosaic, low.pattern));
    assert!((low.clip[1] - 0.97 * 0.8).abs() < 1e-3, "{:?}", low.clip);
}
