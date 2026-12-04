//! What the trays and floating fields drew (1.8.0 rebuild, step S6): measured per pass, read in the next one, never kept
//! as state. Every pass starts with [`next_pass`]: what was drawn becomes the last pass's geometry ([`Frame`]), the new
//! pass starts empty. Readers get what was drawn last – in this pass when the tray is drawn already, else in the last
//! one; a tray drawn in neither has no geometry: its heights are unknown (`None`, never a stand-in number), its
//! sections present nowhere.
//!
//! Read from it: the heights a tray places its sections with (`section_dock::place`; a section shown above one drawn
//! earlier in the code needs the last pass's height, a wrong guess discards the pass once – `section_dock::finish`),
//! the sections a tray drew (its code order: the `present` of solo, "all", the model's re-sorting), its slots in display
//! order (as laid out, and as drawn with the gap of a drag – what a drop is judged on, `sections::drag::HitMap`), and
//! the floating fields (stacking, catching).
//!
//! Per UI thread, like the model's owner.

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui;
use egui::Rect;

/// A tray as drawn in one pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrayGeom {
    /// height of each docked section's slot (its box and what belongs to it)
    pub heights: HashMap<String, f32>,
    /// the sections the tray's code drew, in code order (also floating ones and those in zones)
    pub code: Vec<String>,
    /// the docked sections in display order: key, top, height as laid out (without the gap of a drag)
    pub slots: Vec<(String, f32, f32)>,
    /// the docked sections as drawn: shifted by the gap of a drag, the dragged one's box closing
    pub drawn: Vec<(String, Rect)>,
    /// the docked part of the tray (none when every section floats or lies in a zone)
    pub rect: Option<Rect>,
}

/// Everything drawn in one pass.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    /// the trays drawn visibly (not the invisible passes for their fields and zones)
    pub trays: HashMap<String, TrayGeom>,
    /// the floating fields: tray, key, rect, in stack order
    pub fields: Vec<(String, String, Rect)>,
    /// the lists sorted by dragging (the slider favourites): their rows, key and rect, top to bottom
    pub lists: HashMap<String, Vec<(String, Rect)>>,
    /// the groups of sections outside the trays (a tool's own group, the sections of a panel without tray): their
    /// members drawn (memory keys), in drawing order
    pub groups: HashMap<String, Vec<String>>,
}

#[derive(Default)]
struct Geo {
    now: Frame,
    prev: Frame,
    pass: Option<u64>,
}

thread_local!(static GEO: RefCell<Geo> = RefCell::new(Geo::default()));

fn with<R>(f: impl FnOnce(&mut Geo) -> R) -> R {
    GEO.with(|g| f(&mut g.borrow_mut()))
}

/// A new pass (`pass`: its number): what was drawn becomes the last pass's geometry. Once per pass, later calls do
/// nothing.
pub fn next_pass(pass: u64) {
    with(|g| {
        if g.pass.replace(pass) != Some(pass) {
            g.prev = std::mem::take(&mut g.now);
        }
    });
}

/// Tray `tray` was drawn visibly in this pass.
pub fn tray_drawn(tray: &str, t: TrayGeom) {
    with(|g| {
        g.now.trays.insert(tray.to_string(), t);
    });
}

/// Floating field `key` of `tray` was drawn at `rect` in this pass.
pub fn field_drawn(tray: &str, key: &str, rect: Rect) {
    with(|g| g.now.fields.push((tray.to_string(), key.to_string(), rect)));
}

/// The rows of list `list` (sorted by dragging, `sections::drag::Source::Row`) were drawn in this pass.
pub fn rows_drawn(list: &str, rows: Vec<(String, Rect)>) {
    with(|g| {
        g.now.lists.insert(list.to_string(), rows);
    });
}

/// Section `member` (its memory key) of group `group` (outside the trays) was drawn in this pass.
pub fn group_drawn(group: &str, member: &str) {
    with(|g| {
        let list = g.now.groups.entry(group.to_string()).or_default();
        if !list.iter().any(|m| m == member) {
            list.push(member.to_string());
        }
    });
}

/// The members of group `group` drawn in the last pass and in this one so far (a member drawn after the one clicked
/// counts too).
pub fn group_members(group: &str) -> Vec<String> {
    with(|g| {
        let mut list = g.prev.groups.get(group).cloned().unwrap_or_default();
        for m in g.now.groups.get(group).into_iter().flatten() {
            if !list.contains(m) {
                list.push(m.clone());
            }
        }
        list
    })
}

/// Tray `tray` as drawn last: in this pass when it is drawn already, else in the last one.
pub fn tray(tray: &str) -> Option<TrayGeom> {
    with(|g| g.now.trays.get(tray).or(g.prev.trays.get(tray)).cloned())
}

/// The last pass's geometry.
pub fn last() -> Frame {
    with(|g| g.prev.clone())
}

/// Height of section `key` of `tray` as drawn last (`None`: not drawn docked in this pass or the last one).
pub fn height(tray: &str, key: &str) -> Option<f32> {
    tray_(tray, |t| t.heights.get(key).copied())
}

fn tray_<R>(tray: &str, f: impl FnOnce(&TrayGeom) -> Option<R>) -> Option<R> {
    with(|g| g.now.trays.get(tray).or(g.prev.trays.get(tray)).and_then(f))
}

/// The sections tray `tray` drew, in code order: in this pass when it is drawn already, else in the last one (empty:
/// not drawn).
pub fn code_order(tray: &str) -> Vec<String> {
    with(|g| g.now.trays.get(tray).or(g.prev.trays.get(tray)).map(|t| t.code.clone()).unwrap_or_default())
}

/// The docked sections of `tray` in the order they were shown last.
pub fn shown_order(tray: &str) -> Vec<String> {
    tray_(tray, |t| Some(t.slots.iter().map(|s| s.0.clone()).collect())).unwrap_or_default()
}

/// Top of the slot of section `key` of `tray` as shown last (tests).
#[cfg(test)]
pub fn slot_top(tray: &str, key: &str) -> Option<f32> {
    tray_(tray, |t| t.slots.iter().find(|s| s.0 == key).map(|s| s.1))
}

/// The floating fields drawn in this pass (so far).
pub fn fields_now() -> Vec<(String, String, Rect)> {
    with(|g| g.now.fields.clone())
}

/// The floating fields drawn in the last pass.
pub fn fields_last() -> Vec<(String, String, Rect)> {
    with(|g| g.prev.fields.clone())
}

/// Height of floating field `key` of `tray` as drawn in the last pass.
pub fn field_height(tray: &str, key: &str) -> Option<f32> {
    with(|g| g.prev.fields.iter().find(|f| f.0 == tray && f.1 == key).map(|f| f.2.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_reads_only_what_the_last_one_drew() {
        next_pass(1);
        tray_drawn("t", TrayGeom { heights: [("a".to_string(), 34.0)].into(), code: vec!["a".into()], ..Default::default() });
        field_drawn("t", "b", Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(10.0, 50.0)));
        assert_eq!(height("t", "a"), Some(34.0), "drawn already in this pass");
        assert_eq!(code_order("t"), vec!["a"]);
        assert_eq!(field_height("t", "b"), None, "fields: only the last pass's");
        assert!(last().trays.is_empty(), "the last pass drew nothing");
        next_pass(1);
        assert!(last().trays.is_empty(), "a second call in the same pass changes nothing");
        next_pass(2);
        assert_eq!(height("t", "a"), Some(34.0));
        assert_eq!(field_height("t", "b"), Some(50.0));
        // not drawn in pass 2: unknown in pass 3, never an old value
        next_pass(3);
        assert_eq!(height("t", "a"), None);
        assert_eq!(field_height("t", "b"), None);
        assert!(code_order("t").is_empty() && shown_order("t").is_empty() && slot_top("t", "a").is_none());
    }

    #[test]
    fn a_group_has_the_members_of_the_last_pass_and_this_one() {
        next_pass(10);
        group_drawn("g", "panel/a");
        group_drawn("g", "panel/b");
        group_drawn("g", "panel/a");
        next_pass(11);
        // b is drawn first now; c comes newly
        group_drawn("g", "panel/b");
        group_drawn("g", "panel/c");
        assert_eq!(group_members("g"), vec!["panel/a", "panel/b", "panel/c"]);
        next_pass(12);
        assert_eq!(group_members("g"), vec!["panel/b", "panel/c"], "a member not drawn for a pass is gone");
        assert!(group_members("other").is_empty());
    }
}
