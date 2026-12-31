//! "Copy to …": photos copied with their sidecars and camera JPEGs into another folder. The originals are never
//! touched.
//!
//! The files take the way of a move between volumes ([`crate::relocate`]): verified copy steps (SHA-256, nothing is
//! ever overwritten), one journal, all or nothing. What is different is the end: the source stays, and the library
//! gets new rows instead of moved ones. A target folder the library holds (whole or a selection) takes the copies in
//! with everything the user gave the originals ([`enter`]): stars, flag, label, keywords, texts, develop settings with
//! history and snapshots, virtual copies, faces. They are photos of their own from then on; collections and series
//! stay with the originals. Any other target only gets the files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use crate::db::Db;
use crate::relocate::{self, Change, Dispose, Operation, Step};

/// `Operation::kind` of a copy.
pub const KIND: &str = "copy";

type R<T> = Result<T, String>;

fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Reserve on the target beyond the bytes copied: 1 % or at least 64 MB (as for moving a folder).
fn reserve(bytes: u64) -> u64 {
    (bytes / 100).max(64 << 20)
}

/// Copy `files` (each with its sidecars and camera JPEG) into `target_dir`; `title` names the operation for the user.
pub fn plan(db: &Db, files: &[i64], target_dir: &Path, title: String) -> R<Operation> {
    if crate::apple_photos::in_photos_library(target_dir) {
        return Err("Nie in die Bibliothek von Apple Fotos kopieren".into());
    }
    crate::write_target::check(target_dir)?;
    let place = library_place(db, target_dir);
    let mut v = relocate::empty(KIND, title);
    let mut seen = std::collections::HashSet::new();
    for &file in files {
        let from = db.file_path(file).ok_or("Datei unbekannt")?;
        if crate::apple_photos::in_photos_library(&from) {
            return Err("Fotos aus Apple Fotos lassen sich hier nicht kopieren".into());
        }
        let (folder, name): (i64, String) = db.conn.query_row("SELECT folder, name FROM file WHERE id = ?1", [file], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?;
        let to = target_dir.join(from.file_name().ok_or("Datei unbekannt")?);
        let half = |jpeg: &str| !matches!(crate::pair_version::jpeg_beside(&db.conn, file, jpeg), crate::pair_version::Beside::Own);
        let mut group = vec![(from.clone(), to.clone())];
        group.extend(relocate::companions(&from, &to, &half));
        for (i, (a, b)) in group.into_iter().enumerate() {
            if !seen.insert(a.clone()) {
                continue;
            }
            if let Some((root, rel)) = &place {
                let (id, to_name) = if i == 0 {
                    (Some(file), name.clone())
                } else {
                    // a camera JPEG the library holds as a photo of its own is entered as one too
                    let n = a.file_name().map(|n| crate::nfc(&n.to_string_lossy())).unwrap_or_default();
                    (db.conn.query_row("SELECT id FROM file WHERE folder = ?1 AND name = ?2", params![folder, n], |r| r.get(0)).optional().map_err(f)?, n)
                };
                if let Some(id) = id {
                    refuse_taken(db, *root, rel, &to_name)?;
                    v.changes.push(Change::Copied { file: id, root: *root, rel: rel.clone(), name: to_name });
                }
            }
            v.steps.push(Step::copy(a, b));
        }
    }
    relocate::check(&v)?;
    let bytes: u64 = v.steps.iter().filter_map(|s| s.size).sum();
    if crate::platform::free_bytes(target_dir).is_some_and(|free| free < bytes + reserve(bytes)) {
        return Err("Am Ziel ist zu wenig Platz".into());
    }
    Ok(v)
}

/// Root folder and relative path of `dir` when the library holds that folder. A folder left out of the library, or one
/// a selection does not know, stays outside: copying files into it does not bring it in.
fn library_place(db: &Db, dir: &Path) -> Option<(i64, String)> {
    let root = db.root_to_path(dir)?;
    let whole = format!("{}/", crate::nfc(dir.to_string_lossy().trim_end_matches(['/', '\\'])));
    let rel = whole.strip_prefix(&root.path)?.to_string();
    crate::folder_model::holds(&db.conn, root.id, &rel).then_some((root.id, rel))
}

/// A row of that name at the target whose file is missing would be mixed up with the copy.
fn refuse_taken(db: &Db, root: i64, rel: &str, name: &str) -> R<()> {
    match find(&db.conn, root, rel, name)? {
        Some(_) => Err(format!("In der Bibliothek gibt es am Ziel schon einen Eintrag „{name}“ (Datei fehlt) – erst diesen Eintrag entfernen")),
        None => Ok(()),
    }
}

fn find(conn: &Connection, root: i64, rel: &str, name: &str) -> R<Option<i64>> {
    conn.query_row("SELECT d.id FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND o.path = ?2 AND d.name = ?3", params![root, rel, name], |r| r.get(0)).optional().map_err(f)
}

/// Rows hanging on a file that describe its content or its development (never links to Lightroom, imports or exports).
const OF_FILE: &[&str] = &[
    "place", "capture_detail", "file_text", "ai", "image_vector", "text_vector", "text_vector_model", "image_vector_model", "aesthetic_score", "embed_original", "image_quality", "develop_state",
    "develop_step", "develop_cursor", "develop_snapshot",
];
/// Rows hanging on an image (original or virtual copy) that the user gave it.
const OF_IMAGE: &[&str] = &["image_meta", "image_field", "content_term_rejected", "image_keyword", "image_rating_own", "pair_shown", "face"];

fn columns(conn: &Connection, table: &str, skip: &[&str]) -> R<Vec<String>> {
    let mut st = conn.prepare("SELECT name FROM pragma_table_info(?1)").map_err(f)?;
    let all = st.query_map([table], |r| r.get::<_, String>(0)).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>().map_err(f)?;
    Ok(all.into_iter().filter(|c| !skip.contains(&c.as_str())).collect())
}

fn quoted(v: &[String]) -> String {
    v.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ")
}

/// The rows of `table` that hang on `old` once more, hanging on `new` (`key` = the column of the owner).
fn repeat_rows(conn: &Connection, table: &str, key: &str, old: i64, new: i64) -> R<()> {
    // an own number of the row is given anew; the owner itself may be the primary key ("file", "image")
    let cols = columns(conn, table, &["id", "lr_id", key])?;
    conn.execute(&format!("DELETE FROM {table} WHERE {key} = ?1"), [new]).map_err(f)?;
    let more = if cols.is_empty() { String::new() } else { format!(", {}", quoted(&cols)) };
    conn.execute(&format!("INSERT INTO {table}({key}{more}) SELECT ?2{more} FROM {table} WHERE {key} = ?1"), params![old, new]).map_err(f)?;
    Ok(())
}

/// Give row `new` of `table` the values of row `old`, without `skip`.
fn take_values(conn: &Connection, table: &str, old: i64, new: i64, skip: &[&str]) -> R<()> {
    let cols = columns(conn, table, skip)?;
    let values: Vec<Value> = conn.query_row(&format!("SELECT {} FROM {table} WHERE id = ?1", quoted(&cols)), [old], |r| (0..cols.len()).map(|i| r.get(i)).collect()).map_err(f)?;
    let set = cols.iter().enumerate().map(|(i, c)| format!("\"{c}\" = ?{}", i + 1)).collect::<Vec<_>>().join(", ");
    let id = Value::Integer(new);
    conn.execute(&format!("UPDATE {table} SET {set} WHERE id = ?{}", cols.len() + 1), params_from_iter(values.iter().chain([&id]))).map_err(f)?;
    Ok(())
}

/// Enter the copy `name` in folder `rel` of `root` with everything `file` has (inside the transaction of the
/// operation). A row the sync made for the new file while the others were still being copied is taken over.
pub(crate) fn enter(conn: &Connection, file: i64, root: i64, rel: &str, name: &str) -> R<()> {
    crate::reconcile::enter_folder_chain(conn, root, rel).map_err(f)?;
    let folder: i64 = conn.query_row("SELECT id FROM folder WHERE root = ?1 AND path = ?2", params![root, rel], |r| r.get(0)).map_err(f)?;
    // a photo of that name once removed from the library here: the copy belongs in it
    conn.execute("DELETE FROM excluded_path WHERE root = ?1 AND rel = ?2", params![root, format!("{rel}{name}")]).map_err(f)?;
    let new = match find(conn, root, rel, name)? {
        Some(id) => id,
        None => {
            conn.execute("INSERT INTO file(folder, name, format) SELECT ?2, ?3, format FROM file WHERE id = ?1", params![file, folder, name]).map_err(f)?;
            conn.last_insert_rowid()
        }
    };
    take_values(conn, "file", file, new, &["id", "folder", "name", "lr_id"])?;
    // size and time as they are on the disk of the target (a coarser clock there must not look like a change)
    let path: String = conn.query_row("SELECT path FROM root_folder WHERE id = ?1", [root], |r| r.get(0)).map_err(f)?;
    if let Ok(m) = std::fs::metadata(PathBuf::from(format!("{path}{rel}{name}"))) {
        let time = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        conn.execute("UPDATE file SET size = ?2, mtime = ?3, status = 0 WHERE id = ?1", params![new, m.len() as i64, time]).map_err(f)?;
    }
    for table in OF_FILE {
        repeat_rows(conn, table, "file", file, new)?;
    }
    let mut st = conn.prepare("SELECT id, copy FROM image WHERE file = ?1 ORDER BY id").map_err(f)?;
    let images = st.query_map([file], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>().map_err(f)?;
    for (old, copy) in images {
        let there: Option<i64> = conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS ?2", params![new, copy], |r| r.get(0)).optional().map_err(f)?;
        let image = match there {
            Some(i) => i,
            None => {
                conn.execute("INSERT INTO image(file, copy) VALUES(?1, ?2)", params![new, copy]).map_err(f)?;
                conn.last_insert_rowid()
            }
        };
        take_values(conn, "image", old, image, &["id", "file", "copy", "lr_id", "lr_state", "lr_touch", "run"])?;
        for table in OF_IMAGE {
            repeat_rows(conn, table, "image", old, image)?;
        }
    }
    // the sidecar beside the original may lag behind the library, or not exist: written for the copy where the user
    // wants sidecars
    if crate::store::write_sidecars() {
        crate::store::queue_sidecar(conn, new)?;
    }
    Ok(())
}

/// Files of the copies a finished operation entered into the library: (file, original image).
pub fn entered(db: &Db, v: &Operation) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    for c in &v.changes {
        if let Change::Copied { root, rel, name, .. } = c {
            if let Ok(Some(file)) = find(&db.conn, *root, rel, name) {
                if let Ok(image) = db.conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [file], |r| r.get(0)) {
                    out.push((file, image));
                }
            }
        }
    }
    out
}

/// Has the user worked on one of these copies since they were made?
fn worked_on(db: &Db, copies: &[(i64, i64)], since: i64) -> R<bool> {
    for (file, _) in copies {
        let image: i64 = db.conn.query_row("SELECT coalesce(max(max(coalesce(changed, 0), coalesce(rating_time, 0), coalesce(keywords_time, 0))), 0) FROM image WHERE file = ?1", [file], |r| r.get(0)).map_err(f)?;
        let develop: i64 = db.conn.query_row("SELECT coalesce(max(settings_time), 0) FROM develop_state WHERE file = ?1", [file], |r| r.get(0)).map_err(f)?;
        if image.max(develop) > since {
            return Ok(true);
        }
    }
    Ok(false)
}

/// ⌘Z: the copies go to the trash and leave the library. Refused as a whole when a copy was changed since, in its file
/// or in the library; the originals are not looked at.
pub fn undo(db: &Db, v: &mut Operation, dispose: Dispose) -> R<()> {
    crate::backup_view::refuse()?;
    if v.status != "done" {
        return Err("nur abgeschlossene Vorgänge lassen sich rückgängig machen".into());
    }
    let changed = || Err(format!("„{}“ nicht rückgängig gemacht: Die Kopien wurden seither bearbeitet", v.title));
    // the number of an operation is its start in nanoseconds
    let start = v.id.parse::<u128>().unwrap_or(0) / 1_000_000_000;
    let copies = entered(db, v);
    if worked_on(db, &copies, v.finished.unwrap_or(start as i64))? {
        return changed();
    }
    let mut files = Vec::new();
    for s in &v.steps {
        let Ok(m) = std::fs::symlink_metadata(&s.by_key) else { continue };
        let sidecar = s.by_key.extension().is_some_and(|e| e.eq_ignore_ascii_case("xmp"));
        // the copy has the time of its original: a later one means it was written to
        let time = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        let original = std::fs::metadata(&s.from).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        let touched = time > v.finished.unwrap_or(start as i64) && Some(time) != original;
        if !m.is_file() || (!sidecar && (Some(m.len()) != s.size || touched)) {
            return changed();
        }
        files.push(s.by_key.clone());
    }
    let mut by_root: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for p in files {
        let root = db.root_to_path(&p).map(|r| PathBuf::from(r.path)).or_else(|| p.parent().map(Path::to_path_buf)).unwrap_or_default();
        by_root.entry(root).or_default().push(p);
    }
    let mut failure = None;
    for (root, list) in by_root {
        if let Err(e) = dispose(&list, &root) {
            failure = Some(e);
        }
    }
    // only what really went leaves the library
    let gone: Vec<i64> = copies.iter().filter(|(file, _)| db.file_path(*file).is_some_and(|p| !p.exists())).map(|(_, image)| *image).collect();
    if !gone.is_empty() {
        crate::manage::remove_trashed_photos(db, &gone)?;
    }
    if let Some(e) = failure {
        return Err(format!("„{}“ nicht ganz rückgängig gemacht: {e}", v.title));
    }
    v.status = "undone".into();
    v.save()
}
