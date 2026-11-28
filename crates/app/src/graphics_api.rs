//! Graphics interface of the window and the computing devices on Windows (Vulkan, Direct3D 12, OpenGL), and the
//! automatic fallback when the graphics driver fails.
//!
//! Forum report (Windows, GeForce GTX 1050 with 2 GB, NVIDIA driver from 2022, Vulkan): several starts in a row ended
//! without any trace in the logs right after the start, before the window drew its first picture (a crash inside the
//! graphics driver ends the process without a Rust panic), and a running session ended with a lost device.
//!
//! **Setting** `graphicsApi` (Einstellungen → Entwickeln → Leistung → Grafikschnittstelle, Windows only): `auto`
//! (default), `vulkan`, `dx12`, `gl`. The choice goes to wgpu as `WGPU_BACKEND` before anything creates a GPU
//! instance, so the window (egui-wgpu) and every computing device (develop, rawdev, masks, film) use the same one.
//!
//! **Automatic fallback** (only `auto`): every start leaves `window-starting.json` until the window has drawn with
//! its device (`window_ready`). Is the marker still there at the next start, that start died inside the graphics
//! driver; a lost window device counts the same. Then the next start takes the next interface of
//! [`FALLBACK`] (wgpu's own choice → Direct3D 12 → OpenGL), remembered in `graphicsApiAuto`, and says so once.

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;

const MARKER: &str = "window-starting.json";

/// Interfaces of the automatic mode, in order: `""` = wgpu's own choice (Vulkan first on Windows).
const FALLBACK: [&str; 3] = ["", "dx12", "gl"];

/// Choices of the setting (key, label).
pub const CHOICES: [(&str, &str); 4] = [("auto", "Automatisch"), ("vulkan", "Vulkan"), ("dx12", "Direct3D 12"), ("gl", "OpenGL")];

/// The automatic mode moved on at this start (notice due).
static NOTICE: AtomicBool = AtomicBool::new(false);

/// Only Windows has more than one interface worth choosing (macOS: Metal; Linux: Vulkan, OpenGL as wgpu decides).
const ACTIVE: bool = cfg!(windows);

/// Setting "Grafikschnittstelle" (`auto` when unset or unknown).
pub fn setting() -> String {
    let v = library::settings::value("graphicsApi").as_str().unwrap_or("auto").to_string();
    if CHOICES.iter().any(|(k, _)| *k == v) {
        v
    } else {
        "auto".into()
    }
}

/// The interface of the automatic mode reached so far (`""` = wgpu's own choice).
fn auto_step() -> &'static str {
    let v = library::settings::value("graphicsApiAuto");
    FALLBACK.iter().copied().find(|f| Some(*f) == v.as_str()).unwrap_or("")
}

/// Next interface after `current` in the automatic mode (`None`: already the last one). Pure for the test.
pub fn next_fallback(current: &str) -> Option<&'static str> {
    let i = FALLBACK.iter().position(|f| *f == current).unwrap_or(0);
    FALLBACK.get(i + 1).copied()
}

/// `WGPU_BACKEND` value for a setting and the automatic step (`None`: leave wgpu's choice). Pure for the test.
pub fn backend_for(setting: &str, auto: &str) -> Option<&'static str> {
    match setting {
        "vulkan" => Some("vulkan"),
        "dx12" => Some("dx12"),
        "gl" => Some("gl"),
        _ => FALLBACK.iter().copied().find(|f| *f == auto).filter(|f| !f.is_empty()),
    }
}

/// Move the automatic mode on by one interface (after a start that died in the driver or a lost window device).
/// Returns the new interface, if there was one left.
fn advance(reason: &str) -> Option<&'static str> {
    if !ACTIVE || setting() != "auto" {
        return None;
    }
    let next = next_fallback(auto_step())?;
    library::settings::set("graphicsApiAuto", serde_json::json!(next));
    crate::crash_log::start_note(&format!("graphics interface: {reason}; the next start uses {next}"));
    Some(next)
}

fn marker_path() -> Option<std::path::PathBuf> {
    crate::app_file(MARKER)
}

/// First thing at the start (before any thread creates a GPU instance): fall back after a start that died in the
/// driver, then hand the interface to wgpu. A `WGPU_BACKEND` set from outside wins.
pub fn at_start() {
    if !ACTIVE {
        return;
    }
    if marker_path().is_some_and(|p| p.exists()) && advance("the previous start ended before the window could draw (graphics driver)").is_some() {
        NOTICE.store(true, Ordering::Relaxed);
    }
    if let Some(p) = marker_path() {
        let _ = std::fs::write(p, format!("{{\"api\":\"{}\"}}", current_backend().unwrap_or("auto")));
    }
    if std::env::var_os("WGPU_BACKEND").is_none() {
        if let Some(b) = backend_for(&setting(), auto_step()) {
            // edition 2021: before the GPU instances are created; nothing else reads it concurrently
            std::env::set_var("WGPU_BACKEND", b);
        }
    }
    crate::crash_log::start_note(&format!("graphics interface: {} (setting {})", current_backend().unwrap_or("wgpu default"), setting()));
}

/// The interface handed to wgpu (`None`: wgpu's choice).
pub fn current_backend() -> Option<&'static str> {
    backend_for(&setting(), auto_step())
}

/// Each frame: after a few drawn frames the start got through the driver (marker removed once).
pub fn frame_drawn() {
    static FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if FRAMES.fetch_add(1, Ordering::Relaxed) == 3 {
        if let Some(p) = marker_path().filter(|_| ACTIVE) {
            let _ = std::fs::remove_file(p);
        }
        crate::crash_log::start_note("window drawn");
    }
}

/// The window's device was lost: the next start tries the next interface (automatic mode).
pub fn window_device_lost() {
    advance("the window's graphics device was lost");
}

/// Changed in the settings: the automatic mode starts again from wgpu's choice; takes effect at the next start.
pub fn set(choice: &str) {
    library::settings::set("graphicsApi", serde_json::json!(choice));
    library::settings::set("graphicsApiAuto", serde_json::json!(""));
}

/// Label of the interface used now (for the settings).
pub fn label(key: &str) -> &'static str {
    CHOICES.iter().find(|(k, _)| *k == key).map_or("Automatisch", |(_, l)| l)
}

/// The notice after an automatic switch, once.
pub fn show_notice(ctx: &egui::Context) {
    if !NOTICE.load(Ordering::Relaxed) {
        return;
    }
    let api = current_backend().map_or("wgpu", |b| label(b));
    let (answer, _) = crate::dialog::show_extra(
        ctx,
        "graphics-api",
        crate::tr("Andere Grafikschnittstelle"),
        crate::dialog::WIDTH,
        |ui| {
            crate::dialog::text(ui, &crate::trf!("Der letzte Start von graineo ist im Grafiktreiber abgebrochen. graineo nutzt jetzt {api}.", api = api));
            crate::dialog::hint(ui, crate::tr("Einstellungen → Entwickeln → Leistung → Grafikschnittstelle"));
        },
        crate::dialog::Buttons::close(),
        None,
    );
    if answer != crate::dialog::Answer::Open {
        NOTICE.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_order_ends_at_opengl() {
        assert_eq!(next_fallback(""), Some("dx12"));
        assert_eq!(next_fallback("dx12"), Some("gl"));
        assert_eq!(next_fallback("gl"), None);
        assert_eq!(next_fallback("unknown"), Some("dx12"));
    }

    #[test]
    fn setting_wins_over_the_automatic_step() {
        assert_eq!(backend_for("auto", ""), None);
        assert_eq!(backend_for("auto", "dx12"), Some("dx12"));
        assert_eq!(backend_for("vulkan", "gl"), Some("vulkan"));
        assert_eq!(backend_for("dx12", ""), Some("dx12"));
        assert_eq!(backend_for("gl", ""), Some("gl"));
    }
}
