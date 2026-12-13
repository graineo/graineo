//! Readout box of the display at the top of the Edit tray (histogram, parade, waveform).
//!
//! Only numbers, in a small box with the ground and text of the image info box ([`lr::info_box_fill`]):
//! - pointer on the photo: the pixel's R G B (0–255 of the displayed rendition), each with a dot in its channel
//!   colour (no lines in the histogram)
//! - pointer in the display: the tone value under it (same 0–255 scale)
//!
//! The box stands at the top centre of the display. With pointer marks as dots or off it stays there; with lines it
//! makes way only when a line really falls into it (hysteresis, short glide) – never following the pointer. In the
//! parade each lane gets its own small value at its top (at its free end with lines). The pointer in the display
//! (tone value) still sends the box aside.

use crate::lr;
use egui::Rect;

/// What the box shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Readout {
    /// pixel under the pointer on the photo, display values 0–255
    /// with the clipping of each channel (display or RAW, scope_pointer.rs)
    Pixel([u8; 3], [crate::scope_pointer::Clip; 3]),
    /// tone value under the pointer in the display (0–1)
    Tone(f32),
}

/// Gap between the box and a pointer or mark before the box leaves its corner (points).
const NEAR: f32 = 6.0;
/// Extra distance before it comes back: the hysteresis that keeps it from switching at every move.
const HYSTERESIS: f32 = 22.0;
/// Below the clipping triangles of the top corners.
const TOP: f32 = 13.0;
const SIDE: f32 = 4.0;

/// Text of the box: fixed width (three digits, monospace), so it never changes its width while the pointer moves.
pub fn text(r: Readout, compact: bool) -> Vec<String> {
    match r {
        Readout::Pixel(v, _) => v.iter().map(|c| if compact { format!("{c:>3}") } else { format!(" {c:>3}") }).collect(),
        Readout::Tone(t) => vec![format!("{:>3}", tone_value(t))],
    }
}

/// Tone value 0–255 of a position 0–1 in the display.
pub fn tone_value(t: f32) -> u8 {
    (t.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
/// The corner the box should take: `right` is the current one. It leaves its corner only when something comes within
/// [`NEAR`] of its box and the other corner is free; it stays away until that thing is [`HYSTERESIS`] further.
pub fn choose_right(right: bool, left_box: Rect, right_box: Rect, avoid: &[f32]) -> bool {
    let strips: Vec<Rect> = avoid.iter().map(|&x| Rect::from_x_y_ranges(x..=x, f32::NEG_INFINITY..=f32::INFINITY)).collect();
    choose(usize::from(right), &[left_box, right_box], &strips) == 1
}

/// The place the box should take among `boxes` (`current` is the one it has): it leaves only when something of
/// `avoid` comes within [`NEAR`] of it and another place is free by [`NEAR`] + [`HYSTERESIS`] (the first such one).
#[cfg(test)]
pub fn choose(current: usize, boxes: &[Rect], avoid: &[Rect]) -> usize {
    let near = |b: Rect, m: f32| avoid.iter().any(|a| b.expand(m).intersects(*a));
    let current = current.min(boxes.len().saturating_sub(1));
    if boxes.is_empty() || !near(boxes[current], NEAR) {
        return current;
    }
    (0..boxes.len()).find(|&i| i != current && !near(boxes[i], NEAR + HYSTERESIS)).unwrap_or(current)
}

/// Least time between two moves of a box (seconds): it never goes back and forth in the same moment.
const MIN_STAY_S: f64 = 0.4;

/// Where the box goes (user, 03.12.2026): two places, `boxes[0]` (home, top centre) and `boxes[1]` (aside, top
/// right). Nothing may cover it: when a pointer mark (dot, or line with „Linien“) falls into the box at its place,
/// it glides to the other place and stays there, also after the mark has left; only a mark at the new place sends it
/// back. Never twice within [`MIN_STAY_S`], and never onto a place that is covered as well. Returns the place and
/// whether it moved.
pub fn place(current: usize, boxes: &[Rect; 2], avoid: &[Rect], since_move_s: f64) -> (usize, bool) {
    let hit = |b: Rect| avoid.iter().any(|a| b.intersects(*a));
    let current = current.min(1);
    if since_move_s >= MIN_STAY_S && hit(boxes[current]) && !hit(boxes[1 - current]) {
        (1 - current, true)
    } else {
        (current, false)
    }
}

/// Keeps the place of a box under `key` in the frame memory and moves it by [`place`].
fn placed(ui: &egui::Ui, key: egui::Id, boxes: &[Rect; 2], avoid: &[Rect]) -> usize {
    let now = ui.input(|i| i.time);
    let (current, moved_at) = ui.data(|d| d.get_temp::<(usize, f64)>(key)).unwrap_or((0, f64::NEG_INFINITY));
    let (i, moved) = place(current, boxes, avoid, now - moved_at);
    ui.data_mut(|d| d.insert_temp(key, (i, if moved { now } else { moved_at })));
    i
}

/// One laid-out box: its parts (text with an optional channel dot) and size.
struct Laid {
    parts: Vec<(std::sync::Arc<egui::Galley>, Option<usize>)>,
    raw_mark: Option<std::sync::Arc<egui::Galley>>,
    clipped: [crate::scope_pointer::Clip; 3],
    size: egui::Vec2,
    pad: egui::Vec2,
    dot: f32,
}

const GAP: f32 = 4.0;

fn lay(painter: &egui::Painter, texts: Vec<(String, Option<usize>)>, clipped: [crate::scope_pointer::Clip; 3], compact: bool, raw_mark: bool) -> Laid {
    let font = egui::FontId::monospace(if compact { 9.5 } else { 10.5 });
    let (ink, _, _) = lr::info_box_text();
    let dot = if compact { 2.0 } else { 2.5 };
    let parts: Vec<_> = texts.into_iter().map(|(s, k)| (painter.layout_no_wrap(s, font.clone(), ink), k)).collect();
    let raw_mark = raw_mark.then(|| painter.layout_no_wrap("RAW".into(), font.clone(), lr::SCOPE_CLIP_RAW_TEXT()));
    let dot_w = dot * 2.0 + 2.0;
    let text_h = parts.iter().map(|g| g.0.size().y).fold(0.0, f32::max);
    let w: f32 = parts.iter().map(|g| g.0.size().x + if g.1.is_some() { dot_w } else { 0.0 }).sum::<f32>() + GAP * (parts.len() as f32 - 1.0) + raw_mark.as_ref().map_or(0.0, |g| g.size().x + GAP);
    let pad = egui::vec2(if compact { 4.0 } else { 5.0 }, if compact { 1.5 } else { 2.5 });
    Laid { parts, raw_mark, clipped, size: egui::vec2(w, text_h) + pad * 2.0, pad, dot }
}

fn draw(ui: &egui::Ui, painter: &egui::Painter, id: egui::Id, back: Rect, l: Laid) {
    use crate::scope_pointer::Clip;
    let (ink, _, _) = lr::info_box_text();
    painter.rect_filled(back, lr::RADIUS_INNER, lr::info_box_fill());
    // hairline, so the box stays apart from the display ground in the light themes as well
    painter.rect_stroke(back, lr::RADIUS_INNER, egui::Stroke::new(1.0, lr::RULE()), egui::StrokeKind::Inside);
    let mut x = back.left() + l.pad.x;
    let colors = lr::HIST_CHANNELS();
    let dot = l.dot;
    for (g, k) in l.parts {
        if let Some(k) = k {
            // the same steady ring as on the dot in the display: the box text colour for the display, red for the RAW
            let ring = match l.clipped[k] {
                Clip::None => None,
                Clip::Display => Some(ink),
                Clip::Raw => Some(lr::SCOPE_CLIP_RAW_TEXT()),
            };
            if let Some(c) = ring {
                painter.circle_stroke(egui::pos2(x + dot, back.center().y), dot + 1.5, egui::Stroke::new(1.0, c));
            }
            painter.circle_filled(egui::pos2(x + dot, back.center().y), dot, colors[k]);
            x += dot * 2.0 + 2.0;
        }
        let gw = g.size().x;
        painter.galley(egui::pos2(x, back.top() + l.pad.y), g, ink);
        x += gw + GAP;
    }
    let raw = l.clipped.contains(&Clip::Raw);
    if let Some(g) = l.raw_mark {
        painter.galley(egui::pos2(x, back.top() + l.pad.y), g, lr::SCOPE_CLIP_RAW_TEXT());
    }
    if l.clipped.iter().any(|&c| c != Clip::None) {
        let r = ui.interact(back, id.with("clip-tip"), egui::Sense::hover());
        let tip = if raw { crate::tr("Roter Ring, RAW: Kanal im RAW übergelaufen, keine Zeichnung mehr") } else { crate::tr("Weißer Ring: Kanal in der Anzeige ausgebrannt (im RAW evtl. noch Zeichnung)") };
        lr::hover_tip(ui, &r, tip);
    }
}

/// Glides the box with key `key` to place `target` (0.15 s), returns where it is now.
fn glide(ui: &egui::Ui, key: egui::Id, target: egui::Pos2) -> egui::Pos2 {
    let ctx = ui.ctx();
    egui::pos2(ctx.animate_value_with_time(key.with("x"), target.x, 0.15), ctx.animate_value_with_time(key.with("y"), target.y, 0.15))
}

/// Paints the box in `display`. `marks`: the SDR part of a histogram (x = value); `plot`: the plot area of the
/// parade and waveform (the box stays inside it, off the scale labels) with `points`, the pointer marks drawn in it
/// (R, G, B; `parade`: one lane each); `mode`: how the marks are drawn. `pointer_x`: the pointer when it is over the
/// display.
#[allow(clippy::too_many_arguments)]
pub fn paint(ui: &egui::Ui, id: egui::Id, display: Rect, marks: Option<Rect>, plot: Option<Rect>, points: &[egui::Pos2], r: Readout, pointer_x: Option<f32>, mode: crate::scope_pointer::Mode, parade: bool) {
    use crate::scope_pointer::{Clip, Mode};
    let painter = ui.painter().with_clip_rect(display);
    // small display (S, low windows): smaller type
    let compact = display.height() < 110.0;
    let clipped = if let Readout::Pixel(_, c) = r { c } else { [Clip::None; 3] };
    // parade with a pixel: one small value at the top of each lane (R over red …)
    if let (Readout::Pixel(v, c), Some(p), true) = (r, plot, parade) {
        let lane_w = p.width() / 3.0;
        for k in 0..3 {
            let lane = Rect::from_min_size(egui::pos2(p.left() + lane_w * k as f32, p.top()), egui::vec2(lane_w, p.height())).shrink(SIDE);
            let mut one = [Clip::None; 3];
            one[k] = c[k];
            let l = lay(&painter, vec![(format!("{:>3}", v[k]), Some(k))], one, true, c[k] == Clip::Raw);
            let size = l.size;
            let boxes = [Rect::from_min_size(egui::pos2(lane.center().x - size.x / 2.0, lane.top()), size), Rect::from_min_size(egui::pos2(lane.right() - size.x, lane.top()), size)];
            // this channel's mark: its dot, or with lines its column and tick
            let keep: Vec<Rect> = match (mode, points.get(k)) {
                (Mode::Dots, Some(q)) => vec![Rect::from_center_size(*q, egui::vec2(9.0, 9.0))],
                (Mode::Lines, Some(q)) => vec![Rect::from_x_y_ranges(q.x - 0.5..=q.x + 0.5, lane.y_range()), Rect::from_center_size(*q, egui::vec2(20.0, 4.0))],
                _ => Vec::new(),
            };
            let key = id.with(("lane", k));
            let i = placed(ui, key, &boxes, &keep);
            let at = glide(ui, key, boxes[i].min);
            draw(ui, &painter, key, Rect::from_min_size(at, size), l);
        }
        return;
    }
    let texts: Vec<(String, Option<usize>)> = match r {
        Readout::Pixel(..) => text(r, true).into_iter().enumerate().map(|(k, s)| (s, Some(k))).collect(),
        Readout::Tone(_) => text(r, true).into_iter().map(|s| (s, None)).collect(),
    };
    let l = lay(&painter, texts, clipped, compact, clipped.contains(&Clip::Raw));
    let size = l.size;
    let (boxes, keep): ([Rect; 2], Vec<Rect>) = match plot {
        // parade and waveform: top centre of the plot, aside its top right
        Some(p) => {
            let inner = p.shrink(SIDE);
            let boxes = [Rect::from_min_size(egui::pos2(inner.center().x - size.x / 2.0, inner.top()), size), Rect::from_min_size(egui::pos2(inner.right() - size.x, inner.top()), size)];
            let mut keep: Vec<Rect> = match mode {
                Mode::Dots => points.iter().map(|q| Rect::from_center_size(*q, egui::vec2(9.0, 9.0))).collect(),
                Mode::Lines => {
                    // the column through the pixel and the ticks of R G B
                    let mut v: Vec<Rect> = points.first().map(|q| Rect::from_x_y_ranges(q.x - 0.5..=q.x + 0.5, p.y_range())).into_iter().collect();
                    v.extend(points.iter().map(|q| Rect::from_center_size(*q, egui::vec2(20.0, 4.0))));
                    v
                }
                Mode::Off => Vec::new(),
            };
            // the pointer in the display
            if let Some(q) = pointer_x.and_then(|_| ui.ctx().pointer_hover_pos()).filter(|q| p.contains(*q)) {
                keep.push(Rect::from_center_size(q, egui::vec2(9.0, 9.0)));
            }
            (boxes, keep)
        }
        // histogram: top centre below the clipping triangles, aside top right; lines are columns of the whole height,
        // dots sit on the base line
        None => {
            let mut keep: Vec<Rect> = pointer_x.iter().map(|&x| Rect::from_x_y_ranges(x - 0.5..=x + 0.5, f32::NEG_INFINITY..=f32::INFINITY)).collect();
            if let (Readout::Pixel(v, _), Some(m)) = (r, marks) {
                let x = |k: usize| m.left() + m.width() * v[k] as f32 / 255.0;
                match mode {
                    Mode::Lines => keep.extend((0..3).map(|k| Rect::from_x_y_ranges(x(k) - 0.5..=x(k) + 0.5, f32::NEG_INFINITY..=f32::INFINITY))),
                    Mode::Dots => keep.extend((0..3).map(|k| Rect::from_center_size(egui::pos2(x(k), m.bottom() - 5.0 - 6.0 * k as f32), egui::vec2(9.0, 9.0)))),
                    Mode::Off => {}
                }
            }
            (
                [
                    Rect::from_min_size(egui::pos2(display.center().x - size.x / 2.0, display.top() + TOP), size),
                    Rect::from_min_size(egui::pos2(display.right() - SIDE - size.x, display.top() + TOP), size),
                ],
                keep,
            )
        }
    };
    let key = id.with("hist-readout-corner");
    let corner = placed(ui, key, &boxes, &keep);
    let at = glide(ui, key, boxes[corner].min);
    draw(ui, &painter, id, Rect::from_min_size(at, size), l);
}

/// Test aid (own data folder only): `GRAINEO_HIST_TEST="photo=<u>,<v>"` stands for the pointer on the photo at u,v
/// (fractions of the shown image), `"hist=<t>"` for the pointer in the display at t (0–1 of its width or height).
pub fn test_pointer() -> Option<TestPointer> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    parse_test(&engine::env::var("GRAINEO_HIST_TEST").ok()?)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TestPointer {
    Photo(f32, f32),
    Display(f32),
}

fn parse_test(s: &str) -> Option<TestPointer> {
    let (k, v) = s.trim().split_once('=')?;
    match k {
        "photo" => {
            let (u, v) = v.split_once(',')?;
            Some(TestPointer::Photo(u.trim().parse().ok()?, v.trim().parse().ok()?))
        }
        "hist" => Some(TestPointer::Display(v.trim().parse().ok()?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes() -> (Rect, Rect) {
        (Rect::from_min_size(egui::pos2(4.0, 13.0), egui::vec2(100.0, 14.0)), Rect::from_min_size(egui::pos2(196.0, 13.0), egui::vec2(100.0, 14.0)))
    }

    #[test]
    fn the_box_leaves_its_corner_with_hysteresis() {
        let (l, r) = boxes();
        assert!(!choose_right(false, l, r, &[200.0]), "far away: stays left");
        assert!(choose_right(false, l, r, &[60.0]), "pointer over the box: goes right");
        assert!(choose_right(true, l, r, &[150.0]), "just left of the right box: stays");
        assert!(choose_right(true, l, r, &[110.0]), "near the left box again: no jump back");
        assert!(!choose_right(true, l, r, &[200.0]), "near the right box, left free: back");
        assert!(!choose_right(false, l, r, &[50.0, 250.0]), "both occupied: stays");
    }

    #[test]
    fn in_the_scopes_the_box_takes_a_free_corner() {
        // four corners of a plot 300×100; a dot near 100 % in the top left sends it to the top right, dots in both
        // top corners to the bottom left
        let size = egui::vec2(80.0, 16.0);
        let boxes = [
            Rect::from_min_size(egui::pos2(0.0, 0.0), size),
            Rect::from_min_size(egui::pos2(220.0, 0.0), size),
            Rect::from_min_size(egui::pos2(0.0, 84.0), size),
            Rect::from_min_size(egui::pos2(220.0, 84.0), size),
        ];
        let dot = |x: f32, y: f32| Rect::from_center_size(egui::pos2(x, y), egui::vec2(9.0, 9.0));
        assert_eq!(choose(0, &boxes, &[dot(150.0, 50.0)]), 0, "far away: stays");
        assert_eq!(choose(0, &boxes, &[dot(30.0, 8.0)]), 1);
        assert_eq!(choose(0, &boxes, &[dot(30.0, 8.0), dot(250.0, 8.0)]), 2);
        assert_eq!(choose(1, &boxes, &[dot(30.0, 8.0)]), 1, "the left dot does not call it back");
    }

    #[test]
    fn the_box_moves_only_when_covered_and_stays() {
        let size = egui::vec2(80.0, 16.0);
        let boxes = [Rect::from_min_size(egui::pos2(110.0, 0.0), size), Rect::from_min_size(egui::pos2(220.0, 0.0), size)];
        let line = |x: f32| Rect::from_x_y_ranges(x - 0.5..=x + 0.5, f32::NEG_INFINITY..=f32::INFINITY);
        let long = 10.0;
        assert_eq!(place(0, &boxes, &[], long), (0, false), "nothing there: home");
        assert_eq!(place(0, &boxes, &[line(105.0)], long), (0, false), "just beside: stays");
        assert_eq!(place(0, &boxes, &[line(150.0)], long), (1, true), "covered: aside");
        assert_eq!(place(1, &boxes, &[], long), (1, false), "the mark left: stays aside");
        assert_eq!(place(1, &boxes, &[line(150.0)], long), (1, false), "a mark at home does not call it back");
        assert_eq!(place(1, &boxes, &[line(250.0)], 0.1), (1, false), "not again within the least time");
        assert_eq!(place(1, &boxes, &[line(250.0)], long), (0, true), "covered aside: home");
        assert_eq!(place(0, &boxes, &[line(150.0), line(250.0)], long), (0, false), "both covered: no flapping");
    }

    #[test]
    fn the_text_keeps_its_width() {
        for v in [0u8, 7, 99, 255] {
            assert_eq!(text(Readout::Pixel([v, v, v], [crate::scope_pointer::Clip::None; 3]), false).iter().map(|s| s.len()).sum::<usize>(), 12);
            assert_eq!(text(Readout::Tone(v as f32 / 255.0), false)[0].len(), 3);
        }
        assert_eq!(tone_value(-1.0), 0);
        assert_eq!(tone_value(0.5), 128);
    }

    #[test]
    fn test_aid() {
        assert_eq!(parse_test("photo=0.25,0.5"), Some(TestPointer::Photo(0.25, 0.5)));
        assert_eq!(parse_test("hist=0.4"), Some(TestPointer::Display(0.4)));
        assert_eq!(parse_test("x=1"), None);
    }
}
