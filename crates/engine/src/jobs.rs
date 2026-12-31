//! Background work. Each task runs on a kept worker thread of its lane ([`crate::threads`]) and reports its
//! result back via a channel; the UI is repainted afterwards.
//!
//! Where jobs wait for each other: at the gates of `pools::gate` (visible before soon before idle; a newer waiter
//! with the same key supersedes an older one). Whether a job or its result still counts, four things decide:
//! - `generation` ([`crate::live::Generation`] of `App::open_generation`): the image changed – the job is dropped;
//! - [`EditStamp`] (`App::edit_generation`): the settings of the shown photo changed – crop and whole image compute
//!   nothing more and are not shown;
//! - `cancel` ([`crate::live::Cancel`]; preloading, Sigma base): checked inside the computation itself, so it can
//!   stop half-way; `latest` ([`crate::live::Latest`]): a newer job of the same series supersedes it;
//! - `epoch` and [`Origin`]: the list was rebuilt – indices are mapped, results of another photo dropped.
//!
//! Every job the app waits for sends an end message when it is superseded, outdated or crashes
//! ([`terminal_result`]), so that no waiting state stays set.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// "Abbrechen" next to the export progress: the export stops before the next photo (the one being written is finished).
pub static EXPORT_CANCEL: AtomicBool = AtomicBool::new(false);
/// "Pausieren" of the export queue (owner: the app's `export_queue`): the running export holds before its next photo
/// until it is resumed or cancelled (the photo being written is finished first).
pub static EXPORT_PAUSE: AtomicBool = AtomicBool::new(false);

/// Called by an export before each photo: waits while the export is paused; returns at once when it is cancelled.
pub fn export_hold_while_paused() {
    while EXPORT_PAUSE.load(Ordering::SeqCst) && !EXPORT_CANCEL.load(Ordering::SeqCst) {
        sysdirs::thread::sleep(std::time::Duration::from_millis(100));
    }
}
/// Previews re-rendered after a multi-selection edit (measurements, load tests).
pub static THUMBS_RENDERED: AtomicU64 = AtomicU64::new(0);
use std::sync::{Arc, Mutex};

use develop::export::{Engine, Format};
use develop::session::Preview;
use develop::{Session, Settings, View};
use crate::picture::Refused;
use crate::text::Text;
use crate::docs::{Doc, Loaded, OpenedDoc, Origin, Previews};

/// Longest edge of the preview in pixels.
pub const PREVIEW_EDGE: usize = develop::detail_stats::MEASURE_EDGE;
const HISTOGRAM_BINS: usize = 256;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactTarget { Paper, Recipes, Presets }

#[derive(serde::Serialize, serde::Deserialize)]
pub enum Job {
    ExportLut { settings:develop::film::FilmSettings,name:String,path:PathBuf },
    /// LUT of the look chosen for a RAW photo (33³, the table of the development)
    ExportLookLut { id: crate::DocId, settings: Settings, name: String, path: PathBuf },
    /// HDR preview map of a fresh 8-bit preview (`hdr_output_ui::Preview`)
    HdrPreview {
        index: usize,
        id: crate::DocId,
        settings: Settings,
        w: usize,
        h: usize,
        #[serde(with = "crate::frame::bulk")]
        rgb: Vec<u8>,
        glow: [[u8; 4]; 3],
    },
    /// New pixels of the open merged photo `id` (delivered to the engine for the result `source`, see
    /// [`rawdev::merged::deliver`]): the new document, opened like the photo ([`crate::raw_open::merged_document`]); answer
    /// [`JobResult::MergeBuilt`].
    MergePixels { id: crate::DocId, source: rawdev::merged::MergedSource, preview: bool, full: bool, meta: rawdev::merged::Meta, path: PathBuf, settings: Settings },
    /// Frame `i` of the merged photo `id` as shot, developed with its settings (held in the tool's list,
    /// [`crate::hdr_frames::render_peek`]); answer [`JobResult::MergePeek`].
    MergePeek { id: crate::DocId, base_key: String, n: usize, i: usize, settings: Settings, settings_hash: u64 },
    /// One frame of the focus stack `id` (its result `key`) as a small picture lying on the result, developed with the
    /// photo's settings ([`rawdev::focus_frames::developed`]); `edge` = its longest edge, `ahead` = nobody looks at it
    /// yet. Answer [`JobResult::StackFrame`].
    StackFrame { id: crate::DocId, key: String, i: usize, edge: usize, settings: Settings, settings_hash: u64, ahead: bool },
    /// Watch the stack that document `id` stands for while it is merged ([`rawdev::focus_build`]). `after`: what is
    /// shown already. Answer [`JobResult::StackBuild`].
    StackBuild { id: crate::DocId, after: Option<(u64, usize)>, settings: Settings, settings_hash: u64 },
    /// Every frame of the merged photo `id` at full resolution for `region` (zoomed in, rendered ahead,
    /// [`crate::hdr_frames::render_peek_detail`]); answers [`JobResult::MergePeekDetail`] per frame and at the end.
    MergePeekDetail { id: crate::DocId, base_key: String, n: usize, region: [usize; 4], settings: Settings, ticket: crate::live::Latest, held: crate::live::Choice },
    /// Start the neural denoising of this photo in the background (nothing when it is done, running or not wanted)
    AiDenoise { id: crate::DocId, settings: Settings },
    /// Pictures of the frames of merge `base_key` (thumbnails, or the crops of one area), [`crate::hdr_frames::frame_pictures`]
    MergeFrames { id: crate::DocId, base_key: String, n: usize, crop: Option<[usize; 4]> },
    /// Which frame each place of the merge `base_key` of document `id` comes from ([`crate::hdr_frames::origin`])
    MergeOrigin { id: crate::DocId, base_key: String },
    /// The depth of the focus stack `key` as it is looked at ([`rawdev::focus_merged::calm_depth`]); answer
    /// [`JobResult::StackDepth`].
    StackDepth { key: String },
    /// State of merge `file` for the HDR tool (`hdr_paint::MergeStatus`): its job, the cache, the stored recipe, the
    /// motion plane of `base_key` when `motion`
    MergeStatus { file: i64, key: String, base_key: String, motion: bool, depth: bool, revision: u64 },
    /// Values of the automatic tone of a merged photo (`hdr_auto`) for result `key`, from the engine's document
    MergeAutoTone { id: crate::DocId, file: i64, key: String, settings: Settings, strength: f32 },
    ScanBounds { key: u64, image: i64, path: PathBuf, id: crate::DocId, settings: Settings },
    ToneCurve { settings: develop::film::FilmSettings, key: String },
    FilmProbe { settings: develop::film::FilmSettings, key: u64 },
    /// `generation` is incremented on the next image change; outdated loads abort.
    /// `copy`: the entry's virtual copy (its own Lightroom start values, [`crate::raw_open::resolve_lr_start`])
    Open { index: usize, path: PathBuf, settings: Settings, copy: Option<String>, generation: crate::live::Generation },
    /// Prepare the neighbouring image (aborted as soon as `cancel` is set)
    Prefetch { index: usize, path: PathBuf, settings: Settings, copy: Option<String>, cancel: crate::live::Cancel },
    /// `own_key`: [`Settings::own_key`] the previews are asked for (kept on failure, see `PrepareFailed`)
    Prepare { index: usize, id: crate::DocId, settings: Settings, own_key: develop::OwnKey },
    /// `before`: before view (default settings) instead of the current development
    /// `full_size`: size of the whole photo (the frame the display takes the render through)
    /// `zones`: also the zone histogram and map of the tone equalizer graph (answer [`JobResult::ZoneHistogram`]);
    /// `hues`: the hue histogram of the colour mixer band (answer [`JobResult::HueHistogram`]) – both asked by the
    /// interface when sending (panel shown, histogram missing)
    /// `live_thumb`: a slider is being dragged, the result brings the live thumbnail along (`DisplayRender::thumb`)
    Render { index: usize, id: crate::DocId, stand: u64, settings: Settings, before: bool, full_size: [usize; 2], zones: bool, hues: crate::hue_hist::Want, live_thumb: bool },
    /// Preview (`region: None`) or crop at full resolution with preserved gamut for display (photo texture, see
    /// `photo_display.rs`)
    RenderWide { index: usize, id: crate::DocId, settings: Settings, region: Option<[usize; 4]> },
    /// Sigma preview with preserved gamut for display (photo texture), from the same preview as [`Job::Render`]
    RenderWideSigma { index: usize, id: crate::DocId, settings: Settings },
    /// Reference picture of ⇧R: the camera JPEG embedded in a RAW; for the camera JPEG of a RAW+JPEG pair
    /// (`pair_raw`: the RAW's path and preview key) the RAW's picture from the preview cache
    CameraJpeg { index: usize, path: PathBuf, pair_raw: Option<(PathBuf, u64)> },
    /// Compute Sigma's exact base (≈ 3 s, without locking the session)
    /// `prefetch`: compute ahead for the next image
    /// `session = None`: start immediately on image change (in parallel with opening) – the result
    /// arrives as [`JobResult::SppCounts`] and is installed later with [`Job::SppInstall`].
    /// `only`: a part of the base (x, y, width, height), computed on its own (`develop::spp::window_key`, weak computers
    /// zoomed in, `detail_plan::stage_extent`) and kept in the session beside the whole base; the result is
    /// [`JobResult::SppWindow`]
    Spp { index: usize, path: PathBuf, id: Option<crate::DocId>, mode: develop::SppKey, cancel: crate::live::Cancel, prefetch: bool, only: Option<[usize; 4]> },
    SppInstall { index: usize, id: crate::DocId, mode: develop::SppKey, counts: develop::Linear, seconds: f32 },
    /// Crop at full resolution: x, y, width, height in image pixels
    /// `generation`/`current` as with `Open`: after an image change the job is dropped; `edit`: after a settings change
    /// it computes nothing more (answer `RegionFailed { superseded: true }`)
    /// Non-Sigma RAW: `session = None`, computed from `foreign`
    /// `part`: only this part of the detail stage of another format (x, y, w, h; the view's planner on a weak computer,
    /// `rawdev::RawDoc::render_region_in`); `None`: the whole stage
    RenderRegion { index: usize, id: crate::DocId, settings: Settings, region: [usize; 4], factor: usize, generation: crate::live::Generation, edit: EditStamp, part: Option<[usize; 4]> },
    /// Whole image at full resolution for the zoomed view: rendered once per settings state, then the view draws
    /// every zoom and pan from it. Same path as the export (`render_full`). `edit`: the settings state it was sent
    /// for – once the settings changed it is dropped (`FullFailed { outdated: true }`), before or after computing;
    /// `generation`/`current` as with `RenderRegion`.
    RenderFull { index: usize, id: crate::DocId, settings: Settings, generation: crate::live::Generation, edit: EditStamp },
    /// Zoomed view with preserved gamut (see `photo_display.rs`): the whole image (`region: None`, like
    /// [`Job::RenderFull`]) or a crop (like [`Job::RenderRegion`] at 100 %), uploaded as photo textures. Where there
    /// is no wide output (film, monochrome, Classic, a crop with local adjustments) it runs as the plain job and
    /// answers like it. `edit`, `generation`/`current` as with the plain jobs (outdated: dropped before or after
    /// computing).
    RenderDetailWide { index: usize, id: crate::DocId, settings: Settings, region: Option<[usize; 4]>, generation: crate::live::Generation, edit: EditStamp, part: Option<[usize; 4]> },
    /// the zoomed view below 50 % on a weak computer: the large JPEG at half resolution (`detail_plan::Request::Half`,
    /// `rawdev::RawDoc::render_half`); answers like a crop (`HalfRendered`, else `RegionFailed`)
    RenderHalf { index: usize, id: crate::DocId, settings: Settings, generation: crate::live::Generation, edit: EditStamp },
    /// Prepare the full resolution of a non-Sigma RAW in the background (after a dwell, so that zooming is sharp at
    /// once); dropped when the image changes.
    PrepareFull { index: usize, id: crate::DocId, settings: Settings, generation: crate::live::Generation },
    /// per image: file, settings, library image ID (keywords), rating
    /// `gain_map`: pass the HDR gain map of the originals (iPhone etc.) on to JPEGs where the geometry fits
    Export { items: Vec<(PathBuf, Settings, i64, crate::meta::Meta)>, format: Format, engine: Engine, dir: PathBuf, gain_map: bool, allow_missing_profiles: bool, as_print: bool, color_space: graineo_color::Space, options: develop::export::Options, names: crate::export_names::JobNames },
    /// Export "Original": the files unchanged, verified copies (path, image ID, image ID of the stacked camera JPEG
    /// to take along); `sidecars`: an XMP next to each copy
    ExportOriginal { items: Vec<(PathBuf, i64, Option<i64>)>, dir: PathBuf, sidecars: bool, names: crate::export_names::JobNames },
    /// Metering area statistics on the raw data (rectangle in the active image area)
    Stats { index: usize, id: crate::DocId, rect: [usize; 4] },
    /// Automatic setting `a` of the auto row on the open photo (`hist_block::auto_open`), measured on its previews;
    /// `out_hist`: histogram of the photo as shown (tone curve). Answer [`JobResult::Auto`] with the settings it was
    /// sent with.
    /// Scene image of the colour chart dialog (`chart_ui::scene`); answer [`JobResult::ChartScene`].
    ChartScene { index: usize, image: i64, id: crate::DocId, settings: Settings },
    Auto { index: usize, id: crate::DocId, task: crate::auto::AutoTask, full_size: [usize; 2], out_hist: Option<[Vec<u32>; 3]>, settings: Settings },
    /// Release the large data of a loaded photo that is no longer shown (photo change into the cache, memory
    /// pressure): full resolution of other formats, Sigma's base and working images. No answer.
    /// Skipped when the photo is shown again by then (`shown`).
    /// `forget`: the photo's `Loaded` is dropped, the job removes its register entry afterwards.
    Release { id: crate::DocId, shown: crate::live::Shown, forget: bool },
    /// Write the three layers as linear 16-bit TIFFs
    ExportLayers { id: crate::DocId, dir: PathBuf, flat_field: bool },
    /// Preview of a preset on hover (for the navigator, downscaled). `supersede`: a newer hover preview of the same
    /// photo replaces this one while it waits (pointer moving over the film list: only the newest is computed, the
    /// others answer [`JobResult::HoverSuperseded`]); `false` for previews every one of which is wanted (compare panes,
    /// left side of the darkroom comparison).
    HoverRender { index: usize, id: crate::DocId, stand: u64, settings: Settings, supersede: bool },
    /// Read the CAMF block for the inspector
    Camf { index: usize, path: PathBuf },
    /// Small whole-image previews of the photo per film, Sigma colour mode or camera look ("Film & Look" tiles and the
    /// darkroom's film shelf, see `film_previews.rs`): one tile after the other, each sent at once; stops once
    /// `valid` != `key`. `background`: the quiet fill of tiles not visible yet (lane "back").
    FilmThumbs { index: usize, id: crate::DocId, settings: Settings, modes: Vec<String>, latest: crate::live::Latest, background: bool },
    /// Darkroom test strip: the same photo with several settings, one small image each
    Variants { index: usize, id: crate::DocId, list: Vec<(String, Settings)>, key: u64 },
    /// Darkroom contact sheet: the same photo with the settings of several rows, one
    /// larger image per cell; finished rows come back individually (progress)
    Contact { index: usize, id: crate::DocId, rows: Vec<(usize, Vec<(usize, Settings)>)>, key: u64, target: ContactTarget },
    /// Darkroom live markers: distribution of scene brightness in stops relative to middle grey
    SceneDistribution { index: usize, id: crate::DocId, settings: Settings, key: u64 },
    /// New previews after a multi-edit: develop each photo (image ID, file ID, path, settings)
    /// with crop and rotation; a newer job (`valid` ≠ `key`) supersedes this one
    /// `large`: also renew the large preview of photos on other drives (a few edited photos; not for thousands)
    /// The fifth field: the photo as it is opened already (on screen or preloaded) by graineo's own chain (RAW or
    /// finished image), rendered from the engine's document instead of opening the file again.
    /// `visible`: on screen right now, computed ahead of the quiet background work.
    Thumbnails { images: Vec<(i64, i64, PathBuf, Settings, Option<crate::DocId>)>, latest: crate::live::Latest, large: bool, visible: bool },
    /// A library preview (grid tile, large preview) read from the file as the library's generator makes it
    /// (embedded or fast preview, upright; `library::preview::load_upright`), for a generator without threads of its
    /// own (browser, [`crate::preview_maker`]). Answer [`JobResult::PreviewLoaded`].
    PreviewLoad { job: crate::preview_maker::Request },
    /// The header data (camera, lens, shooting data, capture time, size) of these files (path, format) for the
    /// photos of a viewed folder, read by the engine because the interface of the browser has no threads and no files
    /// ([`raw::header::read_header`]). Answer [`JobResult::Headers`] (one for the whole job).
    ReadHeaders { files: Vec<(PathBuf, String)> },
    /// White balance picker (W): measure one spot of the sensor preview of photo `id` at preview stand `stand`
    /// ([`crate::wb_probe::probe`]). Answer [`JobResult::WbProbe`].
    WbProbe { index: usize, id: crate::DocId, stand: u64, request: crate::wb_probe::Request },
    /// Straight edges of the developed preview of photo `id` in the frame `base` (snapping of the guide lines,
    /// `develop::upright::detect`). Answer [`JobResult::Edges`].
    Edges { index: usize, id: crate::DocId, base: develop::geometry::Frame },
    /// Compute the Fill Light map of the preview a render of `settings` starts from on photo `id` ahead, in the
    /// background ([`crate::fill_ahead`]). No answer.
    FillAhead { id: crate::DocId, settings: Settings },
    /// Where the RAW of photo `path` is clipped ([`crate::raw_clip`]); stops when `cancel` is set (another photo
    /// shown). Answer [`JobResult::RawClip`].
    RawClip { path: PathBuf, source: crate::raw_clip::Source, cancel: crate::live::Cancel },
    /// The films and papers of the film data the engine reads (`develop::film::read_catalog`): for an interface
    /// without film data of its own (the browser's). Answer [`JobResult::FilmCatalog`].
    FilmCatalog,
    /// The Sigma photo `path` once more with `settings` (the other binning size, before/after comparison,
    /// [`crate::binning_alt`]). Answer [`JobResult::AltOpened`] with `ticket`.
    OpenAlt { ticket: u64, path: PathBuf, settings: Settings },
    /// The automatic settings `autos` on photos that are not open (a selection): each photo loaded and measured with
    /// its own settings ([`auto_for_file`]), one after the other; stops before the next photo once `cancel` is set.
    /// Answers [`JobResult::AutoFile`] per photo (its position in `items`), then [`JobResult::AutoFilesEnd`].
    AutoFiles { autos: Vec<crate::auto::Auto>, items: Vec<(PathBuf, Settings)>, cancel: crate::live::Cancel },
}


/// Message for a damaged, partly rescued Sigma file (see `develop::damaged`), as a text for the interface.
pub fn damage_note(d: &develop::damaged::Damage) -> Text {
    let pct = |x: f64| ((x * 100.0).round() as i64).to_string();
    let mut parts = crate::text!("{a} % gerettet", a = pct(d.intact));
    if d.estimated > 0.0 {
        parts = parts.then(Text::Verbatim(", ".into())).then(crate::text!("{a} % aus den übrigen Schichten geschätzt", a = pct(d.estimated)));
    }
    if d.missing > 0.0 {
        parts = parts.then(Text::Verbatim(", ".into())).then(crate::text!("{a} % fehlen (grau)", a = pct(d.missing)));
    }
    crate::text!(
        "{head} – {parts}. Teile der Datei fehlen oder sind überschrieben, z. B. durch eine fehlerhafte Speicherkarte.",
        head = Text::of("Datei beschädigt"),
        parts = parts
    )
}

/// Message for a Sigma file whose RAW data is damaged (see [`x3f::Error::Damaged`]). Starts with
/// „Datei beschädigt“, so that [`is_damaged`] recognises it.
fn damaged_text(plane: usize, first_row: Option<usize>, rows: usize) -> String {
    // German source text: the message is kept (photo condition, log) and translated where it is shown (`tr_msg`)
    let detail = match first_row {
        Some(row) => crate::text!("Schicht {p} ab Zeile {r} von {n} unlesbar", p = plane + 1, r = row + 1, n = rows),
        None => crate::text!("Schicht {p} unvollständig", p = plane + 1),
    };
    crate::text!(
        "{head} ({detail}) – Teile der Datei fehlen oder sind überschrieben, z. B. durch eine fehlerhafte Speicherkarte. Gezeigt wird die Vorschau aus der Kamera.",
        head = crate::text::Text::of("Datei beschädigt"),
        detail = detail
    )
    .untranslated()
}

/// Start of the error of a photo whose file is not there, before its state ([`gone`]).
const GONE: &str = "original gone ";

/// The state (1 missing, 2 not connected) of the original that `error` of [`JobResult::OpenFailed`] speaks of; `None`:
/// the file is there and could not be read.
pub fn gone(error: &str) -> Option<u8> {
    error.strip_prefix(GONE)?.split_once(':')?.0.parse().ok()
}

/// Is `error` the message of a damaged Sigma file (also x3fuse-core's decoding errors of the exact base)?
pub fn is_damaged(error: &str) -> bool {
    error.starts_with("Datei beschädigt") || error.contains("invalid Huffman code") || error.contains("truncated entropy stream") || error.contains(raw::DAMAGED)
}

/// [`load`] for tests of other modules.
#[cfg(any(test, feature = "test-support"))]
pub fn test_load(path: &std::path::Path, settings: &Settings) -> Option<Doc> {
    load(&path.to_path_buf(), settings, || true).ok().flatten()
}

/// [`load`] for an output (tests of merged photos): a merged photo whose result is not in the cache is merged first – the reference
/// frame that stands in while the app computes is never the output; when it cannot be merged that is the error.
#[cfg(any(test, feature = "test-support"))]
pub fn load_for_output(path: &PathBuf, settings: &Settings, keep_going: impl Fn() -> bool) -> Result<Option<Doc>, String> {
    // (an output the user asked for: its full resolution is merged also when that result was cancelled before)
    let asked = |l: Doc| {
        if let Some(m) = l.previews.foreign.as_ref().and_then(|d| d.merged.as_ref()) {
            m.asked.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        l
    };
    let Some(l) = load(path, settings, &keep_going)? else { return Ok(None) };
    let Some(src) = l.previews.foreign.as_ref().and_then(|d| d.merged.as_ref()).filter(|m| m.pending).map(|m| m.source.clone()) else { return Ok(Some(asked(l))) };
    drop(l);
    rawdev::merged::compute_output(&src, true)?;
    match load(path, settings, &keep_going)? {
        Some(l) if l.previews.foreign.as_ref().is_some_and(|d| d.stands_in()) => Err(rawdev::doc::MERGE_NOT_READY.into()),
        other => Ok(other.map(asked)),
    }
}

/// The automatic settings `autos` of the auto row (in this order) for a photo that is not open (a selection, `auto_multi.rs`): the photo is
/// loaded like for its grid preview, measured with its own settings `settings` and the new settings returned. The fast
/// preview is measured (as on the open photo before its exact base is there); the tone curve gets the histogram of a
/// small rendering. `Err`: why it cannot act on this photo (German, translated where shown).
pub fn auto_for_file(autos: &[crate::auto::Auto], path: &PathBuf, settings: &Settings, keep_going: impl Fn() -> bool) -> Result<Settings, String> {
    let Some(l) = load(path, settings, &keep_going)? else { return Err("abgebrochen".into()) };
    if l.previews.foreign.as_ref().is_some_and(|d| d.stands_in()) {
        return Err("Das zusammengefügte Foto ist noch nicht berechnet".into());
    }
    // several settings one after the other on the photo loaded once, each measured on the result of the previous one
    // (the tone curve on the histogram after the automatic tone), as pressing the buttons in this order
    let mut s = settings.clone();
    let mut first_err = None;
    let mut acted = false;
    for &a in autos {
        if !keep_going() {
            return Err("abgebrochen".into());
        }
        let hist = (a == crate::auto::Auto::Curve).then(|| {
            let r = render_cached(&mut StageCache::default(), &l.previews, &l.cal, &s, 640, true);
            let img = develop::geometry::apply(r.img, &s, r.orientation);
            // already upright and cropped (geometry::apply): taken as shown
            let (w, h, rgb) = shrink_to_target(&img, r.ratio, 640);
            crate::display_render::shown_histogram(&crate::shown_pixels::ShownPixels::plain(w, h, rgb))
        });
        let src = crate::auto::AutoSource { previews: &l.previews, cal: &l.cal, full_size: l.full_size, out_hist: hist.as_ref() };
        match crate::auto::auto_settings(a, &src, &s).map_err(|e| e.untranslated()) {
            Ok(next) => {
                s = next;
                acted = true;
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    match first_err {
        // one setting that cannot act, or none of several: the reason; otherwise what could act
        Some(e) if !acted => Err(e),
        _ => Ok(s),
    }
}

/// Lightroom start values of an opened non-Sigma photo for its entry (a virtual copy's own, Upright resolved).
fn with_lr_start(loaded: &mut Doc, copy: Option<&str>) {
    if loaded.facts.is_some() {
        loaded.lr_start = crate::raw_open::resolve_lr_start(loaded, copy);
    }
}

/// [`load`] for a tile (grid, filmstrip): a RAW or finished image of a file of its own opens with a large JPEG decoded
/// at a reduced size ([`crate::raw_open::load_for_tile`]); everything else as [`load`].
fn load_for_tile(path: &PathBuf, settings: &Settings, keep_going: impl Fn() -> bool) -> Result<Option<Doc>, String> {
    let own_file = !rawdev::host::get().in_photos_library(path) && path.is_file();
    match crate::image_kind::of(path) {
        crate::image_kind::ImageKind::Raw | crate::image_kind::ImageKind::Done if own_file => crate::raw_open::load_for_tile(path, settings, &keep_going),
        _ => load(path, settings, keep_going),
    }
}

pub fn load(path: &PathBuf, settings: &Settings, keep_going: impl Fn() -> bool) -> Result<Option<Doc>, String> {
    use crate::image_kind::ImageKind;
    // Apple Photos: another file than the original in the Photos library (the version edited there, a working copy of
    // what is only in iCloud); sidecar and list path stay with the photo of the Photos library
    let host = rawdev::host::get();
    let file = if host.in_photos_library(path) { host.photo_file(path)? } else { path.clone() };
    if file != *path {
        if !keep_going() {
            return Ok(None);
        }
        crate::log(&format!("open {}: from Apple Photos {}", path.display(), file.display()));
        crate::raw_open::register_raw(&file, path);
        return crate::raw_open::load(&file, settings, &keep_going);
    }
    let kind = crate::image_kind::of(path);
    crate::log(&format!("open {}: {}", path.display(), kind.name_key()));
    match kind {
        ImageKind::Raw | ImageKind::Done => return crate::raw_open::load(path, settings, &keep_going),
        ImageKind::Other => return Err(crate::text!("{a}: lässt sich nicht bearbeiten", a = path.display()).untranslated()),
        ImageKind::Foveon => {}
    }
    let session = Session::open_for(path, settings).map_err(|e| match e {
        x3f::Error::Damaged { plane, first_row, rows } => damaged_text(plane, first_row, rows),
        e => e.to_string(),
    })?;
    if !keep_going() {
        return Ok(None);
    }
    // camera, lens and the profile source of the lens panel, looked up here (file, LCP search, lensfun) so that the
    // UI thread finds them cached (`develop::lens::mark_no_file_io`)
    {
        let id = crate::lens_identity::Identity::foveon(&session.cal.camera, path);
        let pin = lensprof::assign::effective(&id.maker, &id.model, id.lens.as_deref(), settings.raw.lens_profile.as_deref());
        drop(develop::lens::geometry_source(path, &develop::lens::GeoKey { pin, distortion: 100, vignette: 100, ca: true }));
    }
    // Classic: the exact view alongside the own previews (both from the finished preparation)
    let (mut previews, exact) = rayon::join(|| previews(&session, settings), || classic_exact_preview(&session, settings));
    if !keep_going() {
        return Ok(None);
    }
    previews.spp = exact;
    let histograms = develop::layer_histograms(&previews.sensor.lin, HISTOGRAM_BINS);
    let p = &session.props;
    // geometry in the log (Help → Report a Problem sends it): a photo shown in the wrong shape can be traced to the
    // file (forum report, Classic file narrow and tall, not reproducible with the sample files)
    {
        let ([w, h], raw) = (session.size(), session.raw());
        crate::log(&format!(
            "open {}: geometry: sensor {}×{} (format {}), image {w}×{h}, orientation {} quarter(s) (header {:?}°, PROP {:?}), preview {}×{}",
            path.display(),
            raw.columns,
            raw.rows,
            x3f::read_raw_header(path).map_or(0, |r| r.format),
            session.cal.orientation,
            x3f::read_header_rotation(path),
            p.get("ROTATION"),
            previews.sensor.lin.width,
            previews.sensor.lin.height,
        ));
    }
    let get = |k: &str| p.get(k).unwrap_or("–").to_string();
    let program = match p.get("PMODE").unwrap_or("") {
        "P" => "Programmautomatik".to_string(),
        "A" => "Zeitautomatik (A)".to_string(),
        "S" => "Blendenautomatik (S)".to_string(),
        "M" => "Manuell".to_string(),
        "" => "–".to_string(),
        other => other.to_string(),
    };
    // the lens itself is named in METADATEN; here only its aperture range
    let aperture_range = match p.get("LENSARANGE") {
        Some(a) if !a.trim().is_empty() => crate::text::Text::Decimals(format!("f/{}", a.trim().replace(" to ", " – "))),
        _ => crate::text::Text::Verbatim("–".into()),
    };
    let mut info: Vec<(String, crate::text::Text)> = vec![
        ("Kamera".into(), crate::text::Text::from(get("CAMMODEL"))),
        ("Aufnahme".into(), p.get("TIME").and_then(|t| t.trim().parse::<i64>().ok()).map_or(crate::text::Text::Verbatim("–".into()), camera_time)),
        ("Belichtung".into(), crate::text::Text::Decimals(format!("{} s · f/{} · ISO {}", get("SH_DESC"), get("AP_DESC"), get("ISO")))),
        ("Programm".into(), crate::text::Text::from(program)),
        ("Korrektur".into(), crate::text::Text::Decimals(p.get("EXPCOMP").filter(|v| !v.trim().is_empty()).map_or("–".into(), |v| format!("{} EV", v.trim())))),
        ("Brennweite".into(), crate::text::Text::Decimals(format!("{} mm ({} mm KB)", get("FLENGTH"), get("FLEQ35MM")))),
        ("Blendenbereich".into(), aperture_range),
        ("Fokus · Blitz".into(), crate::text::Text::from(format!("{} · {}", get("AFMODE"), match p.get("FLASH").unwrap_or("–") { "OFF" => "aus", "ON" => "an", o => o }))),
        ("Weißabgleich".into(), crate::text::Text::from(get("WB_DESC"))),
        ("Farbmodus Kamera".into(), crate::text::Text::from(get("CM_DESC"))),
        ("Sensortemperatur".into(), crate::text::Text::from(format!("{} °C", get("IMAGERTEMP")))),
        if session.cal.is_quattro() {
            ("Aufbereitung".into(), crate::text::Text::from("x3fuse-core (Quattro 1:1:4, untere Schichten hochgerechnet)"))
        } else if session.cal.is_classic() {
            ("Aufbereitung".into(), crate::text::Text::from(crate::text::key("x3fuse-core (ältere Foveon-Generation, nicht in der Foveon-Verarbeitung)")))
        } else {
            ("Schwarzwert".into(), crate::text::Text::Decimals(format!("{:.1} / {:.1} / {:.1}", session.cal.black[0], session.cal.black[1], session.cal.black[2])))
        },
        if session.cal.model == develop::calib::Model::SdQuattro {
            ("Farbkalibrierung".into(), crate::text::Text::from(crate::text::key("Ersatzmatrix (keine Sigma-Farbkalibrierung für sd Quattro)")))
        } else if session.cal.is_classic() {
            ("Farbkalibrierung".into(), crate::text::Text::from("Kamera-Matrizen (Kalpanika), abgeglichen mit Kamera-JPEGs"))
        } else {
            ("Defektpixel".into(), crate::text!("{a} Einträge (Schwelle {b})", a = session.cal.bad_pixels.len(), b = session.cal.badness_threshold))
        },
        ("Sensorfläche".into(), {
            let ([w, h], raw) = (session.size(), session.raw());
            crate::text!("{a} × {b} · Bild {w} × {h} × 3 Schichten", a = raw.columns, b = raw.rows, w = w, h = h)
        }),
        ("Firmware".into(), crate::text::Text::from(get("FIRMVERS"))),
        ("Seriennummer".into(), crate::text::Text::from(get("CAMSERIAL"))),
    ];
    // the real focal length, as the library shows it (before: Info said 50 mm, Develop the 35 mm equivalent 66 mm)
    let summary = format!("{} s · f/{} · ISO {} · {} mm", get("SH_DESC"), get("AP_DESC"), get("ISO"), sigma_focal(p.get("FLENGTH"), p.get("FLEQ35MM")));
    // decimal points stay: the interface shows them with the language's sign (`info_bar`)
    // Initial values from SIGMA Photo Pro (stored in the X3F, no separate settings file)
    let start_values_from_spp = crate::spp_start::applies(path);
    if start_values_from_spp {
        info.push(("Startwerte".into(), "aus SIGMA Photo Pro".into()));
    }
    let full_size = session.size();
    if session.cal.binning > 1 {
        let [fw, fh] = session.cal.full_size();
        info.push(("Binning".into(), format!("×{} · {} × {} ({} × {})", session.cal.binning, full_size[0], full_size[1], fw, fh).into()));
    }
    let (camera_mode, saturation) = (session.cal.camera_mode.clone(), session.cal.saturation as f32);
    let damage = session.damage.as_ref().map(|(_, d)| d.clone());
    let focal35 = rawdev::foveon_focal::sigma_focal35(&session.props, path);
    if let Some(d) = &damage {
        let note = damage_note(d);
        crate::log(&format!("{}: {}", path.display(), note.untranslated()));
        info.push(("Zustand der Datei".into(), note));
    }
    let cal = session.cal.clone();
    let session = Arc::new(Mutex::new(session));
    let handle = crate::docs::add(previews.doc, crate::docs::Entry { session: Some(session.clone()), foreign: None, previews: Some(previews.clone()), cal: Some(cal.clone()), ..Default::default() });
    Ok(Some(Doc {
        session: Some(session),
        data: OpenedDoc {
        handle,
        previews: previews.facts(true),
        cal: Arc::new(cal.facts()),
        facts: None,
        histograms,
        info,
        full_size,
        camera_mode,
        saturation,
        summary,
        start_values_from_spp,
        lr_start: None,
        lens_report: None,
        apple_times: None,
        prerendered: None,
        path: path.clone(),
        kind: crate::image_kind::ImageKind::Foveon,
        damage,
        focal35,
        },
        cal,
        previews,
    }))
}

#[derive(serde::Serialize, serde::Deserialize)]
pub enum JobResult {
    LutExported { result: Result<(), Text> },
    /// `bounds: None`: not computed (crash) – the app takes nothing over and does not ask again for this key
    ScanBounds { key:u64,image:i64,path:PathBuf,bounds:Option<(f32,f32)> },
    ToneCurve { key: String, data: Result<Vec<develop::film::Series>, Text> },
    FilmProbe { key: u64, image: Result<develop::Rgb16, Text>, seconds: f32 },
    /// `prefetch`: prepared in the background, cache only
    Opened { index: usize, loaded: OpenedDoc, prefetch: bool },
    RegionRendered {
        index: usize,
        settings: Settings,
        region: [usize; 4],
        factor: usize,
        width: usize,
        height: usize,
        #[serde(with = "crate::frame::bulk")]
        rgb: Vec<u8>,
    },
    /// [`Job::RenderHalf`]: the whole photo at half resolution (`width`×`height`, 8 bit)
    HalfRendered {
        index: usize,
        settings: Settings,
        width: usize,
        height: usize,
        #[serde(with = "crate::frame::bulk")]
        rgb: Vec<u8>,
    },
    /// Whole image at full resolution (`Job::RenderFull`), `seconds`: render time
    /// `half`: the same image at half the edge length (width, height, RGB), for views below ~75 %
    FullRendered {
        index: usize,
        settings: Settings,
        width: usize,
        height: usize,
        #[serde(with = "crate::frame::bulk")]
        rgb: Vec<u8>,
        #[serde(with = "crate::frame::bulk::image")]
        half: (usize, usize, Vec<u8>),
        seconds: f32,
    },
    /// `Job::RenderFull` failed (`outdated: false`: no new attempt for these settings) or was dropped because the
    /// settings or the image changed meanwhile (`outdated: true`: the app has already forgotten the job)
    /// `sent`: image change and edit generation the job was sent for (the app ends only the waiting state of exactly
    /// this job, see [`EditStamp::sent`])
    FullFailed { index: usize, settings: Settings, outdated: bool, sent: (usize, u64) },
    /// `Job::Render` could not be computed (crash): ends the waiting state, no new attempt for these settings
    /// `outdated`: the previews moved on after sending (see `Previews::stand`) – nothing to remember, the new state
    /// renders again
    RenderFailed { index: usize, settings: Settings, before: bool, outdated: bool },
    /// `Job::Prepare` could not be computed (crash): ends the waiting state; the previews stay, marked as made for
    /// `own_key` so that the app does not ask again in a loop
    PrepareFailed { index: usize, own_key: develop::OwnKey },
    OpenFailed { index: usize, error: Text },
    /// Preloading an image failed (not an error for the display, just cleanup)
    PrefetchFailed { index: usize },
    /// the new preparation's parts of the previews (the rest of them stays as it is), kept by the engine until the
    /// interface takes them over (`PreviewChange::Prepared`)
    Prepared { index: usize, developed: crate::docs::Parked, sensor: crate::docs::Parked, own_key: develop::OwnKey },
    /// `shown`: the render prepared for the display on the worker (texture image, histogram, clipping mask …)
    Rendered { index: usize, settings: Settings, before: bool, shown: Box<crate::display_render::DisplayRender> },
    /// Zone histogram and zone map of photo `index` collected with its render ([`Job::Render`] `zones`; `None`: not
    /// available for this view)
    ZoneHistogram { index: usize, hist: Option<Vec<u32>>, map: Option<develop::tone_eq::ZoneMap> },
    /// Hue histogram of the colours before the mixer of photo `index` under `key` ([`Job::Render`] `hues`,
    /// [`crate::hue_hist`])
    HueHistogram { index: usize, key: Box<Settings>, hist: Vec<f32> },
    /// The tone curve matched to the camera JPEG was tried for this photo (rendered with that look): why it failed,
    /// `None` when it worked (updates [`rawdev::RawFacts::matched_error`])
    MatchedLook { path: PathBuf, error: Option<String> },
    /// The lens correction in use was determined with the development (lens tools, [`Loaded::lens_report`])
    LensReport { path: PathBuf, report: rawdev::LensReport },
    /// The Apple engine's times measured with the development ([`Loaded::apple_times`])
    AppleTimes { path: PathBuf, times: rawdev::apple::Times },
    /// Answer to [`Job::HdrPreview`] (`None`: the photo is no longer open)
    HdrPreview { done: Option<Box<crate::hdr_preview::Done>> },
    /// Answer to [`Job::MergePixels`] (`loaded: None`: nothing built)
    MergeBuilt { file: i64, key: String, loaded: Option<Box<OpenedDoc>>, with_full: bool },
    /// Answer to [`Job::MergePeek`] (`image: None`: not rendered)
    MergePeek { base_key: String, i: usize, settings_hash: u64, image: Option<crate::pixels::Pixels> },
    /// Answer to [`Job::StackFrame`] (`image: None`: not there yet, or not rendered)
    StackFrame { key: String, i: usize, edge: usize, settings_hash: u64, image: Option<crate::pixels::Pixels> },
    /// Answer to [`Job::StackBuild`] (`stand: None`: nothing to watch; `image: None`: nothing new)
    StackBuild { id: crate::DocId, settings_hash: u64, stand: Option<rawdev::focus_build::Stand>, image: Option<crate::pixels::Pixels> },
    /// Answer of `Job::MergeFrames`: size of the preview and the pictures (`None`: frames not in the cache)
    MergeFrames { base_key: String, n: usize, crop: Option<[usize; 4]>, pics: Option<([usize; 2], Vec<crate::pixels::Pixels>)> },
    /// Answer of `Job::MergeOrigin` (`map: None`: a source is not there, or the photo shows another state by now)
    MergeOrigin { base_key: String, map: Option<Box<hdr::origin::Origin>> },
    /// Answer to [`Job::StackDepth`]: per place depth (first frame 0 … last 1), how much of it is shown, gap; width, height
    /// (`None`: the stack has no map, or it was not computed)
    StackDepth { key: String, map: Option<(Vec<[f32; 3]>, usize, usize)> },
    /// Answer of `Job::MergeStatus`
    MergeStatus(Box<crate::merge_status::MergeStatus>),
    /// Answer of `Job::MergeAutoTone` (`None`: no values, or the photo is gone)
    MergeAutoTone { file: i64, key: String, values: Option<[f32; 5]> },
    /// Answer to [`Job::MergePeekDetail`]: frame `i` done, or the job ended (`frame: None`)
    MergePeekDetail { ticket: u64, frame: Option<(usize, Option<crate::pixels::Pixels>)> },
    /// Response to `RenderWide`/`RenderWideSigma`: the preview (or crop) with preserved gamut as photo texture
    Wide { index: usize, settings: Settings, region: Option<[usize; 4]>, image: crate::wide::WidePixels },
    /// Response to `RenderDetailWide`: the whole image (`full`) or a crop at full resolution with preserved gamut,
    /// as photo textures (tiles: texture and pixel rectangle in the rendered image); `half`: the whole image at half
    /// the edge length (width, height, tiles) for views below ~75 %. `sent`: as with [`JobResult::FullFailed`] (the
    /// failure the interface answers when it cannot upload the textures, [`JobResult::uploaded`])
    DetailWide { index: usize, settings: Settings, region: [usize; 4], full: bool, size: [usize; 2], image: crate::wide::WidePixels, half: Option<(usize, usize, crate::wide::WidePixels)>, seconds: f32, sent: (usize, u64) },
    CameraJpeg {
        index: usize,
        width: usize,
        height: usize,
        #[serde(with = "crate::frame::bulk")]
        rgb: Vec<u8>,
    },
    /// Response to [`Job::PreviewLoad`]: the preview (width, height, RGB) and what the file told, or why not
    PreviewLoaded { key: u64, level: u32, result: Result<crate::preview_maker::Loaded, String> },
    /// Response to [`Job::ReadHeaders`]: per file what its header told (`None`: nothing readable)
    Headers { items: Vec<(PathBuf, Option<raw::header::Capture>)> },
    /// the preview from the exact base, kept by the engine until the interface takes it over (`PreviewChange::Spp`)
    SppReady { index: usize, mode: develop::SppKey, preview: crate::docs::Parked, seconds: f32, prefetch: bool },
    SppCounts { index: usize, mode: develop::SppKey, counts: develop::Linear, seconds: f32 },
    SppFailed { index: usize, error: Text, prefetch: bool },
    /// a part of the base is in the session (`Job::Spp` with `only`); `rect`: the part, `None`: not computed
    SppWindow { index: usize, mode: develop::SppKey, rect: Option<[usize; 4]>, seconds: f32 },
    /// `failed`: this photo was not exported (`message` says why); an empty path: none was (destination folder).
    /// `written`: the file this step wrote (the first one of a pair), for "open with" after the export
    ExportProgress { done: usize, total: usize, message: Text, failed: Option<PathBuf>, written: Option<PathBuf> },
    /// a line of the export diagnosis for `timings.log` (`export_diagnosis`; the interface owns the log file)
    ExportTiming { line: String },
    Stats { index: usize, rect: [usize; 4], stats: [develop::analysis::LayerStats; 3] },
    LayersExported { result: Result<PathBuf, Text> },
    /// After a multi-edit tile: the interface plans the large preview of `file` with these settings
    /// (`large_preview::schedule`, a library cache the engine does not own)
    LargePreview { file: i64, path: PathBuf, settings: Settings },
    /// A heavy job was measured for the operating mode (`perf_mode::record`)
    Measured(crate::perf_probe::Measured),
    /// Response to [`Job::ChartScene`]
    ChartScene { index: usize, image: i64, result: Result<crate::chart_scene::SceneImage, Text> },
    /// Response to [`Job::Auto`]: `before` = the settings it was measured with
    Auto { index: usize, task: crate::auto::AutoTask, before: Settings, outcome: Result<crate::auto::AutoOutcome, Text> },
    Camf { index: usize, camf: Result<Arc<x3f::Camf>, Text> },
    HoverRendered {
        index: usize,
        settings: Settings,
        width: usize,
        height: usize,
        #[serde(with = "crate::frame::bulk")]
        rgb: Vec<u8>,
    },
    /// A hover preview was replaced by a newer one or could not be computed: whoever waits for exactly these settings
    /// forgets the request (the newest one is still on its way)
    HoverSuperseded { index: usize, settings: Settings },
    /// Tiles of [`Job::FilmThumbs`] (`None`: this tile failed); `end`: the job is done.
    FilmThumbs {
        index: usize,
        key: u64,
        #[serde(with = "crate::frame::bulk::named_images")]
        thumbs: Vec<(String, Option<(usize, usize, Vec<u8>)>)>,
        end: bool,
        background: bool,
    },
    /// Test strip: one small, upright image per variant (label)
    Variants {
        index: usize,
        key: u64,
        #[serde(with = "crate::frame::bulk::labelled_images")]
        images: Vec<(String, usize, usize, Vec<u8>)>,
    },
    /// Contact sheet: one finished row (number, per cell column and upright image); `end`: last row
    Contact {
        index: usize,
        key: u64,
        row: usize,
        #[serde(with = "crate::frame::bulk::labelled_images")]
        fields: Vec<(usize, usize, usize, Vec<u8>)>,
        end: bool,
        target: ContactTarget,
    },
    /// Number of pixels per half stop from −8 to +6 stops relative to middle grey (28 bins)
    SceneDistribution { index: usize, key: u64, bins: Vec<u32> },
    /// Crop at full resolution could not be computed (error or job crash) or was superseded at the gate by a newer
    /// crop of the same photo (`superseded`: no error, the app only releases the state and does not pause)
    RegionFailed { index: usize, superseded: bool },
    /// New preview of a photo after a multi-edit (image ID, file ID, width, height, RGB)
    Thumbnail {
        image: i64,
        file: i64,
        #[serde(with = "crate::frame::bulk::image")]
        rgb: (usize, usize, Vec<u8>),
        /// made without the neural denoising the settings ask for (its image is not computed yet)
        lacks_ai: bool,
    },
    /// Response to [`Job::WbProbe`] (`answer: None`: the photo is no longer open in the engine)
    WbProbe { index: usize, doc: crate::DocId, stand: u64, request: crate::wb_probe::Request, answer: Option<crate::wb_probe::Answer> },
    /// Response to [`Job::Edges`]
    Edges { index: usize, segments: Vec<develop::upright::Segment> },
    /// Response to [`Job::RawClip`] (`None`: the photo has no map, or the computation stopped)
    RawClip { path: PathBuf, map: Option<crate::raw_clip::ClipMap> },
    /// Response to [`Job::FilmCatalog`] (both empty: no film data)
    FilmCatalog { films: Vec<develop::film::StockInfo>, papers: Vec<develop::film::StockInfo> },
    /// Response to [`Job::OpenAlt`]
    AltOpened { ticket: u64, result: Result<crate::binning_alt::AltOpened, String> },
    /// One photo of [`Job::AutoFiles`] (its position `n`): the new settings or why the setting cannot act on it
    AutoFile { n: usize, result: Result<Settings, String> },
    /// [`Job::AutoFiles`] ended (all photos measured, or stopped)
    AutoFilesEnd,
}

/// Origin of an index-bound job (`None`: none to check, e.g. opening – its result carries the path itself).
fn origin_of(job: &Job) -> Option<Origin> {
        match job {
            Job::Render { id, .. }
            | Job::HoverRender { id, .. }
            | Job::Variants { id, .. }
            | Job::Contact { id, .. }
            | Job::SceneDistribution { id, .. }
            | Job::ScanBounds { id, .. }
            | Job::RenderWideSigma { id, .. }
            | Job::RenderWide { id, .. }
            | Job::FilmThumbs { id, .. }
            | Job::PrepareFull { id, .. }
            | Job::RenderRegion { id, .. }
            | Job::RenderHalf { id, .. }
            | Job::RenderFull { id, .. }
            | Job::RenderDetailWide { id, .. }
            | Job::Prepare { id, .. }
            | Job::SppInstall { id, .. }
            | Job::Stats { id, .. }
            | Job::Auto { id, .. }
            | Job::WbProbe { id, .. }
            | Job::Edges { id, .. }
            | Job::Spp { id: Some(id), .. } => Some(Origin::Data(*id)),
            Job::Spp { path, id: None, .. } | Job::CameraJpeg { path, .. } | Job::Camf { path, .. } => Some(Origin::Path(path.clone())),
            _ => None,
        }
}

impl Job {
    /// [`Job::Release`] of the loaded photo `l`, which stays loaded (the cache).
    pub fn release(l: &Loaded, shown: &crate::live::Shown) -> Job {
        Job::Release { id: l.doc(), shown: shown.clone(), forget: false }
    }

    /// [`Job::Release`] of the loaded photo `l` about to be dropped: the job takes its register entry over.
    pub fn release_and_forget(mut l: Loaded, shown: &crate::live::Shown) -> Job {
        l.handle.disarm();
        Job::Release { id: l.doc(), shown: shown.clone(), forget: true }
    }
}



thread_local! {
    /// Jobs sent from this thread so far (tests: a display-only change such as the colour proof starts none; per
    /// thread, so tests running in parallel do not count).
    pub static SENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Sends jobs to the engine and hands their results to the interface: the interface's book-keeping (list epoch,
/// origin of a result, count of running jobs). `T` is what the interface makes of a result on the computing side of
/// the link (`prepare`, e.g. textures from wide pixels; `None` drops it); `wake` asks the interface to look for
/// results (repaint).
pub struct Worker<T> {
    tx: Sender<(u64, Option<Origin>, T)>,
    rx: Receiver<(u64, Option<Origin>, T)>,
    wake: Arc<dyn Fn() + Send + Sync>,
    prepare: Arc<dyn Fn(JobResult) -> Option<T> + Send + Sync>,
    /// State of the image list when sent: results carry it along so that the app can map its indices
    /// to the list rebuilt in the meantime (otherwise e.g. a preloaded
    /// RAF lands on the index where an X3F now is)
    pub epoch: Arc<std::sync::atomic::AtomicU64>,
    /// Jobs sent and not finished yet (tests wait for 0: a result still on its way may start follow-up jobs).
    running: Arc<std::sync::atomic::AtomicUsize>,
    /// Where the jobs are computed ([`crate::link`]).
    engine: Arc<dyn crate::link::EngineLink>,
}

/// The wide pixels of a detail result: the image (sharp when magnified) and its half level.
fn detail_pixels(w: usize, h: usize, rgba: Vec<half::f16>, hw: usize, hh: usize, half: Vec<half::f16>) -> (crate::wide::WidePixels, crate::wide::WidePixels) {
    use crate::wide::WidePixels;
    (WidePixels { width: w, height: h, rgba, nearest: true, whole: false }, WidePixels { width: hw, height: hh, rgba: half, nearest: false, whole: false })
}

impl JobResult {
    /// Index of the image in the list (for results bound to an image).
    pub fn index_mut(&mut self) -> Option<&mut usize> {
        match self {
            JobResult::FilmProbe { .. } | JobResult::ToneCurve { .. } | JobResult::ScanBounds { .. } | JobResult::LutExported { .. } | JobResult::MatchedLook { .. } | JobResult::LensReport { .. } | JobResult::AppleTimes { .. } | JobResult::HdrPreview { .. } | JobResult::MergeBuilt { .. } | JobResult::MergePeek { .. } | JobResult::StackFrame { .. } | JobResult::StackBuild { .. } | JobResult::MergePeekDetail { .. } | JobResult::MergeAutoTone { .. } | JobResult::MergeFrames { .. } | JobResult::MergeOrigin { .. } | JobResult::StackDepth { .. } | JobResult::MergeStatus(_) => None,
            JobResult::Opened { index, .. }
            | JobResult::RegionRendered { index, .. }
            | JobResult::HalfRendered { index, .. }
            | JobResult::FullRendered { index, .. }
            | JobResult::FullFailed { index, .. }
            | JobResult::RenderFailed { index, .. }
            | JobResult::PrepareFailed { index, .. }
            | JobResult::OpenFailed { index, .. }
            | JobResult::PrefetchFailed { index }
            | JobResult::Prepared { index, .. }
            | JobResult::Rendered { index, .. }
            | JobResult::ZoneHistogram { index, .. }
            | JobResult::HueHistogram { index, .. }
            | JobResult::Wide { index, .. }
            | JobResult::DetailWide { index, .. }
            | JobResult::CameraJpeg { index, .. }
            | JobResult::SppReady { index, .. }
            | JobResult::SppCounts { index, .. }
            | JobResult::SppFailed { index, .. }
            | JobResult::SppWindow { index, .. }
            | JobResult::Stats { index, .. }
            | JobResult::Auto { index, .. }
            | JobResult::ChartScene { index, .. }
            | JobResult::Camf { index, .. }
            | JobResult::HoverRendered { index, .. }
            | JobResult::HoverSuperseded { index, .. }
            | JobResult::FilmThumbs { index, .. }
            | JobResult::Variants { index, .. }
            | JobResult::RegionFailed { index, .. }
            | JobResult::SceneDistribution { index, .. }
            | JobResult::WbProbe { index, .. }
            | JobResult::Edges { index, .. } => Some(index),
            // Contact previews check their unique image/render keys themselves.
            // A list change must not discard their completion prematurely.
            JobResult::Contact { .. } | JobResult::Thumbnail { .. } | JobResult::ExportProgress { .. } | JobResult::ExportTiming { .. } | JobResult::LayersExported { .. } | JobResult::LargePreview { .. } | JobResult::Measured(_) | JobResult::PreviewLoaded { .. } | JobResult::Headers { .. } => None,
            // keyed by path, ticket or position in their own list
            JobResult::RawClip { .. } | JobResult::AltOpened { .. } | JobResult::AutoFile { .. } | JobResult::AutoFilesEnd | JobResult::FilmCatalog { .. } => None,
        }
    }
}

impl<T: Send + 'static> Worker<T> {
    pub fn new(wake: impl Fn() + Send + Sync + 'static, prepare: impl Fn(JobResult) -> Option<T> + Send + Sync + 'static) -> Self {
        let (tx, rx) = channel();
        Self { tx, rx, wake: Arc::new(wake), prepare: Arc::new(prepare), epoch: Arc::new(AtomicU64::new(0)), running: Default::default(), engine: crate::link::current() }
    }

    /// Next result with the list state its job was sent with and the photo it belongs to.
    pub fn try_recv(&self) -> Option<(u64, Option<Origin>, T)> {
        self.rx.try_recv().ok()
    }

    /// Jobs of this worker sent and not finished yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }

    /// The engine's merge stand ([`crate::link::EngineLink::merge_stand`]).
    pub fn merge_stand(&self) -> u32 {
        self.engine.merge_stand()
    }

    pub fn send(&self, job: Job) {
        SENT.with(|c| c.set(c.get() + 1));
        self.running.fetch_add(1, Ordering::SeqCst);
        let running = self.running.clone();
        let tx = self.tx.clone();
        let (wake, prepare) = (self.wake.clone(), self.prepare.clone());
        let e = self.epoch.load(Ordering::SeqCst);
        crate::job_count::count(matches!(job, Job::RenderRegion { .. } | Job::RenderDetailWide { region: Some(_), .. }), matches!(job, Job::RenderFull { .. } | Job::RenderDetailWide { region: None, .. }));
        let origin = origin_of(&job);
        let reply = Box::new(move |r: JobResult| {
            // made here, on the interface side of the link (natively: still the computing thread)
            let Some(r) = prepare(r) else { return };
            let _ = tx.send((e, origin.clone(), r));
            wake();
        });
        // a crashed job still ends here (the link sends its terminal result first)
        self.engine.submit(job, reply, Box::new(move || {
            running.fetch_sub(1, Ordering::SeqCst);
        }));
    }
}

/// Jobs a new computing core can run again after the old one stopped (browser, [`crate::wire::Wire::restart`]): they
/// carry no photo of the core (`DocId`), no session and no state the core kept between jobs – reading a preview of a
/// file's capture data and the film catalogue. Every other job ends with its [`terminal_result`]; the interface opens
/// its photos again. A preview read (`Job::PreviewLoad`) is not sent again: the file it was reading may be the one that
/// ended the core (out of memory in 32-bit wasm), and sending it again ended the next core too, until the page gave up;
/// it ends instead, and the interface's grid decides whether to ask again (`crates/app/src/web_preview_fail.rs`).
pub fn survives_core_restart(job: &Job) -> bool {
    matches!(job, Job::ReadHeaders { .. } | Job::FilmCatalog)
}

/// Terminal result a job with a waiting state in the app must send when it is aborted, superseded at a gate or
/// crashes – otherwise a marker (`detail_pending`, `full_job`, `rendering`, a busy flag of the darkroom, …) stays set
/// for ever. `None`: the job leaves no waiting state behind (reason at the arm). The match names every kind, so that a
/// new kind of job has to be sorted in here.
pub fn terminal_result(job: &Job) -> Option<JobResult> {
    let cancelled = || crate::text::CANCELLED;
    match job {
        Job::RenderRegion { index, .. } | Job::RenderHalf { index, .. } => Some(JobResult::RegionFailed { index: *index, superseded: false }),
        Job::RenderFull { index, settings, generation, edit, .. } | Job::RenderDetailWide { index, settings, region: None, generation, edit, .. } => Some(JobResult::FullFailed { index: *index, settings: settings.clone(), outdated: false, sent: edit.sent(generation.sent()) }),
        // the wide-gamut crop ends the same waiting state as the plain crop (`detail_pending`)
        Job::RenderDetailWide { index, .. } => Some(JobResult::RegionFailed { index: *index, superseded: false }),
        Job::HoverRender { index, settings, .. } => Some(JobResult::HoverSuperseded { index: *index, settings: settings.clone() }),
        Job::Spp { index, prefetch, .. } => Some(JobResult::SppFailed { index: *index, error: crate::text::CANCELLED, prefetch: *prefetch }),
        // installing waits like the base itself (`spp_pending`, "Refining …")
        Job::SppInstall { index, .. } => Some(JobResult::SppFailed { index: *index, error: crate::text::CANCELLED, prefetch: false }),
        Job::Prefetch { index, .. } => Some(JobResult::PrefetchFailed { index: *index }),
        Job::Open { index, .. } => Some(JobResult::OpenFailed { index: *index, error: crate::text::CANCELLED }),
        Job::Render { index, settings, before, .. } => Some(JobResult::RenderFailed { index: *index, settings: settings.clone(), before: *before, outdated: false }),
        Job::Prepare { index, own_key, .. } => Some(JobResult::PrepareFailed { index: *index, own_key: own_key.clone() }),
        Job::Contact { index, key, target, .. } => Some(JobResult::Contact { index: *index, key: *key, row: 0, fields: Vec::new(), end: true, target: *target }),
        Job::Variants { index, key, .. } => Some(JobResult::Variants { index: *index, key: *key, images: Vec::new() }),
        Job::FilmThumbs { index, latest, background, .. } => Some(JobResult::FilmThumbs { index: *index, key: latest.key(), thumbs: Vec::new(), end: true, background: *background }),
        Job::SceneDistribution { index, key, .. } => Some(JobResult::SceneDistribution { index: *index, key: *key, bins: Vec::new() }),
        Job::ScanBounds { key, image, path, .. } => Some(JobResult::ScanBounds { key: *key, image: *image, path: path.clone(), bounds: None }),
        Job::ToneCurve { key, .. } => Some(JobResult::ToneCurve { key: key.clone(), data: Err(cancelled()) }),
        Job::FilmProbe { key, .. } => Some(JobResult::FilmProbe { key: *key, image: Err(cancelled()), seconds: 0.0 }),
        Job::ExportLut { .. } | Job::ExportLookLut { .. } => Some(JobResult::LutExported { result: Err(cancelled()) }),
        Job::ExportLayers { .. } => Some(JobResult::LayersExported { result: Err(cancelled()) }),
        Job::Camf { index, .. } => Some(JobResult::Camf { index: *index, camf: Err(cancelled()) }),
        Job::Export { items, .. } => Some(JobResult::ExportProgress { done: items.len(), total: items.len(), message: cancelled(), failed: Some(PathBuf::new()), written: None }),
        Job::ExportOriginal { items, .. } => Some(JobResult::ExportProgress { done: items.len(), total: items.len(), message: cancelled(), failed: Some(PathBuf::new()), written: None }),
        // measurement only: nothing waits for it (the panel shows the last values)
        Job::Stats { .. } => None,
        // cleanup only: nothing waits for it
        Job::Release { .. } => None,
        // starts a background computation; its end shows through `ai_denoise::generation`
        Job::AiDenoise { .. } => None,
        // the HDR preview waits for its answer (`hdr_output_ui::Preview::busy`)
        Job::HdrPreview { .. } => Some(JobResult::HdrPreview { done: None }),
        // the merged photo counts the documents being built (`hdr_live::BUILDING`)
        Job::MergePixels { source, full, .. } => Some(JobResult::MergeBuilt { file: source.file, key: source.key.clone(), loaded: None, with_full: *full }),
        // the tool waits for the single exposure and the sharp crops (`hdr_paint`: `busy`)
        Job::MergeFrames { base_key, n, crop, .. } => Some(JobResult::MergeFrames { base_key: base_key.clone(), n: *n, crop: *crop, pics: None }),
        Job::MergeOrigin { base_key, .. } => Some(JobResult::MergeOrigin { base_key: base_key.clone(), map: None }),
        // the view waits for it (`merge_depth.rs` of the app)
        Job::StackDepth { key } => Some(JobResult::StackDepth { key: key.clone(), map: None }),
        // the tool asks again once its request is answered (`hdr_paint::send_status_request`)
        Job::MergeStatus { file, key, base_key, revision, .. } => Some(JobResult::MergeStatus(Box::new(crate::merge_status::MergeStatus { file: *file, key: key.clone(), base_key: base_key.clone(), revision: *revision, ..Default::default() }))),
        Job::MergeAutoTone { file, key, .. } => Some(JobResult::MergeAutoTone { file: *file, key: key.clone(), values: None }),
        Job::MergePeek { base_key, i, settings_hash, .. } => Some(JobResult::MergePeek { base_key: base_key.clone(), i: *i, settings_hash: *settings_hash, image: None }),
        Job::StackBuild { id, settings_hash, .. } => Some(JobResult::StackBuild { id: *id, settings_hash: *settings_hash, stand: None, image: None }),
        Job::StackFrame { key, i, edge, settings_hash, .. } => Some(JobResult::StackFrame { key: key.clone(), i: *i, edge: *edge, settings_hash: *settings_hash, image: None }),
        Job::MergePeekDetail { ticket, .. } => Some(JobResult::MergePeekDetail { ticket: ticket.key(), frame: None }),
        // the auto row waits for its answer (`App::auto_pending`)
        Job::ChartScene { index, image, .. } => Some(JobResult::ChartScene { index: *index, image: *image, result: Err("abgebrochen".into()) }),
        Job::Auto { index, task, settings, .. } => Some(JobResult::Auto { index: *index, task: *task, before: settings.clone(), outcome: Err("abgebrochen".into()) }),
        // the camera JPEG and the wide-gamut preview are optional: without an answer the normal view stays (both
        // answer nothing already when there is no camera JPEG / no wide version). The wide previews of other formats
        // and of Sigma (`RenderWide`, `RenderWideSigma`) wait at the gate `RENDER_WIDE`, where a newer one of the
        // same photo silently supersedes an older one; the app keeps no marker for them, the 8-bit preview stays
        // shown until a wide one arrives – so no waiting state.
        Job::CameraJpeg { .. } | Job::RenderWide { .. } | Job::RenderWideSigma { .. } => None,
        // works ahead without an answer
        Job::PrepareFull { .. } => None,
        // the photos still marked are sent again with the next multi-edit; nothing is shown as waiting
        Job::Thumbnails { .. } => None,
        Job::PreviewLoad { job } => Some(JobResult::PreviewLoaded { key: job.key, level: job.level, result: Err("abgebrochen".into()) }),
        // the interface asks again for the files it did not get (its queue keeps them until the answer arrives)
        Job::ReadHeaders { .. } => None,
        // the picker asks the next spot once this one is answered (`wb_picker::State::asked`)
        Job::WbProbe { index, id, stand, request } => Some(JobResult::WbProbe { index: *index, doc: *id, stand: *stand, request: request.clone(), answer: None }),
        // snapping simply has no edges then
        Job::Edges { .. } => None,
        // works ahead without an answer
        Job::FillAhead { .. } => None,
        // one map at a time: the next is asked once this one is answered (`raw_clip::BUSY`)
        Job::RawClip { path, .. } => Some(JobResult::RawClip { path: path.clone(), map: None }),
        // only when the job failed (nobody cancels it): no catalogue – the film lists say so instead of loading forever
        Job::FilmCatalog => Some(JobResult::FilmCatalog { films: Vec::new(), papers: Vec::new() }),
        // the comparison pane waits for its second session
        Job::OpenAlt { ticket, .. } => Some(JobResult::AltOpened { ticket: *ticket, result: Err("abgebrochen".into()) }),
        // the selection run waits for its end (`auto_multi`)
        Job::AutoFiles { .. } => Some(JobResult::AutoFilesEnd),
    }
}

/// Settings state of the shown photo a job was sent for (`App::edit_generation`, counted up on every change of its
/// settings): once it has passed, the job computes nothing more and sends only its terminal result – an outdated
/// whole image or crop is neither computed to the end nor shown. `generation`/`current` (image change), `cancel`
/// (preloading, Sigma base; checked inside the computation) and `epoch`/[`Origin`] (list mapping) stay as they are.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct EditStamp {
    at: u64,
    now: Option<crate::live::Counter>,
    /// the rest of a weak computer (`weak_rest`): computed in the background lane, stopped by the next input
    rest: Option<crate::live::Cancel>,
}

impl EditStamp {
    /// The current state of `now` (the app's counter).
    pub fn current(now: &crate::live::Counter) -> Self {
        Self { at: now.get(), now: Some(now.clone()), rest: None }
    }

    /// The same stamp for the rest of a weak computer: also stopped once `stop` is set (any input), and run in the
    /// background lane ([`lane`]).
    pub fn rest(self, stop: crate::live::Cancel) -> Self {
        Self { rest: Some(stop), ..self }
    }

    /// A job of the weak rest ([`Self::rest`])?
    pub fn is_rest(&self) -> bool {
        self.rest.is_some()
    }

    /// Not bound to the settings state of the shown photo (photos of the compare panes, tests): always live.
    pub fn none() -> Self {
        Self { at: 0, now: None, rest: None }
    }

    /// Still the settings state the job was sent for?
    pub fn live(&self) -> bool {
        self.now.as_ref().is_none_or(|n| n.get() == self.at) && self.rest.as_ref().is_none_or(|r| !r.is_cancelled())
    }

    /// Identity of the state a job was sent for: image change (`generation`) and this edit generation.
    pub fn sent(&self, generation: usize) -> (usize, u64) {
        (generation, self.at)
    }
}

/// A `sent` state no job has (results of another photo).
pub const NO_STAMP: (usize, u64) = (usize::MAX, u64::MAX);

/// Whole images computed once more for the same photo, settings and image change (`Job::RenderFull`): with the
/// zoom guard and the edit generation this stays 0 (stress test final line, measurement).
static FULL_DUPLICATES: AtomicUsize = AtomicUsize::new(0);
/// Jobs that computed nothing because their settings state had passed (`EditStamp`), and outdated results dropped
/// after computing.
static EDIT_DROPPED: AtomicUsize = AtomicUsize::new(0);

/// Record a finished whole image (photo, image change, settings); counts a second one of the same state.
fn note_full_rendered(origin: &Origin, generation: usize, settings: &Settings) {
    use std::hash::{Hash, Hasher};
    static SEEN: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    origin_hash(origin).hash(&mut h);
    generation.hash(&mut h);
    format!("{settings:?}").hash(&mut h);
    let k = h.finish();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.contains(&k) {
        FULL_DUPLICATES.fetch_add(1, Ordering::SeqCst);
        crate::log(&format!("full resolution: whole image computed twice for the same state ({origin:?})"));
    } else {
        if seen.len() >= 256 {
            seen.remove(0);
        }
        seen.push(k);
    }
}

/// Final line of the stress test and the measurement: duplicate whole images, outdated jobs dropped, gates.
pub fn planning_report() -> String {
    format!(
        "stress: planning full_duplicates={} edit_dropped={} gates[{}]",
        FULL_DUPLICATES.load(Ordering::SeqCst),
        EDIT_DROPPED.load(Ordering::SeqCst),
        pools::gates_overview()
    )
}

/// Key of the hover previews of one photo at the gates (from the photo's identity, never from its index): a newer
/// hover preview supersedes an older waiting one.
pub fn hover_key(origin: &Origin) -> u64 {
    origin_hash(origin) ^ 0x486f_7665_72 // "Hover"
}

/// Key of the wide-gamut previews of one photo at the gates (a newer one supersedes an older waiting one).
pub fn wide_key(origin: &Origin) -> u64 {
    origin_hash(origin) ^ 0x5769_6465 // "Wide"
}

/// Key of the full-resolution crops of one photo at the gates (a newer crop supersedes an older waiting one).
pub fn region_key(origin: &Origin) -> u64 {
    origin_hash(origin) ^ 0x5265_6769_6f6e // "Region"
}

/// FNV-1a over the origin (address of the photo's data or its path).
fn origin_hash(origin: &Origin) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut byte = |b: u8| {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    match origin {
        Origin::Data(a) => a.get().to_le_bytes().into_iter().for_each(&mut byte),
        Origin::Path(p) => p.as_os_str().as_encoded_bytes().iter().copied().for_each(&mut byte),
    }
    h
}

/// Which workers run a job: what the user waits for in front, work for the next moments ahead, the rest in the
/// background (see [`crate::threads`]). Preloading the neighbour stays in front: while paging it is what the user
/// waits for next (as "utility" the next image came later, measured).
pub fn lane(job: &Job) -> crate::threads::Lane {
    use crate::threads::Lane;
    match job {
        // the contact print is watched on screen, but its photos arrive one by one and nobody zooms into it meanwhile
        // (the sharp crops of the merge's frames are rendered ahead, as before in their own utility thread)
        // tiles on screen after an edit of several photos: the user looks at them, the photo being edited comes first
        Job::PrepareFull { .. } | Job::Spp { prefetch: true, .. } | Job::MergePeekDetail { .. } | Job::MergeOrigin { .. } | Job::StackFrame { ahead: true, .. } | Job::Thumbnails { visible: true, .. } => Lane::Ahead,
        // film tiles: the visible ones stay in front (as "Visible" at the film gate, taking turns with the test strip;
        // as "Soon" they waited behind it, measured 16.11.2026), the quiet fill of the others runs in the background
        Job::Thumbnails { .. } | Job::FilmThumbs { background: true, .. } | Job::FillAhead { .. } | Job::RawClip { .. } | Job::FilmCatalog => Lane::Back,
        // the comparison's second session and an auto setting for a selection: the user waits for them, but they take
        // seconds (the base, one photo after the other) – as before on a utility thread of their own
        Job::OpenAlt { .. } | Job::AutoFiles { .. } | Job::ReadHeaders { .. } => Lane::Ahead,
        // the rest of a weak computer on mains power: nobody waits for it (`weak_rest`)
        Job::RenderFull { edit, .. } | Job::RenderDetailWide { region: None, edit, .. } if edit.is_rest() => Lane::Back,
        _ => Lane::Front,
    }
}

/// What a development of `doc` determined for the interface: the lens correction in use and the Apple engine's
/// times (`JobResult::LensReport`, `JobResult::AppleTimes`).
fn report_doc_state(doc: &rawdev::RawDoc, send: &dyn Fn(JobResult)) {
    if let Some(report) = doc.lens_report() {
        send(JobResult::LensReport { path: doc.path.clone(), report });
    }
    if let Some(a) = &doc.apple {
        send(JobResult::AppleTimes { path: doc.path.clone(), times: a.times() });
    }
}

/// Is computing the full resolution ahead worth it now? Only with room in memory (zooming prepares it anyway, the
/// same result), never when it is there, and never for a merged photo whose full resolution is not in the cache: that
/// would merge it, unasked – also right after the user cancelled just that; it is merged when zoomed in or exported.
pub fn full_ahead_wanted(doc: &rawdev::RawDoc, settings: &Settings) -> bool {
    let merge_needed = doc.merged.as_ref().is_some_and(|m| !m.pending && !rawdev::merged::cached(&m.source.key));
    if merge_needed || doc.full_ready(settings) {
        return false;
    }
    // the measured need of this way (`pools::need`, the one estimate): a finished image whose decoded pixels are held
    // needs next to nothing, a RAW with noise reduction ≈ 80 bytes per pixel
    let need = doc.full_need(settings);
    crate::mem_budget::room_ahead("full resolution ahead", need.ram) && (need.card == 0 || pools::gpu_device::room(need.card))
}

/// What a job's work on the graphics card is for (`pools::card`): the card serves the fitted view and the slider
/// before the zoomed crop, before the whole image, before exports, before photos computed ahead. `None`: the lane's
/// intent decides (front = display, ahead = preload, back = background).
fn card_purpose(job: &Job) -> Option<pools::card::Purpose> {
    use pools::card::Purpose;
    match job {
        Job::RenderRegion { .. } | Job::RenderHalf { .. } | Job::RenderDetailWide { region: Some(_), .. } => Some(Purpose::Region),
        Job::RenderFull { .. } | Job::RenderDetailWide { region: None, .. } => Some(Purpose::Full),
        Job::Export { .. } | Job::ExportOriginal { .. } | Job::ExportLut { .. } | Job::ExportLookLut { .. } | Job::ExportLayers { .. } => Some(Purpose::Export),
        Job::PrepareFull { .. } | Job::Spp { prefetch: true, .. } | Job::Prefetch { .. } => Some(Purpose::Preload),
        Job::Thumbnails { visible, .. } => Some(if *visible { Purpose::Preload } else { Purpose::Background }),
        _ => None,
    }
}

/// A picture for a view was refused: is it only superseded? Otherwise the reason goes to the log, and a missing exact base
/// to the interface, which then gives up on it for this photo ([`JobResult::SppFailed`]) instead of asking again and again.
fn refused(what: &str, index: usize, e: &Refused, send: &(dyn Fn(JobResult) + Sync)) -> bool {
    match e {
        Refused::Superseded => return true,
        Refused::NoBase(e) => send(JobResult::SppFailed { index, error: Text::message(e.clone()), prefetch: true }),
        Refused::NoWay(_) | Refused::Failed(_) => {}
    }
    crate::log(&format!("{what} {index}: {e}"));
    false
}

/// [`Job::RenderDetailWide`]: the zoomed view with preserved gamut, gates and answers as the plain jobs; where
/// there is no wide output the plain job runs instead.
#[allow(clippy::too_many_arguments)]
fn render_detail_wide(index: usize, id: crate::DocId, settings: Settings, region: Option<[usize; 4]>, generation: crate::live::Generation, edit: EditStamp, part: Option<[usize; 4]>, send: &(dyn Fn(JobResult) + Sync)) {
    let crate::docs::Entry { session, foreign, .. } = crate::docs::get(id).unwrap_or_default();
    let plain = |_: Option<Arc<Mutex<Session>>>, _: Option<Arc<rawdev::RawDoc>>, settings| match region {
        Some(r) => Job::RenderRegion { index, id, settings, region: r, factor: 1, generation: generation.clone(), edit: edit.clone(), part },
        None => Job::RenderFull { index, id, settings, generation: generation.clone(), edit: edit.clone() },
    };
    // a crop with local adjustments needs the whole image (the interface sends this job only when its window draws
    // into a float surface, `photo_display::wide_active`)
    if region.is_some() && develop::local::active(&settings) {
        return run_inner(plain(session, foreign, settings), send);
    }
    let t = sysdirs::clock::Instant::now();
    let current = || generation.is_current() && edit.live();
    // extended sRGB-encoded whole image or crop; `None`: no wide output, the plain job takes over
    let render = |session: &Option<Arc<Mutex<Session>>>, foreign: &Option<Arc<rawdev::RawDoc>>| -> Result<Option<(usize, usize, Vec<f32>)>, Refused> {
        match (foreign, session) {
            (Some(doc), _) => {
                let r = with_denoised(Some(doc), &settings, || match region {
                    Some(r) => rawdev::color::render_region_encoded_in(doc, &settings, r, part),
                    None => rawdev::color::render_full_encoded(doc, &settings),
                });
                Ok(match r {
                    Ok(b) => b.map(|b| (b.width, b.height, b.rgb)),
                    Err(e) => {
                        eprintln!("wide-gamut display: {e}");
                        None
                    }
                })
            }
            (None, Some(session)) => match crate::picture::sigma::wide(session, &settings, region, &current) {
                Ok(img) => Ok(img.map(|i| (i.width, i.height, i.data))),
                // (the plain job says it)
                Err(Refused::Failed(e)) => {
                    eprintln!("wide-gamut display: {e}");
                    Ok(None)
                }
                Err(e) => Err(e),
            },
            _ => Ok(None),
        }
    };
    match region {
        Some(r) => {
            let key = (foreign.is_some() || session.is_some()).then(|| region_key(&Origin::Data(id)));
            let Some(gate) = pools::gate::RENDER_REGION.acquire(pools::intent(), key).taken() else {
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            };
            if !generation.is_current() {
                return; // image changed – the app has already forgotten the job
            }
            if !edit.live() {
                // settings changed while it waited: the crop of the new settings is on its way
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            let (w, h, rgb) = match render(&session, &foreign) {
                Ok(Some(img)) => img,
                Ok(None) => {
                    drop(gate);
                    return run_inner(plain(session, foreign, settings), send);
                }
                Err(e) => {
                    let superseded = refused("crop", index, &e, send);
                    send(JobResult::RegionFailed { index, superseded });
                    return;
                }
            };
            if !edit.live() && !crate::sharp_hold::keep_outdated_crop(crate::sharp_hold::enabled(), 1) {
                // outdated while computing: neither converted nor shown (unless the view holds its newest sharp crop)
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            let rgba = crate::wide::rgba_for(foreign.as_deref(), &rgb);
            drop(rgb);
            // the half level (bilinear) for views below 100 % – without it the crop would be reduced without prefilter
            let (hw, hh, half) = crate::wide::half_rgba(w, h, &rgba);
            let (image, half) = detail_pixels(w, h, rgba, hw, hh, half);
            send(JobResult::DetailWide { index, settings, region: [r[0], r[1], w, h], full: false, size: [w, h], image, half: Some((hw, hh, half)), seconds: t.elapsed().as_secs_f32(), sent: edit.sent(generation.sent()) });
        }
        None => {
            // as `RenderFull`: one at a time, dropped once outdated (`edit`, image change) before or after computing
            let live = || generation.is_current() && edit.live();
            let outdated = |settings: Settings| {
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                JobResult::FullFailed { index, settings, outdated: true, sent: edit.sent(generation.sent()) }
            };
            // already outdated: answer at once instead of queueing behind a whole image that is being computed
            if !live() {
                send(outdated(settings));
                return;
            }
            let _gate = pools::gate::RENDER_FULL.lock();
            if !live() {
                send(outdated(settings));
                return;
            }
            let origin = (foreign.is_some() || session.is_some()).then_some(Origin::Data(id));
            let (w, h, rgb) = match render(&session, &foreign) {
                Ok(Some(img)) => img,
                Ok(None) => {
                    drop(_gate);
                    return run_inner(plain(session, foreign, settings), send);
                }
                Err(e) => {
                    let superseded = refused("full resolution", index, &e, send);
                    send(if superseded { outdated(settings) } else { JobResult::FullFailed { index, settings, outdated: false, sent: edit.sent(generation.sent()) } });
                    return;
                }
            };
            if !live() {
                send(outdated(settings));
                return;
            }
            if let Some(origin) = &origin {
                note_full_rendered(origin, generation.sent(), &settings);
            }
            let seconds = t.elapsed().as_secs_f32();
            let rgba = crate::wide::rgba_for(foreign.as_deref(), &rgb);
            drop(rgb);
            let (hw, hh, half) = crate::wide::half_rgba(w, h, &rgba);
            let (image, half) = detail_pixels(w, h, rgba, hw, hh, half);
            send(JobResult::DetailWide { index, settings, region: [0, 0, w, h], full: true, size: [w, h], image, half: Some((hw, hh, half)), seconds, sent: edit.sent(generation.sent()) });
        }
    }
}

/// Image at half the edge length (2×2 box average of the 16-bit values) as 8-bit RGB.
fn half_size(img: &develop::Rgb16) -> (usize, usize, Vec<u8>) {
    use rayon::prelude::*;
    let (w, h) = ((img.width / 2).max(1), (img.height / 2).max(1));
    let mut out = vec![0u8; w * h * 3];
    out.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        let (y0, y1) = ((2 * y).min(img.height - 1), (2 * y + 1).min(img.height - 1));
        for x in 0..w {
            let (x0, x1) = ((2 * x).min(img.width - 1), (2 * x + 1).min(img.width - 1));
            for c in 0..3 {
                let v = |xx: usize, yy: usize| img.data[(yy * img.width + xx) * 3 + c] as u32;
                let sum = v(x0, y0) + v(x1, y0) + v(x0, y1) + v(x1, y1);
                row[x * 3 + c] = ((sum + 2 * 257) / (4 * 257)).min(255) as u8;
            }
        }
    });
    (w, h, out)
}

/// Camera orientation from the X3F header (degrees clockwise; version < 4: offset 36).
pub fn header_rotation(path: &PathBuf) -> u8 {
    // Header up to 3.x: offset 36, from 4.0 (Quattro): offset 48
    x3f::read_header_rotation(path).map_or(0, |deg| develop::geometry::quarters_from_degrees(deg as i32))
}

use crate::pixels::rotate_rgb;

/// Thread pool for the SPP base (half the cores – the fast preview has priority by its larger pool). Priority as the
/// front pool: the user waits for the exact image (with "utility" it came up to twice as late while opening, measured).
pub fn spp_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let n = pools::platform::foreground_threads();
        rayon::ThreadPoolBuilder::new()
            .num_threads((n / 2).max(2))
            .thread_name(|i| format!("spp-{i}"))
            .start_handler(|_| {
                pools::mark(pools::Pool::Spp);
                pools::platform::set_priority(pools::platform::Priority::UserInitiated)
            })
            .build()
            .unwrap()
    })
}

fn decode_jpeg(bytes: &[u8], max_edge: u32) -> Option<(usize, usize, Vec<u8>)> {
    // downscaled while decoding (1/2, 1/4 or 1/8 of the size that still reaches `max_edge`), then to the edge
    let img = match raw::rgb8::jpeg_downscaled(bytes, max_edge) {
        Some(i) => image::DynamicImage::ImageRgb8(i),
        None => image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?,
    };
    let img = if img.width().max(img.height()) > max_edge { img.thumbnail(max_edge, max_edge) } else { img };
    let rgb = img.to_rgb8();
    Some((rgb.width() as usize, rgb.height() as usize, rgb.into_raw()))
}

/// Embedded camera image: JPEG, otherwise (SD9/SD10) the uncompressed preview.
fn embedded_rgb(path: &PathBuf, largest: bool, max_edge: u32) -> Option<(usize, usize, Vec<u8>)> {
    if let Some(r) = x3f::read_embedded_jpeg(path, largest).ok().and_then(|b| decode_jpeg(&b, max_edge)) {
        return Some(r);
    }
    let (w, h, rgb) = x3f::read_embedded_plain(path, largest)?;
    let img = image::RgbImage::from_raw(w, h, rgb)?;
    let img = image::DynamicImage::ImageRgb8(img);
    let img = if w.max(h) > max_edge { img.thumbnail(max_edge, max_edge) } else { img };
    let rgb = img.to_rgb8();
    Some((rgb.width() as usize, rgb.height() as usize, rgb.into_raw()))
}

/// The job for the wide-gamut version of the preview of `loaded` (display layer), `None` where there is none (film,
/// Sigma monochrome, Classic cameras, sensor and pipeline views: their output is defined in sRGB or has no colour beyond it).
pub fn wide_job(index: usize, loaded: &Loaded, settings: &Settings) -> Option<Job> {
    // ⌥ on a slider: its picture only in the 8-bit view (slider_reveal.rs)
    if !settings.reveal.is_off() {
        return None;
    }
    match loaded.previews.foreign {
        true => Some(Job::RenderWide { index, id: loaded.previews.doc, settings: settings.clone(), region: None }),
        false if loaded.previews.sigma && settings.view == View::Developed && !settings.film.is_active() && !settings.monochrome && !loaded.cal.is_classic() => {
            Some(Job::RenderWideSigma { index, id: loaded.doc(), settings: settings.clone() })
        }
        false => None,
    }
}

/// The Sigma preview a render of these settings starts from: sensor view, Sigma's exact base (once there and used),
/// else the own pipeline.
pub(crate) fn sigma_preview<'a>(previews: &'a Previews, settings: &Settings) -> &'a Arc<Preview> {
    match settings.view {
        v if v != View::Developed => &previews.sensor,
        _ => developed_preview(previews, settings),
    }
}

/// Long side (pixels) of the preview under the pointer in the browser's core ([`Job::HoverRender`] with `supersede`):
/// 784 × 522 for the 2352-pixel preview, about a seventh of the film's work at full preview size (measured 15.12.2026:
/// 1.2 s against 12.3 s in the unoptimised core).
const BROWSER_HOVER_EDGE: usize = 800;

/// The film tiles of `Job::FilmThumbs` ([`crate::film_tiles::compute`]), each answer as [`JobResult::FilmThumbs`].
#[allow(clippy::too_many_arguments)]
fn film_thumbs(index: usize, previews: &Previews, cal: &develop::Calibration, settings: &Settings, latest: &crate::live::Latest, modes: &[String], background: bool, send: &dyn Fn(JobResult)) {
    crate::film_tiles::compute(previews, cal, settings, latest, modes, background, &|t| send(JobResult::FilmThumbs { index, key: t.key, thumbs: t.thumbs, end: t.end, background }));
}

pub fn developed_preview<'a>(previews: &'a Previews, settings: &Settings) -> &'a Arc<Preview> {
    previews.developed_for(settings)
}

/// Is there a wide-gamut version of the zoomed view of `loaded` with these settings ([`Job::RenderDetailWide`])?
pub fn wide_detail_possible(loaded: &Loaded, settings: &Settings) -> bool {
    // ⌥ on a slider: its picture only in the 8-bit crops (slider_reveal.rs)
    if !settings.reveal.is_off() {
        return false;
    }
    match &loaded.facts {
        Some(f) => !settings.film.is_active() && f.hdr_headroom.is_none(),
        None => loaded.previews.sigma && develop::session::wide_display_possible(&*loaded.cal, &settings.effective()),
    }
}

pub fn previews(session: &Session, settings: &Settings) -> Previews {
    let follows = crate::plan_rules::base_follows(Session::uses_spp(settings), &settings.spp_key(&session.path));
    if crate::preview_hold::opens_without_noise_reduction(crate::preview_hold::rough_for(&session.cal), settings, follows) {
        return previews_with(session, &Settings { denoise: false, ..settings.clone() }, false);
    }
    previews_with(session, settings, follows)
}

/// [`previews`]; `base_follows`: the exact base replaces the first picture within moments.
fn previews_with(session: &Session, settings: &Settings, base_follows: bool) -> Previews {
    let (small, factor) = session.preview_linear(PREVIEW_EDGE);
    let mut sensor = Preview::plain(small.clone(), factor);
    sensor.rescue_rows = session.rescue_rows(factor, small.height).map(Arc::new);
    let sensor = Arc::new(sensor);
    // the first picture shows the reconstructed highlights of the exact one, not a neutral white that changes later
    let small = session.with_highlights(small, factor);
    // with the lens profile correction of Sigma's base: same geometry before and after the base arrives; a Merrill photo
    // whose fast base follows within half a second opens without the own noise reduction (`preview_hold.rs`)
    let developed = if crate::preview_hold::first_preview_denoised(&session.cal, settings, &session.path, base_follows) {
        Preview::developed_at(small, factor, &session.cal, settings, &session.path)
    } else {
        Preview::developed_at(small, factor, &session.cal, &Settings { denoise: false, ..settings.clone() }, &session.path)
    };
    let developed = Arc::new(developed);
    Previews { developed, sensor, own_key: settings.own_key(&session.path), path: session.path.clone(), spp: None, raw: session.raw_shared(), foreign: None, doc: crate::DocId::new(), base: crate::live::BaseStand::of(session.installed_base()), stand: 0 }
}

/// Renders that are kept or printed (grid previews after a multi-edit, contact print) never start from a fast preview
/// too rough to be shown (`preview_hold.rs`): for such a photo the exact base is computed first (one at a time, as in
/// [`Job::Spp`]) and its preview set. Nothing happens for other photos, other views and with the noise reduction off;
/// if the base fails, the fast preview stays (the best picture there is).
fn exact_base_if_rough(loaded: &mut Doc, settings: &Settings) {
    if !crate::preview_hold::enabled() || !crate::preview_hold::rough_for(&loaded.cal) {
        return;
    }
    exact_base(loaded, settings);
}

/// Renders `doc` with `f`, with its denoised image when that is there or on disk; one still computed is not waited for.
/// An image that arrived while `f` ran without it: once more, so nothing made without it is handed out after its
/// arrival was announced.
pub(crate) fn with_denoised<T>(doc: Option<&rawdev::RawDoc>, s: &Settings, f: impl Fn() -> T) -> T {
    let there = doc.is_none_or(|d| rawdev::ai_denoise::recall(d, s));
    let r = f();
    if !there && doc.is_some_and(|d| !rawdev::ai_denoise::pending(d, s)) { f() } else { r }
}

/// Is the Sigma base the preview for these settings is made from another one than they ask for with regard to the neural
/// denoising (its base is still computed, or was not possible)?
fn sigma_lacks_denoising(previews: &Previews, s: &Settings) -> bool {
    let s = &*s.effective();
    if previews.foreign.is_some() || !Session::uses_spp(s) {
        return false;
    }
    let asked = s.sigma_ai_asked(develop::quattro::is_prepared_cached(&previews.path));
    match previews.developed_for(s).spp.as_ref() {
        Some((k, _)) => k.ai != asked,
        None => asked > 0,
    }
}

/// Do these settings ask for the neural denoising while its image is not at hand (then a picture made now is not the
/// photo as set, and is not stored)? It is taken from the disk if it is there; the network never runs for this.
fn lacks_denoising(previews: &Previews, s: &Settings) -> bool {
    match &previews.foreign {
        Some(doc) => {
            rawdev::ai_denoise::recall(doc, s);
            rawdev::ai_denoise::pending(doc, s)
        }
        None => rawdev::ai_denoise::sigma_pending(&previews.path, s),
    }
}

/// These settings without the neural denoising: what a picture made without its image shows.
pub fn without_denoising(s: &Settings) -> Settings {
    let mut s = s.clone();
    s.raw.ai_denoise = 0.0;
    s
}

/// Installs the exact base (disk cache or computed) as the photo's preview source; on failure the fast preview stays.
fn exact_base(loaded: &mut Doc, settings: &Settings) {
    let Some(session) = loaded.session.clone() else { return };
    if loaded.previews.spp.is_some() || settings.view != View::Developed || !Session::uses_spp(settings) {
        return;
    }
    let _gate = pools::gate::SPP_BASE.lock();
    let Ok(session) = session.lock() else { return };
    match session.ensure_spp(settings) {
        Ok(base) => {
            let spp = Some(Arc::new(Preview::from_spp(&base, base.matrix(&session.cal), PREVIEW_EDGE)));
            drop(session);
            loaded.set_previews(|p| p.spp = spp);
        }
        Err(e) => {
            crate::log(&format!("{}: exact base failed ({e}), fast preview used", loaded.path.display()));
            if loaded.previews.own_key != settings.own_key(&session.path) {
                let own = previews_with(&session, settings, false);
                drop(session);
                loaded.set_previews(|p| (p.developed, p.own_key) = (own.developed, own.own_key));
            }
        }
    }
}

/// Classic cameras: Sigma's whole chain runs while the photo opens, so its exact base is ready at once (from the
/// preparation; with changed noise sliders our noise reduction on top, as the base job would do). The first picture is
/// then the exact view, not the own quick pipeline (globally brighter there: +3 to +7 L*) followed by a jump.
/// `None` for other cameras, other views and when the base fails (then the base job runs as before).
fn classic_exact_preview(session: &Session, settings: &Settings) -> Option<Arc<Preview>> {
    if !session.cal.is_classic() || settings.view != View::Developed || !Session::uses_spp(settings) {
        return None;
    }
    let key = settings.spp_key(&session.path);
    let base = if key.neutral_noise() {
        // only a conversion of the finished chain (tens of milliseconds): computed, not read from or written to the
        // disk cache (≈ 50 MB per photo, slower to read than to compute)
        develop::spp::working_key(&session.path, &key, &AtomicBool::new(false)).map(|counts| {
            let base = develop::session::SppBase::new(key, counts, &session.path);
            session.install_spp_base(base.clone());
            base
        })
    } else {
        session.ensure_spp(settings)
    };
    match base {
        Ok(base) => Some(Arc::new(Preview::from_spp(&base, base.matrix(&session.cal), PREVIEW_EDGE))),
        Err(e) => {
            crate::log(&format!("open {}: exact Classic base failed ({e}), the base job takes over", session.path.display()));
            None
        }
    }
}

pub fn run(job: Job, send: &(dyn Fn(JobResult) + Sync)) {
    // Log the run time per job kind (with GRAINEO_LOG) to detect congestion
    static RUNNING: AtomicUsize = AtomicUsize::new(0);
    let kind = job_kind(&job);
    let n = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
    let t = sysdirs::clock::Instant::now();
    // for the tooltip of the spinner: what is being computed (work ahead and "other" stay out of it)
    let _step = (!matches!(job, Job::Prefetch { .. } | Job::PrepareFull { .. } | Job::Spp { prefetch: true, .. }) && kind != crate::text::key("Sonstiges")).then(|| crate::work_step::enter(kind, job_phase(&job), job_stage(&job)));
    // what its work on the graphics card is for (the order in which the card serves the jobs)
    match card_purpose(&job) {
        Some(p) => pools::card::with_purpose(p, || run_inner(job, send)),
        None => run_inner(job, send),
    }
    RUNNING.fetch_sub(1, Ordering::SeqCst);
    // every step the processor computed instead of the card, once per reason and session (`pools::compute_path`)
    for step in pools::compute_path::first_seen() {
        crate::log(&format!("computing step on the processor, first time in {kind}: {}", step.line()));
    }
    if crate::env::var_os("GRAINEO_LOG").is_some() {
        eprintln!("job {kind}: {:.0?} (concurrent {n})", t.elapsed());
    }
}

/// What a job delivers to the photo on screen (wait line, `wait_reason.rs`).
fn job_phase(job: &Job) -> crate::work_step::Phase {
    use crate::work_step::Phase;
    match job {
        Job::Open { .. } | Job::Prepare { .. } => Phase::File,
        Job::Spp { .. } | Job::SppInstall { .. } => Phase::Base,
        _ => Phase::Preview,
    }
}

/// First stage of a job for the tooltip of the spinner (more stages are named by the job itself).
fn job_stage(job: &Job) -> Option<&'static str> {
    match job {
        Job::Render { settings, .. } | Job::RenderFull { settings, .. } if settings.film.is_active() => Some(crate::text::key("Film berechnen")),
        Job::Render { .. } => Some(crate::text::key("Bild entwickeln")),
        Job::RenderRegion { .. } | Job::RenderDetailWide { region: Some(_), .. } => Some(crate::text::key("Ausschnitt in 100 % rechnen")),
        Job::Spp { .. } => Some(crate::text::key("Foveon-Entwicklung wartet auf andere Berechnung")),
        _ => None,
    }
}

fn job_kind(job: &Job) -> &'static str {
    match job {
        Job::Open { .. } => crate::text::key("Öffnen"),
        Job::Prefetch { .. } => crate::text::key("Vorladen"),
        Job::Prepare { .. } => crate::text::key("Vorbereiten"),
        Job::Render { .. } => crate::text::key("Rendern"),
        Job::RenderWide { .. } | Job::RenderWideSigma { .. } => crate::text::key("Rendern (breit)"),
        Job::RenderRegion { .. } => crate::text::key("Ausschnitt"),
        Job::RenderFull { .. } | Job::RenderDetailWide { region: None, .. } => crate::text::key("Volle Auflösung (ganzes Bild)"),
        Job::RenderDetailWide { .. } => crate::text::key("Ausschnitt"),
        Job::PrepareFull { .. } => crate::text::key("Volle Auflösung voraus"),
        Job::SppInstall { .. } => crate::text::key("Foveon-Basis einsetzen"),
        Job::Spp { prefetch: true, .. } => crate::text::key("Foveon-Basis voraus"),
        Job::Spp { .. } => crate::text::key("Foveon-Basis rechnen"),
        _ => crate::text::key("Sonstiges"),
    }
}

/// A job stopped because the user moved on (photo changed, preloading no longer wanted): one line in the log, so a
/// cancellation can be seen (the browser's page log shows the engine log with `?log`).
fn note_cancelled(what: &str, path: &std::path::Path, when: &str) {
    crate::log(&format!("cancelled: {what} {} ({when})", path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())));
}

/// Opening goes one after another through `pools::gate::OPEN` instead of simultaneously: with fast browsing, dozens of
/// loads otherwise ran in parallel and slowed the currently selected image down to many seconds. Every open waits
/// with this key: a newer open supersedes an older one still waiting, which then leaves at once (it belongs to an
/// image the user has already left; if not, it waits on without key). Preloading has its own gate
/// (`pools::gate::PREFETCH`): the image the user asked for never waits behind a neighbour's preload (at most one open
/// and one preload run at the same time).
const OPEN_KEY: u64 = 0x4f70_656e; // "Open"

/// Key of the preloads of one file at `pools::gate::PREFETCH`: a newer preload of the same photo supersedes one still
/// waiting (that one answers `PrefetchFailed`, as when cancelled).
fn prefetch_key(path: &std::path::Path) -> u64 {
    origin_hash(&Origin::Path(path.to_path_buf())) ^ 0x5072_6566_6574_6368 // "Prefetch"
}

// The foreground signal lives in `pools::foreground` (one owner, seen by the library as well).
use pools::foreground::Guard as Foreground;
use pools::foreground::wait as wait_for_foreground;

/// Preview of a freshly computed Sigma base, then the base installed in the session. The downscaling (hundreds of
/// milliseconds) runs without the session lock; the lock is taken only to read the colour matrix and to install the
/// base. Order matters: the preview exists before `has_spp_for` becomes true (the view asks that before it requests
/// crops from the base).
/// Name of a Sigma camera class for the log: preprocessed (Quattro, Classic) or Merrill.
fn class_name(prepared: bool) -> &'static str {
    if prepared { "Quattro/Classic" } else { "Merrill" }
}

fn install_spp_with_preview(session: &Mutex<Session>, key: develop::SppKey, counts: develop::Linear) -> Preview {
    let (matrix, path) = {
        let s = session.lock().unwrap_or_else(|e| e.into_inner());
        (s.cal.mode(key.mode.as_deref()).cam_to_srgb, s.path.clone())
    };
    let base = develop::session::SppBase::new(key, counts, &path);
    let preview = Preview::from_spp(&base, matrix, PREVIEW_EDGE);
    session.lock().unwrap_or_else(|e| e.into_inner()).install_spp_base(base);
    preview
}

/// Lock the Sigma session and, with `GRAINEO_LOG`, report waits over 20 ms (`gate session: waited <ms> ms (lane
/// <thread name>)`, like the gates themselves).
pub(crate) fn timed_session_lock(m: &Mutex<Session>) -> std::sync::MutexGuard<'_, Session> {
    let t = sysdirs::clock::Instant::now();
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    log_gate_wait("session", t);
    g
}

pub fn log_gate_wait(name: &str, since: sysdirs::clock::Instant) {
    let waited = since.elapsed();
    if waited.as_millis() > 20 && crate::env::var_os("GRAINEO_LOG").is_some() {
        let thread = sysdirs::thread::current();
        crate::log(&format!("gate {name}: waited {} ms (lane {})", waited.as_millis(), thread.name().unwrap_or("?")));
    }
}

pub fn run_inner(mut job: Job, send: &(dyn Fn(JobResult) + Sync)) {
    // the tone equalizer mask is a screen view: files, prints, thumbnails and comparison tiles never show it
    match &mut job {
        Job::Export { items, .. } => items.iter_mut().for_each(|(_, s, ..)| crate::output::without_views(s)),
        Job::Thumbnails { images, .. } => images.iter_mut().for_each(|(_, _, _, s, _)| crate::output::without_views(s)),
        Job::Variants { list, .. } => list.iter_mut().for_each(|(_, s)| crate::output::without_views(s)),
        Job::Contact { rows, .. } => rows.iter_mut().flat_map(|(_, r)| r.iter_mut()).for_each(|(_, s)| crate::output::without_views(s)),
        Job::FilmThumbs { settings, .. } => crate::output::without_views(settings),
        _ => {}
    }
    match job {
        Job::Open { index, path, settings, copy, generation } => {
            // the image the user asked for (lane in front: visible); an older open still waiting gives way to a newer one
            let still_wanted = || generation.is_current();
            let _gate = match pools::gate::OPEN.acquire(pools::intent(), Some(OPEN_KEY)) {
                pools::gate::Acquire::Taken(g) => g,
                pools::gate::Acquire::Superseded if !still_wanted() => {
                    // the app has already left this image
                    note_cancelled("open", &path, "superseded at the gate");
                    return;
                }
                pools::gate::Acquire::Superseded => pools::gate::OPEN.lock(),
            };
            if !still_wanted() {
                note_cancelled("open", &path, "photo changed before it started");
                return;
            }
            let _busy = Foreground::enter();
            match load(&path, &settings, || generation.is_current()) {
                Ok(Some(mut loaded)) => {
                    with_lr_start(&mut loaded, copy.as_deref());
                    send(JobResult::Opened { index, loaded: loaded.into_data(), prefetch: false })
                }
                Ok(None) => note_cancelled("open", &path, "photo changed while loading"),
                Err(error) => {
                    // the decoder's words do not tell a file that is not there from one it cannot read
                    let error = match rawdev::host::get().original_gone(&path) {
                        Some(state) => format!("{GONE}{state}: {error}"),
                        None => error,
                    };
                    send(JobResult::OpenFailed { index, error: Text::message(error) })
                }
            }
        }
        Job::Prefetch { index, path, settings, copy, cancel } => {
            let _busy = Foreground::enter();
            let load_result = {
                // for the next moments (soon): never before an open, which has its own gate and the visible intent
                let Some(_gate) = pools::gate::PREFETCH.acquire(pools::Intent::Soon, Some(prefetch_key(&path))).taken() else {
                    send(JobResult::PrefetchFailed { index });
                    return;
                };
                if cancel.is_cancelled() {
                    note_cancelled("prefetch", &path, "before it started");
                    // report back: the app otherwise keeps the image as "being preloaded" (and a click on it would wait forever)
                    send(JobResult::PrefetchFailed { index });
                    return;
                }
                load(&path, &settings, || !cancel.is_cancelled())
            };
            if !matches!(load_result, Ok(Some(_))) {
                if cancel.is_cancelled() {
                    note_cancelled("prefetch", &path, "while loading");
                }
                send(JobResult::PrefetchFailed { index });
                return;
            }
            if let Ok(Some(mut loaded)) = load_result {
                with_lr_start(&mut loaded, copy.as_deref());
                // Develop fully right away without the lock (as on first display: initial values from Lightroom if there are no own
                // settings), so that a click on this image no longer brings waiting or a change of appearance.
                if let Some(doc) = loaded.previews.foreign.clone().filter(|_| !cancel.is_cancelled()) {
                    let render_settings = match (&loaded.lr_start, settings == Settings::default()) {
                        (Some(l), true) => l.clone(),
                        _ => settings.clone(),
                    };
                    let lacks_ai = rawdev::ai_denoise::pending(&doc, &render_settings);
                    let img = doc.render_preview(&render_settings);
                    // (a neighbour keeps the preview of its denoised image, not the full resolution)
                    rawdev::ai_denoise::slim(&doc, &render_settings);
                    let frame = develop::geometry::Frame::from_settings(&render_settings, loaded.full_size[0], loaded.full_size[1], loaded.cal.orientation);
                    let mut shown = crate::display_render::DisplayRender::build(img.to_rgb8(), img.width, img.height, &frame, false, develop::reveal::effective(&render_settings));
                    shown.lacks_ai = lacks_ai;
                    loaded.prerendered = Some((render_settings, Box::new(shown)));
                }
                send(JobResult::Opened { index, loaded: loaded.into_data(), prefetch: true });
            }
        }
        Job::Prepare { index, id, settings, own_key } => {
            let Some(session) = crate::docs::session(id) else {
                send(JobResult::PrepareFailed { index, own_key });
                return;
            };
            let Ok(s) = session.lock() else { return };
            // the same loaded photo: only the prepared parts change (raw image, path and base stay those of the session)
            // asked for because it is needed: with the noise reduction a withheld preview opened without
            let p = if crate::preview_hold::rough_for(&s.cal) { previews_with(&s, &settings, false) } else { previews(&s, &settings) };
            send(JobResult::Prepared { index, developed: crate::docs::park(id, p.developed), sensor: crate::docs::park(id, p.sensor), own_key: p.own_key });
        }
        Job::Render { index, id, stand, settings, before, full_size, zones, hues, live_thumb } => {
            // Test hook (only with GRAINEO_DATA_DIR): GRAINEO_TEST_RENDER_DELAY_MS simulates a slow preview render (the
            // spinner over the photo while a slider change computes long, screenshots)
            if let Some(ms) = crate::env::var_os("GRAINEO_DATA_DIR").and_then(|_| crate::env::var("GRAINEO_TEST_RENDER_DELAY_MS").ok()).and_then(|v| v.parse::<u64>().ok()) {
                sysdirs::thread::sleep(std::time::Duration::from_millis(ms));
            }
            // the previews the job was sent for: moved on since (exact base installed, new preparation) → outdated,
            // the interface renders again for the new state
            let Some((previews, cal)) = crate::docs::previews_at(id, stand) else {
                send(JobResult::RenderFailed { index, settings, before, outdated: true });
                return;
            };
            let frame = develop::geometry::Frame::from_settings(&settings, full_size[0], full_size[1], cal.orientation);
            let reveal = develop::reveal::effective(&settings);
            let display = |w: usize, h: usize, rgb: Vec<u8>| Box::new(crate::display_render::DisplayRender::build(rgb, w, h, &frame, live_thumb, reveal));
            let hue_hist = |s: &Settings, rgb: &[u8], premix: &dyn Fn(&Settings) -> Vec<u8>| {
                if let Some((key, hist)) = crate::hue_hist::collect(hues, s, rgb, premix) {
                    send(JobResult::HueHistogram { index, key: Box::new(key), hist });
                }
            };
            if let Some(doc) = &previews.foreign {
                let (lacks_ai, img) = with_denoised(Some(doc), &settings, || (rawdev::ai_denoise::pending(doc, &settings), doc.render_preview(&settings)));
                let hist_settings = zones.then(|| settings.clone());
                let rgb = rgb8_for(doc, &img);
                let band = (hues != crate::hue_hist::Want::None).then(|| (settings.clone(), rgb.clone()));
                let matched = settings.raw.look == rawdev::learn::MATCHED_LOOK;
                let mut shown = display(img.width, img.height, rgb);
                shown.lacks_ai = lacks_ai;
                send(JobResult::Rendered { index, settings, before, shown });
                if matched {
                    send(JobResult::MatchedLook { path: doc.path.clone(), error: doc.matched_error() });
                }
                report_doc_state(doc, send);
                // colours before the colour mixer for its band (only when something before the mixer changed)
                if let Some((s, rgb)) = band {
                    hue_hist(&s, &rgb, &|k| rgb8_for(doc, &doc.render_preview(k)));
                }
                // zone histogram of the tone equalizer graph: computed apart from the render (which may run on the GPU)
                if let Some(s) = hist_settings {
                    let (hist, map) = doc.zone_histogram(&s).unzip();
                    send(JobResult::ZoneHistogram { index, hist, map: map.flatten() });
                }
                return;
            }
            if settings.view.is_stage() {
                // Pipeline inspection: only from the existing preview data, without session lock
                let src = develop::inspect::Sources { raw: &previews.raw, sensor: &previews.sensor, developed: &previews.developed, spp: previews.spp.as_deref() };
                let img = develop::inspect::render(&src, &cal, &settings);
                send(JobResult::Rendered { index, settings, before, shown: display(img.width, img.height, img.to_rgb8()) });
                return;
            }
            if zones {
                // zone histogram of the tone equalizer graph, collected while rendering (same mask and exposure)
                let (img, hist, map) = develop::tone_eq::collect_map(|| sigma_preview(&previews, &settings).render(&cal, &settings));
                send(JobResult::ZoneHistogram { index, hist, map });
                let rgb = img.to_rgb8();
                let band = (hues != crate::hue_hist::Want::None).then(|| (settings.clone(), rgb.clone()));
                let mut shown = display(img.width, img.height, rgb);
                shown.lacks_ai = sigma_lacks_denoising(&previews, &settings);
                send(JobResult::Rendered { index, settings, before, shown });
                if let Some((s, rgb)) = band {
                    hue_hist(&s, &rgb, &|k| sigma_preview(&previews, k).render(&cal, k).to_rgb8());
                }
                return;
            }
            let img = sigma_preview(&previews, &settings).render(&cal, &settings);
            let rgb = img.to_rgb8();
            // colours before the colour mixer for its band, after the result went out (only when something before
            // the mixer changed)
            let band = (hues != crate::hue_hist::Want::None).then(|| (settings.clone(), rgb.clone()));
            let mut shown = display(img.width, img.height, rgb);
            shown.lacks_ai = sigma_lacks_denoising(&previews, &settings);
            send(JobResult::Rendered { index, settings, before, shown });
            if let Some((s, rgb)) = band {
                hue_hist(&s, &rgb, &|k| sigma_preview(&previews, k).render(&cal, k).to_rgb8());
            }
        }
        Job::RenderWideSigma { index, id, settings } => {
            let Some((previews, cal)) = crate::docs::previews(id) else { return };
            // only the newest of a photo is computed; one waiting for the gate gives way to a newer one (no answer:
            // the app waits for nothing, the SDR view stays until the wide version arrives)
            let key = wide_key(&Origin::Data(previews.doc));
            let Some(_gate) = pools::gate::RENDER_WIDE.acquire(pools::intent(), Some(key)).taken() else { return };
            let t = sysdirs::clock::Instant::now();
            match sigma_preview(&previews, &settings).render_wide(&cal, &settings) {
                Ok(Some(img)) => {
                    let rgba = crate::wide::rgba_from_encoded(&img.data);
                    crate::log(&format!("wide-gamut display {index}: Sigma preview {}×{} in {:.0} ms", img.width, img.height, t.elapsed().as_secs_f64() * 1000.0));
                    let image = crate::wide::WidePixels { width: img.width, height: img.height, rgba, nearest: false, whole: true };
                    send(JobResult::Wide { index, settings, region: None, image });
                }
                Ok(None) => {}
                Err(e) => eprintln!("wide-gamut display: {e}"),
            }
        }
        Job::RenderWide { index, id, settings, region } => {
            let Some(doc) = crate::docs::get(id).and_then(|e| e.foreign) else { return };
            let key = wide_key(&Origin::Data(id));
            let Some(_gate) = pools::gate::RENDER_WIDE.acquire(pools::intent(), Some(key)).taken() else { return };
            let t = sysdirs::clock::Instant::now();
            let outcome = with_denoised(Some(&doc), &settings, || match region {
                None => rawdev::color::render_preview_encoded(&doc, &settings),
                Some(r) => rawdev::color::render_region_encoded(&doc, &settings, r),
            });
            match outcome {
                Ok(Some(b)) => {
                    let rgba = crate::wide::rgba_for(Some(&doc), &b.rgb);
                    crate::log(&format!("wide-gamut display {index}: preview {}×{} in {:.0} ms", b.width, b.height, t.elapsed().as_secs_f64() * 1000.0));
                    let image = crate::wide::WidePixels { width: b.width, height: b.height, rgba, nearest: region.is_some(), whole: true };
                    send(JobResult::Wide { index, settings, region, image })
                }
                Ok(None) => {}
                Err(e) => eprintln!("wide-gamut display: {e}"),
            }
        }
        Job::ExportLut { settings,name,path } => {let result=develop::film::cube_lut(&settings,&name).and_then(|s|sysdirs::vfs::write(path,s).map_err(|e|e.to_string())).map_err(Text::message);send(JobResult::LutExported{result});}
        Job::ExportLookLut { id, settings, name, path } => {
            let result = match crate::docs::get(id).and_then(|e| e.foreign) {
                Some(doc) => doc.look_cube(&settings, &name).and_then(|s| sysdirs::vfs::write(path, s).map_err(|e| e.to_string())).map_err(Text::message),
                None => Err(Text::of("Das Foto ist nicht mehr geöffnet")),
            };
            send(JobResult::LutExported { result });
        }
        Job::HdrPreview { index, id, settings, w, h, rgb, glow } => {
            let done = crate::docs::get(id).and_then(|e| e.foreign).map(|doc| Box::new(crate::hdr_preview::compute(&doc, index, settings, w, h, rgb, glow)));
            send(JobResult::HdrPreview { done });
        }
        Job::MergePixels { id, source, preview, full, meta, path, settings } => {
            let (file, key) = (source.file, source.key.clone());
            let loaded = crate::docs::get(id).and_then(|e| e.foreign).and_then(|doc| crate::raw_open::merged_document(&doc, source, preview, full, meta, &path, &settings));
            if loaded.is_none() {
                rawdev::merged::discard_delivered(file, &key);
            }
            send(JobResult::MergeBuilt { file, key, loaded: loaded.map(|l| Box::new(l.into_data())), with_full: full });
        }
        Job::MergeFrames { id, base_key, n, crop } => {
            let pics = crate::docs::get(id).and_then(|e| e.foreign).and_then(|doc| crate::hdr_frames::frame_pictures(&doc, &base_key, n, crop));
            send(JobResult::MergeFrames { base_key, n, crop, pics });
        }
        Job::MergeOrigin { id, base_key } => {
            let map = crate::docs::get(id).and_then(|e| e.foreign).and_then(|doc| crate::hdr_frames::origin(&doc, &base_key)).map(Box::new);
            send(JobResult::MergeOrigin { base_key, map });
        }
        Job::StackDepth { key } => {
            let map = rawdev::focus_merged::calm_depth(&key).map(|m| (m.px, m.w, m.h));
            send(JobResult::StackDepth { key, map });
        }
        Job::MergeStatus { file, key, base_key, motion, depth, revision } => send(JobResult::MergeStatus(Box::new(crate::merge_status::read_status(file, key, base_key, (motion, depth), revision)))),
        Job::MergeAutoTone { id, file, key, settings, strength } => {
            let values = crate::docs::get(id).and_then(|e| e.foreign).and_then(|doc| doc.auto_tone_hdr(&settings, strength));
            send(JobResult::MergeAutoTone { file, key, values });
        }
        Job::MergePeek { id, base_key, n, i, settings, settings_hash } => {
            let image = crate::docs::get(id).and_then(|e| e.foreign).and_then(|doc| crate::hdr_frames::render_peek(&doc, &base_key, n, i, &settings));
            send(JobResult::MergePeek { base_key, i, settings_hash, image });
        }
        Job::StackBuild { id, after, settings, settings_hash } => {
            let doc = crate::docs::get(id).and_then(|e| e.foreign);
            let (stand, image) = doc.and_then(|doc| rawdev::focus_build::developed(&doc, after, &settings)).unzip();
            let image = image.flatten().map(|m| crate::pixels::Pixels::from_rgb([m.width, m.height], &m.to_rgb8()));
            send(JobResult::StackBuild { id, settings_hash, stand, image });
        }
        Job::StackFrame { id, key, i, edge, settings, settings_hash, .. } => {
            let doc = crate::docs::get(id).and_then(|e| e.foreign);
            let image = doc.and_then(|doc| rawdev::focus_frames::developed(&doc, i, edge, &settings)).map(|m| crate::pixels::Pixels::from_rgb([m.width, m.height], &m.to_rgb8()));
            send(JobResult::StackFrame { key, i, edge, settings_hash, image });
        }
        Job::MergePeekDetail { id, base_key, n, region, settings, ticket: latest, held } => {
            let ticket = latest.key();
            if let Some(doc) = crate::docs::get(id).and_then(|e| e.foreign) {
                crate::hdr_frames::render_peek_detail(&doc, &base_key, n, region, &settings, &latest, &held, &|i, image| send(JobResult::MergePeekDetail { ticket, frame: Some((i, image)) }));
            }
            send(JobResult::MergePeekDetail { ticket, frame: None });
        }
        Job::AiDenoise { id, settings } => {
            if let Some(doc) = crate::docs::get(id).and_then(|e| e.foreign) {
                rawdev::ai_denoise::prepare(&doc, &settings);
            }
        }
        Job::ScanBounds { key, image, path, id, settings } => {
            let Some((previews, cal)) = crate::docs::previews(id) else {
                send(JobResult::ScanBounds { key, image, path, bounds: None });
                return;
            };
            let img=if let Some(doc)=previews.foreign {doc.render_preview(&settings)}else{
                let p=if let Some(p)=previews.spp.as_ref().filter(|_|Session::uses_spp(&settings)){p}else{&previews.developed};p.render(&cal,&settings)
            };
            send(JobResult::ScanBounds{key,image,path,bounds:Some(develop::film::scan_bounds(&img))});
        }
        Job::ToneCurve { settings,key } => send(JobResult::ToneCurve{key,data:develop::film::tone_curves(&settings).map_err(Text::message)}),
        Job::FilmProbe { settings,key } => {
            let now=sysdirs::clock::Instant::now();
            let scene=develop::film::light_points(1024,512);
            let image=develop::film::develop(&scene,&settings,develop::look::Geo::full(1024,512));
            send(JobResult::FilmProbe{key,image:image.map_err(Text::message),seconds:now.elapsed().as_secs_f32()});
        }
        Job::PrepareFull { index, id, settings, generation } => {
            let Some(doc) = crate::docs::get(id).and_then(|e| e.foreign) else { return };
            if !full_ahead_wanted(&doc, &settings) {
                return;
            }
            crate::log(&format!("full resolution ahead {index}"));
            // low priority: never while images are being opened or preloaded
            wait_for_foreground(std::time::Duration::from_secs(20));
            let live = || generation.is_current();
            if !live() {
                return;
            }
            if !rawdev::ai_denoise::recall(&doc, &settings) && rawdev::ai_denoise::wanted(&settings, rawdev::ai_denoise::applicable(&doc), &doc.path) {
                // its denoised image is still computed: prepared without it, all of this would be done twice
                return;
            }
            let t = sysdirs::clock::Instant::now();
            let probe = crate::perf_probe::Probe::start();
            let px = doc.full_size[0] * doc.full_size[1];
            let gpu = pools::gpu_allowed() && pools::gpu_fits_memory(px);
            // the raw stage of these settings: on the Apple path it depends on the white balance (`full_base` would
            // render the engine a second time with the white balance as shot and replace the cached stage)
            let ok = doc.full_base_for(&settings).is_ok() && live() && doc.full_stage(&settings).is_ok();
            if !live() {
                // image changed meanwhile: do not keep half a gigabyte for an image no longer shown
                doc.release_memory();
                return;
            }
            // graineo's own demosaicing only: the Apple engine's times would distort the measured speed of this Mac
            // (without the neural denoising, which is no measure of the development's speed)
            if ok && !doc.finished && doc.apple.is_none() && rawdev::ai_denoise::percent(&settings) == 0 {
                crate::perf_probe::simulate_slow(probe.seconds());
                let xtrans = matches!(doc.info.sensor, raw::Sensor::XTrans);
                send(JobResult::Measured(crate::perf_probe::Measured { work: crate::perf_probe::Work::RawFull { xtrans }, megapixels: px as f64 / 1e6, seconds: probe.seconds(), gpu, skip: None, foreign_load: probe.foreign_load() }));
            }
            crate::log(&format!("full resolution ahead {index}: {} in {:.0?}", if ok { "ready" } else { "failed" }, t.elapsed()));
        }
        Job::RenderHalf { index, id, settings, generation, edit } => {
            let Some(foreign) = crate::docs::get(id).and_then(|e| e.foreign) else {
                send(JobResult::RegionFailed { index, superseded: false });
                return;
            };
            // shares the gate of the crops (one at a time, a newer one of the same photo supersedes a waiting one)
            let Some(_gate) = pools::gate::RENDER_REGION.acquire(pools::intent(), Some(region_key(&Origin::Data(id)))).taken() else {
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            };
            if !generation.is_current() {
                return;
            }
            if !edit.live() {
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            match with_denoised(Some(&foreign), &settings, || foreign.render_half(&settings)) {
                Ok(img) => {
                    let mut rgb = rgb8_for(&foreign, &img);
                    develop::reveal::display_rgb8_in_place(&settings, &mut rgb);
                    send(JobResult::HalfRendered { index, settings, width: img.width, height: img.height, rgb });
                }
                Err(e) => {
                    eprintln!("half resolution: {e}");
                    send(JobResult::RegionFailed { index, superseded: false });
                }
            }
        }
        Job::RenderRegion { index, id, settings, region, factor, generation, edit, part } => {
            // the photo's data from the register (a job only names it)
            let crate::docs::Entry { session, foreign, .. } = crate::docs::get(id).unwrap_or_default();
            // one crop at a time (shared with the hover previews), the visible photo first; a newer crop of the same
            // photo supersedes an older one still waiting (the view asks for the crop of the current position)
            let key = (foreign.is_some() || session.is_some()).then(|| region_key(&Origin::Data(id)));
            let Some(_gate) = pools::gate::RENDER_REGION.acquire(pools::intent(), key).taken() else {
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            };
            if !generation.is_current() {
                return; // Image changed – the app has already forgotten the job
            }
            if !edit.live() {
                // settings changed while it waited: the crop of the new settings is on its way
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            let render_factor=if !settings.film.is_active() || develop::local::active(&settings){1}else{factor};
            let (img, actual_factor) = match (&foreign, &session) {
                // factor 1: a part of the detail stage where the planner asks for one (weak computers)
                (Some(doc), _) if render_factor <= 1 => match with_denoised(Some(doc), &settings, || doc.render_region_in(&settings, region, part)) {
                    Ok(img) => (img, 1),
                    Err(e) => {eprintln!("crop: {e}");send(JobResult::RegionFailed { index, superseded: false });return;}
                },
                (Some(doc), _) => match with_denoised(Some(doc), &settings, || doc.render_grain_region(&settings, region, render_factor)) {
                    Ok(img) => (img, render_factor),
                    Err(e) => {eprintln!("grain loupe: {e}; full pixel view");match doc.render_region(&settings,region){Ok(img)=>(img,1),Err(e)=>{eprintln!("crop: {e}");send(JobResult::RegionFailed { index, superseded: false });return;}}}
                },
                (None, Some(session)) => match crate::picture::sigma::crop(session, &settings, region, render_factor, &|| generation.is_current() && edit.live()) {
                    Ok(done) => done,
                    Err(e) => {
                        let superseded = refused("crop", index, &e, send);
                        send(JobResult::RegionFailed { index, superseded });
                        return;
                    }
                },
                _ => { send(JobResult::RegionFailed { index, superseded: false }); return }
            };
            if !edit.live() && !crate::sharp_hold::keep_outdated_crop(crate::sharp_hold::enabled(), factor) {
                // outdated while computing: neither converted nor shown (unless the view holds its newest sharp crop)
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            let region = [region[0], region[1], img.width/actual_factor, img.height/actual_factor];
            let mut rgb = match &foreign {
                Some(d) => rgb8_for(d, &img),
                None => img.to_rgb8(),
            };
            // ⌥ on a slider: the crop shows its picture as the preview does (slider_reveal.rs)
            develop::reveal::display_rgb8_in_place(&settings, &mut rgb);
            send(JobResult::RegionRendered { index, settings, region, factor, width: img.width, height: img.height, rgb });
        }
        Job::RenderFull { index, id, settings, generation, edit } => {
            let crate::docs::Entry { session, foreign, .. } = crate::docs::get(id).unwrap_or_default();
            // one at a time, the visible photo first, never superseded (zoom and pan send no new whole image); a
            // settings change makes it outdated (`edit`), it is then dropped before or after computing; crops
            // (RenderRegion) have their own gate and do not wait behind it
            let live = || generation.is_current() && edit.live();
            let outdated = |settings: Settings| {
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                JobResult::FullFailed { index, settings, outdated: true, sent: edit.sent(generation.sent()) }
            };
            // already outdated: answer at once instead of queueing behind a whole image that is being computed
            if !live() {
                send(outdated(settings));
                return;
            }
            let _gate = pools::gate::RENDER_FULL.lock();
            if !live() {
                send(outdated(settings));
                return;
            }
            let t = sysdirs::clock::Instant::now();
            let origin = match (&foreign, &session) {
                (Some(_), _) | (None, Some(_)) => Origin::Data(id),
                _ => {
                    send(JobResult::FullFailed { index, settings, outdated: false, sent: edit.sent(generation.sent()) });
                    return;
                }
            };
            let img = match (&foreign, &session) {
                (Some(doc), _) => match with_denoised(Some(doc), &settings, || doc.render_full(&settings)) {
                    Ok(img) => img,
                    Err(e) => {
                        eprintln!("full resolution: {e}");
                        send(JobResult::FullFailed { index, settings, outdated: false, sent: edit.sent(generation.sent()) });
                        return;
                    }
                },
                (None, Some(session)) => match crate::picture::sigma::whole(session, &settings, &live) {
                    Ok(img) => img,
                    Err(e) => {
                        let superseded = refused("full resolution", index, &e, send);
                        send(if superseded { outdated(settings) } else { JobResult::FullFailed { index, settings, outdated: false, sent: edit.sent(generation.sent()) } });
                        return;
                    }
                },
                _ => unreachable!("origin checked above"),
            };
            if !live() {
                send(outdated(settings));
                return;
            }
            note_full_rendered(&origin, generation.sent(), &settings);
            let seconds = t.elapsed().as_secs_f32();
            let mut half = half_size(&img);
            let mut rgb = match &foreign {
                Some(d) => rgb8_for(d, &img),
                None => img.to_rgb8(),
            };
            develop::reveal::display_rgb8_in_place(&settings, &mut rgb);
            develop::reveal::display_rgb8_in_place(&settings, &mut half.2);
            send(JobResult::FullRendered { index, settings, width: img.width, height: img.height, rgb, half, seconds });
            if let Some(doc) = &foreign {
                report_doc_state(doc, send);
            }
        }
        Job::RenderDetailWide { index, id, settings, region, generation, edit, part } => {
            render_detail_wide(index, id, settings, region, generation, edit, part, send);
        }
        Job::SppInstall { index, id, mode, counts, seconds } => {
            let Some(session) = crate::docs::session(id) else {
                send(JobResult::SppFailed { index, error: crate::text::CANCELLED, prefetch: false });
                return;
            };
            let preview = install_spp_with_preview(&session, mode.clone(), counts);
            send(JobResult::SppReady { index, mode, preview: crate::docs::park(id, Arc::new(preview)), seconds, prefetch: false });
        }
        Job::Spp { index, path, id: Some(id), mode, cancel, only: Some(rect), .. } => {
            // a part of the base for a crop (weak computers): only its tiles, on the processor; kept in the session
            let t = sysdirs::clock::Instant::now();
            let Some(session) = crate::docs::session(id) else {
                send(JobResult::SppWindow { index, mode, rect: None, seconds: 0.0 });
                return;
            };
            let gate = pools::gate::SPP_BASE.lock();
            if cancel.is_cancelled() {
                drop(gate);
                send(JobResult::SppWindow { index, mode, rect: None, seconds: 0.0 });
                return;
            }
            crate::work_step::stage_here(crate::text::key("Rauschminderung (Prozessor)"));
            let result = spp_pool().install(|| develop::spp::window_key(&path, &mode, rect, cancel.flag()));
            drop(gate);
            match result {
                Ok((counts, at)) if !cancel.is_cancelled() => {
                    // with the Fill Light map of the whole image from the preview: the part serves crops with Fill Light
                    // too (a view stage; `develop::session::ViewFill`)
                    let sess = session.lock().unwrap_or_else(|e| e.into_inner());
                    let window = Arc::new(develop::session::SppBase::window_of(mode.clone(), counts, &path, [at[0], at[1]]).with_view_fill(sess.view_fill()));
                    sess.add_window(window);
                    drop(sess);
                    send(JobResult::SppWindow { index, mode, rect: Some(at), seconds: t.elapsed().as_secs_f32() });
                }
                Ok(_) => send(JobResult::SppWindow { index, mode, rect: None, seconds: 0.0 }),
                Err(e) => {
                    eprintln!("spp window {index}: {e}");
                    send(JobResult::SppWindow { index, mode, rect: None, seconds: 0.0 });
                }
            }
        }
        Job::Spp { index, path, id, mode, cancel, prefetch, .. } => {
            let t = sysdirs::clock::Instant::now();
            // Own, smaller thread pool: the fast preview, opened in parallel,
            // keeps enough cores.
            // Only one base at a time: with fast browsing several full computations
            // (≈ 1 GB each) otherwise pile up – superseded ones abort immediately after waiting. The base of the
            // visible photo goes before one computed ahead (intent of the lane: front = visible, ahead = soon).
            // Test hook (only with GRAINEO_DATA_DIR): GRAINEO_TEST_BASE_DELAY_MS simulates a slow exact base (screenshots
            // of the time before it arrives, see `preview_hold.rs`)
            if let Some(ms) = crate::env::var_os("GRAINEO_DATA_DIR").and_then(|_| crate::env::var("GRAINEO_TEST_BASE_DELAY_MS").ok()).and_then(|v| v.parse::<u64>().ok()) {
                sysdirs::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let gate = pools::gate::SPP_BASE.lock();
            if cancel.is_cancelled() {
                drop(gate);
                note_cancelled("sigma base", &path, "before it started");
                if prefetch {
                    send(JobResult::SppFailed { index, error: crate::text::CANCELLED, prefetch });
                }
                return;
            }
            // the class of the file decides the chain (`develop::spp::working_key` reads it too); a key naming another
            // class was built without knowing the file (the browser's interface before the photo opened) – its base is
            // the file's, only filed under that key
            let prepared = develop::quattro::is_prepared_cached(&path);
            if prepared != mode.prepared {
                crate::log(&format!("sigma base: key names the {} class, the file is {} ({})", class_name(mode.prepared), class_name(prepared), path.display()));
            }
            // the way of the key decides where the base computes (Quattro/Classic: full chain; Merrill: the card only on
            // the fast way)
            let gpu = if prepared { develop::quattro_hi::gpu::Exec::for_engine(mode.engine).uses_card() } else { mode.engine == develop::SppEngine::Fast && pools::gpu_allowed() };
            crate::work_step::stage_here(if gpu { crate::text::key("Rauschminderung (Grafikkarte)") } else { crate::text::key("Rauschminderung (Prozessor)") });
            // computing time without the wait at the gate, for the operating mode's self-measurement (`perf_mode`)
            let probe = crate::perf_probe::Probe::start();
            let (result, hit, kept) = spp_pool().install(|| {
                (develop::diskcache::working_key(&path, &mode, cancel.flag()), develop::diskcache::last_was_hit(), develop::spp::last_was_kept())
            });
            if !hit && result.is_ok() {
                crate::perf_probe::simulate_slow(probe.seconds());
            }
            drop(gate);
            // black and white bases are cheap and not comparable; cancelled ones end with an error
            if let (Ok(counts), false, false) = (&result, mode.mono, cancel.is_cancelled()) {
                let mp = (counts.width * counts.height) as f64 / 1e6;
                let skip = if hit {
                    Some("cache hit")
                } else if kept && !prepared {
                    // Merrill from the kept preparation: only the noise reduction, not the whole base
                    Some("preparation kept")
                } else if mode.ai > 0 {
                    // the neural denoising is no measure of the Foveon pipeline's speed
                    Some("with AI denoise")
                } else if prepared {
                    // Quattro: the preparation is shared with opening (running in parallel or done before), so the
                    // time of this job varies between 0.7 and 2.7 s on the reference computer – not comparable
                    Some("Quattro, preparation shared with opening")
                } else {
                    None
                };
                send(JobResult::Measured(crate::perf_probe::Measured { work: crate::perf_probe::Work::SigmaBase { quattro: prepared }, megapixels: mp, seconds: probe.seconds(), gpu, skip: skip.map(str::to_string), foreign_load: probe.foreign_load() }));
            }
            crate::work_step::stage_here(crate::text::key("Vorschau erzeugen"));
            match result {
                Ok(counts) => {
                    if cancel.is_cancelled() {
                        note_cancelled("sigma base", &path, "computed, not installed");
                        return;
                    }
                    // without a photo: only the counts; the opened photo's session as it is now (gone: nothing to install)
                    let Some(id) = id else {
                        send(JobResult::SppCounts { index, mode, counts, seconds: t.elapsed().as_secs_f32() });
                        return;
                    };
                    let Some(session) = crate::docs::session(id) else {
                        if prefetch {
                            send(JobResult::SppFailed { index, error: crate::text::CANCELLED, prefetch });
                        }
                        return;
                    };
                    let t_base = t.elapsed();
                    let preview = install_spp_with_preview(&session, mode.clone(), counts);
                    if crate::env::var_os("GRAINEO_LOG").is_some() {
                        eprintln!("spp {index}: base {:.0?}, preview {:.0?}", t_base, t.elapsed() - t_base);
                    }
                    send(JobResult::SppReady { index, mode, preview: crate::docs::park(id, Arc::new(preview)), seconds: t.elapsed().as_secs_f32(), prefetch });
                }
                Err(_) if cancel.is_cancelled() && !prefetch => note_cancelled("sigma base", &path, "while computing"),
                Err(error) => send(JobResult::SppFailed { index, error: Text::message(error), prefetch }),
            }
        }
        Job::CameraJpeg { index, path, pair_raw } => {
            // the camera JPEG of a pair: the other version is its RAW, as the library's preview shows it (upright),
            // turned back like the RAW's own reference below
            if let Some((raw, key)) = pair_raw {
                if let Some((w, h, rgb)) = rawdev::host::get().stored_preview(key) {
                    let q = raw::RawFile::open(&raw).map(|f| crate::raw_open::layout(f.info.orientation)).unwrap_or(0);
                    let (width, height, rgb) = rotate_rgb(w as usize, h as usize, rgb, (4 - q) % 4);
                    send(JobResult::CameraJpeg { index, width, height, rgb });
                }
                return;
            }
            let kind = crate::image_kind::of(&path);
            if kind != crate::image_kind::ImageKind::Raw && kind != crate::image_kind::ImageKind::Foveon {
                return; // finished image: no embedded camera JPEG
            }
            if kind == crate::image_kind::ImageKind::Raw {
                // embedded camera JPEG, back in sensor orientation (the display rotates itself)
                let q = raw::RawFile::open(&path).map(|f| crate::raw_open::layout(f.info.orientation)).unwrap_or(0);
                if let Some((w, h, rgb)) = rawdev::host::get().camera_preview(&path, PREVIEW_EDGE as u32) {
                    let (width, height, rgb) = rotate_rgb(w as usize, h as usize, rgb, (4 - q) % 4);
                    send(JobResult::CameraJpeg { index, width, height, rgb });
                }
                return;
            }
            if let Some((width, height, rgb)) = embedded_rgb(&path, true, PREVIEW_EDGE as u32) {
                send(JobResult::CameraJpeg { index, width, height, rgb });
            }
        }
        Job::Stats { index, id, rect } => {
            let Some(session) = crate::docs::get(id).and_then(|e| e.session) else { return };
            // the raw data and calibration are shared: the session is locked only to clone the handles
            let (raw, cal) = {
                let sess = session.lock().unwrap_or_else(|e| e.into_inner());
                (sess.raw_shared(), sess.cal.clone())
            };
            let stats = develop::analysis::region_stats(&raw, &cal, rect);
            send(JobResult::Stats { index, rect, stats });
        }
        Job::Release { id, shown, forget } => {
            let entry = crate::docs::get(id).unwrap_or_default();
            let previews = crate::docs::previews(id);
            if forget {
                crate::docs::forget(id);
            }
            if shown.is(id) {
                return;
            }
            if let Some(doc) = entry.foreign {
                doc.release_memory();
            }
            if let Some(s) = entry.session {
                // (a denoised base half done goes on in the background)
                if let Some((previews, _)) = &previews {
                    rawdev::ai_denoise::leave(&previews.path);
                }
                timed_session_lock(&s).release_heavy();
            }
        }
        Job::ChartScene { index, image, id, settings } => {
            let result = match crate::docs::previews(id) {
                Some((previews, cal)) => crate::chart_scene::scene(&previews, &cal, &settings),
                None => Err(Text::of("Das Foto ist nicht mehr geöffnet")),
            };
            send(JobResult::ChartScene { index, image, result });
        }
        Job::Auto { index, id, task, full_size, out_hist, settings } => {
            let Some((previews, cal)) = crate::docs::previews(id) else {
                send(JobResult::Auto { index, task, before: settings, outcome: Err(crate::text::CANCELLED) });
                return;
            };
            let src = crate::auto::AutoSource { previews: &previews, cal: &cal, full_size, out_hist: out_hist.as_ref() };
            let outcome = crate::auto::auto_task(task, &src, &settings);
            send(JobResult::Auto { index, task, before: settings, outcome });
        }
        Job::ExportLayers { id, dir, flat_field } => {
            let Some(session) = crate::docs::session(id) else {
                send(JobResult::LayersExported { result: Err(Text::of("abgebrochen")) });
                return;
            };
            let (raw, cal, path) = {
                let sess = session.lock().unwrap_or_else(|e| e.into_inner());
                (sess.raw_shared(), sess.cal.clone(), sess.path.clone())
            };
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let result = sysdirs::vfs::create_dir_all(&dir)
                .and_then(|_| develop::analysis::export_layers(&raw, &cal, &dir, &stem, flat_field))
                .map(|_| dir)
                .map_err(Text::message);
            send(JobResult::LayersExported { result });
        }
        Job::HoverRender { index, id, stand, settings, supersede } => {
            // A hover preview is a crop-class computation (2.8 MP): it takes the crops' gate, one at a time, so that a
            // storm of hovers slows no crop. With `supersede` only the newest hover of the photo computes: an older one
            // still waiting answers `HoverSuperseded` (whoever waited for it forgets the request).
            let key = supersede.then(|| hover_key(&Origin::Data(id)));
            let Some(_gate) = pools::gate::RENDER_REGION.acquire(pools::intent(), key).taken() else {
                send(JobResult::HoverSuperseded { index, settings });
                return;
            };
            // previews moved on since sending: outdated, asked again (as superseded)
            let Some((previews, cal)) = crate::docs::previews_at(id, stand) else {
                send(JobResult::HoverSuperseded { index, settings });
                return;
            };
            // the browser's core computes on the processor (a film at 2.8 MP took 12 s and kept the look chosen
            // meanwhile waiting at the gates): the pointer's preview is a smaller image there
            let edge = (supersede && pools::platform::memory_is_address_space()).then_some(BROWSER_HOVER_EDGE);
            if let Some(doc) = &previews.foreign {
                let img = match edge {
                    Some(edge) => doc.render_stage(&doc.small(&settings, edge), &settings),
                    None => doc.render_preview(&settings),
                };
                send(JobResult::HoverRendered { index, settings, width: img.width, height: img.height, rgb: img.to_rgb8() });
                return;
            }
            let preview = developed_preview(&previews, &settings);
            let small = edge.and_then(|edge| preview.scaled(&cal, edge));
            let img = small.as_ref().unwrap_or(preview).render(&cal, &settings);
            send(JobResult::HoverRendered { index, settings, width: img.width, height: img.height, rgb: img.to_rgb8() });
        }
        Job::FilmThumbs { index, id, settings, modes, latest, background } => {
            match crate::docs::previews(id) {
                Some((previews, cal)) => film_thumbs(index, &previews, &cal, &settings, &latest, &modes, background, send),
                None => send(JobResult::FilmThumbs { index, key: latest.key(), thumbs: Vec::new(), end: true, background }),
            }
        }
        Job::Variants { index, id, list, key } => {
            let Some((previews, cal)) = crate::docs::previews(id) else {
                send(JobResult::Variants { index, key, images: Vec::new() });
                return;
            };
            let mut images = Vec::new();
            let mut cache = StageCache::default();
            for (name, s) in list {
                let r = render_cached(&mut cache, &previews, &cal, &s, 220, false);
                let (w, h, rgb) = shrink_staged(&r, 220);
                images.push(upright(name, w, h, rgb, r.orientation));
            }
            send(JobResult::Variants { index, key, images });
        }
        Job::Contact { index, id, rows, key, target } => {
            let Some((previews, cal)) = crate::docs::previews(id) else {
                send(JobResult::Contact { index, key, row: 0, fields: Vec::new(), end: true, target });
                return;
            };
            let last = rows.len().saturating_sub(1);
            // Grid cells with the same stage share the scaled image (once per job)
            let mut cache = StageCache::default();
            for (n, (row, fields)) in rows.into_iter().enumerate() {
                let mut finished = Vec::new();
                for (column, s) in fields {
                    let r = render_cached(&mut cache, &previews, &cal, &s, 380, true);
                    let q = r.orientation;
                    let (w, h, rgb) = if target != ContactTarget::Paper {
                        let img = develop::film::apply_border(develop::geometry::apply(r.img, &s, q), &s.film);
                        shrink_to_target(&img, r.ratio, 380)
                    } else {
                        let img = develop::geometry::apply(r.img, &s, q);
                        shrink_to_target(&img, r.ratio, 380)
                    };
                    finished.push((column, w, h, rgb));
                }
                send(JobResult::Contact { index, key, row, fields: finished, end: n == last, target });
            }
        }
        Job::PreviewLoad { job } => {
            send(JobResult::PreviewLoaded { key: job.key, level: job.level, result: crate::preview_maker::load(&job) });
        }
        Job::ReadHeaders { files } => {
            let items = files.into_iter().map(|(path, format)| {
                let c = raw::header::read_header(&path, &format);
                (path, c)
            }).collect();
            send(JobResult::Headers { items });
        }
        Job::WbProbe { index, id, stand, request } => {
            let answer = crate::docs::previews(id).map(|(previews, cal)| crate::wb_probe::probe(&previews, &cal, &request));
            send(JobResult::WbProbe { index, doc: id, stand, request, answer });
        }
        Job::Edges { index, id, base } => {
            let segments = crate::docs::previews(id).map(|(p, _)| develop::upright::detect(&p.developed.lin, &base)).unwrap_or_default();
            send(JobResult::Edges { index, segments });
        }
        Job::FillAhead { id, settings } => crate::fill_ahead::run(id, &settings),
        Job::RawClip { path, source, cancel } => {
            let t = sysdirs::clock::Instant::now();
            let map = crate::raw_clip::make(&path, &source, &|| cancel.is_cancelled());
            crate::log(&format!("raw clip map {}: {} in {} ms", path.display(), if map.is_some() { "made" } else { "none" }, t.elapsed().as_millis()));
            send(JobResult::RawClip { path, map });
        }
        Job::FilmCatalog => {
            let t = sysdirs::clock::Instant::now();
            let (films, papers) = develop::film::read_catalog();
            crate::log(&format!("film catalogue: {} films, {} papers in {} ms", films.len(), papers.len(), t.elapsed().as_millis()));
            send(JobResult::FilmCatalog { films, papers });
        }
        Job::OpenAlt { ticket, path, settings } => {
            send(JobResult::AltOpened { ticket, result: crate::binning_alt::open(&path, &settings) });
        }
        Job::AutoFiles { autos, items, cancel } => {
            let delay = crate::env::var_os("GRAINEO_DATA_DIR").and(crate::env::var("GRAINEO_AUTO_LIBRARY_DELAY_MS").ok()).and_then(|v| v.parse::<u64>().ok());
            for (n, (path, before)) in items.into_iter().enumerate() {
                if cancel.is_cancelled() {
                    break;
                }
                if let Some(ms) = delay {
                    sysdirs::thread::sleep(std::time::Duration::from_millis(ms));
                }
                let keep_going = || !cancel.is_cancelled();
                let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| auto_for_file(&autos, &path, &before, keep_going))) {
                    // cancelled while loading: not counted as a fault
                    Ok(Err(_)) if cancel.is_cancelled() => break,
                    // the reason without the path (one short line; the file name is named beside it)
                    Ok(r) => r.map_err(|e| e.replace(&format!("{}: ", path.display()), "")),
                    Err(_) => Err("interner Fehler".into()),
                };
                send(JobResult::AutoFile { n, result });
            }
            send(JobResult::AutoFilesEnd);
        }
        Job::Thumbnails { images, latest, large, visible: _ } => {
            let tile = |previews: &Previews, cal: &develop::Calibration, s: &Settings| {
                let edge = rawdev::host::get().small_preview_edge() as usize;
                let r = render_cached(&mut StageCache::default(), previews, cal, s, edge, true);
                let img = develop::geometry::apply(r.img, s, r.orientation);
                THUMBS_RENDERED.fetch_add(1, Ordering::Relaxed);
                shrink_to_target(&img, r.ratio, edge)
            };
            for (image, file, path, s, opened) in images {
                let is_current = || latest.is_latest();
                if !is_current() {
                    return;
                }
                // opened already (the photo on screen, a preloaded neighbour): its document, not the file again (when the
                // interface let it go in the meantime, the file is opened as for any other photo)
                if let Some((previews, cal)) = opened.and_then(crate::docs::previews) {
                    let lacks_ai = lacks_denoising(&previews, &s);
                    let shown = if lacks_ai { without_denoising(&s) } else { s.clone() };
                    send(JobResult::Thumbnail { image, file, rgb: tile(&previews, &cal, &shown), lacks_ai });
                    if large {
                        send(JobResult::LargePreview { file, path: path.clone(), settings: s.clone() });
                    }
                    continue;
                }
                // the neural denoising is never computed for a tile: without its image the tile shows everything else
                // the settings say, and is made again when the image is there
                let sigma_lacks = rawdev::ai_denoise::sigma_pending(&path, &s);
                let opened_as = if sigma_lacks { without_denoising(&s) } else { s.clone() };
                match load_for_tile(&path, &opened_as, is_current) {
                    // a merged photo that is not computed yet (its reference frame stands in): no picture – the grid
                    // preview of a merged photo is never made from a single exposure
                    Ok(Some(l)) if l.previews.foreign.as_ref().is_some_and(|d| d.stands_in()) => send(JobResult::Thumbnail { image, file, rgb: (0, 0, Vec::new()), lacks_ai: false }),
                    Ok(Some(mut l)) => {
                        let lacks_ai = sigma_lacks || (l.previews.foreign.is_some() && lacks_denoising(&l.previews, &s));
                        let wanted = s;
                        let s = if lacks_ai { without_denoising(&wanted) } else { wanted.clone() };
                        if s.spp_key(&path).ai > 0 && l.previews.foreign.is_none() {
                            exact_base(&mut l, &s);
                        } else {
                            exact_base_if_rough(&mut l, &s);
                        }
                        // the base failed: no tile from the rough fast preview, the old one stays
                        if !crate::preview_hold::render_keepable(&l, &s) {
                            crate::log(&format!("preview after multi-edit {}: no exact base, the tile stays as it is", path.display()));
                            send(JobResult::Thumbnail { image, file, rgb: (0, 0, Vec::new()), lacks_ai: false });
                            continue;
                        }
                        send(JobResult::Thumbnail { image, file, rgb: tile(&l.previews, &l.cal, &s), lacks_ai });
                        if large {
                            send(JobResult::LargePreview { file, path: path.clone(), settings: wanted });
                        }
                    }
                    // no picture: still reported, so the next part of the previews follows
                    Ok(None) => send(JobResult::Thumbnail { image, file, rgb: (0, 0, Vec::new()), lacks_ai: false }),
                    Err(e) => {
                        crate::log(&format!("preview after multi-edit {}: {e}", path.display()));
                        send(JobResult::Thumbnail { image, file, rgb: (0, 0, Vec::new()), lacks_ai: false });
                    }
                }
            }
        }
        Job::SceneDistribution { index, id, settings, key } => {
            let Some((previews, cal)) = crate::docs::previews(id) else {
                send(JobResult::SceneDistribution { index, key, bins: Vec::new() });
                return;
            };
            let scene = if let Some(doc) = &previews.foreign {
                let st = doc.small(&settings, 240);
                doc.film_scene(&st, &settings).0
            } else {
                let preview = match &previews.spp {
                    Some(spp) if Session::uses_spp(&settings) => spp,
                    _ => &previews.developed,
                };
                preview.film_scene(&cal, &settings, 240).0
            };
            let mut bins = vec![0u32; 28];
            for p in scene.data.chunks_exact(3) {
                let y = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
                let ev = (y.max(1e-6) / 0.184).log2();
                let i = ((ev + 8.0) * 2.0).floor().clamp(0.0, 27.0) as usize;
                bins[i] += 1;
            }
            send(JobResult::SceneDistribution { index, key, bins });
        }
        Job::Camf { index, path } => {
            let camf = x3f::X3fFile::open(&path).and_then(|f| f.camf()).map(Arc::new).map_err(Text::message);
            send(JobResult::Camf { index, camf });
        }
        Job::ExportOriginal { items, dir, sidecars, names } => {
            let total = items.len();
            let host = rawdev::host::get();
            let mut errors = 0;
            let mut skipped = 0;
            for (i, (path, image, pair)) in items.into_iter().enumerate() {
                export_hold_while_paused();
                if EXPORT_CANCEL.load(Ordering::SeqCst) {
                    send(JobResult::ExportProgress { done: total, total, message: crate::text!("abgebrochen nach {i} von {total}", i = i, total = total), failed: None, written: None });
                    enter_exports();
                    return;
                }
                // the readable original (Apple Photos: fetched, named as there) and the camera JPEG of a pair
                let photo = host.original_source(&path, image);
                let pair = pair.and_then(|j| host.original_of_image(j));
                // the planned name (pattern, subfolder) with the original's extension
                let (target_dir, photo) = match names.get(i) {
                    Some(rel) => (dir.join(rel.parent().unwrap_or(std::path::Path::new(""))), photo.map(|mut p| {
                        let ext = std::path::Path::new(&p.name).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                        p.name = format!("{}{ext}", rel.file_name().unwrap_or_default().to_string_lossy());
                        p
                    })),
                    None => (dir.clone(), photo),
                };
                // "next to the original" plans absolute names: each folder is checked like the export folder
                let photo = match photo {
                    Ok(p) if target_dir.is_absolute() && names.get(i).is_some_and(|r| r.is_absolute()) => host.check_write_target(&target_dir).map(|_| p),
                    other => other,
                };
                // originals never change: "overwrite if changed" keeps an existing copy like "skip"
                if matches!(names.collision, crate::export_names::Collision::Skip | crate::export_names::Collision::OverwriteIfChanged) {
                    if let Ok(p) = &photo {
                        if sysdirs::vfs::symlink_metadata(target_dir.join(&p.name)).is_ok() {
                            skipped += 1;
                            let done = i + 1;
                            let message = if done == total { finished_message(total, skipped, &dir) } else { crate::text!("{a} übersprungen: gibt es schon", a = &p.name) };
                            send(JobResult::ExportProgress { done, total, message, failed: None, written: None });
                            continue;
                        }
                    }
                }
                let result = photo.and_then(|p| host.export_original(&p, pair.as_ref(), &target_dir, sidecars));
                let stem = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let (message, failed, written) = match result {
                    Ok(w) => {
                        take_in_library(w.first(), image);
                        (crate::text!("{a} gespeichert", a = w.first().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy()), None, w.first().cloned())
                    }
                    Err(e) => {
                        errors += 1;
                        (crate::text!("Fehler bei {stem}: {e}", stem = stem, e = e), Some(path.clone()), None)
                    }
                };
                let done = i + 1;
                let message = if done == total && errors == 0 { finished_message(total, skipped, &dir) } else { message };
                send(JobResult::ExportProgress { done, total, message, failed, written });
            }
            if total == 0 {
                send(JobResult::ExportProgress { done: 0, total: 0, message: Text::default(), failed: None, written: None });
            }
            enter_exports();
        }
        Job::Export { items, format, engine, dir, gain_map, allow_missing_profiles, as_print, color_space, options, names } => {
            crate::export_job::run(crate::export_job::Batch { items, format, engine, dir, gain_map, allow_missing_profiles, as_print, color_space, options, names }, send);
            enter_exports();
        }
    }
}

/// Note an exported file for the library (`library::export_pending`); it joins it after the batch
/// ([`enter_exports`]). The export itself never waits for the library.
pub(crate) fn take_in_library(written: Option<&PathBuf>, image: i64) {
    let Some(p) = written else { return };
    if let Err(e) = rawdev::host::get().export_take_in(p, image) {
        eprintln!("export {}: not noted for the library: {e}", p.display());
    }
}

/// The batch has ended: its files join the library when they lie in one of its folders. What fails stays noted and is
/// entered later.
fn enter_exports() {
    if let Err(e) = rawdev::host::get().export_batch_ended() {
        eprintln!("export: files not entered into the library yet: {e}");
    }
}

/// Closing message of an export without errors.
pub(crate) fn finished_message(total: usize, skipped: usize, dir: &std::path::Path) -> Text {
    if skipped == 0 {
        crate::text!("fertig – {total} Foto(s) in {a}", total = total, a = dir.display())
    } else {
        crate::text!("fertig – {n} gespeichert, {b} übersprungen (gibt es schon) in {a}", n = total - skipped, b = skipped, a = dir.display())
    }
}

/// Do two paths name the same file (also through links or a different spelling)?
pub(crate) fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (sysdirs::vfs::canonicalize(a), sysdirs::vfs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// The existing file `target` goes to the trash (system trash, on network drives the drive's own trash folder).
pub(crate) fn trash_one(target: &std::path::Path) -> Result<(), String> {
    rawdev::host::get().trash(target)
}

/// "Overwrite": the finished side file `finished` takes the name `target`; an existing file there is handed to
/// `discard` first (the trash) – never deleted. If that fails, the old file stays and the export gets a free name.
pub(crate) fn replace_with_side_file(finished: &std::path::Path, target: &std::path::Path, discard: &dyn Fn(&std::path::Path) -> Result<(), String>) -> Result<PathBuf, Text> {
    if sysdirs::vfs::symlink_metadata(target).is_ok() {
        // failed: the old file stays, `publish_side_file` takes the next free name
        let _ = discard(target);
    }
    publish_side_file(finished, target)
}

/// A photo ready for output (export, print): the file to develop, its file stem and the settings for the full development.
pub struct OutputSource {
    pub path: PathBuf,
    /// the file its shooting data come from: the original when it is on this Mac, also for Apple's edited version
    pub shot: PathBuf,
    pub stem: String,
    pub settings: Settings,
}

/// First step of every output (export, print): the file the photo is, the same as on screen (Apple Photos: from iCloud
/// if necessary, never a small preview), with its name there (IMG_1234), the view "developed", the darkroom border only with `with_border` ("as print"),
/// film profiles checked. Err: message for the user.
pub fn output_source(path: &std::path::Path, settings: Settings, image: i64, with_border: bool, allow_missing_profiles: bool) -> Result<OutputSource, Text> {
    let host = rawdev::host::get();
    let apple = host.in_photos_library(path);
    let apple_name = if apple { host.original_name(image) } else { None };
    let stem = apple_name.as_deref().map(std::path::Path::new).unwrap_or(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let file = host.photo_file(path).map_err(|e| crate::text!("Fehler bei {stem}: {reason}", stem = stem.clone(), reason = e))?;
    let shot = if apple && path.is_file() { path.to_path_buf() } else { file.clone() };
    let mut s = Settings { view: View::Developed, ..settings };
    if !with_border {
        s = crate::output::without_border(s);
    }
    let settings = rawdev::film_profiles::for_export(&s, allow_missing_profiles).map_err(Text::message)?;
    Ok(OutputSource { path: file, shot, stem, settings })
}

/// The neural denoising of a Sigma photo before its output with `engine` ([`rawdev::ai_denoise::ensure_sigma`]).
pub(crate) fn ensure_sigma_for(sess: &Session, s: &Settings, engine: Engine, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    if develop::export::engine_for(sess, s, engine) != Engine::Spp {
        return Ok(());
    }
    rawdev::ai_denoise::ensure_sigma(sess, s, keep_going)
}

/// Longest edge of the photo a small output ([`crate::picture::Size::Fitted`]) is developed from (before crop and
/// rotation).
pub const OUTPUT_SMALL_EDGE: usize = rawdev::PREVIEW_EDGE;

/// Renames the finished side file `finished` to the destination name without overwriting anything. If the name
/// is taken in the meantime, the next free one is used ("Name-2.jpg" …). Returns: the final path.
pub(crate) fn publish_side_file(finished: &std::path::Path, desired: &std::path::Path) -> Result<PathBuf, Text> {
    for _ in 0..50 {
        let target = free_target_name(desired)?;
        match rawdev::host::get().rename_no_replace(finished, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(crate::text!("Zieldatei: {e}", e = e)),
        }
    }
    Err(Text::of("Kein freier Dateiname"))
}

/// Destination path that does not exist yet (not even a broken link): the requested one, otherwise "Name-2", "Name-3" …
/// Nothing is overwritten or deleted.
pub fn free_target_name(out: &std::path::Path) -> Result<PathBuf, Text> {
    free_target_name_where(out, &|_| false)
}

/// [`free_target_name`] with names that count as taken although no file is there (`reserved`: the path of a merged
/// photo without a file).
pub fn free_target_name_where(out: &std::path::Path, reserved: &dyn Fn(&std::path::Path) -> bool) -> Result<PathBuf, Text> {
    let is_free = |p: &std::path::Path| match sysdirs::vfs::symlink_metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(!reserved(p)),
        Err(e) => Err(crate::text!("Zieldatei nicht prüfbar: {e}", e = e)),
        Ok(_) => Ok(false),
    };
    if is_free(out)? {
        return Ok(out.to_path_buf());
    }
    let stem = out.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let extension = out.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 2..1000 {
        let p = out.with_file_name(format!("{stem}-{n}{extension}"));
        if is_free(&p)? {
            return Ok(p);
        }
    }
    Err(Text::of("Kein freier Dateiname"))
}

/// Camera capture time (seconds since 1970, without time zone – the camera stores its configured local time) as a
/// date text (`2026-10-27T14:03`); the interface shows it in the format of its language ("27.10.2026 14:03").
pub fn camera_time(t: i64) -> Text {
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Calendar date from days since 1970 (H. Hinnant, "civil_from_days")
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Text::DateTime(format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}", secs / 3600, secs % 3600 / 60))
}

/// Downscale 8-bit RGB to at most `edge` pixels edge length (area average).
fn shrink_rgb(rgb: &[u8], w: usize, h: usize, edge: usize) -> (usize, usize, Vec<u8>) {
    let k = w.max(h).div_ceil(edge.max(1)).max(1);
    let (tw, th) = ((w / k).max(1), (h / k).max(1));
    let mut out = vec![0u8; tw * th * 3];
    for y in 0..th {
        for x in 0..tw {
            let mut acc = [0u32; 3];
            for dy in 0..k {
                for dx in 0..k {
                    let i = ((y * k + dy) * w + x * k + dx) * 3;
                    for c in 0..3 {
                        acc[c] += rgb[i + c] as u32;
                    }
                }
            }
            for c in 0..3 {
                out[(y * tw + x) * 3 + c] = (acc[c] / (k * k) as u32) as u8;
            }
        }
    }
    (tw, th, out)
}

/// One 100 % crop of the film shelf. `None`: the full resolution is not there yet (other cameras: the full detail
/// stage; Sigma: the base or a free session) – nothing is computed ahead for the shelf, it waits for the whole image.
/// Rotate a thumbnail (key, width, height, RGB) into camera orientation.
fn upright(k: String, w: usize, h: usize, rgb: Vec<u8>, q: u8) -> (String, usize, usize, Vec<u8>) {
    let (w, h, rgb) = rotate_rgb(w, h, rgb, q);
    (k, w, h, rgb)
}

/// Metadata into the exported file as chosen in the export dialog ([`develop::export::Metadata`]):
/// shooting data of the original (for X3F from the X3F properties) and the copyright given at import;
/// with "All" also stars, label, keywords (without names of people), title and caption from the library (read only);
/// the location only with `options.gps`. Never serial numbers.
/// Returns the report (log) and a note for the export message when something chosen could not go into the file (the
/// export itself goes on).
/// The contact sheet shows the same crop, angle and orientation as the large photo.
/// Focal length of an X3F/X3I for the summary line: the real one (property FLENGTH, "50" or "50.0"), the 35 mm
/// equivalent only when that is missing.
fn sigma_focal(real: Option<&str>, equivalent: Option<&str>) -> String {
    let tidy = |v: &str| v.trim().parse::<f64>().map_or_else(|_| v.trim().to_string(), |f| if f.fract().abs() < 0.05 { format!("{f:.0}") } else { format!("{f:.1}") });
    real.filter(|v| !v.trim().is_empty()).or(equivalent.filter(|v| !v.trim().is_empty())).map_or_else(|| "–".to_string(), tidy)
}

#[cfg(test)]
mod sigma_focal_tests {
    #[test]
    fn the_real_focal_length() {
        use super::sigma_focal;
        assert_eq!(sigma_focal(Some("50.0"), Some("66")), "50");
        assert_eq!(sigma_focal(Some(" 30 "), Some("45")), "30");
        assert_eq!(sigma_focal(None, Some("66")), "66");
        assert_eq!(sigma_focal(Some("4.5"), None), "4.5");
        assert_eq!(sigma_focal(None, None), "–");
    }
}

#[cfg(test)]
fn contact_preview(img: develop::Rgb16, settings: &Settings, orientation: u8) -> (usize, usize, Vec<u8>) {
    let img = develop::geometry::apply(img, settings, orientation);
    shrink_rgb(&img.to_rgb8(), img.width, img.height, 380)
}

// ---- Small views compute small: Variants, contact sheet, thumbnails, print ----

/// Longest edge of the stage a small view is computed at: twice the target, divided by the crop share
/// (a strongly cropped photo needs more pixels to stay sharp), at most [`PREVIEW_EDGE`].
fn render_edge(target: usize, s: &Settings) -> usize {
    (((2 * target) as f32 / crop_share(s)).ceil() as usize).min(PREVIEW_EDGE)
}

/// The stage never falls below this edge: the target itself (with crop: target / share).
fn min_render_edge(target: usize, s: &Settings) -> usize {
    ((target as f32 / crop_share(s)).ceil() as usize).min(PREVIEW_EDGE)
}

fn crop_share(s: &Settings) -> f32 {
    s.crop[2].min(s.crop[3]).max(0.01)
}

/// Integer divisor that brings the stage closest to `want_edge` but never below `min_edge`.
fn stage_divisor(long_edge: usize, want_edge: usize, min_edge: usize) -> usize {
    let nearest = (long_edge as f64 / want_edge.max(1) as f64).round() as usize;
    nearest.clamp(1, (long_edge / min_edge.max(1)).max(1))
}

/// Value for `Preview::scaled(max_edge)` that yields exactly [`stage_divisor`].
fn stage_edge(long_edge: usize, want_edge: usize, min_edge: usize) -> usize {
    long_edge.div_ceil(stage_divisor(long_edge, want_edge, min_edge))
}

/// Does this view compute small? Not-Sigma always; Sigma only with film (without film unchanged).
fn computes_small(previews: &Previews, s: &Settings) -> bool {
    previews.foreign.is_some() || s.film.is_active()
}

/// Result of a small render: image at stage size, camera orientation, factor full preview / stage (1 = no stage).
struct Staged {
    img: develop::Rgb16,
    orientation: u8,
    ratio: f32,
}

/// Scaled stages already made in this job (once per job and stage).
#[derive(Default)]
struct StageCache {
    sigma: Vec<(bool, usize, Arc<Preview>)>,
    foreign: Vec<(usize, Arc<rawdev::Stage>, Arc<rawdev::Stage>)>,
}

fn render_cached(cache: &mut StageCache, previews: &Previews, cal: &develop::Calibration, s: &Settings, target: usize, cropped: bool) -> Staged {
    let own;
    let sc = if cropped { s } else { own = Settings { crop: [0.5, 0.5, 1.0, 1.0], ..s.clone() }; &own };
    if let Some(doc) = &previews.foreign {
        let base = doc.preview_stage(s);
        let long = base.w.max(base.h);
        let edge = render_edge(target, sc);
        if !computes_small(previews, s) || edge >= long {
            return Staged { img: doc.render_preview(s), orientation: doc.orientation, ratio: 1.0 };
        }
        let st = match cache.foreign.iter().find(|(e, b, _)| *e == edge && Arc::ptr_eq(b, &base)) {
            Some((_, _, st)) => st.clone(),
            None => {
                let st = Arc::new(doc.small(s, edge));
                cache.foreign.push((edge, base.clone(), st.clone()));
                st
            }
        };
        let ratio = long as f32 / st.w.max(st.h) as f32;
        return Staged { img: doc.render_stage(&st, s), orientation: doc.orientation, ratio };
    }
    let use_spp = previews.spp.is_some() && Session::uses_spp(s);
    let preview: &Arc<Preview> = match &previews.spp {
        Some(spp) if use_spp => spp,
        _ => &previews.developed,
    };
    if computes_small(previews, s) {
        let long = preview.lin.width.max(preview.lin.height);
        let max_edge = stage_edge(long, render_edge(target, sc), min_render_edge(target, sc));
        if long.div_ceil(max_edge) > 1 {
            let scaled = match cache.sigma.iter().find(|(u, e, _)| *u == use_spp && *e == max_edge) {
                Some((_, _, p)) => Some(p.clone()),
                None => preview.scaled(cal, max_edge).map(|p| {
                    let p = Arc::new(p);
                    cache.sigma.push((use_spp, max_edge, p.clone()));
                    p
                }),
            };
            if let Some(p) = scaled {
                let ratio = long as f32 / p.lin.width.max(p.lin.height) as f32;
                return Staged { img: p.render(cal, s), orientation: cal.orientation, ratio };
            }
        }
    }
    Staged { img: preview.render(cal, s), orientation: cal.orientation, ratio: 1.0 }
}

/// One render as today's jobs did it, but at the small stage where that is allowed (the jobs use `render_cached`).
#[cfg(test)]
fn render_at(previews: &Previews, cal: &develop::Calibration, s: &Settings, target: usize) -> (develop::Rgb16, u8) {
    let r = render_cached(&mut StageCache::default(), previews, cal, s, target, true);
    (r.img, r.orientation)
}

/// Area average to exactly `w × h` (fractions of source pixels weighted), 8-bit RGB.
fn area_to(rgb: &[u8], sw: usize, sh: usize, w: usize, h: usize) -> Vec<u8> {
    let (sx, sy) = (sw as f64 / w as f64, sh as f64 / h as f64);
    let mut out = vec![0u8; w * h * 3];
    for y in 0..h {
        let (y0, y1) = (y as f64 * sy, (y + 1) as f64 * sy);
        for x in 0..w {
            let (x0, x1) = (x as f64 * sx, (x + 1) as f64 * sx);
            let mut acc = [0f64; 3];
            let mut wsum = 0f64;
            for yy in (y0.floor() as usize)..(y1.ceil() as usize).min(sh) {
                let wy = (y1.min((yy + 1) as f64) - y0.max(yy as f64)).max(0.0);
                for xx in (x0.floor() as usize)..(x1.ceil() as usize).min(sw) {
                    let wx = (x1.min((xx + 1) as f64) - x0.max(xx as f64)).max(0.0);
                    let i = (yy * sw + xx) * 3;
                    for c in 0..3 {
                        acc[c] += rgb[i + c] as f64 * wx * wy;
                    }
                    wsum += wx * wy;
                }
            }
            for c in 0..3 {
                out[(y * w + x) * 3 + c] = (acc[c] / wsum.max(1e-9)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Final size like today's whole-number shrink of the full preview: its size is `ratio` times the image,
/// divided by `ceil(longest edge / target)`. Without a stage (`ratio` 1) exactly today's path.
fn shrink_to_target(img: &develop::Rgb16, ratio: f32, target: usize) -> (usize, usize, Vec<u8>) {
    let rgb = img.to_rgb8();
    if ratio <= 1.0 {
        return shrink_rgb(&rgb, img.width, img.height, target);
    }
    let (fw, fh) = (((img.width as f32 * ratio).round() as usize).max(1), ((img.height as f32 * ratio).round() as usize).max(1));
    let k = fw.max(fh).div_ceil(target.max(1)).max(1);
    let (w, h) = ((fw / k).max(1), (fh / k).max(1));
    let (w, h) = (w.min(img.width), h.min(img.height));
    (w, h, area_to(&rgb, img.width, img.height, w, h))
}

fn shrink_staged(r: &Staged, target: usize) -> (usize, usize, Vec<u8>) {
    shrink_to_target(&r.img, r.ratio, target)
}

#[cfg(test)]
mod contact_tests {
    use super::*;
    fn color_patches() -> develop::Rgb16 {
        let mut data = Vec::new();
        for _y in 0..60 { for x in 0..100 { data.extend(if x < 70 { [65535, 0, 0] } else { [0, 0, 65535] }); } }
        develop::Rgb16 { width: 100, height: 60, data }
    }
    #[test]
    fn render_edge_is_twice_target() {
        assert_eq!(render_edge(220, &Settings::default()), 440);
    }
    #[test]
    fn render_edge_grows_with_crop() {
        let s = Settings { crop: [0.5, 0.5, 0.25, 0.25], ..Default::default() };
        assert_eq!(render_edge(220, &s), 1760);
    }
    #[test]
    fn render_edge_is_capped() {
        let s = Settings { crop: [0.5, 0.5, 0.01, 0.01], ..Default::default() };
        assert_eq!(render_edge(220, &s), PREVIEW_EDGE);
    }
    #[test]
    fn very_small_crop_uses_preview_size() {
        // 1 % crop: the stage would exceed the preview, so there is no smaller stage (same pixel count as today)
        let s = Settings { crop: [0.5, 0.5, 0.01, 0.01], ..Default::default() };
        for long in [1176usize, 2352, 2400] {
            assert_eq!(stage_divisor(long, render_edge(220, &s), min_render_edge(220, &s)), 1, "long {long}");
        }
    }
    #[test]
    fn stage_is_never_smaller_than_target() {
        for long in [1176usize, 1568, 2352, 2400] {
            for target in [220usize, 380, 600, 800, 1200] {
                for share in [1.0f32, 0.5, 0.25, 0.1] {
                    let s = Settings { crop: [0.5, 0.5, share, share], ..Default::default() };
                    let max_edge = stage_edge(long, render_edge(target, &s), min_render_edge(target, &s));
                    let k = long.div_ceil(max_edge).max(1);
                    assert!(k <= stage_divisor(long, render_edge(target, &s), min_render_edge(target, &s)));
                    let need = min_render_edge(target, &s);
                    if need <= long {
                        assert!(long / k >= need, "long {long} target {target} share {share}: stage {}", long / k);
                    }
                }
            }
        }
        assert_eq!(stage_divisor(2352, 440, 220), 5);
        assert_eq!(stage_divisor(2352, 1200, 600), 2);
    }
    #[test]
    fn shrink_to_target_matches_todays_size() {
        // Stage 470 px of a 2352 px preview (ratio 5.004), target 220: today 2352 / ceil(2352/220)=11 -> 213 px
        let img = develop::Rgb16 { width: 470, height: 313, data: vec![30000; 470 * 313 * 3] };
        let (w, h, rgb) = shrink_to_target(&img, 2352.0 / 470.0, 220);
        assert_eq!((w, h), (213, 142));
        assert_eq!(rgb.len(), w * h * 3);
        assert!(rgb.iter().all(|&v| v == (30000u32 >> 8) as u8 || v == ((30000f32 / 257.0).round() as u8)));
        // without stage: exactly the old path
        let (w, h, _) = shrink_to_target(&img, 1.0, 220);
        assert_eq!((w, h), (470 / 3, 313 / 3));
    }
    #[test]
    fn stale_contact_completion_stays_deliverable_after_list_change() {
        let mut result = JobResult::Contact { index: 99, key: 42, row: 0, fields: Vec::new(), end: true, target: ContactTarget::Paper };
        assert!(result.index_mut().is_none(), "completion must not be discarded at an old list position");
    }
    #[test]
    fn preview_shows_chosen_crop_and_orientation() {
        let s = Settings { crop: [0.2, 0.5, 0.3, 1.0], ..Default::default() };
        let (w, h, rgb) = contact_preview(color_patches(), &s, 0);
        assert_eq!((w, h), (30, 60));
        assert!(rgb.chunks_exact(3).all(|p| p[0] > 250 && p[2] < 5));
        let (w, h, _) = contact_preview(color_patches(), &Settings::default(), 1);
        assert_eq!((w, h), (60, 100));
    }
}

#[cfg(test)]
mod export_safety_tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let root = sysdirs::temp_dir().join(format!("graineo-{name}-{}-{}", sysdirs::process::id(), sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).unwrap().as_nanos()));
        sysdirs::vfs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn overwrite_hands_the_old_file_away_first() {
        let root = tmp("ersetzen");
        let bin = root.join("bin");
        sysdirs::vfs::create_dir_all(&bin).unwrap();
        let target = root.join("A.jpg");
        sysdirs::vfs::write(&target, b"old").unwrap();
        let side = root.join(".A.part");
        sysdirs::vfs::write(&side, b"new").unwrap();
        let away = |p: &std::path::Path| sysdirs::vfs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string());
        assert_eq!(replace_with_side_file(&side, &target, &away).unwrap(), target);
        assert_eq!(sysdirs::vfs::read(&target).unwrap(), b"new");
        assert_eq!(sysdirs::vfs::read(bin.join("A.jpg")).unwrap(), b"old");
        // the old file cannot be handed away: it stays, the new one gets a free name
        sysdirs::vfs::write(&side, b"newer").unwrap();
        let refuse = |_: &std::path::Path| Err("no trash".to_string());
        assert_eq!(replace_with_side_file(&side, &target, &refuse).unwrap(), root.join("A-2.jpg"));
        assert_eq!(sysdirs::vfs::read(&target).unwrap(), b"new");
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    /// The path of a merged photo without a file is never an export target (a linear DNG of "IMG_2-HDR" exported
    /// into the folder of its sources would land exactly there): the next free name is taken.
    #[test]
    fn export_never_lands_on_the_path_of_a_merged_photo() {
        let root = tmp("zielname-hdr");
        let target = root.join("IMG_2-HDR.dng");
        let reserved = |p: &std::path::Path| p.file_name().is_some_and(|n| n == "IMG_2-HDR.dng" || n == "IMG_2-HDR-2.dng");
        assert_eq!(free_target_name_where(&target, &reserved).unwrap(), root.join("IMG_2-HDR-3.dng"));
        assert_eq!(free_target_name_where(&root.join("IMG_2-HDR.jpg"), &reserved).unwrap(), root.join("IMG_2-HDR.jpg"));
        assert_eq!(free_target_name(&target).unwrap(), target);
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn free_target_name_overwrites_nothing() {
        let root = tmp("zielname");
        let target = root.join("Übung 日本.jpg");
        assert_eq!(free_target_name(&target).unwrap(), target);
        sysdirs::vfs::write(&target, b"vorhanden").unwrap();
        assert_eq!(free_target_name(&target).unwrap(), root.join("Übung 日本-2.jpg"));
        sysdirs::vfs::write(root.join("Übung 日本-2.jpg"), b"auch").unwrap();
        // a broken link counts as taken
        std::os::unix::fs::symlink(root.join("missing"), root.join("Übung 日本-3.jpg")).unwrap();
        assert_eq!(free_target_name(&target).unwrap(), root.join("Übung 日本-4.jpg"));
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    /// Measurement (not a check): peak memory with simultaneous exports of the same photo.
    /// `GRAINEO_TEST_RAW=<File> GRAINEO_TEST_N=<Anzahl> cargo test --release -p graineo speicher_bei_gleichzeitigen -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn memory_with_concurrent_exports() {
        let Some(raw) = crate::env::var_os("GRAINEO_TEST_RAW").map(PathBuf::from) else { return };
        let n: usize = crate::env::var("GRAINEO_TEST_N").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
        let root = tmp("speicher");
        let rss_kb = || -> u64 {
            sysdirs::process::Command::new("ps").args(["-o", "rss=", "-p", &sysdirs::process::id().to_string()]).output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or(0)
        };
        let before = rss_kb();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let peak = Arc::new(AtomicUsize::new(0));
        let measurer = {
            let (stop, peak) = (stop.clone(), peak.clone());
            sysdirs::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    peak.fetch_max(rss_kb() as usize, Ordering::Relaxed);
                    sysdirs::thread::sleep(std::time::Duration::from_millis(100));
                }
            })
        };
        let t = sysdirs::clock::Instant::now();
        let hs: Vec<_> = (0..n).map(|i| {
            let (raw, dir) = (raw.clone(), root.join(i.to_string()));
            sysdirs::thread::spawn(move || run_inner(Job::Export {
                items: vec![(raw, Settings::default(), 0, crate::meta::Meta::default())],
                format: Format::Jpeg { quality: 90 }, engine: Engine::Own, dir,
                gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default(),
            }, &|_| {}))
        }).collect();
        for h in hs { h.join().unwrap(); }
        stop.store(true, Ordering::Relaxed);
        measurer.join().unwrap();
        eprintln!("MEASUREMENT {n} concurrent exports: {:.1} s, memory before {} MB, peak {} MB", t.elapsed().as_secs_f32(), before / 1024, peak.load(Ordering::Relaxed) / 1024);
        let _ = sysdirs::vfs::remove_dir_all(root);
    }

    #[test]
    fn publish_replaces_nothing_and_takes_next_free_name() {
        let root = tmp("veroeffentlichen");
        let desired = root.join("Bild.jpg");
        let finished = root.join(".nebendatei-Bild.jpg");
        sysdirs::vfs::write(&finished, b"neu").unwrap();
        assert_eq!(publish_side_file(&finished, &desired).unwrap(), desired);
        assert_eq!(sysdirs::vfs::read(&desired).unwrap(), b"neu");
        assert!(!finished.exists());
        // second export into the same folder: the existing file stays, the new one is named "-2"
        sysdirs::vfs::write(&finished, b"noch neuer").unwrap();
        assert_eq!(publish_side_file(&finished, &desired).unwrap(), root.join("Bild-2.jpg"));
        assert_eq!(sysdirs::vfs::read(&desired).unwrap(), b"neu");
        assert_eq!(sysdirs::vfs::read(root.join("Bild-2.jpg")).unwrap(), b"noch neuer");
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn export_overwrites_neither_original_nor_existing_target() {
        let root = tmp("export-audit");
        // The original is deliberately not a valid image: the export fails after choosing the name,
        // existing files must still not be touched.
        let original = root.join("Übung 日本.jpg");
        sysdirs::vfs::write(&original, b"original-camera-file").unwrap();
        let separate = root.join("exports");
        sysdirs::vfs::create_dir(&separate).unwrap();
        let target = separate.join("Übung 日本.jpg");
        sysdirs::vfs::write(&target, b"existing-export").unwrap();
        for dir in [root.clone(), separate.clone()] {
            run_inner(Job::Export {
                items: vec![(original.clone(), Settings::default(), 0, crate::meta::Meta::default())],
                format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir,
                gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default(),
            }, &|_| {});
            assert_eq!(sysdirs::vfs::read(&original).unwrap(), b"original-camera-file");
            assert_eq!(sysdirs::vfs::read(&target).unwrap(), b"existing-export");
        }
        // A failed export leaves no half-written side file
        for d in [&root, &separate] {
            let hidden: Vec<_> = sysdirs::vfs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect();
            assert!(hidden.is_empty(), "{hidden:?}");
        }
        // A broken link also stays as it is.
        sysdirs::vfs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(root.join("missing"), &target).unwrap();
        run_inner(Job::Export { items: vec![(original.clone(), Settings::default(), 0, crate::meta::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: separate, gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default() }, &|_| {});
        assert!(sysdirs::vfs::symlink_metadata(&target).unwrap().file_type().is_symlink());
        assert!(!root.join("missing").exists());
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    /// "Dateigröße begrenzen" through the whole export path: JPEG, WebP and JPEG XL with shooting data end within the
    /// limit with the metadata in the file; the lossless WebP ignores the limit (option locked for it).
    #[test]
    fn export_with_file_size_limit() {
        use develop::export::Metadata;
        use develop::size_fit::{SizeLimit, SizeUnit};
        let root = tmp("export-size-limit");
        let source = root.join("camera.jpg");
        let (w, h) = (1600usize, 1000usize);
        let data: Vec<u16> = (0..w * h).flat_map(|i| { let (x, y) = (i % w, i / w); let n = ((x * 7919 + y * 104_729) % 9001) as u16; [20000 + n * 3, 30000 + ((x * 31) % 9000) as u16, 10000 + ((y * 17 + n as usize) % 20000) as u16] }).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: w, height: h, data }, &source, 98).unwrap();
        let shot = library::export_meta::Shot { make: Some("FUJIFILM".into()), model: Some("X-T5".into()), date: Some("2025:06:01 10:20:30".into()), ..Default::default() };
        library::export_meta::write_own(&source, &library::export_meta::OwnFields { fields: library::imageio::ExportFields { shot: Some(shot), ..Default::default() }, width: w as u32, height: h as u32 }).unwrap();
        let cases = [("jpeg", Format::Jpeg { quality: 92 }, "jpg", 300.0, true), ("jpeg-small", Format::Jpeg { quality: 92 }, "jpg", 40.0, true), ("webp", Format::WEBP_DEFAULT, "webp", 150.0, true), ("jxl", Format::JXL_DEFAULT, "jxl", 150.0, true), ("webp-lossless", Format::Webp { quality: 90, lossless: true }, "webp", 150.0, false)];
        for (name, format, ext, kb, limited) in cases {
            let dir = root.join(name);
            let options = develop::export::Options { metadata: Metadata::Shooting, file_size_limit: SizeLimit { on: true, amount: kb, unit: SizeUnit::Kb }, ..Default::default() };
            let messages = std::sync::Mutex::new(Vec::new());
            run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, crate::meta::Meta::default())], format, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() }, &|r| if let JobResult::ExportProgress { message, .. } = r { messages.lock().unwrap().push(message) });
            let out = dir.join(format!("camera.{ext}"));
            let size = sysdirs::vfs::metadata(&out).unwrap_or_else(|e| panic!("{name}: {e}")).len();
            let last = messages.lock().unwrap().last().map(Text::untranslated).unwrap_or_default();
            if limited {
                assert!(size <= (kb * 1000.0) as u64, "{name}: {size} B");
                assert!(last.contains("Qualität"), "{name}: {last}");
                if cfg!(target_os = "macos") {
                    assert_eq!(library::imageio::read_metadata(&out, "tiff:Model").as_deref(), Some("X-T5"), "{name}");
                }
            } else {
                assert!(size > (kb * 1000.0) as u64 && !last.contains("Qualität"), "{name}: lossless ignores the limit ({size} B, {last})");
            }
        }
        let _ = sysdirs::vfs::remove_dir_all(&root);
    }

    /// Each metadata level of the export dialog through the whole export path: exactly the expected fields.
    #[test]
    fn export_metadata_levels() {
        use develop::export::Metadata;
        let root = tmp("export-metadata");
        let source = root.join("camera.jpg");
        let data: Vec<u16> = (0..64 * 48).flat_map(|_| [30000u16, 20000, 10000]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 64, height: 48, data }, &source, 95).unwrap();
        // shooting data as a camera writes them
        let shot = library::export_meta::Shot {
            make: Some("FUJIFILM".into()),
            model: Some("X-T5".into()),
            lens: Some("XF23mmF1.4 R LM WR".into()),
            date: Some("2025:06:01 10:20:30".into()),
            exposure_time: Some(1.0 / 250.0),
            f_number: Some(1.4),
            iso: Some(200),
            focal_length: Some(23.0),
            focal_length_35mm: Some(35),
            ..Default::default()
        };
        let fields = library::imageio::ExportFields { shot: Some(shot), ..Default::default() };
        library::export_meta::write_own(&source, &library::export_meta::OwnFields { fields, width: 64, height: 48 }).unwrap();
        let meta = crate::meta::Meta { rating: 4, label: 1, ..Default::default() };
        for (level, name) in [(Metadata::None, "none"), (Metadata::Shooting, "shooting"), (Metadata::All, "all")] {
            let options = develop::export::Options { metadata: level, ..Default::default() };
            let dir = root.join(name);
            run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, meta.clone())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() }, &|_| {});
            let out = dir.join("camera.jpg");
            assert!(out.exists(), "{name}");
            let r = |p: &str| library::imageio::read_metadata(&out, p);
            match level {
                Metadata::None => {
                    for p in ["tiff:Make", "tiff:Model", "exifEX:LensModel", "xmp:Rating", "xmp:Label"] {
                        assert_eq!(r(p), None, "{name}: {p}");
                    }
                    assert_eq!(library::imageio::properties(&out).and_then(|e| e.capture), None, "{name}");
                }
                _ => {
                    assert_eq!(r("tiff:Make").as_deref(), Some("FUJIFILM"), "{name}");
                    assert_eq!(r("tiff:Model").as_deref(), Some("X-T5"), "{name}");
                    assert_eq!(r("exifEX:LensModel").as_deref(), Some("XF23mmF1.4 R LM WR"), "{name}");
                    let ratio = |v: String| v.split_once('/').map(|(n, d)| n.parse::<f64>().unwrap() / d.parse::<f64>().unwrap()).unwrap_or_else(|| v.parse().unwrap());
                    assert_eq!(r("exif:FNumber").map(ratio), Some(1.4), "{name}");
                    assert_eq!(r("exif:ExposureTime").map(ratio), Some(1.0 / 250.0), "{name}");
                    assert_eq!(library::imageio::properties(&out).and_then(|e| e.capture).as_deref(), Some("2025-06-01T10:20:30"), "{name}");
                    let personal = level == Metadata::All;
                    assert_eq!(r("xmp:Rating").as_deref(), personal.then_some("4"), "{name}");
                    assert_eq!(r("xmp:Label").is_some(), personal, "{name}");
                }
            }
        }
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    /// Forum report (Windows, 1.8.0): with an image viewer open on the export folder, exports lost their metadata and
    /// some stayed under their side-file name (`.<process>-<counter>-<time>-NAME.jpg`): the viewer opened the fresh
    /// file, and Windows refuses to rename or replace a file another program holds. Simulated here on every system
    /// (`library::files::busy_test`): every file in the export folder is "held" for its first three renames/deletes.
    /// Each format must still end under its own name, with the shooting data and the stars, and leave no side file.
    #[test]
    fn export_survives_a_viewer_holding_the_fresh_file() {
        use develop::export::Metadata;
        use develop::size_fit::{SizeLimit, SizeUnit};
        let root = tmp("export-held");
        let source = root.join("camera.jpg");
        let (w, h) = (320usize, 200usize);
        let data: Vec<u16> = (0..w * h).flat_map(|i| [(i * 37 % 65536) as u16, 30000, (i * 11 % 40000) as u16]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: w, height: h, data }, &source, 95).unwrap();
        let shot = library::export_meta::Shot { make: Some("FUJIFILM".into()), model: Some("X-T5".into()), date: Some("2025:06:01 10:20:30".into()), ..Default::default() };
        library::export_meta::write_own(&source, &library::export_meta::OwnFields { fields: library::imageio::ExportFields { shot: Some(shot), ..Default::default() }, width: w as u32, height: h as u32 }).unwrap();
        let meta = crate::meta::Meta { rating: 4, ..Default::default() };
        let limit = SizeLimit { on: true, amount: 20.0, unit: SizeUnit::Kb };
        let cases = [
            ("jpeg", Format::Jpeg { quality: 92 }, "jpg", SizeLimit::default()),
            ("jpeg-limited", Format::Jpeg { quality: 92 }, "jpg", limit),
            ("tiff", Format::Tiff16, "tif", SizeLimit::default()),
            ("png", Format::Png16, "png", SizeLimit::default()),
            ("webp", Format::WEBP_DEFAULT, "webp", SizeLimit::default()),
        ];
        for (name, format, ext, file_size_limit) in cases {
            let dir = root.join(name);
            sysdirs::vfs::create_dir_all(&dir).unwrap();
            library::files::busy_test::hold(&dir, 3);
            let options = develop::export::Options { metadata: Metadata::All, file_size_limit, ..Default::default() };
            let messages = std::sync::Mutex::new(Vec::new());
            run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, meta.clone())], format, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() }, &|r| if let JobResult::ExportProgress { message, .. } = r { messages.lock().unwrap().push(message) });
            library::files::busy_test::release(&dir);
            let files: Vec<String> = sysdirs::vfs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            assert_eq!(files, [format!("camera.{ext}")], "{name}: {:?}", messages.lock().unwrap());
            let out = dir.join(format!("camera.{ext}"));
            let header = library::exif_header::read(&out).unwrap_or_else(|| panic!("{name}: no EXIF"));
            assert_eq!(header.props.camera.as_deref(), Some("X-T5"), "{name}");
            let rating = if cfg!(target_os = "macos") { library::imageio::read_metadata(&out, "xmp:Rating") } else { String::from_utf8_lossy(&sysdirs::vfs::read(&out).unwrap()).contains("xmp:Rating=\"4\"").then(|| "4".to_string()) };
            assert_eq!(rating.as_deref(), Some("4"), "{name}");
        }
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    /// A photo of a browsed folder (not in the library: negative id) exported as JPEG keeps the shooting data of the
    /// original on every platform; checked with the own header reader, which works everywhere (on Windows and Linux
    /// the export writes them with the own writer, not with ImageIO).
    #[test]
    fn export_of_a_browsed_photo_keeps_the_shooting_data() {
        let root = tmp("export-browsed");
        let source = root.join("camera.jpg");
        let data: Vec<u16> = (0..64 * 48).flat_map(|i| [(i * 11 % 65536) as u16, 30000, 20000]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 64, height: 48, data }, &source, 95).unwrap();
        let detail = photo_meta::capture_detail::CaptureDetail { nanos: Some(370_000_000), utc_offset: Some(-90) };
        let shot = library::export_meta::Shot {
            make: Some("FUJIFILM".into()),
            model: Some("X-T5".into()),
            lens_make: Some("FUJIFILM".into()),
            lens: Some("XF23mmF1.4 R LM WR".into()),
            date: Some("2025:06:01 10:20:30".into()),
            date_detail: detail,
            exposure_time: Some(1.0 / 250.0),
            f_number: Some(1.4),
            iso: Some(200),
            focal_length: Some(23.0),
            focal_length_35mm: Some(35),
            exposure_bias: Some(-0.7),
            exposure_program: Some(3),
        };
        let fields = library::imageio::ExportFields { shot: Some(shot), ..Default::default() };
        library::export_meta::write_own(&source, &library::export_meta::OwnFields { fields, width: 64, height: 48 }).unwrap();
        let before = sysdirs::vfs::read(&source).unwrap();
        let messages = std::sync::Mutex::new(Vec::<String>::new());
        let dir = root.join("out");
        let options = develop::export::Options { metadata: develop::export::Metadata::Shooting, ..Default::default() };
        run_inner(
            Job::Export { items: vec![(source.clone(), Settings::default(), -7, crate::meta::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() },
            &|r| {
                if let JobResult::ExportProgress { message, .. } = r {
                    messages.lock().unwrap().push(message.untranslated());
                }
            },
        );
        let messages = messages.into_inner().unwrap();
        assert!(messages.iter().all(|m| !m.contains("Metadaten nicht")), "{messages:?}");
        let out = dir.join("camera.jpg");
        let h = library::exif_header::read(&out).unwrap_or_else(|| panic!("no EXIF in the export: {messages:?}"));
        assert_eq!(h.props.maker.as_deref(), Some("FUJIFILM"));
        assert_eq!(h.props.camera.as_deref(), Some("X-T5"));
        assert_eq!(h.props.lens.as_deref(), Some("XF23mmF1.4 R LM WR"));
        assert_eq!(h.lens_make.as_deref(), Some("FUJIFILM"));
        assert_eq!(h.props.capture.as_deref(), Some("2025-06-01T10:20:30"));
        assert_eq!(h.props.capture_detail, detail);
        assert_eq!(h.props.iso, Some(200));
        assert_eq!(h.props.aperture, Some(1.4));
        assert!(h.props.time.is_some_and(|t| (t - 1.0 / 250.0).abs() < 1e-9), "{:?}", h.props.time);
        assert_eq!(h.props.focal, Some(23.0));
        assert_eq!(h.focal_length_35mm, Some(35));
        assert_eq!(h.exposure_bias, Some(-0.7));
        assert_eq!(sysdirs::vfs::read(&source).unwrap(), before);
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    /// Manual check: exports every photo of `GRAINEO_EXPORT_CHECK_SOURCES` as a browsed photo (negative id) into
    /// `GRAINEO_EXPORT_CHECK_OUT` in each finished format, metadata "Aufnahmedaten" with location, and prints the
    /// messages; the files are then compared with the originals (e.g. with exiftool).
    #[test]
    #[ignore]
    fn export_check_folder() {
        let (Ok(src), Ok(dst)) = (std::env::var("GRAINEO_EXPORT_CHECK_SOURCES"), std::env::var("GRAINEO_EXPORT_CHECK_OUT")) else { return };
        let mut files: Vec<PathBuf> = sysdirs::vfs::read_dir(&src).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        let items: Vec<_> = files.iter().enumerate().map(|(i, p)| (p.clone(), Settings::default(), -(i as i64) - 1, crate::meta::Meta::default())).collect();
        for (name, format) in [("jpg", Format::Jpeg { quality: 92 }), ("tif", Format::Tiff16), ("png", Format::Png16), ("jxl", Format::JXL_DEFAULT), ("webp", Format::WEBP_DEFAULT)] {
            let options = develop::export::Options { metadata: develop::export::Metadata::Shooting, gps: true, ..Default::default() };
            run_inner(
                Job::Export { items: items.clone(), format, engine: Engine::Own, dir: PathBuf::from(&dst).join(name), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() },
                &|r| {
                    if let JobResult::ExportProgress { message, .. } = r {
                        eprintln!("export {name}: {}", message.untranslated());
                    }
                },
            );
        }
    }

    /// JPEG XL through the whole export path: lossy and lossless, colour spaces, metadata levels; the original stays.
    #[test]
    fn export_jxl_with_metadata_and_colour_spaces() {
        use develop::export::Metadata;
        let root = tmp("export-jxl");
        let source = root.join("camera.jpg");
        let data: Vec<u16> = (0..96 * 64).flat_map(|i| [(i * 13 % 65536) as u16, 40000, (i * 7 % 65536) as u16]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 96, height: 64, data }, &source, 95).unwrap();
        let shot = library::export_meta::Shot { make: Some("FUJIFILM".into()), model: Some("X-T5".into()), date: Some("2025:06:01 10:20:30".into()), f_number: Some(1.4), ..Default::default() };
        library::export_meta::write_own(&source, &library::export_meta::OwnFields { fields: library::imageio::ExportFields { shot: Some(shot), ..Default::default() }, width: 96, height: 64 }).unwrap();
        let before = sysdirs::vfs::read(&source).unwrap();
        let meta = crate::meta::Meta { rating: 4, ..Default::default() };
        let cases = [
            ("lossy-srgb", Format::JXL_DEFAULT, graineo_color::Space::Srgb, Metadata::All),
            ("lossy-adobe", Format::JXL_DEFAULT, graineo_color::Space::AdobeRgb, Metadata::Shooting),
            ("lossless-p3", Format::Jxl { quality: 92, lossless: true, bits16: true }, graineo_color::Space::DisplayP3, Metadata::Shooting),
            ("lossless8-none", Format::Jxl { quality: 92, lossless: true, bits16: false }, graineo_color::Space::Srgb, Metadata::None),
        ];
        for (name, format, color_space, metadata) in cases {
            let dir = root.join(name);
            let options = develop::export::Options { metadata, ..Default::default() };
            run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, meta.clone())], format, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space, options, names: Default::default() }, &|_| {});
            let out = dir.join("camera.jxl");
            let bytes = sysdirs::vfs::read(&out).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(library::export_meta::is_jxl(&bytes), "{name}");
            assert_eq!(library::export_meta::jxl_size(&bytes), Some((96, 64)), "{name}");
            let has = |kind: &[u8]| bytes.windows(4).any(|w| w == kind);
            assert_eq!(has(b"Exif"), metadata != Metadata::None, "{name}");
            let r = |p: &str| library::imageio::read_metadata(&out, p);
            if metadata != Metadata::None && cfg!(target_os = "macos") {
                assert_eq!(r("tiff:Model").as_deref(), Some("X-T5"), "{name}");
                assert_eq!(r("xmp:Rating").as_deref(), (metadata == Metadata::All).then_some("4"), "{name}");
            }
            let hidden: Vec<_> = sysdirs::vfs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with('.')).collect();
            assert!(hidden.is_empty(), "{name}: {hidden:?}");
        }
        assert_eq!(sysdirs::vfs::read(&source).unwrap(), before);
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    /// WebP through the whole export job: lossy and lossless, ICC profile of the chosen space, EXIF/XMP chunks as the
    /// metadata option says, no side files left over.
    #[test]
    fn export_webp_with_metadata_and_colour_spaces() {
        use develop::export::Metadata;
        let root = tmp("export-webp");
        let source = root.join("camera.jpg");
        let data: Vec<u16> = (0..96 * 64).flat_map(|i| [(i * 13 % 65536) as u16, 40000, (i * 7 % 65536) as u16]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 96, height: 64, data }, &source, 95).unwrap();
        let shot = library::export_meta::Shot { make: Some("FUJIFILM".into()), model: Some("X-T5".into()), date: Some("2025:06:01 10:20:30".into()), f_number: Some(1.4), ..Default::default() };
        library::export_meta::write_own(&source, &library::export_meta::OwnFields { fields: library::imageio::ExportFields { shot: Some(shot), ..Default::default() }, width: 96, height: 64 }).unwrap();
        let before = sysdirs::vfs::read(&source).unwrap();
        let meta = crate::meta::Meta { rating: 4, ..Default::default() };
        let cases = [
            ("lossy-srgb", Format::WEBP_DEFAULT, graineo_color::Space::Srgb, Metadata::All),
            ("lossy-adobe", Format::WEBP_DEFAULT, graineo_color::Space::AdobeRgb, Metadata::Shooting),
            ("lossless-p3", Format::Webp { quality: 90, lossless: true }, graineo_color::Space::DisplayP3, Metadata::Shooting),
            ("lossless-none", Format::Webp { quality: 90, lossless: true }, graineo_color::Space::Srgb, Metadata::None),
        ];
        for (name, format, color_space, metadata) in cases {
            let dir = root.join(name);
            let options = develop::export::Options { metadata, ..Default::default() };
            run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, meta.clone())], format, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space, options, names: Default::default() }, &|_| {});
            let out = dir.join("camera.webp");
            let bytes = sysdirs::vfs::read(&out).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(library::export_meta::is_webp(&bytes), "{name}");
            assert_eq!(library::export_meta::webp_size(&bytes), Some((96, 64)), "{name}");
            let has = |kind: &[u8]| bytes.windows(4).any(|w| w == kind);
            assert_eq!(has(b"EXIF"), metadata != Metadata::None, "{name}");
            assert!(has(b"ICCP"), "{name}");
            assert_eq!(has(b"VP8L"), matches!(format, Format::Webp { lossless: true, .. }), "{name}");
            let icc = color_space.icc().unwrap();
            assert!(bytes.windows(icc.len()).any(|w| w == icc.as_slice()), "{name}: ICC profile of the space");
            let r = |p: &str| library::imageio::read_metadata(&out, p);
            if metadata != Metadata::None && cfg!(target_os = "macos") {
                assert_eq!(r("tiff:Model").as_deref(), Some("X-T5"), "{name}");
                assert_eq!(r("xmp:Rating").as_deref(), (metadata == Metadata::All).then_some("4"), "{name}");
            }
            let hidden: Vec<_> = sysdirs::vfs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with('.')).collect();
            assert!(hidden.is_empty(), "{name}: {hidden:?}");
        }
        assert_eq!(sysdirs::vfs::read(&source).unwrap(), before);
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn export_from_apple_photos_leaves_library_untouched() {
        let root = tmp("export-apple");
        let source = root.join("Test.photoslibrary/originals/A/ABC-123.jpeg");
        sysdirs::vfs::create_dir_all(source.parent().unwrap()).unwrap();
        let data: Vec<u16> = (0..32 * 24).flat_map(|_| [30000u16, 20000, 10000]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 32, height: 24, data }, &source, 95).unwrap();
        let before = sysdirs::vfs::read(&source).unwrap();
        let target = root.join("ziel");
        run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, crate::meta::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: target.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default() }, &|_| {});
        assert!(target.join("ABC-123.jpg").is_file());
        assert_eq!(sysdirs::vfs::read(&source).unwrap(), before);
        let in_library: Vec<_> = sysdirs::vfs::read_dir(source.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(in_library.len(), 1, "{in_library:?}");
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }

    /// Cropped in Apple Photos: the export develops the version the grid and the single photo show, and never Photos'
    /// small one.
    #[test]
    fn export_from_apple_photos_takes_the_version_shown() {
        let root = tmp("export-apple-edited");
        let library = root.join("Test.photoslibrary");
        let picture = |p: PathBuf, w: usize, h: usize| {
            sysdirs::vfs::create_dir_all(p.parent().unwrap()).unwrap();
            develop::export::write_jpeg(&develop::Rgb16 { width: w, height: h, data: vec![30000; w * h * 3] }, &p, 95).unwrap();
            p
        };
        let source = picture(library.join("originals/A/A7C-1.jpeg"), 64, 48);
        picture(library.join("resources/derivatives/A/A7C-1_1_105_c.jpeg"), 10, 10);
        let version = library::apple_versions::Version { base: library::apple_versions::Base::Edited, time: 1, reshaped: true };
        library::apple_versions::set_for_test(&library, [("A7C-1".to_string(), version)].into());
        let e = output_source(&source, Settings::default(), 0, false, false).err().expect("the full version is not on this Mac");
        assert!(e.untranslated().contains("A7C-1"), "{}", e.untranslated());
        let render = picture(library.join("resources/renders/A/A7C-1_1_201_a.jpeg"), 40, 40);
        let src = output_source(&source, Settings::default(), 0, false, false).unwrap();
        assert_eq!((src.path, src.shot, src.stem.as_str()), (render, source.clone(), "A7C-1"));
        // the format "Original" stays the original
        assert_eq!(rawdev::host::get().original_source(&source, 0).unwrap().path, source);
        sysdirs::vfs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod color_space_tests {
    use super::*;
    use graineo_color::Space;

    /// ICC profile from the APP2 segments of a JPEG file.
    fn icc_from_jpeg(b: &[u8]) -> Option<Vec<u8>> {
        let mut i = 2;
        let mut parts: Vec<(u8, Vec<u8>)> = Vec::new();
        while i + 4 <= b.len() && b[i] == 0xff {
            let m = b[i + 1];
            if m == 0xda {
                break;
            }
            let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
            if m == 0xe2 && b[i + 4..].starts_with(b"ICC_PROFILE\0") {
                parts.push((b[i + 4 + 12], b[i + 4 + 14..i + 2 + len].to_vec()));
            }
            i += 2 + len;
        }
        parts.sort_by_key(|t| t.0);
        (!parts.is_empty()).then(|| parts.into_iter().flat_map(|t| t.1).collect())
    }

    fn export_test_image(color_space: Space, name: &str) -> Vec<u8> {
        let root = sysdirs::temp_dir().join(format!("graineo-farbraum-{}-{name}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&root);
        sysdirs::vfs::create_dir_all(&root).unwrap();
        let source = root.join("quelle.jpg");
        let data: Vec<u16> = (0..64 * 48).flat_map(|i| match (i / 8) % 3 { 0 => [60000, 12000, 9000], 1 => [9000, 52000, 14000], _ => [20000, 24000, 54000] }).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 64, height: 48, data }, &source, 95).unwrap();
        let target = root.join("ziel");
        run_inner(
            Job::Export {
                items: vec![(source, Settings::default(), 0, crate::meta::Meta { rating: 3, ..Default::default() })],
                format: Format::Jpeg { quality: 92 },
                engine: Engine::Own,
                dir: target.clone(),
                gain_map: false,
                allow_missing_profiles: false,
                as_print: false,
                color_space,
                options: Default::default(), names: Default::default(),
            },
            &|_| {},
        );
        let file = sysdirs::vfs::read_dir(&target).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "jpg")).expect("export file");
        let bytes = sysdirs::vfs::read(file).unwrap();
        let _ = sysdirs::vfs::remove_dir_all(root);
        bytes
    }

    /// After export (also after writing the metadata) the file carries the profile of its color space; sRGB stays without.
    #[test]
    fn exported_jpegs_carry_the_color_space_profile() {
        for (space, name) in [(Space::DisplayP3, "p3"), (Space::AdobeRgb, "adobe"), (Space::ProPhotoRgb, "prophoto")] {
            let b = export_test_image(space, name);
            let icc = icc_from_jpeg(&b).unwrap_or_else(|| panic!("{space:?}: no profile in the file"));
            assert_eq!(icc, space.icc().unwrap(), "{space:?}: embedded profile differs");
        }
        let srgb = export_test_image(Space::Srgb, "srgb");
        // sRGB takes the existing path: no profile or the sRGB profile (inserted by macOS when writing metadata)
        assert!(icc_from_jpeg(&srgb).is_none_or(|p| p.windows(4).any(|w| w == b"sRGB")), "sRGB: unexpected profile");
    }
}

#[cfg(test)]
#[path = "jobs_scheduling_tests.rs"]
mod scheduling_tests;

/// The gates of the jobs serve the visible photo first. No real files needed.
#[cfg(test)]
mod gate_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;
use sysdirs::clock::Instant;

    /// Stored previews of a high-ISO Quattro photo come from the exact base, never from the rough fast preview
    /// (`GRAINEO_TEST_QUATTRO_HI` = such a file; skipped without it).
    #[test]
    fn stored_preview_of_rough_photo_uses_the_exact_base() {
        let Some(path) = std::env::var_os("GRAINEO_TEST_QUATTRO_HI").map(PathBuf::from).filter(|p| p.is_file()) else { return };
        let s = Settings::default();
        let mut l = load(&path, &s, || true).unwrap().unwrap();
        assert!(crate::preview_hold::rough_for(&l.cal), "the test file must be a Quattro photo from ISO 400 on");
        assert!(l.previews.spp.is_none());
        exact_base_if_rough(&mut l, &s);
        assert!(l.previews.spp.is_some(), "exact base missing");
        // noise reduction off: the own pipeline is what was asked for
        let mut plain = load(&path, &s, || true).unwrap().unwrap();
        exact_base_if_rough(&mut plain, &Settings { denoise: false, ..Settings::default() });
        assert!(plain.previews.spp.is_none());
    }

    /// A photo whose fast preview is withheld opens without the own noise reduction; asked for, it is made up for.
    #[test]
    fn a_withheld_preview_is_denoised_only_when_needed() {
        use crate::preview_hold::{needs_preparation, opens_without_noise_reduction as skips};
        let s = Settings::default();
        assert!(skips(true, &s, true));
        assert!(!skips(false, &s, true), "a preview that is shown");
        assert!(!skips(true, &s, false), "nothing replaces it");
        assert!(!skips(true, &Settings { monochrome: true, ..s.clone() }, true), "its colour tiles need it");
        assert!(!skips(true, &Settings { denoise: false, ..s.clone() }, true), "the own pipeline is wanted");
        let Some(path) = std::env::var_os("GRAINEO_TEST_QUATTRO_HI").map(PathBuf::from).filter(|p| p.is_file()) else { return };
        let mut l = load(&path, &s, || true).unwrap().unwrap();
        let wanted = s.own_key(&l.path);
        l.set_previews(|p| p.own_key = develop::OwnKey { nr: None, ..wanted.clone() });
        assert!(needs_preparation(&l.data.previews, &s), "no exact base: the preview is what is shown");
        exact_base(&mut l, &s);
        assert!(!needs_preparation(&l.data.previews, &s), "the exact base is there");
        l.set_previews(|p| p.spp = None);
        l.set_previews(|p| p.own_key = wanted.clone());
        assert!(!needs_preparation(&l.data.previews, &s));
    }

    /// Measurement behind the rule in `preview_hold.rs` (run by hand, `--ignored --nocapture`): for every X3F below the
    /// folders in `GRAINEO_MEASURE_ROUGH` (separated by `:`) the colour noise of the fast preview and of the exact
    /// view (RMS of the chroma against its 5 × 5 mean, 8 bit), their ratio, and – with `GRAINEO_MEASURE_OUT` – both
    /// pictures side by side (centre crop, 1:1) as PNG.
    #[test]
    #[ignore]
    fn measure_fast_preview_roughness() {
        let Some(dirs) = std::env::var_os("GRAINEO_MEASURE_ROUGH") else { return };
        let out = std::env::var_os("GRAINEO_MEASURE_OUT").map(PathBuf::from);
        let mut files = Vec::new();
        for d in std::env::split_paths(&dirs) {
            let mut stack = vec![d];
            while let Some(d) = stack.pop() {
                if d.is_file() {
                    files.push(d);
                    continue;
                }
                for e in sysdirs::vfs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("x3f")) {
                        files.push(p);
                    }
                }
            }
        }
        files.sort();
        // chroma noise: RMS of Cb/Cr against their 5 × 5 box mean
        fn chroma_noise(w: usize, h: usize, rgb: &[u8]) -> f64 {
            let mut c = vec![[0f32; 2]; w * h];
            for (i, p) in rgb.chunks_exact(3).enumerate() {
                let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
                let y = 0.299 * r + 0.587 * g + 0.114 * b;
                c[i] = [b - y, r - y];
            }
            let (mut sum, mut n) = (0f64, 0usize);
            for y in (2..h.saturating_sub(2)).step_by(2) {
                for x in (2..w.saturating_sub(2)).step_by(2) {
                    let mut m = [0f32; 2];
                    for dy in 0..5 {
                        for dx in 0..5 {
                            let v = c[(y + dy - 2) * w + x + dx - 2];
                            m[0] += v[0];
                            m[1] += v[1];
                        }
                    }
                    let v = c[y * w + x];
                    let d = [v[0] - m[0] / 25.0, v[1] - m[1] / 25.0];
                    sum += (d[0] * d[0] + d[1] * d[1]) as f64;
                    n += 1;
                }
            }
            (sum / n.max(1) as f64).sqrt()
        }
        for path in files {
            let s = Settings::default();
            let Ok(Some(l)) = load(&path, &s, || true) else { continue };
            let Some(session) = l.session.clone() else { continue };
            let iso = crate::preview_hold::capture_iso(&l.cal);
            let fast = l.previews.developed.render(&l.cal, &s);
            let exact = match &l.previews.spp {
                Some(p) => p.render(&l.cal, &s),
                None => {
                    let sess = session.lock().unwrap();
                    let Ok(base) = sess.ensure_spp(&s) else { continue };
                    Preview::from_spp(&base, base.matrix(&sess.cal), PREVIEW_EDGE).render(&l.cal, &s)
                }
            };
            let (f8, e8) = (fast.to_rgb8(), exact.to_rgb8());
            let (nf, ne) = (chroma_noise(fast.width, fast.height, &f8), chroma_noise(exact.width, exact.height, &e8));
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            println!("ROUGH\t{:?}\t{iso:.0}\t{nf:.2}\t{ne:.2}\t{:.2}\t{name}", l.cal.model, nf / ne.max(0.01));
            if let Some(out) = &out {
                let (cw, ch) = (700.min(fast.width).min(exact.width), 500.min(fast.height).min(exact.height));
                let mut img = image::RgbImage::new((cw * 2) as u32, ch as u32);
                for (k, (w, h, d)) in [(fast.width, fast.height, &f8), (exact.width, exact.height, &e8)].into_iter().enumerate() {
                    let (x0, y0) = ((w - cw) / 2, (h - ch) / 2);
                    for y in 0..ch {
                        for x in 0..cw {
                            let i = ((y0 + y) * w + x0 + x) * 3;
                            img.put_pixel((k * cw + x) as u32, y as u32, image::Rgb([d[i], d[i + 1], d[i + 2]]));
                        }
                    }
                }
                let _ = sysdirs::vfs::create_dir_all(out);
                let _ = img.save(out.join(format!("{iso:05.0}-{name}.png")));
            }
        }
    }

    #[test]
    fn hover_superseded_is_index_bound() {
        assert_eq!(JobResult::HoverSuperseded { index: 3, settings: Settings::default() }.index_mut().copied(), Some(3));
    }

    /// Every job the app waits for has a terminal result (sent when it crashes, aborts or is superseded), and it is
    /// the result that ends that waiting state. The match in `terminal_result` names every kind (a new one does not
    /// compile until it is sorted in); here the kinds that can be built without image data, the rest with a real
    /// file in `terminal_results_of_photo_jobs`.
    #[test]
    fn every_waiting_job_has_a_terminal_result() {
        let current = crate::live::Counter::new(0);
        let flag = || Arc::new(AtomicBool::new(false));
        let item = || (PathBuf::from("/nirgends/a.jpg"), Settings::default(), 0i64, crate::meta::Meta::default());
        let cases: Vec<(Job, fn(&JobResult) -> bool)> = vec![
            (Job::Open { index: 0, path: PathBuf::new(), settings: Settings::default(), copy: None, generation: crate::live::Generation::at(0, current.clone()) }, |r| matches!(r, JobResult::OpenFailed { .. })),
            (Job::Prefetch { index: 0, path: PathBuf::new(), settings: Settings::default(), copy: None, cancel: crate::live::Cancel::new() }, |r| matches!(r, JobResult::PrefetchFailed { .. })),
            (Job::RenderRegion { index: 0, id: crate::DocId::new(), settings: Settings::default(), region: [0; 4], factor: 1, generation: crate::live::Generation::at(0, current.clone()), edit: EditStamp::none(), part: None }, |r| matches!(r, JobResult::RegionFailed { superseded: false, .. })),
            (Job::RenderFull { index: 0, id: crate::DocId::new(), settings: Settings::default(), generation: crate::live::Generation::at(3, current.clone()), edit: EditStamp::none() }, |r| matches!(r, JobResult::FullFailed { outdated: false, sent: (3, 0), .. })),
            (Job::RenderDetailWide { index: 0, id: crate::DocId::new(), settings: Settings::default(), region: None, generation: crate::live::Generation::at(3, current.clone()), edit: EditStamp::none(), part: None }, |r| matches!(r, JobResult::FullFailed { outdated: false, sent: (3, 0), .. })),
            (Job::RenderDetailWide { index: 0, id: crate::DocId::new(), settings: Settings::default(), region: Some([0; 4]), generation: crate::live::Generation::at(0, current.clone()), edit: EditStamp::none(), part: None }, |r| matches!(r, JobResult::RegionFailed { superseded: false, .. })),
            (spp_job(false), |r| matches!(r, JobResult::SppFailed { prefetch: false, .. })),
            (spp_job(true), |r| matches!(r, JobResult::SppFailed { prefetch: true, .. })),
            (Job::ToneCurve { settings: Default::default(), key: "k".into() }, |r| matches!(r, JobResult::ToneCurve { data: Err(_), .. })),
            (Job::FilmProbe { settings: Default::default(), key: 5 }, |r| matches!(r, JobResult::FilmProbe { key: 5, image: Err(_), .. })),
            (Job::ExportLut { settings: Default::default(), name: String::new(), path: PathBuf::new() }, |r| matches!(r, JobResult::LutExported { result: Err(_) })),
            (Job::Camf { index: 0, path: PathBuf::new() }, |r| matches!(r, JobResult::Camf { camf: Err(_), .. })),
            (Job::ExportLookLut { id: crate::DocId::new(), settings: Default::default(), name: String::new(), path: PathBuf::new() }, |r| matches!(r, JobResult::LutExported { result: Err(_) })),
            (
                Job::Export { items: vec![item(), item()], format: Format::Jpeg { quality: 90 }, engine: Engine::Own, dir: PathBuf::new(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default() },
                // done == total ends the export in the app
                |r| matches!(r, JobResult::ExportProgress { done: 2, total: 2, failed: Some(_), .. }),
            ),
            (Job::ExportOriginal { items: vec![(PathBuf::new(), 0, None)], dir: PathBuf::new(), sidecars: false, names: Default::default() }, |r| matches!(r, JobResult::ExportProgress { done: 1, total: 1, failed: Some(_), .. })),
        ];
        for (j, fits) in &cases {
            let r = terminal_result(j).unwrap_or_else(|| panic!("{} has no terminal result", job_kind(j)));
            assert!(fits(&r), "{}: wrong terminal result", job_kind(j));
        }
        // documented as without a waiting state (nothing in the app freezes when no answer comes)
        let none: Vec<Job> = vec![
            Job::CameraJpeg { index: 0, path: PathBuf::new(), pair_raw: None },
            Job::Thumbnails { images: vec![], latest: crate::live::Latest::new(0, crate::live::Counter::new(0)), large: false, visible: false },
        ];
        for j in &none {
            assert!(terminal_result(j).is_none(), "{}", job_kind(j));
        }
    }

    /// The jobs of a loaded photo (real file, else skipped): each has the terminal result that ends its waiting
    /// state; index-bound ones stay index-bound (list changes map them like the real result).
    #[test]
    fn terminal_results_of_photo_jobs() {
        let Some(path) = super::session_lock_tests::test_file() else { return };
        let loaded = load(&path, &Settings::default(), || true).expect("open").expect("loaded");
        let (previews, id) = (loaded.previews.clone(), loaded.doc());
        let s = Settings::default();
        let cases: Vec<(Job, fn(&JobResult) -> bool)> = vec![
            (Job::Render { index: 2, id, stand: previews.stand, settings: s.clone(), before: false, full_size: [0, 0], zones: false, hues: crate::hue_hist::Want::None, live_thumb: false }, |r| matches!(r, JobResult::RenderFailed { index: 2, before: false, .. })),
            (Job::Prepare { index: 2, id, settings: s.clone(), own_key: develop::OwnKey::default() }, |r| matches!(r, JobResult::PrepareFailed { index: 2, .. })),
            (Job::HoverRender { index: 2, id, stand: previews.stand, settings: s.clone(), supersede: true }, |r| matches!(r, JobResult::HoverSuperseded { index: 2, .. })),
            (Job::SppInstall { index: 2, id, mode: s.spp_key_class(false), counts: previews.developed.lin.clone(), seconds: 0.0 }, |r| matches!(r, JobResult::SppFailed { index: 2, prefetch: false, .. })),
            (Job::FilmThumbs { index: 2, id: loaded.doc(), settings: s.clone(), modes: vec![], latest: crate::live::Latest::new(7, crate::live::Counter::new(7)), background: false }, |r| matches!(r, JobResult::FilmThumbs { key: 7, end: true, .. })),
            (Job::Variants { index: 2, id, list: vec![], key: 7 }, |r| matches!(r, JobResult::Variants { key: 7, .. })),
            (Job::Contact { index: 2, id, rows: vec![], key: 7, target: ContactTarget::Paper }, |r| matches!(r, JobResult::Contact { key: 7, end: true, .. })),
            (Job::SceneDistribution { index: 2, id, settings: s.clone(), key: 7 }, |r| matches!(r, JobResult::SceneDistribution { key: 7, .. })),
            (Job::ScanBounds { key: 7, image: 1, path: path.clone(), id, settings: s.clone() }, |r| matches!(r, JobResult::ScanBounds { key: 7, bounds: None, .. })),
            (Job::ExportLayers { id, dir: PathBuf::new(), flat_field: false }, |r| matches!(r, JobResult::LayersExported { result: Err(_) })),
        ];
        for (j, fits) in &cases {
            let mut r = terminal_result(j).unwrap_or_else(|| panic!("{} has no terminal result", job_kind(j)));
            assert!(fits(&r), "{}: wrong terminal result", job_kind(j));
            if let Some(i) = r.index_mut() {
                assert_eq!(*i, 2);
            }
        }
        // measurement only: nothing waits for it
        assert!(terminal_result(&Job::Stats { index: 0, id: crate::DocId::new(), rect: [0; 4] }).is_none());
    }

    /// The settings changed after the whole image was sent: it computes nothing (answers at once, outdated – the
    /// app neither pauses nor marks it failed) and is not counted as a duplicate.
    #[test]
    fn render_full_dropped_when_edit_changed() {
        let now = crate::live::Counter::new(10);
        let edit = EditStamp::current(&now);
        now.bump();
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let job = Job::RenderFull { index: 0, id: crate::DocId::new(), settings: Settings::default(), generation: crate::live::Generation::at(0, crate::live::Counter::new(0)), edit };
        let t = Instant::now();
        let r2 = results.clone();
        run_inner(job, &|r| r2.lock().unwrap().push(r));
        assert!(t.elapsed() < Duration::from_millis(200), "took {:?}", t.elapsed());
        let results = results.lock().unwrap();
        assert!(matches!(results.as_slice(), [JobResult::FullFailed { outdated: true, sent: (0, 10), .. }]), "{} results", results.len());
    }

    /// The same for a crop: outdated, it answers `RegionFailed { superseded: true }` (no 3-s pause in the app).
    #[test]
    fn render_region_dropped_when_edit_changed() {
        let now = crate::live::Counter::new(0);
        let edit = EditStamp::current(&now);
        assert!(edit.live());
        now.bump();
        assert!(!edit.live());
        assert!(EditStamp::none().live());
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let job = Job::RenderRegion { index: 0, id: crate::DocId::new(), settings: Settings::default(), region: [0, 0, 10, 10], factor: 1, generation: crate::live::Generation::at(0, crate::live::Counter::new(0)), edit, part: None };
        let r2 = results.clone();
        run_inner(job, &|r| r2.lock().unwrap().push(r));
        assert!(matches!(results.lock().unwrap().as_slice(), [JobResult::RegionFailed { superseded: true, .. }]));
    }

    /// A second whole image of the same photo, image change and settings counts as a duplicate; another image
    /// change or other settings do not.
    #[test]
    fn duplicate_whole_images_are_counted() {
        let o = Origin::Path(PathBuf::from("/nirgends/duplikat-test.X3F"));
        let before = FULL_DUPLICATES.load(Ordering::SeqCst);
        note_full_rendered(&o, 1, &Settings::default());
        note_full_rendered(&o, 2, &Settings::default());
        note_full_rendered(&o, 2, &Settings { exposure: 0.1, ..Settings::default() });
        assert_eq!(FULL_DUPLICATES.load(Ordering::SeqCst), before);
        note_full_rendered(&o, 2, &Settings::default());
        assert_eq!(FULL_DUPLICATES.load(Ordering::SeqCst), before + 1);
    }

    /// Opening: an older open still waiting at the gate gives way to a newer one. If the user has left its image it
    /// leaves at once without an answer (as before, after waiting); if not, it waits on and is opened as well.
    #[test]
    fn superseded_open_leaves_or_waits_on() {
        let _serial = global_gates_for_tests();
        let held = pools::gate::OPEN.lock();
        let results = Arc::new(Mutex::new(Vec::<usize>::new()));
        let current = crate::live::Counter::new(1);
        let open = |index: usize, generation: usize| {
            let (results, current) = (results.clone(), current.clone());
            sysdirs::thread::spawn(move || {
                let job = Job::Open { index, path: PathBuf::from("/nirgends/oeffnen-test.X3F"), settings: Settings::default(), copy: None, generation: crate::live::Generation::at(generation, current) };
                run_inner(job, &|r| {
                    if let JobResult::OpenFailed { index, .. } = r {
                        results.lock().unwrap().push(index);
                    }
                })
            })
        };
        let wait_for = |n: usize| {
            let t = Instant::now();
            while pools::gate::OPEN.snapshot().waiting.iter().sum::<usize>() < n {
                assert!(t.elapsed() < Duration::from_secs(5));
                sysdirs::thread::sleep(Duration::from_millis(2));
            }
        };
        // left: open 1 waits, the user moves on (generation 2), open 2 supersedes it – open 1 returns at once
        let first = open(1, 1);
        wait_for(1);
        current.set(2);
        let second = open(2, 2);
        let t = Instant::now();
        first.join().unwrap();
        assert!(t.elapsed() < Duration::from_secs(1), "the left open waited for the gate");
        // still wanted (same generation, e.g. the list was rebuilt): it waits on without key and is opened too
        let third = open(3, 2);
        wait_for(2);
        drop(held);
        second.join().unwrap();
        third.join().unwrap();
        let mut got = results.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec![2, 3], "the left open answered, or a wanted one did not");
    }

    /// Preloading: a newer preload of the same photo supersedes one still waiting, which answers `PrefetchFailed` at
    /// once (the app releases its marker); a preload waits with intent "soon".
    #[test]
    fn superseded_prefetch_answers_failed() {
        let _serial = global_gates_for_tests();
        let held = pools::gate::PREFETCH.lock();
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let prefetch = |index: usize| {
            let results = results.clone();
            sysdirs::thread::spawn(move || {
                let job = Job::Prefetch { index, path: PathBuf::from("/nirgends/vorladen-test.X3F"), settings: Settings::default(), copy: None, cancel: crate::live::Cancel::new() };
                run_inner(job, &|r| results.lock().unwrap().push(r))
            })
        };
        let first = prefetch(1);
        let t = Instant::now();
        while pools::gate::PREFETCH.snapshot().waiting[pools::Intent::Soon as usize] < 1 {
            assert!(t.elapsed() < Duration::from_secs(5));
            sysdirs::thread::sleep(Duration::from_millis(2));
        }
        let second = prefetch(2);
        first.join().unwrap();
        assert!(matches!(results.lock().unwrap().as_slice(), [JobResult::PrefetchFailed { index: 1 }]), "the older preload did not answer at once");
        drop(held);
        second.join().unwrap();
        assert_eq!(results.lock().unwrap().len(), 2);
    }

    /// The whole image is never superseded: two whole images of the same photo behind a held gate both answer
    /// (here `FullFailed`, as there is no image data), none disappears silently.
    #[test]
    fn render_full_is_never_superseded() {
        let _serial = global_gates_for_tests();
        let held = pools::gate::RENDER_FULL.lock();
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let current = crate::live::Counter::new(0);
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let job = Job::RenderFull { index: 0, id: crate::DocId::new(), settings: Settings::default(), generation: crate::live::Generation::at(0, current.clone()), edit: EditStamp::none() };
                let results = results.clone();
                sysdirs::thread::spawn(move || run_inner(job, &|r| results.lock().unwrap().push(r)))
            })
            .collect();
        let t = Instant::now();
        while pools::gate::RENDER_FULL.snapshot().waiting[pools::Intent::Visible as usize] < 2 {
            assert!(t.elapsed() < Duration::from_secs(5));
            sysdirs::thread::sleep(Duration::from_millis(2));
        }
        drop(held);
        for th in threads {
            th.join().unwrap();
        }
        let results = results.lock().unwrap();
        assert_eq!(results.iter().filter(|r| matches!(r, JobResult::FullFailed { .. })).count(), 2);
    }

    /// Two crops of the same photo wait behind the held gate: the older one is superseded (`RegionFailed` with
    /// `superseded`, no pause in the app), the newer one is computed.
    #[test]
    fn waiting_region_is_superseded_by_newer_region_of_same_photo() {
        let _serial = global_gates_for_tests();
        let Some(path) = super::session_lock_tests::test_file() else { return };
        let session = Arc::new(Mutex::new(Session::open(&path).unwrap()));
        let held = pools::gate::RENDER_REGION.lock();
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let current = crate::live::Counter::new(0);
        let mut threads = Vec::new();
        let id = crate::DocId::new();
        // a job only names the photo: its data comes from the register
        let _handle = crate::docs::add(id, crate::docs::Entry { session: Some(session.clone()), ..Default::default() });
        for k in 0..2u32 {
            let job = Job::RenderRegion { index: 0, id, settings: Settings::default(), region: [100 * (k as usize + 1), 100, 200, 150], factor: 1, generation: crate::live::Generation::at(0, current.clone()), edit: EditStamp::none(), part: None };
            let results = results.clone();
            threads.push(sysdirs::thread::spawn(move || run_inner(job, &|r| results.lock().unwrap().push(r))));
            sysdirs::thread::sleep(Duration::from_millis(50));
        }
        drop(held);
        for th in threads {
            th.join().unwrap();
        }
        let results = results.lock().unwrap();
        let superseded = results.iter().filter(|r| matches!(r, JobResult::RegionFailed { superseded: true, .. })).count();
        let rendered: Vec<[usize; 4]> = results.iter().filter_map(|r| match r { JobResult::RegionRendered { region, .. } => Some(*region), _ => None }).collect();
        assert_eq!((superseded, rendered.len()), (1, 1), "{} results", results.len());
        assert_eq!(rendered[0][0], 200, "the newer crop (x = 200) is the one computed");
    }

    /// Hover storm: the crops' gate is held; ten hover previews of the same photo arrive one after another; only the
    /// newest is computed, the nine older ones answer `HoverSuperseded` (sum ten, nothing is lost).
    #[test]
    fn hover_storm_renders_only_the_latest() {
        let _serial = global_gates_for_tests();
        let Some(path) = super::session_lock_tests::test_file() else { return };
        let loaded = load(&path, &Settings::default(), || true).expect("open").expect("loaded");
        let (id, stand) = (loaded.doc(), loaded.previews.stand);
        let held = pools::gate::RENDER_REGION.lock();
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let mut settings = Vec::new();
        let mut threads = Vec::new();
        for k in 0..10 {
            let mut s = Settings::default();
            s.exposure = 0.01 * (k + 1) as f64;
            settings.push(s.clone());
            let job = Job::HoverRender { index: 0, id, stand, settings: s, supersede: true };
            assert!(terminal_result(&job).is_some());
            let results = results.clone();
            threads.push(sysdirs::thread::spawn(move || run_inner(job, &|r| results.lock().unwrap().push(r))));
            // in line one after another (the newer one supersedes the older one at once)
            sysdirs::thread::sleep(Duration::from_millis(20));
        }
        sysdirs::thread::sleep(Duration::from_millis(300));
        drop(held);
        for t in threads {
            t.join().unwrap();
        }
        let results = results.lock().unwrap();
        let rendered: Vec<&Settings> = results.iter().filter_map(|r| match r { JobResult::HoverRendered { settings, .. } => Some(settings), _ => None }).collect();
        let superseded = results.iter().filter(|r| matches!(r, JobResult::HoverSuperseded { .. })).count();
        assert_eq!((rendered.len(), superseded), (1, 9), "rendered {}, superseded {superseded}", rendered.len());
        assert_eq!(rendered[0], &settings[9], "the newest hover is the one computed");
    }

    fn spp_job(prefetch: bool) -> Job {
        Job::Spp { index: 0, path: PathBuf::from("/nirgends.X3F"), id: None, mode: Settings::default().spp_key_class(false), cancel: { let c = crate::live::Cancel::new(); c.cancel(); c }, prefetch, only: None }
    }

    /// Gate held; a base computed ahead (soon) waits first, then the visible one arrives: after the release the
    /// visible one returns first (both return right after the gate because `cancel` is set).
    #[test]
    fn visible_spp_base_goes_before_prefetch() {
        let _serial = global_gates_for_tests();
        let gate = &pools::gate::SPP_BASE;
        let held = gate.lock();
        // the order is taken when the gate is granted: both jobs return right after it, so the order in which they
        // finish is a race (it once came out the other way round)
        gate.record_grants();
        let run = |name: &'static str, intent: pools::Intent, job: Job| {
            sysdirs::thread::Builder::new()
                .name(name.into())
                .spawn(move || {
                    pools::set_intent(intent);
                    run_inner(job, &|_| {});
                })
                .unwrap()
        };
        let ahead = run("ahead", pools::Intent::Soon, spp_job(true));
        let t = Instant::now();
        while gate.snapshot().waiting[pools::Intent::Soon as usize] < 1 {
            assert!(t.elapsed() < Duration::from_secs(5));
            sysdirs::thread::sleep(Duration::from_millis(2));
        }
        let visible = run("visible", pools::Intent::Visible, spp_job(false));
        while gate.snapshot().waiting[pools::Intent::Visible as usize] < 1 {
            assert!(t.elapsed() < Duration::from_secs(5));
            sysdirs::thread::sleep(Duration::from_millis(2));
        }
        drop(held);
        visible.join().unwrap();
        ahead.join().unwrap();
        // only these two threads (another test may pass the global gate meanwhile)
        let grants: Vec<String> = gate.take_grants().into_iter().filter(|n| n == "visible" || n == "ahead").collect();
        assert_eq!(grants, vec!["visible", "ahead"]);
    }
}

/// The Sigma session is locked only to clone handles or to install a base; computing and writing run without it
/// With a real file (`GRAINEO_TEST_X3F` first entry or `DP2M5418.X3F` in `GRAINEO_TEST_MERRILL_DIR`),
/// skipped otherwise.
#[cfg(test)]
mod session_lock_tests {
    use super::*;
    use std::time::Duration;
use sysdirs::clock::Instant;

    pub(super) fn test_file() -> Option<PathBuf> {
        if let Ok(v) = crate::env::var("GRAINEO_TEST_X3F") {
            if let Some(p) = v.split(';').map(PathBuf::from).find(|p| p.is_file()) {
                return Some(p);
            }
        }
        let dir = std::env::var_os("GRAINEO_TEST_MERRILL_DIR").map(PathBuf::from)?;
        Some(dir.join("DP2M5418.X3F")).filter(|p| p.is_file())
    }

    /// The test holds the session while `job` starts (it waits at the lock), releases it after 200 ms and takes it
    /// again at once: with the lock taken only to clone the handles the test gets it back within milliseconds while
    /// the job still computes; a job that computes under the lock keeps the test out until it is done. Returns (time
    /// until the session was free again, whether the job had not yet reported by then).
    fn regain_session_during(session: &Arc<Mutex<Session>>, job: Job, wanted: impl Fn(&JobResult) -> bool + Send + Sync + 'static) -> (Duration, bool) {
        let reported = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let held = session.lock().unwrap();
        let r2 = reported.clone();
        let worker = sysdirs::thread::spawn(move || {
            run_inner(job, &|r| {
                if wanted(&r) {
                    r2.store(true, Ordering::SeqCst);
                }
            });
        });
        sysdirs::thread::sleep(Duration::from_millis(200));
        drop(held);
        let t = Instant::now();
        let free_again = loop {
            if let Ok(g) = session.try_lock() {
                drop(g);
                break t.elapsed();
            }
            assert!(t.elapsed() < Duration::from_secs(30), "session never free again");
            sysdirs::thread::yield_now();
        };
        let early = !reported.load(Ordering::SeqCst);
        worker.join().unwrap();
        assert!(reported.load(Ordering::SeqCst), "job did not report");
        (free_again, early)
    }

    #[test]
    fn stats_do_not_hold_the_session() {
        let Some(path) = test_file() else { return };
        let session = Arc::new(Mutex::new(Session::open(&path).unwrap()));
        let [w, h] = session.lock().unwrap().size();
        let id = crate::DocId::new();
        let _handle = crate::docs::add(id, crate::docs::Entry { session: Some(session.clone()), ..Default::default() });
        let (free_again, _) = regain_session_during(&session, Job::Stats { index: 0, id, rect: [0, 0, w, h] }, |r| matches!(r, JobResult::Stats { .. }));
        assert!(free_again < Duration::from_millis(50), "stats held the session for {free_again:?}");
    }

    #[test]
    fn layers_export_does_not_hold_the_session() {
        let Some(path) = test_file() else { return };
        let session = Arc::new(Mutex::new(Session::open(&path).unwrap()));
        let dir = sysdirs::temp_dir().join(format!("graineo-layers-{}", sysdirs::process::id()));
        let d2 = dir.clone();
        let id = crate::DocId::new();
        let _handle = crate::docs::add(id, crate::docs::Entry { session: Some(session.clone()), ..Default::default() });
        let (free_again, early) = regain_session_during(&session, Job::ExportLayers { id, dir: dir.clone(), flat_field: false }, move |r| matches!(r, JobResult::LayersExported { result: Ok(d) } if *d == d2));
        let _ = sysdirs::vfs::remove_dir_all(dir);
        assert!(free_again < Duration::from_millis(50), "layers export held the session for {free_again:?}");
        assert!(early, "the session was free only after the export had finished");
    }

    #[test]
    fn spp_install_preview_equals_old_path() {
        let Some(path) = test_file() else { return };
        let settings = Settings::default();
        let key = settings.spp_key(&path);
        let counts = develop::diskcache::working_key(&path, &key, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        // old path: install, then preview from the session's base
        let mut session = Session::open(&path).unwrap();
        session.install_spp(key.clone(), counts.clone());
        let old = Preview::from_spp(&session.spp_base().unwrap(), session.spp_matrix().unwrap(), PREVIEW_EDGE);
        // new path: preview from a local base, then install
        let session = Arc::new(Mutex::new(Session::open(&path).unwrap()));
        let new = install_spp_with_preview(&session, key.clone(), counts);
        assert_eq!(old.lin.data, new.lin.data);
        let cal = session.lock().unwrap().cal.clone();
        assert_eq!(old.fill_map.get(&old.lin, &cal), new.fill_map.get(&new.lin, &cal));
        assert!(session.lock().unwrap().has_spp_for(&settings));
    }

    /// Merrill set to black and white with its grey base on screen: the tiles of Sigma's colour modes are in colour
    /// (own pipeline), the black-and-white tile and the hover preview of black and white stay grey (grey base).
    #[test]
    fn colour_tiles_of_black_and_white_are_in_colour() {
        let Some(path) = test_file() else { return };
        let mono = Settings { monochrome: true, ..Settings::default() };
        let loaded = load(&path, &mono, || true).expect("open").expect("loaded");
        let session = loaded.session.clone().unwrap();
        let key = mono.spp_key(&path);
        assert!(key.mono, "Merrill: grey base");
        let counts = develop::diskcache::working_key(&path, &key, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let mut previews = loaded.previews.clone();
        previews.spp = Some(Arc::new(install_spp_with_preview(&session, key, counts)));
        let colour = Settings { monochrome: false, ..mono.clone() };
        assert!(Arc::ptr_eq(developed_preview(&previews, &mono), previews.spp.as_ref().unwrap()));
        assert!(Arc::ptr_eq(developed_preview(&previews, &colour), &previews.developed), "a grey base never stands in for colour");
        let tiles = Mutex::new(std::collections::HashMap::new());
        let modes = vec!["sigma:".to_string(), crate::film_tiles::SIGMA_MONO_KEY.to_string()];
        film_thumbs(0, &previews, &loaded.cal, &mono, &crate::live::Latest::new(1, crate::live::Counter::new(1)), &modes, false, &|r| {
            if let JobResult::FilmThumbs { thumbs, .. } = r {
                for (id, img) in thumbs {
                    tiles.lock().unwrap().insert(id, img.expect("tile").2);
                }
            }
        });
        // mean spread between the channels (8 bit)
        let chroma = |rgb: &[u8]| rgb.chunks_exact(3).map(|p| (p.iter().max().unwrap() - p.iter().min().unwrap()) as f64).sum::<f64>() / (rgb.len() / 3) as f64;
        let tiles = tiles.into_inner().unwrap();
        let (c, m) = (chroma(&tiles["sigma:"]), chroma(&tiles[crate::film_tiles::SIGMA_MONO_KEY]));
        println!("colour tile: mean channel spread {c:.2}, black-and-white tile {m:.2}");
        assert!(c > 5.0, "colour tile is grey ({c:.2})");
        assert!(m < 0.5, "black-and-white tile has colour ({m:.2})");
    }
}

/// Tests that hold the app's global gates (`pools::gate`) or count their waiters run one after another: in one test
/// process a waiter of another test (e.g. the neighbour preload of the lock-up test) is counted as well – the check
/// "my waiter is in line" then passed too early, and the older preload could end up the newer one and wait forever.
#[cfg(any(test, feature = "test-support"))]
pub fn global_gates_for_tests() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Classic cameras open with the exact view as the first picture ([`classic_exact_preview`]). With Classic files in
/// `GRAINEO_TEST_CLASSIC_DIR` (folders separated by ":"; skipped otherwise). With `--nocapture` it prints the colour
/// difference of the first picture against the export (fitted to 1600 px) before (own quick pipeline) and now, and the
/// times to the first picture.
#[cfg(test)]
mod classic_first_picture_tests {
    use super::*;
    use sysdirs::clock::Instant;

    fn classic_files() -> Vec<PathBuf> {
        let Ok(dirs) = std::env::var("GRAINEO_TEST_CLASSIC_DIR") else { return Vec::new() };
        let mut files: Vec<PathBuf> = dirs
            .split(':')
            .filter_map(|d| sysdirs::vfs::read_dir(d).ok())
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("x3f")) && develop::quattro::is_classic(p))
            .collect();
        files.sort();
        files
    }

    /// sRGB (8 bit) → CIE L*a*b* (D65).
    fn lab(p: &[u8]) -> [f64; 3] {
        let l = |v: u8| {
            let c = f64::from(v) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let (r, g, b) = (l(p[0]), l(p[1]), l(p[2]));
        let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
        let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
        let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
        let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
        [116.0 * f(y) - 16.0, 500.0 * (f(x) - f(y)), 200.0 * (f(y) - f(z))]
    }

    /// CIEDE2000 (Sharma et al. 2005, kL = kC = kH = 1).
    fn de00(a: [f64; 3], b: [f64; 3]) -> f64 {
        let (c1, c2) = (a[1].hypot(a[2]), b[1].hypot(b[2]));
        let cb = (c1 + c2) / 2.0;
        let g = 0.5 * (1.0 - (cb.powi(7) / (cb.powi(7) + 25f64.powi(7))).sqrt());
        let (a1p, a2p) = ((1.0 + g) * a[1], (1.0 + g) * b[1]);
        let (c1p, c2p) = (a1p.hypot(a[2]), a2p.hypot(b[2]));
        let hue = |y: f64, x: f64| if x == 0.0 && y == 0.0 { 0.0 } else { y.atan2(x).to_degrees().rem_euclid(360.0) };
        let (h1, h2) = (hue(a[2], a1p), hue(b[2], a2p));
        let mut dh = h2 - h1;
        if dh > 180.0 {
            dh -= 360.0;
        } else if dh < -180.0 {
            dh += 360.0;
        }
        if c1p * c2p == 0.0 {
            dh = 0.0;
        }
        let (dl, dc) = (b[0] - a[0], c2p - c1p);
        let dh_big = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();
        let lb = (a[0] + b[0]) / 2.0;
        let cbp = (c1p + c2p) / 2.0;
        let hs = h1 + h2;
        let hb = if c1p * c2p == 0.0 { hs } else if (h1 - h2).abs() > 180.0 { (hs + 360.0) / 2.0 } else { hs / 2.0 };
        let t = 1.0 - 0.17 * (hb - 30.0).to_radians().cos() + 0.24 * (2.0 * hb).to_radians().cos() + 0.32 * (3.0 * hb + 6.0).to_radians().cos() - 0.2 * (4.0 * hb - 63.0).to_radians().cos();
        let dth = 30.0 * (-((hb - 275.0) / 25.0).powi(2)).exp();
        let rc = 2.0 * (cbp.powi(7) / (cbp.powi(7) + 25f64.powi(7))).sqrt();
        let sl = 1.0 + 0.015 * (lb - 50.0).powi(2) / (20.0 + (lb - 50.0).powi(2)).sqrt();
        let (sc, sh) = (1.0 + 0.045 * cbp, 1.0 + 0.015 * cbp * t);
        let rt = -(2.0 * dth).to_radians().sin() * rc;
        ((dl / sl).powi(2) + (dc / sc).powi(2) + (dh_big / sh).powi(2) + rt * (dc / sc) * (dh_big / sh)).sqrt()
    }

    /// Fitted to `edge` px on the longer side (area average).
    fn fitted(img: &develop::Rgb16, edge: u32) -> image::RgbImage {
        let rgb = image::RgbImage::from_raw(img.width as u32, img.height as u32, img.to_rgb8()).unwrap();
        let k = f64::from(edge) / f64::from(rgb.width().max(rgb.height()));
        image::imageops::thumbnail(&rgb, (f64::from(rgb.width()) * k).round() as u32, (f64::from(rgb.height()) * k).round() as u32)
    }

    /// ΔE00 mean, 95th percentile, mean ΔL* of `a` against the reference `r`.
    fn difference(a: &image::RgbImage, r: &image::RgbImage) -> (f64, f64, f64) {
        assert_eq!(a.dimensions(), r.dimensions());
        let (mut de, mut dl) = (Vec::new(), 0.0);
        for (p, q) in a.as_raw().chunks(3).zip(r.as_raw().chunks(3)) {
            let (x, y) = (lab(p), lab(q));
            de.push(de00(x, y));
            dl += x[0] - y[0];
        }
        let n = de.len() as f64;
        let mean = de.iter().sum::<f64>() / n;
        de.sort_by(f64::total_cmp);
        (mean, de[((n * 0.95) as usize).min(de.len() - 1)], dl / n)
    }

    #[test]
    fn classic_first_picture_is_the_exact_view() {
        let settings = Settings::default();
        for path in classic_files() {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            // before: open + own quick previews (what the first picture was made of)
            develop::quattro::forget(&path);
            let t = Instant::now();
            let session = Session::open_for(&path, &settings).unwrap();
            let t_open = t.elapsed();
            let old = previews(&session, &settings);
            let t_before = t.elapsed();
            // the exact view alone (from the finished preparation)
            let t_exact = Instant::now();
            let exact = classic_exact_preview(&session, &settings);
            let t_exact = t_exact.elapsed();
            // now: opening, own previews and the exact view alongside, as in `load`
            develop::quattro::forget(&path);
            let t = Instant::now();
            let session = Session::open_for(&path, &settings).unwrap();
            let (mut now, exact_again) = rayon::join(|| previews(&session, &settings), || classic_exact_preview(&session, &settings));
            now.spp = exact_again;
            let t_now = t.elapsed();
            assert_eq!(exact.map(|p| p.lin.data.clone()), now.spp.as_ref().map(|p| p.lin.data.clone()));
            // the whole opening as the app does it
            develop::quattro::forget(&path);
            let t = Instant::now();
            let loaded = load(&path, &settings, || true).unwrap().unwrap();
            let t_load = t.elapsed();
            assert!(loaded.previews.spp.is_some(), "{name}: opened without the exact view");

            // the first picture renders from the exact view, the same as the view after the base job
            let cal = &session.cal;
            let first = sigma_preview(&now, &settings).render(cal, &settings);
            let exact = Preview::from_spp(&session.spp_base().unwrap(), session.spp_matrix().unwrap(), PREVIEW_EDGE).render(cal, &settings);
            assert_eq!(first.data, exact.data, "{name}: first picture is not the exact view");
            let before = sigma_preview(&old, &settings).render(cal, &settings);
            let export = {
                let mut s = Session::open_for(&path, &settings).unwrap();
                s.render_full(&settings).unwrap()
            };
            let r = fitted(&export, 1600);
            let (b, n) = (difference(&fitted(&before, 1600), &r), difference(&fitted(&first, 1600), &r));
            eprintln!(
                "{name}: first picture against export (1600 px) before ΔE00 {:.2} / p95 {:.2} / ΔL {:+.2}, now ΔE00 {:.2} / p95 {:.2} / ΔL {:+.2}; \
                 open {:.0} ms, first picture before {:.0} ms, now {:.0} ms (exact view alone {:.0} ms; whole load {:.0} ms)",
                b.0,
                b.1,
                b.2,
                n.0,
                n.1,
                n.2,
                t_open.as_secs_f64() * 1e3,
                t_before.as_secs_f64() * 1e3,
                t_now.as_secs_f64() * 1e3,
                t_exact.as_secs_f64() * 1e3,
                t_load.as_secs_f64() * 1e3
            );
        }
    }
}

/// 8-bit picture of a developed image for the screen: a merged photo (HDR) is dithered, its smooth, almost noise-free
/// gradients would otherwise show contour steps on an 8-bit display; every other photo as before.
fn rgb8_for(doc: &rawdev::RawDoc, img: &develop::Rgb16) -> Vec<u8> {
    if doc.merged.is_some() && crate::env::var_os("GRAINEO_HDR_NO_DITHER").is_none() {
        img.to_rgb8_dithered()
    } else {
        img.to_rgb8()
    }
}

/// `Job::Auto` (the auto row of the open photo, computed in the engine) gives the same settings as the former direct
/// calls in the interface thread. Photos: `GRAINEO_TEST_AUTO_DIR=<folder with DP1MhSLI0100.X3F, DP3M0454.X3F,
/// DSCF7106.RAF>`; without it the test is skipped.
#[cfg(test)]
mod auto_job_tests {
    use super::*;
    use crate::auto::{white_balance_auto, Auto};

    /// The former interface-thread path of each button (`App::run_auto` before `Job::Auto`).
    fn direct(a: Auto, l: &Doc, hist: &[Vec<u32>; 3], s: &Settings) -> Settings {
        let mut s = s.clone();
        match a {
            Auto::WhiteBalance => {
                let presets: Vec<String> = l.cal.wb_presets.iter().map(|p| p.name.clone()).collect();
                white_balance_auto(&mut s, l.previews.foreign.is_some(), &presets);
            }
            Auto::Tone => match &l.previews.foreign {
                Some(doc) => {
                    doc.auto_tone(&mut s);
                }
                None => {
                    crate::auto::auto_tone(&l.previews, &l.cal, &mut s);
                }
            },
            Auto::Curve => {
                let acted = !s.bypass.curve;
                crate::curve_auto::brightness(&mut s.tone_curve, hist, acted);
            }
            Auto::Perspective => {
                use develop::geometry::{self, Frame};
                let ([fw, fh], cam) = (l.full_size, l.cal.orientation);
                let base = Frame { angle: s.crop_angle, ..Frame::full_settings(&s, fw, fh, cam) };
                let segs = develop::upright::detect(&l.previews.developed.lin, &base);
                if let Ok(u) = develop::upright::solve(&segs, &base, develop::upright::Mode::Auto) {
                    s.perspective_guides = Default::default();
                    geometry::set_transform(&mut s, u.angle, u.pv, u.ph, fw, fh, cam);
                }
            }
        }
        s
    }

    /// The register keeps the previews the interface uses (`Loaded::update_previews`), and `Job::FilmThumbs` by
    /// `DocId` gives the same tiles as computing them from the interface's previews directly (Sigma: films, colour
    /// modes, black and white; other formats: films and camera looks).
    #[test]
    fn film_thumbs_job_by_id_equals_direct_call() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        for name in ["DP3M0454.X3F", "DSCF7106.RAF"] {
            let s = Settings::default();
            let mut l = load(&dir.join(name), &s, || true).expect("load").expect("loaded");
            let (p, _) = crate::docs::previews(l.doc()).expect("previews registered");
            assert!(Arc::ptr_eq(&p.developed, &l.previews.developed), "{name}: registered previews");
            // a change by the interface reaches the register
            let own = l.previews.own_key.clone();
            l.set_previews(|p| p.own_key = own.clone());
            assert!(crate::docs::previews(l.doc()).unwrap().0.own_key == own);
            let mut modes = vec!["kodak_portra_400".to_string()];
            match &l.facts {
                Some(f) => modes.extend(f.looks.iter().take(2).map(|k| format!("look:{k}"))),
                None => modes.extend(["sigma:".to_string(), crate::film_tiles::SIGMA_MONO_KEY.to_string()]),
            }
            let collect = |f: &dyn Fn(&(dyn Fn(JobResult) + Sync))| {
                let tiles = Mutex::new(Vec::new());
                f(&|r| {
                    if let JobResult::FilmThumbs { index: 3, key: 9, thumbs, end, .. } = r {
                        tiles.lock().unwrap().push((thumbs, end));
                    }
                });
                tiles.into_inner().unwrap()
            };
            let latest = || crate::live::Latest::new(9, crate::live::Counter::new(9));
            let want = collect(&|send| film_thumbs(3, &l.previews, &l.cal, &s, &latest(), &modes, false, send));
            let got = collect(&|send| run(Job::FilmThumbs { index: 3, id: l.doc(), settings: s.clone(), modes: modes.clone(), latest: latest(), background: false }, send));
            assert!(want.iter().filter(|(t, _)| !t.is_empty()).count() >= 3, "{name}: tiles computed");
            assert!(got == want, "{name}: same tiles");
            eprintln!("{name} film tiles by id: {} answers, same", got.len());
        }
    }

    /// `Job::Render`/`HoverRender` by `DocId` and stand render the same pixels as the interface's previews directly
    /// (Sigma and other formats); once the previews moved on (`Loaded::update_previews`) a job of the old stand
    /// computes nothing and answers outdated (`RenderFailed { outdated }`, `HoverSuperseded`). The jobs that take
    /// the previews at execution (variants, contact rows, scene, scan bounds, Auto) equal the direct computation too.
    #[test]
    fn render_jobs_by_id_equal_direct_calls() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        for name in ["DP3M0454.X3F", "DSCF7106.RAF"] {
            let mut s = Settings::default();
            s.exposure = 0.3;
            let mut l = load(&dir.join(name), &Settings::default(), || true).expect("load").expect("loaded");
            let direct = |p: &Previews| -> Vec<u8> {
                match &p.foreign {
                    Some(doc) => rgb8_for(doc, &doc.render_preview(&s)),
                    None => sigma_preview(p, &s).render(&l.cal, &s).to_rgb8(),
                }
            };
            let want = direct(&l.previews);
            let collect = |job: Job| {
                let out = Mutex::new(Vec::new());
                run(job, &|r| out.lock().unwrap().push(r));
                out.into_inner().unwrap()
            };
            let (id, stand) = (l.doc(), l.previews.stand);
            let got = collect(Job::Render { index: 3, id, stand, settings: s.clone(), before: false, full_size: l.full_size, zones: false, hues: crate::hue_hist::Want::None, live_thumb: false });
            let shown = got.iter().find_map(|r| if let JobResult::Rendered { index: 3, shown, .. } = r { Some(shown.rgb.clone()) } else { None }).expect("rendered");
            assert!(*shown == want, "{name}: render by id");
            let got = collect(Job::HoverRender { index: 3, id, stand, settings: s.clone(), supersede: false });
            assert!(got.iter().any(|r| matches!(r, JobResult::HoverRendered { index: 3, rgb, .. } if *rgb == want)), "{name}: hover by id");
            // variants equal the direct staged render
            let mut cache = StageCache::default();
            let r = render_cached(&mut cache, &l.previews, &l.cal, &s, 220, false);
            let (w, h, rgb) = shrink_staged(&r, 220);
            let want_variant = upright("a".into(), w, h, rgb, r.orientation);
            let got = collect(Job::Variants { index: 3, id, list: vec![("a".into(), s.clone())], key: 5 });
            assert!(got.iter().any(|r| matches!(r, JobResult::Variants { key: 5, images, .. } if images.first() == Some(&want_variant))), "{name}: variants by id");
            // the previews move on: the old stand is outdated
            let own = l.previews.own_key.clone();
            l.set_previews(|p| p.own_key = own.clone());
            assert_ne!(l.previews.stand, stand);
            let got = collect(Job::Render { index: 3, id, stand, settings: s.clone(), before: false, full_size: l.full_size, zones: false, hues: crate::hue_hist::Want::None, live_thumb: false });
            assert!(matches!(got.as_slice(), [JobResult::RenderFailed { index: 3, outdated: true, .. }]), "{name}: outdated render");
            let got = collect(Job::HoverRender { index: 3, id, stand, settings: s.clone(), supersede: false });
            assert!(matches!(got.as_slice(), [JobResult::HoverSuperseded { index: 3, .. }]), "{name}: outdated hover");
            let got = collect(Job::Render { index: 3, id, stand: l.previews.stand, settings: s.clone(), before: false, full_size: l.full_size, zones: false, hues: crate::hue_hist::Want::None, live_thumb: false });
            assert!(got.iter().any(|r| matches!(r, JobResult::Rendered { index: 3, .. })), "{name}: new stand renders");
            // a photo no longer open: end messages
            drop(l);
            let got = collect(Job::Variants { index: 3, id, list: vec![("a".into(), s.clone())], key: 5 });
            assert!(matches!(got.as_slice(), [JobResult::Variants { key: 5, images, .. }] if images.is_empty()), "{name}: gone");
            eprintln!("{name} render/hover/variants by id: same, outdated stand dropped");
        }
    }

    /// `JobResult::Opened` carries only plain data (`OpenedDoc`): the same photo as loading it directly (preview and
    /// camera facts, histograms, info), the register holds the previews; dropping the data frees the entry.
    #[test]
    fn opened_data_attached_equals_direct_load() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        for name in ["DP3M0454.X3F", "DSCF7106.RAF"] {
            let s = Settings::default();
            let path = dir.join(name);
            let want = load(&path, &s, || true).expect("load").expect("loaded");
            let got = Mutex::new(None);
            run(Job::Open { index: 4, path: path.clone(), settings: s.clone(), copy: None, generation: crate::live::Generation::at(0, crate::live::Counter::new(0)) }, &|r| {
                if let JobResult::Opened { index: 4, loaded, prefetch: false } = r {
                    *got.lock().unwrap() = Some(loaded);
                }
            });
            let data = got.into_inner().unwrap().expect("opened");
            let id = data.doc();
            let l: Loaded = data;
            assert_eq!(l.doc(), id);
            let (registered, _) = crate::docs::previews(id).expect("previews registered");
            assert!(registered.developed.lin.data == want.previews.developed.lin.data, "{name}: preview pixels");
            assert_eq!(l.previews.developed_size, [want.previews.developed.lin.width, want.previews.developed.lin.height]);
            assert_eq!(*l.cal, want.cal.facts());
            assert_eq!((l.histograms.clone(), l.info.clone(), l.full_size, l.facts.clone(), l.summary.clone()), (want.histograms.clone(), want.info.clone(), want.full_size, want.facts.clone(), want.summary.clone()), "{name}");
            assert_eq!(l.previews.sigma, want.session.is_some());
            drop(l);
            assert!(crate::docs::get(id).is_none(), "{name}: entry freed with the data");
            eprintln!("{name}: opened data attached, same");
        }
    }

    /// `Job::ChartScene` (colour chart dialog, formerly its own thread) gives the same scene image as computing it
    /// directly, for Sigma and other formats.
    #[test]
    fn chart_scene_job_equals_direct_call() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        for name in ["DP3M0454.X3F", "DSCF7106.RAF"] {
            let mut s = Settings::default();
            let l = load(&dir.join(name), &s, || true).expect("load").expect("loaded");
            s.chart = None;
            let want = crate::chart_scene::scene(&l.previews, &l.cal, &s).expect("scene");
            let got = std::sync::Mutex::new(None);
            run(Job::ChartScene { index: 3, image: 7, id: l.doc(), settings: s.clone() }, &|r| {
                if let JobResult::ChartScene { index: 3, image: 7, result } = r {
                    *got.lock().unwrap() = Some(result);
                }
            });
            let got = got.into_inner().unwrap().expect("answer").expect("scene");
            assert_eq!((got.width, got.height), (want.width, want.height), "{name}");
            assert!(got.data == want.data, "{name}");
            eprintln!("{name} chart scene {}×{}: same", got.width, got.height);
        }
    }

    /// `Job::ExportLookLut` with only the `DocId` (the document from the register) writes the same `.cube` as the
    /// document directly; a photo no longer open gives an error.
    #[test]
    fn look_lut_job_by_id_equals_direct_call() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        let mut s = Settings::default();
        let l = load(&dir.join("DSCF7106.RAF"), &s, || true).expect("load").expect("loaded");
        let facts = l.facts.clone().expect("facts");
        s.raw.look = facts.looks.first().cloned().expect("a bundled look");
        assert!(facts.look_exportable(&s));
        let doc = l.previews.foreign.clone().unwrap();
        let want = doc.look_cube(&s, "T").unwrap();
        let out = sysdirs::temp_dir().join(format!("graineo-look-lut-{}.cube", sysdirs::process::id()));
        let result = std::sync::Mutex::new(None);
        let job = |id| Job::ExportLookLut { id, settings: s.clone(), name: "T".into(), path: out.clone() };
        run(job(l.doc()), &|r| {
            if let JobResult::LutExported { result: r } = r {
                *result.lock().unwrap() = Some(r);
            }
        });
        assert!(result.lock().unwrap().take().expect("answer").is_ok());
        assert_eq!(sysdirs::vfs::read_to_string(&out).unwrap(), want);
        let _ = sysdirs::vfs::remove_file(&out);
        run(job(crate::DocId::new()), &|r| {
            if let JobResult::LutExported { result: r } = r {
                *result.lock().unwrap() = Some(r);
            }
        });
        assert!(result.lock().unwrap().take().expect("answer").is_err());
    }

    /// The Lightroom start values the engine resolves when opening (Upright from Lightroom solved on the preview)
    /// equal the former resolution in the interface (same steps on a loaded photo). DSCF7106 copy with an XMP
    /// carrying `crs:` values and `PerspectiveUpright`.
    #[test]
    fn open_job_lr_start_equals_former_resolution() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        let tmp = sysdirs::temp_dir().join(format!("graineo-lr-start-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("DSCF7106.RAF");
        sysdirs::vfs::copy(dir.join("DSCF7106.RAF"), &path).unwrap();
        for upright in ["1", "2", "3"] {
            let xmp = format!(r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.50" crs:Contrast2012="+20" crs:PerspectiveUpright="{upright}"/></rdf:RDF></x:xmpmeta>"#);
            sysdirs::vfs::write(tmp.join("DSCF7106.xmp"), xmp).unwrap();
            let s = Settings::default();
            // former way: the interface resolved the loaded photo's start values
            let l = load(&path, &s, || true).expect("load").expect("loaded");
            let want = crate::raw_open::resolve_lr_start(&l, None);
            assert!(want.is_some(), "XMP start values read");
            let got = std::sync::Mutex::new(None);
            run(Job::Open { index: 0, path: path.clone(), settings: s.clone(), copy: None, generation: crate::live::Generation::at(0, crate::live::Counter::new(0)) }, &|r| {
                if let JobResult::Opened { loaded, .. } = r {
                    *got.lock().unwrap() = Some(loaded.lr_start.clone());
                }
            });
            let got = got.into_inner().unwrap().expect("opened");
            assert_eq!(got, want, "upright {upright}");
            let w = want.unwrap();
            eprintln!("upright {upright}: angle {:.2}, exposure {:.2}", w.crop_angle, w.exposure);
        }
        let _ = sysdirs::vfs::remove_dir_all(&tmp);
    }

    /// Crop and whole image by register entry (the job names only the photo) equal the direct calls on the photo's
    /// data, Sigma and other formats.
    #[test]
    fn region_and_full_jobs_by_id_equal_direct_calls() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        for name in ["DP3M0454.X3F", "DSCF7106.RAF"] {
            let s = Settings::default();
            let l = load(&dir.join(name), &s, || true).expect("load").expect("loaded");
            let region = [200, 150, 320, 240];
            let gen = || crate::live::Generation::at(0, crate::live::Counter::new(0));
            let want_region = match (&l.previews.foreign, &l.session) {
                (Some(d), _) => rgb8_for(d, &d.render_grain_region(&s, region, 1).unwrap()),
                (None, Some(sess)) => {
                    let (cal, base) = { let g = sess.lock().unwrap(); (g.cal.clone(), g.spp_snapshot()) };
                    match base.and_then(|b| develop::session::grain_region_from_base(&cal, &b, &s, region, 1).ok()) {
                        Some(img) => img.to_rgb8(),
                        None => sess.lock().unwrap().render_grain_region(&s, region, 1).unwrap().to_rgb8(),
                    }
                }
                _ => unreachable!(),
            };
            let got = std::sync::Mutex::new(None);
            run(Job::RenderRegion { index: 0, id: l.doc(), settings: s.clone(), region, factor: 1, generation: gen(), edit: EditStamp::none(), part: None }, &|r| {
                if let JobResult::RegionRendered { rgb, .. } = r {
                    *got.lock().unwrap() = Some(rgb);
                }
            });
            assert!(got.into_inner().unwrap().expect("crop") == want_region, "{name}: crop");
            let got = std::sync::Mutex::new(false);
            run(Job::RenderFull { index: 0, id: l.doc(), settings: s.clone(), generation: gen(), edit: EditStamp::none() }, &|r| {
                if let JobResult::FullRendered { width, height, .. } = r {
                    *got.lock().unwrap() = width > 0 && height > 0;
                }
            });
            assert!(got.into_inner().unwrap(), "{name}: whole image by id");
            eprintln!("{name}: crop and whole image by id: same");
        }
    }

    /// A crop after the base was given back to save memory shows the same picture as before (highlights rebuilt), not
    /// the quick own pipeline (comparison at 49 %, 28.12.2026). `GRAINEO_TEST_CLIPPED_X3F`: a Merrill photo with
    /// clipped highlights.
    #[test]
    fn a_crop_without_its_base_makes_it_again() {
        let Some(path) = crate::env::var_os("GRAINEO_TEST_CLIPPED_X3F").map(PathBuf::from) else { return };
        let s = Settings { exposure: -2.2, fill_light: 0.4, ..Settings::default() };
        let l = load(&path, &s, || true).expect("load").expect("loaded");
        let sess = l.session.clone().expect("Sigma");
        let region = [1200, 900, 1600, 1400];
        let crop = |wide: bool| {
            let generation = crate::live::Generation::at(0, crate::live::Counter::new(0));
            let (index, id, settings, edit) = (0, l.doc(), s.clone(), EditStamp::none());
            let job = match wide {
                true => Job::RenderDetailWide { index, id, settings, region: Some(region), generation, edit, part: None },
                false => Job::RenderRegion { index, id, settings, region, factor: 1, generation, edit, part: None },
            };
            let got = std::sync::Mutex::new(None);
            run(job, &|r| match r {
                JobResult::RegionRendered { rgb, .. } => *got.lock().unwrap() = Some(rgb),
                JobResult::RegionFailed { .. } => panic!("no crop"),
                _ => {}
            });
            got.into_inner().unwrap()
        };
        sess.lock().unwrap().ensure_spp(&s).unwrap();
        let want = crop(false).expect("crop");
        let quick = {
            let mut g = sess.lock().unwrap();
            g.release_heavy();
            assert!(g.render_region(&s, region).is_err(), "a crop without its base");
            develop::local::crop(&g.render_full_own(&s), region).to_rgb8()
        };
        let far = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 20).count() * 100 / a.len();
        assert!(far(&want, &quick) >= 2, "the photo shows no difference between the two ways ({} %)", far(&want, &quick));
        eprintln!("quick development differs in {} % of the values", far(&want, &quick));
        sess.lock().unwrap().release_heavy();
        assert!(crop(false).expect("crop") == want, "crop without its base");
        sess.lock().unwrap().release_heavy();
        crop(true);
        assert!(sess.lock().unwrap().spp_ready_for(&s, region), "wide crop without its base");
    }

    #[test]
    fn auto_job_equals_direct_calls() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        for name in ["DP1MhSLI0100.X3F", "DP3M0454.X3F", "DSCF7106.RAF"] {
            let path = dir.join(name);
            let s = Settings::default();
            let l = load(&path, &s, || true).expect("load").expect("loaded");
            let hist = l.histograms.clone();
            for a in [Auto::WhiteBalance, Auto::Tone, Auto::Curve, Auto::Perspective] {
                let want = direct(a, &l, &hist, &s);
                let job = Job::Auto { index: 0, id: l.doc(), task: crate::auto::AutoTask::Row(a), full_size: l.full_size, out_hist: Some(hist.clone()), settings: s.clone() };
                let got = std::sync::Mutex::new(None);
                run(job, &|r| {
                    if let JobResult::Auto { outcome, before, .. } = r {
                        assert_eq!(before, s);
                        *got.lock().unwrap() = Some(outcome);
                    }
                });
                let got = got.into_inner().unwrap().expect("answer");
                match got {
                    Ok(o) => {
                        assert_eq!(o.settings, want, "{name} {a:?}");
                        eprintln!("{name} {a:?}: {:?}", o.acted);
                    }
                    // only white balance can refuse here (a camera without "Auto"): the direct path left it unchanged
                    Err(e) => {
                        assert_eq!(a, Auto::WhiteBalance, "{name} {a:?}: {}", e.untranslated());
                        assert_eq!(want, s);
                    }
                }
                eprintln!("{name} {a:?}: same");
            }
        }
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    fn job_name(j: &Job) -> &'static str {
        match j {
            Job::ExportLut { .. } => "ExportLut",
            Job::ExportLookLut { .. } => "ExportLookLut",
            Job::HdrPreview { .. } => "HdrPreview",
            Job::MergePixels { .. } => "MergePixels",
            Job::MergePeek { .. } => "MergePeek",
            Job::StackFrame { .. } => "StackFrame",
            Job::StackBuild { .. } => "StackBuild",
            Job::MergePeekDetail { .. } => "MergePeekDetail",
            Job::AiDenoise { .. } => "AiDenoise",
            Job::MergeFrames { .. } => "MergeFrames",
            Job::MergeOrigin { .. } => "MergeOrigin",
            Job::StackDepth { .. } => "StackDepth",
            Job::MergeStatus { .. } => "MergeStatus",
            Job::MergeAutoTone { .. } => "MergeAutoTone",
            Job::ScanBounds { .. } => "ScanBounds",
            Job::ToneCurve { .. } => "ToneCurve",
            Job::FilmProbe { .. } => "FilmProbe",
            Job::Open { .. } => "Open",
            Job::RenderHalf { .. } => "RenderHalf",
            Job::Prefetch { .. } => "Prefetch",
            Job::Prepare { .. } => "Prepare",
            Job::Render { .. } => "Render",
            Job::RenderWide { .. } => "RenderWide",
            Job::RenderWideSigma { .. } => "RenderWideSigma",
            Job::CameraJpeg { .. } => "CameraJpeg",
            Job::Spp { .. } => "Spp",
            Job::SppInstall { .. } => "SppInstall",
            Job::RenderRegion { .. } => "RenderRegion",
            Job::RenderFull { .. } => "RenderFull",
            Job::RenderDetailWide { .. } => "RenderDetailWide",
            Job::PrepareFull { .. } => "PrepareFull",
            Job::Export { .. } => "Export",
            Job::ExportOriginal { .. } => "ExportOriginal",
            Job::Stats { .. } => "Stats",
            Job::ChartScene { .. } => "ChartScene",
            Job::Auto { .. } => "Auto",
            Job::Release { .. } => "Release",
            Job::ExportLayers { .. } => "ExportLayers",
            Job::HoverRender { .. } => "HoverRender",
            Job::Camf { .. } => "Camf",
            Job::FilmThumbs { .. } => "FilmThumbs",
            Job::Variants { .. } => "Variants",
            Job::Contact { .. } => "Contact",
            Job::SceneDistribution { .. } => "SceneDistribution",
            Job::Thumbnails { .. } => "Thumbnails",
            Job::PreviewLoad { .. } => "PreviewLoad",
            Job::ReadHeaders { .. } => "ReadHeaders",
            Job::WbProbe { .. } => "WbProbe",
            Job::Edges { .. } => "Edges",
            Job::FillAhead { .. } => "FillAhead",
            Job::RawClip { .. } => "RawClip",
            Job::FilmCatalog => "FilmCatalog",
            Job::OpenAlt { .. } => "OpenAlt",
            Job::AutoFiles { .. } => "AutoFiles",
        }
    }

    fn result_name(r: &JobResult) -> &'static str {
        match r {
            JobResult::LutExported { .. } => "LutExported",
            JobResult::ScanBounds { .. } => "ScanBounds",
            JobResult::ToneCurve { .. } => "ToneCurve",
            JobResult::FilmProbe { .. } => "FilmProbe",
            JobResult::Opened { .. } => "Opened",
            JobResult::HalfRendered { .. } => "HalfRendered",
            JobResult::SppWindow { .. } => "SppWindow",
            JobResult::ExportTiming { .. } => "ExportTiming",
            JobResult::RegionRendered { .. } => "RegionRendered",
            JobResult::FullRendered { .. } => "FullRendered",
            JobResult::FullFailed { .. } => "FullFailed",
            JobResult::RenderFailed { .. } => "RenderFailed",
            JobResult::PrepareFailed { .. } => "PrepareFailed",
            JobResult::OpenFailed { .. } => "OpenFailed",
            JobResult::PrefetchFailed { .. } => "PrefetchFailed",
            JobResult::Prepared { .. } => "Prepared",
            JobResult::Rendered { .. } => "Rendered",
            JobResult::ZoneHistogram { .. } => "ZoneHistogram",
            JobResult::HueHistogram { .. } => "HueHistogram",
            JobResult::MatchedLook { .. } => "MatchedLook",
            JobResult::LensReport { .. } => "LensReport",
            JobResult::AppleTimes { .. } => "AppleTimes",
            JobResult::HdrPreview { .. } => "HdrPreview",
            JobResult::MergeBuilt { .. } => "MergeBuilt",
            JobResult::MergePeek { .. } => "MergePeek",
            JobResult::MergeFrames { .. } => "MergeFrames",
            JobResult::MergeOrigin { .. } => "MergeOrigin",
            JobResult::StackDepth { .. } => "StackDepth",
            JobResult::MergeStatus(_) => "MergeStatus",
            JobResult::MergeAutoTone { .. } => "MergeAutoTone",
            JobResult::StackFrame { .. } => "StackFrame",
            JobResult::StackBuild { .. } => "StackBuild",
            JobResult::MergePeekDetail { .. } => "MergePeekDetail",
            JobResult::Wide { .. } => "Wide",
            JobResult::DetailWide { .. } => "DetailWide",
            JobResult::CameraJpeg { .. } => "CameraJpeg",
            JobResult::PreviewLoaded { .. } => "PreviewLoaded",
            JobResult::Headers { .. } => "Headers",
            JobResult::SppReady { .. } => "SppReady",
            JobResult::SppCounts { .. } => "SppCounts",
            JobResult::SppFailed { .. } => "SppFailed",
            JobResult::ExportProgress { .. } => "ExportProgress",
            JobResult::Stats { .. } => "Stats",
            JobResult::LayersExported { .. } => "LayersExported",
            JobResult::LargePreview { .. } => "LargePreview",
            JobResult::Measured(_) => "Measured",
            JobResult::ChartScene { .. } => "ChartScene",
            JobResult::Auto { .. } => "Auto",
            JobResult::Camf { .. } => "Camf",
            JobResult::HoverRendered { .. } => "HoverRendered",
            JobResult::HoverSuperseded { .. } => "HoverSuperseded",
            JobResult::FilmThumbs { .. } => "FilmThumbs",
            JobResult::Variants { .. } => "Variants",
            JobResult::Contact { .. } => "Contact",
            JobResult::SceneDistribution { .. } => "SceneDistribution",
            JobResult::RegionFailed { .. } => "RegionFailed",
            JobResult::Thumbnail { .. } => "Thumbnail",
            JobResult::WbProbe { .. } => "WbProbe",
            JobResult::Edges { .. } => "Edges",
            JobResult::RawClip { .. } => "RawClip",
            JobResult::FilmCatalog { .. } => "FilmCatalog",
            JobResult::AltOpened { .. } => "AltOpened",
            JobResult::AutoFile { .. } => "AutoFile",
            JobResult::AutoFilesEnd => "AutoFilesEnd",
        }
    }

    /// Every job and every result is plain data: each variant (one sample each, the exhaustive name matches above
    /// keep the list complete) survives a serde round trip unchanged (compared as its JSON). Heavy parts come from a
    /// real photo (`GRAINEO_TEST_AUTO_DIR`, DP3M0454; skipped without it).
    #[test]
    fn jobs_and_results_round_trip() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(PathBuf::from) else { return };
        let s = Settings::default();
        let l = load(&dir.join("DP3M0454.X3F"), &s, || true).expect("load").expect("loaded");
        let id = l.doc();
        let opened = || OpenedDoc {
            handle: crate::docs::add(crate::DocId::new(), Default::default()),
            previews: l.previews.facts(true),
            cal: Arc::new(l.cal.facts()),
            facts: l.facts.clone(),
            histograms: l.histograms.clone(),
            info: l.info.clone(),
            full_size: l.full_size,
            camera_mode: l.camera_mode.clone(),
            saturation: l.saturation,
            summary: l.summary.clone(),
            start_values_from_spp: l.start_values_from_spp,
            lr_start: Some(s.clone()),
            lens_report: None,
            apple_times: None,
            prerendered: Some((s.clone(), Box::new(shown()))),
            path: l.path.clone(),
            kind: l.kind,
            damage: l.damage.clone(),
            focal35: l.focal35,
        };
        fn probe_request() -> crate::wb_probe::Request {
            crate::wb_probe::Request { at: [3, 4], side: 9, levels: crate::wb_probe::Levels { white: [1.0, 0.5, 1.0] }, taken: vec![[0.5, 0.25, 0.125]], shift: true, white_balance: Some("Auto".into()), color_mode: None }
        }
        fn shown() -> crate::display_render::DisplayRender {
            let frame = develop::geometry::Frame::from_settings(&Settings::default(), 4, 3, 0);
            crate::display_render::DisplayRender::build((0..36).map(|v| v as u8 * 7).collect(), 4, 3, &frame, true, develop::reveal::Reveal::Off)
        }
        fn wide() -> crate::wide::WidePixels {
            crate::wide::WidePixels { width: 1, height: 1, rgba: vec![half::f16::from_f32(0.25); 4], nearest: true, whole: false }
        }
        let jobs: Vec<Job> = vec![
            Job::ExportLut { settings: Default::default(), name: "k".into(), path: PathBuf::from("/x/a.X3F") },
            Job::ExportLookLut { id: id, settings: s.clone(), name: "k".into(), path: PathBuf::from("/x/a.X3F") },
            Job::HdrPreview { index: 3, id: id, settings: s.clone(), w: 3, h: 3, rgb: Default::default(), glow: Default::default() },
            Job::MergePixels { id: id, source: rawdev::merged::MergedSource::new(3, vec![PathBuf::from("/x/a.dng")], hdr::Settings::default(), "k".into(), "b".into()), preview: true, full: true, meta: rawdev::merged::Meta { summary: hdr::Summary { reference: 1, ev: vec![-1.0, 0.0], shift: vec![0.0, 0.5], warnings: Vec::new() }, headroom: 4.0, algo: 1, pattern: [[0; 6]; 6], base: Some("b".into()), focus: None }, path: PathBuf::from("/x/a.X3F"), settings: s.clone() },
            Job::MergePeek { id: id, base_key: "k".into(), n: 3, i: 3, settings: s.clone(), settings_hash: 7 },
            Job::StackFrame { id: id, key: "k".into(), i: 3, edge: 320, settings: s.clone(), settings_hash: 7, ahead: true },
            Job::StackBuild { id: id, after: Some((2, 5)), settings: s.clone(), settings_hash: 7 },
            Job::MergePeekDetail { id: id, base_key: "k".into(), n: 3, region: [1, 2, 3, 4], settings: s.clone(), ticket: crate::live::Latest::new(4, crate::live::Counter::new(4)), held: crate::live::Choice::default() },
            Job::AiDenoise { id: id, settings: s.clone() },
            Job::MergeFrames { id: id, base_key: "k".into(), n: 3, crop: Some([1, 2, 3, 4]) },
            Job::MergeOrigin { id: id, base_key: "k".into() },
            Job::StackDepth { key: "k".into() },
            Job::MergeStatus { file: 7, key: "k".into(), base_key: "b".into(), motion: true, depth: true, revision: 2 },
            Job::MergeAutoTone { id: id, file: 9, key: "k".into(), settings: s.clone(), strength: 0.5 },
            Job::ScanBounds { key: 7, image: 9, path: PathBuf::from("/x/a.X3F"), id: id, settings: s.clone() },
            Job::ToneCurve { settings: Default::default(), key: "k".into() },
            Job::FilmProbe { settings: Default::default(), key: 7 },
            Job::Open { index: 3, path: PathBuf::from("/x/a.X3F"), settings: s.clone(), copy: Some("c".into()), generation: crate::live::Generation::at(2, crate::live::Counter::new(2)) },
            Job::Prefetch { index: 3, path: PathBuf::from("/x/a.X3F"), settings: s.clone(), copy: Some("c".into()), cancel: crate::live::Cancel::new() },
            Job::Prepare { index: 3, id: id, settings: s.clone(), own_key: Default::default() },
            Job::Render { index: 3, id: id, stand: 7, settings: s.clone(), before: true, full_size: [5, 6], zones: true, hues: crate::hue_hist::Want::BeforeMixer, live_thumb: false },
            Job::RenderWide { index: 3, id: id, settings: s.clone(), region: Some([1, 2, 3, 4]) },
            Job::RenderWideSigma { index: 3, id: id, settings: s.clone() },
            Job::CameraJpeg { index: 3, path: PathBuf::from("/x/a.X3F"), pair_raw: Default::default() },
            Job::Spp { index: 3, path: PathBuf::from("/x/a.X3F"), id: Some(id), mode: s.spp_key_class(false), cancel: crate::live::Cancel::new(), prefetch: true, only: None },
            Job::SppInstall { index: 3, id: id, mode: s.spp_key_class(false), counts: l.previews.developed.lin.clone(), seconds: 0.5 },
            Job::RenderRegion { index: 3, id: id, settings: s.clone(), region: [1, 2, 3, 4], factor: 3, generation: crate::live::Generation::at(2, crate::live::Counter::new(2)), edit: EditStamp::current(&crate::live::Counter::new(5)), part: None },
            Job::RenderFull { index: 3, id: id, settings: s.clone(), generation: crate::live::Generation::at(2, crate::live::Counter::new(2)), edit: EditStamp::current(&crate::live::Counter::new(5)) },
            Job::RenderDetailWide { index: 3, id: id, settings: s.clone(), region: Some([1, 2, 3, 4]), generation: crate::live::Generation::at(2, crate::live::Counter::new(2)), edit: EditStamp::current(&crate::live::Counter::new(5)), part: None },
            Job::PrepareFull { index: 3, id: id, settings: s.clone(), generation: crate::live::Generation::at(2, crate::live::Counter::new(2)) },
            Job::RenderHalf { index: 3, id: id, settings: s.clone(), generation: crate::live::Generation::at(2, crate::live::Counter::new(2)), edit: EditStamp::current(&crate::live::Counter::new(5)) },
            Job::Export { items: Default::default(), format: Format::Jpeg { quality: 90 }, engine: Engine::Own, dir: PathBuf::from("/x/a.X3F"), gain_map: true, allow_missing_profiles: true, as_print: true, color_space: Default::default(), options: Default::default(), names: Default::default() },
            Job::ExportOriginal { items: Default::default(), dir: PathBuf::from("/x/a.X3F"), sidecars: true, names: Default::default() },
            Job::Stats { index: 3, id: id, rect: [1, 2, 3, 4] },
            Job::ChartScene { index: 3, image: 9, id: id, settings: s.clone() },
            Job::Auto { index: 3, id: id, task: crate::auto::AutoTask::Row(crate::auto::Auto::Curve), full_size: [5, 6], out_hist: Default::default(), settings: s.clone() },
            Job::Release { id: id, shown: crate::live::Shown::default(), forget: true },
            Job::ExportLayers { id: id, dir: PathBuf::from("/x/a.X3F"), flat_field: true },
            Job::HoverRender { index: 3, id: id, stand: 7, settings: s.clone(), supersede: true },
            Job::Camf { index: 3, path: PathBuf::from("/x/a.X3F") },
            Job::FilmThumbs { index: 3, id: id, settings: s.clone(), modes: Default::default(), latest: crate::live::Latest::new(4, crate::live::Counter::new(4)), background: true },
            Job::Variants { index: 3, id: id, list: Default::default(), key: 7 },
            Job::Contact { index: 3, id: id, rows: Default::default(), key: 7, target: ContactTarget::Recipes },
            Job::SceneDistribution { index: 3, id: id, settings: s.clone(), key: 7 },
            Job::Thumbnails { images: Default::default(), latest: crate::live::Latest::new(4, crate::live::Counter::new(4)), large: true, visible: true },
            Job::PreviewLoad { job: crate::preview_maker::Request { path: PathBuf::from("/x/a.JPG"), format: "JPG".into(), key: 7, level: 512, orientation: Some(6) } },
            Job::ReadHeaders { files: vec![(PathBuf::from("/x/a.CR2"), "CR2".into())] },
            Job::WbProbe { index: 3, id: id, stand: 7, request: probe_request() },
            Job::Edges { index: 3, id: id, base: develop::geometry::Frame::full(30, 20, 1) },
            Job::FillAhead { id: id, settings: s.clone() },
            Job::RawClip { path: PathBuf::from("/x/a.X3F"), source: crate::raw_clip::Source::Sigma(id), cancel: crate::live::Cancel::new() },
            Job::FilmCatalog,
            Job::OpenAlt { ticket: 7, path: PathBuf::from("/x/a.X3F"), settings: s.clone() },
            Job::AutoFiles { autos: vec![crate::auto::Auto::Tone], items: vec![(PathBuf::from("/x/a.X3F"), s.clone())], cancel: crate::live::Cancel::new() },
        ];
        let results: Vec<JobResult> = vec![
            JobResult::LutExported { result: Err("e".into()) },
            JobResult::ScanBounds { key: 7, image: 9, path: PathBuf::from("/x/a.X3F"), bounds: Default::default() },
            JobResult::ToneCurve { key: "k".into(), data: Ok(Vec::new()) },
            JobResult::FilmProbe { key: 7, image: Ok(develop::Rgb16 { width: 1, height: 1, data: vec![1, 2, 3] }), seconds: 0.5 },
            JobResult::Opened { index: 3, loaded: opened(), prefetch: true },
            JobResult::HalfRendered { index: 3, settings: s.clone(), width: 2, height: 1, rgb: vec![1, 2, 3, 4, 5, 6] },
            JobResult::SppWindow { index: 3, mode: s.spp_key_class(false), rect: Some([1, 2, 3, 4]), seconds: 0.5 },
            JobResult::ExportTiming { line: "export photo=1/1".into() },
            JobResult::RegionRendered { index: 3, settings: s.clone(), region: [1, 2, 3, 4], factor: 3, width: 3, height: 3, rgb: Default::default() },
            JobResult::FullRendered { index: 3, settings: s.clone(), width: 3, height: 3, rgb: Default::default(), half: Default::default(), seconds: 0.5 },
            JobResult::FullFailed { index: 3, settings: s.clone(), outdated: true, sent: Default::default() },
            JobResult::RenderFailed { index: 3, settings: s.clone(), before: true, outdated: true },
            JobResult::PrepareFailed { index: 3, own_key: Default::default() },
            JobResult::OpenFailed { index: 3, error: "k".into() },
            JobResult::PrefetchFailed { index: 3 },
            JobResult::Prepared { index: 3, developed: crate::docs::park(id, l.previews.developed.clone()), sensor: crate::docs::park(id, l.previews.sensor.clone()), own_key: Default::default() },
            JobResult::Rendered { index: 3, settings: s.clone(), before: true, shown: Box::new(shown()) },
            JobResult::ZoneHistogram { index: 3, hist: Some(vec![1, 2]), map: None },
            JobResult::HueHistogram { index: 3, key: Box::new(s.clone()), hist: vec![0.5; 72] },
            JobResult::MatchedLook { path: PathBuf::from("/x/a.X3F"), error: Some("c".into()) },
            JobResult::LensReport { path: PathBuf::from("/x/a.X3F"), report: rawdev::LensReport { source: Some("lensfun".into()), parts: (None, Some("x".into())) } },
            JobResult::AppleTimes { path: PathBuf::from("/x/a.X3F"), times: Default::default() },
            JobResult::HdrPreview { done: Default::default() },
            JobResult::MergeBuilt { file: 9, key: "k".into(), loaded: Some(Box::new(opened())), with_full: true },
            JobResult::MergePeek { base_key: "k".into(), i: 3, settings_hash: 7, image: Default::default() },
            JobResult::MergeFrames { base_key: "k".into(), n: 3, crop: Some([1, 2, 3, 4]), pics: Default::default() },
            JobResult::MergeOrigin { base_key: "k".into(), map: Some(Box::new(hdr::origin::Origin { w: 1, h: 1, frame: vec![2], state: vec![1] })) },
            JobResult::StackDepth { key: "k".into(), map: Some((vec![[0.5, 1.0, 0.0]], 1, 1)) },
            JobResult::MergeStatus(Box::new(crate::merge_status::MergeStatus { file: 7, job: Some((rawdev::merged::Phase::Full, 0.5, 0.9)), motion: Some(Some((vec![0.5], 1, 1))), ..Default::default() })),
            JobResult::MergeAutoTone { file: 9, key: "k".into(), values: Default::default() },
            JobResult::StackFrame { key: "k".into(), i: 3, edge: 320, settings_hash: 7, image: Default::default() },
            JobResult::StackBuild { id: id, settings_hash: 7, stand: Some(rawdev::focus_build::Stand { build: 2, done: vec![1, 0], share: vec![0.25, 0.75] }), image: Default::default() },
            JobResult::MergePeekDetail { ticket: 7, frame: Default::default() },
            JobResult::Wide { index: 3, settings: s.clone(), region: Some([1, 2, 3, 4]), image: wide() },
            JobResult::DetailWide { index: 3, settings: s.clone(), region: [1, 2, 3, 4], full: true, size: [5, 6], image: wide(), half: Some((1, 1, wide())), seconds: 0.5, sent: Default::default() },
            JobResult::CameraJpeg { index: 3, width: 3, height: 3, rgb: Default::default() },
            JobResult::PreviewLoaded { key: 7, level: 512, result: Ok(crate::preview_maker::Loaded { width: 1, height: 1, rgb: vec![1, 2, 3], photo_width: Some(4), photo_height: None, capture: None, camera: Some("c".into()) }) },
            JobResult::Headers { items: vec![(PathBuf::from("/x/a.CR2"), Some(raw::header::Capture { camera: Some("c".into()), iso: Some(100), ..Default::default() })), (PathBuf::from("/x/b.CR2"), None)] },
            JobResult::SppReady { index: 3, mode: s.spp_key_class(false), preview: crate::docs::park(id, l.previews.developed.clone()), seconds: 0.5, prefetch: true },
            JobResult::SppCounts { index: 3, mode: s.spp_key_class(false), counts: l.previews.developed.lin.clone(), seconds: 0.5 },
            JobResult::SppFailed { index: 3, error: "k".into(), prefetch: true },
            JobResult::ExportProgress { done: 3, total: 3, message: "k".into(), failed: Default::default(), written: None },
            JobResult::Stats { index: 3, rect: [1, 2, 3, 4], stats: Default::default() },
            JobResult::LayersExported { result: Ok(PathBuf::from("/x")) },
            JobResult::LargePreview { file: 4, path: PathBuf::from("/x.raf"), settings: s.clone() },
            JobResult::Measured(crate::perf_probe::Measured { work: crate::perf_probe::Work::RawFull { xtrans: true }, megapixels: 24.0, seconds: 1.5, gpu: true, skip: Some("cache hit".into()), foreign_load: None }),
            JobResult::ChartScene { index: 3, image: 9, result: Ok(crate::chart_scene::SceneImage { width: 1, height: 1, data: vec![0.1, 0.2, 0.3] }) },
            JobResult::Auto { index: 3, task: crate::auto::AutoTask::Row(crate::auto::Auto::Curve), before: s.clone(), outcome: Ok(crate::auto::AutoOutcome { settings: s.clone(), note: Some(("n".into(), true)), acted: true }) },
            JobResult::Camf { index: 3, camf: Ok(Arc::new(x3f::Camf::default())) },
            JobResult::HoverRendered { index: 3, settings: s.clone(), width: 3, height: 3, rgb: Default::default() },
            JobResult::HoverSuperseded { index: 3, settings: s.clone() },
            JobResult::FilmThumbs { index: 3, key: 7, thumbs: Default::default(), end: true, background: true },
            JobResult::Variants { index: 3, key: 7, images: Default::default() },
            JobResult::Contact { index: 3, key: 7, row: 3, fields: Default::default(), end: true, target: ContactTarget::Recipes },
            JobResult::SceneDistribution { index: 3, key: 7, bins: Default::default() },
            JobResult::RegionFailed { index: 3, superseded: true },
            JobResult::Thumbnail { image: 9, file: 9, rgb: Default::default(), lacks_ai: true },
            JobResult::WbProbe { index: 3, doc: id, stand: 7, request: probe_request(), answer: Some(crate::wb_probe::Answer { sample: crate::wb_probe::Sample { mean: [0.5, 0.25, 0.125], kept: 9, total: 9, verdict: crate::wb_probe::Verdict::Good }, mean: [0.5, 0.25, 0.125], samples: 1, gains: Some([1.5, 1.0, 0.5]) }) },
            JobResult::Edges { index: 3, segments: vec![develop::upright::Segment { p0: [1.0, 2.0], p1: [3.0, 4.0], len: 2.5 }] },
            JobResult::RawClip { path: PathBuf::from("/x/a.X3F"), map: Some(crate::raw_clip::ClipMap::build(4, 3, |x, _| x as u8 & 7)) },
            JobResult::FilmCatalog { films: develop::film::read_catalog().0.into_iter().take(2).collect(), papers: Vec::new() },
            JobResult::AltOpened { ticket: 7, result: Err("e".into()) },
            JobResult::AutoFile { n: 3, result: Ok(s.clone()) },
            JobResult::AutoFilesEnd,
        ];
        let mut names = std::collections::BTreeSet::new();
        for j in &jobs {
            assert!(names.insert(job_name(j)), "{} twice", job_name(j));
            let a = serde_json::to_string(j).unwrap_or_else(|e| panic!("{}: {e}", job_name(j)));
            let back: Job = serde_json::from_str(&a).unwrap_or_else(|e| panic!("{}: {e}", job_name(j)));
            assert_eq!(job_name(&back), job_name(j));
            assert_eq!(serde_json::to_string(&back).unwrap(), a, "{}", job_name(j));
        }
        assert_eq!(names.len(), 47, "a sample for every job");
        let mut names = std::collections::BTreeSet::new();
        for r in &results {
            assert!(names.insert(result_name(r)), "{} twice", result_name(r));
            let a = serde_json::to_string(r).unwrap_or_else(|e| panic!("{}: {e}", result_name(r)));
            let back: JobResult = serde_json::from_str(&a).unwrap_or_else(|e| panic!("{}: {e}", result_name(r)));
            assert_eq!(result_name(&back), result_name(r));
            assert_eq!(serde_json::to_string(&back).unwrap(), a, "{}", result_name(r));
        }
        assert_eq!(names.len(), 55, "a sample for every result");
        eprintln!("round trip: {} jobs, {} results", jobs.len(), results.len());
    }

    /// Pixels travel as buffers of the frame, not as numbers in its text: the text stays small, the pixels come back.
    #[test]
    fn pixels_travel_as_buffers() {
        let px = |n: usize| (0..n).map(|i| (i % 251) as u8).collect::<Vec<u8>>();
        let results = vec![
            JobResult::FullRendered { index: 1, settings: Settings::default(), width: 40, height: 30, rgb: px(3600), half: (20, 15, px(900)), seconds: 0.5 },
            JobResult::HalfRendered { index: 1, settings: Settings::default(), width: 40, height: 30, rgb: px(3600) },
            JobResult::FilmThumbs { index: 2, key: 3, thumbs: vec![("a".into(), Some((10, 10, px(300)))), ("b".into(), None)], end: true, background: false },
            JobResult::Variants { index: 2, key: 3, images: vec![("x".into(), 10, 10, px(300))] },
            JobResult::Contact { index: 2, key: 3, row: 1, fields: vec![(0, 10, 10, px(300))], end: false, target: ContactTarget::Paper },
            JobResult::Thumbnail { image: 7, file: 8, rgb: (10, 10, px(300)), lacks_ai: false },
            JobResult::CameraJpeg { index: 1, width: 40, height: 30, rgb: px(3600) },
        ];
        // the pixel bytes of each sample, all of which must travel as buffers
        let bytes = [4500, 3600, 300, 300, 300, 300, 3600];
        for (r, want) in results.iter().zip(bytes) {
            let frame = crate::frame::encode(r).unwrap();
            assert_eq!(frame.buffers.iter().map(Vec::len).sum::<usize>(), want, "{}", wire_tests_name(r));
            // the text: the settings and a few numbers, never the pixels (3600 bytes as numbers ≈ 13 KB)
            assert!(frame.head.len() < 3000, "{}: {} bytes of text", wire_tests_name(r), frame.head.len());
            let back: JobResult = crate::frame::decode(frame, None).unwrap();
            // the same value as the plain text form (which carries the bytes inline)
            assert_eq!(serde_json::to_string(&back).unwrap(), serde_json::to_string(r).unwrap(), "{}", wire_tests_name(r));
        }
        // the shown pixels with their mask
        // a fine angle with the whole frame: corners outside the image, so the mask goes along
        let frame = develop::geometry::Frame { angle: 30.0, ..develop::geometry::Frame::full(4, 4, 0) };
        let shown = crate::shown_pixels::ShownPixels::of(std::sync::Arc::new(px(48)), 4, 4, &frame);
        let f = crate::frame::encode(&shown).unwrap();
        assert!(f.buffers.len() == 2 && f.head.len() < 600, "{}", f.head);
        assert!(!serde_json::to_string(&shown).unwrap().contains("\"inside\":null"), "the mask is part of the sample");
        let back: crate::shown_pixels::ShownPixels = crate::frame::decode(f, None).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), serde_json::to_string(&shown).unwrap());
    }

    fn wire_tests_name(r: &JobResult) -> String {
        serde_json::to_value(r).ok().and_then(|v| v.as_object().and_then(|o| o.keys().next().cloned())).unwrap_or_default()
    }
}

#[cfg(test)]
mod preview_hold_tests {
    use crate::preview_hold::*;

    /// The rule from the plain [`Facts`] equals the former rule on the previews: without a base, with a base that
    /// stands in for any settings, and over settings that do and do not want the base (DP3M0454).
    #[test]
    fn facts_give_the_former_state() {
        let Some(dir) = crate::env::var_os("GRAINEO_TEST_AUTO_DIR").map(std::path::PathBuf::from) else { return };
        let l = crate::jobs::test_load(&dir.join("DP3M0454.X3F"), &develop::Settings::default()).expect("loaded");
        let former = |previews: &crate::docs::Previews, cal: &develop::Calibration, s: &develop::Settings| State {
            model: cal.model,
            iso: capture_iso(cal),
            wants_base: s.view == develop::View::Developed && develop::Session::uses_spp(s),
            has_base: previews.spp.as_ref().is_some_and(|p| p.spp.as_ref().is_none_or(|(k, _)| crate::spp_accept::stands_in(k, &s.spp_key_at(&previews.path, k.prepared)))),
            gave_up: false,
        };
        let mut with_base = l.previews.clone();
        with_base.spp = Some(l.previews.developed.clone());
        let settings = [develop::Settings::default(), develop::Settings { monochrome: true, ..Default::default() }, develop::Settings { denoise: false, ..Default::default() }, develop::Settings { view: develop::View::RawComposite, ..Default::default() }];
        for p in [&l.previews, &with_base] {
            for s in &settings {
                assert_eq!(Facts::of(p, &l.cal).state(s, false), former(p, &l.cal, s));
            }
        }
    }

    /// `Job::ReadHeaders` reads the header of each file (the browser's engine does it for the interface's viewed
    /// folders): the pixel size of a JPEG, nothing for a file that is not there; one answer for the whole job.
    #[test]
    fn read_headers_answers_per_file() {
        let dir = std::env::temp_dir().join(format!("graineo-read-headers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let jpeg = dir.join("a.jpg");
        image::RgbImage::from_pixel(8, 6, image::Rgb([9, 9, 9])).save(&jpeg).unwrap();
        let missing = dir.join("none.jpg");
        let got = std::sync::Mutex::new(Vec::new());
        crate::jobs::run(crate::jobs::Job::ReadHeaders { files: vec![(jpeg.clone(), "JPG".into()), (missing.clone(), "JPG".into())] }, &|r| got.lock().unwrap().push(r));
        let got = got.into_inner().unwrap();
        let [crate::jobs::JobResult::Headers { items }] = got.as_slice() else { panic!("one answer") };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].0, jpeg);
        let c = items[0].1.as_ref().expect("the header of the JPEG");
        assert_eq!((c.width, c.height), (Some(8), Some(6)));
        assert_eq!((items[1].0.clone(), items[1].1.is_none()), (missing, true));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
