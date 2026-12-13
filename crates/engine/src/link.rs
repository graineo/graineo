//! The one seam between the user interface and the computing core: every background job of [`crate::jobs`] goes
//! through an [`EngineLink`].
//!
//! The interface sends a [`Job`] and gets its results back through a [`Reply`] (one or several: progress, tiles,
//! rows). Whether the job then runs on a thread of this process or in another program is the link's business, not
//! the caller's:
//! - [`InProcess`] (desktop): the job runs on a kept worker thread of its lane ([`crate::threads`]), with the
//!   computing crates called directly – exactly what the app always did.
//! - Browser (planned, see the web-version plan, "variant A"): the interface runs in a worker without threads
//!   and the computing core in a separate WebAssembly module with threads; a link there turns the job into a message
//!   to that core and its answers back into [`JobResult`]s. For that the jobs must become plain data (handles of
//!   the photo state the core keeps instead of shared `Arc`s) – the next step, not done here.
//!
//! Book-keeping of the interface (list epoch, origin of a result, count of running jobs, repaint) stays in
//! [`crate::jobs::Worker`]; a link only computes and answers.

use crate::jobs::{Job, JobResult};

/// Where the results of one job go. Called from whichever thread computes; never blocks.
pub type Reply = Box<dyn Fn(JobResult) + Send + Sync>;

/// Computes jobs. Called from the interface thread; must return at once (the job runs elsewhere).
pub trait EngineLink: Send + Sync {
    /// Start `job`. Its results go to `reply`; `done` is called once afterwards, also when the job crashed (the link
    /// then sends the job's terminal result first, [`crate::jobs::terminal_result`], so that no waiting state of the
    /// interface stays set).
    fn submit(&self, job: Job, reply: Reply, done: Box<dyn FnOnce() + Send>);

    /// The engine's merge stand: changes whenever a merge starts, moves on visibly, ends or a merge cache file comes or
    /// goes (`rawdev::merged::generation`). The interface asks for the merge state only when it changed
    /// (the interface asks for the merge state only then); read each frame, so it must be one load.
    fn merge_stand(&self) -> u32;

    /// The app's process-wide switches changed ([`crate::switches`]): a core in another program takes them over before
    /// later jobs. Nothing to do where the core shares the interface's process.
    fn switches(&self, _switches: crate::switches::Switches) {}
}

static LINK: std::sync::OnceLock<std::sync::Arc<dyn EngineLink>> = std::sync::OnceLock::new();

/// Use `link` for every [`crate::jobs::Worker`] made from now on (once, at the start of a browser module: the
/// [`crate::wire::Wire`] to the engine worker). Without it jobs run [`InProcess`].
pub fn install(link: std::sync::Arc<dyn EngineLink>) {
    let _ = LINK.set(link);
}

/// The link jobs go through: the installed one, otherwise [`InProcess`].
pub fn current() -> std::sync::Arc<dyn EngineLink> {
    LINK.get().cloned().unwrap_or_else(|| std::sync::Arc::new(InProcess))
}

/// Desktop: jobs run on the kept worker threads of their lane in this process.
pub struct InProcess;

impl EngineLink for InProcess {
    fn submit(&self, job: Job, reply: Reply, done: Box<dyn FnOnce() + Send>) {
        let on_crash = crate::jobs::terminal_result(&job);
        crate::threads::spawn(crate::jobs::lane(&job), move || {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::jobs::run(job, &*reply))).is_err() {
                crate::log("background job crashed");
                if let Some(r) = on_crash {
                    reply(r);
                }
            }
            done();
        });
    }

    fn merge_stand(&self) -> u32 {
        rawdev::merged::generation()
    }
}

// On the wire (serde) each of them is the value it has when sent; the receiver gets its own copy. A browser link keeps
// them live through the shared buffer instead (see above), natively they never cross a wire.
//
