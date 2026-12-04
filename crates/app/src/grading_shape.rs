//! Model and drawing helpers of the colour grading shapes, independent of how the wheels or a shared circle are
//! arranged in the section (that layout is still open). The three points (shadows, midtones, highlights; angle = hue,
//! distance from the centre = strength) can follow a shape.
//!
//! A shape can be chosen: free, one hue, analogous, complementary, split complementary, triad. With a
//! shape, turning one point turns the others along so the shape stays (strengths stay free per point); the shape lines
//! are drawn thinly. Choosing a shape moves the points to the nearest fitting arrangement (smallest weighted change of
//! hue), one undoable step. The roles follow the classic split-toning order: one hue = one ray; analogous = the three
//! side by side (midtones in the middle); complementary = a line (shadows against highlights, midtones on either end);
//! split = shadows opposite, midtones and highlights the two arms of the Y; triad = midtones on top, shadows and
//! highlights the other corners. "Automatisch" makes the dominant tonal range of the photo the active point and turns
//! the shape to the photo's colours ([`develop::harmony::auto_rotation_nodes`]).
//!
//! The shape is a state of the interface only (never stored with the edit): a photo opens with "Frei" unless its
//! angles fit a shape exactly ([`detect`]). The image calculation is unchanged: the points are the three wheel values.

// not wired into the section yet: the layout (wheels, shared circle or both) is decided on a mock-up first
#![allow(dead_code)]

use develop::harmony;
use develop::Settings;
use eframe::egui::{self, Stroke};

use crate::lr;

/// Three points: [hue in degrees, strength 0 … 1] for shadows, midtones, highlights.
pub type Points = [[f32; 2]; 3];

/// Shape of the three points on the circle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Free,
    Mono,
    Analogous,
    Complementary,
    Split,
    Triad,
}

impl Shape {
    pub const ALL: [Shape; 6] = [Shape::Free, Shape::Mono, Shape::Analogous, Shape::Complementary, Shape::Split, Shape::Triad];

    /// Short segment label and tooltip (German keys).
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Shape::Free => ("Frei", "Frei: jeder Punkt für sich"),
            Shape::Mono => ("Mono", "Einfarbig: alle drei auf einem Farbton, Stärken frei"),
            Shape::Analogous => ("Analog", "Analog: drei benachbarte Farbtöne (±30°), Mitten in der Mitte"),
            Shape::Complementary => ("Kompl.", "Komplementär: Schatten und Lichter gegenüber, Mitten auf einer Seite"),
            Shape::Split => ("Split", "Split-Komplementär: Schatten gegenüber, Mitten und Lichter als die beiden Arme des Y"),
            Shape::Triad => ("Dreikl.", "Dreiklang: drei Farbtöne im Abstand von 120°, Mitten oben"),
        }
    }

    /// Allowed hue offsets of (shadows, midtones, highlights) relative to a rotation; the arrangement with the smallest
    /// change is taken. Empty for [`Shape::Free`].
    pub fn arrangements(self) -> &'static [[f32; 3]] {
        match self {
            Shape::Free => &[],
            Shape::Mono => &[[0.0, 0.0, 0.0]],
            Shape::Analogous => &[[-30.0, 0.0, 30.0], [30.0, 0.0, -30.0]],
            Shape::Complementary => &[[0.0, 0.0, 180.0], [0.0, 180.0, 180.0]],
            Shape::Split => &[[0.0, 150.0, 210.0], [0.0, 210.0, 150.0]],
            Shape::Triad => &[[120.0, 0.0, 240.0], [240.0, 0.0, 120.0]],
        }
    }
}

/// Weight of a point when snapping: its strength, a point at zero still counts a little (it gets a defined hue).
fn weight(p: [f32; 2]) -> f32 {
    p[1].clamp(0.0, 1.0) + 0.05
}

/// Best (cost, rotation, offsets) of a shape for the points: smallest weighted squared change of hue, rotation in
/// steps of 0.1°.
fn fit(p: &Points, shape: Shape) -> Option<(f32, f32, [f32; 3])> {
    let mut best: Option<(f32, f32, [f32; 3])> = None;
    for off in shape.arrangements() {
        for k in 0..3600 {
            let r = k as f32 * 0.1;
            let cost: f32 = (0..3).map(|i| weight(p[i]) * harmony::delta(p[i][0], r + off[i]).powi(2)).sum();
            if best.is_none_or(|b| cost < b.0 - 1e-6) {
                best = Some((cost, r, *off));
            }
        }
    }
    best
}

/// The points moved to the nearest arrangement of `shape` (strengths unchanged); "Frei" leaves them.
pub fn snap(p: Points, shape: Shape) -> Points {
    let Some((_, r, off)) = fit(&p, shape) else { return p };
    std::array::from_fn(|i| [round_hue(r + off[i]), p[i][1]])
}

fn round_hue(h: f32) -> f32 {
    ((h * 10.0).round() / 10.0).rem_euclid(360.0)
}

/// Point `i` turned to hue `hue`: with a shape all points turn by the same angle (the shape stays), free only `i`.
pub fn turn(p: &mut Points, shape: Shape, i: usize, hue: f32) {
    if shape == Shape::Free {
        p[i][0] = hue.rem_euclid(360.0);
        return;
    }
    let d = harmony::delta(hue, p[i][0]);
    for q in p.iter_mut() {
        q[0] = (q[0] + d).rem_euclid(360.0);
    }
}

/// The shape whose arrangement the points have exactly (±0.5°), used when a photo is opened; needs at least two points
/// with a strength, else "Frei". Only the points with a strength count.
pub fn detect(p: &Points) -> Shape {
    let set: Vec<usize> = (0..3).filter(|&i| p[i][1] > 0.0).collect();
    if set.len() < 2 {
        return Shape::Free;
    }
    for shape in Shape::ALL.into_iter().skip(1) {
        for off in shape.arrangements() {
            let r = p[set[0]][0] - off[set[0]];
            if set.iter().all(|&i| harmony::delta(p[i][0], r + off[i]).abs() <= 0.5) {
                return shape;
            }
        }
    }
    Shape::Free
}

/// The three wheel values of an edit as points.
pub fn points(s: &Settings) -> Points {
    [s.grade_shadows, s.grade_midtones, s.grade_highlights]
}

/// Points back into the edit.
pub fn set_points(s: &mut Settings, p: Points) {
    s.grade_shadows = p[0];
    s.grade_midtones = p[1];
    s.grade_highlights = p[2];
}

// ── Drawing helpers, independent of the arrangement of wheels or circle ──

/// Screen direction of a hue as the grading wheels paint it: 0° = red to the right, counter-clockwise.
pub fn dir(h: f32) -> egui::Vec2 {
    let a = h.to_radians();
    egui::vec2(a.cos(), -a.sin())
}

/// Thin ring at the strength radius of the dragged point (`r`: radius of the wheel at strength 1).
pub fn paint_strength_ring(painter: &egui::Painter, center: egui::Pos2, r: f32, strength: f32) {
    painter.circle_stroke(center, r * strength.clamp(0.0, 1.0), Stroke::new(1.0, lr::gray_alpha(0xf0, 150)));
}

/// Small value box „F 32° · S 63“ beside the dragged point `pos` (above it in the lower half of the wheel, below it
/// in the upper half, so it never covers the centre). Painted only, takes no space (no layout jump).
pub fn paint_drag_value(painter: &egui::Painter, style: &egui::Style, center: egui::Pos2, pos: egui::Pos2, value: [f32; 2]) {
    let txt = crate::trf!("F {h}° · S {s}", h = value[0].round() as i32 % 360, s = (value[1] * 100.0).round() as i32);
    let anchor = pos + egui::vec2(0.0, if pos.y < center.y { 14.0 } else { -14.0 });
    let galley = painter.layout_no_wrap(txt, egui::TextStyle::Small.resolve(style), lr::TEXT_STRONG());
    let rect = egui::Align2::CENTER_CENTER.anchor_size(anchor, galley.size()).expand2(egui::vec2(4.0, 1.0));
    painter.rect_filled(rect, 2.0, lr::gray_alpha(0x10, 210));
    painter.galley(rect.min + egui::vec2(4.0, 1.0), galley, lr::TEXT_STRONG());
}

/// Thin shape lines for the points (`rim(h)`: screen position of hue `h` on the rim, `center`: centre of the circle
/// the shape is drawn on).
pub fn paint_shape_lines(painter: &egui::Painter, shape: Shape, p: &Points, center: egui::Pos2, rim: impl Fn(f32) -> egui::Pos2) {
    let line = Stroke::new(1.0, lr::gray_alpha(0x10, 170));
    match shape {
        Shape::Free => {}
        Shape::Mono => {
            painter.line_segment([center, rim(p[0][0])], line);
        }
        Shape::Analogous | Shape::Split => {
            for q in p.iter() {
                painter.line_segment([center, rim(q[0])], line);
            }
        }
        Shape::Complementary => {
            painter.line_segment([rim(p[0][0]), rim(p[0][0] + 180.0)], line);
        }
        Shape::Triad => {
            for i in 0..3 {
                painter.line_segment([rim(p[i][0]), rim(p[(i + 1) % 3][0])], line);
            }
        }
    }
}

/// Drag modifiers of a grading wheel or point: ⇧ = strength only (hue stays), ⌘ = hue only (strength stays).
pub fn drag_parts(m: egui::Modifiers) -> (bool, bool) {
    let hue = !m.shift;
    let strength = !m.command || m.shift;
    (hue, strength)
}

/// One drag step of point `i` to the pointer offset `v` from the centre (`r` = radius at strength 1), honouring the
/// modifiers and the shape.
pub fn drag_point(p: &mut Points, shape: Shape, i: usize, v: egui::Vec2, r: f32, m: egui::Modifiers) {
    let (hue, strength) = drag_parts(m);
    if hue {
        turn(p, shape, i, (-v.y).atan2(v.x).to_degrees().rem_euclid(360.0));
    }
    if strength {
        p[i][1] = (v.length() / r).clamp(0.0, 1.0);
    }
}

/// Oklab hue (as the photo's colours are measured) → HSV hue (as the wheels paint it), at a moderate chroma.
fn hsv_hue(h: f32) -> f32 {
    let c = harmony::from_lch(0.7, 0.12, h).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    egui::ecolor::Hsva::from_srgb(c).h * 360.0
}

/// "Automatisch": the dominant tonal range (`tones`, shares of shadows/midtones/highlights) becomes the active point;
/// the points with a strength turn together (their shape stays) so that they sit where the photo's colours are.
/// Returns the active point.
pub fn automatic(p: &mut Points, bins: &[(f32, f32)], tones: Option<[f32; 3]>) -> Option<usize> {
    let set: Vec<usize> = (0..3).filter(|&i| p[i][1] > 0.0).collect();
    if set.is_empty() || bins.is_empty() {
        return None;
    }
    let lead = tones.map(|t| (0..3).max_by(|&a, &b| t[a].total_cmp(&t[b])).unwrap_or(0)).filter(|i| set.contains(i)).unwrap_or(set[0]);
    // only the lead's node counts: with symmetric shapes another node would fit as well, and the dominant range should
    // carry the dominant colour; the other points turn along
    let r = harmony::auto_rotation_nodes(&[0.0], bins);
    let target = hsv_hue(r);
    let d = harmony::delta(target, p[lead][0]);
    for q in p.iter_mut() {
        q[0] = round_hue(q[0] + d);
    }
    Some(lead)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spread(p: &Points) -> [f32; 3] {
        [harmony::delta(p[1][0], p[0][0]), harmony::delta(p[2][0], p[0][0]), harmony::delta(p[2][0], p[1][0])]
    }

    #[test]
    fn snap_takes_the_nearest_arrangement_with_roles() {
        let p = [[200.0, 0.5], [30.0, 0.3], [40.0, 0.6]];
        let t = snap(p, Shape::Triad);
        // midtones on one corner, shadows and highlights the others, 120° apart
        for (a, b) in [(0, 1), (1, 2), (0, 2)] {
            assert!((harmony::delta(t[a][0], t[b][0]).abs() - 120.0).abs() < 0.2, "{t:?}");
        }
        let s = snap(p, Shape::Split);
        let opp = |h: f32| h + 180.0;
        assert!((harmony::delta(s[1][0], opp(s[0][0])).abs() - 30.0).abs() < 0.2, "{s:?}");
        assert!((harmony::delta(s[2][0], opp(s[0][0])).abs() - 30.0).abs() < 0.2, "{s:?}");
        let m = snap(p, Shape::Mono);
        assert!(m.iter().all(|q| (q[0] - m[0][0]).abs() < 1e-3));
        let c = snap(p, Shape::Complementary);
        assert!((harmony::delta(c[2][0], c[0][0]).abs() - 180.0).abs() < 0.2);
        // strengths untouched, free leaves everything
        assert!(t.iter().zip(p.iter()).all(|(a, b)| a[1] == b[1]));
        assert_eq!(snap(p, Shape::Free), p);
        // already fitting: nothing moves
        assert_eq!(snap(m, Shape::Mono), m);
    }

    #[test]
    fn snap_is_the_smallest_change() {
        // the strong points stay almost where they are, the weak midtones move
        let p = [[220.0, 0.9], [100.0, 0.05], [40.0, 0.9]];
        let c = snap(p, Shape::Complementary);
        assert!(harmony::delta(c[0][0], 220.0).abs() <= 4.0 && harmony::delta(c[2][0], 40.0).abs() <= 4.0, "{c:?}");
    }

    #[test]
    fn turning_keeps_the_shape() {
        for shape in Shape::ALL.into_iter().skip(1) {
            let mut p = snap([[200.0, 0.5], [30.0, 0.3], [40.0, 0.6]], shape);
            let before = spread(&p);
            let strengths = p.map(|q| q[1]);
            for (i, h) in [(0, 17.0), (1, 300.0), (2, 123.4)] {
                turn(&mut p, shape, i, h);
                assert!((p[i][0] - h).abs() < 1e-3);
                let after = spread(&p);
                for k in 0..3 {
                    assert!(harmony::delta(after[k], before[k]).abs() < 1e-2, "{shape:?} {before:?} {after:?}");
                }
                assert_eq!(p.map(|q| q[1]), strengths);
                assert_eq!(detect(&p), shape, "the turned shape is still recognised");
            }
        }
        let mut p = [[10.0, 0.5], [20.0, 0.5], [30.0, 0.5]];
        turn(&mut p, Shape::Free, 1, 90.0);
        assert_eq!(p, [[10.0, 0.5], [90.0, 0.5], [30.0, 0.5]]);
    }

    #[test]
    fn command_drags_the_hue_only_shift_the_strength_only() {
        let start = snap([[200.0, 0.5], [30.0, 0.3], [40.0, 0.6]], Shape::Split);
        let v = egui::vec2(0.0, -50.0); // 90°, strength 0.5 at r = 100
        let mut p = start;
        drag_point(&mut p, Shape::Split, 0, v, 100.0, egui::Modifiers::COMMAND);
        assert!((p[0][0] - 90.0).abs() < 1e-3 && p[0][1] == start[0][1], "{p:?}");
        assert_eq!(detect(&p), Shape::Split);
        let mut p = start;
        drag_point(&mut p, Shape::Split, 0, v, 100.0, egui::Modifiers::SHIFT);
        assert_eq!(p[0][0], start[0][0]);
        assert!((p[0][1] - 0.5).abs() < 1e-6);
        assert_eq!(p[1], start[1], "strength only never turns the others");
        let mut p = start;
        drag_point(&mut p, Shape::Free, 1, v, 100.0, egui::Modifiers::NONE);
        assert_eq!((p[0], p[2]), (start[0], start[2]));
        assert!((p[1][0] - 90.0).abs() < 1e-3 && (p[1][1] - 0.5).abs() < 1e-6);
    }

    /// Undo: a snap is a plain value change of the three wheels, so restoring the values before it (what ⌘Z does with
    /// the edit) restores the photo exactly; the shape then reads "Frei" again when the old values fit none.
    #[test]
    fn snap_is_one_value_step_that_undo_restores() {
        let mut s = Settings::default();
        let before = [[220.0, 0.3], [40.0, 0.2], [45.0, 0.4]];
        set_points(&mut s, before);
        let old = s.clone();
        let snapped = snap(points(&s), Shape::Triad);
        set_points(&mut s, snapped);
        assert_ne!(points(&s), before);
        assert_eq!(detect(&points(&s)), Shape::Triad);
        let s = old;
        assert_eq!(points(&s), before);
        assert_eq!(detect(&points(&s)), Shape::Free);
    }

    #[test]
    fn photos_open_free_unless_the_angles_fit_exactly() {
        // Lightroom defaults (220/40/45) are no shape
        assert_eq!(detect(&[[220.0, 0.3], [40.0, 0.2], [45.0, 0.4]]), Shape::Free);
        assert_eq!(detect(&[[220.0, 0.0], [40.0, 0.0], [45.0, 0.0]]), Shape::Free);
        assert_eq!(detect(&[[30.0, 0.3], [30.0, 0.2], [30.0, 0.4]]), Shape::Mono);
        assert_eq!(detect(&[[30.0, 0.3], [150.0, 0.2], [270.0, 0.4]]), Shape::Triad);
        assert_eq!(detect(&[[30.0, 0.3], [180.0, 0.2], [240.0, 0.4]]), Shape::Split);
        assert_eq!(detect(&[[30.4, 0.3], [0.0, 0.0], [210.0, 0.4]]), Shape::Complementary);
        assert_eq!(detect(&[[31.0, 0.3], [0.0, 0.0], [210.0, 0.4]]), Shape::Free);
    }

    #[test]
    fn automatic_turns_the_dominant_range_to_the_photo() {
        // a photo of orange (Oklab hue ~ 60°) colours, mostly highlights
        let mut bins = vec![(0f32, 0f32); 72];
        bins[12] = (1.0, 0.1);
        let mut p = snap([[200.0, 0.5], [30.0, 0.3], [40.0, 0.6]], Shape::Complementary);
        let before = spread(&p);
        assert_eq!(automatic(&mut p, &bins, Some([0.1, 0.2, 0.7])), Some(2));
        // the highlights (dominant range) carry the photo's colour, as the wheel paints it
        assert!(harmony::delta(p[2][0], hsv_hue(62.5)).abs() < 1.0, "{p:?}");
        assert!((15.0..40.0).contains(&p[2][0]), "orange: {p:?}");
        let after = spread(&p);
        for k in 0..3 {
            assert!(harmony::delta(after[k], before[k]).abs() < 0.3);
        }
        assert_eq!(automatic(&mut [[0.0, 0.0]; 3], &bins, None), None);
    }
}
