//! The film grain of a picture rendered smaller than the photo (fitted view, stored previews) is as strong as the grain
//! of the full-resolution render (export) averaged down to the same size.
//!
//! A flat patch goes through the whole film chain at full resolution and at `scale` full pixels per pixel; compared is
//! the standard deviation of L*. Skipped without the film data.

use develop::film::{self, FilmSettings};
use develop::look::Geo;
use develop::Linear;

/// Width of a full picture: the pixel size on the film is that of a Merrill photo.
const FULL: usize = 4704;
/// Size of the patch at full resolution, divisible by every scale of the tests.
const PATCH: usize = 720;

fn patch(edge: usize, value: f32) -> Linear {
    Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: edge, height: edge, data: vec![value; edge * edge * 3], detail: None }
}

fn lstar(y: f64) -> f64 {
    if y > 0.008856 { 116.0 * y.cbrt() - 16.0 } else { 903.3 * y }
}

/// Mean and standard deviation of L* of the picture averaged down by `k` in linear light, without a border.
fn grain(img: &develop::Rgb16, k: usize) -> (f64, f64) {
    let w = img.width / k;
    let border = 24 / k + 4;
    let mut v = Vec::new();
    for y in border..w - border {
        for x in border..w - border {
            let mut sum = 0.0;
            for dy in 0..k {
                for dx in 0..k {
                    let p = &img.data[((y * k + dy) * img.width + x * k + dx) * 3..][..3];
                    let c = |i: usize| graineo_color::srgb_decode(p[i] as f32 / 65535.0) as f64;
                    sum += 0.2126 * c(0) + 0.7152 * c(1) + 0.0722 * c(2);
                }
            }
            v.push(lstar(sum / (k * k) as f64));
        }
    }
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    (mean, (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (v.len() - 1) as f64).sqrt())
}

/// Grain of the small render divided by the one of the full render averaged down, and the difference of the mean L*.
fn ratio(fs: &FilmSettings, ev: f32, k: usize) -> (f64, f64) {
    let value = 0.184 * 2f32.powf(ev);
    let at = |scale: usize| Geo { full_w: FULL, full_h: FULL * 2 / 3, off_x: 1200, off_y: 720, scale: scale as f32, camera: 0, detail: None };
    let full = film::develop(&patch(PATCH, value), fs, at(1)).unwrap();
    let small = film::develop(&patch(PATCH / k, value), fs, at(k)).unwrap();
    let ((mean_full, full), (mean_small, small)) = (grain(&full, k), grain(&small, 1));
    eprintln!("{} {:4} {} size {} ev {ev:+} scale {k}: averaged down {full:.2}, small {small:.2}, ratio {:.2}, mean L* {mean_full:.1} / {mean_small:.1}", fs.stock, film::backend_name(), film::grain_model(fs), fs.grain_size, small / full);
    (small / full, mean_small - mean_full)
}

fn settings(stock: &str, model: &str) -> FilmSettings {
    FilmSettings { active: true, stock: stock.into(), grain_model: model.into(), ..FilmSettings::default() }
}

#[test]
fn reduced_render_has_the_grain_of_the_export() {
    if !film::film_available() || film::data_dir().is_none() {
        eprintln!("no film data, skipped");
        return;
    }
    let mut bad = Vec::new();
    for backend in [film::Backend::Cpu, film::Backend::Auto] {
        film::set_backend(backend);
        // fast and fine black-and-white film, colour negative, slide film; both grain models
        for stock in ["kodak_trix_400", "fujifilm_acros_100_ii", "kodak_portra_400", "fujifilm_velvia_100"] {
            for model in [film::GRAIN_FILM, film::GRAIN_EVEN] {
                for size in [1.0, 2.0] {
                    let fs = FilmSettings { grain_size: size, ..settings(stock, model) };
                    for k in [2, 3, 4, 6] {
                        let (r, mean) = ratio(&fs, 0.0, k);
                        if (r - 1.0).abs() > 0.12 || mean.abs() > 0.5 {
                            bad.push(format!("{stock} {model} size {size} scale {k}: {r:.2}, {mean:+.2} L*"));
                        }
                    }
                }
            }
        }
    }
    film::set_backend(film::Backend::Auto);
    assert!(bad.is_empty(), "{bad:#?}");
}
