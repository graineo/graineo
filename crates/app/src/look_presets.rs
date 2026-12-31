//! The section VORGABEN of the fach Look: the presets of the photo as a card below the section LOOK.
//!
//! A preset is a set of slider values (all but noise, white balance and view) that overwrites the photo's own, so it has
//! no strength and no "chosen" state like a look; it stands in a card of its own for that reason. Groups: "Foveon-Spezial"
//! (Sigma photos only) and "Eigene" (the user's presets, `presets.json`). The tiles are those of the recipe book
//! (`recipe_grid`); the view of the fach (large, small, list) and its search field apply to both sections.
//!
//! - "+" in the header: a small field to name the current settings and save them as a preset (↩ saves, Esc closes).
//! - Context menu of an own tile: rename, delete (⌘Z brings a deleted preset back).
//! - Hovering a tile shows the preset in the photo (reported to `hover_preview.rs`); ↑/↓ move to the previous or next
//!   preset after one was clicked, as long as the photo still carries exactly it.
//! - In the darkroom and in Print the card is locked: presets belong to the development.

use eframe::egui;

use develop::Settings;

use crate::film_look::{look_view, LookView};
use crate::{darkroom_recipes::Source, history, hover_preview::HoverSource, lr, presets, recipe_grid, tone_eq_ui, App};

/// Width of a tile in the view "Preview large" and "Preview small".
const TILE_LARGE: f32 = 80.0;
const TILE_SMALL: f32 = 60.0;

/// What the card keeps between frames: the field of "+" and the preset being renamed.
#[derive(Default)]
pub(crate) struct State {
    /// the field for a new preset's name is open
    naming: bool,
    name: String,
    /// the field takes the focus when it opens
    focus: bool,
    /// the own preset being renamed (index) and its new name
    rename: Option<(usize, String)>,
}

/// A click in the context menu of an own tile.
enum MenuAction {
    Rename(usize),
    Delete(usize),
}

impl App {
    /// The card VORGABEN below the look list of the fach Look (called by `profile_browser_ui`).
    pub(crate) fn look_presets_section(&mut self, ui: &mut egui::Ui) {
        let locked = self.area_view().is_area();
        let cur = self.settings().cloned();
        let sigma = self.current.as_ref().is_some_and(|c| c.loaded.facts.is_none());
        let view = look_view();
        let search = self.profile_choice.search.trim().to_lowercase();
        let matches = |name: &str| search.is_empty() || name.to_lowercase().contains(&search);
        // all presets of the library in fixed order (index = `Source::BuiltIn`), without film looks
        let lib: Vec<(&'static str, presets::Preset)> = presets::presets_library().into_iter().flat_map(|c| { let n = c.name; c.presets.into_iter().map(move |p| (n, p)) }).collect();
        let own: Vec<usize> = self.presets.iter().enumerate().filter(|(_, p)| p.scope != presets::Scope::Film).map(|(i, _)| i).collect();
        if view.previews() && !locked {
            self.update_preset_previews(ui.ctx(), sigma);
        }
        // ↑/↓ moves to the previous/next preset after one has been clicked
        let mut apply: Option<Settings> = None;
        self.preset_keys(ui, cur.as_ref(), &mut apply);
        // the preset the photo carries now (for the highlight)
        let active: Option<Source> = cur.as_ref().and_then(|c| {
            let neutral = |p: &presets::Preset| p.scope == presets::Scope::Toning && p.settings.grade_shadows[1] == 0.0 && p.settings.grade_highlights[1] == 0.0 && p.settings.grade_midtones[1] == 0.0;
            lib.iter().position(|(_, p)| !neutral(p) && p.apply(c) == *c).map(Source::BuiltIn)
                .or_else(|| self.presets.iter().position(|p| p.scope != presets::Scope::Film && p.apply(c) == *c).map(Source::Own))
        });
        let mut selected: Option<Source> = None;
        let mut hovered: Option<Source> = None;
        let mut menu: Option<MenuAction> = None;
        let section = crate::sections::Section::local("look-presets", "Vorgaben")
            .card()
            .flush_body()
            .plus(crate::tr("Aktuelle Einstellungen als Vorgabe sichern"))
            .default_open(sigma || !own.is_empty());
        let images = &self.preset_images;
        let choice = &mut self.profile_choice;
        let response = section.show(ui, |ui| {
            lr::locked(ui, locked.then_some(crate::tr("Vorgaben gelten der Entwicklung")), |ui| {
                let mut groups: Vec<&'static str> = Vec::new();
                for (n, _) in &lib {
                    if !groups.contains(n) {
                        groups.push(*n);
                    }
                }
                let mut any = false;
                // the same group head and the same rows as the groups of the look list, at the full width
                for (gi, name) in groups.iter().enumerate() {
                    if *name == "Foveon-Spezial" && !sigma {
                        continue;
                    }
                    let shown = lib.iter().enumerate().filter(|(_, (n, p))| n == name && matches(&crate::tr(&p.name))).map(|(i, _)| i).collect::<Vec<_>>();
                    if shown.is_empty() {
                        continue;
                    }
                    any = true;
                    if choice.group_head(ui, &format!("preset:{name}"), name, shown.len(), true, true, false) {
                        let names: Vec<String> = shown.iter().map(|i| crate::tr(&lib[*i].1.name).to_string()).collect();
                        let picked = Self::preset_tiles(images, ui, view, active, &|e| e.group as usize == gi && matches(&e.name), &names, &shown.iter().map(|i| Source::BuiltIn(*i)).collect::<Vec<_>>(), &mut hovered, &mut menu);
                        selected = selected.or(picked);
                    }
                }
                // the user's own presets: no group while there are none (the "+" of the head is the way to make one)
                let own_shown: Vec<usize> = own.iter().copied().filter(|i| matches(&self.presets[*i].name)).collect();
                if !own_shown.is_empty() {
                    any = true;
                    if choice.group_head(ui, "preset:Eigene", "Eigene", own_shown.len(), true, true, false) {
                        let names: Vec<String> = own_shown.iter().map(|i| self.presets[*i].name.clone()).collect();
                        let picked = Self::preset_tiles(images, ui, view, active, &|e| e.group == 99 && matches(&e.name), &names, &own_shown.iter().map(|i| Source::Own(*i)).collect::<Vec<_>>(), &mut hovered, &mut menu);
                        selected = selected.or(picked);
                    }
                }
                if !any {
                    crate::look_roll::empty_row(ui, "Keine");
                }
            });
        });
        if locked {
            if let Some(plus) = response.plus {
                let r = ui.interact(plus.rect, plus.id, egui::Sense::hover());
                lr::hover_tip(ui, &r, crate::tr("Vorgaben gelten der Entwicklung"));
            }
        }
        if let (Some(plus), false) = (response.plus, locked) {
            if plus.clicked && cur.is_some() {
                self.look_presets.naming = true;
                self.look_presets.focus = true;
            }
            let anchor = ui.interact(plus.rect, plus.id, egui::Sense::click());
            self.preset_name_popup(&anchor);
        }
        self.preset_rename_dialog(ui.ctx());
        // a click applies the preset
        let mut clicked_key: Option<String> = None;
        if let (Some(q), Some(c)) = (selected, cur.as_ref()) {
            let picked = match q {
                Source::BuiltIn(i) => lib.get(i).map(|(n, p)| (format!("{}/{}", n, p.name), p.clone())),
                Source::Own(i) => self.presets.get(i).map(|p| (format!("Eigene/{}", p.name), p.clone())),
            };
            if let Some((key, p)) = picked {
                apply = Some(p.apply(c));
                clicked_key = Some(key);
                crate::recent_picks::note_look(Some(crate::recent_picks::RecentLook::preset(&p.name, matches!(q, Source::BuiltIn(_)))));
                if let Some(i) = self.current.as_ref().map(|c| c.index) {
                    history::hint(i, history::Hint::preset(&p.name));
                }
            }
        }
        // the hovered tile reports its state; the preview itself is `hover_preview.rs`
        let hovered_state: Option<Settings> = match (hovered, cur.as_ref()) {
            (Some(Source::BuiltIn(i)), Some(c)) => lib.get(i).map(|(_, p)| p.apply(c)),
            (Some(Source::Own(i)), Some(c)) => self.presets.get(i).map(|p| p.apply(c)),
            _ => None,
        };
        self.report_hover(HoverSource::Preset, hovered_state);
        match menu {
            Some(MenuAction::Rename(i)) => {
                if let Some(p) = self.presets.get(i) {
                    self.look_presets.rename = Some((i, p.name.clone()));
                }
            }
            Some(MenuAction::Delete(i)) => self.delete_own_preset(i),
            None => {}
        }
        if let Some(k) = clicked_key {
            self.preset_cursor = Some(k);
        }
        if let (Some(s), Some(i)) = (apply, self.current.as_ref().map(|c| c.index)) {
            self.entries[i].settings = s;
            self.end_hover();
        }
    }

    /// The tiles of one group in the view of the fach: previews (large, small) or a plain list. Returns the clicked
    /// preset; the hovered one and a context-menu click go to `hovered` and `menu`.
    #[allow(clippy::too_many_arguments)]
    fn preset_tiles(images: &recipe_grid::Previews, ui: &mut egui::Ui, view: LookView, active: Option<Source>, show: &dyn Fn(&recipe_grid::Entry) -> bool, names: &[String], sources: &[Source], hovered: &mut Option<Source>, menu: &mut Option<MenuAction>) -> Option<Source> {
        let mut context = |ui: &mut egui::Ui, source: Source| {
            let Source::Own(i) = source else { return };
            if lr::menu_item(ui, crate::tr("Umbenennen …"), "", true) {
                *menu = Some(MenuAction::Rename(i));
            }
            if lr::menu_item(ui, crate::tr("Löschen"), "", true) {
                *menu = Some(MenuAction::Delete(i));
            }
        };
        if view.previews() {
            let width = if view == LookView::Large { TILE_LARGE } else { TILE_SMALL };
            return recipe_grid::raster(ui, images, show, active, width, false, hovered, &mut context).map(|(q, _)| q);
        }
        // the list draws no tiles; the photo still previews the hovered preset
        let entries: Vec<crate::look_roll::Entry> = names.iter().map(|n| crate::look_roll::Entry { name: n, film: None, available: true, mono: false, format: None, info: false, tip: None, mode: crate::look_roll::RowMode::Plain, heading: None }).collect();
        let selected = sources.iter().position(|s| Some(*s) == active);
        let mut row_menu = |ui: &mut egui::Ui, i: usize| {
            if let Some(source) = sources.get(i).copied() {
                context(ui, source);
            }
        };
        let r = crate::look_roll::list_menu(ui, &entries, selected, Some(&mut row_menu));
        if let Some(source) = r.hovered.and_then(|i| sources.get(i).copied()) {
            *hovered = Some(source);
        }
        r.clicked.and_then(|i| sources.get(i).copied())
    }

    /// ↑/↓ after a click on a preset: the previous/next one (only while the photo still carries exactly the last one).
    fn preset_keys(&mut self, ui: &egui::Ui, cur: Option<&Settings>, apply: &mut Option<Settings>) {
        let all: Vec<(String, presets::Preset)> = presets::presets_library()
            .into_iter()
            .flat_map(|c| c.presets.into_iter().map(move |p| (format!("{}/{}", c.name, p.name), p)))
            .chain(self.presets.iter().filter(|p| p.scope != presets::Scope::Film).map(|p| (format!("Eigene/{}", p.name), p.clone())))
            .collect();
        let typing = ui.ctx().egui_wants_keyboard_input() || tone_eq_ui::keyboard_focus(ui.ctx()) || crate::detail_graph::keyboard_focus(ui.ctx());
        let (Some(key), false, false) = (self.preset_cursor.clone(), typing, self.grid) else { return };
        let (up, down) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown)));
        if !(up || down) {
            return;
        }
        let still = |pos: usize| cur.is_some_and(|c| all[pos].1.apply(c) == *c);
        let Some(pos) = all.iter().position(|(k, _)| *k == key).filter(|&p| still(p)) else { return };
        let next = if down { (pos + 1).min(all.len() - 1) } else { pos.saturating_sub(1) };
        if next == pos {
            return;
        }
        if let Some(c) = cur {
            *apply = Some(all[next].1.apply(c));
            if let Some(i) = self.current.as_ref().map(|c| c.index) {
                history::hint(i, history::Hint::preset(&all[next].1.name));
            }
        }
        self.preset_cursor = Some(all[next].0.clone());
    }

    /// The small field of "+": the name of the new preset (↩ saves the current settings under it, Esc closes).
    fn preset_name_popup(&mut self, anchor: &egui::Response) {
        if !self.look_presets.naming {
            return;
        }
        let mut open = true;
        let mut save = false;
        let mut escape = false;
        let can_save = self.current.is_some();
        egui::Popup::from_response(anchor)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::BOTTOM_END)
            .width(220.0)
            .show(|ui| {
                ui.set_min_width(200.0);
                ui.label(egui::RichText::new(crate::tr("Neue Vorgabe").to_uppercase()).small().color(lr::SUBHEAD_LABEL()));
                let edit = lr::edit_field(ui, egui::TextEdit::singleline(&mut self.look_presets.name).desired_width(ui.available_width()));
                if std::mem::take(&mut self.look_presets.focus) {
                    edit.request_focus();
                }
                save = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.label(egui::RichText::new(crate::tr("↩ sichern · Esc")).small().color(lr::TEXT_DIM()));
                escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        open &= !escape;
        if save && can_save && !self.look_presets.name.trim().is_empty() {
            if let Some(s) = self.settings().cloned() {
                self.presets.push(presets::Preset {
                    name: self.look_presets.name.trim().to_string(),
                    settings: presets::own_preset_settings(&s),
                    scope: presets::Scope::Look,
                    hint: crate::tr("Eigene Vorgabe").into(),
                });
                presets::save(&self.presets);
                self.look_presets.name.clear();
                open = false;
            }
        }
        self.look_presets.naming = open;
    }

    /// "Umbenennen …" of an own preset: a small dialog with the name.
    fn preset_rename_dialog(&mut self, ctx: &egui::Context) {
        let Some((index, mut name)) = self.look_presets.rename.clone() else { return };
        if index >= self.presets.len() {
            self.look_presets.rename = None;
            return;
        }
        let ok = !name.trim().is_empty();
        let answer = crate::dialog::show(ctx, "preset-rename", crate::tr("Vorgabe umbenennen"), crate::dialog::WIDTH, |ui| { crate::dialog::input(ui, crate::tr("Name"), &mut name); }, crate::dialog::Buttons::confirm(crate::tr("Umbenennen"), ok));
        match answer {
            crate::dialog::Answer::Open => self.look_presets.rename = Some((index, name)),
            crate::dialog::Answer::Cancel => self.look_presets.rename = None,
            crate::dialog::Answer::Primary => {
                crate::recent_picks::preset_renamed(&self.presets[index].name, Some(name.trim()));
                self.presets[index].name = name.trim().to_string();
                presets::save(&self.presets);
                self.look_presets.rename = None;
            }
        }
    }
}
