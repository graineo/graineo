//! Register of the Edit panel's sliders that can be favourites ([`crate::favorites`]): a stable English id → a
//! function that draws the slider on the photo's settings, its reset and the photo kinds it exists for. The original
//! place in its section and the section "Favoriten" both draw a slider through [`draw`], so both are the same control
//! (same value, range, help card, double-click reset, ⇧ fine steps).
//!
//! The ids are stored in `settings.json` (`sliderFavorites`): never rename one. A slider that exists for one kind of
//! photo only (Sigma or other cameras) keeps its id; [`Entry::available`] hides it for the other kind.

use develop::Settings;
use eframe::egui;
use egui::Color32;
use rawdev::RawFacts;

use crate::lr;

/// Draws the slider of an entry: `doc` is the RAW of a non-Sigma photo, `None` for Sigma. Returns: changed.
type Draw = fn(&mut egui::Ui, &mut Settings, Option<&RawFacts>) -> bool;
/// Sets the value(s) of an entry back to neutral.
type Reset = fn(&mut Settings, Option<&RawFacts>);

/// Which photos have the slider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum For {
    Both,
    Sigma,
    Raw,
}

/// A slider of the register.
pub struct Entry {
    /// stable id (`<section key>.<slider>`)
    pub id: &'static str,
    /// German name (translation key), as at its original place
    pub label: &'static str,
    /// German title of its section (translation key), for menus
    pub section: &'static str,
    pub kind: For,
    draw: Draw,
    reset: Reset,
    /// shown before the name in the section "Favoriten" when the name alone is ambiguous there (e.g. "Betrag",
    /// "Rot"): a German translation key, usually its group
    pub group: Option<&'static str>,
    /// does the photo have the slider now (beyond [`For`]), e.g. the B&W mix only in black and white
    when: fn(&Settings, Option<&RawFacts>) -> bool,
}

fn always(_: &Settings, _: Option<&RawFacts>) -> bool {
    true
}
fn colour(s: &Settings, _: Option<&RawFacts>) -> bool {
    !s.monochrome
}
fn mono(s: &Settings, _: Option<&RawFacts>) -> bool {
    s.monochrome
}
fn xtrans(_: &Settings, doc: Option<&RawFacts>) -> bool {
    doc.is_some_and(|d| d.xtrans())
}

impl Entry {
    /// Does the photo have the slider (kind of camera and its own condition)?
    pub fn shown_for(&self, s: &Settings, doc: Option<&RawFacts>) -> bool {
        self.available(doc.is_some()) && (self.when)(s, doc)
    }

    /// Does the slider exist for this photo (`raw`: non-Sigma)?
    pub fn available(&self, raw: bool) -> bool {
        match self.kind {
            For::Both => true,
            For::Sigma => !raw,
            For::Raw => raw,
        }
    }
}

/// Value ranges shared by the tone sliders and histogram dragging.
pub(crate) fn tone_range(region: lr::HistRegion, raw: bool) -> std::ops::RangeInclusive<f64> {
    match (region, raw) {
        (lr::HistRegion::Exposure, true) => -5.0..=5.0,
        (lr::HistRegion::Exposure, false) => -3.0..=3.0,
        (_, true) => -1.0..=1.0,
        (_, false) => -2.0..=2.0,
    }
}

/// Apply a histogram adjustment with the same limits and RAW-kernel transition as the sliders.
pub(crate) fn histogram_adjust(s: &mut Settings, region: lr::HistRegion, raw: bool, delta: f64) {
    let range = tone_range(region, raw);
    let was_neutral = s.shadow == 0.0 && s.highlight == 0.0;
    if region != lr::HistRegion::Exposure && delta != 0.0 {
        develop::process::shadows_highlights_touched(s, was_neutral);
    }
    let value = match region {
        lr::HistRegion::Shadows => &mut s.shadow,
        lr::HistRegion::Exposure => &mut s.exposure,
        lr::HistRegion::Highlights => &mut s.highlight,
    };
    *value = (*value + delta).clamp(*range.start(), *range.end());
}

/// Slider in percent (−100 … +100) for a field −1 … +1 (other cameras, `crs:` units).
fn pct(ui: &mut egui::Ui, label: &str, v: &mut f64, hint: &str, grad: Option<[Color32; 2]>) -> bool {
    pct_range(ui, label, v, hint, grad, -1.0..=1.0)
}

fn pct_range(ui: &mut egui::Ui, label: &str, v: &mut f64, hint: &str, grad: Option<[Color32; 2]>, range: std::ops::RangeInclusive<f64>) -> bool {
    let mut x = (*v * 100.0).round();
    let percent = (*range.start() * 100.0)..=(*range.end() * 100.0);
    let r = match grad {
        Some(g) => lr::slider_gradient(ui, label, &mut x, percent, 0.0, 1.0, hint, g),
        None => lr::slider_hint(ui, label, &mut x, percent, 0.0, 1.0, hint),
    };
    if r {
        *v = x / 100.0;
    }
    r
}

fn pct32(ui: &mut egui::Ui, label: &str, v: &mut f32, hint: &str, grad: Option<[Color32; 2]>) -> bool {
    let mut x = *v as f64;
    let r = pct(ui, label, &mut x, hint, grad);
    if r {
        *v = x as f32;
    }
    r
}

/// Slider on an `f32` field.
#[allow(clippy::too_many_arguments)]
fn f32_slider(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f64>, default: f64, step: f64, hint: &str, grad: Option<[Color32; 2]>) -> bool {
    let mut x = *v as f64;
    let r = match grad {
        Some(g) => lr::slider_gradient(ui, label, &mut x, range, default, step, hint, g),
        None => lr::slider_hint(ui, label, &mut x, range, default, step, hint),
    };
    if r {
        *v = x as f32;
    }
    r
}

/// Draw `add` locked while there is a `reason` (the slider keeps its place, dimmed, and says why: [`lr::locked`]).
fn locked(ui: &mut egui::Ui, reason: Option<String>, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    lr::locked(ui, reason.as_deref(), add)
}

// --- white balance -----------------------------------------------------------------------------

fn wb_temperature(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let Some(doc) = doc else {
        return f32_slider(ui, "Temperatur", &mut s.wb_temp, -1.0..=1.0, 0.0, 0.01, "− kühler, + wärmer", Some(lr::GRADIENT_TEMP));
    };
    // Moving one slider switches to "Eigener"; the other number keeps the exact current value.
    let (t, g) = doc.temp_tint(s);
    if doc.finished {
        // relative as in common photo apps for JPEG: −100 … +100
        let mut rt = rawdev::wb::relative_from(t, g).0.round() as f64;
        let r = lr::slider_gradient(ui, "Temperatur", &mut rt, -100.0..=100.0, 0.0, 1.0, "Relativ: − kühler (blau), + wärmer (gelb)", lr::GRADIENT_TEMP);
        if r {
            s.raw.wb_mode = "custom".into();
            s.raw.temperature = rawdev::wb::relative_to(rt as f32, 0.0).0;
            s.raw.tint = g;
        }
        r
    } else {
        // values beyond the usual track (as shot up to 50000 K) stay as they are; the knob sits at the edge
        let mut tv = t as f64;
        let r = lr::slider_gradient(ui, "Temperatur", &mut tv, 2000.0..=12000.0, doc.as_shot.0 as f64, 50.0, "Farbtemperatur in Kelvin: kleiner kühler (blau), größer wärmer (gelb)", lr::GRADIENT_TEMP);
        if r {
            s.raw.wb_mode = "custom".into();
            s.raw.temperature = tv as f32;
            s.raw.tint = g;
        }
        r
    }
}

fn wb_tint(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let Some(doc) = doc else {
        return f32_slider(ui, "Tönung", &mut s.wb_tint, -1.0..=1.0, 0.0, 0.01, "− grüner, + magenta – z. B. gegen den Merrill-Grünstich in Hauttönen", Some(lr::GRADIENT_TINT));
    };
    let (t, g) = doc.temp_tint(s);
    if doc.finished {
        let mut rg = rawdev::wb::relative_from(t, g).1.round() as f64;
        let r = lr::slider_gradient(ui, "Tönung", &mut rg, -100.0..=100.0, 0.0, 1.0, "− grüner, + magenta", lr::GRADIENT_TINT);
        if r {
            s.raw.wb_mode = "custom".into();
            s.raw.temperature = t;
            s.raw.tint = rawdev::wb::relative_to(0.0, rg as f32).1;
        }
        r
    } else {
        let mut gv = g.round() as f64;
        let r = lr::slider_gradient(ui, "Tönung", &mut gv, -150.0..=150.0, doc.as_shot.1.round() as f64, 1.0, "− grüner, + magenta", lr::GRADIENT_TINT);
        if r {
            s.raw.wb_mode = "custom".into();
            s.raw.temperature = t;
            s.raw.tint = gv as f32;
        }
        r
    }
}

fn reset_wb_temperature(s: &mut Settings, doc: Option<&RawFacts>) {
    match doc {
        // other cameras: temperature and tint belong to one white balance ("Eigener"); back to its default mode
        Some(_) => s.raw.wb_mode = develop::settings::RawAdjust::default().wb_mode,
        None => s.wb_temp = 0.0,
    }
}

fn reset_wb_tint(s: &mut Settings, doc: Option<&RawFacts>) {
    match doc {
        Some(_) => s.raw.wb_mode = develop::settings::RawAdjust::default().wb_mode,
        None => s.wb_tint = 0.0,
    }
}

// --- tone ----------------------------------------------------------------------------------------

fn exposure(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    match doc {
        Some(_) => lr::slider_gradient(ui, "Belichtung", &mut s.exposure, tone_range(lr::HistRegion::Exposure, true), 0.0, 0.01, "In Blendenstufen, linear vor der Tonkurve", lr::GRADIENT_EXPOSURE),
        None => lr::slider_gradient(ui, "Belichtung", &mut s.exposure, tone_range(lr::HistRegion::Exposure, false), 0.0, 0.05, "In Blendenstufen – verschiebt die Tonkurve der Kamera", lr::GRADIENT_EXPOSURE),
    }
}

/// With a film, its curve replaces the camera's tone curve: contrast (and with Sigma highlights and shadows) have no
/// effect then.
fn contrast(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::film_curve(s);
    locked(ui, lock, |ui| match doc {
        Some(_) => pct(ui, "Kontrast", &mut s.contrast, "Steilheit der Tonkurve in den Mitteltönen", None),
        None => lr::slider(ui, "Kontrast", &mut s.contrast, -2.0..=2.0, 0.0, 0.05),
    })
}

fn highlights(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    match doc {
        Some(_) => shadows_highlights(s, |s| pct_range(ui, "Lichter", &mut s.highlight, "Helle Bildbereiche örtlich abdunkeln (−) oder aufhellen (+)", None, tone_range(lr::HistRegion::Highlights, true))),
        None => {
            let lock = crate::lock_reason::film_curve(s);
            locked(ui, lock, |ui| shadows_highlights(s, |s| lr::slider(ui, "Lichter", &mut s.highlight, tone_range(lr::HistRegion::Highlights, false), 0.0, 0.05)))
        }
    }
}

fn highlight_return(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    crate::highlight_return_ui::slider(ui, s)
}

/// Shadows or Highlights moved by `slider`: an edit of version 3 or later with both at 0 takes the current kernels ([`develop::process::shadows_highlights_touched`]).
fn shadows_highlights(s: &mut Settings, slider: impl FnOnce(&mut Settings) -> bool) -> bool {
    let was_neutral = s.shadow == 0.0 && s.highlight == 0.0;
    let changed = slider(s);
    if changed {
        develop::process::shadows_highlights_touched(s, was_neutral);
    }
    changed
}

fn shadows(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    match doc {
        Some(_) => shadows_highlights(s, |s| pct_range(ui, "Tiefen", &mut s.shadow, "Dunkle Bildbereiche örtlich aufhellen (+) oder abdunkeln (−)", None, tone_range(lr::HistRegion::Shadows, true))),
        None => {
            let lock = crate::lock_reason::film_curve(s);
            locked(ui, lock, |ui| shadows_highlights(s, |s| lr::slider(ui, "Tiefen", &mut s.shadow, tone_range(lr::HistRegion::Shadows, false), 0.0, 0.05)))
        }
    }
}

/// Whites and blacks: other cameras before their tone curve; Sigma as the end points of its tone curve
/// (`develop::tone_levels`), which the film curve replaces (dimmed with film, as contrast).
fn whites(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let lock = if doc.is_some() { None } else { crate::lock_reason::film_curve(s) };
    locked(ui, lock, |ui| pct32(ui, "Weiß", &mut s.raw.whites, "Weißpunkt: hellste Töne heller (+) oder zurückgenommen (−)", None))
}

fn blacks(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let lock = if doc.is_some() { None } else { crate::lock_reason::film_curve(s) };
    locked(ui, lock, |ui| pct32(ui, "Schwarz", &mut s.raw.blacks, "Schwarzpunkt: tiefste Töne heller (+) oder satter (−)", None))
}

fn fill_light(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    f32_slider(ui, "Fill Light (Retinex)", &mut s.fill_light, -2.0..=2.0, 0.0, 0.05, "Hebt dunkle Bildteile lokal an, Lichter bleiben", None)
}

// --- presence ------------------------------------------------------------------------------------

fn dehaze(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    match doc {
        Some(_) => pct32(ui, "Dunst entfernen", &mut s.dehaze, "Dunst herausrechnen, negativ: hinzufügen", None),
        None => f32_slider(ui, "Dunst entfernen", &mut s.dehaze, -1.0..=1.0, 0.0, 0.01, "Dunst herausrechnen, negativ: hinzufügen", None),
    }
}

/// Shown 0 … 100 for every camera (as the noise sliders); stored 0 … 1.
fn sky_protect(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let d = f64::from(develop::dehaze::SKY_PROTECT_DEFAULT) * 100.0;
    scaled(ui, "Himmel schützen", &mut s.sky_protect, 100.0, 0.0..=100.0, d.round(), 1.0, "Dichten Dunst und Himmel schonen", None)
}

/// Vibrance and saturation do nothing on a monochrome photo.
fn vibrance(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::colour_only(s);
    locked(ui, lock, |ui| match doc {
        Some(_) => pct32(ui, "Dynamik", &mut s.vibrance, "Hebt blasse Farben stärker an als kräftige", Some(lr::GRADIENT_SAT)),
        None => f32_slider(ui, "Dynamik", &mut s.vibrance, -1.0..=1.0, 0.0, 0.01, "Hebt blasse Farben stärker an als kräftige", Some(lr::GRADIENT_SAT)),
    })
}

fn saturation(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::colour_only(s);
    locked(ui, lock, |ui| match doc {
        Some(_) => pct32(ui, "Sättigung", &mut s.saturation, "Alle Farben gleichmäßig kräftiger oder blasser", Some(lr::GRADIENT_SAT)),
        None => f32_slider(ui, "Sättigung", &mut s.saturation, -1.0..=1.0, 0.0, 0.01, "Alle Farben gleichmäßig kräftiger oder blasser", Some(lr::GRADIENT_SAT)),
    })
}

// --- details -------------------------------------------------------------------------------------

const CLARITY_HINT: &str = "Lokaler Kontrast in den Mitteltönen";

/// Other cameras show clarity in percent; Sigma photos on their own scale.
fn clarity(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    match doc {
        Some(_) => pct32(ui, "Klarheit", &mut s.clarity, CLARITY_HINT, None),
        None => f32_slider(ui, "Klarheit", &mut s.clarity, -1.0..=1.0, 0.0, 0.01, CLARITY_HINT, None),
    }
}

fn texture(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    pct32(ui, "Struktur", &mut s.raw.texture, "Feine Details betonen (+) oder glätten (−)", None)
}

// --- color grading, effects (all photos) ---------------------------------------------------------

fn grade_balance(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    f32_slider(ui, "Balance", &mut s.grade_balance, -1.0..=1.0, 0.0, 0.01, "− mehr Schatten-Tonung, + mehr Lichter-Tonung", None)
}

fn fade(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    f32_slider(ui, "Matte Tiefen", &mut s.fade, 0.0..=0.3, 0.0, 0.005, "Hebt den Schwarzpunkt an – der ausgeblichene Look alter Abzüge", None)
}

fn vignette(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    f32_slider(ui, "Vignette", &mut s.vignette, -1.0..=1.0, 0.0, 0.01, "− Ränder abdunkeln, + aufhellen", None)
}

fn vignette_mid(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = (s.vignette == 0.0).then(|| crate::lock_reason::at_zero("Vignette"));
    locked(ui, lock, |ui| f32_slider(ui, "Mittelpunkt", &mut s.vignette_mid, 0.0..=1.0, 0.5, 0.01, "Wie weit die Vignette zur Mitte reicht", None))
}

fn grain(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    // with a film its own grain acts as well: say so
    let tip = if s.film.is_active() { "Zusätzlich zum Filmkorn – am besten in 100 % beurteilen" } else { "Filmkorn – am besten in 100 % beurteilen" };
    f32_slider(ui, "Korn", &mut s.grain_amount, 0.0..=1.0, 0.0, 0.01, tip, None)
}

fn grain_size(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::needs(s.grain_amount, "Korn");
    locked(ui, lock, |ui| f32_slider(ui, "Korngröße", &mut s.grain_size, 0.5..=3.0, 1.0, 0.05, "Klein = feinkörniger Film (Pan F, Acros), groß = Push/High-ISO (Tri-X, Delta 3200)", None))
}

fn grain_rough(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::needs(s.grain_amount, "Korn");
    locked(ui, lock, |ui| f32_slider(ui, "Rauigkeit", &mut s.grain_rough, 0.0..=1.0, 0.5, 0.01, "Gleichmäßiges ↔ unregelmäßiges Korn", None))
}


/// Slider on an `f32` field shown times `k` (e.g. percent), value rounded to the step as shown.
#[allow(clippy::too_many_arguments)]
fn scaled(ui: &mut egui::Ui, label: &str, v: &mut f32, k: f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64, hint: &str, grad: Option<[Color32; 2]>) -> bool {
    let mut x = (*v as f64 * k * 1e6).round() / 1e6;
    let r = match grad {
        Some(g) => lr::slider_gradient(ui, label, &mut x, range, default, step, hint, g),
        None => lr::slider_hint(ui, label, &mut x, range, default, step, hint),
    };
    if r {
        *v = (x / k) as f32;
    }
    r
}

// --- calibration (other cameras) ---------------------------------------------------------------

const CAL_HUE: &str = "Dreht diese Grundfarbe zur nächsten hin";
const CAL_SAT: &str = "Buntheit dieser Grundfarbe des Profils";

/// Hue (`i` even) or saturation of primary `i / 2` of the profile.
fn calibration(ui: &mut egui::Ui, s: &mut Settings, i: usize) -> bool {
    let grad = [lr::GRADIENT_RED, lr::GRADIENT_GREEN, lr::GRADIENT_BLUE][i / 2];
    // the three groups share the slider names: a scope per group keeps their ids apart
    ui.push_id(("calibration", i & !1), |ui| {
        if i % 2 == 0 {
            scaled(ui, "Farbton", &mut s.raw.calibration[i], 1.0, -1.0..=1.0, 0.0, 0.01, CAL_HUE, Some(grad))
        } else {
            scaled(ui, "Sättigung", &mut s.raw.calibration[i], 1.0, -1.0..=1.0, 0.0, 0.01, CAL_SAT, Some(grad))
        }
    })
    .inner
}

// --- B&W mix -------------------------------------------------------------------------------------

/// B&W mix of other cameras: brightness of colour range `i` in grey.
fn gray_mix(ui: &mut egui::Ui, s: &mut Settings, i: usize) -> bool {
    const NAMES: [&str; 8] = ["Rot", "Orange", "Gelb", "Grün", "Aquamarin", "Blau", "Lila", "Magenta"];
    let h = develop::look::HSL_CENTERS[i];
    let col = |sat: f32, v: f32| Color32::from(egui::ecolor::Hsva::new(h.rem_euclid(360.0) / 360.0, sat, v, 1.0));
    scaled(ui, NAMES[i], &mut s.gray_mix[i], 1.0, -1.0..=1.0, 0.0, 0.01, crate::tr("Helligkeit dieses Farbbereichs im Schwarzweißbild – z. B. Blau senken für einen dunkleren Himmel"), Some([col(0.7, 0.25), col(0.35, 0.95)]))
}

/// B&W mix of Sigma photos: share of layer `i`; the other two follow (the sum stays 1).
fn layer_share(ui: &mut egui::Ui, s: &mut Settings, i: usize) -> bool {
    const NAMES: [&str; 3] = ["Unten (rot)", "Mitte (grün)", "Oben (blau)"];
    let mut v = s.mix[i] as f64;
    let r = lr::slider_gradient(ui, NAMES[i], &mut v, 0.0..=1.0, [0.33, 0.33, 0.34][i], 0.01, "Anteil dieser Schicht am Grauwert (0 bis 1); die Summe bleibt 1, die beiden anderen Regler folgen", [lr::GRADIENT_RED, lr::GRADIENT_GREEN, lr::GRADIENT_BLUE][i]);
    if r {
        s.mix = crate::set_mix(s.mix, i, v as f32);
    }
    r
}

// --- lens ----------------------------------------------------------------------------------------

const FRINGE_RED: [Color32; 2] = [Color32::from_rgb(0x30, 0x90, 0x90), Color32::from_rgb(0xc0, 0x40, 0x40)];
const FRINGE_BLUE: [Color32; 2] = [Color32::from_rgb(0xb0, 0xa0, 0x30), Color32::from_rgb(0x40, 0x60, 0xd0)];

fn lens_distortion(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Verzeichnung", &mut s.raw.lens_distortion, 100.0, 0.0..=200.0, 100.0, 1.0, "Stärke der Verzeichnungskorrektur in Prozent des Profils", None)
}
fn lens_vignette(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Vignettierung", &mut s.raw.lens_vignette, 100.0, 0.0..=200.0, 100.0, 1.0, "Stärke der Aufhellung der Bildecken in Prozent des Profils", None)
}
fn lens_manual_distortion(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Verzeichnung manuell", &mut s.raw.lens_manual_distortion, 1.0, -100.0..=100.0, 0.0, 1.0, "+ gegen Tonne, − gegen Kissen; zusätzlich zum Profil", None)
}
fn lens_manual_red(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Farbsaum Rot", &mut s.raw.lens_manual_ca_red, 1.0, -100.0..=100.0, 0.0, 1.0, "Rotkanal zur Mitte (+) oder zum Rand (−)", Some(FRINGE_RED))
}
fn lens_manual_blue(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Farbsaum Blau", &mut s.raw.lens_manual_ca_blue, 1.0, -100.0..=100.0, 0.0, 1.0, "Blaukanal zur Mitte (+) oder zum Rand (−)", Some(FRINGE_BLUE))
}
/// Sigma's lateral colour correction: steps of 0.1.
fn tenth(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f64>, default: f64, hint: &str, grad: Option<[Color32; 2]>) -> bool {
    let r = scaled(ui, label, v, 1.0, range, default, 0.1, hint, grad);
    if r {
        *v = (*v * 10.0).round() / 10.0;
    }
    r
}
fn ca_profile(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::fringe_mode(s, develop::lens::CaMode::Profile);
    locked(ui, lock, |ui| tenth(ui, "Stärke", &mut s.ca_profile, 0.0..=2.0, 1.0, "Objektivprofil: Sigmas Korrekturdaten für dieses Objektiv, Stärke 0 … 2 (1 = Standard)", None))
}
fn ca_red(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::fringe_mode(s, develop::lens::CaMode::Manual);
    locked(ui, lock, |ui| tenth(ui, "Rot", &mut s.ca_red, -2.0..=2.0, 0.0, "Manuell: zieht den Rotkanal zur Mitte (+) oder zum Rand (−)", Some(FRINGE_RED)))
}
fn ca_blue(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::fringe_mode(s, develop::lens::CaMode::Manual);
    locked(ui, lock, |ui| tenth(ui, "Blau", &mut s.ca_blue, -2.0..=2.0, 0.0, "Manuell: zieht den Blaukanal zur Mitte (+) oder zum Rand (−)", Some(FRINGE_BLUE)))
}
fn defringe_purple(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Betrag", &mut s.defringe_purple_amount, 20.0, 0.0..=20.0, 0.0, 1.0, "Entfärbt violette Säume an harten Kanten", None)
}
fn defringe_green(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    // both share the name "Betrag": an id scope of its own
    ui.push_id("defringe-green", |ui| scaled(ui, "Betrag", &mut s.defringe_green_amount, 20.0, 0.0..=20.0, 0.0, 1.0, "Entfärbt grüne Säume an harten Kanten", None)).inner
}

// --- details, noise ------------------------------------------------------------------------------

fn sigma_sharpness(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Foveon-Schärfe", &mut s.sigma_sharpness, 1.0, -2.0..=2.0, 0.0, 0.1, "0 = Grundschärfung, −2 = ungeschärft, +2 = kräftig", None)
}
fn sharpen(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    // shown on the scale of the detail graph (and the Lightroom export): stored 0…2, shown 0…100
    scaled(ui, "Schärfen", &mut s.sharpen, 50.0, 0.0..=100.0, 0.0, 1.0, "Zusätzlich zur Foveon-Schärfung", None)
}
fn lens_deblur(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Objektiv-Unschärfe", &mut s.lens_deblur, 1.0, 0.0..=1.0, 0.0, 0.01, crate::glow_ui::DEBLUR_HINT, None)
}
fn detail_fine(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::colour_only(s);
    locked(ui, lock, |ui| scaled(ui, crate::detail_ui::fine_label(), &mut s.detail_fine, 100.0, 0.0..=200.0, 100.0, 5.0, crate::detail_ui::FINE_TIP, None))
}
fn detail_structure(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::colour_only(s);
    locked(ui, lock, |ui| scaled(ui, crate::detail_ui::structure_label(), &mut s.detail_structure, 100.0, 0.0..=200.0, 100.0, 5.0, crate::detail_ui::STRUCTURE_TIP, None))
}
fn sigma_denoise(s: &Settings, _: Option<&RawFacts>) -> bool {
    s.denoise
}
/// Sigma's noise steps (stored 0 … 1 in quarters) shown 0 … 100 like every other noise slider.
fn sigma_step_slider(ui: &mut egui::Ui, label: &str, v: &mut f64, hint: &str) -> bool {
    let mut x = (*v * 100.0).round();
    let r = lr::slider_detents_hint(ui, label, &mut x, 0.0..=100.0, 50.0, 25.0, hint);
    if r {
        *v = x / 100.0;
    }
    r
}
fn nr_luma_sigma(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    sigma_step_slider(ui, "Luminanz", &mut s.nr_luma, crate::foveon_noise_ui::LUMA_HINT)
}
fn nr_chroma_sigma(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    sigma_step_slider(ui, "Farbe", &mut s.nr_chroma, crate::foveon_noise_ui::COLOR_HINT)
}
fn nr_banding_sigma(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    sigma_step_slider(ui, "Frequenzrauschen", &mut s.nr_banding, crate::foveon_noise_ui::BANDING_HINT)
}
/// Noise reduction of other cameras (`crs:` 0 … 100).
fn crs(ui: &mut egui::Ui, label: &str, v: &mut f32, default: f32, hint: &str, lock: Option<String>) -> bool {
    locked(ui, lock, |ui| {
        let mut x = v.round() as f64;
        let r = lr::slider_hint(ui, label, &mut x, 0.0..=100.0, default as f64, 1.0, hint);
        if r {
            *v = x as f32;
        }
        r
    })
}
fn raw_default() -> develop::settings::RawAdjust {
    develop::settings::RawAdjust::default()
}
/// The noise reduction's neutral values of this photo (finished images: none, `camera_defaults::neutral`).
fn nr_default(doc: Option<&RawFacts>) -> develop::settings::RawAdjust {
    crate::camera_defaults::neutral(doc.is_some_and(|d| d.finished)).raw
}
fn nr_luma_raw(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    crs(ui, "Luminanz", &mut s.raw.nr_luma, nr_default(doc).nr_luma, "Glättet das Helligkeitsrauschen (Körnigkeit)", None)
}
fn nr_luma_detail_raw(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::needs(s.raw.nr_luma, "Luminanz");
    crs(ui, "Luminanz-Detail", &mut s.raw.nr_luma_detail, raw_default().nr_luma_detail, "Höher = feine Strukturen bleiben, etwas mehr Restrauschen", lock)
}
fn nr_color_raw(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    crs(ui, "Farbe", &mut s.raw.nr_color, nr_default(doc).nr_color, "Entfernt farbige Flecken im Rauschen", None)
}
fn nr_color_detail_raw(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::needs(s.raw.nr_color, "Farbe");
    crs(ui, "Farb-Detail", &mut s.raw.nr_color_detail, raw_default().nr_color_detail, "Höher = feine Farbkanten bleiben", lock)
}
fn false_color(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Falschfarben", &mut s.raw.false_color, 100.0, 0.0..=100.0, (raw_default().false_color * 100.0) as f64, 1.0, "Entfernt einzelne bunte Pünktchen an feinen, hellen Kanten (X-Trans)", None)
}
fn foveon_noise_slider(ui: &mut egui::Ui, s: &mut Settings, colour: bool) -> bool {
    let Some(f) = s.raw.foveon_noise.as_mut() else { return false };
    let (label, v, default, hint) = if colour {
        ("Farbe", &mut f.color, develop::settings::FoveonNoise::START.color, crate::foveon_noise_ui::COLOR_HINT)
    } else {
        ("Luminanz", &mut f.luma, develop::settings::FoveonNoise::START.luma, crate::foveon_noise_ui::LUMA_HINT)
    };
    scaled(ui, label, v, 100.0, 0.0..=100.0, f64::from(default * 100.0), 1.0, hint, None)
}
fn foveon_noise_color(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    foveon_noise_slider(ui, s, true)
}
fn foveon_noise_luma(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    foveon_noise_slider(ui, s, false)
}
fn foveon_extended(s: &Settings, _: Option<&RawFacts>) -> bool {
    s.raw.foveon_noise.is_some() && !s.monochrome
}
fn ai_denoise(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = (s.raw.ai_denoise <= 0.0).then(|| crate::lock_reason::off("KI-Entrauschen"));
    locked(ui, lock, |ui| {
        let mut v = (s.raw.ai_denoise * 100.0).round() as f64;
        let r = lr::slider_hint(ui, "Stärke", &mut v, 0.0..=100.0, (rawdev::ai_denoise::DEFAULT_STRENGTH * 100.0) as f64, 1.0, crate::ai_denoise_ui::STRENGTH_HINT);
        if r {
            // 0 % would switch the stage off: the switch does that
            s.raw.ai_denoise = (v as f32 / 100.0).max(0.01);
        }
        r
    })
}

// --- highlights ----------------------------------------------------------------------------------

fn highlight_neutralize(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::colour_only(s);
    locked(ui, lock, |ui| scaled(ui, "Lichter neutral", &mut s.highlight_neutralize, 1.0, 0.0..=1.0, 0.0, 0.05, "Entfärbt sehr helle Bereiche (Highlight-Neutralisierung), gegen farbige Säume in ausgebrannten Lichtern.", None))
}
fn highlight_colour(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Lichter-Farbe", &mut s.highlight_colour, 100.0, 0.0..=100.0, 50.0, 1.0, "Farbe der rekonstruierten Lichter: 0 neutral, 50 wie rekonstruiert, 100 kräftiger (nur deutliche Farben)", None)
}
fn highlight_structure(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Lichter-Detail", &mut s.highlight_structure, 100.0, 0.0..=100.0, 50.0, 1.0, "Zeichnung in den rekonstruierten Lichtern: 0 glatt, 50 wie rekonstruiert, 100 dreifach", None)
}

// --- tone equalizer, skin, harmony, glow, HDR ------------------------------------------------------

fn tone_eq_amount(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Ausgleich", &mut s.tone_eq.amount, 1.0, -2.0..=2.0, 0.0, 0.05, crate::tone_eq_ui::BALANCE_HINT, None)
}
fn skin_hue(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Hautton", &mut s.skin_hue, 1.0, -1.0..=1.0, 0.0, 0.01, crate::tr("Links rosiger, rechts goldener – nur Hauttöne"), Some([Color32::from_rgb(0xd8, 0x86, 0x8a), Color32::from_rgb(0xd8, 0xb0, 0x5e)]))
}
fn skin_sat(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    scaled(ui, "Hautsättigung", &mut s.skin_sat, 1.0, -1.0..=1.0, 0.0, 0.01, crate::tr("Hauttöne blasser oder kräftiger"), Some([lr::ui_rgb(0xa8, 0x9c, 0x94), Color32::from_rgb(0xd8, 0x96, 0x62)]))
}
fn harmony_strength(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    use develop::harmony;
    let lock = crate::lock_reason::harmony(&s.harmony);
    locked(ui, lock, |ui| scaled(ui, "Stärke", &mut s.harmony.strength, 100.0, 0.0..=100.0, (harmony::STRENGTH_DEFAULT * 100.0) as f64, 1.0, crate::tr("Wie stark die Farbtöne zur Sektormitte gezogen werden"), None))
}
fn harmony_width(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    use develop::harmony;
    let lock = crate::lock_reason::harmony(&s.harmony);
    locked(ui, lock, |ui| scaled(ui, "Breite", &mut s.harmony.width, 1.0, harmony::WIDTH_MIN as f64..=harmony::WIDTH_MAX as f64, harmony::WIDTH_DEFAULT as f64, 1.0, crate::tr("Wie breit jeder Sektor bei voller Stärke bleibt, in Grad"), None))
}
/// Glow: with a film its diffusion and halation act instead (dimmed).
fn glow_amount(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::film_glow(s);
    locked(ui, lock, |ui| scaled(ui, "Leuchten", &mut s.glow.amount, 1.0, 0.0..=1.0, 0.0, 0.01, crate::glow_ui::GLOW_HINT, None))
}
fn glow_size(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::film_glow(s).or_else(|| crate::lock_reason::needs(s.glow.amount, "Leuchten"));
    // the row of the Effects section: ⌥ while dragging shows the reach here as well
    locked(ui, lock, |ui| crate::glow_ui::size_row(ui, s))
}
fn glow_threshold(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    let lock = crate::lock_reason::film_glow(s).or_else(|| crate::lock_reason::needs(s.glow.amount, "Leuchten"));
    locked(ui, lock, |ui| crate::glow_ui::threshold_row(ui, s))
}
/// HDR headroom as a favourite: the slider only (its switch stays at the original place in "Tonwert").
fn hdr_headroom(ui: &mut egui::Ui, s: &mut Settings, _: Option<&RawFacts>) -> bool {
    use develop::HdrOutput;
    scaled(ui, "HDR-Leuchtkraft", &mut s.hdr.headroom, 1.0, 0.0..=HdrOutput::MAX_HEADROOM as f64, HdrOutput::DEFAULT_HEADROOM as f64, 0.1, crate::hdr_output_ui::GLOW_HINT, None)
}

macro_rules! reset_field {
    ($($f:ident).+) => {
        |s: &mut Settings, _: Option<&RawFacts>| s.$($f).+ = Settings::default().$($f).+
    };
}

/// All sliders that can be favourites, in the order of the Edit panel.
pub static ENTRIES: &[Entry] = &[
    Entry { id: "white_balance.temperature", label: "Temperatur", section: "Weißabgleich", kind: For::Both, draw: wb_temperature, reset: reset_wb_temperature, group: None, when: always },
    Entry { id: "white_balance.tint", label: "Tönung", section: "Weißabgleich", kind: For::Both, draw: wb_tint, reset: reset_wb_tint, group: None, when: always },
    Entry { id: "tone.exposure", label: "Belichtung", section: "Tonwert", kind: For::Both, draw: exposure, reset: reset_field!(exposure), group: None, when: always },
    Entry { id: "tone.contrast", label: "Kontrast", section: "Tonwert", kind: For::Both, draw: contrast, reset: reset_field!(contrast), group: None, when: always },
    Entry { id: "tone.highlights", label: "Lichter", section: "Tonwert", kind: For::Both, draw: highlights, reset: reset_field!(highlight), group: None, when: always },
    Entry { id: "tone.highlight_return", label: crate::highlight_return_ui::LABEL, section: "Tonwert", kind: For::Sigma, draw: highlight_return, reset: reset_field!(highlight_return), group: None, when: always },
    Entry { id: "tone.shadows", label: "Tiefen", section: "Tonwert", kind: For::Both, draw: shadows, reset: reset_field!(shadow), group: None, when: always },
    Entry { id: "tone.whites", label: "Weiß", section: "Tonwert", kind: For::Both, draw: whites, reset: reset_field!(raw.whites), group: None, when: always },
    Entry { id: "tone.blacks", label: "Schwarz", section: "Tonwert", kind: For::Both, draw: blacks, reset: reset_field!(raw.blacks), group: None, when: always },
    Entry { id: "tone.fill_light", label: "Fill Light (Retinex)", section: "Tonwert", kind: For::Both, draw: fill_light, reset: reset_field!(fill_light), group: None, when: always },
    Entry { id: "presence.dehaze", label: "Dunst entfernen", section: "Präsenz", kind: For::Both, draw: dehaze, reset: reset_field!(dehaze), group: None, when: always },
    Entry { id: "presence.sky_protect", label: "Himmel schützen", section: "Präsenz", kind: For::Both, draw: sky_protect, reset: reset_field!(sky_protect), group: None, when: always },
    Entry { id: "presence.vibrance", label: "Dynamik", section: "Präsenz", kind: For::Both, draw: vibrance, reset: reset_field!(vibrance), group: None, when: always },
    Entry { id: "presence.saturation", label: "Sättigung", section: "Präsenz", kind: For::Both, draw: saturation, reset: reset_field!(saturation), group: None, when: always },
    Entry { id: "sharpening.clarity", label: "Klarheit", section: "Details", kind: For::Both, draw: clarity, reset: reset_field!(clarity), group: None, when: always },
    Entry { id: "sharpening.texture", label: "Struktur", section: "Details", kind: For::Raw, draw: texture, reset: reset_field!(raw.texture), group: None, when: always },
    Entry { id: "color_grading.balance", label: "Balance", section: "Farbtonung", kind: For::Both, draw: grade_balance, reset: reset_field!(grade_balance), group: None, when: always },
    Entry { id: "effects.fade", label: "Matte Tiefen", section: "Effekte", kind: For::Both, draw: fade, reset: reset_field!(fade), group: None, when: always },
    Entry { id: "effects.vignette", label: "Vignette", section: "Effekte", kind: For::Both, draw: vignette, reset: reset_field!(vignette), group: None, when: always },
    Entry { id: "effects.vignette_mid", label: "Mittelpunkt", section: "Effekte", kind: For::Both, draw: vignette_mid, reset: reset_field!(vignette_mid), group: None, when: always },
    Entry { id: "effects.grain", label: "Korn", section: "Effekte", kind: For::Both, draw: grain, reset: reset_field!(grain_amount), group: None, when: always },
    Entry { id: "effects.grain_size", label: "Korngröße", section: "Effekte", kind: For::Both, draw: grain_size, reset: reset_field!(grain_size), group: None, when: always },
    Entry { id: "effects.grain_rough", label: "Rauigkeit", section: "Effekte", kind: For::Both, draw: grain_rough, reset: reset_field!(grain_rough), group: None, when: always },
    Entry { id: "calibration.red_hue", label: "Farbton", section: "Kalibrierung", kind: For::Raw, draw: |ui, s, _| calibration(ui, s, 0), reset: |s, _| s.raw.calibration[0] = 0.0, group: Some("Rot"), when: always },
    Entry { id: "calibration.red_saturation", label: "Sättigung", section: "Kalibrierung", kind: For::Raw, draw: |ui, s, _| calibration(ui, s, 1), reset: |s, _| s.raw.calibration[1] = 0.0, group: Some("Rot"), when: always },
    Entry { id: "calibration.green_hue", label: "Farbton", section: "Kalibrierung", kind: For::Raw, draw: |ui, s, _| calibration(ui, s, 2), reset: |s, _| s.raw.calibration[2] = 0.0, group: Some("Grün"), when: always },
    Entry { id: "calibration.green_saturation", label: "Sättigung", section: "Kalibrierung", kind: For::Raw, draw: |ui, s, _| calibration(ui, s, 3), reset: |s, _| s.raw.calibration[3] = 0.0, group: Some("Grün"), when: always },
    Entry { id: "calibration.blue_hue", label: "Farbton", section: "Kalibrierung", kind: For::Raw, draw: |ui, s, _| calibration(ui, s, 4), reset: |s, _| s.raw.calibration[4] = 0.0, group: Some("Blau"), when: always },
    Entry { id: "calibration.blue_saturation", label: "Sättigung", section: "Kalibrierung", kind: For::Raw, draw: |ui, s, _| calibration(ui, s, 5), reset: |s, _| s.raw.calibration[5] = 0.0, group: Some("Blau"), when: always },
    Entry { id: "calibration.shadow_tint", label: "Schatten-Tönung", section: "Kalibrierung", kind: For::Raw, draw: |ui, s, _| scaled(ui, "Schatten-Tönung", &mut s.raw.calibration[6], 1.0, -1.0..=1.0, 0.0, 0.01, "Farbstich in den Tiefen: links grüner, rechts magenta", Some(lr::GRADIENT_TINT)), reset: |s, _| s.raw.calibration[6] = 0.0, group: None, when: always },
    Entry { id: "bw_layer_mix.red", label: "Rot", section: "S/W-Mischung", kind: For::Raw, draw: |ui, s, _| gray_mix(ui, s, 0), reset: |s, _| s.gray_mix[0] = 0.0, group: Some("S/W-Mischung"), when: mono },
    Entry { id: "bw_layer_mix.orange", label: "Orange", section: "S/W-Mischung", kind: For::Raw, draw: |ui, s, _| gray_mix(ui, s, 1), reset: |s, _| s.gray_mix[1] = 0.0, group: Some("S/W-Mischung"), when: mono },
    Entry { id: "bw_layer_mix.yellow", label: "Gelb", section: "S/W-Mischung", kind: For::Raw, draw: |ui, s, _| gray_mix(ui, s, 2), reset: |s, _| s.gray_mix[2] = 0.0, group: Some("S/W-Mischung"), when: mono },
    Entry { id: "bw_layer_mix.green", label: "Grün", section: "S/W-Mischung", kind: For::Raw, draw: |ui, s, _| gray_mix(ui, s, 3), reset: |s, _| s.gray_mix[3] = 0.0, group: Some("S/W-Mischung"), when: mono },
    Entry { id: "bw_layer_mix.aqua", label: "Aquamarin", section: "S/W-Mischung", kind: For::Raw, draw: |ui, s, _| gray_mix(ui, s, 4), reset: |s, _| s.gray_mix[4] = 0.0, group: Some("S/W-Mischung"), when: mono },
    Entry { id: "bw_layer_mix.blue", label: "Blau", section: "S/W-Mischung", kind: For::Raw, draw: |ui, s, _| gray_mix(ui, s, 5), reset: |s, _| s.gray_mix[5] = 0.0, group: Some("S/W-Mischung"), when: mono },
    Entry { id: "bw_layer_mix.purple", label: "Lila", section: "S/W-Mischung", kind: For::Raw, draw: |ui, s, _| gray_mix(ui, s, 6), reset: |s, _| s.gray_mix[6] = 0.0, group: Some("S/W-Mischung"), when: mono },
    Entry { id: "bw_layer_mix.magenta", label: "Magenta", section: "S/W-Mischung", kind: For::Raw, draw: |ui, s, _| gray_mix(ui, s, 7), reset: |s, _| s.gray_mix[7] = 0.0, group: Some("S/W-Mischung"), when: mono },
    Entry { id: "bw_layer_mix.bottom", label: "Unten (rot)", section: "S/W-Mischung", kind: For::Sigma, draw: |ui, s, _| layer_share(ui, s, 0), reset: reset_field!(mix), group: None, when: mono },
    Entry { id: "bw_layer_mix.middle", label: "Mitte (grün)", section: "S/W-Mischung", kind: For::Sigma, draw: |ui, s, _| layer_share(ui, s, 1), reset: reset_field!(mix), group: None, when: mono },
    Entry { id: "bw_layer_mix.top", label: "Oben (blau)", section: "S/W-Mischung", kind: For::Sigma, draw: |ui, s, _| layer_share(ui, s, 2), reset: reset_field!(mix), group: None, when: mono },
    Entry { id: "highlights.neutralize", label: "Lichter neutral", section: "Ausgebrannte Lichter", kind: For::Sigma, draw: highlight_neutralize, reset: reset_field!(highlight_neutralize), group: None, when: always },
    Entry { id: "highlights.colour", label: "Lichter-Farbe", section: "Ausgebrannte Lichter", kind: For::Sigma, draw: highlight_colour, reset: reset_field!(highlight_colour), group: None, when: always },
    Entry { id: "highlights.detail", label: "Lichter-Detail", section: "Ausgebrannte Lichter", kind: For::Sigma, draw: highlight_structure, reset: reset_field!(highlight_structure), group: None, when: always },
    Entry { id: "tone_equalizer.amount", label: "Ausgleich", section: "Tonwert-Equalizer", kind: For::Both, draw: tone_eq_amount, reset: reset_field!(tone_eq.amount), group: None, when: always },
    Entry { id: "tone.hdr_headroom", label: "HDR-Leuchtkraft", section: "Tonwert", kind: For::Both, draw: hdr_headroom, reset: reset_field!(hdr.headroom), group: None, when: always },
    Entry { id: "skin_tones.hue", label: "Hautton", section: "Hauttöne", kind: For::Both, draw: skin_hue, reset: reset_field!(skin_hue), group: None, when: colour },
    Entry { id: "skin_tones.saturation", label: "Hautsättigung", section: "Hauttöne", kind: For::Both, draw: skin_sat, reset: reset_field!(skin_sat), group: None, when: colour },
    Entry { id: "color_harmony.strength", label: "Stärke", section: "Farbharmonie", kind: For::Both, draw: harmony_strength, reset: reset_field!(harmony.strength), group: Some("Farbharmonie"), when: colour },
    Entry { id: "color_harmony.width", label: "Breite", section: "Farbharmonie", kind: For::Both, draw: harmony_width, reset: reset_field!(harmony.width), group: Some("Farbharmonie"), when: colour },
    Entry { id: "effects.glow", label: "Leuchten", section: "Effekte", kind: For::Both, draw: glow_amount, reset: reset_field!(glow.amount), group: None, when: always },
    Entry { id: "effects.glow_size", label: "Größe", section: "Effekte", kind: For::Both, draw: glow_size, reset: reset_field!(glow.size), group: Some("Leuchten"), when: always },
    Entry { id: "effects.glow_threshold", label: "Schwelle", section: "Effekte", kind: For::Both, draw: glow_threshold, reset: reset_field!(glow.threshold), group: Some("Leuchten"), when: always },
    Entry { id: "lens.distortion", label: "Verzeichnung", section: "Objektivkorrekturen", kind: For::Both, draw: lens_distortion, reset: reset_field!(raw.lens_distortion), group: None, when: always },
    Entry { id: "lens.vignetting", label: "Vignettierung", section: "Objektivkorrekturen", kind: For::Both, draw: lens_vignette, reset: reset_field!(raw.lens_vignette), group: None, when: always },
    Entry { id: "lens.manual_distortion", label: "Verzeichnung manuell", section: "Objektivkorrekturen", kind: For::Raw, draw: lens_manual_distortion, reset: reset_field!(raw.lens_manual_distortion), group: None, when: always },
    Entry { id: "lens.manual_fringe_red", label: "Farbsaum Rot", section: "Objektivkorrekturen", kind: For::Raw, draw: lens_manual_red, reset: reset_field!(raw.lens_manual_ca_red), group: None, when: always },
    Entry { id: "lens.manual_fringe_blue", label: "Farbsaum Blau", section: "Objektivkorrekturen", kind: For::Raw, draw: lens_manual_blue, reset: reset_field!(raw.lens_manual_ca_blue), group: None, when: always },
    Entry { id: "lens.ca_profile", label: "Stärke", section: "Objektivkorrekturen", kind: For::Sigma, draw: ca_profile, reset: reset_field!(ca_profile), group: Some("Farbquerfehler"), when: always },
    Entry { id: "lens.ca_red", label: "Rot", section: "Objektivkorrekturen", kind: For::Sigma, draw: ca_red, reset: reset_field!(ca_red), group: Some("Farbquerfehler"), when: always },
    Entry { id: "lens.ca_blue", label: "Blau", section: "Objektivkorrekturen", kind: For::Sigma, draw: ca_blue, reset: reset_field!(ca_blue), group: Some("Farbquerfehler"), when: always },
    Entry { id: "lens.defringe_purple", label: "Betrag", section: "Objektivkorrekturen", kind: For::Both, draw: defringe_purple, reset: reset_field!(defringe_purple_amount), group: Some("Violette Säume"), when: always },
    Entry { id: "lens.defringe_green", label: "Betrag", section: "Objektivkorrekturen", kind: For::Both, draw: defringe_green, reset: reset_field!(defringe_green_amount), group: Some("Grüne Säume"), when: always },
    Entry { id: "sharpening.foveon", label: "Foveon-Schärfe", section: "Details", kind: For::Sigma, draw: sigma_sharpness, reset: reset_field!(sigma_sharpness), group: None, when: always },
    Entry { id: "sharpening.amount", label: "Schärfen", section: "Details", kind: For::Both, draw: sharpen, reset: reset_field!(sharpen), group: None, when: always },
    Entry { id: "sharpening.lens_deblur", label: "Objektiv-Unschärfe", section: "Details", kind: For::Both, draw: lens_deblur, reset: reset_field!(lens_deblur), group: None, when: always },
    Entry { id: "noise.detail_fine", label: crate::detail_ui::FINE_KEY, section: "Rauschen", kind: For::Sigma, draw: detail_fine, reset: reset_field!(detail_fine), group: None, when: sigma_denoise },
    Entry { id: "noise.detail_structure", label: crate::detail_ui::STRUCTURE_KEY, section: "Rauschen", kind: For::Sigma, draw: detail_structure, reset: reset_field!(detail_structure), group: None, when: sigma_denoise },
    Entry { id: "noise.luminance", label: "Luminanz", section: "Rauschen", kind: For::Sigma, draw: nr_luma_sigma, reset: reset_field!(nr_luma), group: Some("Rauschen"), when: always },
    Entry { id: "noise.color", label: "Farbe", section: "Rauschen", kind: For::Sigma, draw: nr_chroma_sigma, reset: reset_field!(nr_chroma), group: Some("Rauschen"), when: always },
    Entry { id: "noise.banding", label: "Frequenzrauschen", section: "Rauschen", kind: For::Sigma, draw: nr_banding_sigma, reset: reset_field!(nr_banding), group: Some("Rauschen"), when: always },
    Entry { id: "noise.raw_luminance", label: "Luminanz", section: "Rauschen", kind: For::Raw, draw: nr_luma_raw, reset: reset_field!(raw.nr_luma), group: Some("Rauschen"), when: always },
    Entry { id: "noise.raw_luminance_detail", label: "Luminanz-Detail", section: "Rauschen", kind: For::Raw, draw: nr_luma_detail_raw, reset: reset_field!(raw.nr_luma_detail), group: None, when: always },
    Entry { id: "noise.raw_color", label: "Farbe", section: "Rauschen", kind: For::Raw, draw: nr_color_raw, reset: |s: &mut Settings, doc: Option<&RawFacts>| s.raw.nr_color = nr_default(doc).nr_color, group: Some("Rauschen"), when: always },
    Entry { id: "noise.raw_color_detail", label: "Farb-Detail", section: "Rauschen", kind: For::Raw, draw: nr_color_detail_raw, reset: reset_field!(raw.nr_color_detail), group: None, when: always },
    Entry { id: "noise.false_color", label: "Falschfarben", section: "Rauschen", kind: For::Raw, draw: false_color, reset: reset_field!(raw.false_color), group: None, when: xtrans },
    Entry { id: "noise.foveon_luma", label: "Luminanz", section: "Rauschen", kind: For::Sigma, draw: foveon_noise_luma, reset: |s, _| if let Some(f) = s.raw.foveon_noise.as_mut() { f.luma = develop::settings::FoveonNoise::START.luma }, group: Some("Erweitert"), when: foveon_extended },
    Entry { id: "noise.foveon_color", label: "Farbe", section: "Rauschen", kind: For::Sigma, draw: foveon_noise_color, reset: |s, _| if let Some(f) = s.raw.foveon_noise.as_mut() { f.color = develop::settings::FoveonNoise::START.color }, group: Some("Erweitert"), when: foveon_extended },
    Entry { id: "noise.ai_strength", label: "Stärke", section: "Rauschen", kind: For::Raw, draw: ai_denoise, reset: |s, _| if s.raw.ai_denoise > 0.0 { s.raw.ai_denoise = rawdev::ai_denoise::DEFAULT_STRENGTH }, group: Some("KI-Entrauschen"), when: always },
];

/// The entry of `id`.
pub fn find(id: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.id == id)
}

/// Draw the slider `id` at its original place in its section. Returns: changed. Panics on an unknown id (a typo in
/// the code, caught by the tests).
pub fn draw(ui: &mut egui::Ui, id: &'static str, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let e = find(id).unwrap_or_else(|| panic!("unknown slider id {id}"));
    at_origin(ui, e.id, |ui| crate::slider_reveal::row(ui, crate::slider_reveal::of(e.id), s, |ui, s| (e.draw)(ui, s, doc)))
}

/// A slider of the register drawn at its original place by its own code (`add`), where that place needs more than
/// the register's drawing (a switch cell in the row): right-click and the twin's highlight
/// work there too. Notes whether the place is locked (locks of the section, e.g. a Quattro below ISO 400) and why, so the
/// favourite is dimmed alike and says the same.
pub fn at_origin<R>(ui: &mut egui::Ui, id: &'static str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    crate::favorites::note_lock(id, (!ui.is_enabled()).then(|| lr::lock_reason().unwrap_or_default()));
    crate::favorites::with_slider(id, false, || add(ui))
}

/// Draw the slider of `e` as a favourite (inside the section "Favoriten").
pub fn draw_favorite(ui: &mut egui::Ui, e: &'static Entry, s: &mut Settings, doc: Option<&RawFacts>) -> bool {
    let lock = crate::favorites::lock_at_origin(e.id);
    crate::favorites::with_slider(e.id, true, || lr::locked(ui, lock.as_deref(), |ui| crate::slider_reveal::row(ui, crate::slider_reveal::of(e.id), s, |ui, s| (e.draw)(ui, s, doc))))
}

/// Set the slider of `e` back to neutral.
pub fn reset(e: &Entry, s: &mut Settings, doc: Option<&RawFacts>) {
    (e.reset)(s, doc);
}

/// Does the slider of `e` differ from neutral?
pub fn changed(e: &Entry, s: &Settings, doc: Option<&RawFacts>) -> bool {
    let mut t = s.clone();
    (e.reset)(&mut t, doc);
    t != *s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_respects_tone_slider_ranges() {
        for (raw, region, bound) in [(true, lr::HistRegion::Exposure, 5.0), (false, lr::HistRegion::Exposure, 3.0), (true, lr::HistRegion::Shadows, 1.0), (true, lr::HistRegion::Highlights, 1.0), (false, lr::HistRegion::Shadows, 2.0), (false, lr::HistRegion::Highlights, 2.0)] {
            let get = |s: &Settings| match region { lr::HistRegion::Exposure => s.exposure, lr::HistRegion::Shadows => s.shadow, lr::HistRegion::Highlights => s.highlight };
            let mut s = Settings::default();
            histogram_adjust(&mut s, region, raw, 0.25);
            assert_eq!(get(&s), 0.25);
            histogram_adjust(&mut s, region, raw, 100.0);
            assert_eq!(get(&s), bound);
            histogram_adjust(&mut s, region, raw, -200.0);
            assert_eq!(get(&s), -bound);
        }
    }

    #[test]
    fn ids_are_unique_english_and_stable() {
        let mut seen = std::collections::HashSet::new();
        for e in ENTRIES {
            assert!(seen.insert(e.id), "duplicate id {}", e.id);
            assert!(e.id.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c == '.'), "{}", e.id);
            assert!(e.id.contains('.'));
        }
        // stored in settings.json: these must never change
        for id in ["tone.exposure", "presence.dehaze", "white_balance.temperature", "effects.grain"] {
            assert!(find(id).is_some(), "{id}");
        }
    }

    /// Every id the panels draw by (`draw(ui, "…"`, `at_origin(ui, "…"`, lists of ids) is in the register: a typo
    /// would panic while drawing.
    #[test]
    fn ids_used_in_the_panels_exist() {
        let sources = [
            include_str!("main.rs"),
            include_str!("raw_app.rs"),
            include_str!("glow_ui.rs"),
            include_str!("highlight_ui.rs"),
            include_str!("detail_ui.rs"),
            include_str!("tone_eq_ui.rs"),
            include_str!("skin_ui.rs"),
            include_str!("harmony_ui.rs"),
            include_str!("hdr_output_ui.rs"),
            include_str!("ai_denoise_ui.rs"),
        ];
        let mut n = 0;
        for src in sources {
            for part in src.split('"').skip(1).step_by(2) {
                let prefix = part.split('.').next().unwrap_or("");
                let section = ENTRIES.iter().any(|e| e.id.split('.').next() == Some(prefix));
                if section && part.contains('.') && part.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c == '.') && !part.ends_with('.') {
                    assert!(find(part).is_some(), "unknown slider id {part}");
                    n += 1;
                }
            }
        }
        assert!(n >= 40, "{n}");
    }

    #[test]
    fn every_entry_draws_and_resets() {
        let ctx = egui::Context::default();
        for e in ENTRIES.iter().filter(|e| e.kind != For::Raw) {
            let mut s = Settings::default();
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                draw_favorite(ui, e, &mut s, None);
            });
            reset(e, &mut s, None);
            assert!(!changed(e, &s, None) || e.id.starts_with("noise.ai"), "{}", e.id);
        }
    }

    /// "Himmel schützen" reads 0 … 100 for Sigma (no raw facts) as for the other cameras (it showed "0,30").
    #[test]
    fn sky_protect_shows_percent_for_sigma() {
        let ctx = egui::Context::default();
        let mut s = Settings { sky_protect: 0.3, ..Settings::default() };
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            sky_protect(ui, &mut s, None);
        });
        let mut texts = Vec::new();
        for c in &out.shapes {
            if let egui::Shape::Text(t) = &c.shape {
                texts.push(t.galley.text().to_string());
            }
        }
        assert!(texts.iter().any(|t| t.trim() == "30"), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("0,3") || t.contains("0.3")), "{texts:?}");
        assert!((s.sky_protect - 0.3).abs() < 1e-6);
    }

    #[test]
    fn kinds_hide_sliders_of_the_other_camera() {
        assert!(find("tone.fill_light").unwrap().available(false) && find("tone.fill_light").unwrap().available(true));
        // whites and blacks: both kinds since 1.10.1 (Sigma: end points of its tone curve)
        assert!(find("tone.whites").unwrap().available(true) && find("tone.whites").unwrap().available(false));
        assert!(find("tone.blacks").unwrap().available(false));
        assert!(!find("sharpening.texture").unwrap().available(false));
        assert!(find("tone.exposure").unwrap().available(true) && find("tone.exposure").unwrap().available(false));
    }

    #[test]
    fn reset_sets_neutral_and_changed_follows() {
        let mut s = Settings::default();
        let e = find("tone.exposure").unwrap();
        assert!(!changed(e, &s, None));
        s.exposure = 1.0;
        s.contrast = 0.5;
        assert!(changed(e, &s, None));
        reset(e, &mut s, None);
        assert_eq!(s.exposure, 0.0);
        // only its own value
        assert_eq!(s.contrast, 0.5);
        let t = find("white_balance.tint").unwrap();
        s.wb_tint = 0.3;
        reset(t, &mut s, None);
        assert_eq!(s.wb_tint, 0.0);
    }
}
