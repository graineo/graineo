//! The panels of the module Print: left the templates and the pages, right the sections Seite, Bild, Ausgabe and Text
//! (the same sections as in Develop: header with switch and menu ⋯, pinning and re-sorting, `section_dock`) and, fixed
//! at the bottom, "Als PDF sichern" and the main button "Drucken …".

use crate::sections::Section;
use std::path::PathBuf;

use eframe::egui;
use egui::{Color32, Pos2, Rect, Vec2};
use print::layout::{Layout, Note};
use print::template::{self as tpl, Background, ColorMode, InfoMode, Ink, Intent, Media, Orientation, Output, PageSpace, Paper, SharpenAmount, Template};

use super::{PAPER_BLACK, PAPER_WHITE, fmt1, mm_field, row, switch_row, LEFT_W};
use crate::{lr, App};

/// Panel names of the module (`section_dock`: pinned order and open sections per panel).
pub(super) const PANEL_LEFT: &str = "print-left";
pub(super) const PANEL_RIGHT: &str = "print-right";
const SEC_TEMPLATES: &str = "Vorlagen";
const SEC_PAGES: &str = "Seiten";
const SEC_PAGE: &str = "Seite";
const SEC_IMAGE: &str = "Bild";
const SEC_OUTPUT: &str = "Ausgabe";
const SEC_TEXT: &str = "Text";

/// What the sections of the right print tray share while they are drawn (`App::print_settings`,
/// `sections::dispatch`): the app, and what their menus asked for (save as a file, the system's page setup).
struct PrintPass<'a> {
    app: &'a mut App,
    file: Option<Output>,
    setup: bool,
}

impl App {
    /// Left panel: the sections Vorlagen and Seiten.
    pub(super) fn print_left(&mut self, ui: &mut egui::Ui, l: &Layout) {
        // 1.8: sections as cards (sections/card.rs), the tray's scroll area as every tray's (sections::host)
        crate::sections::host::TrayHost::new(ui).id_salt("print-left").plain_column().home(crate::panel_zones::Side::Left, 0.0).show(ui, |ui| {
            crate::section_dock::scope(ui, PANEL_LEFT, |ui| {
                // the sections in the order they are shown (sections::dispatch)
                let mut tray = crate::sections::dispatch::Tray::<App>::new();
                tray.add(SEC_TEMPLATES, |ui, this: &mut App| {
                    if Section::new(SEC_TEMPLATES).menu_entries(&["Als Vorlage sichern …"]).show(ui, |ui| this.print_templates(ui)).menu_entry == Some(0) {
                        this.print_room.naming = Some(String::new());
                    }
                });
                tray.add(SEC_PAGES, |ui, this: &mut App| {
                    Section::new(SEC_PAGES).show(ui, |ui| this.print_pages(ui, l));
                });
                tray.run(ui, self);
            });
            ((), false)
        });
    }

    /// The built-in and the own templates; naming a new one.
    fn print_templates(&mut self, ui: &mut egui::Ui) {
        let mut choose: Option<Template> = None;
        let chosen = self.print_room.chosen.clone();
        {
            for t in tpl::builtin() {
                let active = chosen.as_deref() == Some(t.name.as_str());
                if lr::list_item(ui, crate::tr(&t.name), active).clicked() {
                    choose = Some(t);
                }
            }
            if !self.print_room.user.is_empty() {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(crate::tr("Eigene")).color(lr::TEXT_DIM()).small());
            }
            let mut remove: Option<PathBuf> = None;
            let mut update: Option<String> = None;
            for (path, t) in &self.print_room.user {
                let active = chosen.as_deref() == Some(t.name.as_str());
                let r = lr::list_item(ui, &t.name, active);
                if r.clicked() {
                    choose = Some(t.clone());
                }
                r.context_menu(|ui| {
                    if ui.button(crate::tr("Mit aktuellen Einstellungen aktualisieren")).clicked() {
                        update = Some(t.name.clone());
                        ui.close();
                    }
                    if ui.button(crate::tr("In den Papierkorb legen")).clicked() {
                        remove = Some(path.clone());
                        ui.close();
                    }
                });
            }
            if let Some(name) = update {
                // "update" is the explicit wish to replace this own template
                self.print_save_template(&name, true);
            }
            if let Some(p) = remove {
                match crate::system::trash::delete(&p) {
                    Ok(()) => self.print_room.user.retain(|(q, _)| *q != p),
                    Err(e) => {
                        self.print_room.message = crate::trf!("Vorlage nicht entfernt: {e}", e = e);
                        self.print_room.message_is_error = true;
                    }
                }
            }
        }
        if let Some(t) = choose {
            let room = &mut self.print_room;
            room.chosen = Some(t.name.clone());
            // a template changes the layout, never the paper chosen in the page setup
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
        ui.add_space(4.0);
        if let Some(name) = self.print_room.replacing.clone() {
            // a template of the same name (or the same file name) is never replaced without asking
            ui.label(egui::RichText::new(crate::trf!("Vorlage „{a}“ gibt es schon.", a = name)).color(lr::TEXT()));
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
        } else {
        match self.print_room.naming.clone() {
            None => {}
            Some(mut name) => {
                ui.horizontal(|ui| {
                    let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut name).desired_width(LEFT_W - 100.0).hint_text(crate::tr("Name")));
                    r.request_focus();
                    let ok = !name.trim().is_empty() && (lr::secondary_button(ui, None, "Sichern").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    if ok {
                        let n = name.trim().to_string();
                        self.print_room.naming = None;
                        self.print_save_template(&n, false);
                    } else {
                        self.print_room.naming = Some(name.clone());
                    }
                });
            }
        }
        }
    }

    /// The pages of the print as small sheets with their cells; a click shows the page.
    fn print_pages(&mut self, ui: &mut egui::Ui, l: &Layout) {
        let n = l.pages.len();
        if n == 0 {
            ui.label(egui::RichText::new(crate::tr("Noch keine Seite")).color(lr::TEXT_DIM()));
            return;
        }
        let (pw, ph) = (l.width_mm as f32, l.height_mm as f32);
        // two columns of sheets, each at most 64 pt high
        let col_w = (ui.available_width() - 8.0) / 2.0;
        let s = ((col_w - 8.0) / pw).min(64.0 / ph);
        let size = Vec2::new(pw * s, ph * s);
        let shown = self.print_room.page;
        let mut go = None;
        for chunk in (0..n).collect::<Vec<_>>().chunks(2) {
            ui.horizontal(|ui| {
                for &k in chunk {
                    let (cell, r) = ui.allocate_exact_size(Vec2::new(col_w, size.y + 18.0), egui::Sense::click());
                    let sheet = Rect::from_center_size(Pos2::new(cell.center().x, cell.top() + size.y / 2.0), size);
                    let p = ui.painter();
                    p.rect_filled(sheet, 0.0, match l.background {
                        Background::White => PAPER_WHITE,
                        Background::Black => PAPER_BLACK,
                    });
                    for ph in &l.pages[k].photos {
                        let rr = Rect::from_min_size(sheet.min + Vec2::new(ph.image.x as f32 * s, ph.image.y as f32 * s), Vec2::new(ph.image.w as f32 * s, ph.image.h as f32 * s));
                        p.rect_filled(rr, 0.0, Color32::from_gray(0x80));
                    }
                    let active = k == shown;
                    if active || r.hovered() {
                        p.rect_stroke(sheet.expand(2.0), 0.0, egui::Stroke::new(if active { 2.0 } else { 1.0 }, if active { lr::TEXT_STRONG() } else { lr::TEXT_DIM() }), egui::StrokeKind::Outside);
                    }
                    p.text(Pos2::new(cell.center().x, sheet.bottom() + 4.0), egui::Align2::CENTER_TOP, (k + 1).to_string(), egui::FontId::proportional(11.0), if active { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
                    lr::hover_tip(ui, &r, &crate::trf!("Seite {a} zeigen", a = k + 1));
                    if r.clicked() {
                        go = Some(k);
                    }
                }
            });
        }
        if let Some(k) = go {
            self.print_room.page = k;
        }
    }

    /// Save the current settings as own template `name`; an existing one of the same file name only with `replace`
    /// (otherwise the room asks first).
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

    pub(super) fn print_right(&mut self, ui: &mut egui::Ui, l: &Layout) {
        // the footer is a fixed card of its own at the bottom of the panel, one card gap below the sections' cards
        // (they scroll under it) and ending where every panel ends, one gap above the filmstrip: its height is the
        // card measured in the last frame, so the card never grows past the panel's bottom
        let footer_id = ui.id().with("print-footer-h");
        let card_h: f32 = ui.ctx().data(|d| d.get_temp(footer_id)).unwrap_or(80.0);
        let footer_h = card_h + crate::sections::card::gap();
        let avail = ui.available_rect_before_wrap();
        let top = Rect::from_min_max(avail.min, Pos2::new(avail.max.x, avail.max.y - footer_h));
        let foot = Rect::from_min_max(Pos2::new(avail.min.x, avail.max.y - footer_h), avail.max);
        let busy = self.print_room.busy();
        let mut settings_ui = ui.new_child(egui::UiBuilder::new().max_rect(top).layout(egui::Layout::top_down(egui::Align::Min)));
        // Test hook (own data folder): GRAINEO_SIDEBAR_SCROLL=<pt> scrolls the settings, as in Develop
        let scroll = engine::env::var_os("GRAINEO_DATA_DIR").and(engine::env::var("GRAINEO_SIDEBAR_SCROLL").ok()).and_then(|v| v.parse::<f32>().ok()).filter(|_| ui.input(|i| i.time) < 8.0);
        let out = settings_ui.add_enabled_ui(!busy, |ui| {
            // the tray's scroll area as every tray's (sections::host); its fades and need below (the footer counts)
            crate::sections::host::TrayHost::new(ui).id_salt("print-settings").offset(scroll).no_sticky().bare().show(ui, |ui| (crate::section_dock::scope(ui, PANEL_RIGHT, |ui| self.print_settings(ui, l)), false))
        });
        // the home zone's need: the sections and the fixed footer below them
        crate::panel_zones::note_home(crate::panel_zones::Side::Right, out.inner.inner_rect.top(), out.inner.content_size.y + footer_h);
        crate::lr::card_scroll_fades(ui, &out.inner);
        // as wide as the cards above it (they leave the band of a shown scroll bar free)
        let bar = out.inner.content_size.y > out.inner.inner_rect.height() + 0.5;
        let foot = Rect::from_min_max(Pos2::new(foot.left(), foot.top() + crate::sections::card::gap()), Pos2::new(foot.right() - if bar { lr::SCROLL_BAND } else { 0.0 }, foot.bottom()));
        let mut f = ui.new_child(egui::UiBuilder::new().max_rect(foot).layout(egui::Layout::top_down(egui::Align::Min)));
        let top_y = f.cursor().top();
        crate::sections::card::card(&mut f, |ui| self.print_footer(ui, l));
        let measured = f.cursor().top() - top_y - crate::sections::card::gap();
        if (measured - card_h).abs() > 0.5 {
            ui.ctx().data_mut(|d| d.insert_temp(footer_id, measured));
            ui.ctx().request_repaint();
        }
        ui.allocate_rect(avail, egui::Sense::hover());
    }

    /// The template the settings started from (the chosen one, else the standard): a section's reset goes back to it.
    fn print_baseline(&self) -> Template {
        let chosen = self.print_room.chosen.as_deref();
        tpl::builtin().into_iter().chain(self.print_room.user.iter().map(|(_, t)| t.clone())).find(|t| Some(t.name.as_str()) == chosen).unwrap_or_default()
    }

    /// The sections Seite, Bild, Ausgabe and Text of the right panel.
    fn print_settings(&mut self, ui: &mut egui::Ui, l: &Layout) {
        let base = self.print_baseline();
        let unprintable = self.print_room.unprintable;
        let before = self.print_room.t.clone();
        let listed = self.print_room.proof.listed.clone();
        let installed = self.print_room.proof.installed.clone();
        // asked for from the soft proof switch: the section open, the colour choice in view and highlighted
        let now = ui.input(|i| i.time);
        let reveal = REVEAL_COLOR.with(|c| c.get()).filter(|_| now - REVEAL_START.with(|c| c.get()) < REVEAL_TIME);
        if reveal.is_none() {
            REVEAL_COLOR.with(|c| c.set(None));
        }
        if reveal.is_some() && crate::sections::api::open_now(SEC_OUTPUT) != Some(true) {
            crate::sections::api::reveal(SEC_OUTPUT);
        }
        // the sections in the order they are shown (sections::dispatch)
        let mut tray = crate::sections::dispatch::Tray::<PrintPass>::new();

        // ── SEITE ──
        tray.add(SEC_PAGE, |ui, cx: &mut PrintPass| {
            let PrintPass { app: this, setup, .. } = cx;
            let t = &mut this.print_room.t;
            let page_changed = t.paper != base.paper || t.margins_mm != base.margins_mm || t.grid != base.grid || t.page.background != base.page.background || t.page.guides != base.page.guides || t.page.crop_marks != base.page.crop_marks || t.page.page_info != base.page.page_info;
            // the page setup of the system (macOS); elsewhere printing goes through the PDF
            let page_entries: &[&str] = if crate::print_dialog::page_setup_available() { &["Drucker …"] } else { &[] };
            let page = Section::new(SEC_PAGE).changed(page_changed).menu_entries(page_entries).show(ui, |ui| page_section(ui, t, l, unprintable));
            if page.reset {
                t.paper = base.paper.clone();
                t.margins_mm = base.margins_mm;
                t.grid = base.grid;
                t.page.background = base.page.background;
                t.page.guides = base.page.guides;
                t.page.crop_marks = base.page.crop_marks;
                t.page.page_info = base.page.page_info;
            }
            if page.menu_entry == Some(0) {
                *setup = true;
            }
            if t.paper.orientation != before.paper.orientation {
                // switched by hand: the cells are divided anew for the other sheet (rows × columns swap)
                t.swap_grid_axes();
                this.print_room.orientation_manual = true;
            }
            let t = &mut this.print_room.t;
            // rows, columns, margins, gaps or paper changed: cells as large as possible again
            if t.grid.rows != before.grid.rows || t.grid.columns != before.grid.columns || t.margins_mm != before.margins_mm || t.grid.gap_mm != before.grid.gap_mm || t.paper != before.paper {
                t.grid.cell_mm = [0.0, 0.0];
            }
        });

        // ── BILD ──
        tray.add(SEC_IMAGE, |ui, cx: &mut PrintPass| {
            let t = &mut cx.app.print_room.t;
            let image_changed = t.image != base.image || t.page.darkroom_border != base.page.darkroom_border;
            if Section::new(SEC_IMAGE).changed(image_changed).show(ui, |ui| image_section(ui, t)).reset {
                t.image = base.image;
                t.page.darkroom_border = base.page.darkroom_border;
            }
        });

        // ── AUSGABE ──
        tray.add(SEC_OUTPUT, |ui, cx: &mut PrintPass| {
            let PrintPass { app: this, file, .. } = cx;
            let t = &mut this.print_room.t;
            let job_changed = t.job.draft != base.job.draft || t.job.ppi != base.job.ppi || t.job.sharpen != base.job.sharpen || t.job.bits16 != base.job.bits16 || t.job.color != base.job.color || t.job.jpeg_quality != base.job.jpeg_quality;
            let mut pick_icc = false;
            let job = Section::new(SEC_OUTPUT).changed(job_changed).menu_entries(&["Als JPEG sichern …", "Als TIFF sichern …"]).show(ui, |ui| output_section(ui, t, listed.as_deref(), &installed, &mut pick_icc, reveal));
            if job.reset {
                let output = t.job.output;
                t.job = base.job;
                t.job.output = output;
            }
            if pick_icc {
                crate::file_dialog::file(ui.ctx(), "print-icc", |d| d.set_title(crate::tr("Druckerprofil wählen")).add_filter(crate::tr("ICC-Profil"), &["icc", "icm"]));
            }
            match job.menu_entry {
                Some(0) => *file = Some(Output::Jpeg),
                Some(1) => *file = Some(Output::Tiff),
                _ => {}
            }
        });

        // ── TEXT ──
        tray.add(SEC_TEXT, |ui, cx: &mut PrintPass| {
            let t = &mut cx.app.print_room.t;
            let text_changed = t.page.photo_info != base.page.photo_info || t.page.page_numbers != base.page.page_numbers || t.page.text_off != base.page.text_off;
            let mut off = t.page.text_off;
            if Section::new(SEC_TEXT).changed(text_changed).switch(&mut off).show(ui, |ui| text_section(ui, t)).reset {
                t.page.photo_info = base.page.photo_info.clone();
                t.page.page_numbers = base.page.page_numbers;
                off = base.page.text_off;
            }
            t.page.text_off = off;
        });
        let mut cx = PrintPass { app: self, file: None, setup: false };
        tray.run(ui, &mut cx);
        let (file, setup) = (cx.file, cx.setup);
        ui.add_space(8.0);
        if self.print_room.t != before {
            // the chosen template stays marked until another is chosen; the settings are now its variant
            self.print_room.page = self.print_room.page.min(l.pages.len().saturating_sub(1));
        }
        if let Some(o) = file.filter(|_| !self.print_room.busy()) {
            let ctx = ui.ctx().clone();
            self.print_go(&ctx, o);
        }
        if setup {
            let t = self.print_room.t.clone();
            if !crate::print_dialog::begin_page_setup(&t) {
                self.print_room.message = crate::tr("Seiteneinrichtung nicht verfügbar").into();
                self.print_room.message_is_error = true;
            }
        }
    }

    fn print_footer(&mut self, ui: &mut egui::Ui, l: &Layout) {
        let room = &self.print_room;
        let t = &room.t;
        let ppi = t.job.effective_ppi();
        let (w, h) = l.size_px(ppi as f64);
        let mb = (w * h * if t.job.effective_bits16() { 6 } else { 3 }) as f64 / 1e6;
        let line = match &room.running {
            Some(r) => crate::trf!("Rechnet Seite {a} von {n} …", a = r.progress.0.max(1), n = r.progress.1.max(1)),
            None if !room.message.is_empty() => room.message.clone(),
            None => crate::trf!("{w} × {h} px je Seite · {mb} MB", w = w, h = h, mb = format!("{:.0}", mb)),
        };
        let color = if room.message_is_error && room.running.is_none() { Color32::from_rgb(0xe0, 0x80, 0x70) } else { lr::TEXT_DIM() };
        ui.add(egui::Label::new(egui::RichText::new(line).color(color).small()).truncate());
        if let Some(p) = &room.printer {
            ui.label(egui::RichText::new(crate::trf!("Drucker: {a}", a = p)).color(lr::TEXT_DIM()).small());
        }
        ui.add_space(6.0);
        let busy = room.busy();
        let can = !busy && !l.pages.is_empty() && !l.notes.contains(&Note::NoRoom);
        let mut go = None;
        let mut cancel = false;
        // one row as high as the buttons (a plain right-to-left layout would take all the height below it)
        let row = egui::vec2(ui.available_width(), 24.0);
        ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if busy {
                lr::main_button(ui, crate::tr("Rechnet …"), false);
                cancel = lr::secondary_button(ui, None, "Abbrechen").clicked();
            } else {
                let r = lr::main_button(ui, crate::tr("Drucken …"), can);
                lr::tip_key(ui, &r, "Seiten in voller Qualität rechnen und an den Druckdialog geben", "print");
                if r.clicked() {
                    go = Some(Output::Printer);
                }
                let r = ui.add_enabled_ui(can, |ui| lr::secondary_button(ui, None, "Als PDF sichern")).inner;
                lr::hover_tip(ui, &r, "Seiten in voller Qualität als PDF-Datei sichern");
                if r.clicked() {
                    go = Some(Output::Pdf);
                }
            }
        });
        if cancel {
            if let Some(r) = &self.print_room.running {
                r.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        if let Some(o) = go {
            let ctx = ui.ctx().clone();
            self.print_go(&ctx, o);
        }
    }

}

/// Section Seite: paper, orientation, margins, grid, background, guides and the marks on the sheet.
fn page_section(ui: &mut egui::Ui, t: &mut Template, l: &Layout, minimum: Option<tpl::Margins>) {
    let mut paper_id = t.paper.id.clone();
    row(ui, crate::tr("Papier"), |ui| {
        let shown = tpl::PAPERS.iter().find(|p| p.id == paper_id).map(|p| p.name.to_string()).unwrap_or_else(|| crate::tr("Frei").to_string());
        crate::lr::combo("print-paper").selected_text(shown).width(130.0).show_ui(ui, |ui| {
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
    let side = |ui: &mut egui::Ui, label: &str, v: &mut f64, min: Option<f64>| {
        row(ui, label, |ui| {
            mm_field(ui, v, 0.0..=200.0);
            if let Some(m) = min.filter(|m| *m > *v + 0.01) {
                ui.label(egui::RichText::new(crate::trf!("mind. {a} mm", a = fmt1(m))).color(lr::TEXT_DIM()).small());
            }
        });
    };
    lr::subheading(ui, "Ränder");
    side(ui, crate::tr("Oben"), &mut t.margins_mm.top, minimum.map(|m| m.top));
    side(ui, crate::tr("Unten"), &mut t.margins_mm.bottom, minimum.map(|m| m.bottom));
    side(ui, crate::tr("Links"), &mut t.margins_mm.left, minimum.map(|m| m.left));
    side(ui, crate::tr("Rechts"), &mut t.margins_mm.right, minimum.map(|m| m.right));
    if l.notes.contains(&Note::MarginRaised) {
        ui.label(egui::RichText::new(crate::tr("Ränder auf den bedruckbaren Bereich des Druckers angehoben")).color(lr::TEXT_DIM()).small());
    }
    lr::subheading(ui, "Raster");
    row(ui, crate::tr("Reihen × Spalten"), |ui| {
        lr::text_field_sized(ui, [44.0, 20.0], egui::DragValue::new(&mut t.grid.columns).range(1..=tpl::MAX_CELLS).clamp_existing_to_range(false).speed(0.1));
        ui.label("×");
        lr::text_field_sized(ui, [44.0, 20.0], egui::DragValue::new(&mut t.grid.rows).range(1..=tpl::MAX_CELLS).clamp_existing_to_range(false).speed(0.1));
    });
    row(ui, crate::tr("Abstand"), |ui| {
        mm_field(ui, &mut t.grid.gap_mm[1], 0.0..=100.0);
        ui.label("×");
        mm_field(ui, &mut t.grid.gap_mm[0], 0.0..=100.0);
    });
    // cell size: shows the size in effect; typing a value fixes it, the gap follows
    let mut cell = [l.cell_w, l.cell_h];
    let cell_changed = row(ui, crate::tr("Zelle B × H"), |ui| {
        let b = mm_field(ui, &mut cell[1], 1.0..=2000.0);
        ui.label("×");
        let a = mm_field(ui, &mut cell[0], 1.0..=2000.0);
        a | b
    });
    if cell_changed {
        t.grid.cell_mm = cell;
    }
    lr::subheading(ui, "Blatt");
    row(ui, crate::tr("Hintergrund"), |ui| {
        lr::segmented_pad(ui, &mut t.page.background, &[(Background::White, "Weiß"), (Background::Black, "Schwarz")], 8.0);
    });
    switch_row(ui, crate::tr("Hilfslinien"), &mut t.page.guides, "Ränder, Zellen und Maße in der Vorschau (werden nicht gedruckt)");
    switch_row(ui, crate::tr("Schnittmarken"), &mut t.page.crop_marks, "Kurze Linien im Rand an den Bildkanten");
    switch_row(ui, crate::tr("Seiteninformationen"), &mut t.page.page_info, "Datum, Vorlage, Farbraum, Auflösung und Schärfung klein unten links");
}

/// Section Bild: how a photo sits in its cell.
fn image_section(ui: &mut egui::Ui, t: &mut Template) {
    switch_row(ui, crate::tr("Ausfüllen"), &mut t.image.fill, "Zelle ganz füllen, Überstand abschneiden; im Bild ziehen verschiebt den Ausschnitt");
    switch_row(ui, crate::tr("Drehen und einpassen"), &mut t.image.rotate_to_fit, "Foto um 90° drehen, wenn es dann größer wird");
    switch_row(ui, crate::tr("Ein Foto pro Seite wiederholen"), &mut t.image.repeat_one_per_page, "Jede Zelle einer Seite zeigt dasselbe Foto");
    switch_row(ui, crate::tr("Rand der Dunkelkammer mitdrucken"), &mut t.page.darkroom_border, "Papier- und Filmrand der Dunkelkammer gehören zum Bild; sonst macht das Seitenlayout den Rand");
    switch_row(ui, crate::tr("Kontur"), &mut t.image.stroke.on, "Linie außen um jedes Foto");
    if t.image.stroke.on {
        row(ui, crate::tr("Konturbreite"), |ui| {
            lr::text_field_sized(ui, [70.0, 20.0], lr::localized(egui::DragValue::new(&mut t.image.stroke.width_pt).range(0.25..=10.0).clamp_existing_to_range(false).speed(0.05).max_decimals(2).suffix(" pt")));
        });
        row(ui, crate::tr("Konturfarbe"), |ui| {
            lr::segmented_pad(ui, &mut t.image.stroke.color, &[(Ink::Black, "Schwarz"), (Ink::Gray, "Grau"), (Ink::White, "Weiß")], 6.0);
        });
    }
}

/// How long the colour choice stays highlighted after the soft proof switch asked for a printer profile (seconds).
const REVEAL_TIME: f64 = 2.0;

thread_local! {
    /// The soft proof switch asked for the colour choice (time of the click; `-inf` once it was opened and scrolled to).
    static REVEAL_COLOR: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
    static REVEAL_START: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Show the colour choice of the section Ausgabe (the soft proof needs a printer profile): open, scrolled to,
/// highlighted for [`REVEAL_TIME`].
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

/// Section Ausgabe: colour (managed by the printer or through a printer profile), resolution, sharpening, bit depth,
/// draft. `listed`: the system's printer profiles; `pick`: "Andere Datei …" was chosen.
fn output_section(ui: &mut egui::Ui, t: &mut Template, listed: Option<&[super::proof::Listed]>, installed: &[String], pick: &mut bool, reveal: Option<f64>) {
    let c = &mut t.job.color;
    lr::choice(ui, "Farbraum der Seite", &mut c.space, &[(PageSpace::AdobeRgb, "Adobe RGB"), (PageSpace::Srgb, "sRGB")], "print");
    let managed = crate::tr("Vom Drucker verwaltet");
    let glossy = t.job.sharpen.media == Media::Glossy;
    let c = &mut t.job.color;
    // printers set up in the system first (the default one first), each with the profile model it matches; the other
    // models found in the drivers' profiles under "Weitere Profile …"
    let listed_v: &[super::proof::Listed] = listed.unwrap_or(&[]);
    let mut models: Vec<String> = listed_v.iter().filter_map(|x| x.model.clone()).collect();
    models.sort_by_key(|m| (print::icc::generic_model(m), m.to_lowercase()));
    models.dedup();
    let setup: Vec<(String, String, bool)> = installed
        .iter()
        .map(|q| {
            let key = super::proof::printer_key(listed_v, q);
            let has = models.contains(&key);
            (key, print::icc::display_name(q), has)
        })
        .collect();
    // two queues of the same printer (e.g. "…_Series" and "…_Series_2") are one choice
    let mut setup = setup;
    let mut seen = std::collections::HashSet::new();
    setup.retain(|s| seen.insert(s.0.clone()));
    let others: Vec<&String> = models.iter().filter(|m| !setup.iter().any(|s| s.0 == **m)).collect();
    // with a printer chosen the profile follows the paper (Glanz | Matt); a printer without profiles prints managed
    // (only once the profiles are read: before, the stored profile stays)
    let auto = c.printer.as_deref().filter(|_| listed.is_some()).map(|m| super::proof::auto_profile(listed_v, m, glossy));
    if let Some(found) = &auto {
        match found {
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
    let shown_printer = match (&c.printer, c.mode) {
        (Some(m), _) => setup.iter().find(|s| s.0 == *m).map_or_else(|| print::icc::display_name(m), |s| s.1.clone()),
        (None, ColorMode::PrinterManaged) => managed.to_string(),
        (None, ColorMode::Profile) => crate::tr("Eigenes Profil").to_string(),
    };
    let no_profile = crate::tr("(ohne Profil, vom Drucker verwaltet)");
    row(ui, crate::tr("Drucker"), |ui| {
        let r = crate::lr::combo("print-printer").selected_text(shown_printer.clone()).width(170.0).truncate().show_ui(ui, |ui| {
            if listed.is_none() {
                ui.label(egui::RichText::new(crate::tr("Drucker werden gelesen …")).color(lr::TEXT_DIM()));
            }
            for (key, name, has) in &setup {
                let label = if *has { name.clone() } else { format!("{name} {no_profile}") };
                if ui.selectable_label(c.printer.as_deref() == Some(key.as_str()), label).clicked() {
                    c.printer = Some(key.clone());
                }
            }
            if !others.is_empty() {
                ui.separator();
                ui.menu_button(crate::tr("Weitere Profile …"), |ui| {
                    for m in &others {
                        if ui.selectable_label(c.printer.as_deref() == Some(m.as_str()), print::icc::display_name(m)).clicked() {
                            c.printer = Some((*m).clone());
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
    let model = c.printer.clone().unwrap_or_default();
    let shown = match (&auto, c.mode, c.profile.as_deref()) {
        (Some(Some(p)), ..) => crate::trf!("{paper} (automatisch)", paper = print::icc::paper_part(&p.name, &model)),
        (Some(None), ..) => crate::tr("Kein passendes Profil – vom Drucker verwaltet").to_string(),
        (None, ColorMode::Profile, Some(p)) => listed_v.iter().find(|x| x.path == p).map(|x| x.name.clone()).unwrap_or_else(|| std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
        _ => crate::tr("Wählen …").to_string(),
    };
    row(ui, crate::tr("Papierprofil"), |ui| {
        let r = crate::lr::combo("print-color").selected_text(shown.clone()).width(170.0).truncate().show_ui(ui, |ui| {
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
                c.printer = None;
            }
        });
        lr::hover_tip(ui, &r.response, &shown);
    });
    if c.mode == ColorMode::Profile {
        lr::choice(ui, "Renderpriorität", &mut c.intent, &[(Intent::Perceptual, "Perzeptiv"), (Intent::Relative, "Relativ farbmetrisch")], "print");
        ui.add_enabled_ui(c.intent == Intent::Relative, |ui| {
            switch_row(ui, crate::tr("Tiefenkompensierung"), &mut c.black_point, "Das Schwarz des Fotos wird zum tiefsten Schwarz des Druckers (nur relativ farbmetrisch)");
        });
    }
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
        switch_row(ui, crate::tr("16 Bit"), &mut t.job.bits16, "Nur für die Datei (Drucker, PDF, TIFF), nicht in der Ansicht sichtbar");
    });
    let mut q = t.job.jpeg_quality as f64;
    if lr::slider_hint(ui, "JPEG-Qualität", &mut q, 50.0..=100.0, 92.0, 1.0, "Nur für die JPEG-Datei, nicht in der Ansicht sichtbar") {
        t.job.jpeg_quality = q.round() as u8;
    }
}

/// Section Text: caption under each photo and page numbers (the section's switch turns all text off).
fn text_section(ui: &mut egui::Ui, t: &mut Template) {
    let modes = [(InfoMode::Off, "Aus"), (InfoMode::Filename, "Dateiname"), (InfoMode::Title, "Titel"), (InfoMode::Date, "Datum"), (InfoMode::Exposure, "Aufnahmedaten"), (InfoMode::Custom, "Eigener Text")];
    row(ui, crate::tr("Bildunterschrift"), |ui| {
        let shown = modes.iter().find(|m| m.0 == t.page.photo_info.mode).map(|m| crate::tr(m.1)).unwrap_or_default();
        // narrower in a narrow place (e.g. this section in a zone under the left column): never over the name
        let w = (ui.available_width() - crate::lr::ITEM_GAP).clamp(60.0, 130.0);
        crate::lr::combo("print-info").selected_text(shown).width(w).show_ui(ui, |ui| {
            for (m, n) in modes {
                ui.selectable_value(&mut t.page.photo_info.mode, m, crate::tr(n));
            }
        });
    });
    if t.page.photo_info.mode == InfoMode::Custom {
        let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut t.page.photo_info.text).desired_width(f32::INFINITY).hint_text("{filename} {date} {camera} {exposure} {title}"));
        lr::hover_tip(ui, &r, "Platzhalter: {filename} {title} {date} {camera} {exposure}");
    }
    lr::subheading(ui, "Aufnahmedaten");
    let e = &mut t.page.photo_info.exif;
    switch_row(ui, crate::tr("Blende"), &mut e.aperture, "Blende nach der Bildunterschrift, z. B. f/5,6");
    switch_row(ui, crate::tr("Zeit"), &mut e.shutter, "Belichtungszeit, z. B. 1/250 s");
    switch_row(ui, crate::tr("ISO"), &mut e.iso, "Empfindlichkeit, z. B. ISO 100");
    switch_row(ui, crate::tr("Objektiv"), &mut e.lens, "Name des Objektivs");
    switch_row(ui, crate::tr("Kamera"), &mut e.camera, "Kameramodell");
    switch_row(ui, crate::tr("Datum"), &mut e.date, "Aufnahmedatum");
    if t.page.photo_info.mode != InfoMode::Off || !t.page.photo_info.exif.is_empty() {
        row(ui, crate::tr("Schriftgrad"), |ui| {
            lr::text_field_sized(ui, [70.0, 20.0], lr::localized(egui::DragValue::new(&mut t.page.photo_info.size_pt).range(6.0..=16.0).clamp_existing_to_range(false).speed(0.1).max_decimals(1).suffix(" pt")));
        });
    }
    switch_row(ui, crate::tr("Seitennummern"), &mut t.page.page_numbers, "Unten in der Mitte");
}

#[cfg(test)]
mod reveal_tests {
    use super::*;

    /// "Text" in a narrow place (a zone under the left column, about 210 pt): the caption's choice never lies over
    /// its name (1.8.0 QA: the combo kept 130 pt and covered "Bildunterschrift").
    #[test]
    fn text_rows_fit_a_narrow_zone() {
        let mut t = print::template::builtin().into_iter().next().unwrap();
        let ctx = egui::Context::default();
        for width in [210.0, 260.0] {
            let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, 900.0));
            for _ in 0..2 {
                let _ = crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0))), ..Default::default() }, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| text_section(ui, &mut t));
                });
            }
            let pairs = crate::ui_overlap::hit_pairs(&ctx, area);
            assert!(pairs.is_empty(), "{width} pt: overlapping controls {pairs:?}");
        }
    }

    #[test]
    fn soft_proof_without_profile_asks_for_the_colour_choice() {
        assert!(!revealing_color());
        reveal_color(5.0);
        assert!(revealing_color());
        assert_eq!(REVEAL_START.with(|c| c.get()), 5.0);
    }
}
