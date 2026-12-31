//! The film simulation on a scene that stays on the card between output stage, film and look: the same picture as on the
//! way over the processor (`GRAINEO_RAW_LOOK_CARD=0`, which reads the scene and the film picture back), near the
//! processor's own film, and a crop is the same piece of the whole image, so that view and export match.
//!
//! The image is synthetic, written to a temporary folder. One test function: the environment and the film's compute path
//! are global to the process. Skipped without a card or without the film data.

use develop::{film, Rgb16, Settings};

const SIZE: [u32; 2] = [2701, 1803];

fn synthetic() -> std::path::PathBuf {
    let dir = sysdirs::temp_dir().join(format!("graineo-film-card-{}", sysdirs::process::id()));
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    let path = dir.join("synthetic.png");
    let [w, h] = SIZE;
    image::RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let texture = 12.0 * (x as f32 * 0.8).sin() * (y as f32 * 0.6).cos();
        let c = |v: f32| (v + texture).clamp(0.0, 255.0) as u8;
        image::Rgb([c(fx * 230.0), c(fy * 230.0), c(128.0 + 90.0 * (x as f32 / 60.0).sin() * (y as f32 / 45.0).cos())])
    })
    .save(&path)
    .unwrap();
    path
}

fn crop(img: &Rgb16, [x, y, w, h]: [usize; 4]) -> Rgb16 {
    let data = (y..y + h).flat_map(|yy| img.data[(yy * img.width + x) * 3..(yy * img.width + x + w) * 3].iter().copied()).collect();
    Rgb16 { width: w, height: h, data }
}

/// Mean and largest difference in 8-bit levels.
fn difference(a: &Rgb16, b: &Rgb16) -> (f64, f64) {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let d = || a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y) as f64 / 257.0);
    (d().sum::<f64>() / a.data.len() as f64, d().fold(0.0, f64::max))
}

/// Over the processor instead of on the card.
fn read_back(on: bool) {
    // SAFETY: the only test of this process; no other thread reads or writes the environment between the renderings
    unsafe {
        match on {
            true => std::env::set_var("GRAINEO_RAW_LOOK_CARD", "0"),
            false => std::env::remove_var("GRAINEO_RAW_LOOK_CARD"),
        }
    }
}

#[test]
fn film_on_the_card_is_the_film_of_the_processor_route() {
    rawdev::host::set(std::sync::Arc::new(library::engine_host::LibraryHost));
    if !film::film_available() || film::data_dir().is_none() || film::backend_name() != "wgpu" || rawdev::gpu::gpu_for_test().is_none() {
        eprintln!("no film data or no card, skipped");
        return;
    }
    let path = synthetic();
    let settings = |stock: &str| {
        let mut s = Settings { process: develop::process::CURRENT, exposure: 0.2, sharpen: 0.3, ..Settings::default().finished_start() };
        s.film = film::FilmSettings { active: true, stock: stock.into(), ..film::FilmSettings::default() };
        s
    };
    let blended = Settings { profile_amount: 0.6, vignette: -0.3, ..settings("fujifilm_velvia_100") };
    let region = [900, 500, 700, 500];
    let doc = rawdev::RawDoc::open(&path, &|| true).expect("opens").expect("not cancelled");
    for (name, s) in [("negative", settings("kodak_portra_400")), ("slide, 60 %", blended), ("black and white", settings("ilford_hp5_plus"))] {
        let views = || [("preview", doc.render_preview(&s)), ("crop", doc.render_region(&s, region).unwrap()), ("whole", doc.render_full(&s).unwrap())];
        let card = views();
        read_back(true);
        let over = views();
        read_back(false);
        film::set_backend(film::Backend::Cpu);
        let processor = views();
        film::set_backend(film::Backend::Auto);
        assert_eq!(film::backend_name(), "wgpu", "the card failed");
        for ((view, a), ((_, b), (_, c))) in card.iter().zip(over.iter().zip(&processor)) {
            let ((mean, worst), (cpu, _)) = (difference(a, b), difference(a, c));
            eprintln!("{name}, {view}: read back mean {mean:.5} largest {worst:.3}, processor mean {cpu:.4} (8-bit levels)");
            assert!(mean < 0.02, "{name}, {view}: mean {mean} against the way over the processor");
            assert!(cpu < 1.0, "{name}, {view}: mean {cpu} against the film on the processor");
        }
        let (mean, worst) = difference(&card[1].1, &crop(&card[2].1, region));
        let (before, _) = difference(&over[1].1, &crop(&over[2].1, region));
        eprintln!("{name}: crop against the whole image mean {mean:.5} largest {worst:.3} (read back: mean {before:.5})");
        assert!(mean < 0.02 + before, "{name}: crop and whole image differ, mean {mean}");
    }
    let _ = sysdirs::vfs::remove_dir_all(path.parent().unwrap());
}
