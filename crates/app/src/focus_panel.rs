//! Tool "Zusammenfügen" for focus stacks, and its start in the library grid.
//!
//! - Grid, two or more photos selected ([`crate::App::merge_start_panel`]): "HDR · Fokus" (set to what the photos look
//!   like), the frames with a tick each, "Zusammenfügen".
//! - The open focus stack ([`crate::App::focus_panel`]): its frames with how much of the picture each of them made
//!   sharp, the border, the depth map over the photo. Changes are collected and merged by one click: a stack of many
//!   frames is read again as a whole.
//!
//! What a running merge says, cancelling and storing are those of every merge (`hdr_paint.rs`, `hdr_ui.rs`).

use eframe::egui;
use egui::Color32;
use std::collections::BTreeSet;
use std::sync::Mutex;

use crate::hdr_paint::Info;
use crate::hdr_ui::SourceRow;
use crate::lr;
use crate::menu::i18n::DeComma as _;
use crate::merge_kind::Kind;

/// A series that looks like a focus stack has at least this many frames.
const SERIES_MIN: usize = 3;
/// Seconds between two frames of a series, beside the exposure time.
const SERIES_GAP: f64 = 5.0;
/// The same where the pictures are looked at as well: focused by hand, a series takes its time.
pub(crate) const SERIES_GAP_LOOKED_AT: f64 = 20.0;
/// Spread (EV) from which a selection is taken for an exposure bracket.
const BRACKET_EV: f64 = 0.5;

/// Series of frames with one exposure in a set of photos: same camera, size and aperture, exposure within 0.2 EV, focal
/// length within 5 % (it changes with the focus in some lenses), one after the other. RAWs and finished pictures are
/// apart; pictures the camera wrote beside a series of RAWs are that series once more and left out.
pub(crate) fn series(rows: Vec<SourceRow>) -> Vec<Vec<SourceRow>> {
    series_within(rows, SERIES_GAP)
}

/// [`series`] with at most `gap` seconds between two frames.
pub(crate) fn series_within(rows: Vec<SourceRow>, gap: f64) -> Vec<Vec<SourceRow>> {
    let (raws, finished): (Vec<_>, Vec<_>) = rows.into_iter().filter(|r| r.capture.is_some()).partition(|r| library::is_raw(&r.format));
    let mut out = series_of_one_kind(raws, gap);
    let raws = out.len();
    for g in series_of_one_kind(finished, gap) {
        let beside = |r: &Vec<SourceRow>| r[0].camera == g[0].camera && r[0].moment() <= g[g.len() - 1].moment() && g[0].moment() <= r[r.len() - 1].moment();
        if !out[..raws].iter().any(beside) {
            out.push(g);
        }
    }
    out
}

fn series_of_one_kind(mut rows: Vec<SourceRow>, most: f64) -> Vec<Vec<SourceRow>> {
    rows.sort_by(|a, b| (&a.camera, a.moment(), &a.name).cmp(&(&b.camera, b.moment(), &b.name)));
    let near = |a: Option<f64>, b: Option<f64>, by: f64| a.zip(b).is_none_or(|(a, b)| (a - b).abs() <= by);
    let joins = |g: &[SourceRow], r: &SourceRow| {
        let (first, last) = (&g[0], &g[g.len() - 1]);
        let gap = (r.capture.unwrap_or(0) - last.capture.unwrap_or(0)) as f64;
        first.camera == r.camera
            && (first.width, first.height) == (r.width, r.height)
            && near(first.exif_ev(), r.exif_ev(), 0.2)
            && near(first.aperture, r.aperture, 0.01)
            && near(first.focal, r.focal, 0.05 * first.focal.unwrap_or(0.0))
            && gap <= most + last.time.unwrap_or(0.0)
            && g.len() < focus::MAX_FRAMES
    };
    let mut out: Vec<Vec<SourceRow>> = Vec::new();
    for r in rows {
        match out.last_mut().filter(|g| joins(g, &r)) {
            Some(g) => g.push(r),
            None => out.push(vec![r]),
        }
    }
    out.retain(|g| g.len() >= SERIES_MIN);
    out
}

/// What a selection is merged to unless the user says otherwise.
pub(crate) fn guess(rows: &[SourceRow]) -> Kind {
    if crate::hdr_ui::spread(rows) >= BRACKET_EV { Kind::Hdr } else { Kind::Focus }
}

pub(crate) fn warning_text(w: &focus::Warning) -> String {
    use focus::Warning::*;
    match w {
        Direction { frame } => crate::trf!("Der Fokus kehrt bei Aufnahme {n} um", n = frame + 1),
        Alignment { frames } => crate::trf!("Aufnahme {n} nicht sicher ausgerichtet", n = numbers(frames)),
        Brightness { frame, ev } => crate::trf!("Aufnahme {n} weicht um {ev} EV ab", n = frame + 1, ev = crate::hdr_ui::ev_label(*ev as f64)),
        Movement { share } => crate::trf!("Bewegung in {p} % des Bildes", p = (share * 100.0).ceil() as u32),
        Gap { before, after } => crate::trf!("Lücke zwischen Aufnahme {a} und {b}", a = before + 1, b = after + 1),
    }
}

/// "3, 5–8, 12" (counted from 1).
fn numbers(frames: &[usize]) -> String {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for f in frames {
        match out.last_mut().filter(|r| r.1 + 1 == *f) {
            Some(r) => r.1 = *f,
            None => out.push((*f, *f)),
        }
    }
    out.iter().map(|(a, b)| if a == b { format!("{}", a + 1) } else { format!("{}–{}", a + 1, b + 1) }).collect::<Vec<_>>().join(", ")
}

/// The lines under the frames: gaps as one line (their number), everything else worded on its own.
pub(crate) fn warning_lines(warnings: &[focus::Warning]) -> Vec<String> {
    let gap = |w: &&focus::Warning| matches!(w, focus::Warning::Gap { .. });
    let mut out: Vec<String> = warnings.iter().filter(|w| !gap(w)).map(warning_text).collect();
    match warnings.iter().filter(gap).collect::<Vec<_>>()[..] {
        [] => {}
        [one] => out.push(warning_text(one)),
        ref more => out.push(crate::trf!("{n} Lücken", n = more.len())),
    }
    out
}

/// What the panel changed and did not merge yet, of the photo `file` as computed under `key`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Draft {
    pub file: i64,
    pub key: String,
    pub left_out: BTreeSet<usize>,
    pub border: focus::Border,
}

impl Draft {
    pub fn of(info: &Info, settings: &focus::Settings, report: &focus::Report) -> Draft {
        // (what the merge left out by itself only it knows)
        let left_out = settings.left_out.as_ref().filter(|_| !settings.skip_unfit).unwrap_or(&report.left_out).iter().copied().collect();
        Draft { file: info.file, key: info.key.clone(), left_out, border: settings.border }
    }

    /// The settings to store: `None` as list when nothing about the frames was changed (the automatic stays).
    pub fn settings(&self, stored: &Draft, was: &focus::Settings) -> focus::Settings {
        let same = self.left_out == stored.left_out;
        let left_out = if same { was.left_out.clone() } else { Some(self.left_out.iter().copied().collect()) };
        focus::Settings { border: self.border, left_out, skip_unfit: same && was.skip_unfit, ..was.clone() }
    }

    /// May frame `i` still be taken out of `n`?
    pub fn can_leave(&self, i: usize, n: usize) -> bool {
        self.left_out.contains(&i) || n - self.left_out.len() > focus::MIN_FRAMES
    }
}

/// "Lücken zeigen".
static GAPS: Mutex<bool> = Mutex::new(false);

type Plane = (Vec<[f32; 3]>, usize, usize);
/// Depth map of a result as delivered with the merge's state, and the texture of its gaps.
static DEPTH: Mutex<Option<(String, Plane, Option<egui::TextureHandle>)>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn depth_arrived(key: &str, plane: Plane) {
    *lock(&DEPTH) = Some((key.to_string(), plane, None));
}

pub(crate) fn gaps_shown() -> bool {
    *lock(&GAPS)
}

pub(crate) fn show_gaps(on: bool) {
    *lock(&GAPS) = on;
}

/// The frame (of `n`) the picture `key` took the place `uv` from (fractions of the whole result), as the depth map
/// says; `None`: no map yet.
pub(crate) fn source_at(key: &str, uv: [f32; 2], n: usize) -> Option<usize> {
    let g = lock(&DEPTH);
    let (_, (px, w, h), _) = g.as_ref().filter(|(k, ..)| k == key)?;
    frame_at(px, *w, *h, uv, n)
}

/// Is the depth map of the result `key` there?
pub(crate) fn has_depth(key: &str) -> bool {
    lock(&DEPTH).as_ref().is_some_and(|(k, ..)| k == key)
}

/// The depth map of the result `key`, once it is there: per place (first frame 0 … last 1, certainty, gap), width, height.
pub(crate) fn with_depth<R>(key: &str, look: impl FnOnce(&[[f32; 3]], usize, usize) -> R) -> Option<R> {
    let g = lock(&DEPTH);
    g.as_ref().filter(|(k, ..)| k == key).map(|(_, (px, w, h), _)| look(px, *w, *h))
}

fn frame_at(px: &[[f32; 3]], w: usize, h: usize, uv: [f32; 2], n: usize) -> Option<usize> {
    if n == 0 || !(0.0..=1.0).contains(&uv[0]) || !(0.0..=1.0).contains(&uv[1]) {
        return None;
    }
    let (x, y) = (((uv[0] * w as f32) as usize).min(w.checked_sub(1)?), ((uv[1] * h as f32) as usize).min(h.checked_sub(1)?));
    Some((px.get(y * w + x)?[0].clamp(0.0, 1.0) * (n - 1) as f32).round() as usize)
}

/// Colours of the depth map, first frame to last (dark blue – teal – yellow, readable without red and green).
const RAMP: [[f32; 3]; 5] = [[68.0, 1.0, 84.0], [59.0, 82.0, 139.0], [33.0, 145.0, 140.0], [94.0, 201.0, 98.0], [253.0, 231.0, 37.0]];

pub(crate) fn ramp(at: f32) -> [u8; 3] {
    let p = at.clamp(0.0, 1.0) * (RAMP.len() - 1) as f32;
    let i = (p as usize).min(RAMP.len() - 2);
    std::array::from_fn(|c| (RAMP[i][c] + (RAMP[i + 1][c] - RAMP[i][c]) * (p - i as f32)).round() as u8)
}

/// The missing places as a veil.
fn gap_veil(gap: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(0xe0, 0x30, 0xc0, (gap.clamp(0.0, 1.0) * 150.0) as u8)
}

/// Depth (`show`: its picture, [`crate::merge_depth`]) and gaps over the photo (step back while a control outside the
/// photo is held, as for the masks).
pub(crate) fn overlay(ctx: &egui::Context, painter: &egui::Painter, rect: egui::Rect, frame: &crate::Frame, full: [f32; 2], info: &Info, avail: egui::Rect, show: (Option<egui::TextureId>, bool)) {
    if (show.0.is_none() && !show.1) || crate::masks_ui::control_held(ctx, painter, rect.intersect(avail)) {
        return;
    }
    let lay = |t: egui::TextureId| crate::paint_src_quad(painter, t, [0.0, 0.0, full[0], full[1]], frame, rect, Color32::WHITE);
    if let Some(t) = show.0 {
        lay(t);
    }
    if !show.1 {
        return;
    }
    let mut g = lock(&DEPTH);
    let Some((_, (px, w, h), tex)) = g.as_mut().filter(|(k, ..)| *k == info.key) else { return };
    let t = tex.get_or_insert_with(|| {
        let pixels = px.iter().map(|p| gap_veil(p[2])).collect();
        ctx.load_texture("focus-gaps", egui::ColorImage { size: [*w, *h], source_size: egui::vec2(*w as f32, *h as f32), pixels }, egui::TextureOptions::LINEAR)
    });
    lay(t.id());
}

pub(crate) fn small(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(egui::RichText::new(text).small().color(lr::TEXT_DIM())).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(n: usize, at: i64, time: f64) -> SourceRow {
        SourceRow {
            file: n as i64,
            image: n as i64,
            path: format!("/x/A{n:03}.DNG").into(),
            name: format!("A{n:03}.DNG"),
            format: "DNG".into(),
            camera: Some("Cam".into()),
            time: Some(time),
            iso: Some(100),
            aperture: Some(5.6),
            focal: Some(100.0),
            capture: Some(at),
            nanos: None,
            width: Some(60),
            height: Some(40),
        }
    }

    #[test]
    fn series_of_one_exposure_are_found() {
        let stack: Vec<SourceRow> = (0..12).map(|i| row(i, 100 + i as i64 / 4, 0.01)).collect();
        // a pause, another exposure, too few
        let mut rows = stack.clone();
        rows.extend((20..22).map(|i| row(i, 200, 0.01)));
        rows.extend((30..34).map(|i| row(i, 300 + i as i64, 0.04)));
        let mut other = row(40, 101, 0.01);
        other.camera = Some("Other".into());
        rows.push(other);
        let found: Vec<usize> = series(rows).iter().map(|g| g.len()).collect();
        assert_eq!(found, [12, 4]);
        assert!(series((0..5).map(|i| row(i, 100, 0.01 * 2f64.powi(i as i32))).collect()).is_empty(), "a bracket is none");
        assert_eq!(guess(&stack), Kind::Focus);
        assert_eq!(guess(&[row(0, 1, 0.01), row(1, 1, 0.04)]), Kind::Hdr);
    }

    /// JPEGs of a camera are a series like RAWs; those beside their RAWs are not a second one.
    #[test]
    fn finished_pictures_are_a_series_of_their_own() {
        let jpeg = |i: usize, at: i64| SourceRow { path: format!("/x/A{i:03}.JPG").into(), name: format!("A{i:03}.JPG"), format: "JPG".into(), ..row(100 + i, at, 0.01) };
        let raws: Vec<SourceRow> = (0..5).map(|i| row(i, 100 + i as i64, 0.01)).collect();
        let beside: Vec<SourceRow> = (0..5).map(|i| jpeg(i, 100 + i as i64)).collect();
        let later: Vec<SourceRow> = (10..14).map(|i| jpeg(i, 100 + i as i64)).collect();
        let found = series([raws, beside, later].concat());
        assert_eq!(found.iter().map(|g| (g[0].format.as_str(), g.len())).collect::<Vec<_>>(), [("DNG", 5), ("JPG", 4)]);
        assert_eq!(crate::hdr_ui::mismatch(&found[1], focus::MAX_FRAMES, Kind::Focus), None);
        assert!(crate::hdr_ui::mismatch(&found[1], focus::MAX_FRAMES, Kind::Hdr).unwrap().contains("RAW"), "a bracket needs RAWs");
        let mixed = [found[0].clone(), found[1].clone()].concat();
        assert!(crate::hdr_ui::mismatch(&mixed, focus::MAX_FRAMES, Kind::Focus).unwrap().contains("JPEG"));
    }

    #[test]
    fn the_depth_map_names_the_frame() {
        let px = [[0.0, 1.0, 0.0], [0.5, 1.0, 0.0], [1.0, 1.0, 0.0], [0.24, 1.0, 0.0]];
        let at = |u, v| frame_at(&px, 2, 2, [u, v], 21);
        assert_eq!([at(0.1, 0.1), at(0.9, 0.1), at(0.1, 1.0), at(1.0, 1.0)], [Some(0), Some(10), Some(20), Some(5)]);
        assert_eq!([at(-0.1, 0.5), at(0.5, 1.1)], [None, None]);
        assert_eq!(frame_at(&[], 0, 0, [0.5, 0.5], 3), None);
    }

    #[test]
    fn frame_numbers_are_put_together() {
        assert_eq!(numbers(&[2, 4, 5, 6, 7, 11]), "3, 5–8, 12");
        assert_eq!(numbers(&[]), "");
    }

    /// The automatic choice of the frames stays automatic until a tick is changed; two frames always remain.
    #[test]
    fn draft_keeps_the_automatic_choice() {
        let was = focus::Settings::default();
        let stored = Draft { left_out: [3].into(), ..Default::default() };
        let mut d = stored.clone();
        d.border = focus::Border::Fill;
        assert_eq!(d.settings(&stored, &was), focus::Settings { border: focus::Border::Fill, left_out: None, ..Default::default() });
        d.left_out.insert(0);
        assert_eq!(d.settings(&stored, &was).left_out, Some(vec![0, 3]));
        assert!(!d.can_leave(1, 4) && d.can_leave(0, 4));
    }
}
