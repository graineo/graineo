//! The header of a section: its parts as components
//! with clear inputs and outputs, drawn by the one section API (`sections::api`).
//!
//! - Painting: the title ([`paint_title`], also the sticky copy and the placeholder of a zone), the change dot
//!   ([`paint_dot`], ↺ while ⌥ is held, [`paint_reset_mark`]), the mark "AUS" ([`paint_off_mark`]), the switch
//!   ([`switch_look`]), the compact automatic button ([`auto_chip_at`]), the menu ⋮ with its entries as data
//!   ([`HeadMenu`], [`menu`]).
//! - The row of a section in a tray, a zone or another panel ([`Head`]): laid out once ([`Head::layout`]), its buttons
//!   and gestures read ([`Head::interact`] → [`HeadOutput`]), painted after the caller has applied the output
//!   ([`Head::paint`]). The drag of a header belongs to `sections::interact` (the head reports itself, a press and takes
//!   its click there); what a click means is the pure [`gesture`] (table tests below).
//! - The header of a floating field ([`field_row`]).
//!
//! Nothing here changes the model or a layout: menu commands and gestures come back as [`HeadOutput`], the caller
//! (`sections::api`) turns them into model commands.

use std::cell::RefCell;

use eframe::egui;
use egui::Rect;

use engine::auto::Auto;
use crate::lr::{self, Icon};

/// Indent of the title of a tool's own collapsible group (masks) over its indented body; the sections of the trays
/// start their title flush with the content.
pub const HEAD_LEAD: f32 = 16.0;
/// A cell for an icon button in a section header (menu, collapse of a field).
pub const HEAD_CELL: f32 = 24.0;
/// Narrowest section header that still shows its buttons (menu ⋮, switch).
const HEAD_BUTTONS_MIN_W: f32 = 120.0;
/// Opacity of the section menu ⋮ at rest (a faint mark; hovering the header brings it to [`lr::TEXT_DIM`]).
const HEAD_MENU_REST: f32 = 0.35;
/// Fade of the menu ⋮ between rest and header hover, in seconds.
const HEAD_MENU_FADE: f32 = 0.12;

// --- painting ------------------------------------------------------------------------------------

/// Title of a section header (design: spaced capitals, [`lr::TEXT_STRONG`] when open, [`lr::TEXT`] hovered,
/// [`lr::TEXT_DIM`] closed, dimmed when switched off); returns the title position, its width and whether it was cut.
/// `lead`: x of the title. `reserve`: room kept free at the right for the header cells; a longer title ends in "…"
/// before it (the full title is the tooltip). Also used by the sticky copy and the placeholder of a zone.
#[allow(clippy::too_many_arguments)]
pub fn paint_title(painter: &egui::Painter, rect: Rect, title: &str, open: bool, lead: f32, hovered: bool, reserve: f32, off: bool) -> (egui::Pos2, f32, bool) {
    // No caret – the title stands flush with the content below it and shows the state itself
    let title_color = if off { lr::DIMMED() } else if open { lr::TEXT_STRONG() } else if hovered { lr::TEXT() } else { lr::TEXT_DIM() };
    let mut galley = lr::caps(painter, lr::section_title(title), lr::semibold(lr::UI_SIZE), title_color);
    let title_pos = egui::pos2(lead, rect.center().y - galley.size().y / 2.0);
    let room = (rect.right() - title_pos.x - reserve).max(0.0);
    let cut = galley.size().x > room + 0.5;
    if cut {
        let mut job = egui::text::LayoutJob::default();
        job.append(&crate::tr(lr::section_title(title)).to_uppercase(), 0.0, egui::TextFormat { font_id: lr::semibold(lr::UI_SIZE), color: title_color, extra_letter_spacing: 1.1, ..Default::default() });
        job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        galley = painter.layout_job(job);
    }
    let title_w = galley.size().x.min(room);
    painter.with_clip_rect(rect.with_max_x((rect.right() - reserve).max(rect.left()))).galley(title_pos, galley, title_color);
    (title_pos, title_w, cut)
}

/// The header of a moved section whose tray is not drawn right now (no photo open, or the section does not exist for
/// this photo): only its title, dimmed, so the zone keeps its order and height.
pub fn paint_placeholder(painter: &egui::Painter, rect: Rect, title: &str) {
    paint_title(painter, rect, title, false, rect.left(), false, 0.0, true);
}

/// Dot after the title: something in the section is adjusted ([`lr::TEXT`], grey when switched off).
pub fn paint_dot(painter: &egui::Painter, x: f32, cy: f32, off: bool) {
    painter.circle_filled(egui::pos2(x + 2.5, cy), 2.5, if off { lr::gray(0x70) } else { lr::TEXT() });
}

/// The change dot while ⌥ is held: ↺ in its place (centred where the dot is), [`lr::ACCENT`] under the pointer as the
/// reset of a subheading.
pub fn paint_reset_mark(painter: &egui::Painter, x: f32, cy: f32, hot: bool) {
    let r = Rect::from_center_size(egui::pos2(x + 2.5, cy), egui::vec2(12.0, 12.0));
    lr::paint_icon(painter, r, Icon::ArrowCounterClockwise, if hot { lr::ACCENT() } else { lr::TEXT() });
}

/// Mark "AUS" after the title of a switched-off section (small spaced capitals like a subheading), left edge at `x`.
/// `ping` 0..1: brief highlight after a control of the switched-off body was operated. Returns its width.
pub fn paint_off_mark(painter: &egui::Painter, x: f32, cy: f32, ping: f32) -> f32 {
    let col = lr::SUBHEAD_LABEL().lerp_to_gamma(lr::TEXT_STRONG(), ping);
    let g = lr::caps_spaced(painter, "Aus", egui::FontId::proportional(lr::SUBHEAD_SIZE), col, lr::SUBHEAD_SPACING);
    let r = Rect::from_min_size(egui::pos2(x, cy - g.size().y / 2.0), g.size());
    if ping > 0.0 {
        painter.rect_filled(r.expand2(egui::vec2(4.0, 2.0)), 0.0, lr::HEAD_CELL_HOVER().gamma_multiply(ping));
    }
    painter.galley(r.min, g, col);
    r.width()
}

/// How a section header shows its on/off switch (calm headers).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SwitchLook {
    /// untouched and on: not drawn, its place stays reserved (switching it off would change nothing; when something
    /// is adjusted it appears there without moving anything)
    Hidden,
    /// something differs from neutral or the section is off: shown and clickable
    Full,
}

/// The switch of a section header: none for a section without one (`off` None), shown when something differs from
/// neutral (`changed`) or it is switched off, hidden (place kept) otherwise.
pub fn switch_look(changed: bool, off: Option<bool>) -> Option<SwitchLook> {
    off.map(|o| if o || changed { SwitchLook::Full } else { SwitchLook::Hidden })
}

/// An icon button of a section header (24 × 24): [`lr::TEXT_DIM`], lit on hover; `on` keeps it lit.
fn head_button(ui: &egui::Ui, rect: Rect, id: egui::Id, icon: Icon, on: bool, tip: &str) -> egui::Response {
    let r = ui.interact(rect, id, egui::Sense::click());
    let lit = on || r.hovered() || r.is_pointer_button_down_on();
    lr::head_button_paint(ui.painter(), rect, icon, lit);
    lr::hover_tip(ui, &r, tip);
    r
}

/// Test hook (own data folder only): `GRAINEO_SECTION_MENU="row:<title>"` / `"switch:<title>"` shows that header
/// (row or switch) as under the pointer (screenshots without mouse control).
fn test_hover(title: &str, what: &str) -> bool {
    super::test_hooks::var("GRAINEO_SECTION_MENU").is_some_and(|v| v.strip_prefix(what).and_then(|r| r.strip_prefix(':')) == Some(title))
}

/// State of the compact automatic button of a section header.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AutoChip {
    #[default]
    Off,
    /// the automatic values are in place (issue #42)
    On,
    /// an automatic setting of the photo is being computed: a click does nothing, the button says so
    Busy,
}

/// Paints the compact automatic button in `r` (symbol of `auto` and "Auto"; only the symbol when `r` is narrow) as in
/// a section header, with tooltip `tip`. [`AutoChip::On`]: filled like a switched-on button (issue #42);
/// [`AutoChip::Busy`]: a small spinner in place of the symbol, dimmed, tooltip "Rechnet …" (callers ignore the click).
/// Same place and size in every state.
pub fn auto_chip_at(ui: &egui::Ui, r: Rect, id: egui::Id, auto: Auto, state: AutoChip, tip: &str) -> egui::Response {
    // compact, quiet like the header's other buttons: no frame, the hover fill under the pointer
    let b = ui.interact(r, id, egui::Sense::click());
    let busy = state == AutoChip::Busy;
    let p = ui.painter();
    if state == AutoChip::On {
        p.rect_filled(r, lr::RADIUS_INNER, lr::ICON_BTN_ON());
    } else if b.hovered() && !busy {
        p.rect_filled(r, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    let ink = if busy {
        lr::TEXT_DIM().gamma_multiply(0.6)
    } else if state == AutoChip::On || b.hovered() {
        lr::TEXT_STRONG()
    } else {
        lr::TEXT_DIM()
    };
    let sym = Rect::from_center_size(egui::pos2(r.left() + 11.0, r.center().y), egui::vec2(12.0, 12.0));
    if busy {
        egui::Spinner::new().size(11.0).color(lr::TEXT_DIM()).paint_at(ui, sym);
    } else {
        crate::hist_block::paint_auto(p, sym, auto, ink);
    }
    if r.width() > 24.0 {
        p.text(egui::pos2(sym.right() + 5.0, r.center().y), egui::Align2::LEFT_CENTER, crate::tr("Auto"), egui::FontId::proportional(lr::SUBHEAD_SIZE + 1.0), ink);
    }
    lr::hover_tip(ui, &b, if busy { crate::tr("Rechnet … – ein Klick wirkt erst, wenn die Automatik fertig ist") } else { tip });
    b
}

// --- brief highlight of "AUS" ---------------------------------------------------------------------

/// Brief highlight of the mark "AUS" after a control of a switched-off body was operated: its strength now.
pub fn off_ping(ui: &egui::Ui, ping_id: egui::Id, is_off: bool) -> f32 {
    if !is_off {
        return 0.0;
    }
    let now = ui.input(|i| i.time);
    let t: f64 = ui.ctx().data(|d| d.get_temp(ping_id)).unwrap_or(f64::NEG_INFINITY);
    let k = (1.0 - (now - t) / 1.2).clamp(0.0, 1.0) as f32;
    if k > 0.0 {
        ui.ctx().request_repaint();
    }
    k
}

/// Remember that a control of a switched-off body was operated (the mark "AUS" lights up).
pub fn off_ping_note(ui: &egui::Ui, ping_id: egui::Id, body: Rect) {
    let hit = ui.input(|i| i.pointer.any_pressed() || i.pointer.is_decidedly_dragging() || i.key_pressed(egui::Key::ArrowUp) || i.key_pressed(egui::Key::ArrowDown));
    if hit && ui.rect_contains_pointer(body) {
        let now = ui.input(|i| i.time);
        ui.ctx().data_mut(|d| d.insert_temp(ping_id, now));
    }
}

// --- names behind the change dot ------------------------------------------------------------------

thread_local! {
    /// While the change dot of a section header is hovered: the names of the sliders of its body that differ from
    /// their default ([`changed_note`]).
    static CHANGED_NAMES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// A slider of a section body was drawn: noted when it differs from its default while its section's change dot is
/// hovered (nothing is collected otherwise).
pub fn changed_note(label: &str, differs: bool) {
    if !differs || label.is_empty() {
        return;
    }
    CHANGED_NAMES.with(|c| {
        if let Some(v) = c.borrow_mut().as_mut() {
            let name = crate::tr(label).to_string();
            if !v.contains(&name) {
                v.push(name);
            }
        }
    });
}

/// Tooltip of the change dot: the sliders that differ from their default, with their full names.
fn changed_tip(names: &[String]) -> String {
    let what = if names.is_empty() { crate::tr("Geändert").to_string() } else { crate::trf!("Geändert: {names}", names = names.join(", ")) };
    format!("{what}\n{}", crate::tr("Doppelklick oder ⌥-Klick: zurücksetzen"))
}

// --- the menu ⋮ -----------------------------------------------------------------------------------

/// Commands of a section header's menu ⋯ (the same menu opens with a right click on the header).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HeadCmd {
    ToTop,
    DefaultPlace,
    CloseAll,
    OpenAll,
    Detach,
    Redock,
    Reset,
    Help,
    Layout,
}

/// What a section's menu offers.
#[derive(Clone, Copy, Default, Debug)]
pub struct HeadMenu {
    /// docked in a tray (to the top, to its default place, detach)
    pub dock: bool,
    /// in a tray or a zone: all sections of the tray open / closed
    pub fold: bool,
    /// a floating field: "Zurück in die Leiste"
    pub floating: bool,
    /// an Edit section (`paste.rs`): it carries the menu ⋯ even outside the trays
    pub paste: bool,
    /// reset possible (something is adjusted)
    pub changed: bool,
    /// a help card exists
    pub help: bool,
    /// a section that can move into zones: "Standardanordnung der Leisten"
    pub layout: bool,
    /// a reset entry at all (a section with values)
    pub resettable: bool,
    /// already the first section of its tray: "Ganz nach oben" is greyed out
    pub at_top: bool,
    /// the switch "Solo-Modus" (`section_solo`): a section that opens and closes
    pub solo: bool,
}

/// Own parts of a section's menu (`sections::api::Section::menu_entries` / `menu_block`).
#[derive(Clone, Copy, Default)]
pub struct MenuExtra<'a> {
    /// own entries at the top (translation keys); the one chosen comes back as [`HeadOutput::menu_entry`]
    pub entries: &'a [&'static str],
    /// an own block drawn above them (e.g. a size choice)
    pub block: Option<fn(&mut egui::Ui)>,
    /// a click inside leaves the menu open (ticks); its commands close it themselves
    pub stays: bool,
}

/// The entries of a section's menu ⋯, frequent first, resetting (destructive) after the layout entries.
fn menu_items(ui: &mut egui::Ui, m: HeadMenu, extra: MenuExtra, chosen: &mut Option<usize>) -> Option<HeadCmd> {
    let mut cmd = None;
    let mut sep = false;
    if let Some(draw) = extra.block {
        draw(ui);
        sep = true;
    }
    for (i, label) in extra.entries.iter().enumerate() {
        if ui.button(crate::tr(label)).clicked() {
            *chosen = Some(i);
            ui.close();
        }
        sep = true;
    }
    if m.dock {
        if sep {
            ui.separator();
        }
        if lr::menu_item_icon(ui, Icon::CaretUp, crate::tr("Ganz nach oben"), !m.at_top) {
            cmd = Some(HeadCmd::ToTop);
        }
        if lr::menu_item_icon(ui, Icon::ArrowArcLeft, crate::tr("An den Standardplatz"), true) {
            cmd = Some(HeadCmd::DefaultPlace);
        }
        if lr::menu_item_icon(ui, Icon::ArrowSquareOut, crate::tr("Als Feld herauslösen"), true) {
            cmd = Some(HeadCmd::Detach);
        }
        sep = true;
    }
    if m.fold {
        if sep {
            ui.separator();
        }
        if lr::menu_item_icon(ui, Icon::CaretRight, crate::tr("Alle zuklappen"), true) {
            cmd = Some(HeadCmd::CloseAll);
        }
        if lr::menu_item_icon(ui, Icon::CaretDown, crate::tr("Alle aufklappen"), true) {
            cmd = Some(HeadCmd::OpenAll);
        }
        sep = true;
    }
    if m.solo {
        if sep && !m.fold {
            ui.separator();
        }
        crate::section_solo::menu_item(ui);
        sep = true;
    }
    if m.floating {
        if lr::menu_item_icon(ui, Icon::ArrowSquareIn, crate::tr("Zurück in die Leiste"), true) {
            cmd = Some(HeadCmd::Redock);
        }
        sep = true;
    }
    if m.resettable {
        if sep {
            ui.separator();
        }
        if lr::menu_item_icon_hint(ui, Icon::ArrowCounterClockwise, crate::tr("Zurücksetzen"), crate::tr("Doppelklick"), m.changed) {
            cmd = Some(HeadCmd::Reset);
        }
        sep = true;
    }
    if m.help || m.layout {
        if sep {
            ui.separator();
        }
        if m.help && lr::menu_item_icon(ui, Icon::Question, crate::tr("Hilfe zu diesem Abschnitt"), true) {
            cmd = Some(HeadCmd::Help);
        }
        if m.layout && lr::menu_item_icon(ui, Icon::SquaresFour, crate::tr("Standardanordnung der Leisten"), true) {
            cmd = Some(HeadCmd::Layout);
        }
    }
    if cmd.is_some() {
        ui.close();
    }
    cmd
}

/// The button ⋯ of a section header (24 × 24, [`lr::TEXT_DIM`], [`lr::HOVER_FILL`] under the pointer and while its menu
/// is open) with its menu, and the same menu on a right click on the header (`head`). Returns the command and the own
/// entry chosen, and the button's response. `shown`: the pointer is over the header (the button fades from faint to
/// [`lr::TEXT_DIM`]; faint otherwise), lit while one of its menus is open.
#[allow(clippy::too_many_arguments)]
fn menu(ui: &egui::Ui, rect: Rect, id: egui::Id, head: &egui::Response, title: &str, m: HeadMenu, extra: MenuExtra, shown: bool) -> (Option<HeadCmd>, Option<usize>, egui::Response) {
    let r = ui.interact(rect, id, egui::Sense::click());
    // Test hook (own data folder only): `GRAINEO_SECTION_MENU="<title>[@<s>]"` opens this section's menu ⋯ once after
    // <s> seconds (default 6), `"hover:<title>"` shows the menu button lit as under the pointer (screenshots)
    let test = super::test_hooks::var("GRAINEO_SECTION_MENU");
    let test_hover = test.as_deref().is_some_and(|v| v.strip_prefix("hover:") == Some(title));
    if let Some(v) = test.as_deref().filter(|v| !v.starts_with("hover:")) {
        let (name, at) = v.split_once('@').map_or((v, 6.0), |(n, s)| (n, s.parse().unwrap_or(6.0)));
        let done = egui::Id::unique(("section-menu-test", title));
        if name == title && ui.input(|i| i.time) >= at && !ui.ctx().data(|d| d.get_temp::<bool>(done).unwrap_or(false)) {
            ui.ctx().data_mut(|d| d.insert_temp(done, true));
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&r));
        } else if name == title {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&r));
    let context_open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(head));
    // always drawn (no pop-in): faint at rest (decoration, the header names the section), fading to
    // TEXT_DIM in ~120 ms while the header is hovered, lit under the pointer and while a menu is open
    let lit = r.hovered() || open || test_hover;
    let t = ui.ctx().animate_bool_with_time(id.with("menu-fade"), shown || context_open || lit, HEAD_MENU_FADE);
    if lit {
        lr::head_button_paint(ui.painter(), rect, Icon::DotsThreeVertical, true);
    } else {
        let fg = lr::TEXT_DIM().gamma_multiply(HEAD_MENU_REST + (1.0 - HEAD_MENU_REST) * t);
        for dy in [-5.0, 0.0, 5.0] {
            ui.painter().circle_filled(rect.center() + egui::vec2(0.0, dy), 1.4, fg);
        }
    }
    lr::hover_tip(ui, &r, crate::tr("Weitere Aktionen"));
    let mut cmd = None;
    let mut chosen = None;
    let closing = if extra.stays { egui::PopupCloseBehavior::CloseOnClickOutside } else { egui::PopupCloseBehavior::CloseOnClick };
    if let Some(c) = egui::Popup::menu(&r).close_behavior(closing).show(|ui| menu_items(ui, m, extra, &mut chosen)).and_then(|i| i.inner) {
        cmd = Some(c);
    }
    if let Some(c) = egui::Popup::context_menu(head).close_behavior(closing).show(|ui| menu_items(ui, m, extra, &mut chosen)).and_then(|i| i.inner) {
        cmd = Some(c);
    }
    (cmd, chosen, r)
}

// --- what a click on a header means -----------------------------------------------------------------

/// The pointer and keys at a header in this frame, for [`gesture`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GestureIn {
    /// a click on the header (or on its sticky copy), not on one of its buttons
    pub click: bool,
    /// a double click on the header
    pub double: bool,
    /// one of the header's buttons is under the pointer
    pub buttons_hovered: bool,
    /// ⌥ held
    pub alt: bool,
    /// ⌘ held (Ctrl on Windows/Linux)
    pub command: bool,
    /// a section of a tray (⌘-click acts on its group)
    pub dock: bool,
    /// something in the section differs from its default
    pub changed: bool,
    /// the section is open now
    pub open: bool,
    /// the solo mode is on
    pub solo_mode: bool,
}

/// What a header gesture does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gesture {
    /// reset the section (double click, ⌥-click)
    pub reset: bool,
    /// open (`Some(true)`) or close (`Some(false)`) it
    pub open: Option<bool>,
    /// … and every section of its group the same way (⌘-click)
    pub all: bool,
    /// … closing the others of its group (solo mode)
    pub solo: bool,
}

/// What the gesture `g` on a header means: a double click on a changed section resets it (its two clicks open and
/// close it again); a click opens/closes it – ⌥-click on a changed one resets it instead, ⌘-click on a tray's section
/// takes its whole group along, in solo mode opening it closes the others of its group.
pub fn gesture(g: GestureIn) -> Gesture {
    let mut out = Gesture { reset: g.double && !g.buttons_hovered && g.changed, ..Gesture::default() };
    if g.click {
        let all = g.dock && g.command;
        if g.alt && g.changed && !all {
            out.reset = true;
        } else {
            let opening = !g.open;
            out.open = Some(opening);
            out.all = all;
            out.solo = opening && !all && g.solo_mode;
        }
    }
    out
}

// --- the header row in a panel ----------------------------------------------------------------------

/// Gap between the end of the title (and its marks) and the value of a closed header.
const VALUE_GAP: f32 = 12.0;
/// Narrowest room worth a value.
const VALUE_MIN_W: f32 = 36.0;

/// Where a header stands and what it carries (input of [`Head`]).
pub struct HeadSpec<'a> {
    pub title: &'a str,
    /// id of the section (its animation, buttons)
    pub id: egui::Id,
    /// its tray (`""`: none)
    pub panel: &'a str,
    /// its key in its tray: the header is dragged (re-sorted, moved into a zone, detached)
    pub dock: Option<&'a str>,
    /// drawn in a zone of a side panel
    pub zone: bool,
    /// a tool's own group (`Section::local`)
    pub local: bool,
    /// drawn as a card
    pub card: bool,
    /// the caret variant of the cards
    pub arrow: bool,
    pub changed: bool,
    /// the compact automatic button, its tooltip and whether it is on
    pub auto: Option<(Auto, &'a str, AutoChip)>,
    /// a quiet link left of the menu ⋯ ("Alle ›"): its text (translated) and tooltip
    pub link: Option<(&'a str, &'a str)>,
    /// the current value, shown dimmed and right-aligned in the header while the section is closed (translated)
    pub value: Option<&'a str>,
    /// a "+" button right before the menu ⋮ (library lists): its tooltip (translated)
    pub plus: Option<(Icon, &'a str)>,
    pub extra: MenuExtra<'a>,
}

/// What the header row says after its buttons and gestures were read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeadOutput {
    /// what a click on the header (or its sticky copy) does ([`gesture`])
    pub gesture: Gesture,
    /// the click came from the sticky copy of the header
    pub sticky_click: bool,
    /// the switch was clicked (already applied to `off`)
    pub switched: bool,
    /// the automatic button was clicked
    pub action: bool,
    /// the link of [`HeadSpec::link`] was clicked
    pub link: bool,
    /// the "+" of [`HeadSpec::plus`], where the header had room for it
    pub plus: Option<PlusButton>,
    /// an own menu entry was chosen
    pub menu_entry: Option<usize>,
    /// a command of the menu ⋯ (or the right-click menu)
    pub cmd: Option<HeadCmd>,
}

/// The "+" button of a header ([`HeadSpec::plus`]): where it stands, its id (for a popup anchored on it) and whether it
/// was clicked this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlusButton {
    pub rect: Rect,
    pub id: egui::Id,
    pub clicked: bool,
}

/// The header row of a section in a tray, a zone or another panel: its rect, cells and responses.
pub struct Head {
    pub rect: Rect,
    pub resp: egui::Response,
    menu_rect: Option<Rect>,
    switch_cell: Option<Rect>,
    switch_look: Option<SwitchLook>,
    action_cell: Option<Rect>,
    link_cell: Option<Rect>,
    plus_cell: Option<Rect>,
    switch_resp: Option<egui::Response>,
    /// room kept free at the right for the cells
    reserve: f32,
    hovered: bool,
    buttons_hovered: bool,
    with_menu: bool,
    menu: HeadMenu,
    help_card: Option<&'static crate::help::Card>,
    lead: f32,
    dot_rect: Option<Rect>,
}

impl Head {
    /// Allocate the header row (32 pt, on a card 30) and lay out its cells from the right: menu ⋯, switch, automatic
    /// button. `off`: the section's switch (`None`: it has none).
    pub fn layout(ui: &mut egui::Ui, s: &HeadSpec, off: Option<bool>) -> Head {
        let head_h = if s.card { crate::sections::card::HEAD_H } else { lr::SECTION_HEAD_H };
        let sense = if s.dock.is_some() && !s.local { egui::Sense::click_and_drag() } else { egui::Sense::click() };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), head_h), sense);
        let cy = rect.center().y;
        let mut right = rect.right();
        let mut cell = |w: f32| {
            right -= w;
            Rect::from_min_size(egui::pos2(right, cy - HEAD_CELL / 2.0), egui::vec2(w, HEAD_CELL))
        };
        // Right only the menu ⋯ and the switch; detach, reset, copy, paste, help and the
        // layout are entries of the menu (and of the right-click menu)
        let movable = !s.local && crate::panel_zones::movable(s.panel);
        let help_card = (!s.local).then(|| crate::help::for_section(s.title)).flatten();
        let menu = HeadMenu {
            dock: s.dock.is_some() && !s.zone && !s.local,
            fold: s.dock.is_some() && !s.local,
            floating: false,
            paste: !s.local && crate::paste::for_section(s.title).is_some(),
            changed: s.changed,
            help: help_card.is_some(),
            layout: (movable || s.zone) && s.dock.is_some(),
            resettable: true,
            at_top: s.dock.is_some_and(|key| crate::sections::geometry::shown_order(s.panel).first().map(String::as_str) == Some(key)),
            solo: true,
        };
        // a panel too narrow for its title (collapsed, or sliding shut): no header buttons, they would stand alone at
        // its edge
        let room_for_buttons = rect.width() >= HEAD_BUTTONS_MIN_W;
        // the menu ⋯ belongs to the sections of the tool trays (docked, in a zone, or with copy and paste) and a
        // tool's own groups (reset, solo mode); other panels' sections (library, info) keep the "?"
        // after the title
        let with_menu = (s.dock.is_some() || s.zone || menu.paste || s.local) && room_for_buttons;
        let menu_rect = with_menu.then(|| Rect::from_center_size(cell(lr::DRAWN_ICON_BUTTON.x).center(), lr::DRAWN_ICON_BUTTON));
        // the "+" of a list's header (folders, collections), next to the menu
        let plus_cell = s.plus.filter(|_| room_for_buttons).map(|_| Rect::from_center_size(cell(lr::DRAWN_ICON_BUTTON.x).center(), lr::DRAWN_ICON_BUTTON));
        // untouched and on: the switch is not drawn, its cell stays reserved (no jump when it appears)
        let switch_look = switch_look(s.changed, off).filter(|_| room_for_buttons);
        let switch_cell = switch_look.map(|_| {
            let c = cell(lr::SWITCH_CELL.x + 2.0);
            Rect::from_min_size(egui::pos2(c.left(), cy - lr::SWITCH_CELL.y / 2.0), lr::SWITCH_CELL)
        });
        // the automatic button of the section (e.g. "Auto" of Tone), left of the other cells
        let action_cell = s.auto.map(|_| {
            let text_w = ui.painter().layout_no_wrap(crate::tr("Auto").to_string(), egui::FontId::proportional(lr::SUBHEAD_SIZE + 1.0), lr::TEXT()).size().x;
            // symbol (12) + gap + text; only the symbol when the header is narrow (title keeps ≥ 120 pt)
            let w = if rect.width() - 3.0 * HEAD_CELL - lr::SWITCH_CELL.x - (text_w + 30.0) < 100.0 { 22.0 } else { text_w + 28.0 };
            let c = cell(w + 4.0);
            Rect::from_min_size(egui::pos2(c.left(), cy - lr::SWITCH_CELL.y / 2.0), egui::vec2(w, lr::SWITCH_CELL.y))
        });
        // a quiet text link ("Alle ›") left of the cells, only where the title keeps room
        let link_cell = s.link.filter(|_| room_for_buttons).map(|(text, _)| {
            let w = ui.painter().layout_no_wrap(text.to_string(), egui::TextStyle::Small.resolve(ui.style()), lr::BLUE_TEXT()).size().x + 8.0;
            cell(w)
        });
        let reserve = rect.right() - right + 4.0;
        let hovered = ui.rect_contains_pointer(rect) || test_hover(s.title, "row");
        // a tool's own groups (masks) keep their title over their indented body
        let lead = rect.left() + if s.arrow { crate::sections::card::ARROW_COL } else if s.local && !crate::sections::card::local_flat() { HEAD_LEAD } else { 0.0 };
        Head { rect, resp, menu_rect, switch_cell, switch_look, action_cell, link_cell, plus_cell, switch_resp: None, reserve, hovered, buttons_hovered: false, with_menu, menu, help_card, lead, dot_rect: None }
    }

    /// Read the header's buttons (switch, automatic button, menu ⋯ or the right-click menu) and gestures (click,
    /// double click, ⌥, ⌘; the drag through `sections::interact`). The switch is applied to `off` at once.
    pub fn interact(&mut self, ui: &egui::Ui, s: &HeadSpec, mut off: Option<&mut bool>, is_open: bool) -> HeadOutput {
        let mut out = HeadOutput::default();
        let id = s.id;
        // hovering the row fills nothing: the title brightens, each button of the header keeps its
        // own hover fill. A hidden switch (untouched, on) takes no clicks: switching it off would change nothing
        if let Some(c) = self.switch_cell.filter(|_| self.switch_look == Some(SwitchLook::Full)) {
            let r = ui.interact(c, id.with("switch"), egui::Sense::click());
            if r.clicked() {
                if let Some(o) = off.as_deref_mut() {
                    *o = !*o;
                    out.switched = true;
                }
            }
            self.buttons_hovered |= r.hovered();
            self.switch_resp = Some(r);
        }
        if let (Some(r), Some((auto, tip, state))) = (self.action_cell, s.auto) {
            let b = auto_chip_at(ui, r, id.with("head-action"), auto, state, tip);
            self.buttons_hovered |= b.hovered();
            // while an automatic setting is computed the click is ignored (the button shows why)
            out.action = b.clicked() && state != AutoChip::Busy;
        }
        if let (Some(r), Some((text, tip))) = (self.link_cell, s.link) {
            let b = ui.interact(r, id.with("head-link"), egui::Sense::click());
            let color = if b.hovered() { lr::TEXT_STRONG() } else { lr::BLUE_TEXT() };
            ui.painter().text(egui::pos2(r.right() - 4.0, r.center().y), egui::Align2::RIGHT_CENTER, text, egui::TextStyle::Small.resolve(ui.style()), color);
            lr::hover_tip(ui, &b, tip);
            self.buttons_hovered |= b.hovered();
            out.link = b.clicked();
        }
        if let (Some(r), Some((icon, tip))) = (self.plus_cell, s.plus) {
            let pid = id.with("head-plus");
            let b = ui.interact(r, pid, egui::Sense::click());
            lr::head_button_paint(ui.painter(), r, icon, b.hovered());
            lr::hover_tip(ui, &b, tip);
            self.buttons_hovered |= b.hovered();
            out.plus = Some(PlusButton { rect: r, id: pid, clicked: b.clicked() });
        }
        if let Some(r) = self.menu_rect {
            let (cmd, chosen, b) = menu(ui, r, id.with("menu"), &self.resp, s.title, self.menu, s.extra, self.hovered);
            self.buttons_hovered |= b.hovered();
            out.cmd = cmd;
            out.menu_entry = chosen;
            if let Some(card) = self.help_card {
                let edit_section = crate::paste::for_section(s.title).is_some();
                crate::help::card_at(ui, r, id.with("hilfe"), s.title, card, if edit_section { lr::SECTION_CONTROLS } else { "" });
            }
        }
        if self.menu_rect.is_none() && self.rect.width() >= HEAD_BUTTONS_MIN_W {
            // headers without the menu ⋮ (library, info): the right-click menu still offers the solo mode and the reset
            egui::Popup::context_menu(&self.resp).show(|ui| {
                crate::section_solo::menu_item(ui);
                if s.changed && lr::menu_item_icon_hint(ui, Icon::ArrowCounterClockwise, crate::tr("Zurücksetzen"), crate::tr("Doppelklick"), true) {
                    out.cmd = Some(HeadCmd::Reset);
                }
            });
        }
        // no grip: the whole header is what is dragged (re-sorted in its tray, moved into zones, detached onto the
        // photo; 1.8: every section). A short click opens/closes it; held and moved more than `drag::THRESHOLD` it is
        // dragged, so a click never moves it and a small tremble starts nothing. Switch, ⋯ and "Auto" keep their own
        // clicks.
        let draggable = s.dock.is_some() && !s.local;
        let click = if let (true, Some(key)) = (draggable, s.dock) {
            // the drag itself is one state machine for every header (`sections::drag`), stepped at the start of the
            // pass whether this header is drawn or not; the header only reports itself and a press on it, and takes
            // its click
            use crate::sections::{drag, interact};
            let held = drag::Held { tray: s.panel.to_string(), key: key.to_string(), source: if s.zone { drag::Source::Zone } else { drag::Source::Tray }, title: s.title.to_string(), head: self.rect };
            interact::head_seen(&held);
            let over = self.hovered && !self.buttons_hovered;
            if over && ui.input(|i| i.pointer.primary_pressed()) {
                if let Some(p) = ui.input(|i| i.pointer.press_origin()).or(ui.ctx().pointer_latest_pos()) {
                    // a press under the sticky copy of a header (this one cut at the top): its click is the copy's
                    let covered = crate::sticky::covers(ui.ctx(), p);
                    interact::press(held, p, covered);
                }
            }
            if over && !interact::running() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            interact::take_click(s.panel, key)
        } else {
            self.resp.clicked() && !self.buttons_hovered
        };
        // a click on the copy of this header that sticks to the top of the list counts like a click on it
        out.sticky_click = !click && crate::sticky::take_click(ui, id);
        let (alt, command) = ui.input(|i| (i.modifiers.alt, i.modifiers.command));
        out.gesture = gesture(GestureIn {
            click: click || out.sticky_click,
            double: self.resp.double_clicked(),
            buttons_hovered: self.buttons_hovered,
            alt,
            command,
            dock: s.dock.is_some(),
            changed: s.changed,
            open: is_open,
            solo_mode: crate::section_solo::on(),
        });
        out
    }

    /// Paint the header after its output was applied: title (`open` as it shows now), caret of the arrow variant,
    /// tooltip of a cut title, change dot (↺ while ⌥), "AUS", the "?" of headers without menu, the sticky copy and the
    /// switch. `gap`: the section is dragged or its copy glides into place (a calm gap, `settling`: the title hidden).
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, ui: &egui::Ui, s: &HeadSpec, open: bool, is_off: bool, ping: f32, dragged: bool, settling: bool) {
        let painter = ui.painter().clone();
        let rect = self.rect;
        let cy = rect.center().y;
        let id = s.id;
        let alt = ui.input(|i| i.modifiers.alt);
        let gap = dragged || settling;
        if gap {
            // the whole header gets a ground, a little wider than the content on the left
            painter.rect_filled(rect.with_min_x(rect.left() - 4.0), lr::RADIUS_INNER, lr::gray(0x1c));
        }
        let mut title_painter = painter.clone();
        if gap {
            title_painter.multiply_opacity(if settling { 0.0 } else { 0.35 });
        }
        let head_hot = self.hovered && !self.buttons_hovered;
        let (title_pos, title_w, cut) = paint_title(&title_painter, rect, s.title, open, self.lead, head_hot && !gap, self.reserve + if s.changed { 13.0 } else { 0.0 }, is_off || gap);
        if s.arrow {
            crate::sections::card::paint_arrow(&title_painter, rect, open, head_hot && !gap);
        }
        // over the title: the whole one when it is shortened (no tip on how to use the header)
        if cut {
            let tip = crate::tr(lr::section_title(s.title)).to_uppercase();
            let t = ui.interact(Rect::from_min_size(egui::pos2(title_pos.x, rect.top()), egui::vec2(title_w, rect.height())), id.with("title-tip"), egui::Sense::hover());
            lr::hover_tip(ui, &t, &tip);
        }
        // after the title: change dot, then the mark "AUS" when switched off, then (on hover) the "?"
        let mut after = title_pos.x + title_w + 8.0;
        if s.changed {
            if alt {
                // ⌥ held: the dot becomes ↺ in its place, ⌥-click on the header resets
                paint_reset_mark(&painter, after, cy, self.hovered);
            } else {
                paint_dot(&painter, after, cy, is_off);
            }
            self.dot_rect = Some(Rect::from_center_size(egui::pos2(after + 2.5, cy), egui::vec2(12.0, 16.0)));
            after += 13.0;
        }
        if is_off && after + 30.0 < rect.right() - self.reserve {
            after += paint_off_mark(&painter, after, cy, ping) + 6.0;
        }
        if let (false, Some(value)) = (open, s.value.filter(|v| !v.is_empty())) {
            self.paint_value(ui, s, value, after);
        }
        if let (false, Some(card)) = (self.with_menu, self.help_card) {
            let q = egui::pos2(after + 6.0, cy);
            if q.x + 10.0 < rect.right() - self.reserve {
                crate::help::question_mark(ui, q, id.with("hilfe"), self.hovered, s.title, "", card, "");
            }
        }
        {
            // the header sticks to the top of a long list (`sticky`): same look, without the header cells
            let owned = s.title.to_string();
            let (arrow, changed) = (s.arrow, s.changed);
            let lead_dx = self.lead - rect.left();
            // on a card the stuck copy spans the card (its ground covers the content scrolled under it)
            let pad = if s.card { crate::sections::card::PAD } else { 0.0 };
            crate::sticky::register(crate::sticky::RANK_SECTION, id, rect.expand2(egui::vec2(pad, 0.0)), move |p, bar, hovered| {
                let bar = bar.shrink2(egui::vec2(pad, 0.0));
                if arrow {
                    crate::sections::card::paint_arrow(p, bar, open, hovered);
                }
                let (pos, w, _) = paint_title(p, bar, &owned, open, bar.left() + lead_dx, hovered, 28.0 + if changed { 13.0 } else { 0.0 }, is_off);
                if changed {
                    paint_dot(p, pos.x + w + 8.0, bar.center().y, is_off);
                }
                if is_off {
                    paint_off_mark(p, pos.x + w + if changed { 21.0 } else { 8.0 }, bar.center().y, 0.0);
                }
            });
        }
        if let (Some(r), Some(c)) = (&self.switch_resp, self.switch_cell) {
            // the same switch as everywhere: light = active, dark = disabled; under the pointer its own hover fill
            let hot = r.hovered() || test_hover(s.title, "switch");
            if hot {
                painter.rect_filled(c.expand2(egui::vec2(3.0, 3.0)), lr::RADIUS_INNER, lr::HOVER_FILL());
            }
            lr::switch_paint(&painter, Rect::from_center_size(c.center(), lr::SWITCH_SIZE), if is_off { 0.0 } else { 1.0 }, hot, true);
            lr::hover_tip(ui, r, if is_off { crate::tr("Abschnitt einschalten") } else { crate::tr("Abschnitt vorübergehend ausschalten") });
        }
    }

    /// The current value of a closed section, dimmed and right-aligned left of the header cells. The title keeps its
    /// room (`after` is where it and its marks end); the value is cut with an ellipsis, its tooltip has the whole text.
    fn paint_value(&self, ui: &egui::Ui, s: &HeadSpec, value: &str, after: f32) {
        let right = self.rect.right() - self.reserve;
        let room = right - (after + VALUE_GAP);
        if room < VALUE_MIN_W {
            return;
        }
        let font = egui::TextStyle::Small.resolve(ui.style());
        let mut job = egui::text::LayoutJob::default();
        job.append(value, 0.0, egui::TextFormat { font_id: font, color: lr::TEXT_DIM(), ..Default::default() });
        job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let galley = ui.painter().layout_job(job);
        let cut = galley.rows.first().is_some_and(|r| r.row.glyphs.len() < value.chars().count());
        let w = galley.size().x;
        let pos = egui::pos2(right - w, self.rect.center().y - galley.size().y / 2.0);
        let area = Rect::from_min_size(pos, egui::vec2(w, galley.size().y)).expand2(egui::vec2(2.0, 4.0));
        ui.painter().galley(pos, galley, lr::TEXT_DIM());
        if cut {
            let r = ui.interact(area, s.id.with("head-value"), egui::Sense::hover());
            lr::hover_tip(ui, &r, value);
        }
    }

    /// Is the change dot under the pointer? Then the names of the changed sliders are collected while the body is drawn
    /// ([`changed_note`]) and shown by [`Head::changed_tip`].
    pub fn collect_changed(&self, ui: &egui::Ui) -> bool {
        let hot = self.dot_rect.is_some_and(|r| ui.rect_contains_pointer(r));
        if hot {
            CHANGED_NAMES.with(|c| *c.borrow_mut() = Some(Vec::new()));
        }
        hot
    }

    /// The tooltip of the change dot with the names collected (after the body was drawn).
    pub fn changed_tip(&self, ui: &egui::Ui, id: egui::Id) {
        let names = CHANGED_NAMES.with(|c| c.borrow_mut().take()).unwrap_or_default();
        if let Some(r) = self.dot_rect {
            let dot = ui.interact(r, id.with("changed-dot"), egui::Sense::hover());
            lr::hover_tip(ui, &dot, &changed_tip(&names));
        }
    }
}

// --- the header of a floating field ----------------------------------------------------------------

/// Input of [`field_row`].
pub struct FieldSpec<'a> {
    pub title: &'a str,
    pub id: egui::Id,
    pub panel: &'a str,
    pub key: &'a str,
    pub changed: bool,
    pub collapsed: bool,
    /// its place on the photo when it is pressed (`sections::drag::Source::Field`)
    pub pos: egui::Pos2,
    pub width: f32,
    pub extra: MenuExtra<'a>,
}

/// The header of a floating field: title, change dot, "AUS", switch, menu ⋯ and collapse button; pressed, clicked and
/// dragged like a header in the panel (`sections::drag`). Returns the output (a click or the collapse button: toggle;
/// "Zurück in die Leiste": [`HeadCmd::Redock`]; reset) and whether it is switched off now.
pub fn field_row(ui: &mut egui::Ui, s: &FieldSpec, mut off: Option<&mut bool>) -> (HeadOutput, bool) {
    let id = s.id;
    let mut out = HeadOutput::default();
    let (head, head_resp) = ui.allocate_exact_size(egui::vec2(s.width, crate::section_dock::FLOAT_HEAD_H), egui::Sense::click_and_drag());
    let cy = head.center().y;
    let mut right = head.right() - 6.0;
    let mut cell = |w: f32| {
        right -= w;
        Rect::from_min_size(egui::pos2(right, cy - HEAD_CELL / 2.0), egui::vec2(w, HEAD_CELL))
    };
    let collapse_rect = cell(HEAD_CELL);
    let menu_rect = cell(HEAD_CELL);
    let look = switch_look(s.changed, off.as_deref().copied());
    let switch_cell = look.map(|_| {
        let c = cell(lr::SWITCH_CELL.x + 2.0);
        Rect::from_min_size(egui::pos2(c.left(), cy - lr::SWITCH_CELL.y / 2.0), lr::SWITCH_CELL)
    });
    let reserve = head.right() - right + 4.0;
    let c = head_button(ui, collapse_rect, id.with("collapse"), if s.collapsed { Icon::CaretRight } else { Icon::CaretDown }, false, if s.collapsed { crate::tr("Ausklappen") } else { crate::tr("Einklappen") });
    let mut toggle = c.clicked();
    let help_card = crate::help::for_section(s.title);
    let m = HeadMenu {
        floating: true,
        paste: crate::paste::for_section(s.title).is_some(),
        changed: s.changed,
        help: help_card.is_some(),
        layout: crate::panel_zones::movable(s.panel),
        resettable: true,
        ..HeadMenu::default()
    };
    let shown = ui.rect_contains_pointer(head);
    let (cmd, chosen, r) = menu(ui, menu_rect, id.with("menu"), &head_resp, s.title, m, s.extra, shown);
    out.cmd = cmd;
    out.menu_entry = chosen;
    if let Some(card) = help_card {
        crate::help::card_at(ui, menu_rect, id.with("hilfe"), s.title, card, lr::SECTION_CONTROLS);
    }
    let reset = head_resp.double_clicked() && s.changed;
    let mut busy = c.hovered() || r.hovered();
    if let (Some(sc), Some(SwitchLook::Full)) = (switch_cell, look) {
        let sw = ui.interact(sc, id.with("switch"), egui::Sense::click());
        if sw.clicked() {
            if let Some(o) = off.as_deref_mut() {
                *o = !*o;
                out.switched = true;
            }
        }
        let is_off = off.as_deref().copied().unwrap_or(false);
        lr::switch_paint(ui.painter(), Rect::from_center_size(sc.center(), lr::SWITCH_SIZE), if is_off { 0.0 } else { 1.0 }, sw.hovered(), true);
        lr::hover_tip(ui, &sw, if is_off { crate::tr("Abschnitt einschalten") } else { crate::tr("Abschnitt vorübergehend ausschalten") });
        busy |= sw.hovered();
    }
    let is_off = off.as_deref().copied().unwrap_or(false);
    // pressed, clicked and dragged like a header in the panel (`sections::drag`): a click opens/closes the field, a
    // drag moves it on the photo, into a zone or back into its tray
    {
        use crate::sections::{drag, interact};
        let held = drag::Held { tray: s.panel.to_string(), key: s.key.to_string(), source: drag::Source::Field { start: s.pos }, title: s.title.to_string(), head };
        interact::head_seen(&held);
        let over = ui.rect_contains_pointer(head) && !busy;
        if over && ui.input(|i| i.pointer.primary_pressed()) {
            if let Some(p) = ui.input(|i| i.pointer.press_origin()).or(ui.ctx().pointer_latest_pos()) {
                interact::press(held, p, false);
            }
        }
        if over && !interact::running() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if interact::take_click(s.panel, s.key) {
            toggle = true;
        }
    }
    let p = ui.painter();
    let col = if is_off { lr::DIMMED() } else { lr::TEXT_STRONG() };
    let galley = lr::caps(p, lr::section_title(s.title), lr::semibold(lr::UI_SIZE), col);
    // like a section card (sections/card.rs): the title as far in as the content
    let tp = egui::pos2(head.left() + crate::sections::card::PAD, cy - galley.size().y / 2.0);
    let tw = galley.size().x.min((head.right() - tp.x - reserve).max(0.0));
    p.with_clip_rect(head.with_max_x(head.right() - reserve)).galley(tp, galley, col);
    let mut after = tp.x + tw + 6.0;
    if s.changed {
        paint_dot(p, after, cy, is_off);
        after += 11.0;
    }
    if is_off && after + 30.0 < head.right() - reserve {
        paint_off_mark(p, after, cy, off_ping(ui, id.with("off-ping"), true));
    }
    out.gesture = Gesture { reset: reset || cmd == Some(HeadCmd::Reset), open: toggle.then_some(s.collapsed), ..Gesture::default() };
    (out, is_off)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every combination of the inputs of a header gesture (2⁹ = 512): what it does follows the rules of the header
    /// (table test, no egui).
    #[test]
    fn every_header_gesture() {
        let mut n = 0;
        for bits in 0u32..512 {
            let b = |i: u32| bits & (1 << i) != 0;
            let g = GestureIn { click: b(0), double: b(1), buttons_hovered: b(2), alt: b(3), command: b(4), dock: b(5), changed: b(6), open: b(7), solo_mode: b(8) };
            let o = gesture(g);
            let all = g.dock && g.command;
            // nothing without a click, except the double click's reset
            if !g.click {
                assert_eq!(o.open, None, "{g:?}");
                assert!(!o.all && !o.solo, "{g:?}");
            }
            // a reset only on a changed section: double click beside the buttons or ⌥-click (not with ⌘ on a tray)
            assert_eq!(o.reset, g.changed && (g.double && !g.buttons_hovered || g.click && g.alt && !all), "{g:?}");
            if g.click {
                if g.alt && g.changed && !all {
                    // ⌥-click resets, the section stays as it is
                    assert_eq!(o.open, None, "{g:?}");
                } else {
                    // a click turns it over
                    assert_eq!(o.open, Some(!g.open), "{g:?}");
                    // ⌘ on a tray's section: the whole group, never solo
                    assert_eq!(o.all, all, "{g:?}");
                    // solo only when opening in solo mode without ⌘
                    assert_eq!(o.solo, !g.open && !all && g.solo_mode, "{g:?}");
                }
            }
            n += 1;
        }
        assert_eq!(n, 512);
    }

    /// Issue #42 follow-up: while an automatic setting is computed the "Auto" button keeps its place, shows a spinner
    /// instead of its symbol and a click does nothing; otherwise the click goes through.
    #[test]
    fn busy_auto_button_ignores_the_click_visibly() {
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 40.0));
        let at = egui::pos2(20.0, 14.0);
        for (state, want) in [(AutoChip::Busy, false), (AutoChip::Off, true)] {
            let mut clicked = false;
            let mut rect = Rect::NOTHING;
            for (t, events) in [
                (0.0, vec![egui::Event::PointerMoved(at)]),
                (0.1, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]),
                (0.15, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]),
            ] {
                crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(screen), time: Some(t), events, ..Default::default() }, |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        ui.horizontal(|ui| {
                            let start = ui.cursor().min;
                            clicked |= crate::crop_panel_ui::auto_in_heading(ui, Auto::Tone, state, "Tonwert automatisch");
                            rect = Rect::from_min_size(start, egui::vec2(crate::crop_panel_ui::AUTO_W, 1.0));
                        });
                    });
                });
            }
            assert_eq!(clicked, want, "{state:?}");
            assert_eq!(rect.width(), crate::crop_panel_ui::AUTO_W, "same place in every state");
        }
    }

    #[test]
    fn switch_has_three_states() {
        // untouched and on: hidden, its place kept; changed or off: shown (a switch
        // that vanished after "reset" left the section off with no way back)
        assert_eq!(switch_look(false, Some(false)), Some(SwitchLook::Hidden));
        assert_eq!(switch_look(true, Some(false)), Some(SwitchLook::Full));
        assert_eq!(switch_look(false, Some(true)), Some(SwitchLook::Full));
        assert_eq!(switch_look(true, Some(true)), Some(SwitchLook::Full));
        assert_eq!(switch_look(true, None), None);
    }
}
