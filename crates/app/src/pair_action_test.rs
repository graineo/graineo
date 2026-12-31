//! RAW+JPEG pairs in the actions on files, in the whole `App`: a closed pair is
//! deleted, moved to the Trash, removed from the library and moved as a whole, whichever version its tile shows; of an
//! opened pair only the halves marked (a move keeps the pair together). The question names the two files.
//!
//! Needs `GRAINEO_DATA_DIR`. A root folder of its own in the temp folder; empty files stand in for the photos; deleted
//! files go to a test folder instead of the system Trash.

use super::*;
use eframe::App as _;
use std::sync::atomic::Ordering;

struct Shot {
    raw: i64,
    jpg: i64,
}

#[test]
fn pairs_go_whole_when_closed_and_by_halves_when_opened() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-pair-actions-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let dir = base.join("fotos");
    let bin = base.join("trash");
    let target = base.join("ziel");
    for d in [&dir, &bin, &target] {
        sysdirs::vfs::create_dir_all(d).unwrap();
    }
    // the library: seven RAW+JPEG shots and one JPEG of its own
    let (shots, single) = {
        let db = Db::standard().unwrap();
        // the library of the test process is shared: start from an empty one, whatever other tests left behind
        for t in ["image", "file", "folder", "root_folder"] {
            db.conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        let root = db.create_root(&format!("{}/", library::nfc(&base.to_string_lossy())), "pairs", "own", None).unwrap();
        let folder = db.create_folder(root, "fotos/", None).unwrap();
        // files and rows appear in one step: the sync of another test on the shared library would enter the files first
        db.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let mut second = 0;
        let mut add = |name: &str, format: &str| -> i64 {
            sysdirs::vfs::write(dir.join(name), b"").unwrap();
            second += 1;
            let capture = format!("2026-12-05T10:00:{:02}", second / 2);
            db.conn
                .execute(
                    &format!(
                        "INSERT INTO file(folder, name, format, capture_time, width, height, size, mtime, exif, text_read, xmp_read)
                         VALUES({folder}, '{name}', '{format}', '{capture}', 3000, 2000, 1, 1, 1, 1, 1)"
                    ),
                    [],
                )
                .unwrap();
            let file = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
            db.conn.last_insert_rowid()
        };
        let shots: Vec<Shot> = ["A", "B", "C", "D", "E", "F", "G"].iter().map(|n| Shot { raw: add(&format!("{n}.RAF"), "RAF"), jpg: add(&format!("{n}.JPG"), "JPG") }).collect();
        let single = add("H.JPG", "JPG");
        db.conn.execute_batch("COMMIT").unwrap();
        (shots, single)
    };
    *crate::delete::TEST_TRASH.lock().unwrap() = Some(bin.clone());
    crate::delete::TEST_CONFIRM.store(true, Ordering::SeqCst);

    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut a = crate::App::new(&cc);
    let mut time = 10.0;
    let mut frame = |a: &mut crate::App| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    };
    let until = |a: &mut crate::App, frame: &mut dyn FnMut(&mut crate::App), what: &str, done: &dyn Fn(&crate::App) -> bool| {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while !done(a) {
            frame(a);
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: timed out");
        }
        for _ in 0..3 {
            frame(a);
        }
    };
    // delete through the real way (Del in the grid): the question is answered by the test switch
    let delete = |a: &mut crate::App, frame: &mut dyn FnMut(&mut crate::App), active: i64, picked: &[i64], what: &str| -> Vec<String> {
        a.lib.set_selection(active, picked);
        a.sync_source(true);
        frame(a);
        a.request_delete();
        assert!(a.confirm_delete, "{what}: no question");
        // the question as planned: its pair lines
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        let mut lines = None;
        while a.confirm_delete {
            if lines.is_none() {
                lines = crate::delete::planned().map(|p| p.pair_note.into_iter().collect());
            }
            frame(a);
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: deletion did not finish");
        }
        for _ in 0..5 {
            frame(a);
        }
        lines.unwrap_or_default()
    };
    let in_db = |image: i64| Db::standard().unwrap().conn.query_row("SELECT count(*) FROM image WHERE id = ?1", [image], |r| r.get::<_, i64>(0)).unwrap() == 1;
    let gone = |name: &str| !dir.join(name).exists() && bin.join(name).exists();
    let kept = |name: &str| dir.join(name).exists() && !bin.join(name).exists();

    a.tab = crate::Tab::Library;
    a.lib.set_source(Source::All);
    a.lib.reload();
    until(&mut a, &mut frame, "library loaded", &|a| shots.iter().all(|s| a.lib.index.contains_key(&s.raw) && a.lib.index.contains_key(&s.jpg)));
    assert!(a.lib.stack, "RAW+JPEG together (default)");

    // 1. closed pair, RAW shown: both files
    let lines = delete(&mut a, &mut frame, shots[0].raw, &[], "A");
    assert_eq!(lines, vec![crate::tr("RAW und Kamera-JPEG").to_string()]);
    assert!(gone("A.RAF") && gone("A.JPG"), "A: both files in the (test) trash");
    assert!(!in_db(shots[0].raw) && !in_db(shots[0].jpg), "A: both entries removed");

    // 2. closed pair, JPEG shown (the case of the report: the RAW stayed alone)
    let mut acts = Vec::new();
    a.lib.pair_set(&[shots[1].raw], library::pair_version::Shown::Jpeg, &mut acts);
    a.lib.refilter = true;
    a.lib.apply_filter();
    a.sync_source(true);
    frame(&mut a);
    assert!(a.entries.iter().any(|e| e.image == shots[1].jpg) && !a.entries.iter().any(|e| e.image == shots[1].raw), "B shows its JPEG");
    delete(&mut a, &mut frame, shots[1].jpg, &[], "B");
    assert!(gone("B.RAF") && gone("B.JPG"), "B: the shown JPEG takes its RAW along");
    assert!(!in_db(shots[1].raw) && !in_db(shots[1].jpg));

    // 3. opened pair: only the JPEG half marked → only the JPEG; the RAW stays
    a.lib.pair.open.insert(shots[2].raw);
    a.lib.refilter = true;
    a.lib.apply_filter();
    let lines = delete(&mut a, &mut frame, shots[2].jpg, &[], "C");
    assert_eq!(lines, vec![crate::tr("nur das Kamera-JPEG, das RAW bleibt").to_string()]);
    assert!(gone("C.JPG") && kept("C.RAF"), "C: one half");
    assert!(in_db(shots[2].raw) && !in_db(shots[2].jpg));

    // 4. opened pair: only the RAW half → the camera JPEG is not taken along (although "Kamera-JPEGs mitlöschen" is on)
    assert!(a.delete_jpegs);
    a.lib.pair.open.insert(shots[3].raw);
    a.lib.refilter = true;
    a.lib.apply_filter();
    let lines = delete(&mut a, &mut frame, shots[3].raw, &[], "D");
    assert_eq!(lines, vec![crate::tr("nur das RAW, das Kamera-JPEG bleibt").to_string()]);
    assert!(gone("D.RAF") && kept("D.JPG"), "D: one half");
    assert!(!in_db(shots[3].raw) && in_db(shots[3].jpg));

    // 5. multiple selection: two closed pairs and a JPEG of its own
    let lines = delete(&mut a, &mut frame, shots[4].raw, &[shots[4].raw, shots[5].raw, single], "E+F+H");
    assert_eq!(lines, vec![crate::trf!("{n} RAW+JPEG-Paare", n = 2)]);
    for n in ["E.RAF", "E.JPG", "F.RAF", "F.JPG", "H.JPG"] {
        assert!(gone(n), "{n}");
    }

    // 6. remove from the library (context menu, real way): the question carries both files, ⌘Z brings both back
    a.lib.set_selection(shots[6].raw, &[]);
    let mut acts = Vec::new();
    a.lib.menu(Menu::RemoveFromLibrary, &ctx, &mut acts);
    let (images, pictures, pairs) = match &a.lib.manage.ask {
        Some(library_manage::Ask::RemovePhotos { images, pictures, pairs, .. }) => (images.clone(), *pictures, pairs.clone()),
        _ => panic!("no question"),
    };
    assert_eq!((images.clone(), pictures), (vec![shots[6].raw, shots[6].jpg], 1));
    assert_eq!(pairs, vec![crate::tr("2 Dateien: RAW und Kamera-JPEG").to_string()]);
    a.lib.manage.ask = None;
    a.lib.remove_photos_now(images, pictures);
    until(&mut a, &mut frame, "removed", &|_| !in_db(shots[6].raw) && !in_db(shots[6].jpg));
    assert!(kept("G.RAF") && kept("G.JPG"), "the files stay");
    assert!(a.lib.manage_undo(), "⌘Z");
    until(&mut a, &mut frame, "back", &|_| in_db(shots[6].raw) && in_db(shots[6].jpg));

    // 7. "Verschieben nach …" on the JPEG half of an opened pair: the pair moves together; ⌘Z moves it back
    a.lib.reload();
    until(&mut a, &mut frame, "G loaded again", &|a| a.lib.index.contains_key(&shots[6].raw) && a.lib.index.contains_key(&shots[6].jpg));
    a.lib.pair.open.insert(shots[6].raw);
    a.lib.refilter = true;
    a.lib.apply_filter();
    a.lib.set_selection(shots[6].jpg, &[]);
    *crate::file_dialog::TEST_ANSWER.lock().unwrap() = Some(target.clone());
    a.lib.menu(Menu::Move, &ctx, &mut acts);
    until(&mut a, &mut frame, "moved", &|_| target.join("G.RAF").exists() && target.join("G.JPG").exists());
    assert!(!dir.join("G.RAF").exists() && !dir.join("G.JPG").exists());
    let _ = a.lib.undo_external();
    until(&mut a, &mut frame, "moved back", &|_| dir.join("G.RAF").exists() && dir.join("G.JPG").exists());

    // 8. "Kopieren nach …" on the same half: the pair is copied together, the originals stay; ⌘Z takes the copies away
    a.lib.reload();
    until(&mut a, &mut frame, "G loaded once more", &|a| a.lib.index.contains_key(&shots[6].raw) && a.lib.index.contains_key(&shots[6].jpg));
    a.lib.set_selection(shots[6].jpg, &[]);
    *crate::file_dialog::TEST_ANSWER.lock().unwrap() = Some(target.clone());
    a.lib.menu(Menu::CopyTo, &ctx, &mut acts);
    until(&mut a, &mut frame, "copied", &|a| target.join("G.RAF").exists() && target.join("G.JPG").exists() && !a.lib.photo_copy.busy() && !a.lib.moves.is_empty());
    assert!(dir.join("G.RAF").exists() && dir.join("G.JPG").exists());
    let _ = a.lib.undo_external();
    until(&mut a, &mut frame, "copies gone", &|_| !target.join("G.RAF").exists() && !target.join("G.JPG").exists());
    assert!(dir.join("G.RAF").exists() && dir.join("G.JPG").exists());

    crate::delete::TEST_CONFIRM.store(false, Ordering::SeqCst);
    *crate::delete::TEST_TRASH.lock().unwrap() = None;
    let _ = sysdirs::vfs::remove_dir_all(&base);
}
