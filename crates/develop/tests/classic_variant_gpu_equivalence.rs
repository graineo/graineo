//! The output stage of the older Foveon cameras (Classic) in the variant "Foveon 2003" ([`develop::RenderVariant`]) on the
//! graphics card against the processor, by the criterion "visually indistinguishable"
//! ([`develop::visual_equivalence`]): finished image at full resolution, 8 bit and 16 bit fine. The variant's output
//! stage works on integer tables on both sides (tone table, 13-bit matrix, soft toe, curve table), so the
//! pictures are expected to agree to the last codes of the f32 steps before it. The warmth rides in the matrix; the
//! colour separation of the look is the one f32 step in it (`c_finish_2003`), checked at intensities 0, 0.5 and 1.
//!
//! Runs only when `GRAINEO_TEST_CLASSIC_PHOTOS` lists Classic X3F files (separated by `:`) and a graphics card is
//! there; otherwise skipped. Without `GRAINEO_DATA_DIR` the test program uses its own temporary data folder.

use develop::visual_equivalence::{compare, Verdict, LIMITS};
use develop::{RenderVariant, Settings};

#[test]
fn classic_2003_output_on_the_card_equals_the_processor() {
    let Some(list) = std::env::var_os("GRAINEO_TEST_CLASSIC_PHOTOS") else {
        eprintln!("GRAINEO_TEST_CLASSIC_PHOTOS not set, skipped");
        return;
    };
    if !develop::quattro_hi::gpu::available_for_test() {
        eprintln!("no graphics card, skipped");
        return;
    }
    let mut failed = Vec::new();
    for path in std::env::split_paths(&list) {
        assert!(develop::quattro::is_classic(&path), "{}: not a Classic file", path.display());
        let look = |amount: f32| Settings { variant: RenderVariant::Foveon2003, profile_amount: amount, ..Default::default() };
        let s = look(1.0);
        let mut session = develop::Session::open_for(&path, &s).expect("open");
        session.ensure_spp(&s).expect("base");
        let mut cpu8 = None;
        for amount in [1.0, 0.5, 0.0] {
            let s = look(amount);
            develop::sigma_out_gpu::suspend(true);
            let (c8, c16) = (session.render_full(&s).expect("exact base"), session.render_full_fine(&s).expect("exact base"));
            develop::sigma_out_gpu::suspend(false);
            assert!(develop::sigma_out_gpu::enabled(), "the output stage is not allowed on the card");
            let (g8, g16) = (session.render_full(&s).expect("exact base"), session.render_full_fine(&s).expect("exact base"));
            for (name, a, b) in [("8 bit", &c8, &g8), ("16 bit fine", &c16, &g16)] {
                let r = compare(a, b).expect("comparison");
                let verdict = r.verdict(&LIMITS);
                eprintln!("{} intensity {amount} {name}: {} | {}", path.display(), verdict.name(), r.line());
                if verdict == Verdict::Visible {
                    failed.push(format!("{} intensity {amount} {name}: {:?}", path.display(), r.violations(&LIMITS)));
                }
            }
            // without the colour separation (intensity 0) the stage is integer on both sides: the same codes
            if amount == 0.0 {
                assert_eq!(c8.data, g8.data, "{}: intensity 0 differs between the card and the processor", path.display());
            }
            if amount == 1.0 {
                cpu8 = Some(c8);
            }
        }
        let cpu8 = cpu8.expect("full intensity");
        // the variant looks different from the standard (the test would pass for two equal wrong pictures otherwise)
        let standard = Settings::default();
        develop::sigma_out_gpu::suspend(true);
        let plain = session.render_full(&standard).expect("exact base");
        develop::sigma_out_gpu::suspend(false);
        assert!(compare(&cpu8, &plain).expect("comparison").de_mean > 0.3, "{}: the variant changed nothing", path.display());
    }
    assert!(failed.is_empty(), "visible differences:\n{}", failed.join("\n"));
}
