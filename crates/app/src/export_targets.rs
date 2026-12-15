//! Where an export goes next: the folders exported to lately and the favourites, as one small choice next to the
//! folder ("Letzte Ziele"). Recent folders come from the history of exports (distinct, newest first, only finished
//! exports); favourites are the user's own list (`exportFavoriteDirs` in the settings), toggled with the star. A
//! click sets the folder like "Ändern …" does and turns off "Neben dem Original".

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::export_history::Outcome;
use crate::{lr, App};

/// Recent folders offered.
const RECENT: usize = 5;
const FAVORITES_KEY: &str = "exportFavoriteDirs";

/// The favourite folders, in the order they were added.
pub(crate) fn favorites() -> Vec<PathBuf> {
    library::settings::value(FAVORITES_KEY).as_array().map(|a| a.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).map(PathBuf::from).collect()).unwrap_or_default()
}

fn set_favorites(list: &[PathBuf]) {
    library::settings::set(FAVORITES_KEY, serde_json::Value::Array(list.iter().map(|p| serde_json::Value::String(p.to_string_lossy().into_owned())).collect()));
}

/// Add `dir` to the favourites or take it out; returns whether it is one afterwards.
pub(crate) fn toggle_favorite(dir: &Path) -> bool {
    let mut list = favorites();
    let was = list.iter().any(|d| d == dir);
    if was {
        list.retain(|d| d != dir);
    } else {
        list.push(dir.to_path_buf());
    }
    set_favorites(&list);
    !was
}

/// A folder as its last name ("Web"), the whole path in the tooltip.
fn name_of(d: &Path) -> String {
    d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| sysdirs::display_path(d))
}

impl App {
    /// Folders exported to lately: newest first, without duplicates and without favourites, "next to the original" and
    /// failed or cancelled exports left out.
    pub(crate) fn export_recent_dirs(&mut self, limit: usize) -> Vec<PathBuf> {
        let favs = favorites();
        let mut seen: Vec<PathBuf> = Vec::new();
        for e in self.export_history.entries() {
            if matches!(e.outcome, Outcome::Failed | Outcome::Cancelled) || e.dir == Path::new(std::path::MAIN_SEPARATOR_STR) {
                continue;
            }
            if !seen.contains(&e.dir) && !favs.contains(&e.dir) {
                seen.push(e.dir.clone());
            }
            if seen.len() >= limit {
                break;
            }
        }
        seen
    }

    /// Row "Letzte Ziele": the choice of favourites and recent folders with the star for the folder in use. Draws
    /// nothing while there is nothing to choose (no favourite, no recent folder, no folder to make a favourite).
    pub(crate) fn export_destination_picker(&mut self, ui: &mut egui::Ui, id: &str, tray: bool) {
        if crate::browser::ACTIVE {
            return;
        }
        let favs = favorites();
        let recent = self.export_recent_dirs(RECENT);
        let current = self.export_dir.clone().filter(|_| !self.export_naming.beside);
        if favs.is_empty() && recent.is_empty() && current.is_none() {
            return;
        }
        let mut pick = None;
        let mut toggle = None;
        // the fach (`tray`) names the field and shows the folder in use; the window keeps its row as it was
        let shown = match &current {
            Some(d) if tray => name_of(d),
            None if tray && self.export_naming.beside => crate::tr("Neben dem Original").to_string(),
            _ => crate::tr("Letzte Ziele").to_string(),
        };
        if tray {
            lr::field_caption(ui, "Ziel");
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let star = current.is_some();
            let width = ui.available_width() - if star { 30.0 } else { 0.0 };
            lr::combo(id.to_string()).selected_text(shown).width(width.max(60.0)).show_ui(ui, |ui| {
                if !favs.is_empty() {
                    ui.label(egui::RichText::new(crate::tr("Favoriten")).small().color(lr::TEXT_DIM()));
                }
                for d in &favs {
                    let r = ui.selectable_label(current.as_ref() == Some(d), format!("★ {}", name_of(d)));
                    lr::hover_tip(ui, &r, &sysdirs::display_path(d));
                    if r.clicked() {
                        pick = Some(d.clone());
                    }
                }
                if !recent.is_empty() {
                    ui.label(egui::RichText::new(crate::tr("Zuletzt")).small().color(lr::TEXT_DIM()));
                }
                for d in &recent {
                    let r = ui.selectable_label(current.as_ref() == Some(d), name_of(d));
                    lr::hover_tip(ui, &r, &sysdirs::display_path(d));
                    if r.clicked() {
                        pick = Some(d.clone());
                    }
                }
            });
            if let Some(d) = &current {
                let on = favs.contains(d);
                let tip = if on { crate::tr("Aus den Favoriten nehmen") } else { crate::tr("Ordner als Favorit merken") };
                if lr::icon_button_hint(ui, lr::Icon::Star, on, tip) {
                    toggle = Some(d.clone());
                }
            }
        });
        if let Some(d) = toggle {
            toggle_favorite(&d);
        }
        if let Some(d) = pick {
            let before = self.export_naming.clone();
            self.export_naming.beside = false;
            self.export_naming_commit(&before);
            self.set_export_dir(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_toggle_and_keep_their_order() {
        let _lock = crate::ui_test::app_lock();
        let a = PathBuf::from("/Export/Web");
        let b = PathBuf::from("/Export/Druck");
        let before = favorites();
        set_favorites(&[]);
        assert!(toggle_favorite(&a));
        assert!(toggle_favorite(&b));
        assert_eq!(favorites(), vec![a.clone(), b.clone()]);
        assert!(!toggle_favorite(&a), "second time takes it out");
        assert_eq!(favorites(), vec![b]);
        assert_eq!(name_of(&a), "Web");
        set_favorites(&before);
    }
}
