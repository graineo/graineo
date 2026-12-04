//! Process version of an edit in the interface ([`develop::process`]): the button that moves an edit computed with older
//! kernels to the current ones (end of the Edit tray; for a selection in the library's context menu), and the fine
//! adjustment of the colour grading that only the current kernels have.

use develop::{GradeFine, Settings};

use crate::lr;

/// App version that introduced the kernels of a process version (the only place that maps [`develop::process`]
/// numbers to what the interface shows). Version 1 are the kernels up to 1.6 (the field came with 1.7; stored
/// edits without it render exactly as 1.6 did).
pub fn version_label(process: u8) -> &'static str {
    match process {
        0 | develop::process::LEGACY => "1.6",
        develop::process::MODERN => "1.7",
        _ => "1.8",
    }
}

/// Display name of a process version, e.g. "Bildberechnung 1.7" ("Processing 1.7").
pub fn display_name(process: u8) -> String {
    crate::trf!("Bildberechnung {v}", v = version_label(process))
}

/// Menu entry and history name of the update: "Auf Bildberechnung 1.8 umstellen".
pub fn update_label() -> String {
    crate::trf!("Auf {name} umstellen", name = display_name(develop::process::CURRENT))
}

/// Tooltip of the hint at the end of the Edit tray for an edit of version `process`.
pub fn hint_tip(process: u8) -> String {
    crate::trf!(
        "Dieses Foto nutzt die {old}. Umstellen auf {new} rechnet Farben, Klarheit, Kontrast, Schatten und Lichter mit den neuen Verfahren; das Bild kann sich leicht ändern. Mit ⌘Z rückgängig.",
        old = display_name(process),
        new = version_label(develop::process::CURRENT)
    )
}

/// The edit moved to the current kernels; everything else stays.
pub fn updated(s: &Settings) -> Settings {
    Settings { process: develop::process::CURRENT, ..s.clone() }
}

/// Quiet one-line hint at the end of the Edit tray ("Bildberechnung 1.7 · Auf 1.8 umstellen"), only while the photo has an
/// older process version. The update is one step in the history (named by [`crate::history::Hint::process`]), so ⌘Z takes
/// it back.
pub fn update_button(ui: &mut egui::Ui, s: &mut Settings, index: usize) {
    if !develop::process::outdated(s) {
        return;
    }
    ui.add_space(lr::SUBHEAD_GAP);
    let clicked = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let tip = hint_tip(s.process);
            let l = ui.add(egui::Label::new(egui::RichText::new(display_name(s.process)).color(lr::TEXT_DIM())).selectable(false).sense(egui::Sense::hover()));
            lr::hover_tip(ui, &l, &tip);
            ui.add(egui::Label::new(egui::RichText::new("·").color(lr::TEXT_DIM())).selectable(false));
            let r = lr::link_text(ui, egui::RichText::new(crate::trf!("Auf {v} umstellen", v = version_label(develop::process::CURRENT))), lr::TEXT());
            lr::hover_tip(ui, &r, &tip);
            r.clicked()
        })
        .inner;
    if clicked {
        crate::history::hint(index, crate::history::Hint::process());
        *s = updated(s);
    }
}

/// "Feineinstellung" of the colour grading (closed at first): brilliance and saturation per tonal range, transition.
pub fn grade_fine(ui: &mut egui::Ui, f: &mut GradeFine) {
    let reset = lr::subheading_fold(ui, "Feineinstellung", |ui| {
        let names = [("Brillanz Schatten", "Sättigung Schatten"), ("Brillanz Mitte", "Sättigung Mitte"), ("Brillanz Lichter", "Sättigung Lichter")];
        for (i, (b, _)) in names.iter().enumerate() {
            let mut v = f.brilliance[i] as f64;
            if lr::slider_hint(ui, b, &mut v, -1.0..=1.0, 0.0, 0.01, "Hebt oder senkt die Helligkeit dieses Tonbereichs") {
                f.brilliance[i] = v as f32;
            }
        }
        for (i, (_, sat)) in names.iter().enumerate() {
            let mut v = f.saturation[i] as f64;
            if lr::slider_hint(ui, sat, &mut v, -1.0..=1.0, 0.0, 0.01, "Sättigung in diesem Tonbereich, wahrnehmungsgleich und im Farbraum gehalten") {
                f.saturation[i] = v as f32;
            }
        }
        let mut t = f.transition as f64;
        if lr::slider_hint(ui, "Übergang", &mut t, -1.0..=1.0, 0.0, 0.01, "− weicher, + härterer Übergang zwischen Schatten, Mitte und Lichtern") {
            f.transition = t as f32;
        }
    });
    if reset {
        *f = GradeFine::default();
    }
}

/// "Übergang" of the colour grading as a slider of its own (circle view, "Alle Bereiche"); greyed out before process 2.
pub fn grade_transition(ui: &mut egui::Ui, s: &mut Settings) {
    let modern = develop::process::modern(s);
    ui.add_enabled_ui(modern, |ui| {
        let mut t = s.grade_fine.transition as f64;
        if lr::slider_hint(ui, "Übergang", &mut t, -1.0..=1.0, 0.0, 0.01, "− weicher, + härterer Übergang zwischen Schatten, Mitte und Lichtern (ab Bildberechnung 1.7)") {
            s.grade_fine.transition = t as f32;
        }
    });
}

/// "Feineinstellung" of the circle view: only the saturation per tonal range (luminance and transition stand above).
pub fn grade_fine_saturation(ui: &mut egui::Ui, f: &mut GradeFine) {
    let reset = lr::subheading_fold(ui, "Feineinstellung", |ui| {
        for (i, sat) in ["Sättigung Schatten", "Sättigung Mitte", "Sättigung Lichter"].iter().enumerate() {
            let mut v = f.saturation[i] as f64;
            if lr::slider_hint(ui, sat, &mut v, -1.0..=1.0, 0.0, 0.01, "Sättigung in diesem Tonbereich, wahrnehmungsgleich und im Farbraum gehalten") {
                f.saturation[i] = v as f32;
            }
        }
    });
    if reset {
        f.saturation = [0.0; 3];
    }
}

impl crate::App {
    /// "Auf Bildberechnung 1.8 umstellen" for one photo (menu ⋯ of the photo toolbar): one undoable step.
    pub(crate) fn update_process_one(&mut self, i: usize) {
        let cmd = crate::history::Command::new(crate::history::Hint::process());
        if self.settings_command(&[i], cmd, updated) > 0 {
            self.status = crate::trf!("Auf {name} umgestellt (⌘Z nimmt es zurück)", name = display_name(develop::process::CURRENT));
        }
    }

    /// "Auf Bildberechnung 1.8 umstellen" for every selected photo (library context menu): one ⌘Z for all.
    pub(crate) fn update_process_selection(&mut self) {
        let (targets, unreachable) = self.without_unreachable(self.selection());
        let cmd = crate::history::Command::new(crate::history::Hint::process());
        let n = self.settings_command(&targets, cmd, updated);
        self.status = if unreachable > 0 {
            crate::trf!("Auf {name} umgestellt; {a} übersprungen: Original nicht erreichbar", name = display_name(develop::process::CURRENT), a = unreachable)
        } else {
            crate::trf!("{n} Fotos auf {name} umgestellt (⌘Z nimmt es zurück)", n = n, name = display_name(develop::process::CURRENT))
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_names_follow_the_app_version() {
        assert_eq!(version_label(develop::process::LEGACY), "1.6");
        assert_eq!(version_label(develop::process::MODERN), "1.7");
        assert_eq!(version_label(develop::process::CURRENT), "1.8");
        assert!(display_name(develop::process::MODERN).ends_with(" 1.7"));
        assert!(update_label().contains("1.8"));
    }

    /// New and unedited photos start on the current kernels; only Lightroom hand-overs stay on process 1.
    #[test]
    fn new_photos_start_current_lightroom_stays_legacy() {
        let fresh = crate::sidecar::reset(develop::View::Developed, std::path::Path::new("a.CR3"));
        assert_eq!(crate::camera_defaults::start_values(&fresh, None, true).process, develop::process::CURRENT);
        let sigma = crate::sidecar::reset(develop::View::Developed, std::path::Path::new("a.X3F"));
        assert_eq!(sigma.process, develop::process::CURRENT);
        assert_eq!(rawdev::lightroom::LIGHTROOM_PROCESS, develop::process::LEGACY);
    }

    /// Updating changes only the process version; an edit already current is left out of the command (no empty step).
    #[test]
    fn update_changes_only_the_process_and_skips_current_photos() {
        let old = Settings { process: develop::process::LEGACY, exposure: 0.7, ..Settings::default() };
        let new = updated(&old);
        assert_eq!(new.process, develop::process::CURRENT);
        assert_eq!(Settings { process: develop::process::LEGACY, ..new.clone() }, old);
        let items = vec![(1, None, old.clone()), (2, None, Settings::default()), (3, Some("Kopie 1".to_string()), old.clone())];
        let changes = crate::settings_group::plan(&items, updated);
        assert_eq!(changes.iter().map(|c| c.image).collect::<Vec<_>>(), vec![1, 3]);
        // undo puts the "before" back: process 1 again
        assert!(changes.iter().all(|c| c.before.process == develop::process::LEGACY && c.after.process == develop::process::CURRENT));
    }
}
