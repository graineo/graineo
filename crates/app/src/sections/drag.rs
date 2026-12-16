//! Dragging a section as one state machine (1.8.0 rebuild).
//!
//! One machine for every drag of a section: a header in its tray, a header in a zone of a side panel and the header of
//! a floating field – and the rows of a list sorted by dragging (the slider favourites, [`Source::Row`]). `Idle → Pressed → Dragging(source, target) → drop/cancel`. It knows no egui context: [`step`]
//! takes the pointer of this frame ([`Input`]) and the geometry drawn in the last frame ([`HitMap`]) and returns the
//! next state, the commands for the model (`model::Command`, applied by `sections::interact`) and effects for the
//! drawing (a click on the header, the copy gliding into place). Nothing else changes the model while dragging: a
//! floating field moved over the photo is drawn at the place the state says, it is stored when it is let go.
//!
//! The target is judged on the geometry that was drawn – the slots of a tray **with** the gap that opened, the
//! sections of a zone where they were drawn, the drop field "Neuer Bereich", the fill below the last card (the end of
//! the tray) – so what the user sees under the pointer is where the section goes (test.7: the hit test used other
//! slots than the drawing). Escape cancels in every phase, so does the loss of the window's focus; after that nothing
//! happens until the button is let go.

use eframe::egui;
use egui::{Pos2, Rect, Vec2};

use super::model::{item, Arrangement, Command, Side, Target as ZoneTarget, View, FAVORITES_LIST};
use crate::section_dock::{clamp, outside_tray, snap, Anchors, FLOAT_HEAD_H};

/// Distance the pointer has to move with the button held on a header before it is dragged (below it the press stays
/// a click: open/close; a small tremble starts nothing).
pub const THRESHOLD: f32 = 4.5;

/// Where the held section lies.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// docked in its tray
    Tray,
    /// in a further zone of a side panel
    Zone,
    /// a floating field; `start` its place when it was pressed
    Field { start: Pos2 },
    /// a row of a list sorted by dragging (`Held::tray` names the list, `key` the row; the slider favourites,
    /// `model::FAVORITES_LIST`): it moves only within its list, a click on it does nothing here
    Row,
    /// A whole tool on one of the rails.
    Tool { side: Side, view: Option<View> },
}

/// The section a press is on: tray, key, where it lies, its title and its header as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub tray: String,
    pub key: String,
    pub source: Source,
    pub title: String,
    pub head: Rect,
}

impl Held {
    pub fn item(&self) -> String {
        item(&self.tray, &self.key)
    }

    fn field(&self) -> Option<Pos2> {
        match self.source {
            Source::Field { start } => Some(start),
            _ => None,
        }
    }
}

/// Where the held section would go if it were let go now.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// nowhere: nothing changes
    None,
    /// in its own tray right before that section (`None`: at the end – below the last card, onto the fill)
    TrayBefore(Option<String>),
    /// among the sections of a further zone (frame index ≥ 1), before the `index`-th of the others
    Zone { side: Side, zone: usize, index: usize },
    /// the drop field "Neuer Bereich" of a side: a new zone
    NewZone(Side),
    /// out of its zone back into its tray (drawn last frame), right before that section
    Home(Option<String>),
    /// out of its zone back into its tray, which is not on screen: at its old place
    HomeOldPlace,
    /// out on the photo: a floating field with its top left there
    Photo(Pos2),
    /// a floating field moved on the photo: its place (caught, clamped) and whether that is the stack column
    FieldPlace { at: Pos2, in_stack: bool },
    /// a row of a list right before that row (`None`: at the end)
    RowBefore(Option<String>),
    /// Insert a tool on the opposite rail, before this tool (or at the end).
    ToolRail { side: Side, before: Option<String> },
}

/// The drag of a section.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Drag {
    #[default]
    Idle,
    /// the button went down on a header (`at`), not moved past [`THRESHOLD`] yet; `covered`: a sticky copy of a header
    /// lay over the press (its click is the copy's, `sticky::covers`)
    Pressed { held: Held, at: Pos2, covered: bool },
    /// dragged: since when, the target now; a field lifted off the photo over a panel since `lifted`, and where it
    /// waits on the photo (`field`: its last place and whether that is the stack)
    Dragging { held: Held, at: Pos2, since: f64, target: Target, lifted: Option<f64>, field: Option<(Pos2, bool)> },
    /// cancelled (Escape, focus lost): nothing until the button is let go
    Cancelled,
}

/// The pointer this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Input {
    /// the primary button is held
    pub down: bool,
    pub pos: Option<Pos2>,
    /// Escape was pressed
    pub esc: bool,
    /// the window lost its focus (the button's release may never arrive)
    pub lost: bool,
    pub now: f64,
    /// a held press is a drag at once (test hook `GRAINEO_SECTION_DRAG`)
    pub force: bool,
}

/// What the drawing does after a step.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// a click on the header (pressed and let go without dragging): open/close
    Toggle { tray: String, key: String },
    /// the copy glides from `from` into the section's place (new or old)
    Settle { tray: String, key: String, from: Rect, title: String },
}

/// The result of a step besides the new state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Out {
    pub commands: Vec<Command>,
    pub effects: Vec<Effect>,
    /// A tool move, applied by the placement owner.
    pub tool_drop: Option<(String, Side, Option<String>, Option<View>)>,
    /// lines for the log
    pub log: Vec<String>,
}

/// A tray drawn on screen last frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrayHit {
    pub tray: String,
    /// its docked part (none when every section of it floats or lies in a zone)
    pub rect: Option<Rect>,
    /// its docked sections in display order as drawn: shifted by the gap that opened, the held one's closing box
    pub slots: Vec<(String, Rect)>,
    /// the sections it drew, in code order
    pub code: Vec<String>,
}

/// A further zone of a side panel on screen last frame (frame index ≥ 1) and its sections as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneHit {
    pub side: Side,
    pub index: usize,
    pub surface: Rect,
    pub inner: Rect,
    pub items: Vec<(String, Rect)>,
}

/// A rail and the tools drawn on it in visual order.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolRailHit {
    pub side: Side,
    pub rect: Rect,
    pub tools: Vec<(String, Rect)>,
    /// Fixed buttons, reported for test geometry but not insertion targets.
    pub fixed: Vec<(String, Rect)>,
}

/// The geometry drawn in the last frame, everything a drop is judged on (built per frame, never kept as state).
#[derive(Clone, Debug, Default)]
pub struct HitMap {
    /// the view of the side panels (`None`: no zones – darkroom without them, full preview)
    pub view: Option<View>,
    pub arrangement: Arrangement,
    /// trays drawn visibly
    pub trays: Vec<TrayHit>,
    pub zones: Vec<ZoneHit>,
    pub tool_rails: Vec<ToolRailHit>,
    /// the home zones that are trays (a section let go there goes back into its tray); empty: everything counts
    pub homes: Vec<Rect>,
    /// every zone's surface, home zones included
    pub panels: Vec<Rect>,
    /// the open drop fields "Neuer Bereich"
    pub new_zones: Vec<(Side, Rect)>,
    /// the floating fields (tray, key, rect)
    pub fields: Vec<(String, String, Rect)>,
    /// the lists sorted by dragging: list, its rows (key, rect) top to bottom
    pub lists: Vec<(String, Vec<(String, Rect)>)>,
    pub anchors: Option<Anchors>,
    /// where fields may lie
    pub bounds: Option<Rect>,
}

/// Before which of the other `slots` (key, rect as drawn) `key` goes with the pointer at `y`: the first whose middle is
/// below `y` (`None`: the end).
pub fn drop_before(slots: &[(String, Rect)], key: &str, y: f32) -> Option<String> {
    slots.iter().filter(|(k, _)| k != key).find(|(_, r)| y < r.center().y).map(|(k, _)| k.clone())
}

/// Insertion index among the other sections of a zone (`centers`, top to bottom) for the pointer at `y`.
pub fn insert_index(centers: &[f32], y: f32) -> usize {
    centers.iter().position(|c| y < *c).unwrap_or(centers.len())
}

/// Top left of the floating field outline while a header is dragged out onto the photo: the pointer keeps its place
/// on the header (at most the header's height down).
pub fn field_origin(p: Pos2, grab: Vec2) -> Pos2 {
    p - egui::vec2(grab.x.min(crate::lr::FLOAT_W - 24.0), grab.y.min(FLOAT_HEAD_H - 8.0))
}

impl HitMap {
    fn tray(&self, tray: &str) -> Option<&TrayHit> {
        self.trays.iter().find(|t| t.tray == tray)
    }

    /// Can sections of `tray` move into zones here?
    pub fn movable(&self, tray: &str) -> bool {
        self.view.is_some() && super::registry::movable(tray)
    }

    fn over_home(&self, p: Pos2) -> bool {
        self.homes.is_empty() || self.homes.iter().any(|r| r.contains(p))
    }

    /// Right over a side panel (a zone or a drop field), without the gap around it: a field held there lifts off the
    /// photo.
    pub fn over_panel(&self, p: Pos2) -> bool {
        self.panels.iter().any(|r| r.contains(p)) || self.new_zones.iter().any(|(_, r)| r.contains(p))
    }

    fn over_panels(&self, p: Pos2) -> bool {
        let g = crate::lr::GAP;
        self.panels.iter().any(|r| r.expand(g).contains(p)) || self.new_zones.iter().any(|(_, r)| r.expand(g).contains(p))
    }

    /// Out on the photo for a section of `tray`: left of its tray, not over a side panel.
    pub fn over_photo(&self, tray: &str, p: Pos2) -> bool {
        self.tray(tray).and_then(|t| t.rect).is_none_or(|r| outside_tray(r, p)) && !self.over_panels(p)
    }

    /// The column (left edge, width) of the zone or drop field under `p`, for the copy of a dragged header.
    fn column_at(&self, p: Pos2) -> Option<(f32, f32)> {
        let pad = crate::sections::card::PAD;
        self.zones
            .iter()
            .find(|z| z.surface.contains(p))
            .map(|z| {
                let room = crate::panel_zones::content_room(z.side, z.inner);
                (room.left() + pad, room.width() - 2.0 * pad)
            })
            .or_else(|| self.new_zones.iter().find(|(_, r)| r.contains(p)).map(|(_, r)| (r.left() + pad, r.width() - 2.0 * pad)))
    }

    /// Where the copy of a header held at `grab` (size `size`) is with the pointer at `p`: in the column under the
    /// pointer (a zone, else the held section's tray), following it up and down.
    pub fn ghost_rect(&self, tray: &str, p: Pos2, grab: Vec2, size: Vec2) -> Rect {
        let (x, w) = self.column_at(p).or(self.tray(tray).and_then(|t| t.rect).map(|t| (t.left(), size.x))).unwrap_or((p.x - grab.x, size.x));
        Rect::from_min_size(egui::pos2(x, p.y - grab.y), egui::vec2(w, size.y))
    }

    /// The target of `held` pressed at `at` with the pointer at `p`.
    pub fn target(&self, held: &Held, at: Pos2, p: Pos2) -> Target {
        if let Source::Tool { side, view } = held.source {
            if self.view != view { return Target::None; }
            return self.tool_rails.iter().find(|r| r.side != side && r.rect.contains(p)).map_or(Target::None, |r| {
                Target::ToolRail { side: r.side, before: r.tools.iter().find(|(_, rect)| p.y < rect.center().y).map(|(key, _)| key.clone()) }
            });
        }
        if held.source == Source::Row {
            // within its list only, judged on the rows as drawn; a list not drawn takes nothing
            return self.lists.iter().find(|(l, _)| *l == held.tray).map_or(Target::None, |(_, rows)| Target::RowBefore(drop_before(rows, &held.key, p.y)));
        }
        let it = held.item();
        if let Some(start) = held.field() {
            if !self.over_panel(p) {
                return self.field_place(held, start + (p - at));
            }
        }
        if self.movable(&held.tray) {
            for (side, r) in &self.new_zones {
                if r.contains(p) && self.arrangement.clone().move_to(&it, ZoneTarget::NewZone(*side)) {
                    return Target::NewZone(*side);
                }
            }
            if let Some(z) = self.zones.iter().find(|z| z.surface.contains(p)) {
                let centers: Vec<f32> = z.items.iter().filter(|(i, _)| *i != it).map(|(_, r)| r.center().y).collect();
                return Target::Zone { side: z.side, zone: z.index, index: insert_index(&centers, p.y) };
            }
        }
        if self.over_home(p) {
            let tray = self.tray(&held.tray);
            match held.source {
                Source::Zone if self.arrangement.zone_of(&it).is_some() => {
                    return tray.map_or(Target::HomeOldPlace, |t| Target::Home(drop_before(&t.slots, &held.key, p.y)));
                }
                Source::Tray => {
                    if let Some(t) = tray.filter(|t| t.rect.is_none_or(|r| !outside_tray(r, p))) {
                        return Target::TrayBefore(drop_before(&t.slots, &held.key, p.y));
                    }
                }
                Source::Field { .. } => {
                    if let Some(t) = tray {
                        return Target::TrayBefore(drop_before(&t.slots, &held.key, p.y));
                    }
                }
                Source::Zone | Source::Row | Source::Tool { .. } => {}
            }
        }
        if held.field().is_none() && self.anchors.is_some() && self.over_photo(&held.tray, p) {
            return Target::Photo(field_origin(p, at - held.head.min));
        }
        Target::None
    }

    /// A field whose top left would be at `origin`: caught at the lines of the window and the other fields, clamped
    /// into the window.
    fn field_place(&self, held: &Held, origin: Pos2) -> Target {
        let (Some(a), Some(bounds)) = (self.anchors, self.bounds) else { return Target::None };
        let own = |t: &String, k: &String| *t == held.tray && *k == held.key;
        let h = self.fields.iter().find(|(t, k, _)| own(t, k)).map_or(FLOAT_HEAD_H, |f| f.2.height());
        let others: Vec<Rect> = self.fields.iter().filter(|(t, k, _)| !own(t, k)).map(|f| f.2).collect();
        let (q, in_stack) = snap(origin, h, &others, a);
        Target::FieldPlace { at: clamp(q, h, bounds, a.stack_x, a.w), in_stack }
    }

    /// The offset of a field at `at` (relative to the stack column and the top of the panels).
    fn offset(&self, at: Pos2) -> Option<[f32; 2]> {
        self.anchors.map(|a| [at.x - a.stack_x, at.y - a.top])
    }
}

/// A press on the header of `held` at `at` (only from rest: a press during a drag or after a cancel is ignored).
pub fn press(d: Drag, held: Held, at: Pos2, covered: bool) -> Drag {
    match d {
        Drag::Idle => Drag::Pressed { held, at, covered },
        other => other,
    }
}

/// One frame of the drag.
pub fn step(d: Drag, i: &Input, hit: &HitMap) -> (Drag, Out) {
    let mut out = Out::default();
    let view_changed = match &d {
        Drag::Pressed { held, .. } | Drag::Dragging { held, .. } => matches!(held.source, Source::Tool { view, .. } if view != hit.view),
        _ => false,
    };
    let stop = i.esc || i.lost || view_changed;
    let after_stop = if i.down && !i.lost { Drag::Cancelled } else { Drag::Idle };
    let next = match d {
        Drag::Idle => Drag::Idle,
        Drag::Cancelled => {
            if i.down && !i.lost {
                Drag::Cancelled
            } else {
                Drag::Idle
            }
        }
        Drag::Pressed { held, at, covered } => {
            if stop {
                after_stop
            } else if !i.down {
                if !covered && !matches!(held.source, Source::Row | Source::Tool { .. }) {
                    out.effects.push(Effect::Toggle { tray: held.tray, key: held.key });
                }
                Drag::Idle
            } else if i.force || i.pos.is_some_and(|p| p.distance(at) > THRESHOLD) {
                let p = i.pos.unwrap_or(at);
                let target = hit.target(&held, at, p);
                let lifted = (held.field().is_some() && hit.over_panel(p)).then_some(i.now);
                let field = match &target {
                    Target::FieldPlace { at, in_stack } => Some((*at, *in_stack)),
                    _ => None,
                };
                Drag::Dragging { held, at, since: i.now, target, lifted, field }
            } else {
                Drag::Pressed { held, at, covered }
            }
        }
        Drag::Dragging { held, at, since, target, lifted, field } => {
            let p = i.pos;
            if stop {
                if held.field().is_none() && !matches!(held.source, Source::Row | Source::Tool { .. }) {
                    if let Some(p) = p {
                        // the copy glides back, nothing moves
                        out.effects.push(Effect::Settle { tray: held.tray.clone(), key: held.key.clone(), from: hit.ghost_rect(&held.tray, p, at - held.head.min, held.head.size()), title: held.title.clone() });
                    }
                }
                out.log.push(format!("section {}: drag cancelled ({})", held.item(), if i.esc { "Esc" } else if view_changed { "view changed" } else { "focus lost" }));
                after_stop
            } else {
                let target = p.map_or(target, |p| hit.target(&held, at, p));
                let over = p.is_some_and(|p| hit.over_panel(p));
                let lifted = if held.field().is_some() && over { lifted.or(Some(i.now)) } else { None };
                let field = match &target {
                    Target::FieldPlace { at, in_stack } => Some((*at, *in_stack)),
                    _ => field,
                };
                if i.down {
                    Drag::Dragging { held, at, since, target, lifted, field }
                } else {
                    drop(&held, at, &target, field, p, hit, &mut out);
                    Drag::Idle
                }
            }
        }
    };
    (next, out)
}

/// The held section let go over `target`: the commands and the glide of its copy.
fn drop(held: &Held, at: Pos2, target: &Target, field: Option<(Pos2, bool)>, p: Option<Pos2>, hit: &HitMap, out: &mut Out) {
    if let Source::Tool { view, .. } = held.source {
        if let Target::ToolRail { side, before } = target {
            out.tool_drop = Some((held.key.clone(), *side, before.clone(), view));
        }
        return;
    }
    let (tray, key, it) = (held.tray.clone(), held.key.clone(), held.item());
    let view = hit.view.unwrap_or(View::Develop);
    let code = hit.tray(&tray).map(|t| t.code.clone()).unwrap_or_default();
    let is_field = held.field().is_some();
    let mut put = true;
    match target {
        Target::None => {
            put = false;
            if let (true, Some((place, in_stack))) = (is_field, field) {
                // nowhere to go on a panel: the field stays where it waited on the photo
                out.commands.push(Command::MoveField { tray: tray.clone(), key: key.clone(), offset: if in_stack { None } else { hit.offset(place) } });
            }
        }
        Target::TrayBefore(before) => {
            if is_field {
                out.commands.push(Command::Dock { tray: tray.clone(), key: key.clone() });
                out.log.push(format!("section {key} put from its floating field back into its tray"));
            }
            let slots = hit.tray(&tray).map(|t| t.slots.clone()).unwrap_or_default();
            let own = slots.iter().position(|(k, _)| *k == key);
            let others: Vec<&String> = slots.iter().map(|(k, _)| k).filter(|k| **k != key).collect();
            let i = before.as_ref().and_then(|b| others.iter().position(|k| *k == b)).unwrap_or(others.len());
            // already there: nothing to store
            if is_field || own != Some(i) {
                out.commands.push(Command::MoveBefore { tray: tray.clone(), key: key.clone(), before: before.clone(), present: code });
            }
        }
        Target::Zone { side, zone, index } => {
            if is_field {
                out.commands.push(Command::Dock { tray: tray.clone(), key: key.clone() });
            }
            out.commands.push(Command::MoveToZone { view, item: it.clone(), target: ZoneTarget::Zone { side: *side, zone: *zone, index: *index } });
            out.log.push(format!("section {it} moved to zone {} {zone} at {index}", side.key()));
        }
        Target::NewZone(side) => {
            if is_field {
                out.commands.push(Command::Dock { tray: tray.clone(), key: key.clone() });
            }
            out.commands.push(Command::MoveToZone { view, item: it.clone(), target: ZoneTarget::NewZone(*side) });
            out.log.push(format!("section {it} moved to a new zone {}", side.key()));
        }
        Target::Home(before) => {
            out.commands.push(Command::Home { view, item: it.clone(), before: before.clone(), present: code });
            out.log.push(format!("section {it} back into its tray"));
        }
        Target::HomeOldPlace => {
            out.commands.push(Command::MoveToZone { view, item: it.clone(), target: ZoneTarget::Home });
            out.log.push(format!("section {it} back into its tray (at its place)"));
        }
        Target::Photo(origin) => {
            put = false;
            if let (Some(a), Some(bounds)) = (hit.anchors, hit.bounds) {
                let c = clamp(*origin, FLOAT_HEAD_H, bounds, a.stack_x, a.w);
                out.commands.push(Command::Float { view, tray: tray.clone(), key: key.clone(), offset: hit.offset(c) });
                out.log.push(format!("section {key} detached by dragging its header onto the photo"));
            }
        }
        Target::FieldPlace { at: place, in_stack } => {
            put = false;
            out.commands.push(Command::MoveField { tray: tray.clone(), key: key.clone(), offset: if *in_stack { None } else { hit.offset(*place) } });
        }
        Target::ToolRail { .. } => unreachable!("only a tool can target a rail"),
        Target::RowBefore(before) => {
            put = false;
            if tray == FAVORITES_LIST {
                let shown = hit.lists.iter().find(|(l, _)| *l == tray).map(|(_, rows)| rows.iter().map(|(k, _)| k.clone()).collect()).unwrap_or_default();
                out.commands.push(Command::MoveFavorite { id: key.clone(), before: before.clone(), shown });
            }
        }
    }
    // the copy glides from where it was let go into the section's place (a section let go nowhere: back to its old one;
    // a row has no copy)
    if let Some(p) = p.filter(|_| held.source != Source::Row && (put || !is_field && matches!(target, Target::None))) {
        let (grab, size) = if is_field { (at - held.head.min, egui::vec2(hit.anchors.map_or(crate::lr::FLOAT_W, |a| a.w), crate::lr::SECTION_HEAD_H)) } else { (at - held.head.min, held.head.size()) };
        out.effects.push(Effect::Settle { tray, key, from: hit.ghost_rect(&held.tray, p, grab, size), title: held.title.clone() });
    }
}

#[cfg(test)]
mod tests;
