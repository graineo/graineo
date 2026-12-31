//! The writes of the own sequence of a collection, one after the other in the order asked for.
//!
//! A write takes a moment (the library may be busy) and the list is sorted again after it. What is asked for meanwhile
//! waits here instead of being lost: drops, ⌘V, chapters and "Beiseite" as writes that name photos and chapters by ID
//! (so they do not depend on the list, nor on the view still showing the collection), the moves by key as "these photos
//! one place later", whose place is only known once the list shows the step before. ⌘Z waits in the same line: it takes
//! back what the user did last, which the write on its way is not yet a step of.
//!
//! One owner of the state: [`LibraryView::next_sequence_write`] is the only place that starts a step. It is called when a
//! step is asked for, when a write is through and when the list was sorted. Submodule of `library_ui`.

use std::collections::HashSet;

use library::collection_sequence::State;

use super::grid_reorder::Move;
use super::*;
use library_manage::Undo;

/// A step that waits for its turn.
pub(super) enum Waiting {
    /// a write by IDs
    Write(Box<dyn FnOnce(&mut LibraryView) + Send>),
    /// these tiles of a collection move by key or menu, asked for at `at`: needs the list as the step before left it
    Move { collection: i64, block: HashSet<i64>, mv: Move, at: u64 },
    /// ⌘Z, carried out by the app (it chooses between all kinds of steps, `undo_order.rs`)
    Undo,
}

/// The line of the steps.
#[derive(Default)]
pub(super) struct Line {
    waiting: std::collections::VecDeque<Waiting>,
    /// a write is on its way
    busy: bool,
    /// it is the turn of a ⌘Z that waited: the app carries it out ([`LibraryView::take_due_undo`])
    undo_due: bool,
}

impl Line {
    /// Is a step on its way or waiting?
    pub fn pending(&self) -> bool {
        self.busy || self.undo_due || !self.waiting.is_empty()
    }
}

impl LibraryView {
    /// Does the list show the sequence with every step asked for?
    pub(super) fn sequence_settled(&self) -> bool {
        !self.reorder.line.pending() && !self.refilter
    }

    /// One write of the sequence of the collection shown as one ⌘Z step. `work` returns the old state (`None`: nothing
    /// changed); `after` runs with it in the UI thread once the write is through, if the collection is still shown.
    pub(super) fn sequence_write<T: Send + 'static>(&mut self, label: &str, work: impl FnOnce(&Db, i64) -> Result<Option<(State, T)>, String> + Send + 'static, after: impl FnOnce(&mut LibraryView, T) + Send + 'static) {
        self.sequence_write_joining(label, None, work, after);
    }

    /// [`Self::sequence_write`] that belongs to the ⌘Z step made at `joins` while that one is still the newest of this
    /// collection (the first title of a chapter just begun): no step of its own, ⌘Z takes both back.
    pub(super) fn sequence_write_joining<T: Send + 'static>(
        &mut self,
        label: &str,
        joins: Option<u64>,
        work: impl FnOnce(&Db, i64) -> Result<Option<(State, T)>, String> + Send + 'static,
        after: impl FnOnce(&mut LibraryView, T) + Send + 'static,
    ) {
        let Some(collection) = self.own_order_collection().filter(|_| self.reorder_writable()) else { return };
        let (label, at) = (label.to_string(), crate::undo_order::tick());
        self.sequence_step(Waiting::Write(Box::new(move |b| b.start_sequence_write(collection, label, at, joins, work, after))));
    }

    /// The tiles `block` move by key or menu.
    pub(super) fn sequence_move(&mut self, block: HashSet<i64>, mv: Move) {
        let Some(collection) = self.own_order_collection().filter(|_| self.reorder_writable()) else { return };
        self.sequence_step(Waiting::Move { collection, block, mv, at: crate::undo_order::tick() });
    }

    /// ⌘Z: waits for its turn when steps of the sequence are on their way (`true`; the app asks with
    /// [`Self::take_due_undo`]).
    pub(crate) fn undo_waits(&mut self) -> bool {
        if !self.reorder.line.pending() {
            return false;
        }
        self.sequence_step(Waiting::Undo);
        true
    }

    /// Is it the turn of a ⌘Z that waited? The caller carries it out and calls [`Self::next_sequence_write`].
    pub(crate) fn take_due_undo(&mut self) -> bool {
        std::mem::take(&mut self.reorder.line.undo_due)
    }

    /// A step that orders something else than a collection (a series, `library_series_order.rs`) takes its turn in the
    /// same line: ⌘Z waits for it too. `start` starts its write (`false`: it did not) and that calls
    /// [`Self::ordering_step_done`] when it is through.
    pub(super) fn ordering_step(&mut self, start: impl FnOnce(&mut LibraryView) -> bool + Send + 'static) {
        self.sequence_step(Waiting::Write(Box::new(move |b| b.start_ordering_step(start))));
    }

    /// [`Self::ordering_step`] whose turn it is.
    pub(super) fn start_ordering_step(&mut self, start: impl FnOnce(&mut LibraryView) -> bool) {
        self.reorder.line.busy = start(self);
    }

    pub(super) fn ordering_step_done(&mut self) {
        self.reorder.line.busy = false;
        self.next_sequence_write();
    }

    fn sequence_step(&mut self, step: Waiting) {
        self.reorder.line.waiting.push_back(step);
        self.next_sequence_write();
    }

    /// Starts the steps whose turn it is, until one is on its way or has to wait for the sorted list.
    pub(crate) fn next_sequence_write(&mut self) {
        while !self.reorder.line.busy && !self.reorder.line.undo_due {
            if self.refilter && matches!(self.reorder.line.waiting.front(), Some(Waiting::Move { .. })) {
                return;
            }
            match self.reorder.line.waiting.pop_front() {
                None => return,
                Some(Waiting::Write(start)) => start(self),
                Some(Waiting::Move { collection, block, mv, at }) => self.start_sequence_move(collection, &block, mv, at),
                Some(Waiting::Undo) => self.reorder.line.undo_due = true,
            }
        }
    }

    /// Start a write now. Its ⌘Z step counts from `at`, when it was asked for: what the user did while it waited is newer.
    pub(super) fn start_sequence_write<T: Send + 'static>(
        &mut self,
        collection: i64,
        label: String,
        at: u64,
        joins: Option<u64>,
        work: impl FnOnce(&Db, i64) -> Result<Option<(State, T)>, String> + Send + 'static,
        after: impl FnOnce(&mut LibraryView, T) + Send + 'static,
    ) {
        self.reorder.line.busy = self.in_background(
            move |db| work(db, collection),
            move |b, actions, r| {
                b.reorder.line.busy = false;
                match r {
                    Ok(None) => {}
                    Ok(Some((old, extra))) => {
                        let joined = joins.is_some() && b.manage.undo_at.last().copied() == joins && matches!(b.manage.undo.last(), Some(Undo::Sequence { collection: c, .. }) if *c == collection);
                        if !joined {
                            b.manage.put_back(Undo::Sequence { label, collection, before: old }, at);
                        }
                        b.refilter = true;
                        if b.own_order_collection() == Some(collection) {
                            after(b, extra);
                        }
                    }
                    Err(e) => {
                        engine::log(&format!("collection sequence: {e}"));
                        actions.push(Action::Status(crate::tr("Reihenfolge nicht gespeichert").to_string()));
                    }
                }
                b.next_sequence_write();
            },
        );
    }

    /// ⌘Z of a step: the old sequence goes back.
    pub(super) fn undo_sequence(&mut self, label: String, collection: i64, before: State) {
        // the photos taken up were chosen in the order ⌘Z takes back
        self.reorder.lifted.clear();
        self.reorder.line.busy = self.in_background(
            move |db| library::collection_sequence::restore(db, collection, &before),
            move |b, actions, r| {
                b.reorder.line.busy = false;
                b.refilter = true;
                actions.push(Action::Status(match r {
                    Ok(()) => crate::trf!("Rückgängig: {a}", a = label),
                    Err(_) => crate::tr("Reihenfolge nicht gespeichert").to_string(),
                }));
                b.next_sequence_write();
            },
        );
    }
}
