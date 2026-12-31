//! Menus and drop-down lists show their last row in full. egui measures a popup once in an invisible pass, and a
//! scrolling list inside it never grows beyond that measure: rows that come out higher when shown push the last one
//! below the edge.

use eframe::egui;

use crate::lr;

/// Opens the popup behind the first widget that `draw` returns and gives how much of the text `last` is cut off at the
/// bottom once the popup stands (`None`: not painted at all).
fn cut(last: &str, mut draw: impl FnMut(&mut egui::Ui) -> egui::Rect) -> Option<f32> {
    let ctx = egui::Context::default();
    lr::apply_theme(&ctx);
    let mut time = 0.0;
    let mut frame = |events: Vec<egui::Event>| {
        time += 0.1;
        let mut button = egui::Rect::NOTHING;
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 800.0))), events, time: Some(time), ..Default::default() };
        let out = crate::ui_test::run(&ctx, raw, |ui| button = draw(ui));
        (button, out)
    };
    frame(vec![]);
    let pos = frame(vec![]).0.center();
    let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(vec![egui::Event::PointerMoved(pos)]);
    frame(vec![press(true)]);
    frame(vec![press(false)]);
    for _ in 0..6 {
        frame(vec![]);
    }
    let out = frame(vec![]).1;
    out.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == last => Some((t.visual_bounding_rect().bottom() - s.clip_rect.bottom()).max(0.0)),
        _ => None,
    })
}

const ROWS: [&str; 7] = ["A", "B", "C", "D", "E", "F", "Z"];

/// Rows whose content is lower than a control: they measure low and are drawn at the height of a control.
fn low_row(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(egui::RichText::new("head").small());
    });
}

#[test]
fn a_list_menu_with_low_rows_shows_its_last_entry() {
    let got = cut("Z", |ui| {
        let r = ui.button("open");
        egui::Popup::menu(&r).show(|ui| {
            lr::list_menu(ui, "low", ROWS.len(), |ui, _| {
                for t in ROWS {
                    low_row(ui);
                    let _ = ui.selectable_label(false, t);
                }
            })
        });
        r.rect
    });
    assert_eq!(got, Some(0.0));
}

/// Without a scrolling list the popup corrects itself in the next frame.
#[test]
fn a_plain_menu_with_low_rows_shows_its_last_entry() {
    let got = cut("Z", |ui| {
        let r = ui.button("open");
        egui::Popup::menu(&r).show(|ui| {
            for t in ROWS {
                low_row(ui);
                let _ = ui.selectable_label(false, t);
            }
        });
        r.rect
    });
    assert_eq!(got, Some(0.0));
}

#[test]
fn the_crop_formats_show_their_last_row() {
    let _g = crate::ui_test::app_lock();
    for f in [(65, 24), (11, 8), (7, 6)] {
        crate::crop_formats::add(f, &[]);
    }
    let got = cut(crate::tr("Als Format merken"), |ui| {
        ui.set_max_width(300.0);
        let r = ui.cursor();
        crate::crop_format_menu::row(ui, Some(1.5), 1.5, false, None);
        egui::Rect::from_center_size(egui::pos2(r.left() + 140.0, r.top() + 10.0), egui::Vec2::ZERO)
    });
    while !crate::crop_formats::list().is_empty() {
        crate::crop_formats::remove(0);
    }
    assert_eq!(got, Some(0.0));
}
