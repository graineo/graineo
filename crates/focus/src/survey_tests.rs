//! A plan from a survey that was kept, in memory or as a file, is the plan of a first pass made for it: same picture,
//! bit for bit, whichever frames take part.

use super::*;
use crate::card::Card;
use crate::compare::Comparer;
use crate::survey::survey_with;
use crate::synth::{scene, Shot, Stack};
use crate::tests::quiet;
use std::sync::atomic::{AtomicUsize, Ordering};

fn stack(name: &str, n: usize) -> Stack {
    let shot = Shot { w: 480, h: 320, n, blur: 1.1, breathing: 0.004, radial: 0.0004, shake: 0.5, drift: 0.02, gain: 0.0004, read: 1e-6 };
    Stack::new(scene(name, &shot), shot, 31)
}

fn survey(s: &Stack, ctl: &Control) -> Survey {
    survey_with(s, true, ctl, &mut Comparer::processor()).unwrap()
}

/// Report, early picture and result on the processor, exactly.
fn result(s: &Stack, survey: &Survey, settings: &Settings, ctl: &Control) -> (String, Vec<[u32; 3]>, Vec<[u32; 3]>) {
    let plan = survey.plan(settings, ctl).unwrap();
    let bits = |m: Merged| m.px.iter().map(|p| p.map(f32::to_bits)).collect::<Vec<_>>();
    let early = survey.preview(&plan, ctl).unwrap().unwrap();
    let full = fuse::fuse_with(s, &plan, Method::Auto, None, ctl, 1, &mut Card::none()).unwrap();
    (format!("{:?} {:?} {:?}", plan.report, plan.gaps, plan.moved_from), bits(early), bits(full))
}

fn folder(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("graineo-focus-survey-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_kept_survey_gives_the_result_of_a_new_one() {
    let left_out = |l: &[usize], border| Settings { border, left_out: Some(l.to_vec()), ..Default::default() };
    // leave one out, another one, the reference and an end, take all back, another border, the empty ends
    let choices = [
        left_out(&[], Border::Crop),
        left_out(&[2], Border::Crop),
        left_out(&[2, 5], Border::Crop),
        left_out(&[4, 0], Border::Crop),
        left_out(&[], Border::Crop),
        left_out(&[2], Border::Fill),
        Settings::default(),
    ];
    let dir = folder("same");
    quiet(|ctl| {
        for name in ["slope", "leaf", "glint"] {
            let s = stack(name, 8);
            let kept = survey(&s, ctl);
            let file = dir.join(name);
            kept.write(&file, b"these files").unwrap();
            let read = Survey::read(&file, b"these files", &s, ctl).unwrap().unwrap();
            assert_eq!(read.bytes(), kept.bytes());
            for c in &choices {
                let new = result(&s, &survey(&s, ctl), c, ctl);
                assert!(result(&s, &kept, c, ctl) == new, "{name} {c:?} from memory");
                assert!(result(&s, &read, c, ctl) == new, "{name} {c:?} from the file");
            }
        }
    });
    std::fs::remove_dir_all(dir).unwrap();
}

/// Another identity, a damaged or a short file, another number of frames: no survey, and no panic.
#[test]
fn a_file_that_does_not_fit_is_not_used() {
    let dir = folder("damaged");
    let file = dir.join("survey");
    quiet(|ctl| {
        let s = stack("slope", 4);
        let kept = survey(&s, ctl);
        kept.write(&file, b"a").unwrap();
        let there = |id: &[u8], s: &Stack| Survey::read(&file, id, s, ctl).unwrap().is_some();
        assert!(there(b"a", &s));
        assert!(!there(b"b", &s) && !there(b"aa", &s) && !there(b"", &s));
        assert!(!there(b"a", &stack("slope", 5)));
        let whole = std::fs::read(&file).unwrap();
        for part in [0, 7, 12, 40, whole.len() / 2, whole.len() - 1] {
            std::fs::write(&file, &whole[..part]).unwrap();
            assert!(!there(b"a", &s), "{part} bytes");
        }
        for at in (0..whole.len()).step_by(whole.len() / 40) {
            let mut bad = whole.clone();
            bad[at] ^= 0x55;
            std::fs::write(&file, &bad).unwrap();
            // the checksum of the parts finds it (a survey only where the byte says nothing)
            if let Some(read) = Survey::read(&file, b"a", &s, ctl).unwrap() {
                assert_eq!((read.w, read.h, read.frames()), (kept.w, kept.h, 4), "byte {at}");
                assert!(read.volume.slices == kept.volume.slices && read.motion == kept.motion, "byte {at}");
            }
        }
    });
    std::fs::remove_dir_all(dir).unwrap();
}

/// Another choice of frames reads no file.
#[test]
fn a_plan_loads_nothing() {
    struct Counted(Stack, AtomicUsize);
    impl Source for Counted {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn load(&self, i: usize) -> Result<frames::Frame, Error> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.load(i)
        }
    }
    let s = Counted(stack("slope", 5), AtomicUsize::new(0));
    quiet(|ctl| {
        let kept = survey_with(&s, true, ctl, &mut Comparer::processor()).unwrap();
        for l in [vec![], vec![1], vec![1, 3]] {
            let plan = kept.plan(&Settings { left_out: Some(l), ..Default::default() }, ctl).unwrap();
            kept.preview(&plan, ctl).unwrap().unwrap();
        }
        assert_eq!(s.1.load(Ordering::Relaxed), 5);
    });
}
