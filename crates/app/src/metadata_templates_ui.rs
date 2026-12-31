//! The window "Metadaten-Vorlagen": at the left the templates in their folders, at the right the chosen one with the
//! groups and fields of "Metadaten kopieren …" (`library::metadata_copy::Part`), here with a field for each value.
//!
//! Every change counts at once and is saved when the typing pauses; ⌘Z and ⇧⌘Z step through the changes of the window,
//! also a deleted template comes back. A value typed ticks its field, an emptied one unticks it; ticking an empty field
//! says that the photos' value is to go ("wird geleert"). The gold button puts the template onto the photos that were
//! selected when the window opened, or chooses it for the import when it was opened from there.

use super::*;
use crate::dialog::{self, Answer};
use library::meta_fields::FieldId;
use library::metadata_template::Values;

const WIDTH: f32 = 860.0;
const LIST_W: f32 = 216.0;
/// Height of the two columns; less in a low window.
const BODY_H: f32 = 430.0;
const AROUND: f32 = 250.0;
const FOOTER_H: f32 = 20.0;
const NAME_W: f32 = 240.0;
const ROW_H: f32 = 28.0;
/// Typing pauses this long before it is saved (seconds).
const SAVE_AFTER: f64 = 1.0;

/// What a change was about: a run of changes of the same thing is one step of ⌘Z.
#[derive(Clone, Debug, PartialEq)]
enum What {
    Name,
    Text(FieldId),
    Other,
}

pub(crate) struct Window {
    list: Vec<Template>,
    /// id of the one shown at the right
    chosen: Option<String>,
    /// values typed into fields that are not ticked (never saved)
    aside: Values,
    unfolded: BTreeSet<Part>,
    /// folders shut in the list
    shut: BTreeSet<String>,
    past: Vec<(Vec<Template>, Option<String>)>,
    future: Vec<(Vec<Template>, Option<String>)>,
    last: Option<(Option<String>, What)>,
    /// when the list last changed and has not been saved
    unsaved: Option<f64>,
    /// a folder being named: the folder renamed, or `None` for a new one of the chosen template; the text
    naming: Option<(Option<String>, String)>,
    focus_name: bool,
    /// photo a template can be made from
    source: Option<i64>,
    targets: Vec<i64>,
    for_import: bool,
    message: String,
}

/// The fields a part is made of, each with something in it?
fn filled(v: &Values, aside: &Values, item: Item) -> bool {
    match item {
        Item::Text(id) => [v, aside].iter().any(|v| v.texts.get(&id).is_some_and(|t| !t.trim().is_empty())),
        Item::Stars => [v, aside].iter().any(|v| v.stars.is_some_and(|n| n > 0)),
        Item::Label => [v, aside].iter().any(|v| v.label.is_some_and(|n| n > 0)),
    }
}

/// Tick or untick an item; the value of an unticked one waits in `aside`.
pub(super) fn set_tick(v: &mut Values, aside: &mut Values, item: Item, on: bool) {
    if v.has(item) == on {
        return;
    }
    let (from, to) = if on { (aside, v) } else { (v, aside) };
    match item {
        Item::Text(id) => {
            to.texts.insert(id, from.texts.remove(&id).unwrap_or_default());
        }
        Item::Stars => to.stars = Some(from.stars.take().unwrap_or(0)),
        Item::Label => to.label = Some(from.label.take().unwrap_or(0)),
    }
}

/// The tick of a group: some or none of its filled fields ticked → all of them, else none. Empty fields are never
/// ticked this way: that would empty them on the photos.
pub(super) fn toggle_part(v: &mut Values, aside: &mut Values, part: Part) {
    if part == Part::Keywords {
        match v.keywords.take() {
            Some(k) => aside.keywords = Some(k),
            None => v.keywords = Some(aside.keywords.take().unwrap_or_default()),
        }
        return;
    }
    let on = part.items().into_iter().any(|i| filled(v, aside, i) && !v.has(i));
    for item in part.items() {
        if on && filled(v, aside, item) || !on {
            set_tick(v, aside, item, on);
        }
    }
}

fn part_tick(v: &Values, aside: &Values, part: Part) -> lr::TickMark {
    if part == Part::Keywords {
        return v.keywords.is_some().into();
    }
    let ticked = part.items().into_iter().filter(|&i| v.has(i)).count();
    if ticked == 0 {
        lr::TickMark::Off
    } else if part.items().into_iter().any(|i| filled(v, aside, i) && !v.has(i)) {
        lr::TickMark::Partly
    } else {
        lr::TickMark::On
    }
}

/// The groups of a template that show unfolded at first: those with something in them.
fn used(v: &Values) -> BTreeSet<Part> {
    let mut out: BTreeSet<Part> = Part::ALL.into_iter().filter(|p| if *p == Part::Keywords { v.keywords.is_some() } else { p.items().iter().any(|&i| v.has(i)) }).collect();
    if out.is_empty() {
        out.insert(Part::Rights);
    }
    out
}

impl Window {
    pub(super) fn new(list: Vec<Template>, chosen: Option<String>, source: Option<i64>, targets: Vec<i64>, for_import: bool) -> Window {
        let mut w = Window {
            chosen: None,
            aside: Values::default(),
            unfolded: BTreeSet::new(),
            shut: BTreeSet::new(),
            past: Vec::new(),
            future: Vec::new(),
            last: None,
            unsaved: None,
            naming: None,
            focus_name: false,
            source,
            targets,
            for_import,
            message: String::new(),
            list,
        };
        w.choose(chosen);
        w
    }

    /// Show `id`, or the first one when it is not there.
    fn choose(&mut self, id: Option<String>) {
        let id = id.filter(|id| self.list.iter().any(|t| t.id == *id)).or_else(|| self.list.first().map(|t| t.id.clone()));
        self.aside = Values::default();
        self.naming = None;
        self.last = None;
        self.chosen = id;
        self.unfolded = self.current().map(|t| used(&t.values)).unwrap_or_default();
        if let Some(f) = self.current().map(|t| t.folder.clone()) {
            self.shut.remove(&f);
        }
    }

    #[cfg(test)]
    pub(super) fn templates(&self) -> &[Template] {
        &self.list
    }

    /// Test hook: the template of this name.
    pub(in super::super) fn choose_named(&mut self, name: &str) {
        let id = self.list.iter().find(|t| t.name == name).map(|t| t.id.clone());
        self.choose(id);
    }

    pub(super) fn current(&self) -> Option<&Template> {
        self.list.iter().find(|t| Some(&t.id) == self.chosen.as_ref())
    }

    /// Change the list: one step of ⌘Z, or a part of the last one when it goes on with the same field.
    fn change(&mut self, what: What, now: f64, f: impl FnOnce(&mut Vec<Template>)) {
        let before = self.list.clone();
        f(&mut self.list);
        if before == self.list {
            return;
        }
        let step = (self.chosen.clone(), what);
        if step.1 == What::Other || self.last.as_ref() != Some(&step) {
            self.past.push((before, self.chosen.clone()));
        }
        self.last = Some(step);
        self.future.clear();
        self.unsaved = Some(now);
    }

    fn change_current(&mut self, what: What, now: f64, f: impl FnOnce(&mut Template)) {
        let id = self.chosen.clone();
        self.change(what, now, |list| {
            if let Some(t) = list.iter_mut().find(|t| Some(&t.id) == id.as_ref()) {
                f(t);
            }
        });
    }

    pub(super) fn step(&mut self, forward: bool, now: f64) {
        let (from, to) = if forward { (&mut self.future, &mut self.past) } else { (&mut self.past, &mut self.future) };
        let Some((list, shown)) = from.pop() else { return };
        // each step carries the template it was about: the one shown before it, or the one it made
        to.push((std::mem::replace(&mut self.list, list), self.chosen.clone()));
        self.choose(shown);
        self.unsaved = Some(now);
    }

    /// A new template with these values in the folder of the chosen one, its name ready to be typed over.
    pub(super) fn add(&mut self, name: &str, values: Values, now: f64) {
        let folder = self.current().map(|t| t.folder.clone()).unwrap_or_default();
        let name = (1..).map(|n| if n == 1 { name.to_string() } else { format!("{name} {n}") }).find(|n| !self.list.iter().any(|t| t.name == *n)).unwrap_or_default();
        // (a deleted one that ⌘Z may bring back keeps its id)
        let taken: Vec<String> = self.list.iter().chain(self.past.iter().flat_map(|p| &p.0)).chain(self.future.iter().flat_map(|p| &p.0)).map(|t| t.id.clone()).collect();
        let id = mt::new_id(&name, taken.iter().map(String::as_str));
        self.change(What::Other, now, |list| {
            list.push(Template { id: id.clone(), name, folder, values });
            mt::sort(list);
        });
        self.choose(Some(id));
        self.focus_name = true;
    }

    pub(super) fn duplicate(&mut self, now: f64) {
        if let Some(t) = self.current().cloned() {
            self.add(&t.name, t.values, now);
        }
    }

    pub(super) fn delete(&mut self, now: f64) {
        let Some(at) = self.list.iter().position(|t| Some(&t.id) == self.chosen.as_ref()) else { return };
        self.change(What::Other, now, |list| {
            list.remove(at);
        });
        let next = self.list.get(at).or(self.list.last()).map(|t| t.id.clone());
        self.choose(next);
    }

    /// Move the chosen template (`from` `None`) or rename a whole folder.
    pub(super) fn set_folder(&mut self, from: Option<&str>, to: &str, now: f64) {
        let to = to.trim().to_string();
        let id = self.chosen.clone();
        self.change(What::Other, now, |list| {
            for t in list.iter_mut().filter(|t| from.map_or(Some(&t.id) == id.as_ref(), |f| t.folder == f)) {
                t.folder = to.clone();
            }
            mt::sort(list);
        });
    }

    /// Save what changed (a template without a name gets one).
    pub(super) fn save(&mut self) {
        if self.unsaved.take().is_none() {
            return;
        }
        let mut list = self.list.clone();
        for t in list.iter_mut().filter(|t| t.name.trim().is_empty()) {
            t.name = crate::tr("Neue Vorlage").to_string();
        }
        self.message = store(&list).err().unwrap_or_default();
    }

    /// Why the gold button is locked.
    fn locked(&self) -> Option<&'static str> {
        match self.current() {
            None => Some("Keine Vorlage gewählt"),
            Some(t) if t.values.is_empty() => Some("Kein Feld angehakt"),
            Some(_) if self.targets.is_empty() && !self.for_import => Some("Keine Fotos ausgewählt."),
            Some(_) => None,
        }
    }

    // ───────────────────────────────────────────── drawing

    fn header(&mut self, ui: &mut egui::Ui, now: f64) {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (icon, tip, key, on, forward) in [(lr::Icon::ArrowArcRight, "Wiederholen", "redo", !self.future.is_empty(), true), (lr::Icon::ArrowArcLeft, "Rückgängig", "undo", !self.past.is_empty(), false)] {
            let clicked = lr::locked(ui, (!on).then(|| crate::tr("Nichts geändert")), |ui| lr::icon_button_hint(ui, icon, false, &lr::with_shortcut(tip, key)));
            if clicked {
                self.step(forward, now);
            }
        }
    }

    /// The list at the left; returns `true` when a template is to be made from the photo.
    fn left(&mut self, ui: &mut egui::Ui, now: f64) -> bool {
        let mut from_photo = false;
        let list_h = ui.available_height() - lr::CONTROL_H - 6.0;
        let (frame, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), list_h), egui::Sense::hover());
        ui.painter().rect(frame, 0.0, lr::gray(0x19), egui::Stroke::new(1.0, lr::gray(0x30)), egui::StrokeKind::Inside);
        let mut rows = ui.new_child(egui::UiBuilder::new().max_rect(frame.shrink(4.0)));
        rows.set_clip_rect(frame.shrink(1.0).intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("metadata-template-list").auto_shrink([false, false]).show(&mut rows, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let shown: Vec<(String, String, String)> = self.list.iter().map(|t| (t.id.clone(), t.name.clone(), t.folder.clone())).collect();
            let mut folder = String::new();
            for (id, name, f) in shown {
                if f != folder {
                    folder = f.clone();
                    self.folder_row(ui, &folder, now);
                }
                if self.shut.contains(&f) {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(if f.is_empty() { 0.0 } else { 12.0 });
                    let name = if name.trim().is_empty() { crate::tr("Neue Vorlage") } else { name.as_str() };
                    let r = lr::list_item(ui, name, self.chosen.as_ref() == Some(&id));
                    if r.clicked() || r.secondary_clicked() {
                        self.save();
                        self.choose(Some(id.clone()));
                    }
                    r.context_menu(|ui| self.entry_menu(ui, now));
                });
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let plus = lr::ghost_icon_button(ui, lr::Icon::Plus, lr::ICON_BUTTON, 15.0, false, true);
            lr::hover_tip(ui, &plus, crate::tr("Neue Vorlage"));
            egui::Popup::menu(&plus).show(|ui| {
                if lr::menu_item(ui, crate::tr("Leere Vorlage"), "", true) {
                    self.add(crate::tr("Neue Vorlage"), Values::default(), now);
                }
                from_photo = lr::menu_item_why(ui, crate::tr("Aus dem aktiven Foto …"), "", self.source.is_some(), crate::tr("Kein Foto aktiv"));
            });
            lr::locked(ui, self.chosen.is_none().then(|| crate::tr("Keine Vorlage gewählt")), |ui| {
                let more = lr::ghost_icon_button(ui, lr::Icon::DotsThreeVertical, lr::ICON_BUTTON, 15.0, false, true);
                lr::hover_tip(ui, &more, crate::tr("Weitere Befehle"));
                egui::Popup::menu(&more).show(|ui| self.entry_menu(ui, now));
            });
        });
        from_photo
    }

    fn entry_menu(&mut self, ui: &mut egui::Ui, now: f64) {
        if lr::menu_item(ui, crate::tr("Umbenennen"), "", true) {
            self.focus_name = true;
        }
        if lr::menu_item(ui, crate::tr("Duplizieren"), "", true) {
            self.duplicate(now);
        }
        ui.separator();
        if lr::menu_item(ui, crate::tr("Löschen"), "", true) {
            self.delete(now);
        }
    }

    /// A folder of the list: a click opens or shuts it, its menu renames it.
    fn folder_row(&mut self, ui: &mut egui::Ui, folder: &str, now: f64) {
        if self.naming.as_ref().is_some_and(|(from, _)| from.as_deref() == Some(folder)) {
            self.naming_field(ui, now);
            return;
        }
        let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
        if r.hovered() {
            ui.painter().rect_filled(rect, 0.0, lr::HOVER_FILL());
        }
        let open = !self.shut.contains(folder);
        let x = lr::paint_fold_caret(ui.painter(), rect.left() + 2.0, rect.center().y, lr::FOLD_CARET_SIZE, open, lr::TEXT_DIM()).max(rect.left() + 16.0);
        let g = lr::elided(ui.painter(), folder, egui::TextStyle::Body.resolve(ui.style()), lr::TEXT_DIM(), rect.right() - x - 6.0);
        lr::truncated_tip(ui, &r, folder, g.elided, None);
        ui.painter().galley(egui::pos2(x + 2.0, rect.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
        if r.clicked() && !self.shut.remove(folder) {
            self.shut.insert(folder.to_string());
        }
        r.context_menu(|ui| {
            if lr::menu_item(ui, crate::tr("Ordner umbenennen"), "", true) {
                self.naming = Some((Some(folder.to_string()), folder.to_string()));
            }
        });
    }

    /// The name of a folder is typed; ↩ or leaving the field takes it, Esc leaves it as it was.
    fn naming_field(&mut self, ui: &mut egui::Ui, now: f64) {
        let Some((from, mut text)) = self.naming.take() else { return };
        let id = egui::Id::unique("metadata-template-folder");
        let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut text).id(id).hint_text(crate::tr("Name des Ordners")).desired_width(ui.available_width() - 8.0));
        if r.lost_focus() {
            if !ui.input(|i| i.key_pressed(egui::Key::Escape)) && !text.trim().is_empty() {
                self.set_folder(from.as_deref(), &text, now);
            }
            return;
        }
        if !r.has_focus() {
            r.request_focus();
        }
        self.naming = Some((from, text));
    }

    fn right(&mut self, ui: &mut egui::Ui, now: f64) {
        let Some(t) = self.current().cloned() else {
            ui.centered_and_justified(|ui| ui.label(egui::RichText::new(crate::tr("Keine")).color(lr::TEXT_DIM())));
            return;
        };
        let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::hover());
        let folder_w = 200.0f32.min(line.width() * 0.4);
        let column = |rect: egui::Rect| egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min));
        let mut left = ui.new_child(column(line.with_max_x(line.right() - folder_w - 12.0)));
        left.label(egui::RichText::new(crate::tr("Name")).small().color(lr::TEXT_DIM()));
        let mut name = t.name.clone();
        let id = egui::Id::unique("metadata-template-name");
        let width = left.available_width() - 8.0;
        let out = lr::edit_field(&mut left, egui::TextEdit::singleline(&mut name).id(id).desired_width(width));
        if std::mem::take(&mut self.focus_name) {
            out.request_focus();
            // the whole name marked, to type over it
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(name.chars().count()))));
            state.store(ui.ctx(), id);
        }
        if out.changed() {
            self.change_current(What::Name, now, |t| t.name = name);
        }
        if out.lost_focus() {
            mt::sort(&mut self.list);
        }
        let mut right = ui.new_child(column(line.with_min_x(line.right() - folder_w)));
        right.label(egui::RichText::new(crate::tr("Ordner")).small().color(lr::TEXT_DIM()));
        if self.naming.as_ref().is_some_and(|(from, _)| from.is_none()) {
            self.naming_field(&mut right, now);
        } else {
            self.folder_menu(&mut right, &t.folder, now);
        }
        ui.add_space(6.0);
        let (frame, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        let ground = lr::gray(0x19);
        ui.painter().rect(frame, 0.0, ground, egui::Stroke::new(1.0, lr::gray(0x30)), egui::StrokeKind::Inside);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(frame.shrink(8.0)));
        child.set_clip_rect(frame.shrink(1.0).intersect(ui.clip_rect()));
        let width = child.available_width() - 14.0;
        let out = egui::ScrollArea::vertical().id_salt(("metadata-template-fields", &t.id)).auto_shrink([false, false]).show(&mut child, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.0;
            for part in Part::ALL {
                self.part(ui, part, now);
            }
        });
        let (at, view) = (out.state.offset().y, out.inner_rect.height());
        lr::scroll_fades(&ui.painter_at(out.inner_rect), out.inner_rect, ground, at > 0.5, at + view < out.content_size.y - 0.5);
    }

    fn folder_menu(&mut self, ui: &mut egui::Ui, folder: &str, now: f64) {
        ui.spacing_mut().interact_size.y = lr::CONTROL_H - 2.0;
        let shown = if folder.is_empty() { crate::tr("Keiner") } else { folder };
        let mut to = None;
        let w = ui.available_width();
        lr::combo("metadata-template-folder-menu").selected_text(shown).width(w).truncate().height(f32::INFINITY).show_ui(ui, |ui| {
            if ui.selectable_label(folder.is_empty(), crate::tr("Keiner")).clicked() {
                to = Some(String::new());
            }
            for f in folders(&self.list) {
                if ui.selectable_label(f == folder, &f).clicked() {
                    to = Some(f);
                }
            }
            ui.separator();
            if ui.selectable_label(false, crate::tr("Neuer Ordner …")).clicked() {
                self.naming = Some((None, String::new()));
            }
        });
        if let Some(to) = to {
            self.set_folder(None, &to, now);
        }
    }

    /// Change the values and what is set aside of the chosen template.
    fn change_values(&mut self, what: What, now: f64, f: impl FnOnce(&mut Values, &mut Values)) {
        let mut aside = std::mem::take(&mut self.aside);
        self.change_current(what, now, |t| f(&mut t.values, &mut aside));
        self.aside = aside;
    }

    /// A group: its row and, unfolded, its fields.
    fn part(&mut self, ui: &mut egui::Ui, part: Part, now: f64) {
        let Some(v) = self.current().map(|t| t.values.clone()) else { return };
        let open = self.unfolded.contains(&part);
        let (all, ticked) = if part == Part::Keywords { (0, v.keywords.as_ref().map_or(0, |k| k.1.len())) } else { (part.items().len(), part.items().iter().filter(|&&i| v.has(i)).count()) };
        let value = if part == Part::Keywords { if ticked > 0 { ticked.to_string() } else { String::new() } } else { crate::trf!("{a} von {b}", a = ticked, b = all) };
        let mark = part_tick(&v, &self.aside, part);
        let nothing = part != Part::Keywords && !part.items().into_iter().any(|i| v.has(i) || filled(&v, &self.aside, i));
        let (mut fold, mut toggle, mut mode) = (false, false, None);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), GROUP_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_height(GROUP_H);
            fold = fold_button(ui, open);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if part == Part::Keywords {
                    let was = v.keywords.as_ref().or(self.aside.keywords.as_ref()).map(|k| k.0).unwrap_or_default();
                    let mut m = was;
                    lr::locked(ui, v.keywords.is_none().then(crate::lock_reason::keywords_left_out).as_deref(), |ui| {
                        lr::segmented(ui, &mut m, &[(KeywordMode::Replace, crate::tr("ersetzen")), (KeywordMode::Add, crate::tr("ergänzen"))]);
                    });
                    mode = (m != was).then_some(m);
                    ui.add_space(lr::ITEM_GAP);
                }
                let width = ui.available_width();
                // a group with nothing in it has nothing to tick: the click opens it
                toggle = lr::tick_row(ui, width, mark, crate::tr(part.label()), NAME_W + CARET_W - lr::TICK_NAME_X, &value).0.clicked();
            });
        });
        if fold || (toggle && nothing) {
            if !self.unfolded.remove(&part) {
                self.unfolded.insert(part);
            }
        } else if toggle {
            self.change_values(What::Other, now, |v, aside| toggle_part(v, aside, part));
            self.unfolded.insert(part);
        }
        if let Some(m) = mode {
            self.change_values(What::Other, now, |v, _| {
                if let Some(k) = &mut v.keywords {
                    k.0 = m;
                }
            });
        }
        if !open {
            return;
        }
        if part == Part::Keywords {
            self.keywords(ui, &v, now);
        } else {
            for item in part.items() {
                self.item(ui, &v, item, now);
            }
        }
        ui.add_space(4.0);
    }

    fn keywords(&mut self, ui: &mut egui::Ui, v: &Values, now: f64) {
        let paths = v.keywords.as_ref().or(self.aside.keywords.as_ref()).map(|k| k.1.clone()).unwrap_or_default();
        let shown: Vec<String> = paths.iter().map(|p| p.replace('|', library::keywords::SHOWN_SEPARATOR)).collect();
        let mut new = None;
        indented(ui, |ui, width| {
            ui.allocate_ui_with_layout(egui::vec2(width, ROW_H), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.add_space(2.0);
                new = crate::mark_fields::keywords(ui, "metadata-template", &shown);
                if v.keywords.as_ref().is_some_and(|k| k.0 == KeywordMode::Replace && k.1.is_empty()) {
                    ui.label(egui::RichText::new(crate::tr("alle werden entfernt")).small().color(lr::TEXT_DIM()));
                }
            });
        });
        if let Some(new) = new {
            let mut list: Vec<String> = Vec::new();
            for k in new.iter().map(|k| library::viewed_meta::stored_path(k)).filter(|k| !k.is_empty()) {
                if !list.contains(&k) {
                    list.push(k);
                }
            }
            self.change_values(What::Other, now, |v, aside| {
                let mode = v.keywords.take().or(aside.keywords.take()).map(|k| k.0).unwrap_or_default();
                // the last one taken out: the keywords no longer belong to the template
                let to = if list.is_empty() { aside } else { v };
                to.keywords = Some((mode, list));
            });
        }
    }

    /// A field: its tick, its name, its value.
    fn item(&mut self, ui: &mut egui::Ui, v: &Values, item: Item, now: f64) {
        let ticked = v.has(item);
        let lines = matches!(item, Item::Text(id) if library::meta_fields::def(id).multiline);
        let from = if ticked { v } else { &self.aside };
        let mut toggle = false;
        let mut text = None;
        let mut number = None;
        indented(ui, |ui, width| {
            let h = if lines { ROW_H + 16.0 } else { ROW_H };
            let (row, _) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::hover());
            let tick = egui::Rect::from_min_size(row.min + egui::vec2(0.0, (ROW_H - lr::TICK_ROW_H) / 2.0), egui::vec2(NAME_W, lr::TICK_ROW_H));
            let label = crate::tr(item.label());
            let (r, cut) = lr::tick_row(&mut ui.new_child(egui::UiBuilder::new().max_rect(tick)), NAME_W, ticked.into(), label, NAME_W - lr::TICK_NAME_X, "");
            if cut {
                lr::hover_tip(ui, &r, label);
            }
            toggle = r.clicked();
            let mut field = ui.new_child(egui::UiBuilder::new().max_rect(row.with_min_x(row.left() + NAME_W)).layout(if lines { egui::Layout::top_down(egui::Align::Min) } else { egui::Layout::left_to_right(egui::Align::Center) }));
            let gone = |ui: &mut egui::Ui| {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(crate::tr("wird entfernt")).small().color(lr::TEXT_DIM()));
            };
            match item {
                Item::Text(id) => {
                    let mut t = from.texts.get(&id).cloned().unwrap_or_default();
                    let edit = if lines { egui::TextEdit::multiline(&mut t).desired_rows(2) } else { egui::TextEdit::singleline(&mut t) };
                    let edit = edit.id(egui::Id::unique(("metadata-template-field", item.key()))).desired_width(field.available_width() - 8.0);
                    let r = lr::edit_field(&mut field, if ticked { edit.hint_text(crate::tr("wird geleert")) } else { edit });
                    text = r.changed().then_some((id, t));
                }
                Item::Stars => {
                    let n = from.stars.unwrap_or(0);
                    number = crate::mark_fields::stars(&mut field, n).map(|s| if s == n && ticked { 0 } else { s });
                    if ticked && n == 0 {
                        gone(&mut field);
                    }
                }
                Item::Label => {
                    let n = from.label.unwrap_or(0);
                    number = crate::mark_fields::labels(&mut field, "metadata-template", n).map(|s| if s == n && ticked { 0 } else { s });
                    if ticked && n == 0 {
                        gone(&mut field);
                    }
                }
            }
        });
        if toggle {
            self.change_values(What::Other, now, |v, aside| set_tick(v, aside, item, !ticked));
        }
        if let Some((id, t)) = text {
            self.change_values(What::Text(id), now, |v, aside| {
                // something typed ticks the field, nothing left unticks it
                set_tick(v, aside, item, !t.trim().is_empty());
                let to = if v.has(item) { v } else { aside };
                to.texts.insert(id, t);
            });
        }
        if let Some(n) = number {
            self.change_values(What::Other, now, |v, aside| {
                set_tick(v, aside, item, n > 0);
                let to = if n > 0 { v } else { aside };
                if item == Item::Stars {
                    to.stars = Some(n);
                } else {
                    to.label = Some(n);
                }
            });
        }
    }

    fn footer(&self, ui: &mut egui::Ui) {
        let (text, color) = if !self.message.is_empty() {
            (self.message.clone(), lr::STATE_WARN())
        } else if let Some(why) = self.locked() {
            (crate::tr(why).to_string(), lr::TEXT_DIM())
        } else {
            (self.current().map(|t| summary(&t.values)).unwrap_or_default(), lr::TEXT_DIM())
        };
        let r = ui.add(egui::Label::new(egui::RichText::new(&text).small().color(color)).truncate());
        if !lr::fits_width(ui, &text, r.rect.width()) {
            lr::hover_tip(ui, &r, &text);
        }
    }
}

impl LibraryView {
    /// "Metadaten-Vorlagen …": the window for `targets`; `source`: the photo a new template can be made from.
    pub(crate) fn open_metadata_templates(&mut self, source: Option<i64>, targets: Vec<i64>) {
        self.meta_copy.templates = Some(Window::new(all().to_vec(), None, source, targets, false));
    }

    /// A new template with the values of `clip` in the open window.
    pub(in super::super) fn add_metadata_template(&mut self, ctx: &egui::Context, clip: &Clip) {
        let now = ctx.input(|i| i.time);
        if let Some(w) = self.meta_copy.templates.as_mut() {
            w.add(crate::tr("Neue Vorlage"), Values::from_clip(clip), now);
        }
    }

    /// The menu bar's ⌘Z / ⇧⌘Z while the window is open. `false`: it is closed.
    pub(crate) fn metadata_templates_step(&mut self, ctx: &egui::Context, forward: bool) -> bool {
        let now = ctx.input(|i| i.time);
        self.meta_copy.templates.as_mut().map(|w| w.step(forward, now)).is_some()
    }

    /// Per frame, after the import window (this one may lie above it).
    pub(in super::super::super) fn metadata_templates_frame(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if let Some(id) = FOR_IMPORT.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let source = self.active;
            self.meta_copy.templates = Some(Window::new(all().to_vec(), Some(id), source, Vec::new(), true));
        }
        // the choice of fields from the photo comes first; this window waits behind it
        if self.meta_copy.choosing_for_template() {
            return;
        }
        let Some(mut w) = self.meta_copy.templates.take() else { return };
        let now = ctx.input(|i| i.time);
        for (mods, forward) in [(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, true), (egui::Modifiers::COMMAND, false)] {
            if ctx.input_mut(|i| i.consume_key(mods, egui::Key::Z)) {
                w.step(forward, now);
            }
        }
        let photos = dialog::count(w.targets.len(), crate::tr("Foto"), crate::tr("Fotos"));
        let primary = if w.for_import {
            crate::tr("Für den Import wählen").to_string()
        } else if w.targets.is_empty() {
            crate::tr("Anwenden").to_string()
        } else {
            crate::trf!("Auf {a} anwenden", a = photos).to_string()
        };
        // (↩ ends a field here; it must not write onto photos by the way)
        let buttons = dialog::Buttons { enter: dialog::Enter::Off, primary: Some((&primary, dialog::Style::Normal, w.locked().is_none())), ..dialog::Buttons::close() };
        let height = (ctx.content_rect().height() - AROUND).clamp(200.0, BODY_H);
        let mut from_photo = false;
        let answer = dialog::show_scrolling_closing(
            ctx,
            "metadata-templates",
            "Metadaten-Vorlagen",
            WIDTH,
            FOOTER_H,
            |ui, part| match part {
                dialog::Part::Header => w.header(ui, now),
                dialog::Part::Footer => w.footer(ui),
                dialog::Part::Body => {
                    let (area, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
                    let column = |rect: egui::Rect| egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min));
                    from_photo |= w.left(&mut ui.new_child(column(area.with_max_x(area.left() + LIST_W))), now);
                    w.right(&mut ui.new_child(column(area.with_min_x(area.left() + LIST_W + 14.0))), now);
                }
            },
            buttons,
            dialog::Closing::EscOnly,
        );
        let answer = match self.meta_copy.test.template_press.take() {
            Some(true) if w.locked().is_none() => Answer::Primary,
            Some(false) => Answer::Cancel,
            _ => answer,
        };
        // saved when the typing pauses, at the latest when the window is left
        match w.unsaved {
            Some(at) if answer != Answer::Open || !ctx.egui_wants_keyboard_input() || now - at >= SAVE_AFTER => w.save(),
            Some(_) => ctx.request_repaint_after(std::time::Duration::from_millis(300)),
            None => {}
        }
        // what could not be saved stays in the window
        let answer = if w.message.is_empty() || answer == Answer::Cancel { answer } else { Answer::Open };
        match answer {
            Answer::Cancel => return,
            Answer::Primary => {
                let id = w.chosen.clone().unwrap_or_default();
                if w.for_import {
                    self.import_choose_metadata(&id);
                } else if let Some(t) = self.apply_metadata_template(&id, std::mem::take(&mut w.targets)) {
                    actions.push(Action::Status(t));
                }
                return;
            }
            Answer::Open => {}
        }
        let source = w.source.filter(|_| from_photo);
        self.meta_copy.templates = Some(w);
        if let Some(t) = source.and_then(|image| self.metadata_for_template(image)) {
            actions.push(Action::Status(t));
        }
    }
}
