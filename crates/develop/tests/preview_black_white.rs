//! Black and white of a Sigma photo: the fast preview must be as bright as the exact base it is replaced by, also with
//! another white balance and another layer mix, and under a black-and-white film.
//!
//! Runs only when `GRAINEO_TEST_LIGHTS_PHOTOS` lists X3F files (separated by `:`);
//! `cargo test --release -p develop --features spp-gpu --test preview_black_white -- --nocapture`.

use develop::session::Preview;
use develop::{Session, Settings};

/// Largest allowed difference of the mean brightness (0…255).
const LIMIT: f64 = 2.5;

fn mean(img: &develop::Rgb16) -> f64 {
    img.data.iter().map(|v| *v as f64).sum::<f64>() / img.data.len() as f64 / 257.0
}

#[test]
fn the_black_and_white_preview_is_as_bright_as_the_exact_picture() {
    let photos: Vec<_> = std::env::var_os("GRAINEO_TEST_LIGHTS_PHOTOS").map(|l| std::env::split_paths(&l).collect()).unwrap_or_default();
    let mut failed = Vec::new();
    for path in photos {
        let bw = Settings { monochrome: true, ..Settings::default() };
        let mut film = bw.clone();
        film.film.active = true;
        film.film.stock = "ilford_hp5_plus".into();
        film.film.grain = 0.0;
        let sets = [
            ("black and white", bw.clone()),
            ("bottom layer", Settings { mix: [1.0, 0.0, 0.0], ..bw.clone() }),
            ("top layer", Settings { mix: [0.0, 0.0, 1.0], ..bw.clone() }),
            ("shade", Settings { white_balance: Some("Shade".into()), ..bw.clone() }),
            ("film", film),
        ];
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        for (what, s) in sets {
            let session = Session::open_for(&path, &s).expect("open");
            let cal = &session.cal;
            if cal.is_classic() {
                break; // the older cameras never show the own preview in black and white: the exact base is there at once
            }
            let (small, factor) = session.preview_linear(develop::detail_stats::MEASURE_EDGE);
            let fast = mean(&Preview::developed_at(session.with_highlights(small, factor), factor, cal, &s, &path).render(cal, &s));
            let base = session.ensure_spp(&s).expect("exact base");
            let exact = mean(&Preview::from_spp(&base, cal.output_matrix(&s), develop::detail_stats::MEASURE_EDGE).render(cal, &s));
            eprintln!("{name} {what}: preview {fast:.2}, exact {exact:.2}");
            if (fast - exact).abs() > LIMIT {
                failed.push(format!("{name} {what}: {fast:.2} instead of {exact:.2}"));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
