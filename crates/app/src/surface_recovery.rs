//! What the window does when it cannot get a picture from its surface (`get_current_texture` without success).
//!
//! Forum report (Windows 10, Intel UHD Graphics 620, driver from 2020, Direct3D 12, 1.6.2): graineo idled in the
//! background for about five minutes; at the first click afterwards `Surface::configure` failed with "Invalid surface"
//! and `get_current_texture` with "Surface is not configured for presentation". egui-wgpu's default answer to such a
//! validation error is to skip the frame – every following frame then fails the same way and the window would stay
//! frozen. Here a validation error recreates the surface (a new swap chain for the window), like a lost surface.
//! When the device itself is lost, wgpu reports that separately (`crash_log::check_device_lost`); recreating the
//! surface cannot help then, and after a few attempts in a row the frames are only skipped.
//!
//! A skipped frame asks for the next one itself ([`retry_delay`], 100 ms doubling up to 2 s while frames keep being
//! skipped). egui-wgpu only asks again after reconfiguring or recreating; a skipped frame (`Timeout`: no swap chain
//! image in time, e.g. a busy or switching graphics card on a hybrid laptop; `Occluded`) left an idle window showing
//! the frame before until the next input – the photo that had just been loaded did not appear (issues #19/#21).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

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
    static START: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();
    START.get_or_init(sysdirs::clock::Instant::now).elapsed().as_millis() as u64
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

/// First retry after a skipped frame; doubles with each further skipped frame in a row.
const RETRY_FIRST_MS: u64 = 100;
/// Longest wait between retries (a window that stays occluded is drawn at most every 2 s).
const RETRY_MAX_MS: u64 = 2000;

/// Delay of the next frame after the `streak`-th skipped frame in a row (1 = first). Pure for the test.
pub fn retry_delay(streak: u32) -> Duration {
    let ms = RETRY_FIRST_MS.saturating_mul(1u64 << streak.saturating_sub(1).min(16));
    Duration::from_millis(ms.min(RETRY_MAX_MS))
}

/// Frames skipped in a row, and `FRAMES_PRESENTED` at the last skip (a presented frame since ends the streak).
static STREAK: AtomicU32 = AtomicU32::new(0);
static PRESENTED_AT_SKIP: AtomicU64 = AtomicU64::new(0);
/// The current streak had a status that is logged (not only `Occluded`/`Outdated`): its end is logged too.
static STREAK_LOGGED: AtomicBool = AtomicBool::new(false);
/// When the current streak began (ms).
static STREAK_START: AtomicU64 = AtomicU64::new(0);

/// The second window (`second_window.rs`) ran the last pass, so what the surface reports now is about it.
static SECOND_WINDOW: AtomicBool = AtomicBool::new(false);
/// Next look at a second window that could not draw (covered, on another space).
const SECOND_RETRY_MS: u64 = 1000;

/// Which window runs its pass: the second one, or (at [`frame_begin`]) the main window.
pub fn second_window(yes: bool) {
    SECOND_WINDOW.store(yes, Ordering::Relaxed);
}

fn presented() -> u64 {
    eframe::egui_wgpu::FRAMES_PRESENTED.load(Ordering::Relaxed)
}

/// A frame was skipped: count the streak and ask for the next frame after [`retry_delay`].
fn skipped(logged: bool, now: u64) -> Duration {
    // a skipped frame of the second window says nothing about the main one, whose frames are counted here
    if SECOND_WINDOW.load(Ordering::Relaxed) {
        let delay = Duration::from_millis(SECOND_RETRY_MS);
        if let Some(ctx) = crate::ui_watchdog::ui_ctx() {
            ctx.request_repaint_after_for(delay, crate::second_window::viewport_id());
        }
        return delay;
    }
    let p = presented();
    if PRESENTED_AT_SKIP.swap(p, Ordering::Relaxed) != p || STREAK.load(Ordering::Relaxed) == 0 {
        STREAK.store(0, Ordering::Relaxed);
        STREAK_LOGGED.store(false, Ordering::Relaxed);
        STREAK_START.store(now, Ordering::Relaxed);
    }
    let n = STREAK.fetch_add(1, Ordering::Relaxed) + 1;
    if logged {
        STREAK_LOGGED.store(true, Ordering::Relaxed);
    }
    let delay = retry_delay(n);
    if let Some(ctx) = crate::ui_watchdog::ui_ctx() {
        ctx.request_repaint_after(delay);
    }
    delay
}

/// Start of a frame (UI thread): a frame presented after skipped ones ends the streak (logged when it had a logged
/// status: the window draws again).
pub fn frame_begin() {
    second_window(false);
    let n = STREAK.load(Ordering::Relaxed);
    if n == 0 || presented() == PRESENTED_AT_SKIP.load(Ordering::Relaxed) {
        return;
    }
    STREAK.store(0, Ordering::Relaxed);
    if STREAK_LOGGED.swap(false, Ordering::Relaxed) {
        let ms = now_ms().saturating_sub(STREAK_START.load(Ordering::Relaxed));
        crate::log(&format!("display: the window draws again after {n} skipped frame(s) (within {:.1} s)", ms as f64 / 1000.0));
    }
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
    let logged = !matches!(s, Status::Occluded | Status::Outdated);
    let retry = (action == Action::Skip).then(|| skipped(logged, now));
    if logged {
        let n = REPORTS.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 20 || n % 1000 == 0 {
            let what = match action {
                Action::Recreate => "the window's surface is created again".to_string(),
                Action::Reconfigure => "the surface is configured again".to_string(),
                Action::Skip => format!(
                    "frame skipped{}, next frame in {} ms",
                    if matches!(s, Status::Lost | Status::Validation) { " (surface recreated too often in the last minute)" } else { "" },
                    retry.unwrap_or_default().as_millis()
                ),
            };
            engine::log(&format!("display: surface {s:?} (#{n}): {what}"));
        }
    }
    match action {
        Action::Skip => SurfaceErrorAction::SkipFrame,
        Action::Reconfigure => SurfaceErrorAction::Reconfigure,
        Action::Recreate => SurfaceErrorAction::RecreateSurface,
    }
}

/// Test hook `GRAINEO_SURFACE_TEST=<status>@<s>[,<status>@<s>…]` (only with `GRAINEO_DATA_DIR`; status `invalid`,
/// `timeout` or `occluded`, a bare `<s>` is `invalid`): at each of these seconds after the start, one frame behaves as
/// if `get_current_texture` had reported this status. The window must draw again by itself: with a new surface after
/// `invalid` (log "display: surface Validation"), after a short wait after `timeout`/`occluded` (log "display: the
/// window draws again after …" for `timeout`) – also when the app is idle and nothing else asks for a frame.
pub fn test_surface_status(ctx: &eframe::egui::Context) {
    use eframe::egui_wgpu::{TEST_SURFACE_OCCLUDED, TEST_SURFACE_STATUS, TEST_SURFACE_TIMEOUT, TEST_SURFACE_VALIDATION};
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(v) = engine::env::var("GRAINEO_SURFACE_TEST") else { return };
    static DONE: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    let now = ctx.input(|i| i.time);
    let mut next: Option<f64> = None;
    for (i, part) in v.split(',').enumerate() {
        let (kind, at) = part.trim().split_once('@').unwrap_or(("invalid", part.trim()));
        let (Ok(t), code) = (
            at.trim().parse::<f64>(),
            match kind.trim() {
                "timeout" => TEST_SURFACE_TIMEOUT,
                "occluded" => TEST_SURFACE_OCCLUDED,
                _ => TEST_SURFACE_VALIDATION,
            },
        ) else {
            continue;
        };
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        if done.contains(&(i as u32)) {
            continue;
        }
        if now >= t {
            done.push(i as u32);
            engine::log(&format!("test: surface {} in the next frame ({t} s)", kind.trim()));
            // applies to the paint of this very frame (after its frame code); asks for no further frame
            TEST_SURFACE_STATUS.store(code, Ordering::Relaxed);
        } else {
            next = Some(next.map_or(t, |n: f64| n.min(t)));
        }
    }
    // wake up once at the next time, without drawing in between (an idle window must stay idle for the test)
    if let Some(t) = next {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((t - now).max(0.01)));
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
    fn a_skipped_frame_asks_again_later_and_later() {
        assert_eq!(retry_delay(1), Duration::from_millis(100));
        assert_eq!(retry_delay(2), Duration::from_millis(200));
        assert_eq!(retry_delay(4), Duration::from_millis(800));
        assert_eq!(retry_delay(5), Duration::from_millis(1600));
        assert_eq!(retry_delay(6), Duration::from_millis(2000));
        assert_eq!(retry_delay(1000), Duration::from_millis(2000));
    }

    #[test]
    fn recreating_stops_after_a_few_attempts_a_minute() {
        let attempts = [1000, 2000, 3000, 4000, 5000];
        assert_eq!(decide(Status::Validation, &attempts, 6000), (Action::Skip, false));
        // a minute later it tries again
        assert_eq!(decide(Status::Validation, &attempts, 66_000), (Action::Recreate, true));
    }
}
