//! Repeated exports of a part of the photos into the folder of an earlier export: every photo keeps its running number
//! and its file, and no photo ever takes the file of another one ("Nur Geänderte erneut exportieren", "Ersetzen, wenn
//! geändert" with a part of the photos).
//!
//! Needs `GRAINEO_DATA_DIR` (own library in the test run's data folder). Synthetic photos.

use std::path::PathBuf;

use engine::export_names::{Collision, Naming};

use crate::*;
use eframe::App as _;

const PHOTOS: usize = 5;

struct Run {
    a: App,
    ctx: egui::Context,
    time: f64,
    out: PathBuf,
}

impl Run {
    /// The app with a folder of [`PHOTOS`] photos, each of its own brightness, and an empty export folder.
    fn new(tag: &str, pattern: &str, collision: Collision) -> Run {
        let root = sysdirs::temp_dir().join(format!("graineo-export-again-{tag}-{}", sysdirs::process::id()));
        let (photos, out) = (root.join("photos"), root.join("out"));
        for d in [&photos, &out] {
            sysdirs::vfs::create_dir_all(d).unwrap();
        }
        for k in 0..PHOTOS {
            image::RgbImage::from_pixel(120, 80, image::Rgb([40 + k as u8 * 40; 3])).save(photos.join(format!("p{k}.png"))).unwrap();
        }
        library::reconcile::add_root(&library::db::Db::open(&library::db_path()).unwrap(), &photos, &|_| {}).unwrap();
        let ctx = egui::Context::default();
        let a = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
        let mut r = Run { a, ctx, time: 10.0, out };
        r.a.open_folder_inner(photos);
        r.until("list", |a| a.entries.len() == PHOTOS);
        r.a.export_dir = Some(r.out.clone());
        r.a.export_format = develop::export::Format::Png16;
        r.a.export_naming = Naming { pattern: pattern.into(), collision, ..Naming::default() };
        r
    }

    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while !done(&self.a) {
            self.time += 0.05;
            let mut input = egui::RawInput { time: Some(self.time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 1000.0))), ..Default::default() };
            self.a.raw_input_hook(&self.ctx, &mut input);
            let _ = crate::ui_test::run(&self.ctx, input, |ui| self.a.ui(ui, &mut eframe::Frame::_new_kittest()));
            self.a.handle_results(&self.ctx);
            sysdirs::thread::sleep(std::time::Duration::from_millis(5));
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: timeout");
        }
    }

    /// The question "overwrite?" is answered with yes, the export runs to its end.
    fn finish(&mut self) {
        if let Some(items) = self.a.export_names_ui.confirm.take() {
            self.a.export(items);
        }
        self.until("export", |a| a.export_queue.is_idle());
    }

    fn export(&mut self, items: &[usize]) {
        let ctx = self.ctx.clone();
        self.a.export_requested(&ctx, items.to_vec());
        self.finish();
    }

    fn brighten(&mut self, i: usize) {
        self.a.ensure_entry(i);
        self.a.entries[i].settings.exposure += 0.7;
    }

    /// The exported files with their brightness, by name.
    fn files(&self) -> Vec<(String, u16)> {
        let mut v: Vec<_> = sysdirs::vfs::read_dir(&self.out)
            .unwrap()
            .flatten()
            .map(|e| (e.file_name().to_string_lossy().into_owned(), image::open(e.path()).unwrap().to_rgb16().get_pixel(60, 40).0[1]))
            .collect();
        v.sort();
        v
    }
}

fn names(files: &[(String, u16)]) -> Vec<&str> {
    files.iter().map(|f| f.0.as_str()).collect()
}

/// Exactly the file `changed` differs, no other file was touched or added.
fn only_changed(before: &[(String, u16)], after: &[(String, u16)], changed: &str) {
    assert_eq!(names(before), names(after));
    for (b, a) in before.iter().zip(after) {
        assert_eq!(b.1 != a.1, b.0 == changed, "{}: {} -> {}", b.0, b.1, a.1);
    }
}

#[test]
fn changed_photos_keep_their_number_and_replace_only_their_own_file() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    for collision in [Collision::Overwrite, Collision::OverwriteIfChanged] {
        let mut r = Run::new(&format!("changed-{collision:?}"), "Reise_{n:3}", collision);
        r.export(&[0, 1, 2, 3, 4]);
        let before = r.files();
        assert_eq!(names(&before), ["Reise_001.png", "Reise_002.png", "Reise_003.png", "Reise_004.png", "Reise_005.png"]);
        r.brighten(3);
        let ctx = r.ctx.clone();
        r.a.export_changed_again(&ctx, vec![3]);
        r.finish();
        only_changed(&before, &r.files(), "Reise_004.png");
    }
}

#[test]
fn replace_if_changed_with_a_part_of_the_photos() {
    assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
    let _app_lock = crate::ui_test::app_lock();
    let mut r = Run::new("part", "Reise_{n:3}", Collision::OverwriteIfChanged);
    r.export(&[0, 1, 2, 3]);
    let before = r.files();
    r.brighten(2);
    r.export(&[2, 3]);
    let after = r.files();
    only_changed(&before, &after, "Reise_003.png");
    // a photo exported for the first time goes on after the numbers given already
    r.export(&[4]);
    let more = r.files();
    assert_eq!(more[..4], after[..]);
    assert_eq!(more[4].0, "Reise_005.png");
}
