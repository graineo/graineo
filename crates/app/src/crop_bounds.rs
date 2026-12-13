//! Where the crop frame may go in Crop & Straighten, and who owns a press on the photo.
//!
//! Bounds ([`Bounds`]): a perspective from guide lines or a wide-angle correction leaves empty margins around the photo.
//! With the crop "Whole" (Lines/Wide-angle tools) those margins are part of the result (filled grey on output), so the
//! frame may cover the bounding box of the corrected image; otherwise it stays on the photo ([`Frame::constrain`]).
//! Whether a crop shows margins is read from the crop itself when the tool opens, so a second visit reaches the same
//! area as the first one.
//!
//! Over the edge (Issue #30 c): ⌘ (Ctrl on Windows/Linux) held while dragging a grip lets the frame go beyond the photo,
//! in every tool, bounded only by what the settings can hold ([`MAX_CROP_REL`], [`MAX_CROP_AREA`]); the area outside
//! the photo is filled grey on output like the margins of "Whole". A crop that lies over the edge keeps that area
//! without the key: a later drag may move or resize the frame within the box of the photo and the crop as it was when
//! the drag started, so it neither jumps back onto the photo nor goes further out. The state is read from the crop,
//! like "Whole". The view of the tool grows to show such a crop ([`view`]); during a drag it stays as it was at the
//! start of the drag, so the photo does not move under the pointer.
//!
//! Pointer: one rule for every tool of the panel. The grips of the frame (corners, edges) always resize the crop; the
//! area inside belongs to the tool (Crop/Perspective/Wide-angle: move, outside: rotate; Straighten: draw the horizon
//! line; Lines: draw guide lines, whose end points win over the frame's grips because they lie on top).

use develop::geometry::{Frame, MAX_CROP_AREA, MAX_CROP_REL};

/// Can the crop show area outside the photo through a correction (margins)?
pub fn margins_possible(f: &Frame) -> bool {
    f.hom.is_some() || f.wide.is_some()
}

/// Does this crop include area outside the photo of its correction (a "Whole" crop)?
pub fn shows_margins(f: &Frame) -> bool {
    margins_possible(f) && !f.inside()
}

/// Bounding box of the whole corrected image (x0, y0, x1, y1 in the frame of the crop): what "Whole" covers; without a
/// correction the photo.
pub fn whole_box(f: &Frame) -> [f32; 4] {
    let q = f.valid_outline();
    let (x0, x1) = q.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    let (y0, y1) = q.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    [x0, y0, x1, y1]
}

fn corner_box(f: &Frame) -> [f32; 4] {
    let c = f.corners_ori();
    let (x0, x1) = c.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    let (y0, y1) = c.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    [x0, y0, x1, y1]
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

/// The box a crop over the edge may cover at most: what [`Frame::from_settings`] keeps (sides up to [`MAX_CROP_REL`]
/// times the photo, centred on it).
fn free_box(f: &Frame) -> [f32; 4] {
    let (ow, oh) = f.oriented();
    let k = (MAX_CROP_REL - 1.0) / 2.0;
    [-k * ow, -k * oh, (1.0 + k) * ow, (1.0 + k) * oh]
}

/// Where a crop may go while it is changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bounds {
    /// on the photo ([`Frame::constrain`])
    Photo,
    /// within this box (x0, y0, x1, y1 in the frame of the crop)
    Box([f32; 4]),
}

/// The bounds for a change of the crop `start`: `whole` = the margins of a correction are part of the result,
/// `beyond` = ⌘ is held at a grip (over the edge). Without `beyond`, a crop that already lies outside its usual bounds
/// keeps the box of those bounds and itself (see the module text).
pub fn bounds(start: &Frame, whole: bool, beyond: bool) -> Bounds {
    let base = if whole && margins_possible(start) { Bounds::Box(whole_box(start)) } else { Bounds::Photo };
    if beyond {
        return Bounds::Box(union(whole_box(start), free_box(start)));
    }
    let fits = match base {
        Bounds::Photo => start.inside(),
        Bounds::Box(b) => {
            let c = corner_box(start);
            c[0] >= b[0] - 0.5 && c[1] >= b[1] - 0.5 && c[2] <= b[2] + 0.5 && c[3] <= b[3] + 0.5
        }
    };
    if fits { base } else { Bounds::Box(union(whole_box(start), corner_box(start))) }
}

/// Keeps a crop in bounds: within a box – shrunk with its aspect ratio if it is larger, then moved back –, otherwise
/// on the photo ([`Frame::constrain`]).
pub fn constrain(f: Frame, bounds: Bounds) -> Frame {
    let Bounds::Box([bx0, by0, bx1, by1]) = bounds else {
        return f.constrain();
    };
    let mut f = Frame { w: f.w.max(16.0), h: f.h.max(16.0), ..f };
    let [x0, y0, x1, y1] = corner_box(&f);
    let k = ((bx1 - bx0) / (x1 - x0).max(1e-3)).min((by1 - by0) / (y1 - y0).max(1e-3)).min(1.0);
    f.w *= k;
    f.h *= k;
    let [x0, y0, x1, y1] = corner_box(&f);
    f.cx += (bx0 - x0).max(0.0) - (x1 - bx1).max(0.0);
    f.cy += (by0 - y0).max(0.0) - (y1 - by1).max(0.0);
    f
}

/// [`constrain`] after resizing by a grip: within a box – or on a photo without a correction, which is its own box –,
/// with a level frame and a free aspect ratio each axis is clamped on its own (an edge pulled past the box stops there,
/// the other side keeps its size); otherwise as [`constrain`].
pub fn constrain_resize(f: Frame, bounds: Bounds, keep_aspect: bool) -> Frame {
    let [bx0, by0, bx1, by1] = match bounds {
        Bounds::Box(b) => b,
        Bounds::Photo if !f.has_perspective() => whole_box(&f),
        Bounds::Photo => return f.constrain(),
    };
    if keep_aspect || f.angle.abs() > 1e-3 {
        return constrain(f, bounds);
    }
    let clamp = |c: f32, len: f32, lo: f32, hi: f32| -> (f32, f32) {
        let (a, b) = ((c - len / 2.0).max(lo), (c + len / 2.0).min(hi));
        if b - a < 16.0 { (c.clamp(lo + 8.0, hi - 8.0), 16.0) } else { ((a + b) / 2.0, b - a) }
    };
    let (cx, w) = clamp(f.cx, f.w, bx0, bx1);
    let (cy, h) = clamp(f.cy, f.h, by0, by1);
    Frame { cx, cy, w, h, ..f }
}

/// While resizing `start` by the grip `side` (−1/0/+1 per axis) to `w` × `h`: at most [`MAX_CROP_AREA`] times the
/// photo, the larger part is what [`Frame::from_settings`] would scale down (the crop would jump). The sides that move
/// give way (both alike at a corner), so the fixed side stays.
pub fn limit_area(start: &Frame, side: [f32; 2], w: &mut f32, h: &mut f32) {
    let (ow, oh) = start.oriented();
    let k = MAX_CROP_AREA * ow * oh / (*w * *h).max(1e-3);
    if k >= 1.0 {
        return;
    }
    match (side[0] != 0.0, side[1] != 0.0) {
        (true, true) => {
            *w *= k.sqrt();
            *h *= k.sqrt();
        }
        (true, false) => *w *= k,
        _ => *h *= k,
    }
}

/// Moves the crop towards the centre `(tx, ty)` without changing its size: on the photo up to its real edge
/// ([`Frame::slide_to`]); within a box up to the box.
pub fn moved(start: Frame, tx: f32, ty: f32, bounds: Bounds) -> Frame {
    if let Bounds::Box(_) = bounds {
        return constrain(Frame { cx: tx, cy: ty, ..start }, bounds);
    }
    let next = start.slide_to(tx, ty);
    if next.inside() { next } else { next.constrain() }
}

/// The view of Crop & Straighten for the crop `crop`: `base` (the whole photo, or with "show margins" the whole
/// corrected image), grown to hold a crop that goes beyond it, with a small border so its grips stay free of the edge.
/// During a drag pass the crop as it was at the start of the drag: the view must not change under the pointer.
pub fn view(base: Frame, crop: &Frame) -> Frame {
    let b = [base.cx - base.w / 2.0, base.cy - base.h / 2.0, base.cx + base.w / 2.0, base.cy + base.h / 2.0];
    let c = corner_box(crop);
    if c[0] >= b[0] - 0.5 && c[1] >= b[1] - 0.5 && c[2] <= b[2] + 0.5 && c[3] <= b[3] + 0.5 {
        return base;
    }
    let [x0, y0, x1, y1] = union(b, c);
    let pad = 0.04 * (x1 - x0).max(y1 - y0);
    Frame { cx: (x0 + x1) / 2.0, cy: (y0 + y1) / 2.0, w: x1 - x0 + 2.0 * pad, h: y1 - y0 + 2.0 * pad, ..base }
}

impl crate::App {
    /// The view of Crop & Straighten for photo settings `s` ([`view`]): the main view and the frame's overlay draw
    /// with the same one.
    pub(crate) fn crop_view_frame(&self, s: &develop::Settings, full: [usize; 2], camera: u8) -> Frame {
        let base = self.guides_ui.view_frame(Frame::full_settings(s, full[0], full[1], camera));
        let crop = self.crop_drag.map_or_else(|| Frame::from_settings(s, full[0], full[1], camera), |d| d.start());
        view(base, &crop)
    }
}

/// Screen corners of the crop frame in the last drawn frame (tests drive the frame's grips with real pointer events).
#[cfg(test)]
pub static SCREEN_CORNERS: std::sync::Mutex<Option<[egui::Pos2; 4]>> = std::sync::Mutex::new(None);

#[cfg(test)]
mod tests {
    use super::*;
    use develop::guides::{Guides, Line, Role};

    /// Settings with a strong guided perspective (converging verticals) on a 6000 × 4000 photo.
    fn guided() -> develop::Settings {
        let mut s = develop::Settings::default();
        s.perspective_guides = Guides {
            lines: vec![
                Line { p0: [0.2, 0.9], p1: [0.3, 0.1], role: Role::Vertical },
                Line { p0: [0.8, 0.9], p1: [0.7, 0.1], role: Role::Vertical },
            ],
            ..Guides::default()
        };
        s
    }

    #[test]
    fn whole_crop_keeps_its_area_when_resized_or_moved() {
        let mut s = guided();
        develop::geometry::fit_crop(&mut s, 6000, 4000, 0, true);
        let f = Frame::from_settings(&s, 6000, 4000, 0);
        assert!(shows_margins(&f), "the Whole crop shows margins");
        // the frame grows by an edge: bounded by the corrected image, not by the photo
        let shrunk = Frame { w: f.w * 0.8, ..f };
        let back = constrain(Frame { w: f.w, ..shrunk }, bounds(&shrunk, true, false));
        assert!((back.w - f.w).abs() < 1.0 && (back.h - f.h).abs() < 1.0, "Whole: the full area stays reachable ({} × {} vs {} × {})", back.w, back.h, f.w, f.h);
        let old = Frame { w: f.w, ..shrunk }.constrain();
        assert!(old.w < f.w * 0.9, "on the photo only (old bound) the frame shrinks into the photo");
        // too large: shrunk to the box, aspect ratio kept
        let big = constrain(Frame { w: f.w * 2.0, h: f.h * 2.0, ..f }, bounds(&f, true, false));
        assert!((big.w / big.h - f.w / f.h).abs() < 1e-3 && big.w <= f.w + 0.5);
        // an edge pulled far past the margin stops there; the height stays (free aspect ratio)
        let pulled = constrain_resize(Frame { w: f.w * 1.5, cx: f.cx + f.w * 0.25, ..f }, bounds(&f, true, false), false);
        assert!((pulled.w - f.w).abs() < 1.0 && (pulled.h - f.h).abs() < 1e-3, "edge stops at the margin ({} × {})", pulled.w, pulled.h);
        // moving a smaller frame stays within the box and keeps its size
        let m = moved(shrunk, shrunk.cx + 10_000.0, shrunk.cy, bounds(&shrunk, true, false));
        let [_, _, bx1, _] = whole_box(&f);
        assert!((m.w - shrunk.w).abs() < 1e-3 && (m.cx + m.w / 2.0 - bx1).abs() < 1.0, "moved to the right edge of the corrected image");
    }

    #[test]
    fn largest_rectangle_stays_on_the_photo() {
        let mut s = guided();
        develop::geometry::fit_crop(&mut s, 6000, 4000, 0, false);
        let f = Frame::from_settings(&s, 6000, 4000, 0);
        assert!(!shows_margins(&f));
        let grown = constrain(Frame { w: f.w * 1.5, h: f.h * 1.5, ..f }, bounds(&f, false, false));
        assert!(grown.inside());
        // without a correction "whole" changes nothing
        let plain = Frame::from_settings(&develop::Settings::default(), 6000, 4000, 0);
        assert_eq!(constrain(Frame { w: 9000.0, ..plain }, bounds(&plain, true, false)), Frame { w: 9000.0, ..plain }.constrain());
    }

    /// Over the edge: ⌘ opens the bounds beyond the photo; a crop already over the edge keeps the box of photo and
    /// itself without ⌘; the area stays within what the settings hold; the view grows to show such a crop.
    #[test]
    fn over_the_edge_bounds_area_and_view() {
        let photo = Frame::from_settings(&develop::Settings::default(), 6000, 4000, 0);
        assert_eq!(bounds(&photo, false, false), Bounds::Photo);
        assert_eq!(bounds(&photo, true, false), Bounds::Photo, "Whole without a correction: the photo");
        let Bounds::Box(b) = bounds(&photo, false, true) else { panic!("⌘ gives a box") };
        assert!(b[0] < -6000.0 && b[2] > 12_000.0, "{b:?}");
        // an edge pulled 1000 px beyond the right edge with ⌘ stays there
        let wide = Frame { w: 7000.0, cx: 3500.0, ..photo };
        let got = constrain_resize(wide, bounds(&photo, false, true), false);
        assert_eq!((got.w, got.cx), (7000.0, 3500.0));
        // later without ⌘: the box of photo and crop; inside it free, beyond it clamped
        let Bounds::Box(kept) = bounds(&wide, false, false) else { panic!("over the edge keeps a box") };
        assert_eq!(kept, [0.0, 0.0, 7000.0, 4000.0]);
        let further = constrain_resize(Frame { w: 7400.0, cx: 3700.0, ..wide }, bounds(&wide, false, false), false);
        assert!((further.w - 7000.0).abs() < 1e-3, "no further out: {}", further.w);
        let moved_back = moved(wide, wide.cx - 500.0, wide.cy, bounds(&wide, false, false));
        assert_eq!(moved_back.cx, wide.cx, "a frame as large as its box does not move");
        // rotating keeps it within the box (shrinks), not on the photo
        let turned = constrain(Frame { angle: 5.0, ..wide }, bounds(&wide, false, false));
        assert!(!turned.inside() && turned.w < wide.w);
        // area: at most MAX_CROP_AREA times the photo; the moving sides give way
        let (mut w, mut h) = (30_000.0, 4000.0);
        limit_area(&photo, [1.0, 0.0], &mut w, &mut h);
        assert!((w * h - MAX_CROP_AREA * 6000.0 * 4000.0).abs() < 1.0 && h == 4000.0);
        let (mut w, mut h) = (20_000.0, 12_000.0);
        limit_area(&photo, [1.0, 1.0], &mut w, &mut h);
        assert!((w / h - 20.0 / 12.0).abs() < 1e-4 && (w * h - MAX_CROP_AREA * 6000.0 * 4000.0).abs() < 10.0);
        // the view: unchanged for a crop on the photo, grown (with a border) for one beyond it
        assert_eq!(view(photo, &photo), photo);
        let v = view(photo, &wide);
        assert!(v.cx - v.w / 2.0 < 0.0 && v.cx + v.w / 2.0 > 7000.0 && v.h > 4000.0, "{v:?}");
    }
}
