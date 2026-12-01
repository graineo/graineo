//! Readout box of the display at the top of the Edit tray (histogram, parade, waveform).
//!
//! Only numbers, in a small box with the ground and text of the image info box ([`lr::info_box_fill`]):
//! - pointer on the photo: the pixel's R G B (0–255 of the displayed rendition), each with a dot in its channel
//!   colour (no lines in the histogram)
//! - pointer in the display: the tone value under it (same 0–255 scale)
//!
//! The box sits in a top corner of the display and moves to the other one, with hysteresis and a short slide, when
//! the pointer or a mark comes near it – never following the pointer.

use crate::lr;
use egui::Rect;

/// What the box shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Readout {
    /// pixel under the pointer on the photo, display values 0–255
    Pixel([u8; 3]),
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
        Readout::Pixel(v) => v.iter().map(|c| if compact { format!("{c:>3}") } else { format!(" {c:>3}") }).collect(),
        Readout::Tone(t) => vec![format!("{:>3}", tone_value(t))],
    }
}

/// Tone value 0–255 of a position 0–1 in the display.
pub fn tone_value(t: f32) -> u8 {
    (t.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The corner the box should take: `right` is the current one. It leaves its corner only when something comes within
/// [`NEAR`] of its box and the other corner is free; it stays away until that thing is [`HYSTERESIS`] further.
pub fn choose_right(right: bool, left_box: Rect, right_box: Rect, avoid: &[f32]) -> bool {
    let near = |b: Rect, m: f32| avoid.iter().any(|&x| x >= b.left() - m && x <= b.right() + m);
    let (here, there) = if right { (right_box, left_box) } else { (left_box, right_box) };
    if near(here, NEAR) && !near(there, NEAR + HYSTERESIS) {
        return !right;
    }
    right
}

/// Paints the box in `display`. `marks`: the SDR part of a histogram
/// (x = value), `None` for the parade and waveform. `pointer_x`: the pointer when it is over the display.
pub fn paint(ui: &egui::Ui, id: egui::Id, display: Rect, marks: Option<Rect>, r: Readout, pointer_x: Option<f32>) {
    let painter = ui.painter().with_clip_rect(display);
    let mut avoid: Vec<f32> = pointer_x.into_iter().collect();
    // no vertical lines for the pixel values (user, 01.12.2026: they distract while moving over the photo); the
    // values only keep the box away from where they fall
    if let (Readout::Pixel(v), Some(m)) = (r, marks) {
        avoid.extend((0..3).map(|k| m.left() + m.width() * v[k] as f32 / 255.0));
    }
    // small display (S, low windows): smaller type and without the gaps
    let compact = display.height() < 110.0;
    let font = egui::FontId::monospace(if compact { 9.5 } else { 10.5 });
    let (ink, _, _) = lr::info_box_text();
    let dot = if compact { 2.0 } else { 2.5 };
    let parts: Vec<_> = text(r, compact).into_iter().map(|s| painter.layout_no_wrap(s, font.clone(), ink)).collect();
    let with_dots = matches!(r, Readout::Pixel(_));
    let gap = if compact { 4.0 } else { 6.0 };
    let dot_w = if with_dots { dot * 2.0 + 2.0 } else { 0.0 };
    let text_h = parts.iter().map(|g| g.size().y).fold(0.0, f32::max);
    let w: f32 = parts.iter().map(|g| g.size().x + dot_w).sum::<f32>() + gap * (parts.len() as f32 - 1.0);
    let pad = egui::vec2(if compact { 4.0 } else { 5.0 }, if compact { 1.5 } else { 2.5 });
    let size = egui::vec2(w, text_h) + pad * 2.0;
    let left_box = Rect::from_min_size(display.left_top() + egui::vec2(SIDE, TOP), size);
    let right_box = Rect::from_min_size(egui::pos2(display.right() - SIDE - size.x, display.top() + TOP), size);
    let key = id.with("hist-readout-right");
    let right = choose_right(ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false), left_box, right_box, &avoid);
    ui.data_mut(|d| d.insert_temp(key, right));
    let t = ui.ctx().animate_bool_with_time(key, right, 0.15);
    let at = left_box.min.lerp(right_box.min, t);
    let back = Rect::from_min_size(at, size);
    painter.rect_filled(back, lr::RADIUS_INNER, lr::info_box_fill());
    // hairline, so the box stays apart from the display ground in the light themes as well
    painter.rect_stroke(back, lr::RADIUS_INNER, egui::Stroke::new(1.0, lr::RULE()), egui::StrokeKind::Inside);
    let mut x = back.left() + pad.x;
    let colors = lr::HIST_CHANNELS();
    for (k, g) in parts.into_iter().enumerate() {
        if with_dots {
            painter.circle_filled(egui::pos2(x + dot, back.center().y), dot, colors[k]);
            x += dot_w;
        }
        let gw = g.size().x;
        painter.galley(egui::pos2(x, back.top() + pad.y), g, ink);
        x += gw + gap;
    }
}

/// Test aid (own data folder only): `GRAINEO_HIST_TEST="photo=<u>,<v>"` stands for the pointer on the photo at u,v
/// (fractions of the shown image), `"hist=<t>"` for the pointer in the display at t (0–1 of its width or height).
pub fn test_pointer() -> Option<TestPointer> {
    crate::env::var_os("GRAINEO_DATA_DIR")?;
    parse_test(&crate::env::var("GRAINEO_HIST_TEST").ok()?)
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

/// Pixel of the shown rendition at u,v (fractions), from the remembered view (`photo_copy::view_of`).
pub fn sample(width: usize, height: usize, rgb: &[u8], u: f32, v: f32) -> Option<[u8; 3]> {
    if width == 0 || height == 0 || !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    let x = ((u * width as f32) as usize).min(width - 1);
    let y = ((v * height as f32) as usize).min(height - 1);
    let i = (y * width + x) * 3;
    rgb.get(i..i + 3).map(|p| [p[0], p[1], p[2]])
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
    fn the_text_keeps_its_width() {
        for v in [0u8, 7, 99, 255] {
            assert_eq!(text(Readout::Pixel([v, v, v]), false).iter().map(|s| s.len()).sum::<usize>(), 12);
            assert_eq!(text(Readout::Tone(v as f32 / 255.0), false)[0].len(), 3);
        }
        assert_eq!(tone_value(-1.0), 0);
        assert_eq!(tone_value(0.5), 128);
    }

    #[test]
    fn test_aid_and_sampling() {
        assert_eq!(parse_test("photo=0.25,0.5"), Some(TestPointer::Photo(0.25, 0.5)));
        assert_eq!(parse_test("hist=0.4"), Some(TestPointer::Display(0.4)));
        assert_eq!(parse_test("x=1"), None);
        let rgb = [1, 2, 3, 4, 5, 6];
        assert_eq!(sample(2, 1, &rgb, 0.9, 0.0), Some([4, 5, 6]));
        assert_eq!(sample(2, 1, &rgb, 1.5, 0.0), None);
    }
}
