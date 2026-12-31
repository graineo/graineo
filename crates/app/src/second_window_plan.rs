//! Full resolution for the second window: its zoomed view as a second set of facts for the one planner
//! (`detail_plan::second_view`). The window says what it shows once its view rests ([`Rested`]); the main window asks
//! the planner at the end of its pass and sends the job.
//!
//! - **The photo the main window has developed:** its own slots, jobs and markers. Whatever one window has computed the
//!   other one draws, and a job on its way for one is never sent again for the other.
//! - **Another photo** (grid, filmstrip): a [`Guest`], opened through the cache of opened photos like a field of the
//!   comparison. Its sharp image is kept here; when Develop opens the photo, it takes the whole image over
//!   (`App::second_window_pass_on`).

use std::sync::Arc;

use develop::geometry::Frame;
use develop::Settings;
use eframe::egui;
use engine::jobs::{EditStamp, Job, JobResult};
use engine::live::{Cancel, Counter, Generation};

use crate::detail_kept::{Held, Kept};
use crate::detail_plan::{self, Extent, Facts, Have, Request};
use crate::photo_display::Tiles;
use crate::{contains, log, view_facts, App, DetailTex};

/// How often the same thing is asked for: nothing takes turns for ever, whatever drops a result.
const TRIES: u8 = 3;
/// Pause (s) after a crop that could not be computed.
const PAUSE: f64 = 3.0;

/// The view of the second window at rest, where it shows more than the picture there has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rested {
    pub image: i64,
    /// visible part (left, top, right, bottom; fractions of the photo shown)
    pub part: [f32; 4],
    /// screen pixels per pixel of the photo
    pub scale: f32,
    /// zoomed in, not the whole photo in a window larger than the picture there
    pub zoomed: bool,
}

impl Rested {
    /// A photo merely fitted is computed at full resolution where that costs little: on a strong computer, for the
    /// photo of the main window or a held one. Any other gets the stored version in the size of the window.
    fn counts(&self, opened: bool) -> bool {
        self.zoomed || opened && detail_plan::plan().class == detail_plan::Class::Strong
    }

    fn region(&self, frame: &Frame, full: [usize; 2]) -> [usize; 4] {
        let [l, t, r, b] = self.part;
        view_facts::visible_region(frame, [[l, t], [r, t], [r, b], [l, b]], full)
    }
}

/// The photo's place in the picture and what was computed at full resolution, drawn in this order.
#[derive(Clone)]
pub(crate) struct Sharp {
    pub frame: Frame,
    pub details: Vec<Arc<DetailTex>>,
}

impl Sharp {
    /// Is the whole photo there?
    pub fn is_whole(&self) -> bool {
        self.details.iter().any(|d| d.is_whole([self.frame.sw, self.frame.sh]))
    }

    pub fn same(&self, o: &Sharp) -> bool {
        self.frame == o.frame && self.details.len() == o.details.len() && self.details.iter().zip(&o.details).all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

/// A job sent for the guest: photo, settings, crop (`None`: the whole photo).
struct Sent {
    image: i64,
    settings: Settings,
    region: Option<[usize; 4]>,
}

/// A photo of the second window that the main window does not develop.
pub(crate) struct Guest {
    image: Option<i64>,
    settings: Option<Settings>,
    /// when these settings came
    since: f64,
    frame: Option<Frame>,
    /// the newest sharp image and whether it is the whole photo
    detail: Option<(Arc<DetailTex>, [usize; 4], Settings)>,
    kept: Kept<Arc<DetailTex>>,
    half: Option<Arc<DetailTex>>,
    /// jobs of another state compute nothing more
    generation: Counter,
    /// a job for the state now is on its way: the whole photo (`true`) or a part
    pending: Option<bool>,
    /// every job without an answer yet
    sent: Vec<Sent>,
    blocked_until: f64,
    full_failed: bool,
    opened: u8,
    based: u8,
    base_part: Option<([usize; 4], Cancel)>,
    /// memory was short while this view was shown (`None`: a fitted one): nothing more for it until the view changes
    relieved: Option<Option<Rested>>,
}

impl Default for Guest {
    fn default() -> Self {
        Guest {
            image: None,
            settings: None,
            since: 0.0,
            frame: None,
            detail: None,
            kept: Kept::default(),
            half: None,
            generation: Counter::new(0),
            pending: None,
            sent: Vec::new(),
            blocked_until: 0.0,
            full_failed: false,
            opened: 0,
            based: 0,
            base_part: None,
            relieved: None,
        }
    }
}

impl Guest {
    pub fn image(&self) -> Option<i64> {
        self.image
    }

    /// Nothing computed for the state before counts any more; its running jobs stop.
    fn forget(&mut self) {
        self.generation.bump();
        if let Some((_, cancel)) = self.base_part.take() {
            cancel.cancel();
        }
        let (generation, sent) = (self.generation.clone(), std::mem::take(&mut self.sent));
        *self = Guest { generation, sent, ..Default::default() };
    }

    /// From now on this photo.
    fn follow(&mut self, image: Option<i64>) {
        if self.image != image {
            self.forget();
            self.image = image;
        }
    }

    pub fn clear(&mut self) {
        self.follow(None);
    }

    /// The photo in these settings.
    fn state(&mut self, settings: &Settings, now: f64) {
        if self.settings.as_ref() != Some(settings) {
            let (image, opened) = (self.image, self.opened);
            self.forget();
            *self = Guest { image, opened, settings: Some(settings.clone()), since: now, generation: self.generation.clone(), sent: std::mem::take(&mut self.sent), ..Default::default() };
        }
    }

    /// Memory is short: the sharp image goes, the picture in the size of the window stays.
    pub fn relieve(&mut self, view: Option<Rested>) {
        if self.detail.is_some() || self.half.is_some() {
            log("second window: full resolution given back (memory)");
        }
        let (image, opened, settings, since) = (self.image, self.opened, self.settings.take(), self.since);
        self.forget();
        (self.image, self.opened, self.settings, self.since, self.relieved) = (image, opened, settings, since, image.map(|_| view));
    }

    /// Does the whole photo come from here for the zoomed view `rested`? Then no version in the size of the window is
    /// developed beside it.
    pub fn brings_whole(&self, rested: Option<Rested>) -> bool {
        let plan = detail_plan::plan();
        rested.is_some_and(|r| r.zoomed) && plan.second_view && plan.class == detail_plan::Class::Strong && self.relieved.is_none() && self.opened < TRIES && !self.full_failed
    }

    /// What is there of `image` at full resolution.
    pub fn sharp(&self, image: i64) -> Option<Sharp> {
        let frame = self.frame.filter(|_| self.image == Some(image))?;
        let details: Vec<_> = self.half.iter().cloned().chain(self.settings.iter().flat_map(|s| self.kept.of(s)).map(|k| k.tex.clone())).chain(self.detail.iter().map(|d| d.0.clone())).collect();
        (!details.is_empty()).then_some(Sharp { frame, details })
    }

    fn take(&mut self, tex: DetailTex, region: [usize; 4], settings: Settings, whole: bool) {
        // never the whole photo replaced by a crop
        if self.detail.as_ref().is_some_and(|(_, r, _)| contains(*r, region)) {
            return;
        }
        let old = self.detail.take().map(|(t, r, s)| Held { bytes: t.bytes, tex: t, region: r, settings: s });
        self.kept.retire(old, region, &settings, !whole);
        self.detail = Some((Arc::new(tex), region, settings));
    }
}

/// The same crop asked for again and again (each time dropped or taken away by another one).
#[derive(Default)]
pub(crate) struct Asked(Option<((i64, u64, [usize; 4]), u8)>);

impl Asked {
    fn again(&mut self, image: i64, state: u64, region: [usize; 4]) -> bool {
        let key = (image, state, region);
        let n = self.0.filter(|(k, _)| *k == key).map_or(0, |(_, n)| n);
        self.0 = Some((key, n.saturating_add(1)));
        n < TRIES
    }
}

impl App {
    /// Opened photos that stay in memory whatever the main window shows: those of the comparison and the guest.
    pub(crate) fn kept_open(&self) -> Vec<usize> {
        let mut open = self.cmp.pool.clone();
        open.extend(self.second_window.guest.image().and_then(|b| self.entry_of(b)));
        open
    }

    /// The main window first: a control is held there, or it opens or computes something the user waits for (its results
    /// and the release of the mouse wake it). Nothing begins for the second window meanwhile, and what runs for another
    /// photo in the size of the window stops. In the grid the main window develops a photo only for an editing tool.
    pub(crate) fn main_window_works(&self, ctx: &egui::Context) -> bool {
        let computes = self.loading.is_some() || self.rendering || self.detail_pending || self.detail_unsharp_since.is_some() || self.spp_pending.is_some() || self.spp_due.is_some();
        (computes && self.main_window_develops()) || ctx.input(|i| i.pointer.any_down())
    }

    /// Does the main window develop its active photo itself?
    pub(crate) fn main_window_develops(&self) -> bool {
        !self.in_grid() || self.editing_tool_open()
    }

    /// End of a pass, zoomed second window: what it lacks of the photo the main window has developed.
    pub(crate) fn second_window_sharpen(&mut self, ctx: &egui::Context, now: f64) {
        let Some(c) = self.current.as_ref() else { return };
        let Some(rested) = self.second_window.rested(c.image).filter(|r| r.counts(true)) else { return };
        let Some(e) = self.entries.get(c.index) else { return };
        if self.tab == crate::Tab::Sensor || self.loading.is_some() {
            return;
        }
        let (s, l) = (&e.settings, &c.loaded);
        // (the main window notes them itself while it shows the photo)
        let settings_rest = view_facts::settings_rest(&mut self.detail_settings_since, &self.edit_generation, &mut self.full_job, s, now);
        let gave_up = self.refine_retries >= 2;
        let parts = &self.spp_parts;
        let ready = |s: &Settings, r: Option<[usize; 4]>| view_facts::base_ready(parts, l, &e.path, s, r, gave_up);
        let kept: Vec<Have> = c.detail_kept.of(s).map(|h| Have { region: h.region, settings: &h.settings }).collect();
        let frame = Frame::from_settings(s, l.full_size[0], l.full_size[1], l.cal.orientation);
        let plan = detail_plan::plan();
        let facts = Facts {
            detail: view_facts::have(&c.detail),
            whole: view_facts::have(&c.detail),
            half: c.detail_half.as_ref().map(|(_, s)| s),
            kept: &kept,
            detail_pending: self.detail_pending,
            blocked: now < self.detail_blocked_until,
            full_job: self.full_job.as_ref().map(|(s, _, _)| s),
            full_waiting: self.full_waiting.is_some(),
            full_failed: self.full_failed.as_ref(),
            ready: &ready,
            ..facts(l, &e.path, s, rested.region(&frame, l.full_size), rested.scale, plan.class, settings_rest)
        };
        let missing = gave_up && !ready(s, Some(facts.region));
        let main_waits = !self.in_grid() && self.detail_unsharp_since.is_some();
        let room = || view_facts::whole_room(view_facts::whole_need(l, s));
        let edit = EditStamp::current(&self.edit_generation);
        let generation = self.open_generation.get() as usize;
        let request = detail_plan::second_view(&plan, &facts, main_waits, &room);
        self.second_window.full_missing(ctx, c.image, missing);
        match request {
            Request::Nothing | Request::RestBase => {}
            Request::Later(s) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(s)),
            Request::WaitForSpp { .. } if gave_up => {}
            Request::WaitForSpp { stage } => {
                self.detail_wants_spp = Some(stage);
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Request::Half => {
                if self.second_window.asked.again(c.image, self.edit_generation.get(), [0; 4]) {
                    log(&format!("detail {}: half resolution for the second window", c.index));
                    self.detail_pending = true;
                    self.worker.send(Job::RenderHalf { index: c.index, id: l.doc(), settings: s.clone(), generation: Generation::now(&self.open_generation), edit });
                }
            }
            Request::Region { region, stage, .. } => {
                if self.second_window.asked.again(c.image, self.edit_generation.get(), region) {
                    log(&format!("detail {}: crop {region:?} for the second window, stage {stage:?}", c.index));
                    self.detail_pending = true;
                    self.worker.send(crate::detail_job(c.index, l, s, Some(region), 1, generation, self.open_generation.clone(), edit, part(stage)));
                }
            }
            Request::Full { .. } => {
                log(&format!("full resolution {}: whole image requested for the second window", c.index));
                self.full_job = Some((s.clone(), edit.sent(generation), now));
                self.worker.send(crate::detail_job(c.index, l, s, None, 1, generation, self.open_generation.clone(), edit, None));
            }
        }
    }

    /// End of a pass: the guest `image`, shown since `rest` seconds, and what the zoomed second window lacks of it.
    /// `held`: in these settings (and whether they were its own), whatever the photo has now.
    pub(crate) fn second_window_guest(&mut self, ctx: &egui::Context, now: f64, image: i64, rest: f64, held: Option<(&Settings, bool)>) {
        self.second_window.guest.follow(Some(image));
        let index = self.entry_of(image);
        if let Some(i) = index.filter(|&i| self.entries[i].loaded && self.second_window.guest.settings.is_some()) {
            let settings = self.guest_settings(i, held);
            self.second_window.guest.state(&settings, now);
        }
        let plan = detail_plan::plan();
        let Some(rested) = self.second_window.rested(image).filter(|r| r.counts(held.is_some())) else { return };
        if self.second_window.guest.relieved.is_some_and(|view| view != Some(rested)) && pools::platform::memory_pressure() == pools::platform::Pressure::Normal {
            self.second_window.guest.relieved = None;
        }
        if !plan.second_view || self.second_window.guest.relieved.is_some() {
            return;
        }
        if rest < crate::second_window::REST {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(crate::second_window::REST - rest + 0.01));
            return;
        }
        if self.main_window_works(ctx) || held.is_none() && self.active_entry().is_some_and(|a| !self.in_grid() && self.entries[a].image == image) {
            return;
        }
        // the list of Develop follows the grid only when needed
        if index.is_none() && self.in_grid() {
            self.sync_source(false);
        }
        let Some(i) = self.entry_of(image) else { return };
        self.ensure_entry(i);
        let e = &self.entries[i];
        if !engine::image_kind::of(&e.path).editable() || !crate::developable_state(e.state) || crate::delete::held(e.image) {
            return;
        }
        if self.compare_loaded(i).is_none() {
            self.open_guest(i);
            return;
        }
        let settings = self.guest_settings(i, held);
        self.second_window.guest.state(&settings, now);
        let Some(l) = self.compare_loaded(i) else { return };
        // held with another Sigma base than the photo has now: that base is not computed a second time
        if held.is_some() && settings.spp_key(&self.entries[i].path) != self.entries[i].settings.spp_key(&self.entries[i].path) {
            return;
        }
        // a merged photo not computed yet: nobody asked for the merge here
        if l.facts.as_ref().is_some_and(|f| f.stands_in()) {
            return;
        }
        let e = &self.entries[i];
        let (id, frame, s) = (l.doc(), Frame::from_settings(&settings, l.full_size[0], l.full_size[1], l.cal.orientation), &settings);
        let g = &self.second_window.guest;
        // the base of a photo is computed for the settings it has: none for others, the picture stays as it is
        let gave_up = g.based >= TRIES;
        let ready = |s: &Settings, r: Option<[usize; 4]>| view_facts::base_ready(&self.spp_parts, l, &e.path, s, r, gave_up);
        let kept: Vec<Have> = g.kept.of(s).map(|h| Have { region: h.region, settings: &h.settings }).collect();
        let facts = Facts {
            detail: view_facts::have(&g.detail),
            whole: view_facts::have(&g.detail),
            half: g.half.as_ref().and(Some(s)),
            kept: &kept,
            detail_pending: g.pending == Some(false),
            blocked: now < g.blocked_until,
            full_job: (g.pending == Some(true)).then_some(s),
            full_failed: g.full_failed.then_some(s),
            ready: &ready,
            ..facts(l, &e.path, s, rested.region(&frame, l.full_size), rested.scale, plan.class, now - g.since)
        };
        let room = || pools::platform::memory_pressure() == pools::platform::Pressure::Normal && view_facts::whole_room(view_facts::whole_need(l, s));
        let request = detail_plan::second_view(&plan, &facts, false, &room);
        let missing = gave_up && !ready(s, Some(facts.region));
        let (generation, current, edit) = (g.generation.get() as usize, g.generation.clone(), EditStamp::none());
        let name = &e.name;
        let (region, job) = match request {
            Request::Nothing | Request::RestBase => (None, None),
            Request::Later(s) => {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(s));
                (None, None)
            }
            Request::WaitForSpp { stage } => {
                self.guest_base(i, stage);
                (None, None)
            }
            Request::Half => {
                log(&format!("second window: {name} half resolution"));
                (Some([0; 4]), Some(Job::RenderHalf { index: i, id, settings: s.clone(), generation: Generation::at(generation, current), edit }))
            }
            Request::Region { region, stage, .. } => {
                log(&format!("second window: {name} crop {region:?}, stage {stage:?}"));
                (Some(region), Some(crate::detail_job(i, l, s, Some(region), 1, generation, current, edit, part(stage))))
            }
            Request::Full { .. } => {
                log(&format!("second window: {name} whole image"));
                (None, Some(crate::detail_job(i, l, s, None, 1, generation, current, edit, None)))
            }
        };
        self.second_window.full_missing(ctx, image, missing);
        self.second_window.guest.frame = Some(frame);
        let Some(job) = job else { return };
        if region.is_some_and(|r| !self.second_window.asked.again(image, generation as u64, r)) {
            return;
        }
        let g = &mut self.second_window.guest;
        g.pending = Some(region.is_none());
        g.sent.push(Sent { image, settings, region });
        self.worker.send(job);
    }

    /// The settings the guest is shown in: a RAW without own ones starts as when it is opened.
    fn guest_settings(&self, i: usize, held: Option<(&Settings, bool)>) -> Settings {
        let e = &self.entries[i];
        let (own, stored) = held.unwrap_or((&e.settings, e.stored));
        let start = self.compare_loaded(i).and_then(|l| l.lr_start.as_ref()).filter(|_| !stored && *own == Settings { view: own.view, ..Default::default() });
        Settings { view: develop::View::Developed, ..start.unwrap_or(own).clone() }
    }

    /// Open the guest into the cache of opened photos (one photo at a time, as everywhere).
    fn open_guest(&mut self, i: usize) {
        if !self.preload_running.is_empty() || self.second_window.guest.opened >= TRIES || !engine::mem_budget::room_ahead("second window: opening a photo", engine::mem_budget::OPEN_BYTES) {
            return;
        }
        self.second_window.guest.opened += 1;
        self.preload_running.push(i);
        let cancel = self.prefetch_flag(i);
        let e = &self.entries[i];
        log(&format!("second window: opening {}", e.name));
        self.worker.send(Job::Prefetch { index: i, path: e.path.clone(), settings: e.settings.clone(), copy: e.copy.clone(), cancel });
    }

    /// Sigma's exact base for the guest, or the part of it the crop needs.
    fn guest_base(&mut self, i: usize, stage: Extent) {
        let Some(id) = self.compare_loaded(i).map(|l| l.doc()) else { return };
        let (e, g) = (&self.entries[i], &mut self.second_window.guest);
        let mode = e.settings.spp_key(&e.path);
        let cancel = Cancel::new();
        let only = part(stage);
        match only {
            Some(rect) if g.base_part.as_ref().is_some_and(|(r, _)| *r == rect) => return,
            Some(rect) => {
                if let Some((_, old)) = g.base_part.replace((rect, cancel.clone())) {
                    old.cancel();
                }
            }
            // one base ahead at a time; its result wakes the main window
            None if self.spp_prefetching.is_some() || g.based >= TRIES => return,
            None => {
                g.based += 1;
                self.spp_prefetching = Some((i, cancel.clone()));
            }
        }
        log(&format!("second window: {} Sigma base{}", e.name, if only.is_some() { " (part)" } else { "" }));
        self.worker.send(Job::Spp { index: i, path: e.path.clone(), id: Some(id), mode, cancel, prefetch: only.is_none(), only });
    }

    /// A result of the engine: takes those of the guest, the others go on to the main window.
    pub(crate) fn second_window_take(&mut self, ctx: &egui::Context, r: JobResult, tiles: Tiles, half: Option<Tiles>) -> Option<(JobResult, Tiles, Option<Tiles>)> {
        if self.second_window.guest.sent.is_empty() {
            return Some((r, tiles, half));
        }
        // (settings and crop where the result names them)
        let (index, settings, region, whole) = match &r {
            JobResult::FullRendered { index, settings, .. } | JobResult::FullFailed { index, settings, .. } => (*index, Some(settings), None, true),
            JobResult::DetailWide { index, settings, region, full, .. } => (*index, Some(settings), Some(*region).filter(|_| !*full), *full),
            JobResult::RegionRendered { index, settings, region, .. } => (*index, Some(settings), Some(*region), false),
            JobResult::HalfRendered { index, settings, .. } => (*index, Some(settings), Some([0; 4]), false),
            JobResult::RegionFailed { index, .. } => (*index, None, None, false),
            _ => return Some((r, tiles, half)),
        };
        // the main window waits for the very same: its own
        let main = self.current.as_ref().is_some_and(|c| c.index == index);
        // (a held photo may be the main window's own in other settings)
        let of_main = settings.is_none_or(|s| self.entries.get(index).is_some_and(|e| e.settings == *s));
        if main && (if whole { self.full_job.as_ref().map(|j| &j.0) == settings } else { self.detail_pending && of_main }) {
            return Some((r, tiles, half));
        }
        let Some(image) = self.entries.get(index).map(|e| e.image) else { return Some((r, tiles, half)) };
        let g = &mut self.second_window.guest;
        let ours = |j: &Sent| j.image == image && j.region.is_none() == whole && settings.is_none_or(|s| *s == j.settings) && (region.is_none() || region == j.region);
        let Some(at) = g.sent.iter().position(ours) else { return Some((r, tiles, half)) };
        g.sent.remove(at);
        // of a state left meanwhile: nothing more
        if g.image != Some(image) || g.pending != Some(whole) || settings.is_some_and(|s| g.settings.as_ref() != Some(s)) {
            return None;
        }
        g.pending = None;
        let side = ctx.input(|i| i.max_texture_side);
        match r {
            JobResult::DetailWide { settings, region, full, size, half: h, .. } => {
                let h = h.zip(half).map(|((w, h, _), t)| (w, h, t));
                g.take(DetailTex::from_photo(tiles, size, region, h), region, settings, full);
            }
            JobResult::FullRendered { settings, width, height, rgb, half, .. } => {
                let all = [0, 0, width, height];
                let tex = DetailTex::new(ctx, "second-window-full", width, height, &rgb, all, 1, side).with_coarse(ctx, half.0, half.1, &half.2, all, side);
                g.take(tex, all, settings, true);
            }
            JobResult::RegionRendered { settings, region, width, height, rgb, .. } => {
                let (hw, hh, half) = crate::photo_display::half_rgb8(width, height, &rgb);
                let tex = DetailTex::new(ctx, "second-window-crop", width, height, &rgb, region, 1, side).with_coarse(ctx, hw, hh, &half, region, side);
                g.take(tex, region, settings, false);
            }
            JobResult::HalfRendered { width, height, rgb, .. } => {
                if let Some(full) = self.compare_loaded(index).map(|l| l.full_size) {
                    self.second_window.guest.half = Some(Arc::new(DetailTex::scaled(ctx, "second-window-half", width, height, &rgb, [0, 0, full[0], full[1]], side)));
                }
            }
            JobResult::FullFailed { outdated, .. } => g.full_failed = !outdated,
            JobResult::RegionFailed { superseded: false, .. } => g.blocked_until = ctx.input(|i| i.time) + PAUSE,
            _ => {}
        }
        log(&format!("second window: result for {}", self.entries[index].name));
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        None
    }

    /// Develop opens photo `index`: a whole image the second window has of it in these settings is not computed again.
    pub(crate) fn second_window_pass_on(&mut self, index: usize) {
        let (Some(c), Some(e)) = (self.current.as_mut(), self.entries.get(index)) else { return };
        let g = &mut self.second_window.guest;
        // (an HDR version belongs to it in the main window: computed there)
        let hdr = c.loaded.facts.as_ref().is_some_and(|f| f.hdr_headroom.is_some() || e.settings.hdr.effective(f.hdr_auto(), e.settings.film.is_active()).is_some());
        let [w, h] = c.loaded.full_size;
        if g.image != Some(e.image) || hdr || c.detail.is_some() {
            return;
        }
        if let Some(d) = g.detail.take_if(|(_, r, s)| *r == [0, 0, w, h] && *s == e.settings) {
            log(&format!("full resolution {index}: whole image taken over from the second window"));
            c.detail_kept.clear();
            c.detail = Some(d);
        }
    }
}

fn part(stage: Extent) -> Option<[usize; 4]> {
    match stage {
        Extent::Rect(r) => Some(r),
        Extent::Whole => None,
    }
}

/// The facts of a view of the second window at rest that do not depend on who holds the photo.
fn facts<'a>(l: &engine::docs::Loaded, path: &std::path::Path, s: &'a Settings, region: [usize; 4], scale: f32, class: detail_plan::Class, settings_rest: f64) -> Facts<'a> {
    Facts {
        region,
        full: l.full_size,
        factor: 1,
        since_view_change: 1.0,
        settings_rest,
        max_part: None,
        tight_while_editing: false,
        has_gain_map: l.facts.as_ref().is_some_and(|d| d.hdr_headroom.is_some()),
        allow_full: !pools::platform::memory_is_address_space(),
        whole_after_crop: false,
        settings: s,
        hover: None,
        hover_is_preset: false,
        class,
        stage: view_facts::stage(l, path, s),
        kept: &[],
        half_possible: l.previews.foreign && engine::doc_query::half_possible(l.doc()).unwrap_or(false),
        view_scale: scale,
        half: None,
        detail: None,
        whole: None,
        detail_hover: None,
        detail_pending: false,
        blocked: false,
        full_job: None,
        full_waiting: false,
        full_failed: None,
        ready: &|_, _| true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_crop_is_not_asked_for_for_ever() {
        let mut a = Asked::default();
        let r = [0, 0, 10, 10];
        assert_eq!((0..5).map(|_| a.again(1, 7, r)).collect::<Vec<_>>(), [true, true, true, false, false]);
        assert!(a.again(1, 8, r), "other settings");
        assert!(a.again(1, 8, [5, 0, 10, 10]), "another place");
    }

    #[test]
    fn a_guest_forgets_its_state() {
        let (a, mut b) = (Settings::default(), Settings::default());
        b.exposure += 0.5;
        let mut g = Guest::default();
        g.follow(Some(5));
        g.state(&a, 1.0);
        g.pending = Some(true);
        let before = g.generation.get();
        g.state(&a, 2.0);
        assert_eq!((g.pending, g.since, g.generation.get()), (Some(true), 1.0, before), "the same state goes on");
        g.state(&b, 3.0);
        assert_eq!((g.image, g.pending, g.since), (Some(5), None, 3.0));
        assert_ne!(g.generation.get(), before, "running jobs of the old settings stop");
        g.relieve(None);
        assert!(g.relieved == Some(None) && g.settings.as_ref() == Some(&b));
        g.follow(Some(6));
        assert!(g.relieved.is_none() && g.settings.is_none());
    }

    #[test]
    fn the_visible_part_in_pixels() {
        let frame = Frame::from_settings(&Settings::default(), 4000, 3000, 0);
        let r = Rested { image: 1, part: [0.25, 0.5, 0.5, 0.75], scale: 1.0, zoomed: true };
        assert_eq!(r.region(&frame, [4000, 3000]), [1000, 1500, 1000, 750]);
    }
}
