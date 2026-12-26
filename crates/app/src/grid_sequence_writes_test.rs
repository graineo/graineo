//! Several steps in the own sequence asked for while the library is busy: every one is carried out, in the order asked
//! for (`grid_sequence_writes.rs`), on a real library of its own.

use super::grid_reorder::Move;
use super::*;

struct Lab {
    dir: PathBuf,
    ctx: egui::Context,
    b: LibraryView,
    /// a second connection, to hold the library busy
    other: Db,
}

impl Lab {
    /// A collection (30) with the photos 1 to `n` in this order, shown in its own sequence.
    fn new(tag: &str, n: i64) -> Lab {
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        let dir = sysdirs::temp_dir().join(format!("graineo-sequence-{tag}-{}-{}", sysdirs::process::id(), library::now()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO collection(id, name, kind) VALUES(30, 'Eigene', 0), (31, 'Andere', 0);",
            )
            .unwrap();
        for k in 1..=n {
            db.conn.execute_batch(&format!("INSERT INTO file(id, folder, name, format) VALUES({k}, 1, '{k}.jpg', 'JPG'); INSERT INTO image(id, file, stars) VALUES({k}, {k}, 0); INSERT INTO collection_image(collection, image, position) VALUES(30, {k}, {k});")).unwrap();
        }
        let other = Db::open(&dir.join("library.sqlite")).unwrap();
        b.db = Some(db);
        b.loader.first_done = true;
        b.collections = b.db.as_ref().unwrap().collections().unwrap();
        b.source = Source::Collection(30);
        b.source_ids = Some((1..=n).collect());
        b.rows = Arc::new((1..=n).map(|k| Row { image: k, file: k, folder: 1, name: format!("{k}.jpg"), format: "JPG".into(), ..Row::default() }).collect());
        b.index = b.rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
        b.refilter = true;
        b.apply_filter();
        assert!(b.reorder_writable(), "the collection can be ordered");
        Lab { dir, ctx, b, other }
    }

    fn select(&mut self, image: i64) {
        self.b.active = Some(image);
        self.b.selection = [image].into_iter().collect();
        self.b.nothing_selected = false;
    }

    /// Drop a photo in front of another one of the list as it is shown now (`None`: at the end).
    fn drop(&mut self, image: i64, before: Option<i64>) {
        let shown = self.b.shown_images();
        let slot = before.map_or(shown.len(), |x| shown.iter().position(|b| *b == x).unwrap());
        self.b.reorder_commit(&shown, &[image].into_iter().collect(), slot, before.is_none());
    }

    fn undo(&mut self) {
        if !self.b.undo_waits() {
            self.b.manage_undo();
        }
    }

    fn busy(&self) {
        self.other.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    }

    fn free(&self) {
        self.other.conn.execute_batch("COMMIT").unwrap();
    }

    /// Frames until everything asked for is carried out; the order of the collection in the library.
    fn settle(&mut self) -> Vec<i64> {
        let end = sysdirs::clock::Instant::now() + std::time::Duration::from_secs(20);
        let mut actions = Vec::new();
        while !self.b.sequence_settled() || self.b.db_writer.busy() {
            assert!(sysdirs::clock::Instant::now() < end, "steps not carried out");
            for finished in self.b.db_writer.fetch(&self.ctx) {
                finished(&mut self.b, &mut actions);
            }
            self.b.apply_filter();
            self.b.next_sequence_write();
            while self.b.take_due_undo() {
                self.b.manage_undo();
                self.b.next_sequence_write();
            }
            sysdirs::thread::sleep(std::time::Duration::from_millis(2));
        }
        let order: Vec<i64> = library::collection_sequence::order(&self.other, 30).unwrap().into_iter().map(|p| p.0).collect();
        if self.b.source == Source::Collection(30) {
            assert_eq!(self.b.shown_images(), order, "the list shows what is stored");
        }
        order
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = sysdirs::vfs::remove_dir_all(&self.dir);
    }
}

#[test]
fn quick_steps_are_carried_out_one_after_the_other() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let mut lab = Lab::new("quick", 6);
    // three times one place later while the library is busy: three places
    lab.busy();
    lab.select(1);
    for _ in 0..3 {
        lab.b.reorder_step(Move::Later);
    }
    assert!(!lab.b.writes_finished(), "closing the window waits");
    lab.free();
    assert_eq!(lab.settle(), [2, 3, 4, 1, 5, 6]);
    assert_eq!(lab.b.manage.undo.len(), 3, "one step each");
    // drops, a move by key and ⌘V mixed, all asked for in the list as it was
    lab.busy();
    lab.drop(6, Some(2));
    lab.select(6);
    lab.b.reorder_step(Move::Later);
    lab.select(5);
    lab.b.lift_selection();
    lab.b.drop_before(2);
    lab.drop(3, None);
    lab.free();
    // 6 2 3 4 1 5 → 2 6 3 4 1 5 → 5 2 6 3 4 1 → 5 2 6 4 1 3
    assert_eq!(lab.settle(), [5, 2, 6, 4, 1, 3]);
    for want in [[5, 2, 6, 3, 4, 1], [2, 6, 3, 4, 1, 5], [6, 2, 3, 4, 1, 5], [2, 3, 4, 1, 5, 6]] {
        lab.undo();
        assert_eq!(lab.settle(), want);
    }
}

#[test]
fn a_photo_can_go_back_to_the_place_the_list_still_shows() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let mut lab = Lab::new("back", 4);
    lab.busy();
    lab.drop(1, None);
    lab.drop(1, Some(2));
    lab.free();
    assert_eq!(lab.settle(), [1, 2, 3, 4]);
    // the write is through, the list not sorted yet
    lab.b.refilter = true;
    lab.drop(4, Some(1));
    assert_eq!(lab.settle(), [4, 1, 2, 3]);
}

#[test]
fn undo_waits_for_its_turn_between_the_steps() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let mut lab = Lab::new("undo", 4);
    lab.busy();
    lab.drop(4, Some(1));
    lab.drop(3, Some(1));
    lab.undo();
    lab.drop(2, Some(4));
    lab.free();
    // 4 1 2 3 → 4 3 1 2 → back → 2 4 1 3
    assert_eq!(lab.settle(), [2, 4, 1, 3]);
    lab.undo();
    lab.undo();
    assert_eq!(lab.settle(), [1, 2, 3, 4]);
    assert!(lab.b.manage.undo.is_empty());
}

#[test]
fn a_drop_is_kept_when_another_collection_is_shown_meanwhile() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let mut lab = Lab::new("leave", 4);
    lab.busy();
    lab.drop(4, Some(1));
    lab.drop(3, Some(1));
    lab.b.source = Source::Collection(31);
    lab.b.refilter = true;
    lab.free();
    assert_eq!(lab.settle(), [4, 3, 1, 2]);
}
