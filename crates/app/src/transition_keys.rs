//! Keys pressed while macOS animates a window into or out of the full screen. AppKit hands such a key to the
//! application but never to the view (measured 1.12.0-test.5: F half a second after ⌥⇧F reached an event monitor and
//! no key event followed), so F right after ⌥⇧F did nothing. This module takes the keys of the full preview (F, ⌥⇧F,
//! Esc) out of the event stream during that time and hands them to egui as ordinary key events of the next frame:
//! each acts exactly once, through every filter of the app, on the state the animation ends in (`full_preview.rs`).
//!
//! Other systems deliver keys during the change; there this does nothing.

use eframe::egui;

/// The main window (from the creation context).
pub(crate) fn set_window(cc: &eframe::CreationContext) {
    #[cfg(target_os = "macos")]
    mac::set_window(cc);
    #[cfg(not(target_os = "macos"))]
    let _ = cc;
}

/// Call from the raw input hook: adds the keys caught since the last frame.
pub(crate) fn input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    #[cfg(target_os = "macos")]
    for (key, modifiers) in mac::take(ctx) {
        if engine::env::var_os("GRAINEO_FULL_PREVIEW").is_some() {
            eprintln!("full-preview: key {key:?} caught during the animation of the system");
        }
        for pressed in [true, false] {
            raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers });
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (ctx, raw);
}

#[cfg(target_os = "macos")]
mod mac {
    use eframe::egui;
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSString;
    use std::ptr::NonNull;
    use std::sync::{Mutex, Once, OnceLock};
    use sysdirs::clock::Instant;

    /// Longest time a window counts as animating after the system announced it (it tells the end itself; this only
    /// bounds an end that never comes).
    const LONGEST: std::time::Duration = std::time::Duration::from_secs(2);

    static ANIMATING_SINCE: Mutex<Option<Instant>> = Mutex::new(None);
    static CAUGHT: Mutex<Vec<(egui::Key, egui::Modifiers)>> = Mutex::new(Vec::new());
    static CTX: OnceLock<egui::Context> = OnceLock::new();
    /// Address of the main window's NSWindow (compared only).
    static MAIN_WINDOW: OnceLock<usize> = OnceLock::new();

    pub(super) fn set_window(cc: &eframe::CreationContext) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = cc.window_handle() else { return };
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
        // SAFETY: a valid NSView from winit, on the main thread
        let window: *mut AnyObject = unsafe { msg_send![h.ns_view.cast::<AnyObject>().as_ptr(), window] };
        if !window.is_null() {
            let _ = MAIN_WINDOW.set(window as usize);
        }
    }

    fn animating() -> bool {
        ANIMATING_SINCE.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < LONGEST)
    }

    pub(super) fn take(ctx: &egui::Context) -> Vec<(egui::Key, egui::Modifiers)> {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            let _ = CTX.set(ctx.clone());
            // SAFETY: on the main thread (the raw input hook runs there); the blocks live as long as the app
            unsafe { install() };
        });
        std::mem::take(&mut *CAUGHT.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The key of a key-down event when it is one of the full preview: F, ⌥⇧F or Esc.
    unsafe fn preview_key(event: *mut AnyObject) -> Option<(egui::Key, egui::Modifiers)> {
        const SHIFT: usize = 1 << 17;
        const CONTROL: usize = 1 << 18;
        const OPTION: usize = 1 << 19;
        const COMMAND: usize = 1 << 20;
        const ESCAPE: u16 = 53;
        let flags: usize = msg_send![event, modifierFlags];
        let (shift, alt) = (flags & SHIFT != 0, flags & OPTION != 0);
        if flags & (CONTROL | COMMAND) != 0 || shift != alt {
            return None;
        }
        let code: u16 = msg_send![event, keyCode];
        let key = if code == ESCAPE {
            (!shift).then_some(egui::Key::Escape)?
        } else {
            // by the letter, not the place on the keyboard (layouts)
            let chars: *mut NSString = msg_send![event, charactersIgnoringModifiers];
            (!chars.is_null() && (*chars).to_string().eq_ignore_ascii_case("f")).then_some(egui::Key::F)?
        };
        Some((key, egui::Modifiers { shift, alt, ..Default::default() }))
    }

    unsafe fn install() {
        let (Some(center), Some(events)) = (AnyClass::get(c"NSNotificationCenter"), AnyClass::get(c"NSEvent")) else { return };
        let center: *mut AnyObject = msg_send![center, defaultCenter];
        if center.is_null() {
            return;
        }
        for (name, starts) in [
            ("NSWindowWillEnterFullScreenNotification", true),
            ("NSWindowWillExitFullScreenNotification", true),
            ("NSWindowDidEnterFullScreenNotification", false),
            ("NSWindowDidExitFullScreenNotification", false),
        ] {
            let name = NSString::from_str(name);
            let block = block2::RcBlock::new(move |note: NonNull<AnyObject>| {
                // the second window's own change of full screen is none of the full preview's
                let window: *mut AnyObject = unsafe { msg_send![note.as_ptr(), object] };
                if crate::second_window::is_open() && MAIN_WINDOW.get().is_some_and(|m| *m != window as usize) {
                    return;
                }
                *ANIMATING_SINCE.lock().unwrap_or_else(|e| e.into_inner()) = starts.then(Instant::now);
            });
            let _observer: *mut AnyObject = msg_send![center, addObserverForName: &*name, object: std::ptr::null::<AnyObject>(), queue: std::ptr::null::<AnyObject>(), usingBlock: &*block];
            std::mem::forget(block);
        }
        const KEY_DOWN: u64 = 1 << 10;
        let block = block2::RcBlock::new(move |event: *mut AnyObject| -> *mut AnyObject {
            if event.is_null() || !animating() {
                return event;
            }
            let Some(key) = (unsafe { preview_key(event) }) else { return event };
            let repeat: bool = unsafe { msg_send![event, isARepeat] };
            if !repeat {
                CAUGHT.lock().unwrap_or_else(|e| e.into_inner()).push(key);
                if let Some(ctx) = CTX.get() {
                    ctx.request_repaint();
                }
            }
            // taken: the system must not deliver it a second time
            std::ptr::null_mut()
        });
        let _monitor: *mut AnyObject = msg_send![events, addLocalMonitorForEventsMatchingMask: KEY_DOWN, handler: &*block];
        std::mem::forget(block);
    }
}
