//! "Metadaten kopieren … / Metadaten einfügen" (`library::metadata_copy`): the descriptive metadata of the active
//! photo onto the selection, by groups or single fields. Same handling as "Einstellungen kopieren … / einfügen": copying opens a dialog
//! with a tick per group (remembered in `settings.json`, `metadataCopy`), each unfolding to its fields with the values
//! of the photo; pasting writes onto the selection without
//! asking again – in the library the selected photos, in Develop the open photo and the filmstrip selection.
//!
//! One owner: [`State`] in the library view holds the dialog and the copied metadata. Ways in: two icon buttons in the
//! header of the tray INFO (as copy/paste of the settings in the header of BEARBEITEN), the photo's context menu, the
//! menu bar (Bearbeiten) and ⌥⌘C / ⌥⌘V. A right-click on a row of METADATEN copies that field
//! alone ("Feld kopieren"). The ⋮ menu of STICHWÖRTER copies just the keywords without a dialog; it draws through a plain `fn` and leaves a request the
//! view takes in its next frame. Every way pastes through the same "Metadaten einfügen"; its tooltip names what the
//! clip carries.
//!
//! The paste runs on the background writer in one transaction; one ⌘Z puts every target back
//! (`library_manage::Undo::Metadata`). Photos of a viewed folder have no library entry: their metadata is copied from
//! and pasted into their XMP sidecars (`view_folder_meta.rs`); a paste onto a mix of both is refused with the reason.

use super::*;
use library::metadata_copy::{self as mc, Choice, Clip, Draft, Item, KeywordMode, Part, Scope, Tick};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU8, Ordering};

#[path = "metadata_templates.rs"]
pub(crate) mod metadata_templates;

/// The open dialog: what is being put together, the groups unfolded.
pub(super) struct Open {
    draft: Draft,
    unfolded: BTreeSet<Part>,
    /// a viewed photo whose own file is still being read: its values follow
    waiting: bool,
    use_for: UseFor,
}

/// What the chosen fields are for.
#[derive(PartialEq)]
enum UseFor {
    /// the clipboard; a template made from the dialog is offered for these photos
    Paste(Vec<i64>),
    /// a new template of the open window "Metadaten-Vorlagen"
    Template,
}

#[derive(Default)]
pub(super) struct State {
    dialog: Option<Open>,
    /// the window "Metadaten-Vorlagen"
    templates: Option<metadata_templates::window::Window>,
    clip: Option<Clip>,
    test: TestDone,
    /// pastes handed to the writer and not finished: the writer works in order and may wait for the library (an
    /// import or sync writing), so a paste can take a while; it shows as running work meanwhile
    pending: usize,
    /// since when `pending` is above 0
    pending_since: Option<sysdirs::clock::Instant>,
}

impl State {
    /// The running activity while a paste is under way (shown after half a second: a quick one does not flicker).
    pub(super) fn activity(&self) -> Option<crate::activity::Task> {
        let long = self.pending_since.is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(500));
        (self.pending > 0 && long).then(|| crate::activity::Task::new(crate::activity::Rank::Started, crate::tr("Metadaten werden eingefügt …").to_string()))
    }

    /// A paste into viewed photos (`view_folder_meta.rs`) is handed over / finished.
    pub(super) fn paste_started(&mut self) {
        if self.pending == 0 {
            self.pending_since = Some(sysdirs::clock::Instant::now());
        }
        self.pending += 1;
    }

    pub(super) fn paste_finished(&mut self) {
        self.pending = self.pending.saturating_sub(1);
        if self.pending == 0 {
            self.pending_since = None;
        }
    }

    /// The fields of a new template are being chosen: its window waits.
    fn choosing_for_template(&self) -> bool {
        self.dialog.as_ref().is_some_and(|o| o.use_for == UseFor::Template)
    }

    /// Stars copied from a photo that is not among the targets.
    #[cfg(test)]
    pub(super) fn test_clip(&mut self, stars: i64) {
        self.clip = Some(Clip { source: -1, scope: mc::Scope { stars: true, ..Default::default() }, stars: Some(stars), ..Default::default() });
    }

    pub(super) fn has_clip(&self) -> bool {
        self.clip.is_some()
    }

    /// What the clip carries, short ("Stichwörter (ergänzen)" / "Titel, Beschreibung, Urheber …").
    pub(super) fn clip_summary(&self) -> Option<String> {
        let c = self.clip.as_ref()?;
        let names = clip_words(c);
        Some(if names.len() > 4 { format!("{} …", names[..4].join(", ")) } else { names.join(", ") })
    }
}

/// What a clip writes, a word or two each: "Stichwörter (ergänzen)", "Überschrift (leeren)", "Stadt".
fn clip_words(c: &Clip) -> Vec<String> {
    let effect = |e| match e {
        mc::Effect::Add => crate::tr("ergänzen"),
        mc::Effect::Replace => crate::tr("ersetzen"),
        mc::Effect::Clear => crate::tr("leeren"),
    };
    c.summary().into_iter().map(|(name, e)| e.map_or_else(|| crate::tr(name).to_string(), |e| format!("{} ({})", crate::tr(name), effect(e)))).collect()
}

/// Request of the ⋮ menu of STICHWÖRTER: 1 keywords (add), 2 keywords (replace).
static REQUEST: AtomicU8 = AtomicU8::new(0);

/// ⋮ of STICHWÖRTER: the keywords alone into the metadata clip. Two entries rather than a mode to set: the usual case
/// (add) is one click, "replace" is named where it is chosen.
pub fn keywords_menu(ui: &mut egui::Ui) {
    if lr::menu_item(ui, crate::tr("Stichwörter kopieren"), "", true) {
        REQUEST.store(1, Ordering::Relaxed);
        ui.close();
    }
    if lr::menu_item(ui, crate::tr("Stichwörter kopieren (ersetzen)"), "", true) {
        REQUEST.store(2, Ordering::Relaxed);
        ui.close();
    }
}

const WIDTH: f32 = 560.0;
/// Height of the list of groups; the same folded and unfolded, so the dialog never jumps.
const LIST_H: f32 = 340.0;
/// What the dialog needs besides the list (title, buttons, margins): in a low window the list gets less.
const AROUND_LIST: f32 = 240.0;
/// Column of the unfolding caret before the groups; the fields are indented by as much.
const CARET_W: f32 = 22.0;
/// Between the caret and the tick of its group.
const CARET_GAP: f32 = 2.0;
/// Height of a group's row (the keywords have a segmented choice in theirs).
const GROUP_H: f32 = 26.0;
/// From the names to the values, the same column for groups and fields.
const NAME_W: f32 = 212.0;

/// The value of an item as the list shows it.
fn item_value(source: &Clip, item: Item) -> Option<String> {
    match item {
        Item::Text(id) => source.text(id).map(str::to_string),
        Item::Stars => source.stars.map(|n| "★".repeat(n.clamp(0, 5) as usize)),
        Item::Label => source.label.map(|n| crate::label_names_ui::name(n.clamp(0, 255) as u8)),
    }
}

/// The groups with their ticks, unfolded ones with their fields and values.
fn groups(ui: &mut egui::Ui, open: &mut Open) {
    let height = (ui.ctx().content_rect().height() - AROUND_LIST).clamp(120.0, LIST_H);
    // clear of the scroll bar, and the same whether it shows or not
    let width = ui.available_width() - 22.0;
    let out = egui::ScrollArea::vertical().id_salt("metadata-copy-groups").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 2.0;
        for part in Part::ALL {
            group_row(ui, open, part);
            if open.unfolded.contains(&part) {
                if part == Part::Keywords {
                    keyword_rows(ui, &mut open.draft);
                } else {
                    item_rows(ui, &mut open.draft, part);
                }
                ui.add_space(4.0);
            }
        }
    });
    // no hard cut through a row at the edges; the ground of `dialog::options`
    let (at, view) = (out.state.offset().y, out.inner_rect.height());
    lr::scroll_fades(&ui.painter_at(out.inner_rect), out.inner_rect, lr::gray(0x19), at > 0.5, at + view < out.content_size.y - 0.5);
}

fn group_row(ui: &mut egui::Ui, open: &mut Open, part: Part) {
    let (taken, there) = open.draft.count(part);
    let empty = (there == 0).then(crate::lock_reason::source_empty);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), GROUP_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_height(GROUP_H);
        ui.spacing_mut().item_spacing.x = 0.0;
        if fold_button(ui, open.unfolded.contains(&part)) && !open.unfolded.remove(&part) {
            open.unfolded.insert(part);
        }
        let row = |ui: &mut egui::Ui, draft: &mut Draft| {
            let value = if there == 0 { crate::tr("leer").to_string() } else { crate::trf!("{a} von {b}", a = taken, b = there) };
            let mark = match draft.tick(part) {
                Tick::Off => lr::TickMark::Off,
                Tick::Some => lr::TickMark::Partly,
                Tick::On => lr::TickMark::On,
            };
            let width = ui.available_width();
            lr::locked(ui, empty.as_deref(), |ui| {
                if lr::tick_row(ui, width, mark, crate::tr(part.label()), NAME_W, &value).0.clicked() {
                    draft.toggle_part(part);
                }
            });
        };
        if part != Part::Keywords {
            row(ui, &mut open.draft);
            return;
        }
        // the keywords also say how they go on, at the right end of their row
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let why = empty.clone().or_else(|| (taken == 0).then(crate::lock_reason::keywords_left_out));
            let mut mode = open.draft.choice().keywords;
            lr::locked(ui, why.as_deref(), |ui| {
                lr::segmented(ui, &mut mode, &[(KeywordMode::Replace, crate::tr("ersetzen")), (KeywordMode::Add, crate::tr("ergänzen"))]);
            });
            open.draft.set_keyword_mode(mode);
            ui.add_space(lr::ITEM_GAP);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| row(ui, &mut open.draft));
        });
    });
}

/// The caret before a group; `true`: clicked.
fn fold_button(ui: &mut egui::Ui, unfolded: bool) -> bool {
    ui.spacing_mut().item_spacing.x = 0.0;
    let (rect, caret) = ui.allocate_exact_size(egui::vec2(CARET_W - CARET_GAP, lr::TICK_ROW_H), egui::Sense::click());
    ui.add_space(CARET_GAP);
    let color = if caret.hovered() || caret.has_focus() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
    lr::paint_fold_caret(ui.painter(), rect.left() + 4.0, rect.center().y, lr::FOLD_CARET_SIZE, unfolded, color);
    lr::hover_tip(ui, &caret, crate::tr(if unfolded { "Zuklappen" } else { "Aufklappen" }));
    caret.clicked()
}

fn item_rows(ui: &mut egui::Ui, draft: &mut Draft, part: Part) {
    for item in part.items() {
        let value = item_value(draft.source(), item);
        let why = value.is_none().then(crate::lock_reason::source_empty);
        indented(ui, |ui, width| {
            lr::locked(ui, why.as_deref(), |ui| {
                let shown = value.as_deref().unwrap_or(crate::info_fields::EMPTY);
                // an empty field goes nowhere: no tick, also when the remembered choice names it (that stays as it is)
                let ticked = value.is_some() && draft.choice().has(item);
                let (r, cut) = lr::tick_row(ui, width, ticked.into(), crate::tr(item.label()), NAME_W - CARET_W, shown);
                if cut {
                    lr::hover_tip(ui, &r, shown);
                }
                if r.clicked() {
                    draft.toggle(item);
                }
            });
        });
    }
}

fn keyword_rows(ui: &mut egui::Ui, draft: &mut Draft) {
    for path in draft.source().keyword_paths.clone() {
        let shown = path.replace('|', library::keywords::SHOWN_SEPARATOR);
        indented(ui, |ui, width| {
            let (r, cut) = lr::tick_row(ui, width, draft.takes_keyword(&path).into(), &shown, width - lr::TICK_NAME_X, "");
            if cut {
                lr::hover_tip(ui, &r, &shown);
            }
            if r.clicked() {
                draft.toggle_keyword(&path);
            }
        });
    }
}

/// A row below a group, its box under the group's name.
fn indented(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui, f32)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(2.0 * CARET_W);
        let width = ui.available_width();
        add(ui, width);
    });
}

impl LibraryView {
    /// "Metadaten kopieren …" for `image`: the dialog with the remembered choice. `selected`: the photos a template
    /// made from it would go to.
    pub fn copy_metadata(&mut self, image: i64, selected: Vec<i64>) -> Option<String> {
        self.choose_metadata(image, UseFor::Paste(selected))
    }

    /// The same choice for a new template (`metadata_templates.rs`).
    fn metadata_for_template(&mut self, image: i64) -> Option<String> {
        self.choose_metadata(image, UseFor::Template)
    }

    fn choose_metadata(&mut self, image: i64, use_for: UseFor) -> Option<String> {
        let all = match self.capture_metadata(image, &Scope::everything()) {
            Ok(clip) => clip,
            Err(e) => return Some(crate::trf!("Nicht kopiert: {e}", e = e)),
        };
        let waiting = view_folder_guard::viewed(image) && !self.viewed_file_read(image);
        self.meta_copy.dialog = Some(Open { draft: Draft::new(all, Choice::load()), unfolded: BTreeSet::new(), waiting, use_for });
        None
    }

    /// Read `scope` from a library photo or one of a viewed folder.
    fn capture_metadata(&self, image: i64, scope: &Scope) -> Result<Clip, String> {
        if view_folder_guard::viewed(image) {
            self.capture_viewed(image, scope).ok_or_else(|| crate::lock_reason::source_empty())
        } else {
            mc::capture(self.db.as_ref().ok_or_else(crate::lock_reason::source_empty)?, image, scope)
        }
    }

    /// "Metadaten einfügen" onto `targets` (the source itself is left out). Returns a line for the status: the reason
    /// nothing happens. A paste under way is a running activity (`State::pending`).
    pub fn paste_metadata(&mut self, targets: Vec<i64>) -> Option<String> {
        let Some(clip) = self.meta_copy.clip.clone() else {
            return Some(crate::tr("Keine Metadaten kopiert").to_string());
        };
        let targets: Vec<i64> = targets.into_iter().filter(|&b| b != clip.source).collect();
        if targets.is_empty() {
            return Some(crate::tr("Keine anderen Fotos ausgewählt.").to_string());
        }
        let n = targets.len();
        let label = crate::trf!("Metadaten in {a} eingefügt", a = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")));
        self.write_metadata(clip, targets, label)
    }

    /// Write `clip` onto `targets` in the background: pasted or from a template. `label` names it when done and for
    /// ⌘Z. Returns the reason nothing happens.
    fn write_metadata(&mut self, clip: Clip, targets: Vec<i64>, label: String) -> Option<String> {
        match self.viewed_targets(&targets) {
            Err(why) => return Some(why),
            Ok(Some(sidecars)) => {
                self.paste_viewed(clip, targets, sidecars, label);
                return None;
            }
            Ok(None) => {}
        }
        let sidecars = library::store::write_sidecars();
        self.meta_copy.paste_started();
        let queued = self.in_background(
            move |db| mc::paste(db, &clip, &targets, sidecars),
            move |b, actions, r| {
                b.meta_copy.paste_finished();
                match r {
                Ok(o) => {
                    b.after_metadata_change(&o.rated, actions);
                    let line = if o.changed.is_empty() {
                        crate::tr("Metadaten unverändert").to_string()
                    } else {
                        label.to_string()
                    };
                    if !o.undo.is_empty() {
                        b.manage.push(library_manage::Undo::Metadata { label: label.clone(), undo: o.undo });
                        b.last_was_rating = false;
                    }
                    actions.push(Action::Status(line));
                }
                Err(e) => actions.push(Action::Status(crate::trf!("Nicht gespeichert: {e}", e = e))),
                }
            },
        );
        if !queued {
            self.meta_copy.paste_finished();
        }
        None
    }

    /// ⌘Z of a paste (`library_manage::Undo::Metadata`).
    pub(super) fn undo_metadata_paste(&mut self, label: String, undo: mc::Undo) {
        let sidecars = library::store::write_sidecars();
        let before = undo.ratings_before();
        self.in_background(
            move |db| mc::undo(db, &undo, sidecars),
            move |b, actions, r| match r {
                Ok(_) => {
                    b.after_metadata_change(&before, actions);
                    actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                }
                Err(e) => actions.push(Action::Status(crate::trf!("Nicht gespeichert: {e}", e = e))),
            },
        );
    }

    /// The library wrote metadata: the grid, the keyword list, METADATEN and the filmstrip follow.
    fn after_metadata_change(&mut self, rated: &[(i64, i64, i64)], actions: &mut Vec<Action>) {
        let mut values = Vec::new();
        for &(b, stars, label) in rated {
            // the grid's rows follow with the reload below; the filmstrip takes the values at once
            if let Some(&i) = self.index.get(&b) {
                values.push((b, stars as u8, self.rows[i].flag, label as u8));
            }
        }
        if !values.is_empty() {
            actions.push(Action::Rated(values));
        }
        self.text_generation += 1;
        self.file_meta.forget_all();
        self.reload();
        self.reload_keywords();
    }

    /// "Feld kopieren" of a row of METADATEN. Returns the line for the status.
    pub(super) fn copy_field(&mut self, image: i64, id: library::meta_fields::FieldId) -> String {
        self.copy_scope(image, &Scope::field(id))
    }

    /// Copy without the dialog; a photo that has nothing of it leaves the clipboard as it is.
    fn copy_scope(&mut self, image: i64, scope: &Scope) -> String {
        match self.capture_metadata(image, scope) {
            Ok(clip) if clip.is_empty() => crate::trf!("Nicht kopiert: {e}", e = crate::lock_reason::source_empty()),
            Ok(clip) => {
                self.meta_copy.clip = Some(clip);
                crate::trf!("Kopiert: {a}", a = self.meta_copy.clip_summary().unwrap_or_default())
            }
            Err(e) => crate::trf!("Nicht kopiert: {e}", e = e),
        }
    }

    /// Per frame (`after`): the request of the ⋮ menu, the test hook, the dialog.
    pub(super) fn metadata_copy_frame(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let scope = match REQUEST.swap(0, Ordering::Relaxed) {
            1 => Some(Scope::keywords(KeywordMode::Add)),
            2 => Some(Scope::keywords(KeywordMode::Replace)),
            _ => None,
        };
        if let Some((image, scope)) = self.active.zip(scope) {
            actions.push(Action::Status(self.copy_scope(image, &scope)));
        }
        self.metadata_copy_test(ctx, actions);
        self.metadata_copy_dialog(ctx);
    }

    fn metadata_copy_dialog(&mut self, ctx: &egui::Context) {
        // the file of a viewed photo answered: its values join
        if let Some(image) = self.meta_copy.dialog.as_ref().filter(|o| o.waiting).map(|o| o.draft.source().source) {
            if self.viewed_file_read(image) {
                let all = self.capture_metadata(image, &Scope::everything());
                if let Some(open) = self.meta_copy.dialog.as_mut() {
                    open.waiting = false;
                    if let Ok(all) = all {
                        open.draft.set_source(all);
                    }
                }
            }
        }
        let Some(open) = self.meta_copy.dialog.as_mut() else { return };
        let total = open.draft.total();
        let title = crate::trf!("Metadaten kopieren · {a}", a = crate::dialog::count(total, crate::tr("Wert"), crate::tr("Werte")));
        let press = std::mem::take(&mut self.meta_copy.test.press);
        let template = open.use_for == UseFor::Template;
        let title = if template { crate::trf!("Neue Vorlage aus dem Foto · {a}", a = crate::dialog::count(total, crate::tr("Wert"), crate::tr("Werte"))) } else { title };
        let (answer, save_as) = crate::dialog::show_extra(
            ctx,
            "metadaten-kopieren",
            &title,
            WIDTH,
            |ui| crate::dialog::options(ui, |ui| groups(ui, open)),
            crate::dialog::Buttons::confirm(if template { crate::tr("Weiter") } else { crate::tr("Kopieren") }, total > 0),
            (!template && total > 0).then(|| crate::tr("Als Vorlage sichern …")),
        );
        if save_as || std::mem::take(&mut self.meta_copy.test.save_as) {
            if let Some(Open { draft, use_for: UseFor::Paste(selected), .. }) = self.meta_copy.dialog.take() {
                let clip = draft.clip();
                self.open_metadata_templates(Some(clip.source), selected);
                self.add_metadata_template(ctx, &clip);
            }
            return;
        }
        let answer = match press {
            Some(true) if total > 0 => crate::dialog::Answer::Primary,
            Some(false) => crate::dialog::Answer::Cancel,
            _ => answer,
        };
        match answer {
            crate::dialog::Answer::Open => {}
            crate::dialog::Answer::Cancel => self.meta_copy.dialog = None,
            crate::dialog::Answer::Primary => {
                let Some(open) = self.meta_copy.dialog.take() else { return };
                if template {
                    self.add_metadata_template(ctx, &open.draft.clip());
                    return;
                }
                open.draft.choice().save();
                self.meta_copy.clip = Some(open.draft.clip());
            }
        }
    }
}

impl crate::App {
    /// The photo metadata is copied from: the active photo of the grid, in Develop the open one.
    fn metadata_source(&self) -> Option<i64> {
        if self.in_grid() {
            self.lib.active
        } else {
            self.current.as_ref().map(|c| self.entries[c.index].image)
        }
    }

    /// ⌥⌘C, menu bar, INFO header.
    pub(crate) fn copy_metadata_command(&mut self) {
        let Some(image) = self.metadata_source() else { return };
        let selected = self.metadata_targets();
        if let Some(t) = self.lib.copy_metadata(image, selected) {
            self.status = t;
        }
    }

    /// ⌥⌘V, menu bar, INFO header: onto the selection (grid: the selected photos; Develop: the open photo and the
    /// filmstrip selection), as "Einstellungen einfügen".
    pub(crate) fn paste_metadata_command(&mut self) {
        if self.in_grid() && self.lib.meta_copy.has_clip() && self.lib.series_ask_scope(crate::library_ui::ScopeKind::PasteMetadata) {
            return;
        }
        let targets = self.metadata_targets();
        if let Some(t) = self.lib.paste_metadata(targets) {
            self.status = t;
        }
    }

    /// The icon buttons in the header of INFO, laid out right to left like those of BEARBEITEN (`edit_footer.rs`):
    /// templates, paste, then copy.
    pub(crate) fn metadata_head_buttons(&mut self, ui: &mut egui::Ui) {
        let source = self.metadata_source();
        let can_copy = source.is_some();
        let has_clip = self.lib.meta_copy.has_clip();
        ui.spacing_mut().item_spacing.x = 0.0;
        self.metadata_template_button(ui);
        let e = lr::ghost_icon_button(ui, lr::Icon::Clipboard, lr::ICON_BUTTON, 15.0, false, has_clip);
        let tip = match self.lib.meta_copy.clip_summary() {
            Some(what) => format!("{} · {what}", lr::with_shortcut("Metadaten einfügen", "paste_metadata")),
            None => format!("{} – {}", lr::with_shortcut("Metadaten einfügen", "paste_metadata"), crate::tr("erst Metadaten kopieren")),
        };
        lr::hover_tip(ui, &e, &tip);
        let k = lr::ghost_icon_button(ui, lr::Icon::Copy, lr::ICON_BUTTON, 15.0, false, can_copy);
        lr::hover_tip(ui, &k, &lr::with_shortcut("Metadaten kopieren …", "copy_metadata"));
        if e.clicked() && has_clip {
            self.paste_metadata_command();
        }
        if k.clicked() && can_copy {
            self.copy_metadata_command();
        }
    }
}

// ───────────────────────────────────────────── test hook

/// `GRAINEO_METADATA_COPY="open@3;unfold=texts@4;part=rights@5;field=city@5;keyword=1@5;copy@6;selectall@7;paste@8;undo@12"`
/// (own data folder only): opens the dialog for the active photo, folds a group open or shut, ticks a group, a field
/// (keys of `Part`/`Item`) or the n-th keyword (from 0), presses "Kopieren" (`cancel@s`: "Abbrechen"), selects every
/// photo shown, pastes and presses ⌘Z; `copyfield=city@s` is "Feld kopieren" of the active photo. Templates: `templates@s`
/// opens their window for the selection (`menu@s`: the button's menu), `saveas@s` presses "Als Vorlage sichern …",
/// `template=<name>@s` chooses one, `apply@s` presses the gold button, `close@s` "Schließen", `use=<name>@s` puts a
/// template onto the selection as the menu does, `importtemplate=<name>@s` chooses it in the import window. Each step once at
/// its second – the same ways as the menu and the keys. What the copy holds goes to the log.
#[derive(Default)]
pub(super) struct TestDone {
    /// steps of the plan done, by position
    done: BTreeSet<usize>,
    /// a press for the open dialog: `true` "Kopieren", `false` "Abbrechen"
    press: Option<bool>,
    /// "Als Vorlage sichern …" of the open dialog
    save_as: bool,
    /// the window of the templates: `true` its gold button, `false` "Schließen"
    template_press: Option<bool>,
    /// open the menu of the templates in INFO
    menu: Option<()>,
}

/// (step, its argument, second)
fn test_plan() -> Vec<(String, String, f64)> {
    if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return Vec::new();
    }
    let Ok(spec) = engine::env::var("GRAINEO_METADATA_COPY") else { return Vec::new() };
    spec.split(';')
        .filter_map(|step| {
            let (what, at) = step.split_once('@')?;
            let (what, arg) = what.split_once('=').unwrap_or((what, ""));
            Some((what.trim().to_string(), arg.trim().to_string(), at.trim().parse().ok()?))
        })
        .collect()
}

impl LibraryView {
    fn metadata_copy_test(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let plan = test_plan();
        if plan.is_empty() {
            return;
        }
        let now = ctx.input(|i| i.time);
        for (n, (what, arg, at)) in plan.into_iter().enumerate() {
            if now < at || !self.meta_copy.test.done.insert(n) {
                continue;
            }
            let status = match what.as_str() {
                "open" => self.active.and_then(|a| self.copy_metadata(a, self.target())),
                "copy" | "cancel" => {
                    self.meta_copy.test.press = Some(what == "copy");
                    None
                }
                "selectall" => {
                    self.select_all();
                    None
                }
                "paste" => self.paste_metadata(self.target()),
                "undo" => {
                    self.manage_undo();
                    None
                }
                "copyfield" => self.active.zip(library::meta_fields::by_key(&arg)).map(|(a, id)| self.copy_field(a, id)),
                "saveas" => {
                    self.meta_copy.test.save_as = true;
                    None
                }
                "templates" => {
                    self.open_metadata_templates(self.active, self.target());
                    None
                }
                "menu" => {
                    self.meta_copy.test.menu = Some(());
                    None
                }
                "apply" | "close" => {
                    self.meta_copy.test.template_press = Some(what == "apply");
                    None
                }
                "template" => {
                    if let Some(w) = self.meta_copy.templates.as_mut() {
                        w.choose_named(&arg);
                    }
                    None
                }
                "use" | "importtemplate" => metadata_templates::all().iter().find(|t| t.name == arg).and_then(|t| {
                    if what == "use" {
                        return self.apply_metadata_template(&t.id, self.target());
                    }
                    self.import_choose_metadata(&t.id);
                    None
                }),
                _ => {
                    if let Some(open) = self.meta_copy.dialog.as_mut() {
                        test_tick(open, &what, &arg);
                    }
                    None
                }
            };
            let held = self.meta_copy.clip.as_ref().map(|c| (&c.texts, &c.keyword_paths, c.stars, c.label));
            eprintln!("metadata-copy test: {what} {arg} -> {} clip {held:?}", status.as_deref().unwrap_or("ok"));
            if let Some(t) = status {
                actions.push(Action::Status(t));
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}

fn test_tick(open: &mut Open, what: &str, arg: &str) {
    match (what, Part::from_key(arg), Item::from_key(arg)) {
        ("unfold", Some(p), _) => {
            if !open.unfolded.remove(&p) {
                open.unfolded.insert(p);
            }
        }
        ("part", Some(p), _) => open.draft.toggle_part(p),
        ("field", _, Some(i)) => open.draft.toggle(i),
        ("keyword", ..) => {
            if let Some(k) = arg.parse().ok().and_then(|n: usize| open.draft.source().keyword_paths.get(n).cloned()) {
                open.draft.toggle_keyword(&k);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use library::meta_fields::FieldId;

    fn open() -> Open {
        let source = Clip {
            source: 1,
            texts: vec![(FieldId::Title, "Libelle".into()), (FieldId::City, "Rom".into())],
            keyword_paths: vec!["Tiere|Libelle".into(), "Teich".into()],
            stars: Some(4),
            ..Clip::default()
        };
        Open { draft: Draft::new(source, Choice::of(Part::ALL, KeywordMode::Add)), unfolded: BTreeSet::new(), waiting: false, use_for: UseFor::Paste(Vec::new()) }
    }

    /// Height of the list and the texts drawn, after `clicks` (points of the list).
    fn draw(open: &mut Open, clicks: &[egui::Pos2]) -> (f32, Vec<String>) {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 800.0));
        let (mut h, mut texts) = (0.0, Vec::new());
        let mut frames: Vec<Vec<egui::Event>> = vec![Vec::new(), Vec::new()];
        for &pos in clicks {
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            frames.extend([vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)], vec![egui::Event::PointerGone]]);
        }
        frames.push(Vec::new());
        for (i, events) in frames.into_iter().enumerate() {
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(i as f64 * 0.5), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                ui.set_max_width(540.0);
                h = ui.scope(|ui| groups(ui, open)).response.rect.height();
            });
            texts.clear();
            for c in &out.shapes {
                if let egui::Shape::Text(t) = &c.shape {
                    texts.push(t.galley.text().to_string());
                }
            }
        }
        (h, texts)
    }

    /// Unfolding shows fields and values without changing the height; an empty field takes no click, a filled one does.
    #[test]
    fn groups_unfold_in_place_and_empty_fields_are_locked() {
        let mut o = open();
        let (folded, texts) = draw(&mut o, &[]);
        assert!(!texts.contains(&"Libelle".to_string()), "{texts:?}");
        // the caret of "Titel und Beschreibung", the second row
        // the n-th row: two groups, then the fields of the second
        let y = |n: f32| n.min(2.0) * (GROUP_H + 2.0) + (n - 2.0).max(0.0) * (lr::TICK_ROW_H + 2.0) + lr::TICK_ROW_H / 2.0;
        let (unfolded, texts) = draw(&mut o, &[egui::pos2(8.0, y(1.0))]);
        assert_eq!(o.unfolded, [Part::Texts].into_iter().collect());
        assert_eq!(folded, unfolded);
        assert!(texts.contains(&"Libelle".to_string()), "{texts:?}");
        // its rows: title (value), headline (empty)
        draw(&mut o, &[egui::pos2(120.0, y(3.0))]);
        assert_eq!(o.draft.tick(Part::Texts), Tick::On, "the empty headline is locked");
        draw(&mut o, &[egui::pos2(120.0, y(2.0))]);
        assert!(!o.draft.choice().has(Item::Text(FieldId::Title)));
        assert_eq!(o.draft.tick(Part::Texts), Tick::Some);
        // the tick of the group: whole again
        draw(&mut o, &[egui::pos2(60.0, y(1.0))]);
        assert_eq!(o.draft.tick(Part::Texts), Tick::On);
    }
}
