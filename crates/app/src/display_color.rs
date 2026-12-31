//! Display color management. macOS below; Windows and Linux convert in egui's shader (`display_profile.rs`).
//!
//! The UI is sRGB (sRGB gamma). With the float surface (see `photo_display.rs`) wgpu tags the layer as extended
//! sRGB itself; the 8-bit surface (Windows, `GRAINEO_SURFACE=8`) is handled as follows.
//! eframe/egui-wgpu configures the surface with `SurfaceColorSpace::Auto` → `Srgb`, and
//! wgpu-hal (Metal) sets `CAMetalLayer.colorspace = nil` for it. A layer without a color space
//! is **not** color-managed by macOS: the values go unchanged into the color space of the
//! display. On a P3 display (MacBook Pro), sRGB colors therefore appear
//! oversaturated.
//!
//! Remedy: we tag the `CAMetalLayer` with `kCGColorSpaceSRGB`; the window server then converts
//! sRGB → display profile (like Safari or Preview). Because wgpu resets the color space to `nil`
//! on every reconfiguration (resize), [`apply`] checks it every
//! frame (two Objective-C calls, practically free) and sets it again if needed.
//!
//! The computed pixels stay untouched: only how macOS shows the finished
//! framebuffer values on screen changes (export, histogram, color picker stay the same).

use crate::native_window::Which;
#[cfg(target_os = "macos")]
use std::sync::OnceLock;

/// How the framebuffer content is interpreted on screen.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// Content is sRGB, macOS converts to the monitor profile (always, no setting).
    Srgb,
    /// No color management (old behaviour). Only for measurements via the
    /// environment variable `GRAINEO_DISPLAY=native`, not in the UI.
    Native,
}

#[cfg(target_os = "macos")]
fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match engine::env::var("GRAINEO_DISPLAY").as_deref() {
        Ok("native") => Mode::Native,
        _ => Mode::Srgb,
    })
}

/// Every pass of a window, before it is drawn: its picture in the profile of the monitor it is on (macOS: the colour
/// space of its Metal layer, elsewhere egui's shader).
pub fn apply(which: Which) {
    #[cfg(target_os = "macos")]
    if let Some(window) = which.window() {
        mac::apply(&window, mode());
    }
    #[cfg(not(target_family = "wasm"))]
    crate::display_profile::apply(which);
    #[cfg(target_family = "wasm")]
    let _ = which;
}

/// Every frame: the window asks for EDR (brightness above SDR white) only while an HDR photo is shown. wgpu turns
/// EDR on for the extended float surface; colours beyond sRGB need no EDR (extended sRGB below 0 / above 1 in
/// colour, values up to white). Logs the state of the window layer on change (format, colour space, EDR).
pub fn set_edr(which: Which, on: bool) {
    #[cfg(target_os = "macos")]
    if let Some(window) = which.window() {
        mac::set_edr(which, &window, on);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (which, on);
}

/// Brightness over SDR white the screen of a window shows now and at most (1 = SDR only).
pub fn headroom(which: Which) -> (f32, f32) {
    // Test hook: GRAINEO_HDR_HEADROOM=<factor>[,<factor>] pretends the display has this headroom (the second one: the
    // display of the second window)
    if let Some(h) = engine::env::var("GRAINEO_HDR_HEADROOM").ok().and_then(|v| test_headroom(&v, which)) {
        return (h, h);
    }
    #[cfg(target_os = "macos")]
    return mac::headroom(which);
    #[cfg(not(target_os = "macos"))]
    (1.0, 1.0)
}

fn test_headroom(spec: &str, which: Which) -> Option<f32> {
    let n: Vec<f32> = spec.split(',').map(|v| v.trim().parse().ok()).collect::<Option<_>>()?;
    let i = if which == Which::Second { n.len().min(2) - 1 } else { 0 };
    Some(n[i].max(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_window_has_the_headroom_of_its_own_screen() {
        for (spec, main, second) in [("4", Some(4.0), Some(4.0)), ("4, 1", Some(4.0), Some(1.0)), ("0.5,2", Some(1.0), Some(2.0)), ("x", None, None), ("", None, None)] {
            assert_eq!((test_headroom(spec, Which::Main), test_headroom(spec, Which::Second)), (main, second), "{spec}");
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{Mode, Which};
    use objc2::rc::Retained;
    use objc2::msg_send;
    use objc2_core_graphics::{kCGColorSpaceSRGB, CGColorSpace};
    use objc2_foundation::NSObject;
    use objc2_quartz_core::{CALayer, CAMetalLayer};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    /// Finds the `CAMetalLayer` that wgpu (via raw-window-metal) attached to the view:
    /// either the root layer itself or a direct sublayer.
    fn metal_layer(window: &Window) -> Option<Retained<CAMetalLayer>> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
        // SAFETY: AppKit handle from winit, valid NSView; we are on the main thread (App::ui).
        let view: &NSObject = unsafe { h.ns_view.cast().as_ref() };
        let root: Option<Retained<CALayer>> = unsafe { msg_send![view, layer] };
        let root = root?;
        if let Ok(m) = root.clone().downcast::<CAMetalLayer>() {
            return Some(m);
        }
        let subs = unsafe { root.sublayers() }?;
        subs.iter().find_map(|l| l.downcast::<CAMetalLayer>().ok())
    }

    /// Headroom of the screen of a window. While the main window is the only one, that of the screen with the keyboard
    /// focus, as always.
    pub fn headroom(which: Which) -> (f32, f32) {
        use objc2::class;
        let own = (which == Which::Second || crate::second_window::is_open()).then(|| which.window().and_then(|w| screen_of(&w))).flatten();
        // SAFETY: main thread; plain reads of NSScreen
        unsafe {
            let Some(s) = own.or_else(|| msg_send![class!(NSScreen), mainScreen]) else { return (1.0, 1.0) };
            let now: f64 = msg_send![&*s, maximumExtendedDynamicRangeColorComponentValue];
            let possible: f64 = msg_send![&*s, maximumPotentialExtendedDynamicRangeColorComponentValue];
            (now.max(1.0) as f32, possible.max(1.0) as f32)
        }
    }

    /// The `NSScreen` with the largest part of the window.
    fn screen_of(window: &Window) -> Option<Retained<NSObject>> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
        // SAFETY: AppKit handle from winit, valid NSView; main thread
        unsafe {
            let view: &NSObject = h.ns_view.cast().as_ref();
            let window: Option<Retained<NSObject>> = msg_send![view, window];
            msg_send![&*window?, screen]
        }
    }

    pub fn set_edr(which: Which, window: &Window, on: bool) {
        use std::sync::Mutex;
        static SHOWN: Mutex<[Option<String>; 2]> = Mutex::new([None, None]);
        let Some(layer) = metal_layer(window) else { return };
        if layer.wantsExtendedDynamicRangeContent() != on {
            layer.setWantsExtendedDynamicRangeContent(on);
        }
        // what the window layer really is (checked, not assumed)
        let name = layer.colorspace().and_then(|c| CGColorSpace::name(Some(&c))).map(|n| n.to_string()).unwrap_or_else(|| "none".into());
        let state = format!("pixel format {}, colour space {name}, EDR {}", { let f: usize = unsafe { msg_send![&*layer, pixelFormat] }; f }, layer.wantsExtendedDynamicRangeContent());
        if let Ok(mut g) = SHOWN.lock() {
            let shown = &mut g[which as usize];
            if shown.as_deref() != Some(state.as_str()) {
                engine::log(&format!("display layer{}: {state}", if which == Which::Second { " of the second window" } else { "" }));
                *shown = Some(state);
            }
        }
    }

    pub fn apply(window: &Window, mode: Mode) {
        let Some(layer) = metal_layer(window) else { return };
        let has = layer.colorspace().is_some();
        match mode {
            Mode::Srgb if !has => {
                // SAFETY: kCGColorSpaceSRGB is a valid CoreGraphics constant (since 10.5).
                let cs = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
                layer.setColorspace(cs.as_deref());
            }
            Mode::Native if has => layer.setColorspace(None),
            _ => {}
        }
    }
}
