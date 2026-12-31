//! Metadata templates (`library::metadata_template`) in the app: the one list everything shows ([`all`]), its files
//! kept in step with it ([`store`]), and the menus that offer the templates: the tag button in the header of INFO and
//! the row "Vorlage" of the import window. The window to edit them is [`window`] (`metadata_templates_ui.rs`).
//!
//! Applying goes through `LibraryView::write_metadata`, the way of "Metadaten einfügen": background writer, running
//! activity, one ⌘Z. An import carries the template as it is at the start (`card_import::Options::metadata`).

use super::*;
use library::metadata_template::{self as mt, Template};
use std::sync::Mutex;

#[path = "metadata_templates_ui.rs"]
pub(super) mod window;

/// The templates in the order of the list, read once; every change goes through [`store`].
static ALL: Mutex<Option<Arc<Vec<Template>>>> = Mutex::new(None);
/// "Verwalten …" of the import window: the template chosen there (the window opens in the view's next frame).
static FOR_IMPORT: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn all() -> Arc<Vec<Template>> {
    ALL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| Arc::new(mt::load_all(&library::data_dir()))).clone()
}

pub(crate) fn by_id(id: &str) -> Option<Template> {
    all().iter().find(|t| t.id == id).cloned()
}

/// Make `new` the list: changed and new templates are saved, those gone go to the Trash. What was done until an error
/// counts; the list then says what the folder holds.
fn store(new: &[Template]) -> Result<(), String> {
    let dir = library::data_dir();
    let old = all();
    let run = || -> Result<(), String> {
        for t in new.iter().filter(|t| !old.contains(t)) {
            mt::save(&dir, t).map_err(|e| crate::trf!("Vorlage nicht gesichert: {e}", e = e))?;
        }
        for t in old.iter().filter(|t| !new.iter().any(|n| n.id == t.id)) {
            crate::system::trash::delete(&mt::path_of(&dir, &t.id)).map_err(|e| crate::trf!("Vorlage nicht entfernt: {e}", e = e))?;
        }
        Ok(())
    };
    let done = run();
    let list = if done.is_ok() {
        let mut list = new.to_vec();
        mt::sort(&mut list);
        list
    } else {
        mt::load_all(&dir)
    };
    *ALL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(list));
    done
}

/// The folders in the order of the list.
fn folders(list: &[Template]) -> Vec<String> {
    let mut v: Vec<String> = list.iter().map(|t| t.folder.clone()).filter(|f| !f.is_empty()).collect();
    v.sort_by_cached_key(|f| (f.to_lowercase(), f.clone()));
    v.dedup();
    v
}

/// What a template writes, short ("Stichwörter (ergänzen), Urheber …").
fn summary(v: &mt::Values) -> String {
    clip_words(&v.clip()).join(", ")
}

/// The templates as entries of a list menu, those of a folder under its name; `chosen`: a choice with this one marked
/// (`None`: a menu of commands). Returns the one clicked.
fn entries(ui: &mut egui::Ui, filter: &lr::ListFilter, list: &[Template], chosen: Option<&str>) -> Option<String> {
    let mut picked = None;
    let mut folder = "";
    for t in list.iter().filter(|t| filter.shows(&t.name) || filter.shows(&t.folder)) {
        if t.folder != folder {
            folder = &t.folder;
            // a fixed height: `ui.horizontal` is lower while a popup is measured than when it is shown, which cuts off the
            // last row
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
            let x = rect.left() + ui.spacing().button_padding.x;
            let g = lr::elided(ui.painter(), folder, egui::FontId::monospace(lr::SMALL_SIZE), lr::TEXT_DIM(), rect.right() - x);
            ui.painter().galley(egui::pos2(x, rect.bottom() - g.size().y - 2.0), g, lr::TEXT_DIM());
        }
        let name = egui::RichText::new(&t.name);
        // in a menu they look like its other entries, in a choice like its other values
        let name = if chosen.is_none() { name.color(lr::TEXT_STRONG()) } else { name };
        let r = ui.add(egui::Button::selectable(chosen == Some(t.id.as_str()), name).truncate());
        lr::hover_tip(ui, &r, &summary(&t.values));
        if r.clicked() || filter.take_enter() {
            picked = Some(t.id.clone());
            ui.close();
        }
    }
    picked
}

/// The row "Vorlage" of METADATEN in the import window. `true`: another one was chosen.
pub(crate) fn import_choice(ui: &mut egui::Ui, id: &mut String, width: f32) -> bool {
    let list = all();
    let current = list.iter().find(|t| t.id == *id);
    let text = match current {
        Some(t) => egui::RichText::new(&t.name),
        None if id.is_empty() => egui::RichText::new(crate::tr("Keine")),
        None => egui::RichText::new(crate::trf!("„{a}“ fehlt", a = id)).color(lr::STATE_WARN()),
    };
    let mut picked = None;
    let r = lr::combo("import-metadata-template").selected_text(text).width(width).height(f32::INFINITY).truncate().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        lr::list_menu(ui, "import-metadata-template", list.len(), |ui, filter| {
            if ui.selectable_label(id.is_empty(), crate::tr("Keine")).clicked() {
                picked = Some(String::new());
                ui.close();
            }
            picked = picked.take().or_else(|| entries(ui, filter, &list, Some(id)));
            ui.separator();
            if ui.selectable_label(false, crate::tr("Vorlagen verwalten …")).clicked() {
                *FOR_IMPORT.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.clone());
                ui.close();
            }
        });
    });
    if let Some(t) = current {
        lr::hover_tip(ui, &r.response, &summary(&t.values));
    }
    match picked {
        Some(p) if p != *id => {
            *id = p;
            true
        }
        _ => false,
    }
}

impl LibraryView {
    /// Put template `id` onto `targets`; the line for the status when nothing happens.
    pub(crate) fn apply_metadata_template(&mut self, id: &str, targets: Vec<i64>) -> Option<String> {
        let t = by_id(id)?;
        if targets.is_empty() {
            return Some(crate::tr("Keine Fotos ausgewählt.").to_string());
        }
        if t.values.is_empty() {
            return Some(crate::tr("Kein Feld angehakt").to_string());
        }
        let photos = crate::dialog::count(targets.len(), crate::tr("Foto"), crate::tr("Fotos"));
        let label = crate::trf!("Vorlage „{a}“ auf {b} angewendet", a = t.name, b = photos);
        self.write_metadata(t.values.clip(), targets, label)
    }
}

impl crate::App {
    pub(super) fn metadata_targets(&self) -> Vec<i64> {
        self.selection().into_iter().filter_map(|i| self.entries.get(i).map(|e| e.image)).collect()
    }

    /// "Metadaten-Vorlagen …" of the menu bar and of INFO.
    pub(crate) fn metadata_templates_command(&mut self) {
        let (source, targets) = (self.metadata_source(), self.metadata_targets());
        self.lib.open_metadata_templates(source, targets);
    }

    /// The tag button in the header of INFO: a click on a template puts it onto the selection.
    pub(super) fn metadata_template_button(&mut self, ui: &mut egui::Ui) {
        let button = lr::ghost_icon_button(ui, lr::Icon::Tag, lr::ICON_BUTTON, 15.0, false, true);
        lr::hover_tip(ui, &button, crate::tr("Metadaten-Vorlagen"));
        if self.lib.meta_copy.test.menu.take().is_some() {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&button));
        }
        let (mut picked, mut new, mut manage) = (None, false, false);
        let source = self.metadata_source();
        egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_END).show(|ui| {
            let list = all();
            if !list.is_empty() {
                lr::locked(ui, self.metadata_targets().is_empty().then(|| crate::tr("Keine Fotos ausgewählt.")), |ui| {
                    ui.set_max_width(320.0);
                    picked = lr::list_menu(ui, "metadata-templates", list.len(), |ui, filter| entries(ui, filter, &list, None));
                });
                ui.separator();
            }
            new = lr::menu_item_why(ui, crate::tr("Neue Vorlage aus dem Foto …"), "", source.is_some(), crate::tr("Kein Foto aktiv"));
            manage = lr::menu_item(ui, crate::tr("Vorlagen verwalten …"), "", true);
        });
        if let Some(id) = picked {
            let targets = self.metadata_targets();
            if let Some(t) = self.lib.apply_metadata_template(&id, targets) {
                self.status = t;
            }
        }
        if new || manage {
            self.metadata_templates_command();
        }
        if let Some(image) = source.filter(|_| new) {
            if let Some(t) = self.lib.metadata_for_template(image) {
                self.status = t;
            }
        }
    }
}

#[cfg(test)]
#[path = "metadata_templates_test.rs"]
mod tests;
