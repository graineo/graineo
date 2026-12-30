//! Error scopes around one GPU job: out-of-memory and validation errors of the job are caught in the job instead of
//! wgpu's uncaptured handler.
//!
//! When the card runs short of memory, `create_buffer` gives back an invalid buffer without failing; every bind group,
//! copy and submit that uses it afterwards raises a validation error of its own ("Buffer with 'look …' label is
//! invalid", "BindGroup … is invalid"). Without a scope each of them reached the uncaptured handler as a separate GPU
//! error (dozens per job, a log line each), and the out-of-memory error that started it was swallowed, so the memory
//! book never learnt from it. With [`JobScope`] the job ends with one verdict: out of memory → the budget is lowered
//! once ([`crate::gpu_error`] with the out-of-memory message), a validation error → one error line; the follow-up
//! errors stay in the scope.
//!
//! [`ErrorScope`] is the plain scope of a setup or a job: every GPU path uses it instead of `push_error_scope`, because a
//! scope for validation errors alone misses a pipeline the driver's compiler refused.

/// The error scope of one setup or one job on the graphics card: validation errors of wgpu and internal ones. An
/// internal error is what the driver's shader compiler reports (Direct3D: FXC) for a shader wgpu itself accepted; a
/// validation scope alone lets it pass, and the pipeline that was not built would be used. Out-of-memory errors go on
/// to the uncaptured handler of the device. Not `Send`: opened and popped on one thread.
pub struct ErrorScope {
    // popped in reverse order of opening
    internal: wgpu::ErrorScopeGuard,
    validation: wgpu::ErrorScopeGuard,
}

impl ErrorScope {
    pub fn open(device: &wgpu::Device) -> ErrorScope {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        ErrorScope { internal, validation }
    }

    /// Closes the scope; the error it caught, the internal one first (the cause of later validation errors).
    pub fn pop(self) -> Option<wgpu::Error> {
        let internal = pollster::block_on(self.internal.pop());
        let validation = pollster::block_on(self.validation.pop());
        internal.or(validation)
    }
}

/// The scopes of one job (out of memory outside, [`ErrorScope`] inside). Not `Send`: a job pushes and pops on one thread.
pub struct JobScope {
    source: &'static str,
    errors: Option<ErrorScope>,
    oom: Option<wgpu::ErrorScopeGuard>,
}

/// What the scopes of a job caught.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Clean,
    OutOfMemory(String),
    Invalid(String),
}

impl JobScope {
    /// Opens the scopes on `device` for the job named `source` (the name in the log line).
    pub fn open(device: &wgpu::Device, source: &'static str) -> JobScope {
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        JobScope { source, errors: Some(ErrorScope::open(device)), oom: Some(oom) }
    }

    /// Closes the scopes and reports what they caught (one line, see the module); `true` when the job had no error.
    pub fn close(mut self) -> bool {
        self.verdict() == Verdict::Clean
    }

    fn verdict(&mut self) -> Verdict {
        // inner scope first (scopes are a stack)
        let invalid = self.errors.take().and_then(ErrorScope::pop);
        let oom = self.oom.take().and_then(|s| pollster::block_on(s.pop()));
        let verdict = match (oom, invalid) {
            (Some(e), _) => Verdict::OutOfMemory(e.to_string()),
            // an invalid buffer the card could not give (the out-of-memory error itself may have been raised outside
            // this thread's scope, e.g. by a pooled buffer made on another thread): treated as out of memory as well
            (None, Some(e)) if invalid_resource(&e.to_string()) => Verdict::OutOfMemory(e.to_string()),
            (None, Some(e)) => Verdict::Invalid(e.to_string()),
            (None, None) => Verdict::Clean,
        };
        match &verdict {
            Verdict::Clean => {}
            Verdict::OutOfMemory(m) => crate::gpu_error(self.source, &format!("out of memory: {}", first_line(m))),
            Verdict::Invalid(m) => crate::gpu_error(self.source, &format!("validation (follow-up errors of this job not listed): {}", first_line(m))),
        }
        verdict
    }
}

impl Drop for JobScope {
    /// A job that ended early (a failed upload, no readback) still reports what its scopes caught.
    fn drop(&mut self) {
        if self.errors.is_some() || self.oom.is_some() {
            let _ = self.verdict();
        }
    }
}

/// A validation error about a buffer or bind group that is invalid: what a failed allocation leaves behind.
fn invalid_resource(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("is invalid") && (m.contains("buffer") || m.contains("bindgroup") || m.contains("bind group"))
}

fn first_line(m: &str) -> String {
    let l = m.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    l.chars().take(240).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_buffer_counts_as_memory() {
        assert!(invalid_resource("Validation Error\n\nCaused by:\n  In Device::create_bind_group\n    Buffer with 'look staging' label is invalid"));
        assert!(invalid_resource("BindGroup with '' label is invalid"));
        assert!(!invalid_resource("Shader entry point 'main' not found"));
        assert_eq!(first_line("\n  Validation Error\nmore"), "Validation Error");
    }
}
