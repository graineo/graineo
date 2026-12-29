//! The fach VERLAUF (left rail, global like the look): the memory of the work in four cards.
//!
//! - **SCHNAPPSCHÜSSE**: the named states of the open photo (`snapshots_card.rs`, `snapshots.rs`); they last when the history
//!   is summarised or deleted.
//! - **ÄNDERUNGEN**: the steps of the open photo (`history_panel.rs`, `history.rs`), with the Lightroom steps below.
//! - **IMPORTE**: the inserted memory cards with what is new on them ("SIGMA · 38 neu", a click opens the import window
//!   with the card, `import_watch.rs`) and the last imports (a click shows their photos, `import_runs_ui.rs`). The symbol
//!   in the head opens the import window.
//! - **EXPORTE**: the line "1 geändert · 1 offen" for the photos of the view (`export_changed.rs`), the last exports
//!   (`export_history_ui.rs`). The symbol in the head opens the export window; the menu ⋮ re-exports what changed and
//!   exports the selection with a template without the window ("Mit Vorlage exportieren ▸").
//!
//! What runs is not here but in the fach Aktivität (one place for "läuft"); this fach is the memory. Like every fach of
//! the left rail it is a column of cards with the quiet fill below the last one and one scroll bar at the outer edge.

use eframe::egui;

use crate::sections::Section;
use crate::{lr, App};

/// What the fach keeps between frames: which lists are longer than the usual six rows ("Alle zeigen").
#[derive(Default)]
pub(crate) struct State {
    /// the start state of ÄNDERUNGEN (the test hook)
    pub(crate) edits_start: Option<bool>,
    all_imports: bool,
    all_exports: bool,
}

/// The template chosen in the menu "Mit Vorlage exportieren ▸" (the menu is drawn by a plain function, the answer is
/// taken by the fach in the same frame).
static QUICK_EXPORT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Test aid (only with `GRAINEO_DATA_DIR`): `GRAINEO_HISTORY_TEST="open=edits,imports,exports;all=imports,exports"` opens
/// the named cards (others start closed) and lists all rows of the named ones, for screenshots.
fn test_hook(what: &str) -> Option<Vec<String>> {
    let v = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_HISTORY_TEST").ok())?;
    let part = v.split(';').find_map(|p| p.trim().strip_prefix(what)?.strip_prefix('='))?;
    Some(part.split(',').map(|s| s.trim().to_string()).collect())
}

impl App {
    /// The fach: three cards in one column.
    pub(crate) fn history_tray(&mut self, ui: &mut egui::Ui, side: crate::panel_zones::Side) {
        let host = crate::sections::host::TrayHost::new(ui).id_salt(("history-tray", side == crate::panel_zones::Side::Left)).no_sticky().home(side, 0.0);
        host.show(ui, |ui| {
            self.history_cards(ui);
            ((), false)
        });
    }

    fn history_cards(&mut self, ui: &mut egui::Ui) {
        let open = test_hook("open");
        let start = |name: &str| open.as_ref().map(|o| o.iter().any(|n| n == name));
        if let Some(all) = test_hook("all") {
            self.history_tray.all_imports |= all.iter().any(|n| n == "imports");
            self.history_tray.all_exports |= all.iter().any(|n| n == "exports");
        }
        // the photos of the area have no steps in Print: no photo is open there, the card says so
        if !self.print_room.open {
            self.snapshots_card(ui, start("snapshots"));
            self.history_section_card(ui, start("edits"));
        }
        if library::db::CATALOG {
            self.history_imports_card(ui, start("imports"));
        }
        self.history_exports_card(ui, start("exports"));
        // "Mit Vorlage exportieren": the template chosen in the menu of EXPORTE
        if let Some(name) = QUICK_EXPORT.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.export_with_template(ui.ctx(), &name);
        }
    }

    fn history_section_card(&mut self, ui: &mut egui::Ui, start: Option<bool>) {
        self.history_tray.edits_start = start;
        if self.in_grid() {
            // the steps are those of the open photo: the grid has none open, and a click would change the active photo
            // while a selection is shown; the card stays (fixed place) and says so quietly
            let mut section = Section::local("history-edits", "Änderungen").card();
            if let Some(open) = start { section = section.default_open(open); }
            section.show(ui, |ui| {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(crate::tr("Nur bei geöffnetem Foto")).small().color(lr::TEXT_DIM()));
                ui.add_space(4.0);
            });
            return;
        }
        self.history_section(ui, true);
    }

    fn history_imports_card(&mut self, ui: &mut egui::Ui, start: Option<bool>) {
        let locked = library::backup_view::active().is_some();
        let all = self.history_tray.all_imports;
        let tip = if locked { crate::tr("Gesperrt, solange du eine Sicherung ansiehst – erst zurück zur Bibliothek").to_string() } else { lr::with_shortcut("Importieren …", "import") };
        let mut section = Section::local("history-imports", "Importe").card().action_icon(lr::Icon::TrayArrowDown, tip).menu_entries(if all { &["Weniger zeigen"] } else { &["Alle zeigen"] });
        if let Some(open) = start {
            section = section.default_open(open);
        }
        let lib = &mut self.lib;
        let response = section.show(ui, |ui| lib.imports_body(ui, all));
        if response.plus.is_some_and(|p| p.clicked) && !locked {
            let ctx = ui.ctx().clone();
            self.lib.open_import(&ctx);
        }
        if response.menu_entry == Some(0) {
            self.history_tray.all_imports = !all;
        }
    }

    fn history_exports_card(&mut self, ui: &mut egui::Ui, start: Option<bool>) {
        let any_photo = self.lib.has_rows() || !self.entries.is_empty();
        let all = self.history_tray.all_exports;
        let tip = if any_photo { lr::with_shortcut("Exportieren …", "export") } else { crate::tr("Noch keine Fotos zum Exportieren").to_string() };
        let mut section = Section::local("history-exports", "Exporte")
            .card()
            .action_icon(lr::Icon::Export, tip)
            .menu_entries(if all { &["Nur Geänderte erneut exportieren", "Weniger zeigen"] } else { &["Nur Geänderte erneut exportieren", "Alle zeigen"] })
            .menu_block(quick_export_menu);
        if let Some(open) = start {
            section = section.default_open(open);
        }
        let shown = if all { crate::export_history_ui::ALL_SHOWN } else { crate::export_history_ui::SHOWN };
        let response = section.show(ui, |ui| {
            // the photos of the view: the answer of "seit Export geändert" is about those (as the export window's "Alle")
            if self.in_grid() {
                self.sync_source(false);
            }
            let (items, _) = self.export_scope_items(1);
            self.export_changed_ui(ui, &items);
            self.export_history_ui(ui, shown);
        });
        if response.plus.is_some_and(|p| p.clicked) && any_photo {
            self.open_export();
        }
        match response.menu_entry {
            Some(0) => {
                let changed = self.export_marks.changed.clone();
                if !changed.is_empty() && !self.show_export {
                    let ctx = ui.ctx().clone();
                    self.export_changed_again(&ctx, changed);
                }
            }
            Some(1) => self.history_tray.all_exports = !all,
            _ => {}
        }
    }

    /// "Mit Vorlage exportieren ▸": the template applies and the selected photos (the open photo) go to the export
    /// queue without the window.
    fn export_with_template(&mut self, ctx: &egui::Context, name: &str) {
        let Some((_, template)) = crate::export_templates::load_all(&library::data_dir()).into_iter().find(|(_, t)| t.name == name) else { return };
        if self.in_grid() {
            self.sync_source(false);
        }
        let (items, _) = self.export_scope_items(0);
        if items.is_empty() {
            self.status = crate::tr("Keine Fotos gewählt").to_string();
            return;
        }
        self.export_choose_template(&template);
        self.export_requested(ctx, items);
    }
}

/// The menu block of EXPORTE: the submenu with the templates (a plain function, the choice goes through
/// [`QUICK_EXPORT`]).
fn quick_export_menu(ui: &mut egui::Ui) {
    let templates = crate::export_templates::load_all(&library::data_dir());
    ui.add_enabled_ui(!templates.is_empty(), |ui| {
        ui.menu_button(crate::tr("Mit Vorlage exportieren"), |ui| {
            for (_, t) in &templates {
                if ui.button(&t.name).clicked() {
                    *QUICK_EXPORT.lock().unwrap_or_else(|e| e.into_inner()) = Some(t.name.clone());
                    ui.close();
                }
            }
        });
    });
    ui.separator();
}
