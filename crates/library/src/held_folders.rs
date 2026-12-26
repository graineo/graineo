//! New folders the sync holds back until the user decides, instead of taking them in silently.
//!
//! Two cases ([`crate::reconcile`]):
//! - **Lightroom root folders, once:** with the folder model a Lightroom root folder takes in new subfolders like an
//!   own one (decision F8). Folders the user left out in Lightroom on purpose (trash, exports, Photo Booth …) would all
//!   come in with the first sync after the update. Until the user decided once per root folder, every new folder there
//!   is held and offered in one window ("Welche aufnehmen?").
//! - **Large new folders, always (automatic sync and "Bibliothek prüfen"):** a new folder holding more than
//!   [`THRESHOLD`] photos (with its subfolders) is held as well, in any root folder. Small new folders (a card import
//!   done elsewhere, a new day folder) still come in by themselves.
//!
//! Taken in: [`apply`] adds the chosen folders like "+" (one run, "Zuletzt importiert"); left out: excluded for good
//! (they never come back silently, F9). Held folders are remembered in `info` ([`HELD_KEY`]) so the interface can show
//! them without a sync.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db::Db;

/// More photos than this in one new folder (subfolders included) are not taken in without asking.
pub const THRESHOLD: usize = 200;

/// Counting stops here (a whole drive appearing as a folder): shown as "more than".
pub const COUNT_CAP: usize = 100_000;

/// `info` key: the held folders (JSON list of [`Held`]).
const HELD_KEY: &str = "held_folders";
/// `info` key: held folders already shown to the user (absolute paths); the window opens by itself only for new ones.
const SHOWN_KEY: &str = "held_folders_shown";
/// `info` key: Lightroom root folders whose new folders the user decided on once (JSON list of root ids).
const DECIDED_KEY: &str = "lr_new_folders_decided";

/// Why a folder is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    /// new folder in a Lightroom root folder before the one-time decision
    Lightroom,
    /// more than [`THRESHOLD`] photos at once
    Large,
}

/// A new folder held back by the sync.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub root: i64,
    /// relative to the root folder, ending in '/'
    pub rel: String,
    /// absolute path, ending in '/'
    pub path: String,
    /// photos in it and below it (at most [`COUNT_CAP`])
    pub images: usize,
    pub reason: Reason,
    /// modification time of the folder when counted (ns): a full sync counts again only when it changed
    #[serde(default)]
    pub mtime: Option<i64>,
}

impl Held {
    /// Suggested to be left out (trash, exports, Photo Booth …), see [`suggest_leave_out`].
    pub fn suggest_off(&self) -> bool {
        suggest_leave_out(&self.rel)
    }
}

/// Is this folder (relative path, any component) one that usually holds no photos of one's own: a trash, an export
/// target, Photo Booth or a Picasa export? Such folders start unticked in the question. The words are those of
/// [`crate::not_in_catalog::hint_of`] (one place for both lists); a backup copy stays ticked (it may be the only copy).
pub fn suggest_leave_out(rel: &str) -> bool {
    use crate::not_in_catalog::Hint;
    matches!(crate::not_in_catalog::hint_of(rel), Some(Hint::Trash | Hint::Export | Hint::PhotoBooth | Hint::Picasa))
}

/// The held folders (as of the last sync), only of root folders still in the library.
pub fn held(db: &Db) -> Vec<Held> {
    let all: Vec<Held> = db.info(HELD_KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if all.is_empty() {
        return all;
    }
    let roots = root_ids(&db.conn);
    all.into_iter().filter(|h| roots.contains(&h.root)).collect()
}

fn root_ids(conn: &rusqlite::Connection) -> HashSet<i64> {
    conn.prepare("SELECT id FROM root_folder").and_then(|mut st| st.query_map([], |r| r.get(0))?.collect()).unwrap_or_default()
}

/// Root folder `from` merged into `to` at `prefix` (inside the merge's transaction): its held folders move along (same
/// absolute path, relative to the outer one now).
pub(crate) fn move_root(conn: &rusqlite::Connection, from: i64, to: i64, prefix: &str) -> Result<(), String> {
    let f = |e: rusqlite::Error| e.to_string();
    let Ok(v) = conn.query_row("SELECT value FROM info WHERE name = ?1", [HELD_KEY], |r| r.get::<_, String>(0)) else { return Ok(()) };
    let mut all: Vec<Held> = serde_json::from_str(&v).unwrap_or_default();
    if !all.iter().any(|h| h.root == from) {
        return Ok(());
    }
    for h in all.iter_mut().filter(|h| h.root == from) {
        h.root = to;
        h.rel = format!("{prefix}{}", h.rel);
    }
    conn.execute("UPDATE info SET value = ?2 WHERE name = ?1", rusqlite::params![HELD_KEY, serde_json::to_string(&all).unwrap_or_default()]).map_err(f)?;
    Ok(())
}

/// Lightroom root folders already decided on.
pub fn decided(db: &Db) -> HashSet<i64> {
    db.info(DECIDED_KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn set_decided(db: &Db, ids: &HashSet<i64>) -> Result<(), String> {
    let mut v: Vec<i64> = ids.iter().copied().collect();
    v.sort_unstable();
    db.set_info(DECIDED_KEY, &serde_json::to_string(&v).unwrap_or_default()).map_err(|e| e.to_string())
}

/// After a sync: the held folders of the root folders `scanned` are replaced by `found`, those of other root folders
/// stay (not reachable, or not part of this run). `clean_lr`: Lightroom root folders scanned without anything held for
/// the one-time decision – nothing to ask there, they count as decided. Returns whether something new is held that
/// was not shown yet (the interface opens the question by itself then).
pub(crate) fn store(db: &Db, scanned: &HashSet<i64>, found: Vec<Held>, clean_lr: &HashSet<i64>) -> Result<bool, String> {
    // (read and written in one step: the user may answer the question meanwhile)
    let all = db.write_block(|_, _| -> Result<Vec<Held>, String> {
        // `held` leaves out entries of root folders removed or merged meanwhile
        let mut all: Vec<Held> = held(db).into_iter().filter(|h| !scanned.contains(&h.root)).collect();
        all.extend(found.iter().cloned());
        all.sort_by(|a, b| a.path.cmp(&b.path));
        db.set_info(HELD_KEY, &serde_json::to_string(&all).unwrap_or_default()).map_err(|e| e.to_string())?;
        if !clean_lr.is_empty() {
            let mut d = decided(db);
            d.extend(clean_lr);
            set_decided(db, &d)?;
        }
        Ok(all)
    })?;
    let shown: HashSet<String> = db.info(SHOWN_KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    Ok(all.iter().any(|h| !shown.contains(&h.path)))
}

/// Is something held that the user has not seen yet?
pub fn unseen(db: &Db) -> bool {
    let shown: HashSet<String> = db.info(SHOWN_KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    held(db).iter().any(|h| !shown.contains(&h.path))
}

/// "Später": the folders stay held, the window does not open by itself again for them (the notice line stays).
pub fn later(db: &Db) -> Result<(), String> {
    let mut shown: Vec<String> = held(db).into_iter().map(|h| h.path).collect();
    shown.sort();
    db.set_info(SHOWN_KEY, &serde_json::to_string(&shown).unwrap_or_default()).map_err(|e| e.to_string())
}

/// Previous counts (root, rel) → (photos, folder time when counted), so a sync does not count a held folder again.
pub(crate) fn known_counts(db: &Db) -> BTreeMap<(i64, String), (usize, Option<i64>)> {
    held(db).into_iter().map(|h| ((h.root, h.rel), (h.images, h.mtime))).collect()
}

/// Photos in folder `rel` of `root_dir` and below it, as the sync would take them in (skipped folder names, excluded
/// paths and nested root folders left out). Read-only; stops at `cap`.
pub(crate) fn count_images(root_dir: &Path, rel: &str, excluded: &HashSet<String>, nested: &HashSet<String>, cap: usize) -> usize {
    let mut n = 0usize;
    let mut stack = vec![rel.to_string()];
    while let Some(r) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root_dir.join(&r)) else { continue };
        for e in rd.flatten() {
            let name = crate::nfc(&e.file_name().to_string_lossy());
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                let sub = format!("{r}{name}/");
                if !crate::reconcile::skip(&name) && !crate::manage::is_excluded(excluded, &sub) && !nested.contains(&sub) {
                    stack.push(sub);
                }
            } else if ft.is_file() && !name.starts_with('.') && crate::format_from_extension(&name).is_some() && !crate::manage::is_excluded(excluded, &format!("{r}{name}")) {
                n += 1;
                if n >= cap {
                    return n;
                }
            }
        }
    }
    n
}

/// Result of [`apply`].
#[derive(Clone, Debug, Default)]
pub struct Applied {
    /// photos taken in
    pub added: usize,
    /// folders left out for good
    pub left_out: usize,
    /// the run of the photos taken in ("Zuletzt importiert")
    pub run: Option<i64>,
}

/// The user's answer: `take` (absolute folder paths) are taken in like "+" – as one run, so "Zuletzt importiert"
/// shows them together (F6); every other held folder of the list `offered` is excluded for good (F9). The Lightroom
/// root folders of the list count as decided afterwards (their later new folders follow F8, with [`THRESHOLD`]).
pub fn apply(db: &Db, offered: &[Held], take: &HashSet<String>, progress: &dyn Fn(&str)) -> Result<Applied, String> {
    let f = |e: rusqlite::Error| e.to_string();
    let mut out = Applied::default();
    // entries of a root folder removed or merged since they were offered: skipped (the next sync offers their place
    // anew); the rest is written in one transaction
    let roots = root_ids(&db.conn);
    let offered: Vec<&Held> = offered.iter().filter(|h| roots.contains(&h.root)).collect();
    {
        let tx = db.begin_write()?;
        // left out first: adding a folder syncs its root folder, which must not take the others in meanwhile
        for h in offered.iter().filter(|h| !take.contains(&h.path)) {
            tx.execute("INSERT OR IGNORE INTO excluded_path(root, rel, time) VALUES(?1, ?2, ?3)", rusqlite::params![h.root, h.rel, crate::now()]).map_err(f)?;
            out.left_out += 1;
        }
        let mut d = decided(db);
        d.extend(offered.iter().filter(|h| h.reason == Reason::Lightroom).map(|h| h.root));
        set_decided(db, &d)?;
        tx.commit().map_err(f)?;
    }
    let mut runs: Vec<i64> = Vec::new();
    for h in offered.iter().filter(|h| take.contains(&h.path)) {
        let dir = PathBuf::from(h.path.trim_end_matches('/'));
        if !dir.is_dir() {
            continue;
        }
        let (_, b, _) = crate::reconcile::add_folder(db, &dir, progress)?;
        runs.push(b.run);
    }
    // one entry in "Zuletzt importiert" for the whole answer
    if !runs.is_empty() {
        let list = runs.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(",");
        let images: Vec<i64> = {
            let mut st = db.conn.prepare(&format!("SELECT id FROM image WHERE run IN ({list})")).map_err(f)?;
            let v = st.query_map([], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>().map_err(f)?;
            v
        };
        out.added = images.len();
        out.run = crate::folder_model::claim_run(db, "folder", "", &images)?;
        if out.run.is_some() {
            db.conn.execute(&format!("DELETE FROM run WHERE id IN ({list})"), []).map_err(f)?;
        }
    }
    // the answered folders are no longer held (taken in, or excluded)
    let answered: HashSet<&str> = offered.iter().map(|h| h.path.as_str()).collect();
    db.write_block(|_, _| {
        let rest: Vec<Held> = held(db).into_iter().filter(|h| !answered.contains(h.path.as_str())).collect();
        db.set_info(HELD_KEY, &serde_json::to_string(&rest).unwrap_or_default())
    })
    .map_err(f)?;
    Ok(out)
}

#[cfg(test)]
#[path = "held_folders_tests.rs"]
mod tests;
