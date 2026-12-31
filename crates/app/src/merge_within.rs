//! What a correction of a merged photo is limited to (`merge_corrections.rs`, `bracket_place.rs`): everywhere, the subject or the background. The
//! subject is that of the local masks (`subject_ui.rs`), found once on the result as the merge made it – without the
//! correction of the lens, which comes after the merge. The choice belongs to the correction and is stored with it
//! (`Within`); this module keeps the subject at hand and draws its edge. The room (`merge_space.rs`)
//! shows the same subject by itself ([`App::merge_subject`]).

use std::sync::Mutex;

use eframe::egui;
use focus::corrections::{Side, Within};

use crate::merge_area::Stack;
use crate::merge_corrections::{Lay, Photo};
use crate::{lr, App};

/// The subject of one result.
#[derive(Clone, Debug, PartialEq)]
struct Subject {
    file: i64,
    /// the part of the whole picture it was looked for in
    area: [f32; 4],
    /// name of its weights; `None`: there is none
    raster: Option<String>,
}

#[derive(Default)]
pub(crate) struct State {
    /// for the next stroke
    side: Option<Side>,
    subject: Option<Subject>,
    /// the photo and the part of it a search is running for
    looking: Option<(i64, [f32; 4])>,
    /// side asked for meanwhile
    wanted: Option<Side>,
    /// a search ended without an answer: not started again by itself
    failed: Option<(i64, [f32; 4])>,
    edge: Option<(String, egui::TextureHandle)>,
}

/// What the search brought (picked up by [`App::merge_within_step`]).
static FOUND: Mutex<Vec<(Subject, Option<String>)>> = Mutex::new(Vec::new());

/// The subject of the result for a view that shows it by itself.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Found {
    /// name of its weights over the result
    Here(String),
    Looking,
    /// none, with the reason
    None(&'static str),
}

/// The photo and the correction the limit is about.
pub(crate) struct Of {
    pub file: i64,
    /// the part of the whole picture the result shows
    pub area: [f32; 4],
    /// limit of the correction chosen (`None`: none is chosen, it is about the next stroke)
    pub chosen: Option<Option<Within>>,
    /// limits stored in the recipe: they know the subject
    pub known: Vec<Within>,
}

impl Of {
    pub fn stack(s: &Stack, lay: Lay, selected: Option<usize>) -> Of {
        let all = &s.settings.corrections;
        Of { file: s.info.file, area: part(lay), chosen: selected.and_then(|i| all.get(i)).map(|c| c.within.clone()), known: all.iter().filter_map(|c| c.within.clone()).collect() }
    }
}

/// The part of the whole picture the result shows.
fn part(lay: Lay) -> [f32; 4] {
    let (a, b) = (lay.to_whole([0.0, 0.0]), lay.to_whole([1.0, 1.0]));
    [a[0], a[1], b[0] - a[0], b[1] - a[1]]
}

fn within(side: Option<Side>, subject: Option<&Subject>) -> Option<Within> {
    let s = subject?;
    Some(Within { side: side?, raster: s.raster.clone()?, area: s.area })
}

impl State {
    pub fn searching(&self) -> bool {
        self.looking.is_some()
    }

    fn found(&self, file: i64, area: [f32; 4]) -> Option<Found> {
        const NOTHING: &str = "Kein Motiv erkannt";
        if let Some(s) = self.subject.as_ref().filter(|s| s.file == file && s.area == area) {
            return Some(s.raster.clone().map_or(Found::None(NOTHING), Found::Here));
        }
        if self.looking == Some((file, area)) {
            return Some(Found::Looking);
        }
        (self.failed == Some((file, area))).then_some(Found::None(NOTHING))
    }

    /// The limit of a new correction.
    pub fn next(&self) -> Option<Within> {
        within(self.side, self.subject.as_ref())
    }

    /// Here the subject was looked for, and there is none.
    fn none(&self, file: i64, area: [f32; 4]) -> bool {
        self.subject.as_ref().is_some_and(|s| s.file == file && s.area == area && s.raster.is_none())
    }
}

/// Why each of "Überall · Motiv · Hintergrund" cannot be chosen (empty: it can). `none`: looked for, nothing found.
fn locked_sides(can: bool, none: bool) -> [&'static str; 3] {
    let why = match (can, none) {
        (true, _) => "",
        (_, true) => "Kein Motiv erkannt",
        _ if cfg!(target_os = "macos") => "Braucht macOS 14 oder neuer",
        _ => "Gibt es nur unter macOS",
    };
    ["", why, why]
}

impl App {
    /// "Überall · Motiv · Hintergrund": of the correction chosen, else of the next stroke. Returns the new limit of the
    /// one chosen.
    pub(crate) fn merge_within_row(&mut self, ui: &mut egui::Ui, of: &Of) -> Option<Option<Within>> {
        let state = &self.merge_area.corrections.within;
        let now = state.wanted.or(of.chosen.as_ref().map_or(state.side, |c| c.as_ref().map(|w| w.side)));
        let none = state.none(of.file, of.area);
        let can = !none && segment::available(segment::Kind::Subject) != segment::Support::None;
        let tip = if none { "Kein Motiv erkannt" } else { "" };
        let locked = locked_sides(can || now.is_some(), none);
        let mut to = now;
        lr::segmented_locked_full_tips(ui, &mut to, &[(None, "Überall"), (Some(Side::Subject), "Motiv"), (Some(Side::Background), "Hintergrund")], &["", tip, tip], &locked);
        if to == now {
            return None;
        }
        if to.is_some() && !self.merge_subject_known(of) {
            self.merge_within_search(ui.ctx(), of, to);
            return None;
        }
        self.merge_area.corrections.within.wanted = None;
        self.merge_within_set(of, to)
    }

    /// The subject of the result; `look`: have it looked for if nobody did yet.
    pub(crate) fn merge_subject(&mut self, ctx: &egui::Context, s: &Stack, look: bool) -> Found {
        let Some(lay) = Lay::of(&s.report).filter(|_| !s.open) else { return Found::Looking };
        let of = Of::stack(s, lay, None);
        self.merge_subject_known(&of);
        if let Some(found) = self.merge_area.corrections.within.found(of.file, of.area) {
            return found;
        }
        if segment::available(segment::Kind::Subject) == segment::Support::None {
            return Found::None("Motiverkennung ist auf diesem System nicht verfügbar");
        }
        if look {
            self.merge_within_search(ctx, &of, None);
        }
        Found::Looking
    }

    /// Is the subject of the result at hand (also from a correction limited before)?
    fn merge_subject_known(&mut self, of: &Of) -> bool {
        let (file, area) = (of.file, of.area);
        let state = &mut self.merge_area.corrections.within;
        if state.subject.as_ref().is_some_and(|k| k.file == file && k.area == area) {
            return true;
        }
        let before = of.known.iter().find(|w| w.area == area);
        if let Some(w) = before {
            state.subject = Some(Subject { file, area, raster: Some(w.raster.clone()) });
        }
        before.is_some()
    }

    fn merge_within_set(&mut self, of: &Of, side: Option<Side>) -> Option<Option<Within>> {
        let state = &mut self.merge_area.corrections.within;
        state.side = side;
        of.chosen.is_some().then(|| state.next())
    }

    fn merge_within_search(&mut self, ctx: &egui::Context, of: &Of, side: Option<Side>) {
        let (file, area) = (of.file, of.area);
        let Some(e) = self.current.as_ref().and_then(|c| self.entries.get(c.index)) else { return };
        let state = &mut self.merge_area.corrections.within;
        let target = Some((file, area));
        state.wanted = side;
        if state.looking == target {
            return;
        }
        (state.looking, state.failed) = (target, None);
        let mut settings = e.settings.clone();
        (settings.raw.lens, settings.raw.lens_image, settings.raw.lens_manual_distortion) = (false, None, 0.0);
        let (path, ctx) = (e.path.clone(), ctx.clone());
        let ticket = crate::analysis_progress::begin(crate::analysis_progress::Tool::Subject, &path, crate::analysis_progress::DEVELOP);
        let done = move |raster: Option<String>, error: Option<String>| {
            FOUND.lock().unwrap_or_else(|e| e.into_inner()).push((Subject { file, area, raster }, error));
        };
        let work = move || {
            pools::platform::set_priority(pools::platform::Priority::UserInitiated);
            match crate::subject_ui::guarded("subject of a stack", || crate::subject_ui::subject_raster(&path, &settings, &ticket)) {
                Ok(raster) => done(raster, None),
                Err(e) => {
                    engine::log(&format!("subject of a stack: {e}"));
                    done(None, Some(e));
                }
            }
            drop(ticket);
            ctx.request_repaint();
        };
        crate::subject_ui::spawn_job("stack-subject", work, move |e| done(None, Some(e)));
    }

    /// Once per frame: take in what the search brought. Returns the new limit of the correction chosen.
    pub(crate) fn merge_within_step(&mut self, of: &Of) -> Option<Option<Within>> {
        let state = &mut self.merge_area.corrections.within;
        let here = (of.file, of.area);
        // another photo, or another part of it: the choice for the next stroke starts anew
        if state.subject.as_ref().is_some_and(|k| (k.file, k.area) != here) {
            (state.subject, state.side) = (None, None);
        }
        // (what was found for a photo left meanwhile, or for another border, was for nothing)
        let answers = std::mem::take(&mut *FOUND.lock().unwrap_or_else(|e| e.into_inner()));
        let Some((subject, error)) = answers.into_iter().rfind(|(f, _)| state.looking == Some((f.file, f.area))) else {
            if state.looking.is_some_and(|l| l != here) {
                (state.looking, state.wanted) = (None, None);
            }
            return None;
        };
        let side = state.wanted.take();
        state.looking = None;
        if let Some(e) = error {
            state.failed = Some((subject.file, subject.area));
            // (looked for by a view on its own: its switch says so)
            if side.is_some() && e != crate::analysis_progress::CANCELLED {
                let text = crate::menu::i18n::tr_msg(&e).to_string();
                self.library_actions(vec![crate::library_ui::Action::Status(text)]);
            }
            return None;
        }
        if (subject.file, subject.area) != here {
            return None;
        }
        let found = subject.raster.is_some();
        state.subject = Some(subject);
        if found && side.is_some() { self.merge_within_set(of, side) } else { None }
    }

    /// The edge of the subject over the photo while a correction at hand is limited; `painting`: the next stroke is
    /// one. `on_result`: fractions of the whole picture → of the result.
    pub(crate) fn merge_within_photo(&mut self, p: &Photo, of: &Of, painting: bool, on_result: impl Fn([f32; 2]) -> [f32; 2]) {
        let c = &mut self.merge_area.corrections;
        let limit = match &of.chosen {
            Some(limit) => limit.clone(),
            None => c.within.next().filter(|_| painting),
        };
        let Some(limit) = limit else { return };
        if c.within.edge.as_ref().is_none_or(|e| e.0 != limit.raster) {
            let Some(m) = masks::raster::resolve(&limit.raster) else { return };
            c.within.edge = Some((limit.raster.clone(), p.ui.ctx().load_texture("merge-subject-edge", outline(&m), egui::TextureOptions::LINEAR)));
        }
        let Some((_, tex)) = &c.within.edge else { return };
        let (a, b) = (on_result([limit.area[0], limit.area[1]]), on_result([limit.area[0] + limit.area[2], limit.area[1] + limit.area[3]]));
        let src = [a[0] * p.full[0], a[1] * p.full[1], (b[0] - a[0]) * p.full[0], (b[1] - a[1]) * p.full[1]];
        crate::paint_src_quad(&p.painter.with_clip_rect(p.painter.clip_rect().intersect(p.rect)), tex.id(), src, p.frame, p.rect, egui::Color32::WHITE);
    }
}

/// The edge of the subject as a dashed line.
fn outline(m: &masks::RasterData) -> egui::ColorImage {
    const DASH: usize = 12;
    let (w, h) = (m.width as usize, m.height as usize);
    let inside = |x: usize, y: usize| m.data[y * w + x] >= 128;
    let mut px = vec![egui::Color32::TRANSPARENT; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            if inside(x, y) && !(inside(x - 1, y) && inside(x + 1, y) && inside(x, y - 1) && inside(x, y + 1)) {
                let color = if (x + y) / DASH % 2 == 0 { egui::Color32::WHITE } else { egui::Color32::from_black_alpha(200) };
                px[y * w + x] = color;
            }
        }
    }
    egui::ColorImage::new([w, h], px)
}

#[cfg(test)]
mod tests {
    /// Without a subject the whole picture stays open, and both sides of the subject say why they are not.
    #[test]
    fn without_a_subject_only_the_whole_picture_can_be_chosen() {
        assert_eq!(super::locked_sides(false, true), ["", "Kein Motiv erkannt", "Kein Motiv erkannt"]);
        assert_eq!(super::locked_sides(false, false).map(str::is_empty), [true, false, false]);
        assert_eq!(super::locked_sides(true, false), [""; 3]);
    }

    use super::*;

    #[test]
    fn a_limit_needs_a_side_and_a_subject() {
        let s = |raster: Option<&str>| Subject { file: 1, area: [0.0, 0.0, 1.0, 1.0], raster: raster.map(String::from) };
        assert!(within(None, Some(&s(Some("a")))).is_none());
        assert!(within(Some(Side::Subject), None).is_none());
        assert!(within(Some(Side::Subject), Some(&s(None))).is_none(), "looked for, none there");
        assert_eq!(within(Some(Side::Background), Some(&s(Some("a")))).map(|w| (w.side, w.raster)), Some((Side::Background, "a".into())));
    }

    #[test]
    fn a_view_hears_what_became_of_the_search() {
        let whole = [0.0, 0.0, 1.0, 1.0];
        let mut state = State { looking: Some((1, whole)), ..Default::default() };
        assert_eq!((state.found(1, whole), state.found(2, whole)), (Some(Found::Looking), None));
        (state.looking, state.failed) = (None, Some((1, whole)));
        assert!(matches!(state.found(1, whole), Some(Found::None(_))), "not looked for again by itself");
        state.subject = Some(Subject { file: 1, area: whole, raster: Some("a".into()) });
        assert_eq!(state.found(1, whole), Some(Found::Here("a".into())));
    }

    #[test]
    fn the_outline_lies_on_the_edge() {
        let m = masks::RasterData { width: 40, height: 30, data: (0..40 * 30).map(|i| if i % 40 >= 20 { 255 } else { 0 }).collect() };
        let e = outline(&m);
        let drawn: Vec<usize> = e.pixels.iter().enumerate().filter(|(_, c)| c.a() > 0).map(|(i, _)| i % 40).collect();
        assert!(!drawn.is_empty() && drawn.iter().all(|x| *x == 20));
    }
}
