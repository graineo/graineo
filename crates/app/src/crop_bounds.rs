//! Where the crop frame may go in Crop & Straighten, and who owns a press on the photo.
//!
//! Bounds: a perspective from guide lines or a wide-angle correction leaves empty margins around the photo. With the
//! crop "Whole" (Lines/Wide-angle tools) those margins are part of the result (filled grey on output), so the frame may
//! cover the bounding box of the corrected image; otherwise it stays on the photo ([`Frame::constrain`]). Whether a
//! crop shows margins is read from the crop itself when the tool opens, so a second visit reaches the same area as the
//! first one.
//!
//! Pointer: one rule for every tool of the panel. The grips of the frame (corners, edges) always resize the crop; the
//! area inside belongs to the tool (Crop/Perspective/Wide-angle: move, outside: rotate; Straighten: draw the horizon
//! line; Lines: draw guide lines, whose end points win over the frame's grips because they lie on top).

use develop::geometry::Frame;

/// Can the crop show area outside the photo at all (a correction that leaves margins)?
pub fn margins_possible(f: &Frame) -> bool {
    f.hom.is_some() || f.wide.is_some()
}

/// Does this crop include area outside the photo (a "Whole" crop)?
pub fn shows_margins(f: &Frame) -> bool {
    margins_possible(f) && !f.inside()
}

/// Bounding box of the whole corrected image (x0, y0, x1, y1 in the frame of the crop): what "Whole" covers.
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

/// Keeps a crop in bounds: with `whole` (and a correction with margins) within [`whole_box`] – shrunk with its aspect
/// ratio if it is larger, then moved back –, otherwise on the photo ([`Frame::constrain`]).
pub fn constrain(f: Frame, whole: bool) -> Frame {
    if !(whole && margins_possible(&f)) {
        return f.constrain();
    }
    let [bx0, by0, bx1, by1] = whole_box(&f);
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

/// [`constrain`] after resizing by a grip: with `whole`, a level frame and a free aspect ratio each axis is clamped to
/// [`whole_box`] on its own (an edge pulled past the margin stops there, the other side keeps its size); otherwise as
/// [`constrain`].
pub fn constrain_resize(f: Frame, whole: bool, keep_aspect: bool) -> Frame {
    if !(whole && margins_possible(&f)) || keep_aspect || f.angle.abs() > 1e-3 {
        return constrain(f, whole);
    }
    let [bx0, by0, bx1, by1] = whole_box(&f);
    let clamp = |c: f32, len: f32, lo: f32, hi: f32| -> (f32, f32) {
        let (a, b) = ((c - len / 2.0).max(lo), (c + len / 2.0).min(hi));
        if b - a < 16.0 { (c.clamp(lo + 8.0, hi - 8.0), 16.0) } else { ((a + b) / 2.0, b - a) }
    };
    let (cx, w) = clamp(f.cx, f.w, bx0, bx1);
    let (cy, h) = clamp(f.cy, f.h, by0, by1);
    Frame { cx, cy, w, h, ..f }
}

/// Moves the crop towards the centre `(tx, ty)` without changing its size: on the photo up to its real edge
/// ([`Frame::slide_to`]); with `whole` within [`whole_box`].
pub fn moved(start: Frame, tx: f32, ty: f32, whole: bool) -> Frame {
    if whole && margins_possible(&start) {
        return constrain(Frame { cx: tx, cy: ty, ..start }, true);
    }
    let next = start.slide_to(tx, ty);
    if next.inside() { next } else { next.constrain() }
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
        let back = constrain(Frame { w: f.w, ..shrunk }, true);
        assert!((back.w - f.w).abs() < 1.0 && (back.h - f.h).abs() < 1.0, "Whole: the full area stays reachable ({} × {} vs {} × {})", back.w, back.h, f.w, f.h);
        let old = Frame { w: f.w, ..shrunk }.constrain();
        assert!(old.w < f.w * 0.9, "on the photo only (old bound) the frame shrinks into the photo");
        // too large: shrunk to the box, aspect ratio kept
        let big = constrain(Frame { w: f.w * 2.0, h: f.h * 2.0, ..f }, true);
        assert!((big.w / big.h - f.w / f.h).abs() < 1e-3 && big.w <= f.w + 0.5);
        // an edge pulled far past the margin stops there; the height stays (free aspect ratio)
        let pulled = constrain_resize(Frame { w: f.w * 1.5, cx: f.cx + f.w * 0.25, ..f }, true, false);
        assert!((pulled.w - f.w).abs() < 1.0 && (pulled.h - f.h).abs() < 1e-3, "edge stops at the margin ({} × {})", pulled.w, pulled.h);
        // moving a smaller frame stays within the box and keeps its size
        let m = moved(shrunk, shrunk.cx + 10_000.0, shrunk.cy, true);
        let [_, _, bx1, _] = whole_box(&f);
        assert!((m.w - shrunk.w).abs() < 1e-3 && (m.cx + m.w / 2.0 - bx1).abs() < 1.0, "moved to the right edge of the corrected image");
    }

    #[test]
    fn largest_rectangle_stays_on_the_photo() {
        let mut s = guided();
        develop::geometry::fit_crop(&mut s, 6000, 4000, 0, false);
        let f = Frame::from_settings(&s, 6000, 4000, 0);
        assert!(!shows_margins(&f));
        let grown = constrain(Frame { w: f.w * 1.5, h: f.h * 1.5, ..f }, false);
        assert!(grown.inside());
        // without a correction "whole" changes nothing
        let plain = Frame::from_settings(&develop::Settings::default(), 6000, 4000, 0);
        assert_eq!(constrain(Frame { w: 9000.0, ..plain }, true), Frame { w: 9000.0, ..plain }.constrain());
    }
}
