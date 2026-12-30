//! graineo addition: command buffers that Metal finished with an error.
//!
//! When the driver aborts a command buffer (out of memory, watchdog, page fault), Metal sets its status to
//! `MTLCommandBufferStatus::Error` and runs its completion handlers as usual. Upstream wgpu-hal then treats the
//! submission as done: the fence advances, buffer mappings succeed and no error reaches wgpu's error callbacks. The
//! buffers keep whatever they held before (often the previous job's data), so the application would show or store
//! a wrong result without noticing.
//!
//! Every submission now carries a [`SubmitCheck`] with all its command buffers. It is settled exactly once, before
//! the submission's fence value becomes visible (in the completion handler of the signalling command buffer, which
//! is the only place wgpu-hal 31 advances a Metal fence): command buffers that ended with an error are counted here. An
//! application compares [`command_buffer_failures`] before and after a job and discards the job's result when the
//! count moved. The count is process-wide (all devices).
//!
//! Test hook: [`set_discard_compute_submissions`] drops the command buffers of every submission that contains a
//! compute pass without running them, and counts them as failed – the silent case, without a real driver error.
//! Test hook: [`set_refused_compute_pipelines`] refuses compute pipelines by label, as a driver whose shader compiler
//! rejects a shader that wgpu accepted (seen with Direct3D's FXC).

use alloc::{string::String, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLCommandBuffer, MTLCommandBufferError, MTLCommandBufferStatus};
use wgpu_sync::CondvarMutex as Mutex;

static FAILED: AtomicU64 = AtomicU64::new(0);
static FAILED_OUT_OF_MEMORY: AtomicU64 = AtomicU64::new(0);
static LAST_MESSAGE: Mutex<String> = Mutex::new(String::new());
static DISCARD_COMPUTE: AtomicBool = AtomicBool::new(false);

/// Command buffers finished with an error so far in this process: `(all, out of memory)`.
pub fn command_buffer_failures() -> (u64, u64) {
    (FAILED.load(Ordering::Acquire), FAILED_OUT_OF_MEMORY.load(Ordering::Acquire))
}

/// Description of the last failed command buffer (empty if none failed).
pub fn last_command_buffer_failure() -> String {
    LAST_MESSAGE.lock().clone()
}

/// Test hook: while on, every submission that contains a compute pass is dropped without running and counted as
/// failed (as if the driver had aborted it). Its fence still advances, as with a real abort.
pub fn set_discard_compute_submissions(on: bool) {
    DISCARD_COMPUTE.store(on, Ordering::Relaxed);
}

static REFUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Test hook: from now on every compute pipeline whose label contains one of `labels` is refused (an internal error of
/// wgpu, as from a driver's shader compiler). An empty list switches it off.
pub fn set_refused_compute_pipelines(labels: Vec<String>) {
    *REFUSED.lock() = labels;
}

pub(super) fn refused_compute_pipeline(label: Option<&str>) -> bool {
    let refused = REFUSED.lock();
    refused.iter().any(|r| label.unwrap_or("").contains(r.as_str()))
}

pub(super) fn discard_compute_submissions() -> bool {
    DISCARD_COMPUTE.load(Ordering::Relaxed)
}

fn record(message: String, out_of_memory: bool) {
    log::error!("metal: {message}");
    *LAST_MESSAGE.lock() = message;
    if out_of_memory {
        FAILED_OUT_OF_MEMORY.fetch_add(1, Ordering::AcqRel);
    }
    FAILED.fetch_add(1, Ordering::AcqRel);
}

type RawCommandBuffer = Retained<ProtocolObject<dyn MTLCommandBuffer>>;

/// The command buffers of one submission, checked once when it completes.
#[derive(Debug)]
pub(super) struct SubmitCheck {
    /// Taken on settling, which also releases the command buffers (the signalling one holds the completion block
    /// that holds this check).
    pending: Mutex<Option<(Vec<RawCommandBuffer>, u32)>>,
}

impl SubmitCheck {
    /// `command_buffers`: the committed ones; `discarded`: those dropped by the test hook.
    pub(super) fn new(command_buffers: Vec<RawCommandBuffer>, discarded: u32) -> Self {
        Self { pending: Mutex::new(Some((command_buffers, discarded))) }
    }

    /// Count the failed command buffers of the submission (once; a second caller waits for the first). Called when
    /// the last command buffer of the submission has completed; Metal runs the command buffers of a queue in order,
    /// so the earlier ones are done too (waited for if their status lags).
    pub(super) fn settle(&self) {
        let mut pending = self.pending.lock();
        let Some((command_buffers, discarded)) = pending.take() else { return };
        for _ in 0..discarded {
            record(String::from("command buffer discarded (test hook)"), false);
        }
        for cb in &command_buffers {
            let status = cb.status();
            let status = if status == MTLCommandBufferStatus::Completed || status == MTLCommandBufferStatus::Error {
                status
            } else {
                cb.waitUntilCompleted();
                cb.status()
            };
            if status == MTLCommandBufferStatus::Error {
                let (code, text) = match cb.error() {
                    Some(e) => (e.code(), alloc::format!("{}", e.localizedDescription())),
                    None => (0, String::from("no description")),
                };
                let out_of_memory = code == MTLCommandBufferError::OutOfMemory.0 as isize;
                record(alloc::format!("command buffer failed (code {code}): {text}"), out_of_memory);
            }
        }
    }
}
