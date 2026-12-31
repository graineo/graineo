//! What a rebuild takes over from the previous library. Since 08.11.2026 the library is the main store: ratings,
//! flags, labels, keywords, develop settings and history, virtual copies and collections live only there (sidecars
//! are an option, off by default), so a rebuild that reads only folders, sidecars and the Lightroom catalog would
//! lose them without a word. [`carry_over`] copies them from the previous library (opened read only) into the rebuilt
//! one, photo by photo, matched by path (the ids of a rebuilt library are new).
//!
//! The previous library wins, with two exceptions where what the rebuild read from a sidecar is strictly newer: the
//! rating group (`rating_time`) and the develop settings (`settings_time`). A damaged previous library does not stop
//! the rebuild: every part reports its own error ([`Carried::errors`]).

use std::collections::HashMap;

use rusqlite::types::Value;
use rusqlite::{params, Connection, OptionalExtension};

type R<T> = Result<T, String>;

fn e(x: rusqlite::Error) -> String {
    x.to_string()
}

/// Counts of what was taken over (all zero for a previous library without such data).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Carried {
    /// photos of the previous library found again in the rebuilt one
    pub photos: usize,
    /// photos of the previous library that are not in the rebuilt one (their data stays in the old file only)
    pub left_behind: usize,
    /// images whose ratings, caption and descriptive values were taken over
    pub ratings: usize,
    /// develop settings of photos and virtual copies taken over
    pub develop: usize,
    /// virtual copies created
    pub copies: usize,
    /// keyword links taken over
    pub keywords: usize,
    /// collections created or found again
    pub collections: usize,
    /// series and stacks of the user (cover, order, members) taken over
    pub stacks: usize,
    /// parts that failed (the rebuild goes on)
    pub errors: Vec<String>,
}

impl Carried {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "photos": self.photos, "leftBehind": self.left_behind, "ratings": self.ratings, "develop": self.develop,
            "copies": self.copies, "keywords": self.keywords, "collections": self.collections, "stacks": self.stacks, "errors": self.errors,
        })
    }
}

fn has_table(c: &Connection, name: &str) -> bool {
    c.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [name], |r| r.get(0)).unwrap_or(false)
}

fn columns(c: &Connection, table: &str) -> Vec<String> {
    let Ok(mut st) = c.prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid") else { return Vec::new() };
    st.query_map([table], |r| r.get::<_, String>(0)).map(|v| v.flatten().collect()).unwrap_or_default()
}

/// Columns both libraries know, without `skip`.
fn shared(src: &Connection, dst: &Connection, table: &str, skip: &[&str]) -> Vec<String> {
    let there = columns(dst, table);
    columns(src, table).into_iter().filter(|c| there.contains(c) && !skip.contains(&c.as_str())).collect()
}

fn quoted(v: &[String]) -> String {
    v.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(",")
}

fn row_values(r: &rusqlite::Row, from: usize, n: usize) -> rusqlite::Result<Vec<Value>> {
    (0..n).map(|i| r.get::<_, Value>(from + i)).collect()
}

/// path (root + folder + name) -> id of every file of a library
fn files_by_path(c: &Connection) -> R<HashMap<String, i64>> {
    let mut st = c.prepare("SELECT s.path || o.path || d.name, d.id FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root").map_err(e)?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map_err(e)?.collect::<rusqlite::Result<Vec<_>>>().map_err(e)?;
    Ok(rows.into_iter().map(|(p, i)| (crate::nfc(&p), i)).collect())
}

/// Take the user's data over from `src` (the previous library) into `dst` (the rebuilt one).
pub fn carry_over(src: &Connection, dst: &Connection) -> Carried {
    let mut out = Carried::default();
    let tx = match rusqlite::Transaction::new_unchecked(dst, rusqlite::TransactionBehavior::Immediate) {
        Ok(t) => t,
        Err(x) => {
            out.errors.push(format!("transaction: {x}"));
            return out;
        }
    };
    let (files, left) = match map_files(src, &tx) {
        Ok(f) => f,
        Err(x) => {
            out.errors.push(format!("photos: {x}"));
            return out;
        }
    };
    out.photos = files.len();
    out.left_behind = left;
    // old image id -> new image id
    let mut images: HashMap<i64, i64> = HashMap::new();
    let r = carry_images(src, &tx, &files, &mut images, &mut out);
    if let Err(x) = r {
        out.errors.push(format!("images: {x}"));
    }
    let r = carry_develop(src, &tx, &files, &mut out);
    if let Err(x) = r {
        out.errors.push(format!("develop: {x}"));
    }
    if let Err(x) = carry_snapshots(src, &tx, &files) {
        out.errors.push(format!("snapshots: {x}"));
    }
    let r = carry_keywords(src, &tx, &images, &mut out);
    if let Err(x) = r {
        out.errors.push(format!("keywords: {x}"));
    }
    let r = carry_collections(src, &tx, &images, &mut out);
    if let Err(x) = r {
        out.errors.push(format!("collections: {x}"));
    }
    if let Err(x) = carry_stacks(src, &tx, &images, &mut out) {
        out.errors.push(format!("stacks: {x}"));
    }
    if let Err(x) = tx.commit() {
        out.errors.push(format!("commit: {x}"));
    }
    out
}

/// old file id -> new file id, and the number of old files without a counterpart
fn map_files(src: &Connection, dst: &Connection) -> R<(HashMap<i64, i64>, usize)> {
    let new = files_by_path(dst)?;
    let old = files_by_path(src)?;
    let mut map = HashMap::new();
    let mut left = 0;
    for (path, id) in old {
        match new.get(&path) {
            Some(&n) => {
                map.insert(id, n);
            }
            None => left += 1,
        }
    }
    Ok((map, left))
}

/// Ratings, caption, descriptive values and virtual copies of every image.
fn carry_images(src: &Connection, dst: &Connection, files: &HashMap<i64, i64>, images: &mut HashMap<i64, i64>, out: &mut Carried) -> R<()> {
    // columns the user owns; ids, Lightroom links and the run stay what the rebuild made
    let own = shared(src, dst, "image", &["id", "file", "copy", "lr_id", "lr_state", "run", "lr_touch", "lr_text"]);
    let rating_group = ["stars", "flag", "label", "label_lr", "rating_time"];
    let mut st = src.prepare(&format!("SELECT id, file, copy, {} FROM image ORDER BY id", quoted(&own))).map_err(e)?;
    let rows: Vec<(i64, i64, Option<String>, Vec<Value>)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, row_values(r, 3, own.len())?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let time_at = own.iter().position(|c| c == "rating_time");
    for (old_id, old_file, copy, values) in rows {
        let Some(&file) = files.get(&old_file) else { continue };
        let existing: Option<i64> =
            dst.query_row("SELECT id FROM image WHERE file = ?1 AND ((copy IS NULL AND ?2 IS NULL) OR copy = ?2)", params![file, copy], |r| r.get(0)).optional().map_err(e)?;
        let id = match existing {
            Some(id) => id,
            None => {
                dst.execute("INSERT INTO image(file, copy) VALUES(?1, ?2)", params![file, copy]).map_err(e)?;
                out.copies += copy.is_some() as usize;
                dst.last_insert_rowid()
            }
        };
        images.insert(old_id, id);
        // what the rebuild read from a sidecar is kept where it is strictly newer
        let new_time: Option<i64> = dst.query_row("SELECT rating_time FROM image WHERE id = ?1", [id], |r| r.get(0)).map_err(e)?;
        let old_time = time_at.and_then(|i| if let Value::Integer(t) = values[i] { Some(t) } else { None });
        let keep_new_rating = matches!(new_time, Some(n) if n > old_time.unwrap_or(0));
        let mut set = Vec::new();
        let mut vals: Vec<Value> = Vec::new();
        for (c, v) in own.iter().zip(values) {
            if (keep_new_rating && rating_group.contains(&c.as_str())) || matches!(v, Value::Null) {
                continue;
            }
            set.push(format!("\"{c}\" = ?{}", vals.len() + 1));
            vals.push(v);
        }
        if !set.is_empty() {
            vals.push(Value::Integer(id));
            dst.execute(&format!("UPDATE image SET {} WHERE id = ?{}", set.join(", "), vals.len()), rusqlite::params_from_iter(vals.iter())).map_err(e)?;
        }
        out.ratings += 1;
    }
    // descriptive values per image: the previous library wins
    for table in ["image_meta", "image_field", "content_term_rejected"] {
        if !has_table(src, table) || !has_table(dst, table) {
            continue;
        }
        let cols = shared(src, dst, table, &[]);
        let Some(image_at) = cols.iter().position(|c| c == "image") else { continue };
        let mut st = src.prepare(&format!("SELECT {} FROM \"{table}\"", quoted(&cols))).map_err(e)?;
        let rows: Vec<Vec<Value>> = st.query_map([], |r| row_values(r, 0, cols.len())).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        let mut ins = dst.prepare(&format!("INSERT OR REPLACE INTO \"{table}\"({}) VALUES({})", quoted(&cols), vec!["?"; cols.len()].join(","))).map_err(e)?;
        for mut row in rows {
            let Value::Integer(old) = row[image_at] else { continue };
            let Some(&new) = images.get(&old) else { continue };
            row[image_at] = Value::Integer(new);
            ins.execute(rusqlite::params_from_iter(row.iter())).map_err(e)?;
        }
    }
    Ok(())
}

/// Develop settings and history per photo and copy.
fn carry_develop(src: &Connection, dst: &Connection, files: &HashMap<i64, i64>, out: &mut Carried) -> R<()> {
    if !has_table(src, "develop_state") {
        return Ok(());
    }
    let cols = shared(src, dst, "develop_state", &["id", "file", "copy"]);
    let mut st = src.prepare(&format!("SELECT file, copy, {} FROM develop_state ORDER BY id", quoted(&cols))).map_err(e)?;
    let rows: Vec<(i64, String, Vec<Value>)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, row_values(r, 2, cols.len())?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
    let time_at = cols.iter().position(|c| c == "settings_time");
    let step_cols = shared(src, dst, "develop_step", &["id"]);
    let has_steps = has_table(src, "develop_step") && has_table(dst, "develop_step");
    let has_cursor = has_table(src, "develop_cursor") && has_table(dst, "develop_cursor");
    for (old_file, copy, values) in rows {
        let Some(&file) = files.get(&old_file) else { continue };
        let new_time: Option<Option<i64>> =
            dst.query_row("SELECT settings_time FROM develop_state WHERE file = ?1 AND copy = ?2", params![file, copy], |r| r.get(0)).optional().map_err(e)?;
        let old_time = time_at.and_then(|i| if let Value::Integer(t) = values[i] { Some(t) } else { None });
        // the rebuild read strictly newer settings from a sidecar: they stay
        if matches!(new_time, Some(Some(n)) if n > old_time.unwrap_or(0)) {
            continue;
        }
        dst.execute("DELETE FROM develop_state WHERE file = ?1 AND copy = ?2", params![file, copy]).map_err(e)?;
        let mut all = vec!["file".to_string(), "copy".to_string()];
        all.extend(cols.iter().cloned());
        let mut vals = vec![Value::Integer(file), Value::Text(copy.clone())];
        vals.extend(values);
        dst.execute(&format!("INSERT INTO develop_state({}) VALUES({})", quoted(&all), vec!["?"; all.len()].join(",")), rusqlite::params_from_iter(vals.iter())).map_err(e)?;
        out.develop += 1;
        if has_steps {
            dst.execute("DELETE FROM develop_step WHERE file = ?1 AND copy = ?2", params![file, copy]).map_err(e)?;
            let mut s = src.prepare(&format!("SELECT {} FROM develop_step WHERE file = ?1 AND copy = ?2", quoted(&step_cols))).map_err(e)?;
            let steps: Vec<Vec<Value>> = s.query_map(params![old_file, copy], |r| row_values(r, 0, step_cols.len())).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
            let file_at = step_cols.iter().position(|c| c == "file");
            let mut ins = dst.prepare(&format!("INSERT OR REPLACE INTO develop_step({}) VALUES({})", quoted(&step_cols), vec!["?"; step_cols.len()].join(","))).map_err(e)?;
            for mut row in steps {
                if let Some(i) = file_at {
                    row[i] = Value::Integer(file);
                }
                ins.execute(rusqlite::params_from_iter(row.iter())).map_err(e)?;
            }
        }
        if has_cursor {
            dst.execute("DELETE FROM develop_cursor WHERE file = ?1 AND copy = ?2", params![file, copy]).map_err(e)?;
            let seq: Option<i64> = src.query_row("SELECT seq FROM develop_cursor WHERE file = ?1 AND copy = ?2", params![old_file, copy], |r| r.get(0)).optional().map_err(e)?;
            if let Some(seq) = seq {
                dst.execute("INSERT INTO develop_cursor(file, copy, seq) VALUES(?1, ?2, ?3)", params![file, copy, seq]).map_err(e)?;
            }
        }
    }
    Ok(())
}

/// Named develop states per photo and copy (independent of the develop settings: a photo can have snapshots only).
fn carry_snapshots(src: &Connection, dst: &Connection, files: &HashMap<i64, i64>) -> R<()> {
    if !has_table(src, "develop_snapshot") || !has_table(dst, "develop_snapshot") {
        return Ok(());
    }
    let cols = shared(src, dst, "develop_snapshot", &["id", "file"]);
    let mut st = src.prepare(&format!("SELECT file, {} FROM develop_snapshot ORDER BY id", quoted(&cols))).map_err(e)?;
    let rows: Vec<(i64, Vec<Value>)> = st.query_map([], |r| Ok((r.get(0)?, row_values(r, 1, cols.len())?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
    let mut all = vec!["file".to_string()];
    all.extend(cols.iter().cloned());
    let mut ins = dst.prepare(&format!("INSERT INTO develop_snapshot({}) VALUES({})", quoted(&all), vec!["?"; all.len()].join(","))).map_err(e)?;
    for (old_file, values) in rows {
        let Some(&file) = files.get(&old_file) else { continue };
        let mut vals = vec![Value::Integer(file)];
        vals.extend(values);
        ins.execute(rusqlite::params_from_iter(vals.iter())).map_err(e)?;
    }
    Ok(())
}

/// Series and stacks the user made or changed, with cover, order and members, and the photos split apart for good. The
/// automatic ones are found again by the grouping, those of Lightroom come with its catalog; a stack of the catalog the
/// user changed (`lr_id`) takes the place of the catalog's.
fn carry_stacks(src: &Connection, dst: &Connection, images: &HashMap<i64, i64>, out: &mut Carried) -> R<()> {
    if !has_table(src, "stack") || !has_table(src, "stack_image") {
        return Ok(());
    }
    let cols = shared(src, dst, "stack", &["id", "cover", "lr_id"]);
    let mut st = src.prepare(&format!("SELECT id, cover, lr_id, {} FROM stack WHERE origin = 'user' ORDER BY id", quoted(&cols))).map_err(e)?;
    let rows: Vec<(i64, Option<i64>, Option<i64>, Vec<Value>)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, row_values(r, 3, cols.len())?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
    let mut all = vec!["cover".to_string(), "lr_id".to_string()];
    all.extend(cols.iter().cloned());
    let mut members_of = src.prepare("SELECT image, position, pinned FROM stack_image WHERE stack = ?1 ORDER BY position").map_err(e)?;
    for (old, cover, lr_id, values) in rows {
        let members: Vec<(i64, i64, i64)> = members_of
            .query_map([old], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?)))
            .map_err(e)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(e)?
            .into_iter()
            .filter_map(|(i, position, pinned)| images.get(&i).map(|&i| (i, position, pinned)))
            .collect();
        if members.len() < 2 {
            continue;
        }
        dst.execute("DELETE FROM stack WHERE lr_id = ?1", [lr_id]).map_err(e)?;
        let mut vals = vec![cover.and_then(|c| images.get(&c)).map_or(Value::Null, |&c| Value::Integer(c)), lr_id.map_or(Value::Null, Value::Integer)];
        vals.extend(values);
        dst.execute(&format!("INSERT INTO stack({}) VALUES({})", quoted(&all), vec!["?"; all.len()].join(",")), rusqlite::params_from_iter(vals.iter())).map_err(e)?;
        let id = dst.last_insert_rowid();
        for (image, position, pinned) in members {
            dst.execute("INSERT OR REPLACE INTO stack_image(image, stack, position, pinned) VALUES(?1, ?2, ?3, ?4)", params![image, id, position, pinned]).map_err(e)?;
        }
        out.stacks += 1;
    }
    if has_table(src, "stack_never") {
        let mut st = src.prepare("SELECT a, b FROM stack_never").map_err(e)?;
        let pairs: Vec<(i64, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        for (a, b) in pairs {
            if let (Some(&a), Some(&b)) = (images.get(&a), images.get(&b)) {
                dst.execute("INSERT OR IGNORE INTO stack_never(a, b) VALUES(?1, ?2)", params![a.min(b), a.max(b)]).map_err(e)?;
            }
        }
    }
    // stacks of the rebuild that lost their photos to one of these
    crate::series::remove_broken(dst).map(|_| ())
}

/// Names from the top of a tree table (`keyword`, `collection`) down to `id`.
fn name_path(c: &Connection, table: &str, id: i64) -> Vec<String> {
    let mut names = Vec::new();
    let mut at = Some(id);
    while let Some(i) = at {
        let row: Option<(String, Option<i64>)> = c.query_row(&format!("SELECT name, parent FROM {table} WHERE id = ?1"), [i], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
        let Some((name, parent)) = row else { break };
        names.push(name);
        at = parent;
        if names.len() > 64 {
            break; // a cycle in a damaged table
        }
    }
    names.reverse();
    names
}

/// Id in `dst` of the tree entry at `path` (names from the top), created when missing. `make` inserts one entry
/// below `parent`; `extra` narrows the search of the last entry (SQL condition).
fn find_or_make(dst: &Connection, table: &str, path: &[String], extra: &str, make: &dyn Fn(Option<i64>, &str) -> R<i64>) -> R<i64> {
    let mut parent: Option<i64> = None;
    for (n, name) in path.iter().enumerate() {
        let narrow = if n + 1 == path.len() { extra } else { "" };
        let found: Option<i64> =
            dst.query_row(&format!("SELECT id FROM {table} WHERE name = ?1 AND parent IS ?2 {narrow} ORDER BY id LIMIT 1"), params![name, parent], |r| r.get(0)).optional().map_err(e)?;
        parent = Some(match found {
            Some(i) => i,
            None => make(parent, name)?,
        });
    }
    parent.ok_or_else(|| "empty path".to_string())
}

fn carry_keywords(src: &Connection, dst: &Connection, images: &HashMap<i64, i64>, out: &mut Carried) -> R<()> {
    if !has_table(src, "keyword") || !has_table(src, "image_keyword") {
        return Ok(());
    }
    let ids: Vec<(i64, i64)> = {
        let mut st = src.prepare("SELECT id, person FROM keyword ORDER BY id").map_err(e)?;
        let x = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        x
    };
    let mut map: HashMap<i64, i64> = HashMap::new();
    for (old, person) in ids {
        let path = name_path(src, "keyword", old);
        let make = |parent: Option<i64>, name: &str| -> R<i64> {
            dst.execute("INSERT INTO keyword(name, parent, person) VALUES(?1, ?2, ?3)", params![name, parent, person]).map_err(e)?;
            Ok(dst.last_insert_rowid())
        };
        map.insert(old, find_or_make(dst, "keyword", &path, "", &make)?);
    }
    if has_table(src, "keyword_option") && has_table(dst, "keyword_option") {
        let mut st = src.prepare("SELECT keyword, export, synonyms FROM keyword_option").map_err(e)?;
        let rows: Vec<(i64, i64, Option<String>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        for (k, export, synonyms) in rows {
            if let Some(&n) = map.get(&k) {
                dst.execute("INSERT OR REPLACE INTO keyword_option(keyword, export, synonyms) VALUES(?1, ?2, ?3)", params![n, export, synonyms]).map_err(e)?;
            }
        }
    }
    let mut st = src.prepare("SELECT image, keyword FROM image_keyword").map_err(e)?;
    let rows: Vec<(i64, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
    for (image, keyword) in rows {
        if let (Some(&i), Some(&k)) = (images.get(&image), map.get(&keyword)) {
            out.keywords += dst.execute("INSERT OR IGNORE INTO image_keyword(image, keyword) VALUES(?1, ?2)", params![i, k]).map_err(e)?;
        }
    }
    Ok(())
}

fn carry_collections(src: &Connection, dst: &Connection, images: &HashMap<i64, i64>, out: &mut Carried) -> R<()> {
    if !has_table(src, "collection") {
        return Ok(());
    }
    type Entry = (i64, i64, Option<String>, Option<String>, i64);
    let rows: Vec<Entry> = {
        let mut st = src.prepare("SELECT id, kind, rules, search, translatable FROM collection ORDER BY id").map_err(e)?;
        let x = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        x
    };
    let mut map: HashMap<i64, i64> = HashMap::new();
    for (old, kind, rules, search, translatable) in rows {
        let path = name_path(src, "collection", old);
        let make = |parent: Option<i64>, name: &str| -> R<i64> {
            dst.execute("INSERT INTO collection(name, parent, kind, rules, search, translatable) VALUES(?1, ?2, ?3, ?4, ?5, ?6)", params![name, parent, kind, rules, search, translatable])
                .map_err(e)?;
            Ok(dst.last_insert_rowid())
        };
        // a set and a collection of the same name below the same parent are two entries
        let id = find_or_make(dst, "collection", &path, &format!("AND kind = {kind}"), &make)?;
        // a smart collection keeps its rule from the previous library
        if kind == 2 {
            dst.execute("UPDATE collection SET rules = ?2, search = ?3 WHERE id = ?1", params![id, rules, search]).map_err(e)?;
        }
        map.insert(old, id);
        out.collections += 1;
    }
    if has_table(src, "collection_image") {
        let mut st = src.prepare("SELECT collection, image, position FROM collection_image").map_err(e)?;
        let rows: Vec<(i64, i64, Option<f64>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        let keeping = crate::collection_keep::has_table(dst);
        for (old_c, old_i, position) in rows {
            let Some(&c) = map.get(&old_c) else { continue };
            if let Some(&i) = images.get(&old_i) {
                dst.execute("INSERT OR REPLACE INTO collection_image(collection, image, position) VALUES(?1, ?2, ?3)", params![c, i, position]).map_err(e)?;
            } else if keeping && crate::collection_keep::keeps(dst, c).map_err(e)? {
                // a photo the rebuilt library does not have: its place is kept until it comes in (`crate::collection_keep`)
                let Some(identity) = crate::collection_keep::identity_of(src, old_i).map_err(e)? else { continue };
                let aside = has_table(src, "collection_aside")
                    && src.query_row("SELECT EXISTS (SELECT 1 FROM collection_aside WHERE collection = ?1 AND image = ?2)", params![old_c, old_i], |r| r.get(0)).map_err(e)?;
                crate::collection_keep::insert(dst, c, position.unwrap_or(0.0), aside, &identity).map_err(e)?;
            }
        }
    }
    // the places the previous library kept
    if has_table(src, "collection_kept") && crate::collection_keep::has_table(dst) {
        for k in crate::collection_keep::places(src, None)? {
            if let Some(&c) = map.get(&k.collection) {
                crate::collection_keep::insert(dst, c, k.position, k.aside, &k.identity).map_err(e)?;
            }
        }
    }
    // chapters, photos set aside and the mark "ordered in graineo" of the collections (new chapter IDs, same positions)
    if has_table(src, "collection_chapter") && has_table(dst, "collection_chapter") {
        let mut st = src.prepare("SELECT collection, position, title FROM collection_chapter ORDER BY id").map_err(e)?;
        let rows: Vec<(i64, f64, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        for (c, position, title) in rows {
            if let Some(&c) = map.get(&c) {
                dst.execute("INSERT INTO collection_chapter(collection, position, title) VALUES(?1, ?2, ?3)", params![c, position, title]).map_err(e)?;
            }
        }
    }
    if has_table(src, "collection_aside") && has_table(dst, "collection_aside") {
        let mut st = src.prepare("SELECT collection, image FROM collection_aside").map_err(e)?;
        let rows: Vec<(i64, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        for (c, i) in rows {
            if let (Some(&c), Some(&i)) = (map.get(&c), images.get(&i)) {
                dst.execute("INSERT OR IGNORE INTO collection_aside(collection, image) VALUES(?1, ?2)", params![c, i]).map_err(e)?;
            }
        }
    }
    if has_table(src, "collection_own_sequence") && has_table(dst, "collection_own_sequence") {
        let mut st = src.prepare("SELECT collection, since FROM collection_own_sequence").map_err(e)?;
        let rows: Vec<(i64, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        for (c, since) in rows {
            if let Some(&c) = map.get(&c) {
                dst.execute("INSERT OR REPLACE INTO collection_own_sequence(collection, since) VALUES(?1, ?2)", params![c, since]).map_err(e)?;
            }
        }
    }
    if has_table(src, "collection_order") && has_table(dst, "collection_order") {
        let mut st = src.prepare("SELECT collection, parent, position FROM collection_order").map_err(e)?;
        let rows: Vec<(i64, Option<i64>, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
        for (c, parent, position) in rows {
            let Some(&c) = map.get(&c) else { continue };
            let parent = parent.and_then(|p| map.get(&p).copied());
            dst.execute("INSERT OR REPLACE INTO collection_order(collection, parent, position) VALUES(?1, ?2, ?3)", params![c, parent, position]).map_err(e)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    /// A library with photos a.jpg … f.jpg, their ids from `first` on.
    fn library(tag: &str, first: i64) -> (std::path::PathBuf, Db) {
        let p = sysdirs::temp_dir().join(format!("graineo-carry-stacks-{tag}-{}.sqlite", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_file(&p);
        let db = Db::open(&p).unwrap();
        db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1,'/x/','x','own'); INSERT INTO folder(id, root, path) VALUES(1,1,'');").unwrap();
        for (k, n) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
            let id = first + k as i64;
            db.conn.execute("INSERT INTO file(id, folder, name, format, capture_time) VALUES(?1, 1, ?2, 'JPG', ?3)", params![id, format!("{n}.jpg"), format!("2024-05-11T1{}:00:0{k}", k / 3)]).unwrap();
            db.conn.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [id]).unwrap();
        }
        crate::series::regroup(&db, false, &|| false).unwrap();
        (p, db)
    }

    #[test]
    fn series_of_the_user_survive_a_rebuild_with_their_order() {
        let (p1, old) = library("old", 1);
        let (p2, new) = library("new", 101);
        let id = crate::series::stack_of(&old.conn, 1).unwrap().unwrap();
        crate::series::set_order(&old, id, &[3, 1, 2], 3).unwrap();
        // photo e taken out of the other series: it is not grouped with d and f again
        crate::series::take_out(&old, 5).unwrap().unwrap();
        let c = carry_over(&old.conn, &new.conn);
        assert_eq!((c.stacks, c.errors), (2, Vec::<String>::new()));
        let get = |image: i64| crate::series::stack_of(&new.conn, image).unwrap().map(|s| crate::series::get(&new.conn, s).unwrap().unwrap());
        let s = get(101).unwrap();
        assert_eq!((s.images.clone(), s.top(), s.ordered, s.origin.as_str()), (vec![103, 101, 102], 103, true, "user"));
        crate::series::regroup(&new, true, &|| false).unwrap();
        assert_eq!(get(101).unwrap().images, [103, 101, 102]);
        assert_eq!(get(104).unwrap().images, [104, 106]);
        assert!(get(105).is_none());
        assert_eq!(new.conn.query_row("SELECT count(*) FROM stack", [], |r| r.get::<_, i64>(0)).unwrap(), 2, "the automatic ones of the rebuild made room");
        drop((old, new));
        let _ = sysdirs::vfs::remove_file(&p1);
        let _ = sysdirs::vfs::remove_file(&p2);
    }
}
