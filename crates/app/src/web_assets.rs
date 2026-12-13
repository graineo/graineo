//! Files the browser build loads only when they are needed instead of carrying them in the interface package: the
//! dictionaries of Japanese, French and Spanish and the Japanese font (together about 5 MB, 1.8 MB compressed).
//! German and English stay built in.
//!
//! The page serves them next to the packages (`crates/web-app/scripts/pack.py`: `assets-<hash>/<name>`). [`get`]
//! asks once (`asset:<name>` to the page, `web_runner::ask_page`); the interface worker fetches the file and hands it
//! to [`delivered`] (`web_runner::asset`). Until then the caller goes on without it (English texts, no Japanese
//! glyphs); a file the page could not fetch arrives empty and counts as missing for good.
//!
//! Only the browser build (`wasm32-unknown-unknown`) has this module.

use std::collections::HashMap;
use std::sync::Mutex;

/// The Japanese font (IBM Plex Sans JP Regular, SIL OFL).
pub const JAPANESE_FONT: &str = "fonts/IBMPlexSansJP-Regular.ttf";

/// name → `None` while asked, `Some(bytes)` once there (kept for the whole session)
static FILES: Mutex<Option<HashMap<String, Option<&'static [u8]>>>> = Mutex::new(None);

/// The file `name` if it is there; otherwise asks the page for it (once) and answers `None`.
pub fn get(name: &str) -> Option<&'static [u8]> {
    let mut g = FILES.lock().unwrap_or_else(|e| e.into_inner());
    let files = g.get_or_insert_with(HashMap::new);
    match files.get(name) {
        Some(v) => v.filter(|b| !b.is_empty()),
        None => {
            files.insert(name.to_string(), None);
            crate::web_runner::ask_page(&format!("asset:{name}"));
            None
        }
    }
}

/// The file `name` if it is there, without asking for it.
pub fn loaded(name: &str) -> Option<&'static [u8]> {
    let g = FILES.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().and_then(|f| f.get(name).copied().flatten()).filter(|b| !b.is_empty())
}

/// The page delivered `name` (empty: it could not be fetched).
pub fn delivered(name: &str, bytes: Vec<u8>) {
    let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice());
    let mut g = FILES.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashMap::new).insert(name.to_string(), Some(bytes));
}

/// The dictionary German → `code` (`ja`, `fr`, `es`; `locales/<code>-ui.tsv`); `ask`: ask for it when missing
/// (Japanese then also asks for its font).
pub fn dictionary(code: &str, ask: bool) -> Option<&'static str> {
    let name = format!("locales/{code}-ui.tsv");
    if !ask {
        return loaded(&name).and_then(|b| std::str::from_utf8(b).ok());
    }
    if code == "ja" {
        let _ = get(JAPANESE_FONT);
    }
    get(&name).and_then(|b| std::str::from_utf8(b).ok())
}
