//! What the queue of pending bitmap masks found nothing for, kept across starts: a sky mask on a photo without sky
//! was computed again at every start (the leaf stays pending, the library search finds it each time).
//!
//! `<data_dir>/raster-fill-tried.json` (English keys, format id and version): per photo or virtual copy the wishes
//! that stayed open, and the models that answered. An entry counts only while the models are the same (a module that
//! was updated may find what the old one did not); failures and cancels are never written. A broken file is an empty
//! memory, never an error. Small: at most [`LIMIT`] entries, the oldest fall out.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::Key;

const FILE: &str = "raster-fill-tried.json";
const FORMAT: &str = "graineo-raster-fill-tried";
const VERSION: u32 = 1;
/// Entries kept; older ones fall out.
const LIMIT: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy: Option<String>,
    /// the wishes that found nothing (the queue's signature of them)
    tried: String,
    /// the models that answered ([`models`])
    models: String,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    format: String,
    version: u32,
    entries: Vec<Entry>,
}

/// The models a pending leaf can be computed with, as one id: each module with the start of its first file's pinned
/// checksum, and the system for its own image analysis.
fn models() -> String {
    use library::module::{DEPTH, DEPTH_BASE, SCENE_CLASSES, SKY};
    let mut parts: Vec<String> = [&SKY, &SCENE_CLASSES, &DEPTH, &DEPTH_BASE].iter().map(|d| format!("{}:{}", d.id, d.files.first().map_or("", |f| &f.sha256[..f.sha256.len().min(12)]))).collect();
    parts.push(format!("system:{}", std::env::consts::OS));
    parts.join(",")
}

fn read(path: &Path) -> Vec<Entry> {
    let Ok(text) = sysdirs::vfs::read_to_string(path) else { return Vec::new() };
    match serde_json::from_str::<Stored>(&text) {
        Ok(s) if s.format == FORMAT && s.version <= VERSION => s.entries,
        _ => Vec::new(),
    }
}

/// Side file, then rename: a crash never leaves half a file.
fn write(path: &Path, entries: &[Entry]) -> std::io::Result<()> {
    let text = serde_json::to_string(&Stored { format: FORMAT.into(), version: VERSION, entries: entries.to_vec() }).map_err(std::io::Error::other)?;
    if let Some(dir) = path.parent() {
        sysdirs::vfs::create_dir_all(dir)?;
    }
    let side = path.with_extension("json.part");
    sysdirs::vfs::write(&side, text)?;
    sysdirs::vfs::rename(&side, path)
}

/// The entries of `file` that still count with `models`.
fn load_from(file: &Path, models: &str) -> HashMap<Key, String> {
    read(file).into_iter().filter(|e| e.models == models).map(|e| ((e.path, e.copy), e.tried)).collect()
}

/// `tried`: the photo found nothing for these wishes; `None`: forget it (filled, or the wishes changed). Writes only
/// when something changes.
fn note_in(file: &Path, models: &str, key: &Key, tried: Option<&str>) {
    let mut entries = read(file);
    let before = entries.clone();
    // entries of other models never count again
    entries.retain(|e| e.models == models && !(e.path == key.0 && e.copy == key.1));
    if let Some(tried) = tried {
        entries.push(Entry { path: key.0.clone(), copy: key.1.clone(), tried: tried.into(), models: models.into() });
    }
    if entries.len() > LIMIT {
        entries.drain(..entries.len() - LIMIT);
    }
    if entries != before {
        if let Err(e) = write(file, &entries) {
            engine::log(&format!("pending masks: memory not saved: {e}"));
        }
    }
}

/// One writer at a time (the queue's thread; the lock keeps read-change-write whole anyway).
static WRITE: Mutex<()> = Mutex::new(());

fn file() -> PathBuf {
    library::data_dir().join(FILE)
}

/// What earlier starts found nothing for: photo → the wishes tried.
pub(super) fn load() -> HashMap<Key, String> {
    load_from(&file(), &models())
}

/// See [`note_in`].
pub(super) fn note(key: &Key, tried: Option<&str>) {
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    note_in(&file(), &models(), key, tried);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("graineo-raster-fill-memory-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(FILE)
    }

    fn key(n: &str, copy: Option<&str>) -> Key {
        (PathBuf::from(n), copy.map(str::to_string))
    }

    #[test]
    fn nothing_found_survives_a_restart_per_photo_and_copy() {
        let f = file("restart");
        note_in(&f, "m1", &key("/p/a.jpg", None), Some("[sky]"));
        note_in(&f, "m1", &key("/p/a.jpg", Some("copy 1")), Some("[subject]"));
        let got = load_from(&f, "m1");
        assert_eq!(got.get(&key("/p/a.jpg", None)).map(String::as_str), Some("[sky]"));
        assert_eq!(got.get(&key("/p/a.jpg", Some("copy 1"))).map(String::as_str), Some("[subject]"));
        // filled later: forgotten, the copy stays
        note_in(&f, "m1", &key("/p/a.jpg", None), None);
        let got = load_from(&f, "m1");
        assert_eq!(got.len(), 1);
        assert!(got.contains_key(&key("/p/a.jpg", Some("copy 1"))));
    }

    #[test]
    fn another_model_tries_again() {
        let f = file("model");
        note_in(&f, "m1", &key("/p/a.jpg", None), Some("[sky]"));
        assert!(load_from(&f, "m2").is_empty(), "a new model may find what the old one did not");
        // and the old entries go with the next write
        note_in(&f, "m2", &key("/p/b.jpg", None), Some("[sky]"));
        assert_eq!(read(&f).len(), 1);
    }

    #[test]
    fn a_broken_or_missing_file_is_an_empty_memory_and_the_size_is_bounded() {
        let f = file("broken");
        assert!(load_from(&f, "m").is_empty());
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "{ not json").unwrap();
        assert!(load_from(&f, "m").is_empty());
        let many: Vec<Entry> = (0..LIMIT + 3).map(|i| Entry { path: PathBuf::from(format!("/p/{i}.jpg")), copy: None, tried: "[sky]".into(), models: "m".into() }).collect();
        write(&f, &many).unwrap();
        note_in(&f, "m", &key("/p/new.jpg", None), Some("[sky]"));
        let kept = read(&f);
        assert_eq!(kept.len(), LIMIT);
        assert_eq!(kept.last().unwrap().path, PathBuf::from("/p/new.jpg"));
        assert!(models().contains("system:"));
    }
}
