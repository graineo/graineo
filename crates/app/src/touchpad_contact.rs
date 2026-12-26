//! "Fingers were put on the touchpad": the signal that ends a coasting scroll ([`crate::scroll_momentum`]).
//!
//! A finger that rests on the pad without moving produces no scroll, no motion and no button event, so the momentum
//! cannot see it in the input of the window. The systems report it on a channel of their own, if at all:
//!
//! | system  | signal                                                                    | here                |
//! |---------|---------------------------------------------------------------------------|---------------------|
//! | Wayland | hold gesture of libinput ≥ 1.19, `zwp_pointer_gestures_v1` version 3      | [`wayland`]         |
//! | X11     | none (XInput 2.4 knows pinch and swipe only)                              | no signal           |
//! | Windows | none for `WM_MOUSEWHEEL`; precision touchpads bring their own inertia     | no signal           |
//! | macOS   | the system owns the momentum                                              | no signal, not used |
//!
//! Where there is no signal, [`crate::scroll_momentum`] falls back to what does arrive: a click (tap), pointer
//! movement, a key.
//!
//! winit 0.30 does not hand the hold gesture on (no event for it), hence the listener of our own beside winit.
//! Remove [`wayland`] once winit delivers hold gestures and egui-winit passes them on; test of the procedure:
//! on a Wayland session with `GRAINEO_SCROLL_TRACE=1`, a finger laid on the pad during the momentum must print
//! `scroll: stop (touch)`.
//!
//! `GRAINEO_SCROLL_TRACE=1` (works without a data folder, for testers): what the listener found and each hold
//! begin on stderr.

#[cfg(all(unix, not(target_os = "macos"), not(target_family = "wasm")))]
mod wayland;

/// Lines for testers on stderr (`GRAINEO_SCROLL_TRACE=1`).
pub fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| engine::env::var("GRAINEO_SCROLL_TRACE").as_deref() == Ok("1"))
}

/// Once, with the window: starts listening where the system has a signal. Later calls do nothing.
#[allow(unused_variables)]
pub fn install(frame: &eframe::Frame) {
    #[cfg(all(unix, not(target_os = "macos"), not(target_family = "wasm")))]
    wayland::install(frame);
}

/// Have fingers been put on the touchpad since the last call? Always `false` without a signal.
pub fn take() -> bool {
    #[cfg(all(unix, not(target_os = "macos"), not(target_family = "wasm")))]
    return wayland::take();
    #[cfg(not(all(unix, not(target_os = "macos"), not(target_family = "wasm"))))]
    false
}
