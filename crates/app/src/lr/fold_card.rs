//! A box of the import and export windows: the same single card as the sections of the side panels (arrow at the left,
//! small-caps title, menu ⋮ at the right, its own ground, [`crate::sections::card::gap`] to the next one, a closed one
//! is just its header). The windows run in no tray, so the box is a [`crate::sections::Section::local`] drawn as a card
//! inside the window's column; its open state is remembered under `salt` like every other box. Several can be open at
//! once. Replaces the row accordion of the first windows (there was a second way to operate a list).

use super::*;
use crate::sections::{card, Section};

/// A box titled `title` (German key) inside [`fold_cards`]. `salt`: the box's own key (its open state is kept
/// under it), `open`: the state when it was never opened or closed, `changed`: the group differs from the template
/// (change dot; double click, ⌥-click or the menu put it back). `value`: the group's current value (translated, may
/// be empty), shown dimmed at the right of the header while the box is closed. Returns whether the group was reset.
pub fn fold_card(ui: &mut egui::Ui, salt: &str, title: &str, open: bool, changed: bool, value: &str, body: impl FnOnce(&mut egui::Ui)) -> bool {
    Section::local(salt, title).card().default_open(open).changed(changed).value(value).show(ui, body).reset
}

/// The column the boxes stand in ([`crate::sections::card::column`]): over the available width, the boxes lie on the
/// window's ground ([`IMAGE_BG`]) with the gap between them. Call [`fold_card`] only inside it.
pub fn fold_cards<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card::column(ui, add)
}

/// Open or close a box (test aid, or to show a group the user has to look at).
pub fn set_fold_open(salt: &str, open: bool) {
    crate::sections::runtime::set_open(&format!("local/{salt}"), open);
}
