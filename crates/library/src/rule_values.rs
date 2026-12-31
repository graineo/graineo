//! The names a rule can choose from – cameras, keywords, people, places, collections, folders, years … – each with the
//! number of photos `field:="name"` finds. Read in one go from the rows and the catalogue; for background threads.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::db::Db;
use crate::geo;
use crate::search::{self, Context};

/// One name of a field.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    /// as it is written in a rule
    pub name: String,
    pub photos: usize,
}

/// Collects names per photo; spellings that differ only in case or accents are one name, as for the search.
#[derive(Default)]
struct Names {
    /// folded name → first spelling, photos (row numbers)
    by_name: BTreeMap<String, (String, HashSet<usize>)>,
}

impl Names {
    fn add(&mut self, name: &str, row: usize) {
        // (a rule cannot write a quote inside a name)
        if name.trim().is_empty() || name.contains('"') {
            return;
        }
        self.by_name.entry(search::fold_text(name.trim())).or_insert_with(|| (name.trim().to_string(), HashSet::new())).1.insert(row);
    }

    fn sorted(self) -> Vec<Named> {
        let mut v: Vec<Named> = self.by_name.into_values().map(|(name, rows)| Named { name, photos: rows.len() }).collect();
        // most photos first, else the order of the folded names
        v.sort_by_key(|n| std::cmp::Reverse(n.photos));
        v
    }
}

/// All names of a field, the most frequent first (years: the latest, folders: by path). Fields without names: empty.
pub fn names(k: &Context, field: &str) -> Vec<Named> {
    let mut out = Names::default();
    let of_rows = |out: &mut Names, get: &dyn Fn(&crate::db::Row) -> Option<String>| {
        for (i, z) in k.rows.iter().enumerate() {
            if let Some(n) = get(z) {
                out.add(&n, i);
            }
        }
    };
    match field {
        "camera" => of_rows(&mut out, &|z| z.camera.as_deref().map(raw::camera_label)),
        "lens" => of_rows(&mut out, &|z| z.lens.clone()),
        "format" => of_rows(&mut out, &|z| Some(z.format.clone())),
        "name" => of_rows(&mut out, &|z| Some(z.name.clone())),
        "folder" => {
            of_rows(&mut out, &|z| k.folder_paths.get(&z.folder).cloned());
            let mut v = out.sorted();
            v.sort_by(|a, b| a.name.cmp(&b.name));
            return v;
        }
        "date" => {
            of_rows(&mut out, &|z| z.year().filter(|y| (1000..=9999).contains(y)).map(|y| y.to_string()));
            let mut v = out.sorted();
            v.sort_by(|a, b| b.name.cmp(&a.name));
            return v;
        }
        "keyword" | "person" | "place" | "album" => {
            if let Some(db) = k.db {
                let by_image = match field {
                    "keyword" => keywords(db, false),
                    "person" => people(db),
                    "place" => places(db),
                    _ => albums(db),
                };
                of_catalog(k, &mut out, &by_image, field != "album");
            }
        }
        "country" => return located(k, geo::COUNTRY),
        "region" => return located(k, geo::REGION),
        "city" => return located(k, geo::CITY),
        _ => {}
    }
    out.sorted()
}

/// Names of a level of the location, one per key of [`crate::geo`], in the most frequent spelling the search reads as
/// that key.
fn located(k: &Context, level: usize) -> Vec<Named> {
    let mut by_key: BTreeMap<&str, (usize, BTreeMap<&str, usize>)> = BTreeMap::new();
    for p in k.rows.iter().filter_map(|z| z.geo.as_ref()?.parts[level].as_ref()) {
        let entry = by_key.entry(&p.key).or_default();
        entry.0 += 1;
        *entry.1.entry(&p.text).or_default() += 1;
    }
    let read_as = |name: &str| if level == geo::COUNTRY { geo::country_key(name) } else { geo::key(name) };
    let named = |(key, (photos, spellings)): (&str, (usize, BTreeMap<&str, usize>))| {
        // (a rule cannot write a quote inside a name)
        let usual = spellings.into_iter().filter(|(n, _)| !n.contains('"') && read_as(n) == key).max_by_key(|(_, times)| *times).map(|(n, _)| n);
        // a country known by its code only, under a name nobody knows
        let name = usual.or_else(|| crate::countries::name_of(key).filter(|n| level == geo::COUNTRY && read_as(n) == key))?;
        Some(Named { name: name.to_string(), photos })
    };
    let mut v: Vec<Named> = by_key.into_iter().filter_map(named).collect();
    v.sort_by(|a, b| b.photos.cmp(&a.photos).then_with(|| search::fold_text(&a.name).cmp(&search::fold_text(&b.name))));
    v
}

/// Names per image id onto the rows; the camera JPEG of a pair shares those of its RAW (as in the search), except for
/// collections.
fn of_catalog(k: &Context, out: &mut Names, by_image: &HashMap<i64, Vec<String>>, with_jpegs: bool) {
    for (i, z) in k.rows.iter().enumerate() {
        let raw = z.jpeg_for.filter(|_| with_jpegs);
        for n in std::iter::once(z.image).chain(raw).filter_map(|id| by_image.get(&id)).flatten() {
            out.add(n, i);
        }
    }
}

fn pairs(db: &Db, sql: &str, out: &mut HashMap<i64, Vec<String>>) {
    if let Ok(mut st) = db.conn.prepare(sql) {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
            for (image, name) in rows.flatten() {
                out.entry(image).or_default().push(name);
            }
        }
    }
}

/// Keywords of each image with all those above them (a parent term finds the photos of its children). A name in several
/// branches is given as its path, which names exactly one. `places`: only those below a root like "Orte", by name.
fn keywords(db: &Db, places: bool) -> HashMap<i64, Vec<String>> {
    let mut tree: HashMap<i64, (Option<i64>, String)> = HashMap::new();
    if let Ok(mut st) = db.conn.prepare("SELECT id, parent, name FROM keyword") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, Option<i64>>(1)?, r.get::<_, String>(2)?)))) {
            tree.extend(rows.flatten());
        }
    }
    let chain = |id: i64| -> Vec<i64> {
        let mut v = vec![id];
        while let Some(p) = tree.get(v.last().unwrap_or(&id)).and_then(|x| x.0) {
            if v.contains(&p) {
                break;
            }
            v.push(p);
        }
        v
    };
    let mut times: HashMap<String, usize> = HashMap::new();
    for (_, name) in tree.values() {
        *times.entry(search::fold_text(name)).or_default() += 1;
    }
    let below_places = if places { search::places_in(&tree) } else { HashSet::new() };
    // what assigning a keyword means: its own name and those above
    let meaning: HashMap<i64, Vec<String>> = tree
        .keys()
        .map(|&id| {
            let line = chain(id);
            let named = line.iter().enumerate().filter(|(_, id)| !places || below_places.contains(id)).filter_map(|(at, id)| {
                let name = &tree.get(id)?.1;
                if !places && times.get(&search::fold_text(name)).is_some_and(|n| *n > 1) {
                    return Some(line[at..].iter().rev().filter_map(|id| tree.get(id).map(|x| x.1.as_str())).collect::<Vec<_>>().join(" > "));
                }
                Some(name.clone())
            });
            (id, named.collect())
        })
        .collect();
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    if let Ok(mut st) = db.conn.prepare("SELECT image, keyword FROM image_keyword") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))) {
            for (image, id) in rows.flatten() {
                out.entry(image).or_default().extend(meaning.get(&id).into_iter().flatten().cloned());
            }
        }
    }
    out
}

fn people(db: &Db) -> HashMap<i64, Vec<String>> {
    let mut out = HashMap::new();
    pairs(db, "SELECT b.image, k.name FROM image_keyword b JOIN keyword k ON k.id = b.keyword WHERE k.person = 1", &mut out);
    pairs(db, "SELECT f.image, k.name FROM face f JOIN keyword k ON k.id = f.person WHERE f.status = 'confirmed' AND k.person = 1", &mut out);
    out
}

fn places(db: &Db) -> HashMap<i64, Vec<String>> {
    let mut out = keywords(db, true);
    for column in ["name", "city", "region", "country"] {
        pairs(db, &format!("SELECT i.id, p.{column} FROM place p JOIN image i ON i.file = p.file WHERE p.name IS NOT NULL AND p.{column} IS NOT NULL"), &mut out);
    }
    out
}

fn albums(db: &Db) -> HashMap<i64, Vec<String>> {
    let mut out = HashMap::new();
    pairs(db, "SELECT b.image, c.name FROM collection_image b JOIN collection c ON c.id = b.collection", &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Row;

    /// Every name offered finds exactly as many photos as the list says.
    #[test]
    fn each_name_finds_its_photos() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, 'a/'), (2, 1, 'b/');
                 INSERT INTO file(id, folder, name, format) VALUES(1, 1, 'a.dng', 'DNG'), (2, 1, 'b.jpg', 'JPG'), (3, 2, 'c.jpg', 'JPG'), (4, 2, 'd.jpg', 'JPG');
                 INSERT INTO image(id, file) VALUES(1, 1), (2, 2), (3, 3), (4, 4);
                 INSERT INTO keyword(id, name, parent, person) VALUES(1, 'Orte', NULL, 0), (2, 'Italien', 1, 0), (3, 'Rom', 2, 0), (4, 'Christa', NULL, 1), (5, 'Paris', 1, 0), (6, 'Hunde', NULL, 0), (7, 'Paris', 6, 0), (8, 'Leer', NULL, 0);
                 INSERT INTO image_keyword(image, keyword) VALUES(1, 3), (2, 2), (3, 4), (3, 5), (4, 7);
                 INSERT INTO collection(id, name, kind, search) VALUES(1, 'Reise', 0, NULL), (2, 'Klug', 2, 'rating:3');
                 INSERT INTO collection_image(collection, image) VALUES(1, 3), (1, 1);",
            )
            .unwrap();
        let row = |i: i64, folder: i64, name: &str, camera: &str, capture: &str| Row { image: i, file: i, folder, name: name.into(), format: name[2..].to_uppercase(), camera: Some(camera.into()), lens: Some("50mm F2.8".into()), capture: Some(capture.into()), ..Default::default() };
        let mut rows = vec![row(1, 1, "a.dng", "PENTAX K-1", "2020-01-01T00:00:00"), row(2, 1, "b.jpg", "Pentax K-1", "2020-01-01T00:00:00"), row(3, 2, "c.jpg", "X100V", "2024-01-01T00:00:00"), row(4, 2, "d.jpg", "X100V", "2021-01-01T00:00:00")];
        rows[1].jpeg_for = Some(1);
        for (row, (names, code)) in rows.iter_mut().zip([(["France", "", "Münster", ""], ""), (["FRANCE", "Alsace", "Munster", ""], ""), (["Frankreich", "", "Paris", ""], ""), (["Gallien", "alsace", "", ""], "IT")]) {
            row.geo = geo::Geo::new(names, code, true).map(std::sync::Arc::new);
        }
        let folder_paths = db.folder_paths().unwrap();
        let k = Context { db: Some(&db), rows: &rows, folder_paths: &folder_paths };
        for field in ["camera", "lens", "format", "folder", "keyword", "person", "place", "country", "region", "city", "album", "date"] {
            let names = names(&k, field);
            assert!(!names.is_empty(), "{field}");
            for n in names {
                let rule = if field == "date" { format!("year:{}", n.name) } else { format!("{field}:=\"{}\"", n.name) };
                let found = search::evaluate(&k, &search::parse(&rule)).into_iter().filter(|x| *x).count();
                assert_eq!(found, n.photos, "{rule}");
            }
        }
        let keyword = names(&k, "keyword");
        assert!(keyword.iter().any(|n| n.name == "Orte > Paris") && keyword.iter().any(|n| n.name == "Hunde > Paris"), "{keyword:?}");
        assert!(!keyword.iter().any(|n| n.name == "Leer"));
        assert_eq!(names(&k, "date").iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["2024", "2021", "2020"]);
        assert!(names(&k, "iso").is_empty());
        assert_eq!(names(&k, "country").iter().map(|n| n.photos).collect::<Vec<_>>(), [3, 1], "one country in three spellings, one by its code");
        assert_eq!((names(&k, "region").len(), names(&k, "city").len()), (1, 3), "accents tell cities apart");
    }
}
