//! The one compute device of the process.
//!
//! Every GPU path of graineo (look stage, export scaling, Quattro high-ISO chain, other RAW formats, masks …) used to
//! open its own wgpu instance, adapter and device. Now [`shared`] opens one device and queue per process; a path keeps
//! only its own shaders and pipelines (built once on that device, see [`GpuPath`]). Sharing the device lets an image
//! stay on the card between the stages of different paths ([`crate::gpu_image::GpuImage`]) and costs one device start
//! instead of several.
//!
//! The device is a value ([`GpuDevice::open`]); [`shared`] only keeps one for the process. A web worker (plan for the
//! web version, section 6) opens its own the same way, so no path may rely on a static of its own.
//!
//! What stays as before: the switch "Grafikkarte verwenden" ([`crate::gpu_allowed`], asked by each path), the card of
//! the session ([`crate::request_adapter`]), software renderers compute on the processor, errors are counted instead
//! of panicking ([`crate::gpu_error`]), a lost device switches every path to the processor ([`crate::gpu_lost`]).

use std::sync::OnceLock;
use std::time::Instant;

/// Why no device is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoDevice {
    /// no adapter, a software renderer, or the software mode of the window: nothing to test on this machine
    NoCard,
    /// an adapter was there but the device could not be opened
    Failed(String),
}

/// The compute device and queue every GPU path of the process shares.
pub struct GpuDevice {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: wgpu::AdapterInfo,
    /// limits the device was opened with (the adapter's largest buffers and bindings)
    pub limits: wgpu::Limits,
    /// largest buffer one binding may hold (min of binding size and buffer size)
    pub max_buffer: u64,
    /// bytes of card memory all booked buffers may take together ([`GpuDevice::fits`], [`GpuDevice::ledger`])
    pub budget: u64,
    /// the memory book: every long-lived image-sized buffer books its bytes here ([`crate::gpu_ledger`])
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
        let started = Instant::now();
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        // the graphics interface the window uses (setting "Grafikschnittstelle", WGPU_BACKEND)
        desc.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
        let backends = desc.backends;
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(crate::request_adapter(&instance, backends)).map_err(|_| NoDevice::NoCard)?;
        let info = adapter.get_info();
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
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                trace: wgpu::Trace::Off,
            }))
            .map(|d| (d, cache_file))
        };
        // a driver that lists subgroups but refuses them: the device without (the noise reduction's portable kernel)
        let ((device, queue), cache_file) = match request(subgroups) {
            Err(_) if !subgroups.is_empty() => request(wgpu::Features::empty()),
            r => r,
        }
        .map_err(|e| NoDevice::Failed(e.to_string()))?;
        // wgpu ends the thread with a panic on an uncaught GPU error: count it instead (the job falls back to the
        // processor, see `gpu_errors`); a lost device switches every GPU path off
        device.on_uncaptured_error(std::sync::Arc::new(|e: wgpu::Error| crate::gpu_error("compute device", &e.to_string())));
        device.set_device_lost_callback(|reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                crate::gpu_lost("compute device", &message);
            }
        });
        let max_buffer = (limits.max_storage_buffer_binding_size as u64).min(limits.max_buffer_size);
        let budget = memory_budget(info.device_type, crate::physical_memory());
        let opened_in = started.elapsed();
        if crate::gpu_timing::enabled() {
            eprintln!("gpu timing: device open {:.1} ms ({}, {:?}, budget {} MB)", opened_in.as_secs_f64() * 1e3, info.name, info.backend, budget >> 20);
        }
        let pipeline_cache = cache_file.map(|file| {
            let data = std::fs::read(&file).ok();
            // SAFETY: the data is what `get_data` of a cache with the same key (adapter, driver) wrote, or nothing;
            // with `fallback` a stale or damaged file gives an empty cache instead of an error
            let cache = unsafe { device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor { label: Some("graineo pipelines"), data: data.as_deref(), fallback: true }) };
            PipelineCache { cache, file }
        });
        Ok(GpuDevice { device, queue, info, limits, max_buffer, budget, ledger: crate::gpu_ledger::Ledger::new(budget), opened_in, pipeline_cache })
    }

    /// May a job take `bytes` more on the card? Below the largest buffer, within the learnt out-of-memory ceiling
    /// ([`crate::gpu_fits_memory`] for `pixels`), and within the budget together with everything booked
    /// ([`crate::gpu_ledger`]; resting buffers of other owners are given back first to make room).
    pub fn fits(&self, bytes: u64, largest_buffer: u64, pixels: usize) -> bool {
        let ok = largest_buffer <= self.max_buffer && crate::gpu_fits_memory(pixels) && self.ledger.make_room(bytes);
        if !ok {
            crate::compute_path::note_fallback(crate::compute_path::Reason::Memory);
        }
        ok
    }

    /// Does the device read mapped primary buffers directly (integrated cards)?
    pub fn direct_mapping(&self) -> bool {
        self.device.features().contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
    }
}

/// Card memory the start probe allows: wgpu reports no memory size. Integrated cards (Apple Silicon, Intel/AMD
/// APUs) share the physical memory, so the same share as [`crate::GPU_MEMORY_SHARE`]; discrete cards get the same
/// share but at most 4 GB until the out-of-memory ceiling learns more (2-GB cards then shrink it). Unknown memory: 2 GB.
fn memory_budget(kind: wgpu::DeviceType, physical: Option<u64>) -> u64 {
    let share = physical.map(|m| (m as f64 * crate::GPU_MEMORY_SHARE) as u64).unwrap_or(2 << 30);
    match kind {
        wgpu::DeviceType::IntegratedGpu => share,
        _ => share.min(4 << 30),
    }
}

/// The file of the driver's pipeline cache for this adapter and driver: `<cache>/gpu-pipelines/<key>` in the app's
/// cache folder ([`sysdirs::app_cache_dir`]; a cargo test program uses its own temp folder). `None` where wgpu keeps
/// no such cache (every backend but Vulkan) or no cache folder is known.
/// File of the driver's pipeline cache for this adapter and driver; `subgroups`: the device has
/// `Features::SUBGROUP` (pipelines compiled with other device features are kept apart).
fn pipeline_cache_file(info: &wgpu::AdapterInfo, subgroups: wgpu::Features) -> Option<std::path::PathBuf> {
    let key = wgpu::util::pipeline_cache_key(info)?;
    let key = if subgroups.is_empty() { key } else { format!("{key}-subgroups") };
    let base = match sysdirs::test_program_dir() {
        Some(d) => d.join("cache"),
        None => sysdirs::app_cache_dir(sysdirs::APP)?,
    };
    Some(base.join("gpu-pipelines").join(key))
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
    let written = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&tmp, &data)).and_then(|_| std::fs::rename(&tmp, &c.file));
    if let Err(e) = written {
        eprintln!("gpu pipeline cache: not stored: {e}");
    } else if crate::gpu_timing::enabled() {
        eprintln!("gpu timing: pipeline cache stored, {} KB", data.len() >> 10);
    }
}

static SHARED: OnceLock<Result<GpuDevice, NoDevice>> = OnceLock::new();

/// The device of the process, opened on first use (marked as a wait while it opens). `Err(NoCard)` without a usable
/// card. Does not ask the switch "Grafikkarte verwenden" – each path asks [`crate::gpu_allowed`] before a job.
pub fn shared() -> Result<&'static GpuDevice, &'static NoDevice> {
    let r = crate::wait::gpu_setup(&SHARED, "device", GpuDevice::open).as_ref();
    equivalence::required(r)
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
        if let (Some(want), Err(e)) = (wanted(), &r) {
            panic!("gpu-equivalence: no {want} device ({e:?}); refusing to skip");
        }
        r
    }
}

/// Did opening the device of the process fail (no usable card)? Never opens it.
pub fn failed() -> bool {
    SHARED.get().is_some_and(|r| r.is_err())
}

/// The device of the process if it is open already (never opens it).
pub fn opened() -> Option<&'static GpuDevice> {
    SHARED.get().and_then(|r| r.as_ref().ok())
}

/// A GPU path's own state on the shared device (shaders, pipelines, buffer pool), built once.
///
/// Keeps "no card" and "the path's setup failed" apart: a broken shader is a bug, and a test must fail on it
/// ([`GpuPath::for_test`]) instead of being skipped like on a machine without a card.
pub struct GpuPath<T> {
    label: &'static str,
    cell: OnceLock<Result<T, NoDevice>>,
}

impl<T> GpuPath<T> {
    pub const fn new(label: &'static str) -> Self {
        GpuPath { label, cell: OnceLock::new() }
    }

    /// The path's state, or why there is none. `build` gets the shared device and returns
    /// [`NoDevice::Failed`] when a shader or pipeline cannot be built (see [`validated`]), [`NoDevice::NoCard`] when
    /// the card lacks something the path needs (it then computes on the processor like without a card).
    pub fn state(&self, build: impl FnOnce(&'static GpuDevice) -> Result<T, NoDevice>) -> Result<&T, &NoDevice> {
        crate::wait::gpu_setup(&self.cell, self.label, || {
            let dev = shared().map_err(Clone::clone)?;
            let started = Instant::now();
            let built = build(dev);
            if let Err(NoDevice::Failed(e)) = &built {
                eprintln!("{}: GPU setup failed, the processor computes: {e}", self.label);
            }
            if crate::gpu_timing::enabled() {
                eprintln!("gpu timing: {} setup {:.1} ms", self.label, started.elapsed().as_secs_f64() * 1e3);
            }
            built
        })
        .as_ref()
    }

    /// The path's state if it was built already (never builds it).
    pub fn ready(&self) -> Option<&T> {
        self.cell.get().and_then(|r| r.as_ref().ok())
    }

    /// The path's state, `None` without a card or after a failed setup (the processor computes).
    pub fn get(&self, build: impl FnOnce(&'static GpuDevice) -> Result<T, NoDevice>) -> Option<&T> {
        self.state(build).ok()
    }

    /// For tests: `None` (skip) only when this machine has no card; a failed setup (broken shader) panics.
    pub fn for_test(&self, build: impl FnOnce(&'static GpuDevice) -> Result<T, NoDevice>) -> Option<&T> {
        match self.state(build) {
            Ok(t) => Some(t),
            Err(NoDevice::NoCard) => {
                eprintln!("{}: no graphics card, skipped", self.label);
                None
            }
            Err(NoDevice::Failed(e)) => panic!("{}: GPU setup failed: {e}", self.label),
        }
    }
}

/// Builds shader modules and pipelines inside a validation scope: [`NoDevice::Failed`] when the driver rejects one.
pub fn validated<T>(device: &wgpu::Device, build: impl FnOnce() -> T) -> Result<T, NoDevice> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let built = build();
    match pollster::block_on(scope.pop()) {
        Some(e) => Err(NoDevice::Failed(e.to_string())),
        None => Ok(built),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_is_a_share_of_memory_and_capped_for_discrete_cards() {
        let integrated = wgpu::DeviceType::IntegratedGpu;
        assert_eq!(memory_budget(integrated, Some(16 << 30)), 4 << 30);
        assert_eq!(memory_budget(integrated, Some(64 << 30)), 16 << 30);
        assert_eq!(memory_budget(wgpu::DeviceType::DiscreteGpu, Some(64 << 30)), 4 << 30);
        assert_eq!(memory_budget(integrated, None), 2 << 30);
    }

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
