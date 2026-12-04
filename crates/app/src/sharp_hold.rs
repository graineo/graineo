//! The zoomed view never gets blurrier while a slider moves.
//!
//! Zoomed in beyond the interactive preview (≈ 2.8 MP), the photo is drawn from an image at full resolution
//! (`Current::detail`, a crop or the whole image). It belongs to one settings state. Before, every change of the
//! settings hid it at once, so the enlarged interactive preview showed through – soft and flat – until a crop of the
//! new settings was computed, and during a slider drag that crop was dropped as outdated again and again, so the photo
//! stayed soft for the whole drag.
//!
//! Now:
//! - the last sharp image stays on screen until a sharp one of newer settings is there ([`hold`]); it is replaced only
//!   by an image at the same full resolution, never by the coarser preview;
//! - while the settings move, the crop is the visible part without margin ([`crop_region`]), so that it is ready
//!   about as fast as the interactive preview;
//! - a crop that finished computing while the settings moved on is still shown ([`keep_outdated_crop`]): it is the
//!   newest sharp state there is. The next crop follows right after it (one at a time), so during a drag the zoomed
//!   photo follows the slider at the rate of the crops, always sharp. Crops waiting at the gate for outdated settings
//!   are still skipped before computing.
//!
//! Zoom and pan compute nothing more than before ("compute once"): only a settings change asks for a crop, the whole
//! image follows once the settings rest (`detail_plan`).
//!
//! `GRAINEO_SHARP_HOLD=0` restores the old behaviour for comparisons.

/// Switch for comparisons: `GRAINEO_SHARP_HOLD=0` shows the enlarged preview after every change as before.
pub(crate) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::env::var("GRAINEO_SHARP_HOLD").map_or(true, |v| v != "0"))
}

/// Is the full-resolution image of other settings drawn over the preview? Only while a sharp image of the current
/// settings is expected (not after a failed crop, `blocked`) and only where it covers the whole visible part (never a
/// seam between old and new settings).
pub(crate) fn hold(on: bool, same_settings: bool, covers_visible: bool, blocked: bool) -> bool {
    on && !same_settings && covers_visible && !blocked
}

/// Crop to ask for: while the settings move (`editing`) the visible part only, else with the margin for small pans.
pub(crate) fn crop_region(on: bool, editing: bool, visible: [usize; 4], with_margin: [usize; 4]) -> [usize; 4] {
    if on && editing { visible } else { with_margin }
}

/// A crop at plain magnification whose settings have passed while it was computed: show it (newer than what is on
/// screen) instead of dropping it. Grain loupe crops (factor > 1) stay dropped.
pub(crate) fn keep_outdated_crop(on: bool, factor: usize) -> bool {
    on && factor == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Never blurrier": a sharp image of the old settings that covers the view stays until the new one is there.
    #[test]
    fn old_sharp_image_stays_until_replaced() {
        assert!(hold(true, false, true, false), "settings changed: the old sharp image stays");
        assert!(!hold(true, true, true, false), "same settings: drawn anyway, no hold needed");
        assert!(!hold(true, false, false, false), "does not cover the view: no seam of two states");
        assert!(!hold(true, false, true, true), "crop failed: the current preview is the best picture");
        assert!(!hold(false, false, true, false), "switched off for comparisons");
    }

    #[test]
    fn crop_is_tight_while_editing() {
        let (v, m) = ([10, 10, 100, 100], [0, 0, 150, 150]);
        assert_eq!(crop_region(true, true, v, m), v);
        assert_eq!(crop_region(true, false, v, m), m);
        assert_eq!(crop_region(false, true, v, m), m);
    }

    #[test]
    fn outdated_crops_are_kept_only_at_plain_magnification() {
        assert!(keep_outdated_crop(true, 1));
        assert!(!keep_outdated_crop(true, 2));
        assert!(!keep_outdated_crop(false, 1));
    }
}
