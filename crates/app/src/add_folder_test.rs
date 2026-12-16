//! "+" in FOLDERS → system dialog → folder added (report 1.8.0-test.4). The whole `App` in the state the user had: a
//! folder being viewed ("Ordner ansehen"), its parent a root folder partly added from "Ansehen" (markers '*' and '+',
//! the photos left out excluded one by one), a root folder of its own below the chosen folder, and a library job
//! running when the folder is chosen. The click goes to the "+" itself, the dialog answers through the test hook of
//! `file_dialog`, and the window must show the result in every case: added, nothing new, failed.
//!
//! Needs `GRAINEO_DATA_DIR`. Synthetic photos in a temporary folder.

use super::{Dialog, LibraryView};
use crate::*;
use eframe::App as _;
use std::path::Path;

fn png(p: &Path, shade: u8) {
    sysdirs::vfs::create_dir_all(p.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(48, 32, image::Rgb([shade, 120, 200 - shade])).save(p).unwrap();
}

/// Photos of the library (present) at or below `dir`, as paths relative to it, sorted.
fn in_library(dir: &Path) -> Vec<String> {
    let db = library::db::Db::standard().unwrap();
    let top = format!("{}/", library::nfc(&dir.to_string_lossy()));
    let mut st = db.conn.prepare("SELECT s.path || o.path || d.name FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root WHERE d.status = 0").unwrap();
    let mut v: Vec<String> = st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).filter_map(|p| p.strip_prefix(&top).map(str::to_string)).collect();
    v.sort();
    v
}

/// The result window now: (title, summary) of an outcome, or the text of an error.
fn shown(b: &LibraryView) -> Option<(String, String)> {
    match b.dialog.as_ref()? {
        Dialog::Outcome { title, summary, .. } => Some((title.clone(), summary.clone())),
        Dialog::Error(e) => Some((String::new(), e.clone())),
        _ => None,
    }
}

#[test]
fn add_folder_from_the_plus_while_viewing_and_a_job_runs() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-add-folder-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let downloads = base.join("Downloads");
    let chosen = downloads.join("graineo testimages");
    let nested = chosen.join("hdr-testreihen");

    // the library as the user had it
    {
        let db = library::db::Db::standard().unwrap();
        for (i, n) in ["a1.png", "a2.png"].iter().enumerate() {
            png(&downloads.join(n), 20 + i as u8 * 30);
        }
        let id = db.create_root(&format!("{}/", library::nfc(&downloads.to_string_lossy())), "Downloads", "own", None).unwrap();
        db.create_folder(id, "", None).unwrap();
        library::reconcile::reconcile(&db, Some(id), &|_| {}).unwrap();
        for rel in [library::manage::PARTIAL, library::manage::CLOSED, "left.png"] {
            db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, ?2, 0)", (id, rel)).unwrap();
        }
        png(&downloads.join("left.png"), 90);
        for (i, n) in ["h0.png", "reihe1/r1.png", "reihe1/r2.png"].iter().enumerate() {
            png(&nested.join(n), 100 + i as u8 * 10);
        }
        let h = db.create_root(&format!("{}/", library::nfc(&nested.to_string_lossy())), "hdr-testreihen", "own", None).unwrap();
        db.create_folder(h, "", None).unwrap();
        library::reconcile::reconcile(&db, Some(h), &|_| {}).unwrap();
        for (i, n) in ["t1.png", "img/i1.png", "img/i2.png", "img/tief/d1.png", "serie/s1.png"].iter().enumerate() {
            png(&chosen.join(n), 150 + i as u8 * 10);
        }
        library::reconcile::reconcile(&db, None, &|_| {}).unwrap();
    }
    assert_eq!(in_library(&chosen), ["hdr-testreihen/h0.png", "hdr-testreihen/reihe1/r1.png", "hdr-testreihen/reihe1/r2.png"]);

    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut a = App::new(&cc);
    let mut time = 10.0;
    let events: std::cell::RefCell<Vec<egui::Event>> = Default::default();
    let mut frame = |a: &mut App| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        input.events = std::mem::take(&mut *events.borrow_mut());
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
    };
    // a real click on the "+" of FOLDERS (press, release in the next frame)
    let click_plus = |a: &mut App, frame: &mut dyn FnMut(&mut App), events: &std::cell::RefCell<Vec<egui::Event>>| {
        // the pointer comes from elsewhere (a click right after the last one would count as a double click)
        events.borrow_mut().push(egui::Event::PointerMoved(egui::pos2(700.0, 600.0)));
        for _ in 0..20 {
            frame(a);
        }
        let r = ctx.read_response(egui::Id::unique(("lr-section-local", "library-folders")).with("head-plus")).expect("the + of FOLDERS is drawn").rect;
        let pos = r.center();
        events.borrow_mut().extend([egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
        frame(a);
        events.borrow_mut().push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
        frame(a);
    };

    // viewing a subfolder of the chosen folder, as the user did
    a.open_folder_inner(chosen.join("img"));
    a.tab = Tab::Library;
    until(&mut a, &mut frame, "viewed folder", &|a| a.lib.viewed_folder().is_some() && !a.entries.is_empty());
    for _ in 0..5 {
        frame(&mut a);
    }
    until(&mut a, &mut frame, "start jobs finished", &|a| !a.lib.work.lock().unwrap().running);

    // 1. a job of the user runs while the folder is chosen: the folder waits for it, then comes in, with a window
    // (an automatic sync would give way instead, E9)
    {
        let mut w = a.lib.work.lock().unwrap();
        w.running = true;
        w.kind = "check";
    }
    *crate::file_dialog::TEST_ANSWER.lock().unwrap() = Some(chosen.clone());
    click_plus(&mut a, &mut frame, &events);
    for _ in 0..10 {
        frame(&mut a);
    }
    assert_eq!(a.lib.queued_folders, [chosen.clone()], "the chosen folder waits for the running job");
    assert!(shown(&a.lib).is_none());
    a.lib.work.lock().unwrap().running = false;
    until(&mut a, &mut frame, "result window", &|a| shown(&a.lib).is_some());
    let (title, summary) = shown(&a.lib).unwrap();
    assert_eq!(title, crate::tr("Ordner hinzugefügt"));
    assert_eq!(summary, crate::trf!("{n} neu aus {k} Unterordnern, {e} schon vorhanden", n = "5", k = 3, e = "3"));
    assert_eq!(in_library(&chosen), ["hdr-testreihen/h0.png", "hdr-testreihen/reihe1/r1.png", "hdr-testreihen/reihe1/r2.png", "img/i1.png", "img/i2.png", "img/tief/d1.png", "serie/s1.png", "t1.png"]);
    assert!(!in_library(&downloads).contains(&"left.png".to_string()), "photos of the parent left out stay out");
    // the tree: every subfolder of the chosen folder under its root folder
    until(&mut a, &mut frame, "folders in the tree", &|a| ["graineo testimages/", "graineo testimages/img/", "graineo testimages/img/tief/", "graineo testimages/serie/"].iter().all(|p| a.lib.folder.iter().any(|o| o.path == *p)));
    // folder model (user's decisions 02.12.2026): the root folder of its own below the chosen folder is merged into
    // Downloads (same photos, same ids), the tree shows every folder once at its real place, and the chosen folder is
    // expanded, selected and in view
    until(&mut a, &mut frame, "tree rebuilt", &|a| a.lib.nodes.iter().any(|k| k.name == "graineo testimages") && a.lib.roots.iter().all(|s| s.name != "hdr-testreihen"));
    let b = &a.lib;
    assert!(b.roots.iter().all(|s| s.name != "hdr-testreihen"), "merged into Downloads");
    let outer = b.root_rows.iter().find(|(s, _)| s.name == "Downloads").map(|(_, i)| *i).unwrap();
    let dl = b.nodes[outer].root;
    assert!(b.nodes[outer].selection, "Downloads is a selection (only its chosen photos)");
    let tops: Vec<usize> = b.volumes.iter().flat_map(|v| v.rows.iter().copied()).collect();
    assert!(b.nodes.iter().filter(|k| k.name == "hdr-testreihen").count() == 1, "shown once");
    let _ = tops;
    let chosen_node = b.nodes[outer].children.iter().copied().find(|&c| b.nodes[c].name == "graineo testimages").expect("chosen folder in the tree");
    let inner = b.nodes[chosen_node].children.iter().copied().find(|&c| b.nodes[c].name == "hdr-testreihen").expect("the merged folder below the chosen folder");
    assert_eq!((b.nodes[inner].root, b.nodes[inner].path.as_str(), b.nodes[inner].count), (dl, "graineo testimages/hdr-testreihen/", 3));
    assert_eq!(b.nodes[chosen_node].count, 8, "5 new + the 3 of the merged folder, each once");
    assert!(!b.nodes[chosen_node].selection, "the chosen folder is whole");
    until(&mut a, &mut frame, "chosen folder revealed", &|a| a.lib.source == super::Source::Folder(dl, "graineo testimages/".into()));
    assert!(a.lib.open_folders.contains(&(dl, String::new())), "its parent expanded");
    until(&mut a, &mut frame, "scrolled there (the row was drawn)", &|a| a.lib.scroll_to_folder.is_none());
    let all = in_library(&downloads);
    assert_eq!(all.len(), 2 + 5 + 3, "nothing twice in the library: {all:?}");
    a.lib.dialog = None;

    // 2. once more: nothing new, but still a window
    *crate::file_dialog::TEST_ANSWER.lock().unwrap() = Some(chosen.clone());
    click_plus(&mut a, &mut frame, &events);
    until(&mut a, &mut frame, "second result window", &|a| shown(&a.lib).is_some());
    assert_eq!(shown(&a.lib).unwrap().1, crate::trf!("Nichts Neues – {e} Fotos schon in der Bibliothek", e = "8"));
    a.lib.dialog = None;

    // 3. a folder that cannot be added: a window with the reason
    let photos = base.join("Fotos.photoslibrary");
    sysdirs::vfs::create_dir_all(&photos).unwrap();
    *crate::file_dialog::TEST_ANSWER.lock().unwrap() = Some(photos);
    click_plus(&mut a, &mut frame, &events);
    until(&mut a, &mut frame, "error window", &|a| shown(&a.lib).is_some());
    let (title, text) = shown(&a.lib).unwrap();
    assert!(title.is_empty() && text.starts_with(&crate::trf!("Ordner nicht hinzugefügt: {e}", e = "")), "{text}");
    a.lib.dialog = None;

    // 4. a folder that is gone (QA 1.8.0-test.4: it was added as a disconnected root folder, "Ordner hinzugefügt"):
    //    no root folder, a window "not added: folder not found"
    let roots = || library::db::Db::standard().unwrap().conn.query_row("SELECT count(*) FROM root_folder", [], |r| r.get::<_, i64>(0)).unwrap();
    let before = roots();
    *crate::file_dialog::TEST_ANSWER.lock().unwrap() = Some(base.join("gone"));
    click_plus(&mut a, &mut frame, &events);
    until(&mut a, &mut frame, "missing folder window", &|a| shown(&a.lib).is_some());
    let (title, text) = shown(&a.lib).unwrap();
    assert!(title.is_empty() && text == crate::trf!("Ordner nicht hinzugefügt: {e}", e = crate::tr("Ordner nicht gefunden")), "{text}");
    assert_eq!(roots(), before, "no root folder for a missing folder");
    a.lib.dialog = None;

    let _ = sysdirs::vfs::remove_dir_all(&base);
}
