//! Develop presets: a categorised library
//! (Foveon specials; films live in the "Film" section) plus user
//! presets under `~/Library/Application Support/graineo/presets.json`.
//!
//! The values come from our own research (characteristics
//! of the films or the Sigma color modes, translated into our parameter space – estimated, not
//! measured). Filter and toning presets only affect their own part (layer mixing or
//! color grading) and can therefore be combined with a film preset. What belongs to the single photo (crop, rotation,
//! perspective, retouching, white balance, noise reduction of Sigma photos …) no look preset touches
//! ([`with_photo_bound_from`]).

use std::path::PathBuf;

use develop::Settings;
use serde::{Deserialize, Serialize};

/// Which settings a preset overrides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    /// The whole look: everything except what belongs to the single photo ([`with_photo_bound_from`])
    #[default]
    Look,
    /// Only black & white + layer mixing
    Mix,
    /// Only color grading and matte shadows
    Toning,
    /// Only the film simulation (`settings.film`): darkroom recipes
    Film,
    /// Only the Foveon detail bands of the Merrill (`detail_fine`, `detail_structure`)
    Detail,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub settings: Settings,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub hint: String,
}

impl Preset {
    /// Applies the preset to `cur` (only the parts within its scope).
    pub fn apply(&self, cur: &Settings) -> Settings {
        let p = &self.settings;
        let mut s = cur.clone();
        match self.scope {
            Scope::Look => {
                s = with_photo_bound_from(p, cur);
            }
            Scope::Mix => {
                develop::process::set_monochrome(&mut s, true);
                s.mix = p.mix;
            }
            Scope::Toning => {
                s.grade_shadows = p.grade_shadows;
                s.grade_midtones = p.grade_midtones;
                s.grade_highlights = p.grade_highlights;
                s.grade_balance = p.grade_balance;
                s.fade = p.fade;
            }
            Scope::Film => {
                s.film = p.film.clone();
                s.mono_film_from_layers = true;
            }
            Scope::Detail => {
                s.detail_fine = p.detail_fine;
                s.detail_structure = p.detail_structure;
                // a photo stored with the former switch off gets Sigma's detail processing back
                s.denoise = true;
            }
        }
        s
    }

    /// The film settings of this recipe (for the darkroom recipe book): always enabled.
    pub fn film_recipe(&self) -> develop::film::FilmSettings {
        develop::film::FilmSettings { active: true, ..self.settings.film.clone() }
    }
}

/// The look `preset` with everything that belongs to the single photo taken from `photo`. The only place that says what
/// a look preset leaves alone: [`Preset::apply`] keeps it on the target (also with older presets that still hold it),
/// [`own_preset_settings`] leaves it out of a new one.
fn with_photo_bound_from(preset: &Settings, photo: &Settings) -> Settings {
    // crop, rotation, perspective and retouching: the same list as for several photos at once
    let p = crate::paste::with_geometry_and_retouching_of(preset, photo);
    Settings {
        denoise: photo.denoise,
        detail_fine: photo.detail_fine,
        detail_structure: photo.detail_structure,
        nr_luma: photo.nr_luma,
        nr_chroma: photo.nr_chroma,
        nr_banding: photo.nr_banding,
        quattro_detail: photo.quattro_detail,
        // binning belongs to the noise of the photo, not to a look
        binning: photo.binning,
        // the white balance belongs to the light of the photo: mode and picked gains of Sigma photos, mode and Kelvin/tint
        // of all others. Only Sigma's fine sliders (`wb_temp`, `wb_tint`) are relative to it and part of a look.
        white_balance: photo.white_balance.clone(),
        wb_mult: photo.wb_mult,
        raw: develop::settings::RawAdjust { wb_mode: photo.raw.wb_mode.clone(), temperature: photo.raw.temperature, tint: photo.raw.tint, ..p.raw },
        bypass: develop::settings::Bypass { white_balance: photo.bypass.white_balance, ..p.bypass },
        view: photo.view,
        view_gain_ev: photo.view_gain_ev,
        view_rescue: photo.view_rescue,
        // Fringe removal is a lens correction, not a look
        defringe_purple_amount: photo.defringe_purple_amount,
        defringe_purple_hue: photo.defringe_purple_hue,
        defringe_green_amount: photo.defringe_green_amount,
        defringe_green_hue: photo.defringe_green_hue,
        // the colour checker correction calibrates camera and light of one photo, not a look
        chart: photo.chart.clone(),
        // the depth map of the fog belongs to the photo (the target keeps its own, or computes it anew)
        atmosphere: develop::atmosphere::Atmosphere { depth_map: photo.atmosphere.depth_map.clone(), ..p.atmosphere },
        // bitmap masks come along only where their rule computes them anew (as pasting)
        local: p.local.as_ref().and_then(|d| d.for_other_photo().0),
        ..p
    }
}

/// The settings of a new own preset made from a photo: without what belongs only to that photo.
pub fn own_preset_settings(s: &Settings) -> Settings {
    with_photo_bound_from(s, &Settings::default())
}

/// New user recipe from the current film settings (scope film).
pub fn recipe(name: &str, film: &develop::film::FilmSettings) -> Preset {
    Preset {
        name: name.trim().to_string(),
        settings: Settings { film: develop::film::FilmSettings { active: true, ..film.clone() }, ..Settings::default() },
        scope: Scope::Film,
        hint: String::new(),
    }
}

/// Exchange format of a single recipe file (JSON, English keys).
const RECIPE_FORMAT: &str = "graineo-recipe";

#[derive(Serialize, Deserialize)]
struct RecipeFile {
    format: String,
    version: u32,
    name: String,
    film: develop::film::FilmSettings,
}

/// Recipe as JSON text for exchange.
pub fn recipe_json(p: &Preset) -> String {
    let d = RecipeFile { format: RECIPE_FORMAT.into(), version: 1, name: p.name.clone(), film: p.film_recipe() };
    serde_json::to_string_pretty(&d).unwrap_or_default()
}

/// Largest recipe file the import reads (bytes).
pub const RECIPE_MAX_BYTES: u64 = 1 << 20;

/// Read a recipe from an exchange file.
pub fn read_recipe(json: &str) -> Result<Preset, String> {
    let d: RecipeFile = serde_json::from_str(json).map_err(|e| crate::trf!("Keine Filmlook-Datei: {e}", e = e))?;
    if d.format != RECIPE_FORMAT {
        return Err(crate::tr("Keine graineo-Filmlook-Datei.").into());
    }
    if d.version > 1 {
        return Err(crate::trf!("Der Filmlook stammt aus einer anderen Version von graineo (Format {a}).", a = d.version));
    }
    if d.name.trim().is_empty() {
        return Err(crate::tr("Der Filmlook hat keinen Namen.").into());
    }
    if d.film.stock.is_empty() {
        return Err(crate::tr("Der Filmlook nennt keinen Film.").into());
    }
    Ok(recipe(&d.name, &d.film))
}

#[cfg(test)]
mod recipe_tests {
    use super::*;

    /// The filters act as in front of black-and-white film: a blue sky gets darker from none over yellow and orange to
    /// red, and lighter with blue. The stored shares are bottom / middle / top (red / green / blue sensitive layer).
    #[test]
    fn black_and_white_filters_darken_the_blue_sky_in_order() {
        let mix = |name: &str| library().into_iter().flat_map(|c| c.presets).find(|p| p.scope == Scope::Mix && p.name == name).expect(name).settings.mix;
        let names = ["Blaufilter", "Ohne Filter (Summe)", "Gelbfilter", "Orangefilter", "Rotfilter"];
        for pair in names.windows(2) {
            assert!(mix(pair[0])[2] > mix(pair[1])[2], "top layer: {} > {}", pair[0], pair[1]);
        }
        for pair in names[1..].windows(2) {
            assert!(mix(pair[0])[0] < mix(pair[1])[0], "bottom layer: {} < {}", pair[0], pair[1]);
        }
        assert!(mix("Rotfilter")[0] > 0.7 && mix("Grünfilter")[1] > 0.6);
        // measured on photos (`GRAINEO_TEST_SKY_PHOTOS`, with a blue sky; `GRAINEO_TEST_BLUE_PHOTOS`, without one: their
        // bluest pixels)
        let photos = ["GRAINEO_TEST_SKY_PHOTOS", "GRAINEO_TEST_BLUE_PHOTOS"].map(|v| std::env::var_os(v).map(|l| std::env::split_paths(&l).collect::<Vec<_>>()).unwrap_or_default());
        for (path, has_sky) in photos[0].iter().map(|p| (p, true)).chain(photos[1].iter().map(|p| (p, false))) {
            let render = |s: &Settings| develop::spp::render_full(path, s, develop::SppEngine::Fast).expect("render").0;
            let colour = render(&Settings::default());
            let rgb = |i: usize| [0, 1, 2].map(|c| colour.data[i * 3 + c] as f32);
            let mut sky: Vec<usize> = (0..colour.data.len() / 3).step_by(97).filter(|&i| rgb(i)[2] > 16000.0).collect();
            if has_sky {
                sky.retain(|&i| rgb(i)[2] > 1.25 * rgb(i)[0] && rgb(i)[2] > rgb(i)[1]);
            } else {
                let blue = |i: usize| rgb(i)[2] / (rgb(i)[0] + rgb(i)[1]).max(1.0);
                sky.sort_by(|&a, &b| blue(b).total_cmp(&blue(a)));
                sky.truncate(sky.len() / 100);
            }
            assert!(sky.len() > 500, "{}: too few blue pixels ({})", path.display(), sky.len());
            let mean = [0, 1, 2].map(|c| sky.iter().map(|&i| rgb(i)[c] as f64).sum::<f64>() / sky.len() as f64 / 257.0);
            eprintln!("{}: mean colour of the blue pixels {mean:.0?}", path.display());
            let level = |name: &str| {
                let img = render(&Settings { monochrome: true, mix: mix(name), ..Default::default() });
                sky.iter().map(|&i| img.data[i * 3] as f64).sum::<f64>() / sky.len() as f64 / 257.0
            };
            let levels = names.map(level);
            eprintln!("{}: {} sky pixels; {}; Grünfilter {:.1}", path.display(), sky.len(), names.iter().zip(levels).map(|(n, l)| format!("{n} {l:.1}")).collect::<Vec<_>>().join(", "), level("Grünfilter"));
            assert!(levels.windows(2).all(|w| w[0] > w[1]), "{}: {levels:?}", path.display());
        }
    }

    #[test]
    fn portrait_preset_sets_only_the_detail_bands() {
        let p = library().into_iter().flat_map(|c| c.presets).find(|p| p.name == "Porträt (natürlich)").expect("preset");
        let cur = Settings { exposure: 0.4, ..Settings::default() };
        let s = p.apply(&cur);
        assert_eq!((s.detail_fine * 100.0).round(), 30.0);
        assert_eq!((s.detail_structure * 100.0).round(), 120.0);
        assert_eq!(s.exposure, 0.4);
    }

    /// The colour checker correction stays with the photo it was measured on: a look preset neither carries it to
    /// another photo nor removes the other photo's own; a new own preset leaves it out.
    #[test]
    fn look_preset_never_carries_the_colour_checker() {
        let chart = |v: f32| develop::color_checker::ChartCorrection { matrix: [[v, 1.0 - v, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], delta_e: [3.0, 1.0] };
        let p = Preset { name: "x".into(), settings: Settings { exposure: 0.5, chart: Some(chart(0.9)), ..Settings::default() }, scope: Scope::Look, hint: String::new() };
        let none = p.apply(&Settings::default());
        assert_eq!((none.exposure, none.chart.is_none()), (0.5, true));
        let own = p.apply(&Settings { chart: Some(chart(0.8)), ..Settings::default() });
        assert_eq!(own.chart.map(|c| c.matrix[0][0]), Some(0.8));
        assert!(own_preset_settings(&p.settings).chart.is_none());
    }

    #[test]
    fn recipe_affects_only_the_film() {
        let mut film = develop::film::FilmSettings { stock: "kodak_trix_400".into(), film_dev: 11.0, paper_grade: 4.0, ..Default::default() };
        film.paper_matte = 1.5;
        let r = recipe("Hart", &film);
        assert_eq!(r.scope, Scope::Film);
        let mut cur = Settings::default();
        cur.exposure = 0.7;
        let applied = r.apply(&cur);
        assert_eq!(applied.exposure, 0.7, "other sliders stay");
        assert!(applied.film.active && applied.film.stock == "kodak_trix_400" && applied.film.film_dev == 11.0 && applied.film.paper_matte == 1.5);
    }

    /// An own preset never carries what belongs to the photo it was made on: removed objects stay with that photo,
    /// bitmap masks only come along as their rule (computed again on the other photo); also for older presets that
    /// still hold them.
    #[test]
    fn own_preset_leaves_photo_bound_parts_behind() {
        use masks::{Adjustments, Document, Instances, Layer, Mask, RasterSource};
        let id = format!("sha256:{}", "a".repeat(64));
        let removal = develop::spots::Removal { center: [0.5, 0.5], radius: 0.1, region: [0.3, 0.3, 0.4, 0.4], patch: format!("sha256:{}", "b".repeat(64)), ..Default::default() };
        let layer = |source| Layer::new(Mask::Raster { raster: id.clone(), source, feather: 0.0, range: None, edge: 0.0 }, Adjustments { exposure: 1.0, ..Default::default() });
        let local = Document { version: 3, layers: vec![layer(RasterSource::Subject { instances: Instances::All }), layer(RasterSource::Painted)] };
        let photo = Settings { exposure: 0.4, removals: vec![removal.clone()], local: Some(local), ..Settings::default() };
        let check = |s: &Settings| {
            let text = serde_json::to_string(s).unwrap();
            assert!(!text.contains("sha256:"), "no raster or patch names: {text}");
            let d = s.local.as_ref().expect("subject mask comes along as its rule");
            assert_eq!(d.layers.len(), 1);
        };
        let made = own_preset_settings(&photo);
        assert!(made.removals.is_empty());
        assert_eq!(made.exposure, 0.4);
        check(&made);
        // an older preset that still holds them: applying leaves the target's own removals and drops the rest
        let old = Preset { name: "alt".into(), settings: photo, scope: Scope::Look, hint: String::new() };
        let own = develop::spots::Removal { center: [0.1, 0.1], patch: format!("sha256:{}", "c".repeat(64)), ..removal };
        let target = Settings { removals: vec![own.clone()], ..Settings::default() };
        let applied = old.apply(&target);
        assert_eq!(applied.removals, vec![own]);
        assert_eq!(applied.exposure, 0.4);
        check(&Settings { removals: Vec::new(), ..applied });
    }

    /// Crop, rotation, perspective, retouching and white balance stay with the photo: a new own preset holds none of
    /// them, and an older preset that still does changes nothing of them on the photo it is applied to.
    #[test]
    fn geometry_retouching_and_white_balance_stay_with_the_photo() {
        use develop::spots::{RedEye, Spot};
        let spot = |x: f32| Spot { clone: true, center: [x, 0.5], source: [0.6, 0.6], radius: 0.02, opacity: 1.0 };
        let eye = |x: f32| RedEye { center: [x, 0.4], size: [0.01, 0.01], angle: 0.0, density: 1.0, darken: 0.5 };
        let photo = |v: f32, focal35: f32| {
            let mut s = Settings { crop: [0.5, 0.5, v, v], crop_angle: v, perspective_v: v, perspective_h: -v, rotate: (v * 10.0) as u8 % 4, ..Settings::default() };
            s.wide_angle = develop::wide_angle::WideAngle { on: true, amount: v, focal35, ..Default::default() };
            s.spots = vec![spot(v)];
            s.red_eyes = vec![eye(v)];
            s.raw.wb_mode = "custom".into();
            (s.raw.temperature, s.raw.tint) = (3000.0 + 1000.0 * v, v);
            s
        };
        let bound = |s: &Settings| {
            (
                (s.crop, s.crop_angle, s.perspective_v, s.perspective_h, s.perspective_guides.clone(), s.wide_angle.clone(), s.rotate),
                (s.spots.clone(), s.red_eyes.clone(), s.removals.clone()),
                (s.raw.wb_mode.clone(), s.raw.temperature, s.raw.tint),
            )
        };
        let source = Settings { exposure: 0.4, ..photo(0.7, 14.0) };
        let made = own_preset_settings(&source);
        assert_eq!(made.exposure, 0.4);
        assert_eq!(bound(&made), bound(&Settings::default()));
        let old = Preset { name: "alt".into(), settings: source, scope: Scope::Look, hint: String::new() };
        let new = Preset { settings: made, ..old.clone() };
        for target in [Settings::default(), photo(0.9, 24.0)] {
            for p in [&old, &new] {
                let applied = p.apply(&target);
                assert_eq!(applied.exposure, 0.4);
                assert_eq!(bound(&applied), bound(&target));
            }
        }
    }

    /// The depth map of the fog belongs to the photo it was computed for: a new preset holds none, applying one keeps
    /// the target's own map (also for older presets and the hover preview, which use `apply`).
    #[test]
    fn the_depth_map_of_the_fog_stays_with_its_photo() {
        let fog = |map: &str| develop::atmosphere::Atmosphere { amount: 0.5, depth_map: map.into(), ..Default::default() };
        let photo = Settings { atmosphere: fog("sha256:aaaa"), ..Settings::default() };
        let made = own_preset_settings(&photo);
        assert_eq!((made.atmosphere.amount, made.atmosphere.depth_map.as_str()), (0.5, ""));
        let old = Preset { name: "alt".into(), settings: photo, scope: Scope::Look, hint: String::new() };
        let applied = old.apply(&Settings { atmosphere: fog("sha256:bbbb"), ..Settings::default() });
        assert_eq!((applied.atmosphere.amount, applied.atmosphere.depth_map.as_str()), (0.5, "sha256:bbbb"));
        let applied = old.apply(&Settings::default());
        assert_eq!(applied.atmosphere.depth_map, "");
    }

    /// Own presets live in the app's data folder (`GRAINEO_DATA_DIR` for test apps and test runs), never in the
    /// real one of the installed app.
    #[test]
    fn presets_file_follows_data_dir() {
        let p = path().unwrap();
        assert_eq!(p, library::data_dir().join("presets.json"));
        if let Some(real) = sysdirs::app_data_dir() {
            assert!(!p.starts_with(real.join(sysdirs::APP)), "{p:?}");
        }
    }

    #[test]
    fn exchange_file_roundtrip_and_errors() {
        let film = develop::film::FilmSettings { stock: "ilford_hp5_plus".into(), paper_tone: 0.4, taking_filter: "orange21".into(), ..Default::default() };
        let r = recipe(" HP5 warm ", &film);
        assert_eq!(r.name, "HP5 warm");
        let json = recipe_json(&r);
        assert!(json.contains("\"format\": \"graineo-recipe\"") && json.contains("\"paper_tone\""));
        let read_back = read_recipe(&json).unwrap();
        assert_eq!(read_back.name, "HP5 warm");
        assert_eq!(read_back.film_recipe(), r.film_recipe());
        assert!(read_recipe("{}").is_err());
        assert!(read_recipe("kein json").is_err());
        let foreign = json.replace("graineo-recipe", "anderes");
        assert!(read_recipe(&foreign).unwrap_err().contains("graineo"));
    }

    #[test]
    fn bundled_film_recipes_carry_their_film_values() {
        let lib = library();
        let cat = lib.iter().find(|c| c.name == "Film-Rezepte").expect("category");
        assert!(cat.presets.len() >= 6);
        for p in &cat.presets {
            let f = p.film_recipe();
            assert!(f.active && !f.stock.is_empty(), "{}", p.name);
        }
    }
}

pub struct Category {
    pub name: &'static str,
    pub presets: Vec<Preset>,
}

fn path() -> Option<PathBuf> {
    // same location as the library (test runs: GRAINEO_DATA_DIR), otherwise ~/Library/Application Support/graineo
    Some(library::data_dir().join("presets.json"))
}

/// Shorthand for the library.
#[derive(Default, Clone)]
struct P {
    mode: Option<&'static str>,
    temp: f32,
    tint: f32,
    ev: f64,
    k: f64,
    li: f64,
    ti: f64,
    fl: f32,
    dy: f32,
    sa: f32,
    /// Layer mixing top / middle / bottom (as noted in the research)
    mix: Option<[f32; 3]>,
    s: [f32; 2],
    m: [f32; 2],
    l: [f32; 2],
    bal: f32,
    fade: f32,
    grain: [f32; 3],
    vig: [f32; 2],
    /// Tone curve (RGB), empty = none
    curve: Vec<[f32; 2]>,
}

impl P {
    fn build(self, name: &str, hint: &str, scope: Scope) -> Preset {
        let d = Settings::default();
        let mono = self.mix.is_some();
        let settings = Settings {
            monochrome: mono,
            color_mode: self.mode.map(String::from),
            exposure: self.ev,
            contrast: self.k,
            highlight: self.li,
            shadow: self.ti,
            fill_light: self.fl,
            vibrance: self.dy,
            saturation: self.sa,
            wb_temp: self.temp,
            wb_tint: self.tint,
            // The library notes top/middle/bottom; internally the order is bottom/middle/top
            mix: self.mix.map(|[o, m, u]| [u, m, o]).unwrap_or(d.mix),
            grade_shadows: if self.s[1] > 0.0 { self.s } else { d.grade_shadows },
            grade_midtones: if self.m[1] > 0.0 { self.m } else { d.grade_midtones },
            grade_highlights: if self.l[1] > 0.0 { self.l } else { d.grade_highlights },
            grade_balance: self.bal,
            fade: self.fade,
            grain_amount: self.grain[0],
            // the built-in looks keep their value-noise grain (they were made with it)
            grain_kind: if self.grain[0] > 0.0 { develop::settings::GrainKind::Digital } else { d.grain_kind },
            grain_size: if self.grain[0] > 0.0 { self.grain[1] } else { d.grain_size },
            grain_rough: if self.grain[0] > 0.0 { self.grain[2] } else { d.grain_rough },
            vignette: self.vig[0],
            vignette_mid: if self.vig[0] != 0.0 { self.vig[1] } else { d.vignette_mid },
            tone_curve: develop::ToneCurve { rgb: self.curve, ..Default::default() },
            ..d
        };
        Preset { name: name.into(), settings, scope, hint: hint.into() }
    }
}

/// Foveon detail bands of the preset "Porträt (natürlich)" (fine, structure), tuned on Merrill portraits.
pub const PORTRAIT_DETAIL: [f32; 2] = [0.3, 1.2];

/// Built-in library (cannot be deleted).
/// The presets shown in the "Presets" panel: without film looks (own section) and without the
/// black & white filters (shown as color dots at the black & white mix).
pub fn presets_library() -> Vec<Category> {
    library().into_iter().filter(|c| !matches!(c.name, "Film-Rezepte" | "Schwarzweiß-Filter")).collect()
}

pub fn library() -> Vec<Category> {
    use Scope::*;
    let look = |p: P, n: &str, h: &str| p.build(n, h, Look);
    let mix = |p: P, n: &str, h: &str| p.build(n, h, Mix);
    let detail = |[fine, structure]: [f32; 2], n: &str, h: &str| {
        let mut preset = P::default().build(n, h, Detail);
        preset.settings.detail_fine = fine;
        preset.settings.detail_structure = structure;
        preset
    };
    // Layer shares as with Sigma: 0 … 1, sum 1 (presets with small negative values are scaled back accordingly)
    let bw = |m: [f32; 3]| {
        let c = m.map(|v| v.max(0.0));
        let sum: f32 = c.iter().sum();
        Some(c.map(|v| (v / sum * 1000.0).round() / 1000.0))
    };
    vec![
        Category {
            name: "Film-Rezepte",
            presets: vec![
                film_recipe("ilford_hp5_plus", |f| { f.format_mm = 60.0; f.paper = Some("ilford_multigrade_fb_classic".into()); f.paper_grade = 3.0; f.taking_filter = "gelb15".into(); f.taking_filter_amount = 1.0; f.layer_exposure = true; f.grain_balance = true; }, P::default(), "Sigma-Analog", "Bei Sigma Merrill direkt aus den Foveon-Schichten belichtet, Korn statt Sensorrauschen; HP5 mit Gelbfilter auf Barytpapier"),
                film_recipe("kodak_portra_400", |f| { f.exposure = 0.7; f.print_warmth = 0.25; f.grain = 0.6; }, P::default(), "Portra · hell & warm", "Überbelichtetes Portra 400: luftig, weiche Haut, warme Lichter"),
                film_recipe("kodak_gold_200", |f| { f.print_exposure = -0.5; f.print_warmth = 0.4; f.paper_gamma = 1.15; f.grain = 0.5; }, P::default(), "Gold · warm & klar", "Gold 200, heller und warmer Abzug: satte Orange- und Brauntöne, warme Haut, sauberes Weiß, wenig Korn"),
                film_recipe("kodak_ektar_100", |f| { f.paper_gamma = 1.1; f.grain = 0.4; }, P::default(), "Ektar · kräftig", "Satte Farben, feines Korn – für Landschaft"),
                film_recipe("fujifilm_velvia_100", |f| { f.grain = 0.4; }, P::default(), "Velvia · Landschaft", "Diafilm mit sehr kräftigen Grün- und Blautönen"),
                film_recipe("kodak_kodachrome_64", |f| { f.exposure = -0.2; }, P::default(), "Kodachrome · klassisch", "Warmer, dichter Dia-Look"),
                film_recipe("kodak_vision3_500t", |f| { f.auto_balance = false; f.grain = 0.8; f.halation = 1.5; }, P::default(), "Vision3 500T · Nacht", "Kunstlicht-Kinofilm ungefiltert: kühl, Lichthöfe um Lichter"),
                film_recipe("kodak_trix_400", |f| { f.format_mm = 35.0; f.grain = 1.0; f.film_gamma = 1.15; }, P::default(), "Tri-X · Reportage", "Kleinbild-Korn und kräftiger Kontrast"),
                film_recipe("kodak_trix_400", |f| { f.format_mm = 35.0; f.film_dev = 11.0; f.paper_grade = 4.0; f.paper_matte = 1.7; f.grain = 1.2; }, P::default(), "Tri-X · hart & körnig", "Lange Entwicklung, hartes mattes Papier: tiefe Schatten, grobes Korn"),
                film_recipe("kodak_trix_400", |f| { f.format_mm = 35.0; f.film_dev = 6.0; f.paper_grade = 2.0; f.paper_matte = 1.5; }, P::default(), "Tri-X · weich & matt", "Kurze Entwicklung, weiches mattes Papier: lange Tonskala, angehobene Schwarztöne"),
                // the hard look that was Tri-X's default until 1.10.1 (9 min, grade 3), pushed one stop on top
                film_recipe("kodak_trix_400", |f| { f.format_mm = 35.0; f.film_dev = 11.0; f.push = 1.0; f.paper_grade = 2.0; f.paper_gamma = 1.05; f.grain = 1.3; f.grain_size = 1.3; }, P { li: -0.4, ..P::default() }, "Tri-X 400 · Reportage hart", "Push auf EI 800, harter Abzug, grobes Korn, Lichter nachbelichtet"),
                film_recipe("kodak_trix_400", |f| { f.format_mm = 35.0; f.film_dev = 6.0; f.paper_grade = 1.0; }, P::default(), "Tri-X 400 · Lange Skala", "Kurze Entwicklung, Papier Grad 1: Zeichnung von den Tiefen bis in die Lichter"),
                film_recipe("ilford_hp5_plus", |f| { f.format_mm = 35.0; f.paper_grade = 3.0; f.grain = 1.0; }, P::default(), "HP5 · Reportage", "Klassischer Kleinbild-Abzug auf Papier Grad 3"),
                film_recipe("ilford_delta_100", |f| { f.format_mm = 35.0; f.paper_grade = 3.0; f.grain = 0.8; }, P::default(), "Delta 100 · fein", "Feinkörnig und sauber, kräftiger Abzug"),
                film_recipe("fujifilm_acros_100_ii", |f| { f.format_mm = 35.0; f.paper_grade = 3.0; f.paper_gamma = 1.1; }, P::default(), "Acros · tief", "Sehr feines Korn, satte Schwarztöne"),
                film_recipe("kodak_tmax_400", |f| { f.format_mm = 35.0; f.paper_grade = 3.0; f.film_dev = 9.0; }, P::default(), "T-Max · klar", "Feines Korn, hohe Schärfe, kräftiger Kontrast"),
                film_recipe("agfa_scala_200x", |f| { f.format_mm = 35.0; f.film_dev = 400.0; f.paper_matte = 3.0; }, P::default(), "Scala · verblasst hart", "Hartes Schwarzweiß-Dia mit angehobenen Schwarztönen: klare Zeichnung, matter Schleier"),
                film_recipe("agfa_scala_200x", |f| { f.format_mm = 35.0; f.film_dev = 400.0; }, P::default(), "Scala · klar hart", "Push auf EI 400: sehr kontrastreiches, dichtes Schwarzweiß-Dia"),
                film_recipe("ilford_delta_100", |f| { f.format_mm = 35.0; f.paper_grade = 2.0; f.paper_matte = 2.5; }, P::default(), "Delta 100 · verblasst", "Weicher Abzug mit mattem, angehobenem Schwarz"),
                film_recipe("kodak_trix_400", |f| { f.format_mm = 35.0; f.paper = Some("kodak_portra_endura".into()); f.print_warmth = 0.28; f.paper_matte = 0.8; f.grain = 1.0; }, P::default(), "Warmton · fein", "Schwarzweißfilm auf Farbpapier mit einem Hauch Gelb: leicht warme Mitten und Lichter, die Tiefen bleiben neutral"),
                film_recipe("kodak_trix_400", |f| { f.format_mm = 35.0; f.paper = Some("kodak_portra_endura".into()); f.print_warmth = -0.28; f.paper_matte = 0.8; f.grain = 1.0; }, P::default(), "Kühlton · fein", "Schwarzweißfilm auf Farbpapier mit einem Hauch Kühle: leicht bläuliche Mitten und Lichter"),
                film_recipe("ilford_ortho_plus", |f| { f.format_mm=35.0; f.paper_grade=4.0; f.film_dev=10.0; }, P::default(), "Ortho · hart", "Orthochromatischer Film, lange Entwicklung und hartes Papier Grad 4"),
                film_recipe("ilford_delta_100", |f| { f.format_mm = 35.0; f.paper_grade = 4.0; }, P::default(), "Delta 100 · hart", "Fein und scharf auf hartem Papier: kräftige, klare Kontraste"),
                film_recipe("ilford_hp5_plus", |f| { f.format_mm = 35.0; f.paper_grade = 2.0; f.paper_matte = 2.5; }, P::default(), "HP5 · verblasst", "Weiches Korn, matter Abzug mit angehobenen Schwarztönen"),
                film_recipe("ilford_fp4_plus", |f| { f.format_mm = 35.0; f.paper_grade = 2.0; f.paper_matte = 2.5; }, P::default(), "FP4 · verblasst", "Fein und weich, matter Abzug mit angehobenen Schwarztönen"),
                film_recipe("ilford_delta_3200", |f| { f.format_mm = 35.0; f.film_dev = 12.0; f.paper_grade = 2.0; f.grain = 1.2; }, P::default(), "Delta 3200 · Nachtkorn", "Hohe Empfindlichkeit, grobes Korn, weicher Abzug"),
            ],
        },
        Category {
            name: "Schwarzweiß-Filter",
            presets: vec![
                mix(P { mix: bw([0.33, 0.33, 0.34]), ..P::default() }, "Ohne Filter (Summe)", "Alle drei Schichten gleich – Standard der Kamera"),
                mix(P { mix: bw([0.24, 0.37, 0.39]), ..P::default() }, "Gelbfilter", "Blau leicht gedämpft – Wolken werden sichtbar"),
                mix(P { mix: bw([0.15, 0.4, 0.45]), ..P::default() }, "Orangefilter", "Himmel dunkler, Haut glatter"),
                mix(P { mix: bw([-0.1, 0.25, 0.85]), ..P::default() }, "Rotfilter", "Dramatischer, fast schwarzer Himmel"),
                mix(P { mix: bw([0.25, 0.65, 0.1]), ..P::default() }, "Grünfilter", "Laub hell, Haut dunkler"),
                mix(P { mix: bw([0.95, 0.15, -0.1]), ..P::default() }, "Blaufilter", "Dunst und Atmosphäre betont"),
            ],
        },
        Category {
            name: "Foveon-Spezial",
            presets: vec![
                look(P { mix: bw([0.65, 0.45, -0.1]), k: 0.8, grain: [0.1, 0.8, 0.3], ..P::default() }, "Orthochromatisch", "Kein Rot: Lippen und Haut werden dunkel, Himmel hell"),
                look(
                    P { mix: bw([1.2, -0.2, 0.0]), k: 0.4, fade: 0.05, vig: [-0.4, 0.5], grain: [0.3, 1.2, 0.6], ..P::default() },
                    "Frühe Glasplatte",
                    "Nur blauempfindlich: Rot und Grün werden schwarz, Himmel weiß",
                ),
                look(
                    P { mix: bw([-0.2, 0.4, 0.8]), k: 1.0, fl: 0.5, vig: [-0.3, 0.5], grain: [0.6, 1.6, 0.7], ..P::default() },
                    "Infrarot-Look (HIE)",
                    "Simuliert: dunkler Himmel, untere Schicht betont (die Merrill hat einen IR-Sperrfilter)",
                ),
                look(P { mix: bw([1.0, 0.0, 0.0]), k: 0.3, ..P::default() }, "Top-Layer-Monochrom", "Nur die obere Schicht: rauschärmste, schärfste Schicht, fast panchromatisch – auch für hohe ISO"),
                look(
                    P { mix: bw([-0.2, 0.3, 0.9]), k: 0.8, ti: -0.3, vig: [-0.3, 0.5], grain: [0.2, 1.0, 0.4], ..P::default() },
                    "Untere Schicht (Rot/IR)",
                    "Die tiefste Schicht dominiert – Korn kaschiert ihr Rauschen",
                ),
                look(P { k: 0.3, fl: 0.4, li: -0.3, dy: 0.2, ..P::default() }, "Merrill-Pop", "Mikrokontrast und „3D“-Eindruck betont, Schatten mit Fill Light geöffnet"),
                look(P { mode: Some("FCBlue"), k: 0.4, sa: 0.1, grain: [0.1, 0.8, 0.3], ..P::default() }, "SD9-Klassik", "Die Anmutung der frühen Foveon-Kameras"),
                detail(PORTRAIT_DETAIL, "Porträt (natürlich)", "Foveon: feinste Detailebene zurückgenommen, Struktur betont – ruhige, natürliche Haut, klare Augen und Wimpern"),
            ],
        },
    ]
}

pub fn load() -> Vec<Preset> {
    let Some(p) = path() else { return Vec::new() };
    let Ok(s) = sysdirs::vfs::read_to_string(&p) else { return Vec::new() };
    match serde_json::from_str(&s) {
        Ok(v) => v,
        Err(e) => {
            // keep the broken file for the user instead of overwriting it with the next save
            eprintln!("presets {}: {e}", p.display());
            let _ = library::files::set_aside_broken(&p);
            Vec::new()
        }
    }
}

pub fn save(presets: &[Preset]) {
    if let Some(p) = path() {
        if let Some(dir) = p.parent() {
            let _ = sysdirs::vfs::create_dir_all(dir);
        }
        if let Ok(old) = sysdirs::vfs::read_to_string(&p) {
            if serde_json::from_str::<Vec<Preset>>(&old).is_err() {
                let _ = library::files::set_aside_broken(&p);
            }
        }
        if let Ok(json) = serde_json::to_string_pretty(presets) {
            if let Err(e) = library::files::write_atomic(&p, json.as_bytes()) {
                eprintln!("presets {}: {e}", p.display());
            }
        }
    }
}

/// Preset with film: profile ID, film fine settings and remaining sliders (scope look).
fn film_recipe(stock: &str, tune: impl Fn(&mut develop::film::FilmSettings), p: P, name: &str, hint: &str) -> Preset {
    let mut preset = p.build(name, hint, Scope::Look);
    let f = &mut preset.settings.film;
    f.active = true;
    f.stock = stock.to_string();
    tune(f);
    preset
}

#[cfg(test)] mod tool_recipe_tests {
 use super::*;
 #[test] fn new_darkroom_fields_survive_recipe_exchange(){
 let f=develop::film::FilmSettings{active:true,stock:"ilford_ortho_plus".into(),preflash:0.25,preflash_warmth:0.2,optics:"soft".into(),camera_blur_um:Some(4.),diffusion:"mist".into(),diffusion_amount:0.3,diffusion_enlarger:true,halation_type:"red".into(),scan_black:0.02,scan_white:0.9,scan_auto:true,..Default::default()};
 let p=recipe("Probe",&f);let text=recipe_json(&p);assert_eq!(read_recipe(&text).unwrap().film_recipe(),f);
 let old=read_recipe(r#"{"format":"graineo-recipe","version":1,"name":"Alt","film":{"active":true,"stock":"ilford_hp5_plus"}}"#).unwrap();assert_eq!(old.settings.film.preflash,0.);assert_eq!(old.settings.film.scan_white,1.);assert!(old.settings.film.optics.is_empty());
 }
}
