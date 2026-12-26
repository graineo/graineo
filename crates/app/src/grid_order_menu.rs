//! The submenu "Ordnen" of the menu bar (Photo menu, also the ☰ flyout of Windows/Linux): the entries of the grid's
//! context menu for the own sequence of a collection (`grid_reorder.rs`, `grid_lift.rs`).
//!
//! The library publishes once per frame which of the entries would change something for the active photo (a bit mask,
//! [`publish`]); the menu only greys the others. The commands themselves run through the same functions as the context
//! menu (`LibraryView::order_command`), nothing is decided here. The entries carry no accelerator in the system menu bar:
//! ⌘← and ⌘X must stay with text fields, the grid takes these keys itself.
//!
//! A collection shown in another sort order than "Eigene Reihenfolge" cannot be ordered. That case is published too
//! ([`blocked`]): the flyout shows the reason as the tooltip of the greyed entries; the system menu bar has no
//! tooltips, so its entries stay enabled there and the command answers with the reason in the status line.

use std::sync::atomic::{AtomicU16, Ordering};

use crate::menu::Cmd;

/// The entries in menu order (bit `i` of the mask belongs to `COMMANDS[i]`).
pub const COMMANDS: [Cmd; 11] = [Cmd::OrderFirst, Cmd::OrderEarlier, Cmd::OrderLater, Cmd::OrderRowUp, Cmd::OrderRowDown, Cmd::OrderLast, Cmd::OrderLift, Cmd::OrderDrop, Cmd::OrderChapter, Cmd::OrderAside, Cmd::OrderUnaside];

/// Shortcut ids of the entries (shown beside them in the flyout; `shortcuts.rs`).
pub const KEYS: [&str; 11] = ["order_first", "order_earlier", "order_later", "order_row_up", "order_row_down", "order_last", "order_lift", "order_drop", "", "", ""];

static ENABLED: AtomicU16 = AtomicU16::new(0);

/// Bit of the published mask: the collection shown could be ordered, but another sort order than the own sequence
/// is chosen. Then every entry is without effect and says why ([`blocked`]).
const SORT_BLOCKED: u16 = 1 << 15;

/// What the entries offer now (bit mask, see [`COMMANDS`]); `sort_blocked`: nothing, because of the sort order.
pub fn publish(mask: u16, sort_blocked: bool) {
    ENABLED.store((mask & !SORT_BLOCKED) | if sort_blocked { SORT_BLOCKED } else { 0 }, Ordering::Relaxed);
}

/// The reason shown where ordering is locked by the sort order (tooltip, status line, the chip of a drag).
pub fn sort_reason() -> &'static str {
    crate::tr("Nur bei Sortierung „Eigene Reihenfolge“")
}

/// Why this entry does nothing now although the collection has an own sequence (`None`: not locked that way, or not
/// an entry of this menu).
pub fn blocked(cmd: Cmd) -> Option<&'static str> {
    (index(cmd).is_some() && mask() & SORT_BLOCKED != 0).then(sort_reason)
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
        publish(0b1000_0101, false);
        assert!(!greyed(Cmd::OrderFirst));
        assert!(greyed(Cmd::OrderEarlier));
        assert!(!greyed(Cmd::OrderLater));
        assert!(!greyed(Cmd::OrderDrop));
        assert!(greyed(Cmd::OrderLift));
        assert!(!greyed(Cmd::Undo), "other commands are not this menu's");
        assert!(blocked(Cmd::OrderEarlier).is_none());
        publish(0, true);
        assert!(COMMANDS.iter().all(|c| greyed(*c) && blocked(*c).is_some()), "locked by the sort order: greyed, with the reason");
        assert!(blocked(Cmd::Undo).is_none());
        publish(0, false);
        assert!(COMMANDS.iter().all(|c| greyed(*c) && blocked(*c).is_none()));
        for k in KEYS.iter().filter(|k| !k.is_empty()) {
            assert!(crate::shortcuts::find(k).is_some(), "{k}");
        }
    }
}
