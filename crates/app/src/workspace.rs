//! One workspace instead of modules: on the left the library sources,
//! in the middle grid or single image, at the bottom (in single image view) the film strip, on the right a
//! panel with the tabs "Info" (I) and "Edit" (E). Export is a dialog (⌘⇧E), the
//! sensor a view of the single image. Multi-selection: slider movements apply relatively to
//! all selected images ([`crate::multi_edit`]).

use eframe::egui;
use egui::Color32;

use crate::{library_ui, lr, App, Tab};

/// Tools of the right panel (icon bar at the edge, see `tool_rail.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolTab {
    /// Metadata, keywords, rating of the library
    Info,
    /// Development sliders in categories
    Edit,
    /// Film, look, paper, grain
    FilmLook,
    /// Crop, straighten, perspective (only shown while crop mode is open)
    Crop,
    /// local corrections
    Masks,
    /// retouching: heal, clone, red eyes, remove objects
    Retouch,
    /// Sensor view (measurements, calibration data)
    Sensor,
    /// virtual copies of the photo
    Versions,
    /// Global activity tray
    Activity,
    /// Global fach VERLAUF: the steps of the open photo, the last imports and exports (`history_tray.rs`)
    History,
    /// Fach ORDNEN of the library: chapters, "Beiseite" and the band of the own sequence of a collection (`order_tray.rs`)
    Order,
}

impl ToolTab {
    /// Belongs to editing the image (loads the active image, also in the grid)?
    pub fn editing(self) -> bool {
        !matches!(self, ToolTab::Info | ToolTab::Order) && !self.is_task()
    }

    /// A tray of the task group (activity, export …): global, never a mode, works without a photo.
    pub fn is_task(self) -> bool {
        crate::tool_table::get(self).group == crate::tool_table::Group::Tasks
    }
}

/// At startup with "Single photo" as the last module: open the remembered photo as soon as the list is there.
pub(crate) static RESTORE_SINGLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl App {
    /// Start in the single view where the last session ended (once; the grid stays if the photo no longer exists).
    pub(crate) fn restore_view(&mut self) {
        use std::sync::atomic::Ordering;
        if !RESTORE_SINGLE.load(Ordering::Relaxed) || !self.in_grid() {
            return;
        }
        // In the grid the photo list of Develop is only brought up to date on demand (see `update`), so it can stay
        // empty at the start and the single view never came back (found 29.11.2026): fill it once the library knows
        // its active photo.
        if self.entries.is_empty() {
            if self.lib.active_image().is_none() {
                return;
            }
            self.sync_source(false);
            if self.entries.is_empty() {
                return;
            }
        }
        RESTORE_SINGLE.store(false, Ordering::Relaxed);
        if self.lib.active_image().is_some_and(|b| self.entries.iter().any(|e| e.image == b)) {
            self.to_single_image();
            // the tool of the rail and the darkroom as they were left (ui_memory.rs); crop and sensor are modes of
            // their own and start as Edit
            if let Some((tool, darkroom)) = crate::ui_memory::RESTORE.lock().unwrap_or_else(|e| e.into_inner()).take() {
                if !matches!(tool, ToolTab::Crop | ToolTab::Sensor | ToolTab::Info | ToolTab::Order) {
                    self.tool_open = Some(tool);
                } else if tool == ToolTab::Info {
                    self.choose_tool(ToolTab::Info);
                }
                if darkroom {
                    self.darkroom.active = true;
                }
            }
        } else {
            engine::log("start: remembered photo not in the list, staying in the grid");
        }
    }

    /// Grid view active (otherwise single image or sensor view)?
    pub(crate) fn in_grid(&self) -> bool {
        self.tab == Tab::Library
    }

    /// Can "Markierte auswählen" choose something: does the grid, or the filmstrip of a single view, show a picked photo?
    pub(crate) fn shows_picked(&self) -> bool {
        if self.lib.import_open() || self.print_room.open || self.in_people() {
            false
        } else if self.in_grid() {
            self.lib.shows_picked()
        } else {
            self.entries.iter().any(|e| e.meta.flag == engine::meta::Flag::Pick)
        }
    }

    /// The people view is open in the grid: the chosen face's photo is the current photo of the app.
    pub(crate) fn in_people(&self) -> bool {
        self.in_grid() && crate::people_ui::is_open()
    }

    /// Is there a photo for Develop and the editing tools? In the people view: a chosen face.
    pub(crate) fn has_photo(&self) -> bool {
        if self.in_people() {
            return self.lib.people_focus().is_some();
        }
        self.active_entry().is_some()
    }

    /// A row of the left panel showing photos was clicked (library_ui.rs `show_source`): from the single view
    /// (Develop) to the grid of that source; a different source starts at the top of its grid.
    pub(crate) fn take_grid_request(&mut self) {
        let Some(changed) = self.lib.grid_requested.take() else { return };
        if self.in_grid() {
            return;
        }
        self.to_grid();
        self.show_library_fach();
        if changed {
            self.lib.grid_to_start();
        }
    }

    /// The left side of the view drawn now shows the library (BIBLIOTHEK, ORDNER, SAMMLUNGEN), open. Every way that
    /// means "the library" (a source clicked in Develop, the library button of an area, "show folder") ends here, so
    /// the fach the grid remembered (Verlauf, Aktivität) never comes back instead.
    pub(crate) fn show_library_fach(&mut self) {
        let view = self.placement_view();
        self.placement.view_mut(view).select_library();
        self.set_left_open(true);
    }

    /// End the modes that work on the one photo in Develop (crop, white balance picker, measuring field, the photo
    /// modes T and C). Every way out of the single image ends them here: the grid (`to_grid`), the darkroom
    /// (`enter_darkroom`) and Print (`open_print_room`), so none stays on unseen under another area.
    pub(crate) fn end_photo_modes(&mut self) {
        if self.crop_mode.is_some() {
            self.toggle_crop(true);
        }
        self.wb_picker = false;
        self.measure = false;
        crate::tone_eq_ui::end_adjust();
        crate::color_adjust::end();
    }

    /// Switch to the grid (G, Esc).
    pub(crate) fn to_grid(&mut self) {
        // back to the people view: the photo's settings are saved now (the view shows it from the library)
        if self.lib.people_pending() {
            self.save_current();
        }
        // (out of the merge area: to where it was entered from, not to the photo looked at last)
        if let Some(back) = self.merge_area.back.take().filter(|_| self.merge_area.active) {
            self.leave_merge_area();
            return self.merge_back_go(back, true);
        }
        // the photo just shown becomes the active one in the grid (and is scrolled to): the one selected in the
        // filmstrip, also while it is still loading (otherwise the grid went back to the photo loaded last)
        if let Some(b) = self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable).and_then(|i| self.entries.get(i)).map(|e| e.image) {
            self.lib.set_active(b);
            // comparing: the filmstrip's selection becomes the grid's, the comparison goes on in the library
            if self.lib.compare_open() {
                let mut images: Vec<i64> = self.entries.iter().filter(|e| e.selected).map(|e| e.image).collect();
                if !images.contains(&b) {
                    images.push(b);
                }
                self.lib.set_selection(b, &images);
            }
        }
        self.grid_as_left();
    }

    /// The grid as the library remembers it.
    pub(crate) fn grid_as_left(&mut self) {
        self.leave_darkroom();
        self.leave_merge_area();
        self.end_photo_modes();
        self.entries.iter_mut().for_each(|e| e.selected = false);
        self.grid = false;
        self.lib.loupe = false;
        self.tab = Tab::Library;
        self.lib.restore_grid();
        // left from the people view with "Foto öffnen": back to it as it was
        self.lib.resume_people();
        self.set_right_open(true);
        self.navigation.finish();
    }

    /// Switch to single image view (double click, Return).
    pub(crate) fn to_single_image(&mut self) {
        // from the people view: the chosen face's photo, and the way back to the view (`to_grid`)
        if self.in_grid() && crate::people_ui::is_open() {
            self.lib.people_to_develop();
        }
        self.grid = false;
        // from the grid with nothing selected: the photo in view, not one far away
        let from_grid = self.in_grid();
        if from_grid {
            self.lib.prepare_develop();
        }
        // single image, Develop and darkroom always have an active photo (the last active one)
        self.lib.keep_active();
        // the grid's selection moves into the filmstrip's marks (the single views' holder), once, here
        let adopted = from_grid.then(|| self.lib.target_images());
        if self.in_grid() {
            self.lib.remember_grid();
            self.zoom = 1.0;
            self.pan = egui::Vec2::ZERO;
            self.compare = false;
            self.loupe = false;
            self.show_before = false;
            self.show_camera_jpeg = false;
            self.navigation.finish();
            self.set_right_open(true);
        }
        if self.tab == Tab::Library {
            self.tab = Tab::Develop;
        }
        self.sync_source(false);
        if let Some(images) = adopted {
            let many = images.len() > 1;
            self.entries.iter_mut().for_each(|e| e.selected = many && images.contains(&e.image));
        }
    }

    /// Workspace keys that apply in both views (I, E, ⌘⇧E); in the grid additionally
    /// G (stays) and Esc.
    pub(crate) fn workspace_shortcuts(&mut self, ctx: &egui::Context) {
        if crate::film_look::dropdown::is_open(ctx) { return; }
        // a window above the app, the import, the people view and the slideshow (it takes the whole window) keep
        // every key; a Tab pressed meanwhile is spent, it must not move the panels once they are back
        if ctx.egui_wants_keyboard_input() || self.lib.import_open() || crate::key_scope::window_above(ctx) || (self.in_grid() && crate::people_ui::is_open()) || self.slideshow.takes_window() {
            self.tab_pressed = None;
            return;
        }
        // Print shows neither the grid nor the single image: of these keys only what it draws (the marks on its
        // filmstrip); its own keys are in print_strip.rs and print_host.rs
        if self.print_room.open {
            if crate::shortcuts::pressed(ctx, "strip_info") {
                self.toggle_strip_info();
            }
            return;
        }
        // Panels as in common photo apps (in the library and single image; Print takes Tab in `print_panel_keys`, the darkroom has its own Tab/F6–F8 in darkroom.rs):
        // Tab = side panels, ⇧Tab = all panels, F6–F8 individually
        let darkroom = self.own_area();
        // while the full preview is open these keys end it and bring their panels back (`reveal_from_preview`)
        use crate::full_preview::Reveal;
        if let Some(shift) = self.tab_pressed.take_if(|_| !darkroom && !self.print_room.open) {
            if !self.reveal_from_preview(ctx, if shift { Reveal::All } else { Reveal::Side }) {
                self.toggle_panels(shift);
            }
        }
        if !darkroom && crate::shortcuts::pressed(ctx, "f6") && !self.reveal_from_preview(ctx, Reveal::Strip) {
            self.show_filmstrip = !self.show_filmstrip;
        }
        if !darkroom && crate::shortcuts::pressed(ctx, "f7") && !self.reveal_from_preview(ctx, Reveal::Left) {
            self.set_left_open(!self.left_open());
        }
        if !darkroom && crate::shortcuts::pressed(ctx, "f8") && !self.reveal_from_preview(ctx, Reveal::Right) {
            self.set_right_open(!self.show_right);
        }
        // F: photo only; ⌥⇧F: into the full screen with it, or out of both; F11: only the window (full_preview.rs)
        if crate::shortcuts::pressed(ctx, "full_preview_screen") {
            self.full_preview_event(ctx, crate::full_preview::Event::Screen, "key");
        } else if crate::shortcuts::pressed(ctx, "full_preview") {
            self.full_preview_event(ctx, crate::full_preview::Event::PhotoOnly, "key");
        }
        #[cfg(not(target_os = "macos"))]
        if crate::shortcuts::pressed(ctx, "window_full_screen") {
            self.full_preview_event(ctx, crate::full_preview::Event::WindowToggle, "key");
        }
        if crate::shortcuts::pressed(ctx, "refresh_folder") {
            self.lib.refresh_viewed(true);
        }
        if crate::shortcuts::pressed(ctx, "quick_show") {
            self.lib.show_quick();
            self.to_grid();
        }
        if crate::shortcuts::pressed(ctx, "quick_save") { self.lib.quick_ask(true); }
        if crate::shortcuts::pressed(ctx, "quick_clear") { self.lib.quick_ask(false); }
        if crate::shortcuts::pressed(ctx, "tab_info") || (self.in_grid() && crate::shortcuts::pressed(ctx, "tab_info_grid")) {
            self.navigation.finish();
            self.choose_tool(ToolTab::Info);
        }
        if crate::shortcuts::pressed(ctx, "tab_edit") {
            self.choose_tool(ToolTab::Edit);
        }
        // ⇧⌘F / ⌥⌘F: Show in Finder / Show in library folder (active image)
        if crate::shortcuts::pressed(ctx, "show_in_finder") {
            self.show_in_finder();
        }
        if crate::shortcuts::pressed(ctx, "show_in_library_folder") {
            self.show_in_folder();
        }
        // Del / ⌫: delete selected photos (confirmation), in a collection only take them out of it (no question, ⌘Z);
        // not in crop, while drawing a mask, in the darkroom
        if crate::shortcuts::which(ctx, "delete_selected").is_some() && !self.confirm_delete && self.crop_mode.is_none() && !crate::masks_ui::painting(ctx) && !crate::masks_ui::takes_delete(ctx) && !crate::key_claim::delete_claimed(ctx) && !crate::retouch_ui::has_selection(ctx) && !self.own_area() {
            if self.lib.removable_collection().is_some() && !(self.in_grid() && self.lib.not_in_catalog_view()) {
                let ids = self.delete_targets();
                self.lib.remove_from_collection(ids);
            } else {
                self.request_delete();
            }
        }
        // L: lights dimmed → off → on, in every view (library too); the open comparison keeps L for its coupling
        if !self.compare_shown() && crate::shortcuts::pressed(ctx, "lights_out") {
            self.cycle_lights();
        }
        if crate::shortcuts::pressed(ctx, "strip_info") {
            self.toggle_strip_info();
        }
        if crate::shortcuts::pressed(ctx, "spinner_info") {
            crate::work_step::toggle_always();
        }
        if !self.in_grid() && crate::shortcuts::pressed(ctx, "info_overlay") {
            self.info_next();
        }
        // ⌘Q / Ctrl+Q: a real menu shortcut (`menu.rs`, Windows through `shortcut_without_menu`), not handled here
        if self.in_grid() {
            if crate::shortcuts::pressed(ctx, "export") {
                self.open_export();
            }
            if crate::shortcuts::pressed(ctx, "overview") {
                self.show_shortcuts = !self.show_shortcuts;
            }
        }
    }

    /// Right panel: header (tool name, quick actions) and content of the selected tool; the
    /// tool is selected by the icon bar at the right edge ([`App::tool_rail`]).
    pub(crate) fn tool_tray(&mut self, ui: &mut egui::Ui, side: crate::panel_zones::Side, active: ToolTab) -> Vec<library_ui::Action> {
        let _fach = crate::sections::api::FachTitle::set(crate::tr(crate::tool_table::get(active).title));
        ui.add_space(4.0);
        // 1.8: the tray's header lies on the window's ground above its cards, flush with their titles
        crate::sections::card::inset(ui, |ui| {
            self.tool_header(ui, active);
            // Multi-selection: hint only when several images are selected
            // in single image view the sliders only affect the shown photo: no hint there
            // (editing tools: the band "Selection: n photos" below the histogram, see multi_edit.rs)
            let n = if self.in_grid() && !self.in_people() { self.lib.photos_among(self.lib.target_images()) } else { 0 };
            let text = if n > 1 && active == ToolTab::Info { crate::trf!("{n} Fotos ausgewählt", n = n) } else { String::new() };
            if !text.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(&text)).small().color(crate::lr::ui_accent(Color32::from_rgb(0xe0, 0xc0, 0x70)))).truncate());
            }
        });
        // 1.7 (design): no tray has a rule under its header (correction 3: also Info, Sensor, Versions …)
        ui.add_space(4.0);
        match active {
            ToolTab::Activity => {
                self.activity_panel(ui, side);
                Vec::new()
            }
            ToolTab::History => {
                self.history_tray(ui, side);
                Vec::new()
            }
            ToolTab::Order => {
                self.order_tray(ui, side);
                Vec::new()
            }
            ToolTab::Info => {
                self.update_file_details();
                // the library's own scroll bar
                let grid = self.in_grid();
                // viewing a backup: take over the edit of the shown photo
                if let Some(e) = self.active_entry().and_then(|i| self.entries.get(i)) {
                    crate::backup_view_ui::info_section(ui, &e.path, e.copy.as_deref());
                }
                self.lib.info(ui, grid, side)
            }
            _ => {
                self.edit_panel(ui, side, active);
                Vec::new()
            }
        }
    }

    /// Details from the opened file for the Info panel (formerly a second "Metadata" in Edit), with the size in pixels
    /// as shown: output size upright (camera orientation, quarter turns) and after the crop.
    fn update_file_details(&mut self) {
        {
            {
                self.lib.file_details = self.current.as_ref().and_then(|c| {
                    let e = self.entries.get(c.index)?;
                    let mut details: Vec<(String, String)> = c.loaded.info.iter().map(|(k, v)| (k.clone(), crate::show_text(v))).collect();
                    let [fw, fh] = c.loaded.full_size;
                    if fw > 0 && fh > 0 {
                        let f = develop::geometry::Frame::from_settings(&e.settings, fw, fh, c.loaded.cal.orientation);
                        let (ow, oh) = f.oriented();
                        let px = |v: f32| v.round().max(1.0) as usize;
                        details.extend(crate::info_rows::size_details((px(ow), px(oh)), (px(f.w), px(f.h))));
                    }
                    Some((e.image, details))
                });
            }
        }
    }

    /// The trays not drawn this frame whose sections are on screen elsewhere – moved into a zone of a side panel
    /// (`panel_zones`) or detached as floating fields while Develop is active (design) – are drawn invisibly: only those
    /// sections show (`section_dock::fields_only`; a tray calls only those, `sections::dispatch`).
    pub(crate) fn tray_passes(&mut self, ui: &mut egui::Ui) {
        use crate::sections::host;
        let with_fields: &[&str] = if !self.in_grid() && self.show_right { &["edit"] } else { &[] };
        for tray in host::away_trays(with_fields, crate::panel_zones::tray_was_drawn) {
            match tray.as_str() {
                "edit" if self.current.is_some() => host::hidden(ui, |ui| self.develop_controls(ui, ToolTab::Edit)),
                "info" => {
                    self.update_file_details();
                    let grid = self.in_grid();
                    let mut actions = Vec::new();
                    let side = self.placement.view(self.placement_view()).side(ToolTab::Info);
                    host::hidden(ui, |ui| actions = self.lib.info(ui, grid, side));
                    self.library_actions(actions);
                }
                _ => {}
            }
        }
    }

    /// Content of the editing tool panels (also in the grid): Edit, Film & Look, Masks, Crop –
    /// the tool rail selects the panel.
    fn edit_panel(&mut self, ui: &mut egui::Ui, side: crate::panel_zones::Side, tool: ToolTab) {
        if side == crate::panel_zones::Side::Right && self.tab == Tab::Sensor {
            self.controls(ui);
            return;
        }
        // the display at the top of Edit and Masks, pinned above the scroll area (histogram_pin.rs); while another
        // photo of the same kind loads it stays in place, locked like the sliders
        {
            let loaded = self.current.as_ref().map(|c| c.index);
            let active = self.active_entry();
            let kind = |i: Option<usize>| i.and_then(|i| self.entries.get(i)).map(|e| engine::image_kind::of(&e.path));
            let shown = matches!(tool, ToolTab::Edit | ToolTab::Masks | ToolTab::Retouch) && (active == loaded || kind(active) == kind(loaded));
            self.pinned_histogram(ui, side, shown, active == loaded);
            // the masks card of the Masks tool below it, pinned the same way (tray_pin.rs)
            let masks = shown && tool == ToolTab::Masks;
            self.pinned_masks(ui, side, masks, active == loaded);
        }
        // copy / paste / reset sit in the tray's header since 1.7 (edit_footer.rs, tool_rail.rs `tool_header`)
        // Test hook: GRAINEO_SIDEBAR_SCROLL=<points> scrolls the Edit panel on the first draw (for screenshots)
        let ready = self.current.is_some() && self.loading.is_none();
        // placeholder frames (photo opened again, another photo loading) keep the scroll position (scroll_hold.rs); the
        // tray's scroll area as every tray's (sections::host), its content lays out its own column of cards
        crate::sections::host::TrayHost::new(ui).id_salt("bearbeiten").max_width().test_scroll(ui, "edit", ready).hold(if side == crate::panel_zones::Side::Left { "left-tool" } else { "edit" }).own_column().home(side, 0.0).show(ui, |ui| ((), self.edit_panel_content(ui, tool)));
    }

    /// Scrolled content of the Edit panel; returns true while only a placeholder stands in for the controls.
    fn edit_panel_content(&mut self, ui: &mut egui::Ui, tool: ToolTab) -> bool {
        let mut transient = false;
        // 1.8: every section a card, the rest (histogram, look row, a tool's own controls) on cards of its own
        crate::sticky::scope(ui, |ui| crate::sections::card::column_filled(ui, |ui| {
            if self.current.is_none() {
                transient = self.loading.is_some();
                let text = match self.not_developable.and_then(|i| self.entries.get(i)) {
                    Some(e) if e.state != 0 && self.lib.work_running() => crate::tr("Bibliothek wird gerade abgeglichen …").to_string(),
                    Some(e) if e.state == 2 => crate::tr("Original nicht erreichbar\nEntwickeln geht wieder, sobald der Speicherort verbunden ist.").to_string(),
                    Some(e) if e.state as i64 == library::merge::STATUS_VIRTUAL => crate::photo_state::merged_open_error(&e.path).unwrap_or_else(|| crate::state_message(e.state)),
                    Some(e) if e.state != 0 => crate::state_message(e.state),
                    Some(e) => crate::photo_state::unsupported_text(&e.path).unwrap_or_else(|| crate::trf!("{a} lässt sich nicht bearbeiten", a = e.format)),
                    // a heavily clipped Quattro spends seconds in the highlight rebuild: say so
                    None if self.loading.is_some() => match develop::highlight_rebuild::running_for() {
                        Some(t) => {
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                            crate::trf!("Lichter werden rekonstruiert … (seit {n} s)", n = t.as_secs())
                        }
                        None => crate::tr("Wird geladen …").to_string(),
                    },
                    None => crate::tr("Kein Foto gewählt").to_string(),
                };
                ui.label(egui::RichText::new(text).color(lr::TEXT_DIM()));
                return;
            }
            // Sliders always belong to the active image: while another one is loading, the old ones are only
            // visible disabled (same image kind) or not at all (other image kind – never Sigma sliders
            // for a RAF or vice versa)
            let loaded = self.current.as_ref().map(|c| c.index);
            let active = self.active_entry();
            let kind = |i: Option<usize>| i.and_then(|i| self.entries.get(i)).map(|e| engine::image_kind::of(&e.path));
            let pipeline = self.current.as_ref().map(|c| if c.loaded.facts.is_some() { "allgemein" } else { "Sigma" });
            log_path(active.and_then(|i| self.entries.get(i)).map(|e| e.name.as_str()).unwrap_or(""), kind(active), pipeline.unwrap_or("–"), active == loaded);
            if active != loaded {
                let name = active.and_then(|i| self.entries.get(i)).map(|e| e.name.clone()).unwrap_or_default();
                ui.label(egui::RichText::new(crate::trf!("{name} wird geladen …", name = name)).color(lr::TEXT_DIM()));
                if kind(active) != kind(loaded) {
                    transient = true;
                    return;
                }
                ui.add_enabled_ui(false, |ui| self.develop_controls(ui, tool));
                return;
            }
            // tools without the histogram: the band "Selection: n photos" at the top
            if matches!(tool, ToolTab::Crop | ToolTab::Versions) {
                self.multi_band_slot(ui);
            }
            match tool {
                ToolTab::Crop => self.crop_panel(ui),
                ToolTab::Versions => self.versions_panel(ui),
                part => self.develop_controls(ui, part),
            }
        }));
        transient
    }

    /// Test hook: `GRAINEO_SET_EV=<EV>` changes the exposure of the active image by this value
    /// 3 s after opening (like a slider; checks saving and multi-selection).
    pub(crate) fn test_helpers(&mut self, ctx: &egui::Context) {
        crate::export_summary::test_step(self, ctx);
        // Test hook (own data folder only): GRAINEO_LEFT_TEST="close@6;open@9;reveal=info/keywords@12" closes and
        // opens the left panel as its chevron does, or opens it as the symbol of a moved section does (once each)
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            if let Ok(plan) = engine::env::var("GRAINEO_LEFT_TEST") {
                thread_local!(static DONE: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) });
                let now = ctx.input(|i| i.time);
                for (n, step) in plan.split(';').enumerate() {
                    let Some((what, at)) = step.trim().rsplit_once('@') else { continue };
                    let Ok(at) = at.parse::<f64>() else { continue };
                    if now < at || DONE.with(|d| d.borrow().contains(&n)) {
                        continue;
                    }
                    DONE.with(|d| d.borrow_mut().push(n));
                    match what {
                        "close" => self.set_left_open(false),
                        "open" => self.set_left_open(true),
                        w => {
                            if let Some(item) = w.strip_prefix("reveal=") {
                                crate::panel_zones::reveal(item);
                                self.set_left_open(true);
                            }
                        }
                    }
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        // Test hook: GRAINEO_EXPORT_TEST=<folder>[@jpg|tif|png|jxl|jxl-lossless] exports all images there 3 s after start (default JPEG)
        static EXPORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Ok(dir) = engine::env::var("GRAINEO_EXPORT_TEST") {
            // GRAINEO_EXPORT_TEST_AT=<s>: start later than 3 s (after other test hooks changed the settings)
            let at = engine::env::var("GRAINEO_EXPORT_TEST_AT").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(3.0);
            // In the grid the photo list follows the library only on demand (keys, menu commands): a folder opened by
            // `GRAINEO_DIR_LATER` is listed in the background and never reached `entries`, so the export did not start.
            // Like any action of the grid, the hook brings the list up to date first, and waits until the list has
            // rested for a second (a folder still being listed is not exported in part).
            static LIST: std::sync::Mutex<Option<(u64, f64)>> = std::sync::Mutex::new(None);
            let now = ctx.input(|i| i.time);
            if !EXPORT.load(std::sync::atomic::Ordering::Relaxed) && now > at {
                self.sync_source(false);
            }
            let rested = {
                let mut l = LIST.lock().unwrap();
                let v = self.lib.list_version();
                match *l {
                    Some((seen, since)) if seen == v => now - since >= 1.0,
                    _ => {
                        *l = Some((v, now));
                        false
                    }
                }
            };
            if !EXPORT.load(std::sync::atomic::Ordering::Relaxed) && now > at && rested && !self.entries.is_empty() {
                EXPORT.store(true, std::sync::atomic::Ordering::Relaxed);
                let (dir, kind) = dir.rsplit_once('@').unwrap_or((dir.as_str(), "jpg"));
                self.export_format = match kind {
                    "tif" => develop::export::Format::Tiff16,
                    "png" => develop::export::Format::Png16,
                    "jxl" => develop::export::Format::JXL_DEFAULT,
                    "jxl-lossless" => develop::export::Format::Jxl { quality: 92, lossless: true, bits16: true },
                    "webp" => develop::export::Format::WEBP_DEFAULT,
                    "webp-lossless" => develop::export::Format::Webp { quality: 90, lossless: true },
                    _ => develop::export::Format::Jpeg { quality: 92 },
                };
                self.export_dir = Some(std::path::PathBuf::from(dir));
                // GRAINEO_EXPORT_TEST_ENGINE=spp: Sigma photos with the SPP engine (the default of the dialog), otherwise own
                // GRAINEO_EXPORT_TEST_META=none|shooting|all: the metadata level (otherwise as chosen in the dialog)
                match engine::env::var("GRAINEO_EXPORT_TEST_META").as_deref() {
                    Ok("none") => self.export_options.metadata = develop::export::Metadata::None,
                    Ok("shooting") => self.export_options.metadata = develop::export::Metadata::Shooting,
                    Ok("all") => self.export_options.metadata = develop::export::Metadata::All,
                    _ => {}
                }
                self.export_engine = if engine::env::var("GRAINEO_EXPORT_TEST_ENGINE").as_deref() == Ok("spp") { develop::export::Engine::Spp } else { develop::export::Engine::Own };
                let all: Vec<usize> = (0..self.entries.len()).collect();
                self.export(all);
            }
            // keep frames coming until the export starts (an idle window draws no frame)
            if !EXPORT.load(std::sync::atomic::Ordering::Relaxed) {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        // Test hook: GRAINEO_DIALOG=<name> opens a dialog 4 s after start (screenshots)
        static DIALOG_SHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Ok(name) = engine::env::var("GRAINEO_DIALOG") {
            if !DIALOG_SHOT.load(std::sync::atomic::Ordering::Relaxed) && ctx.input(|i| i.time) > 4.0 {
                DIALOG_SHOT.store(true, std::sync::atomic::Ordering::Relaxed);
                match name.as_str() {
                    "delete" => self.confirm_delete = true,
                    "delete-selection" => self.request_delete(),
                    "export" => {
                        // GRAINEO_EXPORT_FORMAT=jpg|tif|png|jxl|webp preselects the format (screenshots of the format rows)
                        if let Ok(f) = engine::env::var("GRAINEO_EXPORT_FORMAT") {
                            self.export_format = match f.as_str() {
                                "tif" => develop::export::Format::Tiff16,
                                "png" => develop::export::Format::Png16,
                                "jxl" => develop::export::Format::JXL_DEFAULT,
                                "webp" => develop::export::Format::WEBP_DEFAULT,
                                _ => develop::export::Format::Jpeg { quality: 92 },
                            };
                        }
                        self.open_export()
                    }
                    // all photos of the shown grid (at most nine) in the HDR dialog
                    "hdr" => crate::hdr_ui::ask(crate::merge_kind::Kind::Hdr, self.lib.hdr_test_candidates()),
                    // the merge area, as "Alle Reihen zusammenfügen …" opens it
                    "hdr-all" => crate::hdr_ui::open_area_next(),
                    "copy" => self.copy_dialog = true,
                    "transfer" => self.open_transfer_dialog(),
                    "shortcuts" => self.show_shortcuts = true,
                    "report-bug" => crate::bug_report::open(false),
                    "import" => self.lib.open_import(ctx),
                    "lens-wizard" => crate::lens_wizard::start_test(ctx),
                    "lens-assign" => crate::lens_assign::request(crate::lens_assign::Request::Assign),
                    "lenses" => crate::lens_assign::request(crate::lens_assign::Request::Room),
                    "names" => crate::people_ui::open(),
                    "suggestions" => crate::people_ui::open_at(crate::people_ui::ToolTab::Suggestions),
                    "untitled" => crate::people_ui::open_at(crate::people_ui::ToolTab::Untitled),
                    "people" => crate::people_ui::open_at(crate::people_ui::ToolTab::People),
                    others => self.lib.test_dialog(ctx, others),
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        // Test hook: GRAINEO_DIR_LATER=<folder> opens it 4 s after start like ⌘O
        static FOLDER_SHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Ok(dir) = engine::env::var("GRAINEO_DIR_LATER") {
            if !FOLDER_SHOT.load(std::sync::atomic::Ordering::Relaxed) && ctx.input(|i| i.time) > 4.0 {
                FOLDER_SHOT.store(true, std::sync::atomic::Ordering::Relaxed);
                self.open_folder_inner(std::path::PathBuf::from(dir));
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        // Test hook (only with GRAINEO_DATA_DIR): GRAINEO_ADD_FOLDER="<folder>@<s>;<folder>@<s>" adds each folder to the
        // library like "+" (job "folder") at that second, for timing measurements of what follows an added folder
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            if let Ok(spec) = engine::env::var("GRAINEO_ADD_FOLDER") {
                static ADDED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                let k = ADDED.load(std::sync::atomic::Ordering::Relaxed);
                if let Some((dir, at)) = spec.split(';').nth(k).and_then(|e| e.rsplit_once('@')) {
                    if at.parse::<f64>().is_ok_and(|t| ctx.input(|i| i.time) > t) {
                        ADDED.store(k + 1, std::sync::atomic::Ordering::Relaxed);
                        eprintln!("add-folder test: {dir}");
                        self.lib.add_whole_from_open(ctx, std::path::PathBuf::from(dir));
                    }
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
            }
        }
        // Test hook: GRAINEO_PEOPLE_TEST="…;back=<s>": opened from People, back to it after <s> seconds (screenshots)
        if let Some(t) = engine::env::var("GRAINEO_PEOPLE_TEST").ok().and_then(|v| v.split(';').find_map(|p| p.strip_prefix("back=")?.parse::<f64>().ok())) {
            if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && !self.in_grid() && self.lib.people_pending() && ctx.input(|i| i.time) > t {
                self.to_grid();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        // Test hook: GRAINEO_SET_MONO="0@1.5,1@6,mode=Vivid@7" sets "Treatment" (colour 0 / black & white 1) or the
        // Sigma colour mode of the open photo the given seconds after it is shown (outdated intermediate images after a
        // change, see `spp_accept.rs`); `nr=0.75@8` sets both noise sliders, `ev=0.5@9` adds exposure (`preview_hold.rs`);
        // for latency measurements (`GRAINEO_EDIT_LOG=1`): `evset=0.3` sets exposure, `mix=4:1:0.5` a colour mixer point
        // (range, property, value), `return=` "Lichter zurückholen" (0 … 1, `auto`), `clarity=`, `vibrance=` (−1 … 1) and `teq=` (tone equalizer "Ausgleich", EV)
        if let (Ok(spec), Some(i)) = (engine::env::var("GRAINEO_SET_MONO"), self.current.as_ref().map(|c| c.index).filter(|_| self.loading.is_none())) {
            static STEP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let steps: Vec<(String, f64)> = spec.split(',').filter_map(|p| p.rsplit_once('@').and_then(|(m, t)| Some((m.trim().to_string(), t.trim().parse().ok()?)))).collect();
            let n = STEP.load(std::sync::atomic::Ordering::Relaxed);
            if let Some((what, at)) = steps.get(n) {
                let since = ctx.input(|i| i.time) - self.shown_at;
                if since >= *at {
                    let s = &mut self.entries[i].settings;
                    if let Some(v) = what.strip_prefix("nr=").and_then(|v| v.parse::<f64>().ok()) {
                        // both noise sliders (0 … 1), as dragging them does
                        (s.nr_luma, s.nr_chroma) = (v, v);
                    } else if let Some(v) = what.strip_prefix("ev=").and_then(|v| v.parse::<f64>().ok()) {
                        s.exposure += v;
                    } else if let Some(v) = what.strip_prefix("evset=").and_then(|v| v.parse::<f64>().ok()) {
                        s.exposure = v;
                    } else if let Some(m) = what.strip_prefix("mix=") {
                        // colour mixer point `<range 0…7>:<property 0…2>:<value −1…1>`, as dragging a point of the band
                        let p: Vec<&str> = m.split(':').collect();
                        if let [n, t, v] = p[..] {
                            if let (Ok(n), Ok(t), Ok(v)) = (n.parse::<usize>(), t.parse::<usize>(), v.parse::<f32>()) {
                                s.hsl[n.min(7)][t.min(2)] = v.clamp(-1.0, 1.0);
                            }
                        }
                    } else if let Some(v) = what.strip_prefix("return=") {
                        // slider "Lichter zurückholen": 0 … 1 or `auto`
                        match v.parse::<f32>() {
                            Ok(v) => develop::highlight_return::set_own(s, v),
                            Err(_) => develop::highlight_return::set_auto(s),
                        }
                    } else if let Some(v) = what.strip_prefix("clarity=").and_then(|v| v.parse::<f32>().ok()) {
                        s.clarity = v;
                    } else if let Some(v) = what.strip_prefix("vibrance=").and_then(|v| v.parse::<f32>().ok()) {
                        s.vibrance = v;
                    } else if let Some(v) = what.strip_prefix("teq=").and_then(|v| v.parse::<f32>().ok()) {
                        // tone equalizer: main slider "Ausgleich" in EV
                        s.tone_eq.amount = v;
                    } else {
                        match what.strip_prefix("mode=") {
                            Some(m) => s.color_mode = Some(m.to_string()),
                            None => develop::process::set_monochrome(s, what == "1"),
                        }
                    }
                    engine::log(&format!("test: treatment {} colour mode {:?} after {since:.2} s", if s.monochrome { "black & white" } else { "colour" }, s.color_mode));
                    STEP.store(n + 1, std::sync::atomic::Ordering::Relaxed);
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(20));
            }
        }
        self.settings_patch_test(ctx);
        // Test hook: GRAINEO_SET_HDR=<stops> switches HDR on with this "Leuchtkraft" 2 s after opening (zoom tests of
        // the EDR display without merging a bracket first; only with GRAINEO_DATA_DIR)
        static HDR_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Some(stops) = engine::env::var("GRAINEO_SET_HDR").ok().and_then(|v| v.parse::<f32>().ok()).filter(|_| engine::env::var_os("GRAINEO_DATA_DIR").is_some()) {
            if !HDR_DONE.load(std::sync::atomic::Ordering::Relaxed) && self.loading.is_none() {
                if let Some(i) = self.current.as_ref().map(|c| c.index) {
                    if ctx.input(|i| i.time) - self.shown_at > 2.0 {
                        let s = &mut self.entries[i].settings;
                        s.hdr.on = Some(true);
                        s.hdr.headroom = stops;
                        HDR_DONE.store(true, std::sync::atomic::Ordering::Relaxed);
                        engine::log(&format!("test: HDR on, headroom {stops}"));
                    } else {
                        ctx.request_repaint_after(std::time::Duration::from_millis(200));
                    }
                }
            }
        }
        // Test hook: GRAINEO_SET_HL=segments switches the highlight reconstruction to "large areas" 2 s after opening
        // (before/after screenshots; only with GRAINEO_DATA_DIR)
        static HL_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if engine::env::var("GRAINEO_SET_HL").as_deref() == Ok("segments") && engine::env::var_os("GRAINEO_DATA_DIR").is_some() && !HL_DONE.load(std::sync::atomic::Ordering::Relaxed) && self.loading.is_none() {
            if let Some(i) = self.current.as_ref().map(|c| c.index) {
                if ctx.input(|i| i.time) - self.shown_at > 2.0 {
                    self.entries[i].settings.raw.highlight_recovery = develop::HighlightRecovery::Segments;
                    HL_DONE.store(true, std::sync::atomic::Ordering::Relaxed);
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
            }
        }
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let Some(ev) = engine::env::var("GRAINEO_SET_EV").ok().and_then(|v| v.parse::<f64>().ok()) else { return };
        if DONE.load(std::sync::atomic::Ordering::Relaxed) || self.loading.is_some() {
            return;
        }
        let Some(i) = self.current.as_ref().map(|c| c.index) else { return };
        if ctx.input(|i| i.time) - self.shown_at > 3.0 {
            self.entries[i].settings.exposure += ev;
            DONE.store(true, std::sync::atomic::Ordering::Relaxed);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// Active image (index in the film strip), even if it cannot be developed.
    pub(crate) fn active_entry(&self) -> Option<usize> {
        // people view: the chosen face's photo is the current one (none without a chosen face)
        if self.in_people() {
            let b = self.lib.people_focus()?;
            return self.entries.iter().position(|e| e.image == b);
        }
        if self.in_grid() {
            let b = self.lib.active_image()?;
            return self.entries.iter().position(|e| e.image == b);
        }
        self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable).or_else(|| {
            let b = self.lib.active_image()?;
            self.entries.iter().position(|e| e.image == b)
        })
    }

    pub(crate) fn show_in_finder(&mut self) {
        if let Some(e) = self.active_entry().and_then(|i| self.entries.get(i)) {
            // a merged photo is no file: nothing to show (the grid menu greys the entry with the reason)
            if e.state as i64 == library::merge::STATUS_VIRTUAL {
                self.status = crate::tr(crate::library_ui::NOT_A_FILE).to_string();
                return;
            }
            crate::system::show(&e.path);
        }
    }

    pub(crate) fn show_in_folder(&mut self) {
        if let Some(b) = self.active_entry().and_then(|i| self.entries.get(i)).map(|e| e.image) {
            self.show_library_fach();
            self.lib.show_folder(b);
        }
    }

    /// Create a virtual copy (grid, single image, film strip, menu, darkroom): `image` or the active
    /// photo. The copy takes over the current settings (for example to try another film
    /// without losing the first version) and is opened in single image view right away.
    pub(crate) fn create_virtual_copy(&mut self, image: Option<i64>) {
        let Some(source) = image.or_else(|| self.active_entry().and_then(|i| self.entries.get(i)).map(|e| e.image)) else { return };
        // a virtual copy lives in the library: refused in the browser (no library at all) and for a photo of a viewed
        // folder (before: "keine Bibliothek" error)
        if let Some(why) = crate::web_limits::reason(crate::web_limits::Feature::VirtualCopy) {
            self.status = why;
            return;
        }
        if crate::library_ui::needs_library(&[source]) {
            self.status = crate::library_ui::view_folder_guard::reason();
            return;
        }
        let single = !self.in_grid();
        self.save_current();
        let of = self.entries.iter().position(|e| e.image == source);
        if let Some(v) = of {
            self.ensure_entry(v);
        }
        let settings = of.map(|v| (self.entries[v].settings.clone(), self.entries[v].meta.clone()));
        // the background writes to the library; it continues in `copy_done`
        self.copy_pending = Some((source, single, settings));
        if !self.lib.create_copy_for(source) {
            self.copy_done(source, Err(crate::tr("keine Bibliothek").into()));
        }
    }

    /// The virtual copy is in the library: take over the source's settings and show the copy.
    pub(crate) fn copy_done(&mut self, source: i64, r: Result<i64, String>) {
        let (single, settings) = match self.copy_pending.take() {
            Some((q, e, s)) if q == source => (e, s),
            others => {
                self.copy_pending = others;
                (false, None)
            }
        };
        match r {
            Ok(id) => {
                self.sync_source(true);
                if let Some(pos) = self.entries.iter().position(|e| e.image == id) {
                    self.ensure_entry(pos);
                    if let Some((s, m)) = settings {
                        self.entries[pos].settings = s;
                        self.entries[pos].meta = m;
                        if let Err(e) = crate::save_entry(&self.entries[pos]) {
                            self.status = crate::trf!("Kopie: Einstellungen nicht gespeichert ({e})", e = e);
                        }
                    }
                    // made from a step of the develop history: the copy's history starts there
                    self.history_version_done(source, pos);
                    self.lib.set_active(id);
                    if single {
                        self.select(pos, false);
                    }
                }
            }
            Err(e) => self.status = crate::trf!("Kopie: {e}", e = e),
        }
    }

    /// Context menu on an image or thumbnail (single image, film strip).
    pub(crate) fn image_context_menu(&mut self, ui: &mut egui::Ui) {
        let Some(i) = self.current.as_ref().map(|c| c.index).or(self.loading) else { return };
        if let Some(m) = self.lib.photo_menu_for(ui, self.entries[i].image, self.menu_images(i)) {
            self.photo_command(ui.ctx(), i, m);
        }
    }

    /// The photos the menu of entry `i` (filmstrip, single image) acts on: the selection if it belongs to it, else it alone.
    pub(crate) fn menu_images(&self, i: usize) -> Vec<i64> {
        let sel = self.selection();
        if sel.contains(&i) { sel.iter().map(|&k| self.entries[k].image).collect() } else { vec![self.entries[i].image] }
    }

    /// Command from the context menu of a photo in the filmstrip or the single image (same menu as the grid): it applies
    /// to the selection if the photo belongs to it, otherwise to this photo alone.
    pub(crate) fn photo_command(&mut self, ctx: &egui::Context, i: usize, m: crate::library_ui::Menu) {
        let image = self.entries[i].image;
        let sel = self.selection();
        let images = self.menu_images(i);
        self.lib.set_selection(image, &images);
        // these act on the selection of the strip, which always contains the open photo: a photo clicked beside the
        // selection is opened first, or they would act on the one open before
        use crate::library_ui::Menu;
        if !self.in_grid() && !sel.contains(&i) && matches!(m, Menu::Export | Menu::Print | Menu::Slideshow | Menu::SlideshowOn(_) | Menu::PasteSettings | Menu::UpdateProcess | Menu::Delete) {
            let shown = self.visible();
            self.click_entry(i, &shown, false, false);
        }
        let a = self.lib.menu_external(m, ctx);
        self.library_actions(a);
    }

    /// Distance of the messages (and the update notice) from the bottom edge: above the filmstrip.
    pub(crate) fn message_bottom(&self) -> f32 {
        if self.in_grid() || !self.show_filmstrip { 16.0 } else { self.strip_height + 8.0 }
    }

    /// Messages (`status`) go to the activity list (`activity::Notes::message`): errors stay there until closed,
    /// everything else is listed under "Erledigt". Taken once, so the same error a second time is reported again.
    pub(crate) fn take_status(&mut self, ctx: &egui::Context) {
        if self.status.is_empty() {
            return;
        }
        let s = std::mem::take(&mut self.status);
        let now = ctx.input(|i| i.time);
        self.notes.message(&s, now);
    }

    /// Key I: the info bar in the photo, 1 row → 2 rows → 4 rows → off (info_bar.rs).
    pub(crate) fn info_next(&mut self) {
        self.info_level = crate::info_bar::next_level(self.info_level);
    }

    /// Conditions of the photo at `i` (see `photo_state`): the remembered ones plus those that follow from the
    /// library state and the settings (original not reachable, look missing).
    pub(crate) fn photo_notices(&self, i: usize) -> Vec<crate::photo_state::Notice> {
        let Some(e) = self.entries.get(i) else { return Vec::new() };
        let mut v = crate::photo_state::get(&e.path);
        if matches!(e.state, 1 | 2) && !(self.lib.work_running()) {
            v.push(crate::photo_state::original(e.state));
        }
        if let Some(w) = rawdev::film_profiles::missing(&e.settings) {
            v.push(crate::photo_state::look(&w));
        }
        v.extend(self.engine_notices(i));
        v
    }

    /// Number of selected images (grid or film strip).
    pub(crate) fn selection_count(&self) -> usize {
        if self.in_grid() { return self.lib.target_images().len(); }
        let raster = self.lib.selection().len();
        let strip = self.entries.iter().filter(|e| e.selected).count();
        raster.max(strip)
    }

    /// Run library actions.
    pub(crate) fn library_actions(&mut self, actions: Vec<library_ui::Action>) {
        // In the grid the photo list follows only on demand – an action may act on it
        if self.in_grid() && !actions.is_empty() {
            self.sync_source(false);
        }
        for a in actions {
            match a {
                library_ui::Action::Develop => self.to_single_image(),
                library_ui::Action::OpenMerged { image, frame } => self.look_into_merged(image, frame),
                library_ui::Action::PickFor(image) => self.merge_pick_for(image),
                library_ui::Action::PickEnd { take } => self.merge_pick_end(take),
                library_ui::Action::OpenOrder => self.open_order_tray(),
                // the selection changed: the sync above is all it needs (a click in the library changes no fach)
                library_ui::Action::Selection => {}
                library_ui::Action::Export => self.open_export(),
                library_ui::Action::Print => self.open_print_room(None, None),
                library_ui::Action::Rated(w) => self.adopt_values(&w),
                library_ui::Action::Status(t) => self.status = t,
                library_ui::Action::ActivityDone { text, target } => self.notes.complete(text, self.egui_ctx.input(|i| i.time), target),
                library_ui::Action::VirtualCopy(b) => self.copies_of_photos(b),
                library_ui::Action::CopiesCreated(made, error) => self.copies_done(made, error),
                library_ui::Action::Treat(t) => self.treat_photos(t),
                library_ui::Action::AllLooks => {
                    // the looks belong to the open photo; the selection goes along as the marks of the filmstrip
                    if self.in_grid() {
                        self.to_single_image();
                    }
                    self.choose_tool(ToolTab::FilmLook);
                }
                library_ui::Action::Delete => self.request_delete(),
                library_ui::Action::CopyCreated(source, r) => self.copy_done(source, r),
                library_ui::Action::FacesChanged => self.faces_cache = None,
                library_ui::Action::CopySettings(image) => {
                    // the dialog takes the settings of this photo (it need not be open)
                    if let Some(i) = self.entries.iter().position(|e| e.image == image) {
                        self.ensure_entry(i);
                        self.copy_from = Some(i);
                        self.copy_dialog = true;
                    }
                }
                library_ui::Action::PasteSettings => self.paste_settings(),
                library_ui::Action::Auto(m) => {
                    let autos = engine::auto::Auto::ALL.into_iter().enumerate().filter(|(i, _)| m & (1 << i) != 0).map(|(_, a)| a).collect();
                    let now = self.egui_ctx.input(|i| i.time);
                    self.run_auto_library(autos, now);
                }
                library_ui::Action::BatchRename => {
                    self.save_current();
                    let ctx = self.egui_ctx.clone();
                    self.lib.batch_rename_start(&ctx);
                }
                library_ui::Action::PathsChanged(moved) => self.paths_changed(&moved),
                library_ui::Action::UpdateProcess => self.update_process_selection(),
                library_ui::Action::Turn(clockwise) => self.rotate_selection(clockwise),
                library_ui::Action::ShowFolder(image) => {
                    if !self.in_grid() {
                        self.to_grid();
                    }
                    self.show_library_fach();
                    self.lib.show_folder(image);
                }
                // import with a preset: previews in the background, with their own key (a multi-edit does not cancel them)
                library_ui::Action::Redevelop(images) => self.worker.send(engine::jobs::Job::Thumbnails { images: images.into_iter().map(|(i, f, p, s)| (i, f, p, s, None)).collect(), latest: engine::live::Latest::new(1, engine::live::Counter::new(1)), large: true, visible: false }),
            }
        }
    }
}

/// Log (GRAINEO_LOG): which path is shown for the active image – only on change.
fn log_path(name: &str, kind: Option<engine::image_kind::ImageKind>, pipeline: &str, loaded: bool) {
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let t = crate::trf!("{name}: {a} → Regler {route}{b}", name = name, a = kind.map_or("–", |a| crate::tr(a.name_key())), route = pipeline, b = if loaded { "" } else { crate::tr(" (lädt, gesperrt)") });
    let mut z = LAST.lock().unwrap();
    if *z != t {
        engine::log(&format!("edit: {t}"));
        *z = t;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App as _;

    #[test]
    fn each_view_keeps_its_selected_tool() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.tab = Tab::Develop;
        app.choose_tool(ToolTab::Versions);
        app.tab = Tab::Library;
        app.choose_tool(ToolTab::Info);
        app.to_single_image();
        assert_eq!(app.current_tool(), ToolTab::Versions);
        app.to_grid();
        assert_eq!(app.current_tool(), ToolTab::Info);
    }
    #[test]
    fn choosing_a_tool_opens_only_its_assigned_side() {
        use crate::panel_zones::Side;
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.tab = Tab::Develop;
        app.set_left_open(false);
        app.show_right = false;
        app.choose_tool(ToolTab::FilmLook);
        assert!(app.left_open());
        assert!(!app.show_right);
        assert_eq!(app.placement.view(app.placement_view()).left_tool(), Some(ToolTab::FilmLook));
        app.choose_tool(ToolTab::Info);
        assert!(app.show_right);
        assert_eq!(app.placement.view(app.placement_view()).right_tool(), ToolTab::Info);
        assert_eq!(app.placement.view(app.placement_view()).left_tool(), Some(ToolTab::FilmLook));
        assert_eq!(app.placement.view(app.placement_view()).side(ToolTab::Info), Side::Right);
    }

    #[test]
    fn grid_tracks_both_open_tool_sides() {
        use crate::panel_zones::Side;
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.tab = Tab::Library;
        let view = app.placement_view();
        let state = app.placement.view_mut(view);
        assert!(state.move_to(ToolTab::Info, Side::Left));
        state.select(ToolTab::Info);
        state.select(ToolTab::Edit);
        state.select(ToolTab::Info);
        app.show_right = true;
        assert!(app.editing_tool_open());
        app.show_right = false;
        assert!(!app.editing_tool_open());
    }

    /// Issue #62: a JPEG holds no sensor data. The view does not open for it; open already (the filmstrip moved on from
    /// a RAW), it can be left again.
    #[test]
    fn the_sensor_view_opens_only_for_a_raw() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.tab = Tab::Develop;
        for (name, format) in [("a.jpg", "JPG"), ("b.CR2", "RAW"), ("c.X3F", "X3F")] {
            let path = std::path::PathBuf::from("/nowhere").join(name);
            app.entries.push(crate::Entry::new(crate::library_ui::SourceImage { image: 0, file: 0, path, name: name.into(), copy: None, format: format.into(), state: 0, stars: 0, flag: 0, label: 0, aspect: None }));
        }
        let first = app.entries.len() - 3;
        app.loading = Some(first);
        app.choose_tool(ToolTab::Sensor);
        assert!(app.tab == Tab::Develop, "JPEG: the view stays closed");
        assert_eq!(app.status, crate::tr("Nur für RAW-Dateien"));
        for raw in [first + 1, first + 2] {
            app.loading = Some(raw);
            app.choose_tool(ToolTab::Sensor);
            assert!(app.tab == Tab::Sensor);
            app.loading = Some(first);
            app.choose_tool(ToolTab::Sensor);
            assert!(app.tab == Tab::Develop, "left again on a JPEG");
        }
    }

    #[test]
    fn sensor_stays_on_the_right_when_edit_is_on_the_left() {
        use crate::panel_zones::Side;
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.tab = Tab::Develop;
        let view = app.placement_view();
        assert!(app.placement.view_mut(view).move_to(ToolTab::Edit, Side::Left));
        app.choose_tool(ToolTab::Sensor);
        assert!(app.tab == Tab::Sensor);
        assert_eq!(app.tool_rail_active(), ToolTab::Sensor);
        app.choose_tool(ToolTab::Sensor);
        assert!(app.tab == Tab::Develop);
        assert_eq!(app.placement.view(view).side(app.tool_rail_active()), Side::Right);
    }

}
