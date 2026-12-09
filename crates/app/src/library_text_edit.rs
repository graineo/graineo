//! Editing the descriptive texts of METADATEN in place (title, description, creator, copyright;
//! `library::text_fields`): a click on the value turns the row into a text field, ↩ or leaving it takes the text,
//! Esc drops it. Several photos selected: the input applies to all of them (one ⌘Z); a field whose values differ shows
//! "‹verschieden›", and an empty input leaves it unchanged. Library photos are written on the background writer;
//! photos of a viewed folder only with the switch "Bewertungen als XMP" of the open folder (then into the XMP next to
//! the photo), never into the originals.

use super::*;
use library::meta_fields::FieldId;

/// The row being edited.
pub(super) struct TextEdit {
    field: FieldId,
    image: i64,
    text: String,
    /// the selected photos differ in this field
    mixed: bool,
    focused: bool,
}

/// Why a field of a viewed folder's photo cannot be edited.
pub(super) const TEXT_REFUSED: &str = "Zum Bearbeiten zur Bibliothek hinzufügen oder im Menü ⋯ des offenen Ordners „Bewertungen als XMP“ einschalten";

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
        let locked = z.folder == VIEW_FOLDER && !view_folder_sidecars();
        let tip = if locked {
            crate::tr(TEXT_REFUSED).to_string()
        } else if from_file {
            crate::tr("Aus der Datei gelesen; eine Änderung gilt in graineo und im Export").to_string()
        } else {
            crate::tr("Bearbeiten").to_string()
        };
        let r = lr::kv_row_tip(ui, label, value, !locked, &tip);
        if locked {
            lr::hover_tip(ui, &r, &tip);
        }
        if from_file {
            // a quiet mark at the right end of the row
            let g = ui.painter().layout_no_wrap(crate::tr("Datei").to_string(), egui::FontId::proportional(lr::SMALL_SIZE), lr::TEXT_DIM());
            let right = ui.max_rect().right();
            if r.rect.right() + 8.0 + g.size().x <= right {
                ui.painter().galley(egui::pos2(right - g.size().x, r.rect.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
            }
        }
        if r.clicked() && !locked {
            let start = if mixed || value == crate::info_fields::EMPTY { String::new() } else { value.to_string() };
            self.text_edit = Some(TextEdit { field: id, image: z.image, text: start, mixed, focused: false });
        }
    }

    fn text_editor(&mut self, ui: &mut egui::Ui, label: &'static str, actions: &mut Vec<Action>) {
        let Some(e) = self.text_edit.as_mut() else { return };
        let mut done: Option<bool> = None;
        ui.horizontal(|ui| {
            lr::field_label(ui, label);
            let hint = if e.mixed { crate::tr("‹verschieden›") } else { "" };
            let multi = library::text_fields::owner(e.field) == FieldId::Description;
            let w = ui.available_width();
            let id = egui::Id::unique(("info-text-edit", library::meta_fields::def(e.field).key));
            let edit = if multi {
                egui::TextEdit::multiline(&mut e.text).id(id).desired_rows(1).desired_width(w).hint_text(hint)
            } else {
                egui::TextEdit::singleline(&mut e.text).id(id).desired_width(w).hint_text(hint)
            };
            let r = lr::text_field(ui, edit);
            if !e.focused {
                r.request_focus();
                // the whole value selected: typing replaces it, an arrow key keeps it
                let mut st = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
                let end = egui::text::CCursor::new(e.text.chars().count());
                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
                st.store(ui.ctx(), id);
                e.focused = true;
            }
            let (enter, esc, shift) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.modifiers.shift));
            if esc {
                done = Some(false);
            } else if enter && !(multi && shift) {
                done = Some(true);
            } else if r.lost_focus() {
                done = Some(true);
            }
        });
        if let Some(take) = done {
            let e = self.text_edit.take().expect("edited row");
            if take {
                let text = e.text.trim_end_matches('\n').to_string();
                self.commit_text(e.field, text, e.mixed, actions);
            }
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
                if view_folder_sidecars() {
                    let path = self.path_of(z);
                    viewed.push(library::sidecar::path(&path, &z.format, library::sync::raw_beside(&path, &z.format)));
                }
            } else if z.image > 0 {
                library_images.push(z.image);
            }
        }
        let value = (!text.is_empty()).then_some(text);
        let name = crate::tr(library::meta_fields::def(id).label).to_string();
        let n = library_images.len() + viewed.len();
        if n == 0 {
            actions.push(Action::Status(crate::tr(TEXT_REFUSED).to_string()));
            return;
        }
        let label = if n == 1 { crate::trf!("{f} gesetzt", f = name) } else { crate::trf!("{f} für {n} Fotos gesetzt", f = name, n = n) };
        let images = library_images;
        let xmp = library::text_fields::xmp_name(id);
        let (cache, ctx) = (self.file_meta.clone(), self.quick_ctx.clone());
        // library and sidecars of viewed photos on the background writer; the values before come back for ⌘Z
        let work = move |db: Option<&library::db::Db>| -> Result<(Vec<(i64, Option<String>)>, Vec<(std::path::PathBuf, Option<String>)>), String> {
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
        let finished = move |b: &mut LibraryView, actions: &mut Vec<Action>, r: Result<(Vec<(i64, Option<String>)>, Vec<(std::path::PathBuf, Option<String>)>), String>| match r {
            Ok((before, viewed)) => {
                b.text_generation += 1;
                b.manage.push(library_manage::Undo::Texts { label: label.clone(), field: id, before, viewed });
                b.last_was_rating = false;
                actions.push(Action::Status(crate::trf!("{a} – ⌘Z macht es rückgängig", a = label)));
            }
            Err(e) => actions.push(Action::Status(crate::trf!("Nicht gespeichert: {e}", e = e))),
        };
        self.in_background(move |db| work(Some(db)), finished);
    }
}
