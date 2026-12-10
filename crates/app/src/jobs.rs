//! Background work. Each task runs on a kept worker thread of its lane ([`crate::threads`]) and reports its
//! result back via a channel; the UI is repainted afterwards.
//!
//! Where jobs wait for each other: at the gates of `pools::gate` (visible before soon before idle; a newer waiter
//! with the same key supersedes an older one). Whether a job or its result still counts, four things decide:
//! - `generation`/`current` (`App::open_generation`): the image changed – the job is dropped;
//! - [`EditStamp`] (`App::edit_generation`): the settings of the shown photo changed – crop and whole image compute
//!   nothing more and are not shown;
//! - `cancel` (preloading, Sigma base): checked inside the computation itself, so it can stop half-way;
//! - `epoch` and [`Origin`]: the list was rebuilt – indices are mapped, results of another photo dropped.
//!
//! Every job the app waits for sends an end message when it is superseded, outdated or crashes
//! ([`terminal_result`]), so that no waiting state stays set.

use crate::menu::i18n::DeComma as _;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// "Abbrechen" next to the export progress: the export stops before the next photo (the one being written is finished).
pub static EXPORT_CANCEL: AtomicBool = AtomicBool::new(false);
/// Previews re-rendered after a multi-selection edit (measurements, load tests).
pub static THUMBS_RENDERED: AtomicU64 = AtomicU64::new(0);
use std::sync::{Arc, Mutex};

use develop::export::{Engine, Format};
use develop::session::Preview;
use develop::{Session, Settings, View};

/// Longest edge of the preview in pixels.
pub const PREVIEW_EDGE: usize = develop::detail_stats::MEASURE_EDGE;
const HISTOGRAM_BINS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactTarget { Paper, Recipes, Presets }

pub enum Job {
    ExportLut { settings:develop::film::FilmSettings,name:String,path:PathBuf },
    /// LUT of the look chosen for a RAW photo (33³, the table of the development)
    ExportLookLut { doc:Arc<rawdev::RawDoc>,settings:Settings,name:String,path:PathBuf },
    ScanBounds { key:u64, image:i64,path:PathBuf,previews:Previews,cal:Arc<develop::Calibration>,settings:Settings },
    ToneCurve { settings: develop::film::FilmSettings, key: String },
    FilmProbe { settings: develop::film::FilmSettings, key: u64 },
    /// `generation` is incremented on the next image change; outdated loads abort.
    Open { index: usize, path: PathBuf, settings: Settings, generation: usize, current: Arc<AtomicUsize> },
    /// Prepare the neighbouring image (aborted as soon as `cancel` is set)
    Prefetch { index: usize, path: PathBuf, settings: Settings, cancel: Arc<std::sync::atomic::AtomicBool> },
    /// `own_key`: [`Settings::own_key`] the previews are asked for (kept on failure, see `PrepareFailed`)
    Prepare { index: usize, session: Arc<Mutex<Session>>, settings: Settings, own_key: develop::OwnKey },
    /// `before`: before view (default settings) instead of the current development
    /// `full_size`: size of the whole photo (the frame the display takes the render through)
    /// `live_thumb`: a slider is being dragged, the result brings the live thumbnail along (`DisplayRender::thumb`)
    Render { index: usize, previews: Previews, cal: Arc<develop::Calibration>, settings: Settings, before: bool, full_size: [usize; 2], live_thumb: bool },
    /// Preview (`region: None`) or crop at full resolution with preserved gamut for display (photo texture, see
    /// `photo_display.rs`)
    RenderWide { index: usize, doc: Arc<rawdev::RawDoc>, settings: Settings, region: Option<[usize; 4]> },
    /// Sigma preview with preserved gamut for display (photo texture), from the same preview as [`Job::Render`]
    RenderWideSigma { index: usize, previews: Previews, cal: Arc<develop::Calibration>, settings: Settings },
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
    Spp { index: usize, path: PathBuf, session: Option<Arc<Mutex<Session>>>, mode: develop::SppKey, cancel: Arc<std::sync::atomic::AtomicBool>, prefetch: bool, only: Option<[usize; 4]> },
    SppInstall { index: usize, session: Arc<Mutex<Session>>, mode: develop::SppKey, counts: develop::Linear, seconds: f32 },
    /// Crop at full resolution: x, y, width, height in image pixels
    /// `generation`/`current` as with `Open`: after an image change the job is dropped; `edit`: after a settings change
    /// it computes nothing more (answer `RegionFailed { superseded: true }`)
    /// Non-Sigma RAW: `session = None`, computed from `foreign`
    /// `part`: only this part of the detail stage of another format (x, y, w, h; the view's planner on a weak computer,
    /// `rawdev::RawDoc::render_region_in`); `None`: the whole stage
    RenderRegion { index: usize, session: Option<Arc<Mutex<Session>>>, foreign: Option<Arc<rawdev::RawDoc>>, settings: Settings, region: [usize; 4], factor: usize, generation: usize, current: Arc<AtomicUsize>, edit: EditStamp, part: Option<[usize; 4]> },
    /// Whole image at full resolution for the zoomed view: rendered once per settings state, then the view draws
    /// every zoom and pan from it. Same path as the export (`render_full`). `edit`: the settings state it was sent
    /// for – once the settings changed it is dropped (`FullFailed { outdated: true }`), before or after computing;
    /// `generation`/`current` as with `RenderRegion`.
    RenderFull { index: usize, session: Option<Arc<Mutex<Session>>>, foreign: Option<Arc<rawdev::RawDoc>>, settings: Settings, generation: usize, current: Arc<AtomicUsize>, edit: EditStamp },
    /// Zoomed view with preserved gamut (see `photo_display.rs`): the whole image (`region: None`, like
    /// [`Job::RenderFull`]) or a crop (like [`Job::RenderRegion`] at 100 %), uploaded as photo textures. Where there
    /// is no wide output (film, monochrome, Classic, a crop with local adjustments) it runs as the plain job and
    /// answers like it. `edit`, `generation`/`current` as with the plain jobs (outdated: dropped before or after
    /// computing).
    RenderDetailWide { index: usize, session: Option<Arc<Mutex<Session>>>, foreign: Option<Arc<rawdev::RawDoc>>, settings: Settings, region: Option<[usize; 4]>, generation: usize, current: Arc<AtomicUsize>, edit: EditStamp, part: Option<[usize; 4]> },
    /// the zoomed view below 50 % on a weak computer: the large JPEG at half resolution (`detail_plan::Request::Half`,
    /// `rawdev::RawDoc::render_half`); answers like a crop (`HalfRendered`, else `RegionFailed`)
    RenderHalf { index: usize, foreign: Arc<rawdev::RawDoc>, settings: Settings, generation: usize, current: Arc<AtomicUsize>, edit: EditStamp },
    /// Prepare the full resolution of a non-Sigma RAW in the background (after a dwell, so that zooming is sharp at
    /// once); dropped when the image changes.
    PrepareFull { index: usize, doc: Arc<rawdev::RawDoc>, settings: Settings, generation: usize, current: Arc<AtomicUsize> },
    /// per image: file, settings, library image ID (keywords), rating
    /// `gain_map`: pass the HDR gain map of the originals (iPhone etc.) on to JPEGs where the geometry fits
    Export { items: Vec<(PathBuf, Settings, i64, crate::sidecar::Meta)>, format: Format, engine: Engine, dir: PathBuf, gain_map: bool, allow_missing_profiles: bool, as_print: bool, color_space: graineo_color::Space, options: develop::export::Options, names: crate::export_names::JobNames },
    /// Export "Original": the files unchanged, verified copies (path, image ID, image ID of the stacked camera JPEG
    /// to take along); `sidecars`: an XMP next to each copy
    ExportOriginal { items: Vec<(PathBuf, i64, Option<i64>)>, dir: PathBuf, sidecars: bool, names: crate::export_names::JobNames },
    /// Metering area statistics on the raw data (rectangle in the active image area)
    Stats { index: usize, session: Arc<Mutex<Session>>, rect: [usize; 4] },
    /// Write the three layers as linear 16-bit TIFFs
    ExportLayers { session: Arc<Mutex<Session>>, dir: PathBuf, flat_field: bool },
    /// Preview of a preset on hover (for the navigator, downscaled). `supersede`: a newer hover preview of the same
    /// photo replaces this one while it waits (pointer moving over the film list: only the newest is computed, the
    /// others answer [`JobResult::HoverSuperseded`]); `false` for previews every one of which is wanted (compare panes,
    /// left side of the darkroom comparison).
    HoverRender { index: usize, previews: Previews, cal: Arc<develop::Calibration>, settings: Settings, supersede: bool },
    /// Read the CAMF block for the inspector
    Camf { index: usize, path: PathBuf },
    /// Small whole-image previews of the photo per film, Sigma colour mode or camera look ("Film & Look" tiles and the
    /// darkroom's film shelf, see `film_previews.rs`): one tile after the other, each sent at once; stops once
    /// `valid` != `key`. `background`: the quiet fill of tiles not visible yet (lane "back").
    FilmThumbs { index: usize, previews: Previews, cal: Arc<develop::Calibration>, settings: Settings, key: u64, modes: Vec<String>, valid: Arc<AtomicU64>, background: bool },
    /// Darkroom test strip: the same photo with several settings, one small image each
    Variants { index: usize, previews: Previews, cal: Arc<develop::Calibration>, list: Vec<(String, Settings)>, key: u64 },
    /// Darkroom contact sheet: the same photo with the settings of several rows, one
    /// larger image per cell; finished rows come back individually (progress)
    Contact { index: usize, previews: Previews, cal: Arc<develop::Calibration>, rows: Vec<(usize, Vec<(usize, Settings)>)>, key: u64, target: ContactTarget },
    /// Darkroom live markers: distribution of scene brightness in stops relative to middle grey
    SceneDistribution { index: usize, previews: Previews, cal: Arc<develop::Calibration>, settings: Settings, key: u64 },
    /// New previews after a multi-edit: develop each photo (image ID, file ID, path, settings)
    /// with crop and rotation; a newer job (`valid` ≠ `key`) supersedes this one
    /// `large`: also renew the large preview of photos on other drives (a few edited photos; not for thousands)
    Thumbnails { images: Vec<(i64, i64, PathBuf, Settings)>, key: u64, valid: Arc<std::sync::atomic::AtomicU64>, large: bool },
}

/// Preview of the denoised image and of the unprocessed sensor image.
#[derive(Clone)]
pub struct Previews {
    pub developed: Arc<Preview>,
    pub sensor: Arc<Preview>,
    /// Noise reduction and lens profile correction `developed` was made with ([`Settings::own_key`])
    pub own_key: develop::OwnKey,
    /// The photo (Sigma: resolves default lens rules for [`Settings::spp_key_at`])
    pub path: PathBuf,
    /// Preview from Sigma's exact base, once computed
    pub spp: Option<Arc<Preview>>,
    /// Raw data (shared with the session) for the "Raw data" stage of the pipeline inspection
    pub raw: Arc<x3f::RawImage>,
    /// Non-Sigma RAW (CR2/CR3/RAF/DNG/ARW …): own chain (crates/rawdev); the fields above
    /// are then only placeholders (preview of the linear camera image for straightening/display)
    pub foreign: Option<Arc<rawdev::RawDoc>>,
}

/// A loaded image – for display or for caching.
pub struct Loaded {
    /// Sigma session; `None` for non-Sigma RAWs (see [`Previews::foreign`])
    pub session: Option<Arc<Mutex<Session>>>,
    pub cal: Arc<develop::Calibration>,
    pub previews: Previews,
    pub histograms: [Vec<u32>; 3],
    pub info: Vec<(String, String)>,
    pub full_size: [usize; 2],
    pub camera_mode: String,
    pub saturation: f32,
    /// Short info for the info line
    pub summary: String,
    /// Sigma file without own edit in graineo: starts with the settings SIGMA Photo Pro stored in the X3F
    pub start_values_from_spp: bool,
    /// Non-Sigma RAW: initial values from Lightroom (catalog or XMP), if present
    pub lr_start: Option<Settings>,
    /// Already developed while preloading: (settings, width, height, RGB) – then the image appears without delay when clicked
    pub prerendered: Option<(Settings, Box<crate::render_display::DisplayRender>)>,
    /// loaded file and chosen path (from [`crate::image_kind`]) – the app uses this to check that the
    /// result belongs to the image at this index
    pub path: PathBuf,
    pub kind: crate::image_kind::ImageKind,
    /// Damaged Sigma file, partly rescued: shares of the rescue (see [`crate::photo_state::damaged`])
    pub damage: Option<develop::damaged::Damage>,
    /// Field of view as a 35 mm equivalent focal length from the file (wide-angle correction), read while opening
    pub focal35: Option<f32>,
}

/// Message for a damaged, partly rescued Sigma file (see `develop::damaged`).
pub fn damage_note(d: &develop::damaged::Damage) -> String {
    let pct = |x: f64| ((x * 100.0).round() as i64).to_string();
    let mut parts = vec![crate::trf!("{a} % gerettet", a = pct(d.intact))];
    if d.estimated > 0.0 {
        parts.push(crate::trf!("{a} % aus den übrigen Schichten geschätzt", a = pct(d.estimated)));
    }
    if d.missing > 0.0 {
        parts.push(crate::trf!("{a} % fehlen (grau)", a = pct(d.missing)));
    }
    crate::trf!(
        "{head} – {parts}. Teile der Datei fehlen oder sind überschrieben, z. B. durch eine fehlerhafte Speicherkarte.",
        head = damaged_head(),
        parts = parts.join(", ")
    )
}

/// Message for a Sigma file whose RAW data is damaged (see [`x3f::Error::Damaged`]). Starts with
/// [`damaged_head`], so that [`is_damaged`] recognises it.
fn damaged_text(plane: usize, first_row: Option<usize>, rows: usize) -> String {
    // German source text: the message is kept (photo condition, log) and translated where it is shown (`tr_msg`)
    use crate::menu::i18n::{de, fill_de as fill};
    let detail = match first_row {
        Some(row) => fill(de("Schicht {p} ab Zeile {r} von {n} unlesbar"), &[("p", &(plane + 1).to_string()), ("r", &(row + 1).to_string()), ("n", &rows.to_string())]),
        None => fill(de("Schicht {p} unvollständig"), &[("p", &(plane + 1).to_string())]),
    };
    fill(de("{head} ({detail}) – Teile der Datei fehlen oder sind überschrieben, z. B. durch eine fehlerhafte Speicherkarte. Gezeigt wird die Vorschau aus der Kamera."), &[("head", de("Datei beschädigt")), ("detail", &detail)])
}

fn damaged_head() -> String {
    crate::tr("Datei beschädigt").to_string()
}

/// Is `error` the message of a damaged Sigma file (also x3fuse-core's decoding errors of the exact base)?
pub fn is_damaged(error: &str) -> bool {
    error.starts_with("Datei beschädigt") || error.starts_with(&damaged_head()) || error.contains("invalid Huffman code") || error.contains("truncated entropy stream") || error.contains(raw::DAMAGED)
}

/// [`load`] for an output (tests of merged photos): a merged photo whose result is not in the cache is merged first – the reference
/// frame that stands in while the app computes is never the output; when it cannot be merged that is the error.
#[cfg(test)]
pub(crate) fn load_for_output(path: &PathBuf, settings: &Settings, keep_going: impl Fn() -> bool) -> Result<Option<Loaded>, String> {
    // (an output the user asked for: its full resolution is merged also when that result was cancelled before)
    let asked = |l: Loaded| {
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
pub(crate) fn auto_for_file(autos: &[crate::hist_block::Auto], path: &PathBuf, settings: &Settings, keep_going: impl Fn() -> bool) -> Result<Settings, String> {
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
        let hist = (a == crate::hist_block::Auto::Curve).then(|| {
            let r = render_cached(&mut StageCache::default(), &l.previews, &l.cal, &s, 640, true);
            let img = develop::geometry::apply(r.img, &s, r.orientation);
            // already upright and cropped (geometry::apply): taken as shown
            let (w, h, rgb) = shrink_to_target(&img, r.ratio, 640);
            crate::shown_histogram(&crate::photo_point::ShownPixels::plain(w, h, rgb))
        });
        let src = crate::hist_block::AutoSource { previews: &l.previews, cal: &l.cal, full_size: l.full_size, out_hist: hist.as_ref() };
        match crate::hist_block::auto_settings(a, &src, &s) {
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

fn load(path: &PathBuf, settings: &Settings, keep_going: impl Fn() -> bool) -> Result<Option<Loaded>, String> {
    use crate::image_kind::ImageKind;
    // Apple Photos, photo cropped or rotated there: Apple's current version (as in the grid; the face boxes refer to it);
    // sidecar and list path stay with the photo of the Photos library
    if let Some(current) = library::apple_photos::current_version(path) {
        crate::log(&format!("open {}: current version from Apple Photos {}", path.display(), current.display()));
        crate::raw_app::register_raw(&current, path);
        return crate::raw_app::load(&current, settings, &keep_going);
    }
    // Apple Photos: original only in iCloud → working copy in the cache; sidecar and list path
    // stay with the photo of the Photos library
    if library::apple_photos::in_photos_library(path) && !path.is_file() {
        let original_copy = crate::apple_photos_ui::original(path)?;
        if !keep_going() {
            return Ok(None);
        }
        crate::raw_app::register_raw(&original_copy, path);
        return crate::raw_app::load(&original_copy, settings, &keep_going);
    }
    let kind = crate::image_kind::of(path);
    crate::log(&format!("open {}: {}", path.display(), kind.name()));
    match kind {
        ImageKind::Raw | ImageKind::Done => return crate::raw_app::load(path, settings, &keep_going),
        ImageKind::Other => return Err(crate::trf!("{a}: lässt sich nicht bearbeiten", a = path.display())),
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
        let id = crate::lens_assign::Identity::foveon(&session.cal.camera, path);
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
        Some(a) if !a.trim().is_empty() => format!("f/{}", a.trim().replace(" to ", " – ")).de_comma(),
        _ => "–".to_string(),
    };
    let mut info = vec![
        ("Kamera".into(), get("CAMMODEL")),
        ("Aufnahme".into(), p.get("TIME").and_then(|t| t.trim().parse::<i64>().ok()).map_or("–".to_string(), camera_time)),
        ("Belichtung".into(), format!("{} s · f/{} · ISO {}", get("SH_DESC"), get("AP_DESC"), get("ISO")).de_comma()),
        ("Programm".into(), program),
        ("Korrektur".into(), p.get("EXPCOMP").filter(|v| !v.trim().is_empty()).map_or("–".into(), |v| format!("{} EV", v.trim()).de_comma())),
        ("Brennweite".into(), format!("{} mm ({} mm KB)", get("FLENGTH"), get("FLEQ35MM")).de_comma()),
        ("Blendenbereich".into(), aperture_range),
        ("Fokus · Blitz".into(), format!("{} · {}", get("AFMODE"), match p.get("FLASH").unwrap_or("–") { "OFF" => "aus", "ON" => "an", o => o })),
        ("Weißabgleich".into(), get("WB_DESC")),
        ("Farbmodus Kamera".into(), get("CM_DESC")),
        ("Sensortemperatur".into(), format!("{} °C", get("IMAGERTEMP"))),
        if session.cal.is_quattro() {
            ("Aufbereitung".into(), "x3fuse-core (Quattro 1:1:4, untere Schichten hochgerechnet)".into())
        } else if session.cal.is_classic() {
            ("Aufbereitung".into(), crate::tr("x3fuse-core (ältere Foveon-Generation, nicht in der Foveon-Verarbeitung)").into())
        } else {
            ("Schwarzwert".into(), format!("{:.1} / {:.1} / {:.1}", session.cal.black[0], session.cal.black[1], session.cal.black[2]).de_comma())
        },
        if session.cal.model == develop::calib::Model::SdQuattro {
            ("Farbkalibrierung".into(), crate::tr("Ersatzmatrix (keine Sigma-Farbkalibrierung für sd Quattro)").into())
        } else if session.cal.is_classic() {
            ("Farbkalibrierung".into(), "Kamera-Matrizen (Kalpanika), abgeglichen mit Kamera-JPEGs".into())
        } else {
            ("Defektpixel".into(), crate::trf!("{a} Einträge (Schwelle {b})", a = session.cal.bad_pixels.len(), b = session.cal.badness_threshold))
        },
        ("Sensorfläche".into(), {
            let ([w, h], raw) = (session.size(), session.raw());
            crate::trf!("{a} × {b} · Bild {w} × {h} × 3 Schichten", a = raw.columns, b = raw.rows, w = w, h = h)
        }),
        ("Firmware".into(), get("FIRMVERS")),
        ("Seriennummer".into(), get("CAMSERIAL")),
    ];
    // the real focal length, as the library shows it (QA 1.5.0-test.5: Info said 50 mm, Develop the 35 mm equivalent 66 mm)
    let summary = format!("{} s · f/{} · ISO {} · {} mm", get("SH_DESC"), get("AP_DESC"), get("ISO"), sigma_focal(p.get("FLENGTH"), p.get("FLEQ35MM"))).de_comma();
    // Initial values from SIGMA Photo Pro (stored in the X3F, no separate settings file)
    let start_values_from_spp = crate::sidecar::from_spp(path);
    if start_values_from_spp {
        info.push(("Startwerte".into(), "aus SIGMA Photo Pro".into()));
    }
    let full_size = session.size();
    if session.cal.binning > 1 {
        let [fw, fh] = session.cal.full_size();
        info.push(("Binning".into(), format!("×{} · {} × {} ({} × {})", session.cal.binning, full_size[0], full_size[1], fw, fh)));
    }
    let (camera_mode, saturation) = (session.cal.camera_mode.clone(), session.cal.saturation as f32);
    let damage = session.damage.as_ref().map(|(_, d)| d.clone());
    let focal35 = crate::wide_angle_ui::sigma_focal35(&session.props, path);
    if let Some(d) = &damage {
        let note = damage_note(d);
        crate::log(&format!("{}: {note}", path.display()));
        info.push(("Zustand der Datei".into(), note));
    }
    Ok(Some(Loaded {
        cal: session.cal.clone(),
        session: Some(Arc::new(Mutex::new(session))),
        previews,
        histograms,
        info,
        full_size,
        camera_mode,
        saturation,
        summary,
        start_values_from_spp,
        lr_start: None,
        prerendered: None,
        path: path.clone(),
        kind: crate::image_kind::ImageKind::Foveon,
        damage,
        focal35,
    }))
}

pub enum JobResult {
    LutExported { result:Result<(),String> },
    /// `bounds: None`: not computed (crash) – the app takes nothing over and does not ask again for this key
    ScanBounds { key:u64,image:i64,path:PathBuf,bounds:Option<(f32,f32)> },
    ToneCurve { key: String, data: Result<Vec<develop::film::Series>,String> },
    FilmProbe { key: u64, image: Result<develop::Rgb16,String>, seconds: f32 },
    /// `prefetch`: prepared in the background, cache only
    Opened { index: usize, loaded: Loaded, prefetch: bool },
    RegionRendered { index: usize, settings: Settings, region: [usize; 4], factor: usize, width: usize, height: usize, rgb: Vec<u8> },
    /// [`Job::RenderHalf`]: the whole photo at half resolution (`width`×`height`, 8 bit)
    HalfRendered { index: usize, settings: Settings, width: usize, height: usize, rgb: Vec<u8> },
    /// Whole image at full resolution (`Job::RenderFull`), `seconds`: render time
    /// `half`: the same image at half the edge length (width, height, RGB), for views below ~75 %
    FullRendered { index: usize, settings: Settings, width: usize, height: usize, rgb: Vec<u8>, half: (usize, usize, Vec<u8>), seconds: f32 },
    /// `Job::RenderFull` failed (`outdated: false`: no new attempt for these settings) or was dropped because the
    /// settings or the image changed meanwhile (`outdated: true`: the app has already forgotten the job)
    /// `sent`: image change and edit generation the job was sent for (the app ends only the waiting state of exactly
    /// this job, see [`EditStamp::sent`])
    FullFailed { index: usize, settings: Settings, outdated: bool, sent: (usize, u64) },
    /// `Job::Render` could not be computed (crash): ends the waiting state, no new attempt for these settings
    RenderFailed { index: usize, settings: Settings, before: bool },
    /// `Job::Prepare` could not be computed (crash): ends the waiting state; the previews stay, marked as made for
    /// `own_key` so that the app does not ask again in a loop
    PrepareFailed { index: usize, own_key: develop::OwnKey },
    OpenFailed { index: usize, error: String },
    /// Preloading an image failed (not an error for the display, just cleanup)
    PrefetchFailed { index: usize },
    Prepared { index: usize, previews: Previews },
    /// `shown`: the render prepared for the display on the worker (texture image, histogram, clipping mask …)
    Rendered { index: usize, settings: Settings, before: bool, shown: Box<crate::render_display::DisplayRender> },
    /// Response to `RenderWide`/`RenderWideSigma`: the preview (or crop) with preserved gamut as photo texture
    Wide { index: usize, settings: Settings, region: Option<[usize; 4]>, tex: Arc<crate::photo_display::PhotoTex> },
    /// Response to `RenderDetailWide`: the whole image (`full`) or a crop at full resolution with preserved gamut,
    /// as photo textures (tiles: texture and pixel rectangle in the rendered image); `half`: the whole image at half
    /// the edge length (width, height, tiles) for views below ~75 %
    DetailWide { index: usize, settings: Settings, region: [usize; 4], full: bool, size: [usize; 2], tiles: crate::photo_display::Tiles, half: Option<(usize, usize, crate::photo_display::Tiles)>, seconds: f32 },
    CameraJpeg { index: usize, width: usize, height: usize, rgb: Vec<u8> },
    SppReady { index: usize, mode: develop::SppKey, preview: Arc<Preview>, seconds: f32, prefetch: bool },
    SppCounts { index: usize, mode: develop::SppKey, counts: develop::Linear, seconds: f32 },
    SppFailed { index: usize, error: String, prefetch: bool },
    /// a part of the base is in the session (`Job::Spp` with `only`); `rect`: the part, `None`: not computed
    SppWindow { index: usize, mode: develop::SppKey, rect: Option<[usize; 4]>, seconds: f32 },
    /// `failed`: this photo was not exported (`message` says why); an empty path: none was (destination folder)
    ExportProgress { done: usize, total: usize, message: String, failed: Option<PathBuf> },
    Stats { index: usize, rect: [usize; 4], stats: [develop::analysis::LayerStats; 3] },
    LayersExported { result: Result<PathBuf, String> },
    Camf { index: usize, camf: Result<Arc<x3f::Camf>, String> },
    HoverRendered { index: usize, settings: Settings, width: usize, height: usize, rgb: Vec<u8> },
    /// A hover preview was replaced by a newer one or could not be computed: whoever waits for exactly these settings
    /// forgets the request (the newest one is still on its way)
    HoverSuperseded { index: usize, settings: Settings },
    /// Tiles of [`Job::FilmThumbs`] (`None`: this tile failed); `end`: the job is done.
    FilmThumbs { index: usize, key: u64, thumbs: Vec<(String, Option<(usize, usize, Vec<u8>)>)>, end: bool, background: bool },
    /// Test strip: one small, upright image per variant (label)
    Variants { index: usize, key: u64, images: Vec<(String, usize, usize, Vec<u8>)> },
    /// Contact sheet: one finished row (number, per cell column and upright image); `end`: last row
    Contact { index: usize, key: u64, row: usize, fields: Vec<(usize, usize, usize, Vec<u8>)>, end: bool, target: ContactTarget },
    /// Number of pixels per half stop from −8 to +6 stops relative to middle grey (28 bins)
    SceneDistribution { index: usize, key: u64, bins: Vec<u32> },
    /// Crop at full resolution could not be computed (error or job crash) or was superseded at the gate by a newer
    /// crop of the same photo (`superseded`: no error, the app only releases the state and does not pause)
    RegionFailed { index: usize, superseded: bool },
    /// New preview of a photo after a multi-edit (image ID, file ID, width, height, RGB)
    Thumbnail { image: i64, file: i64, rgb: (usize, usize, Vec<u8>) },
}

/// Which photo a job works on, independent of its index in the list: the data of the loaded photo (address of its
/// calibration, RAW document or Sigma session, which every loaded photo has its own of) or the file. The app takes a
/// result only if it still belongs to the photo now at that index (see `App::origin_fits`) – an index alone once let
/// the result of one photo land on another.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    Data(usize),
    Path(PathBuf),
}

fn data<T>(a: &Arc<T>) -> Origin {
    Origin::Data(Arc::as_ptr(a) as *const u8 as usize)
}

impl Origin {
    /// Origin of an index-bound job (`None`: none to check, e.g. opening – its result carries the path itself).
    fn of(job: &Job) -> Option<Origin> {
        match job {
            // the RAW document of another camera, else the raw data shared with the Sigma session (the
            // calibration may be shared between photos of one camera)
            Job::Render { previews, .. }
            | Job::HoverRender { previews, .. }
            | Job::FilmThumbs { previews, .. }
            | Job::Variants { previews, .. }
            | Job::Contact { previews, .. }
            | Job::SceneDistribution { previews, .. }
            | Job::ScanBounds { previews, .. }
            | Job::RenderWideSigma { previews, .. } => Some(previews.foreign.as_ref().map_or_else(|| data(&previews.raw), data)),
            Job::RenderWide { doc, .. } | Job::PrepareFull { doc, .. } | Job::RenderHalf { foreign: doc, .. } => Some(data(doc)),
            Job::RenderRegion { session, foreign, .. } | Job::RenderFull { session, foreign, .. } | Job::RenderDetailWide { session, foreign, .. } => match (foreign, session) {
                (Some(d), _) => Some(data(d)),
                (None, Some(s)) => Some(data(s)),
                _ => None,
            },
            Job::Prepare { session, .. } | Job::SppInstall { session, .. } | Job::Stats { session, .. } => Some(data(session)),
            Job::Spp { session: Some(s), .. } => Some(data(s)),
            Job::Spp { path, session: None, .. } | Job::CameraJpeg { path, .. } | Job::Camf { path, .. } => Some(Origin::Path(path.clone())),
            _ => None,
        }
    }
}

/// Did a job with this origin work on these previews or this session (e.g. the second session of the binning
/// comparison, see `binning_ui::Old`)?
pub fn is_origin_of(o: &Origin, previews: &Previews, session: &Arc<Mutex<Session>>) -> bool {
    *o == data(&previews.raw) || *o == data(session)
}

impl Loaded {
    /// Is this the loaded photo a job with this origin worked on?
    pub fn is_origin(&self, o: &Origin) -> bool {
        match o {
            Origin::Data(_) => *o == data(&self.previews.raw) || self.previews.foreign.as_ref().is_some_and(|d| *o == data(d)) || self.session.as_ref().is_some_and(|s| *o == data(s)),
            Origin::Path(p) => *p == self.path,
        }
    }
}

thread_local! {
    /// Jobs sent from this thread so far (tests: a display-only change such as the colour proof starts none; per
    /// thread, so tests running in parallel do not count).
    pub static SENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub struct Worker {
    tx: Sender<(u64, Option<Origin>, JobResult)>,
    rx: Receiver<(u64, Option<Origin>, JobResult)>,
    ctx: egui::Context,
    /// State of the image list when sent: results carry it along so that the app can map its indices
    /// to the list rebuilt in the meantime (otherwise e.g. a preloaded
    /// RAF lands on the index where an X3F now is)
    pub epoch: Arc<std::sync::atomic::AtomicU64>,
    /// Jobs sent and not finished yet (tests wait for 0: a result still on its way may start follow-up jobs).
    running: Arc<std::sync::atomic::AtomicUsize>,
}

impl JobResult {
    /// Index of the image in the list (for results bound to an image).
    pub fn index_mut(&mut self) -> Option<&mut usize> {
        match self {
            JobResult::FilmProbe { .. } | JobResult::ToneCurve { .. } | JobResult::ScanBounds { .. } | JobResult::LutExported { .. } => None,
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
            | JobResult::Wide { index, .. }
            | JobResult::DetailWide { index, .. }
            | JobResult::CameraJpeg { index, .. }
            | JobResult::SppReady { index, .. }
            | JobResult::SppCounts { index, .. }
            | JobResult::SppFailed { index, .. }
            | JobResult::SppWindow { index, .. }
            | JobResult::Stats { index, .. }
            | JobResult::Camf { index, .. }
            | JobResult::HoverRendered { index, .. }
            | JobResult::HoverSuperseded { index, .. }
            | JobResult::FilmThumbs { index, .. }
            | JobResult::Variants { index, .. }
            | JobResult::RegionFailed { index, .. }
            | JobResult::SceneDistribution { index, .. } => Some(index),
            // Contact previews check their unique image/render keys themselves.
            // A list change must not discard their completion prematurely.
            JobResult::Contact { .. } | JobResult::Thumbnail { .. } | JobResult::ExportProgress { .. } | JobResult::LayersExported { .. } => None,
        }
    }
}

impl Worker {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        Self { tx, rx, ctx, epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)), running: Default::default() }
    }

    pub fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    /// Next result with the list state its job was sent with and the photo it belongs to.
    pub fn try_recv(&self) -> Option<(u64, Option<Origin>, JobResult)> {
        self.rx.try_recv().ok()
    }

    /// Jobs of this worker sent and not finished yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }

    pub fn send(&self, job: Job) {
        SENT.with(|c| c.set(c.get() + 1));
        self.running.fetch_add(1, Ordering::SeqCst);
        let running = self.running.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let e = self.epoch.load(Ordering::SeqCst);
        crate::stress::count_job(matches!(job, Job::RenderRegion { .. } | Job::RenderDetailWide { region: Some(_), .. }), matches!(job, Job::RenderFull { .. } | Job::RenderDetailWide { region: None, .. }));
        let origin = Origin::of(&job);
        // If a job crashes, the app gets its terminal result (jobs with a waiting state)
        let on_crash = terminal_result(&job);
        let card = card_purpose(&job);
        crate::threads::spawn(lane(&job), move || {
            let send = |r: JobResult| {
                let _ = tx.send((e, origin.clone(), r));
                ctx.request_repaint();
            };
            let job_run = || match card {
                Some(p) => pools::card::with_purpose(p, || run(job, &send)),
                None => run(job, &send),
            };
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job_run)).is_err() {
                crate::log("background job crashed");
                if let Some(r) = on_crash {
                    send(r);
                }
            }
            running.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// Terminal result a job with a waiting state in the app must send when it is aborted, superseded at a gate or
/// crashes – otherwise a marker (`detail_pending`, `full_job`, `rendering`, a busy flag of the darkroom, …) stays set
/// for ever. `None`: the job leaves no waiting state behind (reason at the arm). The match names every kind, so that a
/// new kind of job has to be sorted in here.
pub fn terminal_result(job: &Job) -> Option<JobResult> {
    let cancelled = || crate::tr("abgebrochen").to_string();
    match job {
        Job::RenderRegion { index, .. } | Job::RenderHalf { index, .. } => Some(JobResult::RegionFailed { index: *index, superseded: false }),
        Job::RenderFull { index, settings, generation, edit, .. } | Job::RenderDetailWide { index, settings, region: None, generation, edit, .. } => Some(JobResult::FullFailed { index: *index, settings: settings.clone(), outdated: false, sent: edit.sent(*generation) }),
        // the wide-gamut crop ends the same waiting state as the plain crop (`detail_pending`)
        Job::RenderDetailWide { index, .. } => Some(JobResult::RegionFailed { index: *index, superseded: false }),
        Job::HoverRender { index, settings, .. } => Some(JobResult::HoverSuperseded { index: *index, settings: settings.clone() }),
        Job::Spp { index, prefetch, .. } => Some(JobResult::SppFailed { index: *index, error: "abgebrochen".into(), prefetch: *prefetch }),
        // installing waits like the base itself (`spp_pending`, "Refining …")
        Job::SppInstall { index, .. } => Some(JobResult::SppFailed { index: *index, error: "abgebrochen".into(), prefetch: false }),
        Job::Prefetch { index, .. } => Some(JobResult::PrefetchFailed { index: *index }),
        Job::Open { index, .. } => Some(JobResult::OpenFailed { index: *index, error: "abgebrochen".into() }),
        Job::Render { index, settings, before, .. } => Some(JobResult::RenderFailed { index: *index, settings: settings.clone(), before: *before }),
        Job::Prepare { index, own_key, .. } => Some(JobResult::PrepareFailed { index: *index, own_key: own_key.clone() }),
        Job::Contact { index, key, target, .. } => Some(JobResult::Contact { index: *index, key: *key, row: 0, fields: Vec::new(), end: true, target: *target }),
        Job::Variants { index, key, .. } => Some(JobResult::Variants { index: *index, key: *key, images: Vec::new() }),
        Job::FilmThumbs { index, key, background, .. } => Some(JobResult::FilmThumbs { index: *index, key: *key, thumbs: Vec::new(), end: true, background: *background }),
        Job::SceneDistribution { index, key, .. } => Some(JobResult::SceneDistribution { index: *index, key: *key, bins: Vec::new() }),
        Job::ScanBounds { key, image, path, .. } => Some(JobResult::ScanBounds { key: *key, image: *image, path: path.clone(), bounds: None }),
        Job::ToneCurve { key, .. } => Some(JobResult::ToneCurve { key: key.clone(), data: Err(cancelled()) }),
        Job::FilmProbe { key, .. } => Some(JobResult::FilmProbe { key: *key, image: Err(cancelled()), seconds: 0.0 }),
        Job::ExportLut { .. } | Job::ExportLookLut { .. } => Some(JobResult::LutExported { result: Err(cancelled()) }),
        Job::ExportLayers { .. } => Some(JobResult::LayersExported { result: Err(cancelled()) }),
        Job::Camf { index, .. } => Some(JobResult::Camf { index: *index, camf: Err(cancelled()) }),
        Job::Export { items, .. } => Some(JobResult::ExportProgress { done: items.len(), total: items.len(), message: cancelled(), failed: Some(PathBuf::new()) }),
        Job::ExportOriginal { items, .. } => Some(JobResult::ExportProgress { done: items.len(), total: items.len(), message: cancelled(), failed: Some(PathBuf::new()) }),
        // measurement only: nothing waits for it (the panel shows the last values)
        Job::Stats { .. } => None,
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
    }
}

/// Settings state of the shown photo a job was sent for (`App::edit_generation`, counted up on every change of its
/// settings): once it has passed, the job computes nothing more and sends only its terminal result – an outdated
/// whole image or crop is neither computed to the end nor shown. `generation`/`current` (image change), `cancel`
/// (preloading, Sigma base; checked inside the computation) and `epoch`/[`Origin`] (list mapping) stay as they are.
#[derive(Clone, Debug)]
pub struct EditStamp {
    at: u64,
    now: Option<Arc<AtomicU64>>,
    /// the rest of a weak computer (`weak_rest`): computed in the background lane, stopped by the next input
    rest: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl EditStamp {
    /// The current state of `now` (the app's counter).
    pub fn current(now: &Arc<AtomicU64>) -> Self {
        Self { at: now.load(Ordering::SeqCst), now: Some(now.clone()), rest: None }
    }

    /// The same stamp for the rest of a weak computer: also stopped once `stop` is set (any input), and run in the
    /// background lane ([`lane`]).
    pub fn rest(self, stop: Arc<std::sync::atomic::AtomicBool>) -> Self {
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
        self.now.as_ref().is_none_or(|n| n.load(Ordering::SeqCst) == self.at) && self.rest.as_ref().is_none_or(|r| !r.load(Ordering::SeqCst))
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
        Origin::Data(a) => a.to_le_bytes().into_iter().for_each(&mut byte),
        Origin::Path(p) => p.as_os_str().as_encoded_bytes().iter().copied().for_each(&mut byte),
    }
    h
}

/// Which workers run a job: what the user waits for in front, work for the next moments ahead, the rest in the
/// background (see [`crate::threads`]). Preloading the neighbour stays in front: while paging it is what the user
/// waits for next (as "utility" the next image came later, measured).
fn lane(job: &Job) -> crate::threads::Lane {
    use crate::threads::Lane;
    match job {
        // the contact print is watched on screen, but its photos arrive one by one and nobody zooms into it meanwhile
        Job::PrepareFull { .. } | Job::Spp { prefetch: true, .. } => Lane::Ahead,
        // film tiles: the visible ones stay in front (as "Visible" at the film gate, taking turns with the test strip;
        // as "Soon" they waited behind it, measured 16.11.2026), the quiet fill of the others runs in the background
        Job::Thumbnails { .. } | Job::FilmThumbs { background: true, .. } => Lane::Back,
        // the rest of a weak computer on mains power: nobody waits for it (`weak_rest`)
        Job::RenderFull { edit, .. } | Job::RenderDetailWide { region: None, edit, .. } if edit.is_rest() => Lane::Back,
        _ => Lane::Front,
    }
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
        Job::Thumbnails { .. } => Some(Purpose::Background),
        _ => None,
    }
}

/// [`Job::RenderDetailWide`]: the zoomed view with preserved gamut, gates and answers as the plain jobs; where
/// there is no wide output the plain job runs instead.
#[allow(clippy::too_many_arguments)]
fn render_detail_wide(index: usize, session: Option<Arc<Mutex<Session>>>, foreign: Option<Arc<rawdev::RawDoc>>, settings: Settings, region: Option<[usize; 4]>, generation: usize, current: Arc<AtomicUsize>, edit: EditStamp, part: Option<[usize; 4]>, send: &dyn Fn(JobResult)) {
    let plain = |session, foreign, settings| match region {
        Some(r) => Job::RenderRegion { index, session, foreign, settings, region: r, factor: 1, generation, current: current.clone(), edit: edit.clone(), part },
        None => Job::RenderFull { index, session, foreign, settings, generation, current: current.clone(), edit: edit.clone() },
    };
    // a crop with local adjustments needs the whole image; without a float surface there is nothing to show it on
    if region.is_some() && develop::local::active(&settings) || !crate::photo_display::float_surface() {
        return run_inner(plain(session, foreign, settings), send);
    }
    let t = std::time::Instant::now();
    // extended sRGB-encoded whole image or crop; `None`: no wide output, the plain job takes over
    let render = |session: &Option<Arc<Mutex<Session>>>, foreign: &Option<Arc<rawdev::RawDoc>>| -> Option<(usize, usize, Vec<f32>)> {
        match (foreign, session) {
            (Some(doc), _) => {
                let r = match region {
                    Some(r) => rawdev::color::render_region_encoded_in(doc, &settings, r, part),
                    None => rawdev::color::render_full_encoded(doc, &settings),
                };
                match r {
                    Ok(b) => b.map(|b| (b.width, b.height, b.rgb)),
                    Err(e) => {
                        eprintln!("wide-gamut display: {e}");
                        None
                    }
                }
            }
            (None, Some(session)) => {
                // from the shared Sigma base without the session lock, else the session as the plain jobs do
                // a crop: the whole base or a part of it that serves the crop (`Session::spp_for_region`)
                let (cal, base) = {
                    let sess = timed_session_lock(session);
                    (sess.cal.clone(), match region {
                        Some(r) => sess.spp_for_region(&settings, r),
                        None => sess.spp_snapshot(),
                    })
                };
                if !develop::session::wide_display_possible(&cal, &settings.effective()) {
                    return None;
                }
                let img = match base.and_then(|b| develop::session::wide_from_base(&cal, &b, &settings, region)) {
                    Some(img) => Some(img),
                    None => {
                        let mut sess = timed_session_lock(session);
                        let r = match region {
                            Some(r) => sess.render_region_wide(&settings, r),
                            None => sess.render_full_wide(&settings, true),
                        };
                        r.unwrap_or_else(|e| {
                            eprintln!("wide-gamut display: {e}");
                            None
                        })
                    }
                };
                img.map(|i| (i.width, i.height, i.data))
            }
            _ => None,
        }
    };
    let max_side = crate::photo_display::max_texture_side();
    match region {
        Some(r) => {
            let key = match (&foreign, &session) {
                (Some(d), _) => Some(region_key(&data(d))),
                (None, Some(s)) => Some(region_key(&data(s))),
                _ => None,
            };
            let Some(gate) = pools::gate::RENDER_REGION.acquire(pools::intent(), key).taken() else {
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            };
            if current.load(Ordering::SeqCst) != generation {
                return; // image changed – the app has already forgotten the job
            }
            if !edit.live() {
                // settings changed while it waited: the crop of the new settings is on its way
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            let Some((w, h, rgb)) = render(&session, &foreign) else {
                drop(gate);
                return run_inner(plain(session, foreign, settings), send);
            };
            if !edit.live() && !crate::sharp_hold::keep_outdated_crop(crate::sharp_hold::enabled(), 1) {
                // outdated while computing: neither converted nor shown (unless the view holds its newest sharp crop)
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            let rgba = crate::photo_display::rgba_for(foreign.as_deref(), &rgb);
            drop(rgb);
            // the half level (bilinear) for views below 100 % – without it the crop would be reduced without prefilter
            let (hw, hh, half) = crate::photo_display::half_rgba(w, h, &rgba);
            let (Some(tiles), Some(half_tiles)) = (crate::photo_display::tiles(w, h, &rgba, max_side, true, false), crate::photo_display::tiles(hw, hh, &half, max_side, false, false)) else {
                send(JobResult::RegionFailed { index, superseded: false });
                return;
            };
            send(JobResult::DetailWide { index, settings, region: [r[0], r[1], w, h], full: false, size: [w, h], tiles, half: Some((hw, hh, half_tiles)), seconds: t.elapsed().as_secs_f32() });
        }
        None => {
            // as `RenderFull`: one at a time, dropped once outdated (`edit`, image change) before or after computing
            let live = || current.load(Ordering::SeqCst) == generation && edit.live();
            let outdated = |settings: Settings| {
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                JobResult::FullFailed { index, settings, outdated: true, sent: edit.sent(generation) }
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
            let origin = match (&foreign, &session) {
                (Some(d), _) => Some(data(d)),
                (None, Some(s)) => Some(data(s)),
                _ => None,
            };
            let Some((w, h, rgb)) = render(&session, &foreign) else {
                drop(_gate);
                return run_inner(plain(session, foreign, settings), send);
            };
            if !live() {
                send(outdated(settings));
                return;
            }
            if let Some(origin) = &origin {
                note_full_rendered(origin, generation, &settings);
            }
            let seconds = t.elapsed().as_secs_f32();
            let rgba = crate::photo_display::rgba_for(foreign.as_deref(), &rgb);
            drop(rgb);
            let (hw, hh, half) = crate::photo_display::half_rgba(w, h, &rgba);
            let (Some(tiles), Some(half_tiles)) = (crate::photo_display::tiles(w, h, &rgba, max_side, true, false), crate::photo_display::tiles(hw, hh, &half, max_side, false, false)) else {
                send(JobResult::FullFailed { index, settings, outdated: false, sent: edit.sent(generation) });
                return;
            };
            send(JobResult::DetailWide { index, settings, region: [0, 0, w, h], full: true, size: [w, h], tiles, half: Some((hw, hh, half_tiles)), seconds });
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
pub(crate) fn header_rotation(path: &PathBuf) -> u8 {
    // Header up to 3.x: offset 36, from 4.0 (Quattro): offset 48
    x3f::read_header_rotation(path).map_or(0, |deg| develop::geometry::quarters_from_degrees(deg as i32))
}

/// Rotates an RGB image by `q` quarter turns clockwise ([`library::preview::rotate`], the one pixel rotation).
pub(crate) fn rotate_rgb(w: usize, h: usize, rgb: Vec<u8>, q: u8) -> (usize, usize, Vec<u8>) {
    if q % 4 == 0 {
        return (w, h, rgb);
    }
    let Some(img) = image::RgbImage::from_raw(w as u32, h as u32, rgb) else { return (0, 0, Vec::new()) };
    let img = library::preview::rotate(img, q);
    (img.width() as usize, img.height() as usize, img.into_raw())
}

/// Thread pool for the SPP base (half the cores – the fast preview has priority by its larger pool). Priority as the
/// front pool: the user waits for the exact image (with "utility" it came up to twice as late while opening, measured).
pub(crate) fn spp_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let n = library::platform::foreground_threads();
        rayon::ThreadPoolBuilder::new()
            .num_threads((n / 2).max(2))
            .thread_name(|i| format!("spp-{i}"))
            .start_handler(|_| {
                pools::mark(pools::Pool::Spp);
                library::platform::set_priority(library::platform::Priority::UserInitiated)
            })
            .build()
            .unwrap()
    })
}

fn decode_jpeg(bytes: &[u8], max_edge: u32) -> Option<(usize, usize, Vec<u8>)> {
    // downscaled while decoding (1/2, 1/4 or 1/8 of the size that still reaches `max_edge`), then to the edge
    let img = match library::preview::jpeg_downscaled(bytes, max_edge) {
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
    match &loaded.previews.foreign {
        Some(doc) => Some(Job::RenderWide { index, doc: doc.clone(), settings: settings.clone(), region: None }),
        None if loaded.session.is_some() && settings.view == View::Developed && !settings.film.is_active() && !settings.monochrome && !loaded.cal.is_classic() => {
            Some(Job::RenderWideSigma { index, previews: loaded.previews.clone(), cal: loaded.cal.clone(), settings: settings.clone() })
        }
        None => None,
    }
}

/// The Sigma preview a render of these settings starts from: sensor view, Sigma's exact base (once there and used),
/// else the own pipeline.
/// Colours before the colour mixer for its band (color_band.rs), Sigma preview path.
fn sigma_band(index: usize, previews: &Previews, cal: &develop::Calibration, settings: &Settings, rgb: &[u8]) {
    crate::color_band::collect(index, settings, rgb, |k| sigma_preview(previews, k).render(cal, k).to_rgb8());
}

fn sigma_preview<'a>(previews: &'a Previews, settings: &Settings) -> &'a Arc<Preview> {
    match settings.view {
        v if v != View::Developed => &previews.sensor,
        _ => developed_preview(previews, settings),
    }
}

/// The developed Sigma preview for these settings: Sigma's exact base when it is used and can stand in for them, else
/// the own pipeline. A grey base never stands in for colour settings (and a colour base not for black and white): the
/// colour tiles and hover previews of a photo set to black and white come from the own pipeline, in colour.
pub(crate) fn developed_preview<'a>(previews: &'a Previews, settings: &Settings) -> &'a Arc<Preview> {
    match &previews.spp {
        Some(spp) if Session::uses_spp(settings) && spp.spp.as_ref().is_none_or(|(k, _)| crate::spp_accept::stands_in(k, &settings.spp_key_at(&previews.path, k.prepared))) => spp,
        _ => &previews.developed,
    }
}

/// Is there a wide-gamut version of the zoomed view of `loaded` with these settings ([`Job::RenderDetailWide`])?
pub fn wide_detail_possible(loaded: &Loaded, settings: &Settings) -> bool {
    match &loaded.previews.foreign {
        Some(doc) => !settings.film.is_active() && doc.hdr().is_none(),
        None => loaded.session.is_some() && develop::session::wide_display_possible(&loaded.cal, &settings.effective()),
    }
}

pub(crate) fn previews(session: &Session, settings: &Settings) -> Previews {
    let (small, factor) = session.preview_linear(PREVIEW_EDGE);
    let mut sensor = Preview::plain(small.clone(), factor);
    sensor.rescue_rows = session.rescue_rows(factor, small.height).map(Arc::new);
    let sensor = Arc::new(sensor);
    // with the lens profile correction of Sigma's base: same geometry before and after the base arrives; a Merrill photo
    // whose fast base follows within half a second opens without the own noise reduction (`preview_hold.rs`)
    let follows = crate::detail_plan::base_follows(
        &crate::detail_plan::plan(),
        &{
            let key = settings.spp_key(&session.path);
            crate::detail_plan::SigmaFacts { uses_base: Session::uses_spp(settings), asked: crate::detail_plan::preview_cannot_show(&key), quattro: key.prepared, ..Default::default() }
        },
    );
    let developed = if crate::preview_hold::first_preview_denoised(&session.cal, settings, &session.path, follows) {
        Preview::developed_at(small, factor, &session.cal, settings, &session.path)
    } else {
        Preview::developed_at(small, factor, &session.cal, &Settings { denoise: false, ..settings.clone() }, &session.path)
    };
    let developed = Arc::new(developed);
    Previews { developed, sensor, own_key: settings.own_key(&session.path), path: session.path.clone(), spp: None, raw: session.raw_shared(), foreign: None }
}

/// Renders that are kept or printed (grid previews after a multi-edit, contact print) never start from a fast preview
/// too rough to be shown (`preview_hold.rs`): for such a photo the exact base is computed first (one at a time, as in
/// [`Job::Spp`]) and its preview set. Nothing happens for other photos, other views and with the noise reduction off;
/// if the base fails, the fast preview stays (the best picture there is).
fn exact_base_if_rough(loaded: &mut Loaded, settings: &Settings) {
    if !crate::preview_hold::enabled() || !crate::preview_hold::rough_for(&loaded.cal) {
        return;
    }
    exact_base(loaded, settings);
}

/// Installs the exact base (disk cache or computed) as the photo's preview source; on failure the fast preview stays.
fn exact_base(loaded: &mut Loaded, settings: &Settings) {
    let Some(session) = loaded.session.clone() else { return };
    if loaded.previews.spp.is_some() || settings.view != View::Developed || !Session::uses_spp(settings) {
        return;
    }
    let _gate = pools::gate::SPP_BASE.lock();
    let Ok(session) = session.lock() else { return };
    match session.ensure_spp(settings) {
        Ok(base) => loaded.previews.spp = Some(Arc::new(Preview::from_spp(&base, base.matrix(&session.cal), PREVIEW_EDGE))),
        Err(e) => crate::log(&format!("{}: exact base failed ({e}), fast preview used", loaded.path.display())),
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
            let base = Arc::new(develop::session::SppBase::new(key, counts, &session.path));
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

fn run(job: Job, send: &dyn Fn(JobResult)) {
    // Log the run time per job kind (with GRAINEO_LOG) to detect congestion
    static RUNNING: AtomicUsize = AtomicUsize::new(0);
    let kind = job_kind(&job);
    let n = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
    let t = std::time::Instant::now();
    // for the tooltip of the spinner: what is being computed (work ahead and "other" stay out of it)
    let _step = (!matches!(job, Job::Prefetch { .. } | Job::PrepareFull { .. } | Job::Spp { prefetch: true, .. }) && kind != crate::tr("Sonstiges")).then(|| crate::work_step::enter(kind, job_phase(&job), job_stage(&job)));
    run_inner(job, send);
    RUNNING.fetch_sub(1, Ordering::SeqCst);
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
        Job::Render { settings, .. } | Job::RenderFull { settings, .. } if settings.film.is_active() => Some(crate::tr("Film berechnen")),
        Job::Render { .. } => Some(crate::tr("Bild entwickeln")),
        Job::RenderRegion { .. } | Job::RenderDetailWide { region: Some(_), .. } => Some(crate::tr("Ausschnitt in 100 % rechnen")),
        Job::Spp { .. } => Some(crate::tr("Foveon-Entwicklung wartet auf andere Berechnung")),
        _ => None,
    }
}

fn job_kind(job: &Job) -> &'static str {
    match job {
        Job::Open { .. } => crate::tr("Öffnen"),
        Job::Prefetch { .. } => crate::tr("Vorladen"),
        Job::Prepare { .. } => crate::tr("Vorbereiten"),
        Job::Render { .. } => crate::tr("Rendern"),
        Job::RenderWide { .. } | Job::RenderWideSigma { .. } => crate::tr("Rendern (breit)"),
        Job::RenderRegion { .. } => crate::tr("Ausschnitt"),
        Job::RenderFull { .. } | Job::RenderDetailWide { region: None, .. } => crate::tr("Volle Auflösung (ganzes Bild)"),
        Job::RenderDetailWide { .. } => crate::tr("Ausschnitt"),
        Job::PrepareFull { .. } => crate::tr("Volle Auflösung voraus"),
        Job::SppInstall { .. } => crate::tr("Foveon-Basis einsetzen"),
        Job::Spp { prefetch: true, .. } => crate::tr("Foveon-Basis voraus"),
        Job::Spp { .. } => crate::tr("Foveon-Basis rechnen"),
        _ => crate::tr("Sonstiges"),
    }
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

// The foreground signal lives in `library::foreground` (one owner, seen by the library as well).
use library::foreground::Guard as Foreground;
pub use library::foreground::{busy as foreground_busy, idle, note_browsing, note_input, wait as wait_for_foreground};

/// Preview of a freshly computed Sigma base, then the base installed in the session. The downscaling (hundreds of
/// milliseconds) runs without the session lock; the lock is taken only to read the colour matrix and to install the
/// base. Order matters: the preview exists before `has_spp_for` becomes true (the view asks that before it requests
/// crops from the base).
fn install_spp_with_preview(session: &Mutex<Session>, key: develop::SppKey, counts: develop::Linear) -> Preview {
    let (matrix, path) = {
        let s = session.lock().unwrap_or_else(|e| e.into_inner());
        (s.cal.mode(key.mode.as_deref()).cam_to_srgb, s.path.clone())
    };
    let base = Arc::new(develop::session::SppBase::new(key, counts, &path));
    let preview = Preview::from_spp(&base, matrix, PREVIEW_EDGE);
    session.lock().unwrap_or_else(|e| e.into_inner()).install_spp_base(base);
    preview
}

/// Lock the Sigma session and, with `GRAINEO_LOG`, report waits over 20 ms (`gate session: waited <ms> ms (lane
/// <thread name>)`, like the gates themselves).
fn timed_session_lock(m: &Mutex<Session>) -> std::sync::MutexGuard<'_, Session> {
    let t = std::time::Instant::now();
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    log_gate_wait("session", t);
    g
}

pub(crate) fn log_gate_wait(name: &str, since: std::time::Instant) {
    let waited = since.elapsed();
    if waited.as_millis() > 20 && crate::env::var_os("GRAINEO_LOG").is_some() {
        let thread = std::thread::current();
        crate::log(&format!("gate {name}: waited {} ms (lane {})", waited.as_millis(), thread.name().unwrap_or("?")));
    }
}

fn run_inner(mut job: Job, send: &dyn Fn(JobResult)) {
    // the tone equalizer mask is a screen view: files, prints, thumbnails and comparison tiles never show it
    match &mut job {
        Job::Export { items, .. } => items.iter_mut().for_each(|(_, s, ..)| crate::tone_eq_ui::without_mask(s)),
        Job::Thumbnails { images, .. } => images.iter_mut().for_each(|(.., s)| crate::tone_eq_ui::without_mask(s)),
        Job::Variants { list, .. } => list.iter_mut().for_each(|(_, s)| crate::tone_eq_ui::without_mask(s)),
        Job::Contact { rows, .. } => rows.iter_mut().flat_map(|(_, r)| r.iter_mut()).for_each(|(_, s)| crate::tone_eq_ui::without_mask(s)),
        Job::FilmThumbs { settings, .. } => crate::tone_eq_ui::without_mask(settings),
        _ => {}
    }
    match job {
        Job::Open { index, path, settings, generation, current } => {
            // the image the user asked for (lane in front: visible); an older open still waiting gives way to a newer one
            let still_wanted = || current.load(Ordering::SeqCst) == generation;
            let _gate = match pools::gate::OPEN.acquire(pools::intent(), Some(OPEN_KEY)) {
                pools::gate::Acquire::Taken(g) => g,
                pools::gate::Acquire::Superseded if !still_wanted() => return, // the app has already left this image
                pools::gate::Acquire::Superseded => pools::gate::OPEN.lock(),
            };
            if !still_wanted() {
                return; // superseded even before it started
            }
            let _busy = Foreground::enter();
            match load(&path, &settings, || current.load(Ordering::SeqCst) == generation) {
                Ok(Some(loaded)) => send(JobResult::Opened { index, loaded, prefetch: false }),
                Ok(None) => {}
                Err(error) => send(JobResult::OpenFailed { index, error }),
            }
        }
        Job::Prefetch { index, path, settings, cancel } => {
            let _busy = Foreground::enter();
            let load_result = {
                // for the next moments (soon): never before an open, which has its own gate and the visible intent
                let Some(_gate) = pools::gate::PREFETCH.acquire(pools::Intent::Soon, Some(prefetch_key(&path))).taken() else {
                    send(JobResult::PrefetchFailed { index });
                    return;
                };
                if cancel.load(Ordering::SeqCst) {
                    // report back: the app otherwise keeps the image as "being preloaded" (and a click on it would wait forever)
                    send(JobResult::PrefetchFailed { index });
                    return;
                }
                load(&path, &settings, || !cancel.load(Ordering::SeqCst))
            };
            if !matches!(load_result, Ok(Some(_))) {
                send(JobResult::PrefetchFailed { index });
                return;
            }
            if let Ok(Some(mut loaded)) = load_result {
                // Develop fully right away without the lock (as on first display: initial values from Lightroom if there are no own
                // settings), so that a click on this image no longer brings waiting or a change of appearance.
                if let Some(doc) = loaded.previews.foreign.clone().filter(|_| !cancel.load(Ordering::SeqCst)) {
                    let render_settings = match (&loaded.lr_start, settings == Settings::default()) {
                        (Some(l), true) => l.clone(),
                        _ => settings.clone(),
                    };
                    let img = doc.render_preview(&render_settings);
                    let frame = develop::geometry::Frame::from_settings(&render_settings, loaded.full_size[0], loaded.full_size[1], loaded.cal.orientation);
                    let shown = crate::render_display::DisplayRender::build(img.to_rgb8(), img.width, img.height, &frame, false);
                    loaded.prerendered = Some((render_settings, Box::new(shown)));
                }
                send(JobResult::Opened { index, loaded, prefetch: true });
            }
        }
        Job::Prepare { index, session, settings, .. } => {
            let Ok(s) = session.lock() else { return };
            let previews = previews(&s, &settings);
            send(JobResult::Prepared { index, previews });
        }
        Job::Render { index, previews, cal, settings, before, full_size, live_thumb } => {
            let frame = develop::geometry::Frame::from_settings(&settings, full_size[0], full_size[1], cal.orientation);
            let display = |w: usize, h: usize, rgb: Vec<u8>| Box::new(crate::render_display::DisplayRender::build(rgb, w, h, &frame, live_thumb));
            // where the RAW is clipped: once per photo, in the background (raw_clip.rs)
            if previews.foreign.as_ref().is_some_and(|d| d.finished) {
                crate::raw_clip::shown_finished(&previews.path);
            } else if previews.foreign.is_some() {
                crate::raw_clip::ensure_mosaic(&previews.path);
            } else {
                crate::raw_clip::ensure_sigma(&previews.path, &previews.raw, &cal);
            }
            if let Some(doc) = &previews.foreign {
                let img = doc.render_preview(&settings);
                let graph = !before && crate::tone_eq_ui::graph_wanted();
                let hist_settings = graph.then(|| settings.clone());
                let rgb = rgb8_for(doc, &img);
                let band = (!before && crate::color_band::wanted()).then(|| (settings.clone(), rgb.clone()));
                send(JobResult::Rendered { index, settings, before, shown: display(img.width, img.height, rgb) });
                // colours before the colour mixer for its band (only when something before the mixer changed)
                if let Some((s, rgb)) = band {
                    crate::color_band::collect(index, &s, &rgb, |k| rgb8_for(doc, &doc.render_preview(k)));
                }
                // zone histogram of the tone equalizer graph: computed apart from the render (which may run on the GPU)
                if let Some(s) = hist_settings {
                    let (hist, map) = doc.zone_histogram(&s).unzip();
                    crate::tone_eq_ui::store_hist(index, hist, map.flatten());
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
            if !before && crate::tone_eq_ui::graph_wanted() {
                // zone histogram of the tone equalizer graph, collected while rendering (same mask and exposure)
                let (img, hist, map) = develop::tone_eq::collect_map(|| sigma_preview(&previews, &settings).render(&cal, &settings));
                crate::tone_eq_ui::store_hist(index, hist, map);
                let rgb = img.to_rgb8();
                let band = (!before && crate::color_band::wanted()).then(|| (settings.clone(), rgb.clone()));
                send(JobResult::Rendered { index, settings, before, shown: display(img.width, img.height, rgb) });
                if let Some((s, rgb)) = band {
                    sigma_band(index, &previews, &cal, &s, &rgb);
                }
                return;
            }
            let img = sigma_preview(&previews, &settings).render(&cal, &settings);
            let rgb = img.to_rgb8();
            // colours before the colour mixer for its band, after the result went out (only when something before
            // the mixer changed)
            let band = (!before && crate::color_band::wanted()).then(|| (settings.clone(), rgb.clone()));
            send(JobResult::Rendered { index, settings, before, shown: display(img.width, img.height, rgb) });
            if let Some((s, rgb)) = band {
                sigma_band(index, &previews, &cal, &s, &rgb);
            }
        }
        Job::RenderWideSigma { index, previews, cal, settings } => {
            // only the newest of a photo is computed; one waiting for the gate gives way to a newer one (no answer:
            // the app waits for nothing, the SDR view stays until the wide version arrives)
            let key = wide_key(&data(&previews.raw));
            let Some(_gate) = pools::gate::RENDER_WIDE.acquire(pools::intent(), Some(key)).taken() else { return };
            let t = std::time::Instant::now();
            match sigma_preview(&previews, &settings).render_wide(&cal, &settings) {
                Ok(Some(img)) => {
                    let rgba = crate::photo_display::rgba_from_encoded(&img.data);
                    let Some(tex) = crate::photo_display::PhotoTex::upload(img.width, img.height, &rgba, false, false) else { return };
                    crate::log(&format!("wide-gamut display {index}: Sigma preview {}×{} in {:.0} ms", img.width, img.height, t.elapsed().as_secs_f64() * 1000.0));
                    send(JobResult::Wide { index, settings, region: None, tex: Arc::new(tex) });
                }
                Ok(None) => {}
                Err(e) => eprintln!("wide-gamut display: {e}"),
            }
        }
        Job::RenderWide { index, doc, settings, region } => {
            let key = wide_key(&data(&doc));
            let Some(_gate) = pools::gate::RENDER_WIDE.acquire(pools::intent(), Some(key)).taken() else { return };
            let t = std::time::Instant::now();
            let outcome = match region {
                None => rawdev::color::render_preview_encoded(&doc, &settings),
                Some(r) => rawdev::color::render_region_encoded(&doc, &settings, r),
            };
            match outcome {
                Ok(Some(b)) => {
                    let rgba = crate::photo_display::rgba_for(Some(&doc), &b.rgb);
                    let Some(tex) = crate::photo_display::PhotoTex::upload(b.width, b.height, &rgba, region.is_some(), false) else { return };
                    crate::log(&format!("wide-gamut display {index}: preview {}×{} in {:.0} ms", b.width, b.height, t.elapsed().as_secs_f64() * 1000.0));
                    send(JobResult::Wide { index, settings, region, tex: Arc::new(tex) })
                }
                Ok(None) => {}
                Err(e) => eprintln!("wide-gamut display: {e}"),
            }
        }
        Job::ExportLut { settings,name,path } => {let result=develop::film::cube_lut(&settings,&name).and_then(|s|std::fs::write(path,s).map_err(|e|e.to_string()));send(JobResult::LutExported{result});}
        Job::ExportLookLut { doc,settings,name,path } => {let result=doc.look_cube(&settings,&name).and_then(|s|std::fs::write(path,s).map_err(|e|e.to_string()));send(JobResult::LutExported{result});}
        Job::ScanBounds { key,image,path,previews,cal,settings } => {
            let img=if let Some(doc)=previews.foreign {doc.render_preview(&settings)}else{
                let p=if let Some(p)=previews.spp.as_ref().filter(|_|Session::uses_spp(&settings)){p}else{&previews.developed};p.render(&cal,&settings)
            };
            send(JobResult::ScanBounds{key,image,path,bounds:Some(develop::film::scan_bounds(&img))});
        }
        Job::ToneCurve { settings,key } => send(JobResult::ToneCurve{key,data:develop::film::tone_curves(&settings)}),
        Job::FilmProbe { settings,key } => {
            let now=std::time::Instant::now();
            let scene=develop::film::light_points(1024,512);
            let image=develop::film::develop(&scene,&settings,develop::look::Geo::full(1024,512));
            send(JobResult::FilmProbe{key,image,seconds:now.elapsed().as_secs_f32()});
        }
        Job::PrepareFull { index, doc, settings, generation, current } => {
            // low priority: never while images are being opened or preloaded
            wait_for_foreground(std::time::Duration::from_secs(20));
            let live = || current.load(Ordering::SeqCst) == generation;
            if !live() {
                return;
            }
            let t = std::time::Instant::now();
            let probe = crate::perf_mode::Probe::start();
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
                crate::perf_mode::simulate_slow(probe.seconds());
                let xtrans = matches!(doc.info.sensor, raw::Sensor::XTrans);
                crate::perf_mode::record(crate::perf_mode::Work::RawFull { xtrans }, px as f64 / 1e6, probe.seconds(), gpu, None, probe.foreign_load());
            }
            crate::log(&format!("full resolution ahead {index}: {} in {:.0?}", if ok { "ready" } else { "failed" }, t.elapsed()));
        }
        Job::RenderHalf { index, foreign, settings, generation, current, edit } => {
            // shares the gate of the crops (one at a time, a newer one of the same photo supersedes a waiting one)
            let Some(_gate) = pools::gate::RENDER_REGION.acquire(pools::intent(), Some(region_key(&data(&foreign)))).taken() else {
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            };
            if current.load(Ordering::SeqCst) != generation {
                return;
            }
            if !edit.live() {
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            match foreign.render_half(&settings) {
                Ok(img) => {
                    let rgb = rgb8_for(&foreign, &img);
                    send(JobResult::HalfRendered { index, settings, width: img.width, height: img.height, rgb });
                }
                Err(e) => {
                    eprintln!("half resolution: {e}");
                    send(JobResult::RegionFailed { index, superseded: false });
                }
            }
        }
        Job::RenderRegion { index, session, foreign, settings, region, factor, generation, current, edit, part } => {
            // one crop at a time (shared with the hover previews), the visible photo first; a newer crop of the same
            // photo supersedes an older one still waiting (the view asks for the crop of the current position)
            let key = match (&foreign, &session) {
                (Some(d), _) => Some(region_key(&data(d))),
                (None, Some(s)) => Some(region_key(&data(s))),
                _ => None,
            };
            let Some(_gate) = pools::gate::RENDER_REGION.acquire(pools::intent(), key).taken() else {
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            };
            if current.load(Ordering::SeqCst) != generation {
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
                (Some(doc), _) if render_factor <= 1 => match doc.render_region_in(&settings, region, part) {
                    Ok(img) => (img, 1),
                    Err(e) => {eprintln!("crop: {e}");send(JobResult::RegionFailed { index, superseded: false });return;}
                },
                (Some(doc), _) => match doc.render_grain_region(&settings, region, render_factor) {
                    Ok(img) => (img, render_factor),
                    Err(e) => {eprintln!("grain loupe: {e}; full pixel view");match doc.render_region(&settings,region){Ok(img)=>(img,1),Err(e)=>{eprintln!("crop: {e}");send(JobResult::RegionFailed { index, superseded: false });return;}}}
                },
                (None, Some(session)) => {
                    // the Sigma base is shared: snapshot under the lock, rendering without it; the session itself
                    // (own pipeline, under the lock) only when the settings do not use the base or it is not there
                    let (cal, base) = {
                        let sess = timed_session_lock(session);
                        (sess.cal.clone(), sess.spp_for_region(&settings, region))
                    };
                    let shared = base.and_then(|b| match develop::session::grain_region_from_base(&cal, &b, &settings, region, render_factor) {
                        Ok(img) => Some((img, render_factor)),
                        Err(e) => develop::session::region_from_base(&cal, &b, &settings, region).map(|img| {
                            eprintln!("grain loupe: {e}; full pixel view");
                            (img, 1)
                        }),
                    });
                    match shared {
                        Some(r) => r,
                        None => {
                            let mut sess = timed_session_lock(session);
                            match sess.render_grain_region(&settings, region, render_factor) {
                                Ok(img) => (img, render_factor),
                                Err(e) => {
                                    eprintln!("grain loupe: {e}; full pixel view");
                                    (sess.render_region(&settings, region), 1)
                                }
                            }
                        }
                    }
                }
                _ => { send(JobResult::RegionFailed { index, superseded: false }); return }
            };
            if !edit.live() && !crate::sharp_hold::keep_outdated_crop(crate::sharp_hold::enabled(), factor) {
                // outdated while computing: neither converted nor shown (unless the view holds its newest sharp crop)
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                send(JobResult::RegionFailed { index, superseded: true });
                return;
            }
            let region = [region[0], region[1], img.width/actual_factor, img.height/actual_factor];
            let rgb = match &foreign {
                Some(d) => rgb8_for(d, &img),
                None => img.to_rgb8(),
            };
            send(JobResult::RegionRendered { index, settings, region, factor, width: img.width, height: img.height, rgb });
        }
        Job::RenderFull { index, session, foreign, settings, generation, current, edit } => {
            // one at a time, the visible photo first, never superseded (zoom and pan send no new whole image); a
            // settings change makes it outdated (`edit`), it is then dropped before or after computing; crops
            // (RenderRegion) have their own gate and do not wait behind it
            let live = || current.load(Ordering::SeqCst) == generation && edit.live();
            let outdated = |settings: Settings| {
                EDIT_DROPPED.fetch_add(1, Ordering::SeqCst);
                JobResult::FullFailed { index, settings, outdated: true, sent: edit.sent(generation) }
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
            let t = std::time::Instant::now();
            let origin = match (&foreign, &session) {
                (Some(d), _) => data(d),
                (None, Some(s)) => data(s),
                _ => {
                    send(JobResult::FullFailed { index, settings, outdated: false, sent: edit.sent(generation) });
                    return;
                }
            };
            let img = match (&foreign, &session) {
                (Some(doc), _) => match doc.render_full(&settings) {
                    Ok(img) => img,
                    Err(e) => {
                        eprintln!("full resolution: {e}");
                        send(JobResult::FullFailed { index, settings, outdated: false, sent: edit.sent(generation) });
                        return;
                    }
                },
                (None, Some(session)) => {
                    // from the shared Sigma base without the session lock; otherwise (own pipeline or base still
                    // missing: the export path computes it) under the lock as before
                    let (cal, base) = {
                        let sess = timed_session_lock(session);
                        (sess.cal.clone(), sess.spp_snapshot())
                    };
                    if !live() {
                        send(outdated(settings));
                        return;
                    }
                    match base.and_then(|b| develop::session::full_from_base(&cal, &b, &settings)) {
                        Some(img) => img,
                        None => {
                            let mut sess = timed_session_lock(session);
                            if !live() {
                                send(outdated(settings));
                                return;
                            }
                            sess.render_full(&settings)
                        }
                    }
                }
                _ => unreachable!("origin checked above"),
            };
            if !live() {
                send(outdated(settings));
                return;
            }
            note_full_rendered(&origin, generation, &settings);
            let seconds = t.elapsed().as_secs_f32();
            let half = half_size(&img);
            let rgb = match &foreign {
                Some(d) => rgb8_for(d, &img),
                None => img.to_rgb8(),
            };
            send(JobResult::FullRendered { index, settings, width: img.width, height: img.height, rgb, half, seconds });
        }
        Job::RenderDetailWide { index, session, foreign, settings, region, generation, current, edit, part } => {
            render_detail_wide(index, session, foreign, settings, region, generation, current, edit, part, send);
        }
        Job::SppInstall { index, session, mode, counts, seconds } => {
            let preview = install_spp_with_preview(&session, mode.clone(), counts);
            send(JobResult::SppReady { index, mode, preview: Arc::new(preview), seconds, prefetch: false });
        }
        Job::Spp { index, path, session: Some(session), mode, cancel, only: Some(rect), .. } => {
            // a part of the base for a crop (weak computers): only its tiles, on the processor; kept in the session
            let t = std::time::Instant::now();
            let gate = pools::gate::SPP_BASE.lock();
            if cancel.load(Ordering::SeqCst) {
                drop(gate);
                send(JobResult::SppWindow { index, mode, rect: None, seconds: 0.0 });
                return;
            }
            crate::work_step::stage_here(crate::tr("Rauschminderung (Prozessor)"));
            let result = spp_pool().install(|| develop::spp::window_key(&path, &mode, rect, &cancel));
            drop(gate);
            match result {
                Ok((counts, at)) if !cancel.load(Ordering::SeqCst) => {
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
        Job::Spp { index, path, session, mode, cancel, prefetch, .. } => {
            let t = std::time::Instant::now();
            // Own, smaller thread pool: the fast preview, opened in parallel,
            // keeps enough cores.
            // Only one base at a time: with fast browsing several full computations
            // (≈ 1 GB each) otherwise pile up – superseded ones abort immediately after waiting. The base of the
            // visible photo goes before one computed ahead (intent of the lane: front = visible, ahead = soon).
            // Test hook (only with GRAINEO_DATA_DIR): GRAINEO_TEST_BASE_DELAY_MS simulates a slow exact base (screenshots
            // of the time before it arrives, see `preview_hold.rs`)
            if let Some(ms) = crate::env::var_os("GRAINEO_DATA_DIR").and_then(|_| crate::env::var("GRAINEO_TEST_BASE_DELAY_MS").ok()).and_then(|v| v.parse::<u64>().ok()) {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let gate = pools::gate::SPP_BASE.lock();
            if cancel.load(Ordering::SeqCst) {
                drop(gate);
                if prefetch {
                    send(JobResult::SppFailed { index, error: "abgebrochen".into(), prefetch });
                }
                return;
            }
            // the way of the key decides where the base computes (Quattro/Classic: full chain; Merrill: the card only on
            // the fast way)
            let gpu = if mode.prepared { develop::quattro_hi::gpu::Exec::for_engine(mode.engine).uses_card() } else { mode.engine == develop::SppEngine::Fast && pools::gpu_allowed() };
            crate::work_step::stage_here(if gpu { crate::tr("Rauschminderung (Grafikkarte)") } else { crate::tr("Rauschminderung (Prozessor)") });
            // computing time without the wait at the gate, for the operating mode's self-measurement (`perf_mode`)
            let probe = crate::perf_mode::Probe::start();
            let (result, hit, kept) = spp_pool().install(|| {
                (develop::diskcache::working_key(&path, &mode, &cancel), develop::diskcache::last_was_hit(), develop::spp::last_was_kept())
            });
            if !hit && result.is_ok() {
                crate::perf_mode::simulate_slow(probe.seconds());
            }
            drop(gate);
            // black and white bases are cheap and not comparable; cancelled ones end with an error
            if let (Ok(counts), false, false) = (&result, mode.mono, cancel.load(Ordering::SeqCst)) {
                let mp = (counts.width * counts.height) as f64 / 1e6;
                let skip = if hit {
                    Some("cache hit")
                } else if kept && !mode.prepared {
                    // Merrill from the kept preparation: only the noise reduction, not the whole base
                    Some("preparation kept")
                } else if mode.ai > 0 {
                    // the neural denoising is no measure of the Foveon pipeline's speed
                    Some("with AI denoise")
                } else if mode.prepared {
                    // Quattro: the preparation is shared with opening (running in parallel or done before), so the
                    // time of this job varies between 0.7 and 2.7 s on the reference computer – not comparable
                    Some("Quattro, preparation shared with opening")
                } else {
                    None
                };
                crate::perf_mode::record(crate::perf_mode::Work::SigmaBase { quattro: mode.prepared }, mp, probe.seconds(), gpu, skip, probe.foreign_load());
            }
            crate::work_step::stage_here(crate::tr("Vorschau erzeugen"));
            match result {
                Ok(counts) => {
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    let Some(session) = session else {
                        send(JobResult::SppCounts { index, mode, counts, seconds: t.elapsed().as_secs_f32() });
                        return;
                    };
                    let t_base = t.elapsed();
                    let preview = install_spp_with_preview(&session, mode.clone(), counts);
                    if crate::env::var_os("GRAINEO_LOG").is_some() {
                        eprintln!("spp {index}: base {:.0?}, preview {:.0?}", t_base, t.elapsed() - t_base);
                    }
                    send(JobResult::SppReady { index, mode, preview: Arc::new(preview), seconds: t.elapsed().as_secs_f32(), prefetch });
                }
                Err(_) if cancel.load(Ordering::SeqCst) && !prefetch => {}
                Err(error) => send(JobResult::SppFailed { index, error, prefetch }),
            }
        }
        Job::CameraJpeg { index, path, pair_raw } => {
            // the camera JPEG of a pair: the other version is its RAW, as the library's preview shows it (upright),
            // turned back like the RAW's own reference below
            if let Some((raw, key)) = pair_raw {
                let cache = library::preview::Cache::standard();
                let level = cache.levels_of(key).into_iter().max();
                if let Some(img) = level.and_then(|l| cache.read(key, l)) {
                    let q = raw::RawFile::open(&raw).map(|f| crate::raw_app::layout(f.info.orientation)).unwrap_or(0);
                    let (w, h) = (img.width() as usize, img.height() as usize);
                    let (width, height, rgb) = rotate_rgb(w, h, img.into_raw(), (4 - q) % 4);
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
                let fmt = library::format_from_extension(&path.to_string_lossy()).unwrap_or("DNG");
                let q = raw::RawFile::open(&path).map(|f| crate::raw_app::layout(f.info.orientation)).unwrap_or(0);
                if let Ok((img, _)) = library::preview::load(&path, fmt, PREVIEW_EDGE as u32) {
                    let (w, h) = (img.width() as usize, img.height() as usize);
                    let (width, height, rgb) = rotate_rgb(w, h, img.into_raw(), (4 - q) % 4);
                    send(JobResult::CameraJpeg { index, width, height, rgb });
                }
                return;
            }
            if let Some((width, height, rgb)) = embedded_rgb(&path, true, PREVIEW_EDGE as u32) {
                send(JobResult::CameraJpeg { index, width, height, rgb });
            }
        }
        Job::Stats { index, session, rect } => {
            // the raw data and calibration are shared: the session is locked only to clone the handles
            let (raw, cal) = {
                let sess = session.lock().unwrap_or_else(|e| e.into_inner());
                (sess.raw_shared(), sess.cal.clone())
            };
            let stats = develop::analysis::region_stats(&raw, &cal, rect);
            send(JobResult::Stats { index, rect, stats });
        }
        Job::ExportLayers { session, dir, flat_field } => {
            let (raw, cal, path) = {
                let sess = session.lock().unwrap_or_else(|e| e.into_inner());
                (sess.raw_shared(), sess.cal.clone(), sess.path.clone())
            };
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let result = std::fs::create_dir_all(&dir)
                .and_then(|_| develop::analysis::export_layers(&raw, &cal, &dir, &stem, flat_field))
                .map(|_| dir)
                .map_err(|e| e.to_string());
            send(JobResult::LayersExported { result });
        }
        Job::HoverRender { index, previews, cal, settings, supersede } => {
            // A hover preview is a crop-class computation (2.8 MP): it takes the crops' gate, one at a time, so that a
            // storm of hovers slows no crop. With `supersede` only the newest hover of the photo computes: an older one
            // still waiting answers `HoverSuperseded` (whoever waited for it forgets the request).
            let key = supersede.then(|| hover_key(&previews.foreign.as_ref().map_or_else(|| data(&previews.raw), data)));
            let Some(_gate) = pools::gate::RENDER_REGION.acquire(pools::intent(), key).taken() else {
                send(JobResult::HoverSuperseded { index, settings });
                return;
            };
            if let Some(doc) = &previews.foreign {
                let img = doc.render_preview(&settings);
                send(JobResult::HoverRendered { index, settings, width: img.width, height: img.height, rgb: img.to_rgb8() });
                return;
            }
            let img = developed_preview(&previews, &settings).render(&cal, &settings);
            send(JobResult::HoverRendered { index, settings, width: img.width, height: img.height, rgb: img.to_rgb8() });
        }
        Job::FilmThumbs { index, previews, cal, settings, key, modes, valid, background } => {
            crate::film_previews::compute(index, &previews, &cal, &settings, key, &modes, &valid, background, send);
        }
        Job::Variants { index, previews, cal, list, key } => {
            let mut images = Vec::new();
            let mut cache = StageCache::default();
            for (name, s) in list {
                let r = render_cached(&mut cache, &previews, &cal, &s, 220, false);
                let (w, h, rgb) = shrink_staged(&r, 220);
                images.push(upright(name, w, h, rgb, r.orientation));
            }
            send(JobResult::Variants { index, key, images });
        }
        Job::Contact { index, previews, cal, rows, key, target } => {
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
        Job::Thumbnails { images, key, valid, large } => {
            for (image, file, path, s) in images {
                let is_current = || valid.load(Ordering::SeqCst) == key;
                if !is_current() {
                    return;
                }
                match load(&path, &s, is_current) {
                    // a merged photo that is not computed yet (its reference frame stands in): no picture – the grid
                    // preview of a merged photo is never made from a single exposure
                    Ok(Some(l)) if l.previews.foreign.as_ref().is_some_and(|d| d.stands_in()) => send(JobResult::Thumbnail { image, file, rgb: (0, 0, Vec::new()) }),
                    Ok(Some(mut l)) => {
                        exact_base_if_rough(&mut l, &s);
                        // the base failed: no tile from the rough fast preview, the old one stays
                        if !crate::preview_hold::render_keepable(&l, &s) {
                            crate::log(&format!("preview after multi-edit {}: no exact base, the tile stays as it is", path.display()));
                            send(JobResult::Thumbnail { image, file, rgb: (0, 0, Vec::new()) });
                            continue;
                        }
                        let edge = library::preview::small() as usize;
                        let r = render_cached(&mut StageCache::default(), &l.previews, &l.cal, &s, edge, true);
                        let img = develop::geometry::apply(r.img, &s, r.orientation);
                        let rgb = shrink_to_target(&img, r.ratio, edge);
                        THUMBS_RENDERED.fetch_add(1, Ordering::Relaxed);
                        send(JobResult::Thumbnail { image, file, rgb });
                        if large {
                            crate::large_preview::schedule(file, &path, &s, crate::browse::settings_fp(&s), || false);
                        }
                    }
                    // no picture: still reported, so the next part of the previews follows
                    Ok(None) => send(JobResult::Thumbnail { image, file, rgb: (0, 0, Vec::new()) }),
                    Err(e) => {
                        crate::log(&format!("preview after multi-edit {}: {e}", path.display()));
                        send(JobResult::Thumbnail { image, file, rgb: (0, 0, Vec::new()) });
                    }
                }
            }
        }
        Job::SceneDistribution { index, previews, cal, settings, key } => {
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
            let camf = x3f::X3fFile::open(&path).and_then(|f| f.camf()).map(Arc::new).map_err(|e| e.to_string());
            send(JobResult::Camf { index, camf });
        }
        Job::ExportOriginal { items, dir, sidecars, names } => {
            let total = items.len();
            let db = library::db::Db::standard().ok();
            let mut errors = 0;
            let mut skipped = 0;
            for (i, (path, image, pair)) in items.into_iter().enumerate() {
                if EXPORT_CANCEL.load(Ordering::SeqCst) {
                    send(JobResult::ExportProgress { done: total, total, message: crate::trf!("abgebrochen nach {i} von {total}", i = i, total = total), failed: None });
                    return;
                }
                let file = db.as_ref().and_then(|d| d.file_of(image));
                // Apple Photos: the original (from iCloud if necessary), named as in Apple Photos (IMG_1234)
                let photo = if library::apple_photos::in_photos_library(&path) {
                    let name = file.and_then(crate::apple_photos_ui::original_name);
                    crate::apple_photos_ui::original(&path).map(|p| {
                        let mut s = library::original_export::Source::of(&p, file);
                        if let Some(n) = name {
                            let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                            let stem = std::path::Path::new(&n).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(n);
                            s.name = if ext.is_empty() { stem } else { format!("{stem}.{ext}") };
                        }
                        s
                    })
                } else {
                    Ok(library::original_export::Source::of(&path, file))
                };
                let pair = pair.and_then(|j| {
                    let d = db.as_ref()?;
                    let f = d.file_of(j)?;
                    Some(library::original_export::Source::of(&d.file_path(f)?, Some(f)))
                });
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
                    Ok(p) if target_dir.is_absolute() && names.get(i).is_some_and(|r| r.is_absolute()) => library::write_target::check(&target_dir).map(|_| p),
                    other => other,
                };
                if names.collision == crate::export_names::Collision::Skip {
                    if let Ok(p) = &photo {
                        if std::fs::symlink_metadata(target_dir.join(&p.name)).is_ok() {
                            skipped += 1;
                            let done = i + 1;
                            let message = if done == total { finished_message(total, skipped, &dir) } else { crate::trf!("{a} übersprungen: gibt es schon", a = p.name) };
                            send(JobResult::ExportProgress { done, total, message, failed: None });
                            continue;
                        }
                    }
                }
                let result = photo.and_then(|p| library::original_export::export(db.as_ref(), &p, pair.as_ref(), &target_dir, sidecars));
                let stem = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let (message, failed) = match result {
                    Ok(w) => {
                        take_in_library(db.as_ref(), w.first(), image);
                        (crate::trf!("{a} gespeichert", a = w.first().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy()), None)
                    }
                    Err(e) => {
                        errors += 1;
                        (crate::trf!("Fehler bei {stem}: {e}", stem = stem, e = crate::menu::i18n::tr_msg(&e)), Some(path.clone()))
                    }
                };
                let done = i + 1;
                let message = if done == total && errors == 0 { finished_message(total, skipped, &dir) } else { message };
                send(JobResult::ExportProgress { done, total, message, failed });
            }
            if total == 0 {
                send(JobResult::ExportProgress { done: 0, total: 0, message: String::new(), failed: None });
            }
        }
        Job::Export { items, format, engine, dir, gain_map, allow_missing_profiles, as_print, color_space, options, names } => {
            let total = items.len();
            // never into an Apple Photos library or another program's package
            if let Err(e) = library::write_target::check(&dir) {
                send(JobResult::ExportProgress { done: total, total, message: crate::menu::i18n::tr_msg(&e).into_owned(), failed: Some(PathBuf::new()) });
                return;
            }
            if let Err(e) = std::fs::create_dir_all(&dir) {
                send(JobResult::ExportProgress { done: total, total, message: crate::trf!("Zielordner: {e}", e = e), failed: Some(PathBuf::new()) });
                return;
            }
            let mut errors = 0;
            let mut skipped = 0;
            let db = library::db::Db::standard().ok();
            // "Dateigröße begrenzen" (lossy formats only): the limit in bytes, the metadata size measured on the previous
            // photo, and how many photos stayed above the limit (`export_size_limit`)
            let size_limit = options.file_size_limit.for_format(format);
            let mut meta_overhead: Option<u64> = None;
            let mut over_limit = 0usize;
            // where each photo was computed and how long it took (`timings.log`, note in the closing message)
            let mut diagnosis = crate::export_diagnosis::Batch::default();
            for (i, (path, settings, image, meta)) in items.into_iter().enumerate() {
                if EXPORT_CANCEL.load(Ordering::SeqCst) {
                    diagnosis.log_summary();
                    send(JobResult::ExportProgress { done: total, total, message: crate::trf!("abgebrochen nach {i} von {total}", i = i, total = total), failed: None });
                    return;
                }
                let source = path.clone();
                let OutputSource { path, stem, settings: s } = match output_source(&path, settings, image, db.as_ref(), as_print, allow_missing_profiles) {
                    Ok(o) => o,
                    Err(message) => {
                        errors += 1;
                        send(JobResult::ExportProgress { done: i + 1, total, message, failed: Some(source.clone()) });
                        continue;
                    }
                };
                let ending = format!("{}.{}", format.name_suffix(), format.extension());
                let out = match names.get(i) {
                    // the planned name (pattern, subfolder)
                    Some(rel) => {
                        let mut p = dir.join(rel).into_os_string();
                        p.push(&ending);
                        PathBuf::from(p)
                    }
                    None => dir.join(format!("{stem}{}{ending}", if s.monochrome { "_mono" } else { "" })),
                };
                // "next to the original" plans absolute names: each folder is checked like the export folder
                if let Some(Err(e)) = names.get(i).filter(|r| r.is_absolute()).and_then(|_| out.parent()).map(library::write_target::check) {
                    errors += 1;
                    send(JobResult::ExportProgress { done: i + 1, total, message: crate::menu::i18n::tr_msg(&e).into_owned(), failed: Some(source.clone()) });
                    continue;
                }
                if let Some(parent) = out.parent().filter(|p| *p != dir.as_path()) {
                    if let Err(e) = std::fs::create_dir_all(parent) {
                        errors += 1;
                        send(JobResult::ExportProgress { done: i + 1, total, message: crate::trf!("Zielordner: {e}", e = e), failed: Some(source.clone()) });
                        continue;
                    }
                }
                // the path of a merged photo without a file (HDR, shown as "<name>-HDR") is never an export target: a
                // file there would be taken for the photo itself. It counts as taken and is never replaced.
                let virtual_photo = |p: &std::path::Path| library::merge::is_virtual_path(p);
                let reserved = virtual_photo(&out);
                let taken = reserved || std::fs::symlink_metadata(&out).is_ok();
                if taken && names.collision == crate::export_names::Collision::Skip {
                    skipped += 1;
                    let done = i + 1;
                    if done == total {
                        diagnosis.log_summary();
                    }
                    let message = if done == total && errors == 0 { finished_message(total, skipped, &dir) + &diagnosis.note() } else { crate::trf!("{a} übersprungen: gibt es schon", a = out.file_name().unwrap_or_default().to_string_lossy()) };
                    send(JobResult::ExportProgress { done, total, message, failed: None });
                    continue;
                }
                // "Overwrite" (asked before the export): the existing file is replaced once the new one is finished –
                // never the original of this photo itself (JPEG/TIFF exported into its own folder).
                let replace = taken && !reserved && names.collision == crate::export_names::Collision::Overwrite && !same_file(&out, &path) && !same_file(&out, &source) && library::export_link::may_replace(db.as_ref(), &out, image);
                // Existing files do not belong to the export job: in particular, for JPEG/TIFF in the original folder
                // the destination can be the original itself. Instead of overwriting, the new file
                // gets a free name ("Name-2.jpg").
                let out = match if replace { Ok(out) } else { free_target_name_where(&out, &virtual_photo) } {
                    Ok(p) => p,
                    Err(reason) => {
                        errors += 1;
                        send(JobResult::ExportProgress { done: i + 1, total, message: crate::trf!("Fehler bei {stem}: {reason}", stem = stem, reason = reason), failed: Some(source.clone()) });
                        continue;
                    }
                };
                // HDR gain map: gets the same geometry as the image (rotation, crop, fine angle,
                // perspective); `hdr_geo` = image crop of the export if the original has a map
                // Writing goes to a side file next to the destination; only the finished file (with metadata and
                // gain map) gets the destination name, without overwriting anything. An abort leaves no half-written file.
                let target_name = out;
                let out = match library::files::side_path(&target_name) {
                    Ok(p) => p,
                    Err(e) => {
                        errors += 1;
                        send(JobResult::ExportProgress { done: i + 1, total, message: crate::trf!("Fehler bei {stem}: {e}", stem = stem, e = e), failed: Some(source.clone()) });
                        continue;
                    }
                };
                // HDR (gain map): the photo has HDR on (`hdr_on`); for a JPEG in sRGB/Display P3 without border and with
                // the export option on, the scene luminance of the exported framing is kept for the map (`hdr_scene`)
                let mut hdr_on = false;
                let mut hdr_scene: Option<(rawdev::export::HdrPlan, f32)> = None;
                // the export's SDR luminance for the gain map (no second decoding of the written JPEG), and HDR on for a
                // photo without HDR data of its own (no map then, whatever the switch says)
                let mut export_sdr: Option<rawdev::export::SdrLuminance> = None;
                let mut no_hdr_data = false;
                // shooting data as the RAW decoder reads it (complements the original's metadata, see write_export_metadata)
                let mut decoder_shot: Option<library::export_meta::Shot> = None;
                // Output color space only applies to finished images (JPEG/TIFF); sRGB takes the existing, unchanged path
                let color_space = if format.is_finished_image() { color_space } else { graineo_color::Space::Srgb };
                // (no gain map with a size limit: it would not fit into the limit's search)
                let hdr_possible = gain_map && size_limit.is_none() && matches!(format, Format::Jpeg { .. }) && matches!(color_space, graineo_color::Space::Srgb | graineo_color::Space::DisplayP3) && develop::film::border_fractions(&s.film).is_none();
                let t_export = std::time::Instant::now();
                let mut photo = crate::export_diagnosis::Photo::start(i + 1, total, &source, format, s.output_size.as_ref());
                let metadata_on = options.metadata != develop::export::Metadata::None;
                let mut limited: Option<crate::export_size_limit::Outcome> = None;
                let result = if crate::image_kind::of(&path) != crate::image_kind::ImageKind::Foveon {
                    // (a merged photo not computed yet is merged first: never its stand-in)
                    rawdev::RawDoc::open_for_output(&path, &s, &|| true)
                        .and_then(|d| d.ok_or_else(|| "abgebrochen".to_string()))
                        .and_then(|mut doc| {
                            // oriented as on opening (also rotated by hand in Lightroom): crop and rotation refer to it
                            rawdev::lightroom::apply_orientation(&mut doc);
                            photo.open = Some(photo.elapsed());
                            photo.family = crate::timing_log::raw_family(&doc);
                            photo.megapixels = Some((doc.info.width * doc.info.height) as f64 / 1e6);
                            decoder_shot = Some(rawdev::export::shot(&doc.info)).filter(|s| !s.is_empty());
                            if let Some(limit) = size_limit {
                                let base = crate::export_size_limit::render_raw(&doc, &s, color_space)?;
                                let shot = decoder_shot.clone();
                                let mut add = |p: &std::path::Path| write_export_metadata(p, &path, image, &meta, &options, shot.clone());
                                limited = Some(crate::export_size_limit::write(&base, &s, format, color_space, limit, &out, metadata_on, &mut meta_overhead, &mut add)?);
                            } else {
                                export_sdr = rawdev::export::export_color_sdr(&doc, &s, format, &out, color_space, &options)?;
                            }
                            photo.develop_encode = photo.open.map(|o| photo.elapsed().saturating_sub(o));
                            let t_hdr = std::time::Instant::now();
                            let headroom = s.hdr.effective(rawdev::export::hdr_auto(&doc), s.film.is_active());
                            hdr_on = headroom.is_some();
                            // a finished image without HDR data (no gain map, nothing above white) gets no map, also
                            // with HDR switched on by hand: it would only stretch highlights the file already clipped
                            no_hdr_data = hdr_on && !rawdev::export::hdr_source(&doc);
                            if let (Some(h), true) = (headroom, hdr_possible && !no_hdr_data) {
                                match rawdev::export::hdr_plan(&doc, &s) {
                                    Ok(plan) => hdr_scene = Some((plan, h)),
                                    Err(e) => eprintln!("export {}: HDR scene: {e}", out.display()),
                                }
                            }
                            photo.gain_map += t_hdr.elapsed();
                            Ok(())
                        })
                        .map(|_| true)
                } else {
                    Session::open_for(&path, &s).map_err(|e| e.to_string()).and_then(|mut sess| {
                        photo.open = Some(photo.elapsed());
                        photo.family = if sess.cal.is_quattro() { "Quattro" } else if sess.cal.is_classic() { "Classic" } else { "Merrill" }.into();
                        let [w, h] = sess.cal.full_size();
                        photo.megapixels = Some((w * h) as f64 / 1e6);
                        // 2×: checked with the size actually written, crop and border included
                        // (`develop::export::finish_output`, message `upscale::TOO_LARGE`)
                        let spp = if let Some(limit) = size_limit {
                            let (base, spp) = crate::export_size_limit::render_sigma(&mut sess, &s, engine, color_space)?;
                            let mut add = |p: &std::path::Path| write_export_metadata(p, &path, image, &meta, &options, None);
                            limited = Some(crate::export_size_limit::write(&base, &s, format, color_space, limit, &out, metadata_on, &mut meta_overhead, &mut add)?);
                            spp
                        } else {
                            develop::export::color::export(&mut sess, &s, format, engine, &out, color_space, &options).map_err(|e| e.to_string())?
                        };
                        photo.develop_encode = photo.open.map(|o| photo.elapsed().saturating_sub(o));
                        let t_hdr = std::time::Instant::now();
                        // Foveon: the scene-linear stage of the same development; the Sigma image itself is untouched
                        let headroom = s.hdr.effective(develop::HdrOutput::default_on(), s.film.is_active());
                        hdr_on = headroom.is_some();
                        if let (Some(h), true) = (headroom, hdr_possible) {
                            match sess.render_full_scene(&s, engine == Engine::Spp) {
                                Ok(scene) => {
                                    let scene = develop::geometry::apply_f32(scene, &s, sess.cal.orientation);
                                    hdr_scene = Some((rawdev::export::HdrPlan::Scene((rawdev::export::luminance(&scene.data), scene.width, scene.height)), h));
                                }
                                Err(e) => eprintln!("export {}: HDR scene: {e}", out.display()),
                            }
                        }
                        photo.gain_map += t_hdr.elapsed();
                        Ok(spp)
                    })
                };
                // Metadata (shooting data of the original, copyright; personal fields as chosen) without recompressing
                let t_meta = std::time::Instant::now();
                let (meta_report, meta_note) = match (&result, format) {
                    // the limited export wrote them already (they count towards the size)
                    (Ok(_), _) if limited.is_some() => limited.as_mut().map(|l| std::mem::take(&mut l.meta)).unwrap_or_default(),
                    (Ok(_), Format::Jpeg { .. } | Format::Jxl { .. } | Format::Webp { .. } | Format::Tiff16 | Format::Png16) => write_export_metadata(&out, &path, image, &meta, &options, decoder_shot.take()),
                    _ => (String::new(), String::new()),
                };
                photo.metadata = t_meta.elapsed();
                if crate::env::var_os("GRAINEO_LOG").is_some() && !meta_report.is_empty() {
                    eprintln!("export {}: metadata {meta_report}", out.display());
                }
                // HDR gain map last: it only appends to the finished file, the SDR image stays byte for byte
                let t_map = std::time::Instant::now();
                let hdr_note = match (&result, format, hdr_scene.take()) {
                    (Ok(_), _, Some((plan, headroom))) => match rawdev::export::write_gain_map_with(&out, &plan, headroom, export_sdr.take()) {
                        Ok(Some(w)) => {
                            if crate::env::var_os("GRAINEO_LOG").is_some() {
                                eprintln!("export {}: gain map {}×{}, max {:.2} EV, {} bytes, total {:.0?}", out.display(), w.w, w.h, w.max, w.bytes, t_export.elapsed());
                            }
                            crate::tr(" · mit HDR-Gain-Map")
                        }
                        Ok(None) => crate::tr(" · HDR: nichts heller als Weiß"),
                        Err(e) => {
                            eprintln!("export {}: gain map: {e}", out.display());
                            crate::tr(" · HDR-Gain-Map nicht geschrieben")
                        }
                    },
                    (Ok(_), Format::Jpeg { .. }, None) if hdr_on && !gain_map => crate::tr(" · ohne HDR-Gain-Map (Option aus)"),
                    (Ok(_), Format::Jpeg { .. }, None) if no_hdr_data && hdr_possible => crate::tr(" · HDR: nichts heller als Weiß"),
                    (Ok(_), Format::Jpeg { .. }, None) if hdr_on && size_limit.is_some() => crate::tr(" · ohne HDR-Gain-Map (Dateigröße begrenzt)"),
                    (Ok(_), Format::Jpeg { .. }, None) if hdr_on && !hdr_possible => crate::tr(" · HDR nur bei sRGB oder Display P3 ohne Rand"),
                    (Ok(_), Format::Tiff16, None) if hdr_on => crate::tr(" · TIFF ohne HDR-Gain-Map"),
                    (Ok(_), Format::Jxl { .. }, None) if hdr_on => crate::tr(" · JPEG XL ohne HDR-Gain-Map"),
                    (Ok(_), Format::Webp { .. }, None) if hdr_on => crate::tr(" · WebP ohne HDR-Gain-Map"),
                    _ => "",
                };
                photo.gain_map += t_map.elapsed();
                // Move the finished side file to the destination name. If the name has been taken in the meantime,
                // the next free one is used.
                let t_publish = std::time::Instant::now();
                let result = result.and_then(|spp| if replace { replace_with_side_file(&out, &target_name, &trash_one) } else { publish_side_file(&out, &target_name) }.map(|p| (spp, p)));
                // Quattro sensor layers: the full-resolution top layer is a second file next to the first
                let companion = |p: &std::path::Path| p.with_file_name(format!("{}_top.tif", p.file_stem().unwrap_or_default().to_string_lossy()));
                let side_top = companion(&out);
                if side_top.exists() {
                    match &result {
                        Ok((_, published)) => {
                            let _ = publish_side_file(&side_top, &companion(published));
                        }
                        Err(_) => {
                            let _ = library::files::remove_file(&side_top);
                        }
                    }
                }
                if result.is_err() {
                    let _ = library::files::remove_file(&out);
                }
                photo.publish = t_publish.elapsed();
                let written = result.as_ref().ok().and_then(|(_, t)| std::fs::metadata(t).ok()).map(|m| m.len());
                photo.finish(result.is_ok(), written, &mut diagnosis);
                if let Ok((_, target)) = &result {
                    take_in_library(db.as_ref(), Some(target), image);
                }
                // the size reached (or not) by the limit
                let limit_note = limited.as_ref().map(|l| format!(" · {}", l.summary())).unwrap_or_default();
                if result.is_ok() && limited.as_ref().is_some_and(|l| !l.fits()) {
                    over_limit += 1;
                }
                let (message, failed) = match result {
                    Ok((spp, target)) => (
                        format!(
                            "{}{}{limit_note}{hdr_note}{meta_note}",
                            crate::trf!("{a} gespeichert", a = target.file_name().unwrap_or_default().to_string_lossy()),
                            if engine == Engine::Spp && !spp { crate::tr(" (eigene Pipeline: Regler/Monochrom aktiv)") } else { "" }
                        ),
                        None,
                    ),
                    Err(e) => {
                        errors += 1;
                        (crate::trf!("Fehler bei {stem}: {e}", stem = stem, e = crate::menu::i18n::tr_msg(&e)), Some(source.clone()))
                    }
                };
                let done = i + 1;
                if done == total {
                    diagnosis.log_summary();
                }
                let message = if done == total && errors == 0 {
                    // one photo: its size and quality stay in the closing message; a batch names those above the limit
                    let tail = if total == 1 {
                        limit_note
                    } else if over_limit > 0 {
                        crate::trf!(" · {a} über der Größengrenze", a = over_limit)
                    } else {
                        String::new()
                    };
                    finished_message(total, skipped, &dir) + &tail + &diagnosis.note()
                } else if done == total {
                    message + &diagnosis.note()
                } else {
                    message
                };
                send(JobResult::ExportProgress { done, total, message, failed });
            }
        }
    }
}

/// An export written into a folder of the library joins it, stacked with its original (`library::export_link`);
/// outside the library nothing happens. A failure only costs the stacking (the sync still finds the file).
fn take_in_library(db: Option<&library::db::Db>, written: Option<&PathBuf>, image: i64) {
    let (Some(db), Some(p)) = (db, written) else { return };
    if image <= 0 || library::backup_view::active().is_some() {
        return;
    }
    if let Err(e) = library::not_in_catalog::with_retry(|| library::export_link::take_in(db, p, image)) {
        eprintln!("export {}: not stacked with its original: {e}", p.display());
    }
}

/// Closing message of an export without errors.
fn finished_message(total: usize, skipped: usize, dir: &std::path::Path) -> String {
    if skipped == 0 {
        crate::trf!("fertig – {total} Foto(s) in {a}", total = total, a = dir.display())
    } else {
        crate::trf!("fertig – {n} gespeichert, {b} übersprungen (gibt es schon) in {a}", n = total - skipped, b = skipped, a = dir.display())
    }
}

/// Do two paths name the same file (also through links or a different spelling)?
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// The existing file `target` goes to the trash (system trash, on network drives the drive's own trash folder).
fn trash_one(target: &std::path::Path) -> Result<(), String> {
    let local = |files: &[PathBuf]| trash::delete_all(files).map_err(|e| e.to_string());
    let db = library::db::Db::standard().ok();
    let root_of = |p: &std::path::Path| db.as_ref().and_then(|d| library::pairs::root_of(d, p));
    let targets = library::trash_batch::Targets { local: &local, is_network: &library::network_trash::is_network, root_of: &root_of, day: library::card_import::today() };
    library::trash_batch::dispose_all(&[target.to_path_buf()], &targets).map(|_| ())
}

/// "Overwrite": the finished side file `finished` takes the name `target`; an existing file there is handed to
/// `discard` first (the trash) – never deleted. If that fails, the old file stays and the export gets a free name.
fn replace_with_side_file(finished: &std::path::Path, target: &std::path::Path, discard: &dyn Fn(&std::path::Path) -> Result<(), String>) -> Result<PathBuf, String> {
    if std::fs::symlink_metadata(target).is_ok() {
        // failed: the old file stays, `publish_side_file` takes the next free name
        let _ = discard(target);
    }
    publish_side_file(finished, target)
}

/// A photo ready for output (export, print): the local original, its file stem and the settings for the full development.
pub(crate) struct OutputSource {
    pub path: PathBuf,
    pub stem: String,
    pub settings: Settings,
}

/// First step of every output (export, print): the Apple Photos original (from iCloud if necessary) as a working copy
/// with its name there (IMG_1234), the view "developed", the darkroom border only with `with_border` ("as print"),
/// film profiles checked. Err: message for the user.
pub(crate) fn output_source(path: &std::path::Path, settings: Settings, image: i64, db: Option<&library::db::Db>, with_border: bool, allow_missing_profiles: bool) -> Result<OutputSource, String> {
    let apple = library::apple_photos::in_photos_library(path);
    let apple_name = apple.then(|| db.and_then(|d| d.file_of(image)).and_then(crate::apple_photos_ui::original_name)).flatten();
    let path = if apple {
        crate::apple_photos_ui::original(path).map_err(|e| crate::trf!("Fehler bei {stem}: {reason}", stem = apple_name.clone().unwrap_or_default(), reason = e))?
    } else {
        path.to_path_buf()
    };
    let stem = apple_name.as_deref().map(std::path::Path::new).unwrap_or(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut s = Settings { view: View::Developed, ..settings };
    if !with_border {
        s = crate::darkroom_border::without_border(s);
    }
    let settings = rawdev::film_profiles::for_export(&s, allow_missing_profiles)?;
    Ok(OutputSource { path, stem, settings })
}

/// The developed photo of `src` in full resolution, encoded in `space` (crop, rotation, border, output size of its
/// settings applied): the rendering of the export, shared with printing. Other cameras through `rawdev`, Sigma
/// through a session.
pub(crate) fn render_for_output(src: &OutputSource, engine: Engine, space: graineo_color::Space) -> Result<develop::Rgb16, String> {
    if crate::image_kind::of(&src.path) != crate::image_kind::ImageKind::Foveon {
        let mut doc = rawdev::RawDoc::open_for_output(&src.path, &src.settings, &|| true)?.ok_or_else(|| "abgebrochen".to_string())?;
        rawdev::lightroom::apply_orientation(&mut doc);
        rawdev::export::render_color(&doc, &src.settings, space)
    } else {
        let mut sess = Session::open_for(&src.path, &src.settings).map_err(|e| e.to_string())?;
        develop::export::color::render(&mut sess, &src.settings, engine, space).map(|(img, _)| img).map_err(|e| e.to_string())
    }
}

/// Renames the finished side file `finished` to the destination name without overwriting anything. If the name
/// is taken in the meantime, the next free one is used ("Name-2.jpg" …). Returns: the final path.
fn publish_side_file(finished: &std::path::Path, desired: &std::path::Path) -> Result<PathBuf, String> {
    for _ in 0..50 {
        let target = free_target_name(desired)?;
        match library::files::rename_no_replace(finished, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(crate::trf!("Zieldatei: {e}", e = e)),
        }
    }
    Err(crate::tr("Kein freier Dateiname").into())
}

/// Destination path that does not exist yet (not even a broken link): the requested one, otherwise "Name-2", "Name-3" …
/// Nothing is overwritten or deleted.
pub(crate) fn free_target_name(out: &std::path::Path) -> Result<PathBuf, String> {
    free_target_name_where(out, &|_| false)
}

/// [`free_target_name`] with names that count as taken although no file is there (`reserved`: the path of a merged
/// photo without a file).
pub(crate) fn free_target_name_where(out: &std::path::Path, reserved: &dyn Fn(&std::path::Path) -> bool) -> Result<PathBuf, String> {
    let is_free = |p: &std::path::Path| match std::fs::symlink_metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(!reserved(p)),
        Err(e) => Err(crate::trf!("Zieldatei nicht prüfbar: {e}", e = e)),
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
    Err(crate::tr("Kein freier Dateiname").into())
}

/// Camera capture time (seconds since 1970, without time zone – the camera stores its
/// configured local time) as "27.10.2026 14:03".
fn camera_time(t: i64) -> String {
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
    let iso = format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}", secs / 3600, secs % 3600 / 60);
    crate::cell_info::capture_text(&iso, crate::menu::i18n::language()).unwrap_or(iso)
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
fn write_export_metadata(out: &std::path::Path, original: &std::path::Path, image: i64, meta: &crate::sidecar::Meta, options: &develop::export::Options, shot: Option<library::export_meta::Shot>) -> (String, String) {
    use develop::export::Metadata;
    if options.metadata == Metadata::None {
        return (String::new(), String::new());
    }
    let mut note = String::new();
    let mut f = export_fields(meta, options, shot);
    let db = library::db::Db::standard().ok();
    // creator, copyright (and with "Alles" title and description): graineo's value, else the original's – also for
    // photos of a viewed folder (GitHub #5)
    let texts = library::text_fields::for_export(db.as_ref().map(|d| &d.conn), image, original, f.personal);
    f.creator = texts.creator;
    f.copyright = texts.copyright;
    f.texts = texts.extra;
    if f.personal {
        f.title = texts.title;
        f.description = texts.description;
    }
    if image > 0 {
        if let Some(db) = db.as_ref() {
            if f.personal {
                // leaves (and parent terms, as chosen), never people, nothing of a branch marked "never export"
                let (parents, hierarchy) = library::keywords::export_choices();
                let (subject, paths) = match library::keywords::export_lists(&db.conn, image, parents) {
                    Ok(v) => v,
                    Err(e) => {
                        // the file is still exported, but the message says that its keywords are missing
                        eprintln!("export {}: keywords not read: {e}", out.display());
                        note.push_str(crate::tr(" · ohne Stichwörter (Bibliothek nicht lesbar)"));
                        Default::default()
                    }
                };
                f.keywords = subject;
                if hierarchy {
                    f.hierarchy = paths;
                }
            }
        }
    }
    let report = library::export_meta::write(out, original, &f).unwrap_or_else(|e| {
        note.push_str(crate::tr(" · Metadaten nicht geschrieben"));
        format!("not written: {e}")
    });
    (report, note)
}

/// The export fields of the chosen metadata level without the library (stars and label from `meta`).
fn export_fields(meta: &crate::sidecar::Meta, options: &develop::export::Options, shot: Option<library::export_meta::Shot>) -> library::imageio::ExportFields {
    let personal = options.metadata == develop::export::Metadata::All;
    let mut f = library::imageio::ExportFields { personal, gps: options.gps, shot, ..Default::default() };
    if personal {
        f.stars = meta.rating;
        if meta.label > 0 {
            f.label = library::label_names::active().xmp_text(meta.label).to_string();
        }
    }
    f
}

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
        let root = std::env::temp_dir().join(format!("graineo-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn overwrite_hands_the_old_file_away_first() {
        let root = tmp("ersetzen");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let target = root.join("A.jpg");
        std::fs::write(&target, b"old").unwrap();
        let side = root.join(".A.part");
        std::fs::write(&side, b"new").unwrap();
        let away = |p: &std::path::Path| std::fs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string());
        assert_eq!(replace_with_side_file(&side, &target, &away).unwrap(), target);
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(std::fs::read(bin.join("A.jpg")).unwrap(), b"old");
        // the old file cannot be handed away: it stays, the new one gets a free name
        std::fs::write(&side, b"newer").unwrap();
        let refuse = |_: &std::path::Path| Err("no trash".to_string());
        assert_eq!(replace_with_side_file(&side, &target, &refuse).unwrap(), root.join("A-2.jpg"));
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        std::fs::remove_dir_all(root).unwrap();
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
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn free_target_name_overwrites_nothing() {
        let root = tmp("zielname");
        let target = root.join("Übung 日本.jpg");
        assert_eq!(free_target_name(&target).unwrap(), target);
        std::fs::write(&target, b"vorhanden").unwrap();
        assert_eq!(free_target_name(&target).unwrap(), root.join("Übung 日本-2.jpg"));
        std::fs::write(root.join("Übung 日本-2.jpg"), b"auch").unwrap();
        // a broken link counts as taken
        std::os::unix::fs::symlink(root.join("missing"), root.join("Übung 日本-3.jpg")).unwrap();
        assert_eq!(free_target_name(&target).unwrap(), root.join("Übung 日本-4.jpg"));
        std::fs::remove_dir_all(root).unwrap();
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
            std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or(0)
        };
        let before = rss_kb();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let peak = Arc::new(AtomicUsize::new(0));
        let measurer = {
            let (stop, peak) = (stop.clone(), peak.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    peak.fetch_max(rss_kb() as usize, Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            })
        };
        let t = std::time::Instant::now();
        let hs: Vec<_> = (0..n).map(|i| {
            let (raw, dir) = (raw.clone(), root.join(i.to_string()));
            std::thread::spawn(move || run_inner(Job::Export {
                items: vec![(raw, Settings::default(), 0, crate::sidecar::Meta::default())],
                format: Format::Jpeg { quality: 90 }, engine: Engine::Own, dir,
                gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default(),
            }, &|_| {}))
        }).collect();
        for h in hs { h.join().unwrap(); }
        stop.store(true, Ordering::Relaxed);
        measurer.join().unwrap();
        eprintln!("MEASUREMENT {n} concurrent exports: {:.1} s, memory before {} MB, peak {} MB", t.elapsed().as_secs_f32(), before / 1024, peak.load(Ordering::Relaxed) / 1024);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn publish_replaces_nothing_and_takes_next_free_name() {
        let root = tmp("veroeffentlichen");
        let desired = root.join("Bild.jpg");
        let finished = root.join(".nebendatei-Bild.jpg");
        std::fs::write(&finished, b"neu").unwrap();
        assert_eq!(publish_side_file(&finished, &desired).unwrap(), desired);
        assert_eq!(std::fs::read(&desired).unwrap(), b"neu");
        assert!(!finished.exists());
        // second export into the same folder: the existing file stays, the new one is named "-2"
        std::fs::write(&finished, b"noch neuer").unwrap();
        assert_eq!(publish_side_file(&finished, &desired).unwrap(), root.join("Bild-2.jpg"));
        assert_eq!(std::fs::read(&desired).unwrap(), b"neu");
        assert_eq!(std::fs::read(root.join("Bild-2.jpg")).unwrap(), b"noch neuer");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn export_overwrites_neither_original_nor_existing_target() {
        let root = tmp("export-audit");
        // The original is deliberately not a valid image: the export fails after choosing the name,
        // existing files must still not be touched.
        let original = root.join("Übung 日本.jpg");
        std::fs::write(&original, b"original-camera-file").unwrap();
        let separate = root.join("exports");
        std::fs::create_dir(&separate).unwrap();
        let target = separate.join("Übung 日本.jpg");
        std::fs::write(&target, b"existing-export").unwrap();
        for dir in [root.clone(), separate.clone()] {
            run_inner(Job::Export {
                items: vec![(original.clone(), Settings::default(), 0, crate::sidecar::Meta::default())],
                format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir,
                gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default(),
            }, &|_| {});
            assert_eq!(std::fs::read(&original).unwrap(), b"original-camera-file");
            assert_eq!(std::fs::read(&target).unwrap(), b"existing-export");
        }
        // A failed export leaves no half-written side file
        for d in [&root, &separate] {
            let hidden: Vec<_> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect();
            assert!(hidden.is_empty(), "{hidden:?}");
        }
        // A broken link also stays as it is.
        std::fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(root.join("missing"), &target).unwrap();
        run_inner(Job::Export { items: vec![(original.clone(), Settings::default(), 0, crate::sidecar::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: separate, gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default() }, &|_| {});
        assert!(std::fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
        assert!(!root.join("missing").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Export is always exact: the computer class of the planner (`detail_plan`) changes nothing in an exported file.
    /// A weak computer gives back the decoded full resolution of a finished image and keeps Sigma photos on the preview
    /// longer – the export reads and computes the same. A JPEG made here; a Sigma photo and a RAW with
    /// `GRAINEO_TEST_PLANNER_X3F` / `GRAINEO_TEST_PLANNER_RAW` (copies, only read).
    #[test]
    fn export_is_the_same_in_every_computer_class() {
        use crate::perf_mode::Tier;
        let root = tmp("export-class");
        let jpeg = root.join("gradient.jpg");
        image::RgbImage::from_fn(1600, 1000, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x * 3 + y) % 256) as u8])).save(&jpeg).unwrap();
        let mut sources = vec![jpeg];
        for var in ["GRAINEO_TEST_PLANNER_X3F", "GRAINEO_TEST_PLANNER_RAW"] {
            if let Some(p) = std::env::var_os(var) {
                sources.push(PathBuf::from(p));
            }
        }
        for src in &sources {
            let mut files = Vec::new();
            for tier in [Tier::Exact, Tier::Saving] {
                crate::perf_mode::force_tier_for_test(tier);
                let dir = root.join(format!("{tier:?}-{}", src.file_name().unwrap().to_string_lossy()));
                run_inner(Job::Export { items: vec![(src.clone(), Settings::default(), 0, crate::sidecar::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default() }, &|_| {});
                let out: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "jpg")).collect();
                assert_eq!(out.len(), 1, "{}: {out:?}", src.display());
                files.push(std::fs::read(&out[0]).unwrap());
            }
            crate::perf_mode::force_tier_for_test(Tier::Exact);
            assert!(files[0] == files[1], "{}: export differs between the classes", src.display());
            eprintln!("export {}: {} bytes, identical in both classes", src.display(), files[0].len());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The colour proof (and its gamut warning) is display only: switching it sends no job, and an export made with an
    /// active proof is byte-identical to one without.
    #[test]
    fn colour_proof_changes_no_export_and_starts_no_job() {
        use crate::proof::{self, Proof};
        let _lock = proof::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = tmp("export-proof");
        let source = root.join("bild.jpg");
        let data: Vec<u16> = (0..64 * 48).flat_map(|i| [(i * 13 % 65536) as u16, 65535, (i * 7 % 65536) as u16]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 64, height: 48, data }, &source, 95).unwrap();
        let export = |dir: &str| {
            let target = root.join(dir);
            for space in [graineo_color::Space::Srgb, graineo_color::Space::DisplayP3] {
                run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, crate::sidecar::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: target.join(format!("{space:?}")), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: space, options: Default::default(), names: Default::default() }, &|_| {});
            }
            ["Srgb", "DisplayP3"].map(|d| std::fs::read(target.join(d).join("bild.jpg")).unwrap())
        };
        let before = export("ohne");
        let sent = SENT.with(|c| c.get());
        proof::set(Proof::Srgb);
        proof::toggle_warning();
        proof::toggle();
        proof::toggle();
        proof::set(Proof::ProPhoto);
        assert_eq!(SENT.with(|c| c.get()), sent, "switching the proof sent a job");
        let with = export("mit");
        proof::toggle_warning();
        proof::set(Proof::Full);
        assert_eq!(before, with);
        std::fs::remove_dir_all(root).unwrap();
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
            run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, crate::sidecar::Meta::default())], format, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() }, &|r| if let JobResult::ExportProgress { message, .. } = r { messages.lock().unwrap().push(message) });
            let out = dir.join(format!("camera.{ext}"));
            let size = std::fs::metadata(&out).unwrap_or_else(|e| panic!("{name}: {e}")).len();
            let last = messages.lock().unwrap().last().cloned().unwrap_or_default();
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
        let _ = std::fs::remove_dir_all(&root);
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
        let meta = crate::sidecar::Meta { rating: 4, label: 1, ..Default::default() };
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
        std::fs::remove_dir_all(root).unwrap();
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
        let meta = crate::sidecar::Meta { rating: 4, ..Default::default() };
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
            std::fs::create_dir_all(&dir).unwrap();
            library::files::busy_test::hold(&dir, 3);
            let options = develop::export::Options { metadata: Metadata::All, file_size_limit, ..Default::default() };
            let messages = std::sync::Mutex::new(Vec::new());
            run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, meta.clone())], format, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() }, &|r| if let JobResult::ExportProgress { message, .. } = r { messages.lock().unwrap().push(message) });
            library::files::busy_test::release(&dir);
            let files: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            assert_eq!(files, [format!("camera.{ext}")], "{name}: {:?}", messages.lock().unwrap());
            let out = dir.join(format!("camera.{ext}"));
            let header = library::exif_header::read(&out).unwrap_or_else(|| panic!("{name}: no EXIF"));
            assert_eq!(header.props.camera.as_deref(), Some("X-T5"), "{name}");
            let rating = if cfg!(target_os = "macos") { library::imageio::read_metadata(&out, "xmp:Rating") } else { String::from_utf8_lossy(&std::fs::read(&out).unwrap()).contains("xmp:Rating=\"4\"").then(|| "4".to_string()) };
            assert_eq!(rating.as_deref(), Some("4"), "{name}");
        }
        std::fs::remove_dir_all(root).unwrap();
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
        let shot = library::export_meta::Shot {
            make: Some("FUJIFILM".into()),
            model: Some("X-T5".into()),
            lens_make: Some("FUJIFILM".into()),
            lens: Some("XF23mmF1.4 R LM WR".into()),
            date: Some("2025:06:01 10:20:30".into()),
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
        let before = std::fs::read(&source).unwrap();
        let messages = std::sync::Mutex::new(Vec::<String>::new());
        let dir = root.join("out");
        let options = develop::export::Options { metadata: develop::export::Metadata::Shooting, ..Default::default() };
        run_inner(
            Job::Export { items: vec![(source.clone(), Settings::default(), -7, crate::sidecar::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: dir.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() },
            &|r| {
                if let JobResult::ExportProgress { message, .. } = r {
                    messages.lock().unwrap().push(message);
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
        assert_eq!(h.props.iso, Some(200));
        assert_eq!(h.props.aperture, Some(1.4));
        assert!(h.props.time.is_some_and(|t| (t - 1.0 / 250.0).abs() < 1e-9), "{:?}", h.props.time);
        assert_eq!(h.props.focal, Some(23.0));
        assert_eq!(h.focal_length_35mm, Some(35));
        assert_eq!(h.exposure_bias, Some(-0.7));
        assert_eq!(std::fs::read(&source).unwrap(), before);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Manual check: exports every photo of `GRAINEO_EXPORT_CHECK_SOURCES` as a browsed photo (negative id) into
    /// `GRAINEO_EXPORT_CHECK_OUT` in each finished format, metadata "Aufnahmedaten" with location, and prints the
    /// messages; the files are then compared with the originals (e.g. with exiftool).
    #[test]
    #[ignore]
    fn export_check_folder() {
        let (Ok(src), Ok(dst)) = (std::env::var("GRAINEO_EXPORT_CHECK_SOURCES"), std::env::var("GRAINEO_EXPORT_CHECK_OUT")) else { return };
        let mut files: Vec<PathBuf> = std::fs::read_dir(&src).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        let items: Vec<_> = files.iter().enumerate().map(|(i, p)| (p.clone(), Settings::default(), -(i as i64) - 1, crate::sidecar::Meta::default())).collect();
        for (name, format) in [("jpg", Format::Jpeg { quality: 92 }), ("tif", Format::Tiff16), ("png", Format::Png16), ("jxl", Format::JXL_DEFAULT), ("webp", Format::WEBP_DEFAULT)] {
            let options = develop::export::Options { metadata: develop::export::Metadata::Shooting, gps: true, ..Default::default() };
            run_inner(
                Job::Export { items: items.clone(), format, engine: Engine::Own, dir: PathBuf::from(&dst).join(name), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options, names: Default::default() },
                &|r| {
                    if let JobResult::ExportProgress { message, .. } = r {
                        eprintln!("export {name}: {message}");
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
        let before = std::fs::read(&source).unwrap();
        let meta = crate::sidecar::Meta { rating: 4, ..Default::default() };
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
            let bytes = std::fs::read(&out).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(library::export_meta::is_jxl(&bytes), "{name}");
            assert_eq!(library::export_meta::jxl_size(&bytes), Some((96, 64)), "{name}");
            let has = |kind: &[u8]| bytes.windows(4).any(|w| w == kind);
            assert_eq!(has(b"Exif"), metadata != Metadata::None, "{name}");
            let r = |p: &str| library::imageio::read_metadata(&out, p);
            if metadata != Metadata::None && cfg!(target_os = "macos") {
                assert_eq!(r("tiff:Model").as_deref(), Some("X-T5"), "{name}");
                assert_eq!(r("xmp:Rating").as_deref(), (metadata == Metadata::All).then_some("4"), "{name}");
            }
            let hidden: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with('.')).collect();
            assert!(hidden.is_empty(), "{name}: {hidden:?}");
        }
        assert_eq!(std::fs::read(&source).unwrap(), before);
        std::fs::remove_dir_all(root).unwrap();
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
        let before = std::fs::read(&source).unwrap();
        let meta = crate::sidecar::Meta { rating: 4, ..Default::default() };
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
            let bytes = std::fs::read(&out).unwrap_or_else(|e| panic!("{name}: {e}"));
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
            let hidden: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with('.')).collect();
            assert!(hidden.is_empty(), "{name}: {hidden:?}");
        }
        assert_eq!(std::fs::read(&source).unwrap(), before);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn export_from_apple_photos_leaves_library_untouched() {
        let root = tmp("export-apple");
        let source = root.join("Test.photoslibrary/originals/A/ABC-123.jpeg");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        let data: Vec<u16> = (0..32 * 24).flat_map(|_| [30000u16, 20000, 10000]).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 32, height: 24, data }, &source, 95).unwrap();
        let before = std::fs::read(&source).unwrap();
        let target = root.join("ziel");
        run_inner(Job::Export { items: vec![(source.clone(), Settings::default(), 0, crate::sidecar::Meta::default())], format: Format::Jpeg { quality: 92 }, engine: Engine::Own, dir: target.clone(), gain_map: false, allow_missing_profiles: false, as_print: false, color_space: graineo_color::Space::Srgb, options: Default::default(), names: Default::default() }, &|_| {});
        assert!(target.join("ABC-123.jpg").is_file());
        assert_eq!(std::fs::read(&source).unwrap(), before);
        let in_library: Vec<_> = std::fs::read_dir(source.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(in_library.len(), 1, "{in_library:?}");
        std::fs::remove_dir_all(root).unwrap();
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
        let root = std::env::temp_dir().join(format!("graineo-farbraum-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("quelle.jpg");
        let data: Vec<u16> = (0..64 * 48).flat_map(|i| match (i / 8) % 3 { 0 => [60000, 12000, 9000], 1 => [9000, 52000, 14000], _ => [20000, 24000, 54000] }).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 64, height: 48, data }, &source, 95).unwrap();
        let target = root.join("ziel");
        run_inner(
            Job::Export {
                items: vec![(source, Settings::default(), 0, crate::sidecar::Meta { rating: 3, ..Default::default() })],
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
        let file = std::fs::read_dir(&target).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "jpg")).expect("export file");
        let bytes = std::fs::read(file).unwrap();
        let _ = std::fs::remove_dir_all(root);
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
#[path = "scheduling_tests.rs"]
mod scheduling_tests;

/// The gates of the jobs serve the visible photo first. No real files needed.
#[cfg(test)]
mod gate_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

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
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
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
                let _ = std::fs::create_dir_all(out);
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
        let current = Arc::new(AtomicUsize::new(0));
        let flag = || Arc::new(AtomicBool::new(false));
        let item = || (PathBuf::from("/nirgends/a.jpg"), Settings::default(), 0i64, crate::sidecar::Meta::default());
        let cases: Vec<(Job, fn(&JobResult) -> bool)> = vec![
            (Job::Open { index: 0, path: PathBuf::new(), settings: Settings::default(), generation: 0, current: current.clone() }, |r| matches!(r, JobResult::OpenFailed { .. })),
            (Job::Prefetch { index: 0, path: PathBuf::new(), settings: Settings::default(), cancel: flag() }, |r| matches!(r, JobResult::PrefetchFailed { .. })),
            (Job::RenderRegion { index: 0, session: None, foreign: None, settings: Settings::default(), region: [0; 4], factor: 1, generation: 0, current: current.clone(), edit: EditStamp::none(), part: None }, |r| matches!(r, JobResult::RegionFailed { superseded: false, .. })),
            (Job::RenderFull { index: 0, session: None, foreign: None, settings: Settings::default(), generation: 3, current: current.clone(), edit: EditStamp::none() }, |r| matches!(r, JobResult::FullFailed { outdated: false, sent: (3, 0), .. })),
            (Job::RenderDetailWide { index: 0, session: None, foreign: None, settings: Settings::default(), region: None, generation: 3, current: current.clone(), edit: EditStamp::none(), part: None }, |r| matches!(r, JobResult::FullFailed { outdated: false, sent: (3, 0), .. })),
            (Job::RenderDetailWide { index: 0, session: None, foreign: None, settings: Settings::default(), region: Some([0; 4]), generation: 0, current: current.clone(), edit: EditStamp::none(), part: None }, |r| matches!(r, JobResult::RegionFailed { superseded: false, .. })),
            (spp_job(false), |r| matches!(r, JobResult::SppFailed { prefetch: false, .. })),
            (spp_job(true), |r| matches!(r, JobResult::SppFailed { prefetch: true, .. })),
            (Job::ToneCurve { settings: Default::default(), key: "k".into() }, |r| matches!(r, JobResult::ToneCurve { data: Err(_), .. })),
            (Job::FilmProbe { settings: Default::default(), key: 5 }, |r| matches!(r, JobResult::FilmProbe { key: 5, image: Err(_), .. })),
            (Job::ExportLut { settings: Default::default(), name: String::new(), path: PathBuf::new() }, |r| matches!(r, JobResult::LutExported { result: Err(_) })),
            (Job::Camf { index: 0, path: PathBuf::new() }, |r| matches!(r, JobResult::Camf { camf: Err(_), .. })),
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
            Job::Thumbnails { images: vec![], key: 0, valid: Arc::new(AtomicU64::new(0)), large: false },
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
        let (previews, cal, session) = (loaded.previews.clone(), loaded.cal.clone(), loaded.session.clone().unwrap());
        let s = Settings::default();
        let cases: Vec<(Job, fn(&JobResult) -> bool)> = vec![
            (Job::Render { index: 2, previews: previews.clone(), cal: cal.clone(), settings: s.clone(), before: false, full_size: [0, 0], live_thumb: false }, |r| matches!(r, JobResult::RenderFailed { index: 2, before: false, .. })),
            (Job::Prepare { index: 2, session: session.clone(), settings: s.clone(), own_key: develop::OwnKey::default() }, |r| matches!(r, JobResult::PrepareFailed { index: 2, .. })),
            (Job::HoverRender { index: 2, previews: previews.clone(), cal: cal.clone(), settings: s.clone(), supersede: true }, |r| matches!(r, JobResult::HoverSuperseded { index: 2, .. })),
            (Job::SppInstall { index: 2, session: session.clone(), mode: s.spp_key_class(false), counts: previews.developed.lin.clone(), seconds: 0.0 }, |r| matches!(r, JobResult::SppFailed { index: 2, prefetch: false, .. })),
            (Job::FilmThumbs { index: 2, previews: previews.clone(), cal: cal.clone(), settings: s.clone(), key: 7, modes: vec![], valid: Arc::new(AtomicU64::new(7)), background: false }, |r| matches!(r, JobResult::FilmThumbs { key: 7, end: true, .. })),
            (Job::Variants { index: 2, previews: previews.clone(), cal: cal.clone(), list: vec![], key: 7 }, |r| matches!(r, JobResult::Variants { key: 7, .. })),
            (Job::Contact { index: 2, previews: previews.clone(), cal: cal.clone(), rows: vec![], key: 7, target: ContactTarget::Paper }, |r| matches!(r, JobResult::Contact { key: 7, end: true, .. })),
            (Job::SceneDistribution { index: 2, previews: previews.clone(), cal: cal.clone(), settings: s.clone(), key: 7 }, |r| matches!(r, JobResult::SceneDistribution { key: 7, .. })),
            (Job::ScanBounds { key: 7, image: 1, path: path.clone(), previews: previews.clone(), cal: cal.clone(), settings: s.clone() }, |r| matches!(r, JobResult::ScanBounds { key: 7, bounds: None, .. })),
            (Job::ExportLayers { session: session.clone(), dir: PathBuf::new(), flat_field: false }, |r| matches!(r, JobResult::LayersExported { result: Err(_) })),
        ];
        for (j, fits) in &cases {
            let mut r = terminal_result(j).unwrap_or_else(|| panic!("{} has no terminal result", job_kind(j)));
            assert!(fits(&r), "{}: wrong terminal result", job_kind(j));
            if let Some(i) = r.index_mut() {
                assert_eq!(*i, 2);
            }
        }
        // measurement only: nothing waits for it
        assert!(terminal_result(&Job::Stats { index: 0, session, rect: [0; 4] }).is_none());
    }

    /// The settings changed after the whole image was sent: it computes nothing (answers at once, outdated – the
    /// app neither pauses nor marks it failed) and is not counted as a duplicate.
    #[test]
    fn render_full_dropped_when_edit_changed() {
        let now = Arc::new(AtomicU64::new(10));
        let edit = EditStamp::current(&now);
        now.fetch_add(1, Ordering::SeqCst);
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let job = Job::RenderFull { index: 0, session: None, foreign: None, settings: Settings::default(), generation: 0, current: Arc::new(AtomicUsize::new(0)), edit };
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
        let now = Arc::new(AtomicU64::new(0));
        let edit = EditStamp::current(&now);
        assert!(edit.live());
        now.fetch_add(1, Ordering::SeqCst);
        assert!(!edit.live());
        assert!(EditStamp::none().live());
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let job = Job::RenderRegion { index: 0, session: None, foreign: None, settings: Settings::default(), region: [0, 0, 10, 10], factor: 1, generation: 0, current: Arc::new(AtomicUsize::new(0)), edit, part: None };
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
        let current = Arc::new(AtomicUsize::new(1));
        let open = |index: usize, generation: usize| {
            let (results, current) = (results.clone(), current.clone());
            std::thread::spawn(move || {
                let job = Job::Open { index, path: PathBuf::from("/nirgends/oeffnen-test.X3F"), settings: Settings::default(), generation, current };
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
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        // left: open 1 waits, the user moves on (generation 2), open 2 supersedes it – open 1 returns at once
        let first = open(1, 1);
        wait_for(1);
        current.store(2, Ordering::SeqCst);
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
            std::thread::spawn(move || {
                let job = Job::Prefetch { index, path: PathBuf::from("/nirgends/vorladen-test.X3F"), settings: Settings::default(), cancel: Arc::new(AtomicBool::new(false)) };
                run_inner(job, &|r| results.lock().unwrap().push(r))
            })
        };
        let first = prefetch(1);
        let t = Instant::now();
        while pools::gate::PREFETCH.snapshot().waiting[pools::Intent::Soon as usize] < 1 {
            assert!(t.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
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
        let current = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let job = Job::RenderFull { index: 0, session: None, foreign: None, settings: Settings::default(), generation: 0, current: current.clone(), edit: EditStamp::none() };
                let results = results.clone();
                std::thread::spawn(move || run_inner(job, &|r| results.lock().unwrap().push(r)))
            })
            .collect();
        let t = Instant::now();
        while pools::gate::RENDER_FULL.snapshot().waiting[pools::Intent::Visible as usize] < 2 {
            assert!(t.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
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
        let current = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for k in 0..2u32 {
            let job = Job::RenderRegion { index: 0, session: Some(session.clone()), foreign: None, settings: Settings::default(), region: [100 * (k as usize + 1), 100, 200, 150], factor: 1, generation: 0, current: current.clone(), edit: EditStamp::none(), part: None };
            let results = results.clone();
            threads.push(std::thread::spawn(move || run_inner(job, &|r| results.lock().unwrap().push(r))));
            std::thread::sleep(Duration::from_millis(50));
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
        let (previews, cal) = (loaded.previews.clone(), loaded.cal.clone());
        let held = pools::gate::RENDER_REGION.lock();
        let results = Arc::new(Mutex::new(Vec::<JobResult>::new()));
        let mut settings = Vec::new();
        let mut threads = Vec::new();
        for k in 0..10 {
            let mut s = Settings::default();
            s.exposure = 0.01 * (k + 1) as f64;
            settings.push(s.clone());
            let job = Job::HoverRender { index: 0, previews: previews.clone(), cal: cal.clone(), settings: s, supersede: true };
            assert!(terminal_result(&job).is_some());
            let results = results.clone();
            threads.push(std::thread::spawn(move || run_inner(job, &|r| results.lock().unwrap().push(r))));
            // in line one after another (the newer one supersedes the older one at once)
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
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
        Job::Spp { index: 0, path: PathBuf::from("/nirgends.X3F"), session: None, mode: Settings::default().spp_key_class(false), cancel: Arc::new(AtomicBool::new(true)), prefetch, only: None }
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
            std::thread::Builder::new()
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
            std::thread::sleep(Duration::from_millis(2));
        }
        let visible = run("visible", pools::Intent::Visible, spp_job(false));
        while gate.snapshot().waiting[pools::Intent::Visible as usize] < 1 {
            assert!(t.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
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
    use std::time::{Duration, Instant};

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
        let worker = std::thread::spawn(move || {
            run_inner(job, &|r| {
                if wanted(&r) {
                    r2.store(true, Ordering::SeqCst);
                }
            });
        });
        std::thread::sleep(Duration::from_millis(200));
        drop(held);
        let t = Instant::now();
        let free_again = loop {
            if let Ok(g) = session.try_lock() {
                drop(g);
                break t.elapsed();
            }
            assert!(t.elapsed() < Duration::from_secs(30), "session never free again");
            std::thread::yield_now();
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
        let (free_again, _) = regain_session_during(&session, Job::Stats { index: 0, session: session.clone(), rect: [0, 0, w, h] }, |r| matches!(r, JobResult::Stats { .. }));
        assert!(free_again < Duration::from_millis(50), "stats held the session for {free_again:?}");
    }

    #[test]
    fn layers_export_does_not_hold_the_session() {
        let Some(path) = test_file() else { return };
        let session = Arc::new(Mutex::new(Session::open(&path).unwrap()));
        let dir = std::env::temp_dir().join(format!("graineo-layers-{}", std::process::id()));
        let d2 = dir.clone();
        let (free_again, early) = regain_session_during(&session, Job::ExportLayers { session: session.clone(), dir: dir.clone(), flat_field: false }, move |r| matches!(r, JobResult::LayersExported { result: Ok(d) } if *d == d2));
        let _ = std::fs::remove_dir_all(dir);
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
        let modes = vec!["sigma:".to_string(), crate::film_look::SIGMA_MONO_KEY.to_string()];
        crate::film_previews::compute(0, &previews, &loaded.cal, &mono, 1, &modes, &AtomicU64::new(1), false, &|r| {
            if let JobResult::FilmThumbs { thumbs, .. } = r {
                for (id, img) in thumbs {
                    tiles.lock().unwrap().insert(id, img.expect("tile").2);
                }
            }
        });
        // mean spread between the channels (8 bit)
        let chroma = |rgb: &[u8]| rgb.chunks_exact(3).map(|p| (p.iter().max().unwrap() - p.iter().min().unwrap()) as f64).sum::<f64>() / (rgb.len() / 3) as f64;
        let tiles = tiles.into_inner().unwrap();
        let (c, m) = (chroma(&tiles["sigma:"]), chroma(&tiles[crate::film_look::SIGMA_MONO_KEY]));
        println!("colour tile: mean channel spread {c:.2}, black-and-white tile {m:.2}");
        assert!(c > 5.0, "colour tile is grey ({c:.2})");
        assert!(m < 0.5, "black-and-white tile has colour ({m:.2})");
    }
}

/// Tests that hold the app's global gates (`pools::gate`) or count their waiters run one after another: in one test
/// process a waiter of another test (e.g. the neighbour preload of the lock-up test) is counted as well – the check
/// "my waiter is in line" then passed too early, and the older preload could end up the newer one and wait forever.
#[cfg(test)]
fn global_gates_for_tests() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
#[path = "jobs_deadlock_tests.rs"]
mod deadlock_tests;

#[cfg(test)]
mod start_values_tests {
    use super::*;

    /// `Loaded::start_values_from_spp`: true for a Sigma file with SIGMA Photo Pro settings and no own edit, false after
    /// an own edit; the shooting-data summary never carries the note. Skipped without the test photo
    /// (`GRAINEO_TEST_SPP_X3F`, else `testbilder/dp2q/SDIM4388.X3F`).
    #[test]
    #[cfg(unix)]
    fn start_values_note_follows_own_edit() {
        let src = crate::env::var_os("GRAINEO_TEST_SPP_X3F").map(PathBuf::from).unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testbilder/dp2q/SDIM4388.X3F"));
        if !src.exists() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("graineo-start-values-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let x3f = dir.join("SDIM4388.X3F");
        let _ = std::fs::remove_file(&x3f);
        std::os::unix::fs::symlink(&src, &x3f).unwrap();

        let (spp, meta) = crate::sidecar::load(&x3f);
        let loaded = load(&x3f, &spp, || true).expect("open").expect("loaded");
        assert!(loaded.start_values_from_spp);
        assert!(loaded.info.iter().any(|(k, _)| k == "Startwerte"));
        assert!(loaded.summary.contains(" mm") && !loaded.summary.contains("SIGMA") && !loaded.summary.contains("Sigma"), "{}", loaded.summary);

        let edited = Settings { exposure: 0.3, ..spp };
        crate::sidecar::save(&x3f, &edited, &meta).unwrap();
        let loaded = load(&x3f, &edited, || true).expect("open").expect("loaded");
        assert!(!loaded.start_values_from_spp);
        assert!(!loaded.info.iter().any(|(k, _)| k == "Startwerte"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Classic cameras open with the exact view as the first picture ([`classic_exact_preview`]). With Classic files in
/// `GRAINEO_TEST_CLASSIC_DIR` (folders separated by ":"; skipped otherwise). With `--nocapture` it prints the colour
/// difference of the first picture against the export (fitted to 1600 px) before (own quick pipeline) and now, and the
/// times to the first picture.
#[cfg(test)]
mod classic_first_picture_tests {
    use super::*;
    use std::time::Instant;

    fn classic_files() -> Vec<PathBuf> {
        let Ok(dirs) = std::env::var("GRAINEO_TEST_CLASSIC_DIR") else { return Vec::new() };
        let mut files: Vec<PathBuf> = dirs
            .split(':')
            .filter_map(|d| std::fs::read_dir(d).ok())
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
                s.render_full(&settings)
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
