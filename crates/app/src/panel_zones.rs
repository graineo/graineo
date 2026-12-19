//! Panels made of zones (1.7, concept "Leisten mit Bereichen"): the left and the right panel each consist of one or
//! more zones one below the other, each scrolling on its own.
//!
//! - **Home zone** (index 0 of a side): what the panel always showed – the library on the left, the active tool's tray
//!   with the display block on the right. Its content is drawn by its own code, as before.
//! - **A second zone** (at most [`MAX_ZONES`] per side including the home zone) holds sections taken out of a tray
//!   (the movable trays of the register, `sections::registry`): an item is `"tray/key"` (`info/keywords` …). The tray's code still
//!   draws the section (`section_dock::place` gives it [`crate::section_dock::Placement::Zone`]); `sections::host::ZoneHost` sets it into the
//!   zone at its slot, clipped to the zone and shifted by the zone's own scroll offset. A tray that is not shown (another
//!   tool, panel closed) is drawn invisibly once at the end of the frame so its moved sections stay ([`App::tray_passes`]).
//! - **Heights** follow the content ([`split_heights`]): every zone needs only its content; a collapsed one shrinks to
//!   its headers and the room goes to the others. When not everything fits, the room is shared by weights, set with the
//!   line between two zones (only active while one of them is cut). When everything fits, the last zone reaches down.
//! - **Moving**: a section's header (`lr`) drags it between sections of a zone, into another zone or back into its
//!   tray (onto a home zone that is a tray); the drag and its target are `sections::drag` (judged on what this module
//!   drew, [`take_hit`]), the move is a command of the model ([`Arrangement::move_to`]). While a
//!   section is dragged, every side that has room for a second zone opens a drop field below its home zone: the home
//!   zone shrinks softly by [`FIELD_H`] and an empty surface "Neuer Bereich" appears one gap below it; dropped there,
//!   the field becomes the second zone without a jump. Let go elsewhere, the field closes softly; a second zone left
//!   empty closes the same way ([`layout`]).
//! - **Stored** per view (library grid, Develop, Print) in `settings.json` (`panelZones`, English keys, versioned; read
//!   and written by `sections::store`, owned at run time by `sections::runtime`). Missing, old or broken values fall
//!   back to the default per side; by default each side has its home
//!   zone only.
//!
//! The pure parts (model, persistence, heights, drop index) are tested below; the runtime keeps this frame's and the
//! last frame's geometry (zone rects, section heights) like `section_dock` does for its slots.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use eframe::egui;
use egui::Rect;

use crate::lr;

/// Lowest height of a zone: one section header and the padding.
pub const MIN_ZONE: f32 = 44.0;
/// Padding above and below the sections of a further zone: none since 1.8, its sections are cards on the window's
/// ground (`sections::card`) beginning at its top.
pub const PAD: f32 = 0.0;
/// Height of the drop field that opens below a panel while a section is dragged.
pub const FIELD_H: f32 = 38.0;
/// Time of the opening and closing (seconds, ease-out).
const ANIM: f32 = 0.18;

/// The model of the zones (`sections::model`): views, sides, zones, the arrangement of a view and moving into it.
pub use crate::sections::model::{item, valid_item, Arrangement, Side, SideLayout, Target, View, Zone, HOME_W, MAX_ZONES, ZONE_W};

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
    left_home_tray: bool,
    frames: HashMap<(Side, usize), Frame>,
    frames_prev: HashMap<(Side, usize), Frame>,
    /// the view of `frames_prev`
    view_prev: Option<View>,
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
    /// the open drop field of each side this frame (while a section is dragged)
    field_rects: HashMap<Side, Rect>,
    /// a surface below the home zone that is not a zone (yet or any more): the opening drop field or a closing zone
    ghosts: HashMap<Side, (Rect, bool)>,
    /// height below the home zone last frame (zone, field or closing), per side
    below: HashMap<Side, f32>,
    split: Option<Split>,
    /// the placeholder cards of further zones drawn this frame (sections the photo does not have)
    placeholders: Vec<(String, Rect)>,
    /// sections of further zones whose height was not known when a slot below them was placed this pass (taken as a
    /// closed card); drawn higher, the pass is discarded
    guessed: HashSet<String>,
    /// a guessed height was wrong this pass: discard it (`end_frame`)
    discard: bool,
    /// a need changed outside `end_frame` (the home zones): repaint
    dirty: bool,
    /// the zones as drawn this frame, for judging a drag in the next one (`sections::drag::HitMap`)
    hit: crate::sections::drag::HitMap,
}

thread_local!(static RT: RefCell<Rt> = RefCell::new(Rt::default()));

fn with<R>(f: impl FnOnce(&mut Rt) -> R) -> R {
    RT.with(|r| f(&mut r.borrow_mut()))
}

/// The arrangement of `view` (the model, `sections::runtime`).
pub fn arrangement(view: View) -> Arrangement {
    test_hook_once();
    crate::sections::runtime::arrangement(view)
}

/// The test hook `GRAINEO_PANELS_TEST` shows its arrangement in its view (once per thread; nothing is written then).
fn test_hook_once() {
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    if let Some(t) = test_hook() {
        crate::sections::runtime::set_zones_for_test(t.view, t.arrangement);
    }
}

/// The view shown this frame (`None`: darkroom, full preview).
pub fn view() -> Option<View> {
    with(|rt| rt.view)
}

/// Open section `item` of a further zone and scroll it into view over the next frames (its height settles once open).
pub fn reveal(item_: &str) {
    crate::sections::runtime::set_open(item_, true);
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

/// Change the arrangement of the shown view and store it (tests set up arrangements with it; the app changes it only by
/// commands, `sections::runtime::apply`).
#[cfg(test)]
pub fn change(f: impl FnOnce(&mut Arrangement) -> bool) -> bool {
    let Some(view) = with(|rt| rt.view) else { return false };
    test_hook_once();
    crate::sections::runtime::change_zones(view, true, f)
}

/// Tests: the drop field for a new zone on `side`, while a section is dragged.
#[cfg(test)]
pub fn drop_field_for_test(side: Side) -> Option<Rect> {
    with(|rt| rt.field_rects.get(&side).copied())
}

/// "Standard wiederherstellen": the default arrangement of the shown view.
pub fn reset() {
    let Some(view) = with(|rt| {
        let view = rt.view?;
        rt.scroll.retain(|(v, ..), _| *v != view);
        Some(view)
    }) else {
        return;
    };
    test_hook_once();
    crate::sections::runtime::apply(crate::sections::model::Command::ResetZones(view));
}

/// The weights of the frames of `side` in `view` with `f` applied (`stored`: written now, else when the gesture ends,
/// `sections::runtime::save_zones`).
fn set_weights(view: View, side: Side, stored: bool, f: impl FnOnce(&mut [f32])) {
    let mut weights = arrangement(view).side(side).weights();
    f(&mut weights);
    let c = crate::sections::model::Command::SetZoneWeights { view, side, weights };
    if stored {
        crate::sections::runtime::apply(c);
    } else {
        crate::sections::runtime::apply_unsaved(c);
    }
}

/// A new frame: `view` is what is shown (`None`: no side panels with zones).
pub fn begin_frame(view: Option<View>) {
    with(|rt| {
        rt.view_prev = std::mem::replace(&mut rt.view, view);
        rt.frames_prev = std::mem::take(&mut rt.frames);
        rt.heights_prev = std::mem::take(&mut rt.heights);
        rt.slots_prev = std::mem::take(&mut rt.slots);
        rt.placeholders.clear();
        rt.guessed.clear();
        rt.discard = false;
        rt.home_noted.clear();
        rt.trays_drawn.clear();
        rt.shown.clear();
        rt.ghosts.clear();
    });
}

/// Whether the left home currently shows a tool tray instead of the library.
pub fn set_left_home_tray(active: bool) {
    with(|rt| rt.left_home_tray = active);
}

/// Time of the soft opening and closing (test hook `anim=` may slow it down for screenshots).
fn anim_time() -> f32 {
    test_hook().and_then(|t| t.anim).unwrap_or(ANIM)
}

/// Room between the home zone of `side` and what lies below it: where the home zone is a tray (its sections are cards),
/// exactly the gap between two cards ([`crate::sections::card::gap`]: the last card of the tray and the first of the zone
/// below stand as far apart as any two cards; user 03.12.2026, the gap there was 14 pt); else [`lr::GAP`] like the
/// panel's other surfaces.
fn zone_gap(view: View, side: Side) -> f32 {
    if home_sides(view, with(|rt| rt.left_home_tray)).contains(&side) {
        crate::sections::card::gap()
    } else {
        lr::GAP
    }
}

/// The surfaces of the zones of `side` (frame order, home first) within `rect` (the whole side), [`zone_gap`] apart.
/// What lies below the home zone – the second zone, the drop field while a section is dragged, a zone closing – moves
/// softly: its height follows its target over [`ANIM`] (ease-out for the field), the home zone takes the rest.
pub fn layout(ctx: &egui::Context, side: Side, rect: Rect) -> Vec<Rect> {
    let Some(view) = view() else { return vec![rect] };
    let a = arrangement(view);
    let s = a.side(side);
    let dur = anim_time();
    let gap = zone_gap(view, side);
    let dragging = crate::sections::interact::zones_open();
    let splitting = with(|rt| rt.split.is_some_and(|x| x.side == side));
    // the drop field: open while a section is dragged and this side has room for a second zone
    let room = s.zones.len() + 1 < MAX_ZONES;
    let t_field = ctx.animate_bool_with_time_and_easing(egui::Id::new(("zone-drop-field", side.key())), dragging && room, dur, egui::emath::easing::cubic_out);
    let has_zone = !s.zones.is_empty();
    let (target, time) = if has_zone {
        let n = s.zones.len() + 1;
        let avail = rect.height() - gap * (n - 1) as f32;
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
    let below = ctx.animate_value_with_time(egui::Id::new(("zone-below", side.key(), view.key())), target, time).clamp(0.0, (rect.height() - MIN_ZONE - gap).max(0.0));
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
    let home = Rect::from_min_size(rect.min, egui::vec2(rect.width(), rect.height() - below - gap));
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

/// Register a further zone: it has no surface of its own (1.8), its sections are cards across its width
/// (`sections::card`), the band of its scroll bar at the right kept free.
pub fn zone_surface(ui: &egui::Ui, side: Side, index: usize, surface: Rect) {
    register(side, index, surface, surface, ui.layer_id());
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
        // a tray: exactly down to its last card (a zone below starts one card gap further down); other homes keep a
        // little room below their last surface
        let extra = if home_sides(view, rt.left_home_tray).contains(&side) { 0.0 } else { 8.0 };
        let need = ((top - f.surface.top()).max(0.0) + content + extra).ceil();
        rt.home_noted.insert(side);
        if rt.needs.insert((view, side, 0), need).is_none_or(|o| (o - need).abs() > 0.5) {
            rt.dirty = true;
        }
    });
}

/// Frame of zone `index` of `side` this frame.
pub fn frame(side: Side, index: usize) -> Option<Frame> {
    with(|rt| frame_(rt, side, index))
}

/// Zone `index` of `side` as registered this frame, else as last frame in the same view: a tray drawn before the panel
/// that holds the zone (the darkroom's tray before the film list, the presets tray before the right panel) still
/// draws its sections moved there into the zone, not a second time in itself (before: shown in the tray, a
/// placeholder in the zone).
fn frame_(rt: &Rt, side: Side, index: usize) -> Option<Frame> {
    rt.frames.get(&(side, index)).or_else(|| rt.frames_prev.get(&(side, index)).filter(|_| rt.view.is_some() && rt.view == rt.view_prev)).copied()
}

/// Where section `key` of tray `panel` goes in the shown view: its zone (side, frame index) and whether that zone is
/// on screen this frame. `None`: in its tray.
pub fn placement(panel: &str, key: &str) -> Option<(Side, usize, bool)> {
    if !crate::sections::registry::movable(panel) {
        return None;
    }
    let it = item(panel, key);
    with(|rt| {
        let view = rt.view?;
        let (side, zone) = arrangement(view).zone_of(&it)?;
        Some((side, zone, frame_(rt, side, zone).is_some()))
    })
}

/// Where section `key` of `panel` stands among the sections of the zones of this view (side, zone, place in it):
/// a tray calls its sections in zones in this order (`section_dock::call_order`), so a slot rests on the heights
/// of the sections above it from this pass. `None`: in no zone.
pub fn rank(panel: &str, key: &str) -> Option<(usize, usize, usize)> {
    let it = item(panel, key);
    let view = with(|rt| rt.view)?;
    let a = arrangement(view);
    let (side, zone) = a.zone_of(&it)?;
    let place = a.side(side).zones.get(zone - 1)?.items.iter().position(|x| *x == it)?;
    Some((if side == Side::Left { 0 } else { 1 }, zone, place))
}

/// Is section `key` of `panel` in a zone that is on screen this frame (else it stays in its tray)?
pub fn in_zone(panel: &str, key: &str) -> bool {
    placement(panel, key).is_some_and(|p| p.2)
}

/// Can sections of tray `panel` be moved into zones (here)?
pub fn movable(panel: &str) -> bool {
    crate::sections::registry::movable(panel) && view().is_some()
}

/// Top of the slot of `item` in zone `index` of `side`: below the sections above it (this frame's height where drawn
/// already, else the last one; never drawn – the first pass after switching views, a section of another tray drawn later
/// in the pass (each tray calls its own in zone order, `section_dock::call_order`) – a closed card, and the pass is
/// discarded when it is drawn higher), each one card gap ([`crate::sections::card::gap`]) below the one before, shifted by the
/// zone's scroll offset. The gap is fixed, never measured: the first pass with zones had none (S7: the slots one gap
/// too close for a frame after switching views).
pub fn slot_top(side: Side, index: usize, item_: &str) -> f32 {
    with(|rt| {
        let Some(view) = rt.view else { return 0.0 };
        let Some(f) = frame_(rt, side, index) else { return 0.0 };
        let a = arrangement(view);
        let Some(z) = index.checked_sub(1).and_then(|i| a.side(side).zones.get(i)) else { return f.inner.top() };
        let mut y = f.inner.top() - rt.scroll.get(&(view, side, index)).copied().unwrap_or(0.0);
        let mut guessed = Vec::new();
        for it in &z.items {
            if it == item_ {
                break;
            }
            let h = match rt.heights.get(it).or(rt.heights_prev.get(it)) {
                Some(h) => *h,
                None => {
                    guessed.push(it.clone());
                    crate::sections::card::HEAD_H
                }
            };
            y += h + crate::sections::card::gap();
        }
        rt.guessed.extend(guessed);
        y
    })
}

/// While a section is dragged over zone `index` of `side`: how far `item` of it moves down (eased, a header's height
/// when it is at or after the insertion point; a gap opens where the dragged section would go).
pub fn slot_shift(ctx: &egui::Context, side: Side, index: usize, item_: &str) -> f32 {
    let drag = crate::sections::interact::zone_drag();
    let opens = with(|rt| {
        let Some(view) = rt.view else { return false };
        let Some((dragged, Some(Target::Zone { side: s, zone, index: ins }))) = drag else { return false };
        if s != side || zone != index || dragged == item_ {
            return false;
        }
        let a = arrangement(view);
        let Some(z) = index.checked_sub(1).and_then(|i| a.side(side).zones.get(i)) else { return false };
        // where it already is: no gap
        if z.items.iter().position(|i| *i == dragged) == Some(ins) {
            return false;
        }
        z.items.iter().filter(|i| **i != dragged).position(|i| i == item_).is_some_and(|p| p >= ins)
    });
    let k = ctx.animate_bool_with_time(egui::Id::unique(("zone-gap", item_)), opens, crate::section_dock::GAP_TIME as f32);
    crate::sections::card::slot_gap() * crate::section_dock::ease_out(k)
}

/// Section `item` (title `title`) was drawn at `rect` this frame (`sections::host::ZoneHost`).
pub fn drawn(item_: &str, title: &str, rect: Rect) {
    with(|rt| {
        if rt.guessed.contains(item_) && (rect.height() - crate::sections::card::HEAD_H).abs() > 0.5 {
            rt.discard = true;
        }
        rt.heights.insert(item_.to_string(), rect.height());
        rt.slots.insert(item_.to_string(), rect);
        rt.titles.insert(item_.to_string(), title.to_string());
    });
}

/// The placeholder cards drawn in further zones this frame (item, rectangle): sections the photo does not have. They
/// are cards like the others (the monkey test's check of the card gaps counts them).
pub fn placeholders() -> Vec<(String, Rect)> {
    with(|rt| rt.placeholders.clone())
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
        let a = arrangement(view);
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

/// The sides whose home zone is a tray (a section dropped there goes back into its tray): the right one, in Print both.
fn home_sides(view: View, left_home_tray: bool) -> &'static [Side] {
    match view {
        View::Print => &[Side::Left, Side::Right],
        View::Library | View::Develop if left_home_tray => &[Side::Left, Side::Right],
        _ => &[Side::Right],
    }
}

/// The zones drawn in the last frame, for judging a drag (taken once per frame by `sections::interact`).
pub fn take_hit() -> crate::sections::drag::HitMap {
    with(|rt| std::mem::take(&mut rt.hit))
}

/// The zones as drawn this frame: further zones with their sections, the home zones that are trays, every surface, the
/// drop fields.
fn note_hit(rt: &mut Rt, view: View, a: &Arrangement) {
    use crate::sections::drag::ZoneHit;
    let mut zones = Vec::new();
    for side in [Side::Left, Side::Right] {
        for (zi, z) in a.side(side).zones.iter().enumerate() {
            let Some(f) = rt.frames.get(&(side, zi + 1)) else { continue };
            let items = z.items.iter().filter_map(|i| rt.slots.get(i).map(|r| (i.clone(), *r))).collect();
            zones.push(ZoneHit { side, index: zi + 1, surface: f.surface, inner: f.inner, items });
        }
    }
    let homes = home_sides(view, rt.left_home_tray).iter().filter_map(|s| rt.frames.get(&(*s, 0)).map(|f| f.surface)).collect();
    rt.hit = crate::sections::drag::HitMap {
        view: Some(view),
        arrangement: a.clone(),
        zones,
        homes,
        panels: rt.frames.values().map(|f| f.surface).collect(),
        new_zones: rt.field_rects.iter().map(|(s, r)| (*s, *r)).collect(),
        ..Default::default()
    };
}

/// End of the frame: placeholders for moved sections whose tray was not drawn, the needs of the zones for the next
/// frame, scrolling inside the zones, the lines between zones and, while a section is dragged, its targets.
pub fn end_frame(ctx: &egui::Context) {
    let Some(view) = view() else {
        with(|rt| {
            rt.field_rects.clear();
            rt.hit = Default::default();
        });
        return;
    };
    let a = arrangement(view);
    if crate::section_order_trace::on() {
        for side in [Side::Left, Side::Right] {
            for (zi, z) in a.side(side).zones.iter().enumerate() {
                let items: Vec<(String, Option<Rect>)> = with(|rt| z.items.iter().map(|i| (i.clone(), rt.slots.get(i).copied())).collect());
                crate::section_order_trace::zone(view.key(), side.key(), zi + 1, &items);
            }
        }
    }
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
            let spacing = crate::sections::card::gap();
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
                        let title = with(|rt| rt.titles.get(it).cloned()).unwrap_or_else(|| crate::sections::registry::title_of(it));
                        let r = crate::sections::host::ZoneHost::placeholder(ctx, side, f, y, &title);
                        with(|rt| {
                            rt.heights.insert(it.clone(), r.height());
                            rt.slots.insert(it.clone(), r);
                            rt.placeholders.push((it.clone(), r));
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
            if pointer.is_some_and(|p| f.inner.contains(p) && ctx.layer_id_at(p).is_none_or(|l| l == f.layer)) {
                let dy = ctx.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
                if dy != 0.0 && max > 0.0 {
                    off = (off - dy).clamp(0.0, max);
                }
            }
            if max > 0.0 {
                off = scroll_bar(&mut ui, (side, index), f, content, off, max);
            }
            if (off - scroll).abs() > 0.01 {
                repaint = true;
            }
            // the same fades as the trays' own scroll areas (lr::card_scroll_fades): the cards fade into the window's
            // ground where more content follows above or below (user, 03.12.2026: the left zones cut off hard)
            if max > 0.0 {
                let p = ui.painter().with_clip_rect(f.inner).with_layer_id(f.layer);
                lr::scroll_fades(&p, f.inner, lr::IMAGE_BG(), off > 0.5, off < max - 0.5);
            }
            with(|rt| rt.scroll.insert((view, side, index), off));
        }
        repaint |= split_lines(&mut ui, view, side);
    }
    paint_ghosts(ctx);
    drag_overlay(ctx, &a);
    with(|rt| note_hit(rt, view, &a));
    repaint |= with(|rt| std::mem::take(&mut rt.dirty));
    if with(|rt| std::mem::take(&mut rt.discard)) {
        // a slot was placed below a section of unknown height that turned out higher: the pass is not shown
        ctx.request_discard("zone slots changed");
    }
    if repaint {
        ctx.request_repaint();
    }
}

/// The thin bar of a zone whose sections are higher than it: drag it to scroll. Returns the offset.
fn scroll_bar(ui: &mut egui::Ui, id: (Side, usize), f: Frame, content: f32, off: f32, max: f32) -> f32 {
    // 1 pt inside the zone's outer edge (the bar itself 1 pt further in)
    let room = Rect::from_min_max(egui::pos2(f.surface.left() + 1.0, f.inner.top()), egui::pos2(f.surface.right() - 1.0, f.inner.bottom()));
    edge_bar(ui, egui::Id::new(("zone-scroll", id.0.key(), id.1)), id.0, room, f.layer, f.inner.height(), content, off.clamp(0.0, max.max(0.0)))
}

/// `room` without the band of its scroll bar ([`lr::SCROLL_BAND`]): where the content of a scroll room of a side
/// panel lies. The bar stands at the panel's inner edge, towards the photo – right in the left panel, left in the
/// right one – so the content lies flush against the rail (user, 15.12.2026, replacing the outer edge of 14.12.).
pub fn content_room(side: Side, room: Rect) -> Rect {
    match side {
        Side::Left => room.with_max_x(room.right() - lr::SCROLL_BAND),
        Side::Right => room.with_min_x(room.left() + lr::SCROLL_BAND),
    }
}

/// The band of the scroll bar of a scroll room `room` of `side` (the complement of [`content_room`]).
fn bar_band(side: Side, room: Rect) -> Rect {
    match side {
        Side::Left => room.with_min_x(room.right() - lr::SCROLL_BAND),
        Side::Right => room.with_max_x(room.left() + lr::SCROLL_BAND),
    }
}

/// The thin scroll bar of a side panel's scroll room `room` (`view` high, holding `content`, scrolled by `off`) at
/// its inner edge ([`bar_band`]), painted on `layer`, looking like egui's (`lr::style`: 2 pt, 6 pt under the pointer
/// and while dragged): drag it to scroll. Returns the offset. Used where egui cannot put its bar – the zones and the
/// trays of the left panel (egui's bar always stands at the right).
pub fn edge_bar(ui: &mut egui::Ui, id: egui::Id, side: Side, room: Rect, layer: egui::LayerId, view: f32, content: f32, off: f32) -> f32 {
    let max = (content - view).max(0.0);
    let track = bar_band(side, room);
    // a track lower than the smallest thumb (or an empty content height) has no room for a bar: keep the offset
    if !(track.height() >= 16.0) || !(content > 0.0) {
        return off.clamp(0.0, max);
    }
    let len = (track.height() * view / content).clamp(16.0, track.height());
    let top = track.top() + (track.height() - len) * if max > 0.0 { off / max } else { 0.0 };
    let r = ui.interact(track, id, egui::Sense::drag());
    let mut off = off;
    if r.dragged() && track.height() > len {
        off = (off + r.drag_delta().y * max / (track.height() - len)).clamp(0.0, max);
    }
    // the band stays reserved; the bar itself fades while nobody scrolls or hovers the panel (`panel_bar`)
    let look = crate::panel_bar::look(ui.ctx(), id, room, layer, off, r.hovered() || r.dragged());
    if look.alpha <= 0.0 {
        return off;
    }
    let wide = r.hovered() || r.dragged() || look.wide;
    let w = if wide { 6.0 } else { 2.0 };
    // 3 pt from the photo-side edge: the width grip of the panel reaches 2 pt into the panel
    let x = match side {
        Side::Left => egui::Rangef::new(track.right() - 3.0 - w, track.right() - 3.0),
        Side::Right => egui::Rangef::new(track.left() + 3.0, track.left() + 3.0 + w),
    };
    let thumb = Rect::from_x_y_ranges(x, egui::Rangef::new(top, top + len));
    let alpha = if r.dragged() { 0.55 } else if wide { 0.4 } else { 0.25 };
    ui.painter().clone().with_layer_id(layer).rect_filled(thumb, 1.0, lr::TEXT().gamma_multiply(alpha * look.alpha));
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
            set_weights(view, side, true, |w| {
                for k in [i - 1, i] {
                    if let Some(w) = w.get_mut(k) {
                        *w = if k == 0 { HOME_W } else { ZONE_W };
                    }
                }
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
                // written when the line is let go
                set_weights(view, side, false, |w| {
                    if let Some(w) = w.get_mut(i - 1) {
                        *w = wa;
                    }
                    if let Some(w) = w.get_mut(i) {
                        *w = wb;
                    }
                });
                repaint = true;
            }
        }
        if r.drag_stopped() {
            with(|rt| rt.split = None);
            crate::sections::runtime::save_zones();
        }
    }
    repaint
}

/// The surfaces below a home zone that are not zones: the drop field while a section is dragged (an empty surface
/// with a fine dashed frame and "＋ Neuer Bereich"; under the pointer a little lighter with a clearer frame) and a
/// second zone closing after its last section went.
fn paint_ghosts(ctx: &egui::Context) {
    let ghosts = with(|rt| rt.ghosts.clone());
    let painter = ctx.layer_painter(egui::LayerId::background());
    for (side, (r, field)) in ghosts {
        if !field {
            painter.rect_filled(r, lr::RADIUS_SURFACE, lr::PANEL());
            continue;
        }
        let hot = crate::sections::interact::new_zone_target(side);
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

/// While a section is dragged over an empty zone: its outline (among sections, the gap that opens shows the place,
/// `slot_shift`; back in its tray, the gap there, `section_dock::finish`).
fn drag_overlay(ctx: &egui::Context, a: &Arrangement) {
    let Some((dragged, Some(Target::Zone { side, zone, .. }))) = crate::sections::interact::zone_drag() else { return };
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("panel-zones-drag")));
    let (frame, slots) = with(|rt| (rt.frames.get(&(side, zone)).copied(), rt.slots.clone()));
    let Some(f) = frame else { return };
    let others = a.side(side).zones.get(zone - 1).map_or(0, |z| z.items.iter().filter(|i| **i != dragged && slots.contains_key(*i)).count());
    if others == 0 {
        dashed(&painter, f.surface.shrink(2.0), lr::TEXT_STRONG());
    }
}

/// A dashed outline.
pub(crate) fn dashed(p: &egui::Painter, r: Rect, c: egui::Color32) {
    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    p.extend(egui::Shape::dashed_line(&pts, egui::Stroke::new(1.0, c), 4.0, 3.0));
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

/// Test hook (own data folder only, nothing is stored): `GRAINEO_PANELS_TEST="left=info/keywords;right=edit/details,
/// edit/lens;closed=info/keywords;scroll=left1:120;anim=3;view=library"` – `left=`/`right=` gives that side a second
/// zone with these sections, `std`/`none` the default (one zone per side); `closed=` starts these sections collapsed,
/// `scroll=` scrolls a zone (side and frame index) by that many points, `anim=` sets the time of the soft opening and
/// closing in seconds (screenshots of the animation running).
fn test_hook() -> Option<TestHook> {
    parse_test(&crate::sections::test_hooks::var("GRAINEO_PANELS_TEST")?)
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
    let mut a = if std { Arrangement::default() } else { Arrangement { left: SideLayout::default(), right: SideLayout::default() } };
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
    use serde_json::{json, Value};

    fn from_value(view: View, v: &Value) -> Arrangement {
        crate::sections::store::arrangement_from_value(view, v)
    }

    /// The stored object of all views.
    fn all_to_value(views: &[(View, &Arrangement)]) -> Value {
        let mut v = json!({ "v": 1 });
        for (view, a) in views {
            v[view.key()] = crate::sections::store::arrangement_to_value(a);
        }
        v
    }

    #[test]
    fn left_home_is_a_tray_only_when_a_tool_is_shown() {
        assert_eq!(home_sides(View::Develop, false), &[Side::Right]);
        assert_eq!(home_sides(View::Develop, true), &[Side::Left, Side::Right]);
        assert_eq!(home_sides(View::Library, true), &[Side::Left, Side::Right]);
        assert_eq!(home_sides(View::Darkroom, true), &[Side::Right]);
        assert_eq!(home_sides(View::Print, false), &[Side::Left, Side::Right]);
    }

    /// A zone registered last frame counts for a tray drawn before its panel this frame (darkroom: the tray before the
    /// film list), in the same view only.
    #[test]
    fn a_zone_of_the_last_frame_counts_in_the_same_view_only() {
        let r = Rect::from_min_size(egui::pos2(0.0, 400.0), egui::vec2(300.0, 200.0));
        let layer = egui::LayerId::background();
        begin_frame(Some(View::Darkroom));
        register(Side::Left, 1, r, r, layer);
        begin_frame(Some(View::Darkroom));
        assert_eq!(frame(Side::Left, 1).map(|f| f.inner), Some(r), "drawn later this frame: last frame's");
        register(Side::Left, 1, r, r, layer);
        begin_frame(Some(View::Develop));
        assert!(frame(Side::Left, 1).is_none(), "another view: none");
    }

    #[test]
    fn the_former_border_tray_moves_into_the_print_tray() {
        let v = json!({"v": 1, "darkroom": {"left": {"zones": [{"items": ["darkroom-border/rand_rahmen"]}]}}});
        let a = from_value(View::Darkroom, &v);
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
        let mut a = Arrangement::default();
        assert!(a.left.zones.is_empty() && a.right.zones.is_empty(), "one zone per side by default");
        assert_eq!(a.zone_of("info/keywords"), None, "the history stays in its tray by default");
        // a second zone on the left, then on the right
        assert!(a.move_to("info/keywords", Target::NewZone(Side::Left)));
        assert!(a.move_to("edit/details", Target::NewZone(Side::Right)));
        assert_eq!(a.zone_of("edit/details"), Some((Side::Right, 1)));
        // before the history in the left zone
        assert!(a.move_to("edit/details", Target::Zone { side: Side::Left, zone: 1, index: 0 }));
        assert_eq!(a.left.zones[0].items, vec!["edit/details", "info/keywords"]);
        assert!(a.right.zones.is_empty(), "an emptied zone disappears");
        // re-sorting inside a zone: the index counts the others
        assert!(a.move_to("edit/details", Target::Zone { side: Side::Left, zone: 1, index: 1 }));
        assert_eq!(a.left.zones[0].items, vec!["info/keywords", "edit/details"]);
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
        let mut a = Arrangement::default();
        assert!(a.move_to("edit/details", Target::NewZone(Side::Left)));
        assert_eq!(a.left.zones.len(), 1);
        assert!(!a.move_to("edit/lens", Target::NewZone(Side::Left)), "a third zone");
        assert_eq!(a.zone_of("edit/lens"), None);
        // the second zone takes it instead
        assert!(a.move_to("edit/lens", Target::Zone { side: Side::Left, zone: 1, index: 1 }));
        assert_eq!(a.left.zones[0].items, vec!["edit/details", "edit/lens"]);
        // the only section of the second zone may start it again (its own zone goes first): same arrangement
        let mut b = Arrangement::default();
        b.move_to("edit/details", Target::NewZone(Side::Left));
        assert!(!b.move_to("edit/details", Target::NewZone(Side::Left)));
        assert_eq!(b.left.zones.len(), 1);
    }

    #[test]
    fn stored_and_read_back_the_same() {
        let mut a = Arrangement::default();
        a.move_to("edit/tone_curve", Target::NewZone(Side::Right));
        a.move_to("info/keywords", Target::NewZone(Side::Left));
        a.left.home_w = 2.5;
        let v = all_to_value(&[(View::Develop, &a)]);
        assert_eq!(from_value(View::Develop, &v), a);
        // the other view was not stored: its default
        assert_eq!(from_value(View::Library, &v), Arrangement::default());
    }

    #[test]
    fn old_missing_and_broken_values_fall_back_to_the_default() {
        let d = Arrangement::default();
        assert_eq!(from_value(View::Develop, &Value::Null), d);
        assert_eq!(from_value(View::Develop, &json!("kaputt")), d);
        // another version
        assert_eq!(from_value(View::Develop, &json!({"v": 99, "develop": {"left": {"zones": []}}})), d);
        // a side of the wrong type: that side's default, the other side as stored
        let v = json!({"v": 1, "develop": {"left": 5, "right": {"w": 2, "zones": [{"items": ["edit/lens"]}]}}});
        let a = from_value(View::Develop, &v);
        assert_eq!(a.left, d.left);
        assert_eq!(a.right, SideLayout { home_w: 2.0, zones: vec![zone(&["edit/lens"])] });
        // split sections (1.7): both parts take the place of the stored one
        let v = json!({"v": 1, "develop": {"right": {"zones": [{"items": ["edit/effects", "edit/basic", "edit/details"]}]}}});
        let a = from_value(View::Develop, &v);
        assert_eq!(a.right.zones[0].items, vec!["edit/effects", "edit/white_balance", "edit/tone", "edit/sharpening", "edit/noise"]);
        // unknown, doubled, empty and wrongly typed parts are left out; weights out of range take the default
        let v = json!({"v": 1, "develop": {
            "left": {"w": -3, "zones": [
                {"w": "x", "items": ["info/keywords", "info/keywords", 7, "nope/x", "edit/"]},
                {"items": []},
                "zone",
                {"w": 1e9, "items": ["edit/details", "info/keywords"]},
                {"items": ["edit/lens"]}
            ]},
            "right": {"zones": [{"items": ["edit/details"]}]}
        }});
        let a = from_value(View::Develop, &v);
        assert_eq!(a.left.home_w, HOME_W);
        // an older arrangement with three zones per side: the zones beyond the second go, their sections back home
        assert_eq!(a.left.zones, vec![zone(&["info/keywords"])], "at most two zones per side");
        assert_eq!(a.zone_of("edit/details"), None);
        assert_eq!(a.zone_of("edit/lens"), None);
        assert!(a.right.zones.is_empty(), "a section is never in two zones");
        // what is written is read back the same
        assert_eq!(from_value(View::Develop, &all_to_value(&[(View::Develop, &a)])), a);
    }

    #[test]
    fn the_test_hook_builds_an_arrangement() {
        let t = parse_test("left=info/keywords,edit/details;right=edit/lens;closed=info/keywords;scroll=left1:120;anim=3").unwrap();
        assert_eq!(t.anim, Some(3.0));
        assert_eq!(t.view, View::Develop);
        assert_eq!(t.arrangement.left.zones, vec![zone(&["info/keywords", "edit/details"])]);
        assert_eq!(t.arrangement.right.zones, vec![zone(&["edit/lens"])]);
        assert_eq!(t.closed, vec!["info/keywords"]);
        assert_eq!(t.scroll, vec![(Side::Left, 1, 120.0)]);
        assert_eq!(parse_test("std").unwrap().arrangement, Arrangement::default());
        assert!(parse_test("none").unwrap().arrangement.left.zones.is_empty());
        let p = parse_test("view=print;right=darkroom-print/papier").unwrap();
        assert_eq!(p.view, View::Print);
        assert_eq!(p.arrangement.right.zones, vec![zone(&["darkroom-print/papier"])]);
    }

    /// Print has its own arrangement, stored next to the others: sections of both print trays move like those of
    /// Develop, the default is one zone per side, and each view reads back only its own.
    #[test]
    fn print_is_stored_on_its_own_and_falls_back_to_one_zone_per_side() {
        let d = Arrangement::default();
        assert!(d.left.zones.is_empty() && d.right.zones.is_empty());
        let mut a = d.clone();
        assert!(a.move_to("darkroom-print/abzug", Target::NewZone(Side::Left)));
        assert!(a.move_to("darkroom-print/papier", Target::NewZone(Side::Right)));
        assert!(a.move_to("darkroom-print/rand_rahmen", Target::Zone { side: Side::Left, zone: 1, index: 0 }));
        assert_eq!(a.left.zones, vec![zone(&["darkroom-print/rand_rahmen", "darkroom-print/abzug"])]);
        // never a third zone on a side
        assert!(!a.move_to("darkroom-print/grad_und_papierton", Target::NewZone(Side::Left)));
        let mut dev = Arrangement::default();
        assert!(dev.move_to("info/keywords", Target::NewZone(Side::Left)));
        let v = all_to_value(&[(View::Develop, &dev), (View::Print, &a)]);
        assert_eq!(from_value(View::Print, &v), a);
        assert_eq!(from_value(View::Develop, &v), dev);
        assert_eq!(from_value(View::Library, &v), Arrangement::default());
        // back home: the zone closes
        assert!(a.move_to("darkroom-print/papier", Target::Home));
        assert!(a.right.zones.is_empty());
        // missing, broken, of another version or with unknown sections: one zone per side
        assert_eq!(from_value(View::Print, &json!({"v": 1})), d);
        assert_eq!(from_value(View::Print, &json!({"v": 1, "print": "kaputt"})), d);
        assert_eq!(from_value(View::Print, &json!({"v": 99, "print": {"left": {"zones": [{"items": ["darkroom-print/papier"]}]}}})), d);
        let v = json!({"v": 1, "print": {"left": {"w": -3, "zones": [{"w": "x", "items": ["unknown/x", "darkroom-print/papier", "darkroom-print/papier", 7]}]}, "right": 5}});
        let r = from_value(View::Print, &v);
        assert_eq!(r.left.home_w, HOME_W);
        assert_eq!(r.left.zones, vec![Zone { w: ZONE_W, items: vec!["darkroom-print/papier".into()] }]);
        assert_eq!(r.right, d.right);
    }
}

/// Tests: where `item` was drawn last (in a zone).
#[cfg(test)]
pub fn slot_rect_for_test(item_: &str) -> Option<Rect> {
    with(|rt| rt.slots.get(item_).copied())
}
