//! Explicit LUT export, only after the user's choice in the save dialog.
use engine::jobs::Job;
use crate::{dialog, film_profiles_ui::SavedLook, App};
use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
#[derive(Default)]
pub struct Lut {
    pub open: bool,
    pub busy: bool,
    pub name: String,
    pub message: String,
    /// opened from "Film & Look": the look chosen for the photo (a film still goes the darkroom way)
    pub look: bool,
    /// test hook GRAINEO_LOOK_LUT already ran
    pub hook_done: bool,
    /// the file being written (from the save dialog until the job answers)
    pub pending: Option<PathBuf>,
    /// the file written: the dialog shows the result with one "Fertig" (no "Abbrechen" after the work is done)
    pub saved: Option<PathBuf>,
    /// the switch "Auch als Look in graineo verfügbar machen" is off (default on, kept for the session)
    pub no_look: bool,
    /// the saved file as a look: set by the background job of `film_profiles_ui::add_saved_lut`
    pub look_state: Arc<Mutex<Option<SavedLook>>>,
}

impl Lut {
    fn reset(&mut self) {
        self.message.clear();
        self.pending = None;
        self.saved = None;
        *self.look_state.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    /// Answer of the export job (main.rs): on success the dialog turns into the result and the file becomes a look.
    pub(crate) fn exported(&mut self, ctx: &egui::Context, result: Result<(), String>) {
        self.busy = false;
        let path = self.pending.take();
        match (result, path) {
            (Ok(()), Some(path)) => {
                self.message.clear();
                if !self.no_look {
                    crate::film_profiles_ui::add_saved_lut(ctx, path.clone(), self.look_state.clone());
                }
                self.saved = Some(path);
            }
            (Ok(()), None) => self.message.clear(),
            (Err(e), _) => self.message = crate::trf!("LUT konnte nicht gespeichert werden: {e}", e = crate::tr(&e)),
        }
    }
}
impl App {
    pub(crate) fn darkroom_lut_open(&mut self) {
        let recipe = self.darkroom.recipes.selection.and_then(|q| self.darkroom_recipe_of(q));
        self.darkroom.lut.name = recipe.map(|r| r.name).unwrap_or_else(|| {
            self.current
                .as_ref()
                .and_then(|c| develop::film::stock(&self.entries[c.index].settings.film.stock))
                .map_or(crate::tr("Film-Look").into(), |f| f.name.clone())
        });
        self.darkroom.lut.look = false;
        self.darkroom.lut.reset();
        self.darkroom.lut.open = true;
    }
    /// What "Look als LUT speichern" can export for the current photo: Ok(()) or the reason why not.
    pub(crate) fn look_lut_available(&self) -> Result<(), &'static str> {
        let Some(c) = &self.current else { return Err("Kein Foto geöffnet") };
        let s = &self.entries[c.index].settings;
        if s.film.is_active() {
            return Ok(());
        }
        match &c.loaded.facts {
            Some(f) if f.look_exportable(s) => Ok(()),
            Some(_) => Err("Kein Look gewählt"),
            None => Err("Nur für Filme und Looks von RAW-Fotos"),
        }
    }
    /// Entry from "Film & Look".
    pub(crate) fn film_look_lut_open(&mut self) {
        if self.look_lut_available().is_err() {
            return;
        }
        let Some(c) = &self.current else { return };
        self.darkroom.lut.name = crate::film_look::current_look_name(
            &self.entries[c.index].settings,
            c.loaded.facts.as_ref(),
            &c.loaded.camera_mode,
        );
        self.darkroom.lut.look = true;
        self.darkroom.lut.reset();
        self.darkroom.lut.open = true;
    }
    pub(crate) fn darkroom_lut_dialog(&mut self, ctx: &egui::Context) {
        if !self.darkroom.lut.open {
            return;
        }
        if self.darkroom.lut.saved.is_some() {
            self.darkroom_lut_saved(ctx);
            return;
        }
        if let Some(path) = crate::file_dialog::fetch_one("dk-lut-speichern") {
            let path = with_cube_extension(path);
            let name = self.darkroom.lut.name.clone();
            let current = self.current.as_ref().and_then(|c| self.entries.get(c.index).map(|e| (e.settings.clone(), c.loaded.facts.is_some().then(|| c.loaded.doc()))));
            let job = match current {
                // look of a RAW photo (a film is exported like in the darkroom)
                Some((settings, Some(id))) if self.darkroom.lut.look && !settings.film.is_active() => Some(Job::ExportLookLut { id, settings, name, path }),
                Some((settings, _)) => Some(Job::ExportLut { settings: settings.film, name, path }),
                None => None,
            };
            if let Some(job) = job {
                self.darkroom.lut.pending = Some(path_of(&job));
                self.darkroom.lut.busy = true;
                self.darkroom.lut.message = crate::tr("Wird berechnet …").into();
                self.worker.send(job);
            }
        }
        let l = &mut self.darkroom.lut;
        let busy = l.busy;
        let enabled = !busy && !l.name.trim().is_empty();
        let look_only = l.look && self.current.as_ref().and_then(|c| self.entries.get(c.index)).is_some_and(|e| !e.settings.film.is_active());
        let file_name = file_name_of(&l.name);
        let answer = dialog::show(
            ctx,
            "film-lut-export",
            crate::tr("Look als LUT speichern"),
            480.,
            |ui| {
                dialog::input(ui, crate::tr("Name"), &mut l.name);
                dialog::text(ui, crate::tr("33³ Stützpunkte · sRGB → sRGB"));
                if look_only {
                    dialog::hint(ui, crate::tr("Enthalten: der gewählte Look mit seiner Intensität. Nicht enthalten: Belichtung, Weißabgleich, Tonkurve, Sättigung, lokale Korrekturen, Schärfung, Rauschminderung, Körnung und Hof."));
                } else {
                    dialog::hint(ui,crate::tr("Körnung und Hof sind nicht enthalten. Auch Weichzeichner, Objektivunschärfe und lokale Masken lassen sich nicht in einer Farb-LUT speichern."));
                }
                let mut look = !l.no_look;
                if crate::lr::switch_label(ui, &mut look, crate::tr("Auch als Look in graineo verfügbar machen")).changed() {
                    l.no_look = !look;
                }
                if !l.message.is_empty() {
                    dialog::text(ui, &l.message);
                }
            },
            dialog::Buttons::confirm(
                if busy {
                    crate::tr("WIRD BERECHNET …")
                } else {
                    crate::tr("SPEICHERN …")
                },
                enabled,
            ),
        );
        let answer = test_press(ctx, answer, "save", enabled);
        match answer {
            dialog::Answer::Cancel => self.darkroom.lut.open = false,
            dialog::Answer::Primary => {
                crate::file_dialog::save(ctx, "dk-lut-speichern", |d| d.set_title(crate::tr("Look als LUT speichern")).set_file_name(file_name).add_filter(crate::tr("Farb-LUT"), &["cube"]));
            }
            _ => {}
        }
    }
}

impl App {
    /// The result after saving: file name, where the look stands, "Im Finder zeigen" and one "Fertig".
    fn darkroom_lut_saved(&mut self, ctx: &egui::Context) {
        let l = &mut self.darkroom.lut;
        let Some(path) = l.saved.clone() else { return };
        let state = l.look_state.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if state == Some(SavedLook::Adding) {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (answer, show) = dialog::show_extra(
            ctx,
            "film-lut-export",
            crate::tr("LUT gespeichert"),
            480.,
            |ui| {
                dialog::outcome(ui, dialog::Verdict::Green, &file, &[]);
                match &state {
                    Some(SavedLook::Adding) => dialog::pending(ui, crate::tr("Wird als Look hinzugefügt …")),
                    Some(SavedLook::Added(_)) => dialog::hint(ui, crate::tr("Als Look verfügbar: bei RAW-Fotos in „Film & Look“ unter „Lookup-Tabellen“.")),
                    Some(SavedLook::Duplicate(name)) => dialog::hint(ui, &crate::trf!("Dieselbe Tabelle ist schon als Look vorhanden: „{a}“ in „Film & Look“ unter „Lookup-Tabellen“.", a = name)),
                    Some(SavedLook::Failed) => dialog::warning(ui, crate::tr("Konnte nicht als Look hinzugefügt werden.")),
                    None => {}
                }
            },
            dialog::Buttons { cancel: "", primary: Some(("Fertig", dialog::Style::Normal, true)), enter: dialog::Enter::Auto },
            Some(crate::system::show_label()),
        );
        let answer = test_press(ctx, answer, "done", state != Some(SavedLook::Adding));
        if show {
            crate::system::show(&path);
        }
        // Esc and ↩ close it as well: the work is done either way
        if answer != dialog::Answer::Open {
            self.darkroom.lut.open = false;
            self.darkroom.lut.reset();
        }
    }
}

/// Test hook (only with GRAINEO_DATA_DIR): `GRAINEO_LUT_TEST="save@2,done@3"` presses "Speichern …" / "Fertig" so many
/// seconds after that step first showed (with `GRAINEO_FILE_DIALOG_RESULT` the whole way runs without a mouse).
fn test_press(ctx: &egui::Context, answer: dialog::Answer, step: &str, can: bool) -> dialog::Answer {
    if answer != dialog::Answer::Open || !can || engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return answer;
    }
    let Ok(spec) = engine::env::var("GRAINEO_LUT_TEST") else { return answer };
    let Some(after) = spec.split(',').filter_map(|p| p.trim().split_once('@')).find(|(k, _)| *k == step).and_then(|(_, t)| t.parse::<f64>().ok()) else { return answer };
    let id = egui::Id::unique(("lut-test", step));
    let now = ctx.input(|i| i.time);
    let start = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now));
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    if now - start >= after {
        ctx.data_mut(|d| d.remove::<f64>(id));
        engine::log(&format!("lut test: {step}"));
        dialog::Answer::Primary
    } else {
        answer
    }
}

fn path_of(job: &Job) -> PathBuf {
    match job {
        Job::ExportLut { path, .. } | Job::ExportLookLut { path, .. } => path.clone(),
        _ => PathBuf::new(),
    }
}

/// Save dialogs do not always add the extension (Linux portals ignore the filter): a LUT always ends in `.cube`, so it
/// can be found and added as a look again.
fn with_cube_extension(p: PathBuf) -> PathBuf {
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cube")) {
        p
    } else {
        let mut s = p.into_os_string();
        s.push(".cube");
        PathBuf::from(s)
    }
}

/// Suggested file name for the save dialog from the look name.
fn file_name_of(name: &str) -> String {
    let base: String = name.trim().chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let base = base.trim_matches(|c: char| c == '.' || c == '-' || c.is_whitespace());
    format!("{}.cube", if base.is_empty() { "film-look" } else { base })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_lut_always_ends_in_cube() {
        assert_eq!(with_cube_extension(PathBuf::from("/a/Test LUT")), PathBuf::from("/a/Test LUT.cube"));
        assert_eq!(with_cube_extension(PathBuf::from("/a/Test LUT.CUBE")), PathBuf::from("/a/Test LUT.CUBE"));
        assert_eq!(with_cube_extension(PathBuf::from("/a/v1.2")), PathBuf::from("/a/v1.2.cube"));
    }

    #[test]
    fn success_turns_the_dialog_into_the_result() {
        let ctx = egui::Context::default();
        let mut l = Lut { no_look: true, busy: true, pending: Some(PathBuf::from("/x/a.cube")), ..Default::default() };
        l.exported(&ctx, Ok(()));
        assert_eq!(l.saved.as_deref(), Some(std::path::Path::new("/x/a.cube")));
        assert!(!l.busy && l.message.is_empty());
        let mut l = Lut { busy: true, pending: Some(PathBuf::from("/x/a.cube")), ..Default::default() };
        l.exported(&ctx, Err("disk full".into()));
        assert!(l.saved.is_none() && !l.message.is_empty());
    }
}
