//! Slider "Lichter zurückholen" as stored in an edit: automatic for the photo, a value of its own, or off.
//!
//! An edit without the field follows its process version: automatic from [`crate::process::V22`] on, off before. So a
//! photo without an edit starts automatic, and every edit made before renders as it did.

use crate::Settings;

/// Stored value of the slider ([`Settings::highlight_return`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HighlightReturn {
    /// as much as the photo itself suggests
    Auto,
    /// 0 (off) … 1
    Own(f32),
}

impl serde::Serialize for HighlightReturn {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            HighlightReturn::Auto => s.serialize_str("auto"),
            HighlightReturn::Own(v) => s.serialize_f32(*v),
        }
    }
}

impl<'de> serde::Deserialize<'de> for HighlightReturn {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(f32),
            // any word reads as automatic: a later version's word must not make the edit unreadable
            Word(#[allow(dead_code)] String),
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Number(v) if v.is_finite() => HighlightReturn::Own(v.clamp(0.0, 1.0)),
            _ => HighlightReturn::Auto,
        })
    }
}

/// What an edit asks for; `None`: off.
pub fn choice(s: &Settings) -> Option<HighlightReturn> {
    match s.highlight_return {
        Some(HighlightReturn::Own(v)) if v <= 0.0 => None,
        Some(v) => Some(v),
        None => (s.process >= crate::process::V22).then_some(HighlightReturn::Auto),
    }
}

/// Is the slider at its automatic value?
pub fn is_auto(s: &Settings) -> bool {
    choice(s) == Some(HighlightReturn::Auto)
}

/// Back to the automatic value (double click, reset).
pub fn set_auto(s: &mut Settings) {
    s.highlight_return = (s.process < crate::process::V22).then_some(HighlightReturn::Auto);
}

/// A value of its own, 0 = off.
pub fn set_own(s: &mut Settings, v: f32) {
    s.highlight_return = Some(HighlightReturn::Own(v.clamp(0.0, 1.0)));
}

/// Takes the slider of `src` over to `dst`, whatever process versions the two have. Automatic stays automatic: the target
/// photo decides itself. An edit from before the slider says nothing about it, the target keeps its own.
pub fn carry(dst: &mut Settings, src: &Settings) {
    match src.highlight_return {
        Some(HighlightReturn::Own(v)) => set_own(dst, v),
        Some(HighlightReturn::Auto) => set_auto(dst),
        None if is_auto(src) => set_auto(dst),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{CURRENT, LEGACY, V21};

    fn read(json: &str) -> Settings {
        serde_json::from_str(json).expect("readable")
    }

    #[test]
    fn new_edits_start_automatic_and_stored_ones_stay_off() {
        assert!(is_auto(&Settings::default()));
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("highlightReturn"));
        for old in ["{}", r#"{"process":4,"exposure":0.3}"#, r#"{"process":6}"#] {
            assert_eq!(choice(&read(old)), None, "{old}");
        }
    }

    #[test]
    fn every_value_reads_back() {
        for process in [LEGACY, V21, CURRENT] {
            for v in [None, Some(HighlightReturn::Auto), Some(HighlightReturn::Own(0.0)), Some(HighlightReturn::Own(0.35))] {
                let s = Settings { process, highlight_return: v, ..Settings::default() };
                let json = serde_json::to_string(&s).unwrap();
                assert_eq!(read(&json), s, "{json}");
                assert_eq!(json.contains(r#""readerFormat":6"#), v.is_some(), "{json}");
            }
        }
        assert!(is_auto(&read(r#"{"process":6,"highlightReturn":"later"}"#)));
        assert_eq!(read(r#"{"highlightReturn":7}"#).highlight_return, Some(HighlightReturn::Own(1.0)));
    }

    #[test]
    fn carried_over_by_what_it_means() {
        let edit = |process, highlight_return| Settings { process, highlight_return, ..Settings::default() };
        for target in [LEGACY, V21, CURRENT] {
            let mut to = edit(target, Some(HighlightReturn::Own(0.2)));
            carry(&mut to, &edit(CURRENT, None));
            assert!(is_auto(&to));
            carry(&mut to, &edit(V21, Some(HighlightReturn::Own(0.6))));
            assert_eq!(choice(&to), Some(HighlightReturn::Own(0.6)));
            carry(&mut to, &edit(V21, None));
            assert_eq!(choice(&to), Some(HighlightReturn::Own(0.6)), "an old edit says nothing");
            carry(&mut to, &edit(CURRENT, Some(HighlightReturn::Own(0.0))));
            assert_eq!(choice(&to), None);
        }
    }
}
