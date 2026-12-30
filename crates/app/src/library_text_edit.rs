//! Editing the descriptive texts of METADATEN in place (title, description, creator, copyright;
//! `library::text_fields`): a click on the value turns the row into a text field, ↩ or leaving it takes the text,
//! Esc drops it. Texts of several lines (`FieldDef::multiline`, the description) show wrapped up to [`MAX_LINES`]
//! lines (longer ones scroll inside the value); while edited the field is at least [`EDIT_LINES`] lines high and grows
//! with the text up to [`MAX_LINES`], ↩ starts a new line, ⌘↩ or leaving the field takes the text. Several photos selected: the input applies to all of them (one ⌘Z); a field whose values differ shows
//! "‹verschieden›", and an empty input leaves it unchanged. Library photos are written on the background writer;
//! photos of a viewed folder always into the XMP next to the photo, never into the originals.

use super::*;
use library::meta_fields::FieldId;
use library::text_fields::Own;

/// The row being edited.
pub(super) struct TextEdit {
    field: FieldId,
    image: i64,
    text: String,
    /// the text the editor opened with: left as it was, nothing is written
    start: String,
    /// the selected photos differ in this field
    mixed: bool,
    focused: bool,
}

/// Most lines a text of several lines shows (shown and edited); more scroll inside the field.
const MAX_LINES: usize = 8;
/// Height of the editor of a text of several lines, in lines.
const EDIT_LINES: usize = 4;

/// A field holding a text of several lines.
fn multiline(id: FieldId) -> bool {
    library::meta_fields::def(library::text_fields::owner(id)).multiline
}


impl LibraryView {
    /// Test hook `GRAINEO_INFO_FIELDS="…;edit=creator:Name@4;undo=8"` (own data folder): sets a field of the selected
    /// photos as ↩ in its row does, and ⌘Z later, once each.
    pub(super) fn text_test_hook(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(t) = crate::info_fields::test_hook() else { return };
        let t = &t;
        let now = ctx.input(|i| i.time);
        if let Some((id, text, at)) = t.edit.clone() {
            if now >= at && !self.text_test_done.0 {
                self.text_test_done.0 = true;
                crate::log(&format!("info-fields test: edit {} = {text}", library::meta_fields::def(id).key));
                self.commit_text(id, text, false, actions);
            }
        }
        if let Some(at) = t.undo {
            if now >= at && !self.text_test_done.1 {
                self.text_test_done.1 = true;
                crate::log("info-fields test: undo");
                self.manage_undo();
            }
        }
        let pending = t.edit.is_some() && !self.text_test_done.0 || t.undo.is_some() && !self.text_test_done.1;
        if pending {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// An editable row of METADATEN (`label` as shown, `value` as shown, "—" when empty).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn text_row(&mut self, ui: &mut egui::Ui, z: &Row, label: &'static str, value: &str, id: FieldId, mixed: bool, from_file: bool, actions: &mut Vec<Action>) {
        let editing = self.text_edit.as_ref().is_some_and(|e| e.field == id && e.image == z.image);
        if editing {
            self.text_editor(ui, label, actions);
            return;
        }
        let tip = if from_file {
            crate::tr("Aus der Datei gelesen; eine Änderung gilt in graineo und im Export").to_string()
        } else {
            crate::tr("Bearbeiten").to_string()
        };
        let empty = !mixed && value == crate::info_fields::EMPTY;
        let mut copy = false;
        let mut menu = |ui: &mut egui::Ui| copy |= lr::menu_item_why(ui, crate::tr("Feld kopieren"), "", !empty, &crate::lock_reason::source_empty());
        let r = if multiline(id) && !mixed && !empty {
            lr::kv_row_lines(ui, label, value, MAX_LINES, &tip, Some(&mut menu))
        } else {
            lr::kv_row_menu(ui, label, value, true, &tip, Some(&mut menu))
        };
        if copy {
            actions.push(Action::Status(self.copy_field(z.image, id)));
        }
        if from_file {
            // a quiet mark at the right end of the row
            let g = ui.painter().layout_no_wrap(crate::tr("Datei").to_string(), egui::FontId::proportional(lr::SMALL_SIZE), lr::TEXT_DIM());
            let right = ui.max_rect().right();
            if r.rect.right() + 8.0 + g.size().x <= right {
                ui.painter().galley(egui::pos2(right - g.size().x, r.rect.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
            }
        }
        // test hook `GRAINEO_INFO_FIELDS="…;open=description"`: the editor opens once as after a click
        static OPENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let test_open = crate::info_fields::test_hook().and_then(|t| t.open).is_some_and(|f| f == id) && !OPENED.swap(true, std::sync::atomic::Ordering::Relaxed);
        if r.clicked() || test_open {
            let start = if mixed || value == crate::info_fields::EMPTY { String::new() } else { value.to_string() };
            self.text_edit = Some(TextEdit { field: id, image: z.image, text: start.clone(), start, mixed, focused: false });
        }
    }

    fn text_editor(&mut self, ui: &mut egui::Ui, label: &'static str, actions: &mut Vec<Action>) {
        let Some(e) = self.text_edit.as_mut() else { return };
        let mut done: Option<bool> = None;
        ui.horizontal(|ui| {
            lr::field_label(ui, label);
            let hint = if e.mixed { crate::tr("‹verschieden›") } else { "" };
            let multi = multiline(e.field);
            let w = ui.available_width();
            let id = egui::Id::unique(("info-text-edit", library::meta_fields::def(e.field).key));
            // ⌘↩ takes a text of several lines (↩ and ⇧↩ start a new line); taken before the field sees the key
            let command_enter = multi && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
            let r = if multi {
                let line_h = ui.painter().layout_no_wrap("Ag".to_owned(), egui::TextStyle::Body.resolve(ui.style()), lr::TEXT()).size().y;
                egui::ScrollArea::vertical()
                    .id_salt(("info-text-edit-scroll", library::meta_fields::def(e.field).key))
                    .max_height(line_h * MAX_LINES as f32 + 8.0)
                    .min_scrolled_height(line_h * MAX_LINES as f32 + 8.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| lr::text_field(ui, egui::TextEdit::multiline(&mut e.text).id(id).desired_rows(EDIT_LINES).desired_width(w - 12.0).hint_text(hint)))
                    .inner
            } else {
                lr::text_field(ui, egui::TextEdit::singleline(&mut e.text).id(id).desired_width(w).hint_text(hint))
            };
            if !e.focused {
                r.request_focus();
                lr::select_all(ui.ctx(), id, &e.text);
                e.focused = true;
            }
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if esc {
                done = Some(false);
            } else if command_enter || enter && !multi {
                done = Some(true);
            } else if r.lost_focus() {
                done = Some(true);
            }
        });
        if let Some(take) = done {
            let e = self.text_edit.take().expect("edited row");
            // an untouched field is no edit: a click into an empty one must not mark it as emptied, one into a value of
            // the file must not make it graineo's
            if take && e.text != e.start {
                let text = e.text.trim_end_matches('\n').to_string();
                self.commit_text(e.field, text, e.mixed, actions);
            }
        }
    }

    /// A field was written: one that says where a photo was taken changes the rows, so the place filters, their counts
    /// and a search by place follow.
    pub(super) fn follow_location(&mut self, id: FieldId) {
        if library::geo::is_location_field(id) {
            self.reload();
        }
    }

    /// Set `id` of every selected photo to `text` (one ⌘Z).
    pub(super) fn commit_text(&mut self, id: FieldId, text: String, mixed: bool, actions: &mut Vec<Action>) {
        let text = text.trim().to_string();
        if mixed && text.is_empty() {
            return;
        }
        let id = library::text_fields::owner(id);
        let mut library_images = Vec::new();
        let mut viewed = Vec::new();
        for b in self.target() {
            let Some(&i) = self.index.get(&b) else { continue };
            let z = &self.rows[i];
            if z.folder == VIEW_FOLDER {
                let path = self.path_of(z);
                viewed.push(library::sidecar::path(&path, &z.format, library::sync::raw_beside(&path, &z.format)));
            } else if z.image > 0 {
                library_images.push(z.image);
            }
        }
        let value = (!text.is_empty()).then_some(text);
        let name = crate::tr(library::meta_fields::def(id).label).to_string();
        let n = library_images.len() + viewed.len();
        if n == 0 {
            return;
        }
        let label = if n == 1 { crate::trf!("{f} gesetzt", f = name) } else { crate::trf!("{f} für {n} Fotos gesetzt", f = name, n = n) };
        let images = library_images;
        let xmp = library::text_fields::xmp_name(id);
        let (cache, ctx) = (self.file_meta.clone(), self.quick_ctx.clone());
        // library and sidecars of viewed photos on the background writer; the values before come back for ⌘Z
        let work = move |db: Option<&library::db::Db>| -> Result<(Vec<(i64, Own)>, Vec<(std::path::PathBuf, Own)>), String> {
            let before = match db {
                Some(db) if !images.is_empty() => {
                    let before = library::text_fields::set(&db.conn, &images, id, value.as_deref())?;
                    // the search finds the new text at once
                    let _ = library::search::update_images(db, &images);
                    before
                }
                _ => Vec::new(),
            };
            let before_viewed = library::text_fields::set_sidecars(&viewed, xmp, value.as_deref())?;
            cache.forget_all();
            if let Some(c) = ctx {
                c.request_repaint();
            }
            Ok((before, before_viewed))
        };
        let finished = move |b: &mut LibraryView, actions: &mut Vec<Action>, r: Result<(Vec<(i64, Own)>, Vec<(std::path::PathBuf, Own)>), String>| match r {
            Ok((before, viewed)) => {
                b.text_generation += 1;
                b.follow_location(id);
                b.manage.push(library_manage::Undo::Texts { label: label.clone(), field: id, before, viewed });
                b.last_was_rating = false;
                actions.push(Action::Status(label.to_string()));
            }
            Err(e) => actions.push(Action::Status(crate::trf!("Nicht gespeichert: {e}", e = e))),
        };
        self.in_background(move |db| work(Some(db)), finished);
    }
}
