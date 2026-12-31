//! The area "Zusammenfügen": looking into a merged photo. Like the darkroom it keeps the photo in the one viewer of the
//! single image; its panels are in `merge_area_panels.rs`, the ruler in `merge_ruler.rs`, the pictures of the frames in
//! `merge_frames.rs`. This module owns the state: what is shown, the current frame, what was left out and its undo.
//! The merge itself (recipe, jobs, cancel) is that of the tool (`focus_panel.rs`, `hdr_paint.rs`).
//!
//! It shows focus stacks for now; what is about the depth of field is behind `Info::focus`, brackets get their own
//! ends of the ruler and their own cards.

use eframe::egui;
use egui::Rect;
use std::collections::BTreeSet;
use sysdirs::clock::Instant;

use crate::focus_panel::{self, Draft};
use crate::full_preview::Reveal;
use crate::hdr_paint::Info;
use crate::merge_kind::Kind;
use crate::merge_space;
use crate::merge_space_sheets::Extent;
use crate::merge_within::Found;
use crate::merge_ruler::{self as ruler, Did, Mark, Ruler};
use crate::panel_zones::Side;
use crate::{lr, App, Tab};

/// What the middle shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Look {
    #[default]
    Result,
    Frame,
    Depth,
    /// the frames one behind the other
    Space,
    /// a bracket: the frame each place comes from, in its colour
    Origin,
}

/// Order of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Order {
    #[default]
    Sequence,
    Share,
    Notable,
}

/// Settings the user asked for and that are not in the picture yet.
#[derive(Clone, Debug)]
struct Sent {
    settings: focus::Settings,
    at: Instant,
}

/// Undo of the area, for one photo.
#[derive(Clone, Debug, Default, PartialEq)]
struct Steps {
    /// with the time of the change (`undo_order::tick`)
    undo: Vec<(u64, focus::Settings)>,
    redo: Vec<(u64, focus::Settings)>,
}

/// The steps of the photo per list of its frames: photos added later are a step of the library; before and behind it
/// stand steps that count the frames differently.
type Lists = std::collections::BTreeMap<Vec<i64>, Steps>;

impl Steps {
    fn changed(&mut self, was: focus::Settings) {
        self.undo.push((crate::undo_order::tick(), was));
        self.redo.clear();
    }

    /// One step back (`redo`: forward) from `now`.
    fn step(&mut self, now: focus::Settings, redo: bool) -> Option<focus::Settings> {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let (at, next) = from.pop()?;
        to.push((at, now));
        Some(next)
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub active: bool,
    pub left_closed: bool,
    pub right_closed: bool,
    pub image_only: bool,
    pub look: Look,
    pub order: Order,
    /// the current frame
    pub at: usize,
    /// the frame under the pointer in the picture
    source: Option<usize>,
    /// the list has to bring the current frame into view
    pub follow: bool,
    /// frame a click in the list chose (a double click means the same one, wherever the list went meanwhile)
    pub pressed: Option<usize>,
    hand: ruler::Hand,
    pub sections: crate::merge_sections::State,
    /// the photo the fields above and below belong to
    file: i64,
    sent: Option<Sent>,
    steps: Lists,
    pub series: crate::merge_series::List,
    /// how the list shows them, and every merged photo of the library
    pub finder: crate::merge_finder::Finder,
    /// the same as large tiles (merge_overview.rs)
    pub overview: crate::merge_overview::Overview,
    /// photos being added (merge_add.rs)
    pub adding: crate::merge_add::Adding,
    /// where the area was entered from (`merge_back.rs`)
    pub back: Option<crate::merge_back::Back>,
    /// the same for a merge started in the grid that opens the area when its photo is there
    pub ahead: Option<crate::merge_back::Back>,
    /// the merged photo the area is to open with, instead of the one at hand
    wanted: Option<i64>,
    pub find: crate::merge_find::Finder,
    pub frames: crate::merge_frames::Frames,
    pub build: crate::merge_build::Build,
    pub depth: crate::merge_depth::DepthView,
    pub space: merge_space::Space,
    pub used: crate::merge_used::State,
    /// "Ungeeignete weglassen" (`None`: not read from the settings yet)
    pub skip_unfit: Option<bool>,
    ends: crate::merge_ends::Ends,
    pub corrections: crate::merge_corrections::State,
    pub check: crate::merge_check::State,
    /// per stack the places found good, as stored last: the picture on screen knows those of when it was opened
    checked: std::collections::BTreeMap<i64, Vec<[f32; 2]>>,
    /// per stack where it was left (view, frame): choosing it in the list again goes on there
    places: std::collections::BTreeMap<i64, (Look, usize)>,
    /// an unmerged series shows this instead of the photo that stands for it (`Some(None)`: nothing to show yet)
    pub over: Option<Option<egui::TextureId>>,
    pub column_rects: [Option<Rect>; 2],
    pub bracket: crate::bracket::State,
    traced: String,
}

impl State {
    /// A change was sent and its picture is not there yet.
    pub fn computing(&self) -> bool {
        self.sent.is_some()
    }

    pub fn trace(&mut self, line: String) {
        if self.traced != line {
            eprintln!("{line}");
            self.traced = line;
        }
    }

    /// Show frame `i` (library file `source`) of the merged photo `file` when it opens, or now.
    fn start_at(&mut self, file: i64, kind: Kind, i: usize, source: i64) {
        if kind == Kind::Hdr {
            self.bracket.start_at(file, source);
        }
        self.places.insert(file, (Look::Frame, i));
        (self.look, self.follow) = (Look::Frame, true);
        if self.file == file {
            self.at = i;
        }
    }

    fn with_checked(&self, file: i64, mut s: focus::Settings) -> focus::Settings {
        if let Some(c) = self.checked.get(&file) {
            s.checked = c.clone();
        }
        s
    }

    /// Answer of `Job::StackFrame`.
    pub fn picture_arrived(&mut self, ctx: &egui::Context, key: &str, i: usize, edge: usize, settings: u64, image: Option<egui::ColorImage>) {
        self.frames.arrived(ctx, key, i, edge, settings, image);
    }
}

/// The stack as the area shows it: the settings asked for, and which frames are out.
pub(crate) struct Stack {
    pub info: Info,
    pub settings: focus::Settings,
    pub report: focus::Report,
    pub draft: Draft,
    /// no stack yet: the photos of a series (`merge_series.rs`)
    pub open: bool,
}

impl Stack {
    pub fn n(&self) -> usize {
        self.info.sources.len()
    }

    pub fn left_out(&self) -> &BTreeSet<usize> {
        &self.draft.left_out
    }

    pub fn used(&self) -> usize {
        self.n() - self.left_out().len()
    }

    /// Share of frame `i` (0 … 1 of the picture; `None`: not computed yet).
    pub fn share(&self, i: usize) -> Option<f32> {
        self.report.share.get(i).copied().filter(|_| self.report.share.len() == self.n())
    }

    /// The photo of frame `i` is not in the library any more.
    pub fn lost(&self, i: usize) -> bool {
        self.open && self.info.sources.get(i).is_some_and(|p| crate::merge_series::lost(p))
    }

    /// Something was found out about this frame.
    pub fn notable(&self, i: usize) -> bool {
        notable(&self.report.warnings, i) || self.lost(i) || self.unfit(i).is_some()
    }

    /// Length of its bar (0 … 1), by the root of the share: a frame or two with the whole background would leave all
    /// others too short to tell a small share from none.
    pub fn length(&self, i: usize) -> f32 {
        let most = self.report.share.iter().copied().fold(0.0, f32::max).max(1e-6);
        (self.share(i).unwrap_or(0.0) / most).max(0.0).sqrt()
    }

    /// Nothing of the picture comes from it.
    pub fn empty(&self, i: usize) -> bool {
        self.share(i).is_some_and(|s| s < 0.0005)
    }

    pub fn marks(&self, depth: bool) -> Vec<Mark> {
        let n = self.n();
        (0..n)
            .map(|i| {
                let color = depth.then(|| focus_panel::ramp(i as f32 / (n.max(2) - 1) as f32)).map(|[r, g, b]| egui::Color32::from_rgb(r, g, b).lerp_to_gamma(egui::Color32::WHITE, 0.2));
                Mark { share: self.length(i), left_out: self.left_out().contains(&i), notable: self.notable(i), color }
            })
            .collect()
    }

    /// Sources cannot be read: nothing can be computed.
    pub fn locked(&self) -> bool {
        !self.info.missing.is_empty()
    }

    /// The settings with frame `i` taken out or back in; `None`: too few would be left.
    pub fn toggled(&self, i: usize) -> Option<focus::Settings> {
        let n = self.n();
        if i >= n || !self.draft.can_leave(i, n) {
            return None;
        }
        let mut out = self.left_out().clone();
        if !out.remove(&i) {
            out.insert(i);
        }
        Some(focus::Settings { left_out: Some(out.into_iter().collect()), skip_unfit: false, ..self.settings.clone() })
    }
}

/// `GRAINEO_MERGE_AREA_TRACE=1` (own data folder).
pub(crate) fn tracing() -> bool {
    engine::env::var_os("GRAINEO_MERGE_AREA_TRACE").is_some() && engine::env::var_os("GRAINEO_DATA_DIR").is_some()
}

fn notable(warnings: &[focus::Warning], i: usize) -> bool {
    warnings.iter().any(|w| names(w, i))
}

/// Does the warning speak of frame `i`?
pub(crate) fn names(w: &focus::Warning, i: usize) -> bool {
    use focus::Warning::*;
    match w {
        Direction { frame } | Brightness { frame, .. } => *frame == i,
        Alignment { frames } => frames.contains(&i),
        Movement { .. } | Gap { .. } => false,
    }
}

/// The frame in use nearest to `i` (a source the map names is never one that was left out).
fn nearest_used(i: usize, n: usize, left_out: &BTreeSet<usize>) -> Option<usize> {
    (0..n).filter(|k| !left_out.contains(k)).min_by_key(|k| k.abs_diff(i))
}

/// Does what was asked for still differ from the picture on purpose (`true`), or is it over: it arrived, or nothing
/// computes it any more and it was not kept as a failed one?
fn still_sent(sent: &focus::Settings, shown: &focus::Settings, waited: f32, busy: bool, behind: bool) -> bool {
    sent != shown && (busy || behind || waited < 1.5)
}

impl App {
    pub(crate) fn merge_area_active(&self) -> bool {
        self.merge_area.active && self.tab == Tab::Develop
    }

    /// The darkroom or the merge area is around the single image: tools and keys of Develop do not act there.
    pub(crate) fn own_area(&self) -> bool {
        self.darkroom_active() || self.merge_area_active()
    }

    pub(crate) fn area_image_only(&self) -> bool {
        if self.merge_area_active() { self.merge_area.image_only } else { self.darkroom.image_only }
    }

    /// Of the area shown; off is off for both.
    pub(crate) fn set_area_image_only(&mut self, on: bool) {
        if !on {
            (self.merge_area.image_only, self.darkroom.image_only) = (false, false);
        } else if self.merge_area_active() {
            self.merge_area.image_only = true;
        } else {
            self.darkroom.image_only = true;
        }
    }

    /// What the active photo was merged to.
    pub(crate) fn active_merged(&self) -> Option<Kind> {
        self.lib.merged_image_kind(self.active_photo()?)
    }

    /// Library image of the active photo.
    pub(crate) fn active_photo(&self) -> Option<i64> {
        if self.in_grid() { self.lib.active_image() } else { Some(self.entries.get(self.active_entry()?)?.image) }
    }

    /// The frames and the base are kept ready for a change.
    pub(crate) fn merge_tool_open(&self) -> bool {
        !self.in_grid() && self.merge_area_active()
    }

    /// Look into the merged photo `image` (`frame`: at the frame made of this library file).
    pub(crate) fn look_into_merged(&mut self, image: i64, frame: Option<i64>) {
        if self.lib.merged_image_kind(image).is_none() {
            return;
        }
        if self.merge_area_active() {
            self.merge_series_open_merged(image);
        } else {
            self.merge_area.wanted = Some(image);
            let there = self.switch_area(crate::area_nav::Area::Merge);
            self.merge_area.wanted = None;
            if !there {
                return;
            }
        }
        let Some(m) = self.lib.merges.get(image) else { return };
        if let Some(i) = frame.and_then(|f| m.sources.iter().position(|s| *s == f)) {
            let (file, kind, source) = (m.file, m.kind, m.sources[i]);
            self.merge_area.start_at(file, kind, i, source);
        }
    }

    /// What the area is about now (`None`: a series not known yet).
    pub(crate) fn merge_area_kind(&self) -> Option<Kind> {
        self.active_merged().or_else(|| self.merge_area.series.current().map(|s| s.kind))
    }

    pub(crate) fn enter_merge_area(&mut self) {
        self.remember_photos();
        let here = self.merge_back_note();
        let m = &mut self.merge_area;
        m.back = Some(m.ahead.take().unwrap_or(here));
        let wanted = m.wanted.take();
        let targets = wanted.map_or_else(|| self.merge_series_targets(), |w| vec![w]);
        self.merge_series_enter(wanted);
        // (nothing chosen that can be merged: what there is)
        self.merge_area.overview.open = !self.merge_series_suits(&targets);
        if self.in_grid() {
            self.to_single_image();
        }
        self.end_photo_modes();
        self.tab = Tab::Develop;
        self.profile_browser = false;
        let m = &mut self.merge_area;
        (m.active, m.image_only, m.look, m.follow) = (true, false, Look::Result, true);
        m.places.values_mut().for_each(|p| p.0 = Look::Result);
    }

    pub(crate) fn leave_merge_area(&mut self) {
        self.merge_series_leave();
        let m = &mut self.merge_area;
        (m.overview.open, m.overview.behind) = (false, false);
        (m.active, m.image_only, m.source) = (false, false, None);
        (m.corrections, m.check) = Default::default();
        // (the pictures and the thread that makes them go with the area)
        m.frames = Default::default();
        m.build = Default::default();
        m.used = Default::default();
        rawdev::merged::go_on();
        m.space = Default::default();
        m.over = None;
    }

    pub(crate) fn merge_area_toggle(&mut self, side: Side) {
        if self.merge_area.image_only {
            (self.merge_area.image_only, self.merge_area.left_closed, self.merge_area.right_closed) = (false, true, true);
        }
        let closed = if side == Side::Left { self.merge_area.left_closed } else { self.merge_area.right_closed };
        let panel = if side == Side::Left { crate::panel_width::Panel::Left } else { crate::panel_width::Panel::Right };
        if closed && !self.request_panel_space(panel) {
            return;
        }
        *(if side == Side::Left { &mut self.merge_area.left_closed } else { &mut self.merge_area.right_closed }) = !closed;
    }

    /// The stack on screen (`None` while it loads).
    pub(crate) fn merge_stack(&self) -> Option<Stack> {
        if self.merge_area_kind() == Some(Kind::Hdr) {
            return None;
        }
        let Some((info, (shown, report))) = self.merge_info().and_then(|i| i.focus.clone().map(|f| (i, f))) else { return self.merge_series_stack() };
        let shown = self.merge_area.with_checked(info.file, shown);
        let settings = self.merge_area.sent.as_ref().filter(|_| self.merge_area.file == info.file).map_or(shown, |s| s.settings.clone());
        let draft = Draft::of(&info, &settings, &report);
        Some(Stack { settings, report, draft, info, open: false })
    }

    /// Each frame, after the darkroom's keys: leave when the photo is no stack (any more), follow what was asked for.
    pub(crate) fn merge_area_step(&mut self, ctx: &egui::Context) {
        if !self.merge_area_active() {
            return;
        }
        if !self.merge_series_step() && !self.merge_area.overview.open {
            // (what was on screen is gone)
            self.merge_overview_open();
        }
        if self.merge_area.overview.open {
            let line = format!("merge-area: {}", self.merge_overview_trace());
            self.merge_area.trace(line);
            return;
        }
        if self.merge_bracket_step(ctx) {
            return;
        }
        if let Some(s) = self.merge_stack().filter(|s| s.open) {
            // (a number no merged photo has)
            let (id, frame) = self.merge_area.series.current().map_or((0, None), |c| (c.id, c.frame));
            let file = -(id as i64);
            let m = &mut self.merge_area;
            if m.file != file {
                m.corrections = Default::default();
                (m.file, m.at, m.look, m.sent, m.steps, m.follow) = (file, frame.unwrap_or(s.info.reference), Look::Frame, None, Lists::new(), true);
            }
            // (there is nothing else to look at yet, also when the area opens again)
            m.look = Look::Frame;
            m.at = m.at.min(s.n().saturating_sub(1));
            m.series.looked_at(m.at);
            self.merge_area.ends.step(ctx, &s.info.sources);
            self.merge_area_trace();
            return;
        }
        let Some(info) = self.merge_info() else { return };
        let Some((shown, _)) = &info.focus else { return };
        let shown = self.merge_area.with_checked(info.file, shown.clone());
        let m = &mut self.merge_area;
        if m.file != info.file {
            (m.corrections, m.check) = Default::default();
            let (look, at) = m.places.get(&info.file).copied().unwrap_or((Look::Result, info.reference));
            (m.file, m.at, m.look, m.sent, m.steps, m.follow) = (info.file, at, look, None, Lists::new(), true);
        }
        m.at = m.at.min(info.sources.len().saturating_sub(1));
        m.places.insert(info.file, (m.look, m.at));
        if let Some(s) = &m.sent {
            if still_sent(&s.settings, &shown, s.at.elapsed().as_secs_f32(), info.busy || info.pending, info.stale || info.failed.is_some()) {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            } else {
                if engine::env::var_os("GRAINEO_MERGE_AREA_TRACE").is_some() {
                    eprintln!("merge-area: shown after {} ms", s.at.elapsed().as_millis());
                }
                m.sent = None;
            }
        }
        if let Some((_, merged)) = self.shown_merged().filter(|_| !info.pending && !info.busy && info.missing.is_empty()) {
            let src = merged.source.clone();
            self.merge_area.frames.make(ctx, &src);
        }
        self.merge_area.ends.step(ctx, &info.sources);
        self.merge_area_trace();
    }

    /// `GRAINEO_MERGE_AREA_TRACE=1` (own data folder): the state as a line on stderr whenever it changes.
    fn merge_area_trace(&mut self) {
        let Some(s) = self.merge_stack().filter(|_| tracing()) else { return };
        let corrections = format!("{} {}", self.merge_corrections_trace(&s), self.merge_check_trace(&s));
        let series = self.merge_series_trace();
        let m = &mut self.merge_area;
        let steps = m.steps.get(&s.info.source_files).cloned().unwrap_or_default();
        let line = format!(
            "merge-area: look={:?} at={} source={:?} order={:?} out={:?} border={:?} busy={} undo={} redo={} pictures={}/{} {} held={} {corrections} key={} {}",
            m.look, m.at + 1, m.source.map(|i| i + 1), m.order, s.left_out().iter().map(|i| i + 1).collect::<Vec<_>>(), s.settings.border, s.info.busy, steps.undo.len(), steps.redo.len(), m.frames.ready(), s.n(), m.build.trace(), crate::merge_jobs::held(s.info.file), s.info.key, series
        );
        m.trace(line);
    }

    /// Compute and store `settings` (a click, X, the border): the result follows by itself.
    pub(crate) fn merge_area_change(&mut self, settings: focus::Settings) {
        let Some(s) = self.merge_stack() else { return };
        if s.locked() || s.settings == settings {
            return;
        }
        self.merge_area.steps.entry(s.info.source_files.clone()).or_default().changed(s.settings.clone());
        self.merge_area_send(&s, settings);
    }

    fn merge_area_send(&mut self, s: &Stack, settings: focus::Settings) {
        if s.open {
            // nothing to compute: what the stack will be made with
            self.merge_area.series.changed(settings);
            return;
        }
        self.merge_area.checked.insert(s.info.file, settings.checked.clone());
        // (the same settings again: the computation was cancelled or failed)
        if settings != s.settings && settings.same_picture(&s.settings) {
            self.lib.store_focus(s.info.file, &settings);
            if let Some(sent) = &mut self.merge_area.sent {
                sent.settings = settings;
            }
            return;
        }
        crate::hdr_paint::change_sent();
        self.lib.update_focus(s.info.file, None, settings.clone(), s.info.name.clone());
        self.merge_area.sent = Some(Sent { settings, at: Instant::now() });
    }

    /// Compute the stored recipe again (cancelled or failed before).
    pub(crate) fn merge_area_again(&mut self) {
        let Some(s) = self.merge_stack().filter(|s| !s.locked()) else { return };
        let settings = s.settings.clone();
        self.merge_area_send(&s, settings);
    }

    pub(crate) fn merge_area_toggle_frame(&mut self, i: usize) {
        if let Some(settings) = self.merge_stack().and_then(|s| s.toggled(i)) {
            self.merge_area_change(settings);
        }
    }

    pub(crate) fn merge_area_undo(&mut self, redo: bool) {
        if self.merge_area.overview.open {
            // (what is on screen behind it is not meant)
            let out = self.merge_area.series.removed_at();
            if redo {
            } else if out.is_some() && out > self.lib.external_stamp() {
                self.merge_series_restore();
            } else if self.lib.last_step_is_merge() {
                self.undo_latest();
            }
            return;
        }
        let stack = self.merge_stack();
        // a series taken out of the list after the last change comes back first
        if let Some(out) = self.merge_area.series.removed_at().filter(|_| !redo) {
            let step = stack.as_ref().and_then(|s| self.merge_area.steps.get(&s.info.source_files)).and_then(|l| l.undo.last()).map(|u| u.0).or(self.merge_area.bracket.last_step());
            let merge = self.lib.external_stamp().filter(|_| self.lib.last_step_is_merge());
            if step.max(merge).is_none_or(|t| out > t) {
                self.merge_series_restore();
                return;
            }
        }
        if self.merge_area_kind() == Some(Kind::Hdr) {
            if !self.bracket_undo(redo) && !redo && self.lib.last_step_is_merge() {
                self.undo_latest();
            }
            return;
        }
        let Some(s) = stack.filter(|s| !s.locked()) else { return };
        if let Some(settings) = self.merge_area.steps.get_mut(&s.info.source_files).and_then(|l| l.step(s.settings.clone(), redo)) {
            self.merge_area_send(&s, settings);
        } else if !redo && self.lib.last_step_is_merge() {
            // nothing changed in the stack since: the last step was making it, or photos added to it
            self.undo_latest();
        }
    }

    /// Show frame `i`.
    pub(crate) fn merge_area_go(&mut self, i: usize) {
        let m = &mut self.merge_area;
        (m.at, m.follow) = (i, true);
        m.space.choose();
        // (the result and the depth map give way to the frame; in the room it is flown to)
        // (and while a place is corrected the result stays: the frame is what the brush takes)
        if m.look != Look::Space && !m.corrections.painting() {
            m.look = Look::Frame;
        }
        self.merge_correction_frame();
    }

    /// Keys of the area, before those of the photo list (`rating.rs`) and of the single image.
    pub(crate) fn merge_area_keys(&mut self, ctx: &egui::Context) {
        if !self.merge_area_active() || ctx.egui_wants_keyboard_input() || self.lib.import_open() || crate::key_scope::window_above(ctx) || self.slideshow.takes_window() {
            return;
        }
        let none = egui::Modifiers::NONE;
        for (key, side) in [(egui::Key::F7, Side::Left), (egui::Key::F8, Side::Right)] {
            if ctx.input_mut(|i| i.consume_key(none, key)) && !self.reveal_from_preview(ctx, Reveal::All) {
                self.merge_area_toggle(side);
            }
        }
        if let Some(shift) = self.tab_pressed.take() {
            if !self.reveal_from_preview(ctx, Reveal::All) {
                self.toggle_panels(shift);
            }
        }
        if crate::shortcuts::pressed(ctx, "search") {
            // (to the list, also from a closed side or another fach)
            self.merge_area.left_closed = false;
            self.placement.view_mut(self.area_view()).select_library();
            self.merge_area.finder.focus = true;
        }
        if self.merge_area.overview.open {
            self.merge_overview_keys(ctx);
        } else if !self.bracket_keys(ctx) {
            self.merge_area_frame_keys(ctx);
        }
        // the other keys of the list (stars, flags, labels) and those of Develop's own parts act on nothing here
        const OFF: [&str; 6] = ["f6", "toolbar", "info_overlay", "tab_info", "tab_edit", "camera_jpeg"];
        ctx.input_mut(|i| i.events.retain(|e| !OFF.iter().any(|id| crate::shortcuts::is_key_of(e, id))));
        use egui::Key::*;
        for k in [Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, P, U, B, PageUp, PageDown, Delete, Backspace] {
            ctx.input_mut(|i| i.consume_key(none, k));
        }
        if !crate::sections::interact::consumes_escape() && !crate::escape_guard::widget_took(ctx) && ctx.input_mut(|i| i.consume_key(none, egui::Key::Escape)) {
            // one layer per Esc; never the area itself
            let layer = if self.full_preview_on() {
                self.leave_full_preview(ctx, "Esc");
                "full preview"
            } else if let Some(layer) = self.merge_corrections_escape().or_else(|| self.bracket_escape()) {
                layer
            } else if self.merge_area.look != Look::Result && !self.merge_area.series.current().is_some_and(|s| s.open()) {
                self.merge_area.look = Look::Result;
                "merge area: other view"
            } else if self.escape_full_screen(ctx) {
                "app fullscreen"
            } else {
                "merge area: no open layer, stays"
            };
            crate::escape_guard::trace(layer);
        }
    }

    /// Those of a focus stack.
    fn merge_area_frame_keys(&mut self, ctx: &egui::Context) {
        let none = egui::Modifiers::NONE;
        // the frames stand where the photos of the list stand elsewhere: their keys are the frames'
        let n = self.merge_stack().map_or(0, |s| s.n());
        // (a key held down goes on through the frames)
        let took = |id: &str| crate::shortcuts::key_of(id).is_some_and(|(_, key)| ctx.input_mut(|i| i.consume_key(none, key)));
        let at = self.merge_area.at;
        let mut to = None;
        for (id, target) in [
            ("ma_prev", at.saturating_sub(1)),
            ("ma_up", at.saturating_sub(1)),
            ("ma_next", at + 1),
            ("ma_down", at + 1),
            ("ma_first", 0),
            ("ma_last", usize::MAX),
        ] {
            if took(id) {
                to = Some(target);
            }
        }
        if let Some(i) = to.filter(|_| n > 0) {
            self.merge_area_go(i.min(n - 1));
        }
        let once = crate::shortcuts::pressed(ctx, "ma_leave_out");
        if took("ma_leave_out") && once {
            self.merge_area_toggle_frame(at);
        }
        for (id, tool) in [("ma_restack", crate::merge_corrections::Tool::Restack), ("ma_paint", crate::merge_corrections::Tool::Paint)] {
            let once = crate::shortcuts::pressed(ctx, id);
            if took(id) && once {
                self.merge_correct(tool);
            }
        }
        let once = crate::shortcuts::pressed(ctx, "ma_used");
        if took("ma_used") && once && self.merge_stack().is_some_and(|s| !s.open) {
            self.merge_used_toggle();
        }
        if let Some(i) = self.merge_area.corrections.selected.filter(|_| crate::shortcuts::which(ctx, "ma_remove").is_some()) {
            self.merge_correction_remove(i);
        }
    }

    /// Over the photo in the viewer: depth map and gaps, the ruler, the switch of the views, what is shown.
    /// `source` = place under the pointer (fractions of the whole picture).
    pub(crate) fn merge_area_photo(&mut self, photo: &crate::merge_corrections::Photo, pointer: Option<[f32; 2]>) {
        let crate::merge_corrections::Photo { painter, rect, frame, full, avail, .. } = *photo;
        let ctx = photo.ui.ctx();
        if self.merge_area.bracket.now().is_some() {
            return self.bracket_photo(photo);
        }
        let Some(s) = self.merge_stack() else { return };
        self.merge_corrections_photo(photo, &s);
        self.merge_check_photo(photo, &s);
        let n = s.n();
        let look = self.merge_area.look;
        let depth = if look == Look::Depth { self.merge_area.depth.step(ctx, &self.worker, &s.info.key) } else { None };
        focus_panel::overlay(ctx, painter, rect, frame, full, &s.info, avail, (depth, matches!(look, Look::Result | Look::Depth) && focus_panel::gaps_shown()));
        // while something else is computed the map still belongs to the picture on screen: so do the frames it names
        let shown_out: BTreeSet<usize> = s.info.focus.as_ref().map(|(set, rep)| Draft::of(&s.info, set, rep).left_out).unwrap_or_default();
        self.merge_used_photo(photo, &s, &shown_out);
        let stage = self.merge_area_stage(avail);
        self.merge_area.over = None;
        if s.open {
            self.merge_area_photo_of_series(ctx, painter, rect, &s);
        } else {
            if look == Look::Space {
                self.merge_area_space(ctx, rect, &s, &shown_out, avail, stage);
            }
            self.merge_area_switch(ctx, stage, &[(Look::Result, "Ergebnis"), (Look::Frame, "Einzelaufnahme"), (Look::Depth, "Tiefe"), (Look::Space, "Raum")]);
        }
        let source = match look {
            Look::Frame => None,
            Look::Space => self.merge_area.space.pointed(),
            _ if s.info.pending => self.merge_area.build.newest(s.info.file),
            _ => pointer.and_then(|uv| focus_panel::source_at(&s.info.key, uv, n)).and_then(|i| nearest_used(i, n, &shown_out)),
        };
        self.merge_area.source = source;
        if let Some(place) = ruler::place(avail, self.merge_area_inset()) {
            let marks = self.merge_area.build.marks(ctx, s.info.file, s.info.pending && !s.open, s.marks(look == Look::Depth));
            let taken = self.merge_area.ends.taken(s.settings.far_first);
            let between = if s.open || s.info.pending { Vec::new() } else { crate::merge_quality::between(&s.report.series) };
            let r = Ruler { marks: &marks, between: &between, at: self.merge_area.at, source, ends: taken.names(), known: taken.known, swap: (!s.locked()).then_some(crate::tr("Nah und fern tauschen")), bracket: self.merge_bracket(&s) };
            let (did, pointed) = r.show(ctx, place, &mut self.merge_area.hand);
            if std::mem::replace(&mut self.merge_area.used.pointed, pointed) != pointed {
                ctx.request_repaint();
            }
            self.merge_used_switch(ctx, place, &s);
            match did {
                Some(Did::Go(i)) => self.merge_area_go(i),
                Some(Did::Toggle(i)) => self.merge_area_toggle_frame(i),
                Some(Did::Bracket { range, done }) => self.merge_bracket_moved(&s, range, done),
                Some(Did::Swap) => {
                    let far_first = self.merge_area.ends.swapped(s.settings.far_first);
                    self.merge_area_change(focus::Settings { far_first, ..s.settings.clone() });
                }
                None => {}
            }
        }
        let at = self.merge_area.at;
        // (the room shows all frames alike until one is chosen)
        let one = look == Look::Frame || look == Look::Space && self.merge_area.space.chosen();
        let text = match (look, source) {
            _ if one && s.lost(at) => Some(crate::trf!("Aufnahme {n} · fehlt", n = at + 1)),
            _ if one && s.left_out().contains(&at) => Some(crate::trf!("Aufnahme {n} · weggelassen", n = at + 1)),
            // (the result is still on screen: say so instead of passing it off as the frame)
            (Look::Frame, _) if !s.open && !self.merge_area.frames.has(at) => Some(crate::tr("Wird geladen …").to_string()),
            (Look::Depth, _) if !s.info.pending && self.merge_area.depth.waits(&s.info.key) => Some(crate::tr("Wird geladen …").to_string()),
            (Look::Space, _) if !self.merge_area.space.ready() => Some(crate::tr("Wird geladen …").to_string()),
            _ if one => Some(crate::trf!("Aufnahme {n}", n = at + 1)),
            _ if s.info.pending => self.merge_area.build.caption(s.info.file, s.used()),
            (_, Some(i)) => Some(crate::trf!("Aus Aufnahme {n}", n = i + 1)),
            _ => None,
        };
        if let Some(text) = self.merge_corrections_caption(&s).or(text) {
            caption(ctx, stage, &text);
        }
    }

    /// The frames as sheets one behind the other (`merge_space.rs`).
    fn merge_area_space(&mut self, ctx: &egui::Context, photo: Rect, s: &Stack, out: &BTreeSet<usize>, avail: Rect, stage: Rect) {
        let only = self.merge_area.space.only_subject;
        let extent = match self.merge_subject(ctx, s, only) {
            _ if !only => Extent::Whole,
            Found::Here(id) => Extent::Subject(id),
            Found::Looking | Found::None(_) => Extent::Sharp,
        };
        let m = &mut self.merge_area;
        let scene = merge_space::Scene {
            avail,
            stage,
            photo,
            key: &s.info.key,
            shown: self.current.as_ref().and_then(|c| c.shown.as_ref()),
            n: s.n(),
            used: (0..s.n()).filter(|i| !out.contains(i)).collect(),
            extent,
            at: m.at,
            near_first: m.ends.taken(s.settings.far_first).near_first,
            still: crate::zoom::reduced_motion(),
        };
        if let Some(i) = m.space.show(ctx, &scene) {
            (m.at, m.follow) = (i, true);
        }
    }

    /// The photo at hand of a series not merged yet: its preview in the place of the photo that stands for the series.
    fn merge_area_photo_of_series(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect, s: &Stack) {
        let image = s.info.list_files.get(self.merge_area.at).and_then(|f| self.lib.image_of_file(*f));
        self.merge_area_paint_photo(ctx, painter, rect, image);
    }

    /// The preview of `image` in the place of the photo of the viewer.
    pub(crate) fn merge_area_paint_photo(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect, image: Option<i64>) {
        if image.is_some() && image == self.active_photo() {
            return;
        }
        // (a photo that is gone shows nothing, never the one behind it)
        let tex = image.and_then(|i| self.lib.large_preview_in_full(ctx, i));
        if let Some(i) = image.filter(|_| tex.is_none()) {
            self.lib.request_thumbnails(&[i]);
        }
        let tex = tex.map(|t| t.id());
        self.merge_area.over = Some(tex);
        paint_over(ctx, painter, rect, tex, egui::Color32::WHITE);
    }

    /// The small overview while zoomed in: the frame shown large (`false`: it shows the photo as everywhere).
    pub(crate) fn merge_area_overview(&self, painter: &egui::Painter, rect: Rect, tint: egui::Color32) -> bool {
        let Some(tex) = self.merge_area.over.filter(|_| self.merge_area_active()) else { return false };
        paint_over(painter.ctx(), painter, rect, tex, tint);
        true
    }

    /// Distance of the ruler from the edge: with the panels shown the photo area has its own margin besides.
    fn merge_area_inset(&self) -> f32 {
        if self.merge_area.image_only { 12.0 } else { ruler::INSET }
    }

    /// Where the fitted photo stands in the photo area: beside the ruler, the same in all views (zoomed in it runs on
    /// under the ruler). Outside the area all of it.
    pub(crate) fn merge_area_stage(&self, avail: Rect) -> Rect {
        match self.merge_area_kind() {
            _ if !self.merge_area_active() => avail,
            Some(Kind::Hdr) => crate::light_ruler::above(avail),
            _ => ruler::beside(avail, self.merge_area_inset()),
        }
    }

    /// The views (result, frame …), floating at the top of the photo area.
    pub(crate) fn merge_area_switch(&mut self, ctx: &egui::Context, avail: Rect, views: &[(Look, &str)]) {
        let id = egui::Id::unique("merge-area-look");
        egui::Area::new(id).order(egui::Order::Foreground).pivot(egui::Align2::CENTER_TOP).fixed_pos(avail.center_top() + egui::vec2(0.0, 10.0)).constrain(false).show(ctx, |ui| {
            let slot = crate::float_backdrop::reserve(ui.painter());
            let r = egui::Frame::new().inner_margin(5.0).show(ui, |ui| {
                lr::segmented(ui, &mut self.merge_area.look, views);
            });
            crate::float_backdrop::place_faded(slot, r.response.rect, lr::RADIUS_SURFACE, 1.0);
        });
    }

    /// The stack whose frames the viewer keeps ready ([`crate::merge_frames::Frames::step`]).
    pub(crate) fn merge_area_wants(&self) -> Option<Info> {
        self.merge_area_active().then(|| self.merge_info()).flatten().filter(|i| i.focus.is_some())
    }
}

/// The picture `tex` over `rect`, as large as it fits; without one its dark ground.
fn paint_over(ctx: &egui::Context, painter: &egui::Painter, rect: Rect, tex: Option<egui::TextureId>, tint: egui::Color32) {
    painter.rect_filled(rect, 0.0, lr::gray(0x0c));
    if let Some(tex) = tex {
        paint_fitted(ctx, painter, rect, tex, tint);
    }
}

/// `tex` fitted into `rect`, over what is there.
pub(crate) fn paint_fitted(ctx: &egui::Context, painter: &egui::Painter, rect: Rect, tex: egui::TextureId, tint: egui::Color32) {
    let Some(size) = ctx.tex_manager().read().meta(tex).map(|m| m.size) else { return };
    let size = egui::vec2(size[0] as f32, size[1] as f32);
    let fit = size * (rect.width() / size.x.max(1.0)).min(rect.height() / size.y.max(1.0));
    painter.image(photo_minify::averaged(tex), Rect::from_center_size(rect.center(), fit), Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
}

/// What is shown, at the bottom of the photo area.
pub(crate) fn caption(ctx: &egui::Context, avail: Rect, text: &str) {
    egui::Area::new(egui::Id::unique("merge-area-caption")).order(egui::Order::Foreground).interactable(false).pivot(egui::Align2::CENTER_BOTTOM).fixed_pos(avail.center_bottom() - egui::vec2(0.0, 12.0)).constrain(false).show(ctx, |ui| {
        let slot = crate::float_backdrop::reserve(ui.painter());
        let r = egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT())).extend().selectable(false)));
        crate::float_backdrop::place_faded(slot, r.response.rect, lr::RADIUS_SURFACE, 1.0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(v: &[usize]) -> focus::Settings {
        focus::Settings { left_out: Some(v.to_vec()), ..Default::default() }
    }

    #[test]
    fn undo_and_redo_go_back_and_forth() {
        let mut s = Steps::default();
        let auto = focus::Settings::default();
        s.changed(auto.clone());
        s.changed(out(&[3]));
        assert_eq!(s.step(out(&[3, 4]), false), Some(out(&[3])));
        // back to the automatic choice, not to a list that says the same
        assert_eq!(s.step(out(&[3]), false), Some(auto.clone()));
        assert_eq!(s.step(auto.clone(), false), None);
        assert_eq!(s.step(auto.clone(), true), Some(out(&[3])));
        s.changed(out(&[3]));
        assert_eq!(s.step(out(&[9]), true), None, "a new change ends what could be redone");
    }

    #[test]
    fn what_was_asked_for_counts_until_it_is_there() {
        let (a, b) = (out(&[1]), out(&[1, 2]));
        assert!(!still_sent(&b, &b, 0.0, true, false), "arrived");
        assert!(still_sent(&b, &a, 60.0, true, false), "computing");
        assert!(still_sent(&b, &a, 60.0, false, true), "cancelled or failed: the recipe still says so");
        assert!(still_sent(&b, &a, 0.3, false, false), "its job is about to start");
        assert!(!still_sent(&b, &a, 5.0, false, false), "it was never stored");
    }

    #[test]
    fn a_source_is_never_a_frame_left_out() {
        let out: BTreeSet<usize> = [4, 5].into();
        assert_eq!(nearest_used(4, 10, &out), Some(3));
        assert_eq!(nearest_used(5, 10, &out), Some(6));
        assert_eq!(nearest_used(7, 10, &out), Some(7));
        assert_eq!(nearest_used(0, 0, &out), None);
    }

    #[test]
    fn warnings_name_their_frames() {
        let w = [focus::Warning::Alignment { frames: vec![2, 3] }, focus::Warning::Brightness { frame: 7, ev: 0.4 }, focus::Warning::Gap { before: 4, after: 5 }];
        assert_eq!((0..10).filter(|i| notable(&w, *i)).collect::<Vec<_>>(), [2, 3, 7]);
    }
}
