//! Process version of an edit in the interface ([`develop::process`]): the button that moves an edit computed with older
//! kernels to the current ones (end of the Edit tray; for a selection in the library's context menu), and the fine
//! adjustment of the colour grading that only the current kernels have.

use develop::{GradeFine, Settings};

use crate::lr;

/// Tooltip of the update command (tray button and context menu).
pub const UPDATE_TIP: &str = HINT_TIP;

/// Tooltip of the quiet hint at the end of the Edit tray.
pub const HINT_TIP: &str = "Dieses Foto nutzt die Berechnung früherer Versionen. Aktualisieren rechnet Farben, Klarheit und Kontrast mit den neuen Verfahren; das Bild kann sich leicht ändern. Mit ⌘Z rückgängig.";

/// The edit moved to the current kernels; everything else stays.
pub fn updated(s: &Settings) -> Settings {
    Settings { process: develop::process::CURRENT, ..s.clone() }
}

/// Quiet one-line hint at the end of the Edit tray ("Ältere Bildberechnung · Aktualisieren"), only while the photo has an older
/// process version. "Aktualisieren" is one step in the history (named by [`crate::history::Hint::process`]), so ⌘Z takes
/// it back.
pub fn update_button(ui: &mut egui::Ui, s: &mut Settings, index: usize) {
    if !develop::process::outdated(s) {
        return;
    }
    ui.add_space(lr::SUBHEAD_GAP);
    let clicked = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let l = ui.add(egui::Label::new(egui::RichText::new(crate::tr("Ältere Bildberechnung")).color(lr::TEXT_DIM())).selectable(false).sense(egui::Sense::hover()));
            lr::hover_tip(ui, &l, HINT_TIP);
            ui.add(egui::Label::new(egui::RichText::new("·").color(lr::TEXT_DIM())).selectable(false));
            let r = lr::link_text(ui, egui::RichText::new(crate::tr("Aktualisieren")), lr::TEXT());
            lr::hover_tip(ui, &r, HINT_TIP);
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
            if lr::slider_hint(ui, b, &mut v, -1.0..=1.0, 0.0, 0.01, "Helligkeit bunter Farben in diesem Tonbereich, Grautöne bleiben") {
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

impl crate::App {
    /// "Bildberechnung aktualisieren" for one photo (menu ⋯ of the photo toolbar): one undoable step.
    pub(crate) fn update_process_one(&mut self, i: usize) {
        let cmd = crate::history::Command::new(crate::history::Hint::process());
        if self.settings_command(&[i], cmd, updated) > 0 {
            self.status = crate::tr("Bildberechnung aktualisiert (⌘Z nimmt es zurück)").to_string();
        }
    }

    /// "Bildberechnung aktualisieren" for every selected photo (library context menu): one ⌘Z for all.
    pub(crate) fn update_process_selection(&mut self) {
        let (targets, unreachable) = self.without_unreachable(self.selection());
        let cmd = crate::history::Command::new(crate::history::Hint::process());
        let n = self.settings_command(&targets, cmd, updated);
        self.status = if unreachable > 0 {
            crate::trf!("Bildberechnung aktualisiert; {a} übersprungen: Original nicht erreichbar", a = unreachable)
        } else {
            crate::trf!("Bildberechnung von {n} Fotos aktualisiert (⌘Z nimmt es zurück)", n = n)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
