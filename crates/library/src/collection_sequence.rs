//! Own sequence of the photos of a collection: positions, chapters and photos set aside.
//!
//! `collection_image.position` (REAL) is the axis. A chapter (`collection_chapter`) is a mark on that axis: a photo
//! belongs to the chapter with the greatest position not above its own, photos before the first chapter are the lead
//! ([`Group::Lead`]). A photo set aside (`collection_aside`) keeps its position (the place "Zurücklegen" returns to)
//! and is shown as the last group ([`Group::Aside`]), ordered by that position.
//!
//! The one writer of these three tables and of `position` besides adding photos (they go to the end) and the Lightroom
//! import. Every ordering writes the mark `collection_own_sequence` (the Lightroom import keeps its hands off such a
//! collection afterwards). All changes are computed on a [`State`] without the database ([`plan_place`], [`plan_chapter`]
//! …, where the logic and its tests are); a block moves between its new neighbours (fractions), every other row keeps
//! its value. Only when there is no room left (distance below [`MIN_GAP`]) or old data holds equal positions, the whole
//! axis (photos and chapters together) is spread out to 1.0, 2.0, … keeping order and membership.
//!
//! The sequence is stored forward; a view turned round by the arrow shows it mirrored. What the user sees counts: in the
//! turned view "chapter here" on photo F puts a heading directly above F, the chapter being F and what the view shows
//! below it up to the next heading. As chapters are runs of the forward sequence this splits the group of F behind F
//! ([`plan_chapter_ending_at`]: the part up to F is the new chapter, the part behind F keeps the name) and "dissolve"
//! joins a chapter to the group above it in the view ([`plan_dissolve_into_next`]). The app picks the forward or the
//! mirrored writer in one place (`grid_chapter_ui.rs`).
//!
//! Every writer returns the old [`State`] (`None`: nothing changed); [`restore`] writes it back exactly (⌘Z).

use std::collections::HashSet;

use rusqlite::{params, OptionalExtension};

use crate::db::Db;

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Smallest distance between two neighbouring positions before the axis is spread out again.
const MIN_GAP: f64 = 1e-6;

/// Why photos cannot be ordered in this collection (shown as it is; translated in the app).
pub const NOT_ORDERABLE: &str = "Die Reihenfolge dieser Sammlung lässt sich hier nicht ändern.";

/// A chapter: a mark on the axis with a title (may be empty).
#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub id: i64,
    pub position: f64,
    pub title: String,
}

/// The whole sequence of a collection: its photos with position and "set aside", and its chapters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// (image, position, aside), by position then image
    pub photos: Vec<(i64, f64, bool)>,
    /// by position then id
    pub chapters: Vec<Chapter>,
    /// the collection carries the mark `collection_own_sequence` (it was ordered here)
    pub marked: bool,
}

/// A group of the shown sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    /// the photos before the first chapter
    Lead,
    Chapter(i64),
    /// photos set aside
    Aside,
}

/// A place: in group `group` in front of the photo `before` of that group (`None`: at the end of the group).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub group: Group,
    pub before: Option<i64>,
}

impl State {
    fn sort(&mut self) {
        self.photos.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        self.chapters.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.id.cmp(&b.id)));
    }

    /// The group of a photo.
    pub fn group_of(&self, image: i64) -> Option<Group> {
        let (_, pos, aside) = *self.photos.iter().find(|p| p.0 == image)?;
        Some(if aside { Group::Aside } else { self.chapter_group(pos) })
    }

    /// The group of a photo that is not aside at `pos`.
    fn chapter_group(&self, pos: f64) -> Group {
        self.chapters.iter().rev().find(|c| c.position <= pos).map_or(Group::Lead, |c| Group::Chapter(c.id))
    }

    /// The groups in the order shown with their photos: the lead (only when it has photos), the chapters (also empty
    /// ones), the photos set aside (only when there are any).
    pub fn groups(&self) -> Vec<(Group, Vec<i64>)> {
        let mut out: Vec<(Group, Vec<i64>)> = vec![(Group::Lead, Vec::new())];
        out.extend(self.chapters.iter().map(|c| (Group::Chapter(c.id), Vec::new())));
        out.push((Group::Aside, Vec::new()));
        for &(image, pos, aside) in &self.photos {
            let g = if aside { Group::Aside } else { self.chapter_group(pos) };
            if let Some(slot) = out.iter_mut().find(|(k, _)| *k == g) {
                slot.1.push(image);
            }
        }
        out.retain(|(g, v)| !v.is_empty() || matches!(g, Group::Chapter(_)));
        out
    }

    /// The chapters whose stretch of the axis holds a photo, set aside or not. A chapter with photos set aside only has no
    /// heading in the grid, but it stays: "Zurücklegen" fills it again.
    pub fn occupied_chapters(&self) -> HashSet<i64> {
        self.photos.iter().filter_map(|p| if let Group::Chapter(id) = self.chapter_group(p.1) { Some(id) } else { None }).collect()
    }

    /// Does the collection have chapters or photos set aside (then the sequence has groups)?
    pub fn has_groups(&self) -> bool {
        !self.chapters.is_empty() || self.photos.iter().any(|p| p.2)
    }

    /// The images in the order shown: the groups one after the other.
    pub fn shown_order(&self) -> Vec<i64> {
        self.groups().into_iter().flat_map(|g| g.1).collect()
    }
}

/// Items of the axis in canonical order: by position, a chapter before a photo of the same position.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Photo(i64),
    Chapter(i64),
}

fn axis(state: &State) -> Vec<(f64, Item)> {
    let mut v: Vec<(f64, u8, i64, Item)> = state.chapters.iter().map(|c| (c.position, 0, c.id, Item::Chapter(c.id))).collect();
    v.extend(state.photos.iter().map(|p| (p.1, 1, p.0, Item::Photo(p.0))));
    v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    v.into_iter().map(|x| (x.0, x.3)).collect()
}

/// The photos' positions are all different (the fractions between neighbours are unambiguous).
fn strict(state: &State) -> bool {
    state.photos.windows(2).all(|w| w[0].1 < w[1].1)
}

/// `state` with the axis spread out: the items in `list` order get 1.0, 2.0, …
fn spread(state: &State, list: &[Item], aside_of_moved: Option<(&HashSet<i64>, bool)>) -> State {
    let mut out = state.clone();
    for (i, item) in list.iter().enumerate() {
        let v = (i + 1) as f64;
        match *item {
            Item::Photo(b) => {
                if let Some(p) = out.photos.iter_mut().find(|p| p.0 == b) {
                    p.1 = v;
                    if let Some((moved, aside)) = aside_of_moved {
                        if moved.contains(&b) {
                            p.2 = aside;
                        }
                    }
                }
            }
            Item::Chapter(c) => {
                if let Some(ch) = out.chapters.iter_mut().find(|x| x.id == c) {
                    ch.position = v;
                }
            }
        }
    }
    out.sort();
    out
}

/// The sequence after `block` moved to `place`; `None` when nothing would change (also an unknown target, a target
/// photo that is not in the group or is part of the block). The block keeps its relative order. Moving out of the group
/// Aside brings the photos back. Moving into it sets them aside: a photo that was not aside keeps its position like
/// [`set_aside`] does (the place "Zurücklegen" returns to), only photos already aside are ordered among themselves.
pub fn plan_place(state: &State, block: &[i64], place: &Place) -> Option<State> {
    let to_aside = place.group == Group::Aside;
    let wanted: HashSet<i64> = block.iter().copied().collect();
    if !state.photos.iter().any(|p| wanted.contains(&p.0)) {
        return None;
    }
    // the photos that get a new position
    let moved: Vec<(i64, f64, bool)> = state.photos.iter().copied().filter(|p| wanted.contains(&p.0) && (!to_aside || p.2)).collect();
    let moving: HashSet<i64> = moved.iter().map(|p| p.0).collect();
    let rest: Vec<(i64, f64, bool)> = state.photos.iter().copied().filter(|p| !wanted.contains(&p.0)).collect();
    let mut chapters = state.chapters.clone();
    chapters.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.id.cmp(&b.id)));
    // bounds of the group on the axis (the lower one is included, the upper one is the next chapter)
    let (lo_bound, hi_bound) = match place.group {
        Group::Lead => (None, chapters.first().map(|c| c.position)),
        Group::Chapter(id) => {
            let k = chapters.iter().position(|c| c.id == id)?;
            (Some(chapters[k].position), chapters.get(k + 1).map(|c| c.position))
        }
        Group::Aside => (None, None),
    };
    let in_group = |p: &&(i64, f64, bool)| if to_aside { p.2 } else { !p.2 && state.chapter_group(p.1) == place.group };
    let group: Vec<(i64, f64, bool)> = rest.iter().filter(in_group).copied().collect();
    let (lo, hi) = match place.before {
        Some(x) => {
            let k = group.iter().position(|p| p.0 == x)?;
            (k.checked_sub(1).map(|k| group[k].1).or(lo_bound), Some(group[k].1))
        }
        None => (group.last().map(|p| p.1).or(lo_bound), hi_bound),
    };
    // where the block stands in the order of the whole axis, for the spread
    let order_of = |before: Option<i64>| -> Vec<Item> {
        let mut list: Vec<Item> = axis(state).into_iter().map(|x| x.1).filter(|i| !matches!(i, Item::Photo(b) if moving.contains(b))).collect();
        let at = match before {
            Some(x) => list.iter().position(|i| *i == Item::Photo(x)).unwrap_or(list.len()),
            None => match place.group {
                Group::Lead => list.iter().position(|i| matches!(i, Item::Chapter(_))).unwrap_or(list.len()),
                Group::Chapter(id) => {
                    let k = list.iter().position(|i| *i == Item::Chapter(id)).unwrap_or(0);
                    list.iter().skip(k + 1).position(|i| matches!(i, Item::Chapter(_))).map_or(list.len(), |n| k + 1 + n)
                }
                Group::Aside => list.iter().rposition(|i| matches!(i, Item::Photo(b) if state.photos.iter().any(|p| p.0 == *b && p.2))).map_or(list.len(), |k| k + 1),
            },
        };
        let moved_items: Vec<Item> = moved.iter().map(|p| Item::Photo(p.0)).collect();
        list.splice(at..at, moved_items);
        list
    };
    let m = moved.len();
    let positions: Option<Vec<f64>> = if moved.is_empty() {
        Some(Vec::new())
    } else if !strict(state) {
        None
    } else {
        match (lo, hi) {
            (Some(a), Some(b)) => {
                let step = (b - a) / (m as f64 + 1.0);
                (step >= MIN_GAP).then(|| (1..=m).map(|i| a + step * i as f64).collect())
            }
            (Some(a), None) => Some((1..=m).map(|i| a + i as f64).collect()),
            (None, Some(b)) => Some((0..m).map(|i| b - (m - i) as f64).collect()),
            (None, None) => Some((1..=m).map(|i| i as f64).collect()),
        }
    };
    let ids: HashSet<i64> = wanted.clone();
    let mut next = match positions {
        Some(pos) => {
            let mut out = state.clone();
            for p in out.photos.iter_mut().filter(|p| wanted.contains(&p.0)) {
                p.2 = to_aside;
                if let Some(k) = moved.iter().position(|m| m.0 == p.0) {
                    p.1 = pos[k];
                }
            }
            out.sort();
            out
        }
        None => spread(state, &order_of(place.before), Some((&ids, to_aside))),
    };
    next.sort();
    // a chapter the move left without any photo goes: nothing could fill it again (⌘Z brings it back with the rest of
    // the state). One that still holds photos set aside stays, as after [`set_aside`]: "Zurücklegen" fills it again.
    let (was, is) = (state.occupied_chapters(), next.occupied_chapters());
    next.chapters.retain(|c| is.contains(&c.id) || !was.contains(&c.id));
    let mut old = state.clone();
    old.sort();
    // the same groups in the same order: nothing to write (also where old data with equal positions would be spread)
    (next != old && next.groups() != old.groups()).then_some(next)
}

/// The sequence with a new chapter (`id`) beginning in front of the photo `before`; `None` when a chapter begins there
/// already, the photo is aside or unknown.
pub fn plan_chapter(state: &State, before: i64, id: i64) -> Option<State> {
    let (_, pos, aside) = *state.photos.iter().find(|p| p.0 == before)?;
    if aside {
        return None;
    }
    let list: Vec<Item> = axis(state).into_iter().map(|x| x.1).collect();
    let at = list.iter().position(|i| *i == Item::Photo(before))?;
    // the item in front of it that is not a photo set aside
    let prev = list[..at].iter().rev().find(|i| !matches!(i, Item::Photo(b) if state.photos.iter().any(|p| p.0 == *b && p.2)));
    let prev_photo = match prev {
        Some(Item::Chapter(_)) => return None,
        Some(Item::Photo(b)) => state.photos.iter().find(|p| p.0 == *b).map(|p| p.1),
        None => None,
    };
    let mut out = state.clone();
    let place = match prev_photo {
        None => Some(pos - 1.0),
        Some(q) if strict(state) && pos - q >= 2.0 * MIN_GAP => Some((q + pos) / 2.0),
        Some(_) => None,
    };
    match place {
        Some(position) => out.chapters.push(Chapter { id, position, title: String::new() }),
        None => {
            // no room: the axis is spread out with the chapter in front of the photo
            let mut with = state.clone();
            with.chapters.push(Chapter { id, position: 0.0, title: String::new() });
            let mut list = list;
            list.insert(at, Item::Chapter(id));
            out = spread(&with, &list, None);
        }
    }
    out.sort();
    Some(out)
}

/// The sequence with a chapter that ENDS with the photo `last` (the turned view: a heading directly above `last`).
/// The group of `last` is split behind it: the part up to `last` is the new chapter (empty title, the returned ID),
/// the part behind it keeps the group's name (in the lead it becomes a chapter without a title, as the lead can only
/// come first). `None` when the view shows a heading above `last` already (nothing behind it in its chapter), the photo
/// is aside or unknown. `ids`: two unused chapter IDs.
pub fn plan_chapter_ending_at(state: &State, last: i64, ids: [i64; 2]) -> Option<(State, i64)> {
    let group = state.group_of(last)?;
    if group == Group::Aside {
        return None;
    }
    let members = state.groups().into_iter().find(|(g, _)| *g == group)?.1;
    let at = members.iter().position(|b| *b == last)?;
    let next = members.get(at + 1).copied();
    match group {
        Group::Chapter(x) => {
            let mut out = plan_chapter(state, next?, ids[0])?;
            // the part behind `last` is the new mark and takes the name, the old mark (up to `last`) starts afresh
            let title = std::mem::take(&mut out.chapters.iter_mut().find(|c| c.id == x)?.title);
            out.chapters.iter_mut().find(|c| c.id == ids[0])?.title = title;
            Some((out, x))
        }
        _ => {
            let mut out = plan_chapter(state, members[0], ids[0])?;
            if let Some(n) = next {
                out = plan_chapter(&out, n, ids[1])?;
            }
            Some((out, ids[0]))
        }
    }
}

/// The sequence with the chapter `chapter` dissolved INTO THE NEXT one (the turned view: the group above it in the view):
/// the next chapter begins where this one did and keeps its title. The last chapter has no next one: it is dissolved as
/// usual (its photos join the chapter before it). `None` for an unknown chapter.
pub fn plan_dissolve_into_next(state: &State, chapter: i64) -> Option<State> {
    let mut out = state.clone();
    out.sort();
    let k = out.chapters.iter().position(|c| c.id == chapter)?;
    let position = out.chapters.remove(k).position;
    if let Some(next) = out.chapters.get_mut(k) {
        next.position = position;
    }
    Some(out)
}

/// The sequence with the chapter `chapter` moved in front of the chapter `before` (`None`: behind the last one). The
/// chapter moves as a whole: its mark and every photo up to the next mark, those set aside included (so "Zurücklegen"
/// still returns to the same place). The lead stays first. `None` for an unknown chapter, an unknown target, the chapter
/// itself as target, or when the order would not change. The axis is spread out (order and membership kept).
pub fn plan_move_chapter(state: &State, chapter: i64, before: Option<i64>) -> Option<State> {
    let mut sorted = state.clone();
    sorted.sort();
    if !sorted.chapters.iter().any(|c| c.id == chapter) || before == Some(chapter) || before.is_some_and(|b| !sorted.chapters.iter().any(|c| c.id == b)) {
        return None;
    }
    // the axis cut into segments: the lead, then one per chapter (mark and the photos behind it)
    let mut segments: Vec<(Option<i64>, Vec<Item>)> = vec![(None, Vec::new())];
    for (_, item) in axis(&sorted) {
        match item {
            Item::Chapter(id) => segments.push((Some(id), vec![item])),
            Item::Photo(_) => segments.last_mut()?.1.push(item),
        }
    }
    let from = segments.iter().position(|s| s.0 == Some(chapter))?;
    let moved = segments.remove(from);
    let at = match before {
        Some(b) => segments.iter().position(|s| s.0 == Some(b))?,
        None => segments.len(),
    };
    segments.insert(at, moved);
    let list: Vec<Item> = segments.into_iter().flat_map(|s| s.1).collect();
    let next = spread(&sorted, &list, None);
    (next.groups() != sorted.groups() || next.photos.iter().zip(&sorted.photos).any(|(a, b)| a.0 != b.0)).then_some(next)
}

/// Why a collection cannot be ordered, or `Ok`.
fn check_orderable(db: &Db, collection: i64) -> R<()> {
    let row: Option<(i64, Option<String>)> = db.conn.query_row("SELECT kind, rules FROM collection WHERE id=?1", [collection], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(f)?;
    let orderable = match &row {
        Some((kind, rules)) => matches!(kind, 0 | 3) && rules.as_deref() != Some(crate::apple_photos::COLLECTION_MARKER),
        None => false,
    };
    if orderable {
        Ok(())
    } else {
        Err(NOT_ORDERABLE.into())
    }
}

fn has_table(c: &rusqlite::Connection, name: &str) -> bool {
    c.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [name], |r| r.get(0)).unwrap_or(false)
}

/// The photos of a collection with their positions, in the order of the axis (position, then ID), without groups.
pub fn order(db: &Db, collection: i64) -> R<Vec<(i64, f64)>> {
    Ok(state(db, collection)?.photos.into_iter().map(|p| (p.0, p.1)).collect())
}

/// The sequence of a collection. A table that is missing (a library of an older version) counts as empty.
pub fn state(db: &Db, collection: i64) -> R<State> {
    state_in(&db.conn, collection).map_err(f)
}

fn state_in(c: &rusqlite::Connection, collection: i64) -> rusqlite::Result<State> {
    let mut photos = Vec::new();
    let aside: HashSet<i64> = if has_table(c, "collection_aside") {
        let mut st = c.prepare("SELECT image FROM collection_aside WHERE collection=?1")?;
        let rows = st.query_map([collection], |r| r.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    } else {
        HashSet::new()
    };
    {
        let mut st = c.prepare("SELECT image, position FROM collection_image WHERE collection=?1")?;
        let rows = st.query_map([collection], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<f64>>(1)?.unwrap_or(0.0))))?;
        for row in rows {
            let (image, position) = row?;
            photos.push((image, position, aside.contains(&image)));
        }
    }
    let mut chapters = Vec::new();
    if has_table(c, "collection_chapter") {
        let mut st = c.prepare("SELECT id, position, title FROM collection_chapter WHERE collection=?1")?;
        let rows = st.query_map([collection], |r| Ok(Chapter { id: r.get(0)?, position: r.get(1)?, title: r.get(2)? }))?;
        for row in rows {
            chapters.push(row?);
        }
    }
    let marked = has_table(c, "collection_own_sequence") && c.query_row("SELECT EXISTS (SELECT 1 FROM collection_own_sequence WHERE collection=?1)", [collection], |r| r.get(0))?;
    let mut s = State { photos, chapters, marked };
    s.sort();
    Ok(s)
}

/// Collections that were ordered in graineo (the Lightroom import keeps their sequence).
pub fn own_sequences(db: &Db) -> HashSet<i64> {
    own_sequences_in(&db.conn)
}

/// [`own_sequences`] inside a transaction or connection the caller holds.
pub fn own_sequences_in(c: &rusqlite::Connection) -> HashSet<i64> {
    if !has_table(c, "collection_own_sequence") {
        return HashSet::new();
    }
    let Ok(mut st) = c.prepare("SELECT collection FROM collection_own_sequence") else { return HashSet::new() };
    st.query_map([], |r| r.get::<_, i64>(0)).map(|v| v.flatten().collect()).unwrap_or_default()
}

/// Write `new` over the database state `old` (only what differs) in the open transaction.
fn write_state(tx: &rusqlite::Connection, collection: i64, old: &State, new: &State) -> rusqlite::Result<()> {
    for &(image, position, aside) in &new.photos {
        let was = old.photos.iter().find(|p| p.0 == image);
        if was.map(|p| p.1) != Some(position) {
            tx.execute("UPDATE collection_image SET position=?3 WHERE collection=?1 AND image=?2", params![collection, image, position])?;
        }
        if was.map(|p| p.2) != Some(aside) {
            if aside {
                tx.execute("INSERT OR IGNORE INTO collection_aside(collection, image) VALUES(?1, ?2)", params![collection, image])?;
            } else {
                tx.execute("DELETE FROM collection_aside WHERE collection=?1 AND image=?2", params![collection, image])?;
            }
        }
    }
    for c in &old.chapters {
        if !new.chapters.iter().any(|n| n.id == c.id) {
            tx.execute("DELETE FROM collection_chapter WHERE id=?1", [c.id])?;
        }
    }
    for c in &new.chapters {
        match old.chapters.iter().find(|o| o.id == c.id) {
            Some(o) if o == c => {}
            Some(_) => {
                tx.execute("UPDATE collection_chapter SET position=?2, title=?3 WHERE id=?1", params![c.id, c.position, c.title])?;
            }
            None => {
                tx.execute("INSERT INTO collection_chapter(id, collection, position, title) VALUES(?1, ?2, ?3, ?4)", params![c.id, collection, c.position, c.title])?;
            }
        }
    }
    // the places kept for photos that left the library stay where they are on the axis (`crate::collection_keep`)
    let mut moved: Vec<(f64, f64)> = new.photos.iter().filter_map(|n| old.photos.iter().find(|o| o.0 == n.0).map(|o| (o.1, n.1))).collect();
    moved.extend(new.chapters.iter().filter_map(|n| old.chapters.iter().find(|o| o.id == n.id).map(|o| (o.position, n.position))));
    if moved.iter().any(|m| m.0 != m.1) {
        crate::collection_keep::follow(tx, collection, &moved)?;
    }
    Ok(())
}

/// Computes the new state from the old one, writes it and marks the collection as ordered here; returns the old state.
fn change(db: &Db, collection: i64, plan: impl FnOnce(&State, &rusqlite::Connection) -> rusqlite::Result<Option<State>>) -> R<Option<State>> {
    check_orderable(db, collection)?;
    let tx = db.conn.unchecked_transaction().map_err(f)?;
    let old = state_in(&tx, collection).map_err(f)?;
    let Some(new) = plan(&old, &tx).map_err(f)? else { return Ok(None) };
    write_state(&tx, collection, &old, &new).map_err(f)?;
    tx.execute("INSERT OR IGNORE INTO collection_own_sequence(collection, since) VALUES(?1, strftime('%s','now'))", [collection]).map_err(f)?;
    tx.commit().map_err(f)?;
    Ok(Some(old))
}

/// Move `block` to `place`. Returns the old state for [`restore`]; `None` when nothing changed.
pub fn place_block(db: &Db, collection: i64, block: &[i64], place: &Place) -> R<Option<State>> {
    change(db, collection, |old, _| Ok(plan_place(old, block, place)))
}

/// Move `block` in front of the photo `before` (`None`: to the end of the lead / the last main group), in the group of
/// that photo. Kept for callers that think in photos, not in places.
pub fn move_block(db: &Db, collection: i64, block: &[i64], before: Option<i64>) -> R<Option<State>> {
    change(db, collection, |old, _| {
        let group = match before {
            Some(x) => old.group_of(x),
            None => Some(old.chapters.last().map_or(Group::Lead, |c| Group::Chapter(c.id))),
        };
        Ok(group.and_then(|group| plan_place(old, block, &Place { group, before })))
    })
}

/// The first of `n` fresh chapter IDs: above every ID in the table and above every one ever handed out (the highest is
/// kept in `info`). A chapter that is dissolved and comes back with ⌘Z keeps its ID, so no other chapter may be given
/// it meanwhile (`MAX(id) + 1` alone would give a deleted highest one again).
fn fresh_chapter_ids(c: &rusqlite::Connection, n: i64) -> rusqlite::Result<i64> {
    let high: i64 = c.query_row("SELECT COALESCE(MAX(id), 0) FROM collection_chapter", [], |r| r.get(0))?;
    let given: i64 = c.query_row("SELECT value FROM info WHERE name = 'chapter_id_high'", [], |r| r.get::<_, String>(0)).optional()?.and_then(|v| v.parse().ok()).unwrap_or(0);
    let first = high.max(given) + 1;
    c.execute("INSERT INTO info(name, value) VALUES('chapter_id_high', ?1) ON CONFLICT(name) DO UPDATE SET value = excluded.value", [(first + n - 1).to_string()])?;
    Ok(first)
}

/// A chapter begins in front of `before`. Returns the old state and the new chapter's ID.
pub fn begin_chapter(db: &Db, collection: i64, before: i64) -> R<Option<(State, i64)>> {
    let mut made = 0;
    let old = change(db, collection, |old, c| {
        let id = fresh_chapter_ids(c, 1)?;
        made = id;
        Ok(plan_chapter(old, before, id))
    })?;
    Ok(old.map(|o| (o, made)))
}

/// A chapter ending with `last` (the turned view, see [`plan_chapter_ending_at`]). Returns the old state and the ID of
/// the new chapter (the one up to `last`, to be named).
pub fn begin_chapter_ending_at(db: &Db, collection: i64, last: i64) -> R<Option<(State, i64)>> {
    let mut edit = 0;
    let old = change(db, collection, |old, c| {
        let id = fresh_chapter_ids(c, 2)?;
        Ok(plan_chapter_ending_at(old, last, [id, id + 1]).map(|(s, e)| {
            edit = e;
            s
        }))
    })?;
    Ok(old.map(|o| (o, edit)))
}

/// Move a chapter (mark and photos) in front of the chapter `before` (`None`: to the end), see [`plan_move_chapter`].
pub fn move_chapter(db: &Db, collection: i64, chapter: i64, before: Option<i64>) -> R<Option<State>> {
    change(db, collection, |old, _| Ok(plan_move_chapter(old, chapter, before)))
}

/// Dissolve a chapter into the next one (the turned view, see [`plan_dissolve_into_next`]).
pub fn dissolve_chapter_into_next(db: &Db, collection: i64, chapter: i64) -> R<Option<State>> {
    change(db, collection, |old, _| Ok(plan_dissolve_into_next(old, chapter)))
}

/// Give a chapter a title.
pub fn rename_chapter(db: &Db, collection: i64, chapter: i64, title: &str) -> R<Option<State>> {
    change(db, collection, |old, _| {
        let mut new = old.clone();
        let Some(c) = new.chapters.iter_mut().find(|c| c.id == chapter) else { return Ok(None) };
        if c.title == title {
            return Ok(None);
        }
        c.title = title.to_string();
        Ok(Some(new))
    })
}

/// Dissolve a chapter: its photos belong to the chapter before it (nothing is moved).
pub fn dissolve_chapter(db: &Db, collection: i64, chapter: i64) -> R<Option<State>> {
    change(db, collection, |old, _| {
        let mut new = old.clone();
        new.chapters.retain(|c| c.id != chapter);
        Ok((new.chapters.len() != old.chapters.len()).then_some(new))
    })
}

/// Set photos aside (`true`) or bring them back (`false`). They keep their position: "back" is the place they came from.
pub fn set_aside(db: &Db, collection: i64, images: &[i64], aside: bool) -> R<Option<State>> {
    change(db, collection, |old, _| {
        let wanted: HashSet<i64> = images.iter().copied().collect();
        let mut new = old.clone();
        for p in new.photos.iter_mut().filter(|p| wanted.contains(&p.0)) {
            p.2 = aside;
        }
        Ok((new != *old).then_some(new))
    })
}

/// Write a state back exactly as a writer returned it (⌘Z): positions, chapters and photos set aside of the photos it
/// holds. Photos added since keep what they have. The mark `collection_own_sequence` goes when the step taken back
/// was the one that set it (the Lightroom import may order the collection again).
pub fn restore(db: &Db, collection: i64, before: &State) -> R<()> {
    let tx = db.conn.unchecked_transaction().map_err(f)?;
    let now = state_in(&tx, collection).map_err(f)?;
    let mut target = before.clone();
    // photos that left the collection since are not written (the rows are gone)
    target.photos.retain(|p| now.photos.iter().any(|n| n.0 == p.0));
    write_state(&tx, collection, &now, &target).map_err(f)?;
    if now.marked && !before.marked {
        tx.execute("DELETE FROM collection_own_sequence WHERE collection=?1", [collection]).map_err(f)?;
    }
    tx.commit().map_err(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A collection of the given photos in this order (positions 1, 2, 3 …), no chapters, nothing aside.
    fn seq(ids: &[i64]) -> State {
        State { photos: ids.iter().enumerate().map(|(i, &b)| (b, (i + 1) as f64, false)).collect(), ..State::default() }
    }

    /// `seq` with chapters beginning in front of the photos (ID = 100 + index).
    fn with_chapters(ids: &[i64], starts: &[i64]) -> State {
        let mut s = seq(ids);
        for (k, b) in starts.iter().enumerate() {
            s = plan_chapter(&s, *b, 100 + k as i64).unwrap();
        }
        s
    }

    fn lead(before: Option<i64>) -> Place {
        Place { group: Group::Lead, before }
    }

    fn shown(s: &State) -> Vec<i64> {
        s.shown_order()
    }

    #[test]
    fn a_chapter_moves_with_its_photos_and_keeps_the_lead() {
        // 1 | A: 2 3 | B: 4 5 | C: 6 (chapters 100, 101, 102 in front of 2, 4, 6), 5 aside
        let mut s = with_chapters(&[1, 2, 3, 4, 5, 6], &[2, 4, 6]);
        s.photos.iter_mut().find(|p| p.0 == 5).unwrap().2 = true;
        let order = |s: &State| s.groups().into_iter().map(|(g, v)| (g, v)).collect::<Vec<_>>();
        // C in front of A
        let n = plan_move_chapter(&s, 102, Some(100)).unwrap();
        assert_eq!(n.chapters.iter().map(|c| c.id).collect::<Vec<_>>(), vec![102, 100, 101]);
        assert_eq!(n.shown_order(), vec![1, 6, 2, 3, 4, 5]);
        // A to the end
        let n = plan_move_chapter(&s, 100, None).unwrap();
        assert_eq!(n.chapters.iter().map(|c| c.id).collect::<Vec<_>>(), vec![101, 102, 100]);
        assert_eq!(n.shown_order(), vec![1, 4, 6, 2, 3, 5]);
        // the photo set aside keeps its place: put back it returns into B, wherever B stands now
        let back = library_set_aside_back(&n, 5);
        assert_eq!(back.group_of(5), Some(Group::Chapter(101)));
        // no change: onto itself, in front of the next one, to the end from the end, unknown ids
        assert!(plan_move_chapter(&s, 100, Some(100)).is_none());
        assert!(plan_move_chapter(&s, 100, Some(101)).is_none());
        assert!(plan_move_chapter(&s, 102, None).is_none());
        assert!(plan_move_chapter(&s, 999, None).is_none());
        assert!(plan_move_chapter(&s, 100, Some(999)).is_none());
        // the lead and the chapters keep their photos together
        assert_eq!(order(&plan_move_chapter(&s, 101, Some(100)).unwrap())[0].1, vec![1]);
    }

    fn library_set_aside_back(s: &State, image: i64) -> State {
        let mut n = s.clone();
        n.photos.iter_mut().find(|p| p.0 == image).unwrap().2 = false;
        n
    }

    #[test]
    fn a_chapter_emptied_by_a_move_goes() {
        // 1 2 | 3 | 4 5 (chapters 100 before 3, 101 before 4)
        let s = with_chapters(&[1, 2, 3, 4, 5], &[3, 4]);
        let n = plan_place(&s, &[3], &lead(None)).unwrap();
        assert_eq!(n.chapters.iter().map(|c| c.id).collect::<Vec<_>>(), vec![101]);
        assert_eq!(n.groups().len(), 2);
        // a chapter that keeps a photo stays
        let n = plan_place(&s, &[4], &lead(None)).unwrap();
        assert_eq!(n.chapters.len(), 2);
    }

    #[test]
    fn single_photo_moves_forward_and_back() {
        let s = seq(&[1, 2, 3, 4, 5]);
        let n = plan_place(&s, &[4], &lead(Some(2))).unwrap();
        assert_eq!(shown(&n), vec![1, 4, 2, 3, 5]);
        assert_eq!(n.photos.iter().filter(|p| !s.photos.contains(p)).count(), 1, "only the moved row changes");
        assert_eq!(shown(&plan_place(&s, &[2], &lead(Some(5))).unwrap()), vec![1, 3, 4, 2, 5]);
    }

    #[test]
    fn start_and_end() {
        let s = seq(&[1, 2, 3]);
        assert_eq!(shown(&plan_place(&s, &[3], &lead(Some(1))).unwrap()), vec![3, 1, 2]);
        assert_eq!(shown(&plan_place(&s, &[1], &lead(None)).unwrap()), vec![2, 3, 1]);
        let n = plan_place(&s, &[3], &lead(Some(1))).unwrap();
        assert!(n.photos.iter().find(|p| p.0 == 3).unwrap().1 < 1.0, "in front of the first: below its position");
    }

    #[test]
    fn scattered_block_keeps_its_relative_order() {
        let s = seq(&[1, 2, 3, 4, 5, 6]);
        assert_eq!(shown(&plan_place(&s, &[5, 2], &lead(Some(4))).unwrap()), vec![1, 3, 2, 5, 4, 6]);
        assert_eq!(shown(&plan_place(&s, &[6, 1], &lead(None)).unwrap()), vec![2, 3, 4, 5, 1, 6]);
    }

    #[test]
    fn nothing_changes_on_the_own_place() {
        let s = seq(&[1, 2, 3, 4]);
        assert!(plan_place(&s, &[2], &lead(Some(3))).is_none(), "behind itself = in front of the next");
        assert!(plan_place(&s, &[2, 3], &lead(Some(4))).is_none());
        assert!(plan_place(&s, &[4], &lead(None)).is_none());
        assert!(plan_place(&s, &[1], &lead(Some(1))).is_none(), "target inside the block");
        assert!(plan_place(&s, &[9], &lead(Some(1))).is_none(), "photo not in the collection");
        assert!(plan_place(&s, &[2], &lead(Some(9))).is_none(), "target not in the collection");
        assert!(plan_place(&s, &[2], &Place { group: Group::Chapter(7), before: None }).is_none(), "unknown chapter");
    }

    #[test]
    fn equal_positions_of_old_data_are_spread_out() {
        let s = State { photos: vec![(1, 1.0, false), (2, 1.0, false), (3, 1.0, false), (4, 2.0, false)], ..State::default() };
        let n = plan_place(&s, &[4], &lead(Some(1))).unwrap();
        assert_eq!(shown(&n), vec![4, 1, 2, 3]);
        assert!(n.photos.iter().all(|x| x.1.fract() == 0.0), "{n:?}");
    }

    #[test]
    fn exhausted_gap_spreads_the_whole_axis() {
        let s = State { photos: vec![(1, 1.0, false), (2, 1.0 + 1e-9, false), (3, 2.0, false)], ..State::default() };
        let n = plan_place(&s, &[3], &lead(Some(2))).unwrap();
        assert_eq!(shown(&n), vec![1, 3, 2]);
        // repeated moves between the same two neighbours end in a spread, never in equal values
        let mut s = seq(&[1, 2, 3]);
        for _ in 0..60 {
            for (block, before) in [(3, 2), (2, 3)] {
                if let Some(n) = plan_place(&s, &[block], &lead(Some(before))) {
                    s = n;
                }
                assert!(strict(&s), "{s:?}");
            }
        }
    }

    #[test]
    fn chapters_group_the_photos() {
        // 1 2 | 3 4 5 | 6
        let s = with_chapters(&[1, 2, 3, 4, 5, 6], &[3, 6]);
        let g = s.groups();
        assert_eq!(g, vec![(Group::Lead, vec![1, 2]), (Group::Chapter(100), vec![3, 4, 5]), (Group::Chapter(101), vec![6])]);
        assert_eq!(s.group_of(4), Some(Group::Chapter(100)));
        // a chapter in front of the very first photo: no lead
        let s = with_chapters(&[1, 2, 3], &[1]);
        assert_eq!(s.groups(), vec![(Group::Chapter(100), vec![1, 2, 3])]);
        // not offered where one begins already
        let s = with_chapters(&[1, 2, 3], &[2]);
        assert!(plan_chapter(&s, 2, 5).is_none());
        assert!(plan_chapter(&s, 9, 5).is_none());
    }

    #[test]
    fn a_block_goes_to_the_start_and_the_end_of_a_chapter() {
        let s = with_chapters(&[1, 2, 3, 4, 5, 6], &[3, 6]);
        // 6 to the start of chapter 100 (in front of 3): it leaves chapter 101, which goes with it
        let n = plan_place(&s, &[6], &Place { group: Group::Chapter(100), before: Some(3) }).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![1, 2]), (Group::Chapter(100), vec![6, 3, 4, 5])]);
        // 1 to the end of chapter 100: behind 5, before the next chapter
        let n = plan_place(&s, &[1], &Place { group: Group::Chapter(100), before: None }).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![2]), (Group::Chapter(100), vec![3, 4, 5, 1]), (Group::Chapter(101), vec![6])]);
        // 4 to the end of the lead: in front of the first chapter
        let n = plan_place(&s, &[4], &lead(None)).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![1, 2, 4]), (Group::Chapter(100), vec![3, 5]), (Group::Chapter(101), vec![6])]);
        // to the end of the last chapter
        let n = plan_place(&s, &[2], &Place { group: Group::Chapter(101), before: None }).unwrap();
        assert_eq!(n.groups().last().unwrap(), &(Group::Chapter(101), vec![6, 2]));
        // to the start of the first chapter when the lead is empty
        let s = with_chapters(&[1, 2, 3], &[2]);
        let n = plan_place(&s, &[3], &lead(None)).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![1, 3]), (Group::Chapter(100), vec![2])]);
    }

    #[test]
    fn a_block_over_several_groups_is_gathered() {
        let s = with_chapters(&[1, 2, 3, 4, 5, 6], &[3, 5]);
        let n = plan_place(&s, &[1, 4, 6], &Place { group: Group::Chapter(100), before: Some(3) }).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![2]), (Group::Chapter(100), vec![1, 4, 6, 3]), (Group::Chapter(101), vec![5])]);
    }

    #[test]
    fn aside_in_and_out() {
        let s = with_chapters(&[1, 2, 3, 4, 5], &[3]);
        // into the group: set aside, shown last
        let n = plan_place(&s, &[2], &Place { group: Group::Aside, before: None }).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![1]), (Group::Chapter(100), vec![3, 4, 5]), (Group::Aside, vec![2])]);
        assert!(n.has_groups());
        // a second one dropped in front of it keeps its own place on the axis, so it stands behind
        let n2 = plan_place(&n, &[5], &Place { group: Group::Aside, before: Some(2) }).unwrap();
        assert_eq!(n2.groups().last().unwrap(), &(Group::Aside, vec![2, 5]));
        assert_eq!(n2.photos.iter().find(|p| p.0 == 5).unwrap().1, s.photos.iter().find(|p| p.0 == 5).unwrap().1);
        // photos already aside are ordered among themselves
        let n2b = plan_place(&n2, &[5], &Place { group: Group::Aside, before: Some(2) }).unwrap();
        assert_eq!(n2b.groups().last().unwrap(), &(Group::Aside, vec![5, 2]));
        // out of it to a place: not aside any more
        let n3 = plan_place(&n2, &[5], &Place { group: Group::Chapter(100), before: Some(4) }).unwrap();
        assert_eq!(n3.groups(), vec![(Group::Lead, vec![1]), (Group::Chapter(100), vec![3, 5, 4]), (Group::Aside, vec![2])]);
        // a target photo of another group is no target
        assert!(plan_place(&n, &[1], &Place { group: Group::Aside, before: Some(3) }).is_none());
    }

    /// Dragged or pasted into the group Aside, a photo comes back to where it was (as after "Beiseitelegen").
    #[test]
    fn placing_into_aside_keeps_the_place_to_return_to() {
        // 1 2 | 3 4 5 | 6 (chapters 100, 101), 6 aside already
        let mut s = with_chapters(&[1, 2, 3, 4, 5, 6], &[3, 6]);
        s.photos.iter_mut().find(|p| p.0 == 6).unwrap().2 = true;
        for place in [Place { group: Group::Aside, before: None }, Place { group: Group::Aside, before: Some(6) }] {
            let n = plan_place(&s, &[2, 4], &place).unwrap();
            assert_eq!(n.groups(), vec![(Group::Lead, vec![1]), (Group::Chapter(100), vec![3, 5]), (Group::Chapter(101), vec![]), (Group::Aside, vec![2, 4, 6])]);
            let positions = |st: &State| st.photos.iter().map(|p| (p.0, p.1)).collect::<Vec<_>>();
            assert_eq!(positions(&n), positions(&s), "no position changes");
            let mut back = n.clone();
            back.photos.iter_mut().for_each(|p| p.2 = p.0 == 6);
            assert_eq!(back, s, "put back: exactly the old sequence");
        }
        // a mixed block: the one that was aside moves in front of the target, the new one keeps its place
        let n = plan_place(&s, &[4], &Place { group: Group::Aside, before: None }).unwrap();
        let n = plan_place(&n, &[6, 2], &Place { group: Group::Aside, before: Some(4) }).unwrap();
        assert_eq!(n.groups().last().unwrap(), &(Group::Aside, vec![2, 6, 4]));
        assert_eq!(n.photos.iter().find(|p| p.0 == 2).unwrap().1, 2.0);
    }

    /// A chapter whose photos are all set aside stays (with either way of setting aside) and is filled again.
    #[test]
    fn a_chapter_with_only_photos_aside_stays() {
        // 1 2 | 3 | 4 5
        let s = with_chapters(&[1, 2, 3, 4, 5], &[3, 4]);
        let n = plan_place(&s, &[3], &Place { group: Group::Aside, before: None }).unwrap();
        assert_eq!(n.chapters.iter().map(|c| c.id).collect::<Vec<_>>(), vec![100, 101]);
        assert_eq!(n.groups(), vec![(Group::Lead, vec![1, 2]), (Group::Chapter(100), vec![]), (Group::Chapter(101), vec![4, 5]), (Group::Aside, vec![3])]);
        // moving the photo aside to another place empties the chapter for good: it goes
        let n2 = plan_place(&n, &[3], &lead(None)).unwrap();
        assert_eq!(n2.chapters.iter().map(|c| c.id).collect::<Vec<_>>(), vec![101]);
        // a chapter that keeps a photo aside when its last shown photo leaves stays as well
        let mut t = with_chapters(&[1, 2, 3, 4, 5], &[2, 4]);
        t.photos.iter_mut().find(|p| p.0 == 3).unwrap().2 = true;
        let n = plan_place(&t, &[2], &lead(None)).unwrap();
        assert_eq!(n.chapters.len(), 2);
        assert_eq!(n.chapter_group(n.photos.iter().find(|p| p.0 == 3).unwrap().1), Group::Chapter(100));
    }

    /// ⌘Z of the first ordering takes the mark back, ⌘Z of a later one keeps it.
    #[test]
    fn restore_takes_the_mark_back_with_the_step_that_set_it() {
        let (_d, db) = library(4);
        let first = move_block(&db, 30, &[4], Some(1)).unwrap().unwrap();
        assert!(!first.marked && state(&db, 30).unwrap().marked);
        let second = set_aside(&db, 30, &[2], true).unwrap().unwrap();
        assert!(second.marked);
        restore(&db, 30, &second).unwrap();
        assert!(own_sequences(&db).contains(&30), "the first ordering still stands");
        restore(&db, 30, &first).unwrap();
        assert!(!own_sequences(&db).contains(&30));
        assert_eq!(ids(&db, 30), vec![1, 2, 3, 4]);
        // ordered again: marked again
        move_block(&db, 30, &[4], Some(1)).unwrap().unwrap();
        assert!(own_sequences(&db).contains(&30));
    }

    #[test]
    fn setting_aside_keeps_the_place() {
        let mut s = seq(&[1, 2, 3, 4]);
        s.photos[1].2 = true;
        assert_eq!(s.shown_order(), vec![1, 3, 4, 2]);
        s.photos[1].2 = false;
        assert_eq!(s.shown_order(), vec![1, 2, 3, 4], "back at the old place");
    }

    #[test]
    fn spread_keeps_order_and_chapters() {
        // no room between 1 and 2: dropping 4 between them spreads everything, the chapter keeps its place
        let mut s = with_chapters(&[1, 2, 3, 4], &[3]);
        s.photos[1].1 = s.photos[0].1 + 1e-9;
        s.sort();
        let n = plan_place(&s, &[4], &lead(Some(2))).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![1, 4, 2]), (Group::Chapter(100), vec![3])]);
        assert!(strict(&n));
        // a chapter where the gap is gone spreads too
        let mut s = seq(&[1, 2, 3]);
        s.photos[1].1 = s.photos[0].1 + 1e-9;
        s.sort();
        let n = plan_chapter(&s, 2, 7).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![1]), (Group::Chapter(7), vec![2, 3])]);
    }

    #[test]
    fn a_chapter_in_front_of_an_aside_neighbour() {
        // 2 is aside: a chapter in front of 3 sits behind 1 (2 does not count), and 2 stays aside
        let mut s = seq(&[1, 2, 3]);
        s.photos[1].2 = true;
        let n = plan_chapter(&s, 3, 9).unwrap();
        assert_eq!(n.groups(), vec![(Group::Lead, vec![1]), (Group::Chapter(9), vec![3]), (Group::Aside, vec![2])]);
        assert!(plan_chapter(&s, 2, 9).is_none(), "an aside photo starts no chapter");
    }

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn library(n: i64) -> (Dir, Db) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!("graineo-sequence-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        std::fs::create_dir_all(&d).unwrap();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO collection(id, name, kind) VALUES(30, 'Eigene', 0), (31, 'Menge', 1), (40, 'Schnellsammlung', 3);
                 INSERT INTO collection(id, name, kind, rules) VALUES(50, 'Apple', 0, 'apple-photos');",
            )
            .unwrap();
        for i in 1..=n {
            db.conn.execute("INSERT INTO file(id, folder, name, format) VALUES(?1, 1, ?2, 'JPG')", params![i, format!("{i}.jpg")]).unwrap();
            db.conn.execute("INSERT INTO image(id, file, stars) VALUES(?1, ?1, 0)", [i]).unwrap();
            for c in [30, 31, 40, 50] {
                db.conn.execute("INSERT INTO collection_image(collection, image, position) VALUES(?1, ?2, ?2)", params![c, i]).unwrap();
            }
        }
        (Dir(d), db)
    }

    fn ids(db: &Db, c: i64) -> Vec<i64> {
        state(db, c).unwrap().shown_order()
    }

    #[test]
    fn move_and_restore_are_exact() {
        let (_d, db) = library(6);
        let before_all = state(&db, 30).unwrap();
        let old = move_block(&db, 30, &[5, 2], Some(1)).unwrap().unwrap();
        assert_eq!(ids(&db, 30), vec![2, 5, 1, 3, 4, 6]);
        restore(&db, 30, &old).unwrap();
        assert_eq!(state(&db, 30).unwrap(), before_all, "exactly the old values");
        // a spread: the old values of every changed row come back
        db.conn.execute("UPDATE collection_image SET position=1 WHERE collection=30", []).unwrap();
        let before_all = state(&db, 30).unwrap();
        let old = move_block(&db, 30, &[6], Some(2)).unwrap().unwrap();
        assert_eq!(ids(&db, 30), vec![1, 6, 2, 3, 4, 5]);
        restore(&db, 30, &old).unwrap();
        assert_eq!(state(&db, 30).unwrap(), before_all);
        // the other collections are untouched
        assert_eq!(ids(&db, 31), vec![1, 2, 3, 4, 5, 6]);
        assert!(move_block(&db, 30, &[2], Some(3)).unwrap().is_none(), "own place: nothing written");
    }

    #[test]
    fn chapters_and_aside_are_written_and_restored() {
        let (_d, db) = library(6);
        let s0 = state(&db, 30).unwrap();
        let (old, id) = begin_chapter(&db, 30, 4).unwrap().unwrap();
        assert_eq!(old, s0);
        assert_eq!(state(&db, 30).unwrap().groups(), vec![(Group::Lead, vec![1, 2, 3]), (Group::Chapter(id), vec![4, 5, 6])]);
        assert!(begin_chapter(&db, 30, 4).unwrap().is_none(), "one begins there");
        let s1 = state(&db, 30).unwrap();
        let o2 = rename_chapter(&db, 30, id, "Küste").unwrap().unwrap();
        assert_eq!(state(&db, 30).unwrap().chapters[0].title, "Küste");
        assert!(rename_chapter(&db, 30, id, "Küste").unwrap().is_none());
        assert_eq!(o2, s1);
        let o3 = set_aside(&db, 30, &[2, 5], true).unwrap().unwrap();
        assert_eq!(state(&db, 30).unwrap().groups(), vec![(Group::Lead, vec![1, 3]), (Group::Chapter(id), vec![4, 6]), (Group::Aside, vec![2, 5])]);
        let o4 = place_block(&db, 30, &[2], &Place { group: Group::Chapter(id), before: Some(6) }).unwrap().unwrap();
        assert_eq!(state(&db, 30).unwrap().groups(), vec![(Group::Lead, vec![1, 3]), (Group::Chapter(id), vec![4, 2, 6]), (Group::Aside, vec![5])]);
        // ⌘Z in reverse order
        restore(&db, 30, &o4).unwrap();
        assert_eq!(state(&db, 30).unwrap().groups().last().unwrap(), &(Group::Aside, vec![2, 5]));
        restore(&db, 30, &o3).unwrap();
        let now = state(&db, 30).unwrap();
        assert_eq!(now.photos, s1.photos, "nothing aside, positions as after the chapter");
        assert_eq!(now.chapters.len(), 1);
        let o5 = dissolve_chapter(&db, 30, id).unwrap().unwrap();
        assert_eq!(ids(&db, 30), vec![1, 2, 3, 4, 5, 6]);
        assert!(state(&db, 30).unwrap().chapters.is_empty());
        restore(&db, 30, &o5).unwrap();
        assert_eq!(state(&db, 30).unwrap().chapters.len(), 1);
        restore(&db, 30, &o2).unwrap();
        assert_eq!(own_sequences(&db), [30].into_iter().collect(), "not for collections never ordered");
        restore(&db, 30, &old).unwrap();
        assert_eq!(state(&db, 30).unwrap(), s0);
        // the mark: written by the first ordering, taken back with it
        assert!(own_sequences(&db).is_empty());
    }

    #[test]
    fn the_quick_collection_is_orderable_sets_and_apple_albums_are_not() {
        let (_d, db) = library(3);
        assert!(move_block(&db, 40, &[3], Some(1)).is_ok());
        assert_eq!(ids(&db, 40), vec![3, 1, 2]);
        assert_eq!(move_block(&db, 31, &[3], Some(1)).err().as_deref(), Some(NOT_ORDERABLE));
        assert_eq!(move_block(&db, 50, &[3], Some(1)).err().as_deref(), Some(NOT_ORDERABLE));
        assert_eq!(move_block(&db, 99, &[3], Some(1)).err().as_deref(), Some(NOT_ORDERABLE));
        assert_eq!(begin_chapter(&db, 50, 2).err().as_deref(), Some(NOT_ORDERABLE));
        assert_eq!(set_aside(&db, 31, &[1], true).err().as_deref(), Some(NOT_ORDERABLE));
        assert_eq!(ids(&db, 50), vec![1, 2, 3]);
        assert!(own_sequences(&db).contains(&40) && !own_sequences(&db).contains(&50));
    }

    #[test]
    fn deleting_the_collection_or_a_photo_clears_chapters_and_aside() {
        let (_d, db) = library(4);
        begin_chapter(&db, 30, 3).unwrap().unwrap();
        set_aside(&db, 30, &[2], true).unwrap().unwrap();
        db.conn.execute("DELETE FROM collection_image WHERE collection=30 AND image=2", []).unwrap();
        let n: i64 = db.conn.query_row("SELECT count(*) FROM collection_aside", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "the photo left the collection: aside row gone with it");
        db.conn.execute("DELETE FROM collection WHERE id=30", []).unwrap();
        for t in ["collection_chapter", "collection_own_sequence", "collection_aside"] {
            let n: i64 = db.conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 0, "{t}");
        }
    }

    #[test]
    fn removal_with_undo_and_saving_the_quick_collection_carry_chapters_and_aside() {
        let (_d, db) = library(5);
        let (_, chapter) = begin_chapter(&db, 40, 3).unwrap().unwrap();
        rename_chapter(&db, 40, chapter, "Küste").unwrap().unwrap();
        set_aside(&db, 40, &[2], true).unwrap().unwrap();
        let before = state(&db, 40).unwrap();
        // taking a photo set aside out of the collection and ⌘Z: the mark comes back
        let (n, snap) = crate::manage::remove_from_collection(&db, 40, &[2, 4]).unwrap();
        assert_eq!(n, 2);
        assert!(!state(&db, 40).unwrap().photos.iter().any(|p| p.0 == 2));
        crate::manage::undo(&db, &snap).unwrap();
        assert_eq!(state(&db, 40).unwrap(), before);
        // saved as a collection: chapters, aside photos and the mark are copied (the chapter gets its own ID)
        let id = db.quick_as_collection("Gesichert").unwrap();
        let copy = state(&db, id).unwrap();
        assert_eq!(copy.photos, before.photos);
        assert_eq!(copy.chapters.iter().map(|c| (c.position, c.title.clone())).collect::<Vec<_>>(), before.chapters.iter().map(|c| (c.position, c.title.clone())).collect::<Vec<_>>());
        assert_ne!(copy.chapters[0].id, before.chapters[0].id);
        assert!(own_sequences(&db).contains(&id));
    }

    #[test]
    fn a_library_without_the_tables_reads_as_empty() {
        let (_d, db) = library(3);
        db.conn.execute_batch("DROP TABLE collection_aside; DROP TABLE collection_chapter; DROP TABLE collection_own_sequence;").unwrap();
        let s = state(&db, 30).unwrap();
        assert_eq!(s.shown_order(), vec![1, 2, 3]);
        assert!(!s.has_groups());
        assert!(own_sequences(&db).is_empty());
    }

    #[test]
    fn adding_keeps_the_order_given() {
        let (_d, db) = library(5);
        db.conn.execute("DELETE FROM collection_image WHERE collection=30", []).unwrap();
        assert_eq!(db.add_to_collection(30, &[4, 2, 5]).unwrap(), 3);
        assert_eq!(ids(&db, 30), vec![4, 2, 5]);
        assert_eq!(db.add_to_collection(30, &[3, 1]).unwrap(), 2);
        assert_eq!(ids(&db, 30), vec![4, 2, 5, 3, 1]);
    }

    /// groups as (chapter id or 0 for the lead, title, photos)
    fn parts(s: &State) -> Vec<(i64, String, Vec<i64>)> {
        s.groups()
            .into_iter()
            .map(|(g, v)| match g {
                Group::Chapter(id) => (id, s.chapters.iter().find(|c| c.id == id).unwrap().title.clone(), v),
                _ => (0, String::new(), v),
            })
            .collect()
    }

    fn named(mut s: State, id: i64, title: &str) -> State {
        s.chapters.iter_mut().find(|c| c.id == id).unwrap().title = title.into();
        s
    }

    #[test]
    fn a_chapter_ending_at_a_photo_splits_the_group_behind_it() {
        // 1 2 | 3 4 5 6 (chapter 100 "A")
        let s = named(with_chapters(&[1, 2, 3, 4, 5, 6], &[3]), 100, "A");
        // turned view shows 6 5 4 3 / 2 1; "chapter here" on 5: heading above 5 = 6 stays under the name, 5 4 3 is new
        let (n, edit) = plan_chapter_ending_at(&s, 5, [200, 201]).unwrap();
        assert_eq!(edit, 100, "the old mark now ends at 5: it is the one to name");
        assert_eq!(parts(&n), vec![(0, String::new(), vec![1, 2]), (100, String::new(), vec![3, 4, 5]), (200, "A".into(), vec![6])]);
        // the first photo of a chapter (the bottom of its group in the turned view) works as well
        let (n, edit) = plan_chapter_ending_at(&s, 3, [200, 201]).unwrap();
        assert_eq!(edit, 100);
        assert_eq!(parts(&n), vec![(0, String::new(), vec![1, 2]), (100, String::new(), vec![3]), (200, "A".into(), vec![4, 5, 6])]);
        // the last photo of the chapter has a heading above it in the turned view already
        assert!(plan_chapter_ending_at(&s, 6, [200, 201]).is_none());
    }

    #[test]
    fn a_chapter_ending_in_the_lead_makes_the_rest_a_chapter_without_title() {
        let s = with_chapters(&[1, 2, 3, 4, 5], &[4]);
        // lead 1 2 3: the turned view shows 3 2 1 at the end; a heading above 2
        let (n, edit) = plan_chapter_ending_at(&s, 2, [200, 201]).unwrap();
        assert_eq!(edit, 200);
        assert_eq!(parts(&n), vec![(200, String::new(), vec![1, 2]), (201, String::new(), vec![3]), (100, String::new(), vec![4, 5])]);
        // above the first photo shown of the lead: the whole lead becomes the chapter
        let (n, edit) = plan_chapter_ending_at(&s, 3, [200, 201]).unwrap();
        assert_eq!(edit, 200);
        assert_eq!(parts(&n), vec![(200, String::new(), vec![1, 2, 3]), (100, String::new(), vec![4, 5])]);
    }

    #[test]
    fn a_chapter_ending_at_a_photo_ignores_photos_aside_and_unknown_ones() {
        let mut s = with_chapters(&[1, 2, 3, 4], &[2]);
        s.photos.iter_mut().find(|p| p.0 == 3).unwrap().2 = true;
        assert!(plan_chapter_ending_at(&s, 3, [200, 201]).is_none(), "aside");
        assert!(plan_chapter_ending_at(&s, 9, [200, 201]).is_none(), "unknown");
        // 2 | 4 with 3 aside in between: the part behind 2 is 4
        let (n, _) = plan_chapter_ending_at(&s, 2, [200, 201]).unwrap();
        assert_eq!(parts(&n).iter().map(|p| p.2.clone()).collect::<Vec<_>>(), vec![vec![1], vec![2], vec![4], vec![3]]);
        assert_eq!(n.group_of(3), Some(Group::Aside));
    }

    #[test]
    fn dissolving_into_the_next_chapter_joins_the_group_above_in_the_turned_view() {
        // 1 | 2 3 | 4 5 (chapters 100 "A" at 2, 101 "B" at 4)
        let s = named(named(with_chapters(&[1, 2, 3, 4, 5], &[2, 4]), 100, "A"), 101, "B");
        let n = plan_dissolve_into_next(&s, 100).unwrap();
        assert_eq!(parts(&n), vec![(0, String::new(), vec![1]), (101, "B".into(), vec![2, 3, 4, 5])]);
        // the last chapter joins the one before it
        let n = plan_dissolve_into_next(&s, 101).unwrap();
        assert_eq!(parts(&n), vec![(0, String::new(), vec![1]), (100, "A".into(), vec![2, 3, 4, 5])]);
        assert!(plan_dissolve_into_next(&s, 9).is_none());
    }

    /// A dissolved chapter comes back by ⌘Z with its ID: no other chapter was given it meanwhile.
    #[test]
    fn a_chapter_id_is_never_given_twice() {
        let (_d, db) = library(6);
        let (_, id) = begin_chapter(&db, 30, 4).unwrap().unwrap();
        let before = state(&db, 30).unwrap();
        let undo = dissolve_chapter(&db, 30, id).unwrap().unwrap();
        // another collection begins a chapter while this one is gone (the highest ID used to be handed out again)
        let (_, other) = begin_chapter(&db, 40, 4).unwrap().unwrap();
        assert_ne!(other, id);
        restore(&db, 30, &undo).unwrap();
        assert_eq!(state(&db, 30).unwrap(), before);
        assert_eq!(state(&db, 40).unwrap().chapters.len(), 1);
    }

    #[test]
    fn the_turned_writers_are_written_and_undone() {
        let (_d, db) = library(6);
        let (old, id) = begin_chapter(&db, 30, 3).unwrap().unwrap();
        rename_chapter(&db, 30, id, "A").unwrap();
        let before = state(&db, 30).unwrap();
        let (old2, edit) = begin_chapter_ending_at(&db, 30, 5).unwrap().unwrap();
        assert_eq!(old2, before);
        let now = state(&db, 30).unwrap();
        assert_eq!(parts(&now).iter().map(|p| (p.1.clone(), p.2.clone())).collect::<Vec<_>>(), vec![(String::new(), vec![1, 2]), (String::new(), vec![3, 4, 5]), ("A".into(), vec![6])]);
        assert_eq!(edit, id);
        restore(&db, 30, &old2).unwrap();
        assert_eq!(state(&db, 30).unwrap(), before);
        let old3 = dissolve_chapter_into_next(&db, 30, id).unwrap().unwrap();
        assert_eq!(old3, before);
        assert!(state(&db, 30).unwrap().chapters.is_empty());
        let _ = old;
    }
}
