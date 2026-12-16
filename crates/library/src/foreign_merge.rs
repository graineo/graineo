//! The three-way rule for values taken over from another program's catalog (pure functions).
//!
//! Like the Lightroom import (`crate::lightroom::merge`): a value from the catalog is taken only while the graineo
//! value is still the one the catalog had at the last import (`foreign_state`). Changed on both sides since then: the
//! graineo value stays and the field is a conflict for the report. Changed only in graineo: the graineo value stays,
//! nothing to report. Without a stored state (the photo is seen for the first time) the catalog value is taken only
//! where graineo has nothing (default value); a different own value stays and is a conflict.
//!
//! Keywords are a set: while the photo's keywords are the ones of the last import, they follow the catalog; otherwise
//! keywords new in the catalog are added and nothing is removed (an own change is never undone).
//!
//! Sidecars keep their own rule ("per field group the newer state wins", `crate::sync`); this module is only for
//! catalogs.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Values of one photo (graineo or catalog). `None` in a catalog value: the catalog cannot express it (e.g. Capture One
/// knows no pick/reject flag) – the field is left alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Values {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stars: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<i8>,
    /// graineo label 0–5 (for catalog values: what the foreign label maps to; `None` when it is not clear yet)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<u8>,
    /// keyword paths joined with '|'
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keywords: Option<BTreeSet<String>>,
    /// title and caption ("" = none; `None` in a catalog value: not taken over)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

/// A field whose own value kept a different catalog value out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    Stars,
    Flag,
    Label,
    Keywords,
    Title,
    Caption,
}

impl Field {
    pub fn key(self) -> &'static str {
        match self {
            Field::Stars => "stars",
            Field::Flag => "flag",
            Field::Label => "label",
            Field::Keywords => "keywords",
            Field::Title => "title",
            Field::Caption => "caption",
        }
    }
}

/// What to write for one photo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Merged {
    /// the new value of each field that changes (`None`: stays as it is)
    pub set: Values,
    pub conflicts: Vec<Field>,
}

/// One scalar field. `own`: graineo now; `old`: the catalog value at the last import (`None`: never imported);
/// `foreign`: the catalog now; `empty`: graineo's "nothing set". Returns the value to write (if it changes) and
/// whether this is a conflict.
pub fn field<T: PartialEq + Copy>(own: T, old: Option<T>, foreign: T, empty: T) -> (Option<T>, bool) {
    if own == foreign {
        return (None, false);
    }
    match old {
        // unchanged in graineo since the last import: the catalog wins
        Some(o) if o == own => (Some(foreign), false),
        // changed in graineo; a conflict only if the catalog changed too
        Some(o) => (None, o != foreign),
        // first import: fill what graineo does not have, keep the rest
        None if own == empty => (Some(foreign), false),
        None => (None, true),
    }
}

/// A text field (title, caption) by the same rule as [`field`]; "" is graineo's "nothing set".
pub fn text(own: &str, old: Option<&str>, foreign: &str) -> (Option<String>, bool) {
    let (v, conflict) = field(own, old, foreign, "");
    (v.map(str::to_string), conflict)
}

/// The keyword set (see module docs). Returns the new set if it changes, and whether something was kept out.
pub fn keywords(own: &BTreeSet<String>, old: Option<&BTreeSet<String>>, foreign: &BTreeSet<String>) -> (Option<BTreeSet<String>>, bool) {
    if own == foreign {
        return (None, false);
    }
    let base = old.cloned().unwrap_or_default();
    if old.is_some_and(|o| o == own) || (old.is_none() && own.is_empty()) {
        return (Some(foreign.clone()), false);
    }
    // own changes stay: add what is new in the catalog, remove nothing
    let added: BTreeSet<String> = foreign.difference(&base).cloned().collect();
    let union: BTreeSet<String> = own.union(&added).cloned().collect();
    // a keyword the catalog removed since, still on the photo after an own change: kept, a conflict
    let conflict = base.difference(foreign).any(|k| own.contains(k));
    ((union != *own).then_some(union), conflict)
}

/// The whole photo: `own` (graineo, every field `Some`), `old` (stored catalog state), `foreign` (catalog now).
pub fn merge(own: &Values, old: Option<&Values>, foreign: &Values) -> Merged {
    let mut m = Merged::default();
    let mut scalar = |o: Option<u8>, old: Option<Option<u8>>, f: Option<u8>, field_id: Field| -> Option<u8> {
        let (Some(o), Some(f)) = (o, f) else { return None };
        let (v, conflict) = field(o, old.flatten(), f, 0);
        if conflict {
            m.conflicts.push(field_id);
        }
        v
    };
    m.set.stars = scalar(own.stars, old.map(|v| v.stars), foreign.stars, Field::Stars);
    m.set.label = scalar(own.label, old.map(|v| v.label), foreign.label, Field::Label);
    if let (Some(o), Some(f)) = (own.flag, foreign.flag) {
        let (v, conflict) = field(o, old.and_then(|v| v.flag), f, 0);
        if conflict {
            m.conflicts.push(Field::Flag);
        }
        m.set.flag = v;
    }
    if let (Some(o), Some(f)) = (&own.keywords, &foreign.keywords) {
        let (v, conflict) = keywords(o, old.and_then(|v| v.keywords.as_ref()), f);
        if conflict {
            m.conflicts.push(Field::Keywords);
        }
        m.set.keywords = v;
    }
    for (o, old_v, f, field_id, slot) in [
        (&own.title, old.and_then(|v| v.title.as_deref()), &foreign.title, Field::Title, &mut m.set.title),
        (&own.caption, old.and_then(|v| v.caption.as_deref()), &foreign.caption, Field::Caption, &mut m.set.caption),
    ] {
        if let (Some(o), Some(f)) = (o, f) {
            let (v, conflict) = text(o, old_v, f);
            if conflict {
                m.conflicts.push(field_id);
            }
            *slot = v;
        }
    }
    m.conflicts.sort();
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn scalar_three_way() {
        // (own, old, foreign) → (write, conflict)
        let cases: [(u8, Option<u8>, u8, Option<u8>, bool); 7] = [
            (0, None, 3, Some(3), false), // first import, graineo empty → catalog
            (2, None, 3, None, true),     // first import, own value differs → stays, conflict
            (3, None, 3, None, false),    // equal
            (3, Some(3), 4, Some(4), false), // unchanged in graineo → catalog
            (5, Some(3), 3, None, false), // changed only in graineo → stays, no conflict
            (5, Some(3), 4, None, true),  // changed on both sides → stays, conflict
            (4, Some(3), 4, None, false), // both made the same change
        ];
        for (own, old, foreign, want, conflict) in cases {
            assert_eq!(field(own, old, foreign, 0), (want, conflict), "own {own} old {old:?} foreign {foreign}");
        }
        // own cleared in graineo (0) while the catalog kept 2: own change, stays
        assert_eq!(field(0u8, Some(2), 2, 0), (None, false));
    }

    #[test]
    fn keywords_follow_until_changed() {
        let a = set(&["Natur|Wasser"]);
        let b = set(&["Natur|Wasser", "Ort|Garten"]);
        // first import into an empty photo
        assert_eq!(keywords(&set(&[]), None, &a), (Some(a.clone()), false));
        // unchanged since: catalog wins (also removing)
        assert_eq!(keywords(&b, Some(&b), &a), (Some(a.clone()), false));
        // own addition, catalog adds too: union, nothing removed
        let own = set(&["Natur|Wasser", "Mine"]);
        assert_eq!(keywords(&own, Some(&a), &b), (Some(set(&["Natur|Wasser", "Mine", "Ort|Garten"])), false));
        // catalog removed a keyword the photo still has after an own change: kept, conflict
        assert_eq!(keywords(&own, Some(&b), &set(&["Ort|Garten"])), (None, true));
        // first import over own keywords: union (nothing kept out, no conflict)
        assert_eq!(keywords(&set(&["Mine"]), None, &a), (Some(set(&["Mine", "Natur|Wasser"])), false));
    }

    #[test]
    fn whole_photo() {
        let own = Values { stars: Some(2), flag: Some(0), label: Some(0), keywords: Some(set(&[])), ..Default::default() };
        let old = Values { stars: Some(2), flag: None, label: Some(0), keywords: Some(set(&[])), ..Default::default() };
        let foreign = Values { stars: Some(4), flag: None, label: Some(3), keywords: Some(set(&["A"])), ..Default::default() };
        let m = merge(&own, Some(&old), &foreign);
        assert_eq!(m.set, Values { stars: Some(4), flag: None, label: Some(3), keywords: Some(set(&["A"])), ..Default::default() });
        assert!(m.conflicts.is_empty());
        // label not clear in the catalog (ambiguous): left alone
        let m = merge(&own, Some(&old), &Values { label: None, ..foreign.clone() });
        assert_eq!(m.set.label, None);
        // own change + catalog change
        let own2 = Values { stars: Some(5), ..own };
        assert_eq!(merge(&own2, Some(&old), &foreign).conflicts, vec![Field::Stars]);
    }

    #[test]
    fn title_and_caption() {
        let s = |t: &str| Some(t.to_string());
        // first import: fills an empty title, keeps an own caption (conflict)
        let own = Values { title: s(""), caption: s("Mine"), ..Default::default() };
        let foreign = Values { title: s("Bridge"), caption: s("Theirs"), ..Default::default() };
        let m = merge(&own, None, &foreign);
        assert_eq!((m.set.title.clone(), m.set.caption.clone()), (s("Bridge"), None));
        assert_eq!(m.conflicts, vec![Field::Caption]);
        // option off (`None` in the catalog value): left alone
        let m = merge(&own, None, &Values::default());
        assert_eq!((m.set.title, m.set.caption, m.conflicts.len()), (None, None, 0));
        // unchanged in graineo since the last import: the catalog wins
        let old = Values { title: s("Bridge"), caption: s("Mine"), ..Default::default() };
        let own = Values { title: s("Bridge"), caption: s("Mine"), ..Default::default() };
        let m = merge(&own, Some(&old), &Values { title: s("Bridge 2"), caption: s("Mine"), ..Default::default() });
        assert_eq!(m.set.title, s("Bridge 2"));
    }
}
