//! Marks on the filmstrip thumbnails (main strip of Library/Develop/Darkroom and the print strip).
//!
//! - Colour label: always a thin line in the label colour below the photo (1 pt gap), as wide as the photo, on whole
//!   pixels, in a band every cell keeps for it (`filmstrip_layout::LABEL_BAND`).
//! - Info bar (switch in the strip header, shortcut `strip_info`, remembered): one row below the photo with the stars
//!   on the left and flag and quick collection on the right, line symbols of one family growing with the strip
//!   (8–12 pt). Its band is kept while the switch is on, so marking never changes the cell.
//! - Hover text of a cell: file name, stars, flag, label, quick collection.

use eframe::egui::{self, Color32, Rect};

use crate::lr;

/// Remembered state of the switch (in the open states of `sections::runtime`, `sectionOpen`).
const MEMORY_KEY: &str = "filmstrip.info";
/// Height of the label line (points, before snapping to pixels).
const LABEL_LINE: f32 = 2.0;

/// The remembered state of the switch (off when nothing is stored).
pub fn remembered() -> bool {
    crate::sections::runtime::is_open(MEMORY_KEY).unwrap_or(false)
}

/// The switch was toggled: remembered for the next start.
pub fn remember(on: bool) {
    crate::sections::runtime::set_open(MEMORY_KEY, on);
}

/// The header button of the switch; returns true when clicked.
pub fn header_button(ui: &mut egui::Ui, on: bool, h: f32) -> bool {
    let tip = lr::with_shortcut("Infos im Filmstreifen", "strip_info");
    lr::icon_button_sized(ui, lr::Icon::Info, on, &tip, egui::vec2(26.0, h), 14.0)
}

/// Label line below the photo rectangle `photo`: 1 pt gap, 2 pt line, as wide as the photo, on whole pixels, in the
/// band `filmstrip_layout::LABEL_BAND` every cell keeps for it (0 = no label: nothing).
pub fn paint_label(painter: &egui::Painter, photo: Rect, label: u8) {
    if label == 0 || photo.width() < 4.0 {
        return;
    }
    let ppp = painter.pixels_per_point();
    let snap = |v: f32| (v * ppp).round() / ppp;
    let px = |v: f32| (v * ppp).round().max(1.0) / ppp;
    let top = snap(photo.bottom()) + px(1.0);
    let r = Rect::from_min_max(egui::pos2(snap(photo.left()), top), egui::pos2(snap(photo.right()), top + px(LABEL_LINE)));
    painter.rect_filled(r, 0.0, lr::LABEL(label));
}

/// What is set on a photo for the info bar and the hover text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Marks {
    pub rating: u8,
    /// 1 pick, −1 rejected, 0 none
    pub flag: i8,
    pub label: u8,
    pub quick: bool,
}

/// Colour of the info bar's symbols: `TEXT_DIM`, a step brighter on the active, selected or hovered cell
/// (contrast_tests: both ≥ 3:1 on every cell ground).
pub fn bar_color(bright: bool) -> Color32 {
    if bright { lr::TEXT() } else { lr::TEXT_DIM() }
}

/// The info bar below a photo (`bar`: the band of the cell under the label line): stars on the left, flag and quick
/// collection on the right, all line symbols of one size (`px`, whole points) on one middle line, no ground.
/// `offer_quick`: show the empty "add" symbol (pointer over the cell). Returns the rectangle of the quick symbol
/// (clickable), if drawn.
pub fn paint_bar(painter: &egui::Painter, bar: Rect, px: f32, m: Marks, bright: bool, offer_quick: bool) -> Option<Rect> {
    let ppp = painter.pixels_per_point();
    let snap = |v: f32| (v * ppp).round() / ppp;
    let fg = bar_color(bright);
    let dim = lr::TEXT_DIM();
    let y = snap(bar.center().y);
    let step = px + (px * 0.15).round().max(1.0);
    let painter = painter.with_clip_rect(painter.clip_rect().intersect(bar));
    // right: quick collection at the edge, the flag left of it
    let mut x = bar.right();
    let mut quick = None;
    if m.quick || offer_quick {
        let c = egui::pos2(snap(x - px / 2.0), y);
        let r = Rect::from_center_size(c, egui::vec2(px, px));
        if m.quick {
            lr::paint_icon(&painter, r, lr::Icon::Circle, fg);
            painter.circle_filled(c, px * 0.2, fg);
        } else {
            lr::paint_icon(&painter, r, lr::Icon::PlusCircle, dim);
        }
        quick = Some(r);
    }
    x -= step;
    if m.flag != 0 {
        let c = egui::pos2(snap(x - px / 2.0), y);
        lr::paint_icon(&painter, Rect::from_center_size(c, egui::vec2(px, px)), if m.flag == 1 { lr::Icon::Check } else { lr::Icon::X }, fg);
    }
    x -= step;
    // left: five stars (filled up to the rating, the rest as outlines); narrow cells only the filled ones, then "★n"
    if m.rating > 0 {
        let room = x - bar.left() - 2.0;
        let n = m.rating.min(5) as usize;
        let count = if 5.0 * step <= room { 5 } else if n as f32 * step <= room { n } else { 0 };
        if count > 0 {
            for k in 0..count {
                let c = egui::pos2(snap(bar.left() + px / 2.0 + k as f32 * step), y);
                if k < n {
                    lr::paint_star_filled(&painter, c, px * 0.5, fg);
                } else {
                    lr::paint_icon(&painter, Rect::from_center_size(c, egui::vec2(px, px)), lr::Icon::Star, lr::STAR_OFF());
                }
            }
        } else {
            let c = egui::pos2(snap(bar.left() + px / 2.0), y);
            lr::paint_star_filled(&painter, c, px * 0.5, fg);
            painter.text(egui::pos2(c.x + px * 0.7, y), egui::Align2::LEFT_CENTER, n.to_string(), egui::FontId::proportional(px), fg);
        }
    }
    quick
}

/// Untranslated name of a colour label (the key of its translation).
fn label_name(l: u8) -> &'static str {
    match l {
        1 => "Rot",
        2 => "Gelb",
        3 => "Grün",
        4 => "Blau",
        5 => "Lila",
        _ => "",
    }
}

/// Hover text of a cell: "name · ★★★ · Auswahl · Rot · Schnellsammlung" (only what is set).
pub fn tip(name: &str, m: Marks) -> String {
    let mut parts = vec![name.to_string()];
    if m.rating > 0 {
        parts.push("★".repeat(m.rating.min(5) as usize));
    }
    match m.flag {
        1 => parts.push(crate::tr("Auswahl").to_string()),
        -1 => parts.push(crate::tr("Abgelehnt").to_string()),
        _ => {}
    }
    if m.label != 0 {
        parts.push(crate::tr(label_name(m.label)).to_string());
    }
    if m.quick {
        parts.push(crate::tr("Schnellsammlung").to_string());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_names_only_what_is_set() {
        assert_eq!(tip("a.jpg", Marks::default()), "a.jpg");
        let t = tip("a.jpg", Marks { rating: 3, flag: 1, label: 1, quick: true });
        assert!(t.starts_with("a.jpg · ★★★ · "), "{t}");
        assert_eq!(t.matches(" · ").count(), 4);
    }
}
