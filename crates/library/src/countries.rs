//! Which country is meant: ISO codes and the names of the countries in several languages, so that "Germany",
//! "Deutschland", "DE" and "DEU" count as one country ([`crate::geo`]). A name the table does not know, or one that
//! could mean two countries, proves nothing and stays a name of its own.
//!
//! Data: `data/countries.tsv`, built by `scripts/country-names-update.py` from Unicode CLDR (Unicode License V3) and
//! GeoNames (CC BY 4.0), see `crates/library/data/README.md`.

use std::collections::HashMap;
use std::sync::OnceLock;

static DATA: &str = include_str!("../data/countries.tsv");

struct Table {
    /// code → the name shown when only the code is known
    name: HashMap<&'static str, &'static str>,
    /// codes and names as [`crate::geo::key`] → code
    by_key: HashMap<String, &'static str>,
    /// the same without accents, for typed searches ("osterreich"); a form of two countries is left out
    by_folded: HashMap<String, Option<&'static str>>,
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Table { name: HashMap::new(), by_key: HashMap::new(), by_folded: HashMap::new() };
        for line in DATA.lines().filter(|l| !l.starts_with('#')) {
            let mut col = line.split('\t');
            let (Some(code), Some(alpha3), Some(names)) = (col.next(), col.next(), col.next()) else { continue };
            t.name.insert(code, names.split('|').next().unwrap_or(code));
            for n in [code, alpha3].into_iter().chain(names.split('|')).filter(|n| !n.is_empty()) {
                t.by_key.insert(crate::geo::key(n), code);
                t.by_folded.entry(crate::search::fold_text(n)).and_modify(|c| *c = c.filter(|c| *c == code)).or_insert(Some(code));
            }
        }
        t
    })
}

/// ISO 3166-1 alpha-2 code of a country given by a name or a code (two or three letters).
pub fn code_of(name: &str) -> Option<&'static str> {
    table().by_key.get(&crate::geo::key(name)).copied()
}

/// Like [`code_of`] for a text already folded ([`crate::search::fold_text`]).
pub fn code_of_folded(folded: &str) -> Option<&'static str> {
    table().by_folded.get(folded).copied().flatten()
}

/// English name of a country by its two-letter code.
pub fn name_of(code: &str) -> Option<&'static str> {
    table().name.get(code).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_names_are_one_country() {
        for n in ["Germany", "DEUTSCHLAND", " de ", "DEU", "Allemagne", "ドイツ"] {
            assert_eq!(code_of(n), Some("DE"), "{n}");
        }
        assert_eq!((code_of("USA"), code_of("Côte d'Ivoire"), code_of("Österreich")), (Some("US"), Some("CI"), Some("AT")));
        assert_eq!(name_of("FR"), Some("France"));
        // nothing is guessed: ambiguous, misspelt or unknown
        assert_eq!((code_of("Congo"), code_of("Osterreich"), code_of("Bavaria"), code_of("")), (None, None, None, None));
        assert_eq!(code_of("RU"), Some("RU"));
        assert_eq!(code_of_folded("osterreich"), Some("AT"));
    }

    /// Every GPS place names a country of the table (the English names are those of the place data).
    #[test]
    fn gps_countries_are_known() {
        for (lat, lon, code) in [(48.137, 11.575, "DE"), (48.857, 2.352, "FR"), (35.68, 139.69, "JP"), (1.29, 103.85, "SG")] {
            let p = crate::places::lookup(lat, lon).unwrap();
            assert_eq!((p.country_code.as_str(), code_of(&p.country)), (code, Some(code)));
        }
    }
}
