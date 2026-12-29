//! Darkroom: recipe book. A recipe holds the complete film settings
//! (`settings.film`: film, development, push, paper, grade, tone, matte, grain, format, taking filter,
//! brightness, border) under a name. User recipes live in the same store as the other
//! presets (`presets.json`, scope `Film`), the film recipes of the library appear as
//! built-in ones (cannot be deleted). A single recipe file can be exported and imported.

use eframe::egui;

use develop::film::FilmSettings;
use develop::settings::LookOrigin;

use crate::area_tray::{PartOptions, Parts};
use crate::presets::{self, Preset, Scope};
use crate::{dialog, lr, App};

/// Where a recipe comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Source {
    Own(usize),
    BuiltIn(usize),
}

/// What the user triggered in the recipe book.
#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    Load(Source),
    Save(String),
    Rename(usize, String),
    Delete(usize),
    Export(Source),
}

/// Pause on a row before its preview is requested (seconds).
const HOVER_DELAY: f64 = 0.13;

/// State of the recipe book.
#[derive(Default)]
pub struct Recipes {
    pub images: crate::recipe_grid::Previews,
    pub selection: Option<Source>,
    /// Rename in progress: new name
    rename: Option<String>,
    /// Deletion waiting for confirmation (index of the user recipes)
    pub delete: Option<usize>,
    /// Update with the film of the photo waiting for confirmation (index of the user recipes)
    pub update: Option<usize>,
    /// Last feedback (one line)
    pub message: String,
    /// Recipe file written after the save location has been chosen
    pub export_text: Option<String>,
    /// Built-in film recipes (fetched once from the library)
    bundled: Vec<Preset>,
    /// "Save as recipe": name in the dialog
    pub save_name: Option<String>,
    /// Filter of the list: 0 all, 1 black and white, 2 colour
    pub filter: u8,
    /// Hover preview of a card: look under the pointer and since when
    pub hover_since: Option<(Source, f64)>,
    /// Hover preview job on its way: only one at a time, the newest wish follows when it is back
    pub hover_sent: Option<(develop::Settings, f64)>,
    /// A hover preview of the list is shown
    pub look_hover: bool,
}

/// The recipe a source stands for, as stored with a photo (`bundled`: the built-in recipes once loaded).
pub(crate) fn origin_for(q: Source, presets: &[Preset], bundled: &[Preset]) -> Option<LookOrigin> {
    match q {
        Source::Own(i) => presets.get(i).filter(|p| p.scope == Scope::Film).map(|p| LookOrigin { name: p.name.clone(), built_in: false }),
        Source::BuiltIn(i) => bundled.get(i).map(|p| LookOrigin { name: p.name.clone(), built_in: true }),
    }
}

impl Recipes {
    /// The built-in recipes as far as they are loaded (they are, once the lists of recipes have been drawn).
    pub(crate) fn bundled_loaded(&self) -> &[Preset] {
        &self.bundled
    }

    pub(crate) fn built_in(&mut self) -> &[Preset] {
        if self.bundled.is_empty() {
            self.bundled = presets::library().into_iter().find(|c| c.name == "Film-Rezepte").map(|c| c.presets).unwrap_or_default();
        }
        &self.bundled
    }
}

/// Display name of a recipe's film (short).
pub(crate) fn film_name(p: &Preset) -> String {
    let id = &p.settings.film.stock;
    let Some(stock) = develop::film::stock(id) else { return id.clone() };
    let mut name = stock.name.split(',').next().unwrap_or(&stock.name).trim().to_string();
    for suffix in ["Black and White Negative Film", "Black and White Reversal", "Negative Film", "Professional"] {
        name = name.replace(suffix, "");
    }
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl App {
    /// Run a recipe book action (without file dialog; export/import report back to the caller).
    pub(crate) fn darkroom_run_recipe(&mut self, a: Action) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        match a {
            Action::Load(q) => {
                let film = match q {
                    Source::Own(i) => self.presets.get(i).map(|p| p.film_recipe()),
                    Source::BuiltIn(i) => self.darkroom.recipes.built_in().get(i).map(|p| p.film_recipe()),
                };
                if let (Some(f), Some(origin)) = (film, self.recipe_origin(q)) {
                    // the recipe the film came from is stored with the photo's settings (mark "changed")
                    self.entries[index].settings.look_origin = Some(origin);
                    self.entries[index].settings.film = f;
                    self.entries[index].settings.mono_film_from_layers = true;
                    self.darkroom.recipes.message = crate::tr("Rezept geladen.").into();
                }
            }
            Action::Save(name) => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    self.darkroom.recipes.message = "Bitte einen Namen eingeben.".into();
                    return;
                }
                let film = self.entries[index].settings.film.clone();
                if !film.is_active() {
                    self.darkroom.recipes.message = crate::tr("Ohne Film gibt es nichts zu speichern.").into();
                    return;
                }
                let new_preset = presets::recipe(&name, &film);
                match self.presets.iter().position(|p| p.scope == Scope::Film && p.name == name) {
                    Some(i) => {
                        self.presets[i] = new_preset;
                        self.darkroom.recipes.selection = Some(Source::Own(i));
                    }
                    None => {
                        self.presets.push(new_preset);
                        self.darkroom.recipes.selection = Some(Source::Own(self.presets.len() - 1));
                    }
                }
                presets::save(&self.presets);
                self.darkroom.recipes.message = crate::trf!("Gespeichert: {name}", name = name);
            }
            Action::Rename(i, name) => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return;
                }
                if let Some(p) = self.presets.get_mut(i).filter(|p| p.scope == Scope::Film) {
                    p.name = name;
                    presets::save(&self.presets);
                    self.darkroom.recipes.message = "Umbenannt.".into();
                }
            }
            Action::Delete(i) => {
                // user recipes only (scope film), after confirmation in the dialog
                if self.presets.get(i).is_some_and(|p| p.scope == Scope::Film) {
                    let p = self.presets.remove(i);
                    presets::save(&self.presets);
                    self.darkroom.recipes.selection = None;
                    self.darkroom.recipes.message = crate::trf!("Gelöscht: {a}", a = p.name);
                }
            }
            Action::Export(_) => {}
        }
    }

    /// An own recipe takes the film values of the open photo (after the confirmation); ⌘Z puts the old recipe back.
    /// The photo counts as coming from it.
    pub(crate) fn darkroom_update_recipe(&mut self, i: usize) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let film = self.entries[index].settings.film.clone();
        let Some(old) = self.presets.get(i).filter(|p| p.scope == Scope::Film).cloned() else { return };
        if !film.is_active() {
            return;
        }
        self.presets[i] = Preset { hint: old.hint.clone(), ..presets::recipe(&old.name, &film) };
        presets::save(&self.presets);
        self.preset_undo.push((crate::undo_order::tick(), i, old.clone(), true));
        self.lib.rating_not_recent();
        self.entries[index].settings.look_origin = Some(LookOrigin { name: old.name.clone(), built_in: false });
        self.darkroom.recipes.message = crate::trf!("Aktualisiert: {name}", name = old.name);
    }

    /// The recipe a source stands for, as stored with a photo (built-in names untranslated).
    pub(crate) fn recipe_origin(&mut self, q: Source) -> Option<LookOrigin> {
        self.darkroom.recipes.built_in();
        origin_for(q, &self.presets, self.darkroom.recipes.bundled_loaded())
    }

    /// The recipe for a source.
    pub(crate) fn darkroom_recipe_of(&mut self, q: Source) -> Option<Preset> {
        match q {
            Source::Own(i) => self.presets.get(i).cloned(),
            Source::BuiltIn(i) => self.darkroom.recipes.built_in().get(i).cloned(),
        }
    }

    /// Export a single recipe file (file dialog).
    fn darkroom_recipe_export(&mut self, ctx: &egui::Context, q: Source) {
        let Some(p) = self.darkroom_recipe_of(q) else { return };
        let file = format!("{}.graineo-recipe.json", p.name.replace(['/', ':'], "-"));
        self.darkroom.recipes.export_text = Some(presets::recipe_json(&p));
        crate::file_dialog::save(ctx, "dk-rezept-export", move |d| d.set_title(crate::tr("Rezept exportieren")).set_file_name(file).add_filter(crate::tr("graineo-Rezept"), &["json"]));
    }

    /// Pick up the results of the darkroom file dialogs (every frame; recipes).
    pub(crate) fn darkroom_file_dialogs(&mut self) {
        if let Some(path) = crate::file_dialog::fetch_one("dk-rezept-export") {
            if let Some(text) = self.darkroom.recipes.export_text.take() {
                self.darkroom.recipes.message = match sysdirs::vfs::write(&path, text) {
                    Ok(()) => crate::tr("Rezept exportiert.").into(),
                    Err(e) => crate::trf!("Export fehlgeschlagen: {e}", e = e),
                };
            }
        }
        if let Some(path) = crate::file_dialog::fetch_one("dk-rezept-import") {
            self.darkroom_recipe_import_from(path);
        }
    }

    /// Import a single recipe file (file dialog). Recipes with the same name stay, the new one gets "(2)".
    pub(crate) fn darkroom_recipe_import(&mut self, ctx: &egui::Context) {
        crate::file_dialog::file(ctx, "dk-rezept-import", |d| d.set_title(crate::tr("Rezept importieren")).add_filter(crate::tr("graineo-Rezept"), &["json"]));
    }

    fn darkroom_recipe_import_from(&mut self, path: std::path::PathBuf) {
        // A recipe is a few KB; do not even read larger files
        let text = match sysdirs::vfs::metadata(&path) {
            Ok(m) if m.len() > presets::RECIPE_MAX_BYTES => Err(crate::tr("Die Datei ist zu groß für ein Rezept.").to_string()),
            _ => sysdirs::vfs::read_to_string(&path).map_err(|e| crate::trf!("Lesen fehlgeschlagen: {e}", e = e)),
        };
        match text.and_then(|t| presets::read_recipe(&t)) {
            Ok(mut p) => {
                let mut n = 2;
                let base = p.name.clone();
                while self.presets.iter().any(|q| q.scope == Scope::Film && q.name == p.name) {
                    p.name = format!("{base} ({n})");
                    n += 1;
                }
                if develop::film::stock(&p.settings.film.stock).is_none() {
                    self.darkroom.recipes.message = crate::tr("Der Film dieses Rezepts ist hier nicht vorhanden.").into();
                    return;
                }
                self.darkroom.recipes.message = crate::trf!("Importiert: {a}", a = p.name);
                self.presets.push(p);
                presets::save(&self.presets);
                self.darkroom.recipes.selection = Some(Source::Own(self.presets.len() - 1));
            }
            Err(e) => self.darkroom.recipes.message = e,
        }
    }

    /// Tab "Rezepte" of the right fach ABZUG: (saving is the + in the fach's head) the recipes as lists (own, then built-in)
    /// filtered by black and white / colour; a click loads one, hovering one previews it in the large image, the menu ⋮
    /// of an own row renames, exports or deletes it. The work is `darkroom_run_recipe`.
    pub(crate) fn darkroom_recipes_tab(&mut self, ui: &mut egui::Ui, index: usize, parts: &Parts) {
        let ctx = ui.ctx().clone();
        if let Some(i) = self.darkroom.recipes.delete {
            let name = self.presets.get(i).map(|p| p.name.clone()).unwrap_or_default();
            match dialog::show(&ctx, "dk-rezept-loeschen", crate::tr("Rezept löschen?"), 420.0, |ui| dialog::text(ui, &crate::trf!("„{name}“ wird aus den Rezepten gelöscht. Das lässt sich nicht rückgängig machen.", name = name)), dialog::Buttons::destructive(crate::tr("Löschen"), true)) {
                dialog::Answer::Primary => {
                    self.darkroom.recipes.delete = None;
                    self.darkroom_run_recipe(Action::Delete(i));
                }
                dialog::Answer::Cancel => self.darkroom.recipes.delete = None,
                dialog::Answer::Open => {}
            }
        }
        if let Some(i) = self.darkroom.recipes.update {
            let name = self.presets.get(i).map(|p| p.name.clone()).unwrap_or_default();
            match dialog::show(&ctx, "dk-rezept-aktualisieren", crate::tr("Rezept aktualisieren?"), 420.0, |ui| dialog::text(ui, &crate::trf!("„{name}“ erhält die Filmwerte dieses Fotos. Andere Fotos behalten ihre Werte.", name = name)), dialog::Buttons::confirm(crate::tr("Aktualisieren"), true)) {
                dialog::Answer::Primary => {
                    self.darkroom.recipes.update = None;
                    self.darkroom_update_recipe(i);
                }
                dialog::Answer::Cancel => self.darkroom.recipes.update = None,
                dialog::Answer::Open => {}
            }
        }
        // the recipe the photo's film came from, and whether it was changed since (the mark "geändert")
        let from = self.entries[index].settings.look_origin.clone();
        let changed = self.changed_recipe(index);
        let film_active = self.entries[index].settings.film.is_active();
        let row_text = |o: &LookOrigin, name: &str| -> String {
            if changed.as_ref() == Some(o) { format!("{name} · {}", crate::tr("geändert")) } else { name.to_string() }
        };
        let mut filter = self.darkroom.recipes.filter;
        lr::segmented_full(ui, &mut filter, &[(0u8, "Alle"), (1, "S/W"), (2, "Farbe")]);
        ui.add_space(lr::ITEM_GAP);
        self.darkroom.recipes.filter = filter;
        let shown = |film: &FilmSettings| filter == 0 || (filter == 1) == develop::film::stock(&film.stock).is_some_and(|s| s.monochrome);
        let own: Vec<(usize, String, String, FilmSettings)> = self.presets.iter().enumerate().filter(|(_, p)| p.scope == Scope::Film).map(|(i, p)| (i, p.name.clone(), film_name(p), p.film_recipe())).filter(|e| shown(&e.3)).collect();
        let built_in: Vec<(usize, String, String, FilmSettings)> = self.darkroom.recipes.built_in().iter().enumerate().map(|(i, p)| (i, crate::tr(&p.name).to_string(), film_name(p), p.film_recipe())).filter(|e| shown(&e.3)).collect();
        let mut action: Option<Action> = None;
        let mut hovered: Option<(Source, FilmSettings)> = None;
        if !own.is_empty() {
            parts.part(ui, "own", "Eigene", PartOptions { open_at_start: true, ..Default::default() }, |ui| {
                for (i, name, film, settings) in &own {
                    let source = Source::Own(*i);
                    let renaming = self.darkroom.recipes.selection == Some(source) && self.darkroom.recipes.rename.is_some();
                    if renaming {
                        let mut commit = false;
                        if let Some(text) = self.darkroom.recipes.rename.as_mut() {
                            let r = lr::edit_field(ui, egui::TextEdit::singleline(text).desired_width(ui.available_width()));
                            commit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if r.lost_focus() && !commit {
                                self.darkroom.recipes.rename = None;
                            }
                        }
                        if commit {
                            let text = self.darkroom.recipes.rename.take().unwrap_or_default();
                            action = Some(Action::Rename(*i, text));
                        }
                        continue;
                    }
                    let w = ui.available_width();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let row = ui.allocate_ui(egui::vec2((w - 26.0).max(40.0), 0.0), |ui| {
                            let o = LookOrigin { name: name.clone(), built_in: false };
                            lr::list_item(ui, &row_text(&o, name), from.as_ref() == Some(&o))
                        }).inner;
                        lr::hover_tip(ui, &row, film);
                        if row.hovered() {
                            hovered = Some((source, settings.clone()));
                        }
                        if row.clicked() {
                            action = Some(Action::Load(source));
                        }
                        let more = lr::ghost_icon_button(ui, lr::Icon::DotsThreeVertical, 22.0, 14.0, false, true);
                        lr::hover_tip(ui, &more, crate::tr("Weitere Aktionen"));
                        egui::Popup::menu(&more).align(egui::RectAlign::BOTTOM_END).show(|ui| {
                            if lr::menu_item(ui, crate::tr("Umbenennen …"), "", true) {
                                self.darkroom.recipes.selection = Some(source);
                                self.darkroom.recipes.rename = Some(name.clone());
                            }
                            if lr::menu_item(ui, crate::tr("Aktualisieren …"), "", film_active) {
                                self.darkroom.recipes.update = Some(*i);
                            }
                            if lr::menu_item(ui, crate::tr("Exportieren …"), "", true) {
                                action = Some(Action::Export(source));
                            }
                            if lr::menu_item(ui, crate::tr("Löschen"), "", true) {
                                self.darkroom.recipes.delete = Some(*i);
                            }
                        });
                    });
                }
            });
        }
        if !built_in.is_empty() {
            parts.part(ui, "built_in", "Eingebaut", PartOptions { open_at_start: true, ..Default::default() }, |ui| {
                for (i, name, film, settings) in &built_in {
                    let o = LookOrigin { name: self.darkroom.recipes.bundled_loaded().get(*i).map(|p| p.name.clone()).unwrap_or_default(), built_in: true };
                    let row = lr::list_item(ui, &row_text(&o, name), from.as_ref() == Some(&o));
                    lr::hover_tip(ui, &row, film);
                    if row.hovered() {
                        hovered = Some((Source::BuiltIn(*i), settings.clone()));
                    }
                    if row.clicked() {
                        action = Some(Action::Load(Source::BuiltIn(*i)));
                    }
                }
            });
        }
        if !self.darkroom.recipes.message.is_empty() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(&self.darkroom.recipes.message)).small().color(lr::TEXT_DIM())).wrap());
        }
        match action {
            Some(Action::Export(q)) => self.darkroom_recipe_export(&ctx, q),
            Some(Action::Rename(i, name)) => self.darkroom_run_recipe(Action::Rename(i, name)),
            Some(Action::Load(q)) => {
                self.darkroom_run_recipe(Action::Load(q));
                self.darkroom_end_look_hover();
            }
            Some(a) => self.darkroom_run_recipe(a),
            None => self.darkroom_look_hover(&ctx, index, hovered),
        }
    }

    /// Asks for the name of a new recipe (the dialog of [`Self::darkroom_save_dialog`]), suggested from the state.
    pub(crate) fn darkroom_save_recipe_dialog(&mut self, index: usize) {
        let state = self.darkroom_look_state(index);
        self.darkroom.recipes.save_name = Some(self.darkroom_suggested_name(index, &state));
    }

    /// Hover preview in the large image: after a short delay and with at most one job on its way, so fast
    /// movements never pile up. Settings stay untouched until a click.
    pub(crate) fn darkroom_look_hover(&mut self, ctx: &egui::Context, index: usize, hovered: Option<(Source, FilmSettings)>) {
        let Some((source, film)) = hovered else {
            self.darkroom_end_look_hover();
            return;
        };
        let now = ctx.input(|i| i.time);
        let since = match self.darkroom.recipes.hover_since {
            Some((q, t)) if q == source => t,
            _ => {
                self.darkroom.recipes.hover_since = Some((source, now));
                now
            }
        };
        if now - since < HOVER_DELAY {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
            return;
        }
        let mut wanted = self.entries[index].settings.clone();
        wanted.film = film;
        // never a hover preview from a fast preview too rough to be shown
        if self.derived_waits(&wanted) {
            return;
        }
        self.hover_preset = Some(wanted.clone());
        self.darkroom.recipes.look_hover = true;
        // the job on its way counts as done when its image has arrived (or it has been lost for a while)
        let shown = self.hover_shown().map(|(s, _)| s.clone());
        let busy = self.darkroom.recipes.hover_sent.as_ref().is_some_and(|(s, t)| shown.as_ref() != Some(s) && now - t < 4.0);
        let already = self.darkroom.recipes.hover_sent.as_ref().is_some_and(|(s, _)| *s == wanted);
        if !busy && !already {
            if let Some(c) = &self.current {
                self.worker.send(engine::jobs::Job::HoverRender { index: c.index, id: c.loaded.previews.doc, stand: c.loaded.previews.stand, settings: wanted.clone(), supersede: true });
            }
            self.darkroom.recipes.hover_sent = Some((wanted, now));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(60));
    }

    /// Back to the current state at once.
    pub(crate) fn darkroom_end_look_hover(&mut self) {
        self.darkroom.recipes.hover_since = None;
        self.darkroom.recipes.hover_sent = None;
        if self.darkroom.recipes.look_hover {
            self.darkroom.recipes.look_hover = false;
            self.hover_preset = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tab;
    use eframe::App as _;
    use egui::{Pos2, Rect, Vec2};

    /// Whole window with a sample image; provides context and app.
    fn app_with_image(name: &str) -> (egui::Context, App) {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let mut folder = sysdirs::temp_dir().join(format!("graineo-dk-{name}-{}", sysdirs::process::id()));
        if name == "longtext" {
            // Long folder names as well (path rows, left panel)
            folder = folder.join("ein sehr langer Ordnername mit Leerzeichen ".repeat(4).trim()).join("Unterordner-".repeat(10));
        }
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        let filename = if name == "longtext" { format!("{}.png", "langer-dateiname-".repeat(12)) } else { "sample.png".to_string() };
        image::RgbImage::from_pixel(1800, 1200, image::Rgb([110, 80, 60])).save(folder.join(filename)).unwrap();
        if name == "strip-selection" {
            for i in 1..5 {
                image::RgbImage::from_pixel(48, 32, image::Rgb([110, 80, 60])).save(folder.join(format!("sample-{i}.png"))).unwrap();
            }
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(folder);
        a.to_single_image();
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.current.as_ref().is_none_or(|c| c.texture.is_none()) || a.loading.is_some() {
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        (ctx, a)
    }

    fn frame_step(ctx: &egui::Context, a: &mut App, clock: &mut f64) {
        *clock += 0.5;
        let mut input = egui::RawInput { time: Some(*clock), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1000.0))), ..Default::default() };
        a.raw_input_hook(ctx, &mut input);
        let _ = crate::ui_test::run(ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
    }

    #[test]
    fn filmstrip_extension_keeps_main_photo_and_steps_from_head() {
        let (_ctx, mut app) = app_with_image("strip-selection");
        assert_eq!(app.entries.len(), 5);
        let anchor = app.current.as_ref().unwrap().index;
        let visible = app.visible();
        let pos = visible.iter().position(|&i| i == anchor).unwrap();
        assert!(pos + 3 < visible.len());
        app.extend_strip(true);
        app.extend_strip(true);
        assert_eq!(app.current.as_ref().unwrap().index, anchor);
        assert_eq!(app.strip_ext, Some((anchor, visible[pos + 2])));
        assert!(visible[pos..=pos + 2].iter().all(|&i| app.entries[i].selected));
        app.step(true);
        assert!(app.entries.iter().all(|e| !e.selected));
        assert_eq!(app.lib.active_image(), Some(app.entries[visible[pos + 3]].image));
        assert!(app.strip_ext.is_none());
    }

    #[test]
    fn long_filename_keeps_tool_panels_inside_the_window() {
        use crate::workspace::ToolTab;
        let (ctx, mut app) = app_with_image("longtext");
        ctx.global_style_mut(|s| s.animation_time = 0.0);
        app.show_right = true;
        let mut time = 0.0;
        for language in crate::menu::i18n::Language::ALL {
            let _guard = crate::menu::i18n::locale::TestLanguage::set(language);
            for tool in [ToolTab::Info, ToolTab::Edit, ToolTab::FilmLook, ToolTab::Crop, ToolTab::Masks, ToolTab::Retouch, ToolTab::Sensor, ToolTab::Versions] {
                app.set_current_tool(tool);
                for _ in 0..2 {
                    time += 0.5;
                    let input = egui::RawInput { time: Some(time), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 900.0))), ..Default::default() };
                    let _ = crate::ui_test::run(&ctx, input, |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()));
                }
                let rect = app.panel_rects[3].expect("right panel visible");
                assert!(rect.width() <= 390.0, "panel grew for {tool:?} in {language:?}: {rect:?}");
                assert!(rect.left() >= 700.0, "panel extends into the photo for {tool:?} in {language:?}: {rect:?}");
            }
        }
        // The library (grid) with its info panel and the left panel, the case of the report
        app.to_grid();
        app.set_left_open(true);
        let mut checked = 0;
        for language in crate::menu::i18n::Language::ALL {
            let _guard = crate::menu::i18n::locale::TestLanguage::set(language);
            for width in [1600.0, 1100.0, 900.0] {
                // rects of panels hidden at a narrow width would stay from the frame before
                app.panel_rects = Default::default();
                for _ in 0..3 {
                    time += 0.5;
                    let input = egui::RawInput { time: Some(time), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 900.0))), ..Default::default() };
                    let _ = crate::ui_test::run(&ctx, input, |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()));
                }
                // a narrow window may close a panel; what is shown must fit
                let Some(right) = app.panel_rects[3] else { continue };
                checked += 1;
                assert!(right.width() <= 390.0 && right.right() <= width + 0.5, "info panel grew in the grid at {width} in {language:?}: {right:?}");
                if let Some(left) = app.panel_rects[2] {
                    assert!(left.width() <= 301.0 && left.left() >= -0.5, "left panel grew at {width} in {language:?}: {left:?}");
                    assert!(left.right() <= right.left() + 0.5, "panels overlap at {width} in {language:?}: {left:?} {right:?}");
                }
            }
        }
        assert!(checked >= 5, "info panel was shown in only {checked} cases");
    }

    #[test]
    fn toolbar_never_overlaps() {
        let (ctx, mut a) = app_with_image("toolbar");
        ctx.global_style_mut(|s| s.animation_time = 0.0);
        let mut clock = 0.0;
        for language in crate::menu::i18n::Language::ALL {
            let _guard = crate::menu::i18n::locale::TestLanguage::set(language);
            for darkroom in [false, true] {
                if darkroom { a.enter_darkroom(); } else { a.leave_darkroom(); }
                // the window is at least 900 pt wide (minimum size)
                let mut w = 900.0;
                while w <= 1600.0 {
                    for _ in 0..3 {
                        clock += 0.5;
                        let mut input = egui::RawInput { time: Some(clock), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, 900.0))), ..Default::default() };
                        a.raw_input_hook(&ctx, &mut input);
                        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
                    }
                    assert!(a.toolbar_gap >= 0.0, "bar overlaps at {w} pt ({language:?}, darkroom {darkroom}): {} {:?} compact {} narrow {}", a.toolbar_gap, a.toolbar_widths, a.zoom_compact, a.zoom_narrow);
                    w += 20.0;
                }
            }
        }
    }

    #[test]
    fn state_recognizes_applied_recipe_and_esc_stays() {
        use crate::darkroom_layout::LookState;
        let (ctx, mut a) = app_with_image("drawer");
        let mut clock = 0.0;
        a.enter_darkroom();
        a.darkroom.test_film("kodak_trix_400");
        frame_step(&ctx, &mut a, &mut clock);
        frame_step(&ctx, &mut a, &mut clock);
        let index = a.current.as_ref().unwrap().index;
        // the tests of this program share one data folder: a look another test saved for this film (it runs at the
        // same time) would make the state "exact"
        a.presets.retain(|p| p.scope != crate::presets::Scope::Film);
        let state = a.darkroom_look_state(index);
        assert!(matches!(state, LookState::Combination), "{state:?}");

        // apply: the state line of the fach ABZUG knows the recipe
        a.darkroom.tool = crate::darkroom_panel::RightTab::Recipes;
        frame_step(&ctx, &mut a, &mut clock);
        a.darkroom_run_recipe(Action::Load(Source::BuiltIn(0)));
        let applied = a.entries[index].settings.film.clone();
        assert!(matches!(a.darkroom_look_state(index), LookState::Exact(_)));
        a.entries[index].settings.film.grain = applied.grain + 0.25;
        assert!(matches!(a.darkroom_look_state(index), LookState::Changed(_)));

        // Esc changes nothing and never leaves the darkroom
        let before = a.entries[index].settings.film.clone();
        clock += 0.5;
        let mut input = egui::RawInput { time: Some(clock), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 900.0))), ..Default::default() };
        input.events.push(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        assert!(a.darkroom_active(), "Esc never leaves the darkroom");
        assert_eq!(a.entries[index].settings.film, before);

        // saving a changed look creates a new one and never overwrites
        let count = a.presets.len();
        a.darkroom_save_new("Mein Look");
        a.darkroom_save_new("Mein Look");
        assert_eq!(a.presets.len(), count + 2);
        assert!(a.presets.iter().any(|p| p.name == "Mein Look 2"));
        assert!(matches!(a.darkroom_look_state(index), LookState::Exact(n) if n.name == "Mein Look 2" && !n.built_in));
    }

    #[test]
    fn recipe_book_save_load_rename_delete() {
        if develop::film::films().is_empty() {
            return;
        }
        let (ctx, mut a) = app_with_image("rezepte");
        let mut clock = 10.0;
        a.enter_darkroom();
        a.darkroom.test_film("kodak_trix_400");
        frame_step(&ctx, &mut a, &mut clock);
        frame_step(&ctx, &mut a, &mut clock);
        let i = a.current.as_ref().unwrap().index;
        {
            let f = &mut a.entries[i].settings.film;
            f.film_dev = 11.0;
            f.paper_matte = 1.5;
            f.taking_filter = "orange21".into();
        }
        let name = format!("Testrezept {}", sysdirs::process::id());

        // nothing is saved without a name
        a.darkroom_run_recipe(Action::Save("  ".into()));
        assert!(a.darkroom.recipes.message.contains("Namen"));

        // save: user recipe with scope film, all film values included
        a.darkroom_run_recipe(Action::Save(name.clone()));
        let pos = a.presets.iter().position(|p| p.name == name && p.scope == Scope::Film).expect("saved");
        assert_eq!(a.darkroom.recipes.selection, Some(Source::Own(pos)));
        let f = a.presets[pos].film_recipe();
        assert!(f.stock == "kodak_trix_400" && f.film_dev == 11.0 && f.paper_matte == 1.5 && f.taking_filter == "orange21");
        // the same name overwrites instead of duplicating
        a.darkroom_run_recipe(Action::Save(name.clone()));
        assert_eq!(a.presets.iter().filter(|p| p.name == name).count(), 1);

        // change the photo, load the recipe: film values come back, other sliders stay
        a.entries[i].settings.exposure = 0.7;
        a.entries[i].settings.film = develop::film::FilmSettings { stock: "ilford_hp5_plus".into(), active: true, ..Default::default() };
        a.darkroom_run_recipe(Action::Load(Source::Own(pos)));
        let s = &a.entries[i].settings;
        assert!(s.film.stock == "kodak_trix_400" && s.film.film_dev == 11.0 && s.film.taking_filter == "orange21");
        assert_eq!(s.exposure, 0.7);

        // load built-in recipes
        a.darkroom_run_recipe(Action::Load(Source::BuiltIn(0)));
        assert!(a.entries[i].settings.film.is_active());
        assert!(a.darkroom.recipes.built_in().len() >= 6);

        // the tab draws (with the delete confirmation) without crashing
        a.darkroom.tool = crate::darkroom_panel::RightTab::Recipes;
        a.darkroom.recipes.selection = Some(Source::Own(pos));
        frame_step(&ctx, &mut a, &mut clock);
        a.darkroom.recipes.delete = Some(pos);
        frame_step(&ctx, &mut a, &mut clock);
        a.darkroom.recipes.delete = None;

        // rename
        let new_preset = format!("{name} neu");
        a.darkroom_run_recipe(Action::Rename(pos, new_preset.clone()));
        assert_eq!(a.presets[pos].name, new_preset);

        // Delete: only user film recipes; presets of other kinds stay untouched
        a.presets.push(Preset { name: "Look-Vorgabe".into(), settings: develop::Settings::default(), scope: Scope::Look, hint: String::new() });
        let look = a.presets.len() - 1;
        a.darkroom_run_recipe(Action::Delete(look));
        assert!(a.presets.iter().any(|p| p.name == "Look-Vorgabe"), "the recipe book does not delete look presets");
        a.presets.pop();
        a.darkroom_run_recipe(Action::Delete(pos));
        assert!(!a.presets.iter().any(|p| p.name == new_preset));
        assert_eq!(a.darkroom.recipes.selection, None);
        assert!(a.tab == Tab::Develop);
    }

    #[test]
    fn mark_changed_survives_reload_and_update_overwrites() {
        use crate::darkroom_layout::LookState;
        if develop::film::films().is_empty() {
            return;
        }
        let (ctx, mut a) = app_with_image("rezeptstand");
        let mut clock = 30.0;
        a.enter_darkroom();
        a.darkroom.test_film("kodak_trix_400");
        frame_step(&ctx, &mut a, &mut clock);
        frame_step(&ctx, &mut a, &mut clock);
        let i = a.current.as_ref().unwrap().index;
        let name = format!("Stand {}", sysdirs::process::id());
        a.darkroom_run_recipe(Action::Save(name.clone()));
        let pos = a.presets.iter().position(|p| p.name == name && p.scope == Scope::Film).expect("saved");

        // applied → exact; changed → "changed"; put back → exact again
        a.entries[i].settings.film.grain = 0.9;
        a.darkroom_run_recipe(Action::Load(Source::Own(pos)));
        assert!(matches!(a.darkroom_look_state(i), LookState::Exact(_)));
        assert!(a.changed_recipe(i).is_none());
        let loaded = a.entries[i].settings.film.clone();
        a.entries[i].settings.film.grain = loaded.grain + 0.3;
        assert_eq!(a.changed_recipe(i).map(|o| o.name), Some(name.clone()));
        a.entries[i].settings.film = loaded;
        assert!(a.changed_recipe(i).is_none());

        // the mark is part of the stored settings: a reload (restart) keeps it
        a.entries[i].settings.film.grain += 0.3;
        let json = serde_json::to_string(&a.entries[i].settings).unwrap();
        assert!(json.contains("lookOrigin"));
        let back: develop::Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.look_origin, a.entries[i].settings.look_origin);

        // update: the recipe takes the film of the photo, the mark is gone, ⌘Z restores the old recipe
        let before = a.presets[pos].film_recipe();
        let wanted = a.entries[i].settings.film.clone();
        a.darkroom_update_recipe(pos);
        assert_eq!(a.presets.iter().filter(|p| p.name == name).count(), 1);
        assert!(a.presets[pos].film_recipe().grain == wanted.grain && a.presets[pos].film_recipe().grain != before.grain);
        assert!(a.changed_recipe(i).is_none());
        a.undo_preset_delete();
        assert_eq!(a.presets[pos].film_recipe(), before);
        assert!(a.changed_recipe(i).is_some());

        // any other choice (a film from the film list) drops the origin
        let applied = crate::film_look::Choice::Film("ilford_hp5_plus".into()).apply(&a.entries[i].settings);
        assert!(applied.look_origin.is_none());
        a.presets.remove(pos);
    }
}
