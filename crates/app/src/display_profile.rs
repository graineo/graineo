//! Monitor profile on Windows and Linux: the last drawing step converts every pixel from sRGB into the profile of the
//! monitor the window is on (egui's shader, `Renderer::set_display_profile`, third_party/egui-wgpu). macOS does not
//! use this: the window server converts the sRGB-tagged layer itself (`display_color.rs`). The main window and the
//! second one (`second_window.rs`) each have their own profile, set at the start of each of their passes.
//!
//! Source of the profile, first match wins:
//! 1. the ICC file chosen in Settings → Interface (key `displayProfile`), for the monitor the main window is on,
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

#[cfg(not(target_family = "wasm"))]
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

#[cfg(not(target_family = "wasm"))]
mod imp {
    use super::Source;
    use crate::native_window::Which;
    use graineo_color::display::{DisplayTransform, UNIFORM_LEN};
    use std::sync::{Mutex, MutexGuard, OnceLock};
    use std::time::Duration;

    pub(super) const POLL: Duration = Duration::from_secs(2);

    /// The profile a window is drawn in.
    struct Found {
        #[cfg_attr(target_os = "macos", allow(dead_code))]
        source: Source,
        uniform: [f32; UNIFORM_LEN],
        /// number of this result, over both windows
        serial: u64,
    }

    #[derive(Default)]
    struct Slot {
        /// monitor key from the UI thread (Windows: HMONITOR; 0 = unknown); `None`: no such window
        monitor: Option<u64>,
        found: Option<Found>,
    }

    /// Both windows ([`Which`] as index) and the result egui's shader has now. The shader is the same for both, so each
    /// window hands over its own before it is drawn.
    struct Table {
        slots: [Slot; 2],
        serial: u64,
        in_shader: u64,
    }

    static TABLE: Mutex<Table> = Mutex::new(Table { slots: [Slot { monitor: None, found: None }, Slot { monitor: None, found: None }], serial: 0, in_shader: 0 });
    static WAKE: OnceLock<std::sync::mpsc::Sender<()>> = OnceLock::new();

    fn table() -> MutexGuard<'static, Table> {
        TABLE.lock().unwrap_or_else(|e| e.into_inner())
    }

    impl Table {
        /// The uniform egui's shader needs before `which` is drawn, unless it has it already. A window whose monitor is
        /// not looked up yet is drawn like the main window.
        fn hand_over(&mut self, which: Which) -> Option<[f32; UNIFORM_LEN]> {
            let found = self.slots[which as usize].found.as_ref().or(self.slots[Which::Main as usize].found.as_ref())?;
            (self.in_shader != found.serial).then(|| {
                self.in_shader = found.serial;
                found.uniform
            })
        }

        fn store(&mut self, which: Which, source: Source, uniform: [f32; UNIFORM_LEN]) {
            self.serial += 1;
            // (a window closed in the meantime keeps nothing)
            if self.slots[which as usize].monitor.is_some() {
                self.slots[which as usize].found = Some(Found { source, uniform, serial: self.serial });
            }
        }
    }

    /// Source of the profile in use (settings): the main window's.
    #[cfg(not(target_os = "macos"))]
    pub fn source() -> Source {
        table().slots[Which::Main as usize].found.as_ref().map(|f| f.source.clone()).unwrap_or_default()
    }

    /// Looks again now (after choosing a file in the settings).
    pub fn refresh() {
        if let Some(w) = WAKE.get() {
            let _ = w.send(());
        }
    }

    /// Every pass of a window: tells the worker its monitor, hands its uniform to egui's shader.
    pub fn apply(which: Which) {
        // macOS converts itself; only the test hook uses the shader there
        if cfg!(target_os = "macos") && !super::test_profiles() {
            return;
        }
        let key = which.window().map_or(0, |w| super::platform::monitor_key(&w));
        let mut t = table();
        let moved = t.slots[which as usize].monitor.replace(key) != Some(key);
        let uniform = t.hand_over(which);
        drop(t);
        if moved {
            refresh();
        }
        WAKE.get_or_init(start);
        if let Some(u) = uniform {
            crate::photo_display::set_display_profile(u);
        }
    }

    /// The second window is gone.
    pub fn closed() {
        table().slots[Which::Second as usize] = Slot::default();
    }

    fn start() -> std::sync::mpsc::Sender<()> {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let _ = std::thread::Builder::new().name("display-profile".into()).spawn(move || {
            let mut last: [Option<(Source, Vec<u8>)>; 2] = [None, None];
            loop {
                let monitors = table().slots.each_ref().map(|s| s.monitor);
                let mut main = None;
                for which in [Which::Main, Which::Second] {
                    let i = which as usize;
                    let Some(monitor) = monitors[i] else {
                        last[i] = None;
                        continue;
                    };
                    let same = monitors[Which::Main as usize] == Some(monitor);
                    let (source, icc) = match (which, &main) {
                        (Which::Second, Some(m)) if same && !super::test_profiles() => Clone::clone(m),
                        _ => lookup(which, monitor, same),
                    };
                    if last[i].as_ref().is_none_or(|(s, b)| *s != source || *b != icc) {
                        let (shown, t) = transform(&source, &icc);
                        let name = if which == Which::Second { "display profile of the second window" } else { "display profile" };
                        crate::log(&format!("{name}: {shown:?}{}", if t.is_identity() { " (same as sRGB, off)" } else { "" }));
                        table().store(which, shown, t.uniform());
                        last[i] = Some((source.clone(), icc.clone()));
                        // the second window draws only when something changes
                        if let Some(ctx) = crate::ui_watchdog::ui_ctx().filter(|_| crate::second_window::is_open()) {
                            ctx.request_repaint_of(crate::second_window::viewport_id());
                        }
                    }
                    if which == Which::Main {
                        main = Some((source, icc));
                    }
                }
                if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) = rx.recv_timeout(POLL) {
                    break;
                }
                while rx.try_recv().is_ok() {}
            }
        });
        tx
    }

    /// An unusable profile counts as none.
    fn transform(source: &Source, icc: &[u8]) -> (Source, DisplayTransform) {
        let t = if icc.is_empty() { Ok(DisplayTransform::identity()) } else { DisplayTransform::from_icc(icc) };
        match t {
            Ok(t) => (source.clone(), t),
            Err(e) => {
                crate::log(&format!("display profile {source:?} not usable ({e}), sRGB"));
                (Source::None, DisplayTransform::identity())
            }
        }
    }

    /// The profile to use: chosen file, else the monitor's, else none (empty bytes). `main_monitor`: the monitor the main
    /// window is on; the chosen file is about that one.
    fn lookup(which: Which, monitor: u64, main_monitor: bool) -> (Source, Vec<u8>) {
        if super::off() {
            return (Source::None, Vec::new());
        }
        if let Some(found) = super::test_profile(which) {
            return found;
        }
        if let Some(p) = super::chosen_file().filter(|_| main_monitor) {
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

    #[cfg(test)]
    mod tests {
        use super::*;

        fn table() -> Table {
            Table { slots: [Slot { monitor: Some(1), found: None }, Slot { monitor: Some(2), found: None }], serial: 0, in_shader: 0 }
        }

        #[test]
        fn each_window_is_drawn_in_its_own_profile() {
            let (a, b) = ([1.0; UNIFORM_LEN], [2.0; UNIFORM_LEN]);
            let mut t = table();
            assert_eq!(t.hand_over(Which::Main), None, "nothing found yet: sRGB");
            t.store(Which::Main, Source::None, a);
            assert_eq!(t.hand_over(Which::Main), Some(a));
            // alone the main window hands it over once
            assert_eq!(t.hand_over(Which::Main), None);
            // the second one's is not known yet
            assert_eq!(t.hand_over(Which::Second), None);
            t.store(Which::Second, Source::None, b);
            for _ in 0..3 {
                assert_eq!(t.hand_over(Which::Second), Some(b));
                assert_eq!(t.hand_over(Which::Second), None);
                assert_eq!(t.hand_over(Which::Main), Some(a));
            }
        }

        #[test]
        fn a_closed_window_keeps_no_profile() {
            let mut t = table();
            t.slots[1] = Slot::default();
            t.store(Which::Second, Source::None, [2.0; UNIFORM_LEN]);
            assert!(t.slots[1].found.is_none());
        }
    }
}

/// `GRAINEO_DISPLAY=native`: no colour management (measurements).
#[cfg(not(target_family = "wasm"))]
fn off() -> bool {
    engine::env::var("GRAINEO_DISPLAY").as_deref() == Ok("native")
}

/// Test hook `GRAINEO_DISPLAY_PROFILES="<main.icc>[,<second.icc>]"` (with `GRAINEO_DATA_DIR`): the profiles of the
/// monitors the main and the second window are on, also on macOS (which then converts once more itself: for screenshots,
/// not for the eye).
#[cfg(not(target_family = "wasm"))]
fn test_files() -> &'static [std::path::PathBuf] {
    static FILES: std::sync::OnceLock<Vec<std::path::PathBuf>> = std::sync::OnceLock::new();
    FILES.get_or_init(|| {
        let v = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_DISPLAY_PROFILES").ok()).unwrap_or_default();
        v.split(',').filter(|p| !p.is_empty()).map(Into::into).collect()
    })
}

#[cfg(not(target_family = "wasm"))]
fn test_profiles() -> bool {
    !test_files().is_empty()
}

#[cfg(not(target_family = "wasm"))]
fn test_profile(which: crate::native_window::Which) -> Option<(Source, Vec<u8>)> {
    let file = test_files().get(which as usize).or(test_files().first())?;
    Some((Source::System(file.display().to_string()), std::fs::read(file).unwrap_or_default()))
}

/// macOS converts the tagged layer itself.
#[cfg(target_os = "macos")]
mod platform {
    pub fn monitor_key(_window: &winit::window::Window) -> u64 {
        0
    }

    pub fn system_profile(_monitor: u64) -> Option<(String, Vec<u8>)> {
        None
    }
}

#[cfg(windows)]
mod platform {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Gdi::{CreateDCW, DeleteDC, GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::ColorSystem::GetICMProfileW;

    /// HMONITOR of the window (0 = unknown).
    pub fn monitor_key(window: &winit::window::Window) -> u64 {
        let Ok(h) = window.window_handle() else { return 0 };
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
    pub fn monitor_key(_window: &winit::window::Window) -> u64 {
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
