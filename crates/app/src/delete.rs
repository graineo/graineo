//! "Delete rejected photos": first determine (in the background), then ask honestly, then
//! execute (in the background) and show the result. Local files go to the macOS Trash (on a network drive into its
//! trash folder); nothing is deleted permanently.
//!
//! Kinds of rejected images:
//! - **on disk**: file (+ sidecars, optionally camera JPEG) to the Trash, entry removed;
//! - **file missing** (state "missing", e.g. old Lightroom entries): only the entry (option, on);
//! - **from Apple Photos**: deleted via Apple Photos ("Recently Deleted").
//!
//! Volumes that are not connected are skipped (file not lost, just not there right now).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::dialog::{self, Answer, Buttons};
use crate::App;

/// A rejected image of the list (captured when the dialog opens).
#[derive(Clone, Debug)]
pub struct Candidate {
    pub image: i64,
    pub file: i64,
    pub path: PathBuf,
    pub state: u8,
    pub copy: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// (image, file, sidecars) – present
    pub disk: Vec<(i64, PathBuf, Vec<PathBuf>)>,
    /// of those on network drives: they go to the drive's trash folder instead of the macOS Trash
    pub network: usize,
    pub bytes: u64,
    /// camera JPEGs with the same name next to on-disk images
    pub jpegs: Vec<PathBuf>,
    /// of `jpegs`: (RAW path, its camera JPEG, the JPEG's library image when it has one)
    pub jpeg_of: Vec<(PathBuf, PathBuf, Option<i64>)>,
    /// image IDs whose file is missing
    pub missing: Vec<i64>,
    /// (name, reason)
    pub skipped: Vec<(String, String)>,
    /// virtual copies (entry only, the file stays with the original)
    pub copies: Vec<i64>,
    /// (image, identifier) photos from Apple Photos: deleted via Apple Photos ("Recently Deleted")
    pub apple: Vec<(i64, String)>,
    /// of `disk`: photos of a viewed folder (no library entry, only the files go to the Trash)
    pub viewed: usize,
    /// what happens to RAW+JPEG pairs among the photos (`PairScope::note`), in brackets after the file count
    pub pair_note: Option<String>,
    /// whole pairs among them: their two files are one photo in the title
    pub pair_whole: usize,
    /// merged photos (HDR) that stay and have one of the photos to delete as a source
    pub merged_using: usize,
    /// of those: merged photos whose full resolution is not in the cache (without the sources only their preview stays)
    pub merged_unfinished: usize,
}

/// Which switches the dialog offers: only those that can be chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub jpegs: bool,
    pub missing: bool,
}

impl Plan {
    pub fn options(&self) -> Options {
        Options { jpegs: !self.jpegs.is_empty(), missing: !self.missing.is_empty() }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub trash: usize,
    pub files: usize,
    pub removed: usize,
    /// deleted in Apple Photos
    pub apple: usize,
    pub skipped: Vec<String>,
    pub error: Vec<String>,
    /// photos whose files could not go to the Trash: they stay in the library ("Erneut versuchen" deletes them again)
    pub failed: Vec<i64>,
}

#[derive(Default)]
pub struct State {
    pub plan: Option<Plan>,
    pub running: bool,
    pub outcome: Option<Outcome>,
    /// the library read right after deleting (same thread): the list is correct as soon as the result shows
    pub loaded: Option<crate::library_ui::Loaded>,
}

/// Sidecars of an image (X3F settings, XMP), as far as present. The XMP follows the library's naming: a JPEG/HEIC/TIFF
/// next to a same-named RAW has `NAME.JPG.xmp`; `NAME.xmp` then belongs to the RAW and is not touched.
fn companions(p: &Path) -> Vec<PathBuf> {
    companions_cached(p, &mut DirCache::default())
}

/// Folder listings, read once per folder (a deletion of many photos would otherwise list the folder per photo,
/// slow on network drives).
#[derive(Default)]
struct DirCache {
    dirs: std::collections::HashMap<PathBuf, Vec<PathBuf>>,
    /// number of real `read_dir` calls (test)
    reads: usize,
}

impl DirCache {
    fn list(&mut self, dir: &Path) -> &[PathBuf] {
        if !self.dirs.contains_key(dir) {
            self.reads += 1;
            let v = sysdirs::vfs::read_dir(dir).map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
            self.dirs.insert(dir.to_path_buf(), v);
        }
        &self.dirs[dir]
    }
    fn xmp_path(&mut self, p: &Path) -> PathBuf {
        match p.parent() {
            Some(d) => {
                let l = self.list(d).to_vec();
                library::xmp::path_to_listed(p, &l)
            }
            None => library::xmp::path_to(p),
        }
    }
}

fn companions_cached(p: &Path, cache: &mut DirCache) -> Vec<PathBuf> {
    let mut v = if engine::image_kind::of(p) == engine::image_kind::ImageKind::Foveon { crate::sidecar::companion_files(p) } else { Vec::new() };
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let own = cache.xmp_path(p);
    let both_names = own == p.with_extension("xmp");
    // `NAME.xmp` next to a JPEG is only ours if no other same-named image (e.g. NAME.TIF) in the folder owns it
    let candidates = if both_names {
        let mut c = vec![p.with_file_name(format!("{name}.xmp"))];
        if !other_image_owns(p, &own, cache) {
            c.insert(0, own.clone());
        }
        c
    } else {
        vec![own]
    };
    for x in candidates {
        if !v.contains(&x) {
            v.push(x);
        }
    }
    v.into_iter().filter(|x| x != p && x.exists()).collect()
}

/// Does another image with the same stem next to `p` use `xmp` as its sidecar?
fn other_image_owns(p: &Path, xmp: &Path, cache: &mut DirCache) -> bool {
    let Some(stem) = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()) else { return false };
    let Some(dir) = p.parent() else { return false };
    let siblings = cache.list(dir).to_vec();
    siblings.iter().any(|q| {
        q != p
            && q.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase() == stem)
            && q.file_name().and_then(|n| n.to_str()).and_then(library::format_from_extension).is_some()
            && library::xmp::path_to_listed(q, &siblings) == xmp
    })
}

/// The camera JPEG of the RAW `c` that goes along with it: (path as it is named in the folder, its library image).
/// One owner of "is this JPEG the camera JPEG of that RAW": [`library::pair_version::jpeg_beside`], the decision of
/// the grid (sizes included; a panorama of the same name is a photo of its own and stays). Only a RAW has one (a video
/// or a PSD next to a same-named JPEG has none). Without a library row (viewed folder, not synced yet) the name decides,
/// ignoring case; the real name comes from the folder, never from guessed extensions.
fn camera_jpegs(c: &Candidate, db: Option<&library::db::Db>, cache: &mut DirCache) -> Vec<(PathBuf, Option<i64>)> {
    use library::pair_version::Beside;
    if engine::image_kind::of(&c.path) == engine::image_kind::ImageKind::Done {
        return Vec::new();
    }
    let is_raw = c.path.file_name().and_then(|n| n.to_str()).and_then(library::format_from_extension).is_some_and(library::is_raw);
    let (true, Some(dir), Some(stem)) = (is_raw, c.path.parent(), c.path.file_stem().map(|s| s.to_string_lossy().to_lowercase())) else { return Vec::new() };
    let mut names: Vec<PathBuf> = cache
        .list(dir)
        .iter()
        .filter(|q| **q != c.path && q.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase() == stem) && q.file_name().and_then(|n| n.to_str()).and_then(library::format_from_extension) == Some("JPG"))
        .cloned()
        .collect();
    names.sort();
    // library photos: only the JPEG that is this RAW's camera JPEG (the last, as the grid hides only one); the rest of
    // the same name are photos of their own. Not in the library: the name decides.
    let mut half: Option<(i64, PathBuf)> = None;
    let mut outside = Vec::new();
    for q in names {
        let name = file_name(&q);
        match db.map_or(Beside::Unknown, |d| library::pair_version::jpeg_beside(&d.conn, c.file, &name)) {
            Beside::Own => {}
            Beside::Half(f) => {
                if half.as_ref().is_none_or(|(g, _)| f > *g) {
                    half = Some((f, q));
                }
            }
            Beside::Unknown => outside.push((q, None)),
        }
    }
    let image = |f: i64| db.and_then(|d| d.conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [f], |r| r.get::<_, i64>(0)).ok());
    half.into_iter().map(|(f, q)| (q, image(f))).chain(outside).collect()
}

/// Plan in the background (file sizes, locations reachable?) – can take a while with a sleeping NAS. `keep`: files
/// that stay although they are the camera JPEG of a RAW to delete (the other half of an opened pair, `PairScope::keep`).
pub fn plan(k: Vec<Candidate>, keep: &[PathBuf]) -> Plan {
    let db = library::db::Db::standard().ok();
    let mut p = Plan::default();
    let mut cache = DirCache::default();
    // JPEGs that are in the selection themselves are deleted as photos, not as the "camera JPEG" of a RAW
    // (compared without regard to case: on a volume that ignores it `x.JPG` and `x.jpg` are one file)
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let selected: std::collections::HashSet<String> = k.iter().map(|c| key(&c.path)).chain(keep.iter().map(|p| key(p))).collect();
    let mut going: Vec<i64> = Vec::new();
    for c in k {
        let name = c.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if c.copy {
            p.copies.push(c.image);
            continue;
        }
        // Photos from Apple Photos: never move library files to the Trash, delete via Apple Photos instead
        if library::apple_photos::in_photos_library(&c.path) {
            match library::apple_photos::uuid_from_path(&c.path) {
                Some(u) => p.apple.push((c.image, u)),
                None => p.skipped.push((name, crate::tr("Foto aus Apple Fotos ohne Kennung").into())),
            }
            continue;
        }
        // Original on an unreachable location (also if the sync has not noticed it yet): never take it for "missing" and
        // remove the entry – deleting waits until the location is connected again (no queue for deleting)
        let unreachable = c.state == 2 || (matches!(c.state, 0 | 1) && !c.path.exists() && db.as_ref().is_some_and(|d| !library::location::file_reachable(d, c.file)));
        if unreachable {
            p.skipped.push((name, crate::tr("Original nicht erreichbar – Löschen geht erst nach dem Verbinden").into()));
            continue;
        }
        let viewed = crate::library_ui::view_folder_guard::viewed(c.image);
        // a viewed folder on a network drive: no macOS Trash there and no library root for its trash folder – never
        // delete for good, skip with the reason
        if viewed && c.path.parent().is_some_and(library::network_trash::is_network) {
            p.skipped.push((name, crate::tr("Netzlaufwerk ohne Papierkorb – erst zur Bibliothek hinzufügen").into()));
            continue;
        }
        // a merged photo (HDR) has no file: it leaves the library through its own command, with a ⌘Z step
        if c.state as i64 == library::merge::STATUS_VIRTUAL {
            p.skipped.push((library::merge::shown_name(&name, library::merge::STATUS_VIRTUAL), crate::tr("HDR ohne eigene Datei – mit „HDR entfernen (Quellen bleiben)“ aus der Bibliothek nehmen").into()));
            continue;
        }
        match c.state {
            0 if c.path.exists() => {
                p.viewed += usize::from(viewed);
                p.bytes += sysdirs::vfs::metadata(&c.path).map(|m| m.len()).unwrap_or(0);
                for (j, image) in camera_jpegs(&c, db.as_ref(), &mut cache).into_iter().filter(|(j, _)| !selected.contains(&key(j))) {
                    if p.jpegs.contains(&j) {
                        continue;
                    }
                    p.bytes += sysdirs::vfs::metadata(&j).map(|m| m.len()).unwrap_or(0);
                    p.jpeg_of.push((c.path.clone(), j.clone(), image));
                    p.jpegs.push(j);
                }
                if c.path.parent().is_some_and(library::network_trash::is_network) {
                    p.network += 1;
                }
                p.disk.push((c.image, c.path.clone(), companions_cached(&c.path, &mut cache)));
                going.push(c.file);
            }
            0 | 1 => {
                p.missing.push(c.image);
                going.push(c.file);
            }
            _ => p.skipped.push((name, crate::tr("Zustand unbekannt").into())),
        }
    }
    if let Some(db) = db.as_ref().filter(|_| !going.is_empty()) {
        p.merged_using = library::merge::count_using(&db.conn, &going);
        // which of them have their finished picture in the cache (it opens and exports without the sources)
        let mut merges: Vec<i64> = going.iter().flat_map(|f| library::merge::using_source(&db.conn, *f)).filter(|m| !going.contains(m)).collect();
        merges.sort_unstable();
        merges.dedup();
        p.merged_unfinished = merges.iter().filter(|m| !library::merge::recipe(&db.conn, **m).is_some_and(|r| rawdev::merged::cached(&library::merge::cache_key(&r, &db.conn)))).count();
    }
    p
}

/// Execute (in the background). `stack_jpegs`: (RAW image, its camera JPEG's image) of stacked photos.
pub fn execute(p: Plan, with_jpegs: bool, remove_missing: bool, stack_jpegs: Vec<(i64, i64)>) -> Outcome {
    let _user = library::conn::as_user();
    let mut e = Outcome::default();
    // viewing a backup: nothing on the drive or in Apple Photos is deleted from there
    if let Err(x) = library::backup_view::refuse() {
        e.error.push(x);
        return e;
    }
    // the library first: files must never go to the trash while their entries cannot be removed (they would stay
    // as "missing" without a message)
    let db = match library::db::Db::standard() {
        Ok(db) => Some(db),
        Err(x) => {
            e.error.push(crate::trf!("Bibliothek: {x}", x = x));
            return e;
        }
    };
    // RAWs whose camera JPEG went to the trash with them
    let mut jpeg_gone: std::collections::HashSet<i64> = std::collections::HashSet::new();
    // library entries of camera JPEGs that went to the trash with their RAW (the entry must not stay behind as "missing")
    let mut jpeg_entries: Vec<i64> = Vec::new();
    // 1. disk → Trash (per image, so that one error does not stop everything)
    let mut removed: Vec<i64> = Vec::new();
    let mut cache = DirCache::default();
    PROGRESS.1.store(p.disk.len() + p.apple.len(), std::sync::atomic::Ordering::Relaxed);
    PROGRESS.0.store(0, std::sync::atomic::Ordering::Relaxed);
    for (b, path, sidecars) in &p.disk {
        PROGRESS.0.store(removed.len() + e.error.len(), std::sync::atomic::Ordering::Relaxed);
        let mut files = vec![path.clone()];
        files.extend(sidecars.iter().cloned());
        let mut with_jpeg = false;
        if with_jpegs {
            for (_, j, _) in p.jpeg_of.iter().filter(|(raw, j, _)| raw == path && j != path && !files.contains(j)).collect::<Vec<_>>() {
                files.push(j.clone());
                for c in companions_cached(j, &mut cache) {
                    if !files.contains(&c) {
                        files.push(c);
                    }
                }
                with_jpeg = true;
            }
        }
        // Network drive: no macOS Trash, the files move to the drive's trash folder (Settings → Storage)
        let network_root = path.parent().filter(|d| library::network_trash::is_network(d)).and_then(|d| db.as_ref().and_then(|db| db.root_to_path(d)));
        let outcome = match &network_root {
            Some(st) => library::network_trash::discard(Path::new(&st.path), &files, &library::card_import::today()).map_err(|x| {
                engine::log(&format!("delete: {} to the network trash failed: {x}", path.display()));
                x
            }),
            None => to_trash(&files).map_err(|f| {
                engine::log(&format!("delete: {} not moved to the Trash after {} tries ({:?}): {}", path.display(), f.tries, f.kind, f.detail));
                trash_reason(f.kind).to_string()
            }),
        };
        match outcome {
            Ok(n) => {
                e.trash += 1;
                e.files += n;
                removed.push(*b);
                // a photo of a viewed folder the sync took into the library meanwhile (a folder inside an own root
                // folder): its entry goes too, otherwise it would stay behind as a missing photo
                if crate::library_ui::view_folder_guard::viewed(*b) {
                    if let Some(i) = db.as_ref().and_then(|db| db.image_to_path(path)) {
                        removed.push(i);
                    }
                }
                if with_jpeg {
                    jpeg_gone.insert(*b);
                    jpeg_entries.extend(p.jpeg_of.iter().filter(|(raw, ..)| raw == path).filter_map(|(_, _, i)| *i));
                }
            }
            Err(x) => {
                e.error.push(format!("{}: {x}", file_name(path)));
                e.failed.push(*b);
            }
        }
    }
    // 2. missing files: entries only
    if remove_missing {
        removed.extend(p.missing.iter().copied());
    } else if !p.missing.is_empty() {
        e.skipped.push(crate::trf!("{a} Einträge fehlender Dateien behalten (Option aus)", a = p.missing.len()));
    }
    removed.extend(p.copies.iter().copied());
    // 3. Apple Photos: delete via Apple Photos (macOS asks once more itself), then entries and own sidecars
    if !p.apple.is_empty() {
        let uuids: Vec<String> = p.apple.iter().map(|(_, u)| u.clone()).collect();
        // a sync of Apple Photos that is reading right now must not put these photos back as new ones
        library::apple_photos::note_own_change();
        let answer = delete_in_apple_photos(&uuids);
        library::apple_photos::note_own_change();
        match answer {
            Ok(Some(gone)) => {
                for (b, u) in &p.apple {
                    if gone.contains(u) {
                        removed.push(*b);
                        e.apple += 1;
                        let xmp = library::apple_photos::sidecar_folder().join(format!("{u}.xmp"));
                        if xmp.exists() {
                            let _ = crate::system::trash::delete(&xmp);
                        }
                    }
                }
                if gone.len() < p.apple.len() {
                    e.skipped.push(crate::trf!("{a} in Apple Fotos nicht gefunden", a = dialog::count(p.apple.len() - gone.len(), crate::tr("Foto"), crate::tr("Fotos"))));
                }
            }
            Ok(None) => e.skipped.push(crate::trf!("{a} aus Apple Fotos: in Apple Fotos abgelehnt – bleiben", a = dialog::count(p.apple.len(), crate::tr("Foto"), crate::tr("Fotos")))),
            Err(x) => e.error.push(crate::trf!("Apple Fotos: {x}", x = x)),
        }
    }
    for (n, g) in &p.skipped {
        e.skipped.push(format!("{n}: {g}"));
    }
    if let Some(db) = &db {
        // Camera JPEG in the stack: its entry goes too if the file was deleted as well
        // only where the RAW and its JPEG really went to the trash (a failed RAW keeps its JPEG entry)
        let mut jpegs: Vec<i64> = if with_jpegs { stack_jpegs.iter().filter(|(raw, _)| jpeg_gone.contains(raw)).map(|x| x.1).collect() } else { Vec::new() };
        jpegs.extend(jpeg_entries);
        match db.remove_images(&removed, &jpegs) {
            Ok(n) => e.removed = n,
            Err(x) => e.error.push(crate::trf!("Bibliothek: {x}", x = x)),
        }
        if e.apple > 0 {
            library::apple_photos::note_own_change();
        }
    }
    e
}

/// Files to the system Trash (macOS Trash, Windows Recycle Bin, freedesktop trash), with retries for passing locks
/// (`library::trash_retry`; on Windows a file held open by another program makes the shell skip it). Window tests move
/// them into their own folder instead ([`TEST_TRASH`]), so a test never fills the user's Trash.
fn to_trash(files: &[PathBuf]) -> Result<usize, library::trash_retry::Failure> {
    #[cfg(test)]
    if let Some(dir) = TEST_TRASH.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        let fail = |detail: String| library::trash_retry::Failure { kind: library::trash_retry::Kind::Other, detail, tries: 1 };
        for f in files {
            let name = f.file_name().ok_or_else(|| fail(format!("{}: no file name", f.display())))?;
            sysdirs::vfs::rename(f, dir.join(name)).map_err(|x| fail(x.to_string()))?;
        }
        return Ok(files.len());
    }
    library::trash_retry::delete_all(files).map(|()| files.len())
}

/// Originals of a moving import to the Trash ([`to_trash`]: a window test's own folder instead of the system Trash).
pub(crate) fn to_trash_files(files: &[PathBuf]) -> Result<(), String> {
    to_trash(files).map(|_| ()).map_err(|f| f.detail)
}

/// Why a photo stayed, in the words of the interface (the technical text goes to the log).
fn trash_reason(kind: library::trash_retry::Kind) -> &'static str {
    match kind {
        library::trash_retry::Kind::InUse => crate::tr("Datei ist in einem anderen Programm geöffnet"),
        library::trash_retry::Kind::Denied => crate::tr("Keine Berechtigung"),
        library::trash_retry::Kind::Other => crate::tr("Papierkorb nicht möglich"),
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Window tests: the folder deleted files are moved to instead of the system Trash.
#[cfg(test)]
pub(crate) static TEST_TRASH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Window tests: answer the question "… löschen?" with the main button as soon as the plan is there.
#[cfg(test)]
pub(crate) static TEST_CONFIRM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Delete via Apple Photos: `Some(deleted identifiers)` or `None` if declined in the dialog.
#[cfg(target_os = "macos")]
fn delete_in_apple_photos(uuids: &[String]) -> Result<Option<Vec<String>>, String> {
    if let Some(r) = fake_apple_delete(uuids) {
        return r;
    }
    match crate::photokit::delete(uuids)? {
        crate::photokit::Deleted::Ja(v) => Ok(Some(v)),
        crate::photokit::Deleted::Cancelled => Ok(None),
    }
}

#[cfg(not(target_os = "macos"))]
fn delete_in_apple_photos(uuids: &[String]) -> Result<Option<Vec<String>>, String> {
    if let Some(r) = fake_apple_delete(uuids) {
        return r;
    }
    Err(crate::tr("Apple Fotos gibt es nur auf dem Mac").into())
}

/// Test hook (only with `GRAINEO_DATA_DIR` and `GRAINEO_NO_PHOTOKIT`): Apple Photos is never asked; the deletion
/// "succeeds" for every identifier after `GRAINEO_PHOTOKIT_DELETE_MS` (default 1500 ms, the time the system dialog
/// takes), so the whole path – trash, Apple Photos, library, result – runs without a Photos library.
fn fake_apple_delete(uuids: &[String]) -> Option<Result<Option<Vec<String>>, String>> {
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() || engine::env::var_os("GRAINEO_NO_PHOTOKIT").is_none() {
        return None;
    }
    let ms = engine::env::var("GRAINEO_PHOTOKIT_DELETE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
    sysdirs::thread::sleep(std::time::Duration::from_millis(ms));
    engine::log(&format!("delete: Apple Photos simulated (GRAINEO_NO_PHOTOKIT), {} photo(s)", uuids.len()));
    Some(Ok(Some(uuids.to_vec())))
}

/// The notice in the status after a deletion without errors or skipped photos (instead of a result window).
fn done_text(e: &Outcome) -> engine::text::Text {
    let photos = |n: usize| crate::activity_done::count(n, "Foto", "Fotos");
    match (e.trash, e.apple) {
        (0, 0) => engine::text!("{a} aus der Bibliothek entfernt", a = crate::activity_done::count(e.removed, "Eintrag", "Einträge")),
        (t, 0) => engine::text!("{a} in den Papierkorb verschoben", a = photos(t)),
        (0, a) => engine::text!("{a} in Apple Fotos gelöscht (dort 30 Tage unter „Zuletzt gelöscht“)", a = photos(a)),
        (t, a) => engine::text!("{a} gelöscht · {b} → Papierkorb · {c} → Apple Fotos „Zuletzt gelöscht“", a = photos(t + a), b = dialog::number(t), c = dialog::number(a)),
    }
}

static STATE: Mutex<Option<Arc<Mutex<State>>>> = Mutex::new(None);

/// Photos being deleted right now: not opened or preloaded again until the run ends ([`App::release_for_delete`]).
static HELD: Mutex<Vec<i64>> = Mutex::new(Vec::new());

/// Is this photo being deleted right now (do not open it)?
pub fn held(image: i64) -> bool {
    HELD.lock().map(|h| h.contains(&image)).unwrap_or(false)
}

/// Progress of the running deletion for the status: (photos done, photos total).
static PROGRESS: (std::sync::atomic::AtomicUsize, std::sync::atomic::AtomicUsize) = (std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));

/// "Fotos löschen · 12 von 40" for the status in the title bar.
/// Window tests: the plan of the open question (`None` while it is still being determined).
#[cfg(test)]
pub(crate) fn planned() -> Option<Plan> {
    state().lock().unwrap().plan.clone()
}

pub fn status_text() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let (done, total) = (PROGRESS.0.load(Relaxed), PROGRESS.1.load(Relaxed));
    if total == 0 {
        crate::tr("Fotos löschen").to_string()
    } else {
        crate::trf!("Fotos löschen · {a} von {b}", a = (done + 1).min(total), b = total)
    }
}

/// Deleting is running (status in the title bar).
pub fn running() -> bool {
    state().lock().map(|z| z.running).unwrap_or(false)
}

/// Window tests: no plan, no outcome of an earlier test (a test reading the plan of its own question would take the old one).
#[cfg(test)]
pub(crate) fn reset_for_test() {
    *STATE.lock().unwrap() = None;
}

fn state() -> Arc<Mutex<State>> {
    STATE.lock().unwrap().get_or_insert_with(Arc::default).clone()
}

impl App {
    /// Dialog "Delete rejected photos?" (destructive): first determine, then ask, then result.
    pub(crate) fn delete_dialog(&mut self, ctx: &egui::Context) {
        let z = state();
        // on open: capture candidates, plan in the background
        if self.delete_info.is_none() {
            self.delete_info = Some((0, 0, 0));
            // Selection (Del) or – without selection – all rejected photos; RAW+JPEG pairs as the grid shows them
            let ids: Vec<i64> = match &self.delete_selection {
                Some(v) => v.clone(),
                None => self.entries.iter().filter(|e| e.meta.flag == engine::meta::Flag::Reject).map(|e| e.image).collect(),
            };
            let scope = self.lib.pair_scope(&ids, crate::library_ui::PairAction::Delete);
            let (k, keep) = self.delete_candidates(&scope);
            let (pair_note, pair_whole) = (scope.note(), scope.whole);
            *z.lock().unwrap() = State::default();
            let z2 = z.clone();
            let c = ctx.clone();
            sysdirs::thread::spawn(move || {
                let p = Plan { pair_note, pair_whole, ..plan(k, &keep) };
                z2.lock().unwrap().plan = Some(p);
                c.request_repaint();
            });
        }
        let (plan, running, outcome) = {
            let g = z.lock().unwrap();
            (g.plan.clone(), g.running, g.outcome.clone())
        };
        // after the run: re-read the library once
        if self.delete_done_reload && outcome.is_some() {
            engine::log("delete: done, re-reading library");
            self.delete_done_reload = false;
            self.current = None;
            self.cache.clear();
            let loaded = z.lock().unwrap().loaded.take();
            self.lib.after_delete(loaded);
            self.sync_source(true);
            // continue with the right neighbour (to look at and possibly delete right away) if the active photo is gone
            if let Some(n) = self.delete_neighbor.take() {
                let gone = self.lib.active_image().is_none_or(|a| !self.entries.iter().any(|e| e.image == a));
                if gone && self.entries.iter().any(|e| e.image == n) {
                    self.lib.set_active(n);
                    self.sync_source(false);
                }
            }
        }
        // Result
        if let Some(e) = outcome {
            // everything went where the question said, nothing skipped, no error: the result would only confirm it – a
            // notice in the status instead of a second window that has to be closed (tester feedback: one more click per
            // deletion). Errors and skipped photos keep the result window with the details.
            if e.error.is_empty() && e.skipped.is_empty() {
                // straight into the status of the title bar: `self.status` is overwritten right away by "Lade …" of the
                // photo that takes the deleted one's place
                self.notes.done(crate::show_text(&done_text(&e)), ctx.input(|i| i.time));
                self.confirm_delete = false;
                self.delete_selection = None;
                *z.lock().unwrap() = State::default();
                return;
            }
            let verdict = if !e.error.is_empty() { dialog::Verdict::Red } else if !e.skipped.is_empty() { dialog::Verdict::Yellow } else { dialog::Verdict::Green };
            let title = if e.error.is_empty() { if self.delete_selection.is_some() { crate::tr("Fotos gelöscht").to_string() } else { crate::tr("Abgelehnte Fotos gelöscht").to_string() } } else { crate::trf!("Gelöscht – {a}", a = dialog::count(e.error.len(), crate::tr("Fehler"), crate::tr("Fehler"))) };
            // one below the other and in Photos: how many, and where to (sidecars and library entries go without saying)
            let mut parts = vec![crate::trf!("{a} gelöscht", a = dialog::count(e.trash + e.apple, crate::tr("Foto"), crate::tr("Fotos")))];
            if e.trash > 0 && e.apple > 0 {
                parts.push(crate::trf!("{a} aus der Bibliothek → Papierkorb", a = dialog::number(e.trash)));
                parts.push(crate::trf!("{a} aus Apple Fotos → „Zuletzt gelöscht“ (30 Tage)", a = dialog::number(e.apple)));
            } else if e.apple > 0 {
                parts.push(crate::tr("aus Apple Fotos → „Zuletzt gelöscht“ (30 Tage)").to_string());
            } else if e.trash > 0 {
                parts.push(crate::tr("in den Papierkorb").to_string());
            }
            if !e.skipped.is_empty() {
                parts.push(crate::trf!("{a} übersprungen", a = dialog::number(e.skipped.len())));
            }
            let details: Vec<String> = e.error.iter().map(|f| crate::trf!("Fehler: {f}", f = f)).chain(e.skipped.iter().map(|u| crate::trf!("Übersprungen: {u}", u = u))).collect();
            let buttons = if e.failed.is_empty() { Buttons::close() } else { Buttons { primary: Some((crate::tr("Erneut versuchen"), dialog::Style::Normal, true)), ..Buttons::close() } };
            let a = dialog::show(ctx, "loeschen-ergebnis", &title, dialog::WIDTH, |ui| dialog::outcome(ui, verdict, &parts.join("\n"), &details), buttons);
            if a == Answer::Primary && !e.failed.is_empty() {
                // the same question again for the photos that stayed (they are still in the library)
                engine::log(&format!("delete: retry for {} photo(s)", e.failed.len()));
                *z.lock().unwrap() = State::default();
                self.delete_selection = Some(e.failed.clone());
                self.delete_info = None;
                return;
            }
            if a != Answer::Open {
                self.confirm_delete = false;
                self.delete_selection = None;
                *z.lock().unwrap() = State::default();
            }
            return;
        }
        let Some(p) = plan else {
            let wer = if self.delete_selection.is_some() { crate::tr("Fotos") } else { crate::tr("Abgelehnte Fotos") };
            let a = dialog::show(ctx, "loeschen", &crate::trf!("{who} werden ermittelt …", who = wer), dialog::WIDTH, |ui| dialog::progress(ui, None, crate::tr("Dateien prüfen …")), Buttons::destructive(crate::tr("In den Papierkorb"), false));
            if a == Answer::Cancel {
                self.confirm_delete = false;
                self.delete_selection = None;
            }
            return;
        };
        let n = p.disk.len() + p.missing.len() + p.copies.len() + p.apple.len();
        let only_apple = !p.apple.is_empty() && n == p.apple.len();
        let selection_mode = self.delete_selection.is_some();
        let only_copies = n > 0 && n == p.copies.len() && p.skipped.is_empty();
        // a whole RAW+JPEG pair is one photo (its two files are named below)
        let pictures = (n + p.skipped.len()).saturating_sub(p.pair_whole).max(usize::from(n > 0));
        let title = match (n == 0 && p.skipped.is_empty(), selection_mode) {
            _ if only_copies => crate::trf!("{a} löschen?", a = dialog::count(n, crate::tr("virtuelle Kopie"), crate::tr("virtuelle Kopien"))),
            (true, true) => crate::tr("Nichts zu löschen").to_string(),
            (true, false) => crate::tr("Keine abgelehnten Fotos").to_string(),
            (false, true) => crate::trf!("{a} löschen?", a = dialog::count(pictures, crate::tr("Foto"), crate::tr("Fotos"))),
            (false, false) => crate::trf!("{a} löschen?", a = dialog::count(pictures, crate::tr("abgelehntes Foto"), crate::tr("abgelehnte Fotos"))),
        };
        let (mut with_jpegs, mut missing) = (self.delete_jpegs, self.delete_missing);
        let running_snapshot = running;
        // Only photos from Apple Photos: macOS asks there itself anyway (cannot be turned off) – no second prompt
        let a = if only_apple && !running {
            Answer::Primary
        } else {
            dialog::show(
            ctx,
            "loeschen",
            &title,
            dialog::WIDTH,
            |ui| {
                if n == 0 && p.skipped.is_empty() {
                    dialog::text(ui, if selection_mode { crate::tr("Es ist kein Foto ausgewählt, das sich löschen lässt.") } else { crate::tr("Kein Foto abgelehnt") });
                    return;
                }
                if only_apple {
                    dialog::chip(ui, &crate::trf!("{a} aus Apple Fotos → „Zuletzt gelöscht“ in Apple Fotos", a = dialog::count(p.apple.len(), crate::tr("Foto"), crate::tr("Fotos"))));
                    dialog::hint(ui, crate::tr("Mit iCloud-Fotos auch auf iPhone, iPad und allen anderen Geräten gelöscht; 30 Tage zurückholbar."));
                    dialog::text(ui, crate::tr("Bearbeitungen, Bewertungen, Stichwörter und Sammlungen werden endgültig gelöscht."));
                    ui.allocate_ui(egui::vec2(ui.available_width(), 26.0), |ui| {
                        if running_snapshot {
                            dialog::progress(ui, None, crate::tr("wartet auf Apple Fotos …"));
                        }
                    });
                    return;
                }
                if only_copies {
                    dialog::text(ui, crate::tr("Virtuelle Kopien werden mit ihrer Entwicklung endgültig gelöscht. Die Fotos bleiben."));
                    ui.allocate_ui(egui::vec2(ui.available_width(), 26.0), |ui| {
                        if running_snapshot {
                            dialog::progress(ui, None, crate::tr("löscht …"));
                        }
                    });
                    return;
                }
                // the "permanently deleted" sentence only where something really leaves the library
                if !p.disk.is_empty() && p.viewed == p.disk.len() {
                    // only photos of a viewed folder: nothing of them is in the library
                    dialog::text(ui, crate::tr("Die Dateien (mit XMP daneben) kommen in den Papierkorb."));
                } else if !p.disk.is_empty() {
                    dialog::text(ui, crate::tr("Die Dateien (mit XMP daneben) kommen in den Papierkorb. Bearbeitungen, Bewertungen, Stichwörter und Sammlungen werden endgültig gelöscht."));
                } else if !p.copies.is_empty() || !p.apple.is_empty() || (missing && !p.missing.is_empty()) {
                    dialog::text(ui, crate::tr("Bearbeitungen, Bewertungen, Stichwörter und Sammlungen werden endgültig gelöscht."));
                }
                // the files on disk in one row; with pairs the files are counted and the note in brackets says why
                if !p.disk.is_empty() {
                    dialog::chip(ui, &disk_line(&p));
                }
                if !p.missing.is_empty() {
                    dialog::chip(ui, &crate::trf!("{a}, deren Datei fehlt → nur aus der Bibliothek", a = dialog::count(p.missing.len(), crate::tr("Eintrag"), crate::tr("Einträge"))));
                }
                if !p.copies.is_empty() {
                    dialog::chip(ui, &crate::trf!("{a} → nur aus der Bibliothek", a = dialog::count(p.copies.len(), crate::tr("virtuelle Kopie"), crate::tr("virtuelle Kopien"))));
                }
                if !p.apple.is_empty() {
                    dialog::chip(ui, &crate::trf!("{a} aus Apple Fotos → „Zuletzt gelöscht“ in Apple Fotos", a = dialog::count(p.apple.len(), crate::tr("Foto"), crate::tr("Fotos"))));
                    dialog::hint(ui, crate::tr("Mit iCloud-Fotos auch auf iPhone, iPad und allen anderen Geräten gelöscht; 30 Tage zurückholbar."));
                }
                if p.network > 0 {
                    dialog::hint(ui, &crate::trf!("{a} davon auf Netzlaufwerken → Papierkorb-Ordner des Laufwerks (Einstellungen → Speicher)", a = dialog::number(p.network)));
                }
                let finished = p.merged_using.saturating_sub(p.merged_unfinished);
                if finished > 0 {
                    dialog::warning(ui, &crate::trf!("{a}: bleibt mit dem fertigen Bild erhalten, lässt sich ohne die Quellen aber nicht mehr ändern oder neu berechnen.", a = dialog::count(finished, crate::tr("HDR-Foto aus diesen Aufnahmen"), crate::tr("HDR-Fotos aus diesen Aufnahmen"))));
                }
                if p.merged_unfinished > 0 {
                    dialog::warning(ui, &crate::trf!("{a}: noch nicht in voller Auflösung berechnet – ohne die Quellen bleibt nur die Vorschau. Vorher öffnen und hineinzoomen oder exportieren.", a = dialog::count(p.merged_unfinished, crate::tr("HDR-Foto aus diesen Aufnahmen"), crate::tr("HDR-Fotos aus diesen Aufnahmen"))));
                }
                if !p.skipped.is_empty() {
                    let unreachable = p.skipped.iter().filter(|(_, r)| r == crate::tr("Original nicht erreichbar – Löschen geht erst nach dem Verbinden")).count();
                    if unreachable > 0 {
                        dialog::hint(ui, &crate::trf!("{a}: Original nicht erreichbar – Löschen geht erst, wenn der Speicherort verbunden ist", a = dialog::count(unreachable, crate::tr("Foto"), crate::tr("Fotos"))));
                    }
                    if p.skipped.len() > unreachable {
                        dialog::hint(ui, &crate::trf!("{a} übersprungen", a = dialog::number(p.skipped.len() - unreachable)));
                    }
                }
                // only options that can be chosen; no frame without a switch
                let shown = p.options();
                if shown.jpegs || shown.missing {
                    dialog::options(ui, |ui| {
                        if shown.jpegs {
                            dialog::option(ui, &mut with_jpegs, crate::tr("Kamera-JPEGs mitlöschen"), &crate::trf!("{a} gefunden", a = dialog::count(p.jpegs.len(), crate::tr("gleichnamige Datei"), crate::tr("gleichnamige Dateien"))), None);
                        }
                        if shown.jpegs && shown.missing {
                            ui.add_space(2.0);
                        }
                        if shown.missing {
                            dialog::option(ui, &mut missing, crate::tr("Einträge fehlender Dateien entfernen"), &crate::trf!("{a} – nur die Bibliothek, keine Datei", a = dialog::count(p.missing.len(), crate::tr("Eintrag"), crate::tr("Einträge"))), None);
                        }
                    });
                }
                ui.allocate_ui(egui::vec2(ui.available_width(), 26.0), |ui| {
                    if running_snapshot {
                        dialog::progress(ui, None, crate::tr("löscht …"));
                    }
                });
            },
            if n == 0 {
                Buttons::close()
            } else if only_apple {
                Buttons::destructive(crate::tr("In Apple Fotos löschen"), !running)
            } else if !p.apple.is_empty() || p.disk.is_empty() {
                Buttons::destructive(crate::tr("Löschen"), !running)
            } else {
                Buttons::destructive(crate::tr("In den Papierkorb"), !running)
            },
            )
        };
        self.delete_jpegs = with_jpegs;
        self.delete_missing = missing;
        // Test hook: GRAINEO_DELETE_YES=<s> confirms that many seconds after start
        let a = match engine::env::var("GRAINEO_DELETE_YES").ok().and_then(|v| v.parse::<f64>().ok()) {
            Some(t) if a == Answer::Open && !running => {
                static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                if ctx.input(|i| i.time) > t && !ONCE.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    engine::log("delete: confirmed by test hook");
                    Answer::Primary
                } else {
                    a
                }
            }
            _ => a,
        };
        #[cfg(test)]
        let a = if a == Answer::Open && !running && n > 0 && TEST_CONFIRM.load(std::sync::atomic::Ordering::SeqCst) { Answer::Primary } else { a };
        match a {
            Answer::Primary if n > 0 && !running => {
                z.lock().unwrap().running = true;
                // Remember neighbour: the first photo right after the deleted ones, otherwise the last one before them
                let gone: std::collections::HashSet<i64> = p.disk.iter().map(|x| x.0).chain(p.missing.iter().copied()).chain(p.copies.iter().copied()).chain(p.apple.iter().map(|x| x.0)).collect();
                let pos: Vec<usize> = self.entries.iter().enumerate().filter(|(_, e)| gone.contains(&e.image)).map(|(i, _)| i).collect();
                self.delete_neighbor = pos.last().and_then(|&l| self.entries[l + 1..].iter().find(|e| !gone.contains(&e.image))).or_else(|| pos.first().and_then(|&f| self.entries[..f].iter().rev().find(|e| !gone.contains(&e.image)))).map(|e| e.image);
                // graineo itself must not hold the files open while they go (Windows refuses to move an open file)
                self.release_for_delete(&gone);
                // Stack: camera JPEG entries of the on-disk images
                let stack: Vec<(i64, i64)> = p.disk.iter().filter_map(|(b, ..)| Some((*b, self.lib.sidecar_jpeg_of(*b)?))).collect();
                let z2 = z.clone();
                let c = ctx.clone();
                let ticket = self.lib.load_ticket();
                sysdirs::thread::spawn(move || {
                    // a panic (trash, odd path) must not leave the dialog "running" for good
                    let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(p, with_jpegs, missing, stack)))
                        .unwrap_or_else(|_| Outcome { error: vec![crate::tr("Interner Fehler beim Löschen – bitte die Bibliothek prüfen").to_string()], ..Outcome::default() });
                    engine::log(&format!("delete: {e:?}"));
                    let loaded = library::db::Db::read_only(&library::db_path()).ok().and_then(|db| ticket.load(&db).ok());
                    let mut g = z2.lock().unwrap_or_else(|x| x.into_inner());
                    HELD.lock().unwrap_or_else(|x| x.into_inner()).clear();
                    g.running = false;
                    g.loaded = loaded;
                    g.outcome = Some(e);
                    c.request_repaint();
                });
                self.delete_done_reload = true;
            }
            Answer::Cancel if !running => {
                self.confirm_delete = false;
                self.delete_selection = None;
            }
            _ => {}
        }
    }

    /// Let go of everything graineo holds of the photos about to be deleted: the open photo moves to its neighbour,
    /// preloaded photos are dropped and their preloads cancelled, so no memory map or open file of the engine keeps a
    /// file (on Windows the shell skips an open file: "Some operations were aborted"). Until the run ends these photos
    /// are not opened again ([`held`]). Never waits: the engine lets go in the background, the Trash call retries.
    fn release_for_delete(&mut self, gone: &std::collections::HashSet<i64>) {
        *HELD.lock().unwrap_or_else(|x| x.into_inner()) = gone.iter().copied().collect();
        self.save_if_unsaved();
        let is_gone = |entries: &[crate::Entry], i: usize| entries.get(i).is_some_and(|e| gone.contains(&e.image));
        if self.current.as_ref().is_some_and(|c| is_gone(&self.entries, c.index)) {
            match self.delete_neighbor.and_then(|n| self.entries.iter().position(|e| e.image == n)) {
                Some(n) => self.select(n, false),
                None => {
                    if let Some(c) = self.current.take() {
                        self.shown_doc.clear();
                        self.worker.send(engine::jobs::Job::release_and_forget(c.loaded, &self.shown_doc));
                    }
                }
            }
        }
        let entries = std::mem::take(&mut self.entries);
        self.cancel_prefetches(|n| !is_gone(&entries, n));
        let (drop, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cache).into_iter().partition(|(i, _)| is_gone(&entries, *i));
        self.cache = keep;
        self.entries = entries;
        for (_, l) in drop {
            self.worker.send(engine::jobs::Job::release_and_forget(l, &self.shown_doc));
        }
    }

    /// Candidates of a delete for these photos (`scope.images`; the hidden half of a closed pair is no entry of the list,
    /// the library knows it) and the files that stay (`scope.keep`).
    fn delete_candidates(&self, scope: &crate::library_ui::PairScope) -> (Vec<Candidate>, Vec<PathBuf>) {
        let k = scope
            .images
            .iter()
            .filter_map(|&b| match self.entries.iter().find(|e| e.image == b) {
                Some(e) => Some(Candidate { image: e.image, file: e.file, path: e.path.clone(), state: e.state, copy: e.copy.is_some() }),
                None => self.lib.source_of(b).map(|s| Candidate { image: s.image, file: s.file, path: s.path, state: s.state, copy: s.copy.is_some() }),
            })
            .collect();
        let keep = scope.keep.iter().filter_map(|&b| self.lib.source_of(b)).map(|s| s.path).collect();
        (k, keep)
    }

    /// The photos a delete (or ⌫ in a collection) applies to: the selection, otherwise the active photo (as shown; the
    /// RAW+JPEG pairs among them are resolved by `LibraryView::pair_scope`).
    pub(crate) fn delete_targets(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self.selection().iter().filter_map(|&i| self.entries.get(i)).map(|e| e.image).collect();
        if ids.is_empty() {
            ids.extend(self.active_entry().and_then(|i| self.entries.get(i)).map(|e| e.image));
        }
        ids
    }

    /// Del / ⌫ (outside a collection), ⌘⌫ and "Move to Trash …" in the menu: move the selected photos (grid, film
    /// strip) or the active photo to the Trash after confirmation. Uses the same dialog as "Delete rejected".
    pub(crate) fn request_delete(&mut self) {
        if self.confirm_delete || (self.in_grid() && self.lib.not_in_catalog_view()) {
            return;
        }
        if self.in_grid() {
            if self.lib.series_ask_scope(crate::library_ui::ScopeKind::Delete) {
                return;
            }
            self.sync_source(true);
        }
        let ids = self.delete_targets();
        if ids.is_empty() {
            return;
        }
        engine::log(&format!("delete: photo delete asked for {} photo(s)", ids.len()));
        self.delete_selection = Some(ids);
        self.delete_info = None;
        self.confirm_delete = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_photos_go_through_apple_photos_never_to_trash() {
        let dir = sysdirs::temp_dir().join(format!("graineo-delete-apple-{}", sysdirs::process::id()));
        let file = dir.join("Test.photoslibrary/originals/A/ABC-123.heic");
        sysdirs::vfs::create_dir_all(file.parent().unwrap()).unwrap();
        sysdirs::vfs::write(&file, b"heic").unwrap();
        let p = plan(vec![Candidate { image: 7, file: 1, path: file.clone(), state: 0, copy: false }], &[]);
        assert_eq!(p.apple, vec![(7, "ABC-123".to_string())]);
        assert!(p.disk.is_empty() && p.missing.is_empty() && p.skipped.is_empty());
        assert!(file.exists());
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    /// A photo of a viewed folder (negative ID) on a local disk goes to the Trash like any other file; the plan counts
    /// it as viewed (the dialog then leaves out the sentence about library data). Planning touches no file.
    #[test]
    fn viewed_photo_planned_for_the_trash_only() {
        let dir = sysdirs::temp_dir().join(format!("graineo-delete-viewed-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let file = dir.join("v.png");
        sysdirs::vfs::write(&file, b"png").unwrap();
        let p = plan(vec![Candidate { image: -7, file: -7, path: file.clone(), state: 0, copy: false }], &[]);
        assert_eq!((p.disk.len(), p.viewed, p.skipped.len()), (1, 1, 0));
        assert!(file.exists());
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn options_only_when_selectable() {
        let mut p = Plan::default();
        assert_eq!(p.options(), Options { jpegs: false, missing: false });
        p.disk.push((1, PathBuf::from("a.CR2"), vec![]));
        assert_eq!(p.options(), Options { jpegs: false, missing: false });
        p.jpegs.push(PathBuf::from("a.JPG"));
        assert_eq!(p.options(), Options { jpegs: true, missing: false });
        p.missing.push(2);
        assert_eq!(p.options(), Options { jpegs: true, missing: true });
        p.jpegs.clear();
        assert_eq!(p.options(), Options { jpegs: false, missing: true });
    }

    /// The XMP goes to the Trash with its photo; in a RAW+JPEG pair each file takes only its own XMP.
    #[test]
    fn companions_follow_xmp_naming_of_pairs() {
        let dir = sysdirs::temp_dir().join(format!("graineo-delete-xmp-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for n in ["a.CR2", "a.xmp", "a.JPG", "a.JPG.xmp", "b.JPG", "b.xmp", "c.CR2"] {
            sysdirs::vfs::write(dir.join(n), b"x").unwrap();
        }
        assert_eq!(companions(&dir.join("a.CR2")), vec![dir.join("a.xmp")]);
        assert_eq!(companions(&dir.join("a.JPG")), vec![dir.join("a.JPG.xmp")]);
        // JPEG without RAW: NAME.xmp is its own
        assert_eq!(companions(&dir.join("b.JPG")), vec![dir.join("b.xmp")]);
        assert!(companions(&dir.join("c.CR2")).is_empty());
        // to the Trash (here: the drive's trash folder, same logic as on a NAS): photo and XMP, not the neighbour's XMP
        let files = vec![dir.join("a.JPG"), dir.join("a.JPG.xmp")];
        library::network_trash::discard(&dir, &files, "2026-01-01").unwrap();
        assert!(!dir.join("a.JPG").exists() && !dir.join("a.JPG.xmp").exists());
        assert!(dir.join("a.CR2").exists() && dir.join("a.xmp").exists());
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    /// Many JPEGs in one folder: the folder is listed once, the result is the same as without the cache.
    #[test]
    fn many_jpegs_list_the_folder_once() {
        let dir = sysdirs::temp_dir().join(format!("graineo-delete-many-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let n = 400;
        for i in 0..n {
            sysdirs::vfs::write(dir.join(format!("p{i}.JPG")), b"x").unwrap();
            sysdirs::vfs::write(dir.join(format!("p{i}.xmp")), b"x").unwrap();
            if i % 2 == 0 {
                sysdirs::vfs::write(dir.join(format!("p{i}.CR2")), b"x").unwrap();
            }
        }
        let mut cache = DirCache::default();
        for i in 0..n {
            let p = dir.join(format!("p{i}.JPG"));
            assert_eq!(companions_cached(&p, &mut cache), companions(&p), "p{i}");
        }
        assert_eq!(cache.reads, 1);
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    /// `NAME.xmp` of a JPEG is left alone when another same-named image (TIF) in the folder uses it.
    #[test]
    fn shared_xmp_of_jpeg_and_tif_is_not_taken() {
        let dir = sysdirs::temp_dir().join(format!("graineo-delete-xmp2-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for n in ["d.JPG", "d.TIF", "d.xmp", "e.JPG", "e.xmp"] {
            sysdirs::vfs::write(dir.join(n), b"x").unwrap();
        }
        assert!(!companions(&dir.join("d.JPG")).contains(&dir.join("d.xmp")));
        assert_eq!(companions(&dir.join("e.JPG")), vec![dir.join("e.xmp")]);
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    /// RAW and its JPEG both in the selection: the JPEG is a photo of its own, not additionally the RAW's camera JPEG.
    #[test]
    fn jpeg_in_selection_is_not_a_camera_jpeg() {
        let dir = sysdirs::temp_dir().join(format!("graineo-delete-sel-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for n in ["f.CR2", "f.JPG", "g.CR2", "g.JPG"] {
            sysdirs::vfs::write(dir.join(n), b"x").unwrap();
        }
        let cand = |i: i64, n: &str| Candidate { image: i, file: i, path: dir.join(n), state: 0, copy: false };
        let p = plan(vec![cand(1, "f.CR2"), cand(2, "f.JPG"), cand(3, "g.CR2")], &[]);
        assert_eq!(p.disk.len(), 3);
        assert_eq!(p.jpegs, vec![dir.join("g.JPG")]);
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    /// A library of its own folder with these files (name, format, size); returns the file ids.
    fn library_with(dir: &Path, files: &[(&str, &str, (i64, i64))]) -> (library::db::Db, Vec<i64>) {
        let db = library::db::Db::standard().unwrap();
        let root = db.create_root(&format!("{}/", library::nfc(&dir.to_string_lossy())), "t", "own", None).unwrap();
        let folder = db.create_folder(root, "", None).unwrap();
        let ids = files
            .iter()
            .map(|(name, format, (w, h))| {
                sysdirs::vfs::write(dir.join(name), b"x").unwrap();
                db.conn.execute(&format!("INSERT INTO file(folder, name, format, width, height) VALUES({folder}, '{name}', '{format}', {w}, {h})"), []).unwrap();
                let file = db.conn.last_insert_rowid();
                db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
                file
            })
            .collect();
        (db, ids)
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = sysdirs::temp_dir().join(format!("graineo-delete-{tag}-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The camera JPEG is decided like the grid does (sizes): a panorama of the same name stays, a real pair goes along
    /// with the real name from the folder, and the entry of the JPEG leaves the library with its file.
    #[test]
    fn a_panorama_of_the_same_name_is_not_a_camera_jpeg() {
        let _app_lock = crate::ui_test::app_lock();
        let dir = scratch("pano");
        let (db, ids) = library_with(&dir, &[("B.ARW", "ARW", (6000, 4000)), ("B.jpg", "JPG", (14000, 3200)), ("A.ARW", "ARW", (6000, 4000)), ("A.jpg", "JPG", (6000, 4000))]);
        let image_of = |f: i64| db.conn.query_row("SELECT id FROM image WHERE file = ?1", [f], |r| r.get::<_, i64>(0)).unwrap();
        let cand = |file: i64, n: &str| Candidate { image: image_of(file), file, path: dir.join(n), state: 0, copy: false };
        let p = plan(vec![cand(ids[0], "B.ARW")], &[]);
        assert!(p.jpegs.is_empty() && p.jpeg_of.is_empty(), "the panorama stays: {:?}", p.jpegs);
        let p = plan(vec![cand(ids[2], "A.ARW")], &[]);
        assert_eq!(p.jpegs, vec![dir.join("A.jpg")], "the real name, not a guessed extension");
        // the pair goes to a test trash; the JPEG's entry goes with it, the panorama's entry and file stay
        let bin = dir.join("bin");
        sysdirs::vfs::create_dir_all(&bin).unwrap();
        *TEST_TRASH.lock().unwrap() = Some(bin.clone());
        let p = plan(vec![cand(ids[2], "A.ARW")], &[]);
        let out = execute(p, true, false, Vec::new());
        *TEST_TRASH.lock().unwrap() = None;
        assert!(out.error.is_empty(), "{:?}", out.error);
        assert!(!dir.join("A.ARW").exists() && !dir.join("A.jpg").exists() && bin.join("A.jpg").exists());
        let own = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let left: Vec<String> = db.conn.prepare(&format!("SELECT name FROM file WHERE id IN ({own}) ORDER BY name")).unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(left, vec!["B.ARW".to_string(), "B.jpg".to_string()], "no entry of the trashed JPEG stays behind");
        // the library of the test process is shared: leave none of our files behind for the tests that count them
        db.conn.execute(&format!("DELETE FROM image WHERE file IN ({own})"), []).unwrap();
        db.conn.execute(&format!("DELETE FROM file WHERE id IN ({own})"), []).unwrap();
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    /// "Only the RAW, the camera JPEG stays": the JPEG that is kept is never taken along, whatever its extension is
    /// written like (a volume that ignores case finds `d.JPG` for `d.jpg`), and no JPEG is listed twice. A video or a
    /// PSD has no camera JPEG.
    #[test]
    fn a_kept_jpeg_stays_whatever_its_case() {
        let dir = scratch("case");
        for n in ["d.CR2", "d.jpg", "e.MOV", "e.JPG", "f.cr2", "f.JpEg"] {
            sysdirs::vfs::write(dir.join(n), b"x").unwrap();
        }
        let cand = |i: i64, n: &str| Candidate { image: -i, file: -i, path: dir.join(n), state: 0, copy: false };
        let p = plan(vec![cand(1, "d.CR2")], &[dir.join("d.jpg")]);
        assert!(p.jpegs.is_empty(), "kept: {:?}", p.jpegs);
        let p = plan(vec![cand(1, "d.CR2")], &[]);
        assert_eq!(p.jpegs, vec![dir.join("d.jpg")]);
        let p = plan(vec![cand(2, "e.MOV")], &[]);
        assert!(p.jpegs.is_empty(), "a video has no camera JPEG");
        let p = plan(vec![cand(3, "f.cr2")], &[]);
        assert_eq!(p.jpegs, vec![dir.join("f.JpEg")]);
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }
}

/// The row of the delete question for the files on disk, e.g. "2 Dateien (RAW und Kamera-JPEG) · 51 MB → Papierkorb".
pub(crate) fn disk_line(p: &Plan) -> String {
    match &p.pair_note {
        None => crate::trf!("{a} auf der Platte · {b} → Papierkorb", a = dialog::count(p.disk.len(), crate::tr("Foto"), crate::tr("Fotos")), b = dialog::size(p.bytes)),
        Some(note) => crate::trf!("{a} ({d}) · {b} → Papierkorb", a = dialog::count(p.disk.len(), crate::tr("Datei"), crate::tr("Dateien")), d = note, b = dialog::size(p.bytes)),
    }
}
