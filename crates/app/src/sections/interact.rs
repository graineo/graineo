//! The drag of a section at run time (1.8.0 rebuild, step S5): the one state of the machine in [`super::drag`], fed
//! once per pass with the pointer and the geometry drawn last pass; its commands go to the model
//! (`sections::runtime::apply`), its effects to the drawing. Per UI thread, like the model's owner.
//!
//! - [`frame`] steps the machine at the start of every pass (`section_dock::begin_frame`; a tray drawn without it –
//!   tests – steps it from its scope). The drag goes on whether or not its header is drawn.
//! - Headers report presses ([`press`]) and themselves ([`head_seen`]); a click (pressed and let go without dragging)
//!   comes back as [`take_click`]. The same for headers in a tray, in a zone and of a floating field.
//! - The drawing asks what to show: the dragged section ([`is_dragging`], [`box_closing`]), the gap in a tray
//!   ([`gap`]), the target in the zones ([`zone_drag`], [`zones_open`]), the place of a moved field ([`field_at`]).
//! - Escape belongs to a running drag ([`consumes_escape`], the only place the app asks).
//! - The rows of a list sorted by dragging (the slider favourites) use the same machine: a press on a row's handle
//!   ([`press`] with `Source::Row`), the rows drawn reported to `geometry::rows_drawn`, the drawing asks [`row_drag`].
//! - Test hook `GRAINEO_SECTION_DRAG` (own data folder): `"presence@600,300"` holds the header of that section at that
//!   point (window points), `"…@12"` only from 12 s after the start, `"…@12@14"` lets it go at 14 s – through the same
//!   machine as the mouse (the real pointer is ignored meanwhile). Former keys (`details`) still work.

use std::cell::RefCell;

use eframe::egui;
use egui::Pos2;

use super::drag::{self, Drag, Effect, HitMap, Held, Input, Source, Target};
use super::model::{Side, Target as ZoneTarget};

#[derive(Default)]
struct Rt {
    drag: Drag,
    /// pass the machine was stepped in
    stepped: Option<u64>,
    /// the geometry of the last pass the step judged on (asked for while drawing: the copy's column)
    hit: HitMap,
    /// headers drawn this pass / the last one (the test hook finds its section there)
    heads: Vec<Held>,
    heads_prev: Vec<Held>,
    /// a click on a header waiting for the header to take it (this pass only)
    click: Option<(String, String)>,
    /// the test hook let its section go
    test_done: bool,
}

thread_local!(static RT: RefCell<Rt> = RefCell::new(Rt::default()));

fn with<R>(f: impl FnOnce(&mut Rt) -> R) -> R {
    RT.with(|r| f(&mut r.borrow_mut()))
}

/// Step the drag once in this pass: the pointer now, the geometry drawn last pass. Applies the commands, starts the
/// glides, paints the copy that follows the pointer.
pub fn frame(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    super::geometry::next_pass(pass);
    if with(|rt| rt.stepped.replace(pass) == Some(pass)) {
        return;
    }
    let hit = crate::section_dock::complete_hit(crate::panel_zones::take_hit());
    let (now, down, pos, esc, focused) = ctx.input(|i| (i.time, i.pointer.primary_down(), i.pointer.latest_pos(), i.key_pressed(egui::Key::Escape), i.focused));
    let mut input = Input { down, pos, esc, lost: !focused && with(|rt| rt.drag != Drag::Idle), now, force: false };
    if let Some((key, p, release)) = test_hook(ctx, now) {
        with(|rt| {
            if rt.drag == Drag::Idle {
                if let Some(h) = rt.heads_prev.iter().chain(rt.heads.iter()).find(|h| h.key == key).cloned() {
                    let at = h.head.min + egui::vec2(24.0, h.head.height() / 2.0);
                    rt.drag = drag::press(Drag::Idle, h, at, false);
                }
            }
        });
        input = Input { down: release.is_none_or(|t| now < t), pos: Some(p), esc: false, lost: false, now, force: true };
    }
    let (out, state) = with(|rt| {
        rt.heads_prev = std::mem::take(&mut rt.heads);
        rt.click = None;
        let was = std::mem::take(&mut rt.drag);
        let dragging = matches!(was, Drag::Dragging { .. });
        let (next, out) = drag::step(was, &input, &hit);
        if input.force && dragging && next == Drag::Idle {
            rt.test_done = true;
        }
        rt.drag = next.clone();
        rt.hit = hit;
        (out, next)
    });
    for line in &out.log {
        engine::log(line);
    }
    for c in out.commands {
        crate::sections::runtime::apply(c);
    }
    for e in out.effects {
        match e {
            Effect::Toggle { tray, key } => with(|rt| rt.click = Some((tray, key))),
            Effect::Settle { tray, key, from, title } => crate::section_dock::settle_start(&tray, &key, from, now, &title),
        }
        ctx.request_repaint();
    }
    if let Drag::Dragging { held, at, since, target, lifted, .. } = &state {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        ctx.request_repaint();
        if let Some(p) = input.pos {
            with(|rt| paint(ctx, &rt.hit, held, *at, *since, target, *lifted, p, now));
        }
    } else if state != Drag::Idle {
        ctx.request_repaint();
    }
}

/// The copy of the dragged header: following the pointer in the panels (lifted), the outline of a floating field out
/// on the photo; a field moved on the photo is drawn at its place instead (`field_at`).
#[allow(clippy::too_many_arguments)]
fn paint(ctx: &egui::Context, hit: &HitMap, held: &Held, at: Pos2, since: f64, target: &Target, lifted: Option<f64>, p: Pos2, now: f64) {
    let grab = at - held.head.min;
    match held.source {
        // a row of a list: its list marks it and the gap (`favorites`)
        Source::Row => {}
        Source::Field { .. } => {
            if let Some(t0) = lifted {
                let size = egui::vec2(hit.anchors.map_or(crate::lr::FLOAT_W, |a| a.w), crate::lr::SECTION_HEAD_H);
                crate::section_dock::paint_lifted(ctx, hit.ghost_rect(&held.tray, p, grab, size), &held.title, crate::section_dock::lift(now, t0));
            }
        }
        _ => {
            if matches!(target, Target::Photo(_)) || hit.over_photo(&held.tray, p) {
                let w = hit.anchors.map_or(crate::lr::FLOAT_W, |a| a.w);
                crate::section_dock::paint_field_outline(ctx, drag::field_origin(p, grab), w, &held.title);
            } else {
                crate::section_dock::paint_lifted(ctx, hit.ghost_rect(&held.tray, p, grab, held.head.size()), &held.title, crate::section_dock::lift(now, since));
            }
        }
    }
}

/// The button went down on the header of `held` at `at` (not on one of its buttons); `covered`: a sticky copy of a
/// header lies there (its click is the copy's).
pub fn press(held: Held, at: Pos2, covered: bool) {
    with(|rt| rt.drag = drag::press(std::mem::take(&mut rt.drag), held, at, covered));
}

/// A header drawn this pass (the test hook finds its section here).
pub fn head_seen(held: &Held) {
    with(|rt| {
        if !rt.heads.iter().any(|h| h.tray == held.tray && h.key == held.key) {
            rt.heads.push(held.clone());
        }
    });
}

/// Was the header of `key` of `tray` clicked (pressed and let go without dragging)? Taken once.
pub fn take_click(tray: &str, key: &str) -> bool {
    with(|rt| {
        let hit = rt.click.as_ref().is_some_and(|(t, k)| t == tray && k == key);
        if hit {
            rt.click = None;
        }
        hit
    })
}

/// Is anything of a drag going on (pressed, dragged, cancelled and not let go yet)?
pub fn running() -> bool {
    with(|rt| rt.drag != Drag::Idle)
}

/// Does Escape belong to a drag now (a section or a favourite being dragged)? Then the views leave it alone.
pub fn consumes_escape() -> bool {
    running()
}

fn dragging<R>(f: impl FnOnce(&Held, &Target, Option<f64>) -> R) -> Option<R> {
    with(|rt| match &rt.drag {
        Drag::Dragging { held, target, lifted, .. } => Some(f(held, target, *lifted)),
        _ => None,
    })
}

/// Is section `key` of `tray` being dragged (in its tray or a zone; drawn as its calm gap)?
pub fn is_dragging(tray: &str, key: &str) -> bool {
    dragging(|h, _, _| h.tray == tray && h.key == key && !matches!(h.source, Source::Field { .. })).unwrap_or(false)
}

/// The section of `tray` dragged out of its slot (its box closes while it is held).
pub fn box_closing(tray: &str) -> Option<String> {
    dragging(|h, _, _| (h.tray == tray && h.source == Source::Tray).then(|| h.key.clone())).flatten()
}

/// Where the gap opens in `tray`: before that section (`Some(None)`: at the end), none (`None`).
pub fn gap(tray: &str) -> Option<Option<String>> {
    dragging(|h, t, _| match t {
        Target::TrayBefore(b) | Target::Home(b) if h.tray == tray => Some(b.clone()),
        _ => None,
    })
    .flatten()
}

/// The item dragged where zones take it and the zone target under the pointer, if any.
pub fn zone_drag() -> Option<(String, Option<ZoneTarget>)> {
    let movable = with(|rt| rt.hit.view.is_some());
    dragging(|h, t, lifted| {
        if !movable || !super::registry::movable(&h.tray) || matches!(h.source, Source::Field { .. }) && lifted.is_none() {
            return None;
        }
        let zt = match t {
            Target::Zone { side, zone, index } => Some(ZoneTarget::Zone { side: *side, zone: *zone, index: *index }),
            Target::NewZone(s) => Some(ZoneTarget::NewZone(*s)),
            _ => None,
        };
        Some((h.item(), zt))
    })
    .flatten()
}

/// Do the drop fields "Neuer Bereich" open (a section of a movable tray dragged, a field lifted over a panel)?
pub fn zones_open() -> bool {
    zone_drag().is_some()
}

/// Is the drop field of `side` the target?
pub fn new_zone_target(side: Side) -> bool {
    zone_drag().is_some_and(|(_, t)| t == Some(ZoneTarget::NewZone(side)))
}

/// The place a floating field being moved on the photo is drawn at (it waits there while lifted over a panel).
pub fn field_at(tray: &str, key: &str) -> Option<Pos2> {
    with(|rt| match &rt.drag {
        Drag::Dragging { held, target, field, .. } if held.tray == tray && held.key == key && matches!(held.source, Source::Field { .. }) => match target {
            Target::FieldPlace { at, .. } => Some(*at),
            _ => field.map(|f| f.0),
        },
        _ => None,
    })
}

/// The row of list `list` being dragged and its target now (`Target::RowBefore`, or `Target::None` while the list was
/// not drawn).
pub fn row_drag(list: &str) -> Option<(String, Target)> {
    dragging(|h, t, _| (h.source == Source::Row && h.tray == list).then(|| (h.key.clone(), t.clone()))).flatten()
}

/// Test hook `GRAINEO_SECTION_DRAG`: the key held, where, and when it is let go – while it holds.
fn test_hook(ctx: &egui::Context, now: f64) -> Option<(String, Pos2, Option<f64>)> {
    let v = super::test_hooks::var("GRAINEO_SECTION_DRAG")?;
    if with(|rt| rt.test_done) {
        return None;
    }
    let mut parts = v.split('@');
    let (k, at) = (parts.next()?, parts.next()?);
    let from = parts.next().and_then(|t| t.trim().parse::<f64>().ok()).unwrap_or(0.0);
    let release = parts.next().and_then(|t| t.trim().parse::<f64>().ok());
    if now < from {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return None;
    }
    let (x, y) = at.split_once(',')?;
    let key = crate::sections::store::renamed(k.trim())[0].to_string();
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| eprintln!("section-drag test: holding section key \"{key}\" (given \"{k}\")"));
    Some((key, egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?), release))
}

/// Tests: the state of the drag.
#[cfg(test)]
pub fn state_for_test() -> Drag {
    with(|rt| rt.drag.clone())
}
