//! Folder model of the library: a folder is **whole** (with every subfolder, also ones that turn up later), a
//! **selection** (only the photos chosen, marker [`crate::manage::PARTIAL`]; nothing new comes in by itself) or **out**
//! (excluded or never added). Every way of adding a folder ("+", the import window, "Ansehen", "Nicht in der
//! Bibliothek", moving photos) ends in one of these states; there is no other marker.
//!
//! Root folders are anchors only (one per connected area: location, trash on a network drive, offline state). An own
//! root folder never lies inside another own root folder: adding a parent merges the inner one into it
//! ([`merge_nested_roots`]), with the same folder, file and image IDs (ratings, edits, collections stay).
//!
//! Removed stays removed: a folder taken out of the library is remembered as excluded in the root folder around it,
//! also when it was a root folder of its own ([`crate::manage::remove_folder`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::Db;

fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Parent of folder `rel` ('a/b/' → 'a/', 'a/' → '').
pub fn parent_rel(rel: &str) -> String {
    rel.trim_end_matches('/').rsplit_once('/').map_or(String::new(), |(p, _)| format!("{p}/"))
}

/// The proper ancestors of `rel` below the root folder, outermost first ('a/b/c/' → ['a/', 'a/b/']).
fn ancestors(rel: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut end = 0;
    while let Some(i) = rel[end..].find('/') {
        end += i + 1;
        if end < rel.len() {
            v.push(rel[..end].to_string());
        }
    }
    v
}

fn folder_known(conn: &Connection, root: i64, rel: &str) -> bool {
    conn.query_row("SELECT 1 FROM folder WHERE root = ?1 AND path = ?2", params![root, rel], |_| Ok(())).is_ok()
}

/// Is folder `rel` of `root` in the library (whole or a selection): the sync walks into it? The root folder itself is;
/// an excluded folder is not; a known folder is; an unknown one when its parent is in and takes new subfolders.
fn is_in(conn: &Connection, excluded: &HashSet<String>, root: i64, rel: &str) -> bool {
    if rel.is_empty() {
        return true;
    }
    if crate::manage::is_excluded(excluded, rel) {
        return false;
    }
    if folder_known(conn, root, rel) {
        return true;
    }
    let p = parent_rel(rel);
    is_in(conn, excluded, root, &p) && crate::manage::takes_new_subfolders(excluded, &p)
}

/// Does the library hold folder `rel` of `root` (whole or a selection)? See [`is_in`].
pub(crate) fn holds(conn: &Connection, root: i64, rel: &str) -> bool {
    is_in(conn, &crate::manage::exclusions(conn, root), root, rel)
}

/// Make folder `rel` of `root` reachable for the sync without opening anything else: every ancestor that is not in the
/// library becomes a selection (its exclusion lifted, marker [`crate::manage::PARTIAL`], so none of its other photos
/// come in), then the folder itself gets its entry and loses its exclusion; `selection`: it becomes a selection too.
/// Used where a single photo or folder lands in a place the library does not hold (moving photos, merging root
/// folders). Lifting an excluded ancestor alone would let the next sync take in the whole ancestor.
pub fn admit_chain(conn: &Connection, root: i64, rel: &str, selection: bool) -> Result<(), String> {
    let excluded = crate::manage::exclusions(conn, root);
    let out: Vec<String> = ancestors(rel).into_iter().filter(|a| !is_in(conn, &excluded, root, a)).collect();
    let now = crate::now();
    for a in &out {
        conn.execute("DELETE FROM excluded_path WHERE root = ?1 AND rel = ?2", params![root, a]).map_err(f)?;
        conn.execute("INSERT OR IGNORE INTO excluded_path(root, rel, time) VALUES(?1, ?2, ?3)", params![root, crate::manage::partial_marker(a), now]).map_err(f)?;
    }
    // ancestors excluded but "in" through a known row cannot exist (excluded is never in); lift exclusions on the way
    for a in ancestors(rel) {
        conn.execute("DELETE FROM excluded_path WHERE root = ?1 AND rel = ?2", params![root, a]).map_err(f)?;
    }
    conn.execute("DELETE FROM excluded_path WHERE root = ?1 AND rel = ?2", params![root, rel]).map_err(f)?;
    if selection {
        conn.execute("INSERT OR IGNORE INTO excluded_path(root, rel, time) VALUES(?1, ?2, ?3)", params![root, crate::manage::partial_marker(rel), now]).map_err(f)?;
    }
    crate::reconcile::enter_folder_chain(conn, root, rel).map_err(f)
}

/// A photo moved by the user into folder `rel` of `root` (file `moved` already switched there): the folder must show
/// it, but only it when the folder was not in the library before – then it becomes a selection holding the moved
/// photos (before, the folder was opened and the next sync took in everything in it).
pub fn admit_moved(conn: &Connection, root: i64, rel: &str, moved: i64) -> Result<(), String> {
    let excluded = crate::manage::exclusions(conn, root);
    let excluded_here = crate::manage::is_excluded(&excluded, rel) || ancestors(rel).iter().any(|a| excluded.contains(a));
    let others: bool = conn
        .query_row("SELECT 1 FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND o.path = ?2 AND d.id <> ?3 LIMIT 1", params![root, rel, moved], |_| Ok(()))
        .optional()
        .map_err(f)?
        .is_some();
    let p = parent_rel(rel);
    let through_parent = !rel.is_empty() && is_in(conn, &excluded, root, &p) && crate::manage::takes_new_subfolders(&excluded, &p);
    let was_in = rel.is_empty() || (!excluded_here && (others || through_parent || crate::manage::is_partial(&excluded, rel)));
    if was_in {
        return Ok(());
    }
    admit_chain(conn, root, rel, true)
}

/// Outcome of a merge that was refused ([`merge_one`]).
const REFUSED: &str = "refused";

/// A root folder `inner` lying inside `outer` (own ones, no Lightroom link): merged into `outer`. Its folders get the
/// path below `outer` (same IDs), its exclusions and markers move with them, the folders on the way become reachable
/// ([`admit_chain`]), and its own row goes. Returns `false` (nothing changed) when a folder exists on both sides with
/// a file of the same name – then both stay as they are (never lose an entry).
fn merge_one(conn: &Connection, outer: &crate::db::Root, inner: &crate::db::Root) -> Result<bool, String> {
    // cut by components, not bytes (path_key folds case on Windows; a folded name can differ in byte length)
    let Some(prefix) = crate::rel_below(&outer.path, &inner.path) else { return Ok(false) };
    if prefix.is_empty() {
        return Ok(false);
    }
    // the place of the inner root folder in the outer one: reachable, a whole folder (an exclusion of it is lifted:
    // it is in the library). Inside the caller's transaction: a refusal below rolls it back
    admit_chain(conn, outer.id, &prefix, false)?;
    let folders: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, path FROM folder WHERE root = ?1").map_err(f)?;
        let v = st.query_map([inner.id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>().map_err(f)?;
        v
    };
    // folders that exist on both sides: their files move into the outer one, unless names collide
    let mut both: Vec<(i64, i64)> = Vec::new();
    for (id, p) in &folders {
        let target = format!("{prefix}{p}");
        if let Some(o) = conn.query_row("SELECT id FROM folder WHERE root = ?1 AND path = ?2", params![outer.id, target], |r| r.get::<_, i64>(0)).optional().map_err(f)? {
            let clash: i64 = conn.query_row("SELECT count(*) FROM file a JOIN file b ON a.name = b.name WHERE a.folder = ?1 AND b.folder = ?2", params![id, o], |r| r.get(0)).map_err(f)?;
            if clash > 0 {
                return Ok(false);
            }
            both.push((*id, o));
        }
    }
    let now = crate::now();
    for (id, o) in &both {
        conn.execute("UPDATE file SET folder = ?2 WHERE folder = ?1", params![id, o]).map_err(f)?;
        let lr: Option<i64> = conn.query_row("SELECT lr_id FROM folder WHERE id = ?1", [id], |r| r.get(0)).map_err(f)?;
        conn.execute("DELETE FROM folder WHERE id = ?1", [id]).map_err(f)?;
        if lr.is_some() {
            conn.execute("UPDATE folder SET lr_id = coalesce(lr_id, ?2) WHERE id = ?1", params![o, lr]).map_err(f)?;
        }
    }
    conn.execute("UPDATE folder SET root = ?2, path = ?3 || path WHERE root = ?1", params![inner.id, outer.id, prefix]).map_err(f)?;
    let excluded: Vec<String> = {
        let mut st = conn.prepare("SELECT rel FROM excluded_path WHERE root = ?1").map_err(f)?;
        let v = st.query_map([inner.id], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>().map_err(f)?;
        v
    };
    for rel in excluded {
        conn.execute("INSERT OR IGNORE INTO excluded_path(root, rel, time) VALUES(?1, ?2, ?3)", params![outer.id, format!("{prefix}{rel}"), now]).map_err(f)?;
    }
    // the state of the quick sync: listed again next time (cheap, and never wrong)
    conn.execute("DELETE FROM folder_scan WHERE root = ?1 AND (rel = ?2 OR substr(rel, 1, length(?2)) = ?2)", params![outer.id, prefix]).map_err(f)?;
    let left: i64 = conn.query_row("SELECT count(*) FROM folder WHERE root = ?1", [inner.id], |r| r.get(0)).map_err(f)?;
    if left != 0 {
        return Err(format!("merge {}: {left} folders left", inner.path));
    }
    crate::held_folders::move_root(conn, inner.id, outer.id, &prefix)?;
    conn.execute("DELETE FROM root_folder WHERE id = ?1", [inner.id]).map_err(f)?;
    Ok(true)
}

/// Is `inner` a root folder that may be merged into `outer`: both own, the inner one without a Lightroom link, the inner
/// path strictly below the outer one (by name; [`same_tree`] checks the disk).
fn mergeable(conn: &Connection, outer: &crate::db::Root, inner: &crate::db::Root) -> bool {
    if outer.id == inner.id || outer.origin != "own" || inner.origin != "own" {
        return false;
    }
    let lr: Option<i64> = conn.query_row("SELECT lr_id FROM root_folder WHERE id = ?1", [inner.id], |r| r.get(0)).ok().flatten();
    lr.is_none() && crate::rel_below(&outer.path, &inner.path).is_some_and(|p| !p.is_empty())
}

/// Does `inner` really lie inside `outer` on disk: both reachable, on the same device (a drive mounted inside a folder
/// is a boundary) and not reached through a symbolic link (the resolved inner path is the resolved outer path plus the
/// same components). Unreachable: no (merged later, when both are there).
fn same_tree(outer: &str, inner: &str) -> bool {
    let (o, i) = (Path::new(outer.trim_end_matches(['/', '\\'])), Path::new(inner.trim_end_matches(['/', '\\'])));
    let (Some(od), Some(id)) = (crate::platform::device(o), crate::platform::device(i)) else { return false };
    if od != id {
        return false;
    }
    let (Ok(oc), Ok(ic)) = (std::fs::canonicalize(o), std::fs::canonicalize(i)) else { return false };
    match (crate::rel_below(outer, inner), crate::rel_below(&oc.to_string_lossy(), &ic.to_string_lossy())) {
        (Some(a), Some(b)) => crate::path_key(&a) == crate::path_key(&crate::nfc(&b)),
        _ => false,
    }
}

/// Merge every own root folder lying inside another own root folder into the outermost one, in one transaction per
/// root folder. Returns the number merged. The invariant afterwards: no own root folder inside another (except where
/// [`merge_one`] refused, which leaves both untouched).
pub fn merge_nested_roots(db: &Db) -> Result<usize, String> {
    let mut n = 0;
    // pairs checked on disk and found not mergeable (other device, symbolic link, unreachable): asked once per call
    let mut apart: HashSet<(i64, i64)> = HashSet::new();
    let mut deferred = false;
    loop {
        let roots = db.roots().map_err(f)?;
        // merging an inner one into its closest outer, repeatedly, ends at the top
        let pairs: Vec<(crate::db::Root, crate::db::Root)> = roots
            .iter()
            .flat_map(|i| roots.iter().filter(move |o| mergeable(&db.conn, o, i)).map(move |o| (o.clone(), i.clone())))
            .filter(|(o, i)| !roots.iter().any(|m| m.id != o.id && mergeable(&db.conn, m, i) && m.path.len() > o.path.len()))
            .filter(|(o, i)| !apart.contains(&(o.id, i.id)))
            .collect();
        let mut merged_any = false;
        for (o, i) in pairs {
            if !same_tree(&o.path, &i.path) {
                apart.insert((o.id, i.id));
                continue;
            }
            // a "Verschieben nach …" job (running or paused) finds its folders by root folder path and relative path:
            // merging now would pull them away under it. Merged when the job is over (`crate::move_job`).
            if crate::move_job::blocks_merge(&i.path) || crate::move_job::blocks_merge(&o.path) {
                deferred = true;
                continue;
            }
            // a refusal is an error of the block: it rolls back what was written until then
            let merged = db.write_block(|tx, _| if merge_one(tx, &o, &i)? { Ok(()) } else { Err(REFUSED.to_string()) });
            if merged.as_ref().is_err_and(|e| e != REFUSED) {
                merged.clone()?;
            }
            if merged.is_ok() {
                n += 1;
                merged_any = true;
                eprintln!("folder model: root folder {} merged into {}", i.path, o.path);
                break;
            }
            // refused: try the next pair (this one stays as it is)
            apart.insert((o.id, i.id));
        }
        if !merged_any {
            break;
        }
    }
    let _ = db.set_info(MERGE_DEFERRED_KEY, if deferred { "1" } else { "" });
    Ok(n)
}

/// `info` key: a merge of nested root folders waited for a move job ([`merge_nested_roots`]); done when it is over.
const MERGE_DEFERRED_KEY: &str = "merge_roots_deferred";

/// Merge nested root folders that waited for a move job, when none blocks any more (end of a job, full sync).
pub fn merge_deferred(db: &Db) -> usize {
    if db.info(MERGE_DEFERRED_KEY).is_none_or(|v| v.is_empty()) {
        return 0;
    }
    match merge_nested_roots(db) {
        Ok(n) => {
            if n > 0 {
                let _ = crate::backup::write_roots(db);
            }
            n
        }
        Err(e) => {
            eprintln!("folder model: deferred merge failed: {e}");
            0
        }
    }
}

// ───────────────────────────────────────────── Selection folders, "take in the whole folder"

/// Every folder that is a selection, as (root id, relative path).
pub fn selection_folders(db: &Db) -> HashSet<(i64, String)> {
    let Ok(mut st) = db.conn.prepare("SELECT root, rel FROM excluded_path WHERE rel = '*' OR rel LIKE '%/*'") else { return HashSet::new() };
    st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map(|rows| rows.flatten().map(|(r, rel)| (r, rel.trim_end_matches(crate::manage::PARTIAL).to_string())).collect())
        .unwrap_or_default()
}

/// Is folder `dir` (absolute) only partly in the library: a selection, or a folder of the library with something
/// excluded at or below it? Then "+" or "Ganzen Ordner aufnehmen" asks first ([`whole_folder_preview`]).
pub fn partly_in(db: &Db, dir: &Path) -> bool {
    let Some((root, rel)) = crate::manage::root_and_rel(db, dir) else { return false };
    // only what "+" changes: exclusions it keeps (export target, removed by the user) are no reason to ask
    crate::manage::open_whole_split(&db.conn, root, &rel).is_ok_and(|(lifted, _)| !lifted.is_empty())
}

/// What taking in folder `dir` as a whole would add: photos on disk at or below it that the library does not hold, and
/// the folders they are in. Reads the disk (the caller runs it off the UI thread).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub photos: usize,
    pub folders: usize,
}

pub fn whole_folder_preview(db: &Db, dir: &Path) -> Result<Preview, String> {
    let top = crate::path_key(&format!("{}/", crate::slash_path(&crate::nfc(dir.to_string_lossy().trim_end_matches(['/', '\\']))).trim_end_matches('/')));
    let known: HashSet<String> = {
        let mut st = db.conn.prepare("SELECT r.path || o.path || d.name FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder r ON r.id = o.root").map_err(f)?;
        let v = st.query_map([], |r| r.get::<_, String>(0)).map_err(f)?.filter_map(|p| p.ok()).map(|p| crate::path_key(&p)).filter(|k| k.starts_with(&top)).collect();
        v
    };
    // exclusions "+" keeps: their photos do not come in ([`crate::manage::open_whole`])
    let (base, kept) = match crate::manage::root_and_rel(db, dir) {
        Some((root, rel)) => {
            let r = db.roots().map_err(f)?.into_iter().find(|r| r.id == root).map(|r| crate::path_key(&crate::slash_path(&r.path))).unwrap_or_default();
            (r, crate::manage::open_whole_split(&db.conn, root, &rel)?.1.iter().map(|k| crate::path_key(k)).collect::<HashSet<String>>())
        }
        None => (String::new(), HashSet::new()),
    };
    let kept_out = |p: &Path, folder: bool| -> bool {
        if kept.is_empty() {
            return false;
        }
        let k = crate::path_key(&crate::slash_path(&crate::nfc(&p.to_string_lossy())));
        let Some(rel) = k.strip_prefix(base.as_str()) else { return false };
        let rel = if folder { format!("{rel}/") } else { rel.to_string() };
        crate::manage::is_excluded(&kept, &rel)
    };
    let mut p = Preview::default();
    let mut stack: Vec<PathBuf> = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut here = 0;
        for e in rd.flatten() {
            let name = crate::nfc(&e.file_name().to_string_lossy());
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !crate::reconcile::skip(&name) && !kept_out(&e.path(), true) {
                    stack.push(e.path());
                }
            } else if ft.is_file() && !name.starts_with('.') && crate::format_from_extension(&name).is_some() && !known.contains(&crate::path_key(&e.path().to_string_lossy())) && !kept_out(&e.path(), false) {
                here += 1;
            }
        }
        if here > 0 {
            p.photos += here;
            p.folders += 1;
        }
    }
    Ok(p)
}

// ───────────────────────────────────────────── Same content elsewhere

/// Photos among `files` (file IDs, just taken in) whose content is in the library at another place already: same size
/// and same partial checksum ([`crate::reconcile::partial_sum`]). Only files whose size occurs elsewhere are read
/// (twice 64 KB); a missing checksum on the other side is computed and stored when the file is reachable. Returns the
/// image IDs (originals) of the new photos and of their twins, for "Zeigen".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Twins {
    /// new photos that have a twin
    pub new: Vec<i64>,
    /// the twins already in the library
    pub others: Vec<i64>,
}

pub fn content_twins(db: &Db, files: &[i64]) -> Result<Twins, String> {
    let mut out = Twins::default();
    if files.is_empty() {
        return Ok(out);
    }
    let fresh: HashSet<i64> = files.iter().copied().collect();
    // one row per file: (id, absolute path, size, stored checksum, original image)
    type Row = (i64, String, i64, Option<String>, Option<i64>);
    const COLS: &str = "SELECT d.id, r.path || o.path || d.name, d.size, d.partial_hash, (SELECT i.id FROM image i WHERE i.file = d.id AND i.copy IS NULL LIMIT 1) \
                        FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder r ON r.id = o.root";
    let read_rows = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> Result<Vec<Row>, String> {
        let mut st = db.conn.prepare_cached(sql).map_err(f)?;
        let v = st.query_map(p, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(f)?.filter_map(|x| x.ok()).collect();
        Ok(v)
    };
    // the new files, in chunks (one query each instead of one per file)
    let mut mine: Vec<Row> = Vec::with_capacity(files.len());
    for chunk in files.chunks(500) {
        let list = chunk.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        mine.extend(read_rows(&format!("{COLS} WHERE d.id IN ({list}) AND d.size IS NOT NULL"), &[])?);
    }
    // the other files of every size that occurs among the new ones: one query per distinct size (index on size)
    let sizes: HashSet<i64> = mine.iter().map(|r| r.2).collect();
    let mut others: HashMap<i64, Vec<Row>> = HashMap::new();
    for &size in &sizes {
        let v: Vec<Row> = read_rows(&format!("{COLS} WHERE d.size = ?1 AND d.status IN (0, 1, 2)"), &[&size])?.into_iter().filter(|r| !fresh.contains(&r.0)).collect();
        if !v.is_empty() {
            others.insert(size, v);
        }
    }
    // missing checksums: computed (disk) only where a size occurs on both sides, stored together in one transaction
    let mut computed: Vec<(i64, String)> = Vec::new();
    let mut sum = |row: &Row| -> Option<String> {
        if let Some(s) = &row.3 {
            return Some(s.clone());
        }
        let s = crate::reconcile::partial_sum(Path::new(&row.1))?;
        computed.push((row.0, s.clone()));
        Some(s)
    };
    // (size, checksum) → original images of the other files
    let mut by_sum: HashMap<(i64, String), Vec<Option<i64>>> = HashMap::new();
    let mut wanted: Vec<(i64, String, Option<i64>)> = Vec::new();
    for row in &mine {
        if !others.contains_key(&row.2) {
            continue;
        }
        if let Some(s) = sum(row) {
            wanted.push((row.2, s, row.4));
        }
    }
    let wanted_sizes: HashSet<i64> = wanted.iter().map(|w| w.0).collect();
    for size in wanted_sizes {
        for row in &others[&size] {
            if let Some(s) = sum(row) {
                by_sum.entry((size, s)).or_default().push(row.4);
            }
        }
    }
    if !computed.is_empty() {
        db.write_block(|tx, _| -> Result<(), String> {
            let mut st = tx.prepare("UPDATE file SET partial_hash = ?2 WHERE id = ?1").map_err(f)?;
            for (id, s) in &computed {
                st.execute(params![id, s]).map_err(f)?;
            }
            Ok(())
        })?;
    }
    let mut twins: BTreeMap<i64, ()> = BTreeMap::new();
    for (size, s, image) in wanted {
        let Some(hits) = by_sum.get(&(size, s)) else { continue };
        twins.extend(hits.iter().flatten().map(|i| (*i, ())));
        if let Some(i) = image {
            out.new.push(i);
        }
    }
    out.others = twins.into_keys().collect();
    Ok(out)
}

/// Which of the files (path, size) outside the library have identical content in it (same size and partial checksum as
/// a library file, [`crate::reconcile::partial_sum`]), wherever the library file lies. Read only: nothing is stored;
/// a library file without a stored checksum is read from disk when reachable.
pub fn known_by_content(db: &Db, files: &[(PathBuf, u64)]) -> HashSet<PathBuf> {
    let mut out = HashSet::new();
    let sizes: HashSet<u64> = files.iter().map(|f| f.1).collect();
    let mut sums: HashMap<u64, HashSet<String>> = HashMap::new();
    let Ok(mut st) = db.conn.prepare("SELECT r.path || o.path || d.name, d.partial_hash FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder r ON r.id = o.root WHERE d.size = ?1 AND d.status IN (0, 1, 2)") else { return out };
    for size in sizes {
        let rows: Vec<(String, Option<String>)> = st.query_map([size as i64], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default();
        let set = sums.entry(size).or_default();
        for (path, sum) in rows {
            if let Some(sum) = sum.or_else(|| crate::reconcile::partial_sum(Path::new(&path))) {
                set.insert(sum);
            }
        }
    }
    for (path, size) in files {
        if sums.get(size).is_some_and(|set| !set.is_empty()) && crate::reconcile::partial_sum(path).is_some_and(|s| sums[size].contains(&s)) {
            out.insert(path.clone());
        }
    }
    out
}

/// [`content_twins`] of the photos run `run` brought.
pub fn twins_of_run(db: &Db, run: i64) -> Result<Twins, String> {
    let files: Vec<i64> = {
        let mut st = db.conn.prepare("SELECT file FROM image WHERE run = ?1 AND copy IS NULL").map_err(f)?;
        let v = st.query_map([run], |r| r.get(0)).map_err(f)?.filter_map(|x| x.ok()).collect();
        v
    };
    content_twins(db, &files)
}

// ───────────────────────────────────────────── Runs ("Zuletzt importiert")

/// Photos brought by an action of the user (`images`, possibly over several sync runs) become one import run of
/// `kind` ('import' or 'folder'), so "Zuletzt importiert" shows all of them. Returns the run, `None` without photos.
pub fn claim_run(db: &Db, kind: &str, source: &str, images: &[i64]) -> Result<Option<i64>, String> {
    if images.is_empty() {
        return Ok(None);
    }
    let tx = db.conn.unchecked_transaction().map_err(f)?;
    tx.execute("INSERT INTO run(kind, source, started, finished, added) VALUES(?1, ?2, ?3, ?3, ?4)", params![kind, source, crate::now(), images.len() as i64]).map_err(f)?;
    let run = tx.last_insert_rowid();
    for chunk in images.chunks(500) {
        let list = chunk.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        tx.execute(&format!("UPDATE image SET run = ?1 WHERE id IN ({list})"), [run]).map_err(f)?;
    }
    tx.commit().map_err(f)?;
    Ok(Some(run))
}

// ───────────────────────────────────────────── Notice for new files in a selection

/// `info` key: per selection folder the number of new files last reported (JSON object path → count).
const SEEN_KEY: &str = "selection_new_seen";

/// New files in selection folders found by a sync (folder path → count): only the folders whose count grew since the
/// last notice are returned (each change is reported once), and the counts are remembered.
pub fn selection_notice(db: &Db, found: &BTreeMap<String, usize>) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let _ = db.update_info(SEEN_KEY, |old| {
        let seen: HashMap<String, usize> = old.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        out = found.iter().filter(|(k, n)| seen.get(*k).is_none_or(|s| *n > s)).map(|(k, n)| (k.clone(), *n)).collect();
        // (folders without new files any more are forgotten: a later new file is reported again)
        serde_json::to_string(found).ok()
    });
    out
}

// ───────────────────────────────────────────── Migration (schema 21)

/// What the migration to the folder model did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Migrated {
    pub runs: usize,
    pub closed_markers: usize,
    pub merged_roots: usize,
}

/// Runs of "+" in FOLDERS ('root_folder') become folder imports (they count as "Zuletzt importiert"), the marker "+"
/// ("no new subfolders") goes everywhere. Inside the transaction of the caller; merging nested root folders follows
/// separately ([`merge_nested_roots`], one transaction per root folder).
pub fn migrate_markers(conn: &Connection) -> Result<Migrated, String> {
    let runs = conn.execute("UPDATE run SET kind = 'folder' WHERE kind = 'root_folder'", []).map_err(f)?;
    let closed_markers = conn.execute("DELETE FROM excluded_path WHERE rel = '+' OR rel LIKE '%/+'", []).map_err(f)?;
    Ok(Migrated { runs, closed_markers, merged_roots: 0 })
}

#[cfg(test)]
#[path = "folder_model_tests.rs"]
mod tests;
