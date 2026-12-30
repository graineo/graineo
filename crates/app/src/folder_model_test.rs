//! Folder model in the whole `App`: every way a folder comes into the library, seen in
//! FOLDERS. Each step checks what the user sees: the folder in the tree at its real place (once), selected and expanded
//! after adding, the mark of a selection, the numbers, "Zuletzt importiert", no photo twice, nothing lost.
//!
//! Ways: "+" (real click on the "+", the system dialog answered by the test hook), a new subfolder found by the sync,
//! a selection from "Ansehen" through the import window (twice), "+" on that selection (question with numbers: no, then
//! yes), "+" on a folder whose photos are elsewhere in the library already (line with "Zeigen"), the import window
//! copying and moving into a folder of the library, removing a folder (it stays out), "Nicht in der Bibliothek →
//! Aufnehmen", moving a photo into a folder taken out of the library, a root folder on a drive that is not connected.
//!
//! Needs `GRAINEO_DATA_DIR`. Synthetic photos in a temporary folder.

use super::{Dialog, LibraryView, Source};
use crate::*;
use eframe::App as _;
use std::path::{Path, PathBuf};

fn png(p: &Path, shade: u8) {
    sysdirs::vfs::create_dir_all(p.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(40 + shade as u32 % 7, 30, image::Rgb([shade, 90, 255 - shade])).save(p).unwrap();
}

/// Present photos of the library at or below `dir`, relative to it, sorted; and all entries (any state) there.
fn in_library(dir: &Path) -> (Vec<String>, usize) {
    let db = library::db::Db::standard().unwrap();
    let top = format!("{}/", library::nfc(&dir.to_string_lossy()));
    let mut st = db.conn.prepare("SELECT s.path || o.path || d.name, d.status FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root").unwrap();
    let all: Vec<(String, i64)> = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).unwrap().map(|r| r.unwrap()).filter(|(p, _)| p.starts_with(&top)).collect();
    let mut v: Vec<String> = all.iter().filter(|(_, s)| *s == 0).map(|(p, _)| p[top.len()..].to_string()).collect();
    v.sort();
    (v, all.len())
}

/// Every path at most once in the library.
fn no_twice(dir: &Path) {
    let db = library::db::Db::standard().unwrap();
    let top = format!("{}/", library::nfc(&dir.to_string_lossy()));
    let mut st = db.conn.prepare("SELECT s.path || o.path || d.name FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root").unwrap();
    let mut all: Vec<String> = st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).filter(|p| p.starts_with(&top)).collect();
    let n = all.len();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), n, "a photo twice in the library");
}

/// Names of the photos of "Zuletzt importiert" (the last import run) below `dir`.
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

/// The node of the folder at absolute path `dir` (member of the library), and how often it is in the tree.
fn node_at(b: &LibraryView, dir: &Path) -> (Option<usize>, usize) {
    let want = format!("{}/", library::nfc(&dir.to_string_lossy()));
    let hits: Vec<usize> = (0..b.nodes.len())
        .filter(|&i| {
            let k = &b.nodes[i];
            !k.group && !k.disk_only && b.roots.iter().find(|r| r.id == k.root).is_some_and(|r| format!("{}{}", r.path, k.path) == want)
        })
        .collect();
    (hits.first().copied(), hits.len())
}

/// Is node `i` reachable from the top rows of FOLDERS (drawn when its parents are expanded)?
fn in_tree(b: &LibraryView, i: usize) -> bool {
    let tops: Vec<usize> = b.volumes.iter().flat_map(|v| v.rows.iter().copied()).collect();
    let mut at = Some(i);
    while let Some(k) = at {
        if tops.contains(&k) {
            return true;
        }
        at = b.nodes[k].parent;
    }
    false
}

fn outcome(b: &LibraryView) -> Option<(String, String, Vec<String>)> {
    match b.dialog.as_ref()? {
        Dialog::Outcome { title, summary, rows, .. } => Some((title.clone(), summary.clone(), rows.clone())),
        Dialog::Error(e) => Some((String::new(), e.clone(), Vec::new())),
        _ => None,
    }
}

#[test]
fn every_way_into_the_folder_model() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-folder-model-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let fotos = base.join("Fotos");
    let downloads = base.join("Downloads");
    let card = base.join("Karte");
    let bin = base.join("trash");
    sysdirs::vfs::create_dir_all(&bin).unwrap();
    for (i, n) in ["2024/a1.png", "2024/a2.png", "2025/b1.png"].iter().enumerate() {
        png(&fotos.join(n), 10 + i as u8 * 20);
    }
    for i in 0..5 {
        png(&downloads.join(format!("x{i}.png")), 100 + i * 9);
    }
    png(&downloads.join("Ordner/y1.png"), 160);
    for i in 0..2 {
        png(&card.join(format!("c{i}.png")), 200 + i * 5);
    }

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
        let t0 = sysdirs::clock::Instant::now();
        let deadline = t0 + crate::ui_test::WAIT;
        while !done(a) {
            frame(a);
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: timeout");
        }
        // slow steps in the output of a failing run (which wait was long: the question after "+" under load)
        if t0.elapsed() > std::time::Duration::from_secs(2) {
            eprintln!("step {what}: {} ms", t0.elapsed().as_millis());
        }
        for _ in 0..3 {
            frame(a);
        }
    };
    let idle = |a: &App| !a.lib.work.lock().unwrap().running && a.lib.queued_folders.is_empty();
    // a real click on the "+" of FOLDERS, the system dialog answering `dir`
    let plus = |a: &mut App, frame: &mut dyn FnMut(&mut App), dir: &Path| {
        *crate::file_dialog::TEST_ANSWER.lock().unwrap() = Some(dir.to_path_buf());
        events.borrow_mut().push(egui::Event::PointerMoved(egui::pos2(700.0, 600.0)));
        for _ in 0..10 {
            frame(a);
        }
        // click where the "+" stands now: a library reload arriving between reading its place and the click moves the
        // tree above it (FOLDERS header lower or higher), and the click went beside it – slower under load. So: the
        // library idle and the "+" at the same place in two frames in a row
        let at = || ctx.read_response(egui::Id::unique(("lr-section-local", "library-folders")).with("head-plus")).expect("the + of FOLDERS is drawn").rect;
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        let taken = || crate::file_dialog::TEST_ANSWER.lock().unwrap().is_none();
        while !taken() {
            let mut last = at();
            loop {
                frame(a);
                let now = at();
                if now == last && idle(a) {
                    break;
                }
                last = now;
                assert!(sysdirs::clock::Instant::now() < deadline, "the + of FOLDERS does not stand still");
            }
            let pos = last.center();
            events.borrow_mut().extend([egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
            frame(a);
            let pressed = at();
            events.borrow_mut().push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
            frame(a);
            let released = at();
            // the click opened the folder dialog (it took the answer)
            for _ in 0..20 {
                if !taken() {
                    frame(a);
                }
            }
            if !taken() {
                // only a "+" that moved away under the pointer (a reload arrived in these two frames) is clicked again
                assert!(!pressed.contains(pos) || !released.contains(pos), "the click on + at {pos:?} did nothing: it stood at {last:?}, {pressed:?}, {released:?}; dialog open {}", a.lib.dialog.is_some());
                eprintln!("the + of FOLDERS moved under the click: {last:?} -> {pressed:?} -> {released:?}");
            }
        }
    };
    // the import window with a folder as source: mode, target, chosen photos (None: all), "Hinzufügen"/"Kopieren"/…
    let import = |a: &mut App, frame: &mut dyn FnMut(&mut App), src: &Path, mode: library::card_import::Mode, target: Option<PathBuf>| {
        a.lib.import_test_open(&ctx, src.to_path_buf());
        for _ in 0..40 {
            frame(a);
        }
        eprintln!("import window: {}", a.lib.import_test_debug());
        until(a, frame, "import window read", &|a| a.lib.import_test_state().is_some());
        a.lib.import_test_mode(mode, target);
        a.lib.import_test_start(&ctx);
        until(a, frame, "import done", &|a| a.lib.import_test_done());
        a.lib.import_test_close();
        until(a, frame, "library loaded after the import", &|a| idle(a));
    };

    a.tab = Tab::Library;
    until(&mut a, &mut frame, "start jobs finished", &|a| idle(a) && !a.lib.first_loading());

    // 1. "+" on a new folder: whole, with its subfolders; at its place in the tree, selected, expanded; an import
    plus(&mut a, &mut frame, &fotos);
    until(&mut a, &mut frame, "result of +", &|a| outcome(&a.lib).is_some());
    assert_eq!(outcome(&a.lib).unwrap().0, crate::tr("Ordner hinzugefügt"));
    a.lib.dialog = None;
    until(&mut a, &mut frame, "folder in the tree", &|a| node_at(&a.lib, &fotos).0.is_some_and(|i| in_tree(&a.lib, i)));
    let (fotos_node, n) = node_at(&a.lib, &fotos);
    let fotos_node = fotos_node.unwrap();
    assert_eq!(n, 1, "once in the tree");
    let fotos_root = a.lib.nodes[fotos_node].root;
    assert_eq!(a.lib.nodes[fotos_node].count, 3);
    until(&mut a, &mut frame, "selected", &|a| a.lib.source == Source::Folder(fotos_root, String::new()));
    assert!(a.lib.open_folders.contains(&(fotos_root, String::new())), "expanded");
    assert_eq!(last_import(&a.lib, &fotos), ["2024/a1.png", "2024/a2.png", "2025/b1.png"], "\"+\" counts as an import");
    let run_plus = a.lib.last_run;

    // 2. the sync finds a new subfolder: it comes in (whole folder), shows in the tree, is no import
    png(&fotos.join("2026/c1.png"), 70);
    a.lib.start_job(&ctx, "sync", None);
    until(&mut a, &mut frame, "sync", &|a| in_library(&fotos).0.contains(&"2026/c1.png".to_string()) && idle(a));
    until(&mut a, &mut frame, "new subfolder in the tree", &|a| node_at(&a.lib, &fotos.join("2026")).0.is_some());
    assert!(in_tree(&a.lib, node_at(&a.lib, &fotos.join("2026")).0.unwrap()));
    assert_eq!(a.lib.last_run, run_plus, "the silent sync is no import");

    // 3. a selection from "Ansehen" through the import window: Downloads a selection, marked in the tree; an import
    a.open_folder_inner(downloads.clone());
    a.tab = Tab::Library;
    until(&mut a, &mut frame, "viewed folder", &|a| a.lib.viewed_folder().is_some() && a.entries.iter().filter(|e| e.path.parent() == Some(downloads.as_path())).count() == 5);
    let pick = |a: &mut App, frame: &mut dyn FnMut(&mut App), names: &[&str]| {
        eprintln!("pick {names:?}: viewed {:?}, entries {:?}", a.lib.viewed_folder(), a.entries.iter().map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>());
        until(a, frame, "photos to pick listed", &|a| names.iter().all(|n| a.entries.iter().any(|e| e.path.file_name().is_some_and(|f| f == *n))));
        let ids: Vec<i64> = names.iter().map(|n| a.entries.iter().find(|e| e.path.file_name().is_some_and(|f| f == *n)).map(|e| e.image).unwrap_or_else(|| panic!("{n} not in {:?}", a.entries.iter().map(|e| &e.path).collect::<Vec<_>>()))).collect();
        a.lib.set_selection(ids[0], &ids);
        let _ = a.lib.menu_external(super::Menu::AddToLibrary, &ctx);
        until(a, frame, "import window", &|a| a.lib.import_test_state().is_some());
        assert_eq!(a.lib.import_test_state().unwrap().1, Some(names.len()), "only the chosen photos");
        a.lib.import_test_start(&ctx);
        until(a, frame, "import", &|a| a.lib.import_test_done());
        a.lib.import_test_close();
        until(a, frame, "loaded", &|a| idle(a));
    };
    pick(&mut a, &mut frame, &["x0.png", "x1.png"]);
    until(&mut a, &mut frame, "selection in the library", &|a| last_import(&a.lib, &downloads) == ["x0.png", "x1.png"]);
    until(&mut a, &mut frame, "Downloads marked as a selection", &|a| node_at(&a.lib, &downloads).0.is_some_and(|i| a.lib.nodes[i].selection && in_tree(&a.lib, i)));
    // a second round counts as an import too (it ran as a silent sync before)
    pick(&mut a, &mut frame, &["x2.png"]);
    until(&mut a, &mut frame, "second round is the last import", &|a| last_import(&a.lib, &downloads) == ["x2.png"]);
    assert_eq!(in_library(&downloads).0, ["x0.png", "x1.png", "x2.png"]);

    // 4. "+" on the selection: first the question with the numbers – "Abbrechen" changes nothing, "Aufnehmen" takes in all
    a.lib.set_source(Source::All);
    plus(&mut a, &mut frame, &downloads);
    {
        // the question comes after the count in the background; on a timeout say what is missing
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.lib.whole_question().is_none() {
            frame(&mut a);
            assert!(sysdirs::clock::Instant::now() < deadline, "question: timeout (count running {}, dialog open {}, library job running {}, queued folders {})", a.lib.whole_counting(), a.lib.dialog.is_some(), a.lib.work.lock().unwrap().running, a.lib.queued_folders.len());
        }
    }
    let (_, p) = a.lib.whole_question().unwrap();
    assert_eq!((p.photos, p.folders), (3, 2), "x3, x4 and Ordner/y1 in two folders");
    a.lib.answer_whole(false);
    // Wait for the actual background jobs, not a fixed number of frames: under load they can still be running.
    until(&mut a, &mut frame, "idle after cancelling", &|a| idle(a));
    assert!(outcome(&a.lib).is_none());
    assert_eq!(in_library(&downloads).0.len(), 3, "nothing taken in after \"Abbrechen\"");
    plus(&mut a, &mut frame, &downloads);
    until(&mut a, &mut frame, "question again", &|a| a.lib.whole_question().is_some());
    a.lib.answer_whole(true);
    until(&mut a, &mut frame, "result", &|a| outcome(&a.lib).is_some());
    a.lib.dialog = None;
    assert_eq!(in_library(&downloads).0, ["Ordner/y1.png", "x0.png", "x1.png", "x2.png", "x3.png", "x4.png"]);
    until(&mut a, &mut frame, "Downloads whole in the tree", &|a| node_at(&a.lib, &downloads).0.is_some_and(|i| !a.lib.nodes[i].selection));
    assert_eq!(last_import(&a.lib, &downloads), ["Ordner/y1.png", "x3.png", "x4.png"]);

    // 5. "+" on a folder whose content is in the library elsewhere: taken in all the same, one line with "Zeigen"
    let copies = base.join("Kopien");
    sysdirs::vfs::create_dir_all(&copies).unwrap();
    sysdirs::vfs::copy(fotos.join("2024/a1.png"), copies.join("a1 Kopie.png")).unwrap();
    png(&copies.join("eigen.png"), 33);
    plus(&mut a, &mut frame, &copies);
    until(&mut a, &mut frame, "result with twins", &|a| outcome(&a.lib).is_some());
    let (_, summary, rows) = outcome(&a.lib).unwrap();
    assert!(summary.starts_with('2'), "{summary}");
    assert!(rows.iter().any(|r| r == &crate::trf!("{a} schon an anderer Stelle in der Bibliothek", a = crate::dialog::count(1, crate::tr("Foto ist"), crate::tr("Fotos sind")))), "{rows:?}");
    assert_eq!(a.lib.whole.twins.len(), 2, "the new photo and its twin, for \"Zeigen\"");
    let twins = std::mem::take(&mut a.lib.whole.twins);
    a.lib.show_twins(twins.clone());
    assert_eq!(a.lib.source, Source::Duplicates);
    assert_eq!(a.lib.dupes.only, Some(twins.into_iter().collect()));
    a.lib.dupes_only(None);
    a.lib.set_source(Source::All);

    // 6. the import window copying and moving into a folder of the library: the copies are an import, in the tree
    let target = fotos.join("Import");
    import(&mut a, &mut frame, &card, library::card_import::Mode::CopyFiles, Some(target.clone()));
    assert_eq!(in_library(&target).0, ["c0.png", "c1.png"]);
    assert_eq!(last_import(&a.lib, &target), ["c0.png", "c1.png"], "a copy into a folder of the library is an import");
    until(&mut a, &mut frame, "copies in the tree", &|a| node_at(&a.lib, &target).0.is_some_and(|i| in_tree(&a.lib, i)));
    let card2 = base.join("Karte2");
    png(&card2.join("m0.png"), 222);
    *crate::delete::TEST_TRASH.lock().unwrap() = Some(bin.clone());
    let moved = fotos.join("Verschoben");
    import(&mut a, &mut frame, &card2, library::card_import::Mode::MoveFiles, Some(moved.clone()));
    *crate::delete::TEST_TRASH.lock().unwrap() = None;
    assert_eq!(in_library(&moved).0, ["m0.png"]);
    assert_eq!(last_import(&a.lib, &moved), ["m0.png"]);

    // 7. removing a folder: it stays out, also after syncs; "Nicht in der Bibliothek → Aufnehmen" brings it back as an import
    {
        let db = library::db::Db::standard().unwrap();
        library::manage::remove_folder(&db, fotos_root, "2025/").unwrap();
    }
    a.lib.reload();
    a.lib.start_job(&ctx, "sync", None);
    until(&mut a, &mut frame, "sync after removing", &|a| idle(a));
    a.lib.start_job(&ctx, "sync", None);
    until(&mut a, &mut frame, "second sync", &|a| idle(a) && node_at(&a.lib, &fotos.join("2025")).0.is_none());
    assert!(!in_library(&fotos).0.contains(&"2025/b1.png".to_string()), "removed stays removed");
    let entry = library::not_in_catalog::Entry {
        root: fotos_root,
        root_path: format!("{}/", library::nfc(&fotos.to_string_lossy())),
        rel: "2025/".into(),
        count: 1,
        bytes: 0,
        formats: Vec::new(),
        reason: library::not_in_catalog::Reason::NewInOwnRoot,
        hint: None,
        known: 0,
    };
    a.lib.add_not_in_catalog(&ctx, vec![entry]);
    until(&mut a, &mut frame, "taken in again", &|a| in_library(&fotos).0.contains(&"2025/b1.png".to_string()) && last_import(&a.lib, &fotos) == ["2025/b1.png"]);

    // 8. moving a photo into a folder taken out of the library: only that photo comes in (a selection), not the folder
    png(&fotos.join("Archiv/alt.png"), 44);
    png(&fotos.join("Archiv/tief/alt2.png"), 45);
    {
        let db = library::db::Db::standard().unwrap();
        library::reconcile::reconcile(&db, None, &|_| {}).unwrap();
        library::manage::remove_folder(&db, fotos_root, "Archiv/").unwrap();
        let file = db.conn.query_row("SELECT d.id FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND o.path = '2024/' AND d.name = 'a2.png'", [fotos_root], |r| r.get::<_, i64>(0)).unwrap();
        let mut op = library::relocate::plan_files(&db, &[file], &fotos.join("Archiv"), None).unwrap();
        library::relocate::execute_with(&db, &mut op, None, &mut |_, _| {}, &crate::move_folder_ui::dispose).unwrap();
        library::reconcile::reconcile(&db, None, &|_| {}).unwrap();
    }
    let archive: Vec<String> = in_library(&fotos).0.into_iter().filter(|p| p.starts_with("Archiv/")).collect();
    assert_eq!(archive, ["Archiv/a2.png"], "only the moved photo");

    // 9. a root folder on a drive that is not connected: its own volume heading "not connected", photos kept
    let gone = "/Volumes/graineo-test-gone-drive/Bilder/";
    {
        let db = library::db::Db::standard().unwrap();
        let id = db.create_root(gone, "Bilder", "own", None).unwrap();
        let o = db.create_folder(id, "", None).unwrap();
        db.conn.execute("INSERT INTO file(folder, name, format, size) VALUES(?1, 'weg.jpg', 'JPG', 10)", [o]).unwrap();
        let f = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO image(file) VALUES(?1)", [f]).unwrap();
    }
    // a job started before the root folder was entered (sync after a change in a watched folder) would not know it,
    // and a second one is refused while it runs: wait for it first. Any job starting after this line reads the root.
    until(&mut a, &mut frame, "jobs before the drive", &|a| idle(a));
    a.lib.start_job(&ctx, "sync", None);
    until(&mut a, &mut frame, "sync with the drive missing", &|a| idle(a));
    for _ in 0..30 {
        frame(&mut a);
    }
    eprintln!("volumes: {:?} offline roots {:?}", a.lib.volumes.iter().map(|v| (&v.name, v.offline, v.rows.len())).collect::<Vec<_>>(), a.lib.offline_roots);
    until(&mut a, &mut frame, "offline volume shown", &|a| idle(a) && a.lib.volumes.iter().any(|v| v.name == "graineo-test-gone-drive" && v.offline));
    {
        let db = library::db::Db::standard().unwrap();
        let state: i64 = db.conn.query_row("SELECT d.status FROM file d WHERE d.name = 'weg.jpg'", [], |r| r.get(0)).unwrap();
        assert_eq!(state, 2, "volume missing, not lost");
        db.conn.execute("DELETE FROM root_folder WHERE path = ?1", [gone]).unwrap();
    }

    // everything once, nothing lost
    no_twice(&base);
    let (present, all) = in_library(&base);
    assert_eq!(present.len(), all, "nothing missing: {present:?}");
    assert_eq!(present.len(), 3 + 1 + 6 + 2 + 2 + 1, "{present:?}");
    {
        let db = library::db::Db::standard().unwrap();
        for p in [&fotos, &downloads, &copies] {
            db.conn.execute("DELETE FROM root_folder WHERE path = ?1", [format!("{}/", library::nfc(&p.to_string_lossy()))]).unwrap();
        }
    }
    let _ = sysdirs::vfs::remove_dir_all(&base);
}

/// A job that ended between `check_work` and the start of the next one (an automatic sync in the same frame): its result
/// is still reported. Before, the new job overwrote it: no window after "+" and no reload of the grid.
#[test]
fn the_next_job_keeps_an_unread_result() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let ctx = egui::Context::default();
    let mut a = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    let wait = |a: &App| {
        while a.lib.work.lock().unwrap().running {
            assert!(sysdirs::clock::Instant::now() < deadline, "job still running");
            sysdirs::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    wait(&a);
    while a.lib.check_work().is_some() {}
    a.lib.dialog = None;
    let dir = sysdirs::temp_dir().join("graineo-unread-result");
    *a.lib.work.lock().unwrap() = super::Work { kind: "folder", outcome: Some(Err("test reason".into())), ..Default::default() };
    a.lib.start_job(&ctx, "sync", Some(dir.clone()));
    wait(&a);
    // a second start before anything was read
    a.lib.start_job(&ctx, "sync", Some(dir));
    a.lib.check_work();
    assert!(outcome(&a.lib).is_some_and(|(_, text, _)| text.contains("test reason")), "the result of \"+\" is shown");
    wait(&a);
    a.lib.dialog = None;
    for _ in 0..3 {
        a.lib.check_work();
    }
    assert!(outcome(&a.lib).is_none(), "each result once");
    assert!(a.lib.work.lock().unwrap().unread.is_empty());
}
