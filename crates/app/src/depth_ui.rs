//! Masks "Tiefe" (whole segments of the photo chosen by their distance: near, middle, far) and "Himmel" (sky found
//! automatically): computing them in the background, filling pending leaves, and the settings of such a part (depth
//! classes, segments clicked in or out, soft edge, quality, compute again). The masks only select; they never change
//! pixels.
//!
//! Depth: a depth map stored in the photo (phones, portrait mode) is used when there is one (measured); otherwise
//! the depth is estimated with the module "Tiefe" (Depth Anything V2 Small, Apache-2.0) or, if the user loaded and
//! confirmed it, the optional non-commercial module "Tiefe genauer" (Base). The photo is then cut into segments along
//! colour and depth edges (`segment::segments`); each segment gets the median of its depth and a class (nearest,
//! middle or farthest third). The segment map is stored once as a 16-bit raster; the classes and clicked segments act
//! when rendering, without computing again. A segment is in or out of the mask; the soft edge is spatial only.
//! Alongside, the nearness rank of every pixel is stored as a second 16-bit raster: "Bereich" chooses a continuous
//! range of depths per pixel with soft transitions over it ([`masks::DepthBand`], [`crate::depth_band_ui`]).
//!
//! Sky: the module "Himmel" (EoMT-S, panoptic segmentation) finds the sky and decides that there is none in the
//! photo (`segment::sky`). The depth and the click selection are not used.
//!
//! Scene classes (vegetation, water, mountains, ground, buildings …): the optional non-commercial module
//! "Szenenklassen" (OneFormer, ADE20K, `library::oneformer`, groups in `library::scene_classes`), with a second,
//! enlarged computation for small parts. The weights are soft (share of the group in the class scores).
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use develop::Settings;
use egui::Ui;
use masks::{DepthBand, DepthClass, DepthData, Document, Layer, Mask, RasterData, RasterSource};

use library::scene_classes::Group;

use crate::analysis_progress::{self as progress, Tool};
use crate::depth_band_ui::{self, View};
use crate::lr;

/// Long side of a stored segment map (16 bit) and of the picture the sky is looked for in.
pub const DEPTH_SIDE: u32 = 1024;
/// Soft edge of a new depth mask (share of the short side; spatial only).
pub const NEW_FEATHER: f32 = 0.002;
/// Model rule of the standard depth (stored depth map if the photo has one, otherwise the open module).
pub const STANDARD: &str = "depth";

/// What is computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Depth,
    Sky,
    /// a group of the scene classes
    Class(Group),
}

enum Out {
    /// segment map in the mask space, the number of segments, what the depth came from ("embedded", module id), and
    /// the nearness map (rank per pixel, same size)
    Depth(Arc<DepthData>, usize, &'static str, Arc<DepthData>),
    /// weights of a scene part (sky or class group) in the mask space, and how it was found; `None`: not found
    Scene(Option<Arc<RasterData>>, String),
}

struct Job {
    path: PathBuf,
    what: What,
    model: String,
    result: Option<Result<Out, String>>,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
/// What the depth of a photo came from, for the state line (path, raster name, source).
static USED: Mutex<Vec<(PathBuf, String, &'static str)>> = Mutex::new(Vec::new());
/// Photos whose computation was tried in this session (no endless retry of a failing one).
static TRIED: Mutex<Vec<(PathBuf, What)>> = Mutex::new(Vec::new());

/// The optional non-commercial depth module (Base), loaded and confirmed.
pub fn better_depth_available() -> bool {
    library::module::usable(&library::module::DEPTH_BASE)
}

/// Can the photo at `path` carry a depth map of its own (phones, portrait mode: HEIC/JPEG, read on macOS only)? Then a
/// depth mask may need no module; whether the map is really there shows only when it is read.
fn may_store_depth(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["heic", "heif", "hif", "jpg", "jpeg"].contains(&e.to_ascii_lowercase().as_str()))
}

/// Is the sky mask there for the user: its module is loaded, or offered for download (a withheld module is neither,
/// the tool stays hidden then)?
pub fn sky_available() -> bool {
    library::module::offered(&library::module::SKY) || library::module::usable(&library::module::SKY)
}

/// Modules computing `what` with the depth rule `model` needs for the photo at `path`: the sky needs its own module;
/// the depth needs the open module, unless the photo may store its own map (standard rule)
/// or the finer module is loaded and chosen.
pub fn modules(what: What, model: &str, path: &Path) -> Vec<&'static library::module::Definition> {
    match what {
        What::Sky => vec![&library::module::SKY],
        What::Class(_) => vec![&library::module::SCENE_CLASSES],
        What::Depth if model == STANDARD && may_store_depth(path) => Vec::new(),
        What::Depth if model == library::module::DEPTH_BASE.id && better_depth_available() => Vec::new(),
        What::Depth => vec![&library::module::DEPTH],
    }
}

/// [`modules`] that are not loaded yet.
pub fn missing(what: What, model: &str, path: &Path) -> Vec<&'static library::module::Definition> {
    crate::module_ask::missing(&modules(what, model, path))
}

/// Error of a depth computation that found no depth map in the photo and has no module: the panel asks to load it
/// instead of reporting a failure ([`take_module_needed`]).
const NO_MODULE: &str = "no depth map in the photo and no depth module";

/// Photo and depth rule whose computation ended for want of the depth module (asked once by the panel).
static MODULE_NEEDED: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// The computation of the photo at `path` that needs the depth module first (taken: asked once).
pub fn take_module_needed(path: &Path) -> Option<crate::subject_ui::Request> {
    let mut g = MODULE_NEEDED.lock().unwrap_or_else(|e| e.into_inner());
    let (_, model) = g.take_if(|(p, _)| p == path)?;
    Some(crate::subject_ui::Request::Scene(What::Depth, model))
}

pub(crate) fn busy() -> bool {
    JOB.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|j| j.result.is_none())
}

/// Is a depth or sky job running for this photo?
pub fn running(path: &Path, what: What) -> bool {
    JOB.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|j| j.path == path && j.what == what && j.result.is_none())
}

/// Name of the tool for [`crate::subject_ui::redo`].
fn tool(what: What) -> &'static str {
    match what {
        What::Depth => "depth",
        What::Sky => "sky",
        What::Class(_) => "classes",
    }
}

pub(crate) fn what_of(source: &RasterSource) -> Option<What> {
    match source {
        RasterSource::Depth { .. } => Some(What::Depth),
        RasterSource::Scene { part } if part == "sky" => Some(What::Sky),
        RasterSource::Scene { part } => Group::from_key(part).map(What::Class),
        _ => None,
    }
}

/// Is `m` a depth or scene leaf (handled here)?
pub fn handles(m: &Mask) -> bool {
    matches!(m, Mask::Raster { source, .. } if what_of(source).is_some())
}

/// A new depth leaf (pending): the near segments.
pub fn depth_leaf() -> Mask {
    Mask::Raster {
        raster: String::new(),
        source: RasterSource::Depth { model: STANDARD.into(), classes: vec![DepthClass::Near], toggled: Vec::new(), ranks: String::new(), band: None },
        feather: NEW_FEATHER,
        range: None,
        edge: 0.0,
    }
}

/// A new sky leaf (pending). No soft edge: the weights know the mixed pixels of the photo (`segment::sky_edges`), a
/// blur over them would leave a bright line along every branch.
pub fn sky_leaf() -> Mask {
    let mut m = scene_leaf("sky");
    if let Mask::Raster { feather, .. } = &mut m {
        *feather = 0.0;
    }
    m
}

/// A new leaf of a scene class group (pending).
pub fn class_leaf(g: Group) -> Mask {
    scene_leaf(g.key())
}

fn scene_leaf(part: &str) -> Mask {
    Mask::Raster { raster: String::new(), source: RasterSource::Scene { part: part.into() }, feather: 0.002, range: None, edge: 0.0 }
}

/// The leaf a new mask of `what` starts with.
pub fn leaf(what: What) -> Mask {
    match what {
        What::Depth => depth_leaf(),
        What::Sky => sky_leaf(),
        What::Class(g) => class_leaf(g),
    }
}

/// The progress tool of `what`.
pub(crate) fn progress_tool(what: What) -> Tool {
    match what {
        What::Depth => Tool::Depth,
        What::Sky => Tool::Sky,
        What::Class(_) => Tool::Classes,
    }
}

/// New layer with a pending leaf; `false`: 64 layers already.
pub fn new_layer(local: &mut Option<Document>, what: What) -> bool {
    let d = local.get_or_insert(Document { version: 2, layers: vec![] });
    if d.layers.len() >= 64 {
        return false;
    }
    d.layers.push(Layer::new(leaf(what), masks::Adjustments::default()));
    d.settle_version();
    true
}

/// Start computing `what` for the photo (background). `model`: the depth rule of the leaf.
pub fn start(ctx: &egui::Context, what: What, model: &str, path: &Path, settings: &Settings) {
    {
        let mut g = JOB.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|j| j.result.is_none()) {
            return;
        }
        *g = Some(Job { path: path.to_path_buf(), what, model: model.to_string(), result: None });
    }
    TRIED.lock().unwrap_or_else(|e| e.into_inner()).push((path.to_path_buf(), what));
    let ticket = progress::begin(progress_tool(what), path, progress::DEVELOP);
    let (path, settings, ctx, model) = (path.to_path_buf(), settings.clone(), ctx.clone(), model.to_string());
    let failed_path = path.clone();
    let work = move || {
        pools::platform::set_priority(pools::platform::Priority::UserInitiated);
        let r = crate::subject_ui::guarded("depth/sky mask", || {
            let o = compute(&path, &settings, what, &model, &ticket)?;
            let t = sysdirs::clock::Instant::now();
            let o = persist(&path, o)?;
            engine::log(&format!("depth/sky mask {}: stored in {:.2} s", path.display(), t.elapsed().as_secs_f32()));
            Ok(o)
        });
        if let Err(e) = &r {
            engine::log(&format!("depth/sky mask {}: {e}", path.display()));
        }
        if let Some(j) = JOB.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|j| j.path == path) {
            j.result = Some(r);
        }
        drop(ticket);
        ctx.request_repaint();
    };
    crate::subject_ui::spawn_job("depth-sky-mask", work, |e| {
        if let Some(j) = JOB.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|j| j.path == failed_path) {
            j.result = Some(Err(e));
        }
    });
}

/// The photo developed in the mask space (long side [`DEPTH_SIDE`]) and turned upright, with the turn.
struct Upright {
    mw: u32,
    mh: u32,
    uw: u32,
    uh: u32,
    quarter: develop::geometry::Frame,
    image: image::RgbImage,
    /// the same picture in the mask space (not turned)
    small: image::RgbImage,
}

fn upright(path: &Path, settings: &Settings) -> Result<Upright, String> {
    upright_with_photo(path, settings).map(|(u, _)| u)
}

/// [`upright`] and the photo it was made from: the mask space in full size, not turned.
fn upright_with_photo(path: &Path, settings: &Settings) -> Result<(Upright, image::RgbImage), String> {
    let s = Settings { local: None, ..settings.clone() };
    let (img, camera) = crate::large_preview::render_mask_space(path, &s)?;
    let (w, h) = (img.width, img.height);
    let scale = (DEPTH_SIDE as f32 / w.max(h) as f32).min(1.0);
    let (mw, mh) = (((w as f32 * scale).round() as u32).max(1), ((h as f32 * scale).round() as u32).max(1));
    let rgb = image::RgbImage::from_raw(w as u32, h as u32, img.to_rgb8()).ok_or("image size")?;
    let small = image::imageops::resize(&rgb, mw, mh, image::imageops::FilterType::Triangle);
    let quarter = develop::geometry::Frame::full(mw as usize, mh as usize, develop::geometry::quarters(&Settings { rotate: settings.rotate, ..Settings::default() }, camera));
    let (uw, uh) = (quarter.w.round() as u32, quarter.h.round() as u32);
    let image = image::RgbImage::from_fn(uw, uh, |x, y| {
        let p = quarter.to_src([(x as f32 + 0.5) / uw as f32, (y as f32 + 0.5) / uh as f32]);
        *small.get_pixel((p[0] as u32).min(mw - 1), (p[1] as u32).min(mh - 1))
    });
    Ok((Upright { mw, mh, uw, uh, quarter, image, small }, rgb))
}

/// The photo itself, or, longer than a stored raster may be (a panorama), as large as it may.
fn storable(photo: image::RgbImage) -> image::RgbImage {
    const MOST: u32 = library::mask_raster::MAX_SIDE;
    let (w, h) = photo.dimensions();
    let long = w.max(h);
    if long <= MOST {
        return photo;
    }
    let side = |v: u32| ((v as u64 * MOST as u64 / long as u64) as u32).max(1);
    image::imageops::thumbnail(&photo, side(w), side(h))
}

impl Upright {
    /// Values of the upright picture (any grid `gw × gh` over it) back into the mask space (`mw × mh`).
    fn back(&self, v: &[f32], gw: usize, gh: usize) -> Vec<f32> {
        let up = segment::resize(v, gw, gh, self.uw as usize, self.uh as usize);
        let mut out = vec![0.0f32; (self.mw * self.mh) as usize];
        for y in 0..self.mh {
            for x in 0..self.mw {
                let u = self.quarter.from_src([x as f32 + 0.5, y as f32 + 0.5]);
                let (ux, uy) = (((u[0] * self.uw as f32) as u32).min(self.uw - 1), ((u[1] * self.uh as f32) as u32).min(self.uh - 1));
                out[(y * self.mw + x) as usize] = up[(uy * self.uw + ux) as usize];
            }
        }
        out
    }
}

/// Depth of the upright picture with the chosen module (`None` when it is not loaded).
fn estimate(u: &Upright, model: &str, ticket: &progress::Ticket) -> Result<(segment::depth::Estimate, &'static str), String> {
    let d = if model == library::module::DEPTH_BASE.id && better_depth_available() { &library::module::DEPTH_BASE } else { &library::module::DEPTH };
    if !library::module::usable(d) {
        return Err(NO_MODULE.into());
    }
    let e = segment::depth::estimate_steps(&library::module::folder(d), &u.image, segment::depth::SHORT_SIDE, &mut ticket.model_step(progress::DEPTH))?;
    Ok((e, d.id))
}

/// Segment map of the picture in the mask space from its nearness ranks (same size), and the ranks as a nearness map.
fn segments(u: &Upright, ranks: Vec<u16>, ticket: &progress::Ticket) -> Result<(Arc<DepthData>, usize, Arc<DepthData>), String> {
    ticket.step(progress::SEGMENTS)?;
    let s = segment::segments::segment(&u.small, &ranks, &segment::segments::Params::default());
    let near = Arc::new(DepthData { width: s.width, height: s.height, data: ranks });
    Ok((Arc::new(DepthData { width: s.width, height: s.height, data: s.labels.clone() }), s.count(), near))
}

fn compute(path: &Path, settings: &Settings, what: What, model: &str, ticket: &progress::Ticket) -> Result<Out, String> {
    // test hook GRAINEO_MASKS_TEST=…;fail=<text> (screenshots of a failed computation, own data folder only)
    if let Some(e) = crate::masks_ui::masks_test_opt("fail") {
        return Err(e);
    }
    let t = sysdirs::clock::Instant::now();
    match what {
        What::Depth => {
            // measured depth stored in the photo first (only with the standard rule: "genauer" asks for the model)
            if model == STANDARD {
                if let Some(e) = segment::embedded::read(path) {
                    // stored pixels = mask space of a photo that is not a RAW; only the size differs
                    let u = upright(path, settings)?;
                    let a = e.width as f32 / e.height as f32;
                    let b = u.mw as f32 / u.mh as f32;
                    if ((a - b) / b).abs() < 0.02 {
                        let v = segment::resize(&e.disparity, e.width as usize, e.height as usize, u.mw as usize, u.mh as usize);
                        let (data, n, ranks) = segments(&u, segment::depth::nearness_ranks(&v), ticket)?;
                        engine::log(&format!("depth mask {}: stored depth map {}×{}, {n} segments in {:.2} s", path.display(), e.width, e.height, t.elapsed().as_secs_f32()));
                        return Ok(Out::Depth(data, n, "embedded", ranks));
                    }
                }
            }
            let u = upright(path, settings)?;
            let developed = t.elapsed().as_secs_f32();
            let loads = segment::model_cache::loads();
            let (e, used) = estimate(&u, model, ticket)?;
            let loaded = model_load_note(loads);
            let v = u.back(&e.disparity, e.width as usize, e.height as usize);
            let estimated = t.elapsed().as_secs_f32();
            let (data, n, ranks) = segments(&u, segment::depth::nearness_ranks(&v), ticket)?;
            engine::log(&format!(
                "depth mask {}: {used}, develop {developed:.2} s, depth {:.2} s ({loaded}), {n} segments {:.2} s",
                path.display(),
                estimated - developed,
                t.elapsed().as_secs_f32() - estimated
            ));
            Ok(Out::Depth(data, n, used, ranks))
        }
        What::Sky => {
            let (u, photo) = upright_with_photo(path, settings)?;
            let developed = t.elapsed().as_secs_f32();
            ticket.step(progress::SKY)?;
            let models = library::module::folder(&library::module::SKY);
            let found = segment::sky::find(&models, &u.image, &mut ticket.model_step(progress::SKY))?;
            // found on the small picture, its edges drawn on the pixels of the photo
            let edges = sysdirs::clock::Instant::now();
            let photo = storable(photo);
            let turned = |v: &[f32]| u.back(v, u.uw as usize, u.uh as usize);
            let raster = found.weights.as_ref().map(|w| {
                let data = segment::sky_edges::draw(&photo, &u.small, &turned(w), &turned(&found.open));
                Arc::new(RasterData { width: photo.width(), height: photo.height(), data })
            });
            engine::log(&format!(
                "sky mask {}: photo {developed:.2} s, {}, edges at {}×{} {:.2} s, in {:.2} s",
                path.display(),
                found.note,
                photo.width(),
                photo.height(),
                edges.elapsed().as_secs_f32(),
                t.elapsed().as_secs_f32()
            ));
            Ok(Out::Scene(raster, library::module::SKY.id.into()))
        }
        What::Class(g) => {
            let u = upright(path, settings)?;
            ticket.step(progress::LOAD)?;
            let net = scene_network()?;
            ticket.step(progress::CLASSES)?;
            let a = library::scene_classes::analyse(&net, &u.image)?;
            let w = library::scene_classes::group_weights(&net, &u.image, &a, g, &mut || ticket.step(progress::CLASSES_FINE).is_ok())?;
            ticket.step(progress::CLASSES)?;
            let found = w.iter().any(|v| *v > 0.5);
            let way = if a.card { "card" } else { "processor" };
            engine::log(&format!("scene class mask {} {}: found {found} in {:.2} s ({way})", path.display(), g.key(), t.elapsed().as_secs_f32()));
            Ok(Out::Scene(found.then(|| Arc::new(RasterData::from_weights(u.mw, u.mh, &u.back(&w, u.uw as usize, u.uh as usize)))), library::module::SCENE_CLASSES.id.into()))
        }
    }
}

/// Raw disparity of the photo in the mask space as a 16-bit raster for the fog ("Atmosphäre"): 65535 = nearest,
/// 0 = farthest, scaled between the 1 % and 99 % quantile of the photo (a distance, not the evenly spread ranks of the
/// masks). Computed like [`What::Depth`] (a stored depth map first, otherwise the module "Tiefe") and stored in the
/// library; returns the name of the raster and what the depth came from. Runs in a job thread.
pub(crate) fn disparity_raster(path: &Path, settings: &Settings) -> Result<(String, &'static str), String> {
    let ticket = progress::begin(Tool::Depth, path, progress::DEVELOP);
    let u = upright(path, settings)?;
    let mut embedded = None;
    if let Some(e) = segment::embedded::read(path) {
        let (a, b) = (e.width as f32 / e.height as f32, u.mw as f32 / u.mh as f32);
        if ((a - b) / b).abs() < 0.02 {
            embedded = Some(segment::resize(&e.disparity, e.width as usize, e.height as usize, u.mw as usize, u.mh as usize));
        }
    }
    let (v, used) = match embedded {
        Some(v) => (v, "embedded"),
        None => {
            let (e, used) = estimate(&u, STANDARD, &ticket)?;
            (u.back(&e.disparity, e.width as usize, e.height as usize), used)
        }
    };
    let mut sorted: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
    sorted.sort_unstable_by(f32::total_cmp);
    if sorted.is_empty() {
        return Err(crate::tr("keine Tiefe gefunden").to_string());
    }
    let q = |p: f32| sorted[((sorted.len() - 1) as f32 * p) as usize];
    let (lo, hi) = (q(0.01), q(0.99));
    let span = (hi - lo).max(1e-6);
    let data: Vec<u16> = v.iter().map(|&x| (((x - lo) / span).clamp(0.0, 1.0) * 65535.0).round() as u16).collect();
    let mut b = basis(path, "atmosphere", used, u.mw, u.mh);
    b["kind"] = "disparity".into();
    let id = library::mask_raster::put_depth(u.mw, u.mh, &data, &b, path).map_err(|e| crate::trf!("Auswahl nicht gespeichert: {e}", e = e))?;
    // the name the program resolves it by (memory first, then the library)
    masks::raster::remember_depth(Arc::new(DepthData { width: u.mw, height: u.mh, data }));
    Ok((id, used))
}

/// The scene class network, loaded once and kept while the program runs (about 200 MB, and on the card one recording
/// for the working size in use).
fn scene_network() -> Result<Arc<library::scene_classes::SceneNet>, String> {
    static NET: Mutex<Option<Arc<library::scene_classes::SceneNet>>> = Mutex::new(None);
    let mut g = NET.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = g.as_ref() {
        return Ok(n.clone());
    }
    let d = &library::module::SCENE_CLASSES;
    if !library::module::usable(d) {
        return Err(crate::trf!("Modul {m} nicht geladen", m = crate::module_ask::names(&[d])));
    }
    let n = Arc::new(library::scene_classes::SceneNet::load(&library::module::folder(d).join(library::oneformer::FILE))?);
    *g = Some(n.clone());
    Ok(n)
}

fn basis(path: &Path, rule: &str, used: &str, w: u32, h: u32) -> serde_json::Value {
    serde_json::json!({"rule": rule, "used": used, "file": path.file_name().map(|n| n.to_string_lossy().to_string()), "app": env!("CARGO_PKG_VERSION"), "aspect": w as f32 / h as f32})
}

/// Store the computed raster in the library (in the job thread): a leaf only names it once it is stored, so that a
/// failed write (library locked, closed meanwhile) never leaves a mask that points at nothing.
fn persist(path: &Path, out: Out) -> Result<Out, String> {
    match &out {
        Out::Depth(data, n, used, ranks) => {
            let mut b = basis(path, "depth", used, data.width, data.height);
            b["kind"] = "segments".into();
            b["segments"] = (*n).into();
            library::mask_raster::put_depth(data.width, data.height, &data.data, &b, path).map_err(|e| crate::trf!("Auswahl nicht gespeichert: {e}", e = e))?;
            let mut b = basis(path, "depth", used, ranks.width, ranks.height);
            b["kind"] = "ranks".into();
            library::mask_raster::put_depth(ranks.width, ranks.height, &ranks.data, &b, path).map_err(|e| crate::trf!("Auswahl nicht gespeichert: {e}", e = e))?;
        }
        Out::Scene(Some(data), used) => crate::subject_ui::store_now(data, path, &basis(path, "scene", used, data.width, data.height))?,
        Out::Scene(None, _) => {}
    }
    Ok(out)
}

/// Every frame while the mask panel is shown: take a finished job of this photo into its pending leaves. Returns the
/// computation to start when the photo has pending or missing depth/sky leaves that can be computed here.
pub fn update(local: &mut Option<Document>, path: &Path) -> Option<crate::subject_ui::Request> {
    let finished = {
        let mut g = JOB.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|j| j.path == path && j.result.is_some()) { g.take() } else { None }
    };
    if let Some(Job { what, model, result: Some(r), .. }) = finished {
        // leaves computed again ("Neu berechnen", other quality): replaced by a result, else they keep their raster
        let replace = take_redo(path, what);
        match r {
            Ok(Out::Depth(data, _, used, ranks)) => {
                let id = masks::raster::remember_depth(data);
                let ranks = masks::raster::remember_depth(ranks);
                USED.lock().unwrap_or_else(|e| e.into_inner()).push((path.to_path_buf(), id.clone(), used));
                fill(local, What::Depth, Some(&model), &id, &ranks, &replace);
                // the state line of the part says the result; an earlier message (a failure) goes
                crate::subject_ui::set_message(path, String::new());
            }
            Ok(Out::Scene(Some(data), _)) => {
                let id = masks::raster::remember(data);
                fill(local, what, None, &id, "", &replace);
                // the state line of the part says the result ("Himmel berechnet"): one line, not two
                crate::subject_ui::set_message(path, String::new());
            }
            Ok(Out::Scene(None, _)) => {
                let m = match what {
                    What::Class(g) => crate::trf!("Nicht erkannt: {g}", g = crate::tr(class_name(g))),
                    _ => crate::tr("Kein Himmel erkannt").to_string(),
                };
                crate::subject_ui::set_message(path, m);
                end_without_result(local, what, &replace);
            }
            Err(e) if e == NO_MODULE => {
                // no depth map in the photo after all: the pending leaves wait while the panel asks to load the module
                // (cancelled there: [`abandon`])
                *MODULE_NEEDED.lock().unwrap_or_else(|e| e.into_inner()) = Some((path.to_path_buf(), model));
                restore_models(local, &replace);
            }
            Err(e) if progress::is_cancel(&e) => {
                crate::subject_ui::set_message(path, crate::tr(progress::CANCELLED).to_string());
                end_without_result(local, what, &replace);
            }
            Err(e) => {
                // a real failure: the masks panel shows it as a dialog with "Erneut versuchen" (the fresh layer comes back with it)
                let removed = end_without_result(local, what, &replace);
                let tool = progress_tool(what);
                crate::subject_ui::set_failure(path, tool, &e, crate::subject_ui::Request::Scene(what, model), removed);
            }
        }
        if local.as_ref().is_some_and(|d| d.layers.is_empty()) {
            *local = None;
        }
        return None;
    }
    let d = local.as_ref()?;
    if busy() {
        return None;
    }
    let tried = TRIED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut want = None;
    for l in &d.layers {
        l.mask.visit(&mut |m| {
            if let Mask::Raster { raster, source, .. } = m {
                if let Some(w) = what_of(source) {
                    let model = match source {
                        RasterSource::Depth { model, .. } => model.clone(),
                        _ => STANDARD.into(),
                    };
                    // only what can be computed without asking (a missing module is asked for by a click)
                    if missing(w, &model, path).is_empty() && !masks::raster::present(raster, source) && !tried.iter().any(|(p, x)| p == path && *x == w) {
                        want.get_or_insert((w, model));
                    }
                }
            }
        });
    }
    want.map(|(w, m)| crate::subject_ui::Request::Scene(w, m))
}

/// A depth or scene computation made without the panel ([`crate::raster_fill`]): stored in the library, not yet in
/// any photo's settings.
pub(crate) struct Computed {
    path: PathBuf,
    what: What,
    model: String,
    out: Out,
}

/// Compute `what` for the photo (this thread; the depth rule `model` of the leaf) and store the result in the library.
/// `Err`: failed or cancelled (see [`progress::is_cancel`]).
pub(crate) fn compute_stored(path: &Path, settings: &Settings, what: What, model: &str, ticket: &progress::Ticket) -> Result<Computed, String> {
    crate::subject_ui::guarded("depth/sky mask", || compute(path, settings, what, model, ticket).and_then(|o| persist(path, o))).map(|out| Computed { path: path.to_path_buf(), what, model: model.to_string(), out })
}

impl Computed {
    /// Was something found (a scene part can be absent)?
    pub(crate) fn found(&self) -> bool {
        !matches!(self.out, Out::Scene(None, _))
    }

    /// Put the result into the pending or missing leaves of its rule in `local`. `false`: nothing changed.
    pub(crate) fn fill_pending(&self, local: &mut Option<Document>) -> bool {
        let before = local.clone();
        match &self.out {
            Out::Depth(data, _, used, ranks) => {
                let id = masks::raster::remember_depth(data.clone());
                let ranks = masks::raster::remember_depth(ranks.clone());
                USED.lock().unwrap_or_else(|e| e.into_inner()).push((self.path.clone(), id.clone(), used));
                fill(local, What::Depth, Some(&self.model), &id, &ranks, &[]);
            }
            Out::Scene(Some(data), _) => {
                let id = masks::raster::remember(data.clone());
                fill(local, self.what, None, &id, "", &[]);
            }
            Out::Scene(None, _) => {}
        }
        *local != before
    }
}

/// A computation ended without a raster (nothing found, cancelled, failed – e.g. no depth map in the photo and no
/// module): a new, unchanged layer that is only a pending leaf of `what` goes away; leaves computed again keep their
/// raster and get back the quality they were computed with.
/// Returns the layers that went away (with their place), so that "Erneut versuchen" can bring them back.
fn end_without_result(local: &mut Option<Document>, what: What, replace: &[(String, Option<String>)]) -> Vec<(usize, Layer)> {
    let Some(d) = local.as_mut() else { return Vec::new() };
    let gone = |l: &Layer| matches!(&l.mask, Mask::Raster { raster, source, .. } if raster.is_empty() && what_of(source) == Some(what)) && crate::subject_ui::untouched(l);
    let removed = crate::subject_ui::take_layers(d, gone);
    restore_models(local, replace);
    removed
}

/// The computation was not asked for after all (the module was not loaded): forget the leaves computed again and drop
/// a new, unchanged pending layer of `what`, as after a cancel.
pub fn abandon(local: &mut Option<Document>, path: &Path, what: What) {
    let replace = take_redo(path, what);
    end_without_result(local, what, &replace);
    if local.as_ref().is_some_and(|d| d.layers.is_empty()) {
        *local = None;
    }
}

/// Leaves computed again get back the quality they were computed with.
fn restore_models(local: &mut Option<Document>, replace: &[(String, Option<String>)]) {
    let Some(d) = local.as_mut() else { return };
    for l in &mut d.layers {
        l.mask.visit_mut(&mut |m| {
            if let Mask::Raster { raster, source: RasterSource::Depth { model, .. }, .. } = m {
                if let Some((_, Some(old))) = replace.iter().find(|(id, _)| id == raster) {
                    *model = old.clone();
                }
            }
        });
    }
    d.settle_version();
}

/// Put a computed raster into the pending or missing leaves of `what` (depth: only those with the same rule, with the
/// nearness map `ranks`) and into those computed again (`replace`).
fn fill(local: &mut Option<Document>, what: What, model: Option<&str>, id: &str, ranks: &str, replace: &[(String, Option<String>)]) {
    let Some(d) = local.as_mut() else { return };
    for l in &mut d.layers {
        l.mask.visit_mut(&mut |m| {
            if let Mask::Raster { raster, source, .. } = m {
                let same = match source {
                    RasterSource::Depth { model: m, .. } => what == What::Depth && model.is_none_or(|x| x == m),
                    RasterSource::Scene { .. } => what_of(source) == Some(what),
                    _ => false,
                };
                if same && (!masks::raster::present(raster, source) || replace.iter().any(|(r, _)| r == raster)) {
                    *raster = id.to_string();
                    // clicked segments belonged to the former segment map
                    if let RasterSource::Depth { toggled, ranks: r, .. } = source {
                        toggled.clear();
                        *r = ranks.to_string();
                    }
                }
            }
        });
    }
    d.settle_version();
}

/// Leaves of depth computed again: raster → the quality (model rule) it was computed with. Shared with the other
/// tools in [`crate::subject_ui::redo`]; the rule is kept here.
static REDO_MODEL: Mutex<Vec<(PathBuf, String, String)>> = Mutex::new(Vec::new());

/// The leaf with `raster` (computed with `model`) of this photo is computed again.
fn redo(path: &Path, what: What, raster: &str, model: Option<&String>) {
    crate::subject_ui::redo(path, tool(what), raster);
    if let Some(m) = model.filter(|_| !raster.is_empty()) {
        let mut g = REDO_MODEL.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|(p, r, _)| !(p == path && r == raster));
        g.push((path.to_path_buf(), raster.to_string(), m.clone()));
    }
}

/// The rasters computed again for this photo, each with its former rule (depth), forgotten.
fn take_redo(path: &Path, what: What) -> Vec<(String, Option<String>)> {
    let ids = crate::subject_ui::take_redo(path, tool(what));
    let mut g = REDO_MODEL.lock().unwrap_or_else(|e| e.into_inner());
    let out = ids.into_iter().map(|id| {
        let m = g.iter().find(|(p, r, _)| p == path && *r == id).map(|e| e.2.clone());
        (id, m)
    }).collect();
    g.retain(|(p, _, _)| p != path);
    out
}

/// Forget that a photo was tried (a click on "Neu berechnen", a new mask).
pub fn retry(path: &Path) {
    TRIED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, _)| p != path);
}

fn used_of(path: &Path, id: &str) -> Option<&'static str> {
    USED.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().find(|(p, i, _)| p == path && i == id).map(|e| e.2)
}

fn session_key() -> egui::Id {
    egui::Id::unique("depth_segments_shown")
}

/// Are the segment borders of a selected depth part shown in the image (for the session; on at first)?
pub fn segments_shown(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.get_temp::<bool>(session_key()).unwrap_or(true))
}

/// "Ansicht" of a depth range on the photo (for the session; off at first).
pub fn view(ctx: &egui::Context) -> View {
    // test hook option "band=…,slice|map" (screenshots): shown at first
    let test = crate::masks_ui::masks_test_opt("band").map_or(View::Off, |v| if v.contains("slice") { View::Slice } else if v.contains("map") { View::Map } else { View::Off });
    ctx.data_mut(|d| d.get_temp::<View>(egui::Id::unique("depth_view")).unwrap_or(test))
}

fn set_view(ctx: &egui::Context, v: View) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("depth_view"), v));
}

// ---------------------------------------------------------------------------------------------------------------
// pipette: two clicks into the photo set "Nah" and "Fern" of the range (state shared with the photo view, like the
// colour band's pipette)

/// 0 off, 1 the next click sets the near border, 2 the next click sets the far border
static PICK: AtomicU8 = AtomicU8::new(0);
/// pass in which the card with the pipette was last drawn (0 = never): the pipette only lives while it is on screen
static PICK_DRAWN: AtomicU64 = AtomicU64::new(0);
/// nearness under the pointer over the photo while the pipette is on, as `f32` bits (`u32::MAX` = none)
static PICK_HOVER: AtomicU32 = AtomicU32::new(u32::MAX);
/// Samples around a pipette click (radius in pixels of the nearness map).
const PICK_RADIUS: u32 = 2;

/// Which border the next pipette click sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Near,
    Far,
}

fn pick_stage() -> Option<Pick> {
    match PICK.load(Ordering::Relaxed) {
        1 => Some(Pick::Near),
        2 => Some(Pick::Far),
        _ => None,
    }
}

/// Is the pipette on (and its card on screen)? Then a click on the photo sets a border instead of doing nothing.
pub fn picking(ctx: &egui::Context) -> bool {
    pick_stage().is_some() && crate::drawn_pass::recent(PICK_DRAWN.load(Ordering::Relaxed), ctx.cumulative_pass_nr())
}

/// Esc: ends the pipette; returns whether it was on.
pub fn end_pick() -> bool {
    PICK_HOVER.store(u32::MAX, Ordering::Relaxed);
    PICK.swap(0, Ordering::Relaxed) != 0
}

/// The nearness under the pointer while the pipette is on (a line in the bar).
pub fn pick_hover() -> Option<f32> {
    let b = PICK_HOVER.load(Ordering::Relaxed);
    (b != u32::MAX).then(|| f32::from_bits(b))
}

/// The pointer over the photo at `q` (mask space, `None`: not over it) while the pipette is on: marks that depth in the
/// bar and shows the crosshair.
pub fn pick_pointer(ctx: &egui::Context, ranks: &str, q: Option<[f32; 2]>) {
    let now = q.and_then(|q| masks::raster::rank_around(ranks, q, PICK_RADIUS)).map_or(u32::MAX, f32::to_bits);
    if PICK_HOVER.swap(now, Ordering::Relaxed) != now {
        ctx.request_repaint();
    }
    if q.is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    }
}

/// The range after a pipette click at the depth `d`: the first click sets "Nah" (the far border follows when it would
/// come before it), the second sets "Fern"; two clicks in the wrong order are put in order, the core keeps a width.
fn picked(band: &DepthBand, stage: Pick, d: f32) -> DepthBand {
    let d = d.clamp(0.0, 1.0);
    let (near, far) = match stage {
        Pick::Near => (d, band.far.max(d)),
        Pick::Far => (band.near.min(d), band.near.max(d)),
    };
    let (near, far) = if far - near < depth_band_ui::MIN_CORE { (near.min(1.0 - depth_band_ui::MIN_CORE), (near + depth_band_ui::MIN_CORE).min(1.0)) } else { (near, far) };
    DepthBand { near, far, ..*band }
}

/// A click into the photo at `q` (mask space) on a depth part: with a range, the pipette (when on) sets the near border,
/// then the far border at the depth there and ends after the second; without a range the segment there is taken in or
/// out. `false`: nothing happened (no pipette, map missing).
pub fn click(raster: &str, source: &mut RasterSource, q: [f32; 2]) -> bool {
    match source {
        RasterSource::Depth { band: Some(band), ranks, .. } => {
            let Some(stage) = pick_stage() else { return false };
            let Some(d) = masks::raster::rank_around(ranks, q, PICK_RADIUS) else { return false };
            *band = picked(band, stage, d);
            match stage {
                Pick::Near => PICK.store(2, Ordering::Relaxed),
                Pick::Far => {
                    end_pick();
                }
            }
            true
        }
        RasterSource::Depth { toggled, .. } => toggle_segment(raster, toggled, q),
        _ => false,
    }
}

/// What the photo shows of a depth part: the depth map or the slice with its range (nearness map name, range and view)
/// when "Bereich" is chosen and a view is on.
pub fn shown_view(ctx: &egui::Context, source: &RasterSource) -> Option<(String, DepthBand, View)> {
    match source {
        RasterSource::Depth { band: Some(b), ranks, .. } if view(ctx) != View::Off && !ranks.is_empty() => Some((ranks.clone(), *b, view(ctx))),
        _ => None,
    }
}

/// Toggle the segment under the normalised point `q` (mask space) of the segment map `id`: a segment the classes leave
/// out comes in, one they take goes out (a second click takes it back). `false`: no segment there (map missing).
pub fn toggle_segment(id: &str, toggled: &mut Vec<u16>, q: [f32; 2]) -> bool {
    let Some(map) = masks::raster::resolve_depth(id) else { return false };
    let x = ((q[0] * map.width as f32) as u32).min(map.width - 1);
    let y = ((q[1] * map.height as f32) as u32).min(map.height - 1);
    let Some((_, n)) = masks::raster::split_label(map.data[(y * map.width + x) as usize]) else { return false };
    if let Some(i) = toggled.iter().position(|t| *t == n) {
        toggled.remove(i);
    } else if toggled.len() < masks::raster::TOGGLED_MAX {
        toggled.push(n);
    } else {
        return false;
    }
    true
}

/// Settings of a depth or sky part: state line, depth classes (near, middle, far) and clicked segments or soft edge,
/// quality, compute again.
pub fn controls(ui: &mut Ui, part: &mut Mask, path: &Path) -> Option<crate::subject_ui::Request> {
    let Some(Mask::Raster { raster, source, feather, edge, .. }) = crate::subject_ui::first_raster(part) else { return None };
    let what = what_of(source)?;
    let ok = masks::raster::present(raster, source);
    let state = if running(path, what) {
        crate::tr("Wird berechnet …").to_string()
    } else if raster.is_empty() || !ok {
        let model = match source {
            RasterSource::Depth { model, .. } => model.as_str(),
            _ => STANDARD,
        };
        let lacking = missing(what, model, path);
        if !lacking.is_empty() {
            crate::trf!("Auswahl fehlt – Modul {m} nicht geladen", m = crate::module_ask::names(&lacking))
        } else if raster.is_empty() {
            crate::tr("Auswahl steht aus").to_string()
        } else {
            crate::tr("Auswahl fehlt in der Bibliothek").to_string()
        }
    } else if what == What::Depth {
        match used_of(path, raster) {
            Some("embedded") => crate::tr("Tiefe aus dem Foto (gemessen)").to_string(),
            Some(_) => crate::tr("Tiefe geschätzt").to_string(),
            None => crate::tr("Tiefe berechnet").to_string(),
        }
    } else if let What::Class(g) = what {
        crate::trf!("{g} erkannt (Szenenklassen)", g = crate::tr(class_name(g)))
    } else {
        crate::tr("Himmel berechnet").to_string()
    };
    lr::note(ui, &state);
    let mut request = None;
    if let RasterSource::Depth { ranks, band, .. } = source {
        // "Segmente" (whole segments by depth class) or "Bereich" (a continuous range of depths per pixel)
        let mut ranged = band.is_some();
        if lr::labeled_segmented(ui, "Auswahl", &mut ranged, &[(false, "Segmente"), (true, "Bereich")], lr::SegRow::DEFAULT) {
            *band = ranged.then(masks::DepthBand::default);
            if ranged && ranks.is_empty() {
                // a depth part made before the range: computed again once, with its nearness map (the segments stay
                // until then)
                retry(path);
            }
        }
        if let Some(b) = band.as_mut() {
            if ranks.is_empty() || masks::raster::resolve_depth(ranks).is_none() {
                lr::note(ui, crate::tr("Tiefenkarte wird berechnet …"));
            }
            depth_band_ui::bar(ui, b, ranks);
            PICK_DRAWN.store(ui.ctx().cumulative_pass_nr().max(1), Ordering::Relaxed);
            // view on the photo (off, slice, map) and the pipette in one row, as the colour band's tabs and pipette
            let (row, _) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), 24.0), egui::Sense::hover());
            let pip_w = 28.0;
            let seg = egui::Rect::from_min_max(row.min + egui::vec2(lr::TEXT_INSET, 0.0), egui::pos2(row.right() - pip_w - 6.0, row.bottom()));
            let mut v = view(ui.ctx());
            ui.scope_builder(egui::UiBuilder::new().max_rect(seg), |ui| {
                let tips = ["Ohne Anzeige im Foto", "Das Foto außerhalb des Bereichs abgedunkelt", "Tiefe im Foto als Graustufen (hell = nah), der gewählte Bereich farbig"];
                if lr::segmented_full_with_tips(ui, &mut v, &[(View::Off, "Aus"), (View::Slice, "Scheibe"), (View::Map, "Karte")], &tips) {
                    set_view(ui.ctx(), v);
                }
            });
            let pip = egui::Rect::from_min_size(egui::pos2(row.right() - pip_w, row.top()), egui::vec2(pip_w, 24.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(pip));
            if lr::icon_button_sized(&mut child, lr::Icon::Picker, pick_stage().is_some(), &crate::tr("Nah und Fern im Foto wählen"), pip.size(), 15.0) {
                if pick_stage().is_some() {
                    end_pick();
                } else {
                    PICK.store(1, Ordering::Relaxed);
                }
            }
            ui.horizontal(|ui| {
                ui.add_space(lr::TEXT_INSET);
                lr::switch_label(ui, &mut b.invert, "Umkehren");
            });
        }
    }
    if let RasterSource::Depth { classes, toggled, band: None, .. } = source {
        // whole segments by depth class (several at once); a click on a tile switches it
        let w = lr::visible_width(ui) - lr::TEXT_INSET;
        let gap = ui.spacing().item_spacing.x;
        let bw = ((w - 2.0 * gap) / 3.0).floor();
        ui.horizontal(|ui| {
            ui.add_space(lr::TEXT_INSET);
            for (c, label, tip) in [
                (DepthClass::Near, "Vorne", "Ganze Segmente, deren mittlere Tiefe im nächsten Drittel des Fotos liegt"),
                (DepthClass::Middle, "Mitte", "Ganze Segmente, deren mittlere Tiefe im mittleren Drittel des Fotos liegt"),
                (DepthClass::Far, "Hinten", "Ganze Segmente, deren mittlere Tiefe im fernsten Drittel des Fotos liegt"),
            ] {
                let on = classes.contains(&c);
                let r = ui.add_sized([bw, 24.0], egui::Button::new(crate::tr(label)).selected(on));
                lr::hover_tip(ui, &r, crate::tr(tip));
                if r.clicked() {
                    if on {
                        classes.retain(|x| *x != c);
                    } else {
                        classes.push(c);
                        classes.sort_by_key(|x| *x as u8);
                    }
                }
            }
        });
        segment_clicks(ui, toggled);
    }
    if let RasterSource::Depth { model, toggled, .. } = source {
        let mut pct = *feather * 100.0;
        if lr::slider_plain_f32(ui, "Weiche Kante (%)", &mut pct, 0.0..=5.0, NEW_FEATHER * 100.0, 0.05) {
            *feather = (pct / 100.0).clamp(0.0, 0.25);
        }
        let mut pct = *edge * 100.0;
        let max = masks::EDGE_MAX * 100.0;
        if lr::slider_plain_f32(ui, "Kante (%)", &mut pct, -max..=max, 0.0, 0.05) {
            *edge = (pct / 100.0).clamp(-masks::EDGE_MAX, masks::EDGE_MAX);
        }
        // quality: the optional non-commercial module only when loaded and confirmed
        let better = better_depth_available();
        let mut base = *model == library::module::DEPTH_BASE.id;
        ui.horizontal(|ui| {
            ui.add_space(lr::TEXT_INSET);
            ui.label(crate::tr("Qualität"));
            let a = ui.add(egui::Button::new(crate::tr("Standard")).selected(!base));
            lr::hover_tip(ui, &a, crate::tr("Tiefenbild aus dem Foto, sonst geschätzt mit Depth Anything V2 Small (Apache-2.0)"));
            let b = ui.add_enabled(better, egui::Button::new(crate::tr("Genauer")).selected(base));
            lr::hover_tip(ui, &b, crate::tr(if better {
                "Geschätzt mit Depth Anything V2 Base: feinere Kanten, etwa viermal langsamer; nur für nicht-kommerzielle Nutzung"
            } else {
                "Braucht das Modul „Tiefe genauer“ (Einstellungen → Module; nur nicht-kommerziell)"
            }));
            // the segments stay until the new ones are there (cancel, nothing: back to the former quality)
            let next = if a.clicked() && base {
                Some(STANDARD)
            } else if b.clicked() && !base {
                Some(library::module::DEPTH_BASE.id)
            } else {
                None
            };
            if let Some(next) = next {
                base = next != STANDARD;
                if !raster.is_empty() && !busy() {
                    redo(path, What::Depth, raster, Some(model));
                    request = Some(crate::subject_ui::Request::Scene(What::Depth, next.to_string()));
                } else {
                    // computed later (another computation runs): the former segments no longer fit the rule
                    raster.clear();
                    toggled.clear();
                }
                *model = next.into();
            }
        });
        if raster.is_empty() {
            retry(path);
        }
    } else {
        let mut pct = *feather * 100.0;
        if lr::slider_plain_f32(ui, "Weiche Kante (%)", &mut pct, 0.0..=5.0, 0.2, 0.05) {
            *feather = (pct / 100.0).clamp(0.0, 0.25);
        }
        // edge shift of the sky selection (as for subject and people; double-click: 0)
        let mut pct = *edge * 100.0;
        let max = masks::EDGE_MAX * 100.0;
        if lr::slider_plain_f32(ui, "Kante (%)", &mut pct, -max..=max, 0.0, 0.05) {
            *edge = (pct / 100.0).clamp(-masks::EDGE_MAX, masks::EDGE_MAX);
        }
    }
    // a missing module does not lock the button: the click asks to load it (masks panel)
    let possible = !busy();
    let model = match source {
        RasterSource::Depth { model, .. } => model.clone(),
        _ => STANDARD.into(),
    };
    let lacking = missing(what, &model, path);
    ui.horizontal(|ui| {
        ui.add_space(lr::TEXT_INSET);
        let r = ui.add_enabled_ui(possible, |ui| crate::lr::secondary_button(ui, None, "Neu berechnen")).inner;
        let tip = if lacking.is_empty() { crate::tr("Auswahl neu berechnen (z. B. nach einer geänderten Objektivkorrektur)").to_string() } else { crate::module_ask::tip(&lacking) };
        lr::hover_tip(ui, &r, &tip);
        if r.clicked() {
            // the selection (and clicked segments) stay until the new one is there; cancel or nothing found: unchanged
            let model = match source {
                RasterSource::Depth { model, .. } => Some(model.clone()),
                _ => None,
            };
            redo(path, what, raster, model.as_ref());
            retry(path);
            request = Some(crate::subject_ui::Request::Scene(what, model.unwrap_or_else(|| STANDARD.into())));
        }
    });
    request
}

/// Clicked segments: how many, and back to the classes alone (fixed place, locked without clicks).
fn segment_clicks(ui: &mut Ui, toggled: &mut Vec<u16>) {
    ui.horizontal(|ui| {
        ui.add_space(lr::TEXT_INSET);
        let shown = segments_shown(ui.ctx());
        let s = ui.add(egui::Button::new(crate::tr("Segmente zeigen")).selected(shown));
        lr::hover_tip(ui, &s, crate::tr("Grenzen der Segmente im Bild zeigen; ein Klick ins Bild nimmt ein Segment dazu oder heraus"));
        if s.clicked() {
            ui.ctx().data_mut(|d| d.insert_temp(session_key(), !shown));
        }
        let n = toggled.len();
        let r = ui.add_enabled_ui(n > 0, |ui| crate::lr::secondary_button(ui, None, &crate::trf!("Klicks zurücksetzen ({n})", n = n))).inner;
        lr::hover_tip(ui, &r, crate::tr("Angeklickte Segmente vergessen: nur die gewählten Bereiche zählen"));
        if r.clicked() {
            toggled.clear();
        }
    });
}

#[cfg(test)]
mod tests {
    /// Every scene class group can be stored in a mask leaf and comes back as the same group.
    #[test]
    fn scene_class_leaves_round_trip() {
        for g in Group::ALL {
            assert!(masks::raster::SCENE_PARTS.contains(&g.key()), "{g:?}");
            let Mask::Raster { source, .. } = class_leaf(g) else { panic!() };
            assert_eq!(what_of(&source), Some(What::Class(g)));
        }
        let Mask::Raster { source, .. } = sky_leaf() else { panic!() };
        assert_eq!(what_of(&source), Some(What::Sky));
        assert_eq!(modules(What::Class(Group::Water), STANDARD, Path::new("a.jpg")).iter().map(|d| d.id).collect::<Vec<_>>(), vec!["scene-classes"]);
    }

    use super::*;

    /// Two pipette clicks set "Nah" and "Fern" in whatever order they come; the core keeps a width and the soft
    /// transitions and `invert` stay.
    #[test]
    fn pipette_clicks_set_near_then_far_in_order() {
        let b = DepthBand { near: 0.0, far: 0.33, soft_near: 0.05, soft_far: 0.1, invert: true };
        // first click: near; the far border follows only when it would come before
        let one = picked(&b, Pick::Near, 0.2);
        assert_eq!((one.near, one.far), (0.2, 0.33));
        let one = picked(&b, Pick::Near, 0.6);
        assert_eq!(one.near, 0.6);
        assert!((one.far - 0.61).abs() < 1e-6, "{one:?}");
        // second click: far, put in order against the first
        let two = picked(&one, Pick::Far, 0.9);
        assert_eq!((two.near, two.far), (0.6, 0.9));
        let two = picked(&one, Pick::Far, 0.3);
        assert_eq!((two.near, two.far), (0.3, 0.6));
        assert_eq!((two.soft_near, two.soft_far, two.invert), (0.05, 0.1, true));
        // the same depth twice: a core of the least width, inside 0…1
        let same = picked(&picked(&b, Pick::Near, 1.0), Pick::Far, 1.0);
        assert!(same.valid() && same.far - same.near >= depth_band_ui::MIN_CORE - 1e-6, "{same:?}");
    }

    /// A failed computation is shown as a failure with "Erneut versuchen" (the fresh layer comes back with it); a
    /// photo without a depth map and without the module asks for the module instead and keeps its pending leaf.
    #[test]
    fn a_failure_is_reported_with_a_retry_and_a_missing_module_is_asked_for() {
        let path = PathBuf::from("/private/tmp/graineo-depth-test/fail.X3F");
        let finish = |r: Result<Out, String>| {
            *JOB.lock().unwrap() = Some(Job { path: path.clone(), what: What::Depth, model: STANDARD.into(), result: Some(r) });
        };
        let mut local = None;
        new_layer(&mut local, What::Depth);
        finish(Err("Bild nicht lesbar".into()));
        assert_eq!(update(&mut local, &path), None);
        assert!(local.is_none(), "the fresh layer goes");
        let f = crate::subject_ui::failure(&path).expect("failure shown");
        assert_eq!(f.retry, crate::subject_ui::Request::Scene(What::Depth, STANDARD.into()));
        assert_eq!(f.removed.len(), 1);
        assert_eq!(crate::subject_ui::put_back(&mut local, f.removed), Some(0), "back with the retry");
        crate::subject_ui::forget_failure(None);
        // no depth map and no module: no failure, the leaf waits for the module
        finish(Err(NO_MODULE.into()));
        update(&mut local, &path);
        assert!(crate::subject_ui::failure(&path).is_none());
        assert_eq!(local.as_ref().map(|d| d.layers.len()), Some(1));
        assert_eq!(take_module_needed(&path), Some(crate::subject_ui::Request::Scene(What::Depth, STANDARD.into())));
        assert_eq!(take_module_needed(&path), None, "asked once");
    }

    /// "Bereich": a click sets the range around the depth there; without a range a click toggles the segment. A
    /// finished computation brings the nearness map into the leaf.
    #[test]
    fn a_range_takes_the_depth_under_a_click() {
        let mut local = None;
        new_layer(&mut local, What::Depth);
        let segs = masks::raster::remember_depth(Arc::new(DepthData { width: 4, height: 1, data: (0..4).map(|i| masks::raster::segment_label(DepthClass::Near, i)).collect() }));
        let ranks = masks::raster::remember_depth(Arc::new(DepthData { width: 4, height: 1, data: vec![0, 20000, 45000, 65535] }));
        fill(&mut local, What::Depth, Some(STANDARD), &segs, &ranks, &[]);
        let l = &mut local.as_mut().unwrap().layers[0];
        let Mask::Raster { raster, source, .. } = &mut l.mask else { panic!() };
        assert!(matches!(source, RasterSource::Depth { ranks: r, .. } if *r == ranks));
        assert!(click(raster, source, [0.1, 0.5]));
        assert!(matches!(source, RasterSource::Depth { toggled, band: None, .. } if toggled == &[0]));
        if let RasterSource::Depth { band, .. } = source {
            *band = Some(masks::DepthBand { invert: true, ..Default::default() });
        }
        // without the pipette a click leaves the range alone
        assert!(!click(raster, source, [0.6, 0.5]));
        // with it: the first click sets "Nah", the second "Fern", then it ends
        PICK.store(1, Ordering::Relaxed);
        assert!(click(raster, source, [0.6, 0.5]));
        assert_eq!(pick_stage(), Some(Pick::Far));
        assert!(click(raster, source, [0.9, 0.5]));
        assert_eq!(pick_stage(), None);
        let RasterSource::Depth { band: Some(b), .. } = source else { panic!() };
        // the sample is the median of the 5x5 window (here the whole 4-pixel row), so both clicks read the same depth: the least core
        assert!(b.invert && (b.near - 45000.0 / 65535.0).abs() < 1e-4 && (b.far - b.near - depth_band_ui::MIN_CORE).abs() < 1e-4, "{b:?}");
        assert!(local.as_ref().unwrap().validate().is_ok());
        // a stored range survives saving and loading; older leaves without one read unchanged
        let d = local.as_ref().unwrap();
        assert_eq!(&Document::from_json(&d.to_json().unwrap()).unwrap(), d);
    }

    #[test]
    fn new_layers_are_pending_and_version_4() {
        let mut local = None;
        assert!(new_layer(&mut local, What::Depth));
        assert!(new_layer(&mut local, What::Sky));
        let d = local.as_ref().unwrap();
        assert_eq!(d.version, 4);
        d.validate().unwrap();
        assert!(d.layers.iter().all(|l| handles(&l.mask)));
        assert!(masks::raster::missing(d) == 2);
    }

    #[test]
    fn a_finished_depth_fills_only_leaves_of_its_rule() {
        let mut local = None;
        new_layer(&mut local, What::Depth);
        new_layer(&mut local, What::Depth);
        if let Some(Mask::Raster { source: RasterSource::Depth { model, .. }, .. }) = local.as_mut().map(|d| &mut d.layers[1].mask) {
            *model = library::module::DEPTH_BASE.id.into();
        }
        let data = Arc::new(DepthData { width: 4, height: 2, data: (0..8).map(|i| masks::raster::segment_label(DepthClass::of_rank(i * 8000), i)).collect() });
        let id = masks::raster::remember_depth(data);
        fill(&mut local, What::Depth, Some(STANDARD), &id, "", &[]);
        let ids = masks::raster::ids(local.as_ref().unwrap());
        assert_eq!(ids, vec![id.clone(), String::new()]);
        // a click toggles the segment under the point, a second click takes it back
        let mut toggled = Vec::new();
        assert!(toggle_segment(&id, &mut toggled, [0.9, 0.9]));
        assert_eq!(toggled, vec![7]);
        assert!(toggle_segment(&id, &mut toggled, [0.9, 0.9]));
        assert!(toggled.is_empty());
        assert!(!toggle_segment("", &mut toggled, [0.5, 0.5]));
        // sky leaves are left alone
        new_layer(&mut local, What::Sky);
        end_without_result(&mut local, What::Sky, &[]);
        assert_eq!(local.as_ref().unwrap().layers.len(), 2);
    }

    /// A computation that is cancelled, finds nothing or fails
    /// removes only a new, unchanged layer. A pasted or edited pending layer keeps its settings; a layer computed
    /// again keeps its raster, its clicked segments and its quality; a result replaces it.
    #[test]
    fn ending_without_a_result_keeps_what_the_user_made() {
        let path = Path::new("/x/ending-without-result.jpg");
        let old = masks::raster::remember_depth(Arc::new(DepthData { width: 2, height: 1, data: vec![masks::raster::segment_label(DepthClass::Near, 0), masks::raster::segment_label(DepthClass::Far, 1)] }));
        let mut local = None;
        // 0: fresh pending depth, 1: pasted sky with corrections, 2: computed depth with a name, 3: fresh pending sky
        new_layer(&mut local, What::Depth);
        new_layer(&mut local, What::Sky);
        new_layer(&mut local, What::Depth);
        new_layer(&mut local, What::Sky);
        {
            let d = local.as_mut().unwrap();
            d.layers[1].adjustments.exposure = -1.0;
            d.layers[2].name = Some("Hintergrund".into());
            d.layers[2].amount = 0.8;
            d.layers[2].adjustments.exposure = -0.5;
            if let Mask::Raster { raster, source: RasterSource::Depth { toggled, .. }, .. } = &mut d.layers[2].mask {
                *raster = old.clone();
                toggled.push(1);
            }
        }
        // "Genauer", then cancelled: unchanged, quality back
        let base = library::module::DEPTH_BASE.id.to_string();
        redo(path, What::Depth, &old, Some(&STANDARD.to_string()));
        if let Mask::Raster { source: RasterSource::Depth { model, .. }, .. } = &mut local.as_mut().unwrap().layers[2].mask {
            *model = base.clone();
        }
        end_without_result(&mut local, What::Depth, &take_redo(path, What::Depth));
        let d = local.as_ref().unwrap();
        assert_eq!(d.layers.len(), 3, "only the fresh depth layer went");
        assert!(matches!(&d.layers[1].mask, Mask::Raster { raster, source: RasterSource::Depth { model, toggled, .. }, .. } if *raster == old && model == STANDARD && toggled == &[1]));
        assert_eq!(d.layers[1].name.as_deref(), Some("Hintergrund"));
        // no sky found: the pasted sky with corrections stays (no effect), the fresh one goes
        end_without_result(&mut local, What::Sky, &[]);
        let d = local.as_ref().unwrap();
        assert_eq!(d.layers.len(), 2);
        assert_eq!(d.layers[0].adjustments.exposure, -1.0);
        // computed again with a result: replaced, clicked segments of the former map forgotten
        redo(path, What::Depth, &old, Some(&STANDARD.to_string()));
        let new = masks::raster::remember_depth(Arc::new(DepthData { width: 2, height: 1, data: vec![masks::raster::segment_label(DepthClass::Far, 0); 2] }));
        fill(&mut local, What::Depth, Some(STANDARD), &new, "", &take_redo(path, What::Depth));
        assert!(matches!(&local.as_ref().unwrap().layers[1].mask, Mask::Raster { raster, source: RasterSource::Depth { toggled, .. }, .. } if *raster == new && toggled.is_empty()));
        assert!(take_redo(path, What::Depth).is_empty());
    }
}

/// German name of a scene class group (translated where shown).
pub fn class_name(g: Group) -> &'static str {
    match g {
        Group::Vegetation => "Vegetation",
        Group::Water => "Wasser",
        Group::Mountains => "Berge & Fels",
        Group::GroundNatural => "Boden natürlich",
        Group::GroundBuilt => "Boden gebaut",
        Group::Buildings => "Gebäude",
        Group::Vehicles => "Fahrzeuge",
        Group::Clothing => "Kleidung",
    }
}

/// "model kept" or "model loaded in … s" since the count `before` of [`segment::model_cache::loads`] (logs).
pub fn model_load_note(before: (u64, u64)) -> String {
    let now = segment::model_cache::loads();
    if now.0 == before.0 { "model kept".into() } else { format!("model loaded in {:.2} s", (now.1 - before.1) as f32 / 1000.0) }
}
