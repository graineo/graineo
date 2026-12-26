//! One-time gleaning (1.9.4) of the label texts of other programs' sidecars that were read before
//! `crate::foreign_store` existed.
//!
//! Up to 1.9.3 a sidecar's `xmp:Label` without a graineo label was lost (read as "no label"), and "Pink" became
//! purple. This pass reads the sidecars of the photos already read (`file.xmp_read = 1`) once more and keeps only the
//! raw label text of sidecars written by another program in `foreign_label` (and the sidecar as `foreign_origin`).
//! It changes nothing else: not the photo's label, rating or keywords, and no foreign label already stored.
//!
//! In the background at the lowest priority, blocks of 100 photos (disk first, then one short transaction), a pause
//! before every block, stepping back while background work is paused; cancellable ([`cancel`]) and continued where it
//! stopped (cursor in `info.foreign_label_scan`, `done` at the end). Locations not reachable during the pass are
//! skipped (their labels come with "Begleitdateien einlesen …").

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, OptionalExtension};

use crate::db::Db;
use crate::foreign_label_map::{self, Program};
use crate::sidecar_import::Listings;

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// `info` key of the cursor: the last file id looked at, or `done`.
const KEY: &str = "foreign_label_scan";
const DONE: &str = "done";

static CANCEL: AtomicBool = AtomicBool::new(false);

/// Stop the pass after the current block (it continues at the next start).
pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

/// Is the pass finished for this library?
pub fn done(db: &Db) -> bool {
    cursor(db).as_deref() == Some(DONE)
}

fn cursor(db: &Db) -> Option<String> {
    db.conn.query_row("SELECT value FROM info WHERE name = ?1", [KEY], |r| r.get(0)).optional().ok().flatten()
}

fn set_cursor(db: &Db, v: &str) -> R<()> {
    db.conn.execute("INSERT INTO info(name, value) VALUES(?1, ?2) ON CONFLICT(name) DO UPDATE SET value = excluded.value", params![KEY, v]).map_err(f)?;
    Ok(())
}

/// Counts of one step.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Step {
    pub files: usize,
    /// foreign label texts newly kept
    pub kept: usize,
    pub finished: bool,
}

/// One step of the pass: up to `max` photos after the cursor, in blocks of 100 (`pause` before each block).
pub fn step(db: &Db, max: usize, pause: &dyn Fn()) -> R<Step> {
    let mut out = Step::default();
    let after = match cursor(db) {
        Some(c) if c == DONE => {
            out.finished = true;
            return Ok(out);
        }
        Some(c) => c.parse::<i64>().unwrap_or(0),
        None => 0,
    };
    let roots = crate::sidecar_import::reachable_roots(db)?;
    let sql = if roots.is_empty() {
        None
    } else {
        Some(format!("{} WHERE d.xmp_read = 1 AND d.format <> 'VIDEO' AND o.root IN ({roots}) AND d.id > ?1 ORDER BY d.id LIMIT {max}", crate::sidecar_import::ITEM_SQL))
    };
    let list: Vec<(i64, PathBuf, String)> = match &sql {
        Some(sql) => {
            let mut st = db.conn.prepare(sql).map_err(f)?;
            let rows = st.query_map([after], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get(2)?))).map_err(f)?.flatten().collect();
            rows
        }
        None => Vec::new(),
    };
    let mut lists = Listings::default();
    for chunk in list.chunks(100) {
        pause();
        if CANCEL.load(Ordering::SeqCst) {
            return Ok(out);
        }
        // the disk first, outside any transaction
        let found: Vec<(i64, Option<(Program, PathBuf, String)>)> =
            chunk.iter().map(|(id, path, format)| (*id, crate::sidecar_import::foreign_label_beside(path, format, &mut lists).flatten())).collect();
        out.kept += db.write_block(|_, _| -> R<usize> {
            let mut kept = 0;
            for (file, got) in &found {
                let Some((program, sidecar, text)) = got else { continue };
                kept += keep(db, *file, *program, &sidecar.to_string_lossy(), text)? as usize;
            }
            if let Some((last, _)) = found.last() {
                set_cursor(db, &last.to_string())?;
            }
            Ok(kept)
        })?;
        out.files += found.len();
    }
    if list.len() < max {
        set_cursor(db, DONE)?;
        out.finished = true;
    }
    Ok(out)
}

/// Keep one foreign label text, unless the photo has one from this program already. `applied`: the photo's label is
/// taken as applied from the text only when the text maps to exactly that label (so a later choice may follow it);
/// otherwise nothing counts as applied and the photo's own label stays for good.
fn keep(db: &Db, file: i64, program: Program, sidecar: &str, text: &str) -> R<bool> {
    let c = &db.conn;
    let Some((image, label)) = c.query_row("SELECT id, label FROM image WHERE file = ?1 AND copy IS NULL", [file], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).optional().map_err(f)? else {
        return Ok(false);
    };
    if crate::foreign_store::label(c, image, program, "")?.is_some() {
        return Ok(false);
    }
    let saved = crate::foreign_store::saved_choice(c, program, text)?;
    let mapped = foreign_label_map::map(program, text, saved, &crate::label_names::active()).label();
    let applied = mapped.filter(|m| i64::from(*m) == label);
    crate::foreign_store::record_sidecar_label(c, image, program, sidecar, text, applied)?;
    Ok(true)
}

static STARTED: std::sync::Once = std::sync::Once::new();

/// Run the pass in the background once per process (nothing to do when it is done): lowest priority, `pause` before
/// every block (the app passes its "wait while the user works").
pub fn start(db_path: PathBuf, pause: fn()) {
    STARTED.call_once(move || {
        let _ = std::thread::Builder::new().name("foreign-label-scan".into()).spawn(move || {
            pools::platform::background_priority();
            // after the start and the first reading of new sidecars
            std::thread::sleep(std::time::Duration::from_secs(60));
            let Ok(db) = Db::open(&db_path) else { return };
            let mut total = Step::default();
            loop {
                let stop = || CANCEL.load(Ordering::SeqCst);
                let Some(piece) = crate::upkeep::wait_for(crate::upkeep::Chore::Care, &stop) else { break };
                match step(&db, 500, &|| {
                    pause();
                    piece.next(&stop);
                }) {
                    Ok(s) => {
                        total.files += s.files;
                        total.kept += s.kept;
                        if s.finished || CANCEL.load(Ordering::SeqCst) {
                            break;
                        }
                    }
                    Err(e) => {
                        eprintln!("foreign label scan: {e}");
                        break;
                    }
                }
            }
            if total.files > 0 {
                eprintln!("foreign label scan: {} photos looked at, {} foreign labels kept", total.files, total.kept);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic library in a temporary folder with real files: a foreign sidecar (Capture-One-style, "Pink"), a
    /// foreign one with "Red" whose photo already has red, an own graineo sidecar and a photo without one.
    #[test]
    fn keeps_raw_texts_once_without_changing_photos() {
        let d = std::env::temp_dir().join(format!("graineo-foreign-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let photos = d.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        for n in ["a", "b", "c", "e"] {
            std::fs::write(photos.join(format!("{n}.jpg")), b"x").unwrap();
        }
        std::fs::write(photos.join("a.xmp"), crate::foreign_sidecar::tests::C1_STYLE).unwrap();
        std::fs::write(photos.join("b.xmp"), crate::foreign_sidecar::tests::C1_STYLE.replace("xmp:Label=\"Pink\"", "xmp:Label=\"Red\"")).unwrap();
        let own = crate::xmp::insert_into(&crate::xmp::new_file(), &crate::xmp::Values { stars: 2, label: 1, ..Default::default() }).unwrap();
        std::fs::write(photos.join("c.xmp"), own).unwrap();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        let root = format!("{}/", photos.display());
        db.conn
            .execute_batch(&format!(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '{root}', 'photos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO file(id, folder, name, format, xmp_read) VALUES(1, 1, 'a.jpg', 'JPG', 1), (2, 1, 'b.jpg', 'JPG', 1), (3, 1, 'c.jpg', 'JPG', 1), (4, 1, 'e.jpg', 'JPG', 1);
                 INSERT INTO image(id, file, stars, label) VALUES(1, 1, 4, 5), (2, 2, 4, 1), (3, 3, 2, 1), (4, 4, 0, 0);"
            ))
            .unwrap();
        let before: Vec<(i64, i64)> = db.conn.prepare("SELECT stars, label FROM image ORDER BY id").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
        let s = step(&db, 500, &|| {}).unwrap();
        assert_eq!(s, Step { files: 4, kept: 2, finished: true });
        let after: Vec<(i64, i64)> = db.conn.prepare("SELECT stars, label FROM image ORDER BY id").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
        assert_eq!(before, after, "photos unchanged (an earlier pink → purple stays)");
        let a = crate::foreign_store::label(&db.conn, 1, Program::Xmp, "").unwrap().unwrap();
        assert_eq!((a.native.as_str(), a.state.as_str(), a.applied), ("Pink", "ambiguous", None));
        let b = crate::foreign_store::label(&db.conn, 2, Program::Xmp, "").unwrap().unwrap();
        assert_eq!((b.native.as_str(), b.state.as_str(), b.applied), ("Red", "mapped", Some(1)));
        assert!(crate::foreign_store::label(&db.conn, 3, Program::Xmp, "").unwrap().is_none(), "own sidecar: nothing");
        assert_eq!(crate::foreign_store::image_of_source(&db.conn, Program::Xmp, "", &photos.join("a.xmp").to_string_lossy()).unwrap(), Some(1));
        assert!(done(&db));
        // once: a second step does nothing
        assert_eq!(step(&db, 500, &|| {}).unwrap(), Step { files: 0, kept: 0, finished: true });
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }
}
