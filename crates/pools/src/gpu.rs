//! Whether the app may compute on the graphics card (setting "Grafikkarte verwenden", default on).
//!
//! One switch for every GPU path that has a processor path beside it: SPP noise reduction (Sigma), the noise
//! reduction of the Quattro preparation, film simulation, local corrections (masks) and the full-resolution stages of
//! other RAW formats. Off, all of them take their processor path (slower, the fan starts sooner; the Sigma path is the
//! bit-exact one). `GRAINEO_GPU=0` switches it off for test runs and tools; the setting changes it while running.
//! Takes effect with the next computation; images already computed stay as they are.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

/// 0 = not read yet, 1 = allowed, 2 = processor only
static STATE: AtomicU8 = AtomicU8::new(0);

/// A GPU device was lost (driver reset, sleep, Windows timeout detection): every GPU path stays on the processor
/// until the app restarts.
static LOST: AtomicBool = AtomicBool::new(false);
/// GPU errors caught so far (validation, out of memory) – a job that saw one discards its result.
static ERRORS: AtomicU64 = AtomicU64::new(0);

/// The window draws with a software renderer (setting "Grafikschnittstelle" → "Ohne Grafikkarte (Software)", or the
/// last step of the automatic fallback): no computing path may open a GPU device either, so graineo never talks to
/// the graphics driver. Set once at the start, before any GPU device.
static SOFTWARE: AtomicBool = AtomicBool::new(false);

/// Switch the software mode on for this session (see [`software_render`]); the setting "Grafikkarte verwenden" can
/// not switch the GPU on again while it is on.
pub fn set_software_render(on: bool) {
    SOFTWARE.store(on, Ordering::Relaxed);
}

/// Does this session run without the graphics card (window on a software renderer, every computation on the
/// processor)?
pub fn software_render() -> bool {
    SOFTWARE.load(Ordering::Relaxed)
}

/// May the GPU be used?
pub fn gpu_allowed() -> bool {
    if LOST.load(Ordering::Relaxed) || SOFTWARE.load(Ordering::Relaxed) {
        return false;
    }
    match STATE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = std::env::var("GRAINEO_GPU").as_deref() != Ok("0");
            let _ = STATE.compare_exchange(0, if on { 1 } else { 2 }, Ordering::Relaxed, Ordering::Relaxed);
            STATE.load(Ordering::Relaxed) == 1
        }
    }
}

/// Allow or forbid the GPU (setting). `GRAINEO_GPU=0` always wins, so a test run stays on the processor.
pub fn set_gpu_allowed(on: bool) {
    let on = on && std::env::var("GRAINEO_GPU").as_deref() != Ok("0");
    STATE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

/// Error handler of a GPU device (`on_uncaptured_error`): count and log instead of wgpu's default, which ends the
/// thread with a panic. Jobs compare [`gpu_errors`] before and after and fall back to the processor.
pub fn gpu_error(source: &str, message: &str) {
    let n = ERRORS.fetch_add(1, Ordering::Relaxed) + 1;
    if is_out_of_memory(message) {
        note_out_of_memory();
    }
    if n <= 20 || n % 1000 == 0 {
        eprintln!("GPU error #{n} ({source}), the processor computes: {message}");
    }
}

/// The app has shown the lost device to the user (see [`take_gpu_lost_notice`]).
static LOST_SHOWN: AtomicBool = AtomicBool::new(false);

/// `true` exactly once after a GPU device was lost, so the app can tell the user that it now computes on the
/// processor (slower, same results).
pub fn take_gpu_lost_notice() -> bool {
    LOST.load(Ordering::Relaxed) && !LOST_SHOWN.swap(true, Ordering::Relaxed)
}

/// Number of GPU errors caught so far (see [`gpu_error`]).
pub fn gpu_errors() -> u64 {
    ERRORS.load(Ordering::Relaxed)
}

/// Device-lost callback of a GPU device: from now on everything computes on the processor.
pub fn gpu_lost(source: &str, message: &str) {
    if !LOST.swap(true, Ordering::Relaxed) {
        eprintln!("GPU device lost ({source}), computing on the processor from now on: {message}");
    }
    ERRORS.fetch_add(1, Ordering::Relaxed);
}

/// Share of the physical memory one GPU job may take at most. GPU buffers count towards the process on Apple
/// Silicon (unified memory): a 100-MP export needed 10 GB on the GPU path against 6 GB on the processor path, and a
/// 16-GB Mac started swapping. Above this share the processor computes (slower, but leaner).
pub const GPU_MEMORY_SHARE: f64 = 0.25;

/// Estimated GPU memory per image pixel of a full-resolution job (several whole f32 RGB buffers at once; measured:
/// GFX 100 S II, 102 MP, GPU path 9.9 GB peak against 6.2 GB on the processor path, ≈ 37–40 bytes per pixel more;
/// with 10 % margin). With it a 102-MP photo computes on the processor on a 16-GB Mac, a 45-MP one stays on the GPU
/// even with 8 GB.
pub const GPU_BYTES_PER_PIXEL: u64 = 44;

/// Physical memory of the machine in bytes (`None` if unknown).
pub fn physical_memory() -> Option<u64> {
    static MEM: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *MEM.get_or_init(read_physical_memory)
}

#[cfg(target_os = "macos")]
fn read_physical_memory() -> Option<u64> {
    let mut v: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    let name = c"hw.memsize";
    // SAFETY: sysctlbyname writes at most `len` bytes into `v`
    let r = unsafe { libc::sysctlbyname(name.as_ptr(), (&mut v as *mut u64).cast(), &mut len, std::ptr::null_mut(), 0) };
    (r == 0 && v > 0).then_some(v)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read_physical_memory() -> Option<u64> {
    // SAFETY: plain queries without pointers
    let (pages, size) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
    (pages > 0 && size > 0).then(|| pages as u64 * size as u64)
}

#[cfg(windows)]
fn read_physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: the structure is zeroed and carries its own length, as the call requires
    let mut s: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    s.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut s) } != 0;
    (ok && s.ullTotalPhys > 0).then_some(s.ullTotalPhys)
}

#[cfg(not(any(unix, windows)))]
fn read_physical_memory() -> Option<u64> {
    None
}

/// May a GPU job on an image of `pixels` pixels run, memory-wise? Its estimated need ([`GPU_BYTES_PER_PIXEL`])
/// must stay below [`GPU_MEMORY_SHARE`] of the physical memory; otherwise the processor computes. Unknown memory: yes.
pub fn gpu_fits_memory(pixels: usize) -> bool {
    test_lost_device();
    LAST_JOB_PIXELS.store(pixels as u64, Ordering::Relaxed);
    fits(pixels, physical_memory()) && below_ceiling(pixels as u64, CEILING.load(Ordering::Relaxed))
}

/// Largest job (pixels) the graphics card may still take this session; lowered when a job ran out of GPU memory
/// (small graphics cards, e.g. 2 GB on a GTX 1050: wgpu reports no memory size, so the budget is learned). Jobs of
/// at least this size compute on the processor.
static CEILING: AtomicU64 = AtomicU64::new(u64::MAX);
/// Size of the last job asked for in [`gpu_fits_memory`] (the one that most likely ran out of memory).
static LAST_JOB_PIXELS: AtomicU64 = AtomicU64::new(0);

fn below_ceiling(pixels: u64, ceiling: u64) -> bool {
    pixels < ceiling
}

/// Does a wgpu error message say that the GPU ran out of memory?
fn is_out_of_memory(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("out of memory") || m.contains("outofmemory")
}

/// A GPU job ran out of memory: from now on jobs of its size and larger compute on the processor (at least 1 MP
/// stays allowed, the previews).
fn note_out_of_memory() {
    let last = LAST_JOB_PIXELS.load(Ordering::Relaxed);
    let ceiling = last.max(1 << 20);
    if CEILING.fetch_min(ceiling, Ordering::Relaxed) > ceiling {
        eprintln!("GPU out of memory: jobs of {ceiling} pixels and more compute on the processor from now on");
    }
}

/// A buffer filled with `contents`, like `DeviceExt::create_buffer_init`, but without its panic when the buffer
/// cannot be mapped (out of GPU memory, lost device: "Buffer with '' label is invalid"). The failure is counted
/// as a GPU error ([`gpu_error`]); the job sees it in [`gpu_errors`] and computes on the processor.
pub fn buffer_init(device: &wgpu::Device, label: Option<&str>, contents: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let align = wgpu::COPY_BUFFER_ALIGNMENT;
    let size = ((contents.len() as u64).div_ceil(align) * align).max(align);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label, size, usage, mapped_at_creation: true });
    if test_alloc_failure() {
        gpu_error("test (GRAINEO_GPU_FAIL=alloc)", "buffer could not be mapped (simulated out of memory)");
        return buffer;
    }
    match buffer.slice(..).get_mapped_range_mut() {
        Ok(mut m) => m.slice(..contents.len()).copy_from_slice(contents),
        Err(e) => {
            gpu_error("buffer", &format!("buffer of {size} bytes could not be filled: {e:?}"));
            return buffer;
        }
    }
    buffer.unmap();
    buffer
}

/// Test hook `GRAINEO_GPU_FAIL` (only with `GRAINEO_DATA_DIR`): `alloc` – every filled GPU buffer fails as if the
/// card ran out of memory; `lost@<s>` – the computing devices count as lost s seconds after the first GPU job.
fn test_hook() -> Option<String> {
    std::env::var_os("GRAINEO_DATA_DIR")?;
    std::env::var("GRAINEO_GPU_FAIL").ok()
}

fn test_alloc_failure() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| test_hook().is_some_and(|v| v.split(',').any(|p| p.trim() == "alloc")))
}

fn test_lost_device() {
    static AT: std::sync::OnceLock<Option<std::time::Instant>> = std::sync::OnceLock::new();
    let at = AT.get_or_init(|| {
        let s: f64 = test_hook()?.split(',').find_map(|p| p.trim().strip_prefix("lost@")?.parse().ok())?;
        Some(std::time::Instant::now() + std::time::Duration::from_secs_f64(s))
    });
    if at.is_some_and(|t| std::time::Instant::now() >= t) {
        gpu_lost("test (GRAINEO_GPU_FAIL=lost)", "simulated lost device");
    }
}

fn fits(pixels: usize, memory: Option<u64>) -> bool {
    memory.is_none_or(|m| (pixels as u64).saturating_mul(GPU_BYTES_PER_PIXEL) as f64 <= m as f64 * GPU_MEMORY_SHARE)
}

/// A graphics card chosen in the settings ("Grafikkarte", key `gpuAdapter`): name plus PCI vendor and device id, so
/// the card is found again after a driver update renames it (or by name when the system reports no ids).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct AdapterChoice {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
}

/// The card chosen for this session (set once at the start; unset = automatic, wgpu's high-performance choice).
static ADAPTER_CHOICE: std::sync::OnceLock<AdapterChoice> = std::sync::OnceLock::new();

/// Set the chosen card for this session (at the start, before any GPU device is created).
pub fn set_adapter_choice(choice: AdapterChoice) {
    let _ = ADAPTER_CHOICE.set(choice);
}

/// The card chosen for this session, if any.
pub fn adapter_choice() -> Option<&'static AdapterChoice> {
    ADAPTER_CHOICE.get()
}

/// Index of `choice` among `adapters` (name, vendor, device): ids and name, then ids alone (renamed by a driver),
/// then name alone (systems without ids). `None`: the card is not there, the automatic choice applies. Pure.
pub fn pick_adapter(choice: &AdapterChoice, adapters: &[(String, u32, u32)]) -> Option<usize> {
    let ids = |v: u32, d: u32| (choice.vendor != 0 || choice.device != 0) && v == choice.vendor && d == choice.device;
    let name = |n: &str| !choice.name.trim().is_empty() && n.trim().eq_ignore_ascii_case(choice.name.trim());
    adapters
        .iter()
        .position(|(n, v, d)| ids(*v, *d) && name(n))
        .or_else(|| adapters.iter().position(|(_, v, d)| ids(*v, *d)))
        .or_else(|| adapters.iter().position(|(n, _, _)| name(n)))
}

/// The chosen card among `adapters` (plain data, so crates with another wgpu version can use it as a hook).
pub fn pick_chosen_adapter(adapters: &[(String, u32, u32)]) -> Option<usize> {
    pick_adapter(adapter_choice()?, adapters)
}

/// Every GPU device of graineo gets its card here: the chosen one when it is there, otherwise wgpu's
/// high-performance choice (as before). `backends` = those of `instance`. In the software mode
/// ([`software_render`]) no adapter is handed out at all (no backend is even asked), so a caller that forgot to ask
/// [`gpu_allowed`] still computes on the processor.
pub async fn request_adapter(instance: &wgpu::Instance, backends: wgpu::Backends) -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    if software_render() {
        // no error variant says "refused"; the callers only log it and take the processor
        return Err(wgpu::RequestAdapterError::EnvNotSet);
    }
    if adapter_choice().is_some() {
        let mut list = instance.enumerate_adapters(backends).await;
        let keys: Vec<(String, u32, u32)> = list.iter().map(|a| a.get_info()).map(|i| (i.name, i.vendor, i.device)).collect();
        if let Some(i) = pick_chosen_adapter(&keys) {
            return Ok(list.swap_remove(i));
        }
    }
    instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::{pick_adapter, AdapterChoice};

    #[test]
    fn switch_follows_the_setting() {
        super::set_gpu_allowed(false);
        assert!(!super::gpu_allowed());
        super::set_gpu_allowed(true);
        assert_eq!(super::gpu_allowed(), std::env::var("GRAINEO_GPU").as_deref() != Ok("0"));
    }

    /// A caught GPU error is counted (jobs compare before/after and fall back to the processor) and does not
    /// switch the GPU off; only a lost device does (not tested here: it would switch it off for the whole test run).
    #[test]
    fn caught_errors_are_counted() {
        let before = super::gpu_errors();
        super::gpu_error("test", "validation error");
        assert!(super::gpu_errors() > before);
        assert!(!super::LOST.load(std::sync::atomic::Ordering::Relaxed));
    }

    /// A job that ran out of GPU memory lowers the ceiling to its size: it and larger ones go to the processor.
    #[test]
    fn out_of_memory_lowers_the_ceiling() {
        assert!(super::is_out_of_memory("Out of Memory"));
        assert!(super::is_out_of_memory("Device::create_buffer: OutOfMemory"));
        assert!(!super::is_out_of_memory("Validation Error"));
        assert!(super::below_ceiling(4_000_000, u64::MAX));
        assert!(!super::below_ceiling(24_000_000, 24_000_000));
        assert!(super::below_ceiling(12_000_000, 24_000_000));
    }

    /// A 102-MP image (GFX 100) needs ≈ 4,5 GB on the GPU: on a 16-GB Mac the processor computes, on 32 GB the GPU;
    /// photos up to 45 MP stay on the GPU even with 8 GB.
    #[test]
    fn gpu_only_when_the_job_fits_a_quarter_of_memory() {
        const GB: u64 = 1 << 30;
        assert!(!super::fits(11_648 * 8_736, Some(16 * GB)));
        assert!(super::fits(11_648 * 8_736, Some(32 * GB)));
        assert!(super::fits(8_256 * 5_504, Some(8 * GB)));
        assert!(super::fits(usize::MAX, None));
        assert!(super::physical_memory().is_some_and(|m| m > GB));
    }

    fn cards() -> Vec<(String, u32, u32)> {
        vec![("Intel(R) UHD Graphics 630".into(), 0x8086, 0x3e9b), ("NVIDIA GeForce GTX 1050".into(), 0x10de, 0x1c8d), ("Apple M1".into(), 0, 0)]
    }

    #[test]
    fn chosen_adapter_found_again() {
        let nv = AdapterChoice { name: "NVIDIA GeForce GTX 1050".into(), vendor: 0x10de, device: 0x1c8d };
        assert_eq!(pick_adapter(&nv, &cards()), Some(1));
        // renamed by a driver update: the ids find it
        let renamed = AdapterChoice { name: "NVIDIA GeForce GTX 1050 (new driver)".into(), ..nv.clone() };
        assert_eq!(pick_adapter(&renamed, &cards()), Some(1));
        // no ids (e.g. Metal): by name, ignoring case and outer spaces
        let m1 = AdapterChoice { name: " apple m1".into(), vendor: 0, device: 0 };
        assert_eq!(pick_adapter(&m1, &cards()), Some(2));
        // two entries with the same ids: the one with the same name wins
        let two = vec![("Card A".into(), 1, 2), ("Card B".into(), 1, 2)];
        assert_eq!(pick_adapter(&AdapterChoice { name: "Card B".into(), vendor: 1, device: 2 }, &two), Some(1));
    }

    #[test]
    fn missing_adapter_means_automatic() {
        let gone = AdapterChoice { name: "AMD Radeon RX 580".into(), vendor: 0x1002, device: 0x67df };
        assert_eq!(pick_adapter(&gone, &cards()), None);
        assert_eq!(pick_adapter(&gone, &[]), None);
        assert_eq!(pick_adapter(&AdapterChoice::default(), &cards()), None, "an empty choice matches nothing");
    }
}
