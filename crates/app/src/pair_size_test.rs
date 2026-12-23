//! RAW+JPEG pairs by size (Forum report, December 2026): a stitched panorama named like one of its RAWs is no camera
//! JPEG, so it is a tile of its own. Without sizes the pair stays as before; when the sizes arrive (read later by the
//! upkeep, the grid reads again) the pair is judged again. The whole filter loop of [`LibraryView`] over an invented
//! library; the database side (actions on the RAW leave the panorama alone) is tested in `library::pair_version`.
//!
//! Needs `GRAINEO_DATA_DIR`. Empty files stand in for the photos.

use super::*;
use eframe::App as _;

fn shown(a: &crate::App) -> Vec<String> {
    let mut v: Vec<String> = a.lib.visible.iter().map(|&i| a.lib.rows[i].name.clone()).collect();
    v.sort();
    v
}

#[test]
fn a_panorama_is_a_tile_of_its_own_once_its_size_is_known() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-pair-size-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    sysdirs::vfs::create_dir_all(base.join("fotos")).unwrap();
    let db = Db::standard().unwrap();
    // the library of the test process is shared: start from an empty one, whatever other tests left behind
    for t in ["image", "file", "folder", "root_folder"] {
        db.conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
    }
    let root = db.create_root(&format!("{}/", library::nfc(&base.to_string_lossy())), "pairs", "own", None).unwrap();
    let folder = db.create_folder(root, "fotos/", None).unwrap();
    let mut second = 0;
    let mut add = |name: &str, format: &str, size: Option<(i64, i64)>| {
        second += 1;
        let (w, h) = size.map_or(("NULL".to_string(), "NULL".to_string()), |s| (s.0.to_string(), s.1.to_string()));
        db.conn
            .execute(
                &format!(
                    "INSERT INTO file(folder, name, format, capture_time, width, height, size, mtime, exif, text_read, xmp_read)
                     VALUES({folder}, '{name}', '{format}', '2026-12-05T10:{second:02}:00', {w}, {h}, 1, 1, 1, 1, 1)"
                ),
                [],
            )
            .unwrap();
        let file = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
        file
    };
    let cam = Some((6000, 4000));
    // A: camera pair; B: panorama beside its RAW; C: no sizes yet; D: rotated camera JPEG; E: Quattro with its larger JPEG
    add("A.ARW", "ARW", cam);
    add("A.JPG", "JPG", cam);
    add("B.ARW", "ARW", cam);
    add("B.JPG", "JPG", Some((14000, 3200)));
    let c_raw = add("C.ARW", "ARW", None);
    let c_jpg = add("C.JPG", "JPG", None);
    add("D.ARW", "ARW", cam);
    add("D.JPG", "JPG", Some((4000, 6000)));
    add("E.X3F", "X3F", Some((5424, 3616)));
    add("E.JPG", "JPG", Some((7680, 5120)));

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
    a.tab = crate::Tab::Library;
    a.lib.set_source(Source::All);
    a.lib.reload();
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.lib.rows.len() < 10 {
        frame(&mut a);
        assert!(sysdirs::clock::Instant::now() < deadline, "library did not load");
    }
    for _ in 0..3 {
        frame(&mut a);
    }
    a.lib.stack = true;
    a.lib.filter.file_type = FILE_ALL;
    a.lib.refilter = true;
    a.lib.apply_filter();
    // the panorama is a tile of its own, the other pairs are one tile each (the RAW's name)
    assert_eq!(shown(&a), ["A.ARW", "B.ARW", "B.JPG", "C.ARW", "D.ARW", "E.X3F"], "{:?}", shown(&a));
    // sizes arrive later: C's JPEG turns out to be a panorama; the grid reads again and the pair is judged again
    db.conn.execute("UPDATE file SET width = 12000, height = 3000 WHERE id = ?1", [c_jpg]).unwrap();
    db.conn.execute("UPDATE file SET width = 6000, height = 4000 WHERE id = ?1", [c_raw]).unwrap();
    a.lib.reload();
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while !a.lib.rows.iter().any(|z| z.file == c_jpg && z.width == Some(12000)) {
        frame(&mut a);
        assert!(sysdirs::clock::Instant::now() < deadline, "grid did not read again");
    }
    for _ in 0..3 {
        frame(&mut a);
    }
    a.lib.refilter = true;
    a.lib.apply_filter();
    assert_eq!(shown(&a), ["A.ARW", "B.ARW", "B.JPG", "C.ARW", "C.JPG", "D.ARW", "E.X3F"], "{:?}", shown(&a));
    let _ = sysdirs::vfs::remove_dir_all(&base);
}

#[test]
fn sizes_decide_pairs_only_for_files_of_a_pair_without_a_size() {
    let row = |file: i64, w: Option<i64>, pair: bool| Row { image: file, file, width: w, sidecar_jpeg: pair.then_some(99), ..Row::default() };
    let rows = vec![row(1, None, true), row(2, None, false), row(3, Some(10), true)];
    assert!(sizes_decide_pairs(&rows, &[(1, (6000, 4000))]));
    assert!(!sizes_decide_pairs(&rows, &[(2, (6000, 4000))]), "a file outside any pair");
    assert!(!sizes_decide_pairs(&rows, &[(3, (6000, 4000))]), "the size was known already");
}
