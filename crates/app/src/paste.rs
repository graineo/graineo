//! "Copy settings" with selection:
//! When copying you choose the groups that are transferred on paste.

use develop::Settings;
use eframe::egui;

use crate::lr;

pub const GROUPS: [(&str, &str); N] = [
    ("Profil", "Farbmodus der Kamera bzw. Kamera-Look, Intensität, Kalibrierung, Farbtafel"),
    ("Weißabgleich", "Vorgabe, Pipette, Temperatur, Tönung"),
    ("Tonwert", "Belichtung, Kontrast, Lichter, Tiefen, Weiß, Schwarz, HDR"),
    ("Fill Light", "Fill Light, Rauschbremse"),
    ("Präsenz", "Dunst entfernen, Himmel schützen, Dynamik, Sättigung"),
    ("Ausgebrannte Lichter", "Lichter neutral, Lichter-Farbe, Lichter-Detail, Rekonstruktion"),
    ("Tonwert-Equalizer", "Belichtung je Helligkeitszone, Maske"),
    ("Gradationskurve", "Punktkurve RGB, Rot, Grün, Blau"),
    ("Schwarzweiß", "Behandlung und Schichtmischung"),
    ("Farbmischer", ""),
    ("Hauttöne", "Hautton, Hautsättigung"),
    ("Farbharmonie", "Harmonie, Drehung, Stärke, Breite, Haut schützen"),
    ("Schichtmischer", "Foveon-Schichten frei auf Rot, Grün, Blau verteilen"),
    ("Farbtonung", ""),
    ("Effekte", "Vignette, Korn, matte Tiefen"),
    ("Atmosphäre", "Nebel mit Tiefe: Menge, Dichte, Start, Farbe"),
    ("Film", "Filmsimulation: Film, Papier, Belichtung, Abzugsfarbe, Korn, Halation, Kontrast"),
    ("Objektivkorrekturen", "Objektivprofil bzw. chromatische Aberration"),
    ("Farbsäume", "Violett und Grün: Betrag, Farbton-Bereich"),
    ("Klarheit & Struktur", "Klarheit, Struktur"),
    ("Schärfen", "Foveon-Schärfe und zusätzliches Schärfen"),
    ("Rauschreduzierung", ""),
    ("Lokale Korrekturen", "Masken und lokale Regler"),
    ("Freistellen & Drehen", "Ausschnitt, Winkel, Perspektive, 90°-Drehung"),
];

/// Number of groups.
pub const N: usize = 24;

/// The current name of a group stored under an older name (camera defaults): "Farbstiche" and "Color Grading" were
/// renamed in 1.7.
pub fn canonical(name: &str) -> &str {
    match name {
        "Farbstiche" => "Ausgebrannte Lichter",
        "Color Grading" => "Farbtonung",
        n => n,
    }
}

/// Is group `i` offered? (The group "Atmosphäre" only with the experimental switch, `develop::experimental`; a group
/// that is not offered never transfers, see [`merge`].)
pub fn offered(i: usize) -> bool {
    GROUPS[i].0 != "Atmosphäre" || develop::experimental::enabled(develop::atmosphere::EXPERIMENT)
}

/// Position of a group in [`GROUPS`] (access by name so that new groups do not shift the
/// mapping).
fn index(name: &str) -> usize {
    GROUPS.iter().position(|(n, _)| *n == name).expect("unknown group")
}

/// Selected groups; crop is initially off, as in common photo apps.
#[derive(Clone, Copy)]
pub struct Groups(pub [bool; N]);

impl Groups {
    pub fn all() -> Self {
        Self([true; N])
    }
}

/// Groups that belong to a section of the Develop panel (for "Copy/paste section"
/// in the context menu of the section header).
pub fn for_section(title: &str) -> Option<Groups> {
    let names: &[&str] = match title {
        "Weißabgleich" => &["Weißabgleich"],
        "Tonwert" => &["Tonwert", "Fill Light"],
        "Präsenz" => &["Präsenz"],
        "Ausgebrannte Lichter" => &["Ausgebrannte Lichter"],
        "Tonwert-Equalizer" => &["Tonwert-Equalizer"],
        "Gradationskurve" => &["Gradationskurve"],
        "S/W-Mischung" => &["Schwarzweiß"],
        "Farbmischer" => &["Farbmischer"],
        "Hauttöne" => &["Hauttöne"],
        "Farbharmonie" => &["Farbharmonie"],
        "Schichtmischer" => &["Schichtmischer"],
        "Farbtonung" => &["Farbtonung"],
        "Kalibrierung" => &["Profil"],
        "Effekte" => &["Effekte"],
        "Atmosphäre" => &["Atmosphäre"],
        "Film" | "Filmsimulation" => &["Film"],
        "Objektivkorrekturen" => &["Objektivkorrekturen", "Farbsäume"],
        "Lokale Korrekturen" => &["Lokale Korrekturen"],
        "Details" => &["Klarheit & Struktur", "Schärfen"],
        "Rauschen" => &["Rauschreduzierung"],
        "Freistellen & Ausrichten" => &["Freistellen & Drehen"],
        _ => return None,
    };
    let mut g = [false; N];
    for n in names {
        g[index(n)] = true;
    }
    Some(Groups(g))
}

impl Default for Groups {
    fn default() -> Self {
        let mut g = [true; N];
        g[index("Freistellen & Drehen")] = false;
        Self(g)
    }
}

/// `s` with crop, rotation, perspective and all retouching (spots, red eyes, removed objects) of `photo`: they fit only
/// the picture they were made on. For ways that carry a whole development to another photo without asking for groups
/// (presets, changes to several photos at once).
pub fn with_geometry_and_retouching_of(s: &Settings, photo: &Settings) -> Settings {
    let mut out = merge(s, photo, &Groups::from_names(["Freistellen & Drehen"]));
    // the field of view goes with its photo ([`merge`] keeps the one of `s`)
    out.wide_angle.focal35 = photo.wide_angle.focal35;
    out.spots = photo.spots.clone();
    out.red_eyes = photo.red_eyes.clone();
    out.removals = photo.removals.clone();
    out
}

/// Transfers the selected groups from `src` to `dst`.
pub fn merge(dst: &Settings, src: &Settings, g: &Groups) -> Settings {
    let mut s = dst.clone();
    let on = |name: &str| g.0[index(name)];
    // the presence switch of 1.7 spans "Präsenz" and "Klarheit & Struktur": on both sides by its exact equivalent, so
    // each group carries only its own part
    let src_bypass = src.bypass.split_presence();
    if on("Präsenz") || on("Klarheit & Struktur") {
        s.bypass = s.bypass.split_presence();
    }
    // bitmap masks belong to one image: on the target they are computed again from their rule (subject, people),
    // click selections are left out (`masks::Document::for_other_photo`)
    // The photo the masks were copied from (it is part of the selection, or it is pasted onto itself) has this very
    // document with its rasters: it keeps them, nothing is pending there.
    if on("Lokale Korrekturen") && s.local != src.local { s.local = src.local.as_ref().and_then(|d| d.for_other_photo().0); }
    if on("Profil") {
        s.color_mode = src.color_mode.clone();
        // the look "Foveon 2003" is a variant of the development
        s.variant = src.variant;
        s.profile_amount = src.profile_amount;
        s.raw.look = src.raw.look.clone();
        s.raw.look_name = src.raw.look_name.clone();
        s.raw.look_package = src.raw.look_package.clone();
        // Calibration changes the primaries of the profile
        s.raw.calibration = src.raw.calibration;
        s.chart = src.chart.clone();
        s.bypass.calibration = src.bypass.calibration;
    }
    if on("Weißabgleich") {
        s.white_balance = src.white_balance.clone();
        s.wb_mult = src.wb_mult;
        s.wb_temp = src.wb_temp;
        s.wb_tint = src.wb_tint;
        s.raw.wb_mode = src.raw.wb_mode.clone();
        s.raw.temperature = src.raw.temperature;
        s.raw.tint = src.raw.tint;
        s.bypass.white_balance = src.bypass.white_balance;
    }
    if on("Tonwert") {
        s.exposure = src.exposure;
        s.contrast = src.contrast;
        let was_neutral = s.shadow == 0.0 && s.highlight == 0.0;
        s.highlight = src.highlight;
        s.shadow = src.shadow;
        develop::highlight_return::carry(&mut s, src);
        if src.process >= develop::process::V21 && (s.shadow != 0.0 || s.highlight != 0.0) {
            develop::process::shadows_highlights_touched(&mut s, was_neutral);
        }
        s.raw.whites = src.raw.whites;
        s.raw.highlight_recovery = src.raw.highlight_recovery;
        s.raw.blacks = src.raw.blacks;
        s.bypass.basic = src.bypass.basic;
        s.bypass.tone = src.bypass.tone;
        s.hdr = src.hdr;
    }
    if on("Fill Light") {
        s.fill_light = src.fill_light;
        s.noise_brake = src.noise_brake;
    }
    if on("Präsenz") {
        s.dehaze = src.dehaze;
        s.sky_protect = src.sky_protect;
        s.vibrance = src.vibrance;
        s.saturation = src.saturation;
        s.bypass.vibrance = src_bypass.vibrance;
        s.bypass.dehaze = src.bypass.dehaze;
    }
    // section "Details" since 1.8 (until 1.7 part of "Präsenz")
    if on("Klarheit & Struktur") {
        s.clarity = src.clarity;
        s.raw.texture = src.raw.texture;
        s.bypass.clarity = src_bypass.clarity;
    }
    if on("Ausgebrannte Lichter") {
        s.highlight_neutralize = src.highlight_neutralize;
        s.highlight_colour = src.highlight_colour;
        s.highlight_structure = src.highlight_structure;
        // also in "Tonwert", where the reconstruction stood until 1.7 (stored camera defaults keep it)
        s.raw.highlight_recovery = src.raw.highlight_recovery;
        s.bypass.casts = src.bypass.casts;
        s.bypass.highlights = src.bypass.highlights;
    }
    if on("Tonwert-Equalizer") {
        s.tone_eq = src.tone_eq.clone();
        s.bypass.tone_eq = src.bypass.tone_eq;
    }
    if on("Gradationskurve") {
        s.tone_curve = src.tone_curve.clone();
        s.bypass.curve = src.bypass.curve;
    }
    if on("Schwarzweiß") {
        develop::process::set_monochrome(&mut s, src.monochrome);
        s.mix = src.mix;
        s.gray_mix = src.gray_mix;
        s.bypass.bw_mix = src.bypass.bw_mix;
    }
    if on("Farbmischer") {
        s.hsl = src.hsl;
        s.hsl_width = src.hsl_width;
        if develop::process::smooth_mixer(src) {
            // the target photo is not known here: the safe side (a non-Sigma photo with colour noise reduction stays)
            develop::process::mixer_touched(&mut s, true);
        }
        s.bypass.mixer = src.bypass.mixer;
    }
    if on("Hauttöne") {
        s.skin_hue = src.skin_hue;
        s.skin_sat = src.skin_sat;
        s.bypass.skin = src.bypass.skin;
    }
    if on("Farbharmonie") {
        s.harmony = src.harmony;
        s.bypass.harmony = src.bypass.harmony;
    }
    if on("Schichtmischer") {
        s.layer_matrix = src.layer_matrix;
        s.bypass.layers = src.bypass.layers;
    }
    if on("Farbtonung") {
        s.grade_shadows = src.grade_shadows;
        s.grade_midtones = src.grade_midtones;
        s.grade_highlights = src.grade_highlights;
        s.grade_global = src.grade_global;
        s.grade_balance = src.grade_balance;
        s.bypass.grading = src.bypass.grading;
    }
    if on("Effekte") {
        s.vignette = src.vignette;
        s.vignette_mid = src.vignette_mid;
        s.grain_amount = src.grain_amount;
        s.grain_size = src.grain_size;
        s.grain_rough = src.grain_rough;
        s.grain_kind = src.grain_kind;
        s.grain_model_free = src.grain_model_free.clone();
        s.fade = src.fade;
        s.glow = src.glow;
        s.bypass.effects = src.bypass.effects;
        s.bypass.vignette = src.bypass.vignette;
        s.bypass.grain = src.bypass.grain;
        s.bypass.glow = src.bypass.glow;
    }
    if on("Atmosphäre") && offered(index("Atmosphäre")) {
        // the depth map belongs to the photo: the target keeps its own (empty: computed anew when it is drawn)
        s.atmosphere = develop::atmosphere::Atmosphere { depth_map: dst.atmosphere.depth_map.clone(), ..src.atmosphere.clone() };
        s.bypass.atmosphere = src.bypass.atmosphere;
    }
    if on("Film") {
        s.film = src.film.clone();
        s.look_origin = src.look_origin.clone();
        s.mono_film_from_layers = src.mono_film_from_layers;
        s.bypass.film = src.bypass.film;
    }
    if on("Objektivkorrekturen") {
        s.ca_mode = src.ca_mode;
        s.ca_profile = src.ca_profile;
        s.ca_red = src.ca_red;
        s.ca_blue = src.ca_blue;
        s.raw.lens = src.raw.lens;
        s.raw.lens_distortion = src.raw.lens_distortion;
        s.raw.lens_vignette = src.raw.lens_vignette;
        s.raw.lens_ca = src.raw.lens_ca;
        s.raw.lens_image = src.raw.lens_image;
        s.raw.lens_profile = src.raw.lens_profile.clone();
        s.bypass.lens = src.bypass.lens;
    }
    if on("Farbsäume") {
        s.defringe_purple_amount = src.defringe_purple_amount;
        s.defringe_purple_hue = src.defringe_purple_hue;
        s.defringe_green_amount = src.defringe_green_amount;
        s.defringe_green_hue = src.defringe_green_hue;
    }
    if on("Schärfen") {
        s.sigma_sharpness = src.sigma_sharpness;
        s.sharpen = src.sharpen;
        s.sharpen_radius = src.sharpen_radius;
        s.sharpen_mask = src.sharpen_mask;
        s.sharpen_method = src.sharpen_method;
        s.sharpen_noise = src.sharpen_noise;
        s.lens_deblur = src.lens_deblur;
        s.bypass.details = src.bypass.details;
        s.bypass.sharpen = src.bypass.sharpen;
        s.bypass.sharpening = src.bypass.sharpening;
    }
    if on("Rauschreduzierung") {
        s.bypass.details = src.bypass.details;
        s.bypass.noise = src.bypass.noise;
        // the noise brake stands in "Rauschen" since 1.7 (also in "Fill Light", where stored camera defaults have it)
        s.noise_brake = src.noise_brake;
        s.denoise = src.denoise;
        s.detail_fine = src.detail_fine;
        s.detail_structure = src.detail_structure;
        s.nr_luma = src.nr_luma;
        s.nr_chroma = src.nr_chroma;
        s.nr_banding = src.nr_banding;
        s.quattro_detail = src.quattro_detail;
        // binning (Quattro at high ISO) belongs to the noise
        s.binning = src.binning;
        s.raw.nr_luma = src.raw.nr_luma;
        s.raw.nr_luma_detail = src.raw.nr_luma_detail;
        s.raw.nr_color = src.raw.nr_color;
        s.raw.nr_color_detail = src.raw.nr_color_detail;
        s.raw.false_color = src.raw.false_color;
        s.raw.ai_denoise = src.raw.ai_denoise;
        s.raw.foveon_noise = src.raw.foveon_noise;
        s.raw.foveon_noise_kept = src.raw.foveon_noise_kept;
    }
    if on("Freistellen & Drehen") {
        s.crop = src.crop;
        s.crop_angle = src.crop_angle;
        s.perspective_v = src.perspective_v;
        s.perspective_h = src.perspective_h;
        s.perspective_guides = src.perspective_guides.clone();
        // the field of view belongs to the photo (its own EXIF or typed for it): never taken from the source, else a
        // series shot with another focal length would be rectified for the wrong angle; unknown (0) is filled from the
        // target's file when it is opened (`fill_wide_focal`)
        s.wide_angle = develop::wide_angle::WideAngle { focal35: dst.wide_angle.focal35, ..src.wide_angle.clone() };
        s.rotate = src.rotate;
    }
    s
}

/// "Copy settings" dialog (shared dialog component). Returns: copy confirmed.
pub fn dialog(ctx: &egui::Context, open: &mut bool, groups: &mut Groups, warning: Option<&str>) -> bool {
    use crate::dialog;
    let n = groups.0.iter().filter(|g| **g).count();
    let title = crate::trf!("{n} von {N} Gruppen kopieren", n = n, N = N);
    let a = dialog::show(
        ctx,
        "kopieren",
        &title,
        700.0,
        |ui| {
            if groups.0[index("Profil")] { if let Some(w) = warning { dialog::text(ui, w); dialog::hint(ui, crate::tr("Der vollständige Profilverweis wird mitkopiert.")); } }
            group_choice(ui, "kopieren-gruppen", groups);
        },
        dialog::Buttons::confirm(crate::tr("Kopieren"), n > 0),
    );
    if a != dialog::Answer::Open {
        *open = false;
    }
    a == dialog::Answer::Primary
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fog travels with its values, its depth map never: the target keeps its own (or none, then it is computed anew).
    #[test]
    fn the_fog_travels_without_the_depth_map() {
        develop::experimental::with(&["atmosphere"], the_fog_travels_without_the_depth_map_on)
    }

    fn the_fog_travels_without_the_depth_map_on() {
        let mut src = Settings::default();
        src.atmosphere = develop::atmosphere::Atmosphere { amount: 0.6, density: 0.3, depth_map: "sha256:src".into(), ..Default::default() };
        let mut dst = Settings::default();
        dst.atmosphere.depth_map = "sha256:dst".into();
        let g = Groups::from_names(["Atmosphäre"]);
        let out = merge(&dst, &src, &g);
        assert_eq!((out.atmosphere.amount, out.atmosphere.density), (0.6, 0.3));
        assert_eq!(out.atmosphere.depth_map, "sha256:dst");
        assert_eq!(merge(&Settings::default(), &src, &Groups::all()).atmosphere.depth_map, "");
        // not selected: nothing changes
        assert_eq!(merge(&dst, &src, &Groups::from_names(["Effekte"])).atmosphere, dst.atmosphere);
    }

    /// A bitmap mask is pending on another photo; the photo it was copied from keeps its raster (before: pasting
    /// onto a selection that holds the source left its mask without a raster).
    #[test]
    fn the_source_photo_keeps_its_rasters() {
        let doc: masks::Document = serde_json::from_value(serde_json::json!({"version": 4, "layers": [{"mask": {"type": "raster", "raster": "sha256:src", "source": {"kind": "scene", "part": "sky"}, "feather": 0.002}, "adjustments": {"exposure": -1.0}}]})).unwrap();
        let src = Settings { local: Some(doc.clone()), ..Default::default() };
        let g = Groups::from_names(["Lokale Korrekturen"]);
        assert_eq!(merge(&src, &src, &g).local, Some(doc));
        let other = merge(&Settings::default(), &src, &g).local.unwrap();
        assert!(crate::raster_fill::has_empty_leaf(&Some(other)));
    }

    /// The wide-angle correction travels, its field of view never (the target keeps its own; unknown
    /// stays unknown until the target's file gives it).
    #[test]
    fn wide_angle_keeps_target_focal_length() {
        let mut src = Settings::default();
        src.wide_angle = develop::wide_angle::WideAngle { on: true, amount: 0.7, left: 0.3, focal35: 14.0, ..Default::default() };
        let mut dst = Settings::default();
        dst.wide_angle.focal35 = 24.0;
        let all = Groups::from_names(["Freistellen & Drehen"]);
        let out = merge(&dst, &src, &all);
        assert_eq!((out.wide_angle.on, out.wide_angle.amount, out.wide_angle.left), (true, 0.7, 0.3));
        assert_eq!(out.wide_angle.focal35, 24.0, "target keeps its focal length");
        assert_eq!(merge(&Settings::default(), &src, &all).wide_angle.focal35, 0.0, "unknown stays unknown, never the source's");
        // a preset (look scope) as well
        let p = crate::presets::Preset { name: "x".into(), settings: src.clone(), scope: Default::default(), hint: String::new() };
        assert_eq!(p.apply(&dst).wide_angle.focal35, 24.0);
    }

    /// The look "Foveon 2003" (variant of the development) and its intensity travel with the group "Profil", nothing
    /// else carries them. Every Foveon class reads the variant its own way (a RAW photo never shows it).
    #[test]
    fn foveon_look_travels_with_the_profile() {
        let src = Settings { variant: develop::RenderVariant::Foveon2003, profile_amount: 0.6, exposure: 0.5, ..Settings::default() };
        let out = merge(&Settings::default(), &src, &Groups::from_names(["Profil"]));
        assert_eq!((out.variant, out.profile_amount, out.exposure), (develop::RenderVariant::Foveon2003, 0.6, 0.0));
        let other = merge(&Settings::default(), &src, &Groups::from_names(["Tonwert"]));
        assert_eq!(other.variant, develop::RenderVariant::Standard);
        // the standard comes across as well: pasting a photo without the look takes it off
        let back = merge(&src, &Settings::default(), &Groups::from_names(["Profil"]));
        assert_eq!(back.variant, develop::RenderVariant::Standard);
    }

    /// Every value of "Basic" and "Colour casts" travels with copy/paste: with all groups and section by section.
    #[test]
    fn light_and_color_complete() {
        let mut src = Settings { exposure: 0.5, contrast: 0.3, highlight: -0.4, shadow: 0.6, fill_light: 0.7, noise_brake: develop::NoiseBrake::ColorGrain, ..Settings::default() };
        src.dehaze = 0.25;
        src.clarity = 0.2;
        src.vibrance = 0.15;
        src.saturation = -0.1;
        src.highlight_neutralize = 0.45;
        src.white_balance = Some("Sunlight".into());
        src.wb_temp = 0.1;
        src.wb_tint = -0.1;
        src.raw.whites = 0.2;
        src.raw.blacks = -0.2;
        src.raw.texture = 0.3;
        src.raw.wb_mode = "daylight".into();
        src.bypass.basic = true;
        src.bypass.casts = true;
        let fields = |s: &Settings| {
            (
                (s.exposure, s.contrast, s.highlight, s.shadow, s.fill_light, s.noise_brake, s.dehaze, s.clarity, s.vibrance, s.saturation),
                (s.highlight_neutralize, s.white_balance.clone(), s.wb_temp, s.wb_tint),
                (s.raw.whites, s.raw.blacks, s.raw.texture, s.raw.wb_mode.clone(), s.bypass.basic, s.bypass.casts),
            )
        };
        let d = Settings::default();
        assert_eq!(fields(&merge(&d, &src, &Groups::all())), fields(&src));
        // the former basic settings are two sections since 1.7
        let wb = merge(&d, &src, &for_section("Weißabgleich").unwrap());
        let basic = merge(&wb, &src, &for_section("Tonwert").unwrap());
        // presence is a section of its own since 1.7
        let presence = merge(&basic, &src, &for_section("Präsenz").unwrap());
        // clarity and texture belong to "Details" since 1.8
        assert_eq!((presence.clarity, presence.raw.texture, presence.vibrance), (0.0, 0.0, 0.15));
        let details = merge(&presence, &src, &for_section("Details").unwrap());
        let both = merge(&details, &src, &for_section("Ausgebrannte Lichter").unwrap());
        assert_eq!(fields(&both), fields(&src));
        // the cast section copies only its own sliders and switch
        let casts = merge(&d, &src, &for_section("Ausgebrannte Lichter").unwrap());
        assert_eq!((casts.highlight_neutralize, casts.bypass.casts), (0.45, true));
        assert_eq!((casts.dehaze, casts.exposure, casts.bypass.basic), (0.0, 0.0, false));
        // and "Basic" no longer takes the cast sliders
        assert_eq!(basic.highlight_neutralize, 0.0);
        // the groups renamed in 1.7 are found under their old names (stored camera defaults)
        assert_eq!(Groups::from_names(["Farbstiche", "Color Grading"]).0, Groups::from_names(["Ausgebrannte Lichter", "Farbtonung"]).0);
    }

    /// The presence switch of 1.7 covered clarity and texture too: pasted by group, each group takes only its part,
    /// on the source and on the target.
    #[test]
    fn old_presence_switch_split_by_group() {
        use develop::settings::Section;
        let old = Settings { clarity: 0.4, vibrance: 0.3, bypass: develop::settings::Bypass { presence: true, ..Default::default() }, ..Settings::default() };
        let on = Settings { clarity: 0.1, vibrance: 0.1, ..Settings::default() };
        // source off by the old field: "Präsenz" takes vibrance off, clarity of the target keeps acting
        let p = merge(&on, &old, &for_section("Präsenz").unwrap());
        assert!(p.bypass.off(Section::Presence) && !p.bypass.off(Section::Sharpening));
        assert_eq!((p.effective().clarity, p.effective().vibrance), (0.1, 0.0));
        let d = merge(&on, &old, &for_section("Details").unwrap());
        assert!(!d.bypass.off(Section::Presence) && d.bypass.off(Section::Sharpening));
        assert_eq!((d.effective().clarity, d.effective().vibrance), (0.0, 0.1));
        // target off by the old field: pasting "Präsenz" leaves its clarity off
        let t = merge(&old, &on, &for_section("Präsenz").unwrap());
        assert_eq!((t.effective().clarity, t.effective().vibrance), (0.0, 0.1));
        // a group that does not touch presence leaves the old field as stored
        assert!(merge(&old, &on, &for_section("Tonwert").unwrap()).bypass.presence);
    }
}

/// Choice of the groups as two columns of checkboxes with "All" / "None" (copy dialog and "Transfer settings").
pub fn group_choice(ui: &mut egui::Ui, id: &str, groups: &mut Groups) {
    crate::dialog::options(ui, |ui| {
        egui::Grid::new(id).num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
            let mut shown = 0;
            for (i, (name, hint)) in GROUPS.iter().enumerate().filter(|(i, _)| offered(*i)) {
                ui.vertical(|ui| {
                    ui.set_width(310.0);
                    crate::lr::checkbox(ui, &mut groups.0[i], crate::tr(name));
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        ui.add(egui::Label::new(egui::RichText::new(if hint.is_empty() { " " } else { crate::tr(hint) }).small().color(lr::TEXT_DIM())).wrap());
                    });
                });
                shown += 1;
                if shown % 2 == 0 {
                    ui.end_row();
                }
            }
        });
        ui.horizontal(|ui| {
            if crate::lr::secondary_button_sized(ui, None, "Alle", 0.0, 20.0).clicked() {
                groups.0 = [true; N];
            }
            if crate::lr::secondary_button_sized(ui, None, "Keine", 0.0, 20.0).clicked() {
                groups.0 = [false; N];
            }
        });
    });
}

impl Groups {
    /// Names of the chosen groups (stored by name, so new groups do not shift a remembered choice).
    pub fn names(&self) -> Vec<&'static str> {
        GROUPS.iter().zip(self.0).filter(|(_, on)| *on).map(|((n, _), _)| *n).collect()
    }

    /// Groups from stored names; unknown names are ignored.
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let mut g = [false; N];
        for n in names {
            let n = canonical(n);
            if let Some(i) = GROUPS.iter().position(|(x, _)| *x == n) {
                g[i] = true;
            }
        }
        Self(g)
    }

    pub fn count(&self) -> usize {
        self.0.iter().filter(|g| **g).count()
    }
}

#[cfg(test)]
mod group_tests {
    use super::*;

    #[test]
    fn names_round_trip_and_ignore_unknown() {
        let g = Groups::default();
        let back = Groups::from_names(g.names().into_iter().chain(["gibt es nicht"]));
        assert_eq!(back.0, g.0);
        assert_eq!(g.count(), N - 1);
        assert!(!g.names().contains(&"Freistellen & Drehen"));
    }
}
