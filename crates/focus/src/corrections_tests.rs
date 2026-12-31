//! A correction changes its place and nothing else, by the card as by the processor.

use crate::card::Card;
use crate::corrections::{lay, reach, Correction, Patch, Places};
use crate::fuse::fuse_with;
use crate::synth::{self, scene, Shot, Stack};
use crate::{survey, Control, Merged, Method, Plan, Settings};
use masks::Mask;
use std::sync::atomic::AtomicBool;

fn stack(name: &str) -> Stack {
    let sh = Shot { w: 464, h: 304, n: 7, blur: synth::blur(name), breathing: 0.004, radial: 0.0008, shake: 0.7, drift: 0.02, gain: 0.0004, read: 1e-6 };
    Stack::new(scene(name, &sh), sh, 5)
}

fn stroke(from: usize, to: usize) -> Correction {
    let mask = Mask::Brush { points: vec![[0.4, 0.5], [0.55, 0.52]], radius: 0.12, hardness: 0.5, flow: 1.0, density: 1.0, auto: None };
    Correction { from, to, mask, off: false, within: None }
}

struct Made {
    stack: Stack,
    survey: crate::Survey,
    plan: Plan,
    base: Merged,
}

fn quiet<T>(f: impl FnOnce(&Control) -> T) -> T {
    f(&Control { cancel: &AtomicBool::new(false), progress: &|_| {} })
}

fn on_processor(s: &Stack, p: &Plan, m: Method) -> Merged {
    quiet(|ctl| fuse_with(s, p, m, None, ctl, 1, &mut Card::none())).unwrap()
}

fn made(name: &str) -> Made {
    let stack = stack(name);
    let survey = quiet(|ctl| survey(&stack, true, ctl)).unwrap();
    let plan = quiet(|ctl| survey.plan(&Settings::default(), ctl)).unwrap();
    let base = on_processor(&stack, &plan, Method::Auto);
    Made { stack, survey, plan, base }
}

impl Made {
    fn places<'a>(&'a self, settings: &'a Settings) -> Places<'a> {
        Places { survey: &self.survey, settings, report: &self.plan.report }
    }

    fn patch(&self, c: &Correction) -> Patch {
        let settings = Settings::default();
        quiet(|ctl| self.places(&settings).full_by(c, ctl, &mut |p, m| Ok(on_processor(&self.stack, p, m)))).unwrap().unwrap()
    }

    fn corrected(&self, c: &Correction) -> Merged {
        let (mut m, p) = (copy(&self.base), self.patch(c));
        lay(&mut m, &self.plan.report, c, &p.picture, p.at, false).unwrap();
        m
    }
}

fn copy(m: &Merged) -> Merged {
    Merged { px: m.px.clone(), ..*m }
}

fn root(v: f32) -> f32 {
    v.max(0.0).sqrt()
}

/// Painted from a frame the middle of the stroke is that frame, beside the stroke nothing changed by a bit.
#[test]
fn a_correction_changes_its_place_only() {
    let _card = crate::card_tests::CARD.read().unwrap_or_else(|e| e.into_inner());
    let m = made("steps");
    let c = stroke(5, 5);
    let out = m.corrected(&c);
    let (r, a) = (reach(&c, &m.plan.report).unwrap(), m.plan.area);
    let alone = on_processor(&m.stack, &m.plan, Method::Only(5));
    let whole = m.plan.report.whole;
    let weights = c.weights(whole[2], whole[3], raw::Region { x: 0, y: 0, w: whole[2], h: whole[3] }).unwrap();
    let mut full = 0;
    for (i, ((o, b), f)) in out.px.iter().zip(&m.base.px).zip(&alone.px).enumerate() {
        let (x, y) = (a.x + i % a.w, a.y + i / a.w);
        let k = weights[(y - whole[1]) * whole[2] + x - whole[0]];
        if x < r.x || y < r.y || x >= r.x + r.w || y >= r.y + r.h || k == 0.0 {
            assert_eq!(o, b, "{x} {y}");
        } else if k == 1.0 {
            full += 1;
            assert!((0..3).all(|c| (root(o[c]) - root(f[c])).abs() < 2e-3), "{x} {y}: {o:?} {f:?}");
        } else {
            for c in 0..3 {
                let (lo, hi) = (root(b[c]).min(root(f[c])), root(b[c]).max(root(f[c])));
                assert!(root(o[c]) > lo - 2e-3 && root(o[c]) < hi + 2e-3, "between the two");
            }
        }
    }
    assert!(full > 1000, "{full}");
    assert!(out.px != m.base.px);
}

/// Stacked again from all frames a place is the stack's own: the way of the place adds nothing.
#[test]
fn a_place_from_all_frames_is_the_stack() {
    let _card = crate::card_tests::CARD.read().unwrap_or_else(|e| e.into_inner());
    for name in ["leaf", "slope"] {
        let m = made(name);
        let out = m.corrected(&stroke(0, 6));
        let worst = out.px.iter().flatten().zip(m.base.px.iter().flatten()).map(|(a, b)| (root(*a) - root(*b)).abs()).fold(0f32, f32::max);
        println!("{name}: {worst:.5}");
        assert!(worst < 4e-3, "{name}: {worst}");
    }
}

/// Only the frames of the range are read, and none that is left out.
#[test]
fn a_place_reads_its_frames_only() {
    struct Counted<'a>(&'a Stack, std::sync::Mutex<Vec<usize>>);
    impl crate::Source for Counted<'_> {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn load(&self, i: usize) -> Result<merge_core::frames::Frame, crate::Error> {
            self.1.lock().unwrap().push(i);
            self.0.load(i)
        }
    }
    let _card = crate::card_tests::CARD.read().unwrap_or_else(|e| e.into_inner());
    let m = made("leaf");
    let read = |c: Correction, left_out: &[usize]| {
        let from = Counted(&m.stack, Default::default());
        let settings = Settings { left_out: Some(left_out.to_vec()), ..Default::default() };
        let report = crate::Report { left_out: left_out.to_vec(), ..m.plan.report.clone() };
        quiet(|ctl| Places { survey: &m.survey, settings: &settings, report: &report }.full(&from, &c, None, ctl)).unwrap().unwrap();
        let mut l = from.1.into_inner().unwrap();
        l.sort_unstable();
        l.dedup();
        l
    };
    assert!(read(stroke(2, 5), &[3]).iter().all(|i| [2, 4, 5].contains(i)));
    assert_eq!(read(stroke(3, 3), &[]), [3]);
    assert_eq!(read(stroke(3, 3), &[3]), [3], "asked for by hand");
}

/// The quick picture of a place lies where the full one lies, and shows about the same.
#[test]
fn the_quick_place_fits_the_full_one() {
    let _card = crate::card_tests::CARD.read().unwrap_or_else(|e| e.into_inner());
    let m = made("steps");
    let settings = Settings::default();
    let c = stroke(5, 5);
    let (small, at) = quiet(|ctl| m.places(&settings).small(&c, ctl)).unwrap().unwrap();
    let full = m.patch(&c);
    let mut quick = copy(&m.base);
    lay(&mut quick, &m.plan.report, &c, &small, at, false).unwrap();
    let mut good = copy(&m.base);
    lay(&mut good, &m.plan.report, &c, &full.picture, full.at, false).unwrap();
    let off = |a: &Merged| (a.px.iter().flatten().zip(good.px.iter().flatten()).map(|(a, b)| (root(*a) - root(*b)).powi(2) as f64).sum::<f64>() / (a.px.len() * 3) as f64).sqrt();
    println!("quick {:.5}, uncorrected {:.5}", off(&quick), off(&m.base));
    assert!(off(&quick) < 0.8 * off(&m.base));
}

/// The depth map tells the frame that was painted, and stays as it was beside it.
#[test]
fn the_depth_map_follows() {
    let _card = crate::card_tests::CARD.read().unwrap_or_else(|e| e.into_inner());
    let m = made("steps");
    let c = stroke(5, 5);
    let p = m.patch(&c);
    let before = m.plan.depth_picture();
    let mut after = copy(&before);
    lay(&mut after, &m.plan.report, &c, &p.depth, p.at, true).unwrap();
    let changed: Vec<_> = after.px.iter().zip(&before.px).filter(|(a, b)| a != b).map(|(a, _)| *a).collect();
    assert!(!changed.is_empty() && changed.len() * 3 < before.px.len());
    assert!(changed.iter().all(|p| (p[0] - 5.0 / 6.0).abs() < 1e-6 && p[1] == 1.0));
}

#[test]
fn card_and_processor_agree_on_a_place() {
    let _alone = crate::card_tests::CARD.write().unwrap_or_else(|e| e.into_inner());
    if !(pools::gpu_allowed() && pools::shared_gpu().is_ok()) {
        assert!(std::env::var_os("GRAINEO_GPU_EQUIVALENCE").is_none(), "no card in the equivalence run");
        return;
    }
    let m = made("leaf");
    let settings = Settings::default();
    for c in [stroke(1, 4), stroke(5, 5)] {
        let by_card = quiet(|ctl| m.places(&settings).full_by(&c, ctl, &mut |p, how| fuse_with(&m.stack, p, how, None, ctl, 1, &mut Card::of_the_session()))).unwrap().unwrap();
        let worst = by_card.picture.px.iter().flatten().zip(m.patch(&c).picture.px.iter().flatten()).map(|(a, b)| (root(*a) - root(*b)).abs()).fold(0f32, f32::max);
        println!("card {}-{}: {worst:.6}", c.from, c.to);
        assert!(worst < 2e-3, "{worst}");
    }
}

/// A stack without corrections keeps the text its result is stored under.
#[test]
fn old_recipes_keep_their_text() {
    let text = |s: &Settings| serde_json::to_string(s).unwrap();
    assert_eq!(text(&Settings::default()), r#"{"border":"crop"}"#);
    let with = Settings { left_out: Some(vec![1]), corrections: vec![stroke(1, 2)], ..Default::default() };
    assert_eq!(text(&with.base()), r#"{"border":"crop","left_out":[1]}"#);
    assert_eq!(serde_json::from_str::<Settings>(&text(&with)).unwrap(), with);
}

/// The fringe a blurred leaf leaves on the ground beside it is painted over from a frame that has the leaf sharp: up to
/// its edge with the limit, and the subject keeps every bit of its pixels.
#[test]
fn a_fringe_is_cleaned_beside_the_subject() {
    use crate::corrections::{Side, Within};
    let _card = crate::card_tests::CARD.read().unwrap_or_else(|e| e.into_inner());
    let m = made("leaf");
    let (whole, area) = (m.plan.report.whole, m.plan.area);
    let (w, h) = (m.stack.shot.w, m.stack.shot.h);
    let (truth, depth) = (m.stack.truth(), m.stack.depth());
    let near = depth.iter().copied().fold(f32::MAX, f32::min);
    let leaf: Vec<bool> = depth.iter().map(|d| *d < near + 1.0).collect();
    let data = (0..whole[2] * whole[3]).map(|i| if leaf[(whole[1] + i / whole[2]) * w + whole[0] + i % whole[2]] { 255 } else { 0 }).collect();
    let raster = masks::raster::remember(std::sync::Arc::new(masks::RasterData { width: whole[2] as u32, height: whole[3] as u32, data }));
    let mask = Mask::Brush { points: vec![[0.35, 0.5], [0.65, 0.5]], radius: 0.4, hardness: 0.9, flow: 1.0, density: 1.0, auto: None };
    let beside = |x: usize, y: usize| !leaf[y * w + x] && (y.saturating_sub(8)..(y + 9).min(h)).any(|v| (x.saturating_sub(8)..(x + 9).min(w)).any(|u| leaf[v * w + u]));
    // how much greener than the ground really is it is beside the leaf (within the stroke), and how many pixels of the leaf changed
    let judge = |out: &Merged, k: &[f32]| {
        let (mut e, mut n, mut touched) = (0f64, 0, 0);
        for (i, (o, b)) in out.px.iter().zip(&m.base.px).enumerate() {
            let (x, y) = (area.x + i % area.w, area.y + i / area.w);
            if leaf[y * w + x] {
                touched += usize::from(o != b);
            } else if k[(y - whole[1]) * whole[2] + x - whole[0]] == 1.0 && beside(x, y) {
                let green = |p: &[f32; 3]| f64::from(root(p[1]) - root(p[0]));
                e += green(o) - green(&truth[y * w + x]);
                n += 1;
            }
        }
        (e / f64::max(n as f64, 1.0), n, touched)
    };
    let free = Correction { mask, ..stroke(0, 0) };
    let k = free.weights(whole[2], whole[3], raw::Region { x: 0, y: 0, w: whole[2], h: whole[3] }).unwrap();
    // (the leaf is sharp in frame 1)
    let free = Correction { from: 1, to: 1, ..free };
    let limited = Correction { within: Some(Within { side: Side::Background, raster, area: [0.0, 0.0, 1.0, 1.0] }), ..free.clone() };
    let out = m.corrected(&limited);
    let (before, after, unlimited) = (judge(&m.base, &k), judge(&out, &k), judge(&m.corrected(&free), &k));
    println!("fringe {:.4} -> {:.4} over {} pixels; pixels of the leaf changed: {}, without the limit {}", before.0, after.0, before.1, after.2, unlimited.2);
    if let Ok(o) = std::env::var("GRAINEO_FOCUS_OUT") {
        for (name, px) in [("before", &m.base.px), ("after", &out.px)] {
            crate::tests::save(&format!("{o}/fringe-{name}.png"), px, area.w, area.h);
        }
    }
    assert!(after.0 < 0.25 * before.0, "{before:?} {after:?}");
    assert!(after.2 == 0 && unlimited.2 > 10_000, "{after:?} {unlimited:?}");
}
