//! The screens of the computer, for the slideshow on a second screen (`slideshow.rs`, `slideshow_external.rs`).
//!
//! egui offers no list of monitors, so macOS asks AppKit (`NSScreen`, the screen is known by its display number; AirPlay
//! displays and a Mac used as a "separate display" show up there too) and Windows/Linux winit (the screen is known by
//! the name of its output).
//!
//! The desktop is measured in points on macOS and in pixels elsewhere ([`desktop`]); a [`Screen`] of [`others`] is
//! in the points of the main window ([`unit`]), as window options want it.
//!
//! Test switch (with `GRAINEO_DATA_DIR`): `GRAINEO_FAKE_SCREEN="x,y,w,h"` adds a second screen at this place (units of
//! the desktop, top-left origin), so the window can be tried on a one-screen machine; `GRAINEO_FAKE_SCREEN_GONE=<s>` and
//! `GRAINEO_FAKE_SCREEN_BACK=<s>` unplug it and plug it in again.

use eframe::egui::{self, Pos2, Rect, Vec2};

/// Identity of the test screen (no real display has it).
pub const FAKE_ID: u32 = u32::MAX;

/// One screen: its id (the display number AppKit gives it, stays while it is plugged in), the name for the screen
/// (two equal names become "Name (2)") and the frame, origin at the top left of the main screen, y down.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub id: u32,
    pub name: String,
    pub rect: Rect,
}

impl Screen {
    /// Only a real display can go full screen: the test screen is just a rectangle on the machine's own screen.
    pub fn is_real(&self) -> bool {
        self.id != FAKE_ID
    }

    fn in_points(self, unit: f32) -> Screen {
        Screen { rect: self.rect / unit, ..self }
    }
}

/// The screens the show can go to: all except the one the main window is on, as far as they can be told. Must run
/// on the main thread.
pub fn others(ctx: &egui::Context) -> Vec<Screen> {
    let unit = unit(ctx);
    let mut out = others_of(&all(), main_window_center(ctx));
    out.extend(fake_screen());
    out.into_iter().map(|s| s.in_points(unit)).collect()
}

/// Every screen in units of the desktop, the test screen last.
pub fn desktop() -> Vec<Screen> {
    let mut out = all();
    out.extend(fake_screen());
    out
}

/// The screen of the main window.
pub fn main_screen(ctx: &egui::Context) -> Option<u32> {
    let all = all();
    main_of(&all, main_window_center(ctx)).map(|i| all[i].id)
}

/// Units of the desktop per point of the main window.
pub fn unit(ctx: &egui::Context) -> f32 {
    if cfg!(target_os = "macos") { ctx.zoom_factor() } else { ctx.input_for(egui::ViewportId::ROOT, |i| i.pixels_per_point()) }
}

/// The screens except the one holding `main_center` (the middle of the main window).
pub fn others_of(all: &[Screen], main_center: Option<Pos2>) -> Vec<Screen> {
    let main = main_of(all, main_center);
    all.iter().enumerate().filter(|(i, _)| Some(*i) != main).map(|(_, s)| s.clone()).collect()
}

/// Which one holds `center`; without a position, or when it lies on no screen, the first (the one with the menu bar)
/// counts as the main one.
fn main_of(all: &[Screen], center: Option<Pos2>) -> Option<usize> {
    center.and_then(|c| all.iter().position(|s| s.rect.contains(c))).or((!all.is_empty()).then_some(0))
}

/// "Name", "Name (2)", "Name (3)": equal names told apart, in the order of the list.
pub fn unique_names(names: &[String]) -> Vec<String> {
    let mut seen: Vec<(&str, usize)> = Vec::new();
    names
        .iter()
        .map(|n| match seen.iter_mut().find(|(s, _)| *s == n.as_str()) {
            Some((_, c)) => {
                *c += 1;
                format!("{n} ({c})")
            }
            None => {
                seen.push((n.as_str(), 1));
                n.clone()
            }
        })
        .collect()
}

/// Where the main window is (its middle on the desktop).
fn main_window_center(ctx: &egui::Context) -> Option<Pos2> {
    let known = ctx.input(|i| i.raw.viewports.get(&egui::ViewportId::ROOT).and_then(|v| v.outer_rect)).map(|r| (r.center().to_vec2() * unit(ctx)).to_pos2());
    // Wayland tells no window where it is, only on which screen
    #[cfg(not(any(target_os = "macos", target_family = "wasm")))]
    let known = known.or_else(|| crate::native_window::Which::Main.frame().map(|r| r.center()));
    known
}

/// Every screen of the machine (real ones), the main screen first.
fn all() -> Vec<Screen> {
    let mut list = platform_list();
    let names = unique_names(&list.iter().map(|s| s.name.clone()).collect::<Vec<_>>());
    for (s, n) in list.iter_mut().zip(names) {
        s.name = n;
    }
    list
}

/// Does this run have the test screen (perhaps unplugged right now)?
pub(crate) fn fake_configured() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_FAKE_SCREEN").is_some()
}

/// `GRAINEO_FAKE_SCREEN="x,y,w,h"`, only with an own data folder; `GRAINEO_FAKE_SCREEN_GONE=<s>` takes it away s
/// seconds after the first look (a cable pulled during the show), `GRAINEO_FAKE_SCREEN_BACK=<s>` brings it back.
pub(crate) fn fake_screen() -> Option<Screen> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let v = engine::env::var("GRAINEO_FAKE_SCREEN").ok()?;
    let seconds = |name: &str| engine::env::var(name).ok().and_then(|g| g.trim().parse::<f64>().ok());
    if let Some(after) = seconds("GRAINEO_FAKE_SCREEN_GONE") {
        static FIRST: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();
        let now = FIRST.get_or_init(sysdirs::clock::Instant::now).elapsed().as_secs_f64();
        if now >= after && seconds("GRAINEO_FAKE_SCREEN_BACK").is_none_or(|back| now < back) {
            return None;
        }
    }
    parse_rect(&v).map(|rect| Screen { id: FAKE_ID, name: "Test".to_owned(), rect })
}

/// "x,y,w,h" to a rectangle; `None` unless four numbers and a positive size.
pub fn parse_rect(text: &str) -> Option<Rect> {
    let n: Vec<f32> = text.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    (n.len() == 4 && n[2] > 0.0 && n[3] > 0.0).then(|| Rect::from_min_size(Pos2::new(n[0], n[1]), Vec2::new(n[2], n[3])))
}

/// The screen with this id among the others (the menu's choice by name goes through [`find_named`]).
pub fn find(ctx: &egui::Context, id: u32) -> Option<Screen> {
    others(ctx).into_iter().find(|s| s.id == id)
}

/// The screen by its shown name (test hooks).
pub fn find_named(ctx: &egui::Context, name: &str) -> Option<Screen> {
    others(ctx).into_iter().find(|s| s.name == name)
}

/// The screen still there, wherever the main window is now (it can be unplugged while the show runs).
pub fn still_there(ctx: &egui::Context, id: u32) -> Option<Screen> {
    desktop().into_iter().find(|s| s.id == id).map(|s| s.in_points(unit(ctx)))
}

/// Window options for a borderless window covering `screen` (one of [`others`]).
pub fn cover(screen: &Screen) -> egui::ViewportBuilder {
    let b = egui::ViewportBuilder::default().with_title("graineo").with_decorations(false).with_taskbar(false).with_position(screen.rect.min).with_inner_size(screen.rect.size());
    if screen.is_real() {
        b
    } else {
        // the test screen lies on the machine's own screen: below everything, never taking the focus
        b.with_window_level(egui::WindowLevel::AlwaysOnBottom).with_active(false)
    }
}

#[cfg(target_os = "macos")]
fn platform_list() -> Vec<Screen> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_core_foundation::CGRect;
    use objc2_foundation::NSString;
    let Some(class) = AnyClass::get(c"NSScreen") else { return Vec::new() };
    // SAFETY: called on the main thread (the UI pass); NSScreen's class methods, frames and names are plain reads
    unsafe {
        let screens: *mut AnyObject = msg_send![class, screens];
        if screens.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![screens, count];
        if count == 0 {
            return Vec::new();
        }
        let first: *mut AnyObject = msg_send![screens, objectAtIndex: 0usize];
        let first_frame: CGRect = msg_send![first, frame];
        let main_h = first_frame.size.height;
        let mut out = Vec::new();
        for i in 0..count {
            let s: *mut AnyObject = msg_send![screens, objectAtIndex: i];
            if s.is_null() {
                continue;
            }
            let f: CGRect = msg_send![s, frame];
            let name: *mut NSString = msg_send![s, localizedName];
            let name = if name.is_null() { format!("{}", i + 1) } else { (*name).to_string() };
            let desc: *mut AnyObject = msg_send![s, deviceDescription];
            let key = NSString::from_str("NSScreenNumber");
            let number: *mut AnyObject = if desc.is_null() { std::ptr::null_mut() } else { msg_send![desc, objectForKey: &*key] };
            let id: u32 = if number.is_null() { 1 + i as u32 } else { msg_send![number, unsignedIntValue] };
            let top = main_h - (f.origin.y + f.size.height);
            out.push(Screen { id, name, rect: Rect::from_min_size(Pos2::new(f.origin.x as f32, top as f32), Vec2::new(f.size.width as f32, f.size.height as f32)) });
        }
        out
    }
}

/// winit's list (Windows, X11, Wayland), the primary screen first; in the frame of the main window's event loop only.
#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
fn platform_list() -> Vec<Screen> {
    let Some(window) = crate::native_window::Which::Main.window() else { return Vec::new() };
    let primary = window.primary_monitor();
    let mut list: Vec<_> = window.available_monitors().collect();
    list.sort_by_key(|m| Some(m) != primary.as_ref());
    list.iter()
        .enumerate()
        .map(|(i, m)| {
            let output = m.name().unwrap_or_default();
            let name = Some(friendly_name(&output).unwrap_or_else(|| output.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{}", i + 1));
            Screen { id: monitor_id(m), name, rect: crate::native_window::monitor_rect(m) }
        })
        .collect()
}

/// Identity of a monitor of winit: its output (`\\\\.\\DISPLAY2`, `HDMI-1`), without a name its place.
#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
pub(crate) fn monitor_id(m: &winit::monitor::MonitorHandle) -> u32 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match m.name() {
        Some(n) => n.hash(&mut h),
        None => (m.position().x, m.position().y).hash(&mut h),
    }
    (h.finish() as u32).min(FAKE_ID - 1)
}

/// The name on the monitor's case ("DELL U2723QE") for a Windows output.
#[cfg(windows)]
fn friendly_name(output: &str) -> Option<String> {
    use windows_sys::Win32::Devices::Display::*;
    let text = |t: &[u16]| String::from_utf16_lossy(&t[..t.iter().position(|c| *c == 0).unwrap_or(t.len())]);
    // SAFETY: plain queries; the arrays are as long as Windows asked for, each header names its own size and kind
    unsafe {
        let (mut paths, mut modes) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != 0 {
            return None;
        }
        let mut path: Vec<DISPLAYCONFIG_PATH_INFO> = vec![std::mem::zeroed(); paths as usize];
        let mut mode: Vec<DISPLAYCONFIG_MODE_INFO> = vec![std::mem::zeroed(); modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), std::ptr::null_mut()) != 0 {
            return None;
        }
        path.iter().take(paths as usize).find_map(|p| {
            let mut source: DISPLAYCONFIG_SOURCE_DEVICE_NAME = std::mem::zeroed();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = std::mem::size_of_val(&source) as u32;
            source.header.adapterId = p.sourceInfo.adapterId;
            source.header.id = p.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 || text(&source.viewGdiDeviceName) != output {
                return None;
            }
            let mut target: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
            target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size = std::mem::size_of_val(&target) as u32;
            target.header.adapterId = p.targetInfo.adapterId;
            target.header.id = p.targetInfo.id;
            (DisplayConfigGetDeviceInfo(&mut target.header) == 0).then(|| text(&target.monitorFriendlyDeviceName)).filter(|n| !n.is_empty())
        })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn friendly_name(_output: &str) -> Option<String> {
    None
}

#[cfg(target_family = "wasm")]
fn platform_list() -> Vec<Screen> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_parse_only_when_complete() {
        assert_eq!(parse_rect("10, 20, 300,200"), Some(Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(300.0, 200.0))));
        assert_eq!(parse_rect("1,2,3"), None);
        assert_eq!(parse_rect("0,0,0,5"), None);
    }

    fn screen(id: u32, name: &str, x: f32, w: f32) -> Screen {
        Screen { id, name: name.to_owned(), rect: Rect::from_min_size(Pos2::new(x, 0.0), Vec2::new(w, 1000.0)) }
    }

    #[test]
    fn the_others_are_all_but_the_screen_of_the_main_window() {
        let all = [screen(1, "Built-in", 0.0, 1500.0), screen(2, "TV", 1500.0, 1920.0), screen(3, "Monitor", 3420.0, 2560.0)];
        // main window on the menu-bar screen
        let o = others_of(&all, Some(Pos2::new(700.0, 500.0)));
        assert_eq!(o.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2, 3]);
        // dragged to the monitor: the built-in screen is another one now
        let o = others_of(&all, Some(Pos2::new(4000.0, 500.0)));
        assert_eq!(o.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1, 2]);
        // no position, or off every screen: the first counts as main
        assert_eq!(others_of(&all, None).len(), 2);
        assert_eq!(others_of(&all, Some(Pos2::new(-9000.0, 0.0)))[0].id, 2);
        assert!(others_of(&all[..1], None).is_empty());
        assert!(others_of(&[], None).is_empty());
    }

    #[test]
    fn equal_names_are_told_apart() {
        let n: Vec<String> = ["Built-in", "DELL", "DELL", "DELL", "TV"].iter().map(|s| s.to_string()).collect();
        assert_eq!(unique_names(&n), vec!["Built-in", "DELL", "DELL (2)", "DELL (3)", "TV"]);
    }

    #[test]
    fn only_real_screens_go_full_screen() {
        assert!(screen(7, "x", 0.0, 10.0).is_real());
        assert!(!screen(FAKE_ID, "Test", 0.0, 10.0).is_real());
    }
}
