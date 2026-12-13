//! "Transfer automatically" (auto sync) in Develop: while the switch is on and several photos are selected, every
//! finished change on the open photo goes to all selected photos at once.
//!
//! - Only what changed travels: the difference of the step (`before → after`) as absolute values
//!   ([`crate::multi_apply::patch_of`]); everything else of the other photos stays as it is.
//! - The same rules as "Transfer settings" / "Paste settings": the change is first passed through
//!   [`crate::paste::merge`] with [`groups`] (crop & rotation and local corrections stay on the open photo; what no
//!   group carries, such as retouching spots, never travels).
//! - A step is taken when the history records one (`App::track_history`: mouse released, gesture ended), never for
//!   intermediate values. All photos change in one command: one ⌘Z takes it back on all of them.
//! - The switch is remembered (`settings.json`, [`KEY`]) but acts only in Develop with several selected photos; while
//!   on, a band under the histogram says so (`auto_sync_band`).

use develop::Settings;
use eframe::egui;

use crate::multi_apply::{apply_patch, patch_of, Target};
use crate::settings_group::{plan, Change};
use crate::{lr, App};

/// Settings key (`settings.json`).
const KEY: &str = "autoSync";
/// Shortcut id (shortcuts.rs) of the switch.
pub const SHORTCUT: &str = "auto_sync";

/// Is the switch on (remembered across sessions)?
pub fn enabled() -> bool {
    library::settings::value(KEY).as_bool() == Some(true)
}

pub fn set_enabled(on: bool) {
    library::settings::set(KEY, serde_json::json!(on));
}

pub fn toggle() {
    set_enabled(!enabled());
}

/// The groups that travel: those of "Transfer settings" by default, without local corrections (masks belong to one
/// photo); crop & rotation are already off by default.
pub fn groups() -> crate::paste::Groups {
    let mut g = crate::paste::Groups::default();
    for (i, (name, _)) in crate::paste::GROUPS.iter().enumerate() {
        if matches!(*name, "Lokale Korrekturen" | "Freistellen & Drehen") {
            g.0[i] = false;
        }
    }
    g
}

/// The part of the step `before → after` that goes to the other photos: the changed values only, as a patch of
/// absolute values. `None`: nothing of this step travels (e.g. only the crop changed).
pub fn synced_patch(before: &Settings, after: &Settings) -> Option<serde_json::Value> {
    let carried = crate::paste::merge(before, after, &groups());
    let p = patch_of(before, &carried);
    (!p.is_null() && p.as_object().is_none_or(|m| !m.is_empty())).then_some(p)
}

/// The commands of one synced step: the open photo `before → after` and every other photo with the patch laid on.
pub fn changes(active: (i64, Option<String>), before: &Settings, after: &Settings, others: &[(i64, Option<String>, Settings)], patch: &serde_json::Value) -> Vec<Change> {
    let mut v = vec![Change { image: active.0, copy: active.1, before: before.clone(), after: after.clone() }];
    v.extend(plan(others, |s| apply_patch(s, patch)));
    v
}

/// Test hook (own data folder only): `GRAINEO_AUTO_SYNC_TEST="on@3;select@4;ev=0.5@6;wb=0.3@9;undo@12"` – seconds
/// after start: switch on, select all photos of the filmstrip, change exposure / temperature fine adjustment (−1 … +1) of the open photo (one
/// finished step each, as a released slider), press ⌘Z. Lines `auto-sync test: …` on stderr.
fn test_spec() -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_AUTO_SYNC_TEST").ok())
}

impl App {
    /// Is auto sync acting right now: switch on, Develop (not the grid), several photos selected?
    pub(crate) fn auto_sync_active(&self) -> bool {
        enabled() && !self.in_grid() && self.current.is_some() && self.selection_count() > 1
    }

    /// Called by `track_history` when the open photo `index` finished a step `before → after`. Transfers it to the
    /// other selected photos as one command (one ⌘Z for all). `false`: nothing transferred, record the step as usual.
    pub(crate) fn auto_sync_step(&mut self, index: usize, before: &Settings, after: &Settings) -> bool {
        if !self.auto_sync_active() {
            return false;
        }
        let Some(patch) = synced_patch(before, after) else { return false };
        let (targets, unreachable) = self.without_unreachable(self.multi_targets(index));
        if targets.is_empty() {
            return false;
        }
        let name = self.entries[index].name.clone();
        let cmd = crate::history::Command::new(crate::history::Hint::sync(&name, None));
        let active = (self.entries[index].image, self.entries[index].copy.clone());
        if targets.len() + 1 > crate::multi_edit::RIGHT_AWAY_MAX {
            // many photos: the background writer of "Apply to the selection", block by block, one command
            let mut list = vec![Target { image: active.0, copy: active.1, path: self.entries[index].path.clone(), set: Some(after.clone()), patch: None }];
            let p = std::sync::Arc::new(patch);
            list.extend(targets.iter().map(|&i| Target { image: self.entries[i].image, copy: self.entries[i].copy.clone(), path: self.entries[i].path.clone(), set: None, patch: Some(p.clone()) }));
            self.multi_submit(Vec::new(), list, true, Some((cmd, false)));
            self.multi_quiet_last();
        } else {
            for &i in &targets {
                self.ensure_entry(i);
            }
            let others: Vec<(i64, Option<String>, Settings)> = targets.iter().map(|&i| (self.entries[i].image, self.entries[i].copy.clone(), self.entries[i].settings.clone())).collect();
            let list = changes(active, before, after, &others, &patch);
            self.apply_changes(&list, true, &cmd);
            self.turn_undo.record_settings(list, cmd);
        }
        self.lib.rating_not_recent();
        self.status = if unreachable > 0 {
            crate::trf!("Auf {n} Fotos übertragen; {a} übersprungen: Original nicht erreichbar", n = targets.len() + 1, a = unreachable)
        } else {
            crate::trf!("Auf {n} Fotos übertragen (⌘Z nimmt es zurück)", n = targets.len() + 1)
        };
        crate::log(&format!("auto-sync: step of {name} to {} photos", targets.len()));
        true
    }

    /// Header button of the Edit tray (only with several selected photos in Develop): switches auto sync.
    pub(crate) fn auto_sync_head_button(&mut self, ui: &mut egui::Ui) {
        if self.in_grid() || self.selection_count() < 2 {
            return;
        }
        let on = enabled();
        let b = lr::ghost_icon_button(ui, lr::Icon::Stack, lr::ICON_BUTTON, 15.0, on, true);
        let n = self.selection_count();
        let tip = if on { crate::trf!("Automatisch übertragen: an – jede Änderung gilt für alle {n} ausgewählten Fotos", n = n) } else { crate::trf!("Automatisch auf {n} übertragen", n = n) };
        lr::hover_tip(ui, &b, &lr::with_shortcut(&tip, SHORTCUT));
        if b.clicked() {
            toggle();
        }
    }

    /// The band under the histogram while auto sync acts: clearly visible, with its switch.
    pub(crate) fn auto_sync_band(&mut self, ui: &mut egui::Ui) {
        if !self.auto_sync_active() {
            return;
        }
        let n = self.selection_count();
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 26.0), egui::Sense::hover());
        ui.add_space(4.0);
        ui.painter().rect(rect, 2.0, lr::gray(0x21), egui::Stroke::new(1.0, lr::ACCENT()), egui::StrokeKind::Inside);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(8.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let mut on = true;
        let label = child.add(egui::Label::new(egui::RichText::new(crate::trf!("Auf {n} übertragen", n = n)).small().color(lr::TEXT())).truncate());
        lr::hover_tip(&child, &label, crate::tr("Jede Änderung am offenen Foto gilt auch für die übrigen ausgewählten Fotos (nur die geänderten Werte; Freistellen, Masken und Retusche nicht). ⌘Z nimmt sie auf allen zurück."));
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if lr::switch(ui, &mut on) {
                set_enabled(on);
            }
        });
    }

    /// See [`test_spec`]; every frame in Develop.
    pub(crate) fn auto_sync_test_hook(&mut self, ctx: &egui::Context) {
        use std::sync::Mutex;
        static DONE: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let Some(spec) = test_spec() else { return };
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        let now = ctx.input(|i| i.time);
        for part in spec.split(';') {
            let Some((what, at)) = part.rsplit_once('@') else { continue };
            let Ok(at) = at.parse::<f64>() else { continue };
            if now < at || DONE.lock().unwrap().iter().any(|d| d == part) || self.current.is_none() || self.loading.is_some() {
                continue;
            }
            DONE.lock().unwrap().push(part.to_string());
            let cur = self.current.as_ref().map(|c| c.index).unwrap_or(0);
            match what.split_once('=') {
                None if what == "on" => set_enabled(true),
                None if what == "off" => set_enabled(false),
                None if what == "select" => self.entries.iter_mut().for_each(|e| e.selected = true),
                None if what == "undo" => self.undo_latest(),
                Some(("ev", v)) => {
                    if let Ok(v) = v.parse::<f64>() {
                        self.entries[cur].settings.exposure = v;
                    }
                }
                Some(("wb", v)) => {
                    if let Ok(v) = v.parse::<f64>() {
                        self.entries[cur].settings.wb_temp = v as f32;
                    }
                }
                _ => {}
            }
            let vals: Vec<String> = self.entries.iter().map(|e| format!("{}:ev={:.2},t={:.2}", e.name, e.settings.exposure, e.settings.wb_temp)).collect();
            eprintln!("auto-sync test: {part} -> {}", vals.join(" "));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_values_travel() {
        let before = Settings::default();
        let after = Settings { exposure: 0.5, ..before.clone() };
        let p = synced_patch(&before, &after).expect("exposure travels");
        // another photo with its own contrast keeps it, gets the exposure as an absolute value
        let other = Settings { exposure: -1.0, contrast: 20.0, ..Settings::default() };
        let r = apply_patch(&other, &p);
        assert_eq!(r.exposure, 0.5);
        assert_eq!(r.contrast, 20.0);
        assert_eq!(p.as_object().map(|m| m.len()), Some(1), "{p}");
    }

    #[test]
    fn crop_and_masks_stay() {
        let before = Settings::default();
        let mut after = before.clone();
        after.crop = [0.4, 0.4, 0.5, 0.5];
        after.crop_angle = 3.0;
        assert!(synced_patch(&before, &after).is_none(), "crop alone does not travel");
        after.exposure = 1.0;
        let p = synced_patch(&before, &after).unwrap();
        let r = apply_patch(&Settings::default(), &p);
        assert_eq!(r.crop, Settings::default().crop);
        assert_eq!(r.crop_angle, 0.0);
        assert_eq!(r.exposure, 1.0);
    }

    #[test]
    fn one_command_for_all_photos_and_back() {
        let before = Settings::default();
        let after = Settings { exposure: 0.7, ..before.clone() };
        let p = synced_patch(&before, &after).unwrap();
        let others = vec![(2, None, Settings { contrast: 10.0, ..Settings::default() }), (3, Some("Kopie 1".into()), Settings { exposure: 0.7, ..Settings::default() })];
        let list = changes((1, None), &before, &after, &others, &p);
        // the photo already at the value gives no change; the others one each
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].after.exposure, 0.7);
        assert_eq!(list[1].after.contrast, 10.0);
        // undo puts back exactly the state before, per photo
        assert_eq!(list[1].before.contrast, 10.0);
        assert_eq!(list[1].before.exposure, 0.0);
    }
}
