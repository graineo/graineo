//! Slider favourites of the Edit panel: a right-click on the name of a slider of the register
//! ([`crate::slider_registry`]) adds it to the section "Favoriten" or removes it. The section appears once there is a
//! favourite for the photo shown (top of the panel by default; moved, folded and detached like every section, solo
//! mode included). Its sliders are the same controls as at their original place, which they keep: one value, the
//! same help card, double-click reset and ⌥ fine steps; hovering one lights up its twin.
//!
//! Order: drag a favourite by its name (an insertion line shows the place, nothing moves until release; Esc cancels) –
//! the same drag machine as the section headers (`sections::drag`, `Source::Row`, list `model::FAVORITES_LIST`).
//! Remove: right-click on the name, or the menu ⋯ of the section. A favourite the photo has no slider for (Sigma only
//! on another camera's RAW and vice versa) is hidden, never removed. The section's reset sets the favourites' values
//! back to neutral, the list stays.
//!
//! Kept by the section model (`sections::runtime::favorites`, `Command::SetFavorites` / `MoveFavorite`), stored as
//! `sliderFavorites` in `settings.json`: a list of the register's stable ids. Ids this version does not know (from a
//! newer one) are kept and hidden.

use std::cell::Cell;

use develop::Settings;
use eframe::egui;
use rawdev::RawFacts;

use crate::lr;
use crate::sections::drag::{self, Source, Target};
use crate::sections::model::{Command, FAVORITES_LIST};
use crate::sections::Section;
use crate::slider_registry::{self as registry, Entry};

/// Title of the section (translation key; its stored key is `favorites`, `section_dock::key_of`).
pub const TITLE: &str = "Favoriten";

/// The favourites' ids in their order (unknown ids included).
pub fn list() -> Vec<String> {
    crate::sections::runtime::favorites()
}

fn store(v: Vec<String>) {
    crate::sections::runtime::apply(Command::SetFavorites(v));
}

pub fn contains(id: &str) -> bool {
    list().iter().any(|o| o == id)
}

/// Add `id` at the end.
pub fn add(id: &str) {
    let mut v = list();
    if !v.iter().any(|o| o == id) {
        v.push(id.to_string());
        store(v);
    }
}

pub fn remove(id: &str) {
    let mut v = list();
    let n = v.len();
    v.retain(|o| o != id);
    if v.len() != n {
        store(v);
    }
}

// --- hooks of the slider (lr::slider_full) --------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Current {
    id: &'static str,
    /// drawn inside the section "Favoriten" (else at its original place)
    favorite: bool,
}

thread_local! {
    /// Name shown for the favourite being drawn, when it differs from the slider's own (group before it).
    static DISPLAY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// The lock of each register slider's original place when last drawn (locks of its section), see [`note_lock`].
    static LOCKS: std::cell::RefCell<std::collections::HashMap<&'static str, String>> = std::cell::RefCell::new(std::collections::HashMap::new());
    static CURRENT: Cell<Option<Current>> = const { Cell::new(None) };
    /// The register slider under the pointer: its id, the frame and whether it was the favourite.
    static HOVER: Cell<Option<(&'static str, u64, bool)>> = const { Cell::new(None) };
}

/// The name a slider shows: `label`, or in the section "Favoriten" its group and name ([`registry::Entry::group`]).
pub fn display_name(label: &str) -> std::borrow::Cow<'_, str> {
    match DISPLAY.with(|d| d.borrow().clone()) {
        Some(n) if CURRENT.with(|c| c.get()).is_some_and(|c| c.favorite) => std::borrow::Cow::Owned(n),
        _ => std::borrow::Cow::Borrowed(label),
    }
}

/// The original place of slider `id` was drawn usable (`None`) or locked, with the reason (empty: none told).
pub fn note_lock(id: &'static str, lock: Option<String>) {
    LOCKS.with(|m| {
        match lock {
            Some(why) => m.borrow_mut().insert(id, why),
            None => m.borrow_mut().remove(id),
        };
    });
}

/// The lock of the original place of `id` when last drawn. Unknown (its section never drawn open): none.
pub fn lock_at_origin(id: &str) -> Option<String> {
    LOCKS.with(|m| m.borrow().get(id).cloned())
}

/// Run `draw` (one slider of the register) with its id known to the slider's name ([`on_name`]).
pub fn with_slider<R>(id: &'static str, favorite: bool, draw: impl FnOnce() -> R) -> R {
    let before = CURRENT.with(|c| c.replace(Some(Current { id, favorite })));
    let r = draw();
    CURRENT.with(|c| c.set(before));
    r
}

/// Sense of the slider name: in the section "Favoriten" the name is also the handle to reorder.
pub fn name_sense() -> egui::Sense {
    match CURRENT.with(|c| c.get()) {
        Some(Current { favorite: true, .. }) => egui::Sense::click_and_drag(),
        _ => egui::Sense::click(),
    }
}

/// Is the twin of the slider being drawn (its favourite, or its original) under the pointer? Notes this one when
/// `hovered`. Only for the look: arrow keys stay with the row under the pointer.
pub fn twin_hovered(ctx: &egui::Context, hovered: bool) -> bool {
    let Some(cur) = CURRENT.with(|c| c.get()) else {
        return false;
    };
    let frame = ctx.cumulative_frame_nr();
    if hovered {
        HOVER.with(|h| h.set(Some((cur.id, frame, cur.favorite))));
        return false;
    }
    HOVER.with(|h| h.get()).is_some_and(|(id, at, fav)| id == cur.id && fav != cur.favorite && at + 1 >= frame) && contains(cur.id)
}

/// The slider name's right-click menu (add to or remove from the favourites) and, in the section "Favoriten", the
/// press that may start a reorder drag (the drag machine follows it, `sections::interact`).
pub fn on_name(name: &egui::Response) {
    let Some(cur) = CURRENT.with(|c| c.get()) else {
        return;
    };
    name.context_menu(|ui| {
        if contains(cur.id) {
            if lr::menu_item_icon(ui, lr::Icon::Star, crate::tr("Aus Favoriten entfernen"), true) {
                remove(cur.id);
            }
        } else if lr::menu_item_icon(ui, lr::Icon::Star, crate::tr("Zu Favoriten"), true) {
            add(cur.id);
        }
    });
    if !cur.favorite {
        return;
    }
    if name.is_pointer_button_down_on() && name.ctx.input(|i| i.pointer.primary_pressed()) {
        if let Some(p) = name.ctx.input(|i| i.pointer.press_origin()) {
            let held = drag::Held { tray: FAVORITES_LIST.to_string(), key: cur.id.to_string(), source: Source::Row, title: cur.id.to_string(), head: name.rect };
            crate::sections::interact::press(held, p, false);
        }
    }
}

// --- the section ---------------------------------------------------------------------------------

/// The favourites shown for this photo (`raw`: another camera's RAW), in their order.
fn shown(s: &Settings, doc: Option<&RawFacts>) -> Vec<&'static Entry> {
    list().iter().filter_map(|id| registry::find(id)).filter(|e| e.shown_for(s, doc)).collect()
}

/// Menu ⋯ of the section: remove single favourites or all.
fn menu(ui: &mut egui::Ui) {
    let all: Vec<&'static Entry> = list().iter().filter_map(|id| registry::find(id)).collect();
    ui.menu_button(crate::tr("Aus Favoriten entfernen"), |ui| {
        for e in &all {
            let name = format!("{} · {}", crate::tr(e.label), crate::tr(e.section));
            if ui.button(name).clicked() {
                remove(e.id);
                ui.close();
            }
        }
    });
    if ui.button(crate::tr("Alle Favoriten entfernen")).clicked() {
        store(Vec::new());
        ui.close();
    }
    ui.separator();
}

/// The section "Favoriten" of the Edit panel: nothing while the photo has no favourite. `doc`: another camera's RAW.
pub fn section(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawFacts>) {
    let entries = shown(s, doc);
    if entries.is_empty() {
        return;
    }
    let changed = entries.iter().any(|e| registry::changed(e, s, doc));
    let mut rows: Vec<(&'static str, egui::Rect)> = Vec::new();
    let reset = Section::new(TITLE).changed(changed).menu_block(menu).show(ui, |ui| {
        ui.push_id("favorites", |ui| {
            for e in &entries {
                let top = ui.cursor().top();
                // an ambiguous name (the fringe "Betrag", "Rot") with its group before it
                let shown = e.group.map(|g| format!("{} · {}", crate::tr(g), crate::tr(e.label)));
                DISPLAY.with(|d| *d.borrow_mut() = shown);
                registry::draw_favorite(ui, e, s, doc);
                DISPLAY.with(|d| *d.borrow_mut() = None);
                let r = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
                rows.push((e.id, r));
            }
        });
        if ui.is_visible() {
            sort_feedback(ui, &rows);
            crate::sections::geometry::rows_drawn(FAVORITES_LIST, rows.iter().map(|(id, r)| (id.to_string(), *r)).collect());
        }
    }).reset;
    if reset {
        for e in &entries {
            registry::reset(e, s, doc);
        }
    }
}

/// While a favourite is dragged (`sections::interact`): its row lightly marked, an insertion line in the gap it would
/// go to (only where the order would change).
fn sort_feedback(ui: &egui::Ui, rows: &[(&'static str, egui::Rect)]) {
    let Some((id, target)) = crate::sections::interact::row_drag(FAVORITES_LIST) else {
        return;
    };
    let Some(from) = rows.iter().position(|(r, _)| *r == id) else {
        return;
    };
    let p = ui.painter();
    p.rect_filled(rows[from].1, 0.0, lr::overlay(14));
    let Target::RowBefore(before) = target else {
        return;
    };
    let gap = before.as_deref().and_then(|b| rows.iter().position(|(r, _)| *r == b)).unwrap_or(rows.len());
    if gap != from && gap != from + 1 {
        let ly = if gap < rows.len() { rows[gap].1.top() } else { rows[rows.len() - 1].1.bottom() };
        let x = rows[from].1.x_range();
        p.hline(x, ly.round() - 0.5, egui::Stroke::new(2.0, lr::TEXT_STRONG()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn add_remove_in_memory() {
        add("tone.exposure");
        add("tone.exposure");
        add("presence.dehaze");
        assert_eq!(list(), v(&["tone.exposure", "presence.dehaze"]));
        remove("tone.exposure");
        assert!(!contains("tone.exposure"));
        remove("presence.dehaze");
        assert!(list().is_empty());
    }
}
