//! The window "Metadatenfelder" (menu ⋯ of METADATEN → "Felder anpassen …"): not modal, every change acts at once in
//! the panel behind it. On top the ready-made sets, a search (names, tag names and values) and "Nur mit Wert"; left all
//! fields of the catalogue in groups with a tick and the active photo's value in grey, right the fields shown in their
//! order (↑/↓ move, × leaves out). "Satz zurücksetzen" goes back to the set the own list started from; "Fertig" and
//! Esc close. Never higher than the app window: the lists scroll.

use std::sync::Mutex;

use egui::Vec2;
use library::meta_fields::{self, FieldId, Group, Preset};

use crate::info_fields;
#[cfg(test)]
use crate::info_fields::Values;
use crate::lr;

const SIZE: Vec2 = Vec2::new(660.0, 540.0);
const RIGHT_W: f32 = 220.0;
const ROW_H: f32 = 22.0;

#[derive(Default)]
struct State {
    search: String,
    only_value: bool,
    /// the test hook's search and switch taken over once
    hooked: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Draw the window while it is open (every frame, from the app).
pub fn show(ctx: &egui::Context) {
    // reading the choice applies a test hook that opens the window
    let _ = info_fields::choice();
    if !info_fields::window_open() {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(State::default);
    if !st.hooked {
        st.hooked = true;
        if let Some(t) = info_fields::test_hook() {
            st.search = t.search.unwrap_or_default();
            st.only_value = t.only_value;
        }
    }
    let content = ctx.content_rect();
    let size = SIZE.min(content.size() - Vec2::splat(24.0)).max(Vec2::new(360.0, 260.0));
    let mut open = true;
    let mut done = false;
    egui::Window::new(egui::RichText::new(crate::tr("Metadatenfelder")).font(lr::semibold(15.0)))
        .id(egui::Id::unique("info-fields-window"))
        .order(egui::Order::Foreground)
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .fixed_size(size - Vec2::new(24.0, 20.0))
        .default_pos(content.center() - size / 2.0)
        .constrain_to(content)
        .frame(egui::Frame::window(&ctx.global_style()).inner_margin(egui::Margin::symmetric(12, 10)).corner_radius(0.0))
        .show(ctx, |ui| done = body(ui, st, size.y));
    if !open || done || ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.egui_wants_keyboard_input() {
        info_fields::set_window_open(false);
    }
}

/// The content; returns "Fertig" pressed.
fn body(ui: &mut egui::Ui, st: &mut State, height: f32) -> bool {
    let mut c = info_fields::choice();
    let before = c.clone();
    let values = info_fields::preview();
    // sets
    ui.horizontal(|ui| {
        lr::field_label_w(ui, crate::tr("Satz"), 48.0);
        let mut options: Vec<(Preset, &str)> = Preset::FIXED.iter().map(|p| (*p, crate::tr(p.label()))).collect();
        if c.has_custom() {
            options.push((Preset::Custom, crate::tr(Preset::Custom.label())));
        }
        let mut p = c.preset;
        if lr::segmented_pad(ui, &mut p, &options, 8.0) {
            c.choose(p);
        }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        // the switch at the right end, the search takes the rest with a clear gap (never touching it)
        let w = (ui.available_width() - 220.0).max(120.0);
        lr::search_field(ui, &mut st.search, "info-fields-search", crate::tr("Feld suchen …"), w);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            lr::switch_text(ui, &mut st.only_value, "Nur mit Wert");
        });
    });
    ui.add_space(8.0);
    let shown = c.fields();
    // header 24 + 6 + search 24 + 8, lists, footer 8 + 24, window title ~ 36
    let list_h = (height - 160.0).max(80.0);
    let needle = st.search.trim().to_lowercase();
    ui.horizontal_top(|ui| {
        let left_w = (ui.available_width() - RIGHT_W - 16.0).max(160.0);
        ui.vertical(|ui| {
            ui.set_width(left_w);
            egui::ScrollArea::vertical().id_salt("info-fields-all").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(left_w - 12.0);
                let mut any = false;
                for g in Group::ALL {
                    let fields: Vec<&meta_fields::FieldDef> = meta_fields::FIELDS.iter().filter(|d| d.group == g).collect();
                    let hits: Vec<&&meta_fields::FieldDef> = fields.iter().filter(|d| matches(d, values.get(d.id), &needle) && (!st.only_value || values.get(d.id).is_some())).collect();
                    if hits.is_empty() {
                        continue;
                    }
                    any = true;
                    let chosen = fields.iter().filter(|d| shown.contains(&d.id)).count();
                    let count = format!("{chosen}/{}", fields.len());
                    lr::subheading_with(ui, crate::tr(g.label()), 40.0, |ui| {
                        ui.label(egui::RichText::new(count).size(lr::SMALL_SIZE).color(lr::TEXT_DIM()));
                    });
                    for d in hits {
                        if field_row(ui, d, values.get(d.id), shown.contains(&d.id)) {
                            c.toggle(d.id);
                        }
                    }
                }
                if !any {
                    ui.label(egui::RichText::new(crate::tr("Kein Feld gefunden")).color(lr::TEXT_DIM()));
                }
            });
        });
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.set_width(RIGHT_W);
            lr::subheading_with(ui, crate::tr("Angezeigt"), 30.0, |ui| {
                ui.label(egui::RichText::new(shown.len().to_string()).size(lr::SMALL_SIZE).color(lr::TEXT_DIM()));
            });
            egui::ScrollArea::vertical().id_salt("info-fields-shown").max_height(list_h - 24.0).min_scrolled_height(list_h - 24.0).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(RIGHT_W - 12.0);
                for (i, id) in shown.iter().enumerate() {
                    match shown_row(ui, *id, i == 0, i + 1 == shown.len()) {
                        Some(Move::Up) => c.shift(*id, -1),
                        Some(Move::Down) => c.shift(*id, 1),
                        Some(Move::Remove) => c.toggle(*id),
                        None => {}
                    }
                }
            });
        });
    });
    ui.add_space(8.0);
    let mut done = false;
    ui.horizontal(|ui| {
        let can_reset = c.preset == Preset::Custom;
        let r = ui.add_enabled_ui(can_reset, |ui| lr::secondary_button(ui, Some(lr::Icon::ArrowCounterClockwise), "Satz zurücksetzen")).inner;
        lr::hover_tip(ui, &r, &crate::trf!("Zurück zum Satz „{p}“", p = crate::tr(c.base.label())));
        if r.clicked() {
            c.reset();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = lr::main_button(ui, "Fertig", true);
            lr::hover_tip(ui, &r, &format!("{} (Esc)", crate::tr("Fenster schließen")));
            done = r.clicked();
        });
    });
    if c != before {
        info_fields::set(c);
    }
    done
}

/// Does the field match the search (display name, German name, tag names, value)?
fn matches(d: &meta_fields::FieldDef, value: Option<&str>, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let hit = |s: &str| s.to_lowercase().contains(needle);
    hit(crate::tr(d.label)) || hit(d.label) || hit(d.key) || d.sources.iter().any(|s| hit(s)) || value.is_some_and(hit)
}

/// A row of the field list: tick and name, the active photo's value in grey; tooltip: where the value comes from.
/// Returns: ticked or unticked.
fn field_row(ui: &mut egui::Ui, d: &meta_fields::FieldDef, value: Option<&str>, on: bool) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, ROW_H), egui::Sense::click());
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, 0.0, lr::HOVER_FILL());
    }
    let box_r = egui::Rect::from_center_size(egui::pos2(rect.left() + 9.0, rect.center().y), egui::vec2(12.0, 12.0));
    p.rect(box_r, 1.0, lr::FIELD_FILL(), egui::Stroke::new(1.0, if resp.hovered() { lr::FIELD_FOCUS() } else { lr::FIELD_FRAME() }), egui::StrokeKind::Inside);
    if on {
        let c = lr::TEXT_STRONG();
        let a = box_r.left_center() + egui::vec2(2.5, 0.0);
        let b = box_r.center_bottom() + egui::vec2(-1.0, -3.0);
        let e = box_r.right_top() + egui::vec2(-2.5, 3.0);
        p.line_segment([a, b], egui::Stroke::new(1.5, c));
        p.line_segment([b, e], egui::Stroke::new(1.5, c));
    }
    let name_w = 150.0f32.min(w * 0.45);
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let name = elided(ui, crate::tr(d.label), font.clone(), if resp.hovered() { lr::TEXT_STRONG() } else { lr::TEXT() }, name_w - 8.0);
    p.galley(egui::pos2(rect.left() + 24.0, rect.center().y - name.size().y / 2.0), name, lr::TEXT());
    let vx = rect.left() + 24.0 + name_w;
    let shown = value.unwrap_or(info_fields::EMPTY);
    let val = elided(ui, shown, font, lr::TEXT_DIM(), (rect.right() - vx - 4.0).max(10.0));
    p.galley(egui::pos2(vx, rect.center().y - val.size().y / 2.0), val, lr::TEXT_DIM());
    let mut tip = d.sources.join(" · ");
    if let Some(v) = value.filter(|v| v.chars().count() > 30) {
        tip = format!("{v}\n{tip}");
    }
    lr::hover_tip(ui, &resp, &tip);
    resp.clicked()
}

enum Move {
    Up,
    Down,
    Remove,
}

/// A row of the shown fields: name, ↑ ↓ ×.
fn shown_row(ui: &mut egui::Ui, id: FieldId, first: bool, last: bool) -> Option<Move> {
    let mut out = None;
    let w = ui.available_width();
    let (row, _) = ui.allocate_exact_size(egui::vec2(w, ROW_H), egui::Sense::hover());
    let button = egui::vec2(22.0, ROW_H);
    let text_w = (w - 3.0 * button.x - 8.0).max(20.0);
    let g = elided(ui, crate::tr(meta_fields::def(id).label), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT(), text_w);
    ui.painter().galley(egui::pos2(row.left(), row.center().y - g.size().y / 2.0), g, lr::TEXT());
    // the three buttons at fixed places at the right end (one column for every row)
    let at = |k: f32| egui::Rect::from_min_size(egui::pos2(row.right() - (3.0 - k) * button.x, row.top()), button);
    let mut put = |ui: &mut egui::Ui, k: f32, icon: lr::Icon, tip: &str, enabled: bool, m: Move| {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at(k)).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.add_enabled_ui(enabled, |ui| {
            if lr::icon_button_sized(ui, icon, false, tip, button, 14.0) {
                out = Some(m);
            }
        });
    };
    put(ui, 0.0, lr::Icon::CaretUp, crate::tr("Nach oben"), !first, Move::Up);
    put(ui, 1.0, lr::Icon::CaretDown, crate::tr("Nach unten"), !last, Move::Down);
    put(ui, 2.0, lr::Icon::X, crate::tr("Ausblenden"), true, Move::Remove);
    out
}

fn elided(ui: &egui::Ui, text: &str, font: egui::FontId, color: egui::Color32, max: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.painter().layout_job(job)
}

/// The fields the search finds (tests).
#[cfg(test)]
fn hits(values: &Values, needle: &str) -> Vec<FieldId> {
    meta_fields::FIELDS.iter().filter(|d| matches(d, values.get(d.id), needle)).map(|d| d.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_names_tags_and_values() {
        let v = Values { fields: vec![(FieldId::Camera, "SIGMA DP3 Merrill".into()), (FieldId::Lens, "SIGMA 50mm".into())], ..Values::default() };
        assert_eq!(hits(&v, "sigma"), vec![FieldId::Camera, FieldId::Lens]);
        assert_eq!(hits(&v, "0x013b"), vec![FieldId::Creator]);
        assert!(hits(&v, "urheber").contains(&FieldId::Creator));
        assert_eq!(hits(&v, "").len(), meta_fields::FIELDS.len());
    }
}
