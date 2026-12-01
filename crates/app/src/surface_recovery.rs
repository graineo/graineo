//! What the window does when it cannot get a picture from its surface (`get_current_texture` without success).
//!
//! Forum report (Windows 10, Intel UHD Graphics 620, driver from 2020, Direct3D 12, 1.6.2): graineo idled in the
//! background for about five minutes; at the first click afterwards `Surface::configure` failed with "Invalid surface"
//! and `get_current_texture` with "Surface is not configured for presentation". egui-wgpu's default answer to such a
//! validation error is to skip the frame – every following frame then fails the same way and the window would stay
//! frozen. Here a validation error recreates the surface (a new swap chain for the window), like a lost surface.
//! When the device itself is lost, wgpu reports that separately (`crash_log::check_device_lost`); recreating the
//! surface cannot help then, and after a few attempts in a row the frames are only skipped.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use eframe::egui_wgpu::{wgpu, SurfaceErrorAction};

/// Attempts to recreate the surface within [`WINDOW_S`] before giving up (frames are skipped then).
const MAX_RECREATE: usize = 5;
/// Seconds over which attempts are counted.
const WINDOW_S: u64 = 60;

/// Times (ms since start) of the recent attempts to recreate the surface.
static ATTEMPTS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Reports of each status so far (the log names the first few).
static REPORTS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// Status of the surface without the frame (for the pure decision).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Outdated,
    Lost,
    Occluded,
    Timeout,
    Validation,
}

/// Decision for one status, given the earlier attempts to recreate (ms) and now (ms). Pure for the test; returns
/// the action and whether this is an attempt to recreate (to be remembered).
pub fn decide(status: Status, attempts: &[u64], now: u64) -> (Action, bool) {
    match status {
        Status::Outdated => (Action::Reconfigure, false),
        Status::Occluded | Status::Timeout => (Action::Skip, false),
        Status::Lost | Status::Validation => {
            let recent = attempts.iter().filter(|&&t| now.saturating_sub(t) < WINDOW_S * 1000).count();
            if recent < MAX_RECREATE {
                (Action::Recreate, true)
            } else {
                (Action::Skip, false)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Skip,
    Reconfigure,
    Recreate,
}

/// For `WgpuConfiguration::on_surface_status`.
pub fn on_status(status: &wgpu::CurrentSurfaceTexture) -> SurfaceErrorAction {
    let s = match status {
        wgpu::CurrentSurfaceTexture::Outdated => Status::Outdated,
        wgpu::CurrentSurfaceTexture::Lost => Status::Lost,
        wgpu::CurrentSurfaceTexture::Occluded => Status::Occluded,
        wgpu::CurrentSurfaceTexture::Timeout => Status::Timeout,
        wgpu::CurrentSurfaceTexture::Validation => Status::Validation,
        // not handed to this callback by egui-wgpu
        wgpu::CurrentSurfaceTexture::Success(_) | wgpu::CurrentSurfaceTexture::Suboptimal(_) => return SurfaceErrorAction::SkipFrame,
    };
    let now = now_ms();
    let action = {
        let mut a = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
        a.retain(|&t| now.saturating_sub(t) < WINDOW_S * 1000);
        let (action, attempt) = decide(s, &a, now);
        if attempt {
            a.push(now);
        }
        action
    };
    if !matches!(s, Status::Occluded | Status::Outdated) {
        let n = REPORTS.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 20 || n % 1000 == 0 {
            let what = match action {
                Action::Recreate => "the window's surface is created again",
                Action::Reconfigure => "the surface is configured again",
                Action::Skip if matches!(s, Status::Lost | Status::Validation) => "frame skipped (surface recreated too often in the last minute)",
                Action::Skip => "frame skipped",
            };
            crate::log(&format!("display: surface {s:?} (#{n}): {what}"));
        }
    }
    match action {
        Action::Skip => SurfaceErrorAction::SkipFrame,
        Action::Reconfigure => SurfaceErrorAction::Reconfigure,
        Action::Recreate => SurfaceErrorAction::RecreateSurface,
    }
}

/// Test hook `GRAINEO_SURFACE_INVALID_TEST=<s>[,<s>…]` (only with `GRAINEO_DATA_DIR`): at each of these seconds after
/// the start, one frame behaves as if the surface were invalid (validation error from `get_current_texture`). The
/// window must draw again in the next frame, with a new surface (log "display: surface Validation").
pub fn test_invalid_surface(ctx: &eframe::egui::Context) {
    if crate::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(v) = crate::env::var("GRAINEO_SURFACE_INVALID_TEST") else { return };
    static DONE: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    let now = ctx.input(|i| i.time);
    let mut pending = false;
    for (i, t) in v.split(',').filter_map(|p| p.trim().parse::<f64>().ok()).enumerate() {
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        if done.contains(&(i as u32)) {
            continue;
        }
        if now >= t {
            done.push(i as u32);
            crate::log(&format!("test: surface invalid in the next frame ({t} s)"));
            eframe::egui_wgpu::TEST_SURFACE_INVALID.store(true, Ordering::Relaxed);
        }
        pending = true;
    }
    if pending {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_surface_is_created_again() {
        assert_eq!(decide(Status::Validation, &[], 1000), (Action::Recreate, true));
        assert_eq!(decide(Status::Lost, &[], 1000), (Action::Recreate, true));
        assert_eq!(decide(Status::Outdated, &[], 1000), (Action::Reconfigure, false));
        assert_eq!(decide(Status::Occluded, &[], 1000), (Action::Skip, false));
        assert_eq!(decide(Status::Timeout, &[], 1000), (Action::Skip, false));
    }

    #[test]
    fn recreating_stops_after_a_few_attempts_a_minute() {
        let attempts = [1000, 2000, 3000, 4000, 5000];
        assert_eq!(decide(Status::Validation, &attempts, 6000), (Action::Skip, false));
        // a minute later it tries again
        assert_eq!(decide(Status::Validation, &attempts, 66_000), (Action::Recreate, true));
    }
}
