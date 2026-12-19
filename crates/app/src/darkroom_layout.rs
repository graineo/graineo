//! Darkroom layout: the bar below the image, and how the film settings relate to the saved recipes (the state line of the
//! fach ABZUG).

use eframe::egui;
use egui::Color32;

use develop::film::FilmSettings;
use develop::settings::LookOrigin;

use crate::darkroom_recipes::Action;
use crate::presets::Scope;
use crate::{dialog, lr, App};

/// How the current film settings relate to the saved recipes.
#[derive(Clone, PartialEq, Debug)]
pub enum LookState {
    NoFilm,
    Exact(LookOrigin),
    Changed(LookOrigin),
    Combination,
}

/// Name of a recipe as shown (built-in names are translation keys, user names stay as entered).
pub fn origin_display(o: &LookOrigin) -> String {
    if o.built_in { crate::tr(&o.name).to_string() } else { o.name.clone() }
}

/// `looks`: (recipe, settings); `applied`: the recipe the photo's film came from (stored with its settings).
pub fn look_state(current: &FilmSettings, looks: &[(LookOrigin, FilmSettings)], applied: Option<&LookOrigin>) -> LookState {
    if !current.is_active() {
        return LookState::NoFilm;
    }
    if let Some((o, _)) = looks.iter().find(|(o, f)| f == current && applied == Some(o)).or_else(|| looks.iter().find(|(_, f)| f == current)) {
        return LookState::Exact(o.clone());
    }
    match applied.filter(|a| looks.iter().any(|(o, _)| o == *a)) {
        Some(a) => LookState::Changed(a.clone()),
        None => LookState::Combination,
    }
}

/// The recipe the film came from while the film differs from it: the rule behind every mark "changed".
pub fn changed_of(current: &FilmSettings, applied: Option<&LookOrigin>, looks: &[(LookOrigin, FilmSettings)]) -> Option<LookOrigin> {
    match look_state(current, looks, applied) {
        LookState::Changed(o) => Some(o),
        _ => None,
    }
}

/// A name no film look uses yet (saving never overwrites).
pub fn unique_name(wanted: &str, taken: &[String]) -> String {
    let wanted = wanted.trim();
    if !taken.iter().any(|t| t == wanted) {
        return wanted.to_string();
    }
    (2..).map(|n| format!("{wanted} {n}")).find(|c| !taken.contains(c)).unwrap_or_else(|| wanted.to_string())
}

/// Short film and paper name for the handle and the suggested look name.
fn combination_parts(f: &FilmSettings) -> (String, Option<String>, Option<String>) {
    let stock = develop::film::stock(&f.stock);
    let film = stock.map_or_else(|| f.stock.clone(), |s| crate::darkroom::short_name(&s.name));
    let paper_id = f.paper.clone().or_else(|| stock.and_then(|s| s.default_paper.clone()));
    let paper = paper_id.as_deref().and_then(develop::film::stock).map(|p| crate::darkroom_strip::paper_short(&p.name));
    let grade = (paper.is_some() && f.paper_grade >= 0.0).then(|| format!("{} {}", crate::tr("Grad"), f.paper_grade));
    (film, paper, grade)
}


impl App {
    fn look_list(&mut self) -> Vec<(LookOrigin, FilmSettings)> {
        let mut looks: Vec<(LookOrigin, FilmSettings)> = self.presets.iter().filter(|p| p.scope == Scope::Film).map(|p| (LookOrigin { name: p.name.clone(), built_in: false }, p.film_recipe())).collect();
        looks.extend(self.darkroom.recipes.built_in().iter().map(|p| (LookOrigin { name: p.name.clone(), built_in: true }, p.film_recipe())));
        looks
    }

    pub(crate) fn darkroom_look_state(&mut self, index: usize) -> LookState {
        let film = self.entries[index].settings.film.clone();
        let looks = self.look_list();
        let applied = self.entries[index].settings.look_origin.clone();
        look_state(&film, &looks, applied.as_ref())
    }

    /// The recipe the film of this photo came from while the film differs from it ("changed"), for the mark in the
    /// fach ABZUG and in the lists of recipes and looks: one rule for all of them.
    pub(crate) fn changed_recipe(&mut self, index: usize) -> Option<LookOrigin> {
        let looks = self.look_list();
        changed_of(&self.entries[index].settings.film, self.entries[index].settings.look_origin.as_ref(), &looks)
    }

    /// The state line in the head of the fach ABZUG: the recipe applied to the photo, or film and paper.
    pub(crate) fn darkroom_recipe_state_text(&self, index: usize, state: &LookState) -> String {
        match state {
            LookState::NoFilm => crate::tr("Ohne Film").to_string(),
            LookState::Exact(o) | LookState::Changed(o) => origin_display(o),
            LookState::Combination => {
                let (film, paper, grade) = combination_parts(&self.entries[index].settings.film);
                [Some(film), paper, grade].into_iter().flatten().collect::<Vec<_>>().join(" · ")
            }
        }
    }

    /// Width of the darkroom group in the bar below the image (measured from its parts).
    pub(crate) fn darkroom_tools_width(&self, ui: &egui::Ui) -> f32 {
        let comparing = self.darkroom.compare.mode != crate::darkroom_compare::Mode::Off;
        let mut w = 6.0 * (26.0 + 3.0);
        if comparing {
            w += 80.0;
        }
        if self.darkroom.grain_check && self.zoom > 1.001 {
            w += ui.painter().layout_no_wrap("Ausschnitt 00,00 mm".to_string(), egui::TextStyle::Small.resolve(ui.style()), lr::TEXT()).size().x + 3.0;
        }
        w
    }

    /// Darkroom switches in the bar below the image (the common elements are those of Develop).
    pub(crate) fn darkroom_tools(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 3.0;
        if self.darkroom.compare.mode != crate::darkroom_compare::Mode::Off {
            let label = if self.darkroom.compare.mode == crate::darkroom_compare::Mode::AB { crate::tr("A | B") } else { crate::tr("OHNE FILM") };
            ui.menu_button(label, |ui| self.darkroom_compare_actions(ui));
        }
        if let Some(index) = self.current.as_ref().map(|c| c.index) {
            let f = &mut self.entries[index].settings.film;
            if lr::icon_button_hint(ui, lr::Icon::Film, f.negative, crate::tr("Negativ: den Film selbst zeigen statt des Abzugs")) {
                f.negative = !f.negative;
            }
        }
        if lr::icon_button_hint(ui, lr::Icon::ImageSquare, self.darkroom.on_paper, crate::tr("Auf Papier: das Foto mit Papierrand zeigen")) {
            self.darkroom.on_paper = !self.darkroom.on_paper;
        }
        if lr::icon_button_hint(ui, lr::Icon::CircleHalf, self.darkroom.zones.an, crate::tr("Zonen: Helligkeitsverteilung des Bildes (Zonensystem)")) {
            self.darkroom.zones.an = !self.darkroom.zones.an;
            self.rendered_for = None;
        }
        if lr::icon_button_hint(ui, lr::Icon::Target, self.darkroom.grain_check, crate::tr("Korn prüfen: Korn beim Vergrößern neu berechnen")) {
            self.darkroom.grain_check = !self.darkroom.grain_check;
        }
        if crate::web_limits::greyed(ui, crate::web_limits::Feature::VirtualCopy, |ui| lr::icon_button_hint(ui, lr::Icon::CopySimple, false, &lr::with_shortcut("Neue virtuelle Kopie, um einen anderen Film auszuprobieren", "virtual_copy"))) {
            self.create_virtual_copy(None);
        }
        self.darkroom_loupe_info(ui);
    }

    /// The darkroom switches as rows of the menu "MEHR".
    pub(crate) fn darkroom_tools_menu(&mut self, ui: &mut egui::Ui, item: &dyn Fn(&mut egui::Ui, Option<lr::Icon>, Option<Color32>, &str, &str, bool) -> bool) {
        if let Some(index) = self.current.as_ref().map(|c| c.index) {
            let on = self.entries[index].settings.film.negative;
            if item(ui, Some(lr::Icon::Film), None, crate::tr("Negativ"), "", on) {
                self.entries[index].settings.film.negative = !on;
            }
        }
        if item(ui, Some(lr::Icon::ImageSquare), None, crate::tr("Auf Papier"), "", self.darkroom.on_paper) {
            self.darkroom.on_paper = !self.darkroom.on_paper;
        }
        if item(ui, Some(lr::Icon::CircleHalf), None, crate::tr("Zonen"), "", self.darkroom.zones.an) {
            self.darkroom.zones.an = !self.darkroom.zones.an;
            self.rendered_for = None;
        }
        if item(ui, Some(lr::Icon::Target), None, crate::tr("Korn prüfen"), "", self.darkroom.grain_check) {
            self.darkroom.grain_check = !self.darkroom.grain_check;
        }
        if item(ui, Some(lr::Icon::CopySimple), None, crate::tr("Neue Kopie"), &crate::shortcuts::display("virtual_copy"), false) {
            self.create_virtual_copy(None);
        }
    }

    pub(crate) fn darkroom_suggested_name(&self, index: usize, state: &LookState) -> String {
        if let LookState::Changed(n) = state {
            return crate::trf!("{name} Kopie", name = origin_display(n));
        }
        let (film, paper, _) = combination_parts(&self.entries[index].settings.film);
        [Some(film), paper].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }


    /// Name dialog of "Als Rezept sichern …" (shown from the frame end, above everything).
    pub(crate) fn darkroom_save_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut name) = self.darkroom.recipes.save_name.take() else { return };
        let ok = !name.trim().is_empty();
        let answer = dialog::show(
            ctx,
            "dk-filmlook-speichern",
            crate::tr("Als Rezept speichern"),
            420.0,
            |ui| {
                let field = crate::lr::edit_field(ui, egui::TextEdit::singleline(&mut name).desired_width(380.0).hint_text(crate::tr("Name des Rezepts")));
                // typing starts at once; a button the user moved to (Tab) keeps its focus
                if !field.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    field.request_focus();
                }
            },
            dialog::Buttons::confirm(crate::tr("Speichern"), ok),
        );
        match answer {
            dialog::Answer::Primary if ok => self.darkroom_save_new(&name),
            dialog::Answer::Cancel => {}
            _ => self.darkroom.recipes.save_name = Some(name),
        }
    }

    /// Saves a new film look (never overwrites) and marks it as applied to the photo.
    pub(crate) fn darkroom_save_new(&mut self, wanted: &str) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let taken: Vec<String> = self.look_list().into_iter().map(|l| origin_display(&l.0)).collect();
        let name = unique_name(wanted, &taken);
        self.darkroom_run_recipe(Action::Save(name.clone()));
        self.entries[index].settings.look_origin = Some(LookOrigin { name, built_in: false });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(name: &str) -> LookOrigin {
        LookOrigin { name: name.into(), built_in: false }
    }

    fn look(stock: &str) -> FilmSettings {
        FilmSettings { active: true, stock: stock.into(), ..Default::default() }
    }

    #[test]
    fn recognizes_exact_changed_and_none() {
        let looks = vec![(own("A"), look("kodak_trix_400")), (own("B"), look("ilford_hp5_plus"))];
        assert_eq!(look_state(&look("kodak_trix_400"), &looks, None), LookState::Exact(own("A")));
        let mut changed = look("kodak_trix_400");
        changed.grain = 0.2;
        assert_eq!(look_state(&changed, &looks, Some(&own("A"))), LookState::Changed(own("A")));
        assert_eq!(look_state(&changed, &looks, None), LookState::Combination);
        assert_eq!(look_state(&FilmSettings::default(), &looks, None), LookState::NoFilm);
        // the same settings under two names: the applied one wins
        let two = vec![(own("A"), look("kodak_trix_400")), (own("C"), look("kodak_trix_400"))];
        assert_eq!(look_state(&look("kodak_trix_400"), &two, Some(&own("C"))), LookState::Exact(own("C")));
    }

    #[test]
    fn saving_never_reuses_a_name() {
        let taken = vec!["X".to_string(), "X 2".to_string()];
        assert_eq!(unique_name("Y", &taken), "Y");
        assert_eq!(unique_name("X", &taken), "X 3");
    }
}
