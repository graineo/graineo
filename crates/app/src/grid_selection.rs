//! Selection models of the photo grids, one place for the rules (⌘, ⇧, arrows, ⌘A):
//!
//! - [`Selection`]: a set of ids with a main photo, for a view that is a list of ids (the print room's filmstrip).
//! - [`Cursor`]: focus and anchor over a grid whose selection is a mark on each cell (the import window's selection;
//!   its import checks are a second, separate mark), with the marks behind the [`Marks`] trait. Positions are positions in the *visible* order (`order`: ids in
//!   display order), ids are the cell indices. Pure and tested; the windows only feed it events.
//!
//! The ⇧ rules (anchor, moving end, shrinking back) are those of [`crate::library_select`].

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use eframe::egui::{pos2, vec2, Rect};

use crate::library_select::{next_head, span, start_state, BandMode};

/// Selection of the view, by image id. The set of photos to print is `selected`; `active` is the main photo (white
/// ring). With an empty selection `active` only remembers where the arrows go on from.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection<Id: Copy + Eq + Hash> {
    pub active: Option<Id>,
    pub selected: HashSet<Id>,
    /// ⇧+arrow: anchor and moving end
    pub ext: Option<(Id, Id)>,
}

impl<Id: Copy + Eq + Hash> Default for Selection<Id> {
    fn default() -> Self {
        Selection { active: None, selected: HashSet::new(), ext: None }
    }
}

impl<Id: Copy + Eq + Hash> Selection<Id> {
    pub fn single(id: Id) -> Self {
        Selection { active: Some(id), selected: HashSet::from([id]), ext: None }
    }

    /// The library's selection: `chosen` (in view order) with the main photo `active` (if it is one of them, else the
    /// first chosen one).
    pub fn of_library(chosen: &[Id], active: Option<Id>) -> Self {
        let selected: HashSet<Id> = chosen.iter().copied().collect();
        let active = active.filter(|a| selected.contains(a)).or_else(|| chosen.first().copied());
        Selection { active, selected, ext: None }
    }

    /// The main photo, if it is selected.
    pub fn main(&self) -> Option<Id> {
        self.active.filter(|a| self.selected.contains(a))
    }

    pub fn active_pos(&self, order: &[Id]) -> Option<usize> {
        self.active.and_then(|a| order.iter().position(|&o| o == a))
    }

    /// Selected positions in view order.
    pub fn positions(&self, order: &[Id]) -> Vec<usize> {
        if self.selected.is_empty() {
            return Vec::new();
        }
        order.iter().enumerate().filter(|(_, o)| self.selected.contains(o)).map(|(p, _)| p).collect()
    }

    /// Click on position `pos` ("Alle"): plain = this photo alone, ⌘ = add / take out (the rule of the single views;
    /// the only selected photo leaves too, the selection may be empty), ⇧ = the range from the main photo on joins.
    pub fn click(&mut self, order: &[Id], pos: usize, cmd: bool, shift: bool) {
        let Some(&id) = order.get(pos) else { return };
        let current = self.main().and_then(|a| order.iter().position(|&o| o == a));
        if cmd {
            match crate::cmd_click_on_active(pos, current, &self.positions(order)) {
                crate::CmdClick::Toggle => {
                    if !self.selected.remove(&id) {
                        self.selected.insert(id);
                        if current.is_none() {
                            self.active = Some(id);
                        }
                    }
                }
                crate::CmdClick::Next(n) => {
                    self.selected.remove(&id);
                    self.active = Some(order[n]);
                }
                // the only selected photo: out; the selection is empty, the arrows go on from here
                crate::CmdClick::Nothing => {
                    self.selected.remove(&id);
                }
            }
            self.ext = None;
        } else if let (true, Some(c)) = (shift, current) {
            for p in span(c, pos) {
                self.selected.insert(order[p]);
            }
            self.ext = Some((order[c], id));
        } else {
            *self = Selection::single(id);
        }
    }

    /// "Auswahl": a click makes the photo the main one, the selection stays.
    pub fn focus(&mut self, order: &[Id], pos: usize) {
        if let Some(&id) = order.get(pos) {
            self.active = Some(id);
            self.selected.insert(id);
            self.ext = None;
        }
    }

    /// ←/→ ("Alle"): the next / previous photo alone. Returns its position.
    pub fn step(&mut self, order: &[Id], forward: bool) -> Option<usize> {
        if order.is_empty() {
            return None;
        }
        let p = match self.active_pos(order) {
            Some(c) => next_head(c, if forward { 1 } else { -1 }, order.len()),
            None if forward => 0,
            None => order.len() - 1,
        };
        *self = Selection::single(order[p]);
        Some(p)
    }

    /// ←/→ in "Auswahl": the main photo moves to the next / previous selected one, the selection stays.
    pub fn step_within(&mut self, order: &[Id], forward: bool) -> Option<usize> {
        let shown = self.positions(order);
        let cur = self.main().and_then(|a| order.iter().position(|&o| o == a));
        let p = match cur.and_then(|c| shown.iter().position(|&s| s == c)) {
            Some(k) => shown[next_head(k, if forward { 1 } else { -1 }, shown.len())],
            None => *if forward { shown.first() } else { shown.last() }?,
        };
        self.active = Some(order[p]);
        self.ext = None;
        Some(p)
    }

    /// ⇧←/⇧→: extend the selection from the main photo one photo at a time; the opposite arrow shrinks it back.
    /// Returns the moving end (to keep it in view).
    pub fn extend(&mut self, order: &[Id], forward: bool) -> Option<usize> {
        let Some(cur) = self.main().and_then(|a| order.iter().position(|&o| o == a)) else { return self.step(order, forward) };
        let all = self.positions(order);
        let others: Vec<usize> = all.iter().copied().filter(|&p| p != cur).collect();
        let now: HashSet<usize> = all.into_iter().chain(std::iter::once(cur)).collect();
        let kept = self.ext.filter(|&(a, _)| Some(a) == self.active).and_then(|(a, h)| {
            let (pa, ph) = (order.iter().position(|&o| o == a)?, order.iter().position(|&o| o == h)?);
            let expected: HashSet<usize> = span(pa, ph).collect();
            (expected == now).then_some((pa, ph))
        });
        let (anchor, head) = kept.unwrap_or_else(|| start_state(cur, &others));
        let head = next_head(head, if forward { 1 } else { -1 }, order.len());
        self.selected = span(anchor, head).map(|p| order[p]).collect();
        self.ext = Some((order[anchor], order[head]));
        Some(head)
    }

    /// ⌘A: all photos of the view (the main photo stays).
    pub fn select_all(&mut self, order: &[Id]) {
        self.selected = order.iter().copied().collect();
        if self.active.is_none_or(|a| !self.selected.contains(&a)) {
            self.active = order.first().copied();
        }
        self.ext = None;
    }

    /// ⌫ / Entf: take the main photo out of the selection (nothing is deleted); the next selected photo becomes the
    /// main one. Returns whether the selection changed.
    pub fn deselect_active(&mut self, order: &[Id]) -> bool {
        let Some(pos) = self.main().and_then(|a| order.iter().position(|&o| o == a)) else { return false };
        self.click(order, pos, true, false);
        true
    }

    /// After a change of the view: forget photos that left it; a main photo that left is replaced by the first selected.
    pub fn tidy(&mut self, order: &[Id]) {
        let present: HashSet<Id> = order.iter().copied().collect();
        self.selected.retain(|s| present.contains(s));
        if self.active.is_some_and(|a| !present.contains(&a)) {
            self.active = order.iter().copied().find(|o| self.selected.contains(o));
        }
        if self.ext.is_some_and(|(a, h)| !present.contains(&a) || !present.contains(&h)) {
            self.ext = None;
        }
    }
}



// ───────────────────────────────────────────── marks on cells (import window)

/// Where the checks of the cells live.
pub trait Marks {
    fn is_on(&self, id: usize) -> bool;
    fn set(&mut self, id: usize, on: bool);
    /// Can the cell be checked at all (a photo already in the library cannot)? Such cells can have the focus, a
    /// range skips them.
    fn selectable(&self, id: usize) -> bool;
}

/// Direction of an arrow key (or Home/End).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

/// A row of cells of the grid in content coordinates: `count` cells from position `first` of the visible order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowGeo {
    pub top: f32,
    pub height: f32,
    pub first: usize,
    pub count: usize,
}

/// The ⇧ range in progress: the checks it overwrote (to put them back when it shrinks) and the value it writes.
#[derive(Clone, Debug, PartialEq)]
struct Extension {
    anchor: usize,
    value: bool,
    saved: HashMap<usize, bool>,
}

/// Focus (the cell the arrow keys go on from) and anchor (where a ⇧ range starts) of a grid with checks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cursor {
    pub focus: Option<usize>,
    pub anchor: Option<usize>,
    /// the column ↑/↓ keep across short rows
    col: Option<usize>,
    ext: Option<Extension>,
}

fn pos_in(order: &[usize], id: Option<usize>) -> Option<usize> {
    let id = id?;
    order.iter().position(|&o| o == id)
}

impl Cursor {
    /// A cursor on these cells (after the cells were built again).
    pub fn at(focus: Option<usize>, anchor: Option<usize>) -> Cursor {
        Cursor { focus, anchor, col: None, ext: None }
    }

    /// Position of the focus in the visible order.
    pub fn focus_pos(&self, order: &[usize]) -> Option<usize> {
        pos_in(order, self.focus)
    }

    /// The focus (and the anchor) on position `pos`, nothing else changes.
    fn go(&mut self, order: &[usize], pos: usize) {
        if let Some(&id) = order.get(pos) {
            self.focus = Some(id);
            self.anchor = Some(id);
            self.ext = None;
        }
    }

    fn flip(&mut self, marks: &mut impl Marks, id: usize) {
        if marks.selectable(id) {
            let on = marks.is_on(id);
            marks.set(id, !on);
        }
    }

    /// Click on position `pos`: plain = this photo alone is selected; ⌘ = it joins or leaves (the anchor moves
    /// there); ⇧ = the range from the anchor is selected (a second ⇧-click moves its end, back too).
    pub fn click(&mut self, order: &[usize], marks: &mut impl Marks, pos: usize, cmd: bool, shift: bool) {
        let Some(&id) = order.get(pos) else { return };
        self.col = None;
        if cmd {
            self.flip(marks, id);
            self.focus = Some(id);
            self.anchor = Some(id);
            self.ext = None;
        } else if shift && pos_in(order, self.anchor).is_some() {
            self.extend_to(order, marks, pos, true);
        } else {
            self.select_only(order, marks, pos);
        }
    }

    /// Exactly the photo at `pos` is selected, it has the focus and is the anchor.
    fn select_only(&mut self, order: &[usize], marks: &mut impl Marks, pos: usize) {
        for &id in order {
            if marks.selectable(id) {
                marks.set(id, false);
            }
        }
        if let Some(&id) = order.get(pos) {
            if marks.selectable(id) {
                marks.set(id, true);
            }
        }
        self.go(order, pos);
    }

    /// The range from the anchor to position `head` gets `value` (checks of cells that left the range come back).
    pub fn extend_to(&mut self, order: &[usize], marks: &mut impl Marks, head: usize, value: bool) {
        let Some(&head_id) = order.get(head) else { return };
        let from = |id: Option<usize>| pos_in(order, id).zip(id);
        let Some((anchor_pos, anchor_id)) = from(self.anchor).or_else(|| from(self.focus)) else {
            self.go(order, head);
            return;
        };
        let mut ext = match self.ext.take().filter(|e| e.anchor == anchor_id) {
            Some(e) => e,
            None => Extension { anchor: anchor_id, value, saved: HashMap::new() },
        };
        let range: Vec<usize> = span(anchor_pos, head).map(|p| order[p]).collect();
        let inside: HashSet<usize> = range.iter().copied().collect();
        ext.saved.retain(|id, was| {
            if inside.contains(id) {
                true
            } else {
                marks.set(*id, *was);
                false
            }
        });
        for &id in &range {
            if !marks.selectable(id) {
                continue;
            }
            if id != anchor_id {
                ext.saved.entry(id).or_insert_with(|| marks.is_on(id));
            }
            marks.set(id, ext.value);
        }
        self.focus = Some(head_id);
        self.anchor = Some(anchor_id);
        self.ext = Some(ext);
    }

    /// Arrow key (or Home/End): the focus moves and is the only photo selected, with ⇧ the range from the anchor
    /// grows or shrinks. Returns the new position of the focus (to scroll to it).
    pub fn key(&mut self, order: &[usize], rows: &[RowGeo], marks: &mut impl Marks, nav: Nav, extend: bool) -> Option<usize> {
        if order.is_empty() {
            return None;
        }
        let now = self.focus_pos(order);
        let last = order.len() - 1;
        let (target, col) = match (nav, now) {
            (Nav::Home, _) => (0, None),
            (Nav::End, _) => (last, None),
            (_, None) => (0, None),
            (Nav::Left, Some(p)) => (next_head(p, -1, order.len()), None),
            (Nav::Right, Some(p)) => (next_head(p, 1, order.len()), None),
            (Nav::Up, Some(p)) => {
                let (t, c) = row_target(rows, p, -1, self.col);
                (t, Some(c))
            }
            (Nav::Down, Some(p)) => {
                let (t, c) = row_target(rows, p, 1, self.col);
                (t, Some(c))
            }
        };
        if extend && now.is_some() {
            self.extend_to(order, marks, target, true);
        } else {
            self.select_only(order, marks, target);
        }
        self.col = col;
        Some(target)
    }

    /// ⌘A: every visible cell.
    pub fn select_all(&mut self, order: &[usize], marks: &mut impl Marks) {
        for &id in order {
            if marks.selectable(id) {
                marks.set(id, true);
            }
        }
        self.ext = None;
    }

    /// ⌘D / ⇧⌘A: nothing selected (the focus stays).
    pub fn clear(&mut self, order: &[usize], marks: &mut impl Marks) {
        for &id in order {
            if marks.selectable(id) {
                marks.set(id, false);
            }
        }
        self.ext = None;
    }

    /// After a change of what is visible (filter, new list): a focus that is not shown any more moves to the
    /// next shown cell; a range in progress is forgotten.
    pub fn retarget(&mut self, order: &[usize]) {
        if let Some(f) = self.focus {
            if !order.contains(&f) {
                self.focus = order.iter().copied().find(|&o| o >= f).or(order.last().copied());
            }
        }
        if pos_in(order, self.anchor).is_none() {
            self.anchor = self.focus;
        }
        self.ext = None;
    }
}

/// Position after ↑ (`dir` -1) / ↓ (+1) from `pos`: the same column of the next row, the last cell of a shorter
/// row; `want` is the column to keep from earlier moves. At the first/last row nothing moves. Returns the
/// position and the column.
pub fn row_target(rows: &[RowGeo], pos: usize, dir: isize, want: Option<usize>) -> (usize, usize) {
    if rows.is_empty() {
        return (pos, 0);
    }
    let r = rows.partition_point(|r| r.first + r.count <= pos).min(rows.len() - 1);
    let col = want.unwrap_or(pos.saturating_sub(rows[r].first));
    let n = r as isize + dir;
    if n < 0 || n as usize >= rows.len() {
        return (pos, col);
    }
    let t = &rows[n as usize];
    (t.first + col.min(t.count.saturating_sub(1)), col)
}

/// Positions of the cells a rubber band touches (the cell without its 3 pt margin), cells `cell_w` × `cell_h`
/// from the left edge of the grid.
pub fn touched(rows: &[RowGeo], cell_w: f32, cell_h: f32, band: Rect) -> Vec<usize> {
    let mut out = Vec::new();
    if cell_w <= 0.0 {
        return out;
    }
    let from = rows.partition_point(|r| r.top + r.height < band.min.y);
    for r in &rows[from..] {
        if r.top > band.max.y {
            break;
        }
        let c0 = (band.min.x / cell_w).floor().max(0.0) as usize;
        let c1 = (band.max.x / cell_w).floor().max(0.0) as usize;
        for col in c0..=c1 {
            if col >= r.count {
                break;
            }
            let cell = Rect::from_min_size(pos2(col as f32 * cell_w, r.top), vec2(cell_w, cell_h)).shrink(3.0);
            if cell.intersects(band) {
                out.push(r.first + col);
            }
        }
    }
    out
}

/// The checks while a rubber band is held: `before` = all checks at the start (by id), combined with the touched
/// cells as the mode says ([`BandMode`], as in the library's grid).
pub fn band_apply(order: &[usize], touched_pos: &[usize], before: &[bool], mode: BandMode, marks: &mut impl Marks) {
    let hit: HashSet<usize> = touched_pos.iter().filter_map(|&p| order.get(p).copied()).collect();
    for &id in order {
        if !marks.selectable(id) {
            continue;
        }
        let was = before.get(id).copied().unwrap_or(false);
        let h = hit.contains(&id);
        marks.set(
            id,
            match mode {
                BandMode::Replace => h,
                BandMode::Add => was || h,
                BandMode::Toggle => was ^ h,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cells 0..n as ids; some not selectable.
    struct M {
        on: Vec<bool>,
        locked: Vec<usize>,
    }
    impl M {
        fn new(n: usize) -> M {
            M { on: vec![false; n], locked: vec![] }
        }
        fn ons(&self) -> Vec<usize> {
            (0..self.on.len()).filter(|&i| self.on[i]).collect()
        }
    }
    impl Marks for M {
        fn is_on(&self, id: usize) -> bool {
            self.on[id]
        }
        fn set(&mut self, id: usize, on: bool) {
            self.on[id] = on;
        }
        fn selectable(&self, id: usize) -> bool {
            !self.locked.contains(&id)
        }
    }

    /// Two days of 5 and 3 cells, 4 columns: rows of 4, 1 and 3.
    fn rows() -> Vec<RowGeo> {
        vec![RowGeo { top: 26.0, height: 100.0, first: 0, count: 4 }, RowGeo { top: 126.0, height: 100.0, first: 4, count: 1 }, RowGeo { top: 278.0, height: 100.0, first: 5, count: 3 }]
    }

    fn order() -> Vec<usize> {
        (0..8).collect()
    }

    #[test]
    fn click_selects_that_photo_alone() {
        let (o, mut m, mut c) = (order(), M::new(8), Cursor::default());
        c.click(&o, &mut m, 2, false, false);
        assert_eq!(m.ons(), vec![2]);
        assert_eq!((c.focus, c.anchor), (Some(2), Some(2)));
        c.click(&o, &mut m, 5, false, false);
        assert_eq!(m.ons(), vec![5]);
        // the same photo again stays selected (a click never deselects)
        c.click(&o, &mut m, 5, false, false);
        assert_eq!(m.ons(), vec![5]);
    }

    #[test]
    fn shift_click_selects_the_range_from_the_anchor() {
        let (o, mut m, mut c) = (order(), M::new(8), Cursor::default());
        c.click(&o, &mut m, 1, false, false);
        c.click(&o, &mut m, 5, false, true);
        assert_eq!(m.ons(), vec![1, 2, 3, 4, 5]);
        // a shorter range takes the outer ones back
        c.click(&o, &mut m, 3, false, true);
        assert_eq!(m.ons(), vec![1, 2, 3]);
        // a plain click starts again
        c.click(&o, &mut m, 7, false, false);
        assert_eq!(m.ons(), vec![7]);
    }

    #[test]
    fn cmd_click_adds_and_removes_one_and_moves_the_anchor() {
        let (o, mut m, mut c) = (order(), M::new(8), Cursor::default());
        c.click(&o, &mut m, 1, false, false);
        c.click(&o, &mut m, 6, true, false);
        assert_eq!(m.ons(), vec![1, 6]);
        assert_eq!((c.focus, c.anchor), (Some(6), Some(6)));
        c.click(&o, &mut m, 1, true, false);
        assert_eq!(m.ons(), vec![6]);
    }

    #[test]
    fn arrows_move_the_focus_and_select_that_photo_alone() {
        let (o, r, mut m, mut c) = (order(), rows(), M::new(8), Cursor::default());
        assert_eq!(c.key(&o, &r, &mut m, Nav::Right, false), Some(0));
        assert_eq!(m.ons(), vec![0]);
        assert_eq!(c.key(&o, &r, &mut m, Nav::Right, false), Some(1));
        assert_eq!(m.ons(), vec![1]);
        assert_eq!(c.key(&o, &r, &mut m, Nav::Left, false), Some(0));
        assert_eq!(c.key(&o, &r, &mut m, Nav::Left, false), Some(0));
        assert_eq!(m.ons(), vec![0]);
        assert_eq!(c.anchor, Some(0));
        // → over the end of a day's row goes on in the next row
        for _ in 0..4 {
            c.key(&o, &r, &mut m, Nav::Right, false);
        }
        assert_eq!((c.focus, m.ons()), (Some(4), vec![4]));
        assert_eq!(c.key(&o, &r, &mut m, Nav::End, false), Some(7));
        assert_eq!(c.key(&o, &r, &mut m, Nav::Home, false), Some(0));
    }

    #[test]
    fn up_and_down_keep_the_column_over_short_rows() {
        let (o, r, mut m, mut c) = (order(), rows(), M::new(8), Cursor::default());
        c.focus = Some(2);
        assert_eq!(c.key(&o, &r, &mut m, Nav::Down, false), Some(4)); // short row: its only cell
        assert_eq!(c.key(&o, &r, &mut m, Nav::Down, false), Some(7)); // column 2 again
        assert_eq!(c.key(&o, &r, &mut m, Nav::Down, false), Some(7)); // last row: stays
        assert_eq!(c.key(&o, &r, &mut m, Nav::Up, false), Some(4));
        assert_eq!(c.key(&o, &r, &mut m, Nav::Up, false), Some(2));
        assert_eq!(c.key(&o, &r, &mut m, Nav::Up, false), Some(2));
    }

    #[test]
    fn shift_arrow_grows_and_shrinks_the_selection() {
        let (o, r, mut m, mut c) = (order(), rows(), M::new(8), Cursor::default());
        c.focus = Some(1);
        c.anchor = Some(1);
        c.key(&o, &r, &mut m, Nav::Right, true);
        c.key(&o, &r, &mut m, Nav::Right, true);
        assert_eq!(m.ons(), vec![1, 2, 3]);
        c.key(&o, &r, &mut m, Nav::Left, true);
        assert_eq!(m.ons(), vec![1, 2]);
        c.key(&o, &r, &mut m, Nav::Left, true);
        c.key(&o, &r, &mut m, Nav::Left, true);
        assert_eq!(m.ons(), vec![0, 1]);
        // ↓ extends by a row (across the day boundary)
        let mut c = Cursor::default();
        let mut m = M::new(8);
        c.focus = Some(2);
        c.anchor = Some(2);
        c.key(&o, &r, &mut m, Nav::Down, true);
        assert_eq!(m.ons(), vec![2, 3, 4]);
    }

    #[test]
    fn shrinking_puts_back_what_the_range_overwrote() {
        let (o, r, mut m, mut c) = (order(), rows(), M::new(8), Cursor::default());
        m.on[3] = true;
        c.focus = Some(1);
        c.anchor = Some(1);
        c.key(&o, &r, &mut m, Nav::Right, true);
        c.key(&o, &r, &mut m, Nav::Right, true);
        c.key(&o, &r, &mut m, Nav::Left, true);
        assert_eq!(m.ons(), vec![1, 2, 3]);
        c.key(&o, &r, &mut m, Nav::Left, true);
        c.key(&o, &r, &mut m, Nav::Left, true);
        assert_eq!(m.ons(), vec![0, 1, 3], "3 was selected before and stays");
    }

    #[test]
    fn a_range_skips_cells_that_cannot_be_selected() {
        let (o, mut m, mut c) = (order(), M::new(8), Cursor::default());
        m.locked = vec![2];
        c.click(&o, &mut m, 0, false, false);
        c.click(&o, &mut m, 4, false, true);
        assert_eq!(m.ons(), vec![0, 1, 3, 4]);
    }

    #[test]
    fn all_and_none() {
        let (o, mut m, mut c) = (order(), M::new(8), Cursor::default());
        c.click(&o, &mut m, 3, false, false);
        m.locked = vec![5];
        c.select_all(&o, &mut m);
        assert_eq!(m.ons(), vec![0, 1, 2, 3, 4, 6, 7]);
        c.clear(&o, &mut m);
        assert!(m.ons().is_empty());
        assert_eq!(c.focus, Some(3));
    }

    #[test]
    fn a_focus_that_left_the_view_moves_on() {
        let mut c = Cursor { focus: Some(3), anchor: Some(3), ..Default::default() };
        c.retarget(&[0, 1, 2, 5, 6]);
        assert_eq!((c.focus, c.anchor), (Some(5), Some(5)));
        c.retarget(&[0, 1]);
        assert_eq!(c.focus, Some(1));
    }

    #[test]
    fn rubber_band_touches_cells_and_combines_with_the_old_checks() {
        let r = rows();
        let band = Rect::from_min_max(pos2(110.0, 30.0), pos2(210.0, 150.0));
        assert_eq!(touched(&r, 100.0, 100.0, band), vec![1, 2]);
        let band = Rect::from_min_max(pos2(10.0, 30.0), pos2(210.0, 150.0));
        assert_eq!(touched(&r, 100.0, 100.0, band), vec![0, 1, 2, 4]);
        assert!(touched(&r, 100.0, 100.0, Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 10.0))).is_empty());
        let o = order();
        let before: Vec<bool> = (0..8).map(|i| i == 2 || i == 7).collect();
        let mut m = M::new(8);
        m.on = before.clone();
        band_apply(&o, &[1, 2], &before, BandMode::Replace, &mut m);
        assert_eq!(m.ons(), vec![1, 2]);
        band_apply(&o, &[1, 2], &before, BandMode::Add, &mut m);
        assert_eq!(m.ons(), vec![1, 2, 7]);
        band_apply(&o, &[1, 2], &before, BandMode::Toggle, &mut m);
        assert_eq!(m.ons(), vec![1, 7]);
    }
}
