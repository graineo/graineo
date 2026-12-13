//! What the computing jobs are doing right now, for the interface's spinner tooltip ("Foveon-Basis ·
//! Rauschminderung (Grafikkarte) · seit 4 s"). A job registers its kind when it starts and names its stage at a few
//! points; that is one short lock of a list of at most a handful of entries – nothing in the computing itself. The
//! interface reads it with [`latest`] and translates the keys where it shows them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use sysdirs::clock::Instant;

/// What a job delivers to the photo on screen (for the interface's wait line, `wait_reason.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    /// reading and unpacking the file
    File,
    /// the exact (Sigma) base
    Base,
    /// a preview, the wide-gamut version, a region or the whole image
    Preview,
}

struct Entry {
    id: u64,
    kind: &'static str,
    phase: Phase,
    /// name of the worker thread (to tell which job holds a gate)
    thread: Option<String>,
    stage: Option<&'static str>,
    since: Instant,
}

static ACTIVE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// the job registered by this thread (so that code deep in a job can name its stage without passing the [`Step`])
    static HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn list() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A registered job; leaves the list when dropped (also when the job panics).
pub struct Step(u64);

/// A job starts: `kind` is its name, `stage` the first stage if already known – both German keys, translated where
/// they are shown.
pub fn enter(kind: &'static str, phase: Phase, stage: Option<&'static str>) -> Step {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let thread = sysdirs::thread::current().name().map(str::to_owned);
    list().push(Entry { id, kind, phase, thread, stage, since: Instant::now() });
    HERE.with(|h| h.set(id));
    Step(id)
}

impl Step {
    /// The job moves on to another stage (key); the time "seit …" counts from the start of the job.
    pub fn stage(&self, stage: &'static str) {
        if let Some(e) = list().iter_mut().find(|e| e.id == self.0) {
            e.stage = Some(stage);
        }
    }
}

/// The job running on this thread moves on to another stage (nothing happens outside a registered job).
pub fn stage_here(stage: &'static str) {
    let id = HERE.with(|h| h.get());
    if id != 0 {
        if let Some(e) = list().iter_mut().find(|e| e.id == id) {
            e.stage = Some(stage);
        }
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        HERE.with(|h| {
            if h.get() == self.0 {
                h.set(0)
            }
        });
        list().retain(|e| e.id != self.0);
    }
}

/// A running job as seen from outside.
#[derive(Clone, Debug)]
pub struct Job {
    pub kind: &'static str,
    pub phase: Phase,
    pub thread: Option<String>,
    pub since: Instant,
}

/// The running jobs, oldest first.
pub fn jobs() -> Vec<Job> {
    list().iter().map(|e| Job { kind: e.kind, phase: e.phase, thread: e.thread.clone(), since: e.since }).collect()
}

/// The job started last, as the interface shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    /// what is being done: the stage if known, otherwise the kind of job (key)
    pub what: &'static str,
    /// whole seconds since the job started
    pub secs: u64,
    /// how many other jobs run besides it
    pub others: usize,
}

/// The job started last, `None` while nothing computes.
pub fn latest() -> Option<Running> {
    let v = list();
    let e = v.last()?;
    Some(Running { what: e.stage.unwrap_or(e.kind), secs: e.since.elapsed().as_secs(), others: v.len() - 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_and_cleanup() {
        let a = enter("Test-Art", Phase::Preview, None);
        let find = |kind: &str| list().iter().find(|e| e.kind == kind).map(|e| e.stage);
        assert_eq!(find("Test-Art"), Some(None));
        stage_here("Eins");
        assert_eq!(find("Test-Art"), Some(Some("Eins")));
        a.stage("Zwei");
        assert_eq!(find("Test-Art"), Some(Some("Zwei")));
        assert!(latest().is_some());
        drop(a);
        assert_eq!(find("Test-Art"), None);
        stage_here("Nichts"); // outside of a job: no effect, no panic
    }
}
