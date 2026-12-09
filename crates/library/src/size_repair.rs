//! One-time repair of pixel dimensions taken from an import thumbnail.
//!
//! Up to 1.9.0 an import with "copy" or "move" made the small preview from the import window's thumbnail JPEG and
//! stored that JPEG's size (e.g. 512 × 341) as the photo's dimensions. `complete_file` only fills empty fields, so
//! the wrong size stayed. This pass runs once per library: every file whose stored size fits a thumbnail is read
//! again from the file; a file that cannot be reached now gets empty dimensions, which the next preview fills.

use crate::db::Db;
use rusqlite::params;

const DONE_KEY: &str = "thumbnailSizeRepair";
/// Largest edge of a thumbnail the import window hands over (the small preview level and below).
const THUMBNAIL_EDGE: i64 = 1024;

/// Repairs the affected files once. Returns how many rows changed.
pub fn run_once(db: &Db) -> rusqlite::Result<usize> {
    if db.info(DONE_KEY).is_some() {
        return Ok(0);
    }
    let n = repair(db)?;
    db.set_info(DONE_KEY, "1")?;
    Ok(n)
}

/// The repair itself (also without the once-mark, for tests).
pub fn repair(db: &Db) -> rusqlite::Result<usize> {
    let candidates: Vec<(i64, String, i64, i64)> = db
        .conn
        .prepare("SELECT id, format, width, height FROM file WHERE width IS NOT NULL AND height IS NOT NULL AND max(width, height) <= ?1")?
        .query_map([THUMBNAIL_EDGE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut changed = 0;
    for (id, format, w, h) in candidates {
        let read = db.file_path(id).and_then(|p| crate::metadata_reread::read_file(&p, &format));
        let (nw, nh) = match read {
            Some(f) => match (f.capture.width, f.capture.height) {
                (Some(nw), Some(nh)) => (Some(nw as i64), Some(nh as i64)),
                // reachable but the size is not in the header: leave it to the next preview
                _ => (None, None),
            },
            None => (None, None),
        };
        if (nw, nh) != (Some(w), Some(h)) {
            changed += db.conn.execute("UPDATE file SET width = ?2, height = ?3 WHERE id = ?1", params![id, nw, nh])?;
        }
    }
    Ok(changed)
}
