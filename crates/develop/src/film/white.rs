//! Where a film ends: the brightness of the scene from which the picture (film with its paper, or the scanned film) shows
//! no more drawing. For the highlights brought back under a film ([`crate::highlight_return`]).
use super::*;

/// Searched range (EV above middle grey) and its step.
const REACH: f32 = 10.0;
const STEP: f32 = 0.125;
/// Remaining way to the brightest output (sRGB-encoded) that no longer shows as drawing: three steps of 8 bit.
const REST: f32 = 0.012;

fn grey(ev: f32) -> f32 {
    0.184 * ev.exp2()
}

/// Everything a flat grey depends on; grain, halos and the border do not move the end of the film.
fn key(fs: &FilmSettings) -> FilmSettings {
    let d = FilmSettings::default();
    FilmSettings {
        active: true, grain: 0.0, grain_size: d.grain_size, grain_model: d.grain_model, halation: 0.0, halation_radius: d.halation_radius,
        halation_type: d.halation_type, print_border: d.print_border, print_border_bottom: d.print_border_bottom, film_border: d.film_border,
        film_strip: d.film_strip, paper_white: d.paper_white, optics: d.optics, camera_blur_um: d.camera_blur_um, enlarger_blur: d.enlarger_blur,
        scanner_blur: d.scanner_blur, diffusion: d.diffusion, diffusion_amount: d.diffusion_amount, diffusion_enlarger: d.diffusion_enlarger,
        layer_exposure: d.layer_exposure, grain_balance: d.grain_balance, sensor_noise: None, ..fs.clone()
    }
}

static KNOWN: Mutex<Vec<(FilmSettings, Option<f32>)>> = Mutex::new(Vec::new());

/// [`white_level`] if it was computed before (cheap, for the interface). `Some(None)`: this film has none.
pub fn known_white_level(fs: &FilmSettings) -> Option<Option<f32>> {
    let k = key(fs);
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(f, _)| *f == k).map(|(_, v)| *v)
}

/// Scene-linear grey (middle grey 0.184) from which the film shows no more drawing; `None` where it cannot be computed or
/// the film still has drawing at the end of the searched range. Some 100 ms for a new film, then kept.
pub fn white_level(fs: &FilmSettings) -> Option<f32> {
    if let Some(v) = known_white_level(fs) {
        return v;
    }
    let k = key(fs);
    let n = (REACH / STEP) as usize;
    let encoded = |v: f32| 1.055 * v.powf(1.0 / 2.4) - 0.055;
    let steps: Vec<[f32; 3]> = (0..=n).map(|i| [encoded(grey(i as f32 * STEP)); 3]).collect();
    let white = color_response(&k, &steps).map_err(|e| eprintln!("film: end of the highlights: {e}")).ok().and_then(|out| end_of(&out));
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if known.len() >= 64 {
        known.remove(0);
    }
    known.push((k, white));
    white
}

/// The step from which the output `out` of rising greys stays within [`REST`] of its end; in between linear.
fn end_of(out: &[[f32; 3]]) -> Option<f32> {
    let light = |p: &[f32; 3]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    let last = light(out.last()?);
    let i = out.iter().rposition(|p| (last - light(p)).abs() > REST)?;
    if i + 2 >= out.len() {
        return None;
    }
    let (a, b) = ((last - light(&out[i])).abs(), (last - light(&out[i + 1])).abs());
    Some(grey((i as f32 + (a - REST) / (a - b).max(1e-6)) * STEP))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_is_where_the_rest_no_longer_shows() {
        // straight up to white at 3 EV
        let out: Vec<[f32; 3]> = (0..=80).map(|i| [(0.4 + 0.2 * i as f32 * STEP).min(1.0); 3]).collect();
        let ev = (end_of(&out).unwrap() / 0.184).log2();
        assert!((ev - (3.0 - REST / 0.2)).abs() < 0.02, "{ev}");
        assert_eq!(end_of(&out[..20]), None, "still rising at the end");
    }

    #[test]
    fn a_slide_ends_before_a_print_and_the_grain_does_not_matter() {
        if data_dir().is_none() {
            return;
        }
        let film = |id: &str| FilmSettings { active: true, stock: id.into(), ..FilmSettings::default() };
        let (slide, print) = (white_level(&film("fujifilm_velvia_100")), white_level(&film("kodak_portra_400")));
        eprintln!("slide {slide:?}, print {print:?}");
        assert!(slide.unwrap() > 0.4 && print.unwrap() > slide.unwrap());
        assert!(known_white_level(&FilmSettings { grain: 0.7, halation: 2.0, ..film("kodak_portra_400") }).is_some());
    }
}
