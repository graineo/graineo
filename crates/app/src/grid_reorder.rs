//! Own sequence of the photos of a collection (issue #10): ordering in the normal grid.
//!
//! In a collection (and the quick collection) the sort menu offers "Eigene Reihenfolge" (`SortOrder::Own`), the order of
//! `collection_image.position`. There the grid is the ordering table: photos are dragged to a new place (grey insertion
//! line at the nearest edge of a tile, a chip with the number of the place), ⌘←/⌘→ move the selection one place,
//! ⌘⇧←/⌘⇧→ to the start/end, and the context menu has the submenu "Ordnen". The write is one step in `library::
//! collection_sequence` (fractions between the neighbours), one ⌘Z step; several quick ones follow each other
//! (`grid_sequence_writes.rs`).
//!
//! Where the line stands is judged on what is shown: a filter hides photos that keep their place relative to the
//! shown ones, a reversed arrow mirrors the places, a collapsed series moves as a whole. Everything that maps "a place in
//! the shown list" to "in front of photo X of the whole collection" is a pure function here (tested below).
//! Inside an open series the same drag, keys and entries order the series, in every view (`library_series_order.rs`).
//! Locked: a viewed backup and the albums of Apple Photos (their order comes from there). Submodule of `library_ui`.

use std::collections::HashSet;

use library::collection_sequence::{Group, State as Sequence};

use super::grid_sequence::{place_is_noop, place_now, place_of_slot};
use super::*;
use crate::library_select::GridGeometry;
use crate::photo_menu_rows::Row as MenuRow;

/// A move of the selected photos by keys or menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    First,
    Earlier,
    Later,
    /// one row up / down at the same column
    RowUp,
    RowDown,
    Last,
}

impl Move {
    /// In the order of the submenu.
    pub const ALL: [Move; 6] = [Move::First, Move::Earlier, Move::Later, Move::RowUp, Move::RowDown, Move::Last];

    pub fn label(self) -> &'static str {
        match self {
            Move::First => crate::tr("An den Anfang"),
            Move::Earlier => crate::tr("Nach vorn"),
            Move::Later => crate::tr("Nach hinten"),
            Move::RowUp => crate::tr("Eine Zeile nach oben"),
            Move::RowDown => crate::tr("Eine Zeile nach unten"),
            Move::Last => crate::tr("Ans Ende"),
        }
    }

    fn sign(self) -> lr::Icon {
        match self {
            Move::First => lr::Icon::CollapseLeft,
            Move::Earlier => lr::Icon::CaretLeft,
            Move::Later => lr::Icon::CaretRight,
            Move::RowUp => lr::Icon::CaretUp,
            Move::RowDown => lr::Icon::CaretDown,
            Move::Last => lr::Icon::CollapseRight,
        }
    }

    /// Id in `shortcuts.rs`.
    pub fn key(self) -> &'static str {
        match self {
            Move::First => "order_first",
            Move::Earlier => "order_earlier",
            Move::Later => "order_later",
            Move::RowUp => "order_row_up",
            Move::RowDown => "order_row_down",
            Move::Last => "order_last",
        }
    }
}

/// A place between two tiles: in front of list position `before` (`total` = behind the last), drawn at column `col`
/// of grid row `row` (the end of a row and the start of the next one are the same `before`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub before: usize,
    pub row: usize,
    pub col: usize,
}

/// Distance from the edge of the grid (points) at which a drag scrolls it.
const EDGE: f32 = 48.0;
/// Scroll speed (points per second) at the very edge, and beyond it.
const EDGE_SPEED: f32 = 1100.0;

/// The place under a point of the content (x from the left edge of the grid, y from the top of the content): the
/// nearest tile edge of the row under the point; below the last row the end of the list.
pub fn slot_at(geo: &GridGeometry, p: egui::Pos2) -> Option<Slot> {
    let total = geo.rows.total();
    if geo.columns == 0 || geo.cell <= 0.0 || geo.rows.is_empty() || total == 0 {
        return None;
    }
    let last = geo.rows.row_of_pos(total - 1)?;
    if p.y > geo.rows.top(last) + geo.cell_h {
        return slot_before(geo, total);
    }
    let rows = geo.rows.len();
    let mut row = geo.rows.row_at(p.y.max(0.0)).min(rows - 1);
    // a divider or the separator: the next photo row, else the one before
    while geo.rows.photos(row).is_none() && row + 1 < rows {
        row += 1;
    }
    while geo.rows.photos(row).is_none() {
        row = row.checked_sub(1)?;
    }
    let (first, count) = geo.rows.photos(row)?;
    let col = ((p.x / geo.cell).round().max(0.0) as usize).min(count);
    Some(Slot { before: first + col, row, col })
}

/// The place in front of list position `before` (`total` = behind the last tile).
pub fn slot_before(geo: &GridGeometry, before: usize) -> Option<Slot> {
    let total = geo.rows.total();
    if total == 0 {
        return None;
    }
    if before >= total {
        let row = geo.rows.row_of_pos(total - 1)?;
        let (_, count) = geo.rows.photos(row)?;
        return Some(Slot { before: total, row, col: count });
    }
    let row = geo.rows.row_of_pos(before)?;
    let (first, _) = geo.rows.photos(row)?;
    Some(Slot { before, row, col: before - first })
}

/// The place in front of list position `before` as drawn at the right end of the row before it (`end`) or at the start
/// of its own row.
pub fn slot_before_at(geo: &GridGeometry, before: usize, end: bool) -> Option<Slot> {
    let slot = slot_before(geo, before)?;
    if !end || before == 0 || before >= geo.rows.total() {
        return Some(slot);
    }
    let row = geo.rows.row_of_pos(before - 1)?;
    let (_, count) = geo.rows.photos(row)?;
    Some(Slot { before, row, col: count })
}

/// Is the place the right end of a row (so at a group boundary the end of the group before it)?
pub fn slot_at_row_end(geo: &GridGeometry, slot: Slot) -> bool {
    slot.col > 0 && geo.rows.photos(slot.row).is_some_and(|(_, count)| slot.col == count)
}

/// Would dropping at `slot` leave the order as it is? The block (list positions, ascending) stands together and the
/// place is directly in front of it, inside it or directly behind it. (Without groups; with chapters see
/// [`place_is_noop`].)
pub fn is_noop(block: &[usize], slot: usize) -> bool {
    let (Some(&first), Some(&last)) = (block.first(), block.last()) else { return true };
    last - first + 1 == block.len() && first <= slot && slot <= last + 1
}

/// The spot a key or menu move takes: a list position like a drop's, and whether it is the right end of a row (the end of
/// the group before it, see [`place_of_slot`]); `None` when it cannot move. `display`: the tiles shown with their groups,
/// `vertical(pos, down)`: the position one row up or down (the grid's row table). One press moves one place of the shown
/// sequence, over a chapter boundary to the end of the chapter before / the start of the next one; the photos never
/// enter the group "Beiseite" by key.
pub fn key_target(display: &[(i64, Group)], block: &HashSet<i64>, mv: Move, vertical: &dyn Fn(usize, bool) -> usize) -> Option<(usize, bool)> {
    let positions: Vec<usize> = display.iter().enumerate().filter(|(_, (b, _))| block.contains(b)).map(|(k, _)| k).collect();
    let (first, last) = (*positions.first()?, *positions.last()?);
    let n = display.len();
    let main_end = display.iter().rposition(|d| d.1 != Group::Aside).map_or(n, |k| k + 1);
    let aside_block = positions.iter().any(|&k| display[k].1 == Group::Aside);
    let (slot, at_end) = match mv {
        Move::Earlier => {
            if first == 0 {
                return None;
            }
            if display[first - 1].1 != display[first].1 { (first, true) } else { (first - 1, false) }
        }
        Move::Later => {
            if last + 1 >= n {
                return None;
            }
            if display[last + 1].1 != display[last].1 { (last + 1, false) } else { (last + 2, true) }
        }
        Move::RowUp => {
            if first == 0 {
                return None;
            }
            (vertical(first, false), false)
        }
        Move::RowDown => {
            let t = vertical(last, true);
            if t <= last {
                return None;
            }
            (t + 1, true)
        }
        Move::First => (0, false),
        Move::Last => (main_end, true),
    };
    let (slot, at_end) = if !aside_block && slot >= main_end { (main_end, true) } else { (slot.min(n), at_end) };
    (!place_is_noop(display, block, slot, at_end)).then_some((slot, at_end))
}

/// Scroll speed (points per second) while a photo is dragged near the top or bottom edge of the grid: grows to the edge
/// (and beyond it), 0 inside.
pub fn edge_speed(pointer_y: f32, top: f32, bottom: f32) -> f32 {
    if pointer_y < top + EDGE {
        -((top + EDGE - pointer_y) / EDGE).min(1.6) * EDGE_SPEED / 1.6
    } else if pointer_y > bottom - EDGE {
        ((pointer_y - (bottom - EDGE)) / EDGE).min(1.6) * EDGE_SPEED / 1.6
    } else {
        0.0
    }
}

/// Esc while a photo is dragged: the drag ends, nothing is written. Called from the Esc chain (`main.rs`).
pub fn cancel_photo_drag(ctx: &egui::Context) -> bool {
    if !egui::DragAndDrop::has_payload_of_type::<PhotoDrag>(ctx) {
        return false;
    }
    egui::DragAndDrop::clear_payload(ctx);
    crate::escape_guard::trace("photo drag");
    true
}

/// State of the ordering in the grid.
#[derive(Default)]
pub(super) struct State {
    /// scroll offset the grid is asked to take this frame (a drag at the top or bottom edge)
    pub scroll: Option<f32>,
    /// the writes of the sequence on their way and waiting
    pub(super) line: super::grid_sequence_writes::Line,
    /// the photos taken up with ⌘X, in the order shown, and the collection they were taken up in (`grid_lift.rs`)
    pub(super) lifted: Vec<i64>,
    pub(super) lifted_in: Option<i64>,
    /// the sequence of the collection shown: chapters and photos set aside (`grid_sequence.rs`)
    pub(super) seq: Option<super::grid_sequence::Loaded>,
    /// a chapter title being edited in its heading (`grid_chapter_ui.rs`)
    pub(super) chapter_edit: Option<super::grid_chapter_ui::Edit>,
    /// the fach ORDNEN (`grid_order_tray.rs`)
    pub(super) panel: super::grid_order_tray::Panel,
    /// test aids (`grid_reorder_test.rs`)
    pub hook: super::grid_reorder_test::Hook,
}

impl LibraryView {
    /// May the shown photos be ordered here (own sequence shown, a plain collection or the quick collection, not an
    /// album of Apple Photos, no backup viewed)?
    pub(super) fn reorder_writable(&self) -> bool {
        self.sort_shown() == SortOrder::Own && self.reorder_possible()
    }

    /// Ordering is locked only by the sort order: the collection has an own sequence, but another order is shown.
    /// Then the entries of "Ordnen" and a drag in the grid say so (`grid_order_menu::sort_reason`).
    pub(super) fn reorder_blocked_by_sort(&self) -> bool {
        self.sort_shown() != SortOrder::Own && self.reorder_possible()
    }

    /// Has the source an own sequence that may be written (whatever order is shown)?
    fn reorder_possible(&self) -> bool {
        if Self::ordering_locked() || self.sem_from.is_some() {
            return false;
        }
        match self.source {
            Source::Collection(id) => self.collections.iter().any(|c| c.id == id && c.kind as i64 == library::manage::COLLECTION && !c.apple && !c.duplicates),
            Source::Quick => self.quick_id.is_some(),
            _ => false,
        }
    }

    /// Images of the tiles in the order shown.
    pub(super) fn shown_images(&self) -> Vec<i64> {
        self.visible.iter().filter_map(|&i| self.rows.get(i)).map(|z| z.image).collect()
    }

    /// These images in the order shown (the rest at the end, in the given order): what goes into a collection goes in
    /// as the grid shows it.
    pub(super) fn in_view_order(&self, ids: Vec<i64>) -> Vec<i64> {
        if ids.len() < 2 {
            return ids;
        }
        let wanted: HashSet<i64> = ids.iter().copied().collect();
        let mut out: Vec<i64> = self.visible.iter().filter_map(|&i| self.rows.get(i)).map(|z| z.image).filter(|b| wanted.contains(b)).collect();
        let placed: HashSet<i64> = out.iter().copied().collect();
        out.extend(ids.into_iter().filter(|b| !placed.contains(b)));
        out
    }

    /// The pictures a tile stands for: itself, the photos of a collapsed series, the other half of a RAW+JPEG pair.
    pub(super) fn tile_members(&self, image: i64) -> Vec<i64> {
        let mut v = vec![image];
        if self.series.marks.get(&image).is_some_and(|m| m.collapsed) {
            if let Some(k) = self.series.of(image) {
                v.extend(self.series.stacks[k].images.iter().copied());
            }
        }
        v.extend(self.pair_partner(image));
        v
    }

    /// The tiles a key or menu move acts on: the selection, else the active photo.
    pub(super) fn reorder_block(&self, shown: &[i64]) -> HashSet<i64> {
        let on: HashSet<i64> = shown.iter().copied().collect();
        let mut block: HashSet<i64> = self.selected_ids().into_iter().filter(|b| on.contains(b)).collect();
        if block.is_empty() {
            block.extend(self.active.filter(|a| on.contains(a)));
        }
        block
    }

    /// The submenu "Ordnen" of this photo's menu (`None`: not offered here).
    pub(super) fn reorder_menu(&self, image: i64) -> Option<OrderMenu> {
        if self.reorder_blocked_by_sort() && self.series_ordering(&self.menu_tiles(image)).is_none() {
            return Some(OrderMenu::SortBlocked);
        }
        self.reorder_menu_state(image).map(|state| OrderMenu::Open(state, self.chapter_targets(image)))
    }

    /// The chapters of the submenu "In Kapitel" for this photo's tiles, in the order shown. The chapter that holds all
    /// of them already is locked.
    pub(super) fn chapter_targets(&self, image: i64) -> Vec<ChapterTarget> {
        let Some(s) = self.sequence() else { return Vec::new() };
        let block = self.menu_tiles(image);
        let mut out: Vec<ChapterTarget> = s
            .state
            .chapters
            .iter()
            .enumerate()
            .map(|(k, c)| {
                let text = crate::grid_groups::GroupKey::Chapter { id: Some(c.id), number: k as u32 + 1, title: c.title.clone() }.text(false);
                ChapterTarget { id: c.id, text, on: !block.is_empty() && block.iter().any(|b| s.group(*b) != Group::Chapter(c.id)) }
            })
            .collect();
        if self.sort_reversed {
            out.reverse();
        }
        out
    }

    /// "In Kapitel": this photo's tiles go to the end of the chapter (as a drop on its row in the fach ORDNEN does);
    /// one ⌘Z step. The grid stays where it is: the next photos to file are here.
    pub(super) fn send_to_chapter(&mut self, image: i64, chapter: i64) {
        if !self.reorder_writable() {
            return;
        }
        let shown = self.shown_images();
        let block = self.menu_tiles(image);
        let tiles: Vec<i64> = shown.into_iter().filter(|b| block.contains(b)).collect();
        let Some(name) = self.chapter_targets(image).into_iter().find(|c| c.id == chapter && c.on).map(|c| c.text) else { return };
        let said = crate::trf!("{a} → {b}", a = crate::dialog::count(tiles.len(), crate::tr("Foto"), crate::tr("Fotos")), b = name);
        self.place_in_chapter(tiles, chapter, Some(said));
    }

    /// Which entries of the submenu "Ordnen" would change something for this photo's tiles (`None`: not offered here).
    pub(super) fn reorder_menu_state(&self, image: i64) -> Option<OrderState> {
        // (without a mark the photo stands in no open series: the usual case outside of a collection, every frame)
        let series = self.series.marks.contains_key(&image).then(|| self.menu_tiles(image)).and_then(|block| Some(self.series_moves(&self.series_ordering(&block)?, &block)));
        if !self.reorder_writable() {
            return series.map(|moves| OrderState { moves, ..OrderState::default() });
        }
        let shown = self.shown_images();
        let block = self.menu_tiles(image);
        let display = self.display_groups(&shown);
        let rows = self.grid_rows_now();
        let vertical = |p: usize, down: bool| rows.vertical(p, down);
        Some(OrderState {
            moves: series.unwrap_or_else(|| Move::ALL.map(|m| key_target(&display, &block, m, &vertical).is_some())),
            panel: true,
            lift: !block.is_empty(),
            drop: self.lift_can_drop(image),
            chapter: self.chapter_can_begin(image),
            aside: self.aside_choice(&block),
        })
    }

    /// ⌘←, ⌘→, ⌘⇧←, ⌘⇧→ in the grid: inside an open series they order the series, else the collection shown.
    pub(super) fn reorder_keys(&mut self, ctx: &egui::Context) {
        if let Some(m) = Move::ALL.into_iter().find(|m| crate::shortcuts::pressed(ctx, m.key())) {
            self.reorder_step(m);
        }
        self.lift_keys(ctx);
    }

    /// Move the selected photos (keys, menu).
    pub(super) fn reorder_step(&mut self, mv: Move) {
        let block = self.reorder_block(&self.shown_images());
        if !block.is_empty() && !self.series_step_move(&block, mv) {
            self.sequence_move(block, mv);
        }
    }

    /// The turn of a move by key or menu: its place in the list as it is now. Nothing when the view shows something else
    /// by now (the place is one of the shown list) or the photos cannot move that way.
    pub(super) fn start_sequence_move(&mut self, collection: i64, block: &HashSet<i64>, mv: Move, at: u64) {
        if self.own_order_collection() != Some(collection) || !self.reorder_writable() {
            return;
        }
        let shown = self.shown_images();
        let display = self.display_groups(&shown);
        let rows = self.grid_rows_now();
        let Some((slot, at_end)) = key_target(&display, block, mv, &|p, down| rows.vertical(p, down)) else { return };
        if let Some(work) = self.move_work(&shown, block, slot, at_end) {
            self.start_sequence_write(collection, crate::tr("Reihenfolge ändern").to_string(), at, None, work, |b, _| b.to_active = true);
        }
    }

    /// Write the move of `block` (tiles) to the spot in front of list position `slot` (`at_row_end`: the right end of
    /// a row, see [`place_of_slot`]); one ⌘Z step.
    pub(super) fn reorder_commit(&mut self, shown: &[i64], block: &HashSet<i64>, slot: usize, at_row_end: bool) {
        if let Some(work) = self.move_work(shown, block, slot, at_row_end) {
            self.sequence_write(crate::tr("Reihenfolge ändern"), work, |_, _| {});
        }
    }

    /// The write of a move, with everything named by ID: it may have to wait for others.
    fn move_work(&self, shown: &[i64], block: &HashSet<i64>, slot: usize, at_row_end: bool) -> Option<impl FnOnce(&Db, i64) -> Result<Option<(Sequence, ())>, String> + Send + 'static + use<>> {
        let place = place_of_slot(&self.display_groups(shown), block, slot, at_row_end, self.sort_reversed)?;
        let moved: Vec<i64> = shown.iter().copied().filter(|b| block.contains(b)).flat_map(|b| self.tile_members(b)).collect();
        let target = place.before.map(|t| self.tile_members(t));
        Some(move |db: &Db, collection: i64| {
            let state = library::collection_sequence::state(db, collection)?;
            let Some(place) = place_now(&state, place.group, target.as_deref(), &moved) else { return Ok(None) };
            Ok(library::collection_sequence::place_block(db, collection, &moved, &place)?.map(|old| (old, ())))
        })
    }

    /// The photos being dragged, while the grid takes them as a move (own sequence, writable; photos of an open series).
    pub(super) fn reorder_dragged(&self, ctx: &egui::Context) -> Option<std::sync::Arc<PhotoDrag>> {
        egui::DragAndDrop::payload::<PhotoDrag>(ctx).filter(|d| self.reorder_writable() || self.series_ordering(&d.images.iter().copied().collect()).is_some())
    }

    /// Once per frame, after the grid: the drag over the grid (line, chip, scrolling at the edges, drop).
    pub(super) fn reorder_frame(&mut self, ui: &egui::Ui, view: egui::Rect, geo: &GridGeometry) {
        let ctx = ui.ctx().clone();
        if !self.reorder_writable() || self.reorder.lifted_in != self.own_order_collection() {
            self.reorder.lifted.clear();
        }
        self.reorder_hook_frame(ui, geo);
        self.reorder_trace(ui, view, geo);
        let Some(drag) = self.reorder_dragged(&ctx) else {
            self.paint_sort_blocked_drag(ui, view);
            return;
        };
        let series = self.series_ordering(&drag.images.iter().copied().collect());
        if self.band.is_some() {
            return;
        }
        let shown = self.shown_images();
        let on: HashSet<i64> = shown.iter().copied().collect();
        let block: HashSet<i64> = drag.images.iter().copied().filter(|b| on.contains(b)).collect();
        if block.is_empty() {
            return;
        }
        let held = self.reorder.hook.held_slot();
        let pointer = ctx.pointer_latest_pos();
        let to_content = |p: egui::Pos2| egui::pos2(p.x - view.left(), p.y - view.top() + self.grid_y);
        let slot = match held {
            Some((n, end)) => slot_before_at(geo, n, end),
            // (on a stuck group heading there is no place: the photos under it are out of sight)
            None => pointer.filter(|p| view.contains(*p) && !crate::sticky::covers(&ctx, *p)).and_then(|p| slot_at(geo, to_content(p))),
        };
        // near the top and bottom edge the grid follows the drag (the trackpad scrolls as well)
        if let (None, Some(p)) = (held, pointer.filter(|p| view.x_range().contains(p.x))) {
            let speed = edge_speed(p.y, view.top(), view.bottom());
            if speed != 0.0 {
                let dt = ctx.input(|i| i.stable_dt).min(0.1);
                self.reorder.scroll = Some((self.grid_y + speed * dt).max(0.0));
                ctx.request_repaint();
            }
        }
        let Some(slot) = slot else { return };
        // over the open series the photos are from: its order (library_series_order.rs)
        let at = pointer.filter(|_| held.is_none()).map(to_content);
        if let Some((s, place)) = series.as_ref().and_then(|s| Some((s, self.series_place(s, geo, slot, at)?))) {
            let Some((slot, name)) = self.series_line(s, &block, geo, slot, place) else { return };
            self.paint_reorder_line(ui, view, geo, slot, Some(name));
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            if held.is_none() && ctx.input(|i| i.pointer.any_released()) {
                egui::DragAndDrop::clear_payload(&ctx);
                self.series_order_commit(s, &block, place);
            }
            return;
        }
        if !self.reorder_writable() {
            self.paint_sort_blocked_drag(ui, view);
            return;
        }
        let display = self.display_groups(&shown);
        let at_end = slot_at_row_end(geo, slot);
        // (while steps are on their way the list is behind: the place it shows the photos at is a place to drop them too)
        if self.sequence_settled() && place_is_noop(&display, &block, slot.before, at_end) {
            return;
        }
        let name = self.place_name(&display, &block, slot.before, at_end);
        self.paint_reorder_line(ui, view, geo, slot, name);
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if held.is_none() && ctx.input(|i| i.pointer.any_released()) {
            egui::DragAndDrop::clear_payload(&ctx);
            self.reorder_commit(&shown, &block, slot.before, at_end);
        }
    }

    /// The text of the chip at the end of a group: "ans Ende von {Kapitel}" (`None`: "ans Ende" / "vor {n}").
    fn place_name(&self, display: &[(i64, Group)], block: &HashSet<i64>, slot: usize, at_end: bool) -> Option<String> {
        let seq = self.sequence().filter(|s| s.state.has_groups())?;
        let place = place_of_slot(display, block, slot, at_end, false)?;
        // behind the last tile of the group that stays
        if display.iter().rposition(|(b, g)| *g == place.group && !block.contains(b)).is_some_and(|k| slot <= k) {
            return None;
        }
        let tile = display.iter().find(|(_, g)| *g == place.group).map(|x| x.0)?;
        Some(crate::trf!("ans Ende von {a}", a = seq.key(tile).text(false)))
    }

    /// The insertion line at `slot` with a chip naming the place.
    fn paint_reorder_line(&self, ui: &egui::Ui, view: egui::Rect, geo: &GridGeometry, slot: Slot, end_of: Option<String>) {
        let p = ui.painter_at(view);
        let x = view.left() + slot.col as f32 * geo.cell;
        let top = view.top() + geo.rows.top(slot.row) - self.grid_y;
        let (y0, y1) = (top + 2.0, top + geo.cell_h - 2.0);
        p.line_segment([egui::pos2(x, y0), egui::pos2(x, y1)], egui::Stroke::new(5.0, egui::Color32::from_black_alpha(150)));
        p.line_segment([egui::pos2(x, y0), egui::pos2(x, y1)], egui::Stroke::new(2.0, crate::lr::gray(0xc8)));
        let text = match end_of {
            Some(t) => t,
            None if slot.before >= geo.rows.total() => crate::tr("ans Ende").to_string(),
            None => crate::trf!("vor {n}", n = slot.before + 1),
        };
        paint_drag_chip(&p, view, egui::pos2(x, y0 + 4.0), text);
    }

    /// Photos are dragged over the grid of a collection that shows another order than its own sequence: no place to
    /// drop, the chip at the pointer says why (no line, nothing is written).
    fn paint_sort_blocked_drag(&self, ui: &egui::Ui, view: egui::Rect) {
        if !self.reorder_blocked_by_sort() || self.band.is_some() || !egui::DragAndDrop::has_payload_of_type::<PhotoDrag>(ui.ctx()) {
            return;
        }
        let at = match self.reorder.hook.held_slot() {
            Some(_) => Some(view.center_top() + egui::vec2(0.0, 60.0)),
            None => ui.ctx().pointer_latest_pos().filter(|p| view.contains(*p)).map(|p| p + egui::vec2(0.0, 18.0)),
        };
        if let Some(at) = at {
            paint_drag_chip(&ui.painter_at(view), view, at, crate::grid_order_menu::sort_reason().to_string());
        }
    }

    /// A tile of a photo being dragged is shown faded.
    pub(super) fn paint_reorder_source(&self, ui: &egui::Ui, rect: egui::Rect) {
        ui.painter().rect_filled(rect, 0.0, crate::lr::IMAGE_BG().gamma_multiply(0.7));
    }
}

/// The chip of a drag over the grid (the place it would go to, or why it cannot be dropped): centred under `top`,
/// kept inside `view`.
fn paint_drag_chip(p: &egui::Painter, view: egui::Rect, top: egui::Pos2, text: String) {
    let g = p.layout_no_wrap(text, egui::FontId::proportional(10.5), crate::lr::TEXT_STRONG());
    let size = g.size() + egui::vec2(10.0, 4.0);
    let mut chip = egui::Rect::from_min_size(egui::pos2(top.x - size.x / 2.0, top.y), size);
    let shift = (view.left() + 2.0 - chip.left()).max(0.0) - (chip.right() - (view.right() - 2.0)).max(0.0);
    chip = chip.translate(egui::vec2(shift, 0.0));
    p.rect_filled(chip, 2.0, crate::lr::gray(0x26));
    p.rect_stroke(chip, 2.0, egui::Stroke::new(1.0, crate::lr::gray(0x60)), egui::StrokeKind::Inside);
    p.galley(chip.min + egui::vec2(5.0, 2.0), g, crate::lr::TEXT_STRONG());
}

/// The submenu "Ordnen" of a photo menu: its entries, or all of them locked because the collection shows another
/// order than its own sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderMenu {
    Open(OrderState, Vec<ChapterTarget>),
    SortBlocked,
}

/// A row of the submenu "In Kapitel": the chapter, its text as in the fach ORDNEN, and whether the photos can go there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChapterTarget {
    pub id: i64,
    pub text: String,
    pub on: bool,
}

/// From this many chapters on the submenu "In Kapitel" scrolls.
const CHAPTER_MENU_ROWS: usize = 16;

/// What the submenu "Ordnen" offers now: per move of [`Move::ALL`] whether it changes anything, whether photos can be
/// taken up, whether the taken-up ones can be put down in front of this photo, whether a chapter can begin in front of it,
/// and whether the photos can be set aside (`Some(false)`) or put back (`Some(true)`). In an open series the moves
/// order the series.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrderState {
    pub moves: [bool; 6],
    pub lift: bool,
    pub drop: bool,
    pub chapter: bool,
    pub aside: Option<bool>,
    /// "Im Fach ordnen" is offered
    pub panel: bool,
}

/// The submenu "Ordnen" of the photo menu (the same entries as the menu bar's, `grid_order_menu.rs`).
pub fn order_submenu(ui: &mut egui::Ui, menu: OrderMenu) -> Option<Menu> {
    MenuRow::new(lr::Icon::ListNumbers, crate::tr("Ordnen"))
        .sub(ui, |ui| match menu {
            OrderMenu::Open(state, chapters) => order_entries(ui, state, &chapters),
            // greyed as a whole, the reason as the tooltip over all entries
            OrderMenu::SortBlocked => lr::locked(ui, Some(crate::grid_order_menu::sort_reason()), |ui| order_entries(ui, OrderState::default(), &[])),
        })
        .flatten()
}

/// The entries of the submenu "Ordnen".
/// `chapters`: the rows of "In Kapitel" (none: the entry is greyed).
pub(super) fn order_entries(ui: &mut egui::Ui, state: OrderState, chapters: &[ChapterTarget]) -> Option<Menu> {
    use lr::Icon;
    let mut chosen = None;
    // an open series only has places to move to, everything else belongs to a collection with its own sequence
    let or = |why: &'static str| if state.panel { why } else { crate::tr("Nur in einer Sammlung möglich") };
    let mut row = |ui: &mut egui::Ui, sign: Icon, text: &str, key: &str, on: bool, why: &str, m: Menu| {
        let row = MenuRow::new(sign, text).unless(on, why);
        if (if key.is_empty() { row } else { row.key(key) }).show(ui) {
            chosen = Some(m);
        }
    };
    for (m, on) in Move::ALL.into_iter().zip(state.moves) {
        row(ui, m.sign(), m.label(), m.key(), on, crate::tr("Steht schon dort"), Menu::Order(m));
    }
    ui.separator();
    row(ui, Icon::ArrowSquareOut, crate::tr("Aufnehmen"), "order_lift", state.lift, or(crate::tr("Steht nicht in der Sammlung")), Menu::OrderLift);
    row(ui, Icon::ArrowSquareIn, crate::tr("Hier ablegen"), "order_drop", state.drop, or(crate::tr("Erst andere Fotos aufnehmen")), Menu::OrderDrop);
    ui.separator();
    row(ui, Icon::Plus, crate::tr("Kapitel hier beginnen"), "", state.chapter, or(crate::tr("Hier beginnt schon ein Kapitel")), Menu::OrderChapter);
    let none = if chapters.is_empty() { crate::tr("Noch keine Kapitel") } else { crate::tr("Steht schon dort") };
    let into = MenuRow::new(Icon::CaretRight, crate::tr("In Kapitel")).unless(chapters.iter().any(|c| c.on), or(none)).sub(ui, |ui| chapter_entries(ui, chapters)).flatten();
    let back = state.aside == Some(true);
    let (sign, text) = if back { (Icon::ArrowArcLeft, crate::tr("Zurücklegen")) } else { (Icon::ArrowArcRight, crate::tr("Beiseitelegen")) };
    row(ui, sign, text, "", state.aside.is_some(), or(crate::tr("Steht nicht in der Sammlung")), Menu::OrderAside(!back));
    ui.separator();
    row(ui, Icon::ListNumbers, crate::tr("Im Fach ordnen"), "", state.panel, or(""), Menu::OrderPanel);
    into.map(Menu::OrderInto).or(chosen)
}

/// The rows of the submenu "In Kapitel" (many chapters scroll); the chapter clicked.
pub(super) fn chapter_entries(ui: &mut egui::Ui, chapters: &[ChapterTarget]) -> Option<i64> {
    let mut chosen = None;
    let mut rows = |ui: &mut egui::Ui| {
        for c in chapters {
            let text = crate::photo_menu_rows::cut(ui, &c.text);
            if MenuRow::new(lr::Icon::ListNumbers, &text).unless(c.on, crate::tr("Steht schon dort")).show(ui) {
                chosen = Some(c.id);
            }
        }
    };
    if chapters.len() > CHAPTER_MENU_ROWS {
        let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical().max_height(row * CHAPTER_MENU_ROWS as f32).show(ui, rows);
    } else {
        rows(ui);
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use library::collection_sequence::Place;

    fn geo(total: usize, columns: usize) -> GridGeometry {
        GridGeometry { columns, rows: std::rc::Rc::new(crate::grid_rows::RowTable::for_list(total, None, columns, 108.0, 108.0)), cell: 100.0, cell_h: 100.0 }
    }

    fn set(v: &[i64]) -> HashSet<i64> {
        v.iter().copied().collect()
    }

    #[test]
    fn slot_is_the_nearest_tile_edge_of_the_row() {
        let g = geo(10, 4);
        // left half of tile 1 → in front of it, right half → behind it
        assert_eq!(slot_at(&g, egui::pos2(60.0, 50.0)), Some(Slot { before: 1, row: 0, col: 1 }));
        assert_eq!(slot_at(&g, egui::pos2(140.0, 50.0)), Some(Slot { before: 1, row: 0, col: 1 }));
        assert_eq!(slot_at(&g, egui::pos2(160.0, 50.0)), Some(Slot { before: 2, row: 0, col: 2 }));
        assert_eq!(slot_at(&g, egui::pos2(2.0, 50.0)), Some(Slot { before: 0, row: 0, col: 0 }));
        // behind the last tile of a row: the end of that row (the same place as the start of the next)
        assert_eq!(slot_at(&g, egui::pos2(399.0, 50.0)), Some(Slot { before: 4, row: 0, col: 4 }));
        // second row, gap between the rows belongs to the row above
        assert_eq!(slot_at(&g, egui::pos2(110.0, 140.0)), Some(Slot { before: 5, row: 1, col: 1 }));
        assert_eq!(slot_at(&g, egui::pos2(110.0, 104.0)), Some(Slot { before: 1, row: 0, col: 1 }));
        // a short last row: right of its last tile = the end of the list
        assert_eq!(slot_at(&g, egui::pos2(390.0, 230.0)), Some(Slot { before: 10, row: 2, col: 2 }));
        // below the content: the end
        assert_eq!(slot_at(&g, egui::pos2(10.0, 900.0)), Some(Slot { before: 10, row: 2, col: 2 }));
        assert_eq!(slot_at(&geo(0, 4), egui::pos2(10.0, 10.0)), None);
    }

    #[test]
    fn slot_before_matches_the_pointer_places() {
        let g = geo(10, 4);
        assert_eq!(slot_before(&g, 6), Some(Slot { before: 6, row: 1, col: 2 }));
        assert_eq!(slot_before(&g, 4), Some(Slot { before: 4, row: 1, col: 0 }));
        assert_eq!(slot_before(&g, 10), Some(Slot { before: 10, row: 2, col: 2 }));
        assert_eq!(slot_before(&g, 99), Some(Slot { before: 10, row: 2, col: 2 }));
        assert_eq!(slot_before(&geo(8, 4), 8), Some(Slot { before: 8, row: 1, col: 4 }));
    }

    #[test]
    fn nothing_to_do_on_the_own_place() {
        assert!(is_noop(&[3], 3));
        assert!(is_noop(&[3], 4));
        assert!(!is_noop(&[3], 2));
        assert!(!is_noop(&[3], 5));
        assert!(is_noop(&[3, 4, 5], 4));
        assert!(!is_noop(&[3, 5], 4), "a scattered block is gathered");
        assert!(is_noop(&[], 2));
    }

    /// Tiles shown, all in the lead (no chapters).
    fn flat(n: i64) -> Vec<(i64, Group)> {
        (1..=n).map(|b| (b, Group::Lead)).collect()
    }

    /// The spot of a key move in a list of `n` tiles in rows of `cols` (`None`: nothing changes).
    fn ks(n: i64, block: &[i64], mv: Move, cols: usize) -> Option<usize> {
        let up = |p: usize, down: bool| if down { (p + cols).min(n as usize - 1) } else { p.saturating_sub(cols) };
        key_target(&flat(n), &set(block), mv, &up).map(|x| x.0)
    }

    #[test]
    fn key_moves_and_their_edges() {
        // one place forward: in front of the tile before it
        assert_eq!(ks(5, &[3], Move::Earlier, 4), Some(1));
        // one place back: behind the next tile = in front of the one after it
        assert_eq!(ks(5, &[3], Move::Later, 4), Some(4));
        // at the edges nothing happens
        assert_eq!(ks(5, &[1], Move::Earlier, 4), None);
        assert_eq!(ks(5, &[1], Move::First, 4), None);
        assert_eq!(ks(5, &[5], Move::Later, 4), None);
        assert_eq!(ks(5, &[5], Move::Last, 4), None);
        // the second to last one back = to the end
        assert_eq!(ks(5, &[4], Move::Later, 4), Some(5));
        // blocks, also scattered ones, gather
        assert_eq!(ks(5, &[2, 3], Move::First, 4), Some(0));
        assert_eq!(ks(5, &[2, 4], Move::Last, 4), Some(5));
        assert_eq!(ks(5, &[2, 4], Move::First, 4), Some(0));
        assert_eq!(ks(5, &[], Move::First, 4), None);
    }

    #[test]
    fn row_moves_keep_the_column() {
        // 4 columns: tile 7 one row up lands in front of position 2 (the tile above it), a row down behind position 10
        assert_eq!(ks(10, &[7], Move::RowUp, 4), Some(2));
        assert_eq!(ks(10, &[3], Move::RowDown, 4), Some(7));
        // the first row has no row above: to the start; the last row has none below: nothing
        assert_eq!(ks(10, &[3], Move::RowUp, 4), Some(0));
        assert_eq!(ks(10, &[1], Move::RowUp, 4), None);
        assert_eq!(ks(10, &[10], Move::RowDown, 4), None);
        // near the end the block goes behind the last tile
        assert_eq!(ks(10, &[8], Move::RowDown, 4), Some(10));
    }

    #[test]
    fn keys_cross_chapter_boundaries_one_place_at_a_time_and_never_enter_aside() {
        // 1 2 | 3 4 | 5 (lead, A, B) and 6 aside
        let a = Group::Chapter(1);
        let b = Group::Chapter(2);
        let d = vec![(1, Group::Lead), (2, Group::Lead), (3, a), (4, a), (5, b), (6, Group::Aside)];
        let up = |p: usize, down: bool| if down { (p + 2).min(5) } else { p.saturating_sub(2) };
        let t = |block: &[i64], mv| key_target(&d, &set(block), mv, &up);
        // the first of a chapter one place earlier: the end of the chapter before it
        assert_eq!(t(&[3], Move::Earlier), Some((2, true)));
        assert_eq!(place_of_slot(&d, &set(&[3]), 2, true, false), Some(Place { group: Group::Lead, before: None }));
        // the last of a chapter one place later: the start of the next one
        assert_eq!(t(&[4], Move::Later), Some((4, false)));
        assert_eq!(place_of_slot(&d, &set(&[4]), 4, false, false), Some(Place { group: b, before: Some(5) }));
        // inside a chapter: the normal step
        assert_eq!(t(&[4], Move::Earlier), Some((2, false)));
        // the last main photo does not step into "Beiseite"; "Ans Ende" ends the last main group
        assert_eq!(t(&[5], Move::Later), None);
        assert_eq!(t(&[3], Move::Last), Some((5, true)));
        assert_eq!(place_of_slot(&d, &set(&[3]), 5, true, false), Some(Place { group: b, before: None }));
        // the aside photo can go back with "Ans Ende"
        assert_eq!(t(&[6], Move::Last), Some((5, true)));
    }

    #[test]
    fn hidden_photos_keep_their_place_relative_to_the_shown() {
        // the collection holds 1..=6, a filter shows 2, 4, 6: dropping 6 in front of 4 goes in front of 4
        let d = vec![(2, Group::Lead), (4, Group::Lead), (6, Group::Lead)];
        assert_eq!(place_of_slot(&d, &set(&[6]), 1, false, false), Some(Place { group: Group::Lead, before: Some(4) }));
        // behind the last shown one: the end of the collection
        assert_eq!(place_of_slot(&d, &set(&[2]), 3, true, false), Some(Place { group: Group::Lead, before: None }));
    }

    #[test]
    fn edge_scrolling_grows_to_the_edge() {
        assert_eq!(edge_speed(300.0, 100.0, 700.0), 0.0);
        assert!(edge_speed(120.0, 100.0, 700.0) < 0.0);
        assert!(edge_speed(690.0, 100.0, 700.0) > 0.0);
        assert!(edge_speed(699.0, 100.0, 700.0) > edge_speed(660.0, 100.0, 700.0));
        assert!(edge_speed(60.0, 100.0, 700.0) <= -EDGE_SPEED + 1.0, "capped");
    }

    /// The shown order of a collection: its own sequence by default, "Aufnahme" a real order by time, a remembered
    /// "Aufnahme" of older versions (which meant the own sequence in collections) shows the own sequence.
    #[test]
    fn collection_shows_its_own_sequence_and_time_is_a_real_order() {
        assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
        let _app_lock = crate::ui_test::app_lock();
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        let dir = sysdirs::temp_dir().join(format!("graineo-reorder-sort-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO file(id, folder, name, format) VALUES(1, 1, 'a.jpg', 'JPG'), (2, 1, 'b.jpg', 'JPG'), (3, 1, 'c.jpg', 'JPG');
                 INSERT INTO image(id, file, stars) VALUES(1, 1, 0), (2, 2, 0), (3, 3, 0);
                 INSERT INTO collection(id, name, kind) VALUES(30, 'Eigene', 0);
                 INSERT INTO collection_image(collection, image, position) VALUES(30, 1, 3), (30, 2, 1), (30, 3, 2);",
            )
            .unwrap();
        b.db = Some(db);
        b.loader.first_done = true;
        b.source = Source::Collection(30);
        b.source_ids = Some([1, 2, 3].into_iter().collect());
        let rows: Vec<Row> = (1..=3).map(|k| Row { image: k, file: k, folder: 1, name: ["a", "b", "c"][k as usize - 1].into(), format: "JPG".into(), capture: Some(format!("2026-01-0{k}T10:00:00")), ..Row::default() }).collect();
        b.rows = Arc::new(rows);
        b.index = b.rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
        let names = |b: &mut LibraryView| {
            b.refilter = true;
            b.apply_filter();
            b.visible.iter().map(|&i| b.rows[i].name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(b.sort_shown(), SortOrder::Own, "the default of a collection");
        assert_eq!(names(&mut b), ["b", "c", "a"], "by position");
        b.choose_sort(SortOrder::CaptureTime);
        assert_eq!(b.sort_shown(), SortOrder::CaptureTime);
        assert_eq!(names(&mut b), ["c", "b", "a"], "newest first by capture time");
        b.choose_sort(SortOrder::Own);
        assert_eq!(names(&mut b), ["b", "c", "a"]);
        b.sort_reversed = true;
        assert_eq!(names(&mut b), ["a", "c", "b"], "the arrow reverses the sequence");
        b.sort_reversed = false;
        // a remembered "Aufnahme" of an older version, never chosen in a collection: the own sequence
        b.sort_order = SortOrder::CaptureTime;
        b.time_chosen_in_collection = false;
        assert_eq!(b.sort_shown(), SortOrder::Own);
        assert_eq!(b.sort_offered()[0], SortOrder::Own);
        // outside of collections: no own sequence offered or shown
        b.source = Source::All;
        assert_eq!(b.sort_shown(), SortOrder::CaptureTime);
        assert!(!b.sort_offered().contains(&SortOrder::Own));
        b.sort_order = SortOrder::Own;
        assert_eq!(b.sort_shown(), SortOrder::CaptureTime, "a stored own sequence is the capture time elsewhere");
        assert_eq!(SortOrder::from_key("own"), Some(SortOrder::Own));
        assert!(!b.reorder_writable());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
