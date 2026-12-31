//! Pasting settings and metadata in the whole `App`: onto photos of a drive that is not connected, and onto a collapsed
//! series (asked first: the photo in sight or all of them).
//!
//! Needs `GRAINEO_DATA_DIR`. Rows of a library without files behind them (the root folder is a drive that is not there).

use super::*;
use eframe::App as _;

/// One row of the library: name, format, sidecar read.
type Photo = (&'static str, &'static str, bool);

struct Stage {
    app: crate::App,
    ctx: egui::Context,
    time: f64,
    /// (image, file) per photo
    photos: Vec<(i64, i64)>,
}

impl Stage {
    /// A library with exactly `photos`, none reachable, shown in the grid; `series`: all of them are one collapsed series.
    fn new(photos: &[Photo], series: bool) -> Stage {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let photos: Vec<(i64, i64)> = {
            let db = Db::standard().unwrap();
            for t in ["stack_image", "stack", "image", "file", "folder", "root_folder"] {
                db.conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
            }
            let root = db.create_root(&format!("/Volumes/graineo-not-connected-{}/", sysdirs::process::id()), "nas", "own", None).unwrap();
            let folder = db.create_folder(root, "a/", None).unwrap();
            let photos: Vec<(i64, i64)> = photos
                .iter()
                .enumerate()
                .map(|(i, (name, format, read))| {
                    db.conn
                        .execute(
                            &format!(
                                "INSERT INTO file(folder, name, format, capture_time, width, height, size, mtime, exif, text_read, xmp_read, status)
                                 VALUES({folder}, '{name}', '{format}', '2026-12-05T10:00:0{i}', 300, 200, 1, 1, 1, 1, {}, 2)",
                                if *read { "1" } else { "NULL" }
                            ),
                            [],
                        )
                        .unwrap();
                    let file = db.conn.last_insert_rowid();
                    db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
                    (db.conn.last_insert_rowid(), file)
                })
                .collect();
            if series {
                let images: Vec<i64> = photos.iter().map(|p| p.0).collect();
                let (_, stack) = library::series::create(&db, &images, images[0]).unwrap();
                library::series::set_collapsed(&db, stack, true).unwrap();
            }
            photos
        };
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut s = Stage { app: crate::App::new(&cc), ctx, time: 10.0, photos };
        s.app.tab = crate::Tab::Library;
        s.app.lib.set_source(Source::All);
        s.app.lib.reload();
        let tiles = if series { 1 } else { s.photos.len() };
        s.until("library loaded", |s| s.app.lib.test_cells.len() == tiles && s.app.lib.rows.iter().all(|z| z.status == 2));
        s
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        let mut input = egui::RawInput { time: Some(self.time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        self.app.raw_input_hook(&self.ctx, &mut input);
        let _ = crate::ui_test::run(&self.ctx, input, |ui| self.app.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.app.handle_results(&self.ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    }

    fn until(&mut self, what: &str, done: impl Fn(&Stage) -> bool) {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while !done(self) {
            self.frame(Vec::new());
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: timed out ({})", self.app.status);
        }
    }

    fn key(&mut self, key: egui::Key) {
        self.frame(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        self.frame(Vec::new());
    }

    /// The exposure stored in the library, photo by photo.
    fn exposures(&self) -> Vec<Option<f64>> {
        self.photos.iter().map(|p| library::store::develop(p.1, None).map(|s| serde_json::from_str::<develop::Settings>(&s).unwrap().exposure as f64)).collect()
    }

    fn copy_exposure(&mut self, v: f64) {
        let mut source = develop::Settings::default();
        source.exposure = v as _;
        self.app.clipboard = Some(source);
        self.app.copy_groups = crate::paste::Groups::all();
    }
}

/// ⌘V on photos of a drive that is not connected: the settings are in the library at once, the previews are noted for
/// later; only photos whose current settings are unknown without the file are left out.
#[test]
fn paste_reaches_photos_of_a_disconnected_drive() {
    let _app_lock = crate::ui_test::app_lock();
    // a plain RAW, an X3F without settings of its own, a RAW whose sidecar was never read
    let mut s = Stage::new(&[("A.NEF", "NEF", true), ("B.X3F", "X3F", true), ("C.NEF", "NEF", false)], false);
    let images: Vec<i64> = s.photos.iter().map(|p| p.0).collect();
    s.app.lib.set_selection(images[0], &images);
    s.copy_exposure(1.25);
    s.app.paste_settings();
    assert!(s.app.status.contains('2') && s.app.status.contains("Original nicht erreichbar"), "{}", s.app.status);
    let file = s.photos[0].1;
    s.until("settings and note", |s| s.exposures()[0].is_some() && Db::standard().unwrap().info(&format!("preview_renew:{file}")).is_some());
    assert_eq!(s.exposures(), [Some(1.25), None, None], "start values unknown without the file");
}

/// Pasting onto a collapsed series asks: Esc pastes nothing, Enter opens the series and pastes onto all.
#[test]
fn paste_onto_a_collapsed_series_asks() {
    let _app_lock = crate::ui_test::app_lock();
    let mut s = Stage::new(&[("A.NEF", "NEF", true), ("B.NEF", "NEF", true), ("C.NEF", "NEF", true)], true);
    let top = s.app.lib.test_cells[0].0;
    s.app.lib.set_selection(top, &[top]);
    s.copy_exposure(0.75);
    s.app.paste_settings();
    s.frame(Vec::new());
    assert!(s.app.lib.series.ask.is_some(), "asked");
    assert_eq!(s.exposures(), [None, None, None], "nothing before the answer");
    s.key(egui::Key::Escape);
    assert!(s.app.lib.series.ask.is_none(), "Esc cancels");
    assert_eq!(s.exposures(), [None, None, None]);
    s.app.paste_settings();
    s.frame(Vec::new());
    s.key(egui::Key::Enter);
    s.until("all three", |s| s.exposures() == [Some(0.75); 3]);
    // the series is open now: no question any more
    s.copy_exposure(-0.5);
    s.app.paste_settings();
    s.until("no question for an open series", |s| s.exposures() == [Some(-0.5); 3]);
}

/// The same question for metadata; "Nur oberstes Foto" is the other answer.
#[test]
fn metadata_onto_a_collapsed_series_asks() {
    let _app_lock = crate::ui_test::app_lock();
    let mut s = Stage::new(&[("A.NEF", "NEF", true), ("B.NEF", "NEF", true)], true);
    let top = s.app.lib.test_cells[0].0;
    s.app.lib.set_selection(top, &[top]);
    s.app.paste_metadata_command();
    assert!(s.app.lib.series.ask.is_none(), "nothing copied: no question");
    s.app.lib.meta_copy.test_clip(4);
    s.app.paste_metadata_command();
    assert!(s.app.lib.series.ask.is_some(), "asked");
    let stars = || -> Vec<i64> { Db::standard().unwrap().conn.prepare("SELECT stars FROM image ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect() };
    s.frame(Vec::new());
    assert_eq!(stars(), [0, 0]);
    s.key(egui::Key::Enter);
    s.until("both", |_| stars() == [4, 4]);
    // the next action asks again
    s.app.lib.series.ask = None;
    s.app.lib.set_selection(top, &[top]);
    assert!(!s.app.lib.series_ask_scope(library_series::ScopeKind::Export), "the series is open now");
}
