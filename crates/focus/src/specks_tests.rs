//! Defects of the sensor in finished pictures ([`crate::specks`]): found, gone from the stack, and no point of light
//! taken for one.

use crate::synth::{scene, Rng, Shot, Stack};
use crate::tests::{fuse, plan, quiet};
use crate::{Method, Plan, Settings};

const SHOT: Shot = Shot { w: 464, h: 304, n: 12, blur: 1.1, breathing: 0.004, radial: 0.0008, shake: 0.7, drift: 0.02, gain: 0.0002, read: 5e-7 };

/// 400 sharp points of light over a dark ground, frames as a converter hands them out.
fn lights(sh: Shot) -> (Stack, usize) {
    let mut rng = Rng(77);
    let points: Vec<(f64, f64, f64)> = (0..400).map(|k| (12.0 + 18.0 * (k % 24) as f64 + 4.0 * rng.unit(), 12.0 + 16.0 * (k / 24) as f64 + 4.0 * rng.unit(), 0.2 + 1.5 * rng.unit())).collect();
    let n = points.len();
    let mut ground = scene("slope", &sh);
    let under = std::mem::replace(&mut ground[0].colour, Box::new(|_, _| [0.0; 3]));
    ground[0].colour = Box::new(move |x, y| {
        let light: f64 = points.iter().filter(|p| (p.0 - x).abs() < 4.0 && (p.1 - y).abs() < 4.0).map(|p| p.2 * (-((p.0 - x).powi(2) + (p.1 - y).powi(2)) / 0.5).exp()).sum();
        under(x, y).map(|v| 0.05 * v + light)
    });
    let mut s = Stack::new(ground, sh, 17);
    s.sensor = raw::Sensor::Linear;
    (s, n)
}

#[test]
fn points_of_light_stay_in_a_finished_picture() {
    let still = Shot { breathing: 0.0, radial: 0.0, shake: 0.0, ..SHOT };
    for (name, sh, knock) in [
        ("breathing", SHOT, false),
        ("all sharp, breathing", Shot { blur: 0.02, ..SHOT }, false),
        ("all sharp, still", Shot { blur: 0.02, ..still }, false),
        ("all sharp, a hair of movement", Shot { blur: 0.02, breathing: 0.0002, shake: 0.1, ..still }, false),
        // the lights stay where they are for eight frames of twelve, then all of them jump
        ("all sharp, knocked", Shot { blur: 0.02, ..still }, true),
    ] {
        let (mut s, n) = lights(sh);
        if knock {
            s.knock(8, 9.0, 6.0, 0.0);
        }
        let taken = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap().defects.len();
        println!("{name}: {taken} of {n} points taken for defects");
        assert_eq!(taken, 0, "{name}");
    }
}

#[test]
fn defects_leave_no_trail_in_a_finished_picture() {
    for name in ["slope", "glint", "lights"] {
        let (mut s, _) = lights(SHOT);
        if name != "lights" {
            s = Stack::new(scene(name, &SHOT), SHOT, 17);
            s.sensor = raw::Sensor::Linear;
        }
        let clean = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap();
        assert!(clean.defects.is_empty(), "{name}: {} found, none there", clean.defects.len());
        let without = quiet(|ctl| fuse(&s, &clean, Method::Auto, None, ctl)).unwrap();
        s.defects = (0..40).map(|k| ((20 + 30 * (k / 5)) * SHOT.w + 40 + 78 * (k % 5) + 7 * (k / 5) + k % 2, if k % 4 == 0 { 0.9 } else { 0.3 })).collect();
        s.forget();
        let p = quiet(|ctl| plan(&s, &Settings::default(), None, ctl)).unwrap();
        let found = s.defects.iter().filter(|d| p.defects.contains(&(d.0 as u32))).count();
        let far = |p: &Plan| {
            let r = quiet(|ctl| fuse(&s, p, Method::Auto, None, ctl)).unwrap();
            without.px.iter().zip(&r.px).filter(|(a, b)| (0..3).any(|c| (a[c].max(0.0).sqrt() - b[c].max(0.0).sqrt()).abs() > 0.1)).count()
        };
        let healed = Plan { area: clean.area, ..p };
        let (with, all) = (far(&healed), healed.defects.len());
        let left = far(&Plan { defects: Vec::new(), ..healed });
        println!("{name}: {found} of {} defects found, {all} in all; pixels unlike the stack without them: {with}, left alone {left}", s.defects.len());
        assert!(10 * found >= 9 * s.defects.len() && all <= found + 1, "{name}");
        assert!(left > 100 && 4 * with < left, "{name}: {with} of {left}");
    }
}
