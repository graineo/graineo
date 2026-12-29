//! How many photos each smart collection finds, counted from the database alone (rows, rules and everything the rules
//! ask for), and the number that tells when a count is out of date
//! ([`change_number`]). The app keeps the numbers (`smart_counts.rs` there).

use std::collections::HashMap;

use crate::aesthetic::choice::Choice;
use crate::db::{Db, Shown};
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

/// Count all smart collections over the photos `shown` lets through. `aesthetic`: the scorer a plain `aesthetic:` means
/// (`None`: the one in use). Also returns whether a rule holds an age ("edited:<7d"): such a number
/// changes with time alone.
pub fn count(db: &Db, shown: Shown, aesthetic: Option<Choice>) -> Result<(Counts, bool), String> {
    let f = |e: rusqlite::Error| e.to_string();
    let rules = rules(db).map_err(f)?;
    if rules.iter().all(|(_, rule)| rule.is_none()) {
        return Ok((rules.into_iter().map(|(id, _)| (id, None)).collect(), false));
    }
    let mut rows = db.rows().map_err(f)?;
    let hidden = db.hidden_folders(shown).map_err(f)?;
    rows.retain(|z| !hidden.contains(&z.folder));
    if let Some(c) = aesthetic {
        rows.iter_mut().for_each(|z| z.aesthetic = z.aesthetic_ranks.get(c));
    }
    let folder_paths = db.folder_paths().map_err(f)?;
    let context = search::Context { db: Some(db), rows: &rows, folder_paths: &folder_paths };
    let mut ages = false;
    let counts = rules
        .into_iter()
        .map(|(id, rule)| {
            let n = rule.map(|r| {
                let query = search::parse(&r);
                ages |= search::holds_age(&query);
                search::evaluate(&context, &query).into_iter().filter(|hit| *hit).count()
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
        assert_eq!(count(&reader, Shown::All, None).unwrap(), (Counts::from([(stars, Some(2)), (900, None)]), false));
        assert_eq!(count(&reader, Shown::WithoutApplePhotos, None).unwrap().0[&stars], Some(1));

        let before = change_number(&reader).unwrap();
        assert_eq!(change_number(&reader).unwrap(), before, "no change");
        db.save_smart_new("new", "edited:<7d").unwrap();
        assert_ne!(change_number(&reader).unwrap(), before, "commit of another connection");
        assert!(count(&reader, Shown::All, None).unwrap().1, "an age");
        drop((db, reader));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
