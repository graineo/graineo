//! The import window (⇧⌘I), with
//! the building blocks `lr::fold_card`, `lr::more_toggle`, `lr::head_menu_button`, `lr::folder_field`,
//! `lr::notice_line`:
//!
//! - head: "IMPORT", the source as a menu ([`sources`]: cards, cameras, recent folders, "Ordner wählen …", the catalog
//!   takeovers), the help card, ✕;
//! - middle ([`middle`]): the bar ("Neue · Alle", file types, thumbnail size, "Alle · Keine"), the photos by day (for
//!   "Hinzufügen" the folders), the status line;
//! - right ([`list`]): the mode as three segments, the notices ([`hints`]: one line, one remedy), the target folder and
//!   one box per group (Ordner, Stichwörter, Metadaten, Entwicklung, Bewertung, Sammlung, the rare ones closed). The
//!   list scrolls inside and never reaches under the foot;
//! - foot ([`footer`]): the template, one quiet line with size and free room, and the one gold button.
//!
//! The window only draws the import session (`import_session.rs`) and says what was clicked ([`Out`]); the session,
//! the scan, the start of the order and the result stay in `import_ui.rs`. After a start the window turns into the
//! small progress view ([`progress`]: bar, "37 von 1 204", the file, "Abbrechen" and "Im Hintergrund"); the order
//! belongs to the import service, "Im Hintergrund" closes the view, the ring on the import symbol of the head QUELLE
//! shows that it goes on and brings the view back, the activity list keeps pause and removing.

use super::*;

#[path = "list.rs"]
mod list;
#[path = "footer.rs"]
mod footer;
#[path = "hints.rs"]
mod hints;
#[path = "middle.rs"]
mod middle;
#[path = "progress.rs"]
mod progress;
#[path = "sources.rs"]
mod sources;

pub(super) use list::open_subfolders;
pub(super) use list::test_open;

/// Width of the list column: a share of the window between these bounds (narrow window: [`CARDS_W_NARROW`]).
const CARDS_W: (f32, f32) = (330.0, 400.0);
const CARDS_W_NARROW: f32 = 280.0;
/// Below this window width the list takes its narrow width.
const NARROW: f32 = 900.0;
/// Height of the head and the foot.
const HEAD_H: f32 = 50.0;
const FOOT_H: f32 = 66.0;
/// Id of the test aid that scrolls the card column once (`GRAINEO_IMPORT_WINDOW=…;cards=<pt>`).
pub(super) const CARDS_SCROLL_ID: &str = "import-cards-scroll";

/// What the window needs to know beyond the session.
pub(super) struct Frame<'a> {
    pub running: bool,
    pub done: bool,
    pub order_view: Option<&'a library::import_service::OrderView>,
    /// another import works or waits: this one queues behind it
    pub queue_behind: bool,
    /// why the import cannot start (German key)
    pub reason: Option<&'static str>,
    /// text of the gold button ("45 Fotos kopieren")
    pub button: String,
    pub collections: &'a [(i64, String)],
    pub target_gone: bool,
}

/// What was clicked in this frame.
pub(super) struct Out {
    pub answer: Answer,
    pub pick: side::Picks,
    pub eject: bool,
    pub show_twins: bool,
}

/// Outer size of the window: 1000 × 640 where the app window allows it, the grid grows with a wider window (up to
/// 1400 × 720), never larger than the app window.
fn size(ctx: &egui::Context) -> egui::Vec2 {
    let r = ctx.content_rect();
    let w = (r.width() - 48.0).clamp(860.0, 1400.0).min(r.width() - 16.0);
    let h = (r.height() - 48.0).clamp(560.0, 720.0).min(r.height() - 16.0);
    egui::vec2(w, h)
}

/// Draw the window for this frame.
pub(super) fn show(ctx: &egui::Context, imp: &mut Import, f: &Frame) -> Out {
    let mut out = Out { answer: Answer::Open, pick: side::Picks::default(), eject: false, show_twins: false };
    if compact(f, imp) {
        out.answer = progress::show(ctx, imp, f);
        return out;
    }
    let outer = size(ctx);
    let can = !f.running && !f.done && f.reason.is_none();
    let typing = ctx.egui_wants_keyboard_input();
    let frame = egui::Frame::new().fill(lr::WINDOW()).stroke(egui::Stroke::new(1.0, lr::RULE())).corner_radius(10);
    let modal = egui::Modal::new(egui::Id::unique("import-window")).frame(frame).backdrop_color(Color32::from_black_alpha(150)).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(outer, egui::Sense::hover());
        let narrow = rect.width() < NARROW;
        let cards_w = if narrow { CARDS_W_NARROW } else { (rect.width() * 0.32).clamp(CARDS_W.0, CARDS_W.1).floor() };
        let head = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), HEAD_H));
        let foot = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - FOOT_H), rect.max);
        let right = egui::Rect::from_min_max(egui::pos2(rect.right() - cards_w, head.bottom()), egui::pos2(rect.right(), foot.top()));
        let middle = egui::Rect::from_min_max(egui::pos2(rect.left(), head.bottom()), egui::pos2(right.left(), foot.top()));
        let p = ui.painter().clone();
        p.hline(rect.x_range(), head.bottom(), egui::Stroke::new(1.0, lr::RULE()));
        p.hline(rect.x_range(), foot.top(), egui::Stroke::new(1.0, lr::RULE()));
        p.vline(right.left(), right.y_range(), egui::Stroke::new(1.0, lr::RULE()));
        // a run: a thin progress line under the head
        if let Some(o) = f.order_view.filter(|_| f.running) {
            let fraction = if o.bytes_total > 0 { o.bytes as f32 / o.bytes_total as f32 } else { o.copied as f32 / o.photos.max(1) as f32 };
            let line = egui::Rect::from_min_size(egui::pos2(rect.left(), head.bottom() - 1.0), egui::vec2(rect.width() * fraction.clamp(0.0, 1.0), 2.0));
            p.rect_filled(line, 0.0, lr::TEXT_STRONG());
        }
        let mut child = |r: egui::Rect, layout: egui::Layout| {
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(layout));
            c.set_clip_rect(r.intersect(ui.clip_rect()));
            c.spacing_mut().item_spacing = egui::vec2(lr::ITEM_GAP, 6.0);
            c
        };
        let mut h = child(head.shrink2(egui::vec2(20.0, 0.0)), egui::Layout::left_to_right(egui::Align::Center));
        head_row(&mut h, imp, f, &mut out);
        let mut m = child(middle.shrink2(egui::vec2(14.0, 12.0)), egui::Layout::top_down(egui::Align::Min));
        middle::show(&mut m, imp, f, &mut out);
        let mut c = child(right, egui::Layout::top_down(egui::Align::Min));
        c.add_enabled_ui(!f.running && !f.done, |ui| list::show(ui, imp, f, &mut out.pick));
        let mut ft = child(foot.shrink2(egui::vec2(20.0, 0.0)), egui::Layout::left_to_right(egui::Align::Center));
        if let Some(a) = footer::show(&mut ft, imp, f, can) {
            out.answer = a;
        }
    });
    if !modal.is_top_modal {
        return out;
    }
    // Esc: first what lies over the window (placeholder editor, large view), then the window; never while it runs
    let esc = !modal.any_popup_open && ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if esc && out.answer == Answer::Open {
        if imp.subfolder_editor.is_some() || imp.names.editor.is_some() || imp.cameras_sheet {
            imp.subfolder_editor = None;
            imp.names.editor = None;
            imp.cameras_sheet = false;
        } else if imp.big.is_some() && !f.running && !f.done {
            imp.big = None;
        } else if f.running {
            // Esc during a run continues in the background (never cancels)
            out.answer = Answer::Primary;
        } else {
            out.answer = Answer::Cancel;
        }
    }
    // ↩ = the gold button (not while typing, not while the editor is open)
    if out.answer == Answer::Open && !typing && imp.subfolder_editor.is_none() && imp.names.editor.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.is_none()) && (can || f.done) {
        out.answer = Answer::Primary;
    }
    out
}

/// The small progress view that replaces the window after the start (see [`progress`]).
fn compact(f: &Frame, imp: &Import) -> bool {
    f.running || (imp.finished.is_some() && !imp.result_open)
}

/// "IMPORT", the source as a menu, the help card and ✕.
fn head_row(ui: &mut egui::Ui, imp: &mut Import, f: &Frame, out: &mut Out) {
    ui.spacing_mut().item_spacing.x = 0.0;
    let mut job = egui::text::LayoutJob::default();
    job.append(&crate::tr("Import").to_uppercase(), 0.0, egui::TextFormat { font_id: lr::semibold(13.0), color: lr::TEXT_STRONG(), extra_letter_spacing: 1.8, ..Default::default() });
    ui.label(job);
    ui.add_space(16.0);
    let max_w = (ui.available_width() - 90.0).max(120.0);
    ui.add_enabled_ui(!f.running && !f.done, |ui| {
        let r = sources::head_button(ui, imp, max_w);
        // with the copy button of a missing library in it, the menu decides itself what closes it (`sources::menu`)
        let closing = if imp.cameras.missing().is_some() { egui::PopupCloseBehavior::CloseOnClickOutside } else { egui::PopupCloseBehavior::CloseOnClick };
        egui::Popup::menu(&r).align(egui::RectAlign::BOTTOM_START).close_behavior(closing).show(|ui| sources::menu(ui, imp, &mut out.pick));
    });
    ui.add_space(8.0);
    crate::help::info(ui, "import", "Fotos importieren", &crate::help::IMPORT);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let r = ui.add(egui::Button::new("").frame(false).min_size(egui::vec2(26.0, 26.0)));
        let c = if r.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
        if r.hovered() {
            ui.painter().rect_filled(r.rect, lr::RADIUS_INNER, lr::HOVER_FILL());
        }
        lr::line_icon(ui.painter(), r.rect.shrink(6.0), lr::LineIcon::Close, c);
        lr::tip_key(ui, &r, "Schließen", "Esc");
        if r.clicked() {
            out.answer = Answer::Cancel;
        }
    });
}

/// The source as words: "Karte „SIGMA“", the camera's or the folder's name.
pub(super) fn source_name(imp: &Import) -> Option<String> {
    let q = imp.source.as_ref()?;
    if imp.cards.contains(q) {
        return Some(crate::trf!("Karte „{n}“", n = folder_name(q)));
    }
    if camera::is_camera(Some(q)) {
        return Some(camera::name_of(imp).unwrap_or_else(|| crate::tr("Kamera").to_string()));
    }
    Some(folder_name(q))
}

/// Name of a folder for a list (the last part; the whole path as tooltip).
pub(super) fn folder_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Photos the placeholder editor shows its result at: the first and the last chosen photo and one that lacks what
/// the pattern needs (no capture date or no camera name), as far as there are any; with their place in the import.
///
/// `named`: for file names, where a photo without a capture time takes the day of the file, as the import does.
pub(super) fn samples(imp: &Import, named: bool) -> Vec<(crate::token_editor::pattern::Sample, u32)> {
    let cells: Vec<usize> = imp.chosen().collect();
    let cells = if cells.is_empty() { (0..imp.cells.len()).collect() } else { cells };
    let sample = |ci: usize| {
        let k = &imp.cand[imp.cells[ci].members[0]];
        crate::token_editor::pattern::Sample {
            file: k.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            capture: k.capture.clone().or_else(|| (named && library::card_import::is_day(&k.tag)).then(|| k.tag.clone())),
            camera: imp.camera_names.vars(k.body.as_ref(), &k.format),
            title: None,
            mono: false,
            chapter: None,
            creator: None,
            copyright: None,
        }
    };
    let last = cells.len().saturating_sub(1);
    let odd = cells.iter().position(|&ci| {
        let k = &imp.cand[imp.cells[ci].members[0]];
        k.capture.is_none() || k.body.is_none()
    });
    let mut at: Vec<usize> = Vec::new();
    for i in [Some(0), Some(last), odd].into_iter().flatten() {
        if i < cells.len() && !at.contains(&i) {
            at.push(i);
        }
    }
    at.into_iter().map(|i| (sample(cells[i]), i as u32)).collect()
}

/// The folders the first chosen photo goes to below the target ("2026/2026-12-14"), `None` without "by date".
pub(super) fn sub_folders(imp: &Import) -> Option<String> {
    let first = imp.chosen().next().map(|ci| &imp.cand[imp.cells[ci].members[0]]);
    sub_folders_of(imp, first)
}

/// The folders below the target for one photo (`None`: the first chosen; without "by date" `None`).
fn sub_folders_of(imp: &Import, k: Option<&Candidate>) -> Option<String> {
    if !imp.by_date {
        return None;
    }
    let day = k.map(|k| k.tag.clone()).filter(|t| t.len() == 10).unwrap_or_else(ci::today);
    let cam = k.map(|k| imp.camera_names.vars(k.body.as_ref(), &k.format)).unwrap_or_else(library::folder_pattern::CameraVars::unknown);
    Some(library::folder_pattern::parts_for(&imp.folder_pattern, &day, &cam).join("/"))
}
