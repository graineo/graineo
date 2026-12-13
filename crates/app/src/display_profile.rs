//! Monitor profile on Windows and Linux: the last drawing step converts every pixel from sRGB into the profile of the
//! monitor the window is on (egui's shader, `Renderer::set_display_profile`, third_party/egui-wgpu). macOS does not
//! use this: the window server converts the sRGB-tagged layer itself (`display_color.rs`).
//!
//! Source of the profile, first match wins:
//! 1. the ICC file chosen in Settings → Interface (key `displayProfile`),
//! 2. the system's profile of the window's monitor: Windows via WCS/GDI (`GetICMProfileW` of the monitor's device),
//!    Linux X11 via the root window property `_ICC_PROFILE` (ICC Profiles in X specification), otherwise colord over
//!    D-Bus (Wayland and X11 without the property),
//! 3. none: sRGB, the step is off.
//!
//! A worker thread looks the profile up every [`POLL`] and right away when the window moves to another monitor
//! (Windows; the monitor key comes from the UI thread), so a slow D-Bus answer never stalls a frame. A monitor profile
//! that cannot be read (LUT-only, broken) counts as none and is logged once.
//!
//! The browser has no monitor profiles to read and no threads for the worker: the page stays sRGB (the browser
//! converts itself).

#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
pub use imp::*;

/// Where the profile in use comes from (shown in the settings).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Source {
    /// no profile found or the found one is unusable: sRGB
    #[default]
    None,
    /// the system's profile of the monitor (file name or description)
    System(String),
    /// the file chosen in the settings
    File(String),
}

/// Settings key of a chosen ICC file (path; empty or missing = system profile).
pub const SETTING: &str = "displayProfile";

/// The ICC file chosen in the settings, if any.
pub fn chosen_file() -> Option<std::path::PathBuf> {
    let v = library::settings::value(SETTING);
    v.as_str().filter(|s| !s.is_empty()).map(std::path::PathBuf::from)
}

pub fn set_chosen_file(path: Option<&std::path::Path>) {
    library::settings::set(SETTING, serde_json::json!(path.map(|p| p.display().to_string()).unwrap_or_default()));
}

#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
mod imp {
    use super::Source;
    use graineo_color::display::DisplayTransform;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    pub(super) const POLL: Duration = Duration::from_secs(2);

    /// monitor key from the UI thread (Windows: HMONITOR; 0 = unknown)
    static MONITOR: AtomicU64 = AtomicU64::new(0);
    /// result of the worker: source and the uniform for egui's shader
    static RESULT: Mutex<Option<(Source, [f32; graineo_color::display::UNIFORM_LEN])>> = Mutex::new(None);
    static WAKE: OnceLock<std::sync::mpsc::Sender<()>> = OnceLock::new();

    /// Source of the profile in use (settings).
    pub fn source() -> Source {
        RESULT.lock().ok().and_then(|r| r.as_ref().map(|(s, _)| s.clone())).unwrap_or_default()
    }

    /// Looks again now (after choosing a file in the settings).
    pub fn refresh() {
        if let Some(w) = WAKE.get() {
            let _ = w.send(());
        }
    }

    /// Every frame: tells the worker the window's monitor, hands a new uniform to egui's shader.
    pub fn apply(frame: &eframe::Frame) {
        let key = super::platform::monitor_key(frame);
        if MONITOR.swap(key, Ordering::Relaxed) != key {
            refresh();
        }
        WAKE.get_or_init(start);
        let fresh = RESULT.lock().ok().and_then(|mut r| r.as_mut().map(|(_, u)| std::mem::replace(u, [f32::NAN; graineo_color::display::UNIFORM_LEN])));
        if let Some(u) = fresh.filter(|u| !u[0].is_nan()) {
            crate::photo_display::set_display_profile(u);
        }
    }

    fn start() -> std::sync::mpsc::Sender<()> {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let _ = std::thread::Builder::new().name("display-profile".into()).spawn(move || {
            let mut last: Option<(Source, Vec<u8>)> = None;
            loop {
                let (source, icc) = lookup(MONITOR.load(Ordering::Relaxed));
                let changed = last.as_ref().is_none_or(|(s, b)| *s != source || *b != icc);
                if changed {
                    let transform = if icc.is_empty() {
                        Ok(DisplayTransform::identity())
                    } else {
                        DisplayTransform::from_icc(&icc)
                    };
                    let (shown, t) = match transform {
                        Ok(t) => (source.clone(), t),
                        Err(e) => {
                            crate::log(&format!("display profile {source:?} not usable ({e}), sRGB"));
                            (Source::None, DisplayTransform::identity())
                        }
                    };
                    crate::log(&format!("display profile: {shown:?}{}", if t.is_identity() { " (same as sRGB, off)" } else { "" }));
                    if let Ok(mut r) = RESULT.lock() {
                        *r = Some((shown, t.uniform()));
                    }
                    last = Some((source, icc));
                }
                if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) = rx.recv_timeout(POLL) {
                    break;
                }
                while rx.try_recv().is_ok() {}
            }
        });
        tx
    }

    /// The profile to use: chosen file, else the monitor's, else none (empty bytes).
    fn lookup(monitor: u64) -> (Source, Vec<u8>) {
        if super::off() {
            return (Source::None, Vec::new());
        }
        if let Some(p) = super::chosen_file() {
            match std::fs::read(&p) {
                Ok(b) => return (Source::File(p.display().to_string()), b),
                Err(e) => crate::log(&format!("display profile file {}: {e}", p.display())),
            }
        }
        match super::platform::system_profile(monitor) {
            Some((name, b)) if !b.is_empty() => (Source::System(name), b),
            _ => (Source::None, Vec::new()),
        }
    }
}

/// `GRAINEO_DISPLAY=native`: no colour management (measurements).
#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
fn off() -> bool {
    engine::env::var("GRAINEO_DISPLAY").as_deref() == Ok("native")
}

#[cfg(windows)]
mod platform {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Gdi::{CreateDCW, DeleteDC, GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::ColorSystem::GetICMProfileW;

    /// HMONITOR of the window (0 = unknown).
    pub fn monitor_key(frame: &eframe::Frame) -> u64 {
        let Ok(h) = frame.window_handle() else { return 0 };
        let RawWindowHandle::Win32(w) = h.as_raw() else { return 0 };
        // SAFETY: valid HWND from winit; MonitorFromWindow only reads it.
        unsafe { MonitorFromWindow(w.hwnd.get() as _, MONITOR_DEFAULTTONEAREST) as u64 }
    }

    /// Profile of the monitor's display device (WCS default profile through GDI), file name and bytes.
    pub fn system_profile(monitor: u64) -> Option<(String, Vec<u8>)> {
        if monitor == 0 {
            return None;
        }
        // SAFETY: plain Win32 calls with buffers sized as documented; the DC is deleted again.
        let path = unsafe {
            let mut info: MONITORINFOEXW = std::mem::zeroed();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(monitor as HMONITOR, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) == 0 {
                return None;
            }
            let hdc = CreateDCW(info.szDevice.as_ptr(), info.szDevice.as_ptr(), std::ptr::null(), std::ptr::null());
            if hdc.is_null() {
                return None;
            }
            let mut buf = [0u16; 520];
            let mut len = buf.len() as u32;
            let ok = GetICMProfileW(hdc, &mut len, buf.as_mut_ptr());
            DeleteDC(hdc);
            if ok == 0 {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            std::path::PathBuf::from(String::from_utf16_lossy(&buf[..end]))
        };
        let bytes = std::fs::read(&path).ok()?;
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        Some((name, bytes))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    /// No per-monitor key on Linux: the worker polls.
    pub fn monitor_key(_frame: &eframe::Frame) -> u64 {
        0
    }

    pub fn system_profile(_monitor: u64) -> Option<(String, Vec<u8>)> {
        x11_root_profile().or_else(colord_profile)
    }

    /// X11: `_ICC_PROFILE` on the root window of the default screen (set by colord, xiccd, dispwin …).
    fn x11_root_profile() -> Option<(String, Vec<u8>)> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
        std::env::var_os("DISPLAY")?;
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        let atom = conn.intern_atom(true, b"_ICC_PROFILE").ok()?.reply().ok()?.atom;
        if atom == 0 {
            return None;
        }
        let reply = conn.get_property(false, root, atom, AtomEnum::ANY, 0, 16 * 1024 * 1024 / 4).ok()?.reply().ok()?;
        (!reply.value.is_empty()).then(|| ("X11 _ICC_PROFILE".to_string(), reply.value))
    }

    /// colord (D-Bus, system bus): default profile of the first display device.
    fn colord_profile() -> Option<(String, Vec<u8>)> {
        use zbus::zvariant::OwnedObjectPath;
        let bus = zbus::blocking::Connection::system().ok()?;
        let cm = zbus::blocking::Proxy::new(&bus, "org.freedesktop.ColorManager", "/org/freedesktop/ColorManager", "org.freedesktop.ColorManager").ok()?;
        let devices: Vec<OwnedObjectPath> = cm.call("GetDevicesByKind", &("display",)).ok()?;
        for d in devices {
            let dev = zbus::blocking::Proxy::new(&bus, "org.freedesktop.ColorManager", d, "org.freedesktop.ColorManager.Device").ok()?;
            let profiles: Vec<OwnedObjectPath> = dev.get_property("Profiles").ok()?;
            let Some(first) = profiles.into_iter().next() else { continue };
            let prof = zbus::blocking::Proxy::new(&bus, "org.freedesktop.ColorManager", first, "org.freedesktop.ColorManager.Profile").ok()?;
            let file: String = prof.get_property("Filename").ok()?;
            if let Ok(bytes) = std::fs::read(&file) {
                let name = std::path::Path::new(&file).file_name().map_or(file.clone(), |n| n.to_string_lossy().into_owned());
                return Some((name, bytes));
            }
        }
        None
    }
}
