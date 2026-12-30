//! The fast preview of a Sigma photo shows the reconstructed highlights of the exact development: the fitted view of the own
//! pipeline against the reduced exact picture, apart for the clipped places and for the rest of the photo. The rest tells how
//! far the two ways are apart anyway; that is no matter of this test.
//!
//! Runs only when `GRAINEO_TEST_LIGHTS_PHOTOS` lists X3F files with clipped highlights (separated by `:`);
//! `cargo test -p develop --features spp-gpu --test preview_highlights -- --nocapture`.

use develop::highlight_return as hr;
use develop::reveal::Reveal;
use develop::session::Preview;
use develop::visual_equivalence::de00_srgb16;
use develop::{Rgb16, Session, Settings};

const EDGE: usize = develop::detail_stats::MEASURE_EDGE;
/// Largest mean ΔE00 of the clipped places. Measured for 1.12.3 at 0, -1 and -2 EV: 0.0 to 1.4 on the test charts of a
/// Merrill, a Quattro and a DP1s, 3.2 to 4.0 around a sun behind twigs (0.8 % of the photo, hardly a flat place in it).
const LIGHTS: f64 = 4.5;
/// Largest share of the ΔE00 these places have without the reconstruction (measured: see the values printed).
const LEFT: f64 = 0.5;
/// Most the automatic strength (0 … 1) of the first picture may differ from the exact one.
const STRENGTH: f32 = 0.05;
/// Most the shares of a colour (percent of the photo) in the picture of the slider may differ.
const SHARES: f32 = 2.0;

fn reduced(img: &Rgb16, k: usize) -> Rgb16 {
    let (w, h) = (img.width / k, img.height / k);
    let mean = |x: usize, y: usize, c: usize| ((0..k * k).map(|i| u64::from(img.data[((y * k + i / k) * img.width + x * k + i % k) * 3 + c])).sum::<u64>() / (k * k) as u64) as u16;
    Rgb16 { width: w, height: h, data: (0..w * h * 3).map(|i| mean(i / 3 % w, i / 3 / w, i % 3)).collect() }
}

/// Mean ΔE00 over the clipped places and over the rest.
fn apart(a: &Rgb16, b: &Rgb16, clipped: &[bool]) -> [f64; 2] {
    let mut sum = [[0f64; 2]; 2];
    for ((p, q), c) in a.data.chunks(3).zip(b.data.chunks(3)).zip(clipped) {
        let s = &mut sum[usize::from(!*c)];
        s[0] += f64::from(de00_srgb16(p, q) as f32);
        s[1] += 1.0;
    }
    sum.map(|[s, n]| s / n.max(1.0))
}

/// Shares of orange, blue and white in the picture of the slider, in percent.
fn shares(img: &Rgb16) -> [f32; 3] {
    let near = |p: &[u16], c: [f32; 3]| p.iter().zip(c).all(|(v, c)| (f32::from(*v) / 65535.0 - c).abs() < 0.12);
    [[1.0, 0.55, 0.08], [0.16, 0.5, 1.0], [1.0; 3]].map(|c| img.data.chunks(3).filter(|p| near(p, c)).count() as f32 * 300.0 / img.data.len() as f32)
}

#[test]
fn the_fast_preview_shows_the_exact_highlights() {
    develop::highlight_rebuild::set_enabled_merrill(true);
    develop::highlight_rebuild::set_enabled_quattro(true);
    develop::highlight_rebuild::set_enabled_classic(true);
    let photos: Vec<_> = std::env::var_os("GRAINEO_TEST_LIGHTS_PHOTOS").map(|l| std::env::split_paths(&l).collect()).unwrap_or_default();
    let mut failed = Vec::new();
    for path in photos {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        let start = Settings::default();
        assert!(hr::known(&path).is_none(), "{name}: measured already, start with an empty data folder");
        let session = Session::open_for(&path, &start).expect("open");
        let (small, factor) = session.preview_linear(EDGE);
        let measured = small.data.clone();
        // a second preparation takes the same highlights from memory
        let lit = session.with_highlights(small.clone(), factor);
        let again = session.with_highlights(small.clone(), factor);
        assert!(lit.data == again.data, "{name}: another picture the second time");
        // the older cameras open with the exact picture; it is their fast preview
        let classic = session.cal.is_classic();
        let fast = if classic {
            let base = session.ensure_spp(&start).expect("base");
            Preview::from_spp(&base, base.matrix(&session.cal), EDGE)
        } else {
            assert!(lit.data != measured, "{name}: nothing reconstructed");
            Preview::developed_at(lit.clone(), factor, &session.cal, &start, &path)
        };
        let without = (!classic).then(|| Preview::developed_at(small, factor, &session.cal, &start, &path));
        let shown_first = hr::shown(&path, &session.cal, &start);
        // everything of the fast preview before the exact base is there
        let evs = [0.0, -1.0, -2.0];
        let quick: Vec<Rgb16> = evs.map(|exposure| fast.render(&session.cal, &Settings { exposure, ..start.clone() })).into();
        let revealed = |v: f32| {
            let mut s = Settings { reveal: Reveal::HighlightReturn { film: false }, ..start.clone() };
            hr::set_own(&mut s, v);
            s
        };
        let quick_reveal: Vec<_> = (!classic).then(|| [0.0, 0.5, 1.0].map(|v| shares(&fast.render(&session.cal, &revealed(v))))).into_iter().flatten().collect();

        let base = session.ensure_spp(&start).expect("base");
        let exact = Preview::from_spp(&base, base.matrix(&session.cal), base.counts.width.max(base.counts.height));
        assert_eq!(exact.factor, 1);
        // clipped: what differs between measured and reconstructed; for the older cameras every bright place
        let white: Vec<bool> = if classic {
            quick[0].data.chunks(3).map(|p| p.iter().any(|v| *v > 62000)).collect()
        } else {
            lit.data.chunks(3).zip(measured.chunks(3)).map(|(a, b)| a != b).collect()
        };
        let share = 100.0 * white.iter().filter(|c| **c).count() as f64 / white.len() as f64;
        assert!(share > 0.1, "{name}: hardly anything clipped ({share} %)");
        for (ev, quick) in evs.iter().zip(&quick) {
            let full = exact.render(&session.cal, &Settings { exposure: *ev, ..start.clone() });
            let small = reduced(&full, full.width / quick.width);
            assert_eq!((small.width, small.height), (quick.width, quick.height), "{name}");
            let [lights, rest] = apart(quick, &small, &white);
            let before = without.as_ref().map(|p| apart(&p.render(&session.cal, &Settings { exposure: *ev, ..start.clone() }), &small, &white)[0]);
            eprintln!("{name} at {ev} EV: dE00 {lights:.2} in the {share:.1} % clipped (without the reconstruction {before:.2?}), {rest:.2} in the rest");
            if lights > LIGHTS || before.is_some_and(|b| lights > LEFT * b.max(1.0)) {
                failed.push(format!("{name} at {ev} EV: {lights:.2}, without the reconstruction {before:.2?}"));
            }
        }
        if classic {
            continue;
        }
        let fitted = Preview::from_spp(&base, base.matrix(&session.cal), EDGE);
        let exact_reveal = [0.0, 0.5, 1.0].map(|v| shares(&fitted.render(&session.cal, &revealed(v))));
        for ((v, a), b) in [0.0, 0.5, 1.0].iter().zip(&quick_reveal).zip(&exact_reveal) {
            eprintln!("{name} slider {v}: orange, blue, white {a:.2?} fast, {b:.2?} exact");
            if a.iter().zip(b).any(|(a, b)| (a - b).abs() > SHARES) {
                failed.push(format!("{name} picture of the slider at {v}: {a:?} against {b:?}"));
            }
        }
        let first = shown_first.expect("the first picture knows the strength");
        let last = hr::shown(&path, &session.cal, &start).expect("measured");
        eprintln!("{name}: automatic {:.3} at first, {:.3} exact", first.auto, last.auto);
        if (first.auto - last.auto).abs() > STRENGTH || first.too_bright != last.too_bright {
            failed.push(format!("{name}: automatic {first:?} against {last:?}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
