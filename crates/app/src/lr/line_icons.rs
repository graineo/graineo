//! Small line symbols of the card windows (export, import): drawn as strokes of 1.3 pt in the current text colour, in
//! the style of the rail symbols (no glyphs: the monospace font has none of these). Each fits a square of `size`.

use super::*;

/// A symbol of a card head, a path or a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineIcon {
    /// a picture (mountain in a frame): output
    Image,
    /// two arrows apart on a diagonal: size
    Resize,
    /// a folder: target, path fields
    Folder,
    /// a tag: metadata
    Tag,
    /// three sliders: processing
    Sliders,
    /// a clock: running exports
    Clock,
    /// a triangle with "!": notices
    Warning,
    /// a network drive (box with a foot): network volumes in path fields
    Drive,
    /// a plus: "save as template"
    Plus,
    /// a cross: close
    Close,
    /// a check mark: done, safe (history rows)
    Check,
    /// an exclamation mark: a problem (history rows)
    Alert,
    /// a triangle over a bar: eject a card
    Eject,
    /// a camera (body, lens, viewfinder hump): a camera as the import source
    Camera,
}

/// Paint `icon` centred in `rect` (a square of about 13–15 pt works best) in `color`.
pub fn line_icon(p: &egui::Painter, rect: egui::Rect, icon: LineIcon, color: Color32) {
    let s = Stroke::new(1.3, color);
    let c = rect.center();
    let k = rect.width().min(rect.height()) / 14.0;
    let at = |x: f32, y: f32| egui::pos2(c.x + x * k, c.y + y * k);
    let line = |pts: &[(f32, f32)]| p.add(egui::Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), s));
    let closed = |pts: &[(f32, f32)]| p.add(egui::Shape::closed_line(pts.iter().map(|&(x, y)| at(x, y)).collect(), s));
    match icon {
        LineIcon::Image => {
            closed(&[(-6.0, -5.0), (6.0, -5.0), (6.0, 5.0), (-6.0, 5.0)]);
            line(&[(-6.0, 3.5), (-2.0, -0.5), (1.5, 3.0), (3.5, 1.0), (6.0, 3.5)]);
            p.circle_stroke(at(2.5, -2.2), 1.1 * k, s);
        }
        LineIcon::Resize => {
            line(&[(-5.5, 5.5), (5.5, -5.5)]);
            line(&[(1.0, -5.5), (5.5, -5.5), (5.5, -1.0)]);
            line(&[(-5.5, 1.0), (-5.5, 5.5), (-1.0, 5.5)]);
        }
        LineIcon::Folder => {
            closed(&[(-6.5, -4.5), (-2.0, -4.5), (-0.5, -3.0), (6.5, -3.0), (6.5, 5.0), (-6.5, 5.0)]);
            line(&[(-6.5, -1.0), (6.5, -1.0)]);
        }
        LineIcon::Tag => {
            closed(&[(-6.0, -6.0), (0.5, -6.0), (6.5, 0.0), (0.0, 6.5), (-6.0, 0.5)]);
            p.circle_stroke(at(-2.8, -2.8), 1.1 * k, s);
        }
        LineIcon::Sliders => {
            for (y, x) in [(-4.0, 2.0), (0.0, -2.5), (4.0, 1.0)] {
                line(&[(-6.0, y), (6.0, y)]);
                p.circle_filled(at(x, y), 1.6 * k, color);
            }
        }
        LineIcon::Clock => {
            p.circle_stroke(c, 6.0 * k, s);
            line(&[(0.0, -3.5), (0.0, 0.0), (2.8, 1.8)]);
        }
        LineIcon::Warning => {
            closed(&[(0.0, -6.0), (6.5, 5.5), (-6.5, 5.5)]);
            line(&[(0.0, -2.0), (0.0, 1.8)]);
            p.circle_filled(at(0.0, 3.6), 0.8 * k, color);
        }
        LineIcon::Drive => {
            closed(&[(-6.0, -5.0), (6.0, -5.0), (6.0, 1.0), (-6.0, 1.0)]);
            line(&[(0.0, 1.0), (0.0, 4.5)]);
            line(&[(-5.0, 4.5), (5.0, 4.5)]);
            p.circle_filled(at(3.5, -2.0), 0.8 * k, color);
        }
        LineIcon::Plus => {
            line(&[(-5.0, 0.0), (5.0, 0.0)]);
            line(&[(0.0, -5.0), (0.0, 5.0)]);
        }
        LineIcon::Close => {
            line(&[(-4.5, -4.5), (4.5, 4.5)]);
            line(&[(4.5, -4.5), (-4.5, 4.5)]);
        }
        LineIcon::Check => {
            line(&[(-5.0, 0.5), (-1.8, 3.8), (5.0, -3.8)]);
        }
        LineIcon::Alert => {
            line(&[(0.0, -5.5), (0.0, 1.8)]);
            p.circle_filled(at(0.0, 4.6), 1.0 * k, color);
        }
        LineIcon::Eject => {
            closed(&[(0.0, -5.5), (5.5, 1.0), (-5.5, 1.0)]);
            line(&[(-5.5, 4.5), (5.5, 4.5)]);
        }
        LineIcon::Camera => {
            closed(&[(-6.5, -3.0), (-3.0, -3.0), (-2.0, -5.0), (2.0, -5.0), (3.0, -3.0), (6.5, -3.0), (6.5, 5.0), (-6.5, 5.0)]);
            p.circle_stroke(at(0.0, 1.0), 2.4 * k, s);
        }
    }
}
