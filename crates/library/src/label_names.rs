//! Names of the five colour labels. The single owner of what a label is called: the photos only store the
//! number (1 red … 5 purple, see [`crate::label`]); renaming changes no photo.
//!
//! Three sets: [`Set::Colors`] (default, the colour words in the interface language), [`Set::Workflow`]
//! (Select, Second, Approved, Review, To do – also translated) and [`Set::Custom`] (the user's own names; an empty
//! name falls back to the colour word). The choice lives in the library (`info` table, keys `label_set` and
//! `label_name_1` … `label_name_5`, no schema step); the set "colours" is the absence of `label_set`, the colour
//! words are never stored.
//!
//! The active names of the open library are held in memory ([`active`], loaded lazily from the library file,
//! replaced by [`save`]); photos outside the library use the same names.

use rusqlite::{Connection, OptionalExtension};
use std::sync::RwLock;

/// Longest own name in characters (longer input is cut).
pub const MAX_CHARS: usize = 24;

/// Colour words (German = translation keys of the interface), index 1–5.
pub const COLOR_WORDS: [&str; 6] = ["", "Rot", "Gelb", "Grün", "Blau", "Lila"];
/// English colour words: written to `xmp:Label` for the colours (the names of the default label sets of Lightroom
/// and Bridge, which compare the text with their active set), read in XMP and search.
pub const COLOR_WORDS_EN: [&str; 6] = ["", "Red", "Yellow", "Green", "Blue", "Purple"];
/// Names of the set "workflow" (German = translation keys), index 1–5.
pub const WORKFLOW_WORDS: [&str; 6] = ["", "Auswahl", "Zweite Wahl", "Freigegeben", "Prüfen", "Zu erledigen"];
/// English names of the set "workflow" (must match `en-ui.tsv`).
const WORKFLOW_WORDS_EN: [&str; 6] = ["", "Select", "Second", "Approved", "Review", "To Do"];

/// Stable value of label `n` for the column browser and its search rules (`label:rot`, `label:keine`): the German
/// colour word, independent of the names. Shown through [`LabelNames::name`].
pub fn search_key(n: u8) -> &'static str {
    match n {
        1..=5 => COLOR_WORDS[n as usize],
        _ => "Keine",
    }
}

/// Inverse of [`search_key`].
pub fn from_search_key(k: &str) -> Option<u8> {
    (0..=5u8).find(|&n| search_key(n) == k)
}

const KEY_SET: &str = "label_set";

fn name_key(n: u8) -> String {
    format!("label_name_{n}")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Set {
    #[default]
    Colors,
    Workflow,
    Custom,
}

impl Set {
    fn key(self) -> &'static str {
        match self {
            Set::Colors => "colors",
            Set::Workflow => "workflow",
            Set::Custom => "custom",
        }
    }

    fn from_key(k: &str) -> Set {
        match k {
            "workflow" => Set::Workflow,
            "custom" => Set::Custom,
            _ => Set::Colors,
        }
    }
}

/// The label names of a library.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LabelNames {
    pub set: Set,
    /// own names (index 0 = label 1); only meaningful with [`Set::Custom`], kept normalized
    pub custom: [String; 5],
    /// words of the built-in sets as the interface shows them (given by the app, never stored)
    pub words: Words,
}

/// The built-in workflow names in the interface language and in every language, handed over by the app
/// ([`set_words`]); the library itself knows no interface language. Empty = German / German and English.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words {
    /// shown workflow names (index 0 = label 1), written to `xmp:Label`
    pub workflow_shown: [String; 5],
    /// every translation of every workflow name, recognised when reading
    pub workflow_any: Vec<(u8, String)>,
}

/// Trims, removes control characters and cuts to [`MAX_CHARS`].
pub fn normalize(s: &str) -> String {
    let clean: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    clean.trim().chars().take(MAX_CHARS).collect::<String>().trim_end().to_string()
}

fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && a.to_lowercase() == b.to_lowercase()
}

impl LabelNames {
    /// The untranslated key of label `n` (1–5) for the built-in sets, or the own name (`None` for 0).
    fn raw(&self, n: u8) -> Option<(&str, bool)> {
        let i = n as usize;
        if !(1..=5).contains(&i) {
            return None;
        }
        Some(match self.set {
            Set::Colors => (COLOR_WORDS[i], true),
            Set::Workflow => (WORKFLOW_WORDS[i], true),
            Set::Custom if self.custom[i - 1].is_empty() => (COLOR_WORDS[i], true),
            Set::Custom => (self.custom[i - 1].as_str(), false),
        })
    }

    /// Display name of label `n` (1–5); `tr` translates the built-in words (interface language). Empty for 0.
    pub fn name(&self, n: u8, tr: impl Fn(&str) -> String) -> String {
        match self.raw(n) {
            Some((k, true)) => tr(k),
            Some((own, false)) => own.to_string(),
            None => String::new(),
        }
    }

    /// Text for `xmp:Label`: the colours (also an own name left empty) in English, as Lightroom and Bridge write
    /// their default set ("Red" … "Purple"; until 1.9.1 the German words); the workflow names in the interface
    /// language, own names as chosen. Empty for 0. Reading takes every one of them back ([`Self::from_text`]).
    pub fn xmp_text(&self, n: u8) -> &str {
        if self.set == Set::Workflow && (1..=5).contains(&n) && !self.words.workflow_shown[n as usize - 1].is_empty() {
            return &self.words.workflow_shown[n as usize - 1];
        }
        match self.raw(n) {
            Some((k, true)) if COLOR_WORDS.contains(&k) => COLOR_WORDS_EN[n as usize],
            Some((k, _)) => k,
            None => "",
        }
    }

    /// Sets an own name; switches to [`Set::Custom`] (the other names are taken over from the current set).
    pub fn set_custom(&mut self, n: u8, text: &str, tr: impl Fn(&str) -> String) {
        if !(1..=5).contains(&n) {
            return;
        }
        if self.set != Set::Custom {
            let before = self.clone();
            for i in 1..=5u8 {
                self.custom[i as usize - 1] = match before.set {
                    Set::Colors => String::new(),
                    _ => normalize(&before.name(i, &tr)),
                };
            }
            self.set = Set::Custom;
        }
        self.custom[n as usize - 1] = normalize(text);
    }

    /// Label number of an own name of this set (case-insensitive), `None` when the text is none of them.
    pub fn own(&self, text: &str) -> Option<u8> {
        match self.set {
            Set::Custom => (1..=5u8).find(|&n| same(&self.custom[n as usize - 1], text)),
            _ => None,
        }
    }

    /// Label number of a text from an XMP file or catalog: own names, then the colour words (German/English), the
    /// workflow names (German/English) and the known Lightroom sets ([`crate::label::from_lightroom`]); unknown
    /// text → `None` (never a wrong colour). Empty text → `Some(0)`.
    pub fn from_text(&self, text: &str) -> Option<u8> {
        self.known_name(text).or_else(|| crate::label::from_lightroom(text))
    }

    /// Label number of a Lightroom catalog label: own names, then the known Lightroom sets only. The workflow
    /// names of graineo are not guessed here: in a catalog "Prüfen" may belong to any custom set (kept as text).
    pub fn from_catalog(&self, text: &str) -> Option<u8> {
        self.own(text).or_else(|| crate::label::from_lightroom(text))
    }

    /// Label number of an own name, a colour word or a workflow name (German/English), case-insensitive.
    pub fn known_name(&self, text: &str) -> Option<u8> {
        self.own(text).or_else(|| {
            (1..=5usize)
                .find(|&i| [COLOR_WORDS[i], COLOR_WORDS_EN[i], WORKFLOW_WORDS[i], WORKFLOW_WORDS_EN[i]].iter().any(|w| same(w, text)))
                .map(|i| i as u8)
                .or_else(|| (1..=5u8).find(|&n| same(&self.words.workflow_shown[n as usize - 1], text)))
                .or_else(|| self.words.workflow_any.iter().find(|(_, w)| same(w, text)).map(|(n, _)| *n))
        })
    }

    /// Reads the names stored in a library (missing keys = colours).
    pub fn load(conn: &Connection) -> LabelNames {
        let get = |k: &str| conn.query_row("SELECT value FROM info WHERE name=?1", [k], |r| r.get::<_, String>(0)).optional().ok().flatten();
        let mut out = LabelNames { set: get(KEY_SET).map(|s| Set::from_key(&s)).unwrap_or_default(), ..Default::default() };
        for n in 1..=5u8 {
            out.custom[n as usize - 1] = normalize(&get(&name_key(n)).unwrap_or_default());
        }
        out
    }

    /// Writes the names into a library. The set is stored only when it is not "colours"; own names are kept while
    /// another set is chosen (switching back brings them again), empty ones are not stored.
    pub fn store(&self, conn: &Connection) -> rusqlite::Result<()> {
        conn.execute("DELETE FROM info WHERE name=?1 OR name LIKE 'label\\_name\\_%' ESCAPE '\\'", [KEY_SET])?;
        if self.set != Set::Colors {
            conn.execute("INSERT INTO info(name,value) VALUES(?1,?2)", [KEY_SET, self.set.key()])?;
        }
        for n in 1..=5u8 {
            let v = normalize(&self.custom[n as usize - 1]);
            if !v.is_empty() {
                conn.execute("INSERT INTO info(name,value) VALUES(?1,?2)", [name_key(n), v])?;
            }
        }
        Ok(())
    }
}

static ACTIVE: RwLock<Option<LabelNames>> = RwLock::new(None);

static WORDS: RwLock<Option<Words>> = RwLock::new(None);

/// Hands over the built-in words in the interface language (the app calls it when the language changes).
pub fn set_words(words: Words) {
    if let Ok(mut g) = WORDS.write() {
        *g = Some(words);
    }
}

/// The names of the open library (loaded once from [`crate::db_path`], read-only; no library → colours).
pub fn active() -> LabelNames {
    let mut n = stored();
    n.words = WORDS.read().ok().and_then(|g| g.clone()).unwrap_or_default();
    n
}

fn stored() -> LabelNames {
    if let Some(n) = ACTIVE.read().ok().and_then(|g| g.clone()) {
        return n;
    }
    let loaded = load_from_file(&crate::db_path());
    if let Ok(mut g) = ACTIVE.write() {
        g.get_or_insert(loaded).clone()
    } else {
        loaded
    }
}

fn load_from_file(path: &std::path::Path) -> LabelNames {
    if !path.exists() {
        return LabelNames::default();
    }
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map(|c| LabelNames::load(&c))
        .unwrap_or_default()
}

/// Makes `names` the active names (without storing them; tests and the screenshot helper).
pub fn set_active(names: LabelNames) {
    if let Ok(mut g) = ACTIVE.write() {
        *g = Some(names);
    }
}

/// Stores `names` in the library and makes them active.
pub fn save(conn: &Connection, names: &LabelNames) -> rusqlite::Result<()> {
    names.store(conn)?;
    set_active(names.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en(k: &str) -> String {
        match k {
            "Rot" => "Red",
            "Gelb" => "Yellow",
            "Grün" => "Green",
            "Blau" => "Blue",
            "Lila" => "Purple",
            "Auswahl" => "Select",
            "Zweite Wahl" => "Second",
            "Freigegeben" => "Approved",
            "Prüfen" => "Review",
            "Zu erledigen" => "To Do",
            o => o,
        }
        .to_string()
    }
    fn de(k: &str) -> String {
        k.to_string()
    }

    fn custom(names: [&str; 5]) -> LabelNames {
        LabelNames { set: Set::Custom, custom: names.map(normalize), ..Default::default() }
    }

    #[test]
    fn names_per_set_and_language() {
        let cases: [(LabelNames, u8, &str, &str, &str); 8] = [
            (LabelNames::default(), 1, "Rot", "Red", "Red"),
            (LabelNames::default(), 5, "Lila", "Purple", "Purple"),
            (LabelNames { set: Set::Workflow, ..Default::default() }, 1, "Auswahl", "Select", "Auswahl"),
            (LabelNames { set: Set::Workflow, ..Default::default() }, 5, "Zu erledigen", "To Do", "Zu erledigen"),
            (custom(["Kunde", "", "", "", ""]), 1, "Kunde", "Kunde", "Kunde"),
            // empty own name = colour word, translated
            (custom(["Kunde", "", "", "", ""]), 2, "Gelb", "Yellow", "Yellow"),
            (custom(["", "", "", "", "  Druck  "]), 5, "Druck", "Druck", "Druck"),
            (LabelNames::default(), 0, "", "", ""),
        ];
        for (names, n, d, e, x) in cases {
            assert_eq!(names.name(n, de), d, "{names:?} {n}");
            assert_eq!(names.name(n, en), e, "{names:?} {n}");
            assert_eq!(names.xmp_text(n), x, "{names:?} {n}");
        }
    }

    #[test]
    fn normalize_trims_and_cuts() {
        for (input, out) in [("  a  ", "a"), ("", ""), ("   ", ""), ("a\tb\n", "a b"), ("x".repeat(30).as_str(), "x".repeat(24).as_str()), ("ä".repeat(25).as_str(), "ä".repeat(24).as_str()), ("abcdefghijklmnopqrstuvw yz", "abcdefghijklmnopqrstuvw")] {
            assert_eq!(normalize(input), out, "{input:?}");
        }
    }

    #[test]
    fn typing_switches_to_custom() {
        let mut n = LabelNames { set: Set::Workflow, ..Default::default() };
        n.set_custom(2, " Kunde B ", en);
        assert_eq!(n.set, Set::Custom);
        assert_eq!(n.custom, ["Select", "Kunde B", "Approved", "Review", "To Do"].map(String::from));
        let mut c = LabelNames::default();
        c.set_custom(1, "Top", de);
        assert_eq!(c.custom, ["Top", "", "", "", ""].map(String::from));
        assert_eq!(c.name(3, de), "Grün");
    }

    #[test]
    fn reading_text() {
        let own = custom(["Kunde", "Druck", "", "", "Archiv"]);
        let cases: [(&LabelNames, &str, Option<u8>); 14] = [
            (&own, "Kunde", Some(1)),
            (&own, " kunde ", Some(1)),
            (&own, "Archiv", Some(5)),
            (&own, "Rot", Some(1)),
            (&own, "Blue", Some(4)),
            (&own, "Freigegeben", Some(3)),
            (&own, "To Do", Some(5)),
            (&own, "Prüfen", Some(4)),
            (&own, "Irgendwas", None),
            (&own, "", Some(0)),
            (&LabelNames::default(), "Kunde", None),
            (&LabelNames::default(), "Grün", Some(3)),
            // the known Lightroom sets stay as before
            (&LabelNames::default(), "Good to Use", Some(3)),
            (&LabelNames::default(), "Zweite Wahl", Some(2)),
        ];
        for (names, text, want) in cases {
            assert_eq!(names.from_text(text), want, "{text:?}");
        }
        assert_eq!(own.from_catalog("Kunde"), Some(1));
        assert_eq!(own.from_catalog("Prüfen"), None, "catalog: unknown set stays text");
        assert_eq!(own.from_catalog("Good to Use"), Some(3));
        // an own name wins over a colour word it reuses
        assert_eq!(custom(["", "", "", "Rot", ""]).from_text("Rot"), Some(4));
    }

    #[test]
    fn xmp_round_trip() {
        for names in [LabelNames::default(), LabelNames { set: Set::Workflow, ..Default::default() }, custom(["Kunde", "", "Fertig", "", "Archiv"])] {
            for n in 1..=5u8 {
                assert_eq!(names.from_text(names.xmp_text(n)), Some(n), "{names:?} {n}");
            }
        }
    }

    #[test]
    fn workflow_xmp_in_interface_language() {
        let words = Words {
            workflow_shown: ["Sélection", "Second choix", "Approuvé", "À vérifier", "À faire"].map(String::from),
            workflow_any: vec![(1, "Sélection".into()), (1, "選択".into()), (4, "À vérifier".into()), (5, "Pendiente".into())],
        };
        let wf = LabelNames { set: Set::Workflow, words: words.clone(), ..Default::default() };
        assert_eq!(wf.xmp_text(1), "Sélection");
        assert_eq!(wf.xmp_text(4), "À vérifier");
        for n in 1..=5u8 {
            assert_eq!(wf.from_text(wf.xmp_text(n)), Some(n), "{n}");
        }
        // every language is read, whatever the set; German and English without the app
        let colours = LabelNames { words, ..Default::default() };
        for (t, want) in [("選択", Some(1)), ("Pendiente", Some(5)), ("Auswahl", Some(1)), ("Review", Some(4)), ("Unbekannt", None)] {
            assert_eq!(colours.from_text(t), want, "{t}");
        }
        assert_eq!(colours.xmp_text(1), "Red", "colours: the English words of Lightroom's and Bridge's default set");
        assert_eq!(colours.xmp_text(3), "Green");
        // the German words of 1.9.1 and earlier are still read
        assert_eq!(colours.from_text("Lila"), Some(5));
        assert_eq!(LabelNames { set: Set::Workflow, ..Default::default() }.xmp_text(1), "Auswahl", "no words handed over");
    }

    #[test]
    fn store_and_load() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE info(name TEXT PRIMARY KEY, value TEXT)").unwrap();
        assert_eq!(LabelNames::load(&c), LabelNames::default());
        let kept = LabelNames { set: Set::Workflow, custom: custom(["Kunde", "", "", "", ""]).custom, ..Default::default() };
        for names in [custom(["Kunde", "", "Fertig", "", "Archiv"]), kept, LabelNames { set: Set::Workflow, ..Default::default() }, LabelNames::default()] {
            names.store(&c).unwrap();
            assert_eq!(LabelNames::load(&c), names);
        }
        let left: i64 = c.query_row("SELECT count(*) FROM info", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "colours store nothing");
    }
}
