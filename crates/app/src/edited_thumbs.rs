//! Grid previews of edited photos that were never opened.
//!
//! Originals and virtual copies alike: a copy has its own image ID, so its own small preview, developed with its own
//! settings (a copy taken over from Lightroom or made by a preset is not opened either). A copy whose original is on
//! another drive also gets its own offline copy (the large preview, so that it stays viewable while the drive is
//! away), developed in the same run; the small preview then comes from that development. The offline copy of an
//! original is made by the generator (`library::preview`) and renewed after an edit (`large_preview`).
//!
//! A photo edited without opening it (Lightroom edits taken over, a preset or "Auto" for a selection from an older
//! version, edits read from sidecars) has its settings in the library, but the grid showed the camera JPEG (or the
//! plain decoded file) until the photo was opened once. This job develops the small level of such photos in the
//! background and stores it as the small preview of the store by image ID (a development, see
//! `library::preview::store`), which the grid takes before the camera JPEG.
//!
//! Quiet: one thread at QoS background with the idle intent (its parallel parts run in the background pool), only
//! while the user is idle and the background work is not paused (`library::upkeep`), visible photos first.
//! Photos off screen are throttled ([`OFF_SCREEN_GAP`]: after tidying up the previews this is no run of hours at full
//! speed) and wait entirely in quiet mode (battery, low power). A photo whose settings change while it is developed is dropped (the edit renders its own preview); one that
//! fails is not tried again until the next start. Later edits renew the developed preview through the usual paths.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use library::preview;
use library::store::{edited_images, settings_time, Edited};
use library::preview::store::{Kind, Look, Mark, Space, Written};

static STARTED: AtomicBool = AtomicBool::new(false);
/// Images the thread wants jobs for (asked of the library in the UI thread, see [`tick`]).
static WANTED: Mutex<Option<HashSet<i64>>> = Mutex::new(None);
/// Jobs handed over by the UI thread, visible photos first.
static JOBS: Mutex<Option<(std::sync::Arc<preview::Cache>, Vec<preview::Job>)>> = Mutex::new(None);
/// Images on screen right now (updated about once a second).
static ON_SCREEN: Mutex<Vec<i64>> = Mutex::new(Vec::new());
static LAST_SCREEN: Mutex<Option<Instant>> = Mutex::new(None);

/// "Regenerate all previews" deleted them: the thread forgets what it has checked or made and looks again at once.
static RESCAN_NOW: AtomicBool = AtomicBool::new(false);

/// Look at every edited photo again (after all previews were deleted), without waiting for the next round.
pub fn rescan() {
    RESCAN_NOW.store(true, Ordering::SeqCst);
}

/// How often the library is asked again for edited photos without a developed grid preview.
const RESCAN: Duration = Duration::from_secs(60);

/// Least time between two photos off screen (at most 120 an hour); visible photos are not held back.
const OFF_SCREEN_GAP: Duration = Duration::from_secs(30);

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
            *ON_SCREEN.lock().unwrap() = lib.on_screen_images();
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
        match lib.preview_jobs_of_images(&files) {
            Some(j) => *JOBS.lock().unwrap() = Some(j),
            // library not read yet: ask again next frame
            None => *WANTED.lock().unwrap() = Some(files),
        }
    }
}

/// Does the store hold a development as the small preview of this image, as large as the chosen size asks? (After a
/// change to a larger size the older ones are developed again, one by one, throttled like everything here.)
fn has_developed(image: i64) -> bool {
    let store = preview::standard_store();
    store.mark(image, Kind::Small).is_some_and(|m| m.look == Look::Developed) && store.edge(image, Kind::Small).is_some_and(|e| !preview::regrow::reduced_to_smaller_choice(e, preview::small()))
}

/// Does the store hold a development as the offline copy of this image?
fn has_developed_offline(image: i64) -> bool {
    preview::standard_store().mark(image, Kind::Offline).is_some_and(|m| m.look == Look::Developed)
}

/// Does this photo (a virtual copy) need its own offline copy: offline copies are on and its original is on another
/// drive than the startup volume?
fn wants_offline(copy: bool, path: &std::path::Path) -> bool {
    copy && preview::offline_enabled() && !library::platform::on_cache_volume(path)
}

/// What a photo still lacks: (small preview, offline copy).
fn lacks(copy: bool, path: &std::path::Path, image: i64) -> (bool, bool) {
    (!has_developed(image), wants_offline(copy, path) && !has_developed_offline(image))
}

/// Blocks while the user works or the planner holds the chore.
fn wait_until_idle() {
    while !pools::foreground::idle() || library::upkeep::may_run(library::upkeep::Chore::Developed).is_err() {
        sysdirs::thread::sleep(Duration::from_millis(500));
    }
}

/// May a photo be developed now? Visible ones always (once idle), others not in quiet mode and not sooner than
/// [`OFF_SCREEN_GAP`] after the last one off screen.
fn may_take(visible: bool, quiet: bool, last_off_screen: Option<Instant>) -> bool {
    visible || (!quiet && last_off_screen.is_none_or(|t| t.elapsed() >= OFF_SCREEN_GAP))
}

fn run() {
    pools::set_intent(pools::Intent::Idle);
    let Some(_piece) = library::upkeep::wait_for(library::upkeep::Chore::Developed, &library::upkeep::stopping) else { return };
    let mut failed: HashSet<i64> = HashSet::new();
    // made in this run: a photo smaller than the chosen size would otherwise come round again
    let mut made: HashSet<i64> = HashSet::new();
    let mut checked: HashSet<i64> = HashSet::new();
    let mut last_off_screen: Option<Instant> = None;
    loop {
        wait_until_idle();
        let small = preview::small();
        // each photo is looked at once per run (the check reads the start of two files); later edits renew themselves
        let mut edited: Vec<Edited> = Vec::new();
        for e in edited_images() {
            if failed.contains(&e.image) || made.contains(&e.image) || checked.contains(&e.image) {
                continue;
            }
            // a copy may still need its offline copy (the path of the original tells: asked below)
            if has_developed(e.image) && (e.copy.is_none() || has_developed_offline(e.image)) {
                checked.insert(e.image);
            } else {
                edited.push(e);
            }
        }
        if !edited.is_empty() {
            *WANTED.lock().unwrap() = Some(edited.iter().map(|e| e.image).collect());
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
                let by_image: std::collections::HashMap<i64, Edited> = edited.into_iter().map(|e| (e.image, e)).collect();
                let mut n = 0;
                while !jobs.is_empty() {
                    wait_until_idle();
                    // visible photos first, else in the library's order
                    let screen = ON_SCREEN.lock().unwrap().clone();
                    let visible = jobs.iter().position(|j| screen.contains(&j.image));
                    if !may_take(visible.is_some(), library::upkeep::quiet(), last_off_screen) {
                        // nothing visible: wait (a scroll may bring photos on screen meanwhile)
                        sysdirs::thread::sleep(Duration::from_secs(1));
                        continue;
                    }
                    let job = jobs.remove(visible.unwrap_or(0));
                    let Some(item) = by_image.get(&job.image) else { continue };
                    let copy = item.copy.is_some();
                    let (lacks_small, lacks_offline) = lacks(copy, &job.path, job.image);
                    if !(lacks_small || lacks_offline) {
                        checked.insert(job.image);
                        continue;
                    }
                    if !job.path.is_file() {
                        continue;
                    }
                    if visible.is_none() {
                        last_off_screen = Some(Instant::now());
                    }
                    let t = Instant::now();
                    // with an offline copy wanted one development in that size gives both previews
                    let level = if lacks_offline { preview::large() } else { small };
                    let result = pools::platform::background_run(|| crate::preview_repair::standard_of(&job.path, item.copy.as_deref(), level));
                    engine::log(&format!("edited thumbnail {}: {} in {:.1} s", job.path.display(), if visible.is_some() { "visible" } else { "off screen" }, t.elapsed().as_secs_f32()));
                    match result {
                        Ok(img) => {
                            // edited meanwhile, or rendered by the edit itself: drop ours
                            if settings_time(item.file, item.copy.as_deref()) != Some(item.settings_time) {
                                continue;
                            }
                            // rendered by the edit itself meanwhile: only what is still missing is written
                            let (lacks_small, lacks_offline) = lacks(copy, &job.path, job.image);
                            let store = cache.store();
                            let src = sysdirs::vfs::metadata(&job.path).ok().map(|m| (m.len() as i64, m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)));
                            let mark = Mark::developed_unknown(src);
                            let mut wrote = false;
                            if job.image > 0 && lacks_offline {
                                // (no space: not tried again in this run, the render would be repeated every minute)
                                if store.write(job.image, Kind::Offline, &preview::downscale(img.clone(), preview::large()), &mark, Space::Keep) == Written::Yes {
                                    wrote = true;
                                } else {
                                    failed.insert(job.image);
                                }
                            }
                            if job.image > 0 && lacks_small && store.write(job.image, Kind::Small, &preview::downscale(img, small), &mark, Space::Force) == Written::Yes {
                                wrote = true;
                            }
                            if wrote {
                                made.insert(job.image);
                                crate::sigma_refresh::push_finished(job.file);
                                n += 1;
                            }
                        }
                        Err(e) => {
                            engine::log(&format!("edited thumbnails {}: {e}", job.path.display()));
                            failed.insert(job.image);
                        }
                    }
                }
                if n > 0 {
                    engine::log(&format!("edited thumbnails: {n} developed"));
                }
            }
        }
        // a round per minute, at once after "regenerate all previews" (which also forgets what was done in this run)
        let mut waited = Duration::ZERO;
        while waited < RESCAN && !RESCAN_NOW.load(Ordering::SeqCst) {
            sysdirs::thread::sleep(Duration::from_secs(1));
            waited += Duration::from_secs(1);
        }
        if RESCAN_NOW.swap(false, Ordering::SeqCst) {
            failed.clear();
            made.clear();
            checked.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_first_others_throttled_and_held_in_quiet_mode() {
        assert!(may_take(true, true, Some(Instant::now())), "visible: always");
        assert!(may_take(false, false, None), "first one off screen");
        assert!(!may_take(false, false, Some(Instant::now())), "next one off screen waits");
        assert!(!may_take(false, true, None), "quiet mode: only visible ones");
    }
}
