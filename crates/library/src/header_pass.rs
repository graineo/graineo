//! One pass over the file headers after a sync: shooting data ([`crate::exif`]), text fields ([`crate::textmeta`]),
//! GPS position ([`crate::places`]) and what the capture time says beyond the second ([`crate::capture_detail`]) of
//! every file that still lacks one of them, each file looked at once.
//! Before 1.9 three passes opened every new file three times (measured with 25 000 photos: about 1 GB read per
//! pass, 160 s of 225 s post-processing).
//!
//! Each block of files is committed on its own; what is stored is the state per file (`file.exif`,
//! `file.text_read`, a row in `place` and in `capture_detail`), so a stopped pass simply continues at the next run.
//! Before each block the caller sets the pace ([`Pace`]): the priority of the pass and of its reader threads, and a
//! short yield to the foreground.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::db::Db;
use pools::platform::Priority;

/// Files per committed block.
const BLOCK: usize = 64;

/// What the caller decides before each block.
pub struct Pace {
    /// priority of the pass and its reader threads for this block
    pub priority: Priority,
    /// reader threads for this block (a few in everyday use; on a network drive the wait per file is the limit)
    pub threads: usize,
}

/// Result of a pass.
#[derive(Default, Debug)]
pub struct Pass {
    /// files looked at
    pub done: usize,
    /// files whose shooting data were stored (the grid may reload to show capture dates)
    pub exif: usize,
    /// files whose capture time got a fraction or a zone while its shooting data were there already
    pub refined: usize,
    /// files that got a place name (they go into the search index)
    pub named: Vec<i64>,
    /// files whose texts say where they were taken (the place filters follow)
    pub located: usize,
}

struct Open {
    id: i64,
    path: String,
    format: String,
    exif: bool,
    text: bool,
    place: bool,
    /// fraction and zone of the capture time; reading the shooting data brings them along
    detail: bool,
}

/// How many files are still to be looked at (for the counter "n of N").
pub fn open_count(db: &Db) -> usize {
    db.conn.query_row(&format!("SELECT count(*) FROM ({})", select(None)), [], |r| r.get::<_, i64>(0)).map_or(0, |n| n as usize)
}

fn select(limit: Option<usize>) -> String {
    let (exif, detail) = (crate::exif::OPEN_CONDITION, crate::capture_detail::OPEN_CONDITION);
    // files that lack more than fraction and zone first: a new photo does not wait until an old library is through
    format!(
        "SELECT d.id, s.path || o.path || d.name, d.format, {exif}, d.text_read = 0, (p.file IS NULL AND d.format <> 'X3F'), {detail}
         FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root LEFT JOIN place p ON p.file = d.id LEFT JOIN capture_detail t ON t.file = d.id
         WHERE d.status = 0 AND d.format <> 'VIDEO' AND ({exif} OR d.text_read = 0 OR (p.file IS NULL AND d.format <> 'X3F') OR {detail}){}",
        limit.map(|n| format!(" ORDER BY NOT ({exif} OR d.text_read = 0 OR p.file IS NULL) LIMIT {n}")).unwrap_or_default()
    )
}

/// Read what is missing of at most `max` files. `pace` is asked before each block; `progress(done, total)` follows
/// each committed block. Stops between blocks when `cancel` is set (what is committed stays).
pub fn run(db: &Db, max: usize, cancel: &AtomicBool, pace: &dyn Fn() -> Pace, progress: &dyn Fn(&Pass, usize)) -> Result<Pass, String> {
    let f = |e: rusqlite::Error| e.to_string();
    let mut out = Pass::default();
    if cancel.load(Ordering::Relaxed) {
        return Ok(out);
    }
    crate::exif::retry_unreadable_once(db);
    crate::textmeta::retry_unreadable_once(db);
    crate::text_fields::mark_reread_once(db);
    let _ = crate::places::retry_unreadable(db, crate::now() as u64);
    let _ = crate::capture_detail::retry_unreadable(db, crate::now() as u64);
    let open: Vec<Open> = {
        let mut st = db.conn.prepare(&select(Some(max))).map_err(f)?;
        let r = st
            .query_map([], |r| Ok(Open { id: r.get(0)?, path: r.get(1)?, format: r.get(2)?, exif: r.get(3)?, text: r.get(4)?, place: r.get(5)?, detail: r.get(6)? }))
            .map_err(f)?
            .collect::<rusqlite::Result<_>>()
            .map_err(f)?;
        r
    };
    let total = open.len();
    for chunk in open.chunks(BLOCK) {
        let p = pace();
        pools::platform::set_priority(p.priority);
        let read: Vec<Read> = std::thread::scope(|sc| {
            let parts: Vec<_> = chunk
                .chunks(chunk.len().div_ceil(p.threads.max(1)).max(1))
                .map(|part| {
                    sc.spawn(move || {
                        // reader threads take the pace of this block themselves (Windows does not pass it on)
                        pools::platform::set_priority(p.priority);
                        part.iter().map(read_one).collect::<Vec<_>>()
                    })
                })
                .collect();
            parts.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
        });
        let (named, refined) = db.write_block(|tx, _| -> Result<(Vec<i64>, usize), String> {
        let (mut named, mut refined) = (Vec::new(), 0);
        for r in &read {
            if let Some(a) = r.exif.clone() {
                crate::exif::store(tx, r.id, r.x3f, a, r.readable).map_err(f)?;
            }
            if let Some(found) = &r.detail {
                refined += usize::from(crate::capture_detail::store(tx, r.id, r.readable.then_some(found)).map_err(f)?);
            }
            if let Some(t) = r.text.clone() {
                crate::textmeta::store(tx, r.id, t, r.readable).map_err(f)?;
            }
            if let Some(position) = r.place {
                if crate::places::store(tx, r.id, if r.readable { 1 } else { -1 }, position).map_err(f)? {
                    named.push(r.id);
                }
            }
        }
        Ok((named, refined))
        })?;
        out.named.extend(named);
        out.refined += refined;
        out.exif += read.iter().filter(|r| r.exif.is_some()).count();
        out.located += read.iter().filter(|r| r.text.as_ref().is_some_and(|t| t.fields.texts.iter().any(|(id, _)| crate::geo::is_location_field(*id)))).count();
        out.done += read.len();
        progress(&out, total);
        if cancel.load(Ordering::Relaxed) {
            return Ok(out);
        }
    }
    Ok(out)
}

/// What was read from one file; `None` = not asked for.
struct Read {
    id: i64,
    x3f: bool,
    readable: bool,
    exif: Option<Option<crate::exif::Capture>>,
    text: Option<crate::textmeta::Read>,
    place: Option<Option<(f64, f64)>>,
    detail: Option<crate::capture_detail::Found>,
}

fn read_one(o: &Open) -> Read {
    let path = Path::new(&o.path);
    let x3f = o.format == "X3F" || o.format == "X3I";
    let readable = std::fs::File::open(path).is_ok();
    // one look at the header for everything ImageIO (elsewhere the own header reader) knows; the texts come from the
    // own reader on every platform (`textmeta`); on the Mac ImageIO's texts are added (PNG texts, HEIF …: the search
    // never finds less than before 1.9.1)
    let header = if (o.exif && !x3f) || o.place || (o.text && cfg!(target_os = "macos") && crate::textmeta::uses_imageio(&o.format)) {
        crate::imageio::header_fields(path)
    } else {
        crate::imageio::HeaderFields::default()
    };
    Read {
        id: o.id,
        x3f,
        readable,
        exif: o.exif.then(|| crate::exif::read_from(header.properties, path, &o.format)),
        text: o.text.then(|| crate::textmeta::read_with(path, if crate::textmeta::uses_imageio(&o.format) { header.texts } else { Vec::new() })),
        place: o.place.then_some(header.gps),
        detail: (o.detail && !o.exif).then(|| if readable { crate::capture_detail::read(path, &o.format) } else { Default::default() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One pass fills what the three passes filled: shooting data, texts and the place row; unreadable files stay
    /// open for a later run; a second pass finds nothing left.
    #[test]
    fn one_pass_fills_all_three() {
        let d = std::env::temp_dir().join(format!("graineo-header-pass-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        let root = db.create_root(&format!("{}/", d.display()), "t", "own", None).unwrap();
        let folder = db.create_folder(root, "", None).unwrap();
        std::fs::write(d.join("da.jpg"), b"\xFF\xD8 kein echtes JPEG").unwrap();
        for n in ["da.jpg", "weg.jpg"] {
            db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, ?2, 'JPG')", rusqlite::params![folder, n]).unwrap();
        }
        assert_eq!(open_count(&db), 2);
        let cancel = AtomicBool::new(false);
        let paced = std::cell::Cell::new(0);
        let pace = || {
            paced.set(paced.get() + 1);
            Pace { priority: Priority::Utility, threads: 2 }
        };
        let p = run(&db, 100, &cancel, &pace, &|_, _| {}).unwrap();
        assert_eq!((p.done, p.exif), (2, 2));
        assert_eq!(paced.get(), 1, "asked once per block");
        let state = |name: &str, col: &str| db.conn.query_row(&format!("SELECT {col} FROM file WHERE name=?1"), [name], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(state("da.jpg", "exif"), 1);
        assert_eq!(state("da.jpg", "text_read"), 1);
        assert_eq!(state("weg.jpg", "exif"), -1, "unreadable: open again later");
        assert_eq!(state("weg.jpg", "text_read"), -1);
        let place = |name: &str| db.conn.query_row("SELECT p.state FROM place p JOIN file d ON d.id = p.file WHERE d.name = ?1", [name], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(place("da.jpg"), 1);
        assert_eq!(place("weg.jpg"), -1);
        assert_eq!(open_count(&db), 0, "nothing left for the next pass");
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A photo removed from the library while its header was being read: the pass goes on with the others (it ended
    /// with "FOREIGN KEY constraint failed" and left them for a later run).
    #[test]
    fn a_photo_removed_meanwhile_does_not_end_the_pass() {
        let d = std::env::temp_dir().join(format!("graineo-header-pass-gone-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        let root = db.create_root(&format!("{}/", d.display()), "t", "own", None).unwrap();
        let folder = db.create_folder(root, "", None).unwrap();
        for n in ["a.jpg", "gone.jpg", "z.jpg"] {
            std::fs::write(d.join(n), b"\xFF\xD8 no real JPEG").unwrap();
            db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, ?2, 'JPG')", rusqlite::params![folder, n]).unwrap();
        }
        // the pace is asked after the files were chosen and before they are read
        let pace = || {
            db.conn.execute("DELETE FROM file WHERE name = 'gone.jpg'", []).unwrap();
            Pace { priority: Priority::Utility, threads: 1 }
        };
        let p = run(&db, 100, &AtomicBool::new(false), &pace, &|_, _| {}).unwrap();
        assert_eq!(p.done, 3);
        assert_eq!(open_count(&db), 0, "the two others are done");
        assert_eq!(db.conn.query_row("SELECT count(*) FROM place", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }
}
