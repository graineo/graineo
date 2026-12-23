//! The card SCHNAPPSCHÜSSE of the fach VERLAUF (above ÄNDERUNGEN: what lasts first): the named states of the open
//! photo (`snapshots.rs`).
//!
//! A row: the name on the left, on the right the time (today the clock, else the date, as the steps) with a dot ● in
//! front when the snapshot equals the current state. Hovering shows the state in the photo (the same way as a step of
//! the history, `hover_preview.rs`); a click applies it as a step of the history; a double click on the name renames;
//! the context menu has the rest. With the keyboard in the card: ↑ ↓ choose, ↩ apply, ⌫ delete, Esc leave.

use eframe::egui;

use crate::sections::Section;
use crate::{history, lr, snapshots::Editing, App};

/// Height of a row (as the rows of ÄNDERUNGEN).
const ROW_H: f32 = 20.0;
const ROWS: f32 = 10.0;
/// A click applies after this unless a second click makes it a double click (egui's double-click time).
const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(320);

/// One row as drawn.
struct Row {
    id: i64,
    name: String,
    time: String,
    same: bool,
    tip: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Apply,
    Compare,
    Replace,
    Rename,
    Version,
    Delete,
}

/// What the rows asked for this frame.
#[derive(Default)]
struct Outcome {
    click: Option<i64>,
    double: Option<i64>,
    hovered: Option<i64>,
    act: Option<(i64, Act)>,
    /// the name field ended: the row and the text (`None`: Esc)
    edit_done: Option<(i64, Option<String>)>,
    /// the pointer went down on a row
    pressed: bool,
}

impl App {
    /// The card (a fixed place of the fach, also without a photo).
    pub(crate) fn snapshots_card(&mut self, ui: &mut egui::Ui, start: Option<bool>) {
        self.snapshots.card_frame = ui.ctx().cumulative_frame_nr();
        let mut section = Section::local("history-snapshots", "Schnappschüsse").card();
        if let Some(open) = start {
            section = section.default_open(open);
        }
        let index = self.current.as_ref().map(|c| c.index).filter(|_| !self.in_grid());
        let Some(index) = index else {
            // like ÄNDERUNGEN: the grid has no open photo, a click there would change the active one
            let text = if self.in_grid() { crate::tr("Nur bei geöffnetem Foto") } else { crate::tr("Kein Foto offen") };
            section.show(ui, |ui| {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(text).small().color(lr::TEXT_DIM()));
                ui.add_space(4.0);
            });
            return;
        };
        let key = self.history_key(index);
        let blocker = self.snapshot_blocker();
        let tip = blocker.clone().unwrap_or_else(|| lr::with_shortcut("Schnappschuss anlegen", "snapshot"));
        let count = self.snapshots.list().len();
        section = section.action_icon(lr::Icon::Plus, tip).menu_entries(&["Alle Schnappschüsse dieses Fotos löschen"]);
        if count > 0 {
            section = section.value(count.to_string());
        }
        let current = history::value(&self.entries[index].settings);
        let ids: Vec<i64> = self.snapshots.list().iter().map(|s| s.id).collect();
        let rows: Vec<Row> = ids
            .iter()
            .filter_map(|&id| {
                let same = self.snapshots.same_as(id, &current);
                let s = self.snapshots.get(id)?;
                let tip = match &s.app_version {
                    Some(v) => crate::trf!("Angelegt {date} · graineo {v}", date = history::date_of(s.created), v = v),
                    None => history::date_of(s.created),
                };
                Some(Row { id, name: s.name.clone(), time: history::when(s.updated), same, tip })
            })
            .collect();
        let state = &mut self.snapshots;
        let mut editing = state.editing.take();
        let (selected, focus, scroll_to) = (state.selected, state.focus, state.scroll_to.take());
        let flash = rows.iter().find(|r| state.flashing(r.id)).map(|r| r.id);
        let (test_hover, test_menu) = (state.test.hover, state.test.menu);
        let mut out = Outcome::default();
        let top = ui.cursor().top();
        let response = section.show(ui, |ui| {
            if rows.is_empty() {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(crate::tr("Keine")).small().color(lr::TEXT_DIM()));
                return;
            }
            egui::ScrollArea::vertical().id_salt("snapshots-list").auto_shrink([false, true]).max_height(ROW_H * ROWS).min_scrolled_height(0.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (n, row) in rows.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                    if scroll_to == Some(row.id) {
                        resp.scroll_to_me(None);
                    }
                    let editing_row = editing.as_ref().is_some_and(|e| e.id == row.id);
                    let hovered = (resp.hovered() && !editing_row) || test_hover == Some(n);
                    let painter = ui.painter_at(rect);
                    if flash == Some(row.id) || (focus && selected == Some(row.id)) {
                        painter.rect_filled(rect, 0.0, lr::gray(0x3a));
                    } else if hovered {
                        painter.rect_filled(rect, 0.0, lr::gray(0x26));
                    }
                    if hovered {
                        out.hovered = Some(row.id);
                    }
                    if resp.is_pointer_button_down_on() {
                        out.pressed = true;
                    }
                    let small = egui::FontId::proportional(lr::UI_SIZE - 1.5);
                    let font = egui::FontId::proportional(lr::UI_SIZE);
                    if editing_row {
                        let e = editing.as_mut().expect("the row being edited");
                        edit_name(ui, rect, row.id, e, &mut out);
                    } else {
                        // right: the time, in front of it the dot of "equal to the current state"
                        let time = painter.layout_no_wrap(row.time.clone(), small.clone(), lr::TEXT_DIM());
                        let mut right = rect.right() - 4.0 - time.size().x;
                        painter.galley(egui::pos2(right, rect.center().y - time.size().y / 2.0), time, lr::TEXT_DIM());
                        if row.same {
                            let dot = painter.layout_no_wrap("●".into(), egui::FontId::proportional(6.0), lr::TEXT_DIM());
                            right -= dot.size().x + 5.0;
                            painter.galley(egui::pos2(right, rect.center().y - dot.size().y / 2.0), dot, lr::TEXT_DIM());
                        }
                        let name_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + 4.0, rect.top()), egui::pos2(right - 6.0, rect.bottom()));
                        painter.with_clip_rect(name_rect).text(name_rect.left_center(), egui::Align2::LEFT_CENTER, &row.name, font, lr::TEXT());
                        lr::hover_tip(ui, &resp, &row.tip);
                        if resp.double_clicked() {
                            out.double = Some(row.id);
                        } else if resp.clicked() {
                            out.click = Some(row.id);
                        }
                    }
                    row_menu(&resp, test_menu == Some(n), row.same, &mut out, row.id);
                }
            });
        });
        // where the card stands: a click outside it gives the keyboard back
        let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.min_rect().bottom());
        self.snapshots.editing = editing;
        self.snapshots_card_input(ui.ctx(), &key, rect, out, response);
    }

    /// What the card was asked for this frame.
    fn snapshots_card_input(&mut self, ctx: &egui::Context, key: &history::Key, card: egui::Rect, out: Outcome, response: crate::sections::api::SectionResponse) {
        if response.plus.is_some_and(|p| p.clicked) {
            self.snapshot_create_current();
        }
        if response.menu_entry == Some(0) {
            self.snapshot_delete_all();
        }
        let pointer_down = ctx.input(|i| i.pointer.any_pressed());
        if pointer_down {
            let inside = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| card.contains(p));
            self.snapshots.focus = out.pressed || (self.snapshots.focus && inside);
        }
        // ⌫ / Del with a snapshot chosen and the keyboard in the card: only the snapshot goes, never the photo.
        // Claim for the photo delete (key_claim.rs); here because the card is drawn in every view.
        if self.snapshots.focus && self.snapshots.editing.is_none() && !ctx.egui_wants_keyboard_input() {
            let ids: Vec<i64> = self.snapshots.list().iter().map(|s| s.id).collect();
            if let Some(at) = self.snapshots.selected.and_then(|s| ids.iter().position(|&i| i == s)) {
                crate::key_claim::claim_delete(ctx);
                let del = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace) || i.consume_key(egui::Modifiers::NONE, egui::Key::Delete));
                if del {
                    self.snapshot_delete(ids[at]);
                    // the neighbour takes the choice
                    let left: Vec<i64> = self.snapshots.list().iter().map(|s| s.id).collect();
                    self.snapshots.selected = left.get(at.min(left.len().saturating_sub(1))).copied();
                    ctx.request_repaint();
                }
            }
        }
        if let Some((id, text)) = out.edit_done {
            let joins = self.snapshots.editing.take().and_then(|e| e.joins);
            if let Some(text) = text {
                self.snapshot_rename(id, &text, joins);
            }
        }
        // a click applies unless a second one follows within the double-click time
        if let Some(id) = out.click {
            self.snapshots.selected = Some(id);
            self.snapshots.pending_apply = Some((id, sysdirs::clock::Instant::now()));
        }
        if let Some(id) = out.double {
            self.snapshots.pending_apply = None;
            self.snapshots.selected = Some(id);
            self.snapshot_begin_rename(id);
        }
        if let Some((id, at)) = self.snapshots.pending_apply {
            if at.elapsed() >= DOUBLE_CLICK {
                self.snapshots.pending_apply = None;
                self.snapshot_apply(id);
            } else {
                ctx.request_repaint_after(DOUBLE_CLICK - at.elapsed());
            }
        }
        if let Some((id, act)) = out.act {
            self.snapshot_act(key, id, act);
        }
        // hovering (or the row chosen with the keys) shows its state in the photo
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let shown = out.hovered.or_else(|| self.snapshots.focus.then_some(self.snapshots.selected).flatten());
        if let Some(id) = shown {
            let current = develop::Settings { view: develop::View::Developed, ..self.entries[index].settings.clone() };
            if let Some((state, _)) = self.snapshot_state(id, &current) {
                if history::value(&state) != history::value(&current) {
                    self.report_hover(crate::hover_preview::HoverSource::Snapshot, Some(state));
                }
            }
        }
    }

    pub(crate) fn snapshot_begin_rename(&mut self, id: i64) {
        let Some(name) = self.snapshots.get(id).map(|s| s.name.clone()) else { return };
        self.snapshots.editing = Some(Editing::new(id, name));
    }

    /// An entry of the context menu of a row.
    fn snapshot_act(&mut self, key: &history::Key, id: i64, act: Act) {
        match act {
            Act::Apply => self.snapshot_apply(id),
            Act::Compare => {
                self.before.source = crate::compare_view::BeforeSource::Snapshot(id);
                self.start_before_compare();
            }
            Act::Replace => self.snapshot_replace(id),
            Act::Rename => self.snapshot_begin_rename(id),
            Act::Version => {
                if let Some(name) = self.snapshots.get(id).map(|s| s.name.clone()) {
                    crate::history_panel::ask_version_of_snapshot(key.clone(), id, name);
                }
            }
            Act::Delete => self.snapshot_delete(id),
        }
    }

    /// The keys of the card (↑ ↓ ↩ ⌫ Esc), only while it has the keyboard and no name is typed. `true`: a key was
    /// taken, nothing else reacts to it.
    pub(crate) fn snapshot_keys(&mut self, ctx: &egui::Context) -> bool {
        // the card was not drawn this frame (another fach): it has no keyboard
        if self.snapshots.focus && self.snapshots.card_frame + 1 < ctx.cumulative_frame_nr() {
            self.snapshots.focus = false;
        }
        // a text field elsewhere is typing: the keys are its own
        if !self.snapshots.focus || self.snapshots.editing.is_some() || ctx.egui_wants_keyboard_input() {
            return false;
        }
        let key = |k: egui::Key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        let ids: Vec<i64> = self.snapshots.list().iter().map(|s| s.id).collect();
        let at = self.snapshots.selected.and_then(|s| ids.iter().position(|&i| i == s));
        let mut taken = true;
        if key(egui::Key::ArrowDown) {
            let next = at.map_or(0, |a| (a + 1).min(ids.len().saturating_sub(1)));
            self.snapshots.selected = ids.get(next).copied();
            self.snapshots.scroll_to = self.snapshots.selected;
        } else if key(egui::Key::ArrowUp) {
            let next = at.map_or(0, |a| a.saturating_sub(1));
            self.snapshots.selected = ids.get(next).copied();
            self.snapshots.scroll_to = self.snapshots.selected;
        } else if key(egui::Key::Enter) {
            if let Some(id) = self.snapshots.selected {
                self.snapshot_apply(id);
            }
        } else if key(egui::Key::Escape) {
            self.snapshots.focus = false;
        } else {
            taken = false;
        }
        if taken {
            ctx.request_repaint();
        }
        taken
    }
}

/// The name field in the row: the text selected at the start, ↩ and leaving the field keep it, Esc leaves it as it was.
fn edit_name(ui: &mut egui::Ui, rect: egui::Rect, id: i64, e: &mut Editing, out: &mut Outcome) {
    let field_id = egui::Id::new(("snapshot-name", id));
    let r = ui
        .scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            lr::text_field(ui, egui::TextEdit::singleline(&mut e.text).id(field_id).font(egui::FontId::proportional(lr::UI_SIZE)).margin(egui::vec2(4.0, 1.0)).desired_width(rect.width()))
        })
        .inner;
    match e.step(ui, field_id, &r) {
        lr::RenameStep::Editing => {}
        lr::RenameStep::Cancel => out.edit_done = Some((id, None)),
        lr::RenameStep::Commit => out.edit_done = Some((id, Some(e.text.clone()))),
    }
}

/// The context menu of a row (right click; the test aid opens it below the row).
fn row_menu(resp: &egui::Response, test: bool, same: bool, out: &mut Outcome, id: i64) {
    let popup = if test {
        egui::Popup::menu(resp).open_memory(Some(egui::containers::SetOpenCommand::Bool(true))).align(egui::RectAlign::BOTTOM_START)
    } else {
        egui::Popup::context_menu(resp)
    };
    popup.show(|ui| {
        if lr::menu_item(ui, crate::tr("Anwenden"), "", true) {
            out.act = Some((id, Act::Apply));
        }
        if lr::menu_item(ui, crate::tr("Mit aktuellem Stand vergleichen"), "", true) {
            out.act = Some((id, Act::Compare));
        }
        ui.separator();
        if lr::menu_item(ui, crate::tr("Mit aktuellem Stand ersetzen"), "", !same) {
            out.act = Some((id, Act::Replace));
        }
        if lr::menu_item(ui, crate::tr("Umbenennen"), "", true) {
            out.act = Some((id, Act::Rename));
        }
        if lr::menu_item(ui, crate::tr("Als Version speichern …"), "", true) {
            out.act = Some((id, Act::Version));
        }
        ui.separator();
        if lr::menu_item(ui, crate::tr("Löschen"), "⌫", true) {
            out.act = Some((id, Act::Delete));
        }
    });
}
