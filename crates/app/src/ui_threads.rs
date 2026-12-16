//! Can the interface start threads for its background work? Natively yes; the browser's interface module has none
//! (`sysdirs::thread::AVAILABLE`), there the same work runs as an engine job (`engine::jobs`) or in steps of the
//! interface's frames. One switch for these choices, so a test can take the browser's way without a browser.

#[cfg(test)]
static FORCE_BROWSER_WAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// May the interface start a thread for background work now?
pub fn available() -> bool {
    #[cfg(test)]
    if FORCE_BROWSER_WAY.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    sysdirs::thread::AVAILABLE
}

/// Run `task` away from the interface: on a worker of `lane` (`engine::threads`), or, where the interface has no
/// threads, right here in the frame that asks (short work only; anything heavy is an engine job).
pub fn spawn(lane: engine::threads::Lane, task: impl FnOnce() + Send + 'static) {
    if available() {
        engine::threads::spawn(lane, task);
    } else {
        task();
    }
}

/// Test: the interface behaves as the browser's, until the guard is dropped.
#[cfg(test)]
pub struct BrowserWay;

#[cfg(test)]
impl BrowserWay {
    pub fn on(yes: bool) -> Self {
        FORCE_BROWSER_WAY.store(yes, std::sync::atomic::Ordering::Relaxed);
        BrowserWay
    }
}

#[cfg(test)]
impl Drop for BrowserWay {
    fn drop(&mut self) {
        FORCE_BROWSER_WAY.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}
