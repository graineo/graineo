//! The question for new folders in a Lightroom root folder in the whole `App` (held_folders_ui.rs): the sync holds
//! them back, the window comes once with the suggestion (trash, export, Photo Booth unticked), "Später" keeps them
//! waiting (line in FOLDERS, no window again), "Auswahl aufnehmen" takes the ticked ones in as one import and leaves the
//! others out for good – also after two more syncs.
//!
//! Needs `GRAINEO_DATA_DIR`. Synthetic photos in a temporary folder.

use super::LibraryView;
use crate::*;
use eframe::App as _;
use std::path::Path;

fn png(p: &Path, shade: u8) {
    sysdirs::vfs::create_dir_all(p.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(40 + shade as u32 % 7, 30, image::Rgb([shade, 90, 255 - shade])).save(p).unwrap();
}

/// Present photos of the library below `dir`, relative to it, sorted.
fn in_library(dir: &Path) -> Vec<String> {
    let db = library::db::Db::standard().unwrap();
    let top = format!("{}/", library::nfc(&dir.to_string_lossy()));
    let mut st = db.conn.prepare("SELECT s.path || o.path || d.name FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root WHERE d.status = 0").unwrap();
    let mut v: Vec<String> = st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).filter_map(|p| p.strip_prefix(&top).map(str::to_string)).collect();
    v.sort();
    v
}

fn last_import(b: &LibraryView, dir: &Path) -> Vec<String> {
    let top = format!("{}/", library::nfc(&dir.to_string_lossy()));
    let mut v: Vec<String> = b
        .rows
        .iter()
        .filter(|z| b.last_run.is_some() && z.run == b.last_run && z.copy.is_none())
        .map(|z| library::nfc(&b.path_of(z).to_string_lossy()))
        .filter_map(|p| p.strip_prefix(&top).map(str::to_string))
        .collect();
    v.sort();
    v
}

#[test]
fn lightroom_folders_are_asked_once() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-held-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let lr = base.join("Bilder");
    png(&lr.join("2024/a.png"), 10);
    png(&lr.join("2024/b.png"), 20);
    {
        // a Lightroom root folder as the import from the catalog leaves it: only the catalog's folder is known
        let db = library::db::Db::standard().unwrap();
        let id = db.create_root(&format!("{}/", library::nfc(&lr.to_string_lossy())), "Bilder", "lightroom", None).unwrap();
        db.create_folder(id, "2024/", None).unwrap();
        library::reconcile::reconcile(&db, Some(id), &|_| {}).unwrap();
        // the state after the update: the one-time decision not made yet
        db.set_info("lr_new_folders_decided", "[]").unwrap();
    }
    assert_eq!(in_library(&lr), ["2024/a.png", "2024/b.png"]);
    png(&lr.join("Reise/r1.png"), 30);
    png(&lr.join("Reise/tief/r2.png"), 40);
    png(&lr.join("Trash/t1.png"), 50);
    png(&lr.join("Export/Picasa/e1.png"), 60);
    png(&lr.join("Photo Booth Library/Pictures/p1.png"), 70);

    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut a = App::new(&cc);
    let mut time = 10.0;
    let mut frame = |a: &mut App| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        a.sync_source(false);
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    };
    let until = |a: &mut App, frame: &mut dyn FnMut(&mut App), what: &str, done: &dyn Fn(&App) -> bool| {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while !done(a) {
            frame(a);
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: timeout");
        }
        for _ in 0..3 {
            frame(a);
        }
    };
    let idle = |a: &App| !a.lib.work.lock().unwrap().running && a.lib.queued_folders.is_empty();
    let path = |rel: &str| format!("{}/{rel}", library::nfc(&lr.to_string_lossy()));

    a.tab = Tab::Library;
    until(&mut a, &mut frame, "start jobs", &|a| idle(a) && !a.lib.first_loading());
    // the start sync (or this one) holds the new folders back and asks
    a.lib.start_job(&ctx, "sync", None);
    until(&mut a, &mut frame, "question", &|a| idle(a) && a.lib.held_question().is_some());
    assert_eq!(in_library(&lr), ["2024/a.png", "2024/b.png"], "nothing taken in silently");
    let q = a.lib.held_question().unwrap();
    let ticks: Vec<(String, usize, bool)> = q.iter().map(|(h, on)| (h.rel.clone(), h.images, *on)).collect();
    assert_eq!(ticks, [("Export/".to_string(), 1, false), ("Photo Booth Library/".to_string(), 1, false), ("Reise/".to_string(), 2, true), ("Trash/".to_string(), 1, false)]);

    // "Später": window gone, the line in FOLDERS stays, a further sync takes nothing in and does not ask again
    a.lib.held_press(&ctx, false);
    for _ in 0..20 {
        frame(&mut a);
    }
    assert!(a.lib.held_question().is_none());
    assert_eq!(a.lib.held.waiting.len(), 4, "line in FOLDERS");
    // "Später" is written on a background lane; a sync that starts before the write lands (a loaded machine) asks again
    until(&mut a, &mut frame, "later written", &|_| !library::held_folders::unseen(&library::db::Db::standard().unwrap()));
    a.lib.start_job(&ctx, "sync", None);
    until(&mut a, &mut frame, "sync after later", &|a| idle(a));
    for _ in 0..20 {
        frame(&mut a);
    }
    assert!(a.lib.held_question().is_none(), "no second window by itself");
    assert_eq!(in_library(&lr), ["2024/a.png", "2024/b.png"]);

    // again through the line; Export ticked by hand, Reise kept, the rest unticked
    a.lib.held_open();
    a.lib.held_tick(&path("Export/"), true);
    // answered while another job of the library runs (audit 03.12.2026: the answer was lost): it waits and starts after
    a.lib.work.lock().unwrap().running = true;
    a.lib.held_press(&ctx, true);
    assert!(a.lib.held_answer_queued(), "answer waits for the running job");
    for _ in 0..5 {
        frame(&mut a);
    }
    assert_eq!(in_library(&lr).len(), 2, "nothing done while the other job runs");
    a.lib.work.lock().unwrap().running = false;
    until(&mut a, &mut frame, "taken in", &|a| idle(a) && in_library(&lr).len() == 5);
    assert_eq!(in_library(&lr), ["2024/a.png", "2024/b.png", "Export/Picasa/e1.png", "Reise/r1.png", "Reise/tief/r2.png"]);
    until(&mut a, &mut frame, "Zuletzt importiert", &|a| last_import(&a.lib, &lr) == ["Export/Picasa/e1.png", "Reise/r1.png", "Reise/tief/r2.png"]);
    assert!(a.lib.held.waiting.is_empty(), "nothing waits");

    // two more syncs: what was left out never comes back, no question
    for _ in 0..2 {
        a.lib.start_job(&ctx, "sync", None);
        until(&mut a, &mut frame, "sync", &|a| idle(a));
        a.lib.start_job(&ctx, "check", None);
        until(&mut a, &mut frame, "check", &|a| idle(a));
        a.lib.dialog = None;
    }
    assert_eq!(in_library(&lr).len(), 5, "Trash and Photo Booth stay out");
    assert!(a.lib.held_question().is_none() && a.lib.held.waiting.is_empty());

    // after the decision: a small new folder comes in by itself, a large one waits and is asked
    png(&lr.join("2025/n.png"), 80);
    for i in 0..(library::held_folders::THRESHOLD + 1) {
        sysdirs::vfs::create_dir_all(lr.join("Scan")).unwrap();
        sysdirs::vfs::copy(lr.join("2025/n.png"), lr.join(format!("Scan/s{i}.png"))).unwrap();
    }
    a.lib.start_job(&ctx, "sync", None);
    until(&mut a, &mut frame, "large folder asked", &|a| idle(a) && a.lib.held_question().is_some());
    assert!(in_library(&lr).contains(&"2025/n.png".to_string()));
    assert!(!in_library(&lr).iter().any(|p| p.starts_with("Scan/")));
    let q = a.lib.held_question().unwrap();
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].0.reason, library::held_folders::Reason::Large);
    a.lib.held_press(&ctx, false);
    for _ in 0..10 {
        frame(&mut a);
    }
    // leave no waiting folder behind for other window tests of the same data folder
    library::db::Db::standard().unwrap().set_info("held_folders", "[]").unwrap();
    a.lib.held_refresh();
    let _ = sysdirs::vfs::remove_dir_all(&base);
}
