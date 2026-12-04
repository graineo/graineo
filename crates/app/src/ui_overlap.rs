//! Test hook `GRAINEO_UI_OVERLAP=1`: finds clickable widgets whose hit areas partly overlap (one neither contains
//! the other) in the same layer of the last frame, logs each pair once (stderr, prefix `ui-overlap:`) and outlines
//! both in red on top of the window, so screenshots (`GRAINEO_SCREENSHOT`) show where. A row that contains a cell
//! (section header with its reset icon) is fine; two neighbours sharing a strip (switch and reset icon, switch over
//! a value field) are what this catches. Strips up to 8 pt thin (panel edges, resize handles, scroll bars) are skipped.
//!
//! `GRAINEO_UI_OVERLAP=tight` checks the same and also spacing ("too tight", 1.7 polish): a text (label, value,
//! any widget that is not clickable) and a control in the same row closer than [`GAP_TEXT`], or two text buttons /
//! fields closer than [`GAP_CONTROLS`], are logged once (`ui-tight:`) and outlined in orange. Joined groups (cells of
//! a segmented control, touching with equal height) and square icon buttons among themselves (toolbars) are exempt.
//!
//! Painted areas count as well: a widget whose painted rect is larger than its hit area is checked with the painted
//! rect, and fills painted by hand (hover fill of a switch cell, the field behind a slider value, see [`fill`]) are
//! checked against every other clickable widget of their layer. A fill may lie inside a larger clickable row (row
//! highlight), but must not touch a foreign hit area otherwise, even when it covers it completely (a value field's
//! hover fill over a switch).
//!
//! Texts painted by hand (captions and point names in graphs, see [`text`]) are checked among themselves: two that
//! overlap in the same layer are logged (`ui-overlap: text`) and outlined like widgets.

use std::collections::HashMap;
use std::sync::Mutex;

pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::env::var("GRAINEO_UI_OVERLAP").is_ok_and(|v| v == "1" || v == "tight"))
}

/// `GRAINEO_UI_OVERLAP=tight`: also report elements of a row that sit too close.
pub fn tight_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::env::var("GRAINEO_UI_OVERLAP").is_ok_and(|v| v == "tight"))
}

/// Least gap between a text and a control of the same row (pt).
pub const GAP_TEXT: f32 = 8.0;
/// Least gap between two labels standing next to each other (pt).
pub const GAP_TEXTS: f32 = 1.0;
/// Least gap between two text buttons or fields of the same row (pt).
pub const GAP_CONTROLS: f32 = 6.0;

/// Gap between `a` and `b` when they stand side by side in one row (vertical overlap of at least half the lower one,
/// neither containing the other), `None` otherwise.
fn row_gap(a: egui::Rect, b: egui::Rect) -> Option<f32> {
    let v = a.y_range().intersection(b.y_range());
    let overlap = (v.max - v.min).max(0.0);
    if overlap < 0.5 * a.height().min(b.height()) {
        return None;
    }
    if a.expand(0.5).contains_rect(b) || b.expand(0.5).contains_rect(a) {
        return None;
    }
    let g = (b.min.x - a.max.x).max(a.min.x - b.max.x);
    (g >= -0.5).then_some(g.max(0.0))
}

/// Is the pair (`a` control?, rect) / (`b` control?, rect) too close? Returns the least gap that applies.
fn too_tight(a: (bool, egui::Rect), b: (bool, egui::Rect)) -> Option<f32> {
    let (ca, ra) = a;
    let (cb, rb) = b;
    // joined groups: cells that touch with the same height (segmented control with its chosen, unclickable cell,
    // a value with its caret, a name with the hit area of its switch cell)
    if let Some(g) = row_gap(ra, rb) {
        if g < 0.5 && (ra.height() - rb.height()).abs() < 0.5 && (ra.top() - rb.top()).abs() < 0.5 {
            return None;
        }
    }
    if !ca && !cb {
        // two texts: only glued ones (a label right after another without any space, "4.0Lizenz")
        if ra.height() > 40.0 || rb.height() > 40.0 || ra.width() < 12.0 || rb.width() < 12.0 {
            return None;
        }
        if ra.width() < 16.0 || rb.width() < 16.0 {
            return None; // a glyph beside its text (caret of a value, dot of a state)
        }
        let g = row_gap(ra, rb)?;
        return (g < 1.0 && (ra.center().y - rb.center().y).abs() < 3.0).then_some(GAP_TEXTS);
    }
    // rows only: no containers, no tall blocks
    if ra.height() > 40.0 || rb.height() > 40.0 || ra.width() > 700.0 || rb.width() > 700.0 {
        return None;
    }
    let g = row_gap(ra, rb)?;
    let square = |r: egui::Rect| r.width() < r.height() * 1.6;
    let icon = |r: egui::Rect| square(r) || r.width() <= 32.0;
    // two symbols (one of them disabled or a plain mark): a toolbar group, exempt like icon buttons
    if icon(ra) && icon(rb) {
        return None;
    }
    // tiles of a grid (presets, looks): equal size, a narrow joint is their layout
    if (ra.width() - rb.width()).abs() < 0.5 && (ra.height() - rb.height()).abs() < 0.5 && ra.height() >= 30.0 && g >= 2.0 {
        return None;
    }
    // next to a symbol 2 pt suffice: the symbol carries about 6 pt of empty padding itself
    if icon(ra) || icon(rb) {
        return (g < 2.0 - 0.25).then_some(2.0);
    }
    let need = if ca && cb {
        // joined groups (segmented cells): touching, same height
        if g < 0.5 && (ra.height() - rb.height()).abs() < 0.5 {
            return None;
        }
        // icon buttons keep their own padding (toolbars, a picker beside its list): exempt next to any control
        if square(ra) || square(rb) || ra.width() <= 32.0 || rb.width() <= 32.0 {
            return None;
        }
        GAP_CONTROLS
    } else {
        // an icon button carries about 6 pt of empty padding around its symbol: 2 pt more make the visible 8
        let control = if ca { ra } else { rb };
        if square(control) || control.width() <= 32.0 { 2.0 } else { GAP_TEXT }
    };
    (g < need - 0.25).then_some(need)
}

/// Overlap of `a` and `b` that counts: both ways partial and larger than a hairline.
fn partial(a: egui::Rect, b: egui::Rect) -> Option<egui::Rect> {
    let i = a.intersect(b);
    if !i.is_positive() || i.width() < 1.5 || i.height() < 1.5 {
        return None;
    }
    let contains = |o: egui::Rect, n: egui::Rect| o.expand(0.5).contains_rect(n);
    if contains(a, b) || contains(b, a) {
        return None;
    }
    Some(i)
}

/// Overlays that cover the content below on purpose in this frame: the sticky header of a scroll list (sticky.rs)
/// catches every click on its band, the rows scrolling underneath never react there. Widgets cut by such a band are
/// not reported against it.
static COVERS: Mutex<Vec<(egui::LayerId, egui::Id)>> = Mutex::new(Vec::new());

/// Register `owner` as a deliberate cover of what lies below it in `layer` (no-op unless the hook is on).
pub fn cover(layer: egui::LayerId, owner: egui::Id) {
    if enabled() {
        COVERS.lock().unwrap().push((layer, owner));
    }
}

/// Fills painted by hand in this frame: (layer, painted rect, id of the widget that paints it).
static FILLS: Mutex<Vec<(egui::LayerId, egui::Rect, egui::Id)>> = Mutex::new(Vec::new());

/// Register a fill (hover or field background) that `owner` paints at `rect` in `layer` (clipped to what is visible);
/// no-op unless the hook is on.
pub fn fill(layer: egui::LayerId, rect: egui::Rect, owner: egui::Id) {
    if enabled() {
        FILLS.lock().unwrap().push((layer, rect, owner));
    }
}

/// Texts painted by hand in this frame: (layer, rect of the laid out text).
static TEXTS: Mutex<Vec<(egui::LayerId, egui::Rect)>> = Mutex::new(Vec::new());

/// Register a text painted by hand at `rect` in `layer` (graph captions and labels; no-op unless the hook is on).
pub fn text(layer: egui::LayerId, rect: egui::Rect) {
    if enabled() {
        TEXTS.lock().unwrap().push((layer, rect));
    }
}

/// Do two painted texts collide (more than a hairline of shared area)?
fn texts_hit(a: egui::Rect, b: egui::Rect) -> bool {
    let i = a.intersect(b);
    i.is_positive() && i.width() >= 1.0 && i.height() >= 1.0
}

/// Does the fill `f` collide with the foreign hit area `b`? Inside a larger row is fine, any other touch is not.
fn fill_hits(f: egui::Rect, b: egui::Rect) -> bool {
    let i = f.intersect(b);
    if !i.is_positive() || i.width() < 1.5 || i.height() < 1.5 {
        return false;
    }
    !b.expand(0.5).contains_rect(f)
}

/// Painted area of a widget beyond its hit area: only a uniform growth (egui's hover expansion) counts; a hit area
/// cut on some sides is clipped by a scroll area or a sticky header, where the painted rect is hidden anyway.
fn painted(rect: egui::Rect, hit: egui::Rect) -> egui::Rect {
    let d = [hit.min.x - rect.min.x, hit.min.y - rect.min.y, rect.max.x - hit.max.x, rect.max.y - hit.max.y];
    let (lo, hi) = d.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    if lo > 0.0 && hi - lo < 0.5 {
        rect
    } else {
        hit
    }
}

/// Call once per frame (after the UI is built): checks the widgets of the previous pass.
pub fn step(ctx: &egui::Context) {
    if !enabled() {
        return;
    }
    static SEEN: Mutex<Option<HashMap<(i32, i32, i32, i32, i32, i32, i32, i32), u32>>> = Mutex::new(None);
    let fills = std::mem::take(&mut *FILLS.lock().unwrap());
    let covers = std::mem::take(&mut *COVERS.lock().unwrap());
    let texts = std::mem::take(&mut *TEXTS.lock().unwrap());
    let mut found_texts = Vec::new();
    for (i, (la, a)) in texts.iter().enumerate() {
        for (lb, b) in &texts[i + 1..] {
            if la == lb && texts_hit(*a, *b) {
                found_texts.push((*la, *a, *b));
            }
        }
    }
    let found: Vec<(egui::LayerId, egui::Rect, egui::Rect)> = ctx.viewport(|v| {
        let w = &v.prev_pass.widgets;
        let mut out = Vec::new();
        for layer in w.layer_ids() {
            // (id, hit area, painted area)
            let items: Vec<_> = w
                .get_layer(layer)
                .filter(|r| r.visible && r.enabled && (r.sense.senses_click() || r.sense.senses_drag()))
                .map(|r| (r.id, r.interact_rect, painted(r.rect, r.interact_rect)))
                .filter(|(_, r, _)| r.is_positive())
                // thin strips are panel edges, resize handles and scroll bars: they overlay rows on purpose
                .filter(|(_, r, _)| r.width().min(r.height()) > 8.0)
                .collect();
            let covering = |id: &egui::Id| covers.iter().any(|(l, c)| *l == layer && c == id);
            for (i, (ia, a, pa)) in items.iter().enumerate() {
                for (ib, b, pb) in &items[i + 1..] {
                    if covering(ia) || covering(ib) {
                        continue;
                    }
                    // hit areas, and a painted area that reaches beyond the widget's hit area
                    if partial(*a, *b).is_some() || partial(a.union(*pa), *b).is_some() || partial(*a, b.union(*pb)).is_some() {
                        out.push((layer, *a, *b));
                    }
                }
            }
            for (fl, f, owner) in &fills {
                if *fl != layer {
                    continue;
                }
                for (id, b, _) in &items {
                    // a sticky header covers the rows scrolling under it on purpose, their value fields' fills too
                    if covering(id) {
                        continue;
                    }
                    if id != owner && fill_hits(*f, *b) {
                        out.push((layer, *f, *b));
                    }
                }
            }
        }
        out.extend(found_texts);
        out
    });
    if tight_enabled() {
        tight_step(ctx);
    }
    if found.is_empty() {
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::new("ui-overlap")));
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_with(HashMap::new);
    for (layer, a, b) in found {
        let key = |r: egui::Rect| (r.min.x.round() as i32, r.min.y.round() as i32, r.max.x.round() as i32, r.max.y.round() as i32);
        let (ka, kb) = (key(a), key(b));
        // only pairs that stay for a while: the first frames of a view lay out with estimated widths
        let n = seen.entry((ka.0, ka.1, ka.2, ka.3, kb.0, kb.1, kb.2, kb.3)).or_insert(0);
        *n += 1;
        if *n == 10 {
            eprintln!("ui-overlap: {:?} {:?} x {:?}", layer.order, a, b);
        }
        for r in [a, b] {
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, egui::Color32::RED), egui::StrokeKind::Inside);
        }
    }
}

/// Tests: pairs of clickable widgets drawn this pass inside `within` whose hit areas (or painted areas) overlap
/// partly – the widget rule of [`step`] (without the fills, covers and texts its hook collects).
#[cfg(test)]
pub fn hit_pairs(ctx: &egui::Context, within: egui::Rect) -> Vec<(egui::Rect, egui::Rect)> {
    ctx.viewport(|v| {
        let w = &v.this_pass.widgets;
        let mut out = Vec::new();
        for layer in w.layer_ids() {
            let items: Vec<_> = w
                .get_layer(layer)
                .filter(|r| r.visible && r.enabled && (r.sense.senses_click() || r.sense.senses_drag()))
                .map(|r| (r.interact_rect, painted(r.rect, r.interact_rect)))
                .filter(|(r, _)| r.is_positive() && r.width().min(r.height()) > 8.0 && within.contains_rect(*r))
                .collect();
            for (i, (a, pa)) in items.iter().enumerate() {
                for (b, pb) in &items[i + 1..] {
                    if partial(*a, *b).is_some() || partial(a.union(*pa), *b).is_some() || partial(*a, b.union(*pb)).is_some() {
                        out.push((*a, *b));
                    }
                }
            }
        }
        out
    })
}

/// The "too tight" check of [`tight_enabled`] over the widgets of the previous pass.
fn tight_step(ctx: &egui::Context) {
    static SEEN: Mutex<Option<HashMap<(i32, i32, i32, i32, i32, i32, i32, i32), u32>>> = Mutex::new(None);
    let found: Vec<(egui::Rect, egui::Rect, f32, f32)> = ctx.viewport(|v| {
        let w = &v.prev_pass.widgets;
        let mut out = Vec::new();
        for layer in w.layer_ids() {
            let items: Vec<(bool, egui::Rect)> = w
                .get_layer(layer)
                // the whole rect (not the hit area clipped by a scroll area): a tile cut at the edge keeps its size
                .filter(|r| r.visible && r.interact_rect.is_positive() && r.interact_rect.width() >= 3.0 && r.interact_rect.height() >= 6.0)
                .map(|r| (r.enabled && (r.sense.senses_click() || r.sense.senses_drag()), r.rect))
                .collect();
            for (i, a) in items.iter().enumerate() {
                for b in &items[i + 1..] {
                    if let Some(need) = too_tight(*a, *b) {
                        let g = row_gap(a.1, b.1).unwrap_or(0.0);
                        out.push((a.1, b.1, g, need));
                    }
                }
            }
        }
        out
    });
    if found.is_empty() {
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::new("ui-tight")));
    let mut seen = SEEN.lock().unwrap();
    let seen = seen.get_or_insert_with(HashMap::new);
    for (a, b, g, need) in found {
        let key = |r: egui::Rect| (r.min.x.round() as i32, r.min.y.round() as i32, r.max.x.round() as i32, r.max.y.round() as i32);
        let (ka, kb) = (key(a), key(b));
        let n = seen.entry((ka.0, ka.1, ka.2, ka.3, kb.0, kb.1, kb.2, kb.3)).or_insert(0);
        *n += 1;
        if *n == 10 {
            eprintln!("ui-tight: gap {g:.1} < {need} {a:?} x {b:?}");
        }
        for r in [a, b] {
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, egui::Color32::from_rgb(0xff, 0x90, 0x00)), egui::StrokeKind::Inside);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x0: f32, y0: f32, x1: f32, y1: f32) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
    }

    #[test]
    fn tight_rows() {
        // text glued to a button: found; 8 pt apart: fine
        assert!(too_tight((false, r(0.0, 3.0, 100.0, 21.0)), (true, r(100.0, 0.0, 180.0, 24.0))).is_some());
        assert!(too_tight((false, r(0.0, 0.0, 100.0, 18.0)), (true, r(108.0, 0.0, 180.0, 24.0))).is_none());
        // segmented cells touching: fine; two text buttons 3 pt apart: found
        assert!(too_tight((true, r(0.0, 0.0, 60.0, 24.0)), (true, r(60.0, 0.0, 120.0, 24.0))).is_none());
        assert!(too_tight((true, r(0.0, 0.0, 60.0, 24.0)), (true, r(63.0, 0.0, 120.0, 24.0))).is_some());
        // icon buttons in a toolbar, and elements in different rows: fine
        assert!(too_tight((true, r(0.0, 0.0, 26.0, 24.0)), (true, r(29.0, 0.0, 55.0, 24.0))).is_none());
        assert!(too_tight((false, r(0.0, 0.0, 100.0, 18.0)), (true, r(100.0, 30.0, 180.0, 54.0))).is_none());
        // a label right at an icon button: found; 2 pt before it: fine (the icon's padding does the rest)
        assert!(too_tight((false, r(0.0, 3.0, 100.0, 21.0)), (true, r(101.0, 0.0, 127.0, 24.0))).is_some());
        assert!(too_tight((false, r(0.0, 0.0, 100.0, 18.0)), (true, r(102.0, 0.0, 128.0, 24.0))).is_none());
    }

    #[test]
    fn fill_over_switch_is_found() {
        // 1.5.6: value field 60 × 17 at the right end, switch hit area inside it
        let field = r(200.0, 10.0, 260.0, 27.0).expand(1.0);
        assert!(fill_hits(field, r(206.0, 9.0, 238.0, 29.0)));
        // switch completely covered by the fill
        assert!(fill_hits(field, r(210.0, 12.0, 230.0, 25.0)));
        // fill inside a row highlight is fine, neighbours that only share an edge too
        assert!(!fill_hits(field, r(0.0, 0.0, 300.0, 40.0)));
        assert!(!fill_hits(r(150.0, 10.0, 182.0, 27.0), r(182.0, 10.0, 260.0, 27.0)));
    }

    #[test]
    fn overlapping_painted_texts_are_found() {
        assert!(texts_hit(r(100.0, 140.0, 190.0, 150.0), r(150.0, 142.0, 230.0, 152.0)));
        // side by side, touching: fine
        assert!(!texts_hit(r(100.0, 140.0, 150.0, 150.0), r(150.0, 140.0, 230.0, 150.0)));
    }
}
