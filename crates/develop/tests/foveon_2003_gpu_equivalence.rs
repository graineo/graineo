//! The look "Foveon 2003" of Merrill and Quattro ([`develop::foveon_2003`]) in the output stage on the graphics card
//! against the processor, by the criterion "visually indistinguishable" ([`develop::visual_equivalence`]): finished
//! image at full resolution, 8 bit and 16 bit fine, at full and half intensity. Also: intensity 0 is the standard's
//! picture bit for bit on both ways, and the look changes the picture (the test would pass for two equal wrong pictures
//! otherwise).
//!
//! Runs only when `GRAINEO_TEST_MERRILL_PHOTOS` and/or `GRAINEO_TEST_QUATTRO_PHOTOS` list X3F files (separated by `:`)
//! and a graphics card is there; otherwise skipped. Without `GRAINEO_DATA_DIR` the test program uses its own temporary
//! data folder. Merrill needs the card feature of the base: `cargo test -p develop --features spp-gpu --test
//! foveon_2003_gpu_equivalence`.

use develop::visual_equivalence::{compare, Verdict, LIMITS};
use develop::{RenderVariant, Settings};

fn photos(var: &str) -> Vec<std::path::PathBuf> {
    std::env::var_os(var).map(|l| std::env::split_paths(&l).collect()).unwrap_or_default()
}

#[test]
fn foveon_2003_look_on_the_card_equals_the_processor() {
    let list: Vec<_> = photos("GRAINEO_TEST_MERRILL_PHOTOS").into_iter().chain(photos("GRAINEO_TEST_QUATTRO_PHOTOS")).collect();
    if list.is_empty() {
        eprintln!("GRAINEO_TEST_MERRILL_PHOTOS / GRAINEO_TEST_QUATTRO_PHOTOS not set, skipped");
        return;
    }
    if !develop::quattro_hi::gpu::available_for_test() {
        eprintln!("no graphics card, skipped");
        return;
    }
    let mut failed = Vec::new();
    for path in list {
        assert!(!develop::quattro::is_classic(&path), "{}: a Classic file has its own chain", path.display());
        let standard = Settings::default();
        let look = |amount: f32| Settings { variant: RenderVariant::Foveon2003, profile_amount: amount, ..Default::default() };
        let mut session = develop::Session::open_for(&path, &standard).expect("open");
        session.ensure_spp(&standard).expect("base");
        // the look is no part of the base: the same base serves every intensity
        assert_eq!(look(1.0).spp_key(&path), standard.spp_key(&path));
        let mut render = |s: &Settings, card: bool| {
            develop::sigma_out_gpu::suspend(!card);
            let r = (session.render_full(s).expect("exact base"), session.render_full_fine(s).expect("exact base"));
            develop::sigma_out_gpu::suspend(false);
            r
        };
        assert!(develop::sigma_out_gpu::enabled(), "the output stage is not allowed on the card");
        let plain = [render(&standard, false), render(&standard, true)];
        // intensity 0: the standard picture, bit for bit, on the processor and on the card
        let zero = [render(&look(0.0), false), render(&look(0.0), true)];
        for (card, (a, b)) in plain.iter().zip(&zero).enumerate() {
            assert_eq!(a.0.data, b.0.data, "{}: intensity 0 is not the standard (8 bit, card {card})", path.display());
            assert_eq!(a.1.data, b.1.data, "{}: intensity 0 is not the standard (16 bit, card {card})", path.display());
        }
        let plain8 = &plain[0].0;
        for amount in [1.0, 0.5] {
            let s = look(amount);
            let (cpu8, cpu16) = render(&s, false);
            let (card8, card16) = render(&s, true);
            for (name, a, b) in [("8 bit", &cpu8, &card8), ("16 bit fine", &cpu16, &card16)] {
                let r = compare(a, b).expect("comparison");
                let verdict = r.verdict(&LIMITS);
                eprintln!("{} intensity {amount} {name}: {} | {}", path.display(), verdict.name(), r.line());
                if verdict == Verdict::Visible {
                    failed.push(format!("{} intensity {amount} {name}: {:?}", path.display(), r.violations(&LIMITS)));
                }
            }
            let change = compare(&cpu8, plain8).expect("comparison").de_mean;
            eprintln!("{} intensity {amount}: dE00 against the standard {change:.2}", path.display());
            assert!(change > if amount == 1.0 { 0.5 } else { 0.2 }, "{}: the look changed nothing at {amount}", path.display());
        }
    }
    assert!(failed.is_empty(), "visible differences:\n{}", failed.join("\n"));
}
