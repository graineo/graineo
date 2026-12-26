//! Exports written into a folder of the library join the library, stacked with their original.
//!
//! The export job notes each finished file ([`crate::export_pending`]) and never waits for the library; after the batch
//! [`enter`] enters the noted files together and puts each into the stack of its original – the original stays on
//! top, a new stack starts collapsed. A virtual copy's export is stacked with the original of the copy. An export
//! outside all root folders (or into an excluded folder) is left alone.
//!
//! Up to 1.12.0 the link was noted in the table `export_link`; rows left there are stacked by the next sync
//! ([`settle`]). Stacks the user changed are never broken up: an export that already sits in a stack stays there.

use crate::db::Db;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

type R<T> = Result<T, String>;

fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Links older than this are dropped by [`settle`] (the file never came into the library).
const KEEP_S: i64 = 7 * 24 * 3600;

/// The original image of `image` (itself, or the original of a virtual copy).
fn original_of(conn: &Connection, image: i64) -> R<Option<i64>> {
    conn.query_row("SELECT o.id FROM image b JOIN image o ON o.file = b.file AND o.copy IS NULL WHERE b.id = ?1", [image], |r| r.get(0)).optional().map_err(f)
}

/// Innermost root folder holding `dir` (not Apple Photos): (root id, folder path relative to it, ending in `/` or empty).
fn place_of(db: &Db, dir: &Path) -> Option<(i64, String)> {
    let p = format!("{}/", crate::nfc(dir.to_string_lossy().trim_end_matches('/')));
    db.roots()
        .ok()?
        .into_iter()
        .filter(|r| r.origin != crate::apple_photos::ORIGIN)
        .filter_map(|r| p.strip_prefix(r.path.as_str()).map(|rel| (r.id, rel.to_string())))
        .min_by_key(|(_, rel)| rel.len())
}

/// The export `exported` of photo `image` was written: enter it into the library and stack it with its original, when
/// it lies in a folder of the library. Returns the image of the export in the library (`None`: outside the library or
/// not a photo format). Never touches the file itself.
pub fn take_in(db: &Db, exported: &Path, image: i64) -> R<Option<i64>> {
    let Some(place) = library_place(db, exported, image)? else { return Ok(None) };
    let tx = db.begin_write()?;
    let exp = enter_in(db, &tx, &place, image, false)?;
    tx.commit().map_err(f)?;
    Ok(Some(exp))
}

/// Enter exports noted by [`crate::export_pending`], one short block of them: (looked at, entered). A file that is
/// gone or was changed since it was written is left alone.
pub(crate) fn enter(db: &Db, pending: &[crate::export_pending::Pending]) -> R<(usize, usize)> {
    // files and folders are looked at before the write lock is taken
    let part = &pending[..pending.len().min(ENTER_BLOCK)];
    let mut places = Vec::new();
    for p in part.iter().filter(|p| p.unchanged()) {
        if let Some(place) = library_place(db, &p.path, p.image)? {
            places.push((place, p.image));
        }
    }
    if !places.is_empty() {
        let tx = db.begin_write()?;
        for (place, image) in &places {
            enter_in(db, &tx, place, *image, true)?;
        }
        tx.commit().map_err(f)?;
    }
    Ok((part.len(), places.len()))
}

/// Exports entered per transaction ([`enter`]).
const ENTER_BLOCK: usize = 64;

/// Where an exported file belongs in the library.
struct Place {
    path: String,
    root: i64,
    rel: String,
    name: String,
    format: &'static str,
    size: i64,
    mtime: Option<i64>,
}

/// The place of the export `exported` of `image` (`None`: outside the library, excluded, not a photo format, or the
/// original is gone). Reads only.
fn library_place(db: &Db, exported: &Path, image: i64) -> R<Option<Place>> {
    let path = crate::nfc(&exported.to_string_lossy());
    let (Some(dir), Some(name)) = (exported.parent(), exported.file_name().map(|n| crate::nfc(&n.to_string_lossy()))) else { return Ok(None) };
    let Some(format) = crate::format_from_extension(&name) else { return Ok(None) };
    let Some((root, rel)) = place_of(db, dir) else { return Ok(None) };
    let excluded = crate::manage::exclusions(&db.conn, root);
    if crate::manage::is_excluded(&excluded, &format!("{rel}{name}")) || (!rel.is_empty() && crate::manage::is_excluded(&excluded, &rel)) {
        return Ok(None);
    }
    if original_of(&db.conn, image)?.is_none() {
        return Ok(None);
    }
    let meta = std::fs::metadata(exported).map_err(|e| e.to_string())?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
    Ok(Some(Place { path, root, rel, name, format, size: meta.len() as i64, mtime }))
}

/// Enter one export (inside the transaction `tx` of `db`). `proven`: the file is unchanged since graineo wrote it as
/// this export, so it is marked even when a sync saw it first.
fn enter_in(db: &Db, tx: &Connection, p: &Place, image: i64, proven: bool) -> R<i64> {
    // never `create_folder`: that would lift the marker of a partly added folder (its photos left out would come in)
    let folder = db.ensure_folder(p.root, &p.rel).map_err(f)?;
    let known: Option<i64> = tx.query_row("SELECT id FROM file WHERE folder = ?1 AND name = ?2", params![folder, p.name], |r| r.get(0)).optional().map_err(f)?;
    let file = match known {
        Some(id) => {
            if proven {
                mark_exported(tx, id, image)?;
            }
            id
        }
        None => {
            tx.execute(
                "INSERT INTO file(folder, name, format, size, mtime, status) VALUES(?1, ?2, ?3, ?4, ?5, 0)",
                params![folder, p.name, p.format, p.size, p.mtime],
            )
            .map_err(f)?;
            let id = tx.last_insert_rowid();
            crate::preview::remove_all_developed(id);
            // only a file this export created is marked: a known file stays what it was
            mark_exported(tx, id, image)?;
            id
        }
    };
    let exp: i64 = match tx.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [file], |r| r.get(0)).optional().map_err(f)? {
        Some(i) => i,
        None => {
            tx.execute("INSERT INTO image(file) VALUES(?1)", [file]).map_err(f)?;
            tx.last_insert_rowid()
        }
    };
    crate::series_days::unchanged(tx, image, || stack_in(tx, &p.path, image, exp))?;
    Ok(exp)
}

/// May the export of photo `image` replace the existing file `target` ("Overwrite")? Only a file graineo itself
/// wrote as an export of the same original (marked in `exported_file`). Every other file inside a folder of the
/// library is an original (import, sync, Lightroom, camera JPEG of a RAW+JPEG pair, a file the sync has not seen yet)
/// and is never replaced, whatever stack it is in: the export gets a free name instead. A target outside every
/// folder of the library (an export folder chosen by the user): only a file an earlier export wrote and that is
/// unchanged since ([`crate::export_outputs`]), unless the target was planned `beside` the
/// original ("next to the original" in a folder the library does not know, e.g. a folder only looked at): there the
/// file may be another photo's original (the camera JPEG of the RAW being exported), which graineo cannot tell
/// from an earlier export, so nothing is replaced. Library not available: no.
pub fn may_replace(db: Option<&Db>, target: &Path, image: i64, beside: bool) -> bool {
    let Some(db) = db else { return false };
    let Some(dir) = target.parent() else { return false };
    if place_of(db, dir).is_none() {
        // a folder the user chose: only the file an export of graineo wrote (path, size and time as written)
        return !beside && crate::export_outputs::is_own(target);
    }
    // written by an export that is not entered yet (this batch, or one that ended with the program)
    if let Some(from) = crate::export_pending::source_of(target) {
        return matches!((original_of(&db.conn, from), original_of(&db.conn, image)), (Ok(Some(a)), Ok(Some(b))) if a == b);
    }
    let Some(t) = db.image_to_path(target) else { return false };
    let marked: Option<i64> = db
        .conn
        .query_row("SELECT e.image FROM exported_file e JOIN image b ON b.file = e.file WHERE b.id = ?1", [t], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    let Some(marked) = marked else { return false };
    match (original_of(&db.conn, marked), original_of(&db.conn, image)) {
        (Ok(Some(a)), Ok(Some(b))) => a == b && a != t,
        _ => false,
    }
}

/// Note `file` as written by graineo as an export of `image` (inside a transaction).
fn mark_exported(tx: &Connection, file: i64, image: i64) -> R<()> {
    tx.execute("INSERT OR IGNORE INTO exported_file(file, image, created) VALUES(?1, ?2, ?3)", params![file, image, crate::now()]).map_err(f)?;
    Ok(())
}

/// Put export `exp` (of photo `image`) into the stack of the original and drop its link (inside a transaction).
fn stack_in(tx: &Connection, path: &str, image: i64, exp: i64) -> R<()> {
    tx.execute("DELETE FROM export_link WHERE path = ?1", [path]).map_err(f)?;
    let Some(orig) = original_of(tx, image)? else { return Ok(()) };
    // already in a stack (the user put it somewhere, or an earlier run did): left as it is
    if orig == exp || crate::series::stack_of(tx, exp)?.is_some() {
        return Ok(());
    }
    match crate::series::stack_of(tx, orig)? {
        // the stack of the original: the export goes in last, the cover stays; the stack becomes the user's (the
        // background grouping leaves it alone)
        Some(stack) => {
            tx.execute("UPDATE stack SET origin = 'user' WHERE id = ?1 AND origin IN ('auto', 'lightroom')", [stack]).map_err(f)?;
            tx.execute(
                "INSERT INTO stack_image(image, stack, position, pinned) VALUES(?1, ?2, (SELECT coalesce(max(position), 0) + 1 FROM stack_image WHERE stack = ?2), 1)",
                params![exp, stack],
            )
            .map_err(f)?;
        }
        // a new stack (collapsed), the original on top
        None => {
            crate::series::create_in(tx, &[orig, exp], orig)?;
        }
    }
    Ok(())
}

/// After a sync: exports the sync entered (their link was noted, entering them right away failed) join the stack of
/// their original. Links of files that never came into the library are dropped after a week.
pub fn settle(db: &Db) -> R<usize> {
    let rows: Vec<(String, i64, i64)> = {
        let mut st = db.conn.prepare("SELECT path, image, created FROM export_link").map_err(f)?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(f)?.collect::<Result<_, _>>().map_err(f)?;
        v
    };
    if rows.is_empty() {
        return Ok(0);
    }
    let mut n = 0;
    for block in rows.chunks(50) {
    n += db.write_block(|tx, _| -> R<usize> {
    let mut n = 0;
    for (path, image, created) in block {
        let (image, created) = (*image, *created);
        match db.image_to_path(Path::new(path)) {
            Some(exp) => {
                // entered by the sync after the export noted it: the file is the export
                let file: Option<i64> = tx.query_row("SELECT file FROM image WHERE id = ?1", [exp], |r| r.get(0)).optional().map_err(f)?;
                if let Some(file) = file {
                    mark_exported(tx, file, image)?;
                }
                crate::series_days::unchanged(tx, image, || stack_in(tx, path, image, exp))?;
                n += 1;
            }
            None if crate::now() - created > KEEP_S => {
                tx.execute("DELETE FROM export_link WHERE path = ?1", [path]).map_err(f)?;
            }
            None => {}
        }
    }
    Ok(n)
    })?;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lib {
        dir: std::path::PathBuf,
        db: Db,
        photos: std::path::PathBuf,
        orig: i64,
    }

    fn lib(name: &str) -> Lib {
        let dir = std::env::temp_dir().join(format!("graineo-export-link-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let photos = dir.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        std::fs::write(photos.join("A.JPG"), b"original").unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        crate::reconcile::add_root(&db, &photos, &|_| {}).unwrap();
        let orig = db.image_to_path(&photos.join("A.JPG")).unwrap();
        Lib { dir, db, photos, orig }
    }

    fn count(db: &Db) -> i64 {
        db.conn.query_row("SELECT count(*) FROM image", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn export_into_library_is_stacked_once() {
        let l = lib("in");
        // beside the original and into another folder of the library
        for (i, out) in [l.photos.join("A-edit.jpg"), l.photos.join("export/A.jpg")].iter().enumerate() {
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(out, b"export").unwrap();
            let exp = take_in(&l.db, out, l.orig).unwrap().unwrap();
            let stack = crate::series::stack_of(&l.db.conn, l.orig).unwrap().unwrap();
            let s = crate::series::get(&l.db.conn, stack).unwrap().unwrap();
            assert_eq!(s.images.len(), i + 2, "the export joins the existing stack");
            assert_eq!(s.top(), l.orig, "the original stays on top");
            assert!(s.collapsed);
            assert_eq!(crate::series::stack_of(&l.db.conn, exp).unwrap(), Some(stack));
        }
        // the sync finds them known: no second entry
        let before = count(&l.db);
        crate::reconcile::reconcile(&l.db, None, &|_| {}).unwrap();
        settle(&l.db).unwrap();
        assert_eq!(count(&l.db), before);
        let links: i64 = l.db.conn.query_row("SELECT count(*) FROM export_link", [], |r| r.get(0)).unwrap();
        assert_eq!(links, 0);
        let _ = std::fs::remove_dir_all(&l.dir);
    }

    /// An exported file, entered, stacked and read afterwards, is no reason to search the day of its original for series.
    #[test]
    fn exports_do_not_reopen_their_day() {
        let l = lib("series");
        l.db.conn.execute("UPDATE file SET capture_time = '2024-05-11T14:00:00', exif = 1", []).unwrap();
        crate::series::regroup(&l.db, false, &|| false).unwrap();
        let days = || crate::series_days::open(&l.db.conn).unwrap().days;
        crate::series::save_signature(&l.db, l.orig, &[0; 200]).unwrap();
        crate::series::regroup(&l.db, false, &|| false).unwrap();
        assert!(days().is_empty(), "{:?}", days());
        let out = l.photos.join("A-edit.jpg");
        std::fs::write(&out, b"export").unwrap();
        let exp = take_in(&l.db, &out, l.orig).unwrap().unwrap();
        // what the background adds later: shooting data and signature
        l.db.conn.execute("UPDATE file SET capture_time = '2024-05-11T14:00:00', camera = 'X', exif = 1 WHERE id = (SELECT file FROM image WHERE id = ?1)", [exp]).unwrap();
        let file: i64 = l.db.conn.query_row("SELECT file FROM image WHERE id = ?1", [exp], |r| r.get(0)).unwrap();
        crate::series::save_signature(&l.db, file, &[0; 200]).unwrap();
        assert!(days().is_empty(), "{:?}", days());
        assert!(crate::series::stack_of(&l.db.conn, exp).unwrap().is_some());
        // a change of the original still counts
        l.db.conn.execute("UPDATE file SET capture_time = '2024-05-11T14:00:09' WHERE id <> ?1", [file]).unwrap();
        assert_eq!(days(), ["2024-05-11"]);
        let _ = std::fs::remove_dir_all(&l.dir);
    }

    #[test]
    fn virtual_copy_stacks_with_its_original_and_sync_settles() {
        let l = lib("copy");
        let copy = crate::sync::create_copy(&l.db, l.orig, None).unwrap();
        let out = l.photos.join("A-copy.jpg");
        std::fs::write(&out, b"export").unwrap();
        // entering failed (only the link is there): the sync enters the file and stacks it (`settle` at its end)
        l.db.conn.execute("INSERT INTO export_link(path, image, created) VALUES(?1, ?2, ?3)", params![crate::nfc(&out.to_string_lossy()), copy, crate::now()]).unwrap();
        crate::reconcile::reconcile(&l.db, None, &|_| {}).unwrap();
        assert_eq!(settle(&l.db).unwrap(), 0, "nothing left for later");
        let exp = l.db.image_to_path(&out).unwrap();
        let stack = crate::series::stack_of(&l.db.conn, l.orig).unwrap().unwrap();
        assert_eq!(crate::series::stack_of(&l.db.conn, exp).unwrap(), Some(stack));
        assert_eq!(crate::series::get(&l.db.conn, stack).unwrap().unwrap().top(), l.orig);
        let _ = std::fs::remove_dir_all(&l.dir);
    }

    #[test]
    fn export_outside_library_does_nothing() {
        let l = lib("out");
        let other = l.dir.join("elsewhere");
        std::fs::create_dir_all(&other).unwrap();
        let out = other.join("A.jpg");
        std::fs::write(&out, b"export").unwrap();
        let before = count(&l.db);
        assert_eq!(take_in(&l.db, &out, l.orig).unwrap(), None);
        assert_eq!(count(&l.db), before);
        assert_eq!(crate::series::stack_of(&l.db.conn, l.orig).unwrap(), None);
        let links: i64 = l.db.conn.query_row("SELECT count(*) FROM export_link", [], |r| r.get(0)).unwrap();
        assert_eq!(links, 0);
        let _ = std::fs::remove_dir_all(&l.dir);
    }

    /// "Overwrite" next to the original: only a file graineo wrote as an export of the same photo is replaced; never
    /// the original, the camera JPEG of a RAW+JPEG pair in the same stack, another photo, a file the sync has not seen
    /// yet, or the export of another photo.
    #[test]
    fn overwrite_never_replaces_an_original() {
        let l = lib("replace");
        // RAW + camera JPEG of the same name, stacked together (as a pair or by the user)
        std::fs::write(l.photos.join("A.CR2"), b"raw").unwrap();
        std::fs::write(l.photos.join("B.JPG"), b"other original").unwrap();
        crate::reconcile::reconcile(&l.db, None, &|_| {}).unwrap();
        let raw = l.db.image_to_path(&l.photos.join("A.CR2")).unwrap();
        let b = l.db.image_to_path(&l.photos.join("B.JPG")).unwrap();
        crate::series::create(&l.db, &[raw, l.orig], raw).unwrap();
        // exporting the RAW as "A.JPG" next to it: the camera JPEG is in its stack, still never replaced
        assert!(!may_replace(Some(&l.db), &l.photos.join("A.JPG"), raw, false), "camera JPEG in the same stack");
        assert!(!may_replace(Some(&l.db), &l.photos.join("A.CR2"), raw, false), "its own original");
        assert!(!may_replace(Some(&l.db), &l.photos.join("B.JPG"), raw, false), "another original");
        assert!(!may_replace(Some(&l.db), &l.photos.join("new.jpg"), raw, false), "in a library folder, not seen by the sync yet");
        // an export graineo wrote: replaceable by the next export of the same photo (also of its virtual copy)
        let out = l.photos.join("A-export.jpg");
        std::fs::write(&out, b"export").unwrap();
        take_in(&l.db, &out, raw).unwrap();
        assert!(may_replace(Some(&l.db), &out, raw, false), "earlier export of the same photo");
        let copy = crate::sync::create_copy(&l.db, raw, None).unwrap();
        assert!(may_replace(Some(&l.db), &out, copy, false), "export of a virtual copy of the same photo");
        assert!(!may_replace(Some(&l.db), &out, b, false), "the export of another photo");
        // a file entered by the sync after the export noted it counts as export too
        let late = l.photos.join("A-late.jpg");
        std::fs::write(&late, b"export").unwrap();
        l.db.conn.execute("INSERT INTO export_link(path, image, created) VALUES(?1, ?2, ?3)", params![crate::nfc(&late.to_string_lossy()), raw, crate::now()]).unwrap();
        crate::reconcile::reconcile(&l.db, None, &|_| {}).unwrap();
        assert!(may_replace(Some(&l.db), &late, raw, false));
        // outside every library folder: the user's export folder, replacing is allowed; no library: never
        let other = l.dir.join("elsewhere");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("A.jpg"), b"foreign").unwrap();
        assert!(!may_replace(Some(&l.db), &other.join("A.jpg"), raw, false), "a foreign file of the same name stays");
        crate::export_outputs::note(&other.join("A.jpg"));
        assert!(may_replace(Some(&l.db), &other.join("A.jpg"), raw, false), "an earlier export of graineo");
        std::fs::write(other.join("A.jpg"), b"changed afterwards").unwrap();
        assert!(!may_replace(Some(&l.db), &other.join("A.jpg"), raw, false), "changed since: foreign");
        assert!(!may_replace(None, &other.join("A.jpg"), raw, false));
        let _ = std::fs::remove_dir_all(&l.dir);
    }

    /// Regression (integrity audit 1.10, M2): "next to the original" in a folder the library does not know (only looked
    /// at): the camera JPEG of a RAW+JPEG pair is never replaced by the export of the RAW, however it is named.
    #[test]
    fn beside_the_original_outside_the_library_replaces_nothing() {
        let l = lib("beside");
        let viewed = l.dir.join("viewed");
        std::fs::create_dir_all(&viewed).unwrap();
        std::fs::write(viewed.join("IMG_1.CR2"), b"raw").unwrap();
        std::fs::write(viewed.join("IMG_1.JPG"), b"camera jpeg").unwrap();
        let raw = l.orig;
        assert!(!may_replace(Some(&l.db), &viewed.join("IMG_1.JPG"), raw, true), "camera JPEG beside its RAW");
        assert!(!may_replace(Some(&l.db), &viewed.join("IMG_1.jpg"), raw, true), "also in another case");
        // the export folder the user chose: only after graineo wrote that file itself
        assert!(!may_replace(Some(&l.db), &viewed.join("IMG_1.JPG"), raw, false), "foreign file");
        crate::export_outputs::note(&viewed.join("IMG_1.JPG"));
        assert!(may_replace(Some(&l.db), &viewed.join("IMG_1.JPG"), raw, false), "own earlier export");
        let _ = std::fs::remove_dir_all(&l.dir);
    }

    #[test]
    fn user_placed_export_stays_where_it_is() {
        let l = lib("user");
        let out = l.photos.join("B.jpg");
        std::fs::write(&out, b"export").unwrap();
        std::fs::write(l.photos.join("C.JPG"), b"other").unwrap();
        crate::reconcile::reconcile(&l.db, None, &|_| {}).unwrap();
        let b = l.db.image_to_path(&out).unwrap();
        let c = l.db.image_to_path(&l.photos.join("C.JPG")).unwrap();
        let (_, mine) = crate::series::create(&l.db, &[c, b], c).unwrap();
        take_in(&l.db, &out, l.orig).unwrap();
        assert_eq!(crate::series::stack_of(&l.db.conn, b).unwrap(), Some(mine));
        assert_eq!(crate::series::stack_of(&l.db.conn, l.orig).unwrap(), None);
        let _ = std::fs::remove_dir_all(&l.dir);
    }

    /// The export only notes its files; the library takes them after the batch, also after a crash in between, and also
    /// when a sync saw a file first. Meanwhile "Overwrite" still knows them as graineo's own exports.
    #[test]
    fn noted_exports_join_after_the_batch() {
        use crate::export_pending as ep;
        let l = lib("pending");
        let journal = l.dir.join(ep::FILE);
        let outs: Vec<_> = (0..70).map(|i| l.photos.join(format!("A-{i}.jpg"))).collect();
        for (i, out) in outs.iter().enumerate() {
            std::fs::write(out, format!("export {i}")).unwrap();
            ep::note_at(&journal, out, l.orig).unwrap();
        }
        assert_eq!(count(&l.db), 1, "nothing waited for the library");
        assert_eq!(ep::source_of_at(&journal, &outs[3]), Some(l.orig));
        // the program ended here, in the middle of a line; a sync sees the files, one is replaced by somebody else
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(&journal).unwrap().write_all(b"{\"path\":\"/x").unwrap();
        crate::reconcile::reconcile(&l.db, None, &|_| {}).unwrap();
        std::fs::write(&outs[1], b"changed by another program").unwrap();
        assert_eq!(ep::source_of_at(&journal, &outs[1]), None);
        std::fs::remove_file(&outs[2]).unwrap();
        ep::note_at(&journal, &outs[0], l.orig).unwrap();
        assert_eq!(ep::settle_at(&l.db, &journal).unwrap(), 69, "68 of the batch, one noted twice");
        assert!(!journal.exists());
        let marked = |p: &Path| -> i64 {
            let i = l.db.image_to_path(p).unwrap();
            l.db.conn.query_row("SELECT count(*) FROM exported_file e JOIN image b ON b.file = e.file WHERE b.id = ?1", [i], |r| r.get(0)).unwrap()
        };
        assert_eq!((marked(&outs[0]), marked(&outs[1]), marked(&outs[69])), (1, 0, 1), "only files as graineo wrote them");
        let stack = crate::series::stack_of(&l.db.conn, l.orig).unwrap().unwrap();
        let s = crate::series::get(&l.db.conn, stack).unwrap().unwrap();
        assert_eq!((s.images.len(), s.top()), (69, l.orig));
        assert_eq!(ep::settle_at(&l.db, &journal).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&l.dir);
    }

    /// The library is locked: nothing is lost, the next try enters the files.
    #[test]
    fn a_locked_library_keeps_the_notes() {
        use crate::export_pending as ep;
        let l = lib("locked");
        let journal = l.dir.join(ep::FILE);
        let out = l.photos.join("A-edit.jpg");
        std::fs::write(&out, b"export").unwrap();
        ep::note_at(&journal, &out, l.orig).unwrap();
        let other = Db::open(&l.db.path).unwrap();
        l.db.conn.busy_timeout(std::time::Duration::from_millis(20)).unwrap();
        let held = other.begin_write().unwrap();
        assert!(ep::settle_at(&l.db, &journal).is_err());
        assert_eq!(count(&l.db), 1);
        drop(held);
        assert_eq!(ep::settle_at(&l.db, &journal).unwrap(), 1);
        assert_eq!(count(&l.db), 2);
        let _ = std::fs::remove_dir_all(&l.dir);
    }
}
