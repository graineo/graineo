//! Graphics card of the window and of every computing device (setting "Grafikkarte", key `gpuAdapter`).
//!
//! `gpuAdapter` is absent (automatic: wgpu's high-performance choice, as before) or `{"name", "vendor", "device"}`
//! (adapter name, PCI vendor and device id). At the start the choice goes to `pools` (own GPU paths) and through
//! `develop::install_gpu_adapter_hooks` to the vendored crates; the window gets it through egui-wgpu's
//! `native_adapter_selector`, so window and computing use the same card. Is the card not there at the start, the
//! automatic choice applies and the log says so once. Takes effect at the next start, like the graphics interface.
//! Software renderers (WARP, llvmpipe) are not offered: every computing path refuses them anyway.

use std::sync::{Arc, OnceLock};

use eframe::egui_wgpu::{self, wgpu};

const KEY: &str = "gpuAdapter";

/// The choice saved in the settings (`None`: automatic).
pub fn saved() -> Option<pools::AdapterChoice> {
    let v = library::settings::value(KEY);
    let name = v.get("name")?.as_str()?.to_string();
    let id = |k: &str| v.get(k).and_then(|x| x.as_u64()).and_then(|x| u32::try_from(x).ok()).unwrap_or(0);
    let c = pools::AdapterChoice { name, vendor: id("vendor"), device: id("device") };
    (!c.name.trim().is_empty() || c.vendor != 0 || c.device != 0).then_some(c)
}

/// Save a choice (`None`: automatic); takes effect at the next start.
pub fn set(choice: Option<&pools::AdapterChoice>) {
    let v = choice.map_or(serde_json::Value::Null, |c| serde_json::json!({ "name": c.name, "vendor": c.vendor, "device": c.device }));
    library::settings::set(KEY, v);
}

/// At the start, before any GPU device: hand the saved choice to every GPU path.
pub fn at_start() {
    develop::install_gpu_adapter_hooks();
    if let Some(c) = saved() {
        crate::crash_log::start_note(&format!("graphics card: {} (vendor 0x{:04x}, device 0x{:04x}) chosen", c.name, c.vendor, c.device));
        pools::set_adapter_choice(c);
    }
}

/// Rank of an adapter type for the automatic fallback of the window (wgpu's high-performance order).
fn rank(t: wgpu::DeviceType) -> u8 {
    match t {
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => 2,
        wgpu::DeviceType::Cpu => 3,
    }
}

/// Adapter selector of the window (only installed when a card is chosen): the chosen card when it is there and can
/// draw into the window, otherwise the high-performance choice, logged once.
pub fn window_selector() -> Option<egui_wgpu::NativeAdapterSelectorMethod> {
    pools::adapter_choice()?;
    Some(Arc::new(|adapters: &[wgpu::Adapter], surface: Option<&wgpu::Surface<'_>>| {
        let usable: Vec<&wgpu::Adapter> = adapters.iter().filter(|a| surface.is_none_or(|s| a.is_surface_supported(s))).collect();
        let keys: Vec<(String, u32, u32)> = usable.iter().map(|a| a.get_info()).map(|i| (i.name, i.vendor, i.device)).collect();
        if let Some(i) = pools::pick_chosen_adapter(&keys) {
            return Ok(usable[i].clone());
        }
        let c = pools::adapter_choice().cloned().unwrap_or_default();
        crate::log(&format!("graphics card: the chosen card {} (vendor 0x{:04x}, device 0x{:04x}) is not there; automatic choice", c.name, c.vendor, c.device));
        crate::crash_log::start_note("graphics card: chosen card not found, automatic choice");
        usable.iter().min_by_key(|a| rank(a.get_info().device_type)).map(|a| (*a).clone()).ok_or_else(|| "no graphics adapter can draw into the window".to_string())
    }))
}

/// A card offered in the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub choice: pools::AdapterChoice,
    pub integrated: bool,
}

static CARDS: OnceLock<Vec<Card>> = OnceLock::new();
static WINDOW: OnceLock<pools::AdapterChoice> = OnceLock::new();

/// Cards of the active graphics interface without software renderers, each once (one card can appear once per
/// interface). Pure for the test.
pub fn offered(infos: &[(String, u32, u32, wgpu::DeviceType)]) -> Vec<Card> {
    let mut out: Vec<Card> = Vec::new();
    for (name, vendor, device, t) in infos {
        if *t == wgpu::DeviceType::Cpu {
            continue;
        }
        let choice = pools::AdapterChoice { name: name.clone(), vendor: *vendor, device: *device };
        if !out.iter().any(|c| c.choice == choice) {
            out.push(Card { choice, integrated: *t == wgpu::DeviceType::IntegratedGpu });
        }
    }
    out
}

/// From `photo_display::init`: the adapters the window found and the one it uses.
pub fn note_window(available: &[wgpu::Adapter], used: &wgpu::AdapterInfo) {
    let infos: Vec<_> = available.iter().map(|a| a.get_info()).map(|i| (i.name, i.vendor, i.device, i.device_type)).collect();
    let cards = offered(&infos);
    crate::log(&format!("graphics card: {} offered: {}", cards.len(), cards.iter().map(|c| c.choice.name.as_str()).collect::<Vec<_>>().join(", ")));
    let _ = CARDS.set(cards);
    let _ = WINDOW.set(pools::AdapterChoice { name: used.name.clone(), vendor: used.vendor, device: used.device });
}

/// Cards for the settings (empty before the window has its device).
pub fn cards() -> &'static [Card] {
    CARDS.get().map_or(&[], |v| v.as_slice())
}

/// The card the window uses in this session.
pub fn window_card() -> Option<&'static pools::AdapterChoice> {
    WINDOW.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_renderers_and_duplicates_are_not_offered() {
        let infos = vec![
            ("NVIDIA GeForce GTX 1050".to_string(), 0x10de, 0x1c8d, wgpu::DeviceType::DiscreteGpu),
            ("Intel(R) UHD Graphics 630".to_string(), 0x8086, 0x3e9b, wgpu::DeviceType::IntegratedGpu),
            ("NVIDIA GeForce GTX 1050".to_string(), 0x10de, 0x1c8d, wgpu::DeviceType::DiscreteGpu),
            ("Microsoft Basic Render Driver".to_string(), 0x1414, 0x8c, wgpu::DeviceType::Cpu),
        ];
        let c = offered(&infos);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].choice.name, "NVIDIA GeForce GTX 1050");
        assert!(c[1].integrated);
    }
}
