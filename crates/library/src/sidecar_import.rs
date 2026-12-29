//! Reading the sidecars next to the photos into the library ([`crate::store`]: the library is the main store).
//!
//! - Once per file (`file.xmp_read`): after the update to schema 15 for every photo, later for new photos and after a
//!   rebuild. Runs in the background at the lowest priority, in small blocks, and continues where it stopped; photos on
//!   a location that is not reachable right now come when it is back ([`start_background_import`]).
//! - On request ("Begleitdateien einlesen …", [`run`]): all reachable sidecars again – changes by other programs
//!   come in where the sidecar is newer than the library's state.
//!
//! Taken over: rating, flag, label, keywords, virtual copies, corrected capture time (as the sync always did: per
//! group the newer state wins), the own develop settings (original and copies; newer than the library's state) and the
//! Lightroom data (`graineo:Lightroom…`, also of copies). Nothing is written to the photos' folders.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rusqlite::{params, OptionalExtension};

use crate::db::Db;
use crate::store;
use crate::foreign_label_map::Program;
use crate::foreign_sidecar::Owner;
use crate::meta_source::MetaSource;
use crate::text_fields::Own;
use crate::xmp::{Lightroom, ReadResult};

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// What was read for one file (outside the write lock): its sidecar and, through [`crate::meta_source`], the packets
/// that decide its marks.
#[derive(Clone)]
struct Content {
    /// the file's own sidecar (copies, capture time correction …) with the marks of the winning packets laid over it;
    /// `Missing` when the marks come from elsewhere only
    result: (ReadResult, Option<i64>),
    /// the file has a sidecar of its own (counted in the report)
    own_sidecar: bool,
    develop: Option<String>,
    lightroom: Lightroom,
    /// the label came from a sidecar written by another program: which one, and the sidecar's path (its foreign label
    /// is kept, `crate::foreign_store`)
    foreign: Option<(Program, PathBuf)>,
    /// the file that holds the marks of this file (the RAW of a pair, else the file itself)
    marks_file: i64,
    /// the choice this reading was made under (an explicit one lets the file's state replace what the library took from
    /// files or imports earlier, [`crate::sync::reconcile_file_read_for`])
    source: MetaSource,
    /// the packets of the group, for the time the library's state counts ([`crate::sync::reconcile_file_read_for`])
    known: Vec<crate::meta_source::Packet>,
    /// texts for this file's original: the sidecar's (for the RAW of a pair: the sidecars of the pair and the camera
    /// JPEG's own packet)
    texts: Vec<(crate::meta_fields::FieldId, String)>,
    /// the camera JPEG of a pair also fills the RAW's empty texts
    owner_texts: Vec<(crate::meta_fields::FieldId, String)>,
}

/// File of the library to read.
struct Item {
    id: i64,
    path: PathBuf,
    format: String,
}

/// Lower-case names of a folder's files (one directory listing per folder instead of one access per photo – NAS), and
/// the stems of its RAWs (for "a RAW beside it": before 0.108 every photo cloned the whole listing and went through
/// all names – quadratic per folder, minutes for a flat folder of 20 000 photos).
#[derive(Default)]
pub(crate) struct Listings(HashMap<PathBuf, Option<Listing>>);

struct Listing {
    names: HashSet<String>,
    raw_stems: HashSet<String>,
}

impl Listings {
    fn of(&mut self, dir: &Path) -> Option<&Listing> {
        self.0
            .entry(dir.to_path_buf())
            .or_insert_with(|| {
                let names: HashSet<String> = std::fs::read_dir(dir).ok()?.flatten().map(|e| crate::nfc(&e.file_name().to_string_lossy()).to_lowercase()).collect();
                let raw_stems = names.iter().filter(|x| crate::format_from_extension(x).is_some_and(crate::is_raw)).filter_map(|x| Path::new(x).file_stem().map(|s| s.to_string_lossy().into_owned())).collect();
                Some(Listing { names, raw_stems })
            })
            .as_ref()
    }

    /// Is a file of this (lower-case) name in folder `dir`? `None`: the folder could not be listed.
    pub(crate) fn has(&mut self, dir: &Path, lower_name: &str) -> Option<bool> {
        let n = crate::nfc(lower_name).to_lowercase();
        self.of(dir).map(|l| l.names.contains(&n))
    }
}

/// The folder of a photo as listed, with what the readers ask of it.
struct Place<'a> {
    dir: PathBuf,
    listing: Option<&'a Listing>,
    /// a RAW of the same name lies beside (only for a file that is no RAW)
    raw: bool,
}

impl Place<'_> {
    /// Is there a file `p`? From the listing for the photo's own folder (no access per photo); elsewhere (Apple Photos)
    /// ask the disk.
    fn exists(&self, p: &Path) -> bool {
        if p.parent() == Some(self.dir.as_path()) {
            let n = p.file_name().map(|n| crate::nfc(&n.to_string_lossy()).to_lowercase()).unwrap_or_default();
            self.listing.is_some_and(|l| l.names.contains(&n))
        } else {
            p.exists()
        }
    }
}

fn raw_beside(path: &Path, format: &str, listing: Option<&Listing>) -> bool {
    if crate::is_raw(format) {
        return false;
    }
    let stem = path.file_stem().map(|s| crate::nfc(&s.to_string_lossy()).to_lowercase()).unwrap_or_default();
    listing.is_some_and(|l| l.raw_stems.contains(&stem))
}

/// The folder of `it` listed (once per folder). `None`: it could not be listed right now (network drop, permissions) –
/// nothing is known, the photo must not count as read.
fn place_of<'a>(it: &Item, lists: &'a mut Listings) -> Option<Place<'a>> {
    let dir = it.path.parent().map(Path::to_path_buf).unwrap_or_default();
    // photos of Apple Photos: their sidecar lives in graineo's data folder – never list the Photos library
    let apple = crate::apple_photos::uuid_from_path(&it.path).is_some();
    let listing = if apple { None } else { Some(lists.of(&dir)?) };
    let raw = raw_beside(&it.path, &it.format, listing);
    Some(Place { dir, listing, raw })
}

/// Read what decides the metadata of a photo: its sidecar, the packet inside it and, for a RAW+JPEG pair, those of the
/// other half ([`crate::meta_source::gather`]), resolved under `fixed` (a choice given for this reading) or else the choice
/// remembered for the photos' first reading. Inner `None`: nothing there. Outer `None`: the photo's folder could not be
/// listed right now.
fn read_one(db: &Db, it: &Item, lists: &mut Listings, fixed: Option<MetaSource>, pending: bool) -> Option<(bool, Option<Content>)> {
    let place = place_of(it, lists)?;
    Some((place.raw, read_listed(db, it, &place, fixed, pending)))
}

/// `pending`: some import left a choice for its photos ([`crate::meta_source::pending_exists`]).
fn read_listed(db: &Db, it: &Item, place: &Place, fixed: Option<MetaSource>, pending: bool) -> Option<Content> {
    let g = crate::meta_source::gather(db, it.id, &it.path, &it.format, place.raw, &|p| place.exists(p));
    // the remembered choice of an import is used up by the first reading of any file of the group
    let remembered = if pending { crate::meta_source::pending_choice(&db.conn, &it.path, &g.files()) } else { MetaSource::default() };
    let source = fixed.unwrap_or(remembered);
    let resolved = g.resolve(source);
    let own = g.sidecar_of(it.id);
    let default_values = || crate::xmp::Values::default();
    let owner_texts = g.owner_texts();
    let own_texts = if g.owner == it.id { owner_texts.clone() } else { g.texts_of_file(it.id) };
    let result = match (own, resolved.is_empty()) {
        (Some(p), _) if p.values.is_some() => (ReadResult::Ok(resolved.over(p.values.clone().unwrap_or_else(default_values))), p.mtime),
        (Some(p), true) => (ReadResult::Broken, p.mtime),
        (Some(p), false) => (ReadResult::Ok(resolved.over(default_values())), p.mtime),
        (None, false) => (ReadResult::Ok(resolved.over(default_values())), None),
        (None, true) if owner_texts.is_empty() && own_texts.is_empty() => return None,
        // nothing but texts to take over (the camera JPEG's own for a RAW)
        (None, true) => (ReadResult::Missing, None),
    };
    let text = own.and_then(|p| p.text.as_deref());
    let own_path = own.map(|p| p.origin.path().to_path_buf());
    // the foreign label is kept only when this sidecar is where the rating came from
    let foreign = match (text.map(crate::foreign_sidecar::owner), own_path) {
        (Some(Owner::Foreign(p)), Some(xp)) if resolved.rating_from.as_ref().is_some_and(|o| o.path() == xp) => Some((p, xp)),
        _ => None,
    };
    Some(Content {
        own_sidecar: own.is_some(),
        develop: text.and_then(crate::xmp::develop_from_text),
        lightroom: text.map(|t| crate::xmp::lightroom_from_text(t).for_image(&it.path)).unwrap_or_default(),
        foreign,
        marks_file: g.owner,
        source,
        known: g.packets.iter().map(|(_, p)| p.clone()).collect(),
        texts: own_texts,
        owner_texts: if g.owner == it.id { Vec::new() } else { owner_texts },
        result,
    })
}

/// Rating, label and keywords that win for a photo ("Metadaten neu einlesen", `crate::metadata_reread`): the marks of
/// the group of the photo under `pref`. Outer `None`: the folder could not be listed; inner `None`: nothing to read.
pub(crate) fn sidecar_values(db: &Db, file: i64, path: &Path, format: &str, lists: &mut Listings, pref: MetaSource) -> Option<Option<crate::xmp::Values>> {
    let it = Item { id: file, path: path.to_path_buf(), format: format.to_string() };
    let place = place_of(&it, lists)?;
    let g = crate::meta_source::gather(db, it.id, &it.path, &it.format, place.raw, &|p| place.exists(p));
    let r = g.resolve(pref);
    Some((!r.is_empty()).then_some(r.values))
}

/// The label text of the sidecar beside a photo when another program wrote it: (program, sidecar path, text).
/// Outer `None`: the folder could not be listed right now; inner `None`: no foreign sidecar or no label in it.
pub(crate) fn foreign_label_beside(path: &Path, format: &str, lists: &mut Listings) -> Option<Option<(Program, PathBuf, String)>> {
    let it = Item { id: 0, path: path.to_path_buf(), format: format.to_string() };
    let place = place_of(&it, lists)?;
    let packet = crate::meta_source::sidecar_of(&it.path, &it.format, place.raw, &|p| place.exists(p)).and_then(|xp| crate::meta_source::sidecar_packet(&xp));
    Some(packet.and_then(|p| {
        let Owner::Foreign(program) = crate::foreign_sidecar::owner(p.text.as_deref()?) else { return None };
        let text = p.values?.label_text?;
        Some((program, p.origin.path().to_path_buf(), text))
    }))
}

/// Fill the texts of the original of `file` that were never set from `texts` (first value per field; own values stay, an
/// emptied field stays empty). The value `""` is a text emptied in graineo ([`crate::xmp::CLEARED`]).
fn fill_texts(db: &Db, file: i64, texts: &[(crate::meta_fields::FieldId, String)], taken: &mut Vec<&'static str>) -> R<()> {
    let Some(image) = db.conn.query_row("SELECT id FROM image WHERE file=?1 AND copy IS NULL", [file], |r| r.get::<_, i64>(0)).ok() else { return Ok(()) };
    // filling a text is no change made in graineo: `image.changed` (which says "the rating is the user's own") stays
    let changed: Option<i64> = db.conn.query_row("SELECT changed FROM image WHERE id = ?1", [image], |r| r.get(0)).map_err(f)?;
    let mut filled = false;
    for (id, v) in texts {
        if crate::text_fields::own(&db.conn, image, *id) == Own::Unset {
            crate::text_fields::put_quiet(&db.conn, image, *id, &Own::from_stored(Some(v.clone())))?;
            taken.push("Texte");
            filled = true;
        }
    }
    if filled {
        db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", params![image, changed]).map_err(f)?;
    }
    Ok(())
}

/// What was taken over from one file (field groups).
fn apply(db: &Db, it: &Item, raw: bool, c: Content) -> R<Vec<&'static str>> {
    let mut taken = Vec::new();
    // ratings, keywords, copies, capture time: as the sync always did (newer group wins); nothing is written to disk
    let copies_json = match &c.result.0 {
        ReadResult::Ok(w) => Some(w.copies_json.clone()),
        _ => None,
    };
    let t_file = c.result.1.unwrap_or(0);
    let foreign_label = match (&c.foreign, &c.result.0) {
        (Some((program, sidecar)), ReadResult::Ok(w)) => w.label_text.clone().map(|t| (*program, sidecar.clone(), t, (!w.label_unmapped).then_some(w.label))),
        _ => None,
    };
    let e = crate::sync::reconcile_file_read_for(db, it.id, &it.path, &it.format, raw, false, c.result, c.source, &c.known)?;
    // the label text of another program's sidecar is kept as it is (never lost); `applied` only when this reading set it
    if let Some((program, sidecar, text, label)) = foreign_label {
        if let Some(image) = db.conn.query_row("SELECT id FROM image WHERE file=?1 AND copy IS NULL", [c.marks_file], |r| r.get::<_, i64>(0)).optional().map_err(f)? {
            let applied = label.filter(|_| e.from_file.contains(&"Bewertung"));
            crate::foreign_store::record_sidecar_label(&db.conn, image, program, &sidecar.to_string_lossy(), &text, applied)?;
        }
    }
    taken.extend(e.from_file);
    // title, description, creator, copyright: only where the library has none (own values stay); the camera JPEG of a
    // pair fills what the RAW lacks
    fill_texts(db, it.id, &c.texts, &mut taken)?;
    if c.marks_file != it.id {
        fill_texts(db, c.marks_file, &c.owner_texts, &mut taken)?;
    }
    let Some(copies_json) = copies_json else { return Ok(taken) };
    let conn = &db.conn;
    let cur = store::get(conn, it.id, None).map_err(f)?;
    if let Some(d) = &c.develop {
        if Some(d) != cur.settings.as_ref() && t_file >= cur.settings_time.unwrap_or(0) {
            store::put_settings(conn, it.id, None, Some(d), t_file).map_err(f)?;
            taken.push("Entwicklung");
        }
    }
    if !c.lightroom.is_empty() && c.lightroom != cur.lightroom {
        store::put_lightroom(conn, it.id, None, &c.lightroom).map_err(f)?;
        taken.push("Lightroom");
    }
    for k in crate::sidecar::read_copies(copies_json.as_deref()) {
        // only copies the library has (a copy deleted in the library is not brought back by an old sidecar)
        let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM image WHERE file=?1 AND copy=?2)", params![it.id, k.name], |r| r.get(0)).map_err(f)?;
        if !exists {
            continue;
        }
        let cur = store::get(conn, it.id, Some(&k.name)).map_err(f)?;
        if let Some(sv) = &k.settings {
            let j = sv.to_string();
            let same = cur.settings.as_deref().and_then(|x| serde_json::from_str::<serde_json::Value>(x).ok()).as_ref() == Some(sv);
            if !same && t_file >= cur.settings_time.unwrap_or(0) {
                store::put_settings(conn, it.id, Some(&k.name), Some(&j), t_file).map_err(f)?;
                taken.push("Entwicklung (Kopie)");
            }
        }
        let lr = Lightroom { develop: k.lightroom.clone(), orientation: k.lightroom_orientation.clone(), ..Default::default() };
        if !lr.is_empty() && lr != cur.lightroom {
            store::put_lightroom(conn, it.id, Some(&k.name), &lr).map_err(f)?;
            taken.push("Lightroom (Kopie)");
        }
    }
    Ok(taken)
}

fn items(db: &Db, sql: &str, p: impl rusqlite::Params) -> R<Vec<Item>> {
    let mut st = db.conn.prepare(sql).map_err(f)?;
    let r = st.query_map(p, |r| Ok(Item { id: r.get(0)?, path: PathBuf::from(r.get::<_, String>(1)?), format: r.get(2)? })).map_err(f)?.flatten().collect();
    Ok(r)
}

pub(crate) const ITEM_SQL: &str = "SELECT d.id, s.path || o.path || d.name, d.format FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root";

/// Root folders reachable right now (ids as SQL list).
pub(crate) fn reachable_roots(db: &Db) -> R<String> {
    let mut st = db.conn.prepare("SELECT id, path FROM root_folder").map_err(f)?;
    let v: Vec<(i64, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?.flatten().collect();
    Ok(v.into_iter().filter(|(_, p)| crate::location::root_reachable(p)).map(|(i, _)| i.to_string()).collect::<Vec<_>>().join(","))
}

/// Counts of a reading run.
#[derive(Debug, Default, Clone)]
pub struct Report {
    /// photos looked at
    pub files: usize,
    /// of these with a sidecar
    pub sidecars: usize,
    /// sidecars from which something was taken over
    pub taken: usize,
    pub develop: usize,
    pub lightroom: usize,
    pub ratings: usize,
    pub broken: usize,
    /// location not reachable: comes later
    pub unreachable: usize,
    pub errors: usize,
    /// DxO/Nikon sidecars read beside the photos (`crate::foreign_beside`)
    pub foreign: usize,
    pub cancelled: bool,
    pub duration_ms: u128,
    pub log: Vec<String>,
}

impl Report {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "photos": self.files,
            "sidecars": self.sidecars,
            "taken": self.taken,
            "develop": self.develop,
            "lightroom": self.lightroom,
            "ratings": self.ratings,
            "broken": self.broken,
            "unreachable": self.unreachable,
            "errors": self.errors,
            "foreign": self.foreign,
            "cancelled": self.cancelled,
            "duration_ms": self.duration_ms,
        })
    }
}

/// Read and take over a block of files (disk first, without lock; then one short transaction). `mark`: remember the
/// files as read (`file.xmp_read`).
fn block(db: &Db, list: &[Item], mark: bool, lists: &mut Listings, r: &mut Report, fixed: Option<MetaSource>) -> R<()> {
    let pending = crate::meta_source::pending_exists(&db.conn);
    let read: Vec<Option<(bool, Option<Content>)>> = list.iter().map(|it| read_one(db, it, lists, fixed, pending)).collect();
    let beside: Vec<Vec<crate::foreign_beside::Beside>> = list.iter().map(|it| crate::foreign_beside::read(&it.path, lists)).collect();
    let before = r.clone();
    *r = db.write_block(|_, _| -> R<Report> {
    let mut r = before.clone();
    for ((it, got), beside) in list.iter().zip(read.iter().cloned()).zip(&beside) {
        let Some((raw, c)) = got else {
            // folder not readable right now: not marked, comes again when it is
            r.unreachable += 1;
            continue;
        };
        r.files += 1;
        if !beside.is_empty() {
            match crate::foreign_beside::record(&db.conn, it.id, beside) {
                Ok(n) => r.foreign += n,
                Err(e) => {
                    r.errors += 1;
                    r.log.push(format!("Fehler: {}: {e}", it.path.display()));
                }
            }
        }
        if let Some(c) = c {
            r.sidecars += c.own_sidecar as usize;
            if matches!(c.result.0, ReadResult::Broken) {
                r.broken += 1;
                if r.log.len() < 2000 {
                    r.log.push(format!("nicht lesbar: {}", it.path.display()));
                }
            }
            match apply(db, it, raw, c) {
                Ok(t) if !t.is_empty() => {
                    r.taken += 1;
                    r.develop += t.iter().any(|g| g.starts_with("Entwicklung")) as usize;
                    r.lightroom += t.iter().any(|g| g.starts_with("Lightroom")) as usize;
                    r.ratings += t.iter().any(|g| !g.starts_with("Entwicklung") && !g.starts_with("Lightroom")) as usize;
                    if r.log.len() < 2000 {
                        r.log.push(format!("{}: {}", it.path.display(), t.join(", ")));
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    r.errors += 1;
                    r.log.push(format!("Fehler: {}: {e}", it.path.display()));
                }
            }
        }
        // the choice an import left for this photo is used up by its reading (in this transaction)
        if pending {
            crate::meta_source::forget(&db.conn, &it.path);
        }
        if mark {
            db.conn.execute("UPDATE file SET xmp_read = 1 WHERE id = ?1", [it.id]).map_err(f)?;
        }
    }
    Ok(r)
    })?;
    Ok(())
}

/// Read the sidecars of these files now (also the ones read before), if their location is reachable, and mark them read.
pub fn import_files(db: &Db, files: &[i64]) -> R<Report> {
    let mut r = Report::default();
    let roots = reachable_roots(db)?;
    if roots.is_empty() || files.is_empty() {
        r.unreachable = files.len();
        return Ok(r);
    }
    let ids = files.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    // driven by the ids (CROSS JOIN keeps `file` outermost, `+` keeps the root list from choosing an index): with the
    // statistics of `PRAGMA optimize` SQLite otherwise walked every file of the root folder for each block of 500 ids –
    // quadratic in a large new folder (60 000 photos: minutes instead of seconds after "+")
    let list = items(
        db,
        &format!("SELECT d.id, s.path || o.path || d.name, d.format FROM file d CROSS JOIN folder o ON o.id = d.folder CROSS JOIN root_folder s ON s.id = o.root WHERE d.id IN ({ids}) AND +o.root IN ({roots}) AND d.format <> 'VIDEO'"),
        [],
    )?;
    r.unreachable = files.len() - list.len();
    let mut lists = Listings::default();
    block(db, &list, true, &mut lists, &mut r, None)?;
    // videos have no sidecar of ours: nothing to read
    db.conn.execute(&format!("UPDATE file SET xmp_read = 1 WHERE id IN ({ids}) AND format = 'VIDEO'"), []).map_err(f)?;
    Ok(r)
}

/// Photos whose sidecar has not been read yet (all locations).
pub fn unread_count(conn: &rusqlite::Connection) -> usize {
    conn.query_row("SELECT count(*) FROM file WHERE xmp_read IS NULL", [], |r| r.get::<_, i64>(0)).map(|n| n as usize).unwrap_or(0)
}

/// Read up to `max` unread sidecars of reachable locations (from the start, see [`import_unread_after`]).
pub fn import_unread(db: &Db, max: usize, pause: &dyn Fn()) -> R<Report> {
    import_unread_after(db, max, &mut 0, pause)
}

/// Read up to `max` unread sidecars of reachable locations, files after the id `*after` (moves `*after` on; folders that
/// cannot be listed right now are skipped and stay unread). Returns the report of this step (`files + unreachable == 0`:
/// nothing left that is reachable now). `pause` is called before every block.
pub fn import_unread_after(db: &Db, max: usize, after: &mut i64, pause: &dyn Fn()) -> R<Report> {
    let mut r = Report::default();
    let t0 = sysdirs::clock::Instant::now();
    let roots = reachable_roots(db)?;
    // videos: nothing to read (looked for first: ordinarily there are none and nothing is written)
    if db.conn.query_row("SELECT EXISTS(SELECT 1 FROM file WHERE xmp_read IS NULL AND format = 'VIDEO')", [], |r| r.get(0)).map_err(f)? {
        db.conn.execute("UPDATE file SET xmp_read = 1 WHERE xmp_read IS NULL AND format = 'VIDEO'", []).map_err(f)?;
    }
    if roots.is_empty() {
        return Ok(r);
    }
    // one listing per folder serves its photos (the listings are kept for the whole step)
    let list = items(db, &format!("{ITEM_SQL} WHERE d.xmp_read IS NULL AND o.root IN ({roots}) AND d.id > ?1 ORDER BY d.id LIMIT {max}"), [*after])?;
    if let Some(last) = list.last() {
        *after = last.id;
    }
    let mut lists = Listings::default();
    for chunk in list.chunks(100) {
        pause();
        block(db, chunk, true, &mut lists, &mut r, None)?;
    }
    r.duration_ms = t0.elapsed().as_millis();
    Ok(r)
}

/// State of the background reading for the status line: (done, total) while it runs.
pub static PROGRESS_DONE: AtomicUsize = AtomicUsize::new(0);
pub static PROGRESS_TOTAL: AtomicUsize = AtomicUsize::new(0);
static WAKE_IMPORT: AtomicBool = AtomicBool::new(false);

/// Ask the background reading to look for unread sidecars now (after an import, a sync or a rebuild).
pub fn wake() {
    WAKE_IMPORT.store(true, Ordering::SeqCst);
}

/// Background reading progress for the status line (`Some((done, total))` while sidecars are being read).
pub fn progress() -> Option<(usize, usize)> {
    let t = PROGRESS_TOTAL.load(Ordering::Relaxed);
    (t > 0).then(|| (PROGRESS_DONE.load(Ordering::Relaxed).min(t), t))
}

static IMPORT_STARTED: std::sync::Once = std::sync::Once::new();

/// Start reading unread sidecars in the background (once per process): lowest priority, blocks of 100 photos,
/// `pause` before every block (the app passes its "wait while the user works"). Looks again every minute (a location
/// may be back) or after [`wake`].
pub fn start_background_import(db_path: PathBuf, pause: fn()) {
    IMPORT_STARTED.call_once(move || {
        let _ = std::thread::Builder::new().name("begleitdateien-einlesen".into()).spawn(move || {
            pools::platform::background_priority();
            let mut last_look = None::<sysdirs::clock::Instant>;
            let mut db: Option<Db> = None;
            loop {
                let due = WAKE_IMPORT.swap(false, Ordering::SeqCst) || last_look.is_none_or(|t: sysdirs::clock::Instant| t.elapsed() >= std::time::Duration::from_secs(60));
                if !due || !db_path.exists() {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    continue;
                }
                last_look = Some(sysdirs::clock::Instant::now());
                if db.is_none() {
                    db = Db::open(&db_path).ok();
                }
                let Some(d) = db.as_ref() else { continue };
                let open = unread_count(&d.conn);
                if open == 0 {
                    continue;
                }
                PROGRESS_DONE.store(0, Ordering::Relaxed);
                PROGRESS_TOTAL.store(open, Ordering::Relaxed);
                let t0 = sysdirs::clock::Instant::now();
                let mut total = Report::default();
                let mut after = 0;
                loop {
                    let Some(piece) = crate::upkeep::wait_for(crate::upkeep::Chore::Sidecars, &crate::upkeep::stopping) else { break };
                    match import_unread_after(d, 500, &mut after, &|| {
                        pause();
                        piece.next(&crate::upkeep::stopping);
                    }) {
                        Ok(r) if r.files + r.unreachable > 0 => {
                            PROGRESS_DONE.fetch_add(r.files, Ordering::Relaxed);
                            total.files += r.files;
                            total.sidecars += r.sidecars;
                            total.taken += r.taken;
                            total.develop += r.develop;
                            total.lightroom += r.lightroom;
                            total.errors += r.errors;
                        }
                        Ok(_) => break,
                        Err(e) => {
                            eprintln!("reading sidecars: {e}");
                            break;
                        }
                    }
                }
                PROGRESS_TOTAL.store(0, Ordering::Relaxed);
                if total.files > 0 {
                    total.duration_ms = t0.elapsed().as_millis();
                    eprintln!("sidecars read into the library: {}", total.json());
                    // the queued sidecar writes of these files may go now
                    crate::store::start_writer_round();
                }
            }
        });
    });
}

/// "Begleitdateien einlesen …": read every sidecar of the reachable locations again and take over what is newer
/// than the library's state (changes by other programs). `progress(done, total)` now and then; `cancel` stops after
/// the current block. `source`: which source wins where a photo has more than one ([`MetaSource`]: the newer, the
/// photo's own packet or the XMP file; the default is the newer).
pub fn run(db: &Db, source: MetaSource, progress: &dyn Fn(usize, usize), cancel: &AtomicBool) -> R<Report> {
    let t0 = sysdirs::clock::Instant::now();
    let mut r = Report::default();
    let roots = reachable_roots(db)?;
    let all: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE format <> 'VIDEO'", [], |r| r.get(0)).map_err(f)?;
    let list = if roots.is_empty() { Vec::new() } else { items(db, &format!("{ITEM_SQL} WHERE o.root IN ({roots}) AND d.format <> 'VIDEO' ORDER BY d.folder, d.id"), [])? };
    r.unreachable = (all as usize).saturating_sub(list.len());
    let total = list.len();
    let mut lists = Listings::default();
    for (i, chunk) in list.chunks(200).enumerate() {
        progress(i * 200, total);
        if cancel.load(Ordering::Relaxed) {
            r.cancelled = true;
            break;
        }
        block(db, chunk, true, &mut lists, &mut r, Some(source))?;
        // folder listings are only needed while their photos come (ordered by folder)
        if lists.0.len() > 64 {
            lists.0.clear();
        }
    }
    progress(total, total);
    r.duration_ms = t0.elapsed().as_millis();
    Ok(r)
}

/// Write the protocol of a run to the reports folder (`sidecar-import-<time>.txt`). Returns its path.
pub fn save_protocol(r: &Report) -> Option<PathBuf> {
    let dir = crate::data_dir().join("reports");
    std::fs::create_dir_all(&dir).ok()?;
    let p = dir.join(format!("sidecar-import-{}.txt", crate::now()));
    let mut t = serde_json::to_string_pretty(&r.json()).unwrap_or_default();
    t.push('\n');
    for l in &r.log {
        t.push_str(l);
        t.push('\n');
    }
    crate::files::write_atomic(&p, t.as_bytes()).ok()?;
    Some(p)
}

/// Mark files as read without reading (e.g. files created by the app itself that cannot have a sidecar yet).
pub fn mark_read(db: &Db, files: &[i64]) -> R<()> {
    for f_ in files {
        db.conn.execute("UPDATE file SET xmp_read = 1 WHERE id = ?1", params![f_]).map_err(f)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder that cannot be listed right now (network drop, permissions) must not mark its photos as read.
    #[cfg(unix)]
    #[test]
    fn unreadable_folder_stays_unread() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("graineo-xmpread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("fotos").join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("a.jpg"), b"x").unwrap();
        std::fs::write(sub.join("a.xmp"), b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"3\"/></rdf:RDF></x:xmpmeta>").unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        let root = format!("{}/", dir.join("fotos").display());
        db.conn.execute("INSERT INTO root_folder(path, name, origin) VALUES(?1, 'fotos', 'own')", [&root]).unwrap();
        let s: i64 = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO folder(root, path) VALUES(?1, 'sub/')", [s]).unwrap();
        let o: i64 = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO file(folder, name, format, status) VALUES(?1, 'a.jpg', 'JPG', 0)", [o]).unwrap();
        db.conn.execute("UPDATE file SET xmp_read = NULL", []).unwrap();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
        let listable = std::fs::read_dir(&sub).is_ok(); // running as root: permissions do not apply
        let r = import_unread(&db, 100, &|| {}).unwrap();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !listable {
            assert_eq!((r.files, r.unreachable), (0, 1));
            assert_eq!(unread_count(&db.conn), 1, "not marked while the folder was unreadable");
        }
        let r = import_unread(&db, 100, &|| {}).unwrap();
        assert_eq!(r.files, 1);
        assert_eq!(unread_count(&db.conn), 0);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reading a sidecar once takes over title, description, creator and copyright, but never over a value set in
    /// graineo.
    #[test]
    fn sidecar_texts_fill_only_empty_fields() {
        use crate::meta_fields::FieldId;
        let dir = std::env::temp_dir().join(format!("graineo-xmptexts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("fotos");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("a.jpg"), b"x").unwrap();
        std::fs::write(sub.join("a.xmp"), "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:creator><rdf:Seq><rdf:li>Aus XMP</rdf:li></rdf:Seq></dc:creator><dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Titel XMP</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>").unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        let root = format!("{}/", sub.display());
        db.conn.execute("INSERT INTO root_folder(path, name, origin) VALUES(?1, 'fotos', 'own')", [&root]).unwrap();
        let s: i64 = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO folder(root, path) VALUES(?1, '')", [s]).unwrap();
        let o: i64 = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO file(folder, name, format, status) VALUES(?1, 'a.jpg', 'JPG', 0)", [o]).unwrap();
        let file = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
        let image = db.conn.last_insert_rowid();
        crate::text_fields::set(&db.conn, &[image], FieldId::Title, Some("Eigener Titel")).unwrap();
        db.conn.execute("UPDATE file SET xmp_read = NULL", []).unwrap();
        import_unread(&db, 100, &|| {}).unwrap();
        assert_eq!(crate::text_fields::get(&db.conn, image, FieldId::Creator).as_deref(), Some("Aus XMP"));
        assert_eq!(crate::text_fields::get(&db.conn, image, FieldId::Title).as_deref(), Some("Eigener Titel"), "own value stays");
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn xmp_rating(n: u8) -> String {
        format!("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:darktable=\"http://darktable.sf.net/\" xmp:Rating=\"{n}\" darktable:xmp_version=\"5\"/></rdf:RDF></x:xmpmeta>")
    }

    /// `NAME.EXT.xmp` (darktable, Capture One) is read when `NAME.xmp` is missing; with both, `NAME.xmp` alone counts.
    /// The writer then uses the existing `NAME.EXT.xmp` instead of creating a second file.
    #[test]
    fn ext_form_sidecar_read_when_stem_form_missing() {
        let dir = std::env::temp_dir().join(format!("graineo-xmpext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("fotos");
        std::fs::create_dir_all(&sub).unwrap();
        for n in ["a.nef", "b.nef"] {
            std::fs::write(sub.join(n), b"x").unwrap();
        }
        std::fs::write(sub.join("a.nef.xmp"), xmp_rating(4)).unwrap();
        std::fs::write(sub.join("b.nef.xmp"), xmp_rating(5)).unwrap();
        std::fs::write(sub.join("b.xmp"), xmp_rating(2)).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        let root = format!("{}/", sub.display());
        db.conn.execute("INSERT INTO root_folder(path, name, origin) VALUES(?1, 'fotos', 'own')", [&root]).unwrap();
        let s: i64 = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO folder(root, path) VALUES(?1, '')", [s]).unwrap();
        let o: i64 = db.conn.last_insert_rowid();
        let mut images = Vec::new();
        for n in ["a.nef", "b.nef"] {
            db.conn.execute("INSERT INTO file(folder, name, format, status) VALUES(?1, ?2, 'NEF', 0)", rusqlite::params![o, n]).unwrap();
            let file = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
            images.push(db.conn.last_insert_rowid());
        }
        db.conn.execute("UPDATE file SET xmp_read = NULL", []).unwrap();
        import_unread(&db, 100, &|| {}).unwrap();
        let stars = |i: i64| db.conn.query_row("SELECT stars FROM image WHERE id = ?1", [i], |r| r.get::<_, Option<i64>>(0)).unwrap();
        assert_eq!(stars(images[0]), Some(4), "NAME.EXT.xmp read when NAME.xmp is missing");
        assert_eq!(stars(images[1]), Some(2), "NAME.xmp wins when both exist");
        assert_eq!(crate::sidecar::path(&sub.join("a.nef"), "NEF", false), sub.join("a.nef.xmp"), "writer keeps the existing file");
        assert_eq!(crate::sidecar::path(&sub.join("b.nef"), "NEF", false), sub.join("b.xmp"));
        assert_eq!(crate::sidecar::path(&sub.join("c.nef"), "NEF", false), sub.join("c.xmp"), "new sidecars keep the NAME.xmp form");
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
