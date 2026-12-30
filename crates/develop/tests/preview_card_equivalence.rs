//! The fast preview of a Sigma photo (own pipeline) on the card against the processor, 8 bit and wide gamut: "Lichter
//! zurückholen" at every kind of value, its picture held with ⌥, and the other steps this output stage has. Under a film
//! the processor computes the exposure; there two renderings in a row must be the same.
//!
//! Runs only when `GRAINEO_TEST_LIGHTS_PHOTOS` lists Merrill or Quattro X3F files (separated by `:`);
//! `cargo test -p develop --features spp-gpu --test preview_card_equivalence -- --nocapture`.

use develop::highlight_return as hr;
use develop::reveal::Reveal;
use develop::session::Preview;
use develop::sigma_out_gpu::{card_runs, suspend};
use develop::visual_equivalence::{compare, Verdict, LIMITS};
use develop::{Session, Settings};
use std::time::Instant;

fn on<T>(card: bool, f: impl FnOnce() -> T) -> T {
    suspend(!card);
    let before = card_runs();
    let r = f();
    let ran = card_runs() - before;
    suspend(false);
    assert!(card == (ran > 0), "card {card} but {ran} card runs");
    r
}

fn own(v: f32) -> Settings {
    let mut s = Settings::default();
    hr::set_own(&mut s, v);
    s
}

#[test]
fn the_fast_preview_is_the_same_on_the_card() {
    develop::highlight_rebuild::set_enabled_merrill(true);
    develop::highlight_rebuild::set_enabled_quattro(true);
    let photos: Vec<_> = std::env::var_os("GRAINEO_TEST_LIGHTS_PHOTOS").map(|l| std::env::split_paths(&l).collect()).unwrap_or_default();
    let mut failed = Vec::new();
    for path in photos {
        if !develop::quattro_hi::gpu::available_for_test() {
            eprintln!("no graphics card, skipped");
            return;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        let start = Settings::default();
        let session = Session::open_for(&path, &start).expect("open");
        let cal = &session.cal;
        let (small, factor) = session.preview_linear(develop::detail_stats::MEASURE_EDGE);
        let rebuilt = Preview::developed_at(session.with_highlights(small.clone(), factor), factor, cal, &start, &path);
        let measured = Preview::developed_at(small, factor, cal, &start, &path);
        let half = own(0.5);
        let sets = vec![
            ("0", own(0.0)),
            ("auto", start.clone()),
            ("50", half.clone()),
            ("100", own(1.0)),
            ("100 held", Settings { reveal: Reveal::HighlightReturn { film: false }, ..own(1.0) }),
            ("50, exposure, contrast, Highlights, Shadows", Settings { exposure: -0.7, contrast: 0.4, highlight: -1.0, shadow: 0.8, ..half.clone() }),
            ("50, fill light, saturation, vibrance", Settings { fill_light: 0.6, saturation: 0.3, vibrance: 0.4, ..half.clone() }),
            ("50, dehaze, temperature, neutral highlights", Settings { dehaze: 0.4, wb_temp: 0.3, highlight_neutralize: 0.7, ..half.clone() }),
            ("50, black and white", Settings { monochrome: true, ..half.clone() }),
        ];
        for (kind, preview) in [("rebuilt", &rebuilt), ("as measured", &measured)] {
            for (what, s) in &sets {
                let (cpu, card) = (on(false, || preview.render(cal, s)), on(true, || preview.render(cal, s)));
                assert!(cpu.data.iter().any(|v| *v > 5000), "{name} {what}: nothing in the picture");
                let r = compare(&cpu, &card).expect("comparison");
                eprintln!("{name} {kind} {what}: {} | {}", r.verdict(&LIMITS).name(), r.line());
                if r.verdict(&LIMITS) == Verdict::Visible {
                    failed.push(format!("{name} {kind} {what}: {:?}", r.violations(&LIMITS)));
                }
                if s.monochrome || s.reveal != Reveal::Off {
                    continue;
                }
                let wide = || preview.render_wide(cal, s).expect("wide").expect("wide output").data;
                let (cpu, card) = (on(false, wide), on(true, wide));
                let worst = cpu.iter().zip(&card).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                let mean = cpu.iter().zip(&card).map(|(a, b)| f64::from((a - b).abs())).sum::<f64>() / cpu.len() as f64;
                eprintln!("{name} {kind} {what} wide: largest difference {worst:.5}, mean {mean:.7}");
                // single pixels in deep shadows may take the next entry of the integer tone table (measured: up to 0.007, mean
                // 0.0000004)
                if worst > 0.01 || mean > 0.000002 {
                    failed.push(format!("{name} {kind} {what} wide: {worst}, mean {mean}"));
                }
            }
        }
        let film = develop::film::FilmSettings { active: true, stock: "kodak_portra_400".into(), grain: 0.0, ..Default::default() };
        let filmed = Settings { film, ..half.clone() };
        let first = rebuilt.render(cal, &filmed);
        assert!(first.data == rebuilt.render(cal, &filmed).data, "{name}: another picture under the film the second time");
        for (card, what) in [(true, "card"), (false, "processor")] {
            suspend(!card);
            rebuilt.render(cal, &half);
            let t = Instant::now();
            for i in 1..=10 {
                std::hint::black_box(rebuilt.render(cal, &own(0.5 + 0.03 * i as f32)));
            }
            eprintln!("{name}: {:.1} ms a picture while the slider moves ({what})", t.elapsed().as_secs_f64() * 100.0);
        }
        suspend(false);
    }
    assert!(failed.is_empty(), "visible differences:\n{}", failed.join("\n"));
}
