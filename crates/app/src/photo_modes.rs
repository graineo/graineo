//! One photo mode at a time (1.8): white balance (W, pipette), colours (C, target button of the colour band) and tone
//! equalizer (T, its target button) take the same input on the photo, so switching one on ends the others, whichever
//! way it was switched on (shortcut, button, pipette).
//!
//! The white balance mode lives in the app state (`wb_picker`), which the panels cannot reach: ending it is a request
//! the app takes at its next frame ([`take_end_wb`]).

use std::sync::atomic::{AtomicBool, Ordering};

/// The photo modes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    WhiteBalance,
    Colour,
    ToneEq,
}

/// The white balance mode should end (another mode was switched on).
static END_WB: AtomicBool = AtomicBool::new(false);

/// `mode` was just switched on: end the other photo modes.
pub fn activated(mode: Mode) {
    if mode != Mode::Colour && crate::color_adjust::end_quiet() {
        engine::log(&format!("colour photo mode off ({mode:?} on)"));
    }
    if mode != Mode::ToneEq && crate::tone_eq_ui::end_quiet() {
        engine::log(&format!("tone equalizer photo mode off ({mode:?} on)"));
    }
    // W switched on later in the same frame wins over an earlier request
    END_WB.store(mode != Mode::WhiteBalance, Ordering::Relaxed);
}

/// Should the app end the white balance mode now (once per request)?
pub fn take_end_wb() -> bool {
    END_WB.swap(false, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wb_request_is_taken_once_and_w_wins() {
        activated(Mode::Colour);
        assert!(take_end_wb());
        assert!(!take_end_wb());
        activated(Mode::ToneEq);
        activated(Mode::WhiteBalance);
        assert!(!take_end_wb());
    }
}
