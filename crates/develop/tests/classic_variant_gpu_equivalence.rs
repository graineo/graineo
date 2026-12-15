//! The output stage of the older Foveon cameras (Classic) in the variant "Foveon 2003" ([`develop::RenderVariant`]) on the
//! graphics card against the processor, by the criterion "visually indistinguishable"
//! ([`develop::visual_equivalence`]): finished image at full resolution, 8 bit and 16 bit fine. The variant's output
//! stage works on integer tables on both sides (tone table, 13-bit matrix, soft toe, curve table), so the
//! pictures are expected to agree to the last codes of the f32 steps before it.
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
        let s = Settings { variant: RenderVariant::Foveon2003, ..Default::default() };
        let mut session = develop::Session::open_for(&path, &s).expect("open");
        session.ensure_spp(&s).expect("base");
        develop::sigma_out_gpu::suspend(true);
        let cpu8 = session.render_full(&s);
        let cpu16 = session.render_full_fine(&s);
        develop::sigma_out_gpu::suspend(false);
        assert!(develop::sigma_out_gpu::enabled(), "the output stage is not allowed on the card");
        let card8 = session.render_full(&s);
        let card16 = session.render_full_fine(&s);
        for (name, a, b) in [("8 bit", &cpu8, &card8), ("16 bit fine", &cpu16, &card16)] {
            let r = compare(a, b).expect("comparison");
            let verdict = r.verdict(&LIMITS);
            eprintln!("{} {name}: {} | {}", path.display(), verdict.name(), r.line());
            if verdict == Verdict::Visible {
                failed.push(format!("{} {name}: {:?}", path.display(), r.violations(&LIMITS)));
            }
        }
        // the variant looks different from the standard (the test would pass for two equal wrong pictures otherwise)
        let standard = Settings::default();
        develop::sigma_out_gpu::suspend(true);
        let plain = session.render_full(&standard);
        develop::sigma_out_gpu::suspend(false);
        assert!(compare(&cpu8, &plain).expect("comparison").de_mean > 0.3, "{}: the variant changed nothing", path.display());
    }
    assert!(failed.is_empty(), "visible differences:\n{}", failed.join("\n"));
}
