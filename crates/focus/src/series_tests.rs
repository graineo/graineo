//! What is wrong with a series is found in its values, and nothing in a good one.

use crate::synth::{scene, Shot, Stack, SCENES};
use crate::tests::{plan, quiet};
use crate::unfit_tests::Spoilt;
use crate::{Fine, Join, Series, Settings, Source};

const SHOT: Shot = Shot { w: 720, h: 480, n: 12, blur: 0.8, breathing: 0.0025, radial: 0.0004, shake: 0.1, drift: 0.02, gain: 0.0004, read: 1e-6 };
const GOOD: Fine = Fine { overlap: true, movement: true, calm: true, light: true };

fn series(name: &str, s: &dyn Source, settings: &Settings) -> Series {
    let r = quiet(|ctl| plan(s, settings, None, ctl)).unwrap().report.series;
    let pairs: Vec<String> = r.pairs.iter().map(|p| format!("{:.2}{}", p.overlap, ["?", "", "-", "!"][p.join as usize])).collect();
    println!("{name}: {:?}\n  {}\n  movement {:.4}, wobble {:.2?}, border {:.4}, shaken {:?}, light {:.2?}", r.fine, pairs.join(" "), r.movement, r.wobble, r.border, r.shaken, r.light);
    r
}

fn stack(name: &str, shot: Shot) -> Stack {
    Stack::new(scene(name, &shot), shot, 5)
}

#[test]
fn a_good_series_has_nothing_to_tell() {
    for name in SCENES {
        assert_eq!(series(name, &stack(name, SHOT), &Settings::default()).fine, GOOD, "{name}");
    }
}

#[test]
fn a_missing_frame_is_a_gap() {
    for name in ["slope", "relief"] {
        let s = stack(name, Shot { blur: 4.0, ..SHOT });
        let r = series(name, &s, &Settings { left_out: Some(vec![5]), ..Default::default() });
        let worst = r.weakest().unwrap();
        assert_eq!((worst.before, worst.after, worst.join), (4, 6, Join::Gap));
        assert!(!r.fine.overlap && r.pairs.iter().all(|p| p.join != Join::Gap || p.before == 4), "{name}");
        // the same when it was never taken
        let r = series(name, &Spoilt { missing: Some(5), ..Spoilt::of(name, Shot { blur: 4.0, ..SHOT }) }, &Settings::default());
        assert!(r.pairs.iter().all(|p| (p.join == Join::Gap) == (p.before == 4)), "{name}");
    }
}

#[test]
fn wide_steps_are_thin() {
    let overlap = |blur| {
        let r = series(&format!("blur {blur}"), &stack("slope", Shot { blur, ..SHOT }), &Settings::default());
        (r.weakest().unwrap().overlap, r.fine.overlap)
    };
    let all = [0.4, 0.8, 1.5, 2.5, 4.0, 6.0].map(overlap);
    assert!(all.windows(2).all(|p| p[1].0 <= p[0].0 + 0.01), "{all:?}");
    assert!(all[1].1 && !all[5].1, "{all:?}");
}

#[test]
fn movement_shake_and_light_are_told_apart() {
    let mut s = stack("slope", SHOT);
    s.wanderer = Some((0..SHOT.n).map(|i| (150.0 + 28.0 * i as f64, 160.0, 22.0)).collect());
    assert_eq!(series("moving", &s, &Settings::default()).fine, Fine { movement: false, ..GOOD });
    assert_eq!(series("hand", &stack("slope", Shot { shake: 6.0, ..SHOT }), &Settings::default()).fine, Fine { calm: false, ..GOOD });
    assert_eq!(series("light", &Spoilt { dark: vec![(4, 0.7)], ..Spoilt::of("slope", SHOT) }, &Settings::default()).fine, Fine { light: false, ..GOOD });
}

/// A camera that moves between the frames is no flaw as long as the alignment takes it back and little of the border goes;
/// a frame blurred by it is one, and is named.
#[test]
fn wobble_that_is_taken_back_is_no_flaw() {
    let shot = Shot { w: 1440, h: 960, shake: 1.5, ..SHOT };
    let s = stack("slope", shot);
    let r = series("small steps", &s, &Settings::default());
    assert!(r.wobble.iter().copied().fold(0.0, f32::max) > 0.001 * 1440.0, "more than a tripod: {:?}", r.wobble);
    assert_eq!(r.fine, GOOD);
    let p = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap();
    let c = merge_core::align::Centre::of(shot.w, shot.h);
    for i in p.used() {
        for (x, y) in [(0.0, 0.0), (1439.0, 0.0), (0.0, 959.0), (1439.0, 959.0)] {
            let (a, b) = (s.motion[i].at(x, y, &c), p.motion[i].at(x, y, &c));
            assert!((a.0 - b.0).hypot(a.1 - b.1) < 0.5, "frame {i} lies {a:?}, found {b:?}");
        }
    }
    let r = series("one shaken", &Spoilt { shaken: vec![(4, 9)], ..Spoilt::of("slope", SHOT) }, &Settings::default());
    assert_eq!((r.fine, r.shaken), (Fine { calm: false, ..GOOD }, Some(4)));
}

/// What is darker than the reference is told as below it.
#[test]
fn a_dark_frame_is_told_as_darker() {
    let p = quiet(|ctl| plan(&Spoilt { dark: vec![(4, 0.5)], ..Spoilt::of("slope", SHOT) }, &Settings::default(), None, ctl)).unwrap();
    let ev = p.report.warnings.iter().find_map(|w| if let crate::Warning::Brightness { frame: 4, ev } = w { Some(*ev) } else { None });
    assert!(ev.is_some_and(|ev| ev < -0.35), "{:?}", p.report.warnings);
}
