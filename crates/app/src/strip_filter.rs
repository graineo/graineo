//! Sort and filter at the filmstrip, in every module (1.9.0, concept docs/konzepte/filmstreifen-filter.html).
//!
//! The funnel in the filmstrip header is a button: it opens a small field above the filmstrip with the sort order
//! (as in the library) and the filters needed while looking through photos (flag, minimum stars, label). Next to it
//! two compact shortcuts: a stars button (shows the minimum, a click steps 0 → 1 … 5 → off, a right click opens the
//! choice) and a label button (shows the chosen colour, a click opens the five colours).
//!
//! There is no state of its own: everything reads and writes the library's one filter state
//! ([`LibraryView`]), the same the filter block of the library uses.

use crate::library_ui::LibraryView;
use crate::lr;

/// Which overlay of the filmstrip filter is open (one at a time; egui memory, not persisted).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Open {
    #[default]
    None,
    /// The whole field (funnel)
    Field,
    /// Choice of the minimum stars (right click on the stars button)
    Stars,
    /// The five colours (label button)
    Labels,
}

/// What the header asks the caller to do after drawing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// "Mehr in der Bibliothek": switch to the library with the filter block's columns open
    MoreInLibrary,
}

/// The stars button's click: 0 → 1 → … → 5 → 0 (off).
pub fn next_stars(n: u8) -> u8 {
    if n >= 5 { 0 } else { n + 1 }
}

/// Text of the stars button: "★3" for a minimum, "★" alone while off.
pub fn stars_text(n: u8) -> String {
    if n == 0 { "★".to_string() } else { format!("★{n}") }
}

/// The first chosen label (1 … 5) of the label bits, for the colour of the label button.
pub fn first_label(bits: u8) -> Option<u8> {
    (1..=5u8).find(|l| bits & (1 << l) != 0)
}

fn open_id() -> egui::Id {
    egui::Id::unique("strip-filter-open")
}

/// Test hook `GRAINEO_STRIP_FILTER_OPEN=1` (only with `GRAINEO_DATA_DIR`): opens the filter field once, as a click on
/// the funnel would (screenshots of the field without mouse control).
fn test_open_once() -> bool {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    engine::env::var_os("GRAINEO_DATA_DIR").is_some()
        && engine::env::var("GRAINEO_STRIP_FILTER_OPEN").is_ok_and(|v| v == "1")
        && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed)
}

fn open_state(ctx: &egui::Context) -> Open {
    ctx.data(|d| d.get_temp(open_id()).unwrap_or_default())
}

/// Is one of the filter's overlays open (it closes itself on Esc)?
pub fn any_open(ctx: &egui::Context) -> bool {
    open_state(ctx) != Open::None
}

fn set_open(ctx: &egui::Context, o: Open) {
    ctx.data_mut(|d| d.insert_temp(open_id(), o));
}

/// The funnel and the two shortcuts, drawn into a right-to-left header row (funnel rightmost of the three, as before;
/// the flag cells are drawn by the caller between them). Returns an action for the caller.
///
/// Order right to left: label button, stars button (left of the flag cells the caller draws), funnel.
pub fn funnel(ui: &mut egui::Ui, lib: &mut LibraryView, h: f32) -> Option<Action> {
    let ctx = ui.ctx().clone();
    let open = open_state(&ctx);
    let r = lr::ghost_icon_button(ui, lr::Icon::Funnel, h.min(lr::ICON_BUTTON), 13.0, open == Open::Field, true);
    lr::hover_tip(ui, &r, crate::tr("Sortieren und filtern"));
    if lib.any_filter() {
        // gold dot: a filter is active (thin mark, the only gold of the strip)
        ui.painter().circle_filled(r.rect.right_top() + egui::vec2(-4.0, 4.0), 2.5, lr::GOLD());
    }
    if r.clicked() || test_open_once() {
        set_open(&ctx, if open == Open::Field { Open::None } else { Open::Field });
    }
    if open_state(&ctx) == Open::Field {
        return field(&ctx, lib, r.rect);
    }
    None
}

/// Stars and label shortcut buttons (drawn right to left: label first, then stars).
pub fn shortcuts(ui: &mut egui::Ui, lib: &mut LibraryView, h: f32) {
    let ctx = ui.ctx().clone();
    // label button: the chosen colour, a click opens the five colours
    let labels = lib.label_filter();
    let (lr_rect, lresp) = ui.allocate_exact_size(egui::vec2(22.0, h), egui::Sense::click());
    if lresp.hovered() {
        ui.painter().rect_filled(lr_rect, 0.0, lr::HOVER_FILL());
    }
    let sw = egui::Rect::from_center_size(lr_rect.center(), egui::vec2(10.0, 10.0));
    match first_label(labels) {
        Some(l) => {
            ui.painter().rect_filled(sw, 0.0, lr::LABEL(l));
        }
        None => {
            ui.painter().rect_stroke(sw, 0.0, egui::Stroke::new(1.0, lr::TEXT_DIM()), egui::StrokeKind::Inside);
        }
    }
    lr::hover_tip(ui, &lresp, crate::tr("Filter: Etikett"));
    if lresp.clicked() {
        set_open(&ctx, if open_state(&ctx) == Open::Labels { Open::None } else { Open::Labels });
    }
    // stars button: shows the minimum, a click steps on, a right click opens the choice
    let n = lib.stars_min();
    let text = stars_text(n);
    let font = egui::FontId::proportional(11.0);
    let g = ui.painter().layout_no_wrap(text, font, if n > 0 { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
    let (sr, sresp) = ui.allocate_exact_size(egui::vec2((g.size().x + 10.0).max(24.0), h), egui::Sense::click());
    if sresp.hovered() {
        ui.painter().rect_filled(sr, 0.0, lr::HOVER_FILL());
    }
    ui.painter().galley(sr.center() - g.size() / 2.0, g, lr::TEXT());
    lr::hover_tip(ui, &sresp, crate::tr("Filter: Sterne ab (Klick: weiter, Rechtsklick: Auswahl)"));
    if sresp.clicked() {
        lib.set_stars_min(next_stars(n));
    }
    if sresp.secondary_clicked() {
        set_open(&ctx, if open_state(&ctx) == Open::Stars { Open::None } else { Open::Stars });
    }
    match open_state(&ctx) {
        Open::Stars => small_popup(&ctx, "strip-filter-stars", sr, |ui| star_cells(ui, lib, 22.0)),
        Open::Labels => small_popup(&ctx, "strip-filter-labels", lr_rect, |ui| label_cells(ui, lib, 22.0)),
        _ => {}
    }
}

/// A small overlay above `anchor`; closes on a click outside or Esc.
fn small_popup(ctx: &egui::Context, id: &str, anchor: egui::Rect, add: impl FnOnce(&mut egui::Ui)) {
    let area = egui::Area::new(egui::Id::unique(id)).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM).fixed_pos(anchor.right_top() - egui::vec2(0.0, 4.0)).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(6)).stroke(egui::Stroke::new(1.0, lr::RULE())).show(ui, |ui| {
            ui.horizontal(add);
        });
    });
    close_on_outside(ctx, area.response.rect, anchor);
}

fn close_on_outside(ctx: &egui::Context, popup: egui::Rect, anchor: egui::Rect) {
    let (clicked_outside, esc) = ctx.input(|i| {
        let outside = i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !popup.contains(p) && !anchor.contains(p));
        (outside, i.key_pressed(egui::Key::Escape))
    });
    if clicked_outside || esc {
        set_open(ctx, Open::None);
    }
}

fn star_cells(ui: &mut egui::Ui, lib: &mut LibraryView, h: f32) {
    let n = lib.stars_min();
    let tips: Vec<String> = (1..=5).map(|k| if k == 1 { crate::tr("Mindestens 1 Stern").to_string() } else { crate::trf!("Mindestens {n} Sterne", n = k) }).collect();
    let cells: Vec<_> = (1..=5u8).map(|k| (lr::Cell::Symbol(lr::Icon::Star, if n >= k { lr::STAR_ON() } else { lr::STAR_OFF() }), false, tips[k as usize - 1].as_str())).collect();
    if let Some(i) = lr::cell_group_sized(ui, "strip-filter-star-cells", &cells, 24.0, h).0 {
        let k = i as u8 + 1;
        lib.set_stars_min(if n == k { 0 } else { k });
    }
}

fn label_cells(ui: &mut egui::Ui, lib: &mut LibraryView, h: f32) {
    let names = crate::label_names_ui::tips(false);
    let bits = lib.label_filter();
    let cells: Vec<_> = (1..=5u8).map(|e| (lr::Cell::Color(lr::LABEL(e)), bits & (1 << e) != 0, names[e as usize - 1].as_str())).collect();
    if let Some(i) = crate::label_names_ui::cells(ui, "strip", |ui| lr::cell_group_sized(ui, "strip-filter-label-cells", &cells, 24.0, h).0) {
        lib.toggle_label_filter(i as u8 + 1);
    }
}

/// The field above the funnel: sort order and direction, flag, stars, label, "Alle Filter aufheben",
/// "Mehr in der Bibliothek".
fn field(ctx: &egui::Context, lib: &mut LibraryView, anchor: egui::Rect) -> Option<Action> {
    let mut action = None;
    const H: f32 = 22.0;
    let area = egui::Area::new(egui::Id::unique("strip-filter-field")).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM).fixed_pos(anchor.right_top() - egui::vec2(0.0, 4.0)).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(10)).stroke(egui::Stroke::new(1.0, lr::RULE())).show(ui, |ui| {
            ui.set_width(300.0);
            ui.spacing_mut().item_spacing = egui::vec2(lr::ITEM_GAP, 6.0);
            lr::subheading(ui, "Sortieren");
            ui.horizontal(|ui| {
                let offered = lib.sort_indexes_offered();
                let names: Vec<String> = offered.iter().map(|&i| crate::tr(LibraryView::SORT_NAMES[i]).to_string()).collect();
                let cur = lib.sort_index();
                let cells: Vec<_> = names.iter().zip(&offered).map(|(n, &i)| (lr::Cell::Text(n.as_str(), 10.5, lr::TEXT()), i == cur, "")).collect();
                if let Some(k) = lr::cell_group_sized(ui, "strip-filter-sort", &cells, if offered.len() > 3 { 60.0 } else { 74.0 }, H).0 {
                    if offered[k] != cur {
                        lib.set_sort_index(offered[k]);
                    }
                }
                let (arrow, hint) = lib.sort_direction();
                if lr::icon_button_sized(ui, arrow, false, &hint, egui::vec2(lr::ICON_BUTTON, H), 14.0) {
                    lib.toggle_sort_reversed();
                }
            });
            // the text fields (same entries as the filter block's menu)
            lib.strip_sort_fields(ui, H);
            ui.add_space(4.0);
            lr::subheading(ui, "Filtern");
            ui.horizontal(|ui| {
                lr::field_label(ui, "Markierung");
                let f = lib.flag_filter();
                let cells = [
                    (lr::Cell::Flag(1), f & 1 != 0, "Markierte zeigen"),
                    (lr::Cell::Flag(0), f & 2 != 0, "Unmarkierte zeigen"),
                    (lr::Cell::Flag(-1), f & 4 != 0, "Abgelehnte zeigen"),
                ];
                if let Some(k) = lr::cell_group_sized(ui, "strip-filter-flags", &cells, 26.0, H).0 {
                    lib.toggle_flag_filter(k);
                }
            });
            ui.horizontal(|ui| {
                lr::field_label(ui, "Sterne ab");
                star_cells(ui, lib, H);
            });
            ui.horizontal(|ui| {
                lr::field_label(ui, "Etikett");
                label_cells(ui, lib, H);
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let any = lib.any_filter();
                let b = ui.add_enabled_ui(any, |ui| lr::secondary_button_sized(ui, None, "Alle Filter aufheben", 0.0, H)).inner;
                if b.clicked() && any {
                    lib.clear_filters();
                }
                // the browser version has no library to switch to: left out there
                if crate::web_limits::available(crate::web_limits::Feature::Library) {
                    let m = lr::secondary_button_sized(ui, None, "Mehr in der Bibliothek", 0.0, H);
                    lr::hover_tip(ui, &m, crate::tr("Alle Filter in der Bibliothek zeigen"));
                    if m.clicked() {
                        action = Some(Action::MoreInLibrary);
                    }
                }
            });
        });
    });
    close_on_outside(ctx, area.response.rect, anchor);
    if action.is_some() {
        set_open(ctx, Open::None);
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_button_cycles_through_off() {
        let mut n = 0;
        let mut seen = Vec::new();
        for _ in 0..7 {
            n = next_stars(n);
            seen.push(n);
        }
        assert_eq!(seen, [1, 2, 3, 4, 5, 0, 1]);
        assert_eq!(stars_text(0), "★");
        assert_eq!(stars_text(3), "★3");
    }

    #[test]
    fn label_button_shows_first_chosen_colour() {
        assert_eq!(first_label(0), None);
        assert_eq!(first_label((1 << 3) | (1 << 5)), Some(3));
    }
}
