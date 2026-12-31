//! Left panel and its rail.

use eframe::egui;
use crate::{area_nav::Area, lr, panel_zones, rail_rules::{rail_click, rail_state, Mark, Point, RailState}, tool_placement::View, workspace::ToolTab, App};

impl App {
    pub(crate) fn left_host(&mut self, ui: &mut egui::Ui, own_area: bool, full: bool, sources_w: f32, bottom_gap: i8) {
        let ctx = ui.ctx().clone();
        if !own_area && !full {
            self.left_rail_panel(ui, bottom_gap);
        }
        if own_area {
            // the darkroom and the merge area draw their rail and fach themselves (darkroom_panel.rs, merge_area_panels.rs),
            // ahead of the panels over the photo
            return;
        }
        // A rail click can change the home tray during this frame.
        panel_zones::set_left_home_tray(self.placement.view(self.placement_view()).left_tool().is_some());
        let t_sources = lr::slide(&ctx, "sources", self.left_open() || self.peek[2]);
        if t_sources > 0.001 {
            // 1.7: the left column holds one or two surfaces: the block "ORDNER ANSEHEN" while a folder is viewed, and the
            // library (BIBLIOTHEK, ORDNER, SAMMLUNGEN …), which then shrinks to its locked heading
            let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            let r = egui::Panel::left("quellen").show_separator_line(false).resizable(false).exact_size((sources_w + lr::GAP) * t_sources).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                lr::slid(ui, egui::vec2(sources_w, 0.0), true, |ui| {
                    // 1.7, panels made of zones (panel_zones.rs): the library is the home zone; further zones below it
                    // hold sections moved out of a tray (by default the history in Develop)
                    // 1.9: the title band on the window's ground (left_band.rs), the cards below it
                    let left_tool = self.placement.view(self.placement_view()).left_tool();
                    let below = if left_tool.is_none() {
                        let (_, below) = self.left_band(ui, "Quelle", false, true, crate::left_band::TOP_DEVELOP, crate::left_band::HEIGHT);
                        below
                    } else { ui.max_rect() };
                    let zones = panel_zones::layout(ui.ctx(), panel_zones::Side::Left, below);
                    for (i, z) in zones.iter().enumerate().skip(1) {
                        panel_zones::zone_surface(ui, panel_zones::Side::Left, i, *z);
                    }
                    panel_zones::register(panel_zones::Side::Left, 0, zones[0], zones[0], ui.layer_id());
                    let home = egui::UiBuilder::new().max_rect(zones[0]).layout(egui::Layout::top_down(egui::Align::Min));
                    let mut actions = Vec::new();
                    ui.scope_builder(home, |ui| {
                        if let Some(tool) = left_tool {
                            actions = lr::bounded(ui, |ui| self.tool_tray(ui, panel_zones::Side::Left, tool));
                        } else {
                        // while a folder is viewed the library stays open below its block (BIBLIOTHEK, ORDNER,
                        // SAMMLUNGEN as in the library), no longer folded to a locked heading
                        if self.lib.open_viewed_folder().is_some() {
                            // The fixed card shares the scrolling column's edges, leaving its right scrollbar band free.
                            let available = ui.available_rect_before_wrap();
                            let rect = egui::Rect::from_min_max(available.min, egui::pos2((available.right() - lr::SCROLL_BAND).max(available.left()), available.bottom()));
                            let mut card_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
                            crate::sections::card::column(&mut card_ui, |ui| self.lib.open_folder_block(ui));
                            ui.advance_cursor_after_rect(card_ui.min_rect());
                            ui.add_space(crate::sections::card::gap());
                        }
                        // the library's lists are cards of a column like the sections of Info (BIBLIOTHEK, NACH DATUM,
                        // ORDNER, SAMMLUNGEN), one scroll bar at the rail's side; without the catalogue they are empty by
                        // construction: only the viewed folder's block above
                        if library::db::CATALOG {
                            lr::bounded(ui, |ui| self.lib.sources(ui));
                        }
                        }
                    });
                    self.library_actions(actions);
                });
                if std::mem::take(&mut self.lib.export_requested) {
                    self.open_export();
                }
                // taken at the start of the next frame (with the keys), not halfway through drawing Develop
                if self.lib.grid_requested.is_some() {
                    ui.ctx().request_repaint();
                }
            }).response.rect;
            crate::layout_probe::note("fach", r);
            self.panel_rects[2] = Some(r);
        }
    }
}

impl App {
    /// The rail of the left side as a surface of its own (Library, Develop and the darkroom).
    pub(crate) fn left_rail_panel(&mut self, ui: &mut egui::Ui, bottom_gap: i8) {
        let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
        let rail = egui::Panel::left("left-tool-rail").show_separator_line(false).resizable(false).exact_size(crate::rail_labels::width() + lr::GAP).frame(lr::surface(outer, egui::Margin::symmetric(0, 8))).show(ui, |ui| self.left_tool_rail(ui)).response.rect;
        crate::layout_probe::note("rail", rail);
        crate::sections::interact::tool_rail_seen(panel_zones::Side::Left, egui::Rect::from_min_max(rail.min, egui::pos2(rail.left() + crate::rail_labels::width(), rail.bottom() - bottom_gap as f32)));
    }

    /// Is the left fach of the area drawn now open? Each area keeps its own state.
    pub(crate) fn area_left_open(&self) -> bool {
        if self.print_room.open { !self.print_room.left_closed } else if self.merge_area_active() { !self.merge_area.left_closed } else { self.darkroom_left_open }
    }

    /// Is the left fach open in the surface drawn now (an area keeps its own state)?
    pub(crate) fn rail_left_open(&self) -> bool {
        if self.area_view().is_area() { self.area_left_open() } else { self.left_open() || self.peek[2] }
    }

    pub(crate) fn toggle_left_rail(&mut self) {
        if self.area_view().is_area() {
            if self.print_room.open { self.print_toggle_left(); } else if self.merge_area_active() { self.merge_area_toggle(panel_zones::Side::Left); } else { self.darkroom_toggle_part(crate::darkroom::Part::Left); }
            return;
        }
        let open = self.left_open() || self.peek[2];
        self.set_left_open(!open);
        self.peek[2] = false;
        self.peeks[2].reset();
    }

    /// The state the rail rules read (`rail_rules`): the one place that gathers area, shape, left fach and side.
    pub(crate) fn rail_snapshot(&self) -> crate::rail_rules::RailState {
        let area = self.current_area();
        RailState {
            area,
            single: if area == Area::Photos { !self.in_grid() } else { self.area_nav_single() },
            tool: self.placement.view(self.area_view()).left_tool(),
            open: self.rail_left_open(),
        }
    }

    /// A click on a point of the left rail: the rule is `rail_rules::rail_click`, this only carries it out.
    pub(crate) fn rail_press(&mut self, point: Point) {
        let from = self.rail_snapshot();
        let to = {
            let placement = &self.placement;
            let photos_tool = |single: bool| placement.view(if single { View::Develop } else { View::Library }).left_tool();
            rail_click(from, &photos_tool, point)
        };
        if to == from { return; }
        if to.area != from.area {
            let reached = if to.area == Area::Photos { self.show_photos(to.single) } else { self.switch_area(to.area) };
            if !reached { return; }
        }
        let view = self.area_view();
        if !to.open {
            if self.rail_left_open() { self.toggle_left_rail(); }
            return;
        }
        match to.tool {
            // the fach the surface kept is only opened again (no side effects of choosing it)
            Some(tool) if self.placement.view(view).left_tool() == Some(tool) => {
                if view.is_area() { self.choose_area_tool(Some(tool)); } else { self.set_left_open(true); }
            }
            Some(tool) => if view.is_area() { self.choose_area_tool(Some(tool)); } else { self.choose_tool(tool); },
            None => self.open_area_home(to.area),
        }
    }

    /// Choose a tool of the left rail in an area (the home fach when `None`).
    pub(crate) fn choose_area_tool(&mut self, tool: Option<ToolTab>) {
        let view = self.area_view();
        let print = self.print_room.open;
        if !print && !self.area_left_open() && !self.request_panel_space(crate::panel_width::Panel::Left) { return; }
        match tool {
            Some(tool) => { self.placement.view_mut(view).select(tool); }
            None => self.placement.view_mut(view).select_library(),
        }
        if print { self.print_room.left_closed = false; } else if self.merge_area_active() { self.merge_area.left_closed = false; } else { self.darkroom_left_open = true; }
    }

    /// The area points of the rail: Photos, Merge, Darkroom, Print (the order of the work). The area that owns the middle is always marked (a
    /// blue block while its home fach is open, an edge stroke otherwise); the look stands right behind Photos. Returns
    /// the point that was clicked; the rule of what it does is `rail_rules::rail_click`.
    fn rail_area_points(&mut self, ui: &mut egui::Ui, has_image: bool, with_tools: &[ToolTab], marks: crate::rail_marks::Marks) -> Option<Point> {
        use crate::{area_nav::Refusal, panel_zones::Side};
        let state = self.rail_snapshot();
        let (current, active, open) = (state.area, state.tool, state.open);
        let rail = rail_state(state);
        let mut chosen = None;
        for to in Area::ALL {
            // the look stands right behind Photos (`tool_table::stands_with_areas`)
            if to == Area::Merge {
                for &tool in with_tools {
                    let tip = crate::tool_table::tooltip(tool);
                    let (clicked, _) = self.rail_tool_button(ui, tool, Side::Left, open && active == Some(tool), has_image, marks.has(tool), &tip);
                    if clicked { chosen = Some(Point::Tool(tool)); }
                }
            }
            if to == Area::Print && crate::browser::desktop_only(crate::menu::Cmd::Print) { continue; }
            if to == Area::Merge && crate::browser::ACTIVE { continue; }
            if to == Area::Darkroom && crate::browser::desktop_only(crate::menu::Cmd::Darkroom) { continue; }
            let blocked = self.area_blocked(to);
            let enabled = blocked.is_none();
            let (icon, key, tip) = match to {
                Area::Photos => (lr::Icon::ImageSquare, "area:photos", if current == Area::Photos { lr::with_shortcut(crate::tr("Fotos: Bibliothek, Ordner, Sammlungen"), "grid") } else if self.area_nav_single() { lr::with_shortcut(crate::tr("Fotos: zurück zum Einzelbild"), "single_photo_d") } else { lr::with_shortcut(crate::tr("Fotos: zurück zum Raster"), "grid") }),
                Area::Darkroom => (lr::Icon::Flask, "area:darkroom", match &blocked {
                    Some(Refusal::Say(note)) => note.clone(),
                    _ if !has_image && current != Area::Darkroom => crate::tr("Filmlabor: nur bei geöffnetem Foto").to_string(),
                    _ => lr::with_shortcut(crate::tr("Filmlabor: Film, Entwicklung, Korn"), "darkroom"),
                }),
                Area::Print => (lr::Icon::Printer, "area:print", lr::with_shortcut(crate::tr("Drucken: Layout, Bild, Ausgabe"), "print")),
                Area::Merge => (lr::Icon::Stack, "area:merge", crate::tr("Zusammenfügen: HDR, Fokus-Stapel").to_string()),
            };
            let mark = rail.of_area(to);
            let label = crate::rail_labels::on().then(|| match to { Area::Photos => "Fotos", Area::Darkroom => "Filmlabor", Area::Print => "Drucken", Area::Merge => "Zusammenfügen" });
            let marker = mark.map(|m| (Side::Left, m == Mark::Block));
            if let Some(m) = mark { crate::layout_probe::note_mark(to.name(), m.name()); }
            let response = lr::tool_rail_button_labeled_marker(ui, icon, label, mark == Some(Mark::Block), enabled, false, &tip, false, 1.0, marker);
            let (clicked, rect) = (response.clicked() && enabled, response.rect);
            crate::sections::interact::tool_fixed_button(Side::Left, key, rect);
            if clicked { chosen = Some(Point::Area(to)); }
        }
        chosen
    }

    /// Open the home fach of an area (Photos: the library fach).
    fn open_area_home(&mut self, area: crate::area_nav::Area) {
        use crate::{area_nav::Area, tool_placement::View};
        match area {
            Area::Photos => {
                let view = self.placement_view();
                if self.left_open() || self.request_panel_space(crate::panel_width::Panel::Left) { self.placement.view_mut(view).select_library(); self.set_left_open(true); }
            }
            Area::Darkroom => {
                if !self.darkroom_left_open && !self.request_panel_space(crate::panel_width::Panel::Left) { return; }
                self.placement.view_mut(View::Darkroom).select_library();
                self.darkroom_left_open = true;
            }
            Area::Print => {
                self.placement.view_mut(View::Print).select_library();
                self.print_room.left_closed = false;
            }
            Area::Merge => {
                if self.merge_area.left_closed && !self.request_panel_space(crate::panel_width::Panel::Left) { return; }
                self.placement.view_mut(View::Merge).select_library();
                self.merge_area.left_closed = false;
            }
        }
    }

    fn left_tool_rail(&mut self, ui: &mut egui::Ui) {
        use crate::{panel_zones::Side, tool_table};
        let open = self.rail_left_open();
        let view = self.area_view();
        let active = self.placement.view(view).left_tool();
        let has_image = if self.in_people() { self.has_photo() } else { self.current.is_some() || self.active_entry().is_some() };
        let marks = self.shown_marks();
        // right click on the rail: the option "Schienenpunkte beschriften" (registered first, so the points lie above it)
        let ground = ui.interact(ui.max_rect(), ui.id().with("rail-ground"), egui::Sense::click());
        crate::ui_overlap::cover(ui.layer_id(), ground.id);
        ground.context_menu(|ui| {
            crate::rail_labels::switch_row(ui);
        });
        let labels = crate::rail_labels::on();
        ui.vertical_centered(|ui| {
            // head of the rail: the logo (About graineo), and where the system has no menu bar the ☰ with the menu flyout
            self.brand.rail_logo(ui);
            if crate::menu::flyout_enabled() && self.menu.is_some() {
                crate::menu::rail_menu_button(ui);
            }
            let (icon, tip) = if open { (lr::Icon::CaretLeft, "Leiste einklappen") } else { (lr::Icon::CaretRight, "Leiste ausklappen") };
            let toggle = if labels {
                lr::tool_rail_button_labeled(ui, icon, Some(if open { "Einklappen" } else { "Ausklappen" }), false, true, false, "", false, 1.0)
            } else {
                lr::ghost_icon_button(ui, icon, lr::RAIL_BUTTON.y, lr::CHEVRON_GLYPH, false, true)
            };
            lr::tip_key(ui, &toggle, tip, "f7");
            crate::sections::interact::tool_fixed_button(Side::Left, "toggle", toggle.rect);
            if toggle.clicked() { self.toggle_left_rail(); }
            ui.add_space(8.0);
            let left: Vec<ToolTab> = self.placement.view(view).tools(Side::Left).iter().copied().filter(|t| tool_table::get(*t).group != tool_table::Group::Tasks).collect();
            let (with_areas, tools): (Vec<ToolTab>, Vec<ToolTab>) = left.into_iter().partition(|t| tool_table::stands_with_areas(*t));
            let mut chosen = self.rail_area_points(ui, has_image, &with_areas, marks);
            Self::task_rail_rule(ui);
            // a low window or a large interface: the area points stay, the trays that do not fit move into "⋯"
            let step = lr::RAIL_BUTTON.y + ui.spacing().item_spacing.y;
            let foot = lr::RAIL_BUTTON.y + 16.0 + if crate::graphics_api::software_active() { lr::ICON_BUTTON + ui.spacing().item_spacing.y } else { 0.0 } + if crate::second_window::available() { step } else { 0.0 };
            let room = ((ui.available_height() - foot) / step).floor().max(0.0) as usize;
            let shown = if tools.len() > room { room.saturating_sub(1) } else { tools.len() };
            for &tool in &tools[..shown] {
                let tip = tool_table::tooltip(tool);
                let (clicked, _) = self.rail_tool_button(ui, tool, Side::Left, open && active == Some(tool), has_image, marks.has(tool), &tip);
                if clicked { chosen = Some(Point::Tool(tool)); }
            }
            if shown < tools.len() {
                let more = lr::tool_rail_button_labeled(ui, lr::Icon::DotsThree, crate::rail_labels::on().then_some("Weitere"), false, true, false, &crate::tr("Weitere Werkzeuge"), false, 1.0);
                let max_height = (more.rect.top() - ui.ctx().content_rect().top()).max(120.0);
                egui::Popup::menu(&more).align(egui::RectAlign::RIGHT_START).show(|ui| {
                    lr::tool_menu(ui, max_height, |ui, menu| {
                        for &tool in &tools[shown..] {
                            let info = tool_table::get(tool);
                            if menu.row(ui, Some(info.icon), None, &crate::tr(info.title), "", open && active == Some(tool)) { chosen = Some(Point::Tool(tool)); }
                        }
                    });
                });
            }
            if let Some(point) = chosen {
                self.rail_press(point);
            }
        });
        // the graphics card badge ("Ohne Grafikkarte") sits at the foot of the rail, above the Activity point
        let software = crate::graphics_api::software_active();
        let tasks = self.placement.view(view).tools(Side::Left).iter().any(|t| tool_table::get(*t).group == tool_table::Group::Tasks);
        let second = crate::second_window::available();
        if tasks || software || second {
            let low = ui.available_height() < lr::RAIL_BUTTON.y + 16.0;
            let layout = if low { egui::Layout::top_down(egui::Align::Center) } else { egui::Layout::bottom_up(egui::Align::Center) };
            let chosen = ui.with_layout(layout, |ui| {
                if low { Self::task_rail_rule(ui); }
                let chosen = if tasks { self.task_rail_buttons(ui, Side::Left, active, open, !low) } else { None };
                if !low { Self::task_rail_rule(ui); }
                if second { self.second_window_button(ui); }
                crate::graphics_api::badge(ui);
                chosen
            }).inner;
            if let Some(tool) = chosen {
                self.rail_press(Point::Tool(tool));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_toggle_keeps_the_view_state_and_clears_peek() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.tab = crate::Tab::Develop;
        app.set_left_open(false);
        app.peek[2] = true;
        app.toggle_left_rail();
        assert!(!app.left_open() && !app.peek[2]);
        app.toggle_left_rail();
        assert!(app.left_open());
        app.toggle_left_rail();
        assert!(!app.left_open());
        assert!(crate::shortcuts::find("f7").is_some());
    }
    #[test]
    fn rail_shows_same_trays_open_and_closed_but_no_sources_or_moved_sections() {
        use crate::sections::model::{Arrangement, Side, Target, View};
        use crate::workspace::ToolTab;

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        let _ = crate::sections::interact::take_drawn_tool_rails_for_test();
        for (view, tab, tool) in [(View::Library, crate::Tab::Library, ToolTab::Versions), (View::Develop, crate::Tab::Develop, ToolTab::FilmLook)] {
            let original = crate::sections::runtime::arrangement(view);
            let mut arranged = Arrangement::default();
            assert!(arranged.move_to("edit/noise", Target::NewZone(Side::Left)));
            assert!(arranged.move_to("edit/tone", Target::Zone { side: Side::Left, zone: 1, index: 1 }));
            crate::sections::runtime::change_zones(view, false, |a| { *a = arranged.clone(); true });
            app.tab = tab;
            let placement_view = app.placement_view();
            let placement = app.placement.view_mut(placement_view);
            assert!(placement.move_to(tool, Side::Left));
            for selected_tool in [false, true] {
                if selected_tool { app.placement.view_mut(placement_view).select(tool); }
                else { app.placement.view_mut(placement_view).select_library(); }
                for open in [true, false] {
                    app.set_left_open(open);
                    crate::panel_zones::begin_frame(Some(view));
                    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1512.0, 900.0))), ..Default::default() };
                    let _ = crate::ui_test::run(&ctx, input, |ui| app.left_tool_rail(ui));
                    let rails = crate::sections::interact::take_drawn_tool_rails_for_test();
                    let rail = rails.iter().find(|r| r.side == Side::Left).expect("left rail");
                    let fixed: Vec<_> = rail.fixed.iter().map(|(key, _)| key.as_str()).collect();
                    assert!(fixed.contains(&"toggle") && fixed.contains(&"area:photos") && fixed.contains(&"area:darkroom"));
                    for source in ["source:all", "source:quick", "source:recent"] {
                        assert!(!fixed.contains(&source), "source {source}");
                    }
                    assert!(!fixed.iter().any(|key| key.starts_with("source:")));
                    assert!(!fixed.iter().any(|key| key.starts_with("section:")));
                    let tools: Vec<_> = rail.tools.iter().map(|(key, _)| key.as_str()).collect();
                    assert!(tools.contains(&crate::ui_memory::tool_key(tool)));
                    assert!(tools.contains(&crate::ui_memory::tool_key(ToolTab::Activity)));
                    assert_eq!(crate::sections::runtime::arrangement(view).zone_of("edit/noise"), Some((Side::Left, 1)));
                    assert_eq!(crate::sections::runtime::arrangement(view).zone_of("edit/tone"), Some((Side::Left, 1)));
                }
            }
            crate::sections::runtime::change_zones(view, false, |a| { *a = original; true });
        }
        crate::panel_zones::begin_frame(None);
    }

}
