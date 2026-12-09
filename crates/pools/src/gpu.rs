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

/// No adapter is safe to compute on (only Mesa NVK on a pre-Turing NVIDIA card, see [`crate::adapter_select`]): every
/// computing path stays on the processor this session. Set once at the start ([`check_adapters_at_start`]).
static NO_SAFE_ADAPTER: AtomicBool = AtomicBool::new(false);

/// Does this session compute on the processor because no adapter is safe (see [`NO_SAFE_ADAPTER`])?
pub fn no_safe_adapter() -> bool {
    NO_SAFE_ADAPTER.load(Ordering::Relaxed)
}

/// Was a GPU device lost this session (see [`gpu_lost`])?
pub fn lost() -> bool {
    LOST.load(Ordering::Relaxed)
}

/// May the GPU be used?
pub fn gpu_allowed() -> bool {
    if LOST.load(Ordering::Relaxed) || SOFTWARE.load(Ordering::Relaxed) || NO_SAFE_ADAPTER.load(Ordering::Relaxed) {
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
    crate::compute_path::note_fallback(crate::compute_path::Reason::GpuError);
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

/// Number of GPU errors caught so far: errors reported by wgpu ([`gpu_error`], [`gpu_lost`]) and GPU work the driver
/// discarded without any wgpu error (failed Metal command buffers, see [`absorb_failed_command_buffers`]). Every GPU
/// job compares it before and after its work and discards its result when it moved; the processor computes instead.
pub fn gpu_errors() -> u64 {
    test_discard_hook();
    absorb_failed_command_buffers();
    ERRORS.load(Ordering::Acquire)
}

/// Failed command buffers already counted in [`ERRORS`] (all, out of memory).
static FAILED_SEEN: AtomicU64 = AtomicU64::new(0);
static FAILED_OOM_SEEN: AtomicU64 = AtomicU64::new(0);

/// Command buffers the driver ended with an error (all, out of memory) – the silent case: wgpu treats them as done,
/// maps the buffers with their old contents and reports nothing. Counted by the patched wgpu-hal (Metal,
/// third_party/wgpu-hal/MODIFICATIONS.md) before the submission counts as done, so a job that waited for its work
/// sees the count already moved. Vulkan and Direct3D 12 have no such state: a failed submission there is a lost
/// device or an error that wgpu reports ([`gpu_lost`], [`gpu_error`]).
fn failed_command_buffers() -> (u64, u64) {
    #[cfg(target_os = "macos")]
    return wgpu_hal::metal::command_buffer_failures();
    #[cfg(not(target_os = "macos"))]
    return (0, 0);
}

/// Take new failed command buffers into [`ERRORS`] (log, and the memory ceiling for out-of-memory aborts).
fn absorb_failed_command_buffers() {
    let (failed, oom) = failed_command_buffers();
    let before = FAILED_SEEN.fetch_max(failed, Ordering::AcqRel);
    if failed <= before {
        return;
    }
    let n = ERRORS.fetch_add(failed - before, Ordering::AcqRel) + (failed - before);
    if oom > FAILED_OOM_SEEN.fetch_max(oom, Ordering::AcqRel) {
        note_out_of_memory();
    }
    if n <= 20 || n % 1000 == 0 {
        #[cfg(target_os = "macos")]
        let message = wgpu_hal::metal::last_command_buffer_failure();
        #[cfg(not(target_os = "macos"))]
        let message = String::new();
        eprintln!("GPU error #{n} (GPU work discarded by the driver, {} command buffer(s)), the processor computes: {message}", failed - before);
    }
}

/// Test hook: while on, all GPU computing work is dropped unrun and counted as failed, exactly as when the driver
/// aborts it silently (macOS only; elsewhere without effect). `GRAINEO_GPU_FAIL=discard` switches it on for a test
/// run.
pub fn set_discard_gpu_work(on: bool) {
    #[cfg(target_os = "macos")]
    wgpu_hal::metal::set_discard_compute_submissions(on);
    #[cfg(not(target_os = "macos"))]
    let _ = on;
}

/// Device-lost callback of a GPU device: from now on everything computes on the processor.
pub fn gpu_lost(source: &str, message: &str) {
    if !LOST.swap(true, Ordering::Relaxed) {
        eprintln!("GPU device lost ({source}), computing on the processor from now on: {message}");
    }
    crate::gpu_buffers::release_idle_buffers();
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
    let ok = fits(pixels, physical_memory()) && below_ceiling(pixels as u64, CEILING.load(Ordering::Relaxed));
    if !ok {
        crate::compute_path::note_fallback(crate::compute_path::Reason::Memory);
    }
    if ok {
        // budget beforehand: idle pooled buffers make way before the job allocates, not after an out-of-memory error
        crate::gpu_buffers::make_room((pixels as u64).saturating_mul(GPU_BYTES_PER_PIXEL));
    }
    ok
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
    crate::gpu_buffers::release_idle_buffers();
    let last = LAST_JOB_PIXELS.load(Ordering::Relaxed);
    let ceiling = last.max(1 << 20);
    if CEILING.fetch_min(ceiling, Ordering::Relaxed) > ceiling {
        eprintln!("GPU out of memory: jobs of {ceiling} pixels and more compute on the processor from now on");
    }
}

/// A shader module of graineo's own WGSL without wgpu's loop counters (`force_loop_bounding: false`); bounds checks
/// stay on.
///
/// wgpu otherwise puts a 64-bit countdown into every loop so that a loop that never ends cannot become undefined
/// behaviour for the backend compiler (a few per cent of GPU time in loop-heavy kernels).
///
/// # Safety
/// Every loop of `source` must end for any buffer contents: counting loops with a strict bound and a step ≥ 1,
/// constant bounds, or inclusive bounds that are clamped in the shader so they cannot wrap. Each caller lists its
/// audit next to the call.
pub unsafe fn trusted_shader(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    let mut checks = wgpu::ShaderRuntimeChecks::checked();
    checks.force_loop_bounding = false;
    // SAFETY: the caller guarantees that every loop ends (see above); bounds checks stay on.
    unsafe { device.create_shader_module_trusted(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) }, checks) }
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
/// card ran out of memory; `lost@<s>` – the computing devices count as lost s seconds after the first GPU job;
/// `discard` – all GPU computing work is silently dropped by the (patched) Metal backend ([`set_discard_gpu_work`]).
fn test_hook() -> Option<String> {
    std::env::var_os("GRAINEO_DATA_DIR")?;
    std::env::var("GRAINEO_GPU_FAIL").ok()
}

fn test_alloc_failure() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| test_hook().is_some_and(|v| v.split(',').any(|p| p.trim() == "alloc")))
}

fn test_discard_hook() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        if test_hook().is_some_and(|v| v.split(',').any(|p| p.trim() == "discard")) {
            eprintln!("test (GRAINEO_GPU_FAIL=discard): GPU computing work is dropped unrun");
            set_discard_gpu_work(true);
        }
    });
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

/// The card the automatic rule took at the start because another one is avoided ([`check_adapters_at_start`]); not a
/// setting, only for this session.
static AUTO_CHOICE: std::sync::OnceLock<AdapterChoice> = std::sync::OnceLock::new();

/// The card every computing device takes this session: the one chosen in the settings, else the one the automatic
/// rule took at the start (`None`: wgpu's high-performance choice).
fn session_choice() -> Option<&'static AdapterChoice> {
    adapter_choice().or(AUTO_CHOICE.get())
}

/// Apply [`crate::choose_adapter`] to the adapters the computing devices will see (`adapters`, from
/// [`check_adapters_at_start`]): the card it takes becomes the card of every computing device, including the vendored
/// crates (through [`pick_chosen_adapter`]); with only avoided adapters nothing computes on the graphics card. Returns
/// the decision for the log.
pub fn apply_compute_decision(adapters: &[crate::AdapterFacts]) -> crate::AdapterDecision {
    let d = crate::choose_adapter(adapters, adapter_choice());
    match d.pick {
        crate::AdapterPick::Use(i) if adapter_choice().is_none() => {
            let a = &adapters[i];
            let _ = AUTO_CHOICE.set(AdapterChoice { name: a.name.clone(), vendor: a.vendor, device: a.device });
        }
        crate::AdapterPick::OnlyAvoided(_) => NO_SAFE_ADAPTER.store(true, Ordering::Relaxed),
        _ => {}
    }
    d
}

/// At the start, before any GPU device (Linux; the rule only concerns Mesa's NVK): list the adapters of the backends
/// the computing devices use (`WGPU_BACKEND`, else wgpu's primary ones) and apply [`apply_compute_decision`]. Listing
/// reads the adapters' properties only, it builds no shader. Returns the decision with the listed adapters for the log
/// (`None` in the software mode, where nothing computes on the graphics card anyway).
pub fn check_adapters_at_start() -> Option<(crate::AdapterDecision, Vec<crate::AdapterFacts>)> {
    if software_render() {
        return None;
    }
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
    let backends = desc.backends;
    let instance = wgpu::Instance::new(desc);
    let facts: Vec<crate::AdapterFacts> = pollster::block_on(instance.enumerate_adapters(backends)).iter().map(|a| crate::AdapterFacts::from(&a.get_info())).collect();
    Some((apply_compute_decision(&facts), facts))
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

/// The card of this session among `adapters` (the chosen one, else the one the automatic rule took at the start; plain
/// data, so the vendored crates can use it as a hook).
pub fn pick_chosen_adapter(adapters: &[(String, u32, u32)]) -> Option<usize> {
    pick_adapter(session_choice()?, adapters)
}

/// Every GPU device of graineo gets its card here: the card of this session ([`session_choice`]) when it is there,
/// otherwise wgpu's high-performance choice (as before). `backends` = those of `instance`. In the software mode
/// ([`software_render`]) no adapter is handed out at all (no backend is even asked), so a caller that forgot to ask
/// [`gpu_allowed`] still computes on the processor.
pub async fn request_adapter(instance: &wgpu::Instance, backends: wgpu::Backends) -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    if software_render() {
        // no error variant says "refused"; the callers only log it and take the processor
        return Err(wgpu::RequestAdapterError::EnvNotSet);
    }
    if no_safe_adapter() {
        return Err(wgpu::RequestAdapterError::EnvNotSet);
    }
    if session_choice().is_some() {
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
