//! Adjustable widths of the side panels (1.7): the 6-pt gap on the photo side of a panel is its grip; the gap above
//! the filmstrip likewise sets its height ([`strip_grip`]). Nothing is drawn at rest; after a short hover a short
//! rounded mark fades in in the middle of the gap ([`mark_rect`], [`lr::GRIP_MARK`], a little brighter while dragging),
//! the pointer turns into ↔ (↕) and a tooltip says what it does. Dragging changes the width live, within ±8 pt of the default it snaps to it (⌥ drags
//! freely), a double click restores the default. The widths are kept per panel, not per tool (no jump when the tool
//! changes), in `interfaceState.panelWidths` (`ui_memory.rs`), written once the mouse button is released.
//!
//! The width follows the pointer's absolute position relative to where the drag began (no summed deltas), and the
//! grip is evaluated before the panel is laid out, so panel and line move in the same frame (no trembling of the
//! sliding animation, whose factor stays at 1 while a panel is open).
//!
//! Small windows: the panels give way before the photo gets narrower than [`PHOTO_MIN`] ([`fit`]); the stored width
//! stays and comes back once the window is wide enough again.

use eframe::egui;
use serde_json::{json, Value};

use crate::lr;

/// Bounds of a panel's width (content, points).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spec {
    pub min: f32,
    pub std: f32,
    pub max: f32,
}

/// Smallest width of a side panel.
pub const PANEL_MIN: f32 = 200.0;

/// The left fach of every area (Photos, Develop, darkroom, Print): one width for all of them, so the left side does not
/// jump when the area changes.
pub const LEFT: Spec = Spec { min: PANEL_MIN, std: 264.0, max: 380.0 };
/// The right panel of every area that has one (Info in the grid, the editing panels, the darkroom's fach ABZUG): one
/// width, so the photo does not move when the area, the view or the tool changes. (Print has only the 120-pt page
/// overview on the right, which is a different thing.)
pub const RIGHT: Spec = Spec { min: PANEL_MIN, std: 320.0, max: 420.0 };

/// Narrowest photo area the panels leave in a small window. The photo toolbar below the photo keeps its fixed parts
/// down to this width – view (5 cells), "MEHR", the zoom percentage and the notice place, plus its zone gaps and
/// margins: about 334 pt (test `photo_min_holds_the_toolbar`) – so neither the toolbar nor the photo is cut. Below it
/// the photo would be smaller than a filmstrip row of thumbnails is wide, and the panels would only show lists.
pub const PHOTO_MIN: f32 = 360.0;
/// Snap distance to the default width.
const SNAP: f32 = 8.0;
/// Hit area of the grip around the middle of the gap (gap 6 ± 2).
const HIT_W: f32 = 10.0;
/// Hover time before the mark appears (seconds).
const HOVER_DELAY: f64 = 0.15;

/// The panels with an adjustable width: one on each side, the same in all areas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Left,
    Right,
}

impl Panel {
    pub fn spec(self) -> Spec {
        match self {
            Panel::Left => LEFT,
            Panel::Right => RIGHT,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Panel::Left => "left",
            Panel::Right => "right",
        }
    }
}

const ALL: [Panel; 2] = [Panel::Left, Panel::Right];

/// The widths the user chose (stored). Older versions kept one width per area (`edit`, `info`, `darkroomFilm`): the
/// ones of the Photos area (`left`, `edit`) are taken over, the others are dropped.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Widths {
    pub left: f32,
    pub right: f32,
}

impl Default for Widths {
    fn default() -> Self {
        Widths { left: LEFT.std, right: RIGHT.std }
    }
}

impl Widths {
    pub fn get(&self, p: Panel) -> f32 {
        match p {
            Panel::Left => self.left,
            Panel::Right => self.right,
        }
    }

    pub fn get_mut(&mut self, p: Panel) -> &mut f32 {
        match p {
            Panel::Left => &mut self.left,
            Panel::Right => &mut self.right,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Widths::default()
    }

    pub fn to_json(&self) -> Value {
        Value::Object(ALL.iter().map(|p| (p.key().to_string(), json!(self.get(*p).round()))).collect())
    }

    /// Missing or broken values fall back to the default one by one; values out of bounds are clamped.
    pub fn from_json(v: &Value) -> Self {
        let mut w = Widths::default();
        for p in ALL {
            // `edit` is the old name of the right width
            let old = (p == Panel::Right).then_some("edit");
            let x = std::iter::once(p.key()).chain(old).find_map(|k| v.get(k).and_then(Value::as_f64).filter(|x| x.is_finite()));
            if let Some(x) = x {
                let s = p.spec();
                *w.get_mut(p) = (x as f32).clamp(s.min, s.max);
            }
        }
        w
    }
}

/// Parse a test-only width without changing the remembered value.
fn test_width(value: Option<&str>, spec: Spec) -> Option<f32> {
    value?.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(spec.min, spec.max))
}

/// Widths that leave the photo at least [`PHOTO_MIN`] of `room` (window width minus everything that is neither a
/// panel nor the photo): each panel gives up the same share of what it has above its minimum; at the minimum the
/// panels stay (a window at its own minimum width may then leave the photo less). `panels`: (wanted, minimum).
pub fn fit(panels: &[(f32, f32)], room: f32) -> Vec<f32> {
    let want: f32 = panels.iter().map(|p| p.0).sum();
    let over = want - (room - PHOTO_MIN);
    let spare: f32 = panels.iter().map(|p| (p.0 - p.1).max(0.0)).sum();
    if over <= 0.0 || spare <= 0.0 {
        return panels.iter().map(|p| p.0).collect();
    }
    let k = (over / spare).min(1.0);
    panels.iter().map(|p| (p.0 - (p.0 - p.1).max(0.0) * k).floor()).collect()
}

/// Whether the centre and all requested panels fit at their minimum widths.
pub fn can_fit(panels: &[(f32, f32)], room: f32) -> bool {
    room >= PHOTO_MIN + panels.iter().map(|p| p.1).sum::<f32>()
}

/// New width while dragging (pure, tested): `start` width at the start of the drag, `moved` pointer travel towards
/// the photo… outward (positive = wider), `free` (⌥) without snapping. Returns the width and whether it snapped.
pub fn dragged_width(spec: Spec, start: f32, moved: f32, free: bool) -> (f32, bool) {
    let w = (start + moved).clamp(spec.min, spec.max).round();
    if !free && (w - spec.std).abs() <= SNAP && w != spec.std {
        return (spec.std, true);
    }
    (w, false)
}

/// "Leistenbreiten zurücksetzen" in the preferences: taken by the app at its next frame.
static RESET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn request_reset() {
    RESET.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[derive(Clone, Copy)]
struct Drag {
    start_w: f32,
    start_pos: f32,
}

/// Long side and thickness of the grip mark (points), and its corner radius.
pub const MARK_LEN: f32 = 32.0;
pub const MARK_THICK: f32 = 3.0;
const MARK_RADIUS: f32 = 1.5;
/// Fade of the mark in and out (seconds).
const MARK_FADE: f32 = 0.12;

/// Which way a grip drags: a gap between a side panel and the photo (sideways) or the gap above the filmstrip (up and
/// down).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Axis {
    Sideways,
    UpDown,
}

/// The grip mark: a short rounded bar in the middle of the gap, across the drag direction's gap (3 × 32 pt standing,
/// 32 × 3 pt lying), never a line along the whole panel. `center`: middle of the gap.
pub fn mark_rect(axis: Axis, center: egui::Pos2) -> egui::Rect {
    let size = match axis {
        Axis::Sideways => egui::vec2(MARK_THICK, MARK_LEN),
        Axis::UpDown => egui::vec2(MARK_LEN, MARK_THICK),
    };
    egui::Rect::from_center_size(center, size)
}

/// Colour of the mark: hovered [`lr::GRIP_MARK`], dragged [`lr::GRIP_MARK_ACTIVE`], the moment it snaps to the default
/// [`lr::TEXT`].
fn mark_colour(dragged: bool, flash: bool) -> egui::Color32 {
    if flash {
        lr::TEXT()
    } else if dragged {
        lr::GRIP_MARK_ACTIVE()
    } else {
        lr::GRIP_MARK()
    }
}

/// Test hook `GRAINEO_GRIP_SHOW="right=hover,strip=drag"` (with `GRAINEO_DATA_DIR`): shows the mark of these grips as
/// hovered or dragged without the pointer (screenshots). `Some(true)` = dragged.
fn forced_mark(key: &str) -> Option<bool> {
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return None;
    }
    let v = engine::env::var("GRAINEO_GRIP_SHOW").ok()?;
    v.split(',').find_map(|p| {
        let (k, m) = p.split_once('=')?;
        (k.trim() == key).then(|| m.trim() == "drag")
    })
}

/// A grip over `hit` (the gap, wider than drawn): hover delay, live dragging from the absolute pointer position
/// (`toward`: +1 if moving the pointer in the positive direction makes the value larger), snapping, double click to
/// the default, pointer ↔/↕, tooltip and the faded mark. `value`: the stored size, changed while dragging; `shown`: the
/// size drawn now. Returns the size to draw with now and whether a drag or double click ended in this frame (store
/// the value then).
#[allow(clippy::too_many_arguments)]
fn drag_grip(ctx: &egui::Context, id: egui::Id, key: &str, hit: egui::Rect, axis: Axis, toward: f32, spec: Spec, reset: f32, value: &mut f32, shown: f32, tip: &str) -> (f32, bool) {
    let forced = forced_mark(key);
    let mut now = shown;
    let mut done = false;
    egui::Area::new(id).order(egui::Order::Middle).fixed_pos(hit.min).constrain(false).show(ctx, |ui| {
        ui.set_min_size(hit.size());
        let (rect, resp) = ui.allocate_exact_size(hit.size(), egui::Sense::click_and_drag());
        let along = |p: egui::Pos2| if axis == Axis::Sideways { p.x } else { p.y };
        let pointer = ctx.input(|i| i.pointer.latest_pos().map(along));
        let free = ctx.input(|i| i.modifiers.alt);
        let mut snapped = false;
        if resp.drag_started() {
            // from where the button went down (egui starts a drag only after a few points of travel; counting from
            // there would lose them)
            if let Some(x) = ctx.input(|i| i.pointer.press_origin()).map(along).or(pointer) {
                ctx.data_mut(|d| d.insert_temp(id.with("drag"), Drag { start_w: shown, start_pos: x }));
            }
        }
        let drag = ctx.data(|d| d.get_temp::<Drag>(id.with("drag")));
        if resp.dragged() {
            if let (Some(d), Some(x)) = (drag, pointer) {
                let (w, s) = dragged_width(spec, d.start_w, toward * (x - d.start_pos), free);
                snapped = s;
                *value = w;
                now = w;
            }
        }
        if resp.drag_stopped() {
            ctx.data_mut(|d| d.remove::<Drag>(id.with("drag")));
            done = true;
        }
        if resp.double_clicked() {
            *value = reset;
            now = spec.std.min(spec.max);
            done = true;
        }
        // hover delay before the mark shows (moving across the gap shows nothing)
        let t = ctx.input(|i| i.time);
        let since = if resp.hovered() || resp.dragged() {
            let s = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id.with("hover"), || t));
            t - s
        } else {
            ctx.data_mut(|d| d.remove::<f64>(id.with("hover")));
            0.0
        };
        if resp.hovered() && since < HOVER_DELAY {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(HOVER_DELAY - since + 0.01));
        }
        if snapped && ctx.data(|d| d.get_temp::<bool>(id.with("snapped"))) != Some(true) {
            ctx.data_mut(|d| d.insert_temp(id.with("flash"), t));
        }
        ctx.data_mut(|d| d.insert_temp(id.with("snapped"), snapped));
        let flash = ctx.data(|d| d.get_temp::<f64>(id.with("flash"))).is_some_and(|f| t - f < 0.25);
        if flash {
            ctx.request_repaint();
        }
        if resp.hovered() || resp.dragged() {
            ctx.set_cursor_icon(if axis == Axis::Sideways { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
        }
        // the mark fades in and out; while dragging it rides with the edge (drawn this frame at the new size)
        let visible = resp.dragged() || since >= HOVER_DELAY || flash || forced.is_some();
        let alpha = ctx.animate_bool_with_time(id.with("mark"), visible, MARK_FADE);
        if alpha > 0.0 {
            let shift = toward * (now - shown);
            let c = rect.center();
            let center = if axis == Axis::Sideways { egui::pos2(c.x + shift, c.y) } else { egui::pos2(c.x, c.y + shift) };
            ui.painter().rect_filled(mark_rect(axis, center), MARK_RADIUS, mark_colour(resp.dragged() || forced == Some(true), flash).gamma_multiply(alpha));
        }
        if !resp.dragged() {
            lr::hover_tip(ui, &resp, tip);
        }
    });
    (now, done)
}

/// The grip of one panel. `outer_x`: the x of the panel's content edge away from the photo (fixed while dragging);
/// `toward`: +1 if the photo lies right of the panel (left panels), −1 for right panels; `shown`: the current
/// (possibly narrowed) width the panel is drawn with; `y`: vertical extent of the panel. Changes `width` (the stored
/// one) while dragging and returns the width to draw with now. Call before the panel is laid out.
/// `cap`: the widest this panel may get now (the photo keeps [`PHOTO_MIN`]).
#[allow(clippy::too_many_arguments)]
pub fn grip(ctx: &egui::Context, panel: Panel, outer_x: f32, toward: f32, y: egui::Rangef, width: &mut f32, shown: f32, cap: f32) -> f32 {
    let spec = panel.spec();
    let spec = Spec { max: spec.max.min(cap).max(spec.min), ..spec };
    let id = egui::Id::new(("panel-grip", panel.key()));
    let cx = outer_x + toward * (shown + lr::GAP / 2.0);
    let hit = egui::Rect::from_x_y_ranges(egui::Rangef::new(cx - HIT_W / 2.0, cx + HIT_W / 2.0), y);
    drag_grip(ctx, id, panel.key(), hit, Axis::Sideways, toward, spec, panel.spec().std, width, shown, "Ziehen: Breite · Doppelklick: Standard").0
}

/// Bounds of the filmstrip's height (with its gap above).
pub const STRIP: Spec = Spec { min: crate::filmstrip_layout::PANEL_MIN, std: crate::filmstrip_layout::PANEL_DEFAULT, max: crate::filmstrip_layout::PANEL_MAX };

/// The grip of the filmstrip: the gap above it (same behaviour as the panels' grips). `bottom`: the strip's lower edge
/// (fixed while dragging), `x`: its horizontal extent, `height`: its height (changed while dragging). Returns whether
/// the height should be stored now (drag ended, double click).
pub fn strip_grip(ctx: &egui::Context, bottom: f32, x: egui::Rangef, height: &mut f32) -> bool {
    let shown = *height;
    let cy = bottom - shown + lr::GAP / 2.0;
    let hit = egui::Rect::from_x_y_ranges(x, egui::Rangef::new(cy - HIT_W / 2.0, cy + HIT_W / 2.0));
    let (_, done) = drag_grip(ctx, egui::Id::new("filmstrip-grip"), "strip", hit, Axis::UpDown, -1.0, STRIP, STRIP.std, height, shown, "Ziehen: Höhe · Doppelklick: Standard");
    done
}

impl crate::App {
    /// The panels drawn beside the photo now (darkroom: film list and print column; else the left panel and the
    /// tool panel of the rail).
    fn panels_shown(&self, darkroom: bool) -> Vec<Panel> {
        let mut v = Vec::new();
        if darkroom {
            if self.print_room.open || !self.area_image_only() {
                if self.area_left_open() {
                    v.push(Panel::Left);
                }
                // Print has the page overview on the right, not a panel of this width
                if !self.print_room.open && if self.merge_area_active() { !self.merge_area.right_closed } else { self.darkroom_right_shown() } {
                    v.push(Panel::Right);
                }
            }
        } else {
            if self.left_open() || self.peek[2] {
                v.push(Panel::Left);
            }
            if self.show_right || self.peek[3] {
                v.push(Panel::Right);
            }
        }
        v
    }

    /// Window width minus everything that is neither a panel nor the photo: edge strips, gaps, rails and spine.
    fn panel_room_for(&self, ctx: &egui::Context, darkroom: bool, shown: &[Panel]) -> f32 {
        let g = lr::GAP;
        let fixed = if darkroom {
            // a rail on the left (the fach beside it), on the right one fach without rail
            let left = crate::rail_labels::width() + g + if shown.contains(&Panel::Left) { g } else { 0.0 };
            2.0 * g + left + g
        } else {
            let left = crate::rail_labels::width() + g + if shown.contains(&Panel::Left) { g } else { 0.0 };
            // with the tool panel open it joins the rail (one surface): one gap before it either way
            let right = g;
            2.0 * g + left + lr::RAIL_W + right
        };
        ctx.content_rect().width() - fixed
    }

    fn panel_room(&self, ctx: &egui::Context, darkroom: bool) -> f32 {
        self.panel_room_for(ctx, darkroom, &self.panels_shown(darkroom))
    }

    /// Check the minimum widths before opening a panel, leaving the other panels unchanged.
    pub(crate) fn can_open_panel(&self, panel: Panel) -> bool {
        let darkroom = self.area_view().is_area();
        let mut shown = self.panels_shown(darkroom);
        if shown.contains(&panel) { return true; }
        shown.push(panel);
        let panels: Vec<_> = shown.iter().map(|p| (self.panel_widths.get(*p), p.spec().min)).collect();
        can_fit(&panels, self.panel_room_for(&self.egui_ctx, darkroom, &shown))
    }

    pub(crate) fn request_panel_space(&mut self, panel: Panel) -> bool {
        if self.can_open_panel(panel) { return true; }
        self.notes.fault(crate::activity::Fault::new(crate::tr("Nicht genug Platz"), ""));
        false
    }

    /// Once per frame before the panels: the widths to draw with ([`fit`]).
    pub(crate) fn fit_panels(&mut self, ctx: &egui::Context, darkroom: bool, full: bool) {
        crate::layout_probe::begin_frame(if self.print_room.open { "print" } else if self.merge_area_active() { "merge" } else if darkroom { "darkroom" } else if self.in_grid() { "photos-grid" } else { "photos-single" });
        if RESET.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.panel_widths = Widths::default();
        }
        let mut now = self.panel_widths;
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            if let Some(width) = test_width(engine::env::var("GRAINEO_LEFT_WIDTH").ok().as_deref(), LEFT) { now.left = width; }
            if let Some(width) = test_width(engine::env::var("GRAINEO_RIGHT_WIDTH").ok().as_deref(), RIGHT) { now.right = width; }
        }
        if !full {
            let shown = self.panels_shown(darkroom);
            let list: Vec<(f32, f32)> = shown.iter().map(|p| (now.get(*p), p.spec().min)).collect();
            // Native windows cannot be resized below the space occupied by open panels and the centre.
            let fixed = ctx.content_rect().width() - self.panel_room_for(ctx, darkroom, &shown);
            let minimum = (PHOTO_MIN + fixed + list.iter().map(|p| p.1).sum::<f32>()).max(900.0);
            let id = egui::Id::new("side-panels-min-window");
            if ctx.data(|d| d.get_temp::<f32>(id)) != Some(minimum) {
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(minimum, 600.0)));
                ctx.data_mut(|d| d.insert_temp(id, minimum));
            }
            for (p, w) in shown.iter().zip(fit(&list, self.panel_room(ctx, darkroom))) {
                *now.get_mut(*p) = w;
            }
        }
        self.panel_now = now;
    }

    /// The widest panel `p` may get now, the other panels as they are drawn.
    pub(crate) fn panel_cap(&self, ctx: &egui::Context, p: Panel) -> f32 {
        let darkroom = self.area_view().is_area();
        let others: f32 = self.panels_shown(darkroom).iter().filter(|q| **q != p).map(|q| self.panel_now.get(*q)).sum();
        self.panel_room(ctx, darkroom) - PHOTO_MIN - others
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_width_is_clamped_and_rejects_bad_values() {
        assert_eq!(test_width(Some("200"), LEFT), Some(200.0));
        assert_eq!(test_width(Some("300"), LEFT), Some(300.0));
        assert_eq!(test_width(Some("999"), LEFT), Some(LEFT.max));
        assert_eq!(test_width(Some("NaN"), LEFT), None);
        assert_eq!(test_width(None, LEFT), None);
    }

    #[test]
    fn widths_round_trip_and_clamp() {
        let w = Widths { left: 300.0, right: 400.0 };
        assert_eq!(Widths::from_json(&w.to_json()), w);
        assert_eq!(Widths::from_json(&Value::Null), Widths::default());
        let broken = Widths::from_json(&json!({ "left": 10, "edit": 9999, "info": 250, "darkroomFilm": 290 }));
        // the old per-area widths are dropped, `edit` is the right width
        assert_eq!(broken, Widths { left: LEFT.min, right: RIGHT.max });
        assert_eq!(Widths::from_json(&json!({ "left": 300, "right": 350, "edit": 400 })), Widths { left: 300.0, right: 350.0 });
    }

    #[test]
    fn dragging_snaps_near_the_default() {
        assert_eq!(dragged_width(LEFT, 264.0, 6.0, false), (264.0, true));
        assert_eq!(dragged_width(LEFT, 264.0, 6.0, true), (270.0, false), "⌥ drags freely");
        assert_eq!(dragged_width(LEFT, 264.0, 20.0, false), (284.0, false));
        assert_eq!(dragged_width(LEFT, 264.0, -500.0, false), (LEFT.min, false));
        assert_eq!(dragged_width(RIGHT, 320.0, -50.0, false), (270.0, false));
        assert_eq!(dragged_width(RIGHT, 320.0, 500.0, false), (420.0, false));
    }

    /// The mark is short and rounded, in the middle of the gap, standing for side panels, lying for the filmstrip.
    #[test]
    fn grip_mark_is_short() {
        let c = egui::pos2(100.0, 200.0);
        let side = mark_rect(Axis::Sideways, c);
        assert_eq!((side.width(), side.height(), side.center()), (3.0, 32.0, c));
        let strip = mark_rect(Axis::UpDown, c);
        assert_eq!((strip.width(), strip.height()), (32.0, 3.0));
        assert!(MARK_RADIUS * 2.0 <= MARK_THICK);
    }

    #[test]
    fn strip_height_drags_within_bounds() {
        // dragging the strip's top edge up (pointer y smaller, `toward` −1) makes it taller
        assert_eq!(dragged_width(STRIP, 120.0, 60.0, false), (180.0, false));
        assert_eq!(dragged_width(STRIP, 120.0, -500.0, false), (STRIP.min, false));
        assert_eq!(dragged_width(STRIP, 120.0, 900.0, false), (STRIP.max, false));
        assert_eq!(dragged_width(STRIP, 120.0, 5.0, false), (120.0, true), "snaps to the default");
    }

    #[test]
    fn panels_give_way_to_the_photo() {
        // wide window: as wanted
        assert_eq!(fit(&[(300.0, 220.0), (400.0, 320.0)], 1500.0), vec![300.0, 400.0]);
        // 1000 wide: 1000 − 360 = 640 for both; 60 too much, taken in proportion to what is above the minimum
        let w = fit(&[(300.0, 220.0), (400.0, 320.0)], 1000.0);
        assert_eq!(w, vec![270.0, 370.0]);
        // tiny: both at their minimum, not below
        assert_eq!(fit(&[(300.0, 220.0), (400.0, 320.0)], 600.0), vec![220.0, 320.0]);
    }

    #[test]
    fn width_table_keeps_centre_and_panel_minimums() {
        for left in [false, true] {
            for right in [false, true] {
                let panels: Vec<_> = [(left, 300.0), (right, 420.0)].into_iter()
                    .filter_map(|(open, wanted)| open.then_some((wanted, PANEL_MIN))).collect();
                for room in (300..=1600).step_by(7) {
                    let room = room as f32;
                    let widths = fit(&panels, room);
                    assert!(widths.iter().all(|w| *w >= PANEL_MIN));
                    if can_fit(&panels, room) {
                        assert!(widths.iter().sum::<f32>() + PHOTO_MIN <= room);
                    } else {
                        assert!(room < PHOTO_MIN + panels.len() as f32 * PANEL_MIN);
                    }
                }
            }
        }
    }

    #[test]
    fn opening_a_side_without_room_is_rejected() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _lock = crate::ui_test::app_lock();
        let mut app = crate::App::new(&cc);
        app.tab = crate::Tab::Develop;
        app.set_left_open(false);
        app.set_right_open(true);
        let run = |width: f32, app: &mut crate::App| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))), ..Default::default() };
            let _ = crate::ui_test::run(&ctx, input, |_| { app.set_left_open(true); });
        };
        run(700.0, &mut app);
        assert!(!app.left_open());
        assert!(app.show_right);
        run(1000.0, &mut app);
        assert!(app.left_open());
        assert!(app.show_right);
    }

    #[test]
    fn photo_min_holds_the_toolbar() {
        // view (5 cells), "MEHR", zoom percentage, notice place, two zone gaps, plan gaps and the bar's margin
        let toolbar = lr::bar_cells_width(5, lr::BAR_CELL) + crate::toolbar_plan::MORE_W + crate::photo_toolbar::zoom_group_width(true, true) + 20.0 + 2.0 * 12.0 + 3.0 * crate::toolbar_plan::GAP + 8.0;
        assert!(toolbar <= PHOTO_MIN, "toolbar needs {toolbar}");
        assert!(toolbar > PHOTO_MIN - 40.0, "PHOTO_MIN is not much more than the toolbar needs ({toolbar})");
    }
}
