//! Sticky headers: in long, scrollable lists with section or category headers, the header that the
//! visible area belongs to stays at the top until the next header approaches from below and pushes it up
//! out of view (as in lists on the iPhone).
//!
//! Usage: wrap the content of the ScrollArea in [`scope`]. Headers register themselves while drawing with
//! [`register`] (`sections::Section`, `lr::category` and the package header of the Film & Look list do this on their own);
//! outside a `scope` this costs nothing. At the end of the area `scope` draws the sticky header as an
//! overlay into the visible area. The positions come from the same frame, so there is no
//! delay, and the list itself does not change (no layout jumps).
//!
//! The pure selection computation ([`pick`]) only knows the top edge and height of the headers and is tested.

use eframe::egui;
use egui::{Id, Pos2, Rect};
use std::cell::RefCell;

/// Header of a group in the content of the list: top edge and height in the same coordinate axis as the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub top: f32,
    pub height: f32,
}

/// Result of the selection: which header sticks and how far the next one pushes it up (≤ 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stuck {
    pub index: usize,
    pub shift: f32,
}

/// Which header sticks at the top edge `view_top` of the view? `heads` in drawing order (top to bottom).
/// No header sticks while the first one is still fully visible (no duplicate); otherwise the last header above the
/// view. If the next header moves up into its area, the sticky one is shifted up by the overlap.
pub fn pick(heads: &[Head], view_top: f32) -> Option<Stuck> {
    // half a pixel of tolerance: a header exactly at the edge counts as visible
    let index = heads.iter().rposition(|h| h.top < view_top - 0.5)?;
    let h = heads[index].height.max(0.0);
    let shift = match heads.get(index + 1) {
        Some(next) => (next.top - (view_top + h)).clamp(-h, 0.0),
        None => 0.0,
    };
    Some(Stuck { index, shift })
}

/// Ranks: where sections exist, these stick (the category there is only a thin line above);
/// if there are only categories (Film & Look), the categories stick.
pub const RANK_CATEGORY: u8 = 0;
pub const RANK_SECTION: u8 = 1;

type Paint = Box<dyn FnOnce(&egui::Painter, Rect, bool)>;

struct Entry {
    rank: u8,
    id: Id,
    left: f32,
    right: f32,
    head: Head,
    paint: Paint,
}

/// The headers collected by a [`scope`] (or none by [`without`]).
struct Collect {
    entries: Vec<Entry>,
}

thread_local!(static STACK: RefCell<Vec<Collect>> = const { RefCell::new(Vec::new()) });

/// A header registers. `bar` is the band of the header (full width), `id` identifies it for clicks.
/// `paint(painter, band, hover)` draws the header into the given band (without background). Headers inside a section's
/// body or a [`without`] do not stick (`sections::context::sticks`).
pub fn register(rank: u8, id: Id, bar: Rect, paint: impl FnOnce(&egui::Painter, Rect, bool) + 'static) {
    if !crate::sections::context::sticks() {
        return;
    }
    STACK.with(|s| {
        if let Some(c) = s.borrow_mut().last_mut() {
            c.entries.push(Entry { rank, id, left: bar.left(), right: bar.right(), head: Head { top: bar.top(), height: bar.height() }, paint: Box::new(paint) });
        }
    });
}

fn click_slot() -> Id {
    Id::new("sticky-head-click")
}

/// Did a click on the sticky header `id` trigger the real header? The real header treats it like
/// a click of its own (once, it is picked up in the process).
pub fn take_click(ui: &egui::Ui, id: Id) -> bool {
    ui.ctx().data_mut(|d| {
        if d.get_temp::<Id>(click_slot()) == Some(id) {
            d.remove::<Id>(click_slot());
            true
        } else {
            false
        }
    })
}

/// Wrap the content of a ScrollArea: collects the headers and draws the sticky one at the end.
pub fn scope<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    STACK.with(|s| s.borrow_mut().push(Collect { entries: Vec::new() }));
    let result = crate::sections::context::sticky(true, || add(ui));
    let collect = STACK.with(|s| s.borrow_mut().pop());
    if let Some(c) = collect {
        paint_stuck(ui, c.entries);
    }
    result
}

/// Draw `add` without sticky headers: headers registered inside neither stick here nor reach an enclosing [`scope`]
/// (a section drawn into a zone of a side panel, `panel_zones`, lies outside the tray's scroll area).
pub fn without<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    crate::sections::context::sticky(false, || add(ui))
}

fn paint_stuck(ui: &mut egui::Ui, mut entries: Vec<Entry>) {
    let Some(rank) = entries.iter().map(|e| e.rank).max() else { return };
    entries.retain(|e| e.rank == rank);
    // headers in the order they stand on screen (a tray places sections drawn later above those drawn earlier)
    entries.sort_by(|a, b| a.head.top.total_cmp(&b.head.top));
    let view = ui.clip_rect();
    let heads: Vec<Head> = entries.iter().map(|e| e.head).collect();
    let Some(stuck) = pick(&heads, view.top()) else { return };
    if stuck.shift <= -entries[stuck.index].head.height {
        return;
    }
    let Entry { id, left, right, head, paint, .. } = entries.swap_remove(stuck.index);
    let bar = Rect::from_min_max(Pos2::new(left, view.top() + stuck.shift), Pos2::new(right, view.top() + stuck.shift + head.height));
    // opaque ground: the header and a solid strip below it (no half row of the content shows through right under the
    // title), then the content fades in over 10 pt
    const SOLID: f32 = 4.0;
    const FADE: f32 = 10.0;
    let solid = Rect::from_min_max(bar.min, Pos2::new(bar.right(), bar.bottom() + SOLID));
    // Clicks are caught by the overlay (nothing underneath reacts); the real header carries them out
    let Some(resp) = plate(ui, id.with("sticky"), bar, SOLID, ui.visuals().panel_fill, egui::Sense::click()) else { return };
    let clip = bar.intersect(view);
    paint(&ui.painter().with_clip_rect(clip), bar, resp.hovered());
    let below = Rect::from_min_max(Pos2::new(clip.left(), solid.bottom()), Pos2::new(clip.right(), solid.bottom() + FADE)).intersect(view);
    crate::lr::scroll_fades(&ui.painter().with_clip_rect(below), Rect::from_min_size(Pos2::new(bar.left(), solid.bottom()), egui::vec2(bar.width(), FADE)), ui.visuals().panel_fill, true, false);
    if resp.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(click_slot(), id));
        ui.ctx().request_repaint();
    }
}

/// The ground of a stuck header in the band `bar`, clipped to the view: opaque `fill` (reaching `below` points past the
/// band), takes what `sense` says from the content underneath and is reported by [`covers`]. The header itself is drawn
/// on it by the caller. `None`: pushed out of the view, nothing drawn.
pub fn plate(ui: &egui::Ui, id: Id, bar: Rect, below: f32, fill: egui::Color32, sense: egui::Sense) -> Option<egui::Response> {
    let view = ui.clip_rect();
    let clip = bar.intersect(view);
    if !clip.is_positive() {
        return None;
    }
    let resp = ui.interact(clip, id, sense);
    crate::ui_overlap::cover(ui.layer_id(), resp.id);
    let solid = Rect::from_min_max(bar.min, Pos2::new(bar.right(), bar.bottom() + below));
    ui.painter().with_clip_rect(solid.intersect(view)).rect_filled(solid, 0.0, fill);
    let nr = ui.ctx().cumulative_frame_nr();
    ui.ctx().data_mut(|d| {
        let list = d.get_temp_mut_or_default::<Vec<(Rect, u64)>>(covered_slot());
        list.retain(|(_, at)| *at + 1 >= nr);
        list.push((clip, nr));
    });
    Some(resp)
}

fn covered_slot() -> Id {
    Id::new("sticky-head-rects")
}

/// Does a sticky header (drawn this frame or the last one) lie over `pos`? A header underneath must not take a click
/// there as its own: the sticky copy takes it and hands it on ([`take_click`]); both together toggled it twice.
pub fn covers(ctx: &egui::Context, pos: Pos2) -> bool {
    let nr = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<Vec<(Rect, u64)>>(covered_slot()).is_some_and(|l| l.iter().any(|(r, at)| *at + 1 >= nr && r.contains(pos))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heads(tops: &[f32]) -> Vec<Head> {
        tops.iter().map(|&top| Head { top, height: 28.0 }).collect()
    }

    #[test]
    fn nothing_sticks_while_the_first_head_is_fully_visible() {
        let h = heads(&[0.0, 300.0, 600.0]);
        assert_eq!(pick(&h, 0.0), None);
        // exactly at the edge still counts as visible
        assert_eq!(pick(&h, 0.3), None);
    }

    #[test]
    fn the_head_above_the_view_sticks() {
        let h = heads(&[0.0, 300.0, 600.0]);
        assert_eq!(pick(&h, 10.0), Some(Stuck { index: 0, shift: 0.0 }));
        assert_eq!(pick(&h, 299.0 - 28.0 - 1.0), Some(Stuck { index: 0, shift: 0.0 }));
        assert_eq!(pick(&h, 350.0), Some(Stuck { index: 1, shift: 0.0 }));
        assert_eq!(pick(&h, 5000.0), Some(Stuck { index: 2, shift: 0.0 }));
    }

    #[test]
    fn the_next_head_pushes_the_stuck_one_out() {
        let h = heads(&[0.0, 300.0]);
        // at top edge 282 the sticky one reaches to 310, the next starts at 300: 10 points of overlap
        assert_eq!(pick(&h, 282.0), Some(Stuck { index: 0, shift: -10.0 }));
        // the next header is exactly at the edge of the sticky one: no shift yet
        assert_eq!(pick(&h, 272.0), Some(Stuck { index: 0, shift: 0.0 }));
        // pushed out completely, never further than the height
        assert_eq!(pick(&h, 299.0), Some(Stuck { index: 0, shift: -27.0 }));
        // as soon as the next one reaches the top edge, it takes over
        assert_eq!(pick(&h, 301.0), Some(Stuck { index: 1, shift: 0.0 }));
    }

    #[test]
    fn push_is_continuous_at_the_hand_over() {
        // shortly before the handover the old header is almost completely out, after that the new one is at the top
        let h = heads(&[0.0, 300.0]);
        let before = pick(&h, 299.4).unwrap();
        assert_eq!(before.index, 0);
        assert!(before.shift > -28.0 && before.shift < -26.0);
        assert_eq!(pick(&h, 300.6).unwrap(), Stuck { index: 1, shift: 0.0 });
    }

    #[test]
    fn edge_cases() {
        // no headers
        assert_eq!(pick(&[], 100.0), None);
        // a single section
        let one = heads(&[0.0]);
        assert_eq!(pick(&one, 0.0), None);
        assert_eq!(pick(&one, 1000.0), Some(Stuck { index: 0, shift: 0.0 }));
        // empty sections: headers directly one behind the other
        let empty = heads(&[0.0, 28.0, 56.0, 84.0]);
        assert_eq!(pick(&empty, 30.0), Some(Stuck { index: 1, shift: -2.0 }));
        assert_eq!(pick(&empty, 40.0), Some(Stuck { index: 1, shift: -12.0 }));
        // collapsed sections (headers only, 28 high) and an open one in between
        let mixed = heads(&[0.0, 28.0, 56.0, 700.0]);
        assert_eq!(pick(&mixed, 400.0), Some(Stuck { index: 2, shift: 0.0 }));
        // section taller than the view: keeps sticking until the next header comes
        assert_eq!(pick(&mixed, 690.0), Some(Stuck { index: 2, shift: -18.0 }));
        // headers of different heights
        let uneven = [Head { top: 0.0, height: 18.0 }, Head { top: 100.0, height: 40.0 }];
        assert_eq!(pick(&uneven, 90.0), Some(Stuck { index: 0, shift: -8.0 }));
        assert_eq!(pick(&uneven, 150.0), Some(Stuck { index: 1, shift: 0.0 }));
    }
}
