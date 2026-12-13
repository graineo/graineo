//! "Ordner ansehen": moving photos of the viewed folder to the Trash in the whole app (report from a Windows tester:
//! the filmstrip lost far more photos than were deleted, and only a restart showed the folder complete again). After
//! every deletion – one photo, several, not adjacent, first and last position, in single view and in the grid – the
//! list must be exactly the files on disk; closing and opening the folder again shows all of them.
//!
//! Needs `GRAINEO_DATA_DIR`. Synthetic photos in a temporary folder; deleted files go to a test folder instead of the
//! system Trash.

use crate::*;
use eframe::App as _;
use std::sync::atomic::Ordering;

fn on_disk(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = sysdirs::vfs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".png")).collect();
    v.sort();
    v
}

fn shown(a: &App) -> Vec<String> {
    let mut v: Vec<String> = a.entries.iter().map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

#[test]
fn deleting_in_a_viewed_folder_keeps_the_list_true_to_disk() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-view-delete-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let dir = base.join("photos");
    let bin = base.join("trash");
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    sysdirs::vfs::create_dir_all(&bin).unwrap();
    for i in 0..32 {
        image::RgbImage::from_pixel(48, 32, image::Rgb([40 + i as u8 * 5, 120, 70])).save(dir.join(format!("p{i:02}.png"))).unwrap();
    }
    *crate::delete::TEST_TRASH.lock().unwrap() = Some(bin.clone());
    crate::delete::TEST_CONFIRM.store(true, Ordering::SeqCst);

    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut a = App::new(&cc);
    let mut time = 10.0;
    let mut frame = |a: &mut App, events: Vec<egui::Event>| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    };
    // run frames until the deletion is through: a deletion without errors ends without a result window (nothing to
    // click), only a notice in the status
    let settle = |a: &mut App, frame: &mut dyn FnMut(&mut App, Vec<egui::Event>), what: &str| {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        let mut started = false;
        while a.confirm_delete {
            started |= a.delete_done_reload;
            frame(a, Vec::new());
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: deletion did not finish (a result window waiting for a click?)");
        }
        assert!(started, "{what}: the question was not answered");
        for _ in 0..5 {
            frame(a, Vec::new());
        }
    };
    let wait = |a: &mut App, frame: &mut dyn FnMut(&mut App, Vec<egui::Event>), n: usize, what: &str| {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.entries.len() != n {
            frame(a, Vec::new());
            assert!(sysdirs::clock::Instant::now() < deadline, "{what}: {} photos instead of {n}", a.entries.len());
        }
    };
    let id_of = |a: &App, name: &str| a.entries.iter().find(|e| e.path.file_name().is_some_and(|n| n == name)).map(|e| e.image).unwrap();

    a.open_folder_inner(dir.clone());
    wait(&mut a, &mut frame, 32, "viewed folder");
    a.tab = Tab::Develop;
    frame(&mut a, Vec::new());

    // single view: the first photo, then the last one (the active photo is what Del deletes)
    for name in ["p00.png", "p31.png"] {
        let id = id_of(&a, name);
        a.lib.set_active(id);
        a.sync_source(true);
        frame(&mut a, Vec::new());
        a.request_delete();
        assert_eq!(a.delete_selection.as_deref(), Some(&[id][..]), "{name}");
        settle(&mut a, &mut frame, name);
        assert!(!dir.join(name).exists(), "{name} went to the trash");
        assert!(bin.join(name).exists(), "{name} is in the (test) trash, not gone for good");
        let said = a.notes.done.as_ref().map(|d| d.0.clone()).unwrap_or_default();
        assert_eq!(said, crate::trf!("{a} in den Papierkorb verschoben", a = crate::dialog::count(1, crate::tr("Foto"), crate::tr("Fotos"))), "notice instead of a window");
        assert_eq!(shown(&a), on_disk(&dir), "single view after deleting {name}");
    }

    // grid: several photos, not adjacent (and a run of two)
    a.tab = Tab::Library;
    frame(&mut a, Vec::new());
    let picked = ["p03.png", "p07.png", "p08.png", "p15.png", "p30.png"];
    let ids: Vec<i64> = picked.iter().map(|n| id_of(&a, n)).collect();
    a.lib.set_selection(ids[0], &ids);
    a.request_delete();
    let mut chosen = a.delete_selection.clone().unwrap_or_default();
    chosen.sort();
    let mut want = ids.clone();
    want.sort();
    assert_eq!(chosen, want);
    settle(&mut a, &mut frame, "grid");
    assert_eq!(shown(&a), on_disk(&dir), "grid after deleting several");
    assert_eq!(on_disk(&dir).len(), 32 - 2 - picked.len());
    let said = a.notes.done.as_ref().map(|d| d.0.clone()).unwrap_or_default();
    assert!(said.starts_with(&crate::dialog::count(picked.len(), crate::tr("Foto"), crate::tr("Fotos"))), "{said}");

    // back in single view: one more in the middle, the strip still holds every remaining photo
    a.tab = Tab::Develop;
    let id = id_of(&a, "p20.png");
    a.lib.set_active(id);
    a.sync_source(true);
    frame(&mut a, Vec::new());
    a.request_delete();
    settle(&mut a, &mut frame, "p20");
    assert_eq!(shown(&a), on_disk(&dir), "single view after the grid");

    // close and open again: everything on disk is there
    let left = on_disk(&dir).len();
    a.lib.view_test_close();
    a.sync_source(true);
    frame(&mut a, Vec::new());
    a.open_folder_inner(dir.clone());
    wait(&mut a, &mut frame, left, "opened again");
    assert_eq!(shown(&a), on_disk(&dir), "after closing and opening again");

    crate::delete::TEST_CONFIRM.store(false, Ordering::SeqCst);
    *crate::delete::TEST_TRASH.lock().unwrap() = None;
    let _ = sysdirs::vfs::remove_dir_all(&base);
}
