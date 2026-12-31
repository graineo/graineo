//! The calm depth map against the known depth of synthetic stacks, and what it does with specks, jumps, thin things and
//! places without sharpness.

use crate::calm::calm;
use crate::synth::{blur, scene, Shot, Stack};
use crate::{Merged, Settings};
use std::sync::atomic::AtomicBool;

fn map(w: usize, h: usize, of: impl Fn(usize, usize) -> [f32; 3]) -> Merged {
    Merged { px: (0..w * h).map(|i| of(i % w, i / w)).collect(), w, h, noise: raw::noise::NoiseModel { a: [0.0; 3], b: [0.0; 3] } }
}

/// A photo with fine contrast where `sharp`.
fn photo(w: usize, h: usize, sharp: impl Fn(usize, usize) -> bool) -> Merged {
    map(w, h, |x, y| [if sharp(x, y) && (x + y) % 2 == 0 { 0.3 } else { 0.2 }; 3])
}

/// Specks of another depth on a slope go, the slope stays; one in three of the places is wrong and says it is certain.
#[test]
fn specks_go_and_the_slope_stays() {
    let (w, h) = (600, 400);
    let slope = |x: usize| 0.2 + 0.6 * x as f32 / w as f32;
    let speck = |x: usize, y: usize| (x / 7 * 31 + y / 7 * 17) % 3 == 0;
    let m = calm(&map(w, h, |x, y| [if speck(x, y) { 0.0 } else { slope(x) }, 0.95, 0.0]), Some(&photo(w, h, |_, _| true)), 21);
    for (i, p) in m.px.iter().enumerate() {
        assert!((p[0] - slope(i % w)).abs() < 0.03, "{} {}: {p:?}", i % w, i / w);
    }
    // (a speck in the very corner has right neighbours on two sides only: it may stay a little dark)
    let dark = m.px.iter().filter(|p| p[1] < 0.9).count();
    eprintln!("dark places: {dark}");
    assert!(dark < w * h / 1000, "{dark}");
}

/// The step between two depths stays a step, a line three places wide in front of the far one stays there.
#[test]
fn a_jump_stays_sharp_and_a_twig_stays() {
    let (w, h) = (600, 400);
    let depth = |x: usize, y: usize| if x < 200 { 0.1 } else if (100..103).contains(&y) && x > 300 { 0.3 } else { 0.9 };
    let m = calm(&map(w, h, |x, y| [depth(x, y), 1.0, 0.7]), Some(&photo(w, h, |_, _| true)), 21);
    for (i, p) in m.px.iter().enumerate() {
        let (x, y) = (i % w, i / w);
        assert!((p[0] - depth(x, y)).abs() < 0.05, "{x} {y}: {p:?}");
        assert_eq!(p[2], 0.7, "the gaps are those of the map");
    }
}

/// Where the photo shows nothing sharp, or the map is random, nothing is claimed.
#[test]
fn nothing_is_claimed_where_nothing_is_sharp() {
    let (w, h) = (600, 400);
    let random = |x: usize, y: usize| ((x * 7919 + y * 104_729) % 97) as f32 / 96.0;
    let of = |x: usize, y: usize| if x < 200 { [0.4, 1.0, 0.0] } else if x < 400 { [1.0, 0.9, 0.0] } else { [random(x, y), 0.9, 0.0] };
    let m = calm(&map(w, h, of), Some(&photo(w, h, |x, _| !(200..400).contains(&x))), 21);
    let shown = |x: usize| m.px[200 * w + x][1];
    assert!(shown(100) > 0.99 && shown(300) < 0.01 && shown(500) < 0.01, "{} {} {}", shown(100), shown(300), shown(500));
}

/// The error of the depth (in frames) of the places shown: the calm map is nowhere worse than the raw one.
#[test]
fn the_calm_map_is_no_worse_than_the_raw_one() {
    let cancel = AtomicBool::new(false);
    let ctl = crate::Control { cancel: &cancel, progress: &|_| {} };
    for name in crate::synth::SCENES {
        let shot = Shot { w: 1440, h: 960, n: 12, blur: blur(name), breathing: 0.0025, radial: 0.0003, shake: 0.5, drift: 0.02, gain: 0.0004, read: 1e-6 };
        let s = Stack::new(scene(name, &shot), shot, 7);
        let plan = crate::plan(&s, &Settings { left_out: Some(Vec::new()), ..Default::default() }, None, &ctl).unwrap();
        let raw = plan.depth_picture();
        let result = crate::fuse(&s, &plan, crate::Method::Auto, None, &ctl).unwrap();
        let m = calm(&raw, Some(&result), shot.n);
        let truth = s.depth();
        let last = (shot.n - 1) as f32;
        let place = |v: usize, n: usize, o: usize, size: usize| o + ((v as f32 + 0.5) * size as f32 / n as f32) as usize;
        let truth: Vec<f32> = (0..m.w * m.h).map(|i| truth[place(i / m.w, m.h, plan.area.y, plan.area.h) * shot.w + place(i % m.w, m.w, plan.area.x, plan.area.w)].clamp(0.0, last)).collect();
        // the same places for both: shown, and certain in the raw map
        let both: Vec<usize> = (0..truth.len()).filter(|i| m.px[*i][1] > 0.5 && raw.px[*i][1] > 0.5).collect();
        let error = |p: &Merged, of: &dyn Fn(usize) -> bool| {
            let mut e: Vec<f32> = both.iter().filter(|i| of(**i)).map(|i| (p.px[*i][0] * last - truth[*i]).abs()).collect();
            e.sort_by(f32::total_cmp);
            let n = e.len().max(1) as f32;
            (e.iter().sum::<f32>() / n, e.get((0.95 * n) as usize).copied().unwrap_or(0.0), e.len())
        };
        // next to a jump of more than three frames
        let jump = |i: usize| {
            let (x, y) = (i % m.w, i / m.w);
            let near = (y.saturating_sub(3)..(y + 4).min(m.h)).flat_map(|y| (x.saturating_sub(3)..(x + 4).min(m.w)).map(move |x| y * m.w + x));
            let (lo, hi) = near.fold((f32::MAX, f32::MIN), |r, j| (r.0.min(truth[j]), r.1.max(truth[j])));
            hi - lo > 3.0
        };
        // roughness: difference between neighbours
        let rough = |p: &Merged| both.iter().filter(|i| **i % m.w + 1 < m.w && !jump(**i)).map(|i| (p.px[*i][0] - p.px[i + 1][0]).abs() * last).sum::<f32>() / both.len().max(1) as f32;
        let (a, b) = (error(&raw, &|_| true), error(&m, &|_| true));
        let (ja, jb) = (error(&raw, &jump), error(&m, &jump));
        println!("{name}: shown {:.2}, error raw {:.3} (95 %: {:.2}) calm {:.3} ({:.2}); at jumps raw {:.3} calm {:.3} ({} places); between neighbours raw {:.4} calm {:.4}", m.px.iter().filter(|p| p[1] > 0.5).count() as f32 / truth.len() as f32, a.0, a.1, b.0, b.1, ja.0, jb.0, ja.2, rough(&raw), rough(&m));
        if let Ok(o) = std::env::var("GRAINEO_FOCUS_OUT") {
            for (tag, p) in [("raw", &raw), ("calm", &m)] {
                let px = p.px.iter().flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes())).collect::<Vec<u8>>();
                std::fs::write(format!("{o}/{name}-{tag}-{}x{}.f32", m.w, m.h), px).unwrap();
            }
            std::fs::write(format!("{o}/{name}-truth-{}x{}.f32", m.w, m.h), truth.iter().flat_map(|v| (v / last).to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        assert!(b.0 <= a.0 + 0.02, "{name}: {} after {}", b.0, a.0);
    }
}
