//! File name pattern: the names an import gives its copies and the batch rename gives the photos of the library.
//!
//! One pattern for both, written like the folder pattern ([`crate::folder_pattern`]) and with its placeholders for the
//! capture day (`{YYYY}` `{YY}` `{MM}` `{DD}` `{MMM}`) and the camera (`{Sensor}` `{Camera}` `{Make}` `{Serial}`, in any
//! case), plus:
//!
//! | placeholder | value |
//! |---|---|
//! | `{name}` | original file name without extension |
//! | `{hhmmss}` | capture time |
//! | `{n}`, `{n:4}` | running number (with leading zeros) |
//!
//! The result is the name without extension; the extension of a file never changes. Rules:
//!
//! - an empty pattern and `{name}` alone keep the original name exactly as it is;
//! - a placeholder without a value (no capture time) leaves no doubled separator behind;
//! - characters that macOS or Windows do not allow become `_`, a name reserved by Windows gets a leading `_`, leading
//!   and trailing dots and spaces go (the same cleaning as for folders); a `/` is no folder here;
//! - at most [`MAX_STEM`] bytes: the original name in it is shortened first, so numbers and dates stay whole;
//! - nothing usable left: the original name.

use crate::folder_pattern::{clean_part, expand_day, CameraVars, CAMERA_PLACEHOLDERS, PLACEHOLDERS};

/// The pattern of an import that keeps the names.
pub const DEFAULT: &str = "{name}";
/// Placeholders besides those of the folder pattern (the number also as `{n:DIGITS}`).
pub const OWN_PLACEHOLDERS: [&str; 3] = ["{name}", TIME, "{n}"];
const TIME: &str = "{hhmmss}";
/// Longest name without extension in bytes: room for `-123`, the extension and `.xmp` within the usual 255, also on
/// drives that count differently.
pub const MAX_STEM: usize = 200;
/// Most digits of a number.
pub const MAX_DIGITS: usize = 9;
const SEPARATORS: [char; 4] = [' ', '_', '-', '.'];

/// What a photo offers for its name.
#[derive(Clone, Copy, Debug)]
pub struct Photo<'a> {
    /// original name without extension
    pub stem: &'a str,
    /// capture time `YYYY-MM-DDThh:mm:ss`, or only the day
    pub capture: Option<&'a str>,
    pub camera: &'a CameraVars,
    /// its running number
    pub number: u64,
}

/// Does the pattern keep the original names?
pub fn keeps_names(pattern: &str) -> bool {
    matches!(pattern.trim(), "" | DEFAULT)
}

/// The pattern as stored: the default is stored empty.
pub fn stored(pattern: &str) -> String {
    if keeps_names(pattern) { String::new() } else { pattern.trim().to_string() }
}

/// The pattern to show for a stored one.
pub fn effective(stored: &str) -> &str {
    if keeps_names(stored) { DEFAULT } else { stored }
}

/// Digits of a number placeholder (`{n}` = 1, `{n:3}` = 3), `None` for anything else.
pub fn number_digits(code: &str) -> Option<usize> {
    let inner = code.strip_prefix('{')?.strip_suffix('}')?;
    match inner.strip_prefix('n')? {
        "" => Some(1),
        rest => rest.strip_prefix(':')?.trim().parse::<usize>().ok().map(|d| d.clamp(1, MAX_DIGITS)),
    }
}

/// Is `code` (with braces) a placeholder of a file name?
pub fn is_placeholder(code: &str) -> bool {
    OWN_PLACEHOLDERS.contains(&code) || PLACEHOLDERS.contains(&code) || number_digits(code).is_some() || CAMERA_PLACEHOLDERS.iter().any(|c| c.eq_ignore_ascii_case(code))
}

/// Does the pattern use a running number?
pub fn uses_number(pattern: &str) -> bool {
    codes(pattern).any(|c| number_digits(c).is_some())
}

/// Does the pattern use the serial number (read from the file only then)?
pub fn uses_serial(pattern: &str) -> bool {
    codes(pattern).any(|c| c.eq_ignore_ascii_case("{serial}"))
}

/// Does the pattern use the camera?
pub fn uses_camera(pattern: &str) -> bool {
    codes(pattern).any(|c| CAMERA_PLACEHOLDERS.iter().any(|p| p.eq_ignore_ascii_case(c)))
}

/// Does the pattern use the capture day or time?
pub fn uses_date(pattern: &str) -> bool {
    codes(pattern).any(|c| PLACEHOLDERS.contains(&c) || c == TIME)
}

/// The words `{…}` of a pattern.
fn codes(pattern: &str) -> impl Iterator<Item = &str> {
    pieces(pattern).into_iter().filter(|p| p.starts_with('{') && p.ends_with('}'))
}

/// The pattern cut into words `{…}` and the text between them.
fn pieces(pattern: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = pattern;
    while let Some(a) = rest.find('{') {
        let Some(b) = rest[a..].find('}') else { break };
        if a > 0 {
            out.push(&rest[..a]);
        }
        out.push(&rest[a..a + b + 1]);
        rest = &rest[a + b + 1..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// Value of the placeholder `code` at the photo (empty: it has none), `None` when it is no placeholder.
pub fn value(code: &str, p: &Photo) -> Option<String> {
    if let Some(d) = number_digits(code) {
        return Some(format!("{:0d$}", p.number, d = d));
    }
    if code == "{name}" {
        return Some(p.stem.to_string());
    }
    if PLACEHOLDERS.contains(&code) {
        return Some(p.capture.and_then(|c| c.get(..10)).and_then(|day| expand_day(code, day)).unwrap_or_default());
    }
    if code == TIME {
        let time = p.capture.and_then(|c| c.get(11..19)).filter(|t| t.bytes().enumerate().all(|(i, b)| if i == 2 || i == 5 { b == b':' } else { b.is_ascii_digit() }));
        return Some(time.map(|t| t.replace(':', "")).unwrap_or_default());
    }
    let c = p.camera;
    let v = match code.to_ascii_lowercase().as_str() {
        "{sensor}" => &c.sensor,
        "{camera}" => &c.camera,
        "{make}" => &c.make,
        "{serial}" => &c.serial,
        _ => return None,
    };
    Some(v.clone())
}

/// The name without extension that `pattern` gives the photo (see the module text; never empty).
pub fn stem_for(pattern: &str, p: &Photo) -> String {
    if keeps_names(pattern) {
        return p.stem.to_string();
    }
    let full = fill(pattern, p);
    let mut s = clean(&full);
    if s.len() > MAX_STEM && pattern.contains("{name}") {
        // the original name gives way, the rest of the pattern stays whole
        let over = (s.len() - MAX_STEM).div_ceil(pattern.matches("{name}").count());
        let name = cut(p.stem, p.stem.len().saturating_sub(over));
        s = clean(&fill(pattern, &Photo { stem: name, ..*p }));
    }
    let s = clean(cut(&s, MAX_STEM));
    if s.is_empty() { p.stem.to_string() } else { s }
}

fn clean(s: &str) -> String {
    crate::nfc(&clean_part(&s.replace(['/', '\\'], "_")))
}

/// `s` with at most `max` bytes, cut at a character boundary.
fn cut(s: &str, max: usize) -> &str {
    let mut e = max.min(s.len());
    while !s.is_char_boundary(e) {
        e -= 1;
    }
    &s[..e]
}

fn fill(pattern: &str, p: &Photo) -> String {
    let mut out = String::new();
    // a placeholder stayed empty: the separator after it goes when one is before it (or nothing is)
    let mut gap = false;
    for piece in pieces(pattern.trim()) {
        match value(piece, p) {
            Some(v) if v.is_empty() => gap = true,
            Some(v) => {
                out.push_str(&v);
                gap = false;
            }
            None => {
                let text = if gap && (out.is_empty() || out.ends_with(SEPARATORS)) { piece.trim_start_matches(SEPARATORS) } else { piece };
                out.push_str(text);
                gap = gap && text.is_empty();
            }
        }
    }
    if gap {
        out.truncate(out.trim_end_matches(SEPARATORS).len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam() -> CameraVars {
        CameraVars { make: "SIGMA".into(), camera: "RICOH/GR3X".into(), sensor: "Foveon".into(), serial: "931".into() }
    }

    fn name(pattern: &str, stem: &str, capture: Option<&str>, number: u64) -> String {
        stem_for(pattern, &Photo { stem, capture, camera: &cam(), number })
    }

    #[test]
    fn placeholders() {
        let t = Some("2026-12-03T09:08:07");
        for (p, want) in [
            ("", "DP3M0454"),
            ("{name}", "DP3M0454"),
            ("  ", "DP3M0454"),
            ("{YYYY}{MM}{DD}_{name}", "20261203_DP3M0454"),
            ("{YY}-{MMM}-{DD}", "26-Dec-03"),
            ("{YYYY}{MM}{DD}-{hhmmss}", "20261203-090807"),
            ("Trip_{n:3}", "Trip_007"),
            ("{n}", "7"),
            ("{n:0}{n:99}", "7000000007"),
            // a camera name that means two folder levels is one name here
            ("{camera} {MAKE} {Serial}", "RICOH_GR3X SIGMA 931"),
            ("{Kamera}_{name}", "{Kamera}_DP3M0454"),
            ("{name", "{name"),
        ] {
            assert_eq!(name(p, "DP3M0454", t, 7), want, "{p}");
        }
    }

    #[test]
    fn missing_values_leave_no_separators() {
        for (p, want) in [("{YYYY}-{MM}-{DD}_{name}", "A1"), ("{name}_{YYYY}", "A1"), ("{name}_{hhmmss}_{n:2}", "A1_03"), ("x {hhmmss} y", "x y"), ("{YYYY}", "A1"), ("{YYYY}_{hhmmss}", "A1")] {
            assert_eq!(name(p, "A1", None, 3), want, "{p}");
        }
        // only the day is known
        assert_eq!(name("{YYYY}{MM}{DD}_{hhmmss}_{name}", "A1", Some("2026-12-03"), 1), "20261203_A1");
        assert_eq!(name("{YYYY}_{name}", "A1", Some("0000:00:00 00:00:00"), 1), "A1");
    }

    #[test]
    fn names_are_safe_on_every_system() {
        for (p, want) in [
            ("a/b\\c", "a_b_c"),
            ("a:b*c?\"<>|", "a_b_c_____"),
            ("CON", "_CON"),
            ("lpt1.{n}", "_lpt1.1"),
            ("..{name}. ", "A1"),
            ("...", "A1"),
            ("\u{202E}x\u{200B}", "x"),
            ("a\tb", "a_b"),
            // composed, however it was typed
            ("U\u{308}ber", "\u{dc}ber"),
        ] {
            assert_eq!(name(p, "A1", None, 1), want, "{p:?}");
        }
        // values are text: braces in a file name are no placeholders
        assert_eq!(name("{name}_{n}", "{YYYY}", Some("2026-12-03"), 1), "{YYYY}_1");
    }

    #[test]
    fn long_names_keep_number_and_date() {
        let long = "ä".repeat(120);
        let s = name("{YYYY}_{name}_{n:4}", &long, Some("2026-12-03"), 12);
        assert!(s.len() <= MAX_STEM && s.starts_with("2026_ä") && s.ends_with("ä_0012"), "{s}");
        let s = name(&"x".repeat(400), "A1", None, 1);
        assert_eq!(s.len(), MAX_STEM);
        // the default never changes a name, however long
        assert_eq!(name("{name}", &long, None, 1), long);
    }

    #[test]
    fn what_a_pattern_uses() {
        assert!(uses_number("a{n:3}") && uses_number("{n}") && !uses_number("{name}") && !uses_number("{n:x}"));
        assert!(uses_serial("{SERIAL}") && !uses_serial("{Camera}"));
        assert!(uses_date("{hhmmss}") && uses_date("{DD}") && !uses_date("{name}_{n}"));
        assert!(is_placeholder("{n:3}") && is_placeholder("{Sensor}") && !is_placeholder("{date}") && !is_placeholder("{N}"));
        assert_eq!((stored("{name}"), stored(" {n} "), effective("")), (String::new(), "{n}".to_string(), "{name}"));
    }
}
