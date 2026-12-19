//! Sigma's output stage (tone table or fine tone curve, colour matrix, gamma; `render_counts`) on the graphics card,
//! from a base that stays resident on the card.
//!
//! The counts of Sigma's base (full image) and of the fitted preview go up once and stay on the card while they are
//! in use ([`Resident`], identified by their memory and a sample of their values; at most [`KEEP`] images and
//! [`KEEP_BYTES`] bytes, least recently used first out). Every rendering then uploads only its parameters and the tone
//! table, and the 16-bit result stays on the card for the look chain ([`crate::look::apply_resident`]): one upload of
//! the base, output → look, one read back at the end.
//!
//! The plan of the stage is built by [`crate::gpu_output`] (lib.rs), which also decides whether the card may compute:
//! only the steps of this kernel (Fill Light, colour remap, monochrome mix, saturation/vibrance, highlight gamut, the
//! tables or the fine curve, the Q12 or float output matrix, dehaze, the tone equalizer's gain, highlight
//! neutralisation); anything else (Sigma sharpness, noise brake, SPP fringe correction, the tone equalizer's mask view
//! or zone histogram, Classic output, grey base, film, wide or scene output) keeps the processor path for the whole
//! stage. `GRAINEO_SIGMA_OUT_GPU=0` switches the card off (reference checks).
//!
//! The table path is bit-identical to the processor where the input of the tone index is computed the same way
//! (default sliders, colour mode and white balance of the base); with Fill Light, a remap or saturation the card's
//! rounding of `exp`/`tanh` and sums can move a tone index by one step (measured with `graineo-dev sigma-out`: ΔE00 p99 0, max ≤ 0.21 on Merrill and Quattro).

use std::sync::Mutex;
use std::time::Duration;

use pools::{GpuDevice, GpuError, GpuFormat, GpuImage};

use crate::{Linear, Rgb16};

pub(crate) const F_REMAP: u32 = 1;
pub(crate) const F_PRESENCE: u32 = 2;
pub(crate) const F_GAMUT: u32 = 4;
pub(crate) const F_Q12: u32 = 8;
pub(crate) const F_FILL: u32 = 16;
pub(crate) const F_MONO: u32 = 32;
pub(crate) const F_FINE: u32 = 64;
pub(crate) const F_ADOBE: u32 = 128;
pub(crate) const F_DEHAZE: u32 = 256;
pub(crate) const F_TEQ: u32 = 512;
pub(crate) const F_NEUTRALIZE: u32 = 1024;
pub(crate) const F_CLASSIC: u32 = 2048;
/// the wide-gamut output (`RowOut::Wide`): extended sRGB-encoded floats, 3 per pixel ([`GpuFormat::F32`])
pub(crate) const F_WIDE: u32 = 4096;
/// the look "Foveon 2003" of Merrill and Quattro ([`crate::foveon_2003`]), between the colour remap and the saturation
pub(crate) const F_FOVEON_2003: u32 = 8192;
/// the fog first ([`crate::fog`]), its pack behind the tone equalizer packs in `b`
pub(crate) const F_FOG: u32 = 16384;

/// Number of parameter values (layout in `sigma_out_gpu.wgsl`).
const PARAMS: usize = 118;
/// p[117]: offset of the fog pack in the buffer of the tone equalizer packs (bit pattern; with [`F_FOG`])
const FOG_OFFSET: usize = 117;
/// First parameter of the look "Foveon 2003" ([`crate::foveon_2003::PACKED`] values).
const LOOK_2003: usize = 105;
/// Chroma gains of the colour separation of the Classic output step (3 values at 114; flag bit 3 of parameter 102).
const CLASSIC_SEPARATION: usize = 114;

/// What one rendering asks of the kernel (built in [`crate::gpu_output`]).
pub(crate) struct Plan<'a> {
    pub flags: u32,
    pub max_count: f32,
    pub mono_max: f32,
    pub gamut_white: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub iso: f32,
    /// `FillLightCurve` s and k
    pub fill: [f32; 2],
    pub remap: [f32; 9],
    pub to_cam: [f32; 9],
    pub ratio: [f32; 3],
    pub mix: [f32; 3],
    pub q12: [i32; 9],
    pub adobe: [f32; 9],
    /// dehaze of this slider position ([`crate::dehaze::Dehaze::pixel`])
    pub dehaze: Option<crate::dehaze::Dehaze>,
    /// highlight neutralisation amount 0 … 1 and the divisors of the sensor level
    pub neutralize: f32,
    pub level_div: [f32; 3],
    /// tone equalizer gain packed by [`crate::tone_eq::Apply::pack`]
    pub tone_eq: Option<Vec<f32>>,
    pub tone: std::sync::Arc<Vec<u16>>,
    /// Classic output step instead of the tone table (with [`F_CLASSIC`])
    pub classic: Option<ClassicPlan<'a>>,
    /// the look "Foveon 2003" of Merrill and Quattro (with [`F_FOVEON_2003`])
    pub look_2003: Option<crate::foveon_2003::Look>,
    /// the fog ([`crate::fog::pack`], with [`F_FOG`]); travels behind the tone equalizer packs
    pub fog: Option<Vec<f32>>,
}

/// Sigma's Classic output step ([`crate::classic_new::output`]) of one rendering: after the steps up to the Fill Light
/// factor, the counts go back to the camera, take vibrance, go to the chain's linear codes (`from_counts`) and through
/// the output step's tables; `high_pass` is the chain's high-pass (full resolution) or the preview's own, added with
/// `magnitude`.
pub(crate) struct ClassicPlan<'a> {
    pub output: std::sync::Arc<crate::classic_new::output::Output>,
    pub from_counts: [f32; 9],
    pub high_pass: Option<HighPass<'a>>,
    pub magnitude: i32,
}

/// The high-pass of the Classic sharpness, one value per pixel of the counts.
pub(crate) enum HighPass<'a> {
    /// the chain's, travelling with the counts (kept on the card with them)
    Chain(&'a [i16]),
    /// the downscaled preview's own, made for this rendering
    Own(Vec<i16>),
}

impl HighPass<'_> {
    fn values(&self) -> &[i16] {
        match self {
            HighPass::Chain(v) => v,
            HighPass::Own(v) => v,
        }
    }
}

impl Plan<'_> {
    /// Where the fog pack starts in the buffer `b`: behind the tone equalizer packs (or one word when there are none).
    fn fog_offset(&self) -> u32 {
        if self.fog.is_some() { self.tone_eq.as_ref().map_or(1, |v| v.len()) as u32 } else { 0 }
    }

    /// The words of the buffer `b`: tone equalizer packs, then the fog.
    fn b_words(&self) -> Option<Vec<f32>> {
        if self.tone_eq.is_none() && self.fog.is_none() {
            return None;
        }
        let mut v = self.tone_eq.clone().unwrap_or_else(|| vec![0.0]);
        if let Some(f) = &self.fog {
            v.extend_from_slice(f);
        }
        Some(v)
    }

    fn params(&self, w: u32, h: u32, src_w: u32, x0: u32, y0: u32) -> [f32; PARAMS] {
        let mut p = [0f32; PARAMS];
        let u = f32::from_bits;
        p[..6].copy_from_slice(&[u(w), u(h), u(src_w), u(x0), u(y0), u(self.flags)]);
        p[6] = self.max_count;
        p[7] = self.mono_max;
        p[8] = self.gamut_white;
        p[9] = self.saturation;
        p[10] = self.vibrance;
        p[11] = self.iso;
        p[12..14].copy_from_slice(&self.fill);
        p[14..23].copy_from_slice(&self.remap);
        p[23..32].copy_from_slice(&self.to_cam);
        p[32..35].copy_from_slice(&self.ratio);
        p[35..38].copy_from_slice(&self.mix);
        for (d, v) in p[38..47].iter_mut().zip(self.q12) {
            *d = f32::from_bits(v as u32);
        }
        p[47..56].copy_from_slice(&self.adobe);
        if let Some(d) = &self.dehaze {
            p[56] = d.strength;
            p[57..60].copy_from_slice(&d.norm);
            p[60..63].copy_from_slice(&d.a);
            p[63] = d.floor;
            p[64] = d.white;
            p[65] = d.t_min;
            p[66..69].copy_from_slice(&d.renorm);
            p[69] = d.share_exp;
        }
        p[70] = self.neutralize;
        p[71..74].copy_from_slice(&self.level_div);
        if let Some(c) = &self.classic {
            let t = crate::classic_new::output::gpu::slice(&c.output);
            p[74..83].copy_from_slice(&c.from_counts);
            for (d, v) in p[83..92].iter_mut().zip(t.matrix) {
                *d = f32::from_bits(v as u32);
            }
            p[92..101].copy_from_slice(&t.space);
            p[101] = f32::from_bits(c.magnitude as u32);
            p[102] = f32::from_bits(u32::from(c.high_pass.is_some()) | (u32::from(t.gamma.is_some()) << 1) | (u32::from(t.form_2003) << 2) | (u32::from(t.separation.is_some()) << 3));
            if let Some(g) = t.separation {
                p[CLASSIC_SEPARATION..CLASSIC_SEPARATION + 3].copy_from_slice(&g);
            }
            p[103] = t.gamma.map_or(1.0, |g| 1.0 / g);
            // p[104] stays 0: the shader's `rounded_mul` ORs it into products (see there)
        }
        p[FOG_OFFSET] = f32::from_bits(self.fog_offset());
        if let Some(look) = &self.look_2003 {
            p[LOOK_2003..LOOK_2003 + crate::foveon_2003::PACKED].copy_from_slice(&look.pack());
        }
        p
    }
}

/// Is the card allowed for this stage (setting "use graphics card", way of computing, [`pools::exec`])?
pub fn enabled() -> bool {
    pools::gpu_allowed() && !SUSPENDED.load(std::sync::atomic::Ordering::Relaxed) && pools::exec::stage(pools::Stage::SigmaOut)
}

/// With `GRAINEO_GPU_TIMING=1`: why the output of this render stays on the processor although the card is allowed,
/// once per change of the reason (`gpu timing: sigma output on the processor: <reason>`).
pub(crate) fn note_processor(reason: &'static str) {
    static LAST: std::sync::Mutex<&str> = std::sync::Mutex::new("");
    if !pools::gpu_timing::enabled() {
        return;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != reason {
        *last = reason;
        eprintln!("[{}] gpu timing: sigma output on the processor: {reason}", pools::gpu_timing::stamp());
    }
}

/// Does the Merrill noise reduction leave its result on the card for this stage (`x3f_base::gpu_host::keep_result`)?
/// Only with the measuring switch `GRAINEO_SIGMA_OUT_GPU=1`: by default (stage on the card since 1.9.3) the base is read
/// back as before and its counts go up once and stay resident here, so no ring of whole-base results is kept on the
/// card (unified memory on a 16 GB Mac; owner check `tests/gpu_memory_owner.rs`).
pub(crate) fn keeps_base_on_card() -> bool {
    enabled() && std::env::var("GRAINEO_SIGMA_OUT_GPU").as_deref() == Ok("1")
}

static SUSPENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Switches this stage alone to the processor (`true`) or back, at run time: measurements of the previous path
/// (`graineo-dev sigma-out`) without changing the base key, which depends on the graphics card setting.
pub fn suspend(on: bool) {
    SUSPENDED.store(on, std::sync::atomic::Ordering::Relaxed);
}

static CARD_RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many renderings the card has finished so far (tests: proves a picture really came from the card).
pub fn card_runs() -> u64 {
    CARD_RUNS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Smallest output (pixels) worth the card: below it the processor is as fast as the transfer.
pub const MIN_PIXELS: usize = 256 * 256;

struct Pipe {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    /// the wide-gamut output (`main_wide`)
    pipeline_wide: wgpu::ComputePipeline,
    /// Sigma's gamma table (constant), as u32 per entry
    gamma: wgpu::Buffer,
    /// bound for an absent Fill Light map
    dummy: wgpu::Buffer,
}

static PIPE: pools::GpuPath<Pipe> = pools::GpuPath::new("Sigma output stage");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "Sigma output stage", formats: &[pools::WarmFormat::Sigma], run: || { let _ = PIPE.get(setup); } };

fn setup(dev: &'static GpuDevice) -> Result<Pipe, pools::NoDevice> {
    pools::gpu_device::validated(&dev.device, || {
        let module = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("sigma output"), source: wgpu::ShaderSource::Wgsl(format!("{}\n{}", include_str!("sigma_out_gpu.wgsl"), [crate::tone_eq::GPU_WGSL, crate::fog::GPU_WGSL].join("\n")).into()) });
        let entries: Vec<_> = (0..8u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding != 5 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("sigma output"), entries: &entries });
        let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline_for = |entry: &str| dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("sigma output"), layout: Some(&pl), module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: pools::pipeline_cache() });
        let (pipeline, pipeline_wide) = (pipeline_for("main"), pipeline_for("main_wide"));
        // Sigma's gamma table, then the constant tables of the Classic output step
        let table: Vec<u32> = crate::gamma_lut().iter().map(|&v| u32::from(v)).chain(crate::classic_new::output::gpu::constant_tables()).collect();
        let gamma = pools::buffer_init(&dev.device, Some("sigma gamma"), bytemuck::cast_slice(&table), wgpu::BufferUsages::STORAGE);
        let dummy = pools::buffer_init(&dev.device, Some("sigma no fill"), &[0u8; 16], wgpu::BufferUsages::STORAGE);
        Pipe { layout, pipeline, pipeline_wide, gamma, dummy }
    })
}

/// Images kept on the card at most (the base of the open photo, its fitted preview and their Fill Light maps). Their
/// memory is booked in the device's memory book (`pools::gpu_ledger`), which gives the least recently used back when
/// another owner needs room.
pub const KEEP: usize = 4;

/// An f32 image kept on the card, identified by its memory and a sample of its values.
struct Entry {
    id: Identity,
    /// handed over by the Merrill noise reduction ([`adopt`]), which reuses the buffer for its result after next
    adopted: bool,
    buffer: wgpu::Buffer,
    bytes: u64,
    used: sysdirs::clock::Instant,
    /// last used by work ahead (a neighbour photo, `pools::card::ahead`)
    ahead: bool,
    /// its bytes in the memory book
    _booking: pools::gpu_ledger::Booking,
}

/// The kept images as one owner in the memory book, which gives them back when another owner needs room, after a
/// while unused and under memory pressure (id = the buffer's identity sample).
struct KeptOwner;

impl pools::gpu_ledger::Evict for KeptOwner {
    fn resting(&self) -> Vec<pools::gpu_ledger::Resting> {
        let Ok(kept) = RESIDENT.try_lock() else { return Vec::new() };
        kept.iter().map(|e| pools::gpu_ledger::Resting { id: e.id.key(), used: e.used, ahead: e.ahead, bytes: e.bytes, costly: false }).collect()
    }

    fn evict(&self, id: u64) -> u64 {
        let Ok(mut kept) = RESIDENT.try_lock() else { return 0 };
        let Some(i) = kept.iter().position(|e| e.id.key() == id) else { return 0 };
        kept.swap_remove(i).bytes
    }
}

/// Books `bytes` of a kept image (registers the owner once).
fn book(dev: &GpuDevice, bytes: u64) -> pools::gpu_ledger::Booking {
    static OWNER: std::sync::OnceLock<std::sync::Arc<dyn pools::gpu_ledger::Evict>> = std::sync::OnceLock::new();
    OWNER.get_or_init(|| {
        let o: std::sync::Arc<dyn pools::gpu_ledger::Evict> = std::sync::Arc::new(KeptOwner);
        dev.ledger.register("sigma output resident", &o);
        o
    });
    dev.ledger.book_anyway(pools::gpu_ledger::Class::Resident, bytes)
}

/// Drops the oldest entries until one more fits the count [`KEEP`].
fn trim(kept: &mut Vec<Entry>) {
    while kept.len() >= KEEP {
        let Some(oldest) = kept.iter().enumerate().min_by_key(|(_, e)| e.used).map(|(i, _)| i) else { break };
        kept.swap_remove(oldest);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Identity {
    ptr: usize,
    len: usize,
    sample: u64,
}

impl Identity {
    /// One number for the memory book's owner list.
    fn key(&self) -> u64 {
        (self.ptr as u64).rotate_left(17) ^ (self.len as u64) ^ self.sample
    }

    /// Address and length plus a hash of 4099 values spread over the image: a freed and reused allocation with other
    /// content gets another identity.
    fn of<T: Copy + Into<u64>>(ptr: usize, values: &[T]) -> Identity {
        let n = values.len();
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let step = (n / 4099).max(1);
        for v in values.iter().step_by(step).chain(values.last()) {
            h = (h ^ (*v).into()).wrapping_mul(0x100_0000_01b3);
        }
        Identity { ptr, len: n, sample: h }
    }
}

static RESIDENT: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// The values on the card: the kept buffer, or a new upload that is kept (`keep`) or used once.
fn resident(dev: &GpuDevice, values: &[f32], keep: bool) -> Result<wgpu::Buffer, GpuError> {
    let bits: &[u32] = bytemuck::cast_slice(values);
    resident_words(dev, Identity::of(values.as_ptr() as usize, bits), bits, values.len() / 3, keep)
}

/// [`resident`] for 16-bit values (the Classic high-pass), two per word on the card.
fn resident_i16(dev: &GpuDevice, values: &[i16], keep: bool) -> Result<wgpu::Buffer, GpuError> {
    let id = Identity::of(values.as_ptr() as usize, bytemuck::cast_slice::<i16, u16>(values));
    let words: std::borrow::Cow<[u32]> = match (values.len() % 2, bytemuck::try_cast_slice::<i16, u32>(values)) {
        (0, Ok(w)) => w.into(),
        _ => values.chunks(2).map(|p| u32::from(p[0] as u16) | (u32::from(p.get(1).map_or(0, |v| *v as u16)) << 16)).collect::<Vec<u32>>().into(),
    };
    resident_words(dev, id, &words, values.len(), keep)
}

fn resident_words(dev: &GpuDevice, id: Identity, values: &[u32], pixels: usize, keep: bool) -> Result<wgpu::Buffer, GpuError> {
    let mut kept = RESIDENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = kept.iter_mut().find(|e| e.id == id) {
        e.used = sysdirs::clock::Instant::now();
        e.ahead = pools::card::ahead();
        return Ok(e.buffer.clone());
    }
    let bytes = (values.len() as u64 * 4).max(4);
    if !dev.fits(bytes, bytes, pixels) {
        return Err(GpuError::TooLarge);
    }
    let buffer = {
        let _t = pools::gpu_timing::Span::start("sigma output upload");
        let b = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("sigma resident"), size: bytes, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        dev.queue.write_buffer(&b, 0, bytemuck::cast_slice(values));
        b
    };
    if keep {
        trim(&mut kept);
        kept.push(Entry { id, adopted: false, buffer: buffer.clone(), bytes, used: sysdirs::clock::Instant::now(), ahead: pools::card::ahead(), _booking: book(dev, bytes) });
    }
    Ok(buffer)
}

/// Keeps `buffer` – `values` as they already lie on the card of the shared device (the Merrill tile noise reduction
/// leaves its result there, see `x3f_core::SppWorking::resident`) – as the resident copy of `values`, so the next
/// rendering of them needs no upload. Ignored when the stage is off or the sizes differ. Only the newest adopted
/// buffer is kept: the noise reduction overwrites the one before it with its next result but one (renderings
/// already submitted on it run first, the queue keeps their order).
pub fn adopt(values: &[f32], buffer: wgpu::Buffer) {
    let bytes = (values.len() as u64 * 4).max(4);
    let Ok(dev) = pools::shared_gpu() else { return };
    if !enabled() || buffer.size() < bytes || !dev.ledger.make_room(bytes) {
        return;
    }
    let id = Identity::of(values.as_ptr() as usize, bytemuck::cast_slice::<f32, u32>(values));
    let mut kept = RESIDENT.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|e| e.id != id && !e.adopted);
    trim(&mut kept);
    kept.push(Entry { id, adopted: true, buffer, bytes, used: sysdirs::clock::Instant::now(), ahead: pools::card::ahead(), _booking: book(dev, bytes) });
}

/// Drops every image kept on the card (after a GPU error their contents are unknown). Resting images otherwise go
/// through the memory book ([`KeptOwner`]: unused, memory pressure, room for another owner).
fn release() {
    RESIDENT.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Card memory the kept images hold.
pub fn resident_bytes() -> u64 {
    RESIDENT.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|e| e.bytes).sum()
}

/// The finished image of the stage, on the card: 16-bit packed, or extended floats with [`F_WIDE`].
pub struct Output {
    pub image: GpuImage,
}

impl Output {
    pub fn width(&self) -> usize {
        self.image.width as usize
    }
    pub fn height(&self) -> usize {
        self.image.height as usize
    }

    /// Reads the image back (blocking; worker threads only).
    pub fn read(&self) -> Option<Rgb16> {
        if self.image.format != GpuFormat::U16 {
            return None;
        }
        let dev = pools::shared_gpu().ok()?;
        let _t = pools::gpu_timing::Span::start("sigma output read back");
        let bytes = self.image.read_back(dev).wait(dev, PATIENCE).ok()?;
        let n = self.width() * self.height() * 3;
        let data: Vec<u16> = bytemuck::cast_slice::<u8, u16>(&bytes[..n * 2]).to_vec();
        Some(Rgb16 { width: self.width(), height: self.height(), data })
    }
}

impl Output {
    /// Reads the wide-gamut output ([`F_WIDE`], 3 floats per pixel) back (blocking; worker threads only).
    pub fn read_f32(&self) -> Option<Vec<f32>> {
        if self.image.format != GpuFormat::F32 {
            return None;
        }
        let dev = pools::shared_gpu().ok()?;
        let _t = pools::gpu_timing::Span::start("sigma output read back");
        let bytes = self.image.read_back(dev).wait(dev, PATIENCE).ok()?;
        let n = self.width() * self.height() * 3;
        Some(bytemuck::pod_collect_to_vec::<u8, f32>(&bytes[..n * 4]))
    }

    /// Runs `stage` on the image on the card and reads its result back (blocking; worker threads only). `None` when
    /// the card cannot (the caller reads the image itself and computes the stage on the processor).
    pub fn then(&self, stage: &dyn pools::GpuStage) -> Option<Rgb16> {
        if self.image.format != GpuFormat::U16 {
            return None;
        }
        let dev = pools::shared_gpu().ok()?;
        let done = match stage.run_gpu(dev, &self.image) {
            Ok(d) => d,
            Err(GpuError::Unavailable | GpuError::TooLarge) => return None,
            Err(e) => {
                eprintln!("Sigma output stage: {} not on the card ({e:?}), the processor computes it", stage.name());
                return None;
            }
        };
        let _t = pools::gpu_timing::Span::start("sigma output read back");
        let bytes = done.read_back(dev).wait(dev, PATIENCE).ok()?;
        let n = done.pixels() * 3;
        Some(Rgb16 { width: done.width as usize, height: done.height as usize, data: bytemuck::pod_collect_to_vec::<u8, u16>(&bytes[..n * 2]) })
    }
}

const PATIENCE: Duration = pools::gpu_stage::PATIENCE;

/// Runs the stage for `region` (`[x, y, w, h]`, clipped; `None` = whole image) of `counts` with the Fill Light map
/// `fill` of the whole image. `keep`: leave `counts` and `fill` on the card for the next rendering. `None`: the card
/// cannot (the caller computes on the processor).
pub(crate) fn run(counts: &Linear, region: Option<[usize; 4]>, fill: Option<&[f32]>, plan: &Plan, keep: bool) -> Option<Output> {
    if !enabled() || counts.data.len() != counts.width * counts.height * 3 || counts.width == 0 || counts.height == 0 {
        return None;
    }
    let [x, y, w, h] = region.unwrap_or([0, 0, counts.width, counts.height]);
    let (x, y) = (x.min(counts.width - 1), y.min(counts.height - 1));
    let (w, h) = (w.min(counts.width - x).max(1), h.min(counts.height - y).max(1));
    if w * h < MIN_PIXELS {
        return None;
    }
    let fill = fill.filter(|m| plan.flags & F_FILL != 0 && m.len() == counts.width * counts.height);
    if plan.flags & F_FILL != 0 && fill.is_none() {
        return None;
    }
    let dev = pools::shared_gpu().ok()?;
    let pipe = PIPE.get(setup)?;
    // the card's turn by precedence (`pools::card`); a caller holding it already passes
    let _turn = pools::card::turn("sigma output")?;
    match record(dev, pipe, counts, [x, y, w, h], fill, plan, keep) {
        Ok(o) => {
            CARD_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Some(o)
        }
        Err(GpuError::Unavailable | GpuError::TooLarge) => None,
        Err(e) => {
            eprintln!("Sigma output stage: GPU failed, the processor computes: {e:?}");
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn record(dev: &GpuDevice, pipe: &Pipe, counts: &Linear, [x, y, w, h]: [usize; 4], fill: Option<&[f32]>, plan: &Plan, keep: bool) -> Result<Output, GpuError> {
    let _t = pools::gpu_timing::Span::start("sigma output");
    let errors_before = pools::gpu_errors();
    let src = resident(dev, &counts.data, keep)?;
    let fill_buf = match fill {
        Some(m) => Some(resident(dev, m, keep)?),
        None => None,
    };
    let wide = plan.flags & F_WIDE != 0;
    let out = GpuImage::new(dev, w as u32, h as u32, 3, if wide { GpuFormat::F32 } else { GpuFormat::U16 }, 0)?;
    let params = plan.params(w as u32, h as u32, counts.width as u32, x as u32, y as u32);
    let p_buf = pools::buffer_init(&dev.device, Some("sigma params"), bytemuck::cast_slice(&params), wgpu::BufferUsages::STORAGE);
    let mut table: Vec<u32> = plan.tone.iter().map(|&v| u32::from(v)).chain(std::iter::repeat(0)).take(65536).collect();
    // Classic: its three tone tables follow Sigma's
    let classic_hp = match &plan.classic {
        Some(c) => {
            for t in crate::classic_new::output::gpu::slice(&c.output).tone {
                table.extend(t.iter().map(|&v| u32::from(v)).chain(std::iter::repeat(0)).take(65536));
            }
            match &c.high_pass {
                Some(HighPass::Chain(v)) => Some(resident_i16(dev, v, keep)?),
                Some(h @ HighPass::Own(_)) => Some(resident_i16(dev, h.values(), false)?),
                None => None,
            }
        }
        None => None,
    };
    let t_buf = pools::buffer_init(&dev.device, Some("sigma tone"), bytemuck::cast_slice(&table), wgpu::BufferUsages::STORAGE);
    let teq_buf = plan.b_words().map(|v| pools::buffer_init(&dev.device, Some("sigma tone equalizer and fog"), bytemuck::cast_slice(&v), wgpu::BufferUsages::STORAGE));
    let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sigma output"),
        layout: &pipe.layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: p_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: src.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: fill_buf.as_ref().unwrap_or(&pipe.dummy).as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: t_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: pipe.gamma.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 5, resource: out.buffer.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 6, resource: teq_buf.as_ref().unwrap_or(&pipe.dummy).as_entire_binding() },
            wgpu::BindGroupEntry { binding: 7, resource: classic_hp.as_ref().unwrap_or(&pipe.dummy).as_entire_binding() },
        ],
    });
    let pairs = ((w * h) as u32).div_ceil(2);
    let groups = pairs.div_ceil(256);
    let (gx, gy) = (groups.min(65535), groups.div_ceil(65535));
    let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("sigma output") });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("sigma output"), timestamp_writes: None });
        pass.set_pipeline(if wide { &pipe.pipeline_wide } else { &pipe.pipeline });
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(gx, gy, 1);
    }
    dev.queue.submit([enc.finish()]);
    if pools::gpu_errors() != errors_before {
        release();
        return Err(GpuError::Failed("GPU error".into()));
    }
    Ok(Output { image: out })
}
