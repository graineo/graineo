//! Counts of zoom jobs sent while a load test watches (the app's zoom stress guard: after the whole image is in place
//! nothing may be rendered any more).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

static ON: AtomicBool = AtomicBool::new(false);
static REGION: AtomicU32 = AtomicU32::new(0);
static FULL: AtomicU32 = AtomicU32::new(0);

/// Start counting from zero.
pub fn arm() {
    REGION.store(0, Relaxed);
    FULL.store(0, Relaxed);
    ON.store(true, Relaxed);
}

/// A job was sent: a crop (`region`) or whole image (`full`) at full resolution.
pub fn count(region: bool, full: bool) {
    if ON.load(Relaxed) {
        if region {
            REGION.fetch_add(1, Relaxed);
        }
        if full {
            FULL.fetch_add(1, Relaxed);
        }
    }
}

/// Crops and whole images counted since [`arm`].
pub fn counts() -> (u32, u32) {
    (REGION.load(Relaxed), FULL.load(Relaxed))
}
