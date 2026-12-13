//! Quattro from capture ISO 400 on: the high-ISO chain on the stored sensor values.
//!
//! The chain follows the behaviour of the camera maker's raw converter, stage by stage, so that noise, colour and
//! detail of the developed picture match its output:
//!
//! 1. [`lattice`] and [`outliers`]: values the sensor cannot be trusted with (the highlight-pixel lattice of the
//!    dp Quattro, single outliers of the top layer and of the colour grid) are replaced from their neighbours.
//! 2. [`grid_denoise`]: colour noise reduction of the colour grid (bottom and middle layer at their resolution,
//!    the top layer averaged 2 × 2) on two scales.
//! 3. [`tint`]: the colour stage on the grid (highlights towards neutral, matrix colour blended with the camera
//!    colour by brightness, hue and saturation, chroma outliers clamped).
//! 4. [`upscale`]: back to the full resolution of the top layer, with its brightness noise smoothed.
//! 5. [`polish`]: local contrast and sharpening.
//!
//! [`pool`] forms the block means of the binned output, `grid_gpu` runs the whole of step 2 as one job on the card
//! (fast way), [`gpu`] runs the large range filter of step 2 and steps 4
//! and 5 (one job, the image stays on the card) on the graphics card with the same arithmetic.
//!
//! Units throughout: sensor values above black divided by SensorISO/100, before the white balance, unless a step
//! says otherwise.

pub mod gpu;
pub mod grid_denoise;
pub(crate) mod grid_gpu;
pub mod lattice;
pub mod outliers;
pub mod polish;
pub mod pool;
pub mod tint;
pub mod upscale;

mod curve;

pub use crate::quattro_nr::Px;

/// Noise variance of a full-resolution top-layer value `v`: `[0] + [1]·|v| + [2]·v²`.
// 0.4342 is a fitted coefficient, not log10(e)
#[allow(clippy::approx_constant)]
pub const TOP_MODEL: [f64; 3] = [20.843, 0.4342, 8e-7];

/// Noise variance of the colour grid for the outlier steps, per layer (bottom, middle, top mean) as [`TOP_MODEL`].
pub const GRID_MODEL: [[f32; 3]; 3] = [[24.362, 0.04835, -1.25e-7], [15.16425, 0.0275, -5e-8], [1.3026875, 0.0271375, 5e-8]];

/// White of the top layer for the brightness-dependent shares: compact cameras (dp Quattro) and system cameras
/// (sd Quattro, sd Quattro H).
pub const WHITE_COMPACT: f32 = 13000.0;
pub const WHITE_SYSTEM: f32 = 9000.0;

/// Print the time of every step (`GRAINEO_QUATTRO_TIMING=1`)?
pub fn timing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("GRAINEO_QUATTRO_TIMING").is_ok_and(|v| v == "1"))
}

/// Stopwatch for [`timing`]: every [`Clock::lap`] prints the time since the previous one.
pub struct Clock(sysdirs::clock::Instant);

impl Clock {
    pub fn start() -> Self {
        Self(sysdirs::clock::Instant::now())
    }

    pub fn lap(&mut self, step: &str) {
        if timing() {
            eprintln!("quattro timing: {step:<40} {:>8.1} ms   (largest memory so far {:.2} GB)", self.0.elapsed().as_secs_f64() * 1e3, peak_memory() as f64 / 1e9);
        }
        self.0 = sysdirs::clock::Instant::now();
    }
}

/// Largest resident memory of the process so far in bytes (0 where the system does not tell).
fn peak_memory() -> u64 {
    #[cfg(unix)]
    {
        // SAFETY: getrusage fills the zeroed structure it is given
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0 {
            // bytes on macOS, kilobytes elsewhere
            return usage.ru_maxrss as u64 * if cfg!(target_os = "macos") { 1 } else { 1024 };
        }
    }
    0
}

/// Value of a developer switch of the Quattro development (measurements, comparisons). Such switches change
/// results without being part of the disk cache key, so they only act in a test environment with its own data
/// directory (`GRAINEO_DATA_DIR`); elsewhere they read as not set.
pub fn developer_switch(name: &str) -> Result<String, std::env::VarError> {
    if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return Err(std::env::VarError::NotPresent);
    }
    std::env::var(name)
}

/// Replacement of the highlight-pixel lattice (`GRAINEO_QUATTRO_FULL_HP=0`: off, `cells`: calibrated own values;
/// part of the disk cache key, see [`cache_tag`]).
pub fn lattice_replacement() -> lattice::Replacement {
    match std::env::var("GRAINEO_QUATTRO_FULL_HP").as_deref() {
        Ok("0") => lattice::Replacement::Off,
        Ok("cells") => lattice::Replacement::Calibrated,
        _ => lattice::Replacement::Neighbours,
    }
}

/// Mark of the chain's switches for the disk cache key: empty with the defaults.
pub fn cache_tag() -> String {
    match lattice_replacement() {
        lattice::Replacement::Neighbours => String::new(),
        other => format!("quattro_lattice={other:?}\n"),
    }
}

/// Is the capture a long exposure for the outlier steps? Shutter time in ms (at least 200) times the doubling of
/// the dark current per 8 °C sensor temperature above 64 000: single bright points may be stars then.
pub fn long_exposure(shutter_us: f64, temperature: f64) -> bool {
    (shutter_us / 1000.0).max(200.0) * (std::f64::consts::LN_2 / 8.0 * temperature).exp() > 64_000.0
}

/// Outlier repair of the stored values (step 1): the colour grid, then dark pairs and single outliers of the top
/// layer. `view`: colour of a grid cell for the grid step (skipped without). Returns the numbers of replaced grid
/// cells, pairs and single top-layer pixels.
pub fn repair_outliers(grid: &mut [Px], top: &mut [f32], gw: usize, gh: usize, view: Option<&outliers::ColourView>, exec: gpu::Exec) -> (usize, usize, usize) {
    let (cells, pairs) = repair_grid_and_pairs(grid, top, gw, gh, view);
    let mut clock = Clock::start();
    let singles = outliers::top_singles(top, 2 * gw, 2 * gh, exec);
    clock.lap("outliers: top-layer singles");
    (cells, pairs, singles)
}

fn repair_grid_and_pairs(grid: &mut [Px], top: &mut [f32], gw: usize, gh: usize, view: Option<&outliers::ColourView>) -> (usize, usize) {
    let mut clock = Clock::start();
    let cells = view.map_or(0, |v| outliers::grid(grid, gw, gh, v));
    clock.lap("outliers: grid");
    let pairs = outliers::top_pairs(top, 2 * gw, 2 * gh);
    clock.lap("outliers: top-layer pairs");
    (cells, pairs)
}

/// [`repair_outliers`] with the single outliers on the card and the top layer kept there for the chain
/// ([`Inputs::assemble_kept`]): from them on the top layer is not read back, only the 2 × 2 cell means
/// ([`TopOnCard::cell_means`]). `top` then holds the layer before the single outliers (the processor's fallback).
/// `lattice`: the highlight-pixel lattice the chain will fill ([`lattice_replacement`] decides). The last value is
/// `None` where the card is not used; then `top` is repaired as by [`repair_outliers`].
pub fn repair_outliers_kept(grid: &mut [Px], top: &mut [f32], gw: usize, gh: usize, view: Option<&outliers::ColourView>, lattice: Option<&lattice::Lattice>, exec: gpu::Exec) -> ((usize, usize, usize), Option<TopOnCard>) {
    let (cells, pairs) = repair_grid_and_pairs(grid, top, gw, gh, view);
    let mut clock = Clock::start();
    let fill = lattice.filter(|_| lattice_replacement() == lattice::Replacement::Neighbours).and_then(|l| l.card_cells(gw, gh));
    let kept = outliers::top_singles_kept(top, 2 * gw, 2 * gh, fill, exec);
    clock.lap("outliers: top-layer singles (kept on the card)");
    match kept {
        Some(k) => ((cells, pairs, k.changed), Some(TopOnCard { kept: k, lattice: fill.is_some() })),
        None => {
            let singles = outliers::top_singles(top, 2 * gw, 2 * gh, exec);
            clock.lap("outliers: top-layer singles");
            ((cells, pairs, singles), None)
        }
    }
}

/// The top layer of the chain kept on the card from its single outliers on ([`repair_outliers_kept`]).
pub struct TopOnCard {
    kept: gpu::KeptTop,
    /// the lattice was filled on the card
    lattice: bool,
}

impl TopOnCard {
    /// The 2 × 2 means of the grid cells after the single outliers (`gw × gh`).
    pub fn cell_means(&self) -> &[f32] {
        &self.kept.singles_means
    }
}

/// 2 × 2 means of the grid cells of the top layer `top` (`2gw × 2gh`).
fn cell_means(top: &[f32], gw: usize, gh: usize) -> Vec<f32> {
    let tw = 2 * gw;
    (0..gw * gh)
        .map(|i| {
            let t = 2 * (i / gw) * tw + 2 * (i % gw);
            0.25 * (top[t] + top[t + 1] + top[t + tw] + top[t + tw + 1])
        })
        .collect()
}

/// The top layer for the card's reconstruction: computed and sent ([`Vec`]) or already there ([`wgpu::Buffer`]).
trait SharpTop {
    fn on_card(self, exec: gpu::Exec) -> Option<wgpu::Buffer>;
}

impl SharpTop for Vec<f32> {
    fn on_card(self, exec: gpu::Exec) -> Option<wgpu::Buffer> {
        gpu::keep(exec, "quattro top layer clamped", bytemuck::cast_slice(&self))
    }
}

impl SharpTop for wgpu::Buffer {
    fn on_card(self, _: gpu::Exec) -> Option<wgpu::Buffer> {
        Some(self)
    }
}

impl OnCard {
    /// Bytes held on the card for a `gw × gh` grid: two grids, the clamped top layer and the top layer itself (kept
    /// there until the processor reads it, [`TopSource`]).
    fn bytes(gw: usize, gh: usize) -> u64 {
        (gw * gh * (2 * 12 + 2 * 4 * 4)) as u64
    }
}

/// Inputs of the chain for one photo, kept with the prepared file: everything up to the first stage at the camera's
/// colour step. The slider steps and the colour mode act in [`Inputs::develop`].
pub struct Inputs {
    /// colour grid before the first stage (outliers repaired), `gw × gh`
    pub plain: Vec<Px>,
    /// the grid after the first stage at the camera's colour step; with [`OnCard`] read back only when the processor
    /// needs it (see [`Inputs::denoised`])
    denoised: std::sync::OnceLock<Vec<Px>>,
    pub gw: usize,
    pub gh: usize,
    /// top layer at full resolution (outliers repaired, lattice filled), `2gw × 2gh`; with the top layer kept on the
    /// card read back only when the processor needs it (see [`Inputs::top`])
    top: std::sync::OnceLock<Vec<f32>>,
    /// where [`Inputs::top`] comes from while it is not read: the card's layer, and the layer before the single
    /// outliers should reading fail
    top_source: std::sync::Mutex<Option<TopSource>>,
    /// settings of the first stage (the colour slider changes the step)
    pub stage: grid_denoise::GridDenoise,
    /// normalised layer value → units of the chain
    pub unit: [f32; 3],
    pub capture_iso: f64,
    /// where the graphics-card parts compute (first stage here, the reconstruction in [`Inputs::develop`])
    pub exec: gpu::Exec,
    /// intermediate results of the last development kept for the next slider move (see [`Kept`])
    kept: std::sync::Mutex<Kept>,
    /// the inputs of the reconstruction kept on the graphics card (fast way)
    card: Option<OnCard>,
}

/// Inputs of [`Inputs::develop`] kept on the shared graphics-card device from the first stage on: the denoised grid
/// as the first stage left it there (never read back on this way), the grid before it and the top layer with its
/// spikes clamped, each sent once. The colour stage, the reconstruction and the finish then run from them as one job
/// ([`upscale::upscale_kept`]) on every slider move at full size with the camera's colour step.
struct OnCard {
    denoised: wgpu::Buffer,
    plain: wgpu::Buffer,
    sharp: wgpu::Buffer,
    /// counted in [`gpu::Resident`] while the photo's inputs live
    _held: gpu::Resident,
}

/// The source of [`Inputs::top`] on the card ([`TopOnCard`]).
struct TopSource {
    card: wgpu::Buffer,
    /// the layer before the single outliers (pairs repaired)
    before: Vec<f32>,
    lattice: Option<lattice::Lattice>,
}

/// Intermediate results of [`Inputs::develop`] at full size that depend on fewer settings than the whole result
/// (the luma and detail sliders act only after them): the grid after the first stage at the last other colour step,
/// and the colour stage of the last colour step and look. At most two grids of `gw × gh` cells; a slider move that
/// changes only luma or detail thus starts at the reconstruction, the way back to the colour step at the colour
/// stage. The same values as computing them again (same functions, same inputs).
#[derive(Default)]
struct Kept {
    denoised: Option<(usize, std::sync::Arc<Vec<Px>>)>,
    colour: Option<(ColourKey, std::sync::Arc<Vec<Px>>)>,
}

/// What the colour stage of [`Inputs::develop`] depends on (at full size): colour step and look, compared bit by bit.
#[derive(Clone, PartialEq)]
struct ColourKey {
    chroma: i8,
    matrix: [u64; 9],
    gains: [u32; 3],
    sensor: u32,
    compact: bool,
    fine: Option<crate::quattro_color::Axes>,
}

impl ColourKey {
    fn new(chroma: i8, look: &Look) -> Self {
        Self { chroma, matrix: look.matrix.map(f64::to_bits), gains: look.gains.map(f32::to_bits), sensor: look.sensor.to_bits(), compact: look.compact, fine: look.fine.cloned() }
    }
}

/// Colour step of the camera's setting (slider middle).
pub const CAMERA_STEP: usize = 2;
/// Detail step of the camera's setting (the middle of seven steps, 0 = softest … 6 = strongest).
const CAMERA_DETAIL: usize = 3;

/// Detail step 0 … 6 of the chain for the slider position `detail` (−3 … 3 around the camera's setting).
fn detail_step(detail: i8) -> usize {
    (CAMERA_DETAIL as i8 + detail.clamp(-3, 3)) as usize
}

impl Inputs {
    /// From the repaired stored values: `grid` (`gw × gh`) and `top` (`2gw × 2gh`). The highlight-pixel lattice is
    /// replaced here (`lattice`: its positions, `None` for cameras without). `gains`: daylight white balance on the
    /// grid values, `score`: dark-current score of the exposure ([`grid_denoise::night`]).
    #[allow(clippy::too_many_arguments)]
    pub fn assemble(grid: &[Px], top: &[f32], gw: usize, gh: usize, lattice: Option<&lattice::Lattice>, gains: [f64; 3], capture_iso: f64, score: f32, unit: [f32; 3], exec: gpu::Exec) -> Self {
        let mut top = top.to_vec();
        let fill = lattice.filter(|_| lattice_replacement() == lattice::Replacement::Neighbours);
        if let Some(l) = fill {
            lattice::fill_top(&mut top, gw, gh, l);
        }
        let means = lattice.map(|_| cell_means(&top, gw, gh));
        let sharp = || upscale::top_for_card(&top, 2 * gw, 2 * gh);
        let mut inputs = Self::assemble_with(grid, means.as_deref(), gw, gh, lattice, gains, capture_iso, score, unit, exec, sharp);
        let _ = inputs.top.set(top);
        inputs.top_source = Default::default();
        inputs
    }

    /// [`Inputs::assemble`] from the top layer kept on the card ([`repair_outliers_kept`]): its lattice is filled
    /// there already, and it is read back only when the processor needs it. `before`: the layer before the single
    /// outliers (kept for the processor should reading fail).
    #[allow(clippy::too_many_arguments)]
    pub fn assemble_kept(grid: &[Px], top: TopOnCard, before: Vec<f32>, gw: usize, gh: usize, lattice: Option<&lattice::Lattice>, gains: [f64; 3], capture_iso: f64, score: f32, unit: [f32; 3], exec: gpu::Exec) -> Self {
        let TopOnCard { kept, lattice: filled } = top;
        let fill = lattice.filter(|_| lattice_replacement() == lattice::Replacement::Neighbours).copied();
        let means = kept.filled_means.as_deref().filter(|_| filled).unwrap_or(&kept.singles_means);
        let sharp = kept.sharp;
        let mut inputs = Self::assemble_with(grid, Some(means).filter(|_| lattice.is_some()), gw, gh, lattice, gains, capture_iso, score, unit, exec, move || sharp);
        inputs.top_source = std::sync::Mutex::new(Some(TopSource { card: kept.top, before, lattice: fill }));
        inputs
    }

    /// The common part of both: `means` = 2 × 2 means of the top layer (lattice filled) where a lattice is given,
    /// `sharp` = the top layer as the card's reconstruction reads it ([`upscale::top_for_card`]).
    #[allow(clippy::too_many_arguments)]
    fn assemble_with<S: SharpTop>(grid: &[Px], means: Option<&[f32]>, gw: usize, gh: usize, lattice: Option<&lattice::Lattice>, gains: [f64; 3], capture_iso: f64, score: f32, unit: [f32; 3], exec: gpu::Exec, sharp: impl FnOnce() -> S) -> Self {
        let mut clock = Clock::start();
        let mut plain = grid.to_vec();
        if let (Some(l), Some(means)) = (lattice, means) {
            // the grid's top value of a lattice cell follows its four top-layer pixels
            for (i, p) in plain.iter_mut().enumerate() {
                if l.contains(i % gw, i / gw) {
                    p[2] = means[i];
                }
            }
            if lattice_replacement() == lattice::Replacement::Neighbours {
                lattice::fill_grid(&mut plain, gw, gh, l);
            }
        }
        let stage = grid_denoise::GridDenoise { gains, step: CAMERA_STEP, variance: 1.0, night: grid_denoise::night(capture_iso, score), exec };
        clock.lap("inputs: lattice");
        let denoised = std::sync::OnceLock::new();
        let card = Self::keep_on_card(&plain, sharp, gw, gh, &stage);
        clock.lap("inputs: first stage and inputs kept on the card");
        if card.is_none() {
            let _ = denoised.set(grid_denoise::denoise(&plain, gw, gh, &stage));
        }
        Self { plain, denoised, gw, gh, top: Default::default(), top_source: Default::default(), stage, unit, capture_iso, exec, kept: Default::default(), card }
    }

    /// The first stage on the card with its result kept there, and the other inputs of the reconstruction sent once
    /// ([`OnCard`]); `None` (the processor way) without a card, for a small grid, when the card's budget for resident
    /// images is taken ([`gpu::Resident`]) or when anything fails.
    fn keep_on_card<S: SharpTop>(plain: &[Px], sharp: impl FnOnce() -> S, gw: usize, gh: usize, stage: &grid_denoise::GridDenoise) -> Option<OnCard> {
        if !stage.exec.uses_card() || gw < 8 || gh < 8 {
            return None;
        }
        let held = gpu::Resident::claim(stage.exec, OnCard::bytes(gw, gh), (16 * gw * gh) as u64, 4 * gw * gh)?;
        let denoised = grid_gpu::denoise_kept(plain, gw, gh, stage)?;
        let sharp = sharp().on_card(stage.exec)?;
        let plain = gpu::keep(stage.exec, "quattro grid before the first stage", bytemuck::cast_slice(plain))?;
        Some(OnCard { denoised, plain, sharp, _held: held })
    }

    /// The top layer at full resolution (outliers repaired, lattice filled), read back from the card once when it is
    /// kept there; should that fail, computed on the processor from the layer before the single outliers.
    pub fn top(&self) -> &[f32] {
        self.top.get_or_init(|| {
            let source = self.top_source.lock().unwrap_or_else(|e| e.into_inner()).take();
            let Some(TopSource { card, mut before, lattice }) = source else { return Vec::new() };
            let n = before.len();
            gpu::read_floats(self.exec, &card, n).filter(|t| t.len() == n).unwrap_or_else(|| {
                outliers::top_singles(&mut before, 2 * self.gw, 2 * self.gh, gpu::Exec::Processor);
                if let Some(l) = &lattice {
                    lattice::fill_top(&mut before, self.gw, self.gh, l);
                }
                before
            })
        })
    }

    /// The grid after the first stage at the camera's colour step (read back from the card once if it is kept there;
    /// computed on the processor should that fail).
    pub fn denoised(&self) -> &[Px] {
        self.denoised.get_or_init(|| {
            self.card
                .as_ref()
                .and_then(|c| grid_gpu::read(&c.denoised, self.gw * self.gh))
                .unwrap_or_else(|| grid_denoise::denoise(&self.plain, self.gw, self.gh, &grid_denoise::GridDenoise { exec: gpu::Exec::Processor, ..self.stage }))
        })
    }

    /// Memory held, including the room for the kept intermediate results (two grids).
    pub fn bytes(&self) -> usize {
        (2 * self.plain.len()) * 12 + 4 * self.plain.len() * 4 + 2 * self.plain.len() * 12
    }

    /// The developed picture for the look `look` and the slider steps `luma` and `chroma` (−1 = off, 2 = camera
    /// setting, up to 4) and the detail step `detail` (−3 = soft … 3 = strong, 0 = camera setting), as means over
    /// `block × block` pixels when `block > 1`, every value multiplied by `scale`.
    pub fn develop(&self, look: &Look, luma: i8, chroma: i8, detail: i8, block: usize, scale: f32) -> Developed {
        let detail = detail_step(detail);
        if let Some(d) = self.develop_on_card(look, luma, chroma, detail, block, scale) {
            return d;
        }
        // the photo was left while the card computed (`pools::abandon`): no processor way, the caller drops this
        if pools::abandon::abandoned() {
            return Developed { rgb: Vec::new(), width: 0, height: 0, resident: None };
        }
        let mut clock = Clock::start();
        let pooled = (block > 1).then(|| pool::pool(&self.plain, self.top(), self.gw, self.gh, block));
        let (gw, gh, plain, top): (usize, usize, &[Px], &[f32]) = match &pooled {
            Some(p) => (p.gw, p.gh, &p.grid, &p.top),
            None => (self.gw, self.gh, &self.plain, self.top()),
        };
        clock.lap("develop: block means");
        let again: std::sync::Arc<Vec<Px>>;
        let denoised: &[Px] = if chroma < 0 {
            plain
        } else if chroma as usize == self.stage.step && pooled.is_none() {
            self.denoised()
        } else {
            let stage = grid_denoise::GridDenoise { step: chroma as usize, variance: if pooled.is_some() { 0.25 } else { 1.0 }, ..self.stage };
            let kept = pooled.is_none().then(|| self.kept.lock().unwrap().denoised.clone()).flatten().filter(|(step, _)| *step == stage.step);
            again = match kept {
                Some((_, grid)) => grid,
                None => {
                    let grid = std::sync::Arc::new(grid_denoise::denoise(plain, gw, gh, &stage));
                    if pooled.is_none() {
                        self.kept.lock().unwrap().denoised = Some((stage.step, grid.clone()));
                    }
                    grid
                }
            };
            &again
        };
        let iso_factor = (self.capture_iso / 100.0) as f32;
        let tint_setup = tint::Tint { matrix: look.matrix, gains: look.gains, sensor: look.sensor, iso_factor, highlights: 0.0, compact: look.compact, pooled: pooled.is_some() };
        let key = pooled.is_none().then(|| ColourKey::new(chroma, look));
        let kept_colour = key.as_ref().and_then(|k| self.kept.lock().unwrap().colour.clone().filter(|(c, _)| c == k)).map(|(_, c)| c);
        let colour: std::sync::Arc<Vec<Px>> = match kept_colour {
            Some(c) => c,
            None => {
                let mut colour = tint::tint(denoised, gw, gh, &tint_setup);
                if let Some(fine) = look.fine {
                    use rayon::prelude::*;
                    colour.par_iter_mut().for_each(|p| fine.apply(p));
                }
                let colour = std::sync::Arc::new(colour);
                if let Some(k) = key {
                    self.kept.lock().unwrap().colour = Some((k, colour.clone()));
                }
                colour
            }
        };
        clock.lap("develop: colour stage");
        if let Ok(dir) = developer_switch("GRAINEO_QUATTRO_HI_DUMP") {
            dump(&format!("{dir}/stage1.bin"), gw, gh, plain.iter().chain(denoised).flatten().chain(top));
            dump(&format!("{dir}/raw-color.bin"), gw, gh, colour.iter().flatten());
        }
        let (settings, finish) = self.reconstruction(look, luma, detail, pooled.is_some());
        let up = upscale::upscale(denoised, plain, &colour, gw, gh, top, &settings, &finish, scale);
        clock.lap("develop: upscale, local contrast, sharpening");
        let (width, height) = (2 * gw, 2 * gh);
        let rgb = up.rgb;
        if let Ok(dir) = developer_switch("GRAINEO_QUATTRO_HI_DUMP") {
            if let Some(detail) = &up.detail {
                dump(&format!("{dir}/detail.bin"), width, height, detail.iter());
            }
            dump(&format!("{dir}/sharpen.bin"), width, height, rgb.iter());
        }
        // binned: only the part with image content (the pooled grid may carry repeated columns and rows)
        if let Some((kw, kh)) = pooled.as_ref().map(|p| p.keep).filter(|k| *k != (width, height)) {
            let mut cut = Vec::with_capacity(kw * kh * 3);
            for row in rgb.chunks_exact(width * 3).take(kh) {
                cut.extend_from_slice(&row[..kw * 3]);
            }
            return Developed { rgb: cut, width: kw, height: kh, resident: None };
        }
        Developed { rgb, width, height, resident: up.resident }
    }
}

impl Inputs {
    /// Settings of the reconstruction and of the finish for the look and the slider steps.
    fn reconstruction(&self, look: &Look, luma: i8, detail: usize, pooled: bool) -> (upscale::Upscale, polish::Polish) {
        let iso_factor = (self.capture_iso / 100.0) as f32;
        let settings = upscale::Upscale { iso_factor, luma_step: luma.max(0) as usize, detail_step: detail, white: if look.compact { WHITE_COMPACT } else { WHITE_SYSTEM }, pooled, exec: self.exec };
        // below ISO factor 8 the local contrast works on L* over several scales
        let contrast = if iso_factor >= 8.0 { polish::Contrast::Boxes } else { polish::Contrast::Lightness { portrait: look.portrait } };
        (settings, polish::Polish { contrast, step: detail, iso_factor, pooled })
    }

    /// [`Inputs::develop`] from the inputs kept on the card, colour stage included, as one job: full size, the
    /// camera's colour step or the colour slider off. `None`: the usual way (processor parts, other steps, binned).
    fn develop_on_card(&self, look: &Look, luma: i8, chroma: i8, detail: usize, block: usize, scale: f32) -> Option<Developed> {
        let card = self.card.as_ref()?;
        if block > 1 || (chroma >= 0 && chroma as usize != self.stage.step) || developer_switch("GRAINEO_QUATTRO_HI_DUMP").is_ok() {
            return None;
        }
        let iso_factor = (self.capture_iso / 100.0) as f32;
        let setup = tint::Tint { matrix: look.matrix, gains: look.gains, sensor: look.sensor, iso_factor, highlights: 0.0, compact: look.compact, pooled: false };
        let numbers = tint::card_numbers(&setup, look.fine);
        let (settings, finish) = self.reconstruction(look, luma, detail, false);
        // colour slider off: the grid before the first stage stands in for the denoised one
        let denoised = if chroma < 0 { &card.plain } else { &card.denoised };
        let up = upscale::upscale_kept(denoised, &card.plain, &card.sharp, &numbers, self.gw, self.gh, &settings, &finish, scale)?;
        Some(Developed { rgb: up.rgb, width: 2 * self.gw, height: 2 * self.gh, resident: up.resident })
    }
}

/// The colour rendering of [`Inputs::develop`].
pub struct Look<'a> {
    /// white-balanced camera values → output colour (white balance and colour mode)
    pub matrix: [f64; 9],
    /// white balance on the grid values, middle layer = 1
    pub gains: [f32; 3],
    /// SensorISO / 100
    pub sensor: f32,
    /// compact camera (dp Quattro) rather than a system camera
    pub compact: bool,
    /// fine correction of the colour mode by hue (system cameras)
    pub fine: Option<&'a crate::quattro_color::Axes>,
    /// the colour mode is the portrait mode
    pub portrait: bool,
}

/// Result of [`Inputs::develop`]: interleaved RGB in the 16-bit value range of the colour stage.
pub struct Developed {
    /// multiplied by the scale given to [`Inputs::develop`]
    pub rgb: Vec<f32>,
    pub width: usize,
    pub height: usize,
    /// the buffer on the shared device that holds exactly `rgb`, when the whole end of the chain ran on the card
    pub resident: Option<wgpu::Buffer>,
}

/// Development aid ([`developer_switch`] `GRAINEO_QUATTRO_HI_DUMP=<directory>`): intermediate images as width,
/// height (u32) and f32 values.
fn dump<'a>(path: &str, w: usize, h: usize, values: impl Iterator<Item = &'a f32>) {
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(&(w as u32).to_le_bytes());
    bytes.extend_from_slice(&(h as u32).to_le_bytes());
    for v in values {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    if let Err(e) = sysdirs::vfs::write(path, bytes) {
        eprintln!("Quattro high-ISO chain: {path}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reproducible noise in −1 … 1.
    pub(super) fn noise(i: usize) -> f32 {
        let mut s = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
        s ^= s >> 29;
        s = s.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        s ^= s >> 32;
        (s & 0xFFFF) as f32 / 32768.0 - 1.0
    }

    /// A small scene: a brightness ramp with a coloured square, an edge and noise on all layers.
    fn scene(gw: usize, gh: usize) -> (Vec<Px>, Vec<f32>) {
        let level = |x: usize, y: usize| 150.0 + 6.0 * x as f32 + if y > gh / 2 { 900.0 } else { 0.0 };
        let top: Vec<f32> = (0..4 * gw * gh).map(|i| level(i % (2 * gw) / 2, i / (2 * gw) / 2) + 25.0 * noise(7 * i + 1)).collect();
        let grid = (0..gw * gh)
            .map(|i| {
                let (x, y) = (i % gw, i / gw);
                let tint = if (20..40).contains(&x) && (10..30).contains(&y) { 1.4 } else { 1.0 };
                let t = 2 * y * 2 * gw + 2 * x;
                [level(x, y) * 1.2 * tint + 14.0 * noise(3 * i), level(x, y) * 1.1 + 11.0 * noise(3 * i + 1), 0.25 * (top[t] + top[t + 1] + top[t + 2 * gw] + top[t + 2 * gw + 1])]
            })
            .collect();
        (grid, top)
    }

    fn look() -> Look<'static> {
        Look { matrix: [1.9, -0.6, -0.3, -0.4, 1.7, -0.3, -0.1, -0.5, 1.6], gains: [1.1, 1.0, 1.3], sensor: 1.0, compact: true, fine: None, portrait: false }
    }

    #[test]
    fn chain_develops_every_step_and_block_size() {
        let (gw, gh) = (64, 48);
        let (grid, top) = scene(gw, gh);
        let inputs = Inputs::assemble(&grid, &top, gw, gh, None, [1.2, 1.0, 1.1], 1600.0, 0.0, [1.0; 3], gpu::Exec::Processor);
        let reference = inputs.develop(&look(), 2, 2, 0, 1, 1.0);
        assert_eq!((reference.width, reference.height, reference.rgb.len()), (128, 96, 128 * 96 * 3));
        assert!(reference.rgb.iter().all(|v| v.is_finite() && (0.0..=65535.0).contains(v)));
        // the mean brightness stays with the steps, the fine structure changes
        let mean = |d: &Developed| d.rgb.iter().sum::<f32>() / d.rgb.len() as f32;
        for (luma, chroma) in [(-1, -1), (0, 2), (4, 2), (2, 0), (2, 4)] {
            let d = inputs.develop(&look(), luma, chroma, 0, 1, 1.0);
            assert!((mean(&d) / mean(&reference) - 1.0).abs() < 0.03, "steps {luma}/{chroma}: {} against {}", mean(&d), mean(&reference));
            assert!(d.rgb != reference.rgb, "steps {luma}/{chroma} change nothing");
        }
        let pooled = inputs.develop(&look(), 2, 2, 0, 2, 1.0);
        assert_eq!((pooled.width, pooled.height), (64, 48));
        assert!((mean(&pooled) / mean(&reference) - 1.0).abs() < 0.05);
    }

    #[test]
    fn more_luminance_smoothing_leaves_less_fine_noise() {
        let (gw, gh) = (64, 48);
        let (grid, top) = scene(gw, gh);
        let inputs = Inputs::assemble(&grid, &top, gw, gh, None, [1.2, 1.0, 1.1], 1600.0, 0.0, [1.0; 3], gpu::Exec::Processor);
        let roughness = |d: &Developed| {
            let g = |x: usize, y: usize| d.rgb[(y * d.width + x) * 3 + 1];
            (10..38usize).flat_map(|y| (10..118usize).map(move |x| (x, y))).map(|(x, y)| (g(x, y) - 0.25 * (g(x - 1, y) + g(x + 1, y) + g(x, y - 1) + g(x, y + 1))).abs()).sum::<f32>()
        };
        let (off, most) = (inputs.develop(&look(), -1, 2, 0, 1, 1.0), inputs.develop(&look(), 4, 2, 0, 1, 1.0));
        assert!(roughness(&most) < 0.8 * roughness(&off), "{} against {}", roughness(&most), roughness(&off));
    }

    /// Graphics card against processor on the range filter of the first stage: equal up to rounding. Skipped without a card.
    #[test]
    fn graphics_card_matches_processor() {
        if !gpu::available_for_test() {
            eprintln!("no graphics card: comparison skipped");
            return;
        }
        let (w, h) = (150, 97);
        let (grid, _) = scene(w, h);
        let close = |a: &[Px], b: &[Px], tolerance: f32, what: &str| {
            let worst = a.iter().zip(b).flat_map(|(p, q)| (0..3).map(move |c| (p[c] - q[c]).abs())).fold(0f32, f32::max);
            assert!(worst <= tolerance, "{what}: largest difference {worst}");
        };
        // range filter with factors of a plausible size, both window sizes
        let factors: Vec<Px> = grid.iter().map(|p| [25.0 / (100.0 + 0.2 * p[0]), 25.0 / (60.0 + 0.1 * p[1]), 25.0 / (5.0 + 0.1 * p[2])]).collect();
        for (radius, floor) in [(5, 0.3), (15, 0.75)] {
            let curve = grid_denoise::weight_curve(floor);
            let on_card = gpu::range_filter(gpu::Exec::GraphicsCard, &grid, &factors, w, h, radius, &curve).expect("range filter on the card");
            close(&on_card, &grid_denoise::range_filter(&grid, &factors, w, h, radius, &curve), 0.02, "range filter");
        }
    }

    /// The top layer kept on the card ([`repair_outliers_kept`], [`Inputs::assemble_kept`]) against the processor
    /// way: single outliers, cell means bit-identical, lattice fill and the layer read back within rounding; the inputs develop to
    /// the same picture as from the processor's top layer.
    #[test]
    fn top_layer_kept_on_the_card_matches() {
        if !gpu::available_for_test() {
            eprintln!("no graphics card: comparison skipped");
            return;
        }
        let (gw, gh) = (64, 48);
        let (grid, mut top) = scene(gw, gh);
        // spikes, dark clusters and highlight pixels for the outlier and lattice steps
        for i in (0..top.len()).step_by(97) {
            top[i] += if i % 2 == 0 { 600.0 } else { -140.0 };
        }
        let lattice = lattice::Lattice::from_camera(&[3.0, 2.0, 6.0, 5.0], &[0.0, 0.0, 128.0, 96.0]).expect("lattice");
        let mut cpu_grid = grid.clone();
        let mut cpu_top = top.clone();
        repair_outliers(&mut cpu_grid, &mut cpu_top, gw, gh, None, gpu::Exec::Processor);
        let mut card_grid = grid.clone();
        let mut card_top = top.clone();
        let (_, kept) = repair_outliers_kept(&mut card_grid, &mut card_top, gw, gh, None, Some(&lattice), gpu::Exec::GraphicsCard);
        let kept = kept.expect("top layer kept on the card");
        assert_eq!(kept.cell_means(), cell_means(&cpu_top, gw, gh).as_slice(), "cell means after the single outliers");
        let reference = Inputs::assemble(&cpu_grid, &cpu_top, gw, gh, Some(&lattice), [1.2, 1.0, 1.1], 1600.0, 0.0, [1.0; 3], gpu::Exec::GraphicsCard);
        let on_card = Inputs::assemble_kept(&card_grid, kept, card_top, gw, gh, Some(&lattice), [1.2, 1.0, 1.1], 1600.0, 0.0, [1.0; 3], gpu::Exec::GraphicsCard);
        let diff: Vec<(usize, Px, Px)> = on_card.plain.iter().zip(&reference.plain).enumerate().filter(|(_, (a, b))| (0..3).any(|c| (a[c] - b[c]).abs() > 1e-6 * b[c].abs())).map(|(i, (a, b))| (i, *a, *b)).collect();
        // the lattice fill may round its mean in another order on the card (1 ulp)
        assert!(diff.is_empty(), "grid before the first stage: {diff:?}");
        let a = on_card.develop(&look(), 2, 2, 0, 1, 1.0);
        let b = reference.develop(&look(), 2, 2, 0, 1, 1.0);
        let worst = a.rgb.iter().zip(&b.rgb).map(|(p, q)| (p - q).abs() / q.abs().max(1.0)).fold(0f32, f32::max);
        assert!(worst < 1e-3, "developed: largest relative difference {worst}");
        let worst = on_card.top().iter().zip(reference.top()).map(|(a, b)| (a - b).abs() / b.abs().max(1.0)).fold(0f32, f32::max);
        assert!(worst < 1e-6, "top layer read back: largest relative difference {worst}");
    }
}
