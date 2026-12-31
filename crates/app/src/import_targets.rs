//! Target overview of the import window (row ORDNER, `import_window/list.rs`): the number of new folders and "Je
//! Kamera …" (popup with one row per camera: where its photos go and how many); the notices are the window's
//! (`import_window/hints.rs`).
//! Never single files or days before the import: those are in the result's details. The overview is computed by
//! `library::import_overview` in the background (low priority, stopped when the choice changes) from what the scan
//! read anyway (capture date and camera of each photo).

use super::*;
use library::import_overview::{self as ov, Overview};
use std::sync::atomic::AtomicBool;

/// The overview of the window's current choice.
#[derive(Default)]
pub(super) struct Targets {
    /// key of the choice the last job was started for
    key: u64,
    /// (key, overview) of the last finished job
    done: Arc<Mutex<Option<(u64, Overview)>>>,
    stop: Arc<AtomicBool>,
}

/// Key of what the overview depends on: the chosen photos, target, pattern, camera names.
fn key_of(imp: &Import) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for ci in imp.chosen() {
        ci.hash(&mut h);
    }
    imp.cand.len().hash(&mut h);
    imp.target.hash(&mut h);
    imp.by_date.hash(&mut h);
    imp.folder_pattern.trim().hash(&mut h);
    imp.camera_names.to_json().to_string().hash(&mut h);
    h.finish()
}

/// Start a new overview when the choice changed (copy and move only); call once per frame.
pub(super) fn refresh(imp: &mut Import, ctx: &egui::Context) {
    if imp.mode == Mode::InPlace || imp.scanning || imp.order.is_some() {
        return;
    }
    let Some(target) = imp.target.clone() else { return };
    let key = key_of(imp);
    if key == imp.targets.key {
        return;
    }
    imp.targets.key = key;
    imp.targets.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let stop = Arc::new(AtomicBool::new(false));
    imp.targets.stop = stop.clone();
    let files: Vec<Candidate> = imp.chosen_files().into_iter().filter(|k| !k.duplicate).collect();
    let (by_date, pattern, cameras, done, ctx) = (imp.by_date, imp.folder_pattern.trim().to_string(), imp.camera_names.clone(), imp.targets.done.clone(), ctx.clone());
    sysdirs::thread::Builder::new()
        .name("import-overview".into())
        .spawn(move || {
            library::preview::low_priority_thread();
            let at = library::import_steps::Placement { target: &target, by_date, pattern: &pattern, backup: None, camera: None, cameras: &cameras, naming: None };
            if let Some(o) = ov::overview(&files, &at, &|p| p.is_dir(), &stop) {
                *done.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, o));
                ctx.request_repaint();
            }
        })
        .ok();
}

/// The overview of the current choice, `None` while it is computed.
pub(super) fn current(imp: &Import) -> Option<Overview> {
    let g = imp.targets.done.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref().filter(|(k, _)| *k == imp.targets.key).map(|(_, o)| o.clone())
}

/// Test aid (only with `GRAINEO_DATA_DIR`): `GRAINEO_IMPORT_POPUP=hints|folders|template|template-save` keeps that
/// popup of the import window open (screenshots without moving the mouse).
pub(super) fn test_popup(what: &str) -> Option<egui::SetOpenCommand> {
    let v = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_IMPORT_POPUP").ok())?;
    v.split(',').any(|w| w.trim() == what).then_some(egui::SetOpenCommand::Bool(true))
}

/// "Je Kamera …": one row per camera (two levels: camera, then where and how many), never days or files.
pub(super) fn tree(ui: &mut egui::Ui, o: &Overview) {
    ui.set_min_width(300.0);
    let photos = |n: usize| dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"));
    for c in &o.cameras {
        let label = if c.label == library::camera_names::UNKNOWN { crate::tr("Unbekannte Kamera").to_string() } else { c.label.clone() };
        ui.label(egui::RichText::new(format!("{label} · {}", photos(c.photos))).color(lr::TEXT()));
        let to = match (c.folder.is_empty(), c.folders) {
            (true, n) => dialog::count(n, crate::tr("Ordner"), crate::tr("Ordner")),
            (false, 1) => format!("{}/", c.folder),
            (false, n) => format!("{}/… ({})", c.folder, dialog::count(n, crate::tr("Ordner"), crate::tr("Ordner"))),
        };
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.add(egui::Label::new(egui::RichText::new(format!("→ {to}")).small().monospace().color(lr::TEXT_DIM())).truncate());
        });
    }
}
