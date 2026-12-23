//! The local adjustments on the graphics card, on the image that stays there ([`apply`]).
//!
//! Before 1.12 the look chain left the card for the masks: the picture came back, the layers ran on the processor (or
//! one by one with a round trip each when they had a spatial filter, [`crate::gpu`]), and the rest of the chain took
//! the picture up again. Now the 16-bit output of the output stage goes into this stage and comes out of it as a new
//! card image for the look chain:
//!
//! - **one pass for many layers** (`resident.wgsl`, `layers`): the weights of the layers sit on the card (below), the
//!   parameters of all layers in one buffer, and one kernel applies the layers of a run to every pixel in the
//!   document's order, in registers, exactly as the processor applies them one after the other;
//! - **layers with a spatial filter** (clarity, texture, sharpness, noise reduction) get their box planes from the
//!   picture as it is at that point (further passes on the card, nothing comes back) and break the run;
//! - **layers whose mask reads the picture** (luminance, colour, colour range, auto brush, refined edge) need the
//!   picture the layer sees to make their weights: it comes back once for such a layer, the weights are made (or taken
//!   from the kept ones, [`weight_store`]) and go up again; a document without such layers never reads anything back;
//! - samples no layer changed keep their 16-bit value (the pack kernel compares with the unpacked original).
//!
//! **The weights on the card** ([`weight_store`]): 16 bit per pixel and layer (two per word, weight × 65535), in pages of
//! a few slots (a binding holds one page). A slot is found by the same key as the processor's kept weights
//! ([`crate::weight_cache::key_of`]: the mask, the refined edge, the crop, and the picture only for masks that read it),
//! so a slider step uploads nothing; a growing brush stroke or a changed mask uploads its own layer. The strength of a
//! layer is a parameter, not part of the weights. The pages are booked in the card's memory book
//! ([`pools::gpu_ledger`], class resident) and given back unused after 20 s, under memory pressure and when the budget
//! is needed.
//!
//! **What stays on the processor** ([`Refused::Cpu`], the caller computes the stage as before, bit-exact, which is also
//! the reference and the fallback): images above [`MAX_PIXELS`] (measured), documents
//! with "Haut glätten" (its own passes on the processor), more layers than the pages hold, `GRAINEO_EXEC=reference`
//! and `GRAINEO_MASKS_GPU=0`. A card failure ([`Refused::Failed`]) empties the weight store (nothing wrong is kept) and
//! the processor computes this stage.
//!
//! The retouching (heal and clone spots) is not part of this stage: it runs on the processor before the masks, so a
//! document with spots keeps the whole local stage on the processor (stage 4 of the plan).
use super::*;
use std::sync::{Arc, Mutex, OnceLock};
use sysdirs::clock::Instant;

/// Largest image (pixels) the card path takes; above it the processor computes the stage.
pub const MAX_PIXELS: usize = 12_000_000;
/// Slots of a page at most (a page is one binding of the layer kernel).
const PAGE_SLOTS: usize = 8;
/// Pages of one image size at most.
const PAGES_PER_SIZE: usize = 6;
/// Pages of all sizes at most (the preview and the 100 % view alternate while zooming).
const PAGES_ALL: usize = 8;
/// Active layers a run takes at most (all slots of the pages of one size).
pub const MAX_LAYERS: usize = PAGE_SLOTS * PAGES_PER_SIZE;

/// Why the card did not compute the stage.
#[derive(Debug)]
pub enum Refused {
    /// the processor computes it by design (switched off, size, kind of layers); nothing is wrong
    Cpu(&'static str),
    /// the card failed (busy, memory, an error during the job); worth a line in the log
    Failed(String),
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    main: wgpu::BindGroupLayout,
    edge: wgpu::BindGroupLayout,
    unpack: wgpu::ComputePipeline,
    pack: wgpu::ComputePipeline,
    layers: wgpu::ComputePipeline,
    box_h: wgpu::ComputePipeline,
    box_v: [wgpu::ComputePipeline; 3],
    /// stands for a read-only binding a kernel does not read
    dummy: wgpu::Buffer,
    /// the same for writable bindings: one buffer each (a buffer used twice in a dispatch must not be written)
    dummies: [wgpu::Buffer; 4],
    pool: pools::BufferPool,
}

static GPU: pools::GpuPath<Gpu> = pools::GpuPath::new("masks resident");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub static WARM: pools::Warm = pools::Warm { label: "masks resident", formats: &[pools::WarmFormat::Any], run: || { let _ = GPU.get(Gpu::new); } };

const PLANES: [&str; 3] = ["fine", "medium", "wide"];

/// The kernels: the shared layer arithmetic in, the column pass once per plane out.
fn shader_source() -> String {
    let text = include_str!("resident.wgsl").replace("#SHARED#", include_str!("gpu_layer.wgsl"));
    let (head, template) = text.split_once("// The same over the columns").expect("column pass template");
    let template = format!("// The same over the columns{template}");
    let mut out = head.to_owned();
    for plane in PLANES {
        out += &template.replace("#PLANE#", plane);
    }
    out
}

fn entry(binding: u32, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None }
}

impl Gpu {
    fn new(dev: &'static pools::GpuDevice) -> std::result::Result<Self, pools::NoDevice> {
        let (device, queue) = (dev.device.clone(), dev.queue.clone());
        let storage = |binding, read_only| entry(binding, wgpu::BufferBindingType::Storage { read_only });
        // the kernels that touch the weights, parameters and planes (eight storage buffers and the control block) and the
        // ones that only convert the image (three): two layouts keep each below the limit of the weakest card
        let main = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("masks resident"),
            entries: &[entry(0, wgpu::BufferBindingType::Uniform), storage(1, true), storage(2, false), storage(3, true), storage(4, false), storage(5, false), storage(6, false), storage(7, true), storage(8, false)],
        });
        let edge = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("masks resident image"),
            entries: &[entry(0, wgpu::BufferBindingType::Uniform), storage(2, false), storage(9, true), storage(10, false)],
        });
        let layout = |l: &wgpu::BindGroupLayout| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(l)], immediate_size: 0 });
        let (main_layout, edge_layout) = (layout(&main), layout(&edge));
        // SAFETY (loops of `resident.wgsl`, audited December 2026): `layers` loops over the layers of a run (`ctl[4]`, at
        // most `MAX_LAYERS`, step 1) and the shared layer arithmetic has constant bounds (3 channels, 8 corners, 2
        // words); `pack` loops twice; `box_h`/`box_v_*` loop `−r ≤ d ≤ r` with `r` clamped to 2²⁰ in the shader and
        // `x < w`/`y < h` with step 1.
        let source = shader_source();
        let (pipelines, dummy, dummies) = pools::gpu_device::validated(&device, || {
            let module = unsafe { pools::trusted_shader(&device, "masks resident", &source) };
            let make = |name: &str, layout: &wgpu::PipelineLayout| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(name), layout: Some(layout), module: &module, entry_point: Some(name), compilation_options: Default::default(), cache: pools::pipeline_cache() })
            };
            let pipes = (
                make("unpack", &edge_layout),
                make("pack", &edge_layout),
                make("layers", &main_layout),
                make("box_h", &main_layout),
                [make("box_v_fine", &main_layout), make("box_v_medium", &main_layout), make("box_v_wide", &main_layout)],
            );
            let dummy = || device.create_buffer(&wgpu::BufferDescriptor { label: Some("masks resident dummy"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
            (pipes, dummy(), [dummy(), dummy(), dummy(), dummy()])
        })?;
        let (unpack, pack, layers, box_h, box_v) = pipelines;
        Ok(Self { device, queue, main, edge, unpack, pack, layers, box_h, box_v, dummy, dummies, pool: pools::BufferPool::new() })
    }
}

// ------------------------------------------------------------------------------------------------------ weight store

/// One slot: what the weights in it were made from.
struct Slot {
    key: crate::weight_cache::Key,
    hash: u64,
    /// the weights are complete and may be found again (a pending raster makes them change when it arrives)
    keep: bool,
    /// last use (LRU)
    tick: u64,
    /// the run that used it last (a run never takes a slot another layer of it holds)
    run: u64,
}

/// A page of the weight store: `slots × slot_values` 16-bit weights in one binding.
struct Page {
    id: u64,
    /// pixels of the image its weights belong to
    pixels: usize,
    buffer: wgpu::Buffer,
    slot_bytes: u64,
    slots: Vec<Option<Slot>>,
    used: Instant,
    _booking: pools::gpu_ledger::Booking,
}

struct State {
    /// the device the pages were made on (buffers of a lost device are gone with it)
    generation: u64,
    pages: Vec<Page>,
    tick: u64,
    run: u64,
    next_id: u64,
    hits: u64,
    misses: u64,
}

/// The owner of the kept weights in the card's memory book.
struct Store {
    state: Mutex<State>,
}

static STORE: OnceLock<Arc<Store>> = OnceLock::new();

fn weight_store() -> &'static Arc<Store> {
    STORE.get_or_init(|| {
        let store = Arc::new(Store { state: Mutex::new(State { generation: 0, pages: Vec::new(), tick: 0, run: 0, next_id: 1, hits: 0, misses: 0 }) });
        // the memory book gives the pages back unused after 20 s, under memory pressure and when another owner needs the room
        let owner: Arc<dyn pools::gpu_ledger::Evict> = store.clone();
        pools::gpu_ledger::process_book().register("masks weights", &owner);
        store
    })
}

impl pools::gpu_ledger::Evict for Store {
    fn resting(&self) -> Vec<pools::gpu_ledger::Resting> {
        // a run holds the lock: its pages are busy
        let Ok(st) = self.state.try_lock() else { return Vec::new() };
        st.pages.iter().map(|p| pools::gpu_ledger::Resting { id: p.id, used: p.used, ahead: false, bytes: p.slot_bytes * p.slots.len() as u64, costly: false }).collect()
    }

    fn evict(&self, id: u64) -> u64 {
        let Ok(mut st) = self.state.try_lock() else { return 0 };
        match st.pages.iter().position(|p| p.id == id) {
            Some(i) => {
                let p = st.pages.swap_remove(i);
                p.slot_bytes * p.slots.len() as u64
            }
            None => 0,
        }
    }
}

/// What the weight store holds (for measuring and tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub pages: usize,
    pub slots: usize,
    pub bytes: u64,
    pub hits: u64,
    pub misses: u64,
}

/// The weight store's pages, slots in use, card bytes, and the hits and misses of its lookups since the start.
pub fn stats() -> Stats {
    let st = weight_store().state.lock().unwrap_or_else(|e| e.into_inner());
    Stats { pages: st.pages.len(), slots: st.pages.iter().map(|p| p.slots.iter().flatten().count()).sum(), bytes: st.pages.iter().map(|p| p.slot_bytes * p.slots.len() as u64).sum(), hits: st.hits, misses: st.misses }
}

/// Gives back every kept weight (memory pressure, tests, after a card error).
pub fn clear() {
    let mut st = weight_store().state.lock().unwrap_or_else(|e| e.into_inner());
    st.pages.clear();
}

/// Where the weights of a layer are: page and slot, and whether they were there already.
struct Place {
    page: usize,
    slot: usize,
    hit: bool,
}

impl State {
    /// The slot for `key`: a kept one, a free one, a new page, or the least recently used one no layer of this run holds.
    /// `want`: slots this run still needs (sizes a new page). `None`: nothing fits.
    fn place(&mut self, dev: &pools::GpuDevice, gpu: &Gpu, key: &crate::weight_cache::Key, hash: u64, pixels: usize, slots_per_page: usize, want: usize) -> Option<Place> {
        self.tick += 1;
        let (tick, run) = (self.tick, self.run);
        if let Some((page, slot)) = self.pages.iter().enumerate().filter(|(_, p)| p.pixels == pixels).find_map(|(i, p)| p.slots.iter().position(|s| s.as_ref().is_some_and(|s| s.keep && s.hash == hash && s.key == *key)).map(|s| (i, s))) {
            let s = self.pages[page].slots[slot].as_mut().expect("found");
            s.tick = tick;
            s.run = run;
            self.pages[page].used = Instant::now();
            self.hits += 1;
            return Some(Place { page, slot, hit: true });
        }
        self.misses += 1;
        let free = self.pages.iter().enumerate().filter(|(_, p)| p.pixels == pixels).find_map(|(i, p)| p.slots.iter().position(Option::is_none).map(|s| (i, s)));
        let (page, slot) = match free {
            Some(f) => f,
            None => match self.new_page(dev, gpu, pixels, slots_per_page, want) {
                Some(i) => (i, 0),
                None => {
                    // the least recently used slot of this size that no layer of this run holds
                    let victim = self.pages.iter().enumerate().filter(|(_, p)| p.pixels == pixels).flat_map(|(i, p)| p.slots.iter().enumerate().filter_map(move |(s, v)| v.as_ref().filter(|v| v.run != run).map(|v| (v.tick, i, s)))).min()?;
                    (victim.1, victim.2)
                }
            },
        };
        self.pages[page].slots[slot] = Some(Slot { key: key.clone(), hash, keep: true, tick, run });
        self.pages[page].used = Instant::now();
        Some(Place { page, slot, hit: false })
    }

    /// A page of 4 slots (a small document) or `slots_per_page` for images of `pixels` pixels, booked in the memory book; `None`
    /// when this size has all its pages or the book has no room.
    fn new_page(&mut self, dev: &pools::GpuDevice, gpu: &Gpu, pixels: usize, slots_per_page: usize, want: usize) -> Option<usize> {
        if self.pages.iter().filter(|p| p.pixels == pixels).count() >= PAGES_PER_SIZE {
            // all pages of this size are there: a page none of whose slots this run holds makes room for a fuller one
            let run = self.run;
            let i = self.pages.iter().enumerate().filter(|(_, p)| p.pixels == pixels && p.slots.iter().flatten().all(|s| s.run != run)).min_by_key(|(_, p)| p.used).map(|(i, _)| i)?;
            self.pages.remove(i);
        }
        // another size's least recently used page makes room for the count of pages
        while self.pages.len() >= PAGES_ALL {
            let i = self.pages.iter().enumerate().filter(|(_, p)| p.pixels != pixels).min_by_key(|(_, p)| p.used).map(|(i, _)| i)?;
            self.pages.swap_remove(i);
        }
        // a small document gets a small page; every other page is full, so that the pages of a size always hold `MAX_LAYERS`
        let slots = if want <= 4 { 4.min(slots_per_page) } else { slots_per_page };
        let slot_bytes = slot_bytes(pixels);
        let bytes = slot_bytes * slots as u64;
        let booking = dev.ledger.book(pools::gpu_ledger::Class::Resident, bytes)?;
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("masks weights"), size: bytes, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let id = self.next_id;
        self.next_id += 1;
        self.pages.push(Page { id, pixels, buffer, slot_bytes, slots: (0..slots).map(|_| None).collect(), used: Instant::now(), _booking: booking });
        Some(self.pages.len() - 1)
    }
}

/// Bytes of one weight slot: 16 bit per pixel, whole words.
fn slot_bytes(pixels: usize) -> u64 {
    (pixels as u64 * 2).div_ceil(4) * 4
}

/// Weights 0 … 1 as 16-bit values (a weight outside the range is clamped; the masks make none).
fn quantize(weights: &[f32]) -> Vec<u16> {
    let mut out = vec![0u16; weights.len().div_ceil(2) * 2];
    out.par_iter_mut().zip(weights.par_iter()).for_each(|(o, w)| *o = (w.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16);
    out
}

// -------------------------------------------------------------------------------------------------------------- run

/// Does the card path apply to the settings at all (before looking at the document)? `GRAINEO_EXEC=reference` and
/// `GRAINEO_MASKS_GPU=0` say no.
pub fn enabled() -> bool {
    pools::gpu_allowed() && pools::exec::stage(pools::Stage::Masks)
}

/// A layer that changes the picture and has a spatial filter.
fn spatial(layer: &Layer) -> bool {
    let a = &layer.adjustments;
    a.clarity != 0.0 || a.texture != 0.0 || a.sharpness != 0.0 || a.noise_reduction != 0.0
}

/// Dispatch of `threads` threads of a linear kernel (workgroup of 256): workgroups in x and y, and the threads per row.
fn linear_groups(threads: usize) -> (u32, u32, u32) {
    let groups = threads.div_ceil(256).max(1);
    let x = groups.min(65535);
    (x as u32, groups.div_ceil(x) as u32, (x * 256) as u32)
}

/// The control block of one dispatch (see `resident.wgsl`).
fn control(w: usize, h: usize, first: usize, count: usize, slot_values: usize, radius: usize, row: u32) -> [u8; 256] {
    let mut words = [0u32; 64];
    words[..9].copy_from_slice(&[w as u32, h as u32, (w * h) as u32, first as u32, count as u32, slot_values as u32, radius as u32, row, (w * h * 3) as u32]);
    let mut bytes = [0u8; 256];
    bytes.copy_from_slice(bytemuck::cast_slice(&words));
    bytes
}

/// The recording of a run: one encoder, flushed (submitted) where the processor needs the picture.
struct Recorder<'a> {
    gpu: &'static Gpu,
    queue: &'a wgpu::Queue,
    enc: Option<wgpu::CommandEncoder>,
    w: usize,
    h: usize,
    slot_values: usize,
    buffers: Buffers<'a>,
}

struct Buffers<'a> {
    params: &'a wgpu::Buffer,
    work: &'a wgpu::Buffer,
    tables: &'a wgpu::Buffer,
    input: &'a wgpu::Buffer,
    output: &'a wgpu::Buffer,
    planes: Option<[wgpu::Buffer; 3]>,
    temp: Option<wgpu::Buffer>,
}

/// One compute pass of `pipeline` with the control block and `bindings` (after binding 0) in the encoder (made on first use).
fn pass(gpu: &Gpu, enc: &mut Option<wgpu::CommandEncoder>, pipeline: &wgpu::ComputePipeline, layout: &wgpu::BindGroupLayout, ctl: &[u8; 256], bindings: &[(u32, &wgpu::Buffer)], groups: (u32, u32)) {
    let control = pools::buffer_init(&gpu.device, None, ctl, wgpu::BufferUsages::UNIFORM);
    let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: control.as_entire_binding() }];
    entries.extend(bindings.iter().map(|(b, buf)| wgpu::BindGroupEntry { binding: *b, resource: buf.as_entire_binding() }));
    let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries });
    let enc = enc.get_or_insert_with(|| gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("masks resident") }));
    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &group, &[]);
    pass.dispatch_workgroups(groups.0, groups.1, 1);
}

impl Recorder<'_> {
    /// The layers `first … first + count` of one page in one pass.
    fn layers(&mut self, first: usize, count: usize, page: &wgpu::Buffer) {
        let (w, h) = (self.w, self.h);
        let b = &self.buffers;
        let dm = &self.gpu.dummies;
        let planes = b.planes.as_ref();
        let plane = |i: usize| planes.map_or(&dm[i], |p| &p[i]);
        let bindings = [(1, b.params), (2, b.work), (3, page), (4, plane(0)), (5, plane(1)), (6, plane(2)), (7, b.tables), (8, b.temp.as_ref().unwrap_or(&dm[3]))];
        let ctl = control(w, h, first, count, self.slot_values, 0, 0);
        pass(self.gpu, &mut self.enc, &self.gpu.layers, &self.gpu.main, &ctl, &bindings, (w.div_ceil(16) as u32, h.div_ceil(16) as u32));
    }

    /// The box planes of the layer's sliders from the picture as it is now (only for a layer with a spatial filter).
    fn planes(&mut self, layer: &Layer, short: usize) {
        let a = &layer.adjustments;
        let needed = [a.noise_reduction != 0.0 || a.sharpness != 0.0, a.texture != 0.0, a.clarity != 0.0];
        let (w, h) = (self.w, self.h);
        for (i, r) in crate::correction::radii(short).into_iter().enumerate() {
            if !needed[i] {
                continue;
            }
            let b = &self.buffers;
            let (planes, temp, d) = (b.planes.as_ref().expect("planes"), b.temp.as_ref().expect("temp"), &self.gpu.dummy);
            let bindings = [(1, d), (2, b.work), (3, d), (4, &planes[0]), (5, &planes[1]), (6, &planes[2]), (7, d), (8, temp)];
            let ctl = control(w, h, 0, 0, 0, r, 0);
            let gpu = self.gpu;
            pass(gpu, &mut self.enc, &gpu.box_h, &gpu.main, &ctl, &bindings, ((h * 3).div_ceil(64) as u32, 1));
            pass(gpu, &mut self.enc, &gpu.box_v[i], &gpu.main, &ctl, &bindings, ((w * 3).div_ceil(64) as u32, 1));
        }
    }

    /// Submits what is recorded (`None`: nothing was).
    fn submit(&mut self) -> std::result::Result<Option<wgpu::SubmissionIndex>, String> {
        let Some(enc) = self.enc.take() else { return Ok(None) };
        pools::gpu_queue::submit(self.queue, [enc.finish()], "masks resident").map(Some).map_err(|e| format!("{e:?}"))
    }
}

/// The local adjustments of `document` on the 16-bit image `input` that is on the card (packed as `Rgb16::data`), as a
/// new card image of the same size; `input` stays unchanged (the output stage keeps it for the next change of the look).
/// The result equals the processor's ([`apply_view_graded`] on linear light, encoded where a layer changed a sample)
/// within the rounding of the card.
pub fn apply(input: &pools::GpuImage, document: &Document, view: View, tables: &GradeTables) -> std::result::Result<pools::GpuImage, Refused> {
    let dev = pools::shared_gpu().map_err(|_| Refused::Cpu("no card"))?;
    if !enabled() {
        return Err(Refused::Cpu("switched off"));
    }
    if document.version < 2 {
        return Err(Refused::Cpu("legacy document"));
    }
    document.validate().map_err(Refused::Failed)?;
    let (w, h) = (input.width as usize, input.height as usize);
    let pixels = w * h;
    if input.format != pools::GpuFormat::U16 || input.channels != 3 || pixels == 0 {
        return Err(Refused::Cpu("not a packed 16-bit RGB image"));
    }
    if pixels > MAX_PIXELS || pixels as u64 * 12 > dev.max_buffer || slot_bytes(pixels) > dev.max_buffer {
        return Err(Refused::Cpu("image too large for the card path"));
    }
    let active: Vec<(usize, &Layer)> = document.layers.iter().enumerate().filter(|(_, l)| l.active()).collect();
    if active.is_empty() {
        return Err(Refused::Cpu("no active layer"));
    }
    if active.iter().any(|(_, l)| l.adjustments.smooths_skin()) {
        return Err(Refused::Cpu("skin smoothing"));
    }
    if active.len() > MAX_LAYERS {
        return Err(Refused::Cpu("too many layers"));
    }
    // all tables of the layers go to the card in one buffer
    if tables_bytes(&active, tables) > dev.max_buffer {
        return Err(Refused::Cpu("grading tables too large for the card path"));
    }
    let Some(gpu) = GPU.get(Gpu::new) else { return Err(Refused::Cpu("no card")) };
    let slots_per_page = ((dev.max_buffer / slot_bytes(pixels)) as usize).min(PAGE_SLOTS);
    if slots_per_page == 0 {
        return Err(Refused::Cpu("image too large for the card path"));
    }
    // the card's turn with precedence (`pools::card`); without it the processor computes
    let _turn = pools::card::turn("masks").ok_or_else(|| Refused::Failed("GPU busy".into()))?;
    let result = run(dev, gpu, input, &active, view, tables, (w, h), slots_per_page);
    if let Err(Refused::Failed(_)) = &result {
        // nothing a failed job wrote may stay: the weights are made again on the next step
        clear();
    }
    result
}

/// Bytes of the one buffer that holds the grading tables of all `active` layers ([`run`] fills it).
fn tables_bytes(active: &[(usize, &Layer)], tables: &GradeTables) -> u64 {
    active.iter().filter_map(|(index, _)| crate::grade_table::of(tables, *index)).map(|t| t.data().len() as u64 * 4).sum()
}

/// The layers waiting for their pass, grouped by page, one pass each.
fn flush(rec: &mut Recorder<'_>, run_layers: &mut Vec<(usize, u64)>, store: &State) {
    let mut i = 0;
    while i < run_layers.len() {
        let page = run_layers[i].1;
        let n = run_layers[i..].iter().take_while(|(_, p)| *p == page).count();
        let buffer = &store.pages.iter().find(|p| p.id == page).expect("page of this run").buffer;
        rec.layers(run_layers[i].0, n, buffer);
        i += n;
    }
    run_layers.clear();
}

#[allow(clippy::too_many_arguments)]
fn run(dev: &'static pools::GpuDevice, gpu: &'static Gpu, input: &pools::GpuImage, active: &[(usize, &Layer)], view: View, tables: &GradeTables, (w, h): (usize, usize), slots_per_page: usize) -> std::result::Result<pools::GpuImage, Refused> {
    let _t = pools::gpu_timing::Span::start("masks resident");
    let pixels = w * h;
    let failed = |e: String| Refused::Failed(e);
    let errors_before = pools::gpu_errors();
    let output = pools::GpuImage::new(dev, input.width, input.height, 3, pools::GpuFormat::U16, 0).map_err(|e| failed(format!("output image: {e:?}")))?;
    let mut job = gpu.pool.job(&gpu.device);
    let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
    let work = job.buffer("masks work", pixels as u64 * 12, storage);
    // parameters of all layers, grading tables of those that have one
    let mut params = vec![0f32; active.len() * crate::correction::PARAM_STRIDE];
    let mut table_data: Vec<f32> = Vec::new();
    for (b, (index, layer)) in active.iter().enumerate() {
        let table = crate::grade_table::of(tables, *index);
        let mut block = crate::correction::layer_params(&layer.adjustments, table, w, h);
        block[crate::correction::P_AMOUNT] = layer.amount;
        if let Some(t) = table {
            // the start is a whole number far beyond what an f32 holds exactly: pass its bits (the shader bitcasts it)
            block[crate::correction::P_TABLE] = f32::from_bits(table_data.len() as u32);
            table_data.extend_from_slice(t.data());
        }
        params[b * crate::correction::PARAM_STRIDE..(b + 1) * crate::correction::PARAM_STRIDE].copy_from_slice(&block);
    }
    let params_buffer = job.filled(&gpu.queue, "masks layer parameters", bytemuck::cast_slice(&params), storage);
    let tables_buffer = if table_data.is_empty() { gpu.dummy.clone() } else { job.filled(&gpu.queue, "masks grading tables", bytemuck::cast_slice(&table_data), storage) };
    let slot_values = pixels.div_ceil(2) * 2;
    let any_spatial = active.iter().any(|(_, l)| spatial(l));
    let (planes, temp) = if any_spatial {
        (Some(std::array::from_fn(|_| job.buffer("masks plane", pixels as u64 * 12, storage))), Some(job.buffer("masks temp", pixels as u64 * 12, storage)))
    } else {
        (None, None)
    };
    let mut rec = Recorder { gpu, queue: &gpu.queue, enc: None, w, h, slot_values, buffers: Buffers { params: &params_buffer, work: &work, tables: &tables_buffer, input: &input.buffer, output: &output.buffer, planes, temp } };

    // image → linear light
    {
        let (gx, gy, row) = linear_groups(pixels * 3);
        let ctl = control(w, h, 0, 0, slot_values, 0, row);
        let bindings = [(2, rec.buffers.work), (9, rec.buffers.input), (10, &gpu.dummies[0])];
        pass(gpu, &mut rec.enc, &gpu.unpack, &gpu.edge, &ctl, &bindings, (gx, gy));
    }

    let mut store = weight_store().state.lock().unwrap_or_else(|e| e.into_inner());
    if store.generation != dev.generation {
        store.pages.clear();
        store.generation = dev.generation;
    }
    store.run += 1;
    // a page smaller than a full one (made for a small document) would cost this one slots: it goes first
    if active.len() > 4 {
        store.pages.retain(|p| p.pixels != pixels || p.slots.len() >= slots_per_page);
    }
    let zero: std::cell::OnceCell<Vec<f32>> = std::cell::OnceCell::new();
    // the layers of the run that waits for its pass: (parameter block, page)
    let mut run_layers: Vec<(usize, u64)> = Vec::new();
    let mut remaining = active.len();
    for (b, (_, layer)) in active.iter().enumerate() {
        let barrier = crate::weight_cache::reads_picture(layer);
        let sees: std::borrow::Cow<'_, [f32]>;
        let image = if barrier {
            // the picture this layer sees comes back once: its weights are made from it
            flush(&mut rec, &mut run_layers, &store);
            rec.submit().map_err(failed)?;
            let back = pools::gpu_image::read_buffer(dev, &work, 0, pixels as u64 * 12, pools::GpuFormat::F32).wait_f32(dev, pools::gpu_stage::PATIENCE).map_err(|e| failed(format!("read back: {e:?}")))?;
            sees = std::borrow::Cow::Owned(back);
            Image { width: w, height: h, data: &sees }
        } else {
            Image { width: w, height: h, data: zero.get_or_init(|| vec![0f32; pixels * 3]) }
        };
        let (key, hash) = crate::weight_cache::key_of(layer, image, view).map_err(failed)?;
        let place = store.place(dev, gpu, &key, hash, pixels, slots_per_page, remaining).ok_or_else(|| failed("no room for the weights on the card".into()))?;
        remaining -= 1;
        if !place.hit {
            let _t = pools::gpu_timing::Span::start("masks resident weights");
            let (weights, complete) = layer.weights_complete(image, view).map_err(failed)?;
            let packed = quantize(&weights);
            gpu.queue.write_buffer(&store.pages[place.page].buffer, place.slot as u64 * store.pages[place.page].slot_bytes, bytemuck::cast_slice(&packed));
            // weights that would change when a pending raster arrives are not found again (the slot stays this run's)
            if !complete {
                if let Some(s) = store.pages[place.page].slots[place.slot].as_mut() {
                    s.keep = false;
                }
            }
        }
        // slot of the layer in its parameter block (a barrier layer learnt it just now)
        let at = (b * crate::correction::PARAM_STRIDE + crate::correction::P_SLOT) as u64 * 4;
        gpu.queue.write_buffer(&params_buffer, at, bytemuck::bytes_of(&(place.slot as f32)));
        if spatial(layer) {
            flush(&mut rec, &mut run_layers, &store);
            rec.planes(layer, view.short());
            rec.layers(b, 1, &store.pages[place.page].buffer);
        } else {
            run_layers.push((b, store.pages[place.page].id));
        }
    }
    flush(&mut rec, &mut run_layers, &store);

    // linear light → image
    {
        let (gx, gy, row) = linear_groups((pixels * 3).div_ceil(2));
        let ctl = control(w, h, 0, 0, slot_values, 0, row);
        let bindings = [(2, rec.buffers.work), (9, rec.buffers.input), (10, rec.buffers.output)];
        pass(gpu, &mut rec.enc, &gpu.pack, &gpu.edge, &ctl, &bindings, (gx, gy));
    }
    let index = rec.submit().map_err(failed)?.ok_or_else(|| failed("nothing recorded".into()))?;
    drop(store);
    pools::gpu_queue::wait_for(&gpu.device, &index, pools::gpu_stage::PATIENCE, "masks resident").map_err(|e| failed(format!("{e:?}")))?;
    if pools::gpu_errors() != errors_before {
        return Err(failed("GPU error".into()));
    }
    job.finish(true);
    Ok(output)
}

/// For tests: builds the kernels on this machine's card (`false` only without a card; a shader the driver rejects
/// panics), so that a test of the resident stage cannot pass by skipping it.
#[doc(hidden)]
pub fn card_for_test() -> bool {
    GPU.for_test(Gpu::new).is_some()
}

#[cfg(test)]
mod table_size_tests {
    use super::*;
    use crate::grade_table::GradeTable;
    use std::sync::Arc;

    /// The shared buffer of the grading tables is the sum over the active layers that have one: 48 layers with a
    /// 33³ table are 20.7 MB, more than a card with a small binding limit takes (the processor computes then).
    #[test]
    fn the_shared_table_buffer_counts_every_active_layer_with_a_table() {
        let layer = Layer::new(crate::Mask::Brush { points: Vec::new(), radius: 0.1, hardness: 0.5, flow: 1.0, density: 1.0, auto: None }, crate::Adjustments::default());
        let table = Arc::new(GradeTable::new(33, vec![0.0; 33 * 33 * 33 * 3]).unwrap());
        let one = 33u64 * 33 * 33 * 3 * 4;
        let tables: Vec<Option<Arc<GradeTable>>> = vec![Some(table.clone()), None, Some(table.clone()), Some(table)];
        // layer 1 has no table, layer 3 is not active
        let active = [(0usize, &layer), (1, &layer), (2, &layer)];
        assert_eq!(tables_bytes(&active, &tables), 2 * one);
        assert_eq!(tables_bytes(&active, &[]), 0);
        let many: Vec<Option<Arc<GradeTable>>> = vec![tables[0].clone(); MAX_LAYERS];
        let all: Vec<(usize, &Layer)> = (0..MAX_LAYERS).map(|i| (i, &layer)).collect();
        assert!(tables_bytes(&all, &many) > 16 << 20, "more than a 16 MiB binding limit");
    }
}
