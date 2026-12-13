//! Sections of the trays (Edit, darkroom, print, presets, info, sensor; 1.8): freely re-sorted, collapsed, moved into
//! zones of the side panels or detached as floating fields.
//!
//! - **Order**: every section is dragged by its whole header (a click opens/closes it) to any place in its tray. The
//!   order the user made is stored ([`Layout::order`]); a section not listed there follows its predecessor in the
//!   code ([`display_order`]), so new sections of an update find a sensible place. No pinning, no groups (1.7 had a
//!   pinned group at the top; such layouts are migrated when read, `sections::store`).
//! - **Detached** sections become floating fields (as wide as the panel, at least [`lr::FLOAT_W`], [`lr::PANEL_FLOAT`] over a blurred copy of the
//!   photo, see `float_backdrop`) left of the panel, top-aligned; further ones stack below with [`lr::GAP`]. A field is
//!   moved by its header and catches magnetically ([`SNAP`]) at the top of the panels, the left edge of the photo
//!   area and the edges of other fields ([`snap`]); dragged to the right edge it goes back into the stack. Its own
//!   button puts the section back into the panel at its former place. A section is never shown
//!   twice: the code that draws a section draws it either in its slot of the panel or in its field.
//!
//! How it fits immediate mode: a tray hands its sections to its dispatch (`sections::dispatch`), which calls them in
//! display order inside a [`scope`] ([`call_order`]): docked ones top to bottom, then those in zones and fields. Each
//! top-level section (not those inside another section's body: `sections::context`) is placed into its slot ([`place`]):
//! below the sections shown above it, all placed already in this pass, so every slot rests on this pass's heights.
//! Content a section's closure draws after it belongs to it. A tray that is not shown ([`fields_only`]) calls only its
//! sections in zones and fields.
//!
//! State per user in `settings.json` (`sectionLayout`, English keys): the order of the sections, detached sections with
//! their place (relative to the stack, so a smaller window keeps them in reach; always clamped into the window) and
//! height – the model of `sections` (read, migrated and written by `sections::store`, owned at run time by
//! `sections::runtime`). Whether a section is open is one state wherever it lies (tray, zone, field), also there.

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui;
use egui::{Pos2, Rect};

use crate::lr;

/// Catch distance of a floating field (points).
pub const SNAP: f32 = 20.0;
/// Height of the header of a floating field.
pub const FLOAT_HEAD_H: f32 = 34.0;

/// The model of a tray (`sections::model`): its order and floating fields (`Floating`), and the display order.
pub use crate::sections::model::{display_order, Layout};



/// English key of a section title (the register, `sections::registry`).
pub use crate::sections::registry::key_of;

// ---------------------------------------------------------------------------------------------------------------
// Catching of floating fields (pure, tested)
// ---------------------------------------------------------------------------------------------------------------

/// The fixed lines a field catches at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchors {
    /// left edge of the stack column (the panel's left edge minus gap and field width)
    pub stack_x: f32,
    /// top of the panels
    pub top: f32,
    /// left edge of the photo area
    pub photo_left: f32,
    /// width of a field: the panel's width (at least [`lr::FLOAT_W`]), so a section's controls get the same room as
    /// in the panel and nothing is cut off (user 29.11.2026, "BELI…UNG" in a narrower field)
    pub w: f32,
}

/// Where a field of height `h` dragged to `p` comes to rest: within [`SNAP`] of a line it catches there, each axis on
/// its own. Lines: x – the stack column, the photo area's left edge (+ gap), the left edge of another field, and right
/// next to it on either side; y – the top of the panels, the top of another field, right below or above it, and its
/// bottom edge flush. Returns the place and whether the field sits in the stack column (it goes back into the stack
/// when it is let go there).
pub fn snap(p: Pos2, h: f32, others: &[Rect], a: Anchors) -> (Pos2, bool) {
    let (w, g) = (a.w, lr::GAP);
    let mut xs = vec![a.stack_x, a.photo_left + g];
    let mut ys = vec![a.top];
    for r in others {
        xs.extend([r.left(), r.left() - w - g, r.right() + g]);
        ys.extend([r.top(), r.bottom() + g, r.top() - h - g, r.bottom() - h]);
    }
    let catch = |v: f32, lines: &[f32]| {
        let mut best = v;
        let mut d = SNAP;
        for &l in lines {
            let e = (l - v).abs();
            if e < d {
                d = e;
                best = l;
            }
        }
        best
    };
    let x = catch(p.x, &xs).min(a.stack_x);
    let y = catch(p.y, &ys);
    (egui::pos2(x, y), (x - a.stack_x).abs() < 0.5)
}

/// Keep a field of height `h` within `bounds` (the window minus its gaps): never beyond the stack column on the right,
/// its header always reachable.
pub fn clamp(p: Pos2, h: f32, bounds: Rect, stack_x: f32, w: f32) -> Pos2 {
    let max_x = stack_x.min(bounds.right() - w).max(bounds.left());
    let x = p.x.clamp(bounds.left(), max_x);
    let max_y = (bounds.bottom() - FLOAT_HEAD_H.max(h.min(FLOAT_HEAD_H))).max(bounds.top());
    let y = p.y.clamp(bounds.top(), max_y);
    egui::pos2(x, y)
}

/// Places of the fields in the stack: one below the other from `top`, [`lr::GAP`] apart.
pub fn stack_places(heights: &[f32], top: f32) -> Vec<f32> {
    let mut y = top;
    heights
        .iter()
        .map(|h| {
            let here = y;
            y += h + lr::GAP;
            here
        })
        .collect()
}

/// Duration of the lift when a header starts being dragged, and of its glide into place when let go (s).
pub const LIFT_TIME: f64 = 0.14;
/// Duration of the boxes giving way while a section is dragged: its own box closing, the gap opening where it would go
/// (s, eased out).
pub const GAP_TIME: f64 = 0.18;
pub const SETTLE_TIME: f64 = 0.15;

/// Ease-out (cubic) of `t` in 0…1.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

// ---------------------------------------------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------------------------------------------

/// Geometry of the window this frame (set by the right panel and the viewer).
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub anchors: Anchors,
    /// where fields may lie (window minus gaps)
    pub bounds: Rect,
}

/// Where the section being drawn goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Placement {
    /// as always (outside a tray scope, nested sections, tools' own sections)
    Plain,
    /// in its slot of the panel
    Docked { key: String },
    /// in its floating field
    Floating { key: String },
    /// in a zone of a side panel (`panel_zones`): side and frame index
    Zone { key: String, side: crate::panel_zones::Side, zone: usize },
}

struct Scope {
    panel: String,
    left: f32,
    width: f32,
    /// top of the first section (content before it stays where it is)
    y0: Option<f32>,
    /// section in its slot whose height is still growing (content after it belongs to it): key and slot top
    current: Option<(String, f32)>,
    heights: HashMap<String, f32>,
    /// the sections the tray hands to its dispatch this pass, in code order (`sections::dispatch`, [`call_order`])
    code: Vec<String>,
    /// the sections placed this pass, in the order they were placed
    order: Vec<String>,
    enabled: bool,
    /// only the floating fields are drawn (the tray itself is not shown, [`fields_only`])
    fields_only: bool,
    /// the largest gap opened this frame while re-sorting (the tray is that much longer)
    max_shift: f32,
    /// the dragged section of this tray and how far its box has closed (0 in place … 1 gone): the boxes below it move
    /// up softly while it is held ([`Runtime::fading`])
    fade: Option<(String, f32)>,
    /// how far each docked section was moved down by the gap of a drag this frame (the geometry as drawn)
    shifts: HashMap<String, f32>,
}

#[derive(Default)]
struct Runtime {
    scope: Option<Scope>,
    /// the window's lines for the fields this frame (set by the right panel)
    geometry: Option<Geometry>,
    /// the section whose box closed while it was dragged and opens again after the drop (tray, key), until it is back
    fading: Option<(String, String)>,
    /// content height of each field's body (tray, key), measured whenever it is open: the height it gets back when it
    /// is opened again, and the "full" height its lower edge catches at
    field_content: HashMap<(String, String), f32>,
    /// field whose height is being dragged at its lower edge: tray, key and the height the pointer asks for (not
    /// caught yet)
    resizing: Option<(String, String, f32)>,
    /// a let-go copy gliding into its place: tray, key, where it was let go, when, title
    settle: Option<(String, String, Rect, f64, String)>,
}

thread_local!(static RT: RefCell<Runtime> = RefCell::new(Runtime::default()));

fn with<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    RT.with(|r| f(&mut r.borrow_mut()))
}

/// The layout of tray `panel` (the model, `sections::runtime`).
pub fn layout(panel: &str) -> Layout {
    crate::sections::runtime::layout(panel)
}

/// Change the layout of tray `panel` and store it (tests; the app changes it only by commands,
/// `sections::runtime::apply`).
#[cfg(test)]
pub fn change(panel: &str, f: impl FnOnce(&mut Layout)) {
    crate::sections::runtime::change_layout(panel, true, f);
}

/// Window geometry for the fields (the right panel calls it before its content).
pub fn set_geometry(g: Geometry) {
    with(|rt| rt.geometry = Some(g));
}

pub fn geometry() -> Option<Geometry> {
    with(|rt| rt.geometry)
}

thread_local!(static PHOTO_LEFT: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) });

/// Left edge of the photo area (the central panel; set every frame, read the next one as a catch line).
pub fn set_photo_left(x: f32) {
    PHOTO_LEFT.with(|c| c.set(Some(x)));
}

pub fn photo_left() -> Option<f32> {
    PHOTO_LEFT.with(|c| c.get())
}

/// A new frame: what the last one drew becomes its geometry (`sections::geometry`), the drag is judged on it
/// (`sections::interact`).
pub fn begin_frame(ctx: &egui::Context) {
    crate::sections::interact::frame(ctx);
    // no right panel this frame: no fields either (they sit beside it)
    with(|rt| rt.geometry = None);
}

/// The geometry the trays and fields drew last frame added to `hit` (the zones): the trays drawn visibly, the
/// floating fields and the window's lines for them. Taken once per frame by `sections::interact`.
pub fn complete_hit(mut hit: crate::sections::drag::HitMap) -> crate::sections::drag::HitMap {
    let last = crate::sections::geometry::last();
    hit.trays = last.trays.into_iter().map(|(tray, t)| crate::sections::drag::TrayHit { tray, rect: t.rect, slots: t.drawn, code: t.code }).collect();
    hit.fields = last.fields;
    hit.lists = last.lists.into_iter().collect();
    with(|rt| {
        hit.anchors = rt.geometry.map(|g| g.anchors);
        hit.bounds = rt.geometry.map(|g| g.bounds);
    });
    hit
}

/// Rectangles of the floating fields drawn this frame (the info bar keeps clear of them).
pub fn field_rects() -> Vec<Rect> {
    crate::sections::geometry::fields_now().into_iter().map(|f| f.2).collect()
}

/// Wrap the sections of tray `panel` (inside its scroll area): in the user's order, detached ones as fields.
pub fn scope<R>(ui: &mut egui::Ui, panel: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // a tray drawn without `begin_frame` (tests) steps the drag itself, once per pass
    crate::sections::interact::frame(ui.ctx());
    let r = ui.max_rect();
    crate::panel_zones::tray_drawn(panel);
    crate::sections::card::set_tray(panel);
    let fields_only = FIELDS_ONLY.with(|f| f.get());
    // fields of a hidden tray are drawn in an invisible (and therefore disabled) Ui: the fields themselves stay usable
    let enabled = ui.is_enabled() || fields_only;
    let outer = with(|rt| {
        rt.scope.replace(Scope { panel: panel.to_string(), left: r.left(), width: ui.available_width(), y0: None, current: None, heights: HashMap::new(), code: Vec::new(), order: Vec::new(), enabled, fields_only, max_shift: 0.0, fade: None, shifts: HashMap::new() })
    });
    let result = crate::sections::context::tray(|| add(ui));
    // in a column of cards the last section drawn has opened loose content after it (its room above, `PAD`): close it
    // before the heights are measured, else that room counts to the section and the card below it, when that section
    // is shown above others, lies further down than one card gap
    let column = crate::sections::card::active();
    if column {
        crate::sections::card::close_loose(ui);
    }
    let s = with(|rt| std::mem::replace(&mut rt.scope, outer));
    if let Some(s) = s {
        finish(ui, s);
    }
    if column {
        crate::sections::card::open_loose(ui);
    }
    result
}

thread_local!(static FIELDS_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// Are only the fields of a hidden tray being drawn right now ([`fields_only`])?
pub fn fields_only_active() -> bool {
    FIELDS_ONLY.with(|f| f.get())
}

/// Has tray `panel` floating fields?
pub fn has_fields(panel: &str) -> bool {
    !layout(panel).floating.is_empty()
}

/// Draw only the floating fields of a tray that is not shown right now (another tool of the rail is active, design:
/// detached fields stay on screen while Develop is active). `add` draws the tray as usual, into an invisible Ui: its
/// dispatch calls only its sections in zones and fields ([`call_order`]), nothing of its slots or heights is
/// remembered.
pub fn fields_only(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let rect = ui.max_rect();
    let mut hidden = ui.new_child(egui::UiBuilder::new().max_rect(rect).invisible());
    FIELDS_ONLY.with(|f| f.set(true));
    add(&mut hidden);
    FIELDS_ONLY.with(|f| f.set(false));
}

/// Inside a tray scope (not inside a section placed there, `sections::context`)? Category bands are left out there:
/// the order is the user's.
pub fn in_scope() -> bool {
    with(|rt| rt.scope.is_some()) && crate::sections::context::in_tray()
}

/// Where section `title` goes; for a docked one the cursor of `ui` is moved to its slot. `local`: a tool's own
/// sections (always plain).
pub fn place(ui: &mut egui::Ui, title: &str, local: bool) -> Placement {
    if local {
        return Placement::Plain;
    }
    let key = key_of(title);
    let spacing = ui.spacing().item_spacing.y;
    let cursor = ui.cursor().min.y;
    let ctx = ui.ctx().clone();
    if !crate::sections::context::in_tray() {
        return Placement::Plain;
    }
    let slot = with(|rt| {
        let panel = rt.scope.as_ref().map(|s| s.panel.clone())?;
        let layout = layout(&panel);
        // moved into a zone of a side panel: drawn there; while that panel is not on screen (closed, a narrow window)
        // the section stays in its tray, so its controls are never out of reach
        if let Some((side, zone, true)) = crate::panel_zones::placement(&panel, &key) {
            let s = rt.scope.as_mut()?;
            if !s.order.contains(&key) {
                s.order.push(key.clone());
            }
            return Some((Placement::Zone { key, side, zone }, None));
        }
        if layout.floating(&key).is_some() {
            let s = rt.scope.as_mut()?;
            if !s.order.contains(&key) {
                s.order.push(key.clone());
            }
            return Some((Placement::Floating { key }, None));
        }
        // docked: its tray calls its sections in display order (`sections::dispatch`), so the sections shown above it
        // are placed already in this pass and their heights are known
        let s = rt.scope.as_mut()?;
        // the section above is complete now: its height includes the content after it
        if let Some((k, top)) = s.current.take() {
            s.heights.insert(k, (cursor - top).max(0.0));
        }
        let first = s.y0.is_none();
        let y0 = *s.y0.get_or_insert(cursor);
        if !s.code.contains(&key) {
            // drawn outside the tray's dispatch: placed where it is called, after the others
            not_dispatched(&panel, &key);
            s.code.push(key.clone());
        }
        if !s.order.contains(&key) {
            s.order.push(key.clone());
        }
        if first {
            // first section of the tray this frame: how far the dragged one's box has closed
            let held = crate::sections::interact::box_closing(&panel).map(|k| (panel.clone(), k));
            if let Some((_, k)) = held.clone().or(rt.fading.clone().filter(|(p, _)| *p == panel)) {
                let v = ease_out(ctx.animate_bool_with_time(egui::Id::unique(("section-fade", panel.as_str(), k.as_str())), held.is_some(), GAP_TIME as f32));
                rt.fading = if held.is_some() || v > 0.0 { Some((panel.clone(), k.clone())) } else { None };
                let s = rt.scope.as_mut()?;
                s.fade = (v > 0.0).then_some((k, v));
            }
        }
        let s = rt.scope.as_mut()?;
        let away = |k: &String| layout.floating(k).is_some() || crate::panel_zones::in_zone(&panel, k);
        let shown: Vec<String> = display_order(&layout.order, &s.code).into_iter().filter(|k| !away(k)).collect();
        let own = shown.iter().position(|k| *k == key);
        let top = y0 + shown.iter().take_while(|k| **k != key).map(|k| s.height(k)).sum::<f32>();
        // re-sorting: the sections from the insertion point on move down softly by a header's height (a gap opens
        // where the dragged one would go; the dragged one's own gap too, when it lies after)
        let opens = crate::sections::interact::gap(&panel).is_some_and(|before| match before {
            Some(b) => own >= shown.iter().position(|k| *k == b),
            None => false,
        });
        let shift = crate::sections::card::slot_gap() * ease_out(ctx.animate_bool_with_time(egui::Id::unique(("section-gap", panel.as_str(), key.as_str())), opens, GAP_TIME as f32));
        let s = rt.scope.as_mut()?;
        s.shifts.insert(key.clone(), shift);
        let top = top + shift;
        s.max_shift = s.max_shift.max(shift);
        s.current = Some((key.clone(), top));
        Some((Placement::Docked { key }, Some((top, s.left))))
    });
    let Some((placement, at)) = slot else { return Placement::Plain };
    // sections inside its body are not placed by the tray
    match placement {
        Placement::Docked { .. } => crate::sections::context::place(crate::sections::context::Surface::Tray),
        Placement::Zone { .. } => crate::sections::context::place(crate::sections::context::Surface::Zone),
        Placement::Floating { .. } => crate::sections::context::place(crate::sections::context::Surface::Field),
        Placement::Plain => {}
    }
    if let Some((top, left)) = at {
        ui.advance_cursor_after_rect(Rect::from_min_max(egui::pos2(left, top - spacing), egui::pos2(left, top - spacing)));
    }
    placement
}

/// Inside the slot of a docked section (just placed): is `y` the tray's top (the first section)? `None` outside a tray.
pub fn at_tray_top(y: f32) -> Option<bool> {
    if crate::sections::context::placed_in_tray() != Some(1) {
        return None;
    }
    with(|rt| rt.scope.as_ref().filter(|s| !s.fields_only).and_then(|s| s.y0).map(|y0| (y - y0).abs() < 1.0))
}

/// Is the section drawn inside a disabled tray (another photo loading)? Its field is disabled as well.
pub fn scope_enabled() -> bool {
    with(|rt| rt.scope.as_ref().is_none_or(|s| s.enabled))
}

fn finish(ui: &mut egui::Ui, mut s: Scope) {
    if s.fields_only {
        return;
    }
    let cursor = ui.cursor().min.y;
    if let Some((k, top)) = s.current.take() {
        s.heights.insert(k, (cursor - top).max(0.0));
    }
    let panel = s.panel.clone();
    // the sections placed this pass in code order (they were called in display order)
    let code: Vec<String> = s.code.iter().filter(|k| s.order.contains(k)).cloned().collect();
    let Some(y0) = s.y0 else {
        // every section floats or lies in a zone: still a tray on screen a field can go back into
        crate::sections::geometry::tray_drawn(&panel, crate::sections::geometry::TrayGeom { code, ..Default::default() });
        return;
    };
    registry_check(&panel, &code);
    let layout = layout(&panel);
    let docked = |k: &String| layout.floating(k).is_none() && !crate::panel_zones::in_zone(&panel, k);
    let shown: Vec<String> = display_order(&layout.order, &code).into_iter().filter(docked).collect();
    let mut slots = Vec::new();
    let mut y = y0;
    for k in &shown {
        let h = s.height(k);
        slots.push((k.clone(), y, h));
        y += h;
    }
    // a gap at the end when the dragged section would go last
    let end_gap = crate::sections::card::slot_gap() * ease_out(ui.ctx().animate_bool_with_time(egui::Id::unique(("section-gap-end", panel.as_str())), drops_at_end(&panel), GAP_TIME as f32));
    let bottom = y + s.max_shift + end_gap;
    crate::section_order_trace::tray(&panel, &slots);
    let old = crate::sections::geometry::tray(&panel).map(|t| t.heights).unwrap_or_default();
    let changed = old.len() != s.heights.len() || s.heights.iter().any(|(k, h)| old.get(k).is_none_or(|o| (o - h).abs() > 0.5));
    if changed || end_gap > 0.0 || s.fade.is_some() || s.max_shift > 0.0 {
        ui.ctx().request_repaint();
    }
    let spacing = ui.spacing().item_spacing.y;
    let r = Rect::from_min_max(egui::pos2(s.left, y0), egui::pos2(s.left + s.width, (bottom - spacing).max(y0)));
    ui.advance_cursor_after_rect(r);
    // the slots as drawn (the gap of a drag included): what a drop in the next frame is judged on
    let drawn: Vec<(String, Rect)> = slots.iter().map(|(k, y, h)| (k.clone(), Rect::from_min_size(egui::pos2(s.left, y + s.shifts.get(k).copied().unwrap_or(0.0)), egui::vec2(s.width, *h)))).collect();
    crate::sections::geometry::tray_drawn(&panel, crate::sections::geometry::TrayGeom { heights: s.heights, code, slots, drawn, rect: Some(r) });
}

impl Scope {
    /// Height of docked section `k` placed this pass (0: not placed yet), the dragged one's as far as its box has
    /// closed.
    fn height(&self, k: &String) -> f32 {
        let h = self.heights.get(k).copied().unwrap_or(0.0);
        match &self.fade {
            Some((f, v)) if f == k => h * (1.0 - v),
            _ => h,
        }
    }
}

/// The order in which a tray calls the sections it hands to its dispatch (`sections::dispatch::Tray::run`; `keys` in
/// the order the tray's code handed them, indices into them): its docked sections in display order, then those in a
/// zone on screen or in a floating field. A tray that is not shown ([`fields_only`]) calls only the latter. The
/// default order the user's order builds on is the register's ([`register_sorted`]), whatever order the code has.
/// Outside a tray (inside a section's body, or no tray scope) in code order.
pub fn call_order(keys: &[String]) -> Vec<usize> {
    if !crate::sections::context::in_tray() {
        return (0..keys.len()).collect();
    }
    with(|rt| {
        let Some(s) = rt.scope.as_mut() else { return (0..keys.len()).collect() };
        let panel = s.panel.clone();
        let code = register_sorted(&panel, keys);
        for k in &code {
            if !s.code.contains(k) {
                s.code.push(k.clone());
            }
        }
        let layout = layout(&panel);
        let away = |k: &String| layout.floating(k).is_some() || crate::panel_zones::in_zone(&panel, k);
        let index = |k: &String| keys.iter().position(|x| x == k);
        let mut out: Vec<usize> = if s.fields_only { Vec::new() } else { display_order(&layout.order, &code).iter().filter(|k| !away(k)).filter_map(index).collect() };
        // the sections in zones in their order there (each placed below the ones above it, drawn already in this pass),
        // then the floating fields
        let mut rest: Vec<usize> = code.iter().filter(|k| away(k)).filter_map(index).collect();
        rest.sort_by_key(|&i| crate::panel_zones::rank(&panel, &keys[i]).map_or((2, 0, 0), |r| r));
        out.extend(rest);
        out
    })
}

/// `keys` handed to the dispatch of tray `panel` in the tray's default order (`sections::registry`, the one source of
/// it); keys the register does not know for the tray keep their order after the registered ones (logged by
/// [`registry_check`]).
fn register_sorted(panel: &str, keys: &[String]) -> Vec<String> {
    let reg = crate::sections::registry::default_order(panel);
    let mut out = keys.to_vec();
    out.sort_by_key(|k| reg.iter().position(|r| r == k).unwrap_or(usize::MAX));
    out
}

/// A section placed in a tray that did not hand it to its dispatch (`sections::dispatch`): logged once per tray and
/// key (a section added to a tray's code without its dispatch). It is placed after the sections placed so far.
fn not_dispatched(panel: &str, key: &str) {
    thread_local!(static SAID: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default()));
    if !cfg!(test) && SAID.with(|s| s.borrow_mut().insert(format!("{panel}/{key}"))) {
        engine::log(&format!("section {panel}/{key} drawn outside its tray's dispatch"));
        eprintln!("section {panel}/{key} drawn outside its tray's dispatch");
    }
}

/// The sections tray `panel` drew this frame (`code`, code order) must be registered for it and stand in register
/// order (`sections::registry`); a deviation is logged once per tray and message (a section added to a tray without
/// its entry in the register).
fn registry_check(panel: &str, code: &[String]) {
    thread_local!(static SAID: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default()));
    if let Some(e) = crate::sections::registry::check_code_order(panel, code) {
        if SAID.with(|s| s.borrow_mut().insert(e.clone())) {
            engine::log(&format!("section register: {e}"));
            eprintln!("section register: {e}");
        }
    }
}

/// Is a section being dragged over tray `panel` and would go to its end (below its last section, onto the fill of the
/// column, `crate::sections::card::column_filled`)?
pub fn drops_at_end(panel: &str) -> bool {
    crate::sections::interact::gap(panel) == Some(None)
}

/// Is the pointer `p` out of the tray `tray` to the left (over the photo)? Letting a grip go there detaches the
/// section as a floating field.
pub fn outside_tray(tray: Rect, p: Pos2) -> bool {
    p.x < tray.left() - 2.0 * lr::GAP - 4.0
}

/// Strength of the lift (0…1, eased) `now`, the drag having begun at `t0`.
pub fn lift(now: f64, t0: f64) -> f32 {
    ease_out(((now - t0) / LIFT_TIME) as f32)
}

/// A header lifted off its panel (`k` 0…1: how far): a little larger, a soft shadow a little below it, a slightly
/// lighter ground, translucent.
pub fn paint_lifted(ctx: &egui::Context, r: Rect, title: &str, k: f32) {
    let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("section-drag-ghost")));
    painter.set_opacity(1.0 - 0.1 * k);
    // a collapsed section card (sections/card.rs): as wide as the cards, the title where it stands in the panel
    let pad = crate::sections::card::PAD;
    let r = r.expand2(egui::vec2(pad, 0.0));
    let r = Rect::from_center_size(r.center(), r.size() * (1.0 + 0.025 * k));
    let radius = crate::sections::card::look().radius;
    let shadow = egui::epaint::Shadow { offset: [0, (3.0 * k).round() as i8], blur: (12.0 * k).round() as u8, spread: 0, color: lr::SHADOW().gamma_multiply(k) };
    painter.add(shadow.as_shape(r, radius));
    painter.rect(r, radius, lr::PANEL().lerp_to_gamma(lr::HOVER_FILL(), k), egui::Stroke::new(1.0, lr::FIELD_FRAME().gamma_multiply(k)), egui::StrokeKind::Inside);
    let g = lr::caps(&painter, lr::section_title(title), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG());
    painter.galley(egui::pos2(r.left() + pad, r.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
}

/// The copy of section `key` of `panel` let go at `from` glides into the section's place from `now` on.
pub fn settle_start(panel: &str, key: &str, from: Rect, now: f64, title: &str) {
    with(|rt| rt.settle = Some((panel.to_string(), key.to_string(), from, now, title.to_string())));
}

/// A copy let go is gliding into place: the section `key` of `panel` has its header at `head` this frame. Paints the
/// copy on its way and tells whether it is still under way (the header itself is then shown as its gap).
pub fn settle_paint(ctx: &egui::Context, panel: &str, key: &str, head: Rect) -> bool {
    let Some((_, _, from, t0, title)) = with(|rt| rt.settle.clone()).filter(|s| s.0 == panel && s.1 == key) else { return false };
    let t = ((ctx.input(|i| i.time) - t0) / SETTLE_TIME) as f32;
    if t >= 1.0 {
        with(|rt| rt.settle = None);
        return false;
    }
    let e = ease_out(t);
    let r = Rect::from_min_max(from.min.lerp(head.min, e), from.max.lerp(head.max, e));
    paint_lifted(ctx, r, &title, 1.0 - e);
    ctx.request_repaint();
    true
}

/// The outline of a floating field (top left `origin`, `w` wide) with a hint, following the pointer while a header is
/// dragged out onto the photo: letting go there detaches the section.
pub fn paint_field_outline(ctx: &egui::Context, origin: Pos2, w: f32, title: &str) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("section-drag-ghost")));
    let r = Rect::from_min_size(origin, egui::vec2(w, FLOAT_HEAD_H + 30.0));
    painter.rect(r, crate::sections::card::look().radius, lr::PANEL().gamma_multiply(0.9), egui::Stroke::new(1.5, lr::FIELD_FOCUS()), egui::StrokeKind::Inside);
    let g = lr::caps(&painter, lr::section_title(title), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG());
    painter.galley(egui::pos2(r.left() + 12.0, r.top() + FLOAT_HEAD_H / 2.0 - g.size().y / 2.0), g, lr::TEXT_STRONG());
    painter.text(egui::pos2(r.left() + 12.0, r.top() + FLOAT_HEAD_H + 8.0), egui::Align2::LEFT_CENTER, crate::tr("Loslassen: als schwebendes Feld lösen"), egui::FontId::proportional(10.5), lr::TEXT());
}

/// Height of section `key` of the tray being drawn as last measured (its whole box); `None`: not known.
pub fn last_height(key: &str) -> Option<f32> {
    crate::sections::geometry::height(&panel()?, key)
}

/// How far the box of section `key` of the tray being drawn has closed while it is dragged (0 … 1), see [`Scope::fade`].
pub fn fade_of(key: &str) -> f32 {
    with(|rt| rt.scope.as_ref().and_then(|s| s.fade.as_ref()).filter(|f| f.0 == key).map_or(0.0, |f| f.1))
}

/// Name of the tray of the current scope.
pub fn panel() -> Option<String> {
    with(|rt| rt.scope.as_ref().map(|s| s.panel.clone()))
}

/// Place of floating field `key` of `panel` this frame (stack or its own place, clamped into the window).
pub fn field_place(panel: &str, key: &str) -> Option<Pos2> {
    let g = geometry()?;
    // being moved on the photo: where the drag has it (caught and clamped already)
    if let Some(p) = crate::sections::interact::field_at(panel, key) {
        return Some(p);
    }
    let l = layout(panel);
    let f = l.floating(key)?.clone();
    let h = crate::sections::geometry::field_height(panel, key).unwrap_or(FLOAT_HEAD_H);
    let a = g.anchors;
    let p = match f.offset {
        Some([dx, dy]) => egui::pos2(a.stack_x + dx, a.top + dy),
        None => {
            // in the stack: below the stacked fields before it that were drawn last frame
            let drawn = crate::sections::geometry::fields_last();
            let before: Vec<f32> = l
                .floating
                .iter()
                .take_while(|o| o.section != key)
                .filter(|o| o.offset.is_none() && drawn.iter().any(|(p, k, _)| p == panel && *k == o.section))
                .map(|o| crate::sections::geometry::field_height(panel, &o.section).unwrap_or(FLOAT_HEAD_H))
                .collect();
            let mut hs = before;
            hs.push(h);
            egui::pos2(a.stack_x, *stack_places(&hs, a.top).last().unwrap_or(&a.top))
        }
    };
    Some(clamp(p, h, g.bounds, a.stack_x, a.w))
}

/// The field of `key` was drawn at `rect` this frame.
pub fn field_drawn(panel: &str, key: &str, rect: Rect) {
    crate::sections::geometry::field_drawn(panel, key, rect);
}

/// Within this distance of the full content height the lower edge of a field catches at "full" (no scroll bar).
pub const FULL_SNAP: f32 = 12.0;
/// The lowest body a field can be dragged to: one slider row.
pub const MIN_BODY: f32 = 36.0;

/// Height of a field's body: the height set at its lower edge, or (none set) its full content height as last measured
/// – never more than `limit` (room down to the window's edge). A field opened again gets the height it had, not a
/// smaller one (user 29.11.2026). Returns the height and the full content height (if measured).
pub fn body_height(panel: &str, key: &str, limit: f32) -> (f32, Option<f32>) {
    let full = with(|rt| rt.field_content.get(&(panel.to_string(), key.to_string())).copied());
    let set = layout(panel).floating(key).and_then(|f| f.height);
    let raw = with(|rt| rt.resizing.as_ref().filter(|(p, k, _)| p == panel && k == key).map(|r| r.2));
    let h = resolve_height(raw.map(Some).unwrap_or(set), full, limit);
    (h, full)
}

/// The body height from a chosen height (`None`: full), the measured content and the room below (pure, tested).
pub fn resolve_height(chosen: Option<f32>, full: Option<f32>, limit: f32) -> f32 {
    let limit = limit.max(MIN_BODY);
    match (chosen, full) {
        (Some(h), Some(f)) if (h - f).abs() <= FULL_SNAP || h > f => f.min(limit),
        (Some(h), _) => h.max(MIN_BODY).min(limit),
        (None, Some(f)) => f.min(limit),
        (None, None) => limit,
    }
}

/// The body of field `key` was drawn with content `content_h` high.
pub fn body_measured(panel: &str, key: &str, content_h: f32) {
    if content_h > 0.0 {
        with(|rt| rt.field_content.insert((panel.to_string(), key.to_string()), content_h));
    }
}

/// The lower edge of a floating field `field` as a grip for its height (user 29.11.2026): ↕ pointer, a quiet mark in
/// the middle; dragging sets the height (between one slider row and the full content, catching at full within
/// [`FULL_SNAP`]), a double click gives the full height. Stored when the drag ends.
pub fn resize_edge(ui: &egui::Ui, panel: &str, key: &str, field: Rect, shown: f32, full: Option<f32>) {
    let edge = Rect::from_min_max(egui::pos2(field.left() + 14.0, field.bottom() - 6.0), egui::pos2(field.right() - 14.0, field.bottom() + 2.0));
    let r = ui.interact(edge, egui::Id::unique(("float-field-edge", panel, key)), egui::Sense::click_and_drag());
    let hot = r.hovered() || r.dragged();
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    let c = egui::pos2(field.center().x, field.bottom() - 4.0);
    ui.painter().line_segment([c - egui::vec2(12.0, 0.0), c + egui::vec2(12.0, 0.0)], egui::Stroke::new(2.0, if hot { lr::TEXT() } else { lr::DIMMED() }));
    lr::hover_tip(ui, &r, crate::tr("Ziehen: Höhe ändern · Doppelklick: volle Höhe"));
    if r.double_clicked() {
        crate::sections::runtime::apply(crate::sections::model::Command::ResizeField { tray: panel.to_string(), key: key.to_string(), height: None });
        return;
    }
    if r.drag_started() {
        with(|rt| rt.resizing = Some((panel.to_string(), key.to_string(), shown)));
    }
    if r.dragged() {
        let dy = r.drag_delta().y;
        with(|rt| {
            if let Some(z) = rt.resizing.as_mut().filter(|(p, k, _)| p == panel && k == key) {
                z.2 = (z.2 + dy).max(MIN_BODY);
            }
        });
        ui.ctx().request_repaint();
    }
    if r.drag_stopped() {
        let raw = with(|rt| rt.resizing.take()).map(|z| z.2);
        if let Some(h) = raw {
            // caught at full (or beyond): no height of its own, the field follows its content
            let full_now = full.is_some_and(|f| (h - f).abs() <= FULL_SNAP || h > f);
            let height = if full_now { None } else { Some(h.max(MIN_BODY)) };
            crate::sections::runtime::apply(crate::sections::model::Command::ResizeField { tray: panel.to_string(), key: key.to_string(), height });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Anchors = Anchors { stack_x: 900.0, top: 46.0, photo_left: 276.0, w: lr::FLOAT_W };

    #[test]
    fn a_field_catches_at_the_panels_and_the_photo_edge() {
        // near the stack column and the top: caught at both, and it counts as back in the stack
        let (p, stack) = snap(egui::pos2(887.0, 60.0), 200.0, &[], A);
        assert_eq!(p, egui::pos2(900.0, 46.0));
        assert!(stack);
        // near the left edge of the photo area (+ gap)
        let (p, stack) = snap(egui::pos2(290.0, 300.0), 200.0, &[], A);
        assert_eq!(p, egui::pos2(282.0, 300.0));
        assert!(!stack);
        // far from every line: stays where it was let go
        let (p, _) = snap(egui::pos2(500.0, 400.0), 200.0, &[], A);
        assert_eq!(p, egui::pos2(500.0, 400.0));
        // just outside the catch distance
        let (p, _) = snap(egui::pos2(900.0 - SNAP - 0.5, 46.0 + SNAP + 0.5), 200.0, &[], A);
        assert_eq!(p, egui::pos2(900.0 - SNAP - 0.5, 46.0 + SNAP + 0.5));
    }

    #[test]
    fn a_field_catches_at_other_fields() {
        let other = Rect::from_min_size(egui::pos2(500.0, 100.0), egui::vec2(lr::FLOAT_W, 300.0));
        let g = lr::GAP;
        // below it, flush left
        let (p, _) = snap(egui::pos2(510.0, 412.0), 150.0, &[other], A);
        assert_eq!(p, egui::pos2(500.0, 400.0 + g));
        // right next to it, tops flush
        let (p, _) = snap(egui::pos2(500.0 + lr::FLOAT_W + 15.0, 92.0), 150.0, &[other], A);
        assert_eq!(p, egui::pos2(500.0 + lr::FLOAT_W + g, 100.0));
        // left of it
        let (p, _) = snap(egui::pos2(500.0 - lr::FLOAT_W - 10.0, 250.0), 150.0, &[other], A);
        assert_eq!(p.x, 500.0 - lr::FLOAT_W - g);
        // above it (its bottom a gap above the other's top)
        let (p, _) = snap(egui::pos2(500.0, 100.0 - 150.0 - 14.0), 150.0, &[other], A);
        assert_eq!(p.y, 100.0 - 150.0 - g);
        // bottoms flush
        let (p, _) = snap(egui::pos2(500.0 + lr::FLOAT_W + g, 400.0 - 150.0 + 9.0), 150.0, &[other], A);
        assert_eq!(p.y, 400.0 - 150.0);
    }

    #[test]
    fn the_nearest_line_wins_and_nothing_goes_right_of_the_stack() {
        let other = Rect::from_min_size(egui::pos2(300.0, 100.0), egui::vec2(lr::FLOAT_W, 100.0));
        // 286 is 4 from the photo edge (282) and 14 from the other field (300): the photo edge wins
        let (p, _) = snap(egui::pos2(286.0, 600.0), 80.0, &[other], A);
        assert_eq!(p.x, 282.0);
        // right of the stack column: held at it (and back in the stack)
        let (p, stack) = snap(egui::pos2(1000.0, 600.0), 80.0, &[], A);
        assert_eq!(p.x, 900.0);
        assert!(stack);
    }

    #[test]
    fn fields_stay_in_the_window_when_it_shrinks() {
        // the stack column is the right edge of the bounds minus a field
        let bounds = Rect::from_min_max(egui::pos2(6.0, 46.0), egui::pos2(600.0 + lr::FLOAT_W, 600.0));
        // a place far outside a smaller window comes back in, the header reachable
        let p = clamp(egui::pos2(-500.0, 2000.0), 400.0, bounds, 600.0, lr::FLOAT_W);
        assert_eq!(p.x, 6.0);
        assert!(p.y + FLOAT_HEAD_H <= bounds.bottom() + 0.01);
        assert!(p.y >= bounds.top());
        // never right of the stack column
        let p = clamp(egui::pos2(700.0, 100.0), 100.0, bounds, 600.0, lr::FLOAT_W);
        assert_eq!(p.x, 600.0);
        // a window narrower than a field: at its left edge
        let tiny = Rect::from_min_max(egui::pos2(6.0, 46.0), egui::pos2(200.0, 120.0));
        let p = clamp(egui::pos2(100.0, 100.0), 300.0, tiny, 600.0, lr::FLOAT_W);
        assert_eq!(p, egui::pos2(6.0, 86.0));
    }

    #[test]
    fn a_field_keeps_its_height_and_catches_at_full() {
        // nothing chosen: as high as its content, within the room below
        assert_eq!(resolve_height(None, Some(300.0), 500.0), 300.0);
        assert_eq!(resolve_height(None, Some(300.0), 200.0), 200.0);
        assert_eq!(resolve_height(None, None, 400.0), 400.0);
        // a chosen height stays (also after closing and opening: it does not depend on anything shown before)
        assert_eq!(resolve_height(Some(120.0), Some(300.0), 500.0), 120.0);
        // near full (or beyond) it is full, never more than the content
        assert_eq!(resolve_height(Some(291.0), Some(300.0), 500.0), 300.0);
        assert_eq!(resolve_height(Some(450.0), Some(300.0), 500.0), 300.0);
        // never below one slider row
        assert_eq!(resolve_height(Some(5.0), Some(300.0), 500.0), MIN_BODY);
        // stored and read back
        let mut l = Layout::default();
        l.detach("presence");
        l.floating[0].height = Some(140.0);
        assert_eq!(crate::sections::store::tray_from_value(&crate::sections::store::tray_to_value(&l)).0, l);
    }

    #[test]
    fn a_grip_let_go_on_the_photo_detaches() {
        let tray = Rect::from_min_max(egui::pos2(900.0, 50.0), egui::pos2(1200.0, 800.0));
        assert!(!outside_tray(tray, egui::pos2(950.0, 300.0)));
        assert!(!outside_tray(tray, egui::pos2(895.0, 300.0)), "the gap next to the panel still counts as the panel");
        assert!(outside_tray(tray, egui::pos2(700.0, 300.0)));
    }

    #[test]
    fn stacked_fields_follow_each_other_with_a_gap() {
        assert_eq!(stack_places(&[100.0, 50.0, 10.0], 46.0), vec![46.0, 46.0 + 100.0 + lr::GAP, 46.0 + 150.0 + 2.0 * lr::GAP]);
        assert!(stack_places(&[], 46.0).is_empty());
    }

}

/// Tests: every section of tray `panel` – registered or drawn last frame, wherever it lies (tray, zone, field) – open
/// or closed in the model.
#[cfg(test)]
pub fn set_all_for_test(panel: &str, open: bool) {
    let mut keys = crate::sections::registry::default_order(panel);
    keys.extend(crate::sections::geometry::code_order(panel));
    for k in keys {
        crate::sections::runtime::set_open(&crate::panel_zones::item(panel, &k), open);
    }
}

/// Tests: the tray `panel` (rect), its docked slots (key, top, height) and where the gap is open (`Some(before)`).
#[cfg(test)]
pub fn tray_for_test(panel: &str) -> (Option<Rect>, Vec<(String, f32, f32)>, Option<Option<String>>) {
    let t = crate::sections::geometry::tray(panel).unwrap_or_default();
    (t.rect, t.slots, crate::sections::interact::gap(panel))
}
