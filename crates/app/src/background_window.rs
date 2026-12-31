//! Test hook `GRAINEO_BACKGROUND_WINDOW=1` (with `GRAINEO_DATA_DIR`): the window opens without taking the focus and
//! out of the user's way, but still drawn, so screenshot, recording and input hooks (`GRAINEO_SCREENSHOT`,
//! `GRAINEO_RECORD`, `GRAINEO_INPUT` …) work while the user keeps working.
//!
//! What it does:
//! - never activates the app and never brings the window forward (`with_active(false)`; macOS: winit does not call
//!   `activateIgnoringOtherApps` at launch),
//! - macOS: activation policy Accessory (no Dock icon, the menu bar stays with the frontmost app),
//! - Windows/Linux: no taskbar entry,
//! - window level "always on bottom" (below every normal window),
//! - macOS: only a corner of [`VISIBLE`] stays on the main screen, at the bottom right of its visible area (above the
//!   Dock). A window that is completely off-screen or covered counts as occluded and eframe stops drawing it; a small
//!   visible corner keeps the frames coming. AppKit pulls a window back onto the screen when it is first shown, so
//!   [`park`] moves it to the corner once it is up. Elsewhere the place is left to the system.
//!   Several test windows at once cover each other there (they all sit in the same corner, and a covered one stops
//!   drawing for seconds): `GRAINEO_BACKGROUND_WINDOW_SLOT=<n>` moves this window's corner n widths to the left, so
//!   each parallel run keeps a strip of its own.
//!
//! The size still comes from `GRAINEO_WINDOW` (or the remembered/default size); the hook only sets place, level and
//! focus, and the window's place is not remembered (`ui_memory.rs`). Without the hook nothing changes.

#[cfg(not(target_family = "wasm"))]
use eframe::egui;
#[cfg(not(target_family = "wasm"))]
use std::sync::OnceLock;

/// Where the window's top-left corner goes (set by [`configure`], `None` without a known screen).
#[cfg(not(target_family = "wasm"))]
static TARGET: OnceLock<egui::Pos2> = OnceLock::new();

/// Part of the window left on the main screen (points; macOS only).
#[cfg(not(target_family = "wasm"))]
const VISIBLE: [f32; 2] = [160.0, 120.0];

/// Is the hook on for this run (`GRAINEO_BACKGROUND_WINDOW=1` with an own data folder)?
pub fn active() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_BACKGROUND_WINDOW").as_deref() == Ok("1")
}

/// Applies the hook to the window options before the event loop starts (one call in `main`).
#[cfg(not(target_family = "wasm"))]
pub fn configure(options: &mut eframe::NativeOptions) {
    if !active() {
        return;
    }
    let screen = main_screen_visible();
    let slot = engine::env::var("GRAINEO_BACKGROUND_WINDOW_SLOT").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    options.viewport = apply(std::mem::take(&mut options.viewport), screen, slot);
    if let Some(p) = options.viewport.position {
        let _ = TARGET.set(p);
    }
    options.event_loop_builder = Some(Box::new(|builder| {
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder.with_activation_policy(ActivationPolicy::Accessory).with_activate_ignoring_other_apps(false);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = builder;
    }));
    let place = options.viewport.position.map_or("system".to_owned(), |p| format!("{:.0},{:.0}", p.x, p.y));
    let size = options.viewport.inner_size.map_or("default".to_owned(), |s| format!("{:.0}x{:.0}", s.x, s.y));
    let screen = screen.map_or("unknown".to_owned(), |r| format!("{:.0},{:.0} {:.0}x{:.0}", r.min.x, r.min.y, r.width(), r.height()));
    let policy = if cfg!(target_os = "macos") { "accessory (no Dock icon)" } else { "no taskbar entry" };
    eprintln!("background-window: inactive, level bottom, {policy}, position {place}, size {size}, visible screen area {screen}");
}

/// Once per frame: during the first seconds moves the window back to its corner whenever it is elsewhere (eframe
/// shows the window only after its first frame, and AppKit pulls it onto the screen then). Afterwards the user may
/// move it freely.
#[cfg(not(target_family = "wasm"))]
pub fn park(ctx: &egui::Context) {
    use std::sync::atomic::{AtomicU32, Ordering};
    /// How long the corner is kept (seconds after the start).
    const HOLD: f64 = 4.0;
    static MOVES: AtomicU32 = AtomicU32::new(0);
    let Some(&target) = TARGET.get() else { return };
    let time = ctx.input(|i| i.time);
    if time > HOLD {
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
    let Some(outer) = ctx.input(|i| i.viewport().outer_rect) else { return };
    if (outer.min - target).length() >= 1.0 {
        let n = MOVES.fetch_add(1, Ordering::Relaxed);
        if n < 3 {
            eprintln!("background-window: window at {:.0},{:.0}, moved back to {:.0},{:.0}", outer.min.x, outer.min.y, target.x, target.y);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(target));
    }
}

#[cfg(target_family = "wasm")]
pub fn park(_ctx: &eframe::egui::Context) {}

/// The second window (`second_window.rs`) in a run with the hook: also without focus, below everything, and only a
/// corner of it on the main screen – the bottom left one, the main window has the right. Without the hook unchanged.
#[cfg(not(target_family = "wasm"))]
pub fn second(viewport: egui::ViewportBuilder) -> egui::ViewportBuilder {
    if !active() {
        return viewport;
    }
    let width = viewport.inner_size.map_or(0.0, |s| s.x);
    let v = apply(viewport, None, 0);
    match main_screen_visible() {
        Some(r) => v.with_position([r.min.x - width + VISIBLE[0], r.max.y - VISIBLE[1]]),
        None => v,
    }
}

#[cfg(target_family = "wasm")]
pub fn second(viewport: eframe::egui::ViewportBuilder) -> eframe::egui::ViewportBuilder {
    viewport
}

/// [`park`] for another window, opened at `since`: keeps it at `target` for its first seconds.
pub fn park_other(ctx: &eframe::egui::Context, id: eframe::egui::ViewportId, target: Option<eframe::egui::Pos2>, since: f64) {
    let Some(target) = target.filter(|_| active()) else { return };
    let (now, at) = ctx.input(|i| (i.time, i.raw.viewports.get(&id).and_then(|v| v.outer_rect)));
    if now - since > 4.0 {
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
    if at.is_some_and(|r| (r.min - target).length() >= 1.0) {
        ctx.send_viewport_cmd_to(id, eframe::egui::ViewportCommand::OuterPosition(target));
    }
}

/// The window options with the hook applied (pure, tested). `screen`: the visible area of the main screen in points
/// (top-left origin); `None` leaves the place to the system. `slot`: how many corner widths further left the window
/// sits (parallel test windows, 0 = the corner itself).
#[cfg(not(target_family = "wasm"))]
pub fn apply(viewport: egui::ViewportBuilder, screen: Option<egui::Rect>, slot: u8) -> egui::ViewportBuilder {
    let v = viewport
        .with_active(false)
        .with_taskbar(false)
        .with_window_level(egui::WindowLevel::AlwaysOnBottom)
        .with_maximized(false)
        .with_fullscreen(false);
    // macOS: the corner; elsewhere the system places the window
    match screen {
        Some(r) if cfg!(target_os = "macos") => v.with_position([r.max.x - VISIBLE[0] * (f32::from(slot) + 1.0), r.max.y - VISIBLE[1]]),
        _ => v,
    }
}

/// The visible area (without menu bar and Dock) of the main screen in points, top-left origin like window positions.
#[cfg(target_os = "macos")]
fn main_screen_visible() -> Option<eframe::egui::Rect> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_core_foundation::CGRect;
    let class = AnyClass::get(c"NSScreen")?;
    // SAFETY: `main` runs on the main thread; NSScreen's class methods and frames are plain reads
    unsafe {
        let screens: *mut AnyObject = msg_send![class, screens];
        if screens.is_null() {
            return None;
        }
        // the first screen holds the menu bar and is the origin of the global coordinates
        let first: *mut AnyObject = msg_send![screens, firstObject];
        if first.is_null() {
            return None;
        }
        let frame: CGRect = msg_send![first, frame];
        let visible: CGRect = msg_send![first, visibleFrame];
        let top = frame.size.height - (visible.origin.y + visible.size.height);
        Some(eframe::egui::Rect::from_min_size(
            eframe::egui::pos2(visible.origin.x as f32, top as f32),
            eframe::egui::vec2(visible.size.width as f32, visible.size.height as f32),
        ))
    }
}

#[cfg(all(not(target_family = "wasm"), not(target_os = "macos")))]
fn main_screen_visible() -> Option<egui::Rect> {
    None
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    #[test]
    fn off_without_the_switch() {
        // the test program has no GRAINEO_BACKGROUND_WINDOW: the options stay exactly as they were
        let viewport = egui::ViewportBuilder::default().with_inner_size([1500.0, 950.0]).with_maximized(true);
        let mut options = eframe::NativeOptions { viewport: viewport.clone(), ..Default::default() };
        if !active() {
            configure(&mut options);
            assert_eq!(options.viewport, viewport);
            assert!(options.event_loop_builder.is_none());
        }
    }

    #[test]
    fn on_sets_level_focus_and_corner() {
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 33.0), egui::vec2(1512.0, 900.0));
        let v = apply(egui::ViewportBuilder::default().with_inner_size([1512.0, 900.0]).with_maximized(true), Some(screen), 0);
        assert_eq!(v.active, Some(false));
        assert_eq!(v.taskbar, Some(false));
        assert_eq!(v.window_level, Some(egui::WindowLevel::AlwaysOnBottom));
        assert_eq!(v.maximized, Some(false));
        assert_eq!(v.inner_size, Some(egui::vec2(1512.0, 900.0)));
        #[cfg(target_os = "macos")]
        assert_eq!(v.position, Some(egui::pos2(1512.0 - VISIBLE[0], 933.0 - VISIBLE[1])));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(v.position, None);
        // a parallel run: two corner widths further left
        let v = apply(egui::ViewportBuilder::default(), Some(screen), 2);
        #[cfg(target_os = "macos")]
        assert_eq!(v.position, Some(egui::pos2(1512.0 - 3.0 * VISIBLE[0], 933.0 - VISIBLE[1])));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(v.position, None);
    }
}
