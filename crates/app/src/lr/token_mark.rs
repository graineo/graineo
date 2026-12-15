//! Placeholder marks ("tokens") of the placeholder editor and of summaries: a tinted round pill without a frame, one
//! hue per group (date, camera, name, number), so a placeholder never looks like a field or a button (concept
//! import/export, section 5). Colours per theme; text against tint ≥ 4.5:1 in `contrast_tests`.

use super::*;

/// Group of a placeholder: decides the tint of its mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenGroup {
    Date,
    Camera,
    Name,
    Number,
}

impl TokenGroup {
    pub const ALL: [TokenGroup; 4] = [TokenGroup::Date, TokenGroup::Camera, TokenGroup::Name, TokenGroup::Number];

    /// Heading of the group in the palette (German key, translated where shown).
    pub fn title(self) -> &'static str {
        match self {
            TokenGroup::Date => "Datum",
            TokenGroup::Camera => "Kamera",
            TokenGroup::Name => "Name",
            TokenGroup::Number => "Nummer",
        }
    }
}

/// (tint, text) of a mark of `group` in the current theme.
pub fn token_colors(group: TokenGroup) -> (Color32, Color32) {
    let c = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    // (fill, text) for Dark, Medium, Light
    let (d, m, l) = match group {
        TokenGroup::Date => ((0x3a3220, 0xead7a6), (0x6e5a2c, 0xf6e7c0), (0xd9b664, 0x3e2e00)),
        TokenGroup::Camera => ((0x2a3d33, 0xbfe3cc), (0x4a6e57, 0xe2f8ea), (0x8fc7a2, 0x10331d)),
        TokenGroup::Name => ((0x2d3a52, 0xc9d7f2), (0x4e6390, 0xe6eefc), (0x9db6e6, 0x10285a)),
        TokenGroup::Number => ((0x3a2d48, 0xdccbf0), (0x66508a, 0xf0e8fc), (0xbfa5e0, 0x2e1450)),
    };
    let (f, t) = match theme() {
        Theme::Dark => d,
        Theme::Medium => m,
        Theme::Light => l,
    };
    (c(f), c(t))
}

/// Font of a mark (as the text around it in a pattern field).
pub fn token_font() -> egui::FontId {
    egui::FontId::monospace(11.0)
}

/// Size of a mark with `text` (already translated).
pub fn token_size(ui: &egui::Ui, text: &str) -> egui::Vec2 {
    let g = ui.painter().layout_no_wrap(text.to_string(), token_font(), TEXT());
    egui::vec2(g.size().x + 14.0, 18.0)
}

/// A mark: `text` (German key, translated here) on the tint of `group`. `selected`: its menu is open (a thin line in
/// the text colour, also with keyboard focus). Clickable; the caller opens its menu.
pub fn token(ui: &mut egui::Ui, text: &str, group: TokenGroup, selected: bool) -> egui::Response {
    let sense = egui::Sense::click();
    let text = crate::tr(text);
    let size = token_size(ui, &text);
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let (fill, fg) = token_colors(group);
        let fill = if resp.hovered() && sense.senses_click() { fill.lerp_to_gamma(fg, 0.12) } else { fill };
        let p = ui.painter();
        let r = rect.height() / 2.0;
        p.rect_filled(rect, r, fill);
        if selected || resp.has_focus() {
            p.rect_stroke(rect, r, Stroke::new(1.0, fg), egui::StrokeKind::Inside);
        }
        let g = p.layout_no_wrap(text.to_string(), token_font(), fg);
        p.galley(rect.center() - g.size() / 2.0, g, fg);
    }
    resp
}
