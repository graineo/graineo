//! "Transfer automatically" (auto sync): while the switch is on and several photos are selected, every finished change
//! on the active photo goes to all selected photos at once. One part of editing several photos, the same in the grid
//! and in Develop: the band, the way of applying (relative or equal), what travels and the question before many photos
//! are those of [`crate::multi_edit`]; this module only replaces the button "Apply to n photos".
//!
//! - A step is taken when the history records one (`App::track_history`: mouse released, gesture ended), never for
//!   intermediate values. All photos change in one command: one ⌘Z takes it back on all of them.
//! - The switch is remembered (`settings.json`, [`KEY`]) for both views; its button stands in the header of Edit.

use develop::Settings;
use eframe::egui;

use crate::multi_apply::{Step, Target};
use crate::multi_edit::{carried, step, CONFIRM_FROM, RIGHT_AWAY_MAX};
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

/// The commands of one synced step: the open photo `before → after` and every other photo with the step applied.
pub fn changes(active: Change, others: &[(i64, Option<String>, Settings)], step: &Step) -> Vec<Change> {
    let mut v = vec![active];
    v.extend(plan(others, |s| step(s)));
    v
}

/// Test hook (own data folder only): `GRAINEO_AUTO_SYNC_TEST="on@3;select@4;ev=0.5@6;wb=0.3@9;undo@12"` – seconds
/// after start (grid or Develop; also `mode=equal|relative`, `apply`): switch on, select all photos of the filmstrip, change exposure / temperature fine adjustment (−1 … +1) of the open photo (one
/// finished step each, as a released slider), press ⌘Z. Lines `auto-sync test: …` on stderr.
fn test_spec() -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_AUTO_SYNC_TEST").ok())
}

impl App {
    /// Is auto sync acting right now: switch on, several photos being edited (grid or Develop)?
    pub(crate) fn auto_sync_active(&self) -> bool {
        enabled() && self.several_edited()
    }

    /// Called by `track_history` when the active photo `index` finished a step `before → after`. Transfers it to the
    /// other selected photos as one command (one ⌘Z for all). `false`: nothing transferred, record the step as usual
    /// (also while the question for many photos is open: its answer applies the change).
    pub(crate) fn auto_sync_step(&mut self, index: usize, before: &Settings, after: &Settings) -> bool {
        if !self.auto_sync_active() {
            return false;
        }
        let travels = carried(before, after);
        if travels == *before {
            return false;
        }
        let (targets, unreachable) = self.without_unreachable(self.multi_targets(index));
        if targets.is_empty() || targets.len() > CONFIRM_FROM && !self.auto_sync_confirmed(index) {
            return false;
        }
        let mode = self.multi.mode();
        let apply = step(before, &travels, mode);
        // changes made before the switch was turned on stay "not applied yet"
        let base = self.multi_base.take().map(|(image, b)| (image, if b == *before { after.clone() } else { step(before, after, mode)(&b) }));
        let name = self.entries[index].name.clone();
        let cmd = crate::history::Command::new(crate::history::Hint::sync(&name, Some(mode == crate::multi_edit::Mode::Relative)));
        let active = Change { image: self.entries[index].image, copy: self.entries[index].copy.clone(), before: before.clone(), after: after.clone() };
        if targets.len() + 1 > RIGHT_AWAY_MAX {
            // many photos: the background writer of "Apply to the selection", block by block. The active photo has its
            // new settings already (an older block must not overwrite a newer change), it only joins the command
            let list = targets.iter().map(|&i| Target { image: self.entries[i].image, copy: self.entries[i].copy.clone(), path: self.entries[i].path.clone(), set: None, patch: None, own: None }).collect();
            self.history_command(index, before, after, &cmd, false);
            self.multi_submit_with(vec![apply], list, cmd, active);
        } else {
            for &i in &targets {
                self.ensure_entry(i);
            }
            let others: Vec<(i64, Option<String>, Settings)> = targets.iter().map(|&i| (self.entries[i].image, self.entries[i].copy.clone(), self.entries[i].settings.clone())).collect();
            let list = changes(active, &others, &apply);
            self.apply_changes(&list, true, &cmd);
            self.turn_undo.record_settings(list, cmd);
        }
        self.multi_base = base;
        self.lib.rating_not_recent();
        if unreachable > 0 {
            self.status = crate::trf!("Auf {n} Fotos übertragen; {a} übersprungen: Original nicht erreichbar", n = targets.len() + 1, a = unreachable);
        }
        crate::log(&format!("auto-sync: step of {name} to {} photos", targets.len()));
        true
    }

    /// Header button of the Edit tray (only with several selected photos, grid and Develop): switches auto sync.
    pub(crate) fn auto_sync_head_button(&mut self, ui: &mut egui::Ui) {
        if !self.several_edited() {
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

    /// See [`test_spec`]; every frame.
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
                None if what == "select" && self.in_grid() => {
                    self.choose_tool(crate::workspace::ToolTab::Edit);
                    self.lib.select_all();
                }
                None if what == "select" => self.entries.iter_mut().for_each(|e| e.selected = true),
                None if what == "apply" => self.multi_apply_request(),
                Some(("mode", v)) => self.multi.set_mode(if v == "equal" { crate::multi_edit::Mode::Equal } else { crate::multi_edit::Mode::Relative }),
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
    use crate::multi_edit::Mode;

    #[test]
    fn only_changed_values_travel() {
        let before = Settings::default();
        let after = Settings { exposure: 0.5, ..before.clone() };
        // another photo keeps its own contrast; its exposure becomes equal or changes by the same amount
        let other = Settings { exposure: -1.0, contrast: 20.0, ..Settings::default() };
        for (mode, exposure) in [(Mode::Equal, 0.5), (Mode::Relative, -0.5)] {
            let r = step(&before, &carried(&before, &after), mode)(&other);
            assert_eq!((r.exposure, r.contrast), (exposure, 20.0), "{mode:?}");
        }
    }

    #[test]
    fn crop_masks_and_retouching_stay() {
        let before = Settings::default();
        let mut after = before.clone();
        after.crop = [0.4, 0.4, 0.5, 0.5];
        after.crop_angle = 3.0;
        after.local = Some(masks::Document { version: 4, layers: Vec::new() });
        after.spots = vec![develop::spots::Spot { clone: true, center: [0.5, 0.5], source: [0.6, 0.6], radius: 0.02, opacity: 1.0 }];
        after.red_eyes = vec![develop::spots::RedEye { center: [0.5, 0.4], size: [0.01, 0.01], angle: 0.0, density: 1.0, darken: 0.5 }];
        assert_eq!(carried(&before, &after), before, "nothing of this travels");
        after.exposure = 1.0;
        let r = step(&before, &carried(&before, &after), Mode::Relative)(&before);
        assert_eq!((r.crop, r.crop_angle, r.local.is_none(), r.exposure), (before.crop, 0.0, true, 1.0));
    }

    #[test]
    fn one_command_for_all_photos_and_back() {
        let before = Settings::default();
        let after = Settings { exposure: 0.7, ..before.clone() };
        let others = vec![(2, None, Settings { contrast: 10.0, ..Settings::default() }), (3, Some("Kopie 1".into()), Settings { exposure: 0.7, ..Settings::default() })];
        let active = Change { image: 1, copy: None, before: before.clone(), after: after.clone() };
        let list = changes(active, &others, &step(&before, &after, Mode::Equal));
        // the photo already at the value gives no change; the others one each
        assert_eq!(list.len(), 2);
        assert_eq!((list[1].after.exposure, list[1].after.contrast), (0.7, 10.0));
        // undo puts back exactly the state before, per photo
        assert_eq!((list[1].before.exposure, list[1].before.contrast), (0.0, 10.0));
    }
}
