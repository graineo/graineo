//! The darkroom's panels:
//!
//! - **Left**: the rail of the area (home fach, library, Look, tasks; `left_host.rs`) and, beside it, the fach chosen
//!   there. The home fach FILMLABOR holds the film (mode, film list, development, grain, tint, taking filter,
//!   advanced); the other fächer are the global trays (Look, Import, Export, Activity).
//! - **Right**: one fach ABZUG without a rail: the histogram of the print fixed on top, then the tabs Paper
//!   (paper, grade, exposure with the test strip, border), Dodge (dodging and burning) and Recipes.
//!
//! Both fächer are fixed cards (`area_tray`), nothing in them is moved or detached. They hold what the area's rail and
//! trays held before (the tools Negative, Print and Dodge); the calculations behind are unchanged.

use std::collections::HashMap;

/// Room the film mode menu and the segments above it leave at the right edge of the fach (one edge for both).
const FILM_MENU_MARGIN: f32 = 8.0;

use develop::film::{self, FilmSettings};
use eframe::egui;
use egui::Rect;

use crate::area_tray::{AreaTray, PartOptions, Parts, Tab};
use crate::darkroom::{set_film, short_name};
use crate::darkroom_film_list as film_list;
use crate::film_look;
use crate::panel_zones::{self as zones, Side};
use crate::{film_groups, lr, App};

/// A tab of the right fach ABZUG.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum RightTab {
    /// paper, grade and paper tone, print exposure with the test strip, border and frame
    #[default]
    Paper,
    /// dodge and burn
    Dodge,
    /// the recipe book
    Recipes,
}

impl RightTab {
    pub const ALL: [RightTab; 3] = [RightTab::Paper, RightTab::Dodge, RightTab::Recipes];

    /// The tabs as the frame draws them (German names, symbols for narrow fächer).
    const TABS: [Tab; 3] = [Tab { name: "Papier", icon: lr::Icon::Image }, Tab { name: "Abwedeln", icon: lr::Icon::PaintBrush }, Tab { name: "Rezepte", icon: lr::Icon::Drop }];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    fn from_index(i: usize) -> RightTab {
        Self::ALL.get(i).copied().unwrap_or_default()
    }

    /// Test hook value (`GRAINEO_DARKROOM_TOOL`); `negative` is the left fach, handled by the caller.
    pub fn from_key(k: &str) -> Option<RightTab> {
        match k {
            "print" | "paper" | "border" => Some(RightTab::Paper),
            "dodge" => Some(RightTab::Dodge),
            "recipes" => Some(RightTab::Recipes),
            _ => None,
        }
    }
}

/// Entries of the menu ⋮ of the left fach.
const LEFT_MENU: [&str; 2] = ["Film zurücksetzen", "Alles zurücksetzen"];
/// Entries of the menu ⋮ of the right fach (the histogram entry is one of two, see [`right_menu`]).
const RIGHT_MENU_SHOWN: [&str; 7] = ["Als Rezept sichern …", "Rezepte verwalten …", "Rezept importieren …", "Kontaktbogen …", "Als LUT sichern …", "Histogramm ausblenden", "Abzug zurücksetzen"];
const RIGHT_MENU_HIDDEN: [&str; 7] = ["Als Rezept sichern …", "Rezepte verwalten …", "Rezept importieren …", "Kontaktbogen …", "Als LUT sichern …", "Histogramm zeigen", "Abzug zurücksetzen"];

fn right_menu(histogram_hidden: bool) -> &'static [&'static str] {
    if histogram_hidden { &RIGHT_MENU_HIDDEN } else { &RIGHT_MENU_SHOWN }
}

impl App {
    /// The right fach is open?
    pub(crate) fn darkroom_right_shown(&self) -> bool {
        !self.darkroom.right_closed
    }

    /// Is the histogram of the print hidden (menu ⋮ of the right fach, remembered)?
    fn darkroom_histogram_hidden(&mut self) -> bool {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_DARKROOM_HIST").as_deref() == Ok("0") {
            return true;
        }
        *self.darkroom.hist_hidden.get_or_insert_with(|| library::settings::value("darkroomHistogramHidden").as_bool().unwrap_or(false))
    }

    /// The darkroom's side panels: on the right the fach ABZUG, on the left the rail and the fach beside it. Called where
    /// the panels of Develop are laid out, after the widths were fitted.
    pub(crate) fn darkroom_panels(&mut self, ui: &mut egui::Ui, bottom_gap: i8) {
        let ctx = ui.ctx().clone();
        let prev = self.darkroom.column_rects;
        let left_open = lr::slide(&ctx, "dk-left", !self.darkroom.image_only && self.darkroom_left_open) >= 0.999;
        if let Some(r) = prev[0].filter(|_| left_open) {
            let cap = self.panel_cap(&ctx, crate::panel_width::Panel::Left);
            let y = egui::Rangef::new(r.top(), r.bottom() - bottom_gap as f32);
            self.panel_now.left = crate::panel_width::grip(&ctx, crate::panel_width::Panel::Left, r.left(), 1.0, y, &mut self.panel_widths.left, self.panel_now.left, cap);
        }
        let right_open = lr::slide(&ctx, "dk-right", !self.darkroom.image_only && !self.darkroom.right_closed) >= 0.999;
        if let Some(r) = prev[1].filter(|_| right_open) {
            // the width is Develop's (`Panel::Right` is one width for all areas): ⇧D changes nothing in the centre
            let cap = self.panel_cap(&ctx, crate::panel_width::Panel::Right);
            let y = egui::Rangef::new(r.top(), r.bottom() - bottom_gap as f32);
            self.panel_now.right = crate::panel_width::grip(&ctx, crate::panel_width::Panel::Right, r.right(), -1.0, y, &mut self.panel_widths.right, self.panel_now.right, cap);
        }
        let (left_w, right_w) = (self.panel_now.left, self.panel_now.right);
        self.darkroom.column_rects = [None, None];
        // right first: the fach ABZUG without a rail
        if !self.darkroom.image_only {
            let t = lr::slide(&ctx, "dk-right", !self.darkroom.right_closed);
            if t > 0.001 {
                let outer = egui::Margin { left: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
                let r = egui::Panel::right("dk-rechts").show_separator_line(false).resizable(false).exact_size(right_w * t + lr::GAP).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                    let full = ui.available_rect_before_wrap();
                    ui.allocate_rect(full, egui::Sense::hover());
                    if t >= 0.999 {
                        let inner = Rect::from_min_max(egui::pos2(full.left() + lr::GAP, full.top()), full.max);
                        ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| self.darkroom_print_fach(ui));
                    }
                }).response.rect;
                crate::layout_probe::note("right", r);
                self.darkroom.column_rects[1] = Some(r);
            }
        }
        // left: the rail, beside it the fach
        if !self.darkroom.image_only {
            self.left_rail_panel(ui, bottom_gap);
            // a rail click can change the home fach during this frame
            zones::set_left_home_tray(self.placement.view(self.area_view()).left_tool().is_some());
            let t_left = lr::slide(&ctx, "dk-left", self.darkroom_left_open);
            if t_left > 0.001 {
                let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
                let r = egui::Panel::left("dk-links").show_separator_line(false).resizable(false).exact_size((left_w + lr::GAP) * t_left).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    lr::slid(ui, egui::vec2(left_w, 0.0), true, |ui| self.darkroom_left_fach(ui));
                }).response.rect;
                crate::layout_probe::note("fach", r);
                self.darkroom.column_rects[0] = Some(r);
            }
        }
    }

    /// A global fach (Look, History …) beside the rail of the darkroom or the merge area.
    pub(crate) fn area_global_fach(&mut self, ui: &mut egui::Ui, tool: crate::workspace::ToolTab) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, egui::Sense::hover());
        let parts = zones::layout(ui.ctx(), Side::Left, full);
        for (i, z) in parts.iter().enumerate().skip(1) {
            zones::zone_surface(ui, Side::Left, i, *z);
        }
        zones::register(Side::Left, 0, parts[0], parts[0], ui.layer_id());
        let mut actions = Vec::new();
        ui.scope_builder(egui::UiBuilder::new().max_rect(parts[0]).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            actions = lr::bounded(ui, |ui| self.tool_tray(ui, Side::Left, tool));
        });
        self.library_actions(actions);
    }

    /// The fach beside the rail: the home fach FILMLABOR, or the global tray chosen in the rail.
    fn darkroom_left_fach(&mut self, ui: &mut egui::Ui) {
        // 1.7: while a folder is viewed (⌘O) its block stands as a surface of its own above the fach
        if self.lib.open_viewed_folder().is_some() {
            // the same card as in Photos (left_host.rs), with the scroll bar's band (right) left free, so the left edge of the
            // cards is the same in every area
            let available = ui.available_rect_before_wrap();
            let rect = Rect::from_min_max(available.min, egui::pos2((available.right() - lr::SCROLL_BAND).max(available.left()), available.bottom()));
            let mut card_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
            crate::sections::card::column(&mut card_ui, |ui| self.lib.open_folder_block(ui));
            ui.advance_cursor_after_rect(card_ui.min_rect());
            ui.add_space(crate::sections::card::gap());
        }
        match self.placement.view(self.area_view()).left_tool() {
            Some(tool) => self.area_global_fach(ui, tool),
            None => {
                let full = ui.available_rect_before_wrap();
                ui.allocate_rect(full, egui::Sense::hover());
                ui.scope_builder(egui::UiBuilder::new().max_rect(full).layout(egui::Layout::top_down(egui::Align::Min)), |ui| self.darkroom_home(ui));
            }
        }
    }

    /// The home fach FILMLABOR: mode, film, then the parts of the negative (development, grain, tint, taking filter,
    /// advanced). No tabs.
    fn darkroom_home(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        self.darkroom_test_hooks(ui, index);
        let f = &self.entries[index].settings.film;
        let name = if f.is_active() { film::stock(&f.stock).map_or_else(|| f.stock.clone(), |s| short_name(&s.name)) } else { crate::tr("Ohne Film").to_string() };
                let mut tab = 0usize;
        let scroll = crate::scroll_hold::first_offset(ui, "darkroom", self.entries[index].settings.film.is_active());
        let out = AreaTray::new("darkroom", "Filmlabor", &[]).state(name, false).menu(&LEFT_MENU).side(Side::Left).scroll_to(scroll)
            .show_with(ui, &mut tab, self, |_, _| {}, None, |ui, _, parts, app| app.darkroom_home_body(ui, parts, index));
        match out.menu {
            Some(0) => {
                let (d, f) = (FilmSettings::default(), &mut self.entries[index].settings.film);
                (f.film_dev, f.push, f.film_gamma, f.exposure) = (d.film_dev, d.push, d.film_gamma, d.exposure);
                (f.grain, f.grain_size, f.grain_model, f.halation, f.format_mm) = (d.grain, d.grain_size, d.grain_model.clone(), d.halation, d.format_mm);
                (f.green_tune, f.blue_tune, f.taking_filter, f.taking_filter_amount) = (d.green_tune, d.blue_tune, d.taking_filter.clone(), d.taking_filter_amount);
            }
            Some(1) => {
                let f = &mut self.entries[index].settings.film;
                let kept = (f.active, f.stock.clone(), f.look_datasheet, f.negative);
                *f = FilmSettings::default();
                (f.active, f.stock, f.look_datasheet, f.negative) = kept;
            }
            _ => {}
        }
    }

    fn darkroom_home_body(&mut self, ui: &mut egui::Ui, parts: &Parts, index: usize) {
        self.darkroom_film_block(ui, index);
        self.darkroom_open_parts_hook(parts);
        if self.entries[index].settings.film.is_active() {
            ui.add_space(4.0);
            self.darkroom_film_parts(ui, parts, index);
        }
    }

    /// Test hook `GRAINEO_DARKROOM_OPEN=<part key>,…`: opens these parts once (both fächer).
    fn darkroom_open_parts_hook(&mut self, parts: &Parts) {
        if let Some(keys) = self.darkroom.test_open.take() {
            for key in keys {
                crate::sections::runtime::set_open(&parts.memory_key(&key), true);
            }
        }
    }

    /// The fach ABZUG: the histogram of the print fixed on top, the tabs below it.
    fn darkroom_print_fach(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        self.darkroom_test_hooks(ui, index);
        let state = self.darkroom_look_state(index);
        let text = self.darkroom_recipe_state_text(index, &state);
        let modified = matches!(state, crate::darkroom_layout::LookState::Changed(_));
        let hidden = self.darkroom_histogram_hidden();
        let mut tab = self.darkroom.tool.index();
        let scroll = if std::mem::take(&mut self.darkroom.test_scroll_border) { Some(100_000.0) } else { crate::scroll_hold::first_offset(ui, "darkroom-right", true) };
        let mut tray = AreaTray::new("darkroom", "Abzug", &RightTab::TABS).state(text, modified).menu(right_menu(hidden)).head_button(crate::lr::Icon::Plus, "Als Rezept sichern", self.entries[index].settings.film.is_active()).side(Side::Right).scroll_to(scroll);
        if !hidden {
            tray = tray.top_block();
        }
        let out = tray
            .show_with(ui, &mut tab, self, |ui, app| {
                if !hidden {
                    ui.add_space(2.0);
                    app.darkroom_histogram(ui);
                }
            }, None, |ui, tab, parts, app| app.darkroom_print_body(ui, RightTab::from_index(tab), parts, index));
        let before = self.darkroom.tool;
        self.darkroom.tool = RightTab::from_index(tab);
        if before == RightTab::Dodge && self.darkroom.tool != RightTab::Dodge {
            // the brush belongs to the tab: a tab change ends it
            crate::masks_ui::finish(ui.ctx());
        }
        if self.darkroom.tool != RightTab::Recipes {
            // the hover preview of a recipe belongs to its tab
            self.darkroom_end_look_hover();
        }
        if out.action {
            self.darkroom_save_recipe_dialog(index);
        }
        match out.menu {
            Some(0) if self.entries[index].settings.film.is_active() => self.darkroom_save_recipe_dialog(index),
            // the recipe book is the tab Rezepte (rename, export and delete are in its rows)
            Some(1) => self.darkroom.tool = RightTab::Recipes,
            Some(2) => self.darkroom_recipe_import(ui.ctx()),
            Some(3) => self.open_contact_print(),
            Some(4) => self.darkroom_lut_open(),
            Some(5) => {
                self.darkroom.hist_hidden = Some(!hidden);
                library::settings::set("darkroomHistogramHidden", serde_json::json!(!hidden));
            }
            Some(6) => {
                let (d, f) = (FilmSettings::default(), &mut self.entries[index].settings.film);
                f.paper = d.paper.clone();
                (f.paper_grade, f.paper_gamma, f.paper_tone, f.paper_matte) = (d.paper_grade, d.paper_gamma, d.paper_tone, d.paper_matte);
                (f.print_exposure, f.print_warmth, f.print_tint) = (d.print_exposure, d.print_warmth, d.print_tint);
                (f.print_border, f.print_border_bottom, f.film_border, f.film_strip, f.paper_white) = (d.print_border, d.print_border_bottom, d.film_border, d.film_strip, d.paper_white);
            }
            _ => {}
        }
    }

    fn darkroom_print_body(&mut self, ui: &mut egui::Ui, tab: RightTab, parts: &Parts, index: usize) {
        self.darkroom_open_parts_hook(parts);
        match tab {
            RightTab::Paper => self.darkroom_paper_tab(ui, parts, index),
            RightTab::Dodge => self.darkroom_dodge_panel(ui, index, parts),
            RightTab::Recipes => self.darkroom_recipes_tab(ui, index, parts),
        }
    }

    /// Tab Paper: paper, grade and tone, print exposure with the test strip, border. Without a film a single row says
    /// where to choose one.
    fn darkroom_paper_tab(&mut self, ui: &mut egui::Ui, parts: &Parts, index: usize) {
        if !self.entries[index].settings.film.is_active() {
            if lr::secondary_button_full(ui, None, "Film wählen").clicked() {
                self.darkroom_left_open = true;
                self.placement.view_mut(self.area_view()).select_library();
            }
            return;
        }
        self.darkroom_paper_part(ui, parts, index);
        let s = &self.entries[index].settings;
        if let Some(fi) = film::stock(&s.film.stock).cloned().filter(|fi| !fi.positive && !s.film.negative) {
            self.darkroom_paper_sliders(ui, parts, index, &fi);
        }
        self.darkroom_print_part(ui, parts, index);
        self.darkroom_border_sliders(ui, parts, index);
    }

    /// The film block of the home fach: the mode (off, data sheet, tuned) and the film. With a film one row stands for
    /// it (a click opens the list); without one the list of the groups stands open.
    fn darkroom_film_block(&mut self, ui: &mut egui::Ui, index: usize) {
        let f = self.entries[index].settings.film.clone();
        let was_active = f.is_active();
        let current_id = was_active.then(|| f.stock.clone());
        let current_group = current_id.as_deref().and_then(film_groups::group_of);
        let subs: HashMap<String, String> = film::films().iter().map(|f| (f.id.clone(), self.darkroom.subtitle(f))).collect();
        let thumbs = self.film_previews_request(ui, &[], &[]);
        let mut mode = if !was_active { 0u8 } else if f.look_datasheet { 1 } else { 2 };
        let mut visible: Vec<String> = Vec::new();
        let mut open_films: Vec<String> = Vec::new();
        let (mut hover, mut pick, mut info, mut toggle) = (None::<String>, None::<String>, None::<String>, None::<&str>);
        let groups = self.darkroom.film_groups.get().clone();
        let modes = [(0u8, crate::tr("Aus")), (1, crate::tr("Datenblatt")), (2, crate::tr("Abgestimmt"))];
        // narrow fach or long names (other languages): the three modes are a menu instead of three cramped segments
        let font = egui::TextStyle::Button.resolve(ui.style());
        let segments_w: f32 = modes.iter().map(|m| ui.painter().layout_no_wrap(m.1.to_string(), font.clone(), lr::TEXT()).size().x + 2.0 * 10.0).sum();
        let mode_changed = if ui.available_width() < 230.0 || segments_w > ui.available_width() - FILM_MENU_MARGIN {
            let before = mode;
            let shown = modes.iter().find(|m| m.0 == mode).map_or("", |m| m.1);
            lr::combo("dk-mode").width(ui.available_width() - FILM_MENU_MARGIN).selected_text(shown).show_ui(ui, |ui| {
                for (v, name) in modes {
                    ui.selectable_value(&mut mode, v, name);
                }
            });
            mode != before
        } else {
            // same width as the list menu below
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width() - FILM_MENU_MARGIN);
                lr::segmented_full(ui, &mut mode, &modes)
            }).inner
        };
        ui.add_space(6.0);
        crate::darkroom::film_data_missing_hint(ui);
        let collapsed = was_active && !self.darkroom.film_open;
        let mut open_list = false;
        let view = film_look::ViewSlot::DarkroomFilm.get();
        let cx = film_list::Context { view, subs: &subs, thumbs: &thumbs, current: current_id.as_deref() };
        if collapsed {
            if let Some(stock) = current_id.as_deref().and_then(film::stock) {
                let hit = film_list::show(ui, "current", &[stock], &cx);
                visible.extend(hit.visible);
                open_list = hit.pick.is_some();
                info = hit.info;
            }
        } else {
            film_look::LookView::chooser(ui, film_look::ViewSlot::DarkroomFilm, "dk-film-view");
            ui.add_space(4.0);
            for (cat, key, title) in film_groups::GROUPS {
                let films: Vec<&film::StockInfo> = film::films().iter().filter(|f| f.category == cat).collect();
                if films.is_empty() {
                    continue;
                }
                let open = groups.is_open(key, current_group);
                if film_groups::head(ui, key, &film_groups::head_text(title, films.len()), open, true, false) {
                    toggle = Some(key);
                }
                if !open {
                    continue;
                }
                lr::fold_body(ui, lr::FOLD_INDENT, |ui| {
                    open_films.extend(films.iter().map(|f| f.id.clone()));
                    let hit = film_list::show(ui, key, &films, &cx);
                    visible.extend(hit.visible);
                    pick = pick.take().or(hit.pick);
                    hover = hover.take().or(hit.hover);
                    info = info.take().or(hit.info);
                });
            }
        }
        if let Some(key) = toggle {
            self.darkroom.film_groups.toggle(key, current_group);
        }
        if open_list {
            self.darkroom.film_open = true;
        }
        if mode_changed {
            let f = &mut self.entries[index].settings.film;
            if mode == 0 {
                f.active = false;
            } else {
                if f.stock.is_empty() {
                    if let Some(first) = film::films().first() {
                        f.stock = first.id.clone();
                    }
                }
                f.active = true;
                f.look_datasheet = mode == 1;
            }
        }
        // visible rows first, then the other films of the open groups quietly (closed groups cost nothing)
        // previews only exist in the tile views; the list view asks for none (no preview jobs)
        if view.previews() {
            self.film_previews_request(ui, &visible, &open_films);
        }
        self.darkroom_film_hover(index, hover.filter(|_| pick.is_none()));
        if let Some(w) = pick {
            set_film(&mut self.entries[index].settings, Some(w));
            self.darkroom.film_open = false;
        }
        if info.is_some() {
            self.darkroom.map = info;
        }
    }

    /// Test hooks applied on the first draw (film, border, dodge mask).
    fn darkroom_test_hooks(&mut self, ui: &egui::Ui, index: usize) {
        if let Some(id) = self.darkroom.test_film.take() {
            let s = &mut self.entries[index].settings;
            crate::darkroom::film_chosen(s, &id);
            s.film.active = true;
            s.film.stock = id;
            s.film.paper = None;
        }
        if let Some((p, u, f)) = self.darkroom.test_border_ui.take() {
            let s = &mut self.entries[index].settings;
            s.film.print_border = p;
            s.film.print_border_bottom = u;
            s.film.film_border = f > 0.5 && f < 1.5;
            s.film.film_strip = f > 1.5;
        }
        if let Some((kind, ev)) = self.darkroom.test_dodge.take() {
            let ctx = ui.ctx().clone();
            crate::masks_ui::new_exposure_layer(&ctx, &mut self.entries[index].settings.local, index, kind, ev);
            crate::masks_ui::finish(&ctx);
        }
    }

    /// Hovering a film: quick preview in the large image (as with presets) without selecting it.
    fn darkroom_film_hover(&mut self, index: usize, hover: Option<String>) {
        let waits = self.derived_waits(&self.entries[index].settings);
        match hover.filter(|_| !waits) {
            Some(id) => {
                let mut h = self.entries[index].settings.clone();
                set_film(&mut h, Some(id));
                self.show_hover(h);
                self.film_hover = true;
            }
            None => {
                if self.film_hover {
                    self.end_hover();
                }
            }
        }
    }

    /// Part "Papier": the papers for the film (or why there is none), the paper comparison. Its sliders are the part
    /// "Grad und Papierton" ([`Self::darkroom_paper_sliders`]).
    fn darkroom_paper_part(&mut self, ui: &mut egui::Ui, parts: &Parts, index: usize) {
        let s = self.entries[index].settings.clone();
        if !s.film.is_active() {
            return;
        }
        let film_info = film::stock(&s.film.stock).cloned();
        let Some(fi) = film_info.as_ref().filter(|fi| !fi.positive && !s.film.negative) else {
            ui.add(egui::Label::new(egui::RichText::new(crate::darkroom::no_paper_text(&s.film)).color(lr::TEXT_DIM())).wrap());
            return;
        };
        let mut pick: Option<Option<String>> = None;
        let mut info: Option<String> = None;
        let effective = s.film.paper.clone().or_else(|| fi.default_paper.clone());
        parts.part(ui, "papier", "Papier", PartOptions { modified: s.film.paper.is_some(), ..Default::default() }, |ui| {
            let r = lr::secondary_button_fit(ui, lr::Icon::SquaresFour, "Papiervergleich");
            lr::tip_key(ui, &r, "Alle Papiere und Gradationen nebeneinander", "dk_contact");
            if r.clicked() {
                self.contact_view(true);
            }
            ui.add_space(4.0);
            let mut papers: Vec<&film::StockInfo> = film::papers().iter().filter(|p| p.monochrome == fi.monochrome || (fi.monochrome && p.category == film::Category::Paper)).collect();
            papers.sort_by_key(|p| !p.monochrome);
            let mut color_group = false;
            for p in papers {
                if fi.monochrome && !p.monochrome && !color_group {
                    color_group = true;
                    lr::subheading(ui, "Farbpapier (getönt)");
                }
                let card = self.darkroom.fetch_card(&p.id);
                let sub = self.darkroom.subtitle(p);
                let active = effective.as_deref() == Some(p.id.as_str());
                let (clicked, q) = crate::darkroom::paper_row(ui, p, card.as_ref(), &sub, active);
                if q {
                    info = Some(p.id.clone());
                } else if clicked {
                    // the film's default paper stays "Default" (follows the film)
                    pick = Some((fi.default_paper.as_deref() != Some(p.id.as_str())).then(|| p.id.clone()));
                }
            }
        });
        if let Some(w) = pick {
            let f = &mut self.entries[index].settings.film;
            f.paper = w;
            f.paper_grade = -1.0;
        }
        if info.is_some() {
            self.darkroom.map = info;
        }
    }

    /// Part "Abzug": brightness, warmth, test strip.
    fn darkroom_print_part(&mut self, ui: &mut egui::Ui, parts: &Parts, index: usize) {
        let d = FilmSettings::default();
        let color = self.entries[index].settings.film.is_active() && film::stock(&self.entries[index].settings.film.stock).is_some_and(|f| !f.monochrome && !f.positive);
        let f = &self.entries[index].settings.film;
        let changed = f.print_exposure != d.print_exposure || (color && f.print_warmth != d.print_warmth);
        let strip = parts.part(ui, "abzug", "Belichtung", PartOptions { modified: changed, open_at_start: true, ..Default::default() }, |ui| {
            let f = &mut self.entries[index].settings.film;
            let active = f.is_active();
            lr::locked(ui, (!active).then_some(crate::tr("Kein Film gewählt.")), |ui| {
                crate::darkroom::slider(ui, "Abzugbelichtung", &mut f.print_exposure, -2.0..=2.0, 0.0, 0.05);
                if color {
                    crate::darkroom::slider(ui, "Abzug wärmer", &mut f.print_warmth, -1.0..=1.0, 0.0, 0.01);
                }
            });
            ui.add_space(6.0);
            self.darkroom_strip_draw(ui, index);
        });
        if strip {
            let f = &mut self.entries[index].settings.film;
            f.print_exposure = d.print_exposure;
            if color {
                f.print_warmth = d.print_warmth;
            }
        }
    }
}
