//! Pinning a block at the top of a tool tray: pinned, the block is drawn as a card of its own above the tray's scroll
//! area and stays put while the rest of the tray scrolls below it. Shared by the display of Edit / Masks / Retouch
//! (histogram_pin.rs) and the masks card of the Masks tool (overlay row and list, masks_ui.rs).
//!
//! - [`Pin`]: the setting (one boolean in `settings.json`, default off), read once and then kept in memory.
//! - [`button`]: the pin cell (push pin symbol, filled while pinned) in a block's top row; a click toggles the setting.
//! - [`above_scroll`]: the pinned block as a card above the scroll area, as wide as the cards inside it (the band of
//!   the scroll bar stays free), so pinning moves nothing sideways.
//! - [`MIN_SCROLL`]: the scroll area under pinned blocks keeps at least this height; a block that would leave less is
//!   not pinned for as long as the window stays this low (the setting is kept).
//!
//! The in-tray call of a block finds out with [`take_drawn`] whether it was already drawn pinned this frame.

use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui;
use egui::{vec2, Rect, Sense};

use crate::lr;

/// The scroll area under pinned blocks keeps at least this height.
pub const MIN_SCROLL: f32 = 240.0;
/// Size of the pin cell (as the symbol cells of the histogram's head row).
pub const CELL: f32 = 26.0;

/// A pin setting: key in `settings.json`, off unless stored as `true`.
pub struct Pin {
    key: &'static str,
    /// 0 = not read yet, 1 = off, 2 = on
    state: AtomicU8,
}

impl Pin {
    pub const fn new(key: &'static str) -> Self {
        Pin { key, state: AtomicU8::new(0) }
    }

    /// Is the block pinned (setting)?
    pub fn on(&self) -> bool {
        match self.state.load(Ordering::Relaxed) {
            0 => {
                let on = from_value(&library::settings::value(self.key));
                self.state.store(if on { 2 } else { 1 }, Ordering::Relaxed);
                on
            }
            v => v == 2,
        }
    }

    /// Pin or release the block and remember it.
    pub fn set(&self, on: bool) {
        self.state.store(if on { 2 } else { 1 }, Ordering::Relaxed);
        library::settings::set(self.key, serde_json::json!(on));
    }
}

/// The setting from a value of `settings.json` (missing or not a boolean: off).
pub fn from_value(v: &serde_json::Value) -> bool {
    v.as_bool().unwrap_or(false)
}

/// The pin cell at `rect` (id `id`): push pin symbol, lightly filled while pinned. `tip`: the tooltip, translated
/// (with the shortcut, if the block has one: [`lr::with_shortcut`]); `test`: show the tooltip and the hover fill as if
/// the pointer were on it (screenshots). A click toggles `pin`; returns the response.
pub fn button(ui: &mut egui::Ui, rect: Rect, id: egui::Id, pin: &Pin, tip: &str, test: bool) -> egui::Response {
    let enabled = ui.is_enabled();
    let resp = ui.interact(rect, id, Sense::click());
    let on = pin.on();
    crate::hist_block::paint_cell(ui, rect, &resp, on, enabled, test);
    lr::paint_icon(ui.painter(), Rect::from_center_size(rect.center(), vec2(15.0, 15.0)), lr::Icon::PushPin, crate::hist_block::ink(&resp, on, enabled));
    lr::hover_tip(ui, &resp, tip);
    if test {
        egui::Tooltip::always_open(ui.ctx().clone(), resp.layer_id, resp.id, resp.rect)
            .show(|ui| ui.label(egui::RichText::new(tip).size(lr::UI_SIZE - 0.5).color(lr::TEXT())));
    }
    if resp.clicked() && enabled {
        pin.set(!on);
    }
    resp
}

/// The pinned block `add` as a card of its own above the tray's scroll area, as wide as the cards inside it.
pub fn above_scroll<R>(ui: &mut egui::Ui, side: crate::panel_zones::Side, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // the scroll bar's band lies towards the photo: right in a left panel, left in a right one
    let margin = match side {
        crate::panel_zones::Side::Left => egui::Margin { right: lr::SCROLL_BAND as i8, ..Default::default() },
        crate::panel_zones::Side::Right => egui::Margin { left: lr::SCROLL_BAND as i8, ..Default::default() },
    };
    // a card of its own above the tray's cards (sections/card.rs)
    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| crate::sections::card::card(ui, add)).inner
}

/// Note for this frame that the block `name` was drawn pinned (with what its in-tray call needs, `T`).
pub fn note_drawn<T: Clone + Default + Send + Sync + 'static>(ctx: &egui::Context, name: &'static str, value: T) {
    ctx.data_mut(|d| d.insert_temp(drawn_id(name), value));
}

/// Forget an earlier note of `name` (at the start of a frame's tray, before the pinned blocks are drawn).
pub fn clear_drawn<T: Clone + Default + Send + Sync + 'static>(ctx: &egui::Context, name: &'static str) {
    ctx.data_mut(|d| d.remove_temp::<T>(drawn_id(name)));
}

/// The note of [`note_drawn`] for `name`, taken (`None`: not drawn pinned this frame, draw it in the tray).
pub fn take_drawn<T: Clone + Default + Send + Sync + 'static>(ctx: &egui::Context, name: &'static str) -> Option<T> {
    ctx.data_mut(|d| d.remove_temp::<T>(drawn_id(name)))
}

fn drawn_id(name: &'static str) -> egui::Id {
    egui::Id::unique(("tray-pin-drawn", name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_off_unless_stored_as_true() {
        assert!(!from_value(&serde_json::Value::Null));
        assert!(!from_value(&serde_json::json!("ja")));
        assert!(!from_value(&serde_json::json!(1)));
        assert!(!from_value(&serde_json::json!(false)));
        assert!(from_value(&serde_json::json!(true)));
    }

    #[test]
    fn pinning_and_releasing_is_remembered() {
        // cargo test programs get a data folder of their own (sysdirs::test_program_dir), never the real settings
        static P: Pin = Pin::new("pinTrayPinTest");
        for on in [true, false, true] {
            P.set(on);
            assert_eq!(P.on(), on);
            // what is stored is read back by a fresh pin of the same key (the next start)
            let fresh = Pin::new("pinTrayPinTest");
            assert_eq!(fresh.on(), on);
            assert_eq!(from_value(&library::settings::value("pinTrayPinTest")), on);
        }
        P.set(false);
    }

    #[test]
    fn a_note_of_a_pinned_block_is_taken_once() {
        let ctx = egui::Context::default();
        assert_eq!(take_drawn::<bool>(&ctx, "x"), None);
        note_drawn(&ctx, "x", true);
        assert_eq!(take_drawn::<bool>(&ctx, "x"), Some(true));
        assert_eq!(take_drawn::<bool>(&ctx, "x"), None);
        note_drawn(&ctx, "x", true);
        clear_drawn::<bool>(&ctx, "x");
        assert_eq!(take_drawn::<bool>(&ctx, "x"), None);
    }
}
