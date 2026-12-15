//! Where the photos of another program's catalog are in the library (or come into it).
//!
//! - **Known** ([`known`]): a photo taken over from the same source before (`foreign_origin`) or a file the library
//!   holds at the photo's path (also while its drive is offline) – nothing is added twice.
//! - **Referenced, online**: taken in where it is ([`admit_in_place`]). The folder model is the one of the Lightroom
//!   takeover and of moving photos: a folder the library does not hold yet becomes a **selection** of exactly these
//!   photos (`crate::folder_model::admit_chain`), a folder it holds stays as it is; a new root folder only where no
//!   root folder covers the place (`crate::import_steps::root_for`). The photos get the run of the takeover.
//! - **Managed** (inside the catalog package): copied into the chosen target through the import's verified copy
//!   (SHA-256, never overwriting; [`copy_managed`]) – unless the same content is in the library already
//!   ([`content_in_library`]), then that photo gets the values. Running the takeover again resumes: copies already
//!   made are found by their content and not made twice.
//! - **Offline** (file missing): never a photo without a file. A moved folder is found by [`suggest_moves`] (same
//!   names below another folder); the caller applies a move with [`relocate`]. Otherwise the photo is counted as not
//!   found.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::{params, OptionalExtension};

use crate::db::Db;
use crate::foreign_label_map::Program;
use crate::not_in_catalog::with_retry;

type R<T> = Result<T, String>;

/// Photos of the library by path through the indexes (root folder → folder → file; `Db::image_to_path` compares
/// joined paths and reads every row, too slow per photo for catalogs of tens of thousands). Folders found are kept.
pub struct Paths<'a> {
    db: &'a Db,
    folders: HashMap<PathBuf, i64>,
}

impl<'a> Paths<'a> {
    pub fn new(db: &'a Db) -> Self {
        Paths { db, folders: HashMap::new() }
    }

    fn folder(&mut self, dir: &Path) -> Option<i64> {
        if let Some(&f) = self.folders.get(dir) {
            return Some(f);
        }
        let root = self.db.root_to_path(dir)?;
        let abs = format!("{}/", crate::slash_path(&crate::nfc(dir.to_string_lossy().trim_end_matches(['/', '\\']))).trim_end_matches('/'));
        let rel = abs.strip_prefix(crate::slash_path(&root.path).as_str())?.to_string();
        let f: i64 = self.db.conn.query_row("SELECT id FROM folder WHERE root = ?1 AND path = ?2", params![root.id, rel], |r| r.get(0)).optional().ok()??;
        self.folders.insert(dir.to_path_buf(), f);
        Some(f)
    }

    /// The photo (original) at `path`, also while its drive is offline.
    pub fn image(&mut self, path: &Path) -> Option<i64> {
        let folder = self.folder(path.parent()?)?;
        let name = crate::nfc(&path.file_name()?.to_string_lossy());
        self.db
            .conn
            .query_row("SELECT b.id FROM image b JOIN file d ON d.id = b.file WHERE d.folder = ?1 AND d.name = ?2 AND b.copy IS NULL", params![folder, name], |r| r.get(0))
            .optional()
            .ok()?
    }
}

/// The library photo (original, no virtual copy) for a foreign photo seen before or lying at a path the library holds.
pub fn known(db: &Db, paths: &mut Paths, program: Program, catalog_id: &str, source_key: &str, path: &Path) -> R<Option<i64>> {
    if let Some(i) = crate::foreign_store::image_of_source(&db.conn, program, catalog_id, source_key)? {
        return Ok(Some(i));
    }
    Ok(paths.image(path))
}

/// The library photo with exactly the content of `path` (checksum), looked for only when a file of the same size is in
/// the library (cheap test first).
pub fn content_in_library(db: &Db, path: &Path) -> Option<i64> {
    let size = std::fs::metadata(path).ok()?.len();
    if !crate::card_import::library_has_size(db, size) {
        return None;
    }
    let sum = crate::relocate::sha256(path).ok()?;
    db.conn
        .query_row("SELECT b.id FROM image b JOIN file d ON d.id = b.file WHERE d.sha256 = ?1 AND d.size = ?2 AND b.copy IS NULL ORDER BY b.id LIMIT 1", params![sum, size as i64], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

/// Take the photos `files` (all in folder `dir`, existing) into the library where they are, with run `run`. Returns
/// path → photo for those in the library afterwards (also those it had already).
pub fn admit_in_place(db: &Db, dir: &Path, files: &[PathBuf], run: i64) -> R<HashMap<PathBuf, i64>> {
    let (root, made) = crate::import_steps::root_for(db, dir, dir)?;
    let abs = format!("{}/", crate::slash_path(&crate::nfc(dir.to_string_lossy().trim_end_matches(['/', '\\']))).trim_end_matches('/'));
    let rel = abs.strip_prefix(crate::slash_path(&root.path).as_str()).unwrap_or("").to_string();
    let held = !made && {
        let excluded = crate::manage::exclusions(&db.conn, root.id);
        let row: Option<i64> = db.conn.query_row("SELECT id FROM folder WHERE root = ?1 AND path = ?2", params![root.id, rel], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
        row.is_some() && !crate::manage::is_excluded(&excluded, &rel)
    };
    if !held {
        // a selection: exactly these photos, nothing else of the folder now or later
        with_retry(|| {
            let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
            crate::folder_model::admit_chain(&tx, root.id, &rel, true)?;
            tx.commit().map_err(|e| e.to_string())
        })?;
    }
    for chunk in files.chunks(200) {
        with_retry(|| crate::reconcile::enter_files(db, &root, chunk, run))?;
    }
    let mut out = HashMap::new();
    let mut paths = Paths::new(db);
    for p in files {
        if let Some(i) = paths.image(p) {
            out.insert(p.clone(), i);
        }
    }
    Ok(out)
}

/// Where a managed original goes below `target`: its folder inside the catalog's originals folder is kept (e.g.
/// `Originals/2026/03/14/1/X.ORF` → `<target>/2026/03/14/1/`), anything else goes straight into `target`.
pub fn managed_dir(target: &Path, original: &Path) -> PathBuf {
    let parts: Vec<_> = original.parent().map(|p| p.components().collect()).unwrap_or_default();
    match parts.iter().rposition(|c| c.as_os_str().eq_ignore_ascii_case("Originals")) {
        Some(i) => parts[i + 1..].iter().fold(target.to_path_buf(), |p, c| p.join(c)),
        None => target.to_path_buf(),
    }
}

/// Copy a managed original into `target` (verified, never overwriting; the same content already there is used) and
/// enter it with run `run`. Returns the photo.
pub fn copy_managed(db: &Db, target: &Path, original: &Path, run: i64) -> R<i64> {
    let dir = managed_dir(target, original);
    let name = original.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("no file name")?;
    let (dst, sum) = crate::card_import::copy_verified_sum(original, &dir, &name, &mut |_| {})?;
    let entered = crate::import_steps::register_batch(db, target, &[crate::import_steps::ToEnter { dst: dst.clone(), sha256: sum, origin: None }], run)?;
    entered.first().map(|e| e.image).ok_or_else(|| format!("{}: not entered", dst.display()))
}

/// A folder that has moved: the photos recorded below `from` are below `to` now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
    /// photos of `from` found by name below `to`
    pub found: usize,
    /// photos recorded below `from`
    pub of: usize,
}

/// Suggestions for folders of missing photos ("the folder has moved"): for every folder of missing files, the same
/// folder name (and up to two parents) below one of `search` (e.g. the library's root folders or a folder the user
/// points at) that holds at least half of its missing names. Size and time are not in the catalogs, so names decide;
/// the user confirms before [`relocate`].
pub fn suggest_moves(missing: &[PathBuf], search: &[PathBuf]) -> Vec<Move> {
    let mut by_dir: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for p in missing {
        if let (Some(d), Some(n)) = (p.parent(), p.file_name()) {
            by_dir.entry(d.to_path_buf()).or_default().push(n.to_string_lossy().into_owned());
        }
    }
    let mut out = Vec::new();
    for (dir, names) in by_dir {
        if dir.is_dir() {
            continue;
        }
        let tail: Vec<_> = dir.components().rev().take(3).collect();
        let mut best: Option<Move> = None;
        for s in search {
            for k in 1..=tail.len() {
                let cand = tail[..k].iter().rev().fold(s.clone(), |p, c| p.join(c));
                if !cand.is_dir() {
                    continue;
                }
                let found = names.iter().filter(|n| cand.join(n).is_file()).count();
                if found * 2 >= names.len() && found > 0 && best.as_ref().is_none_or(|b| found > b.found) {
                    best = Some(Move { from: dir.clone(), to: cand, found, of: names.len() });
                }
            }
        }
        out.extend(best);
    }
    out
}

/// The path of a photo after the confirmed moves (the first move whose `from` contains it).
pub fn relocate(path: &Path, moves: &[Move]) -> Option<PathBuf> {
    moves.iter().find_map(|m| path.strip_prefix(&m.from).ok().map(|rest| m.to.join(rest))).filter(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_dir_keeps_dated_folders() {
        let t = Path::new("/lib/Import");
        assert_eq!(managed_dir(t, Path::new("/c/Test.cocatalog/Originals/2026/03/14/1/A.ORF")), PathBuf::from("/lib/Import/2026/03/14/1"));
        assert_eq!(managed_dir(t, Path::new("/c/elsewhere/A.ORF")), PathBuf::from("/lib/Import"));
    }

    #[test]
    fn moved_folder_is_suggested() {
        let d = std::env::temp_dir().join(format!("graineo-foreign-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let now = d.join("new-disk").join("Fotos").join("Shoot A");
        std::fs::create_dir_all(&now).unwrap();
        for n in ["a.NEF", "b.NEF"] {
            std::fs::write(now.join(n), b"x").unwrap();
        }
        let old = d.join("old-disk").join("Fotos").join("Shoot A");
        let missing = vec![old.join("a.NEF"), old.join("b.NEF"), old.join("c.NEF")];
        let m = suggest_moves(&missing, &[d.join("new-disk")]);
        assert_eq!(m, vec![Move { from: old.clone(), to: now.clone(), found: 2, of: 3 }]);
        assert_eq!(relocate(&old.join("a.NEF"), &m), Some(now.join("a.NEF")));
        assert_eq!(relocate(&old.join("c.NEF"), &m), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
