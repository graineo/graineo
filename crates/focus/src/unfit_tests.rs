//! Frames spoilt on purpose are named, good ones are not.

use crate::synth::{scene, Rng, Shot, Stack};
use crate::tests::{plan, quiet};
use crate::{Error, Reason, Settings, Source, Unfit};
use merge_core::frames::Frame;

const SHOT: Shot = Shot { w: 720, h: 480, n: 12, blur: 1.1, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain: 0.0004, read: 1e-6 };

/// A stack whose frames are changed on the way.
pub(crate) struct Spoilt {
    pub stack: Stack,
    /// frame, length of the shake (pixels)
    pub shaken: Vec<(usize, usize)>,
    /// frame, factor of its brightness
    pub dark: Vec<(usize, f32)>,
    /// a frame that was never taken
    pub missing: Option<usize>,
}

impl Spoilt {
    pub fn new(name: &str) -> Spoilt {
        Spoilt::of(name, SHOT)
    }

    pub fn of(name: &str, shot: Shot) -> Spoilt {
        let mut stack = Stack::new(scene(name, &shot), shot, 5);
        stack.sensor = raw::Sensor::Linear;
        Spoilt { stack, shaken: Vec::new(), dark: Vec::new(), missing: None }
    }

    fn unfit(&self) -> Vec<Unfit> {
        quiet(|ctl| plan(self, &Settings::default(), None, ctl)).unwrap().report.unfit
    }
}

impl Source for Spoilt {
    fn len(&self) -> usize {
        self.stack.len() - self.missing.is_some() as usize
    }

    fn load(&self, i: usize) -> Result<Frame, Error> {
        let f = self.stack.load(i + self.missing.is_some_and(|m| i >= m) as usize)?;
        let dark = self.dark.iter().find(|d| d.0 == i).map_or(1.0, |d| d.1);
        let long = self.shaken.iter().find(|s| s.0 == i).map_or(1, |s| s.1);
        if (dark, long) == (1.0, 1) {
            return Ok(f);
        }
        let px = f.planar.as_ref().unwrap();
        let mut noise = Rng(i as u64 + 99);
        let moved = (0..px.len())
            .map(|j| {
                let (x, y) = (j % f.w, j / f.w);
                // slanting, so that both directions lose
                let mean = |c: usize| (0..long).map(|k| px[(y + k / 2).min(f.h - 1) * f.w + (x + k).min(f.w - 1)][c]).sum::<f32>() / long as f32;
                std::array::from_fn(|c| {
                    let v = mean(c) * dark;
                    (v + (SHOT.gain as f32 * v.max(0.0) + SHOT.read as f32).sqrt() * noise.normal() as f32).min(1.0)
                })
            })
            .collect();
        Ok(merge_core::frames::from_planar(f.path, f.info, moved, f.w, f.h, f.clip))
    }
}

#[test]
fn good_stacks_have_no_unfit_frames() {
    for name in crate::synth::SCENES {
        let s = Spoilt::new(name);
        let p = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap();
        println!("{name}: {:?}", p.report.unfit);
        assert!(p.report.unfit.iter().all(|u| u.why == Reason::Empty), "{name}: {:?}", p.report.unfit);
    }
}

#[test]
fn shaken_frames_are_named() {
    for name in ["slope", "steps", "relief", "bristles"] {
        for long in [3, 5, 9] {
            let s = Spoilt { shaken: vec![(4, long)], ..Spoilt::new(name) };
            let unfit: Vec<_> = s.unfit().into_iter().filter(|u| u.why != Reason::Empty).collect();
            println!("{name}, {long} px: {unfit:?}");
            assert!(unfit.iter().all(|u| u.frame == 4), "{name}, {long} px: {unfit:?}");
            assert!(long < if name == "steps" { 9 } else { 5 } || matches!(unfit[..], [Unfit { frame: 4, why: Reason::Shaken { .. } }]), "{name}, {long} px: {unfit:?}");
        }
    }
    // two at once, side by side
    let s = Spoilt { shaken: vec![(4, 9), (5, 9)], ..Spoilt::new("slope") };
    let unfit = s.unfit();
    println!("two: {unfit:?}");
    assert_eq!(unfit.iter().map(|u| u.frame).collect::<Vec<_>>(), [4, 5]);
}

#[test]
fn wrong_exposures_are_named() {
    // the flash did not fire: dark, or nothing at all; at an end; the reference itself; far too bright
    for (frame, k) in [(3, 0.25), (3, 0.0), (0, 0.25), (6, 0.25), (6, 0.0), (8, 3.0)] {
        let s = Spoilt { dark: vec![(frame, k)], ..Spoilt::new("slope") };
        let unfit: Vec<_> = s.unfit().into_iter().filter(|u| u.why != Reason::Empty).collect();
        println!("{frame} × {k}: {unfit:?}");
        assert!(matches!(unfit[..], [Unfit { frame: f, why: Reason::Exposure { ev } }] if f == frame && (ev > 0.0) == (k > 1.0)), "{frame} × {k}: {unfit:?}");
    }
}

/// How the stacks of the folders in `GRAINEO_FOCUS_REAL` (`:` between them) are judged.
#[test]
#[ignore]
fn real_stacks() {
    for (dir, shaken) in std::env::var("GRAINEO_FOCUS_REAL").unwrap().split(':').flat_map(|d| [(d, 0), (d, 2), (d, 4)]) {
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| is_raw(p)).collect();
        files.sort();
        let source = Shaken(files.len() / 3, shaken, crate::files::RawFiles::new(files));
        let survey = quiet(|ctl| crate::survey(&source, false, ctl)).unwrap();
        let p = quiet(|ctl| survey.plan(&Settings::default(), ctl)).unwrap();
        let line = |v: &[f32]| v.iter().map(|l| format!(" {l:.2}")).collect::<String>();
        println!("{dir}, frame {} shaken by {} px: unfit {:?}\n  loss{}\n  level{}", source.0, 2 * shaken, p.report.unfit, line(&survey.loss), line(&survey.level));
        println!("  {:?}\n  pairs{}\n  joins {:?}\n  movement {}\n  wobble{}\n  light{}", p.report.series.fine, line(&p.report.series.pairs.iter().map(|p| p.overlap).collect::<Vec<_>>()), p.report.series.pairs.iter().map(|p| p.join).collect::<Vec<_>>(), p.report.series.movement, line(&p.report.series.wobble), line(&p.report.series.light));
    }
}

/// A stack of files with one frame shaken by so many photosites of its colour.
struct Shaken(usize, usize, crate::files::RawFiles);

impl Source for Shaken {
    fn len(&self) -> usize {
        self.2.len()
    }

    fn load(&self, i: usize) -> Result<Frame, Error> {
        let f = self.2.load(i)?;
        if i != self.0 || self.1 == 0 {
            return Ok(f);
        }
        let (w, h) = (f.w, f.h);
        let (n, step) = (self.1 + 1, f.pf);
        let at = |x: usize, y: usize| f.mosaic[y * w + x];
        let v = (0..w * h).map(|j| (0..n).map(|k| at((j % w + k * step).min(w - n * step + j % step), (j / w + k / 2 * step).min(h - n * step + j / w % step))).sum::<f32>() / n as f32).collect();
        Ok(merge_core::frames::from_mosaic(f.path, f.info, v, f.pattern))
    }
}

fn is_raw(p: &std::path::Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["arw", "cr3", "dng", "raf", "nef"].contains(&e.to_ascii_lowercase().as_str()))
}

/// "Leave out what is unfit" adds to the choice (of the user, or the empty ends), and gives way when too few would stay.
#[test]
fn unfit_frames_are_left_out_on_request() {
    let mut s = Spoilt::new(crate::synth::SCENES[0]);
    s.shaken = vec![(5, 14)];
    s.dark = vec![(8, 0.25)];
    quiet(|ctl| {
        let of = |settings: Settings| plan(&s, &settings, None, ctl).unwrap().report;
        let r = of(Settings::default());
        let named: Vec<usize> = r.unfit.iter().map(|u| u.frame).collect();
        assert!(named.contains(&5) && named.contains(&8) && !r.left_out.contains(&5) && !r.left_out.contains(&8), "{r:?}");
        let r = of(Settings { skip_unfit: true, ..Default::default() });
        assert!(named.iter().all(|i| r.left_out.contains(i)), "{:?}", r.left_out);
        let r = of(Settings { skip_unfit: true, left_out: Some(vec![2]), ..Default::default() });
        assert!([2, 5, 8].iter().all(|i| r.left_out.contains(i)), "{:?}", r.left_out);
        // two good frames must remain
        let most: Vec<usize> = (0..12).filter(|i| ![1, 5, 8].contains(i)).collect();
        let r = of(Settings { skip_unfit: true, left_out: Some(most.clone()), ..Default::default() });
        assert_eq!(r.left_out, most);
    });
    // a recipe without the wish is written as before
    assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("skip_unfit"));
}

/// A little darker or brighter is neither shaken nor a wrong exposure.
#[test]
fn a_frame_a_little_darker_is_not_shaken() {
    for name in ["slope", "relief", "bristles"] {
        for by in [0.7, 1.4] {
            let p = quiet(|ctl| plan(&Spoilt { dark: vec![(4, by)], ..Spoilt::new(name) }, &Settings::default(), None, ctl)).unwrap();
            assert!(p.report.unfit.is_empty(), "{name} × {by}: {:?}", p.report.unfit);
        }
    }
}

/// (11 of 16 good frames of a microscope, every fifth of the stack, were to be left out)
#[test]
fn most_frames_are_never_shaken() {
    let with = |bad: usize| (0..16).map(|i| if i < bad { 0.4 } else { 0.05 }).collect::<Vec<f32>>();
    assert_eq!(crate::unfit::exceptions(with(5)), with(5));
    assert_eq!(crate::unfit::exceptions(with(6)), vec![0.0; 16]);
}

/// A shaken frame beside a depth where nothing lies (a leaf far in front of the ground). Judged without it, every frame
/// of that gap fell behind the one before in turn; so many counted as shaken in the end that none was named.
#[test]
fn a_shaken_frame_beside_an_empty_depth_is_the_only_one_named() {
    for (n, frame) in [(24, 13), (12, 7), (12, 9)] {
        let shot = Shot { n, blur: 24.0 / n as f64, breathing: 0.04 / n as f64, radial: 0.004 / n as f64, ..SHOT };
        let s = Spoilt { shaken: vec![(frame, 7)], ..Spoilt::of("leaf", shot) };
        let p = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap();
        let shaken: Vec<_> = p.report.unfit.iter().filter(|u| matches!(u.why, Reason::Shaken { .. })).map(|u| u.frame).collect();
        assert_eq!(shaken, [frame], "{n} frames");
        assert!(!p.report.series.fine.calm, "{n} frames: the series does not count as calm");
    }
}
