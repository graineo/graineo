//! Fill Light for the other cameras (1.9.3, `rawdev::fill_light`): on a synthetic backlit scene (a dark room with
//! texture next to a bright window) the dark side is lifted strongly and the window stays; the card computes what the
//! processor computes (whole image, crops, a card too small for the whole image); crops at full resolution and the
//! fitted preview read the same field (no jump when zooming in).
//!
//! The image is synthetic, written to a temporary folder. One test function: the card's budget is global to the process.

use develop::{Rgb16, Settings};

fn backlit_jpeg(w: u32, h: u32) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("graineo-fill-light-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("backlit-{w}x{h}.jpg"));
    if !path.exists() {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let window = (0.6..0.9).contains(&fx) && (0.15..0.6).contains(&fy);
            let c = |v: f32| v.clamp(0.0, 255.0) as u8;
            if window {
                image::Rgb([c(235.0 + 10.0 * fy), c(240.0), c(250.0 - 20.0 * fy)])
            } else {
                // a dark room: a wooden texture, a little warmer than gray
                let t = 8.0 * (x as f32 / 23.0).sin() * (y as f32 / 17.0).cos();
                image::Rgb([c(38.0 + t), c(30.0 + t), c(24.0 + t)])
            }
        });
        img.save(&path).unwrap();
    }
    path
}

fn open(path: &std::path::Path) -> rawdev::RawDoc {
    rawdev::RawDoc::open(path, &|| true).expect("opens").expect("not cancelled")
}

fn render(path: &std::path::Path, s: &Settings) -> (Rgb16, &'static str) {
    pools::card::with_purpose(pools::card::Purpose::Export, || {
        let w = pools::compute_path::Watch::start();
        let img = open(path).render_full(s).expect("renders");
        let o = w.finish();
        (img, o.path())
    })
}

/// Mean 16-bit value of the rectangle (all channels).
fn mean(img: &Rgb16, [x, y, w, h]: [usize; 4]) -> f64 {
    let mut sum = 0f64;
    for yy in y..y + h {
        for v in &img.data[(yy * img.width + x) * 3..(yy * img.width + x + w) * 3] {
            sum += *v as f64;
        }
    }
    sum / (w * h * 3) as f64
}

fn crop(img: &Rgb16, [x, y, w, h]: [usize; 4]) -> Rgb16 {
    let data = (y..y + h).flat_map(|yy| img.data[(yy * img.width + x) * 3..(yy * img.width + x + w) * 3].iter().copied()).collect();
    Rgb16 { width: w, height: h, data }
}

fn report(what: &str, a: &Rgb16, b: &Rgb16) -> (u16, f64) {
    let worst = a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
    let r = develop::visual_equivalence::compare(a, b).expect("same size");
    eprintln!("{what}: at most {worst}/65535; ΔE00 mean {:.5} max {:.4}", r.de_mean, r.de_max);
    (worst, r.de_max)
}

#[test]
fn fill_light_for_other_cameras() {
    rawdev::host::set(std::sync::Arc::new(library::engine_host::LibraryHost));
    let path = backlit_jpeg(3000, 2000);
    let base = Settings { process: develop::process::CURRENT, ..Settings::default().finished_start() };
    let lit = Settings { fill_light: 1.0, ..base.clone() };
    let dark = Settings { fill_light: -2.0, ..base.clone() };
    let room = [300, 800, 600, 600];
    let window = [2000, 500, 500, 500];

    // the effect, on the processor
    pools::set_gpu_allowed(false);
    let (plain, _) = render(&path, &base);
    let (cpu, where_) = render(&path, &lit);
    assert_eq!(where_, "cpu");
    let (r0, r1) = (mean(&plain, room), mean(&cpu, room));
    let (w0, w1) = (mean(&plain, window), mean(&cpu, window));
    eprintln!("room {r0:.0} → {r1:.0}, window {w0:.0} → {w1:.0}");
    assert!(r1 > 1.5 * r0, "the dark room is lifted strongly: {r0} → {r1}");
    assert!((w1 - w0).abs() < 0.02 * w0, "the window stays: {w0} → {w1}");

    // − darkens the room gently (at most about 1.6 EV, nothing crushed), the window stays
    let (cpu_dark, _) = render(&path, &dark);
    let (r2, w2) = (mean(&cpu_dark, room), mean(&cpu_dark, window));
    eprintln!("fill light −2: room {r0:.0} → {r2:.0}, window {w0:.0} → {w2:.0}");
    assert!(r2 < 0.85 * r0 && r2 > 0.4 * r0, "the room is darkened gently: {r0} → {r2}");
    assert!((w2 - w0).abs() < 0.02 * w0, "the window stays at −2: {w0} → {w2}");

    // a crop at full resolution and the fitted preview read the same field as the whole image
    let doc = open(&path);
    let r = [1500, 400, 900, 700];
    let c = doc.render_region(&lit, r).expect("crop");
    let (worst, _) = report("crop against the whole image (processor)", &crop(&cpu, r), &c);
    assert!(worst <= 2, "crop: worst {worst}");
    let preview = doc.render_preview(&lit);
    let k = 3000.0 / preview.width as f64;
    let pr = [(room[0] as f64 / k) as usize, (room[1] as f64 / k) as usize, (room[2] as f64 / k) as usize, (room[3] as f64 / k) as usize];
    let rp = mean(&preview, pr);
    eprintln!("room in the preview {rp:.0}, at full resolution {r1:.0}");
    assert!((rp - r1).abs() < 0.03 * r1, "preview and full resolution: {rp} vs {r1}");
    pools::set_gpu_allowed(true);

    if rawdev::gpu::gpu_for_test().is_none() {
        eprintln!("no GPU, card comparison skipped");
        return;
    }
    // the card against the processor: whole image, a preview stage, crops on a card too small for the whole image
    let (card, where_) = render(&path, &lit);
    assert_eq!(where_, "card", "whole image on the card");
    let (worst, de) = report("card against processor", &cpu, &card);
    assert!(worst <= 64 && de < 0.1, "card: worst {worst}, ΔE00 max {de}");
    let (card_dark, where_) = render(&path, &dark);
    assert_eq!(where_, "card", "−2 on the card");
    let (worst, de) = report("−2: card against processor", &cpu_dark, &card_dark);
    assert!(worst <= 64 && de < 0.1, "−2 card: worst {worst}, ΔE00 max {de}");
    let st = doc.preview_stage(&lit);
    let on_card = doc.render_stage_gpu(&st, &lit).expect("preview on the card");
    let (worst, de) = report("preview: card against processor", &doc.render_stage(&st, &lit), &on_card);
    assert!(worst <= 64 && de < 0.1, "preview: worst {worst}, ΔE00 max {de}");
    let book = pools::gpu_ledger::process_book();
    let budget = book.budget();
    book.set_card_budget(200 << 20, true);
    let (bands, where_) = render(&path, &lit);
    let small = open(&path);
    let rects = [[0, 0, 700, 500], [1234, 777, 901, 613]];
    let crops: Vec<Rgb16> = rects.iter().map(|&r| small.render_region(&lit, r).expect("crop")).collect();
    book.set_card_budget(budget, true);
    assert_eq!(where_, "card", "in bands");
    let (worst, _) = report("bands against the whole image on the card", &card, &bands);
    assert!(worst <= 2, "bands: worst {worst}");
    for (r, c) in rects.iter().zip(&crops) {
        let (worst, _) = report(&format!("crop {r:?} against the whole image on the card"), &crop(&card, *r), c);
        assert!(worst <= 2, "crop {r:?}: worst {worst}");
    }
}
