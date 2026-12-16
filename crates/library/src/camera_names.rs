//! Camera names for the import's folder pattern ([`crate::folder_pattern`] `{Camera}`, `{Sensor}`, `{Make}`,
//! `{Serial}`): a table model (as the file names it) → folder name and sensor group, kept in `settings.json` under
//! [`SETTING`]. New cameras are added with defaults when a source is read ([`learn_from`]); the user renames them in
//! Settings → Import. The table only decides where *new* imports go: existing folders are never renamed or moved.
//!
//! Defaults: the folder name is the model without the maker's name ("SIGMA DP2 Quattro" → "DP2 Quattro"); the group
//! is Foveon for X3F files and Sigma's Foveon models, X-Trans for Fujifilm's X-Trans models, Bayer otherwise. Two
//! cameras may share a folder name (two bodies of one model, or on purpose). A `/` in a folder or group name adds a
//! level ("RICOH/GR3X").

use serde_json::{json, Value};

use crate::folder_pattern::CameraVars;

/// Setting with the table (JSON object, see [`Table::to_json`]).
pub const SETTING: &str = "importCameraNames";
/// Camera, maker and group of a photo without a camera model.
pub const UNKNOWN: &str = "Unknown";
/// `{Serial}` of a photo whose file has no serial number.
pub const NO_SERIAL: &str = "NoSerial";

/// Kind of sensor, the group of `{Sensor}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sensor {
    Foveon,
    Bayer,
    XTrans,
}

impl Sensor {
    pub const ALL: [Sensor; 3] = [Sensor::Foveon, Sensor::Bayer, Sensor::XTrans];

    /// Key in `settings.json`.
    pub fn key(self) -> &'static str {
        match self {
            Sensor::Foveon => "foveon",
            Sensor::Bayer => "bayer",
            Sensor::XTrans => "x-trans",
        }
    }

    pub fn from_key(k: &str) -> Option<Sensor> {
        Sensor::ALL.into_iter().find(|s| s.key() == k)
    }

    /// Folder name of the group until the user renames it (English, like every folder graineo makes).
    pub fn default_name(self) -> &'static str {
        match self {
            Sensor::Foveon => "Foveon",
            Sensor::Bayer => "Bayer",
            Sensor::XTrans => "X-Trans",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// The camera of a photo as its file names it (EXIF Make, Model, BodySerialNumber), trimmed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Body {
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
}

impl Body {
    /// From raw EXIF texts (trailing spaces and NULs go; empty = none).
    pub fn new(make: Option<&str>, model: Option<&str>, serial: Option<&str>) -> Body {
        let t = |s: Option<&str>| s.map(|s| s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string()).filter(|s| !s.is_empty());
        Body { make: t(make), model: t(model), serial: t(serial) }
    }

    pub fn to_json(&self) -> Value {
        json!([self.make, self.model, self.serial])
    }

    /// `None` for anything that is not a body (older journals have none).
    pub fn from_json(v: &Value) -> Option<Body> {
        let a = v.as_array()?;
        let s = |i: usize| a.get(i).and_then(Value::as_str);
        Some(Body::new(s(0), s(1), s(2)))
    }
}

/// One camera in the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// the model as the file names it (key; compared without regard to case)
    pub model: String,
    pub make: String,
    /// folder name for `{Camera}` (may contain `/`)
    pub folder: String,
    pub sensor: Sensor,
}

impl Entry {
    /// "SIGMA DP2 Quattro", "FUJIFILM X-T5": the model with the maker in front when the model does not name it.
    pub fn label(&self) -> String {
        let make = short_make(&self.make);
        if make.is_empty() || starts_with_word(&self.model, &make) {
            self.model.clone()
        } else {
            format!("{make} {}", self.model)
        }
    }
}

/// The table: cameras and the folder names of the groups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub cameras: Vec<Entry>,
    /// folder names of the groups by [`Sensor`] (empty = [`Sensor::default_name`])
    pub sensor_names: [String; 3],
}

impl Table {
    pub fn entry(&self, model: &str) -> Option<&Entry> {
        let m = model.trim();
        self.cameras.iter().find(|e| e.model.eq_ignore_ascii_case(m))
    }

    /// Folder name of a group.
    pub fn sensor_name(&self, s: Sensor) -> &str {
        let n = self.sensor_names[s.index()].trim();
        if n.is_empty() {
            s.default_name()
        } else {
            n
        }
    }

    /// What a photo of `body` (file format `format`) puts into the pattern. A camera not in the table gets the
    /// defaults; without a model: [`UNKNOWN`].
    pub fn vars(&self, body: Option<&Body>, format: &str) -> CameraVars {
        let Some(b) = body else { return CameraVars::unknown() };
        let serial = b.serial.clone().unwrap_or_else(|| NO_SERIAL.to_string());
        let make = b.make.as_deref().map(short_make).filter(|m| !m.is_empty());
        let Some(model) = b.model.as_deref() else {
            return CameraVars { make: make.unwrap_or_else(|| UNKNOWN.into()), serial, ..CameraVars::unknown() };
        };
        let make_raw = b.make.as_deref().unwrap_or("");
        let (folder, sensor) = match self.entry(model) {
            Some(e) => (e.folder.trim().to_string(), e.sensor),
            None => (default_folder(make_raw, model), default_sensor(make_raw, model, format)),
        };
        let folder = if folder.is_empty() { default_folder(make_raw, model) } else { folder };
        CameraVars { make: make.unwrap_or_else(|| UNKNOWN.into()), camera: folder, sensor: self.sensor_name(sensor).to_string(), serial }
    }

    /// Add a camera not yet in the table, with the defaults. `true` if it was new.
    pub fn learn(&mut self, body: &Body, format: &str) -> bool {
        let Some(model) = body.model.as_deref() else { return false };
        if self.entry(model).is_some() {
            return false;
        }
        let make = body.make.clone().unwrap_or_default();
        self.cameras.push(Entry { model: model.to_string(), folder: default_folder(&make, model), sensor: default_sensor(&make, model, format), make });
        true
    }

    pub fn to_json(&self) -> Value {
        let cameras: Vec<Value> = self.cameras.iter().map(|e| json!({"model": e.model, "make": e.make, "folder": e.folder, "sensor": e.sensor.key()})).collect();
        let mut sensors = serde_json::Map::new();
        for s in Sensor::ALL {
            let n = self.sensor_names[s.index()].trim();
            if !n.is_empty() {
                sensors.insert(s.key().into(), json!(n));
            }
        }
        json!({"cameras": cameras, "sensors": sensors})
    }

    /// Anything unreadable is left out (missing setting = empty table: every camera gets its defaults).
    pub fn from_json(v: &Value) -> Table {
        let mut t = Table::default();
        for c in v["cameras"].as_array().into_iter().flatten() {
            let Some(model) = c["model"].as_str().map(str::trim).filter(|m| !m.is_empty()) else { continue };
            if t.entry(model).is_some() {
                continue;
            }
            let make = c["make"].as_str().unwrap_or("").trim().to_string();
            let sensor = c["sensor"].as_str().and_then(Sensor::from_key).unwrap_or_else(|| default_sensor(&make, model, ""));
            let folder = c["folder"].as_str().map(str::trim).filter(|f| !f.is_empty()).map(str::to_string).unwrap_or_else(|| default_folder(&make, model));
            t.cameras.push(Entry { model: model.to_string(), make, folder, sensor });
        }
        for s in Sensor::ALL {
            if let Some(n) = v["sensors"][s.key()].as_str() {
                t.sensor_names[s.index()] = n.trim().to_string();
            }
        }
        t
    }
}

/// The table as saved.
pub fn load() -> Table {
    Table::from_json(&crate::settings::value(SETTING))
}

pub fn save(t: &Table) {
    crate::settings::set(SETTING, t.to_json());
}

/// Add the cameras of `photos` (body, format) that are not in the saved table yet; saves only when one was new.
/// Returns the number of new cameras.
pub fn learn_from<'a>(photos: impl IntoIterator<Item = (&'a Body, &'a str)>) -> usize {
    let mut t = load();
    let n = photos.into_iter().filter(|(b, f)| t.learn(b, f)).count();
    if n > 0 {
        save(&t);
    }
    n
}

/// The maker, short: the first word of the EXIF Make ("NIKON CORPORATION" → "NIKON", "RICOH IMAGING COMPANY, LTD." →
/// "RICOH"), "OM Digital Solutions" → "OM System".
pub fn short_make(make: &str) -> String {
    let m = make.trim();
    if m.to_ascii_lowercase().starts_with("om digital") {
        return "OM System".into();
    }
    m.split_whitespace().next().unwrap_or("").trim_end_matches([',', '.']).to_string()
}

fn starts_with_word(s: &str, word: &str) -> bool {
    let (s, w) = (s.trim(), word.trim());
    !w.is_empty() && s.len() >= w.len() && s.is_char_boundary(w.len()) && s[..w.len()].eq_ignore_ascii_case(w) && s[w.len()..].chars().next().is_none_or(|c| c.is_whitespace() || c == '-' || c == '_')
}

/// The folder name a camera starts with: the model without the maker in front, slashes become `-` (no level the user
/// did not ask for).
pub fn default_folder(make: &str, model: &str) -> String {
    let model = model.trim();
    let mut rest = model;
    for m in [make.trim(), short_make(make).as_str()] {
        if starts_with_word(rest, m) {
            rest = rest[m.len()..].trim_start_matches([' ', '-', '_']);
            break;
        }
    }
    let rest = if rest.trim().is_empty() { model } else { rest.trim() };
    rest.replace(['/', '\\'], "-")
}

/// The group a camera starts with: X3F and Sigma's Foveon bodies (SD…, DP…) → Foveon, Fujifilm's X-Trans bodies →
/// X-Trans, everything else Bayer.
pub fn default_sensor(make: &str, model: &str, format: &str) -> Sensor {
    if matches!(format.to_ascii_uppercase().as_str(), "X3F" | "X3I") {
        return Sensor::Foveon;
    }
    let make_u = make.trim().to_ascii_uppercase();
    let model_u = model.trim().to_ascii_uppercase();
    let bare = |prefix: &str| model_u.strip_prefix(prefix).map(str::trim).unwrap_or(&model_u).to_string();
    if make_u.starts_with("SIGMA") || model_u.starts_with("SIGMA") {
        let m = bare("SIGMA");
        return if m.starts_with("SD") || m.starts_with("DP") { Sensor::Foveon } else { Sensor::Bayer };
    }
    if make_u.starts_with("FUJIFILM") || model_u.starts_with("FUJIFILM") {
        return if x_trans(&bare("FUJIFILM")) { Sensor::XTrans } else { Sensor::Bayer };
    }
    Sensor::Bayer
}

/// Fujifilm models with an X-Trans sensor (model without "FUJIFILM", upper case).
fn x_trans(m: &str) -> bool {
    let m = m.trim();
    if ["X-PRO", "X-E", "X-H", "X-M"].iter().any(|p| m.starts_with(p)) {
        return true;
    }
    if let Some(t) = m.strip_prefix("X-T") {
        return !matches!(t.trim(), "100" | "200");
    }
    if let Some(s) = m.strip_prefix("X-S") {
        return s.trim() != "1";
    }
    if let Some(x) = m.strip_prefix("X100") {
        return x.starts_with(['S', 'T', 'F', 'V']);
    }
    matches!(m, "X70" | "X30" | "X20" | "XQ1" | "XQ2")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(make: &str, model: &str) -> Body {
        Body::new(Some(make), Some(model), None)
    }

    #[test]
    fn default_folders() {
        let cases = [
            ("SIGMA", "SIGMA DP2 Quattro", "DP2 Quattro"),
            ("SIGMA", "SIGMA sd Quattro", "sd Quattro"),
            ("Canon", "Canon EOS R5", "EOS R5"),
            ("NIKON CORPORATION", "NIKON D500", "D500"),
            ("RICOH IMAGING COMPANY, LTD.", "RICOH GR IIIx", "GR IIIx"),
            ("FUJIFILM", "X-T5", "X-T5"),
            ("SONY", "ILCE-7M4", "ILCE-7M4"),
            ("Apple", "iPhone 15 Pro", "iPhone 15 Pro"),
            ("NIKON", "NIKON", "NIKON"),
            ("X", "A/B", "A-B"),
            ("Canon", "CanonX 1", "CanonX 1"),
        ];
        for (make, model, want) in cases {
            assert_eq!(default_folder(make, model), want, "{make} {model}");
        }
        assert_eq!(short_make("NIKON CORPORATION"), "NIKON");
        assert_eq!(short_make("RICOH IMAGING COMPANY, LTD."), "RICOH");
        assert_eq!(short_make("OM Digital Solutions"), "OM System");
    }

    #[test]
    fn default_groups() {
        let cases = [
            ("SIGMA", "SIGMA DP2 Merrill", "JPG", Sensor::Foveon),
            ("SIGMA", "SIGMA sd Quattro H", "X3F", Sensor::Foveon),
            ("SIGMA", "SIGMA fp L", "DNG", Sensor::Bayer),
            ("", "", "X3F", Sensor::Foveon),
            ("FUJIFILM", "X-T5", "RAF", Sensor::XTrans),
            ("FUJIFILM", "X-T5", "JPG", Sensor::XTrans),
            ("FUJIFILM", "X100V", "RAF", Sensor::XTrans),
            ("FUJIFILM", "X100", "RAF", Sensor::Bayer),
            ("FUJIFILM", "X-T200", "RAF", Sensor::Bayer),
            ("FUJIFILM", "X-A5", "RAF", Sensor::Bayer),
            ("FUJIFILM", "GFX100S", "RAF", Sensor::Bayer),
            ("FUJIFILM", "X-S10", "RAF", Sensor::XTrans),
            ("FUJIFILM", "X-Pro3", "RAF", Sensor::XTrans),
            ("NIKON CORPORATION", "NIKON D850", "NEF", Sensor::Bayer),
        ];
        for (make, model, format, want) in cases {
            assert_eq!(default_sensor(make, model, format), want, "{make} {model} {format}");
        }
    }

    #[test]
    fn vars_from_table_and_defaults() {
        let mut t = Table::default();
        assert!(t.learn(&body("SIGMA", "SIGMA DP2 Quattro"), "X3F"));
        assert!(!t.learn(&body("SIGMA", "sigma dp2 quattro "), "X3F"), "same model, other case");
        assert!(t.learn(&body("RICOH IMAGING COMPANY, LTD.", "RICOH GR IIIx"), "DNG"));
        t.cameras[0].folder = "DP2Q".into();
        t.cameras[1].folder = "RICOH/GR3X".into();
        t.sensor_names = ["FOVEON".into(), "BAYER".into(), String::new()];
        let v = t.vars(Some(&body("SIGMA", "SIGMA DP2 Quattro")), "X3F");
        assert_eq!((v.make.as_str(), v.camera.as_str(), v.sensor.as_str(), v.serial.as_str()), ("SIGMA", "DP2Q", "FOVEON", NO_SERIAL));
        let p = crate::folder_pattern::apply_for("{Sensor}/{Camera}/{YYYY}{MM}{DD}", "2026-12-13", &t.vars(Some(&body("RICOH IMAGING COMPANY, LTD.", "RICOH GR IIIx")), "DNG"));
        assert_eq!(p, std::path::PathBuf::from("BAYER/RICOH/GR3X/20261213"));
        // not in the table: defaults; the group's own default name when it was not renamed
        let f = t.vars(Some(&body("FUJIFILM", "X-T5")), "RAF");
        assert_eq!((f.camera.as_str(), f.sensor.as_str()), ("X-T5", "X-Trans"));
        // no model (and no body): Unknown
        let u = t.vars(Some(&Body::new(Some("SIGMA"), None, Some("123"))), "X3F");
        assert_eq!((u.make.as_str(), u.camera.as_str(), u.sensor.as_str(), u.serial.as_str()), ("SIGMA", UNKNOWN, UNKNOWN, "123"));
        assert_eq!(t.vars(None, "JPG"), CameraVars::unknown());
        // two cameras may share a folder name
        t.cameras[1].folder = "DP2Q".into();
        assert_eq!(t.vars(Some(&body("RICOH IMAGING COMPANY, LTD.", "RICOH GR IIIx")), "DNG").camera, "DP2Q");
    }

    #[test]
    fn json_round_trip_and_old_settings() {
        let mut t = Table::default();
        t.learn(&body("FUJIFILM", "X-T5"), "RAF");
        t.learn(&Body::new(Some("SIGMA"), Some("SIGMA sd Quattro"), Some("9")), "X3F");
        t.cameras[1].folder = "SDQ".into();
        t.sensor_names[Sensor::Foveon as usize] = "FOVEON".into();
        assert_eq!(Table::from_json(&t.to_json()), t);
        // a missing or broken setting is an empty table
        assert_eq!(Table::from_json(&Value::Null), Table::default());
        assert_eq!(Table::from_json(&json!({"cameras": [{"folder": "x"}, {"model": "A", "sensor": "nonsense"}, 3]})).cameras.len(), 1);
        assert_eq!(t.cameras[0].label(), "FUJIFILM X-T5");
        assert_eq!(t.cameras[1].label(), "SIGMA sd Quattro");
        // a body survives the journal
        let b = Body::new(Some("NIKON CORPORATION "), Some("NIKON D500\0"), Some(" 123 "));
        assert_eq!(b.model.as_deref(), Some("NIKON D500"));
        assert_eq!(Body::from_json(&b.to_json()), Some(b));
        assert_eq!(Body::from_json(&Value::Null), None);
    }
}
