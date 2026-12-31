//! The one compute device of the process.
//!
//! Every GPU path of graineo (look stage, export scaling, Quattro high-ISO chain, other RAW formats, masks …) used to
//! open its own wgpu instance, adapter and device. Now [`shared`] opens one device and queue per process; a path keeps
//! only its own shaders and pipelines (built once on that device, see [`GpuPath`]). Sharing the device lets an image
//! stay on the card between the stages of different paths ([`crate::gpu_image::GpuImage`]) and costs one device start
//! instead of several.
//!
//! The device is a value ([`GpuDevice::open`]); [`shared`] only keeps one for the process. A web worker of the
//! web version opens its own the same way, so no path may rely on a static of its own.
//!
//! What stays as before: the switch "Grafikkarte verwenden" ([`crate::gpu_allowed`], asked by each path), the card of
//! the session ([`crate::request_adapter`]), software renderers compute on the processor, errors are counted instead
//! of panicking ([`crate::gpu_error`]).
//!
//! **A lost device is replaced** (since 1.9.1, [`crate::gpu_health`]): the next caller of [`shared`] destroys it (its
//! card memory is free at once) and opens a new one, generation + 1 – on the same card, or on the other adapter after
//! repeated losses. Devices live for the process (a thread may still hold the old one; its work then fails and is
//! counted as an error), and every path builds its state again on the new device ([`GpuPath`]). Buffers kept from the
//! old device are given back through the memory book, which is one for the process ([`crate::gpu_ledger::process_book`]).

use std::sync::Mutex;
use sysdirs::clock::Instant;

/// Why no device is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoDevice {
    /// no adapter, a software renderer, or the software mode of the window: nothing to test on this machine
    NoCard,
    /// an adapter was there but the device could not be opened
    Failed(String),
    /// the shaders of this path are still being compiled: this job computes on the processor, a later one may not
    Building,
}

/// The compute device and queue every GPU path of the process shares.
pub struct GpuDevice {
    /// 1 for the first device of the process, + 1 for every device opened after a loss
    pub generation: u64,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: wgpu::AdapterInfo,
    /// limits the device was opened with (the adapter's largest buffers and bindings)
    pub limits: wgpu::Limits,
    /// largest buffer one binding may hold (min of binding size and buffer size)
    pub max_buffer: u64,
    /// the card's budget when the device opened ([`crate::gpu_ledger::card_budget`]); the book's budget
    /// ([`crate::gpu_ledger::Ledger::budget`]) is the one that counts, it also learns from out-of-memory errors
    pub budget: u64,
    /// the memory book of the process: every long-lived image-sized buffer books its bytes here ([`crate::gpu_ledger`])
    pub ledger: crate::gpu_ledger::Ledger,
    /// how long opening took (measurement, `GRAINEO_GPU_TIMING=1`)
    pub opened_in: std::time::Duration,
    /// the driver's pipeline cache, loaded from disk (Vulkan only, see [`pipeline_cache`])
    pipeline_cache: Option<PipelineCache>,
}

/// A driver pipeline cache and the file it is stored in.
struct PipelineCache {
    cache: wgpu::PipelineCache,
    file: std::path::PathBuf,
}

/// Storage buffers per shader stage every path needs at least (look stage: 8 slots + uniform; masks, rawdev: 8).
const MIN_STORAGE_BUFFERS: u32 = 8;

impl GpuDevice {
    /// Opens a device on the card of the session. Requests what the paths need together: the adapter's largest
    /// buffers and bindings, its storage buffers per stage, timestamp queries when offered, and mappable primary
    /// buffers on integrated cards (rawdev reads results without a copy there). Features that a path does not use
    /// change nothing for it.
    pub fn open() -> Result<GpuDevice, NoDevice> {
        Self::open_as(1)
    }

    /// [`GpuDevice::open`] as generation `generation` (its lost callback names it, see [`crate::gpu_health`]). Writes
    /// which adapter it took and why, with the card's memory.
    fn open_as(generation: u64) -> Result<GpuDevice, NoDevice> {
        let started = Instant::now();
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        // the graphics interface the window uses (setting "Grafikschnittstelle", WGPU_BACKEND)
        desc.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
        // no `memory_budget_thresholds`: with them wgpu answers an allocation near the budget with an out-of-memory
        // error, and for its own upload buffers (`StagingBuffer`) such an error makes wgpu-core 30 drop the whole
        // device – the memory book keeps graineo's jobs below the budget instead
        let backends = desc.backends;
        let _work = crate::ending::begin(crate::ending::Kind::Open).ok_or_else(|| NoDevice::Failed("the program is ending".into()))?;
        // Direct3D 12 keeps nothing of what its shader compiler made (patched wgpu-hal)
        #[cfg(windows)]
        if let Some(dir) = pipeline_dir() {
            wgpu_hal::dx12::set_shader_store(dir);
        }
        opening("instance");
        let instance = wgpu::Instance::new(desc);
        opening("adapter");
        crate::gpu::test_hang("open");
        let adapter = pollster::block_on(crate::request_adapter(&instance, backends)).map_err(|_| NoDevice::NoCard)?;
        let info = crate::gpu_test_card::disguise(adapter.get_info());
        opening("list of adapters");
        let (why, others) = choice_reason(&instance, backends, &info);
        // software renderers (e.g. WARP in a virtual machine): slower than the processor and unreliable; only the
        // equivalence run on a second backend (`scripts/gpu-equivalence.sh`) takes them on purpose
        if info.device_type == wgpu::DeviceType::Cpu && !equivalence::allow_software() {
            return Err(NoDevice::NoCard);
        }
        equivalence::check_adapter(&info)?;
        let offered = adapter.limits();
        if offered.max_storage_buffers_per_shader_stage < MIN_STORAGE_BUFFERS {
            return Err(NoDevice::NoCard);
        }
        let mut limits = wgpu::Limits::default();
        limits.max_storage_buffer_binding_size = offered.max_storage_buffer_binding_size;
        limits.max_buffer_size = offered.max_buffer_size;
        limits.max_storage_buffers_per_shader_stage = offered.max_storage_buffers_per_shader_stage;
        // group memory as the card offers it (32 KB on Apple and most desktop cards, 16 KB guaranteed): the network
        // kernels (nn_gpu) stage larger tiles where there is room
        limits.max_compute_workgroup_storage_size = offered.max_compute_workgroup_storage_size.max(limits.max_compute_workgroup_storage_size);
        // the film simulation (spektrafilm) computes on this device too: its kernels use groups of 1024
        limits.max_compute_invocations_per_workgroup = offered.max_compute_invocations_per_workgroup.max(limits.max_compute_invocations_per_workgroup);
        limits.max_compute_workgroup_size_x = offered.max_compute_workgroup_size_x.max(limits.max_compute_workgroup_size_x);
        let features = adapter.features();
        let direct = info.device_type == wgpu::DeviceType::IntegratedGpu && features.contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
        // subgroups where the card has them: the NLM/BM3D noise reduction of the Sigma preparation (x3fuse-core)
        // computes on this device and picks its far faster subgroup kernel only when the device has the feature
        // (without it ≈ 6 × slower, sd Quattro above ISO 100 and Classic opened 1.5–2.7 × slower); x3fuse-core falls
        // back to its portable kernel by itself
        let subgroups = features & wgpu::Features::SUBGROUP;
        let request = |subgroups: wgpu::Features| {
            let cache_file = pipeline_cache_file(&info, subgroups).filter(|_| features.contains(wgpu::Features::PIPELINE_CACHE));
            let required_features = (if direct { wgpu::Features::MAPPABLE_PRIMARY_BUFFERS } else { wgpu::Features::empty() })
                | (features & wgpu::Features::TIMESTAMP_QUERY)
                | subgroups
                | (if cache_file.is_some() { wgpu::Features::PIPELINE_CACHE } else { wgpu::Features::empty() });
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("graineo compute"),
                required_features,
                required_limits: limits.clone(),
                memory_hints: memory_hints(&adapter),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                trace: wgpu::Trace::Off,
                default_queue: wgpu::QueueDescriptor { label: Some("graineo compute") },
            }))
            .map(|d| (d, cache_file))
        };
        opening("device");
        // a driver that lists subgroups but refuses them: the device without (the noise reduction's portable kernel)
        let ((device, queue), cache_file) = match request(subgroups) {
            Err(_) if !subgroups.is_empty() => request(wgpu::Features::empty()),
            r => r,
        }
        .map_err(|e| NoDevice::Failed(e.to_string()))?;
        // wgpu ends the thread with a panic on an uncaught GPU error: count it instead (the job falls back to the
        // processor, see `gpu_errors`); a lost device switches every GPU path off
        device.on_uncaptured_error(std::sync::Arc::new(|e: wgpu::Error| crate::gpu_error("compute device", &e.to_string())));
        // a lost device is replaced by the next job (gpu_health); `Destroyed` is our own replacing
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                crate::gpu_health::note_loss(generation, "compute device", &format!("{reason:?}: {message}"));
            }
        });
        let ledger = crate::gpu_ledger::process_book().clone();
        let max_buffer = (limits.max_storage_buffer_binding_size as u64).min(limits.max_buffer_size);
        opening("card memory");
        let native = card_memory(&device, info.backend);
        let budget = crate::gpu_ledger::test_budget().unwrap_or_else(|| crate::gpu_ledger::card_budget(info.device_type, crate::physical_memory(), native.map(|m| m.0)));
        crate::gpu_health::device_opened(generation, &info, &why, others, budget, native);
        ledger.set_meter(meter(&device, &info));
        let opened_in = started.elapsed();
        if crate::gpu_timing::enabled() {
            eprintln!("gpu timing: device open {:.1} ms ({}, {:?}, budget {} MB)", opened_in.as_secs_f64() * 1e3, info.name, info.backend, budget >> 20);
        }
        let pipeline_cache = cache_file.map(|file| {
            let data = sysdirs::vfs::read(&file).ok();
            // SAFETY: the data is what `get_data` of a cache with the same key (adapter, driver) wrote, or nothing;
            // with `fallback` a stale or damaged file gives an empty cache instead of an error
            let cache = unsafe { device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor { label: Some("graineo pipelines"), data: data.as_deref(), fallback: true }) };
            PipelineCache { cache, file }
        });
        crate::gpu_test_card::occupy(&device);
        Ok(GpuDevice { generation, device, queue, info, limits, max_buffer, budget, ledger, opened_in, pipeline_cache })
    }

    /// The card's own memory now, as the native API reports it: (budget, usage).
    pub fn card_memory(&self) -> Option<(u64, Option<u64>)> {
        card_memory(&self.device, self.info.backend)
    }

    /// May a job take `bytes` more on the card? Below the largest buffer, within the learnt out-of-memory ceiling
    /// ([`crate::gpu_fits_memory`] for `pixels`), and within the budget together with everything booked
    /// ([`crate::gpu_ledger`]; resting buffers of other owners are given back first to make room).
    pub fn fits(&self, bytes: u64, largest_buffer: u64, pixels: usize) -> bool {
        let ok = largest_buffer <= self.max_buffer && crate::gpu_fits_memory(pixels) && self.ledger.make_room(bytes);
        if ok {
            crate::gpu::note_job(pixels, bytes.max((pixels as u64).saturating_mul(crate::GPU_BYTES_PER_PIXEL)));
        } else {
            crate::compute_path::note_fallback(crate::compute_path::Reason::Memory);
        }
        ok
    }

    /// Could a job of `bytes` (largest buffer `largest_buffer`, image of `pixels`) fit the card at all: below the largest
    /// buffer, the budget of one job ([`crate::gpu_job_fits`]) and the whole budget? A plain question for a planner
    /// that has a smaller way on the card when the answer is no (the geometry in bands): nothing is counted, nothing is
    /// given back; what is booked now is left to [`Self::fits`].
    pub fn would_fit(&self, bytes: u64, largest_buffer: u64, pixels: usize) -> bool {
        largest_buffer <= self.max_buffer && crate::gpu_job_fits(pixels) && bytes <= self.ledger.budget()
    }

    /// Does the device read mapped primary buffers directly (integrated cards)?
    pub fn direct_mapping(&self) -> bool {
        self.device.features().contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
    }
}

/// The card's own memory as the native API reports it (patched wgpu-hal, `Device::local_memory`; wgpu itself reports
/// no memory size): (the budget the system gives the process, its usage now). Metal, Vulkan, Direct3D 12; `None`
/// elsewhere or when the API says nothing. WebAssembly has no wgpu-hal (and no GPU compute device): always `None`.
#[cfg(target_arch = "wasm32")]
pub fn card_memory(_device: &wgpu::Device, _backend: wgpu::Backend) -> Option<(u64, Option<u64>)> {
    None
}

/// The card's own memory, see the WebAssembly form above.
#[cfg(not(target_arch = "wasm32"))]
pub fn card_memory(device: &wgpu::Device, backend: wgpu::Backend) -> Option<(u64, Option<u64>)> {
    // SAFETY: the hal device is only read (two queries), never used to create or destroy anything
    let m: Option<wgpu_hal::LocalMemory> = unsafe {
        match backend {
            #[cfg(target_os = "macos")]
            wgpu::Backend::Metal => device.as_hal::<wgpu_hal::api::Metal>().and_then(|d| d.local_memory()),
            #[cfg(any(not(target_os = "macos"), feature = "vulkan-portability"))]
            wgpu::Backend::Vulkan => device.as_hal::<wgpu_hal::api::Vulkan>().and_then(|d| d.local_memory()),
            #[cfg(windows)]
            wgpu::Backend::Dx12 => device.as_hal::<wgpu_hal::api::Dx12>().and_then(|d| d.local_memory()),
            _ => None,
        }
    };
    m.map(|m| (m.budget, m.usage))
}

/// How the memory book reads the card's usage ([`crate::gpu_ledger::Meter`]): discrete cards under Vulkan and
/// Direct3D 12 that report it. Integrated cards share the machine's memory, and on the Mac the system pages for the
/// app: there the book plans with its share as before.
fn meter(device: &wgpu::Device, info: &wgpu::AdapterInfo) -> Option<crate::gpu_ledger::Meter> {
    let backend = info.backend;
    if info.device_type != wgpu::DeviceType::DiscreteGpu || !matches!(backend, wgpu::Backend::Vulkan | wgpu::Backend::Dx12) {
        return None;
    }
    let device = device.clone();
    let read = move || match card_memory(&device, backend)? {
        (budget, Some(usage)) => Some(crate::gpu_ledger::Reading { budget, usage }),
        _ => None,
    };
    read().is_some().then(|| std::sync::Arc::new(read) as crate::gpu_ledger::Meter)
}

/// Cards with at most this much memory of their own get small allocator blocks ([`memory_hints`]).
const SMALL_CARD: u64 = 4 << 30;

/// How wgpu's allocator (Vulkan, Direct3D 12) takes memory on `adapter`, for the compute device and the window's. Its
/// default serves every buffer of up to 256 MB from blocks of 128 and 256 MB and never gives the last one back: the
/// 150-MB buffers of a 12-MP photo then take 256 MB each, twice what the job was planned with, and an idle device
/// still holds its blocks. On a small discrete card: blocks of 8–64 MB, larger buffers exactly their size.
pub fn memory_hints(adapter: &wgpu::Adapter) -> wgpu::MemoryHints {
    let info = crate::gpu_test_card::disguise(adapter.get_info());
    if info.device_type == wgpu::DeviceType::DiscreteGpu && own_memory(adapter, info.backend).is_some_and(|m| m <= SMALL_CARD) {
        wgpu::MemoryHints::MemoryUsage
    } else {
        wgpu::MemoryHints::Performance
    }
}

/// The adapter's own memory in bytes, before a device is open (Vulkan, Direct3D 12).
#[cfg(target_arch = "wasm32")]
fn own_memory(_adapter: &wgpu::Adapter, _backend: wgpu::Backend) -> Option<u64> {
    None
}

/// The adapter's own memory in bytes, before a device is open (Vulkan, Direct3D 12).
#[cfg(not(target_arch = "wasm32"))]
fn own_memory(adapter: &wgpu::Adapter, backend: wgpu::Backend) -> Option<u64> {
    match backend {
        // SAFETY: the hal adapter is only asked for its description
        #[cfg(any(not(target_os = "macos"), feature = "vulkan-portability"))]
        wgpu::Backend::Vulkan => unsafe { adapter.as_hal::<wgpu_hal::api::Vulkan>() }.map(|a| a.local_memory_size()),
        // SAFETY: as above
        #[cfg(windows)]
        wgpu::Backend::Dx12 => unsafe { adapter.as_hal::<wgpu_hal::api::Dx12>() }.and_then(|a| a.local_memory_size()),
        _ => {
            let _ = adapter;
            None
        }
    }
}

/// Why the adapter `info` was taken (log line of the device, report), with the others the backends offer, and how
/// many usable others there are (not software renderers, another adapter than `info`).
fn choice_reason(instance: &wgpu::Instance, backends: wgpu::Backends, info: &wgpu::AdapterInfo) -> (String, usize) {
    let why = if crate::gpu_health::avoided().is_some() {
        "the other adapter after repeated losses"
    } else if crate::adapter_choice().is_some() {
        "setting \"Grafikkarte\""
    } else if crate::gpu::session_choice().is_some() {
        "automatic rule at the start"
    } else {
        "automatic, high performance (wgpu: the discrete card on a hybrid notebook)"
    };
    let infos: Vec<wgpu::AdapterInfo> = pollster::block_on(instance.enumerate_adapters(backends)).iter().map(|a| a.get_info()).collect();
    let usable = infos.iter().filter(|a| a.device_type != wgpu::DeviceType::Cpu && (a.name.as_str(), a.vendor, a.device) != (info.name.as_str(), info.vendor, info.device)).count();
    let others: Vec<String> = infos.iter().filter(|a| (a.name.as_str(), a.backend) != (info.name.as_str(), info.backend)).map(|a| format!("{} ({:?}, {:?})", a.name, a.backend, a.device_type)).collect();
    let text = if others.is_empty() { why.to_string() } else { format!("{why}; others: {}", others.join(", ")) };
    (text, usable)
}

/// The file of the driver's pipeline cache for this adapter and driver: `<cache>/gpu-pipelines/<key>` in the app's
/// cache folder ([`sysdirs::app_cache_dir`]; a cargo test program uses its own temp folder). `None` where wgpu keeps
/// no such cache (every backend but Vulkan) or no cache folder is known.
/// File of the driver's pipeline cache for this adapter and driver; `subgroups`: the device has
/// `Features::SUBGROUP` (pipelines compiled with other device features are kept apart).
fn pipeline_cache_file(info: &wgpu::AdapterInfo, subgroups: wgpu::Features) -> Option<std::path::PathBuf> {
    let key = wgpu::util::pipeline_cache_key(info)?;
    let key = if subgroups.is_empty() { key } else { format!("{key}-subgroups") };
    Some(pipeline_dir()?.join(key))
}

/// `<cache>/gpu-pipelines`: what drivers and compilers made of graineo's shaders on this computer.
fn pipeline_dir() -> Option<std::path::PathBuf> {
    let base = match sysdirs::test_program_dir() {
        Some(d) => d.join("cache"),
        None => sysdirs::app_cache_dir(sysdirs::APP)?,
    };
    Some(base.join("gpu-pipelines"))
}

/// The driver's pipeline cache of the shared device, for `ComputePipelineDescriptor::cache` of every path: `None`
/// without one (Metal, DX12, no device yet). Pipelines built with it start from the compiled code of an earlier run.
pub fn pipeline_cache() -> Option<&'static wgpu::PipelineCache> {
    opened().and_then(|d| d.pipeline_cache.as_ref()).map(|c| &c.cache)
}

/// Writes the pipeline cache of the shared device to its file (after the warm-up, see [`crate::gpu_warm`]); a
/// no-op without one. Written to a temporary file first, so a crash never leaves half a cache.
pub fn save_pipeline_cache() {
    let Some(c) = opened().and_then(|d| d.pipeline_cache.as_ref()) else { return };
    let Some(data) = c.cache.get_data() else { return };
    let Some(dir) = c.file.parent() else { return };
    let tmp = c.file.with_extension("tmp");
    let written = sysdirs::vfs::create_dir_all(dir).and_then(|_| sysdirs::vfs::write(&tmp, &data)).and_then(|_| sysdirs::vfs::rename(&tmp, &c.file));
    if let Err(e) = written {
        eprintln!("gpu pipeline cache: not stored: {e}");
    } else if crate::gpu_timing::enabled() {
        eprintln!("gpu timing: pipeline cache stored, {} KB", data.len() >> 10);
    }
}

/// The device in use and what is known about opening one.
#[derive(Default)]
struct Slot {
    /// the device in use (devices live for the process: threads may still hold an older one)
    dev: Option<&'static GpuDevice>,
    /// the first device could not be opened: no card (as before, asked once)
    failed: Option<&'static NoDevice>,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot { dev: None, failed: None });
static NO_CARD: NoDevice = NoDevice::NoCard;

fn slot() -> std::sync::MutexGuard<'static, Slot> {
    SLOT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The device of the process, opened on first use (marked as a wait while it opens) and opened again after a loss
/// ([`crate::gpu_health`]: the same card, the other adapter, or no card any more). `Err(NoCard)` without a usable card.
/// Does not ask the switch "Grafikkarte verwenden" – each path asks [`crate::gpu_allowed`] before a job.
pub fn shared() -> Result<&'static GpuDevice, &'static NoDevice> {
    equivalence::required(current_or_open())
}

/// Does the device in use compute through Direct3D 12?
pub(crate) fn on_direct3d() -> bool {
    opened().is_some_and(|d| d.info.backend == wgpu::Backend::Dx12)
}

/// The step the opening of a device has reached (named in the log when it does not come back).
static OPENING: Mutex<&str> = Mutex::new("start");

/// Notes the step that begins now; with `GRAINEO_GPU_TIMING=1` written at once, so that the log shows where a driver stops.
fn opening(step: &'static str) {
    *OPENING.lock().unwrap_or_else(|e| e.into_inner()) = step;
    if crate::gpu_timing::enabled() {
        eprintln!("[{}] gpu timing: device open: {step} ...", crate::gpu_timing::stamp());
    }
}

/// How long a driver may take to open a device. It takes well below a second; after this it is taken for stuck.
const OPEN_PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

/// [`GpuDevice::open_as`] on a thread of its own, waited for at most [`OPEN_PATIENCE`]: a driver whose call never returns
/// would hold every job of the session (seen on Direct3D 12 with a card in trouble). The session then computes on the
/// processor; the thread stays behind, and the device it may still open is dropped.
#[cfg(not(target_arch = "wasm32"))]
fn open_patiently(generation: u64) -> Result<GpuDevice, NoDevice> {
    let patience = crate::gpu::test_patience().unwrap_or(OPEN_PATIENCE);
    let (tx, rx) = std::sync::mpsc::channel();
    let opener = std::thread::Builder::new().name("gpu-open".into()).spawn(move || {
        let _ = tx.send(GpuDevice::open_as(generation));
    });
    if opener.is_err() {
        return GpuDevice::open_as(generation);
    }
    match rx.recv_timeout(patience) {
        Ok(opened) => opened,
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(NoDevice::Failed("opening the device panicked".into())),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            let step = *OPENING.lock().unwrap_or_else(|e| e.into_inner());
            let text = format!("the driver did not come back within {} s (step: {step})", patience.as_secs());
            crate::gpu_health::open_stuck(&text);
            Err(NoDevice::Failed(text))
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn open_patiently(generation: u64) -> Result<GpuDevice, NoDevice> {
    GpuDevice::open_as(generation)
}

fn current_or_open() -> Result<&'static GpuDevice, &'static NoDevice> {
    let mut s = slot();
    if let Some(d) = s.dev {
        if crate::gpu_health::alive(d.generation) {
            return Ok(d);
        }
    }
    if let Some(e) = s.failed {
        return Err(e);
    }
    // opening one more device after the session gave up the card: none
    if crate::gpu_health::gave_up() {
        return Err(&NO_CARD);
    }
    let _mark = crate::wait::enter_setup("device");
    crate::gpu::test_backend_hooks();
    // a lost device: destroy it (its buffers free the card's memory at once; its callback says `Destroyed`)
    let mut generation = s.dev.map_or(0, |d| d.generation);
    if let Some(old) = s.dev.take() {
        old.device.destroy();
    }
    // a new device; one that cannot be opened counts as a loss on that adapter (the session moves on)
    for _ in 0..4 {
        generation += 1;
        match open_patiently(generation) {
            Ok(d) => {
                let d: &'static GpuDevice = Box::leak(Box::new(d));
                s.dev = Some(d);
                return Ok(d);
            }
            Err(_) if crate::gpu_health::gave_up() => return Err(&NO_CARD),
            Err(e) if generation == 1 => {
                let e: &'static NoDevice = Box::leak(Box::new(e));
                s.failed = Some(e);
                return Err(e);
            }
            Err(e) => {
                let text = match &e {
                    NoDevice::NoCard | NoDevice::Building => "no adapter".to_string(),
                    NoDevice::Failed(t) => t.clone(),
                };
                if crate::gpu_health::open_failed(&text) == crate::gpu_health::Next::Processor {
                    return Err(&NO_CARD);
                }
            }
        }
    }
    Err(&NO_CARD)
}

/// Test hook (`GRAINEO_GPU_FAIL=lost@…`, and the recovery tests): the device in use is lost as a driver reset leaves
/// it – reported with `message` and destroyed; the next job opens a new one.
pub fn simulate_loss(message: &str) {
    let Some(d) = opened() else { return };
    crate::gpu_health::note_loss(d.generation, "compute device", message);
    // destroyed by the next caller of `shared` (as after a real loss), so this thread's job fails like a real one
    d.device.destroy();
}

/// Switches of the equivalence run on a chosen backend (`scripts/gpu-equivalence.sh`): there a test that would be
/// skipped for want of a card must fail instead, and the device must be the requested one, never a silent fallback.
mod equivalence {
    use super::{GpuDevice, NoDevice};

    /// `GRAINEO_GPU_EQUIVALENCE=<backend>` (`metal`, `vulkan`, `dx12`, `gl`): the backend the device must use.
    fn wanted() -> Option<String> {
        std::env::var("GRAINEO_GPU_EQUIVALENCE").ok().filter(|v| !v.is_empty()).map(|v| v.to_ascii_lowercase())
    }

    /// Software renderers (lavapipe, WARP) count as a device in the equivalence run only.
    pub fn allow_software() -> bool {
        wanted().is_some() && std::env::var("GRAINEO_GPU_ALLOW_SOFTWARE").as_deref() == Ok("1")
    }

    /// Wrong backend → no device (and [`required`] fails the test). Names the adapter once on stderr.
    pub fn check_adapter(info: &wgpu::AdapterInfo) -> Result<(), NoDevice> {
        let Some(want) = wanted() else { return Ok(()) };
        let got = format!("{:?}", info.backend).to_ascii_lowercase();
        eprintln!("gpu-equivalence adapter: {} | backend {} | type {:?} | driver {} {}", info.name, got, info.device_type, info.driver, info.driver_info);
        if got != want {
            return Err(NoDevice::Failed(format!("backend {got} instead of {want}")));
        }
        Ok(())
    }

    /// In the equivalence run a missing device is an error, not a skip.
    pub fn required(r: Result<&'static GpuDevice, &'static NoDevice>) -> Result<&'static GpuDevice, &'static NoDevice> {
        // a session that gave the card up on purpose (the recovery test) has none, rightly
        if let (Some(want), Err(e), false) = (wanted(), &r, crate::gpu_health::gave_up()) {
            panic!("gpu-equivalence: no {want} device ({e:?}); refusing to skip");
        }
        r
    }
}

/// Did opening the device of the process fail (no usable card)? Never opens it.
pub fn failed() -> bool {
    SLOT.try_lock().is_ok_and(|s| s.failed.is_some())
}

/// Room on the compute device for a job of `bytes` more, as the memory book stands now (a look: nothing is booked or
/// given back). Without an open device: yes (the job opens it or computes on the processor).
pub fn room(bytes: u64) -> bool {
    crate::gpu_ledger::look();
    opened().is_none_or(|d| d.ledger.has_room(bytes))
}

/// The device of the process if it is open and not lost (never opens it; `None` while one is being opened).
pub fn opened() -> Option<&'static GpuDevice> {
    let d = SLOT.try_lock().ok()?.dev?;
    crate::gpu_health::alive(d.generation).then_some(d)
}

/// A GPU path's own state on the shared device (shaders, pipelines, buffer pool), built once per device: after a lost
/// device was replaced ([`shared`]) the next call builds it again on the new one (the old state lives on for threads
/// that still hold it).
///
/// Keeps "no card" and "the path's setup failed" apart: a broken shader is a bug, and a test must fail on it
/// ([`GpuPath::for_test`]) instead of being skipped like on a machine without a card.
///
/// Building never holds a job up for long ([`SETUP_PATIENCE`]).
pub struct GpuPath<T: 'static> {
    label: &'static str,
    cell: Mutex<PathCell<T>>,
    changed: std::sync::Condvar,
}

struct PathCell<T: 'static> {
    /// the device generation `state` belongs to
    generation: u64,
    state: PathState<T>,
}

enum PathState<T: 'static> {
    Empty,
    /// a thread builds it since then
    Building(Instant),
    Done(&'static Result<T, NoDevice>),
}

/// How long a job waits for a path's shaders. The compiler of Direct3D 12 can take most of a minute for one of them (and
/// keeps nothing for the next start); the job then computes on the processor, later ones take the card.
const SETUP_PATIENCE: std::time::Duration = std::time::Duration::from_secs(2);
static BUILDING: NoDevice = NoDevice::Building;

thread_local! {
    static WAITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
static ALL_WAIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This thread waits for a path's setup however long it takes (warm-up, tests).
pub(crate) fn wait_for_setups_here(on: bool) -> bool {
    WAITS.with(|w| w.replace(on))
}

/// Every thread of this process waits for setups (measuring programs, whose jobs must run where they were asked to).
pub fn wait_for_setups() {
    ALL_WAIT.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn patient() -> bool {
    WAITS.with(|w| w.get()) || ALL_WAIT.load(std::sync::atomic::Ordering::Relaxed) || sysdirs::test_program_dir().is_some()
}

impl<T: Sync + 'static> GpuPath<T> {
    pub const fn new(label: &'static str) -> Self {
        GpuPath { label, cell: Mutex::new(PathCell { generation: 0, state: PathState::Empty }), changed: std::sync::Condvar::new() }
    }

    fn cell(&self) -> std::sync::MutexGuard<'_, PathCell<T>> {
        self.cell.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The path's state, or why there is none. `build` gets the shared device and returns
    /// [`NoDevice::Failed`] when a shader or pipeline cannot be built (see [`validated`]), [`NoDevice::NoCard`] when
    /// the card lacks something the path needs (it then computes on the processor like without a card).
    /// It is built on a thread of its own; a caller waits [`SETUP_PATIENCE`] from its start, then gets
    /// [`NoDevice::Building`] and computes this job on the processor.
    pub fn state(&'static self, build: impl FnOnce(&'static GpuDevice) -> Result<T, NoDevice> + Send + 'static) -> Result<&'static T, &'static NoDevice> {
        self.state_within(build, SETUP_PATIENCE)
    }

    fn state_within(&'static self, build: impl FnOnce(&'static GpuDevice) -> Result<T, NoDevice> + Send + 'static, patience: std::time::Duration) -> Result<&'static T, &'static NoDevice> {
        let dev = shared()?;
        let mut cell = self.cell();
        if cell.generation != dev.generation {
            *cell = PathCell { generation: dev.generation, state: PathState::Empty };
        }
        if matches!(cell.state, PathState::Empty) {
            cell.state = PathState::Building(Instant::now());
            drop(cell);
            self.start(dev, build);
            cell = self.cell();
        }
        let _mark = matches!(cell.state, PathState::Building(_)).then(|| crate::wait::enter_setup(self.label));
        loop {
            // a lost device was replaced meanwhile: this job's device is gone
            if cell.generation != dev.generation {
                return Err(&BUILDING);
            }
            let since = match cell.state {
                PathState::Done(r) => return r.as_ref(),
                PathState::Building(since) => since,
                PathState::Empty => return Err(&BUILDING),
            };
            if patient() {
                cell = self.changed.wait(cell).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            let Some(left) = patience.checked_sub(since.elapsed()).filter(|d| !d.is_zero()) else { return Err(&BUILDING) };
            cell = self.changed.wait_timeout(cell, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Builds the state for `dev`, on a thread where there are threads.
    fn start(&'static self, dev: &'static GpuDevice, build: impl FnOnce(&'static GpuDevice) -> Result<T, NoDevice> + Send + 'static) {
        let work = move || {
            let started = Instant::now();
            let built = match crate::ending::begin(crate::ending::Kind::Setup) {
                None => Err(NoDevice::Failed("the program is ending".into())),
                Some(_work) => {
                    crate::gpu::test_slow_setup();
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(dev))).unwrap_or_else(|_| Err(NoDevice::Failed("the setup panicked".into())))
                }
            };
            if let Err(NoDevice::Failed(e)) = &built {
                eprintln!("{}: GPU setup failed, the processor computes: {e}", self.label);
            }
            if crate::gpu_timing::enabled() {
                eprintln!("gpu timing: {} setup {:.1} ms (device #{})", self.label, started.elapsed().as_secs_f64() * 1e3, dev.generation);
            }
            let built: &'static Result<T, NoDevice> = Box::leak(Box::new(built));
            let mut cell = self.cell();
            if cell.generation == dev.generation {
                cell.state = PathState::Done(built);
            }
            drop(cell);
            self.changed.notify_all();
        };
        #[cfg(target_arch = "wasm32")]
        work();
        #[cfg(not(target_arch = "wasm32"))]
        if std::thread::Builder::new().name("gpu-setup".into()).spawn(work).is_err() {
            let mut cell = self.cell();
            cell.state = PathState::Empty;
        }
    }

    /// The path's state if it was built already for the device in use (never builds it).
    pub fn ready(&self) -> Option<&'static T> {
        let dev = opened()?;
        let cell = self.cell.try_lock().ok()?;
        match cell.state {
            PathState::Done(r) if cell.generation == dev.generation => r.as_ref().ok(),
            _ => None,
        }
    }

    /// The path's state, `None` without a card or after a failed setup (the processor computes).
    pub fn get(&'static self, build: impl FnOnce(&'static GpuDevice) -> Result<T, NoDevice> + Send + 'static) -> Option<&'static T> {
        self.state(build).ok()
    }

    /// For tests: `None` (skip) only when this machine has no card; a failed setup (broken shader) panics.
    pub fn for_test(&'static self, build: impl FnOnce(&'static GpuDevice) -> Result<T, NoDevice> + Send + 'static) -> Option<&'static T> {
        let before = wait_for_setups_here(true);
        let state = self.state(build);
        wait_for_setups_here(before);
        match state {
            Ok(t) => Some(t),
            Err(NoDevice::NoCard) => {
                eprintln!("{}: no graphics card, skipped", self.label);
                None
            }
            Err(e) => panic!("{}: GPU setup failed: {e:?}", self.label),
        }
    }
}

/// Builds shader modules and pipelines inside an error scope: [`NoDevice::Failed`] when wgpu or the driver's shader
/// compiler rejects one ([`crate::gpu_scope::ErrorScope`]).
pub fn validated<T>(device: &wgpu::Device, build: impl FnOnce() -> T) -> Result<T, NoDevice> {
    let scope = crate::gpu_scope::ErrorScope::open(device);
    let built = build();
    match scope.pop() {
        Some(e) => Err(NoDevice::Failed(e.to_string())),
        None => Ok(built),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_shader_is_a_setup_failure_not_a_missing_card() {
        static PATH: GpuPath<wgpu::ShaderModule> = GpuPath::new("broken-shader test");
        let Ok(_) = shared() else { return };
        let r = PATH.state(|dev| validated(&dev.device, || dev.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl("fn broken( {".into()) })));
        assert!(matches!(r, Err(NoDevice::Failed(_))), "a shader that does not compile must be reported as a failure");
    }

    /// Measurement: opening one shared device against opening one device per path (five before 1.9.0).
    /// `cargo test -p pools --release -- --ignored device_start --nocapture`
    #[test]
    #[ignore]
    fn device_start() {
        for _ in 0..2 {
            let t = Instant::now();
            let one = GpuDevice::open();
            let single = t.elapsed();
            let t = Instant::now();
            let five: Vec<_> = (0..5).map(|_| GpuDevice::open()).collect();
            let all = t.elapsed();
            eprintln!("device start: one {:.1} ms, five {:.1} ms (ok: {} / {})", single.as_secs_f64() * 1e3, all.as_secs_f64() * 1e3, one.is_ok(), five.iter().filter(|d| d.is_ok()).count());
        }
    }
}
