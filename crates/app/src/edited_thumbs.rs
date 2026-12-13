//! Grid previews of edited photos that were never opened.
//!
//! A photo edited without opening it (Lightroom edits taken over, a preset or "Auto" for a selection from an older
//! version, edits read from sidecars) has its settings in the library, but the grid showed the camera JPEG (or the
//! plain decoded file) until the photo was opened once. This job develops the small level of such photos in the
//! background and stores it as their developed grid preview (`preview::write_developed`), which the grid takes before
//! the camera JPEG.
//!
//! Quiet: one thread at QoS background, only while the user is idle (waits between photos and steps), visible photos
//! first. A photo whose settings change while it is developed is dropped (the edit renders its own preview); one that
//! fails is not tried again until the next start. Later edits renew the developed preview through the usual paths.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use library::preview;

static STARTED: AtomicBool = AtomicBool::new(false);
/// Files the thread wants jobs for (asked of the library in the UI thread, see [`tick`]).
static WANTED: Mutex<Option<HashSet<i64>>> = Mutex::new(None);
/// Jobs handed over by the UI thread, visible photos first.
static JOBS: Mutex<Option<(std::sync::Arc<preview::Cache>, Vec<preview::Job>)>> = Mutex::new(None);
/// Files on screen right now (updated about once a second).
static ON_SCREEN: Mutex<Vec<i64>> = Mutex::new(Vec::new());
static LAST_SCREEN: Mutex<Option<Instant>> = Mutex::new(None);

/// How often the library is asked again for edited photos without a developed grid preview.
const RESCAN: Duration = Duration::from_secs(60);

/// Every frame from the app: starts the thread once and answers its requests for jobs.
pub fn tick(lib: &crate::library_ui::LibraryView) {
    // edited photos come from the catalogue: without it (browser) nothing to watch
    if cfg!(test) || !library::db::CATALOG || std::env::var_os("GRAINEO_EDITED_THUMBS").is_some_and(|v| v == "0") {
        return;
    }
    {
        let mut last = LAST_SCREEN.lock().unwrap();
        if last.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            *last = Some(Instant::now());
            *ON_SCREEN.lock().unwrap() = lib.on_screen_files();
        }
    }
    if !STARTED.swap(true, Ordering::Relaxed) {
        sysdirs::thread::Builder::new()
            .name("edited-thumbs".into())
            .spawn(|| {
                pools::platform::background_priority();
                run();
            })
            .ok();
    }
    let wanted = WANTED.lock().unwrap().take();
    if let Some(files) = wanted {
        match lib.preview_check_jobs(&files) {
            Some(j) => *JOBS.lock().unwrap() = Some(j),
            // library not read yet: ask again next frame
            None => *WANTED.lock().unwrap() = Some(files),
        }
    }
}

/// Edited photos (originals) of the library: own settings or Lightroom edits.
fn edited_files() -> Vec<(i64, Option<i64>)> {
    let Ok(db) = library::db::Db::standard() else { return Vec::new() };
    let Ok(mut st) = db.conn.prepare(
        "SELECT file, settings_time FROM develop_state WHERE copy = '' AND ((settings IS NOT NULL AND settings <> '') OR (lr_edited = 1 AND lr_develop IS NOT NULL))",
    ) else {
        return Vec::new();
    };
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default()
}

fn settings_time(file: i64) -> Option<Option<i64>> {
    let db = library::db::Db::standard().ok()?;
    db.conn.query_row("SELECT settings_time FROM develop_state WHERE file = ?1 AND copy = ''", [file], |r| r.get(0)).ok()
}

fn wait_until_idle() {
    while !pools::foreground::idle() {
        sysdirs::thread::sleep(Duration::from_millis(500));
    }
}

fn run() {
    let mut failed: HashSet<i64> = HashSet::new();
    loop {
        wait_until_idle();
        let small = preview::small();
        let edited: Vec<(i64, Option<i64>)> = edited_files().into_iter().filter(|(f, _)| !failed.contains(f) && !preview::has_developed(*f, small)).collect();
        if !edited.is_empty() {
            *WANTED.lock().unwrap() = Some(edited.iter().map(|e| e.0).collect());
            // the UI thread answers within a frame (or once the library is read)
            let t = Instant::now();
            let got = loop {
                if let Some(j) = JOBS.lock().unwrap().take() {
                    break Some(j);
                }
                if t.elapsed() > Duration::from_secs(30) {
                    break None;
                }
                sysdirs::thread::sleep(Duration::from_millis(100));
            };
            if let Some((cache, mut jobs)) = got {
                let times: std::collections::HashMap<i64, Option<i64>> = edited.into_iter().collect();
                let mut n = 0;
                while !jobs.is_empty() {
                    wait_until_idle();
                    // visible photos first, else in the library's order
                    let screen = ON_SCREEN.lock().unwrap().clone();
                    let i = jobs.iter().position(|j| screen.contains(&j.file)).unwrap_or(0);
                    let job = jobs.remove(i);
                    if preview::has_developed(job.file, small) || !job.path.is_file() {
                        continue;
                    }
                    match crate::preview_repair::standard(&job.path, small) {
                        Ok(img) => {
                            // edited meanwhile, or rendered by the edit itself: drop ours
                            if settings_time(job.file) != times.get(&job.file).copied() || preview::has_developed(job.file, small) {
                                continue;
                            }
                            if preview::write_developed(job.file, small, &preview::downscale(img, small)) {
                                // the stored camera JPEG of that level would be taken first
                                cache.remove(job.key, small);
                                crate::sigma_refresh::push_finished(job.file);
                                n += 1;
                            }
                        }
                        Err(e) => {
                            engine::log(&format!("edited thumbnails {}: {e}", job.path.display()));
                            failed.insert(job.file);
                        }
                    }
                }
                if n > 0 {
                    engine::log(&format!("edited thumbnails: {n} developed"));
                }
            }
        }
        sysdirs::thread::sleep(RESCAN);
    }
}
