//! Film data fetched on demand in the browser: the page's I/O worker fetches a file of the spektrafilm data the first
//! time the computing core opens it (a film's profile, the shared spectral tables) and reports each fetch
//! (`crates/web-app/demo/io-worker.js`, `filmFetch`). This module keeps what the film lists show meanwhile: "loading"
//! while a fetch runs, or a failure with "try again". On the desktop nothing is ever reported and [`note`] is `None`.

use std::sync::Mutex;

use serde_json::Value;

/// What the film lists show about fetching film data.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// Fetches running: their total uncompressed size in bytes (as the manifest lists them)
    Loading { bytes: u64 },
    /// A fetch failed (offline, server error) after the worker's own retries
    Failed,
}

#[derive(Default)]
struct State {
    /// files being fetched (name, size)
    running: Vec<(String, u64)>,
    /// files whose fetch failed and were not fetched since
    failed: Vec<String>,
}

static STATE: Mutex<State> = Mutex::new(State { running: Vec::new(), failed: Vec::new() });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A report of the page (`{"state": "start"|"done"|"failed", "file": …, "size": …}`).
pub fn report(json: &str) {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return };
    let file = v.get("file").and_then(Value::as_str).unwrap_or("").to_string();
    let size = v.get("size").and_then(Value::as_u64).unwrap_or(0);
    let mut s = state();
    s.running.retain(|(f, _)| *f != file);
    match v.get("state").and_then(Value::as_str) {
        Some("start") => s.running.push((file, size)),
        Some("done") => s.failed.retain(|f| *f != file),
        Some("failed") => {
            if !s.failed.contains(&file) {
                s.failed.push(file);
            }
        }
        _ => {}
    }
}

/// What to show now: loading wins over an earlier failure (a retry is running).
pub fn note() -> Option<Note> {
    let s = state();
    if !s.running.is_empty() {
        return Some(Note::Loading { bytes: s.running.iter().map(|(_, n)| n).sum() });
    }
    (!s.failed.is_empty()).then_some(Note::Failed)
}

/// "Erneut versuchen": the page fetches the failed files again; choosing the look again then uses them.
pub fn retry() {
    super::page(serde_json::json!({ "filmRetry": true }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_then_failed_then_done() {
        report(r#"{"state":"start","file":"profiles/a.json","size":1000}"#);
        report(r#"{"state":"start","file":"luts/b.npy","size":2000}"#);
        assert_eq!(note(), Some(Note::Loading { bytes: 3000 }));
        report(r#"{"state":"done","file":"luts/b.npy","size":2000}"#);
        report(r#"{"state":"failed","file":"profiles/a.json","size":1000}"#);
        assert_eq!(note(), Some(Note::Failed));
        report(r#"{"state":"start","file":"profiles/a.json","size":1000}"#);
        assert_eq!(note(), Some(Note::Loading { bytes: 1000 }));
        report(r#"{"state":"done","file":"profiles/a.json","size":1000}"#);
        assert_eq!(note(), None);
    }
}
