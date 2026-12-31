//! Row table of the library grid: every row of the grid in order (photo rows, the low separator row "Similar in
//! meaning", and – when sorted – a divider before the photos of each group, see [`crate::grid_groups`]), with the prefix sums of their tops. The single owner of the
//! vertical layout: `top(row)` is a lookup, `row_at(y)` a binary search, `row_of_pos(pos)` a binary search over the
//! first photo of each row. Built in O(rows) whenever the column count, the cell size or the list changes
//! ([`Cached`]); headers and the separator never count as photo positions (the numbers in the cells run on across
//! all groups).

use crate::grid_groups::Group;
#[cfg(test)]
use crate::grid_groups::GroupKey;
use std::rc::Rc;

/// Height of the separator row "Similar in meaning" (heading, line, count and strictness slider).
pub const SEP_H: f32 = 70.0;
/// Height of a group divider row (month, year and count).
pub const HEAD_H: f32 = 30.0;

/// Kind of a grid row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// Separator row "Similar in meaning" between the full-text hits and the similar photos.
    Separator,
    /// Group divider before the photos of group `group` (index into the month groups of the grid).
    Header { group: u32 },
    /// `count` photos starting at list position `first`.
    Photos { first: usize, count: u16 },
}

/// One block of the list as the caller describes it; [`RowTable::build`] cuts photo blocks into rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Block {
    /// The separator row (pitch given to the table).
    Separator,
    /// A group divider (header pitch given to the table); counted in order of appearance.
    Header,
    /// `n` consecutive photos (the positions continue from the previous photo block).
    Photos(usize),
}

/// The rows of the grid and their tops (content coordinates).
#[derive(Clone, Debug, PartialEq)]
pub struct RowTable {
    kinds: Vec<RowKind>,
    /// `tops[r]` = top of row r; `tops[len]` = end of the last row including the gap after it
    tops: Vec<f32>,
    /// first list position at or after each row (headers and separators: that of the next photo row)
    firsts: Vec<usize>,
    /// rows of the group dividers, in order (index = group)
    heads: Vec<usize>,
    total: usize,
    /// pitch of a photo row (cell height plus the gap between rows)
    pitch: f32,
}

impl RowTable {
    /// Table for `blocks` in `columns` columns. `pitch`: photo row pitch, `sep_pitch`: separator row pitch.
    /// `sep_pitch` is used for the separator and for group dividers alike.
    pub fn build(blocks: &[Block], columns: usize, pitch: f32, sep_pitch: f32) -> RowTable {
        let columns = columns.clamp(1, u16::MAX as usize);
        let mut kinds = Vec::new();
        let mut pitches = Vec::new();
        let mut pos = 0usize;
        let mut group = 0u32;
        for b in blocks {
            match *b {
                Block::Header => {
                    kinds.push(RowKind::Header { group });
                    pitches.push(sep_pitch);
                    group += 1;
                }
                Block::Separator => {
                    kinds.push(RowKind::Separator);
                    pitches.push(sep_pitch);
                }
                Block::Photos(n) => {
                    let end = pos + n;
                    while pos < end {
                        let count = (end - pos).min(columns);
                        kinds.push(RowKind::Photos { first: pos, count: count as u16 });
                        pitches.push(pitch);
                        pos += count;
                    }
                }
            }
        }
        let total = pos;
        let mut tops = Vec::with_capacity(kinds.len() + 1);
        // summed in f64: f32 drifts by whole rows over tens of thousands of rows with an uneven pitch
        let mut y = 0.0f64;
        tops.push(0.0);
        for p in &pitches {
            y += *p as f64;
            tops.push(y as f32);
        }
        let mut firsts = vec![total; kinds.len()];
        let mut next = total;
        for (r, k) in kinds.iter().enumerate().rev() {
            if let RowKind::Photos { first, .. } = k {
                next = *first;
            }
            firsts[r] = next;
        }
        let heads = kinds.iter().enumerate().filter(|(_, k)| matches!(k, RowKind::Header { .. })).map(|(r, _)| r).collect();
        RowTable { kinds, tops, firsts, heads, total, pitch }
    }

    /// The grid of the library today: `total` photos, with `sem_from` = number of full-text hits followed by the
    /// separator row and the similar photos.
    pub fn for_list(total: usize, sem_from: Option<usize>, columns: usize, pitch: f32, sep_pitch: f32) -> RowTable {
        match sem_from {
            Some(n1) => {
                let n1 = n1.min(total);
                RowTable::build(&[Block::Photos(n1), Block::Separator, Block::Photos(total - n1)], columns, pitch, sep_pitch)
            }
            None => RowTable::build(&[Block::Photos(total)], columns, pitch, sep_pitch),
        }
    }

    /// Grid with a group divider before each group (`groups` in list order, covering all positions):
    /// header row, then the photo rows of the group. `head_pitch`: divider height plus the gap below it.
    pub fn for_groups(groups: &[Group], columns: usize, pitch: f32, head_pitch: f32) -> RowTable {
        let blocks: Vec<Block> = groups.iter().flat_map(|g| [Block::Header, Block::Photos(g.count)]).collect();
        RowTable::build(&blocks, columns, pitch, head_pitch)
    }

    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    /// Number of photos.
    pub fn total(&self) -> usize {
        self.total
    }

    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    /// Rows of the group dividers, in order (index = group).
    pub fn heads(&self) -> &[usize] {
        &self.heads
    }

    /// Height at the top of the view that a stuck group heading takes ([`crate::grid_sticky`]): divider and the gap
    /// below it; 0 without groups. A photo is in view only below it.
    pub fn head_cover(&self) -> f32 {
        self.heads.first().map_or(0.0, |&r| self.pitch_of(r))
    }

    /// First list position and number of photos of a photo row (`None`: header, separator, past the end).
    pub fn photos(&self, row: usize) -> Option<(usize, usize)> {
        match self.kinds.get(row)? {
            RowKind::Photos { first, count } => Some((*first, *count as usize)),
            _ => None,
        }
    }

    /// Month group of a divider row (`None`: photo row, separator, past the end).
    pub fn header(&self, row: usize) -> Option<usize> {
        match self.kinds.get(row)? {
            RowKind::Header { group } => Some(*group as usize),
            _ => None,
        }
    }

    /// Position one row up or down from `pos` (↑/↓): the same column in the next photo row, dividers skipped,
    /// at most its last photo; beyond the first or last row: the first or last photo.
    pub fn vertical(&self, pos: usize, down: bool) -> usize {
        let Some(row) = self.row_of_pos(pos) else { return pos };
        let (first, _) = self.photos(row).unwrap_or((pos, 1));
        let col = pos - first;
        let mut r = row;
        loop {
            r = if down { r + 1 } else { match r.checked_sub(1) { Some(r) => r, None => return 0 } };
            if r >= self.len() {
                return self.total.saturating_sub(1);
            }
            if let Some((f, n)) = self.photos(r) {
                return f + col.min(n - 1);
            }
        }
    }

    /// Top of a row; past the end the rows continue with the photo pitch.
    pub fn top(&self, row: usize) -> f32 {
        match self.tops.get(row) {
            Some(&t) => t,
            None => self.end() + (row - self.len()) as f32 * self.pitch,
        }
    }

    /// Pitch of a row (photo rows `pitch`, past the end too).
    pub fn pitch_of(&self, row: usize) -> f32 {
        if row < self.len() {
            self.tops[row + 1] - self.tops[row]
        } else {
            self.pitch
        }
    }

    fn end(&self) -> f32 {
        self.tops[self.len()]
    }

    /// Row whose band (row plus the gap below it) contains `y`; past the end the rows continue with the photo pitch.
    pub fn row_at(&self, y: f32) -> usize {
        if self.pitch <= 0.0 || y <= 0.0 {
            return 0;
        }
        if y >= self.end() {
            return self.len() + ((y - self.end()) / self.pitch).floor() as usize;
        }
        // last row whose top is ≤ y
        self.tops[1..self.len()].partition_point(|&t| t <= y)
    }

    /// Height of the content (without the gap after the last row).
    pub fn height(&self, gap: f32) -> f32 {
        if self.is_empty() {
            return 0.0;
        }
        (self.end() - gap).max(0.0)
    }

    /// Row of a list position (`None` past the last photo).
    pub fn row_of_pos(&self, pos: usize) -> Option<usize> {
        if pos >= self.total {
            return None;
        }
        Some(self.firsts.partition_point(|&f| f <= pos) - 1)
    }

    /// Top of the row of a list position.
    pub fn top_of_pos(&self, pos: usize) -> Option<f32> {
        self.row_of_pos(pos).map(|r| self.top(r))
    }

    /// Scroll position that puts the row of `pos` at distance `dy` below the top again (never negative).
    pub fn scroll_for(&self, pos: usize, dy: f32) -> Option<f32> {
        Some((self.top_of_pos(pos)? - dy).max(0.0))
    }
}

/// Group dividers for a table: the month groups of the list (one source: [`crate::grid_groups::build_groups`])
/// and the generation of the list they were built for.
#[derive(Clone, Copy)]
pub struct Heads<'a> {
    pub generation: u64,
    pub groups: &'a [Group],
}

/// The list a table is built for: `total` photos, the start of the similar part, and group dividers. Dividers
/// apply only without a similar part and when the groups cover exactly the list.
#[derive(Clone, Copy)]
pub struct Shape<'a> {
    pub total: usize,
    pub sem_from: Option<usize>,
    pub heads: Option<Heads<'a>>,
}

impl Shape<'_> {
    fn heads(&self) -> Option<Heads<'_>> {
        self.heads.filter(|h| self.sem_from.is_none() && h.groups.iter().map(|g| g.count).sum::<usize>() == self.total)
    }

    /// Height of the content in `columns` columns, as [`RowTable::height`] gives it, without building the table (to
    /// decide about the scroll bar before the columns are known). `gap`: space below each row, part of every pitch.
    pub fn height(&self, columns: usize, pitch: f32, sep_pitch: f32, head_pitch: f32, gap: f32) -> f32 {
        let rows = |n: usize| n.div_ceil(columns.max(1)) as f32 * pitch;
        let end = match (self.heads(), self.sem_from) {
            (Some(h), _) => h.groups.iter().map(|g| head_pitch + rows(g.count)).sum(),
            (None, Some(n1)) => rows(n1.min(self.total)) + sep_pitch + rows(self.total - n1.min(self.total)),
            (None, None) => rows(self.total),
        };
        (end - gap).max(0.0)
    }

    fn table(&self, columns: usize, pitch: f32, sep_pitch: f32, head_pitch: f32) -> RowTable {
        match self.heads() {
            Some(h) => RowTable::for_groups(h.groups, columns, pitch, head_pitch),
            None => RowTable::for_list(self.total, self.sem_from, columns, pitch, sep_pitch),
        }
    }
}

type Key = (usize, Option<usize>, Option<u64>, usize, u32, u32, u32);

/// The table of the last grid frame, rebuilt only when its inputs change.
#[derive(Default)]
pub struct Cached {
    key: Option<Key>,
    table: Option<Rc<RowTable>>,
}

impl Cached {
    /// Table for these inputs (see [`RowTable::for_list`], [`RowTable::for_groups`]), rebuilt when one changed.
    pub fn get(&mut self, shape: Shape, columns: usize, pitch: f32, sep_pitch: f32, head_pitch: f32) -> Rc<RowTable> {
        let key = (shape.total, shape.sem_from, shape.heads().map(|h| h.generation), columns, pitch.to_bits(), sep_pitch.to_bits(), head_pitch.to_bits());
        match &self.table {
            Some(t) if self.key == Some(key) => t.clone(),
            _ => {
                let t = Rc::new(shape.table(columns, pitch, sep_pitch, head_pitch));
                self.key = Some(key);
                self.table = Some(t.clone());
                t
            }
        }
    }

    /// Table for the list and column count now, with the pitches of the last frame (`pitch` and the separator and
    /// divider with the default gap before the first frame).
    pub fn now(&self, shape: Shape, columns: usize, pitch: f32) -> Rc<RowTable> {
        let heads = shape.heads().map(|h| h.generation);
        match (self.key, &self.table) {
            (Some((t, s, h, c, ..)), Some(table)) if t == shape.total && s == shape.sem_from && h == heads && c == columns => table.clone(),
            (Some((.., p, sp, hp)), _) => Rc::new(shape.table(columns, f32::from_bits(p), f32::from_bits(sp), f32::from_bits(hp))),
            _ => Rc::new(shape.table(columns, pitch, SEP_H + 2.0, HEAD_H + 2.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: f32 = 100.0;
    const S: f32 = SEP_H + 2.0;
    const H: f32 = HEAD_H + 2.0;

    /// Old closed-form layout (before the table), as reference.
    fn old_top(row: usize, r1: usize, separated: bool) -> f32 {
        if separated && row > r1 {
            r1 as f32 * P + S + (row - r1 - 1) as f32 * P
        } else {
            row as f32 * P
        }
    }

    fn old_row_of(pos: usize, c: usize, n1: usize, separated: bool) -> usize {
        if !separated || pos < n1 {
            pos / c
        } else {
            n1.div_ceil(c) + 1 + (pos - n1) / c
        }
    }

    #[test]
    fn plain_rows() {
        let t = RowTable::for_list(10, None, 4, P, S);
        assert_eq!(t.len(), 3);
        assert_eq!(t.photos(0), Some((0, 4)));
        assert_eq!(t.photos(2), Some((8, 2)));
        assert_eq!(t.top(2), 200.0);
        assert_eq!(t.height(2.0), 298.0);
        assert_eq!(t.top(5), 500.0, "continues past the end");
        assert_eq!(t.row_at(750.0), 7);
    }

    #[test]
    fn edge_cases() {
        let e = RowTable::for_list(0, None, 4, P, S);
        assert!(e.is_empty());
        assert_eq!(e.height(2.0), 0.0);
        assert_eq!(e.row_at(50.0), 0);
        assert_eq!(e.row_of_pos(0), None);
        let one = RowTable::for_list(1, None, 4, P, S);
        assert_eq!(one.len(), 1);
        assert_eq!(one.row_of_pos(0), Some(0));
        let c1 = RowTable::for_list(5, None, 1, P, S);
        assert_eq!(c1.len(), 5);
        assert_eq!(c1.row_of_pos(4), Some(4));
        let c0 = RowTable::for_list(5, None, 0, P, S);
        assert_eq!(c0.len(), 5, "no division by zero");
        let wide = RowTable::for_list(5, None, 100_000, P, S);
        assert_eq!(wide.len(), 1);
        assert_eq!(wide.photos(0), Some((0, 5)));
        // empty similar part: only the separator follows
        let s = RowTable::for_list(3, Some(3), 4, P, S);
        assert_eq!(s.len(), 2);
        assert_eq!(s.photos(1), None, "separator");
        assert_eq!(s.row_of_pos(2), Some(0));
        // no hits, only similar ones
        let s0 = RowTable::for_list(3, Some(0), 4, P, S);
        assert_eq!(s0.photos(0), None, "separator");
        assert_eq!(s0.row_of_pos(0), Some(1));
    }

    /// The separator stays where it was, and every value matches the old closed form.
    #[test]
    fn same_as_the_old_layout() {
        for c in [1usize, 3, 4, 7] {
            for total in [0usize, 1, 9, 10, 23] {
                for sem in [None, Some(0), Some(total / 2), Some(total)] {
                    let t = RowTable::for_list(total, sem, c, P, S);
                    let n1 = sem.unwrap_or(total);
                    let r1 = n1.div_ceil(c);
                    let sep = sem.is_some();
                    let rows = r1 + if sep { 1 + (total - n1).div_ceil(c) } else { 0 };
                    assert_eq!(t.len(), rows);
                    if sep {
                        assert_eq!(t.photos(r1), None);
                    }
                    for row in 0..rows + 3 {
                        assert_eq!(t.top(row), old_top(row, r1, sep), "c {c} total {total} sem {sem:?} row {row}");
                        assert_eq!(t.row_at(t.top(row) + 0.5), row);
                        assert_eq!(t.row_at(t.top(row) + t.pitch_of(row) - 0.5), row);
                    }
                    for pos in 0..total {
                        assert_eq!(t.row_of_pos(pos), Some(old_row_of(pos, c, n1, sep)));
                        let (f, n) = t.photos(t.row_of_pos(pos).unwrap()).unwrap();
                        assert!(f <= pos && pos < f + n, "photo → row → photo");
                    }
                }
            }
        }
    }

    #[test]
    fn anchor_survives_a_rebuild() {
        // photo 144 in row 24 of 6 columns, 55 pt below the top of the view
        let before = RowTable::for_list(1000, None, 6, P, S);
        let dy = before.top_of_pos(144).unwrap() - 2345.0;
        assert_eq!(dy, 55.0);
        // more columns, other cell size: the same photo lands at the same distance from the top
        let after = RowTable::for_list(1000, None, 9, 140.0, S);
        let y2 = after.scroll_for(144, dy).unwrap();
        assert!((after.top_of_pos(144).unwrap() - y2 - dy).abs() < 1e-3);
        // with the separator: the first similar photo sits below it
        let sep = RowTable::for_list(30, Some(10), 4, P, S);
        assert_eq!(sep.scroll_for(10, 1.0), Some(sep.top(4) - 1.0));
        assert_eq!(sep.scroll_for(30, 0.0), None);
    }

    /// Uneven pitch over many rows: the tops stay on the old closed form `row as f32 * pitch` (summed in f64).
    #[test]
    fn no_drift_in_large_lists() {
        for (n, c, p) in [(100_000usize, 7usize, 183.37f32), (100_000, 4, 98.667), (200_000, 3, 251.123), (100_000, 7, 180.0)] {
            let t = RowTable::for_list(n, None, c, p, S);
            let worst = (0..=t.len()).map(|r| (t.top(r) - r as f32 * p).abs()).fold(0.0f32, f32::max);
            eprintln!("drift {n}/{c}/{p}: {worst} pt");
            assert!(worst < 0.01, "{n}/{c}/{p}: drift {worst} pt");
        }
    }

    #[test]
    fn large_list_builds_fast() {
        let t0 = sysdirs::clock::Instant::now();
        let t = RowTable::for_list(100_000, Some(60_000), 7, 180.0, S);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!("row table: 100 000 photos, {} rows, built in {ms:.3} ms", t.len());
        let t0 = sysdirs::clock::Instant::now();
        let mut acc = 0usize;
        for k in 0..100_000 {
            acc += t.row_at(k as f32 * 31.0) + t.row_of_pos(k).unwrap();
        }
        eprintln!("row table: 200 000 lookups in {:.3} ms ({acc})", t0.elapsed().as_secs_f64() * 1000.0);
    }

    #[test]
    fn cache_rebuilds_only_on_change() {
        let plain = |n| Shape { total: n, sem_from: None, heads: None };
        let mut c = Cached::default();
        let a = c.get(plain(10), 4, P, S, H);
        let b = c.get(plain(10), 4, P, S, H);
        assert!(Rc::ptr_eq(&a, &b));
        let d = c.get(plain(10), 5, P, S, H);
        assert!(!Rc::ptr_eq(&a, &d));
        assert!(Rc::ptr_eq(&c.now(plain(10), 5, 1.0), &d));
        let other = c.now(plain(11), 5, 1.0);
        assert_eq!(other.pitch(), P, "pitches of the last frame");
        assert_eq!(other.total(), 11);
    }

    fn groups_of(sizes: &[usize]) -> Vec<Group> {
        let mut first = 0;
        sizes.iter().enumerate().map(|(k, &n)| { let g = Group { key: GroupKey::Month(Some((2024, (12 - k % 12) as u8))), first, count: n, major: true }; first += n; g }).collect()
    }

    /// A divider row before each month; positions run on across months, rows and tops stay exact.
    #[test]
    fn month_dividers_are_rows() {
        let g = groups_of(&[5, 1, 4]);
        let t = RowTable::for_groups(&g, 4, P, H);
        // header, 2 photo rows, header, 1, header, 1
        assert_eq!(t.len(), 7);
        assert_eq!(t.header(0), Some(0));
        assert_eq!(t.photos(1), Some((0, 4)));
        assert_eq!(t.photos(2), Some((4, 1)));
        assert_eq!(t.header(3), Some(1));
        assert_eq!(t.photos(4), Some((5, 1)));
        assert_eq!(t.header(5), Some(2));
        assert_eq!(t.photos(6), Some((6, 4)));
        assert_eq!(t.total(), 10);
        assert_eq!(t.top(1), H);
        assert_eq!(t.top(3), H + 2.0 * P);
        assert_eq!(t.top(6), 3.0 * H + 3.0 * P);
        for pos in 0..10 {
            let r = t.row_of_pos(pos).unwrap();
            let (f, n) = t.photos(r).expect("a photo row, never a divider");
            assert!(f <= pos && pos < f + n);
            assert_eq!(t.row_at(t.top(r) + 1.0), r);
        }
        // jump to a month: the top of its first photo row sits right below its divider
        assert_eq!(t.top_of_pos(g[2].first), Some(t.top(5) + H));
    }

    /// ↑/↓ skip dividers and keep the column (at most the last photo of a short row).
    #[test]
    fn vertical_skips_dividers() {
        let t = RowTable::for_groups(&groups_of(&[6, 2, 7]), 4, P, H);
        // rows: H [0..4] [4,5] H [6,7] H [8..12] [12..15]
        assert_eq!(t.vertical(1, true), 5);
        assert_eq!(t.vertical(3, true), 5, "short row: its last photo");
        assert_eq!(t.vertical(5, true), 7, "over the divider");
        assert_eq!(t.vertical(6, true), 8);
        assert_eq!(t.vertical(9, false), 7);
        assert_eq!(t.vertical(6, false), 4);
        assert_eq!(t.vertical(2, false), 0, "top: first photo");
        assert_eq!(t.vertical(13, true), 14, "bottom: last photo");
        // without dividers it is ±columns as before
        let flat = RowTable::for_list(15, None, 4, P, S);
        assert_eq!(flat.vertical(5, true), 9);
        assert_eq!(flat.vertical(5, false), 1);
    }

    /// Dividers only when the groups cover the list and there is no similar part; a new list rebuilds.
    #[test]
    fn shape_and_cache_with_dividers() {
        let g = groups_of(&[3, 3]);
        let mut c = Cached::default();
        let with = |n, gen, sem| Shape { total: n, sem_from: sem, heads: Some(Heads { generation: gen, groups: &g }) };
        let a = c.get(with(6, 1, None), 4, P, S, H);
        assert_eq!(a.header(0), Some(0));
        assert!(Rc::ptr_eq(&a, &c.get(with(6, 1, None), 4, P, S, H)));
        let b = c.get(with(6, 2, None), 4, P, S, H);
        assert!(!Rc::ptr_eq(&a, &b), "new list generation");
        // groups of an older list (other count): no dividers
        assert_eq!(c.get(with(7, 3, None), 4, P, S, H).header(0), None);
        // sorted otherwise / similar part: no dividers
        assert_eq!(c.get(Shape { total: 6, sem_from: None, heads: None }, 4, P, S, H).len(), 2);
        assert_eq!(c.get(with(6, 1, Some(2)), 4, P, S, H).header(0), None);
        // now(): same inputs → the cached table
        let d = c.get(with(6, 1, None), 4, P, S, H);
        assert!(Rc::ptr_eq(&d, &c.now(with(6, 1, None), 4, 1.0)));
    }

    /// Without capture time: one group like any other (first when oldest first, last when newest first).
    #[test]
    fn undated_group_gets_a_divider() {
        let months = vec![GroupKey::Month(None), GroupKey::Month(None), GroupKey::Month(Some((2023, 1))), GroupKey::Month(Some((2024, 2)))];
        let g = crate::grid_groups::build_groups(months);
        let t = RowTable::for_groups(&g, 4, P, H);
        assert_eq!(t.header(0), Some(0));
        assert_eq!(g[0].key, GroupKey::Month(None));
        assert_eq!(t.photos(1), Some((0, 2)));
        assert_eq!(t.len(), 6);
    }

    /// 60 000 photos over 20 years: table built in well under a frame.
    #[test]
    fn large_grouped_list_builds_fast() {
        let months: Vec<GroupKey> = (0..60_000).map(|i| GroupKey::Month(Some((2026 - i / 3000, (12 - i / 250 % 12) as u8)))).collect();
        let t0 = sysdirs::clock::Instant::now();
        let g = crate::grid_groups::build_groups(months);
        let t = RowTable::for_groups(&g, 7, 183.37, H);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!("group dividers: 60 000 photos, {} groups, {} rows, groups + table in {ms:.3} ms", g.len(), t.len());
        assert_eq!(g.len(), 240);
        assert_eq!(t.total(), 60_000);
        assert!(ms < 50.0, "{ms} ms");
    }
}
