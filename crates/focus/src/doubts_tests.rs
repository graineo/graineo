//! Which places of a stack are named as doubtful: series with a fault built in against sound ones.

use crate::synth::{paint, scene, texture, Layer, Shot, Stack};
use crate::doubts::Why;
use crate::tests::{fuse, quiet, whole};
use crate::{Error, Method, Plan, Settings, Source};

pub(crate) struct Series {
    pub first: Stack,
    /// the scene from this frame on: something moved in between
    pub then: Option<(usize, Stack)>,
}

impl Source for Series {
    fn len(&self) -> usize {
        self.first.len()
    }
    fn load(&self, i: usize) -> Result<merge_core::frames::Frame, Error> {
        match &self.then {
            Some((from, s)) if i >= *from => s.load(i),
            _ => self.first.load(i),
        }
    }
}

fn shot(name: &str, gain: f64) -> Shot {
    Shot { w: 960, h: 640, n: 14, blur: match name { "leaf" => 3.5, "leaf near" => 2.5, "leaf far" => 5.0, _ => 1.2 }, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain, read: 1e-6 }
}

/// A round piece of cloth at (`x`, `y`) in front of the ground.
fn piece(x0: f64, y0: f64, r: f64, depth: f64, cover: f64, seed: u64) -> Layer {
    Layer {
        colour: Box::new(move |x, y| paint(texture(x - x0, y - y0, seed), [0.08, 0.02, 0.02], [0.7, 0.3, 0.2])),
        alpha: Box::new(move |x, y| cover * (r - (x - x0).hypot(y - y0) + 0.5).clamp(0.0, 1.0)),
        depth: Box::new(move |_, _| depth),
    }
}

/// Sound and faulty series. `leaf`: leaflets far in front, whose blur lets the ground through. `veil`: a thin cloth, two
/// depths in one place. `moved`: a piece that lies elsewhere from the middle of the series on. `flutter`: a piece that
/// goes there and back.
fn series(name: &str, gain: f64, seed: u64) -> Series {
    let sh = shot(name, gain);
    let last = (sh.n - 1) as f64;
    let with = |l: Vec<Layer>| {
        let mut v = scene("slope", &sh);
        v.extend(l);
        Stack::new(v, sh, seed)
    };
    match name {
        "veil" => Series { first: with(vec![piece(480.0, 380.0, 90.0, 0.05 * last, 0.55, 71)]), then: None },
        "moved" => Series { first: with(vec![piece(400.0, 320.0, 60.0, 0.45 * last, 1.0, 72)]), then: Some((7, with(vec![piece(440.0, 330.0, 60.0, 0.45 * last, 1.0, 72)]))) },
        "moved far" => Series { first: with(vec![piece(620.0, 200.0, 50.0, 0.3 * last, 1.0, 73)]), then: Some((4, with(vec![piece(690.0, 220.0, 50.0, 0.3 * last, 1.0, 73)]))) },
        "moved wide" => Series { first: with(vec![piece(300.0, 450.0, 110.0, 0.75 * last, 1.0, 74)]), then: Some((10, with(vec![piece(330.0, 440.0, 110.0, 0.75 * last, 1.0, 74)]))) },
        "nudged" => Series { first: with(vec![piece(400.0, 320.0, 60.0, 0.45 * last, 1.0, 72)]), then: Some((7, with(vec![piece(406.0, 322.0, 60.0, 0.45 * last, 1.0, 72)]))) },
        _ => Series { first: Stack::new(scene(name.split(' ').next().unwrap(), &sh), sh, seed), then: None },
    }
}

/// Per cell of the depth map: how far the result is from the scene (root of the light, mean over the cell and its
/// neighbours), as it was before or after what moved.
fn wrong(s: &Series, p: &Plan, px: &[[f32; 3]]) -> Vec<f32> {
    let truths: Vec<Vec<[f32; 3]>> = std::iter::once(s.first.truth()).chain(s.then.as_ref().map(|t| t.1.truth())).collect();
    let (dw, dh, c) = (p.depth.w, p.depth.h, p.depth.cell);
    let seen = |p: [f32; 3]| p.map(|v| v.clamp(0.0, 1.0).sqrt());
    let of = |t: &[[f32; 3]]| -> Vec<f32> {
        (0..dw * dh)
            .map(|i| {
                let (x0, y0) = ((i % dw).saturating_sub(1) * c, (i / dw).saturating_sub(1) * c);
                let (mut e, mut n) = (0.0, 0.0);
                for y in y0..(y0 + 3 * c).min(p.h) {
                    for x in x0..(x0 + 3 * c).min(p.w) {
                        let a = &p.area;
                        if x < a.x + 8 || y < a.y + 8 || x + 8 >= a.x + a.w || y + 8 >= a.y + a.h {
                            continue;
                        }
                        let (r, t) = (seen(px[y * p.w + x]), seen(t[y * p.w + x]));
                        e += (0..3).map(|c| (r[c] - t[c]).abs()).sum::<f32>() / 3.0;
                        n += 1.0;
                    }
                }
                if n > 0.0 { e / n } else { 0.0 }
            })
            .collect()
    };
    let all: Vec<Vec<f32>> = truths.iter().map(|t| of(t)).collect();
    (0..dw * dh).map(|i| all.iter().map(|a| a[i]).fold(f32::MAX, f32::min)).collect()
}

struct Named {
    wrong: usize,
    /// per place named: wrong cells in it, and its mean error before and after it was stacked again (what moved)
    places: Vec<(Why, bool, usize, f32, f32)>,
}

/// Wrong is what differs from the scene by more than this (root of the light, mean over 12 × 12 pixels).
const WRONG: f32 = 0.05;

fn named(s: &Series) -> Named {
    quiet(|ctl| {
        let v = crate::survey(s, false, ctl).unwrap();
        let settings = Settings::default();
        let p = v.plan(&settings, ctl).unwrap();
        let mut m = fuse(s, &p, Method::Auto, None, ctl).unwrap();
        let before = wrong(s, &p, &whole(&m, p.area, p.w, p.h));
        for d in p.report.doubts.iter().filter(|d| d.why == Why::Moved) {
            let mask = masks::Mask::Brush { points: vec![d.at], radius: d.radius, hardness: 0.7, flow: 1.0, density: 1.0, auto: None };
            let c = crate::Correction { from: d.frames[0], to: d.frames[1], mask, off: false, within: None };
            let places = crate::corrections::Places { survey: &v, settings: &settings, report: &p.report };
            let patch = places.full_by(&c, ctl, &mut |p, m| fuse(s, p, m, None, ctl)).unwrap().unwrap();
            crate::corrections::lay(&mut m, &p.report, &c, &patch.picture, patch.at, false).unwrap();
        }
        let after = wrong(s, &p, &whole(&m, p.area, p.w, p.h));
        let (dw, c) = (p.depth.w, p.depth.cell as f32);
        let places = p.report.doubts.iter().map(|d| {
            let [x, y, w, h] = p.report.whole.map(|v| v as f32);
            let r = d.radius * w.min(h);
            let inside: Vec<usize> = (0..before.len()).filter(|i| (((i % dw) as f32 + 0.5) * c - x - d.at[0] * w).hypot(((i / dw) as f32 + 0.5) * c - y - d.at[1] * h) <= 0.8 * r).collect();
            let mean = |e: &[f32]| inside.iter().map(|i| e[*i]).sum::<f32>() / inside.len().max(1) as f32;
            (d.why, d.whole, inside.iter().filter(|i| before[**i] > WRONG).count(), mean(&before), mean(&after))
        });
        Named { wrong: before.iter().filter(|e| **e > WRONG).count(), places: places.collect() }
    })
}

/// How many of the faults are named, and how many places are named for nothing. The seeds are not those the limits were
/// chosen with.
#[test]
#[ignore]
fn table() {
    let only = std::env::var("GRAINEO_FOCUS_SCENE").ok();
    for name in ["slope", "relief", "steps", "bristles", "smooth", "glint", "veil", "nudged", "leaf near", "leaf", "leaf far", "moved", "moved far", "moved wide"].into_iter().filter(|n| only.as_ref().is_none_or(|o| o == n)) {
        for (gain, seed) in [(0.0004, 21), (0.0004, 22), (0.003, 23), (0.003, 24)] {
            let n = named(&series(name, gain, seed));
            let text: Vec<String> = n.places.iter().map(|p| format!("{:?} {} wrong, {:.4} -> {:.4}{}", p.0, p.2, p.3, p.4, if p.1 { "" } else { " (by hand)" })).collect();
            println!("{name:10} {gain} {seed}: wrong {:4} named {} {}", n.wrong, n.places.len(), text.join(" | "));
        }
    }
}

/// Sound series name nothing; a leaf far in front of the ground and a piece that moved are found where they are, and
/// what moved is better stacked from the frames named.
#[test]
fn faults_are_named_and_sound_places_are_not() {
    for name in ["steps", "bristles"] {
        let n = named(&series(name, 0.0004, 31));
        assert!(n.places.is_empty(), "{name}: {:?}", n.places);
    }
    let leaf = named(&series("leaf", 0.0004, 31));
    assert!(leaf.places.len() >= 3 && leaf.places.iter().all(|p| p.0 == Why::Covered && !p.1 && p.2 > 50), "{:?}", leaf.places);
    let moved = named(&series("moved", 0.003, 31));
    let [(Why::Moved, _, wrong, before, after)] = moved.places[..] else { panic!("{:?}", moved.places) };
    assert!(wrong > 20 && after < 0.8 * before, "{wrong} {before} {after}");
}

/// Places found good are a mark: the same picture, and nothing in a recipe that has none.
#[test]
fn a_mark_changes_no_picture() {
    let plain = Settings::default();
    let marked = Settings { checked: vec![[0.5, 0.25]], ..plain.clone() };
    assert!(!serde_json::to_string(&plain).unwrap().contains("checked"));
    assert_eq!(serde_json::from_str::<Settings>(&serde_json::to_string(&marked).unwrap()).unwrap(), marked);
    assert!(plain.same_picture(&marked) && plain != marked);
    assert!(!plain.same_picture(&Settings { far_first: Some(true), ..marked }));
}
