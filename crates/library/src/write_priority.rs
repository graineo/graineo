//! Writes of the user before background writes.
//!
//! One writer takes the library's write lock at a time. A background job (import, sync, previews, search index)
//! writes block after block; a write of the user (pasting metadata, a rating) must get in between the blocks, not
//! behind the whole job. The user's write announces itself with [`user_write`] (from the moment it is queued until
//! it is done); background loops call [`yield_to_user`] before each block ([`crate::db::Db::bulk_tx`]) and wait
//! on a condition variable (no polling) until no user write is announced any more.
//!
//! A user write that is announced for a long time (files on a slow NAS, a long queue) does not starve the
//! background: [`yield_to_user`] gives way for [`MAX_YIELD`] at most per call.

use std::cell::Cell;
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use sysdirs::clock::Instant;

/// Longest time one call to [`yield_to_user`] gives way.
pub const MAX_YIELD: Duration = Duration::from_millis(1500);
/// Time budget of one block of a background loop ([`BlockTimer`]).
pub const BLOCK_BUDGET: Duration = Duration::from_millis(60);

static WAITING: Mutex<usize> = Mutex::new(0);
static CHANGED: Condvar = Condvar::new();

thread_local! {
    static USER_THREAD: Cell<bool> = const { Cell::new(false) };
}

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

/// This thread carries out the writes of the user (the UI's writer thread): it never gives way to itself.
pub fn mark_user_writer_thread() {
    USER_THREAD.with(|u| u.set(true));
}

/// Is a user write announced?
pub fn user_waiting() -> bool {
    *WAITING.lock().unwrap_or_else(|e| e.into_inner()) > 0
}

/// Background loops: before the next block, wait (at most `max`) until no user write is announced. Returns at once
/// if none is, on the thread of the user's writes and on the main thread (which must never wait here).
pub fn yield_to_user(max: Duration) {
    if USER_THREAD.with(|u| u.get()) || crate::db::on_main_thread() {
        return;
    }
    let deadline = Instant::now() + max;
    let mut n = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    while *n > 0 {
        let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return };
        n = CHANGED.wait_timeout(n, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Ends the blocks of a background loop by time instead of by a fixed number of rows: slow rows (NAS, large
/// files) give short blocks, so a user write waits for one short block at most.
///
/// On the thread of the user's own writes there is no budget (those finish quickly and nobody gives way to them).
pub struct BlockTimer {
    start: Instant,
    budget: Duration,
    unlimited: bool,
}

impl BlockTimer {
    pub fn new() -> Self {
        Self::with_budget(BLOCK_BUDGET)
    }

    pub fn with_budget(budget: Duration) -> Self {
        Self { start: Instant::now(), budget, unlimited: USER_THREAD.with(|u| u.get()) }
    }

    /// The block has used its time (check after each row; a block always has at least one row).
    pub fn expired(&self) -> bool {
        !self.unlimited && self.start.elapsed() >= self.budget
    }

    /// Start the next block.
    pub fn restart(&mut self) {
        self.start = Instant::now();
    }
}

impl Default for BlockTimer {
    fn default() -> Self {
        Self::new()
    }
}
