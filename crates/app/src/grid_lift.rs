//! Taking photos up and putting them down in the own sequence of a collection (⌘X / ⌘V in the grid).
//!
//! ⌘X takes the selection (else the active photo) up: the tiles are shown faded and the bottom bar says how many. ⌘V
//! puts them down in front of the active photo, in their shown order, as one move (one ⌘Z step, written by
//! `grid_reorder::reorder_commit`). Esc, another collection or sort order, and ⌘Z of an ordering step forget the
//! taken-up photos (they belong to the collection they were taken up in); nothing is written before ⌘V.
//!
//! The keys reach egui as its cut and paste events (like ⌘C); they are only taken when no text field has the keyboard,
//! so ⌘X / ⌘V in the search field cut and paste text as always. Submodule of `library_ui`.

use std::collections::HashSet;

use super::*;

impl LibraryView {
    /// ⌘X and ⌘V in the grid (the caller checks that no dialog has the keyboard).
    pub(super) fn lift_keys(&mut self, ctx: &egui::Context) {
        if !self.reorder_writable() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let (cut, paste) = ctx.input_mut(|i| {
            let mut cut = false;
            let mut paste = false;
            i.events.retain(|e| match e {
                egui::Event::Cut => {
                    cut = true;
                    false
                }
                egui::Event::Paste(_) => {
                    paste = true;
                    false
                }
                _ => true,
            });
            (cut, paste)
        });
        if cut || crate::shortcuts::pressed(ctx, "order_lift") {
            self.lift_selection();
        } else if paste || crate::shortcuts::pressed(ctx, "order_drop") {
            if let Some(active) = self.active {
                self.drop_before(active);
            }
        }
    }

    /// Take the selection (else the active photo) up.
    pub(super) fn lift_selection(&mut self) {
        if !self.reorder_writable() {
            return;
        }
        let shown = self.shown_images();
        let block = self.reorder_block(&shown);
        self.reorder.lifted = shown.into_iter().filter(|b| block.contains(b)).collect();
        self.reorder.lifted_in = self.own_order_collection();
        engine::log(&format!("reorder: lifted {}", self.reorder.lifted.len()));
    }

    /// The photos taken up in the collection shown (none while another one is shown).
    fn lifted(&self) -> &[i64] {
        if self.reorder.lifted_in == self.own_order_collection() {
            &self.reorder.lifted
        } else {
            &[]
        }
    }

    /// Can the taken-up photos be put down in front of `anchor`?
    pub(super) fn lift_can_drop(&self, anchor: i64) -> bool {
        !self.lifted().is_empty() && !self.lifted().contains(&anchor)
    }

    /// Put the taken-up photos down in front of the tile `anchor` (one move, one ⌘Z step).
    pub(super) fn drop_before(&mut self, anchor: i64) {
        if !self.reorder_writable() || !self.lift_can_drop(anchor) {
            return;
        }
        let shown = self.shown_images();
        let Some(slot) = shown.iter().position(|b| *b == anchor) else { return };
        let on: HashSet<i64> = shown.iter().copied().collect();
        let block: HashSet<i64> = self.lifted().iter().copied().filter(|b| on.contains(b)).collect();
        self.reorder.lifted.clear();
        if !block.is_empty() {
            self.reorder_commit(&shown, &block, slot, false);
        }
    }

    /// A command of the menu bar's submenu "Ordnen" (`grid_order_menu.rs`): the same as the context menu does.
    pub(crate) fn order_command(&mut self, cmd: crate::menu::Cmd) {
        use crate::menu::Cmd;
        use super::grid_reorder::Move;
        match cmd {
            Cmd::OrderFirst => self.reorder_step(Move::First),
            Cmd::OrderEarlier => self.reorder_step(Move::Earlier),
            Cmd::OrderLater => self.reorder_step(Move::Later),
            Cmd::OrderRowUp => self.reorder_step(Move::RowUp),
            Cmd::OrderRowDown => self.reorder_step(Move::RowDown),
            Cmd::OrderLast => self.reorder_step(Move::Last),
            Cmd::OrderLift => self.lift_selection(),
            Cmd::OrderDrop => {
                if let Some(active) = self.active {
                    self.drop_before(active);
                }
            }
            Cmd::OrderChapter => {
                if let Some(active) = self.active {
                    self.begin_chapter_before(active, false);
                }
            }
            Cmd::OrderAside | Cmd::OrderUnaside => {
                if let Some(active) = self.active {
                    let tiles = self.menu_tiles(active);
                    self.set_aside_tiles(&tiles, cmd == Cmd::OrderAside);
                }
            }
            _ => {}
        }
    }

    /// Tells the menu bar which entries of "Ordnen" would change something now (for the active photo).
    pub(super) fn publish_order_menu(&self) {
        let state = self.active.and_then(|a| self.reorder_menu_state(a)).unwrap_or_default();
        let mut mask = 0u16;
        let flags = state.moves.iter().copied().chain([state.lift, state.drop, state.chapter, state.aside == Some(false), state.aside == Some(true)]);
        for (i, on) in flags.enumerate() {
            mask |= (on as u16) << i;
        }
        // (photos of an open series are ordered in it whatever the sort order: then the entries are not locked)
        crate::grid_order_menu::publish(mask, mask == 0 && self.reorder_blocked_by_sort());
        crate::token_editor::pattern::set_chapters_offered(self.shows_chapters());
    }

    /// Esc: forget what was taken up. True when there was something (Esc is used up).
    pub(crate) fn cancel_lift(&mut self) -> bool {
        if self.reorder.lifted.is_empty() {
            return false;
        }
        self.reorder.lifted.clear();
        crate::escape_guard::trace("lifted");
        true
    }

    /// Tile `image` taken up (shown faded)?
    pub(super) fn is_lifted(&self, image: i64) -> bool {
        self.lifted().contains(&image)
    }

    /// The part of the count in the bottom bar: how many tiles are set aside (the count of the view stays as it is).
    pub(super) fn aside_footer(&self) -> String {
        match Some(self.aside_tiles().len()).filter(|n| *n > 0) {
            Some(n) => format!(" · {}", crate::trf!("{a} beiseite", a = thousands(n))),
            None => String::new(),
        }
    }

    /// The part of the count in the bottom bar: how many photos are taken up.
    pub(super) fn lift_footer(&self) -> String {
        let n = self.lifted().len();
        if n == 0 {
            String::new()
        } else {
            format!(" · {}", crate::trf!("{a} aufgenommen", a = thousands(n)))
        }
    }
}
