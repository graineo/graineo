//! Choice between viewing a folder and adding it in place.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use eframe::egui;

fn normalize(value: Option<&str>) -> &'static str {
    match value {
        Some("view") => "view",
        Some("add") => "add",
        _ => "ask",
    }
}

pub(crate) fn preference() -> String {
    normalize(library::settings::value("openFolderAsk").as_str()).to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn preference_values() {
        for (input, expected) in [(None, "ask"), (Some("ask"), "ask"), (Some("view"), "view"), (Some("add"), "add"), (Some("unknown"), "ask")] {
            assert_eq!(super::normalize(input), expected);
        }
    }
}

/// Inner width of the dialog (pt).
const WIDTH: f32 = 540.0;

#[derive(Clone, Copy)]
pub(crate) enum Action { View, Add, Cancel }

pub(crate) struct Choice {
    dir: PathBuf,
    remember: bool,
    count: Arc<Mutex<Option<(usize, bool)>>>,
}

impl Choice {
    pub(crate) fn new(dir: PathBuf, ctx: &egui::Context) -> Self {
        let count = Arc::new(Mutex::new(None));
        let (out, path, ctx) = (count.clone(), dir.clone(), ctx.clone());
        crate::ui_threads::spawn(engine::threads::Lane::Back, move || {
            let listing = crate::view_folder::list(&path, true);
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((listing.names.len(), listing.truncated || listing.folders_capped));
            ctx.request_repaint();
        });
        Self { dir, remember: false, count }
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Option<(PathBuf, Action)> {
        let name = self.dir.file_name().map_or_else(|| self.dir.display().to_string(), |s| s.to_string_lossy().into_owned());
        let count = *self.count.lock().unwrap_or_else(|e| e.into_inner());
        let title = count.map_or(name.clone(), |(n, capped)| format!("{} · {}{}", name, if capped { "≥ " } else { "" }, crate::trf!("{n} Fotos", n = n)));
        // wide enough for all three buttons in one row ("Zur Bibliothek hinzufügen" left, Abbrechen and Ansehen right) and
        // one short sentence that is true for both ways: viewing and adding only read, removing a folder never deletes photos
        let (answer, add) = crate::dialog::show_extra(ctx, "folder-open-choice", &title, WIDTH, |ui| {
            crate::dialog::text(ui, crate::tr("Die Fotos bleiben an ihrem Ort, nichts wird verändert oder gelöscht."));
            ui.add_space(4.0);
            crate::lr::checkbox(ui, &mut self.remember, crate::tr("Nicht mehr fragen"));
        }, crate::dialog::Buttons::confirm(crate::tr("Ansehen"), true), Some(crate::tr("Zur Bibliothek hinzufügen")));
        let test = if engine::env::var_os("GRAINEO_DATA_DIR").is_some() { engine::env::var("GRAINEO_FOLDER_OPEN_CHOICE").ok() } else { None };
        let action = if add || test.as_deref() == Some("add") { Action::Add } else if answer == crate::dialog::Answer::Primary || test.as_deref() == Some("view") { Action::View } else if answer == crate::dialog::Answer::Cancel || test.as_deref() == Some("cancel") { Action::Cancel } else { return None };
        if self.remember {
            match action {
                Action::View => library::settings::set("openFolderAsk", serde_json::json!("view")),
                Action::Add => library::settings::set("openFolderAsk", serde_json::json!("add")),
                Action::Cancel => {}
            }
        }
        Some((self.dir.clone(), action))
    }
}
