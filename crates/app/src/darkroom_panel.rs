//! The darkroom's panels (1.7), built as Develop:
//!
//! - **Left**: the film list as its home (the choice off / data sheet / tuned, the films in collapsible groups,
//!   `film_groups`); sections dragged out of a tool's tray can open a second zone below it (`panel_zones`).
//! - **Right**: the tray of the active darkroom tool beside a tool rail (the same rail buttons, hairline, collapse
//!   chevron and header as Develop, `tool_rail`). Each tray holds sections one below the other – header, switch, menu ⋮ –
//!   that are re-sorted freely, moved under the films or detached as floating fields (`section_dock`).
//!
//! The tools ([`Tool`]) split what the darkroom offers by the step of the work: the negative (film development and
//! grain), the print (paper, grade, print exposure with test strip, border), and dodge and burn (the border of the print is the last section of the print).

use crate::sections::Section;
use std::collections::HashMap;

use develop::film::{self, FilmSettings};
use eframe::egui;
use egui::{Rect, Vec2};

use crate::darkroom::{set_film, shelf_row, short_name};
use crate::panel_zones::{self as zones, Side};
use crate::{film_groups, lr, App};

/// A tool of the darkroom's rail, each with a tray of its own.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Tool {
    /// Sigma-Analog, development, grain & halation, tint, taking filter, advanced
    #[default]
    Negative,
    /// paper, grade and paper tone, print exposure with the test strip, border and frame
    Print,
    /// dodge and burn
    Dodge,
}

impl Tool {
    pub const ALL: [Tool; 3] = [Tool::Negative, Tool::Print, Tool::Dodge];

    /// Name of the tool's tray (`section_dock`, `panel_zones`).
    pub fn tray(self) -> &'static str {
        match self {
            Tool::Negative => "darkroom-negative",
            Tool::Print => "darkroom-print",
            Tool::Dodge => "darkroom-dodge",
        }
    }

    fn icon(self) -> lr::Icon {
        match self {
            Tool::Negative => lr::Icon::Film,
            Tool::Print => lr::Icon::Drop,
            Tool::Dodge => lr::Icon::CircleHalf,
        }
    }

    /// Tooltip in the rail (translation key).
    fn tip(self) -> &'static str {
        match self {
            Tool::Negative => "Negativ: Entwicklung, Korn, Filter",
            Tool::Print => "Abzug: Papier, Gradation, Belichtung, Rand",
            Tool::Dodge => "Abwedeln / Nachbelichten",
        }
    }

    /// Header of the tray (translation key).
    fn title(self) -> &'static str {
        match self {
            Tool::Negative => "Negativ",
            Tool::Print => "Abzug",
            Tool::Dodge => "Abwedeln",
        }
    }

    /// Test hook value (`GRAINEO_DARKROOM_TOOL`).
    pub fn from_key(k: &str) -> Option<Tool> {
        match k {
            "negative" => Some(Tool::Negative),
            "print" => Some(Tool::Print),
            "dodge" => Some(Tool::Dodge),
            "border" => Some(Tool::Print),
            _ => None,
        }
    }
}

impl App {
    /// The right panel (the tray beside the rail) is open?
    pub(crate) fn darkroom_right_shown(&self) -> bool {
        !self.darkroom.right_closed
    }

    /// The darkroom's side panels: the film list on the left (and a second zone below it), on the right the rail and
    /// the tray of the active tool; the floating fields' place; the trays not shown draw their moved and detached
    /// sections. Called where the panels of Develop are laid out, after the widths were fitted.
    pub(crate) fn darkroom_panels(&mut self, ui: &mut egui::Ui, bottom_gap: i8) {
        let ctx = ui.ctx().clone();
        let prev = self.darkroom.column_rects;
        let left_open = lr::slide(&ctx, "dk-left", !self.darkroom.image_only && !self.darkroom.left_collapsed) >= 0.999;
        if let Some(r) = prev[0].filter(|_| left_open) {
            let cap = self.panel_cap(&ctx, crate::panel_width::Panel::Film);
            let y = egui::Rangef::new(r.top(), r.bottom() - bottom_gap as f32);
            self.panel_now.film = crate::panel_width::grip(&ctx, crate::panel_width::Panel::Film, r.left(), 1.0, y, &mut self.panel_widths.film, self.panel_now.film, cap);
        }
        let right_open = lr::slide(&ctx, "dk-right", !self.darkroom.image_only && !self.darkroom.right_closed) >= 0.999;
        if let Some(r) = prev[1].filter(|_| right_open) {
            let cap = self.panel_cap(&ctx, crate::panel_width::Panel::Print);
            let y = egui::Rangef::new(r.top(), r.bottom() - bottom_gap as f32);
            self.panel_now.print = crate::panel_width::grip(&ctx, crate::panel_width::Panel::Print, r.right() - crate::tool_rail::WIDTH, -1.0, y, &mut self.panel_widths.print, self.panel_now.print, cap);
        }
        let (left_w, right_w) = (self.panel_now.film, self.panel_now.print);
        self.darkroom.column_rects = [None, None];
        let mut drawn: Vec<&'static str> = Vec::new();
        // right first: rail and tray (its zones are registered before the left panel draws the film list)
        if !self.darkroom.image_only {
            let t = lr::slide(&ctx, "dk-right", !self.darkroom.right_closed);
            let rail_w = crate::tool_rail::WIDTH;
            let outer = egui::Margin { left: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            let r = egui::Panel::right("dk-rechts").show_separator_line(false).resizable(false).exact_size(rail_w + right_w * t + lr::GAP).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                let full = ui.available_rect_before_wrap();
                ui.allocate_rect(full, egui::Sense::hover());
                let rail = Rect::from_min_max(egui::pos2(full.right() - rail_w, full.top()), full.max);
                // 1.8: the tray has no ground, its sections are cards one card gap left of the rail (sections/card.rs)
                let panel = Rect::from_min_max(full.min, egui::pos2(rail.left() - crate::sections::card::gap(), full.bottom()));
                ui.painter().rect_filled(rail, lr::RADIUS_SURFACE, lr::PANEL());
                ui.scope_builder(egui::UiBuilder::new().max_rect(rail).layout(egui::Layout::top_down(egui::Align::Min)), |ui| self.darkroom_rail(ui));
                if t > 0.001 {
                    // where detached sections float: left of this panel, top-aligned (section_dock.rs)
                    let content = ctx.content_rect();
                    let w = right_w.max(lr::FLOAT_W);
                    let left = prev[0].map_or(content.left(), |r| r.right()) + lr::GAP;
                    let bounds = Rect::from_min_max(egui::pos2(left, panel.top()), egui::pos2((panel.left() - lr::GAP).max(left + w), panel.bottom()));
                    crate::section_dock::set_geometry(crate::section_dock::Geometry { anchors: crate::section_dock::Anchors { stack_x: panel.left() - lr::GAP - w, top: panel.top(), photo_left: left - lr::GAP, w }, bounds });
                    let parts = zones::layout(ui.ctx(), Side::Right, panel);
                    for (i, z) in parts.iter().enumerate().skip(1) {
                        zones::zone_surface(ui, Side::Right, i, *z);
                    }
                    let inner = parts[0];
                    zones::register(Side::Right, 0, parts[0], inner, ui.layer_id());
                    if t >= 0.999 {
                        ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| self.darkroom_tray(ui));
                        drawn.push(self.darkroom.tool.tray());
                    }
                }
            }).response.rect;
            self.darkroom.column_rects[1] = Some(r);
        }
        let t_left = lr::slide(&ctx, "dk-left", !self.darkroom.image_only && !self.darkroom.left_collapsed);
        if t_left > 0.001 {
            let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            let r = egui::Panel::left("dk-links").show_separator_line(false).resizable(false).exact_size((left_w + lr::GAP) * t_left).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                lr::slid(ui, egui::vec2(left_w, 0.0), true, |ui| {
                    // 1.9 proposal: the title band "FILM" on the window's ground (left_band.rs), the cards below it
                    let (collapse, below) = self.left_band(ui, "Film", t_left >= 0.999, crate::left_band::TOP, crate::left_band::HEIGHT + crate::sections::card::gap());
                    if collapse {
                        self.darkroom.left_collapsed = true;
                    }
                    ui.scope_builder(egui::UiBuilder::new().max_rect(below).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                        // 1.7: while a folder is viewed (⌘O) its block stands as a surface of its own above the panel
                        if self.lib.viewed_folder().is_some() {
                            lr::surface(egui::Margin { bottom: lr::GAP_I, ..Default::default() }, egui::Margin { left: 0, right: 0, top: 8, bottom: 12 }).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                self.lib.open_folder_block(ui);
                            });
                        }
                        let full = ui.available_rect_before_wrap();
                        ui.allocate_rect(full, egui::Sense::hover());
                        let parts = zones::layout(ui.ctx(), Side::Left, full);
                        // the film list keeps its surface; a second zone below it holds cards (sections/card.rs)
                        ui.painter().rect_filled(parts[0], lr::RADIUS_SURFACE, lr::PANEL());
                        for (i, z) in parts.iter().enumerate().skip(1) {
                            zones::zone_surface(ui, Side::Left, i, *z);
                        }
                        let inner = parts[0].shrink2(egui::vec2(8.0, 6.0));
                        zones::register(Side::Left, 0, parts[0], inner, ui.layer_id());
                        ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                            if let Some(index) = self.current.as_ref().map(|c| c.index) {
                                self.darkroom_test_hooks(ui, index);
                                self.darkroom_film_list(ui, index);
                            }
                        });
                    });
                });
            }).response.rect;
            self.darkroom.column_rects[0] = Some(r);
        } else if !self.darkroom.image_only {
            // collapsed: a narrow spine with the open button, as in the library and Develop (left_spine.rs)
            let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            egui::Panel::left("dk-spine").show_separator_line(false).resizable(false).exact_size(lr::RAIL_W + lr::GAP).frame(lr::surface(outer, egui::Margin::symmetric(0, 8))).show(ui, |ui| {
                if ui.vertical_centered(crate::left_spine::open_button).inner {
                    self.darkroom.left_collapsed = false;
                }
            });
        }
        // the trays not shown: their sections moved under the films or detached stay on screen
        let rect = ui.max_rect();
        let trays = Tool::ALL.map(|t| t.tray());
        let away = crate::sections::host::away_trays(&trays, |t| drawn.contains(&t));
        for tool in Tool::ALL {
            let tray = tool.tray();
            if drawn.contains(&tray) || !away.iter().any(|t| t == tray) {
                continue;
            }
            let active = self.darkroom.tool;
            self.darkroom.tool = tool;
            crate::sections::host::hidden(ui, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| self.darkroom_tray(ui));
            });
            self.darkroom.tool = active;
        }
    }

    /// The darkroom's tool rail: the collapse chevron at the top (beside the tray's header), then the tools.
    fn darkroom_rail(&mut self, ui: &mut egui::Ui) {
        let open = !self.darkroom.right_closed;
        ui.add_space(6.0);
        let toggle = ui.vertical_centered(|ui| {
            let (icon, tip) = if open { (lr::Icon::CaretRight, "Leiste einklappen") } else { (lr::Icon::CaretLeft, "Leiste ausklappen") };
            let r = lr::ghost_icon_button(ui, icon, lr::RAIL_BUTTON.y, lr::CHEVRON_GLYPH, false, true);
            lr::hover_tip(ui, &r, tip);
            r.clicked()
        }).inner;
        if toggle {
            self.darkroom.right_closed = open;
        }
        ui.add_space((crate::tool_rail::HEAD_SKIP - 6.0 - lr::RAIL_BUTTON.y).max(0.0));
        let has_image = self.current.is_some();
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for tool in Tool::ALL {
                let on = open && self.darkroom.tool == tool;
                let (clicked, _) = lr::tool_rail_button_rect(ui, tool.icon(), on, has_image, crate::tr(tool.tip()));
                if clicked {
                    // the active tool clicked again closes the panel (as in Develop)
                    if on {
                        self.darkroom.right_closed = true;
                    } else {
                        self.darkroom.tool = tool;
                        self.darkroom.right_closed = false;
                    }
                }
            }
        });
    }

    /// The tray of the active tool: its header, then its sections (in the user's order, `section_dock`).
    pub(crate) fn darkroom_tray(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let tool = self.darkroom.tool;
        // the tray's header on the window's ground, flush with the titles of its cards
        ui.add_space(6.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), egui::Sense::hover());
        let g = lr::caps(ui.painter(), crate::tr(tool.title()), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG());
        ui.painter().galley(egui::pos2(rect.left() + crate::sections::card::PAD, rect.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        ui.add_space(crate::tool_rail::HEAD_SKIP - 6.0 - 28.0);
        let active = self.entries[index].settings.film.is_active();
        // Test hook: GRAINEO_SIDEBAR_SCROLL=<points> scrolls the tray as the edit panel
        let mut tray = crate::sections::host::TrayHost::new(ui).id_salt(("dk-tray", tool.tray())).test_scroll(ui, "darkroom", active).hold("darkroom").home(Side::Right, 0.0);
        // test hook (GRAINEO_TAB=darkroom-border): the tray scrolled to its end, where the border is, once the film is set
        if tool == Tool::Print && active && std::mem::take(&mut self.darkroom.test_scroll_border) {
            tray = tray.offset(Some(100_000.0));
        }
        // the tray's scroll area as every tray's (sections::host)
        tray.show(ui, |ui| {
                (
                    {
                        crate::section_dock::scope(ui, tool.tray(), |ui| {
                            if !self.entries[index].settings.film.is_active() && tool != Tool::Dodge {
                                ui.add_space(4.0);
                                ui.label(egui::RichText::new(crate::tr("Kein Film gewählt.")).color(lr::TEXT_DIM()));
                                ui.add_space(6.0);
                            }
                            // the sections in the order they are shown (sections::dispatch)
                            let mut tray = crate::sections::dispatch::Tray::<App>::new();
                            match tool {
                                Tool::Negative => {
                                    self.darkroom_film_sections(&mut tray, index);
                                    if self.entries[index].settings.film.is_active() {
                                        tray.add("Erweitert", move |ui, this: &mut App| this.darkroom_extended_panel(ui, index));
                                    }
                                }
                                Tool::Print => {
                                    tray.add("Papier", move |ui, this: &mut App| this.darkroom_paper_section(ui, index));
                                    tray.add("Grad und Papierton", move |ui, this: &mut App| this.darkroom_grade_section(ui, index));
                                    tray.add("Abzug", move |ui, this: &mut App| this.darkroom_print_section(ui, index));
                                    tray.add("Rand & Rahmen", move |ui, this: &mut App| this.darkroom_border_sliders(ui, index));
                                }
                                Tool::Dodge => {
                                    tray.add("Abwedeln / Nachbelichten", move |ui, this: &mut App| {
                                        Section::new("Abwedeln / Nachbelichten").show(ui, |ui| this.darkroom_dodge_panel(ui, index));
                                    });
                                }
                            }
                            tray.run(ui, self);
                        });
                    },
                    false,
                )
        });
    }

    /// Test hooks applied on the first draw (film, border, dodge mask).
    fn darkroom_test_hooks(&mut self, ui: &egui::Ui, index: usize) {
        if let Some(id) = self.darkroom.test_film.take() {
            let s = &mut self.entries[index].settings;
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

    /// The film list, home of the left panel: the choice off / data sheet / tuned, then the films in collapsible
    /// groups (only the rows of open groups are drawn and get tile previews).
    fn darkroom_film_list(&mut self, ui: &mut egui::Ui, index: usize) {
        let f = self.entries[index].settings.film.clone();
        let was_active = f.is_active();
        let current_id = was_active.then(|| f.stock.clone());
        let current_group = current_id.as_deref().and_then(film_groups::group_of);
        let subs: HashMap<String, String> = film::films().iter().map(|f| (f.id.clone(), self.darkroom.subtitle(f))).collect();
        let thumbs = self.film_previews_request(ui, &[], &[]);
        let failed = self.film_previews.failed().clone();
        let mut mode = if !was_active { 0u8 } else if f.look_datasheet { 1 } else { 2 };
        let mut visible: Vec<String> = Vec::new();
        let mut open_films: Vec<String> = Vec::new();
        let (mut hover, mut pick, mut info, mut toggle) = (None::<String>, None::<String>, None::<String>, None::<&str>);
        let groups = self.darkroom.film_groups.get().clone();
        let mode_changed = lr::segmented_pad(ui, &mut mode, &[(0, crate::tr("Aus")), (1, crate::tr("Datenblatt")), (2, crate::tr("Abgestimmt"))], 6.0);
        ui.add_space(6.0);
        crate::darkroom::film_data_missing_hint(ui);
        let mut area = egui::ScrollArea::vertical().id_salt("dk-regal").auto_shrink([false, false]);
        if let Some(y) = crate::darkroom_shelf::test_scroll() {
            area = area.vertical_scroll_offset(y);
        }
        let out = area.show(ui, |ui| {
            crate::sticky::scope(ui, |ui| {
                for (cat, key, title) in film_groups::GROUPS {
                    let films: Vec<&film::StockInfo> = film::films().iter().filter(|f| f.category == cat).collect();
                    if films.is_empty() {
                        continue;
                    }
                    let open = groups.is_open(key, current_group);
                    if film_groups::head(ui, key, &film_groups::head_text(title, films.len()), open, true, true) {
                        toggle = Some(key);
                    }
                    if !open {
                        continue;
                    }
                    lr::fold_body(ui, lr::FOLD_INDENT, |ui| {
                        for f in films {
                            open_films.push(f.id.clone());
                            let sub = subs.get(&f.id).cloned().unwrap_or_default();
                            let (click, q, shown, hovered) = shelf_row(ui, Some(f), &f.id, thumbs.get(&f.id), !failed.contains(&f.id), &short_name(&f.name), &sub, current_id.as_deref() == Some(f.id.as_str()));
                            if shown {
                                visible.push(f.id.clone());
                            }
                            if click {
                                pick = Some(f.id.clone());
                            }
                            if hovered && current_id.as_deref() != Some(f.id.as_str()) {
                                hover = Some(f.id.clone());
                            }
                            if q {
                                info = Some(f.id.clone());
                            }
                        }
                    });
                }
                ui.add_space(6.0);
            })
        });
        zones::note_home(Side::Left, out.inner_rect.top(), out.content_size.y);
        crate::lr::panel_scroll_fades(ui, &out);
        if let Some(key) = toggle {
            self.darkroom.film_groups.toggle(key, current_group);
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
        self.film_previews_request(ui, &visible, &open_films);
        self.darkroom_film_hover(index, hover.filter(|_| pick.is_none()));
        if let Some(w) = pick {
            set_film(&mut self.entries[index].settings, Some(w));
        }
        if info.is_some() {
            self.darkroom.map = info;
        }
    }

    /// Hovering a film: quick preview in the large image (as with presets) without selecting it.
    fn darkroom_film_hover(&mut self, index: usize, hover: Option<String>) {
        let waits = self.derived_waits(&self.entries[index].settings);
        match hover.filter(|_| !waits) {
            Some(id) => {
                let mut h = self.entries[index].settings.clone();
                set_film(&mut h, Some(id));
                if self.hover_preset.as_ref() != Some(&h) {
                    if let Some(c) = &self.current {
                        self.worker.send(crate::jobs::Job::HoverRender { index: c.index, previews: c.loaded.previews.clone(), cal: c.loaded.cal.clone(), settings: h.clone(), supersede: true });
                    }
                    self.hover_preset = Some(h);
                }
                self.film_hover = true;
            }
            None => {
                if self.film_hover {
                    self.hover_preset = None;
                    self.film_hover = false;
                }
            }
        }
    }

    /// Sections "Papier" (paper list with curves, paper comparison, contact sheet) and "Grad und Papierton".
    /// Section "Papier": the papers for the film (or why there is none). Its sliders are the section "Grad und
    /// Papierton" ([`Self::darkroom_grade_section`]).
    fn darkroom_paper_section(&mut self, ui: &mut egui::Ui, index: usize) {
        let s = self.entries[index].settings.clone();
        if !s.film.is_active() {
            return;
        }
        let film_info = film::stock(&s.film.stock).cloned();
        let Some(fi) = film_info.as_ref().filter(|fi| !fi.positive && !s.film.negative) else {
            Section::new("Papier").show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(crate::darkroom::no_paper_text(&s.film)).color(lr::TEXT_DIM())).wrap());
            });
            return;
        };
        let mut pick: Option<Option<String>> = None;
        let mut info: Option<String> = None;
        let effective = s.film.paper.clone().or_else(|| fi.default_paper.clone());
        Section::new("Papier").show(ui, |ui| {
            ui.horizontal(|ui| {
                let r = lr::secondary_button(ui, None, "Papiervergleich");
                lr::tip_key(ui, &r, "Alle Papiere und Gradationen nebeneinander", "dk_contact");
                if r.clicked() {
                    self.contact_view(true);
                }
                let r = lr::secondary_button(ui, None, "Kontaktbogen …");
                lr::hover_tip(ui, &r, "Kontaktbogen der ausgewählten Fotos mit diesem Film und Papier im Modul Drucken");
                if r.clicked() {
                    self.open_contact_print();
                }
            });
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

    /// Section "Grad und Papierton" of a negative film's paper (`darkroom_paper_sliders`).
    fn darkroom_grade_section(&mut self, ui: &mut egui::Ui, index: usize) {
        let s = &self.entries[index].settings;
        if !s.film.is_active() {
            return;
        }
        let Some(fi) = film::stock(&s.film.stock).cloned().filter(|fi| !fi.positive && !s.film.negative) else {
            return;
        };
        self.darkroom_paper_sliders(ui, index, &fi);
    }

    /// Section "Abzug": brightness, warmth, test strip.
    fn darkroom_print_section(&mut self, ui: &mut egui::Ui, index: usize) {
        let d = FilmSettings::default();
        let color = self.entries[index].settings.film.is_active() && film::stock(&self.entries[index].settings.film.stock).is_some_and(|f| !f.monochrome && !f.positive);
        let f = &self.entries[index].settings.film;
        let changed = f.print_exposure != d.print_exposure || (color && f.print_warmth != d.print_warmth);
        if Section::new("Abzug").changed(changed).show(ui, |ui| {
            let f = &mut self.entries[index].settings.film;
            let active = f.is_active();
            ui.add_enabled_ui(active, |ui| {
                crate::darkroom::slider(ui, "Abzughelligkeit", &mut f.print_exposure, -2.0..=2.0, 0.0, 0.05);
                if color {
                    crate::darkroom::slider(ui, "Abzug wärmer", &mut f.print_warmth, -1.0..=1.0, 0.0, 0.01);
                }
            });
            ui.add_space(6.0);
            self.darkroom_strip_draw(ui, index);
        }).reset {
            let f = &mut self.entries[index].settings.film;
            f.print_exposure = d.print_exposure;
            if color {
                f.print_warmth = d.print_warmth;
            }
        }
    }
}
