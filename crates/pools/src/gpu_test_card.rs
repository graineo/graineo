//! Test hook: a small graphics card on a large one, partly occupied by something else.
//!
//! `GRAINEO_GPU_TEST_CARD=<MB>[,held=<MB>[@<from>-<to>]]` (with `GRAINEO_DATA_DIR`, or in a cargo test program; Vulkan
//! only, on the Mac through MoltenVK with the feature `vulkan-portability`): the process gets a discrete card with that
//! much memory of its own. An allocation beyond it fails with a real out-of-memory error of the backend, for the
//! compute device and the window alike (patched wgpu-hal, third_party/wgpu-hal/MODIFICATIONS.md), and the card reports
//! its size and what is in use. `held`: so much of it is taken by a buffer no memory book knows, from … to seconds
//! after the device opened (without times: always). Unlike `GRAINEO_GPU_BUDGET_MB`, which only lowers the budget the
//! memory book plans with, this makes a wrong plan fail as it does on such a card.

/// The hook's values.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TestCard {
    bytes: u64,
    /// (bytes, from, to) seconds after the device opened
    held: Option<(u64, f64, f64)>,
}

fn parse(text: &str) -> Option<TestCard> {
    let mut parts = text.split(',').map(str::trim);
    let mb = |v: &str| v.trim().parse::<u64>().ok().filter(|m| *m > 0).map(|m| m << 20);
    let bytes = mb(parts.next()?)?;
    let held = parts.find_map(|p| p.strip_prefix("held=")).and_then(|h| match h.split_once('@') {
        Some((size, times)) => {
            let (from, to) = times.split_once('-')?;
            Some((mb(size)?, from.parse().ok()?, to.parse().ok()?))
        }
        None => Some((mb(h)?, 0.0, f64::INFINITY)),
    });
    Some(TestCard { bytes, held })
}

fn wanted() -> Option<TestCard> {
    static W: std::sync::OnceLock<Option<TestCard>> = std::sync::OnceLock::new();
    *W.get_or_init(|| {
        if std::env::var_os("GRAINEO_DATA_DIR").is_none() && sysdirs::test_program_dir().is_none() {
            return None;
        }
        parse(&std::env::var("GRAINEO_GPU_TEST_CARD").ok()?)
    })
}

/// The adapter as the test card shows it (a discrete card); switches the backend's limit on. Unchanged without the
/// hook or on another backend.
pub fn disguise(mut info: wgpu::AdapterInfo) -> wgpu::AdapterInfo {
    if let Some(card) = wanted().filter(|_| info.backend == wgpu::Backend::Vulkan) {
        info.device_type = wgpu::DeviceType::DiscreteGpu;
        limit_backend(card.bytes);
    }
    info
}

#[cfg(all(not(target_arch = "wasm32"), any(not(target_os = "macos"), feature = "vulkan-portability")))]
fn limit_backend(bytes: u64) {
    wgpu_hal::vulkan::set_test_card(bytes);
}

#[cfg(not(all(not(target_arch = "wasm32"), any(not(target_os = "macos"), feature = "vulkan-portability"))))]
fn limit_backend(_bytes: u64) {}

/// Takes the `held` part of the test card on `device` for its time (once per process).
pub fn occupy(device: &wgpu::Device) {
    let Some((bytes, from, to)) = wanted().and_then(|c| c.held) else { return };
    static STARTED: std::sync::Once = std::sync::Once::new();
    let device = device.clone();
    STARTED.call_once(|| {
        let _ = sysdirs::thread::Builder::new().name("test card".into()).spawn(move || {
            let wait = |s: f64| sysdirs::thread::sleep(std::time::Duration::from_secs_f64(s.clamp(0.0, 86_400.0)));
            wait(from);
            let held = device.create_buffer(&wgpu::BufferDescriptor { label: Some("test card: held"), size: bytes, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
            eprintln!("[{}] test card: {} MB held", crate::gpu_timing::stamp(), bytes >> 20);
            wait(to - from);
            held.destroy();
            eprintln!("[{}] test card: {} MB free again", crate::gpu_timing::stamp(), bytes >> 20);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_size_and_held_part() {
        const MB: u64 = 1 << 20;
        assert_eq!(parse("2048"), Some(TestCard { bytes: 2048 * MB, held: None }));
        assert_eq!(parse("2048,held=700@5-30"), Some(TestCard { bytes: 2048 * MB, held: Some((700 * MB, 5.0, 30.0)) }));
        assert_eq!(parse("2048, held=700").unwrap().held, Some((700 * MB, 0.0, f64::INFINITY)));
        assert_eq!(parse("0"), None);
        assert_eq!(parse("small"), None);
    }
}
