//! How many photos each smart collection finds, counted from the database alone (rows, rules and everything the rules
//! ask for), and the number that tells when a count is out of date
//! ([`change_number`]). The app keeps the numbers (`smart_counts.rs` there).

use std::collections::{HashMap, HashSet};

use crate::aesthetic::choice::Choice;
use crate::db::{Db, Row, Shown};
use crate::search;

/// Hits per smart collection (`None`: its rule could not be translated).
pub type Counts = HashMap<i64, Option<usize>>;

/// SQLite's own change number of the library, seen from `db`: another one after every commit of any other connection,
/// also of another process. Always ask the same connection, and one that never writes (its own commits do not count).
/// Costs a few microseconds.
pub fn change_number(db: &Db) -> Result<i64, String> {
    db.conn.query_row("PRAGMA data_version", [], |r| r.get(0)).map_err(|e| e.to_string())
}

/// The rules of all smart collections.
fn rules(db: &Db) -> rusqlite::Result<Vec<(i64, Option<String>)>> {
    db.conn.prepare("SELECT id, search FROM collection WHERE kind = 2")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

/// What a rule is evaluated over: the photos `shown` lets through, with the names of their folders.
pub struct Basis {
    /// in the order of the library
    pub rows: Vec<Row>,
    pub folder_paths: HashMap<i64, String>,
}

impl Basis {
    /// `aesthetic`: as for [`count`].
    pub fn load(db: &Db, shown: Shown, aesthetic: Option<Choice>) -> Result<Basis, String> {
        let f = |e: rusqlite::Error| e.to_string();
        let mut rows = db.rows().map_err(f)?;
        let hidden = db.hidden_folders(shown).map_err(f)?;
        rows.retain(|z| !hidden.contains(&z.folder));
        if let Some(c) = aesthetic {
            rows.iter_mut().for_each(|z| z.aesthetic = z.aesthetic_ranks.get(c));
        }
        Ok(Basis { rows, folder_paths: db.folder_paths().map_err(f)? })
    }

    /// The photos hit; `together`: a RAW+JPEG pair hit with both halves is one, its RAW.
    pub fn photos(&self, hits: &[bool], together: bool) -> Vec<&Row> {
        let hit = || self.rows.iter().zip(hits).filter(|(_, hit)| **hit).map(|(z, _)| z);
        let raws: HashSet<i64> = if together { hit().filter(|z| z.sidecar_jpeg.is_some() && z.copy.is_none()).map(|z| z.image).collect() } else { HashSet::new() };
        hit().filter(|z| z.jpeg_for.is_none_or(|raw| !raws.contains(&raw))).collect()
    }

    pub fn context<'a>(&'a self, db: &'a Db) -> search::Context<'a> {
        search::Context { db: Some(db), rows: &self.rows, folder_paths: &self.folder_paths }
    }
}

/// Count all smart collections over the photos `shown` lets through. `aesthetic`: the scorer a plain `aesthetic:` means
/// (`None`: the one in use). `together`: a RAW+JPEG pair counts once ([`Basis::photos`]). Also returns whether a rule holds an age ("edited:<7d"): such a number
/// changes with time alone.
pub fn count(db: &Db, shown: Shown, aesthetic: Option<Choice>, together: bool) -> Result<(Counts, bool), String> {
    let f = |e: rusqlite::Error| e.to_string();
    let rules = rules(db).map_err(f)?;
    if rules.iter().all(|(_, rule)| rule.is_none()) {
        return Ok((rules.into_iter().map(|(id, _)| (id, None)).collect(), false));
    }
    let basis = Basis::load(db, shown, aesthetic)?;
    let context = basis.context(db);
    let mut ages = false;
    let counts = rules
        .into_iter()
        .map(|(id, rule)| {
            let n = rule.map(|r| {
                let query = search::parse(&r);
                ages |= search::holds_age(&query);
                basis.photos(&search::evaluate(&context, &query), together).len()
            });
            (id, n)
        })
        .collect();
    Ok((counts, ages))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Untranslated rules have no number, hidden photos do not count, ages are reported, and the change number moves
    /// with the commits of another connection only.
    #[test]
    fn counts_and_change_number() {
        let dir = std::env::temp_dir().join(format!("graineo-smart-counts-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.sqlite");
        let db = Db::open(&path).unwrap();
        let own = db.create_root("/nowhere/own/", "own", "own", None).unwrap();
        let apple = db.create_root("/nowhere/apple/", "apple", crate::apple_photos::ORIGIN, None).unwrap();
        for root in [own, apple] {
            let folder = db.create_folder(root, "a/", None).unwrap();
            db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, 'a.jpg', 'JPG')", [folder]).unwrap();
            db.conn.execute("INSERT INTO image(file, stars) VALUES(?1, 4)", [db.conn.last_insert_rowid()]).unwrap();
        }
        let (stars, _) = db.save_smart_new("stars", "rating:>=3").unwrap();
        db.conn.execute("INSERT INTO collection(id, name, kind, translatable) VALUES(900, 'foreign', 2, 0)", []).unwrap();

        let reader = Db::read_only(&path).unwrap();
        assert_eq!(count(&reader, Shown::All, None, true).unwrap(), (Counts::from([(stars, Some(2)), (900, None)]), false));
        assert_eq!(count(&reader, Shown::WithoutApplePhotos, None, true).unwrap().0[&stars], Some(1));

        let before = change_number(&reader).unwrap();
        assert_eq!(change_number(&reader).unwrap(), before, "no change");
        db.save_smart_new("new", "edited:<7d").unwrap();
        assert_ne!(change_number(&reader).unwrap(), before, "commit of another connection");
        assert!(count(&reader, Shown::All, None, true).unwrap().1, "an age");
        drop((db, reader));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A RAW+JPEG pair is one photo: hit with both halves or with one of them; separate, every file counts.
    #[test]
    fn a_pair_counts_once() {
        let row = |image: i64, name: &str, format: &str| Row { image, file: image, folder: 1, name: name.into(), format: format.into(), ..Default::default() };
        let mut rows = vec![row(1, "A.RAF", "RAF"), row(2, "A.JPG", "JPG"), row(3, "B.JPG", "JPG")];
        crate::db::mark_pairs(&mut rows);
        let basis = Basis { rows, folder_paths: HashMap::new() };
        let n = |hits: [bool; 3], together| basis.photos(&hits, together).len();
        assert_eq!((n([true; 3], true), n([true; 3], false)), (2, 3));
        assert_eq!((n([false, true, true], true), n([true, false, true], true)), (2, 2));
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE collection_image(collection INTEGER, image INTEGER); INSERT INTO collection_image VALUES(9, 1), (9, 2), (9, 3), (8, 2);").unwrap();
        let halves = basis.rows.iter().filter_map(|z| z.jpeg_for.map(|raw| (z.image, raw))).collect();
        assert_eq!(crate::pair_version::pairs_in_collections(&c, &halves).unwrap(), HashMap::from([(9, 1)]));
    }
}
