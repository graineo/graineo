//! "Ordner ansehen" → "Auswahl zur Bibliothek hinzufügen" (1.7, report from a Windows tester: look through a
//! reportage, then take only the good photos into the library, later a few more). The whole `App`: select photos of a
//! viewed folder, the context menu opens the import with exactly them checked, "Hinzufügen" takes only them; the
//! folder stays viewed with all photos at their places, the ones taken in carry the library mark and are library rows
//! (ratings go to the library), "Nicht in der Bibliothek" shows the rest, a second round adds more without second entries,
//! the sync takes in nothing else (not even a new file), deleting in the viewed folder leaves no missing photo, and
//! "In der Bibliothek zeigen" goes to the photo's library folder.
//!
//! Needs `GRAINEO_DATA_DIR`. Synthetic photos in a temporary folder; deleted files go to a test folder instead of the
//! system Trash.

use crate::*;
use eframe::App as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

/// Library entries (all states) of the photos directly in `dir`: (name, state), sorted.
fn library_entries(dir: &Path) -> Vec<(String, i64)> {
    let db = library::db::Db::standard().unwrap();
    let p = format!("{}/", library::nfc(&dir.to_string_lossy()));
    let mut st = db.conn.prepare("SELECT d.name, d.status FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root WHERE s.path || o.path = ?1 ORDER BY d.name").unwrap();
    st.query_map([p], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
}

fn names(v: &[(String, i64)]) -> Vec<&str> {
    v.iter().map(|(n, _)| n.as_str()).collect()
}

#[test]
fn adding_a_selection_of_a_viewed_folder() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-view-add-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let dir = base.join("Reportage");
    let bin = base.join("trash");
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    sysdirs::vfs::create_dir_all(&bin).unwrap();
    for i in 0..12 {
        image::RgbImage::from_pixel(48, 32, image::Rgb([30 + i as u8 * 15, 110, 60])).save(dir.join(format!("p{i:02}.png"))).unwrap();
    }
    *crate::delete::TEST_TRASH.lock().unwrap() = Some(bin.clone());
    crate::delete::TEST_CONFIRM.store(true, Ordering::SeqCst);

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
        // in the grid the photo list of the filmstrip follows on demand (keys, menu commands): here every frame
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
    let shown = |a: &App| -> Vec<String> { a.entries.iter().filter(|e| e.copy.is_none()).map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned()).collect() };
    let id_of = |a: &App, name: &str| a.entries.iter().find(|e| e.path.file_name().is_some_and(|n| n == name)).map(|e| e.image).unwrap();
    let marked = |a: &App| -> Vec<String> { a.entries.iter().filter(|e| a.lib.in_library_mark(e.image)).map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned()).collect() };
    // one round: select, "Auswahl zur Bibliothek hinzufügen …", check the window, "Hinzufügen"
    let add_round = |a: &mut App, frame: &mut dyn FnMut(&mut App), pick: &[&str], new: &[&str]| {
        let ids: Vec<i64> = pick.iter().map(|n| id_of(a, n)).collect();
        a.lib.set_selection(ids[0], &ids);
        let mut want: Vec<PathBuf> = new.iter().map(|n| dir.join(n)).collect();
        want.sort();
        let mut sel = a.lib.view_add_selection();
        sel.sort();
        assert_eq!(sel, want, "the block's button names the photos without an entry");
        let first_new = new.iter().find_map(|n| pick.iter().position(|p| p == n)).unwrap();
        assert_eq!(
            a.lib.browse_menu(ids[first_new]),
            Some(library_ui::view_folder_library::BrowseMenu::Add(crate::tr("Auswahl zur Bibliothek hinzufügen …").to_string()))
        );
        let _ = a.lib.menu_external(library_ui::Menu::AddToLibrary, &ctx);
        until(a, frame, "import window", &|a| a.lib.import_test_state().is_some());
        let (mode, photos, mut files) = a.lib.import_test_state().unwrap();
        files.sort();
        assert_eq!(mode, library::card_import::Mode::InPlace, "a folder is added where it is");
        assert_eq!(photos, Some(new.len()), "only the chosen photos are checked");
        assert_eq!(files, want);
        a.lib.import_test_start(&ctx);
        until(a, frame, "import", &|a| a.lib.import_test_done());
        a.lib.import_test_close();
        let marks = pick.iter().all(|n| a.lib.in_library_mark(id_of(a, n)));
        if !marks {
            let deadline = sysdirs::clock::Instant::now() + std::time::Duration::from_secs(20);
            while !pick.iter().all(|n| a.lib.in_library_mark(id_of(a, n))) {
                frame(a);
                assert!(sysdirs::clock::Instant::now() < deadline, "library rows after the import: {} · {:?} · {:?}", a.lib.view_lib_debug(), library_entries(&dir), pick.iter().map(|n| id_of(a, n)).collect::<Vec<_>>());
            }
        }
    };

    a.open_folder_inner(dir.clone());
    until(&mut a, &mut frame, "viewed folder", &|a| a.entries.len() == 12);
    a.tab = Tab::Library;
    frame(&mut a);
    let order = shown(&a);
    assert!(library_entries(&dir).is_empty(), "nothing of the folder is in the library yet");

    // 1. three of twelve
    add_round(&mut a, &mut frame, &["p02.png", "p05.png", "p09.png"], &["p02.png", "p05.png", "p09.png"]);
    assert_eq!(names(&library_entries(&dir)), ["p02.png", "p05.png", "p09.png"], "only the selection became library entries");
    assert_eq!(shown(&a), order, "every photo stays at its place");
    assert_eq!(marked(&a), ["p02.png", "p05.png", "p09.png"], "the ones taken in carry the library mark");
    assert!(id_of(&a, "p02.png") > 0 && id_of(&a, "p03.png") < 0, "a photo taken in is shown with its library row");
    assert!(a.lib.viewed_folder().is_some(), "the folder stays viewed");
    {
        let db = library::db::Db::standard().unwrap();
        assert!(library::manage::is_partial_dir(&db, &dir), "a partly added folder");
    }

    // "Nicht in der Bibliothek": the other nine; "Alle" again
    a.lib.set_view_only_new(true);
    let deadline = sysdirs::clock::Instant::now() + std::time::Duration::from_secs(20);
    while a.entries.len() != 9 {
        frame(&mut a);
        assert!(sysdirs::clock::Instant::now() < deadline, "only new: {:?} · {}", shown(&a), a.lib.view_lib_debug());
    }
    assert!(marked(&a).is_empty());
    a.lib.set_view_only_new(false);
    until(&mut a, &mut frame, "all", &|a| a.entries.len() == 12);

    // one photo, one record: a rating of a photo taken in goes to the library (no sidecar next to it)
    let p05 = id_of(&a, "p05.png");
    let _ = a.lib.rate_images(&[p05], Some(4), None, None);
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    loop {
        let stars: i64 = library::db::Db::standard().unwrap().conn.query_row("SELECT stars FROM image WHERE id = ?1", [p05], |r| r.get(0)).unwrap();
        if stars == 4 {
            break;
        }
        frame(&mut a);
        assert!(sysdirs::clock::Instant::now() < deadline, "rating not in the library");
    }
    assert!(!dir.join("p05.xmp").exists(), "no second state as a sidecar");

    // 2. later: two more (one of the selection is in already): no second entry
    add_round(&mut a, &mut frame, &["p05.png", "p07.png", "p10.png"], &["p07.png", "p10.png"]);
    assert_eq!(names(&library_entries(&dir)), ["p02.png", "p05.png", "p07.png", "p09.png", "p10.png"]);
    assert_eq!(shown(&a), order);
    assert_eq!(marked(&a), ["p02.png", "p05.png", "p07.png", "p09.png", "p10.png"]);

    // the sync takes in nothing else, not even a file that turns up later
    image::RgbImage::from_pixel(48, 32, image::Rgb([5, 5, 5])).save(dir.join("p12.png")).unwrap();
    {
        let db = library::db::Db::standard().unwrap();
        library::reconcile::reconcile(&db, None, &|_| {}).unwrap();
    }
    assert_eq!(library_entries(&dir).len(), 5, "the partly added folder keeps the rest out");

    // deleting a photo of the library in the viewed folder: its entry goes with the file, no missing photo
    let settle = |a: &mut App, frame: &mut dyn FnMut(&mut App), what: &str| {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        let mut started = false;
        while a.confirm_delete {
            started |= a.delete_done_reload;
            frame(a);
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: deletion did not finish");
        }
        assert!(started, "{what}: the question was not answered");
        for _ in 0..5 {
            frame(a);
        }
    };
    let p09 = id_of(&a, "p09.png");
    a.lib.set_active(p09);
    a.lib.set_selection(p09, &[p09]);
    a.request_delete();
    settle(&mut a, &mut frame, "p09");
    assert!(bin.join("p09.png").exists() && !dir.join("p09.png").exists());
    assert_eq!(names(&library_entries(&dir)), ["p02.png", "p05.png", "p07.png", "p10.png"], "the entry went with the file");

    // a viewed photo that got a library entry behind the view's back (the sync of an own root folder): deleting its
    // viewed row takes the entry along instead of leaving a missing photo
    let p11 = id_of(&a, "p11.png");
    assert!(p11 < 0);
    {
        let open = || library::db::Db::standard().map_err(|e| e.to_string());
        let k = library::card_import::scan(&library::db::Db::standard().unwrap(), &dir);
        let opt = library::card_import::Options { mode: library::card_import::Mode::InPlace, source: Some(dir.clone()), files: Some(vec![dir.join("p11.png")]), ..Default::default() };
        let e = library::card_import::run_import(&open, &k, &opt, &|_| Ok(()), &std::sync::atomic::AtomicBool::new(false), &|_| {});
        assert_eq!(e.added, 1, "{e:?}");
    }
    if id_of(&a, "p11.png") == p11 {
        a.lib.set_active(p11);
        a.lib.set_selection(p11, &[p11]);
        a.request_delete();
        settle(&mut a, &mut frame, "p11");
        assert!(!dir.join("p11.png").exists());
        assert!(!library_entries(&dir).iter().any(|(n, _)| n == "p11.png"), "no entry left behind for the deleted viewed photo");
    }
    assert!(library_entries(&dir).iter().all(|(_, s)| *s == 0), "no missing photos: {:?}", library_entries(&dir));

    // "In der Bibliothek zeigen": the photo's library folder, the photo active
    let p07 = id_of(&a, "p07.png");
    a.lib.set_active(p07);
    assert_eq!(a.lib.browse_menu(p07), Some(library_ui::view_folder_library::BrowseMenu::Show));
    let _ = a.lib.menu_external(library_ui::Menu::ShowInLibrary, &ctx);
    frame(&mut a);
    assert_eq!(a.lib.active_image(), Some(p07));

    crate::delete::TEST_CONFIRM.store(false, Ordering::SeqCst);
    *crate::delete::TEST_TRASH.lock().unwrap() = None;
    // the test's root folder out of the (test) library again
    {
        let db = library::db::Db::standard().unwrap();
        let p = format!("{}/", library::nfc(&dir.to_string_lossy()));
        db.conn.execute("DELETE FROM root_folder WHERE path = ?1", [p]).unwrap();
    }
    let _ = sysdirs::vfs::remove_dir_all(&base);
}

/// The user's report: photos selected in a viewed `Downloads` that holds a root folder further down
/// (`graineo testimages/hdr`), "Zur Bibliothek hinzufügen", a new collection, "Hinzufügen": before, nothing came in
/// ("0 Fotos hinzugefügt", the parent of a root folder was refused). Now they come in, in the collection, the message
/// says so in one line; then photos dragged in from two folders (a search in the Finder) come in the same way.
#[test]
fn adding_a_selection_above_a_root_folder_and_a_drop_from_two_folders() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-view-add-nested-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let dir = base.join("Downloads");
    let inner = dir.join("graineo testimages/hdr");
    sysdirs::vfs::create_dir_all(&inner).unwrap();
    for i in 0..6 {
        image::RgbImage::from_pixel(40, 30, image::Rgb([20 + i as u8 * 30, 70, 90])).save(dir.join(format!("d{i}.png"))).unwrap();
    }
    image::RgbImage::from_pixel(40, 30, image::Rgb([1, 2, 3])).save(inner.join("h.png")).unwrap();
    library::reconcile::add_root(&library::db::Db::standard().unwrap(), &inner, &|_| {}).unwrap();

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
    let id_of = |a: &App, name: &str| a.entries.iter().find(|e| e.path.file_name().is_some_and(|n| n == name)).map(|e| e.image).unwrap();
    a.open_folder_inner(dir.clone());
    until(&mut a, &mut frame, "viewed folder", &|a| (0..6).all(|i| a.entries.iter().any(|e| e.path.file_name().is_some_and(|n| n.to_string_lossy() == format!("d{i}.png")))));
    a.tab = Tab::Library;
    frame(&mut a);
    let ids: Vec<i64> = ["d1.png", "d3.png"].iter().map(|n| id_of(&a, n)).collect();
    a.lib.set_selection(ids[0], &ids);
    let _ = a.lib.menu_external(library_ui::Menu::AddToLibrary, &ctx);
    until(&mut a, &mut frame, "import window", &|a| a.lib.import_test_state().is_some());
    let (mode, photos, _) = a.lib.import_test_state().unwrap();
    assert_eq!((mode, photos), (library::card_import::Mode::InPlace, Some(2)));
    a.lib.import_test_collection("Testfotos allgemein");
    a.lib.import_test_start(&ctx);
    until(&mut a, &mut frame, "import", &|a| a.lib.import_test_done());
    assert_eq!(a.lib.import_test_summary().unwrap(), "2 Fotos hinzugefügt · in Sammlung „Testfotos allgemein“");
    a.lib.import_test_close();
    let db = library::db::Db::standard().unwrap();
    for n in ["d1.png", "d3.png"] {
        assert!(db.image_to_path(&dir.join(n)).is_some(), "{n} in the library");
    }
    assert!(db.image_to_path(&dir.join("d2.png")).is_none());
    assert!(db.image_to_path(&inner.join("h.png")).is_some(), "the root folder below stays");
    let in_collection: i64 = db.conn.query_row("SELECT count(*) FROM collection_image ci JOIN collection c ON c.id = ci.collection WHERE c.name = 'Testfotos allgemein'", [], |r| r.get(0)).unwrap_or(-1);
    assert_eq!(in_collection, 2);

    // a drop of photos from two folders
    let x = base.join("Suche/X");
    let y = base.join("Suche/tief/Y");
    sysdirs::vfs::create_dir_all(&x).unwrap();
    sysdirs::vfs::create_dir_all(&y).unwrap();
    for (d, n, c) in [(&x, "x1.png", 5u8), (&x, "x2.png", 6), (&y, "y1.png", 7)] {
        image::RgbImage::from_pixel(36, 30, image::Rgb([c, c * 9, 200])).save(d.join(n)).unwrap();
    }
    assert!(a.lib.import_store(&ctx, &[x.join("x1.png"), y.join("y1.png")]));
    until(&mut a, &mut frame, "import window after the drop", &|a| a.lib.import_test_state().is_some_and(|s| s.1 == Some(2)));
    a.lib.import_test_start(&ctx);
    until(&mut a, &mut frame, "import of the drop", &|a| a.lib.import_test_done());
    assert_eq!(a.lib.import_test_summary().unwrap(), "2 Fotos hinzugefügt");
    a.lib.import_test_close();
    let db = library::db::Db::standard().unwrap();
    assert!(db.image_to_path(&x.join("x1.png")).is_some() && db.image_to_path(&y.join("y1.png")).is_some());
    assert!(db.image_to_path(&x.join("x2.png")).is_none(), "only the dropped photos");
    library::reconcile::reconcile(&db, None, &|_| {}).unwrap();
    assert!(db.image_to_path(&x.join("x2.png")).is_none() && db.image_to_path(&dir.join("d2.png")).is_none(), "the sync takes nothing else in");
    // a whole folder dropped (also the Dock / "Öffnen mit": the same way in)
    let whole = base.join("Ganz");
    sysdirs::vfs::create_dir_all(whole.join("Unter")).unwrap();
    for (d, n, c) in [(&whole, "g1.png", 40u8), (&whole.join("Unter"), "u1.png", 41)] {
        image::RgbImage::from_pixel(34, 30, image::Rgb([c, 9, c])).save(d.join(n)).unwrap();
    }
    assert!(a.lib.import_store(&ctx, std::slice::from_ref(&whole)));
    until(&mut a, &mut frame, "import window after the folder drop", &|a| a.lib.import_test_state().is_some());
    a.lib.import_test_collection("Ganz");
    a.lib.import_test_start(&ctx);
    until(&mut a, &mut frame, "import of the folder", &|a| a.lib.import_test_done());
    // a folder added is whole, with its subfolders (folder model F1)
    assert_eq!(a.lib.import_test_summary().unwrap(), "2 Fotos hinzugefügt · in Sammlung „Ganz“");
    a.lib.import_test_close();
    let db = library::db::Db::standard().unwrap();
    assert!(db.image_to_path(&whole.join("g1.png")).is_some() && db.image_to_path(&whole.join("Unter/u1.png")).is_some());
    library::reconcile::reconcile(&db, None, &|_| {}).unwrap();
    assert!(db.image_to_path(&whole.join("Unter/u1.png")).is_some(), "still in after a sync");
    // the test's root folders out of the (test) library again
    let p = format!("{}/", library::nfc(&base.to_string_lossy()));
    db.conn.execute("DELETE FROM root_folder WHERE substr(path, 1, length(?1)) = ?1", [p]).unwrap();
    let _ = sysdirs::vfs::remove_dir_all(&base);
}

/// Photos dragged from two subfolders of a folder (and a third folder dropped with them): the import takes exactly
/// these photos and that folder, never the loose photos of the common folder (before, its check was on by default and
/// all its photos came along), and nothing of the drop is lost.
#[test]
fn drop_from_subfolders_takes_only_the_drop() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-drop-sub-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let px = |p: &Path, i: u8| image::RgbImage::from_pixel(40 + i as u32, 30, image::Rgb([i * 20, 90, 50])).save(p).unwrap();
    for (d, n) in [("", "loose1.png"), ("", "loose2.png"), ("A", "a1.png"), ("A", "a2.png"), ("B", "b1.png"), ("C", "c1.png"), ("C", "c2.png")] {
        sysdirs::vfs::create_dir_all(base.join(d)).unwrap();
        px(&base.join(d).join(n), n.len() as u8 + d.len() as u8 * 3 + n.as_bytes()[1]);
    }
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
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    };
    let drop = [base.join("A/a1.png"), base.join("B/b1.png"), base.join("C")];
    assert!(a.lib.import_store(&ctx, &drop));
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    let mut state = None;
    while sysdirs::clock::Instant::now() < deadline {
        frame(&mut a);
        // the tree checks the wanted folders as it reaches them: wait until C's photos are in
        if let Some((_, _, files)) = a.lib.import_test_state() {
            if files.iter().any(|f| f.ends_with("C/c2.png")) {
                state = Some(files);
                break;
            }
        }
    }
    let mut files = state.expect("import window with the drop");
    files.sort();
    let want: Vec<PathBuf> = ["A/a1.png", "B/b1.png", "C/c1.png", "C/c2.png"].iter().map(|r| base.join(r)).collect();
    assert_eq!(files, want, "exactly the drop: no loose photo of the common folder, a2 not");
    a.lib.import_test_close();
    let _ = sysdirs::vfs::remove_dir_all(&base);
}

/// The real left panel retains the viewed-folder card across a source change, until closed.
#[test]
fn viewed_folder_card_survives_source_change() {
    assert!(crate::test_data_guard::own_data());
    let _lock = crate::ui_test::app_lock();
    let dir = sysdirs::temp_dir().join(format!("graineo-view-card-{}", sysdirs::process::id()));
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    image::RgbImage::from_pixel(8, 8, image::Rgb([20, 40, 60])).save(dir.join("one.png")).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc);
    app.open_folder_inner(dir.clone());
    app.tab = Tab::Library;
    let mut time = 0.0;
    let mut frame = |app: &mut App, events| {
        time += 0.1;
        let mut input = egui::RawInput { time: Some(time), focused: true, events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        app.raw_input_hook(&ctx, &mut input);
        let out = crate::ui_test::run(&ctx, input, |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()));
        app.handle_results(&ctx);
        app.sync_source(false);
        out
    };
    for _ in 0..5 { frame(&mut app, vec![]); }
    assert_eq!(ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("test-open-folder-active"))), Some(true));
    app.lib.test_show_all();
    let out = frame(&mut app, vec![]);
    assert!(app.lib.open_viewed_folder().is_some());
    assert_eq!(ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("test-open-folder-active"))), Some(false));
    assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains(&dir.file_name().unwrap().to_string_lossy().to_string()))));
    let pos = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("open-folder-close-rect"))).unwrap().center();
    let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(&mut app, vec![egui::Event::PointerMoved(pos), press(true)]);
    frame(&mut app, vec![press(false)]);
    assert!(app.lib.open_viewed_folder().is_none());
}
