//! A graphics interface chosen in the settings that this computer does not have (a PC without a Vulkan driver, a driver
//! that was removed): found before the window opens. This run goes the automatic way instead (`graphics_api::in_use`),
//! the choice in the settings stays and is looked for again at every start. The start log names it each time, the
//! activities once per choice ([`take_notice`]), the settings show it beside the choice.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use eframe::egui_wgpu::wgpu;

/// Setting key: the missing interface the user was told about.
const SAID_KEY: &str = "graphicsApiMissing";

static MISSING: OnceLock<&'static str> = OnceLock::new();
static NOTICE: AtomicBool = AtomicBool::new(false);

/// The interface that was chosen and is not there in this session.
pub fn missing() -> Option<&'static str> {
    MISSING.get().copied()
}

/// The interfaces that can be looked for without a window. OpenGL is not among them: on Linux it may need the display
/// the window brings along, so "nothing found" would prove nothing. "Without graphics card" always finds a way.
fn to_look_for(choice: &str) -> Option<(&'static str, wgpu::Backends)> {
    match choice {
        "vulkan" => Some(("vulkan", wgpu::Backends::VULKAN)),
        "dx12" => Some(("dx12", wgpu::Backends::DX12)),
        _ => None,
    }
}

/// The chosen interface if it is not there; `adapters` counts the graphics adapters of an interface (software renderers
/// too: a window opens with one). Asked only for a fixed choice. Pure for the test.
fn absent(choice: &str, adapters: impl FnOnce(wgpu::Backends) -> usize) -> Option<&'static str> {
    let (key, backends) = to_look_for(choice)?;
    (adapters(backends) == 0).then_some(key)
}

/// Lists the adapters' properties; opens no device and builds no shader.
fn count(backends: wgpu::Backends) -> usize {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends;
    pollster::block_on(wgpu::Instance::new(desc).enumerate_adapters(backends)).len()
}

/// At the start, before the interface goes to wgpu: is the choice there?
pub fn look(choice: &str) {
    let Some(key) = absent(choice, count) else { return };
    let _ = MISSING.set(key);
    crate::crash_log::start_note(&format!("graphics interface: {key} is chosen but not available on this computer, automatic choice for this run"));
    // nothing of the choice is on screen to be judged
    crate::graphics_trial::nothing_to_ask();
    if library::settings::value(SAID_KEY).as_str() != Some(key) {
        NOTICE.store(true, Ordering::Relaxed);
    }
}

/// Another choice in the settings: a missing one is said again.
pub fn forget() {
    library::settings::set(SAID_KEY, serde_json::Value::Null);
}

/// The line for the activities, once per choice.
pub fn take_notice() -> Option<String> {
    let key = missing().filter(|_| NOTICE.swap(false, Ordering::Relaxed))?;
    library::settings::set(SAID_KEY, serde_json::json!(key));
    Some(crate::trf!("Grafik: {api} nicht vorhanden, jetzt automatisch", api = crate::tr(crate::graphics_api::label(key))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixed_choice_without_adapters_is_absent() {
        assert_eq!(absent("vulkan", |b| { assert_eq!(b, wgpu::Backends::VULKAN); 0 }), Some("vulkan"));
        assert_eq!(absent("dx12", |b| { assert_eq!(b, wgpu::Backends::DX12); 0 }), Some("dx12"));
        assert_eq!(absent("vulkan", |_| 1), None);
        // nothing is asked of the drivers for the other choices
        for choice in ["auto", "gl", crate::graphics_api::SOFTWARE, "unknown"] {
            assert_eq!(absent(choice, |_| panic!("{choice} is not looked for")), None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn direct3d_is_never_there_on_a_mac() {
        assert_eq!(absent("dx12", count), Some("dx12"));
    }
}
