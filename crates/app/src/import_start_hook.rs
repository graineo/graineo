//! Test aid for the import window (only with `GRAINEO_DATA_DIR`), formerly the hook of the import fach:
//! `GRAINEO_IMPORT_START="source=<path>;template=<name>;open=window;go=<s>"` (alias `GRAINEO_IMPORT_FACH`).
//! `source` and `template` fill the session the window will show, `open=window` shows it at once, `go=<s>` presses the
//! import symbol of the head QUELLE once, s seconds after the start (screenshots and click paths without a mouse).
//! Only folders with artificial or allowed copies, never real cards.

use super::*;

fn hook() -> Option<Vec<(String, String)>> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let v = engine::env::var("GRAINEO_IMPORT_START").or_else(|_| engine::env::var("GRAINEO_IMPORT_FACH")).ok()?;
    Some(v.split(';').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect())
}

impl LibraryView {
    /// Once per frame (before the window is drawn): prepare the session once, press the symbol when its time has come.
    pub(super) fn import_start_hook(&mut self, ctx: &egui::Context) {
        let Some(hook) = hook() else { return };
        let prepared = egui::Id::new("import-start-hook-prepared");
        if ctx.data(|d| d.get_temp::<bool>(prepared)).is_none() {
            ctx.data_mut(|d| d.insert_temp(prepared, true));
            let wants = |k: &str| hook.iter().any(|(key, _)| key == k);
            if wants("source") || wants("template") {
                if let Some(mut imp) = self.import_new(ctx, None, None) {
                    for (key, value) in &hook {
                        match key.as_str() {
                            "source" => {
                                // a source of the hook includes its whole folder tree (the window opens with every new photo chosen)
                                self.import_start_scan(&mut imp, PathBuf::from(value), ctx);
                                if let Some(tree) = imp.tree.as_mut() {
                                    tree.set(0, true);
                                }
                            }
                            "template" => template_ui::choose_named(&mut imp, value),
                            _ => {}
                        }
                    }
                    self.import.put(imp);
                }
            }
            if hook.iter().any(|(k, v)| k == "open" && v.split('|').any(|w| w.trim() == "window")) {
                self.import.show_window();
            }
        }
        if let Some(t) = hook.iter().find(|(k, _)| k == "go").and_then(|(_, v)| v.parse::<f64>().ok()) {
            let id = egui::Id::new("import-start-hook-go");
            if ctx.input(|i| i.time) > t && ctx.data(|d| d.get_temp::<bool>(id)).is_none() {
                ctx.data_mut(|d| d.insert_temp(id, true));
                self.open_import(ctx);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}
