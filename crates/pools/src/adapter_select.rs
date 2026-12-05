//! Which graphics adapter the window and every computing device use: one pure rule ([`choose_adapter`]) over the
//! adapters wgpu lists.
//!
//! **Card chosen in the settings** (`gpuAdapter`, [`crate::AdapterChoice`]): it wins whenever it is there, also when
//! the rule below would avoid it (the user's way back).
//!
//! **Mesa NVK on older NVIDIA cards** (Linux; forum report: Dell Precision 7510, Intel HD P530 + Quadro M2000M,
//! Maxwell, Ubuntu 26): NVK's shader compiler aborted with an assertion while the first pipelines were built, and
//! egui-wgpu then failed with "Failed to create staging buffer". NVK is conformant only from Turing on; Kepler,
//! Maxwell, Pascal and Volta are experimental there (and run at boot clocks without reclocking firmware, so they are
//! not even fast). Such an adapter is avoided:
//! - NVK is recognised by its Vulkan driver name `NVK` (wgpu's `AdapterInfo::driver`) or by the device name Mesa gives
//!   it, "<card> (NVK <chip>)" (also inside the renderer name of Zink, Mesa's OpenGL on Vulkan, which runs on NVK).
//! - The generation comes from the chip name in the device name (GK/GM/GP/GV = Kepler … Volta; TU, GA, AD, GB, GH =
//!   Turing and later), else from the PCI device id (NVIDIA's Turing ids start at 0x1E00). Neither known: avoided,
//!   since NVK counts as experimental for every pre-Turing card and a wrong guess only costs speed, not a crash.
//! - Another adapter that is not a software renderer is there (Intel, AMD, or Mesa's own OpenGL driver of the same
//!   card, nouveau): that one is used – the best by interface (Vulkan, Metal, Direct3D 12 before OpenGL), then by kind
//!   (discrete before integrated). Mesa's nouveau OpenGL of a pre-Turing card ("NV117") comes last among them.
//! - Only avoided adapters (and software renderers): [`AdapterPick::OnlyAvoided`] – the window still tries the best
//!   of them (the automatic fallback of the graphics interface catches a crash at the next start and moves on to
//!   OpenGL), computing stays on the processor.
//! - Nothing to avoid: [`AdapterPick::Default`], wgpu's own high-performance choice as before.

use crate::AdapterChoice;

/// What [`choose_adapter`] needs to know of one adapter (plain data, so tests and the vendored crates can build it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterFacts {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub device_type: wgpu::DeviceType,
    pub backend: wgpu::Backend,
    /// Driver name (Vulkan: "NVK", "radv", "NVIDIA", "llvmpipe" …; empty on OpenGL)
    pub driver: String,
}

impl From<&wgpu::AdapterInfo> for AdapterFacts {
    fn from(i: &wgpu::AdapterInfo) -> Self {
        Self { name: i.name.clone(), vendor: i.vendor, device: i.device, device_type: i.device_type, backend: i.backend, driver: i.driver.clone() }
    }
}

/// The outcome of [`choose_adapter`] (indices into the list it was given).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterPick {
    /// Nothing to avoid and no card chosen: wgpu's own high-performance choice.
    Default,
    /// This adapter (the chosen card, or the best one when another is avoided).
    Use(usize),
    /// Only adapters to avoid: the window may still try this one, computing stays on the processor.
    OnlyAvoided(usize),
}

/// [`AdapterPick`] with the reason for the log (`None` for [`AdapterPick::Default`] without anything to say).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterDecision {
    pub pick: AdapterPick,
    pub reason: Option<String>,
}

const NVIDIA: u32 = 0x10de;
/// First PCI device id of NVIDIA's Turing chips (TU102 = 0x1E02); every id below belongs to an older generation.
const FIRST_TURING_DEVICE: u32 = 0x1e00;
/// First nouveau chipset number of Turing (TU102 = 0x162), as in Mesa's OpenGL renderer name "NV162".
const FIRST_TURING_CHIPSET: u32 = 0x160;

/// The chip in a Mesa NVK device name: "NVIDIA Quadro M2000M (NVK GM107)" → "GM107".
fn nvk_chip(name: &str) -> Option<&str> {
    let rest = &name[name.find("(NVK ")? + 5..];
    let chip = rest.split(|c: char| c == ')' || c.is_whitespace()).next()?;
    (!chip.is_empty()).then_some(chip)
}

/// Does the adapter run on Mesa's NVK (Vulkan, or Zink on NVK)?
pub fn is_nvk(a: &AdapterFacts) -> bool {
    a.driver.trim().eq_ignore_ascii_case("nvk") || a.name.contains("(NVK ")
}

/// Is an NVK adapter a pre-Turing card (or of unknown generation, see the module text)?
fn nvk_pre_turing(a: &AdapterFacts) -> bool {
    if let Some(chip) = nvk_chip(&a.name) {
        let family: String = chip.chars().take(2).collect::<String>().to_ascii_uppercase();
        match family.as_str() {
            "GK" | "GM" | "GP" | "GV" | "NV" | "GF" => return true,
            "TU" | "GA" | "AD" | "GB" | "GH" => return false,
            _ => {}
        }
    }
    if a.vendor == NVIDIA && a.device != 0 {
        return a.device < FIRST_TURING_DEVICE;
    }
    true
}

/// Is the adapter one to avoid (NVK on a pre-Turing NVIDIA card)?
pub fn avoided(a: &AdapterFacts) -> bool {
    is_nvk(a) && nvk_pre_turing(a)
}

/// Mesa's nouveau OpenGL driver of a pre-Turing card (renderer "NV117", "NVE7"): usable, but slow; last resort.
fn nouveau_gl_pre_turing(a: &AdapterFacts) -> bool {
    let Some(hex) = a.name.trim().strip_prefix("NV") else { return false };
    a.backend == wgpu::Backend::Gl && (2..=3).contains(&hex.len()) && u32::from_str_radix(hex, 16).is_ok_and(|c| c < FIRST_TURING_CHIPSET)
}

fn backend_rank(b: wgpu::Backend) -> u8 {
    match b {
        wgpu::Backend::Vulkan | wgpu::Backend::Metal | wgpu::Backend::Dx12 => 0,
        wgpu::Backend::Gl => 1,
        _ => 2,
    }
}

/// wgpu's high-performance order of adapter kinds.
fn type_rank(t: wgpu::DeviceType) -> u8 {
    match t {
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => 2,
        wgpu::DeviceType::Cpu => 3,
    }
}

fn describe(a: &AdapterFacts) -> String {
    let driver = if a.driver.is_empty() { String::new() } else { format!(", driver {}", a.driver) };
    format!("{} ({:?}{driver})", a.name, a.backend)
}

/// The adapter for the window or a computing device among `adapters` (see the module text). `choice`: the card
/// chosen in the settings. Pure.
pub fn choose_adapter(adapters: &[AdapterFacts], choice: Option<&AdapterChoice>) -> AdapterDecision {
    if let Some(c) = choice {
        let keys: Vec<(String, u32, u32)> = adapters.iter().map(|a| (a.name.clone(), a.vendor, a.device)).collect();
        if let Some(i) = crate::pick_adapter(c, &keys) {
            return AdapterDecision { pick: AdapterPick::Use(i), reason: Some(format!("{} chosen in the settings", describe(&adapters[i]))) };
        }
    }
    let bad: Vec<usize> = (0..adapters.len()).filter(|&i| avoided(&adapters[i])).collect();
    if bad.is_empty() {
        return AdapterDecision { pick: AdapterPick::Default, reason: None };
    }
    let names = bad.iter().map(|&i| describe(&adapters[i])).collect::<Vec<_>>().join(", ");
    let best = (0..adapters.len())
        .filter(|&i| !avoided(&adapters[i]) && adapters[i].device_type != wgpu::DeviceType::Cpu)
        .min_by_key(|&i| (backend_rank(adapters[i].backend), nouveau_gl_pre_turing(&adapters[i]), type_rank(adapters[i].device_type)));
    if let Some(i) = best {
        return AdapterDecision {
            pick: AdapterPick::Use(i),
            reason: Some(format!("{} instead of {names}: Mesa NVK is experimental on NVIDIA cards before Turing (shader compiler crashes)", describe(&adapters[i]))),
        };
    }
    let i = bad.iter().copied().min_by_key(|&i| (backend_rank(adapters[i].backend), type_rank(adapters[i].device_type))).unwrap_or(bad[0]);
    AdapterDecision {
        pick: AdapterPick::OnlyAvoided(i),
        reason: Some(format!("only {names}: Mesa NVK is experimental on NVIDIA cards before Turing; computing stays on the processor, the window tries {}", describe(&adapters[i]))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::{Backend::*, DeviceType::*};

    fn a(name: &str, vendor: u32, device: u32, t: wgpu::DeviceType, b: wgpu::Backend, driver: &str) -> AdapterFacts {
        AdapterFacts { name: name.into(), vendor, device, device_type: t, backend: b, driver: driver.into() }
    }
    fn intel_vk() -> AdapterFacts {
        a("Intel(R) HD Graphics P530 (SKL GT2)", 0x8086, 0x191d, IntegratedGpu, Vulkan, "Intel open-source Mesa driver")
    }
    fn intel_gl() -> AdapterFacts {
        a("Mesa Intel(R) HD Graphics P530 (SKL GT2)", 0x8086, 0, IntegratedGpu, Gl, "")
    }
    fn nvk_maxwell() -> AdapterFacts {
        a("NVIDIA Quadro M2000M (NVK GM107)", 0x10de, 0x13b0, DiscreteGpu, Vulkan, "NVK")
    }
    fn nouveau_gl() -> AdapterFacts {
        a("NV117", 0, 0, Other, Gl, "")
    }
    fn lavapipe() -> AdapterFacts {
        a("llvmpipe (LLVM 20.1.2, 256 bits)", 0x10005, 0, Cpu, Vulkan, "llvmpipe")
    }
    fn llvmpipe_gl() -> AdapterFacts {
        a("llvmpipe (LLVM 20.1.2, 256 bits)", 0x10005, 0, Cpu, Gl, "")
    }

    /// The table of typical adapter lists: (case, adapters, expected pick).
    #[test]
    fn typical_adapter_lists() {
        let cases: Vec<(&str, Vec<AdapterFacts>, AdapterPick)> = vec![
            // the forum report: computing devices (Vulkan only) and the window (Vulkan + OpenGL) both take the Intel
            ("Intel + NVK Maxwell (compute)", vec![nvk_maxwell(), intel_vk(), lavapipe()], AdapterPick::Use(1)),
            ("Intel + NVK Maxwell (window)", vec![nvk_maxwell(), intel_vk(), lavapipe(), nouveau_gl(), intel_gl(), llvmpipe_gl()], AdapterPick::Use(1)),
            // only the old card: computing on the processor; the window takes Mesa's OpenGL of the card
            ("only NVK Maxwell (compute)", vec![nvk_maxwell(), lavapipe()], AdapterPick::OnlyAvoided(0)),
            ("only NVK Maxwell (window)", vec![nvk_maxwell(), lavapipe(), nouveau_gl(), llvmpipe_gl()], AdapterPick::Use(2)),
            // OpenGL through Zink runs on NVK too: no way around it, the window tries Vulkan, the chain moves on
            (
                "only NVK Maxwell, Zink OpenGL (window)",
                vec![nvk_maxwell(), a("zink Vulkan 1.4(NVIDIA Quadro M2000M (NVK GM107) (MESA_NVK))", 0, 0, Other, Gl, "")],
                AdapterPick::OnlyAvoided(0),
            ),
            ("NVK Turing", vec![a("NVIDIA GeForce GTX 1650 (NVK TU117)", 0x10de, 0x1f82, DiscreteGpu, Vulkan, "NVK"), intel_vk()], AdapterPick::Default),
            ("NVK Ampere, no chip in the name", vec![a("NVIDIA GeForce RTX 3060", 0x10de, 0x2503, DiscreteGpu, Vulkan, "NVK"), intel_vk()], AdapterPick::Default),
            ("NVK Pascal, no chip in the name (PCI id)", vec![a("NVIDIA GeForce GTX 1050", 0x10de, 0x1c81, DiscreteGpu, Vulkan, "NVK"), intel_vk()], AdapterPick::Use(1)),
            ("NVK, generation unknown", vec![a("NVK device", 0, 0, DiscreteGpu, Vulkan, "NVK"), intel_vk()], AdapterPick::Use(1)),
            ("NVK Volta", vec![a("NVIDIA TITAN V (NVK GV100)", 0x10de, 0x1d81, DiscreteGpu, Vulkan, "NVK"), intel_vk()], AdapterPick::Use(1)),
            ("proprietary NVIDIA driver, Maxwell", vec![a("Quadro M2000M", 0x10de, 0x13b0, DiscreteGpu, Vulkan, "NVIDIA"), intel_vk()], AdapterPick::Default),
            ("AMD RADV", vec![a("AMD Radeon RX 580 Series (RADV POLARIS10)", 0x1002, 0x67df, DiscreteGpu, Vulkan, "radv"), lavapipe()], AdapterPick::Default),
            ("AMD RADV + NVK Pascal", vec![a("NVIDIA GeForce GTX 1060 6GB (NVK GP106)", 0x10de, 0x1c03, DiscreteGpu, Vulkan, "NVK"), a("AMD Radeon RX 580 Series (RADV POLARIS10)", 0x1002, 0x67df, DiscreteGpu, Vulkan, "radv")], AdapterPick::Use(1)),
            ("lavapipe only", vec![lavapipe()], AdapterPick::Default),
            ("nothing", vec![], AdapterPick::Default),
        ];
        for (case, list, want) in cases {
            let d = choose_adapter(&list, None);
            assert_eq!(d.pick, want, "{case}: {:?}", d.reason);
            assert_eq!(d.reason.is_some(), want != AdapterPick::Default, "{case}: reason for the log");
        }
    }

    /// A card chosen in the settings wins, even an avoided one; a chosen card that is gone leaves the rule.
    #[test]
    fn chosen_card_wins() {
        let list = vec![intel_vk(), nvk_maxwell()];
        let nv = AdapterChoice { name: "NVIDIA Quadro M2000M (NVK GM107)".into(), vendor: 0x10de, device: 0x13b0 };
        assert_eq!(choose_adapter(&list, Some(&nv)).pick, AdapterPick::Use(1));
        let gone = AdapterChoice { name: "AMD Radeon RX 580".into(), vendor: 0x1002, device: 0x67df };
        assert_eq!(choose_adapter(&list, Some(&gone)).pick, AdapterPick::Use(0));
    }

    #[test]
    fn nvk_and_generation_are_recognised() {
        assert_eq!(nvk_chip("NVIDIA Quadro M2000M (NVK GM107)"), Some("GM107"));
        assert_eq!(nvk_chip("NVIDIA Quadro M2000M"), None);
        assert!(is_nvk(&a("x", 0, 0, DiscreteGpu, Vulkan, "nvk")));
        assert!(!is_nvk(&a("NVIDIA GeForce GTX 1050", 0x10de, 0x1c81, DiscreteGpu, Vulkan, "NVIDIA")));
        assert!(nouveau_gl_pre_turing(&nouveau_gl()));
        assert!(nouveau_gl_pre_turing(&a("NVE7", 0, 0, Other, Gl, "")));
        assert!(!nouveau_gl_pre_turing(&a("NV164", 0, 0, Other, Gl, "")));
        assert!(!nouveau_gl_pre_turing(&a("NVIDIA GeForce GTX 1050/PCIe/SSE2", 0x10de, 0, Other, Gl, "")));
    }
}
