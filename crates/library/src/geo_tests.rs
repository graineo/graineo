//! Tests of [`crate::geo`]: where a location comes from, what counts as the same place, and the search over it.

use super::*;
use crate::db::Db;
use crate::meta_fields::FieldId as F;

/// A library with a photo per entry: fields of the file, GPS (city, region, country, code).
fn library(photos: &[(&[(F, &str)], Option<[&str; 4]>)]) -> Db {
    let db = Db::open(std::path::Path::new(":memory:")).unwrap();
    db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, '');").unwrap();
    for (i, (fields, gps)) in photos.iter().enumerate() {
        let id = i as i64 + 1;
        db.conn.execute("INSERT INTO file(id, folder, name, format, text_read) VALUES(?1, 1, ?2, 'JPG', 1)", rusqlite::params![id, format!("{id:02}.jpg")]).unwrap();
        db.conn.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [id]).unwrap();
        for (f, v) in *fields {
            db.conn.execute("INSERT INTO file_text(file, key, value) VALUES(?1, ?2, ?3)", rusqlite::params![id, def(*f).key, v]).unwrap();
        }
        if let Some([city, region, country, code]) = gps {
            db.conn
                .execute("INSERT INTO place(file, city, region, country, country_code, name) VALUES(?1, ?2, ?3, ?4, ?5, ?2 || ', ' || ?3 || ', ' || ?4)", rusqlite::params![id, city, region, country, code])
                .unwrap();
        }
    }
    db
}

fn shown(db: &Db) -> Vec<Option<[Option<String>; 4]>> {
    db.rows().unwrap().iter().map(|z| z.geo.as_ref().map(|g| g.parts.clone().map(|p| p.map(|p| p.text)))).collect()
}

fn found(db: &Db, query: &str) -> Vec<i64> {
    let rows = db.rows().unwrap();
    let paths = HashMap::new();
    let hits = crate::search::evaluate(&crate::search::Context { db: Some(db), rows: &rows, folder_paths: &paths }, &crate::search::parse(query));
    rows.iter().zip(hits).filter(|(_, h)| *h).map(|(z, _)| z.image).collect()
}

const PARIS: [&str; 4] = ["Paris", "Île-de-France", "France", "FR"];

/// Any entered field switches the GPS place off as a whole; without one the GPS place counts.
#[test]
fn entered_fields_and_gps_are_never_mixed() {
    let db = library(&[
        (&[(F::City, "Rom")], Some(PARIS)),
        (&[], Some(PARIS)),
        (&[(F::CountryCode, "DEU")], Some(PARIS)),
        (&[(F::City, "  ")], Some(PARIS)),
        (&[], None),
        (&[(F::Sublocation, "Hafen"), (F::Title, "x")], None),
        (&[(F::Title, "x")], None),
    ]);
    let s = |t: &str| Some(t.to_string());
    let paris = Some([s("France"), s("Île-de-France"), s("Paris"), None]);
    assert_eq!(shown(&db), [Some([None, None, s("Rom"), None]), paris.clone(), Some([s("Germany"), None, None, None]), paris, None, Some([None, None, None, s("Hafen")]), None]);
}

/// Set, emptied and taken back in graineo: the next look at the rows sees it, the file's value stays hidden.
#[test]
fn own_values_go_before_the_file() {
    let db = library(&[(&[(F::City, "Rom"), (F::Country, "Italien")], Some(PARIS))]);
    let s = |t: &str| Some(t.to_string());
    let before = crate::text_fields::set(&db.conn, &[1], F::City, Some("Pisa")).unwrap();
    assert_eq!(shown(&db), [Some([s("Italien"), None, s("Pisa"), None])]);
    crate::text_fields::set(&db.conn, &[1], F::City, None).unwrap();
    assert_eq!(shown(&db), [Some([s("Italien"), None, None, None])]);
    crate::text_fields::set(&db.conn, &[1], F::Country, None).unwrap();
    assert_eq!(shown(&db), [Some([s("France"), s("Île-de-France"), s("Paris"), None])], "nothing entered any more: the GPS place");
    crate::text_fields::restore(&db.conn, F::City, &before).unwrap();
    assert_eq!(shown(&db), [Some([None, None, s("Rom"), None])]);
}

#[test]
fn equal_names_and_countries() {
    let at = |names: [&str; 4], code: &str| Geo::new(names, code, true).unwrap();
    let country = |n: &str, code: &str| at([n, "", "", ""], code).key_at(COUNTRY).unwrap().to_string();
    for (n, code) in [("France", ""), (" FRANCE ", ""), ("FRA", ""), ("fr", ""), ("Frankreich", ""), ("", "FRA"), ("Gallien", "fr")] {
        assert_eq!(country(n, code), "FR", "{n} {code}");
    }
    // the name says which country it is
    assert_eq!(country("Italy", "DE"), "IT");
    assert_eq!((country("Gallien", ""), country("", "XQ")), ("gallien".into(), "xq".into()));
    // regions and cities: case and blanks only
    let city = |n: &str| at(["", "", n, ""], "").key_at(CITY).unwrap().to_string();
    assert_eq!(city("MÜNSTER "), city("Münster"));
    assert_ne!(city("Munster"), city("Münster"));
    assert_ne!(city("Munich"), city("München"));
    // composed and decomposed letters
    assert_eq!(city("Mu\u{308}nster"), city("Münster"));
    assert!(Geo::new(["", " ", "", ""], " ", true).is_none());
}

#[test]
fn the_search_finds_places_by_level_and_path() {
    let db = library(&[
        (&[(F::Country, "FRANCE"), (F::City, "Paris")], None),
        (&[], Some(PARIS)),
        (&[(F::Country, "USA"), (F::State, "Texas"), (F::City, "Paris")], Some(PARIS)),
        (&[(F::City, "Paris")], None),
        (&[(F::Country, "Deutschland"), (F::City, "Münster")], None),
        (&[(F::Country, "DE"), (F::City, "Munster")], None),
        (&[], None),
    ]);
    assert_eq!(found(&db, "country:=\"France\""), [1, 2]);
    assert_eq!(found(&db, "land:frankreich"), [1, 2]);
    assert_eq!(found(&db, "country:germ"), Vec::<i64>::new(), "\"contains\" looks at the names as written");
    assert_eq!(found(&db, "country:germany"), [5, 6]);
    assert_eq!(found(&db, "city:=\"paris\""), [1, 2, 3, 4]);
    assert_eq!(found(&db, "city:=\"Münster\""), [5]);
    assert_eq!(found(&db, "city:munster"), [5, 6], "typed: accents do not matter");
    assert_eq!(found(&db, "region:tex"), [3]);
    assert_eq!(found(&db, "-country:=\"FR\" city:paris"), [3, 4]);
    // paths
    assert_eq!(found(&db, "place:=\"France > ? > Paris\""), [1]);
    assert_eq!(found(&db, "place:=\"Frankreich > Île-de-France\""), [2]);
    assert_eq!(found(&db, "place:=\"? > ? > Paris\""), [4]);
    assert_eq!(found(&db, "place:=\"?\""), [4]);
    assert_eq!(found(&db, &crate::search_fields::canonical_query("ort:=\"France > ? > Paris\"")), [1]);
    // the rules of before keep their meaning: GPS names and place keywords
    assert_eq!(found(&db, "place:=\"Paris, Île-de-France, France\""), [2, 3]);
    assert_eq!(found(&db, "place:paris"), [2, 3]);
}

/// The camera JPEG lies where its RAW lies unless it says otherwise.
#[test]
fn pairs_share_the_location() {
    let geo = |city: &str, entered: bool| Geo::new(["", "", city, ""], "", entered).map(Arc::new);
    let row = |image: i64, jpeg_for: Option<i64>, geo: Option<Arc<Geo>>| Row { image, jpeg_for, geo, ..Default::default() };
    let city = |z: &Row| z.geo.as_ref().map(|g| g.parts[CITY].as_ref().unwrap().text.clone()).unwrap_or_default();
    for (jpeg, raw, want) in [
        (None, geo("Rom", true), "Rom"),
        (geo("Paris", false), geo("Rom", true), "Rom"),
        (geo("Paris", true), geo("Rom", true), "Paris"),
        (geo("Paris", false), geo("Rom", false), "Paris"),
        (geo("Paris", false), None, "Paris"),
    ] {
        let mut rows = [row(1, None, raw), row(2, Some(1), jpeg)];
        share_in_pairs(&mut rows);
        assert_eq!(city(&rows[1]), want);
    }
}

/// Measurement (not a check): `Db::rows` on 60 000 photos, most of them with location fields, GPS and other texts.
/// `cargo test --release -p library geo::tests::measure -- --ignored --nocapture`; `GRAINEO_GEO_BENCH_DB=<path>` keeps
/// the synthetic library in a file (for the measurement of another version).
#[test]
#[ignore]
fn measure_rows() {
    let path = std::env::var("GRAINEO_GEO_BENCH_DB").unwrap_or_else(|_| ":memory:".into());
    let db = Db::open(std::path::Path::new(&path)).unwrap();
    if db.image_count() == 0 {
        db.conn.execute_batch(
            "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, '');
             CREATE TEMP TABLE n(i INTEGER PRIMARY KEY); WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM c WHERE i < 60000) INSERT INTO n SELECT i FROM c;
             INSERT INTO file(id, folder, name, format, text_read, camera, lens, capture_time) SELECT i, 1, 'IMG_' || i || '.CR3', 'CR3', 1, 'Camera ' || (i % 40), 'Lens ' || (i % 200), '2020-01-01T00:00:00' FROM n;
             INSERT INTO image(id, file) SELECT i, i FROM n;
             INSERT INTO place(file, latitude, longitude, city, region, country, country_code, name) SELECT i, 1, 1, 'City ' || (i % 900), 'Region ' || (i % 90), 'France', 'FR', 'City ' || (i % 900) || ', Region ' || (i % 90) || ', France' FROM n WHERE i % 3 <> 0;
             INSERT INTO file_text SELECT i, 'city', 'Stadt ' || (i % 700) FROM n WHERE i % 2 = 0; INSERT INTO file_text SELECT i, 'state', 'Land ' || (i % 70) FROM n WHERE i % 2 = 0;
             INSERT INTO file_text SELECT i, 'country', 'Deutschland' FROM n WHERE i % 2 = 0; INSERT INTO file_text SELECT i, 'countryCode', 'DE' FROM n WHERE i % 2 = 0;
             INSERT INTO file_text SELECT i, 'description', 'A longer description of the photo ' || i || hex(randomblob(150)) FROM n; INSERT INTO file_text SELECT i, 'creator', 'Somebody' FROM n;
             INSERT INTO image_field SELECT i, 'sublocation', 'Ortsteil ' || (i % 300), 0 FROM n WHERE i % 5 = 0; INSERT INTO image_field SELECT i, 'headline', 'Headline ' || i, 0 FROM n;",
        )
        .unwrap();
    }
    for _ in 0..5 {
        let t = std::time::Instant::now();
        let rows = db.rows().unwrap();
        let all = t.elapsed();
        let t = std::time::Instant::now();
        let r = Reader::new(&db.conn).unwrap();
        eprintln!("Db::rows {all:.1?} ({} rows, {} with a location); of it the location fields {:.1?} ({} texts)", rows.len(), rows.iter().filter(|z| z.geo.is_some()).count(), t.elapsed(), r.texts.len());
    }
}
