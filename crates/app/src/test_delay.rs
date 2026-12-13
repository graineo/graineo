//! Test aid: simulate a slow or hanging drive for file system checks that run off the UI thread.
//! `GRAINEO_TEST_IO_DELAY_MS=<ms>` (only with `GRAINEO_DATA_DIR`) makes every such background check wait that long
//! first; unit tests delay only paths that contain [`SLOW_MARK`] (so tests running in parallel are not slowed).
//! Without either, nothing waits.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

/// Unit tests: a path containing this waits [`SLOW_MS`] in every background check.
#[cfg(test)]
pub const SLOW_MARK: &str = "graineo-slow-drive-";
#[cfg(test)]
pub const SLOW_MS: u64 = 1500;

fn from_env() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return 0;
        }
        engine::env::var("GRAINEO_TEST_IO_DELAY_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    })
}

/// Called at the start of a background file system check: waits as long as the test asks (normally not at all).
pub fn io(p: &Path) {
    #[cfg(test)]
    let ms = if p.to_string_lossy().contains(SLOW_MARK) { SLOW_MS } else { from_env() };
    #[cfg(not(test))]
    let ms = {
        let _ = p;
        from_env()
    };
    if ms > 0 {
        sysdirs::thread::sleep(Duration::from_millis(ms));
    }
}
