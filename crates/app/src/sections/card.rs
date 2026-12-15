//! Sections as cards (1.8, user 02.12.2026): every section of a tool tray is a card of its own – [`lr::PANEL`], corners
//! rounded by [`Look::radius`] – lying on the window's ground ([`lr::IMAGE_BG`]); between two cards and between the
//! cards and the panel's edges the ground shows through, [`Look::gap`] wide. The panels of the trays have no ground of
//! their own any more.
//!
//! - **Column** ([`column`]): wraps the content of a tray's scroll area. The content stands [`PAD`] inside the cards'
//!   edges; whatever is drawn there that is not a section (the histogram block, the look row, a tool's own controls,
//!   a hint) gets a card of its own, so nothing lies on the bare ground ("loose" content, closed before the next
//!   section and at the end; [`split`] closes it earlier).
//! - **Section cards**: `sections::api` paints the card behind a section of a tray or of a zone
//!   ([`begin`], [`end`]): header and body, no extra room above the title (the header row centres it), a little below
//!   the last control.
//! - **Single cards** ([`card`]) for blocks outside a scroll area (the pinned histogram, the footer of Print).
//! - **Arrows** ([`arrows`]): optionally a small caret ▸/▾ left in the header, the title and the content one column
//!   further in (Settings → Interface, `sectionArrows`; test switch `GRAINEO_SECTION_ARROWS=0|1`).
//!
//! A card's ground is a placeholder shape added before its content and filled in afterwards (as `egui::Frame` does),
//! painted at full opacity even in a disabled tray, nothing in an invisible one.

use std::cell::RefCell;

use eframe::egui;
use egui::{Rect, Ui};

use crate::lr;

/// Content inset from a card's left and right edge (and the room above loose content).
pub const PAD: f32 = 10.0;
/// Height of a section header on a card: the title stands in its middle with about [`PAD`] of air above its capitals,
/// as much as on the left.
pub const HEAD_H: f32 = 30.0;
/// Room below the last control of a card (section body and loose content).
pub const BOTTOM: f32 = 9.0;
/// Width of the caret column of the arrow variant: the caret at the content's edge, the title and the body after it.
pub const ARROW_COL: f32 = 12.0;
/// Glyph size of that caret (Phosphor, drawn about 6 pt high: no taller than the title's capitals).
const ARROW_GLYPH: f32 = 9.0;

/// Look of the cards: `gap` between two cards and to the panel's edges (points), `radius` of their corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub gap: f32,
    pub radius: f32,
}

/// The chosen look (user 02.12.2026: a clearly visible gap all around, corners slightly rounded).
pub const LOOK: Look = Look { gap: 4.0, radius: 4.0 };

/// The look of the cards: [`LOOK`], or for comparisons the test switch (own data folder only)
/// `GRAINEO_SECTION_CARD="gap=<pt>,round=0|1"`.
pub fn look() -> Look {
    static L: std::sync::OnceLock<Look> = std::sync::OnceLock::new();
    *L.get_or_init(|| {
        let mut l = LOOK;
        if let Some(v) = super::test_hooks::var("GRAINEO_SECTION_CARD") {
            for part in v.split(',') {
                match part.trim().split_once('=') {
                    Some(("gap", v)) => l.gap = v.trim().parse::<f32>().unwrap_or(l.gap).clamp(0.0, 12.0),
                    Some(("round", v)) if v.trim() == "0" => l.radius = 0.0,
                    _ => {}
                }
            }
        }
        l
    })
}

/// Gap between two cards and to the panel's edges.
pub fn gap() -> f32 {
    look().gap
}

/// Height a section's slot takes in a tray while a dragged section would go there: its header card and the gap.
pub fn slot_gap() -> f32 {
    HEAD_H + gap()
}

// ─────────────────────────────────────────────────────────── arrows

/// Do the section headers show a caret ▸/▾ with title and content one column further in? Default on (user
/// 02.12.2026); a stored choice (also "off") is kept (the model, `sections::runtime`; test switch
/// `GRAINEO_SECTION_ARROWS=0|1`).
pub fn arrows() -> bool {
    crate::sections::runtime::arrows()
}

/// Switch the arrows on or off and keep the choice.
pub fn set_arrows(on: bool) {
    crate::sections::runtime::set_arrows(on);
}

/// The caret of the arrow variant at the left of a header row `rect`: ▸ closed, ▾ open, [`lr::TEXT_DIM`] (brighter
/// under the pointer).
/// Its visible ink starts exactly at the content edge `rect.left()` (as the caret of a fold row, [`lr::paint_fold_caret`]);
/// the title keeps its place one [`ARROW_COL`] further in, over the body.
pub fn paint_arrow(painter: &egui::Painter, rect: Rect, open: bool, hovered: bool) {
    let icon = if open { lr::Icon::CaretDown } else { lr::Icon::CaretRight };
    lr::paint_icon_flush_left(painter, rect.left(), rect.center().y, ARROW_GLYPH, icon, if hovered { lr::TEXT() } else { lr::TEXT_DIM() });
}

// ─────────────────────────────────────────────────────────── painting

/// The ground of a card at `rect`.
fn shape(rect: Rect) -> egui::Shape {
    let r = look().radius.min(rect.height() / 2.0).max(0.0);
    egui::Shape::rect_filled(rect, egui::CornerRadius::same(r.round() as u8), lr::PANEL())
}

/// A painter for card grounds on `ui`'s layer: full opacity also in a disabled Ui (the tray of a photo still loading
/// keeps its cards, only the controls are dimmed), clipped to `clip`. `None` in an invisible Ui.
fn ground_painter(ui: &Ui, clip: Rect) -> Option<egui::Painter> {
    ui.is_visible().then(|| egui::Painter::new(ui.ctx().clone(), ui.layer_id(), clip))
}

/// Move the cursor of `ui` to `y` (the next widget starts there), also upwards.
fn cursor_to(ui: &mut Ui, y: f32) {
    let x = ui.max_rect().left();
    let s = ui.spacing().item_spacing.y;
    ui.advance_cursor_after_rect(Rect::from_min_max(egui::pos2(x, y - s), egui::pos2(x, y - s)));
}

/// Test hook (own data folder only): `GRAINEO_CARD_TRACE=1` writes every card of a column to stderr
/// (`card <kind> <top> <bottom>`), to measure the gaps between them.
fn trace(kind: &str, rect: Rect) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| super::test_hooks::on("GRAINEO_CARD_TRACE")) {
        eprintln!("card {kind} {:.1} {:.1}", rect.top(), rect.bottom());
    }
}

// ─────────────────────────────────────────────────────────── columns

/// Loose content being collected: where its card begins and the placeholder of its ground.
#[derive(Clone, Copy)]
struct Loose {
    y: f32,
    idx: egui::layers::ShapeIdx,
}

struct Column {
    /// the cards' left and right edge
    left: f32,
    right: f32,
    /// clip of the column (the scroll area's view)
    clip: Rect,
    loose: Option<Loose>,
    /// lower edge of the last card
    bottom: Option<f32>,
    /// the cards drawn (their grounds, in drawing order – not the order on screen: `section_dock` draws the sections
    /// in code order into their slots)
    cards: Vec<Rect>,
    /// the tray drawn in it (`section_dock::scope`, the first one), for the drop line of the fill
    tray: Option<String>,
}

thread_local!(static COLUMNS: RefCell<Vec<Column>> = const { RefCell::new(Vec::new()) });

fn with<R>(f: impl FnOnce(&mut Column) -> R) -> Option<R> {
    COLUMNS.with(|c| c.borrow_mut().last_mut().map(f))
}

/// Is a column being drawn and is the next section one of its cards (not inside another section, whose card it is
/// part of: `sections::context`)?
pub fn active() -> bool {
    COLUMNS.with(|c| !c.borrow().is_empty()) && super::context::in_column()
}

/// The content of a tray's scroll area as cards: `ui`'s available width is the cards' width, the content stands
/// [`PAD`] inside it. Returns what `add` returns; allocates the height down to the last card.
pub fn column<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    column_with(ui, false, add)
}

/// [`column`] for the trays of the right panel (user, 03.12.2026): when the content ends above the bottom of the
/// visible room, an empty fill follows one gap below the last card down to the bottom ([`fill_rect`]), so the tray
/// ends without a black rest. It is no section: quieter than a card ([`lr::CARD_REST`]), no header, nothing to click
/// or drag; while a section is dragged over it, it is the drop target "at the end" (a line at its top, the drop itself
/// is `section_dock`'s: below the last slot means the end). The cards keep their natural height (a collapsed one is
/// only its header). Content taller than the room gets no fill and scrolls. Only painted: the content's height (and
/// so the scroll range) stays.
///
/// 1.8.0-test.7 drew the last card longer instead – but "last" was the card drawn last, and `section_dock` draws the
/// sections in code order into slots of the user's order: a section moved up (Details above Tone …) was drawn last,
/// and its ground, painted over everything below it, hid all sections after it in the tray.
pub fn column_filled<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    column_with(ui, true, add)
}

fn column_with<R>(ui: &mut Ui, fill: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let outer = ui.available_rect_before_wrap();
    let inner = Rect::from_min_max(egui::pos2(outer.left() + PAD, outer.top()), egui::pos2((outer.right() - PAD).max(outer.left() + PAD), outer.bottom()));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    let clip = child.clip_rect();
    COLUMNS.with(|c| c.borrow_mut().push(Column { left: outer.left(), right: outer.right(), clip, loose: None, bottom: None, cards: Vec::new(), tray: None }));
    let r = super::context::column(|| {
        open_loose(&mut child);
        let r = add(&mut child);
        close_loose(&mut child);
        r
    });
    // where the next card would begin: one gap below the last card, further down while a gap opens at the end of a
    // tray for a dragged section (`section_dock::finish` moved the cursor past it)
    let next = child.cursor().top();
    let col = COLUMNS.with(|c| c.borrow_mut().pop());
    if let Some(c) = col.as_ref().filter(|_| fill) {
        let top = c.bottom.map_or(outer.top(), |b| (b + gap()).max(next));
        let rest = fill_rect(c.left, c.right, top, clip.bottom());
        if let (Some(r), Some(p)) = (rest, ground_painter(ui, clip)) {
            p.add(rest_shape(r));
            if c.tray.as_deref().is_some_and(crate::section_dock::drops_at_end) {
                // the drop line: the dragged section goes in at the end, right above the fill
                p.hline(r.x_range().shrink(look().radius), r.top() + 1.0, egui::Stroke::new(2.0, lr::TEXT_STRONG()));
            }
        }
        crate::section_order_trace::fill(c.tray.as_deref().unwrap_or("-"), rest);
        note_for_test(c, rest);
    }
    let h = col.and_then(|c| c.bottom).map_or(0.0, |b| (b - outer.top()).max(0.0));
    ui.allocate_exact_size(egui::vec2(outer.width(), h), egui::Sense::hover());
    r
}

/// Lowest height of the fill: less room below the last card stays bare ground (a sliver would look like a fault).
pub const FILL_MIN: f32 = 2.0 * LOOK.radius + 2.0;

/// The empty fill of a column from `left` to `right`: from `top` (one gap below the last card) down to `bottom` (the
/// visible room's lower edge); `None` when the content reaches that far (it scrolls) or the rest is too low.
pub fn fill_rect(left: f32, right: f32, top: f32, bottom: f32) -> Option<Rect> {
    (bottom.is_finite() && top.is_finite() && bottom - top >= FILL_MIN).then(|| Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom)))
}

/// The ground of the fill at `rect`: like a card, quieter.
fn rest_shape(rect: Rect) -> egui::Shape {
    let r = look().radius.min(rect.height() / 2.0).max(0.0);
    egui::Shape::rect_filled(rect, egui::CornerRadius::same(r.round() as u8), lr::CARD_REST())
}

/// The tray drawn in the current column (`section_dock::scope`; the first one counts).
pub fn set_tray(panel: &str) {
    with(|c| {
        if c.tray.is_none() {
            c.tray = Some(panel.to_string());
        }
    });
}

thread_local!(static LAST_FILLED: RefCell<std::collections::HashMap<String, (Vec<Rect>, Option<Rect>)>> = RefCell::new(Default::default()));

/// Remember the cards and the fill of a filled column per tray (tests).
fn note_for_test(c: &Column, fill: Option<Rect>) {
    if cfg!(test) {
        LAST_FILLED.with(|l| l.borrow_mut().insert(c.tray.clone().unwrap_or_default(), (c.cards.clone(), fill)));
    }
}

/// The card grounds (drawing order) and the fill of the filled column of tray `panel` in the last frame (tests).
#[cfg(test)]
pub fn filled_for_test(panel: &str) -> Option<(Vec<Rect>, Option<Rect>)> {
    LAST_FILLED.with(|l| l.borrow().get(panel).cloned())
}

/// Content of a tray's scroll area `outer_w` wide: as wide as with its scroll bar shown, whether it is shown or not.
/// The bar's band ([`lr::SCROLL_BAND`]) is allocated only while the bar shows; content whose height follows its width
/// (the photo of Info, wrapped text) would otherwise switch the bar on and off every frame when its height lies
/// right at the view's (the whole tray trembled, user 02.12.2026).
pub fn steady_width(ui: &mut Ui, outer_w: f32) {
    ui.set_max_width(ui.available_width().min((outer_w - lr::SCROLL_BAND).max(0.0)));
}

/// Start collecting loose content at the cursor: a placeholder for its card, room above it.
pub fn open_loose(ui: &mut Ui) {
    if !active() {
        return;
    }
    let y = ui.cursor().top();
    let idx = ui.painter().add(egui::Shape::Noop);
    with(|c| c.loose = Some(Loose { y, idx }));
    ui.add_space(PAD);
}

/// End the loose content at the cursor: when something was drawn, its card is painted and the cursor moves one gap
/// below it; otherwise the cursor goes back to where it was opened.
pub fn close_loose(ui: &mut Ui) {
    let Some(Some((loose, left, right, clip))) = with(|c| c.loose.take().map(|l| (l, c.left, c.right, c.clip))) else { return };
    let y = ui.cursor().top();
    // drawn something: the cursor moved past the room above it and shapes were added on this layer
    let mark = ui.painter().add(egui::Shape::Noop);
    if y > loose.y + PAD + 0.5 && mark.0 > loose.idx.0 + 1 {
        let bottom = y - ui.spacing().item_spacing.y + BOTTOM;
        let rect = Rect::from_min_max(egui::pos2(left, loose.y), egui::pos2(right, bottom));
        if let Some(p) = ground_painter(ui, clip) {
            p.set(loose.idx, shape(rect));
        }
        with(|c| {
            c.bottom = Some(c.bottom.map_or(bottom, |b| b.max(bottom)));
            c.cards.push(rect);
        });
        trace("loose", rect);
        cursor_to(ui, bottom + gap());
    } else {
        cursor_to(ui, loose.y);
    }
}

/// Close the loose content drawn so far into a card of its own and start a new one (the histogram block and the look
/// row of Edit are two cards).
pub fn split(ui: &mut Ui) {
    if active() {
        close_loose(ui);
        open_loose(ui);
    }
}

/// The ground of a section card being drawn: its placeholder, its top, and how far it has faded (a dragged section).
#[derive(Clone, Copy)]
pub struct Card {
    idx: egui::layers::ShapeIdx,
    top: f32,
    in_column: bool,
}

/// A section card begins at the cursor of `ui`; `in_column`: drawn in the column of its tray (else in a zone).
pub fn begin(ui: &mut Ui, in_column: bool) -> Card {
    Card { idx: ui.painter().add(egui::Shape::Noop), top: ui.cursor().top(), in_column }
}

/// The section card `c` ends at the cursor (after its header, or its body): its ground is painted across `ui`'s width
/// widened by [`PAD`] on both sides, `opacity` for a section fading while dragged; the next card starts one gap below.
/// Returns the card's rectangle.
pub fn end(ui: &mut Ui, c: Card, opacity: f32) -> Rect {
    let bottom = ui.cursor().top() - ui.spacing().item_spacing.y;
    let m = ui.max_rect();
    let rect = Rect::from_min_max(egui::pos2(m.left() - PAD, c.top), egui::pos2(m.right() + PAD, bottom.max(c.top)));
    // a section in a column paints within the column's clip (its own Ui may be clipped to the content's width);
    // elsewhere (a zone) within its Ui's clip widened by the padding
    let clip = with(|col| col.clip).filter(|_| c.in_column).unwrap_or_else(|| ui.clip_rect().expand2(egui::vec2(PAD, 0.0)));
    if let Some(mut p) = ground_painter(ui, clip) {
        p.set_opacity(opacity);
        p.set(c.idx, shape(rect));
    }
    // in a column the next card starts one gap below; a section of a zone stands in a Ui of its own (the zone keeps the
    // gap between its sections)
    if c.in_column {
        trace("section", rect);
        with(|col| {
            col.bottom = Some(col.bottom.map_or(rect.bottom(), |b| b.max(rect.bottom())));
            col.cards.push(rect);
        });
        cursor_to(ui, rect.bottom() + gap());
    }
    rect
}

/// A single card around `add` (outside a column: the pinned histogram, a footer): the content [`PAD`] inside, room
/// above and below, one gap after it. `ui`'s available width is the card's width.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let outer = ui.available_rect_before_wrap();
    let idx = ui.painter().add(egui::Shape::Noop);
    let inner = Rect::from_min_max(egui::pos2(outer.left() + PAD, outer.top() + PAD), egui::pos2((outer.right() - PAD).max(outer.left() + PAD), outer.bottom()));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    let r = add(&mut child);
    let bottom = child.min_rect().bottom().max(inner.top()) + BOTTOM;
    let rect = Rect::from_min_max(outer.min, egui::pos2(outer.right(), bottom));
    if let Some(p) = ground_painter(ui, ui.clip_rect()) {
        p.set(idx, shape(rect));
    }
    ui.allocate_exact_size(egui::vec2(outer.width(), rect.height()), egui::Sense::hover());
    cursor_to(ui, rect.bottom() + gap());
    r
}

/// A tool's own section as a card of the column of cards it is drawn in ([`column`], [`column_filled`]), like the
/// sections of the Edit panel: its own ground, one gap to the next, header with arrow, title and menu ⋯. `open` is its
/// start state, `changed` puts the change dot on it (reset by double click, ⌥-click or the menu); returns whether it was
/// reset. The parts of the area fächer (`area_tray`).
pub fn local_section_card(ui: &mut Ui, salt: &str, title: &str, open: bool, changed: bool, add: impl FnOnce(&mut Ui)) -> bool {
    crate::sections::Section::local(salt, title).default_open(open).changed(changed).card().show(ui, add).reset
}

thread_local!(static LOCAL_FLAT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// Is a tool's own section drawn now a flush part of a full-height card? (No fach draws one any more since 1.9.4: always false.)
pub fn local_flat() -> bool {
    LOCAL_FLAT.with(|c| c.get())
}

/// `add` with the content [`PAD`] in from both sides of `ui`'s available width (a tray's header on the window's
/// ground, flush with the titles of its cards).
pub fn inset<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let a = ui.available_rect_before_wrap();
    let r = Rect::from_min_max(egui::pos2(a.left() + PAD, a.top()), egui::pos2((a.right() - PAD).max(a.left() + PAD), a.bottom()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::top_down(egui::Align::Min)), add).inner
}

/// The ground behind a section header drawn without its tray (the placeholder of a moved section, `panel_zones`):
/// a collapsed card around the header row `head`.
pub fn paint_placeholder(painter: &egui::Painter, head: Rect) {
    painter.add(shape(head.expand2(egui::vec2(PAD, 0.0))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fill_takes_the_rest_below_the_last_card() {
        let r = fill_rect(0.0, 300.0, 304.0, 800.0).expect("room below the content");
        assert_eq!((r.top(), r.bottom(), r.left(), r.right()), (304.0, 800.0, 0.0, 300.0));
        assert_eq!(fill_rect(0.0, 300.0, 804.0, 800.0), None, "content down to the bottom: it scrolls, no fill");
        assert_eq!(fill_rect(0.0, 300.0, 795.0, 800.0), None, "a sliver stays bare ground");
        assert_eq!(fill_rect(0.0, 300.0, 300.0, f32::INFINITY), None);
    }


    const TRAY: &str = "test-cards";
    const TITLES: [&str; 5] = ["Erster", "Zweiter", "Dritter", "Vierter", "Fünfter"];

    /// One frame of a tray of five collapsed sections in a column of cards, at `t` seconds with `events`.
    fn frame(ctx: &egui::Context, t: f64, events: Vec<egui::Event>) -> egui::FullOutput {
        let input = egui::RawInput { time: Some(t), screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 600.0))), events, ..Default::default() };
        crate::ui_test::run(ctx, input, |ui| {
            column(ui, |ui| {
                ui.label("lose");
                crate::section_dock::scope(ui, TRAY, |ui| {
                    let mut tray = crate::sections::dispatch::Tray::<()>::new();
                    for t in TITLES {
                        tray.add(t, move |ui, _| {
                            crate::sections::Section::new(t).default_open(false).show(ui, |ui| {
                                ui.label("x");
                            });
                        });
                    }
                    tray.run(ui, &mut ());
                })
            });
        })
    }

    /// Centre of the header of the `i`-th section shown (from the slots of the last frame).
    fn head(i: usize) -> egui::Pos2 {
        let keys = crate::sections::geometry::shown_order(TRAY);
        let k = &keys[i];
        let y = crate::sections::geometry::slot_top(TRAY, k).expect("slot");
        egui::pos2(120.0, y + HEAD_H / 2.0)
    }

    /// 1.8.0-test.4: a header held and moved back and forth over several places lost its copy and could not be let go
    /// (the section was drawn in another Ui while its card closed, the press was kept under that Ui's id). Here the drag
    /// must stay alive every frame and the drop must move the section.
    #[test]
    fn dragging_a_header_back_and_forth_over_several_places_drops_it() {
        let ctx = egui::Context::default();
        let mut t = 0.0;
        for _ in 0..4 {
            frame(&ctx, t, vec![]);
            t += 0.05;
        }
        let first = crate::sections::geometry::shown_order(TRAY)[0].clone();
        let start = head(0);
        frame(&ctx, t, vec![egui::Event::PointerMoved(start), egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }]);
        t += 0.05;
        // back and forth over several places, a few frames each (the cards close and open meanwhile)
        let step = HEAD_H + gap();
        for dy in [10.0, 3.0 * step, 1.0 * step, 4.0 * step, 0.5 * step, 2.5 * step] {
            for _ in 0..6 {
                let p = start + egui::vec2(0.0, dy);
                frame(&ctx, t, vec![egui::Event::PointerMoved(p)]);
                t += 0.05;
                assert!(crate::sections::interact::is_dragging(TRAY, &first), "the drag was lost at {dy}");
            }
        }
        let end = start + egui::vec2(0.0, 2.5 * step);
        // the gap shown while held (judged on what is drawn, the open gap included: coming from half a place down it
        // stays above the fourth section, the pointer lies in it)
        let (_, _, shown_gap) = crate::section_dock::tray_for_test(TRAY);
        let others: Vec<String> = crate::sections::geometry::shown_order(TRAY).into_iter().filter(|k| *k != first).collect();
        let want = shown_gap.clone().expect("a gap while held").map_or(others.len(), |b| others.iter().position(|k| *k == b).unwrap());
        frame(&ctx, t, vec![egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }]);
        for _ in 0..6 {
            t += 0.05;
            frame(&ctx, t, vec![]);
        }
        assert!(!crate::sections::interact::is_dragging(TRAY, &first), "the drag still runs after letting go");
        let order = crate::sections::geometry::shown_order(TRAY);
        assert_ne!(order[0], first, "the section did not move: {order:?}");
        // where the gap showed it, two or three places down (its own card closed while held)
        assert!((2..=3).contains(&want), "gap {shown_gap:?}");
        assert_eq!(order.iter().position(|k| *k == first), Some(want), "dropped elsewhere than the gap showed: {order:?}");
    }

    /// The cards of a column: one for the loose content above the sections and one per section, a gap apart, none
    /// overlapping.
    #[test]
    fn a_column_gives_every_section_and_the_loose_content_a_card() {
        let ctx = egui::Context::default();
        let mut out = None;
        for i in 0..3 {
            out = Some(frame(&ctx, i as f64 * 0.05, vec![]));
        }
        let cards: Vec<Rect> = out
            .unwrap()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == lr::PANEL() => Some(r.rect),
                _ => None,
            })
            .collect();
        assert_eq!(cards.len(), 6, "cards: {cards:?}");
        let mut sorted = cards.clone();
        sorted.sort_by(|a, b| a.top().total_cmp(&b.top()));
        for w in sorted.windows(2) {
            let between = w[1].top() - w[0].bottom();
            assert!((between - gap()).abs() < 0.6, "gap {between} between {:?} and {:?}", w[0], w[1]);
        }
        // a collapsed section: a flat card, the header row only
        assert!((sorted[1].height() - HEAD_H).abs() < 0.6, "collapsed card {:?}", sorted[1]);
    }

    /// Grounds of the cards in `out`, top to bottom.
    fn cards_of(out: &egui::FullOutput) -> Vec<Rect> {
        let mut cards: Vec<Rect> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == lr::PANEL() => Some(r.rect),
                _ => None,
            })
            .collect();
        cards.sort_by(|a, b| a.top().total_cmp(&b.top()));
        cards
    }

    /// test.5: the section drawn last in the code, shown higher up (re-sorted), took the room above the loose content
    /// after it into its height, so the card below it lay 14 instead of 4 pt further down. Every gap is one gap, with
    /// that section closed and open.
    #[test]
    fn a_section_drawn_last_but_shown_first_keeps_one_gap_below_it() {
        const SORTED: &str = "test-cards-sorted";
        crate::section_dock::change(SORTED, |l| l.order = [4, 0, 1, 2, 3].iter().map(|&i| crate::section_dock::key_of(TITLES[i])).collect());
        for open in [false, true] {
            let ctx = egui::Context::default();
            let mut out = None;
            for i in 0..4 {
                let input = egui::RawInput { time: Some(i as f64 * 0.05), screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 600.0))), ..Default::default() };
                out = Some(crate::ui_test::run(&ctx, input, |ui| {
                    column(ui, |ui| {
                        ui.label("lose");
                        crate::section_dock::scope(ui, SORTED, |ui| {
                            let mut tray = crate::sections::dispatch::Tray::<()>::new();
                            for t in TITLES {
                                tray.add(t, move |ui, _| {
                                    crate::sections::Section::new(t).default_open(open).show(ui, |ui| {
                                        ui.label("x");
                                    });
                                });
                            }
                            tray.run(ui, &mut ());
                        })
                    });
                }));
            }
            assert_eq!(crate::sections::geometry::shown_order(SORTED)[0], crate::section_dock::key_of(TITLES[4]));
            let cards = cards_of(&out.unwrap());
            assert_eq!(cards.len(), 6, "cards: {cards:?}");
            for w in cards.windows(2) {
                let between = w[1].top() - w[0].bottom();
                assert!((between - gap()).abs() < 0.6, "open {open}: gap {between} between {:?} and {:?}", w[0], w[1]);
            }
        }
    }

    /// One frame of tray `tray` (the five sections, `open`) in a filled column (`column_filled`) 320 × 900.
    fn filled_frame(ctx: &egui::Context, tray: &str, open: bool, t: f64, events: Vec<egui::Event>) -> egui::FullOutput {
        let input = egui::RawInput { time: Some(t), screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 900.0))), events, ..Default::default() };
        crate::ui_test::run(ctx, input, |ui| {
            column_filled(ui, |ui| {
                ui.label("lose");
                crate::section_dock::scope(ui, tray, |ui| {
                    let mut sections = crate::sections::dispatch::Tray::<()>::new();
                    for t in TITLES {
                        sections.add(t, move |ui, _| {
                            crate::sections::Section::new(t).default_open(open).show(ui, |ui| {
                                ui.label("x");
                            });
                        });
                    }
                    sections.run(ui, &mut ());
                })
            });
        })
    }

    /// Grounds of the fill below the cards in `out` (`lr::CARD_REST`).
    fn fills_of(out: &egui::FullOutput) -> Vec<Rect> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == lr::CARD_REST() => Some(r.rect),
                _ => None,
            })
            .collect()
    }

    /// 1.8.0-test.7 (cards vanished after dragging between trays): a re-sorted tray – the section drawn last in the
    /// code shown first – in a filled column, closed and open. No card ground lies over another one, every section has
    /// its card, and the fill is a surface of its own below the card with the lowest edge (test.7 stretched the card
    /// drawn last instead, which then covered every card below it).
    #[test]
    fn a_resorted_filled_tray_covers_no_card_and_fills_below_the_lowest() {
        const SORTED: &str = "test-cards-filled-sorted";
        crate::section_dock::change(SORTED, |l| l.order = [4, 2, 0, 3, 1].iter().map(|&i| crate::section_dock::key_of(TITLES[i])).collect());
        for open in [false, true] {
            let ctx = egui::Context::default();
            let mut out = None;
            for i in 0..5 {
                out = Some(filled_frame(&ctx, SORTED, open, i as f64 * 0.05, vec![]));
            }
            let out = out.unwrap();
            assert_eq!(crate::sections::geometry::shown_order(SORTED)[0], crate::section_dock::key_of(TITLES[4]), "the code-last section is shown first");
            let cards = cards_of(&out);
            assert_eq!(cards.len(), 6, "open {open}: loose content and five sections, a card each: {cards:?}");
            for w in cards.windows(2) {
                assert!(w[0].bottom() <= w[1].top() + 0.5, "open {open}: a card lies over the next one: {:?} / {:?}", w[0], w[1]);
            }
            let lowest = cards.iter().map(|c| c.bottom()).fold(f32::MIN, f32::max);
            let fills = fills_of(&out);
            if !open {
                assert_eq!(fills.len(), 1, "closed sections leave room: one fill ({fills:?})");
            }
            for f in &fills {
                assert!(f.top() >= lowest + gap() - 0.5, "open {open}: the fill {f:?} begins one gap below the lowest card (bottom {lowest})");
                assert!(cards.iter().all(|c| !c.intersects(f.shrink(0.5))), "open {open}: the fill covers a card");
            }
            // the slots of the model (display order) and the cards on screen agree: every slot top lies inside the card
            // of the same place
            let (_, slots, _) = crate::section_dock::tray_for_test(SORTED);
            for (i, (k, top, _)) in slots.iter().enumerate() {
                let c = cards[i + 1];
                assert!(*top >= c.top() - 0.5 && *top <= c.bottom(), "open {open}: slot of {k} at {top} not in card {i} {c:?}");
            }
        }
    }

    /// 1.8.0-test.7 (the stretched card falsified the drop) and plan 4.5 (2): in a re-sorted tray, a header held still
    /// over the lower half of a card shown lands right after that section, over the upper half right before it, over
    /// the fill at the end – judged by what is on screen in the last frame before letting go (the gap that opened
    /// included). While held, the gap shows exactly that place.
    #[test]
    fn a_header_let_go_on_a_card_or_the_fill_lands_where_it_shows() {
        const SORTED: &str = "test-cards-filled-drop";
        let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        // where to hold it: (index of a card of the other sections, fraction of its height) or the fill
        for target in [Some((2usize, 0.75f32)), Some((3, 0.75)), Some((1, 0.25)), None] {
            crate::section_dock::change(SORTED, |l| l.order = [4, 0, 1, 2, 3].iter().map(|&i| crate::section_dock::key_of(TITLES[i])).collect());
            let ctx = egui::Context::default();
            let mut t = 0.0;
            let mut out = None;
            for _ in 0..5 {
                out = Some(filled_frame(&ctx, SORTED, false, t, vec![]));
                t += 0.05;
            }
            let order0 = crate::sections::geometry::shown_order(SORTED);
            let held = order0[0].clone();
            let others: Vec<String> = order0.iter().filter(|k| **k != held).cloned().collect();
            let (_, slots, _) = crate::section_dock::tray_for_test(SORTED);
            let start = egui::pos2(120.0, slots[0].1 + HEAD_H / 2.0);
            filled_frame(&ctx, SORTED, false, t, vec![egui::Event::PointerMoved(start), btn(start, true)]);
            t += 0.05;
            // lift it a little first: its own box closes, the others move up
            let mut p = start + egui::vec2(0.0, 12.0);
            for _ in 0..12 {
                out = Some(filled_frame(&ctx, SORTED, false, t, vec![egui::Event::PointerMoved(p)]));
                t += 0.05;
            }
            let cards = cards_of(out.as_ref().unwrap());
            p = match target {
                Some((k, f)) => egui::pos2(120.0, cards[k + 1].top() + cards[k + 1].height() * f),
                None => egui::pos2(120.0, fills_of(out.as_ref().unwrap())[0].top() + 20.0),
            };
            for _ in 0..12 {
                out = Some(filled_frame(&ctx, SORTED, false, t, vec![egui::Event::PointerMoved(p)]));
                t += 0.05;
            }
            // what is under the pointer now, on screen: a card of the other sections, the gap, or the fill
            let cards: Vec<Rect> = cards_of(out.as_ref().unwrap()).into_iter().skip(1).collect();
            assert_eq!(cards.len(), others.len(), "the held section's card is closed: {cards:?}");
            let gap_before = crate::section_dock::tray_for_test(SORTED).2;
            let gap_at = gap_before.clone().map(|b| b.and_then(|b| others.iter().position(|k| *k == b)).unwrap_or(others.len()));
            let want = match cards.iter().position(|c| c.y_range().contains(p.y)) {
                Some(i) if p.y > cards[i].center().y => i + 1,
                Some(i) => i,
                None => gap_at.unwrap_or(others.len()),
            };
            filled_frame(&ctx, SORTED, false, t, vec![btn(p, false)]);
            for _ in 0..8 {
                t += 0.05;
                filled_frame(&ctx, SORTED, false, t, vec![]);
            }
            let order = crate::sections::geometry::shown_order(SORTED);
            let at = order.iter().position(|k| *k == held).expect("still shown");
            assert_eq!(at, want, "target {target:?}: {held} let go at {p:?} over what showed {want} lands at {at}: {order:?}; cards {cards:?}, gap before {gap_before:?}");
            assert_eq!(gap_at, Some(at), "target {target:?}: the gap shown while held is where it landed: {order:?}");
        }
    }

    /// test.5: content whose height follows its width (the photo of Info) right at the view's height switched the
    /// scroll bar, and with it the content's width, on and off every frame: the whole tray trembled. With
    /// [`steady_width`] the width, and so the layout, stays the same over many frames, at every height around the
    /// view's.
    #[test]
    fn content_height_from_width_never_makes_the_tray_tremble() {
        for view_h in (380..=420).step_by(2) {
            let ctx = egui::Context::default();
            // the scroll bars of the app: floating, their band allocated only while shown (`lr` style)
            ctx.global_style_mut(|s| {
                let mut scroll = egui::style::ScrollStyle::floating();
                scroll.floating_allocated_width = lr::SCROLL_BAND;
                s.spacing.scroll = scroll;
            });
            let mut widths = Vec::new();
            for i in 0..40 {
                let input = egui::RawInput { time: Some(i as f64 / 60.0), screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, view_h as f32))), ..Default::default() };
                crate::ui_test::run(&ctx, input, |ui| {
                    let w = ui.available_width();
                    egui::ScrollArea::vertical().id_salt("tremble").auto_shrink([false; 2]).max_width(w).show(ui, |ui| {
                        steady_width(ui, w);
                        let cw = ui.available_width();
                        // 4:3 like a photo plus a block below it
                        ui.allocate_exact_size(egui::vec2(cw, cw * 0.75 + 190.0), egui::Sense::hover());
                        widths.push(cw);
                    });
                });
            }
            let tail = &widths[10..];
            assert!(tail.iter().all(|w| (w - tail[0]).abs() < 0.01), "view {view_h}: widths {tail:?}");
        }
    }
}
