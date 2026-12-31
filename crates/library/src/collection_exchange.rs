//! A collection as a file: its sequence, chapters and photos set aside, to keep or to hand on.
//!
//! JSON with English keys (`format` "graineo-collection", `version` 1). A photo is named by what it is recognised by
//! (file name, size, checksum over the first and last 64 KB, capture time), never by a path. [`import`] creates a new
//! collection and enters every photo of the file as a kept place ([`crate::collection_keep`]); the photos that are in
//! the library take their places at once, the others when they come in.

use rusqlite::params;
use serde_json::{json, Value};

use crate::collection_keep::{self, Identity};
use crate::db::Db;
use crate::manage::Snapshot;

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

pub const FORMAT: &str = "graineo-collection";
pub const VERSION: i64 = 1;
/// File name extension of a collection file.
pub const EXTENSION: &str = "json";

/// Why a file is not read (shown as it is; translated in the app).
pub const NOT_A_COLLECTION: &str = "Die Datei ist keine Sammlung aus graineo.";
pub const TOO_NEW: &str = "Die Datei stammt aus einer neueren Version von graineo.";
pub const ONLY_PLAIN: &str = "Nur einfache Sammlungen lassen sich exportieren.";

fn photo_json(position: f64, aside: bool, i: &Identity) -> Value {
    json!({
        "position": position,
        "aside": aside,
        "name": i.name,
        "size": i.size,
        "partialHash": i.partial_hash,
        "sha256": i.sha256,
        "captureTime": i.capture_time,
        "copy": i.copy,
    })
}

/// The collection as the text of a collection file. Photos without a checksum get one first where their file can be
/// read (128 KB each). Kept places are written like photos: the file holds the whole sequence.
pub fn export(db: &Db, collection: i64) -> R<String> {
    let (name, kind): (String, i64) = db.conn.query_row("SELECT name, kind FROM collection WHERE id = ?1", [collection], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?;
    if kind != crate::manage::COLLECTION {
        return Err(ONLY_PLAIN.into());
    }
    let without: Vec<i64> = {
        let mut st = db
            .conn
            .prepare("SELECT DISTINCT d.id FROM collection_image ci JOIN image b ON b.id = ci.image JOIN file d ON d.id = b.file WHERE ci.collection = ?1 AND d.partial_hash IS NULL")
            .map_err(f)?;
        let v = st.query_map([collection], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
        v
    };
    collection_keep::store_checksums(db, &without);
    let state = crate::collection_sequence::state(db, collection)?;
    let mut photos: Vec<(f64, Value)> = Vec::new();
    for &(image, position, aside) in &state.photos {
        if let Some(i) = collection_keep::identity_of(&db.conn, image).map_err(f)? {
            photos.push((position, photo_json(position, aside, &i)));
        }
    }
    for k in collection_keep::places(&db.conn, Some(collection))? {
        photos.push((k.position, photo_json(k.position, k.aside, &k.identity)));
    }
    photos.sort_by(|a, b| a.0.total_cmp(&b.0));
    let chapters: Vec<Value> = state.chapters.iter().map(|c| json!({"position": c.position, "title": c.title})).collect();
    let content = json!({
        "app": crate::APP,
        "format": FORMAT,
        "version": VERSION,
        "name": name,
        "ownSequence": state.marked,
        "chapters": chapters,
        "photos": photos.into_iter().map(|p| p.1).collect::<Vec<_>>(),
    });
    serde_json::to_string_pretty(&content).map_err(|e| e.to_string())
}

/// What reading a collection file did.
#[derive(Debug)]
pub struct Imported {
    pub collection: i64,
    pub name: String,
    /// photos of the file that are in the library and took their places
    pub placed: usize,
    /// places that wait for their photos
    pub open: usize,
    /// ⌘Z: `crate::manage::undo` deletes the collection again
    pub undo: Snapshot,
}

/// Read a collection file: a new plain collection at the top level (the name is made unique) with the chapters and the
/// sequence of the file. Photos of the library take their places, the rest stays kept.
pub fn import(db: &Db, text: &str) -> R<Imported> {
    let v: Value = serde_json::from_str(text).map_err(|_| NOT_A_COLLECTION.to_string())?;
    if v["format"].as_str() != Some(FORMAT) {
        return Err(NOT_A_COLLECTION.into());
    }
    if v["version"].as_i64().unwrap_or(0) > VERSION {
        return Err(TOO_NEW.into());
    }
    let text_of = |x: &Value| x.as_str().map(str::to_string);
    let photos: Vec<(f64, bool, Identity)> = v["photos"]
        .as_array()
        .map(|a| {
            a.iter()
                .enumerate()
                .filter_map(|(n, p)| {
                    let identity = Identity {
                        name: text_of(&p["name"])?,
                        size: p["size"].as_i64(),
                        partial_hash: text_of(&p["partialHash"]),
                        sha256: text_of(&p["sha256"]),
                        capture_time: text_of(&p["captureTime"]),
                        copy: text_of(&p["copy"]),
                    };
                    Some((p["position"].as_f64().unwrap_or(n as f64 + 1.0), p["aside"].as_bool().unwrap_or(false), identity))
                })
                .collect()
        })
        .unwrap_or_default();
    let name = v["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Sammlung");
    let collection = crate::manage::create_collection(db, crate::manage::COLLECTION, name, None, None)?;
    let tx = db.conn.unchecked_transaction().map_err(f)?;
    for c in v["chapters"].as_array().into_iter().flatten() {
        let Some(position) = c["position"].as_f64() else { continue };
        tx.execute("INSERT INTO collection_chapter(collection, position, title) VALUES(?1, ?2, ?3)", params![collection, position, c["title"].as_str().unwrap_or("")]).map_err(f)?;
    }
    if v["ownSequence"].as_bool().unwrap_or(false) || v["chapters"].as_array().is_some_and(|c| !c.is_empty()) {
        tx.execute("INSERT OR IGNORE INTO collection_own_sequence(collection, since) VALUES(?1, ?2)", params![collection, crate::now()]).map_err(f)?;
    }
    for (position, aside, identity) in &photos {
        collection_keep::insert(&tx, collection, *position, *aside, identity).map_err(f)?;
    }
    tx.commit().map_err(f)?;
    collection_keep::fill(db, None)?;
    let open = collection_keep::count(db, collection);
    let name: String = db.conn.query_row("SELECT name FROM collection WHERE id = ?1", [collection], |r| r.get(0)).map_err(f)?;
    let mut undo = Snapshot::default();
    undo.add_rows("collection", &["id"], vec![vec![rusqlite::types::Value::Integer(collection)]], Vec::new());
    Ok(Imported { collection, name, placed: photos.len().saturating_sub(open), open, undo })
}
