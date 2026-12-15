//! Owner of the side panels' open/closed state (F7/F8, the chevrons, the edge strips, the spine) and its memory
//! across restarts. The left panel keeps one state per view (user 11.12.2026): the library grid and the photo view
//! (single photo / Develop) each remember whether it is open, so closing it on a photo leaves the grid as it was, and
//! the next photo opens with the panel closed again. The darkroom's film list is a third value of the same owner
//! (`LeftPanel::darkroom`, F7 and the edge strip in the darkroom; it starts open when the file has none). Print has no
//! collapsible panel. The right panel is one value for all views (`to_grid`/`to_single_image` open it).
//!
//! One value `sidePanels` in `settings.json`, as the library's view (`library_view_memory.rs`):
//! `{"left": {"grid": bool, "photo": bool, "darkroom": bool}, "right": bool}`, written only when it changed and no
//! mouse button is held, on a background thread so the UI never waits for the file. Up to 1.9.2 `left` was one bool
//! for all views; it is read as the start value of the grid and the photo view.
//!
//! The panels hidden by the full preview (F) are not remembered; the file keeps the user's own choice. Unit tests build apps in parallel with one shared
//! settings file, so the memory is off in tests (the panels start open there, as before).

use serde_json::{json, Value};
use std::sync::Mutex;

const KEY: &str = "sidePanels";

/// A view whose left panel keeps its own open/closed state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LeftView {
    /// the library's grid (with its people, series and compare views)
    Grid,
    /// a photo on its own: single photo view / Develop (the darkroom keeps its own state)
    Photo,
}

/// Is the left panel open, per view. `grid`/`photo` are read and written only through `App::left_open` /
/// `App::set_left_open`, which pick the view shown now; `darkroom` (the film list) directly by the darkroom.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LeftPanel {
    pub grid: bool,
    pub photo: bool,
    pub darkroom: bool,
}

impl Default for LeftPanel {
    /// open in every view (as before 1.9.3)
    fn default() -> Self {
        LeftPanel { grid: true, photo: true, darkroom: true }
    }
}

impl LeftPanel {
    pub fn open(&self, view: LeftView) -> bool {
        match view {
            LeftView::Grid => self.grid,
            LeftView::Photo => self.photo,
        }
    }

    pub fn set(&mut self, view: LeftView, open: bool) {
        match view {
            LeftView::Grid => self.grid = open,
            LeftView::Photo => self.photo = open,
        }
    }
}

/// (left panel per view, right panel open)
pub type Panels = (LeftPanel, bool);

pub fn to_json(p: Panels) -> Value {
    json!({ "left": { "grid": p.0.grid, "photo": p.0.photo, "darkroom": p.0.darkroom }, "right": p.1 })
}

/// Fills in what `v` holds; missing or broken parts keep the value of `base`. A bool `left` (written up to 1.9.2,
/// one value for the grid and the photo view) becomes the value of both; the darkroom keeps `base` then.
pub fn merged(base: Panels, v: &Value) -> Panels {
    let l = v.get("left");
    let left = match l.and_then(Value::as_bool) {
        Some(open) => LeftPanel { grid: open, photo: open, darkroom: base.0.darkroom },
        None => {
            let view = |key: &str, base: bool| l.and_then(|l| l.get(key)).and_then(Value::as_bool).unwrap_or(base);
            LeftPanel { grid: view("grid", base.0.grid), photo: view("photo", base.0.photo), darkroom: view("darkroom", base.0.darkroom) }
        }
    };
    (left, v.get("right").and_then(Value::as_bool).unwrap_or(base.1))
}

/// Latest value waiting to be written; the writer holds the lock while writing, so the last change always wins.
static PENDING: Mutex<Option<Value>> = Mutex::new(None);

fn save(v: Value) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
    sysdirs::thread::background("panel-memory", || {
        let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = p.take() {
            library::settings::set(KEY, v);
        }
    });
}

impl crate::App {
    pub(crate) fn panel_snapshot(&self) -> LeftPanel {
        LeftPanel { grid: self.placement.view(crate::tool_placement::View::Library).left_open(), photo: self.placement.view(crate::tool_placement::View::Develop).left_open(), darkroom: self.darkroom_left_open }
    }

    /// At startup: open or close the side panels as at the end of the last session (before the test hooks).
    pub(crate) fn restore_panels(&mut self) {
        if cfg!(test) {
            return;
        }
        let p = merged((self.panel_snapshot(), self.show_right), &library::settings::value(KEY));
        self.darkroom_left_open = p.0.darkroom;
        self.show_right = p.1;
        let saved_placement = library::settings::value(crate::tool_placement::KEY);
        self.placement = crate::tool_placement::Placement::from_json(&saved_placement, &library::settings::value(KEY), &library::settings::value(crate::ui_memory::KEY));
        if saved_placement.is_null() || saved_placement.get("v").and_then(serde_json::Value::as_u64) == Some(1) {
            crate::ui_memory::save(crate::tool_placement::KEY, self.placement.to_json());
        }
        self.placement_saved = Some(self.placement.clone());
        self.panels_saved = Some((self.panel_snapshot(), self.show_right));
    }

    /// A test hook changed panels temporarily; keep those changes out of settings.
    pub(crate) fn panels_changed_by_the_app(&mut self) {
        if self.panels_saved.is_some() {
            self.panels_saved = Some((self.panel_snapshot(), self.show_right));
            self.placement_saved = Some(self.placement.clone());
        }
    }

    /// The view whose left panel state applies now: the grid, or a photo on its own (the darkroom is a photo view too,
    /// it draws its own panel instead).
    pub(crate) fn left_view(&self) -> LeftView {
        if self.in_grid() { LeftView::Grid } else { LeftView::Photo }
    }

    /// Is the left panel open in the view shown now?
    pub(crate) fn left_open(&self) -> bool {
        self.placement.view(self.placement_view()).left_open()
    }

    /// Open or close the left panel of the view shown now (the other view keeps its own state).
    pub(crate) fn set_left_open(&mut self, open: bool) {
        if open && !self.left_open() && !self.request_panel_space(crate::panel_width::Panel::Left) { return; }
        let view = self.placement_view();
        self.placement.view_mut(view).set_left_open(open);
    }

    /// Open or close the right panel, checking space only when it is opened.
    pub(crate) fn set_right_open(&mut self, open: bool) {
        let panel = crate::panel_width::Panel::Right;
        if open && !self.show_right && !self.request_panel_space(panel) { return; }
        self.show_right = open;
    }

    /// Before the left panel is drawn: when the view changed since the last frame (double click into a photo, Esc/G
    /// back to the grid, the module tabs …) the panel takes the new view's state at once, without sliding, so the
    /// photo or grid is laid out once at its final size.
    pub(crate) fn left_follow_view(&mut self, ctx: &eframe::egui::Context) {
        let view = self.left_view();
        if self.left_drawn_view.replace(view).is_some_and(|v| v != view) {
            crate::lr::slide_jump(ctx, "sources", self.left_open() || self.peek[2]);
        }
    }

    /// Empty start (user 07.12.2026): while there is no photo at all, the right panel (info) stays closed; once photos
    /// are there it opens by itself – unless the user had closed it (remembered) or opened/closed it meanwhile.
    /// `empty`: None while the library is still loading. The app's closing is not a choice of the user, so the file
    /// keeps the panel open while it is held closed ([`Self::remember_panels`]).
    pub(crate) fn empty_start_panels(&mut self, empty: Option<bool>) {
        let Some(empty) = empty else { return };
        if !self.right_empty_checked {
            self.right_empty_checked = true;
            if empty && self.show_right {
                self.show_right = false;
                self.right_held_empty = true;
            }
            return;
        }
        if self.right_held_empty && (self.show_right || !empty) {
            // opened by the user, or photos arrived
            self.set_right_open(true);
            self.right_held_empty = false;
        }
    }

    /// Once per frame: write the panels when they changed (not during the full preview, not while the mouse is down).
    pub(crate) fn remember_panels(&mut self, ctx: &eframe::egui::Context) {
        let p = (self.panel_snapshot(), self.show_right || self.right_held_empty);
        if self.panels_saved.is_none() || self.panels_saved == Some(p) || self.preview_full.is_some() || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        self.panels_saved = Some(p);
        save(to_json(p));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: Panels = (LeftPanel { grid: true, photo: true, darkroom: true }, true);

    fn left(grid: bool, photo: bool) -> LeftPanel {
        LeftPanel { grid, photo, darkroom: true }
    }

    #[test]
    fn panels_round_trip_through_settings_text() {
        for g in [true, false] {
            for p in [true, false] {
                for d in [true, false] {
                    for r in [true, false] {
                        let panels = (LeftPanel { grid: g, photo: p, darkroom: d }, r);
                        let text = serde_json::to_string_pretty(&json!({ KEY: to_json(panels) })).unwrap();
                        let back: Value = serde_json::from_str(&text).unwrap();
                        assert_eq!(merged(OPEN, &back[KEY]), panels);
                    }
                }
            }
        }
    }

    #[test]
    fn missing_or_broken_value_keeps_the_panels_open() {
        assert_eq!(merged(OPEN, &Value::Null), OPEN);
        assert_eq!(merged(OPEN, &json!({ "left": "no", "right": 0 })), OPEN);
        assert_eq!(merged(OPEN, &json!({ "left": { "grid": 1, "photo": null } })), OPEN);
        assert_eq!(merged(OPEN, &json!({ "right": false })), (left(true, true), false));
        assert_eq!(merged(OPEN, &json!({ "left": { "photo": false } })), (left(true, false), true));
    }

    #[test]
    fn darkroom_missing_starts_open() {
        // written by 1.9.3 test versions before the darkroom was remembered: the film list starts open
        assert_eq!(merged(OPEN, &json!({ "left": { "grid": false, "photo": false }, "right": true })), (left(false, false), true));
        assert_eq!(merged(OPEN, &json!({ "left": { "darkroom": false } })).0, LeftPanel { grid: true, photo: true, darkroom: false });
        assert_eq!(merged(OPEN, &json!({ "left": { "darkroom": "x" } })).0.darkroom, true);
    }

    #[test]
    fn the_shared_value_up_to_1_9_2_starts_every_view() {
        assert_eq!(merged(OPEN, &json!({ "left": false, "right": true })), (left(false, false), true));
        assert_eq!(merged(OPEN, &json!({ "left": true, "right": false })), (left(true, true), false));
    }

    #[test]
    fn each_view_keeps_its_own_state() {
        let mut l = LeftPanel::default();
        assert!(l.open(LeftView::Grid) && l.open(LeftView::Photo));
        l.set(LeftView::Photo, false);
        assert!(l.open(LeftView::Grid) && !l.open(LeftView::Photo));
        l.set(LeftView::Grid, false);
        l.set(LeftView::Photo, true);
        assert!(!l.open(LeftView::Grid) && l.open(LeftView::Photo));
    }
}
