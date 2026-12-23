//! Placeholders of the watermark text: `{c}` (©), `{year}`, `{creator}`, `{copyright}`, `{name}`, `{title}`, `{date}`,
//! `{camera}`. Anything else in braces stays text.

/// The placeholders in the order the palette offers them: (code, German label key).
pub const PLACEHOLDERS: [(&str, &str); 8] =
    [("{c}", "©"), ("{year}", "Jahr"), ("{creator}", "Urheber"), ("{copyright}", "Copyright"), ("{name}", "Originalname"), ("{title}", "Titel"), ("{date}", "Datum"), ("{camera}", "Kamera")];

/// Is `code` (with braces) a placeholder?
pub fn is_placeholder(code: &str) -> bool {
    PLACEHOLDERS.iter().any(|(c, _)| *c == code)
}

/// What the placeholders read from one photo. A `None` author is empty; `keep_authors` leaves `{creator}` and
/// `{copyright}` in the text (the export reads them from the library per photo later, see [`fill_authors`]).
#[derive(Clone, Debug, Default)]
pub struct Fields<'a> {
    /// original file name without extension
    pub name: &'a str,
    pub title: Option<&'a str>,
    /// capture time `YYYY-MM-DDThh:mm:ss`
    pub capture: Option<&'a str>,
    pub camera: Option<&'a str>,
    pub creator: Option<&'a str>,
    pub copyright: Option<&'a str>,
    pub keep_authors: bool,
    /// the year `{year}` takes without a capture date
    pub current_year: i32,
}

fn year_of(f: &Fields) -> String {
    f.capture.and_then(|c| c.get(..4)).filter(|y| y.bytes().all(|b| b.is_ascii_digit())).map(str::to_string).unwrap_or_else(|| f.current_year.to_string())
}

/// `pattern` with the placeholders filled in; blanks collapsed and trimmed.
pub fn fill(pattern: &str, f: &Fields) -> String {
    substitute(pattern, |code| match code {
        "{c}" => Some("©".to_string()),
        "{year}" => Some(year_of(f)),
        "{creator}" | "{copyright}" if f.keep_authors => None,
        "{creator}" => Some(f.creator.unwrap_or_default().to_string()),
        "{copyright}" => Some(f.copyright.unwrap_or_default().to_string()),
        "{name}" => Some(f.name.to_string()),
        "{title}" => Some(f.title.unwrap_or_default().to_string()),
        "{date}" => Some(f.capture.and_then(|c| c.get(..10)).unwrap_or_default().to_string()),
        "{camera}" => Some(f.camera.unwrap_or_default().to_string()),
        _ => None,
    })
}

/// The `{creator}` and `{copyright}` that [`fill`] left in `text`, filled in.
pub fn fill_authors(text: &str, creator: Option<&str>, copyright: Option<&str>) -> String {
    substitute(text, |code| match code {
        "{creator}" => Some(creator.unwrap_or_default().to_string()),
        "{copyright}" => Some(copyright.unwrap_or_default().to_string()),
        _ => None,
    })
}

/// Does `text` still hold an author placeholder?
pub fn has_authors(text: &str) -> bool {
    text.contains("{creator}") || text.contains("{copyright}")
}

fn substitute(pattern: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        let Some(len) = rest[open..].find('}') else { break };
        let code = &rest[open..open + len + 1];
        out.push_str(&rest[..open]);
        match value(code) {
            Some(v) => out.push_str(&v),
            None => out.push_str(code),
        }
        rest = &rest[open + len + 1..];
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Fields<'static> {
        Fields { name: "DP3M0454", capture: Some("2025-12-14T10:11:12"), creator: Some("Jo Example"), camera: Some("dp3 Merrill"), current_year: 2026, ..Default::default() }
    }

    #[test]
    fn fills_the_known_placeholders() {
        assert_eq!(fill("{c} {year} {creator}", &fields()), "© 2025 Jo Example");
        assert_eq!(fill("{name} · {date} · {camera}", &fields()), "DP3M0454 · 2025-12-14 · dp3 Merrill");
    }

    #[test]
    fn unknown_braces_stay_and_empty_values_leave_no_gap() {
        assert_eq!(fill("{x} {title} end", &fields()), "{x} end");
        let none = Fields { current_year: 2026, ..Default::default() };
        assert_eq!(fill("{c} {year}", &none), "© 2026");
    }

    #[test]
    fn authors_can_wait_for_the_export() {
        let f = Fields { keep_authors: true, ..fields() };
        let t = fill("{c} {year} {creator}", &f);
        assert_eq!(t, "© 2025 {creator}");
        assert!(has_authors(&t));
        assert_eq!(fill_authors(&t, Some("A. B."), None), "© 2025 A. B.");
        assert_eq!(fill_authors("{copyright}", None, Some("Mine")), "Mine");
    }
}
