//! Keep the computer awake while long work runs (import, "Verschieben nach …"): the one way for every platform. The
//! display may sleep, only the system stays awake. Bound to the process: it ends with the value or with the process,
//! also after a crash.
//!
//! - macOS: a process activity (`NSProcessInfo beginActivityWithOptions:reason:`, user initiated) – prevents idle
//!   sleep **and** App Nap (a hidden graineo would otherwise be throttled).
//! - Windows: `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` on the thread that holds the value (create
//!   and drop it on the same thread; the state ends with the thread).
//! - Linux: `systemd-inhibit --what=sleep:idle … tail --pid=<pid> -f /dev/null` (ends with graineo); without systemd
//!   nothing.
//! - Browser (WebAssembly): nothing (the value only carries the reason for the trace).
//!
//! Test aid (only with `GRAINEO_DATA_DIR`): `GRAINEO_KEEP_AWAKE_TRACE=1` writes `keep-awake on/off <reason>` to stderr.

/// Holds the system awake until dropped.
pub struct KeepAwake {
    reason: String,
    #[cfg(target_os = "macos")]
    activity: Option<objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2::runtime::NSObjectProtocol>>>,
    #[cfg(windows)]
    on: bool,
    #[cfg(all(unix, not(target_os = "macos")))]
    child: Option<std::process::Child>,
}

fn trace(on: bool, reason: &str) {
    if std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var_os("GRAINEO_KEEP_AWAKE_TRACE").is_some() {
        eprintln!("keep-awake {} {reason}", if on { "on" } else { "off" });
    }
}

impl KeepAwake {
    /// Keep awake for a generic long job.
    pub fn new() -> KeepAwake {
        Self::with_reason("graineo: long job")
    }

    /// Keep the app from being throttled while it is hidden (App Nap, macOS), but let the system sleep when idle
    /// (decision E10, 1.9.0: mass upkeep work on mains power). Other systems have no App Nap: nothing to do there.
    pub fn app_only(reason: &str) -> KeepAwake {
        trace(true, reason);
        #[cfg(target_os = "macos")]
        {
            use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
            let info = NSProcessInfo::processInfo();
            let activity = info.beginActivityWithOptions_reason(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, &NSString::from_str(reason));
            KeepAwake { reason: reason.to_string(), activity: Some(activity) }
        }
        #[cfg(windows)]
        {
            KeepAwake { reason: reason.to_string(), on: false }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            KeepAwake { reason: reason.to_string(), child: None }
        }
        #[cfg(target_family = "wasm")]
        {
            KeepAwake { reason: reason.to_string() }
        }
    }

    /// Keep awake; `reason` is what the system shows (e.g. in `pmset -g assertions`) and the trace names.
    pub fn with_reason(reason: &str) -> KeepAwake {
        trace(true, reason);
        #[cfg(target_os = "macos")]
        {
            use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
            let info = NSProcessInfo::processInfo();
            let activity = info.beginActivityWithOptions_reason(NSActivityOptions::UserInitiated, &NSString::from_str(reason));
            KeepAwake { reason: reason.to_string(), activity: Some(activity) }
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
            // SAFETY: plain call with flags
            let on = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } != 0;
            KeepAwake { reason: reason.to_string(), on }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use std::process::{Command, Stdio};
            let pid = std::process::id().to_string();
            let child = Command::new("systemd-inhibit")
                .args(["--what=sleep:idle", "--mode=block", "--who=graineo", &format!("--why={reason}"), "tail", "--pid", &pid, "-f", "/dev/null"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
            KeepAwake { reason: reason.to_string(), child }
        }
        // the browser keeps no system awake
        #[cfg(target_family = "wasm")]
        {
            KeepAwake { reason: reason.to_string() }
        }
    }

    /// Is the computer kept awake?
    pub fn active(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.activity.is_some()
        }
        #[cfg(windows)]
        {
            self.on
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            self.child.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }
}

impl Default for KeepAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        trace(false, &self.reason);
        #[cfg(target_os = "macos")]
        if let Some(a) = self.activity.take() {
            // SAFETY: the object came from `beginActivityWithOptions:reason:` of the same process info
            unsafe { objc2_foundation::NSProcessInfo::processInfo().endActivity(&a) };
        }
        #[cfg(windows)]
        if self.on {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
            // SAFETY: plain call with flags (clears the requirement of this thread)
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn keep_awake_starts_and_ends() {
        let k = super::KeepAwake::with_reason("graineo test");
        #[cfg(any(target_os = "macos", windows))]
        assert!(k.active());
        drop(k);
    }
}
