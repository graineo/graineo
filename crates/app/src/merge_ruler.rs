//! The depth ruler: the frames of a series as marks one below the other, the length of a mark = how much of the picture
//! comes from that frame. It takes the place of the filmstrip while looking into a merged photo.
//!
//! The geometry ([`Scale`]) is pure and knows nothing about focus or exposure; what a mark stands for is the caller's
//! ([`Mark`], the names of the two ends). With more frames than there is room for, the marks around one of them stay
//! apart and the others move together to a curve ([`Scale::y`]): a lens. It lies on the current frame, under the pointer
//! it goes along ([`Hand`]), so that every one of a thousand frames can be hit.

use crate::lr;
use crate::merge_quality::Between;
use eframe::egui;
use egui::{Color32, Pos2, Rect};

pub(crate) const WIDTH: f32 = 92.0;
/// In a narrow photo area, so more of it is left for the photo.
const NARROW: f32 = 68.0;
const NARROW_AREA: f32 = 560.0;
/// Between the ruler and the fitted photo.
const GAP: f32 = 8.0;
/// From the edge of the photo area: zoomed in the photo runs on under the ruler, which floats on it then.
pub(crate) const INSET: f32 = 8.0;
const MAX_H: f32 = 620.0;
const MIN_H: f32 = 160.0;
/// Room above and below the marks (the names of the ends, the count).
const TOP: f32 = 34.0;
const BOTTOM: f32 = 46.0;
/// Marks closer than this are spread around the current one.
const EVEN: f32 = 5.0;
/// Distance of the marks around the current one then.
const SPREAD: f32 = 9.0;
/// How far the pointer goes away from the lens before it follows.
const LEASH: f32 = 44.0;
/// Marks closer than this are drawn as a curve.
const CURVE: f32 = 2.5;
/// Wheel travel for one frame.
const WHEEL: f32 = 26.0;

/// One frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Mark {
    /// length of the mark, 0 … 1
    pub share: f32,
    pub left_out: bool,
    /// something is wrong with it
    pub notable: bool,
    /// colour of its depth, while the depth map is shown
    pub color: Option<Color32>,
}

/// Where the ruler stands in the photo area, `inset` away from its left edge (`None`: no room for one).
pub(crate) fn place(area: Rect, inset: f32) -> Option<Rect> {
    let w = if area.width() < NARROW_AREA { NARROW } else { WIDTH };
    let h = (area.height() * 0.82).min(MAX_H);
    (h >= MIN_H && area.width() >= WIDTH * 3.0).then(|| Rect::from_min_size(egui::pos2(area.left() + inset, (area.center().y - h / 2.0).round()), egui::vec2(w, h.round())))
}

/// What the ruler leaves of the photo area: the fitted photo stands beside it.
pub(crate) fn beside(area: Rect, inset: f32) -> Rect {
    place(area, inset).map_or(area, |r| Rect::from_min_max(egui::pos2(r.right() + GAP, area.top()), area.max))
}

/// The marks of `n` frames between `top` and `bottom`, those around frame `at` apart.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Scale {
    n: usize,
    at: usize,
    top: f32,
    bottom: f32,
    /// how fast the marks move together above and below ([`curve`]); 0: they are even
    curves: [f32; 2],
}

impl Scale {
    pub fn new(n: usize, at: usize, rect: Rect) -> Scale {
        let (top, bottom) = (rect.top() + TOP, rect.bottom() - BOTTOM);
        let at = at.min(n.saturating_sub(1));
        let pitch = (bottom - top) / n.saturating_sub(1).max(1) as f32;
        let curves = [at, n.saturating_sub(1) - at].map(|far| if pitch < EVEN { curve(pitch, SPREAD, far as f32) } else { 0.0 });
        Scale { n, at, top, bottom, curves }
    }

    fn even(&self, i: f32) -> f32 {
        self.top + (self.bottom - self.top) * i / self.n.saturating_sub(1).max(1) as f32
    }

    /// Height of frame `i`.
    pub fn y(&self, i: usize) -> f32 {
        let c = self.curves[(i > self.at) as usize];
        if c < 1e-4 || i == self.at {
            return self.even(i as f32);
        }
        let y0 = self.even(self.at as f32);
        // d frames away of `far` to the end, `room` points: apart at the lens, closer the farther away
        let (d, far, room) = if i < self.at { ((self.at - i) as f32, self.at as f32, self.top - y0) } else { ((i - self.at) as f32, (self.n - 1 - self.at) as f32, self.bottom - y0) };
        // log(1 + c d) / log(1 + c far): its slope at 0 is the wanted distance
        y0 + room * (c * d).ln_1p() / (c * far).ln_1p()
    }

    /// Distance of frame `i` to its nearest neighbour.
    fn pitch(&self, i: usize) -> f32 {
        let y = self.y(i);
        let before = (i > 0).then(|| y - self.y(i - 1));
        let after = (i + 1 < self.n).then(|| self.y(i + 1) - y);
        before.into_iter().chain(after).fold(f32::INFINITY, f32::min)
    }

    /// The frame whose mark is nearest to `y`.
    pub fn nearest(&self, y: f32) -> usize {
        // (the heights ascend)
        let (mut a, mut b) = (0, self.n.saturating_sub(1));
        while b - a > 1 {
            let m = (a + b) / 2;
            if self.y(m) <= y { a = m } else { b = m }
        }
        if (self.y(b) - y).abs() < (self.y(a) - y).abs() { b } else { a }
    }
}

/// What the pointer holds of the ruler between two frames of the window.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Hand {
    /// wheel travel not used yet
    rest: f32,
    /// the frame the lens lies on while the pointer is there
    lens: Option<usize>,
}

impl Hand {
    /// The scale with the pointer at `y`: the lens rests while the pointer is near it, and is drawn along behind when it
    /// goes on, so that turning round shows the frames just passed apart.
    fn scale(&mut self, n: usize, rect: Rect, at: usize, y: f32) -> Scale {
        let mut lens = self.lens.unwrap_or(at).min(n.saturating_sub(1));
        let even = Scale::new(n, 0, rect);
        let pitch = (even.bottom - even.top) / n.saturating_sub(1).max(1) as f32;
        let here = even.even(lens as f32);
        // (shorter towards the ends, where the lens has to arrive with the pointer)
        let leash = |room: f32| LEASH.min(room.max(0.0) / 2.0);
        let (above, below) = (leash(y - even.top), leash(even.bottom - y));
        if y - here > below {
            lens = (((y - below - even.top) / pitch - 1e-3).ceil().max(0.0) as usize).min(n.saturating_sub(1));
        } else if here - y > above {
            lens = ((y + above - even.top) / pitch + 1e-3).floor().max(0.0) as usize;
        }
        self.lens = Some(lens);
        Scale::new(n, lens, rect)
    }
}

/// c with `room * c / ln(1 + c far) = spread` (`even` = room / far), by halving; 0 when the even marks are apart enough.
fn curve(even: f32, spread: f32, far: f32) -> f32 {
    if far <= 1.0 || even >= spread {
        return 0.0;
    }
    let slope = |c: f32| even * far * c / (c * far).ln_1p();
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    while slope(hi) < spread && hi < 1e4 {
        hi *= 2.0;
    }
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if mid > 0.0 && slope(mid) < spread { lo = mid } else { hi = mid }
    }
    (lo + hi) / 2.0
}

/// Whole frames of a wheel travel (points, down = positive); the rest stays in `rest`.
pub(crate) fn wheel_steps(rest: &mut f32, travel: f32) -> i32 {
    if travel * *rest < 0.0 {
        *rest = 0.0;
    }
    *rest += travel;
    let steps = (*rest / WHEEL).trunc();
    *rest -= steps * WHEEL;
    steps as i32
}

/// What the pointer did on the ruler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Did {
    /// clicked, dragged or scrolled to this frame
    Go(usize),
    /// double click: out of the result, or back into it
    Toggle(usize),
    /// a handle of the bracket was dragged; `done`: it was let go
    Bracket { range: (usize, usize), done: bool },
    /// the names of the ends change places
    Swap,
}

pub(crate) struct Ruler<'a> {
    pub marks: &'a [Mark],
    pub at: usize,
    /// the frame to point out (the one under the pointer in the picture)
    pub source: Option<usize>,
    /// names of the two ends; not `known`: only assumed
    pub ends: [&'a str; 2],
    pub known: bool,
    /// a click on a name exchanges them (`None`: not possible now), with its tooltip
    pub swap: Option<&'a str>,
    /// neighbours with something wrong between them
    pub between: &'a [Between],
    /// a range of frames, with handles to change it
    pub bracket: Option<(usize, usize)>,
}

/// The bracket stands left of the marks.
const BRACKET_X: f32 = 5.0;
const HANDLE: egui::Vec2 = egui::vec2(16.0, 14.0);

/// The hand on a ruler: what the pointer and the wheel did in this window frame (this one and `light_ruler.rs`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Touch {
    pub drag: Option<Pos2>,
    pub click: Option<Pos2>,
    /// the click is the second of a double click
    pub double: bool,
    /// wheel travel in points, down (or right) = positive: on to the next frames
    pub wheel: f32,
}

pub(crate) fn touch(ctx: &egui::Context, resp: &egui::Response) -> Touch {
    let at = resp.interact_pointer_pos();
    let wheel = if resp.hovered() {
        crate::scroll_momentum::hold(ctx);
        let d = ctx.input(|i| i.smooth_scroll_delta);
        -if d.x.abs() > d.y.abs() { d.x } else { d.y }
    } else {
        0.0
    };
    Touch { drag: at.filter(|_| resp.dragged() && !resp.drag_started()), click: at.filter(|_| resp.clicked()), double: resp.double_clicked(), wheel }
}

/// The two handles of a bracket (`place` = where the one of an end lies); on one frame they lie on each other, and the
/// way of the drag says which it is. Returns the bracket dragged, and whether it was let go.
pub(crate) fn handles(ui: &egui::Ui, range: (usize, usize), place: impl Fn(bool) -> Rect, cursor: egui::CursorIcon, nearest: impl Fn(Pos2) -> Option<usize>) -> Option<((usize, usize), bool)> {
    let mut did = None;
    // the end held, and the bracket when the drag began
    type Held = (Option<bool>, (usize, usize));
    for end in [false, true] {
        let id = ui.scope_id().with(("ruler-bracket", end));
        let r = ui.interact(place(end), id, egui::Sense::drag());
        if r.hovered() || r.dragged() {
            ui.ctx().set_cursor_icon(cursor);
        }
        if r.drag_started() {
            let which = (range.0 != range.1).then_some(end);
            ui.data_mut(|d| d.insert_temp::<Held>(id, (which, range)));
        }
        let Some((which, was)) = ui.data(|d| d.get_temp::<Held>(id)) else { continue };
        let Some(to) = r.interact_pointer_pos().and_then(&nearest) else { continue };
        let which = which.or(if to == was.0 { None } else { Some(to > was.0) });
        if r.dragged() || r.drag_stopped() {
            let range = which.map_or(was, |end| crate::merge_corrections::dragged(was, end, to));
            ui.data_mut(|d| d.insert_temp::<Held>(id, (which, was)));
            did = Some((range, r.drag_stopped()));
        }
        if r.drag_stopped() {
            ui.data_mut(|d| d.remove_temp::<Held>(id));
        }
    }
    did
}

/// Colour of a mark; `plain`: with nothing to say about it.
pub(crate) fn mark_color(pointed: bool, notable: bool, plain: Color32) -> Color32 {
    if pointed {
        lr::ACCENT()
    } else if notable {
        lr::STATE_WARN()
    } else {
        plain
    }
}

/// A mark over `r`; what is left out is an outline.
pub(crate) fn paint_mark(p: &egui::Painter, r: Rect, left_out: bool, color: Color32) {
    if left_out {
        p.rect_stroke(r, 0.0, egui::Stroke::new(1.0, color), egui::StrokeKind::Inside);
    } else {
        p.rect_filled(r, 0.0, color);
    }
}

impl Ruler<'_> {
    /// Draw at `rect` over the photo. Returns what was done, and the frame whose mark the pointer is on.
    pub fn show(&self, ctx: &egui::Context, rect: Rect, hand: &mut Hand) -> (Option<Did>, Option<usize>) {
        let n = self.marks.len();
        egui::Area::new(egui::Id::unique("merge-ruler")).order(egui::Order::Foreground).fixed_pos(rect.min).constrain(false).show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(rect.size(), egui::Sense::click_and_drag());
            let pointer = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()).or(resp.hover_pos());
            // (the lens is not moved by a wheel under a resting pointer)
            let moved = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
            let scale = match pointer {
                Some(p) if moved || hand.lens.is_none() => hand.scale(n, rect, self.at, p.y),
                Some(_) => Scale::new(n, hand.lens.unwrap_or(self.at), rect),
                None => {
                    hand.lens = None;
                    Scale::new(n, self.at, rect)
                }
            };
            let mut did = None;
            let hover = resp.hover_pos().map(|p| scale.nearest(p.y));
            let touch = touch(ctx, &resp);
            if let Some(p) = touch.drag {
                did = Some(Did::Go(scale.nearest(p.y)));
            } else if let Some(i) = touch.click.map(|p| scale.nearest(p.y)) {
                // (a double click means the frame its first click chose)
                did = Some(if touch.double { Did::Toggle(self.at) } else { Did::Go(i) });
            }
            if resp.hovered() {
                let steps = wheel_steps(&mut hand.rest, touch.wheel);
                if steps != 0 {
                    let to = (self.at as i64 + steps as i64).clamp(0, n as i64 - 1) as usize;
                    hand.lens = Some(to);
                    did = Some(Did::Go(to));
                }
            }
            let held = self.handles(ui, rect, &scale);
            let names = self.names(rect).map(|(at, name)| {
                let g = ui.painter().layout_no_wrap(name.to_string(), egui::FontId::proportional(10.5), lr::TEXT());
                let r = ui.interact(egui::Align2::LEFT_CENTER.anchor_size(at, g.size()).expand2(egui::vec2(6.0, 4.0)), ui.scope_id().with(("ruler-end", at.y as i32)), if self.swap.is_some() { egui::Sense::click() } else { egui::Sense::hover() });
                if let Some(tip) = self.swap {
                    lr::hover_tip(ui, &r, tip);
                }
                if r.clicked() {
                    did = Some(Did::Swap);
                }
                r.hovered() && self.swap.is_some()
            });
            let hover = hover.filter(|_| !resp.dragged() && resp.hovered());
            self.paint(ui.painter(), rect, &scale, hover, names);
            (held.or(did), hover)
        }).inner
    }

    fn names(&self, rect: Rect) -> [(Pos2, &str); 2] {
        let x = rect.left() + 12.0;
        [(egui::pos2(x, rect.top() + 14.0), self.ends[0]), (egui::pos2(x, rect.bottom() - 30.0), self.ends[1])]
    }

    fn handles(&self, ui: &egui::Ui, rect: Rect, scale: &Scale) -> Option<Did> {
        let range = self.bracket?;
        let place = |end: bool| {
            let y = scale.y(if end { range.1 } else { range.0 }) + if end { 1.0 } else { -1.0 } * HANDLE.y / 2.0;
            Rect::from_center_size(egui::pos2(rect.left() + BRACKET_X + 2.0, y), HANDLE)
        };
        handles(ui, range, place, egui::CursorIcon::ResizeVertical, |p| Some(scale.nearest(p.y))).map(|(range, done)| Did::Bracket { range, done })
    }

    fn paint(&self, p: &egui::Painter, rect: Rect, scale: &Scale, hover: Option<usize>, named: [bool; 2]) {
        crate::float_backdrop::paint(p, rect, lr::RADIUS_SURFACE);
        let font = egui::FontId::proportional(10.5);
        for ((at, name), hot) in self.names(rect).into_iter().zip(named) {
            let color = if hot { lr::TEXT_STRONG() } else if self.known { lr::TEXT() } else { lr::TEXT_DIM() };
            p.text(at, egui::Align2::LEFT_CENTER, name, font.clone(), color);
        }
        if let Some((a, b)) = self.bracket {
            let (x, top, bottom) = (rect.left() + BRACKET_X, scale.y(a) - 3.0, scale.y(b) + 3.0);
            let line = egui::Stroke::new(2.0, lr::BLUE());
            p.line_segment([egui::pos2(x, top), egui::pos2(x, bottom)], line);
            for y in [top, bottom] {
                p.line_segment([egui::pos2(x - 1.0, y), egui::pos2(x + 6.0, y)], line);
            }
        }
        let count = format!("{} / {}", self.at + 1, self.marks.len());
        p.text(egui::pos2(rect.center().x, rect.bottom() - 12.0), egui::Align2::CENTER_CENTER, count, font.clone(), lr::TEXT());
        let x = rect.left() + 12.0;
        let length = |m: &Mark| 3.0 + (rect.width() - 43.0) * m.share.clamp(0.0, 1.0);
        let plain = |m: &Mark| m.color.unwrap_or(lr::TEXT_DIM());
        // (behind the marks)
        let behind = p.add(egui::Shape::Noop);
        let mut curve = egui::Mesh::default();
        for (i, m) in self.marks.iter().enumerate() {
            let (y, pitch) = (scale.y(i), scale.pitch(i));
            let pointed = self.source == Some(i) || hover == Some(i);
            if pitch < CURVE && i + 1 < self.marks.len() {
                let (next, y1) = (&self.marks[i + 1], scale.y(i + 1));
                let k = curve.vertices.len() as u32;
                for (m, y) in [(m, y), (next, y1)] {
                    let end = if m.left_out { 0.0 } else { length(m) };
                    curve.colored_vertex(egui::pos2(x, y), plain(m));
                    curve.colored_vertex(egui::pos2(x + end, y), plain(m));
                }
                curve.add_triangle(k, k + 1, k + 2);
                curve.add_triangle(k + 1, k + 2, k + 3);
                if !pointed && !m.notable {
                    continue;
                }
            }
            let h = (pitch - 1.0).clamp(1.0, 4.0);
            let size = if m.left_out { egui::vec2(7.0, h.max(3.0)) } else { egui::vec2(length(m), h) };
            paint_mark(p, Rect::from_min_size(egui::pos2(x, y - size.y / 2.0), size), m.left_out, mark_color(pointed, m.notable, plain(m)));
        }
        p.set(behind, curve);
        // where the sections begin
        for s in focus::sections::of(self.marks.len()).iter().skip(1) {
            let y = (scale.y(s.start - 1) + scale.y(s.start)) / 2.0;
            p.line_segment([egui::pos2(x - 4.0, y), egui::pos2(x - 1.0, y)], egui::Stroke::new(1.0, lr::TEXT_DIM()));
        }
        // a thin place joins its two marks, a missing frame stands dashed between them
        for b in self.between.iter().filter(|b| b.after < self.marks.len()) {
            let (x, a, b, missing) = (rect.left() + 12.0, scale.y(b.before), scale.y(b.after), b.missing);
            let (top, bottom) = (a + 4.0, (b - 4.0).max(a + 5.0));
            if !missing || b - a < 12.0 {
                p.rect_filled(Rect::from_min_max(egui::pos2(x, top), egui::pos2(x + 2.0, bottom)), 0.0, lr::STATE_WARN());
            } else {
                for k in 0..4 {
                    p.rect_filled(Rect::from_min_size(egui::pos2(x + 8.0 * k as f32, (a + b) / 2.0 - 1.0), egui::vec2(5.0, 2.0)), 0.0, lr::STATE_WARN());
                }
            }
        }
        // the frame under the pointer names itself beside its mark, the current one on a flag
        if let Some(i) = hover.filter(|i| *i != self.at && (scale.y(*i) - scale.y(self.at)).abs() > 16.0) {
            flag(p, rect, scale.y(i), i, lr::gray(0x3a), lr::TEXT_STRONG());
        }
        let y = scale.y(self.at);
        p.line_segment([egui::pos2(rect.left() + 8.0, y), egui::pos2(rect.right() - 6.0, y)], egui::Stroke::new(1.0, lr::TEXT_STRONG()));
        flag(p, rect, y, self.at, lr::TEXT_STRONG(), lr::PANEL());
    }
}

fn flag(p: &egui::Painter, rect: Rect, y: f32, i: usize, fill: Color32, text: Color32) {
    let r = Rect::from_center_size(Pos2::new(rect.right() - 20.0, y), egui::vec2(30.0, 18.0));
    p.rect_filled(r, lr::RADIUS_INNER, fill);
    p.text(r.center(), egui::Align2::CENTER_CENTER, (i + 1).to_string(), egui::FontId::proportional(10.5), text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ruler(h: f32) -> Rect {
        Rect::from_min_size(egui::pos2(12.0, 100.0), egui::vec2(WIDTH, h))
    }

    #[test]
    fn few_frames_stand_evenly_and_every_mark_is_hit() {
        let s = Scale::new(24, 9, ruler(620.0));
        assert!((s.y(0) - 134.0).abs() < 0.01 && (s.y(23) - 674.0).abs() < 0.01);
        for i in 0..24 {
            assert_eq!(s.nearest(s.y(i)), i);
        }
        assert_eq!((s.nearest(0.0), s.nearest(9999.0)), (0, 23));
    }

    /// 200 frames on 13 inches (photo area about 640 points high): the marks keep their order, those around the
    /// current one are apart enough to be hit, the current one stays under the pointer of a drag.
    #[test]
    fn two_hundred_frames_spread_around_the_current_one() {
        for at in [0, 1, 57, 100, 198, 199] {
            let s = Scale::new(200, at, ruler(525.0));
            for i in 1..200 {
                assert!(s.y(i) > s.y(i - 1), "{at}: {i}");
            }
            assert!((s.y(0) - 134.0).abs() < 0.01 && (s.y(199) - 579.0).abs() < 0.01, "{at}");
            for i in 0..200 {
                assert_eq!(s.nearest(s.y(i)), i);
            }
            for i in [at.saturating_sub(1), (at + 1).min(199)] {
                let d = (s.y(i) - s.y(at)).abs();
                // (one frame from the end there is no more room than the even scale has)
                assert!(i == at || d > 6.0 || at == 1 || at == 198, "{at}: {i} is {d} away");
            }
        }
    }

    /// Goes from frame `from` to `target`, three points too far and slowly back; how many points high its mark is then.
    /// The frame under the pointer goes one by one and never against it.
    fn way_back(n: usize, from: usize, target: usize) -> f32 {
        let r = ruler(525.0);
        let mut hand = Hand::default();
        let (mut y, way) = (Scale::new(n, from, r).y(from), if target > from { 1.0 } else { -1.0 });
        let mut last = from;
        let mut under = |y: f32, way: f32| {
            let i = hand.scale(n, r, from, y).nearest(y);
            let step = (i as f32 - last as f32) * way;
            assert!((0.0..=1.0).contains(&step), "{n}, {from} → {target}: from {last} to {i}");
            last = i;
            i
        };
        for _ in 0..4000 {
            if (under(y, way) as f32 - target as f32) * way >= 0.0 {
                break;
            }
            y += way * 0.25;
        }
        for _ in 0..12 {
            y = (y + way * 0.25).clamp(r.top() + TOP, r.bottom() - BOTTOM);
            under(y, way);
        }
        let seen = (0..320).filter(|_| {
            y = (y - way * 0.25).clamp(r.top() + TOP, r.bottom() - BOTTOM);
            under(y, -way) == target
        });
        seen.count() as f32 * 0.25
    }

    #[test]
    fn frame_613_of_a_thousand_is_hit() {
        for from in [0, 499, 999] {
            for target in [612, 613] {
                let seen = way_back(1000, from, target);
                assert!(seen >= 3.0, "{from} → {target}: {seen} points");
            }
        }
    }

    #[test]
    fn every_one_of_400_frames_is_hit() {
        for from in [0, 199, 399] {
            for target in (0..400).filter(|t| *t != from) {
                let seen = way_back(400, from, target);
                assert!(seen >= 2.5, "{from} → {target}: {seen} points");
            }
        }
    }

    #[test]
    fn a_small_photo_area_has_no_ruler() {
        assert!(place(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 150.0)), 0.0).is_none());
        assert!(place(Rect::from_min_size(Pos2::ZERO, egui::vec2(200.0, 700.0)), 0.0).is_none());
        let r = place(Rect::from_min_size(Pos2::ZERO, egui::vec2(420.0, 640.0)), 0.0).unwrap();
        assert!(r.top() > 0.0 && r.bottom() < 640.0 && r.width() == NARROW);
        assert_eq!(place(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 2000.0)), 0.0).unwrap().height(), MAX_H);
    }

    #[test]
    fn one_frame_or_none_do_not_break_it() {
        assert_eq!(Scale::new(1, 0, ruler(300.0)).nearest(50.0), 0);
        assert_eq!(Scale::new(0, 0, ruler(300.0)).nearest(50.0), 0);
        assert!(Scale::new(1, 5, ruler(300.0)).y(0).is_finite());
    }

    #[test]
    fn the_wheel_steps_every_26_points() {
        let mut rest = 0.0;
        assert_eq!(wheel_steps(&mut rest, 20.0), 0);
        assert_eq!(wheel_steps(&mut rest, 20.0), 1);
        assert_eq!(wheel_steps(&mut rest, 60.0), 2);
        assert_eq!(wheel_steps(&mut rest, -26.0), -1, "turning back starts anew");
    }

    #[test]
    fn the_fitted_photo_stands_beside_the_ruler() {
        for (w, inset) in [(420.0, 0.0), (900.0, 0.0), (1400.0, 12.0)] {
            let area = Rect::from_min_size(egui::pos2(300.0, 20.0), egui::vec2(w, 700.0));
            let (r, photo) = (place(area, inset).unwrap(), beside(area, inset));
            assert!(photo.left() >= r.right() + GAP && photo.right() == area.right() && photo.height() == area.height());
            assert!(photo.width() > w * 0.8, "{w}: {}", photo.width());
        }
        let low = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 150.0));
        assert_eq!(beside(low, 0.0), low);
    }
}
