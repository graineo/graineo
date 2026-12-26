//! The library's active filters made visible outside the filter block (1.8.1): the filters travel with the source
//! into every module, so wherever they hide photos the view says so and offers the way out.
//!
//! - [`empty_state`]: the centre of a view whose source has photos that the filters hide entirely (Develop,
//!   Darkroom, loupe): "64 Fotos ausgeblendet · Filter: Kamera = SIGMA DP3 Merrill" and "Filter aufheben".
//! - [`strip_filter`]: behind the count of a filmstrip header ("· 0 von 64"): "Filter: Kamera" with the full
//!   description as tooltip and × to clear all filters.
//!
//! The parts come from one place, `LibraryView::filter_parts` (the same filters as the chips of the filter block);
//! settings of the view that are no filter (photos/videos, RAW+JPEG stacks) are not parts. Clearing always goes
//! through `LibraryView::reset_all_filters`, like the reset of the filter block.

use eframe::egui;

use crate::lr;

/// One active filter: its short name ("Kamera", "★ ≥ 3", "Markiert") and the chosen values when it has any.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub value: Option<String>,
}

impl Part {
    pub fn new(name: impl Into<String>, value: Option<String>) -> Self {
        Self { name: name.into(), value }
    }

    /// "Kamera = SIGMA DP3 Merrill", or the name alone.
    fn with_value(&self) -> String {
        match &self.value {
            Some(v) => format!("{} = {v}", self.name),
            None => self.name.clone(),
        }
    }
}

/// How many names the short form lists before "+N".
const MAX_NAMES: usize = 3;

/// The names of the parts, each once, at most [`MAX_NAMES`] and then "+N": "Kamera, ★ ≥ 3".
pub fn names(parts: &[Part]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for p in parts {
        if !seen.contains(&p.name.as_str()) {
            seen.push(&p.name);
        }
    }
    let mut t = seen.iter().take(MAX_NAMES).copied().collect::<Vec<_>>().join(", ");
    if seen.len() > MAX_NAMES {
        t.push_str(&format!(" +{}", seen.len() - MAX_NAMES));
    }
    t
}

/// The description for a line with room: one filter with its values ("Kamera = SIGMA DP3 Merrill"), several by
/// their names ([`names`]).
pub fn short(parts: &[Part]) -> String {
    match parts {
        [one] => one.with_value(),
        _ => names(parts),
    }
}

/// The full description, one filter per line (tooltips).
pub fn full(parts: &[Part]) -> String {
    parts.iter().map(Part::with_value).collect::<Vec<_>>().join("\n")
}

/// "64 Fotos ausgeblendet · Filter: Kamera = SIGMA DP3 Merrill" (without a count when `hidden` is 0).
pub fn hidden_line(hidden: usize, parts: &[Part]) -> String {
    let filter = crate::trf!("Filter: {a}", a = short(parts));
    match hidden {
        0 => filter,
        1 => crate::trf!("1 Foto ausgeblendet · {a}", a = filter),
        n => crate::trf!("{n} Fotos ausgeblendet · {a}", n = crate::library_ui::thousands(n), a = filter),
    }
}

/// Text of the button (and the strip's ×) that clears all filters.
pub const CLEAR: &str = "Filter aufheben";

/// The centre of a view whose photos the filters hide entirely: [`hidden_line`] and the secondary button
/// "Filter aufheben" below it, centred in `rect` (call after the view allocated `rect`, so the button lies on top).
/// Returns whether the button was clicked.
pub fn empty_state(ui: &mut egui::Ui, rect: egui::Rect, hidden: usize, parts: &[Part]) -> bool {
    let line = hidden_line(hidden, parts);
    // the same block as the grid's empty state with a filter (heading, line, button)
    let block_h = 18.0 + 6.0 + 16.0 + 18.0 + 24.0;
    let top = rect.center().y - block_h / 2.0;
    let inner = egui::Rect::from_min_max(egui::pos2(rect.left() + 16.0, top), egui::pos2(rect.right() - 16.0, top + block_h));
    let mut clicked = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
        ui.label(egui::RichText::new(crate::tr("Keine Treffer")).font(lr::semibold(14.0)).color(lr::TEXT()));
        ui.add_space(6.0);
        let r = ui.add(egui::Label::new(egui::RichText::new(&line).size(lr::UI_SIZE).color(lr::TEXT_DIM())).truncate());
        lr::hover_tip(ui, &r, &full(parts));
        ui.add_space(18.0);
        clicked = lr::secondary_button(ui, None, CLEAR).clicked();
    });
    clicked
}

/// The count of a filmstrip header, with the place of the active photo in the shown sequence in front of it when
/// there is one: "928", "232 / 928" (`position` counts from 0; thin spaces group the thousands).
pub fn position_text(position: Option<usize>, n: usize) -> String {
    let t = crate::library_ui::thousands;
    match position.filter(|p| *p < n) {
        Some(p) => format!("{} / {}", t(p + 1), t(n)),
        None => t(n),
    }
}

/// Source and count of a filmstrip header: "Ordner · 64 Fotos", while something filters "Ordner · 0 von 64" and
/// [`strip_filter`] behind it (`total`: photos of the source before the filters). `position`: index of the active
/// photo in the shown sequence ("Ordner · 232 / 928 Fotos", issue #58); the text then keeps the width of its widest
/// place, so nothing behind it moves while stepping through the photos. Returns whether × was clicked.
pub fn strip_count(ui: &mut egui::Ui, title: &str, n: usize, position: Option<usize>, total: usize, parts: &[Part], height: f32) -> bool {
    let fill = |key: &str, b: String, c: String| crate::menu::i18n::fill_names(crate::tr(key), &[("a", title), ("b", &b), ("c", &c)]);
    let text = |position: Option<usize>| {
        if !parts.is_empty() {
            fill("{a} · {b} von {c}", position_text(position, n), crate::library_ui::thousands(total.max(n)))
        } else if n == 1 {
            fill("{a} · 1 Foto", String::new(), String::new())
        } else {
            fill("{a} · {b} Fotos", position_text(position, n), String::new())
        }
    };
    let position = position.filter(|p| *p < n && n > 1);
    let shown = ui.add(egui::Label::new(egui::RichText::new(text(position)).small()).truncate()).rect.width();
    if position.is_some() {
        // as wide as the last place of the sequence (the most digits): the rest is kept free behind the text
        let font = egui::TextStyle::Small.resolve(ui.style());
        let widest = ui.painter().layout_no_wrap(text(Some(n - 1)), font, lr::TEXT()).size().x.ceil();
        let free = (widest - shown).min(ui.available_width());
        if free > 0.5 {
            ui.add_space(free);
        }
    }
    !parts.is_empty() && strip_filter(ui, parts, height)
}

/// Behind the count of a filmstrip header: "· Filter: Kamera, ★ ≥ 3" (strong, full description as tooltip) and a
/// small × that clears all filters. Returns whether × was clicked.
pub fn strip_filter(ui: &mut egui::Ui, parts: &[Part], height: f32) -> bool {
    let text = crate::trf!("· Filter: {a}", a = names(parts));
    let r = ui.add(egui::Label::new(egui::RichText::new(text).small().color(lr::TEXT_STRONG())).truncate().sense(egui::Sense::hover()));
    lr::hover_tip(ui, &r, &full(parts));
    let x = lr::ghost_icon_button(ui, lr::Icon::X, height.min(18.0), 11.0, false, true);
    lr::hover_tip(ui, &x, crate::tr("Alle Filter aufheben"));
    x.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_stands_in_front_of_the_count() {
        assert_eq!(position_text(None, 928), "928");
        assert_eq!(position_text(Some(231), 928), "232 / 928");
        assert_eq!(position_text(Some(0), 1200), "1 / 1\u{202f}200");
        assert_eq!(position_text(Some(1199), 1200), "1\u{202f}200 / 1\u{202f}200");
        // an index outside the sequence (list just changed) shows the count alone
        assert_eq!(position_text(Some(5), 5), "5");
    }

    fn camera() -> Part {
        Part::new("Kamera", Some("SIGMA DP3 Merrill".into()))
    }

    #[test]
    fn one_filter_shows_its_values() {
        assert_eq!(short(&[camera()]), "Kamera = SIGMA DP3 Merrill");
        assert_eq!(names(&[camera()]), "Kamera");
        assert_eq!(hidden_line(64, &[camera()]), "64 Fotos ausgeblendet · Filter: Kamera = SIGMA DP3 Merrill");
        assert_eq!(hidden_line(1, &[camera()]), "1 Foto ausgeblendet · Filter: Kamera = SIGMA DP3 Merrill");
        assert_eq!(hidden_line(0, &[camera()]), "Filter: Kamera = SIGMA DP3 Merrill");
    }

    #[test]
    fn several_filters_by_name_shortened() {
        let parts = [camera(), Part::new("★ ≥ 3", None), Part::new("Etikett", Some("Rot".into())), Part::new("Etikett", Some("Blau".into()))];
        assert_eq!(short(&parts), "Kamera, ★ ≥ 3, Etikett");
        assert_eq!(full(&parts), "Kamera = SIGMA DP3 Merrill\n★ ≥ 3\nEtikett = Rot\nEtikett = Blau");
        let more = [camera(), Part::new("★ ≥ 3", None), Part::new("Markiert", None), Part::new("Objektiv", Some("30mm".into())), Part::new("ISO", Some("100".into()))];
        assert_eq!(names(&more), "Kamera, ★ ≥ 3, Markiert +2");
    }
}
