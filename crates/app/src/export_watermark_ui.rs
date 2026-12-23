//! The group "Wasserzeichen" of the export window (design "Wasserzeichen beim Export"): the closed row says the state
//! ("Aus", the preset, the text); opened it holds on/off, the preset, text or image, place, size and opacity; "Mehr …"
//! holds font, colour, shadow, distance, rotation and tiles. Sizes are shares of the short edge, so a watermark looks
//! the same at every output size. The drawing is the crate `watermark`; the state and the presets are
//! `export_watermark`.

use eframe::egui;
use watermark::{Color, Kind, Style};

use crate::export_ui::{choice, row, row_if, row_wide, Scope, LABEL_W};
use crate::export_watermark::{Problem, Typing, DEFAULT_TEXT};
use crate::lr;
use crate::token_editor::{pattern, TokenEditor};
use crate::App;

/// Name of the "Mehr …" toggle of the group.
pub(crate) const MORE: &str = "export-watermark-more";
/// Width of the text editor sheet.
const EDITOR_W: f32 = 540.0;
/// Names of the nine places, row by row.
const PLACES: [&str; 9] = ["Oben links", "Oben Mitte", "Oben rechts", "Mitte links", "Mitte", "Mitte rechts", "Unten links", "Unten Mitte", "Unten rechts"];

impl App {
    /// Value of the closed row.
    pub(crate) fn export_watermark_summary(&self) -> String {
        if self.export_original {
            return crate::tr("Nicht bei Original").to_string();
        }
        self.export_watermark.summary()
    }

    /// The body of the group.
    pub(crate) fn export_watermark_body(&mut self, ui: &mut egui::Ui, scope: &Scope) {
        let before = self.export_watermark.spec.clone();
        let locked = self.export_original;
        let top = ui.cursor().top();
        ui.add_enabled_ui(!locked, |ui| {
            let mut on = self.export_watermark.spec.on;
            row_wide(ui, |ui| {
                lr::switch_text(ui, &mut on, crate::tr("Ein"));
            });
            self.export_watermark.spec.on = on;
            if on && !locked {
                self.export_watermark_main_rows(ui, scope);
                if lr::more_toggle(ui, MORE) {
                    self.export_watermark_more_rows(ui);
                }
            }
        });
        if locked {
            // greyed out: say why (a disabled widget reports no hover, so a hover area over the body)
            let r = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), top), egui::pos2(ui.max_rect().right(), ui.cursor().top()));
            let r = ui.interact(r, ui.id().with("export-watermark-locked"), egui::Sense::hover());
            lr::hover_tip(ui, &r, crate::tr("Originale werden unverändert exportiert"));
        }
        if self.export_watermark.spec != before {
            // changed by hand: no longer the preset as saved
            if self.export_watermark.chosen.is_some() && self.export_watermark.spec.on == before.on {
                self.export_watermark.chosen = None;
            }
            self.export_watermark.store_soon();
        }
    }

    /// The picture chosen in the file dialog: copied into the data folder on a helper thread, the setting then points
    /// at the copy ([`crate::export_watermark::State::poll_import`]).
    fn export_watermark_picture_answer(&mut self) {
        if let Some(p) = crate::file_dialog::fetch_one("export-watermark-image") {
            self.export_watermark.picking = false;
            let wake = self.export_wake();
            self.export_watermark.import_in_background(p, wake);
        }
    }

    /// The notice over the list when the watermark that is on cannot be drawn: the picture is missing (remedy: choose
    /// one; the main button waits for it), or the font is not on this computer and the built-in one stands in.
    pub(crate) fn export_watermark_notice(&mut self, ui: &mut egui::Ui) {
        self.export_watermark_picture_answer();
        let (text, remedy) = match self.export_watermark_problem() {
            Some(Problem::Preparing) => {
                lr::notice_line(ui, lr::NoticeKind::Info, crate::tr("Wasserzeichen wird vorbereitet …"), None);
                return;
            }
            Some(Problem::NoImage) => (crate::tr("noch kein Bild gewählt").to_string(), "Wählen …"),
            Some(Problem::ImageMissing) => (crate::tr("Bild nicht lesbar").to_string(), "Wählen …"),
            None if self.export_watermark_font_missing() => (crate::trf!("Schrift „{f}“ nicht gefunden – IBM Plex Sans stattdessen", f = watermark::fonts::display_name(&self.export_watermark.spec.font)), "IBM Plex Sans"),
            None => return,
        };
        if lr::notice_line(ui, lr::NoticeKind::Warn, &text, Some(remedy)) {
            if remedy == "Wählen …" {
                self.export_watermark.picking = true;
                crate::file_dialog::file(ui.ctx(), "export-watermark-image", |d| d.set_title(crate::tr("Wasserzeichen-Bild")).add_filter(crate::tr("Bilder"), &["png", "jpg", "jpeg"]));
            } else {
                self.export_watermark.spec.font = watermark::fonts::DEFAULT.into();
                self.export_watermark.store_soon();
            }
        }
    }

    /// The font of a text watermark that is on is not on this computer (a preset from another one).
    fn export_watermark_font_missing(&mut self) -> bool {
        if self.export_original || !self.export_format.is_finished_image() || !self.export_watermark.spec.on || self.export_watermark.spec.kind != watermark::Kind::Text {
            return false;
        }
        let wake = self.export_wake();
        self.export_watermark.assets(wake).font_missing && self.export_watermark.ready()
    }

    fn export_watermark_main_rows(&mut self, ui: &mut egui::Ui, scope: &Scope) {
        self.export_watermark_preset_row(ui);
        let mut kind = self.export_watermark.spec.kind;
        row(ui, "Art", |ui| {
            choice(ui, "export-watermark-kind", &mut kind, &[(Kind::Text, crate::tr("Text")), (Kind::Image, crate::tr("Bild"))], &[]);
        });
        self.export_watermark.spec.kind = kind;
        match kind {
            Kind::Text => self.export_watermark_text_row(ui, scope),
            Kind::Image => self.export_watermark_image_row(ui),
        }
        self.export_watermark_place_row(ui);
        let (range, default) = if kind == Kind::Text { (0.5..=15.0, 3.0) } else { (3.0..=100.0, 20.0) };
        let mut size = if kind == Kind::Text { self.export_watermark.spec.text_size } else { self.export_watermark.spec.image_size } as f64;
        row(ui, "Größe", |ui| {
            let w = ui.available_width().clamp(120.0, 320.0);
            lr::settings_slider_w(ui, "export-watermark-size", &mut size, range, default, 0.5, 1, "%", w);
        });
        if kind == Kind::Text {
            self.export_watermark.spec.text_size = size as f32;
        } else {
            self.export_watermark.spec.image_size = size as f32;
        }
        let mut opacity = self.export_watermark.spec.opacity as f64;
        row(ui, "Deckkraft", |ui| {
            let w = ui.available_width().clamp(120.0, 320.0);
            lr::settings_slider_w(ui, "export-watermark-opacity", &mut opacity, 0.0..=100.0, 70.0, 1.0, 0, "%", w);
        });
        self.export_watermark.spec.opacity = opacity as f32;
    }

    /// Row "Vorgabe": the saved watermarks and "Als Vorgabe sichern …"; the name of a new or renamed one is typed in a
    /// field under it.
    fn export_watermark_preset_row(&mut self, ui: &mut egui::Ui) {
        let list = self.export_watermark.presets();
        let chosen = self.export_watermark.chosen.clone();
        let shown = chosen.clone().unwrap_or_else(|| crate::tr("Eigene").to_string());
        let mut apply = None;
        let mut typing = None;
        let mut trash = None;
        row(ui, "Vorgabe", |ui| {
            lr::combo("export-watermark-preset").selected_text(shown).width((ui.available_width() - 6.0).max(80.0)).show_ui(ui, |ui| {
                for (path, p) in &list {
                    if ui.selectable_label(chosen.as_deref() == Some(p.name.as_str()), &p.name).clicked() {
                        apply = Some(p.clone());
                    }
                    let _ = path;
                }
                if !list.is_empty() {
                    ui.separator();
                }
                if lr::menu_item(ui, crate::tr("Als Vorgabe sichern …"), "", true) {
                    typing = Some(Typing::default());
                    ui.close();
                }
                if let Some(c) = chosen.as_ref().and_then(|c| list.iter().find(|(_, p)| &p.name == c)) {
                    if lr::menu_item(ui, crate::tr("Umbenennen …"), "", true) {
                        typing = Some(Typing { from: Some(c.1.name.clone()), text: c.1.name.clone() });
                        ui.close();
                    }
                    if lr::menu_item(ui, crate::tr("In den Papierkorb legen"), "", true) {
                        trash = Some(c.clone());
                        ui.close();
                    }
                }
            });
        });
        if let Some(p) = apply {
            self.export_watermark.set(p.spec.clone());
            self.export_watermark.chosen = Some(p.name);
        }
        if typing.is_some() {
            self.export_watermark.typing = typing;
        }
        if let Some((path, p)) = trash {
            self.export_watermark.trash_preset(&path, &p.name);
        }
        self.export_watermark_typing_row(ui, &list);
        if !self.export_watermark.message.is_empty() {
            let m = self.export_watermark.message.clone();
            lr::notice_line(ui, lr::NoticeKind::Warn, &m, None);
        }
    }

    fn export_watermark_typing_row(&mut self, ui: &mut egui::Ui, list: &[(std::path::PathBuf, crate::export_watermark::Preset)]) {
        let Some(mut typing) = self.export_watermark.typing.take() else { return };
        let taken = list.iter().any(|(_, p)| p.name.trim().eq_ignore_ascii_case(typing.text.trim()) && Some(&p.name) != typing.from.as_ref());
        let mut done = false;
        let mut cancel = false;
        row_wide(ui, |ui| {
            let id = ui.id().with("export-watermark-name");
            let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut typing.text).id(id).desired_width(ui.available_width() - 90.0));
            if !r.has_focus() && !ui.memory(|m| m.had_focus_last_frame(id)) {
                r.request_focus();
            }
            if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
            let ok = !typing.text.trim().is_empty() && !taken;
            if lr::secondary_button(ui, None, "Sichern").clicked() && ok || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && ok) {
                done = true;
            }
        });
        if taken {
            lr::notice_line(ui, lr::NoticeKind::Warn, crate::tr("Gibt es schon"), None);
        }
        if done {
            match typing.from.as_ref().and_then(|f| list.iter().find(|(_, p)| &p.name == f)) {
                Some(from) => {
                    self.export_watermark.rename_preset(from, &typing.text);
                }
                None => {
                    self.export_watermark.save_preset(&typing.text, false);
                }
            }
        } else if !cancel {
            self.export_watermark.typing = Some(typing);
        }
    }

    /// Row "Text": the text as marks in a well; a click opens the placeholder editor as a sheet below it.
    fn export_watermark_text_row(&mut self, ui: &mut egui::Ui, scope: &Scope) {
        let mut well = None;
        let open = self.export_watermark.editor.is_some();
        let stored = self.export_watermark.spec.text.clone();
        let mut clicked = false;
        row(ui, "Text", |ui| {
            let (r, c) = crate::export_window_list::name_well(ui, pattern::Kind::Watermark, &stored, None, open, 24.0);
            well = Some(r);
            clicked = c;
        });
        if clicked {
            if open {
                self.export_watermark.editor = None;
            } else {
                self.export_watermark.editor = Some(TokenEditor::new(pattern::Kind::Watermark, "export-watermark-text", &stored, DEFAULT_TEXT));
            }
        }
        if let Some(well) = well.filter(|_| self.export_watermark.editor.is_some()) {
            self.export_watermark_editor_popup(ui, &well, scope);
        }
    }

    /// The text editor as a sheet below the well; what is typed goes to the setting at once.
    fn export_watermark_editor_popup(&mut self, ui: &egui::Ui, well: &egui::Response, scope: &Scope) {
        let Some(mut editor) = self.export_watermark.editor.take() else { return };
        let samples = self.export_watermark_samples(&scope.items);
        let screen = ui.ctx().content_rect();
        let w = EDITOR_W.min(screen.width() - 32.0);
        let x = (well.rect.right() - w).clamp(screen.left() + 16.0, (screen.right() - w - 16.0).max(screen.left() + 16.0));
        let mut done = false;
        let area = egui::Area::new(egui::Id::new("export-watermark-editor")).order(egui::Order::Foreground).fixed_pos(egui::pos2(x, well.rect.bottom() + 6.0)).constrain(true).show(ui.ctx(), |ui| {
            lr::window_frame(14).show(ui, |ui| {
                ui.set_width(w - 28.0);
                ui.label(egui::RichText::new(crate::tr("Text").to_uppercase()).font(lr::semibold(10.0)).color(lr::SUBHEAD_LABEL()));
                ui.add_space(4.0);
                let outcome = editor.show(ui, &samples, None);
                let stored = match &outcome {
                    crate::token_editor::Outcome::Done(p) => p.clone(),
                    crate::token_editor::Outcome::Open => editor.stored(),
                };
                if stored != self.export_watermark.spec.text {
                    self.export_watermark.spec.text = stored;
                    self.export_watermark.chosen = None;
                    self.export_watermark.store_soon();
                }
                done = matches!(outcome, crate::token_editor::Outcome::Done(_));
            });
        });
        ui.ctx().move_to_top(area.response.layer_id);
        if !done {
            self.export_watermark.editor = Some(editor);
        }
    }

    /// Example photos of the text editor: the first ones of the scope, with the creator and copyright of the first and
    /// the last (read once).
    fn export_watermark_samples(&mut self, items: &[usize]) -> Vec<pattern::Sample> {
        let mut out: Vec<pattern::Sample> = items
            .iter()
            .take(12)
            .map(|&i| {
                let info = self.export_info(i, true, true);
                let file = self.entries[i].path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut camera = library::folder_pattern::CameraVars::unknown();
                if let Some(c) = info.camera {
                    camera.camera = c;
                }
                pattern::Sample { file, capture: info.capture, camera, title: info.title, mono: info.mono, chapter: None, creator: None, copyright: None }
            })
            .collect();
        let last = out.len().saturating_sub(1);
        for k in [0, last] {
            let Some(&i) = items.get(k) else { continue };
            let (image, path) = (self.entries[i].image, self.entries[i].path.clone());
            let (creator, copyright) = self.export_watermark_authors(image, &path);
            if let Some(s) = out.get_mut(k) {
                s.creator = creator;
                s.copyright = copyright;
            }
        }
        out
    }

    /// Creator and copyright of a photo, read from the library once.
    pub(crate) fn export_watermark_authors(&mut self, image: i64, path: &std::path::Path) -> (Option<String>, Option<String>) {
        self.export_watermark
            .authors
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                let mut f = photo_meta::export_meta::ExportFields::default();
                let _ = rawdev::host::get().export_library_fields(image, path, &mut f);
                (f.creator, f.copyright)
            })
            .clone()
    }

    /// Row "Bild": the picture's name and "Wählen …" (PNG with transparency or JPEG).
    fn export_watermark_image_row(&mut self, ui: &mut egui::Ui) {
        let name = self.export_watermark.spec.image.clone();
        let mut pick = false;
        row(ui, "Bild", |ui| {
            let shown = if name.is_empty() { crate::tr("noch kein Bild gewählt").to_string() } else { name.clone() };
            let button_w = 80.0;
            ui.allocate_ui_with_layout(egui::vec2((ui.available_width() - button_w - lr::ITEM_GAP).max(40.0), 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let r = ui.add(egui::Label::new(egui::RichText::new(&shown).color(if name.is_empty() { lr::TEXT_DIM() } else { lr::TEXT() })).truncate());
                lr::hover_tip(ui, &r, &shown);
            });
            pick = lr::secondary_button(ui, None, if name.is_empty() { "Wählen …" } else { "Ändern …" }).clicked();
        });
        if pick {
            self.export_watermark.picking = true;
            crate::file_dialog::file(ui.ctx(), "export-watermark-image", |d| d.set_title(crate::tr("Wasserzeichen-Bild")).add_filter(crate::tr("Bilder"), &["png", "jpg", "jpeg"]));
        }
    }

    /// Row "Lage": nine places in a grid, the chosen one filled.
    fn export_watermark_place_row(&mut self, ui: &mut egui::Ui) {
        let mut anchor = self.export_watermark.spec.anchor.min(8);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            ui.allocate_ui_with_layout(egui::vec2(LABEL_W, 20.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                ui.set_width(LABEL_W);
                ui.add(egui::Label::new(egui::RichText::new(crate::tr("Lage")).size(lr::SMALL_SIZE).color(lr::TEXT_DIM())).truncate());
            });
            ui.add_space(8.0);
            let (cell, gap) = (egui::vec2(24.0, 16.0), 3.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(cell.x * 3.0 + gap * 2.0, cell.y * 3.0 + gap * 2.0 + 6.0), egui::Sense::hover());
            for i in 0..9u8 {
                let (col, row) = ((i % 3) as f32, (i / 3) as f32);
                let r = egui::Rect::from_min_size(rect.min + egui::vec2(col * (cell.x + gap), 3.0 + row * (cell.y + gap)), cell);
                let resp = ui.interact(r, ui.id().with(("export-watermark-place", i)), egui::Sense::click());
                let on = i == anchor;
                let (fill, stroke) = if on { (lr::TEXT_DIM(), lr::TEXT_STRONG()) } else if resp.hovered() { (lr::HOVER_FILL(), lr::TILE_ON_FRAME()) } else { (lr::TILE_FILL(), lr::CARD_FRAME()) };
                ui.painter().rect(r, 2.0, fill, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
                lr::hover_tip(ui, &resp, crate::tr(PLACES[i as usize]));
                if resp.clicked() {
                    anchor = i;
                }
            }
        });
        self.export_watermark.spec.anchor = anchor;
    }

    /// "Mehr …": font, cut, colour, shadow, distance, rotation, tiles.
    fn export_watermark_more_rows(&mut self, ui: &mut egui::Ui) {
        let kind = self.export_watermark.spec.kind;
        if kind == Kind::Text {
            self.export_watermark_font_row(ui);
            self.export_watermark_style_row(ui);
            let mut c = self.export_watermark.spec.color;
            let tag = |c: Color| match c {
                Color::White => 0,
                Color::Black => 1,
                Color::Custom(_) => 2,
            };
            let mut which = tag(c);
            row(ui, "Farbe", |ui| {
                let w = ui.available_width();
                choice(ui, "export-watermark-color", &mut which, &[(0, crate::tr("Weiß")), (1, crate::tr("Schwarz")), (2, crate::tr("Eigene"))], &[]);
                if which == 2 {
                    let mut rgb = match c {
                        Color::Custom(v) => v,
                        _ => [200, 160, 60],
                    };
                    ui.add_space(6.0);
                    let _ = w;
                    egui::color_picker::color_edit_button_srgb(ui, &mut rgb);
                    c = Color::Custom(rgb);
                }
            });
            if which != tag(c) || which == 2 {
                c = match which {
                    0 => Color::White,
                    1 => Color::Black,
                    _ => match c {
                        Color::Custom(v) => Color::Custom(v),
                        _ => Color::Custom([200, 160, 60]),
                    },
                };
            }
            self.export_watermark.spec.color = c;
        }
        let mut shadow = self.export_watermark.spec.shadow;
        row_wide(ui, |ui| {
            lr::switch_text(ui, &mut shadow, crate::tr("Schatten"));
        });
        self.export_watermark.spec.shadow = shadow;
        let tiled = self.export_watermark.spec.tiled;
        let mut inset = self.export_watermark.spec.inset as f64;
        row_if(ui, "Abstand", !tiled, |ui| {
            let w = ui.available_width().clamp(120.0, 320.0);
            lr::settings_slider_w(ui, "export-watermark-inset", &mut inset, 0.0..=10.0, 2.0, 0.5, 1, "%", w);
        });
        self.export_watermark.spec.inset = inset as f32;
        let mut rot = self.export_watermark.spec.rotation as f64;
        row(ui, "Drehung", |ui| {
            let w = ui.available_width().clamp(120.0, 320.0);
            lr::settings_slider_w(ui, "export-watermark-rotation", &mut rot, -90.0..=90.0, if tiled { -30.0 } else { 0.0 }, 1.0, 0, "°", w);
        });
        self.export_watermark.spec.rotation = rot as f32;
        let mut t = tiled;
        row_wide(ui, |ui| {
            lr::switch_text(ui, &mut t, crate::tr("Kacheln"));
        });
        if t != tiled {
            self.export_watermark.spec.tiled = t;
            // the usual slant of a proof pattern, and back
            if t && self.export_watermark.spec.rotation == 0.0 {
                self.export_watermark.spec.rotation = -30.0;
            } else if !t && self.export_watermark.spec.rotation == -30.0 {
                self.export_watermark.spec.rotation = 0.0;
            }
        }
    }

    /// Row "Schriftschnitt": light, regular, bold or italic. A system font that lacks the chosen cut draws the regular
    /// one; the cuts it does not have are greyed out in the menu, with the reason as tooltip.
    fn export_watermark_style_row(&mut self, ui: &mut egui::Ui) {
        let font = self.export_watermark.spec.font.clone();
        let mut style = self.export_watermark.spec.style;
        let options = [(Style::Light, "Light"), (Style::Regular, "Regular"), (Style::Bold, "Bold"), (Style::Italic, "Kursiv")];
        row(ui, "Schriftschnitt", |ui| {
            let shown = options.iter().find(|(v, _)| *v == style).map(|(_, l)| crate::tr(l).to_string()).unwrap_or_default();
            lr::combo("export-watermark-style").selected_text(shown).width((ui.available_width() - 6.0).max(80.0)).show_ui(ui, |ui| {
                for (v, l) in options {
                    let has = watermark::fonts::has_style(&font, v);
                    let r = ui.add_enabled_ui(has, |ui| ui.selectable_label(style == v, crate::tr(l))).inner;
                    if !has {
                        r.clone().on_disabled_hover_text(crate::tr("Diese Schrift hat diesen Schnitt nicht"));
                    }
                    if r.clicked() && style != v {
                        style = v;
                    }
                }
            });
        });
        self.export_watermark.spec.style = style;
    }

    /// Row "Schrift": the shipped fonts, then the fonts of the system (found on a helper thread when the group is
    /// first opened).
    fn export_watermark_font_row(&mut self, ui: &mut egui::Ui) {
        let current = self.export_watermark.spec.font.clone();
        let system = watermark::fonts::system_fonts();
        let mut pick = None;
        row(ui, "Schrift", |ui| {
            lr::combo("export-watermark-font").selected_text(watermark::fonts::display_name(&current)).width((ui.available_width() - 6.0).max(80.0)).height(320.0).show_ui(ui, |ui| {
                for (id, name) in watermark::fonts::SHIPPED {
                    if ui.selectable_label(current == id, name).clicked() {
                        pick = Some(id.to_string());
                    }
                }
                ui.separator();
                match &system {
                    None => {
                        ui.add_enabled(false, egui::Label::new(egui::RichText::new(crate::tr("Systemschriften werden gesucht …")).color(lr::TEXT_DIM())));
                    }
                    Some(list) => {
                        for f in list.iter() {
                            let id = watermark::fonts::system_id(&f.family);
                            if ui.selectable_label(current == id, &f.family).clicked() {
                                pick = Some(id);
                            }
                        }
                    }
                }
            });
        });
        if system.is_none() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        }
        if let Some(id) = pick {
            self.export_watermark.spec.font = id;
        }
    }
}
