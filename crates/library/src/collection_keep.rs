//! The places of photos that left the library, kept in their collections (table `collection_kept`, schema 25).
//!
//! Removing a folder or photos from the library takes their rows along, and with them their places in collections.
//! Here those places stay: position on the axis of the collection (so the chapter follows from it), "set aside", and
//! what the photo is recognised by ([`Identity`]: size and the checksum over the first and last 64 KB, else name and
//! capture time). When the same photo is in the library again – added, imported, found by the sync, at whatever path –
//! [`fill`] puts it back at its place and the kept place goes. A collection file read in
//! ([`crate::collection_exchange`]) uses the same way: all its photos start as kept places.
//!
//! The one owner of the table: [`keep`] (called by the removal, `crate::manage`), [`fill`] (called where photos come
//! in: `reconcile::write_steps`, and once after the header pass, `crate::upkeep`), [`follow`] (called by the one writer
//! of the sequence when positions change, `crate::collection_sequence`), [`discard`]. Kept places go with their
//! collection (cascade). Only plain collections keep places: the quick collection is passing, albums of Apple Photos
//! mirror Apple Photos.

use std::collections::{HashMap, HashSet};

use rusqlite::types::Value;
use rusqlite::{params, Connection, OptionalExtension};

use crate::db::Db;
use crate::manage::Snapshot;

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// What a photo is recognised by when it comes back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identity {
    /// file name with extension
    pub name: String,
    pub size: Option<i64>,
    /// as `file.partial_hash`
    pub partial_hash: Option<String>,
    pub sha256: Option<String>,
    pub capture_time: Option<String>,
    /// name of the virtual copy, `None` = the original
    pub copy: Option<String>,
}

/// A kept place.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub id: i64,
    pub collection: i64,
    pub position: f64,
    pub aside: bool,
    pub identity: Identity,
}

/// Is the table there? (A library of an older version opened read only has none.)
pub(crate) fn has_table(c: &Connection) -> bool {
    c.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type='table' AND name='collection_kept')", [], |r| r.get(0)).unwrap_or(false)
}

/// The kept places of a collection (`None`: of all), by collection and position.
pub fn places(c: &Connection, collection: Option<i64>) -> R<Vec<Kept>> {
    if !has_table(c) {
        return Ok(Vec::new());
    }
    let mut st = c
        .prepare(
            "SELECT id, collection, position, aside, name, size, partial_hash, sha256, capture_time, copy FROM collection_kept
             WHERE ?1 IS NULL OR collection = ?1 ORDER BY collection, position, id",
        )
        .map_err(f)?;
    let rows = st
        .query_map([collection], |r| {
            Ok(Kept {
                id: r.get(0)?,
                collection: r.get(1)?,
                position: r.get(2)?,
                aside: r.get::<_, i64>(3)? != 0,
                identity: Identity { name: r.get(4)?, size: r.get(5)?, partial_hash: r.get(6)?, sha256: r.get(7)?, capture_time: r.get(8)?, copy: r.get(9)? },
            })
        })
        .map_err(f)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(f)
}

/// Number of kept places of a collection.
pub fn count(db: &Db, collection: i64) -> usize {
    if !has_table(&db.conn) {
        return 0;
    }
    db.conn.query_row("SELECT count(*) FROM collection_kept WHERE collection = ?1", [collection], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
}

/// Collections that keep places: plain ones, not the albums mirrored from Apple Photos.
const KEEPING: &str = "s.kind = 0 AND coalesce(s.rules, '') <> 'apple-photos'";

/// Does this collection keep places?
pub(crate) fn keeps(c: &Connection, collection: i64) -> rusqlite::Result<bool> {
    Ok(c.query_row(&format!("SELECT {KEEPING} FROM collection s WHERE s.id = ?1"), [collection], |r| r.get::<_, bool>(0)).optional()?.unwrap_or(false))
}

/// The identity of an image as the library holds it.
pub(crate) fn identity_of(c: &Connection, image: i64) -> rusqlite::Result<Option<Identity>> {
    c.query_row("SELECT d.name, d.size, d.partial_hash, d.sha256, d.capture_time, b.copy FROM image b JOIN file d ON d.id = b.file WHERE b.id = ?1", [image], |r| {
        Ok(Identity { name: r.get(0)?, size: r.get(1)?, partial_hash: r.get(2)?, sha256: r.get(3)?, capture_time: r.get(4)?, copy: r.get(5)? })
    })
    .optional()
}

/// Write one kept place. Returns its id.
pub(crate) fn insert(c: &Connection, collection: i64, position: f64, aside: bool, i: &Identity) -> rusqlite::Result<i64> {
    c.execute(
        "INSERT INTO collection_kept(collection, position, aside, name, size, partial_hash, sha256, capture_time, copy, since) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![collection, position, aside, i.name, i.size, i.partial_hash, i.sha256, i.capture_time, i.copy, crate::now()],
    )?;
    Ok(c.last_insert_rowid())
}

/// Before a removal: the files among `files_sql` (a query giving file ids) that lie in a keeping collection and have
/// no checksum yet get one, as far as they can be read (128 KB each; outside the removal's transaction). With it a
/// photo is found again under another name or path.
pub(crate) fn checksums_before_removal(db: &Db, files_sql: &str, p: &[&dyn rusqlite::ToSql]) -> R<()> {
    let sql = format!(
        "SELECT DISTINCT d.id FROM file d JOIN image b ON b.file = d.id JOIN collection_image ci ON ci.image = b.id JOIN collection s ON s.id = ci.collection
         WHERE {KEEPING} AND d.partial_hash IS NULL AND d.id IN ({files_sql})"
    );
    let ids: Vec<i64> = {
        let mut st = db.conn.prepare(&sql).map_err(f)?;
        let v = st.query_map(p, |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>().map_err(f)?;
        v
    };
    store_checksums(db, &ids);
    Ok(())
}

/// Compute and store the partial checksum of these files where it can be read. Returns what was computed.
pub(crate) fn store_checksums(db: &Db, files: &[i64]) -> HashMap<i64, String> {
    let computed: HashMap<i64, String> = files.iter().filter_map(|&id| Some((id, crate::reconcile::partial_sum(&db.file_path(id)?)?))).collect();
    if computed.is_empty() {
        return computed;
    }
    let stored = db.write_block(|tx, _| -> R<()> {
        for (id, s) in &computed {
            tx.execute("UPDATE file SET partial_hash = ?2 WHERE id = ?1 AND partial_hash IS NULL", params![id, s]).map_err(f)?;
        }
        Ok(())
    });
    if let Err(e) = stored {
        eprintln!("collections: checksums not stored: {e}");
    }
    computed
}

/// Keep the places of the photos a removal takes (`taken`: its rows, still in the database), inside the removal's
/// transaction. Assignments that go because their collection goes are not kept. Returns the ids of the new rows
/// (⌘Z of the removal deletes them again).
pub(crate) fn keep(tx: &Connection, taken: &Snapshot) -> R<Vec<i64>> {
    let col = |t: &crate::manage::TableRows, name: &str| t.columns.iter().position(|c| c == name);
    let int = |v: Option<&Value>| match v {
        Some(Value::Integer(i)) => Some(*i),
        _ => None,
    };
    let mut gone: HashSet<i64> = HashSet::new();
    for t in taken.tables.iter().filter(|t| t.table == "collection") {
        if let Some(i) = col(t, "id") {
            gone.extend(t.rows.iter().filter_map(|r| int(r.get(i))));
        }
    }
    let mut ids = Vec::new();
    let mut keeping: HashMap<i64, bool> = HashMap::new();
    for t in taken.tables.iter().filter(|t| t.table == "collection_image") {
        let (Some(c), Some(i), Some(p)) = (col(t, "collection"), col(t, "image"), col(t, "position")) else { continue };
        for r in &t.rows {
            let (Some(collection), Some(image)) = (int(r.get(c)), int(r.get(i))) else { continue };
            if gone.contains(&collection) {
                continue;
            }
            let keeps = match keeping.get(&collection) {
                Some(k) => *k,
                None => {
                    let k = keeps(tx, collection).map_err(f)?;
                    keeping.insert(collection, k);
                    k
                }
            };
            if !keeps {
                continue;
            }
            let Some(identity) = identity_of(tx, image).map_err(f)? else { continue };
            let position = match r.get(p) {
                Some(Value::Real(x)) => *x,
                Some(Value::Integer(x)) => *x as f64,
                _ => 0.0,
            };
            let aside: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM collection_aside WHERE collection = ?1 AND image = ?2)", params![collection, image], |r| r.get(0)).map_err(f)?;
            ids.push(insert(tx, collection, position, aside, &identity).map_err(f)?);
        }
    }
    Ok(ids)
}

/// A file of the library a kept place may belong to.
struct Candidate {
    file: i64,
    name: String,
    partial_hash: Option<String>,
    capture_time: Option<String>,
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Put the photos that are in the library again back at their kept places: all of them (`files` = `None`) or only
/// those among these files (the ones that just came in). A kept place and a file of the same size belong together
/// when their checksums are equal (a missing one of the file is computed here, 128 KB read); without a checksum on
/// either side, when the names are equal and the capture times do not contradict. A photo that is in the collection
/// already keeps its place there, the kept one goes. Returns the number of places filled.
pub fn fill(db: &Db, files: Option<&[i64]>) -> R<usize> {
    if !has_table(&db.conn) || !db.conn.query_row("SELECT EXISTS (SELECT 1 FROM collection_kept)", [], |r| r.get::<_, bool>(0)).map_err(f)? {
        return Ok(0);
    }
    let kept = places(&db.conn, None)?;
    // candidates by size (index `file_size`), read once per distinct size
    let sizes: HashSet<i64> = kept.iter().filter_map(|k| k.identity.size).collect();
    let mut by_size: HashMap<i64, Vec<Candidate>> = HashMap::new();
    let read = |sql: &str, p: &[&dyn rusqlite::ToSql], into: &mut HashMap<i64, Vec<Candidate>>| -> R<()> {
        let mut st = db.conn.prepare_cached(sql).map_err(f)?;
        let rows = st.query_map(p, |r| Ok((r.get::<_, i64>(1)?, Candidate { file: r.get(0)?, name: r.get(2)?, partial_hash: r.get(3)?, capture_time: r.get(4)? }))).map_err(f)?;
        for row in rows {
            let (size, c) = row.map_err(f)?;
            into.entry(size).or_default().push(c);
        }
        Ok(())
    };
    const COLS: &str = "SELECT d.id, d.size, d.name, d.partial_hash, d.capture_time FROM file d";
    match files {
        Some(files) => {
            for chunk in files.chunks(500) {
                let list = chunk.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
                read(&format!("{COLS} WHERE d.id IN ({list}) AND d.size IS NOT NULL AND d.status <> 4"), &[], &mut by_size)?;
            }
            by_size.retain(|size, _| sizes.contains(size));
        }
        None => {
            for size in &sizes {
                read(&format!("{COLS} WHERE d.size = ?1 AND d.status <> 4"), &[size], &mut by_size)?;
            }
        }
    }
    // kept places without a size (photos the library never measured): by name and capture time, all files read once
    let mut sizeless: Vec<(i64, String, Option<String>)> = Vec::new();
    if files.is_none() && kept.iter().any(|k| k.identity.size.is_none()) {
        let mut st = db.conn.prepare("SELECT id, name, capture_time FROM file WHERE status <> 4").map_err(f)?;
        sizeless = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
    }
    if by_size.is_empty() && sizeless.is_empty() {
        return Ok(0);
    }
    // checksums the comparison needs and the library does not have yet
    let wanted: Vec<i64> = kept
        .iter()
        .filter(|k| k.identity.partial_hash.is_some())
        .filter_map(|k| by_size.get(&k.identity.size?))
        .flat_map(|v| v.iter().filter(|c| c.partial_hash.is_none()).map(|c| c.file))
        .collect::<HashSet<i64>>()
        .into_iter()
        .collect();
    let computed = store_checksums(db, &wanted);
    for c in by_size.values_mut().flatten() {
        if c.partial_hash.is_none() {
            c.partial_hash = computed.get(&c.file).cloned();
        }
    }
    let times_agree = |a: &Option<String>, b: &Option<String>| a.is_none() || b.is_none() || a == b;
    let file_of = |k: &Kept| -> Option<i64> {
        let i = &k.identity;
        let Some(size) = i.size else {
            // never measured: the name and a known, equal capture time
            return sizeless.iter().find(|(_, name, time)| same_name(name, &i.name) && time.is_some() && *time == i.capture_time).map(|c| c.0);
        };
        let list = by_size.get(&size)?;
        // the same name first: of two files with the same content the one the place was kept for
        let mut order: Vec<&Candidate> = list.iter().collect();
        order.sort_by_key(|c| !same_name(&c.name, &i.name));
        order
            .into_iter()
            .find(|c| match (&i.partial_hash, &c.partial_hash) {
                (Some(a), Some(b)) => a == b,
                // no checksum on one side (a file that cannot be read now, a place from a file without one)
                _ => same_name(&c.name, &i.name) && times_agree(&i.capture_time, &c.capture_time),
            })
            .map(|c| c.file)
    };
    db.write_block(|tx, _| -> R<usize> {
        let mut filled = 0;
        for k in &kept {
            let Some(file) = file_of(k) else { continue };
            // the virtual copy of that name, else the original
            let image: Option<i64> = tx
                .query_row("SELECT id FROM image WHERE file = ?1 AND (copy IS ?2 OR copy IS NULL) ORDER BY copy IS NULL LIMIT 1", params![file, k.identity.copy], |r| r.get(0))
                .optional()
                .map_err(f)?;
            let Some(image) = image else { continue };
            let new = tx.execute("INSERT OR IGNORE INTO collection_image(collection, image, position) VALUES(?1, ?2, ?3)", params![k.collection, image, k.position]).map_err(f)? > 0;
            if new && k.aside {
                tx.execute("INSERT OR IGNORE INTO collection_aside(collection, image) VALUES(?1, ?2)", params![k.collection, image]).map_err(f)?;
            }
            tx.execute("DELETE FROM collection_kept WHERE id = ?1", [k.id]).map_err(f)?;
            filled += 1;
        }
        Ok(filled)
    })
}

/// Drop the kept places of a collection. Returns the snapshot for ⌘Z (`crate::manage::undo` puts them back).
pub fn discard(db: &Db, collection: i64) -> R<Snapshot> {
    crate::manage::remove_rows(&db.conn, "collection_kept", "collection", &[Value::Integer(collection)], Snapshot::default())
}

/// The kept places follow the axis: `moved` = (old, new) position of every photo and chapter of the collection that
/// has both. Rows that kept their value hold the places between them where they are; when the axis was spread out, a
/// place moves with its neighbours (in proportion between the nearest rows on both sides that kept their order). A
/// place that then sits exactly where a row was put moves behind it, halfway to the next one.
pub(crate) fn follow(tx: &Connection, collection: i64, moved: &[(f64, f64)]) -> rusqlite::Result<()> {
    if !has_table(tx) {
        return Ok(());
    }
    let kept: Vec<(i64, f64)> = {
        let mut st = tx.prepare_cached("SELECT id, position FROM collection_kept WHERE collection = ?1 ORDER BY position, id")?;
        let v = st.query_map([collection], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        v
    };
    if kept.is_empty() {
        return Ok(());
    }
    let anchors = anchors(moved);
    let mut taken: Vec<f64> = moved.iter().map(|m| m.1).collect();
    taken.sort_by(f64::total_cmp);
    let mut new: Vec<(i64, f64, f64)> = kept.iter().map(|&(id, x)| (id, x, map(&anchors, x))).collect();
    for i in 0..new.len() {
        let x = new[i].2;
        if taken.binary_search_by(|t| t.total_cmp(&x)).is_ok() {
            let next_row = taken.iter().copied().find(|t| *t > x);
            let next_kept = new.iter().map(|n| n.2).filter(|n| *n > x).fold(None, |m: Option<f64>, n| Some(m.map_or(n, |m| m.min(n))));
            let next = match (next_row, next_kept) {
                (Some(a), Some(b)) => a.min(b),
                (a, b) => a.or(b).unwrap_or(x + 1.0),
            };
            new[i].2 = (x + next) / 2.0;
        }
    }
    for (id, old, x) in new {
        if x != old {
            tx.execute("UPDATE collection_kept SET position = ?2 WHERE id = ?1", params![id, x])?;
        }
    }
    Ok(())
}

/// The rows that kept their order among each other, by old position: the longest run of `moved` (sorted by old
/// position) whose new positions rise.
fn anchors(moved: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut v: Vec<(f64, f64)> = moved.to_vec();
    v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    // longest strictly rising subsequence of the new positions (patience sorting with back links)
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; v.len()];
    for i in 0..v.len() {
        let at = tails.partition_point(|&t| v[t].1 < v[i].1);
        prev[i] = at.checked_sub(1).map(|a| tails[a]);
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied();
    while let Some(i) = at {
        out.push(v[i]);
        at = prev[i];
    }
    out.reverse();
    out
}

/// Where the old position `x` lies on the new axis (`anchors` by old position, new positions rising).
fn map(anchors: &[(f64, f64)], x: f64) -> f64 {
    let after = anchors.partition_point(|a| a.0 <= x);
    match (after.checked_sub(1).map(|i| anchors[i]), anchors.get(after)) {
        (Some(a), Some(b)) if b.0 > a.0 => a.1 + (x - a.0) / (b.0 - a.0) * (b.1 - a.1),
        (Some(a), _) => a.1 + (x - a.0),
        (None, Some(b)) => b.1 - (b.0 - x),
        (None, None) => x,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_between_unmoved_rows_stay() {
        // the row at 2 moved to 3.5; the place at 2.5 stays between 1 and 3
        let moved = [(1.0, 1.0), (2.0, 3.5), (3.0, 3.0), (4.0, 4.0)];
        let a = anchors(&moved);
        assert_eq!(a, vec![(1.0, 1.0), (3.0, 3.0), (4.0, 4.0)]);
        assert_eq!(map(&a, 2.5), 2.5);
    }

    #[test]
    fn places_follow_a_spread_axis() {
        // 1, 1.000001, 1.000002 spread to 1, 2, 3; a place between the last two stays between them
        let moved = [(1.0, 1.0), (1.000001, 2.0), (1.000002, 3.0)];
        let a = anchors(&moved);
        let x = map(&a, 1.0000015);
        assert!(x > 2.0 && x < 3.0, "{x}");
        // behind the last row and before the first one: the distance is kept
        assert_eq!(map(&a, 5.0), 3.0 + (5.0 - 1.000002));
        assert!(map(&a, 0.5) < 1.0);
    }

    #[test]
    fn a_row_that_jumps_is_no_anchor() {
        // the first row moved to the end while the axis was spread
        let moved = [(1.0, 4.0), (2.0, 1.0), (3.0, 2.0), (4.0, 3.0)];
        assert_eq!(anchors(&moved), vec![(2.0, 1.0), (3.0, 2.0), (4.0, 3.0)]);
    }
}

#[cfg(test)]
#[path = "collection_keep_tests.rs"]
mod scenario_tests;
