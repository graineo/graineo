//! The list of the export window (`export_window`): one box per group ([`lr::fold_card`], the same cards as the sections
//! of the side panels, several can be open at once) – titles are plain nouns:
//!
//! - **Format, Ziel, Name** are open at the start, **Größe, Metadaten** closed: the usual rows of the group
//!   (`export_ui`, `export_naming_ui`), rows that do not apply left out ([`hide_unavailable`]);
//! - **"Mehr …"** in a box: the rare rows – colour, print border, file size limit, subfolders, taken names, start
//!   number, keywords;
//! - **Foveon, RAW + JPEG, Öffnen** at the end, closed: what happens to Sigma files, to RAW + JPEG pairs and afterwards.
//!
//! A change dot on a box says the group differs from the chosen template; double click, ⌥-click or the menu ⋮ puts it
//! back.

use eframe::egui;

use crate::export_ui::{hide_unavailable, row_wide, Scope};
use crate::export_window::Group;
use crate::lr;
use crate::token_editor::{pattern, TokenEditor};
use crate::App;

/// Width of the file name editor.
const EDITOR_W: f32 = 540.0;
/// Names of the "Mehr …" toggles inside the boxes.
const MORE_FORMAT: &str = "export-format-more";
const MORE_SIZE: &str = "export-size-more";
const MORE_TARGET: &str = "export-target-more";
const MORE_NAME: &str = "export-name-more";
const MORE_METADATA: &str = "export-metadata-more";

/// Test aid `GRAINEO_EXPORT_WINDOW="open=<group>;more=<group>"`: open a box of the list / the "Mehr …" inside a box.
pub(crate) fn test_open(ctx: &egui::Context, group: Option<&str>, more: Option<&str>) {
    if let Some(g) = group {
        // the watermark sits below the fold of a small window: the groups above close for the screenshot
        if g == "watermark" {
            for other in ["format", "target", "name"] {
                lr::set_fold_open(&format!("export-{other}"), false);
            }
        }
        lr::set_fold_open(&format!("export-{g}"), true);
    }
    let salt = match more {
        Some("format") => MORE_FORMAT,
        Some("size") => MORE_SIZE,
        Some("target") => MORE_TARGET,
        Some("name") => MORE_NAME,
        Some("metadata") => MORE_METADATA,
        Some("watermark") => crate::export_watermark_ui::MORE,
        _ => return,
    };
    lr::set_more(ctx, salt, true);
}

impl App {
    /// The groups of the chosen template that differ (nothing without a template).
    fn export_card_differs(&mut self) -> (Option<crate::export_templates::Template>, crate::export_naming_ui::Differs) {
        let template = self.export_names_ui.chosen.clone().and_then(|c| self.export_template_list().into_iter().find(|(_, t)| t.name == c).map(|(_, t)| t));
        let differs = template.as_ref().map(|t| self.export_differs(t)).unwrap_or_default();
        (template, differs)
    }

    /// ⌥-click on a row: these groups back to the template.
    fn export_card_reset(&mut self, template: Option<&crate::export_templates::Template>, groups: &[Group]) {
        if let Some(t) = template {
            for &g in groups {
                self.export_reset_group(t, g);
            }
        }
    }

    /// Value of FORMAT for the closed box: "JPEG 92 · sRGB", "TIFF 16 bit · ProPhoto", "Original".
    fn export_format_summary(&self) -> String {
        if self.export_original {
            return crate::tr("Original").to_string();
        }
        let mut s = crate::export_summary::format_name(self.export_format);
        if self.export_format.is_scene_linear() {
            s.push_str(&format!(" · {}", self.export_options.linear_space.name()));
        } else if self.export_format.is_finished_image() {
            s.push_str(&format!(" · {}", self.export_color_space.name()));
        }
        s
    }

    /// Value of GRÖSSE: "2048 px · lange Kante"; "Original"; "2×".
    fn export_size_summary(&self) -> String {
        use develop::export::OutputSize;
        if self.export_upscale {
            return "2×".into();
        }
        if !self.export_limit_size {
            return crate::tr("Original").to_string();
        }
        match self.export_size {
            OutputSize::LongEdge(n) => format!("{n} px · {}", crate::tr("lange Kante")),
            OutputSize::ShortEdge(n) => format!("{n} px · {}", crate::tr("kurze Kante")),
            OutputSize::BoundingBox { width, height } | OutputSize::FixedBox { width, height } => format!("{width} × {height}"),
            OutputSize::Megapixel(m) => format!("{m} MP"),
        }
    }

    /// Value of ZIEL: the folder, "Neben dem Original", the browser's downloads.
    fn export_target_summary(&self) -> String {
        if crate::browser::ACTIVE {
            crate::tr("Downloads des Browsers").to_string()
        } else if self.export_naming.beside {
            crate::tr("Neben dem Original").to_string()
        } else {
            self.export_dir.as_ref().map(|d| crate::export_window::short_path(d)).unwrap_or_else(|| crate::tr("noch kein Ordner gewählt").into())
        }
    }

    /// Value of NAME: the file name of the first photo ("DP3M0454.jpg").
    fn export_name_summary(&self) -> String {
        match self.export_first_name() {
            Some(n) => std::path::Path::new(&n).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or(n),
            None => String::new(),
        }
    }

    /// Value of METADATEN: "Aufnahmedaten · ohne GPS".
    fn export_metadata_summary(&self) -> String {
        use develop::export::Metadata;
        let level = match self.export_options.metadata {
            Metadata::None => return crate::tr("Keine").to_string(),
            Metadata::Shooting => crate::tr("Aufnahmedaten"),
            Metadata::All => crate::tr("Alles"),
        };
        format!("{level} · {}", if self.export_options.gps { crate::tr("mit GPS") } else { crate::tr("ohne GPS") })
    }

    /// Value of FOVEON: the quality of the Sigma development.
    fn export_foveon_summary(&self) -> String {
        match self.export_engine {
            develop::export::Engine::Spp => crate::tr("Beste Qualität").to_string(),
            develop::export::Engine::Own => crate::tr("Entwurf (schnell)").to_string(),
        }
    }

    /// Value of RAW + JPEG: which files of a pair go out.
    fn export_pair_summary(&self) -> String {
        use crate::export_pairs::PairExport as P;
        match self.export_pair {
            P::Shown => crate::tr("Gezeigte Fassung").to_string(),
            P::Raw => "RAW".to_string(),
            P::Jpeg => "JPEG".to_string(),
            P::Both => crate::tr("Beide").to_string(),
        }
    }

    /// Value of ÖFFNEN: what happens afterwards.
    fn export_after_summary(&self) -> String {
        crate::export_after::AfterExport::options().iter().find(|(v, _)| *v == self.export_after.after).map(|(_, l)| crate::tr(l).to_string()).unwrap_or_default()
    }

    /// The boxes of the window ([`lr::fold_card`]): Format, Größe, Ziel, Name, Metadaten and the rare ones, closed:
    /// Foveon, RAW + JPEG, Öffnen.
    pub(crate) fn export_list(&mut self, ui: &mut egui::Ui, scope: &Scope, hints: &[crate::export_window::Hint]) {
        let (template, d) = self.export_card_differs();
        let failed = self.export_target_failed();
        let foveon = scope.has_x3f && scope.finished;
        let pairs = self.export_pair_count(&scope.items) > 0;
        let browser = crate::browser::ACTIVE;
        let mut reset: Vec<Group> = Vec::new();
        if lr::fold_card(ui, "export-format", "Format", true, d.format, &self.export_format_summary(), |ui| {
            hide_unavailable(true, || {
                self.export_format_rows(ui, scope);
                if self.export_format_has_more(scope) && lr::more_toggle(ui, MORE_FORMAT) {
                    self.export_format_more_rows(ui, scope);
                }
            })
        }) {
            reset.push(Group::Format);
        }
        if scope.finished
            && lr::fold_card(ui, "export-size", "Größe", false, d.size, &self.export_size_summary(), |ui| {
                hide_unavailable(true, || {
                    self.export_size_rows(ui, scope);
                    if lr::more_toggle(ui, MORE_SIZE) {
                        self.export_size_more_rows(ui, scope);
                    }
                })
            })
        {
            reset.push(Group::Size);
        }
        // the target is open at the start: it is the one thing an export needs
        if lr::fold_card(ui, "export-target", "Ziel", true, d.target || d.collision, &self.export_target_summary(), |ui| {
            hide_unavailable(true, || {
                self.export_where_rows(ui, failed);
                if lr::more_toggle(ui, MORE_TARGET) {
                    self.export_subfolder_rows(ui);
                    self.export_collision_row(ui);
                }
            })
        }) {
            reset.extend([Group::Target, Group::Other]);
        }
        if lr::fold_card(ui, "export-name", "Name", true, d.name, &self.export_name_summary(), |ui| {
            hide_unavailable(true, || {
                self.export_name_row(ui, scope);
                for h in hints.iter().filter(|h| !h.top) {
                    ui.add(egui::Label::new(egui::RichText::new(&h.text).size(lr::SMALL_SIZE).color(if h.warn { lr::STATE_WARN() } else { lr::TEXT_DIM() })).wrap());
                }
                if lr::more_toggle(ui, MORE_NAME) {
                    self.export_number_row(ui);
                }
            })
        }) {
            reset.push(Group::Name);
        }
        if scope.finished
            && lr::fold_card(ui, "export-metadata", "Metadaten", false, d.metadata, &self.export_metadata_summary(), |ui| {
                hide_unavailable(true, || {
                    self.export_metadata_rows(ui, scope);
                    // (the keywords are the only rare row, and only for "Alles")
                    if self.export_options.metadata == develop::export::Metadata::All && lr::more_toggle(ui, MORE_METADATA) {
                        self.export_metadata_more_rows(ui, scope);
                    }
                })
            })
        {
            reset.push(Group::Metadata);
        }
        // (finished images only; greyed out for the originals)
        if (scope.finished || self.export_original)
            && lr::fold_card(ui, "export-watermark", "Wasserzeichen", false, d.watermark, &self.export_watermark_summary(), |ui| hide_unavailable(true, || self.export_watermark_body(ui, scope)))
        {
            reset.push(Group::Watermark);
        }
        // the rare ones, closed (open when Foveon differs from the template)
        if foveon && lr::fold_card(ui, "export-foveon", "Foveon", d.foveon, d.foveon, &self.export_foveon_summary(), |ui| hide_unavailable(true, || self.export_foveon_row(ui, scope))) {
            reset.push(Group::Foveon);
        }
        if pairs {
            lr::fold_card(ui, "export-pairs", "RAW + JPEG", false, false, &self.export_pair_summary(), |ui| hide_unavailable(true, || self.export_pair_row(ui, &scope.items)));
        }
        if !browser && lr::fold_card(ui, "export-after", "Öffnen", false, d.after, &self.export_after_summary(), |ui| hide_unavailable(true, || self.export_after_rows(ui))) {
            reset.push(Group::After);
        }
        if browser {
            self.export_after.after = crate::export_after::After::Nothing;
        }
        if !reset.is_empty() {
            self.export_card_reset(template.as_ref(), &reset);
        }
    }

    /// Rows "Ziel" (folder or next to the original) and "Ordner" (the folder field with "Ändern …", the recent
    /// targets). The browser saves every file as a download.
    pub(crate) fn export_where_rows(&mut self, ui: &mut egui::Ui, failed: bool) {
        if crate::browser::ACTIVE {
            self.export_naming.beside = false;
            if self.export_dir.as_deref() != Some(std::path::Path::new(crate::file_dialog::DOWNLOADS)) {
                self.set_export_dir(std::path::PathBuf::from(crate::file_dialog::DOWNLOADS));
            }
            row_wide(ui, |ui| {
                ui.label(egui::RichText::new(crate::tr("Downloads des Browsers")).color(lr::TEXT()));
            });
            return;
        }
        let before = self.export_naming.clone();
        row_wide(ui, |ui| {
            crate::export_ui::choice(
                ui,
                "export-target",
                &mut self.export_naming.beside,
                &[(false, crate::tr("Ordner")), (true, crate::tr("Neben dem Original"))],
                &[crate::tr("Alle Fotos in einen gewählten Ordner"), crate::tr("Jedes Foto in den Ordner seines Originals")],
            );
        });
        self.export_naming_commit(&before);
        if !self.export_naming.beside {
            let dir = self.export_dir.clone();
            let button = if dir.is_none() { "Wählen …" } else { "Ändern …" };
            let w = ui.available_width();
            if lr::folder_field(ui, dir.as_deref(), "noch kein Ordner gewählt", button, failed, w).change {
                crate::file_dialog::target_folder(ui.ctx(), "export-ordner", |d| d);
            }
            self.export_destination_picker(ui, "export-window-recent", false);
        }
    }

    /// Row "Name": the pattern as marks in a well ("Originalname _ Nr 3 .jpg", "Bearbeiten ›"); a click opens the
    /// editor below it.
    pub(crate) fn export_name_row(&mut self, ui: &mut egui::Ui, scope: &Scope) {
        let ctx = ui.ctx().clone();
        let _ = self.export_preview(&ctx, &scope.items);
        let ext = if self.export_original {
            scope.items.first().and_then(|&i| self.entries[i].path.extension().map(|e| format!(".{}", e.to_string_lossy())))
        } else {
            Some(format!("{}.{}", self.export_format.name_suffix(), self.export_format.extension()))
        };
        let h = 32.0;
        let (well, clicked) = name_well(ui, pattern::Kind::ExportName, &self.export_naming.pattern, ext.as_deref(), self.export_window.editor.is_some(), h);
        if clicked {
            if self.export_window.editor.is_some() {
                self.export_window.editor = None;
            } else {
                self.export_open_name_editor();
            }
        }
        if self.export_window.editor.is_some() {
            self.export_name_editor_popup(ui, &well, scope);
        }
    }

    /// Open the file name editor (a click on the name, the test aid).
    pub(crate) fn export_open_name_editor(&mut self) {
        let pattern = self.export_naming.pattern.clone();
        let template = self.export_names_ui.chosen.clone().and_then(|c| self.export_template_list().into_iter().find(|(_, t)| t.name == c)).map(|(_, t)| t.naming.pattern).unwrap_or_else(|| engine::export_names::DEFAULT_PATTERN.into());
        self.export_window.editor = Some(TokenEditor::new(pattern::Kind::ExportName, "export-window-name", &pattern, &template));
    }

    /// The file name editor as a sheet below the name well (over the list).
    fn export_name_editor_popup(&mut self, ui: &egui::Ui, well: &egui::Response, scope: &Scope) {
        let Some(mut editor) = self.export_window.editor.take() else { return };
        let screen = ui.ctx().content_rect();
        let w = EDITOR_W.min(screen.width() - 32.0);
        let x = (well.rect.right() - w).clamp(screen.left() + 16.0, (screen.right() - w - 16.0).max(screen.left() + 16.0));
        let id = egui::Id::unique("export-name-editor");
        let mut done = false;
        let area = egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(egui::pos2(x, well.rect.bottom() + 6.0)).constrain(true).show(ui.ctx(), |ui| {
            lr::window_frame(14).show(ui, |ui| {
                ui.set_width(w - 28.0);
                ui.horizontal(|ui| {
                    lr::line_icon(ui.painter(), egui::Rect::from_min_size(ui.cursor().min + egui::vec2(0.0, 2.0), egui::vec2(14.0, 14.0)), lr::LineIcon::Tag, lr::TEXT_DIM());
                    ui.add_space(20.0);
                    ui.label(egui::RichText::new(crate::tr("Name").to_uppercase()).font(lr::semibold(10.0)).color(lr::SUBHEAD_LABEL()));
                });
                ui.add_space(4.0);
                done = self.export_name_editor(ui, &scope.items, &mut editor);
            });
        });
        ui.ctx().move_to_top(area.response.layer_id);
        if !done {
            self.export_window.editor = Some(editor);
        }
    }

    /// LÄUFT: the running export with its progress and the waiting ones (✕ per order), over the list.
    pub(crate) fn export_running_card(&mut self, ui: &mut egui::Ui) {
        let running = self.export_queue.running().is_some();
        lr::subheading(ui, if running { "Läuft" } else { "Warteschlange" });
        let mut cancel = None;
        if let Some(o) = self.export_queue.running() {
            let (done, total) = self.export_progress;
            let mut row = crate::activity_row::Row::new(format!("{} · {} → {}", o.label, photos(o.count), crate::export_window::short_path(&o.dir))).of(done, total).tip(sysdirs::display_path(&o.dir));
            if self.export_queue.paused() {
                row = row.paused();
            }
            let cancelling = engine::jobs::EXPORT_CANCEL.load(std::sync::atomic::Ordering::SeqCst);
            let buttons: Vec<(lr::Icon, &str)> = if cancelling { Vec::new() } else { vec![(lr::Icon::X, crate::tr("Abbrechen"))] };
            if crate::activity_row::show(ui, &row, &buttons).is_some() {
                cancel = Some(o.id);
            }
        }
        for o in self.export_queue.waiting() {
            let row = crate::activity_row::Row { count: Some(photos(o.count)), ..crate::activity_row::Row::new(o.label.clone()).waiting(crate::trf!("Wartet · Ziel: {d}", d = sysdirs::display_path(&o.dir))) };
            if crate::activity_row::show(ui, &row, &[(lr::Icon::X, crate::tr("Aus der Warteschlange nehmen"))]).is_some() {
                cancel = Some(o.id);
            }
        }
        if let Some(id) = cancel {
            self.export_cancel(Some(id));
        }
    }
}

/// "1 Foto" / "n Fotos".
fn photos(n: usize) -> String {
    if n == 1 { crate::tr("1 Foto").to_string() } else { crate::trf!("{n} Fotos", n = n) }
}

/// The file name as marks in a well: typed text strong, placeholders as tinted marks, the extension quiet,
/// "Bearbeiten ›" at the right. The whole well is one button.
pub(crate) fn name_well(ui: &mut egui::Ui, kind: pattern::Kind, stored: &str, ext: Option<&str>, open: bool, h: f32) -> (egui::Response, bool) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
    let frame = if open || resp.hovered() { lr::TILE_ON_FRAME() } else { lr::CARD_FRAME() };
    ui.painter().rect(rect, lr::RADIUS_INNER + 2.0, lr::TILE_FILL(), egui::Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    let edit = format!("{} ›", crate::tr("Bearbeiten"));
    let small = egui::FontId::monospace(lr::SMALL_SIZE);
    let eg = ui.painter().layout_no_wrap(edit, small.clone(), if resp.hovered() { lr::TEXT() } else { lr::TEXT_DIM() });
    let edit_x = rect.right() - 10.0 - eg.size().x;
    let ec = if resp.hovered() { lr::TEXT() } else { lr::TEXT_DIM() };
    ui.painter().galley(egui::pos2(edit_x, rect.center().y - eg.size().y / 2.0), eg, ec);
    // the marks in a child that never reaches under "Bearbeiten"
    let inner = egui::Rect::from_min_max(egui::pos2(rect.left() + 8.0, rect.top()), egui::pos2(edit_x - 8.0, rect.bottom()));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.set_clip_rect(inner.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing.x = 6.0;
    let p = pattern::Pattern::parse(kind, stored);
    let mut clicked = false;
    // what does not fit ends in "…" (the whole pattern is in the editor)
    let font = egui::FontId::monospace(lr::UI_SIZE);
    let ell_w = 14.0;
    let mut cut = false;
    'parts: for (i, t) in p.texts.iter().enumerate() {
        if !t.is_empty() {
            let w = child.painter().layout_no_wrap(t.clone(), font.clone(), lr::TEXT()).size().x;
            if w + ell_w > child.available_width() {
                cut = true;
                break 'parts;
            }
            child.label(egui::RichText::new(t).font(font.clone()).color(lr::TEXT_STRONG()));
        }
        if let Some(code) = p.marks.get(i) {
            let (label, group) = pattern::describe(kind, code);
            if lr::token_size(&child, crate::tr(label)).x + ell_w > child.available_width() {
                cut = true;
                break 'parts;
            }
            clicked |= lr::token(&mut child, label, group, false).clicked();
        }
    }
    if cut {
        child.label(egui::RichText::new("…").color(lr::TEXT_DIM()));
    } else if let Some(e) = ext {
        child.label(egui::RichText::new(e).size(lr::SMALL_SIZE).color(lr::TEXT_DIM()));
    }
    lr::hover_tip(ui, &resp, crate::tr(if kind == pattern::Kind::Watermark { "Text bearbeiten" } else { "Dateiname bearbeiten" }));
    // a click on a mark opens the editor like a click on the well
    let clicked = clicked || resp.clicked();
    (resp, clicked)
}
