//! System file and folder dialogs without halting the UI.
//!
//! A blocking dialog in the middle of drawing halts the window's event loop. If you then
//! drag e.g. a photo from the Finder onto the dialog, events for our window arrive in the middle of
//! the still running draw and the program aborts. Therefore the dialog runs here on
//! a helper thread (macOS moves the window to the main thread itself), and the result
//! is picked up in the next frame: first `folder`/`file`/… on click, then `fetch` every frame.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use eframe::egui;
#[cfg(not(target_family = "wasm"))]
use rfd::FileDialog;
#[cfg(target_family = "wasm")]
use web::FileDialog;

/// Browser build: the description of a dialog (title, start folder, filters, file name) with the builder methods of
/// `rfd::FileDialog` the callers use. The browser's pickers need a user gesture on the main thread; phase 2 of the web
/// version sends this description to the JS shell and the answer comes back through the same `fetch` as here. Until
/// then every dialog ends without a choice (like "Abbrechen").
#[cfg(target_family = "wasm")]
mod web {
    use std::path::{Path, PathBuf};

    #[derive(Default)]
    #[allow(dead_code)] // read by the JS shell in phase 2
    pub struct FileDialog {
        title: Option<String>,
        directory: Option<PathBuf>,
        filters: Vec<(String, Vec<String>)>,
        file_name: Option<String>,
    }

    impl FileDialog {
        pub fn new() -> Self {
            Self::default()
        }
        pub fn set_title(mut self, title: impl Into<String>) -> Self {
            self.title = Some(title.into());
            self
        }
        pub fn set_directory<P: AsRef<Path>>(mut self, path: P) -> Self {
            self.directory = Some(path.as_ref().to_path_buf());
            self
        }
        pub fn add_filter(mut self, name: impl Into<String>, extensions: &[impl ToString]) -> Self {
            self.filters.push((name.into(), extensions.iter().map(|e| e.to_string()).collect()));
            self
        }
        pub fn set_file_name(mut self, name: impl Into<String>) -> Self {
            self.file_name = Some(name.into());
            self
        }
        pub fn pick_folder(self) -> Option<PathBuf> {
            None
        }
        pub fn pick_file(self) -> Option<PathBuf> {
            None
        }
        pub fn pick_files(self) -> Option<Vec<PathBuf>> {
            None
        }
        pub fn save_file(self) -> Option<PathBuf> {
            None
        }
    }
}

#[derive(Default)]
struct Store {
    running: HashSet<String>,
    done: HashMap<String, Vec<PathBuf>>,
    /// chosen write targets refused because they lie in a package of another program (see [`target_folder`])
    refused: Vec<(PathBuf, String)>,
}

fn storage() -> &'static Mutex<Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(Default::default)
}

#[derive(Clone, Copy)]
enum Kind {
    Folder,
    /// a folder the app writes into (export, move, import target …)
    TargetFolder,
    File,
    /// several files
    Files,
    Save,
}

fn start(ctx: &egui::Context, id: &str, kind: Kind, configure: impl FnOnce(FileDialog) -> FileDialog + Send + 'static) {
    {
        let mut s = storage().lock().unwrap();
        // only one dialog at a time per ID; an old result that was never picked up expires
        if !s.running.insert(id.to_string()) {
            // browser: the page's chooser may never have opened (Safari opens the file input only inside the click
            // itself) or was dismissed without a word: asking again lets the page offer its own button once more
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            if matches!(kind, Kind::Folder) {
                crate::web_runner::ask_page("pick");
            }
            return;
        }
        s.done.remove(id);
    }
    let (ctx, id) = (ctx.clone(), id.to_string());
    engine::log(&format!("file dialog {id}: opened"));
    // test hook (own data folder only): `GRAINEO_FILE_DIALOG_RESULT=<path>` answers the next dialog with this path
    // instead of showing the system dialog, so a window test runs the real path from the click to the result
    if let Some(p) = test_result() {
        let mut s = storage().lock().unwrap();
        s.running.remove(&id);
        s.done.insert(id, vec![p]);
        drop(s);
        ctx.request_repaint();
        return;
    }
    // browser: the page has the pickers (main thread); a chosen folder comes back through [`answer_folder`]
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let _ = configure;
        if matches!(kind, Kind::Folder) {
            crate::web_runner::ask_page("pick");
        } else if matches!(kind, Kind::TargetFolder) {
            // write targets (export …): the engine's download folder; the page offers every file closed there as a
            // download (`demo/io-worker.js`), the browser's own download handling is the folder choice
            let mut s = storage().lock().unwrap();
            s.running.remove(&id);
            s.done.insert(id, vec![PathBuf::from(DOWNLOADS)]);
            drop(s);
            ctx.request_repaint();
        } else {
            engine::log(&format!("file dialog {id}: not offered in the browser"));
            storage().lock().unwrap().running.remove(&id);
        }
    }
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    sysdirs::thread::Builder::new()
        .name("dateidialog".into())
        .spawn(move || {
            let d = configure(FileDialog::new());
            let choice: Vec<PathBuf> = match kind {
                Kind::Folder | Kind::TargetFolder => d.pick_folder().into_iter().collect(),
                Kind::File => d.pick_file().into_iter().collect(),
                Kind::Files => d.pick_files().unwrap_or_default(),
                Kind::Save => d.save_file().into_iter().collect(),
            };
            // write targets: never inside an Apple Photos library or another program's package
            let refused = matches!(kind, Kind::TargetFolder | Kind::Save).then(|| choice.iter().find_map(|p| library::write_target::check(p).err().map(|e| (p.clone(), e)))).flatten();
            engine::log(&format!("file dialog {id}: {}", if choice.is_empty() { "cancelled".to_string() } else { format!("chose {}", choice[0].display()) }));
            let mut s = storage().lock().unwrap();
            s.running.remove(&id);
            if let Some(r) = refused {
                s.refused.push(r);
            } else if !choice.is_empty() {
                s.done.insert(id, choice);
            }
            drop(s);
            ctx.request_repaint();
        })
        .expect("dialog thread");
}

/// Browser: the engine's folder whose files the page hands to the browser as downloads.
pub const DOWNLOADS: &str = "/downloads";

/// Window tests: the answer of the next dialog (like `GRAINEO_FILE_DIALOG_RESULT`, once).
#[cfg(test)]
pub static TEST_ANSWER: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The path of the test hook `GRAINEO_FILE_DIALOG_RESULT` (only with `GRAINEO_DATA_DIR`).
fn test_result() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(p) = TEST_ANSWER.lock().unwrap().take() {
        return Some(p);
    }
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    engine::env::var_os("GRAINEO_FILE_DIALOG_RESULT").map(PathBuf::from)
}

/// Choose a folder. `configure` sets title, start folder etc.
pub fn folder(ctx: &egui::Context, id: &str, configure: impl FnOnce(FileDialog) -> FileDialog + Send + 'static) {
    start(ctx, id, Kind::Folder, configure);
}

/// Choose a folder the app writes into (export, moving, import target …): a folder inside an Apple Photos library
/// or another program's package is refused – the dialog then gives no result and [`take_refused`] the reason.
pub fn target_folder(ctx: &egui::Context, id: &str, configure: impl FnOnce(FileDialog) -> FileDialog + Send + 'static) {
    start(ctx, id, Kind::TargetFolder, configure);
}

/// Choose a file to open.
pub fn file(ctx: &egui::Context, id: &str, configure: impl FnOnce(FileDialog) -> FileDialog + Send + 'static) {
    start(ctx, id, Kind::File, configure);
}

/// Choose several files to open.
pub fn files(ctx: &egui::Context, id: &str, configure: impl FnOnce(FileDialog) -> FileDialog + Send + 'static) {
    start(ctx, id, Kind::Files, configure);
}

/// Choose a save location (refused like [`target_folder`] inside a package).
pub fn save(ctx: &egui::Context, id: &str, configure: impl FnOnce(FileDialog) -> FileDialog + Send + 'static) {
    start(ctx, id, Kind::Save, configure);
}

/// Browser: the folder the page's picker chose answers the folder dialog that waits (`false`: none waits).
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn answer_folder(dir: PathBuf) -> bool {
    let mut s = storage().lock().unwrap();
    let Some(id) = s.running.iter().next().cloned() else { return false };
    s.running.remove(&id);
    s.done.insert(id, vec![dir]);
    true
}

/// Browser: the page's folder chooser was cancelled (dialog dismissed, or its own button panel closed); the waiting
/// folder dialogs end without a choice, like "Abbrechen" on the desktop.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn cancel_folder() {
    storage().lock().unwrap().running.clear();
}

/// Pick up the finished selection (once). `None`: still open or cancelled.
pub fn fetch(id: &str) -> Option<Vec<PathBuf>> {
    storage().lock().unwrap().done.remove(id)
}

/// Like [`fetch`], for dialogs with exactly one selection.
pub fn fetch_one(id: &str) -> Option<PathBuf> {
    fetch(id).and_then(|v| v.into_iter().next())
}

/// A refused write target (path, reason in German), once – shown by the window as a notice.
pub fn take_refused() -> Option<(PathBuf, String)> {
    let mut s = storage().lock().unwrap();
    (!s.refused.is_empty()).then(|| s.refused.remove(0))
}
