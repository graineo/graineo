//! Chapters and photos set aside in the own sequence of a collection, as the grid sees them.
//!
//! The library (`library::collection_sequence`) holds the sequence as a [`State`]; the grid keeps the state of the open
//! collection ([`Loaded`], read with every list) and derives everything from it: the order of the tiles (chapter after
//! chapter, the photos set aside last, a reversed arrow turning chapters and the photos in them but never moving the
//! aside group), the group key of every tile (headings, jump bar), and the one place model of all ordering inputs:
//! "in group G in front of photo X of G" / "at the end of G" ([`Place`]). Everything that maps a spot of the shown list
//! to a [`Place`] is a pure function here (tested below). Submodule of `library_ui`.

use std::collections::{HashMap, HashSet};

use library::collection_sequence::{Group, Place, State};

use super::*;

/// The sequence of the collection shown, as read with the list.
#[derive(Default)]
pub(super) struct Loaded {
    pub collection: i64,
    pub state: State,
    group_of: HashMap<i64, Group>,
    /// 1-based number of a chapter in the order of the collection
    numbers: HashMap<i64, u32>,
}

impl Loaded {
    pub fn new(collection: i64, state: State) -> Loaded {
        let mut group_of = HashMap::with_capacity(state.photos.len());
        for (g, images) in state.groups() {
            for b in images {
                group_of.insert(b, g);
            }
        }
        let numbers = state.chapters.iter().enumerate().map(|(k, c)| (c.id, k as u32 + 1)).collect();
        Loaded { collection, state, group_of, numbers }
    }

    pub fn group(&self, image: i64) -> Group {
        self.group_of.get(&image).copied().unwrap_or(Group::Lead)
    }

    pub fn is_aside(&self, image: i64) -> bool {
        self.group_of.get(&image) == Some(&Group::Aside)
    }

    pub fn aside_count(&self) -> usize {
        self.state.photos.iter().filter(|p| p.2).count()
    }

    /// The images in the order shown, with the group of each.
    pub fn shown(&self, reversed: bool) -> Vec<(i64, Group)> {
        let mut groups = self.state.groups();
        if reversed {
            let aside = groups.iter().position(|g| g.0 == Group::Aside).map(|k| groups.remove(k));
            groups.reverse();
            for g in &mut groups {
                g.1.reverse();
            }
            groups.extend(aside);
        }
        groups.into_iter().flat_map(|(g, v)| v.into_iter().map(move |b| (b, g))).collect()
    }

    /// [`LibraryView::group_starts`] in this sequence.
    fn starts(&self, images: impl IntoIterator<Item = i64>) -> Vec<Option<crate::grid_groups::GroupKey>> {
        let mut before = Group::Lead;
        images
            .into_iter()
            .map(|image| {
                let group = self.group(image);
                (std::mem::replace(&mut before, group) != group).then(|| self.key(image))
            })
            .collect()
    }

    /// Group key of a tile for the headings and the jump bar.
    pub fn key(&self, image: i64) -> crate::grid_groups::GroupKey {
        use crate::grid_groups::GroupKey;
        match self.group(image) {
            Group::Aside => GroupKey::Aside,
            Group::Lead => GroupKey::Chapter { id: None, number: 0, title: String::new() },
            Group::Chapter(id) => {
                let title = self.state.chapters.iter().find(|c| c.id == id).map(|c| c.title.clone()).unwrap_or_default();
                GroupKey::Chapter { id: Some(id), number: self.numbers.get(&id).copied().unwrap_or(0), title }
            }
        }
    }
}

/// The place for a spot of the shown list. `display`: the tiles in the order shown with their groups, `block`: the
/// tiles that move, `slot`: list position they are dropped in front of (`display.len()` = behind the last), `at_row_end`:
/// the spot is the right end of a grid row (where a group ends and the next one starts at the same list position, the
/// spot at the end of the row belongs to the group that ends, the start of the next row to the one that begins),
/// `reversed`: the arrow reverses the data order (then the line in front of a tile is behind it in the data).
pub fn place_of_slot(display: &[(i64, Group)], block: &HashSet<i64>, slot: usize, at_row_end: bool, reversed: bool) -> Option<Place> {
    let slot = slot.min(display.len());
    let group = if slot == display.len() {
        display.last()?.1
    } else if at_row_end && slot > 0 && display[slot - 1].1 != display[slot].1 {
        display[slot - 1].1
    } else {
        display[slot].1
    };
    // the tiles of the group that stay, in the order shown
    let rest: Vec<(usize, i64)> = display.iter().enumerate().filter(|(_, (b, g))| *g == group && !block.contains(b)).map(|(k, (b, _))| (k, *b)).collect();
    let j = rest.iter().filter(|(k, _)| *k < slot).count();
    // the group Aside is shown in the order of the sequence even when the arrow turns the rest
    let mirrored = reversed && group != Group::Aside;
    let before = if mirrored { j.checked_sub(1).map(|k| rest[k].1) } else { rest.get(j).map(|r| r.1) };
    Some(Place { group, before })
}

/// The place of a move when its turn has come: `group` in front of the tile `target` (its pictures; `None`: at the end of
/// the group) as chosen in the list, `moved` the photos that move. A step before it may have taken the target elsewhere:
/// the photos follow it into its new group, but not into "Beiseite" (then they go where it stood). `None` when none of
/// the target's pictures is in the collection any more.
pub fn place_now(state: &State, group: Group, target: Option<&[i64]>, moved: &[i64]) -> Option<Place> {
    let Some(target) = target else { return Some(Place { group, before: None }) };
    let moved: HashSet<i64> = moved.iter().copied().collect();
    let groups: HashMap<i64, Group> = state.groups().into_iter().flat_map(|(g, v)| v.into_iter().map(move |b| (b, g))).collect();
    // the photos that stay, in the order of the axis
    let stays: Vec<(i64, Group)> = state.photos.iter().map(|p| p.0).filter(|b| !moved.contains(b)).filter_map(|b| Some((b, *groups.get(&b)?))).collect();
    let members = || stays.iter().enumerate().filter(|(_, (b, _))| target.contains(b));
    // a tile stands in front of its first picture: in the group it was shown in, else in the one it went to
    let found = members().find(|(_, (_, g))| *g == group).or_else(|| members().find(|(_, (_, g))| *g != Group::Aside));
    if let Some((_, &(b, g))) = found {
        return Some(Place { group: g, before: Some(b) });
    }
    let (at, _) = members().next()?;
    Some(Place { group, before: stays[at..].iter().find(|(_, g)| *g == group).map(|x| x.0) })
}

/// Would dropping at the spot leave everything as it is? The block stands together in one group and the spot is
/// directly in front of it, inside it or directly behind it, and the place is in that same group.
pub fn place_is_noop(display: &[(i64, Group)], block: &HashSet<i64>, slot: usize, at_row_end: bool) -> bool {
    let positions: Vec<usize> = display.iter().enumerate().filter(|(_, (b, _))| block.contains(b)).map(|(k, _)| k).collect();
    let (Some(&first), Some(&last)) = (positions.first(), positions.last()) else { return true };
    if last - first + 1 != positions.len() || display[first].1 != display[last].1 {
        return false;
    }
    if !(first <= slot && slot <= last + 1) {
        return false;
    }
    place_of_slot(display, block, slot, at_row_end, false).is_some_and(|p| p.group == display[first].1)
}

impl LibraryView {
    /// Reads the sequence of the collection shown (with the list); none elsewhere.
    pub(super) fn load_sequence(&mut self) {
        self.reorder.seq = None;
        let (Some(db), Some(id)) = (&self.db, self.own_order_collection()) else { return };
        if let Ok(state) = library::collection_sequence::state(db, id) {
            self.reorder.seq = Some(Loaded::new(id, state));
        }
    }

    /// The sequence of the collection shown, when the view shows one that is ordered here.
    pub(super) fn sequence(&self) -> Option<&Loaded> {
        self.reorder.seq.as_ref().filter(|s| Some(s.collection) == self.own_order_collection())
    }

    /// Does the collection shown have chapters or photos set aside (the own sequence then forms groups)?
    pub(super) fn sequence_has_groups(&self) -> bool {
        self.sequence().is_some_and(|s| s.state.has_groups())
    }

    /// A photo set aside in the collection shown (faded in the grid; left out of the whole-view slideshow, export, print)?
    pub(crate) fn is_aside(&self, image: i64) -> bool {
        self.sequence().is_some_and(|s| s.is_aside(image))
    }

    /// Own sequence of the visible rows: `v` (row indices) in the order of the sequence, the arrow applied.
    pub(super) fn sort_own(&self, v: &mut [usize]) {
        let Some(seq) = self.sequence() else { return };
        let rank: HashMap<i64, usize> = seq.shown(self.sort_reversed).into_iter().enumerate().map(|(k, (b, _))| (b, k)).collect();
        v.sort_by_key(|&i| rank.get(&self.rows[i].image).copied().unwrap_or(usize::MAX));
    }

    /// The chapter (number, title) of a photo in the collection shown, for the export placeholders `{chapter}` and
    /// `{chapter_no}`; `None` outside the own sequence, in the lead and for photos set aside.
    pub(crate) fn chapter_of(&self, image: i64) -> Option<(u32, String)> {
        if self.sort_shown() != SortOrder::Own {
            return None;
        }
        let seq = self.sequence()?;
        match seq.key(image) {
            crate::grid_groups::GroupKey::Chapter { id: Some(_), number, title } => Some((number, title)),
            _ => None,
        }
    }

    /// For a list of photos in the order shown: the group (chapter, "Beiseite") that begins with each photo, for the
    /// headings of a print and the title slides of a slideshow. `None`: the photo belongs to the group before it, or
    /// it is one of the photos before the first chapter; all `None` in a view without chapters.
    pub(crate) fn group_starts(&self, images: impl IntoIterator<Item = i64>) -> Vec<Option<crate::grid_groups::GroupKey>> {
        match self.sequence().filter(|_| self.shows_chapters()) {
            Some(seq) => seq.starts(images),
            None => images.into_iter().map(|_| None).collect(),
        }
    }

    /// Does the view show a collection with chapters?
    pub(crate) fn shows_chapters(&self) -> bool {
        self.sort_shown() == SortOrder::Own && self.sequence().is_some_and(|s| !s.state.chapters.is_empty())
    }

    /// The tiles shown with their groups (for the place model).
    pub(super) fn display_groups(&self, shown: &[i64]) -> Vec<(i64, Group)> {
        let seq = self.sequence();
        shown.iter().map(|&b| (b, seq.map_or(Group::Lead, |s| s.group(b)))).collect()
    }

    /// The group keys of the tiles in the order shown (`GroupKey::Chapter` / `Aside`).
    pub(super) fn own_group_keys(&self) -> Vec<crate::grid_groups::GroupKey> {
        let seq = self.sequence();
        self.visible.iter().map(|&i| match (seq, self.rows.get(i)) {
            (Some(s), Some(z)) => s.key(z.image),
            _ => crate::grid_groups::GroupKey::month_of(None),
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(items: &[(i64, Group)]) -> Vec<(i64, Group)> {
        items.to_vec()
    }
    const A: Group = Group::Chapter(1);
    const B: Group = Group::Chapter(2);
    fn set(v: &[i64]) -> HashSet<i64> {
        v.iter().copied().collect()
    }

    /// 1 2 | 3 4 5 | 6 (chapters A, B; lead 1 2)
    fn shown() -> Vec<(i64, Group)> {
        d(&[(1, Group::Lead), (2, Group::Lead), (3, A), (4, A), (5, A), (6, B)])
    }

    #[test]
    fn a_spot_between_groups_is_the_end_of_the_one_or_the_start_of_the_next() {
        let s = shown();
        // slot 2 = in front of tile 3: at the row end it is the end of the lead, else the start of chapter A
        assert_eq!(place_of_slot(&s, &set(&[6]), 2, true, false), Some(Place { group: Group::Lead, before: None }));
        assert_eq!(place_of_slot(&s, &set(&[6]), 2, false, false), Some(Place { group: A, before: Some(3) }));
        // inside a group: in front of that tile
        assert_eq!(place_of_slot(&s, &set(&[1]), 3, false, false), Some(Place { group: A, before: Some(4) }));
        // behind the last tile: the end of the last group
        assert_eq!(place_of_slot(&s, &set(&[1]), 6, true, false), Some(Place { group: B, before: None }));
        // tiles of the block do not count as places
        assert_eq!(place_of_slot(&s, &set(&[3]), 4, false, false), Some(Place { group: A, before: Some(5) }));
        assert_eq!(place_of_slot(&s, &set(&[4]), 4, false, false), Some(Place { group: A, before: Some(5) }));
        assert!(place_of_slot(&[], &set(&[1]), 0, false, false).is_none());
    }

    #[test]
    fn a_place_follows_its_target_when_its_turn_comes() {
        use library::collection_sequence::Chapter;
        // 1 2 | 3 4 5 (chapter A) | 6 (chapter B)
        let mut st = State { photos: (1..=6).map(|i| (i, i as f64, false)).collect(), ..State::default() };
        st.chapters = vec![Chapter { id: 1, position: 2.5, title: String::new() }, Chapter { id: 2, position: 5.5, title: String::new() }];
        let at = |group, before| Some(Place { group, before });
        assert_eq!(place_now(&st, A, Some(&[4]), &[1]), at(A, Some(4)));
        assert_eq!(place_now(&st, A, None, &[1]), at(A, None));
        // the target went to another chapter meanwhile
        assert_eq!(place_now(&st, Group::Lead, Some(&[6]), &[1]), at(B, Some(6)));
        // a tile of several pictures: the first one that stays, in the group it was shown in
        assert_eq!(place_now(&st, A, Some(&[5, 2, 4]), &[1]), at(A, Some(4)));
        assert_eq!(place_now(&st, A, Some(&[4, 5]), &[4]), at(A, Some(5)));
        // set aside meanwhile: where it stood
        st.photos[3].2 = true;
        assert_eq!(place_now(&st, A, Some(&[4]), &[1]), at(A, Some(5)));
        assert_eq!(place_now(&st, A, Some(&[4]), &[1, 5]), at(A, None));
        assert_eq!(place_now(&st, Group::Aside, Some(&[4]), &[1]), at(Group::Aside, Some(4)));
        // no longer in the collection
        assert_eq!(place_now(&st, A, Some(&[99]), &[1]), None);
    }

    #[test]
    fn a_reversed_view_mirrors_the_places_inside_a_group() {
        // shown reversed: chapter B first, then A reversed (5 4 3), then the lead reversed (2 1)
        let s = d(&[(6, B), (5, A), (4, A), (3, A), (2, Group::Lead), (1, Group::Lead)]);
        // the line at the very top of chapter A (before 5): behind everything of A in the data = its end
        assert_eq!(place_of_slot(&s, &set(&[1]), 1, false, true), Some(Place { group: A, before: None }));
        // between 5 and 4: in front of 5 in the data
        assert_eq!(place_of_slot(&s, &set(&[1]), 2, false, true), Some(Place { group: A, before: Some(5) }));
        // end of the lead's display = in front of the lead's first photo (1) in the data
        assert_eq!(place_of_slot(&s, &set(&[6]), 6, true, true), Some(Place { group: Group::Lead, before: Some(1) }));
    }

    #[test]
    fn the_aside_group_is_not_mirrored_in_a_reversed_view() {
        let aside = Group::Aside;
        // reversed view: chapter A turned, "Beiseite" last and in the order of the sequence
        let s = d(&[(4, A), (3, A), (1, Group::Lead), (7, aside), (8, aside), (9, aside)]);
        assert_eq!(place_of_slot(&s, &set(&[1]), 4, false, true), Some(Place { group: aside, before: Some(8) }));
        assert_eq!(place_of_slot(&s, &set(&[1]), 6, true, true), Some(Place { group: aside, before: None }));
    }

    /// "Kapitel hier beginnen" in the turned view: the heading stands directly above the chosen photo, for every photo
    /// that can take one, also when a filter hides neighbours.
    #[test]
    fn a_chapter_begun_in_the_turned_view_stands_above_the_chosen_photo() {
        use library::collection_sequence::plan_chapter_ending_at;
        let st = State { photos: (1..=6).map(|i| (i, i as f64, false)).collect(), ..State::default() };
        for f in 1..=6 {
            let Some((n, new)) = plan_chapter_ending_at(&st, f, [100, 101]) else { continue };
            let seq = Loaded::new(1, n);
            let view = seq.shown(true);
            let at = view.iter().position(|v| v.0 == f).unwrap();
            // the group of f starts at f: the tile above it is of another group, and f is in the chapter to be named
            assert!(at == 0 || view[at - 1].1 != view[at].1, "heading above {f}: {view:?}");
            assert_eq!(view[at].1, Group::Chapter(new));
            // the filter shows only f and the photos of its own part: the heading is still above f
            let part: HashSet<i64> = view.iter().filter(|v| v.1 == view[at].1).map(|v| v.0).collect();
            let filtered: Vec<_> = view.iter().filter(|v| part.contains(&v.0)).collect();
            assert_eq!(filtered[0].0, f);
        }
        // f = 6 is the top of the lead in the turned view: the whole lead becomes the chapter
        assert!(plan_chapter_ending_at(&st, 6, [100, 101]).is_some());
    }

    #[test]
    fn noop_needs_the_same_group() {
        let s = shown();
        assert!(place_is_noop(&s, &set(&[4]), 3, false));
        assert!(place_is_noop(&s, &set(&[4]), 4, false));
        // the last tile of the lead dropped in front of the first of chapter A: it changes the group
        assert!(!place_is_noop(&s, &set(&[2]), 2, false));
        // ... but dropped at the end of its own row stays
        assert!(place_is_noop(&s, &set(&[2]), 2, true));
        assert!(!place_is_noop(&s, &set(&[2, 4]), 3, false), "scattered");
        assert!(!place_is_noop(&s, &set(&[2, 3]), 3, false), "two groups");
    }

    #[test]
    fn a_group_starts_with_its_first_photo_in_the_list() {
        use library::collection_sequence::Chapter;
        let mut st = State { photos: (1..=7).map(|i| (i, i as f64, false)).collect(), ..State::default() };
        st.chapters = vec![Chapter { id: 50, position: 3.0, title: "Berge".into() }, Chapter { id: 51, position: 5.0, title: String::new() }];
        st.photos[3].2 = true;
        let seq = Loaded::new(9, st);
        let text = |images: &[i64]| -> Vec<(i64, String)> {
            let starts = seq.starts(images.iter().copied());
            images.iter().zip(starts).filter_map(|(b, k)| k.map(|k| (*b, k.text(false)))).collect()
        };
        let untitled = crate::trf!("Kapitel {a}", a = 2);
        let aside = crate::tr("Beiseite").to_string();
        assert_eq!(text(&[1, 2, 3, 5, 6, 7, 4]), [(3, "1 · Berge".to_string()), (5, untitled.clone()), (4, aside)], "the lead has none");
        // a selection: the first photo chosen of each chapter
        assert_eq!(text(&[2, 7]), [(7, untitled)]);
        // reversed: the photos without a chapter come last and are told apart from the chapter before
        assert_eq!(text(&[3, 1]).last().map(|x| x.0), Some(1));
        let titles: Vec<_> = seq.starts([3, 5, 4]).into_iter().map(|k| k.and_then(|k| k.chapter_title())).collect();
        assert_eq!(titles, [Some("Berge".to_string()), Some(crate::trf!("Kapitel {a}", a = 2)), None]);
    }

    #[test]
    fn the_shown_order_keeps_aside_last_when_reversed() {
        let mut st = State { photos: (1..=5).map(|i| (i, i as f64, false)).collect(), ..State::default() };
        st.photos[1].2 = true;
        let seq = Loaded::new(9, st.clone());
        assert_eq!(seq.shown(false).iter().map(|x| x.0).collect::<Vec<_>>(), vec![1, 3, 4, 5, 2]);
        assert_eq!(seq.shown(true).iter().map(|x| x.0).collect::<Vec<_>>(), vec![5, 4, 3, 1, 2]);
        assert!(seq.is_aside(2) && !seq.is_aside(3));
        assert_eq!(seq.aside_count(), 1);
    }
}
