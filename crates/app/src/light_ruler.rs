//! The light ruler: the frames of a bracket as marks at their exposure, dark on the left, the length of a mark = how much
//! of the picture comes from that frame. It stands below the photo, where the filmstrip is elsewhere, and covers nothing.
//!
//! The pointer of the ruler moves without steps ([`Way`]): between two marks both frames are laid over each other, on a
//! mark (it settles there) the frame stands as it was taken. What the hand does and how a mark looks is shared with the
//! ruler of the focus stacks (`merge_ruler.rs`). The geometry is pure; what a mark stands for is the caller's.

use eframe::egui;
use egui::{Color32, Pos2, Rect};

use crate::{lr, merge_ruler};

pub(crate) const HEIGHT: f32 = 88.0;
/// Between the ruler and the fitted photo.
const GAP: f32 = 8.0;
/// A photo area lower than this keeps all of its height for the photo.
const MIN_AREA: f32 = 340.0;
/// Room for the names of the ends.
const ENDS: f32 = 70.0;
const LONGEST: f32 = 44.0;
const SHORTEST: f32 = 4.0;
/// How near a mark the pointer settles on it, in EV: while dragged, after the wheel.
const NEAR_DRAG: f32 = 0.18;
const NEAR_WHEEL: f32 = 0.3;
/// Wheel travel for one EV.
const WHEEL: f32 = 60.0;

/// One frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Mark {
    pub ev: f32,
    /// 0 … 1; `None`: not known (yet)
    pub share: Option<f32>,
    pub used: bool,
    pub reference: bool,
    /// something is wrong with it
    pub notable: bool,
    /// its colour while the origin is shown
    pub color: Option<Color32>,
}

/// An exposure the series lacks, dashed; or a step between two frames that is too wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Flaw {
    Missing(f32),
    Wide(f32, f32),
}

/// The strip in the photo area (`None`: no room for one).
pub(crate) fn place(area: Rect) -> Option<Rect> {
    (area.height() >= MIN_AREA).then(|| {
        let floor = area.bottom() - merge_ruler::INSET;
        Rect::from_min_max(egui::pos2(area.left() + merge_ruler::INSET, floor - HEIGHT), egui::pos2(area.right() - merge_ruler::INSET, floor))
    })
}

/// What the ruler leaves of the photo area.
pub(crate) fn above(area: Rect) -> Rect {
    place(area).map_or(area, |r| Rect::from_min_max(area.min, egui::pos2(area.right(), r.top() - GAP)))
}

/// EV ↔ points.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Scale {
    left: f32,
    right: f32,
    from: f32,
    to: f32,
}

impl Scale {
    pub fn new(rect: Rect, marks: &[Mark], flaws: &[Flaw]) -> Scale {
        let evs = marks.iter().map(|m| m.ev).chain(flaws.iter().filter_map(|f| if let Flaw::Missing(e) = f { Some(*e) } else { None }));
        let (from, to) = evs.fold((f32::MAX, f32::MIN), |(a, b), e| (a.min(e), b.max(e)));
        let (from, to) = if from > to { (0.0, 0.0) } else { (from, to) };
        // (the frames of a narrow bracket do not spread over the whole width)
        let spare = (4.0 - (to - from)).max(0.0) / 2.0;
        Scale { left: rect.left() + ENDS, right: rect.right() - ENDS, from: from - spare, to: to + spare }
    }

    pub fn x(&self, ev: f32) -> f32 {
        self.left + (self.right - self.left) * (ev - self.from) / (self.to - self.from).max(0.1)
    }

    pub fn ev(&self, x: f32) -> f32 {
        self.from + (self.to - self.from) * (x - self.left) / (self.right - self.left).max(1.0)
    }
}

fn nearest(marks: &[Mark], ev: f32) -> Option<usize> {
    (0..marks.len()).min_by(|a, b| (marks[*a].ev - ev).abs().total_cmp(&(marks[*b].ev - ev).abs()))
}

/// `ev`, or the mark it is near enough to.
fn settled(marks: &[Mark], ev: f32, near: f32) -> f32 {
    nearest(marks, ev).map(|i| marks[i].ev).filter(|e| (e - ev).abs() <= near).unwrap_or(ev)
}

/// What is shown at `ev`: a mark, or two neighbours with the share of the brighter one.
pub(crate) fn between(marks: &[Mark], ev: f32) -> Option<(usize, usize, f32)> {
    let at = nearest(marks, ev)?;
    if (marks[at].ev - ev).abs() < 0.01 {
        return Some((at, at, 0.0));
    }
    let below = (0..marks.len()).filter(|i| marks[*i].ev <= ev).max_by(|a, b| marks[*a].ev.total_cmp(&marks[*b].ev));
    let over = (0..marks.len()).filter(|i| marks[*i].ev > ev).min_by(|a, b| marks[*a].ev.total_cmp(&marks[*b].ev));
    match (below, over) {
        (Some(a), Some(b)) => Some((a, b, (ev - marks[a].ev) / (marks[b].ev - marks[a].ev).max(0.01))),
        _ => Some((at, at, 0.0)),
    }
}

/// Where the pointer of the ruler stands, and the wheel travel that settles once the wheel rests.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Way {
    pub ev: f32,
    rolling: bool,
}

/// What the pointer did on the ruler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Did {
    /// a handle of the bracket was dragged; `done`: it was let go
    Bracket { range: (usize, usize), done: bool },
    /// the way moved: frames are looked at
    Moved,
    /// double click on a mark: out of the merge, or back into it
    Toggle(usize),
}

pub(crate) struct Ruler<'a> {
    pub marks: &'a [Mark],
    pub flaws: &'a [Flaw],
    /// the frames are looked at: the pointer of the ruler is shown
    pub looking: bool,
    /// a range of marks, with handles to change it
    pub bracket: Option<(usize, usize)>,
}

/// The bracket stands below the names of the marks, its line this far below their foot.
const BRACKET_Y: f32 = 24.0;
const HANDLE: egui::Vec2 = egui::vec2(14.0, 18.0);

impl Ruler<'_> {
    /// Draw at `rect`. Returns what was done, and the mark the mouse is on.
    pub fn show(&self, ctx: &egui::Context, rect: Rect, way: &mut Way) -> (Option<Did>, Option<usize>) {
        egui::Area::new(egui::Id::unique("light-ruler")).order(egui::Order::Foreground).fixed_pos(rect.min).constrain(false).show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(rect.size(), egui::Sense::click_and_drag());
            let scale = Scale::new(rect, self.marks, self.flaws);
            let (lo, hi) = self.marks.iter().fold((f32::MAX, f32::MIN), |(a, b), m| (a.min(m.ev), b.max(m.ev)));
            let mut did = None;
            let pointed = resp.hover_pos().and_then(|p| nearest(self.marks, scale.ev(p.x)).filter(|i| (scale.x(self.marks[*i].ev) - p.x).abs() < 16.0));
            let touch = merge_ruler::touch(ctx, &resp);
            let held = self.bracket.and_then(|range| {
                let place = |end: bool| {
                    let x = scale.x(self.marks[if end { range.1 } else { range.0 }].ev) + if end { 1.0 } else { -1.0 } * (HANDLE.x / 2.0 + 1.0);
                    Rect::from_center_size(egui::pos2(x, rect.bottom() - 28.0 + BRACKET_Y - HANDLE.y / 2.0 + 4.0), HANDLE)
                };
                merge_ruler::handles(ui, range, place, egui::CursorIcon::ResizeHorizontal, |p| nearest(self.marks, scale.ev(p.x)))
            });
            if lo <= hi {
                if let Some(p) = touch.drag {
                    way.ev = settled(self.marks, scale.ev(p.x).clamp(lo, hi), NEAR_DRAG);
                    did = Some(Did::Moved);
                } else if let Some(i) = touch.click.and_then(|p| nearest(self.marks, scale.ev(p.x))) {
                    // (a double click means the frame its first click chose)
                    if let Some(at) = nearest(self.marks, way.ev).filter(|_| touch.double) {
                        did = Some(Did::Toggle(at));
                    } else {
                        way.ev = self.marks[i].ev;
                        did = Some(Did::Moved);
                    }
                }
                if touch.wheel != 0.0 {
                    way.ev = (way.ev + touch.wheel / WHEEL).clamp(lo, hi);
                    way.rolling = true;
                    did = Some(Did::Moved);
                }
                if way.rolling && ctx.input(|i| i.smooth_scroll_delta == egui::Vec2::ZERO) {
                    way.rolling = false;
                    let to = settled(self.marks, way.ev, NEAR_WHEEL);
                    if to != way.ev {
                        way.ev = to;
                        did = Some(Did::Moved);
                    }
                }
            }
            if let Some((range, done)) = held {
                did = Some(Did::Bracket { range, done });
            }
            self.paint(ui.painter(), rect, &scale, way.ev, pointed);
            (did, pointed)
        }).inner
    }

    fn paint(&self, p: &egui::Painter, rect: Rect, scale: &Scale, ev: f32, pointed: Option<usize>) {
        crate::float_backdrop::paint(p, rect, lr::RADIUS_SURFACE);
        let base = rect.bottom() - 28.0;
        let small = egui::FontId::proportional(lr::SMALL_SIZE);
        for (x, align, name) in [(rect.left() + 14.0, egui::Align2::LEFT_CENTER, crate::tr("dunkel")), (rect.right() - 14.0, egui::Align2::RIGHT_CENTER, crate::tr("hell"))] {
            p.text(egui::pos2(x, base), align, name, small.clone(), lr::TEXT_DIM());
        }
        p.hline(scale.left..=scale.right, base, egui::Stroke::new(1.0, lr::gray(0x4a)));
        // a tick for each EV
        let mut e = scale.from.ceil();
        while e <= scale.to + 0.01 {
            p.vline(scale.x(e), base..=base + 3.0, egui::Stroke::new(1.0, lr::gray(0x4a)));
            e += 1.0;
        }
        for f in self.flaws {
            match *f {
                Flaw::Wide(a, b) => drop(p.hline(scale.x(a)..=scale.x(b), base, egui::Stroke::new(2.0, lr::STATE_WARN()))),
                Flaw::Missing(at) => {
                    let r = Rect::from_min_max(egui::pos2(scale.x(at) - 3.0, base - LONGEST * 0.8), egui::pos2(scale.x(at) + 3.0, base));
                    let corners = [r.left_bottom(), r.left_top(), r.right_top(), r.right_bottom()];
                    p.extend(egui::Shape::dashed_line(&corners, egui::Stroke::new(1.0, lr::STATE_WARN()), 3.0, 3.0));
                    p.text(egui::pos2(r.center().x, base + 14.0), egui::Align2::CENTER_CENTER, label(at), small.clone(), lr::STATE_WARN());
                }
            }
        }
        for (i, m) in self.marks.iter().enumerate() {
            let x = scale.x(m.ev);
            let h = SHORTEST + (LONGEST - SHORTEST) * m.share.unwrap_or(0.12).clamp(0.0, 1.0).sqrt();
            let on = pointed == Some(i) || self.looking && (m.ev - ev).abs() < 0.01;
            let r = Rect::from_min_max(egui::pos2(x - 3.0, base - h), egui::pos2(x + 3.0, base));
            // (a colour of its own names the frame in the picture: it stays under the pointer)
            let lit = pointed == Some(i) && m.color.is_none();
            merge_ruler::paint_mark(p, r, !m.used, merge_ruler::mark_color(lit, m.notable, m.color.unwrap_or(lr::TEXT_DIM())));
            let font = if m.reference { lr::semibold(lr::SMALL_SIZE) } else { small.clone() };
            let text = if m.notable { lr::STATE_WARN() } else if m.reference || on { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
            p.text(egui::pos2(x, base + 14.0), egui::Align2::CENTER_CENTER, label(m.ev), font, text);
        }
        if let Some((a, b)) = self.bracket {
            let (from, to, y) = (scale.x(self.marks[a].ev) - 9.0, scale.x(self.marks[b].ev) + 9.0, base + BRACKET_Y);
            let line = egui::Stroke::new(2.0, lr::BLUE());
            p.line_segment([egui::pos2(from, y), egui::pos2(to, y)], line);
            for x in [from, to] {
                p.line_segment([egui::pos2(x, y + 1.0), egui::pos2(x, y - 4.0)], line);
            }
        }
        if self.looking {
            let x = scale.x(ev);
            p.vline(x, rect.top() + 9.0..=base, egui::Stroke::new(1.0, lr::TEXT_STRONG()));
            let tip: Vec<Pos2> = vec![egui::pos2(x - 5.0, rect.top() + 4.0), egui::pos2(x + 5.0, rect.top() + 4.0), egui::pos2(x, rect.top() + 11.0)];
            p.add(egui::Shape::convex_polygon(tip, lr::TEXT_STRONG(), egui::Stroke::NONE));
        }
    }
}

/// Where the marks stand on a ruler at `rect`.
pub(crate) fn places(rect: Rect, marks: &[Mark], flaws: &[Flaw]) -> Vec<f32> {
    let scale = Scale::new(rect, marks, flaws);
    marks.iter().map(|m| scale.x(m.ev)).collect()
}

/// "−2", "0", "+1,3".
fn label(ev: f32) -> String {
    if ev.abs() < 0.05 { "0".into() } else { crate::hdr_ui::ev_label(ev as f64) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(evs: &[f32]) -> Vec<Mark> {
        evs.iter().map(|ev| Mark { ev: *ev, used: true, ..Default::default() }).collect()
    }

    #[test]
    fn between_two_marks_both_frames_have_their_share() {
        let m = marks(&[-4.0, 0.0, 2.0]);
        assert_eq!(between(&m, 0.0), Some((1, 1, 0.0)));
        assert_eq!(between(&m, -1.0), Some((0, 1, 0.75)));
        assert_eq!(between(&m, 1.0), Some((1, 2, 0.5)));
        assert_eq!(between(&m, 9.0), Some((2, 2, 0.0)));
        assert_eq!(between(&[], 0.0), None);
    }

    #[test]
    fn the_pointer_settles_near_a_mark_only() {
        let m = marks(&[-2.0, 0.0, 2.0]);
        assert_eq!(settled(&m, 0.17, NEAR_DRAG), 0.0);
        assert_eq!(settled(&m, 0.25, NEAR_DRAG), 0.25);
        assert_eq!(settled(&m, 0.25, NEAR_WHEEL), 0.0);
    }

    #[test]
    fn the_scale_goes_both_ways_and_takes_missing_exposures_in() {
        let rect = Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(800.0, HEIGHT));
        let m = marks(&[-2.0, 0.0, 2.0]);
        let s = Scale::new(rect, &m, &[Flaw::Missing(-4.0)]);
        assert!((s.ev(s.x(-1.3)) + 1.3).abs() < 1e-3);
        assert!((s.x(-4.0) - (rect.left() + ENDS)).abs() < 0.01);
        let narrow = Scale::new(rect, &marks(&[0.0, 1.0]), &[]);
        assert!(narrow.x(1.0) - narrow.x(0.0) < 200.0, "a narrow bracket keeps its proportions");
    }

    #[test]
    fn the_ruler_takes_its_height_from_the_photo_and_gives_it_back_where_there_is_none() {
        let area = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 700.0));
        assert_eq!(above(area).bottom() + GAP, place(area).unwrap().top());
        let low = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 300.0));
        assert_eq!((place(low), above(low)), (None, low));
    }
}
