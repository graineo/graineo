//! Switching "Bibliothek von Apple Fotos verbinden" off (issue #47; the user is asked). The question
//! offers two ways:
//! - "Nur ausblenden" (default, ↩): the setting goes off; the library no longer shows the Photos library's photos
//!   anywhere (`library_load` leaves them out while it is off), their data stays and is back when switched on.
//! - "Aus graineo entfernen …" (after a second, destructive confirmation): removes graineo's own rows of those photos
//!   (edits, ratings, labels, keywords of them) through the library's removal path (`library::manage::remove_photos`,
//!   then `remove_folder` for the root), in blocks in the background with progress and cancel in the activity list.
//!   Apple Photos itself and its originals are never touched (database rows only).
//!
//! Cancelling the question leaves the setting on.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use eframe::egui;

use crate::activity::{Rank, Task};

/// Photos per removal step (one short transaction each).
const BLOCK: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ask {
    /// first question: hide or remove (number of photos)
    Off(usize),
    /// second question: really remove (number of photos)
    Remove(usize),
}

static ASK: Mutex<Option<Ask>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
static DONE: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
/// Results handed from the worker to the activity history, at most one per finished run.
static ACTIVITY_RESULTS: Mutex<std::collections::VecDeque<(Result<usize, String>, bool)>> = Mutex::new(std::collections::VecDeque::new());

pub(crate) fn take_activity_result() -> Option<(Result<usize, String>, bool)> {
    ACTIVITY_RESULTS.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
}

/// The switch was turned off: ask instead of switching (the setting stays on until answered).
/// The photos are counted in the background (never open the library on the UI thread); the question appears with
/// the number.
pub fn request_off() {
    sysdirs::thread::background("apple-off-count", || {
        let n = library::db::Db::standard().ok().map_or(0, |db| photo_ids(&db).len());
        *ASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ask::Off(n));
        if let Some(ctx) = crate::ui_watchdog::ui_ctx() {
            ctx.request_repaint();
        }
    });
}

/// Test hook (`GRAINEO_APPLE_OFF_ASK=off|remove`, own data folder only): open the question for screenshots.
fn test_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(v) = engine::env::var("GRAINEO_APPLE_OFF_ASK") else { return };
    ONCE.call_once(|| {
        let n = library::db::Db::standard().ok().map_or(0, |db| photo_ids(&db).len());
        *ASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(if v == "remove" { Ask::Remove(n) } else { Ask::Off(n) });
    });
}

/// Images (originals and virtual copies) below the Photos library's root folders.
fn photo_ids(db: &library::db::Db) -> Vec<i64> {
    let sql = "SELECT b.id FROM image b JOIN file d ON d.id = b.file JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root WHERE s.origin = ?1 AND b.copy IS NULL";
    let Ok(mut st) = db.conn.prepare(sql) else { return Vec::new() };
    st.query_map([library::apple_photos::ORIGIN], |r| r.get::<_, i64>(0)).map(|it| it.flatten().collect()).unwrap_or_default()
}

/// The question(s); drawn every frame by the settings (prefs.rs).
pub fn question(ctx: &egui::Context) {
    test_hook();
    let ask = *ASK.lock().unwrap_or_else(|e| e.into_inner());
    let set = |a: Option<Ask>| *ASK.lock().unwrap_or_else(|e| e.into_inner()) = a;
    match ask {
        None => {}
        Some(Ask::Off(n)) => {
            let photos = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"));
            let (answer, remove) = crate::dialog::show_extra(
                ctx,
                "apple-photos-off",
                crate::tr("Apple Fotos trennen?"),
                crate::dialog::WIDTH,
                |ui| {
                    crate::dialog::text(ui, crate::tr("Die Fotos aus Apple Fotos werden in graineo ausgeblendet. Ihre Daten bleiben erhalten; Wiedereinschalten zeigt alles sofort wieder."));
                    crate::dialog::chip(ui, &photos);
                },
                crate::dialog::Buttons::confirm(crate::tr("Nur ausblenden"), true),
                (n > 0 && !RUNNING.load(Ordering::Relaxed)).then_some(crate::tr("Aus graineo entfernen …")),
            );
            if remove {
                set(Some(Ask::Remove(n)));
            } else {
                match answer {
                    crate::dialog::Answer::Open => {}
                    crate::dialog::Answer::Cancel => set(None),
                    crate::dialog::Answer::Primary => {
                        set(None);
                        crate::apple_photos_ui::set(false);
                    }
                }
            }
        }
        Some(Ask::Remove(n)) => {
            let answer = crate::dialog::show(
                ctx,
                "apple-photos-remove",
                crate::tr("Aus graineo entfernen?"),
                crate::dialog::WIDTH,
                |ui| {
                    crate::dialog::text(ui, &crate::trf!("{n} aus Apple Fotos verlieren in graineo Bearbeitungen, Sterne, Etiketten und Stichwörter. Apple Fotos selbst bleibt unverändert.", n = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"))));
                },
                crate::dialog::Buttons::destructive(crate::tr("Entfernen"), true),
            );
            match answer {
                crate::dialog::Answer::Open => {}
                crate::dialog::Answer::Cancel => set(Some(Ask::Off(n))),
                crate::dialog::Answer::Primary => {
                    set(None);
                    crate::apple_photos_ui::set(false);
                    start_removal();
                }
            }
        }
    }
}

/// Remove graineo's rows of the Photos library's photos in blocks (background, cancellable).
fn start_removal() {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    CANCEL.store(false, Ordering::SeqCst);
    DONE.store(0, Ordering::Relaxed);
    sysdirs::thread::background("apple-photos-remove", || {
        let result = remove_all(&CANCEL, &|d, n| {
            DONE.store(d, Ordering::Relaxed);
            TOTAL.store(n, Ordering::Relaxed);
        });
        if let Err(e) = &result { engine::log(&format!("apple photos: removing from the library failed: {e}")); }
        let cancelled = CANCEL.load(Ordering::SeqCst);
        let mut events = ACTIVITY_RESULTS.lock().unwrap_or_else(|e| e.into_inner());
        if events.len() == 20 { events.pop_front(); }
        events.push_back((result, cancelled));
        drop(events);
        RUNNING.store(false, Ordering::SeqCst);
        crate::apple_photos_ui::request_reload();
    });
}

/// The removal itself (any thread): photos in blocks of [`BLOCK`], then the root folders when not cancelled. Database
/// rows only; never a file of Apple Photos.
fn remove_all(cancel: &AtomicBool, progress: &dyn Fn(usize, usize)) -> Result<usize, String> {
    let _job = library::conn::as_job();
    let db = library::db::Db::standard().map_err(|e| e.to_string())?;
    remove_from(&db, cancel, progress)
}

fn remove_from(db: &library::db::Db, cancel: &AtomicBool, progress: &dyn Fn(usize, usize)) -> Result<usize, String> {
    let ids = photo_ids(db);
    let total = ids.len();
    progress(0, total);
    let mut done = 0;
    for block in ids.chunks(BLOCK) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(done);
        }
        library::manage::remove_photos(db, block)?;
        done += block.len();
        progress(done, total);
    }
    let roots: Vec<i64> = db.roots().map_err(|e| e.to_string())?.into_iter().filter(|s| s.origin == library::apple_photos::ORIGIN).map(|s| s.id).collect();
    for r in roots {
        library::manage::remove_folder(db, r, "")?;
    }
    Ok(done)
}

/// The activity row while removing.
pub fn tasks() -> Vec<Task> {
    if !RUNNING.load(Ordering::Relaxed) {
        return Vec::new();
    }
    let (d, n) = (DONE.load(Ordering::Relaxed), TOTAL.load(Ordering::Relaxed));
    let text = crate::trf!("Apple Fotos aus graineo entfernen: {d} von {n}", d = crate::dialog::number(d), n = crate::dialog::number(n));
    vec![Task::new(Rank::Delete, text).with_row(crate::activity_row::Row::new(crate::tr("Apple Fotos aus graineo entfernen")).of(d, n))]
}

/// Is this the removal's row? (drawn with [`list_row`], which has the cancel button)
pub fn is_ours(t: &Task) -> bool {
    t.rank == Rank::Delete && t.text.starts_with(crate::tr("Apple Fotos aus graineo entfernen"))
}

pub fn list_row(ui: &mut egui::Ui, t: &Task) {
    if crate::activity_row::show(ui, &t.list_row(), &[(crate::lr::Icon::X, crate::tr("Abbrechen"))]).is_some() {
        CANCEL.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The removal takes only the Photos library's rows, in blocks, and can be cancelled between blocks.
    #[test]
    fn removal_takes_only_apple_rows_and_cancels() {
        let dir = std::env::temp_dir().join(format!("graineo-apple-remove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = library::db::Db::open(&dir.join("library.sqlite")).unwrap();
        for (path, origin, n) in [("/a/", "own", 3), ("/apple/", library::apple_photos::ORIGIN, BLOCK + 20)] {
            db.conn.execute("INSERT INTO root_folder(path, name, origin) VALUES(?1, 'x', ?2)", [path, origin]).unwrap();
            let s = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO folder(root, path) VALUES(?1, '')", [s]).unwrap();
            let o = db.conn.last_insert_rowid();
            for i in 0..n {
                db.conn.execute("INSERT INTO file(folder, name, format, status) VALUES(?1, ?2, 'JPG', 0)", (o, format!("p{i}.jpg"))).unwrap();
                let f = db.conn.last_insert_rowid();
                db.conn.execute("INSERT INTO image(file) VALUES(?1)", [f]).unwrap();
            }
        }
        let count = |db: &library::db::Db| db.conn.query_row("SELECT count(*) FROM image", [], |r| r.get::<_, i64>(0)).unwrap();
        // cancelled before the first block: nothing goes
        let stop = AtomicBool::new(true);
        assert_eq!(remove_from(&db, &stop, &|_, _| {}).unwrap(), 0);
        assert_eq!(count(&db), 3 + BLOCK as i64 + 20);
        let steps = Mutex::new(Vec::new());
        let go = AtomicBool::new(false);
        assert_eq!(remove_from(&db, &go, &|d, n| steps.lock().unwrap().push((d, n))).unwrap(), BLOCK + 20);
        assert_eq!(*steps.lock().unwrap(), vec![(0, BLOCK + 20), (BLOCK, BLOCK + 20), (BLOCK + 20, BLOCK + 20)]);
        assert_eq!(count(&db), 3, "own photos stay");
        assert!(!db.roots().unwrap().iter().any(|s| s.origin == library::apple_photos::ORIGIN), "the Photos root goes");
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn completed_removal_event_is_taken_once() {
        let _lock = crate::ui_test::app_lock();
        ACTIVITY_RESULTS.lock().unwrap_or_else(|e| e.into_inner()).push_back((Ok(3), false));
        let (result, cancelled) = take_activity_result().expect("completion");
        assert_eq!(result.unwrap(), 3);
        assert!(!cancelled);
        assert!(take_activity_result().is_none());
    }
}
