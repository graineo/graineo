//! The register of the sections (`sections::registry`) against what the trays really draw: every tray of the test
//! matrix (Edit in colour and black & white, Presets, Info, Sensor, Print, the three darkroom trays) is shown with the
//! whole `App`, and the sections it drew in code order must all be registered for it and stand in register order.
//! The monkey test (`section_fuzz.rs`) checks the same for Sigma and other RAW photos in every step.
//!
//! Needs `GRAINEO_DATA_DIR`. A synthetic photo.

use crate::sections::registry;
use crate::workspace::ToolTab;
use crate::*;
use eframe::App as _;

#[test]
fn every_tray_draws_registered_sections_in_register_order() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let dir = sysdirs::temp_dir().join(format!("graineo-section-registry-{}", sysdirs::process::id()));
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
    let mut frames = |a: &mut App, n: usize| {
        for _ in 0..n {
            time += 0.05;
            let mut input = egui::RawInput { time: Some(time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 1300.0))), ..Default::default() };
            input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
            a.raw_input_hook(&ctx, &mut input);
            let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
            a.handle_results(&ctx);
            sysdirs::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    a.open_folder_inner(dir.clone());
    a.tab = Tab::Develop;
    a.choose_tool(ToolTab::Edit);
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.current.as_ref().is_none_or(|c| c.texture.is_none()) {
        frames(&mut a, 1);
        assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
    }
    let mut checked = Vec::new();
    let mut check = |what: &str, tray: &str, at_least: usize| {
        let code = crate::sections::geometry::code_order(tray);
        assert!(code.len() >= at_least, "{what}: tray {tray} drew {code:?}");
        if let Some(e) = registry::check_code_order(tray, &code) {
            panic!("{what}: {e} (drawn: {code:?}, register: {:?})", registry::default_order(tray));
        }
        checked.push(format!("{what} {tray} {}", code.len()));
    };
    frames(&mut a, 20);
    check("Edit colour", "edit", 10);
    if let Some(i) = a.current.as_ref().map(|c| c.index) {
        a.entries[i].settings.monochrome = true;
    }
    frames(&mut a, 20);
    check("Edit black & white", "edit", 10);
    for (tool, tray, n) in [(ToolTab::Presets, "presets", 2), (ToolTab::Info, "info", 3)] {
        a.choose_tool(tool);
        frames(&mut a, 20);
        check("Develop", tray, n);
    }
    a.choose_tool(ToolTab::Edit);
    a.tab = Tab::Sensor;
    frames(&mut a, 20);
    // a PNG has no sensor sections: whatever it draws must still be registered
    check("Sensor", "sensor", 0);
    a.tab = Tab::Develop;
    a.darkroom.test_film("kodak_trix_400");
    for tool in [crate::darkroom_panel::Tool::Negative, crate::darkroom_panel::Tool::Print, crate::darkroom_panel::Tool::Dodge] {
        a.enter_darkroom();
        a.darkroom.tool = tool;
        frames(&mut a, 30);
        check("Darkroom", tool.tray(), 1);
    }
    a.darkroom.active = false;
    a.open_print_room(None, None);
    frames(&mut a, 30);
    check("Print", "print-left", 2);
    check("Print", "print-right", 3);
    eprintln!("section registry: {checked:?}");
    let _ = sysdirs::vfs::remove_dir_all(&dir);
}
