//! The fach DRUCKEN of the module Print: one card in the
//! frame of [`crate::area_tray`] beside the rail, tabs **Layout** (template, paper, margins, grid, sheet), **Bild**
//! (size, stroke, text, shooting data) and **Ausgabe** (printer, colour, quality), and a fixed foot on every tab with
//! the numbers of a page, "Als PDF sichern" and the main button "Drucken …".
//!
//! Stage 1 is what is always seen (the template menu, the parts with their values), stage 2 an opened part, stage 3
//! the rare rows (shown inline for now; the part's ⋮ once `Parts` has one). Nothing of the print changes: the parts edit the same [`Template`] the sections
//! of 1.9 edited, and printing, the PDF and the soft proof read it as before.

use std::path::PathBuf;

use eframe::egui;
use egui::{Color32, Rect};
use print::layout::{Layout, Note};
use print::template::{self as tpl, Background, ChapterMode, ColorMode, InfoMode, Ink, Intent, Margins, Media, Orientation, Output, PageSpace, Paper, SharpenAmount, Template};

use super::{fmt1, mm_field, row, switch_row};
use crate::area_tray::{AreaTray, PartOptions, Parts, Tab};
use crate::panel_zones::Side;
use crate::{lr, App};

/// Names the fach in the open-state keys of its parts (`local/print-<part>`).
pub(super) const AREA: &str = "print";

/// A tab of the fach DRUCKEN.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum PrintTab {
    /// template, paper, margins, grid, sheet
    #[default]
    Layout,
    /// size, stroke, text, shooting data
    Image,
    /// printer, colour, quality
    Output,
}

impl PrintTab {
    const ALL: [PrintTab; 3] = [PrintTab::Layout, PrintTab::Image, PrintTab::Output];
    /// The tabs as the frame draws them (German names, symbols for narrow fächer).
    const TABS: [Tab; 3] = [Tab { name: "Layout", icon: lr::Icon::Grid }, Tab { name: "Bild", icon: lr::Icon::Image }, Tab { name: "Ausgabe", icon: lr::Icon::Export }];

    pub(super) fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    fn from_index(i: usize) -> PrintTab {
        Self::ALL.get(i).copied().unwrap_or_default()
    }

    /// Test hook value (`GRAINEO_PRINT_TAB`).
    pub(super) fn from_key(k: &str) -> Option<PrintTab> {
        match k {
            "layout" => Some(PrintTab::Layout),
            "image" => Some(PrintTab::Image),
            "output" => Some(PrintTab::Output),
            _ => None,
        }
    }
}

/// What the menus of the fach asked for during a frame.
#[derive(Default)]
struct Asked {
    /// finished pages as a file (menu ⋮, or the foot's "Als PDF sichern")
    file: Option<Output>,
    /// the system's page setup (menu ⋮, macOS)
    setup: bool,
    /// "Andere Datei …" of the printer profile choice
    pick_icc: bool,
}

/// The app and what the parts of the tabs asked for ([`AreaTray::show_with`] hands one context to its closures).
struct Pass<'a> {
    app: &'a mut App,
    asked: Asked,
}

/// What the parts of the tabs read while they are drawn: the template the settings started from (a part's reset goes
/// back to it), the layout, the settings before this frame and the soft proof state.
struct Env<'a> {
    base: &'a Template,
    layout: &'a Layout,
    before: &'a Template,
    unprintable: Option<Margins>,
    listed: Option<&'a [super::proof::Listed]>,
    installed: &'a [String],
    reveal: Option<f64>,
    /// the soft proof asked for the printer choice just now: open its part
    reveal_open: bool,
    /// pixels and size of one page, shown in the part Qualität
    page_size: String,
    /// the print's photos come from a collection with chapters
    chapters: bool,
}

/// What the foot shows, read before its card is drawn: the progress or the last message (empty when there is none), the
/// state of the buttons and the size of a page (the tooltip of "Drucken …").
struct FootInfo {
    line: String,
    error: bool,
    busy: bool,
    can: bool,
    page_size: String,
}

/// What the foot's buttons asked for.
#[derive(Default)]
struct FootOut {
    go: Option<Output>,
    cancel: bool,
}

/// Vertical gap between the rows of the parts (the export window's boxes use the same).
const ROW_SPACING: f32 = 10.0;

/// Entries of the menu ⋮ of the fach.
const MENU_SETUP: &str = "Seite einrichten …";
const MENU_JPEG: &str = "Als JPEG sichern …";
const MENU_TIFF: &str = "Als TIFF sichern …";

impl App {
    /// The fach DRUCKEN beside the rail.
    pub(super) fn print_fach(&mut self, ui: &mut egui::Ui, l: &Layout) {
        let base = self.print_baseline();
        let unprintable = self.print_room.unprintable;
        let before = self.print_room.t.clone();
        let listed = self.print_room.proof.listed.clone();
        let installed = self.print_room.proof.installed.clone();
        // with a printer chosen the profile follows the paper, whichever part is open
        apply_auto_profile(&mut self.print_room.t, listed.as_deref());
        // asked for from the soft proof switch: the colour choice in view and highlighted
        let now = ui.input(|i| i.time);
        let reveal = REVEAL_COLOR.with(|c| c.get()).filter(|_| now - REVEAL_START.with(|c| c.get()) < REVEAL_TIME);
        if reveal.is_none() {
            REVEAL_COLOR.with(|c| c.set(None));
        }
        let reveal_open = REVEAL_COLOR.with(|c| c.get()).is_some_and(f64::is_finite);
        let mut tab = if reveal_open { PrintTab::Output.index() } else { self.print_room.tab.index() };
        let foot_info = self.print_foot_info(l);
        let busy = foot_info.busy;
        let photos = self.print_room.photos.len();
        let state = crate::trf!("{a} · {b}", a = counted(photos, "{n} Foto", "{n} Fotos"), b = counted(l.pages.len(), "{n} Seite", "{n} Seiten"));
        let menu: Vec<&'static str> = if crate::print_dialog::page_setup_available() { vec![MENU_SETUP, MENU_JPEG, MENU_TIFF] } else { vec![MENU_JPEG, MENU_TIFF] };
        // Test hook (own data folder): GRAINEO_SIDEBAR_SCROLL=<pt> scrolls the fach, as in Develop
        let scroll = engine::env::var_os("GRAINEO_DATA_DIR").and(engine::env::var("GRAINEO_SIDEBAR_SCROLL").ok()).and_then(|v| v.parse::<f32>().ok()).filter(|_| now < 8.0);
        let env = Env { base: &base, layout: l, before: &before, unprintable, listed: listed.as_deref(), installed: &installed, reveal, reveal_open, page_size: foot_info.page_size.clone(), chapters: self.lib.shows_chapters() };
        let mut foot_out = FootOut::default();
        let mut foot = |ui: &mut egui::Ui| draw_foot(ui, &foot_info, &mut foot_out);
        let mut pass = Pass { app: self, asked: Asked::default() };
        let out = AreaTray::new(AREA, "Drucken", &PrintTab::TABS).state(state, false).menu(&menu).side(Side::Left).top_row().scroll_to(scroll).show_with(
            ui,
            &mut tab,
            &mut pass,
            |ui, pass| pass.app.print_template_menu(ui, &base),
            Some(&mut foot),
            |ui, tab, parts, pass| {
                // the rows of the parts breathe as in the export window's boxes: one row height, a clear gap between rows
                ui.spacing_mut().item_spacing.y = ROW_SPACING;
                ui.spacing_mut().interact_size.y = lr::CONTROL_H;
                ui.add_enabled_ui(!busy, |ui| match PrintTab::from_index(tab) {
                    PrintTab::Layout => pass.app.print_layout_tab(ui, parts, &env, &mut pass.asked),
                    PrintTab::Image => pass.app.print_image_tab(ui, parts, &env),
                    PrintTab::Output => pass.app.print_output_tab(ui, parts, &env, &mut pass.asked),
                });
            },
        );
        let mut asked = pass.asked;
        let ctx = ui.ctx().clone();
        self.print_room.tab = PrintTab::from_index(tab);
        match out.menu.and_then(|i| menu.get(i).copied()) {
            Some(MENU_SETUP) => asked.setup = true,
            Some(MENU_JPEG) => asked.file = Some(Output::Jpeg),
            Some(MENU_TIFF) => asked.file = Some(Output::Tiff),
            _ => {}
        }
        if self.print_room.t != before {
            // the chosen template stays marked until another is chosen; the settings are now its variant
            self.print_room.page = self.print_room.page.min(l.pages.len().saturating_sub(1));
        }
        if foot_out.cancel {
            if let Some(r) = &self.print_room.running {
                r.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        if let Some(o) = foot_out.go.or(asked.file).filter(|_| !self.print_room.busy()) {
            self.print_go(&ctx, o);
        }
        if asked.pick_icc {
            crate::file_dialog::file(&ctx, "print-icc", |d| d.set_title(crate::tr("Druckerprofil wählen")).add_filter(crate::tr("ICC-Profil"), &["icc", "icm"]));
        }
        if asked.setup {
            let t = self.print_room.t.clone();
            if !crate::print_dialog::begin_page_setup(&t) {
                self.print_room.message = crate::tr("Seiteneinrichtung nicht verfügbar").into();
                self.print_room.message_is_error = true;
            }
        }
    }

    /// The template the settings started from (the chosen one, else the standard): a part's reset goes back to it.
    fn print_baseline(&self) -> Template {
        let chosen = self.print_room.chosen.as_deref();
        tpl::builtin().into_iter().chain(self.print_room.user.iter().map(|(_, t)| t.clone())).find(|t| Some(t.name.as_str()) == chosen).unwrap_or_default()
    }

    /// Save the current settings as own template `name`; an existing one of the same file name only with `replace`
    /// (otherwise the fach asks first).
    fn print_save_template(&mut self, name: &str, replace: bool) {
        let mut t = self.print_room.t.clone();
        t.name = name.to_string();
        if !replace && tpl::existing(&library::data_dir(), &t.name).is_some() {
            self.print_room.replacing = Some(t.name);
            return;
        }
        match tpl::save(&library::data_dir(), &t) {
            Ok(_) => {
                self.print_room.user = tpl::load_all(&library::data_dir()).0;
                // the settings carry the new name too, or the saved template would count as changed at once
                self.print_room.t.name = t.name.clone();
                self.print_room.chosen = Some(t.name);
                self.print_room.message = crate::trf!("Vorlage „{a}“ gesichert", a = name);
                self.print_room.message_is_error = false;
            }
            Err(e) => {
                self.print_room.message = crate::trf!("Vorlage nicht gesichert: {e}", e = e);
                self.print_room.message_is_error = true;
            }
        }
    }

    /// Rename the own template in `path` to `name`: saved under the new name, the old file goes to the trash. A name
    /// that is taken by another template is refused.
    fn print_rename_template(&mut self, path: &std::path::Path, name: &str) {
        let Some(mut t) = self.print_room.user.iter().find(|(p, _)| p == path).map(|(_, t)| t.clone()) else { return };
        let was_chosen = self.print_room.chosen.as_deref() == Some(t.name.as_str());
        if tpl::existing(&library::data_dir(), name).is_some_and(|p| p != path) {
            self.print_room.message = crate::trf!("Vorlage „{a}“ gibt es schon.", a = name);
            self.print_room.message_is_error = true;
            return;
        }
        t.name = name.to_string();
        match tpl::save(&library::data_dir(), &t) {
            Ok(saved) => {
                if saved != path {
                    let _ = crate::system::trash::delete(path);
                }
                self.print_room.user = tpl::load_all(&library::data_dir()).0;
                if was_chosen {
                    self.print_room.chosen = Some(name.to_string());
                    self.print_room.t.name = name.to_string();
                }
            }
            Err(e) => {
                self.print_room.message = crate::trf!("Vorlage nicht gesichert: {e}", e = e);
                self.print_room.message_is_error = true;
            }
        }
    }

    /// Choose a template: the layout changes, never the paper chosen in the page setup.
    fn print_choose_template(&mut self, t: Template) {
        let room = &mut self.print_room;
        room.chosen = Some(t.name.clone());
        let manual = room.orientation_manual.then_some(room.t.paper.orientation);
        room.t = t;
        if let Some(o) = manual.filter(|_| room.t.is_multi_photo_sheet()) {
            // the orientation switched by hand stays
            room.t.set_orientation(o);
        }
        room.suggest_orientation = true;
        // the strip's switch: on a contact sheet by the rule (several selected → the selection, else the view from
        // the active photo on), elsewhere as the user last left it
        room.show_all = if room.t.is_contact_sheet() { super::strip::sheet_uses_view(room.sel.selected.len()) } else { library::settings::value(super::strip::SHOW_ALL_KEY).as_bool().unwrap_or(true) };
        room.follow = Some(super::strip::Follow::Center { instant: false });
        room.page = 0;
        room.offsets.clear();
        room.offsets_gen += 1;
    }

    /// Pixels and size of one page ("3508 × 2480 px · 26 MB"): in the part Qualität and the tooltip of "Drucken …".
    fn print_page_size(&self, l: &Layout) -> String {
        let t = &self.print_room.t;
        let (w, h) = l.size_px(t.job.effective_ppi() as f64);
        let mb = (w * h * if t.job.effective_bits16() { 6 } else { 3 }) as f64 / 1e6;
        crate::trf!("{w} × {h} px · {mb} MB", w = w, h = h, mb = format!("{:.0}", mb))
    }

    fn print_foot_info(&self, l: &Layout) -> FootInfo {
        let room = &self.print_room;
        let line = match &room.running {
            Some(r) => crate::trf!("Rechnet Seite {a} von {n} …", a = r.progress.0.max(1), n = r.progress.1.max(1)),
            None => room.message.clone(),
        };
        let busy = room.busy();
        FootInfo { line, error: room.message_is_error && room.running.is_none(), busy, can: !busy && !l.pages.is_empty() && !l.notes.contains(&Note::NoRoom), page_size: self.print_page_size(l) }
    }

    // ---- tab Layout -------------------------------------------------------------------------------------------

    /// Tab Layout: the parts Papier, Ränder, Raster and Blatt; the rare rows in Mehr.
    fn print_layout_tab(&mut self, ui: &mut egui::Ui, parts: &Parts, e: &Env, asked: &mut Asked) {
        let _ = asked;
        let (base, before, l) = (e.base, e.before, e.layout);
        let open = PartOptions { open_at_start: true, ..Default::default() };
        // Papier
        let options = PartOptions { modified: paper_differs(&self.print_room.t, base, self.print_room.orientation_manual), ..open };
        if parts.part(ui, "paper", "Papier", options, |ui| paper_rows(ui, &mut self.print_room.t)) {
            self.print_room.t.paper = base.paper.clone();
        }
        // Ränder
        let options = PartOptions { modified: self.print_room.t.margins_mm != base.margins_mm, ..Default::default() };
        let minimum = e.unprintable;
        if parts.part(ui, "margins", "Ränder", options, |ui| margin_rows(ui, &mut self.print_room.t, l, minimum)) {
            self.print_room.t.margins_mm = base.margins_mm;
        }
        // Raster
        let t = &self.print_room.t;
        let options = PartOptions { modified: t.grid != base.grid || (e.chapters && t.page.chapters != base.page.chapters), ..Default::default() };
        let rows = |ui: &mut egui::Ui| {
            grid_rows(ui, &mut self.print_room.t);
            if e.chapters {
                chapter_row(ui, &mut self.print_room.t);
            }
        };
        if parts.part(ui, "grid", "Raster", options, rows) {
            self.print_room.t.grid = base.grid;
            self.print_room.t.page.chapters = base.page.chapters;
        }
        // Blatt
        let page = &self.print_room.t.page;
        let options = PartOptions { modified: page.background != base.page.background || page.guides != base.page.guides || page.crop_marks != base.page.crop_marks || page.page_info != base.page.page_info, ..Default::default() };
        if parts.part(ui, "sheet", "Blatt", options, |ui| sheet_rows(ui, &mut self.print_room.t)) {
            let t = &mut self.print_room.t;
            t.page.background = base.page.background;
            t.page.guides = base.page.guides;
            t.page.crop_marks = base.page.crop_marks;
            t.page.page_info = base.page.page_info;
        }
        // Mehr: the cell size
        parts.part(ui, "layout_more", "Mehr", PartOptions::default(), |ui| cell_rows(ui, &mut self.print_room.t, l));
        let t = &mut self.print_room.t;
        if t.paper.orientation != before.paper.orientation {
            // switched by hand: the cells are divided anew for the other sheet (rows × columns swap)
            t.swap_grid_axes();
            self.print_room.orientation_manual = true;
        }
        let t = &mut self.print_room.t;
        // rows, columns, margins, gaps or paper changed: cells as large as possible again
        if t.grid.rows != before.grid.rows || t.grid.columns != before.grid.columns || t.margins_mm != before.margins_mm || t.grid.gap_mm != before.grid.gap_mm || t.paper != before.paper {
            t.grid.cell_mm = [0.0, 0.0];
        }
    }

    /// The template as one menu with a save button beside it, in the fixed head of the fach above the tabs (a gold dot
    /// when the settings differ from it), with the own templates' commands in the menu and, while naming or renaming,
    /// the name field below.
    fn print_template_menu(&mut self, ui: &mut egui::Ui, base: &Template) {
        enum Act {
            Choose(Template),
            Save,
            Update(String),
            Rename(PathBuf, String),
            Trash(PathBuf),
        }
        let chosen = self.print_room.chosen.clone();
        let builtin = tpl::builtin();
        let differs = chosen.is_some() && template_differs(&self.print_room.t, base, self.print_room.orientation_manual);
        let shown = match chosen.as_deref() {
            Some(n) if builtin.iter().any(|t| t.name == n) => crate::tr(n).to_string(),
            Some(n) => n.to_string(),
            None => crate::tr("Eigene Einstellungen").to_string(),
        };
        let own_chosen = self.print_room.user.iter().find(|(_, t)| Some(t.name.as_str()) == chosen.as_deref()).map(|(p, t)| (p.clone(), t.name.clone()));
        let mut act: Option<Act> = None;
        let user = self.print_room.user.clone();
        let mut combo_resp = None;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
            ui.spacing_mut().interact_size.y = lr::CONTROL_H;
            // the menu takes the room the save button leaves (it may get narrow, the button stays)
            let room = ui.available_width().min(ui.clip_rect().right() - ui.cursor().left());
            let w = (room - lr::CONTROL_H - lr::ITEM_GAP).max(60.0);
            let combo = ui.scope(|ui| {
                // a long name is cut at the room the button leaves
                ui.set_max_width(w);
                lr::combo("print-template").selected_text(shown.clone()).width(w).truncate().show_ui(ui, |ui| {
                for t in &builtin {
                    if ui.selectable_label(chosen.as_deref() == Some(t.name.as_str()), crate::tr(&t.name)).clicked() {
                        act = Some(Act::Choose(t.clone()));
                    }
                }
                if !user.is_empty() {
                    ui.separator();
                    ui.label(egui::RichText::new(crate::tr("Eigene")).color(lr::TEXT_DIM()).small());
                    for (_, t) in &user {
                        if ui.selectable_label(chosen.as_deref() == Some(t.name.as_str()), &t.name).clicked() {
                            act = Some(Act::Choose(t.clone()));
                        }
                    }
                }
                ui.separator();
                if lr::menu_item(ui, crate::tr("Als Vorlage sichern …"), "", true) {
                    act = Some(Act::Save);
                }
                if let Some((path, name)) = &own_chosen {
                    if lr::menu_item(ui, crate::tr("Mit aktuellen Einstellungen aktualisieren"), "", true) {
                        act = Some(Act::Update(name.clone()));
                    }
                    if lr::menu_item(ui, crate::tr("Umbenennen …"), "", true) {
                        act = Some(Act::Rename(path.clone(), name.clone()));
                    }
                    if lr::menu_item(ui, crate::tr("In den Papierkorb legen"), "", true) {
                        act = Some(Act::Trash(path.clone()));
                    }
                }
            })
            }).inner;
            if differs {
                // the gold dot behind the name, as in the parts' rows
                let font = egui::TextStyle::Button.resolve(ui.style());
                let w = ui.painter().layout_no_wrap(shown.clone(), font, lr::TEXT()).size().x;
                let x = combo.response.rect.left() + ui.spacing().button_padding.x + 4.0 + w + 8.0;
                if x < combo.response.rect.right() - 26.0 {
                    ui.painter().circle_filled(egui::pos2(x, combo.response.rect.center().y), 2.5, lr::GOLD());
                }
            }
            if differs {
                lr::hover_tip(ui, &combo.response, "Die Einstellungen weichen von der Vorlage ab");
            }
            combo_resp = Some(combo.response.clone());
            // the quick way to the entry "Als Vorlage sichern …" of the menu
            if lr::icon_button_sized(ui, lr::Icon::Plus, false, "Als Vorlage sichern …", egui::vec2(lr::CONTROL_H, lr::CONTROL_H), 16.0) {
                act = Some(Act::Save);
            }
        });
        let Some(combo_response) = combo_resp else { return };
        if let Some(test) = self.print_room.test_menu.take_if(|m| m == "template") {
            let _ = test;
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&combo_response));
        }
        match act {
            Some(Act::Choose(t)) => self.print_choose_template(t),
            Some(Act::Save) => self.print_room.naming = Some(String::new()),
            // "update" is the explicit wish to replace this own template
            Some(Act::Update(name)) => self.print_save_template(&name, true),
            Some(Act::Rename(path, name)) => self.print_room.renaming = Some((path, name)),
            Some(Act::Trash(path)) => match crate::system::trash::delete(&path) {
                Ok(()) => {
                    self.print_room.user.retain(|(q, _)| *q != path);
                    self.print_room.chosen = None;
                }
                Err(e) => {
                    self.print_room.message = crate::trf!("Vorlage nicht entfernt: {e}", e = e);
                    self.print_room.message_is_error = true;
                }
            },
            None => {}
        }
        self.print_template_names(ui);
    }

    /// Naming a new template, renaming one, or the question "replace?" below the template menu.
    fn print_template_names(&mut self, ui: &mut egui::Ui) {
        if let Some(name) = self.print_room.replacing.clone() {
            // a template of the same name (or the same file name) is never replaced without asking
            ui.add_space(4.0);
            ui.add(egui::Label::new(egui::RichText::new(crate::trf!("Vorlage „{a}“ gibt es schon.", a = name)).color(lr::TEXT())).wrap());
            ui.horizontal(|ui| {
                if lr::secondary_button(ui, None, "Ersetzen").clicked() {
                    self.print_room.replacing = None;
                    self.print_save_template(&name, true);
                }
                if lr::secondary_button(ui, None, "Abbrechen").clicked() {
                    self.print_room.replacing = None;
                    self.print_room.naming = Some(name.clone());
                }
            });
            return;
        }
        if let Some(mut name) = self.print_room.naming.clone() {
            ui.add_space(4.0);
            let mut done = false;
            ui.horizontal(|ui| {
                let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut name).desired_width((ui.available_width() - 72.0).max(60.0)).hint_text(crate::tr("Name")));
                r.request_focus();
                done = !name.trim().is_empty() && (lr::secondary_button(ui, None, "Sichern").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            if done {
                self.print_room.naming = None;
                self.print_save_template(name.trim(), false);
            } else {
                self.print_room.naming = Some(name);
            }
        }
        if let Some((path, mut name)) = self.print_room.renaming.clone() {
            ui.add_space(4.0);
            let mut done = false;
            ui.horizontal(|ui| {
                let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut name).desired_width((ui.available_width() - 92.0).max(60.0)).hint_text(crate::tr("Name")));
                r.request_focus();
                done = !name.trim().is_empty() && (lr::secondary_button(ui, None, "Umbenennen").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            if done {
                self.print_room.renaming = None;
                self.print_rename_template(&path, name.trim());
            } else {
                self.print_room.renaming = Some((path, name));
            }
        }
    }

    // ---- tab Bild ---------------------------------------------------------------------------------------------

    /// Tab Bild: the parts Größe, Kontur, Text and Aufnahmedaten; the rare switches in Mehr.
    fn print_image_tab(&mut self, ui: &mut egui::Ui, parts: &Parts, e: &Env) {
        let base = e.base;
        let photo_aspect = self.print_room.main_aspect();
        // Größe
        let t = &self.print_room.t;
        let options = PartOptions { modified: t.image.size != base.image.size || t.image.fill != base.image.fill || t.image.rotate_to_fit != base.image.rotate_to_fit, open_at_start: true };
        if parts.part(ui, "size", "Größe", options, |ui| size_rows(ui, &mut self.print_room.t, photo_aspect)) {
            let t = &mut self.print_room.t;
            t.image.size = base.image.size;
            t.image.fill = base.image.fill;
            t.image.rotate_to_fit = base.image.rotate_to_fit;
        }
        // Kontur
        let options = PartOptions { modified: self.print_room.t.image.stroke != base.image.stroke, ..Default::default() };
        if parts.part(ui, "stroke", "Kontur", options, |ui| stroke_rows(ui, &mut self.print_room.t)) {
            self.print_room.t.image.stroke = base.image.stroke.clone();
        }
        // Text
        let page = &self.print_room.t.page;
        let options = PartOptions { modified: page.photo_info.mode != base.page.photo_info.mode || page.photo_info.text != base.page.photo_info.text || page.photo_info.size_pt != base.page.photo_info.size_pt || page.page_numbers != base.page.page_numbers || page.text_off != base.page.text_off, ..Default::default() };
        if parts.part(ui, "text", "Text", options, |ui| text_rows(ui, &mut self.print_room.t)) {
            let t = &mut self.print_room.t;
            t.page.photo_info.mode = base.page.photo_info.mode;
            t.page.photo_info.text = base.page.photo_info.text.clone();
            t.page.photo_info.size_pt = base.page.photo_info.size_pt;
            t.page.page_numbers = base.page.page_numbers;
            t.page.text_off = base.page.text_off;
        }
        // Aufnahmedaten
        let options = PartOptions { modified: self.print_room.t.page.photo_info.exif != base.page.photo_info.exif, ..Default::default() };
        if parts.part(ui, "exif", "Aufnahmedaten", options, |ui| exif_rows(ui, &mut self.print_room.t)) {
            self.print_room.t.page.photo_info.exif = base.page.photo_info.exif.clone();
        }
        // Mehr
        let t = &self.print_room.t;
        let options = PartOptions { modified: t.image.repeat_one_per_page != base.image.repeat_one_per_page || t.page.darkroom_border != base.page.darkroom_border, ..Default::default() };
        if parts.part(ui, "image_more", "Mehr", options, |ui| image_more_rows(ui, &mut self.print_room.t)) {
            let t = &mut self.print_room.t;
            t.image.repeat_one_per_page = base.image.repeat_one_per_page;
            t.page.darkroom_border = base.page.darkroom_border;
        }
    }

    // ---- tab Ausgabe ------------------------------------------------------------------------------------------

    /// Tab Ausgabe: the parts Drucker (printer and paper profile), Farbe and Qualität; bit depth and JPEG quality in Mehr.
    fn print_output_tab(&mut self, ui: &mut egui::Ui, parts: &Parts, e: &Env, asked: &mut Asked) {
        let base = e.base;
        if e.reveal_open {
            crate::sections::runtime::set_open(&parts.memory_key("printer"), true);
        }
        // Drucker
        let c = &self.print_room.t.job.color;
        let options = PartOptions { modified: base.job.color.printer.is_some() && (c.printer != base.job.color.printer || c.mode != base.job.color.mode || c.profile != base.job.color.profile), open_at_start: true };
        if parts.part(ui, "printer", "Drucker", options, |ui| printer_rows(ui, &mut self.print_room.t, e, &mut asked.pick_icc)) {
            let (c, b) = (&mut self.print_room.t.job.color, &base.job.color);
            (c.printer, c.mode, c.profile) = (b.printer.clone(), b.mode, b.profile.clone());
        }
        // Farbe
        let c = &self.print_room.t.job.color;
        let options = PartOptions { modified: c.space != base.job.color.space || c.intent != base.job.color.intent || c.black_point != base.job.color.black_point, ..Default::default() };
        if parts.part(ui, "color", "Farbe", options, |ui| color_rows(ui, &mut self.print_room.t)) {
            let (c, b) = (&mut self.print_room.t.job.color, &base.job.color);
            (c.space, c.intent, c.black_point) = (b.space, b.intent, b.black_point);
        }
        // Qualität
        let j = &self.print_room.t.job;
        let options = PartOptions { modified: j.draft != base.job.draft || j.ppi != base.job.ppi || j.sharpen != base.job.sharpen, ..Default::default() };
        if parts.part(ui, "quality", "Qualität", options, |ui| quality_rows(ui, &mut self.print_room.t, &e.page_size)) {
            let (j, b) = (&mut self.print_room.t.job, &base.job);
            (j.draft, j.ppi, j.sharpen) = (b.draft, b.ppi, b.sharpen.clone());
        }
        // Mehr
        let j = &self.print_room.t.job;
        let options = PartOptions { modified: j.bits16 != base.job.bits16 || j.jpeg_quality != base.job.jpeg_quality, ..Default::default() };
        if parts.part(ui, "output_more", "Mehr", options, |ui| output_more_rows(ui, &mut self.print_room.t)) {
            let (j, b) = (&mut self.print_room.t.job, &base.job);
            (j.bits16, j.jpeg_quality) = (b.bits16, b.jpeg_quality);
        }
    }
}

// ---- the foot -------------------------------------------------------------------------------------------------

/// The fixed foot, one card like the ones above: the progress or the last message when there is one, then "Als PDF sichern"
/// and the main button side by side over the card's width, equally wide (under each other, full width, when the fach is
/// narrow). The size of a page is a tooltip of the main button.
fn draw_foot(ui: &mut egui::Ui, info: &FootInfo, out: &mut FootOut) {
    let gap = lr::ITEM_GAP;
    if !info.line.is_empty() {
        let color = if info.error { Color32::from_rgb(0xe0, 0x80, 0x70) } else { lr::TEXT_DIM() };
        ui.add(egui::Label::new(egui::RichText::new(&info.line).color(color).small()).wrap());
        ui.add_space(gap);
    }
    let full = ui.available_width();
    let narrow = full < FOOT_SIDE_BY_SIDE;
    let width = if narrow { full } else { ((full - gap) / 2.0).floor() };
    ui.spacing_mut().item_spacing = egui::vec2(gap, 6.0);
    let mut buttons = |ui: &mut egui::Ui| {
        if info.busy {
            out.cancel = lr::secondary_button_min(ui, None, "Abbrechen", width).clicked();
            lr::main_button_min(ui, "Rechnet …", false, width);
            return;
        }
        let r = ui.add_enabled_ui(info.can, |ui| lr::secondary_button_min(ui, None, "Als PDF sichern", width)).inner;
        lr::hover_tip(ui, &r, "Seiten in voller Qualität als PDF-Datei sichern");
        if r.clicked() {
            out.go = Some(Output::Pdf);
        }
        let r = lr::main_button_min(ui, "Drucken …", info.can, width);
        lr::hover_tip(ui, &r, &format!("{} · {}", lr::with_shortcut("Seiten in voller Qualität rechnen und an den Druckdialog geben", "print"), info.page_size));
        if r.clicked() {
            out.go = Some(Output::Printer);
        }
    };
    if narrow {
        buttons(ui);
    } else {
        ui.horizontal(|ui| buttons(ui));
    }
}

/// Room (points) the foot needs for its two buttons side by side; narrower, they stand under each other.
const FOOT_SIDE_BY_SIDE: f32 = 250.0;

// ---- helpers --------------------------------------------------------------------------------------------------

/// "1 Foto" / "5 Fotos": `one` and `many` are the German keys with `{n}`.
fn counted(n: usize, one: &str, many: &str) -> String {
    let key = if n == 1 { one } else { many };
    crate::tr(key).replace("{n}", &n.to_string())
}

/// Do the settings differ from the template they started from? The sheet's orientation follows the photos by itself
/// (suggestion), that is no difference unless it was switched by hand.
fn template_differs(t: &Template, base: &Template, orientation_manual: bool) -> bool {
    let mut b = base.clone();
    if !orientation_manual {
        b.set_orientation(t.paper.orientation);
    }
    if b.job.color.printer.is_none() {
        // a template without a printer: the printer found in the system is no deviation
        (b.job.color.printer, b.job.color.mode, b.job.color.profile) = (t.job.color.printer.clone(), t.job.color.mode, t.job.color.profile.clone());
    }
    *t != b
}

/// Is the paper another than the template's? The sheet's orientation follows the photos by itself (suggestion): that is
/// no difference unless it was switched by hand.
fn paper_differs(t: &Template, base: &Template, orientation_manual: bool) -> bool {
    t.paper.id != base.paper.id || t.paper.width_mm != base.paper.width_mm || t.paper.height_mm != base.paper.height_mm || (orientation_manual && t.paper.orientation != base.paper.orientation)
}

fn caption_name(m: InfoMode) -> &'static str {
    CAPTION_MODES.iter().find(|x| x.0 == m).map_or("Aus", |x| x.1)
}

const CAPTION_MODES: [(InfoMode, &str); 6] = [(InfoMode::Off, "Aus"), (InfoMode::Filename, "Dateiname"), (InfoMode::Title, "Titel"), (InfoMode::Date, "Datum"), (InfoMode::Exposure, "Aufnahmedaten"), (InfoMode::Custom, "Eigener Text")];

/// A combo's width: as wide as the row's room allows, at most `max`.
fn combo_width(ui: &egui::Ui, max: f32) -> f32 {
    (ui.available_width() - 12.0).clamp(90.0, max)
}

// ---- rows of the parts ----------------------------------------------------------------------------------------

/// Part Papier: the paper, its size when free, the orientation.
fn paper_rows(ui: &mut egui::Ui, t: &mut Template) {
    let mut paper_id = t.paper.id.clone();
    let w = combo_width(ui, 130.0);
    row(ui, crate::tr("Papier"), |ui| {
        let shown = tpl::PAPERS.iter().find(|p| p.id == paper_id).map(|p| p.name.to_string()).unwrap_or_else(|| crate::tr("Frei").to_string());
        lr::combo("print-paper").selected_text(shown).width(w).show_ui(ui, |ui| {
            for p in tpl::PAPERS {
                ui.selectable_value(&mut paper_id, p.id.to_string(), p.name);
            }
            ui.selectable_value(&mut paper_id, tpl::CUSTOM_PAPER.to_string(), crate::tr("Frei"));
        });
    });
    if paper_id != t.paper.id {
        match Paper::known(&paper_id, t.paper.orientation) {
            Some(p) => t.paper = p,
            None => t.paper.id = paper_id,
        }
    }
    if t.paper.id == tpl::CUSTOM_PAPER {
        row(ui, crate::tr("Breite × Höhe"), |ui| {
            mm_field(ui, &mut t.paper.height_mm, 20.0..=2000.0);
            ui.label("×");
            mm_field(ui, &mut t.paper.width_mm, 20.0..=2000.0);
        });
    }
    row(ui, crate::tr("Ausrichtung"), |ui| {
        lr::segmented_tips(ui, &mut t.paper.orientation, &[(Orientation::Portrait, "Hoch"), (Orientation::Landscape, "Quer")], &["Blatt hochkant; Reihen und Spalten werden neu aufgeteilt", "Blatt quer; Reihen und Spalten werden neu aufgeteilt"], 8.0);
    });
}

/// Part Ränder: the four margins (with the printer's minimum beside a margin that is too small).
fn margin_rows(ui: &mut egui::Ui, t: &mut Template, l: &Layout, minimum: Option<Margins>) {
    let side = |ui: &mut egui::Ui, label: &str, v: &mut f64, min: Option<f64>| {
        row(ui, label, |ui| {
            mm_field(ui, v, 0.0..=200.0);
            if let Some(m) = min.filter(|m| *m > *v + 0.01) {
                ui.label(egui::RichText::new(crate::trf!("mind. {a} mm", a = fmt1(m))).color(lr::TEXT_DIM()).small());
            }
        });
    };
    side(ui, crate::tr("Oben"), &mut t.margins_mm.top, minimum.map(|m| m.top));
    side(ui, crate::tr("Unten"), &mut t.margins_mm.bottom, minimum.map(|m| m.bottom));
    side(ui, crate::tr("Links"), &mut t.margins_mm.left, minimum.map(|m| m.left));
    side(ui, crate::tr("Rechts"), &mut t.margins_mm.right, minimum.map(|m| m.right));
    if l.notes.contains(&Note::MarginRaised) {
        ui.add(egui::Label::new(egui::RichText::new(crate::tr("Ränder auf den bedruckbaren Bereich des Druckers angehoben")).color(lr::TEXT_DIM()).small()).wrap());
    }
}

/// Part Raster: rows × columns and the gap.
fn grid_rows(ui: &mut egui::Ui, t: &mut Template) {
    row(ui, crate::tr("Reihen × Spalten"), |ui| {
        lr::text_field_sized(ui, [44.0, lr::CONTROL_H], egui::DragValue::new(&mut t.grid.columns).range(1..=tpl::MAX_CELLS).clamp_existing_to_range(false).speed(0.1));
        ui.label("×");
        lr::text_field_sized(ui, [44.0, lr::CONTROL_H], egui::DragValue::new(&mut t.grid.rows).range(1..=tpl::MAX_CELLS).clamp_existing_to_range(false).speed(0.1));
    });
    row(ui, crate::tr("Abstand"), |ui| {
        mm_field(ui, &mut t.grid.gap_mm[1], 0.0..=100.0);
        ui.label("×");
        mm_field(ui, &mut t.grid.gap_mm[0], 0.0..=100.0);
    });
}

/// Part Raster, only for a collection with chapters: how a chapter begins on the paper. Locked while photos are fixed to
/// cells by hand (that arrangement wins, `print::layout_fixed`).
fn chapter_row(ui: &mut egui::Ui, t: &mut Template) {
    let by_hand = !t.cells.is_empty() && !t.image.repeat_one_per_page;
    let r = ui.add_enabled_ui(!by_hand, |ui| {
        let options = [(ChapterMode::Off, "Aus"), (ChapterMode::Heading, "Überschriften"), (ChapterMode::NewPage, "Neue Seite")];
        lr::labeled_segmented(ui, "Kapitel", &mut t.page.chapters, &options, lr::SegRow { pad: 8.0, ..lr::SegRow::DEFAULT });
    });
    if by_hand {
        let r = ui.interact(r.response.rect, ui.scope_id().with("print-chapters-locked"), egui::Sense::hover());
        lr::hover_tip(ui, &r, crate::tr("Fotos sind Zellen fest zugeordnet"));
    }
}

/// Part Mehr of the tab Layout: the cell size.
fn cell_rows(ui: &mut egui::Ui, t: &mut Template, l: &Layout) {
    {
        // cell size: shows the size in effect; typing a value fixes it, the gap follows
        let mut cell = [l.cell_w, l.cell_h];
        // with a print size (part Größe) the cells take that size: shown, not typed here
        let cell_changed = ui
            .add_enabled_ui(t.image.size.is_none(), |ui| {
                row(ui, crate::tr("Zelle B × H"), |ui| {
                    let b = mm_field(ui, &mut cell[1], 1.0..=2000.0);
                    ui.label("×");
                    let a = mm_field(ui, &mut cell[0], 1.0..=2000.0);
                    a | b
                })
            })
            .inner;
        if cell_changed {
            t.grid.cell_mm = cell;
        }
    }
}

/// Part Blatt: the background; the marks on the sheet.
fn sheet_rows(ui: &mut egui::Ui, t: &mut Template) {
    row(ui, crate::tr("Hintergrund"), |ui| {
        lr::segmented_pad(ui, &mut t.page.background, &[(Background::White, "Weiß"), (Background::Black, "Schwarz")], 8.0);
    });
    switch_row(ui, crate::tr("Hilfslinien"), &mut t.page.guides, "Ränder, Zellen und Maße in der Vorschau (werden nicht gedruckt)");
    switch_row(ui, crate::tr("Schnittmarken"), &mut t.page.crop_marks, "Kurze Linien im Rand an den Bildkanten");
    switch_row(ui, crate::tr("Seiteninformationen"), &mut t.page.page_info, "Datum, Vorlage, Farbraum, Auflösung und Schärfung klein unten links");
}

/// Part Größe: the print size and how the photo fills its cell.
fn size_rows(ui: &mut egui::Ui, t: &mut Template, photo_aspect: Option<f64>) {
    // the print size first: with one the photo always fills it (print_size_ui.rs)
    super::size_ui::rows(ui, t, photo_aspect);
    ui.add_enabled_ui(t.image.size.is_none(), |ui| {
        switch_row(ui, crate::tr("Ausfüllen"), &mut t.image.fill, "Zelle ganz füllen, Überstand abschneiden; im Bild ziehen verschiebt den Ausschnitt");
    });
    ui.add_enabled_ui(t.image.size.is_none(), |ui| {
        switch_row(ui, crate::tr("Drehen und einpassen"), &mut t.image.rotate_to_fit, "Foto um 90° drehen, wenn es dann größer wird");
    });
}

/// Part Mehr of the tab Bild: the rare switches.
fn image_more_rows(ui: &mut egui::Ui, t: &mut Template) {
    switch_row(ui, crate::tr("Ein Foto pro Seite wiederholen"), &mut t.image.repeat_one_per_page, "Jede Zelle einer Seite zeigt dasselbe Foto");
    switch_row(ui, crate::tr("Rand des Filmlabors mitdrucken"), &mut t.page.darkroom_border, "Papier- und Filmrand des Filmlabors gehören zum Bild; sonst macht das Seitenlayout den Rand");
}

/// Part Kontur: the line around each photo.
fn stroke_rows(ui: &mut egui::Ui, t: &mut Template) {
    switch_row(ui, crate::tr("Kontur"), &mut t.image.stroke.on, "Linie außen um jedes Foto");
    if t.image.stroke.on {
        row(ui, crate::tr("Konturbreite"), |ui| {
            lr::text_field_sized(ui, [70.0, lr::CONTROL_H], lr::localized(egui::DragValue::new(&mut t.image.stroke.width_pt).range(0.25..=10.0).clamp_existing_to_range(false).speed(0.05).max_decimals(2).suffix(" pt")));
        });
        row(ui, crate::tr("Konturfarbe"), |ui| {
            lr::segmented_pad(ui, &mut t.image.stroke.color, &[(Ink::Black, "Schwarz"), (Ink::Gray, "Grau"), (Ink::White, "Weiß")], 6.0);
        });
    }
}

/// Part Text: the caption under each photo and the page numbers (the switch turns all text off).
fn text_rows(ui: &mut egui::Ui, t: &mut Template) {
    let mut on = !t.page.text_off;
    switch_row(ui, crate::tr("Text"), &mut on, "Alle Texte auf dem Blatt ein- oder ausschalten");
    t.page.text_off = !on;
    ui.add_enabled_ui(on, |ui| {
        row(ui, crate::tr("Bildunterschrift"), |ui| {
            let shown = crate::tr(caption_name(t.page.photo_info.mode));
            // narrower in a narrow place: never over the name
            let w = (ui.available_width() - lr::ITEM_GAP).clamp(60.0, 130.0);
            lr::combo("print-info").selected_text(shown).width(w).show_ui(ui, |ui| {
                for (m, n) in CAPTION_MODES {
                    ui.selectable_value(&mut t.page.photo_info.mode, m, crate::tr(n));
                }
            });
        });
        if t.page.photo_info.mode == InfoMode::Custom {
            let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut t.page.photo_info.text).desired_width(f32::INFINITY).hint_text("{filename} {date} {camera} {exposure} {title}"));
            lr::hover_tip(ui, &r, "Platzhalter: {filename} {title} {date} {camera} {exposure}");
        }
        switch_row(ui, crate::tr("Seitennummern"), &mut t.page.page_numbers, "Unten in der Mitte");
        if t.page.photo_info.mode != InfoMode::Off || !t.page.photo_info.exif.is_empty() {
            row(ui, crate::tr("Schriftgrad"), |ui| {
                lr::text_field_sized(ui, [70.0, lr::CONTROL_H], lr::localized(egui::DragValue::new(&mut t.page.photo_info.size_pt).range(6.0..=16.0).clamp_existing_to_range(false).speed(0.1).max_decimals(1).suffix(" pt")));
            });
        }
    });
}

/// Part Aufnahmedaten: which shooting data follow the caption.
fn exif_rows(ui: &mut egui::Ui, t: &mut Template) {
    let off = t.page.text_off;
    let e = &mut t.page.photo_info.exif;
    ui.add_enabled_ui(!off, |ui| {
        switch_row(ui, crate::tr("Blende"), &mut e.aperture, "Blende nach der Bildunterschrift, z. B. f/5,6");
        switch_row(ui, crate::tr("Zeit"), &mut e.shutter, "Belichtungszeit, z. B. 1/250 s");
        switch_row(ui, crate::tr("ISO"), &mut e.iso, "Empfindlichkeit, z. B. ISO 100");
        switch_row(ui, crate::tr("Objektiv"), &mut e.lens, "Name des Objektivs");
        switch_row(ui, crate::tr("Kamera"), &mut e.camera, "Kameramodell");
        switch_row(ui, crate::tr("Datum"), &mut e.date, "Aufnahmedatum");
    });
}

/// Part Farbe: the colour space of the page and, with a printer profile, the rendering.
fn color_rows(ui: &mut egui::Ui, t: &mut Template) {
    let c = &mut t.job.color;
    lr::choice(ui, "Farbraum der Seite", &mut c.space, &[(PageSpace::AdobeRgb, "Adobe RGB"), (PageSpace::Srgb, "sRGB")], "print");
    if c.mode == ColorMode::Profile {
        lr::choice(ui, "Renderpriorität", &mut c.intent, &[(Intent::Perceptual, "Perzeptiv"), (Intent::Relative, "Relativ farbmetrisch")], "print");
        ui.add_enabled_ui(c.intent == Intent::Relative, |ui| {
            switch_row(ui, crate::tr("Tiefenkompensierung"), &mut c.black_point, "Das Schwarz des Fotos wird zum tiefsten Schwarz des Druckers (nur relativ farbmetrisch)");
        });
    }
}

/// Part Qualität: draft, resolution, sharpening and paper.
fn quality_rows(ui: &mut egui::Ui, t: &mut Template, page_size: &str) {
    row(ui, crate::tr("Seitengröße"), |ui| {
        ui.label(egui::RichText::new(page_size).color(lr::TEXT_DIM()).small());
    });
    switch_row(ui, crate::tr("Entwurfsmodus"), &mut t.job.draft, "Schnell: Bibliotheksvorschau statt voller Entwicklung, 150 ppi, ohne Schärfung, 8 Bit");
    ui.add_enabled_ui(!t.job.draft, |ui| {
        let mut ppi = t.job.ppi;
        let opts: Vec<(u32, String)> = tpl::PPI_CHOICES.iter().map(|&p| (p, p.to_string())).collect();
        let opts_ref: Vec<(u32, &str)> = opts.iter().map(|(p, s)| (*p, s.as_str())).collect();
        if lr::choice_tip(ui, "Druckauflösung", &mut ppi, &opts_ref, "print", "Sichtbar nur in 1:1 (Z)") {
            t.job.ppi = ppi;
        }
        let mut amount = t.job.sharpen.amount;
        if lr::choice_tip(ui, "Ausdruck schärfen", &mut amount, &[(SharpenAmount::Off, "Aus"), (SharpenAmount::Low, "Niedrig"), (SharpenAmount::Standard, "Standard"), (SharpenAmount::High, "Hoch")], "print", "Beurteilen in 1:1 (Z); die ganze Seite zeigt nur, was der Bildschirm auflöst") {
            t.job.sharpen.amount = amount;
        }
        ui.add_enabled_ui(t.job.sharpen.amount != SharpenAmount::Off, |ui| {
            row(ui, crate::tr("Papier"), |ui| {
                lr::segmented_pad(ui, &mut t.job.sharpen.media, &[(Media::Glossy, "Glanz"), (Media::Matte, "Matt")], 8.0);
            });
        });
    });
}

/// Part Mehr of the tab Ausgabe: bit depth and JPEG quality.
fn output_more_rows(ui: &mut egui::Ui, t: &mut Template) {
    ui.add_enabled_ui(!t.job.draft, |ui| {
        switch_row(ui, crate::tr("16 Bit"), &mut t.job.bits16, "Nur für die Datei (Drucker, PDF, TIFF), nicht in der Ansicht sichtbar");
    });
    let mut q = t.job.jpeg_quality as f64;
    if lr::slider_hint(ui, "JPEG-Qualität", &mut q, 50.0..=100.0, 92.0, 1.0, "Nur für die JPEG-Datei, nicht in der Ansicht sichtbar") {
        t.job.jpeg_quality = q.round() as u8;
    }
}

// ---- printer and profile --------------------------------------------------------------------------------------

/// With a printer chosen the profile follows the paper (Glanz | Matt); a printer without profiles prints managed
/// (only once the profiles are read: before, the stored profile stays).
fn apply_auto_profile(t: &mut Template, listed: Option<&[super::proof::Listed]>) {
    let glossy = t.job.sharpen.media == Media::Glossy;
    let c = &mut t.job.color;
    let Some(auto) = c.printer.as_deref().and_then(|m| listed.map(|l| super::proof::auto_profile(l, m, glossy))) else { return };
    match auto {
        Some(p) => {
            c.mode = ColorMode::Profile;
            c.profile = Some(p.path.clone());
        }
        None => {
            c.mode = ColorMode::PrinterManaged;
            c.profile = None;
        }
    }
}

/// The printers set up in the system (the default one first), each with the profile model it matches, the other models
/// found in the drivers' profiles, and the models themselves.
struct PrinterChoices {
    setup: Vec<(String, String, bool)>,
    others: Vec<String>,
}

fn printer_choices(listed: Option<&[super::proof::Listed]>, installed: &[String]) -> PrinterChoices {
    let listed_v: &[super::proof::Listed] = listed.unwrap_or(&[]);
    let mut models: Vec<String> = listed_v.iter().filter_map(|x| x.model.clone()).collect();
    models.sort_by_key(|m| (print::icc::generic_model(m), m.to_lowercase()));
    models.dedup();
    let mut setup: Vec<(String, String, bool)> = installed
        .iter()
        .map(|q| {
            let key = super::proof::printer_key(listed_v, q);
            let has = models.contains(&key);
            (key, print::icc::display_name(q), has)
        })
        .collect();
    // two queues of the same printer (e.g. "…_Series" and "…_Series_2") are one choice
    let mut seen = std::collections::HashSet::new();
    setup.retain(|s| seen.insert(s.0.clone()));
    let others = models.iter().filter(|m| !setup.iter().any(|s| s.0 == **m)).cloned().collect();
    PrinterChoices { setup, others }
}

/// The printer (profile model) the colour choice belongs to: the one chosen, else the one the paper profile chosen by
/// hand was made for. `None`: printed by the printer, or a profile of no particular printer (a paper maker's file, the
/// drivers' generic ones).
fn printer_model<'a>(c: &'a tpl::ColorOptions, listed: Option<&'a [super::proof::Listed]>) -> Option<&'a str> {
    if c.printer.is_some() || c.mode != ColorMode::Profile {
        return c.printer.as_deref();
    }
    let path = c.profile.as_deref()?;
    listed?.iter().find(|p| p.path == path)?.model.as_deref().filter(|m| !print::icc::generic_model(m))
}

/// The printer as the closed part shows it: its name, "Vom Drucker verwaltet" or "Eigenes Profil".
fn printer_summary(c: &tpl::ColorOptions, installed: &[String], listed: Option<&[super::proof::Listed]>) -> String {
    let choices = printer_choices(listed, installed);
    match (printer_model(c, listed), c.mode) {
        (Some(m), _) => choices.setup.iter().find(|s| s.0 == m).map_or_else(|| print::icc::display_name(m), |s| s.1.clone()),
        (None, ColorMode::PrinterManaged) => crate::tr("Vom Drucker verwaltet").to_string(),
        (None, ColorMode::Profile) => crate::tr("Eigenes Profil").to_string(),
    }
}

/// Part Drucker: the printer and the paper profile. `pick`: "Andere Datei …" was chosen.
fn printer_rows(ui: &mut egui::Ui, t: &mut Template, e: &Env, pick: &mut bool) {
    let (listed, installed, reveal) = (e.listed, e.installed, e.reveal);
    let glossy = t.job.sharpen.media == Media::Glossy;
    let choices = printer_choices(listed, installed);
    let listed_v: &[super::proof::Listed] = listed.unwrap_or(&[]);
    let managed = crate::tr("Vom Drucker verwaltet");
    let c = &mut t.job.color;
    let auto = c.printer.as_deref().filter(|_| listed.is_some()).map(|m| super::proof::auto_profile(listed_v, m, glossy));
    let shown_printer = printer_summary(c, installed, listed);
    // the printer shown, also when its paper profile was chosen by hand; choosing it again returns to the automatic one
    let model = printer_model(c, listed).unwrap_or_default().to_string();
    let no_profile = crate::tr("(ohne Profil, vom Drucker verwaltet)");
    let w = combo_width(ui, 170.0);
    row(ui, crate::tr("Drucker"), |ui| {
        let r = lr::combo("print-printer").selected_text(shown_printer.clone()).width(w).truncate().show_ui(ui, |ui| {
            if listed.is_none() {
                ui.label(egui::RichText::new(crate::tr("Drucker werden gelesen …")).color(lr::TEXT_DIM()));
            }
            for (key, name, has) in &choices.setup {
                let label = if *has { name.clone() } else { format!("{name} {no_profile}") };
                if ui.selectable_label(model == *key, label).clicked() {
                    c.printer = Some(key.clone());
                }
            }
            if !choices.others.is_empty() {
                ui.separator();
                ui.menu_button(crate::tr("Weitere Profile …"), |ui| {
                    for m in &choices.others {
                        if ui.selectable_label(model == *m, print::icc::display_name(m)).clicked() {
                            c.printer = Some(m.clone());
                            ui.close();
                        }
                    }
                });
            }
            ui.separator();
            let r = ui.selectable_label(c.mode == ColorMode::PrinterManaged && c.printer.is_none(), managed);
            lr::hover_tip(ui, &r, "Ohne Profil: der Druckertreiber setzt die Farben selbst um; kein Softproof");
            if r.clicked() {
                c.mode = ColorMode::PrinterManaged;
                c.printer = None;
                c.profile = None;
            }
        });
        lr::hover_tip(ui, &r.response, "Damit die Farben im Druck stimmen und der Softproof zeigt, wie es aussehen wird");
        reveal_mark(ui, &r.response, reveal);
    });
    let shown = match (&auto, c.mode, c.profile.as_deref()) {
        (Some(Some(p)), ..) => crate::trf!("{paper} (automatisch)", paper = print::icc::paper_part(&p.name, &model)),
        (Some(None), ..) => crate::tr("Kein passendes Profil – vom Drucker verwaltet").to_string(),
        (None, ColorMode::Profile, Some(p)) => listed_v.iter().find(|x| x.path == p).map(|x| print::icc::paper_part(&x.name, &model).to_string()).unwrap_or_else(|| std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
        _ => crate::tr("Wählen …").to_string(),
    };
    row(ui, crate::tr("Papierprofil"), |ui| {
        let r = lr::combo("print-color").selected_text(shown.clone()).width(w).truncate().show_ui(ui, |ui| {
            match listed {
                None => {
                    ui.label(egui::RichText::new(crate::tr("Profile werden gelesen …")).color(lr::TEXT_DIM()));
                }
                Some([]) => {
                    ui.label(egui::RichText::new(crate::tr("Keine Druckerprofile installiert")).color(lr::TEXT_DIM()));
                }
                Some(l) => {
                    // the chosen printer's profiles first, then all others
                    let mut order: Vec<&super::proof::Listed> = l.iter().collect();
                    order.sort_by_key(|p| p.model.as_deref() != Some(model.as_str()));
                    for p in order {
                        let on = c.mode == ColorMode::Profile && c.profile.as_deref() == Some(p.path.as_str());
                        if ui.selectable_label(on, &p.name).clicked() {
                            c.mode = ColorMode::Profile;
                            c.profile = Some(p.path.clone());
                            c.printer = None;
                        }
                    }
                }
            }
            ui.separator();
            if ui.button(crate::tr("Andere Datei …")).clicked() {
                *pick = true;
            }
        });
        lr::hover_tip(ui, &r.response, &shown);
    });
}

// ---- the soft proof's request for the printer choice ----------------------------------------------------------

/// How long the colour choice stays highlighted after the soft proof switch asked for a printer profile (seconds).
const REVEAL_TIME: f64 = 2.0;

thread_local! {
    /// The soft proof switch asked for the colour choice (time of the click; `-inf` once it was opened and scrolled to).
    static REVEAL_COLOR: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
    static REVEAL_START: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Show the printer choice of the tab Ausgabe (the soft proof needs a printer profile): the tab and the part open,
/// scrolled to, highlighted for [`REVEAL_TIME`].
pub(super) fn reveal_color(now: f64) {
    REVEAL_COLOR.with(|c| c.set(Some(now)));
    REVEAL_START.with(|c| c.set(now));
}

/// Is the colour choice being shown ([`reveal_color`])?
#[cfg(test)]
pub(super) fn revealing_color() -> bool {
    REVEAL_COLOR.with(|c| c.get()).is_some()
}

/// The highlight of the printer choice asked for by the soft proof switch: scrolled to and opened once, then a frame
/// fading out over [`REVEAL_TIME`].
fn reveal_mark(ui: &egui::Ui, r: &egui::Response, reveal: Option<f64>) {
    if reveal.is_none() {
        return;
    }
    let now = ui.input(|i| i.time);
    if REVEAL_COLOR.with(|c| c.replace(Some(f64::NEG_INFINITY))) != Some(f64::NEG_INFINITY) {
        r.scroll_to_me(Some(egui::Align::Center));
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(r));
    }
    let k = (1.0 - (now - REVEAL_START.with(|c| c.get())) / REVEAL_TIME).clamp(0.0, 1.0) as f32;
    if k > 0.0 {
        ui.painter().rect_stroke(r.rect.expand(2.0), lr::RADIUS_INNER, egui::Stroke::new(1.5, lr::FIELD_FOCUS().gamma_multiply(k)), egui::StrokeKind::Outside);
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::*;

    /// Text rows in a narrow fach (about 200 pt): the caption's choice never lies over its name (before: the combo
    /// kept 130 pt and covered "Bildunterschrift").
    #[test]
    fn text_rows_fit_a_narrow_fach() {
        let mut t = print::template::builtin().into_iter().next().unwrap();
        let ctx = egui::Context::default();
        for width in [150.0, 210.0] {
            let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, 900.0));
            for _ in 0..3 {
                let _ = crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0))), ..Default::default() }, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| text_rows(ui, &mut t));
                });
            }
            let pairs = crate::ui_overlap::hit_pairs(&ctx, area);
            assert!(pairs.is_empty(), "{width} pt: overlapping controls {pairs:?}");
        }
    }

    /// A paper profile chosen by hand keeps the printer it was made for; only a profile of no particular printer reads
    /// "Eigenes Profil" (until 1.12.2 every one did).
    #[test]
    fn a_profile_chosen_by_hand_keeps_its_printer() {
        let l = |name: &str, model: Option<&str>| super::super::proof::Listed { name: name.into(), path: format!("/p/{name}.icc"), model: model.map(str::to_string) };
        let listed = [l("EPSON XP-8500 Matte", Some("EPSON XP-8500")), l("Hahnemuehle Photo Rag", None), l("Epson IJ Printer 07", Some("Epson IJ Printer 07"))];
        let mut c = print::template::builtin()[0].job.color.clone();
        (c.mode, c.printer) = (ColorMode::Profile, None);
        let shown = |c: &tpl::ColorOptions| printer_summary(c, &["EPSON_XP_8500_Series".to_string()], Some(&listed));
        c.profile = Some(listed[0].path.clone());
        // the same name as with the printer itself chosen
        let chosen = tpl::ColorOptions { printer: Some("EPSON XP-8500".into()), ..c.clone() };
        assert_eq!(shown(&c), shown(&chosen));
        assert_ne!(shown(&c), crate::tr("Eigenes Profil"));
        for other in [&listed[1], &listed[2]] {
            c.profile = Some(other.path.clone());
            assert_eq!(shown(&c), crate::tr("Eigenes Profil"), "{}", other.name);
        }
        c.profile = Some("/elsewhere/file.icc".into());
        assert_eq!(shown(&c), crate::tr("Eigenes Profil"));
        c.mode = ColorMode::PrinterManaged;
        assert_eq!(shown(&c), crate::tr("Vom Drucker verwaltet"));
    }

    #[test]
    fn soft_proof_without_profile_asks_for_the_colour_choice() {
        assert!(!revealing_color());
        reveal_color(5.0);
        assert!(revealing_color());
        assert_eq!(REVEAL_START.with(|c| c.get()), 5.0);
    }
}
