//! Which metadata fields the section METADATEN of the Info panel shows (forum, darkraven): a ready-made set (Kompakt,
//! Aufnahme, Urheber & Rechte, Alles) or the user's own list, and whether chosen fields without a value are shown with
//! "—". The fields themselves are the catalogue `library::meta_fields`; this module keeps the choice
//! (`settings.json` `infoFields`), turns the values of a photo into the rows shown (order, group subheadings, system
//! rows) and draws the section's menu ⋯. The field chooser is `info_fields_window.rs`.
//!
//! "Kompakt" is the default and shows exactly what METADATEN showed before the fields could be chosen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use library::meta_fields::{self, FieldId, Group, Preset};
use serde_json::{json, Value};

use crate::lr;

/// Key in `settings.json`.
pub const SETTINGS_KEY: &str = "infoFields";

/// The user's choice.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub preset: Preset,
    /// the own list (shown while `preset` is `Custom`; kept when a ready-made set is chosen)
    pub custom: Vec<FieldId>,
    /// chosen fields without a value shown with "—"
    pub show_empty: bool,
    /// the ready-made set the own list started from ("Satz zurücksetzen"); not stored
    pub base: Preset,
}

impl Default for Choice {
    fn default() -> Self {
        Choice { preset: Preset::Compact, custom: Vec::new(), show_empty: false, base: Preset::Compact }
    }
}

impl Choice {
    /// The fields shown, in order.
    pub fn fields(&self) -> Vec<FieldId> {
        match self.preset {
            Preset::Custom => self.custom.clone(),
            p => p.fields(),
        }
    }

    /// Is there an own list to go back to?
    pub fn has_custom(&self) -> bool {
        !self.custom.is_empty()
    }

    /// Choose a set (`Custom`: the own list again).
    pub fn choose(&mut self, p: Preset) {
        if p == Preset::Custom && !self.has_custom() {
            return;
        }
        if p != Preset::Custom {
            self.base = p;
        }
        self.preset = p;
    }

    /// Show or leave out a field; the choice becomes the own list. A field added goes behind the last chosen field of
    /// its group (else to the end).
    pub fn toggle(&mut self, id: FieldId) {
        let mut list = self.fields();
        if let Some(i) = list.iter().position(|f| *f == id) {
            list.remove(i);
        } else {
            let group = meta_fields::def(id).group;
            let at = list.iter().rposition(|f| meta_fields::def(*f).group == group).map_or(list.len(), |i| i + 1);
            list.insert(at, id);
        }
        self.set_custom(list);
    }

    /// Move a shown field one place up (`-1`) or down (`+1`).
    pub fn shift(&mut self, id: FieldId, by: i32) {
        let mut list = self.fields();
        let Some(i) = list.iter().position(|f| *f == id) else { return };
        let j = i as i32 + by;
        if j < 0 || j >= list.len() as i32 {
            return;
        }
        list.swap(i, j as usize);
        self.set_custom(list);
    }

    fn set_custom(&mut self, list: Vec<FieldId>) {
        if self.preset != Preset::Custom {
            self.base = self.preset;
        }
        self.custom = list;
        self.preset = Preset::Custom;
        // the own list equal to a ready-made set is that set
        if let Some(p) = Preset::FIXED.into_iter().find(|p| p.fields() == self.custom) {
            self.preset = p;
            self.base = p;
        }
    }

    /// "Satz zurücksetzen": back to the set the own list started from.
    pub fn reset(&mut self) {
        self.preset = self.base;
    }

    pub fn to_json(&self) -> Value {
        json!({
            "preset": self.preset.key(),
            "fields": self.custom.iter().map(|f| meta_fields::def(*f).key).collect::<Vec<_>>(),
            "showEmpty": self.show_empty,
        })
    }

    /// Lenient: unknown sets fall back to "Kompakt", unknown field keys (another version) are dropped, an own set
    /// without fields is "Kompakt".
    pub fn from_json(v: &Value) -> Choice {
        let mut c = Choice::default();
        let mut seen = std::collections::HashSet::new();
        c.custom = v.get("fields").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter_map(meta_fields::by_key).filter(|f| seen.insert(*f)).collect()).unwrap_or_default();
        c.preset = v.get("preset").and_then(Value::as_str).and_then(Preset::from_key).unwrap_or(Preset::Compact);
        if c.preset == Preset::Custom && c.custom.is_empty() {
            c.preset = Preset::Compact;
        }
        c.show_empty = v.get("showEmpty").and_then(Value::as_bool).unwrap_or(false);
        c
    }
}

static STATE: Mutex<Option<Choice>> = Mutex::new(None);
static WINDOW: AtomicBool = AtomicBool::new(false);
/// a test hook's choice is shown but never written
static TEST: AtomicBool = AtomicBool::new(false);

/// The current choice (read once from `settings.json`).
pub fn choice() -> Choice {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| {
        let mut c = Choice::from_json(&library::settings::value(SETTINGS_KEY));
        if let Some(t) = test_hook() {
            t.apply(&mut c);
            TEST.store(true, Ordering::Relaxed);
            if t.window {
                WINDOW.store(true, Ordering::Relaxed);
            }
        }
        c
    })
    .clone()
}

/// Take a changed choice and write it.
pub fn set(c: Choice) {
    let json = c.to_json();
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
    if !TEST.load(Ordering::Relaxed) {
        library::settings::set(SETTINGS_KEY, json);
    }
}

/// Change the choice in place.
pub fn update(f: impl FnOnce(&mut Choice)) {
    let mut c = choice();
    let before = c.clone();
    f(&mut c);
    if c != before {
        set(c);
    }
}

/// All values of the active photo (library and file), for the value preview of the field chooser; set where
/// METADATEN is drawn.
static PREVIEW: Mutex<Option<Values>> = Mutex::new(None);

pub fn set_preview(v: Values) {
    *PREVIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
}

pub fn preview() -> Values {
    PREVIEW.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

pub fn window_open() -> bool {
    WINDOW.load(Ordering::Relaxed)
}

pub fn set_window_open(open: bool) {
    WINDOW.store(open, Ordering::Relaxed);
}

/// Fields whose values come from the file (read into the library, or read when shown): the texts and codes of the
/// catalogue and the GPS position.
pub fn from_file(id: FieldId) -> bool {
    use meta_fields::Kind;
    id == FieldId::Gps || matches!(meta_fields::def(id).kind, Kind::Text | Kind::List | Kind::Code)
}

/// Does the panel or the chooser need a field that is only read when shown (program, metering …, `Kind::Code`)?
pub fn needs_codes() -> bool {
    window_open() || choice().fields().into_iter().any(|id| meta_fields::def(id).kind == meta_fields::Kind::Code || id == FieldId::Gps)
}

/// A stored value as the panel shows it: the date created like the capture time (the order uses the raw value).
pub fn shown_value(id: FieldId, v: &str) -> String {
    if id == FieldId::DateCreated {
        if let Some(t) = crate::cell_info::capture_text(v, crate::menu::i18n::language()) {
            return t;
        }
    }
    v.to_string()
}

/// Add the texts the library stored for the photo (`library::text_fields::values`) where `v` has none; those read
/// from the file are marked "Datei"; the fields the user emptied stay empty.
pub fn add_stored_values(v: &mut Values, s: &library::text_fields::Stored) {
    v.cleared.extend(&s.cleared);
    for (id, val, origin) in &s.fields {
        if v.put(*id, Some(shown_value(*id, val))) && *origin == library::text_fields::Origin::File && library::text_fields::editable(*id) {
            v.from_file.push(*id);
        }
    }
}

/// Does the panel or the chooser need the file fields of the active photo? `Title`, `Copyright` and `Gps` are read
/// from the file only as a fallback when "Kompakt" is not chosen (it keeps the library's values alone, as before).
pub fn needs_file() -> bool {
    let c = choice();
    window_open() || c.preset != Preset::Compact && c.fields().into_iter().any(from_file)
}

/// The values of one photo for METADATEN.
#[derive(Clone, Debug, Default)]
pub struct Values {
    /// field values (each field at most once)
    pub fields: Vec<(FieldId, String)>,
    /// "Kopie": the name of a virtual copy (system row right after the first row)
    pub copy: Option<String>,
    /// condition, sidecar, Lightroom label: system rows, shown whenever they have something to say
    pub system: Vec<(&'static str, String)>,
    /// fields whose value was read from the file (not set in graineo): marked "Datei"
    pub from_file: Vec<FieldId>,
    /// fields the user emptied: no value is taken for them, neither from the library nor from the file
    pub cleared: Vec<FieldId>,
}

impl Values {
    pub fn get(&self, id: FieldId) -> Option<&str> {
        self.fields.iter().find(|(f, _)| *f == id).map(|(_, v)| v.as_str())
    }

    /// Set `id` unless it has a value; returns whether it was set.
    pub fn put(&mut self, id: FieldId, v: Option<String>) -> bool {
        if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
            if self.get(id).is_none() && !self.cleared.contains(&id) {
                self.fields.push((id, v));
                return true;
            }
        }
        false
    }

    /// Was the value of `id` read from the file?
    pub fn is_from_file(&self, id: FieldId) -> bool {
        self.from_file.contains(&id)
    }

    /// Every value as (shown label, value): the keys of the comparison of a multiple selection.
    pub fn labelled(&self) -> Vec<(&'static str, String)> {
        let mut out: Vec<(&'static str, String)> = self.fields.iter().map(|(f, v)| (crate::tr(meta_fields::def(*f).panel_label()), v.clone())).collect();
        if let Some(k) = &self.copy {
            out.push(("Kopie", k.clone()));
        }
        out.extend(self.system.iter().cloned());
        out
    }
}

/// A line of the section.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// group subheading (German translation key)
    Heading(&'static str),
    /// label as shown, value, the field (`None`: a system row)
    Row(&'static str, String, Option<FieldId>),
}

/// The value shown for a chosen field without one.
pub const EMPTY: &str = "—";

/// The lines of METADATEN for `v` under `c`: the chosen fields in their order (without value left out, or "—" with
/// "Leere Felder zeigen"); "Kopie" right after the first row, the other system rows behind the fields of the group
/// "Datei & Aufnahme" at the top. Group subheadings only outside "Kompakt" (it keeps the look from before), and only
/// above a run of at least two fields of one group (R1) that is not the first run of the section (R4).
pub fn lines(v: &Values, c: &Choice) -> Vec<Line> {
    let mut rows: Vec<(FieldId, String)> = Vec::new();
    let chosen = c.fields();
    // an empty editable field stays as "—" where the user chose it expressly (own list, "Urheber & Rechte"): otherwise
    // it could not be filled in
    // the own list: every editable field; the sets "Urheber & Rechte" and "IPTC": only the four texts of 1.9.0 (no
    // wall of empty rows)
    let express = |id: FieldId| match c.preset {
        Preset::Custom => library::text_fields::editable(id),
        Preset::Rights | Preset::Iptc => matches!(id, FieldId::Title | FieldId::Caption | FieldId::Description | FieldId::Creator | FieldId::Copyright),
        _ => false,
    };
    for id in chosen.iter().copied() {
        // "Bildtext" is the description under its Lightroom name: once is enough
        if id == FieldId::Caption && chosen.contains(&FieldId::Description) {
            continue;
        }
        match v.get(id) {
            Some(s) => rows.push((id, s.to_string())),
            None if c.show_empty || express(id) => rows.push((id, EMPTY.to_string())),
            None => {}
        }
    }
    let headings = c.preset != Preset::Compact;
    let mut out = Vec::new();
    let system_at = rows.iter().position(|(f, _)| meta_fields::def(*f).group != Group::FileShot).unwrap_or(rows.len());
    let mut i = 0;
    while i < rows.len() {
        let group = meta_fields::def(rows[i].0).group;
        let run = rows[i..].iter().take_while(|(f, _)| meta_fields::def(*f).group == group).count();
        if i == system_at {
            push_system(v, &mut out);
        }
        if headings && i > 0 && run >= 2 {
            out.push(Line::Heading(group.label()));
        }
        for (k, (id, s)) in rows[i..i + run].iter().enumerate() {
            out.push(Line::Row(crate::tr(meta_fields::def(*id).panel_label()), s.clone(), Some(*id)));
            if i + k == 0 {
                if let Some(copy) = &v.copy {
                    out.push(Line::Row("Kopie", copy.clone(), None));
                }
            }
        }
        i += run;
    }
    if rows.is_empty() {
        if let Some(copy) = &v.copy {
            out.push(Line::Row("Kopie", copy.clone(), None));
        }
    }
    if system_at >= rows.len() {
        push_system(v, &mut out);
    }
    out
}

fn push_system(v: &Values, out: &mut Vec<Line>) {
    for (k, s) in &v.system {
        out.push(Line::Row(k, s.clone(), None));
    }
}

// ───────────────────────────────────────────── formatting of file values

/// EXIF ExposureProgram as text (German translation key; same words as the X3F details).
pub fn program_text(v: u16) -> Option<&'static str> {
    Some(match v {
        1 => "Manuell",
        2 => "Programmautomatik",
        3 => "Zeitautomatik",
        4 => "Blendenautomatik",
        5 => "Kreativprogramm",
        6 => "Actionprogramm",
        7 => "Porträt",
        8 => "Landschaft",
        _ => return None,
    })
}

/// EXIF MeteringMode as text.
pub fn metering_text(v: u16) -> Option<&'static str> {
    Some(match v {
        1 => "Durchschnitt",
        2 => "Mittenbetont",
        3 => "Spot",
        4 => "Mehrfeld-Spot",
        5 => "Mehrfeld",
        6 => "Selektiv",
        _ => return None,
    })
}

/// EXIF Flash as text: fired or not, "aus" when the flash was switched off.
pub fn flash_text(v: u16) -> &'static str {
    if v & 1 == 1 {
        "ausgelöst"
    } else if (v >> 3) & 3 == 2 {
        "aus"
    } else {
        "nicht ausgelöst"
    }
}

/// EXIF WhiteBalance as text.
pub fn white_balance_text(v: u16) -> Option<&'static str> {
    Some(match v {
        0 => "Automatisch",
        1 => "Manuell",
        _ => return None,
    })
}

/// Add the values read from the file (`m`) to `v`: only where the library has none.
pub fn add_file_values(v: &mut Values, m: &library::meta_read::FileMeta) {
    use FieldId as F;
    for (id, s) in m.fields() {
        if v.put(id, Some(shown_value(id, s))) && library::text_fields::editable(id) {
            v.from_file.push(id);
        }
    }
    let _ = v.put(F::Program, m.program.and_then(program_text).map(|t| crate::tr(t).to_string()));
    let _ = v.put(F::Metering, m.metering.and_then(metering_text).map(|t| crate::tr(t).to_string()));
    let _ = v.put(F::Flash, m.flash.map(|f| crate::tr(flash_text(f)).to_string()));
    let _ = v.put(F::WhiteBalance, m.white_balance.and_then(white_balance_text).map(|t| crate::tr(t).to_string()));
    let _ = v.put(F::Focal35, m.focal35.map(|f| format!("{f} mm")));
    let _ = v.put(F::Gps, m.gps.map(|(lat, lon)| format!("{lat:.5}, {lon:.5}")));
}

// ───────────────────────────────────────────── menu ⋯ of METADATEN

/// The block at the top of the section's menu ⋯: the sets, "Felder anpassen …", "Leere Felder zeigen".
pub fn menu(ui: &mut egui::Ui) {
    let c = choice();
    ui.label(egui::RichText::new(crate::tr("Felder")).size(lr::UI_SIZE - 1.0).color(lr::TEXT_DIM()));
    let mut sets: Vec<Preset> = Preset::FIXED.to_vec();
    if c.has_custom() {
        sets.push(Preset::Custom);
    }
    for p in sets {
        let icon = if c.preset == p { lr::Icon::CheckCircle } else { lr::Icon::Circle };
        if lr::menu_item_icon(ui, icon, crate::tr(p.label()), true) {
            update(|c| c.choose(p));
            ui.close();
        }
    }
    ui.separator();
    if lr::menu_item_icon(ui, lr::Icon::Sliders, crate::tr("Felder anpassen …"), true) {
        set_window_open(true);
        ui.close();
    }
    let on = c.show_empty;
    if lr::menu_item_icon(ui, if on { lr::Icon::Check } else { lr::Icon::Circle }, crate::tr("Leere Felder zeigen"), true) {
        update(|c| c.show_empty = !on);
    }
}

// ───────────────────────────────────────────── test hook

/// `GRAINEO_INFO_FIELDS="preset=rights;window=1;search=…;onlyvalue=1;empty=1;fields=creator,copyright;edit=creator:Name@4;undo=8"` (own data
/// folder only): the choice for this run (never written), the field chooser open, its search and "Nur mit Wert".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TestHook {
    pub preset: Option<Preset>,
    pub fields: Option<Vec<FieldId>>,
    pub empty: Option<bool>,
    pub window: bool,
    pub search: Option<String>,
    pub only_value: bool,
    /// set a field like ↩ in its row: (field, text, seconds after the start)
    pub edit: Option<(FieldId, String, f64)>,
    /// ⌘Z of the management stack this many seconds after the start
    pub undo: Option<f64>,
    /// open this field's editor once, as a click on its value does
    pub open: Option<FieldId>,
}

impl TestHook {
    pub fn parse(s: &str) -> TestHook {
        let mut t = TestHook::default();
        for part in s.split(';') {
            let (k, v) = part.split_once('=').unwrap_or((part, ""));
            match k.trim() {
                "preset" => t.preset = Preset::from_key(v.trim()),
                "fields" => t.fields = Some(v.split(',').filter_map(|k| meta_fields::by_key(k.trim())).collect()),
                "empty" => t.empty = Some(v.trim() == "1"),
                "window" => t.window = v.trim() == "1",
                "search" => t.search = Some(v.to_string()),
                "onlyvalue" => t.only_value = v.trim() == "1",
                // edit=creator:Erika Beispiel@4
                "edit" => {
                    let (body, at) = v.rsplit_once('@').map_or((v, 4.0), |(b, s)| (b, s.trim().parse().unwrap_or(4.0)));
                    if let Some((k, text)) = body.split_once(':') {
                        t.edit = meta_fields::by_key(k.trim()).map(|id| (id, text.to_string(), at));
                    }
                }
                "undo" => t.undo = v.trim().parse().ok(),
                "open" => t.open = meta_fields::by_key(v.trim()),
                _ => {}
            }
        }
        t
    }

    fn apply(&self, c: &mut Choice) {
        if let Some(f) = &self.fields {
            c.custom = f.clone();
            c.preset = Preset::Custom;
        }
        if let Some(p) = self.preset {
            c.choose(p);
        }
        if let Some(e) = self.empty {
            c.show_empty = e;
        }
    }
}

pub fn test_hook() -> Option<TestHook> {
    if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return None;
    }
    std::env::var("GRAINEO_INFO_FIELDS").ok().map(|s| TestHook::parse(&s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use FieldId as F;

    fn values(list: &[(FieldId, &str)]) -> Values {
        Values { fields: list.iter().map(|(f, s)| (*f, s.to_string())).collect(), ..Values::default() }
    }

    #[test]
    fn settings_round_trip_and_unknown_keys_dropped() {
        let mut c = Choice::default();
        c.toggle(F::Creator);
        c.show_empty = true;
        assert_eq!(c.preset, Preset::Custom);
        let back = Choice::from_json(&c.to_json());
        assert_eq!((back.preset, &back.custom, back.show_empty), (Preset::Custom, &c.custom, true));
        let v = json!({"preset": "custom", "fields": ["creator", "fromTheFuture", "creator", "copyright"], "showEmpty": false});
        let c = Choice::from_json(&v);
        assert_eq!(c.custom, vec![F::Creator, F::Copyright]);
        assert_eq!(Choice::from_json(&json!({"preset": "nonsense"})).preset, Preset::Compact);
        assert_eq!(Choice::from_json(&json!({"preset": "custom", "fields": ["x"]})).preset, Preset::Compact);
        assert_eq!(Choice::from_json(&Value::Null), Choice::default());
    }

    #[test]
    fn toggling_back_to_a_set_is_that_set_and_reset_returns() {
        let mut c = Choice::default();
        c.choose(Preset::Rights);
        c.toggle(F::Software);
        assert_eq!(c.preset, Preset::Custom);
        assert_eq!(c.fields().last(), Some(&F::Software));
        c.toggle(F::Software);
        assert_eq!(c.preset, Preset::Rights);
        c.toggle(F::Credit);
        c.shift(F::FileName, 1);
        assert_eq!(c.fields()[0], F::CaptureTime);
        c.reset();
        assert_eq!(c.preset, Preset::Rights);
        assert!(c.has_custom());
    }

    /// "Kompakt" shows the rows of before: no subheadings, the copy behind the file name, the system rows behind the folder.
    #[test]
    fn compact_keeps_the_old_order() {
        let mut v = values(&[(F::FileName, "a.x3f"), (F::Camera, "DP3"), (F::Folder, "/f"), (F::Title, "T"), (F::Gps, "1, 2"), (F::Place, "Ort"), (F::Copyright, "©"), (F::Creator, "A")]);
        v.copy = Some("Kopie 1".into());
        v.system = vec![("Zustand", "fehlt".into())];
        let l = lines(&v, &Choice::default());
        let names: Vec<&str> = l.iter().map(|x| match x { Line::Row(k, ..) => *k, Line::Heading(h) => h }).collect();
        assert_eq!(names, vec!["Dateiname", "Kopie", "Kamera", "Ordner", "Zustand", "Titel", "GPS-Position", "Ort", "Copyright"]);
    }

    #[test]
    fn headings_only_above_two_fields_and_empty_fields_on_request() {
        let v = values(&[(F::FileName, "a"), (F::Creator, "A"), (F::Copyright, "©"), (F::Place, "Ort")]);
        let mut c = Choice::default();
        c.choose(Preset::Rights);
        let l = lines(&v, &c);
        assert!(l.contains(&Line::Heading("Urheber & Rechte")));
        assert!(!l.contains(&Line::Heading("Ort")), "one field: no subheading");
        // an empty editable field chosen expressly stays as "—"; an empty read-only one goes
        assert!(l.iter().any(|x| matches!(x, Line::Row(_, s, Some(F::Title)) if s == EMPTY)));
        assert!(!l.iter().any(|x| matches!(x, Line::Row(_, s, Some(F::Headline)) if s == EMPTY)));
        c.show_empty = true;
        assert!(l.len() < lines(&v, &c).len());
        assert!(lines(&v, &c).iter().any(|x| matches!(x, Line::Row(_, s, Some(F::Headline)) if s == EMPTY)));
    }

    #[test]
    fn test_hook_parses() {
        let t = TestHook::parse("preset=rights;window=1;search=sig ma;onlyvalue=1;empty=1");
        assert_eq!(t.preset, Some(Preset::Rights));
        assert!(t.window && t.only_value);
        assert_eq!(t.search.as_deref(), Some("sig ma"));
        assert_eq!(t.empty, Some(true));
    }

    #[test]
    fn flash_and_program_names() {
        assert_eq!(flash_text(0x10), "aus");
        assert_eq!(flash_text(0x19), "ausgelöst");
        assert_eq!(flash_text(0), "nicht ausgelöst");
        assert_eq!(program_text(3), Some("Zeitautomatik"));
        assert_eq!(metering_text(0), None);
    }
}

/// Every name of the catalogue (fields, groups, sets) is translated in every language of the app.
#[cfg(test)]
mod catalogue_i18n_tests {
    use library::meta_fields::{Group, Preset, FIELDS};

    #[test]
    fn every_language_names_every_field() {
        let files = [
            ("en", include_str!("../locales/en-ui.tsv")),
            ("fr", include_str!("../locales/fr-ui.tsv")),
            ("es", include_str!("../locales/es-ui.tsv")),
            ("ja", include_str!("../locales/ja-ui.tsv")),
        ];
        let mut names: Vec<&str> = FIELDS.iter().map(|d| d.label).collect();
        names.extend(Group::ALL.iter().map(|g| g.label()));
        names.extend(Preset::FIXED.iter().chain(&[Preset::Custom]).map(|p| p.label()));
        names.extend(FIELDS.iter().map(|d| d.panel_label()));
        for (lang, text) in files {
            let map: std::collections::HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('\t')).collect();
            for n in &names {
                assert!(map.contains_key(n), "{lang}: no translation of {n:?}");
            }
            // the panel's label column: every name fits (spaced capitals, wide characters count twice)
            for d in FIELDS {
                for shown in [d.panel_label(), map.get(d.panel_label()).copied().unwrap_or(d.panel_label())] {
                    let w: usize = shown.chars().map(|c| if (c as u32) >= 0x1100 && !matches!(c, '×' | '–' | '’') { 2 } else { 1 }).sum();
                    assert!(w <= PANEL_LABEL_MAX, "{lang}: {shown:?} ({}) too wide for the label column: {w}", d.key);
                }
            }
        }
    }

    /// Characters (wide ones count twice) that fit the Info panel's label column at the panel's standard width
    /// (`lr::kv_row`, 40 % of the panel; "ERSTELLUNGSDAT" with 14 was cut).
    const PANEL_LABEL_MAX: usize = 13;
}
