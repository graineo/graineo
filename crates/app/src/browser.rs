//! The app's side of the browser page (web version): requests that only the page can carry out (its I/O worker keeps
//! files in the browser's storage, asks for write access to a chosen folder, offers downloads) and what the page
//! reports back. Compiled everywhere so callers need no `cfg`; on the desktop [`ACTIVE`] is `false`, nothing is ever
//! queued and nothing is reported.
//!
//! What the interface keeps between visits (`crates/web-app/demo/io-worker.js`, section "storage"):
//! - the settings (`library::settings::MemoryStore`, seeded at start from the stored JSON),
//! - the XMP sidecars of photos in chosen folders (written like on the desktop through `library::xmp`; in the browser
//!   they live in `sysdirs::vfs::memory` and every change goes to the page), kept by the folder's name, and – with
//!   "XMP neben die Fotos schreiben" (Chrome/Edge, write access granted) – also written into the folder itself.

pub mod film_fetch;

use std::sync::Mutex;

use serde_json::{json, Value};

/// Is this the browser build (the interface module in the page's worker)?
pub const ACTIVE: bool = cfg!(all(target_arch = "wasm32", target_os = "unknown"));

/// The reason wherever a desktop function is greyed or refused in the browser (tooltip, status line).
pub const UNAVAILABLE: &str = "Im Browser nicht verfügbar";

/// Menu commands of the desktop that have no counterpart in the browser: they need the library catalogue, the
/// system (Finder, trash, quitting, updates, logs), a printer, the darkroom (no film simulation in the browser) or the
/// import from cards and Lightroom. In the browser
/// they are greyed with [`UNAVAILABLE`] in the menu and refused with it in the status line (keys too).
pub fn desktop_only(cmd: crate::menu::Cmd) -> bool {
    use crate::menu::Cmd::*;
    ACTIVE
        && matches!(
            cmd,
            Quit | Import
                | Lightroom
                | CaptureOne
                | Print
                | ContactPrint
                | Darkroom
                | ShowInFinder
                | ShowInLibrary
                | TrashSelected
                | DeleteRejected
                | RemoveFromCollection
                | NewCollection
                | NewSmartCollection
                | NewCollectionSet
                | ManageImports
                | ArrangeKeywords
                | RereadMetadata
                | MergeHdr
                | MergeFocus
                | StackReview
                | StackGroup
                | StackDissolve
                | StackCover
                | StackToggleAll
                | StackAcceptAll
                | CheckUpdates
                | ShowLogs
                | PerfReport
                | ReportBug
                | SecondWindow
                | SecondWindowHold
        )
}

/// Commands that mean nothing in the browser at all – the library catalogue (import, Lightroom, collections, keywords,
/// stacks, the library folder) and the system around a desktop program (quitting, updates, logs, the performance
/// report, the bug report – its buttons open a web page and the clipboard, which the browser's interface worker cannot
/// do yet –, the Finder, the trash): not in its menus. The other [`desktop_only`] commands are photo functions of the
/// desktop app (printing, HDR): shown greyed, so the browser says where they are.
pub fn hidden(cmd: crate::menu::Cmd) -> bool {
    use crate::menu::Cmd::*;
    desktop_only(cmd)
        && matches!(
            cmd,
            Quit | Import
                | Lightroom
                | CaptureOne
                | Darkroom
                | ShowInFinder
                | ShowInLibrary
                | TrashSelected
                | DeleteRejected
                | RemoveFromCollection
                | NewCollection
                | NewSmartCollection
                | NewCollectionSet
                | ManageImports
                | ArrangeKeywords
                | RereadMetadata
                | StackReview
                | StackGroup
                | StackDissolve
                | StackCover
                | StackToggleAll
                | StackAcceptAll
                | CheckUpdates
                | ShowLogs
                | PerfReport
                | ReportBug
                | SecondWindow
                | SecondWindowHold
        )
}

/// Entries of the photo context menu (library grid, filmstrip) without a counterpart in the browser, as
/// [`desktop_only`]: printing, the Finder, the trash, HDR merging and the library-only commands.
pub fn desktop_only_entry(m: crate::library_ui::Menu) -> bool {
    use crate::library_ui::Menu::*;
    ACTIVE && matches!(m, Print | Finder | Delete | MergeHdr | MergeFocus | MergeHdrAll | RemoveFromLibrary | RemoveFromCollection)
}

/// Entries of the photo context menu left out in the browser: those that need the library (the quick collection,
/// virtual copies, similar photos, capture time, renaming, moving …) and the file system (Finder, trash). HDR merging
/// and printing stay, greyed ([`desktop_only_entry`]).
pub fn hidden_entry(m: crate::library_ui::Menu) -> bool {
    use crate::library_ui::Menu::*;
    ACTIVE && ((m.needs_library() && !matches!(m, MergeHdr | MergeFocus | MergeHdrAll)) || matches!(m, Finder | Delete))
}

/// The status text when a desktop function is asked for in the browser (`None`: it may go ahead).
pub fn refusal(cmd: crate::menu::Cmd) -> Option<String> {
    desktop_only(cmd).then(|| crate::tr(UNAVAILABLE).to_string())
}

/// Requests to the page, sent with the next frame (`web_runner::frame`).
static TO_PAGE: Mutex<Vec<Value>> = Mutex::new(Vec::new());
/// What the page reported, for the status line ([`take_notice`]).
static NOTICE: Mutex<Option<String>> = Mutex::new(None);
/// "XMP neben die Fotos schreiben" (settings key `browserSidecarsInFolder`, default off like `writeSidecars`).
const KEY_IN_FOLDER: &str = "browserSidecarsInFolder";

fn page(op: Value) {
    if ACTIVE {
        TO_PAGE.lock().unwrap_or_else(|e| e.into_inner()).push(op);
    }
}

/// The requests queued since the last call (the runner hands them to the page).
pub fn take_requests() -> Vec<Value> {
    std::mem::take(&mut *TO_PAGE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The privacy notice of the site on the same host (`crates/web-app/deploy`: the site lives under `/`, this app under
/// `/app/`), linked from the start screen and About. One notice for site and app; an absolute path, so it does not
/// depend on the app's own path.
pub fn privacy_page() -> &'static str {
    "/datenschutz"
}
/// Where the source code of this build is (GPL-3.0, section 6: the page delivers the program as WebAssembly).
pub const SOURCE_URL: &str = "https://github.com/graineo/graineo";

/// Token the page resolves to the source address of the delivered package (`manifest.source.url`, tag of this build).
pub const SOURCE_THIS_BUILD: &str = "source:";

/// Source code of this very version: in the browser the page resolves the package's own address, on the desktop it is
/// the tag of the version in the public repository.
pub fn source_this_build() -> String {
    if ACTIVE {
        SOURCE_THIS_BUILD.to_string()
    } else {
        format!("{SOURCE_URL}/tree/v{}", env!("CARGO_PKG_VERSION"))
    }
}

/// The licence texts: in the browser the list that ships with the package (relative to the page), on the desktop the
/// licence file of the repository at the tag of this version.
pub fn license_texts() -> String {
    if ACTIVE {
        "pkg/licenses/THIRD_PARTY.md".to_string()
    } else {
        format!("{SOURCE_URL}/blob/v{}/LICENSE", env!("CARGO_PKG_VERSION"))
    }
}

/// Open an address from the About window: a tab of the browser page, or the system browser on the desktop.
pub fn open_external(url: &str) {
    if ACTIVE {
        open_link(url);
    } else {
        crate::system::open(url);
    }
}

/// Open an address in a new tab of the browser (the interface runs in a worker and cannot open one itself); a relative
/// address is resolved against the page. The page opens only `http(s)` addresses.
pub fn open_link(url: &str) {
    page(json!({ "openUrl": url }));
}

/// Keep the settings (whole JSON object) in the browser's storage.
pub fn persist_settings(json: &str) {
    page(json!({ "persist": { "settings": json } }));
}

/// Folders of the data folder whose files are kept in the browser between visits (`<data>/<folder>/<name>.json`); the
/// page stores them under the same relative path and hands them back at the next start ([`kept_data_files`]).
pub const KEPT_DATA: [&str; 2] = [crate::export_templates::FOLDER, library::metadata_template::FOLDER];

/// The path of `path` relative to the data folder when it is a file kept between visits ([`KEPT_DATA`]).
fn kept_data_rel(data: &std::path::Path, path: &std::path::Path) -> Option<String> {
    let rel = path.strip_prefix(data).ok()?;
    let mut parts = rel.components().map(|c| c.as_os_str().to_str());
    let (Some(Some(folder)), Some(Some(name)), None) = (parts.next(), parts.next(), parts.next()) else { return None };
    (KEPT_DATA.contains(&folder) && name.ends_with(".json") && !name.starts_with('.')).then(|| format!("{folder}/{name}"))
}

/// The files of the data folder kept from earlier visits (relative path, text; from the page's storage), put back into
/// the interface's memory at the start (browser module only).
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn kept_data_files(files: Vec<(String, String)>) {
    let data = library::data_dir();
    for (rel, text) in files {
        let path = data.join(&rel);
        if kept_data_rel(&data, &path).as_deref() == Some(rel.as_str()) {
            sysdirs::vfs::memory::preload(path, text.into_bytes());
        }
    }
}

/// Keep a file the interface wrote (`None`: removed). Kept are the sidecars of chosen folders
/// (`/web/<id>/<folder>/<rel>/NAME.xmp`) and the files of [`KEPT_DATA`] (export and metadata templates); everything else the
/// interface writes lives for this visit only.
pub fn persist_file(path: &std::path::Path, bytes: Option<&[u8]>) {
    if let Some(rel) = kept_data_rel(&library::data_dir(), path) {
        match bytes {
            Some(b) => page(json!({ "persist": { "data": rel, "text": String::from_utf8_lossy(b) } })),
            None => page(json!({ "persist": { "data": rel, "remove": true } })),
        }
        return;
    }
    let Some(p) = path.to_str().filter(|p| p.starts_with("/web/") && p.to_ascii_lowercase().ends_with(".xmp")) else { return };
    if bytes.is_some() {
        ask_persistence();
    }
    match bytes {
        Some(b) => page(json!({ "persist": { "path": p, "text": String::from_utf8_lossy(b) } })),
        None => page(json!({ "persist": { "path": p, "remove": true } })),
    }
}

/// Was the browser asked to keep its storage ([`ask_persistence`])?
static PERSIST_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What the browser says about keeping its storage: 0 = not known yet, 1 = kept (persistent), 2 = may be cleared.
static PERSISTENT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// At the first edit kept in the browser: ask it once per visit to keep its storage (`navigator.storage.persist()`;
/// Chrome and Edge decide by themselves, Firefox asks with a dialog), with one line in the status bar saying why.
/// Without it the browser may clear the kept edits when disk space runs low. The answer comes back as a storage report
/// (`{"persisted": bool, "asked": true}`, [`report`]).
fn ask_persistence() {
    use std::sync::atomic::Ordering;
    if PERSISTENT.load(Ordering::Relaxed) == 1 || PERSIST_ASKED.swap(true, Ordering::Relaxed) {
        return;
    }
    page(json!({ "persistStorage": true }));
    *NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(crate::tr("Bearbeitungen werden im Browser gesichert – der Browser wird gebeten, sie dauerhaft zu behalten").to_string());
}

/// Does the browser keep its storage for good (`Some(true)`), may it clear it (`Some(false)`), or is it not known yet?
pub fn persistent() -> Option<bool> {
    match PERSISTENT.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Is "XMP neben die Fotos schreiben" on?
pub fn sidecars_in_folder() -> bool {
    library::settings::value(KEY_IN_FOLDER).as_bool().unwrap_or(false)
}

/// Switch "XMP neben die Fotos schreiben": the page asks the browser for write access to the chosen folder (the
/// click that switched it is the user gesture the browser wants) and from then on writes every sidecar there too.
pub fn set_sidecars_in_folder(on: bool) {
    library::settings::set(KEY_IN_FOLDER, Value::Bool(on));
    page(json!({ "sidecars": on }));
}

/// Tell the page the state of the switch (at start: the folder dialog asks for write access when it is on).
pub fn announce_sidecars_in_folder() {
    page(json!({ "sidecars": sidecars_in_folder() }));
}

/// Download the browser's copies of the sidecars of `folder` as one ZIP (browsers without write access to folders).
pub fn download_sidecars(folder: &str) {
    page(json!({ "zipSidecars": folder }));
}

/// "Sicherung wiederherstellen …": the page asks for the backup ZIP of [`download_sidecars`] (or .xmp files), puts it
/// into the browser's copies of the sidecars of `folder` and reads the folder again (`io-worker.js`, `restoreBackup`).
pub fn restore_backup(folder: &str) {
    page(json!({ "restoreBackup": folder }));
}

/// Remove everything kept in the browser (settings, sidecar copies; never anything in a chosen folder); the page
/// reloads afterwards.
pub fn clear_data() {
    page(json!({ "clearData": true }));
}

static ASK_CLEAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Menu "Im Browser gespeicherte Daten löschen …": ask first ([`clear_dialog`]).
pub fn ask_clear() {
    ASK_CLEAR.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The question before [`clear_data`] (drawn every frame; nothing while not asked).
pub fn clear_dialog(ctx: &eframe::egui::Context) {
    use std::sync::atomic::Ordering;
    if !ASK_CLEAR.load(Ordering::Relaxed) {
        return;
    }
    let answer = crate::dialog::show(
        ctx,
        "browser-clear",
        "Im Browser gespeicherte Daten löschen?",
        crate::dialog::WIDTH,
        |ui| {
            ui.label(crate::tr("Einstellungen und alle im Browser gesicherten Bearbeitungen und Bewertungen werden gelöscht. XMP-Dateien in deinen Ordnern bleiben unverändert. Danach lädt die Seite neu."));
        },
        crate::dialog::Buttons::destructive(crate::tr("Löschen"), true),
    );
    match answer {
        crate::dialog::Answer::Primary => {
            ASK_CLEAR.store(false, Ordering::Relaxed);
            clear_data();
        }
        crate::dialog::Answer::Cancel => ASK_CLEAR.store(false, Ordering::Relaxed),
        crate::dialog::Answer::Open => {}
    }
}

/// State of the film data in the browser: 0 = not asked, 1 = loading, 2 = there, 3 = none came.
static FILM_DATA: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Longest wait for the film catalogue before the film lists report it as missing.
const FILM_PATIENCE_S: u64 = 60;
static FILM_SINCE: Mutex<Option<sysdirs::clock::Instant>> = Mutex::new(None);

/// The film catalogue was asked from the computing core (the first film list shown).
pub fn film_data_requested() {
    FILM_DATA.store(1, std::sync::atomic::Ordering::Relaxed);
    *FILM_SINCE.lock().unwrap_or_else(|e| e.into_inner()) = Some(sysdirs::clock::Instant::now());
}

/// The catalogue arrived with `n` films and papers.
pub fn film_data_arrived(n: usize) {
    FILM_DATA.store(if n > 0 { 2 } else { 3 }, std::sync::atomic::Ordering::Relaxed);
    if let Some(t) = FILM_SINCE.lock().unwrap_or_else(|e| e.into_inner()).take() {
        engine::log(&format!("film catalogue: {n} entries after {} ms", t.elapsed().as_millis()));
    }
}

/// What a film list shows instead of the films while there are none (`None`: not the browser, or the data are there):
/// loading (with the seconds so far) or missing.
pub fn film_data_note() -> Option<String> {
    if !ACTIVE {
        return None;
    }
    match FILM_DATA.load(std::sync::atomic::Ordering::Relaxed) {
        1 => {
            let s = FILM_SINCE.lock().unwrap_or_else(|e| e.into_inner()).map_or(0, |t| t.elapsed().as_secs());
            // a thread of the core that stopped cannot answer (no unwinding in WebAssembly): after a minute, say so
            if s >= FILM_PATIENCE_S {
                return Some(crate::tr("Filmdaten konnten nicht geladen werden – Seite neu laden").to_string());
            }
            Some(crate::trf!("Filmdaten werden geladen … {s} s", s = s))
        }
        3 => Some(crate::tr("Filmdaten konnten nicht geladen werden – Seite neu laden").to_string()),
        _ => None,
    }
}

/// A report of the page's storage (`{"error": {what, name, msg}}` or `{"writable": folder}`), shown in the status line.
pub fn report(json: &str) {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return };
    let text = if let Some(e) = v.get("error") {
        let name = e.get("name").and_then(Value::as_str).unwrap_or("");
        let what = e.get("what").and_then(Value::as_str).unwrap_or("");
        engine::log(&format!("browser storage: {what} {name} {}", e.get("msg").and_then(Value::as_str).unwrap_or("")));
        match (what, name) {
            (_, "QuotaExceededError") => crate::tr("Browser-Speicher voll – Bearbeitungen werden nicht mehr gesichert").to_string(),
            ("folder", _) => crate::tr("XMP konnte nicht in den Ordner geschrieben werden – im Browser gesichert").to_string(),
            ("restore", _) => crate::tr("Sicherung konnte nicht gelesen werden").to_string(),
            (_, "SecurityError" | "InvalidStateError" | "NotAllowedError") => crate::tr("Browser-Speicher gesperrt (privates Fenster oder Einstellungen des Browsers) – Bearbeitungen gelten nur bis zum Neuladen").to_string(),
            _ => crate::tr("Speichern im Browser fehlgeschlagen").to_string(),
        }
    } else if let Some(kept) = v.get("persisted").and_then(Value::as_bool) {
        PERSISTENT.store(if kept { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
        // only the answer to the question says something; the state at start is for the folder menu
        if v.get("asked").and_then(Value::as_bool) != Some(true) {
            return;
        }
        if kept {
            crate::tr("Der Browser behält die Bearbeitungen dauerhaft").to_string()
        } else {
            crate::tr("Der Browser kann die Bearbeitungen bei Platzmangel löschen – „Sicherung herunterladen“ im Ordnermenü sichert sie").to_string()
        }
    } else if let Some(n) = v.get("restored").and_then(Value::as_u64) {
        crate::trf!("Sicherung wiederhergestellt: {n} XMP-Dateien", n = n)
    } else if let Some(f) = v.get("writable").and_then(Value::as_str) {
        crate::trf!("XMP werden jetzt auch in „{f}“ geschrieben", f = f)
    } else {
        return;
    };
    *NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
}

/// The last report of the page, once.
pub fn take_notice() -> Option<String> {
    NOTICE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On the desktop no menu command is refused.
    #[test]
    fn desktop_refuses_nothing() {
        assert!(refusal(crate::menu::Cmd::Print).is_none() && refusal(crate::menu::Cmd::Quit).is_none());
    }

    /// On the desktop nothing is ever queued for a page.
    #[test]
    fn desktop_queues_nothing() {
        assert!(!ACTIVE);
        persist_file(std::path::Path::new("/web/1/A/x.xmp"), Some(b"x"));
        persist_settings("{}");
        download_sidecars("A");
        restore_backup("A");
        assert!(take_requests().is_empty());
    }
}

/// The listing of every folder of a chosen folder (the folder itself, its subfolders) from the relative paths of its
/// photos: each folder holds its photos and the subfolders on the way to the others.
pub fn folder_listings(root: &std::path::Path, files: Vec<String>) -> std::collections::BTreeMap<std::path::PathBuf, Vec<(String, bool)>> {
    let mut out: std::collections::BTreeMap<std::path::PathBuf, Vec<(String, bool)>> = std::collections::BTreeMap::new();
    out.insert(root.to_path_buf(), Vec::new());
    for rel in files {
        let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty() && *p != "." && *p != "..").collect();
        let Some((name, dirs)) = parts.split_last() else { continue };
        let mut dir = root.to_path_buf();
        for d in dirs {
            let entries = out.entry(dir.clone()).or_default();
            if !entries.iter().any(|(n, is_dir)| *is_dir && n == d) {
                entries.push((d.to_string(), true));
            }
            dir.push(d);
        }
        out.entry(dir).or_default().push((name.to_string(), false));
    }
    out
}

#[cfg(test)]
mod folder_listing_tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn subfolders_are_listed_per_folder() {
        let root = Path::new("/web/1/Fotos");
        let l = super::folder_listings(root, ["a.jpg", "Tag 1/a.jpg", "Tag 1/Abend/c.raf", "Tag 2/a.jpg"].map(String::from).to_vec());
        assert_eq!(l[root], vec![("a.jpg".into(), false), ("Tag 1".into(), true), ("Tag 2".into(), true)]);
        assert_eq!(l[&PathBuf::from("/web/1/Fotos/Tag 1")], vec![("a.jpg".into(), false), ("Abend".into(), true)]);
        assert_eq!(l[&PathBuf::from("/web/1/Fotos/Tag 1/Abend")], vec![("c.raf".into(), false)]);
        assert_eq!(l.len(), 4);
    }
}

#[cfg(test)]
mod kept_data_tests {
    use std::path::Path;

    #[test]
    fn only_export_templates_are_kept() {
        let d = Path::new("/data");
        assert_eq!(super::kept_data_rel(d, Path::new("/data/export-templates/web.json")).as_deref(), Some("export-templates/web.json"));
        assert_eq!(super::kept_data_rel(d, Path::new("/data/export-templates/.web.json.part")), None);
        assert_eq!(super::kept_data_rel(d, Path::new("/data/export-templates/a/b.json")), None);
        assert_eq!(super::kept_data_rel(d, Path::new("/data/library.sqlite")), None);
        assert_eq!(super::kept_data_rel(d, Path::new("/elsewhere/export-templates/web.json")), None);
    }
}
