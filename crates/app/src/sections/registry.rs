//! Register of the sections of the trays.
//!
//! One static list of every section a tray draws ([`SECTIONS`]): its tray, its stable English key (stored in
//! `settings.json`) and its German title (the translation key it is drawn with). The list stands in the default order
//! of each tray – the only place that order is defined: the dispatch of a tray (`sections::dispatch`) sorts the
//! sections handed to it into this order before it applies the user's order. Sections a tray draws only for some
//! photos (Sigma or other cameras, colour or black & white) are all listed; those that never appear together stand
//! where the other one would (B&W mix at the place of the colour mixer).
//!
//! From the register come: the key of a title ([`key_of`]), the title of a key ([`title_of`]), the trays whose
//! sections can move into zones of the side panels ([`movable`]), and the check that what a tray
//! draws in a frame is registered and in register order ([`check_code_order`], used by the monkey test and the tests;
//! the dispatch keeps the order, so it catches sections drawn past it),
//! and the start state of every section (open or closed when never opened or closed, [`default_open`]).
//!
//! Sections outside a tray (the library's left panel, sections in another section's body, the Look tool) and a tool's
//! own groups (the corrections of a mask) only open and close: they stand in [`PLAIN`] and [`LOCAL`] with their start
//! state; their key still comes from [`key_of`] (folded title).

/// A tray: a panel whose top-level sections can be re-sorted and detached (`section_dock::scope`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayDef {
    pub name: &'static str,
    /// its sections can be moved into zones of the side panels (`panel_zones`)
    pub movable: bool,
}

/// A section of a tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionDef {
    pub tray: &'static str,
    /// stable, English, lower case (`settings.json`: order, floating fields, zones, open state)
    pub key: &'static str,
    /// German title = translation key
    pub title: &'static str,
    /// open when it was never opened or closed (its start state; test hooks may open it, `Section::default_open`)
    pub default_open: bool,
    /// hidden unless this experimental feature is on ([`develop::experimental`]); `None`: always there
    pub experimental: Option<&'static str>,
}

/// The trays, in no particular order.
pub static TRAYS: &[TrayDef] = &[
    TrayDef { name: "edit", movable: true },
    TrayDef { name: "info", movable: true },
    TrayDef { name: "darkroom-negative", movable: true },
    TrayDef { name: "darkroom-print", movable: true },
    TrayDef { name: "darkroom-dodge", movable: true },
    TrayDef { name: "sensor", movable: false },
    // trays of tools whose content has no sections of the register (their own groups are local)
    TrayDef { name: "masks", movable: false },
    TrayDef { name: "retouch", movable: false },
    TrayDef { name: "other", movable: false },
];

/// A section open at the start.
const fn s(tray: &'static str, key: &'static str, title: &'static str) -> SectionDef {
    SectionDef { tray, key, title, default_open: true, experimental: None }
}

/// A section closed at the start.
const fn c(tray: &'static str, key: &'static str, title: &'static str) -> SectionDef {
    SectionDef { tray, key, title, default_open: false, experimental: None }
}

/// A section closed at the start that exists only while the experimental feature `feature` is on.
const fn hidden(tray: &'static str, key: &'static str, title: &'static str, feature: &'static str) -> SectionDef {
    SectionDef { tray, key, title, default_open: false, experimental: Some(feature) }
}

impl SectionDef {
    /// Is the section there (not an experimental one that is switched off)?
    pub fn available(&self) -> bool {
        self.experimental.is_none_or(develop::experimental::enabled)
    }
}

/// Every section of every tray, per tray in default order. The register is the one source of a tray's default order:
/// a tray hands its sections to its dispatch in any order (`sections::dispatch`), they are drawn in the user's order,
/// and sections the user never moved stand where this list has them.
pub static SECTIONS: &[SectionDef] = &[
    // Develop → Edit (`App::develop_sections`, `raw_app`), in the order a photographer typically works (before
    // 1.8 the order of the code, `store::EDIT_ORDER_BEFORE_1_8`, migrated in `store::load`)
    s("edit", "favorites", "Favoriten"),
    // light & tone
    s("edit", "white_balance", "Weißabgleich"),
    s("edit", "tone", "Tonwert"),
    s("edit", "presence", "Präsenz"),
    c("edit", "tone_curve", "Gradationskurve"),
    c("edit", "tone_equalizer", "Tonwert-Equalizer"),
    // colour: the colour mixer, in black & white the B&W mix at its place (never drawn together)
    c("edit", "color_mixer", "Farbmischer"),
    s("edit", "bw_layer_mix", "S/W-Mischung"),
    c("edit", "skin_tones", "Hauttöne"),
    c("edit", "color_grading", "Farbtonung"),
    c("edit", "color_harmony", "Farbharmonie"),
    // detail
    c("edit", "sharpening", "Details"),
    s("edit", "noise", "Rauschen"),
    // corrections (title of `color_casts` renamed, key kept)
    c("edit", "lens", "Objektivkorrekturen"),
    c("edit", "color_casts", "Ausgebrannte Lichter"),
    // look
    c("edit", "effects", "Effekte"),
    // hidden in 1.11, switch `atmosphere` ([`develop::experimental`])
    hidden("edit", "atmosphere", "Atmosphäre", develop::atmosphere::EXPERIMENT),
    // calibration: Sigma, colour only
    c("edit", "layer_mixer", "Schichtmischer"),
    // Info (library and Develop, `library_ui.rs`)
    s("info", "rating", "Bewertung"),
    // only for a RAW+JPEG pair (library_pair_view.rs)
    s("info", "pair", "Paar"),
    // only for a frame of a merged photo, and for a merged photo (library_merge_marks.rs)
    s("info", "part_of", "Teil von"),
    s("info", "merged", "Zusammengefügt"),
    s("info", "metadata", "Metadaten"),
    c("info", "capture_details", "Aufnahmedetails"),
    s("info", "ai", "KI"),
    s("info", "people", "Personen"),
    s("info", "keywords", "Stichwörter"),
    c("info", "collections", "Sammlungen"),
    // Sensor (`App::sensor_controls`, `sensor_ui.rs`, `apple_raw.rs`)
    s("sensor", "pipeline", "Pipeline"),
    // Sigma …
    s("sensor", "ansicht", "Ansicht"),
    s("sensor", "verarbeitungsstufen", "Verarbeitungsstufen"),
    s("sensor", "parade_waveform", "Parade & Waveform"),
    s("sensor", "rohhistogramm_belichtung", "Rohhistogramm & Belichtung"),
    s("sensor", "messfeld_rauschen_snr", "Messfeld (Rauschen & SNR)"),
    s("sensor", "kalibrierdaten_camf", "Kalibrierdaten (CAMF)"),
    c("sensor", "schichten_exportieren", "Schichten exportieren"),
    c("sensor", "aufnahme", "Aufnahme"),
    // … or Bayer / X-Trans
    s("sensor", "ueberlagerungen", "Überlagerungen"),
    s("sensor", "darstellung", "Darstellung"),
    s("sensor", "am_zeiger", "Am Zeiger"),
    s("sensor", "raw_histogramm", "RAW-Histogramm"),
    s("sensor", "rauschabstand_snr", "Rauschabstand (SNR)"),
    s("sensor", "legende", "Legende"),
    s("sensor", "kennzahlen", "Kennzahlen"),
    // Darkroom (`darkroom_panel.rs`, `darkroom.rs`, `darkroom_extended.rs`, `darkroom_border.rs`)
    s("darkroom-negative", "sigma_analog", "Sigma-Analog"),
    s("darkroom-negative", "entwicklung", "Entwicklung"),
    s("darkroom-negative", "korn_lichthof", "Korn & Lichthof"),
    s("darkroom-negative", "farbton", "Farbton"),
    s("darkroom-negative", "aufnahmefilter", "Aufnahmefilter"),
    c("darkroom-negative", "erweitert", "Erweitert"),
    s("darkroom-print", "papier", "Papier"),
    s("darkroom-print", "grad_und_papierton", "Grad und Papierton"),
    s("darkroom-print", "abzug", "Abzug"),
    s("darkroom-print", "rand_rahmen", "Rand & Rahmen"),
    s("darkroom-dodge", "abwedeln_nachbelichten", "Abwedeln / Nachbelichten"),
];

/// Sections outside the trays (the library's left panel, sections inside another section's body, the Look tool): their
/// title and whether they are open at the start. Open state stored as `panel/<key>`.
pub static PLAIN: &[(&str, bool)] = &[
    ("Bibliothek", true),
    ("Nach Datum", false),
    ("Ordner", true),
    ("Sammlungen", true),
    // the people navigator of the library
    ("Navigator", true),
    // the placeholder of the info panel without a photo
    ("Metadaten", true),
    ("Kalibrierung", false),
];

/// A tool's own groups (`Section::local`): their group, salt (open state `local/<salt>`) and start state.
pub static LOCAL: &[(&str, &str, bool)] = &[
    ("activity", "activity-running", true),
    ("activity", "activity-background", true),
    ("activity", "activity-errors", true),
    ("activity", "activity-done", true),
    // the library's fach (left): its lists are cards of the column
    ("library", "library-open-folder", true),
    ("library", "library-library", true),
    ("library", "library-date", false),
    ("library", "library-folders", true),
    ("library", "library-collections", true),
    // the fach VERLAUF (left, global): its three sections are cards of the column
    ("history", "history-edits", true),
    ("history", "history-imports", true),
    ("history", "history-exports", true),
    // the fach ORDNEN (right, library): chapters, photos set aside, the story band
    ("order", "order-chapters", true),
    ("order", "order-aside", true),
    ("look", "look-look", true),
    ("look", "look-presets", true),
    ("look", "look-calibration", false),
    ("masks", "mask-exact", false),
    ("masks", "mask-light", true),
    ("masks", "mask-curve", false),
    ("masks", "mask-color", false),
    ("masks", "mask-details", false),
    // the parts of the darkroom's fächer (`area_tray::Parts`, salt `<area>-<key>`): fixed cards, open state remembered
    ("darkroom-left", "darkroom-sigma_analog", false),
    ("darkroom-left", "darkroom-entwicklung", true),
    ("darkroom-left", "darkroom-korn_lichthof", true),
    ("darkroom-left", "darkroom-farbton", false),
    ("darkroom-left", "darkroom-aufnahmefilter", false),
    ("darkroom-left", "darkroom-erweitert", false),
    ("darkroom-right", "darkroom-papier", false),
    ("darkroom-right", "darkroom-grad_und_papierton", true),
    ("darkroom-right", "darkroom-abzug", true),
    ("darkroom-right", "darkroom-rand_rahmen", false),
    ("darkroom-right", "darkroom-dodge_new", true),
    ("darkroom-right", "darkroom-dodge_masks", true),
    ("darkroom-right", "darkroom-own", true),
    ("darkroom-right", "darkroom-built_in", true),
    // the parts of the fach DRUCKEN (`area_tray::Parts`, salt `print-<key>`): fixed cards, open state remembered
    ("print-layout", "print-paper", true),
    ("print-layout", "print-margins", false),
    ("print-layout", "print-grid", false),
    ("print-layout", "print-sheet", false),
    ("print-layout", "print-layout_more", false),
    ("print-image", "print-size", true),
    ("print-image", "print-stroke", false),
    ("print-image", "print-text", false),
    ("print-image", "print-exif", false),
    ("print-image", "print-image_more", false),
    ("print-output", "print-printer", true),
    ("print-output", "print-color", false),
    ("print-output", "print-quality", false),
    ("print-output", "print-output_more", false),
];

/// The start state of section `title`: in tray `tray` from [`SECTIONS`], outside the trays (`None`) from [`PLAIN`].
/// `None`: not registered.
pub fn default_open(tray: Option<&str>, title: &str) -> Option<bool> {
    match tray {
        Some(t) => SECTIONS.iter().find(|d| d.tray == t && d.title == title).map(|d| d.default_open),
        None => PLAIN.iter().find(|(t, _)| *t == title).map(|(_, o)| *o),
    }
}

/// The group and start state of a tool's own group `salt` ([`LOCAL`]).
pub fn local(salt: &str) -> Option<(&'static str, bool)> {
    LOCAL.iter().find(|(_, s, _)| *s == salt).map(|(g, _, o)| (*g, *o))
}

/// Titles of sections outside the trays whose key is not the folded title (kept from before the register).
const OTHER_KEYS: &[(&str, &str)] = &[("Kalibrierung", "calibration")];

/// The tray `name`, if it is one.
pub fn tray(name: &str) -> Option<&'static TrayDef> {
    TRAYS.iter().find(|t| t.name == name)
}

/// Can the sections of tray `name` move into zones of the side panels?
pub fn movable(name: &str) -> bool {
    tray(name).is_some_and(|t| t.movable)
}

/// The sections of tray `name` in default order.
pub fn sections_of(tray: &str) -> impl Iterator<Item = &'static SectionDef> + '_ {
    SECTIONS.iter().filter(move |d| d.tray == tray && d.available())
}

/// The keys of tray `name` in default order.
pub fn default_order(tray: &str) -> Vec<String> {
    sections_of(tray).map(|d| d.key.to_string()).collect()
}

/// English key of a section title (the titles are German translation keys): the register's key, else the title
/// folded to ASCII (stable, no translation involved).
pub fn key_of(title: &str) -> String {
    if let Some(d) = SECTIONS.iter().find(|d| d.title == title) {
        return d.key.to_string();
    }
    if let Some((_, k)) = OTHER_KEYS.iter().find(|(t, _)| *t == title) {
        return k.to_string();
    }
    fold(title)
}

/// A title folded to an ASCII key: umlauts spelt out, lower case, every other run of characters one `_`.
fn fold(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        match c {
            'ä' | 'Ä' => out.push_str("ae"),
            'ö' | 'Ö' => out.push_str("oe"),
            'ü' | 'Ü' => out.push_str("ue"),
            'ß' => out.push_str("ss"),
            c if c.is_ascii_alphanumeric() => out.push(c.to_ascii_lowercase()),
            _ => {
                if !out.ends_with('_') && !out.is_empty() {
                    out.push('_');
                }
            }
        }
    }
    out.trim_end_matches('_').to_string()
}

/// German title (translation key) of item `tray/key` (or a bare key), for the placeholder of a section never drawn
/// yet; an unknown key with its underscores as spaces.
pub fn title_of(item: &str) -> String {
    let (tray, key) = item.split_once('/').unwrap_or(("", item));
    SECTIONS
        .iter()
        .find(|d| d.key == key && (tray.is_empty() || d.tray == tray))
        .or_else(|| SECTIONS.iter().find(|d| d.key == key))
        .map_or_else(|| key.replace('_', " "), |d| d.title.to_string())
}

/// What is wrong with the code order `code` drawn by tray `tray` in a frame: a section not registered for the tray,
/// or two sections in another order than in the register. `None`: all right (also for a tray that is not registered,
/// e.g. the tests' own trays).
pub fn check_code_order(tray: &str, code: &[String]) -> Option<String> {
    if self::tray(tray).is_none() {
        return None;
    }
    let order = default_order(tray);
    let mut last: Option<(usize, &str)> = None;
    for k in code {
        let Some(i) = order.iter().position(|o| o == k) else { return Some(format!("section {tray}/{k} is not registered")) };
        if let Some((j, prev)) = last {
            if i < j {
                return Some(format!("tray {tray}: {k} drawn after {prev}, the register has it before"));
            }
        }
        last = Some((i, k));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `key_of` before the register (1.8.0-test.7), the oracle: every title must keep its key.
    fn key_of_before(title: &str) -> String {
        let known = match title {
            "Weißabgleich" => "white_balance",
            "Tonwert" => "tone",
            "Präsenz" => "presence",
            "Ausgebrannte Lichter" => "color_casts",
            "Tonwert-Equalizer" => "tone_equalizer",
            "Gradationskurve" => "tone_curve",
            "S/W-Mischung" => "bw_layer_mix",
            "Farbmischer" => "color_mixer",
            "Hauttöne" => "skin_tones",
            "Farbharmonie" => "color_harmony",
            "Kalibrierung" => "calibration",
            "Farbtonung" => "color_grading",
            "Effekte" => "effects",
            "Atmosphäre" => "atmosphere",
            "Schichtmischer" => "layer_mixer",
            "Objektivkorrekturen" => "lens",
            "Details" => "sharpening",
            "Rauschen" => "noise",
            "Favoriten" => "favorites",
            "Navigator" => "navigator",
            "Vorgaben" => "presets",
            "Verlauf" => "history",
            "Bewertung" => "rating",
            "Paar" => "pair",
            "Teil von" => "part_of",
            "Zusammengefügt" => "merged",
            "Metadaten" => "metadata",
            "Aufnahmedetails" => "capture_details",
            "KI" => "ai",
            "Personen" => "people",
            "Stichwörter" => "keywords",
            "Sammlungen" => "collections",
            _ => "",
        };
        if known.is_empty() {
            fold(title)
        } else {
            known.to_string()
        }
    }

    #[test]
    fn every_title_keeps_the_key_it_had_before_the_register() {
        for d in SECTIONS {
            assert_eq!(key_of(d.title), d.key, "{}/{}", d.tray, d.title);
            assert_eq!(key_of_before(d.title), d.key, "{}/{}: the stored key must not change", d.tray, d.title);
        }
        for t in ["Kalibrierung", "Bibliothek", "Nach Datum", "Ordner", "Genau", "Größe", "Ab & zu (neu)"] {
            assert_eq!(key_of(t), key_of_before(t), "{t}");
        }
        assert_eq!(key_of("Größe"), "groesse");
    }

    #[test]
    fn keys_are_english_lower_case_and_unique_per_tray() {
        for d in SECTIONS {
            assert!(!d.key.is_empty() && d.key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'), "{d:?}");
            assert!(tray(d.tray).is_some(), "{d:?}: tray not registered");
            assert_eq!(SECTIONS.iter().filter(|o| o.tray == d.tray && o.key == d.key).count(), 1, "{d:?} twice");
            // one title, one key, in every tray (the open state of a section outside a tray is stored by title)
            assert!(SECTIONS.iter().filter(|o| o.title == d.title).all(|o| o.key == d.key), "{d:?}");
        }
    }

    /// The start states moved from the call sites into the register: as the call sites had them.
    #[test]
    fn start_states_as_at_the_call_sites_before() {
        develop::experimental::with(&["atmosphere"], start_states_as_at_the_call_sites_before_all)
    }

    fn start_states_as_at_the_call_sites_before_all() {
        let closed: Vec<&str> = SECTIONS.iter().filter(|d| !d.default_open).map(|d| d.key).collect();
        assert_eq!(
            closed,
            // (in register order; the Edit tray's default order changed on 04.12.2026, its start states did not)
            vec!["tone_curve", "tone_equalizer", "color_mixer", "skin_tones", "color_grading", "color_harmony", "sharpening", "lens", "color_casts", "effects", "atmosphere", "layer_mixer", "capture_details", "collections", "schichten_exportieren", "aufnahme", "erweitert"]
        );
        assert_eq!(default_open(Some("info"), "Sammlungen"), Some(false));
        assert_eq!(default_open(None, "Sammlungen"), Some(true));
        assert_eq!(default_open(None, "Nach Datum"), Some(false));
        assert_eq!(default_open(Some("edit"), "Nach Datum"), None);
        assert_eq!(local("mask-light"), Some(("masks", true)));
        assert_eq!(local("mask-curve"), Some(("masks", false)));
        assert_eq!(local("nothing"), None);
    }

    /// The Edit tray's default order: favourites; light & tone; colour; detail; corrections; look;
    /// calibration.
    #[test]
    fn the_edit_tray_stands_in_the_order_a_photographer_works() {
        develop::experimental::with(&["atmosphere"], the_edit_tray_stands_in_the_order_a_photographer_works_all)
    }

    fn the_edit_tray_stands_in_the_order_a_photographer_works_all() {
        assert_eq!(
            default_order("edit"),
            vec![
                "favorites", "white_balance", "tone", "presence", "tone_curve", "tone_equalizer", "color_mixer", "bw_layer_mix", "skin_tones", "color_grading",
                "color_harmony", "sharpening", "noise", "lens", "color_casts", "effects", "atmosphere", "layer_mixer",
            ]
        );
    }

    /// Atmosphere is hidden in 1.11: without the experimental switch it is nowhere (register, transfer groups, fog not
    /// effective), and a photo without fog keeps its fingerprint; with the switch everything is there.
    #[test]
    fn atmosphere_is_hidden_without_the_switch() {
        assert!(!default_order("edit").contains(&"atmosphere".to_string()));
        assert!(sections_of("edit").all(|d| d.key != "atmosphere"));
        let i = crate::paste::GROUPS.iter().position(|(n, _)| *n == "Atmosphäre").unwrap();
        assert!(!crate::paste::offered(i));
        let fog = develop::Settings { atmosphere: develop::atmosphere::Atmosphere { amount: 0.8, depth: false, ..Default::default() }, ..Default::default() };
        assert!(!develop::atmosphere::active(&fog));
        let pasted = crate::paste::merge(&develop::Settings::default(), &fog, &crate::paste::Groups::all());
        assert!(pasted.atmosphere.is_default(), "the group does not transfer while hidden");
        assert_eq!(engine::fingerprint::settings_fp(&develop::Settings::default()), engine::fingerprint::settings_fp(&develop::Settings { atmosphere: Default::default(), ..Default::default() }));
        develop::experimental::with(&["atmosphere"], || {
            assert!(default_order("edit").contains(&"atmosphere".to_string()));
            assert!(crate::paste::offered(i));
            assert!(develop::atmosphere::active(&fog));
            assert_eq!(crate::paste::merge(&develop::Settings::default(), &fog, &crate::paste::Groups::all()).atmosphere.amount, 0.8);
        });
    }

    #[test]
    fn the_movable_trays_are_the_registered_ones() {
        let from_list: Vec<&str> = TRAYS.iter().filter(|t| t.movable).map(|t| t.name).collect();
        // as before the register (`panel_zones::TRAYS` of 1.8.0-test.7)
        assert_eq!(from_list, vec!["edit", "info", "darkroom-negative", "darkroom-print", "darkroom-dodge"]);
        assert!(movable("edit") && !movable("sensor") && !movable("test-tray"));
    }

    #[test]
    fn titles_of_items() {
        assert_eq!(title_of("edit/noise"), "Rauschen");
        assert_eq!(title_of("darkroom-print/rand_rahmen"), "Rand & Rahmen");
        assert_eq!(title_of("darkroom-print/papier"), "Papier");
        assert_eq!(title_of("info/collections"), "Sammlungen");
        assert_eq!(title_of("edit/some_new_thing"), "some new thing");
        assert_eq!(title_of("sharpening"), "Details");
    }

    #[test]
    fn code_orders_are_checked_against_the_register() {
        let k = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(check_code_order("edit", &k(&["favorites", "white_balance", "tone", "noise"])), None);
        assert_eq!(check_code_order("edit", &k(&["bw_layer_mix", "color_grading", "lens"])), None);
        assert!(check_code_order("edit", &k(&["tone", "white_balance"])).is_some());
        assert!(check_code_order("edit", &k(&["tone", "unknown"])).is_some());
        assert_eq!(check_code_order("test-tray", &k(&["b", "a"])), None);
    }
}
