//! Sync library ↔ disk. Read-only (`read_dir`, `stat`, small sidecars);
//! writes only into the own database.
//!
//! Per root folder:
//! - root folder not reachable (e.g. volume `/Volumes/Data` not mounted) → all its
//!   files "volume missing" (state 2), nothing is removed.
//! - known folders: files present (0) or missing (1); size and modification time are
//!   updated (the preview cache key is derived from them).
//! - new image files in known folders are added, and so are new folders, in own and Lightroom root folders alike
//!   (folder model, [`crate::folder_model`]): a folder in the library is whole, with every subfolder. Not walked into:
//!   excluded folders and the subfolders of a selection ([`crate::manage::PARTIAL`]); new files in a selection are
//!   only counted ([`Report::selection_new`], reported once, [`Report::selection_notice`]).
//! - X3F: as for any RAW, the sidecar is the XMP (`NAME.xmp`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use sysdirs::clock::Instant;

use rusqlite::params;
use serde_json::json;

use crate::db::Db;

/// Folder names that are never scanned (packages of other programs, own sidecar folders).
pub(crate) fn skip(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let lower = name.to_lowercase();
    // the system folders Windows keeps at the top of every drive: the Recycle Bin holds the deleted photos themselves
    if windows_system_folder(&lower) {
        return true;
    }
    // the cache of this app (a chosen place inside a library folder): its previews must never become photos
    if lower == crate::cache_location::FOLDER.to_lowercase() {
        return true;
    }
    [".graineopreviews", ".photoslibrary", ".lrdata", ".lrcat-data", ".cocatalog", ".lrlibrary", ".app", ".aplibrary", ".migratedphotolibrary", ".photolibrary", ".fcpbundle", ".imovielibrary", ".bundle"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// Windows system folders at the top of a drive (`$RECYCLE.BIN`, `System Volume Information`); `lower`: lower case.
pub fn windows_system_folder(lower: &str) -> bool {
    lower == "$recycle.bin" || lower == "system volume information"
}

/// Result of a sync.
#[derive(Debug, Default, Clone)]
pub struct Report {
    pub files_checked: usize,
    pub existing: usize,
    pub missing: usize,
    /// examples of missing files (at most 500)
    pub missing_list: Vec<String>,
    pub missing_per_folder: BTreeMap<String, usize>,
    /// root folders that are currently unreachable (path, files)
    pub offline: Vec<(String, usize)>,
    /// newly added files in known folders
    pub newly_added: usize,
    /// new files left out because their folder was only partly added ([`crate::manage::PARTIAL`])
    pub partial_skipped: usize,
    /// the same per selection folder (absolute path → new files there)
    pub selection_new: BTreeMap<String, usize>,
    /// of these, the folders whose count grew since the last notice (full sync of every root folder only): one line
    /// for the user, once per change ([`crate::folder_model::selection_notice`])
    pub selection_notice: BTreeMap<String, usize>,
    pub new_per_format: BTreeMap<String, usize>,
    /// folders with images the library does not know (only reported): path → images
    pub unknown_folders: BTreeMap<String, usize>,
    pub sidecar_imported: usize,
    /// sidecar files (RAW+JPEG) according to Lightroom – on disk, but not an image of their own
    pub sidecars: usize,
    /// sidecars rewritten from the library (were missing/broken)
    pub sidecar_new: usize,
    pub sidecar_broken: usize,
    /// field groups taken over from sidecars or written into them
    pub from_sidecar: usize,
    pub in_sidecar: usize,
    /// would have to be written, but writing is off
    pub sidecar_would: usize,
    pub sidecar_list: Vec<String>,
    /// files moved in the Finder, relinked
    pub relinked: usize,
    pub linked_list: Vec<String>,
    pub conflicts: Vec<String>,
    /// waiting sidecar writes (location was unreachable) done now: written / merged with a sidecar changed elsewhere
    pub pending_written: usize,
    pub pending_merged: usize,
    /// still waiting (location unreachable or original not there)
    pub pending_waiting: usize,
    pub duration_ms: u128,
    /// time of the read phase over the disk (listing and `stat`, pauses included)
    pub list_ms: u128,
    /// time spent yielding to the foreground ([`Options::pause`]) during the read phase
    pub pause_ms: u128,
    pub run: i64,
    /// quick sync ([`Depth::Quick`])
    pub quick: bool,
    /// folders listed (`read_dir`)
    pub folders_listed: usize,
    /// of those unchanged since the last run (no `stat` per file)
    pub folders_unchanged: usize,
    /// files whose state changed in this run (present / missing / volume missing): the views must reload even if
    /// no file was added or lost, e.g. after a network drive was connected again (state 2 → 0)
    pub status_changed: usize,
    /// present files whose size or time differs from the last run (overwritten in place, saved again)
    pub files_changed: usize,
    /// folders (root folders included) the system refused to read (macOS privacy: network volumes or files and folders
    /// not allowed for graineo); their files keep their state
    pub denied: Vec<String>,
    /// files whose size and time were read (`stat`)
    pub files_stat: usize,
    /// new folders held back until the user decides ([`crate::held_folders`]): folders and photos in them
    pub held_folders: usize,
    pub held_images: usize,
    /// something held the user has not seen yet: the interface asks
    pub held_unseen: bool,
}

impl Report {
    pub fn json(&self) -> serde_json::Value {
        json!({
            "files_checked": self.files_checked,
            "existing": self.existing,
            "missing": self.missing,
            "missing_list": self.missing_list,
            "missing_per_folder": self.missing_per_folder,
            "offline": self.offline.iter().map(|(p, n)| json!({"path": p, "files": n})).collect::<Vec<_>>(),
            "newly_added": self.newly_added,
            "partial_skipped": self.partial_skipped,
            "selection_new": self.selection_new,
            "selection_notice": self.selection_notice,
            "new_per_format": self.new_per_format,
            "unknown_folders": self.unknown_folders,
            "unknown_folders_images": self.unknown_folders.values().sum::<usize>(),
            "sidecar_imported": self.sidecar_imported,
            "sidecars": self.sidecars,
            "sidecar_new": self.sidecar_new,
            "sidecar_broken": self.sidecar_broken,
            "from_sidecar": self.from_sidecar,
            "in_sidecar": self.in_sidecar,
            "sidecar_would": self.sidecar_would,
            "sidecar_list": self.sidecar_list,
            "relinked": self.relinked,
            "linked_list": self.linked_list,
            "conflicts": self.conflicts,
            "pending_written": self.pending_written,
            "pending_merged": self.pending_merged,
            "pending_waiting": self.pending_waiting,
            "duration_ms": self.duration_ms,
            "list_ms": self.list_ms,
            "pause_ms": self.pause_ms,
            "quick": self.quick,
            "folders_listed": self.folders_listed,
            "folders_unchanged": self.folders_unchanged,
            "files_stat": self.files_stat,
            "status_changed": self.status_changed,
            "files_changed": self.files_changed,
            "denied": self.denied,
            "held_folders": self.held_folders,
            "held_images": self.held_images,
            "held_unseen": self.held_unseen,
        })
    }
}

#[derive(Clone)]
struct DbFile {
    id: i64,
    size: Option<i64>,
    mtime: Option<i64>,
    status: i64,
    /// Lightroom sidecar extensions (RAW+JPEG: "JPG"); such files are not an image of their own
    sidecar: Option<String>,
}

/// How thoroughly a sync looks at the disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// Size and modification time of every file are read (`stat`): on request ("Bibliothek prüfen", Lightroom import,
    /// adding a folder) and once a day ([`full_due`]).
    Full,
    /// Every folder is listed and its names compared with the library (new, missing, moved files are always found).
    /// Size and time of the files are only read where the folder changed since the last run (modification time or
    /// number of entries differ, see [`folder_unchanged`]), and for files the library has as missing/offline.
    Quick,
}

/// Settings of a sync run ([`run`]).
pub struct Options<'a> {
    pub depth: Depth,
    /// overrides once the setting "write sidecars" (see [`reconcile_with`])
    pub write_now: Option<bool>,
    /// text of the current step
    pub progress: &'a dyn Fn(&str),
    /// folders done / expected (at most every 250 ms)
    pub count: &'a dyn Fn(usize, usize),
    /// called before the files of a changed folder are looked at (never for unchanged folders): a run in the
    /// background yields here to the foreground (`crate::foreground::Yield`)
    pub pause: &'a dyn Fn(),
    /// hold back new folders with more than [`crate::held_folders::THRESHOLD`] photos instead of taking them in
    /// (automatic sync, "Bibliothek prüfen"); the user is asked ([`crate::held_folders`])
    pub ask_large: bool,
    /// set by the owner of the run when it goes away (app quitting, test app dropped): the run stops before the next
    /// folder and returns [`STOPPED`]. Only the walk over the disk stops; what it has read so far is saved (except
    /// "missing"), so the next run continues where this one stopped. Once the final changes are being written the run
    /// finishes (short blocks, then relinking moved files).
    pub stop: Option<&'a std::sync::atomic::AtomicBool>,
}

/// Error of a run stopped through [`Options::stop`] before it wrote anything.
pub const STOPPED: &str = "sync stopped";

impl Options<'_> {
    fn stopped(&self) -> bool {
        self.stop.is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed))
    }
}

/// Sync all root folders (or only one), checking every file ([`Depth::Full`]).
pub fn reconcile(db: &Db, stem_only: Option<i64>, progress: &dyn Fn(&str)) -> Result<Report, String> {
    reconcile_with(db, stem_only, None, progress)
}

/// Like [`reconcile`]; `write` overrides once the setting "create missing
/// sidecars" (e.g. "Begleitdateien synchronisieren …" after confirmation).
pub fn reconcile_with(db: &Db, stem_only: Option<i64>, write_now: Option<bool>, progress: &dyn Fn(&str)) -> Result<Report, String> {
    run(db, stem_only, &Options { depth: Depth::Full, write_now, progress, count: &|_, _| {}, pause: &|| {}, ask_large: false, stop: None })
}

/// `info` key: Unix seconds of the last full sync of all root folders.
const FULL_KEY: &str = "sync_full";

/// Is a full sync due (none in the last 24 hours)? The quick sync does not notice files changed in place in an
/// otherwise unchanged folder. Where the system reports the file, [`crate::overwritten`] does; the daily full sync finds
/// the rest (changes while graineo was not running, network drives, Windows and Linux).
pub fn full_due(db: &Db) -> bool {
    db.info(FULL_KEY).and_then(|t| t.parse::<i64>().ok()).is_none_or(|t| crate::now() - t >= 24 * 3600)
}

/// The system lost reports about changed files: a full sync at the next quiet moment instead of tomorrow.
pub fn want_full(db: &Db) -> rusqlite::Result<()> {
    db.write_block(|tx, _| tx.execute("DELETE FROM info WHERE name = ?1", [FULL_KEY]).map(|_| ()))
}

/// A folder modification time this close to now (or in the future: clock of a network drive ahead) is not trusted:
/// a change within the same clock tick (1–2 s on HFS+/FAT) would not change it.
const RACY_NS: i128 = 3_000_000_000;

/// Modification time of a folder in nanoseconds, if it can be trusted for the next quick sync.
fn folder_mtime(m: &std::fs::Metadata, now_ns: i128) -> Option<i64> {
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as i128;
    (now_ns - t >= RACY_NS).then_some(t as i64)
}

/// May a quick sync skip reading size and time of the files of this folder? Only if modification time and number
/// of entries are the same as at the last run. The modification time of a folder changes when an entry is added,
/// removed or renamed (also for programs that save via a temporary file and rename it); the number of entries in
/// addition guards against file systems/servers that report a coarse or stale time. A file overwritten in place
/// changes neither: that is found by the daily full sync.
pub fn folder_unchanged(last: Option<&(Option<i64>, i64)>, mtime_ns: Option<i64>, entries: i64) -> bool {
    matches!((last, mtime_ns), (Some((Some(a), n)), Some(b)) if *a == b && *n == entries)
}

/// Like [`reconcile`] for one root folder; `admit`: files (absolute paths, NFC) a partly added folder takes in
/// although the sync takes in no new files there otherwise ([`crate::manage::PARTIAL`]): the photos chosen by an
/// import ("Auswahl zur Bibliothek hinzufügen").
pub fn reconcile_admitting(db: &Db, stem_only: Option<i64>, admit: &HashSet<String>, progress: &dyn Fn(&str)) -> Result<Report, String> {
    run_admitting(db, stem_only, &Options { depth: Depth::Full, write_now: None, progress, count: &|_, _| {}, pause: &|| {}, ask_large: false, stop: None }, admit, None)
}

/// Sync with the given [`Options`].
pub fn run(db: &Db, stem_only: Option<i64>, o: &Options) -> Result<Report, String> {
    run_admitting(db, stem_only, o, &HashSet::new(), None)
}

/// Sync of the root folder `root` for "Ordner neu einlesen": below `rel` (relative path with '/' at the end, "" = the
/// whole root folder) every file is checked whatever [`Options::depth`] says, so a file overwritten in place in an
/// otherwise unchanged folder is noticed too. The folder model holds as in every sync: a selection takes in nothing
/// new, an excluded folder stays out.
pub fn run_folder(db: &Db, root: i64, rel: &str, o: &Options) -> Result<Report, String> {
    run_admitting(db, Some(root), o, &HashSet::new(), Some(rel))
}

fn run_admitting(db: &Db, stem_only: Option<i64>, o: &Options, admit: &HashSet<String>, thorough: Option<&str>) -> Result<Report, String> {
    // compared in one form whatever the separators (Windows: root folder `D:\X\Rep/` + name against `D:\X\Rep\R2.JPG`)
    let admit: HashSet<String> = admit.iter().map(|p| crate::path_key(p)).collect();
    let admit = &admit;
    let error = |e: rusqlite::Error| e.to_string();
    let progress = o.progress;
    let t0 = Instant::now();
    let mut b = Report { quick: o.depth == Depth::Quick, ..Report::default() };
    let run = db.new_run("sync", "").map_err(error)?;
    b.run = run;
    eprintln!("sync: start (run {run}, {})", if b.quick { "quick" } else { "full" });
    if let Ok(n @ 1..) = db.normalize_camera_names() {
        eprintln!("camera names normalized: {n}");
    }
    // dimensions taken from an import thumbnail before 1.9.0 (once per library)
    if let Ok(n @ 1..) = crate::size_repair::run_once(db) {
        eprintln!("thumbnail sizes repaired: {n}");
    }
    // merged photos an older graineo version marked missing: virtual again (`crate::merge`)
    if let Ok(n @ 1..) = crate::merge::repair(db) {
        eprintln!("merged photos repaired: {n}");
    }
    // nested root folders whose merge waited for a "Verschieben nach …" job that is over now
    if stem_only.is_none() && !crate::move_job::active() {
        crate::folder_model::merge_deferred(db);
    }
    // a batch rename that stopped when its drive went away goes on now that the drive may be back
    crate::batch_rename::resume_waiting(db);
    let stems = db.roots().map_err(error)?;
    let all_roots = stems.clone();
    let stems: Vec<&crate::db::Root> = stems.iter().filter(|s| stem_only.is_none_or(|n| n == s.id) && s.origin != crate::apple_photos::ORIGIN).collect();
    // Read first, then write briefly: the run over the disk (seconds to minutes, NAS) holds no
    // write lock. It only collects the changes; afterwards they are written in short blocks.
    //
    // Since 1.9 the run saves what it has read in blocks ([`FLUSH_STEPS`] / [`FLUSH_SECS`]): folder states,
    // changed and new files. Only "missing" (and forgotten folder states) wait for the end of the run, because a
    // missing file may be a moved one that [`relink`] links to its new place. A run stopped after writing new files
    // notes its run id ([`UNSETTLED_KEY`]); the next complete run relinks against those files too, so a moved photo
    // never loses its edits, and a restart continues with the folders not yet saved (quick sync).
    let mut steps: Vec<Step> = Vec::new();
    let mut tail: Vec<Step> = Vec::new();
    // folders a batch rename changes from here on: what this run saw there is not written ([`RenamedFolders`])
    let renames = RenamedFolders { since: crate::rename_watch::now(), roots: stems.iter().map(|s| (s.id, s.path.clone())).collect() };
    let mut last_flush = Instant::now();
    let mut new_files: Vec<(i64, i64, String)> = Vec::new();
    let mut missing_items: Vec<(i64, Option<i64>, String)> = Vec::new();
    // folder states of the last run (per root) and the expected number of folders (for the progress)
    let mut last_scan: HashMap<i64, HashMap<String, (Option<i64>, i64)>> = HashMap::new();
    for s in &stems {
        let mut st = db.conn.prepare("SELECT rel, mtime_ns, entries FROM folder_scan WHERE root=?1").map_err(error)?;
        let m = st.query_map([s.id], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?)))).map_err(error)?.collect::<rusqlite::Result<HashMap<_, _>>>().map_err(error)?;
        last_scan.insert(s.id, m);
    }
    let folders_known: HashMap<i64, usize> = {
        let mut st = db.conn.prepare("SELECT root, count(*) FROM folder GROUP BY root").map_err(error)?;
        let r = st.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize))).map_err(error)?.collect::<rusqlite::Result<_>>().map_err(error)?;
        r
    };
    let total: usize = stems.iter().map(|s| last_scan.get(&s.id).map_or(0, |m| m.len()).max(folders_known.get(&s.id).copied().unwrap_or(0))).sum::<usize>().max(1);
    let mut done = 0usize;
    let mut last_count = Instant::now();
    (o.count)(0, total);
    // new folders held back for the user's decision (`crate::held_folders`)
    let decided = crate::held_folders::decided(db);
    let held_before = crate::held_folders::known_counts(db);
    let mut held: Vec<crate::held_folders::Held> = Vec::new();
    let mut held_scanned: HashSet<i64> = HashSet::new();
    let mut lr_clean: HashSet<i64> = HashSet::new();
    let t_list = Instant::now();
    let mut paused = std::time::Duration::ZERO;
    // new photos found so far (the progress of a root folder never listed before, whose size nobody knows yet)
    let mut found_new = 0usize;
    // the Photos library is synced by `apple_photos::reconcile` (many originals are only in iCloud)
    for s in stems {
        if o.stopped() {
            return Err(stop_run(db, run, &mut b, &mut steps, &mut new_files, &renames));
        }
        let s_expected = last_scan.get(&s.id).map_or(0, |m| m.len()).max(folders_known.get(&s.id).copied().unwrap_or(0));
        let done_before = done;
        // a folder move is running there: synced afterwards (otherwise its copies would count as new photos)
        if crate::move_folder::touches_busy(&s.path) {
            progress(&format!("Abgleich {}: wird gerade verschoben, später", s.path));
            done += s_expected;
            continue;
        }
        progress(&format!("Abgleich {} …", s.path));
        // folders and files of the root from the database
        let folder: HashMap<String, i64> = {
            let mut st = db.conn.prepare("SELECT path, id FROM folder WHERE root=?1").map_err(error)?;
            let r = st.query_map([s.id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(error)?.collect::<rusqlite::Result<_>>().map_err(error)?;
            r
        };
        let mut files: HashMap<i64, HashMap<String, DbFile>> = HashMap::new();
        {
            let mut st = db.conn.prepare("SELECT d.folder, d.name, d.id, d.size, d.mtime, d.status, d.sidecars FROM file d JOIN folder o ON o.id=d.folder WHERE o.root=?1 AND d.status <> 3").map_err(error)?;
            let mut rows = st.query([s.id]).map_err(error)?;
            while let Some(r) = rows.next().map_err(error)? {
                let o: i64 = r.get(0).map_err(error)?;
                let d = DbFile { id: r.get(2).map_err(error)?, size: r.get(3).map_err(error)?, mtime: r.get(4).map_err(error)?, status: r.get(5).map_err(error)?, sidecar: r.get(6).map_err(error)? };
                files.entry(o).or_default().insert(r.get(1).map_err(error)?, d);
            }
        }
        let count: usize = files.values().map(|m| m.len()).sum();
        b.files_checked += count;
        let root_dir = PathBuf::from(&s.path);
        // not only "is a folder": an empty mount point left on the system disk for a disconnected network drive is
        // one too – everything in it would count as missing instead of "drive not connected"
        let access = crate::location::root_access(&s.path);
        if access == crate::location::Reach::Denied {
            // not "not reachable": the drive may well be there, graineo is only not allowed to look
            b.denied.push(s.path.clone());
            done += s_expected;
            continue;
        }
        if access != crate::location::Reach::Yes {
            steps.push(Step::Offline { root: s.id, path: s.path.clone() });
            b.offline.push((s.path.clone(), count));
            b.status_changed += files.values().flat_map(|m| m.values()).filter(|d| d.status != 2).count();
            done += s_expected;
            continue;
        }
        // new folders come in for own and Lightroom root folders alike; the Photos
        // library is not synced here
        let own = true;
        // a partly added folder takes in no new subfolder by itself either (only the ones an import created)
        // other root folders below this one (a partly added folder holding an older root folder): never walked into,
        // each photo belongs to exactly one root folder
        let nested: HashSet<String> = all_roots.iter().filter(|r| r.id != s.id && r.path.len() > s.path.len()).filter_map(|r| r.path.strip_prefix(s.path.as_str()).map(str::to_string)).collect();
        // folders and files removed from the library by the user: not taken in again
        let excluded = crate::manage::exclusions(&db.conn, s.id);
        // Lightroom root folder before the one-time decision: every new folder waits for the user; and in any root
        // folder a large new folder when asked for (`crate::held_folders`)
        let hold_all = s.origin == "lightroom" && !decided.contains(&s.id);
        // folders on the way to a known folder are not new
        let known_prefixes: HashSet<&str> = folder.keys().flat_map(|k| k.match_indices('/').map(move |(i, _)| &k[..=i])).collect();
        let lr_held_before = held.len();
        let last = last_scan.remove(&s.id).unwrap_or_default();
        // never listed before (a folder just added): its size is unknown, the progress says counts instead of a share
        let first_walk = last.is_empty();
        let mut visited: HashSet<String> = HashSet::new();
        let mut scanned: HashSet<String> = HashSet::new();
        // folders that could not be listed this time (network hiccup, rights): what is below them is unknown, not missing
        let mut unreadable: Vec<String> = Vec::new();
        let mut denied_here: Vec<String> = Vec::new();
        // recursive run over the disk
        let mut batch: Vec<String> = vec![String::new()];
        while let Some(rel) = batch.pop() {
            if o.stopped() {
                return Err(stop_run(db, run, &mut b, &mut steps, &mut new_files, &renames));
            }
            if steps.len() >= FLUSH_STEPS || (!steps.is_empty() && last_flush.elapsed().as_secs() >= FLUSH_SECS) {
                renames.drop_from(db, &mut steps, &mut b);
                write_steps(db, &steps, run, &mut b, &mut new_files).map_err(error)?;
                steps.clear();
                last_flush = Instant::now();
            }
            done += 1;
            if last_count.elapsed().as_millis() >= 250 {
                last_count = Instant::now();
                (o.count)(done.min(total), total);
                // a root folder listed for the first time ("+" on a large tree): no share can be known, so the counts
                // say that it moves (before, the text stayed on "Abgleich …" for the whole walk)
                if first_walk {
                    progress(&format!("Ordner werden gelesen: {} Ordner, {} neue Fotos …", done - done_before, found_new));
                }
            }
            let abs = root_dir.join(&rel);
            // time of the folder before listing it: a change during the listing makes the next run look again
            let now_ns = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128);
            let mtime_ns = std::fs::metadata(&abs).ok().and_then(|m| folder_mtime(&m, now_ns));
            let rd = match std::fs::read_dir(&abs) {
                Ok(rd) => rd,
                Err(e) => {
                    // refused by the system (privacy permission): unknown, never "missing" – even if `stat` is refused too
                    let refused = e.kind() == std::io::ErrorKind::PermissionDenied;
                    if refused {
                        denied_here.push(format!("{}{rel}", s.path));
                    }
                    if refused || abs.exists() {
                        unreadable.push(rel.clone());
                    }
                    continue;
                }
            };
            b.folders_listed += 1;
            let mut names: Vec<(String, Option<std::fs::DirEntry>)> = Vec::new();
            let mut all_names: Vec<String> = Vec::new();
            // network drives (SMB) sometimes return names several times for very large folders: look at each only once
            let mut seen: HashSet<String> = HashSet::new();
            for e in rd.flatten() {
                let name = crate::nfc(&e.file_name().to_string_lossy());
                if !seen.insert(name.clone()) {
                    continue;
                }
                all_names.push(name.clone());
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    let sub = format!("{rel}{name}/");
                    if !skip(&name) && !crate::manage::is_excluded(&excluded, &sub) && !nested.contains(&sub) && (folder.contains_key(&sub) || crate::manage::takes_new_subfolders(&excluded, &rel)) {
                        let new = !folder.contains_key(&sub) && !known_prefixes.contains(sub.as_str());
                        if new && (hold_all || o.ask_large) {
                            // counted again only when the folder changed (quick sync: never), not on every full sync
                            let sub_mtime = e.metadata().ok().and_then(|m| folder_mtime(&m, now_ns));
                            let images = match held_before.get(&(s.id, sub.clone())) {
                                Some(&(n, _)) if o.depth == Depth::Quick => n,
                                Some(&(n, Some(t))) if sub_mtime == Some(t) => n,
                                _ => crate::held_folders::count_images(&root_dir, &sub, &excluded, &nested, crate::held_folders::COUNT_CAP),
                            };
                            let reason = if hold_all { Some(crate::held_folders::Reason::Lightroom) } else { (images > crate::held_folders::THRESHOLD).then_some(crate::held_folders::Reason::Large) };
                            if let (Some(reason), 1..) = (reason, images) {
                                held.push(crate::held_folders::Held { root: s.id, rel: sub.clone(), path: format!("{}{sub}", s.path), images, reason, mtime: sub_mtime });
                                continue;
                            }
                        }
                        batch.push(sub);
                    }
                } else if ft.is_file() && !name.starts_with('.') && crate::format_from_extension(&name).is_some() && !crate::manage::is_excluded(&excluded, &format!("{rel}{name}")) {
                    names.push((name, Some(e)));
                }
            }
            let entries = all_names.len() as i64;
            scanned.insert(rel.clone());
            // the folder state is written after the changes of its files (an aborted run never leaves a state that
            // claims files as checked that were not written)
            let scan = Step::Scan { root: s.id, rel: rel.clone(), mtime_ns, entries };
            // new folder of an own root: created when writing
            let folder_id = match folder.get(&rel) {
                Some(&id) => Some(id),
                None if own && !names.is_empty() => None,
                None => {
                    if !names.is_empty() {
                        b.unknown_folders.insert(format!("{}{rel}", s.path), names.len());
                    }
                    steps.push(scan);
                    continue;
                }
            };
            visited.insert(rel.clone());
            let partial_here = crate::manage::is_partial(&excluded, &rel);
            let known = folder_id.and_then(|o| files.remove(&o)).unwrap_or_default();
            let unchanged = o.depth == Depth::Quick && !thorough.is_some_and(|t| rel.starts_with(t)) && folder_unchanged(last.get(&rel), mtime_ns, entries);
            if unchanged {
                b.folders_unchanged += 1;
            } else {
                // only a folder whose files are looked at one by one costs anything: yield here, never in unchanged
                // folders (before 1.9 a pause before every folder made a run of a few hundred folders take hours
                // while the user paged through photos)
                let tp = Instant::now();
                (o.pause)();
                paused += tp.elapsed();
            }
            // The listing of a folder on a network drive can be incomplete (for very large folders SMB omits
            // files). Whatever the library knows and the listing does not name is queried individually before it
            // counts as "missing".
            let caught_up: Vec<(String, std::fs::Metadata)> = {
                let named: HashSet<&str> = names.iter().map(|(n, _)| n.as_str()).collect();
                known
                    .iter()
                    .filter(|(n, _)| !named.contains(n.as_str()))
                    .filter_map(|(n, _)| {
                        b.files_stat += 1;
                        abs.join(n).metadata().ok().filter(|m| m.is_file()).map(|m| (n.clone(), m))
                    })
                    .collect()
            };
            let mut caught: HashMap<String, std::fs::Metadata> = HashMap::new();
            for (n, m) in caught_up {
                names.push((n.clone(), None));
                caught.insert(n, m);
            }
            let on_disk: HashSet<&str> = names.iter().map(|(n, _)| n.as_str()).collect();
            // sidecar files according to Lightroom (e.g. IMG_1.JPG for IMG_1.CR3 with RAW+JPEG) – not an image of their own
            let companions: HashSet<String> = known
                .iter()
                .filter_map(|(n, d)| Some((n, d.sidecar.as_deref()?)))
                .flat_map(|(n, ext)| {
                    let base = n.rsplit_once('.').map_or(n.as_str(), |(b, _)| b).to_lowercase();
                    ext.split(',').map(move |e| format!("{base}.{}", e.trim().to_lowercase())).collect::<Vec<_>>()
                })
                .collect();
            for (name, d) in &known {
                if !on_disk.contains(name.as_str()) {
                    b.status_changed += usize::from(d.status != 1);
                    tail.push(Step::Missing { id: d.id, folder: folder_id.unwrap_or_default(), name: name.clone() });
                    missing_items.push((d.id, d.size, name.clone()));
                    b.missing += 1;
                    *b.missing_per_folder.entry(format!("{}{rel}", s.path)).or_default() += 1;
                    if b.missing_list.len() < 500 {
                        b.missing_list.push(format!("{}{rel}{name}", s.path));
                    }
                }
            }
            for (name, entry) in &names {
                let known_file = known.get(name);
                let is_companion = known_file.is_none() && companions.contains(&name.to_lowercase());
                if is_companion {
                    // sidecar JPEG according to Lightroom: not an image of its own
                    b.sidecars += 1;
                    continue;
                }
                // quick: a file present at the last run in an unchanged folder is still the same (size and time known)
                if known_file.is_some_and(|d| unchanged && d.status == 0 && d.size.is_some() && d.mtime.is_some()) {
                    b.existing += 1;
                    continue;
                }
                let meta = match (caught.remove(name), entry) {
                    (Some(m), _) => Some(m),
                    (None, Some(e)) => {
                        b.files_stat += 1;
                        e.metadata().ok()
                    }
                    (None, None) => None,
                };
                let Some(m) = meta else { continue };
                let size = m.len() as i64;
                let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
                match known_file {
                    Some(d) => {
                        b.existing += 1;
                        b.status_changed += usize::from(d.status != 0);
                        if d.status == 0 && d.size.is_some() && (d.size != Some(size) || d.mtime != mtime) {
                            b.files_changed += 1;
                        }
                        if d.status != 0 || d.size != Some(size) || d.mtime != mtime {
                            steps.push(Step::Present { id: d.id, size, mtime });
                        }
                    }
                    // the running import writes here: it enters its copies itself (with its run and details)
                    None if crate::import_service::holds(&format!("{}{rel}", s.path)) => {}
                    // a partly added folder takes in no new file by itself, only the ones an import chose
                    None if partial_here && !admit.contains(&crate::path_key(&format!("{}{rel}{name}", s.path))) => {
                        b.partial_skipped += 1;
                        *b.selection_new.entry(format!("{}{rel}", s.path)).or_default() += 1;
                    }
                    None => {
                        let format = crate::format_from_extension(name).unwrap_or("ANDERE");
                        steps.push(Step::New(Box::new(NewFile { root: s.id, rel: rel.clone(), folder: folder_id, name: name.clone(), format, size, mtime })));
                        found_new += 1;
                    }
                }
            }
            steps.push(scan);
        }
        // known folders that do not exist (any more) on disk
        for (rel, folder_id) in &folder {
            if visited.contains(rel) {
                continue;
            }
            if unreadable.iter().any(|u| rel.starts_with(u.as_str())) {
                // the root is reachable now: files that were "volume missing" (2) are asked for one by one (a folder
                // that cannot be listed may still allow its files to be read); what still cannot be read keeps its state
                for d in files.get(folder_id).into_iter().flat_map(|m| m.iter()).filter(|(_, d)| d.status == 2).map(|(n, d)| (root_dir.join(rel).join(n), d)) {
                    b.files_stat += 1;
                    if let Some(m) = d.0.metadata().ok().filter(|m| m.is_file()) {
                        let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|x| x.as_secs() as i64);
                        b.status_changed += 1;
                        b.existing += 1;
                        steps.push(Step::Present { id: d.1.id, size: m.len() as i64, mtime });
                    }
                }
                continue;
            }
            if let Some(list) = files.remove(folder_id) {
                for (name, d) in list {
                    b.status_changed += usize::from(d.status != 1);
                    tail.push(Step::Missing { id: d.id, folder: *folder_id, name: name.clone() });
                    // a folder renamed or moved within the root (also only in upper/lower case): its photos show up
                    // as new elsewhere; [`relink`] links them back by name, size and partial checksum, so ratings,
                    // edits and collections stay (before, they stayed with the missing entries)
                    missing_items.push((d.id, d.size, name.clone()));
                    b.missing += 1;
                    *b.missing_per_folder.entry(format!("{}{rel}", s.path)).or_default() += 1;
                    if b.missing_list.len() < 500 {
                        b.missing_list.push(format!("{}{rel}{name}", s.path));
                    }
                }
            }
        }
        b.denied.extend(denied_here);
        held_scanned.insert(s.id);
        // decided only when the whole root folder was seen: a folder that could not be listed may hold new ones
        if hold_all && held.len() == lr_held_before && unreadable.is_empty() {
            lr_clean.insert(s.id);
        }
        // folders of the last run that are gone: forget their state
        for rel in last.keys().filter(|r| !scanned.contains(*r)) {
            tail.push(Step::Unscan { root: s.id, rel: rel.clone() });
        }
        // the expected number was an estimate: fewer folders than expected → continue after all of them
        done = done_before + s_expected.max(done - done_before);
    }
    b.list_ms = t_list.elapsed().as_millis();
    b.pause_ms = paused.as_millis();
    // last point to stop: from here on the run writes (see [`Options::stop`])
    if o.stopped() {
        return Err(stop_run(db, run, &mut b, &mut steps, &mut new_files, &renames));
    }
    (o.count)(total, total);
    b.held_folders = held.len();
    b.held_images = held.iter().map(|h| h.images).sum();
    b.held_unseen = crate::held_folders::store(db, &held_scanned, held, &lr_clean)?;
    progress("Änderungen eintragen …");
    steps.append(&mut tail);
    let renamed = renames.drop_from(db, &mut steps, &mut b);
    missing_items.retain(|m| !renamed.contains(&m.0));
    write_steps(db, &steps, run, &mut b, &mut new_files).map_err(error)?;
    drop(steps);
    // relink files moved/renamed in the Finder (instead of "missing" + "new"), also against the untouched new files
    // of runs stopped before their end
    progress("Verschobene Dateien suchen …");
    let settling = unsettled_runs(db.info(UNSETTLED_KEY));
    let unsettled = unsettled_new(db, &settling);
    let mut candidates = new_files.clone();
    let ids_new: HashSet<i64> = new_files.iter().map(|n| n.0).collect();
    candidates.extend(unsettled.iter().filter(|u| !ids_new.contains(&u.0)).cloned());
    drop(ids_new);
    let relinked_ids = relink(db, &missing_items, &candidates, &mut b).map_err(error)?;
    if stem_only.is_none() && admit.is_empty() {
        // only the runs looked at here: another one may have been stopped meanwhile
        let _ = db.update_info(UNSETTLED_KEY, |old| Some(join_runs(unsettled_runs(old).into_iter().filter(|r| !settling.contains(r)))));
    }
    // sidecars: the library is the main store (`crate::store`). Only the sidecars of photos new in this run are read
    // (once, `file.xmp_read`); later changes by other programs come in only through "Begleitdateien einlesen …"
    // (`crate::sidecar_import::run`). Writing sidecars happens in the background writer, if switched on.
    // the orientation of new photos at once from their header (a few KB, as Lightroom does on import): the library
    // shows them upright from the first moment, whatever the order of the upkeep (`crate::header_pass` reads the rest)
    // Only for a batch of ordinary size: on a large tree this read every new file once more before the job could end
    // (a header each, 0.4 ms per file on an SSD, far more on a hard disk or network drive – minutes without progress
    // for 176 168 photos), and the header pass of the upkeep reads the same headers right after the job anyway
    // (it stores the orientation as well). Beyond [`ORIENTATION_NOW`] new files the upkeep does it.
    let fresh_now = fresh_ids(&new_files, &relinked_ids);
    if fresh_now.len() <= ORIENTATION_NOW {
        read_orientation(db, &fresh_now);
    }
    drop(fresh_now);
    progress("Begleitdateien neuer Fotos lesen …");
    let mut fresh: Vec<i64> = new_files.iter().map(|(id, _, _)| *id).filter(|id| !relinked_ids.contains(id)).collect();
    // new files of a stopped run whose sidecars were not read yet
    let late: Vec<i64> = unsettled.iter().map(|u| u.0).filter(|id| !relinked_ids.contains(id) && !fresh.contains(id)).filter(|id| {
        db.conn.query_row("SELECT xmp_read IS NULL FROM file WHERE id=?1", [id], |r| r.get::<_, bool>(0)).unwrap_or(false)
    }).collect();
    fresh.extend(late);
    let mut last_said = Instant::now();
    for (k, chunk) in fresh.chunks(BLOCK).enumerate() {
        if last_said.elapsed().as_millis() >= 250 {
            last_said = Instant::now();
            progress(&format!("Begleitdateien neuer Fotos lesen … {} von {}", k * BLOCK, fresh.len()));
        }
        match crate::sidecar_import::import_files(db, chunk) {
            Ok(r) => {
                b.from_sidecar += r.taken;
                b.sidecar_broken += r.broken;
                for l in r.log {
                    if b.sidecar_list.len() < 500 {
                        b.sidecar_list.push(l);
                    }
                }
            }
            Err(e) => b.conflicts.push(e),
        }
    }
    // exports entered by this run whose link was noted: into the stack of their original (`crate::export_link`)
    if let Err(e) = crate::export_link::settle(db) {
        b.conflicts.push(e);
    }
    if let Err(e) = crate::export_pending::settle(db) {
        b.conflicts.push(e);
    }
    // new files in selections: reported once per change, and only by a run over every root folder (a run over one root
    // folder does not know the others and would forget their counts)
    if stem_only.is_none() && admit.is_empty() {
        b.selection_notice = crate::folder_model::selection_notice(db, &b.selection_new);
    }
    // root folder list as a file (rebuild without database)
    let _ = crate::backup::write_roots(db);
    b.duration_ms = t0.elapsed().as_millis();
    eprintln!("sync: end (run {run}) after {} ms: listing {} ms, of it paused for the foreground {} ms; {} folders listed, {} new", b.duration_ms, b.list_ms, b.pause_ms, b.folders_listed, b.newly_added);
    if o.depth == Depth::Full && stem_only.is_none() {
        let _ = db.set_info(FULL_KEY, &crate::now().to_string());
    }
    db.finish_run(run, b.newly_added as i64, &b.json().to_string()).map_err(error)?;
    Ok(b)
}

/// Closes the run entry of a stopped run and returns [`STOPPED`]. What was read but not written yet (except
/// "missing", see [`run_admitting`]) is written first, so the next run continues; a run that entered new files is
/// noted as unsettled ([`UNSETTLED_KEY`]).
fn stop_run(db: &Db, run: i64, b: &mut Report, steps: &mut Vec<Step>, new_files: &mut Vec<(i64, i64, String)>, renames: &RenamedFolders) -> String {
    renames.drop_from(db, steps, b);
    if let Err(e) = write_steps(db, steps, run, b, new_files) {
        eprintln!("sync: saving the stopped run failed: {e}");
    }
    steps.clear();
    if !new_files.is_empty() {
        let _ = db.update_info(UNSETTLED_KEY, |old| Some(join_runs(unsettled_runs(old).into_iter().chain([run]))));
    }
    let mut report = b.json();
    report["stopped"] = json!(true);
    let _ = db.finish_run(run, b.newly_added as i64, &report.to_string());
    STOPPED.to_string()
}

/// `info` key: ids of sync runs stopped after entering new files (comma separated), see [`run_admitting`].
const UNSETTLED_KEY: &str = "sync_unsettled";

/// Steps read before a block is written during the walk (with [`FLUSH_SECS`], whichever comes first).
const FLUSH_STEPS: usize = 2000;
const FLUSH_SECS: u64 = 5;

/// The run ids stored under [`UNSETTLED_KEY`].
fn unsettled_runs(stored: Option<String>) -> Vec<i64> {
    stored.unwrap_or_default().split(',').filter_map(|x| x.parse().ok()).collect()
}

fn join_runs(runs: impl Iterator<Item = i64>) -> String {
    runs.map(|r| r.to_string()).collect::<Vec<_>>().join(",")
}

/// New files of the stopped runs `runs` ([`UNSETTLED_KEY`]) that are still untouched (present, no rating or edit, no virtual
/// copy): candidates for [`relink`]. A file the user worked on since is never dropped for a missing one.
fn unsettled_new(db: &Db, runs: &[i64]) -> Vec<(i64, i64, String)> {
    if runs.is_empty() {
        return Vec::new();
    }
    let list = runs.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT d.id, d.size, d.name FROM image i JOIN file d ON d.id = i.file WHERE i.run IN ({list}) AND i.copy IS NULL AND d.status = 0 AND d.size IS NOT NULL
         AND i.changed IS NULL AND i.stars = 0 AND i.flag = 0 AND i.label = 0
         AND NOT EXISTS (SELECT 1 FROM image c WHERE c.file = d.id AND c.copy IS NOT NULL)
         AND NOT EXISTS (SELECT 1 FROM develop_state e WHERE e.file = d.id)"
    );
    let Ok(mut st) = db.conn.prepare(&sql) else { return Vec::new() };
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

/// Write block: at most so many changes per transaction (and at most [`crate::write_priority::BLOCK_BUDGET`] of
/// time) so that the lock lasts only milliseconds.
const BLOCK: usize = 500;

/// Most new files of a run whose orientation is read from their header before the run ends (photos of a card or a
/// folder of ordinary size show upright from the first moment); more are left to the header pass of the upkeep.
const ORIENTATION_NOW: usize = 2000;

/// Change from the run over the disk; written afterwards in short blocks ([`write_steps`]).
enum Step {
    /// root folder not reachable. With its path: root ids are reused (`INTEGER PRIMARY KEY`), so a root removed
    /// while this run was on its way and a root added after it can have the same id – the step must not mark the
    /// files of that other root as offline.
    Offline { root: i64, path: String },
    /// file missing on disk (only if the entry has not been moved in the meantime)
    Missing { id: i64, folder: i64, name: String },
    /// file back or size/modification time changed
    Present { id: i64, size: i64, mtime: Option<i64> },
    New(Box<NewFile>),
    /// state of a listed folder for the next quick sync (`None`: time not trustworthy)
    Scan { root: i64, rel: String, mtime_ns: Option<i64>, entries: i64 },
    /// folder of the last run no longer there
    Unscan { root: i64, rel: String },
}

/// Folders a batch rename changed while a run was on its way ([`crate::rename_watch`]).
struct RenamedFolders {
    since: u64,
    roots: Vec<(i64, String)>,
}

impl RenamedFolders {
    fn dir(&self, root: i64, rel: &str) -> Option<String> {
        self.roots.iter().find(|r| r.0 == root).map(|r| format!("{}{rel}", r.1))
    }

    /// Remove what the run saw in such folders from `steps`: a listing made during the rename holds names the library
    /// has not got yet, and no longer the ones it has. Their state is not noted either, so the next run looks again.
    /// Returns the files that would have been marked missing.
    fn drop_from(&self, db: &Db, steps: &mut Vec<Step>, b: &mut Report) -> HashSet<i64> {
        let changed = |dir: &str| crate::rename_watch::changed_since(Path::new(dir), self.since);
        let mut folders: HashMap<i64, Option<String>> = HashMap::new();
        let mut files = HashSet::new();
        steps.retain(|s| match s {
            Step::New(n) => !self.dir(n.root, &n.rel).is_some_and(|d| changed(&d)),
            Step::Scan { root, rel, .. } => !self.dir(*root, rel).is_some_and(|d| changed(&d)),
            Step::Missing { id, folder, name } => {
                let dir = folders.entry(*folder).or_insert_with(|| {
                    let q = db.conn.query_row("SELECT s.path || o.path FROM folder o JOIN root_folder s ON s.id = o.root WHERE o.id = ?1", [folder], |r| r.get::<_, String>(0)).ok();
                    q.filter(|d| changed(d))
                });
                let Some(dir) = dir else { return true };
                files.insert(*id);
                b.missing = b.missing.saturating_sub(1);
                b.status_changed = b.status_changed.saturating_sub(1);
                b.missing_per_folder.remove(dir.as_str());
                b.missing_list.retain(|m| *m != format!("{dir}{name}"));
                false
            }
            _ => true,
        });
        b.selection_new.retain(|dir, _| !changed(dir));
        files
    }
}

struct NewFile {
    root: i64,
    rel: String,
    /// `None`: new folder of an own root, created when writing
    folder: Option<i64>,
    name: String,
    format: &'static str,
    size: i64,
    mtime: Option<i64>,
}

/// Enters a present file with this size and time. If they are new, the content changed: the stored checksums no longer
/// apply, its shooting data are read again (`metadata_reread::refresh_stale`), its previews are made again
/// (`preview::renew`; returns: noted for that, wake it after the commit).
pub(crate) fn enter_state(tx: &rusqlite::Connection, id: i64, size: i64, mtime: Option<i64>) -> rusqlite::Result<bool> {
    let noted = crate::preview::renew::note(tx, id, size, mtime)?;
    tx.prepare_cached(&format!(
        "UPDATE file SET status=0, partial_hash = CASE WHEN size IS ?2 AND mtime IS ?3 THEN partial_hash END, sha256 = CASE WHEN size IS ?2 AND mtime IS ?3 THEN sha256 END,
         exif = CASE WHEN size IS ?2 AND mtime IS ?3 THEN exif WHEN exif > 0 AND size IS NOT NULL THEN {} ELSE exif END, size=?2, mtime=?3 WHERE id=?1",
        crate::metadata_reread::STALE
    ))?
    .execute(params![id, size, mtime])?;
    Ok(noted)
}

/// Write the collected changes in blocks. Each transaction is short; in between the
/// UI and other work get their turn. Whatever was entered from elsewhere in the meantime
/// (e.g. an import into the same folder) is not created twice.
fn write_steps(db: &Db, steps: &[Step], run: i64, b: &mut Report, new_files: &mut Vec<(i64, i64, String)>) -> rusqlite::Result<()> {
    /// What one block entered (a block that is interrupted starts over).
    #[derive(Default)]
    struct Entered {
        steps: usize,
        folders: HashMap<(i64, String), i64>,
        files: Vec<(i64, i64, String)>,
        formats: Vec<&'static str>,
        /// files changed on disk, noted for new previews
        noted: bool,
    }
    let mut new_folders: HashMap<(i64, String), i64> = HashMap::new();
    let first_new = new_files.len();
    let mut done = 0;
    while done < steps.len() {
        // a short block, then the user's writes get in (and other background work)
        let part = db.write_block(|tx, timer| -> rusqlite::Result<Entered> {
        let mut part = Entered::default();
        let mut n = 0;
        for s in &steps[done..] {
            if n > 0 && (n >= BLOCK || timer.expired()) {
                break;
            }
            n += 1;
            match s {
                Step::Offline { root, path } => {
                    // merged photos (status 3) have no file: never "drive missing"
                    tx.execute(
                        "UPDATE file SET status=2 WHERE folder IN (SELECT o.id FROM folder o JOIN root_folder s ON s.id = o.root WHERE s.id=?1 AND s.path=?2) AND status <> 3",
                        params![root, path],
                    )?;
                }
                Step::Missing { id, folder, name } => {
                    tx.execute("UPDATE file SET status=1 WHERE id=?1 AND folder=?2 AND name=?3", params![id, folder, name])?;
                }
                Step::Present { id, size, mtime } => {
                    part.noted |= enter_state(tx, *id, *size, *mtime)?;
                }
                Step::Scan { root, rel, mtime_ns, entries } => {
                    tx.execute(
                        "INSERT INTO folder_scan(root, rel, mtime_ns, entries) VALUES(?1,?2,?3,?4) ON CONFLICT(root, rel) DO UPDATE SET mtime_ns=excluded.mtime_ns, entries=excluded.entries",
                        params![root, rel, mtime_ns, entries],
                    )?;
                }
                Step::Unscan { root, rel } => {
                    tx.execute("DELETE FROM folder_scan WHERE root=?1 AND rel=?2", params![root, rel])?;
                }
                Step::New(n) => {
                    let key = (n.root, n.rel.clone());
                    let folder_id = match n.folder.or_else(|| new_folders.get(&key).or_else(|| part.folders.get(&key)).copied()) {
                        Some(o) => o,
                        None => {
                            let o = db.ensure_folder(n.root, &n.rel)?;
                            part.folders.insert(key, o);
                            o
                        }
                    };
                    match tx.execute(
                        "INSERT INTO file(folder, name, format, size, mtime, status) VALUES(?1,?2,?3,?4,?5,0) ON CONFLICT(folder, name) DO NOTHING",
                        params![folder_id, n.name, n.format, n.size, n.mtime],
                    ) {
                        Ok(0) => continue,
                        Ok(_) => {}
                        // folder removed in the meantime or similar: again at the next sync
                        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => continue,
                        Err(e) => return Err(e),
                    }
                    let did = tx.last_insert_rowid();
                    tx.execute("INSERT INTO image(file, run) VALUES(?1,?2)", params![did, run])?;
                    // developed previews are kept by file id: whatever an earlier photo with this id left behind is
                    // not a picture of this one
                    crate::preview::remove_all_developed(did);
                    part.files.push((did, n.size, n.name.clone()));
                    part.formats.push(n.format);
                }
            }
        }
        part.steps = n;
        Ok(part)
        })?;
        done += part.steps;
        if part.noted {
            crate::preview::renew::wake();
        }
        new_folders.extend(part.folders);
        b.newly_added += part.files.len();
        new_files.extend(part.files);
        for format in part.formats {
            *b.new_per_format.entry(format.to_string()).or_default() += 1;
        }
    }
    // photos that left the library and are back: at their places in collections again (`crate::collection_keep`)
    let came: Vec<i64> = new_files[first_new..].iter().map(|n| n.0).collect();
    if !came.is_empty() {
        match crate::collection_keep::fill(db, Some(&came)) {
            Ok(0) => {}
            Ok(n) => eprintln!("collections: {n} kept places filled"),
            Err(e) => eprintln!("collections: kept places not filled: {e}"),
        }
    }
    Ok(())
}

/// Enter exactly these files (absolute paths of existing photos inside the root folder `root`) as new photos of run
/// `run`, through the same writer as the sync ([`write_steps`]): an import enters its copies batch by batch without
/// walking the whole root folder. Files the library knows already stay as they are. Photos new here read their
/// sidecars once, as after a sync. Returns the ids of the files newly entered.
pub(crate) fn enter_files(db: &Db, root: &crate::db::Root, files: &[PathBuf], run: i64) -> Result<Vec<i64>, String> {
    let root_slash = crate::slash_path(&root.path);
    let mut folders: HashMap<String, Option<i64>> = HashMap::new();
    let mut steps: Vec<Step> = Vec::new();
    for p in files {
        let abs = crate::nfc(&crate::slash_path(&p.to_string_lossy()));
        let Some(rest) = abs.strip_prefix(root_slash.as_str()) else { continue };
        let (rel, name) = match rest.rsplit_once('/') {
            Some((d, n)) => (format!("{d}/"), n.to_string()),
            None => (String::new(), rest.to_string()),
        };
        let Some(format) = crate::format_from_extension(&name) else { continue };
        let Ok(m) = std::fs::metadata(p) else { continue };
        let folder = *folders.entry(rel.clone()).or_insert_with(|| db.conn.query_row("SELECT id FROM folder WHERE root = ?1 AND path = ?2", params![root.id, rel], |r| r.get(0)).ok());
        let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        steps.push(Step::New(Box::new(NewFile { root: root.id, rel, folder, name, format, size: m.len() as i64, mtime })));
    }
    let mut b = Report::default();
    let mut new_files = Vec::new();
    write_steps(db, &steps, run, &mut b, &mut new_files).map_err(|e| e.to_string())?;
    let fresh: Vec<i64> = new_files.iter().map(|(id, _, _)| *id).collect();
    read_orientation(db, &fresh);
    for chunk in fresh.chunks(BLOCK) {
        if let Err(e) = crate::sidecar_import::import_files(db, chunk) {
            eprintln!("import: sidecars of new photos not read: {e}");
        }
    }
    // new photos (committed above): the upkeep thread reads their headers and adds them to the search index;
    // `enter_files` is the one place the copy/move import and the foreign-catalog import enter photos
    if !fresh.is_empty() {
        crate::upkeep::wake(false);
    }
    Ok(fresh)
}

fn fresh_ids(new_files: &[(i64, i64, String)], relinked: &HashSet<i64>) -> Vec<i64> {
    new_files.iter().map(|(id, _, _)| *id).filter(|id| !relinked.contains(id)).collect()
}

/// Read the EXIF orientation of these new files from their header (outside any transaction) and store it in short
/// blocks, where the library has none yet. Videos and unreadable files keep none (the header pass tries later).
pub(crate) fn read_orientation(db: &Db, files: &[i64]) {
    for chunk in files.chunks(BLOCK) {
        let found: Vec<(i64, u32)> = chunk
            .iter()
            .filter_map(|&id| {
                let p = db.file_path(id)?;
                if crate::format_from_extension(&p.to_string_lossy()) == Some("VIDEO") {
                    return None;
                }
                let o = crate::imageio::properties(&p)?.orientation.map(u32::from).filter(|o| (1..=8).contains(o))?;
                Some((id, o))
            })
            .collect();
        let _ = db.write_block(|tx, _| -> rusqlite::Result<()> {
            for (id, o) in &found {
                tx.execute("UPDATE file SET orientation = ?2 WHERE id = ?1 AND orientation IS NULL", params![id, o])?;
            }
            Ok(())
        });
    }
}

/// Write sidecars next to the photos? (setting `writeSidecars`, see [`crate::store::write_sidecars`]).
pub fn write_allowed(_db: &Db) -> bool {
    crate::store::write_sidecars()
}


/// Partial checksum (FNV-1a over the first and last 64 KB).
pub fn partial_sum(p: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let mut buf = vec![0u8; 65536];
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |b: &[u8]| {
        for x in b {
            h ^= *x as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    let n = f.read(&mut buf).ok()?;
    feed(&buf[..n]);
    if len > 131072 {
        f.seek(SeekFrom::End(-65536)).ok()?;
        let n = f.read(&mut buf).ok()?;
        feed(&buf[..n]);
    }
    Some(format!("{h:016x}-{len}"))
}

/// [`partial_sum`] from bytes read elsewhere (a camera, a read past the cache): `first` = the first 64 KB (or the whole
/// file if shorter), `last` = the last 64 KB for files over 128 KB, `len` = file length.
pub fn partial_sum_of(first: &[u8], last: Option<&[u8]>, len: u64) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for x in first.iter().chain(last.unwrap_or_default()) {
        h ^= *x as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}-{len}")
}

/// Link newly found files with missing ones of the same size: same name (moved) or
/// same capture time (renamed), with a known partial checksum also that. The missing
/// file takes over the new location (including rating, keywords, collections); the new entry
/// is dropped. Returns: dropped new file IDs.
fn relink(db: &Db, missing_items: &[(i64, Option<i64>, String)], new: &[(i64, i64, String)], b: &mut Report) -> rusqlite::Result<HashSet<i64>> {
    let mut remove_fn = HashSet::new();
    if missing_items.is_empty() || new.is_empty() {
        return Ok(remove_fn);
    }
    let free: &[(i64, Option<i64>, String)] = missing_items;
    // missing files by size (before 0.108 every new file went through all missing ones: a renamed folder of 100 000
    // photos meant 10^10 comparisons)
    let mut by_size: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, f) in free.iter().enumerate() {
        if let Some(g) = f.1 {
            by_size.entry(g).or_default().push(i);
        }
    }
    let mut taken = vec![false; free.len()];
    for (nid, size, name) in new {
        let cand: Vec<usize> = by_size.get(size).map(|v| v.iter().copied().filter(|&i| !taken[i]).collect()).unwrap_or_default();
        if cand.is_empty() {
            continue;
        }
        let path_new = db.file_path(*nid);
        let matches = cand.iter().copied().find(|&i| free[i].2 == *name).or_else(|| {
            // renamed: compare capture time (read the header of the new file)
            let p = path_new.as_ref()?;
            let fm = crate::format_from_extension(name).unwrap_or("");
            let a = crate::exif::read(p, fm).and_then(|a| a.capture)?;
            cand.iter().copied().find(|&i| db.conn.query_row("SELECT capture_time FROM file WHERE id=?1", [free[i].0], |r| r.get::<_, Option<String>>(0)).ok().flatten().as_deref() == Some(a.as_str()))
        });
        let Some(i) = matches else { continue };
        taken[i] = true;
        let (old, _, old_name) = free[i].clone();
        // partial checksum, if known, must match
        let old_sum: Option<String> = db.conn.query_row("SELECT partial_hash FROM file WHERE id=?1", [old], |r| r.get(0)).ok().flatten();
        let new_sum = path_new.as_deref().and_then(partial_sum);
        if old_sum.is_some() && old_sum != new_sum {
            continue;
        }
        let (folder, gr, mt): (i64, i64, Option<i64>) = db.conn.query_row("SELECT folder, size, mtime FROM file WHERE id=?1", [nid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        // both or neither (short transaction; checksum and header read above without lock)
        db.write_block(|tx, _| -> rusqlite::Result<()> {
            tx.execute("DELETE FROM file WHERE id=?1", [nid])?;
            tx.execute("UPDATE file SET folder=?2, name=?3, size=?4, mtime=?5, status=0, partial_hash=coalesce(?6, partial_hash) WHERE id=?1", params![old, folder, name, gr, mt, new_sum])?;
            Ok(())
        })?;
        crate::preview::remove_all_developed(*nid);
        remove_fn.insert(*nid);
        b.relinked += 1;
        b.newly_added = b.newly_added.saturating_sub(1);
        b.missing = b.missing.saturating_sub(1);
        if let Some(p) = &path_new {
            b.missing_list.retain(|x| !x.ends_with(&format!("/{old_name}")) || x.contains(&p.display().to_string()));
            if b.linked_list.len() < 500 {
                b.linked_list.push(format!("{old_name} → {}", p.display()));
            }
        }
    }
    Ok(remove_fn)
}

/// Add a folder as an own root folder and sync it. If it already lies inside a
/// root folder, nothing is created (returns: that root).
pub fn add_root(db: &Db, folder: &Path, progress: &dyn Fn(&str)) -> Result<(i64, Report), String> {
    add_folder(db, folder, progress).map(|(id, b, _)| (id, b))
}

/// What "Ordner hinzufügen" did for the chosen folder and everything below it (photos present on disk and in the
/// library; other folders of the same root folder are not counted).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderAdded {
    /// photos taken in by this run
    pub new: usize,
    /// photos that were in the library already
    pub existing: usize,
    /// subfolders (below the chosen folder) that hold photos of the library now
    pub subfolders: usize,
    /// of these, the ones that held none before
    pub new_subfolders: usize,
    /// new photos whose content is in the library at another place already (taken in all the same)
    pub twins: crate::folder_model::Twins,
}

impl FolderAdded {
    pub fn json(&self) -> serde_json::Value {
        json!({"new": self.new, "existing": self.existing, "subfolders": self.subfolders, "new_subfolders": self.new_subfolders, "twins_new": self.twins.new, "twins_others": self.twins.others})
    }
}

/// "Ordner hinzufügen": the folder comes into the library in place, with every subfolder (recursively), as a whole
/// folder (folder model). A folder in no root folder becomes one, and own root folders below it are merged into it;
/// a folder inside a root folder (or a root folder itself) is opened completely: markers of a
/// partly added or closed folder and exclusions below it are lifted, and every folder with photos below it gets its
/// entry, so the sync walks into it whatever the origin of the root folder (own or Lightroom). Before, adding a folder
/// the library knew partly (e.g. only its top level, added from "Ansehen") only synced it and took in nothing new.
pub fn add_folder(db: &Db, folder: &Path, progress: &dyn Fn(&str)) -> Result<(i64, Report, FolderAdded), String> {
    if crate::apple_photos::in_photos_library(folder) {
        return Err("Die Bibliothek von Apple Fotos wird über Einstellungen → Bibliothek eingebunden, nicht als Ordner".into());
    }
    let before = photos_per_folder(db, folder).map_err(|e| e.to_string())?;
    let existing_root = db.root_to_path(folder);
    let existed = existing_root.is_some();
    let id = if let Some(s) = existing_root {
        let abs = format!("{}/", crate::slash_path(&crate::nfc(folder.to_string_lossy().trim_end_matches(['/', '\\']))).trim_end_matches('/'));
        let rel = abs.strip_prefix(crate::slash_path(&s.path).as_str()).unwrap_or("").to_string();
        open_folder(db, &s, &rel)?;
        s.id
    } else {
        let p = format!("{}/", crate::nfc(folder.to_string_lossy().trim_end_matches('/')));
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
        let id = db.create_root(&p, &name, "own", None).map_err(|e| e.to_string())?;
        db.create_folder(id, "", None).map_err(|e| e.to_string())?;
        id
    };
    // own root folders below it are merged into the one around them (same IDs; no root folder inside another, folder
    // model): the chosen folder is one folder of the library, shown once
    crate::folder_model::merge_nested_roots(db)?;
    // in a root folder already there, other large new folders keep waiting for the user (`crate::held_folders`)
    let b = run(db, Some(id), &Options { depth: Depth::Full, write_now: None, progress, count: &|_, _| {}, pause: &|| {}, ask_large: existed, stop: None })?;
    db.mark_run(b.run, "folder").map_err(|e| e.to_string())?;
    let after = photos_per_folder(db, folder).map_err(|e| e.to_string())?;
    let top = crate::path_key(&format!("{}/", crate::slash_path(&crate::nfc(folder.to_string_lossy().trim_end_matches(['/', '\\']))).trim_end_matches('/')));
    let total = |m: &HashMap<String, usize>| m.values().sum::<usize>();
    let new = total(&after).saturating_sub(total(&before));
    let subs: Vec<&String> = after.iter().filter(|(k, n)| **n > 0 && **k != top).map(|(k, _)| k).collect();
    let summary = FolderAdded {
        new,
        existing: total(&after) - new,
        subfolders: subs.len(),
        new_subfolders: subs.iter().filter(|k| before.get(**k).copied().unwrap_or(0) == 0).count(),
        twins: crate::folder_model::twins_of_run(db, b.run).unwrap_or_default(),
    };
    Ok((id, b, summary))
}

/// Photos present in the library per folder (path key of the absolute folder path, ending in '/') at or below `dir`,
/// over every root folder (a root folder below `dir` counts too).
fn photos_per_folder(db: &Db, dir: &Path) -> rusqlite::Result<HashMap<String, usize>> {
    let top = crate::path_key(&format!("{}/", crate::slash_path(&crate::nfc(dir.to_string_lossy().trim_end_matches(['/', '\\']))).trim_end_matches('/')));
    let mut st = db.conn.prepare("SELECT r.path, o.path, count(*) FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder r ON r.id = o.root WHERE d.status = 0 GROUP BY o.id")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?;
    let mut m = HashMap::new();
    for row in rows {
        let (root, rel, n) = row?;
        let k = crate::path_key(&format!("{}{rel}", crate::slash_path(&root)));
        if k.starts_with(&top) {
            *m.entry(k).or_insert(0) += n as usize;
        }
    }
    Ok(m)
}

/// Open folder `rel` of root folder `root` completely for the next sync: lift the selection markers at and below it and
/// its own exclusion ([`crate::manage::open_whole`]; exclusions below it stay), and enter the folder, every folder
/// with photos below it on disk and the folders on the way to them (without lifting anything above `rel`: siblings
/// left out stay left out).
fn open_folder(db: &Db, root: &crate::db::Root, rel: &str) -> Result<(), String> {
    crate::manage::open_whole(&db.conn, root.id, rel)?;
    let excluded = crate::manage::exclusions(&db.conn, root.id);
    let root_dir = PathBuf::from(&root.path);
    let nested: HashSet<String> = db.roots().map_err(|e| e.to_string())?.iter().filter(|r| r.id != root.id && r.path.len() > root.path.len()).filter_map(|r| r.path.strip_prefix(root.path.as_str()).map(str::to_string)).collect();
    let mut with_photos: Vec<String> = vec![rel.to_string()];
    let mut stack: Vec<String> = vec![rel.to_string()];
    while let Some(r) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root_dir.join(&r)) else { continue };
        let mut has = false;
        for e in rd.flatten() {
            let name = crate::nfc(&e.file_name().to_string_lossy());
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                let sub = format!("{r}{name}/");
                if !skip(&name) && !nested.contains(&sub) && !crate::manage::is_excluded(&excluded, &sub) {
                    stack.push(sub);
                }
            } else if ft.is_file() && !name.starts_with('.') && crate::format_from_extension(&name).is_some() && !crate::manage::is_excluded(&excluded, &format!("{r}{name}")) {
                has = true;
            }
        }
        if has && r != rel {
            with_photos.push(r);
        }
    }
    db.write_block(|tx, _| -> Result<(), String> {
        for p in &with_photos {
            enter_folder_chain(tx, root.id, p).map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}

/// Enter folder `rel` ('' or 'a/b/') of root folder `root` and every folder on the way down to it, without lifting
/// anything: the sync walks only into folders it knows when a folder above is partly added or closed, or when the root
/// folder comes from Lightroom; a folder with photos below a folder without any would otherwise never be reached.
pub(crate) fn enter_folder_chain(conn: &rusqlite::Connection, root: i64, rel: &str) -> rusqlite::Result<()> {
    let mut end = 0;
    conn.execute("INSERT OR IGNORE INTO folder(root, path) VALUES(?1, '')", [root])?;
    while let Some(i) = rel[end..].find('/') {
        end += i + 1;
        conn.execute("INSERT OR IGNORE INTO folder(root, path) VALUES(?1, ?2)", params![root, &rel[..end]])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run that found its root offline must not mark the files of a root added later under the same id (ids of
    /// removed roots are reused). Seen in the HDR stress tests under heavy load: a late sync of a closed lab marked
    /// all frames of the next lab as "drive missing".
    #[test]
    fn offline_step_never_hits_a_newer_root_with_the_same_id() {
        let base = std::env::temp_dir().join(format!("graineo-reconcile-reuse-{}-{}", std::process::id(), crate::now()));
        let (a, b) = (base.join("a"), base.join("b"));
        for d in [&a, &b] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("x.jpg"), b"not a photo").unwrap();
        }
        let db = Db::open(&base.join("library.sqlite")).unwrap();
        let (ra, _) = add_root(&db, &a, &|_| {}).unwrap();
        let old_path: String = db.conn.query_row("SELECT path FROM root_folder WHERE id=?1", [ra], |r| r.get(0)).unwrap();
        crate::manage::remove_folder(&db, ra, "").unwrap();
        let (rb, _) = add_root(&db, &b, &|_| {}).unwrap();
        assert_eq!(ra, rb, "the id of the removed root is taken again (else this test checks nothing)");
        let mut report = Report::default();
        write_steps(&db, &[Step::Offline { root: ra, path: old_path }], 0, &mut report, &mut Vec::new()).unwrap();
        let offline: i64 = db.conn.query_row("SELECT count(*) FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND d.status = 2", [rb], |r| r.get(0)).unwrap();
        assert_eq!(offline, 0, "files of the new root were marked offline");
        let path_b: String = db.conn.query_row("SELECT path FROM root_folder WHERE id=?1", [rb], |r| r.get(0)).unwrap();
        write_steps(&db, &[Step::Offline { root: rb, path: path_b }], 0, &mut report, &mut Vec::new()).unwrap();
        let offline: i64 = db.conn.query_row("SELECT count(*) FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND d.status = 2", [rb], |r| r.get(0)).unwrap();
        assert!(offline > 0, "its own offline step still applies");
        drop(db);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Folder with 2 photos on top and subfolders `Sub1` (2 photos), `Sub1/Deep` (1) and `Sub2/Empty/Inner` (1).
    fn tree(name: &str) -> (PathBuf, Db, PathBuf) {
        let base = std::env::temp_dir().join(format!("graineo-addfolder-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let top = base.join("Testbilder");
        std::fs::create_dir_all(&top).unwrap();
        for f in ["A.JPG", "B.JPG"] {
            std::fs::write(top.join(f), b"x").unwrap();
        }
        let db = Db::open(&base.join("library.sqlite")).unwrap();
        (base, db, top)
    }

    fn add_subfolders(top: &Path) {
        for (d, f) in [("Sub1", "C.JPG"), ("Sub1", "D.JPG"), ("Sub1/Deep", "E.JPG"), ("Sub2/Empty/Inner", "F.JPG")] {
            std::fs::create_dir_all(top.join(d)).unwrap();
            std::fs::write(top.join(d).join(f), b"x").unwrap();
        }
    }

    fn folders(db: &Db) -> Vec<String> {
        let mut st = db.conn.prepare("SELECT path FROM folder ORDER BY path").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    }

    fn present(db: &Db) -> i64 {
        db.conn.query_row("SELECT count(*) FROM file WHERE status = 0", [], |r| r.get(0)).unwrap()
    }

    /// A: folder not in the library: everything below comes in, the tree holds every subfolder.
    #[test]
    fn add_folder_new_takes_all_subfolders() {
        let (base, db, top) = tree("a");
        add_subfolders(&top);
        let (_, _, s) = add_folder(&db, &top, &|_| {}).unwrap();
        assert_eq!(present(&db), 6);
        assert_eq!(FolderAdded { twins: Default::default(), ..s.clone() }, FolderAdded { new: 6, existing: 0, subfolders: 3, new_subfolders: 3, ..Default::default() });
        let f = folders(&db);
        for want in ["", "Sub1/", "Sub1/Deep/", "Sub2/Empty/Inner/"] {
            assert!(f.contains(&want.to_string()), "{want} in {f:?}");
        }
        drop(db);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// B: the top level is in the library already, fenced (as after adding only it, e.g. its photos from "Ansehen"):
    /// adding the folder takes in the subfolders, counts the old photos as existing.
    #[test]
    fn add_folder_known_partly_opens_subfolders() {
        let (base, db, top) = tree("b");
        add_folder(&db, &top, &|_| {}).unwrap();
        crate::manage::set_takes_new(&db, &top, false).unwrap();
        add_subfolders(&top);
        // the plain sync does not take them in (fenced): the state the user saw
        reconcile(&db, None, &|_| {}).unwrap();
        assert_eq!(present(&db), 2);
        let (_, _, s) = add_folder(&db, &top, &|_| {}).unwrap();
        assert_eq!(present(&db), 6);
        assert_eq!(FolderAdded { twins: Default::default(), ..s.clone() }, FolderAdded { new: 4, existing: 2, subfolders: 3, new_subfolders: 3, ..Default::default() });
        // later photos in a subfolder come in by the normal sync (the folder is no longer fenced)
        std::fs::write(top.join("Sub1/G.JPG"), b"x").unwrap();
        reconcile(&db, None, &|_| {}).unwrap();
        assert_eq!(present(&db), 7);
        drop(db);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// B': the same for a folder of a Lightroom root folder (its sync takes in new folders like an own one, folder
    /// model) and for a subfolder removed from the library before.
    #[test]
    fn add_folder_known_lightroom_root_and_excluded_subfolder() {
        let (base, db, top) = tree("b2");
        let p = format!("{}/", crate::nfc(&top.to_string_lossy()));
        let id = db.create_root(&p, "Testbilder", "lightroom", None).unwrap();
        db.create_folder(id, "", None).unwrap();
        reconcile(&db, None, &|_| {}).unwrap();
        add_subfolders(&top);
        db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, 'Sub1/', 0)", [id]).unwrap();
        reconcile(&db, None, &|_| {}).unwrap();
        assert_eq!(present(&db), 3, "the new folder Sub2 came in by itself, the removed Sub1 not");
        let (rid, _, s) = add_folder(&db, &top, &|_| {}).unwrap();
        assert_eq!(rid, id, "no second root folder");
        // "+" on the root folder keeps a subfolder the user removed (`manage::open_whole`)
        assert_eq!(present(&db), 3);
        assert_eq!(FolderAdded { twins: Default::default(), ..s.clone() }, FolderAdded { new: 0, existing: 3, subfolders: 1, new_subfolders: 0, ..Default::default() });
        assert!(crate::manage::exclusions(&db.conn, id).contains("Sub1/"));
        // "+" on the removed folder itself brings it back
        add_folder(&db, &top.join("Sub1"), &|_| {}).unwrap();
        assert_eq!(present(&db), 6);
        drop(db);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// C: the parent folder is a root folder of the library, fenced; adding a subfolder opens exactly that one (with
    /// its subfolders), siblings stay out.
    #[test]
    fn add_folder_inside_root_folder() {
        let (base, db, top) = tree("c");
        add_folder(&db, &top, &|_| {}).unwrap();
        crate::manage::set_takes_new(&db, &top, false).unwrap();
        add_subfolders(&top);
        let (_, _, s) = add_folder(&db, &top.join("Sub1"), &|_| {}).unwrap();
        assert_eq!(FolderAdded { twins: Default::default(), ..s.clone() }, FolderAdded { new: 3, existing: 0, subfolders: 1, new_subfolders: 1, ..Default::default() });
        assert_eq!(present(&db), 5);
        let f = folders(&db);
        assert!(f.contains(&"Sub1/Deep/".to_string()) && !f.iter().any(|x| x.starts_with("Sub2")), "{f:?}");
        // the root folder itself stays fenced
        reconcile(&db, None, &|_| {}).unwrap();
        assert_eq!(present(&db), 5);
        drop(db);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// D (report 1.8.0-test.4): the parent folder is a root folder partly added from "Ordner ansehen" (marker '*' and
    /// '+' on the root, the photos left out excluded one by one, only '' known), a root folder of its own lies below
    /// the chosen folder. Adding the chosen folder takes in its photos and all its subfolders; the nested root folder
    /// keeps its photos and is not counted twice.
    #[test]
    fn add_folder_below_partly_added_root_with_nested_root() {
        let base = std::env::temp_dir().join(format!("graineo-reconcile-d-{}-{}", std::process::id(), crate::now()));
        let downloads = base.join("Downloads");
        let chosen = downloads.join("test images");
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join("keep.jpg"), b"x").unwrap();
        let db = Db::open(&base.join("library.sqlite")).unwrap();
        let p = format!("{}/", crate::nfc(&downloads.to_string_lossy()));
        let id = db.create_root(&p, "Downloads", "own", None).unwrap();
        db.create_folder(id, "", None).unwrap();
        // the photo chosen in "Ansehen" is in the library, the rest of the folder fenced off
        reconcile(&db, Some(id), &|_| {}).unwrap();
        for rel in ["*", "+", "left.jpg"] {
            db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, ?2, 0)", params![id, rel]).unwrap();
        }
        for (d, f) in [("", "left.jpg"), ("test images", "t1.jpg"), ("test images/a", "a1.jpg"), ("test images/a/b", "b1.jpg"), ("test images/hdr", "h1.jpg"), ("test images/hdr/x", "x1.jpg")] {
            std::fs::create_dir_all(downloads.join(d)).unwrap();
            std::fs::write(downloads.join(d).join(f), b"x").unwrap();
        }
        reconcile(&db, Some(id), &|_| {}).unwrap();
        assert_eq!(present(&db), 1, "only keep.jpg, the rest fenced off");
        // a root folder of its own below it (added at a time the parent was no root folder yet)
        let hdr = db.create_root(&format!("{}/", crate::nfc(&chosen.join("hdr").to_string_lossy())), "hdr", "own", None).unwrap();
        db.create_folder(hdr, "", None).unwrap();
        reconcile(&db, Some(hdr), &|_| {}).unwrap();
        assert_eq!(present(&db), 3, "keep.jpg, h1, x1");
        let (rid, _, s) = add_folder(&db, &chosen, &|_| {}).unwrap();
        assert_eq!(rid, id);
        assert_eq!(present(&db), 6, "t1, a1, b1 added");
        assert_eq!(FolderAdded { twins: Default::default(), ..s.clone() }, FolderAdded { new: 3, existing: 2, subfolders: 4, new_subfolders: 2, ..Default::default() });
        // nothing else of Downloads came in; the nested root folder is merged into Downloads with its photos (same IDs)
        assert!(db.roots().unwrap().iter().all(|r| r.id != hdr), "merged");
        assert_eq!(db.conn.query_row("SELECT count(*) FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND o.path LIKE 'test images/hdr/%' AND d.status = 0", [id], |r| r.get::<_, i64>(0)).unwrap(), 2);
        reconcile(&db, None, &|_| {}).unwrap();
        assert_eq!(present(&db), 6);
        drop(db);
        std::fs::remove_dir_all(&base).unwrap();
    }

    fn h1_setup(name: &str) -> (PathBuf, Db, i64, PathBuf) {
        let base = std::env::temp_dir().join(format!("graineo-h1-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let photos = base.join("Fotos");
        std::fs::create_dir_all(photos.join("Urlaub")).unwrap();
        std::fs::write(photos.join("Urlaub/A.JPG"), vec![1u8; 70_000]).unwrap();
        std::fs::write(photos.join("Urlaub/B.JPG"), vec![2u8; 80_000]).unwrap();
        let db = Db::open(&base.join("library.sqlite")).unwrap();
        let (root, _) = add_root(&db, &photos, &|_| {}).unwrap();
        (base, db, root, photos)
    }

    /// (file id, folder path) of `name` and the number of file rows.
    fn h1_where(db: &Db, name: &str) -> (i64, String, i64) {
        let (id, path) = db.conn.query_row("SELECT d.id, o.path FROM file d JOIN folder o ON o.id = d.folder WHERE d.name = ?1 AND d.status = 0", [name], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let n = db.conn.query_row("SELECT count(*) FROM file", [], |r| r.get(0)).unwrap();
        (id, path, n)
    }

    /// A folder renamed in the Finder inside an own root folder (to another name, then only in upper/lower case):
    /// the sync links the known entries to the new place, edits and ratings stay, no duplicate entries.
    #[test]
    fn renamed_folder_keeps_its_edits() {
        let (base, db, root, photos) = h1_setup("sync");
        let (a, path, n) = h1_where(&db, "A.JPG");
        assert_eq!((path.as_str(), n), ("Urlaub/", 2));
        db.conn.execute("UPDATE image SET stars = 4, changed = 1 WHERE file = ?1 AND copy IS NULL", [a]).unwrap();
        db.conn.execute("INSERT INTO develop_state(file, copy, settings, settings_time) VALUES(?1, '', '{\"exposure\":1.0}', 1)", [a]).unwrap();
        std::fs::rename(photos.join("Urlaub"), photos.join("Reise")).unwrap();
        let r = reconcile(&db, Some(root), &|_| {}).unwrap();
        assert_eq!(r.relinked, 2, "{r:?}");
        let (a2, path, n) = h1_where(&db, "A.JPG");
        assert_eq!((a2, path.as_str(), n), (a, "Reise/", 2));
        let stars: i64 = db.conn.query_row("SELECT stars FROM image WHERE file = ?1", [a], |r| r.get(0)).unwrap();
        assert_eq!(stars, 4);
        // only the case changes (case-insensitive volume: the old spelling still "exists")
        std::fs::rename(photos.join("Reise"), photos.join("reise")).unwrap();
        let listed: Vec<String> = std::fs::read_dir(&photos).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(listed.contains(&"reise".to_string()), "{listed:?}");
        reconcile(&db, Some(root), &|_| {}).unwrap();
        let (a3, path, n) = h1_where(&db, "A.JPG");
        assert_eq!((a3, path.as_str(), n), (a, "reise/", 2));
        let settings: String = db.conn.query_row("SELECT settings FROM develop_state WHERE file = ?1", [a], |r| r.get(0)).unwrap();
        assert!(settings.contains("exposure"));
        drop(db);
        let _ = std::fs::remove_dir_all(&base);
    }

    fn quick_with_stop<'a>(stop: &'a std::sync::atomic::AtomicBool, pause: &'a dyn Fn()) -> Options<'a> {
        Options { depth: Depth::Quick, write_now: None, progress: &|_| {}, count: &|_, _| {}, pause, ask_large: false, stop: Some(stop) }
    }

    /// 1.9: a run stopped in the middle keeps what it read (folder states, new files); the next run continues and the
    /// result equals an undisturbed run.
    #[test]
    fn stopped_sync_saves_and_continues() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let base = std::env::temp_dir().join(format!("graineo-stop-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let photos = base.join("Fotos");
        std::fs::create_dir_all(&photos).unwrap();
        let db = Db::open(&base.join("library.sqlite")).unwrap();
        let (root, _) = add_root(&db, &photos, &|_| {}).unwrap();
        for i in 0..30 {
            let d = photos.join(format!("F{i:02}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("A.JPG"), vec![i as u8; 1000]).unwrap();
            std::fs::write(d.join("B.JPG"), vec![i as u8; 2000]).unwrap();
        }
        // folder times a little in the past (a folder changed just now is never trusted as unchanged)
        let past = sysdirs::clock::now() - std::time::Duration::from_secs(3600);
        for e in std::fs::read_dir(&photos).unwrap().flatten().map(|e| e.path()).chain([photos.clone()]) {
            std::fs::File::open(&e).unwrap().set_modified(past).unwrap();
        }
        let stop = AtomicBool::new(false);
        let pauses = AtomicUsize::new(0);
        let pause = || {
            if pauses.fetch_add(1, Ordering::Relaxed) + 1 >= 12 {
                stop.store(true, Ordering::Relaxed);
            }
        };
        let e = run(&db, Some(root), &quick_with_stop(&stop, &pause)).unwrap_err();
        assert_eq!(e, STOPPED);
        let scans: i64 = db.conn.query_row("SELECT count(*) FROM folder_scan WHERE root=?1", [root], |r| r.get(0)).unwrap();
        let files: i64 = db.conn.query_row("SELECT count(*) FROM file", [], |r| r.get(0)).unwrap();
        assert!(scans >= 11 && files >= 20, "scans {scans} files {files}");
        // the next run looks only at the folders not saved yet
        let stop2 = AtomicBool::new(false);
        let pauses2 = AtomicUsize::new(0);
        let pause2 = || {
            pauses2.fetch_add(1, Ordering::Relaxed);
        };
        let r = run(&db, Some(root), &quick_with_stop(&stop2, &pause2)).unwrap();
        assert!(pauses2.load(Ordering::Relaxed) < 30, "{}", pauses2.load(Ordering::Relaxed));
        assert_eq!(r.newly_added as i64, 60 - files, "{r:?}");
        let files: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE status=0", [], |r| r.get(0)).unwrap();
        assert_eq!(files, 60);
        let r = run(&db, Some(root), &quick_with_stop(&stop2, &|| {})).unwrap();
        assert_eq!((r.newly_added, r.folders_unchanged), (0, 31), "{r:?}");
        drop(db);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 1.9: a run stopped after entering the photos of a renamed folder but before relinking: the next run still links
    /// them to the known entries, edits and ratings stay.
    #[test]
    fn stopped_sync_keeps_edits_of_moved_photos() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let (base, db, root, photos) = h1_setup("stop");
        let (a, _, _) = h1_where(&db, "A.JPG");
        db.conn.execute("UPDATE image SET stars = 4, changed = 1 WHERE file = ?1 AND copy IS NULL", [a]).unwrap();
        db.conn.execute("INSERT INTO develop_state(file, copy, settings, settings_time) VALUES(?1, '', '{\"exposure\":1.0}', 1)", [a]).unwrap();
        std::fs::rename(photos.join("Urlaub"), photos.join("Reise")).unwrap();
        let stop = AtomicBool::new(false);
        let pauses = AtomicUsize::new(0);
        let pause = || {
            if pauses.fetch_add(1, Ordering::Relaxed) + 1 >= 2 {
                stop.store(true, Ordering::Relaxed);
            }
        };
        assert_eq!(run(&db, Some(root), &quick_with_stop(&stop, &pause)).unwrap_err(), STOPPED);
        // the new entries are saved, the old ones not yet marked missing
        let n: i64 = db.conn.query_row("SELECT count(*) FROM file", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 4);
        let r = reconcile(&db, Some(root), &|_| {}).unwrap();
        assert_eq!(r.relinked, 2, "{r:?}");
        let (a2, path, n) = h1_where(&db, "A.JPG");
        assert_eq!((a2, path.as_str(), n), (a, "Reise/", 2));
        let stars: i64 = db.conn.query_row("SELECT stars FROM image WHERE file = ?1", [a], |r| r.get(0)).unwrap();
        assert_eq!(stars, 4);
        let settings: String = db.conn.query_row("SELECT settings FROM develop_state WHERE file = ?1", [a], |r| r.get(0)).unwrap();
        assert!(settings.contains("exposure"));
        drop(db);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A landscape-stored JPEG with EXIF orientation 6 (portrait photo).
    fn jpeg_rotated(path: &Path) {
        let img = image::RgbImage::from_fn(60, 40, |x, _| image::Rgb([(x * 4) as u8, 80, 160]));
        let mut j = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut j).encode_image(&img).unwrap();
        // APP1: Exif, big endian TIFF, IFD0 with one entry 0x0112 = 6
        let mut tiff = b"MM\0\x2a\0\0\0\x08".to_vec();
        tiff.extend([0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(&tiff);
        let len = (app1.len() + 2) as u16;
        let mut out = j[..2].to_vec();
        out.extend([0xff, 0xe1]);
        out.extend(len.to_be_bytes());
        out.extend(app1);
        out.extend(&j[2..]);
        std::fs::write(path, out).unwrap();
    }

    /// 1.9: a new photo gets its orientation when it is entered (not only in the post-processing), and its preview
    /// stands upright by the file's own orientation from the start.
    #[test]
    fn new_photo_gets_orientation_at_once() {
        let base = std::env::temp_dir().join(format!("graineo-orient-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let photos = base.join("Fotos");
        std::fs::create_dir_all(&photos).unwrap();
        jpeg_rotated(&photos.join("HOCH.JPG"));
        let db = Db::open(&base.join("library.sqlite")).unwrap();
        add_root(&db, &photos, &|_| {}).unwrap();
        let (o, exif): (Option<i64>, i64) = db.conn.query_row("SELECT orientation, exif FROM file WHERE name='HOCH.JPG'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((o, exif), (Some(6), 0), "orientation before the header pass");
        let (img, _) = crate::preview::load_upright(&photos.join("HOCH.JPG"), "JPG", 256, o).unwrap();
        assert!(img.height() > img.width(), "{}x{}", img.width(), img.height());
        drop(db);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// "Locate missing folder" accepts a target the sync already took in as new (untouched entries of a sync):
    /// they go, the known entries with their edits take their place. With an edit at the target it refuses.
    #[test]
    fn locate_missing_folder_replaces_untouched_sync_entries() {
        let (base, db, root, photos) = h1_setup("locate");
        let (a, _, _) = h1_where(&db, "A.JPG");
        let old_folder: i64 = db.conn.query_row("SELECT folder FROM file WHERE id = ?1", [a], |r| r.get(0)).unwrap();
        db.conn.execute("UPDATE image SET stars = 5, changed = 1 WHERE file = ?1", [a]).unwrap();
        std::fs::rename(photos.join("Urlaub"), photos.join("Reise")).unwrap();
        // the state an older version left: old entries missing, the sync took the folder in as new
        db.conn.execute("UPDATE file SET status = 1 WHERE folder = ?1", [old_folder]).unwrap();
        let run = db.new_run("sync", "").unwrap();
        let nf = db.create_folder(root, "Reise/", None).unwrap();
        for (name, size) in [("A.JPG", 70_000), ("B.JPG", 80_000)] {
            db.conn.execute("INSERT INTO file(folder, name, format, size) VALUES(?1, ?2, 'JPG', ?3)", params![nf, name, size]).unwrap();
            let id = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file, run) VALUES(?1, ?2)", params![id, run]).unwrap();
        }
        // an edit at the target: refused
        db.conn.execute("UPDATE image SET changed = 2 WHERE file = (SELECT id FROM file WHERE folder = ?1 AND name = 'B.JPG')", [nf]).unwrap();
        let e = crate::relink::plan(&db, old_folder, &photos.join("Reise")).unwrap_err();
        assert!(e.contains("nichts wird überschrieben"), "{e}");
        db.conn.execute("UPDATE image SET changed = NULL WHERE file IN (SELECT id FROM file WHERE folder = ?1)", [nf]).unwrap();
        let plan = crate::relink::plan(&db, old_folder, &photos.join("Reise")).unwrap();
        assert_eq!(plan.replace, vec![nf]);
        let out = crate::relink::execute(&db, &plan, Some(&crate::preview::Cache::open(&base.join("cache")))).unwrap();
        assert_eq!(out.found, 2);
        let (a2, path, n) = h1_where(&db, "A.JPG");
        assert_eq!((a2, path.as_str(), n), (a, "Reise/", 2));
        let stars: i64 = db.conn.query_row("SELECT stars FROM image WHERE file = ?1", [a], |r| r.get(0)).unwrap();
        assert_eq!(stars, 5);
        drop(db);
        let _ = std::fs::remove_dir_all(&base);
    }
}
