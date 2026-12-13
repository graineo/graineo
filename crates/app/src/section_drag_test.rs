//! Dragging a section header with real pointer events (press, moves, release through `raw_input_hook` and the whole
//! `App`): a section in a second zone on the left is dragged back into the Edit tray. While it is held over the tray a
//! gap opens where it would go, and it lands exactly there – not at its old place in the order (QA 1.8.0-test.4).
//!
//! Needs `GRAINEO_DATA_DIR`. A synthetic photo.

use crate::panel_zones::{Side, Target};
use crate::*;
use eframe::App as _;

#[test]
fn section_back_from_a_zone_lands_at_the_gap() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let dir = sysdirs::temp_dir().join(format!("graineo-section-drag-{}", sysdirs::process::id()));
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
        let mut input = egui::RawInput { time: Some(time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 1300.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(5));
    };
    a.open_folder_inner(dir.clone());
    a.tab = Tab::Develop;
    a.choose_tool(crate::workspace::ToolTab::Edit);
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.current.as_ref().is_none_or(|c| c.texture.is_none()) {
        frame(&mut a, vec![]);
        assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
    }
    // the app tests share the data folder: start from the default arrangement and order
    clean_layout();
    // white balance in a second zone on the left
    assert!(crate::panel_zones::change(|z| z.move_to("edit/white_balance", Target::NewZone(Side::Left))));
    for _ in 0..40 {
        frame(&mut a, vec![]);
    }
    let head = crate::panel_zones::slot_rect_for_test("edit/white_balance").expect("white balance drawn in its zone");
    let (tray, slots, _) = crate::section_dock::tray_for_test("edit");
    let tray = tray.expect("Edit tray drawn");
    assert!(slots.len() >= 3 && !slots.iter().any(|s| s.0 == "white_balance"));
    let from = egui::pos2(head.left() + 40.0, head.top() + 12.0);
    let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    // (a tall window, as the test below: with Tone open, a 900 pt window shows only one header above the drop field)
    // pick up and hold over the photo (no gap opens in the tray yet): the drop field for a new zone opens at the
    // bottom of the right side
    let over = egui::pos2((head.right() + tray.left()) / 2.0, 400.0);
    frame(&mut a, vec![egui::Event::PointerMoved(from)]);
    frame(&mut a, vec![btn(from, true)]);
    for i in 1..=12 {
        frame(&mut a, vec![egui::Event::PointerMoved(from + (over - from) * (i as f32 / 12.0))]);
    }
    for _ in 0..20 {
        frame(&mut a, vec![egui::Event::PointerMoved(over)]);
    }
    // the target: the upper part of the header of the lowest later section above the drop field (and the screen
    // bottom) → right before it. Not a fixed screen height: how far down a header lies depends on the sections above
    // (Tone grew with Fill Light for every photo kind, 1.9.2, and pushed "presence" into the drop field).
    let bottom = crate::panel_zones::drop_field_for_test(Side::Right).map_or(850.0, |f| f.top() - crate::lr::GAP);
    // The gap is judged on the slots as drawn (with the gap open): coming from above, a gap first opens before the
    // section above the target and pushes the target down by one gap – aim at the target's header where it is drawn
    // then, as the user's pointer would follow it.
    let shift = crate::sections::card::slot_gap() + 6.0;
    let t = slots.iter().rposition(|s| s.1 + shift < bottom).filter(|i| *i > 0).expect("a second section on screen");
    let target = slots[t].0.clone();
    let to = egui::pos2(tray.center().x, slots[t].1 + shift);
    for i in 1..=12 {
        frame(&mut a, vec![egui::Event::PointerMoved(over + (to - over) * (i as f32 / 12.0))]);
    }
    for _ in 0..10 {
        frame(&mut a, vec![egui::Event::PointerMoved(to)]);
    }
    let (_, _, gap) = crate::section_dock::tray_for_test("edit");
    assert_eq!(gap, Some(Some(target.clone())), "a gap opens before {target} while held");
    frame(&mut a, vec![btn(to, false)]);
    for _ in 0..20 {
        frame(&mut a, vec![]);
    }
    assert!(crate::panel_zones::placement("edit", "white_balance").is_none(), "back in the tray");
    let order = crate::sections::geometry::shown_order("edit");
    let i = order.iter().position(|k| k == "white_balance").expect("white balance shown once");
    assert_eq!(order.iter().filter(|k| *k == "white_balance").count(), 1);
    assert_eq!(order.get(i + 1), Some(&target), "it lands where it was let go: {order:?}");
    let _ = sysdirs::vfs::remove_dir_all(&dir);
}

/// Every card of the Edit tray stands apart (no ground over another one) and the fill lies below all of them.
fn check_cards(step: &str) {
    let (cards, fill) = crate::sections::card::filled_for_test("edit").unwrap_or_else(|| panic!("{step}: Edit tray drawn as a filled column"));
    let mut sorted = cards.clone();
    sorted.sort_by(|a, b| a.top().total_cmp(&b.top()));
    for w in sorted.windows(2) {
        assert!(w[0].bottom() <= w[1].top() + 0.5, "{step}: a card lies over the next one: {:?} / {:?}", w[0], w[1]);
    }
    if let (Some(f), Some(last)) = (fill, sorted.last()) {
        assert!(f.top() >= last.bottom() + crate::sections::card::gap() - 0.5, "{step}: the fill begins one gap below the last card ({f:?}, {last:?})");
    }
}

/// The user's way through 1.8.0-test.7 (noise and tone equalizer had been moved into a zone on the left in test.6):
/// the Edit tray must show every other section, each once, with the fill below them; tone equalizer dragged back above
/// the first section goes to the top; noise dragged back and let go on the fill goes to the end. In test.7 the card
/// drawn last in code order (a section shown higher up) was drawn down to the bottom and hid every section below it.
#[test]
fn sections_back_from_the_left_stay_visible_and_the_fill_takes_the_end() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let dir = sysdirs::temp_dir().join(format!("graineo-section-fill-{}", sysdirs::process::id()));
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
        let mut input = egui::RawInput { time: Some(time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 1300.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(5));
    };
    a.open_folder_inner(dir.clone());
    a.tab = Tab::Develop;
    a.choose_tool(crate::workspace::ToolTab::Edit);
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.current.as_ref().is_none_or(|c| c.texture.is_none()) {
        frame(&mut a, vec![]);
        assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
    }
    // the app tests share the data folder: start from the default arrangement and order
    clean_layout();
    // as after test.6: noise and tone equalizer in a second zone on the left
    assert!(crate::panel_zones::change(|z| z.move_to("edit/noise", Target::NewZone(Side::Left))));
    assert!(crate::panel_zones::change(|z| z.move_to("edit/tone_equalizer", Target::Zone { side: Side::Left, zone: 1, index: 1 })));
    for _ in 0..30 {
        frame(&mut a, vec![]);
    }
    // all sections of the tray closed: the content ends above the bottom, the fill shows
    crate::section_dock::set_all_for_test("edit", false);
    for _ in 0..40 {
        frame(&mut a, vec![]);
    }
    let all_once = |step: &str| {
        let order = crate::sections::geometry::shown_order("edit");
        for k in crate::sections::geometry::code_order("edit") {
            let n = order.iter().filter(|o| **o == k).count();
            let away = crate::panel_zones::in_zone("edit", &k);
            assert_eq!(n, usize::from(!away), "{step}: {k} shown {n} times in {order:?}");
        }
        order
    };
    let order = all_once("start");
    assert!(order.len() >= 5, "the other sections are in the tray: {order:?}");
    check_cards("start");
    assert!(crate::sections::card::filled_for_test("edit").and_then(|c| c.1).is_some(), "collapsed sections leave room: a fill below them");
    let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let drag = |frame: &mut dyn FnMut(&mut App, Vec<egui::Event>), a: &mut App, from: egui::Pos2, to: egui::Pos2| {
        frame(a, vec![egui::Event::PointerMoved(from)]);
        frame(a, vec![btn(from, true)]);
        for i in 1..=12 {
            frame(a, vec![egui::Event::PointerMoved(from + (to - from) * (i as f32 / 12.0))]);
        }
        for _ in 0..10 {
            frame(a, vec![egui::Event::PointerMoved(to)]);
        }
        let held = crate::section_dock::tray_for_test("edit").2;
        frame(a, vec![btn(to, false)]);
        for _ in 0..30 {
            frame(a, vec![]);
        }
        held
    };
    // tone equalizer from the zone onto the upper part of the first section's header: to the top
    let head = crate::panel_zones::slot_rect_for_test("edit/tone_equalizer").expect("tone equalizer in its zone");
    let (tray, slots, _) = crate::section_dock::tray_for_test("edit");
    let tray = tray.expect("Edit tray drawn");
    let first = slots[0].0.clone();
    drag(&mut frame, &mut a, egui::pos2(head.left() + 40.0, head.top() + 12.0), egui::pos2(tray.center().x, slots[0].1 + 6.0));
    let order = all_once("tone equalizer back on top");
    assert_eq!(order.first().map(String::as_str), Some("tone_equalizer"), "{order:?}");
    assert_eq!(order.get(1), Some(&first));
    check_cards("tone equalizer back on top");
    // noise from the zone, let go on the fill: to the end (all closed again: the section back on top came open)
    crate::section_dock::set_all_for_test("edit", false);
    for _ in 0..40 {
        frame(&mut a, vec![]);
    }
    let head = crate::panel_zones::slot_rect_for_test("edit/noise").expect("noise in its zone");
    let fill = crate::sections::card::filled_for_test("edit").and_then(|c| c.1).expect("a fill");
    let held = drag(&mut frame, &mut a, egui::pos2(head.left() + 40.0, head.top() + 12.0), egui::pos2(fill.center().x, fill.top() + (fill.height() / 2.0).min(60.0)));
    assert_eq!(held, Some(None), "over the fill the section would go to the end");
    let order = all_once("noise back at the end");
    assert_eq!(order.last().map(String::as_str), Some("noise"), "{order:?}");
    check_cards("noise back at the end");
    // inside the tray: the first section dragged onto the fill goes to the end as well
    crate::section_dock::set_all_for_test("edit", false);
    for _ in 0..40 {
        frame(&mut a, vec![]);
    }
    let (tray, slots, _) = crate::section_dock::tray_for_test("edit");
    let tray = tray.unwrap();
    let fill = crate::sections::card::filled_for_test("edit").and_then(|c| c.1).expect("a fill");
    let held = drag(&mut frame, &mut a, egui::pos2(tray.center().x, slots[0].1 + 12.0), egui::pos2(fill.center().x, fill.top() + 20.0));
    assert_eq!(held, Some(None), "over the fill the section would go to the end");
    let order = all_once("re-sorted onto the fill");
    assert_eq!(order.last().map(String::as_str), Some("tone_equalizer"), "{order:?}");
    check_cards("re-sorted onto the fill");
    clean_layout();
    let _ = sysdirs::vfs::remove_dir_all(&dir);
}

/// Default zones and order of the Edit tray (the next test finds what it expects).
fn clean_layout() {
    crate::panel_zones::reset();
    crate::section_dock::change("edit", |l| *l = Default::default());
}

/// 1.8.0-test.7 (user): with Presence in a second zone below the Edit tray and the sections closed, the last card of
/// the tray and the card in the zone stood 14 pt apart instead of the card gap (the home zone kept 8 pt below its
/// content, the zones another 6 pt between them). Two neighbouring cards are always exactly one card gap apart.
#[test]
fn a_zone_below_the_tray_starts_one_card_gap_below_its_last_card() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let dir = sysdirs::temp_dir().join(format!("graineo-section-zone-gap-{}", sysdirs::process::id()));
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
    let mut frame = |a: &mut App| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 1300.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(5));
    };
    a.open_folder_inner(dir.clone());
    a.tab = Tab::Develop;
    a.choose_tool(crate::workspace::ToolTab::Edit);
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.current.as_ref().is_none_or(|c| c.texture.is_none()) {
        frame(&mut a);
        assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
    }
    clean_layout();
    assert!(crate::panel_zones::change(|z| z.move_to("edit/presence", Target::NewZone(Side::Right))));
    crate::section_dock::set_all_for_test("edit", false);
    for _ in 0..60 {
        frame(&mut a);
    }
    let gap = crate::sections::card::gap();
    let (_, slots, _) = crate::section_dock::tray_for_test("edit");
    let (last, top, h) = slots.last().cloned().expect("the tray's sections");
    // a closed card is its header; its slot reaches one gap below it
    let card_bottom = top + h - gap;
    let zone = crate::panel_zones::slot_rect_for_test("edit/presence").expect("presence drawn in its zone");
    assert!((zone.top() - card_bottom - gap).abs() < 0.75, "the last card of the tray ({last}, bottom {card_bottom}) and the card in the zone (top {}) lie {} apart, not {gap}", zone.top(), zone.top() - card_bottom);
    // within the tray every two neighbours as well
    for w in slots.windows(2) {
        assert!((w[1].1 - (w[0].1 + w[0].2)).abs() < 0.5, "slots follow each other: {w:?}");
        assert!((w[0].2 - (crate::sections::card::HEAD_H + gap)).abs() < 0.5, "a closed card and one gap: {w:?}");
    }
    clean_layout();
    let _ = sysdirs::vfs::remove_dir_all(&dir);
}

/// S7/S8: in a further zone the first pass after switching views placed the slots one card gap too close (the gap was
/// measured from the zone's last drawn section, none yet), and a section drawn before the one above it in its tray's code
/// had no height to stand below (overlap for a pass). Every pass shown: the zone's cards follow each other one card gap
/// apart – all closed, and with the upper one open (its height unknown when the lower one is placed).
#[test]
fn the_cards_of_a_zone_stand_one_gap_apart_from_the_first_pass_on() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let dir = sysdirs::temp_dir().join(format!("graineo-section-zone-first-{}", sysdirs::process::id()));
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
    let mut frame = |a: &mut App| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 1300.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(5));
    };
    a.open_folder_inner(dir.clone());
    a.tab = Tab::Develop;
    a.choose_tool(crate::workspace::ToolTab::Edit);
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.current.as_ref().is_none_or(|c| c.texture.is_none()) {
        frame(&mut a);
        assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
    }
    clean_layout();
    // the tone curve is drawn after the white balance in the tray's code: in the zone it stands above it
    // "S/W-Mischung" is not drawn for a colour photo: a placeholder card in its slot, a card like the others
    const ZONE: [&str; 4] = ["edit/tone_curve", "edit/white_balance", "edit/bw_layer_mix", "edit/presence"];
    for (k, it) in ZONE.iter().enumerate() {
        let t = if k == 0 { Target::NewZone(Side::Left) } else { Target::Zone { side: Side::Left, zone: 1, index: k } };
        assert!(crate::panel_zones::change(|z| z.move_to(it, t)));
    }
    crate::section_dock::set_all_for_test("edit", false);
    let gap = crate::sections::card::gap();
    let check = |step: &str| -> bool {
        let slots: Vec<Option<egui::Rect>> = ZONE.iter().map(|it| crate::panel_zones::slot_rect_for_test(it)).collect();
        if slots.iter().any(|s| s.is_none()) {
            return false;
        }
        for (k, w) in slots.windows(2).enumerate() {
            let (a, b) = (w[0].unwrap(), w[1].unwrap());
            assert!((b.top() - a.bottom() - gap).abs() < 0.5, "{step}: {} (bottom {}) and {} (top {}) lie {} apart, not {gap}", ZONE[k], a.bottom(), ZONE[k + 1], b.top(), b.top() - a.bottom());
        }
        true
    };
    let mut seen = 0;
    for i in 0..30 {
        frame(&mut a);
        seen += check(&format!("closed, frame {i}")) as usize;
    }
    assert!(seen > 20, "the zone's sections were drawn ({seen} frames)");
    let ph = crate::panel_zones::placeholders();
    assert_eq!(ph.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["edit/bw_layer_mix"], "the placeholder cards of the zone");
    // the tone curve open; away to the library (nothing of the zone drawn there) and back: the first pass knows no height
    crate::sections::runtime::set_open("edit/tone_curve", true);
    for _ in 0..10 {
        frame(&mut a);
    }
    let open_h = crate::panel_zones::slot_rect_for_test("edit/tone_curve").expect("tone curve drawn").height();
    assert!(open_h > crate::sections::card::HEAD_H + 20.0, "the tone curve is open ({open_h})");
    a.tab = Tab::Library;
    for _ in 0..5 {
        frame(&mut a);
    }
    a.tab = Tab::Develop;
    let mut seen = 0;
    for i in 0..20 {
        frame(&mut a);
        seen += check(&format!("tone curve open, frame {i} after the view switch")) as usize;
    }
    assert!(seen > 10, "the zone's sections were drawn again ({seen} frames)");
    crate::sections::runtime::set_open("edit/tone_curve", false);
    clean_layout();
    let _ = sysdirs::vfs::remove_dir_all(&dir);
}
