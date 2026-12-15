//! Test aid `GRAINEO_FOREIGN_TEST` (only with `GRAINEO_DATA_DIR`), for screenshots of the foreign-label interface
//! without mouse control. Parts separated by ';':
//! - `catalog=<path>` opens the catalog window with this Capture One catalog chosen (the scan starts at once);
//! - `answer=<value>:<target>` answers a question in the window as a click would (`target` 0–5 label, `k` keyword,
//!   `m` only keep, `i` ignore);
//! - `table` unfolds every table "Alle Zuordnungen"; `prefs` unfolds the mapping in the settings;
//! - `prefsanswer=<program key>:<value>:<target>` changes the mapping in the settings as a choice in its table would
//!   (not applied: the button "Auf N Fotos anwenden" does that);
//! - `go@<s>` presses the window's main button s seconds after the scan is done (the takeover starts);
//! - `pause@<s>` holds the running takeover s seconds after it started (as the button in the activity list);
//! - `details` unfolds the details of the result; `band` shows the notice band even when it was closed.

use std::sync::OnceLock;

fn parts() -> &'static Vec<(String, Option<String>)> {
    static P: OnceLock<Vec<(String, Option<String>)>> = OnceLock::new();
    P.get_or_init(|| {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return Vec::new();
        }
        let v = engine::env::var("GRAINEO_FOREIGN_TEST").unwrap_or_default();
        parse(&v)
    })
}

/// `"catalog=/x;table;go@3"` → [("catalog", Some("/x")), ("table", None), ("go", Some("@3"))].
pub fn parse(v: &str) -> Vec<(String, Option<String>)> {
    v.split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.find(['=', '@']) {
            Some(i) if p.as_bytes()[i] == b'=' => (p[..i].to_string(), Some(p[i + 1..].to_string())),
            Some(i) => (p[..i].to_string(), Some(p[i..].to_string())),
            None => (p.to_string(), None),
        })
        .collect()
}

pub fn has(key: &str) -> bool {
    parts().iter().any(|(k, _)| k == key)
}

/// Every value of `key=…`.
pub fn values(key: &str) -> Vec<String> {
    parts().iter().filter(|(k, _)| k == key).filter_map(|(_, v)| v.clone()).filter(|v| !v.starts_with('@')).collect()
}

/// Seconds of `key@<s>`.
pub fn seconds(key: &str) -> Option<f64> {
    parts().iter().find(|(k, _)| k == key).and_then(|(_, v)| v.as_deref()?.strip_prefix('@')?.parse().ok())
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_parts() {
        let p = super::parse("catalog=/a b/c.cocatalog; table ;go@3;answer=2:2");
        assert_eq!(p[0], ("catalog".into(), Some("/a b/c.cocatalog".into())));
        assert_eq!(p[1], ("table".into(), None));
        assert_eq!(p[2], ("go".into(), Some("@3".into())));
        assert_eq!(p[3], ("answer".into(), Some("2:2".into())));
    }
}
