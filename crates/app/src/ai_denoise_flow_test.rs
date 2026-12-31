//! Neural denoising from end to end with a real RAW and the real network: who computes it, who waits, who never does.
//!
//! `GRAINEO_TEST_AI_FLOW=<RAW or X3F>` (a copy, nothing is written next to it), with the module `ai-denoise` installed
//! in the test's `GRAINEO_DATA_DIR`; skipped without. Alone in its process, because it counts runs of the network:
//! `cargo test --release -p graineo ai_denoise_flow -- --test-threads=1 --nocapture`

use std::time::Instant;

use rawdev::ai_denoise::{runs, MODULE_MISSING};

const LEVEL: u32 = 512;

fn difference(a: &image::RgbImage, b: &image::RgbImage) -> f64 {
    assert_eq!(a.dimensions(), b.dimensions());
    a.as_raw().iter().zip(b.as_raw()).map(|(x, y)| x.abs_diff(*y) as f64).sum::<f64>() / a.as_raw().len() as f64
}

#[test]
fn one_run_for_everybody_and_none_for_stored_previews() {
    let Some(path) = engine::env::var_os("GRAINEO_TEST_AI_FLOW").map(std::path::PathBuf::from).filter(|p| p.is_file()) else {
        eprintln!("skipped: GRAINEO_TEST_AI_FLOW not set");
        return;
    };
    rawdev::host::set(std::sync::Arc::new(library::engine_host::LibraryHost));
    rawdev::ai_denoise::install_sigma();
    assert!(rawdev::ai_denoise::module_ready(), "module ai-denoise not installed in {}", library::semantic::modules_folder().display());
    // photos of its own: earlier runs of the test may have left the first one's image on disk
    let dir = sysdirs::temp_dir().join(format!("graineo-ai-flow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ext = path.extension().unwrap().to_string_lossy().into_owned();
    let copy = |i: usize| {
        let p = dir.join(format!("photo-{i:02}.{ext}"));
        std::fs::copy(&path, &p).unwrap();
        p
    };
    let mut on = develop::Settings::default();
    on.raw.ai_denoise = 1.0;
    let off = engine::jobs::without_denoising(&on);

    // settings pasted onto many photos: no run of the network, no picture that lacks it
    for i in 0..5 {
        let p = copy(i);
        assert_eq!(crate::large_preview::render(&p, &on, LEVEL).err().as_deref(), Some(crate::large_preview::DENOISE_NOT_READY));
        assert_eq!(crate::photo_copy::develop_level(&p, &on, true, LEVEL, None, &engine::live::Cancel::new()).err().as_deref(), Some(crate::large_preview::DENOISE_NOT_READY));
    }
    // the grid shows the rest of the edit meanwhile, and the tile says that the denoising is missing
    let valid = engine::live::Counter::new(0);
    let key = valid.bump();
    let tiles = std::sync::Mutex::new(Vec::new());
    let images = vec![(1, 1, copy(5), on.clone(), None)];
    engine::jobs::run_inner(engine::jobs::Job::Thumbnails { images, latest: engine::live::Latest::new(key, valid.clone()), large: false, visible: true }, &|r| {
        if let engine::jobs::JobResult::Thumbnail { rgb: (w, h, _), lacks_ai, .. } = r {
            tiles.lock().unwrap().push((w > 0 && h > 0, lacks_ai));
        }
    });
    assert_eq!(*tiles.lock().unwrap(), [(true, true)]);
    assert_eq!(runs(), (0, 0));

    // an output waits for it; the stored preview and a second output take it from there
    let p = copy(0);
    let t = Instant::now();
    let out = crate::large_preview::render_output(&p, &on, LEVEL, &|| true).unwrap();
    let first = t.elapsed();
    let t = Instant::now();
    let stored = crate::large_preview::render(&p, &on, LEVEL).unwrap();
    eprintln!("ai flow: output {:.1} s, stored preview after it {:.1} s", first.as_secs_f32(), t.elapsed().as_secs_f32());
    assert_eq!(runs(), (1, 1));
    assert!(out == stored, "stored preview and output differ by {:.3}", difference(&out, &stored));
    let plain = crate::large_preview::render(&p, &off, LEVEL).unwrap();
    eprintln!("ai flow: with and without differ by {:.3} levels", difference(&out, &plain));
    assert!(difference(&out, &plain) > 0.0);

    // given up: at once, and the work done is not lost
    let p = copy(1);
    let begun = Instant::now();
    let r = crate::large_preview::render_output(&p, &on, LEVEL, &|| runs().0 < 2);
    eprintln!("ai flow: given up after {:.1} s: {:?}", begun.elapsed().as_secs_f32(), r.as_ref().err());
    assert!(r.is_err());
    assert_eq!(runs().1, 1);

    // module removed: outputs say so instead of handing out the picture without it
    let module = library::module::folder(&library::module::AI_DENOISE);
    let away = module.with_extension("away");
    std::fs::rename(&module, &away).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let r = crate::large_preview::render_output(&copy(2), &on, LEVEL, &|| true);
    std::fs::rename(&away, &module).unwrap();
    assert_eq!(r.err().as_deref(), Some(MODULE_MISSING));
    let _ = std::fs::remove_dir_all(&dir);
}
