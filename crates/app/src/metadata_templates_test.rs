//! Tests of the window's changes and steps (no files, no library).

use super::window::Window;
use super::*;
use library::meta_fields::FieldId;
use library::metadata_template::Values;

fn template(id: &str, folder: &str) -> Template {
    Template { id: id.into(), name: id.into(), folder: folder.into(), values: Values::default() }
}

fn window() -> Window {
    let mut list = vec![template("b", "Kunden"), template("a", ""), template("c", "Kunden")];
    mt::sort(&mut list);
    Window::new(list, None, None, Vec::new(), false)
}

fn names(w: &Window) -> Vec<(String, String)> {
    w.templates().iter().map(|t| (t.folder.clone(), t.name.clone())).collect()
}

/// New, duplicate, move, rename a folder, delete: each is one step back and one forward.
#[test]
fn every_change_is_a_step() {
    let mut w = window();
    let start = names(&w);
    assert_eq!(w.current().map(|t| t.name.as_str()), Some("a"));
    w.duplicate(0.0);
    assert_eq!(w.current().map(|t| t.name.as_str()), Some("a 2"));
    w.set_folder(None, "Kunden", 0.0);
    w.set_folder(Some("Kunden"), " Agentur ", 0.0);
    assert_eq!(folders(w.templates()), ["Agentur"]);
    let moved = names(&w);
    w.delete(0.0);
    assert_eq!(w.templates().len(), 3);
    w.step(false, 0.0);
    assert_eq!(names(&w), moved, "the deleted one is back");
    assert_eq!(w.current().map(|t| t.name.as_str()), Some("a 2"), "and shown");
    for _ in 0..3 {
        w.step(false, 0.0);
    }
    assert_eq!(names(&w), start);
    for _ in 0..3 {
        w.step(true, 0.0);
    }
    assert_eq!(names(&w), moved);
}

/// A deleted template keeps its id for ⌘Z: a new one of the same name gets another file.
#[test]
fn a_new_one_never_takes_the_file_of_a_deleted_one() {
    let mut w = window();
    w.delete(0.0);
    w.add("a", Values::default(), 0.0);
    assert_eq!(w.current().map(|t| t.id.as_str()), Some("a-2"));
}

/// Ticks: a value waits while its field is not ticked, a group never ticks empty fields.
#[test]
fn ticks_keep_the_values() {
    use window::{set_tick, toggle_part};
    let (mut v, mut aside) = (Values::default(), Values::default());
    v.texts.insert(FieldId::City, "Rom".into());
    set_tick(&mut v, &mut aside, Item::Text(FieldId::City), false);
    assert!(v.is_empty());
    let part = Part::ALL.into_iter().find(|p| p.items().contains(&Item::Text(FieldId::City))).unwrap();
    toggle_part(&mut v, &mut aside, part);
    assert_eq!(v.texts.iter().map(|(k, t)| (*k, t.as_str())).collect::<Vec<_>>(), [(FieldId::City, "Rom")]);
    // ticked on purpose while empty: that empties the photo's
    set_tick(&mut v, &mut aside, Item::Text(FieldId::Country), true);
    assert_eq!(v.texts[&FieldId::Country], "");
    toggle_part(&mut v, &mut aside, part);
    assert!(v.is_empty());
}

/// The list in a combo box shows every row whole: its popup is as high as the rows are once it is shown (it is measured
/// before, and a row that is lower then cuts off the last one).
#[test]
fn the_choice_shows_its_last_row() {
    let list = [template("Rights", ""), template("Agency", "Clients"), template("Rome", "Travel")];
    let ctx = egui::Context::default();
    lr::apply_theme(&ctx);
    let at = egui::pos2(60.0, 20.0);
    let click = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let (mut last, mut visible) = (egui::Rect::NOTHING, egui::Rect::NOTHING);
    for frame in 0..12 {
        let events = match frame {
            2 => vec![egui::Event::PointerMoved(at)],
            3 => vec![click(true)],
            4 => vec![click(false)],
            _ => Vec::new(),
        };
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 800.0))), time: Some(frame as f64 * 0.3), events, ..Default::default() };
        let _ = ctx.run_ui(input, |ui| {
            lr::combo("choice").selected_text("x").width(200.0).height(f32::INFINITY).show_ui(ui, |ui| {
                lr::list_menu(ui, "choice", list.len(), |ui, filter| {
                    entries(ui, filter, &list, Some(""));
                    last = ui.selectable_label(false, "last").rect;
                    visible = ui.clip_rect();
                });
            });
        });
    }
    assert!(last.is_positive() && last.bottom() <= visible.bottom(), "last row {last:?}, visible {visible:?}");
}
