//! Previews of files overwritten in place (another program saved over them, a copy was put in their place).
//!
//! The previews are stored by image ID and do not know which state of the file they show; the sync enters the new size
//! and time at once. So it leaves a note in the same transaction ([`note`]): one row of `info` per file, there until
//! every stored preview of the file shows the new state ([`settle`]). It survives quitting, an unreachable drive and an
//! unreadable file, and it knows nothing of what the window shows. The app works through the notes one by one.
//!
//! What a preview shows stays what it was: the camera's picture is read again, a development (also the offline copy of
//! an unedited RAW) is developed again. The old preview stays until the new one is written.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use image::RgbImage;
use rusqlite::{params, Connection, OptionalExtension};

use super::regrow::Read;
use super::store::{Kind, Look, Mark, Space, Store, Written};
use super::{downscale, large, load_upright, small};
use crate::db::Db;

const PREFIX: &str = "preview_renew:";
/// First name behind all notes (':' + 1), so the notes are a range of the primary key.
const END: &str = "preview_renew;";

/// Notes to look at: at the start, and whenever a sync left some.
static NEW: AtomicBool = AtomicBool::new(true);

/// Were notes left since the last call?
pub fn take_new() -> bool {
    NEW.swap(false, Ordering::SeqCst)
}

/// Were notes left that nobody has taken yet?
pub fn has_new() -> bool {
    NEW.load(Ordering::SeqCst)
}

/// Notes were committed.
pub(crate) fn wake() {
    NEW.store(true, Ordering::SeqCst);
}

/// The sync is about to enter this size and time for a file. Leaves a note if they differ from the known ones; to be
/// called before the update, in its transaction. Returns: noted.
///
/// The value is the state on disk, `size:mtime:`, followed by the known partial checksum when only the clock may have
/// moved: same size, time off by whole quarter hours (a network drive or FAT card in another time zone). A second change
/// drops the checksum, since nobody knows which state the previews show by then.
pub(crate) fn note(tx: &Connection, file: i64, size: i64, mtime: Option<i64>) -> rusqlite::Result<bool> {
    let known = tx
        .prepare_cached("SELECT size, mtime, partial_hash FROM file WHERE id = ?1")?
        .query_row([file], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<String>>(2)?)))
        .optional()?;
    let Some((Some(old_size), old_mtime, sum)) = known else { return Ok(false) };
    let off = old_mtime.zip(mtime).map_or(0, |(a, b)| (a - b).abs());
    // two seconds: how exactly FAT keeps the time
    if old_size == size && off <= 2 {
        return Ok(false);
    }
    let clock = old_size == size && off % 900 == 0 && off <= 26 * 3600;
    let state = format!("{size}:{}:", mtime.unwrap_or(0));
    tx.prepare_cached("INSERT INTO info(name, value) VALUES(?1, ?2) ON CONFLICT(name) DO UPDATE SET value = ?3")?.execute(params![
        format!("{PREFIX}{file}"),
        format!("{state}{}", sum.filter(|_| clock).unwrap_or_default()),
        state
    ])?;
    Ok(true)
}

/// These files got new settings while their originals were not reachable: their previews are developed again once the
/// drive is back. A note already there covers this too.
pub fn note_edited(db: &Db, files: &[i64]) -> rusqlite::Result<()> {
    db.write_block(|tx, _| {
        for file in files {
            tx.prepare_cached("INSERT OR IGNORE INTO info(name, value) SELECT ?1 || id, ifnull(size, 0) || ':' || ifnull(mtime, 0) || ':' FROM file WHERE id = ?2")?.execute(params![PREFIX, file])?;
        }
        Ok::<_, rusqlite::Error>(())
    })?;
    wake();
    Ok(())
}

/// A file whose previews may show an earlier state.
#[derive(Clone, Debug, PartialEq)]
pub struct Stale {
    pub file: i64,
    /// the note as read ([`settle`] removes only this one)
    pub note: String,
    pub path: PathBuf,
    pub format: String,
    pub orientation: Option<i64>,
    /// the images of the file: ID, virtual copy
    pub images: Vec<(i64, Option<String>)>,
}

/// The files with a note that can be worked on, and whether there are others (drive not connected, shooting data not
/// read again yet: the orientation belongs to the new file).
pub fn stale(db: &Db) -> rusqlite::Result<(Vec<Stale>, bool)> {
    let all: i64 = db.conn.query_row("SELECT count(*) FROM info WHERE name >= ?1 AND name < ?2", [PREFIX, END], |r| r.get(0))?;
    if all == 0 {
        return Ok((Vec::new(), false));
    }
    let mut st = db.conn.prepare(
        "SELECT d.id, n.value, s.path || o.path || d.name, d.format, d.orientation, i.id, i.copy
         FROM info n JOIN file d ON d.id = CAST(substr(n.name, ?3) AS INTEGER) JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root
         LEFT JOIN image i ON i.file = d.id
         WHERE n.name >= ?1 AND n.name < ?2 AND d.status = 0 AND (d.exif IS NOT ?4 OR d.format = 'VIDEO') ORDER BY d.id",
    )?;
    let mut list: Vec<Stale> = Vec::new();
    let mut rows = st.query(params![PREFIX, END, PREFIX.len() as i64 + 1, crate::metadata_reread::STALE])?;
    while let Some(r) = rows.next()? {
        let file: i64 = r.get(0)?;
        if list.last().is_none_or(|s| s.file != file) {
            let path = PathBuf::from(r.get::<_, String>(2)?);
            list.push(Stale { file, note: r.get(1)?, path, format: r.get(3)?, orientation: r.get(4)?, images: Vec::new() });
        }
        if let (Some(image), Some(s)) = (r.get::<_, Option<i64>>(5)?, list.last_mut()) {
            s.images.push((image, r.get(6)?));
        }
    }
    let more = (list.len() as i64) < all;
    Ok((list, more))
}

/// The previews of these files are up to date: their notes go, unless the file changed again meanwhile. Notes of files
/// no longer in the library go too.
pub fn settle(db: &Db, done: &[Stale]) -> rusqlite::Result<()> {
    db.write_block(|tx, _| {
        for s in done {
            tx.prepare_cached("DELETE FROM info WHERE name = ?1 AND value = ?2")?.execute(params![format!("{PREFIX}{}", s.file), s.note])?;
        }
        tx.execute("DELETE FROM info WHERE name >= ?1 AND name < ?2 AND CAST(substr(name, ?3) AS INTEGER) NOT IN (SELECT id FROM file)", params![PREFIX, END, PREFIX.len() as i64 + 1])?;
        Ok(())
    })
}

/// What the app adds: how a photo is developed, and what its settings are (to notice an edit meanwhile).
pub struct Developer<'a> {
    pub develop: &'a dyn Fn(&Path, Option<&str>, u32) -> Result<RgbImage, String>,
    pub settings: &'a dyn Fn(Option<&str>) -> Option<Option<i64>>,
}

#[derive(Debug, PartialEq)]
pub enum Renewed {
    /// these images have new previews; all of the file's are up to date
    Done(Vec<i64>),
    /// edited or rendered by somebody else meanwhile: look again
    Again,
}

/// Makes the stored previews of a file again, each in the look it has. Without a stored preview nothing is read.
pub fn renew(st: &Store, s: &Stale, app: &Developer) -> Result<Renewed, String> {
    let has: Vec<_> = s.images.iter().filter(|(id, _)| st.has(*id, Kind::Small) || st.has(*id, Kind::Offline)).collect();
    if has.is_empty() || only_the_clock_moved(s) {
        return Ok(Renewed::Done(Vec::new()));
    }
    // the camera's picture is the same for the original and its virtual copies
    let mut camera: Option<(u32, RgbImage)> = None;
    let mut made = Vec::new();
    for (id, copy) in has {
        let stored: Vec<(Kind, Read)> = [Kind::Offline, Kind::Small].into_iter().filter_map(|k| Some((k, Read::of(st, *id, k)?))).collect();
        let level = |look: Look| stored.iter().filter(|(_, r)| r.mark.look == look).map(|(k, _)| if *k == Kind::Offline { large() } else { small() }).max();
        let src = src_of(&s.path);
        if let Some(level) = level(Look::Camera).filter(|l| camera.as_ref().is_none_or(|(have, _)| have < l)) {
            camera = Some((level, load_upright(&s.path, &s.format, level, s.orientation)?.0));
        }
        let settings = (app.settings)(copy.as_deref());
        let developed = level(Look::Developed).map(|level| (app.develop)(&s.path, copy.as_deref(), level)).transpose()?;
        if (app.settings)(copy.as_deref()) != settings || stored.iter().any(|(_, r)| !r.unchanged()) {
            return Ok(Renewed::Again);
        }
        for (kind, old) in &stored {
            let (img, mark) = match old.mark.look {
                Look::Camera => (camera.as_ref().map(|c| &c.1), Mark::camera(src)),
                Look::Developed => (developed.as_ref(), Mark::developed_unknown(src)),
            };
            let Some(img) = img else { continue };
            // it takes the place of the old one, so short space is no reason to keep a wrong picture
            if st.write(*id, *kind, &downscale(img.clone(), if *kind == Kind::Offline { large() } else { small() }), &mark, Space::Force) != Written::Yes {
                return Err("not written".into());
            }
        }
        made.push(*id);
    }
    Ok(Renewed::Done(made))
}

/// The previews of these images are new: pictures of the file in the stores before 1.9 (by file, last developed view)
/// would otherwise still be taken for it.
pub fn drop_older_stores(s: &Stale) {
    super::remove_developed(s.file, &super::developed_levels(s.file));
    for (image, _) in &s.images {
        let _ = std::fs::remove_file(super::last_view_folder().join(format!("{image}.jpg")));
    }
}

/// Same content, only the time is given differently ([`note`])?
fn only_the_clock_moved(s: &Stale) -> bool {
    s.note.splitn(3, ':').nth(2).is_some_and(|sum| !sum.is_empty() && crate::reconcile::partial_sum(&s.path).as_deref() == Some(sum))
}

fn src_of(path: &Path) -> Option<(i64, i64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len() as i64, m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64))
}
