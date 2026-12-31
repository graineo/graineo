//! The series behind the list "Zusammengefügt" (`merge_finder.rs`), in groups: what was begun and is not merged yet ("Offen", kept by `merge_store.rs` until
//! it is merged or taken out), what the area was entered with and nobody changed ("Auswahl": the series selected in the
//! grid, or that of the photo at hand; only looking at one keeps nothing) and the finished stacks ("Fertig"). A series
//! not merged yet is shown like a stack, with its photos in place of the frames; several are merged one after the other
//! (`hdr_batch.rs`) while the area goes on.
//!
//! The list is made on entering and then only follows what becomes of its entries. This module owns it and the ⌘Z of
//! taking a series out; what lies on disk is the store's.

use eframe::egui;
use std::collections::{BTreeSet, HashSet};
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::bracket::Plan;
use crate::focus_panel;
use crate::hdr_ui::{Reach, Request, SourceRow};
use crate::library_ui::library_hdr::After;
use crate::merge_area::Stack;
use crate::merge_kind::{Kind, Recipe};
use crate::merge_store::{Photo, Record, Store};
use crate::{lr, App};

/// The search for something to merge waits until the selection rests.
const REST: Duration = Duration::from_millis(250);

/// One entry of the list.
#[derive(Clone, Debug, Default)]
pub(crate) struct Series {
    /// its own number, also in the store (0: a stack that was there already)
    pub id: u64,
    pub kind: Kind,
    /// the photos in the order they were taken; empty for a stack that was there already. One the library does not
    /// hold any more keeps its place ([`lost`])
    pub rows: Vec<SourceRow>,
    /// the stack made of them (image)
    pub merged: Option<i64>,
    /// the stack has its picture
    pub done: bool,
    /// the user changed or started it: it is kept
    pub begun: bool,
    /// nobody pointed at it: it was found in the folder (`merge_find.rs`)
    pub found: bool,
    /// the photo of the view that stands for a series not merged yet
    pub stand_in: i64,
    /// what the stack is to be made with
    pub settings: focus::Settings,
    /// the same for a bracket
    pub plan: Plan,
    /// the frame looked at last
    pub frame: Option<usize>,
    pub name: String,
    pub frames: usize,
    /// time of the first photo (order of the list)
    pub at: i64,
}

/// Is this the place of a photo the library does not hold any more? (Its path is only its name.)
pub(crate) fn lost(path: &std::path::Path) -> bool {
    !path.is_absolute()
}

fn lost_row(p: &Photo) -> SourceRow {
    SourceRow { file: p.file, image: p.image, path: p.name.clone().into(), name: p.name.clone(), format: String::new(), camera: None, time: None, iso: None, aperture: None, focal: None, capture: None, nanos: None, width: None, height: None }
}

impl Series {
    /// Are all its photos among those of `whole`?
    pub fn part_of(&self, whole: &Series) -> bool {
        let all: BTreeSet<i64> = whole.files().into_iter().collect();
        !self.rows.is_empty() && self.files().iter().all(|f| all.contains(f))
    }

    /// Nothing was done with it and it is only a part of `whole`?
    fn gives_way_to(&self, whole: &Series) -> bool {
        !self.begun && !self.done && self.merged.is_none() && self.rows.len() < whole.rows.len() && self.part_of(whole)
    }

    pub fn open(&self) -> bool {
        self.merged.is_none()
    }

    /// The photo shown for it.
    pub fn image(&self) -> i64 {
        self.merged.unwrap_or(self.stand_in)
    }

    fn files(&self) -> Vec<i64> {
        self.rows.iter().map(|r| r.file).collect()
    }

    /// Is there a photo to show it with?
    pub fn showable(&self) -> bool {
        self.merged.is_some() || self.rows.iter().any(|r| !lost(&r.path))
    }

    pub fn group(&self) -> Group {
        match (self.done, self.begun) {
            (true, _) => Group::Done,
            (false, true) => Group::Open,
            (false, false) if self.found => Group::Found,
            (false, false) => Group::Selection,
        }
    }

    pub fn used_rows(&self) -> Vec<SourceRow> {
        self.used()
    }

    fn used(&self) -> Vec<SourceRow> {
        if self.kind == Kind::Hdr {
            return self.rows.iter().filter(|r| self.plan.uses(r.file)).cloned().collect();
        }
        let out: BTreeSet<usize> = self.settings.left_out.iter().flatten().copied().collect();
        self.rows.iter().enumerate().filter(|(i, _)| !out.contains(i)).map(|(_, r)| r.clone()).collect()
    }

    /// How many of its photos go into it.
    pub fn used_count(&self) -> usize {
        if self.rows.is_empty() { self.frames } else { self.used().len() }
    }

    /// The photos its merge is made of, as the library keeps them: a stack all, a bracket those used.
    fn sources(&self) -> Vec<SourceRow> {
        if self.kind == Kind::Hdr { self.used() } else { self.rows.clone() }
    }

    /// A photo it needs is not there: said why.
    fn missing(&self) -> Option<String> {
        let used = self.used();
        if let Some(r) = used.iter().find(|r| lost(&r.path)) {
            return Some(crate::trf!("{a} fehlt", a = r.name));
        }
        match crate::hdr_ui::reach(&used) {
            Reach::Missing(name) => Some(crate::trf!("{a} ist nicht erreichbar.", a = name)),
            _ => None,
        }
    }

    /// Another photo to show it with, when the file of the one so far is away.
    fn other_stand_in(&self) -> Option<i64> {
        self.rows.iter().find(|r| self.open() && r.image == self.stand_in && away(r))?;
        nearest_middle(&self.rows, |r| !away(r))
    }

    /// Why it cannot be merged now.
    pub fn refusal(&self) -> Option<String> {
        self.missing().or_else(|| crate::hdr_ui::refusal_of(self.kind, &self.used()))
    }

    /// Without the photos that are left out and not there: nothing could read them. The settings count the others.
    fn without_missing(&mut self) {
        if self.kind == Kind::Hdr {
            return;
        }
        let out: BTreeSet<usize> = self.settings.left_out.iter().flatten().copied().collect();
        let gone = |i: usize, r: &SourceRow| out.contains(&i) && away(r);
        let rows: Vec<SourceRow> = self.rows.iter().enumerate().filter(|(i, r)| !gone(*i, r)).map(|(_, r)| r.clone()).collect();
        if rows.len() == self.rows.len() {
            return;
        }
        let was = std::mem::replace(&mut self.rows, rows);
        let from: Vec<i64> = was.iter().map(|r| r.file).collect();
        let to = self.files();
        self.settings = crate::library_ui::library_merge_add::moved(&self.settings, &from, &to);
        self.frame = self.frame.and_then(|i| from.get(i)).and_then(|f| to.iter().position(|t| t == f));
        self.frames = self.rows.len();
    }

    /// With these photos too; what is left out and set stays.
    fn with(&self, new: &[SourceRow]) -> Series {
        let mut rows = self.rows.clone();
        rows.extend(new.iter().filter(|r| !self.rows.iter().any(|h| h.file == r.file)).cloned());
        if self.kind == Kind::Focus {
            crate::hdr_ui::in_order(&mut rows);
        }
        let n = of_kind(self.kind, rows, self.stand_in);
        let to: Vec<i64> = n.rows.iter().map(|r| r.file).collect();
        let settings = crate::library_ui::library_merge_add::moved(&self.settings, &self.files(), &to);
        let frame = self.frame.and_then(|i| self.rows.get(i)).and_then(|r| to.iter().position(|t| *t == r.file));
        Series { rows: n.rows, name: n.name, frames: n.frames, at: n.at, settings, frame, begun: true, ..self.clone() }
    }

    fn request(&self) -> Option<Request> {
        if self.kind == Kind::Hdr {
            let r = crate::hdr_ui::request(self.used()).ok()?;
            return Some(Request { recipe: Recipe::Hdr(self.plan.settings_for(&r.rows)), ..r });
        }
        let r = crate::hdr_ui::focus_request(self.rows.clone()).ok()?;
        Some(Request { recipe: Recipe::Focus(self.settings.clone()), ..r })
    }

    fn record(&self) -> Option<Record> {
        let photos = self.rows.iter().map(|r| Photo { file: r.file, image: r.image, name: r.name.clone() }).collect();
        let settings = if self.kind == Kind::Hdr { serde_json::to_value(&self.plan) } else { serde_json::to_value(&self.settings) };
        Some(Record { id: self.id, kind: self.kind, photos, settings: settings.ok()?, frame: self.frame, captured: self.at })
    }

    /// The series kept as `r`; `None`: settings not known here.
    fn of_record(r: &Record, rows: Vec<SourceRow>) -> Option<Series> {
        let new = Series { id: r.id, begun: true, frame: r.frame, at: r.captured, stand_in: middle(&rows), ..of_kind(r.kind, rows, 0) };
        Some(match r.kind {
            Kind::Hdr => Series { plan: serde_json::from_value(r.settings.clone()).ok()?, ..new },
            Kind::Focus => Series { settings: serde_json::from_value(r.settings.clone()).ok()?, ..new },
        })
    }
}

/// The photo nearest to the middle that the library holds.
fn middle(rows: &[SourceRow]) -> i64 {
    nearest_middle(rows, |r| !lost(&r.path)).unwrap_or(0)
}

fn nearest_middle(rows: &[SourceRow], fits: impl Fn(&SourceRow) -> bool) -> Option<i64> {
    let m = rows.len() / 2;
    rows.iter().enumerate().filter(|(_, r)| fits(r)).min_by_key(|(i, _)| i.abs_diff(m)).map(|(_, r)| r.image)
}

/// Is the file of this photo known to be away?
fn away(r: &SourceRow) -> bool {
    lost(&r.path) || matches!(crate::hdr_ui::reach(std::slice::from_ref(r)), Reach::Missing(_))
}

/// "DSC_0101 … DSC_0123"
fn title(rows: &[SourceRow]) -> String {
    let stem = |r: &SourceRow| r.name.rsplit_once('.').map_or(r.name.clone(), |(a, _)| a.to_string());
    match rows {
        [] => String::new(),
        [one] => stem(one),
        [first, .., last] => format!("{} … {}", stem(first), stem(last)),
    }
}

/// The entry of the photos `rows` as a bracket (dark to bright) or a stack.
pub(crate) fn of_kind(kind: Kind, mut rows: Vec<SourceRow>, stand_in: i64) -> Series {
    if kind == Kind::Focus {
        return of_rows(rows, stand_in);
    }
    let mut by_time = rows.clone();
    crate::hdr_ui::in_order(&mut by_time);
    crate::bracket::by_exposure(&mut rows);
    Series { kind, name: title(&by_time), at: by_time.first().and_then(|r| r.capture).unwrap_or(0), ..of_rows(rows, stand_in) }
}

/// The entry of the photos `rows`.
pub(crate) fn of_rows(rows: Vec<SourceRow>, stand_in: i64) -> Series {
    Series { id: crate::undo_order::tick(), kind: Kind::Focus, name: title(&rows), frames: rows.len(), at: rows.first().and_then(|r| r.capture).unwrap_or(0), rows, stand_in, ..Default::default() }
}

/// The parts of the list, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Group {
    Open,
    Selection,
    Found,
    Done,
}

impl Group {
    const ALL: [Group; 4] = [Group::Open, Group::Selection, Group::Found, Group::Done];

    /// What is not merged yet.
    pub const OPEN: [Group; 3] = [Group::Open, Group::Selection, Group::Found];

    pub fn title(self) -> &'static str {
        match self {
            Group::Open => "Offen",
            Group::Selection => "Auswahl",
            Group::Found => "Im Ordner",
            Group::Done => "Fertig",
        }
    }
}

/// What was selected last, and since when: the folder is searched for series when the selection rests.
#[derive(Default)]
struct Probe {
    seen: (bool, Option<i64>, usize, i64, u64),
    since: Option<Instant>,
}

/// A series taken out, or as it was before it got more photos, for ⌘Z.
struct Removed {
    stamp: u64,
    series: Series,
    place: usize,
    /// it is still there, changed
    changed: bool,
}

#[derive(Default)]
pub(crate) struct List {
    pub entries: Vec<Series>,
    pub at: usize,
    /// version of the library the entries were compared with
    version: u64,
    probe: Probe,
    store: Store,
    removed: Vec<Removed>,
}

impl List {
    pub fn current(&self) -> Option<&Series> {
        self.entries.get(self.at)
    }

    pub fn storing(&self) -> bool {
        self.store.storing()
    }

    /// When the series ⌘Z would bring back was taken out.
    pub fn removed_at(&self) -> Option<u64> {
        self.removed.last().map(|r| r.stamp)
    }

    /// The entries group by group.
    fn listed(&self) -> Vec<(Group, Vec<usize>)> {
        Group::ALL
            .into_iter()
            .map(|g| (g, (0..self.entries.len()).filter(|k| self.entries[*k].group() == g).collect::<Vec<_>>()))
            .filter(|(_, v)| !v.is_empty())
            .collect()
    }

    /// Keep entry `k` as it is now, when it was begun.
    fn keep(&mut self, k: usize) {
        if let Some(r) = self.entries.get(k).filter(|s| s.begun && !s.done).and_then(Series::record) {
            self.store.put(r);
        }
    }

    /// The user changed the series at hand.
    pub fn changed(&mut self, settings: focus::Settings) {
        let at = self.at;
        if let Some(s) = self.entries.get_mut(at) {
            (s.settings, s.begun) = (settings, true);
            self.keep(at);
        }
    }

    /// The same for a bracket (`rows`: its photos are others now).
    pub fn planned(&mut self, plan: Plan, rows: Option<Vec<SourceRow>>) {
        let at = self.at;
        if let Some(s) = self.entries.get_mut(at) {
            (s.plan, s.begun) = (plan, true);
            if let Some(mut rows) = rows {
                crate::bracket::by_exposure(&mut rows);
                (s.frames, s.rows) = (rows.len(), rows);
            }
            self.keep(at);
        }
    }

    /// The unmerged series `was` with more photos, wherever it stands in the list; its place.
    pub fn add_photos(&mut self, was: Series, new: &[SourceRow]) -> usize {
        let k = self.entries.iter().position(|s| s.id == was.id).unwrap_or_else(|| {
            self.entries.push(was);
            self.entries.len() - 1
        });
        let was = self.entries[k].clone();
        self.entries[k] = was.with(new);
        self.removed.push(Removed { stamp: crate::undo_order::tick(), series: was, place: k, changed: true });
        self.keep(k);
        k
    }

    /// The series `id` in the list, `s` put there when it is not; its place.
    pub fn place_of(&mut self, s: Series) -> usize {
        self.entries.iter().position(|e| e.id == s.id || same(e, &s)).unwrap_or_else(|| {
            self.entries.push(s);
            self.entries.len() - 1
        })
    }

    /// What the bracket at hand is made with goes for all brackets not merged yet; their frames stay theirs.
    pub fn plan_for_all(&mut self) {
        let Some(from) = self.current().map(|s| s.plan.settings.clone()) else { return };
        for k in 0..self.entries.len() {
            let s = &mut self.entries[k];
            if s.open() && s.kind == Kind::Hdr && s.plan.settings != from {
                (s.plan.settings, s.begun) = (from.clone(), true);
                self.keep(k);
            }
        }
    }

    /// How many brackets are not merged yet.
    pub fn open_brackets(&self) -> usize {
        self.entries.iter().filter(|s| s.open() && s.kind == Kind::Hdr).count()
    }

    /// Frame `i` of the series at hand is looked at.
    pub fn looked_at(&mut self, i: usize) {
        let at = self.at;
        if let Some(s) = self.entries.get_mut(at).filter(|s| s.frame != Some(i)) {
            s.frame = Some(i);
            self.keep(at);
        }
    }

    /// What is finished is not kept any longer.
    fn forget_done(&mut self) {
        let done: HashSet<u64> = self.entries.iter().filter(|s| s.done && s.merged.is_some()).map(|s| s.id).collect();
        self.store.remove(|r| done.contains(&r.id));
    }

    /// Series the search in the folder came up with; those in the list already stay as they are. The one at hand stays it.
    /// One it is a part of comes the next time the area opens; the other parts of a whole give way to it.
    fn add_found(&mut self, found: Vec<Series>) {
        let mut new: Vec<Series> = found.into_iter().filter(|f| !self.entries.iter().any(|e| same(e, f)) && !self.current().is_some_and(|e| e.gives_way_to(f))).collect();
        if new.is_empty() {
            return;
        }
        let at = self.current().map(|s| s.id);
        self.entries.retain(|e| !new.iter().any(|f| e.gives_way_to(f)));
        new.iter_mut().for_each(|s| s.found = true);
        self.entries.extend(new);
        self.entries.sort_by_key(|s| s.at);
        self.at = at.and_then(|id| self.entries.iter().position(|s| s.id == id)).unwrap_or(0);
    }

    /// Does the photo `active` stand for the series at hand? Another one of its photos takes over as that: when a stack is
    /// made, its photos fold up in the grid and the top one is active before the stack itself is in the list.
    fn stands_for(&mut self, active: Option<i64>) -> bool {
        let Some((s, a)) = self.entries.get_mut(self.at).filter(|s| s.showable()).zip(active) else { return false };
        if s.merged.is_none() && s.rows.iter().any(|r| r.image == a) {
            s.stand_in = a;
        }
        s.image() == a
    }

    /// Take the series found on entering and those kept, with `active` as the photo at hand (`chosen`: photos were
    /// selected); returns the photo to show.
    fn take(&mut self, found: Vec<Series>, kept: Vec<Series>, active: Option<i64>, chosen: bool, version: u64) -> Option<i64> {
        let newest = kept.last().map(|s| s.id);
        let mut entries: Vec<Series> = found.into_iter().filter(|f| !kept.iter().any(|k| same(f, k))).collect();
        entries.extend(kept);
        entries.sort_by_key(|s| s.at);
        let holds = |s: &Series| s.open() && active.is_some_and(|a| s.stand_in == a || s.rows.iter().any(|r| r.image == a));
        let first = |f: &dyn Fn(&Series) -> bool| entries.iter().position(|s| s.showable() && f(s));
        self.at = first(&|s| s.merged.is_some() && s.merged == active)
            .or_else(|| first(&|s| chosen && !s.begun && holds(s)))
            .or_else(|| first(&holds))
            .or_else(|| first(&|s| s.open() && !s.begun))
            .or_else(|| first(&|s| Some(s.id) == newest))
            .or_else(|| first(&Series::open))
            .or_else(|| first(&|_| true))
            .unwrap_or(0);
        (self.entries, self.version) = (entries, version);
        self.current().filter(|s| s.showable()).map(Series::image)
    }
}

/// The same stack, or one of the same photos?
fn same(a: &Series, b: &Series) -> bool {
    let set = |s: &Series| s.files().into_iter().collect::<BTreeSet<i64>>();
    a.merged.is_some() && a.merged == b.merged || !a.rows.is_empty() && set(a) == set(b)
}

/// What a row of the list says on the right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Stand {
    Open(usize),
    /// a photo it needs is not there
    Missing,
    Running(f32),
    Waiting,
    Done,
}

/// Is the first picture of the merged photo `file` still being computed, or waiting for its turn?
fn at_work(file: i64) -> bool {
    crate::hdr_batch::pending(file) || crate::hdr_ui::creating(file) || crate::hdr_ui::job_alive(file)
}

/// How far the merged photo `file` is.
pub(crate) fn stand_of(file: i64) -> Stand {
    if let Some(j) = crate::merge_jobs::jobs().iter().find(|j| j.file == file) {
        return Stand::Running(j.overall);
    }
    if at_work(file) { Stand::Waiting } else { Stand::Done }
}

impl App {
    pub(crate) fn merge_series_targets(&self) -> Vec<i64> {
        if self.in_grid() { self.lib.target_images() } else { self.active_photo().into_iter().collect() }
    }

    /// Read what is kept, once the library is open.
    fn merge_series_open(&mut self) {
        let store = &mut self.merge_area.series.store;
        if store.opened() {
            return;
        }
        let Some(library) = self.lib.library_uid() else { return };
        // (a backup being looked at has its own photos)
        if rawdev::merged::other_library() { store.open_empty() } else { store.open(library::data_dir().join(crate::merge_store::FILE), library) }
    }

    /// Each frame outside the area: look for series in the folder once the selection rests.
    pub(crate) fn merge_series_probe(&mut self, ctx: &egui::Context) {
        if crate::browser::ACTIVE {
            return;
        }
        if let Some(e) = self.merge_area.series.store.take_error() {
            self.status = crate::trf!("Offene Reihen nicht gespeichert: {e}", e = e);
        }
        if self.merge_area_active() {
            return;
        }
        let (len, mix) = if self.in_grid() { self.lib.selection_mark() } else { (0, 0) };
        let seen = (self.in_grid(), self.active_photo(), len, mix, self.lib.list_version());
        let p = &mut self.merge_area.series.probe;
        if p.seen != seen {
            (p.seen, p.since) = (seen, Some(Instant::now()));
        }
        let Some(since) = p.since else { return };
        if since.elapsed() < REST {
            ctx.request_repaint_after(REST);
            return;
        }
        self.merge_series_open();
        self.merge_find_start(ctx);
        self.merge_area.series.probe.since = None;
    }

    /// The photos as they are in the library now.
    fn merge_series_rows(&self, photos: &[Photo]) -> Vec<SourceRow> {
        photos.iter().map(|p| self.lib.merge_row(p.file, p.image).unwrap_or_else(|| lost_row(p))).collect()
    }

    fn merge_series_kept(&self) -> Vec<Series> {
        self.merge_area.series.store.records().iter().filter_map(|r| Series::of_record(r, self.merge_series_rows(&r.photos))).collect()
    }

    /// The area opens: find what it is about and show it.
    /// `wanted`: with this merged photo, not with the one at hand.
    pub(crate) fn merge_series_enter(&mut self, wanted: Option<i64>) {
        self.merge_series_open();
        let targets = wanted.map_or_else(|| self.merge_series_targets(), |w| vec![w]);
        let mut found = self.lib.merge_series_of(&targets);
        // (of the merged photos only the one at hand: the others are in the list of the library, `merge_finder.rs`)
        let at_hand = wanted.or_else(|| self.active_photo());
        found.retain(|s| s.merged.is_none() || s.merged == at_hand);
        if let Some(m) = at_hand.filter(|w| !found.iter().any(|s| s.merged == Some(*w))).and_then(|w| self.lib.merges.get(w)) {
            found.push(crate::merge_finder::of_merge(m));
        }
        found.iter_mut().for_each(|s| s.done = s.merged.is_some());
        // (photos selected: only they are meant)
        if targets.len() < 2 {
            let active = wanted.or_else(|| self.active_photo());
            for mut s in self.merge_area.find.take() {
                found.retain(|e| !e.gives_way_to(&s));
                if !found.iter().any(|f| same(f, &s)) {
                    s.found = !s.rows.iter().any(|r| Some(r.image) == active);
                    found.push(s);
                }
            }
        }
        let mut kept = self.merge_series_kept();
        for s in &mut kept {
            s.merged = self.lib.existing_merge(s.kind, &s.sources()).map(|m| m.0);
            s.done = s.merged.and_then(|i| self.lib.file_of_image(i)).is_some_and(|f| !at_work(f));
        }
        let active = wanted.or_else(|| self.active_photo());
        let show = self.merge_area.series.take(found, kept, active, targets.len() > 1, self.lib.list_version());
        self.merge_area.series.forget_done();
        let here = self.lib.merges_here();
        self.merge_area.finder.enter(here);
        if let Some(i) = self.merge_area.series.current().filter(|s| s.group() == Group::Done).and_then(|s| s.merged) {
            self.merge_area.finder.opened(i);
        }
        if let Some(image) = show.filter(|i| Some(*i) != self.active_photo() && self.merge_series_suits(&targets)) {
            self.lib.look_at(image);
        }
    }

    /// The merged photo `image` in the open area; the list takes it in when it does not hold it.
    pub(crate) fn merge_series_open_merged(&mut self, image: i64) {
        let l = &mut self.merge_area.series;
        let k = l.entries.iter().position(|s| s.merged == Some(image));
        let Some(k) = k.or_else(|| self.lib.merges.get(image).map(crate::merge_finder::of_merge).map(|s| {
            // (those only looked at before are in the list of the library)
            l.entries.retain(|e| !(e.done && e.rows.is_empty()));
            l.entries.push(s);
            l.entries.len() - 1
        })) else { return };
        self.merge_series_show(k);
    }

    /// The area closes.
    pub(crate) fn merge_series_leave(&mut self) {
        let l = &mut self.merge_area.series;
        l.forget_done();
        // (looked up again: what was begun meanwhile counts)
        l.probe.since = Some(Instant::now());
        self.merge_find_again();
    }

    /// Show entry `k` in the area.
    pub(crate) fn merge_series_show(&mut self, k: usize) {
        self.merge_area.series.at = k;
        let l = &self.merge_area.series;
        if let Some(i) = l.current().filter(|s| s.group() == Group::Done).and_then(|s| s.merged) {
            self.merge_area.finder.opened(i);
        }
        let Some(image) = l.current().filter(|s| s.showable()).map(Series::image) else { return };
        self.lib.look_at(image);
        self.sync_source(false);
    }

    /// Each frame in the area: stacks made or taken back meanwhile, photos gone or back. Returns whether the photo at
    /// hand belongs to the list (or is a stack of its own).
    pub(crate) fn merge_series_step(&mut self) -> bool {
        // (a row must not move away under the pointer)
        if !self.merge_area.finder.pointed && self.lib.selection_mark().0 < 2 {
            let found = self.merge_area.find.take();
            self.merge_area.series.add_found(found);
        }
        let version = self.lib.list_version();
        if self.merge_area.series.version != version {
            let mut list = std::mem::take(&mut self.merge_area.series.entries);
            let at = self.merge_area.series.at;
            let before = list.get(at).map(Series::image);
            let mut again = Vec::new();
            for (k, s) in list.iter_mut().enumerate() {
                if !s.rows.is_empty() {
                    let photos: Vec<Photo> = s.rows.iter().map(|r| Photo { file: r.file, image: r.image, name: r.name.clone() }).collect();
                    s.rows = self.merge_series_rows(&photos);
                    if !s.rows.iter().any(|r| r.image == s.stand_in && !lost(&r.path)) && self.lib.file_of_image(s.stand_in).is_none() {
                        s.stand_in = middle(&s.rows);
                    }
                }
                let was = s.merged;
                s.merged = match s.merged {
                    Some(i) if self.lib.merged_image_kind(i).is_some() => Some(i),
                    _ if s.rows.is_empty() => None,
                    _ => self.lib.existing_merge(s.kind, &s.sources()).map(|m| m.0),
                };
                if s.merged.is_none() && was.is_some() {
                    // cancelled, or taken back: it goes on as it was begun
                    s.done = false;
                    again.push(k);
                }
            }
            // (a stack taken out that had no series of its own leaves the list)
            let gone = |s: &Series| s.merged.is_none() && s.rows.is_empty();
            let current_gone = list.get(at).is_some_and(gone);
            let shift = list.iter().take(at).filter(|s| gone(s)).count();
            let l = &mut self.merge_area.series;
            (l.version, l.entries) = (version, list);
            again.into_iter().for_each(|k| l.keep(k));
            l.entries.retain(|s| !gone(s));
            l.at = at - shift.min(at);
            let now = l.current().map(Series::image);
            if !current_gone && now.is_some() && now != before {
                self.merge_series_show(self.merge_area.series.at);
            }
        }
        for k in 0..if self.merge_area.finder.pointed { 0 } else { self.merge_area.series.entries.len() } {
            let s = &self.merge_area.series.entries[k];
            let Some(file) = s.merged.filter(|_| !s.done).and_then(|i| self.lib.file_of_image(i)) else { continue };
            if !at_work(file) && rawdev::merged::has_cached(file) {
                self.merge_area.series.entries[k].done = true;
            }
        }
        if let Some(other) = self.merge_area.series.current().and_then(Series::other_stand_in) {
            let at = self.merge_area.series.at;
            self.merge_area.series.entries[at].stand_in = other;
            self.merge_series_show(at);
        }
        let active = self.active_photo();
        if self.merge_area.series.stands_for(active) {
            return true;
        }
        self.active_merged().is_some()
    }

    /// The series at hand as a stack, until one is made of it.
    pub(crate) fn merge_series_stack(&self) -> Option<Stack> {
        let s = self.merge_area.series.current().filter(|s| s.kind == Kind::Focus && !s.rows.is_empty() && Some(s.image()) == self.active_photo())?;
        let info = crate::hdr_paint::Info::of_series(&s.name, &s.rows);
        let (settings, report) = (s.settings.clone(), focus::Report::default());
        Some(Stack { draft: focus_panel::Draft::of(&info, &settings, &report), info, settings, report, open: s.open() })
    }

    /// Make the stack of the series at hand, or of all that have none.
    pub(crate) fn merge_series_start(&mut self, all: bool) {
        let skip = all && crate::merge_unfit::skipped_by_itself();
        let l = &mut self.merge_area.series;
        let wanted = if all { 0..l.entries.len() } else { l.at..(l.at + 1).min(l.entries.len()) };
        let mut reqs: Vec<Request> = Vec::new();
        for k in wanted {
            let s = &mut l.entries[k];
            if !s.open() || s.refusal().is_some() {
                continue;
            }
            s.without_missing();
            s.settings.skip_unfit |= skip && s.kind == Kind::Focus;
            let Some(r) = s.request() else { continue };
            s.begun = true;
            l.keep(k);
            reqs.push(r);
        }
        match reqs.len() {
            0 => {}
            1 => self.lib.start_merge(reqs.remove(0), After::Area),
            _ => self.lib.start_merge_batch(reqs, After::Area),
        }
    }

    /// The photos at hand are to become a `kind`.
    pub(crate) fn merge_series_becomes(&mut self, kind: Kind) {
        let l = &mut self.merge_area.series;
        let at = l.at;
        let Some(s) = l.entries.get_mut(at).filter(|s| s.open() && s.kind != kind) else { return };
        let mut rows = s.rows.clone();
        crate::hdr_ui::in_order(&mut rows);
        (s.kind, s.rows, s.frame, s.begun) = (kind, of_kind(kind, rows, s.stand_in).rows, None, true);
        l.keep(at);
    }

    /// Can the series at hand be thrown away: nothing was merged of it yet?
    pub(crate) fn merge_series_discardable(&self) -> bool {
        self.merge_area.series.current().is_some_and(|s| !s.done && !s.rows.is_empty())
    }

    /// "Verwerfen": the series at hand leaves the list, back to its photos.
    pub(crate) fn merge_series_discard(&mut self) {
        if !self.merge_area.series.entries.is_empty() && self.merge_series_take_out(self.merge_area.series.at) {
            self.switch_area(crate::area_nav::Area::Photos);
        }
    }

    /// × in the list: the series leaves it; the next one follows when it was the one at hand.
    pub(crate) fn merge_series_drop(&mut self, k: usize) {
        let current = k == self.merge_area.series.at;
        if current && !self.merge_area.series.entries.iter().enumerate().any(|(i, s)| i != k && s.showable()) {
            self.merge_series_discard();
            return;
        }
        if !self.merge_series_take_out(k) || !current {
            return;
        }
        let l = &self.merge_area.series;
        let next = (0..l.entries.len()).filter(|i| l.entries[*i].showable()).min_by_key(|i| (i.abs_diff(k), *i < k));
        if let Some(i) = next {
            self.merge_series_show(i);
        }
    }

    /// Entry `k` out of the list and the store, its computation stopped. Its photos stay as they are. `false`: its
    /// picture was there already; it is a finished stack now.
    fn merge_series_take_out(&mut self, k: usize) -> bool {
        let file = self.merge_area.series.entries.get(k).and_then(|s| s.merged).and_then(|i| self.lib.file_of_image(i));
        if let Some(f) = file {
            let ready = rawdev::merged::has_cached(f);
            if !crate::hdr_batch::skip(f) {
                crate::hdr_ui::cancel(f);
            }
            if ready {
                return false;
            }
        }
        let l = &mut self.merge_area.series;
        if k >= l.entries.len() {
            return false;
        }
        let series = l.entries.remove(k);
        if k < l.at {
            l.at -= 1;
        }
        l.at = l.at.min(l.entries.len().saturating_sub(1));
        if !series.rows.is_empty() {
            let id = series.id;
            l.store.remove(|r| r.id == id);
            l.removed.push(Removed { stamp: crate::undo_order::tick(), series, place: k, changed: false });
        }
        true
    }

    /// ⌘Z of taking a series out: back to its place, and shown when the area is open.
    pub(crate) fn merge_series_restore(&mut self) {
        let Some(Removed { series, place, changed, .. }) = self.merge_area.series.removed.pop() else { return };
        let photos: Vec<Photo> = series.rows.iter().map(|r| Photo { file: r.file, image: r.image, name: r.name.clone() }).collect();
        let rows = self.merge_series_rows(&photos);
        // (cancelled, its stack may be on its way out still: it follows with the next reading of the library)
        let series = Series { stand_in: if self.lib.file_of_image(series.stand_in).is_some() { series.stand_in } else { middle(&rows) }, rows, ..series };
        let series = Series { merged: self.lib.existing_merge(series.kind, &series.sources()).map(|m| m.0), ..series };
        if let Some(r) = series.record().filter(|_| series.begun) {
            self.merge_area.series.store.put(r);
        } else if changed {
            self.merge_area.series.store.remove(|r| r.id == series.id);
        }
        if !self.merge_area_active() {
            self.merge_area.series.probe.since = Some(Instant::now());
            return;
        }
        let l = &mut self.merge_area.series;
        let there = l.entries.iter().position(|s| changed && s.id == series.id);
        let k = there.unwrap_or(place.min(l.entries.len()));
        l.entries.splice(k..k + there.is_some() as usize, [series]);
        self.merge_series_show(k);
    }

    pub(crate) fn merge_series_stand(&self, s: &Series) -> Stand {
        let Some(file) = s.merged.and_then(|i| self.lib.file_of_image(i)) else {
            return if s.missing().is_some() { Stand::Missing } else { Stand::Open(s.frames) };
        };
        stand_of(file)
    }

    /// The card's part above the frames: the list (`merge_finder.rs`) and what goes for all that is open.
    pub(crate) fn merge_series_card(&mut self, ui: &mut egui::Ui) {
        self.merge_finder_arrange(ui.ctx());
        let overview = crate::merge_area_panels::heading_button(ui, "Zusammengefügt", lr::Icon::SquaresFour, "Übersicht");
        ui.add_space(4.0);
        let mut pick = self.merge_finder_head(ui);
        pick = self.merge_finder_list(ui).or(pick).or(overview.then_some(crate::merge_finder::Pick::Overview));
        if self.merge_area.series.entries.iter().filter(|s| s.open()).count() > 1 {
            ui.add_space(6.0);
            let busy = crate::hdr_batch::active();
            if self.merge_area.series.entries.iter().any(|s| s.open() && s.kind == Kind::Focus) {
                self.merge_unfit_switch(ui);
                ui.add_space(6.0);
            }
            let b = ui.add_enabled_ui(!busy, |ui| lr::secondary_button_full(ui, None, "Alle zusammenfügen")).inner;
            if busy {
                lr::hover_tip(ui, &b, crate::tr(crate::hdr_batch::RUNNING));
            }
            if b.clicked() {
                self.merge_series_start(true);
            }
        }
        self.merge_series_more(ui);
        ui.add_space(12.0);
        if let Some(p) = pick {
            self.merge_finder_picked(p);
        }
    }

    /// For `GRAINEO_MERGE_AREA_TRACE`: the list, group by group (`*` = the one at hand).
    pub(crate) fn merge_series_trace(&self) -> String {
        let l = &self.merge_area.series;
        let name = |k: &usize| format!("{}{}", l.entries[*k].name.replace(" … ", "…"), if *k == l.at { "*" } else { "" });
        let groups: Vec<String> = l.listed().iter().map(|(g, v)| format!("{g:?}[{}]", v.iter().map(name).collect::<Vec<_>>().join(", "))).collect();
        format!("series={} kept={}", if groups.is_empty() { "none".into() } else { groups.join(" ") }, l.store.records().len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (a file that is there: whether it is, is looked up meanwhile, for all tests alike)
    fn photo(n: i64) -> SourceRow {
        let dir = sysdirs::temp_dir().join(format!("merge-series-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("A{n:03}.DNG"));
        if !path.exists() {
            sysdirs::vfs::write(&path, b"x").unwrap();
        }
        SourceRow { file: n, image: n, path, name: format!("A{n:03}.DNG"), format: "DNG".into(), camera: Some("Cam".into()), time: Some(0.01), iso: Some(100), aperture: Some(5.6), focal: Some(100.0), capture: Some(100 + n), nanos: None, width: Some(60), height: Some(40) }
    }

    fn series(files: std::ops::Range<i64>, stand_in: i64) -> Series {
        of_rows(files.map(photo).collect(), stand_in)
    }

    fn done(image: i64) -> Series {
        Series { merged: Some(image), done: true, name: "F".into(), frames: 5, ..Default::default() }
    }

    fn begun(s: Series) -> Series {
        Series { begun: true, ..s }
    }

    fn list() -> Vec<Series> {
        vec![done(90), series(1..5, 1), series(11..14, 12)]
    }

    #[test]
    fn the_photo_at_hand_chooses_the_entry() {
        let mut l = List::default();
        assert_eq!((l.take(list(), vec![], Some(90), false, 1), l.at), (Some(90), 0));
        assert_eq!((l.take(list(), vec![], Some(13), false, 1), l.at), (Some(12), 2), "any photo of the series");
        assert_eq!((l.take(list(), vec![], Some(77), false, 1), l.at), (Some(1), 1), "else the first one to merge");
        assert_eq!(l.take(Vec::new(), vec![], None, false, 1), None);
    }

    #[test]
    fn photos_added_keep_what_was_set() {
        let mut l = List::default();
        l.take(list(), vec![], Some(2), false, 1);
        let k = l.at;
        l.entries[k].settings.left_out = Some(vec![3]);
        l.entries[k].frame = Some(0);
        let was = l.entries[k].clone();
        assert_eq!(l.add_photos(was.clone(), &[photo(6), photo(0), photo(2)]), k);
        let now = &l.entries[k];
        assert_eq!(now.files(), [0, 1, 2, 3, 4, 6], "in the order they were taken, none twice");
        assert_eq!((now.settings.left_out.clone(), now.frame, now.begun, now.id), (Some(vec![4]), Some(1), true, was.id));
        let r = l.removed.last().unwrap();
        assert!(r.changed && r.series.files() == was.files());
        // it left the list meanwhile (the area was closed): back as it was, with the photos
        l.entries.remove(k);
        let k = l.add_photos(was, &[photo(6)]);
        assert_eq!(l.entries[k].files(), [1, 2, 3, 4, 6]);
    }

    #[test]
    fn a_series_begun_comes_back_once() {
        let mut l = List::default();
        let kept = || vec![begun(series(21..25, 22)), begun(series(1..5, 3))];
        // the same photos were found again: the series begun stands for them
        l.take(list(), kept(), Some(2), false, 1);
        assert_eq!(l.entries.len(), 4);
        assert_eq!((l.current().unwrap().begun, l.current().unwrap().stand_in), (true, 3));
        // a part of it selected on purpose is meant so
        l.take(vec![series(1..4, 2)], kept(), Some(2), true, 1);
        assert_eq!((l.current().unwrap().begun, l.current().unwrap().rows.len()), (false, 3));
        // nothing at hand: the one changed last
        l.take(vec![], kept(), Some(77), false, 1);
        assert_eq!(l.current().unwrap().stand_in, 3);
        // its stack is there: one entry, not two
        let made = Series { merged: Some(90), done: true, ..begun(series(1..5, 3)) };
        l.take(vec![done(90)], vec![made], Some(90), false, 1);
        assert_eq!(l.entries.len(), 1);
    }

    /// (the area closed when a stack was made of photos that lay in no stack of the grid before)
    #[test]
    fn any_photo_of_the_series_stands_for_it() {
        let mut l = List::default();
        l.take(vec![series(1..5, 3)], vec![], Some(3), false, 1);
        assert!(l.stands_for(Some(3)) && l.stands_for(Some(1)));
        assert_eq!(l.current().unwrap().image(), 1);
        assert!(!l.stands_for(Some(7)) && !l.stands_for(None));
        l.entries[0].merged = Some(90);
        assert!(l.stands_for(Some(90)) && !l.stands_for(Some(1)));
    }

    #[test]
    fn a_series_of_the_folder_joins_the_list_once() {
        let mut l = List::default();
        l.take(vec![series(11..14, 12)], vec![], Some(12), false, 1);
        l.add_found(vec![series(1..5, 1), series(11..14, 12)]);
        assert_eq!(l.listed(), [(Group::Selection, vec![1]), (Group::Found, vec![0])]);
        assert_eq!(l.current().unwrap().stand_in, 12, "the one at hand stays it");
        l.add_found(vec![series(1..5, 1)]);
        assert_eq!(l.entries.len(), 2);
        // worked on, it is one like any other
        l.entries[0].begun = true;
        assert_eq!(l.entries[0].group(), Group::Open);
        // a whole takes the place of its parts, but not of the one at hand
        l.entries[0].begun = false;
        l.add_found(vec![series(1..9, 4)]);
        assert_eq!(l.entries.iter().map(|s| s.rows.len()).collect::<Vec<_>>(), [8, 3]);
        l.add_found(vec![series(10..19, 14)]);
        assert_eq!((l.entries.len(), l.current().unwrap().stand_in), (2, 12));
    }

    #[test]
    fn looking_puts_nothing_into_the_list() {
        let mut l = List::default();
        l.take(vec![series(1..5, 1)], vec![], Some(1), false, 1);
        l.looked_at(3);
        assert!(l.listed() == [(Group::Selection, vec![0])] && l.store.records().is_empty());
        l.changed(focus::Settings { left_out: Some(vec![1]), ..Default::default() });
        assert_eq!(l.listed(), [(Group::Open, vec![0])]);
        l.looked_at(2);
        assert_eq!(l.store.records()[0].frame, Some(2));
        // several looked at: they need a list to go from one to the other
        l.take(list(), vec![], Some(90), false, 1);
        assert_eq!(l.listed(), [(Group::Selection, vec![1, 2]), (Group::Done, vec![0])]);
    }

    #[test]
    fn a_series_goes_through_the_store_unchanged() {
        let mut s = begun(series(1..6, 3));
        s.settings = focus::Settings { left_out: Some(vec![1]), border: focus::Border::Fill, far_first: Some(true), ..Default::default() };
        s.frame = Some(4);
        let back = Series::of_record(&s.record().unwrap(), s.rows.clone()).unwrap();
        assert_eq!((back.id, &back.name, back.frame, back.at, back.stand_in, back.begun), (s.id, &s.name, s.frame, s.at, s.stand_in, true));
        assert_eq!((back.settings, back.rows), (s.settings.clone(), s.rows.clone()));
        // a bracket: its own settings, dark to bright whatever the order it is kept in
        let shot = |n: i64| SourceRow { time: Some(0.04 / n as f64), ..photo(n) };
        let mut b = begun(of_kind(Kind::Hdr, (1..5).map(shot).collect(), 2));
        assert_eq!(b.files(), [4, 3, 2, 1]);
        b.plan = Plan { left_out: vec![2], reference: Some(4), ..Default::default() };
        let back = Series::of_record(&b.record().unwrap(), (1..5).map(shot).collect()).unwrap();
        assert_eq!((back.kind, back.plan.clone(), back.files()), (Kind::Hdr, b.plan.clone(), vec![4, 3, 2, 1]));
        let r = back.request().expect("possible");
        assert_eq!(r.rows.iter().map(|r| r.file).collect::<Vec<_>>(), [4, 3, 1], "left out: no source");
        assert!(matches!(r.recipe, Recipe::Hdr(s) if s.reference == Some(0)));
    }

    #[test]
    fn a_photo_gone_is_named_and_can_be_left_out() {
        let mut s = begun(series(1..6, 3));
        s.rows[1] = lost_row(&Photo { file: 2, image: 2, name: "A002.DNG".into() });
        assert_eq!(s.refusal(), Some(crate::trf!("{a} fehlt", a = "A002.DNG")));
        s.settings.left_out = Some(vec![1, 3]);
        s.frame = Some(4);
        assert!(s.missing().is_none_or(|m| !m.contains("A002")));
        s.without_missing();
        assert_eq!(s.files(), [1, 3, 4, 5]);
        assert_eq!((s.settings.left_out.clone(), s.frame), (Some(vec![2]), Some(3)), "they count the photos that are there");
        // all gone: nothing to show it with
        s.rows.iter_mut().for_each(|r| *r = lost_row(&Photo { file: r.file, image: r.image, name: r.name.clone() }));
        assert!(!s.showable());
        assert_eq!(middle(&s.rows), 0);
    }

    #[test]
    fn a_series_keeps_all_its_photos_in_the_recipe() {
        let mut s = of_rows((1..5).map(photo).collect(), 1);
        assert_eq!(s.name, "A001 … A004");
        s.settings.left_out = Some(vec![1]);
        assert_eq!(s.used().iter().map(|r| r.file).collect::<Vec<_>>(), [1, 3, 4]);
        let r = s.request().expect("possible");
        assert_eq!(r.rows.len(), 4, "left out, not gone");
        assert!(matches!(r.recipe, Recipe::Focus(f) if f.left_out == Some(vec![1])));
    }
}
