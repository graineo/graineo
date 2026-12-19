//! One-time move of the earlier preview stores into the store by image ID ([`super::store`]).
//!
//! Three older places hold previews: the key folders of the cache (`<2 hex>/<key>-<level>.jpg`, key = file version),
//! the developed grid previews (`developed-grid/<file ID>-<level>.jpg`) and the last views of Develop
//! (`developed/<image ID>.jpg`). For every photo of the library the files are taken over (bytes unchanged, only the
//! mark is rewritten), the result is checked (the JPEG decodes, the mark reads back), and only then is the old file
//! removed. Nothing is decoded twice or developed. The run is idempotent and may stop at any moment (shutdown, a
//! crash): the next start continues with what is left. What no photo of the library owns in the key folders (a folder
//! viewed without the library, an older file version) is taken over under the stand-in ID of its key
//! ([`super::store::stand_in_id`]), with its age. The merge result marker of a merged photo is made from its older
//! developed preview before that file goes ([`super::set_merge_result`]).
//!
//! Which file becomes which:
//! - small (edge ≤ [`super::SMALL_MAX`]): a development (developed grid, last view, marked cache file) beats a camera
//!   picture; a development already in the store is not replaced;
//! - large: only for photos whose original is on another drive or not reachable, as the offline copy. On this Mac a
//!   large file is not wanted: a development in it first gives the small one, then it goes.
//! - virtual copies own only their last view; everything keyed by file belongs to the original.

use std::collections::HashSet;
use std::path::PathBuf;

use super::store::{Kind, Look, Mark, Space, Store, Written};
use super::{cache_key, developed_path, downscale, is_heavy, last_view_folder, Cache};

/// One photo as the migration needs it.
#[derive(Clone, Debug)]
pub struct Row {
    pub image: i64,
    pub file: i64,
    /// the original (not a virtual copy)
    pub original: bool,
    pub key: u64,
    pub src: Option<(i64, i64)>,
    /// the original is on another drive or not reachable: it keeps an offline copy
    pub offline: bool,
    /// a merged photo: its older developed previews also give the marker that its merge has a result
    pub merged: bool,
}

/// What a run did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// files taken into the store
    pub adopted: usize,
    /// old files removed because the store holds the same or better
    pub superseded: usize,
    /// old files that did not decode (removed, they can be made again)
    pub broken: usize,
    /// old files of photos no longer in the library (removed)
    pub orphans: usize,
    /// old files left because the check of the new file failed (tried again next time)
    pub kept: usize,
    /// stopped before the end
    pub aborted: bool,
}

/// Where the old files of one photo are.
fn read(path: &PathBuf) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

fn decodes(bytes: &[u8]) -> bool {
    image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).is_ok()
}

fn sources_of(cache: &Cache, levels: &[u32], row: &Row) -> Vec<(PathBuf, Look, bool, Option<(u64, u32)>, Option<(i64, u32)>)> {
    // (path, look, heavy, cache entry (key, level), developed-grid entry (file, level))
    let mut v = Vec::new();
    if row.original {
        for level in super::developed_levels(row.file) {
            v.push((developed_path(row.file, level), Look::Developed, is_heavy(level), None, Some((row.file, level))));
        }
    }
    let view = last_view_folder().join(format!("{}.jpg", row.image));
    if view.is_file() {
        v.push((view, Look::Developed, false, None, None));
    }
    if row.original {
        for &level in levels {
            let look = if cache.is_developed(row.key, level) { Look::Developed } else { Look::Camera };
            v.push((cache.path(row.key, level), look, is_heavy(level), Some((row.key, level)), None));
        }
    }
    v
}

fn forget(cache: &Cache, entry: Option<(u64, u32)>, grid: Option<(i64, u32)>, path: &PathBuf) {
    match (entry, grid) {
        (Some((k, l)), _) => cache.remove(k, l),
        (_, Some((f, l))) => super::remove_developed(f, &[l]),
        _ => { let _ = std::fs::remove_file(path); }
    }
}

/// Migrates one photo. Returns what happened for each old file.
fn photo(cache: &Cache, store: &Store, row: &Row, levels: &[u32], rep: &mut Report) {
    // a merged photo with an older developed preview has a result: the marker first, then the files may go
    // (no marker, no removal: the old file stays and the run is not complete, so it is tried again)
    if row.merged && row.original && super::has_any_developed(row.file) && !super::set_merge_result(row.file) {
        rep.kept += 1;
        return;
    }
    let mut sources = sources_of(cache, levels, row);
    // developments first, then the closest to the small edge
    let small = super::small();
    sources.sort_by_key(|s| (s.1 != Look::Developed, s.2, s.0 != last_view_folder().join(format!("{}.jpg", row.image)), s.0.clone()));
    let mut small_done = false;
    let mut offline_done = false;
    for (path, look, heavy, entry, grid) in sources {
        let Some(bytes) = read(&path) else { continue };
        if !decodes(&bytes) {
            forget(cache, entry, grid, &path);
            rep.broken += 1;
            continue;
        }
            let mark = if look == Look::Developed { Mark::developed_unknown(row.src) } else { Mark::camera(row.src) };
        let mut adopted = false;
        if !heavy {
            let have = store.mark(row.image, Kind::Small);
            let better = match have {
                None => true,
                Some(m) => look == Look::Developed && m.look == Look::Camera,
            };
            if better && !small_done {
                if store.adopt(row.image, Kind::Small, &bytes, &mark) != Written::Yes {
                    rep.kept += 1;
                    continue;
                }
                adopted = true;
                small_done = true;
                rep.adopted += 1;
            } else {
                small_done = small_done || have.is_some();
            }
        } else if row.offline && row.original {
            let have = store.mark(row.image, Kind::Offline);
            let better = have.map_or(true, |m| look == Look::Developed && m.look == Look::Camera);
            if better && !offline_done {
                if store.adopt(row.image, Kind::Offline, &bytes, &mark) != Written::Yes {
                    rep.kept += 1;
                    continue;
                }
                adopted = true;
                offline_done = true;
                rep.adopted += 1;
            } else {
                offline_done = offline_done || have.is_some();
            }
        } else if look == Look::Developed && !store.mark(row.image, Kind::Small).is_some_and(|m| m.look == Look::Developed) && !small_done {
            // a large development of a photo on this Mac: the small one comes from it, then it goes
            let Ok(img) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) else { continue };
            if store.write(row.image, Kind::Small, &downscale(img.to_rgb8(), small), &mark, Space::Force) != Written::Yes {
                rep.kept += 1;
                continue;
            }
            small_done = true;
            adopted = true;
            rep.adopted += 1;
        }
        // the store now holds what this file had to give (or something at least as good): the old file goes
        let held = if heavy && row.offline { store.mark(row.image, Kind::Offline).is_some() } else { store.mark(row.image, Kind::Small).is_some() };
        if held || (heavy && !row.offline) {
            forget(cache, entry, grid, &path);
            if !adopted { rep.superseded += 1; }
        } else {
            rep.kept += 1;
        }
    }
}

/// Runs the migration for all `rows`, then removes the old developed files and last views of photos that are not in
/// the library any more. `pace` is called between photos (it may block: pause, throttling) and returns `false` to
/// stop. Returns the report; `aborted` when stopped.
pub fn run(cache: &Cache, rows: &[Row], pace: &dyn Fn() -> bool) -> Report {
    let store = cache.store().clone();
    let mut rep = Report::default();
    // the levels of the key folders per key (one pass; asking the cache per photo would walk its whole inventory each time)
    let mut by_key: std::collections::HashMap<u64, Vec<u32>> = std::collections::HashMap::new();
    for (key, level, _, _) in cache.inventory() {
        by_key.entry(key).or_default().push(level);
    }
    for row in rows {
        if row.image <= 0 { continue; }
        if !pace() {
            rep.aborted = true;
            return rep;
        }
        photo(cache, &store, row, by_key.get(&row.key).map_or(&[], |v| v.as_slice()), &mut rep);
    }
    // never with an empty list (more likely a failed read than an empty library): then the old files stay
    if !rows.is_empty() {
        let keys: HashSet<u64> = rows.iter().map(|r| r.key).collect();
        stand_ins(cache, &store, &keys, &mut rep, pace);
        if !rep.aborted {
            orphans(rows, &mut rep, pace);
        }
    }
    rep
}

/// The files of the key folders that no photo of the library owns (a folder viewed without the library, an earlier
/// version of a file): taken over under the stand-in ID of their key ([`super::store::stand_in_id`]), so that there is
/// one store for everything. They keep their age (the least recently used go first when space is short).
fn stand_ins(cache: &Cache, store: &Store, keys: &HashSet<u64>, rep: &mut Report, pace: &dyn Fn() -> bool) {
    for (key, level, _, _) in cache.inventory() {
        if keys.contains(&key) { continue; }
        if !pace() {
            rep.aborted = true;
            return;
        }
        let path = cache.path(key, level);
        let Some(bytes) = read(&path) else { continue };
        if !decodes(&bytes) {
            cache.remove(key, level);
            rep.broken += 1;
            continue;
        }
        let (id, kind) = (super::store::stand_in_id(key), super::kind_of(level));
        let look = if cache.is_developed(key, level) { Look::Developed } else { Look::Camera };
        let mark = if look == Look::Developed { Mark::developed_unknown(None) } else { Mark::camera(None) };
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if store.has(id, kind) {
            // the store has its own (newer) file under this ID
            cache.remove(key, level);
            rep.superseded += 1;
        } else if store.adopt(id, kind, &bytes, &mark) == Written::Yes {
            if let (Some(t), Ok(f)) = (modified, std::fs::OpenOptions::new().write(true).open(store.path(id, kind))) {
                let _ = f.set_modified(t);
            }
            cache.remove(key, level);
            rep.adopted += 1;
        } else {
            rep.kept += 1;
        }
    }
}

/// Marker file in the cache folder: a whole run found nothing left to move.
const DONE: &str = "previews-by-image-id";

pub fn done(cache: &Cache) -> bool {
    cache.folder().join(DONE).exists()
}

/// The run is over for good: leave the marker and remove the emptied old folders (only if they are empty; the state
/// files of other modules in `developed-grid` stay).
pub fn finish(cache: &Cache, rep: &Report) {
    if rep.aborted || rep.kept > 0 { return; }
    let _ = std::fs::write(cache.folder().join(DONE), b"");
    let _ = std::fs::remove_dir(last_view_folder());
    let _ = std::fs::remove_dir(super::developed_folder());
}

/// Old files that belong to nobody: developed grid previews of files not in `rows`, last views of unknown images.
fn orphans(rows: &[Row], rep: &mut Report, pace: &dyn Fn() -> bool) {
    let files: HashSet<i64> = rows.iter().map(|r| r.file).collect();
    let images: HashSet<i64> = rows.iter().map(|r| r.image).collect();
    if let Ok(rd) = std::fs::read_dir(super::developed_folder()) {
        for e in rd.flatten() {
            let name = e.file_name();
            let Some((f, l)) = name.to_str().and_then(|n| n.strip_suffix(".jpg")).and_then(|n| n.split_once('-')) else { continue };
            let (Ok(f), Ok(l)) = (f.parse::<i64>(), l.parse::<u32>()) else { continue };
            if !files.contains(&f) && pace() {
                super::remove_developed(f, &[l]);
                rep.orphans += 1;
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(last_view_folder()) {
        for e in rd.flatten() {
            let name = e.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".jpg")).and_then(|n| n.parse::<i64>().ok()) else { continue };
            if !images.contains(&id) && pace() {
                let _ = std::fs::remove_file(e.path());
                rep.orphans += 1;
            }
        }
    }
}

/// The rows of the library for the migration, read from the database (all photos, with the file version key).
/// `offline`: decides per root folder path whether the drive is not the startup volume (see
/// [`crate::platform::on_startup_volume`]).
pub fn rows_of(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<Row>> {
    let mut st = conn.prepare(
        "SELECT i.id, f.id, i.copy IS NULL, f.size, f.mtime, f.status, r.path, fo.path, f.name \
         FROM image i JOIN file f ON f.id = i.file JOIN folder fo ON fo.id = f.folder JOIN root_folder r ON r.id = fo.root",
    )?;
    let mut on_mac: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    let rows = st.query_map([], |q| {
        Ok((q.get::<_, i64>(0)?, q.get::<_, i64>(1)?, q.get::<_, bool>(2)?, q.get::<_, Option<i64>>(3)?, q.get::<_, Option<i64>>(4)?, q.get::<_, i64>(5)?, q.get::<_, String>(6)?, q.get::<_, String>(7)?, q.get::<_, String>(8)?))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (image, file, original, size, mtime, status, root, folder, name) = r?;
        let path = format!("{root}{folder}{name}");
        let here = *on_mac.entry(root.clone()).or_insert_with(|| root.is_empty() || crate::platform::on_startup_volume(std::path::Path::new(&root)));
        out.push(Row {
            image,
            file,
            original,
            key: cache_key(&path, size.unwrap_or(0), mtime.unwrap_or(0)),
            src: size.zip(mtime),
            offline: matches!(status, 2 | 3) || !here,
            merged: status == crate::merge::STATUS_VIRTUAL,
        });
    }
    Ok(out)
}
