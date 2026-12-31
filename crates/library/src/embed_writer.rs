//! Option "Metadaten in JPEG-Dateien schreiben" (setting `writeEmbeddedMetadata`, default off): the library's stars, label,
//! keywords and texts go into the XMP/IPTC of the JPEG files themselves, so that other programs see them.
//!
//! The one place that changes photos of the person: everything is refused when in doubt, and a file is
//! only ever replaced as a whole through [`crate::safe_replace`]. The pieces:
//! - [`crate::embed_fields`]: what goes in and how it is merged with what is there;
//! - `photo_meta::jpeg_embed`: the bytes (only the XMP and Photoshop segments change);
//! - [`crate::safe_replace`]: temp file, attributes, flush, read-back, last look at the original, atomic replace;
//! - here: the order of it all for one file ([`write_one`]), the library's bookkeeping after it (size, time, checksum,
//!   previews: nothing is recomputed because of our own write), and the background writer with its queue
//!   (`pending_embed_write`, settled for [`SETTLE`] seconds so that a series of changes is one write).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::Db;
use crate::embed_fields::{self, Plan};
use crate::safe_replace::{Fail, Flush, Hooks, Stamp, Timing};

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Seconds a file waits after its last change before it is written (a series of clicks is one write).
pub const SETTLE: i64 = 5;
/// Files bigger than this are not touched (the check holds the file in memory once).
pub const MAX_FILE: u64 = 256 << 20;
/// How long all of the work on one file may take (network drives).
const LIMIT: Duration = Duration::from_secs(30);
/// How hard the new file is flushed to the drive before it replaces the old one: `Flush::Full` (macOS `F_FULLFSYNC`, the drive's
/// own cache too). This is the one place that replaces a photo of the person, and `fsync` alone does not order the data
/// before the rename on a Mac: a power cut right after could leave the new file empty and the old one gone. Measured
/// (`embed_timing`, 22 MB file, SSD): `fsync` 1–5 ms, full flush 10–17 ms per file, 2 000 files = 20 s more in the
/// background. Worth it.
pub const FLUSH: Flush = Flush::Full;
/// `tries` value of a file that is not tried again (it is in the fault list until the next change of the photo).
pub const FAILED: i64 = 99;
/// Tries of a file that was changed by another program meanwhile.
const CHANGED_TRIES: i64 = 3;

/// What happened to one file.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Written,
    /// the file already says everything
    Unchanged,
    /// not for this file (not a JPEG, not in the library, a test run outside its folder …)
    Skipped,
}

/// A file that was not written.
#[derive(Debug, PartialEq)]
pub struct Failure {
    /// the reason in one word (German translation key)
    pub word: &'static str,
    /// try again later (drive full, changed by another program, location not reachable)
    pub retry: bool,
}

fn refuse(word: &'static str) -> Failure {
    Failure { word, retry: false }
}

/// Test hooks (stderr trace `embed: …`).
fn trace() -> bool {
    std::env::var_os("GRAINEO_EMBED_TRACE").is_some_and(|v| v == "1")
}

/// `GRAINEO_EMBED_TEST="crash=<phase>;touch=1"`: a crash after a phase of the replacement (`created`, `written`,
/// `flushed`, `verified`, `replaced`) and a change of the original right before the last look (tests of the safety).
fn hooks() -> Hooks {
    let Ok(v) = std::env::var("GRAINEO_EMBED_TEST") else { return Hooks::default() };
    if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return Hooks::default();
    }
    let mut h = Hooks::default();
    for part in v.split(';') {
        match part.split_once('=') {
            Some(("crash", p)) => h.crash_after = ["created", "written", "flushed", "verified", "replaced"].into_iter().find(|n| *n == p),
            Some(("touch", "1")) => h.touch_original = true,
            _ => {}
        }
    }
    h
}

/// SQL condition on a row of `file`: not a photo of the Apple Photos library (those are never written to).
fn not_apple_sql() -> String {
    format!("folder NOT IN (SELECT o.id FROM folder o JOIN root_folder r ON r.id = o.root WHERE r.origin = '{}')", crate::apple_photos::ORIGIN)
}

/// Does a photo of this library path count: a JPEG original of the library, not merged, not a video, not in Apple Photos?
fn is_target(db: &Db, file: i64) -> bool {
    db.conn
        .query_row(&format!("SELECT 1 FROM file WHERE id = ?1 AND format = 'JPG' AND status = 0 AND {}", not_apple_sql()), [file], |_| Ok(()))
        .optional()
        .ok()
        .flatten()
        .is_some()
        && !crate::merge::is_virtual(&db.conn, file)
}

/// Reasons that are no fault of the file: nothing about them is counted as a failed try, the file is looked at again later
/// (with a growing distance), see [`defer_secs`].
fn is_deferred(word: &str) -> bool {
    matches!(word, "Import läuft" | "Laufwerk voll" | "zu langsam" | "in Gebrauch" | "Laufwerk nicht da" | "verschoben" | "Verschieben" | "Einlesen")
}

/// Has the library read the metadata embedded in the file once (`file.xmp_read`)? Until then its values for the photo may
/// be empty where the file has some, and writing would take the file's own away.
fn embedded_read(db: &Db, file: i64) -> bool {
    db.conn.query_row("SELECT xmp_read IS NOT NULL FROM file WHERE id = ?1", [file], |r| r.get(0)).unwrap_or(false)
}

/// Is it still open whether the JPEG `file` is the camera JPEG of a RAW beside it (same name)? Until the picture sizes of
/// both are read, a stitched panorama that carries the RAW's name counts as its pair ([`crate::pair_version::camera_jpeg_fits`]:
/// unknown sizes speak for the pair) and would get the RAW's marks written into it. Files whose shooting data were tried
/// and gave no size do not hold anything up.
fn pair_undecided(db: &Db, file: i64) -> bool {
    let unread = |exif: i64| exif == 0 || exif == crate::metadata_reread::STALE;
    let Ok(Some((folder, name, lr, sized, exif))) = db
        .conn
        .query_row("SELECT folder, name, lr_id IS NOT NULL, coalesce(width, 0) > 0 AND coalesce(height, 0) > 0, exif FROM file WHERE id = ?1", [file], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?, r.get::<_, bool>(3)?, r.get::<_, i64>(4)?))
        })
        .optional()
    else {
        return false;
    };
    if lr {
        return false;
    }
    let stem = |n: &str| n.rsplit_once('.').map_or(n, |(s, _)| s).to_lowercase();
    let key = stem(&name);
    let (lo, hi) = (format!("{key}."), format!("{key}/"));
    let Ok(mut st) = db.conn.prepare_cached(
        "SELECT name, format, coalesce(width, 0) > 0 AND coalesce(height, 0) > 0, exif FROM file WHERE folder = ?1 AND id <> ?2 AND status <> 4 AND name >= ?3 COLLATE NOCASE AND name < ?4 COLLATE NOCASE",
    ) else {
        return false;
    };
    let raws: Vec<(bool, i64)> = st
        .query_map(params![folder, file, lo, hi], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?, r.get::<_, i64>(3)?)))
        .map(|rows| rows.flatten().filter(|(n, fm, ..)| crate::is_raw(fm) && stem(n) == key).map(|(_, _, sized, exif)| (sized, exif)).collect())
        .unwrap_or_default();
    !raws.is_empty() && ((!sized && unread(exif)) || raws.iter().any(|(sized, exif)| !sized && unread(*exif)))
}

/// The embedded blocks from the start of the file only (the header up to the first scan holds them), read in growing pieces.
fn read_embedded_head(fh: &mut std::fs::File, len: u64) -> Result<photo_meta::jpeg_embed::Embedded, Failure> {
    use std::io::Read;
    let mut buf: Vec<u8> = Vec::new();
    let mut want: u64 = 256 << 10;
    loop {
        let take = want.min(len);
        let more = take.saturating_sub(buf.len() as u64);
        let mut piece = Vec::with_capacity(more as usize);
        std::io::Read::by_ref(fh).take(more).read_to_end(&mut piece).map_err(|e| fail_of(e.into()))?;
        buf.extend_from_slice(&piece);
        let complete = buf.len() as u64 >= len || piece.is_empty();
        match photo_meta::jpeg_embed::read_head(&buf, complete).map_err(|r| refuse(r.word()))? {
            Some(e) => return Ok(e),
            None if complete => return Err(refuse("beschädigt")),
            None => want = want.saturating_mul(4),
        }
    }
}

/// Writes the metadata of the library into the file of `file`. `how`: see [`FLUSH`].
pub fn write_one(db: &Db, file: i64, how: Flush, timing: &mut Timing) -> Result<Outcome, Failure> {
    let (path, format) = crate::sync::file_info(db, file).map_err(|_| refuse("unbekannt"))?;
    if format != "JPG" || !is_target(db, file) {
        return Ok(Outcome::Skipped);
    }
    if !crate::xmp::writes_allowed(&path) || crate::apple_photos::in_photos_library(&path) {
        return Ok(Outcome::Skipped);
    }
    let folder = path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // an import copies into the folder, or one that stopped will check its copies there when it goes on
    if crate::import_service::holds(&folder) || crate::import_service::awaits_resume(&folder) {
        return Err(Failure { word: "Import läuft", retry: true });
    }
    // a move ("Verschieben nach …", a folder move, single photos) copies and removes files of this folder: what we write
    // now would replace a source that was already copied (old state at the target) or end up in the trash
    if crate::move_folder::touches_busy(&folder) || crate::relocate::touches(&folder) {
        return Err(Failure { word: "Verschieben", retry: true });
    }
    let Some(_names) = crate::rename_watch::steady_names(std::path::Path::new(&folder)) else {
        return Err(Failure { word: "Umbenennen", retry: true });
    };
    // named by the library once more: a rename may have ended between the first look and the guard
    if crate::sync::file_info(db, file).map(|i| i.0) != Ok(path.clone()) {
        return Err(Failure { word: "Umbenennen", retry: true });
    }
    // what the file says is read by the library first (keywords, label and texts of the file would be replaced otherwise)
    if !embedded_read(db, file) || pair_undecided(db, file) {
        return Err(Failure { word: "Einlesen", retry: true });
    }
    // look at the file once, from one handle: what it was, whether it needs anything, and its bytes
    let t_read = sysdirs::clock::Instant::now();
    let mut fh = std::fs::File::open(&path).map_err(|e| fail_of(e.into()))?;
    let meta = fh.metadata().map_err(|e| fail_of(e.into()))?;
    let before = Stamp::of_file(&fh).map_err(|e| fail_of(e.into()))?;
    if meta.len() > MAX_FILE {
        return Err(refuse("zu groß"));
    }
    let Some(wish) = embed_fields::wish(db, file).map_err(|_| refuse("Fehler"))? else { return Ok(Outcome::Skipped) };
    // cheap first: the header says whether the file already has everything (most files, when the option is switched on for
    // a library whose files were written before, or a keyword is renamed): then the image data are never read
    {
        let head = read_embedded_head(&mut fh, meta.len())?;
        let plan = embed_fields::plan(&head, &wish, crate::now()).map_err(|r| refuse(r.0))?;
        if matches!(plan, Plan::Unchanged) {
            return Ok(Outcome::Unchanged);
        }
        use std::io::Seek;
        fh.rewind().map_err(|e| fail_of(e.into()))?;
    }
    let (stamp, bytes) = {
        use std::io::Read;
        let mut b = Vec::with_capacity(meta.len() as usize);
        fh.read_to_end(&mut b).map_err(|e| fail_of(e.into()))?;
        let after = Stamp::of_file(&fh).map_err(|e| fail_of(e.into()))?;
        if before != after || b.len() as u64 != meta.len() {
            return Err(Failure { word: "geändert", retry: true });
        }
        (before, b)
    };
    drop(fh);
    timing.read = t_read.elapsed();
    let t = sysdirs::clock::Instant::now();
    let parsed = photo_meta::jpeg_embed::Parsed::new(&bytes).map_err(|r| refuse(r.word()))?;
    let embedded = parsed.embedded().map_err(|r| refuse(r.word()))?;
    let plan = embed_fields::plan(&embedded, &wish, crate::now()).map_err(|r| refuse(r.0))?;
    let Plan::Write { xmp, iim } = plan else { return Ok(Outcome::Unchanged) };
    let out = parsed.rewrite(&xmp, &iim).map_err(|r| refuse(r.word()))?;
    verify_with_other_readers(&out, &xmp, &wish).map_err(refuse)?;
    drop(parsed);
    // what the file was before graineo first wrote into it (the import knows the photo on a card by it)
    let original = (stamp.len, partial_sum(&bytes));
    drop(bytes);
    timing.prepare = t.elapsed();
    // what the library will say about the file afterwards
    let partial = partial_sum(&out);
    let old = db.conn.query_row("SELECT size, mtime, partial_hash, sha256 FROM file WHERE id = ?1", [file], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?))).map_err(|_| refuse("Fehler"))?;
    let t_db = sysdirs::clock::Instant::now();
    let mut announced = false;
    let db_time = std::cell::Cell::new(Duration::ZERO);
    let mut announce = |tmp: &Stamp| -> Result<(), String> {
        // before the replacement, so that the sync that the replacement wakes up already finds the new values. One statement
        // of its own, no transaction held open around any file access
        let t = sysdirs::clock::Instant::now();
        let r = db.conn
            .execute("UPDATE file SET size = ?2, mtime = ?3, partial_hash = ?4, sha256 = NULL WHERE id = ?1", params![file, tmp.len as i64, secs_of(tmp), partial])
            .map_err(f);
        db_time.set(t.elapsed());
        r?;
        announced = true;
        Ok(())
    };
    let r = crate::safe_replace::replace_preserving(&path, &out, &stamp, LIMIT, how, &hooks(), timing, &mut announce);
    match r {
        Ok(new) => {
            if new.len != out.len() as u64 {
                let _ = revert(db, file, &old);
                return Err(refuse("Fehler"));
            }
            // only the first time: later writes start from a file that already has our metadata
            let _ = db.conn.execute("INSERT OR IGNORE INTO embed_original(file, size, partial_hash) VALUES(?1, ?2, ?3)", params![file, original.0 as i64, original.1]);
            // the file that is there now (the system may set the time itself)
            let _ = db.conn.execute("UPDATE file SET size = ?2, mtime = ?3 WHERE id = ?1", params![file, new.len as i64, secs_of(&new)]);
            let t = sysdirs::clock::Instant::now();
            restamp_previews(db, file, old.0.zip(old.1), (new.len as i64, secs_of(&new)));
            timing.previews = t.elapsed();
            timing.db = db_time.get();
            timing.rest = t_db.elapsed().saturating_sub(timing.write + timing.flush + timing.verify + timing.rename);
            Ok(Outcome::Written)
        }
        Err(e) => {
            if announced {
                let _ = revert(db, file, &old);
            }
            Err(fail_of(e))
        }
    }
}

fn secs_of(s: &Stamp) -> i64 {
    (s.mtime_ns / 1_000_000_000) as i64
}

fn revert(db: &Db, file: i64, old: &(Option<i64>, Option<i64>, Option<String>, Option<String>)) -> rusqlite::Result<usize> {
    db.conn.execute("UPDATE file SET size = ?2, mtime = ?3, partial_hash = ?4, sha256 = ?5 WHERE id = ?1", params![file, old.0, old.1, old.2, old.3])
}

fn fail_of(e: Fail) -> Failure {
    let retry = matches!(e, Fail::Changed | Fail::Gone | Fail::Full | Fail::TooSlow | Fail::Busy);
    Failure { word: e.word(), retry }
}

/// FNV over the first and last 64 KB with the length, as the library keeps it ([`crate::reconcile::partial_sum_of`]).
fn partial_sum(b: &[u8]) -> String {
    const EDGE: usize = 65536;
    let first = &b[..b.len().min(EDGE)];
    let last = (b.len() > 2 * EDGE).then(|| &b[b.len() - EDGE..]);
    crate::reconcile::partial_sum_of(first, last, b.len() as u64)
}

/// The result read by the library's own header reader and its XMP reader, independent of the writer: what graineo shows
/// afterwards is what it put in.
fn verify_with_other_readers(out: &[u8], xmp: &str, wish: &embed_fields::Wish) -> Result<(), &'static str> {
    let h = crate::exif_header::read_jpeg_bytes(out).ok_or("Prüfung")?;
    if h.xmp.as_deref() != Some(xmp.as_bytes()) {
        return Err("Prüfung");
    }
    let v = crate::xmp::read_text(xmp).ok_or("Prüfung")?;
    if wish.stars.is_some_and(|s| !v.has_stars || v.stars != s) {
        return Err("Prüfung");
    }
    if let Some((subject, _)) = &wish.keywords {
        let got: std::collections::HashSet<String> = v.keywords.iter().flat_map(|k| k.split('|').map(str::to_lowercase)).collect();
        if subject.iter().any(|k| !got.contains(&k.to_lowercase())) {
            return Err("Prüfung");
        }
    }
    Ok(())
}

/// The previews of the photo keep what they show: only the version of the original they were made from is renewed
/// ([`crate::preview::store::Store::restamp`]), so the pixels (unchanged) are not made again.
fn restamp_previews(db: &Db, file: i64, old: Option<(i64, i64)>, new: (i64, i64)) {
    let Some(old) = old else { return };
    let ids: Vec<i64> = db
        .conn
        .prepare_cached("SELECT id FROM image WHERE file = ?1")
        .and_then(|mut st| st.query_map([file], |r| r.get(0)).map(|r| r.flatten().collect()))
        .unwrap_or_default();
    let store = crate::preview::standard_store();
    for id in ids {
        for kind in [crate::preview::store::Kind::Small, crate::preview::store::Kind::Offline] {
            store.restamp(id, kind, old, new);
        }
    }
}

// ───────────────────────────────────────────────────────────────────────── the queue

/// Queues the JPEG `file` (and the JPEGs that share a RAW's marks with it) for writing. Only with the option on.
/// Every change of the photo again sets the clock back: the file is written [`SETTLE`] seconds after the last change.
pub fn queue(conn: &Connection, file: i64) -> R<()> {
    if !crate::store::write_embedded() {
        return Ok(());
    }
    queue_now(conn, file)
}

/// [`queue`] without asking the setting (the question of the option was answered, tests).
pub fn queue_now(conn: &Connection, file: i64) -> R<()> {
    let mut targets = vec![file];
    targets.extend(partner_jpegs(conn, file));
    let now = crate::now();
    let insert = format!(
        "INSERT INTO pending_embed_write(file, since, tries, error)
         SELECT id, ?2, 0, NULL FROM file WHERE id = ?1 AND format = 'JPG' AND status = 0 AND {}
         ON CONFLICT(file) DO UPDATE SET since = excluded.since, tries = 0, error = NULL",
        not_apple_sql()
    );
    for t in targets {
        conn.execute(&insert, params![t, now])
        .map_err(f)?;
    }
    crate::store::wake_embed_writer();
    Ok(())
}

/// The camera JPEGs of a RAW (same name in the same folder): they show the marks of the RAW ([`crate::pair_version`]).
fn partner_jpegs(conn: &Connection, file: i64) -> Vec<i64> {
    let Some((folder, name, format)) = conn
        .query_row("SELECT folder, name, format FROM file WHERE id = ?1", [file], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .optional()
        .ok()
        .flatten()
    else {
        return Vec::new();
    };
    if !crate::is_raw(&format) {
        return Vec::new();
    }
    let stem = std::path::Path::new(&name).file_stem().map(|s| crate::nfc(&s.to_string_lossy()).to_lowercase()).unwrap_or_default();
    let Ok(mut st) = conn.prepare_cached("SELECT id, name FROM file WHERE folder = ?1 AND format = 'JPG' AND status = 0") else { return Vec::new() };
    let rows: Vec<(i64, String)> = st.query_map([folder], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default();
    rows.into_iter().filter(|(_, n)| std::path::Path::new(n).file_stem().is_some_and(|s| crate::nfc(&s.to_string_lossy()).to_lowercase() == stem)).map(|(i, _)| i).collect()
}

/// The JPEG files the library has something to write for (the number of the question when the option is switched on).
pub fn candidates(conn: &Connection) -> Vec<i64> {
    let mut v: Vec<i64> = conn
        .prepare(&format!(
            "SELECT id FROM file WHERE format = 'JPG' AND status = 0 AND xmp_read IS NOT NULL AND {} AND id IN (
                SELECT file FROM image WHERE copy IS NULL AND (stars > 0 OR label > 0 OR rating_time IS NOT NULL OR keywords_time IS NOT NULL OR caption IS NOT NULL OR copyright IS NOT NULL)
                UNION SELECT b.file FROM image_keyword ik JOIN image b ON b.id = ik.image WHERE b.copy IS NULL
                UNION SELECT b.file FROM image_field x JOIN image b ON b.id = x.image WHERE b.copy IS NULL
                UNION SELECT b.file FROM image_meta m JOIN image b ON b.id = m.image WHERE b.copy IS NULL AND m.title IS NOT NULL)",
            not_apple_sql()
        ))
        .and_then(|mut st| st.query_map([], |r| r.get(0)).map(|r| r.flatten().collect()))
        .unwrap_or_default();
    // the JPEGs of RAWs that have marks show them
    let raws: Vec<i64> = conn
        .prepare(&format!("SELECT id FROM file WHERE status = 0 AND format <> 'JPG' AND format <> 'VIDEO' AND {} AND id IN (SELECT file FROM image WHERE copy IS NULL AND (stars > 0 OR label > 0 OR keywords_time IS NOT NULL))", not_apple_sql()))
        .and_then(|mut st| st.query_map([], |r| r.get(0)).map(|r| r.flatten().collect()))
        .unwrap_or_default();
    for r in raws {
        v.extend(partner_jpegs(conn, r));
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// How many JPEG files switching the option on writes to (for the question beforehand).
pub fn count_embed(conn: &Connection) -> usize {
    candidates(conn).len()
}

/// Queues all files of [`candidates`] (the option was switched on and confirmed). Returns the number queued. The search
/// (which reads much of the library) runs outside any write transaction; the rows go in in blocks, so that no other writer
/// of the library waits for all of it.
pub fn queue_all_embed(db: &Db) -> R<usize> {
    let now = crate::now();
    let files = candidates(&db.conn);
    let mut n = 0;
    for block in files.chunks(500) {
        let tx = db.conn.unchecked_transaction().map_err(f)?;
        for file in block {
            n += tx
                .execute("INSERT INTO pending_embed_write(file, since, tries, error) VALUES(?1, ?2, 0, NULL) ON CONFLICT(file) DO UPDATE SET since = excluded.since, tries = 0, error = NULL", params![file, now])
                .map_err(f)?;
        }
        tx.commit().map_err(f)?;
    }
    crate::store::wake_embed_writer();
    Ok(n)
}

/// Empties the queue (the option was switched off): nothing is written any more.
pub fn clear_queue(conn: &Connection) {
    let _ = conn.execute("DELETE FROM pending_embed_write", []);
    set_counts(0, 0);
}

/// Puts the files that failed for good back into the queue (menu "Metadaten in Dateien schreiben", the list's retry).
pub fn retry_failed(conn: &Connection) -> usize {
    let n = conn.execute("UPDATE pending_embed_write SET tries = 0, error = NULL, since = ?1 WHERE tries >= ?2", params![crate::now() - SETTLE, FAILED]).unwrap_or(0);
    crate::store::wake_embed_writer();
    n
}

/// A file that was not written: (file ID, path, reason).
pub fn failed(db: &Db) -> Vec<(i64, std::path::PathBuf, String)> {
    let Ok(mut st) = db.conn.prepare("SELECT file, coalesce(error, '') FROM pending_embed_write WHERE tries >= ?1 ORDER BY since DESC LIMIT 500") else { return Vec::new() };
    let rows: Vec<(i64, String)> = st.query_map([FAILED], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default();
    rows.into_iter().filter_map(|(id, e)| Some((id, db.file_path(id)?, e))).collect()
}

static WAITING: AtomicUsize = AtomicUsize::new(0);
static FAILED_COUNT: AtomicUsize = AtomicUsize::new(0);

fn set_counts(waiting: usize, failed: usize) {
    WAITING.store(waiting, Ordering::Relaxed);
    FAILED_COUNT.store(failed, Ordering::Relaxed);
}

/// Files waiting to be written, as the writer last counted them (no database access: for drawing).
pub fn waiting() -> usize {
    WAITING.load(Ordering::Relaxed)
}

/// Files that were not written, as the writer last counted them.
pub fn failed_count() -> usize {
    FAILED_COUNT.load(Ordering::Relaxed)
}

fn recount(conn: &Connection) {
    let n = |sql: &str| conn.query_row(sql, [FAILED], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize;
    set_counts(n("SELECT count(*) FROM pending_embed_write WHERE tries < ?1"), n("SELECT count(*) FROM pending_embed_write WHERE tries >= ?1"));
}

/// Outcome of one round.
#[derive(Debug, Default, PartialEq)]
pub struct Round {
    pub written: usize,
    pub unchanged: usize,
    pub failed: usize,
    pub waiting: usize,
}

/// Seconds until a file that had to wait is looked at again: a constant 30 s. (A growing distance would need a count of the
/// waits per row, which the table does not have: `since` of a due row always lies in the past, so it cannot carry one.) A
/// change of the photo ([`queue_now`]) starts again at once.
const DEFER_SECS: i64 = 30;

/// Test hook: runs after a file was written and before its queue row is settled (a change of the photo that comes in
/// exactly then).
#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_WRITE: std::cell::RefCell<Option<Box<dyn Fn(&Db, i64)>>> = const { std::cell::RefCell::new(None) };
}

// Test hook: runs right before a file is written, inside the guard against panics.
#[cfg(test)]
thread_local! {
    pub(crate) static BEFORE_WRITE: std::cell::RefCell<Option<Box<dyn Fn(&Db, i64)>>> = const { std::cell::RefCell::new(None) };
}

/// Writes up to `max` queued files that have rested for [`SETTLE`] seconds and lie on reachable drives. `pause` is called
/// before each file (the app lets foreground work go first); `settle` 0 writes at once (tests).
///
/// The row of a file is **claimed** (`tries = -1`) before anything is read: a change of the photo while it is written
/// sets the row back to `tries = 0` ([`queue_now`]), and only a row that is still claimed is deleted afterwards, so a change
/// that came in meanwhile is written next time. Files that cannot be written for a reason that is no fault of theirs (a
/// drive that is away or full, an import into the folder, a file that was moved, metadata not yet read) are put back
/// after [`DEFER_SECS`] and are not counted as failed; they do not stand in front of the others.
pub fn write_queued(db: &Db, max: usize, settle: i64, how: Flush, pause: &dyn Fn(), stop: &dyn Fn() -> bool) -> R<Round> {
    let mut round = Round::default();
    let mut full_roots: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut handled = 0usize;
    // puts a row back for later; `from` is the value of `tries` the row has now (claimed: -1)
    let put_back = |file: i64, from: i64, tries: i64, word: &str| {
        let now = crate::now();
        let _ = db.conn.execute("UPDATE pending_embed_write SET tries = ?3, error = ?4, since = ?5 WHERE file = ?1 AND (tries = ?2 OR tries = -1)", params![file, from, tries, word, now + DEFER_SECS]);
    };
    'rounds: while handled < max {
        let due: Vec<(i64, i64, i64)> = {
            let mut st = db
                .conn
                .prepare("SELECT p.file, p.tries, p.since FROM pending_embed_write p WHERE p.tries < ?1 AND p.since <= ?2 ORDER BY p.since, p.file LIMIT 50")
                .map_err(f)?;
            let r = st.query_map(params![FAILED, crate::now() - settle], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(f)?.flatten().collect();
            r
        };
        let mut new = 0;
        for (file, tries, _since) in due {
            if !seen.insert(file) {
                continue;
            }
            new += 1;
            if stop() {
                break 'rounds;
            }
            let Ok(_piece) = crate::upkeep::piece(crate::upkeep::Chore::Embed) else { break 'rounds };
            pause();
            // a row that was claimed by a run that did not finish (tries -1) counts as a fresh one
            let tries = tries.max(0);
            if !crate::location::file_reachable(db, file) || !db.file_path(file).is_some_and(|p| p.parent().is_some_and(std::path::Path::is_dir)) {
                put_back(file, tries, tries, "Laufwerk nicht da");
                round.waiting += 1;
                continue;
            }
            let root = crate::location::root_of_file(db, file).map(|(id, _)| id);
            if root.is_some_and(|r| full_roots.contains(&r)) {
                put_back(file, tries, tries, "Laufwerk voll");
                round.waiting += 1;
                continue;
            }
            // claim (a row changed since it was read is not ours now)
            if db.conn.execute("UPDATE pending_embed_write SET tries = -1 WHERE file = ?1 AND tries = ?2", params![file, tries]).unwrap_or(0) == 0 && db.conn.execute("UPDATE pending_embed_write SET tries = -1 WHERE file = ?1 AND tries = -1", [file]).unwrap_or(0) == 0 {
                continue;
            }
            handled += 1;
            let started = sysdirs::clock::Instant::now();
            let mut timing = Timing::default();
            if let Some(p) = db.file_path(file) {
                sweep_folder_once(&p);
            }
            let name = db.file_path(file).and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
            // a panic at one file (a reader that trips over odd bytes) must not end the writer for good: the row would stay
            // claimed and come first again after every start
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                #[cfg(test)]
                BEFORE_WRITE.with(|h| {
                    if let Some(h) = h.borrow().as_ref() {
                        h(db, file);
                    }
                });
                write_one(db, file, how, &mut timing)
            }))
            .unwrap_or_else(|_| {
                eprintln!("embed: panic while writing {name}; the file is not tried again");
                Err(refuse("Fehler"))
            });
            #[cfg(test)]
            AFTER_WRITE.with(|h| {
                if let Some(h) = h.borrow().as_ref() {
                    h(db, file);
                }
            });
            let ms = started.elapsed().as_millis();
            // a duty cycle of two thirds at most: the background work of a long queue leaves the machine room (the fan, the
            // foreground work); tests (`settle` 0) do not wait
            if settle > 0 {
                std::thread::sleep(Duration::from_millis((ms as u64 / 2).clamp(5, 100)));
            }
            match result {
                Ok(o) => {
                    if trace() {
                        eprintln!("embed: {name} {} {ms} ms (read {} prepare {} write {} flush {} verify {} rename {} bookkeeping {} (library row {}, previews {}))", match o { Outcome::Written => "written", Outcome::Unchanged => "unchanged", Outcome::Skipped => "skipped" }, timing.read.as_millis(), timing.prepare.as_millis(), timing.write.as_millis(), timing.flush.as_millis(), timing.verify.as_millis(), timing.rename.as_millis(), timing.rest.as_millis(), timing.db.as_millis(), timing.previews.as_millis());
                    }
                    match o {
                        Outcome::Written => round.written += 1,
                        _ => round.unchanged += 1,
                    }
                    // only a row that is still ours: a change that came in meanwhile has set it back to 0 and stays
                    let _ = db.conn.execute("DELETE FROM pending_embed_write WHERE file = ?1 AND tries = -1", [file]);
                }
                Err(e) => {
                    if trace() {
                        eprintln!("embed: {name} {} {} {ms} ms", if e.retry { "failed(retry)" } else { "refused" }, e.word);
                    }
                    if e.word == "Laufwerk voll" {
                        full_roots.extend(root);
                    }
                    if is_deferred(e.word) {
                        put_back(file, -1, tries, e.word);
                        round.waiting += 1;
                        continue;
                    }
                    let next = if e.retry { if e.word == "geändert" && tries + 1 >= CHANGED_TRIES { FAILED } else { tries + 1 } } else { FAILED };
                    if next >= FAILED {
                        round.failed += 1;
                    } else {
                        round.waiting += 1;
                    }
                    let _ = db.conn.execute("UPDATE pending_embed_write SET tries = ?3, error = ?4 WHERE file = ?1 AND tries = ?2", params![file, -1, next, e.word]);
                }
            }
            if handled >= max {
                break 'rounds;
            }
        }
        // nothing new in this batch (all seen): the rest is deferred or already looked at
        if new == 0 {
            break;
        }
    }
    recount(&db.conn);
    Ok(round)
}

/// The background writer (once per process): quality of service background, one thread, one file at a time, paused
/// with the rest of the background work ([`crate::upkeep::gate`]); `pause` is asked before each file.
pub fn start_writer(db_path: std::path::PathBuf, pause: fn()) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(move || {
        let _ = std::thread::Builder::new().name("metadaten-in-dateien".into()).spawn(move || {
            pools::platform::background_priority();
            // changes of the user on their way to the files: a file once written gets its entry in the library whatever
            // else is paused; the pause holds the next file (`write_queued`)
            let _job = crate::conn::as_job();
            let mut db: Option<Db> = None;
            let mut counted = false;
            loop {
                // the first look comes at once (the counts the interface draws are those of the last run until then, and
                // an interface that is not redrawn would show the old ones); later ones wait for a wake-up or three seconds
                if counted {
                    crate::store::wait_embed_wake(Duration::from_secs(3));
                }
                if !db_path.exists() {
                    counted = false;
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
                if db.is_none() {
                    db = Db::open(&db_path).ok();
                }
                let Some(d) = db.as_ref() else {
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                };
                if !counted {
                    recount(&d.conn);
                    sweep_open_folders(d);
                    counted = true;
                }
                if !crate::store::write_embedded() {
                    if waiting() + failed_count() > 0 {
                        clear_queue(&d.conn);
                    }
                    continue;
                }
                loop {
                    // a panic outside the single file (the queue itself): this round ends, the thread stays
                    let round = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write_queued(d, 20, SETTLE, FLUSH, &|| pause(), &|| !crate::store::write_embedded())));
                    if let Ok(Ok(r)) = round {
                        if r.written + r.unchanged + r.failed == 0 {
                            break;
                        }
                        // quiet between batches: the machine is not meant to roar
                        std::thread::sleep(Duration::from_millis(200));
                    } else {
                        break;
                    }
                }
            }
        });
    });
}

/// Once at the start of the writer: leftovers of an interrupted write in the folders of the files still waiting (reachable
/// ones only: a drive that is away must not hold the start). Only files of the own name pattern that are older than an hour.
fn sweep_open_folders(db: &Db) {
    let files: Vec<i64> = db
        .conn
        .prepare("SELECT file FROM pending_embed_write LIMIT 20000")
        .and_then(|mut st| st.query_map([], |r| r.get(0)).map(|r| r.flatten().collect()))
        .unwrap_or_default();
    for file in files {
        if crate::location::file_reachable(db, file) {
            if let Some(p) = db.file_path(file) {
                sweep_folder_once(&p);
            }
        }
    }
}

/// Removes leftovers of an interrupted write in the folder of `path` (once per folder and run): only files of the own
/// name pattern that are old ([`crate::safe_replace::sweep_orphans`]).
fn sweep_folder_once(path: &std::path::Path) {
    static DONE: std::sync::Mutex<Option<std::collections::HashSet<std::path::PathBuf>>> = std::sync::Mutex::new(None);
    if let Some(dir) = path.parent() {
        let first = DONE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(dir.to_path_buf());
        if first {
            crate::safe_replace::sweep_orphans(dir);
        }
    }
}

#[cfg(test)]
#[path = "embed_writer_tests.rs"]
mod tests;
