//! graineo: choice of the graphics card for the GPU noise reductions, set by the host program.

/// Chooses the card among the adapters (name, PCI vendor, PCI device); `None` = wgpu's high-performance choice.
pub type AdapterPick = fn(&[(String, u32, u32)]) -> Option<usize>;

static ADAPTER_PICK: std::sync::OnceLock<AdapterPick> = std::sync::OnceLock::new();

/// Install the card choice once, before the first GPU context is created.
pub fn set_adapter_pick(pick: AdapterPick) {
    let _ = ADAPTER_PICK.set(pick);
}

/// The chosen adapter of `instance`, if a choice is installed and the card is there.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(crate) fn picked(instance: &wgpu::Instance) -> Option<wgpu::Adapter> {
    let pick = ADAPTER_PICK.get()?;
    let mut list = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::METAL | wgpu::Backends::VULKAN | wgpu::Backends::DX12));
    let keys: Vec<(String, u32, u32)> = list.iter().map(|a| a.get_info()).map(|i| (i.name, i.vendor, i.device)).collect();
    pick(&keys).map(|i| list.swap_remove(i))
}
