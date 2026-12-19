//! Quick actions of the editing trays (Edit, Film & Look, Crop, Retouch, Presets, Merge). Since 1.7 they sit as icon
//! buttons in the tray's header (design): copy and paste the development settings, "Reset all settings" with its "▾"
//! menu (camera defaults, the update to the current process version; also a right click on the reset button). Until
//! 1.6 they were a footer below the scroll area. The same for Sigma photos and every other format.

use std::sync::atomic::Ordering;

use eframe::egui;

use crate::workspace::ToolTab;
use crate::{lr, App};

/// Does tray `t` get the quick actions? Trays where the photo is edited; not Info, Masks, Versions or Sensor.
pub fn shown_in(t: ToolTab) -> bool {
    matches!(t, ToolTab::Edit | ToolTab::Crop | ToolTab::Retouch | ToolTab::Merge)
}

impl App {
    /// The buttons in the header of the editing trays (1.7, design): copy, paste, reset all with its "▾" menu (camera
    /// defaults), added right to left before the collapse button. `enabled`: the shown photo is the active one. `peek`:
    /// with the eye left of "reset all" (tray Edit): held down, the photo shows "before" (compare_view.rs `Peek`); there
    /// also the symbol of the update to the current process version while the photo needs it (process_ui.rs).
    pub(crate) fn edit_head_buttons(&mut self, ui: &mut egui::Ui, enabled: bool, peek: bool) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let mut reset_camera = false;
        let has_clip = self.clipboard.is_some();
        let camera = self.current.as_ref().and_then(|c| crate::camera_defaults::camera_of(&c.loaded));
        let has_default = camera.as_ref().and_then(crate::camera_defaults::find).is_some();
        ui.spacing_mut().item_spacing.x = 0.0;
        // "⋮" (1.8, user: the "▾" was not understood): reset and the camera default entries (camera_defaults.rs), right
        // beside "reset all", as the "⋮" of the section headers
        let more = lr::ghost_icon_button(ui, lr::Icon::DotsThreeVertical, lr::ICON_BUTTON, 15.0, false, enabled);
        lr::hover_tip(ui, &more, crate::tr("Weitere Aktionen"));
        let r = lr::ghost_icon_button(ui, lr::Icon::RotCcw, lr::ICON_BUTTON, 15.0, false, enabled);
        lr::hover_tip(ui, &r, &lr::with_shortcut("Alle Einstellungen zurücksetzen", "reset_all"));
        let reset = r.clicked() && enabled;
        if peek {
            // held, not toggled (⇧V and the toolbar toggle): the same chosen left side as ⇧V and Y
            let eye = lr::ghost_icon_button(ui, lr::Icon::Eye, lr::ICON_BUTTON, 15.0, self.before.peek.active(), true);
            if eye.is_pointer_button_down_on() {
                if !self.before.peek.active() {
                    engine::log("peek: before shown (eye)");
                }
                self.before.peek.press_mouse();
            }
            // the label of the chosen left side only while the pointer is over the eye (the tip also needs the frames
            // without it to reset its delay)
            let tip = if eye.hovered() { format!("{} · {}", lr::with_shortcut("Gedrückt halten: Vorher zeigen", crate::shortcuts::PEEK), crate::trf!("Vorher: {a}", a = self.before_label())) } else { "-".to_string() };
            lr::hover_tip(ui, &eye, &tip);
        }
        // auto sync (auto_sync.rs): only with several selected photos in Develop
        if peek {
            self.auto_sync_head_button(ui);
        }
        let e = lr::ghost_icon_button(ui, lr::Icon::Clipboard, lr::ICON_BUTTON, 15.0, false, enabled && has_clip);
        lr::hover_tip(ui, &e, &lr::with_shortcut("Einstellungen einfügen", "paste_settings"));
        let paste = e.clicked() && has_clip && enabled;
        let k = lr::ghost_icon_button(ui, lr::Icon::Copy, lr::ICON_BUTTON, 15.0, false, enabled);
        lr::hover_tip(ui, &k, &lr::with_shortcut("Einstellungen kopieren", "copy_settings"));
        let copy = k.clicked() && enabled;
        // Edit: an edit computed with older kernels shows the update as the leftmost symbol (process_ui.rs); the
        // buttons are laid out from the right, so it never moves the others
        let update = peek && crate::process_ui::head_button(ui, &self.entries[index].settings, self.is_sigma_entry(index), enabled);
        // test hooks for screenshots (own data folder only): GRAINEO_DIALOG=reset-menu shows the menu open,
        // GRAINEO_DIALOG=camera-default opens "Set as default for …" once
        let hook = if engine::env::var_os("GRAINEO_DATA_DIR").is_some() { engine::env::var("GRAINEO_DIALOG").ok() } else { None };
        let mut popup = egui::Popup::menu(&more).align(egui::RectAlign::BOTTOM_END);
        // the menu also opens with a right click on "reset all"
        if r.secondary_clicked() && enabled {
            egui::Popup::open_id(ui.ctx(), popup.get_id());
        }
        if hook.as_deref() == Some("reset-menu") {
            popup = popup.open(true);
        }
        if hook.as_deref() == Some("camera-default") {
            static HOOK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if let Some(c) = camera.as_ref().filter(|_| !HOOK.swap(true, Ordering::Relaxed)) {
                if let Some(cur) = self.current.as_ref() {
                    crate::camera_defaults::open_set(c, &self.entries[index].settings, &cur.loaded);
                }
            }
        }
        let mut reset_menu = false;
        let mut update_menu = false;
        popup.show(|ui| {
            ui.set_min_width(260.0);
            // each entry its own symbol of the same family: ↺ reset, ✓ set, camera = back to its default, sliders = manage
            reset_menu = lr::menu_item_icon(ui, lr::Icon::RotCcw, crate::tr("Zurücksetzen"), true);
            ui.separator();
            // the photo names no camera (EXIF without maker and model): say why the entry is off
            let set = if camera.is_some() {
                lr::menu_item_icon(ui, lr::Icon::CheckCircle, crate::tr("Als Kamera-Standard festlegen …"), true)
            } else {
                lr::menu_item_icon_hint(ui, lr::Icon::CheckCircle, crate::tr("Als Kamera-Standard festlegen …"), crate::tr("Kamera unbekannt"), false)
            };
            if set {
                if let (Some(c), Some(cur)) = (&camera, self.current.as_ref()) {
                    crate::camera_defaults::open_set(c, &self.entries[index].settings, &cur.loaded);
                }
            }
            if lr::menu_item_icon(ui, lr::Icon::Camera, crate::tr("Auf Kamera-Standard zurücksetzen"), has_default) {
                reset_camera = true;
            }
            if lr::menu_item_icon(ui, lr::Icon::Sliders, crate::tr("Kamera-Standards verwalten …"), true) {
                crate::prefs::open_section("Kamera-Standards");
            }
            ui.separator();
            update_menu = crate::process_ui::menu_entry(ui, &self.entries[index].settings, self.is_sigma_entry(index));
        });
        let reset = reset || reset_menu;
        if (update || update_menu) && enabled {
            self.update_process_one(index);
        }
        if reset_camera {
            self.reset_to_camera_default();
        }
        if copy {
            self.copy_dialog = true;
        }
        if paste {
            self.pending_paste = true;
        }
        if reset {
            // one undoable command (⌘Z also in the grid), see settings_group.rs
            crate::settings_group::request_reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_only_in_editing_trays() {
        assert!(shown_in(ToolTab::Edit) && !shown_in(ToolTab::FilmLook) && shown_in(ToolTab::Crop));
        assert!(!shown_in(ToolTab::Info) && !shown_in(ToolTab::Masks) && !shown_in(ToolTab::Versions) && !shown_in(ToolTab::Sensor));
    }
}
