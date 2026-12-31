//! Stacking on the graphics card: the steps of the second pass that work on every pixel of every frame – the frame in
//! the geometry of the reference, its pyramid, the evidence of structure, the weighted sums and the finished picture –
//! as compute passes (`card.wgsl`) on the shared device. A frame goes up once, the sums stay on the card until the last
//! frame, the result comes back once. The reference on the processor is [`crate::stack::Processor`].
//!
//! - **Cut into short pieces:** every pass runs over strips of rows, about [`pools::gpu_budget::SLICE`] of card time
//!   together, with a look at the cancel flag and at waiting jobs of higher precedence in between. Images are bound in
//!   windows of the rows a strip reads, so one image may be larger than a binding (128 MiB on some cards).
//! - **Memory:** one booking per stack in the memory book of the card. The sums are there for the whole picture; what a
//!   frame needs on its way to them is there for a strip of rows with its margins ([`Strip`]), as many strips one after
//!   the other as the room asks for ([`Card::strips`]). So every file is read and demosaiced once, however little room
//!   there is; when even [`MOST_STRIPS`] do not fit, the processor computes.
//! - **Weights from the depth map** come as data ([`Prior`], uploaded per frame): the shader only samples them.
//! - **Failures:** an error, a card that is lost, or work the driver dropped ends the stack ([`Stop::Card`]); nothing of
//!   it counts. After a loss it starts once more on the new device, otherwise the processor computes.
//! - **Precision:** where a pixel lies in a frame is computed in double precision for the middle of every 64 × 64 tile
//!   and in single precision from there, good to about 10⁻⁵ pixels.

use crate::fuse::{Method, Prior, FAINT, HARDER, NOISE_ENERGY, POWER, SOFT};
use crate::geometry::Breathing;
use crate::memory::Cut;
use crate::plan::Plan;
use crate::stack::{Band, Stacker, Stop};
use merge_core::align::Centre;
use merge_core::{profile, Control, Error};
use pools::{GpuDevice, GpuError};
use rayon::prelude::*;
use std::ops::Range;

/// Share of the card's budget a stack may take: the picture on screen needs the rest while the stack computes.
const SHARE: f64 = 0.6;
/// With more strips than this most of the work is margins.
const MOST_STRIPS: usize = 8;
/// Side of the tiles whose middle is placed in double precision.
const TILE: usize = 64;
const PER_TILE: usize = 8;
/// Rows around the places a strip reads: the kernel (3) and rounding; the uploaded part leaves a few more.
const REACH: f64 = 5.0;
const WHAT: &str = "focus stack";

// ---------------------------------------------------------------- the card for one merge

/// Whether the card may still compute for this pass over the stack.
pub(crate) struct Trust {
    on: bool,
    /// losses of the device so far, and whether the card was asked again after one
    losses: u64,
    again: bool,
}

impl Trust {
    pub fn of_the_session() -> Trust {
        Trust { on: pools::exec::stage(pools::Stage::FocusStack) && pools::gpu_allowed(), losses: pools::gpu_health::losses(), again: false }
    }

    /// No card.
    #[cfg(test)]
    pub fn none() -> Trust {
        Trust { on: false, ..Trust::of_the_session() }
    }

    pub fn may_compute(&self) -> bool {
        self.on && pools::gpu_allowed()
    }

    /// `what` did not come to its end because of `error`: after a loss there is a new device, and it is asked once.
    pub fn failed(&mut self, error: &GpuError, what: &str) {
        let lost = pools::gpu_health::losses() != self.losses && !pools::gpu_health::gave_up();
        if lost && !self.again {
            eprintln!("{what}: the card was lost, once more on a new device: {error:?}");
            self.again = true;
            return;
        }
        pools::compute_path::note_fallback(if matches!(error, GpuError::TooLarge) { pools::compute_path::Reason::Memory } else { pools::compute_path::Reason::GpuError });
        eprintln!("{what}: GPU failed, the processor computes: {error:?}");
        self.on = false;
    }
}

/// The card as the second pass sees it: whether it may still compute, and with how much memory.
pub(crate) struct Card {
    trust: Trust,
    /// stacks the card finished
    pub finished: usize,
    /// at least this many strips (tests)
    pub least_strips: usize,
    /// as if a binding could hold no more than this (tests)
    pub most_bytes: Option<u64>,
}

/// What a stack may take.
pub(crate) struct Room {
    /// on the card
    pub card: u64,
    /// of the memory of the processor (`None`: no limit)
    pub host: Option<u64>,
    /// one buffer
    pub buffer: u64,
    /// the card uses the memory of the processor
    pub shared: bool,
}

impl Card {
    pub fn of_the_session() -> Card {
        Card { trust: Trust::of_the_session(), finished: 0, least_strips: 1, most_bytes: None }
    }

    /// No card: everything on the processor.
    #[cfg(test)]
    pub fn none() -> Card {
        Card { trust: Trust::none(), ..Card::of_the_session() }
    }

    /// In how many strips the card should compute the stack within `host` bytes of the processor's memory, and how large
    /// its buffers are there; `None`: the processor does.
    pub fn strips(&self, plan: &Plan, levels: usize, margin: usize, host: Option<u64>) -> Option<(Cut, u64)> {
        if !self.trust.may_compute() {
            return None;
        }
        let k = kernels()?;
        pools::gpu_ledger::look();
        let budget = (SHARE * k.dev.ledger.budget() as f64) as u64;
        let room = Room { card: budget, host, buffer: k.dev.limits.max_buffer_size, shared: k.dev.direct_mapping() };
        let strips = self.strips_within(&room, plan, levels, margin, &|bytes| k.dev.ledger.could_make_room(bytes));
        if strips.is_none() {
            pools::compute_path::note_fallback(pools::compute_path::Reason::Memory);
        }
        strips
    }

    /// The fewest strips whose buffers fit `room` and are `free` to take, if need be with no frame read ahead.
    pub fn strips_within(&self, room: &Room, plan: &Plan, levels: usize, margin: usize, free: &dyn Fn(u64) -> bool) -> Option<(Cut, u64)> {
        let size = crate::memory::Size::of(plan);
        let cuts = [true, false].into_iter().flat_map(|ahead| (self.least_strips..=MOST_STRIPS.max(self.least_strips)).map(move |parts| Cut { parts, ahead }));
        cuts.into_iter().find_map(|cut| {
            let need = Need::of(plan, &plan.used(), levels, margin, cut.parts);
            // on a card that shares the memory with the processor its buffers count there as well
            let shared = if room.shared { need.bytes() } else { 0 };
            let fits = need.largest() <= room.buffer && need.bytes() <= room.card && free(need.bytes()) && room.host.is_none_or(|h| size.beside_card(cut.ahead) + shared <= h);
            fits.then_some((cut, shared))
        })
    }

    /// `band` is the whole picture.
    pub fn stacker<'a>(&self, band: &'a Band<'a>, margin: usize, strips: usize) -> Result<Box<dyn Stacker + 'a>, GpuError> {
        let mut stack = Stack::new(kernels().ok_or(GpuError::Unavailable)?, band, margin, strips)?;
        stack.binding = stack.binding.min(self.most_bytes.unwrap_or(u64::MAX));
        Ok(Box::new(stack))
    }

    /// A stack did not come to its end because of `error`.
    pub fn failed(&mut self, error: &GpuError) {
        self.trust.failed(error, WHAT);
    }
}

/// Rows of the picture that are computed together, with the margin their pyramid needs.
struct Strip {
    /// first row and size per level (width, height); the first row is a whole one on every level
    top: usize,
    levels: Vec<(usize, usize)>,
    /// the rows it is there for, in the picture
    keep: Range<usize>,
    /// rows of the sensor that any frame needs for it
    source: Range<usize>,
}

impl Strip {
    /// Rows of level `l` it adds to the sums, counted from its own first row there.
    fn kept(&self, l: usize) -> Range<usize> {
        let last = self.top + self.levels[0].1 == self.keep.end;
        (self.keep.start - self.top) >> l..if last { self.levels[l].1 } else { (self.keep.end - self.top) >> l }
    }
}

fn halves(w: usize, h: usize, levels: usize) -> Vec<(usize, usize)> {
    (0..levels).map(|l| (w.div_ceil(1 << l), h.div_ceil(1 << l))).collect()
}

/// Strips and buffers of a stack.
struct Need {
    strips: Vec<Strip>,
    /// size of the picture per level
    levels: Vec<(usize, usize)>,
    /// size of the buffers a strip uses: the frame, the levels
    source_bytes: u64,
    strip_levels: Vec<(usize, usize)>,
}

impl Need {
    fn of(plan: &Plan, frames: &[usize], levels: usize, margin: usize, strips: usize) -> Need {
        let (area, centre) = (plan.area, Centre::of(plan.w, plan.h));
        let rows = area.h.div_ceil(strips).next_multiple_of(1 << (levels - 1));
        let strips: Vec<Strip> = (0..area.h)
            .step_by(rows)
            .map(|from| {
                let to = (from + rows).min(area.h);
                let (top, bottom) = (from.saturating_sub(margin), (to + margin).min(area.h));
                let read = |i: &usize| rows_read(&plan.motion[*i], &centre, plan.h, (area.x, area.y + top, area.w, bottom - top), 2.0 * REACH);
                let source = frames.iter().map(read).reduce(|a, b| a.start.min(b.start)..a.end.max(b.end)).unwrap_or(0..1);
                Strip { top, levels: halves(area.w, bottom - top, levels), keep: from..to, source }
            })
            .collect();
        let tallest = strips.iter().map(|s| s.levels[0].1).max().unwrap_or(1);
        // the frame's buffer holds the squares of the bands once the frame is warped
        let source_bytes = strips.iter().map(|s| s.source.len() * plan.w * 12).max().unwrap_or(0).max(area.w * tallest * 8) as u64;
        Need { strips, levels: halves(area.w, area.h, levels), source_bytes, strip_levels: halves(area.w, tallest, levels) }
    }

    /// Sums 16 bytes per pixel of the picture on every level, colour 12 and evidence 4 per pixel of a strip.
    fn bytes(&self) -> u64 {
        let pixels = |l: &[(usize, usize)]| l.iter().map(|(w, h)| (w * h) as u64).sum::<u64>();
        self.source_bytes + 16 * (pixels(&self.levels) + pixels(&self.strip_levels))
    }

    fn largest(&self) -> u64 {
        self.source_bytes.max((self.levels[0].0 * self.levels[0].1 * 16) as u64)
    }
}

/// Rows of a frame of `rows` rows that the output rectangle (x, y, w, h) reads, with `reach` rows on either side. The
/// outermost places lie on the rectangle's border.
fn rows_read(m: &Breathing, centre: &Centre, rows: usize, (x, y, w, h): (usize, usize, usize, usize), reach: f64) -> Range<usize> {
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    let mut see = |x: usize, y: usize| {
        let v = m.at(x as f64, y as f64, centre).1;
        (lo, hi) = (lo.min(v), hi.max(v));
    };
    for i in (0..w).step_by(TILE).chain([w - 1]) {
        see(x + i, y);
        see(x + i, y + h - 1);
    }
    for i in (0..h).step_by(TILE).chain([h - 1]) {
        see(x, y + i);
        see(x + w - 1, y + i);
    }
    let last = (rows - 1) as f64;
    (lo - reach).floor().clamp(0.0, last) as usize..(hi + reach).ceil().clamp(0.0, last) as usize + 1
}

// ---------------------------------------------------------------- shaders

/// A pass and what one pixel of it costs in relation to the others (its reads, roughly).
#[derive(Clone, Copy)]
enum Kernel {
    Warp,
    Reduce,
    Detail,
    Blend,
    Collapse,
}

const KERNELS: [(&str, u64); 5] = [("warp", 28), ("reduce", 20), ("detail", 10), ("blend", 28), ("collapse", 6)];

struct Kernels {
    dev: &'static GpuDevice,
    layout: wgpu::BindGroupLayout,
    pipes: Vec<wgpu::ComputePipeline>,
    pacer: pools::gpu_budget::SlicePacer,
}

static PATH: pools::GpuPath<Kernels> = pools::GpuPath::new(WHAT);

fn kernels() -> Option<&'static Kernels> {
    PATH.get(Kernels::new)
}

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm {
    label: WHAT,
    formats: &[pools::WarmFormat::Mosaic],
    run: || {
        let _ = kernels();
    },
};

/// The shader with the values the reference works with: they are written down once, in [`crate::fuse`] and here.
pub(crate) fn shader() -> String {
    let weights = [("NOISE_ENERGY", NOISE_ENERGY), ("SOFT", SOFT), ("HARDER", HARDER), ("FAINT", FAINT)];
    let weights: String = weights.iter().map(|(name, v)| format!("const {name}: f32 = {v:?};\n")).collect();
    format!("{weights}const TILE = {TILE}u;\n{}", include_str!("card.wgsl"))
}

impl Kernels {
    fn new(dev: &'static GpuDevice) -> Result<Kernels, pools::NoDevice> {
        pools::gpu_device::validated(&dev.device, || {
            // SAFETY: all loops of `card.wgsl` run over constant ranges of at most 6 steps
            let module = unsafe { pools::trusted_shader(&dev.device, WHAT, &shader()) };
            let entries: Vec<_> = (0..1 + BINDINGS as u32)
                .map(|binding| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: if binding == 0 { wgpu::BufferBindingType::Uniform } else { wgpu::BufferBindingType::Storage { read_only: binding < 6 } }, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                })
                .collect();
            let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(WHAT), entries: &entries });
            let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipe = |(entry, _): &(&str, u64)| dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: Some(&pl), module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: pools::pipeline_cache() });
            Kernels { dev, pipes: KERNELS.iter().map(pipe).collect(), layout, pacer: pools::gpu_budget::SlicePacer::new() }
        })
    }
}

/// Settings of a pass (`Pass` in the shader, see there).
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Pass {
    at: [u32; 2],
    size: [u32; 2],
    whole: [u32; 2],
    other: [u32; 2],
    base: [u32; 8],
    finer: [u32; 4],
    affine: [f32; 4],
    gain: [f32; 4],
    curve: [f32; 4],
    noise: [f32; 4],
    flags: [u32; 4],
    prior: [u32; 4],
    prior_at: [i32; 4],
    tight: [u32; 4],
    tight_at: [i32; 4],
}

/// Storage bindings: five read, two written.
const BINDINGS: usize = 7;

/// An image on the card, or the part of one from row `first` on.
#[derive(Clone, Copy)]
struct Image<'a> {
    buffer: &'a wgpu::Buffer,
    /// values per row
    row: usize,
    first: usize,
    rows: usize,
}

/// What a binding shows of its buffer.
#[derive(Clone, Copy)]
struct View<'a> {
    buffer: &'a wgpu::Buffer,
    offset: u64,
    bytes: u64,
    /// index of the first value in the whole image
    base: u32,
}

impl<'a> Image<'a> {
    fn view(&self, dev: &GpuDevice, rows: Range<usize>) -> Result<View<'a>, GpuError> {
        if rows.start < self.first || rows.end > self.first + self.rows || rows.is_empty() {
            return Err(GpuError::Failed(format!("{WHAT}: rows {rows:?} of {} from {} on", self.rows, self.first)));
        }
        let align = dev.limits.min_storage_buffer_offset_alignment as u64;
        let at = |y: usize| ((y - self.first) * self.row * 4) as u64;
        let offset = at(rows.start) / align * align;
        Ok(View { buffer: self.buffer, offset, bytes: at(rows.end) - offset, base: (offset / 4) as u32 + (self.first * self.row) as u32 })
    }
}

fn whole(buffer: &wgpu::Buffer) -> View<'_> {
    View { buffer, offset: 0, bytes: buffer.size(), base: 0 }
}

type Views<'a> = [Option<View<'a>>; BINDINGS];

/// Passes recorded one after the other and submitted in slices of card time.
struct Work<'a> {
    k: &'static Kernels,
    ctl: &'a Control<'a>,
    /// buffers for bindings a pass does not use: one to read, two to write
    unused: &'a [wgpu::Buffer; 3],
    binding: u64,
    enc: Option<wgpu::CommandEncoder>,
    units: u64,
    errors: u64,
}

impl<'a> Work<'a> {
    fn dev(&self) -> &'static GpuDevice {
        self.k.dev
    }

    /// Records `kernel` over the rectangle `at`, `size` of its output.
    fn record(&mut self, kernel: Kernel, pass: &Pass, at: (usize, usize), size: (usize, usize), views: &Views) -> Result<(), GpuError> {
        let mut p = *pass;
        (p.at, p.size) = ([at.0 as u32, at.1 as u32], [size.0 as u32, size.1 as u32]);
        // base: A, B, C, D, then the two outputs; E is always bound whole
        for (b, v) in [0, 1, 2, 3, 5, 6].into_iter().enumerate() {
            p.base[b] = views[v].map_or(0, |v| v.base);
        }
        let dev = self.dev();
        let settings = pools::try_buffer_init(&dev.device, Some(WHAT), bytemuck::bytes_of(&p), wgpu::BufferUsages::UNIFORM).ok_or_else(|| GpuError::Failed("settings".into()))?;
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: settings.as_entire_binding() }];
        for (i, v) in views.iter().enumerate() {
            let v = v.unwrap_or_else(|| whole(&self.unused[i.saturating_sub(4)]));
            entries.push(wgpu::BindGroupEntry { binding: i as u32 + 1, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: v.buffer, offset: v.offset, size: wgpu::BufferSize::new(v.bytes) }) });
        }
        let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.k.layout, entries: &entries });
        let enc = self.enc.get_or_insert_with(|| dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(WHAT) }));
        let (name, cost) = KERNELS[kernel as usize];
        let mut c = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(name), timestamp_writes: None });
        c.set_pipeline(&self.k.pipes[kernel as usize]);
        c.set_bind_group(0, &bind, &[]);
        c.dispatch_workgroups(size.0.div_ceil(8) as u32, size.1.div_ceil(8) as u32, 1);
        drop(c);
        self.units += (size.0 * size.1) as u64 * cost;
        Ok(())
    }

    /// Runs `kernel` over the rows `over` of an output `w` pixels wide, some at a time; `views` tells what they read and
    /// write.
    fn run(&mut self, kernel: Kernel, pass: &Pass, w: usize, over: Range<usize>, views: &dyn Fn(Range<usize>) -> Result<Views<'a>, GpuError>) -> Result<(), Stop> {
        let cost = KERNELS[kernel as usize].1 * w as u64;
        let mut y = over.start;
        while y < over.end {
            let mut rows = (over.end - y).min(self.left(cost));
            let seen = loop {
                let v = views(y..y + rows)?;
                if self.binds(&v) {
                    break v;
                }
                rows = smaller(rows)?;
            };
            self.record(kernel, pass, (0, y), (w, rows), &seen)?;
            y += rows;
            self.flush_when_full()?;
        }
        Ok(())
    }

    /// Rows of `cost` units each that still fit the slice, at least 8.
    fn left(&self, cost: u64) -> usize {
        match self.k.pacer.units_per_slice() {
            Some(n) => ((n.saturating_sub(self.units) / cost.max(1)) as usize / 8 * 8).max(8),
            None => usize::MAX,
        }
    }

    fn binds(&self, views: &Views) -> bool {
        views.iter().flatten().all(|v| v.bytes <= self.binding)
    }

    fn flush_when_full(&mut self) -> Result<(), Stop> {
        // a rest of a sixteenth of a slice is not worth a pass of its own
        match self.k.pacer.units_per_slice() {
            Some(n) if self.units >= n / 16 * 15 => self.flush(),
            _ => Ok(()),
        }
    }

    /// Submits what is recorded and waits for it; then the card is free for a job of higher precedence for a moment.
    fn flush(&mut self) -> Result<(), Stop> {
        if let Some(enc) = self.enc.take() {
            let dev = self.dev();
            let t = sysdirs::clock::Instant::now();
            pools::gpu_queue::submit_and_wait(&dev.device, &dev.queue, enc.finish(), pools::gpu_stage::PATIENCE, WHAT)?;
            self.k.pacer.learn(self.units, t.elapsed());
            self.units = 0;
        }
        self.healthy()?;
        pools::card::between_slices().map_err(|_| Error::Cancelled)?;
        Ok(self.ctl.check()?)
    }

    /// `Err` when the card reported an error since the stack began: what it holds is not to be trusted.
    fn healthy(&self) -> Result<(), GpuError> {
        if pools::gpu_errors() == self.errors {
            Ok(())
        } else {
            Err(GpuError::Failed("a GPU error happened during the stack".into()))
        }
    }
}

/// The next smaller number of rows (or columns) to try when a strip reads more than a binding holds.
fn smaller(n: usize) -> Result<usize, GpuError> {
    if n <= 8 {
        return Err(GpuError::TooLarge);
    }
    Ok((n / 2).next_multiple_of(8).min(n - 1))
}

// ---------------------------------------------------------------- a stack

struct Stack<'a> {
    band: &'a Band<'a>,
    k: &'static Kernels,
    need: Need,
    _booking: pools::gpu_ledger::Booking,
    source: wgpu::Buffer,
    lanczos: wgpu::Buffer,
    tiles: wgpu::Buffer,
    /// maps on the cell grid: the small areas, then the weights of the frame that is added
    maps: wgpu::Buffer,
    /// values of the first of them
    fixed: usize,
    /// per level of a strip: colour in the root domain, evidence of structure
    colour: Vec<wgpu::Buffer>,
    evidence: Vec<wgpu::Buffer>,
    /// per level of the picture: weighted sums
    sums: Vec<wgpu::Buffer>,
    unused: [wgpu::Buffer; 3],
    /// most bytes of a binding
    binding: u64,
    errors: u64,
}

fn values_of(p: &Prior) -> Vec<f32> {
    p.levels().iter().flat_map(|l| l.v.iter().copied()).collect()
}

impl<'a> Stack<'a> {
    fn new(k: &'static Kernels, band: &'a Band<'a>, margin: usize, strips: usize) -> Result<Stack<'a>, GpuError> {
        use wgpu::BufferUsages as Use;
        let (dev, plan) = (k.dev, band.plan);
        let need = Need::of(plan, band.frames, band.noise.len(), margin, strips);
        let booking = dev.ledger.book(pools::gpu_ledger::Class::Work, need.bytes()).ok_or(GpuError::TooLarge)?;
        let errors = pools::gpu_errors();
        let scope = pools::gpu_scope::JobScope::open(&dev.device, WHAT);
        let work = Use::STORAGE | Use::COPY_SRC | Use::COPY_DST;
        let make = |bytes: u64, usage: Use| dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some(WHAT), size: bytes.max(16), usage, mapped_at_creation: false });
        let level = |of: &[(usize, usize)], values: usize| of.iter().map(|(w, h)| make((w * h * values * 4) as u64, work)).collect::<Vec<_>>();
        let filled = |v: &[f32]| pools::try_buffer_init(&dev.device, Some(WHAT), bytemuck::cast_slice(v), Use::STORAGE | Use::COPY_DST).ok_or_else(|| GpuError::Failed("tables".into()));
        // room for the weights of a frame behind the map that stays
        let mut maps = band.tight.map(values_of).unwrap_or_default();
        let fixed = maps.len();
        let cells = Prior::size(plan.depth.w, plan.depth.h);
        maps.resize(fixed + cells, 0.0);
        let phases: Vec<f32> = (0..=256).flat_map(|i| *band.lanczos.w(i as f64 / 256.0)).collect();
        let stack = Stack {
            source: make(need.source_bytes, if dev.direct_mapping() { work | Use::MAP_WRITE } else { work }),
            lanczos: filled(&phases)?,
            tiles: make((band.w.div_ceil(TILE) * need.strip_levels[0].1.div_ceil(TILE) * PER_TILE * 4) as u64, work),
            maps: filled(&maps)?,
            fixed,
            colour: level(&need.strip_levels, 3),
            evidence: level(&need.strip_levels, 1),
            sums: level(&need.levels, 4),
            unused: std::array::from_fn(|_| make(16, work)),
            band,
            k,
            need,
            _booking: booking,
            binding: dev.max_buffer,
            errors,
        };
        let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(WHAT) });
        stack.sums.iter().for_each(|b| enc.clear_buffer(b, 0, None));
        pools::gpu_queue::submit(&dev.queue, [enc.finish()], WHAT)?;
        if !scope.close() {
            return Err(GpuError::Failed("the buffers".into()));
        }
        Ok(stack)
    }

    fn work<'b>(&'b self, ctl: &'b Control<'b>) -> Work<'b> {
        Work { k: self.k, ctl, unused: &self.unused, binding: self.binding, enc: None, units: 0, errors: self.errors }
    }

    fn colour(&self, s: &Strip, l: usize) -> Image<'_> {
        Image { buffer: &self.colour[l], row: 3 * s.levels[l].0, first: 0, rows: s.levels[l].1 }
    }
    fn evidence(&self, s: &Strip, l: usize) -> Image<'_> {
        Image { buffer: &self.evidence[l], row: s.levels[l].0, first: 0, rows: s.levels[l].1 }
    }
    /// The squares of a level, in the buffer the frame came in.
    fn squares(&self, s: &Strip, l: usize) -> Image<'_> {
        Image { buffer: &self.source, row: 2 * s.levels[l].0, first: 0, rows: s.levels[l].1 }
    }
    /// The sums at the rows `y` of a strip.
    fn sums(&self, s: &Strip, l: usize, y: &Range<usize>) -> Result<View<'_>, GpuError> {
        let (w, h) = self.need.levels[l];
        let top = s.top >> l;
        Image { buffer: &self.sums[l], row: 4 * w, first: 0, rows: h }.view(self.k.dev, top + y.start..top + y.end)
    }

    /// Settings of a pass that writes level `l` of a strip and reads `other` beside it.
    fn pass(&self, s: &Strip, l: usize, other: (usize, usize)) -> Pass {
        let (w, h) = s.levels[l];
        let foot = self.band.curve.foot();
        let finer = if l > 0 { s.levels[l - 1] } else { (0, 0) };
        Pass {
            whole: [w as u32, h as u32],
            other: [other.0 as u32, other.1 as u32],
            finer: [finer.0 as u32, finer.1 as u32, (s.top >> l) as u32, 0],
            curve: [foot, foot.sqrt(), 0.0, POWER[l.min(POWER.len() - 1)]],
            ..Default::default()
        }
    }

    /// Where `map` (its values from `offset` on) is read at the pixels of level `l` of a strip.
    fn cells(&self, map: &Prior, offset: usize, s: &Strip, l: usize) -> ([u32; 4], [i32; 4]) {
        let px = 1i32 << l;
        let (m, cell) = (map.level_for(px as f64), self.band.plan.depth.cell as i32);
        let before: usize = map.levels()[..m].iter().map(|p| p.v.len()).sum();
        let p = &map.levels()[m];
        // (x0 + x·px − (cell − 1) / 2) / (cell·2^m), as a fraction of whole numbers
        let at = |start: usize| 2 * start as i32 - cell + 1;
        ([(offset + before) as u32, p.w as u32, p.h as u32, 0], [at(self.band.x0), at(self.band.y0 + s.top), 2 * px, 2 * cell << m])
    }

    /// The rows of the sensor a strip reads, into the frame's buffer.
    fn upload(&self, s: &Strip, rgb: &[[f32; 3]]) -> Result<(), GpuError> {
        const PIECE: usize = 8 << 20;
        let (dev, w) = (self.k.dev, self.band.plan.w);
        let data: &[u8] = bytemuck::cast_slice(&rgb[s.source.start * w..s.source.end * w]);
        if dev.direct_mapping() {
            let part = self.source.slice(..data.len() as u64);
            pools::gpu_queue::map_idle(&dev.device, part, wgpu::MapMode::Write, WHAT)?;
            let copied = data.par_chunks(PIECE).enumerate().try_for_each(|(i, piece)| {
                let at = (i * PIECE) as u64;
                self.source.slice(at..at + piece.len() as u64).get_mapped_range_mut().map(|mut m| m.slice(..).copy_from_slice(piece))
            });
            self.source.unmap();
            return copied.map_err(|e| GpuError::Failed(format!("upload: {e:?}")));
        }
        // in pieces the driver can give back again before the next ones
        for (i, piece) in data.chunks(8 * PIECE).enumerate() {
            dev.queue.write_buffer(&self.source, (i * 8 * PIECE) as u64, piece);
            pools::gpu_queue::submit_and_wait(&dev.device, &dev.queue, dev.device.create_command_encoder(&Default::default()).finish(), pools::gpu_stage::PATIENCE, WHAT)?;
        }
        Ok(())
    }

    /// The middle of every tile in the frame, see `warp` in the shader.
    fn tiles(&self, s: &Strip, m: &Breathing) -> Vec<f32> {
        let Band { x0, w, centre: c, .. } = self.band;
        let (y0, h) = (self.band.y0 + s.top, s.levels[0].1);
        let k = m.k / (c.s * c.s);
        let across = w.div_ceil(TILE);
        (0..across * h.div_ceil(TILE))
            .flat_map(|i| {
                let (x, y) = ((x0 + (i % across) * TILE + TILE / 2) as f64, (y0 + (i / across) * TILE + TILE / 2) as f64);
                let (xs, ys) = m.at(x, y, c);
                let (dx, dy) = (x - c.cx, y - c.cy);
                [xs.floor() as f32, ys.floor() as f32, (xs - xs.floor()) as f32, (ys - ys.floor()) as f32, dx as f32, dy as f32, (1.0 + k * (dx * dx + dy * dy)) as f32, 0.0]
            })
            .collect()
    }

    /// The frame in the geometry of the reference: level 0.
    fn warp<'b>(&'b self, work: &mut Work<'b>, strip: &Strip, m: &Breathing, gain: [f32; 3]) -> Result<(), Stop> {
        let (band, plan) = (self.band, self.band.plan);
        let (w, h) = strip.levels[0];
        let (y0, s) = (band.y0 + strip.top, band.centre.s);
        let mut pass = self.pass(strip, 0, (plan.w, plan.h));
        pass.affine = [(1.0 + m.a[0]) as f32, m.a[1] as f32, m.a[3] as f32, (1.0 + m.a[4]) as f32];
        pass.gain = [gain[0], gain[1], gain[2], 0.0];
        pass.curve[2] = (m.k / (s * s)) as f32;
        let source = Image { buffer: &self.source, row: 3 * plan.w, first: strip.source.start, rows: strip.source.len() };
        let mut y = 0;
        while y < h {
            let mut rows = (h - y).min(work.left(KERNELS[Kernel::Warp as usize].1 * w as u64));
            let mut x = 0;
            // a turned frame: a wide strip reads many rows, so it is cut across as well
            while x < w {
                let mut columns = w - x;
                let views = loop {
                    let read = rows_read(m, &band.centre, plan.h, (band.x0 + x, y0 + y, columns, rows), REACH);
                    let mut v: Views = [None; BINDINGS];
                    (v[0], v[1], v[2]) = (Some(source.view(work.dev(), read)?), Some(whole(&self.lanczos)), Some(whole(&self.tiles)));
                    v[5] = Some(self.colour(strip, 0).view(work.dev(), y..y + rows)?);
                    if work.binds(&v) {
                        break v;
                    }
                    // fewer rows only before the strip has begun
                    if x == 0 && (rows > columns || columns <= 8) {
                        rows = smaller(rows)?;
                    } else {
                        columns = smaller(columns)?;
                    }
                };
                work.record(Kernel::Warp, &pass, (x, y), (columns, rows), &views)?;
                x += columns;
            }
            y += rows;
            work.flush_when_full()?;
        }
        Ok(())
    }

    /// Bands, evidence and weights of all levels of a strip, onto the sums.
    fn blend<'b>(&'b self, work: &mut Work<'b>, s: &Strip, prior: &Prior) -> Result<(), Stop> {
        let (dev, sizes) = (self.k.dev, &s.levels);
        let look = matches!(self.band.method, Method::Auto | Method::Sharpest);
        for l in 0..sizes.len() {
            let last = l + 1 == sizes.len();
            let ((w, h), next) = (sizes[l], if last { sizes[l] } else { sizes[l + 1] });
            let seen = look && !last;
            let tight = self.band.tight.filter(|_| seen);
            let mut pass = self.pass(s, l, next);
            pass.flags = [seen as u32, last as u32, (seen && l > 0) as u32, tight.is_some() as u32];
            pass.noise = [self.band.noise[l].band, self.band.noise[l].detail, 0.0, 0.0];
            (pass.prior, pass.prior_at) = self.cells(prior, self.fixed, s, l);
            if let Some(t) = tight {
                (pass.tight, pass.tight_at) = self.cells(t, 0, s, l);
            }
            if !last {
                let down = self.pass(s, l + 1, sizes[l]);
                work.run(Kernel::Reduce, &down, next.0, 0..next.1, &|y| {
                    let mut v: Views = [None; BINDINGS];
                    v[0] = Some(self.colour(s, l).view(dev, doubled(&y, h))?);
                    v[5] = Some(self.colour(s, l + 1).view(dev, y)?);
                    Ok(v)
                })?;
            }
            if seen {
                work.run(Kernel::Detail, &pass, w, 0..h, &|y| {
                    let mut v: Views = [None; BINDINGS];
                    v[0] = Some(self.colour(s, l).view(dev, around(&y, 1, h))?);
                    v[1] = Some(self.colour(s, l + 1).view(dev, halved(&y, next.1))?);
                    v[5] = Some(self.squares(s, l).view(dev, y)?);
                    Ok(v)
                })?;
            }
            // the margins only pass their evidence on to the coarser levels
            let kept = s.kept(l);
            for (rows, adds) in [(0..kept.start, false), (kept.clone(), true), (kept.end..h, false)] {
                if rows.is_empty() || !(adds || seen) {
                    continue;
                }
                pass.finer[3] = adds as u32;
                work.run(Kernel::Blend, &pass, w, rows, &|y| {
                    let mut v: Views = [None; BINDINGS];
                    v[0] = Some(self.colour(s, l).view(dev, y.clone())?);
                    if !last {
                        v[1] = Some(self.colour(s, l + 1).view(dev, halved(&y, next.1))?);
                    }
                    if seen {
                        v[2] = Some(self.squares(s, l).view(dev, around(&y, 2, h))?);
                        if l > 0 {
                            v[3] = Some(self.evidence(s, l - 1).view(dev, doubled(&y, sizes[l - 1].1))?);
                        }
                        v[5] = Some(self.evidence(s, l).view(dev, y.clone())?);
                    }
                    v[4] = Some(whole(&self.maps));
                    if adds {
                        v[6] = Some(self.sums(s, l, &y)?);
                    }
                    Ok(v)
                })?;
            }
        }
        Ok(())
    }

    /// The sums over their weights, put together level by level; the finest one in linear light.
    fn collapse<'b>(&'b self, work: &mut Work<'b>, s: &Strip) -> Result<(), Stop> {
        let (dev, sizes) = (self.k.dev, &s.levels);
        for l in (0..sizes.len()).rev() {
            let last = l + 1 == sizes.len();
            let next = if last { sizes[l] } else { sizes[l + 1] };
            let mut pass = self.pass(s, l, next);
            pass.flags = [(l == 0) as u32, last as u32, 0, 0];
            work.run(Kernel::Collapse, &pass, sizes[l].0, 0..sizes[l].1, &|y| {
                let mut v: Views = [None; BINDINGS];
                v[0] = Some(self.sums(s, l, &y)?);
                if !last {
                    v[1] = Some(self.colour(s, l + 1).view(dev, halved(&y, next.1))?);
                }
                v[5] = Some(self.colour(s, l).view(dev, y)?);
                Ok(v)
            })?;
        }
        work.flush()
    }

    /// The rows a finished strip is there for.
    fn read_back(&self, s: &Strip, out: &mut [[f32; 3]], ctl: &Control) -> Result<(), Stop> {
        const PIECE: usize = 64 << 20;
        let (dev, w) = (self.k.dev, self.band.w);
        let rows = (PIECE / (12 * w)).max(1);
        let usage = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
        let staging = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some(WHAT), size: (rows.min(s.keep.len()) * w * 12) as u64, usage, mapped_at_creation: false });
        for (i, part) in out.chunks_mut(rows * w).enumerate() {
            let bytes = (part.len() * 12) as u64;
            let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(WHAT) });
            enc.copy_buffer_to_buffer(&self.colour[0], ((s.keep.start - s.top + i * rows) * w * 12) as u64, &staging, 0, bytes);
            let index = pools::gpu_queue::submit(&dev.queue, [enc.finish()], WHAT)?;
            pools::gpu_queue::map_read(&dev.device, staging.slice(..bytes), &index, pools::gpu_stage::PATIENCE, WHAT)?;
            {
                let seen = staging.slice(..bytes).get_mapped_range().map_err(|e| GpuError::Failed(format!("read back: {e:?}")))?;
                bytemuck::cast_slice_mut::<[f32; 3], u8>(part).copy_from_slice(&seen);
            }
            staging.unmap();
            ctl.check()?;
        }
        Ok(())
    }
}

/// `y` and `n` rows on either side, within `h`.
fn around(y: &Range<usize>, n: usize, h: usize) -> Range<usize> {
    y.start.saturating_sub(n)..(y.end + n).min(h)
}

/// The rows of a finer level (`h` rows) that the 5-tap reduction to the rows `y` reads.
fn doubled(y: &Range<usize>, h: usize) -> Range<usize> {
    (2 * y.start).saturating_sub(2)..(2 * y.end + 1).min(h)
}

/// The rows of a coarser level (`h` rows) that the expansion to the rows `y` reads.
fn halved(y: &Range<usize>, h: usize) -> Range<usize> {
    (y.start / 2).min(h - 1)..((y.end - 1) / 2 + 2).min(h)
}

/// The purpose of a stack on the card: the user waits for it, but what he looks at goes first.
fn turn() -> Result<pools::card::Turn, GpuError> {
    pools::card::turn_as(pools::card::purpose().min(pools::card::Purpose::Full), WHAT).ok_or(GpuError::Unavailable)
}

impl Stacker for Stack<'_> {
    fn add(&mut self, i: usize, rgb: Vec<[f32; 3]>, prior: &Prior, ctl: &Control) -> Result<(), Stop> {
        let (dev, plan) = (self.k.dev, self.band.plan);
        let m = plan.motion[i];
        let scope = pools::gpu_scope::JobScope::open(&dev.device, WHAT);
        dev.queue.write_buffer(&self.maps, (self.fixed * 4) as u64, bytemuck::cast_slice(&values_of(prior)));
        for s in &self.need.strips {
            ctl.check()?;
            profile("fuse upload", || self.upload(s, &rgb))?;
            dev.queue.write_buffer(&self.tiles, 0, bytemuck::cast_slice(&self.tiles(s, &m)));
            // no work of the thread pool while the card is held: a thread that waits for it must not hold up others
            let _turn = turn()?;
            ctl.check()?;
            let mut work = self.work(ctl);
            profile("fuse warp (card)", || self.warp(&mut work, s, &m, plan.gain[i]).and_then(|_| if merge_core::profiling() { work.flush() } else { Ok(()) }))?;
            profile("fuse pyramid (card)", || self.blend(&mut work, s, prior).and_then(|_| work.flush()))?;
        }
        if scope.close() {
            Ok(())
        } else {
            Err(GpuError::Failed(format!("frame {i}")).into())
        }
    }

    fn finish(self: Box<Self>, out: &mut [[f32; 3]], ctl: &Control) -> Result<(), Stop> {
        let scope = pools::gpu_scope::JobScope::open(&self.k.dev.device, WHAT);
        let mut rest = out;
        for s in &self.need.strips {
            let (part, after) = rest.split_at_mut(s.keep.len() * self.band.w);
            rest = after;
            {
                let _turn = turn()?;
                profile("fuse collapse (card)", || self.collapse(&mut self.work(ctl), s))?;
            }
            profile("fuse read back", || self.read_back(s, part, ctl))?;
        }
        if !scope.close() {
            return Err(GpuError::Failed("the finished picture".into()).into());
        }
        Ok(self.work(ctl).healthy()?)
    }
}
