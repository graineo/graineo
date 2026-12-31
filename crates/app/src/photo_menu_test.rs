//! The commands of the photo menu on several photos in a whole app: rating, development with one ⌘Z, virtual copies,
//! collections, and the filmstrip's menu on a photo beside the selection.
use eframe::egui;
use eframe::App as _;

use crate::library_ui::Menu;
use crate::photo_treat::Treat;
use crate::rating::Change;
use crate::App;

struct Run {
    app: App,
    ctx: egui::Context,
    time: f64,
    root: std::path::PathBuf,
}

impl Run {
    fn new(photos: usize) -> Self {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let root = sysdirs::temp_dir().join(format!("graineo-photo-menu-{}-{photos}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&root);
        let dir = root.join("A");
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..photos {
            image::RgbImage::from_fn(90, 60, |x, y| image::Rgb([(x * 2) as u8, (y * 3) as u8, (40 + i * 20) as u8])).save(dir.join(format!("{i}.png"))).unwrap();
        }
        {
            let db = library::db::Db::open(&library::db_path()).unwrap();
            library::reconcile::add_root(&db, &root, &|_| {}).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc);
        app.open_folder_inner(dir);
        let mut r = Run { app, ctx, time: 10.0, root };
        r.until("grid", |a| a.lib.test_cells.len() >= photos && a.entries.len() >= photos);
        r
    }

    fn frame(&mut self) {
        self.time += 0.05;
        let mut input = egui::RawInput { time: Some(self.time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0))), ..Default::default() };
        self.app.raw_input_hook(&self.ctx, &mut input);
        let a = &mut self.app;
        let _ = crate::ui_test::run(&self.ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&self.ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    }

    fn until(&mut self, step: &str, done: impl Fn(&App) -> bool) {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while !done(&self.app) {
            self.frame();
            assert!(sysdirs::clock::Instant::now() < deadline, "{step}: timeout");
        }
    }

    /// The photos (without copies) in the order of their names.
    fn photos(&self) -> Vec<i64> {
        let mut v: Vec<_> = self.app.entries.iter().filter(|e| e.copy.is_none()).map(|e| (e.name.clone(), e.image)).collect();
        v.sort();
        v.into_iter().map(|e| e.1).collect()
    }

    /// A command of the menu on these photos, as a right click on the first of them gives it.
    fn menu(&mut self, images: &[i64], m: Menu) {
        self.app.lib.set_selection(images[0], images);
        let actions = self.app.lib.menu_external(m, &self.ctx);
        self.app.library_actions(actions);
    }

    fn settings(&mut self, image: i64) -> develop::Settings {
        let i = self.app.entries.iter().position(|e| e.image == image).unwrap();
        self.app.ensure_entry(i);
        self.app.entries[i].settings.clone()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = sysdirs::vfs::remove_dir_all(&self.root);
    }
}

#[test]
fn every_command_takes_the_selection_and_one_undo() {
    let _lock = crate::ui_test::app_lock();
    let mut r = Run::new(4);
    let p = r.photos();
    let chosen = [p[0], p[1], p[2]];

    // stars, the same star again takes them off; the photo beside the selection stays
    r.menu(&chosen, Menu::Rate(Change::Stars(4)));
    let stars = |r: &Run| p.iter().map(|b| r.app.lib.row_of_image(*b).unwrap().stars).collect::<Vec<_>>();
    assert_eq!(stars(&r), [4, 4, 4, 0]);
    r.menu(&chosen, Menu::Rate(Change::Flag(1)));
    r.menu(&chosen, Menu::Rate(Change::Flag(1)));
    assert!(p.iter().all(|b| r.app.lib.row_of_image(*b).unwrap().flag == 0), "a flag all of them have is taken off");

    // black and white on three, one step back takes it from all of them
    let before: Vec<_> = p.iter().map(|b| r.settings(*b)).collect();
    r.menu(&chosen, Menu::Treat(Treat::Mono));
    let mono = |r: &mut Run| p.iter().map(|b| r.settings(*b).monochrome).collect::<Vec<_>>();
    assert_eq!(mono(&mut r), [true, true, true, false]);
    r.app.undo_turn();
    assert_eq!(p.iter().map(|b| r.settings(*b)).collect::<Vec<_>>(), before, "one ⌘Z for all three");

    // a look from the list used last, then the reset, taken back one after the other
    crate::recent_picks::note_look(crate::recent_picks::RecentLook::of("X", &crate::film_look::Choice::Film("kodak_portra_400".into()), None));
    r.menu(&chosen, Menu::Treat(Treat::Look(0)));
    let films = |r: &mut Run| p.iter().map(|b| r.settings(*b).film.active).collect::<Vec<_>>();
    assert_eq!(films(&mut r), [true, true, true, false]);
    r.menu(&chosen, Menu::Treat(Treat::Reset));
    assert_eq!(films(&mut r), [false; 4]);
    r.app.undo_turn();
    assert_eq!(films(&mut r), [true, true, true, false], "⌘Z of the reset");
    r.app.undo_turn();
    assert_eq!(p.iter().map(|b| r.settings(*b)).collect::<Vec<_>>(), before, "⌘Z of the look");

    // finished images: the lens switch is their own, AI denoise leaves them out and says so
    r.menu(&chosen, Menu::Treat(Treat::Lens(true)));
    assert_eq!(r.settings(p[1]).raw.lens_image, Some(true));
    r.app.undo_turn();
    r.menu(&chosen, Menu::Treat(Treat::Denoise(true)));
    assert_eq!(r.settings(p[1]).raw.ai_denoise, 0.0);
    assert!(r.app.status.contains('3'), "{}", r.app.status);
}

#[test]
fn copies_of_a_selection_carry_the_settings_of_their_originals() {
    let _lock = crate::ui_test::app_lock();
    let mut r = Run::new(3);
    let p = r.photos();
    r.menu(&[p[0]], Menu::Treat(Treat::Mono));
    r.menu(&[p[0], p[1]], Menu::VirtualCopy);
    r.until("copies", |a| a.entries.iter().filter(|e| e.copy.is_some()).count() == 2 && !a.multi_busy());
    let copies: Vec<(String, i64)> = r.app.entries.iter().filter(|e| e.copy.is_some()).map(|e| (e.name.clone(), e.image)).collect();
    let mono: Vec<bool> = copies.iter().map(|c| c.1).collect::<Vec<_>>().into_iter().map(|b| r.settings(b).monochrome).collect();
    let of_first: Vec<bool> = copies.iter().map(|c| c.0.starts_with('0')).collect();
    assert_eq!(mono, of_first, "{copies:?}");
    let chosen: std::collections::HashSet<i64> = r.app.lib.selection().into_iter().collect();
    assert_eq!(chosen, copies.iter().map(|c| c.1).collect(), "the copies are selected");
}

#[test]
fn collections_take_the_selection_and_the_last_one_comes_first() {
    let _lock = crate::ui_test::app_lock();
    let mut r = Run::new(3);
    let p = r.photos();
    let (a, b) = {
        let db = library::db::Db::open(&library::db_path()).unwrap();
        let new = |name| library::manage::create_collection(&db, library::manage::COLLECTION, name, None, None).unwrap();
        (new("Menu A"), new("Menu B"))
    };
    r.app.lib.reload();
    r.until("collections", |x| x.lib.collections_to_fill().iter().any(|c| c.0 == b));
    let members = |id: i64| {
        let db = library::db::Db::open(&library::db_path()).unwrap();
        db.conn.query_row("SELECT COUNT(*) FROM collection_image WHERE collection=?1", [id], |r| r.get::<_, i64>(0)).unwrap()
    };
    r.menu(&[p[0], p[2]], Menu::ToCollection(b));
    r.until("photos in the collection", |_| members(b) == 2);
    r.until("noted as used last", |x| crate::recent_picks::collections(x.lib.collections_to_fill()).0.first().is_some_and(|c| c.0 == b));
    assert_eq!(members(a), 0);
}

#[test]
fn all_looks_opens_the_photo_with_the_looks() {
    let _lock = crate::ui_test::app_lock();
    let mut r = Run::new(3);
    let p = r.photos();
    r.menu(&[p[1], p[2]], Menu::AllLooks);
    r.until("photo open", |a| !a.in_grid() && a.current.as_ref().is_some_and(|c| c.image == p[1]));
    let s = r.app.rail_snapshot();
    assert_eq!((s.single, s.tool, s.open), (true, Some(crate::workspace::ToolTab::FilmLook), true));
}

/// Before: Export, Trash and Paste of the filmstrip's menu acted on the open photo when another one was clicked.
#[test]
fn the_filmstrip_menu_acts_on_the_photo_clicked() {
    let _lock = crate::ui_test::app_lock();
    let mut r = Run::new(3);
    let p = r.photos();
    let at = |r: &Run, b: i64| r.app.entries.iter().position(|e| e.image == b).unwrap();
    let first = at(&r, p[0]);
    r.app.select(first, false);
    r.app.to_single_image();
    r.until("photo open", |a| !a.in_grid() && a.current.as_ref().is_some_and(|c| c.image == p[0]));
    let other = at(&r, p[2]);
    assert_eq!(r.app.menu_images(other), [p[2]]);
    let ctx = r.ctx.clone();
    r.app.photo_command(&ctx, other, Menu::Delete);
    assert_eq!(r.app.delete_selection.clone(), Some(vec![p[2]]), "the photo clicked, not the open one");
    r.app.confirm_delete = false;
    r.app.delete_selection = None;
}
