//! Who has the keyboard in the main window, asked before its pass (`App::raw_input_hook`).
//!
//! egui keeps focus, popups and modals per window, but a question between two passes is answered for the window whose
//! pass ran last. With the second window open that is often the other one: Tab, Esc and its keys would then go past a
//! text field or a dialog of the main window. The answers are therefore taken before the second window's pass begins
//! ([`keep`]) and hold until the main window's next pass ([`release`]). Without a second window nothing is ever kept.

use std::cell::Cell;

use eframe::egui;

#[derive(Clone, Copy)]
struct Kept {
    keyboard: bool,
    modal: bool,
    esc: Option<&'static str>,
}

thread_local! {
    /// UI thread only, like every pass
    static KEPT: Cell<Option<Kept>> = const { Cell::new(None) };
}

/// Another window's pass follows. A second one in a row keeps the first answers.
pub(crate) fn keep(ctx: &egui::Context) {
    if KEPT.get().is_none() {
        KEPT.set(Some(Kept { keyboard: keyboard(ctx), modal: modal(ctx), esc: crate::escape_guard::widget_owner(ctx) }));
    }
}

/// The main window's pass runs: egui answers for it again.
pub(crate) fn release() {
    KEPT.set(None);
}

/// Has a control the keyboard?
pub(crate) fn keyboard(ctx: &egui::Context) -> bool {
    KEPT.get().map_or_else(|| ctx.egui_wants_keyboard_input(), |k| k.keyboard)
}

/// Is a dialog open?
pub(crate) fn modal(ctx: &egui::Context) -> bool {
    KEPT.get().map_or_else(|| ctx.memory(|m| m.top_modal_layer().is_some()), |k| k.modal)
}

/// The text field, popup or card that takes Esc.
pub(crate) fn esc_owner(ctx: &egui::Context) -> Option<&'static str> {
    KEPT.get().map_or_else(|| crate::escape_guard::widget_owner(ctx), |k| k.esc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_field_keeps_the_keyboard_while_the_other_window_draws() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut main = |ctx: &egui::Context| {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                release();
                ui.text_edit_singleline(&mut text).request_focus();
            });
        };
        main(&ctx);
        main(&ctx);
        assert!(keyboard(&ctx) && esc_owner(&ctx).is_some());
        let other = egui::ViewportId::from_hash_of("other");
        for _ in 0..2 {
            keep(&ctx);
            let mut raw = egui::RawInput { viewport_id: other, ..Default::default() };
            raw.viewports.insert(other, Default::default());
            let _ = ctx.run_ui(raw, |_| {});
        }
        assert!(!ctx.egui_wants_keyboard_input(), "egui answers for the other window");
        assert!(keyboard(&ctx) && !modal(&ctx) && esc_owner(&ctx).is_some());
        main(&ctx);
        assert!(keyboard(&ctx));
        release();
    }
}
