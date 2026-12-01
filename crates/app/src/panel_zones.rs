//! Panels made of zones (1.7, concept "Leisten mit Bereichen"): the left and the right panel each consist of one or
//! more zones one below the other, each scrolling on its own.
//!
//! - **Home zone** (index 0 of a side): what the panel always showed – the library on the left, the active tool's tray
//!   with the display block on the right. Its content is drawn by its own code, as before.
//! - **A second zone** (at most [`MAX_ZONES`] per side including the home zone) holds sections taken out of a tray
//!   (`edit`, `presets`, `info`, see [`TRAYS`]): an item is `"tray/key"` (`presets/history` …). The tray's code still
//!   draws the section (`section_dock::place` gives it [`crate::section_dock::Placement::Zone`]); `lr` draws it into the
//!   zone at its slot, clipped to the zone and shifted by the zone's own scroll offset. A tray that is not shown (another
//!   tool, panel closed) is drawn invisibly once at the end of the frame so its moved sections stay ([`App::tray_passes`]).
//! - **Heights** follow the content ([`split_heights`]): every zone needs only its content; a collapsed one shrinks to
//!   its headers and the room goes to the others. When not everything fits, the room is shared by weights, set with the
//!   line between two zones (only active while one of them is cut). When everything fits, the last zone reaches down.
//! - **Moving**: a section's grip (`lr`, the caret cell while its header is hovered) drags it between sections of a
//!   zone, into another zone or back into its tray (onto the right home zone) ([`Arrangement::move_to`]). While a
//!   section is dragged, every side that has room for a second zone opens a drop field below its home zone: the home
//!   zone shrinks softly by [`FIELD_H`] and an empty surface "Neuer Bereich" appears one gap below it; dropped there,
//!   the field becomes the second zone without a jump. Let go elsewhere, the field closes softly; a second zone left
//!   empty closes the same way ([`layout`]).
//! - **Stored** per view (library grid, Develop, Print) in `settings.json` ([`KEY`], English keys, versioned). Missing, old or
//!   broken values fall back to the default per side ([`Arrangement::from_value`]); by default each side has its home
//!   zone only.
//!
//! The pure parts (model, persistence, heights, drop index) are tested below; the runtime keeps this frame's and the
//! last frame's geometry (zone rects, section heights) like `section_dock` does for its slots.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use eframe::egui;
use egui::{Pos2, Rect};
use serde_json::{json, Value};

use crate::lr;

/// Key in `settings.json`.
pub const KEY: &str = "panelZones";
/// Version of the stored value; any other version gives the default.
const VERSION: i64 = 1;
/// At most this many zones per side, the home zone included (user 30.11.2026: one by default, two at most).
pub const MAX_ZONES: usize = 2;
/// Lowest height of a zone: one section header and the padding.
pub const MIN_ZONE: f32 = 44.0;
/// Default weights: the home zone and a further zone.
pub const HOME_W: f32 = 3.0;
pub const ZONE_W: f32 = 2.0;
/// Padding above and below the sections of a further zone.
pub const PAD: f32 = 6.0;
/// The trays whose sections can be moved into zones.
pub const TRAYS: [&str; 8] = ["edit", "presets", "info", "print-left", "print-right", "darkroom-negative", "darkroom-print", "darkroom-dodge"];
/// Height of the drop field that opens below a panel while a section is dragged.
pub const FIELD_H: f32 = 38.0;
/// Time of the opening and closing (seconds, ease-out).
const ANIM: f32 = 0.18;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    fn key(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

/// The views with their own arrangement (the full preview has no such panels).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum View {
    Library,
    Develop,
    /// the module Print: both home zones are trays (`print-left`, `print-right`)
    Print,
    /// the darkroom: the film list is the left home zone, the tray of the active darkroom tool the right one
    /// (`darkroom-…`, darkroom_panel.rs)
    Darkroom,
}

impl View {
    fn key(self) -> &'static str {
        match self {
            View::Library => "library",
            View::Develop => "develop",
            View::Print => "print",
            View::Darkroom => "darkroom",
        }
    }
}

/// A further zone: its weight and its sections, top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub w: f32,
    pub items: Vec<String>,
}

/// One side: the weight of the home zone and the further zones below it.
#[derive(Clone, Debug, PartialEq)]
pub struct SideLayout {
    pub home_w: f32,
    pub zones: Vec<Zone>,
}

impl Default for SideLayout {
    fn default() -> Self {
        SideLayout { home_w: HOME_W, zones: Vec::new() }
    }
}

impl SideLayout {
    /// Weights in frame order (home first).
    pub fn weights(&self) -> Vec<f32> {
        std::iter::once(self.home_w).chain(self.zones.iter().map(|z| z.w)).collect()
    }

    fn weight_mut(&mut self, frame: usize) -> Option<&mut f32> {
        if frame == 0 {
            Some(&mut self.home_w)
        } else {
            self.zones.get_mut(frame - 1).map(|z| &mut z.w)
        }
    }
}

/// The panels of one view.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrangement {
    pub left: SideLayout,
    pub right: SideLayout,
}

/// Where a dragged section goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// into further zone `zone` (frame index, 1 …) of `side`, before the `index`-th of its other sections
    Zone { side: Side, zone: usize, index: usize },
    /// a new zone at the bottom of `side`
    NewZone(Side),
    /// back into its tray
    Home,
}

/// Stand-in while an item is moved (never a valid item).
const SENTINEL: &str = "\u{0}";

/// Is `s` a movable section (`"tray/key"`, tray of [`TRAYS`], key in English lower case)?
pub fn valid_item(s: &str) -> bool {
    let Some((tray, key)) = s.split_once('/') else { return false };
    TRAYS.contains(&tray) && !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The item of section `key` of tray `panel`.
pub fn item(panel: &str, key: &str) -> String {
    format!("{panel}/{key}")
}

impl Arrangement {
    /// The start: one zone per side, every section in its tray (user 30.11.2026).
    pub fn default_for(_view: View) -> Self {
        // the same in every view, Print included: one zone per side
        Arrangement { left: SideLayout::default(), right: SideLayout::default() }
    }

    pub fn side(&self, s: Side) -> &SideLayout {
        match s {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn side_mut(&mut self, s: Side) -> &mut SideLayout {
        match s {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    /// Side and frame index (1 …) of the zone holding `item`.
    pub fn zone_of(&self, item: &str) -> Option<(Side, usize)> {
        for s in [Side::Left, Side::Right] {
            if let Some(i) = self.side(s).zones.iter().position(|z| z.items.iter().any(|x| x == item)) {
                return Some((s, i + 1));
            }
        }
        None
    }

    fn take(&mut self, item: &str) {
        for s in [Side::Left, Side::Right] {
            for z in &mut self.side_mut(s).zones {
                z.items.retain(|i| i != item);
            }
        }
    }

    fn prune(&mut self) {
        for s in [Side::Left, Side::Right] {
            self.side_mut(s).zones.retain(|z| !z.items.is_empty());
        }
    }

    /// Move `item` to `t`; false (and nothing changed) when that is not possible (a fourth zone, an unknown zone).
    pub fn move_to(&mut self, item: &str, t: Target) -> bool {
        if !valid_item(item) {
            return false;
        }
        let before = self.clone();
        match t {
            Target::Home => self.take(item),
            Target::NewZone(side) => {
                self.take(item);
                self.prune();
                if self.side(side).zones.len() + 1 >= MAX_ZONES {
                    *self = before;
                    return false;
                }
                self.side_mut(side).zones.push(Zone { w: ZONE_W, items: vec![item.to_string()] });
            }
            Target::Zone { side, zone, index } => {
                let Some(z) = zone.checked_sub(1).and_then(|i| self.side_mut(side).zones.get_mut(i)) else { return false };
                // the index counts the zone's other sections; a stand-in keeps the place while the item leaves
                let mut list: Vec<String> = z.items.iter().filter(|i| *i != item).cloned().collect();
                list.insert(index.min(list.len()), SENTINEL.to_string());
                z.items = list;
                self.take(item);
                for s in [Side::Left, Side::Right] {
                    for z in &mut self.side_mut(s).zones {
                        for i in &mut z.items {
                            if i == SENTINEL {
                                *i = item.to_string();
                            }
                        }
                    }
                }
            }
        }
        self.prune();
        *self != before
    }

    /// Read a stored arrangement: each side on its own; anything missing, of the wrong type or of another version gives
    /// that side's default, unknown or doubled sections are left out, empty zones dropped, never more than
    /// [`MAX_ZONES`].
    pub fn from_value(view: View, v: &Value) -> Self {
        let def = Self::default_for(view);
        let Some(o) = v.as_object().filter(|o| o.get("v").and_then(Value::as_i64) == Some(VERSION)) else { return def };
        let Some(vo) = o.get(view.key()).and_then(Value::as_object) else { return def };
        let mut seen: HashSet<String> = HashSet::new();
        let weight = |x: Option<&Value>, d: f32| x.and_then(Value::as_f64).filter(|w| w.is_finite() && *w > 0.0 && *w <= 1000.0).map_or(d, |w| w as f32);
        let mut side = |s: Side| -> SideLayout {
            let Some(so) = vo.get(s.key()).and_then(Value::as_object) else { return def.side(s).clone() };
            let mut out = SideLayout { home_w: weight(so.get("w"), HOME_W), zones: Vec::new() };
            for z in so.get("zones").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
                let Some(zo) = z.as_object() else { continue };
                let mut items = Vec::new();
                for i in zo.get("items").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
                    // the darkroom's former tray "Rand" (1.7): its sections went into the tray "Abzug"
                    let moved = i.as_str().map(|i| i.replacen(crate::section_dock::FORMER_BORDER_TRAY, "darkroom-print", 1));
                    if let Some(i) = moved.as_deref().filter(|i| valid_item(i)) {
                        // a split section (1.7): both parts take its place
                        let (tray, key) = i.split_once('/').unwrap_or((i, ""));
                        for k in crate::section_dock::renamed(key) {
                            let i = item(tray, k);
                            if seen.insert(i.clone()) {
                                items.push(i);
                            }
                        }
                    }
                }
                if !items.is_empty() && out.zones.len() + 1 < MAX_ZONES {
                    out.zones.push(Zone { w: weight(zo.get("w"), ZONE_W), items });
                }
            }
            out
        };
        let left = side(Side::Left);
        let right = side(Side::Right);
        Arrangement { left, right }
    }

    /// The value stored for this view (inside the object of all views, see [`all_to_value`]).
    pub fn to_value(&self) -> Value {
        let side = |s: &SideLayout| {
            let zones: Vec<Value> = s.zones.iter().map(|z| json!({ "w": round(z.w), "items": z.items })).collect();
            json!({ "w": round(s.home_w), "zones": zones })
        };
        json!({ "left": side(&self.left), "right": side(&self.right) })
    }
}

fn round(w: f32) -> f64 {
    (w as f64 * 1000.0).round() / 1000.0
}

/// The stored object of all views.
#[cfg(test)]
pub fn all_to_value(views: &[(View, &Arrangement)]) -> Value {
    let mut v = json!({ "v": VERSION });
    for (view, a) in views {
        v[view.key()] = a.to_value();
    }
    v
}

/// Heights of the zones of one side (frame order) in `avail` points: `needs` their content (incl. padding, may be
/// infinite), `weights` how room is shared when not everything fits. Everything fits: each zone gets its need, the
/// last one the rest down to the bottom. Otherwise water filling: the room is shared by weight, a zone needing less
/// than its share keeps only its need and the rest is shared again among the others. Never below [`MIN_ZONE`] (a
/// window too low for that shares it equally); the heights always add up to `avail`.
pub fn split_heights(avail: f32, needs: &[f32], weights: &[f32]) -> Vec<f32> {
    let n = needs.len();
    if n == 0 {
        return Vec::new();
    }
    let avail = avail.max(0.0);
    if avail <= MIN_ZONE * n as f32 {
        return vec![avail / n as f32; n];
    }
    let need: Vec<f32> = needs.iter().map(|x| if x.is_nan() { f32::INFINITY } else { x.max(MIN_ZONE) }).collect();
    let w: Vec<f32> = (0..n).map(|i| weights.get(i).copied().filter(|w| w.is_finite() && *w > 0.0).unwrap_or(1.0)).collect();
    let total: f32 = need.iter().sum();
    let mut h = vec![0.0; n];
    if total <= avail {
        h.copy_from_slice(&need);
        h[n - 1] += avail - total;
        return h;
    }
    let mut open: Vec<usize> = (0..n).collect();
    let mut rest = avail;
    while !open.is_empty() {
        let ws: f32 = open.iter().map(|&i| w[i]).sum();
        if let Some(pos) = open.iter().position(|&i| need[i] <= rest * w[i] / ws) {
            let i = open.remove(pos);
            h[i] = need[i];
            rest -= need[i];
            continue;
        }
        for &i in &open {
            h[i] = (rest * w[i] / ws).max(MIN_ZONE);
        }
        break;
    }
    // MIN_ZONE may have lifted a zone: take the excess from the tallest so the sum stays `avail`
    let over: f32 = h.iter().sum::<f32>() - avail;
    if over > 0.01 {
        if let Some(i) = (0..n).max_by(|a, b| h[*a].total_cmp(&h[*b])) {
            h[i] = (h[i] - over).max(MIN_ZONE);
        }
    }
    h
}

/// New weights of two neighbouring zones (`wa`, `wb`, shown `ha`, `hb` high) when the line between them moves by `d`:
/// their sum stays, the share follows the new heights; neither gets lower than [`MIN_ZONE`].
pub fn split_drag(wa: f32, wb: f32, ha: f32, hb: f32, d: f32) -> (f32, f32) {
    let sum = wa + wb;
    let total = ha + hb;
    if total <= 0.0 || sum <= 0.0 {
        return (wa, wb);
    }
    let d = d.clamp((MIN_ZONE - ha).min(0.0), (hb - MIN_ZONE).max(0.0));
    let a = sum * (ha + d) / total;
    (a, sum - a)
}

/// Insertion index of a dragged section among the other sections of a zone (`centers`: their vertical centres, top
/// to bottom) for the pointer at `y`.
pub fn insert_index(centers: &[f32], y: f32) -> usize {
    centers.iter().position(|c| y < *c).unwrap_or(centers.len())
}

// ---------------------------------------------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------------------------------------------

/// A zone on screen this frame.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// the zone's surface
    pub surface: Rect,
    /// where its sections lie (clip of the sections)
    pub inner: Rect,
    pub layer: egui::LayerId,
}

#[derive(Clone, Debug)]
struct Drag {
    item: String,
    target: Option<Target>,
}

#[derive(Clone, Copy, Debug)]
struct Split {
    side: Side,
    /// frame index of the lower zone (the upper one is `i - 1`)
    i: usize,
    ha: f32,
    hb: f32,
    wa: f32,
    wb: f32,
}

#[derive(Default)]
struct Rt {
    view: Option<View>,
    loaded: HashMap<View, Arrangement>,
    /// test hook active: nothing is written
    test: bool,
    frames: HashMap<(Side, usize), Frame>,
    frames_prev: HashMap<(Side, usize), Frame>,
    heights: HashMap<String, f32>,
    heights_prev: HashMap<String, f32>,
    slots: HashMap<String, Rect>,
    slots_prev: HashMap<String, Rect>,
    titles: HashMap<String, String>,
    /// content height (incl. padding) per view, side and frame index, measured last
    needs: HashMap<(View, Side, usize), f32>,
    /// home needs noted this frame
    home_noted: HashSet<Side>,
    /// heights given to the zones this frame (frame order)
    shown: HashMap<Side, Vec<f32>>,
    scroll: HashMap<(View, Side, usize), f32>,
    /// a section asked to be opened and scrolled into view (the collapsed left panel's symbols), with the frames left
    reveal: Option<(String, u8)>,
    trays_drawn: HashSet<String>,
    drag: Option<Drag>,
    /// the open drop field of each side this frame (while a section is dragged)
    field_rects: HashMap<Side, Rect>,
    /// a surface below the home zone that is not a zone (yet or any more): the opening drop field or a closing zone
    ghosts: HashMap<Side, (Rect, bool)>,
    /// height below the home zone last frame (zone, field or closing), per side
    below: HashMap<Side, f32>,
    split: Option<Split>,
    /// spacing between two sections (the trays' item spacing)
    spacing: f32,
    /// a need changed outside `end_frame` (the home zones): repaint
    dirty: bool,
}

thread_local!(static RT: RefCell<Rt> = RefCell::new(Rt::default()));

fn with<R>(f: impl FnOnce(&mut Rt) -> R) -> R {
    RT.with(|r| f(&mut r.borrow_mut()))
}

fn arrangement_mut(rt: &mut Rt, view: View) -> &mut Arrangement {
    if !rt.loaded.contains_key(&view) {
        let a = match test_hook() {
            Some(t) if t.view == view => {
                rt.test = true;
                t.arrangement
            }
            _ => Arrangement::from_value(view, &library::settings::value(KEY)),
        };
        rt.loaded.insert(view, a);
    }
    rt.loaded.get_mut(&view).expect("inserted above")
}

/// The arrangement of `view`.
pub fn arrangement(view: View) -> Arrangement {
    with(|rt| arrangement_mut(rt, view).clone())
}

/// The view shown this frame (`None`: darkroom, full preview).
pub fn view() -> Option<View> {
    with(|rt| rt.view)
}

/// The sections moved into further zones of `side` in the view shown, top to bottom, with their titles (as last
/// drawn, else the known name): the collapsed left panel shows a symbol for each.
pub fn side_items(side: Side) -> Vec<(String, String)> {
    let Some(a) = current() else { return Vec::new() };
    a.side(side).zones.iter().flat_map(|z| z.items.iter()).filter(|it| valid_item(it)).map(|it| (it.clone(), with(|rt| rt.titles.get(it).cloned()).unwrap_or_else(|| title_of(it)))).collect()
}

/// Open section `item` of a further zone and scroll it into view over the next frames (its height settles once open).
pub fn reveal(item_: &str) {
    with(|rt| rt.reveal = Some((item_.to_string(), 6)));
}

/// Is `item` being revealed ([`reveal`])?
pub fn revealing(item_: &str) -> bool {
    with(|rt| rt.reveal.as_ref().is_some_and(|(i, _)| i == item_))
}

/// The arrangement shown this frame.
pub fn current() -> Option<Arrangement> {
    view().map(arrangement)
}

fn store(rt: &mut Rt) {
    if rt.test {
        return;
    }
    let views: Vec<(View, Arrangement)> = rt.loaded.iter().map(|(v, a)| (*v, a.clone())).collect();
    let mut v = crate::ui_memory::value(KEY);
    if !v.is_object() || v.get("v").and_then(Value::as_i64) != Some(VERSION) {
        v = json!({ "v": VERSION });
    }
    for (view, a) in views {
        v[view.key()] = a.to_value();
    }
    crate::ui_memory::save(KEY, v);
}

/// Change the arrangement of the shown view and store it.
pub fn change(f: impl FnOnce(&mut Arrangement) -> bool) -> bool {
    with(|rt| {
        let Some(view) = rt.view else { return false };
        let changed = f(arrangement_mut(rt, view));
        if changed {
            store(rt);
        }
        changed
    })
}

/// "Standard wiederherstellen": the default arrangement of the shown view.
pub fn reset() {
    with(|rt| {
        if let Some(view) = rt.view {
            rt.loaded.insert(view, Arrangement::default_for(view));
            rt.scroll.retain(|(v, ..), _| *v != view);
            store(rt);
        }
    });
}

/// A new frame: `view` is what is shown (`None`: no side panels with zones).
pub fn begin_frame(view: Option<View>) {
    with(|rt| {
        rt.view = view;
        rt.frames_prev = std::mem::take(&mut rt.frames);
        rt.heights_prev = std::mem::take(&mut rt.heights);
        rt.slots_prev = std::mem::take(&mut rt.slots);
        rt.home_noted.clear();
        rt.trays_drawn.clear();
        rt.shown.clear();
        rt.ghosts.clear();
    });
}

/// Has `side` a second zone in the shown view?
pub fn has_zones(side: Side) -> bool {
    current().is_some_and(|a| !a.side(side).zones.is_empty())
}

/// Does `side` show more than its home zone this frame (a second zone, an opening drop field, a closing zone)? Then
/// each part paints its own surface.
pub fn split_shown(side: Side) -> bool {
    has_zones(side) || with(|rt| rt.drag.is_some() || rt.below.get(&side).is_some_and(|h| *h > 0.5))
}

/// Time of the soft opening and closing (test hook `anim=` may slow it down for screenshots).
fn anim_time() -> f32 {
    test_hook().and_then(|t| t.anim).unwrap_or(ANIM)
}

/// The surfaces of the zones of `side` (frame order, home first) within `rect` (the whole side), [`lr::GAP`] apart.
/// What lies below the home zone – the second zone, the drop field while a section is dragged, a zone closing – moves
/// softly: its height follows its target over [`ANIM`] (ease-out for the field), the home zone takes the rest.
pub fn layout(ctx: &egui::Context, side: Side, rect: Rect) -> Vec<Rect> {
    let Some(view) = view() else { return vec![rect] };
    let a = arrangement(view);
    let s = a.side(side);
    let dur = anim_time();
    let (dragging, splitting) = with(|rt| (rt.drag.is_some(), rt.split.is_some_and(|x| x.side == side)));
    // the drop field: open while a section is dragged and this side has room for a second zone
    let room = s.zones.len() + 1 < MAX_ZONES;
    let t_field = ctx.animate_bool_with_time_and_easing(egui::Id::new(("zone-drop-field", side.key())), dragging && room, dur, egui::emath::easing::cubic_out);
    let has_zone = !s.zones.is_empty();
    let (target, time) = if has_zone {
        let n = s.zones.len() + 1;
        let avail = rect.height() - lr::GAP * (n - 1) as f32;
        let needs: Vec<f32> = with(|rt| (0..n).map(|i| rt.needs.get(&(view, side, i)).copied().unwrap_or(if i == 0 { f32::INFINITY } else { MIN_ZONE })).collect());
        let h = split_heights(avail, &needs, &s.weights());
        (h[1], if splitting { 0.0 } else { dur })
    } else if t_field > 0.001 {
        // the field follows its own eased opening
        (t_field * FIELD_H, 0.0)
    } else {
        // nothing below (any more): a zone that went closes softly
        (0.0, dur)
    };
    let below = ctx.animate_value_with_time(egui::Id::new(("zone-below", side.key(), view.key())), target, time).clamp(0.0, (rect.height() - MIN_ZONE - lr::GAP).max(0.0));
    with(|rt| {
        rt.below.insert(side, below);
        if !(t_field > 0.001 && !has_zone) {
            rt.field_rects.remove(&side);
        }
    });
    if below < 0.5 {
        with(|rt| rt.shown.insert(side, vec![rect.height()]));
        return vec![rect];
    }
    let home = Rect::from_min_size(rect.min, egui::vec2(rect.width(), rect.height() - below - lr::GAP));
    let lower = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - below), rect.max);
    if has_zone {
        with(|rt| rt.shown.insert(side, vec![home.height(), lower.height()]));
        return vec![home, lower];
    }
    // not a zone: the drop field (while dragging) or a zone closing, painted at the end of the frame
    let field = t_field > 0.001;
    with(|rt| {
        rt.shown.insert(side, vec![home.height()]);
        rt.ghosts.insert(side, (lower, field));
        if field {
            rt.field_rects.insert(side, lower);
        }
    });
    vec![home]
}

/// Zone `index` of `side` is on screen this frame: `surface` its surface, `inner` where its sections lie.
pub fn register(side: Side, index: usize, surface: Rect, inner: Rect, layer: egui::LayerId) {
    with(|rt| rt.frames.insert((side, index), Frame { surface, inner, layer }));
}

/// Paint a further zone's surface and register it (`margin`: left and right padding of its sections).
pub fn zone_surface(ui: &egui::Ui, side: Side, index: usize, surface: Rect, margin: f32) {
    ui.painter().rect_filled(surface, lr::RADIUS_SURFACE, lr::PANEL());
    let inner = Rect::from_min_max(egui::pos2(surface.left() + margin, surface.top() + PAD), egui::pos2(surface.right() - margin, surface.bottom() - PAD));
    register(side, index, surface, inner, ui.layer_id());
}

/// The home zone's scroll area of `side` lies from `top` and holds `content` points: its need for the next frame.
pub fn note_home(side: Side, top: f32, content: f32) {
    // a tray drawn invisibly for its moved sections is not what the home zone shows
    if crate::section_dock::fields_only_active() {
        return;
    }
    with(|rt| {
        let Some(view) = rt.view else { return };
        let Some(f) = rt.frames.get(&(side, 0)) else { return };
        let need = (top - f.surface.top()).max(0.0) + content + 8.0;
        rt.home_noted.insert(side);
        if rt.needs.insert((view, side, 0), need).is_none_or(|o| (o - need).abs() > 0.5) {
            rt.dirty = true;
        }
    });
}

/// Frame of zone `index` of `side` this frame.
pub fn frame(side: Side, index: usize) -> Option<Frame> {
    with(|rt| rt.frames.get(&(side, index)).copied())
}

/// Where section `key` of tray `panel` goes in the shown view: its zone (side, frame index) and whether that zone is
/// on screen this frame. `None`: in its tray.
pub fn placement(panel: &str, key: &str) -> Option<(Side, usize, bool)> {
    if !TRAYS.contains(&panel) {
        return None;
    }
    let it = item(panel, key);
    with(|rt| {
        let view = rt.view?;
        let (side, zone) = arrangement_mut(rt, view).zone_of(&it)?;
        Some((side, zone, rt.frames.contains_key(&(side, zone))))
    })
}

/// Is section `key` of `panel` in a zone that is on screen this frame (else it stays in its tray)?
pub fn in_zone(panel: &str, key: &str) -> bool {
    placement(panel, key).is_some_and(|p| p.2)
}

/// Can sections of tray `panel` be moved into zones (here)?
pub fn movable(panel: &str) -> bool {
    TRAYS.contains(&panel) && view().is_some()
}

/// Top of the slot of `item` in zone `index` of `side`: below the sections above it (this frame's height where drawn
/// already, else the last one), shifted by the zone's scroll offset.
pub fn slot_top(side: Side, index: usize, item_: &str) -> f32 {
    with(|rt| {
        let Some(view) = rt.view else { return 0.0 };
        let Some(f) = rt.frames.get(&(side, index)).copied() else { return 0.0 };
        let a = arrangement_mut(rt, view).clone();
        let Some(z) = index.checked_sub(1).and_then(|i| a.side(side).zones.get(i)) else { return f.inner.top() };
        let mut y = f.inner.top() - rt.scroll.get(&(view, side, index)).copied().unwrap_or(0.0);
        for it in &z.items {
            if it == item_ {
                break;
            }
            if let Some(h) = rt.heights.get(it).or(rt.heights_prev.get(it)) {
                y += h + rt.spacing;
            }
        }
        y
    })
}

/// While a section is dragged over zone `index` of `side`: how far `item` of it moves down (eased, a header's height
/// when it is at or after the insertion point; a gap opens where the dragged section would go).
pub fn slot_shift(ctx: &egui::Context, side: Side, index: usize, item_: &str) -> f32 {
    let opens = with(|rt| {
        let Some(view) = rt.view else { return false };
        let Some(Drag { item: dragged, target: Some(Target::Zone { side: s, zone, index: ins }) }) = rt.drag.clone() else { return false };
        if s != side || zone != index || dragged == item_ {
            return false;
        }
        let a = arrangement_mut(rt, view).clone();
        let Some(z) = index.checked_sub(1).and_then(|i| a.side(side).zones.get(i)) else { return false };
        // where it already is: no gap
        if z.items.iter().position(|i| *i == dragged) == Some(ins) {
            return false;
        }
        z.items.iter().filter(|i| **i != dragged).position(|i| i == item_).is_some_and(|p| p >= ins)
    });
    let k = ctx.animate_bool_with_time(egui::Id::unique(("zone-gap", item_)), opens, crate::section_dock::LIFT_TIME as f32);
    lr::SECTION_HEAD_H * crate::section_dock::ease_out(k)
}

/// Is `item` the first section of zone `index` of `side`?
pub fn is_first(side: Side, index: usize, item_: &str) -> bool {
    with(|rt| {
        let Some(view) = rt.view else { return true };
        let a = arrangement_mut(rt, view).clone();
        index.checked_sub(1).and_then(|i| a.side(side).zones.get(i)).is_none_or(|z| z.items.first().is_none_or(|f| f == item_))
    })
}

/// The drag of `item` was cancelled (Escape): no target any more.
pub fn drag_cancel(item_: &str) {
    with(|rt| {
        if rt.drag.as_ref().is_some_and(|d| d.item == item_) {
            rt.drag = None;
        }
    });
}

/// Section `item` (title `title`) was drawn at `rect` this frame; `spacing` the gap the trays keep between sections.
pub fn drawn(item_: &str, title: &str, rect: Rect, spacing: f32) {
    with(|rt| {
        rt.heights.insert(item_.to_string(), rect.height());
        rt.slots.insert(item_.to_string(), rect);
        rt.titles.insert(item_.to_string(), title.to_string());
        rt.spacing = spacing;
    });
}

/// Tray `panel` was drawn this frame (visibly or for its moved sections).
pub fn tray_drawn(panel: &str) {
    with(|rt| {
        rt.trays_drawn.insert(panel.to_string());
    });
}

/// Was tray `panel` drawn this frame?
pub fn tray_was_drawn(panel: &str) -> bool {
    with(|rt| rt.trays_drawn.contains(panel))
}

/// Trays with sections in zones on screen that were not drawn this frame: drawn invisibly at the end of the frame
/// ([`App::tray_passes`]).
pub fn trays_to_pass() -> Vec<String> {
    with(|rt| {
        let Some(view) = rt.view else { return Vec::new() };
        let a = arrangement_mut(rt, view).clone();
        let mut out = Vec::new();
        for s in [Side::Left, Side::Right] {
            for (i, z) in a.side(s).zones.iter().enumerate() {
                if !rt.frames.contains_key(&(s, i + 1)) {
                    continue;
                }
                for it in &z.items {
                    let tray = it.split_once('/').map_or("", |(t, _)| t).to_string();
                    if !rt.trays_drawn.contains(&tray) && !out.contains(&tray) {
                        out.push(tray);
                    }
                }
            }
        }
        out
    })
}

/// Is `p` over one of the side panels (any zone)?
pub fn over_panels(p: Pos2) -> bool {
    with(|rt| rt.frames.values().chain(rt.frames_prev.values()).any(|f| f.surface.expand(lr::GAP).contains(p)) || rt.field_rects.values().any(|r| r.expand(lr::GAP).contains(p)))
}

/// The sides whose home zone is a tray (a section dropped there goes back into its tray): the right one, in Print both.
fn home_sides(view: View) -> &'static [Side] {
    match view {
        View::Print => &[Side::Left, Side::Right],
        _ => &[Side::Right],
    }
}

/// Is `p` over a home zone that is a tray (re-sorting pinned sections happens there)? True without zones.
pub fn over_right_home(p: Pos2) -> bool {
    with(|rt| {
        let sides = rt.view.map_or(&[Side::Right][..], home_sides);
        let homes: Vec<Frame> = sides.iter().filter_map(|s| rt.frames.get(&(*s, 0)).or(rt.frames_prev.get(&(*s, 0))).copied()).collect();
        homes.is_empty() || homes.iter().any(|f| f.surface.contains(p))
    })
}

/// The column (left edge and width) of the zone under `p`, for the copy of a dragged header.
pub fn column_at(p: Pos2) -> Option<(f32, f32)> {
    with(|rt| {
        rt.frames_prev
            .iter()
            .find(|(_, f)| f.surface.contains(p))
            .map(|((_, i), f)| if *i == 0 { (f.surface.left() + 8.0, f.surface.width() - 16.0) } else { (f.inner.left(), f.inner.width()) })
            .or_else(|| rt.field_rects.values().find(|r| r.contains(p)).map(|r| (r.left() + 8.0, r.width() - 16.0)))
    })
}

/// Where `item` would go with the pointer at `p` (`None`: nowhere special – re-sorting in the tray, detaching on the
/// photo or nothing are decided by `section_dock`).
fn target_at(rt: &mut Rt, item_: &str, p: Pos2) -> Option<Target> {
    let view = rt.view?;
    let a = arrangement_mut(rt, view).clone();
    let frames: HashMap<(Side, usize), Frame> = if rt.frames_prev.is_empty() { rt.frames.clone() } else { rt.frames_prev.clone() };
    for (side, r) in &rt.field_rects {
        if r.contains(p) {
            let mut b = a.clone();
            return b.move_to(item_, Target::NewZone(*side)).then_some(Target::NewZone(*side));
        }
    }
    for ((side, index), f) in &frames {
        if *index == 0 || !f.surface.contains(p) {
            continue;
        }
        let Some(z) = a.side(*side).zones.get(index - 1) else { continue };
        let centers: Vec<f32> = z.items.iter().filter(|i| *i != item_).filter_map(|i| rt.slots_prev.get(i).or(rt.slots.get(i)).map(|r| r.center().y)).collect();
        return Some(Target::Zone { side: *side, zone: *index, index: insert_index(&centers, p.y) });
    }
    if a.zone_of(item_).is_some() && home_sides(view).iter().any(|s| frames.get(&(*s, 0)).is_some_and(|f| f.surface.contains(p))) {
        return Some(Target::Home);
    }
    None
}

/// A section's grip is dragged with the pointer at `p`: where would it go?
pub fn drag_update(item_: &str, p: Pos2) -> Option<Target> {
    with(|rt| {
        let t = target_at(rt, item_, p);
        rt.drag = Some(Drag { item: item_.to_string(), target: t });
        t
    })
}

/// The grip was let go at `p`: move the section when it was over a zone target; true when it was.
pub fn drag_end(item_: &str, p: Pos2) -> bool {
    let t = with(|rt| {
        let t = target_at(rt, item_, p);
        rt.drag = None;
        t
    });
    match t {
        Some(t) => {
            let moved = change(|a| a.move_to(item_, t));
            if moved {
                crate::log(&format!("section {item_} moved to {t:?}"));
            }
            true
        }
        None => false,
    }
}

/// Take `item` out of its zone (detached as a floating field).
pub fn remove(item_: &str) {
    change(|a| a.move_to(item_, Target::Home));
}

/// End of the frame: placeholders for moved sections whose tray was not drawn, the needs of the zones for the next
/// frame, scrolling inside the zones, the lines between zones and, while a section is dragged, its targets.
pub fn end_frame(ctx: &egui::Context) {
    let Some(view) = view() else {
        with(|rt| {
            rt.drag = None;
            rt.field_rects.clear();
        });
        return;
    };
    let a = arrangement(view);
    let mut ui = egui::Ui::new(ctx.clone(), egui::Id::new("panel-zones-end"), egui::UiBuilder::new().layer_id(egui::LayerId::background()));
    let mut repaint = false;
    let pointer = ctx.pointer_latest_pos();
    for side in [Side::Left, Side::Right] {
        let s = a.side(side);
        // the home zone without a measured need (another tray, a viewed folder): it takes what it can get
        let noted = with(|rt| rt.home_noted.contains(&side));
        if !noted {
            with(|rt| {
                if rt.needs.insert((view, side, 0), f32::INFINITY).is_some_and(|o| o.is_finite()) {
                    rt.dirty = true;
                }
            });
        }
        for (zi, z) in s.zones.iter().enumerate() {
            let index = zi + 1;
            let Some(f) = frame(side, index) else { continue };
            let scroll = with(|rt| rt.scroll.get(&(view, side, index)).copied().unwrap_or(0.0));
            let spacing = with(|rt| if rt.spacing > 0.0 { rt.spacing } else { 5.0 });
            let mut y = f.inner.top() - scroll;
            let mut content = 0.0;
            let mut reveal_at: Option<f32> = None;
            for (k, it) in z.items.iter().enumerate() {
                if revealing(it) {
                    reveal_at = Some(content);
                }
                let h = match with(|rt| rt.heights.get(it).copied()) {
                    Some(h) => h,
                    None => {
                        // not drawn this frame (no photo, the section does not exist for it): its header, dimmed
                        let title = with(|rt| rt.titles.get(it).cloned()).unwrap_or_else(|| title_of(it));
                        let r = Rect::from_min_size(egui::pos2(f.inner.left(), y), egui::vec2(f.inner.width() - lr::SCROLL_BAND, lr::SECTION_HEAD_H));
                        lr::section_placeholder(&ui.painter().with_clip_rect(f.inner).with_layer_id(f.layer), r, &title);
                        with(|rt| {
                            rt.heights.insert(it.clone(), r.height());
                            rt.slots.insert(it.clone(), r);
                        });
                        r.height()
                    }
                };
                y += h + spacing;
                content += h + if k + 1 < z.items.len() { spacing } else { 0.0 };
            }
            let need = content + 2.0 * PAD;
            with(|rt| {
                if rt.needs.insert((view, side, index), need).is_none_or(|o| (o - need).abs() > 0.5) {
                    repaint = true;
                }
            });
            // its own scrolling: the wheel over the zone (what nested lists left of it), the bar at its right edge
            let max = (content - f.inner.height()).max(0.0);
            // a section asked for: its header at the top of the zone (as far as the zone scrolls)
            let mut off = reveal_at.unwrap_or(scroll).clamp(0.0, max);
            if reveal_at.is_some() {
                repaint = true;
                with(|rt| {
                    if let Some((_, n)) = rt.reveal.as_mut() {
                        *n = n.saturating_sub(1);
                        if *n == 0 {
                            rt.reveal = None;
                        }
                    }
                });
            }
            if let Some(p) = pointer.filter(|p| f.inner.contains(*p) && ctx.layer_id_at(*p).is_none_or(|l| l == f.layer)) {
                let dy = ctx.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
                if dy != 0.0 && max > 0.0 {
                    off = (off - dy).clamp(0.0, max);
                }
                let _ = p;
            }
            if max > 0.0 {
                off = scroll_bar(&mut ui, (side, index), f, content, off, max);
            }
            if (off - scroll).abs() > 0.01 {
                repaint = true;
            }
            with(|rt| rt.scroll.insert((view, side, index), off));
        }
        repaint |= split_lines(&mut ui, view, side);
    }
    paint_ghosts(ctx);
    drag_overlay(ctx, &a);
    repaint |= with(|rt| std::mem::take(&mut rt.dirty));
    if repaint {
        ctx.request_repaint();
    }
}

/// The thin bar of a zone whose sections are higher than it: drag it to scroll. Returns the offset.
fn scroll_bar(ui: &mut egui::Ui, id: (Side, usize), f: Frame, content: f32, off: f32, max: f32) -> f32 {
    let track = Rect::from_min_max(egui::pos2(f.surface.right() - lr::SCROLL_BAND, f.inner.top()), egui::pos2(f.surface.right() - 1.0, f.inner.bottom()));
    // a track lower than the smallest thumb (or an empty content height) has no room for a bar: keep the offset
    if !(track.height() >= 16.0) || !(content > 0.0) {
        return off.clamp(0.0, max.max(0.0));
    }
    let len = (track.height() * f.inner.height() / content).clamp(16.0, track.height());
    let top = track.top() + (track.height() - len) * if max > 0.0 { off / max } else { 0.0 };
    let r = ui.interact(track, egui::Id::new(("zone-scroll", id.0.key(), id.1)), egui::Sense::drag());
    let mut off = off;
    if r.dragged() && track.height() > len {
        off = (off + r.drag_delta().y * max / (track.height() - len)).clamp(0.0, max.max(0.0));
    }
    let wide = r.hovered() || r.dragged();
    let w = if wide { 6.0 } else { 2.0 };
    let thumb = Rect::from_min_max(egui::pos2(track.right() - 1.0 - w, top), egui::pos2(track.right() - 1.0, top + len));
    let alpha = if r.dragged() { 0.55 } else if wide { 0.4 } else { 0.25 };
    ui.painter().clone().with_layer_id(f.layer).rect_filled(thumb, 1.0, lr::TEXT().gamma_multiply(alpha));
    off
}

/// The lines between the zones of `side`: active while one of the two zones beside it is cut (its content higher
/// than it); dragging shares the room anew, a double click gives the default weights. True: repaint.
fn split_lines(ui: &mut egui::Ui, view: View, side: Side) -> bool {
    let shown = with(|rt| rt.shown.get(&side).cloned()).unwrap_or_default();
    let mut repaint = false;
    for i in 1..shown.len() {
        let (Some(above), Some(below)) = (frame(side, i - 1), frame(side, i)) else { continue };
        let gap = Rect::from_min_max(egui::pos2(above.surface.left(), above.surface.bottom()), egui::pos2(above.surface.right(), below.surface.top()));
        let (na, nb) = with(|rt| (rt.needs.get(&(view, side, i - 1)).copied().unwrap_or(f32::INFINITY), rt.needs.get(&(view, side, i)).copied().unwrap_or(0.0)));
        let cut = na > shown[i - 1] + 0.5 || nb > shown[i] + 0.5;
        let active = with(|rt| rt.split.is_some_and(|s| s.side == side && s.i == i));
        if !cut && !active {
            continue;
        }
        let r = ui.interact(gap.expand2(egui::vec2(0.0, 1.0)), egui::Id::new(("zone-split", side.key(), i)), egui::Sense::click_and_drag());
        let hot = r.hovered() || r.dragged();
        if hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            let mark = crate::panel_width::mark_rect(crate::panel_width::Axis::UpDown, gap.center());
            ui.painter().rect_filled(mark, 1.5, if r.dragged() { lr::GRIP_MARK_ACTIVE() } else { lr::GRIP_MARK() });
        }
        lr::hover_tip(ui, &r, crate::tr("Ziehen: Höhe der Bereiche ändern · Doppelklick: Standard"));
        if r.double_clicked() {
            change(|a| {
                let s = a.side_mut(side);
                for k in [i - 1, i] {
                    if let Some(w) = s.weight_mut(k) {
                        *w = if k == 0 { HOME_W } else { ZONE_W };
                    }
                }
                true
            });
            repaint = true;
            continue;
        }
        if r.drag_started() {
            let a = arrangement(view);
            let w = a.side(side).weights();
            with(|rt| rt.split = Some(Split { side, i, ha: shown[i - 1], hb: shown[i], wa: w[i - 1], wb: w[i] }));
        }
        if r.dragged() {
            if let (Some(s), Some(d)) = (with(|rt| rt.split), r.total_drag_delta()) {
                let (wa, wb) = split_drag(s.wa, s.wb, s.ha, s.hb, d.y);
                with(|rt| {
                    let a = arrangement_mut(rt, view);
                    let sl = a.side_mut(side);
                    if let Some(w) = sl.weight_mut(i - 1) {
                        *w = wa;
                    }
                    if let Some(w) = sl.weight_mut(i) {
                        *w = wb;
                    }
                });
                repaint = true;
            }
        }
        if r.drag_stopped() {
            with(|rt| {
                rt.split = None;
                store(rt);
            });
        }
    }
    repaint
}

/// The surfaces below a home zone that are not zones: the drop field while a section is dragged (an empty surface
/// with a fine dashed frame and "＋ Neuer Bereich"; under the pointer a little lighter with a clearer frame) and a
/// second zone closing after its last section went.
fn paint_ghosts(ctx: &egui::Context) {
    let (ghosts, target) = with(|rt| (rt.ghosts.clone(), rt.drag.as_ref().and_then(|d| d.target)));
    let painter = ctx.layer_painter(egui::LayerId::background());
    for (side, (r, field)) in ghosts {
        if !field {
            painter.rect_filled(r, lr::RADIUS_SURFACE, lr::PANEL());
            continue;
        }
        let hot = target == Some(Target::NewZone(side));
        painter.rect_filled(r, lr::RADIUS_SURFACE, if hot { lr::HOVER_FILL() } else { lr::PANEL() });
        dashed(&painter, r.shrink(0.5), if hot { lr::TEXT() } else { lr::FIELD_FRAME() });
        // the label only once the field is open far enough for it
        let k = ((r.height() - 18.0) / (FIELD_H - 18.0)).clamp(0.0, 1.0);
        if k > 0.0 {
            let c = if hot { lr::TEXT() } else { lr::TEXT_DIM() };
            painter.with_clip_rect(r).text(r.center(), egui::Align2::CENTER_CENTER, crate::tr("＋ Neuer Bereich"), egui::FontId::proportional(10.5), c.gamma_multiply(k));
        }
    }
}

/// While a section is dragged: the line where it would go, the outline of the tray it would go back into.
fn drag_overlay(ctx: &egui::Context, a: &Arrangement) {
    let drag = with(|rt| rt.drag.clone());
    let Some(d) = drag else { return };
    if !ctx.input(|i| i.pointer.primary_down()) && crate::section_dock::test_drag_item(ctx).is_none() {
        // let go somewhere the grip did not see (its section was not drawn)
        with(|rt| rt.drag = None);
        ctx.request_repaint();
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("panel-zones-drag")));
    let frames = with(|rt| rt.frames.clone());
    match d.target {
        Some(Target::Zone { side, zone, .. }) => {
            let Some(f) = frames.get(&(side, zone)) else { return };
            let slots = with(|rt| rt.slots.clone());
            let others: Vec<Rect> = a.side(side).zones.get(zone - 1).map(|z| z.items.iter().filter(|i| **i != d.item).filter_map(|i| slots.get(i).copied()).collect()).unwrap_or_default();
            if others.is_empty() {
                dashed(&painter, f.surface.shrink(2.0), lr::TEXT_STRONG());
                return;
            }
            // otherwise the gap that opens among its sections shows the place (`slot_shift`)
        }
        Some(Target::Home) => {
            // the tray it goes back into: its own side's home zone
            let tray = d.item.split_once('/').map_or("", |(t, _)| t);
            let side = if tray == "print-left" { Side::Left } else { Side::Right };
            if let Some(f) = frames.get(&(side, 0)) {
                dashed(&painter, f.surface.shrink(2.0), lr::TEXT_STRONG());
            }
        }
        _ => {}
    }
}

/// A dashed outline.
fn dashed(p: &egui::Painter, r: Rect, c: egui::Color32) {
    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    p.extend(egui::Shape::dashed_line(&pts, egui::Stroke::new(1.0, c), 4.0, 3.0));
}

/// German title of a known item (translation key), for the placeholder of a section never drawn yet.
fn title_of(item_: &str) -> String {
    let key = item_.split_once('/').map_or(item_, |(_, k)| k);
    let known = [
        ("white_balance", "Weißabgleich"),
        ("tone", "Tonwert"),
        ("presence", "Präsenz"),
        ("color_casts", "Ausgebrannte Lichter"),
        ("tone_equalizer", "Tonwert-Equalizer"),
        ("tone_curve", "Gradationskurve"),
        ("color_mixer", "Farbmischer"),
        ("skin_tones", "Hauttöne"),
        ("calibration", "Kalibrierung"),
        ("bw_layer_mix", "S/W-Mischung"),
        ("color_grading", "Farbtonung"),
        ("effects", "Effekte"),
        ("lens", "Objektivkorrekturen"),
        ("sharpening", "Schärfen"),
        ("noise", "Rauschen"),
        ("navigator", "Navigator"),
        ("presets", "Vorgaben"),
        ("history", "Verlauf"),
        ("rating", "Bewertung"),
        ("metadata", "Metadaten"),
        ("capture_details", "Aufnahmedetails"),
        ("keywords", "Stichwörter"),
        ("collections", "Sammlungen"),
        ("people", "Personen"),
        // Darkroom
        ("sigma_analog", "Sigma-Analog"),
        ("entwicklung", "Entwicklung"),
        ("korn_lichthof", "Korn & Lichthof"),
        ("farbton", "Farbton"),
        ("aufnahmefilter", "Aufnahmefilter"),
        ("erweitert", "Erweitert"),
        ("papier", "Papier"),
        ("grad_und_papierton", "Grad und Papierton"),
        ("abzug", "Abzug"),
        ("abwedeln_nachbelichten", "Abwedeln / Nachbelichten"),
        ("rand_rahmen", "Rand & Rahmen"),
        // Print
        ("vorlagen", "Vorlagen"),
        ("seiten", "Seiten"),
        ("seite", "Seite"),
        ("bild", "Bild"),
        ("ausgabe", "Ausgabe"),
        ("text", "Text"),
    ];
    known.iter().find(|(k, _)| *k == key).map_or_else(|| key.replace('_', " "), |(_, t)| t.to_string())
}

// ---------------------------------------------------------------------------------------------------------------
// Test hook
// ---------------------------------------------------------------------------------------------------------------

struct TestHook {
    view: View,
    /// time of the soft opening and closing instead of [`ANIM`]
    anim: Option<f32>,
    arrangement: Arrangement,
    closed: Vec<String>,
    scroll: Vec<(Side, usize, f32)>,
}

/// Test hook (own data folder only, nothing is stored): `GRAINEO_PANELS_TEST="left=presets/history;right=edit/details,
/// edit/lens;closed=presets/history;scroll=left1:120;anim=3;view=library"` – `left=`/`right=` gives that side a second
/// zone with these sections, `std`/`none` the default (one zone per side); `closed=` starts these sections collapsed,
/// `scroll=` scrolls a zone (side and frame index) by that many points, `anim=` sets the time of the soft opening and
/// closing in seconds (screenshots of the animation running).
fn test_hook() -> Option<TestHook> {
    crate::env::var_os("GRAINEO_DATA_DIR")?;
    parse_test(&crate::env::var("GRAINEO_PANELS_TEST").ok()?)
}

fn parse_test(v: &str) -> Option<TestHook> {
    let mut view = View::Develop;
    let mut zones: Vec<(Side, Vec<String>)> = Vec::new();
    let mut closed = Vec::new();
    let mut scroll = Vec::new();
    let mut std = false;
    let mut anim = None;
    for part in v.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (k, val) = part.split_once('=').unwrap_or((part, ""));
        match k {
            "std" => std = true,
            "anim" => anim = val.parse::<f32>().ok().filter(|t| t.is_finite() && *t >= 0.0),
            "none" => {}
            "view" => {
                view = match val {
                    "library" => View::Library,
                    "print" => View::Print,
                    "darkroom" => View::Darkroom,
                    _ => View::Develop,
                }
            }
            "left" | "right" => zones.push((if k == "left" { Side::Left } else { Side::Right }, val.split(',').map(|s| s.trim().to_string()).filter(|s| valid_item(s)).collect())),
            "closed" => closed.extend(val.split(',').map(|s| s.trim().to_string())),
            "scroll" => {
                if let Some((z, px)) = val.split_once(':') {
                    let side = if z.starts_with("left") { Side::Left } else { Side::Right };
                    let i = z.trim_start_matches(|c: char| c.is_alphabetic()).parse().unwrap_or(1);
                    scroll.push((side, i, px.parse().unwrap_or(0.0)));
                }
            }
            _ => {}
        }
    }
    let mut a = if std { Arrangement::default_for(view) } else { Arrangement { left: SideLayout::default(), right: SideLayout::default() } };
    for (side, items) in zones {
        if !items.is_empty() && a.side(side).zones.len() + 1 < MAX_ZONES {
            a.side_mut(side).zones.push(Zone { w: ZONE_W, items });
        }
    }
    Some(TestHook { view, anim, arrangement: a, closed, scroll })
}

/// Test hook: should `item` start collapsed?
pub fn test_closed(item_: &str) -> bool {
    test_hook().is_some_and(|t| t.closed.iter().any(|c| c == item_))
}

/// Test hook: the scroll offsets asked for, applied once.
pub fn test_scroll_once(ctx: &egui::Context) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(t) = test_hook().filter(|t| !t.scroll.is_empty()) else {
        DONE.store(true, std::sync::atomic::Ordering::Relaxed);
        return;
    };
    // once the photo and the trays are there (the zone's content is complete)
    if ctx.input(|i| i.time) < 10.0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        return;
    }
    with(|rt| {
        // only once the zone has content to scroll
        let ready = t.scroll.iter().all(|(s, i, _)| rt.needs.get(&(t.view, *s, *i)).is_some_and(|n| *n > MIN_ZONE + 1.0));
        if ready {
            for (s, i, px) in &t.scroll {
                rt.scroll.insert((t.view, *s, *i), *px);
            }
            DONE.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_former_border_tray_moves_into_the_print_tray() {
        let v = json!({"v": VERSION, "darkroom": {"left": {"zones": [{"items": ["darkroom-border/rand_rahmen"]}]}}});
        let a = Arrangement::from_value(View::Darkroom, &v);
        assert_eq!(a.left.zones[0].items, vec!["darkroom-print/rand_rahmen".to_string()]);
    }

    fn zone(items: &[&str]) -> Zone {
        Zone { w: ZONE_W, items: items.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn everything_fits_each_zone_gets_its_need_and_the_last_the_rest() {
        let h = split_heights(800.0, &[300.0, 200.0], &[3.0, 2.0]);
        assert_eq!(h, vec![300.0, 500.0]);
        // a collapsed zone shrinks to its header; the room goes to the zone below
        let h = split_heights(800.0, &[44.0, 200.0, 100.0], &[3.0, 2.0, 2.0]);
        assert_eq!(h, vec![44.0, 200.0, 556.0]);
        assert!((h.iter().sum::<f32>() - 800.0).abs() < 0.01);
    }

    #[test]
    fn too_little_room_is_shared_by_weight_and_small_zones_keep_their_need() {
        // both overflow: 3:2
        let h = split_heights(500.0, &[f32::INFINITY, 1000.0], &[3.0, 2.0]);
        assert!((h[0] - 300.0).abs() < 0.01 && (h[1] - 200.0).abs() < 0.01, "{h:?}");
        // the second needs less than its share: it keeps its need, the home zone gets the rest
        let h = split_heights(500.0, &[f32::INFINITY, 120.0], &[3.0, 2.0]);
        assert_eq!(h, vec![380.0, 120.0]);
        // three zones, the middle small
        let h = split_heights(600.0, &[2000.0, 60.0, 2000.0], &[1.0, 1.0, 1.0]);
        assert!((h[1] - 60.0).abs() < 0.01 && (h[0] - 270.0).abs() < 0.01 && (h[2] - 270.0).abs() < 0.01, "{h:?}");
        // never below one header, the sum stays the room
        let h = split_heights(200.0, &[f32::INFINITY, 1000.0], &[100.0, 1.0]);
        assert!(h[1] >= MIN_ZONE - 0.01 && (h.iter().sum::<f32>() - 200.0).abs() < 0.01, "{h:?}");
        // a window too low: equal shares
        assert_eq!(split_heights(60.0, &[500.0, 500.0], &[3.0, 2.0]), vec![30.0, 30.0]);
        assert!(split_heights(500.0, &[], &[]).is_empty());
    }

    #[test]
    fn the_line_between_zones_moves_the_weights() {
        let (a, b) = split_drag(3.0, 2.0, 300.0, 200.0, 100.0);
        assert!((a - 4.0).abs() < 0.001 && (b - 1.0).abs() < 0.001);
        // held so the lower one keeps one header
        let (a, b) = split_drag(3.0, 2.0, 300.0, 200.0, 1000.0);
        assert!((b - 5.0 * MIN_ZONE / 500.0).abs() < 0.001 && (a + b - 5.0).abs() < 0.001);
        // and the heights follow
        let h = split_heights(500.0, &[f32::INFINITY, 1000.0], &[a, b]);
        assert!((h[1] - MIN_ZONE).abs() < 0.01, "{h:?}");
    }

    #[test]
    fn moving_between_zones_sides_and_back_home() {
        let mut a = Arrangement::default_for(View::Develop);
        assert!(a.left.zones.is_empty() && a.right.zones.is_empty(), "one zone per side by default");
        assert_eq!(a.zone_of("presets/history"), None, "the history stays in its tray by default");
        // a second zone on the left, then on the right
        assert!(a.move_to("presets/history", Target::NewZone(Side::Left)));
        assert!(a.move_to("edit/details", Target::NewZone(Side::Right)));
        assert_eq!(a.zone_of("edit/details"), Some((Side::Right, 1)));
        // before the history in the left zone
        assert!(a.move_to("edit/details", Target::Zone { side: Side::Left, zone: 1, index: 0 }));
        assert_eq!(a.left.zones[0].items, vec!["edit/details", "presets/history"]);
        assert!(a.right.zones.is_empty(), "an emptied zone disappears");
        // re-sorting inside a zone: the index counts the others
        assert!(a.move_to("edit/details", Target::Zone { side: Side::Left, zone: 1, index: 1 }));
        assert_eq!(a.left.zones[0].items, vec!["presets/history", "edit/details"]);
        assert!(!a.move_to("edit/details", Target::Zone { side: Side::Left, zone: 1, index: 9 }), "same place: no change");
        // back into its tray
        assert!(a.move_to("edit/details", Target::Home));
        assert_eq!(a.zone_of("edit/details"), None);
        // no unknown zone, no unknown item
        assert!(!a.move_to("edit/lens", Target::Zone { side: Side::Right, zone: 1, index: 0 }));
        assert!(!a.move_to("foo/bar", Target::NewZone(Side::Right)));
        assert!(!a.move_to("edit/Bad Key", Target::NewZone(Side::Right)));
    }

    #[test]
    fn at_most_two_zones_per_side() {
        let mut a = Arrangement::default_for(View::Develop);
        assert!(a.move_to("edit/details", Target::NewZone(Side::Left)));
        assert_eq!(a.left.zones.len(), 1);
        assert!(!a.move_to("edit/lens", Target::NewZone(Side::Left)), "a third zone");
        assert_eq!(a.zone_of("edit/lens"), None);
        // the second zone takes it instead
        assert!(a.move_to("edit/lens", Target::Zone { side: Side::Left, zone: 1, index: 1 }));
        assert_eq!(a.left.zones[0].items, vec!["edit/details", "edit/lens"]);
        // the only section of the second zone may start it again (its own zone goes first): same arrangement
        let mut b = Arrangement::default_for(View::Develop);
        b.move_to("edit/details", Target::NewZone(Side::Left));
        assert!(!b.move_to("edit/details", Target::NewZone(Side::Left)));
        assert_eq!(b.left.zones.len(), 1);
    }

    #[test]
    fn the_drop_index_follows_the_pointer() {
        let c = [100.0, 200.0, 300.0];
        assert_eq!(insert_index(&c, 50.0), 0);
        assert_eq!(insert_index(&c, 150.0), 1);
        assert_eq!(insert_index(&c, 350.0), 3);
        assert_eq!(insert_index(&[], 10.0), 0);
    }

    #[test]
    fn stored_and_read_back_the_same() {
        let mut a = Arrangement::default_for(View::Develop);
        a.move_to("edit/tone_curve", Target::NewZone(Side::Right));
        a.move_to("presets/history", Target::NewZone(Side::Left));
        a.left.home_w = 2.5;
        let v = all_to_value(&[(View::Develop, &a)]);
        assert_eq!(Arrangement::from_value(View::Develop, &v), a);
        // the other view was not stored: its default
        assert_eq!(Arrangement::from_value(View::Library, &v), Arrangement::default_for(View::Library));
    }

    #[test]
    fn old_missing_and_broken_values_fall_back_to_the_default() {
        let d = Arrangement::default_for(View::Develop);
        assert_eq!(Arrangement::from_value(View::Develop, &Value::Null), d);
        assert_eq!(Arrangement::from_value(View::Develop, &json!("kaputt")), d);
        // another version
        assert_eq!(Arrangement::from_value(View::Develop, &json!({"v": 99, "develop": {"left": {"zones": []}}})), d);
        // a side of the wrong type: that side's default, the other side as stored
        let v = json!({"v": 1, "develop": {"left": 5, "right": {"w": 2, "zones": [{"items": ["edit/lens"]}]}}});
        let a = Arrangement::from_value(View::Develop, &v);
        assert_eq!(a.left, d.left);
        assert_eq!(a.right, SideLayout { home_w: 2.0, zones: vec![zone(&["edit/lens"])] });
        // split sections (1.7): both parts take the place of the stored one
        let v = json!({"v": 1, "develop": {"right": {"zones": [{"items": ["edit/effects", "edit/basic", "edit/details"]}]}}});
        let a = Arrangement::from_value(View::Develop, &v);
        assert_eq!(a.right.zones[0].items, vec!["edit/effects", "edit/white_balance", "edit/tone", "edit/sharpening", "edit/noise"]);
        // unknown, doubled, empty and wrongly typed parts are left out; weights out of range take the default
        let v = json!({"v": 1, "develop": {
            "left": {"w": -3, "zones": [
                {"w": "x", "items": ["presets/history", "presets/history", 7, "nope/x", "edit/"]},
                {"items": []},
                "zone",
                {"w": 1e9, "items": ["edit/details", "presets/history"]},
                {"items": ["edit/lens"]}
            ]},
            "right": {"zones": [{"items": ["edit/details"]}]}
        }});
        let a = Arrangement::from_value(View::Develop, &v);
        assert_eq!(a.left.home_w, HOME_W);
        // an older arrangement with three zones per side: the zones beyond the second go, their sections back home
        assert_eq!(a.left.zones, vec![zone(&["presets/history"])], "at most two zones per side");
        assert_eq!(a.zone_of("edit/details"), None);
        assert_eq!(a.zone_of("edit/lens"), None);
        assert!(a.right.zones.is_empty(), "a section is never in two zones");
        // what is written is read back the same
        assert_eq!(Arrangement::from_value(View::Develop, &all_to_value(&[(View::Develop, &a)])), a);
    }

    #[test]
    fn the_test_hook_builds_an_arrangement() {
        let t = parse_test("left=presets/history,edit/details;right=edit/lens;closed=presets/history;scroll=left1:120;anim=3").unwrap();
        assert_eq!(t.anim, Some(3.0));
        assert_eq!(t.view, View::Develop);
        assert_eq!(t.arrangement.left.zones, vec![zone(&["presets/history", "edit/details"])]);
        assert_eq!(t.arrangement.right.zones, vec![zone(&["edit/lens"])]);
        assert_eq!(t.closed, vec!["presets/history"]);
        assert_eq!(t.scroll, vec![(Side::Left, 1, 120.0)]);
        assert_eq!(parse_test("std").unwrap().arrangement, Arrangement::default_for(View::Develop));
        assert!(parse_test("none").unwrap().arrangement.left.zones.is_empty());
        let p = parse_test("view=print;right=print-left/vorlagen").unwrap();
        assert_eq!(p.view, View::Print);
        assert_eq!(p.arrangement.right.zones, vec![zone(&["print-left/vorlagen"])]);
    }

    /// Print has its own arrangement, stored next to the others: sections of both print trays move like those of
    /// Develop, the default is one zone per side, and each view reads back only its own.
    #[test]
    fn print_is_stored_on_its_own_and_falls_back_to_one_zone_per_side() {
        let d = Arrangement::default_for(View::Print);
        assert!(d.left.zones.is_empty() && d.right.zones.is_empty());
        let mut a = d.clone();
        assert!(a.move_to("print-right/ausgabe", Target::NewZone(Side::Left)));
        assert!(a.move_to("print-left/seiten", Target::NewZone(Side::Right)));
        assert!(a.move_to("print-right/text", Target::Zone { side: Side::Left, zone: 1, index: 0 }));
        assert_eq!(a.left.zones, vec![zone(&["print-right/text", "print-right/ausgabe"])]);
        // never a third zone on a side
        assert!(!a.move_to("print-right/bild", Target::NewZone(Side::Left)));
        let mut dev = Arrangement::default_for(View::Develop);
        assert!(dev.move_to("presets/history", Target::NewZone(Side::Left)));
        let v = all_to_value(&[(View::Develop, &dev), (View::Print, &a)]);
        assert_eq!(Arrangement::from_value(View::Print, &v), a);
        assert_eq!(Arrangement::from_value(View::Develop, &v), dev);
        assert_eq!(Arrangement::from_value(View::Library, &v), Arrangement::default_for(View::Library));
        // back home: the zone closes
        assert!(a.move_to("print-left/seiten", Target::Home));
        assert!(a.right.zones.is_empty());
        // missing, broken, of another version or with unknown sections: one zone per side
        assert_eq!(Arrangement::from_value(View::Print, &json!({"v": VERSION})), d);
        assert_eq!(Arrangement::from_value(View::Print, &json!({"v": VERSION, "print": "kaputt"})), d);
        assert_eq!(Arrangement::from_value(View::Print, &json!({"v": 99, "print": {"left": {"zones": [{"items": ["print-left/seite"]}]}}})), d);
        let v = json!({"v": VERSION, "print": {"left": {"w": -3, "zones": [{"w": "x", "items": ["unknown/x", "print-left/vorlagen", "print-left/vorlagen", 7]}]}, "right": 5}});
        let r = Arrangement::from_value(View::Print, &v);
        assert_eq!(r.left.home_w, HOME_W);
        assert_eq!(r.left.zones, vec![Zone { w: ZONE_W, items: vec!["print-left/vorlagen".into()] }]);
        assert_eq!(r.right, d.right);
    }
}
