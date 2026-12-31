//! The export window (⇧⌘E):
//!
//! - head: "EXPORT" and the photos as a menu (this photo / selection / filtered / all), ✕;
//! - left (from [`PREVIEW_MIN_WINDOW`] wide): a quiet preview of the first photo with its output size and the
//!   estimated file size (`export_window_preview`);
//! - right: the template as a large menu (`export_window_templates`: the saved ones, save, rename, delete), what runs
//!   or waits, a notice when the target does not answer, then the boxes (`export_window_list`): Format, Größe,
//!   Ziel, Name, Metadaten and the rare ones closed. The right column scrolls inside the window;
//! - foot: one quiet line (estimated size and target) and the one gold button.
//!
//! The window owns only what it shows (name editor, list editing, the write test, the size probe); the export settings
//! stay the App's, the queue `export_queue`'s. Pressing the button queues an order like the fach does.

use eframe::egui;

use crate::dialog;
use crate::export_ui::Scope;
use crate::lr;
use crate::token_editor::TokenEditor;
use crate::App;

/// Width of the preview column.
pub(crate) const PREVIEW_W: f32 = 250.0;
/// Below this window width the preview is left out.
pub(crate) const PREVIEW_MIN_WINDOW: f32 = 560.0;
/// Largest window.
const MAX_SIZE: egui::Vec2 = egui::vec2(900.0, 860.0);
/// Height of the head and the foot.
const HEAD_H: f32 = 50.0;
const FOOT_H: f32 = 66.0;

/// The groups of the export settings: what a template remembers per group, what the gold dot of a card compares and
/// what ⌥-click on a card head puts back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Format,
    Size,
    Name,
    Target,
    Metadata,
    Watermark,
    Foveon,
    After,
    /// taken names (rule for an existing file)
    Other,
}

/// State of the open window.
#[derive(Default)]
pub(crate) struct State {
    /// the window was drawn last frame
    shown: bool,
    /// the file name editor (open while `Some`)
    pub(crate) editor: Option<TokenEditor>,
    /// template list: name being typed (new or renamed template)
    pub(crate) list: crate::export_window_templates::ListState,
    /// the size probe of the first photo
    pub(crate) preview: crate::export_window_preview::PreviewState,
    /// estimated size of one file ("≈ 0,4 MB"), shown beside the quality; set before the cards are drawn
    pub(crate) size_note: Option<String>,
    /// write test of the target folder (notice "Ziel nicht erreichbar")
    probe: Option<Probe>,
}

/// The write test of one folder and its answer.
struct Probe {
    dir: std::path::PathBuf,
    /// running (`None`: answered)
    run: Option<crate::export_probe::ExportProbe>,
    failed: Option<String>,
}

/// One note before the start (taken names, photos left out …): text and warning colour. A note about the photos of the
/// scope (`top`) stands over the list, the others under the name.
pub(crate) struct Hint {
    pub text: String,
    pub warn: bool,
    pub top: bool,
}

impl State {
    /// Forget the name editor (its pattern changed from outside, e.g. a reset to the template).
    pub fn editor_reset(&mut self) {
        self.editor = None;
    }
}

/// What the foot's buttons asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Open,
    Export,
    Cancel,
}

impl App {
    /// The export window; called every frame while it is open.
    pub(crate) fn export_dialog(&mut self, ctx: &egui::Context) {
        test_step(self, ctx);
        // in the grid the photo list follows the library only on demand (as in the fach)
        if self.in_grid() {
            self.sync_source(false);
        }
        if !self.export_window.shown {
            self.export_window.shown = true;
            self.export_window.editor = None;
        }
        // an earlier target inside an Apple Photos library or another program's package is never suggested
        if self.export_dir.as_deref().is_some_and(|d| library::write_target::check(d).is_err()) {
            self.export_dir = None;
        }
        let screen = ctx.content_rect();
        let size = egui::vec2(
            (screen.width() - 2.0 * dialog::SCREEN_GAP).min(MAX_SIZE.x).max(440.0_f32.min(screen.width() - 16.0)),
            (screen.height() - 2.0 * dialog::SCREEN_GAP).min(MAX_SIZE.y).max(360.0_f32.min(screen.height() - 16.0)),
        );
        let typing = ctx.egui_wants_keyboard_input();
        let frame = egui::Frame::new().fill(lr::WINDOW()).stroke(egui::Stroke::new(1.0, lr::RULE())).corner_radius(10);
        let mut answer = Answer::Open;
        let mut scope = Scope::default();
        let r = egui::Modal::new(egui::Id::unique("export-window")).frame(frame).backdrop_color(egui::Color32::from_black_alpha(150)).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let head = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), HEAD_H));
            let foot = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - FOOT_H), rect.max);
            let preview_w = if rect.width() >= PREVIEW_MIN_WINDOW { PREVIEW_W } else { 0.0 };
            let side = egui::Rect::from_min_max(egui::pos2(rect.left(), head.bottom()), egui::pos2(rect.left() + preview_w, foot.top()));
            let main = egui::Rect::from_min_max(egui::pos2(side.right(), head.bottom()), egui::pos2(rect.right(), foot.top()));
            let p = ui.painter().clone();
            p.hline(rect.x_range(), head.bottom(), egui::Stroke::new(1.0, lr::RULE()));
            p.hline(rect.x_range(), foot.top(), egui::Stroke::new(1.0, lr::RULE()));
            if preview_w > 0.0 {
                p.rect_filled(side, 0.0, lr::SIDE_FILL());
                p.vline(side.right(), side.y_range(), egui::Stroke::new(1.0, lr::RULE()));
            }
            let mut child = |r: egui::Rect, layout: egui::Layout| ui.new_child(egui::UiBuilder::new().max_rect(r).layout(layout));
            // head first: the scope decides the photos of everything below
            let mut h = child(head.shrink2(egui::vec2(20.0, 0.0)), egui::Layout::left_to_right(egui::Align::Center));
            scope = self.export_window_head(&mut h, &mut answer);
            if preview_w > 0.0 {
                let mut s = child(side.shrink2(egui::vec2(16.0, 16.0)), egui::Layout::top_down(egui::Align::Min));
                self.export_sample_column(&mut s, &scope);
            }
            let mut m = child(main, egui::Layout::top_down(egui::Align::Min));
            let hints = self.export_window_middle(&mut m, &scope);
            let mut f = child(foot.shrink2(egui::vec2(20.0, 0.0)), egui::Layout::left_to_right(egui::Align::Center));
            if self.export_window_foot(&mut f, &scope, &hints) {
                answer = Answer::Export;
            }
        });
        self.export_count = scope.items.len();
        // keys only for the topmost window: Esc closes the name editor first, then the window; ↩ exports
        if r.is_top_modal && answer == Answer::Open {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                if self.export_window.editor.is_some() {
                    self.export_window.editor = None;
                } else if !r.any_popup_open {
                    answer = Answer::Cancel;
                }
            } else if r.should_close() && self.export_window.editor.is_none() {
                answer = Answer::Cancel;
            } else if !typing && self.export_window.editor.is_none() && self.export_can_start(&scope) && dialog::enter_pressed(ctx, &r) {
                answer = Answer::Export;
            }
        }
        match answer {
            Answer::Export if self.export_can_start(&scope) => {
                if self.export_requested(ctx, scope.items) {
                    self.close_export_window();
                }
            }
            Answer::Cancel => {
                self.close_export_window();
                self.export_names_ui.pick = None;
            }
            _ => {}
        }
    }

    pub(crate) fn close_export_window(&mut self) {
        self.show_export = false;
        self.export_window.shown = false;
        self.export_window.editor = None;
        self.export_window.probe = None;
        self.export_watermark.flush();
    }

    /// The main button may start: photos in the scope that the format fits, no folder choice waiting, the target answered (or is still
    /// being tested).
    fn export_can_start(&mut self, scope: &Scope) -> bool {
        !scope.items.is_empty() && scope.misfit.is_none() && self.export_names_ui.pick.is_none() && !self.export_target_failed() && self.export_watermark.headers.is_none() && self.export_watermark_problem().is_none()
    }

    /// The write test of the current target failed (the folder does not answer or cannot be written).
    pub(crate) fn export_target_failed(&self) -> bool {
        !self.export_naming.beside && self.export_window.probe.as_ref().is_some_and(|p| p.failed.is_some() && Some(&p.dir) == self.export_dir.as_ref())
    }

    /// The head: title, the photos as a menu, ✕. Returns the scope.
    fn export_window_head(&mut self, ui: &mut egui::Ui, answer: &mut Answer) -> Scope {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (options, mut chosen) = self.export_scope_choices();
        let mut job = egui::text::LayoutJob::default();
        job.append(&crate::tr("Export").to_uppercase(), 0.0, egui::TextFormat { font_id: lr::semibold(13.0), color: lr::TEXT_STRONG(), extra_letter_spacing: 1.8, ..Default::default() });
        ui.label(job);
        ui.add_space(16.0);
        let tips = [crate::tr("Die gewählten Fotos, ohne Auswahl das aktive"), crate::tr("Alle Fotos, die der Filter zeigt"), crate::tr("Alle Fotos der Ansicht")];
        let shown = options.iter().find(|(i, _)| *i == chosen).map(|(_, l)| l.clone()).unwrap_or_default();
        let max_w = (ui.available_width() - 90.0).max(100.0);
        let button = lr::head_menu_button(ui, lr::LineIcon::Image, &shown, max_w, "Fotos wählen: dieses Foto, Auswahl, Gefilterte oder Alle");
        egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_START).show(|ui| {
            for (i, label) in &options {
                let r = ui.selectable_label(*i == chosen, label);
                lr::hover_tip(ui, &r, tips[(*i).min(2)]);
                if r.clicked() {
                    chosen = *i;
                    ui.close();
                }
            }
        });
        self.export_scope = chosen;
        let (items, unreachable) = self.export_scope_items(chosen);
        let scope = self.export_scope_facts(ui, items, unreachable);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = ui.add(egui::Button::new("").frame(false).min_size(egui::vec2(26.0, 26.0)));
            let c = if r.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
            if r.hovered() {
                ui.painter().rect_filled(r.rect, lr::RADIUS_INNER, lr::HOVER_FILL());
            }
            lr::line_icon(ui.painter(), r.rect.shrink(6.0), lr::LineIcon::Close, c);
            lr::tip_key(ui, &r, "Schließen", "Esc");
            if r.clicked() {
                *answer = Answer::Cancel;
            }
        });
        scope
    }

    /// The right column: the template menu, what runs, the notices, the boxes; returns the notes before the start
    /// (also for the tests).
    pub(crate) fn export_window_middle(&mut self, ui: &mut egui::Ui, scope: &Scope) -> Vec<Hint> {
        let ctx = ui.ctx().clone();
        let hints = self.export_hints(&ctx, scope);
        self.export_window.size_note = self.export_estimate_one(scope).map(crate::export_window_preview::approx_size);
        // the window's ground behind the boxes: they are cards lying on it, as the sections of the side panels
        ui.painter().rect_filled(ui.max_rect(), 0.0, lr::IMAGE_BG());
        egui::ScrollArea::vertical().id_salt("export-window-middle").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 12, top: 16, bottom: 14 }).show(ui, |ui| {
                let w = ui.available_width();
                ui.set_width(w);
                ui.spacing_mut().item_spacing.y = 10.0;
                self.export_template_menu(ui);
                for h in hints.iter().filter(|h| h.top) {
                    lr::notice_line(ui, if h.warn { lr::NoticeKind::Warn } else { lr::NoticeKind::Info }, &h.text, None);
                }
                self.export_misfit_notice(ui, scope);
                self.export_watermark_poll(&ctx);
                self.export_watermark_notice(ui);
                if self.export_target_failed() {
                    self.export_target_notice(ui);
                }
                if !self.export_queue.is_idle() {
                    self.export_running_card(ui);
                }
                lr::fold_cards(ui, |ui| self.export_list(ui, scope, &hints));
            });
        });
        if let Some(d) = crate::file_dialog::fetch_one("export-ordner") {
            self.set_export_dir(d);
            self.export_naming.beside = false;
        }
        hints
    }

    /// The notice over the list: the target folder does not answer; remedy: another folder.
    fn export_target_notice(&mut self, ui: &mut egui::Ui) {
        let why = self.export_window.probe.as_ref().and_then(|p| p.failed.clone()).unwrap_or_default();
        let detail = crate::menu::i18n::tr_msg(&why).into_owned();
        let text = if detail.is_empty() { crate::tr("Ziel nicht erreichbar").to_string() } else { format!("{}: {detail}", crate::tr("Ziel nicht erreichbar")) };
        if lr::notice_line(ui, lr::NoticeKind::Warn, &text, Some("Anderer Ordner …")) {
            crate::file_dialog::target_folder(ui.ctx(), "export-ordner", |d| d);
        }
    }

    /// The notes before the start: photos left out, the folder does not answer (the write test runs in the
    /// background for every other folder), names taken, the queue.
    fn export_hints(&mut self, ctx: &egui::Context, scope: &Scope) -> Vec<Hint> {
        let mut hints = Vec::new();
        if scope.items.is_empty() {
            hints.push(Hint { text: crate::tr("Keine Fotos im Umfang").into(), warn: false, top: true });
        }
        if scope.unreachable > 0 {
            hints.push(Hint { text: crate::trf!("{a} Originale nicht erreichbar (offline) – werden übersprungen", a = scope.unreachable), warn: true, top: true });
        }
        if !crate::browser::ACTIVE && !self.export_naming.beside {
            if let Some(dir) = self.export_dir.clone() {
                // (`poll` hands its answer out once: it is kept here; a hanging network drive must not freeze the window)
                let probe = &mut self.export_window.probe;
                if probe.as_ref().is_none_or(|p| p.dir != dir) {
                    *probe = Some(Probe { dir: dir.clone(), run: Some(crate::export_probe::ExportProbe::start_before_export(ctx, dir.clone())), failed: None });
                }
                if let Some(p) = probe {
                    if let Some(run) = &p.run {
                        match run.poll() {
                            crate::export_probe::Poll::Waiting => {}
                            crate::export_probe::Poll::Ready => p.run = None,
                            crate::export_probe::Poll::Failed(e) => {
                                engine::log(&format!("export window: write test failed: {e}"));
                                p.failed = Some(e);
                                p.run = None;
                            }
                        }
                    }
                }
            }
        }
        if !scope.items.is_empty() {
            let (_, notes, warn) = self.export_preview(ctx, &scope.items);
            for n in notes {
                hints.push(Hint { text: n, warn, top: false });
            }
        }
        let message = self.export_names_ui.message.clone();
        if !message.is_empty() {
            hints.push(Hint { text: message, warn: true, top: false });
        }
        hints
    }

    /// The foot: one quiet line (estimated size and target) and the buttons; returns whether the main button was
    /// clicked.
    fn export_window_foot(&mut self, ui: &mut egui::Ui, scope: &Scope, _hints: &[Hint]) -> bool {
        let n = scope.items.len();
        let can = self.export_can_start(scope);
        let label = self.export_button_label(n);
        // buttons from the right, the quiet line in the room left of them
        let font = egui::TextStyle::Button.resolve(ui.style());
        let main_w = ui.painter().layout_no_wrap(format!("{}  ↩", crate::tr(&label)), font.clone(), lr::TEXT()).size().x + 28.0;
        let cancel_w = ui.painter().layout_no_wrap(format!("{}  {}", crate::tr("Abbrechen"), crate::tr("Esc")), font, lr::TEXT()).size().x + 24.0;
        let left_w = (ui.available_width() - main_w - cancel_w - 2.0 * lr::ITEM_GAP - 16.0).max(40.0);
        let busy = !self.export_queue.is_idle();
        let total = self.export_estimate_total(scope).map(crate::export_window_preview::approx_size);
        let target = if busy {
            self.export_queue.running().map(|o| crate::trf!("nach „{a}“", a = o.label)).unwrap_or_else(|| crate::tr("nach der Warteschlange").into())
        } else {
            self.export_receipt_target(scope)
        };
        let failed = self.export_target_failed() && !busy;
        let text = match total {
            Some(t) => format!("{t} · {target}"),
            None => target,
        };
        ui.allocate_ui_with_layout(egui::vec2(left_w, lr::CONTROL_H + 4.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let r = ui.add(egui::Label::new(egui::RichText::new(&text).size(lr::SMALL_SIZE).color(if failed { lr::STATE_WARN() } else { lr::TEXT_DIM() })).truncate());
            lr::hover_tip(ui, &r, &text);
        });
        let mut go = false;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
            go = lr::main_button_min(ui, &format!("{}  ↩", crate::tr(&label)), can, main_w).clicked();
            if lr::secondary_button_min(ui, None, &format!("{}  {}", crate::tr("Abbrechen"), crate::tr("Esc")), cancel_w).clicked() {
                self.close_export_window();
                self.export_names_ui.pick = None;
            }
        });
        go
    }

    /// The target as words: the folder with the first photo's subfolder, "neben dem Original", the browser's downloads.
    fn export_receipt_target(&mut self, scope: &Scope) -> String {
        if crate::browser::ACTIVE {
            return crate::tr("Downloads des Browsers").to_string();
        }
        if self.export_naming.beside {
            return crate::tr("Neben dem Original").to_string();
        }
        let Some(dir) = self.export_dir.clone() else { return crate::tr("noch kein Ordner gewählt").to_string() };
        let mut out = lr::home_tilde(&sysdirs::display_path(&dir));
        if let Some(sub) = self.export_first_name().and_then(|n| std::path::Path::new(&n).parent().map(|p| p.to_string_lossy().into_owned())).filter(|s| !s.is_empty()) {
            out.push(std::path::MAIN_SEPARATOR);
            out.push_str(&sub);
        }
        let _ = scope;
        out
    }

}

/// A folder as its last two names ("…/Export/Web"), the whole path when it is short.
pub(crate) fn short_path(d: &std::path::Path) -> String {
    let full = lr::home_tilde(&sysdirs::display_path(d));
    let names: Vec<_> = d.components().rev().take(2).filter_map(|c| c.as_os_str().to_str().map(str::to_string)).collect();
    if full.chars().count() <= 24 || names.len() < 2 {
        return full;
    }
    format!("…/{}/{}", names[1], names[0])
}

/// Test aid `GRAINEO_EXPORT_WINDOW="name@<s>;template=<name>@<s>;list=new|rename|menu@<s>;scope=<0..2>@<s>;
/// open=<format|size|target|name|metadata|foveon|pairs|after>@<s>;more=<format|size|target|name|metadata|list>@<s>;
/// format=jpg|tif|png|original@<s>;size=full@<s>"` (with `GRAINEO_DATA_DIR`): seconds after the window was first drawn,
/// open the file name editor (`name`, also the former `open=name`; `open=none` closes it), apply a template, start
/// typing a new template name / renaming the chosen one / open the template menu, choose the scope, open a group of
/// the list (`open=`) or its "Mehr …" (`more=`), choose a format or the original size – the same values as the clicks
/// (screenshots without mouse control). Open the window with `GRAINEO_DIALOG=export`.
fn test_step(app: &mut App, ctx: &egui::Context) {
    use std::sync::Mutex;
    static PLAN: Mutex<Option<(f64, Vec<(String, f64)>)>> = Mutex::new(None);
    let now = ctx.input(|i| i.time);
    let mut due = Vec::new();
    {
        let mut plan = PLAN.lock().unwrap_or_else(|e| e.into_inner());
        let (start, steps) = plan.get_or_insert_with(|| {
            let steps = if engine::env::var_os("GRAINEO_DATA_DIR").is_some() { engine::env::var("GRAINEO_EXPORT_WINDOW").map(|v| crate::export_summary::parse_plan(&v)).unwrap_or_default() } else { Vec::new() };
            (now, steps)
        });
        if steps.is_empty() {
            return;
        }
        let t = now - *start;
        steps.retain(|(what, at)| {
            if *at <= t {
                due.push(what.clone());
                false
            } else {
                true
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    for what in due {
        eprintln!("export-window test: {what}");
        match what.as_str() {
            "name" | "open=name" => {
                app.export_open_name_editor();
                crate::export_window_list::test_open(ctx, Some("name"), None);
            }
            "open=none" => app.export_window.editor = None,
            _ => {}
        }
        if let Some(g) = what.strip_prefix("open=").filter(|g| *g != "none" && *g != "name") {
            crate::export_window_list::test_open(ctx, Some(g), None);
        } else if let Some(m) = what.strip_prefix("more=") {
            crate::export_window_list::test_open(ctx, None, Some(m));
        } else if let Some(f) = what.strip_prefix("format=") {
            use develop::export::Format;
            app.export_original = f == "original";
            match f {
                "tif" => app.export_format = Format::Tiff16,
                "png" => app.export_format = Format::Png16,
                "jpg" => app.export_format = Format::Jpeg { quality: 85 },
                "dng" => app.export_format = Format::Dng,
                "layers" => app.export_format = Format::RawLayers,
                _ => {}
            }
        } else if let Some(w) = what.strip_prefix("watermark=") {
            app.export_watermark.test_set(w);
        } else if what == "size=full" {
            app.export_limit_size = false;
            app.export_upscale = false;
        } else if let Some(name) = what.strip_prefix("template=") {
            if let Some((_, t)) = app.export_template_list().into_iter().find(|(_, t)| t.name == name) {
                app.export_choose_template(&t);
            }
        } else if let Some(n) = what.strip_prefix("scope=").and_then(|n| n.parse::<usize>().ok()) {
            app.export_scope = n.min(2);
        } else if let Some(l) = what.strip_prefix("list=") {
            app.export_window.list.test(l, app.export_names_ui.chosen.clone());
        }
    }
}
