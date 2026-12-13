//! Time facade: the one place where graineo reads the clock.
//!
//! Natively (and on WASI) everything here is `std::time` itself – type aliases and `#[inline]` calls, no run-time
//! difference. In a browser build (`wasm32-unknown-unknown`) `std::time::Instant::now` and `SystemTime::now` panic:
//! there [`Instant`] comes from `web-time` (`performance.now()`, same API) and [`now`] reads `Date.now()`.
//! [`SystemTime`] stays the `std` type on every target (file times of `std::fs::Metadata` are that type); only
//! reading the current wall-clock time goes through [`now`].
//!
//! Engine crates must not name `std::time::Instant` nor call `SystemTime::now` directly (clippy `disallowed_types` /
//! `disallowed_methods`, see `clippy.toml` in those crates and `scripts/check-web.sh`); `Duration` is plain data.
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

pub use std::time::{Duration, SystemTime, SystemTimeError, UNIX_EPOCH};

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub type Instant = std::time::Instant;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub type Instant = web_time::Instant;

/// The current wall-clock time (`SystemTime::now()`).
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
#[inline]
pub fn now() -> SystemTime {
    SystemTime::now()
}

/// The current wall-clock time from the browser (`Date.now()`), as a `std` time.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn now() -> SystemTime {
    let since = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).unwrap_or_default();
    UNIX_EPOCH + since
}

/// Seconds since 1970 (UTC) as an integer, 0 if the clock is before 1970.
pub fn unix_secs() -> u64 {
    now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// An instant from code outside the facades (a `std` instant of a third-party crate). Natively the same value; in the
/// browser `std` has no clock (such code paths do not run there), the current time stands in.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
#[inline]
pub fn from_std(t: std::time::Instant) -> Instant {
    t
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn from_std(_t: std::time::Instant) -> Instant {
    Instant::now()
}
