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

/// Has the session given up the card (repeated losses on every adapter it may use, [`crate::gpu_health`])? A single
/// loss does not do that any more: the next job opens a new device.
pub fn lost() -> bool {
    crate::gpu_health::gave_up()
}

/// May the GPU be used?
pub fn gpu_allowed() -> bool {
    // WebAssembly builds (the browser's interface and its computing core) have no GPU computing paths. Both
    // sides must answer the same here: the interface builds the Sigma base keys from it (`develop::spp::preferred_engine`)
    // and the core checks with it whether an installed base fits the settings. With the interface saying "allowed"
    // (its window draws with WebGPU) and the core "not allowed", no base ever fitted in the core and every crop came
    // from the own pipeline without Sigma's noise reduction.
    if cfg!(target_arch = "wasm32") {
        return false;
    }
    if SOFTWARE.load(Ordering::Relaxed) || NO_SAFE_ADAPTER.load(Ordering::Relaxed) || lost() {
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
    // the log line, and an out-of-memory error lowers the budget of the memory book
    crate::gpu_health::note_error(source, message, n);
}

/// Counts a GPU error without a message of its own (a loss or a timeout written by [`crate::gpu_health`]): jobs
/// running now discard their results.
pub(crate) fn count_error() {
    ERRORS.fetch_add(1, Ordering::AcqRel);
}

/// The app has shown the lost card to the user (see [`take_gpu_lost_notice`]).
static LOST_SHOWN: AtomicBool = AtomicBool::new(false);

/// `true` exactly once after the session gave up the card ([`lost`]), so the app can tell the user that it now
/// computes on the processor (slower, same results). A loss the next device recovers from is not shown.
pub fn take_gpu_lost_notice() -> bool {
    lost() && !LOST_SHOWN.swap(true, Ordering::Relaxed)
}

/// Number of GPU errors caught so far: errors reported by wgpu ([`gpu_error`], losses and timeouts in [`crate::gpu_health`]) and GPU work the driver
/// discarded without any wgpu error (failed Metal command buffers, see [`absorb_failed_command_buffers`]). Every GPU
/// job compares it before and after its work and discards its result when it moved; the processor computes instead.
pub fn gpu_errors() -> u64 {
    test_backend_hooks();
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
/// device or an error that wgpu reports ([`crate::gpu_health`], [`gpu_error`]).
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
    #[cfg(target_os = "macos")]
    let message = wgpu_hal::metal::last_command_buffer_failure();
    #[cfg(not(target_os = "macos"))]
    let message = String::new();
    let message = if oom > FAILED_OOM_SEEN.fetch_max(oom, Ordering::AcqRel) { format!("out of memory: {message}") } else { message };
    crate::gpu_health::note_error(&format!("GPU work discarded by the driver, {} command buffer(s)", failed - before), &message, n);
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

/// Test hook: from now on compute pipelines whose label contains one of `labels` are refused with an internal error, as by
/// a driver whose shader compiler rejects a shader (macOS only; elsewhere without effect). `GRAINEO_GPU_FAIL=refuse:<label>`
/// switches it on for a test run.
pub fn refuse_gpu_pipelines(labels: &[&str]) {
    #[cfg(target_os = "macos")]
    wgpu_hal::metal::set_refused_compute_pipelines(labels.iter().map(|l| l.to_string()).collect());
    #[cfg(not(target_os = "macos"))]
    let _ = labels;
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
    // the browser's computing core: its address space is all it has (caches size themselves from this)
    if let Some(space) = crate::platform::memory_space() {
        return Some(space);
    }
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
    test_faults();
    let need = (pixels as u64).saturating_mul(GPU_BYTES_PER_PIXEL);
    // the share of the machine's memory, and the card's budget (the memory book: what the card gives the process,
    // lowered by out-of-memory errors) – a job above it computes on the processor, this one only
    let ok = within_budget(pixels);
    if !ok {
        crate::compute_path::note_fallback(crate::compute_path::Reason::Memory);
    }
    if ok {
        note_job(pixels, need);
        // budget beforehand: idle pooled buffers make way before the job allocates, not after an out-of-memory error
        crate::gpu_buffers::make_room(need);
    }
    ok
}

/// Would a GPU job on an image of `pixels` pixels pass [`gpu_fits_memory`] and find room in the memory book now? The
/// share of the machine's memory, and the card's budget (the memory book: what the card gives the process, lowered by
/// out-of-memory errors) beside what is booked and cannot be given back – a job above it computes on the processor.
/// A plain question: nothing is counted, no room is made (planners ask it before they cut a job into parts that fit,
/// e.g. the look stage in tiles, `develop::look_tiles`).
pub fn gpu_job_fits(pixels: usize) -> bool {
    within_budget(pixels) && crate::gpu_ledger::process_book().could_make_room((pixels as u64).saturating_mul(GPU_BYTES_PER_PIXEL))
}

/// The rule of [`gpu_fits_memory`]: the share of the machine's memory and the card's budget.
fn within_budget(pixels: usize) -> bool {
    crate::gpu_ledger::look();
    fits(pixels, physical_memory()) && (pixels as u64).saturating_mul(GPU_BYTES_PER_PIXEL) <= crate::gpu_ledger::process_book().budget()
}

/// The most pixels of a GPU job that [`gpu_job_fits`] lets pass now.
pub fn gpu_job_pixels() -> usize {
    crate::gpu_ledger::look();
    let share = physical_memory().map_or(u64::MAX, |m| (m as f64 * GPU_MEMORY_SHARE) as u64);
    (share.min(crate::gpu_ledger::process_book().budget()) / GPU_BYTES_PER_PIXEL).min(usize::MAX as u64) as usize
}

/// Pixels and estimated bytes of the last job that got room in [`gpu_fits_memory`] or [`crate::GpuDevice::fits`]: on
/// any thread, and on this one. An error belongs to a job of its own thread; another thread's job (or one that was
/// refused and never ran) must not pass for it.
static LAST_JOB: std::sync::Mutex<(u64, u64)> = std::sync::Mutex::new((0, 0));
thread_local! {
    static OWN_JOB: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
}

/// A job of `pixels` that needs about `bytes` on the card got room.
pub(crate) fn note_job(pixels: usize, bytes: u64) {
    let job = (pixels as u64, bytes);
    OWN_JOB.with(|j| j.set(Some(job)));
    *LAST_JOB.lock().unwrap_or_else(|e| e.into_inner()) = job;
}

fn last_job() -> (u64, u64) {
    OWN_JOB.with(|j| j.get()).unwrap_or_else(|| *LAST_JOB.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Pixels of the last job of this thread that got room (log lines of card events).
pub fn last_job_pixels() -> u64 {
    last_job().0
}

/// Estimated card bytes of that job (at least 1 MP: the previews), the size an out-of-memory error is learnt from.
pub fn last_job_bytes() -> u64 {
    last_job().1.max((1 << 20) * GPU_BYTES_PER_PIXEL)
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
    match filled_buffer(device, label, contents, usage) {
        Ok(b) | Err(b) => b,
    }
}

/// [`buffer_init`] for a job that records many commands: `None` when the buffer failed (counted as a GPU error once),
/// so the job stops recording at once instead of binding the failed buffer again and again (each use of it raised an
/// error of its own: "Buffer … is invalid", "BindGroup … is invalid").
pub fn try_buffer_init(device: &wgpu::Device, label: Option<&str>, contents: &[u8], usage: wgpu::BufferUsages) -> Option<wgpu::Buffer> {
    filled_buffer(device, label, contents, usage).ok()
}

/// The filled buffer, or `Err` with the buffer that could not be filled (error counted).
fn filled_buffer(device: &wgpu::Device, label: Option<&str>, contents: &[u8], usage: wgpu::BufferUsages) -> Result<wgpu::Buffer, wgpu::Buffer> {
    let align = wgpu::COPY_BUFFER_ALIGNMENT;
    let size = ((contents.len() as u64).div_ceil(align) * align).max(align);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label, size, usage, mapped_at_creation: true });
    if test_alloc_failure() {
        gpu_error("test (GRAINEO_GPU_FAIL=alloc)", "buffer could not be mapped (simulated out of memory)");
        return Err(buffer);
    }
    match buffer.slice(..).get_mapped_range_mut() {
        Ok(mut m) => m.slice(..contents.len()).copy_from_slice(contents),
        Err(e) => {
            gpu_error("buffer", &format!("buffer of {size} bytes could not be filled: {e:?}"));
            return Err(buffer);
        }
    }
    buffer.unmap();
    Ok(buffer)
}

/// Test hook `GRAINEO_GPU_FAIL` (only with `GRAINEO_DATA_DIR`, or in a cargo test program), comma-separated:
/// - `alloc` – every filled GPU buffer fails as if the card ran out of memory;
/// - `lost@<s>` – the compute device is lost s seconds after the first GPU job (destroyed, as a driver reset leaves it;
///   the next job opens a new one); `lost-every@<s>` – every s seconds (the session moves on: other adapter, processor);
/// - `oom-lost@<s>` – as `lost@`, with wgpu's out-of-memory message (the device wgpu gives up after an out-of-memory
///   error inside its own work);
/// - `oom-once` – the next job asked for reports an out-of-memory error (budget lowered, that job on the processor);
/// - `timeout-once` – the next wait for the card runs out ([`crate::gpu_queue`]);
/// - `validation-once` – the next job asked for reports a validation error;
/// - `other` – behaves as if the computer had a second adapter ([`crate::gpu_health`]);
/// - `refuse:<label>` – compute pipelines whose label contains `<label>` are refused, as by a driver whose shader compiler
///   rejects them; `refuse:` alone refuses all ([`refuse_gpu_pipelines`]);
/// - `slow-setup@<s>` – building the shaders of a path takes that many seconds longer;
/// - `hang-open` – opening the device never comes back (waited for 1 s only);
/// - `discard` – all GPU computing work is silently dropped by the (patched) Metal backend ([`set_discard_gpu_work`]).
pub(crate) fn test_hook() -> Option<String> {
    // read once (asked by every job): set before the first GPU job
    static HOOK: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    HOOK.get_or_init(|| {
        if std::env::var_os("GRAINEO_DATA_DIR").is_none() && sysdirs::test_program_dir().is_none() {
            return None;
        }
        std::env::var("GRAINEO_GPU_FAIL").ok()
    })
    .clone()
}

/// A part of [`test_hook`]: `name` alone, or `name@<seconds>`.
fn test_part(name: &str) -> Option<Option<f64>> {
    let v = test_hook()?;
    v.split(',').map(str::trim).find_map(|p| if p == name { Some(None) } else { p.strip_prefix(name)?.strip_prefix('@')?.parse().ok().map(Some) })
}

/// `hang-<place>` of [`test_hook`]: this thread never comes back, as inside a driver that is stuck.
pub(crate) fn test_hang(place: &str) {
    if test_part(&format!("hang-{place}")).is_some() {
        loop {
            std::thread::park();
        }
    }
}

/// `slow-setup@<s>` of [`test_hook`]: building the shaders of a path takes that much longer, as with a slow compiler.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn test_slow_setup() {
    if let Some(Some(s)) = test_part("slow-setup") {
        std::thread::sleep(std::time::Duration::from_secs_f64(s));
    }
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn test_slow_setup() {}

/// The shorter patience of a simulated hang.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn test_patience() -> Option<std::time::Duration> {
    test_part("hang-open").map(|_| std::time::Duration::from_secs(1))
}

/// A one-shot part of [`test_hook`] (`oom-once`, `timeout-once`, `validation-once`): `true` the first time it is asked.
pub(crate) fn test_once(name: &'static str) -> bool {
    static TAKEN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    if test_part(name).is_none() {
        return false;
    }
    let mut t = TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    if t.contains(&name) {
        return false;
    }
    t.push(name);
    true
}

fn test_alloc_failure() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| test_hook().is_some_and(|v| v.split(',').any(|p| p.trim() == "alloc")))
}

pub(crate) fn test_backend_hooks() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        if test_hook().is_some_and(|v| v.split(',').any(|p| p.trim() == "discard")) {
            eprintln!("test (GRAINEO_GPU_FAIL=discard): GPU computing work is dropped unrun");
            set_discard_gpu_work(true);
        }
        let hook = test_hook().unwrap_or_default();
        let refused: Vec<&str> = hook.split(',').filter_map(|p| p.trim().strip_prefix("refuse:")).collect();
        if !refused.is_empty() {
            eprintln!("test (GRAINEO_GPU_FAIL=refuse): GPU pipelines are refused: {refused:?}");
            refuse_gpu_pipelines(&refused);
        }
    });
}

/// The timed and one-shot faults of [`test_hook`], asked when a job asks for room ([`gpu_fits_memory`]) and when it
/// takes the card's turn ([`crate::card::turn`]).
pub(crate) fn test_faults() {
    use std::time::Duration;
use sysdirs::clock::Instant;
    static NEXT: std::sync::Mutex<Option<Option<Instant>>> = std::sync::Mutex::new(None);
    let due = {
        let mut n = NEXT.lock().unwrap_or_else(|e| e.into_inner());
        let next = n.get_or_insert_with(|| {
            let s = test_part("lost").or(test_part("lost-every")).or(test_part("oom-lost")).flatten()?;
            Some(Instant::now() + Duration::from_secs_f64(s))
        });
        match *next {
            Some(t) if Instant::now() >= t => {
                // `lost-every`: again after the same time; the others once
                *next = test_part("lost-every").flatten().map(|s| Instant::now() + Duration::from_secs_f64(s));
                true
            }
            _ => false,
        }
    };
    if due {
        let message = if test_part("oom-lost").is_some() { "Out of memory (simulated, GRAINEO_GPU_FAIL=oom-lost)" } else { "Device is lost (simulated, GRAINEO_GPU_FAIL=lost)" };
        crate::gpu_device::simulate_loss(message);
    }
    if test_once("oom-once") {
        gpu_error("test (GRAINEO_GPU_FAIL=oom-once)", "Out of memory (simulated)");
    }
    if test_once("validation-once") {
        gpu_error("test (GRAINEO_GPU_FAIL=validation-once)", "Validation Error (simulated)");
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
pub(crate) fn session_choice() -> Option<&'static AdapterChoice> {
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
    // repeated losses moved the session to the other adapter (hybrid notebooks: the integrated graphics)
    if let Some(avoid) = crate::gpu_health::avoided() {
        let list = instance.enumerate_adapters(backends).await;
        let infos: Vec<wgpu::AdapterInfo> = list.iter().map(|a| a.get_info()).collect();
        if let Some(i) = other_adapter(&infos, &(avoid.name, avoid.vendor, avoid.device)) {
            return Ok(list.into_iter().nth(i).expect("index of the list"));
        }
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

/// The adapter to move to after repeated losses on `avoid` (name, vendor, device): another one that is not a software
/// renderer, the integrated graphics first (on a hybrid notebook the other card is the integrated one), then any.
/// `None`: there is no other. Pure (table test).
pub fn other_adapter(adapters: &[wgpu::AdapterInfo], avoid: &(String, u32, u32)) -> Option<usize> {
    let other = |a: &wgpu::AdapterInfo| a.device_type != wgpu::DeviceType::Cpu && (a.name.as_str(), a.vendor, a.device) != (avoid.0.as_str(), avoid.1, avoid.2);
    adapters
        .iter()
        .position(|a| other(a) && a.device_type == wgpu::DeviceType::IntegratedGpu)
        .or_else(|| adapters.iter().position(other))
}

#[cfg(test)]
mod tests {
    use super::{pick_adapter, AdapterChoice};

    fn info(name: &str, vendor: u32, kind: wgpu::DeviceType) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo { name: name.into(), vendor, device: 1, ..wgpu::AdapterInfo::new(kind, wgpu::Backend::Vulkan) }
    }

    /// After repeated losses on the GTX 1050 of a hybrid notebook the session moves to the Intel graphics; never to a
    /// software renderer, and not at all with one card.
    #[test]
    fn moves_to_the_other_adapter() {
        use wgpu::DeviceType::*;
        let nv = info("NVIDIA GeForce GTX 1050", 0x10de, DiscreteGpu);
        let intel = info("Intel(R) UHD Graphics 620", 0x8086, IntegratedGpu);
        let warp = info("Microsoft Basic Render Driver", 0x1414, Cpu);
        let avoid = ("NVIDIA GeForce GTX 1050".to_string(), 0x10de, 1);
        assert_eq!(super::other_adapter(&[nv.clone(), warp.clone(), intel.clone()], &avoid), Some(2));
        assert_eq!(super::other_adapter(&[nv.clone(), warp], &avoid), None);
        assert_eq!(super::other_adapter(&[nv.clone()], &avoid), None);
        let amd = info("AMD Radeon RX 580", 0x1002, DiscreteGpu);
        assert_eq!(super::other_adapter(&[nv, amd], &avoid), Some(1), "another discrete card when there is no integrated one");
    }

    #[test]
    fn switch_follows_the_setting() {
        super::set_gpu_allowed(false);
        assert!(!super::gpu_allowed());
        super::set_gpu_allowed(true);
        assert_eq!(super::gpu_allowed(), std::env::var("GRAINEO_GPU").as_deref() != Ok("0"));
    }

    /// A caught GPU error is counted (jobs compare before/after and fall back to the processor) and does not
    /// switch the GPU off.
    #[test]
    fn caught_errors_are_counted() {
        let before = super::gpu_errors();
        super::gpu_error("test", "validation error");
        assert!(super::gpu_errors() > before);
        assert!(!super::lost());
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
