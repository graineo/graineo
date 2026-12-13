//! Finished images (JPEG …) on the graphics card (1.9.2): the output stage with the contrast of finished images in the
//! card's kernels, and – for a card whose budget is too small for the whole image (Issue #20, a 2-GB card) – the output
//! stage in bands and windows and the noise reduction in bands. Each against the processor (the reference) and against
//! the whole image on the card; a card that silently drops its work falls back to the processor.
//!
//! The image is synthetic (gradients, a pattern, fine noise), written to a temporary folder. One test function: the
//! card's budget is global to the process.

use develop::{Rgb16, Settings};

fn synthetic_jpeg(w: u32, h: u32) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("graineo-finished-card-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("synthetic-{w}x{h}.jpg"));
    if !path.exists() {
        let mut seed = 0x2545_f491_u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 31) as f32 - 15.0
        };
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let p = 128.0 + 90.0 * (x as f32 / 60.0).sin() * (y as f32 / 45.0).cos();
            let c = |v: f32| v.clamp(0.0, 255.0) as u8;
            // a bright corner (contrast towards white) and deep shadows
            let lift = if fx > 0.8 && fy < 0.2 { 120.0 } else if fx < 0.15 { -90.0 } else { 0.0 };
            image::Rgb([c(fx * 230.0 + lift + noise()), c(fy * 230.0 + lift + noise()), c(p + lift + noise())])
        });
        img.save(&path).unwrap();
    }
    path
}

fn open(path: &std::path::Path) -> rawdev::RawDoc {
    let doc = rawdev::RawDoc::open(path, &|| true).expect("opens").expect("not cancelled");
    assert!(doc.finished);
    doc
}

/// The whole image on a fresh document (nothing cached from another path), and where it computed.
fn render(path: &std::path::Path, s: &Settings) -> (Rgb16, &'static str) {
    pools::card::with_purpose(pools::card::Purpose::Export, || {
        let w = pools::compute_path::Watch::start();
        let img = open(path).render_full(s).expect("renders");
        let o = w.finish();
        if o.path() != "card" {
            eprintln!("computed on {} ({})", o.path(), o.reason_keys());
        }
        (img, o.path())
    })
}

fn report(what: &str, a: &Rgb16, b: &Rgb16) -> (u16, f64) {
    let worst = a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
    let differing = a.data.iter().zip(&b.data).filter(|(x, y)| x != y).count();
    let r = develop::visual_equivalence::compare(a, b).expect("same size");
    eprintln!("{what}: {differing} of {} values differ, at most by {worst}/65535; ΔE00 mean {:.5} max {:.4}", a.data.len(), r.de_mean, r.de_max);
    (worst, r.de_max)
}

fn crop(img: &Rgb16, [x, y, w, h]: [usize; 4]) -> Rgb16 {
    let data = (y..y + h).flat_map(|yy| img.data[(yy * img.width + x) * 3..(yy * img.width + x + w) * 3].iter().copied()).collect();
    Rgb16 { width: w, height: h, data }
}

#[test]
fn finished_images_on_the_card_match_the_processor() {
    // decoded as the program does (the library's host; without it the engine's own decoder of the browser)
    rawdev::host::set(std::sync::Arc::new(library::engine_host::LibraryHost));
    if rawdev::gpu::gpu_for_test().is_none() {
        eprintln!("no GPU, skipped");
        return;
    }
    let path = synthetic_jpeg(3000, 2000);
    // process 1: Shadows/Highlights on the luminance map (the grid a window carries); the current process: the tone
    // equalizer; contrast both ways
    let legacy = Settings { exposure: 0.4, contrast: 0.5, shadow: 0.4, highlight: -0.5, vibrance: 0.2, ..Settings::default().finished_start() };
    let mut current = Settings { process: develop::process::CURRENT, exposure: -0.2, contrast: -0.4, shadow: 0.3, highlight: -0.3, saturation: 0.1, ..Settings::default().finished_start() };
    current.raw.whites = 0.2;
    current.raw.blacks = -0.1;
    let mut noisy = Settings { process: develop::process::CURRENT, contrast: 0.3, ..Settings::default().finished_start() };
    noisy.raw.nr_luma = 40.0;
    noisy.raw.nr_color = 50.0;
    let book = pools::gpu_ledger::process_book();
    // open the device (sets the card's budget)
    drop(render(&path, &legacy));
    let budget = book.budget();
    for (name, s) in [("process 1", &legacy), ("current process", &current), ("noise reduction", &noisy)] {
        pools::set_gpu_allowed(false);
        let (cpu, where_) = render(&path, s);
        pools::set_gpu_allowed(true);
        assert_eq!(where_, "cpu", "{name}: reference");
        let (card, where_) = render(&path, s);
        assert_eq!(where_, "card", "{name}: whole image");
        let (worst, de) = report(&format!("{name}: card against processor"), &cpu, &card);
        assert!(worst <= 64 && de < 0.1, "{name}: card against processor: worst {worst}, ΔE00 max {de}");
        // a card of 200 MB: the whole image (6 MP) does not fit; bands (output, noise reduction) and windows (crops) do
        book.set_card_budget(200 << 20, true);
        assert!(!rawdev::gpu::whole_fits(3000 * 2000));
        let (bands, where_) = render(&path, s);
        let doc = open(&path);
        let rects = [[0, 0, 700, 500], [1234, 777, 901, 613], [2400, 1500, 600, 500]];
        let crops: Vec<Rgb16> = rects.iter().map(|&r| doc.render_region(s, r).expect("crop")).collect();
        book.set_card_budget(budget, true);
        assert_eq!(where_, "card", "{name}: in bands");
        let (worst, de) = report(&format!("{name}: bands against the whole image on the card"), &card, &bands);
        assert!(worst <= 2 && de < 0.02, "{name}: bands: worst {worst}, ΔE00 max {de}");
        for (r, c) in rects.iter().zip(&crops) {
            let worst = crop(&card, *r).data.iter().zip(&c.data).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
            eprintln!("{name}: crop {r:?} against the whole image on the card: at most {worst}/65535");
            assert!(worst <= 2, "{name}: crop {r:?}: worst {worst}");
        }
    }
    // the card drops its work without a word: every part falls back to the processor
    book.set_card_budget(200 << 20, true);
    pools::set_discard_gpu_work(true);
    let (dropped, _) = render(&path, &noisy);
    pools::set_discard_gpu_work(false);
    book.set_card_budget(budget, true);
    pools::set_gpu_allowed(false);
    let (cpu, _) = render(&path, &noisy);
    pools::set_gpu_allowed(true);
    let (worst, _) = report("dropped card work against processor", &cpu, &dropped);
    assert!(worst <= 64, "dropped card work: worst {worst}");
}
