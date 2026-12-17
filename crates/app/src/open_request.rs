//! A folder or photo handed over by a second start (or "Open with"): what the path is (folder, file, gone) is found
//! out in a background thread, so a hanging network drive does not freeze the window; the window takes the answer in a
//! later frame ([`take`]).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use eframe::egui;

/// What a handed-over path turned out to be.
#[derive(Debug, PartialEq, Eq)]
pub enum Opened {
    Folder(PathBuf),
    /// A single folder dropped onto the window, which asks how to open it.
    DroppedFolder(PathBuf),
    /// A single non-folder drop remains an import candidate.
    DroppedFile(PathBuf),
    /// the photo and its folder
    Photo(PathBuf, PathBuf),
    /// not there (or not reachable)
    Missing(PathBuf),
}

static READY: Mutex<Vec<Opened>> = Mutex::new(Vec::new());

/// What `p` is (file system access: only off the UI thread).
pub fn classify(p: &Path) -> Opened {
    crate::test_delay::io(p);
    if p.is_dir() {
        return Opened::Folder(p.to_path_buf());
    }
    match p.parent().filter(|_| p.is_file()) {
        Some(dir) => Opened::Photo(dir.to_path_buf(), p.to_path_buf()),
        None => Opened::Missing(p.to_path_buf()),
    }
}

/// Find out in the background what `p` is; the window is woken when the answer is there.
pub fn start(p: PathBuf, ctx: &egui::Context) {
    let ctx = ctx.clone();
    let _ = sysdirs::thread::Builder::new().name("open-request".into()).spawn(move || {
        let o = classify(&p);
        READY.lock().unwrap_or_else(|e| e.into_inner()).push(o);
        ctx.request_repaint();
    });
}

/// Classify a single drop without touching a possibly disconnected drive on the UI thread.
pub fn start_drop(p: PathBuf, ctx: &egui::Context) {
    let ctx = ctx.clone();
    let _ = sysdirs::thread::Builder::new().name("open-drop".into()).spawn(move || {
        let o = if p.is_dir() { Opened::DroppedFolder(p) } else { Opened::DroppedFile(p) };
        READY.lock().unwrap_or_else(|e| e.into_inner()).push(o);
        ctx.request_repaint();
    });
}

/// An answer known without asking the file system (the browser page chose a folder).
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub fn push(o: Opened) {
    READY.lock().unwrap_or_else(|e| e.into_inner()).push(o);
}

/// Answers that came in since the last frame.
pub fn take() -> Vec<Opened> {
    std::mem::take(&mut *READY.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
use sysdirs::clock::Instant;

    #[test]
    fn classifies_in_the_background() {
        // the answers wait in one list for the whole process: an app test running meanwhile would take this answer
        // and open the photo (its view jumps to the library, this test gets nothing)
        let _app_lock = crate::ui_test::app_lock();
        let d = sysdirs::temp_dir().join(format!("{}open-{}", crate::test_delay::SLOW_MARK, sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&d).unwrap();
        let f = d.join("a.jpg");
        sysdirs::vfs::write(&f, b"x").unwrap();
        assert_eq!(classify(&d), Opened::Folder(d.clone()));
        assert_eq!(classify(&f), Opened::Photo(d.clone(), f.clone()));
        assert_eq!(classify(&d.join("nope.jpg")), Opened::Missing(d.join("nope.jpg")));
        let ctx = egui::Context::default();
        let t = Instant::now();
        start(f.clone(), &ctx);
        assert!(t.elapsed() < Duration::from_millis(100), "the window waited for the drive");
        let mut got = Vec::new();
        while got.is_empty() && t.elapsed() < Duration::from_secs(10) {
            got.extend(take().into_iter().filter(|o| matches!(o, Opened::Photo(_, p) if p == &f)));
            sysdirs::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(got, vec![Opened::Photo(d.clone(), f)]);
        let _ = sysdirs::vfs::remove_dir_all(&d);
    }
}
