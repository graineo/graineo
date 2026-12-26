//! Tool rail at the right edge: a narrow icon bar selects what the right panel shows.
//!
//! Groups (from the top): Edit, Film & Look · Crop, Masks, Retouch · Presets; Info at the top, Sensor at the bottom.
//! Tools that can be opened and left again (crop) open their panel on the right and the
//! mode in the image; a click on another tool applies and leaves them.

use eframe::egui;


use crate::workspace::ToolTab;
use crate::{lr, App, Tab};

/// Width of the rail (a surface of its own, see [`lr::RAIL_W`]).
pub const WIDTH: f32 = lr::RAIL_W;
/// Height of the panel's header (inner top margin 6 + header row 28 + air 8) that the rail leaves empty beside it while
/// the panel is open (the hairline between panel and rail runs the full height, 1.8 user).
pub const HEAD_SKIP: f32 = 42.0;

impl App {
    /// Width of the tool panel left of the rail (without gaps): one width for the library's Info panel, Develop's editing
    /// panels and the darkroom's fach, so switching tools, views or areas never moves the photo or the grid.
    pub(crate) fn right_panel_width(&self) -> f32 {
        self.panel_now.right
    }

    /// Active tool: the open crop mode and the sensor view take precedence.
    pub(crate) fn tool_rail_active(&self) -> ToolTab {
        let right = self.placement.view(self.placement_view()).right_tool();
        // the fach ORDNEN stands only where the view shows a collection in its own order: otherwise a tool still
        // assigned to this side (Info may stand on the left)
        let right = if right == ToolTab::Order && !self.order_offered() { self.placement.view(self.placement_view()).right_fallback() } else { right };
        if self.crop_mode.is_some() {
            ToolTab::Crop
        } else if self.tab == Tab::Sensor && right != ToolTab::Info && !right.is_task() {
            ToolTab::Sensor
        } else if self.in_people() && !right.is_task() && !matches!(right, ToolTab::FilmLook | ToolTab::History) {
            // people view: Info (the editing tools open the chosen face's photo in Develop)
            if self.placement.view(self.placement_view()).side(ToolTab::Info) == crate::panel_zones::Side::Right { ToolTab::Info } else { right }
        } else if right == ToolTab::Merge && self.merge_info().is_none() {
            // The photo is not merged any more: use a tool still assigned to this side.
            self.placement.view(self.placement_view()).right_fallback()
        } else {
            right
        }
    }

    /// Select a tool (click in the rail).
    pub(crate) fn choose_tool(&mut self, w: ToolTab) {
        let view = self.placement_view();
        // the library grid holds no fach of the open photo (the look): no click, key or menu chooses it there
        if !self.placement.view(view).accepts(w) { return; }
        if self.placement.view(view).side(w) == crate::panel_zones::Side::Left {
            if !self.left_open() && !self.request_panel_space(crate::panel_width::Panel::Left) { return; }
            if self.in_people() && !matches!(w, ToolTab::Info | ToolTab::FilmLook | ToolTab::History) && !w.is_task() {
                self.to_single_image();
                self.choose_tool(w);
                return;
            }
            if w == ToolTab::Info { self.navigation.finish(); }
            self.placement.view_mut(view).select(w);
            return;
        }
        if w == ToolTab::Sensor && !self.sensor_offered() {
            self.status = crate::tr("Nur für RAW-Dateien").to_string();
            return;
        }
        self.set_right_open(true);
        if !self.show_right { return; }
        match w {
            ToolTab::Crop => {
                if self.in_grid() {
                    self.to_single_image();
                    self.tool_open = Some(ToolTab::Crop);
                } else {
                    self.open_geo_tool(crate::align::GeoTool::Crop);
                }
            }
            // Masks and retouching are drawn into the image: in the grid the active photo opens in single image view
            ToolTab::Masks | ToolTab::Retouch if self.in_grid() => {
                self.to_single_image();
                self.set_current_tool(w);
            }
            ToolTab::Sensor => {
                if self.crop_mode.is_some() {
                    self.toggle_crop(true);
                }
                if self.in_grid() {
                    self.to_single_image();
                }
                let view = self.placement_view();
                if self.tab == Tab::Sensor && self.placement.view(view).right_tool() == ToolTab::Info {
                    // From Info back to the sensor view (do not switch it off).
                } else {
                    self.tab = if self.tab == Tab::Sensor { Tab::Develop } else { Tab::Sensor };
                }
                let view = self.placement_view();
                let state = self.placement.view(view);
                let anchor = if self.tab == Tab::Sensor { state.sensor_anchor() } else { state.right_fallback() };
                self.placement.view_mut(view).select(anchor);
            }
            _ => {
                if self.crop_mode.is_some() {
                    self.toggle_crop(true);
                }
                if w == ToolTab::Info {
                    self.navigation.finish();
                } else {
                    self.wb_picker = false;
                    if self.tab == Tab::Sensor && !w.is_task() {
                        self.tab = Tab::Develop;
                    }
                    if w != ToolTab::FilmLook {
                        self.profile_browser = false;
                    }
                }
                self.set_current_tool(w);
                // people view: an editing tool works on the chosen face's photo, in Develop
                if !matches!(w, ToolTab::Info | ToolTab::FilmLook | ToolTab::History) && !w.is_task() && self.in_people() {
                    self.to_single_image();
                    self.set_current_tool(w);
                }
                if matches!(w, ToolTab::Masks | ToolTab::Retouch) && self.in_grid() {
                    self.to_single_image();
                    self.set_current_tool(w);
                }
            }
        }
    }

    /// Open a pending tool as soon as the image is loaded (click from the grid).
    pub(crate) fn tool_rail_follow(&mut self) {
        if let Some(w) = self.tool_open {
            if self.current.is_some() && self.loading.is_none() {
                self.tool_open = None;
                self.choose_tool(w);
            }
        }
    }

    /// The icon bar itself.
    pub(crate) fn tool_rail(&mut self, ui: &mut egui::Ui) {
        // the active symbol shows as active only while its panel is open (the rail stays when it is closed)
        let panel_open = self.show_right || self.peek[3];
        let active = self.tool_rail_active();
        let has_image = if self.in_people() { self.has_photo() } else { self.current.is_some() || self.active_entry().is_some() };
        let mut chosen: Option<ToolTab> = None;
        // a dot under the tools that changed the photo shown (rail_marks.rs)
        let marks = self.shown_marks();
        let compare_blocks = self.compare_in_develop();
        let blocked_tip = lr::with_shortcut("Erst den Vergleich beenden", "compare_open");
        // 1.8 (user): beside the panel's header the rail holds only the panel's collapse button (a rail symbol, never
        // blue: no tool); the tools start below the header, open or closed, so the button keeps its place
        ui.add_space(6.0);
        let toggle = ui.vertical_centered(|ui| {
            // a plain chevron as the filmstrip's (same size and weight), so it never reads as a tool
            let (icon, tip) = if panel_open { (lr::Icon::CaretRight, "Leiste einklappen") } else { (lr::Icon::CaretLeft, "Leiste ausklappen") };
            let r = lr::ghost_icon_button(ui, icon, lr::RAIL_BUTTON.y, lr::CHEVRON_GLYPH, false, true);
            lr::tip_key(ui, &r, tip, "f8");
            crate::sections::interact::tool_fixed_button(crate::panel_zones::Side::Right, "toggle", r.rect);
            r.clicked()
        }).inner;
        if toggle {
            if panel_open {
                self.show_right = false;
                self.peek[3] = false;
            } else {
                self.set_right_open(true);
            }
        }
        ui.add_space((HEAD_SKIP - 6.0 - lr::RAIL_BUTTON.y).max(0.0));
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let tools = self.placement.view(self.placement_view()).tools(crate::panel_zones::Side::Right).to_vec();
            let mut last_group = None;
            for w in tools {
                if w == ToolTab::Sensor || crate::tool_table::get(w).group == crate::tool_table::Group::Tasks || (w == ToolTab::Merge && self.merge_info().is_none()) || (w == ToolTab::Order && !self.order_offered()) { continue; }
                let group = match w {
                    ToolTab::Info | ToolTab::Order => 0,
                    ToolTab::Edit | ToolTab::FilmLook => 1,
                    ToolTab::Crop | ToolTab::Masks | ToolTab::Retouch | ToolTab::Merge => 2,
                    _ => 3,
                };
                if last_group.is_some_and(|previous| previous != group) {
                    ui.add_space(4.0);
                    let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 1.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 0.0, lr::RULE());
                    ui.add_space(4.0);
                }
                last_group = Some(group);
                let tool_tip = crate::tool_table::tooltip(w);
                let blocked = compare_blocks && matches!(w, ToolTab::Crop | ToolTab::Masks | ToolTab::Retouch | ToolTab::Merge);
                let tip = if blocked { blocked_tip.as_str() } else { tool_tip.as_str() };
                let on = active == w && panel_open;
                let (clicked, rect) = self.rail_tool_button(ui, w, crate::panel_zones::Side::Right, on, has_image && !blocked, marks.has(w), tip);
                if on { self.rail_active_rect = Some(rect); }
                if clicked && !blocked { chosen = Some(w); }
            }
        });
        // bottom: Sensor; in a low window (large UI size) right below the tools instead of over them
        let low = ui.available_height() < lr::RAIL_BUTTON.y + 2.0 * 6.0;
        let layout = if low { egui::Layout::top_down(egui::Align::Center) } else { egui::Layout::bottom_up(egui::Align::Center) };
        ui.with_layout(layout, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let tasks = self.placement.view(self.placement_view()).tools(crate::panel_zones::Side::Right).iter().any(|t| crate::tool_table::get(*t).group == crate::tool_table::Group::Tasks);
            if low && tasks {
                Self::task_rail_rule(ui);
                if let Some(w) = self.task_rail_buttons(ui, crate::panel_zones::Side::Right, Some(active), panel_open, false) { chosen = Some(w); }
            }
            ui.add_space(6.0);
            let t_sensor = crate::tool_table::tooltip(ToolTab::Sensor);
            let offered = self.sensor_offered();
            let tip = if compare_blocks { blocked_tip.as_str() } else if !offered { crate::tr("Nur für RAW-Dateien") } else { t_sensor.as_str() };
            for (w, icon, tip, enabled) in [(ToolTab::Sensor, crate::tool_table::get(ToolTab::Sensor).icon, tip, has_image && offered && !compare_blocks)] {
                let on = active == w && panel_open;
                let response = lr::tool_rail_button_labeled_marker(ui, icon, None, on, enabled, false, tip, false, 1.0, (active == w).then_some((crate::panel_zones::Side::Right, panel_open)));
                let (clicked, rect) = (response.clicked() && enabled, response.rect);
                crate::sections::interact::tool_fixed_button(crate::panel_zones::Side::Right, "sensor", rect);
                if on {
                    self.rail_active_rect = Some(rect);
                }
                if clicked && enabled {
                    chosen = Some(w);
                }
            }
            if !low && tasks {
                if let Some(w) = self.task_rail_buttons(ui, crate::panel_zones::Side::Right, Some(active), panel_open, true) { chosen = Some(w); }
                Self::task_rail_rule(ui);
            }
        });
        if let Some(w) = chosen {
            // a panel tool clicked again closes its panel (as in the design); tools that are modes in the photo (crop,
            // masks, retouch, sensor) keep their own behaviour
            if w == active && panel_open && (matches!(w, ToolTab::Info | ToolTab::Edit | ToolTab::FilmLook | ToolTab::History | ToolTab::Versions | ToolTab::Order) || w.is_task()) {
                self.show_right = false;
            } else {
                self.choose_tool(w);
            }
        }
    }

    /// Header of the right panel: tool name.
    pub(crate) fn tool_header(&mut self, ui: &mut egui::Ui, w: ToolTab) {
        let title = crate::tr(crate::tool_table::get(w).title);
        // The former row "Auto · B&W · Reset" was removed: everything appeared twice –
        // "Auto" under Tone, color/black & white under Treatment, Reset at the bottom (⌥⇧⌘R).
        // copy, paste, reset all (1.7: in the header, design) for the editing trays
        let quick = self.current.is_some() && crate::edit_footer::shown_in(w) && self.tab != Tab::Sensor;
        let quick_enabled = self.active_entry() == self.current.as_ref().map(|c| c.index);
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            let row_left = ui.cursor().left();
            let row_y = ui.cursor().top() + 14.0;
            // the buttons first (right to left), the title then gets the room left of them and is cut with "…"
            // (1.7: a long title such as "FREISTELLEN & AUSRICHTEN" ran under the buttons)
            let buttons = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // 1.8 (user): the panel's collapse button sits at the top of the rail (tool_rail), no longer here
                ui.spacing_mut().item_spacing.x = 0.0;
                if quick {
                    self.edit_head_buttons(ui, quick_enabled, w == ToolTab::Edit);
                }
                if w == ToolTab::FilmLook && self.current.is_some() {
                    self.look_head_buttons(ui, quick_enabled);
                }
                if w == ToolTab::Activity {
                    // the active (filled) play button must not touch its neighbours
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let more = lr::ghost_icon_button(ui, lr::Icon::DotsThreeVertical, lr::ICON_BUTTON, 15.0, false, true);
                    lr::hover_tip(ui, &more, crate::tr("Weitere Aktionen"));
                    egui::Popup::menu(&more).align(egui::RectAlign::BOTTOM_END).show(|ui| {
                        if self.lib.import_note().is_some() && lr::menu_item(ui, crate::tr("Ergebnis zeigen"), "", true) { self.lib.import_note_open(); }
                        if lr::menu_item(ui, crate::tr("Erledigte Aufgaben leeren"), "", true) { self.notes.history.clear(); }
                    });
                    let paused = crate::bg_pause::paused();
                    let icon = if paused { lr::Icon::Play } else { lr::Icon::Pause };
                    let tip = if paused { crate::tr("Hintergrundarbeit fortsetzen") } else { crate::tr("Hintergrundarbeit anhalten – Importe, Export und was du ansiehst laufen weiter") };
                    let pause = lr::ghost_icon_button(ui, icon, lr::ICON_BUTTON, 15.0, paused, true);
                    lr::hover_tip(ui, &pause, tip);
                    if pause.clicked() { crate::bg_pause::toggle(); }
                    crate::help::info(ui, "activity-help", crate::tr("Aktivität"), &crate::help::ACTIVITY);
                }
                // INFO: copy and paste the metadata (metadata_copy_ui.rs), as BEARBEITEN does with the settings
                if w == ToolTab::Info && !self.in_people() {
                    self.metadata_head_buttons(ui);
                }
                if w == ToolTab::Crop {
                    crate::help::info(ui, "freistellen-hilfe", "Freistellen & Ausrichten", &crate::help::CROP_ALIGN);
                }
                // Bayer/X-Trans: one card for the whole tray (the X3F tray has its "?" in "View")
                if w == ToolTab::Sensor && self.sensor_raw_active() {
                    crate::help::info(ui, "sensor-ansicht", "Sensor-Ansicht", &crate::help::SENSOR_BAR);
                } else if w == ToolTab::Sensor {
                    // X3F: the card of the views (1.7: in the head, no longer alone in a row below "ANSICHT", R4)
                    crate::help::info(ui, "sensor-ansichten", "Ansichten", &crate::help::SENSOR_VIEWS);
                }
                // Look: the card in the head instead of beside the search field (R4); while comparing, that of the comparison
                if w == ToolTab::FilmLook {
                    if self.look_compare.on {
                        crate::help::info(ui, "look-compare-help", crate::tr("Looks vergleichen"), &crate::help::LOOK_COMPARE);
                    } else {
                        crate::help::info(ui, "film-look-browser-help", crate::tr("Look"), &crate::help::FILM_AND_LOOK);
                    }
                }
                // masks: the card in the head instead of a second heading "MASKEN" below it (R4)
                if w == ToolTab::Masks {
                    crate::help::info(ui, "local_masks", "Masken", &crate::help::LOCAL_MASKS);
                }
                // comparing in Develop: the panel edits the focused field – its file and place, so no other photo is changed
                if w != ToolTab::Info {
                    if let Some(t) = self.compare_panel_head() {
                        ui.add(egui::Label::new(egui::RichText::new(t).small().color(lr::TEXT_DIM())).truncate());
                    }
                }
            });
            let room = (buttons.response.rect.left() - 6.0 - row_left).max(0.0);
            let mut job = egui::text::LayoutJob::default();
            job.append(&title.to_uppercase(), 0.0, egui::TextFormat { font_id: lr::semibold(11.5), color: crate::lr::TEXT_STRONG(), extra_letter_spacing: 1.1, ..Default::default() });
            job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let g = ui.painter().layout_job(job);
            let tr = egui::Rect::from_min_size(egui::pos2(row_left, row_y - g.size().y / 2.0), g.size());
            ui.painter().galley(tr.min, g, crate::lr::TEXT_STRONG());
            let resp = ui.interact(tr, ui.scope_id().with("tool-title"), egui::Sense::hover());
            if title.chars().count() > 0 && tr.width() + 1.0 >= room {
                lr::hover_tip(ui, &resp, title);
            }
        });
    }

    /// "Versions" tool: the original and its virtual copies (own settings, same file).
    pub(crate) fn versions_panel(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &self.current else { return };
        let (file, active) = (self.entries[c.index].file, c.index);
        let versions: Vec<(usize, String, bool)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.file == file)
            .map(|(i, e)| (i, e.copy.clone().unwrap_or_else(|| "Original".to_string()), e.loaded && e.settings != develop::Settings::default()))
            .collect();
        let mut pick: Option<usize> = None;
        let mut new_copy = false;
        lr::panel(ui, |ui| {
            ui.add_space(4.0);
            for (i, name, edited) in &versions {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
                let p = ui.painter();
                if *i == active {
                    p.rect_filled(rect, 0.0, crate::lr::gray(0x3a));
                } else if resp.hovered() {
                    p.rect_filled(rect, 0.0, crate::lr::gray(0x26));
                }
                let color = if *i == active { crate::lr::TEXT_STRONG() } else { lr::TEXT() };
                p.text(rect.left_center() + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, crate::tr(name), egui::TextStyle::Body.resolve(ui.style()), color);
                if *edited {
                    lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.center().y), egui::vec2(13.0, 13.0)), lr::Icon::Pencil, lr::TEXT_DIM());
                }
                if resp.clicked() {
                    pick = Some(*i);
                }
            }
            ui.add_space(8.0);
            // not gold: the one main button of the window is "Export"
            let r = crate::web_limits::greyed(ui, crate::web_limits::Feature::VirtualCopy, |ui| crate::lr::secondary_button_full(ui, None, "Neue virtuelle Kopie"));
            crate::lr::tip_key(ui, &r, "Eigene Einstellungen, dieselbe Datei", "virtual_copy");
            if r.clicked() {
                new_copy = true;
            }
        });
        if let Some(i) = pick {
            self.select(i, false);
        }
        if new_copy {
            self.create_virtual_copy(None);
        }
    }
}

