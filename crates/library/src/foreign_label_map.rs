//! Colour labels of other programs → graineo label (1 red, 2 yellow, 3 green, 4 blue, 5 purple, 0 none).
//!
//! A pure function ([`map`]): given the program, the label as the program stores it (`native`: an index such as
//! Capture One's "6", a name such as DxO's "Pink", or the free text of an `xmp:Label`), the user's remembered choice
//! for exactly this value and the active label names, it says what graineo does with it.
//!
//! Order of the rules (the first that answers wins):
//! 1. A mapping the user saved for (program, native value) – always, even for "no label" (0).
//! 2. Empty text or "none" → no label (0).
//! 3. An own name of the active label set (custom names) or a workflow name (German/English) → that number.
//! 4. A colour (normalized to a canonical colour, many languages, see [`canonical`]):
//!    - red, yellow, green, blue, purple → the graineo label of that colour, without asking;
//!    - orange, pink, brown, cyan → **ambiguous**: never silently mapped, the candidates are the graineo colours
//!      nearest in hue (the caller asks and remembers the answer);
//!    - gray → **unmapped** (graineo has no gray label).
//! 5. Program-specific indices: Capture One 1–7 (red, orange, yellow, green, blue, pink, purple) and Nikon 1–9 (red,
//!    orange, yellow, green, cyan, blue, purple, magenta, pink; decision of 13.12.2026) go through rule 4: red, yellow,
//!    green, blue and purple map directly, the others are asked.
//! 6. The known Lightroom label sets ("Review Status", Bridge) for Lightroom and generic XMP text.
//! 7. Anything else → **unmapped** (kept as raw text; the caller may keep it as a keyword or ignore it).
//!
//! The raw value is never lost: callers store it next to the result (`crate::foreign_store`).

use crate::label_names::LabelNames;

/// The program a label comes from (stored as [`Program::key`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Program {
    Lightroom,
    CaptureOne,
    DxO,
    Nikon,
    /// an `xmp:Label` of a sidecar whose writer is not known
    Xmp,
}

impl Program {
    pub const ALL: [Program; 5] = [Program::Lightroom, Program::CaptureOne, Program::DxO, Program::Nikon, Program::Xmp];

    /// Persistent key (tables `foreign_origin`, `foreign_label`, `foreign_label_map`).
    pub fn key(self) -> &'static str {
        match self {
            Program::Lightroom => "lightroom",
            Program::CaptureOne => "capture_one",
            Program::DxO => "dxo",
            Program::Nikon => "nikon",
            Program::Xmp => "xmp",
        }
    }

    pub fn from_key(k: &str) -> Option<Program> {
        Program::ALL.into_iter().find(|p| p.key() == k)
    }
}

/// A colour (or "none") as the programs name it, independent of language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Canonical {
    None,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Pink,
    Purple,
    Cyan,
    Brown,
    Gray,
}

impl Canonical {
    /// Persistent key (column `foreign_label.canonical`).
    pub fn key(self) -> &'static str {
        match self {
            Canonical::None => "none",
            Canonical::Red => "red",
            Canonical::Orange => "orange",
            Canonical::Yellow => "yellow",
            Canonical::Green => "green",
            Canonical::Blue => "blue",
            Canonical::Pink => "pink",
            Canonical::Purple => "purple",
            Canonical::Cyan => "cyan",
            Canonical::Brown => "brown",
            Canonical::Gray => "gray",
        }
    }

    /// What graineo does with this colour (rule 4): a direct label, the candidates to ask about, or nothing.
    fn target(self) -> Mapping {
        let direct = |label| Mapping::Mapped { label, reason: Reason::Color };
        let ask = |candidates: &[u8]| Mapping::Ambiguous { candidates: candidates.to_vec() };
        match self {
            Canonical::None => Mapping::Mapped { label: 0, reason: Reason::NoLabel },
            Canonical::Red => direct(1),
            Canonical::Yellow => direct(2),
            Canonical::Green => direct(3),
            Canonical::Blue => direct(4),
            Canonical::Purple => direct(5),
            // nearest graineo hues first (orange 30° between red 0° and yellow 50°; pink 330° between purple 280° and red)
            Canonical::Orange => ask(&[2, 1]),
            Canonical::Pink => ask(&[5, 1]),
            Canonical::Brown => ask(&[1, 2]),
            Canonical::Cyan => ask(&[4, 3]),
            Canonical::Gray => Mapping::Unmapped,
        }
    }
}

/// Why a label was mapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// the user chose it for this value before (`foreign_label_map`)
    Saved,
    /// empty or "none"
    NoLabel,
    /// an own name of the active set or a workflow name
    OwnName,
    /// one of the five colours graineo has
    Color,
    /// a name of a known Lightroom/Bridge label set
    LightroomSet,
}

/// Result of [`map`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mapping {
    /// graineo label 0–5
    Mapped { label: u8, reason: Reason },
    /// must be asked; candidates nearest first (graineo labels 1–5)
    Ambiguous { candidates: Vec<u8> },
    /// no graineo label fits
    Unmapped,
}

impl Mapping {
    /// Persistent state (column `foreign_label.state`).
    pub fn state(&self) -> &'static str {
        match self {
            Mapping::Mapped { .. } => "mapped",
            Mapping::Ambiguous { .. } => "ambiguous",
            Mapping::Unmapped => "unmapped",
        }
    }

    pub fn label(&self) -> Option<u8> {
        match self {
            Mapping::Mapped { label, .. } => Some(*label),
            _ => None,
        }
    }
}

/// Text folded for comparing: trimmed, lower case, inner whitespace collapsed to one space, the usual accents removed
/// ("Grün" → "grun", "Púrpura" → "purpura", "Różowy" → "rozowy").
pub fn normalize(text: &str) -> String {
    let folded: String = text
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ą' => 'a',
            'ç' | 'ć' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'ę' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' | 'ń' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ś' => 's',
            'ł' => 'l',
            'ź' | 'ż' => 'z',
            _ => c,
        })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Colour words (normalized, see [`normalize`]) in English, German, French, Spanish, Italian, Portuguese, Dutch,
/// Polish and Japanese.
const WORDS: &[(Canonical, &[&str])] = &[
    (Canonical::None, &["none", "keine", "ohne", "kein", "aucune", "aucun", "ninguno", "ninguna", "nessuno", "nessuna", "nenhum", "nenhuma", "geen", "brak"]),
    (Canonical::Red, &["red", "rot", "rouge", "rojo", "rosso", "vermelho", "rood", "czerwony", "赤", "レッド"]),
    (Canonical::Orange, &["orange", "naranja", "arancione", "laranja", "oranje", "pomaranczowy", "オレンジ"]),
    (Canonical::Yellow, &["yellow", "gelb", "jaune", "amarillo", "giallo", "amarelo", "geel", "zolty", "黄", "イエロー"]),
    (Canonical::Green, &["green", "grun", "gruen", "vert", "verde", "groen", "zielony", "緑", "グリーン"]),
    (Canonical::Blue, &["blue", "blau", "bleu", "azul", "blu", "blauw", "niebieski", "青", "ブルー"]),
    (Canonical::Purple, &["purple", "violet", "lila", "violett", "viola", "morado", "purpura", "roxo", "paars", "fioletowy", "紫", "パープル"]),
    (Canonical::Pink, &["pink", "rosa", "rose", "rosado", "roze", "rozowy", "magenta", "ピンク"]),
    (Canonical::Cyan, &["cyan", "turkis", "tuerkis", "turquoise", "turquesa", "turchese", "cian", "ciano"]),
    (Canonical::Brown, &["brown", "braun", "marron", "brun", "marrone", "castanho", "bruin", "brazowy"]),
    (Canonical::Gray, &["gray", "grey", "grau", "gris", "grigio", "cinza", "grijs", "szary"]),
];

/// The canonical colour of a label value of `program`, if it names one.
/// - Capture One stores an index 1–7 (red, orange, yellow, green, blue, pink, purple; 0 = none) or, in XMP, a name.
/// - Nikon stores a digit 1–9 (red, orange, yellow, green, cyan, blue, purple, magenta, pink; 0 = none); magenta
///   counts as pink (asked like it).
/// - Names in any program: the colour words of [`WORDS`].
pub fn canonical(program: Program, native: &str) -> Option<Canonical> {
    let n = normalize(native);
    if program == Program::CaptureOne {
        if let Ok(i) = n.parse::<u8>() {
            return [Canonical::None, Canonical::Red, Canonical::Orange, Canonical::Yellow, Canonical::Green, Canonical::Blue, Canonical::Pink, Canonical::Purple].get(i as usize).copied();
        }
    }
    if program == Program::Nikon {
        if let Ok(i) = n.parse::<u8>() {
            use Canonical::*;
            return [None, Red, Orange, Yellow, Green, Cyan, Blue, Purple, Pink, Pink].get(i as usize).copied();
        }
    }
    WORDS.iter().find(|(_, words)| words.contains(&n.as_str())).map(|(c, _)| *c)
}

/// What graineo does with the label `native` of `program` (rules in the module head). `saved`: the user's remembered
/// choice for (program, native) from `foreign_label_map`; `names`: the active label names.
pub fn map(program: Program, native: &str, saved: Option<u8>, names: &LabelNames) -> Mapping {
    if let Some(t) = saved.filter(|t| *t <= 5) {
        return Mapping::Mapped { label: t, reason: Reason::Saved };
    }
    let n = normalize(native);
    if n.is_empty() {
        return Mapping::Mapped { label: 0, reason: Reason::NoLabel };
    }
    if program == Program::Nikon && n.parse::<u8>().is_ok() {
        return canonical(program, native).map(Canonical::target).unwrap_or(Mapping::Unmapped);
    }
    // own names before colour words: a custom set may call its label 2 "Orange" on purpose; then the colours; then
    // the workflow names (graineo's own colour words are colours here)
    let spaced = native.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(l) = names.own(&spaced).filter(|l| (1..=5).contains(l)) {
        return Mapping::Mapped { label: l, reason: Reason::OwnName };
    }
    if let Some(c) = canonical(program, native) {
        return c.target();
    }
    if let Some(l) = names.known_name(&spaced).filter(|l| (1..=5).contains(l)) {
        return Mapping::Mapped { label: l, reason: Reason::OwnName };
    }
    if matches!(program, Program::Lightroom | Program::Xmp) {
        if let Some(l) = crate::label::from_lightroom(native) {
            return Mapping::Mapped { label: l, reason: Reason::LightroomSet };
        }
    }
    Mapping::Unmapped
}

/// The key under which a user's choice for `native` is remembered (normalized, so "Pink" and " pink " are one choice).
pub fn saved_key(native: &str) -> String {
    normalize(native)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::label_names::{LabelNames, Set};

    fn colors() -> LabelNames {
        LabelNames::default()
    }

    fn m(label: u8, reason: Reason) -> Mapping {
        Mapping::Mapped { label, reason }
    }

    fn ask(c: &[u8]) -> Mapping {
        Mapping::Ambiguous { candidates: c.to_vec() }
    }

    #[test]
    fn colour_words_in_all_programs() {
        let n = colors();
        let table: &[(&str, Mapping)] = &[
            ("Red", m(1, Reason::Color)),
            ("Rouge", m(1, Reason::Color)),
            ("rojo", m(1, Reason::Color)),
            ("Rosso", m(1, Reason::Color)),
            ("Vermelho", m(1, Reason::Color)),
            ("Czerwony", m(1, Reason::Color)),
            ("Jaune", m(2, Reason::Color)),
            ("Amarillo", m(2, Reason::Color)),
            ("Vert", m(3, Reason::Color)),
            ("Verde", m(3, Reason::Color)),
            ("Bleu", m(4, Reason::Color)),
            ("Azul", m(4, Reason::Color)),
            ("Violet", m(5, Reason::Color)),
            ("Morado", m(5, Reason::Color)),
            ("Púrpura", m(5, Reason::Color)),
            ("Orange", ask(&[2, 1])),
            ("Naranja", ask(&[2, 1])),
            ("Pink", ask(&[5, 1])),
            ("Rose", ask(&[5, 1])),
            ("Różowy", ask(&[5, 1])),
            ("Magenta", ask(&[5, 1])),
            ("Braun", ask(&[1, 2])),
            ("Türkis", ask(&[4, 3])),
            ("Cyan", ask(&[4, 3])),
            ("Grau", Mapping::Unmapped),
            ("Grey", Mapping::Unmapped),
            ("", m(0, Reason::NoLabel)),
            ("   ", m(0, Reason::NoLabel)),
            ("None", m(0, Reason::NoLabel)),
            ("aucune", m(0, Reason::NoLabel)),
            ("Gewinner", Mapping::Unmapped),
        ];
        for p in Program::ALL {
            for (text, want) in table {
                assert_eq!(map(p, text, None, &n), *want, "{p:?} {text:?}");
            }
        }
    }

    #[test]
    fn german_colour_words() {
        let n = colors();
        for (t, l) in [("Rot", 1), ("gelb", 2), ("GRÜN", 3), ("Blau", 4), ("lila", 5), ("Violett", 5)] {
            assert_eq!(map(Program::Xmp, t, None, &n).label(), Some(l), "{t}");
        }
    }

    #[test]
    fn case_spaces_and_accents() {
        let n = colors();
        for t in ["RED", " red ", "rEd", "Red\t", "Grün", "grun", "GRUEN", "Amarelo", "Pomarańczowy", "  Pink  "] {
            assert_ne!(map(Program::DxO, t, None, &n), Mapping::Unmapped, "{t:?}");
        }
        assert_eq!(normalize("  Zweite   Wahl "), "zweite wahl");
        assert_eq!(map(Program::Xmp, "  Zweite   Wahl ", None, &n), m(2, Reason::OwnName));
        assert_eq!(map(Program::Xmp, "Zweite Wahl", None, &n), m(2, Reason::OwnName));
    }

    #[test]
    fn capture_one_indices() {
        let n = colors();
        let want = [m(0, Reason::NoLabel), m(1, Reason::Color), ask(&[2, 1]), m(2, Reason::Color), m(3, Reason::Color), m(4, Reason::Color), ask(&[5, 1]), m(5, Reason::Color)];
        for (i, w) in want.iter().enumerate() {
            assert_eq!(map(Program::CaptureOne, &i.to_string(), None, &n), *w, "index {i}");
        }
        assert_eq!(map(Program::CaptureOne, "8", None, &n), Mapping::Unmapped);
        assert_eq!(map(Program::CaptureOne, " 6 ", None, &n), ask(&[5, 1]));
        // digits mean nothing for DxO or generic XMP
        assert_eq!(map(Program::DxO, "6", None, &n), Mapping::Unmapped);
        assert_eq!(map(Program::Xmp, "1", None, &n), Mapping::Unmapped);
    }

    #[test]
    fn nikon_digits() {
        let n = colors();
        assert_eq!(map(Program::Nikon, "0", None, &n), m(0, Reason::NoLabel));
        // 1 red, 2 orange, 3 yellow, 4 green, 5 cyan, 6 blue, 7 purple, 8 magenta, 9 pink
        let want = [m(1, Reason::Color), ask(&[2, 1]), m(2, Reason::Color), m(3, Reason::Color), ask(&[4, 3]), m(4, Reason::Color), m(5, Reason::Color), ask(&[5, 1]), ask(&[5, 1])];
        for (i, w) in want.iter().enumerate() {
            assert_eq!(map(Program::Nikon, &(i + 1).to_string(), None, &n), *w, "digit {}", i + 1);
        }
        assert_eq!(map(Program::Nikon, "10", None, &n), Mapping::Unmapped);
        assert_eq!(map(Program::Nikon, "Red", None, &n), m(1, Reason::Color));
    }

    #[test]
    fn saved_choice_comes_first() {
        let n = colors();
        assert_eq!(map(Program::CaptureOne, "6", Some(1), &n), m(1, Reason::Saved));
        assert_eq!(map(Program::DxO, "Pink", Some(0), &n), m(0, Reason::Saved));
        // even over a direct colour (the user may want red as yellow)
        assert_eq!(map(Program::DxO, "Red", Some(2), &n), m(2, Reason::Saved));
        // an invalid stored target is ignored
        assert_eq!(map(Program::DxO, "Pink", Some(9), &n), ask(&[5, 1]));
        assert_eq!(saved_key(" PINK "), saved_key("pink"));
    }

    #[test]
    fn workflow_and_lightroom_sets() {
        let n = colors();
        for (t, l) in [("Select", 1), ("Second", 2), ("Approved", 3), ("Review", 4), ("To Do", 5), ("Auswahl", 1), ("Zu erledigen", 5)] {
            assert_eq!(map(Program::CaptureOne, t, None, &n), m(l, Reason::OwnName), "{t}");
        }
        for (t, l) in [("To Delete", 1), ("Good to Use", 3), ("Retouching Needed", 4)] {
            assert_eq!(map(Program::Lightroom, t, None, &n), m(l, Reason::LightroomSet), "{t}");
            assert_eq!(map(Program::Xmp, t, None, &n), m(l, Reason::LightroomSet), "{t}");
            // a Lightroom set name means nothing in Capture One
            assert_eq!(map(Program::CaptureOne, t, None, &n), Mapping::Unmapped, "{t}");
        }
    }

    #[test]
    fn custom_names_win_over_colour_words() {
        let mut n = colors();
        n.set = Set::Custom;
        n.custom = ["Kunde".into(), "Orange".into(), String::new(), String::new(), String::new()];
        assert_eq!(map(Program::DxO, "orange", None, &n), m(2, Reason::OwnName));
        assert_eq!(map(Program::Xmp, "kunde", None, &n), m(1, Reason::OwnName));
        assert_eq!(map(Program::DxO, "Pink", None, &n), ask(&[5, 1]));
    }

    #[test]
    fn program_keys_round_trip() {
        for p in Program::ALL {
            assert_eq!(Program::from_key(p.key()), Some(p));
        }
        assert_eq!(Program::from_key("photoshop"), None);
    }
}
