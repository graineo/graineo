//! Collapsible groups of a film list (1.7): black & white, colour negative, slide and cine films, one foldable group
//! each. The same building block heads the film list of the darkroom and the packs of the "Look" tool.
//!
//! - **Head**: caret at the far left, title in small spaced capitals with the count ("SCHWARZWEISS-FILME · 18"); in the
//!   darkroom the body is indented flush with the title ([`lr::fold_body`] with [`lr::FOLD_INDENT`]); the Look tray
//!   draws its rows and tiles at the full width of the panel, flush with the head.
//! - **State** ([`Memory`]): a group the user opened or closed keeps that state (stored in `settings.json` under the
//!   given key); a group never touched is open only while it holds the chosen film.
//! - The callers draw (and ask for tile previews of) the rows of open groups only.

use std::collections::BTreeMap;

use develop::film::{self, Category};
use eframe::egui;
use serde_json::Value;

use crate::lr;

/// Height of a group head.
pub const HEAD_H: f32 = 24.0;

/// The film groups in display order: (category, stable key, title as translation key).
pub const GROUPS: [(Category, &str, &str); 4] = [
    (Category::BlackWhite, "bw", "Schwarzweiß-Filme"),
    (Category::ColorNegative, "color_negative", "Farbnegative"),
    (Category::Slide, "slide", "Dia-Filme"),
    (Category::Cine, "cine", "Kinofilme"),
];

/// Key of the group holding film `id`.
pub fn group_of(id: &str) -> Option<&'static str> {
    let cat = film::stock(id)?.category;
    GROUPS.iter().find(|g| g.0 == cat).map(|g| g.1)
}

/// The text of a head: title and count.
pub fn head_text(title: &str, count: usize) -> String {
    format!("{} · {count}", crate::tr(title))
}

/// The head text in spaced capitals, fitted into `room`: first the letters move closer, then the title is cut
/// ("…") – the count behind the last " · " always stays readable.
fn fit_head(p: &egui::Painter, text: &str, color: egui::Color32, room: f32) -> std::sync::Arc<egui::Galley> {
    let font = egui::FontId::proportional(lr::SUBHEAD_SIZE);
    for spacing in [1.5, 1.0, 0.6] {
        let g = lr::caps_spaced(p, text, font.clone(), color, spacing);
        if g.size().x <= room {
            return g;
        }
    }
    let (title, count) = text.rsplit_once(" · ").map_or((text, ""), |(t, c)| (t, c));
    let mut keep: Vec<char> = title.chars().collect();
    while keep.len() > 1 {
        keep.pop();
        let cut: String = keep.iter().collect();
        let shown = if count.is_empty() { format!("{}…", cut.trim_end()) } else { format!("{}… · {count}", cut.trim_end()) };
        let g = lr::caps_spaced(p, &shown, font.clone(), color, 0.6);
        if g.size().x <= room {
            return g;
        }
    }
    lr::caps_spaced(p, text, font, color, 0.6)
}

/// Paint a group head into `rect` (also used by the copy that sticks to the top of a scrolling list).
pub fn paint_head(p: &egui::Painter, rect: egui::Rect, text: &str, open: bool, available: bool, hovered: bool) {
    let color = if !available {
        lr::DIMMED()
    } else if hovered {
        lr::TEXT_STRONG()
    } else if open {
        lr::TEXT()
    } else {
        lr::SUBHEAD_LABEL()
    };
    let title_x = lr::paint_fold_caret(p, rect.left(), rect.center().y, lr::FOLD_CARET_SIZE, open, color);
    let clip = p.with_clip_rect(rect.intersect(p.clip_rect()));
    let g = fit_head(&clip, text, color, rect.right() - title_x - 4.0);
    clip.galley(egui::pos2(title_x, rect.center().y - g.size().y / 2.0), g, color);
}

/// A group head across the width; returns whether it was clicked. `sticky`: the head sticks to the top of the
/// scrolling list while its rows pass below it (a click on that copy counts as well).
pub fn head(ui: &mut egui::Ui, id_salt: &str, text: &str, open: bool, available: bool, sticky: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HEAD_H), egui::Sense::click());
    paint_head(ui.painter(), rect, text, open, available, r.hovered());
    lr::hover_tip(ui, &r, if open { "Zuklappen" } else { "Aufklappen" });
    if !sticky {
        return r.clicked();
    }
    let id = ui.scope_id().with(("film-group", id_salt));
    let owned = text.to_string();
    crate::sticky::register(crate::sticky::RANK_CATEGORY, id, rect, move |p, bar, hovered| paint_head(p, bar, &owned, open, available, hovered));
    r.clicked() || crate::sticky::take_click(ui, id)
}

/// Open and closed groups as the user left them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Memory {
    set: BTreeMap<String, bool>,
}

impl Memory {
    /// Read from a stored value (anything else than an object of booleans counts as nothing set).
    pub fn from_value(v: &Value) -> Self {
        let set = v.as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect()).unwrap_or_default();
        Memory { set }
    }

    pub fn to_value(&self) -> Value {
        Value::Object(self.set.iter().map(|(k, v)| (k.clone(), Value::Bool(*v))).collect())
    }

    /// Is group `key` open? Never touched: open only while it holds the chosen film (`current`).
    pub fn is_open(&self, key: &str, current: Option<&str>) -> bool {
        self.set.get(key).copied().unwrap_or(current == Some(key))
    }

    /// The user opened or closed group `key`.
    pub fn toggle(&mut self, key: &str, current: Option<&str>) {
        let now = !self.is_open(key, current);
        self.set.insert(key.to_string(), now);
    }
}

/// [`Memory`] stored in `settings.json` under `key`, loaded on first use.
pub struct Stored {
    key: &'static str,
    memory: Option<Memory>,
}

impl Stored {
    pub const fn new(key: &'static str) -> Self {
        Stored { key, memory: None }
    }

    pub fn get(&mut self) -> &Memory {
        let key = self.key;
        self.memory.get_or_insert_with(|| if cfg!(test) { Memory::default() } else { Memory::from_value(&crate::ui_memory::value(key)) })
    }

    pub fn toggle(&mut self, group: &str, current: Option<&str>) {
        self.get();
        if let Some(m) = self.memory.as_mut() {
            m.toggle(group, current);
            if !cfg!(test) {
                crate::ui_memory::save(self.key, m.to_value());
            }
        }
    }
}

impl Default for Stored {
    fn default() -> Self {
        Stored::new("darkroomFilmGroups")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn untouched_groups_open_only_with_the_chosen_film() {
        let m = Memory::default();
        assert!(m.is_open("bw", Some("bw")));
        assert!(!m.is_open("slide", Some("bw")));
        assert!(!m.is_open("bw", None));
    }

    #[test]
    fn a_toggled_group_keeps_its_state() {
        let mut m = Memory::default();
        m.toggle("bw", Some("bw"));
        assert!(!m.is_open("bw", Some("bw")), "closed by the user although it holds the film");
        m.toggle("cine", Some("bw"));
        assert!(m.is_open("cine", Some("bw")));
        let back = Memory::from_value(&m.to_value());
        assert_eq!(back, m);
    }

    #[test]
    fn broken_values_count_as_nothing_set() {
        assert_eq!(Memory::from_value(&json!("kaputt")), Memory::default());
        let m = Memory::from_value(&json!({"bw": true, "slide": 3}));
        assert!(m.is_open("bw", None));
        assert!(!m.is_open("slide", None));
    }

    #[test]
    fn head_text_has_the_count() {
        assert!(head_text("Kinofilme", 7).ends_with(" · 7"));
    }
}
