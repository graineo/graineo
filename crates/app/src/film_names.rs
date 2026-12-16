//! Display names of film stocks in the look lists: the profile names read like data sheet titles ("Ilford Delta 100
//! Professional Black and White Negative Film, ID-11"); the list shows "Delta 100" under a quiet maker line instead.
//! Only the presentation is shortened. Stored names and IDs stay as they are, the full name is the tooltip.

/// Makers: (word at the start of a name, maker shown in the list, word is dropped from the name).
const MAKERS: &[(&str, &str, bool)] = &[
    ("kodak", "Kodak", true),
    ("ilford", "Ilford", true),
    ("fujifilm", "Fujifilm", true),
    ("fuji", "Fujifilm", true),
    ("agfapan", "Agfa", true),
    ("agfa", "Agfa", true),
    ("cinestill", "Cinestill", true),
    ("lomography", "Lomography", true),
    ("kentmere", "Kentmere", false),
    ("fomapan", "Foma", false),
    ("rollei", "Rollei", true),
    ("adox", "Adox", true),
    ("orwo", "Orwo", true),
    ("harman", "Harman", true),
];

/// Phrases of the data sheet title that tell nothing in a list of films (matched on whole words, any case).
const FILLER: &[&[&str]] = &[&["black", "and", "white"], &["negative", "film"], &["orthochromatic", "film"], &["professional"]];

/// A film name as the list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilmName {
    /// the maker, when the name starts with a known one
    pub maker: Option<&'static str>,
    /// the name without maker and filler words
    pub short: String,
}

impl FilmName {
    /// The name without filler words but with the maker (for tiles, which have no maker line above).
    pub fn with_maker(&self) -> String {
        match self.maker {
            Some(m) => format!("{m} {}", self.short),
            None => self.short.clone(),
        }
    }
}

/// The title without the developer after the first comma and without code-like brackets ("(TMX)", "(TX 400)").
/// Brackets with words ("(Push 1)") stay.
fn without_codes(name: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    let mut bracket = String::new();
    for c in name.chars() {
        match c {
            '(' if depth == 0 => {
                depth = 1;
                bracket.clear();
            }
            ')' if depth == 1 => {
                depth = 0;
                let code = !bracket.is_empty() && bracket.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ') && bracket.len() <= 8;
                if !code {
                    out.push('(');
                    out.push_str(&bracket);
                    out.push(')');
                }
            }
            _ if depth > 0 => bracket.push(c),
            ',' => break,
            _ => out.push(c),
        }
    }
    out
}

fn shorten(name: &str) -> FilmName {
    let cleaned = without_codes(name);
    let mut words: Vec<&str> = cleaned.split_whitespace().collect();
    let mut maker = None;
    if let Some(first) = words.first().map(|w| w.to_lowercase()) {
        if let Some((_, shown, drop)) = MAKERS.iter().find(|(key, ..)| *key == first) {
            maker = Some(*shown);
            if *drop {
                words.remove(0);
            }
        }
    }
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    'words: while i < words.len() {
        for phrase in FILLER {
            if lower.len() >= i + phrase.len() && lower[i..i + phrase.len()].iter().zip(phrase.iter()).all(|(a, b)| a == b) {
                i += phrase.len();
                continue 'words;
            }
        }
        // "Reversal Film" is "Reversal": it tells "Tri-X Reversal 7266" from the negative "Tri-X 400"
        if lower[i] == "reversal" {
            out.push(words[i]);
            i += if lower.get(i + 1).is_some_and(|w| w == "film") { 2 } else { 1 };
            continue;
        }
        out.push(words[i]);
        i += 1;
    }
    // a "Film" at the end tells nothing either ("Kodak Print Film 2302" keeps it: it is not last)
    if out.len() > 1 && out.last().is_some_and(|w| w.eq_ignore_ascii_case("film")) {
        out.pop();
    }
    let short = out.join(" ");
    if short.is_empty() {
        FilmName { maker: None, short: name.to_string() }
    } else {
        FilmName { maker, short }
    }
}

/// Natural order of film names: letters case-blind, numbers by value ("Delta 400" before "Delta 3200", "T-MAX 400"
/// before "T-MAX P3200"), so the films of one family stand together in the order of their speed.
pub(crate) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn chunks(s: &str) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        let (mut text, mut digits) = (String::new(), String::new());
        for c in s.chars() {
            if c.is_ascii_digit() {
                digits.push(c);
            } else {
                if !digits.is_empty() {
                    out.push((std::mem::take(&mut text).to_lowercase(), digits.parse().unwrap_or(u64::MAX)));
                    digits.clear();
                }
                text.push(c);
            }
        }
        out.push((text.to_lowercase(), digits.parse().unwrap_or(0)));
        out
    }
    chunks(a).cmp(&chunks(b))
}

/// The display names of a list of film names.
pub(crate) fn display_names<S: AsRef<str>>(names: &[S]) -> Vec<FilmName> {
    names.iter().map(|n| shorten(n.as_ref())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str) -> (Option<&'static str>, String) {
        let n = &display_names(&[name])[0];
        (n.maker, n.short.clone())
    }

    #[test]
    fn data_sheet_titles_become_film_names() {
        assert_eq!(one("Ilford Delta 100 Professional Black and White Negative Film, ID-11"), (Some("Ilford"), "Delta 100".into()));
        assert_eq!(one("Ilford Delta 3200 Professional Black and White Negative Film, ILFOTEC DD-X"), (Some("Ilford"), "Delta 3200".into()));
        assert_eq!(one("Kodak T-MAX 100 Professional Negative Film (TMX), T-MAX developer"), (Some("Kodak"), "T-MAX 100".into()));
        assert_eq!(one("Kodak Tri-X 400 Negative Film (TX 400), T-MAX developer"), (Some("Kodak"), "Tri-X 400".into()));
        assert_eq!(one("Agfapan APX 100 Black and White Negative Film"), (Some("Agfa"), "APX 100".into()));
        assert_eq!(one("Fujifilm Neopan 100 Acros II Black and White Negative Film"), (Some("Fujifilm"), "Neopan 100 Acros II".into()));
        assert_eq!(one("Ilford ORTHO Plus Black and White Orthochromatic Film, ID-11"), (Some("Ilford"), "ORTHO Plus".into()));
        assert_eq!(one("Kodak Double-X Negative Film 5222"), (Some("Kodak"), "Double-X 5222".into()));
    }

    #[test]
    fn names_that_already_are_short_stay() {
        assert_eq!(one("Kodak Portra 400"), (Some("Kodak"), "Portra 400".into()));
        assert_eq!(one("Kodak Portra 800 (Push 1)"), (Some("Kodak"), "Portra 800 (Push 1)".into()));
        assert_eq!(one("Kodak Print Film 2302"), (Some("Kodak"), "Print Film 2302".into()));
        assert_eq!(one("Fujifilm Provia 100F"), (Some("Fujifilm"), "Provia 100F".into()));
        // an unknown maker is no maker; a name made only of filler words stays as it is
        assert_eq!(one("Mystery Film 200"), (None, "Mystery Film 200".into()));
        assert_eq!(one("Professional"), (None, "Professional".into()));
    }

    #[test]
    fn reversal_stays_where_it_tells_stocks_apart() {
        let n = display_names(&["Kodak Tri-X Reversal Film 7266", "Kodak Tri-X 400 Negative Film (TX 400), T-MAX developer", "Agfa Scala 200x Black and White Reversal Film"]);
        assert_eq!(n[0].short, "Tri-X Reversal 7266");
        assert_eq!(n[1].short, "Tri-X 400");
        assert_eq!(n[2].short, "Scala 200x Reversal");
    }

    #[test]
    fn films_sort_by_speed_within_a_family() {
        let mut v = vec!["Delta 3200", "Delta 400", "Delta 100", "T-MAX P3200", "T-MAX 400", "T-MAX 100"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["Delta 100", "Delta 400", "Delta 3200", "T-MAX 100", "T-MAX 400", "T-MAX P3200"]);
    }

    #[test]
    fn tiles_keep_the_maker() {
        let n = &display_names(&["Kodak T-MAX 400 Professional Negative Film (TMY), T-MAX developer"])[0];
        assert_eq!(n.with_maker(), "Kodak T-MAX 400");
    }

    #[test]
    fn every_shipped_film_gets_a_short_one_line_name() {
        for f in develop::film::films() {
            let n = &display_names(&[f.name.as_str()])[0];
            assert!(!n.short.is_empty() && n.short.chars().count() <= 24, "{} -> {}", f.name, n.short);
        }
    }
}
