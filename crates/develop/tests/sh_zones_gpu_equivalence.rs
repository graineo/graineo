//! Shadows/Highlights of process 5 (an added zone curve on the tone equalizer's mask, [`develop::sh_zones`]) in the
//! Sigma output stage on the graphics card against the processor, by the criterion "visually indistinguishable"
//! ([`develop::visual_equivalence`]): finished image at full resolution, 8 bit and 16 bit fine, Shadows up, Highlights
//! down and both, alone and with a tone equalizer zone. The card must really have done the work (no fall back to the
//! processor), and the sliders must change the picture (the test would pass for two equal wrong pictures otherwise).
//!
//! Runs only when `GRAINEO_TEST_MERRILL_PHOTOS`, `GRAINEO_TEST_QUATTRO_PHOTOS` and/or `GRAINEO_TEST_CLASSIC_PHOTOS`
//! list X3F files (separated by `:`) and a graphics card is there; otherwise skipped. Merrill needs the card feature of
//! the base: `cargo test -p develop --features spp-gpu --test sh_zones_gpu_equivalence`.

use develop::visual_equivalence::{compare, Verdict, LIMITS};
use develop::Settings;

fn photos(var: &str) -> Vec<std::path::PathBuf> {
    std::env::var_os(var).map(|l| std::env::split_paths(&l).collect()).unwrap_or_default()
}

#[test]
fn shadows_highlights_on_the_card_equal_the_processor() {
    check(&Settings::default(), &["GRAINEO_TEST_MERRILL_PHOTOS", "GRAINEO_TEST_QUATTRO_PHOTOS", "GRAINEO_TEST_CLASSIC_PHOTOS"]);
}

/// Black and white (process 6), exposed up so that dark photos have highlights too. Without Merrill: its grey base always
/// takes the processor.
#[test]
fn shadows_highlights_in_black_and_white_equal_the_processor() {
    let photos = ["GRAINEO_TEST_QUATTRO_PHOTOS", "GRAINEO_TEST_CLASSIC_PHOTOS"];
    check(&Settings { monochrome: true, exposure: 1.5, ..Default::default() }, &photos);
    check(&Settings { monochrome: true, exposure: 1.5, mix: [0.0, 0.0, 1.0], ..Default::default() }, &photos);
}

fn check(standard: &Settings, vars: &[&str]) {
    let list: Vec<_> = vars.iter().copied().flat_map(photos).collect();
    if list.is_empty() {
        eprintln!("no photos set, skipped");
        return;
    }
    if !develop::quattro_hi::gpu::available_for_test() {
        eprintln!("no graphics card, skipped");
        return;
    }
    let mut failed = Vec::new();
    for path in list {
        let mut session = develop::Session::open_for(&path, standard).expect("open");
        session.ensure_spp(standard).expect("base");
        let mut render = |s: &Settings, card: bool| {
            develop::sigma_out_gpu::suspend(!card);
            let before = develop::sigma_out_gpu::card_runs();
            let r = (session.render_full(s).expect("exact base"), session.render_full_fine(s).expect("exact base"));
            let ran = develop::sigma_out_gpu::card_runs() - before;
            develop::sigma_out_gpu::suspend(false);
            assert!(card == (ran > 0), "{}: card {card} but {ran} card runs", path.display());
            r
        };
        let plain8 = render(standard, false).0;
        let sets = [
            ("shadows +1", Settings { shadow: 1.0, ..standard.clone() }),
            ("highlights -1", Settings { highlight: -1.0, ..standard.clone() }),
            ("shadows +2 highlights -2", Settings { shadow: 2.0, highlight: -2.0, ..standard.clone() }),
            ("highlights +1.5", Settings { highlight: 1.5, ..standard.clone() }),
            (
                "both with tone equalizer",
                Settings { shadow: 1.0, highlight: -1.0, tone_eq: develop::tone_eq::ToneEq { amount: 0.5, ..Default::default() }, ..standard.clone() },
            ),
        ];
        for (name, s) in &sets {
            let (cpu8, cpu16) = render(s, false);
            let (card8, card16) = render(s, true);
            for (kind, a, b) in [("8 bit", &cpu8, &card8), ("16 bit fine", &cpu16, &card16)] {
                let r = compare(a, b).expect("comparison");
                let verdict = r.verdict(&LIMITS);
                eprintln!("{} {name} {kind}: {} | {}", path.display(), verdict.name(), r.line());
                if verdict == Verdict::Visible {
                    failed.push(format!("{} {name} {kind}: {:?}", path.display(), r.violations(&LIMITS)));
                }
            }
            let change = compare(&cpu8, &plain8).expect("comparison").de_mean;
            eprintln!("{} {name}: dE00 against neutral {change:.2}", path.display());
            assert!(change > 0.1, "{} {name}: the sliders changed nothing", path.display());
        }
    }
    assert!(failed.is_empty(), "visible differences:\n{}", failed.join("\n"));
}
