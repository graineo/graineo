//! Writes of the user before background writes.
//!
//! One writer takes the library's write lock at a time. Who waits and who is interrupted is decided by the connection
//! ([`crate::conn`]); this module only lets the background know earlier. A write of the user (pasting metadata, a
//! rating) announces itself with [`user_write`] from the moment it is queued until it is done, before it even asks for
//! the lock; every block of a job or of the background first calls [`yield_to_user`] and waits on a condition variable
//! (no polling) until no user write is announced any more.
//!
//! A user write that is announced for a long time (files on a slow NAS, a long queue) does not starve the
//! background: [`yield_to_user`] gives way for [`MAX_YIELD`] at most per call.

use crate::conn::{thread_class, waited_above, Class};
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use sysdirs::clock::Instant;

/// Longest time one call to [`yield_to_user`] gives way.
pub const MAX_YIELD: Duration = Duration::from_millis(1500);
/// Time budget of one block of a background loop ([`BlockTimer`]).
pub const BLOCK_BUDGET: Duration = Duration::from_millis(60);

static WAITING: Mutex<usize> = Mutex::new(0);
static CHANGED: Condvar = Condvar::new();

/// A user write is announced as long as this lives.
#[must_use = "the announcement ends when the guard is dropped"]
pub struct UserWrite(());

/// Announce a write of the user (hold the guard until it has been carried out).
pub fn user_write() -> UserWrite {
    *WAITING.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    UserWrite(())
}

impl Drop for UserWrite {
    fn drop(&mut self) {
        let mut n = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        *n = n.saturating_sub(1);
        drop(n);
        CHANGED.notify_all();
    }
}

/// Is a user write announced?
pub fn user_waiting() -> bool {
    *WAITING.lock().unwrap_or_else(|e| e.into_inner()) > 0
}

/// Background loops: before the next block, wait (at most `max`) until no user write is announced. Returns at once
/// if none is, on the thread of the user's writes and on the main thread (which must never wait here).
pub fn yield_to_user(max: Duration) {
    if thread_class() == Class::User || crate::db::on_main_thread() {
        return;
    }
    let deadline = Instant::now() + max;
    let mut n = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    while *n > 0 {
        let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return };
        n = CHANGED.wait_timeout(n, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Ends the blocks of a loop by time instead of by a fixed number of rows: slow rows give short blocks. A block also
/// ends early when somebody above waits for the lock, with what it has done so far.
///
/// The user's own writes have no budget (those finish quickly and nobody gives way to them).
pub struct BlockTimer {
    start: Instant,
    budget: Duration,
    class: Class,
}

impl BlockTimer {
    /// The timer of a block of `class` that was broken off `aborts` times already: each time half the budget.
    /// While memory is short the background writes in the smallest pieces.
    pub(crate) fn of(class: Class, aborts: u32) -> Self {
        let aborts = if class == Class::Background && crate::upkeep::memory_short() { aborts.max(3) } else { aborts };
        Self { start: Instant::now(), budget: BLOCK_BUDGET / (1 << aborts.min(5)), class }
    }

    /// The block has used its time, or somebody above waits (check after each row; a block always has at least one
    /// row).
    pub fn expired(&self) -> bool {
        self.over(self.budget)
    }

    /// [`Self::expired`] with a longer budget, for rows that are better written many at once (the search index: every
    /// transaction leaves a segment). Interrupted blocks get less here as well.
    pub fn expired_after(&self, budget: Duration) -> bool {
        self.over(budget.mul_f64(self.budget.as_secs_f64() / BLOCK_BUDGET.as_secs_f64()))
    }

    fn over(&self, budget: Duration) -> bool {
        self.class != Class::User && (self.start.elapsed() >= budget || waited_above(self.class).is_some())
    }
}
