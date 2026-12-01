//! Remembers the rest of the interface across restarts (1.7, user 29.11.2026: "the app should remember all positions
//! and states"): filmstrip, toolbar below the photo and top bar shown or hidden, the info bar's level (I), the lights
//! (L), the tool of the rail, the darkroom, and the window (size, place, maximised, full screen). One value
//! `interfaceState` in `settings.json`, written only when it changed and no mouse button is held, on a background
//! thread (as `panel_memory.rs`, which keeps the side panels, and `library_view_memory.rs`).
//!
//! Also the widths of the side panels (`panelWidths`, dragged at their grip, `panel_width.rs`).
//!
//! Also here: which sections of the panels are open (`sectionOpen`, written when one is opened or closed).
//!
//! Not remembered: the temporary states (full preview F, a narrow window's automatic collapse, zoom and the place in
//! a photo – a photo opens fitted). Off in unit tests (one shared settings file).

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::workspace::ToolTab;

pub const KEY: &str = "interfaceState";
pub const SECTIONS_KEY: &str = "sectionOpen";

/// The window as it was left: inner size, outer top-left, maximised, full screen (points).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Window {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub maximized: bool,
    pub fullscreen: bool,
}

/// The remembered state of the interface.
#[derive(Clone, PartialEq, Debug)]
pub struct State {
    pub filmstrip: bool,
    pub toolbar: bool,
    pub top_bar: bool,
    pub info_level: u8,
    pub info_level_before: u8,
    pub lights: u8,
    pub tool: ToolTab,
    pub darkroom: bool,
    pub window: Option<Window>,
    /// Widths of the side panels (`panel_width.rs`)
    pub panel_widths: crate::panel_width::Widths,
}

/// English key of a rail tool (stored).
pub fn tool_key(t: ToolTab) -> &'static str {
    match t {
        ToolTab::Info => "info",
        ToolTab::Edit => "edit",
        ToolTab::FilmLook => "filmLook",
        ToolTab::Crop => "crop",
        ToolTab::Masks => "masks",
        ToolTab::Retouch => "retouch",
        ToolTab::Presets => "presets",
        ToolTab::Sensor => "sensor",
        ToolTab::Versions => "versions",
        ToolTab::Merge => "merge",
    }
}

pub fn tool_from_key(k: &str) -> Option<ToolTab> {
    Some(match k {
        "info" => ToolTab::Info,
        "edit" => ToolTab::Edit,
        "filmLook" => ToolTab::FilmLook,
        "crop" => ToolTab::Crop,
        "masks" => ToolTab::Masks,
        "retouch" => ToolTab::Retouch,
        "presets" => ToolTab::Presets,
        "sensor" => ToolTab::Sensor,
        "versions" => ToolTab::Versions,
        "merge" => ToolTab::Merge,
        _ => return None,
    })
}

impl State {
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "filmstrip": self.filmstrip,
            "toolbar": self.toolbar,
            "topBar": self.top_bar,
            "infoLevel": self.info_level,
            "infoLevelBefore": self.info_level_before,
            "lights": self.lights,
            "tool": tool_key(self.tool),
            "darkroom": self.darkroom,
            "panelWidths": self.panel_widths.to_json(),
        });
        if let Some(w) = self.window {
            v["window"] = json!({ "x": w.x.round(), "y": w.y.round(), "width": w.w.round(), "height": w.h.round(), "maximized": w.maximized, "fullscreen": w.fullscreen });
        }
        v
    }

    /// Fills in what `v` holds; missing or broken parts keep the value of `self`.
    pub fn merged(&self, v: &Value) -> Self {
        let flag = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
        let small = |k: &str, max: u64, d: u8| v.get(k).and_then(Value::as_u64).map_or(d, |x| x.min(max) as u8);
        let window = v.get("window").and_then(|w| {
            let n = |k: &str| w.get(k).and_then(Value::as_f64).filter(|x| x.is_finite()).map(|x| x as f32);
            Some(Window {
                x: n("x")?,
                y: n("y")?,
                w: n("width")?,
                h: n("height")?,
                maximized: w.get("maximized").and_then(Value::as_bool).unwrap_or(false),
                fullscreen: w.get("fullscreen").and_then(Value::as_bool).unwrap_or(false),
            })
        });
        State {
            filmstrip: flag("filmstrip", self.filmstrip),
            toolbar: flag("toolbar", self.toolbar),
            top_bar: flag("topBar", self.top_bar),
            info_level: small("infoLevel", 3, self.info_level),
            info_level_before: small("infoLevelBefore", 3, self.info_level_before),
            lights: small("lights", 2, self.lights),
            tool: v.get("tool").and_then(Value::as_str).and_then(tool_from_key).unwrap_or(self.tool),
            darkroom: flag("darkroom", self.darkroom),
            window: window.or(self.window),
            panel_widths: v.get("panelWidths").map_or(self.panel_widths, crate::panel_width::Widths::from_json),
        }
    }
}

/// The remembered window, for the start (read before the window opens). `None`: nothing usable stored – the app
/// opens maximised as before. Sizes below the window's minimum or places far off any screen are not taken.
pub fn start_window() -> Option<Window> {
    if cfg!(test) {
        return None;
    }
    let base = State { filmstrip: true, toolbar: true, top_bar: true, info_level: 2, info_level_before: 0, lights: 0, tool: ToolTab::Info, darkroom: false, window: None, panel_widths: Default::default() };
    let w = base.merged(&library::settings::value(KEY)).window?;
    usable_window(w).then_some(w)
}

/// Can a stored window be used at the start (pure, tested)?
pub fn usable_window(w: Window) -> bool {
    w.w >= 900.0 && w.h >= 600.0 && w.w <= 20000.0 && w.h <= 20000.0 && w.x > -10000.0 && w.y > -10000.0 && w.x < 20000.0 && w.y < 20000.0
}

/// Latest value per key waiting to be written; the writer holds the lock while writing, so the last change always
/// wins (and a change of another key in the meantime is not lost).
static PENDING: Mutex<BTreeMap<&'static str, Value>> = Mutex::new(BTreeMap::new());

/// Writes `v` to `settings.json` on a helper thread (the interface never waits for the file).
pub(crate) fn save(key: &'static str, v: Value) {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).insert(key, v);
    std::thread::spawn(|| {
        let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        for (k, v) in std::mem::take(&mut *p) {
            library::settings::set(k, v);
        }
    });
}

/// The value of `key` as it will be stored: a change still waiting for [`save`], else `settings.json`. For
/// read-modify-write callers, so a change waiting to be written is not lost.
pub(crate) fn value(key: &'static str) -> Value {
    if let Some(v) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).get(key) {
        return v.clone();
    }
    library::settings::value(key)
}

/// Tool and darkroom to open once the single view is there (`workspace::restore_view`).
pub(crate) static RESTORE: Mutex<Option<(ToolTab, bool)>> = Mutex::new(None);

impl crate::App {
    fn interface_state(&self, ctx: &eframe::egui::Context) -> State {
        let window = ctx.input(|i| {
            let vp = i.viewport();
            let inner = vp.inner_rect?;
            let outer = vp.outer_rect.unwrap_or(inner);
            Some(Window { x: outer.min.x, y: outer.min.y, w: inner.width(), h: inner.height(), maximized: vp.maximized.unwrap_or(false), fullscreen: vp.fullscreen.unwrap_or(false) })
        });
        State {
            filmstrip: self.show_filmstrip,
            toolbar: self.show_toolbar,
            top_bar: self.show_top,
            info_level: self.info_level,
            info_level_before: self.info_level_before,
            lights: self.lights,
            tool: self.tool_tab,
            darkroom: self.tab == crate::Tab::Develop && self.darkroom.active,
            window,
            panel_widths: self.panel_widths,
        }
    }

    /// At startup: take the remembered interface (before the test hooks, which may override it).
    pub(crate) fn restore_interface(&mut self) {
        if cfg!(test) {
            return;
        }
        let base = State {
            filmstrip: self.show_filmstrip,
            toolbar: self.show_toolbar,
            top_bar: self.show_top,
            info_level: self.info_level,
            info_level_before: self.info_level_before,
            lights: self.lights,
            tool: self.tool_tab,
            darkroom: false,
            window: None,
            panel_widths: self.panel_widths,
        };
        let s = base.merged(&library::settings::value(KEY));
        self.show_filmstrip = s.filmstrip;
        self.show_toolbar = s.toolbar;
        self.show_top = s.top_bar;
        self.info_level = s.info_level;
        self.info_level_before = s.info_level_before;
        self.lights = s.lights;
        self.panel_widths = s.panel_widths;
        // the tool (and the darkroom) follow when the app starts in the single view (`workspace::restore_view`)
        *RESTORE.lock().unwrap_or_else(|e| e.into_inner()) = Some((s.tool, s.darkroom));
        self.interface_saved = Some(s);
    }

    /// Once per frame: write the interface when it changed (not during the full preview, not while the mouse is down).
    pub(crate) fn remember_interface(&mut self, ctx: &eframe::egui::Context) {
        if self.interface_saved.is_none() || self.preview_full.is_some() || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let mut s = self.interface_state(ctx);
        // the tool of the grid is always Info: only the single view's tool is kept
        if self.in_grid() {
            if let Some(old) = &self.interface_saved {
                s.tool = old.tool;
                s.darkroom = old.darkroom;
            }
        }
        // a maximised or full-screen window keeps the size and place it had before (where it goes back to)
        if let (Some(w), Some(old)) = (s.window.as_mut(), self.interface_saved.as_ref().and_then(|o| o.window)) {
            if w.maximized || w.fullscreen {
                (w.x, w.y, w.w, w.h) = (old.x, old.y, old.w, old.h);
            }
        }
        if self.interface_saved.as_ref() == Some(&s) {
            return;
        }
        save(KEY, s.to_json());
        self.interface_saved = Some(s);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Open and closed sections
// ---------------------------------------------------------------------------------------------------------------

static SECTIONS: Mutex<Option<BTreeMap<String, bool>>> = Mutex::new(None);

fn with_sections<R>(f: impl FnOnce(&mut BTreeMap<String, bool>) -> R) -> R {
    let mut g = SECTIONS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(|| {
        let v = if cfg!(test) { Value::Null } else { library::settings::value(SECTIONS_KEY) };
        v.as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect()).unwrap_or_default()
    });
    f(m)
}

/// Was section `key` (tray and English section key) left open (`Some(true)`) or closed?
pub fn section_open(key: &str) -> Option<bool> {
    with_sections(|m| m.get(key).copied())
}

/// Section `key` was opened or closed by the user: remembered for the next start.
pub fn set_section_open(key: &str, open: bool) {
    let v = with_sections(|m| {
        if m.get(key) == Some(&open) {
            return None;
        }
        m.insert(key.to_string(), open);
        Some(Value::Object(m.iter().map(|(k, v)| (k.clone(), Value::Bool(*v))).collect()))
    });
    if let Some(v) = v.filter(|_| !cfg!(test)) {
        save(SECTIONS_KEY, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: State = State { filmstrip: true, toolbar: true, top_bar: true, info_level: 2, info_level_before: 0, lights: 0, tool: ToolTab::Info, darkroom: false, window: None, panel_widths: crate::panel_width::Widths { left: 264.0, edit: 320.0, info: 300.0, film: 300.0, print: 300.0 } };

    #[test]
    fn interface_round_trip_through_settings_text() {
        let s = State {
            filmstrip: false,
            toolbar: false,
            top_bar: true,
            info_level: 3,
            info_level_before: 1,
            lights: 1,
            tool: ToolTab::FilmLook,
            darkroom: true,
            window: Some(Window { x: 120.0, y: 80.0, w: 1280.0, h: 800.0, maximized: false, fullscreen: false }),
            panel_widths: crate::panel_width::Widths { left: 300.0, edit: 380.0, info: 300.0, film: 280.0, print: 320.0 },
        };
        let text = serde_json::to_string_pretty(&json!({ KEY: s.to_json() })).unwrap();
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(BASE.merged(&back[KEY]), s);
        for t in [ToolTab::Info, ToolTab::Edit, ToolTab::FilmLook, ToolTab::Crop, ToolTab::Masks, ToolTab::Retouch, ToolTab::Presets, ToolTab::Sensor, ToolTab::Versions, ToolTab::Merge] {
            assert_eq!(tool_from_key(tool_key(t)), Some(t));
        }
    }

    #[test]
    fn interface_missing_or_broken_keeps_defaults() {
        assert_eq!(BASE.merged(&Value::Null), BASE);
        assert_eq!(BASE.merged(&json!({ "filmstrip": 1, "infoLevel": 9, "lights": "x", "tool": "nonsense", "window": { "x": 1 } })), State { info_level: 3, ..BASE });
    }

    #[test]
    fn only_sensible_windows_are_taken() {
        let w = Window { x: 100.0, y: 50.0, w: 1280.0, h: 800.0, maximized: false, fullscreen: false };
        assert!(usable_window(w));
        assert!(!usable_window(Window { w: 300.0, ..w }));
        assert!(!usable_window(Window { x: -50000.0, ..w }));
    }
}
