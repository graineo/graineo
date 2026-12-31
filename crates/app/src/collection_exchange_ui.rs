//! A collection as a file and the places kept for photos that left the library (`library::collection_exchange`,
//! `library::collection_keep`): "Sammlung exportieren …" and "Fehlende Plätze verwerfen" in the menu of a collection,
//! "Sammlung importieren …" in the "+" menu of SAMMLUNGEN. The file dialogs never block (`crate::file_dialog`); reading
//! and writing run on the library's writer thread.

use super::library_manage::Undo;
use super::{Action, Dialog, LibraryView, Source};
use crate::lr;

const EXPORT: &str = "collection-export";
const IMPORT: &str = "collection-import";
/// A collection file of 100 000 photos has about 25 MB; nothing larger is read.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The collection whose file is being asked for (the save dialog is open).
#[derive(Default)]
pub(super) struct State {
    export: Option<(i64, String)>,
}

/// What the row of a collection shows as its count: the photos, and the places kept for photos that left the library.
pub(super) fn count_text(count: usize, missing: usize) -> String {
    if missing == 0 {
        return super::thousands(count);
    }
    crate::trf!("{a} · {b} fehlen", a = super::thousands(count), b = super::thousands(missing))
}

impl LibraryView {
    /// The entries of a plain collection's menu.
    pub(super) fn collection_exchange_menu(&mut self, ui: &mut egui::Ui, c: &library::db::Collection) {
        if c.kind != 0 || c.apple {
            return;
        }
        if lr::menu_item(ui, crate::tr("Sammlung exportieren …"), "", true) {
            let file = format!("{}.graineo-collection.json", c.name.replace(['/', ':', '\\'], "-"));
            self.collection_exchange.export = Some((c.id, c.name.clone()));
            crate::file_dialog::save(ui.ctx(), EXPORT, move |d| d.set_title(crate::tr("Sammlung exportieren")).set_file_name(file).add_filter(crate::tr("graineo-Sammlung"), &[library::collection_exchange::EXTENSION]));
        }
        if c.missing > 0 && lr::menu_item(ui, crate::tr("Fehlende Plätze verwerfen"), "", true) {
            let id = c.id;
            self.collection_job(crate::trf!("Fehlende Plätze in „{a}“ verworfen", a = c.name), false, move |db| library::collection_keep::discard(db, id));
        }
    }

    /// "Sammlung importieren …".
    pub(super) fn import_collection(&mut self, ctx: &egui::Context) {
        crate::file_dialog::file(ctx, IMPORT, |d| d.set_title(crate::tr("Sammlung importieren")).add_filter(crate::tr("graineo-Sammlung"), &[library::collection_exchange::EXTENSION]));
    }

    /// Pick up the answers of the file dialogs (every frame).
    pub(super) fn collection_exchange_dialogs(&mut self) {
        if let Some(path) = crate::file_dialog::fetch_one(EXPORT) {
            if let Some((id, name)) = self.collection_exchange.export.take() {
                self.export_collection_to(id, name, path);
            }
        }
        if let Some(path) = crate::file_dialog::fetch_one(IMPORT) {
            self.import_collection_from(path);
        }
    }

    pub(super) fn export_collection_to(&mut self, id: i64, name: String, path: std::path::PathBuf) {
        self.in_background(
            move |db| {
                let text = library::collection_exchange::export(db, id)?;
                sysdirs::vfs::write(&path, text).map_err(|e| e.to_string())
            },
            move |b, actions, r| match r {
                Ok(()) => actions.push(Action::Status(crate::trf!("„{a}“ exportiert", a = name))),
                Err(e) => b.dialog = Some(Dialog::Error(crate::tr(&e).to_string())),
            },
        );
    }

    pub(super) fn import_collection_from(&mut self, path: std::path::PathBuf) {
        self.in_background(
            move |db| {
                let text = sysdirs::vfs::read_to_string_limited(&path, MAX_BYTES).map_err(|_| library::collection_exchange::NOT_A_COLLECTION.to_string())?;
                library::collection_exchange::import(db, &text)
            },
            move |b, actions: &mut Vec<Action>, r| match r {
                Ok(r) => {
                    b.after_collections_changed();
                    b.set_source(Source::Collection(r.collection));
                    let label = crate::trf!("„{a}“ importiert", a = r.name);
                    if r.open > 0 {
                        actions.push(Action::Status(format!("{label} · {}", crate::trf!("{b} fehlen", b = super::thousands(r.open)))));
                    }
                    b.manage.push(Undo::Snap { label, snap: r.undo, keywords: false, smart: false });
                    b.ops += 1;
                }
                Err(e) => b.dialog = Some(Dialog::Error(crate::tr(&e).to_string())),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_count_names_missing_places_only_when_there_are_any() {
        assert_eq!(super::count_text(1234, 0), super::super::thousands(1234));
        assert!(super::count_text(12, 3).contains('3'));
    }
}
