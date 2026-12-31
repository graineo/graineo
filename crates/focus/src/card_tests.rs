//! Both passes on the graphics card against the reference on the processor, and what happens when the card fails in
//! the middle of a stack. `scripts/gpu-equivalence.sh` runs these on a chosen backend; without a card they are skipped.

use crate::card::{Card, Room};
use crate::compare::Comparer;
use crate::fuse::fuse_with;
use crate::plan::plan_with;
use crate::synth::{scene, Shot, Stack};
use crate::{Border, Control, Error, Merged, Method, Plan, Settings, Source};
use merge_core::frames::Frame;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock, RwLockWriteGuard};

/// The card and its failures belong to the whole process: a test of this file has it alone, the others share it.
pub(crate) static CARD: RwLock<()> = RwLock::new(());

fn alone() -> RwLockWriteGuard<'static, ()> {
    CARD.write().unwrap_or_else(|e| e.into_inner())
}

fn shot(w: usize, h: usize, n: usize) -> Shot {
    Shot { w, h, n, blur: 1.1, breathing: 0.004, radial: 0.0008, shake: 0.7, drift: 0.02, gain: 0.0004, read: 1e-6 }
}

fn quiet<T>(f: impl FnOnce(&Control) -> T) -> T {
    let cancel = AtomicBool::new(false);
    f(&Control { cancel: &cancel, progress: &|_| {} })
}

/// The first pass by the processor: these tests look at the second.
fn planned(s: &Stack, border: Border) -> Plan {
    quiet(|ctl| plan_with(s, &Settings { border, ..Default::default() }, None, ctl, &mut Comparer::processor())).unwrap()
}

fn stacked(s: &dyn Source, p: &Plan, m: Method, card: &mut Card) -> Merged {
    quiet(|ctl| fuse_with(s, p, m, None, ctl, 1, card)).unwrap()
}

/// Largest and mean difference and the share of values further apart than 10⁻⁴, in the root of the light (as the eye
/// and the 8 bits of a picture see it: a step of 8 bits is 0.004).
fn difference(a: &Merged, b: &Merged) -> (f32, f64, f64) {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let root = |v: f32| v.max(0.0).sqrt();
    let (mut most, mut sum, mut far) = (0f32, 0f64, 0usize);
    for (a, b) in a.px.iter().flatten().zip(b.px.iter().flatten()) {
        assert!(a.is_finite() && b.is_finite());
        let d = (root(*a) - root(*b)).abs();
        most = most.max(d);
        sum += d as f64;
        far += (d > 1e-4) as usize;
    }
    let n = (a.px.len() * 3) as f64;
    (most, sum / n, far as f64 / n)
}

/// A card that may be used here; `None` skips the test (never in the run on a chosen backend).
fn card() -> Option<Card> {
    let usable = pools::gpu_allowed() && pools::shared_gpu().is_ok();
    if !usable {
        assert!(std::env::var_os("GRAINEO_GPU_EQUIVALENCE").is_none(), "no card in the equivalence run");
        eprintln!("no graphics card, skipped");
    }
    usable.then(Card::of_the_session)
}

/// Every scene, every method: the same picture. The tolerance: a place in a frame is good to 10⁻⁵ pixels, so that now
/// and then the neighbouring one of the 256 phases of the kernel is taken, 1/256 of the slope between two pixels. The
/// rest is rounding: about 10⁻⁶.
#[test]
fn card_and_processor_agree() {
    let _alone = alone();
    let mut worst = (0f32, 0f64, 0f64);
    for (k, name) in crate::synth::SCENES.iter().enumerate() {
        let Some(mut card) = card() else { return };
        let sh = shot(464, 304, 5);
        let s = Stack::new(scene(name, &sh), sh, 3 + k as u64);
        let p = planned(&s, if k % 2 == 0 { Border::Crop } else { Border::Fill });
        let methods: &[Method] = if k == 0 { &[Method::Auto, Method::Sharpest, Method::Depth, Method::Only(3)] } else { &[Method::Auto] };
        for m in methods {
            card.finished = 0;
            let on_card = stacked(&s, &p, *m, &mut card);
            assert_eq!(card.finished, 1, "{name}: the card did not compute");
            let d = difference(&stacked(&s, &p, *m, &mut Card::none()), &on_card);
            println!("{name} {m:?}: largest {:.2e}, mean {:.2e}, beyond 1e-4: {:.4} %", d.0, d.1, d.2 * 100.0);
            worst = (worst.0.max(d.0), worst.1.max(d.1), worst.2.max(d.2));
        }
    }
    assert!(worst.0 < 3e-3 && worst.1 < 1e-6 && worst.2 < 1e-3, "{worst:?}");
}

/// A stack of finished pictures with defects of the sensor: both take them out.
#[test]
fn finished_pictures_with_defects_agree() {
    let _alone = alone();
    let Some(mut card) = card() else { return };
    let sh = shot(464, 304, 12);
    let mut s = Stack::new(scene("slope", &sh), sh, 17);
    s.sensor = raw::Sensor::Linear;
    s.defects = (0..30).map(|k| ((20 + 30 * (k / 5)) * sh.w + 40 + 78 * (k % 5) + k % 2, 0.6)).collect();
    let p = planned(&s, Border::Crop);
    assert!(p.defects.len() >= 27, "{}", p.defects.len());
    let on_card = stacked(&s, &p, Method::Auto, &mut card);
    assert_eq!(card.finished, 1);
    let d = difference(&stacked(&s, &p, Method::Auto, &mut Card::none()), &on_card);
    println!("largest {:.2e}, mean {:.2e}, beyond 1e-4: {:.4} %", d.0, d.1, d.2 * 100.0);
    assert!(d.0 < 3e-3 && d.1 < 1e-6, "{d:?}");
}

/// A turned, scaled and bent frame, odd sizes: the single-precision way of the card to a place in a frame.
#[test]
fn places_in_a_large_turned_frame_agree() {
    let _alone = alone();
    let Some(mut card) = card() else { return };
    let sh = shot(1501, 1003, 2);
    let s = Stack::new(scene("relief", &sh), sh, 9);
    let mut p = planned(&s, Border::Fill);
    p.motion[1] = crate::geometry::Breathing { a: [0.05, -0.08, 0.01, 0.08, 0.045, -0.02], k: 0.02 };
    let d = difference(&stacked(&s, &p, Method::Only(1), &mut Card::none()), &stacked(&s, &p, Method::Only(1), &mut card));
    println!("largest {:.2e}, mean {:.2e}, beyond 1e-4: {:.4} %", d.0, d.1, d.2 * 100.0);
    assert_eq!(card.finished, 1);
    assert!(d.0 < 3e-3 && d.1 < 1e-6, "{d:?}");
}

/// Bindings far smaller than the images (128 MiB is little for 61 MP, 6 MiB for this one): the same picture, also
/// where a turned frame has to be cut across. Only the maps on the cell grid are bound whole; their number of cells is
/// limited ([`crate::plan`]), at most about 21 MB for both.
#[test]
fn small_bindings_do_not_show() {
    let _alone = alone();
    let Some(mut card) = card() else { return };
    let sh = shot(1501, 1003, 2);
    let s = Stack::new(scene("relief", &sh), sh, 9);
    let mut p = planned(&s, Border::Fill);
    p.motion[1] = crate::geometry::Breathing { a: [0.05, -0.08, 0.01, 0.08, 0.045, -0.02], k: 0.02 };
    let one = stacked(&s, &p, Method::Auto, &mut card);
    card.most_bytes = Some(6 << 20);
    let cut = stacked(&s, &p, Method::Auto, &mut card);
    assert_eq!(card.finished, 2);
    let d = difference(&one, &cut);
    assert!(d.0 < 1e-6, "{d:?}");
}

/// How many strips a stack takes, by its size and the room on the card. Only their plan: nothing is computed.
#[test]
fn large_frames_are_cut_into_strips_that_fit() {
    let sh = shot(464, 304, 3);
    let s = Stack::new(scene("slope", &sh), sh, 4);
    let mut p = planned(&s, Border::Fill);
    let gb = |v: f64| (v * (1u64 << 30) as f64) as u64;
    let mut strips = |w: usize, h: usize, card: f64, host: f64| {
        (p.w, p.h) = (w, h);
        p.area = raw::Region { x: 0, y: 0, w, h };
        let room = Room { card: gb(card), host: Some(gb(host)), buffer: gb(4.0), shared: true };
        let (levels, margin) = (crate::fuse::levels_for(w, h), crate::fuse::margin(p.area));
        Card::none().strips_within(&room, &p, levels, margin, &|_| true).map(|(cut, _)| cut.parts)
    };
    // 0.6 of a budget of 4 GB, and of 2 GB, 1 GB
    let seen = [strips(6000, 4000, 2.4, 8.8), strips(9504, 6336, 2.4, 8.8), strips(6000, 4000, 1.2, 8.8), strips(9504, 6336, 0.6, 8.8)];
    println!("{seen:?}");
    assert!(seen[0] == Some(1) && seen[1].is_some_and(|n| (2..=4).contains(&n)) && seen[2].is_some_and(|n| (2..=4).contains(&n)) && seen[3].is_none(), "{seen:?}");
    // little memory of the computer counts on a card that shares it
    assert_eq!(strips(9504, 6336, 2.4, 3.0), None);
}

/// Little memory: a stack in strips is the same picture as in one piece, and every frame is read once.
#[test]
fn strips_do_not_show() {
    let _alone = alone();
    let Some(mut card) = card() else { return };
    let sh = Shot { w: 304, h: 1600, ..shot(0, 0, 4) };
    let s = Stack::new(scene("steps", &sh), sh, 3);
    let p = planned(&s, Border::Crop);
    let one = stacked(&s, &p, Method::Auto, &mut card);
    assert_eq!(card.finished, 1);
    card.least_strips = 4;
    let source = Interrupted { inner: &s, loads: AtomicUsize::new(0), at: usize::MAX, then: &|| {} };
    let parts = stacked(&source, &p, Method::Auto, &mut card);
    assert_eq!((card.finished, source.loads.load(Ordering::Relaxed)), (2, p.used().len()));
    let d = difference(&one, &parts);
    println!("largest {:.2e}, mean {:.2e}", d.0, d.1);
    // a single pixel of 456 000 may differ by half a percent (measured 0.002 of 0.42, the next 0.0003): there the frames
    // are as good as each other and rounding decides
    assert!(d.0 < 4e-3 && d.2 < 1e-4, "{d:?}");
}

/// A stack that calls `then` when frame number `at` is loaded in the second pass.
struct Interrupted<'a> {
    inner: &'a Stack,
    loads: AtomicUsize,
    at: usize,
    then: &'a (dyn Fn() + Sync),
}

impl Source for Interrupted<'_> {
    fn len(&self) -> usize {
        self.inner.len()
    }
    fn load(&self, i: usize) -> Result<Frame, Error> {
        if self.loads.fetch_add(1, Ordering::Relaxed) == self.at {
            (self.then)();
        }
        self.inner.load(i)
    }
}

/// The driver drops the work from the third frame on, or the card is lost there: the result is the reference's (the
/// processor starts again) or the card's on a new device, never a mixture with what the card held.
#[test]
fn a_card_that_fails_in_the_middle_leaves_the_right_picture() {
    let _alone = alone();
    let Some(mut used) = card() else { return };
    let sh = shot(464, 304, 6);
    let s = Stack::new(scene("relief", &sh), sh, 4);
    let p = planned(&s, Border::Crop);
    let reference = stacked(&s, &p, Method::Auto, &mut Card::none());
    let same = |m: &Merged| m.px.iter().zip(&reference.px).all(|(a, b)| a == b);

    let metal = pools::shared_gpu().is_ok_and(|d| d.info.backend == wgpu::Backend::Metal);
    if metal {
        let errors = pools::gpu_errors();
        let dropped = stacked(&Interrupted { inner: &s, loads: AtomicUsize::new(0), at: 3, then: &|| pools::set_discard_gpu_work(true) }, &p, Method::Auto, &mut used);
        pools::set_discard_gpu_work(false);
        assert!(pools::gpu_errors() > errors, "the dropped work was not noticed");
        assert_eq!(used.finished, 0);
        assert!(same(&dropped), "dropped work: not the picture of the processor");
    }

    let furthest = Mutex::new(Vec::new());
    let cancel = AtomicBool::new(false);
    let note = |v: f32| furthest.lock().unwrap().push(v);
    let ctl = Control { cancel: &cancel, progress: &note };
    let mut lost = card().unwrap();
    let source = Interrupted { inner: &s, loads: AtomicUsize::new(0), at: 3, then: &|| pools::gpu_device::simulate_loss("lost in a test") };
    let after = fuse_with(&source, &p, Method::Auto, None, &ctl, 1, &mut lost).unwrap();
    assert!(source.loads.load(Ordering::Relaxed) > s.len(), "the stack was not started again");
    let d = difference(&reference, &after);
    println!("after a loss: {} stack on the card, largest {:.2e}, mean {:.2e}", lost.finished, d.0, d.1);
    assert!(d.0 < 3e-3 && d.1 < 1e-6, "{d:?}");
    let seen = furthest.into_inner().unwrap();
    assert!(seen.windows(2).all(|v| v[0] <= v[1]) && seen.last() == Some(&1.0), "progress {seen:?}");
}

/// No room in the book of the card: the processor computes, and the next stack takes the card again.
#[test]
fn a_card_without_room_leaves_the_stack_to_the_processor() {
    let _alone = alone();
    let Some(mut card) = card() else { return };
    let sh = shot(464, 304, 3);
    let s = Stack::new(scene("slope", &sh), sh, 4);
    let p = planned(&s, Border::Crop);
    let book = pools::gpu_ledger::process_book();
    let budget = pools::shared_gpu().unwrap().budget;
    book.set_card_budget(1 << 20, true);
    let r = stacked(&s, &p, Method::Auto, &mut card);
    book.set_card_budget(budget, true);
    assert_eq!(card.finished, 0);
    assert!(r.px == stacked(&s, &p, Method::Auto, &mut Card::none()).px);
    let again = stacked(&s, &p, Method::Auto, &mut card);
    assert_eq!((card.finished, again.px.len()), (1, r.px.len()));
}

/// A demosaic on the card (X-Trans in the app) runs for the next frame while this one is stacked: both take turns on the
/// card, with work of the thread pool in between, and neither waits for the other for ever.
#[test]
fn a_demosaic_on_the_card_goes_along() {
    let _alone = alone();
    let Some(mut card) = card() else { return };
    let sh = shot(464, 304, 8);
    let s = Stack::new(scene("slope", &sh), sh, 4);
    let p = planned(&s, Border::Crop);
    let plain = stacked(&s, &p, Method::Auto, &mut card);
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let hook = |m: &[f32], _: usize, _: usize, _: [[u8; 6]; 6], _: raw::Sensor| -> Option<Vec<[f32; 3]>> {
        let _turn = pools::card::turn_as(pools::card::Purpose::Full, "demosaic in a test")?;
        CALLS.fetch_add(1, Ordering::Relaxed);
        for _ in 0..50 {
            std::hint::black_box(m.par_iter().map(|v| v.sqrt()).sum::<f32>());
        }
        None
    };
    for _ in 0..5 {
        let r = quiet(|ctl| fuse_with(&s, &p, Method::Auto, Some(&hook), ctl, 1, &mut card)).unwrap();
        assert!(r.px == plain.px);
    }
    assert_eq!((card.finished, CALLS.load(Ordering::Relaxed)), (6, 5 * p.used().len()));
}

#[test]
fn cancelling_ends_a_stack_on_the_card() {
    let _alone = alone();
    let Some(mut card) = card() else { return };
    let sh = shot(464, 304, 6);
    let s = Stack::new(scene("slope", &sh), sh, 4);
    let p = planned(&s, Border::Crop);
    let cancel = AtomicBool::new(false);
    let source = Interrupted { inner: &s, loads: AtomicUsize::new(0), at: 2, then: &|| cancel.store(true, Ordering::Relaxed) };
    let r = fuse_with(&source, &p, Method::Auto, None, &Control { cancel: &cancel, progress: &|_| {} }, 1, &mut card);
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(source.loads.load(Ordering::Relaxed) <= 4);
}

#[test]
fn the_shader_translates_for_every_backend() {
    for src in [crate::card::shader(), crate::compare_card::shader()] {
        translates(&src);
    }
}

fn translates(src: &str) {
    let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap_or_else(|e| panic!("{e:?}"));
    let (module, info) = naga::back::pipeline_constants::process_overrides(&module, &info, None, &Default::default()).unwrap_or_else(|e| panic!("{e:?}"));
    let (module, info) = (module.as_ref(), info.as_ref());
    let mut hlsl = String::new();
    let opts = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V5_1, ..Default::default() };
    naga::back::hlsl::Writer::new(&mut hlsl, &opts, &Default::default()).write(module, info, None).unwrap_or_else(|e| panic!("HLSL: {e:?}"));
    naga::back::spv::write_vec(module, info, &Default::default(), None).unwrap_or_else(|e| panic!("SPIR-V: {e:?}"));
    naga::back::msl::write_string(module, info, &Default::default(), &Default::default()).unwrap_or_else(|e| panic!("MSL: {e:?}"));
}

// ---------------------------------------------------------------- the first pass

/// Every comparison on the card, also those too small to be worth it.
fn comparer() -> Comparer {
    let mut by = Comparer::of_the_session();
    by.worth = 0;
    by
}

fn laid(s: &dyn Source, by: &mut Comparer) -> Plan {
    quiet(|ctl| plan_with(s, &Settings::default(), None, ctl, by)).unwrap()
}

/// How far apart the frames of two plans lie, at the worst corner (pixels).
fn apart(a: &Plan, b: &Plan) -> f64 {
    let (w, h) = (a.w as f64, a.h as f64);
    let c = merge_core::align::Centre::of(a.w, a.h);
    let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)];
    let far = |(x, y): (f64, f64), i: usize| {
        let (p, q) = (a.motion[i].at(x, y, &c), b.motion[i].at(x, y, &c));
        (p.0 - q.0).hypot(p.1 - q.1)
    };
    (0..a.motion.len()).flat_map(|i| corners.map(|k| far(k, i))).fold(0.0, f64::max)
}

/// The sums themselves: a frame that is shifted, turned, scaled and bent, for both kinds of comparison.
#[test]
fn sums_of_card_and_processor_agree() {
    use crate::compare::{Ask, Model, Over};
    use crate::geometry::{Breathing, Fit, Levels};
    let _alone = alone();
    if card().is_none() {
        return;
    }
    let sh = shot(1501, 1003, 2);
    let s = Stack::new(scene("relief", &sh), sh, 9);
    let levels = |i| {
        let f = s.load(i).unwrap();
        Levels::new(merge_core::img::Img { p: f.g.p.iter().map(|v| v * 4.0).collect(), ..f.g }, f.pf as f64, sh.w, sh.h)
    };
    let (r, mut m) = (levels(0), levels(1));
    let turned = Breathing { a: [0.02, -0.03, 0.31, 0.03, 0.018, -0.47], k: 0.004 };
    let mut on_card = comparer();
    for round in 0..2 {
        for (model, over) in [
            (Model::Chain(Fit::of(turned, true)), Over::All(2)),
            (Model::Chain(Fit::of(turned, false)), Over::All(1)),
            (Model::Tie(crate::tie::Comparison::of(turned)), Over::Parts(12, 8)),
        ] {
            let ask = Ask { r: (&r, 0), m: (&m, 0), model, lo: -0.5, hi: 3.0, over };
            let (a, b) = (Comparer::processor().sums(&[ask]), on_card.sums(&[ask]));
            assert_eq!(a[0].len(), b[0].len());
            let (mut most, mut samples) = (0f64, 0.0);
            for (a, b) in a[0].iter().zip(&b[0]) {
                samples += a.count;
                assert!((a.count - b.count).abs() <= 2.0 + a.count * 1e-4, "samples {} and {}", a.count, b.count);
                let n = a.a.len().isqrt();
                // a sum of products is as good as the squares it is made of
                let size = |p: usize, q: usize| if q < n { (a.a[p * (n + 1) + p] * a.a[q * (n + 1) + q]).sqrt() } else { (a.a[p * (n + 1) + p] * a.e2).sqrt() };
                for p in 0..n {
                    for q in 0..=n {
                        let k = p * (n + 1) + q;
                        most = most.max((a.a[k] - b.a[k]).abs() / size(p, q).max(1e-9));
                    }
                }
            }
            println!("round {round}, {samples} samples: largest difference {most:.2e}");
            assert!(samples > 1e4 && most < 1e-3, "{most}");
        }
        // a copy that is on the card follows the brightness
        m.brighten(1.07);
    }
    assert_eq!(on_card.delivered, 6);
}

/// Every scene: the frames lie where the processor puts them.
#[test]
fn frames_lie_where_the_processor_puts_them() {
    let _alone = alone();
    let mut worst = 0f64;
    for (k, name) in crate::synth::SCENES.iter().enumerate() {
        if card().is_none() {
            return;
        }
        let sh = shot(928, 608, 6);
        let s = Stack::new(scene(name, &sh), sh, 3 + k as u64);
        let mut by = comparer();
        let on_card = laid(&s, &mut by);
        assert!(by.delivered > 0, "{name}: the card did not compute");
        let d = apart(&laid(&s, &mut Comparer::processor()), &on_card);
        println!("{name}: {d:.5} px apart, {} rounds", by.delivered);
        worst = worst.max(d);
    }
    assert!(worst < 0.02, "{worst}");
}

/// Tall and square pictures: both passes as on the processor.
#[test]
fn tall_and_square_pictures_come_out_as_on_the_processor() {
    let _alone = alone();
    for (w, h) in [(608, 928), (704, 704)] {
        for name in ["steps", "relief"] {
            let Some(mut second) = card() else { return };
            let sh = shot(w, h, 6);
            let s = Stack::new(scene(name, &sh), sh, 5);
            let mut by = comparer();
            let (on_card, plain) = (laid(&s, &mut by), laid(&s, &mut Comparer::processor()));
            assert!(by.delivered > 0, "{name}: the card did not compute");
            let d = apart(&plain, &on_card);
            let (most, mean, _) = difference(&stacked(&s, &plain, Method::Auto, &mut Card::none()), &stacked(&s, &plain, Method::Auto, &mut second));
            println!("{w} x {h} {name}: {d:.1e} px apart, {} rounds; picture {most:.5} at most, {mean:.7} on average", by.delivered);
            assert!(d < 0.02 && most < 0.004, "{d}, {most}");
        }
    }
}

/// Dropped work, a lost card, no memory in the middle of the first pass: the comparison goes on with the processor (or
/// on the new device), and the frames lie where they belong.
#[test]
fn a_card_that_fails_while_aligning_moves_nothing() {
    let _alone = alone();
    if card().is_none() {
        return;
    }
    let sh = shot(928, 608, 7);
    let s = Stack::new(scene("relief", &sh), sh, 4);
    let reference = laid(&s, &mut Comparer::processor());
    let failing = |then: &(dyn Fn() + Sync)| {
        let mut by = comparer();
        let source = Interrupted { inner: &s, loads: AtomicUsize::new(0), at: 4, then };
        let p = laid(&source, &mut by);
        assert_eq!(source.loads.load(Ordering::Relaxed), s.len(), "every frame is read once");
        (by.delivered, apart(&reference, &p))
    };
    if pools::shared_gpu().is_ok_and(|d| d.info.backend == wgpu::Backend::Metal) {
        let errors = pools::gpu_errors();
        let (_, d) = failing(&|| pools::set_discard_gpu_work(true));
        pools::set_discard_gpu_work(false);
        assert!(pools::gpu_errors() > errors, "the dropped work was not noticed");
        assert!(d < 0.02, "dropped work: {d}");
    }
    let (_, d) = failing(&|| pools::gpu_device::simulate_loss("lost in a test"));
    assert!(d < 0.02, "lost: {d}");
    if card().is_none() {
        return;
    }
    let book = pools::gpu_ledger::process_book();
    let budget = pools::shared_gpu().unwrap().budget;
    book.set_card_budget(1 << 10, true);
    let (delivered, d) = failing(&|| {});
    book.set_card_budget(budget, true);
    assert!(delivered == 0 && d == 0.0, "no room: {delivered} rounds, {d}");
}

/// How long a round takes on either way, by the number of samples: `cargo test --release -p focus measure_rounds --
/// --ignored --nocapture`.
#[test]
#[ignore]
fn measure_rounds() {
    use crate::compare::{Ask, Model, Over};
    use crate::geometry::{Breathing, Fit, Levels};
    let _alone = alone();
    let sh = shot(3200, 2134, 2);
    let s = Stack::new(scene("relief", &sh), sh, 9);
    let levels = |i| {
        let f = s.load(i).unwrap();
        Levels::new(f.g, f.pf as f64, sh.w, sh.h)
    };
    let (r, m) = (levels(0), levels(1));
    let (mut on_card, mut off) = (comparer(), Comparer::processor());
    for (level, step) in [(3, 1), (2, 1), (1, 1), (0, 2), (0, 1)] {
        let ask = Ask { r: (&r, level), m: (&m, level), model: Model::Chain(Fit::of(Breathing::default(), true)), lo: -0.5, hi: 3.0, over: Over::All(step) };
        for asks in [1, 4] {
            let asks = vec![ask; asks];
            let mut time = |by: &mut Comparer| {
                let mut t: Vec<f64> = (0..40).map(|_| { let t = std::time::Instant::now(); by.sums(&asks); t.elapsed().as_secs_f64() * 1e3 }).collect();
                t.sort_by(f64::total_cmp);
                (t[4], t[20], t[36])
            };
            let (c, p) = (time(&mut on_card), time(&mut off));
            println!("{} x {} samples: card {:.2} {:.2} {:.2} ms, processor {:.2} {:.2} {:.2} ms (p10, median, p90)", asks.len(), ask.reference().p.len() / (step * step), c.0, c.1, c.2, p.0, p.1, p.2);
        }
    }
}
