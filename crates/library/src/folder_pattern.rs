//! Folder pattern of an import "by date": which subfolders a photo of a given day goes to.
//!
//! A pattern is text with placeholders, `/` (or `\`) separates subfolders, e.g. `{YYYY}/{YYYY}-{MM}-{DD}`
//! (the default, the layout of every import before patterns existed). Placeholders:
//!
//! | placeholder | value for 2015-03-02 |
//! |---|---|
//! | `{YYYY}` | `2015` |
//! | `{YY}` | `15` |
//! | `{MM}` | `03` |
//! | `{DD}` | `02` |
//! | `{MMM}` | `Mar` (English abbreviation: folder names must not change with the language of the interface) |
//!
//! and per camera (case does not matter; values from [`crate::camera_names`], filled per photo from its EXIF):
//!
//! | placeholder | value |
//! |---|---|
//! | `{Sensor}` | group of the camera's sensor (`Foveon`, `Bayer`, `X-Trans`, names editable) |
//! | `{Camera}` | folder name of the camera (`DP2 Quattro`; a `/` in it adds a level, `RICOH/GR3X`) |
//! | `{Make}` | maker, short (`SIGMA`, `NIKON`) |
//! | `{Serial}` | body serial number (`NoSerial` when the file has none) |
//!
//! A photo without a camera model gets `Unknown` for camera, sensor and maker. Without these placeholders in the
//! pattern nothing changes (the default has none).
//!
//! Anything else is kept as text. The result is always a safe relative path: characters not allowed in folder names on
//! macOS or Windows become `_`, invisible characters and leading and trailing dots and spaces go (no hidden folders),
//! empty parts, `.` and `..` are dropped. A pattern that leaves
//! nothing falls back to the default.

use std::path::PathBuf;

/// The pattern used when none is set (setting `importFolderPattern` empty or missing).
pub const DEFAULT: &str = "{YYYY}/{YYYY}-{MM}-{DD}";

/// The placeholders, in the order they are offered.
pub const PLACEHOLDERS: [&str; 5] = ["{YYYY}", "{YY}", "{MM}", "{DD}", "{MMM}"];

/// The placeholders per camera, in the order they are offered (accepted in any case).
pub const CAMERA_PLACEHOLDERS: [&str; 4] = ["{Sensor}", "{Camera}", "{Make}", "{Serial}"];

/// What a photo's camera puts into the pattern ([`crate::camera_names::Table::vars`]). `camera` and `sensor` may
/// contain `/` (one more folder level); in `make` and `serial` a `/` becomes `_`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraVars {
    pub make: String,
    pub camera: String,
    pub sensor: String,
    pub serial: String,
}

impl CameraVars {
    /// A photo whose camera is not known.
    pub fn unknown() -> CameraVars {
        use crate::camera_names::{NO_SERIAL, UNKNOWN};
        CameraVars { make: UNKNOWN.into(), camera: UNKNOWN.into(), sensor: UNKNOWN.into(), serial: NO_SERIAL.into() }
    }
}

/// Replace every `token` (ASCII) in `s` regardless of case.
fn replace_ci(s: &str, token: &str, value: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let t = token.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for (i, _) in lower.match_indices(&t) {
        out.push_str(&s[last..i]);
        out.push_str(value);
        last = i + t.len();
    }
    out.push_str(&s[last..]);
    out
}

/// Does `pattern` use one of the camera placeholders?
pub fn uses_camera(pattern: &str) -> bool {
    let p = effective(pattern).to_ascii_lowercase();
    CAMERA_PLACEHOLDERS.iter().any(|t| p.contains(&t.to_ascii_lowercase()))
}

/// Does `pattern` use the serial number (read from the file only then)?
pub fn uses_serial(pattern: &str) -> bool {
    effective(pattern).to_ascii_lowercase().contains("{serial}")
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The pattern to use for `stored` (empty → [`DEFAULT`]).
pub fn effective(stored: &str) -> &str {
    if stored.trim().is_empty() {
        DEFAULT
    } else {
        stored
    }
}

/// Replace the placeholders of `pattern` for `day` (`YYYY-MM-DD`) and the camera. `None` if `day` is not such a day.
/// The day first: a camera named `{YYYY}` stays that text.
fn expand(pattern: &str, day: &str, cam: &CameraVars) -> Option<String> {
    let dated = expand_day(pattern, day)?;
    let flat = |v: &str| v.replace(['/', '\\'], "_");
    let level = |v: &str| v.replace('\\', "/");
    let s = replace_ci(&dated, "{sensor}", &level(&cam.sensor));
    let s = replace_ci(&s, "{camera}", &level(&cam.camera));
    let s = replace_ci(&s, "{make}", &flat(&cam.make));
    Some(replace_ci(&s, "{serial}", &flat(&cam.serial)))
}

fn expand_day(pattern: &str, day: &str) -> Option<String> {
    if !crate::card_import::is_day(day) {
        return None;
    }
    let month: usize = day[5..7].parse().ok()?;
    let mmm = MONTHS.get(month.checked_sub(1)?)?;
    Some(pattern.replace("{YYYY}", &day[..4]).replace("{YY}", &day[2..4]).replace("{MMM}", mmm).replace("{MM}", &day[5..7]).replace("{DD}", &day[8..10]))
}

/// Invisible characters that change how a name reads (zero width, direction marks and overrides, byte order mark):
/// dropped, so `..\u{200B}` cannot pass as a name of its own that looks like `..`.
fn invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{00AD}')
}

/// One folder name made safe for macOS and Windows; empty if nothing usable is left. No hidden folder: leading dots
/// go (`.graineo/…` would put photos into the app's own folder, whose network Trash "Endgültig leeren" empties).
fn clean_part(part: &str) -> String {
    let s: String = part.chars().filter(|c| !invisible(*c)).map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c }).collect();
    let s = s.trim().trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() {
        return String::new();
    }
    // names Windows reserves for devices (also with an extension, also with spaces before it, also COM¹ …)
    let stem = s.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³')));
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT");
    if reserved {
        format!("_{s}")
    } else {
        s
    }
}

/// The folder parts for `pattern` and `day`, cleaned (never empty: falls back to the default); camera unknown.
pub fn parts(pattern: &str, day: &str) -> Vec<String> {
    parts_for(pattern, day, &CameraVars::unknown())
}

/// The folder parts for `pattern`, `day` and the photo's camera, cleaned (never empty: falls back to the default).
pub fn parts_for(pattern: &str, day: &str, cam: &CameraVars) -> Vec<String> {
    let split = |p: &str| -> Vec<String> { expand(p, day, cam).map(|e| e.split(['/', '\\']).map(clean_part).filter(|s| !s.is_empty()).collect()).unwrap_or_default() };
    let p = split(effective(pattern));
    if p.is_empty() {
        split(DEFAULT)
    } else {
        p
    }
}

/// The relative folder for `pattern` and `day` (empty path if `day` is not a day).
pub fn apply(pattern: &str, day: &str) -> PathBuf {
    parts(pattern, day).iter().collect()
}

/// The relative folder for `pattern`, `day` and the camera (empty path if `day` is not a day).
pub fn apply_for(pattern: &str, day: &str, cam: &CameraVars) -> PathBuf {
    parts_for(pattern, day, cam).iter().collect()
}

/// Placeholder-like words `{…}` of `pattern` that are not placeholders (kept as text; the dialog marks them).
pub fn unknown(pattern: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = pattern;
    while let Some(a) = rest.find('{') {
        let Some(b) = rest[a..].find('}') else { break };
        let word = &rest[a..a + b + 1];
        if !PLACEHOLDERS.contains(&word) && !CAMERA_PLACEHOLDERS.iter().any(|t| t.eq_ignore_ascii_case(word)) {
            out.push(word.to_string());
        }
        rest = &rest[a + b + 1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_the_old_layout() {
        for day in ["2015-03-02", "2026-12-31", "1999-01-09"] {
            assert_eq!(apply(DEFAULT, day), PathBuf::from(&day[..4]).join(day));
            assert_eq!(apply("", day), PathBuf::from(&day[..4]).join(day));
            assert_eq!(apply("   ", day), PathBuf::from(&day[..4]).join(day));
        }
    }

    #[test]
    fn placeholders() {
        let cases = [
            ("{YYYY}/{YYYY}-{MM}-{DD}", "2015/2015-03-02"),
            ("{YYYY}-{MM}-{DD}", "2015-03-02"),
            ("{YYYY}/{MM}/{DD}", "2015/03/02"),
            ("{YYYY}/{MM}", "2015/03"),
            ("{YY}{MM}{DD}", "150302"),
            ("{YYYY}/{MM} {MMM}", "2015/03 Mar"),
            ("Fotos/{YYYY}/Reise", "Fotos/2015/Reise"),
            ("{YYYY}\\{MM}", "2015/03"),
            ("{MMM}{MM}", "Mar03"),
            ("{Kamera}/{YYYY}", "{Kamera}/2015"),
        ];
        for (p, want) in cases {
            assert_eq!(apply(p, "2015-03-02"), PathBuf::from(want), "{p}");
        }
        assert_eq!(apply("{MMM}", "2015-12-02"), PathBuf::from("Dec"));
    }

    #[test]
    fn cleaning() {
        let cases = [
            ("../{YYYY}", "2015"),
            ("{YYYY}/../..", "2015"),
            ("/{YYYY}//./{MM}/", "2015/03"),
            ("a:b*c?/{DD}", "a_b_c_/02"),
            ("x<y>\"z|/{DD}", "x_y__z_/02"),
            ("dots.../ {MM} ", "dots/03"),
            ("con/{YYYY}", "_con/2015"),
            ("LPT1.txt/{YYYY}", "_LPT1.txt/2015"),
            ("COMx/{YYYY}", "COMx/2015"),
            ("tab\there", "tab_here"),
            ("../..", "2015/2015-03-02"),
            ("///", "2015/2015-03-02"),
        ];
        for (p, want) in cases {
            assert_eq!(apply(p, "2015-03-02"), PathBuf::from(want), "{p}");
        }
    }

    /// I6/I7 (review 1.9.0): no hidden folder (above all not the app's own `.graineo` with its network Trash), no
    /// invisible characters, more device names of Windows.
    #[test]
    fn no_hidden_folders_no_device_names() {
        let cases = [
            (".graineo/Papierkorb/{YYYY}-{MM}-{DD}", "graineo/Papierkorb/2015-03-02"),
            (".Trash/{YYYY}", "Trash/2015"),
            ("...x/{MM}", "x/03"),
            ("..\u{200B}/{YYYY}", "2015"),
            ("..\u{FF0F}../{YYYY}", "\u{FF0F}/2015"),
            ("a\u{202E}b/{DD}", "ab/02"),
            ("COM\u{b9}/{YYYY}", "_COM\u{b9}/2015"),
            ("LPT\u{b3}/{YYYY}", "_LPT\u{b3}/2015"),
            ("CONIN$/{YYYY}", "_CONIN$/2015"),
            ("conout$/{YYYY}", "_conout$/2015"),
            ("con .txt/{YYYY}", "_con .txt/2015"),
        ];
        for (p, want) in cases {
            let got = apply(p, "2015-03-02");
            assert_eq!(got, PathBuf::from(want), "{p:?}");
            assert!(got.components().all(|c| !c.as_os_str().to_string_lossy().starts_with('.')), "{p:?}: hidden folder {got:?}");
        }
    }

    #[test]
    fn not_a_day() {
        assert_eq!(apply(DEFAULT, "unknown"), PathBuf::new());
        assert_eq!(apply(DEFAULT, "2015-13-02"), PathBuf::new());
    }

    fn cam(make: &str, camera: &str, sensor: &str, serial: &str) -> CameraVars {
        CameraVars { make: make.into(), camera: camera.into(), sensor: sensor.into(), serial: serial.into() }
    }

    #[test]
    fn camera_placeholders() {
        let c = cam("SIGMA", "DP2Q", "FOVEON", "9300123");
        let cases = [
            ("{Sensor}/{Camera}/{YYYY}{MM}{DD}", "FOVEON/DP2Q/20261213"),
            ("{sensor}/{CAMERA}/{yyyy}", "FOVEON/DP2Q/{yyyy}"),
            ("{Make}-{Serial}", "SIGMA-9300123"),
            ("{make}/{serial}/{DD}", "SIGMA/9300123/13"),
        ];
        for (p, want) in cases {
            assert_eq!(apply_for(p, "2026-12-13", &c), PathBuf::from(want), "{p}");
        }
        // a level from the table, but never from maker or serial
        let r = cam("RICOH/X", "RICOH/GR3X", "BAYER", "a/b");
        assert_eq!(apply_for("{Sensor}/{Camera}/{Make}/{Serial}", "2026-12-13", &r), PathBuf::from("BAYER/RICOH/GR3X/RICOH_X/a_b"));
        // no camera placeholder: the camera changes nothing
        assert_eq!(apply_for(DEFAULT, "2026-12-13", &c), apply(DEFAULT, "2026-12-13"));
        assert!(!uses_camera(DEFAULT) && !uses_camera(""));
        assert!(uses_camera("{camera}/{YYYY}") && uses_serial("{SERIAL}") && !uses_serial("{Camera}"));
    }

    #[test]
    fn camera_values_are_cleaned() {
        let evil = cam("..", "../../etc", ".hidden", "a:b*");
        assert_eq!(apply_for("{Camera}/{Make}/{Sensor}/{Serial}", "2026-12-13", &evil), PathBuf::from("etc/hidden/a_b_"));
        // nothing usable left: the default
        assert_eq!(apply_for("{Camera}", "2026-12-13", &cam("", "..", "", "")), PathBuf::from("2026/2026-12-13"));
        assert_eq!(apply_for("{Camera}/{YYYY}", "2026-12-13", &CameraVars::unknown()), PathBuf::from("Unknown/2026"));
        assert_eq!(apply_for("{Camera}", "2026-12-13", &cam("x", "{YYYY}", "", "")), PathBuf::from("{YYYY}"));
    }

    #[test]
    fn unknown_words() {
        assert!(unknown("{camera}/{Sensor}/{MAKE}/{Serial}").is_empty());
        assert_eq!(unknown("{YYYY}/{Kamera}-{MM}"), vec!["{Kamera}".to_string()]);
        assert!(unknown(DEFAULT).is_empty());
        assert!(unknown("{YYYY").is_empty());
    }
}
