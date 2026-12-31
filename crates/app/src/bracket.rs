//! Exposure brackets in the merge area (`merge_area.rs`): the frames by their exposure, merged or not yet, and what the
//! user does to them there. The recipe of a merged bracket is held and changed by `hdr_paint.rs` alone; what an unmerged
//! one is to be made with is a [`Plan`] of its series (`merge_series.rs`). This module owns what is looked at and ⌘Z.
//!
//! A step of ⌘Z is noticed, not announced: whatever changed the recipe since the last frame (a switch, a star, a stroke)
//! is one step once the mouse button is up. Develop steps that followed from it (the automatic tone, `hdr_auto.rs`) go
//! back with it.

use eframe::egui;
use egui::Rect;
use serde::{Deserialize, Serialize};
use std::rc::Rc;
use sysdirs::clock::Instant;

use crate::hdr_paint::{self, Clicks, Info};
use crate::hdr_ui::SourceRow;
use crate::merge_area::Look;
use crate::light_ruler::{self, Mark, Way};
use crate::merge_kind::Kind;
use crate::{lr, App};

/// What a bracket is to be merged with: the photos left out and the reference by their library files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Plan {
    pub settings: hdr::Settings,
    pub left_out: Vec<i64>,
    pub reference: Option<i64>,
}

impl Default for Plan {
    fn default() -> Self {
        Plan { settings: hdr::Settings::new_merge(), left_out: Vec::new(), reference: None }
    }
}

impl Plan {
    pub fn uses(&self, file: i64) -> bool {
        !self.left_out.contains(&file)
    }

    /// The settings of the merge of `used` (dark to bright).
    pub fn settings_for(&self, used: &[SourceRow]) -> hdr::Settings {
        let reference = self.reference.and_then(|f| used.iter().position(|r| r.file == f));
        hdr::Settings { reference, ..self.settings.clone() }
    }

    /// Without photo `file`, or with it again; a reference left out hands over to the frame nearest in exposure.
    /// `None`: too few would stay, or too many come together.
    fn toggled(&self, rows: &[SourceRow], file: i64) -> Option<Plan> {
        let mut p = self.clone();
        let used: Vec<&SourceRow> = rows.iter().filter(|r| self.uses(r.file)).collect();
        if !self.uses(file) {
            p.left_out.retain(|f| *f != file);
            return (used.len() < hdr::MAX_FRAMES).then_some(p);
        }
        if used.len() <= hdr::MIN_FRAMES {
            return None;
        }
        let before = self.reference_of(rows);
        if before == Some(file) {
            let ev: Vec<Option<f64>> = used.iter().map(|r| r.exif_ev()).collect();
            let at = used.iter().position(|r| r.file == file)?;
            p.reference = used.get(hdr_paint::next_reference(&ev, at, used.len())).map(|r| r.file);
        }
        // (the frame everything lies on stays, though another one is in the middle now)
        p.reference = p.reference.or(before.filter(|r| *r != file));
        p.left_out.push(file);
        Some(p)
    }

    /// The frame everything lies on: the one chosen, else the middle of those used.
    fn reference_of(&self, rows: &[SourceRow]) -> Option<i64> {
        let used: Vec<i64> = rows.iter().map(|r| r.file).filter(|f| self.uses(*f)).collect();
        self.reference.filter(|f| used.contains(f)).or_else(|| used.get(used.len() / 2).copied())
    }
}

/// Dark to bright, as the merge takes them.
pub(crate) fn by_exposure(rows: &mut [SourceRow]) {
    rows.sort_by(|a, b| a.exif_ev().unwrap_or(0.0).total_cmp(&b.exif_ev().unwrap_or(0.0)).then_with(|| a.name.cmp(&b.name)));
}

/// One frame of the list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shot {
    pub file: i64,
    pub image: Option<i64>,
    pub name: String,
    pub time: Option<f64>,
    /// relative to the reference
    pub ev: Option<f64>,
    pub used: bool,
    pub reference: bool,
    /// its place among the frames of the picture on screen
    pub source: Option<usize>,
    /// the library does not hold it any more
    pub lost: bool,
}

impl Shot {
    /// "−2 EV"; without shooting data its file name.
    pub fn title(&self) -> String {
        self.ev.map_or_else(|| self.name.clone(), ev_name)
    }
}

/// "−2 EV", "0 EV", "+1,3 EV".
pub(crate) fn ev_name(ev: f64) -> String {
    if ev.abs() < 0.05 { "0 EV".to_string() } else { format!("{} EV", crate::hdr_ui::ev_label(ev)) }
}

/// A bracket as the area shows it.
pub(crate) struct Bracket {
    pub info: Info,
    pub shots: Vec<Shot>,
    /// not merged yet: made with this
    pub plan: Option<Plan>,
}

impl Bracket {
    pub fn open(&self) -> bool {
        self.plan.is_some()
    }

    /// Sources cannot be read: nothing can be computed.
    pub fn locked(&self) -> bool {
        !self.info.missing.is_empty()
    }

    pub fn used(&self) -> usize {
        self.shots.iter().filter(|s| s.used).count()
    }

    /// Why ticks and stars do nothing now.
    pub fn frames_locked(&self) -> Option<String> {
        if self.locked() {
            Some(hdr_paint::locked_text(&self.info))
        } else if !self.info.in_step {
            Some(crate::tr("Rechnet …").to_string())
        } else {
            None
        }
    }
}

/// The recipe of a merged bracket as ⌘Z knows it: its frames and settings (of the automatic tone only the strength: what
/// it set is in the develop history).
#[derive(Clone, Debug, PartialEq)]
struct Held {
    files: Vec<i64>,
    settings: hdr::Settings,
    /// the switch and the value of "HDR-Leuchtkraft" (develop settings, set in the area as well)
    glow: (Option<bool>, f32),
}

impl Held {
    fn of((files, mut settings): (Vec<i64>, hdr::Settings), glow: (Option<bool>, f32)) -> Held {
        settings.auto_tone = settings.auto_tone.map(|a| hdr::AutoTone { applied: None, ..a });
        Held { files, settings, glow }
    }

    /// The same but for the automatic tone, which goes back with the develop history?
    fn same_picture(&self, other: &Held) -> bool {
        let plain = |s: &hdr::Settings| hdr::Settings { auto_tone: None, ..s.clone() };
        self.files == other.files && plain(&self.settings) == plain(&other.settings)
    }
}

/// What ⌘Z goes back to.
#[derive(Clone, Debug, PartialEq)]
enum Was {
    Held(Held),
    /// an unmerged bracket: its plan and its photos
    Plan(Plan, Vec<SourceRow>),
}

#[derive(Clone, Debug, PartialEq)]
struct Step {
    at: u64,
    was: Was,
}

/// A step taken back, for ⇧⌘Z: what stood before, and the develop steps that went with it.
struct Undone {
    now: Was,
    develop: usize,
}

type Listed = (i64, Vec<i64>, Vec<i64>, bool, u64, Instant, Vec<Shot>);

#[derive(Default)]
pub(crate) struct State {
    /// the bracket on screen (`None`: a focus stack, or nothing)
    now: Option<Rc<Bracket>>,
    /// the photo (or series, negative) the fields below belong to
    of: i64,
    /// the frame looked at, by its file
    pub at: i64,
    /// a frame held down in the list
    held: Option<(i64, Instant)>,
    /// where the light ruler stands
    way: Way,
    zero: Option<i64>,
    /// the mark or row the pointer is on
    pub pointed: Option<i64>,
    /// the row the pointer is on, noted while the list is drawn
    pub row: Option<i64>,
    pub origin: crate::bracket_origin::State,
    pub place: crate::bracket_place::State,
    /// clicks for the recipe, carried out in the next step
    pub clicks: Clicks,
    seen: Option<Held>,
    /// before this time the recipe was as in `seen`
    calm: u64,
    steps: Vec<Step>,
    undone: Vec<Undone>,
    /// ⌘Z itself changes the recipe: no new step
    own: bool,
    /// the frames of a merged bracket, looked up twice a second at most
    listed: Option<Listed>,
    /// per bracket where it was left
    places: std::collections::HashMap<i64, (Look, i64)>,
    /// "Mehr …" of the list of series is open
    pub more: bool,
    /// "Stichwort für das Ergebnis" as it is typed
    pub keyword: Option<String>,
}

impl State {
    /// Show the frame `source` of the merged photo `file` when it opens, or now.
    pub fn start_at(&mut self, file: i64, source: i64) {
        self.places.insert(file, (Look::Frame, source));
        if self.of == file {
            self.at = source;
        }
    }

    pub fn now(&self) -> Option<Rc<Bracket>> {
        self.now.clone()
    }

    /// Time of the last change, for the order of ⌘Z.
    pub fn last_step(&self) -> Option<u64> {
        self.steps.last().map(|s| s.at)
    }

    fn push(&mut self, at: u64, was: Was) {
        self.steps.push(Step { at, was });
        self.undone.clear();
    }

    /// Note what the recipe is now; a change since the last look is a step once nothing is held (`resting`).
    fn notice(&mut self, now: Held, resting: bool) {
        if self.own || self.seen.is_none() {
            (self.own, self.seen, self.calm) = (false, Some(now), crate::undo_order::tick());
            return;
        }
        if self.seen.as_ref() == Some(&now) {
            self.calm = crate::undo_order::tick();
        } else if resting {
            let was = self.seen.replace(now);
            let at = std::mem::replace(&mut self.calm, crate::undo_order::tick());
            if let Some(was) = was {
                self.push(at, Was::Held(was));
            }
        }
    }

    /// What the light ruler stands on: a frame, and the brighter neighbour laid over it with its share.
    fn stands(&self, b: &Bracket) -> (Option<i64>, Option<(i64, f32)>) {
        let at = b.shots.iter().find(|s| s.file == self.at);
        // (chosen by its row or key: exactly this one; two photos of one exposure share a place)
        if at.is_none_or(|s| s.ev.is_none_or(|e| (e as f32 - self.way.ev).abs() < 0.01)) {
            return (Some(self.at), None);
        }
        let (marks, files): (Vec<Mark>, Vec<i64>) = b.shots.iter().filter(|s| s.used).filter_map(|s| Some((Mark { ev: s.ev? as f32, ..Default::default() }, s.file))).unzip();
        match light_ruler::between(&marks, self.way.ev) {
            Some((i, k, share)) if i != k => (Some(files[i]), Some((files[k], share))),
            Some((i, ..)) => (Some(files[i]), None),
            None => (Some(self.at), None),
        }
    }

    /// The ruler goes to frame `file`.
    fn go(&mut self, b: &Bracket, file: i64) {
        self.at = file;
        if let Some(e) = b.shots.iter().find(|s| s.file == file).and_then(|s| s.ev) {
            self.way.ev = e as f32;
        }
    }

    /// The frame held down long enough to be shown.
    pub fn held(&self) -> Option<i64> {
        self.held.filter(|h| h.1.elapsed().as_millis() > 220).map(|h| h.0)
    }

    pub fn hold(&mut self, file: Option<i64>) {
        match (file, self.held) {
            (Some(f), Some(h)) if h.0 == f => {}
            (f, _) => self.held = f.map(|f| (f, Instant::now())),
        }
    }
}

impl App {
    pub(crate) fn bracket(&self) -> Option<Rc<Bracket>> {
        self.merge_area.bracket.now().filter(|_| self.merge_area_active())
    }

    /// Each frame in the area: is a bracket at hand? Then the area is about it.
    pub(crate) fn merge_bracket_step(&mut self, ctx: &egui::Context) -> bool {
        let made = self.merge_info().filter(|i| i.focus.is_none());
        let b = match made {
            Some(info) => {
                let shots = self.bracket_listed(&info);
                let offered: Vec<i64> = shots.iter().filter(|s| !s.used).map(|s| s.file).collect();
                let clicks = std::mem::take(&mut self.merge_area.bracket.clicks);
                if let Some(file) = hdr_paint::act(ctx, &info, clicks, &offered) {
                    self.merge_take_in(&info, &[file]);
                } else if let Some(files) = self.merge_add_due(&info) {
                    self.merge_take_in(&info, &files);
                }
                bracket_of(ctx, info, shots)
            }
            None if self.active_merged() == Some(Kind::Hdr) => {
                // (it loads)
                self.merge_area.bracket.now = None;
                return true;
            }
            None => match self.bracket_of_series() {
                Some(b) => b,
                None => {
                    self.merge_area.bracket.now = None;
                    return false;
                }
            },
        };
        let id = if b.open() { -(self.merge_area.series.current().map_or(0, |s| s.id) as i64) } else { b.info.file };
        let glow = self.bracket_glow();
        let m = &mut self.merge_area;
        let s = &mut m.bracket;
        if s.of != id {
            let reference = b.shots.iter().find(|s| s.reference).map_or(0, |s| s.file);
            let (look, at) = s.places.get(&id).copied().unwrap_or((Look::Result, reference));
            (s.of, s.at, m.look) = (id, at, look);
            (s.seen, s.steps, s.undone, s.held) = (None, Vec::new(), Vec::new(), None);
            s.place = Default::default();
            (m.corrections, m.check) = Default::default();
        }
        if !b.shots.iter().any(|x| x.file == s.at) {
            s.at = b.shots.iter().find(|s| s.reference).or(b.shots.first()).map_or(0, |s| s.file);
        }
        if b.open() {
            m.look = Look::Frame;
        } else if !matches!(m.look, Look::Result | Look::Frame | Look::Origin) {
            m.look = Look::Result;
        }
        s.places.insert(id, (m.look, s.at));
        // (another reference: the same frame is another number)
        let zero = b.shots.iter().find(|s| s.reference).map(|s| s.file);
        if s.zero != zero || m.look != Look::Frame {
            s.zero = zero;
            let at = s.at;
            s.go(&b, at);
        }
        if !b.open() {
            let resting = !ctx.input(|i| i.pointer.any_down());
            let held = Held::of(hdr_paint::held(ctx, &b.info), glow);
            // (its frames are not known before the result is read)
            if !held.files.is_empty() {
                s.notice(held, resting);
            }
        }
        // a frame instead of the result: the one held down, else the one looked at
        let shown = s.held().or((m.look == Look::Frame).then_some(s.at));
        if s.held.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        let source = |f: Option<i64>| f.and_then(|f| b.shots.iter().find(|x| x.file == f)).and_then(|x| x.source);
        let (under, over) = if s.held().is_some() || m.look != Look::Frame { (shown, None) } else { s.stands(&b) };
        hdr_paint::set_peek(ctx, source(under), over.and_then(|(f, share)| source(Some(f)).map(|i| (i, share))));
        let b = Rc::new(b);
        s.now = Some(b.clone());
        self.bracket_origin_step(&b);
        self.bracket_trace(ctx);
        true
    }

    /// The frames of a merged bracket and the photos beside it, with their absolute exposures.
    fn bracket_listed(&mut self, info: &Info) -> Vec<Shot> {
        let version = self.lib.list_version();
        let known = self.merge_area.bracket.listed.as_ref().filter(|l| l.0 == info.file && l.1 == info.source_files && l.2 == info.list_files && l.3 == info.in_step && l.4 == version && l.5.elapsed().as_millis() < 500);
        match known {
            Some(l) => l.6.clone(),
            None => {
                let shots = self.bracket_shots(info);
                self.merge_area.bracket.listed = Some((info.file, info.source_files.clone(), info.list_files.clone(), info.in_step, version, Instant::now(), shots.clone()));
                shots
            }
        }
    }

    /// Its frames and the photos offered, dark to bright, with their absolute exposures.
    fn bracket_shots(&self, info: &Info) -> Vec<Shot> {
        let rows = self.lib.hdr_rows_of_files(&info.list_files);
        let shot = |r: &SourceRow, source: Option<usize>| Shot { file: r.file, image: Some(r.image), name: r.name.clone(), time: r.time, ev: r.exif_ev(), used: source.is_some(), reference: false, source, lost: false };
        let mut shots: Vec<Shot> = (0..info.sources.len())
            .map(|i| match info.list_files.get(i).and_then(|f| rows.iter().find(|r| r.file == *f)) {
                Some(r) => shot(r, Some(i)),
                None => Shot { file: -1 - i as i64, image: None, name: info.sources[i].file_name().unwrap_or_default().to_string_lossy().to_string(), time: None, ev: None, used: true, reference: false, source: Some(i), lost: true },
            })
            .collect();
        if let Some(image) = self.active_photo() {
            shots.extend(self.lib.hdr_more_candidates(image, &info.list_files).iter().map(|r| shot(r, None)));
        }
        if shots.iter().all(|s| s.ev.is_some()) {
            shots.sort_by(|a, b| a.ev.unwrap_or(0.0).total_cmp(&b.ev.unwrap_or(0.0)));
        }
        shots
    }

    /// The series at hand, when it is a bracket not merged yet.
    fn bracket_of_series(&self) -> Option<Bracket> {
        let s = self.merge_area.series.current().filter(|s| s.kind == Kind::Hdr && s.open() && !s.rows.is_empty() && Some(s.stand_in) == self.active_photo())?;
        let plan = s.plan.clone();
        let reference = plan.reference_of(&s.rows);
        let zero = s.rows.iter().find(|r| Some(r.file) == reference).and_then(|r| r.exif_ev());
        let shots = s
            .rows
            .iter()
            .map(|r| {
                let used = plan.uses(r.file);
                Shot { file: r.file, image: Some(r.image), name: r.name.clone(), time: r.time, ev: r.exif_ev().zip(zero).map(|(a, b)| a - b), used, reference: Some(r.file) == reference, source: None, lost: crate::merge_series::lost(&r.path) }
            })
            .collect();
        Some(Bracket { info: Info::of_series(&s.name, &s.rows), shots, plan: Some(plan) })
    }

    /// Change what the unmerged bracket at hand is to be made with.
    pub(crate) fn bracket_plan(&mut self, plan: Plan) {
        self.bracket_planned(plan, None);
    }

    fn bracket_planned(&mut self, plan: Plan, rows: Option<Vec<SourceRow>>) {
        let Some(s) = self.merge_area.series.current().filter(|s| s.open() && (s.plan != plan || rows.is_some())) else { return };
        let was = Was::Plan(s.plan.clone(), s.rows.clone());
        self.merge_area.bracket.push(crate::undo_order::tick(), was);
        self.merge_area.series.planned(plan, rows);
    }

    /// Frame `file` out of the merge, or into it.
    pub(crate) fn bracket_toggle(&mut self, file: i64) {
        let Some(b) = self.bracket() else { return };
        let Some(shot) = b.shots.iter().find(|s| s.file == file) else { return };
        if let Some(plan) = &b.plan {
            let rows = self.merge_area.series.current().map(|s| s.rows.clone()).unwrap_or_default();
            match plan.toggled(&rows, file) {
                Some(p) => self.bracket_plan(p),
                None => self.status = if shot.used { crate::tr("Mindestens zwei Aufnahmen.").to_string() } else { crate::trf!("Höchstens {n} Fotos.", n = hdr::MAX_FRAMES) },
            }
            return;
        }
        if b.frames_locked().is_some() {
            return;
        }
        let clicks = &mut self.merge_area.bracket.clicks;
        match shot.source {
            Some(i) => clicks.leave = Some(i),
            None => clicks.take = Some(file),
        }
    }

    pub(crate) fn bracket_refer_to(&mut self, file: i64) {
        let Some(b) = self.bracket() else { return };
        match (&b.plan, b.shots.iter().find(|s| s.file == file && s.used && !s.reference)) {
            (Some(plan), Some(_)) => self.bracket_plan(Plan { reference: Some(file), ..plan.clone() }),
            (None, Some(s)) if b.frames_locked().is_none() => self.merge_area.bracket.clicks.reference = s.source,
            _ => {}
        }
    }

    /// Look at frame `file`.
    pub(crate) fn bracket_go(&mut self, file: i64) {
        if let Some(b) = self.bracket() {
            self.merge_area.bracket.go(&b, file);
        }
        self.bracket_looked();
    }

    /// Another frame was chosen: it is shown, or the brush takes it.
    fn bracket_looked(&mut self) {
        if !self.bracket_place_frame() {
            self.merge_area.look = Look::Frame;
        }
    }

    /// Keys of the area while a bracket is at hand; `false`: there is none.
    pub(crate) fn bracket_keys(&mut self, ctx: &egui::Context) -> bool {
        let Some(b) = self.bracket() else { return false };
        let took = |id: &str| crate::shortcuts::key_of(id).is_some_and(|(_, key)| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)));
        let n = b.shots.len();
        let at = b.shots.iter().position(|s| s.file == self.merge_area.bracket.at).unwrap_or(0);
        for (id, target) in [("ma_prev", at.saturating_sub(1)), ("ma_up", at.saturating_sub(1)), ("ma_next", at + 1), ("ma_down", at + 1), ("ma_first", 0), ("ma_last", usize::MAX)] {
            if took(id) && n > 0 {
                self.bracket_go(b.shots[target.min(n - 1)].file);
            }
        }
        let once = crate::shortcuts::pressed(ctx, "ma_leave_out");
        if took("ma_leave_out") && once {
            self.bracket_toggle(self.merge_area.bracket.at);
        }
        for (id, again) in [("ma_restack", true), ("ma_paint", false)] {
            let once = crate::shortcuts::pressed(ctx, id);
            if took(id) && once {
                self.bracket_place_tool(again);
            }
        }
        if crate::shortcuts::which(ctx, "ma_remove").is_some() {
            self.merge_area.bracket.clicks.delete = hdr_paint::selected(ctx);
        }
        true
    }

    /// One layer of Esc.
    pub(crate) fn bracket_escape(&mut self) -> Option<&'static str> {
        self.bracket()?;
        hdr_paint::put_brush_down(&self.egui_ctx).then_some("merge area: brush")
    }

    /// ⌘Z (`redo`: ⇧⌘Z) while a bracket is at hand; `false`: nothing of it to take back.
    pub(crate) fn bracket_undo(&mut self, redo: bool) -> bool {
        let Some(b) = self.bracket() else { return false };
        if b.locked() {
            return true;
        }
        let ctx = self.egui_ctx.clone();
        let now = match &b.plan {
            Some(p) => Was::Plan(p.clone(), self.merge_area.series.current().map(|s| s.rows.clone()).unwrap_or_default()),
            None => Was::Held(Held::of(hdr_paint::held(&ctx, &b.info), self.bracket_glow())),
        };
        // (before the develop steps that come back with it: they belong to this step again)
        let at = crate::undo_order::tick();
        let s = &mut self.merge_area.bracket;
        let (to, develop) = if redo {
            let Some(u) = s.undone.pop() else { return false };
            for _ in 0..u.develop {
                self.undo_develop(true);
            }
            (u.now, u.develop)
        } else {
            let Some(step) = s.steps.pop() else { return false };
            crate::hdr_auto::unwant(b.info.file);
            let mut develop = 0;
            while !b.open() && develop < 8 && self.develop_stamp().is_some_and(|t| t > step.at) {
                self.undo_develop(false);
                develop += 1;
            }
            // (just switched, no step of the develop history yet: taking it back makes it one)
            if develop == 0 && matches!((&step.was, &now), (Was::Held(a), Was::Held(b)) if a.glow != b.glow) {
                self.undo_develop(false);
                develop = 1;
            }
            (step.was, develop)
        };
        let s = &mut self.merge_area.bracket;
        if redo {
            s.steps.push(Step { at, was: now.clone() });
        } else {
            s.undone.push(Undone { now: now.clone(), develop });
        }
        match (to, now) {
            (Was::Plan(p, rows), _) => self.merge_area.series.planned(p, Some(rows)),
            (Was::Held(to), Was::Held(now)) => {
                s.own = true;
                if !to.same_picture(&now) {
                    hdr_paint::put(&ctx, &b.info, to.files, to.settings, develop > 0);
                } else if develop == 0 && to.settings.auto_tone.map(|a| a.strength) != now.settings.auto_tone.map(|a| a.strength) {
                    // (the strength moved, and the sliders were not set yet)
                    hdr_paint::put(&ctx, &b.info, to.files, to.settings, false);
                }
            }
            _ => {}
        }
        true
    }

    fn bracket_glow(&self) -> (Option<bool>, f32) {
        self.shown_merged().and_then(|(i, _)| self.entries.get(i)).map_or((None, 0.0), |e| (e.settings.hdr.on, e.settings.hdr.headroom))
    }

    /// When the last develop step of the photo on screen was made.
    fn develop_stamp(&self) -> Option<u64> {
        self.history.undo_stamp(&self.history_key(self.current.as_ref()?.index))
    }

    fn undo_develop(&mut self, redo: bool) {
        self.undo(redo);
    }

    /// Over the photo in the viewer: the views, the frame of an unmerged bracket or one left out, what is shown.
    pub(crate) fn bracket_photo(&mut self, photo: &crate::merge_corrections::Photo) {
        let Some(b) = self.bracket() else { return };
        let ctx = photo.ui.ctx().clone();
        let stage = self.merge_area_stage(photo.avail);
        self.merge_area.over = None;
        let s = &self.merge_area.bracket;
        let shown = s.held().or((self.merge_area.look == Look::Frame).then_some(s.at)).and_then(|f| b.shots.iter().find(|x| x.file == f));
        let (under, over) = if s.held().is_some() || self.merge_area.look != Look::Frame { (shown, None) } else {
            let (u, o) = s.stands(&b);
            let shot = |f: i64| b.shots.iter().find(|x| x.file == f);
            (u.and_then(shot), o.and_then(|(f, k)| shot(f).map(|x| (x, k))))
        };
        if let Some(shot) = under.filter(|x| x.source.is_none()) {
            self.merge_area_paint_photo(&ctx, photo.painter, photo.rect, shot.image);
        }
        if let Some((shot, share)) = over {
            let tex = if shot.source.is_some() { hdr_paint::peek_over(&ctx, &b.info).map(|t| t.0) } else { shot.image.and_then(|i| self.lib.large_preview_in_full(&ctx, i)).map(|t| t.id()) };
            if let Some(t) = tex {
                crate::merge_area::paint_fitted(&ctx, photo.painter, photo.rect, t, egui::Color32::WHITE.gamma_multiply(share));
            }
        }
        self.bracket_origin_photo(photo, &b);
        let between = over.is_some();
        if !b.open() {
            self.merge_area_switch(&ctx, crate::merge_light::beside(stage), &[(Look::Result, "Ergebnis"), (Look::Frame, "Einzelaufnahme"), (Look::Origin, "Herkunft")]);
            self.merge_light_switch(&ctx, stage);
            // (painting happens on the result)
            if self.merge_area.look != Look::Result {
                hdr_paint::put_brush_down(&ctx);
            }
        }
        let painted = self.bracket_place_caption(&b);
        let text = shown.map(|x| match x {
            _ if x.lost => crate::trf!("{a} · fehlt", a = x.title()),
            _ if !x.used => crate::trf!("{a} · weggelassen", a = x.title()),
            // (the result is still on screen: say so instead of passing it off as the frame)
            _ if x.source.is_some() && !hdr_paint::peek_ready(&ctx, &b.info) => crate::tr("Wird geladen …").to_string(),
            _ => x.title(),
        });
        // (on the way between two frames there is no single one to name; the ruler shows where it stands)
        if let Some(text) = text.filter(|_| !between).or(painted) {
            crate::merge_area::caption(&ctx, stage, &text);
        }
        self.bracket_ruler(&ctx, photo, &b);
    }

    fn bracket_ruler(&mut self, ctx: &egui::Context, photo: &crate::merge_corrections::Photo, b: &Rc<Bracket>) {
        let Some(place) = light_ruler::place(photo.avail) else { return };
        let facts = self.merge_area.bracket.origin.facts.clone().filter(|_| !b.open() && !b.info.pending);
        let colors = if self.merge_area.look == Look::Origin { crate::bracket_origin::colors(b) } else { Vec::new() };
        let share = |i: Option<usize>| facts.as_ref().and_then(|f| f.shares.get(i?).copied());
        let (marks, files): (Vec<Mark>, Vec<i64>) = b
            .shots
            .iter()
            .filter_map(|s| Some((Mark { ev: s.ev? as f32, share: share(s.source), used: s.used, reference: s.reference, notable: s.lost, color: s.source.and_then(|i| colors.get(i).copied()) }, s.file)))
            .unzip();
        let looking = self.merge_area.look == Look::Frame;
        let flaws = crate::bracket_origin::flaws(b, facts.as_ref());
        let bracket = self.bracket_place_range(b, &files);
        self.bracket_place_step(photo, b, &files, bracket);
        self.bracket_place_crops(photo, b, &files, &light_ruler::places(place, &marks, &flaws), place.top());
        let s = &mut self.merge_area.bracket;
        let ruler = light_ruler::Ruler { marks: &marks, flaws: &flaws, looking, bracket };
        let (did, pointed) = ruler.show(ctx, place, &mut s.way);
        s.pointed = pointed.map(|i| files[i]).or(s.row.take());
        match did {
            Some(light_ruler::Did::Moved) => {
                if let Some((i, k, share)) = light_ruler::between(&marks, s.way.ev) {
                    s.at = files[if share > 0.5 { k } else { i }];
                }
                self.bracket_looked();
                ctx.request_repaint();
            }
            Some(light_ruler::Did::Bracket { range, done }) => self.bracket_place_moved(b, &files, range, done),
            Some(light_ruler::Did::Toggle(i)) => self.bracket_toggle(files[i]),
            None => {}
        }
    }

    /// `GRAINEO_MERGE_AREA_TRACE`: the bracket as a line on stderr whenever it changes.
    fn bracket_trace(&mut self, ctx: &egui::Context) {
        let Some(b) = self.merge_area.bracket.now().filter(|_| crate::merge_area::tracing()) else { return };
        let (_, r) = hdr_paint::held(ctx, &b.info);
        let r = b.plan.as_ref().map_or(r, |p| p.settings.clone());
        let shots: Vec<String> = b.shots.iter().map(|s| format!("{}{}{}{}", if s.used { "" } else { "-" }, s.title().replace(' ', ""), if s.reference { "*" } else { "" }, if s.file == self.merge_area.bracket.at { "<" } else { "" })).collect();
        let s = &self.merge_area.bracket;
        let line = format!(
            "merge-area: bracket look={:?} shots=[{}] ghost={:?} output={:?} align={} strength={:?}/{:.2} areas={:?} busy={} in_step={} undo={} redo={} key={} {}",
            self.merge_area.look, shots.join(" "), r.ghost, r.output, r.align, r.auto_tone.map(|a| a.strength), r.fusion_strength, r.regions.iter().map(|a| (a.frames(), a.within.as_ref().map(|w| w.side))).collect::<Vec<_>>(), b.info.busy, b.info.in_step, s.steps.len(), s.undone.len(), b.info.key, self.merge_series_trace()
        );
        self.merge_area.trace(line);
    }
}

/// A merged bracket from its `shots` (absolute exposures).
fn bracket_of(ctx: &egui::Context, info: Info, mut shots: Vec<Shot>) -> Bracket {
    // (what is wanted, not what the picture still shows: a tick stays where it was set while the merge runs)
    let files = hdr_paint::wanted_files(&info);
    let of_picture = |i: usize| info.list_files.get(i).copied();
    let reference = match hdr_paint::settings_of(ctx, info.file).and_then(|s| s.reference) {
        Some(i) if !files.is_empty() => files.get(i.min(files.len() - 1)).copied(),
        _ => of_picture(info.reference.min(info.sources.len().saturating_sub(1))),
    };
    let at = shots.iter().position(|s| Some(s.file) == reference).or_else(|| shots.iter().position(|s| s.source == Some(info.reference)));
    let zero = at.and_then(|i| shots[i].ev);
    for (i, s) in shots.iter_mut().enumerate() {
        s.reference = Some(i) == at;
        s.used = if s.lost || files.is_empty() { s.source.is_some() } else { files.contains(&s.file) };
        s.ev = match (s.ev, zero) {
            (Some(a), Some(b)) => Some(a - b),
            _ => s.source.and_then(|i| info.ev.get(i)).map(|e| e - info.ev.get(info.reference).copied().unwrap_or(0.0)),
        };
    }
    Bracket { info, shots, plan: None }
}

/// The picture of a frame in the list, filling its place.
pub(crate) fn thumb(p: &egui::Painter, place: Rect, tex: Option<&egui::TextureHandle>, used: bool) {
    p.rect_filled(place, 0.0, lr::gray(0x0c));
    if let Some(t) = tex {
        p.image(t.id(), place, crate::merge_area_panels::filling(t, place), egui::Color32::WHITE.gamma_multiply(if used { 1.0 } else { 0.3 }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(file: i64, time: f64) -> SourceRow {
        SourceRow { file, image: file, path: format!("/x/{file}.dng").into(), name: format!("{file}.dng"), format: "DNG".into(), camera: None, time: Some(time), iso: Some(100), aperture: Some(8.0), focal: None, capture: Some(file), nanos: None, width: None, height: None }
    }

    #[test]
    fn a_reference_left_out_hands_over_and_two_frames_stay() {
        let rows: Vec<SourceRow> = [(1, 0.01), (2, 0.04), (3, 0.16)].map(|(f, t)| row(f, t)).to_vec();
        let p = Plan { reference: Some(3), ..Default::default() };
        let p = p.toggled(&rows, 3).expect("two stay");
        assert_eq!((p.left_out.clone(), p.reference), (vec![3], Some(2)));
        assert!(p.toggled(&rows, 1).is_none());
        let back = p.toggled(&rows, 3).unwrap();
        assert!(back.left_out.is_empty());
        assert_eq!(p.settings_for(&rows[..2]).reference, Some(1));
        // without a choice the middle, as the merge takes it
        assert_eq!(Plan::default().reference_of(&rows), Some(2));
        assert_eq!(Plan::default().settings_for(&rows).reference, None);
    }

    #[test]
    fn a_change_is_one_step_when_the_button_is_up() {
        let held = |k: f32| Held::of((vec![1, 2], hdr::Settings { fusion_strength: k, ..hdr::Settings::new_merge() }), (None, 2.0));
        let mut s = State::default();
        s.notice(held(1.0), true);
        for k in [0.9, 0.8, 0.7] {
            s.notice(held(k), false);
        }
        assert!(s.steps.is_empty());
        s.notice(held(0.6), true);
        assert_eq!(s.steps.iter().map(|s| s.was.clone()).collect::<Vec<_>>(), [Was::Held(held(1.0))]);
        s.notice(held(0.6), true);
        // what ⌘Z sets is no step
        s.own = true;
        s.notice(held(1.0), true);
        assert_eq!(s.steps.len(), 1);
    }

    #[test]
    fn a_plan_goes_through_the_store_unchanged() {
        let p = Plan { settings: hdr::Settings { ghost: hdr::ghost::Level::Fine, align: false, ..hdr::Settings::new_merge() }, left_out: vec![4], reference: Some(2) };
        assert_eq!(serde_json::from_value::<Plan>(serde_json::to_value(&p).unwrap()).unwrap(), p);
        assert_eq!(serde_json::from_str::<Plan>("{}").unwrap(), Plan::default());
    }
}
