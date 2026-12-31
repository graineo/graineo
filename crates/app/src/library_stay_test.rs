//! A photo rated out of the list stays until one moves on: smart collection, filters and columns, one photo and several,
//! ⌘Z before and after, automatic advance, another source. Through the whole app with real keys; needs
//! `GRAINEO_DATA_DIR`; invented photos.

use super::super::*;
use eframe::App as _;
use std::time::Duration;
use sysdirs::clock::Instant;

struct Run {
    ctx: egui::Context,
    app: crate::App,
    time: f64,
    images: Vec<i64>,
    smart: i64,
}

impl Run {
    fn frame(&mut self, mut events: Vec<egui::Event>, modifiers: egui::Modifiers) {
        events.insert(0, egui::Event::ModifiersChanged(modifiers));
        self.time += 0.05;
        let mut input = egui::RawInput { time: Some(self.time), focused: true, events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        self.app.raw_input_hook(&self.ctx, &mut input);
        let _ = crate::ui_test::run(&self.ctx, input, |ui| self.app.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.app.handle_results(&self.ctx);
        sysdirs::thread::sleep(Duration::from_millis(2));
    }

    fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers }], modifiers);
        }
        self.settle();
    }

    fn press(&mut self, key: egui::Key) {
        self.key(key, egui::Modifiers::NONE);
    }

    fn undo(&mut self) {
        self.key(egui::Key::Z, egui::Modifiers::COMMAND);
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(Vec::new(), egui::Modifiers::NONE);
        }
    }

    fn until(&mut self, what: &str, mut ok: impl FnMut(&mut crate::App) -> bool) {
        let start = Instant::now();
        while !ok(&mut self.app) {
            self.frame(Vec::new(), egui::Modifiers::NONE);
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        }
    }

    /// Photos shown and the active one, by number.
    fn list(&self) -> (Vec<usize>, Option<usize>) {
        let n = |b: i64| self.images.iter().position(|x| *x == b).unwrap();
        (self.app.lib.visible_images().into_iter().map(n).collect(), self.app.lib.active.map(n))
    }

    fn stars(&self, n: usize) -> u8 {
        self.app.lib.rows[self.app.lib.index[&self.images[n]]].stars
    }

    /// Everything as at the start: photos 0…7 with three stars, shown is `source`, photo 2 active.
    fn start(&mut self, source: Source) {
        self.app.lib.clear_filters();
        self.app.lib.set_source(Source::All);
        self.settle();
        let all = self.images.clone();
        self.app.lib.rate_images(&all, Some(3), Some(0), Some(0));
        self.settle();
        self.app.lib.set_source(source);
        self.at(2);
        assert_eq!(self.list(), ((0..8).collect(), Some(2)));
    }

    fn at(&mut self, n: usize) {
        let b = self.images[n];
        self.app.lib.set_selection(b, &[b]);
        self.settle();
    }

    fn select(&mut self, active: usize, all: &[usize]) {
        let all: Vec<i64> = all.iter().map(|n| self.images[*n]).collect();
        self.app.lib.set_selection(self.images[active], &all);
        self.settle();
    }
}

fn run(name: &str) -> Run {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let base = sysdirs::temp_dir().join(format!("graineo-stay-{name}-{}", sysdirs::process::id()));
    let db = Db::standard().unwrap();
    for t in ["collection", "image", "file", "folder", "root_folder"] {
        db.conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
    }
    let root = db.create_root(&format!("{}/", library::nfc(&base.to_string_lossy())), "stay", "own", None).unwrap();
    let folder = db.create_folder(root, "fotos/", None).unwrap();
    let images: Vec<i64> = (0..8)
        .map(|n| {
            db.conn
                .execute(
                    // (newest first: photo 0 is the first in the grid)
                    "INSERT INTO file(folder, name, format, capture_time, camera, size, mtime, exif, text_read, xmp_read) VALUES(?1, ?2, 'JPG', ?3, 'Alpha', 1, 1, 1, 1, 1)",
                    (folder, format!("S{n}.JPG"), format!("2026-12-{:02}T10:00:00", 20 - n)),
                )
                .unwrap();
            db.conn.execute("INSERT INTO image(file, stars) VALUES(?1, 3)", [db.conn.last_insert_rowid()]).unwrap();
            db.conn.last_insert_rowid()
        })
        .collect();
    let smart = db.save_smart_new("Best", "rating:>=3").unwrap().0;
    let ctx = egui::Context::default();
    let app = crate::App::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
    let mut r = Run { ctx, app, time: 10.0, images, smart };
    r.app.tab = crate::Tab::Library;
    r.app.lib.set_source(Source::All);
    r.app.lib.reload();
    r.until("loaded", |a| a.lib.rows.len() == 8);
    r
}

use egui::Key;

#[test]
fn stays_until_one_moves_on() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = run("one");
    let smart = Source::Smart(r.smart);

    // the next key still means the same photo; moving on takes it away and skips none
    r.start(smart.clone());
    r.press(Key::Num1);
    assert_eq!(r.list(), ((0..8).collect(), Some(2)), "stays, active");
    r.press(Key::Num2);
    assert_eq!((r.stars(2), r.stars(3)), (2, 3), "the second key hits the same photo");
    let smart_id = r.smart;
    r.until("the number at the left counts at once", |a| a.lib.smart_count(smart_id) == Some(7));
    assert_eq!(r.app.lib.place_and_count().1, "7 Fotos", "the bar below agrees with it");
    r.press(Key::ArrowRight);
    assert_eq!(r.list(), (vec![0, 1, 3, 4, 5, 6, 7], Some(3)));
    assert_eq!(r.app.lib.place_and_count().1, "7 Fotos");
    // ⌘Z afterwards: it comes back
    r.undo();
    r.undo();
    assert_eq!((r.stars(2), r.list().0), (3, (0..8).collect()));

    // backwards, and ⌘Z before moving on: it simply stays
    r.start(smart.clone());
    r.press(Key::Num1);
    r.undo();
    assert_eq!((r.list(), r.app.lib.staying()), (((0..8).collect(), Some(2)), 0));
    r.press(Key::Num1);
    r.press(Key::ArrowLeft);
    assert_eq!(r.list(), (vec![0, 1, 3, 4, 5, 6, 7], Some(1)));

    // the last photo of the list, and the only one
    r.start(smart.clone());
    r.at(7);
    r.press(Key::Num0);
    assert_eq!(r.list().1, Some(7));
    r.press(Key::ArrowLeft);
    assert_eq!(r.list(), ((0..7).collect(), Some(6)));

    // several: all stay until the selection changes
    r.start(smart.clone());
    r.select(2, &[2, 3, 5]);
    r.press(Key::Num1);
    assert_eq!((r.list(), r.app.lib.staying()), (((0..8).collect(), Some(2)), 3));
    r.press(Key::Num2);
    assert_eq!([2, 3, 5].map(|n| r.stars(n)), [2; 3]);
    r.at(4);
    assert_eq!(r.list(), (vec![0, 1, 4, 6, 7], Some(4)));

    // other changes than a rating, and the list loaded anew after them
    r.start(smart.clone());
    r.app.lib.db.as_ref().unwrap().conn.execute("UPDATE image SET stars = 1 WHERE id = ?1", [r.images[2]]).unwrap();
    let before = r.app.lib.rows.clone();
    r.app.lib.reload();
    r.until("loaded again", |a| !Arc::ptr_eq(&a.lib.rows, &before));
    r.settle();
    assert_eq!((r.stars(2), r.list()), (1, ((0..8).collect(), Some(2))));

    // another source and back; another rule
    r.app.lib.set_source(Source::All);
    r.settle();
    r.app.lib.set_source(smart.clone());
    r.settle();
    assert_eq!(r.list().0, [0, 1, 3, 4, 5, 6, 7]);
    r.start(smart.clone());
    r.press(Key::Num1);
    for c in &mut r.app.lib.collections {
        if c.id == smart_id {
            c.search = Some("rating:>=2".into());
        }
    }
    r.app.lib.refilter = true;
    r.settle();
    assert_eq!(r.list().0, [0, 1, 3, 4, 5, 6, 7], "a changed rule is asked anew");
}

#[test]
fn filters_and_columns_stay_the_same_way() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = run("filters");
    r.start(Source::All);
    r.app.lib.filter.stars_min = 3;
    r.app.lib.refilter = true;
    r.settle();
    r.press(Key::Num1);
    r.press(Key::Num2);
    assert_eq!((r.list(), r.stars(2), r.stars(3)), (((0..8).collect(), Some(2)), 2, 3));
    assert_eq!(r.app.lib.place_and_count().1, "7 von 8");
    r.press(Key::ArrowRight);
    assert_eq!(r.list(), (vec![0, 1, 3, 4, 5, 6, 7], Some(3)));
    // a filter set by hand means the photos as they are now
    r.press(Key::Num1);
    r.app.lib.filter.stars_min = 2;
    r.app.lib.refilter = true;
    r.settle();
    assert_eq!(r.list().0, [0, 1, 2, 4, 5, 6, 7]);
}

/// The search answers from the background: its first answer is a new question, a later one after a change is not.
#[test]
fn a_new_search_takes_away_and_a_change_does_not() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = run("search");
    r.start(Source::All);
    r.app.lib.filter.text = "name:S5".into();
    r.app.lib.refilter = true;
    r.until("found", |a| a.lib.visible.len() == 1);
    assert_eq!(r.list(), (vec![5], Some(5)));
    r.start(Source::All);
    r.app.lib.filter.text = "rating:3".into();
    r.app.lib.refilter = true;
    r.until("found", |a| a.lib.query_for.as_deref() == Some("rating:3"));
    r.press(Key::Num1);
    // the list loaded anew asks the search again
    let before = r.app.lib.rows.clone();
    r.app.lib.reload();
    r.until("loaded again", |a| !Arc::ptr_eq(&a.lib.rows, &before) && a.lib.query_for.is_some() && !a.lib.search_job.busy());
    r.settle();
    assert_eq!((r.list(), r.app.lib.staying()), (((0..8).collect(), Some(2)), 1));
    r.press(Key::ArrowRight);
    assert_eq!(r.list(), (vec![0, 1, 3, 4, 5, 6, 7], Some(3)));
}

#[test]
fn moving_on_by_itself_is_moving_on() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = run("advance");
    r.start(Source::Smart(r.smart));
    // (⇧ + number rates and moves on, like "advance after flagging" of the single view)
    r.app.rate_with(crate::rating::Change::Stars(1), true, false);
    r.settle();
    assert_eq!(r.list(), (vec![0, 1, 3, 4, 5, 6, 7], Some(3)));
}

/// The single view and its filmstrip show the same list.
#[test]
fn the_single_view_and_its_filmstrip() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = run("single");
    r.start(Source::Smart(r.smart));
    r.app.tab = crate::Tab::Develop;
    r.settle();
    let strip = |r: &Run| r.app.entries.iter().map(|e| r.images.iter().position(|x| *x == e.image).unwrap()).collect::<Vec<_>>();
    r.press(Key::Num1);
    r.press(Key::Num2);
    assert_eq!((strip(&r), r.list().1, r.stars(2), r.stars(3)), ((0..8).collect(), Some(2), 2, 3));
    r.press(Key::ArrowRight);
    assert_eq!((strip(&r), r.list().1), (vec![0, 1, 3, 4, 5, 6, 7], Some(3)));
    // several chosen in the filmstrip itself
    for e in &mut r.app.entries {
        e.selected = [3, 4].map(|n: usize| r.images[n]).contains(&e.image);
    }
    r.press(Key::Num1);
    assert_eq!((strip(&r), r.stars(4)), (vec![0, 1, 3, 4, 5, 6, 7], 1));
}
