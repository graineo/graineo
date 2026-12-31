//! The user's own order of the photos in a series or stack: ordering inside an open series of the grid, in every view.
//!
//! Photos of an open series dragged to another place of the same series (grey insertion line as in a collection,
//! `grid_reorder.rs`) or moved by ⌘←/⌘→ (⇧: start/end) and the submenu "Ordnen" order the series: it becomes the user's,
//! the grid's sort order and its direction have no say in it, "Reihenfolge zurücksetzen" gives it up. The first photo
//! of an ordered series is its cover, always: what is dropped in front becomes the cover in the same step, and a cover
//! moved away leaves its role to the photo that is first then. The first ordering of a series puts its cover in front.
//!
//! In a collection in "Eigene Reihenfolge" the same drag could mean the collection. It means the series exactly when
//! some, not all, photos of one open series are dragged and the pointer is on a tile of that series; there the order of
//! the collection would not show anyway (an open series stands together at the place of its first photo).
//!
//! The unit is the picture: both halves of a RAW+JPEG pair and the virtual copies of a photo go together. The order is
//! shown at once and written in the line of the ordering steps (`grid_sequence_writes.rs`), so ⌘Z waits for its turn.
//! Submodule of `library_ui`.

use std::collections::HashSet;

use library::series as ser;

use super::grid_reorder::{Move, Slot};
use super::*;
use crate::library_select::GridGeometry;
use library_manage::Undo;

/// An open series in the grid: the tiles stand together, list positions `first ..= last`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct OpenSeries {
    /// index into `SeriesView::stacks`
    stack: usize,
    pub first: usize,
    pub last: usize,
    /// the picture (its member of the stack) each tile stands for
    tiles: Vec<i64>,
}

impl OpenSeries {
    /// The pictures shown, each once.
    fn pictures(&self) -> Vec<i64> {
        let mut v = self.tiles.clone();
        v.dedup();
        v
    }

    /// The place among the pictures of a list position (`first ..= last + 1`): inside a picture of several tiles
    /// (opened pair, copies) the place behind it.
    fn place_of(&self, position: usize) -> usize {
        let k = position.saturating_sub(self.first).min(self.tiles.len());
        let mut v = self.tiles[..k].to_vec();
        v.dedup();
        v.len()
    }

    /// The list position of a place.
    fn position_of(&self, place: usize) -> usize {
        let mut seen = 0;
        for (k, t) in self.tiles.iter().enumerate() {
            if k == 0 || self.tiles[k - 1] != *t {
                if seen == place {
                    return self.first + k;
                }
                seen += 1;
            }
        }
        self.last + 1
    }
}

/// The order after `block` moved in front of place `place` of the shown pictures. `full`: all pictures of the series as
/// they stand now, `cover`: the one on top, `shown`: those the view shows (hidden ones keep their place relative to
/// them). Returns the new order and the cover, which is its first picture; `None`: the block stands there already.
fn moved(full: &[i64], cover: i64, shown: &[i64], block: &HashSet<i64>, place: usize) -> Option<(Vec<i64>, i64)> {
    let at: Vec<usize> = (0..shown.len()).filter(|&k| block.contains(&shown[k])).collect();
    if super::grid_reorder::is_noop(&at, place) {
        return None;
    }
    let before = shown.iter().skip(place).copied().find(|p| !block.contains(p));
    let mut order: Vec<i64> = full.iter().copied().filter(|p| !block.contains(p)).collect();
    let k = before.and_then(|b| order.iter().position(|p| *p == b)).unwrap_or(order.len());
    order.splice(k..k, at.iter().map(|&k| shown[k]));
    let first = *order.first()?;
    // dropped in front, or the cover left the front: the first one is the cover now
    if block.contains(&first) || full.first() == Some(&cover) {
        return Some((order, first));
    }
    // the first ordering of a series whose cover stood somewhere in the file order: it goes to the front
    order.retain(|p| *p != cover);
    order.insert(0, cover);
    Some((order, cover))
}

/// The place a move by key or menu takes (`None`: it cannot move that way). `row`: the place one row up / down.
fn key_place(shown: &[i64], block: &HashSet<i64>, mv: Move, row: impl Fn(bool) -> Option<usize>) -> Option<usize> {
    let first = shown.iter().position(|p| block.contains(p))?;
    let last = shown.iter().rposition(|p| block.contains(p))?;
    match mv {
        Move::First => Some(0),
        Move::Last => Some(shown.len()),
        Move::Earlier => first.checked_sub(1),
        Move::Later => (last + 1 < shown.len()).then_some(last + 2),
        Move::RowUp => (first > 0).then(|| row(false)).flatten(),
        Move::RowDown => (last + 1 < shown.len()).then(|| row(true)).flatten(),
    }
}

impl LibraryView {
    /// The member of stack `k` the photo `image` stands for: a camera JPEG its RAW, a virtual copy its original.
    fn series_picture(&self, k: usize, image: i64) -> i64 {
        let members = &self.series.stacks[k].images;
        let Some(z) = self.index.get(&image).map(|&i| &self.rows[i]) else { return image };
        let original = if z.copy.is_some() {
            members.iter().copied().find(|b| self.index.get(b).is_some_and(|&i| self.rows[i].file == z.file)).unwrap_or(image)
        } else {
            image
        };
        self.index.get(&original).and_then(|&i| self.rows[i].jpeg_for).filter(|raw| members.contains(raw)).unwrap_or(original)
    }

    /// The pictures of stack `k` in the order it is shown, each with its members (the RAW of a pair first).
    fn series_pictures(&self, k: usize) -> Vec<(i64, Vec<i64>)> {
        let mut out: Vec<(i64, Vec<i64>)> = Vec::new();
        for image in self.series_members(k) {
            let picture = self.series_picture(k, image);
            match out.iter_mut().find(|p| p.0 == picture) {
                Some(p) if image == picture => p.1.insert(0, image),
                Some(p) => p.1.push(image),
                None => out.push((picture, vec![image])),
            }
        }
        out
    }

    /// The members of stack `k` in the order it is shown: the user's own, cover first, else the file order.
    pub(super) fn series_members(&self, k: usize) -> Vec<i64> {
        let s = &self.series.stacks[k];
        let known = s.images.iter().filter_map(|b| self.index.get(b).map(|&i| (*b, &self.rows[i])));
        if !s.ordered {
            return ser::file_order(known.map(|(b, z)| (z.status as i64 == library::merge::STATUS_VIRTUAL, z.name.clone(), b)).collect());
        }
        let mut v: Vec<i64> = known.map(|x| x.0).collect();
        // (the library keeps the cover's picture in front; a version before 1.13 may have chosen another cover)
        let top = self.series_picture(k, s.top());
        if v.first().is_some_and(|&b| self.series_picture(k, b) != top) {
            v.sort_by_key(|&b| self.series_picture(k, b) != top);
        }
        v
    }

    /// The open series all of these tiles belong to, when they can be ordered in it: not all of its pictures (then the
    /// series as a whole is meant), no backup viewed.
    pub(super) fn series_ordering(&self, block: &HashSet<i64>) -> Option<OpenSeries> {
        let &one = block.iter().next()?;
        let m = self.series.marks.get(&one).filter(|m| !m.collapsed)?;
        if Self::ordering_locked() || !block.iter().all(|b| self.series.marks.get(b).is_some_and(|n| n.stack == m.stack && !n.collapsed)) {
            return None;
        }
        let image = |p: usize| self.visible.get(p).and_then(|&i| self.rows.get(i)).map(|z| z.image);
        let mark = |p: usize| image(p).and_then(|b| self.series.marks.get(&b)).filter(|n| n.stack == m.stack);
        let at = self.position_of(one)?;
        let (mut first, mut last) = (at, at);
        while !mark(first)?.first {
            first = first.checked_sub(1)?;
        }
        while !mark(last)?.last {
            last += 1;
        }
        let shown: Vec<i64> = (first..=last).filter_map(image).collect();
        if !block.iter().all(|b| shown.contains(b)) {
            return None;
        }
        let s = OpenSeries { stack: m.stack, first, last, tiles: shown.iter().map(|&b| self.series_picture(m.stack, b)).collect() };
        let chosen = self.series_block(&s, block);
        (s.tiles.iter().any(|t| !chosen.contains(t))).then_some(s)
    }

    /// The pictures of these tiles.
    fn series_block(&self, s: &OpenSeries, tiles: &HashSet<i64>) -> HashSet<i64> {
        tiles.iter().map(|&b| self.series_picture(s.stack, b)).collect()
    }

    /// The order of `s` after its tiles `block` moved in front of place `place`: all members, and the cover.
    fn series_moved(&self, s: &OpenSeries, block: &HashSet<i64>, place: usize) -> Option<(Vec<i64>, i64)> {
        let pictures = self.series_pictures(s.stack);
        let full: Vec<i64> = pictures.iter().map(|p| p.0).collect();
        let top = self.series.stacks[s.stack].top();
        let (order, cover) = moved(&full, self.series_picture(s.stack, top), &s.pictures(), &self.series_block(s, block), place)?;
        let members = order.iter().filter_map(|p| pictures.iter().find(|q| q.0 == *p)).flat_map(|p| p.1.iter().copied()).collect();
        // the cover's picture stays on top: so does its half of the pair
        Some((members, if self.series_picture(s.stack, top) == cover { top } else { cover }))
    }

    fn series_key_place(&self, s: &OpenSeries, block: &HashSet<i64>, mv: Move) -> Option<usize> {
        let chosen = self.series_block(s, block);
        let at = |last: bool| {
            let mut v = (0..s.tiles.len()).filter(|&k| chosen.contains(&s.tiles[k]));
            if last { v.next_back() } else { v.next() }.map(|k| s.first + k)
        };
        let row = |down: bool| {
            let from = at(down)?;
            let to = self.grid_rows_now().vertical(from, down).clamp(s.first, s.last);
            // no row there: nothing to do
            (to != from).then(|| s.place_of(if down { to + 1 } else { to }))
        };
        key_place(&s.pictures(), &chosen, mv, row)
    }

    /// Which moves by key or menu change something for these tiles of an open series.
    pub(super) fn series_moves(&self, s: &OpenSeries, block: &HashSet<i64>) -> [bool; 6] {
        Move::ALL.map(|m| self.series_key_place(s, block, m).is_some_and(|p| self.series_moved(s, block, p).is_some()))
    }

    /// A move by key or menu inside an open series; `false`: these tiles are not ordered there.
    pub(super) fn series_step_move(&mut self, block: &HashSet<i64>, mv: Move) -> bool {
        // (a list still to be sorted: the marks are those of the list before)
        if self.refilter {
            self.apply_filter();
        }
        let Some(s) = self.series_ordering(block) else { return false };
        if let Some(place) = self.series_key_place(&s, block, mv) {
            self.series_order_commit(&s, block, place);
        }
        true
    }

    /// The place of `s` a drag at `slot` means: the pointer (`at`, in the content) is on one of its tiles, or a test
    /// holds the drag there (`None`).
    pub(super) fn series_place(&self, s: &OpenSeries, geo: &GridGeometry, slot: Slot, at: Option<egui::Pos2>) -> Option<usize> {
        if let Some(at) = at {
            let (first, count) = geo.rows.photos(slot.row)?;
            // the space behind the last tile of a row belongs to that tile, the one below the last row to the last one
            let below = at.y > geo.rows.top(slot.row) + geo.cell_h && slot.before >= geo.rows.total();
            let col = if below { count - 1 } else { ((at.x / geo.cell).max(0.0) as usize).min(count - 1) };
            if !(s.first..=s.last).contains(&(first + col)) {
                return None;
            }
        }
        (s.first..=s.last + 1).contains(&slot.before).then(|| s.place_of(slot.before))
    }

    /// Where the insertion line of a place stands and what its chip says; `None`: nothing would change there.
    pub(super) fn series_line(&self, s: &OpenSeries, block: &HashSet<i64>, geo: &GridGeometry, slot: Slot, place: usize) -> Option<(Slot, String)> {
        let (_, cover) = self.series_moved(s, block, place)?;
        let position = s.position_of(place);
        // (inside a picture of several tiles the line goes behind it)
        let slot = if position == slot.before { slot } else { super::grid_reorder::slot_before_at(geo, position, position > s.last)? };
        let n = s.pictures().len();
        let text = if place == 0 && self.series_block(s, block).contains(&self.series_picture(s.stack, cover)) {
            crate::tr("Titelfoto").to_string()
        } else if place >= n {
            crate::tr("ans Ende").to_string()
        } else {
            crate::trf!("vor {n}", n = format!("{}/{n}", place + 1))
        };
        Some((slot, text))
    }

    /// Order the series: shown at once, written in the background, one ⌘Z step.
    pub(super) fn series_order_commit(&mut self, s: &OpenSeries, block: &HashSet<i64>, place: usize) {
        let Some((mut order, cover)) = self.series_moved(s, block, place) else { return };
        let stack = &mut self.series.stacks[s.stack];
        let id = stack.id;
        // members the list does not know follow behind (as the library stores them)
        order.extend(stack.images.iter().copied().filter(|b| !order.contains(b)).collect::<Vec<_>>());
        (stack.images, stack.ordered, stack.cover, stack.cover_by_user) = (order.clone(), true, Some(cover), true);
        let token = self.series.order_started(id, order.clone(), cover);
        self.refilter = true;
        self.to_active = true;
        self.series_order_write(crate::tr("Reihenfolge ändern"), Some(token), move |db| ser::set_order(db, id, &order, cover));
    }

    /// "Reihenfolge zurücksetzen": the file order again, one ⌘Z step.
    pub(super) fn series_order_reset(&mut self, k: usize) {
        let s = &mut self.series.stacks[k];
        let id = s.id;
        s.ordered = false;
        self.refilter = true;
        self.series_order_write(crate::tr("Reihenfolge zurücksetzen"), None, move |db| ser::reset_order(db, id));
    }

    /// A write of the order in the line of the ordering steps.
    fn series_order_write(&mut self, label: &str, token: Option<u64>, work: impl FnOnce(&Db) -> Result<ser::Change, String> + Send + 'static) {
        let (label, at) = (label.to_string(), crate::undo_order::tick());
        self.manage.series_redo.clear();
        self.ordering_step(move |b| {
            b.in_background(work, move |b, actions, r| {
                if let Some(t) = token {
                    b.series.write_done(t, r.is_ok());
                }
                match r {
                    Ok(change) => b.manage.put_back(Undo::SeriesOrder { label, change }, at),
                    Err(e) => {
                        engine::log(&format!("series order: {e}"));
                        actions.push(Action::Status(crate::tr("Reihenfolge nicht gespeichert").to_string()));
                    }
                }
                // (failed: the state of the library counts again)
                crate::series_job::changed();
                b.ordering_step_done();
            })
        });
    }

    /// ⌘Z of an ordering step (`redo`: ⇧⌘Z, does it again).
    pub(super) fn series_order_restore(&mut self, label: String, change: ser::Change, at: u64, redo: bool) {
        let kept = change.clone();
        let start = move |b: &mut LibraryView| {
            b.in_background(
                move |db| ser::restore_with_redo(db, &change),
                move |b, actions, r| {
                    let text = if redo { crate::trf!("Wiederholt: {a}", a = label) } else { crate::trf!("Rückgängig: {a}", a = label) };
                    match r {
                        Ok(back) if redo => b.manage.put_back(Undo::SeriesOrder { label, change: back }, crate::undo_order::tick()),
                        Ok(back) => b.manage.series_redo.push((crate::undo_order::tick(), label, back)),
                        Err(e) => {
                            engine::log(&format!("series order: {e}"));
                            // nothing was changed (one transaction): the step stays
                            if redo {
                                b.manage.series_redo.push((at, label, kept));
                            } else {
                                b.manage.put_back(Undo::SeriesOrder { label, change: kept }, at);
                            }
                            actions.push(Action::Status(crate::tr("Reihenfolge nicht gespeichert").to_string()));
                            b.ordering_step_done();
                            return;
                        }
                    }
                    actions.push(Action::Status(text));
                    crate::series_job::changed();
                    b.ordering_step_done();
                },
            )
        };
        // ⌘Z has waited for its turn already (`undo_waits`): what was asked for after it comes after it
        if redo {
            self.ordering_step(start);
        } else {
            self.start_ordering_step(start);
        }
    }

    /// When the ordering step ⇧⌘Z would do again was taken back.
    pub(crate) fn series_redo_stamp(&self) -> Option<u64> {
        self.manage.series_redo.last().map(|r| r.0)
    }

    /// ⇧⌘Z of an ordering step.
    pub(crate) fn series_redo(&mut self) {
        if let Some((at, label, change)) = self.manage.series_redo.pop() {
            self.series_order_restore(label, change, at, true);
        }
    }
}

#[cfg(test)]
#[path = "library_series_order_test.rs"]
mod tests;
