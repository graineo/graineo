//! Work for a photo the user has left.
//!
//! A job that computes for one photo (the Sigma base in the app) runs its long preparation inside [`scope`] with its
//! cancel flag. The stages of that preparation ask [`abandoned`] between their steps and between the bands they
//! submit to the card: once the user has moved on, they stop and submit nothing more, so the card and the gate of the
//! base are free for the next photo. Like the intent of a gate ([`crate::intent`]) the flag belongs to the thread
//! that runs the job; code on other threads (helper threads of a stage) sees no flag and finishes its part.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

thread_local! {
    static FLAG: Cell<*const AtomicBool> = const { Cell::new(std::ptr::null()) };
}

/// Error text of a stage that stopped because its photo was left (callers compare with it to tell it from a failure).
pub const ABANDONED: &str = "abgebrochen";

/// Runs `f` with `cancel` as the flag of this thread's job; the previous flag (a nested scope) comes back afterwards,
/// also on a panic.
pub fn scope<R>(cancel: &AtomicBool, f: impl FnOnce() -> R) -> R {
    struct Restore(*const AtomicBool);
    impl Drop for Restore {
        fn drop(&mut self) {
            FLAG.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(FLAG.with(|c| c.replace(cancel)));
    f()
}

/// Has the photo of this thread's job been left? `false` outside a [`scope`].
pub fn abandoned() -> bool {
    FLAG.with(|c| {
        let p = c.get();
        // SAFETY: a non-null pointer was set by `scope` from a reference that outlives the scope, and is reset when
        // the scope ends
        !p.is_null() && unsafe { &*p }.load(Ordering::Relaxed)
    })
}

/// `Err(ABANDONED)` when [`abandoned`], for stages that return `Result<_, String>`.
pub fn check() -> Result<(), String> {
    if abandoned() {
        Err(ABANDONED.to_string())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_holds_inside_its_scope_only() {
        let cancel = AtomicBool::new(false);
        assert!(!abandoned());
        scope(&cancel, || {
            assert!(!abandoned());
            cancel.store(true, Ordering::Relaxed);
            assert!(abandoned());
            assert!(check().is_err());
            let inner = AtomicBool::new(false);
            scope(&inner, || assert!(!abandoned()));
            assert!(abandoned());
            // another thread has no flag
            std::thread::scope(|s| {
                s.spawn(|| assert!(!abandoned()));
            });
        });
        assert!(!abandoned());
    }
}
