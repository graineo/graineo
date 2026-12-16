//! Thread facade: the one place where graineo starts or parks threads.
//!
//! Natively these are thin `#[inline]` wrappers and aliases of `std::thread` (no run-time difference). A browser build
//! cannot use `std::thread::spawn` (no threads on `wasm32-unknown-unknown`); there a Web-Worker spawner takes this
//! place (web version, phase 2). Until then the browser build compiles against the same `std` items, so callers
//! already go through this module and nothing else has to change later.
//!
//! Engine crates must not call `std::thread::spawn`/`sleep`/`scope` or name `std::thread::Builder` directly (clippy
//! `disallowed_methods`/`disallowed_types`, see `clippy.toml` in those crates and `scripts/check-web.sh`).

#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::time::Duration;

#[cfg(not(no_threads))]
pub type Builder = std::thread::Builder;
pub type JoinHandle<T> = std::thread::JoinHandle<T>;
pub type Scope<'scope, 'env> = std::thread::Scope<'scope, 'env>;
pub type ScopedJoinHandle<'scope, T> = std::thread::ScopedJoinHandle<'scope, T>;
pub type Thread = std::thread::Thread;
pub type ThreadId = std::thread::ThreadId;
pub use std::thread::{available_parallelism, current, panicking, park, park_timeout, yield_now};

/// Can this build start threads? `false` in the browser's interface module: its work for the interface is an engine job
/// (`engine::jobs`) or a step of the interface's frame.
pub const AVAILABLE: bool = cfg!(not(no_threads));

/// `std::thread::spawn`.
///
/// Browser build: the UI never starts threads of its own (decision of the web version, phase 2): work that computes or
/// reads files is an engine job (`engine::wire`), timers are events of the UI frame. A call that still arrives here
/// stops with the caller's location instead of the unclear panic of `std` on `wasm32-unknown-unknown`.
#[inline]
#[track_caller]
pub fn spawn<F, T>(f: F) -> JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    #[cfg(no_threads)]
    {
        let _ = f;
        refused(std::panic::Location::caller())
    }
    #[cfg(not(no_threads))]
    std::thread::spawn(f)
}

/// Browser build: a thread start the UI must not make (see [`spawn`]); names the place in the source.
#[cfg(no_threads)]
#[cold]
fn refused(at: &std::panic::Location<'_>) -> ! {
    panic!("thread start in the browser build at {at}: make this an engine job (engine::wire) or a UI-frame event")
}

/// Browser build: where refused builder starts are reported (the runner logs them to the console).
#[cfg(no_threads)]
static REFUSAL: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Browser build: report refused builder starts to `hook` (once, by the runner).
#[cfg(no_threads)]
pub fn on_refusal(hook: fn(&str)) {
    let _ = REFUSAL.set(hook);
}

#[cfg(no_threads)]
fn refused_softly(at: &std::panic::Location<'_>) -> std::io::Error {
    let msg = format!("thread start in the browser build at {at}: make this an engine job (engine::wire) or a UI-frame event");
    if let Some(h) = REFUSAL.get() {
        h(&msg);
    }
    std::io::Error::new(std::io::ErrorKind::Unsupported, msg)
}

/// Run `f` away from the interface: natively on a thread of its own named `name`; in the browser's interface module
/// (no threads) at the next frame of the interface ([`run_queued`]). Only for work that ends by itself and takes
/// little time (a table, a small file): never a loop that waits or sleeps, and nothing heavy – that is an engine job.
#[track_caller]
pub fn background(name: &str, f: impl FnOnce() + Send + 'static) {
    #[cfg(no_threads)]
    {
        let _ = name;
        QUEUED.lock().unwrap_or_else(|e| e.into_inner()).push(Box::new(f));
    }
    #[cfg(not(no_threads))]
    if let Err(e) = Builder::new().name(name.to_string()).spawn(f) {
        panic!("thread {name}: {e}");
    }
}

#[cfg(no_threads)]
type Task = Box<dyn FnOnce() + Send>;

#[cfg(no_threads)]
static QUEUED: std::sync::Mutex<Vec<Task>> = std::sync::Mutex::new(Vec::new());

/// Browser's interface module: run the work queued by [`background`] (called by the runner once per frame, after
/// drawing); `true` when something ran (the interface then draws once more).
#[cfg(no_threads)]
pub fn run_queued() -> bool {
    let tasks = std::mem::take(&mut *QUEUED.lock().unwrap_or_else(|e| e.into_inner()));
    let ran = !tasks.is_empty();
    for t in tasks {
        t();
    }
    ran
}

/// A named thread (`std::thread::Builder::new().name(name).spawn(f)`). Browser build: refused like [`spawn`].
#[inline]
#[track_caller]
pub fn spawn_named<F, T>(name: impl Into<String>, f: F) -> std::io::Result<JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    #[cfg(no_threads)]
    {
        let _ = (name.into(), f);
        refused(std::panic::Location::caller())
    }
    #[cfg(not(no_threads))]
    Builder::new().name(name.into()).spawn(f)
}

/// `std::thread::sleep`. In a browser this is only allowed off the main thread (the app runs in a worker).
#[inline]
pub fn sleep(d: Duration) {
    std::thread::sleep(d)
}

/// `std::thread::scope`.
#[inline]
pub fn scope<'env, F, T>(f: F) -> T
where
    F: for<'scope> FnOnce(&'scope Scope<'scope, 'env>) -> T,
{
    std::thread::scope(f)
}

/// Browser build without threads: `std::thread::Builder` with the same refusal as [`spawn`] (a start through the builder
/// names its place too instead of passing the guard).
#[cfg(no_threads)]
#[derive(Debug)]
pub struct Builder(std::thread::Builder);

#[cfg(no_threads)]
#[allow(clippy::new_without_default)]
impl Builder {
    pub fn new() -> Self {
        Builder(std::thread::Builder::new())
    }
    pub fn name(self, name: String) -> Self {
        Builder(self.0.name(name))
    }
    pub fn stack_size(self, size: usize) -> Self {
        Builder(self.0.stack_size(size))
    }
    /// Refused with an error (std's builder reports a failed start the same way); the place goes to the refusal
    /// hook ([`on_refusal`]), so a start that is not converted yet is named in the browser's console while the
    /// interface goes on without that work.
    #[track_caller]
    pub fn spawn<F, T>(self, f: F) -> std::io::Result<JoinHandle<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let _ = (self, f);
        Err(refused_softly(std::panic::Location::caller()))
    }
    #[track_caller]
    pub fn spawn_scoped<'scope, 'env, F, T>(self, _scope: &'scope Scope<'scope, 'env>, f: F) -> std::io::Result<ScopedJoinHandle<'scope, T>>
    where
        F: FnOnce() -> T + Send + 'scope,
        T: Send + 'scope,
    {
        let _ = (self, f);
        refused(std::panic::Location::caller())
    }
}
