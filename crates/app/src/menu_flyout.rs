//! Windows, Linux and the web build: the in-window menu as a flyout behind a ☰ button in the top bar instead of a
//! menu bar strip (macOS keeps the system menu bar; there the flyout is only a test aid, [`super::flyout_enabled`]).
//! The main menus stand in a vertical list; the entries of the highlighted one fold out to the right of it
//! (submenus further right). Same tree, labels, shortcuts, check marks and commands as the bar
//! ([`super::IN_WINDOW_MENU`], [`super::label`], [`super::checked`]): there is only one menu description.
//!
//! Opening by keyboard (PC convention): Alt pressed and released on its own, or F10 (not on the Mac, where Alt is
//! the Option key that types characters; F10 only in the Mac test aid). Keys while open: ↑/↓ move in the deepest column, → opens a submenu, ← goes back, ↩/Space activates,
//! Esc closes. A click outside the columns closes it.

use super::{checked, label, Cmd, Entry, IN_WINDOW_MENU, IN_WINDOW_MENU_END};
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

/// Was Alt pressed and let go on its own? Not when anything else happened meanwhile: a key, a click, or a drag that Alt
/// was pressed for.
fn alt_alone(i: &egui::InputState, s: &mut State) -> bool {
    let m = i.modifiers;
    let alone = m.alt && !m.ctrl && !m.shift && !m.command && !m.mac_cmd;
    let other = crate::drag_keys::dragging(i) || i.pointer.any_pressed() || i.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
    let mut toggle = false;
    if alone && !s.alt_down {
        s.alt_armed = !other;
    } else if m.alt && (other || !alone) {
        s.alt_armed = false;
    } else if !m.alt && s.alt_down && s.alt_armed {
        toggle = true;
        s.alt_armed = false;
    }
    s.alt_down = m.alt;
    toggle
}

/// Called at the start of every frame, before any other key handler: Alt alone / F10 toggle the menu, and while it
/// is open the navigation keys are taken out of the input, so that the arrows do not also move through the photos
/// and Esc does not also leave a view.
pub(super) fn take_keys(ctx: &egui::Context) {
    let mut s = load(ctx);
    let toggle = ctx.input_mut(|i| {
        let mut toggle = i.consume_key(egui::Modifiers::NONE, egui::Key::F10);
        if !cfg!(target_os = "macos") {
            toggle |= alt_alone(i, &mut s);
        }
        toggle
    });
    // test aid (with GRAINEO_DATA_DIR): GRAINEO_MENU_FLYOUT_OPEN="4,17" opens the menu once at this path of rows
    if !s.test_opened {
        s.test_opened = true;
        if let (Some(_), Ok(p)) = (engine::env::var_os("GRAINEO_DATA_DIR"), engine::env::var("GRAINEO_MENU_FLYOUT_OPEN")) {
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
    /// folder n of "Zuletzt angesehen" (`recent_folders.rs`)
    Recent(usize),
    ClearRecent,
}

/// The rows of column `level` for the highlighted rows `path` of the columns before it. Every level is resolved
/// through the shown (filtered) rows, so a hidden entry never shifts what a highlighted index means.
fn column_rows(level: usize, path: &[usize]) -> Vec<Row<'static>> {
    let mut rows = main_rows();
    for l in 0..level {
        let Some(row) = path.get(l).and_then(|&i| rows.get(i)) else { return Vec::new() };
        rows = match row {
            Row::Main(m) => entry_rows(IN_WINDOW_MENU[*m].1),
            Row::Entry(Entry::Sub(_, sub)) => entry_rows(sub),
            Row::Entry(Entry::Recent) => recent_rows(),
            _ => return Vec::new(),
        };
    }
    rows
}

/// The main menus that have something to show (the browser has no library menu and no window menu), then the
/// visible direct commands of [`IN_WINDOW_MENU_END`] below a rule.
fn main_rows() -> Vec<Row<'static>> {
    let mut rows: Vec<Row<'static>> = (0..IN_WINDOW_MENU.len()).filter(|&m| !entry_rows(IN_WINDOW_MENU[m].1).is_empty()).map(Row::Main).collect();
    let end = entry_rows(IN_WINDOW_MENU_END);
    if !end.is_empty() {
        rows.push(Row::Entry(&Entry::Separator));
        rows.extend(end);
    }
    rows
}

/// The visible entries of a menu, without a separator at either end or next to another one (where hidden entries
/// left a group empty).
fn entry_rows(entries: &'static [Entry]) -> Vec<Row<'static>> {
    let mut out: Vec<Row<'static>> = Vec::new();
    for e in entries.iter().filter(|e| visible(e)) {
        let sep = matches!(e, Entry::Separator);
        if sep && out.last().is_none_or(|r| matches!(r, Row::Entry(Entry::Separator))) {
            continue;
        }
        out.push(Row::Entry(e));
    }
    if out.last().is_some_and(|r| matches!(r, Row::Entry(Entry::Separator))) {
        out.pop();
    }
    out
}

/// The folders of "Zuletzt angesehen", a rule and "Liste leeren".
fn recent_rows() -> Vec<Row<'static>> {
    let mut rows: Vec<Row<'static>> = (0..crate::recent_folders::entries().len()).map(Row::Recent).collect();
    rows.push(Row::Entry(&Entry::Separator));
    rows.push(Row::ClearRecent);
    rows
}

fn visible(e: &Entry) -> bool {
    match e {
        // nothing viewed yet (and never in the browser): no empty submenu
        Entry::Recent => !crate::recent_folders::entries().is_empty(),
        Entry::Action(Cmd::Support) => crate::support::enabled(),
        Entry::Check(Cmd::SecondWindow | Cmd::SecondWindowHold) => crate::second_window::available(),
        Entry::Action(Cmd::ClearBrowserData) => crate::browser::ACTIVE,
        // the browser's own: its window, its tab
        Entry::Minimize | Entry::Maximize => !crate::browser::ACTIVE,
        Entry::Action(c) | Entry::Check(c) => !crate::browser::hidden(*c),
        _ => true,
    }
}

fn selectable(r: &Row) -> bool {
    !matches!(r, Row::Entry(Entry::Separator))
}

/// A desktop function in the browser: shown greyed, its reason as tooltip, a click does nothing (`browser.rs`).
fn greyed(r: &Row) -> bool {
    match r {
        Row::Recent(i) => crate::recent_folders::entries().get(*i).is_some_and(|p| !crate::recent_folders::known_reachable(p)),
        Row::Entry(Entry::Action(c) | Entry::Check(c)) => crate::browser::desktop_only(*c) || crate::command_area::greyed(*c) || crate::grid_order_menu::greyed(*c),
        _ => false,
    }
}

/// An entry of "Ordnen" that is greyed because of the sort order of the collection: the reason (`grid_order_menu.rs`).
fn order_blocked(r: &Row) -> Option<&'static str> {
    match r {
        Row::Entry(Entry::Action(c)) => crate::grid_order_menu::blocked(*c),
        _ => None,
    }
}

fn has_sub(r: &Row) -> bool {
    matches!(r, Row::Main(_) | Row::Entry(Entry::Sub(..) | Entry::Recent))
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

/// The ☰ button at the head of the left rail: the flyout opens to the right of the rail, level with the button.
pub(super) fn rail_menu_button(ui: &mut egui::Ui) {
    let (size, beside) = (lr::RAIL_BUTTON.y, true);
    let ctx = ui.ctx().clone();
    let mut s = load(&ctx);
    let r = lr::ghost_icon_button(ui, lr::Icon::List, size, 20.0, s.open, true);
    if !s.open {
        lr::hover_tip(ui, &r, crate::tr("Menü"));
    }
    if r.clicked() {
        s.open = !s.open;
        s.path = vec![0];
        s.keys.clear();
    }
    if s.open {
        flyout(&ctx, r.rect, beside, &mut s);
    }
    s.keys.clear();
    store(&ctx, s);
}

fn flyout(ctx: &egui::Context, button: egui::Rect, beside: bool, s: &mut State) {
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
    // below the button in a bar, right of the rail (its edge and the gap) beside it
    let mut at = if beside { egui::pos2(button.center().x + crate::rail_labels::width() / 2.0 + lr::GAP, button.top()) } else { egui::pos2(button.left(), button.bottom() + 4.0) };
    let mut level = 0;
    // columns 0..=last with their highlighted row, then the submenu of the last highlighted row as a preview
    loop {
        let rows = column_rows(level, &s.path);
        if rows.is_empty() {
            s.path.truncate(level);
            break;
        }
        let highlight = s.path.get(level).copied();
        let parent = level.checked_sub(1).map(|l| rects[l]);
        let sel_top = column(ctx, level, &rows, at, parent, highlight, s, &mut rects, &mut clicked);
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
        match rows.get(s.path[level]) {
            Some(Row::Recent(i)) => {
                s.clicked.push(Cmd::OpenRecent(*i as u8));
                s.open = false;
                ctx.request_repaint();
                return;
            }
            Some(Row::ClearRecent) => {
                s.clicked.push(Cmd::ClearRecent);
                s.open = false;
                ctx.request_repaint();
                return;
            }
            _ => {}
        }
        if let Some(row @ Row::Entry(e)) = rows.get(s.path[level]) {
            // (a greyed window entry does nothing; greyed commands still go out: the app says why in the status line)
            if !matches!(row, Row::Entry(Entry::Minimize | Entry::Maximize)) || !greyed(row) {
                activate_entry(ctx, e, &mut s.clicked);
            }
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

/// One column at `at` (clamped to the window; a submenu that does not fit right of its `parent` column opens to its
/// left), the `highlight` row filled; returns the top of that row.
#[allow(clippy::too_many_arguments)]
fn column(ctx: &egui::Context, level: usize, rows: &[Row], at: egui::Pos2, parent: Option<egui::Rect>, highlight: Option<usize>, s: &mut State, rects: &mut Vec<egui::Rect>, clicked: &mut Option<(usize, usize)>) -> Option<f32> {
    let screen = ctx.content_rect();
    let w = column_width(ctx, level, rows, screen.width());
    let h: f32 = rows.iter().map(row_h).sum::<f32>() + 2.0 * PAD;
    let y = at.y.min(screen.bottom() - h - 4.0).max(screen.top() + 4.0);
    let mut x = at.x;
    if let Some(p) = parent.filter(|_| x + w > screen.right() - 4.0) {
        x = p.left() + 2.0 - w;
    }
    let x = x.min(screen.right() - w - 4.0).max(screen.left());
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
                // a folder of "Zuletzt angesehen": the whole path, or why it is greyed; a click on a greyed folder
                // still goes out (the app says the drive is not connected)
                let recent = matches!(row, Row::Recent(_));
                if let Row::Recent(i) = row {
                    if let Some(p) = crate::recent_folders::entries().get(*i) {
                        let path = crate::recent_folders::short_path(p);
                        let tip = if greyed(row) { format!("{} · {path}", crate::recent_folders::offline_tip()) } else { path };
                        lr::hover_tip(ui, &resp, &tip);
                    }
                } else if let Some(why) = order_blocked(row) {
                    lr::hover_tip(ui, &resp, why);
                } else if greyed(row) {
                    lr::hover_tip(ui, &resp, crate::tr(crate::browser::UNAVAILABLE));
                }
                if resp.clicked() && (recent || !greyed(row)) {
                    *clicked = Some((level, i));
                }
                if highlight == Some(i) {
                    sel_top = Some(r.top());
                    ui.painter().rect_filled(r.shrink2(egui::vec2(4.0, 0.0)), lr::RADIUS_INNER, lr::HOVER_FILL());
                }
                if let Some(full) = paint_row(ui, r, row) {
                    // only in a very narrow window: the shortened title in full under the row
                    if !greyed(row) {
                        lr::hover_tip(ui, &resp, &full);
                    }
                    crate::ui_overlap::clipped_text(&format!("menu row \"{full}\""));
                }
            }
        });
    });
    sel_top
}

/// Left edge of a row to the start of its title (the check mark stands in the margin before it).
const TITLE_X: f32 = 20.0;
/// Right edge of a row to the end of its shortcut.
const KEYS_RIGHT: f32 = 14.0;
/// Least gap between a title and its shortcut.
const KEYS_GAP: f32 = 24.0;
/// Right edge of a row to the start of the space a title may use beside the submenu caret.
const CARET_SPACE: f32 = 32.0;

/// Title, shortcut, check state and submenu mark of a row (`None` for a separator): one source for measuring and painting.
fn row_text(row: &Row) -> Option<(String, String, Option<bool>)> {
    Some(match row {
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
        Row::Entry(Entry::Recent) => (i18n::text(i18n::Text::MenuRecent).to_string(), String::new(), None),
        Row::Recent(i) => (crate::recent_folders::entries().get(*i).map(|p| crate::recent_folders::name(p)).unwrap_or_default(), String::new(), None),
        Row::ClearRecent => (i18n::text(i18n::Text::MenuClearRecent).to_string(), String::new(), None),
        Row::Entry(Entry::Minimize) => (i18n::text(i18n::Text::NativeMinimize).to_string(), String::new(), None),
        Row::Entry(Entry::Maximize) => (i18n::text(i18n::Text::NativeZoom).to_string(), String::new(), None),
        Row::Entry(Entry::Separator) => return None,
    })
}

/// Space a row needs beside its title: shortcut with gap and margin, the submenu caret, or only the margin.
fn beside_title(sub: bool, keys_w: f32) -> f32 {
    if sub {
        CARET_SPACE
    } else if keys_w > 0.0 {
        KEYS_GAP + keys_w + KEYS_RIGHT
    } else {
        KEYS_RIGHT
    }
}

fn text_width(ctx: &egui::Context, text: &str) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let font = egui::TextStyle::Button.resolve(&ctx.global_style());
    ctx.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, lr::TEXT()).size().x)
}

/// Width of a column: the widest row as measured in the current language, font and shortcut spelling (title, gap,
/// shortcut or caret, margins as [`paint_row`]), at least the usual width, at most about two thirds of the window (but never less
/// than the usual width while the window allows it). Wider rows are shortened by [`paint_row`].
fn column_width(ctx: &egui::Context, level: usize, rows: &[Row], window_w: f32) -> f32 {
    let base = if level == 0 { MAIN_W } else { SUB_W };
    let widest = rows
        .iter()
        .filter_map(|r| row_text(r).map(|(t, k, _)| TITLE_X + text_width(ctx, &t) + beside_title(has_sub(r), text_width(ctx, &k))))
        .fold(0.0, f32::max);
    fit_width(base, widest, window_w)
}

/// [`column_width`] without the measuring.
fn fit_width(base: f32, widest: f32, window_w: f32) -> f32 {
    let max = (window_w * 0.65).max(base).min(window_w - 8.0).max(60.0);
    base.max(widest.ceil()).min(max)
}

/// Paint one row; returns the full title if it had to be shortened with "…" to fit (window too narrow).
fn paint_row(ui: &egui::Ui, r: egui::Rect, row: &Row) -> Option<String> {
    let (title, keys, check) = row_text(row)?;
    let p = ui.painter();
    let font = egui::TextStyle::Button.resolve(ui.style());
    if check == Some(true) {
        p.text(egui::pos2(r.left() + 4.0, r.center().y), egui::Align2::LEFT_CENTER, lr::Icon::Check.glyph(), lr::icon_font(13.0), lr::TEXT());
    }
    // a desktop function in the browser: title and keys in the colour of a control that cannot act (clearly apart
    // from the dim keys of the rows that work)
    let (color, key_color) = if greyed(row) { (lr::CELL_DISABLED(), lr::CELL_DISABLED()) } else { (lr::TEXT(), lr::TEXT_DIM()) };
    let sub = has_sub(row);
    let keys_w = if sub { 0.0 } else { text_width(ui.ctx(), &keys) };
    let room = (r.width() - TITLE_X - beside_title(sub, keys_w)).max(0.0);
    let mut job = egui::text::LayoutJob::simple_singleline(title.clone(), font.clone(), color);
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    let shortened = galley.elided;
    p.galley(egui::pos2(r.left() + TITLE_X, r.center().y - galley.size().y / 2.0), galley, color);
    if sub {
        p.text(egui::pos2(r.right() - 12.0, r.center().y), egui::Align2::RIGHT_CENTER, lr::Icon::CaretRight.glyph(), lr::icon_font(13.0), lr::TEXT_DIM());
    } else if !keys.is_empty() {
        p.text(egui::pos2(r.right() - KEYS_RIGHT, r.center().y), egui::Align2::RIGHT_CENTER, keys, font, key_color);
    }
    shortened.then_some(title)
}

fn activate_entry(ctx: &egui::Context, e: &Entry, clicked: &mut Vec<Cmd>) {
    match e {
        Entry::Action(cmd) | Entry::Check(cmd) => clicked.push(*cmd),
        Entry::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
        Entry::Maximize => {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        }
        Entry::Sub(..) | Entry::Recent | Entry::Separator => {}
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod row_tests {
    use super::*;

    /// Alt alone opens the menu; Alt held for a drag does not, pressed before it, in the middle or let go after it.
    #[test]
    fn alt_during_a_drag_opens_no_menu() {
        let toggled = |frames: Vec<Vec<egui::Event>>| {
            let (ctx, mut s, mut any) = (egui::Context::default(), State::default(), false);
            for events in frames {
                let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| any |= ui.input(|i| alt_alone(i, &mut s)));
            }
            any
        };
        let alt = |alt| egui::Event::ModifiersChanged(egui::Modifiers { alt, ..Default::default() });
        let button = |pressed| egui::Event::PointerButton { pos: egui::pos2(5.0, 5.0), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let to = |x| egui::Event::PointerMoved(egui::pos2(x, 5.0));
        assert!(toggled(vec![vec![alt(true)], vec![], vec![alt(false)]]));
        assert!(!toggled(vec![vec![to(5.0), button(true)], vec![to(20.0)], vec![alt(true)], vec![to(30.0)], vec![alt(false)], vec![button(false)]]), "in the middle");
        assert!(!toggled(vec![vec![to(5.0)], vec![alt(true)], vec![button(true)], vec![to(30.0)], vec![button(false)], vec![alt(false)]]), "around it");
        assert!(!toggled(vec![vec![to(5.0), button(true)], vec![alt(true)], vec![button(false)], vec![], vec![alt(false)]]), "let go after it");
    }

    /// On the desktop every main menu shows, no separator stands at an end or next to another one, and the rows of a
    /// submenu are found through the shown rows of the columns before it.
    #[test]
    fn rows_without_dangling_separators() {
        let main = column_rows(0, &[]);
        assert_eq!(main.iter().filter(|r| matches!(r, Row::Main(_))).count(), IN_WINDOW_MENU.len());
        for m in 0..IN_WINDOW_MENU.len() {
            let rows = column_rows(1, &[m]);
            assert!(!rows.is_empty());
            assert!(!matches!(rows.first(), Some(Row::Entry(Entry::Separator))) && !matches!(rows.last(), Some(Row::Entry(Entry::Separator))));
            assert!(rows.windows(2).all(|w| !(matches!(w[0], Row::Entry(Entry::Separator)) && matches!(w[1], Row::Entry(Entry::Separator)))));
            if let Some(sub) = rows.iter().position(|r| matches!(r, Row::Entry(Entry::Sub(..)))) {
                assert!(!column_rows(2, &[m, sub]).is_empty(), "submenu of menu {m}");
            }
        }
    }
    /// Quit stands exactly once in the whole menu: as the last row of the main column, below a rule, without submenu.
    #[test]
    fn quit_once_last_in_main_column() {
        fn count(entries: &[Entry]) -> usize {
            entries
                .iter()
                .map(|e| match e {
                    Entry::Action(Cmd::Quit) => 1,
                    Entry::Sub(_, sub) => count(sub),
                    _ => 0,
                })
                .sum()
        }
        let total = IN_WINDOW_MENU.iter().map(|(_, e)| count(e)).sum::<usize>() + count(IN_WINDOW_MENU_END);
        assert_eq!(total, 1);
        let main = column_rows(0, &[]);
        let n = main.len();
        assert!(matches!(main[n - 1], Row::Entry(Entry::Action(Cmd::Quit))));
        assert!(!has_sub(&main[n - 1]));
        assert!(matches!(main[n - 2], Row::Entry(Entry::Separator)));
        assert!(matches!(main[n - 3], Row::Main(m) if m == IN_WINDOW_MENU.len() - 1));
    }

    /// Every column (main menus, each menu, each submenu) fits its widest row in every language, with the macOS and
    /// the Windows spelling of the shortcuts, at the usual window width at 100, 150 and 200 % interface size: no title
    /// is shortened and none runs into its shortcut.
    #[test]
    fn every_column_fits_its_rows() {
        use crate::menu::i18n::{locale::TestLanguage, Language};
        let ctx = egui::Context::default();
        crate::lr::apply_theme(&ctx);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1512.0, 900.0))), ..Default::default() };
        let _ = crate::ui_test::run(&ctx, input, |_| {});
        let mut columns: Vec<(usize, Vec<usize>)> = vec![(0, vec![])];
        for m in 0..column_rows(0, &[]).len() {
            let rows = column_rows(1, &[m]);
            if rows.is_empty() {
                continue;
            }
            columns.push((1, vec![m]));
            for (i, r) in rows.iter().enumerate() {
                if matches!(r, Row::Entry(Entry::Sub(..))) {
                    columns.push((2, vec![m, i]));
                }
            }
        }
        let mut worst = Vec::new();
        for language in Language::ALL {
            let _l = TestLanguage::set(language);
            for pc in [false, true] {
                crate::shortcuts::PC_KEYS_TEST.with(|c| c.set(pc));
                for (level, path) in &columns {
                    let rows = column_rows(*level, path);
                    let widest = rows
                        .iter()
                        .filter_map(|r| row_text(r).map(|(t, k, _)| (t.clone(), TITLE_X + text_width(&ctx, &t) + beside_title(has_sub(r), text_width(&ctx, &k)))))
                        .fold((String::new(), 0.0f32), |a, b| if b.1 > a.1 { b } else { a });
                    for scale in [1.0, 1.5, 2.0] {
                        let window = 1512.0 / scale;
                        let w = column_width(&ctx, *level, &rows, window);
                        if widest.1.ceil() > w {
                            worst.push(format!("{language:?} pc={pc} {scale}x {path:?}: \"{}\" needs {:.0} > {w:.0}", widest.0, widest.1));
                        }
                    }
                }
            }
            crate::shortcuts::PC_KEYS_TEST.with(|c| c.set(false));
        }
        assert!(worst.is_empty(), "shortened rows:\n{}", worst.join("\n"));
    }

    /// The width follows the widest row, never below the usual width, and stays within two thirds of the window.
    #[test]
    fn width_rule() {
        assert_eq!(fit_width(280.0, 200.0, 1512.0), 280.0);
        assert_eq!(fit_width(280.0, 410.4, 1512.0), 411.0);
        assert_eq!(fit_width(280.0, 1200.0, 1512.0), 1512.0 * 0.65);
        assert_eq!(fit_width(280.0, 900.0, 400.0), 280.0);
        assert_eq!(fit_width(280.0, 900.0, 200.0), 192.0);
    }
}
