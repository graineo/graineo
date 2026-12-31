//! The sums of [`crate::compare`] on the graphics card (`compare.wgsl`). Pictures go up once and stay while the stack
//! needs them ([`Copies`]). All questions of a round go to the card in one submission: the wait for its answer is what a
//! round costs, not the work. A tile is added up in single precision, the tiles in double precision by the processor.

use crate::compare::{Ask, Model};
use crate::geometry::FREE;
use merge_core::align::{Motion, Sums};
use merge_core::img::Img;
use pools::{GpuDevice, GpuError};
use std::sync::{Mutex, MutexGuard};

const WHAT: &str = "focus stack (alignment)";
/// Samples of an invocation across and down, and of a tile, which 4 × 4 of them add up.
const SIDE: usize = 8;
const TILE: usize = 4 * SIDE;
/// The matrix of the shader: 15 columns (the parameters, the residual after those every model has) in groups of four;
/// where the block of two groups lies among those it adds up.
const BLOCKS: [[usize; 4]; 4] = [[0, 1, 2, 6], [1, 3, 4, 7], [2, 4, 5, 8], [6, 7, 8, 9]];
const RESIDUAL: usize = FREE + 4;
/// Groups of four values per tile: ten blocks, then the squared residuals, the number of samples, the mark of the round.
const SUMS: usize = 10 * 4 + 1;
const VALUES: usize = 4 * SUMS;
const MARK: usize = VALUES - 2;
/// Tiles of one ask: most workgroups of a dispatch.
const MOST_TILES: usize = 65_535;
/// Residual beyond which a sample counts less (`merge_core::align::gather`).
const HUBER: f32 = merge_core::align::HUBER as f32;

// ---------------------------------------------------------------- pictures on the card

struct Copy {
    level: usize,
    generation: u64,
    buffer: wgpu::Buffer,
    /// what the picture was multiplied by since
    gain: f32,
    _booking: pools::gpu_ledger::Booking,
}

/// The levels of a picture that are on the card.
#[derive(Default)]
pub(crate) struct Copies(Mutex<Vec<Copy>>);

impl Copies {
    fn all(&self) -> MutexGuard<'_, Vec<Copy>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The picture was multiplied by `k`.
    pub fn brighten(&self, k: f32) {
        self.all().iter_mut().for_each(|c| c.gain *= k);
    }

    pub fn clear(&self) {
        self.all().clear();
    }

    /// The copy of `level` (`img`) on `dev`, made when it is not there yet, and the factor its values need.
    fn of(&self, dev: &GpuDevice, level: usize, img: &Img) -> Result<(wgpu::Buffer, f32), GpuError> {
        let mut all = self.all();
        all.retain(|c| c.generation == dev.generation);
        if let Some(c) = all.iter().find(|c| c.level == level) {
            return Ok((c.buffer.clone(), c.gain));
        }
        let bytes = (img.p.len() * 4) as u64;
        if bytes > dev.max_buffer {
            return Err(GpuError::TooLarge);
        }
        let booking = dev.ledger.book(pools::gpu_ledger::Class::Work, bytes).ok_or(GpuError::TooLarge)?;
        let buffer = pools::try_buffer_init(&dev.device, Some(WHAT), bytemuck::cast_slice(&img.p), wgpu::BufferUsages::STORAGE).ok_or_else(|| GpuError::Failed("a picture".into()))?;
        all.push(Copy { level, generation: dev.generation, buffer: buffer.clone(), gain: 1.0, _booking: booking });
        Ok((buffer, 1.0))
    }
}

// ---------------------------------------------------------------- the path

struct Path {
    dev: &'static GpuDevice,
    layout: wgpu::BindGroupLayout,
    /// without and with blur
    pipes: [wgpu::ComputePipeline; 2],
}

/// Buffers for the tiles of a round and their sums; they belong to the [`crate::compare::Comparer`].
pub(crate) struct Room {
    generation: u64,
    tiles: usize,
    mark: u32,
    places: wgpu::Buffer,
    sums: wgpu::Buffer,
    answer: wgpu::Buffer,
    _booking: pools::gpu_ledger::Booking,
}

static PATH: pools::GpuPath<Path> = pools::GpuPath::new(WHAT);

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm {
    label: WHAT,
    formats: &[pools::WarmFormat::Mosaic],
    run: || {
        let _ = PATH.get(Path::new);
    },
};

/// The shader with the sizes this module works with.
pub(crate) fn shader() -> String {
    format!("const SUMS = {SUMS}u;\nconst SIDE = {SIDE}u;\n{}", include_str!("compare.wgsl"))
}

impl Path {
    fn new(dev: &'static GpuDevice) -> Result<Path, pools::NoDevice> {
        pools::gpu_device::validated(&dev.device, || {
            // SAFETY: all loops of `compare.wgsl` run over at most 8 samples or a constant number of values
            let module = unsafe { pools::trusted_shader(&dev.device, WHAT, &shader()) };
            let entries: Vec<_> = (0..5)
                .map(|binding| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: if binding == 0 { wgpu::BufferBindingType::Uniform } else { wgpu::BufferBindingType::Storage { read_only: binding < 4 } }, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                })
                .collect();
            let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(WHAT), entries: &entries });
            let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipes = [0.0, 1.0].map(|blur| {
                let compilation_options = wgpu::PipelineCompilationOptions { constants: &[("BLUR", blur)], zero_initialize_workgroup_memory: false, ..Default::default() };
                dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(WHAT), layout: Some(&pl), module: &module, entry_point: Some("sums"), compilation_options, cache: pools::pipeline_cache() })
            });
            Path { dev, layout, pipes }
        })
    }
}

impl Room {
    fn new(dev: &GpuDevice, tiles: usize) -> Result<Room, GpuError> {
        use wgpu::BufferUsages as Use;
        let (places, sums) = ((tiles * 16) as u64, (tiles * VALUES * 4) as u64);
        let booking = dev.ledger.book(pools::gpu_ledger::Class::Work, places + 2 * sums).ok_or(GpuError::TooLarge)?;
        let make = |size: u64, usage: Use| dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some(WHAT), size, usage, mapped_at_creation: false });
        Ok(Room { generation: dev.generation, tiles, mark: 0, places: make(places, Use::STORAGE | Use::COPY_DST), sums: make(sums, Use::STORAGE | Use::COPY_SRC), answer: make(sums, Use::MAP_READ | Use::COPY_DST), _booking: booking })
    }
}

/// `Ask` in the shader.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Settings {
    r: [u32; 2],
    m: [u32; 2],
    affine: [f32; 4],
    rest: [f32; 4],
    centre: [f32; 2],
    range: [f32; 2],
    gain: f32,
    huber: f32,
    step: u32,
    adds: u32,
    first: u32,
    mark: u32,
    pad: [u32; 2],
}

/// Per ask the sum of each of its parts. `kept`: the buffers of the round before; after an error there are none.
pub(crate) fn sums(asks: &[Ask], kept: &mut Option<Room>) -> Result<Vec<Vec<Sums>>, GpuError> {
    let path = PATH.get(Path::new).ok_or(GpuError::Unavailable)?;
    let dev = path.dev;
    let errors = pools::gpu_errors();
    let scope = pools::gpu_scope::JobScope::open(&dev.device, WHAT);

    // the tiles of all parts of all asks, and how many tiles every part has
    let mut places: Vec<[u32; 4]> = Vec::new();
    let mut plan = Vec::with_capacity(asks.len());
    for a in asks {
        let (parts, step) = a.parts();
        let (first, side) = (places.len(), TILE * step);
        let tiles: Vec<usize> = parts
            .iter()
            .map(|(xs, ys)| {
                let before = places.len();
                for y in ys.clone().step_by(side) {
                    places.extend(xs.clone().step_by(side).map(|x| [x, y, (x + side).min(xs.end), (y + side).min(ys.end)].map(|v| v as u32)));
                }
                places.len() - before
            })
            .collect();
        if places.len() - first > MOST_TILES {
            return Err(GpuError::TooLarge);
        }
        plan.push((first, step, tiles));
    }

    let mut room = match kept.take().filter(|r| r.generation == dev.generation && r.tiles >= places.len()) {
        Some(r) => r,
        None => Room::new(dev, places.len().next_multiple_of(4096))?,
    };
    // whole numbers a single-precision value holds
    room.mark = room.mark % (1 << 23) + 1;

    let mut groups = Vec::with_capacity(asks.len());
    for (a, (first, step, tiles)) in asks.iter().zip(&plan) {
        let [(rc, rl), (mc, ml)] = a.copies();
        let ((r, _), (m, gain)) = (rc.of(dev, rl, a.reference())?, mc.of(dev, ml, a.frame())?);
        let (b, adds) = match &a.model {
            Model::Chain(f) => (f.motion(), 1),
            Model::Tie(f) => (f.motion(), 0),
        };
        let (c, count) = (a.centre(), tiles.iter().sum::<usize>());
        let size = |i: &Img| [i.w as u32, i.h as u32];
        let settings = Settings {
            r: size(a.reference()),
            m: size(a.frame()),
            affine: [b.a[0], b.a[1], b.a[3], b.a[4]].map(|v| v as f32),
            rest: [b.a[2], b.a[5], b.k, c.s].map(|v| v as f32),
            centre: [c.cx as f32, c.cy as f32],
            range: [a.lo, a.hi],
            gain,
            huber: HUBER,
            step: *step as u32,
            adds,
            first: *first as u32,
            mark: room.mark,
            pad: [0; 2],
        };
        let settings = pools::try_buffer_init(&dev.device, Some(WHAT), bytemuck::bytes_of(&settings), wgpu::BufferUsages::UNIFORM).ok_or_else(|| GpuError::Failed("settings".into()))?;
        let entries: Vec<_> = [&settings, &r, &m, &room.places, &room.sums].into_iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
        groups.push((dev.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &path.layout, entries: &entries }), count, matches!(a.model, Model::Tie(_))));
    }

    let bytes = (places.len() * VALUES * 4) as u64;
    let answer = room.answer.slice(..bytes);
    {
        // no work of the thread pool while the card is held
        let _turn = pools::card::turn_as(pools::card::purpose().min(pools::card::Purpose::Full), WHAT).ok_or(GpuError::Unavailable)?;
        dev.queue.write_buffer(&room.places, 0, bytemuck::cast_slice(&places));
        let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(WHAT) });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(WHAT), timestamp_writes: None });
            for (group, count, blur) in &groups {
                pass.set_pipeline(&path.pipes[*blur as usize]);
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(*count as u32, 1, 1);
            }
        }
        enc.copy_buffer_to_buffer(&room.sums, 0, &room.answer, 0, bytes);
        let index = pools::gpu_queue::submit(&dev.queue, [enc.finish()], WHAT)?;
        pools::gpu_queue::map_read(&dev.device, answer, &index, pools::gpu_stage::PATIENCE, WHAT)?;
    }
    let out = {
        let seen = answer.get_mapped_range().map_err(|e| GpuError::Failed(format!("read back: {e:?}")))?;
        let values: &[f32] = bytemuck::cast_slice(&seen);
        // work the driver dropped leaves an older round behind
        let mark = room.mark as f32;
        values.chunks_exact(VALUES).all(|t| t[MARK] == mark).then(|| asks.iter().zip(&plan).map(|(a, (first, _, tiles))| added(a, &values[first * VALUES..], tiles)).collect())
    };
    room.answer.unmap();
    if !scope.close() || pools::gpu_errors() != errors {
        return Err(GpuError::Failed("a GPU error happened during the alignment".into()));
    }
    *kept = Some(room);
    out.ok_or_else(|| GpuError::Failed("the card left sums out".into()))
}

/// The sums of the parts of `a` from those of their tiles.
fn added(a: &Ask, values: &[f32], tiles: &[usize]) -> Vec<Sums> {
    // which of the shader's columns the parameters of the model are
    let mut columns: Vec<usize> = match &a.model {
        Model::Chain(f) => (0..f.moving()).chain(FREE..FREE + f.parameters() - f.moving()).collect(),
        Model::Tie(f) => (0..f.parameters()).map(|p| p + (p >= RESIDUAL) as usize).collect(),
    };
    let n = columns.len();
    columns.push(RESIDUAL);
    let place = |p: usize, q: usize| {
        let (p, q) = (p.min(q), p.max(q));
        16 * BLOCKS[p / 4][q / 4] + 4 * (q % 4) + p % 4
    };
    let mut rest = values.chunks_exact(VALUES);
    tiles
        .iter()
        .map(|&count| {
            let mut all = [0f64; VALUES];
            for t in rest.by_ref().take(count) {
                all.iter_mut().zip(t).for_each(|(s, v)| *s += *v as f64);
            }
            let mut s = Sums::new(n);
            for p in 0..n {
                for q in 0..=n {
                    s.a[p * (n + 1) + q] = all[place(columns[p], columns[q])];
                }
            }
            (s.e2, s.count) = (all[MARK - 2], all[MARK - 1]);
            s
        })
        .collect()
}
