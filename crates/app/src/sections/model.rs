//! The model of the sections: where every section of a tray lies –
//! in its tray at a place of the user's order, in a zone of a side panel, or detached as a floating field – and which
//! sections are open. Pure data and operations, no egui: the panels only read it, it changes only through
//! [`SectionsState::apply`] with a [`Command`].
//!
//! - **Order of a tray** ([`Layout::order`]): the sections the user put in an order of their own; any other section
//!   follows its predecessor in the code order ([`display_order`]) – so sections a photo does not show keep their
//!   place, and new sections of an update find a sensible one. The code order of a frame is the register's order of
//!   the sections drawn (`registry::check_code_order`).
//! - **Zones** ([`Arrangement`], per view): further zones of the left and right panel holding sections of the movable
//!   trays (`"tray/key"` items).
//! - **Floating fields** ([`Layout::floating`], per tray, the same in every view).
//! - **Where a section is** ([`SectionsState::place_of`]): in a zone of the view when it is listed there, else in its
//!   field when it floats, else in its tray – each section has exactly one place per view. A section can be listed in
//!   a zone of one view and float (detached in another view); in the view of the zone the zone counts, as it always
//!   did.
//! - **Open/closed** ([`SectionsState::open`]): one value per memory key (`"<tray>/<key>"`, `"local/<salt>"`,
//!   `"panel/<key>"`), the same wherever the section lies (tray, zone, field); missing = the section's default. Solo
//!   and "all open/closed" act on a group ([`Group`]: the tray in a view, a zone, a field, the sections of a tool
//!   drawn together) as a change of the model ([`Command::OpenSolo`], [`Command::SetAll`]), so they reach sections
//!   not drawn right now as well.
//!
//! Invariants ([`SectionsState::check_invariants`]) hold after every command; [`SectionsState::normalize`] repairs a
//! state read from anywhere (doubled entries, empty or too many zones, broken numbers). The pure parts formerly in
//! `section_dock` (layout of a tray) and `panel_zones` (arrangement of the zones) live here.

use std::collections::{BTreeMap, HashSet};

use super::registry;

// ---------------------------------------------------------------------------------------------------------------
// trays

/// A detached section.
#[derive(Clone, Debug, PartialEq)]
pub struct Floating {
    /// key of the section (`registry::key_of`)
    pub section: String,
    /// place relative to the top of the stack (x from the stack column, y from the top of the panels); `None`: in the
    /// stack
    pub offset: Option<[f32; 2]>,
    /// height of the body set by its lower edge (points); `None`: as high as its content (within the window)
    pub height: Option<f32>,
}

/// Layout of one tray.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Layout {
    /// sections the user put in an order of their own, top to bottom; any other section follows its predecessor in
    /// the code order ([`display_order`])
    pub order: Vec<String>,
    /// detached sections, in the order they were detached (the stack order)
    pub floating: Vec<Floating>,
}

/// The display order of a tray's sections: the keys listed in `order` (those in `code`) in that order, every other
/// key of `code` (the order in which the tray's code draws them) right after its predecessor in `code`, a first one at
/// the top.
pub fn display_order(order: &[String], code: &[String]) -> Vec<String> {
    let mut out: Vec<String> = order.iter().filter(|k| code.contains(k)).cloned().collect();
    for (i, k) in code.iter().enumerate() {
        if out.contains(k) {
            continue;
        }
        let at = if i == 0 { 0 } else { out.iter().position(|o| *o == code[i - 1]).map_or(out.len(), |p| p + 1) };
        out.insert(at, k.clone());
    }
    out
}

impl Layout {
    pub fn floating(&self, key: &str) -> Option<&Floating> {
        self.floating.iter().find(|f| f.section == key)
    }

    /// Move section `key` right before section `before` (`None`: to the end) of the display order (`code`: the tray's
    /// code order). The whole display order is stored from then on.
    pub fn move_before(&mut self, key: &str, before: Option<&str>, code: &[String]) {
        let mut code = code.to_vec();
        if !code.iter().any(|k| k == key) {
            code.push(key.to_string());
        }
        let mut d = display_order(&self.order, &code);
        // listed sections not drawn now (another photo, another treatment) keep their place in the list
        for k in &self.order {
            if !d.contains(k) {
                d.push(k.clone());
            }
        }
        d.retain(|k| k != key);
        let at = before.and_then(|b| d.iter().position(|k| k == b)).unwrap_or(d.len());
        d.insert(at, key.to_string());
        self.order = d;
    }

    /// Section `key` back at its place in the code order (right after its predecessor there).
    pub fn to_default_place(&mut self, key: &str) {
        self.order.retain(|k| k != key);
    }

    pub fn detach(&mut self, key: &str) {
        if self.floating(key).is_none() {
            self.floating.push(Floating { section: key.to_string(), offset: None, height: None });
        }
    }

    /// Back into the panel (at its former place in the order).
    pub fn redock(&mut self, key: &str) {
        self.floating.retain(|f| f.section != key);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// zones

/// At most this many zones per side, the home zone included (one by default, two at most).
pub const MAX_ZONES: usize = 2;
/// Default weights: the home zone and a further zone.
pub const HOME_W: f32 = 3.0;
pub const ZONE_W: f32 = 2.0;
/// Highest weight read or set (anything else is broken).
pub const MAX_W: f32 = 1000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn key(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

/// The views with their own arrangement (the full preview has no such panels).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum View {
    Library,
    Develop,
    /// the module Print: both home zones are trays
    Print,
    /// the darkroom: the film list is the left home zone, the tray of the active darkroom tool the right one
    /// (`darkroom-…`, darkroom_panel.rs)
    Darkroom,
    /// looking into a merged photo (merge_area.rs)
    Merge,
}

impl View {
    pub const ALL: [View; 5] = [View::Library, View::Develop, View::Print, View::Darkroom, View::Merge];

    pub fn key(self) -> &'static str {
        match self {
            View::Library => "library",
            View::Develop => "develop",
            View::Print => "print",
            View::Darkroom => "darkroom",
            View::Merge => "merge",
        }
    }
}

/// A further zone: its weight and its sections, top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub w: f32,
    pub items: Vec<String>,
}

/// One side: the weight of the home zone and the further zones below it.
#[derive(Clone, Debug, PartialEq)]
pub struct SideLayout {
    pub home_w: f32,
    pub zones: Vec<Zone>,
}

impl Default for SideLayout {
    fn default() -> Self {
        SideLayout { home_w: HOME_W, zones: Vec::new() }
    }
}

impl SideLayout {
    /// Weights in frame order (home first).
    pub fn weights(&self) -> Vec<f32> {
        std::iter::once(self.home_w).chain(self.zones.iter().map(|z| z.w)).collect()
    }

    pub fn weight_mut(&mut self, frame: usize) -> Option<&mut f32> {
        if frame == 0 {
            Some(&mut self.home_w)
        } else {
            self.zones.get_mut(frame - 1).map(|z| &mut z.w)
        }
    }
}

/// The panels of one view: one zone per side by default, every section in its tray.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Arrangement {
    pub left: SideLayout,
    pub right: SideLayout,
}

/// Where a dragged section goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// into further zone `zone` (frame index, 1 …) of `side`, before the `index`-th of its other sections
    Zone { side: Side, zone: usize, index: usize },
    /// a new zone at the bottom of `side`
    NewZone(Side),
    /// back into its tray
    Home,
}

/// Stand-in while an item is moved (never a valid item).
const SENTINEL: &str = "\u{0}";

/// Is `s` a movable section (`"tray/key"`, a movable tray of the register, key in English lower case)?
pub fn valid_item(s: &str) -> bool {
    let Some((tray, key)) = s.split_once('/') else { return false };
    registry::movable(tray) && !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The item of section `key` of tray `panel`.
pub fn item(panel: &str, key: &str) -> String {
    format!("{panel}/{key}")
}

impl Arrangement {
    pub fn side(&self, s: Side) -> &SideLayout {
        match s {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn side_mut(&mut self, s: Side) -> &mut SideLayout {
        match s {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    /// Side and frame index (1 …) of the zone holding `item`.
    pub fn zone_of(&self, item: &str) -> Option<(Side, usize)> {
        for s in [Side::Left, Side::Right] {
            if let Some(i) = self.side(s).zones.iter().position(|z| z.items.iter().any(|x| x == item)) {
                return Some((s, i + 1));
            }
        }
        None
    }

    fn take(&mut self, item: &str) {
        for s in [Side::Left, Side::Right] {
            for z in &mut self.side_mut(s).zones {
                z.items.retain(|i| i != item);
            }
        }
    }

    fn prune(&mut self) {
        for s in [Side::Left, Side::Right] {
            self.side_mut(s).zones.retain(|z| !z.items.is_empty());
        }
    }

    /// Move `item` to `t`; false (and nothing changed) when that is not possible (a fourth zone, an unknown zone).
    pub fn move_to(&mut self, item: &str, t: Target) -> bool {
        if !valid_item(item) {
            return false;
        }
        let before = self.clone();
        match t {
            Target::Home => self.take(item),
            Target::NewZone(side) => {
                self.take(item);
                self.prune();
                if self.side(side).zones.len() + 1 >= MAX_ZONES {
                    *self = before;
                    return false;
                }
                self.side_mut(side).zones.push(Zone { w: ZONE_W, items: vec![item.to_string()] });
            }
            Target::Zone { side, zone, index } => {
                let Some(z) = zone.checked_sub(1).and_then(|i| self.side_mut(side).zones.get_mut(i)) else { return false };
                // the index counts the zone's other sections; a stand-in keeps the place while the item leaves
                let mut list: Vec<String> = z.items.iter().filter(|i| *i != item).cloned().collect();
                list.insert(index.min(list.len()), SENTINEL.to_string());
                z.items = list;
                self.take(item);
                for s in [Side::Left, Side::Right] {
                    for z in &mut self.side_mut(s).zones {
                        for i in &mut z.items {
                            if i == SENTINEL {
                                *i = item.to_string();
                            }
                        }
                    }
                }
            }
        }
        self.prune();
        *self != before
    }

    /// Repair: only valid items, each once in the whole view (the first wins), no empty zone, at most
    /// [`MAX_ZONES`]` - 1` further zones per side, weights finite in (0, [`MAX_W`]] (else the default).
    pub fn normalize(&mut self) {
        let mut seen: HashSet<String> = HashSet::new();
        for s in [Side::Left, Side::Right] {
            let side = self.side_mut(s);
            if !(side.home_w.is_finite() && side.home_w > 0.0 && side.home_w <= MAX_W) {
                side.home_w = HOME_W;
            }
            for z in &mut side.zones {
                z.items.retain(|i| valid_item(i) && seen.insert(i.clone()));
                if !(z.w.is_finite() && z.w > 0.0 && z.w <= MAX_W) {
                    z.w = ZONE_W;
                }
            }
            side.zones.retain(|z| !z.items.is_empty());
            side.zones.truncate(MAX_ZONES - 1);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// the whole state

/// Where a section is shown in a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Tray,
    Zone { side: Side, zone: usize },
    Floating,
}

/// The sections that act together for solo and "all open/closed": those on the same surface.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    /// the sections of a tray shown in it (view, tray)
    Tray(View, String),
    /// a further zone of a side panel (view, side, frame index)
    Zone(View, Side, usize),
    /// a floating field alone (its item)
    Field(String),
    /// a tool's own groups (the corrections of a mask) or the sections of a panel without tray (library): those drawn
    /// into the same Ui, named after it; its members are the ones drawn there (passed as `present`, memory keys)
    Local(String),
}

/// A change of the model. The panels create commands (a click, a drop, a menu entry); nothing else changes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// re-sort within the tray: `key` right before `before` (`None`: to the end); `present` the tray's code order now
    MoveBefore { tray: String, key: String, before: Option<String>, present: Vec<String> },
    /// to the top of the sections shown in the tray in `view`
    ToTop { view: View, tray: String, key: String, present: Vec<String> },
    /// back to its place in the code order
    ToDefaultPlace { tray: String, key: String },
    /// into a zone of `view` or a new one, or back into its tray (`Target::Home`, at its old place)
    MoveToZone { view: View, item: String, target: Target },
    /// out of a zone of `view` back into its tray, right before `before` (where it was let go)
    Home { view: View, item: String, before: Option<String>, present: Vec<String> },
    /// detach as a floating field (out of the zones of `view`), at `offset` (`None`: in the stack)
    Float { view: View, tray: String, key: String, offset: Option<[f32; 2]> },
    /// a field back into its tray
    Dock { tray: String, key: String },
    MoveField { tray: String, key: String, offset: Option<[f32; 2]> },
    ResizeField { tray: String, key: String, height: Option<f32> },
    /// open/closed of a memory key (`"<tray>/<key>"`, `"local/<salt>"`, `"panel/<key>"`, `"fold/<id>"` …)
    SetOpen { key: String, open: bool },
    /// open `item` (a memory key) and close the other sections of its group (solo mode; the group is where it lies,
    /// [`SectionsState::group_of`]); `present` the keys of a tray drawn now (the members of a tray group besides the
    /// registered ones), the memory keys of a [`Group::Local`]
    OpenSolo { group: Group, item: String, present: Vec<String> },
    /// every section of a group open or closed (⌘-click, the header menu)
    SetAll { group: Group, open: bool, present: Vec<String> },
    SetSolo(bool),
    SetArrows(bool),
    /// weights of the zones of a side (frame order, home first)
    SetZoneWeights { view: View, side: Side, weights: Vec<f32> },
    ResetZones(View),
    SetFavorites(Vec<String>),
    /// the favourite `id` shown in the section "Favoriten" dragged right before the shown one `before` (`None`: to the
    /// end of the shown ones); `shown`: the favourites shown now, in order. The hidden ones keep their slots.
    MoveFavorite { id: String, before: Option<String>, shown: Vec<String> },
}

/// The list of the drag machine whose rows are the slider favourites (`sections::drag::Source::Row`).
pub const FAVORITES_LIST: &str = "favorites";

/// The full list `full` after moving the shown favourite at `from` (index in `shown`) to the gap `to` (0 ..=
/// shown.len(), before the shown one at `to`). Hidden ids keep their slots in the full list; the shown ones fill
/// theirs in the new order.
pub fn reordered(full: &[String], shown: &[String], from: usize, to: usize) -> Vec<String> {
    let mut order: Vec<&String> = shown.iter().collect();
    if from >= order.len() || to > order.len() {
        return full.to_vec();
    }
    let item = order.remove(from);
    order.insert(if to > from { to - 1 } else { to }, item);
    let mut next = order.into_iter();
    full.iter().map(|id| if shown.contains(id) { next.next().unwrap_or(id).clone() } else { id.clone() }).collect()
}

/// What is wrong with a state ([`SectionsState::check_invariants`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Violation(pub String);

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// All of it: trays, zones per view, open states, solo, arrows, favourites.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SectionsState {
    /// per tray (`"edit"` …): its order and fields; a tray not listed has the default
    pub trays: BTreeMap<String, Layout>,
    /// per view: its zones; a view not listed has the default
    pub zones: BTreeMap<View, Arrangement>,
    /// open (`true`) or closed per memory key; missing: the section's default
    pub open: BTreeMap<String, bool>,
    pub solo: bool,
    pub arrows: bool,
    /// slider ids, in the user's order
    pub favorites: Vec<String>,
}

impl SectionsState {
    /// The layout of `tray` (the default when it has none).
    pub fn tray(&self, tray: &str) -> Layout {
        self.trays.get(tray).cloned().unwrap_or_default()
    }

    pub fn tray_mut(&mut self, tray: &str) -> &mut Layout {
        self.trays.entry(tray.to_string()).or_default()
    }

    /// The arrangement of `view` (the default when it has none).
    pub fn arrangement(&self, view: View) -> Arrangement {
        self.zones.get(&view).cloned().unwrap_or_default()
    }

    pub fn arrangement_mut(&mut self, view: View) -> &mut Arrangement {
        self.zones.entry(view).or_default()
    }

    /// Where section `key` of `tray` is shown in `view` (a zone of the view first, then a field, else its tray).
    pub fn place_of(&self, view: View, tray: &str, key: &str) -> Place {
        if let Some((side, zone)) = self.zones.get(&view).and_then(|a| a.zone_of(&item(tray, key))) {
            return Place::Zone { side, zone };
        }
        if self.trays.get(tray).is_some_and(|l| l.floating(key).is_some()) {
            return Place::Floating;
        }
        Place::Tray
    }

    /// The group of section `key` of `tray` in `view` (the surface it lies on).
    pub fn group_of(&self, view: View, tray: &str, key: &str) -> Group {
        match self.place_of(view, tray, key) {
            Place::Tray => Group::Tray(view, tray.to_string()),
            Place::Zone { side, zone } => Group::Zone(view, side, zone),
            Place::Floating => Group::Field(item(tray, key)),
        }
    }

    /// The sections of tray `tray` shown in it in `view` in display order (`present`: its code order now).
    pub fn shown(&self, view: View, tray: &str, present: &[String]) -> Vec<String> {
        let l = self.trays.get(tray);
        display_order(l.map_or(&[][..], |l| &l.order), present).into_iter().filter(|k| self.place_of(view, tray, k) == Place::Tray).collect()
    }

    /// The members (items `"tray/key"`) of a group: the registered sections of a tray, its listed ones and `present`
    /// that lie in it; the items of a zone; the field itself.
    pub fn members(&self, group: &Group, present: &[String]) -> Vec<String> {
        match group {
            Group::Tray(view, tray) => {
                let mut keys: Vec<String> = registry::default_order(tray);
                for k in self.trays.get(tray).map(|l| l.order.iter()).into_iter().flatten().chain(present) {
                    if !keys.contains(k) {
                        keys.push(k.clone());
                    }
                }
                keys.into_iter().filter(|k| self.place_of(*view, tray, k) == Place::Tray).map(|k| item(tray, &k)).collect()
            }
            Group::Zone(view, side, i) => self.zones.get(view).and_then(|a| a.side(*side).zones.get(i.wrapping_sub(1))).map(|z| z.items.clone()).unwrap_or_default(),
            Group::Field(it) => vec![it.clone()],
            Group::Local(_) => present.to_vec(),
        }
    }

    /// Carry out `c`; `true` when something changed.
    pub fn apply(&mut self, c: Command) -> bool {
        let before = self.clone();
        match c {
            Command::MoveBefore { tray, key, before, present } => self.tray_mut(&tray).move_before(&key, before.as_deref(), &present),
            Command::ToTop { view, tray, key, present } => {
                let top = self.shown(view, &tray, &present).into_iter().find(|k| *k != key);
                self.tray_mut(&tray).move_before(&key, top.as_deref(), &present);
            }
            Command::ToDefaultPlace { tray, key } => self.tray_mut(&tray).to_default_place(&key),
            Command::MoveToZone { view, item, target } => {
                self.arrangement_mut(view).move_to(&item, target);
            }
            Command::Home { view, item: it, before, present } => {
                let Some((tray, key)) = it.split_once('/') else { return false };
                if self.arrangement_mut(view).move_to(&it, Target::Home) {
                    self.tray_mut(tray).move_before(key, before.as_deref(), &present);
                }
            }
            Command::Float { view, tray, key, offset } => {
                self.arrangement_mut(view).move_to(&item(&tray, &key), Target::Home);
                let l = self.tray_mut(&tray);
                l.detach(&key);
                if let Some(f) = l.floating.iter_mut().find(|f| f.section == key) {
                    f.offset = offset.filter(|o| o.iter().all(|v| v.is_finite()));
                }
            }
            Command::Dock { tray, key } => self.tray_mut(&tray).redock(&key),
            Command::MoveField { tray, key, offset } => {
                if let Some(f) = self.tray_mut(&tray).floating.iter_mut().find(|f| f.section == key) {
                    f.offset = offset.filter(|o| o.iter().all(|v| v.is_finite()));
                }
            }
            Command::ResizeField { tray, key, height } => {
                if let Some(f) = self.tray_mut(&tray).floating.iter_mut().find(|f| f.section == key) {
                    f.height = height.filter(|h| h.is_finite() && *h > 0.0);
                }
            }
            Command::SetOpen { key, open } => {
                self.open.insert(key, open);
            }
            Command::OpenSolo { group, item: it, present } => {
                for m in self.members(&group, &present) {
                    if m != it {
                        self.open.insert(m, false);
                    }
                }
                self.open.insert(it, true);
            }
            Command::SetAll { group, open, present } => {
                for m in self.members(&group, &present) {
                    self.open.insert(m, open);
                }
            }
            Command::SetSolo(on) => self.solo = on,
            Command::SetArrows(on) => self.arrows = on,
            Command::SetZoneWeights { view, side, weights } => {
                let s = self.arrangement_mut(view).side_mut(side);
                for (i, w) in weights.into_iter().enumerate() {
                    if let Some(x) = s.weight_mut(i).filter(|_| w.is_finite() && w > 0.0 && w <= MAX_W) {
                        *x = w;
                    }
                }
            }
            Command::ResetZones(view) => {
                self.zones.insert(view, Arrangement::default());
            }
            Command::SetFavorites(list) => {
                let mut seen = HashSet::new();
                self.favorites = list.into_iter().filter(|f| !f.is_empty() && seen.insert(f.clone())).collect();
            }
            Command::MoveFavorite { id, before, shown } => {
                // only the shown ones that are favourites, once each
                let mut seen = HashSet::new();
                let shown: Vec<String> = shown.into_iter().filter(|f| self.favorites.contains(f) && seen.insert(f.clone())).collect();
                if let Some(from) = shown.iter().position(|f| *f == id) {
                    let to = before.as_ref().and_then(|b| shown.iter().position(|f| f == b)).unwrap_or(shown.len());
                    self.favorites = reordered(&self.favorites, &shown, from, to);
                }
            }
        }
        *self != before
    }

    /// Repair a state read from anywhere so that [`Self::check_invariants`] holds: orders without doubles or empty
    /// keys, one field per section with finite numbers, zones repaired ([`Arrangement::normalize`]), favourites
    /// without doubles. Idempotent.
    pub fn normalize(&mut self) {
        for l in self.trays.values_mut() {
            let mut seen = HashSet::new();
            l.order.retain(|k| !k.is_empty() && seen.insert(k.clone()));
            let mut seen = HashSet::new();
            l.floating.retain(|f| !f.section.is_empty() && seen.insert(f.section.clone()));
            for f in &mut l.floating {
                if f.offset.is_some_and(|o| !o.iter().all(|v| v.is_finite())) {
                    f.offset = None;
                }
                if f.height.is_some_and(|h| !(h.is_finite() && h > 0.0)) {
                    f.height = None;
                }
            }
        }
        for a in self.zones.values_mut() {
            a.normalize();
        }
        let mut seen = HashSet::new();
        self.favorites.retain(|f| !f.is_empty() && seen.insert(f.clone()));
    }

    /// The invariants:
    /// - I1: every section has exactly one place per view ([`Self::place_of`]); an item stands in at most one zone of
    ///   a view, only items of movable trays.
    /// - I2: per side at most [`MAX_ZONES`]` - 1` further zones, none empty, weights finite in (0, [`MAX_W`]].
    /// - I3: the order of a tray has no doubles and no empty keys.
    /// - I4: one field per section, its offset and height finite (height > 0).
    /// - favourites without doubles.
    pub fn check_invariants(&self) -> Result<(), Violation> {
        let fail = |s: String| Err(Violation(s));
        for (tray, l) in &self.trays {
            let mut seen = HashSet::new();
            for k in &l.order {
                if k.is_empty() || !seen.insert(k) {
                    return fail(format!("I3: tray {tray}: order {:?} has an empty or doubled key", l.order));
                }
            }
            let mut seen = HashSet::new();
            for f in &l.floating {
                if !seen.insert(&f.section) {
                    return fail(format!("I4: tray {tray}: {} floats twice", f.section));
                }
                if f.offset.is_some_and(|o| !o.iter().all(|v| v.is_finite())) || f.height.is_some_and(|h| !(h.is_finite() && h > 0.0)) {
                    return fail(format!("I4: tray {tray}: field {f:?} has a broken number"));
                }
            }
        }
        for (view, a) in &self.zones {
            let mut seen = HashSet::new();
            for s in [Side::Left, Side::Right] {
                let side = a.side(s);
                if side.zones.len() >= MAX_ZONES {
                    return fail(format!("I2: {view:?} {s:?}: {} further zones", side.zones.len()));
                }
                for w in side.weights() {
                    if !(w.is_finite() && w > 0.0 && w <= MAX_W) {
                        return fail(format!("I2: {view:?} {s:?}: weight {w}"));
                    }
                }
                for z in &side.zones {
                    if z.items.is_empty() {
                        return fail(format!("I2: {view:?} {s:?}: an empty zone"));
                    }
                    for i in &z.items {
                        if !valid_item(i) {
                            return fail(format!("I1: {view:?}: {i} is no movable section"));
                        }
                        if !seen.insert(i) {
                            return fail(format!("I1: {view:?}: {i} stands in two places"));
                        }
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        if self.favorites.iter().any(|f| f.is_empty() || !seen.insert(f)) {
            return fail(format!("favourites {:?} doubled or empty", self.favorites));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    // ---- favourites (formerly in favorites.rs)

    #[test]
    fn reorder_keeps_hidden_slots() {
        // a slider hidden on this photo (e.g. "sharpening.texture" on Sigma): stays in its slot
        let full = keys(&["a", "hidden", "b", "c"]);
        let shown = keys(&["a", "b", "c"]);
        assert_eq!(reordered(&full, &shown, 2, 0), keys(&["c", "hidden", "a", "b"]));
        assert_eq!(reordered(&full, &shown, 0, 3), keys(&["b", "hidden", "c", "a"]));
        assert_eq!(reordered(&full, &shown, 0, 2), keys(&["b", "hidden", "a", "c"]));
        // out of range: unchanged
        assert_eq!(reordered(&full, &shown, 5, 0), full);
    }

    #[test]
    fn a_favourite_moves_before_another_shown_one() {
        let mut s = SectionsState { favorites: keys(&["a", "hidden", "b", "c"]), ..Default::default() };
        let shown = keys(&["a", "b", "c"]);
        assert!(s.apply(Command::MoveFavorite { id: "c".into(), before: Some("a".into()), shown: shown.clone() }));
        assert_eq!(s.favorites, keys(&["c", "hidden", "a", "b"]));
        assert!(s.apply(Command::MoveFavorite { id: "c".into(), before: None, shown: keys(&["c", "a", "b"]) }));
        assert_eq!(s.favorites, keys(&["a", "hidden", "b", "c"]));
        // right before the next one, or to the end as the last: nothing changes
        assert!(!s.apply(Command::MoveFavorite { id: "a".into(), before: Some("b".into()), shown: shown.clone() }));
        assert!(!s.apply(Command::MoveFavorite { id: "c".into(), before: None, shown: shown.clone() }));
        // not shown, unknown: nothing
        assert!(!s.apply(Command::MoveFavorite { id: "hidden".into(), before: None, shown: shown.clone() }));
        assert!(!s.apply(Command::MoveFavorite { id: "x".into(), before: None, shown }));
    }

    // ---- tray layout (formerly in section_dock)

    #[test]
    fn a_section_back_from_a_zone_goes_where_it_is_let_go() {
        let code = keys(&["a", "b", "c", "d"]);
        let mut l = Layout::default();
        l.move_before("c", Some("a"), &code);
        assert_eq!(display_order(&l.order, &code), keys(&["c", "a", "b", "d"]));
        l.move_before("c", None, &code);
        assert_eq!(display_order(&l.order, &code), keys(&["a", "b", "d", "c"]));
    }

    #[test]
    fn any_section_can_go_anywhere() {
        let code = keys(&["white_balance", "tone", "presence", "tone_curve", "effects", "lens"]);
        let mut l = Layout::default();
        // nothing ordered: the code order
        assert_eq!(display_order(&l.order, &code), code);
        // effects to the top
        l.move_before("effects", Some("white_balance"), &code);
        assert_eq!(display_order(&l.order, &code), keys(&["effects", "white_balance", "tone", "presence", "tone_curve", "lens"]));
        // tone to the end
        l.move_before("tone", None, &code);
        assert_eq!(display_order(&l.order, &code), keys(&["effects", "white_balance", "presence", "tone_curve", "lens", "tone"]));
        // lens back to its default place: right after its predecessor in the code
        l.to_default_place("lens");
        assert_eq!(display_order(&l.order, &code), keys(&["effects", "lens", "white_balance", "presence", "tone_curve", "tone"]));
        let code = keys(&["wb", "tone", "presence", "curve", "mixer", "noise"]);
        let mut l = Layout::default();
        l.move_before("noise", Some("wb"), &code);
        assert_eq!(display_order(&l.order, &code), keys(&["noise", "wb", "tone", "presence", "curve", "mixer"]));
        l.move_before("wb", None, &code);
        assert_eq!(display_order(&l.order, &code), keys(&["noise", "tone", "presence", "curve", "mixer", "wb"]));
        // a section not drawn now (another photo) stays listed – at the end of the list (as since 1.8.0-test.4)
        let fewer = keys(&["wb", "tone", "presence", "curve", "noise"]);
        l.move_before("curve", Some("noise"), &fewer);
        assert!(l.order.contains(&"mixer".to_string()));
        assert_eq!(display_order(&l.order, &code), keys(&["curve", "noise", "tone", "presence", "wb", "mixer"]));
    }

    #[test]
    fn a_section_not_listed_follows_its_predecessor_in_the_code() {
        let code = keys(&["a", "b", "c", "new", "d"]);
        let order = keys(&["d", "c", "b", "a"]);
        assert_eq!(display_order(&order, &code), keys(&["d", "c", "new", "b", "a"]));
        let code = keys(&["first", "a", "b"]);
        assert_eq!(display_order(&keys(&["b", "a"]), &code), keys(&["first", "b", "a"]));
        // a new section of an update (noise) after sharpening, wherever the user put sharpening
        let order = keys(&["sharpening", "white_balance", "tone"]);
        let code = keys(&["white_balance", "tone", "sharpening", "noise", "lens"]);
        assert_eq!(display_order(&order, &code), keys(&["sharpening", "noise", "lens", "white_balance", "tone"]));
        // listed sections not drawn now drop out of the display
        assert_eq!(display_order(&keys(&["gone", "tone"]), &keys(&["white_balance", "tone"])), keys(&["white_balance", "tone"]));
    }

    #[test]
    fn detaching_and_putting_back_keeps_the_place_and_never_doubles() {
        let code = keys(&["white_balance", "tone", "presence", "effects"]);
        let mut l = Layout::default();
        l.move_before("tone", Some("white_balance"), &code);
        l.detach("tone");
        l.detach("tone");
        assert_eq!(l.floating.len(), 1);
        l.redock("tone");
        assert!(l.floating.is_empty());
        assert_eq!(display_order(&l.order, &code), keys(&["tone", "white_balance", "presence", "effects"]), "it returns to its place");
    }

    // ---- zones (formerly in panel_zones)

    #[test]
    fn moving_between_zones_and_home() {
        let mut a = Arrangement::default();
        assert!(a.move_to("edit/noise", Target::NewZone(Side::Left)));
        assert!(!a.move_to("edit/tone", Target::NewZone(Side::Left)), "at most one further zone per side");
        assert!(a.move_to("edit/tone", Target::Zone { side: Side::Left, zone: 1, index: 0 }));
        assert_eq!(a.left.zones[0].items, keys(&["edit/tone", "edit/noise"]));
        assert!(a.move_to("edit/tone", Target::Zone { side: Side::Left, zone: 1, index: 5 }), "re-sorted within the zone");
        assert_eq!(a.left.zones[0].items, keys(&["edit/noise", "edit/tone"]));
        assert!(a.move_to("edit/noise", Target::Home));
        assert!(a.move_to("edit/tone", Target::Home));
        assert!(a.left.zones.is_empty(), "an emptied zone closes");
        assert!(!a.move_to("sensor/ansicht", Target::NewZone(Side::Right)), "not a movable tray");
        assert!(!a.move_to("edit/Bad Key", Target::NewZone(Side::Right)));
    }

    // ---- the whole state

    fn present(tray: &str) -> Vec<String> {
        registry::default_order(tray)
    }

    #[test]
    fn place_and_group_follow_the_zone_then_the_field() {
        let mut s = SectionsState::default();
        assert_eq!(s.place_of(View::Develop, "edit", "noise"), Place::Tray);
        assert!(s.apply(Command::MoveToZone { view: View::Develop, item: "edit/noise".into(), target: Target::NewZone(Side::Left) }));
        assert_eq!(s.place_of(View::Develop, "edit", "noise"), Place::Zone { side: Side::Left, zone: 1 });
        assert_eq!(s.place_of(View::Library, "edit", "noise"), Place::Tray, "zones are per view");
        // detached in the library: out of its zones there (none), the zone of Develop still counts there
        assert!(s.apply(Command::Float { view: View::Library, tray: "edit".into(), key: "noise".into(), offset: None }));
        assert_eq!(s.place_of(View::Library, "edit", "noise"), Place::Floating);
        assert_eq!(s.place_of(View::Develop, "edit", "noise"), Place::Zone { side: Side::Left, zone: 1 });
        assert_eq!(s.group_of(View::Develop, "edit", "noise"), Group::Zone(View::Develop, Side::Left, 1));
        assert_eq!(s.group_of(View::Library, "edit", "noise"), Group::Field("edit/noise".into()));
        // detached in Develop: out of the zone there
        assert!(s.apply(Command::Float { view: View::Develop, tray: "edit".into(), key: "noise".into(), offset: Some([-10.0, 40.0]) }));
        assert_eq!(s.place_of(View::Develop, "edit", "noise"), Place::Floating);
        assert!(!s.shown(View::Develop, "edit", &present("edit")).contains(&"noise".to_string()));
        assert!(s.apply(Command::Dock { tray: "edit".into(), key: "noise".into() }));
        assert!(s.shown(View::Develop, "edit", &present("edit")).contains(&"noise".to_string()));
    }

    #[test]
    fn back_from_a_zone_lands_before_the_section_it_was_let_go_on() {
        let mut s = SectionsState::default();
        s.apply(Command::MoveToZone { view: View::Develop, item: "edit/noise".into(), target: Target::NewZone(Side::Right) });
        assert!(s.apply(Command::Home { view: View::Develop, item: "edit/noise".into(), before: Some("tone".into()), present: present("edit") }));
        let shown = s.shown(View::Develop, "edit", &present("edit"));
        let i = shown.iter().position(|k| k == "noise").unwrap();
        assert_eq!(shown[i + 1], "tone");
        assert!(s.arrangement(View::Develop).right.zones.is_empty());
    }

    #[test]
    fn solo_closes_only_its_group_and_all_reaches_sections_not_drawn() {
        let mut s = SectionsState::default();
        s.apply(Command::MoveToZone { view: View::Develop, item: "edit/noise".into(), target: Target::NewZone(Side::Left) });
        s.apply(Command::MoveToZone { view: View::Develop, item: "edit/lens".into(), target: Target::Zone { side: Side::Left, zone: 1, index: 0 } });
        for k in ["edit/tone", "edit/noise", "edit/lens", "edit/presence"] {
            s.apply(Command::SetOpen { key: k.into(), open: true });
        }
        // solo in the zone: only the zone's other section closes, the tray stays
        assert!(s.apply(Command::OpenSolo { group: s.group_of(View::Develop, "edit", "lens"), item: "edit/lens".into(), present: vec![] }));
        assert_eq!(s.open.get("edit/noise"), Some(&false));
        assert_eq!(s.open.get("edit/tone"), Some(&true));
        // solo in the tray: every registered section of the tray in it closes – drawn or not – the zone stays
        assert!(s.apply(Command::OpenSolo { group: s.group_of(View::Develop, "edit", "tone"), item: "edit/tone".into(), present: vec![] }));
        let open_in_tray: Vec<&String> = s.open.iter().filter(|(k, v)| **v && k.starts_with("edit/")).map(|(k, _)| k).collect();
        assert_eq!(open_in_tray, vec!["edit/lens", "edit/tone"]);
        assert_eq!(s.open.get("edit/layer_mixer"), Some(&false), "not drawn (another photo), closed all the same");
        // all of the tray open: the zone is not touched
        s.apply(Command::SetAll { group: Group::Tray(View::Develop, "edit".into()), open: true, present: keys(&["new_one"]) });
        assert_eq!(s.open.get("edit/new_one"), Some(&true), "a section drawn now but not registered is a member too");
        assert_eq!(s.open.get("edit/noise"), Some(&false));
    }

    #[test]
    fn weights_and_resets() {
        let mut s = SectionsState::default();
        s.apply(Command::MoveToZone { view: View::Print, item: "darkroom-print/rand_rahmen".into(), target: Target::NewZone(Side::Left) });
        assert!(s.apply(Command::SetZoneWeights { view: View::Print, side: Side::Left, weights: vec![1.0, 4.0] }));
        assert_eq!(s.arrangement(View::Print).left.weights(), vec![1.0, 4.0]);
        assert!(!s.apply(Command::SetZoneWeights { view: View::Print, side: Side::Left, weights: vec![f32::NAN, -1.0] }), "broken weights are ignored");
        assert!(s.apply(Command::ResetZones(View::Print)));
        assert_eq!(s.arrangement(View::Print), Arrangement::default());
    }

    // ---- property tests: random command sequences

    /// xorshift64*: reproducible, no dependency.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
        fn chance(&mut self, p: f32) -> bool {
            (self.next() % 10_000) as f32 / 10_000.0 < p
        }
        fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
            &v[self.below(v.len())]
        }
        fn f(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (self.next() % 100_000) as f32 / 100_000.0 * (hi - lo)
        }
    }

    const TRAYS: [&str; 5] = ["edit", "info", "darkroom-dodge", "darkroom-print", "sensor"];

    /// A random subsequence of the register order of `tray` (what a photo shows), sometimes with a key not registered.
    fn random_present(r: &mut Rng, tray: &str) -> Vec<String> {
        let mut out: Vec<String> = registry::default_order(tray).into_iter().filter(|_| r.chance(0.8)).collect();
        if r.chance(0.1) {
            let at = r.below(out.len() + 1);
            out.insert(at, "from_a_newer_version".into());
        }
        out
    }

    fn random_key(r: &mut Rng, tray: &str, present: &[String]) -> String {
        if r.chance(0.03) {
            return "not_drawn_now".into();
        }
        let all = registry::default_order(tray);
        if !present.is_empty() && r.chance(0.8) {
            r.pick(present).clone()
        } else {
            r.pick(&all).clone()
        }
    }

    fn random_command(r: &mut Rng, s: &SectionsState) -> Command {
        let view = *r.pick(&View::ALL);
        let tray = r.pick(&TRAYS).to_string();
        let present = random_present(r, &tray);
        let key = random_key(r, &tray, &present);
        let it = if r.chance(0.02) { "edit/Bad Key".to_string() } else { item(&tray, &key) };
        let side = if r.chance(0.5) { Side::Left } else { Side::Right };
        match r.below(19) {
            0 | 1 => {
                let before = if r.chance(0.2) { None } else { Some(random_key(r, &tray, &present)) };
                Command::MoveBefore { tray, key, before, present }
            }
            2 => Command::ToTop { view, tray, key, present },
            3 => Command::ToDefaultPlace { tray, key },
            4 | 5 => {
                let target = match r.below(3) {
                    0 => Target::NewZone(side),
                    1 => Target::Zone { side, zone: r.below(3), index: r.below(5) },
                    _ => Target::Home,
                };
                Command::MoveToZone { view, item: it, target }
            }
            6 => {
                let before = if r.chance(0.3) { None } else { Some(random_key(r, &tray, &present)) };
                // mostly an item that is in a zone of the view
                let it = s.zones.get(&view).and_then(|a| {
                    let all: Vec<String> = [Side::Left, Side::Right].iter().flat_map(|s| a.side(*s).zones.iter().flat_map(|z| z.items.clone())).collect();
                    (!all.is_empty()).then(|| r.pick(&all).clone())
                });
                Command::Home { view, item: it.unwrap_or(it_or(&tray, &key)), before, present }
            }
            7 => {
                let offset = if r.chance(0.5) { None } else { Some([r.f(-900.0, 100.0), if r.chance(0.05) { f32::NAN } else { r.f(0.0, 800.0) }]) };
                Command::Float { view, tray, key, offset }
            }
            8 => Command::Dock { tray, key },
            9 => Command::MoveField { tray, key, offset: if r.chance(0.3) { None } else { Some([r.f(-900.0, 0.0), r.f(-50.0, 900.0)]) } },
            10 => Command::ResizeField { tray, key, height: if r.chance(0.3) { None } else { Some(if r.chance(0.1) { -5.0 } else { r.f(30.0, 900.0) }) } },
            11 => {
                // a tool's own groups: solo among the ones drawn
                let present: Vec<String> = (0..1 + r.below(4)).map(|i| format!("local/mask-{i}")).collect();
                let it = r.pick(&present).clone();
                Command::OpenSolo { group: Group::Local("masks".into()), item: it, present }
            }
            12 => Command::SetOpen { key: if r.chance(0.1) { format!("local/mask-{}", r.below(4)) } else { it }, open: r.chance(0.5) },
            13 => Command::OpenSolo { group: s.group_of(view, &tray, &key), item: item(&tray, &key), present },
            14 => {
                let group = s.group_of(view, &tray, &key);
                Command::SetAll { group, open: r.chance(0.5), present }
            }
            15 => {
                let n = 1 + r.below(3);
                Command::SetZoneWeights { view, side, weights: (0..n).map(|_| if r.chance(0.1) { f32::INFINITY } else { r.f(0.0, 8.0) }).collect() }
            }
            16 => Command::ResetZones(view),
            17 => {
                if r.chance(0.5) {
                    Command::SetFavorites((0..r.below(6)).map(|_| format!("tone.{}", r.below(4))).collect())
                } else {
                    let shown: Vec<String> = (0..r.below(6)).map(|_| format!("tone.{}", r.below(5))).collect();
                    let before = if r.chance(0.3) { None } else { Some(format!("tone.{}", r.below(5))) };
                    Command::MoveFavorite { id: format!("tone.{}", r.below(5)), before, shown }
                }
            }
            _ => {
                if r.chance(0.5) {
                    Command::SetSolo(r.chance(0.5))
                } else {
                    Command::SetArrows(r.chance(0.5))
                }
            }
        }
    }

    fn it_or(tray: &str, key: &str) -> String {
        item(tray, key)
    }

    /// The checks after every command besides [`SectionsState::check_invariants`]: the display order of every tray is
    /// a permutation of what is drawn; per view each drawn section is in exactly one place (tray, a zone, a field).
    fn check_places(s: &SectionsState, r: &mut Rng) -> Result<(), String> {
        for tray in TRAYS {
            let present = random_present(r, tray);
            let order = s.trays.get(tray).map(|l| l.order.clone()).unwrap_or_default();
            let d = display_order(&order, &present);
            let mut a = d.clone();
            a.sort();
            let mut b = present.clone();
            b.sort();
            if a != b {
                return Err(format!("{tray}: display order {d:?} is no permutation of {present:?}"));
            }
            for view in View::ALL {
                let shown = s.shown(view, tray, &present);
                let zones = s.arrangement(view);
                for k in &present {
                    let in_tray = shown.iter().filter(|x| *x == k).count();
                    let in_zone: usize = [Side::Left, Side::Right].iter().flat_map(|sd| zones.side(*sd).zones.iter()).map(|z| z.items.iter().filter(|i| **i == item(tray, k)).count()).sum();
                    let floating = usize::from(s.tray(tray).floating(k).is_some() && in_zone == 0);
                    if in_tray + in_zone + floating != 1 {
                        return Err(format!("{view:?} {tray}/{k}: tray {in_tray}, zone {in_zone}, field {floating}"));
                    }
                }
            }
        }
        Ok(())
    }

    fn seed() -> u64 {
        std::env::var("GRAINEO_PROPTEST_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(0x9e37_79b9_7f4a_7c15)
    }

    /// 10 000 random sequences of 1–200 commands (fixed seed, `GRAINEO_PROPTEST_SEED` to vary): after every command
    /// the invariants hold and solo leaves one open section in its group; after every 10th and the last one every
    /// section has one place per view; `normalize` changes nothing on such a state.
    #[test]
    fn random_command_sequences_keep_the_invariants() {
        let base = seed();
        for n in 0..10_000u64 {
            let mut r = Rng(base ^ (n.wrapping_mul(0x9e37_79b9_7f4a_7c15)) | 1);
            let mut s = SectionsState::default();
            let len = 1 + r.below(200);
            let mut log = Vec::new();
            for step in 0..len {
                let c = random_command(&mut r, &s);
                // the last five commands, for the message
                if log.len() == 5 {
                    log.remove(0);
                }
                log.push(c.clone());
                let solo = match &c {
                    Command::OpenSolo { group, item: it, present } => Some((group.clone(), present.clone(), it.clone())),
                    _ => None,
                };
                s.apply(c);
                if let Err(v) = s.check_invariants() {
                    panic!("sequence {n} (seed {base}): {v} after {:?}", log);
                }
                if let Some((group, present, it)) = solo {
                    // I5: the opened one is open, every other section of its group closed
                    let open: Vec<String> = s.members(&group, &present).into_iter().filter(|m| s.open.get(m) == Some(&true)).collect();
                    assert!(open.iter().all(|m| *m == it) && s.open.get(&it) == Some(&true), "sequence {n}: solo of {it} in {group:?} left {open:?} open");
                }
                // the places (costly): every 10th command and after the last one
                if step % 10 != 9 && step + 1 != len {
                    continue;
                }
                if let Err(e) = check_places(&s, &mut r) {
                    panic!("sequence {n} (seed {base}): {e} after {:?}", log);
                }
            }
            let mut t = s.clone();
            t.normalize();
            assert_eq!(t, s, "sequence {n}: normalize changed a valid state");
        }
    }

    /// Broken states (doubled sections, a field twice, empty and too many zones, broken weights and numbers) are
    /// repaired by `normalize`, which is idempotent.
    #[test]
    fn normalize_repairs_broken_states() {
        let mut r = Rng(seed() | 1);
        for n in 0..2_000 {
            let mut s = SectionsState::default();
            for _ in 0..r.below(40) {
                let c = random_command(&mut r, &s);
                s.apply(c);
            }
            // break it
            let tray = r.pick(&TRAYS).to_string();
            let l = s.tray_mut(&tray);
            l.order.push(String::new());
            if let Some(k) = l.order.first().cloned() {
                l.order.push(k);
            }
            l.floating.push(Floating { section: "tone".into(), offset: Some([f32::NAN, 0.0]), height: Some(f32::INFINITY) });
            l.floating.push(Floating { section: "tone".into(), offset: None, height: Some(-3.0) });
            let view = *r.pick(&View::ALL);
            let a = s.arrangement_mut(view);
            *a = Arrangement::default();
            a.left.home_w = f32::NAN;
            a.left.zones.push(Zone { w: -1.0, items: vec![] });
            a.left.zones.push(Zone { w: 2.0, items: keys(&["edit/noise", "edit/noise", "sensor/ansicht", "nonsense"]) });
            a.right.zones.push(Zone { w: 1.0, items: keys(&["edit/noise", "info/keywords"]) });
            a.right.zones.push(Zone { w: 1.0, items: keys(&["info/rating"]) });
            s.favorites.push(String::new());
            assert!(s.check_invariants().is_err(), "{n}: broken on purpose");
            s.normalize();
            if let Err(v) = s.check_invariants() {
                panic!("{n}: {v} after normalize: {s:?}");
            }
            assert_eq!(s.arrangement(view).zone_of("edit/noise").map(|z| z.0), Some(Side::Left), "{n}: the first place wins");
            let mut t = s.clone();
            t.normalize();
            assert_eq!(t, s, "{n}: normalize is idempotent");
        }
    }
}
