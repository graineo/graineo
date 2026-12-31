//! "Meine Filter" on the screen: the button over the metadata columns with its menu, the window "Filter sichern" and the
//! window "Meine Filter verwalten". What they do is in [`super`].

use super::*;
use crate::dialog::{self, Answer};
use crate::lr;

/// The button with a name, and as a symbol where the filter bar has no room for one.
pub const BUTTON_W: f32 = 150.0;
pub const ICON_W: f32 = 28.0;

const MENU_ROW_H: f32 = 24.0;
/// Room of the ✓ before the names of the menu
const MARK_W: f32 = 26.0;
const NAME_W: std::ops::RangeInclusive<f32> = 90.0..=190.0;
const SUMMARY_MAX_W: f32 = 260.0;
const SAVE_W: f32 = 430.0;
const TITLE_W: f32 = 120.0;
const MANAGE_W: f32 = 560.0;
const MANAGE_ROW_H: f32 = 30.0;

pub(super) enum Window {
    Save(Save),
    Manage(Manage),
}

/// "Filter sichern": the columns on the screen and what filters now, each to be left out.
pub(super) struct Save {
    /// what was typed; `None`: the suggested name
    name: Option<String>,
    columns: Vec<(String, bool)>,
    values: FilterState,
    text: String,
    out: Vec<Part>,
}

/// "Meine Filter verwalten": every change counts at once.
pub(super) struct Manage {
    /// the list when the window opened: one step of ⌘Z when it closes
    before: List,
    past: Vec<List>,
    future: Vec<List>,
    /// the filter whose name is being typed (one run of typing is one step)
    typing: Option<String>,
    /// the row held by its grip
    drag: Option<usize>,
}

/// What was clicked in the menu.
enum Pick {
    Choose(String),
    Leave,
    SaveChanges,
    Back,
    Save,
    Manage,
}

impl Save {
    fn kept(&self) -> (Vec<String>, FilterState, String) {
        let (mut f, mut text) = (self.values.clone(), self.text.clone());
        for p in &self.out {
            leave_out(&mut f, &mut text, *p);
        }
        (self.columns.iter().filter(|c| c.1).map(|c| c.0.clone()).collect(), f, text)
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let (ids, f, text) = self.kept();
        let suggestion = suggested(&ids, &f, &text);
        let mut name = self.name.clone().unwrap_or_else(|| suggestion.clone());
        if dialog::input(ui, "Name", &mut name).changed() {
            // emptied: the suggestion again, once the field is left
            self.name = Some(name.clone());
        } else if self.name.as_ref().is_some_and(|n| n.trim().is_empty()) && !ui.ctx().egui_wants_keyboard_input() {
            self.name = None;
        }
        let head = |ui: &mut egui::Ui, t: &str| {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(crate::tr(t)).small().color(lr::TEXT_DIM()));
        };
        let width = ui.available_width();
        ui.spacing_mut().item_spacing.y = 2.0;
        if !self.columns.is_empty() {
            head(ui, "Spalten");
            let w = (width / 3.0).floor();
            for row in self.columns.chunks_mut(3) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (id, on) in row {
                        let title = crate::tr(columns::column_title(id).unwrap_or_default());
                        let (r, cut) = lr::tick_row(ui, w, (*on).into(), title, w - lr::TICK_NAME_X, "");
                        lr::truncated_tip(ui, &r, title, cut, None);
                        *on ^= r.clicked();
                    }
                });
            }
        }
        let values = items(&self.values, &self.text);
        if !values.is_empty() {
            head(ui, "Werte");
            for i in &values {
                let on = !self.out.contains(&i.part);
                let (r, cut) = lr::tick_row(ui, width, on.into(), crate::tr(i.title), TITLE_W, &i.value);
                lr::truncated_tip(ui, &r, &i.value, cut, None);
                if r.clicked() {
                    if on { self.out.push(i.part) } else { self.out.retain(|p| *p != i.part) }
                }
            }
        }
    }
}

impl Manage {
    fn new(list: List) -> Self {
        Manage { before: list, past: Vec::new(), future: Vec::new(), typing: None, drag: None }
    }

    /// Change `list`; `typing`: the name of this filter is being typed.
    fn change(&mut self, list: &mut List, typing: Option<&str>, f: impl FnOnce(&mut List)) {
        let before = list.clone();
        f(list);
        if *list == before {
            return;
        }
        if typing.is_none() || self.typing.as_deref() != typing {
            self.past.push(before);
        }
        self.typing = typing.map(str::to_string);
        self.future.clear();
    }

    fn step(&mut self, list: &mut List, forward: bool) {
        let (from, to) = if forward { (&mut self.future, &mut self.past) } else { (&mut self.past, &mut self.future) };
        if let Some(l) = from.pop() {
            to.push(std::mem::replace(list, l));
        }
        self.typing = None;
    }

    fn header(&mut self, ui: &mut egui::Ui, list: &mut List) {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (icon, tip, key, on, forward) in [(lr::Icon::ArrowArcRight, "Wiederholen", "redo", !self.future.is_empty(), true), (lr::Icon::ArrowArcLeft, "Rückgängig", "undo", !self.past.is_empty(), false)] {
            if lr::locked(ui, (!on).then(|| crate::tr("Nichts geändert")), |ui| lr::icon_button_hint(ui, icon, false, &lr::with_shortcut(tip, key))) {
                self.step(list, forward);
            }
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, list: &mut List) {
        ui.spacing_mut().item_spacing.y = 0.0;
        section(ui, "Meine Filter");
        if list.filters.is_empty() {
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), MANAGE_ROW_H), egui::Sense::hover());
            ui.painter().text(r.left_center() + egui::vec2(lr::TICK_NAME_X, 0.0), egui::Align2::LEFT_CENTER, crate::tr("Keine"), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
        }
        let top = ui.cursor().top();
        let (mut moved, mut delete) = (None, None);
        for (i, f) in list.filters.clone().iter().enumerate() {
            let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), MANAGE_ROW_H), egui::Sense::hover());
            if self.drag == Some(i) {
                ui.painter().rect_filled(row, lr::RADIUS_INNER, lr::HOVER_FILL());
            }
            let grip = egui::Rect::from_min_size(row.min, egui::vec2(lr::TICK_NAME_X, MANAGE_ROW_H));
            let g = ui.interact(grip, egui::Id::unique(("my-filter-grip", f.id())), egui::Sense::drag());
            lr::paint_icon(ui.painter(), egui::Rect::from_center_size(egui::pos2(grip.left() + 9.0, grip.center().y), egui::vec2(14.0, 14.0)), lr::Icon::DotsSixVertical, if g.hovered() || g.dragged() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
            lr::hover_tip(ui, &g, crate::tr("Verschieben"));
            if g.hovered() || g.dragged() {
                ui.ctx().set_cursor_icon(if g.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
            }
            if g.drag_started() {
                self.drag = Some(i);
            }
            // a filter whose name is being emptied keeps the empty field; it gets a name when the window closes
            let mut name = f.name().to_string();
            let field_w = 200.0f32.min(row.width() * 0.45);
            let mut left = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(egui::pos2(grip.right(), row.top()), egui::vec2(field_w, MANAGE_ROW_H))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let r = lr::edit_field(&mut left, egui::TextEdit::singleline(&mut name).id(egui::Id::unique(("my-filter-name", f.id()))).desired_width(field_w - 8.0));
            if r.changed() {
                self.change(list, Some(f.id()), |l| l.filters[i].rename(&name));
            } else if r.lost_focus() {
                self.typing = None;
            }
            let bin = egui::Rect::from_min_size(egui::pos2(row.right() - lr::ICON_BUTTON, row.center().y - lr::ICON_BUTTON / 2.0), egui::Vec2::splat(lr::ICON_BUTTON));
            let x = lr::ghost_icon_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(bin)), lr::Icon::X, lr::ICON_BUTTON, 13.0, false, true);
            lr::hover_tip(ui, &x, crate::tr("Löschen"));
            if x.clicked() {
                delete = Some(i);
            }
            let text = egui::Rect::from_min_max(egui::pos2(grip.right() + field_w + 12.0, row.top()), egui::pos2(bin.left() - 8.0, row.bottom()));
            summary_text(ui, text, &f.summary(), egui::Id::unique(("my-filter-summary", f.id())));
        }
        if let Some(from) = self.drag {
            let n = list.filters.len();
            let y = ui.input(|i| i.pointer.interact_pos()).map_or(top, |p| p.y);
            let gap = (((y - top) / MANAGE_ROW_H).round().max(0.0) as usize).min(n);
            if gap != from && gap != from + 1 {
                let at = top + gap as f32 * MANAGE_ROW_H;
                ui.painter().hline(ui.max_rect().x_range(), at, egui::Stroke::new(2.0, lr::TEXT_STRONG()));
            }
            if ui.input(|i| i.pointer.any_released() || !i.pointer.any_down()) {
                self.drag = None;
                moved = Some((from, if gap > from { gap - 1 } else { gap }));
            }
        }
        if let Some((from, to)) = moved.filter(|(from, to)| from != to) {
            self.change(list, None, |l| {
                let f = l.filters.remove(from);
                l.filters.insert(to, f);
            });
        }
        if let Some(i) = delete {
            self.change(list, None, |l| {
                l.filters.remove(i);
            });
        }
        ui.add_space(10.0);
        section(ui, "Mitgeliefert");
        for f in supplied() {
            let on = !list.hidden.iter().any(|h| h == f.id());
            let (r, _) = lr::tick_row(ui, ui.available_width(), on.into(), f.name(), 200.0f32.min(ui.available_width() * 0.45) + 12.0, &f.summary());
            lr::hover_tip(ui, &r, crate::tr("Im Menü zeigen"));
            if r.clicked() {
                self.change(list, None, |l| if on { l.hidden.push(f.id().to_string()) } else { l.hidden.retain(|h| h != f.id()) });
            }
        }
    }
}

/// Small heading of a group of filters.
fn section(ui: &mut egui::Ui, text: &str) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
    let g = lr::caps(ui.painter(), text, egui::FontId::proportional(lr::SMALL_SIZE), lr::TEXT_DIM());
    ui.painter().galley(egui::pos2(r.left() + 6.0, r.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
}

/// The dimmed summary in `rect`, whole as a tooltip where it was cut.
fn summary_text(ui: &mut egui::Ui, rect: egui::Rect, text: &str, id: egui::Id) {
    let g = lr::elided(ui.painter(), text, egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM(), rect.width());
    let cut = g.elided;
    ui.painter().galley(egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
    if cut {
        let r = ui.interact(rect, id, egui::Sense::hover());
        lr::hover_tip(ui, &r, text);
    }
}

/// A row of the menu: ✓, name, dimmed summary.
fn menu_row(ui: &mut egui::Ui, on: bool, name: &str, name_w: f32, summary: &str) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), MENU_ROW_H), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
    let hot = r.hovered() || r.has_focus();
    if hot {
        ui.painter().rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    if on {
        lr::paint_icon(ui.painter(), egui::Rect::from_center_size(egui::pos2(rect.left() + MARK_W / 2.0 + 1.0, rect.center().y), egui::vec2(12.0, 12.0)), lr::Icon::Check, lr::TEXT_STRONG());
    }
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let x = rect.left() + MARK_W;
    let room = if summary.is_empty() { rect.right() - x - 8.0 } else { name_w };
    let g = lr::elided(ui.painter(), name, font.clone(), lr::TEXT_STRONG(), room);
    let mut cut = g.elided;
    ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
    if !summary.is_empty() {
        let x = x + name_w + 14.0;
        let g = lr::elided(ui.painter(), summary, font, lr::TEXT_DIM(), rect.right() - x - 8.0);
        cut |= g.elided;
        ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
    }
    if cut {
        lr::hover_tip(ui, &r, format!("{name}\n{summary}").trim());
    }
    r
}

impl LibraryView {
    /// The button over the columns: the name of the chosen filter (with a dot while it is not as saved) and the menu.
    pub(in super::super) fn my_filters_button(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let r = ui.interact(rect, egui::Id::unique("my-filters"), egui::Sense::click());
        let popup = egui::Popup::default_response_id(&r);
        if std::mem::take(&mut self.my_filters.open_menu) {
            egui::Popup::open_id(ui.ctx(), popup);
        }
        let open = egui::Popup::is_id_open(ui.ctx(), popup);
        let chosen = self.my_filters.chosen_filter();
        let modified = self.my_filter_modified();
        let p = ui.painter();
        let icon_only = rect.width() < BUTTON_W;
        // (as a symbol there is no name to tell that a filter is chosen: the ground does)
        p.rect_filled(rect, lr::RADIUS_INNER, if r.hovered() { lr::HOVER_FILL() } else if open || icon_only && chosen.is_some() { lr::ICON_BTN_ON() } else { lr::WINDOW() });
        let name = chosen.as_ref().map_or(crate::tr("Meine Filter").to_string(), |f| f.name().to_string());
        let color = if chosen.is_some() { lr::TEXT_STRONG() } else { lr::TEXT() };
        let mut cut = false;
        if icon_only {
            lr::paint_icon(p, egui::Rect::from_center_size(rect.center(), egui::vec2(15.0, 15.0)), lr::Icon::Funnel, if chosen.is_some() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
            if modified {
                p.circle_filled(rect.right_top() + egui::vec2(-6.0, 6.0), 2.0, lr::TEXT_STRONG());
            }
        } else {
            let caret = egui::pos2(rect.right() - 15.0, rect.center().y);
            lr::paint_icon(p, egui::Rect::from_center_size(caret, egui::vec2(10.0, 10.0)), if open { lr::Icon::CaretUp } else { lr::Icon::CaretDown }, lr::TEXT_DIM());
            let x = rect.left() + 10.0;
            // (the dot has its place also while it does not show: the name never moves)
            let g = lr::elided(p, &name, egui::FontId::proportional(lr::UI_SIZE), color, caret.x - 5.0 - 14.0 - x);
            cut = g.elided;
            if modified {
                p.circle_filled(egui::pos2(x + g.size().x + 7.0, rect.center().y), 2.0, lr::TEXT_STRONG());
            }
            p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, color);
        }
        let tip = match &chosen {
            Some(f) => format!("{name}{}\n{}", if modified { format!(" ({})", crate::tr("geändert")) } else { String::new() }, f.summary()),
            None if cut || icon_only => name,
            None => String::new(),
        };
        if !tip.is_empty() {
            lr::hover_tip(ui, &r, &tip);
        }
        let mut pick = None;
        egui::Popup::menu(&r).align(egui::RectAlign::BOTTOM_END).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            pick = self.my_filters_menu(ui, chosen.as_ref(), modified);
            if pick.is_some() {
                ui.close();
            }
        });
        match pick {
            None => {}
            Some(Pick::Choose(id)) => self.choose_my_filter(&id),
            Some(Pick::Leave) => self.leave_my_filter(),
            Some(Pick::SaveChanges) => self.save_my_filter_changes(),
            Some(Pick::Back) => {
                if let Some(f) = chosen {
                    self.choose_my_filter(f.id());
                }
            }
            Some(Pick::Save) => self.ask_save_my_filter(),
            Some(Pick::Manage) => self.manage_my_filters(),
        }
    }

    fn my_filters_menu(&self, ui: &mut egui::Ui, chosen: Option<&SavedFilter>, modified: bool) -> Option<Pick> {
        let list = &self.my_filters.list;
        let supplied = list.supplied();
        let entries: Vec<(&SavedFilter, String)> = list.filters.iter().chain(&supplied).map(|f| (f, f.summary())).collect();
        let font = egui::FontId::proportional(lr::UI_SIZE);
        let wide = |t: &str| ui.painter().layout_no_wrap(t.to_string(), font.clone(), lr::TEXT()).size().x.ceil() + 1.0;
        let name_w = entries.iter().map(|(f, _)| wide(f.name())).fold(0.0, f32::max).clamp(*NAME_W.start(), *NAME_W.end());
        let summary_w = entries.iter().map(|(_, s)| wide(s)).fold(0.0, f32::max).min(SUMMARY_MAX_W);
        let commands: Vec<(String, Pick)> = match chosen.filter(|_| modified) {
            Some(f) if list.own(f.id()) => vec![(crate::trf!("Änderungen in „{a}“ sichern", a = f.name()), Pick::SaveChanges), (crate::trf!("Zurück zu „{a}“", a = f.name()), Pick::Back)],
            Some(f) => vec![(crate::trf!("Zurück zu „{a}“", a = f.name()), Pick::Back)],
            None => Vec::new(),
        };
        let command_w = commands.iter().map(|(t, _)| wide(t)).chain([wide(crate::tr("Meine Filter verwalten …"))]).fold(0.0, f32::max);
        let width = (MARK_W + name_w + 14.0 + summary_w + 8.0).max((MARK_W + command_w + 8.0).min(420.0));
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut pick = None;
        let any = !commands.is_empty();
        for (t, what) in commands {
            if menu_row(ui, false, &t, 0.0, "").clicked() {
                pick = Some(what);
            }
        }
        if any {
            separator(ui);
        }
        lr::list_menu(ui, "my-filters", entries.len(), |ui, filter| {
            let mut above = false;
            for (title, own) in [("Meine Filter", true), ("Mitgeliefert", false)] {
                let mut head = false;
                for (f, summary) in entries.iter().filter(|(f, s)| list.own(f.id()) == own && (filter.shows(f.name()) || filter.shows(s))) {
                    if !std::mem::replace(&mut head, true) {
                        if std::mem::replace(&mut above, true) {
                            ui.add_space(6.0);
                        }
                        section(ui, title);
                    }
                    let on = chosen.is_some_and(|c| c.id() == f.id());
                    if menu_row(ui, on, f.name(), name_w, summary).clicked() || filter.take_enter() {
                        pick = Some(if on { Pick::Leave } else { Pick::Choose(f.id().to_string()) });
                    }
                }
            }
        });
        if !entries.is_empty() {
            separator(ui);
        }
        if menu_row(ui, false, crate::tr("Filter sichern …"), 0.0, "").clicked() {
            pick = Some(Pick::Save);
        }
        if menu_row(ui, false, crate::tr("Meine Filter verwalten …"), 0.0, "").clicked() {
            pick = Some(Pick::Manage);
        }
        pick
    }

    /// "Filter sichern …"
    pub(super) fn ask_save_my_filter(&mut self) {
        let shown = self.my_filters.columns().map(<[String]>::to_vec).filter(|c| !c.is_empty()).or_else(|| self.facets.as_ref().map(|f| f.columns_on_screen())).unwrap_or_default();
        self.my_filters.window = Some(Window::Save(Save { name: None, columns: shown.into_iter().map(|c| (c, true)).collect(), values: self.filter_state(), text: self.filter.text.trim().to_string(), out: Vec::new() }));
    }

    /// "Meine Filter verwalten …"
    pub(super) fn manage_my_filters(&mut self) {
        self.my_filters.window = Some(Window::Manage(Manage::new(self.my_filters.list.clone())));
    }

    /// The menu bar's ⌘Z / ⇧⌘Z while the window "Meine Filter verwalten" is open. `false`: it is closed.
    pub(crate) fn my_filters_step(&mut self, forward: bool) -> bool {
        let Some(Window::Manage(mut m)) = self.my_filters.window.take_if(|w| matches!(w, Window::Manage(_))) else { return false };
        let mut list = self.my_filters.list.clone();
        m.step(&mut list, forward);
        self.my_filters.window = Some(Window::Manage(m));
        self.put_my_filters(list);
        true
    }

    /// Per frame: the open window.
    pub(in super::super) fn my_filters_frame(&mut self, ctx: &egui::Context) {
        match self.my_filters.window.take() {
            None => {}
            Some(Window::Save(mut s)) => {
                let (ids, f, text) = s.kept();
                let something = !ids.is_empty() || !items(&f, &text).is_empty();
                match dialog::show(ctx, "save-my-filter", "Filter sichern", SAVE_W, |ui| s.draw(ui), dialog::Buttons::confirm(crate::tr("Sichern"), something)) {
                    Answer::Open => self.my_filters.window = Some(Window::Save(s)),
                    Answer::Cancel => {}
                    Answer::Primary => {
                        let name = s.name.take().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| suggested(&ids, &f, &text));
                        self.add_my_filter(&name, &ids, &f, &text);
                    }
                }
            }
            Some(Window::Manage(mut m)) => {
                let mut list = self.my_filters.list.clone();
                for (mods, forward) in [(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, true), (egui::Modifiers::COMMAND, false)] {
                    if ctx.input_mut(|i| i.consume_key(mods, egui::Key::Z)) {
                        m.step(&mut list, forward);
                    }
                }
                let answer = dialog::show_scrolling_closing(
                    ctx,
                    "manage-my-filters",
                    "Meine Filter verwalten",
                    MANAGE_W,
                    0.0,
                    |ui, part| match part {
                        dialog::Part::Header => m.header(ui, &mut list),
                        dialog::Part::Body => m.draw(ui, &mut list),
                        dialog::Part::Footer => {}
                    },
                    dialog::Buttons { enter: dialog::Enter::Off, ..dialog::Buttons::close() },
                    dialog::Closing::EscOnly,
                );
                let closed = answer != Answer::Open;
                if closed {
                    for f in list.filters.iter_mut().filter(|f| f.name().trim().is_empty()) {
                        let name = suggested(&f.columns(), &f.values(), f.text());
                        f.rename(&name);
                    }
                }
                if list != self.my_filters.list {
                    self.put_my_filters(list);
                }
                if !closed {
                    self.my_filters.window = Some(Window::Manage(m));
                } else if m.before != self.my_filters.list {
                    self.manage.push(library_manage::Undo::MyFilters { label: crate::tr("Meine Filter verwalten").to_string(), before: m.before });
                }
            }
        }
    }
}

/// Line between the groups of the menu.
fn separator(ui: &mut egui::Ui) {
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);
}

#[cfg(test)]
pub(super) mod test_access {
    use super::*;

    /// The window "verwalten" with one change after the other, as its rows make them.
    pub fn manage(b: &mut LibraryView, f: impl FnOnce(&mut List)) {
        let Some(Window::Manage(mut m)) = b.my_filters.window.take() else { panic!("window closed") };
        let mut list = b.my_filters.list.clone();
        m.change(&mut list, None, f);
        b.my_filters.window = Some(Window::Manage(m));
        b.put_my_filters(list);
    }
}
