//! Program settings as a readable file `settings.json` in the data folder (English keys).
//!
//! Reading is lenient (missing or broken file = no settings). Writing is not:
//! an unreadable file is never overwritten but first backed up as `settings.json.broken-<time>`;
//! writes are atomic, changes from several threads are not lost.

use serde_json::{json, Map, Value};
use std::sync::Mutex;

pub fn path() -> std::path::PathBuf {
    crate::data_dir().join("settings.json")
}

/// Largest settings file read (real ones are a few hundred KB): a huge or endless file counts as unreadable
/// (`Err`, the file is kept) instead of filling memory.
const MAX_SETTINGS_BYTES: u64 = 16 * 1024 * 1024;

/// File as object: `Ok(None)` = not present, `Err` = present but not a valid JSON object.
fn read_strict(p: &std::path::Path) -> Result<Option<Map<String, Value>>, String> {
    let text = match sysdirs::vfs::read_to_string_limited(p, MAX_SETTINGS_BYTES) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(mut v @ Value::Object(_)) => {
            // keys written by graineo 1.0 (normally translated once at the start, see [`migrate_file`])
            legacy_names::rename_keys(&mut v, legacy_names::settings_keys::SETTINGS_FILE);
            Ok(v.as_object().cloned())
        }
        Ok(_) => Err(format!("{}: kein JSON-Objekt", p.display())),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// Translate keys of graineo 1.0 in `settings.json` once: a copy of the old file stays next to it
/// (`settings.json.before-1.0.1`). Returns whether the file was rewritten.
pub fn migrate_file(p: &std::path::Path) -> bool {
    let Ok(text) = std::fs::read_to_string(p) else { return false };
    let Ok(mut v) = serde_json::from_str::<Value>(&text) else { return false };
    if !legacy_names::rename_keys(&mut v, legacy_names::settings_keys::SETTINGS_FILE) {
        return false;
    }
    let backup = p.with_file_name("settings.json.before-1.0.1");
    if !backup.exists() && std::fs::copy(p, &backup).is_err() {
        return false;
    }
    crate::files::write_atomic(p, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes()).is_ok()
}

/// Where the settings live. Desktop: the file `settings.json` ([`FileStore`], the default); the browser build keeps
/// them with its host ([`MemoryStore`], seeded from the browser's storage, every change handed back to it).
pub trait Store: Send + Sync {
    /// The stored object: `Ok(None)` = nothing stored, `Err` = stored but unreadable.
    fn load(&self) -> Result<Option<Map<String, Value>>, String>;
    /// Replace the stored object.
    fn save(&self, settings: &Map<String, Value>) -> Result<(), String>;
    /// Put an unreadable store aside before it is started fresh (nothing is lost); `Err` = it could not be.
    fn set_aside(&self) -> Result<(), String> {
        Ok(())
    }
}

/// `settings.json` in the data folder.
pub struct FileStore;

impl Store for FileStore {
    fn load(&self) -> Result<Option<Map<String, Value>>, String> {
        read_strict(&path())
    }
    fn save(&self, settings: &Map<String, Value>) -> Result<(), String> {
        let p = path();
        if let Some(d) = p.parent() {
            sysdirs::vfs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
        crate::files::write_atomic(&p, text.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))
    }
    fn set_aside(&self) -> Result<(), String> {
        let p = path();
        let safe = p.with_file_name(format!("settings.json.broken-{}", crate::now()));
        sysdirs::vfs::rename(&p, &safe).map_err(|e| e.to_string())?;
        eprintln!("settings: unreadable settings.json put aside as {}", safe.display());
        let name = safe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        *ASIDE_NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some((sysdirs::clock::Instant::now(), name));
        Ok(())
    }
}

/// An unreadable `settings.json` that was put aside, once per time it happens: (time, new file name).
static ASIDE_NOTICE: Mutex<Option<(sysdirs::clock::Instant, String)>> = Mutex::new(None);

/// The name of the file an unreadable `settings.json` was put aside as, while the notice is fresh (`within`).
pub fn set_aside_notice(within: std::time::Duration) -> Option<String> {
    ASIDE_NOTICE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(t, _)| t.elapsed() < within).map(|(_, n)| n.clone())
}

/// Settings held in memory, seeded from a JSON text; every change hands the whole object as JSON to `on_change`
/// (the browser host keeps it in the browser's storage).
pub struct MemoryStore {
    settings: Mutex<Map<String, Value>>,
    on_change: Box<dyn Fn(&str) + Send + Sync>,
}

impl MemoryStore {
    /// `seed`: the stored JSON object (missing or not an object: no settings).
    pub fn new(seed: Option<&str>, on_change: impl Fn(&str) + Send + Sync + 'static) -> Self {
        let mut v = seed.and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or(Value::Null);
        legacy_names::rename_keys(&mut v, legacy_names::settings_keys::SETTINGS_FILE);
        let settings = match v {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        MemoryStore { settings: Mutex::new(settings), on_change: Box::new(on_change) }
    }
}

impl Store for MemoryStore {
    fn load(&self) -> Result<Option<Map<String, Value>>, String> {
        Ok(Some(self.settings.lock().unwrap_or_else(|e| e.into_inner()).clone()))
    }
    fn save(&self, settings: &Map<String, Value>) -> Result<(), String> {
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings.clone();
        (self.on_change)(&Value::Object(settings.clone()).to_string());
        Ok(())
    }
}

static STORE: std::sync::OnceLock<Box<dyn Store>> = std::sync::OnceLock::new();

/// Use `store` instead of `settings.json` for this process (once, before anything reads a setting); `false` if a
/// store was already in use.
pub fn install(store: Box<dyn Store>) -> bool {
    STORE.set(store).is_ok()
}

fn store() -> &'static dyn Store {
    STORE.get_or_init(|| Box::new(FileStore)).as_ref()
}

pub fn read() -> Value {
    store().load().ok().flatten().map_or(json!({}), Value::Object)
}

pub fn value(cache_key: &str) -> Value {
    read().get(cache_key).cloned().unwrap_or(Value::Null)
}

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Set a value; `Err` with reason if it could not be written.
pub fn set_checked(cache_key: &str, w: Value) -> Result<(), String> {
    let _lock = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let store = store();
    let mut o = match store.load() {
        Ok(o) => o.unwrap_or_default(),
        Err(reason) => {
            // lose nothing: put the unreadable store aside, then start fresh
            store.set_aside().map_err(|e| format!("{reason}; Sicherung: {e}"))?;
            Map::new()
        }
    };
    o.insert(cache_key.to_string(), w);
    store.save(&o)
}

/// Like [`set_checked`]; an error is only logged (settings are never more important than the program).
pub fn set(cache_key: &str, w: Value) {
    if let Err(e) = set_checked(cache_key, w) {
        eprintln!("setting {cache_key} not saved: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_settings_file_is_unreadable_not_replaced() {
        let d = std::env::temp_dir().join(format!("graineo-einst-big-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("settings.json");
        std::fs::File::create(&p).unwrap().set_len(MAX_SETTINGS_BYTES + 1).unwrap();
        assert!(read_strict(&p).is_err());
        assert_eq!(std::fs::metadata(&p).unwrap().len(), MAX_SETTINGS_BYTES + 1);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn strict_read_distinguishes_missing_and_broken() {
        let d = std::env::temp_dir().join(format!("graineo-einst-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("settings.json");
        assert_eq!(read_strict(&p), Ok(None));
        for text in ["[]", "false", "42", "\"x\"", "null", "{kaputt"] {
            std::fs::write(&p, text).unwrap();
            assert!(read_strict(&p).is_err(), "{text}");
        }
        std::fs::write(&p, r#"{"a":1}"#).unwrap();
        assert_eq!(read_strict(&p).unwrap().unwrap().get("a"), Some(&json!(1)));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn memory_store_seeds_and_hands_back_every_change() {
        let seen = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let store = MemoryStore::new(Some(r#"{"a":1}"#), move |t| s2.lock().unwrap().push(t.to_string()));
        assert_eq!(store.load().unwrap().unwrap().get("a"), Some(&json!(1)));
        let mut m = store.load().unwrap().unwrap();
        m.insert("b".into(), json!("x"));
        store.save(&m).unwrap();
        assert_eq!(store.load().unwrap().unwrap().get("b"), Some(&json!("x")));
        let last: Value = serde_json::from_str(seen.lock().unwrap().last().unwrap()).unwrap();
        assert_eq!(last, json!({"a": 1, "b": "x"}));
        for broken in [None, Some("[]"), Some("{kaputt")] {
            assert_eq!(MemoryStore::new(broken, |_| {}).load().unwrap(), Some(Map::new()));
        }
    }
}
