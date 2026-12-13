//! A change of the open photo must reach the library even when the app never gets to save it on its own path
//! (report 30.11.2026: sd Quattro photo switched to colour, the app ended through "Beenden" in the Dock without
//! `App::on_exit` – the change was lost while the grid preview already showed it in colour). And it must not be
//! dropped when the list is rebuilt while the photo is open (interim reload during a sync, the photo no longer in the
//! list).
//!
//! Needs `GRAINEO_DATA_DIR` (own library in the test run's data folder). Synthetic photos.

use crate::*;
use eframe::App as _;

/// Own settings of the photo as the library stores them (read from the database file, not from the writer's queue).
fn stored_monochrome(image: i64) -> Option<bool> {
    let db = library::db::Db::open(&library::db_path()).ok()?;
    let json: Option<String> = db.conn.query_row("SELECT develop_state.settings FROM develop_state JOIN image ON image.file = develop_state.file AND develop_state.copy = '' WHERE image.id = ?1", [image], |r| r.get(0)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&json?).ok()?;
    Some(v["monochrome"].as_bool().unwrap_or(false))
}

/// Waits up to 10 s until the library stores the photo as black & white.
fn wait_stored(image: i64) -> bool {
    let t = sysdirs::clock::Instant::now();
    while t.elapsed() < std::time::Duration::from_secs(10) {
        if stored_monochrome(image) == Some(true) {
            return true;
        }
        sysdirs::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// A library with two folders of photos; the app with the first folder's second photo open. Returns the app, the
/// egui context, the frame time and the two folders.
fn open_photo(tag: &str) -> (App, egui::Context, f64, std::path::PathBuf, std::path::PathBuf) {
    let root = sysdirs::temp_dir().join(format!("graineo-unsaved-{tag}-{}", sysdirs::process::id()));
    let (a_dir, b_dir) = (root.join("A"), root.join("B"));
    for (dir, base) in [(&a_dir, 40u8), (&b_dir, 140u8)] {
        sysdirs::vfs::create_dir_all(dir).unwrap();
        for k in 0..3u8 {
            image::RgbImage::from_pixel(400, 300, image::Rgb([base + k * 20, 90, 60])).save(dir.join(format!("p{k}.png"))).unwrap();
        }
    }
    {
        let db = library::db::Db::open(&library::db_path()).unwrap();
        library::reconcile::add_root(&db, &root, &|_| {}).unwrap();
    }
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut a = App::new(&cc);
    let mut time = 10.0;
    a.open_folder_inner(a_dir.clone());
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.entries.len() < 3 {
        frame(&mut a, &ctx, &mut time);
        assert!(sysdirs::clock::Instant::now() < deadline, "list: timeout");
    }
    a.select(1, false);
    while !(a.loading.is_none() && a.current.as_ref().is_some_and(|c| c.index == 1) && a.entries[1].loaded) {
        frame(&mut a, &ctx, &mut time);
        assert!(sysdirs::clock::Instant::now() < deadline, "open: timeout");
    }
    (a, ctx, time, a_dir, b_dir)
}

fn frame(a: &mut App, ctx: &egui::Context, time: &mut f64) {
    *time += 0.05;
    let mut input = egui::RawInput { time: Some(*time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 1000.0))), ..Default::default() };
    a.raw_input_hook(ctx, &mut input);
    let _ = crate::ui_test::run(ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
    a.handle_results(ctx);
    sysdirs::thread::sleep(std::time::Duration::from_millis(10));
}

/// The photo stays open, the app ends without its own quit path (Dock, crash): the change is in the library.
#[test]
fn change_of_the_open_photo_survives_an_end_without_on_exit() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let (mut a, ctx, mut time, _, _) = open_photo("end");
    let image = a.entries[1].image;
    assert_ne!(stored_monochrome(image), Some(true));
    // "Treatment: black & white", as the button does
    a.entries[1].settings.monochrome = true;
    // the user keeps looking at the photo for a few seconds
    for _ in 0..60 {
        frame(&mut a, &ctx, &mut time);
    }
    // the process ends without `on_exit` (no save_current on the way out)
    std::mem::forget(a);
    assert!(wait_stored(image), "the change of the open photo was never saved");
}

/// The list is rebuilt while the photo is open and the photo is no longer in it (another source chosen in the grid, a
/// filter, an interim reload):
/// its change is saved, not dropped with the old entry.
#[test]
fn change_survives_a_list_rebuild_without_the_open_photo() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let (mut a, ctx, mut time, _, _) = open_photo("rebuild");
    let image = a.entries[1].image;
    a.autosave.paused = true;
    a.entries[1].settings.monochrome = true;
    // right away (no quiet moment for the autosave): back to the grid (the photo stays open behind it) and another
    // source chosen there – the (empty) quick collection: the list changes under the open photo
    a.to_grid();
    a.lib.show_quick();
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.lib.list().iter().any(|e| e.image == image) {
        frame(&mut a, &ctx, &mut time);
        assert!(sysdirs::clock::Instant::now() < deadline, "new source: timeout");
    }
    // the single view takes over the new list (as when a photo of it is opened)
    a.sync_source(false);
    assert!(a.current.is_none(), "the open photo left the list");
    std::mem::forget(a);
    assert!(wait_stored(image), "the change was dropped with the list");
}
