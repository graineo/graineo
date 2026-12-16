//! Normalizing foreign color labels to a program-independent key ([`ForeignLabel::canonical`]).
//!
//! This only names what the foreign value *is*; which graineo label it becomes is decided by the label mapping in
//! the library. Keys: the color words of [`COLORS`], `label-<n>` for numbered labels whose color is not known,
//! `text:<lowercased text>` for free names (e.g. Lightroom's "To Do" or a renamed label).

use crate::{ForeignLabel, Program};

/// Color keys a foreign label can normalize to.
pub const COLORS: [&str; 10] = ["red", "orange", "yellow", "green", "blue", "pink", "purple", "cyan", "brown", "gray"];

/// Capture One color index (`ZCOLOR_TAG_INDEX`, also used by DxO's seven names): 0 none, 1 red, 2 orange, 3 yellow,
/// 4 green, 5 blue, 6 pink, 7 purple.
pub const CAPTURE_ONE_INDEX: [&str; 8] = ["", "red", "orange", "yellow", "green", "blue", "pink", "purple"];

/// Color word for a label text in several languages (case and accents ignored), `None` if it is not a color name.
pub fn color_of_text(text: &str) -> Option<&'static str> {
    let t = fold(text);
    let color = match t.as_str() {
        "red" | "rot" | "rouge" | "rojo" | "rosso" | "vermelho" | "rood" | "czerwony" | "赤" | "レッド" => "red",
        "orange" | "naranja" | "arancione" | "laranja" | "oranje" | "pomaranczowy" => "orange",
        "yellow" | "gelb" | "jaune" | "amarillo" | "giallo" | "amarelo" | "geel" | "zolty" => "yellow",
        "green" | "grun" | "gruen" | "vert" | "verde" | "groen" | "zielony" => "green",
        "blue" | "blau" | "bleu" | "azul" | "blu" | "blauw" | "niebieski" => "blue",
        "pink" | "rosa" | "rose" | "rosado" | "roze" | "rozowy" | "magenta" => "pink",
        "purple" | "violet" | "lila" | "violett" | "viola" | "morado" | "purpura" | "paars" | "fioletowy" => "purple",
        "cyan" | "turkis" | "tuerkis" | "turquoise" => "cyan",
        "brown" | "braun" | "marron" => "brown",
        "gray" | "grey" | "grau" | "gris" | "grigio" => "gray",
        _ => return None,
    };
    Some(color)
}

/// Lowercase, trimmed, common Latin accents removed.
fn fold(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'ä' | 'á' | 'à' | 'â' | 'ã' => 'a',
            'ö' | 'ó' | 'ò' | 'ô' | 'õ' => 'o',
            'ü' | 'ú' | 'ù' | 'û' => 'u',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ç' => 'c',
            'ñ' => 'n',
            'ż' | 'ź' => 'z',
            'ł' => 'l',
            'ń' => 'n',
            'ś' => 's',
            'ę' => 'e',
            'ą' => 'a',
            other => other,
        })
        .collect()
}

/// Label from a text value (`xmp:Label`, DxO `ColorLabel`). Empty text = no label.
pub fn from_text(program: Program, text: &str) -> Option<ForeignLabel> {
    let native = text.trim();
    if native.is_empty() {
        return None;
    }
    let canonical = match color_of_text(native) {
        Some(c) => c.to_string(),
        None => format!("text:{}", fold(native)),
    };
    Some(ForeignLabel { program, native: native.to_string(), canonical, name: None })
}

/// Label from a Capture One color index; 0 and unknown indices give `None`.
pub fn from_capture_one_index(index: i64) -> Option<ForeignLabel> {
    let color = *CAPTURE_ONE_INDEX.get(usize::try_from(index).ok()?)?;
    (!color.is_empty()).then(|| ForeignLabel { program: Program::CaptureOne, native: index.to_string(), canonical: color.to_string(), name: None })
}

/// Default names of Nikon NX Studio labels 1–9 (index 0 = label 1). Taken from the program's language file; the
/// assignment number ↔ color is confirmed only indirectly (order and color of the filter icons). No gray.
pub const NIKON_NAMES: [&str; 9] = ["red", "orange", "yellow", "green", "cyan", "blue", "purple", "magenta", "pink"];

/// Label from a Nikon label number. The canonical key stays `label-<n>` (users can rename labels, the file stores the
/// number); the default color name is given as `name`. 0 and numbers above 9 = no label.
pub fn from_nikon_number(n: u32) -> Option<ForeignLabel> {
    let name = NIKON_NAMES.get((n as usize).checked_sub(1)?)?;
    Some(ForeignLabel { program: Program::Nikon, native: n.to_string(), canonical: format!("label-{n}"), name: Some(name.to_string()) })
}

/// Nikon label number of an English default color name (`"Cyan"` → 5), as other programs may write it.
pub fn nikon_number_of_name(text: &str) -> Option<u32> {
    let t = text.trim().to_lowercase();
    NIKON_NAMES.iter().position(|n| *n == t).map(|i| i as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_names_in_languages() {
        assert_eq!(color_of_text("Rosa"), Some("pink"));
        assert_eq!(color_of_text(" GRÜN "), Some("green"));
        assert_eq!(color_of_text("Violett"), Some("purple"));
        assert_eq!(color_of_text("To Do"), None);
        assert_eq!(from_text(Program::Xmp, "To Do").unwrap().canonical, "text:to do");
        assert_eq!(from_text(Program::Xmp, "  "), None);
    }

    #[test]
    fn capture_one_indices() {
        assert_eq!(from_capture_one_index(0), None);
        assert_eq!(from_capture_one_index(8), None);
        assert_eq!(from_capture_one_index(-1), None);
        let names: Vec<_> = (1..=7).map(|i| from_capture_one_index(i).unwrap().canonical).collect();
        assert_eq!(names, ["red", "orange", "yellow", "green", "blue", "pink", "purple"]);
    }

    #[test]
    fn nikon_numbers_never_guess_a_color() {
        assert_eq!(from_nikon_number(0), None);
        let l = from_nikon_number(7).unwrap();
        assert_eq!((l.native.as_str(), l.canonical.as_str(), l.name.as_deref()), ("7", "label-7", Some("purple")));
        assert_eq!(from_nikon_number(5).unwrap().name.as_deref(), Some("cyan"));
        assert_eq!(from_nikon_number(10), None);
        assert_eq!(nikon_number_of_name("Magenta"), Some(8));
    }
}
