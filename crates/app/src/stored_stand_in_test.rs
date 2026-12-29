//! The single view never goes black for a photo whose preview is stored: the grid's pictures leave the memory (paging
//! far, short memory), and the photo chosen then has to find its preview in the store in the same frame.
//!
//! Needs `GRAINEO_DATA_DIR` (own library in the test run's data folder). Synthetic photos.

use crate::*;
use eframe::App as _;

#[test]
fn a_stored_preview_stands_in_when_the_grids_picture_is_gone() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let root = sysdirs::temp_dir().join(format!("graineo-stored-stand-in-{}", sysdirs::process::id()));
    let dir = root.join("A");
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    for k in 0..4u8 {
        image::RgbImage::from_pixel(1500, 1000, image::Rgb([40 + k * 40, 90, 60])).save(dir.join(format!("p{k}.png"))).unwrap();
    }
    {
        let db = library::db::Db::open(&library::db_path()).unwrap();
        library::reconcile::add_root(&db, &root, &|_| {}).unwrap();
    }
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut a = App::new(&cc);
    let mut time = 10.0;
    let mut frame = |a: &mut App, events: Vec<egui::Event>| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 1000.0))), ..Default::default() };
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    };
    a.open_folder_inner(dir.clone());
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.entries.len() < 4 || !a.entries.iter().all(|e| library::preview::standard_store().has(e.image, library::preview::store::Kind::Small)) {
        frame(&mut a, Vec::new());
        assert!(sysdirs::clock::Instant::now() < deadline, "previews of the grid: timeout");
    }
    // the way of the report: a double click on a tile, back to the grid, a double click on another one
    for k in [0, 2, 3] {
        while a.lib.test_cells.len() < 4 || !a.in_grid() {
            frame(&mut a, Vec::new());
            assert!(sysdirs::clock::Instant::now() < deadline, "grid: timeout");
        }
        let (image, rect) = (a.lib.test_cells[k].0, a.lib.test_cells[k].1);
        let pos = rect.center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(&mut a, vec![egui::Event::PointerMoved(pos)]);
        let mut seen = Vec::new();
        for events in [vec![button(true)], vec![button(false)], vec![button(true)], vec![button(false)]] {
            frame(&mut a, events);
        }
        while seen.last() != Some(&"photo") {
            frame(&mut a, Vec::new());
            assert!(!a.in_grid(), "double click opens the single view");
            seen.push(a.screen.shows());
            assert!(sysdirs::clock::Instant::now() < deadline, "photo {k}: timeout, {seen:?}");
        }
        assert_eq!(a.lib.active_image(), Some(image));
        eprintln!("photo {k}: {seen:?}");
        assert!(seen.iter().all(|s| matches!(*s, "stand-in" | "photo")), "photo {k}: {seen:?}");
        a.to_grid();
        a.lib.test_cells.clear();
        for _ in 0..15 {
            frame(&mut a, Vec::new());
        }
    }
    a.to_single_image();
    frame(&mut a, Vec::new());
    for i in [2, 3, 1] {
        // edited, and only the preview from before the edit is there: it is shown all the same
        a.entries[i].thumb = None;
        a.entries[i].settings.exposure = -1.5;
        a.entries[i].loaded = true;
        a.select(i, false);
        a.lib.forget_textures();
        assert!(a.lib.small_view(a.entries[i].image).is_none(), "the grid's picture is gone");
        let found = a.find_stand_in(&ctx, i, false).unwrap_or_else(|| panic!("photo {i}: nothing to show although its preview is stored"));
        assert!(found.picture.size().x > 0.0);
    }
    // the fields of the comparison find their previews in the store the same way, all at once
    a.lib.forget_textures();
    a.current = None;
    let images: Vec<i64> = a.entries.iter().map(|e| e.image).collect();
    for image in images {
        assert!(a.compare_field_has_picture(&ctx, image), "comparison: nothing to show for {image}");
    }
    // an edit made in the grid stores a new view: the one read before is not shown again
    let (image, owner) = (a.entries[2].image, crate::browse::owner(&a.entries[2].path, None));
    let store = library::preview::standard_store();
    let mark = |fp| library::preview::store::Mark { look: library::preview::store::Look::Developed, fp: Some(fp), src: None, rev: 0 };
    let mut view = |a: &mut App, fp: u64, w: u32| {
        store.write(image, library::preview::store::Kind::Small, &image::RgbImage::from_pixel(w, 60, image::Rgb([9, 9, 9])), &mark(fp), library::preview::store::Space::Force);
        crate::browse::set_developed(image, owner, fp);
        a.developed_view(&ctx, image, owner).expect("a stored view").size()
    };
    assert_eq!(view(&mut a, 0x51, 90), [90, 60]);
    assert_eq!(view(&mut a, 0x52, 120), [120, 60], "the view stored last");
    // turned in the grid, the previews not turned yet: drawn turned, as on the tile
    let size = |a: &mut App| a.find_stand_in(&ctx, 2, false).unwrap().picture.size();
    let before = size(&mut a);
    a.lib.turned.add(image, 1);
    assert_eq!(size(&mut a), egui::vec2(before.y, before.x));
    a.lib.turned.clear(image);
    let _ = sysdirs::vfs::remove_dir_all(&root);
}
