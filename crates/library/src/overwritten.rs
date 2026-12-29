//! Photos another program saved over in place, noticed as soon as the system reports the file ([`crate::watch`]).
//!
//! The quick sync lists folders; writing into a file changes neither the time nor the entries of its folder, so only the
//! daily full sync saw it. Here exactly the reported files are looked at (size and time, no folder is listed), and a
//! file that differs is entered as the full sync would do it: shooting data read again, a note for new previews
//! ([`crate::preview::renew`]). New, missing and moved files stay with the sync, which the same report wakes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, OptionalExtension};

use crate::db::{Db, Root};

/// A file written to within this time may still be written: looked at again later, nothing is entered.
const QUIET: Duration = Duration::from_secs(2);

/// What became of the reported files.
#[derive(Debug, Default, PartialEq)]
pub struct Checked {
    /// files entered with their new size and time
    pub changed: usize,
    /// still being written, or graineo itself is about to write its metadata: to be asked again
    pub later: Vec<PathBuf>,
}

/// A file whose state on disk is not the one the library knows.
struct Differs {
    id: i64,
    known: (Option<i64>, Option<i64>),
    size: i64,
    mtime: Option<i64>,
}

/// Can a report about this path be about a photo that was saved over?
pub fn concerns(p: &Path) -> bool {
    crate::watch::relevant(p) && p.file_name().is_some_and(|n| crate::format_from_extension(&n.to_string_lossy()).is_some())
}

/// Looks at the reported files and enters those that changed. Files the library does not know, and files that cannot be
/// reached, are left alone.
pub fn check(db: &Db, reported: &[PathBuf]) -> rusqlite::Result<Checked> {
    let mut out = Checked::default();
    let roots: Vec<Root> = db.roots()?.into_iter().filter(|r| r.origin != crate::apple_photos::ORIGIN).collect();
    let mut differs = Vec::new();
    for path in reported {
        let Some((id, known)) = known(db, &roots, path)? else { continue };
        let Some(m) = std::fs::metadata(path).ok().filter(|m| m.is_file()) else { continue };
        let size = m.len() as i64;
        let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        if known == (Some(size), mtime) {
            continue;
        }
        let being_written = m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < QUIET);
        if being_written || own_write_pending(db, id)? {
            out.later.push(path.clone());
        } else {
            differs.push(Differs { id, known, size, mtime });
        }
    }
    let mut done = 0;
    while done < differs.len() {
        let (looked, changed) = db.write_block(|tx, timer| -> rusqlite::Result<(usize, usize)> {
            let (mut looked, mut changed) = (0, 0);
            for d in &differs[done..] {
                if looked > 0 && timer.expired() {
                    break;
                }
                looked += 1;
                // entered by somebody else meanwhile (a sync, our own metadata writer): theirs is the newer look
                let same = tx.prepare_cached("SELECT 1 FROM file WHERE id = ?1 AND status = 0 AND size IS ?2 AND mtime IS ?3")?.exists(params![d.id, d.known.0, d.known.1])?;
                if same {
                    crate::reconcile::enter_state(tx, d.id, d.size, d.mtime)?;
                    changed += 1;
                }
            }
            Ok((looked, changed))
        })?;
        done += looked;
        out.changed += changed;
    }
    if out.changed > 0 {
        crate::preview::renew::wake();
    }
    Ok(out)
}

/// The present file of the library at this path, with the size and time it is known with.
#[allow(clippy::type_complexity)]
fn known(db: &Db, roots: &[Root], path: &Path) -> rusqlite::Result<Option<(i64, (Option<i64>, Option<i64>))>> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Ok(None) };
    let folder = folder.to_string_lossy();
    // the innermost root folder holds the file
    let Some((root, rel)) = roots.iter().filter_map(|r| Some((r, crate::rel_below(&r.path, &folder)?))).max_by_key(|(r, _)| r.path.len()) else { return Ok(None) };
    db.conn
        .prepare_cached("SELECT d.id, d.size, d.mtime FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND o.path = ?2 AND d.name = ?3 AND d.status = 0 AND d.size IS NOT NULL")?
        .query_row(params![root.id, rel, crate::nfc(&name.to_string_lossy())], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))
        .optional()
}

/// graineo is about to write metadata into this file ([`crate::embed_writer`]). It enters the new state just before it
/// replaces the file, so in between the two differ although nobody else wrote anything.
fn own_write_pending(db: &Db, file: i64) -> rusqlite::Result<bool> {
    db.conn.prepare_cached("SELECT 1 FROM pending_embed_write WHERE file = ?1 AND tries < ?2")?.exists(params![file, crate::embed_writer::FAILED])
}
