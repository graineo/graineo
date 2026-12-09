//! Windows, Linux and the web build: the in-window menu as a flyout behind a ☰ button in the top bar instead of a
//! menu bar strip (macOS keeps the system menu bar; there the flyout is only a test aid, [`super::flyout_enabled`]).
//! The main menus stand in a vertical list; the entries of the highlighted one fold out to the right of it
//! (submenus further right). Same tree, labels, shortcuts, check marks and commands as the bar
//! ([`super::IN_WINDOW_MENU`], [`super::label`], [`super::checked`]): there is only one menu description.
//!
//! Opening by keyboard (PC convention): Alt pressed and released on its own, or F10 (not on the Mac, where Alt is
//! the Option key that types characters; F10 only in the Mac test aid). Keys while open: ↑/↓ move in the deepest column, → opens a submenu, ← goes back, ↩/Space activates,
//! Esc closes. A click outside the columns closes it.

use super::{checked, label, Cmd, Entry, IN_WINDOW_MENU};
use super::i18n;
use crate::lr;
use eframe::egui;

const ROW_H: f32 = 24.0;
const SEP_H: f32 = 9.0;
const PAD: f32 = 5.0;
const MAIN_W: f32 = 168.0;
const SUB_W: f32 = 280.0;

/// Open state: `path[l]` is the highlighted row of column `l` (column 0 = main menus).
#[derive(Clone, Default)]
struct State {
    open: bool,
    path: Vec<usize>,
    /// navigation keys taken from this frame's input before anything else saw them ([`take_keys`])
    keys: Vec<egui::Key>,
    /// commands chosen in the flyout, handed out by [`take_clicked`]
    clicked: Vec<Cmd>,
    /// Alt is held on its own since it went down (no other key, no click): its release toggles the menu
    alt_armed: bool,
    alt_down: bool,
    test_opened: bool,
}

fn id() -> egui::Id {
    egui::Id::new("menu-flyout")
}

fn load(ctx: &egui::Context) -> State {
    ctx.data(|d| d.get_temp::<State>(id())).unwrap_or_default()
}

fn store(ctx: &egui::Context, s: State) {
    ctx.data_mut(|d| d.insert_temp(id(), s));
}

/// Called at the start of every frame, before any other key handler: Alt alone / F10 toggle the menu, and while it
/// is open the navigation keys are taken out of the input, so that the arrows do not also move through the photos
/// and Esc does not also leave a view.
pub(super) fn take_keys(ctx: &egui::Context) {
    let mut s = load(ctx);
    let toggle = ctx.input_mut(|i| {
        let mut toggle = i.consume_key(egui::Modifiers::NONE, egui::Key::F10);
        if !cfg!(target_os = "macos") {
            let m = i.modifiers;
            let alone = m.alt && !m.ctrl && !m.shift && !m.command && !m.mac_cmd;
            let other = i.pointer.any_pressed() || i.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
            if alone && !s.alt_down {
                s.alt_armed = !other;
            } else if m.alt && (other || !alone) {
                s.alt_armed = false;
            } else if !m.alt && s.alt_down && s.alt_armed {
                toggle = true;
                s.alt_armed = false;
            }
            s.alt_down = m.alt;
        }
        toggle
    });
    // test aid (with GRAINEO_DATA_DIR): GRAINEO_MENU_FLYOUT_OPEN="4,17" opens the menu once at this path of rows
    if !s.test_opened {
        s.test_opened = true;
        if let (Some(_), Ok(p)) = (crate::env::var_os("GRAINEO_DATA_DIR"), crate::env::var("GRAINEO_MENU_FLYOUT_OPEN")) {
            s.open = true;
            s.path = p.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        }
    }
    if toggle && !ctx.egui_wants_keyboard_input() {
        s.open = !s.open;
        s.path = vec![0];
        s.keys.clear();
        ctx.request_repaint();
    }
    if s.open {
        use egui::Key::*;
        for k in [ArrowUp, ArrowDown, ArrowLeft, ArrowRight, Enter, Space, Escape] {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k)) {
                s.keys.push(k);
            }
        }
    }
    store(ctx, s);
}

/// The commands chosen in the flyout since the last call.
pub(super) fn take_clicked(ctx: &egui::Context) -> Vec<Cmd> {
    let mut s = load(ctx);
    if s.clicked.is_empty() {
        return Vec::new();
    }
    let out = std::mem::take(&mut s.clicked);
    store(ctx, s);
    out
}

/// One column: the entries of a menu level (column 0: the main menus as submenus).
enum Row<'a> {
    Entry(&'a Entry),
    Main(usize),
}

fn column_rows(level: usize, path: &[usize]) -> Vec<Row<'static>> {
    if level == 0 {
        return (0..IN_WINDOW_MENU.len()).map(Row::Main).collect();
    }
    let mut entries: &'static [Entry] = IN_WINDOW_MENU[path[0]].1;
    for &i in &path[1..level] {
        match &entries[i] {
            Entry::Sub(_, sub) => entries = sub,
            _ => return Vec::new(),
        }
    }
    entries.iter().filter(|e| visible(e)).map(Row::Entry).collect()
}

fn visible(e: &Entry) -> bool {
    !matches!(e, Entry::Action(Cmd::Support) if !crate::support::enabled())
}

fn selectable(r: &Row) -> bool {
    !matches!(r, Row::Entry(Entry::Separator))
}

fn has_sub(r: &Row) -> bool {
    matches!(r, Row::Main(_) | Row::Entry(Entry::Sub(..)))
}

fn row_h(r: &Row) -> f32 {
    if selectable(r) {
        ROW_H
    } else {
        SEP_H
    }
}

/// Next selectable row from `from` in direction `dir` (wraps around).
fn step(rows: &[Row], from: usize, dir: isize) -> usize {
    let n = rows.len() as isize;
    let mut i = from as isize;
    for _ in 0..n {
        i = (i + dir).rem_euclid(n);
        if selectable(&rows[i as usize]) {
            return i as usize;
        }
    }
    from
}

fn first(rows: &[Row]) -> usize {
    rows.iter().position(selectable).unwrap_or(0)
}

/// The ☰ button (left of the logo in the top bar, fixed size: the bar never jumps) and, while open, the flyout columns.
pub(super) fn menu_button(ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut s = load(&ctx);
    let r = lr::ghost_icon_button(ui, lr::Icon::List, lr::HEADER_ICON_BUTTON, 20.0, s.open, true);
    if !s.open {
        lr::hover_tip(ui, &r, crate::tr("Menü"));
    }
    if r.clicked() {
        s.open = !s.open;
        s.path = vec![0];
        s.keys.clear();
    }
    if s.open {
        flyout(&ctx, r.rect, &mut s);
    }
    s.keys.clear();
    store(&ctx, s);
}

fn flyout(ctx: &egui::Context, button: egui::Rect, s: &mut State) {
    if s.path.is_empty() {
        s.path.push(0);
    }
    // keyboard first (it may change the columns shown this frame)
    let mut activate = None::<usize>;
    for k in std::mem::take(&mut s.keys) {
        let level = s.path.len() - 1;
        let rows = column_rows(level, &s.path);
        let cur = s.path[level];
        match k {
            egui::Key::Escape => {
                s.open = false;
                return;
            }
            egui::Key::ArrowDown => s.path[level] = step(&rows, cur, 1),
            egui::Key::ArrowUp => s.path[level] = step(&rows, cur, -1),
            egui::Key::ArrowRight | egui::Key::Enter | egui::Key::Space if rows.get(cur).is_some_and(has_sub) => {
                let mut deeper = s.path.clone();
                deeper.push(0);
                let sub = column_rows(level + 1, &deeper);
                s.path.push(first(&sub));
            }
            egui::Key::ArrowLeft if level > 0 => {
                s.path.pop();
            }
            egui::Key::Enter | egui::Key::Space => activate = Some(level),
            _ => {}
        }
    }
    let mut rects = Vec::new();
    let mut clicked = None::<(usize, usize)>;
    let mut at = egui::pos2(button.left(), button.bottom() + 4.0);
    let mut level = 0;
    // columns 0..=last with their highlighted row, then the submenu of the last highlighted row as a preview
    loop {
        let rows = column_rows(level, &s.path);
        if rows.is_empty() {
            s.path.truncate(level);
            break;
        }
        let highlight = s.path.get(level).copied();
        let sel_top = column(ctx, level, &rows, at, highlight, s, &mut rects, &mut clicked);
        let Some(h) = highlight else { break };
        if !rows.get(h).is_some_and(has_sub) || level + 1 > s.path.len() {
            break;
        }
        at = egui::pos2(rects[level].right() - 2.0, sel_top.unwrap_or(rects[level].top() + PAD) - PAD);
        level += 1;
    }
    if let Some((level, i)) = clicked {
        let rows = column_rows(level, &s.path);
        if rows.get(i).is_some_and(|r| !has_sub(r)) {
            activate = Some(level);
            s.path.truncate(level + 1);
            s.path[level] = i;
        }
    }
    if let Some(level) = activate {
        let rows = column_rows(level, &s.path);
        if let Some(Row::Entry(e)) = rows.get(s.path[level]) {
            activate_entry(ctx, e, &mut s.clicked);
            s.open = false;
            return;
        }
    }
    // a click outside the button and the columns closes the menu
    let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !button.contains(p) && !rects.iter().any(|r| r.contains(p))));
    if outside {
        s.open = false;
    }
}

/// One column at `at` (clamped to the window), the `highlight` row filled; returns the top of that row.
#[allow(clippy::too_many_arguments)]
fn column(ctx: &egui::Context, level: usize, rows: &[Row], at: egui::Pos2, highlight: Option<usize>, s: &mut State, rects: &mut Vec<egui::Rect>, clicked: &mut Option<(usize, usize)>) -> Option<f32> {
    let screen = ctx.content_rect();
    let w = if level == 0 { MAIN_W } else { SUB_W };
    let h: f32 = rows.iter().map(row_h).sum::<f32>() + 2.0 * PAD;
    let y = at.y.min(screen.bottom() - h - 4.0).max(screen.top() + 4.0);
    let x = at.x.min(screen.right() - w - 4.0).max(screen.left());
    let rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h));
    rects.push(rect);
    let mut sel_top = None;
    egui::Area::new(id().with(("col", level))).order(egui::Order::Tooltip).fixed_pos(rect.min).constrain(false).show(ctx, |ui| {
        egui::Frame::menu(ui.style()).inner_margin(egui::Margin::symmetric(0, PAD as i8)).outer_margin(0.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            ui.set_width(w);
            for (i, row) in rows.iter().enumerate() {
                let sense = if selectable(row) { egui::Sense::click() } else { egui::Sense::hover() };
                let (r, resp) = ui.allocate_exact_size(egui::vec2(w, row_h(row)), sense);
                if !selectable(row) {
                    ui.painter().hline(r.x_range().shrink(8.0), r.center().y, egui::Stroke::new(1.0, lr::RULE()));
                    continue;
                }
                // the pointer highlights a row when it moves over it (keys keep their row while it rests)
                let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                if resp.clicked() || (resp.hovered() && moved && highlight != Some(i)) {
                    s.path.truncate(level);
                    s.path.push(i);
                    ui.ctx().request_repaint();
                }
                if resp.clicked() {
                    *clicked = Some((level, i));
                }
                if highlight == Some(i) {
                    sel_top = Some(r.top());
                    ui.painter().rect_filled(r.shrink2(egui::vec2(4.0, 0.0)), lr::RADIUS_INNER, lr::HOVER_FILL());
                }
                paint_row(ui, r, row);
            }
        });
    });
    sel_top
}

fn paint_row(ui: &egui::Ui, r: egui::Rect, row: &Row) {
    let p = ui.painter();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let x0 = r.left() + 14.0;
    let (title, keys, check) = match row {
        Row::Main(i) => (i18n::text(IN_WINDOW_MENU[*i].0).to_string(), String::new(), None),
        Row::Entry(Entry::Action(cmd)) => {
            let (t, k) = label(*cmd);
            (t, k, None)
        }
        Row::Entry(Entry::Check(cmd)) => {
            let (t, k) = label(*cmd);
            (t, k, Some(checked(*cmd)))
        }
        Row::Entry(Entry::Sub(key, _)) => (i18n::text(*key).to_string(), String::new(), None),
        Row::Entry(Entry::Minimize) => (i18n::text(i18n::Text::NativeMinimize).to_string(), String::new(), None),
        Row::Entry(Entry::Maximize) => (i18n::text(i18n::Text::NativeZoom).to_string(), String::new(), None),
        Row::Entry(Entry::Separator) => return,
    };
    // the check mark stands in the left margin, so checked and plain entries keep one text edge
    let text_x = x0 + 4.0;
    if check == Some(true) {
        p.text(egui::pos2(r.left() + 6.0, r.center().y), egui::Align2::LEFT_CENTER, lr::Icon::Check.glyph(), lr::icon_font(13.0), lr::TEXT());
    }
    p.text(egui::pos2(text_x, r.center().y), egui::Align2::LEFT_CENTER, title, font.clone(), lr::TEXT());
    if has_sub(row) {
        p.text(egui::pos2(r.right() - 12.0, r.center().y), egui::Align2::RIGHT_CENTER, lr::Icon::CaretRight.glyph(), lr::icon_font(13.0), lr::TEXT_DIM());
    } else if !keys.is_empty() {
        p.text(egui::pos2(r.right() - 14.0, r.center().y), egui::Align2::RIGHT_CENTER, keys, font, lr::TEXT_DIM());
    }
}

fn activate_entry(ctx: &egui::Context, e: &Entry, clicked: &mut Vec<Cmd>) {
    match e {
        Entry::Action(cmd) | Entry::Check(cmd) => clicked.push(*cmd),
        Entry::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
        Entry::Maximize => {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        }
        Entry::Sub(..) | Entry::Separator => {}
    }
    ctx.request_repaint();
}
