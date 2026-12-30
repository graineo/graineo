//! Halation and DIR couplers (sums of Gaussians) of the film: the graphics card gives the picture of the processor.
//!
//! A small synthetic picture with fine texture, hard edges and lights far above white goes through the whole film chain on
//! both paths, without grain, for a fitted view (small sigmas) and at full resolution (sigmas on the reduced grid).
//! Compared is the mean difference away from the border: the two paths cut and mirror their kernels a little differently,
//! which shows at the hard edges of the lamps (and did so before the blurs were bundled); a Gaussian that is missing or
//! weighted wrongly changes the mean by ten levels and more. Skipped without a card or without the film data.

use develop::film::{self, FilmSettings};
use develop::look::Geo;
use develop::Linear;

const SIZE: [usize; 2] = [700, 560];
const BORDER: usize = 140;

fn picture() -> Linear {
    let [w, h] = SIZE;
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let texture = 1.0 + 0.4 * ((x as f32 * 0.9).sin() * (y as f32 * 0.7).cos());
            let mut v = [0.18 * texture, 0.12 * texture, 0.08 * texture];
            if (x / 35 + y / 35) % 2 == 0 {
                v = [0.02, 0.05, 0.11];
            }
            // lamps in the middle and at the border
            if x % 140 < 6 && y % 98 < 6 {
                v = [14.0, 11.0, 7.0];
            }
            data.extend(v);
        }
    }
    Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data, detail: None }
}

#[test]
fn card_and_processor_blur_the_film_alike() {
    if !film::film_available() || film::data_dir().is_none() {
        eprintln!("no film data, skipped");
        return;
    }
    if film::backend_name() != "wgpu" {
        eprintln!("no graphics card, skipped");
        return;
    }
    let scene = picture();
    let mut bad = Vec::new();
    for stock in ["kodak_portra_400", "kodak_vision3_500t", "fujifilm_velvia_100", "ilford_hp5_plus"] {
        for (halation, radius) in [(1.0, 1.0), (3.0, 2.0), (0.0, 1.0)] {
            for scale in [1.0, 3.0] {
                let fs = FilmSettings { active: true, stock: stock.into(), grain: 0.0, halation, halation_radius: radius, ..FilmSettings::default() };
                let geo = || Geo { full_w: 6000, full_h: 4000, off_x: 1200, off_y: 720, scale, camera: 0, detail: None };
                film::set_backend(film::Backend::Cpu);
                let cpu = film::develop(&scene, &fs, geo()).unwrap();
                film::set_backend(film::Backend::Auto);
                assert_eq!(film::backend_name(), "wgpu", "the card failed");
                let card = film::develop(&scene, &fs, geo()).unwrap();
                let inside = |i: usize| (BORDER..SIZE[0] - BORDER).contains(&(i / 3 % SIZE[0])) && (BORDER..SIZE[1] - BORDER).contains(&(i / 3 / SIZE[0]));
                let diff = || cpu.data.iter().zip(&card.data).enumerate().filter(|(i, _)| inside(*i)).map(|(_, (a, b))| a.abs_diff(*b) as f64 / 257.0);
                let (mean, max) = (diff().sum::<f64>() / diff().count() as f64, diff().fold(0.0, f64::max));
                let case = format!("{stock}, halation {halation} radius {radius}, scale {scale}: mean {mean:.4}, largest {max:.3} (8-bit levels)");
                eprintln!("{case}");
                if mean > 0.4 {
                    bad.push(case);
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
