//! The submenu "Ordnen" of the menu bar (Photo menu, also the ☰ flyout of Windows/Linux): the entries of the grid's
//! context menu for the own sequence of a collection (`grid_reorder.rs`, `grid_lift.rs`).
//!
//! The library publishes once per frame which of the entries would change something for the active photo (a bit mask,
//! [`publish`]); the menu only greys the others. The commands themselves run through the same functions as the context
//! menu (`LibraryView::order_command`), nothing is decided here. The entries carry no accelerator in the system menu bar:
//! ⌘← and ⌘X must stay with text fields, the grid takes these keys itself.

use std::sync::atomic::{AtomicU16, Ordering};

use crate::menu::Cmd;

/// The entries in menu order (bit `i` of the mask belongs to `COMMANDS[i]`).
pub const COMMANDS: [Cmd; 11] = [Cmd::OrderFirst, Cmd::OrderEarlier, Cmd::OrderLater, Cmd::OrderRowUp, Cmd::OrderRowDown, Cmd::OrderLast, Cmd::OrderLift, Cmd::OrderDrop, Cmd::OrderChapter, Cmd::OrderAside, Cmd::OrderUnaside];

/// Shortcut ids of the entries (shown beside them in the flyout; `shortcuts.rs`).
pub const KEYS: [&str; 11] = ["order_first", "order_earlier", "order_later", "order_row_up", "order_row_down", "order_last", "order_lift", "order_drop", "", "", ""];

static ENABLED: AtomicU16 = AtomicU16::new(0);

/// What the entries offer now (bit mask, see [`COMMANDS`]).
pub fn publish(mask: u16) {
    ENABLED.store(mask, Ordering::Relaxed);
}

/// The published mask (to notice a change).
pub fn mask() -> u16 {
    ENABLED.load(Ordering::Relaxed)
}

/// The index of `cmd` among the entries.
pub fn index(cmd: Cmd) -> Option<usize> {
    COMMANDS.iter().position(|c| *c == cmd)
}

/// Is this entry greyed (an entry of the submenu that would change nothing)? False for every other command.
pub fn greyed(cmd: Cmd) -> bool {
    index(cmd).is_some_and(|i| mask() & (1 << i) == 0)
}

/// Shortcut text of the entry, for the flyout.
pub fn key_text(cmd: Cmd) -> String {
    index(cmd).filter(|i| !KEYS[*i].is_empty()).map(|i| crate::shortcuts::display(KEYS[i])).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mask_greys_exactly_the_missing_bits() {
        publish(0b1000_0101);
        assert!(!greyed(Cmd::OrderFirst));
        assert!(greyed(Cmd::OrderEarlier));
        assert!(!greyed(Cmd::OrderLater));
        assert!(!greyed(Cmd::OrderDrop));
        assert!(greyed(Cmd::OrderLift));
        assert!(!greyed(Cmd::Undo), "other commands are not this menu's");
        publish(0);
        assert!(COMMANDS.iter().all(|c| greyed(*c)));
        for k in KEYS.iter().filter(|k| !k.is_empty()) {
            assert!(crate::shortcuts::find(k).is_some(), "{k}");
        }
    }
}
