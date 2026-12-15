//! Browser version: where edits of a viewed folder are kept, and the backup of them (menu of the folder row in
//! "Ordner ansehen", `view_folder_tree.rs`).
//!
//! Developments, ratings and virtual copies of photos in a chosen folder live in their XMP sidecars, which the browser
//! keeps in its own storage (`browser.rs`, `io-worker.js`). A browser may clear that storage (site data deleted, low
//! disk space, private window): the backup is one ZIP of those sidecars to download, and restoring it puts them back.
//! Drawn only in the browser build ([`crate::browser::ACTIVE`]).

use eframe::egui;

use crate::lr;

/// The menu lines: where it is kept, "Sicherung herunterladen", "Sicherung wiederherstellen …". `in_folder`: the
/// switch "XMP neben die Fotos schreiben" is on.
pub fn items(ui: &mut egui::Ui, folder: &str, in_folder: bool) {
    let where_kept = if in_folder { crate::tr("Gespeichert im Browser und als XMP im Ordner") } else { crate::tr("Nur in diesem Browser gespeichert") };
    let r = ui.add(egui::Label::new(egui::RichText::new(where_kept).color(lr::TEXT_DIM())).selectable(false));
    lr::hover_tip(ui, &r, crate::tr("Bearbeitungen, Bewertungen und virtuelle Kopien bleiben in diesem Browser erhalten. Der Browser kann seinen Speicher löschen (Websitedaten löschen, wenig Platz, privates Fenster): „Sicherung herunterladen“ sichert sie als ZIP"));
    // whether the browser promised to keep its storage (asked at the first edit, `browser::ask_persistence`)
    if let Some(kept) = crate::browser::persistent() {
        let (text, tip) = if kept {
            (crate::tr("Dauerhaft gespeichert"), crate::tr("Der Browser hat zugesagt, diesen Speicher nicht von selbst zu löschen (Websitedaten löschen löscht ihn trotzdem)"))
        } else {
            (crate::tr("Nicht dauerhaft: Browser kann löschen"), crate::tr("Der Browser hat dauerhaftes Speichern nicht zugesagt und kann den Speicher bei Platzmangel löschen: Sicherung herunterladen"))
        };
        let r = ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT_DIM())).selectable(false));
        lr::hover_tip(ui, &r, tip);
    }
    if lr::menu_item(ui, crate::tr("Sicherung herunterladen (ZIP)"), "", true) {
        crate::browser::download_sidecars(folder);
    }
    if lr::menu_item(ui, crate::tr("Sicherung wiederherstellen …"), "", true) {
        crate::browser::restore_backup(folder);
    }
}
