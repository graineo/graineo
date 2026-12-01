//! Edit panel, concept B (1.7): sections can be pinned, re-sorted and detached as floating fields.
//!
//! - **Pinned** sections (pin in the header) stand at the top of their tray, always open, in the order the user drags
//!   them into by the grip ⋮⋮. The rest follows 12 pt below, collapsible as before. No headings for the two groups.
//! - **Detached** sections become floating fields (as wide as the panel, at least [`lr::FLOAT_W`], [`lr::PANEL_FLOAT`] over a blurred copy of the
//!   photo, see `float_backdrop`) left of the panel, top-aligned; further ones stack below with [`lr::GAP`]. A field is
//!   moved by its header and catches magnetically ([`SNAP`]) at the top of the panels, the left edge of the photo
//!   area and the edges of other fields ([`snap`]); dragged to the right edge it goes back into the stack. Its own
//!   button puts the section back into the panel at its former place (pinned stays pinned). A section is never shown
//!   twice: the code that draws a section draws it either in its slot of the panel or in its field.
//!
//! How it fits immediate mode: the trays call `lr::section*` in a fixed code order. Inside a [`scope`] the tray's
//! top-level sections are placed into slots instead of one below the other: each section knows its height from this
//! frame (sections drawn earlier) or the last one, so its slot is the sum of the heights above it in the display
//! order (pinned first). Content between two sections belongs to the section above it. Only a pinned section drawn
//! later in the code than sections below it can lag one frame behind a change of its height (a repaint follows).
//!
//! State per user in `settings.json` ([`KEY`], English keys): pinned sections and their order, detached sections with
//! their place (relative to the stack, so a smaller window keeps them in reach; always clamped into the window) and
//! whether they are collapsed. Missing or broken values fall back to the defaults ([`Layout::from_value`]).

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui;
use egui::{Pos2, Rect};

use crate::lr;

/// Key in `settings.json`: one layout per tray (`"edit"`, `"presets"` …).
pub const KEY: &str = "sectionLayout";
/// The darkroom's former tray "Rand" (1.7, before its section moved into "Abzug"); stored layouts are taken over.
pub const FORMER_BORDER_TRAY: &str = "darkroom-border";
/// Catch distance of a floating field (points).
pub const SNAP: f32 = 20.0;
/// Space between the pinned sections and the rest.
pub const GROUP_GAP: f32 = 20.0;
/// Height of the header of a floating field.
pub const FLOAT_HEAD_H: f32 = 34.0;

/// A detached section.
#[derive(Clone, Debug, PartialEq)]
pub struct Floating {
    /// key of the section ([`key_of`])
    pub section: String,
    /// place relative to the top of the stack (x from the stack column, y from the top of the panels); `None`: in the
    /// stack
    pub offset: Option<[f32; 2]>,
    pub collapsed: bool,
    /// height of the body set by its lower edge (points); `None`: as high as its content (within the window)
    pub height: Option<f32>,
}

/// Layout of one tray.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Layout {
    /// pinned sections, top to bottom
    pub pinned: Vec<String>,
    /// detached sections, in the order they were detached (the stack order)
    pub floating: Vec<Floating>,
}

impl Layout {
    /// The start layout of tray `panel`: in Edit the basic settings and presence are pinned (design).
    pub fn default_for(panel: &str) -> Self {
        match panel {
            "edit" => Layout { pinned: vec!["white_balance".into(), "tone".into(), "presence".into()], floating: Vec::new() },
            _ => Layout::default(),
        }
    }

    /// Read a stored layout; anything missing or of the wrong type is left out (never an error). A value that is not
    /// an object at all gives the default.
    pub fn from_value(panel: &str, v: &serde_json::Value) -> Self {
        let Some(o) = v.as_object() else { return Self::default_for(panel) };
        let mut l = Layout::default();
        if let Some(a) = o.get("pinned").and_then(|p| p.as_array()) {
            for s in a.iter().filter_map(|s| s.as_str()).flat_map(renamed) {
                if !s.is_empty() && !l.pinned.iter().any(|p| p == s) {
                    l.pinned.push(s.to_string());
                }
            }
        } else {
            l.pinned = Self::default_for(panel).pinned;
        }
        if let Some(a) = o.get("floating").and_then(|p| p.as_array()) {
            for f in a.iter().filter_map(|f| f.as_object()) {
                let Some(stored) = f.get("section").and_then(|s| s.as_str()).filter(|s| !s.is_empty()) else { continue };
                // a split section floats as its first part (the second goes back into the panel)
                let section = renamed(stored)[0];
                if l.floating.iter().any(|g| g.section == section) {
                    continue;
                }
                let num = |k: &str| f.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite()).map(|x| x as f32);
                let offset = match (num("x"), num("y")) {
                    (Some(x), Some(y)) => Some([x, y]),
                    _ => None,
                };
                let collapsed = f.get("collapsed").and_then(|c| c.as_bool()).unwrap_or(false);
                let height = num("h").filter(|h| *h > 0.0);
                l.floating.push(Floating { section: section.to_string(), offset, collapsed, height });
            }
        }
        l
    }

    /// The layout of tray `panel` from the stored object of all trays (`all`). The darkroom's former tray "Rand"
    /// ([`FORMER_BORDER_TRAY`], 1.7) went into the tray "Abzug": its pinned and floating sections join that one.
    pub fn from_stored(panel: &str, all: &serde_json::Value) -> Self {
        let mut l = Layout::from_value(panel, all.get(panel).unwrap_or(&serde_json::Value::Null));
        if panel == "darkroom-print" {
            if let Some(old) = all.get(FORMER_BORDER_TRAY) {
                let o = Layout::from_value(FORMER_BORDER_TRAY, old);
                for k in o.pinned {
                    if !l.pinned.contains(&k) {
                        l.pinned.push(k);
                    }
                }
                for f in o.floating {
                    if l.floating(&f.section).is_none() {
                        l.floating.push(f);
                    }
                }
            }
        }
        l
    }

    pub fn to_value(&self) -> serde_json::Value {
        let floating: Vec<serde_json::Value> = self
            .floating
            .iter()
            .map(|f| {
                let mut o = serde_json::json!({ "section": f.section, "collapsed": f.collapsed });
                if let Some([x, y]) = f.offset {
                    o["x"] = serde_json::json!((x * 10.0).round() / 10.0);
                    o["y"] = serde_json::json!((y * 10.0).round() / 10.0);
                }
                if let Some(h) = f.height {
                    o["h"] = serde_json::json!(h.round());
                }
                o
            })
            .collect();
        serde_json::json!({ "pinned": self.pinned, "floating": floating })
    }

    pub fn is_pinned(&self, key: &str) -> bool {
        self.pinned.iter().any(|p| p == key)
    }

    pub fn floating(&self, key: &str) -> Option<&Floating> {
        self.floating.iter().find(|f| f.section == key)
    }

    /// Pin or unpin (a newly pinned section goes to the end of the pinned group).
    pub fn toggle_pin(&mut self, key: &str) {
        if self.is_pinned(key) {
            self.pinned.retain(|p| p != key);
        } else {
            self.pinned.push(key.to_string());
        }
    }

    /// Move pinned section `key` to position `to` of the pinned group (counted without `key` itself).
    pub fn move_pinned(&mut self, key: &str, to: usize) {
        if !self.is_pinned(key) {
            return;
        }
        self.pinned.retain(|p| p != key);
        let to = to.min(self.pinned.len());
        self.pinned.insert(to, key.to_string());
    }

    pub fn detach(&mut self, key: &str) {
        if self.floating(key).is_none() {
            self.floating.push(Floating { section: key.to_string(), offset: None, collapsed: false, height: None });
        }
    }

    /// Back into the panel (at its former place: pinned stays pinned).
    pub fn redock(&mut self, key: &str) {
        self.floating.retain(|f| f.section != key);
    }
}

/// Keys of sections that were split or renamed (1.7, reordered Edit tray): a stored `basic` stands for white balance
/// and tone, `details` for sharpening and noise. Keys folded from former titles (before they had a fixed key) map to
/// the current ones. Other keys stay as they are; a key no section uses any more is never drawn (no empty field).
pub fn renamed(key: &str) -> Vec<&str> {
    match key {
        "basic" | "grundeinstellungen" => vec!["white_balance", "tone"],
        "details" => vec!["sharpening", "noise"],
        "farbstiche" | "ausgebrannte_lichter" => vec!["color_casts"],
        "farbtonung" => vec!["color_grading"],
        "s_w_mischung_sensorschichten" | "s_w_mischung" => vec!["bw_layer_mix"],
        k => vec![k],
    }
}

/// English key of a section title (stored in `settings.json`; the titles are German translation keys).
pub fn key_of(title: &str) -> String {
    let known = match title {
        "Weißabgleich" => "white_balance",
        "Tonwert" => "tone",
        "Präsenz" => "presence",
        // renamed sections keep their stored key
        "Ausgebrannte Lichter" => "color_casts",
        "Tonwert-Equalizer" => "tone_equalizer",
        "Gradationskurve" => "tone_curve",
        "S/W-Mischung" => "bw_layer_mix",
        "Farbmischer" => "color_mixer",
        "Hauttöne" => "skin_tones",
        "Kalibrierung" => "calibration",
        "Farbtonung" => "color_grading",
        "Effekte" => "effects",
        "Schichtmischer" => "layer_mixer",
        "Objektivkorrekturen" => "lens",
        "Schärfen" => "sharpening",
        "Rauschen" => "noise",
        "Navigator" => "navigator",
        "Vorgaben" => "presets",
        "Verlauf" => "history",
        "Bewertung" => "rating",
        "Metadaten" => "metadata",
        "Aufnahmedetails" => "capture_details",
        "KI" => "ai",
        "Personen" => "people",
        "Stichwörter" => "keywords",
        "Sammlungen" => "collections",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    // others: the title folded to ASCII (stable, no translation involved)
    let mut out = String::new();
    for c in title.chars() {
        match c {
            'ä' | 'Ä' => out.push_str("ae"),
            'ö' | 'Ö' => out.push_str("oe"),
            'ü' | 'Ü' => out.push_str("ue"),
            'ß' => out.push_str("ss"),
            c if c.is_ascii_alphanumeric() => out.push(c.to_ascii_lowercase()),
            _ => {
                if !out.ends_with('_') && !out.is_empty() {
                    out.push('_');
                }
            }
        }
    }
    out.trim_end_matches('_').to_string()
}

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

/// Distance the pointer has to move with the button held on a section header before the header is dragged (below
/// it the press stays a click: open/close; a small tremble starts nothing).
pub const HEAD_DRAG_THRESHOLD: f32 = 4.5;
/// Duration of the lift when a header starts being dragged, and of its glide into place when let go (s).
pub const LIFT_TIME: f64 = 0.14;
pub const SETTLE_TIME: f64 = 0.15;

/// A press on a section header that is being followed: where it began and whether it became a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeadPress {
    pub at: Pos2,
    pub dragging: bool,
}

/// What a press on a section header did this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadGesture {
    None,
    /// let go without moving past the threshold: open/close
    Toggle,
    DragStart,
    Dragging,
    DragEnd,
}

/// One frame of a press on a section header: `pressed` the button went down on the header (not on one of its
/// buttons) this frame, `down` it is held, `pos` the pointer.
pub fn head_step(st: Option<HeadPress>, pressed: bool, down: bool, pos: Option<Pos2>) -> (Option<HeadPress>, HeadGesture) {
    if pressed {
        if let Some(p) = pos {
            return (Some(HeadPress { at: p, dragging: false }), HeadGesture::None);
        }
    }
    let Some(mut s) = st else { return (None, HeadGesture::None) };
    if !down {
        return (None, if s.dragging { HeadGesture::DragEnd } else { HeadGesture::Toggle });
    }
    if s.dragging {
        return (Some(s), HeadGesture::Dragging);
    }
    if pos.is_some_and(|p| p.distance(s.at) > HEAD_DRAG_THRESHOLD) {
        s.dragging = true;
        return (Some(s), HeadGesture::DragStart);
    }
    (Some(s), HeadGesture::None)
}

/// Ease-out (cubic) of `t` in 0…1.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Phase of the drag of a section header this frame (from [`head_step`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragPhase {
    Idle { hovered: bool },
    Start(Pos2),
    Move,
    End,
}

/// Insertion index of a dragged pinned section: `tops`/`heights` of the other pinned sections (display order),
/// `y` the pointer.
pub fn drop_index(tops: &[f32], heights: &[f32], y: f32) -> usize {
    tops.iter().zip(heights).position(|(t, h)| y < t + h / 2.0).unwrap_or(tops.len())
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
    Docked { key: String, pinned: bool },
    /// in its floating field
    Floating { key: String, collapsed: bool },
    /// in a zone of a side panel (`panel_zones`): side and frame index
    Zone { key: String, side: crate::panel_zones::Side, zone: usize },
    /// not drawn: a docked section while only the fields of a tray are drawn ([`fields_only`])
    Skip,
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
    order: Vec<String>,
    /// > 0 while the body of a docked or floating section is drawn (nested sections are plain)
    depth: usize,
    enabled: bool,
    /// only the floating fields are drawn (the tray itself is not shown, [`fields_only`])
    fields_only: bool,
    /// the largest gap opened this frame while re-sorting (the tray is that much longer)
    max_shift: f32,
}

#[derive(Default)]
struct Runtime {
    layouts: HashMap<String, Layout>,
    scope: Option<Scope>,
    /// heights and code order of the sections of each tray in the last frame
    heights: HashMap<String, HashMap<String, f32>>,
    order: HashMap<String, Vec<String>>,
    /// pinned slots of the last frame per tray (key, top, height), for the drop target while re-sorting
    pinned_slots: HashMap<String, Vec<(String, f32, f32)>>,
    /// heights of the floating fields (tray, key)
    field_heights: HashMap<(String, String), f32>,
    /// fields drawn last frame and this one (tray, key, rect), in stack order
    fields_prev: Vec<(String, String, Rect)>,
    fields: Vec<(String, String, Rect)>,
    geometry: Option<Geometry>,
    /// pinned section being re-sorted: tray and key
    sorting: Option<(String, String)>,
    /// floating field being moved
    moving: Option<Moving>,
    /// content height of each field's body (tray, key), measured whenever it is open: the height it gets back when it
    /// is opened again, and the "full" height its lower edge catches at
    field_content: HashMap<(String, String), f32>,
    /// field whose height is being dragged at its lower edge: tray, key and the height the pointer asks for (not
    /// caught yet)
    resizing: Option<(String, String, f32)>,
    /// the docked part of each tray last frame (left, top of the first section, width, bottom): the drag of a grip
    /// leaves it to the left to detach
    trays: HashMap<String, Rect>,
    /// a pinned section being dragged by its grip: where the pointer held its header (offset from the header's
    /// top left), the header's size and its title
    grab: Option<(egui::Vec2, egui::Vec2, String)>,
    /// when the drag began (the lift of the copy)
    lift_t0: f64,
    /// the drag was cancelled with Escape: the rest of it is ignored until the button is let go
    cancelled: bool,
    /// re-sorting pinned sections: tray and the key the dragged one would go before (`None`: at the end of the
    /// pinned block); no gap when it would stay where it is
    drop_before: Option<(String, Option<String>)>,
    /// a let-go copy gliding into its place: tray, key, where it was let go, when, title
    settle: Option<(String, String, Rect, f64, String)>,
}

thread_local!(static RT: RefCell<Runtime> = RefCell::new(Runtime::default()));

fn with<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    RT.with(|r| f(&mut r.borrow_mut()))
}

fn layout_mut<'a>(rt: &'a mut Runtime, panel: &str) -> &'a mut Layout {
    rt.layouts.entry(panel.to_string()).or_insert_with(|| {
        Layout::from_stored(panel, &library::settings::value(KEY))
    })
}

/// The layout of tray `panel`.
pub fn layout(panel: &str) -> Layout {
    with(|rt| layout_mut(rt, panel).clone())
}

/// Change the layout of tray `panel` and store it.
pub fn change(panel: &str, f: impl FnOnce(&mut Layout)) {
    let all = with(|rt| {
        f(layout_mut(rt, panel));
        rt.layouts.clone()
    });
    let mut v = crate::ui_memory::value(KEY);
    if !v.is_object() {
        v = serde_json::json!({});
    }
    for (p, l) in all {
        v[p] = l.to_value();
    }
    crate::ui_memory::save(KEY, v);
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

/// A new frame: the fields of the last one are remembered for stacking and catching.
pub fn begin_frame() {
    with(|rt| {
        rt.fields_prev = std::mem::take(&mut rt.fields);
        // no right panel this frame: no fields either (they sit beside it)
        rt.geometry = None;
    });
}

/// Rectangles of the floating fields drawn this frame (the info bar keeps clear of them).
pub fn field_rects() -> Vec<Rect> {
    with(|rt| rt.fields.iter().map(|f| f.2).collect())
}

/// Any field drawn this frame (or a drag running)?
pub fn any_field() -> bool {
    with(|rt| !rt.fields.is_empty() || rt.moving.is_some())
}

/// Wrap the sections of tray `panel` (inside its scroll area): pinned ones first, detached ones as fields.
pub fn scope<R>(ui: &mut egui::Ui, panel: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let r = ui.max_rect();
    crate::panel_zones::tray_drawn(panel);
    let fields_only = FIELDS_ONLY.with(|f| f.get());
    // fields of a hidden tray are drawn in an invisible (and therefore disabled) Ui: the fields themselves stay usable
    let enabled = ui.is_enabled() || fields_only;
    let outer = with(|rt| {
        rt.scope.replace(Scope { panel: panel.to_string(), left: r.left(), width: ui.available_width(), y0: None, current: None, heights: HashMap::new(), order: Vec::new(), depth: 0, enabled, fields_only, max_shift: 0.0 })
    });
    let result = add(ui);
    let s = with(|rt| std::mem::replace(&mut rt.scope, outer));
    if let Some(s) = s {
        finish(ui, s);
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
/// docked sections are skipped, nothing of its slots or heights is remembered.
pub fn fields_only(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let rect = ui.max_rect();
    let mut hidden = ui.new_child(egui::UiBuilder::new().max_rect(rect).invisible());
    FIELDS_ONLY.with(|f| f.set(true));
    add(&mut hidden);
    FIELDS_ONLY.with(|f| f.set(false));
}

/// Inside a tray scope (not inside a section's body)? Category bands are left out there: the order is the user's.
pub fn in_scope() -> bool {
    with(|rt| rt.scope.as_ref().is_some_and(|s| s.depth == 0))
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
    let slot = with(|rt| {
        let panel = rt.scope.as_ref().filter(|s| s.depth == 0).map(|s| s.panel.clone())?;
        let layout = layout_mut(rt, &panel).clone();
        // moved into a zone of a side panel: drawn there; while that panel is not on screen (closed, a narrow window)
        // the section stays in its tray, so its controls are never out of reach
        if let Some((side, zone, true)) = crate::panel_zones::placement(&panel, &key) {
            let s = rt.scope.as_mut()?;
            if !s.order.contains(&key) {
                s.order.push(key.clone());
            }
            s.depth += 1;
            return Some((Placement::Zone { key, side, zone }, None));
        }
        if let Some(f) = layout.floating(&key) {
            let s = rt.scope.as_mut()?;
            s.depth += 1;
            if !s.order.contains(&key) {
                s.order.push(key.clone());
            }
            return Some((Placement::Floating { key, collapsed: f.collapsed }, None));
        }
        if rt.scope.as_ref().is_some_and(|s| s.fields_only) {
            return Some((Placement::Skip, None));
        }
        let prev_heights = rt.heights.get(&panel).cloned().unwrap_or_default();
        let prev_order = rt.order.get(&panel).cloned().unwrap_or_default();
        let s = rt.scope.as_mut()?;
        // the section above is complete now: its height includes the content after it
        if let Some((k, top)) = s.current.take() {
            s.heights.insert(k, (cursor - top).max(0.0));
        }
        let y0 = *s.y0.get_or_insert(cursor);
        if !s.order.contains(&key) {
            s.order.push(key.clone());
        }
        let height = |k: &String| s.heights.get(k).or(prev_heights.get(k)).copied().unwrap_or(0.0);
        let away = |k: &String| layout.floating(k).is_some() || crate::panel_zones::in_zone(&panel, k);
        let present = |k: &String| (s.order.contains(k) || prev_order.contains(k)) && !away(k);
        let pinned: Vec<&String> = layout.pinned.iter().filter(|k| present(k)).collect();
        let pinned_total: f32 = pinned.iter().map(|k| height(k)).sum();
        let is_pinned = layout.is_pinned(&key);
        let top = if is_pinned {
            y0 + pinned.iter().take_while(|k| ***k != key).map(|k| height(k)).sum::<f32>()
        } else {
            let gap = if pinned.is_empty() { 0.0 } else { GROUP_GAP };
            let above: f32 = s.order.iter().take_while(|k| **k != key).filter(|k| !layout.is_pinned(k) && !away(k)).map(height).sum();
            y0 + pinned_total + gap + above
        };
        // re-sorting: the sections from the insertion point on move down softly by a header's height (a gap opens
        // where the dragged one would go)
        let opens = rt.drop_before.as_ref().filter(|(p, _)| *p == panel).is_some_and(|(_, before)| {
            // everything from the section it would go before on (the dragged one's own gap too, when it lies after)
            match before {
                Some(b) => !is_pinned || pinned.iter().position(|k| **k == key) >= pinned.iter().position(|k| *k == b),
                None => !is_pinned,
            }
        });
        let shift = lr::SECTION_HEAD_H * ease_out(ctx.animate_bool_with_time(egui::Id::unique(("section-gap", panel.as_str(), key.as_str())), opens, LIFT_TIME as f32));
        let s = rt.scope.as_mut()?;
        let top = top + shift;
        s.max_shift = s.max_shift.max(shift);
        s.current = Some((key.clone(), top));
        s.depth += 1;
        Some((Placement::Docked { key, pinned: is_pinned }, Some((top, s.left))))
    });
    let Some((placement, at)) = slot else { return Placement::Plain };
    if let Some((top, left)) = at {
        ui.advance_cursor_after_rect(Rect::from_min_max(egui::pos2(left, top - spacing), egui::pos2(left, top - spacing)));
    }
    placement
}

/// Inside the slot of a docked section (just placed): is `y` the tray's top (the first section)? `None` outside a tray.
pub fn at_tray_top(y: f32) -> Option<bool> {
    with(|rt| rt.scope.as_ref().filter(|s| s.depth == 1 && !s.fields_only).and_then(|s| s.y0).map(|y0| (y - y0).abs() < 1.0))
}

/// The body of a docked or floating section is done.
pub fn leave() {
    with(|rt| {
        if let Some(s) = rt.scope.as_mut() {
            s.depth = s.depth.saturating_sub(1);
        }
    });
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
    let Some(y0) = s.y0 else { return };
    let layout = layout(&s.panel);
    let docked = |k: &&String| layout.floating(k).is_none() && !crate::panel_zones::in_zone(&s.panel, k);
    let pinned: Vec<&String> = layout.pinned.iter().filter(|k| s.order.contains(k)).filter(docked).collect();
    let pinned_total: f32 = pinned.iter().map(|k| s.heights.get(*k).copied().unwrap_or(0.0)).sum();
    let rest: f32 = s.order.iter().filter(|k| !layout.is_pinned(k)).filter(docked).map(|k| s.heights.get(k).copied().unwrap_or(0.0)).sum();
    let gap = if pinned.is_empty() || rest == 0.0 { 0.0 } else { GROUP_GAP };
    let bottom = y0 + pinned_total + gap + rest + s.max_shift;
    // the pinned slots (for the drop line while re-sorting)
    let mut slots = Vec::new();
    let mut y = y0;
    for k in &pinned {
        let h = s.heights.get(*k).copied().unwrap_or(0.0);
        slots.push(((*k).clone(), y, h));
        y += h;
    }
    let changed = with(|rt| {
        let old = rt.heights.insert(s.panel.clone(), s.heights.clone()).unwrap_or_default();
        rt.order.insert(s.panel.clone(), s.order.clone());
        rt.pinned_slots.insert(s.panel.clone(), slots.clone());
        old.len() != s.heights.len() || s.heights.iter().any(|(k, h)| old.get(k).is_none_or(|o| (o - h).abs() > 0.5))
    });
    if changed {
        ui.ctx().request_repaint();
    }
    // between the pinned block and the other sections only more air: the next header brings its own hairline (one
    // line, not two; user 30.11.2026)
    let spacing = ui.spacing().item_spacing.y;
    let r = Rect::from_min_max(egui::pos2(s.left, y0), egui::pos2(s.left + s.width, (bottom - spacing).max(y0)));
    ui.advance_cursor_after_rect(r);
    with(|rt| rt.trays.insert(s.panel.clone(), r));
    // re-sorting: a gap opens where the section would go (not while the pointer is out on the photo: letting go there
    // detaches the section, see `sort_drag`), only for a pinned section of this tray while the pointer is over the
    // tray: elsewhere `panel_zones` shows where it would go
    let sorting = with(|rt| rt.sorting.clone()).filter(|(p, k)| *p == s.panel && layout.is_pinned(k) && !crate::panel_zones::in_zone(p, k));
    let pointer = test_drag(ui.ctx()).map(|t| t.1).or(ui.ctx().pointer_latest_pos());
    let mut before = None;
    if let (Some((_, key)), Some(p)) = (sorting, pointer.filter(|p| !outside_tray(r, *p) && crate::panel_zones::over_right_home(*p))) {
        let own = slots.iter().position(|(k, ..)| *k == key);
        let others: Vec<&(String, f32, f32)> = slots.iter().filter(|(k, ..)| *k != key).collect();
        let tops: Vec<f32> = others.iter().map(|o| o.1).collect();
        let hs: Vec<f32> = others.iter().map(|o| o.2).collect();
        let i = drop_index(&tops, &hs, p.y);
        // where it already is: no gap
        if own != Some(i) {
            before = Some((s.panel.clone(), others.get(i).map(|o| o.0.clone())));
        }
    }
    let changed = with(|rt| {
        let was = rt.drop_before.clone();
        if before.is_some() || rt.drop_before.as_ref().is_some_and(|(p, _)| *p == s.panel) {
            rt.drop_before = before.clone();
        }
        was != rt.drop_before
    });
    if changed || s.max_shift > 0.0 {
        ui.ctx().request_repaint();
    }
}

/// Is the pointer `p` out of the tray `tray` to the left (over the photo)? Letting a grip go there detaches the
/// section as a floating field.
pub fn outside_tray(tray: Rect, p: Pos2) -> bool {
    p.x < tray.left() - 2.0 * lr::GAP - 4.0
}

/// Dragging by the grip: started, running, ended (a section of tray `panel`). `head`: the section's header, `title` its
/// title. While dragging (user 29.11.2026: one has to see that something is held and where it can go) the pointer is
/// a closed hand, a translucent copy of the header follows it, the section itself is dimmed and a line marks where it
/// would go. Over a zone of a side panel, over "Neuer Bereich" or (from a zone) back over the tray `panel_zones` takes
/// it ([`crate::panel_zones::drag_update`]); a pinned section over its tray is re-sorted among the pinned ones; out on
/// the photo the copy becomes the outline of a floating field with a hint, and letting go there detaches the section
/// at that place.
pub fn sort_drag(ctx: &egui::Context, panel: &str, key: &str, phase: DragPhase, head: Rect, title: &str) {
    let item = crate::panel_zones::item(panel, key);
    let movable = crate::panel_zones::movable(panel);
    let now = ctx.input(|i| i.time);
    // test hook (screenshots of a drag without the mouse): the header of `key` counts as held at the given point
    if let Some((_, p)) = test_drag(ctx).filter(|(k, _)| k == key) {
        let held = with(|rt| rt.sorting.as_ref().is_some_and(|s| s.1 == key));
        with(|rt| {
            if !held {
                rt.lift_t0 = now;
            }
            rt.sorting = Some((panel.to_string(), key.to_string()));
            rt.grab = Some((egui::vec2(24.0, head.height() / 2.0), head.size(), title.to_string()));
        });
        if test_release().is_some_and(|t| now >= t) {
            TEST_DROPPED.store(true, std::sync::atomic::Ordering::Relaxed);
            let from = ghost_rect(p, egui::vec2(24.0, head.height() / 2.0), head.size(), with(|rt| rt.trays.get(panel).copied()));
            with(|rt| {
                rt.sorting = None;
                rt.grab = None;
                rt.drop_before = None;
                rt.settle = Some((panel.to_string(), key.to_string(), from, now, title.to_string()));
            });
            // let go as a real drop: into a zone / the tray, or out on the photo a floating field
            let tray = with(|rt| rt.trays.get(panel).copied());
            if !(movable && crate::panel_zones::drag_end(&item, p)) && over_photo(tray, p) {
                detach_at(panel, key, &item, p, egui::vec2(24.0, head.height() / 2.0));
            }
            ctx.request_repaint();
            return;
        }
        if movable {
            crate::panel_zones::drag_update(&item, p);
        }
        let tray = with(|rt| rt.trays.get(panel).copied());
        paint_ghost(ctx, p, egui::vec2(24.0, head.height() / 2.0), head.size(), title, tray, lift(now, with(|rt| rt.lift_t0)));
        ctx.request_repaint();
        return;
    }
    match phase {
        DragPhase::Start(at) => with(|rt| {
            rt.sorting = Some((panel.to_string(), key.to_string()));
            rt.grab = Some((at - head.min, head.size(), title.to_string()));
            rt.lift_t0 = now;
            rt.cancelled = false;
        }),
        DragPhase::Idle { hovered } => {
            if hovered {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }
            return;
        }
        _ => {}
    }
    let cancelled = with(|rt| rt.cancelled);
    if matches!(phase, DragPhase::Start(_) | DragPhase::Move) && !cancelled {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            // Escape: the copy glides back, nothing moves
            cancel(ctx, panel, key, &item);
            return;
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        ctx.request_repaint();
        if let (Some(p), Some((off, size, title))) = (ctx.pointer_latest_pos(), with(|rt| rt.grab.clone())) {
            if movable {
                crate::panel_zones::drag_update(&item, p);
            }
            let tray = with(|rt| rt.trays.get(panel).copied());
            paint_ghost(ctx, p, off, size, &title, tray, lift(now, with(|rt| rt.lift_t0)));
        }
        return;
    }
    if phase != DragPhase::End {
        return;
    }
    if cancelled {
        with(|rt| rt.cancelled = false);
        return;
    }
    let (slots, tray, grab) = with(|rt| {
        rt.sorting = None;
        rt.drop_before = None;
        (rt.pinned_slots.get(panel).cloned().unwrap_or_default(), rt.trays.get(panel).copied(), rt.grab.take())
    });
    let Some(p) = ctx.pointer_latest_pos() else { return };
    let photo = over_photo(tray, p);
    if let (false, Some((off, size, title))) = (photo, &grab) {
        // the copy glides from where it was let go into the section's place (new or old)
        let from = ghost_rect(p, *off, *size, tray);
        with(|rt| rt.settle = Some((panel.to_string(), key.to_string(), from, now, title.clone())));
        ctx.request_repaint();
    }
    // into a zone, a new zone or back into the tray
    if movable && crate::panel_zones::drag_end(&item, p) {
        return;
    }
    if photo {
        detach_at(panel, key, &item, p, grab.map_or(egui::Vec2::ZERO, |g| g.0));
        return;
    }
    // re-sorting the pinned sections (only over the tray, only a pinned section that is in it)
    if !crate::panel_zones::over_right_home(p) || crate::panel_zones::in_zone(panel, key) || !layout(panel).is_pinned(key) {
        return;
    }
    let others: Vec<&(String, f32, f32)> = slots.iter().filter(|(k, ..)| k != key).collect();
    let tops: Vec<f32> = others.iter().map(|o| o.1).collect();
    let hs: Vec<f32> = others.iter().map(|o| o.2).collect();
    let i = drop_index(&tops, &hs, p.y);
    // the index among the visible pinned sections, mapped onto the stored list (which may hold others)
    let l = layout(panel);
    let target = match others.get(i) {
        Some(o) => l.pinned.iter().filter(|k| *k != key).position(|k| *k == o.0).unwrap_or(l.pinned.len()),
        None => l.pinned.len(),
    };
    change(panel, |l| l.move_pinned(key, target));
}

/// The drag was cancelled (Escape): the copy glides back, the gaps close, nothing moves.
fn cancel(ctx: &egui::Context, panel: &str, key: &str, item: &str) {
    let now = ctx.input(|i| i.time);
    let p = ctx.pointer_latest_pos();
    with(|rt| {
        let tray = rt.trays.get(panel).copied();
        if let (Some(p), Some((off, size, title))) = (p, rt.grab.take()) {
            rt.settle = Some((panel.to_string(), key.to_string(), ghost_rect(p, off, size, tray), now, title));
        }
        rt.sorting = None;
        rt.drop_before = None;
        rt.cancelled = true;
    });
    crate::panel_zones::drag_cancel(item);
    ctx.request_repaint();
}

/// Strength of the lift (0…1, eased) `now`, the drag having begun at `t0`.
fn lift(now: f64, t0: f64) -> f32 {
    ease_out(((now - t0) / LIFT_TIME) as f32)
}

/// Where the copy of a dragged header is inside a panel: in the column under the pointer (its zone, else the tray),
/// following it up and down.
fn ghost_rect(p: Pos2, off: egui::Vec2, size: egui::Vec2, tray: Option<Rect>) -> Rect {
    let (x, w) = crate::panel_zones::column_at(p).or(tray.map(|t| (t.left(), size.x))).unwrap_or((p.x - off.x, size.x));
    Rect::from_min_size(egui::pos2(x, p.y - off.y), egui::vec2(w, size.y))
}

/// A header lifted off its panel (`k` 0…1: how far): a little larger, a soft shadow a little below it, a slightly
/// lighter ground, translucent.
pub fn paint_lifted(ctx: &egui::Context, r: Rect, title: &str, k: f32) {
    let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("section-drag-ghost")));
    painter.set_opacity(1.0 - 0.1 * k);
    let r = Rect::from_center_size(r.center(), r.size() * (1.0 + 0.025 * k));
    let shadow = egui::epaint::Shadow { offset: [0, (3.0 * k).round() as i8], blur: (12.0 * k).round() as u8, spread: 0, color: lr::SHADOW().gamma_multiply(k) };
    painter.add(shadow.as_shape(r, lr::RADIUS_INNER));
    painter.rect(r, lr::RADIUS_INNER, lr::PANEL().lerp_to_gamma(lr::HOVER_FILL(), k), egui::Stroke::new(1.0, lr::FIELD_FRAME().gamma_multiply(k)), egui::StrokeKind::Inside);
    let g = lr::caps(&painter, lr::section_title(title), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG());
    painter.galley(egui::pos2(r.left() + 16.0, r.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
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

/// Out on the photo: section `key` becomes a floating field where the outline was (top left of the outline, the
/// pointer `p` held at `off` on the header).
fn detach_at(panel: &str, key: &str, item: &str, p: Pos2, off: egui::Vec2) {
    let Some(g) = geometry() else { return };
    let at = ghost_field_origin(p, off);
    let a = g.anchors;
    crate::panel_zones::remove(item);
    change(panel, |l| {
        l.detach(key);
        if let Some(f) = l.floating.iter_mut().find(|f| f.section == key) {
            let c = clamp(at, FLOAT_HEAD_H, g.bounds, a.stack_x, a.w);
            f.offset = Some([c.x - a.stack_x, c.y - a.top]);
        }
    });
    crate::log(&format!("section {key} detached by dragging its header onto the photo"));
}

/// Is `p` out on the photo (left of the tray `tray`, not over a side panel)? Letting a grip go there detaches the
/// section as a floating field.
fn over_photo(tray: Option<Rect>, p: Pos2) -> bool {
    tray.is_none_or(|t| outside_tray(t, p)) && !crate::panel_zones::over_panels(p)
}

/// Test hook (own data folder only): `GRAINEO_SECTION_DRAG="presence@600,300"` holds the grip of that section at
/// that point (window points), for screenshots of re-sorting, of moving into zones and of detaching onto the photo;
/// `"details@120,700@12"` starts holding it only 12 s after the start (the drop field opening), `"…@12@14"` lets it go
/// at 14 s like a real drop.
fn test_drag(ctx: &egui::Context) -> Option<(String, Pos2)> {
    crate::env::var_os("GRAINEO_DATA_DIR")?;
    let v = crate::env::var("GRAINEO_SECTION_DRAG").ok()?;
    if TEST_DROPPED.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let mut parts = v.split('@');
    let (k, at) = (parts.next()?, parts.next()?);
    let from = parts.next().and_then(|t| t.trim().parse::<f64>().ok()).unwrap_or(0.0);
    if ctx.input(|i| i.time) < from {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return None;
    }
    let (x, y) = at.split_once(',')?;
    // former keys (e.g. "details" → "sharpening") still work; the key actually held is said once on stderr
    let key = renamed(k.trim())[0].to_string();
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| eprintln!("section-drag test: holding section key \"{key}\" (given \"{k}\")"));
    Some((key, egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?)))
}

/// Test hook: the held grip was let go (`GRAINEO_SECTION_DRAG="…@x,y@start@release"`).
static TEST_DROPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test hook: second after the start at which the held grip is let go (as a real drop), if given.
fn test_release() -> Option<f64> {
    crate::env::var_os("GRAINEO_DATA_DIR")?;
    crate::env::var("GRAINEO_SECTION_DRAG").ok()?.split('@').nth(3)?.trim().parse().ok()
}

/// The section key held by the test hook `GRAINEO_SECTION_DRAG`, if any.
pub fn test_drag_item(ctx: &egui::Context) -> Option<String> {
    test_drag(ctx).map(|t| t.0)
}

/// Top left of the floating field outline shown while a grip is dragged out onto the photo: the pointer keeps its
/// place on the header (at most the header's height down).
fn ghost_field_origin(p: Pos2, off: egui::Vec2) -> Pos2 {
    p - egui::vec2(off.x.min(lr::FLOAT_W - 24.0), off.y.min(FLOAT_HEAD_H - 8.0))
}

/// The copy that follows the pointer while a grip is dragged: the header (translucent) inside the panel, the outline
/// of a floating field with a hint out on the photo.
fn paint_ghost(ctx: &egui::Context, p: Pos2, off: egui::Vec2, size: egui::Vec2, title: &str, tray: Option<Rect>, k: f32) {
    let outside = tray.is_some_and(|t| outside_tray(t, p)) && !crate::panel_zones::over_panels(p);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("section-drag-ghost")));
    if outside {
        let w = geometry().map_or(lr::FLOAT_W, |g| g.anchors.w);
        let r = Rect::from_min_size(ghost_field_origin(p, off), egui::vec2(w, FLOAT_HEAD_H + 30.0));
        painter.rect(r, lr::RADIUS_SURFACE, lr::PANEL().gamma_multiply(0.9), egui::Stroke::new(1.5, lr::FIELD_FOCUS()), egui::StrokeKind::Inside);
        let g = lr::caps(&painter, lr::section_title(title), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG());
        painter.galley(egui::pos2(r.left() + 12.0, r.top() + FLOAT_HEAD_H / 2.0 - g.size().y / 2.0), g, lr::TEXT_STRONG());
        painter.text(egui::pos2(r.left() + 12.0, r.top() + FLOAT_HEAD_H + 8.0), egui::Align2::LEFT_CENTER, crate::tr("Loslassen: als schwebendes Feld lösen"), egui::FontId::proportional(10.5), lr::TEXT());
    } else {
        paint_lifted(ctx, ghost_rect(p, off, size, tray), title, k);
    }
}

/// Is section `key` of `panel` being re-sorted (drawn dimmed)?
pub fn is_sorting(panel: &str, key: &str) -> bool {
    with(|rt| rt.sorting.as_ref().is_some_and(|(p, k)| p == panel && k == key))
}

/// Name of the tray of the current scope.
pub fn panel() -> Option<String> {
    with(|rt| rt.scope.as_ref().map(|s| s.panel.clone()))
}

/// Place of floating field `key` of `panel` this frame (stack or its own place, clamped into the window).
pub fn field_place(panel: &str, key: &str) -> Option<Pos2> {
    let g = geometry()?;
    let l = layout(panel);
    let f = l.floating(key)?.clone();
    let h = with(|rt| rt.field_heights.get(&(panel.to_string(), key.to_string())).copied().unwrap_or(FLOAT_HEAD_H));
    let a = g.anchors;
    let p = match f.offset {
        Some([dx, dy]) => egui::pos2(a.stack_x + dx, a.top + dy),
        None => {
            // in the stack: below the stacked fields before it that were drawn last frame
            let drawn = with(|rt| rt.fields_prev.iter().map(|(p, k, _)| (p.clone(), k.clone())).collect::<Vec<_>>());
            let before: Vec<f32> = l
                .floating
                .iter()
                .take_while(|o| o.section != key)
                .filter(|o| o.offset.is_none() && drawn.iter().any(|(p, k)| p == panel && *k == o.section))
                .map(|o| with(|rt| rt.field_heights.get(&(panel.to_string(), o.section.clone())).copied().unwrap_or(FLOAT_HEAD_H)))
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
    with(|rt| {
        rt.field_heights.insert((panel.to_string(), key.to_string()), rect.height());
        rt.fields.push((panel.to_string(), key.to_string(), rect));
    });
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
        change(panel, |l| {
            if let Some(f) = l.floating.iter_mut().find(|f| f.section == key) {
                f.height = None;
            }
        });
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
            change(panel, |l| {
                if let Some(f) = l.floating.iter_mut().find(|f| f.section == key) {
                    f.height = if full_now { None } else { Some(h.max(MIN_BODY)) };
                }
            });
        }
    }
}

/// Moving a field by its header: `head` the header's response, `at` the field's place this frame. The place follows
/// the pointer (caught by [`snap`], held in the window by [`clamp`]); letting go stores it, or puts the field back into
/// the stack when it was let go in the stack column.
pub fn field_drag(ctx: &egui::Context, panel: &str, key: &str, head: &egui::Response, at: Pos2) {
    let Some(g) = geometry() else { return };
    if head.drag_started() {
        with(|rt| rt.moving = Some(Moving { panel: panel.to_string(), key: key.to_string(), start: at, moved: egui::Vec2::ZERO, last: at, in_stack: false }));
    }
    let Some(m) = with(|rt| rt.moving.clone()).filter(|m| m.panel == panel && m.key == key) else { return };
    let a = g.anchors;
    if head.dragged() {
        let h = with(|rt| rt.field_heights.get(&(panel.to_string(), key.to_string())).copied().unwrap_or(FLOAT_HEAD_H));
        let others: Vec<Rect> = with(|rt| rt.fields_prev.iter().filter(|(p, k, _)| !(p == panel && k == key)).map(|f| f.2).collect());
        let moved = m.moved + head.drag_delta();
        let (p, in_stack) = snap(m.start + moved, h, &others, a);
        let p = clamp(p, h, g.bounds, a.stack_x, a.w);
        with(|rt| rt.moving = Some(Moving { moved, last: p, in_stack, ..m.clone() }));
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        change_quiet(panel, |l| {
            if let Some(f) = l.floating.iter_mut().find(|f| f.section == key) {
                f.offset = Some([p.x - a.stack_x, p.y - a.top]);
            }
        });
        ctx.request_repaint();
    } else if !ctx.input(|i| i.pointer.primary_down()) {
        // let go: store the place (or back into the stack)
        with(|rt| rt.moving = None);
        change(panel, |l| {
            if let Some(f) = l.floating.iter_mut().find(|f| f.section == key) {
                f.offset = if m.in_stack { None } else { Some([m.last.x - a.stack_x, m.last.y - a.top]) };
            }
        });
        ctx.request_repaint();
    }
}

/// A field being moved: tray, key, its place when the drag began, the pointer's way since, where it is now and whether
/// that is the stack column.
#[derive(Clone, Debug)]
struct Moving {
    panel: String,
    key: String,
    start: Pos2,
    moved: egui::Vec2,
    last: Pos2,
    in_stack: bool,
}

/// Change without writing `settings.json` (while dragging; the end of the drag stores it).
fn change_quiet(panel: &str, f: impl FnOnce(&mut Layout)) {
    with(|rt| f(layout_mut(rt, panel)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_former_border_tray_joins_the_print_tray() {
        let all = serde_json::json!({
            "darkroom-print": {"pinned": ["abzug"], "floating": []},
            "darkroom-border": {"pinned": ["rand_rahmen"], "floating": [{"section": "rand_rahmen", "x": 10.0, "y": 20.0}]}
        });
        let l = Layout::from_stored("darkroom-print", &all);
        assert_eq!(l.pinned, vec!["abzug".to_string(), "rand_rahmen".to_string()]);
        assert_eq!(l.floating("rand_rahmen").and_then(|f| f.offset), Some([10.0, 20.0]));
        assert_eq!(Layout::from_stored("darkroom-negative", &all), Layout::default());
    }

    const A: Anchors = Anchors { stack_x: 900.0, top: 46.0, photo_left: 276.0, w: lr::FLOAT_W };

    #[test]
    fn old_keys_are_rewritten_when_loading() {
        let v = serde_json::json!({
            "pinned": ["basic", "grundeinstellungen", "presence"],
            "floating": [
                { "section": "basic", "x": 10.0, "y": 20.0 },
                { "section": "details", "collapsed": true },
                { "section": "farbstiche" },
                { "section": "s_w_mischung_sensorschichten" },
                { "section": "color_casts" },
                { "section": "" },
                { "x": 5.0 },
            ]
        });
        let l = Layout::from_value("edit", &v);
        assert_eq!(l.pinned, vec!["white_balance", "tone", "presence"]);
        let floating: Vec<&str> = l.floating.iter().map(|f| f.section.as_str()).collect();
        // a split section floats as its first part, duplicates and entries without a key drop out
        assert_eq!(floating, vec!["white_balance", "sharpening", "color_casts", "bw_layer_mix"]);
        assert_eq!(l.floating[0].offset, Some([10.0, 20.0]));
        assert!(l.floating[1].collapsed);
        // the current titles still map to the stored keys
        assert_eq!(key_of("Ausgebrannte Lichter"), "color_casts");
        assert_eq!(key_of("Farbtonung"), "color_grading");
        assert_eq!(renamed(&key_of("Color Grading")), vec!["color_grading"]);
        // written back with the new keys only
        let again = Layout::from_value("edit", &l.to_value());
        assert_eq!(again.pinned, l.pinned);
        assert_eq!(again.floating.len(), 4);
    }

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
        let mut l = Layout::default_for("edit");
        l.detach("presence");
        l.floating[0].height = Some(140.0);
        assert_eq!(Layout::from_value("edit", &l.to_value()), l);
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

    #[test]
    fn a_header_click_toggles_and_only_a_real_move_drags() {
        let at = egui::pos2(100.0, 50.0);
        // press, let go in place: open/close, never a drag
        let (st, g) = head_step(None, true, true, Some(at));
        assert_eq!(g, HeadGesture::None);
        let (st2, g) = head_step(st, false, true, Some(at + egui::vec2(2.0, 2.0)));
        assert_eq!(g, HeadGesture::None, "a small tremble starts nothing");
        let (st3, g) = head_step(st2, false, false, Some(at));
        assert_eq!((st3, g), (None, HeadGesture::Toggle));
        // press, move past the threshold: drag, letting go ends it without a toggle
        let (st, _) = head_step(None, true, true, Some(at));
        let (st, g) = head_step(st, false, true, Some(at + egui::vec2(0.0, HEAD_DRAG_THRESHOLD + 0.5)));
        assert_eq!(g, HeadGesture::DragStart);
        let (st, g) = head_step(st, false, true, Some(at));
        assert_eq!(g, HeadGesture::Dragging, "back near the start it stays a drag");
        let (st, g) = head_step(st, false, false, Some(at));
        assert_eq!((st, g), (None, HeadGesture::DragEnd));
        // nothing pressed: nothing happens
        assert_eq!(head_step(None, false, true, Some(at)), (None, HeadGesture::None));
    }

    #[test]
    fn re_sorting_finds_the_slot_under_the_pointer() {
        let tops = [0.0, 300.0, 400.0];
        let hs = [300.0, 100.0, 200.0];
        assert_eq!(drop_index(&tops, &hs, 10.0), 0);
        assert_eq!(drop_index(&tops, &hs, 160.0), 1);
        assert_eq!(drop_index(&tops, &hs, 360.0), 2);
        assert_eq!(drop_index(&tops, &hs, 900.0), 3);
        let mut l = Layout::default_for("edit");
        l.pinned.push("effects".into());
        l.move_pinned("effects", 0);
        assert_eq!(l.pinned, vec!["effects", "white_balance", "tone", "presence"]);
        l.move_pinned("effects", 99);
        assert_eq!(l.pinned, vec!["white_balance", "tone", "presence", "effects"]);
    }

    #[test]
    fn the_layout_survives_old_missing_and_broken_values() {
        // nothing stored: the design's start (basic settings and presence pinned)
        assert_eq!(Layout::from_value("edit", &serde_json::Value::Null), Layout::default_for("edit"));
        assert_eq!(Layout::from_value("edit", &serde_json::json!("kaputt")).pinned, vec!["white_balance", "tone", "presence"]);
        // wrong types are left out, duplicates dropped, the rest kept
        let v = serde_json::json!({
            "pinned": ["effects", 3, "effects", "", "basic"],
            "floating": [{"section": "details", "x": -20.5, "y": 12}, {"section": 7}, {"x": 1}, {"section": "lens", "x": "a", "collapsed": true}, {"section": "details"}]
        });
        let l = Layout::from_value("edit", &v);
        // split sections (1.7): a stored `basic` becomes white balance and tone, a floating `details` floats as
        // sharpening
        assert_eq!(l.pinned, vec!["effects", "white_balance", "tone"]);
        assert_eq!(l.floating, vec![
            Floating { section: "sharpening".into(), offset: Some([-20.5, 12.0]), collapsed: false, height: None },
            Floating { section: "lens".into(), offset: None, collapsed: true, height: None },
        ]);
        // what is written is read back the same
        assert_eq!(Layout::from_value("edit", &l.to_value()), l);
        // no list of pinned sections stored at all: the default ones
        assert_eq!(Layout::from_value("edit", &serde_json::json!({"floating": []})).pinned, vec!["white_balance", "tone", "presence"]);
        // an empty list is a choice of its own
        assert!(Layout::from_value("edit", &serde_json::json!({"pinned": []})).pinned.is_empty());
    }

    #[test]
    fn detaching_and_putting_back_keeps_the_place_and_never_doubles() {
        let mut l = Layout::default_for("edit");
        l.detach("tone");
        l.detach("tone");
        assert_eq!(l.floating.len(), 1);
        assert!(l.is_pinned("tone"), "a detached pinned section returns pinned");
        l.redock("tone");
        assert!(l.floating.is_empty());
        assert_eq!(l.pinned, vec!["white_balance", "tone", "presence"]);
    }

    #[test]
    fn section_keys_are_english_and_stable() {
        assert_eq!(key_of("Weißabgleich"), "white_balance");
        assert_eq!(key_of("Tonwert"), "tone");
        assert_eq!((key_of("Schärfen"), key_of("Rauschen")), ("sharpening".to_string(), "noise".to_string()));
        assert_eq!((key_of("Ausgebrannte Lichter"), key_of("Farbtonung")), ("color_casts".to_string(), "color_grading".to_string()));
        
        assert_eq!(key_of("Präsenz"), "presence");
        assert_eq!(key_of("Tonwert-Equalizer"), "tone_equalizer");
        assert_eq!(key_of("Rauschen & Foveon-Detail"), "rauschen_foveon_detail");
        assert_eq!(key_of("Größe"), "groesse");
    }
}
