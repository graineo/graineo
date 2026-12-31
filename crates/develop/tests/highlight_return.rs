//! Too bright highlights brought back ([`develop::highlight_return`]) on real photos:
//! - the card draws the same picture as the processor (visually indistinguishable, 8 bit, 16 bit fine, wide gamut),
//! - a crop equals its part of the whole picture, the fitted view equals the reduced whole picture,
//! - under a film the automatic changes nothing, a value of one's own acts more with every step and alike in every view,
//! - edits from before the slider render bit for bit as without it,
//! - the picture of the slider held with ⌥ is the same on the card and on the processor, also under a film, and turns from
//!   orange to blue,
//! - the measurement is the same whatever the edit it is first asked for with.
//!
//! Runs only when `GRAINEO_TEST_RETURN_PHOTOS` lists Merrill or Quattro X3F files with too bright highlights (separated by
//! `:`); `cargo test -p develop --features spp-gpu --test highlight_return`.

use develop::highlight_return as hr;
use develop::session::Preview;
use develop::visual_equivalence::{compare, Verdict, LIMITS};
use develop::{Rgb16, Session, Settings};
use std::path::PathBuf;

fn photos() -> Vec<PathBuf> {
    develop::highlight_rebuild::set_enabled_merrill(true);
    develop::highlight_rebuild::set_enabled_quattro(true);
    std::env::var_os("GRAINEO_TEST_RETURN_PHOTOS").map(|l| std::env::split_paths(&l).collect()).unwrap_or_default()
}

fn own(v: f32) -> Settings {
    let mut s = Settings::default();
    hr::set_own(&mut s, v);
    s
}

fn on<T>(card: bool, f: impl FnOnce() -> T) -> T {
    develop::sigma_out_gpu::suspend(!card);
    let before = develop::sigma_out_gpu::card_runs();
    let r = f();
    let ran = develop::sigma_out_gpu::card_runs() - before;
    develop::sigma_out_gpu::suspend(false);
    assert!(card == (ran > 0), "card {card} but {ran} card runs");
    r
}

/// The parts run one after another: the switch between card and processor is one for the whole program.
#[test]
fn highlights_brought_back() {
    for path in photos() {
        let mut session = Session::open_for(&path, &Settings::default()).expect("open");
        card_equals_processor(&mut session);
        every_view_shows_the_same(&mut session);
        a_film_takes_a_value_of_ones_own(&mut session);
        older_edits_stay(&mut session);
        the_picture_of_the_slider(&mut session);
    }
}

fn card_equals_processor(session: &mut Session) {
    if !develop::quattro_hi::gpu::available_for_test() {
        eprintln!("no graphics card, skipped");
        return;
    }
    let name = session.path.display().to_string();
    let quattro = session.cal.is_quattro();
    let mut sets = vec![
        ("auto", Settings::default()),
        ("half", own(0.5)),
        ("full", own(1.0)),
        ("full, exposure +1", Settings { exposure: 1.0, ..own(1.0) }),
        ("full, exposure -0.5, highlights -1, saturation", Settings { exposure: -0.5, highlight: -1.0, saturation: 0.3, ..own(1.0) }),
    ];
    // a Merrill in black and white always takes the processor
    if quattro {
        sets.push(("full, black and white", Settings { monochrome: true, ..own(1.0) }));
    }
    let mut failed = Vec::new();
    for (what, s) in &sets {
        let plain = Settings { highlight_return: own(0.0).highlight_return, ..s.clone() };
        let before = on(false, || session.render_full(&plain).expect("exact base"));
        let (cpu8, cpu16) = on(false, || (session.render_full(s).expect("exact base"), session.render_full_fine(s).expect("exact base")));
        let (card8, card16) = on(true, || (session.render_full(s).expect("exact base"), session.render_full_fine(s).expect("exact base")));
        eprintln!("{name} {what}: changes the picture by dE00 {:.3}", compare(&before, &cpu8).expect("comparison").de_mean);
        assert!(*what != "full" || before.data != cpu8.data, "{name} {what}: nothing changed");
        for (kind, a, b) in [("8 bit", &cpu8, &card8), ("16 bit", &cpu16, &card16)] {
            let r = compare(a, b).expect("comparison");
            eprintln!("{name} {what} {kind}: {} | {}", r.verdict(&LIMITS).name(), r.line());
            if r.verdict(&LIMITS) == Verdict::Visible {
                failed.push(format!("{what} {kind}: {:?}", r.violations(&LIMITS)));
            }
        }
        if !s.monochrome {
            // the other steps differ by up to 0.0006 (Highlights with saturation); a quarter step of 8 bit holds them all
            let wide = |session: &mut Session, s: &Settings| session.render_full_wide(s, true).expect("wide").expect("wide output").data;
            let mut worst = |s: &Settings| {
                let (cpu, card) = (on(false, || wide(session, s)), on(true, || wide(session, s)));
                cpu.iter().zip(&card).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
            };
            let (with, without) = (worst(s), worst(&plain));
            eprintln!("{name} {what} wide: largest difference {with:.5}, without the return {without:.5}");
            assert!(with < without.max(0.001) * 1.05, "{name} {what}: wide output differs by {with}, without the return by {without}");
        }
    }
    assert!(failed.is_empty(), "{name}: visible differences:\n{}", failed.join("\n"));
}

fn reduced(img: &Rgb16, k: usize) -> Rgb16 {
    let (w, h) = (img.width / k, img.height / k);
    let mean = |x: usize, y: usize, c: usize| ((0..k * k).map(|i| u64::from(img.data[((y * k + i / k) * img.width + x * k + i % k) * 3 + c])).sum::<u64>() / (k * k) as u64) as u16;
    Rgb16 { width: w, height: h, data: (0..w * h * 3).map(|i| mean(i / 3 % w, i / 3 / w, i % 3)).collect() }
}

fn every_view_shows_the_same(session: &mut Session) {
    let name = session.path.display().to_string();
    let s = own(1.0);
    let full = session.render_full(&s).expect("exact base");
    let [w, h] = session.size();
    for region in [[w / 3, h / 4, 500, 400], [w - 300, 0, 300, 700]] {
        let crop = session.render_region(&s, region).expect("exact base");
        let part = develop::local::crop(&full, region);
        let worst = crop.data.iter().zip(&part.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        assert!(worst <= 257, "{name}: crop {region:?} differs from the whole picture by {worst}");
    }
    let base = session.ensure_spp(&s).expect("base");
    let p = Preview::from_spp(&base, base.matrix(&session.cal), 2400);
    let off = own(0.0);
    let (with, without) = (compare(&p.render(&session.cal, &s), &reduced(&full, p.factor)), compare(&p.render(&session.cal, &off), &reduced(&session.render_full(&off).expect("exact base"), p.factor)));
    let (with, without) = (with.expect("comparison").de_mean, without.expect("comparison").de_mean);
    eprintln!("{name}: fitted view against the reduced whole picture dE00 {with:.3}, without the return {without:.3}");
    assert!(with < without + 0.15, "{name}: {with} against {without}");
}

/// Negative on paper, slide, black and white.
fn a_film_takes_a_value_of_ones_own(session: &mut Session) {
    let name = session.path.display().to_string();
    let [w, h] = session.size();
    for stock in ["kodak_portra_400", "fujifilm_velvia_100", "kodak_trix_400"] {
        // without grain, so that the pictures compare
        let film = develop::film::FilmSettings { active: true, stock: stock.into(), grain: 0.0, ..Default::default() };
        let with = |s: Settings| Settings { film: film.clone(), ..s };
        let off = session.render_full(&with(own(0.0))).expect("exact base");
        assert!(off.data == session.render_full(&with(Settings::default())).expect("exact base").data, "{name} {stock}: the automatic acts under a film");
        develop::film::white_level(&film);
        let shown = hr::shown(&session.path, &session.cal, &with(own(0.0))).expect("known");
        assert_eq!(shown.auto, 0.0);
        let (half, full) = (session.render_full(&with(own(0.5))).expect("exact base"), session.render_full(&with(own(1.0))).expect("exact base"));
        let moved = |a: &Rgb16| compare(&off, a).expect("comparison").de_mean;
        let (half_moved, full_moved) = (moved(&half), moved(&full));
        eprintln!("{name} {stock}: too bright {}, changes dE00 {half_moved:.4} at 50, {full_moved:.4} at 100", shown.too_bright);
        assert!(shown.too_bright || full_moved < 0.01, "{name} {stock}: locked although it acts");
        assert!(!shown.too_bright || full.data != off.data, "{name} {stock}: usable without an effect");
        assert!(full_moved >= half_moved);
        let region = [w / 3, h / 4, 500, 400];
        let part = compare(&session.render_region(&with(own(1.0)), region).expect("exact base"), &develop::local::crop(&full, region)).expect("comparison").de_mean;
        let base = session.ensure_spp(&with(own(1.0))).expect("base");
        let p = Preview::from_spp(&base, base.matrix(&session.cal), 2400);
        let fitted = |s: Settings, whole: &Rgb16| compare(&p.render(&session.cal, &with(s)), &reduced(whole, p.factor)).expect("comparison").de_mean;
        let (view, plain) = (fitted(own(1.0), &full), fitted(own(0.0), &off));
        eprintln!("{name} {stock}: crop dE00 {part:.4}, fitted view {view:.3}, without the return {plain:.3}");
        // the film bends the highlights once more than the camera curve, so means over pixels differ a little more
        assert!(part < 0.1 && view < plain + 0.25);
    }
}

fn older_edits_stay(session: &mut Session) {
    let name = session.path.display().to_string();
    let old = Settings { process: develop::process::V21, exposure: 0.4, highlight: -0.5, ..Settings::default() };
    let off = Settings { process: develop::process::CURRENT, highlight_return: own(0.0).highlight_return, ..old.clone() };
    assert_eq!(hr::choice(&old), None);
    assert!(session.render_full(&old).expect("exact base").data == session.render_full(&off).expect("exact base").data, "{name}: an older edit changed");
    let found = hr::known(&session.path).expect("measured");
    eprintln!("{name}: strength {:.3}, top 2^{:.2}, grey 2^{:.2}, guessed places {}", found.strength, found.top, found.grey_top, found.trust.is_some());
}

/// The picture of the slider: card and processor within a step of 8 bit, colours by value, the same under a film, and the
/// photo itself untouched by having looked.
fn the_picture_of_the_slider(session: &mut Session) {
    let name = session.path.display().to_string();
    let shown = |s: Settings| Settings { reveal: develop::reveal::Reveal::HighlightReturn { film: false }, ..s };
    let film = |stock: &str, s: Settings| Settings { film: develop::film::FilmSettings { active: true, stock: stock.into(), ..Default::default() }, ..s };
    // shares of orange, blue and white in the picture
    let shares = |img: &Rgb16| {
        let near = |p: &[u16], c: [f32; 3]| p.iter().zip(c).all(|(v, c)| (f32::from(*v) / 65535.0 - c).abs() < 0.12);
        let n = img.data.len() as f32 / 300.0;
        [[1.0, 0.55, 0.08], [0.16, 0.5, 1.0], [1.0; 3]].map(|c| img.data.chunks(3).filter(|p| near(p, c)).count() as f32 / n)
    };
    let before = session.render_full(&own(0.5)).expect("exact base");
    // a black and white film of a Merrill is exposed from the layers, always on the processor
    let from_layers = !session.cal.is_quattro();
    for (what, wrap, card) in [("plain", None, true), ("colour film", Some("kodak_portra_400"), true), ("black and white film", Some("kodak_trix_400"), !from_layers)] {
        let mut last: Option<[f32; 3]> = None;
        for value in [Some(0.0), None, Some(0.5), Some(1.0)] {
            let s = value.map_or_else(Settings::default, own);
            let s = shown(match wrap { Some(stock) => film(stock, s), None => s });
            let cpu = on(false, || session.render_full(&s).expect("exact base"));
            let [orange, blue, white] = shares(&cpu);
            eprintln!("{name} {what} {value:?}: orange {orange:.2} %, blue {blue:.2} %, white {white:.2} %");
            if card && develop::quattro_hi::gpu::available_for_test() {
                let gpu = on(true, || session.render_full(&s).expect("exact base"));
                let off = cpu.data.iter().zip(&gpu.data).filter(|(a, b)| a.abs_diff(**b) > 257).count() as f32 / cpu.data.len() as f32;
                assert!(off < 1e-4, "{name} {what} {value:?}: {off} of the values differ");
            }
            match value {
                Some(v) if v == 0.0 => assert!(blue == 0.0 || blue < 0.01, "nothing is brought back at 0"),
                Some(v) if v == 1.0 => assert!(orange == 0.0, "{name} {what}: orange {orange} is left at 100"),
                _ => {}
            }
            if let (Some(l), Some(_)) = (last, value) {
                assert!(blue >= l[1] - 0.01 && (value == Some(1.0) || (white - l[2]).abs() < 0.5), "{name} {what}: more comes back with every step");
            }
            if value.is_some() {
                last = Some([orange, blue, white]);
            }
        }
    }
    assert!(session.render_full(&own(0.5)).expect("exact base").data == before.data, "{name}: looking changed the photo");
}
