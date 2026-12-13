//! What happens after an export (issue #34): nothing, the target folder in the file manager, or the first exported
//! file opened with a program the user chose (a viewer for a slide show, an editor …).
//!
//! One owner for the choice: [`AfterExport`], kept in the settings (`export` → `after`, `openWith`) and in export
//! templates. The switch of earlier versions (`export` → `reveal`, a bool) is read as `reveal`/`nothing` and dropped
//! on the next write. The program is started on a helper thread (a program or file on a sleeping drive must not
//! freeze the window); a failure comes back as a fault in the activities ([`collect_faults`]).
//!
//! The browser version has no files of its own to show or open: the choice is not offered there and counts as
//! "nothing".

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::activity::Fault;
use crate::system::open_with;
use crate::{file_dialog, lr};

/// What happens after an export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum After {
    Nothing,
    /// the target folder in Finder/Explorer (the behaviour of the earlier switch, its default)
    #[default]
    Reveal,
    /// the first exported file with [`AfterExport::program`]
    OpenWith,
}

/// The choice and the program for [`After::OpenWith`] (kept also while another choice is made).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AfterExport {
    pub after: After,
    pub program: Option<PathBuf>,
}

/// Keys inside the settings value `export`.
const KEY_AFTER: &str = "after";
const KEY_PROGRAM: &str = "openWith";
/// The switch before 1.9.3 ("Danach im Finder zeigen").
const KEY_OLD_REVEAL: &str = "reveal";

impl AfterExport {
    /// From the settings value `export` (also one of an earlier version with only `reveal`).
    pub fn from_settings(e: &Value) -> AfterExport {
        let after = serde_json::from_value(e[KEY_AFTER].clone())
            .ok()
            .or_else(|| e[KEY_OLD_REVEAL].as_bool().map(|r| if r { After::Reveal } else { After::Nothing }))
            .unwrap_or_default();
        let program = e[KEY_PROGRAM].as_str().filter(|p| !p.is_empty()).map(PathBuf::from);
        AfterExport { after, program }
    }

    /// Into the settings value `export` (the old switch goes).
    pub fn write_settings(&self, e: &mut Value) {
        if !e.is_object() {
            *e = json!({});
        }
        e[KEY_AFTER] = json!(self.after);
        let o = e.as_object_mut().expect("object");
        o.remove(KEY_OLD_REVEAL);
        match &self.program {
            Some(p) => {
                o.insert(KEY_PROGRAM.into(), json!(p.to_string_lossy()));
            }
            None => {
                o.remove(KEY_PROGRAM);
            }
        }
    }

    /// The stored choice (the preferences' default for the export dialog).
    pub fn load() -> AfterExport {
        if crate::browser::ACTIVE {
            return AfterExport { after: After::Nothing, program: None };
        }
        AfterExport::from_settings(&library::settings::value("export"))
    }

    /// Remember the choice (dialog and preferences share it).
    pub fn store(&self) {
        let mut e = library::settings::value("export");
        if !e.is_object() {
            e = json!({"format": "jpeg", "quality": 92, "engine": "spp"});
        }
        self.write_settings(&mut e);
        library::settings::set("export", e);
    }

    /// The program's name for the interface ("Preview", "FSViewer" …).
    pub fn program_name(&self) -> Option<String> {
        self.program.as_deref().map(open_with::display_name)
    }

    /// The three choices with their labels (in the words of this system) and tooltips.
    pub fn options() -> [(After, &'static str); 3] {
        [(After::Nothing, crate::tr("Nichts")), (After::Reveal, crate::system::show_label()), (After::OpenWith, crate::tr("Öffnen mit …"))]
    }

    pub fn tips() -> [&'static str; 3] {
        [
            crate::tr("Nach dem Export nichts weiter tun"),
            crate::tr("Nach dem Export den Zielordner zeigen"),
            crate::tr("Nach dem Export das erste Bild mit einem Programm öffnen"),
        ]
    }

    /// After the choice changed: remembered; "open with" without a program asks for one at once.
    pub fn changed(&self, ctx: &egui::Context, dialog_id: &str) {
        self.store();
        if self.after == After::OpenWith && self.program.is_none() {
            pick_program(ctx, dialog_id);
        }
    }

    /// The program chosen in the dialog `dialog_id` (picked up once per frame): taken and remembered.
    pub fn take_picked(&mut self, dialog_id: &str) -> bool {
        let Some(p) = file_dialog::fetch_one(dialog_id) else { return false };
        self.program = Some(p);
        self.after = After::OpenWith;
        self.store();
        true
    }
}

/// The system dialog for the program (macOS: programs, Windows: `.exe`, Linux: any file – executable or `.desktop`).
pub fn pick_program(ctx: &egui::Context, dialog_id: &str) {
    let os = open_with::Os::current();
    file_dialog::file(ctx, dialog_id, move |d| {
        let d = d.set_title(crate::tr("Programm zum Öffnen wählen"));
        let d = match os {
            open_with::Os::Mac => d.set_directory("/Applications"),
            open_with::Os::Linux => d.set_directory("/usr/share/applications"),
            open_with::Os::Windows => match engine::env::var("ProgramFiles") {
                Ok(p) => d.set_directory(p),
                Err(_) => d,
            },
        };
        match os.program_extensions() {
            Some(ext) => d.add_filter(crate::tr("Programme"), ext),
            None => d,
        }
    });
}

/// Row content "Programm": the program's name in a field (full path as tooltip) and "Wählen …". `right_to_left`: the
/// row lays out from the right (preferences), so the button comes first.
pub fn program_controls(ui: &mut egui::Ui, state: &AfterExport, dialog_id: &str, right_to_left: bool) {
    let label = crate::tr("Wählen …");
    let font = egui::TextStyle::Button.resolve(ui.style());
    let button_w = ui.painter().layout_no_wrap(label.to_string(), font, lr::TEXT()).size().x + 20.0;
    let w = (ui.available_width() - button_w - lr::PATH_GAP - ui.spacing().item_spacing.x).clamp(40.0, 260.0);
    let mut button = |ui: &mut egui::Ui| {
        let r = lr::secondary_button(ui, None, label);
        lr::hover_tip(ui, &r, crate::tr("Programm wählen, das das erste exportierte Bild öffnet"));
        if r.clicked() {
            pick_program(ui.ctx(), dialog_id);
        }
    };
    if right_to_left {
        button(ui);
        ui.add_space(lr::PATH_GAP);
        program_field(ui, state, w);
    } else {
        program_field(ui, state, w);
        ui.add_space(lr::PATH_GAP);
        button(ui);
    }
}

/// The program's name in an inset field like [`lr::path_field`]; tooltip: the full path.
fn program_field(ui: &mut egui::Ui, state: &AfterExport, width: f32) {
    let w = width.min(ui.available_width()).max(40.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, lr::CONTROL_H), egui::Sense::hover());
    let p = ui.painter();
    p.rect(rect, lr::RADIUS_INNER, lr::FIELD_FILL(), egui::Stroke::new(1.0, lr::FIELD_FRAME()), egui::StrokeKind::Inside);
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let (text, color) = match state.program_name() {
        Some(n) => (lr::middle_ellipsis_font(p, &n, &font, rect.width() - 16.0), lr::TEXT()),
        None => (crate::tr("– noch kein Programm –").to_string(), lr::TEXT_DIM()),
    };
    let g = p.layout_no_wrap(text, font, color);
    p.galley(egui::pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, color);
    if let Some(path) = &state.program {
        lr::hover_tip(ui, &resp, &path.display().to_string());
    }
}

/// Faults of programs started on the helper thread, until the window takes them ([`collect_faults`]).
static FAULTS: Mutex<Vec<Fault>> = Mutex::new(Vec::new());

/// Once per frame: failed starts into the activities.
pub fn collect_faults(notes: &mut crate::activity::Notes) {
    let faults = std::mem::take(&mut *FAULTS.lock().unwrap_or_else(|e| e.into_inner()));
    for f in faults {
        notes.fault(f);
    }
}

/// Open `file` with `program` on a helper thread; a failure becomes a fault.
fn open_in_background(ctx: &egui::Context, program: PathBuf, file: PathBuf) {
    let ctx = ctx.clone();
    let spawned = sysdirs::thread::Builder::new().name("export-open-with".into()).spawn(move || {
        let result = open_with::run(&program, &file);
        engine::log(&format!("export: open {} with {}: {}", file.display(), program.display(), match &result { Ok(()) => "ok".to_string(), Err(e) => format!("{e:?}") }));
        if let Err(e) = result {
            FAULTS.lock().unwrap_or_else(|e| e.into_inner()).push(fault(&program, &file, &e));
            ctx.request_repaint();
        }
    });
    if let Err(e) = spawned {
        engine::log(&format!("export open with: no thread: {e}"));
    }
}

/// The fault of a failed start, in plain words.
fn fault(program: &Path, file: &Path, e: &open_with::Error) -> Fault {
    let name = open_with::display_name(program);
    let cause = match e {
        open_with::Error::ProgramMissing => crate::trf!("„{a}“ ist nicht mehr da. Unter „Danach“ im Export ein anderes Programm wählen.", a = name),
        open_with::Error::FileMissing => crate::tr("Das exportierte Bild ist nicht mehr da.").to_string(),
        open_with::Error::NoCommand => crate::trf!("„{a}“ enthält keinen Befehl zum Starten.", a = name),
        open_with::Error::Start(m) => m.clone(),
    };
    Fault { title: crate::trf!("Öffnen mit „{a}“ fehlgeschlagen", a = name), cause, subject: sysdirs::display_path(file), reveal: Some(file.to_path_buf()), retry: None }
}

impl crate::App {
    /// The export batch ended (`succeeded`: not stopped, no photo failed): show the folder, or open the first written
    /// file with the program. The folder is shown as before also after errors; a program is started only after a
    /// fully successful export (and only once per batch).
    pub(crate) fn export_after_finished(&mut self, ctx: &egui::Context, succeeded: bool) {
        let first = self.export_first_written.take();
        if crate::browser::ACTIVE {
            return;
        }
        match self.export_after.after {
            After::Nothing => {}
            After::Reveal => {
                if let Some(d) = self.export_shown_dir() {
                    crate::system::open(d);
                }
            }
            After::OpenWith => {
                // nothing written (all skipped as existing): nothing to open
                let (true, Some(file)) = (succeeded, first) else { return };
                match self.export_after.program.clone() {
                    Some(program) => open_in_background(ctx, program, file),
                    None => self.notes.fault(Fault {
                        title: crate::tr("Export: kein Programm zum Öffnen").into(),
                        cause: crate::tr("Unter „Danach“ im Export ein Programm wählen.").into(),
                        subject: sysdirs::display_path(&file),
                        reveal: Some(file),
                        retry: None,
                    }),
                }
            }
        }
    }

    /// A step of the export wrote `written`: the first one is the file "open with" hands over.
    pub(crate) fn export_note_written(&mut self, written: Option<PathBuf>) {
        if self.export_first_written.is_none() {
            self.export_first_written = written;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The switch of earlier versions becomes the choice; writing drops it and keeps the other keys.
    #[test]
    fn old_switch_migrates() {
        assert_eq!(AfterExport::from_settings(&json!({"format": "jpeg", "reveal": false})).after, After::Nothing);
        assert_eq!(AfterExport::from_settings(&json!({"format": "jpeg", "reveal": true})).after, After::Reveal);
        // nothing stored at all: the earlier default (show the folder)
        assert_eq!(AfterExport::from_settings(&Value::Null), AfterExport { after: After::Reveal, program: None });
        assert_eq!(AfterExport::from_settings(&json!({"format": "jpeg"})).after, After::Reveal);
        // the new key wins over a leftover old one
        let e = json!({"reveal": true, "after": "openWith", "openWith": "/Applications/Preview.app"});
        let a = AfterExport::from_settings(&e);
        assert_eq!(a, AfterExport { after: After::OpenWith, program: Some(PathBuf::from("/Applications/Preview.app")) });
        let mut e = json!({"format": "tiff", "quality": 80, "reveal": false});
        a.write_settings(&mut e);
        assert_eq!(e, json!({"format": "tiff", "quality": 80, "after": "openWith", "openWith": "/Applications/Preview.app"}));
        assert_eq!(AfterExport::from_settings(&e), a);
        // an unknown value (a newer version): the default
        assert_eq!(AfterExport::from_settings(&json!({"after": "print"})).after, After::Reveal);
        // no program: the key goes
        let mut e2 = e.clone();
        AfterExport { after: After::Nothing, program: None }.write_settings(&mut e2);
        assert_eq!(e2, json!({"format": "tiff", "quality": 80, "after": "nothing"}));
    }

    #[test]
    fn keys_are_english_and_stable() {
        for (a, k) in [(After::Nothing, "nothing"), (After::Reveal, "reveal"), (After::OpenWith, "openWith")] {
            assert_eq!(serde_json::to_value(a).unwrap(), json!(k));
        }
        assert_eq!(AfterExport::options().map(|o| o.0), [After::Nothing, After::Reveal, After::OpenWith]);
    }
}
