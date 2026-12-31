//! Middle column of the import window: the grid grouped by capture day (head row with its own check: all / none /
//! partly), RAW+JPEG as one cell, and the large view of one photo (E, double click). Only the rows in view are drawn, so
//! 2 000 photos on a card cost no more than a screen full.

use super::*;
use crate::grid_selection::{self, Cursor, Marks, Nav, RowGeo};

/// Height of a day's head row.
const HEAD_H: f32 = 26.0;
/// Height of the head row of the large view.
const BAR_H: f32 = 26.0;

enum RowKind {
    Head(usize),
    /// cells of a day: positions `from..to` in that day's visible list
    Cells(usize, usize, usize),
}

struct Row {
    y: f32,
    h: f32,
    kind: RowKind,
}

/// Check or uncheck every visible, selectable cell for the import ("Alle" / "Keine" above the grid); the selection
/// stays as it is.
pub(super) fn check_all(imp: &mut Import, on: bool) {
    for ci in imp.visible_order() {
        if imp.selectable(ci) {
            imp.cells[ci].on = on;
        }
    }
    trace_marks(imp);
}

/// Weekday of a date `YYYY-MM-DD` (0 = Monday).
fn weekday(tag: &str) -> Option<usize> {
    let y: i32 = tag.get(..4)?.parse().ok()?;
    let m: i32 = tag.get(5..7)?.parse().ok()?;
    let d: i32 = tag.get(8..10)?.parse().ok()?;
    // Sakamoto (0 = Sunday)
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let w = (y + y / 4 - y / 100 + y / 400 + T[(m - 1).clamp(0, 11) as usize] + d).rem_euclid(7);
    Some(((w + 6) % 7) as usize)
}

/// "Sa 02.05.2026" from `2026-05-02`.
pub(super) fn day_label(tag: &str) -> String {
    const NAMES: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];
    let date = match (tag.get(..4), tag.get(5..7), tag.get(8..10)) {
        (Some(y), Some(m), Some(d)) => match (y.parse(), m.parse(), d.parse()) {
            (Ok(y), Ok(m), Ok(d)) => crate::menu::i18n::format::date(crate::menu::i18n::language(), y, m, d).unwrap_or_else(|| tag.to_string()),
            _ => tag.to_string(),
        },
        _ => tag.to_string(),
    };
    match weekday(tag) {
        Some(w) => format!("{} {date}", crate::tr(NAMES[w])),
        None => date,
    }
}

/// Short kind of a cell: "CR3+JPG", "X3F", "JPG".
fn cell_kind(imp: &Import, c: &Cell) -> String {
    let parts: Vec<&str> = c.members.iter().filter(|&&i| imp.member_on(c, i)).map(|&i| imp.cand[i].format.as_str()).collect();
    parts.join("+")
}

/// The file a cell shows: the JPEG half of RAW+JPEG (its embedded image is the same photo, read much faster than a
/// RAW's preview), otherwise the first file that is part of the import.
pub(super) fn picture_of(imp: &Import, c: &Cell) -> usize {
    c.members.iter().copied().find(|&i| library::import_select::is_jpeg_like(&imp.cand[i].format)).or_else(|| c.members.iter().copied().find(|&i| imp.member_on(c, i))).unwrap_or(c.members[0])
}

pub(super) fn cell_name(imp: &Import, c: &Cell) -> String {
    imp.cand[c.members[0]].path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The days shown ("Sa 02.05.2026 – Mo 04.05.2026"): the days that have a photo shown.
pub(super) fn date_range(imp: &Import) -> String {
    let shown: Vec<&Day> = imp.days.iter().filter(|d| d.cells.iter().any(|&ci| imp.cell_visible(ci))).collect();
    match (shown.first(), shown.last()) {
        (Some(a), Some(b)) if a.tag != b.tag => format!("{} – {}", day_label(&a.tag), day_label(&b.tag)),
        (Some(a), _) => day_label(&a.tag),
        _ => String::new(),
    }
}

/// Structure of the grid for one width: kept while nothing it depends on changes (the cells, the filters, the width),
/// so a frame costs no more than drawing the rows in view and the arrow keys have the rows at hand.
pub(super) struct Layout {
    key: u64,
    /// visible cells per day
    per_day: Vec<Vec<usize>>,
    /// heads and cell rows with their tops
    rows: Vec<Row>,
    /// the visible cells in display order (day by day)
    order: Vec<usize>,
    pos_of: HashMap<usize, usize>,
    /// the cell rows alone (for ↑/↓ and the rubber band)
    geo: Vec<RowGeo>,
    /// the days' head rows: top and day (grid_sticky.rs)
    heads: Vec<(f32, usize)>,
    /// per day the shown cells that can be imported and the size of the shown files
    selectable: Vec<Vec<usize>>,
    bytes: Vec<u64>,
    total: f32,
}

fn layout_key(imp: &Import, columns: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (imp.grid_version, imp.cells.len(), imp.cand.len(), columns, imp.cell_w.to_bits(), imp.show_existing, imp.show_identical, imp.filter.raw_only).hash(&mut h);
    let mut off: Vec<&String> = imp.filter.types_off.iter().collect();
    off.sort();
    off.hash(&mut h);
    h.finish()
}

/// The layout for `columns` (built again only when something it depends on changed).
fn layout(imp: &mut Import, columns: usize) -> Arc<Layout> {
    let key = layout_key(imp, columns);
    if let Some(l) = imp.layout.as_ref().filter(|l| l.key == key) {
        return l.clone();
    }
    let built = sysdirs::clock::Instant::now();
    let cell_h = (imp.cell_w * 0.9).round();
    let per_day: Vec<Vec<usize>> = imp.days.iter().map(|d| d.cells.iter().copied().filter(|&ci| imp.cell_visible(ci)).collect()).collect();
    let mut rows: Vec<Row> = Vec::new();
    let mut geo: Vec<RowGeo> = Vec::new();
    let mut heads = Vec::new();
    let mut y = 0.0;
    let mut first = 0;
    for (d, cells) in per_day.iter().enumerate() {
        if cells.is_empty() {
            continue;
        }
        heads.push((y, d));
        rows.push(Row { y, h: HEAD_H, kind: RowKind::Head(d) });
        y += HEAD_H;
        for from in (0..cells.len()).step_by(columns) {
            let to = (from + columns).min(cells.len());
            rows.push(Row { y, h: cell_h, kind: RowKind::Cells(d, from, to) });
            geo.push(RowGeo { top: y, height: cell_h, first: first + from, count: to - from });
            y += cell_h;
        }
        first += cells.len();
    }
    let selectable = per_day.iter().map(|cells| cells.iter().copied().filter(|&ci| imp.selectable(ci)).collect()).collect();
    let bytes = per_day.iter().map(|cells| cells.iter().flat_map(|&ci| imp.filter.files(&imp.cand, &imp.cells[ci].members)).map(|i| imp.cand[i].size).sum()).collect();
    let order: Vec<usize> = per_day.iter().flatten().copied().collect();
    let pos_of = order.iter().enumerate().map(|(p, &ci)| (ci, p)).collect();
    // a focus that is not shown any more (filter) moves on to a shown cell
    imp.cursor.retarget(&order);
    let l = Arc::new(Layout { key, per_day, rows, order, pos_of, geo, heads, selectable, bytes, total: y + 4.0 });
    imp.layout = Some(l.clone());
    if engine::env::var_os("GRAINEO_IMPORT_TRACE").is_some() {
        eprintln!("import-grid layout built: {} cells in {:.2} ms", l.order.len(), built.elapsed().as_secs_f64() * 1000.0);
    }
    l
}

/// The selection of the cells as the selection model sees it (every cell can be selected, also one that is already
/// in the library; the import checks `on` are a separate mark).
struct ImpMarks<'a>(&'a mut Import);

impl Marks for ImpMarks<'_> {
    fn is_on(&self, id: usize) -> bool {
        self.0.cells[id].sel
    }
    fn set(&mut self, id: usize, on: bool) {
        self.0.cells[id].sel = on;
    }
    fn selectable(&self, _id: usize) -> bool {
        true
    }
}

/// Run a selection step with the cursor taken out of the window state (it changes the checks as well).
fn step<R>(imp: &mut Import, f: impl FnOnce(&mut Cursor, &mut ImpMarks) -> R) -> R {
    let mut cursor = std::mem::take(&mut imp.cursor);
    let r = f(&mut cursor, &mut ImpMarks(imp));
    imp.cursor = cursor;
    trace_selection(imp);
    r
}

/// The selected, visible cells.
fn selected(imp: &Import, order: &[usize]) -> Vec<usize> {
    order.iter().copied().filter(|&ci| imp.cells[ci].sel).collect()
}

/// How many of the shown photos that can be imported are checked: (checked, shown).
fn mark_counts(imp: &Import) -> (usize, usize) {
    let shown: Vec<usize> = imp.visible_order().into_iter().filter(|&ci| imp.selectable(ci)).collect();
    (shown.iter().filter(|&&ci| imp.cells[ci].on).count(), shown.len())
}

/// The three-state box of the import check (empty / partly / all), the same drawing in the cells' day heads and in the
/// switch above the grid.
fn paint_check(p: &egui::Painter, check: egui::Rect, hot: bool, on: usize, of: usize) {
    p.rect_stroke(check, 0.0, egui::Stroke::new(1.0, crate::lr::gray(if hot { 0xe0 } else { 0xb0 })), egui::StrokeKind::Inside);
    if of > 0 && on == of {
        p.rect_filled(check.shrink(3.5), 0.0, crate::lr::gray(0xe8));
    } else if on > 0 {
        p.rect_filled(egui::Rect::from_center_size(check.center(), egui::vec2(7.0, 2.0)), 0.0, crate::lr::gray(0xe8));
    }
}

/// Width of [`all_toggle`].
pub(super) fn all_toggle_width(ui: &egui::Ui, imp: &Import) -> f32 {
    let (on, of) = mark_counts(imp);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let label = ui.painter().layout_no_wrap(crate::tr("Alle").to_string(), font.clone(), lr::TEXT()).size().x;
    let count = ui.painter().layout_no_wrap(crate::trf!("{a} von {b}", a = dialog::number(on), b = dialog::number(of)), font, lr::TEXT_DIM()).size().x;
    10.0 + 15.0 + 6.0 + label + 8.0 + count + 10.0
}

/// The one switch for the import checks of all shown photos (secondary button, box as in the cells, "Alle" and how many
/// are checked): not all checked → all on, else all off. The selection is not touched.
pub(super) fn all_toggle(ui: &mut egui::Ui, imp: &mut Import) -> egui::Response {
    let (on, of) = mark_counts(imp);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let w = all_toggle_width(ui, imp);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 24.0), egui::Sense::click());
    let (fill, frame) = if resp.is_pointer_button_down_on() {
        (lr::gray(0x44), lr::gray(0x9a))
    } else if resp.hovered() {
        (lr::gray(0x3a), lr::gray(0x8a))
    } else {
        (lr::gray(0x26), lr::gray(0x5a))
    };
    let p = ui.painter();
    p.rect_filled(rect, 0.0, fill);
    p.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    let check = egui::Rect::from_min_size(rect.left_center() + egui::vec2(10.0, -7.5), egui::vec2(15.0, 15.0));
    paint_check(p, check, resp.hovered(), on, of);
    let label = p.layout_no_wrap(crate::tr("Alle").to_string(), font.clone(), lr::TEXT());
    let x = check.right() + 6.0;
    let label_w = label.size().x;
    p.galley(egui::pos2(x, rect.center().y - label.size().y / 2.0), label, lr::TEXT());
    let count = p.layout_no_wrap(crate::trf!("{a} von {b}", a = dialog::number(on), b = dialog::number(of)), font, lr::TEXT_DIM());
    p.galley(egui::pos2(x + label_w + 8.0, rect.center().y - count.size().y / 2.0), count, lr::TEXT_DIM());
    lr::hover_tip(ui, &resp, "Alle zum Import markieren");
    if resp.clicked() && of > 0 {
        check_all(imp, on < of);
    }
    resp
}

/// Test spur `GRAINEO_IMPORT_TRACE=1`: `import-sel focus=<pos> anchor=<pos> selected=<n>/<m>`, positions in the shown order.
fn trace_selection(imp: &Import) {
    if engine::env::var_os("GRAINEO_IMPORT_TRACE").is_none() {
        return;
    }
    let order = imp.visible_order();
    let pos = |c: Option<usize>| c.and_then(|c| order.iter().position(|&o| o == c)).map_or("-".to_string(), |p| p.to_string());
    let n = order.iter().filter(|&&ci| imp.cells[ci].sel).count();
    eprintln!("import-sel focus={} anchor={} selected={}/{}", pos(imp.cursor.focus), pos(imp.cursor.anchor), n, order.len());
}

/// Test spur `GRAINEO_IMPORT_TRACE=1`: `import-mark on=<n>/<m>` (import checks of the shown photos that can be imported).
fn trace_marks(imp: &Import) {
    if engine::env::var_os("GRAINEO_IMPORT_TRACE").is_none() {
        return;
    }
    let order = imp.visible_order();
    let n = order.iter().filter(|&&ci| imp.cells[ci].on && imp.selectable(ci)).count();
    eprintln!("import-mark on={}/{}", n, order.iter().filter(|&&ci| imp.selectable(ci)).count());
}

/// ⌘A / "Alle": every shown cell that can be checked.
pub(super) fn select_all(imp: &mut Import) {
    let order = imp.visible_order();
    step(imp, |c, m| c.select_all(&order, m));
}

/// ⌘D / ⇧⌘A / "Keine": every shown cell unchecked.
pub(super) fn select_none(imp: &mut Import) {
    let order = imp.visible_order();
    step(imp, |c, m| c.clear(&order, m));
}

/// The rubber band being drawn: where it started in content coordinates, the checks at the start and how it combines.
pub(super) struct Band {
    origin: egui::Vec2,
    before: Vec<bool>,
    mode: crate::library_select::BandMode,
    moved: bool,
}

/// Rubber band on the grid: the press starts it (on the free space and on cells alike: the cells only click), the
/// touched cells are checked as the mode says (⇧ adds, ⌘ flips, else replaces), near the edge the view follows.
fn band(ui: &egui::Ui, imp: &mut Import, l: &Layout, bg: &egui::Response, content: egui::Pos2, cell_w: f32, cell_h: f32) {
    use crate::library_select as ls;
    if bg.drag_started() {
        if let Some(press) = ui.input(|i| i.pointer.press_origin()) {
            let m = ui.input(|i| i.modifiers);
            imp.band = Some(Band { origin: press - content, before: imp.cells.iter().map(|c| c.sel).collect(), mode: ls::band_mode(m.shift, m.command), moved: false });
        }
    }
    let Some(mut b) = imp.band.take() else { return };
    let pointer = ui.input(|i| i.pointer.latest_pos());
    if (!bg.dragged() && !bg.drag_stopped()) || !ui.input(|i| i.pointer.primary_down()) {
        return;
    }
    let Some(p) = pointer else {
        imp.band = Some(b);
        return;
    };
    let start = content + b.origin;
    b.moved |= (p - start).length() >= ls::BAND_THRESHOLD;
    if b.moved {
        let rect = egui::Rect::from_two_pos(start, p);
        let hits = grid_selection::touched(&l.geo, cell_w, cell_h, rect.translate(-content.to_vec2()));
        grid_selection::band_apply(&l.order, &hits, &b.before, b.mode, &mut ImpMarks(imp));
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, crate::lr::overlay(0x1c));
        painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, crate::lr::gray(0xb4)), egui::StrokeKind::Inside);
        let view = ui.clip_rect();
        let speed = ls::autoscroll_speed(p.y, view.top(), view.bottom());
        if speed != 0.0 {
            ui.scroll_with_delta(egui::vec2(0.0, -speed * ui.input(|i| i.stable_dt)));
        }
        ui.ctx().request_repaint();
        trace_selection(imp);
    }
    if !bg.drag_stopped() {
        imp.band = Some(b);
    }
}

/// An arrow key (or Home/End) as a direction.
fn nav_of(key: egui::Key) -> Option<Nav> {
    Some(match key {
        egui::Key::ArrowLeft => Nav::Left,
        egui::Key::ArrowRight => Nav::Right,
        egui::Key::ArrowUp => Nav::Up,
        egui::Key::ArrowDown => Nav::Down,
        egui::Key::Home => Nav::Home,
        egui::Key::End => Nav::End,
        _ => return None,
    })
}

/// The import checks of the selected photos (nothing selected: of the focused, else of the hovered one): `on` = the
/// value, `None` = all on unless all are on already.
fn toggle_marks(imp: &mut Import, order: &[usize], on: Option<bool>) {
    let mut cells = selected(imp, order);
    if cells.is_empty() {
        cells.extend(imp.cursor.focus.or(imp.hovered));
    }
    cells.retain(|&ci| imp.selectable(ci));
    if cells.is_empty() {
        return;
    }
    let value = on.unwrap_or_else(|| !cells.iter().all(|&ci| imp.cells[ci].on));
    for ci in cells {
        imp.cells[ci].on = value;
    }
    trace_marks(imp);
}

/// The keys of the grid: arrows move the selection (⇧ extends the range), Space flips the import check of the selected
/// photos, E opens the focused one large, P / X check / uncheck the selected ones for the import, ⌘A selects all, ⌘D
/// and ⇧⌘A nothing. Only while nothing else wants the keyboard: no text field, no
/// menu, no sheet over the window, the window on top. Returns the cell to open large.
fn keys(ui: &egui::Ui, imp: &mut Import, l: &Layout) -> Option<usize> {
    let ctx = ui.ctx();
    // a command of the system menu waits for exactly the same conditions as a key
    let from_menu = imp.menu_select.take();
    let free = !ctx.egui_wants_keyboard_input()
        && !egui::Popup::is_any_open(ctx)
        && ctx.memory(|m| m.top_modal_layer()) == Some(ui.layer_id())
        && imp.subfolder_editor.is_none()
        && imp.names.editor.is_none()
        && !imp.cameras_sheet
        && imp.order.is_none();
    if !free {
        return None;
    }
    match from_menu {
        Some(true) => step(imp, |c, m| c.select_all(&l.order, m)),
        Some(false) => step(imp, |c, m| c.clear(&l.order, m)),
        None => {}
    }
    let events = ctx.input(|i| i.events.clone());
    let mut open = None;
    for e in &events {
        let egui::Event::Key { key, physical_key, pressed: true, repeat, modifiers } = e else { continue };
        let is = |k: egui::Key| *key == k || *physical_key == Some(k);
        let plain = !modifiers.command && !modifiers.alt;
        if let (Some(nav), true) = (nav_of(*key), plain) {
            step(imp, |c, m| c.key(&l.order, &l.geo, m, nav, modifiers.shift));
            imp.follow_focus = true;
            ctx.request_repaint();
        } else if *repeat {
            continue;
        } else if is(egui::Key::Space) && plain && !modifiers.shift {
            // the import check of all selected photos (not all checked: all on, else all off); nothing selected: the focus
            toggle_marks(imp, &l.order, None);
            imp.follow_focus = true;
        } else if is(egui::Key::E) && plain && !modifiers.shift {
            open = imp.cursor.focus;
        } else if is(egui::Key::A) && modifiers.command && !modifiers.alt {
            if modifiers.shift {
                step(imp, |c, m| c.clear(&l.order, m));
            } else {
                step(imp, |c, m| c.select_all(&l.order, m));
            }
        } else if is(egui::Key::D) && modifiers.command && !modifiers.shift && !modifiers.alt {
            step(imp, |c, m| c.clear(&l.order, m));
        } else if (is(egui::Key::P) || is(egui::Key::X)) && plain && !modifiers.shift {
            toggle_marks(imp, &l.order, Some(is(egui::Key::P)));
        }
    }
    open
}

/// Test spur `GRAINEO_IMPORT_TRACE=1`: the time `show` takes per frame, as `import-grid frames=<n> avg_ms=<x> max_ms=<y>`
/// about once a second (only frames that draw the grid count).
struct FrameTimer(sysdirs::clock::Instant);

impl Drop for FrameTimer {
    fn drop(&mut self) {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        static SUM: std::sync::Mutex<(u32, f64, f64, Option<sysdirs::clock::Instant>)> = std::sync::Mutex::new((0, 0.0, 0.0, None));
        if !*ON.get_or_init(|| engine::env::var_os("GRAINEO_IMPORT_TRACE").is_some()) {
            return;
        }
        let ms = self.0.elapsed().as_secs_f64() * 1000.0;
        let mut g = SUM.lock().unwrap_or_else(|e| e.into_inner());
        let since = *g.3.get_or_insert_with(sysdirs::clock::Instant::now);
        g.0 += 1;
        g.1 += ms;
        g.2 = g.2.max(ms);
        if since.elapsed().as_secs_f64() >= 1.0 {
            eprintln!("import-grid frames={} avg_ms={:.2} max_ms={:.2}", g.0, g.1 / g.0 as f64, g.2);
            *g = (0, 0.0, 0.0, Some(sysdirs::clock::Instant::now()));
        }
    }
}

/// Around the grid.
const MARGIN: i8 = 4;

/// Width for the cells and headings in a grid `width` wide: without its margins and the band of the scroll bar, which
/// stays free also while nothing scrolls, so the cells never shift.
fn room(width: f32) -> f32 {
    width - 2.0 * MARGIN as f32 - lr::SCROLL_BAND
}

fn columns(room: f32, cell_w: f32) -> usize {
    (room / cell_w).floor().max(1.0) as usize
}

/// The grid in `height` points (the bar above it with "Neue · Alle", the filter and the size is the window's).
pub(super) fn show(ui: &mut egui::Ui, imp: &mut Import, height: f32) {
    let _timer = FrameTimer(sysdirs::clock::Instant::now());
    let width = ui.available_width();
    if imp.cand.is_empty() {
        imp.menu_select = None;
        egui::Frame::new().fill(lr::PANEL_DARK()).show(ui, |ui| {
            ui.set_min_size(egui::vec2(width, height));
            ui.centered_and_justified(|ui| {
                let camera = camera::chosen_state(imp).filter(|_| imp.cand.is_empty());
                let t: String = if let Some(e) = &imp.source_error {
                    crate::menu::i18n::tr_msg(e).into_owned()
                } else if let Some(st) = camera.as_ref().filter(|s| !matches!(s, library::import_source::CamState::Ready(_))) {
                    camera::state_hint(st)
                } else if camera == Some(library::import_source::CamState::Ready(0)) && !imp.scanning {
                    camera::state_hint(&library::import_source::CamState::Ready(0))
                } else if imp.scanning {
                    crate::tr("liest die Fotos …").to_string()
                } else if imp.source.is_some() {
                    crate::tr("In dieser Quelle sind keine Fotos gefunden worden.").to_string()
                } else {
                    if camera::enabled() { crate::tr("Karte einlegen, Kamera anschließen oder einen Ordner wählen.") } else { crate::tr("Karte einlegen oder einen Ordner wählen.") }.to_string()
                };
                ui.label(egui::RichText::new(t).color(lr::TEXT_DIM()));
            });
        });
        return;
    }
    let cell_w = imp.cell_w;
    let cell_h = (cell_w * 0.9).round();
    let room = room(width);
    let columns = columns(room, cell_w);
    let l = layout(imp, columns);
    let many = l.order.iter().filter(|&&ci| imp.cells[ci].sel).take(2).count() > 1;
    let mut click: Option<(usize, bool, bool)> = None;
    let mut check_click: Option<usize> = None;
    let mut open_big: Option<usize> = None;
    let mut day_toggle: Option<usize> = None;
    let mut hovered = None;
    let mut wanted: Vec<(PathBuf, String)> = Vec::new();
    let follow = std::mem::take(&mut imp.follow_focus);
    egui::Frame::new().fill(lr::PANEL_DARK()).inner_margin(egui::Margin::same(MARGIN)).show(ui, |ui| {
        ui.set_min_size(egui::vec2(width - 8.0, height - 8.0));
        egui::ScrollArea::vertical().id_salt("import-raster").auto_shrink([false, false]).max_height(height - 8.0).show_viewport(ui, |ui, viewport| {
            ui.set_height(l.total);
            let origin = ui.min_rect().min;
            // below the cells: the rubber band starts anywhere (the cells only click)
            let bg = ui.interact(egui::Rect::from_min_size(origin, egui::vec2(room, l.total)), ui.scope_id().with("imp-band"), egui::Sense::drag());
            band(ui, imp, &l, &bg, origin, cell_w, cell_h);
            // the focus moved by key: bring its row into view, below the day's heading that stays at the top
            if let (true, Some(pos)) = (follow, imp.cursor.focus_pos(&l.order)) {
                let r = l.geo.partition_point(|r| r.first + r.count <= pos).min(l.geo.len().saturating_sub(1));
                if let Some(row) = l.geo.get(r) {
                    let col = pos - row.first;
                    let rect = egui::Rect::from_min_size(origin + egui::vec2(col as f32 * cell_w, row.top), egui::vec2(cell_w, cell_h)).expand2(egui::vec2(0.0, 4.0));
                    let rect = rect.with_min_y(rect.top() - HEAD_H);
                    ui.scroll_to_rect(rect, None);
                }
            }
            let mods = ui.input(|i| i.modifiers);
            let stuck = crate::grid_sticky::pick(l.heads.len(), |i| l.heads[i].0, HEAD_H, viewport.min.y).map(|s| (l.heads[s.index].1, s.shift));
            for row in l.rows.iter().filter(|r| r.y + r.h >= viewport.min.y && r.y <= viewport.max.y) {
                match row.kind {
                    // drawn at the top of the view below
                    RowKind::Head(d) if stuck.is_some_and(|s| s.0 == d) => {}
                    RowKind::Head(d) => {
                        let rect = egui::Rect::from_min_size(origin + egui::vec2(0.0, row.y), egui::vec2(room, HEAD_H));
                        if day_head(ui, imp, d, &l, rect) {
                            day_toggle = Some(d);
                        }
                    }
                    RowKind::Cells(d, from, to) => {
                        for (n, &ci) in l.per_day[d][from..to].iter().enumerate() {
                            let rect = egui::Rect::from_min_size(origin + egui::vec2(n as f32 * cell_w, row.y), egui::vec2(cell_w, cell_h));
                            let resp = ui.interact(rect, ui.scope_id().with(("imp-zelle", ci)), egui::Sense::click());
                            wanted.push(paint_cell(ui, imp, ci, rect, resp.hovered(), many));
                            // the box on the photo: the import check, apart from the selection
                            let boxed = imp.selectable(ci).then(|| ui.interact(check_rect(rect).expand(3.0), ui.scope_id().with(("imp-haken", ci)), egui::Sense::click()));
                            if boxed.as_ref().is_some_and(|b| b.clicked()) {
                                check_click = Some(ci);
                                continue;
                            }
                            if resp.hovered() {
                                hovered = Some(ci);
                            }
                            if resp.double_clicked() {
                                open_big = Some(ci);
                            } else if resp.clicked() {
                                click = Some((l.pos_of[&ci], mods.command, mods.shift));
                            }
                        }
                    }
                }
            }
            if let Some((d, shift)) = stuck {
                if let Some(rect) = crate::grid_sticky::ground(ui, "import-raster", origin.y + viewport.min.y, HEAD_H, room, shift, lr::PANEL_DARK()) {
                    if day_head(ui, imp, d, &l, rect) {
                        day_toggle = Some(d);
                    }
                }
            }
        });
    });
    imp.hovered = hovered;
    if crate::import_bench::active() {
        crate::import_bench::window_grid(imp.cand.len(), wanted.len(), wanted.iter().filter(|(p, _)| imp.thumbs.tex.contains_key(p)).count());
    }
    // the helpers take the newest request first: requested from the bottom up, the top left cell comes first
    for (p, f) in wanted.iter().rev() {
        imp.thumbs.request(p, f);
    }
    if let Some(d) = day_toggle {
        let cells = &l.per_day[d];
        let all = cells.iter().filter(|&&ci| imp.selectable(ci)).all(|&ci| imp.cells[ci].on);
        for &ci in cells {
            if imp.selectable(ci) {
                imp.cells[ci].on = !all;
            }
        }
        trace_marks(imp);
    }
    if let Some((pos, cmd, shift)) = click {
        step(imp, |c, m| c.click(&l.order, m, pos, cmd, shift));
    }
    if let Some(ci) = check_click {
        // a photo of a selection of several: the check goes to all of them, to the opposite of this one's state
        let value = !imp.cells[ci].on;
        let many = selected(imp, &l.order);
        let cells = if imp.cells[ci].sel && many.len() > 1 { many } else { vec![ci] };
        for cj in cells {
            if imp.selectable(cj) {
                imp.cells[cj].on = value;
            }
        }
        trace_marks(imp);
    }
    if let Some(ci) = keys(ui, imp, &l) {
        open_big = Some(ci);
    }
    if let Some(ci) = open_big {
        imp.big = Some(ci);
    }
}

/// Head row of a day: own check (all / none / partly), weekday and date, number and size. Returns: check clicked.
fn day_head(ui: &mut egui::Ui, imp: &Import, d: usize, l: &Layout, rect: egui::Rect) -> bool {
    let cells = &l.per_day[d];
    let resp = ui.interact(rect, ui.scope_id().with(("imp-tag", d)), egui::Sense::click());
    let p = ui.painter();
    let selectable = &l.selectable[d];
    let on = selectable.iter().filter(|&&ci| imp.cells[ci].on).count();
    let check = egui::Rect::from_min_size(rect.left_center() + egui::vec2(4.0, -7.5), egui::vec2(15.0, 15.0));
    paint_check(p, check, resp.hovered(), on, selectable.len());
    let t = format!("{} · {} · {}", day_label(&imp.days[d].tag).to_uppercase(), dialog::count(cells.len(), crate::tr("Foto"), crate::tr("Fotos")), dialog::size(l.bytes[d]));
    p.text(check.right_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, t, lr::semibold(11.5), lr::TEXT());
    p.hline(rect.x_range(), rect.bottom() - 1.0, egui::Stroke::new(1.0, crate::lr::gray(0x26)));
    lr::hover_tip(ui, &resp, "Alle Fotos dieses Tages an- oder abwählen");
    resp.clicked() && !selectable.is_empty()
}

/// One cell: thumbnail, check, kind ("CR3+JPG"), name, marks (in the library, probably there, identical).
/// The box of the import check on a cell.
fn check_rect(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(rect.shrink(3.0).min + egui::vec2(6.0, 6.0), egui::vec2(15.0, 15.0))
}

fn paint_cell(ui: &mut egui::Ui, imp: &mut Import, ci: usize, rect: egui::Rect, hovered: bool, many: bool) -> (PathBuf, String) {
    let focused = imp.cursor.focus == Some(ci);
    let selected = imp.cells[ci].sel;
    let c = &imp.cells[ci];
    let first = picture_of(imp, c);
    let (path, format) = (imp.cand[first].path.clone(), imp.cand[first].format.clone());
    let duplicate = imp.cell_duplicate(c);
    let probable = imp.cell_probable(c);
    let identical = imp.cell_identical(c);
    let selectable = imp.selectable(ci);
    // a photo already there whose JPEG half is missing can still be checked (only that half is imported)
    let partly = duplicate && selectable;
    let c = &imp.cells[ci];
    let on = c.on && selectable;
    let kind = cell_kind(imp, c);
    let name = cell_name(imp, c);
    let p = ui.painter();
    let inner = rect.shrink(3.0);
    // exactly the look of the library's grid: selected photos lifted, the one the arrow keys go on from (focus) with
    // the ring (`cell_look`); the import check is the box on the photo, a different mark
    let look = cell_look(card_style(), None, focused, selected, many, hovered);
    p.rect_filled(inner, look.radius, look.fill.unwrap_or_else(|| crate::lr::gray(0x1a)));
    if let Some(stroke) = look.stroke {
        p.rect_stroke(inner, look.radius, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    }
    let image = egui::Rect::from_min_size(inner.min + egui::vec2(4.0, 4.0), egui::vec2(inner.width() - 8.0, inner.height() - 26.0));
    match imp.thumbs.tex.get(&path) {
        Some(t) => {
            let sz = t.size_vec2();
            let f = (image.width() / sz.x).min(image.height() / sz.y);
            let tint = if duplicate || !on { Color32::from_gray(120) } else { Color32::WHITE };
            p.image(t.id(), egui::Rect::from_center_size(image.center(), sz * f), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
        }
        None => {
            p.text(image.center(), egui::Align2::CENTER_CENTER, &format, egui::FontId::proportional(10.5), crate::lr::gray(0x82));
        }
    }
    // check (light, not gold: gold is the main button only)
    if selectable {
        let check = check_rect(rect);
        p.rect_filled(check, 0.0, Color32::from_black_alpha(150));
        p.rect_stroke(check, 0.0, egui::Stroke::new(1.0, Color32::from_gray(0xb0)), egui::StrokeKind::Inside);
        if on {
            p.rect_filled(check.shrink(3.5), 0.0, Color32::from_gray(0xe8));
        }
    }
    // marks top right, on a fixed dark plaque on the photo: fixed light tones in every theme
    let mark = if partly {
        Some((crate::tr("RAW in der Bibliothek"), Color32::from_rgb(0x8f, 0xc0, 0x8a)))
    } else if duplicate {
        Some((crate::tr("in der Bibliothek"), Color32::from_rgb(0x8f, 0xc0, 0x8a)))
    } else if probable {
        Some((crate::tr("vermutlich da"), Color32::from_rgb(0xe0, 0xb0, 0x40)))
    } else if identical {
        Some((crate::tr("≡ identisch"), Color32::from_rgb(0xa0, 0xb4, 0xd0)))
    } else {
        None
    };
    if let Some((t, col)) = mark {
        let g = p.layout_no_wrap(t.to_string(), egui::FontId::proportional(10.0), col);
        let r = egui::Rect::from_min_size(inner.right_top() + egui::vec2(-g.size().x - 8.0, 5.0), g.size() + egui::vec2(4.0, 2.0));
        p.rect_filled(r, 0.0, Color32::from_black_alpha(170));
        p.galley(r.min + egui::vec2(2.0, 1.0), g, col);
    }
    // name and kind
    let color = if duplicate { lr::TEXT_DIM() } else { lr::TEXT() };
    let clip = p.with_clip_rect(egui::Rect::from_min_max(egui::pos2(inner.left() + 4.0, inner.bottom() - 20.0), egui::pos2(inner.right() - 4.0, inner.bottom())));
    let k = clip.layout_no_wrap(kind, egui::FontId::proportional(10.0), lr::TEXT_DIM());
    let kw = k.size().x;
    clip.galley(egui::pos2(inner.right() - 5.0 - kw, inner.bottom() - 17.0), k, lr::TEXT_DIM());
    let n = clip.layout_no_wrap(name, egui::FontId::proportional(10.5), color);
    let clip_name = p.with_clip_rect(egui::Rect::from_min_max(egui::pos2(inner.left() + 4.0, inner.bottom() - 20.0), egui::pos2(inner.right() - 10.0 - kw, inner.bottom())));
    clip_name.galley(egui::pos2(inner.left() + 5.0, inner.bottom() - 18.0), n, color);
    (path, format)
}

/// Large view of one photo (replaces the grid; the side columns stay): the embedded preview at about 1 600 px,
/// paging with ← →, check with P/X or the box in the head, space bar back to the grid.
pub(super) fn big_view(ui: &mut egui::Ui, imp: &mut Import) {
    let Some(ci) = imp.big else { return };
    let order = imp.visible_order();
    let pos = order.iter().position(|&c| c == ci).unwrap_or(0);
    let ctx = ui.ctx().clone();
    let mut go: Option<usize> = None;
    let mut back = false;
    // head: back, previous, name and kind, capture time, check, next
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), BAR_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let r = ui.button("‹");
        lr::hover_tip(ui, &r, &lr::with_shortcut("Voriges Foto", "arrows"));
        if r.clicked() && pos > 0 {
            go = Some(pos - 1);
        }
        let c = &imp.cells[ci];
        let k = &imp.cand[c.members[0]];
        let when = k.capture.as_deref().map(|a| format!(" · {} {}", day_label(&k.tag), a.get(11..19).unwrap_or(""))).unwrap_or_default();
        let size: u64 = c.members.iter().filter(|&&i| imp.member_on(c, i)).map(|&i| imp.cand[i].size).sum();
        ui.label(egui::RichText::new(format!("{} · {}{} · {}", cell_name(imp, c), cell_kind(imp, c), when, dialog::size(size))).color(lr::TEXT()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = ui.button("›");
            lr::hover_tip(ui, &r, &lr::with_shortcut("Nächstes Foto", "arrows"));
            if r.clicked() && pos + 1 < order.len() {
                go = Some(pos + 1);
            }
            let r = crate::lr::secondary_button(ui, None, "Raster");
            lr::hover_tip(ui, &r, &lr::with_shortcut("Zurück zum Raster", "single_photo_space"));
            if r.clicked() {
                back = true;
            }
            if imp.selectable(ci) {
                let mut on = imp.cells[ci].on;
                let r = crate::lr::checkbox(ui, &mut on, crate::tr("importieren"));
                lr::hover_tip(ui, &r, &format!("{} · {}", lr::with_shortcut("Anwählen", "pick"), lr::with_shortcut("Abwählen", "reject")));
                imp.cells[ci].on = on;
            }
        });
    });
    // the photo, fitted; the neighbours are loaded ahead
    let c = &imp.cells[ci];
    let first = picture_of(imp, c);
    let mut wanted = vec![(imp.cand[first].path.clone(), imp.cand[first].format.clone())];
    for n in [pos + 1, pos.wrapping_sub(1)] {
        if let Some(&cj) = order.get(n) {
            let cell = &imp.cells[cj];
            let f = picture_of(imp, cell);
            wanted.push((imp.cand[f].path.clone(), imp.cand[f].format.clone()));
        }
    }
    imp.thumbs.request_big(&wanted);
    let (rect, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, lr::IMAGE_BG());
    let path = &wanted[0].0;
    let tex = imp.thumbs.big.get(path).or_else(|| imp.thumbs.tex.get(path));
    match tex {
        Some(t) => {
            let sz = t.size_vec2();
            let f = ((rect.width() - 16.0) / sz.x).min((rect.height() - 16.0) / sz.y);
            p.image(t.id(), egui::Rect::from_center_size(rect.center(), sz * f), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, crate::tr("lädt …"), egui::FontId::proportional(12.0), lr::TEXT_DIM());
        }
    }
    if !imp.thumbs.big.contains_key(path) {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    // keys
    if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) && pos + 1 < order.len() {
        go = Some(pos + 1);
    }
    if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) && pos > 0 {
        go = Some(pos - 1);
    }
    if crate::shortcuts::pressed(&ctx, "single_photo_space") {
        back = true;
    }
    if imp.selectable(ci) {
        if crate::shortcuts::pressed(&ctx, "pick") {
            imp.cells[ci].on = true;
        }
        if crate::shortcuts::pressed(&ctx, "reject") {
            imp.cells[ci].on = false;
        }
    }
    if back {
        imp.big = None;
        imp.follow_focus = true;
    } else if let Some(n) = go {
        imp.big = order.get(n).copied();
    }
    // the focus follows the large view (back in the grid the arrow keys go on from there)
    if let Some(ci) = imp.big.or(Some(ci)) {
        if imp.cursor.focus != Some(ci) {
            imp.cursor.focus = Some(ci);
            imp.cursor.anchor = Some(ci);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last column ends before the scroll bar's band (it ran up to 5 pt into it).
    #[test]
    fn the_last_column_is_whole() {
        for width in 230..2000 {
            for cell in [96.0f32, 128.0, 131.5, 170.0, 220.0] {
                let n = columns(room(width as f32), cell);
                assert!(n >= 1 && (n as f32 * cell <= width as f32 - 8.0 - lr::SCROLL_BAND || n == 1), "{n} cells of {cell} in {width}");
            }
        }
    }

    #[test]
    fn weekday_of_dates() {
        assert_eq!(weekday("2026-05-02"), Some(5)); // Saturday
        assert_eq!(weekday("2026-11-12"), Some(3)); // Thursday
        assert_eq!(weekday("2024-02-29"), Some(3));
        assert_eq!(weekday("x"), None);
    }
}
