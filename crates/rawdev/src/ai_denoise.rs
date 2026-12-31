//! Neural denoising as an optional stage of the RAW development (`RawAdjust::ai_denoise`, off by default).
//!
//! Where it sits: after the demosaic at full resolution and before the classic noise reduction, sharpening and lens
//! correction ([`crate::doc::RawDoc::full_base_for`]). The network (RawNIND UtNet2, linear variant, see
//! `raw::ai_denoise`) sees the white-balanced stage converted to linear Rec.2020 and gives it back in the stage's space.
//!
//! Computed **once per photo at full resolution** ("compute the whole image once") by one owner, [`store`], which keeps
//! it on disk and lets everybody share it; the documents hold what they show. The strength is a mix with the original
//! (cheap, no recomputation), the preview is the downscaled full-resolution result, zoom and export use the same stage,
//! so preview and export agree.
//!
//! - **The view never waits**: it asks with [`prepare`] and shows the photo without the stage until the image is there
//!   ([`status`] reports progress and the expected time; the app renders again when [`arrivals`] changes). An image
//!   already on disk is there from the start ([`recall`]).
//! - **Outputs wait**: [`ensure`] computes it if necessary and reports a failure; an output never leaves the stage out.
//! - **Stored previews** ask [`pending`] and are put off until the image is there; they never start the network.
//! The classic noise reduction after it works on the residual noise (profile scaled by `1 − strength`, at
//! least a quarter, see [`residual`]).
//!
//! Only for RAWs graineo decodes itself (Bayer, X-Trans, linear DNG), never for finished images, the system RAW engine
//! or Sigma's Foveon path. The weights are a download module (`library::module::AI_DENOISE`), never part of graineo.

pub(crate) mod store;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use sysdirs::clock::Instant;

use develop::Settings;

use crate::doc::{RawDoc, Stage};
pub use store::CANCELLED;
use store::{Around, Input, Key, Rank, Store};

/// Mix of 0 … 100 % in whole percent (the cache key of the mixed stages).
pub fn percent(s: &Settings) -> u32 {
    (s.raw.ai_denoise.clamp(0.0, 1.0) * 100.0).round() as u32
}

/// Strength the switch sets when it is turned on.
pub const DEFAULT_STRENGTH: f32 = 1.0;

/// Initial mix for a photo's ISO; missing or invalid ISO keeps the previous default.
pub fn default_strength_for_iso(iso: Option<f32>) -> f32 {
    let Some(iso) = iso.filter(|v| v.is_finite() && *v > 0.0) else { return DEFAULT_STRENGTH };
    const POINTS: [(f32, f32); 5] = [(200.0, 0.35), (400.0, 0.50), (800.0, 0.65), (1600.0, 0.80), (3200.0, 1.00)];
    if iso <= POINTS[0].0 { return POINTS[0].1; }
    for pair in POINTS.windows(2) {
        let [(low, a), (high, b)] = [pair[0], pair[1]];
        if iso <= high {
            let t = (iso / low).log2() / (high / low).log2();
            return a + (b - a) * t;
        }
    }
    POINTS[POINTS.len() - 1].1
}


/// Is the network installed (Settings → Modules)? Looked up at most every two seconds (asked on every render).
pub fn module_ready() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = *g {
        if t.elapsed().as_secs_f32() < 2.0 {
            return v;
        }
    }
    let v = crate::host::get().ai_denoise_model().is_some();
    *g = Some((Instant::now(), v));
    v
}

/// The stage's state kept with one document.
#[derive(Default)]
pub(crate) struct Caches {
    /// denoised full resolution at full strength (no residual noise profile), shared with the other documents
    full: Mutex<Option<Arc<Stage>>>,
    /// which image that is ([`key`]), once known
    key: OnceLock<Key>,
    /// a background request runs ([`prepare`])
    started: AtomicBool,
    /// last mix at full resolution (percent, stage)
    mix: Mutex<Option<(u32, Arc<Stage>)>>,
    /// last preview of a mix (percent, stage); stays when the full resolution is given back
    preview: Mutex<Option<(u32, Arc<Stage>)>>,
    /// counts [`Caches::release`]: a request made before it gives up
    epoch: AtomicU64,
}

impl Caches {
    /// Is the denoised full resolution held?
    pub(crate) fn full_here(&self) -> bool {
        self.full.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// Can the preview show the stage with this strength?
    pub(crate) fn preview_here(&self, p: u32) -> bool {
        self.preview.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(k, _)| *k == p) || self.full_here()
    }

    fn drop_full(&self) {
        *self.full.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.mix.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn give_up(&self) {
        self.epoch.fetch_add(1, Ordering::Relaxed);
        self.started.store(false, Ordering::Relaxed);
    }

    /// Switching photos: give the memory back. An image half done goes on in the background ([`store`]).
    pub(crate) fn release(&self) {
        if let Some(k) = self.key.get() {
            leave(&k.path);
        }
        self.give_up();
        self.drop_full();
        *self.preview.lock().unwrap_or_else(|e| e.into_inner()) = None;
        RELEASES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Counts [`Caches::release`] over all documents: whoever asks for [`prepare`] once per state asks again after a
/// release.
static RELEASES: AtomicU64 = AtomicU64::new(0);

/// See [`RELEASES`].
pub fn releases() -> u64 {
    RELEASES.load(Ordering::Relaxed)
}

/// Should the stage be computed for a photo with these settings? One rule for [`prepare`] and for callers that only
/// hold the plain facts (`applicable` = [`crate::RawFacts::ai_denoise_applicable`]).
pub fn wanted(s: &Settings, applicable: bool, path: &std::path::Path) -> bool {
    percent(&RawDoc::effective_of(s)) > 0 && applicable && module_ready() && error_for(path).is_none()
}

/// How photos the user left are computed (the program around the engine knows its other background work): `turn` = may
/// the next piece begin, with the memory it needs at the beginning; `open` hears how many photos are waiting.
pub struct Background {
    pub turn: fn(Option<u64>) -> bool,
    pub open: fn(usize),
}

static BACKGROUND: OnceLock<Background> = OnceLock::new();

/// Install [`Background`] (once, at program start); without it nothing holds such work back.
pub fn set_background(b: Background) {
    let _ = BACKGROUND.set(b);
}

/// The one owner of the denoised images.
fn store() -> &'static Arc<Store> {
    static S: OnceLock<Arc<Store>> = OnceLock::new();
    S.get_or_init(|| {
        Store::new(Around {
            engine: Box::new(|rank| Ok(Box::new(Engines::new(net()?, rank)))),
            gate: Box::new(|need| BACKGROUND.get().is_none_or(|b| (b.turn)(need))),
            report: Box::new(|n| {
                if let Some(b) = BACKGROUND.get() {
                    (b.open)(n);
                }
            }),
        })
    })
}

/// Can this document use the stage at all (a RAW decoded by graineo)?
pub fn applicable(doc: &RawDoc) -> bool {
    // not for merged photos yet: the network is trained on single frames with white ≈ 1 (a merge reaches far above)
    crate::facts::own_sensor_data(doc.finished, doc.apple.is_some(), doc.merged.is_some(), doc.info.sensor)
}

/// Checksum of the installed network file (read once per file): part of the key of every image.
fn model_id() -> Option<(std::path::PathBuf, u64)> {
    type Known = (std::path::PathBuf, u64, Option<sysdirs::clock::SystemTime>, u64);
    static LAST: Mutex<Option<Known>> = Mutex::new(None);
    let path = crate::host::get().ai_denoise_model()?;
    let m = sysdirs::vfs::metadata(&path).ok()?;
    let (len, time) = (m.len(), m.modified().ok());
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((p, l, t, id)) = g.as_ref() {
        if (p, *l, *t) == (&path, len, time) {
            return Some((path, *id));
        }
    }
    let id = hash(&sysdirs::vfs::read(&path).ok()?);
    *g = Some((path.clone(), len, time, id));
    Some((path, id))
}

/// FNV-1a over 8 bytes at a time: a fixed value for the same bytes in every version.
fn hash(b: &[u8]) -> u64 {
    b.chunks(8).fold(0xcbf2_9ce4_8422_2325, |h, c| {
        let mut w = [0u8; 8];
        w[..c.len()].copy_from_slice(c);
        (h ^ u64::from_le_bytes(w)).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23)
    })
}

/// The loaded network, shared by all computations (≈ 31 MB of weights).
fn net() -> Result<Arc<raw::ai_denoise::Net>, String> {
    static NET: Mutex<Option<(u64, Arc<raw::ai_denoise::Net>)>> = Mutex::new(None);
    let (path, id) = model_id().ok_or("module ai-denoise not installed")?;
    let mut g = NET.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, n)) = g.as_ref().filter(|(k, _)| *k == id) {
        return Ok(n.clone());
    }
    let n = Arc::new(raw::ai_denoise::Net::load(&path).inspect_err(|_| *BROKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(id))?);
    *g = Some((id, n.clone()));
    Ok(n)
}

/// The engines of one computation: the graphics card ([`crate::ai_denoise_gpu`]) when usable, else the processor
/// (`raw::ai_denoise::Net`, the reference). A tile the card fails on (lost device, card memory, discarded work,
/// `GRAINEO_GPU_FAIL`) is computed on the processor, and so is every later tile of this computation: no tile is lost.
/// The card's buffers live as long as the computation (booked in the card's memory book) and are freed after it.
/// Off: "Grafikkarte verwenden" off, no usable card, too little card memory, `GRAINEO_AI_DENOISE_GPU=0`,
/// `GRAINEO_EXEC=reference`.
struct Engines {
    /// whose turn on the card this is: the views the user works with come before every tile, an export's own renders
    /// before a tile of a photo that was left
    purpose: pools::card::Purpose,
    cpu: Arc<raw::ai_denoise::Net>,
    card: Option<crate::ai_denoise_gpu::AiDenoiseGpu>,
    card_failed: AtomicBool,
    /// tiles computed on the card / on the processor
    on_card: AtomicU64,
    on_cpu: AtomicU64,
}

impl Engines {
    fn new(cpu: Arc<raw::ai_denoise::Net>, rank: Rank) -> Engines {
        let card = match crate::ai_denoise_gpu::AiDenoiseGpu::new(&cpu) {
            Ok(g) => {
                if std::env::var_os("GRAINEO_LOG").is_some() {
                    eprintln!("ai denoise: computing on the graphics card ({} MB on the card)", g.bytes >> 20);
                }
                Some(g)
            }
            Err(pools::GpuError::Unavailable) => None,
            Err(e) => {
                eprintln!("ai denoise: the graphics card cannot be used, the processor computes: {e:?}");
                None
            }
        };
        let purpose = match rank {
            Rank::Left => pools::card::Purpose::Background,
            Rank::Output => pools::card::Purpose::Export,
            Rank::Screen => pools::card::Purpose::Full,
        };
        Engines { purpose, cpu, card, card_failed: AtomicBool::new(false), on_card: AtomicU64::new(0), on_cpu: AtomicU64::new(0) }
    }

    /// One tile on the card.
    fn on_card_listed(&self, g: &crate::ai_denoise_gpu::AiDenoiseGpu, x: &[f32]) -> Result<Vec<f32>, pools::GpuError> {
        pools::card::with_purpose(self.purpose, || {
            let mut failed = pools::GpuError::Unavailable;
            pools::compute_path::on_card(pools::Stage::AiDenoise, || g.run(x).map_err(|e| failed = e).ok()).ok_or(failed)
        })
    }

}

impl store::Engine for Engines {
    fn on_card(&self) -> bool {
        self.card.is_some()
    }
    fn used(&self) -> &'static str {
        match (self.on_card.load(Ordering::Relaxed) > 0, self.on_cpu.load(Ordering::Relaxed) > 0) {
            (true, true) => "card+processor",
            (true, false) => "card",
            _ => "processor",
        }
    }
}

/// Test aid `GRAINEO_AI_FAIL=<n>` (only with `GRAINEO_DATA_DIR`): the first n tiles of the program fail.
fn test_failure() -> Result<(), String> {
    static LEFT: OnceLock<AtomicU64> = OnceLock::new();
    let left = LEFT.get_or_init(|| AtomicU64::new(std::env::var_os("GRAINEO_DATA_DIR").and_then(|_| std::env::var("GRAINEO_AI_FAIL").ok()?.parse().ok()).unwrap_or(0)));
    match left.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)) {
        Ok(_) => Err("GRAINEO_AI_FAIL".into()),
        Err(_) => Ok(()),
    }
}

impl raw::ai_denoise::TileEngine for Engines {
    fn run_tile(&self, x: &[f32], h: usize, w: usize) -> Result<Vec<f32>, String> {
        test_failure()?;
        if let Some(g) = self.card.as_ref().filter(|_| !self.card_failed.load(Ordering::Relaxed) && h == raw::ai_denoise::TILE && w == raw::ai_denoise::TILE) {
            // (in the list of computing steps under the purpose of the photo)
            let mut r = self.on_card_listed(g, x);
            for _ in 0..2 {
                // others had the card all the time: that is no failure, and the processor would only add to the load
                if !matches!(r, Err(pools::GpuError::Unavailable)) || !pools::gpu_allowed() {
                    break;
                }
                r = self.on_card_listed(g, x);
            }
            match r {
                Ok(v) => {
                    self.on_card.fetch_add(1, Ordering::Relaxed);
                    return Ok(v);
                }
                Err(e) => {
                    if !self.card_failed.swap(true, Ordering::Relaxed) {
                        eprintln!("ai denoise: the graphics card failed, the processor computes the rest: {e:?}");
                    }
                }
            }
        }
        self.on_cpu.fetch_add(1, Ordering::Relaxed);
        pools::card::with_purpose(self.purpose, || {
            let _step = pools::compute_path::on_processor(pools::Stage::AiDenoise, None);
            self.cpu.run(x, h, w)
        })
    }
}

/// Engine of the last computation (`card`, `processor`, `card+processor`), for the log and the tests.
pub fn last_engine() -> Option<&'static str> {
    store().engine_used()
}

/// Images begun from their first tile, and completed, since the program started (tests, log).
pub fn runs() -> (u64, u64) {
    store().runs()
}

/// Threads of the computation: the matrix products are bound by the matrix units, more threads only add heat
/// (measured on an M1 Pro: 4 threads as fast as 10). Priority "utility": a long computation the user started, below
/// the UI and the visible rendering; for a photo the user left two threads at the lowest priority.
fn pool(background: bool) -> &'static rayon::ThreadPool {
    static P: [OnceLock<rayon::ThreadPool>; 2] = [OnceLock::new(), OnceLock::new()];
    P[usize::from(background)].get_or_init(|| {
        let priority = if background { pools::platform::Priority::Background } else { pools::platform::Priority::Utility };
        rayon::ThreadPoolBuilder::new()
            .num_threads(if background { 2 } else { 4 })
            .thread_name(move |i| format!("ai-denoise-{}{i}", if background { "bg-" } else { "" }))
            .start_handler(move |_| pools::platform::set_priority(priority))
            .build()
            .expect("thread pool")
    })
}

/// Progress of one computation (one runs at a time, others wait for their turn).
#[derive(Clone, Debug)]
pub struct Status {
    pub path: std::path::PathBuf,
    /// tiles done and in all
    pub done: usize,
    pub total: usize,
    pub started: Instant,
    /// when the tile now running began
    pub tile_started: Instant,
    /// seconds per tile: measured in this computation, before its first tile from the last one (`None`: unknown)
    pub per_tile: Option<f32>,
    /// it computes right now (else it waits for its turn)
    pub running: bool,
    /// nobody waits for it: the user left the photo
    pub left: bool,
}

impl Status {
    /// Share done, 0 … 1: the finished tiles plus the expected part of the running one (so the display keeps moving
    /// during a long tile; never ahead of the next tile).
    pub fn fraction(&self) -> f32 {
        let total = self.total.max(1) as f32;
        let running = match self.per_tile {
            Some(t) if t > 0.0 && self.running && self.done < self.total => (self.tile_started.elapsed().as_secs_f32() / t).min(0.95),
            _ => 0.0,
        };
        ((self.done as f32 + running) / total).clamp(0.0, 1.0)
    }

    /// Seconds still to go (`None` while nothing is known about the speed).
    pub fn remaining_secs(&self) -> Option<f32> {
        let t = self.per_tile?;
        Some(((1.0 - self.fraction()) * self.total.max(1) as f32 * t).max(0.0))
    }
}

/// A computation that ended: photo, seconds, whether it finished (`false`: cancelled or failed).
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub path: std::path::PathBuf,
    pub seconds: f32,
    pub complete: bool,
    /// counts up with every computation that ended
    pub seq: u64,
    /// when it ended
    pub at: Instant,
}

/// The computation that ended last.
pub fn last_finished() -> Option<Finished> {
    store().finished()
}

/// The computation of this photo somebody waits for, if there is one.
pub fn status_for(path: &std::path::Path) -> Option<Status> {
    store().status_for(path)
}

/// A running computation, that of `prefer` first (the photo on screen).
pub fn status(prefer: Option<&std::path::Path>) -> Option<Status> {
    store().status(prefer)
}

/// Photos the user left before their image was complete, still to be computed.
pub fn left() -> usize {
    store().left()
}

/// Give those up (their parts stay on disk).
pub fn cancel_left() {
    store().cancel_left();
}

/// The user left the photo at `path`: an image half done goes on in the background (a document does this itself when it
/// gives its memory back).
pub fn leave(path: &std::path::Path) {
    store().leave(path);
}

/// The stage is off for the photo at `path`: its open computation ends, a failure is forgotten.
pub fn withdraw(path: &std::path::Path) {
    store().withdraw(path);
}

/// Counter of finished computations.
pub fn generation() -> u64 {
    store().generation()
}

/// Photos whose image was completed since `since` (moved on): previews put off until then can be made now.
pub fn completed_since(since: &mut u64) -> Vec<std::path::PathBuf> {
    let now = store().generation();
    let from = std::mem::replace(since, now);
    if from == now { Vec::new() } else { store().ready_since(from) }
}

/// Images that reached their document ([`prepare`]).
static ARRIVED: AtomicU64 = AtomicU64::new(0);

/// Counts the images that reached the photo they were asked for: the view of that photo is rendered again.
pub fn arrivals() -> u64 {
    ARRIVED.load(Ordering::Relaxed)
}

/// Requests answered at once because the image was there already: a picture made without it is rendered again.
static PRESENT: AtomicU64 = AtomicU64::new(0);

/// See [`PRESENT`].
pub fn present() -> u64 {
    PRESENT.load(Ordering::Relaxed)
}

/// Why the stage failed for a photo. What exactly went wrong is in the log; people read [`Fault::text`]. The graphics
/// card is no reason: the processor takes over ([`Engines`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// the network file does not load
    Module,
    /// the photo's pixels cannot be read
    File,
    Other,
}

impl Fault {
    const ALL: [Fault; 3] = [Fault::Module, Fault::File, Fault::Other];

    /// One plain sentence (a key of the app's translations).
    pub fn text(self) -> &'static str {
        match self {
            Fault::Module => "Das Modul für KI-Entrauschen ist beschädigt.",
            Fault::File => "Die Datei ist für KI-Entrauschen nicht lesbar.",
            Fault::Other => "KI-Entrauschen ist unerwartet abgebrochen.",
        }
    }

    /// The failure an error of an output or a Sigma base names.
    pub fn of(error: &str) -> Option<Fault> {
        Self::ALL.into_iter().find(|f| f.text() == error)
    }
}

/// The network file that did not load, by its checksum.
static BROKEN: Mutex<Option<u64>> = Mutex::new(None);

/// Why the stage failed for this photo (last attempt). A damaged module is one until another file is in its place.
pub fn error_for(path: &std::path::Path) -> Option<Fault> {
    let f = store().error_for(path)?;
    let still = f != Fault::Module || model_id().is_none_or(|(_, id)| *BROKEN.lock().unwrap_or_else(|e| e.into_inner()) == Some(id));
    still.then_some(f)
}

/// Try again: forget why the stage failed for this photo.
pub fn retry(path: &std::path::Path) {
    store().forget_error(path);
}

/// Network input from the stage: white-balanced camera RGB → linear Rec.2020 (scene white stays white), and back.
fn matrices(doc: &RawDoc) -> Result<(raw::color::M3, raw::color::M3), String> {
    let ws = raw::color::rec2020_to_xyz_d65();
    let to = raw::color::mul(&raw::color::xyz_d50_to(&ws), &doc.cam_xyz_shot);
    let from = raw::color::inv(&to).ok_or("camera matrix not invertible")?;
    Ok((to, from))
}

/// A RAW graineo decodes itself as the source of its denoised image: its file and the key's text.
struct RawSource {
    key: Key,
}

/// Switches of measurements that change the image and are not part of its key: nothing is read or kept on disk then.
fn measuring() -> bool {
    ["GRAINEO_AI_GAIN", "GRAINEO_HL_LEGACY"].iter().any(|v| std::env::var_os(v).is_some())
}

/// The image of this document ([`Key`]): the file, the raw stage (size, the matrix into the network's space, the
/// computing method in `develop::diskcache::DENOISED_VERSION`) and the network.
fn key(doc: &RawDoc) -> Result<Key, String> {
    if let Some(k) = doc.ai.key.get() {
        return Ok(k.clone());
    }
    let (_, model) = model_id().ok_or(MODULE_MISSING)?;
    let (to, _) = matrices(doc)?;
    let to: Vec<u8> = to.as_flattened().iter().flat_map(|v| v.to_bits().to_le_bytes()).collect();
    let exact = if pools::exec::mode() == pools::exec::Exec::Reference { "exec=reference\n" } else { "" };
    let stage = format!("stage={:?} {}×{} {:016x}\nmodel={model:016x}\n{exact}", doc.info.sensor, doc.full_size[0], doc.full_size[1], hash(&to));
    let text = develop::diskcache::denoised_key(&doc.path, &stage).ok_or("Datei nicht lesbar")?;
    Ok(doc.ai.key.get_or_init(|| Key { path: doc.path.clone(), text: text.into() }).clone())
}

fn input_of(doc: &RawDoc) -> Result<Input, String> {
    let stage = doc.full_base()?;
    let (to, from) = matrices(doc)?;
    Ok(Input { stage, to, from })
}

impl store::Source for RawSource {
    fn input(&self, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<Option<Input>, String> {
        let Some(doc) = RawDoc::open_for(&self.key.path, &Settings::default(), keep_going)? else { return Ok(None) };
        if key(&doc)? != self.key {
            return Err(CANCELLED.into());
        }
        input_of(&doc).map(Some)
    }

    fn valid(&self) -> bool {
        // the key names path, size and time of the file first
        develop::diskcache::denoised_key(&self.key.path, "").is_some_and(|t| self.key.text.starts_with(&t))
    }

    fn recall(&self) -> Option<Arc<Stage>> {
        let k = develop::diskcache::kept_image(&self.key.path, &self.key.text).filter(|_| !measuring())?;
        Some(Arc::new(Stage::new(store::pixels(k.data), k.width, k.height, None)))
    }

    fn keep(&self, st: &Stage) -> bool {
        if measuring() {
            return false;
        }
        develop::diskcache::keep_image(&self.key.path, &self.key.text, "", st.w, st.h, st.px.as_flattened(), None)
            .map_err(|e| eprintln!("ai denoise: {} not kept: {e}", self.key.path.display()))
            .is_ok()
    }
}

/// The denoised full resolution for this document; `rank` says who asks.
fn fetch(doc: &RawDoc, rank: Rank, keep_going: &dyn Fn() -> bool) -> Result<Arc<Stage>, String> {
    let have = doc.ai.full.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(st) = have {
        return Ok(st);
    }
    let key = key(doc)?;
    let st = store().obtain(&key, Arc::new(RawSource { key: key.clone() }), rank, &|| input_of(doc), keep_going)?;
    *doc.ai.full.lock().unwrap_or_else(|e| e.into_inner()) = Some(st.clone());
    Ok(st)
}

/// Error of an output whose photo asks for the stage while the module is not installed.
pub const MODULE_MISSING: &str = "KI-Entrauschen: Modul fehlt";

/// Strength these settings ask for on this document in percent, whether or not the image is there (0: not at all).
pub fn asked(doc: &RawDoc, s: &Settings) -> u32 {
    if applicable(doc) { percent(&doc.effective_settings(s)) } else { 0 }
}

/// Before an output (export, print, copy, offline copy): the stage these settings ask for is there. Waits for it;
/// `keep_going` ends the wait with [`CANCELLED`]. An error says why the photo cannot be developed as set.
pub fn ensure(doc: &RawDoc, s: &Settings, keep_going: &dyn Fn() -> bool) -> Result<(), String> {
    if asked(doc, s) == 0 {
        return Ok(());
    }
    fetch(doc, Rank::Output, keep_going).map(|_| ()).map_err(named)
}

/// An error of an output in words people understand; anything technical goes to the log.
fn named(e: String) -> String {
    if e == CANCELLED || e == MODULE_MISSING || Fault::of(&e).is_some() {
        return e;
    }
    eprintln!("ai denoise: {e}");
    Fault::File.text().into()
}

/// Do these settings ask for the stage while its image is not with this document? Then a picture of it is not the
/// photo as set, and is neither stored nor handed out.
pub fn pending(doc: &RawDoc, s: &Settings) -> bool {
    let p = asked(doc, s);
    p > 0 && !doc.ai.preview_here(p)
}

/// Take the image for these settings from memory or disk, never from the network. `true`: the document has it (or
/// needs none). At full resolution; [`slim`] gives that back again.
pub fn recall(doc: &RawDoc, s: &Settings) -> bool {
    if asked(doc, s) == 0 || doc.ai.full_here() {
        return true;
    }
    if !module_ready() {
        return false;
    }
    let Ok(key) = key(doc) else { return false };
    let Some(st) = store().recall(&key, &RawSource { key: key.clone() }) else { return false };
    *doc.ai.full.lock().unwrap_or_else(|e| e.into_inner()) = Some(st);
    true
}

/// Keep only the preview of the image (a photo opened ahead): the full resolution is read again when it is needed.
pub fn slim(doc: &RawDoc, s: &Settings) {
    let p = asked(doc, s);
    if p > 0 && doc.ai.full_here() {
        preview(doc, p);
        doc.ai.drop_full();
        doc.forget_full_base();
    }
}

/// Full resolution of the raw stage with `p` percent of the denoised image. Only while the document holds it
/// ([`RawDoc::detail_key`] asks for the stage only then).
pub(crate) fn base(doc: &RawDoc, p: u32) -> Result<Arc<Stage>, String> {
    let den = doc.ai.full.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or(CANCELLED)?;
    if p >= 100 && residual(p) == 0.0 {
        return Ok(den);
    }
    let orig = doc.full_base()?;
    let mut g = doc.ai.mix.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, st)) = g.as_ref().filter(|(k, _)| *k == p) {
        return Ok(st.clone());
    }
    *g = None;
    // (a finished image's profile is estimated on demand, `RawDoc::stage_profile`)
    let st = Arc::new(mix(&orig, &den, p, doc.stage_profile(&orig).as_ref()));
    *g = Some((p, st.clone()));
    Ok(st)
}

/// Preview of the mix: the full-resolution result downscaled to the preview size (so preview and export agree), with
/// the preview's noise profile scaled to the residual noise. `None` while the image is not there.
pub(crate) fn preview(doc: &RawDoc, p: u32) -> Option<Arc<Stage>> {
    if let Some((_, st)) = doc.ai.preview.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(k, _)| *k == p) {
        return Some(st.clone());
    }
    let full = base(doc, p).ok()?;
    let pv = &doc.preview;
    let px = raw::development::downscale(&full.px, full.w, full.h, pv.w, pv.h);
    let k = residual(p);
    let profile = doc.stage_profile(pv).filter(|_| k >= 0.05).map(|pr| pr.scaled(k));
    let st = Arc::new(Stage::new(px, pv.w, pv.h, profile));
    *doc.ai.preview.lock().unwrap_or_else(|e| e.into_inner()) = Some((p, st.clone()));
    Some(st)
}

/// A Sigma base as the source of its denoised image (`develop::ai_denoise`): the base of `plain`, linear RGB counts with
/// sRGB primaries after Sigma's colour matrix, converted to linear Rec.2020 with white = 1. The result is kept where
/// `develop::diskcache` looks for the base with the stage at full strength.
struct SigmaSource {
    key: Key,
    plain: develop::SppKey,
    /// the base's detail image, kept with the result
    detail: Mutex<Option<Arc<develop::sharpness::SharpDetail>>>,
}

impl SigmaSource {
    fn key_text(path: &std::path::Path, plain: &develop::SppKey) -> Option<String> {
        develop::diskcache::base_key(path, &develop::SppKey { ai: 100, ..plain.clone() })
    }

    fn matrices(&self) -> Result<(raw::color::M3, raw::color::M3), String> {
        let white = develop::ai_denoise::white(&self.plain);
        let srgb_to_2020 = raw::color::mul(&raw::color::inv(&raw::color::rec2020_to_xyz_d65()).ok_or("matrix")?, &raw::color::srgb_to_xyz_d65());
        let to = srgb_to_2020.map(|r| r.map(|v| v / white));
        // inverted before scaling (the scaled matrix's determinant is below the inversion's threshold)
        let from = raw::color::inv(&srgb_to_2020).ok_or("matrix")?.map(|r| r.map(|v| v * white));
        Ok((to, from))
    }

    fn input_from(&self, base: develop::Linear) -> Result<Input, String> {
        if base.data.len() != base.width * base.height * 3 {
            return Err("base size".into());
        }
        let (to, from) = self.matrices()?;
        *self.detail.lock().unwrap_or_else(|e| e.into_inner()) = base.detail;
        Ok(Input { stage: Arc::new(Stage::new(store::pixels(base.data), base.width, base.height, None)), to, from })
    }
}

impl store::Source for SigmaSource {
    fn input(&self, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<Option<Input>, String> {
        // (the base is computed again when the disk no longer has it)
        let base = with_flag(keep_going, |cancel| develop::diskcache::working_key(&self.key.path, &self.plain, cancel));
        if !keep_going() {
            return Ok(None);
        }
        self.input_from(base?).map(Some)
    }

    fn valid(&self) -> bool {
        Self::key_text(&self.key.path, &self.plain).is_some_and(|t| *t == *self.key.text)
    }

    /// Bright point lights and areas near clipping keep the base ([`raw::ai_denoise::protect_highlights`]).
    fn finish(&self, input: &Input, out: &mut Vec<[f32; 3]>) {
        if std::env::var("GRAINEO_AI_PROTECT").as_deref() != Ok("0") {
            raw::ai_denoise::protect_highlights(&input.stage.px, out, input.stage.w, input.stage.h, &input.to);
        }
    }

    fn recall(&self) -> Option<Arc<Stage>> {
        let k = develop::diskcache::kept_image(&self.key.path, &self.key.text).filter(|_| !measuring())?;
        Some(Arc::new(Stage::new(store::pixels(k.data), k.width, k.height, None)))
    }

    fn keep(&self, st: &Stage) -> bool {
        // (a bracket whose merge fell back to another method: the key would name it as the regular base)
        if measuring() || develop::sfd::fell_back(&self.key.path) {
            return false;
        }
        let detail = self.detail.lock().unwrap_or_else(|e| e.into_inner()).clone();
        develop::diskcache::keep_image(&self.key.path, &self.key.text, "", st.w, st.h, st.px.as_flattened(), detail.as_deref())
            .map_err(|e| eprintln!("ai denoise: {} not kept: {e}", self.key.path.display()))
            .is_ok()
    }
}

/// The hook of `develop::ai_denoise`: the denoised base through the one owner of such images.
fn sigma(base: &mut develop::Linear, plain: &develop::SppKey, path: &std::path::Path, cancel: &AtomicBool) -> Result<(), String> {
    let text = SigmaSource::key_text(path, plain).ok_or("Datei nicht lesbar")?;
    let key = Key { path: path.to_path_buf(), text: text.into() };
    let source = Arc::new(SigmaSource { key: key.clone(), plain: plain.clone(), detail: Mutex::new(base.detail.clone()) });
    let rank = if develop::diskcache::is_current(path) { Rank::Screen } else { Rank::Output };
    let given = std::cell::RefCell::new(Some(std::mem::take(&mut base.data)));
    let input = || {
        let data = given.borrow_mut().take().ok_or("base")?;
        source.input_from(develop::Linear { data, detail: base.detail.clone(), ..empty(base.width, base.height) })
    };
    let st = store().obtain(&key, source.clone(), rank, &input, &|| !cancel.load(Ordering::Relaxed)).map_err(named)?;
    if (st.w, st.h) != (base.width, base.height) {
        return Err("base size".into());
    }
    base.data = st.px.as_flattened().to_vec();
    Ok(())
}

/// Runs `f`, which polls a flag, on this thread; the flag is set as soon as `keep_going` turns false.
fn with_flag<T>(keep_going: &(dyn Fn() -> bool + Sync), f: impl FnOnce(&AtomicBool) -> T) -> T {
    struct Done<'a>(&'a AtomicBool);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let (cancel, done) = (AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|s| {
        s.spawn(|| {
            while !done.load(Ordering::Acquire) {
                if !keep_going() {
                    return cancel.store(true, Ordering::Relaxed);
                }
                sysdirs::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
        let _done = Done(&done);
        f(&cancel)
    })
}

/// Strength in percent these settings ask for on this Sigma photo, whether or not the image is there.
fn sigma_asked(path: &std::path::Path, s: &Settings) -> u8 {
    let s = &*s.effective();
    if develop::Session::uses_spp(s) { s.sigma_ai_asked(develop::quattro::is_prepared_cached(path)) } else { 0 }
}

/// [`pending`] for a Sigma photo that is not open: the settings ask for the stage and its image is not on disk.
pub fn sigma_pending(path: &std::path::Path, s: &Settings) -> bool {
    if sigma_asked(path, s) == 0 {
        return false;
    }
    let s = s.effective();
    // (the lens profile acts on the stored base, see `develop::diskcache::working_key`)
    let plain = develop::SppKey { ai: 0, lens: None, ..s.spp_key(path) };
    !module_ready() || !SigmaSource::key_text(path, &plain).is_some_and(|t| develop::diskcache::has_image(path, &t))
}

/// [`ensure`] for a Sigma photo: its base with the stage is in the session.
pub fn ensure_sigma(session: &develop::Session, s: &Settings, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    if sigma_asked(&session.path, s) == 0 {
        return Ok(());
    }
    if !module_ready() {
        return Err(MODULE_MISSING.into());
    }
    // (an output always tries again; after a failure the settings' base would be the one without the stage)
    retry(&session.path);
    with_flag(keep_going, |cancel| session.ensure_spp_until(&s.effective(), cancel))?;
    error_for(&session.path).map_or(Ok(()), |f| Err(f.text().into()))
}

fn empty(width: usize, height: usize) -> develop::Linear {
    develop::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width, height, data: Vec::new(), detail: None }
}

/// Make the network available to Sigma's development (`develop::ai_denoise`); call once at program start.
pub fn install_sigma() {
    develop::ai_denoise::install(sigma, module_ready, |path| error_for(path).is_some());
}

/// Mix of the denoised and the original stage with `p` percent of the denoised one; the noise profile is scaled to the
/// remaining noise (none left at full strength).
pub(crate) fn mix(orig: &Stage, den: &Stage, p: u32, profile: Option<&raw::noise::Profile>) -> Stage {
    use rayon::prelude::*;
    let a = p.min(100) as f32 / 100.0;
    let px: Vec<[f32; 3]> = if p >= 100 {
        den.px.clone()
    } else {
        orig.px.par_iter().zip(den.px.par_iter()).map(|(o, d)| [o[0] + a * (d[0] - o[0]), o[1] + a * (d[1] - o[1]), o[2] + a * (d[2] - o[2])]).collect()
    };
    let k = residual(p);
    Stage::new(px, orig.w, orig.h, profile.filter(|_| k >= 0.05).map(|pr| pr.scaled(k)))
}

/// Noise the classic noise reduction after the stage assumes, as a share of the original: what the mix leaves, but at
/// least [`RESIDUAL_FLOOR`] – the network's result still carries some low-frequency colour mottle in smooth areas,
/// which the classic colour noise reduction removes when it sees it as a quarter of the original noise (measured:
/// +0.5 … +2.7 dB, low-frequency chroma noise down to a third, detail unchanged). `GRAINEO_AI_RESIDUAL=<k>` overrides
/// the floor (measurements; 0 = the network alone at full strength).
fn residual(p: u32) -> f32 {
    static FLOOR: OnceLock<f32> = OnceLock::new();
    let floor = *FLOOR.get_or_init(|| std::env::var("GRAINEO_AI_RESIDUAL").ok().and_then(|v| v.parse().ok()).unwrap_or(RESIDUAL_FLOOR));
    (1.0 - p.min(100) as f32 / 100.0).max(floor)
}

/// See [`residual`].
pub const RESIDUAL_FLOOR: f32 = 0.25;

/// Ask for the image of this document in the background (the view does this for the photo on screen; a stored preview
/// never). With the stage switched off its open computation ends. Nothing happens when it is there, asked for, or not
/// wanted.
pub fn prepare(doc: &Arc<RawDoc>, s: &Settings) {
    if asked(doc, s) == 0 {
        if applicable(doc) {
            doc.ai.give_up();
            withdraw(&doc.path);
        }
        return;
    }
    if recall(doc, s) {
        PRESENT.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if !wanted(s, true, &doc.path) || doc.ai.started.swap(true, Ordering::Relaxed) {
        return;
    }
    let epoch = doc.ai.epoch.load(Ordering::Relaxed);
    let d = doc.clone();
    let spawned = sysdirs::thread::Builder::new().name("ai-denoise-view".into()).spawn(move || {
        let live = || d.ai.epoch.load(Ordering::Relaxed) == epoch;
        let r = fetch(&d, Rank::Screen, &live);
        if live() {
            d.ai.started.store(false, Ordering::Relaxed);
            if r.is_ok() {
                ARRIVED.fetch_add(1, Ordering::Relaxed);
            }
        } else if r.is_ok() {
            // released meanwhile: the memory is not taken after all
            d.ai.drop_full();
        }
    });
    if spawned.is_err() {
        doc.ai.started.store(false, Ordering::Relaxed);
    }
}

/// Is the denoised full resolution of this document there?
pub fn ready(doc: &RawDoc) -> bool {
    doc.ai.full_here()
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_strength_follows_iso_in_stops() {
        for (iso, expected) in [(100.0, 0.35), (200.0, 0.35), (400.0, 0.50), (800.0, 0.65), (1600.0, 0.80), (3200.0, 1.00), (6400.0, 1.00), (200.0 * 2.0_f32.sqrt(), 0.425)] {
            assert!((super::default_strength_for_iso(Some(iso)) - expected).abs() < 0.0001, "ISO {iso}");
        }
        assert_eq!(super::default_strength_for_iso(None), 1.0);
        assert_eq!(super::default_strength_for_iso(Some(f32::NAN)), 1.0);
    }

    use super::*;

    #[test]
    fn progress_moves_within_a_tile_and_estimates_the_rest() {
        let now = Instant::now();
        let s = Status { path: "x".into(), done: 2, total: 10, started: now - std::time::Duration::from_secs(4), tile_started: now - std::time::Duration::from_secs(1), per_tile: Some(2.0), running: true, left: false };
        // two tiles done, half of the third: 25 %, 7.5 tiles of 2 s to go
        assert!((s.fraction() - 0.25).abs() < 0.01, "{}", s.fraction());
        assert!((s.remaining_secs().unwrap() - 15.0).abs() < 0.3);
        // a tile that takes longer than expected never runs ahead of the next one
        let slow = Status { tile_started: now - std::time::Duration::from_secs(10), ..s.clone() };
        assert!(slow.fraction() < 0.3);
        // nothing known about the speed: no time, no movement within the tile
        let first = Status { done: 0, per_tile: None, ..s };
        assert_eq!(first.fraction(), 0.0);
        assert!(first.remaining_secs().is_none());
    }

    #[test]
    fn mix_blends_and_scales_the_noise() {
        let orig = Stage::new(vec![[1.0, 2.0, 3.0]; 4], 2, 2, None);
        let den = Stage::new(vec![[0.0, 0.0, 0.0]; 4], 2, 2, None);
        let m = mix(&orig, &den, 25, None);
        assert_eq!(m.px[0], [0.75, 1.5, 2.25]);
        let full = mix(&orig, &den, 100, None);
        assert_eq!(full.px[3], [0.0; 3]);
        let p = raw::noise::Profile { model: raw::noise::NoiseModel { a: [4e-4; 3], b: [1e-5; 3] }, sigma: [[1.0; raw::noise::LAYERS_C]; 3] };
        let half = mix(&orig, &den, 50, Some(&p));
        let q = half.profile.unwrap();
        assert!((q.model.a[0] - 1e-4).abs() < 1e-9 && (q.model.b[0] - 2.5e-6).abs() < 1e-12);
        // full strength: the classic noise reduction still sees a quarter of the original noise
        let q = mix(&orig, &den, 100, Some(&p)).profile.unwrap();
        let k2 = RESIDUAL_FLOOR * RESIDUAL_FLOOR;
        assert!((q.model.a[0] - 4e-4 * k2).abs() < 1e-9);
        assert_eq!(residual(90), RESIDUAL_FLOOR);
        assert_eq!(residual(50), 0.5);
    }
}

/// Tests and measurements: the full-resolution stage of `doc` denoised by `net` on one engine only (`card`: the
/// graphics card, an error when it cannot be used or fails; else the processor), with the seconds of the network
/// (tiles, seams, brightness match; without opening the photo). No status, no caches, no fallback.
#[doc(hidden)]
pub fn denoise_with(doc: &RawDoc, net: &raw::ai_denoise::Net, card: bool) -> Result<(Vec<[f32; 3]>, usize, usize, f64), String> {
    struct CardOnly(crate::ai_denoise_gpu::AiDenoiseGpu);
    impl raw::ai_denoise::TileEngine for CardOnly {
        fn run_tile(&self, x: &[f32], _h: usize, _w: usize) -> Result<Vec<f32>, String> {
            self.0.run(x).map_err(|e| format!("{e:?}"))
        }
    }
    let base = doc.full_base()?;
    let (to, from) = matrices(doc)?;
    let (w, h) = (base.w, base.h);
    let card = if card { Some(CardOnly(crate::ai_denoise_gpu::AiDenoiseGpu::new(net).map_err(|e| format!("graphics card: {e:?}"))?)) } else { None };
    let t = Instant::now();
    let engine: &dyn raw::ai_denoise::TileEngine = match &card {
        Some(c) => c,
        None => net,
    };
    let r = pool(false).install(|| raw::ai_denoise::denoise(engine, &base.px, w, h, &to, &from, &|_, _| {}, &|| true))?;
    let secs = t.elapsed().as_secs_f64();
    Ok((r.ok_or("cancelled")?, w, h, secs))
}
