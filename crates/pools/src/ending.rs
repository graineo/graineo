//! The orderly end of the program's work in the graphics driver: the one owner of "what runs in the driver now" and "the
//! program is ending".
//!
//! A process that ends while a thread of it is inside the graphics driver can stay behind there and hold the card for every
//! program until the computer is started anew (seen with Direct3D 12 on a Radeon R9 M370X, driver 15.200). So everything that
//! enters the driver for longer registers here ([`begin`]): opening the device, building the shaders of a path, a job's turn
//! for the card. [`finish`] lets nothing new begin, waits for the step that runs and says whether the driver is empty.
//! Large jobs stop between two slices ([`crate::card::between_slices`]).
//!
//! [`watch`] tells the app when the driver is entered for work that has blocked cards (opening, building) and left again;
//! it keeps a note of that on disk, so that a program ended from outside in that time is known at the next start.

use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

/// What enters the driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// opening an instance, adapter or device
    Open,
    /// building the shaders and pipelines of a path
    Setup,
    /// a job on the card
    Job,
}

#[derive(Default)]
struct State {
    closing: bool,
    /// work [`finish`] waits for
    waited: usize,
    /// work the note on disk covers
    noted: usize,
}

static STATE: Mutex<State> = Mutex::new(State { closing: false, waited: 0, noted: 0 });
static LEFT: Condvar = Condvar::new();
static WATCH: OnceLock<fn(bool)> = OnceLock::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `f(true)` when the first opening or building begins, `f(false)` when the last one is through.
pub fn watch(f: fn(bool)) {
    let _ = WATCH.set(f);
}

/// Work in the driver, until dropped.
pub struct Work {
    waited: bool,
    noted: bool,
}

/// Registers work that enters the driver; `None` once the program is ending (then it must not begin).
pub fn begin(kind: Kind) -> Option<Work> {
    // Direct3D 12 compiles in the program itself; only the driver's part of it is waited for, by the backend, which also
    // refuses what is left of the path (`wgpu_hal::dx12::finish_pipelines`)
    let own_compiler = kind == Kind::Setup && crate::gpu_device::on_direct3d();
    let work = Work { waited: !own_compiler, noted: kind != Kind::Job };
    let mut s = state();
    if s.closing {
        // nothing to undo
        std::mem::forget(work);
        return None;
    }
    s.waited += usize::from(work.waited);
    s.noted += usize::from(work.noted);
    if work.noted && s.noted == 1 {
        if let Some(f) = WATCH.get() {
            f(true);
        }
    }
    Some(work)
}

impl Drop for Work {
    fn drop(&mut self) {
        let mut s = state();
        s.waited -= usize::from(self.waited);
        s.noted -= usize::from(self.noted);
        if self.noted && s.noted == 0 {
            if let Some(f) = WATCH.get() {
                f(false);
            }
        }
        drop(s);
        LEFT.notify_all();
    }
}

/// Is the program ending?
pub fn closing() -> bool {
    state().closing
}

/// Longest wait of [`finish`]: a step on the card takes well below a second, a pipeline in the driver a few.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// Before the process ends, on every way it ends by itself: nothing new enters the driver, what is in it is waited for.
/// `false`: something is still in there after `patience`. May be called more than once.
pub fn finish(patience: Duration) -> bool {
    let start = Instant::now();
    let mut s = state();
    s.closing = true;
    while s.waited > 0 {
        let left = patience.saturating_sub(start.elapsed());
        if left.is_zero() {
            return false;
        }
        s = LEFT.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    drop(s);
    #[cfg(windows)]
    return wgpu_hal::dx12::finish_pipelines(patience.saturating_sub(start.elapsed()));
    #[cfg(not(windows))]
    true
}
