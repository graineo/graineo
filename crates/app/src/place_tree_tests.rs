//! Tests of the place columns ([`super`]): the tree with its gaps, spellings, counts, flat columns, remembered values,
//! and that every selection as a search rule finds the photos of the filter.

use super::*;
use library::db::Row;
use std::collections::HashMap;

/// Photos by country, region, city, sublocation, code; `None`: no location.
fn rows(places: &[Option<[&str; 5]>]) -> Vec<Row> {
    places
        .iter()
        .enumerate()
        .map(|(i, p)| Row { image: i as i64 + 1, format: "JPG".into(), geo: p.and_then(|p| Geo::new([p[0], p[1], p[2], p[3]], p[4], true)).map(Arc::new), ..Default::default() })
        .collect()
}

fn library() -> Vec<Row> {
    rows(&[
        Some(["France", "Île-de-France", "Paris", "Montmartre", ""]), // 0
        Some(["FRANCE", "", "Paris", "", ""]),                        // 1
        Some(["", "", "", "", "FRA"]),                                // 2
        Some(["USA", "Texas", "Paris", "", ""]),                      // 3
        Some(["Germany", "Bavaria", "Munich", "", "DE"]),             // 4
        Some(["Deutschland", "Bayern", "München", "", ""]),           // 5
        Some(["Deutschland", "BAYERN ", "", "", ""]),                 // 6
        Some(["", "", "Rom", "", ""]),                                // 7
        Some(["", "", "", "Hafen", ""]),                              // 8
        None,                                                         // 9
        Some(["Schottland", "", "Oban", "", "GB"]),                   // 10
    ])
}

fn built(rows: &[Row]) -> Facets {
    let mut f = Facets::build(rows, &[], &HashMap::new());
    f.apply(rows, &(0..rows.len()).collect::<Vec<_>>());
    f
}

fn column(f: &Facets, k: usize) -> Vec<(String, usize)> {
    f.numbers[k].iter().map(|(v, n)| (f.display_name(k, *v), *n)).collect()
}

fn tree(f: &Facets) -> Vec<String> {
    f.numbers[PLACE_COL].iter().map(|(v, n)| if *v == NO_VALUE { format!("(ohne) {n}") } else { format!("{} {n}", f.place_path(*v)) }).collect()
}

#[test]
fn tree_with_gaps_and_counts() {
    let f = built(&library());
    assert_eq!(
        tree(&f),
        [
            "Deutschland 3",
            "Deutschland › Bavaria 1",
            "Deutschland › Bavaria › Munich 1",
            "Deutschland › Bayern 2",
            "Deutschland › Bayern › München 1",
            // three spellings once each (the code alone counts as "France")
            "France 3",
            "France › Île-de-France 1",
            "France › Île-de-France › Paris 1",
            "France › Île-de-France › Paris › Montmartre 1",
            "France › Paris 1",
            "Schottland 1",
            "Schottland › Oban 1",
            "USA 1",
            "USA › Texas 1",
            "USA › Texas › Paris 1",
            "Land nicht angegeben 2",
            "Land nicht angegeben › Hafen 1",
            "Land nicht angegeben › Rom 1",
            "(ohne) 1",
        ]
    );
}

/// The most frequent spelling; equally frequent: not all capitals, then in character order.
#[test]
fn shown_spelling() {
    let name = |places: &[&str]| {
        let r = rows(&places.iter().map(|c| Some([*c, "", "", "", ""])).collect::<Vec<_>>());
        let f = built(&r);
        assert_eq!(f.numbers[PLACE_COL].len(), 1);
        column(&f, 14)[0].0.clone()
    };
    assert_eq!(name(&["FRANCE", "France", "FRA"]), "France");
    assert_eq!(name(&["FRANCE", "France", "FRANCE"]), "FRANCE");
    assert_eq!(name(&["Germany", "Deutschland"]), name(&["Deutschland", "Germany"]));
    assert_eq!(name(&["Germany", "Deutschland", "Germany"]), "Germany");
}

/// Country, region and city narrow each other; "(ohne)" is the level that is not given.
#[test]
fn flat_columns() {
    let r = library();
    let mut f = built(&r);
    let all: Vec<usize> = (0..r.len()).collect();
    let pairs = |v: &[(&str, usize)]| v.iter().map(|(n, c)| (n.to_string(), *c)).collect::<Vec<_>>();
    let none = crate::tr("(ohne)");
    assert_eq!(column(&f, 14), pairs(&[("Deutschland", 3), ("France", 3), ("Schottland", 1), ("USA", 1), (none, 3)]));
    assert_eq!(column(&f, 16), pairs(&[("München", 1), ("Munich", 1), ("Oban", 1), ("Paris", 3), ("Rom", 1), (none, 4)]));
    f.choose_name(16, "Paris");
    assert_eq!(f.apply(&r, &all), [0, 1, 3]);
    assert_eq!(column(&f, 14), pairs(&[("France", 2), ("USA", 1)]));
    f.choose_name(14, "Frankreich");
    assert_eq!(f.apply(&r, &all), [0, 1]);
    assert_eq!(column(&f, 15), pairs(&[("Île-de-France", 1), (none, 1)]));
    // (a column does not narrow itself: the French photo without a city)
    assert_eq!(column(&f, 16), pairs(&[("Paris", 2), (none, 1)]));
}

/// Every single value and pairs of them: the rule finds what the filter shows. "(ohne)" and names that cannot stand
/// in a rule are refused.
#[test]
fn the_rule_finds_the_photos_of_the_filter() {
    let mut r = library();
    r.extend(rows(&[Some(["Atlantis", "A > B", "", "", ""]), Some(["Atlantis", "?", "", "", ""]), Some(["Atlantis", "", "Say \"x\"", "", ""])]));
    for (i, z) in r.iter_mut().enumerate() {
        z.image = i as i64 + 1;
    }
    let db = library::db::Db::open(std::path::Path::new(":memory:")).unwrap();
    let paths = HashMap::new();
    let find = |q: &str| -> Vec<usize> {
        // as a smart collection stores it
        let q = library::search_fields::canonical_query(q);
        let hits = library::search::evaluate(&library::search::Context { db: Some(&db), rows: &r, folder_paths: &paths }, &library::search::parse(&q));
        (0..r.len()).filter(|&i| hits[i]).collect()
    };
    let all: Vec<usize> = (0..r.len()).collect();
    let mut f = built(&r);
    let (mut checked, mut refused) = (0, 0);
    for k in [PLACE_COL, 14, 15, 16] {
        let values: Vec<u32> = f.numbers[k].iter().map(|x| x.0).collect();
        for (n, &v) in values.iter().enumerate() {
            for other in [None, values.get(n + 1).copied()] {
                f.reset();
                f.selection[k].insert(v);
                f.selection[k].extend(other);
                let shown = f.apply(&r, &all);
                match f.as_search() {
                    Ok(q) => {
                        assert_eq!(find(&q), shown, "{q}");
                        checked += 1;
                    }
                    Err(_) => {
                        assert!(f.selection[k].iter().any(|v| *v == NO_VALUE || shown.iter().any(|&i| i >= 11 && f.places.list(f.values[i][PLACE_COL]).iter().chain(&f.values[i]).any(|x| x == v))));
                        refused += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 40 && refused > 8, "{checked} {refused}");
    f.reset();
    f.choose_name(PLACE_COL, "France › Paris");
    assert_eq!(f.as_search().unwrap(), "place:=\"France > ? > Paris\"");
    f.reset();
    f.choose_name(PLACE_COL, "Schottland");
    assert_eq!(f.as_search().unwrap(), "country:=\"GB\"", "the name alone does not say which country");
}

/// A selection survives a rebuild in which the shown spelling changes; values of versions before 1.12.3 and of later
/// ones are understood or left out.
#[test]
fn remembered_values() {
    let mut r = library();
    let mut f = built(&r);
    f.choose_name(PLACE_COL, "Deutschland › Bayern");
    f.choose_name(14, "Deutschland");
    f.selection[16].insert(NO_VALUE);
    let kept = f.remember();
    let shown = super::super::remembered_columns(&kept);
    assert_eq!(shown.iter().map(|(t, v)| (*t, v.as_str())).collect::<Vec<_>>(), [("Ort", "Bayern"), ("Land", "Deutschland"), ("Stadt", crate::tr("(ohne)"))]);
    r.extend(rows(&[Some(["Germany", "BAYERN", "", "", ""]); 5]));
    let mut g = built(&r);
    g.restore(&kept);
    assert_eq!(g.apply(&r, &(0..r.len()).collect::<Vec<_>>()), [6, 11, 12, 13, 14, 15]);
    assert_eq!(g.active_columns()[0], ("Ort", "BAYERN".to_string()));
    // before 1.12.3 the column held the GPS name
    let mut f = built(&r);
    f.restore(&(vec![(PLACE_COL, "Munich, Bavaria, Germany".into()), (99, "x".into())], Vec::new()));
    assert_eq!(f.apply(&r, &(0..r.len()).collect::<Vec<_>>()), [4]);
}

/// The fingerprint follows every change of a location, so filters are never kept that no longer fit.
#[test]
fn fingerprint_follows_the_location() {
    let print = |r: &[Row]| super::super::inputs_fingerprint(r, &[], &HashMap::new());
    let r = library();
    assert_eq!(print(&r), print(&library()));
    for change in [None, Some(["FRANCE", "Île-de-France", "Paris", "Montmartre", ""]), Some(["France", "Île-de-France", "Paris", "", ""])] {
        let mut s = r.clone();
        s[0].geo = rows(&[change])[0].geo.clone();
        assert_ne!(print(&r), print(&s));
    }
}
