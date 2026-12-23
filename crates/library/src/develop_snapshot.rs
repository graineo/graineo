//! Named develop states ("snapshots") per photo and virtual copy (table `develop_snapshot`).
//!
//! - Independent of the develop history: compacting, summarising or deleting the history, or keeping it off, never
//!   touches them. They follow the photo or copy: renaming a copy, merging files, rebuilding the library.
//! - The app owns the ids (milliseconds, strictly rising within a session: `undo_order::tick()`), so the overlay, ⌘Z and
//!   the comparison have a fixed identity before anything is written. A clock that ran backwards between sessions can
//!   hand out an id that another photo's snapshot already has: the id is the table's key, so the new one is then
//!   written under a fresh id ([`put`]) and never replaces or deletes the other one; rename, replace and delete reach
//!   only snapshots of their own photo or copy. Changes go through [`crate::store`] as [`Op`]s (queued, written
//!   by the writer in the transaction of the settings), reads see them before that.

use rusqlite::{params, Connection, OptionalExtension};

/// Snapshots kept per photo or copy.
pub const MAX_PER_PHOTO: usize = 50;

/// `origin` of a snapshot made in graineo (later: `lightroom`, `xmp`).
pub const ORIGIN_OWN: &str = "own";

/// One snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub id: i64,
    pub name: String,
    /// order in the card (stage 1: creation order)
    pub position: f64,
    /// the whole settings JSON (as `develop_state.settings`)
    pub settings: String,
    /// Unix seconds
    pub created: i64,
    /// Unix seconds (rename, replace)
    pub updated: i64,
    pub origin: String,
    /// graineo version when made (tooltip only)
    pub app_version: Option<String>,
}

/// A change of the snapshots of one photo or copy.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Insert(Snapshot),
    Rename { id: i64, name: String, updated: i64 },
    Replace { id: i64, settings: String, updated: i64 },
    Delete { id: i64 },
    /// put a deleted snapshot back (⌘Z), with its own id
    Restore(Snapshot),
}

fn copy_key(copy: Option<&str>) -> &str {
    copy.unwrap_or("")
}

const COLUMNS: &str = "id, name, position, settings, created, updated, origin, app_version";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Snapshot> {
    Ok(Snapshot { id: r.get(0)?, name: r.get(1)?, position: r.get(2)?, settings: r.get(3)?, created: r.get(4)?, updated: r.get(5)?, origin: r.get(6)?, app_version: r.get(7)? })
}

/// The snapshots of a photo or copy, newest on top.
pub fn list(conn: &Connection, file: i64, copy: Option<&str>) -> rusqlite::Result<Vec<Snapshot>> {
    let mut st = conn.prepare_cached(&format!("SELECT {COLUMNS} FROM develop_snapshot WHERE file = ?1 AND copy = ?2 ORDER BY position DESC, id DESC"))?;
    let v = st.query_map(params![file, copy_key(copy)], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

/// Write `s` for the photo or copy (`file`, `copy`): a snapshot of this photo with the same id is replaced (writing it
/// again changes nothing), an id that belongs to another photo or copy is not touched and `s` gets the next free id.
fn put(conn: &Connection, file: i64, copy: &str, s: &Snapshot) -> rusqlite::Result<()> {
    let owner: Option<(i64, String)> = conn.prepare_cached("SELECT file, copy FROM develop_snapshot WHERE id = ?1")?.query_row([s.id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let id = match owner {
        Some((f, c)) if f != file || c != copy => conn.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM develop_snapshot", [], |r| r.get::<_, i64>(0))?.max(s.id + 1),
        _ => s.id,
    };
    conn.prepare_cached(&format!("INSERT OR REPLACE INTO develop_snapshot(file, copy, {COLUMNS}) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"))?
        .execute(params![file, copy, id, s.name, s.position, s.settings, s.created, s.updated, s.origin, s.app_version])?;
    Ok(())
}

pub fn insert(conn: &Connection, file: i64, copy: Option<&str>, s: &Snapshot) -> rusqlite::Result<()> {
    put(conn, file, copy_key(copy), s)
}

pub fn rename(conn: &Connection, file: i64, copy: Option<&str>, id: i64, name: &str, updated: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE develop_snapshot SET name = ?4, updated = ?5 WHERE id = ?1 AND file = ?2 AND copy = ?3")?.execute(params![id, file, copy_key(copy), name, updated])?;
    Ok(())
}

pub fn replace_settings(conn: &Connection, file: i64, copy: Option<&str>, id: i64, settings: &str, updated: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE develop_snapshot SET settings = ?4, updated = ?5 WHERE id = ?1 AND file = ?2 AND copy = ?3")?.execute(params![id, file, copy_key(copy), settings, updated])?;
    Ok(())
}

pub fn delete(conn: &Connection, file: i64, copy: Option<&str>, id: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM develop_snapshot WHERE id = ?1 AND file = ?2 AND copy = ?3")?.execute(params![id, file, copy_key(copy)])?;
    Ok(())
}

/// Put a deleted snapshot back with its own id (⌘Z).
pub fn restore(conn: &Connection, file: i64, copy: Option<&str>, s: &Snapshot) -> rusqlite::Result<()> {
    put(conn, file, copy_key(copy), s)
}

/// Remove every snapshot of a photo or copy (the copy is removed from the library).
pub fn forget(conn: &Connection, file: i64, copy: Option<&str>) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM develop_snapshot WHERE file = ?1 AND copy = ?2")?.execute(params![file, copy_key(copy)])?;
    Ok(())
}

/// A virtual copy is renamed: its snapshots stay with it.
pub fn rename_copy(conn: &Connection, file: i64, old: &str, new: &str) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE develop_snapshot SET copy = ?3 WHERE file = ?1 AND copy = ?2")?.execute(params![file, old, new])?;
    Ok(())
}

/// A file row `s` is merged into `t`: its snapshots (original and copies) move over; equal names stay side by side.
pub fn merge_file(conn: &Connection, s: i64, t: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE develop_snapshot SET file = ?2 WHERE file = ?1")?.execute(params![s, t])?;
    Ok(())
}

/// Write the changes of one photo or copy.
pub fn apply_ops(conn: &Connection, file: i64, copy: Option<&str>, ops: &[Op]) -> rusqlite::Result<()> {
    for op in ops {
        match op {
            Op::Insert(s) | Op::Restore(s) => put(conn, file, copy_key(copy), s)?,
            Op::Rename { id, name, updated } => rename(conn, file, copy, *id, name, *updated)?,
            Op::Replace { id, settings, updated } => replace_settings(conn, file, copy, *id, settings, *updated)?,
            Op::Delete { id } => delete(conn, file, copy, *id)?,
        }
    }
    Ok(())
}

/// Order of [`list`]: newest on top.
fn sort(v: &mut [Snapshot]) {
    v.sort_by(|a, b| b.position.total_cmp(&a.position).then(b.id.cmp(&a.id)));
}

/// The same changes on a list read earlier (reads see what is queued).
pub fn apply_ops_mem(list: &mut Vec<Snapshot>, ops: &[Op]) {
    for op in ops {
        match op {
            Op::Insert(s) | Op::Restore(s) => {
                list.retain(|x| x.id != s.id);
                list.push(s.clone());
            }
            Op::Rename { id, name, updated } => {
                if let Some(x) = list.iter_mut().find(|x| x.id == *id) {
                    x.name = name.clone();
                    x.updated = *updated;
                }
            }
            Op::Replace { id, settings, updated } => {
                if let Some(x) = list.iter_mut().find(|x| x.id == *id) {
                    x.settings = settings.clone();
                    x.updated = *updated;
                }
            }
            Op::Delete { id } => list.retain(|x| x.id != *id),
        }
    }
    sort(list);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys = ON; CREATE TABLE file(id INTEGER PRIMARY KEY);").unwrap();
        let start = crate::db::SCHEMA.find("CREATE TABLE IF NOT EXISTS develop_snapshot (").expect("table in SCHEMA");
        let end = start + crate::db::SCHEMA[start..].find(");").unwrap() + 2;
        c.execute_batch(&crate::db::SCHEMA[start..end]).unwrap();
        c.execute("INSERT INTO file(id) VALUES(1), (2)", []).unwrap();
        c
    }

    fn snap(id: i64, name: &str, settings: &str) -> Snapshot {
        Snapshot { id, name: name.into(), position: id as f64, settings: settings.into(), created: 100 + id, updated: 100 + id, origin: ORIGIN_OWN.into(), app_version: Some("1.0".into()) }
    }

    #[test]
    fn insert_list_rename_replace_delete_restore() {
        let c = conn();
        insert(&c, 1, None, &snap(10, "A", "{}")).unwrap();
        insert(&c, 1, None, &snap(11, "B", "{\"x\":1}")).unwrap();
        insert(&c, 1, Some("Kopie"), &snap(12, "C", "{}")).unwrap();
        let names = |copy| list(&c, 1, copy).unwrap().into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(None), ["B", "A"], "newest on top");
        assert_eq!(names(Some("Kopie")), ["C"]);
        rename(&c, 1, None, 10, "A2", 500).unwrap();
        replace_settings(&c, 1, None, 11, "{\"x\":2}", 501).unwrap();
        let l = list(&c, 1, None).unwrap();
        assert_eq!((l[1].name.as_str(), l[1].updated), ("A2", 500));
        assert_eq!((l[0].settings.as_str(), l[0].updated), ("{\"x\":2}", 501));
        let gone = l[0].clone();
        delete(&c, 1, None, 11).unwrap();
        assert_eq!(names(None), ["A2"]);
        restore(&c, 1, None, &gone).unwrap();
        assert_eq!(list(&c, 1, None).unwrap()[0], gone, "same id, name and time");
    }

    /// An id the clock hands out twice (a clock that ran backwards between sessions) must not replace or delete the
    /// snapshot of another photo.
    #[test]
    fn an_id_that_belongs_to_another_photo_is_never_taken_over() {
        let c = conn();
        insert(&c, 1, None, &snap(10, "Alt", "{\"a\":1}")).unwrap();
        insert(&c, 2, None, &snap(10, "Neu", "{\"b\":1}")).unwrap();
        let one = list(&c, 1, None).unwrap();
        assert_eq!((one.len(), one[0].id, one[0].name.as_str()), (1, 10, "Alt"), "photo 1 keeps its snapshot");
        let two = list(&c, 2, None).unwrap();
        assert_eq!((two.len(), two[0].name.as_str(), two[0].settings.as_str()), (1, "Neu", "{\"b\":1}"), "the new one is written, under another id");
        assert_ne!(two[0].id, 10);
        // the same id with the ops of the other photo reaches nothing of photo 1
        apply_ops(&c, 2, None, &[Op::Rename { id: 10, name: "X".into(), updated: 9 }, Op::Replace { id: 10, settings: "{}".into(), updated: 9 }, Op::Delete { id: 10 }]).unwrap();
        assert_eq!(list(&c, 1, None).unwrap(), one);
        assert_eq!(list(&c, 2, None).unwrap().len(), 1, "photo 2's own snapshot (other id) is untouched too");
        // writing the same snapshot of the same photo again replaces it (⌘Z restores with its id)
        let again = snap(10, "Alt", "{\"a\":2}");
        restore(&c, 1, None, &again).unwrap();
        assert_eq!(list(&c, 1, None).unwrap(), vec![again]);
    }

    #[test]
    fn mem_equals_written() {
        let c = conn();
        let ops = vec![
            Op::Insert(snap(1, "A", "{}")),
            Op::Insert(snap(2, "B", "{}")),
            Op::Rename { id: 1, name: "A2".into(), updated: 9 },
            Op::Replace { id: 2, settings: "{\"y\":1}".into(), updated: 9 },
            Op::Insert(snap(3, "C", "{}")),
            Op::Delete { id: 3 },
            Op::Restore(snap(3, "C", "{}")),
            Op::Delete { id: 2 },
        ];
        let mut mem = Vec::new();
        apply_ops_mem(&mut mem, &ops);
        apply_ops(&c, 1, None, &ops).unwrap();
        assert_eq!(mem, list(&c, 1, None).unwrap());
    }

    #[test]
    fn follow_the_copy_and_the_file() {
        let c = conn();
        insert(&c, 1, Some("K"), &snap(1, "A", "{}")).unwrap();
        insert(&c, 1, None, &snap(2, "B", "{}")).unwrap();
        rename_copy(&c, 1, "K", "K2").unwrap();
        assert_eq!(list(&c, 1, Some("K2")).unwrap().len(), 1);
        assert!(list(&c, 1, Some("K")).unwrap().is_empty());
        insert(&c, 2, None, &snap(3, "B", "{}")).unwrap();
        merge_file(&c, 1, 2).unwrap();
        assert_eq!(list(&c, 2, None).unwrap().len(), 2, "equal names stay beside each other");
        assert_eq!(list(&c, 2, Some("K2")).unwrap().len(), 1);
        forget(&c, 2, Some("K2")).unwrap();
        assert!(list(&c, 2, Some("K2")).unwrap().is_empty());
        assert_eq!(list(&c, 2, None).unwrap().len(), 2);
        c.execute("DELETE FROM file WHERE id = 2", []).unwrap();
        let n: i64 = c.query_row("SELECT count(*) FROM develop_snapshot", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "the original's snapshots go with the file");
    }
}
