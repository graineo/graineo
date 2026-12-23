//! The two switches of the grid's "Raster" menu (jump bar, group headings) as the menu bar sees them: shortcut ids and a
//! mirror of their state for the check marks of View → "Sprungleiste" and "Gruppenüberschriften". The state itself
//! belongs to the library view (`jump_bar.on`, `group_dividers`, see `library_grid_menu.rs`); the library publishes it
//! once per frame, nothing here decides anything.

use std::sync::atomic::{AtomicBool, Ordering};

/// Shortcut id of the jump bar switch (`shortcuts.rs`).
pub const JUMP_BAR: &str = "grid_jump_bar";
/// Shortcut id of the group headings switch (`shortcuts.rs`).
pub const GROUP_HEADS: &str = "grid_group_heads";

static JUMP: AtomicBool = AtomicBool::new(false);
static HEADS: AtomicBool = AtomicBool::new(false);
static BAND: AtomicBool = AtomicBool::new(false);

/// What the switches show now (already false where they do not apply).
pub fn publish(jump_bar: bool, group_heads: bool, story_band: bool) {
    JUMP.store(jump_bar, Ordering::Relaxed);
    HEADS.store(group_heads, Ordering::Relaxed);
    BAND.store(story_band, Ordering::Relaxed);
}

/// Check mark of "Erzählband".
pub fn story_band() -> bool {
    BAND.load(Ordering::Relaxed)
}

/// Check mark of "Sprungleiste".
pub fn jump_bar() -> bool {
    JUMP.load(Ordering::Relaxed)
}

/// Check mark of "Gruppenüberschriften".
pub fn group_heads() -> bool {
    HEADS.load(Ordering::Relaxed)
}
