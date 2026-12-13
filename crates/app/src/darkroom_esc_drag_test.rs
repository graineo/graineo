//! Escape while a section header of the darkroom is dragged cancels the drag and stays in the darkroom. Before, the
//! darkroom took the key and left: the held section's tray went away under the pointer and the drag never ended (the
//! section stayed "being dragged" until the next start; found by the monkey test, `section_fuzz.rs`).
//!
//! Needs `GRAINEO_DATA_DIR`. A synthetic photo, real pointer and key events through `raw_input_hook` and the whole `App`.

use crate::*;
use eframe::App as _;

#[test]
fn escape_during_a_section_drag_stays_in_the_darkroom() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let dir = sysdirs::temp_dir().join(format!("graineo-darkroom-esc-drag-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&dir);
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    image::RgbImage::from_pixel(600, 400, image::Rgb([140, 100, 70])).save(dir.join("p.png")).unwrap();
    {
        let db = library::db::Db::open(&library::db_path()).unwrap();
        library::reconcile::add_root(&db, &dir, &|_| {}).unwrap();
    }
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut a = App::new(&cc);
    let mut time = 10.0;
    let mut frame = |a: &mut App, events: Vec<egui::Event>| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(5));
    };
    a.open_folder_inner(dir.clone());
    a.tab = Tab::Develop;
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.current.as_ref().is_none_or(|c| c.texture.is_none()) {
        frame(&mut a, vec![]);
        assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
    }
    a.enter_darkroom();
    a.darkroom.tool = crate::darkroom_panel::Tool::Print;
    for _ in 0..40 {
        frame(&mut a, vec![]);
    }
    assert!(a.darkroom_active());
    let tray = crate::darkroom_panel::Tool::Print.tray();
    let (rect, slots, _) = crate::section_dock::tray_for_test(tray);
    let rect = rect.expect("darkroom tray drawn");
    let first = slots.first().expect("a section in the tray");
    let from = egui::pos2(rect.left() + 40.0, first.1 + 12.0);
    let to = egui::pos2(rect.left() - 300.0, 400.0);
    let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(&mut a, vec![egui::Event::PointerMoved(from)]);
    frame(&mut a, vec![btn(from, true)]);
    for i in 1..=12 {
        frame(&mut a, vec![egui::Event::PointerMoved(from + (to - from) * (i as f32 / 12.0))]);
    }
    assert!(crate::sections::interact::running(), "the header of {} is dragged", first.0);
    let esc = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: Some(egui::Key::Escape), pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    frame(&mut a, vec![esc(true), esc(false)]);
    assert!(a.darkroom_active(), "Escape cancels the drag, the darkroom stays");
    frame(&mut a, vec![egui::Event::PointerMoved(to)]);
    frame(&mut a, vec![btn(to, false)]);
    for _ in 0..20 {
        frame(&mut a, vec![]);
    }
    assert!(!crate::sections::interact::running(), "the drag has ended");
    assert!(crate::section_dock::layout(tray).floating.is_empty(), "cancelled: not detached");
    let _ = sysdirs::vfs::remove_dir_all(&dir);
}
