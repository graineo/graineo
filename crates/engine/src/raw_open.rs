//! Opening a photo of another camera (rawdev) for the interface: the document, its histograms, the placeholder
//! previews and the preview stage computed ahead, Lightroom's start values. Sigma photos open in `jobs`.

use std::path::Path;
use std::sync::{Arc, Mutex};

use develop::session::Preview;
use develop::Settings;
use rawdev::RawDoc;

use crate::docs::{Doc, Previews};

/// EXIF orientation → quarter turns clockwise.
pub fn layout(o: u16) -> u8 {
    match o {
        6 | 5 => 1,
        3 | 4 => 2,
        8 | 7 => 3,
        _ => 0,
    }
}

/// Calibration as a placeholder (only position and size matter; the Sigma parts stay empty).
fn placeholder_cal(doc: &RawDoc) -> develop::Calibration {
    let [w, h] = doc.full_size;
    develop::Calibration {
        camera: format!("{} {}", doc.info.maker, doc.info.model),
        model: develop::calib::Model::Dp,
        count_scale: 1.0,
        pixel_saturation: 4095.0,
        output_to_srgb: None,
        wb_name: "As Shot".into(),
        wb_presets: Vec::new(),
        iso_gain: 1.0,
        grey_gain: 1.0,
        sigma_wb_ev: Vec::new(),
        pending_sharpen: 0.0,
        exposure_gain: 1.0,
        to_white: [0.0; 3],
        sensor_iso: 0.0,
        camera_mode: String::new(),
        modes: Vec::new(),
        wb_gain: [1.0; 3],
        color_dq: None,
        black: [0.0; 3],
        saturation: 1.0,
        active: [0, 0, w.max(1) - 1, h.max(1) - 1],
        spatial: None,
        shading: None,
        bad_pixels: Vec::new(),
        badness_threshold: 0,
        noise_model: None,
        iso_noise_settings: Vec::new(),
        denoise_slider_steps: Vec::new(),
        residual_epsilon: 0.0,
        edge_lin_shift: 0.0,
        iso: doc.info.exif.iso.unwrap_or(100) as f64,
        orientation: doc.orientation,
        binning: 1,
        unbinned: None,
    }
}

/// RAWs opened from a working copy (Apple Photos: original only in iCloud): path of the copy → path of the photo
/// in the list (initial values, sidecar and list path belong to it).
static RAW_OPENING: Mutex<Vec<(std::path::PathBuf, std::path::PathBuf)>> = Mutex::new(Vec::new());

/// Before opening a RAW from a working copy: which photo it belongs to.
pub fn register_raw(copy: &Path, photo: &Path) {
    let mut v = RAW_OPENING.lock().unwrap();
    v.retain(|(c, _)| c != copy);
    v.push((copy.to_path_buf(), photo.to_path_buf()));
    if v.len() > 64 {
        v.remove(0);
    }
}

/// Marker of the error for an image too large for the browser's computing core ([`too_large_for_browser`]).
pub const TOO_LARGE_FOR_BROWSER: &str = raw::TOO_LARGE_FOR_BROWSER;
/// Largest finished image the browser's core opens (megapixels): its memory is a fixed address space of 4 GB, and a
/// finished image is decoded whole there to linear floating point (12 bytes per pixel) next to its file and the stages
/// of the preview; the export needs the whole image once more. Measured (11.12.2026, high-water mark of the core's
/// memory for open → 100 % → JPEG export): 50 MP 1.30 / 1.46 / 2.39 GiB,
/// 100 MP 2.57 / 2.78 / 3.90 GiB, 131 MP 3.35 / 3.59 GiB and the export failed (1.6 GB allocation, the core
/// restarted). About 0.88 GiB + 0.030 GiB per MP at the export: 85 MP stays under 3.5 GiB, which leaves room for the
/// grid's previews and a second photo.
pub const BROWSER_MAX_MP: u32 = 85;

/// Megapixels of the finished image `path` when it is too large to open here (only in the browser's core).
fn too_large_here(path: &Path) -> Option<u32> {
    if !pools::platform::memory_is_address_space() || !rawdev::is_image(path) {
        return None;
    }
    let p = rawdev::host::get().image_properties(path)?;
    let mp = (p.width? as u64 * p.height? as u64).div_ceil(1_000_000) as u32;
    (mp > browser_max_mp()).then_some(mp)
}

/// [`BROWSER_MAX_MP`]; for measuring the memory of larger images (only with `GRAINEO_DATA_DIR`, which the browser's
/// core always has; the page passes it only from 127.0.0.1 with `?env=`) `GRAINEO_TEST_BROWSER_MAX_MP=<MP>`.
fn browser_max_mp() -> u32 {
    crate::env::var_os("GRAINEO_DATA_DIR").and_then(|_| crate::env::var("GRAINEO_TEST_BROWSER_MAX_MP").ok()).and_then(|v| v.parse().ok()).unwrap_or(BROWSER_MAX_MP)
}

/// The size and the limit from an open error of [`TOO_LARGE_FOR_BROWSER`] (megapixels), for the interface's message.
pub fn too_large_for_browser(error: &str) -> Option<(u32, u32)> {
    let rest = &error[error.find(TOO_LARGE_FOR_BROWSER)? + TOO_LARGE_FOR_BROWSER.len()..];
    let mut n = rest.split(|c: char| !c.is_ascii_digit()).filter(|t| !t.is_empty()).map(|t| t.parse::<u32>().ok());
    Some((n.next()??, n.next()??))
}

/// Opening for the app (background thread).
pub fn load(path: &Path, settings: &Settings, keep_going: &dyn Fn() -> bool) -> Result<Option<Doc>, String> {
    // a finished image is decoded whole only where the planner computes at full resolution ahead; elsewhere a large
    // JPEG opens at a reduced size and other finished images give back their decoded full resolution
    load_with(path, settings, keep_going, crate::plan_rules::keep_decoded_full())
}

/// [`load`] for a grid or filmstrip tile: a large JPEG is decoded at a reduced size whatever the planner says (the tile
/// is a preview; 50 MP whole: 0.9–1.4 s on an M1 Pro).
pub fn load_for_tile(path: &Path, settings: &Settings, keep_going: &dyn Fn() -> bool) -> Result<Option<Doc>, String> {
    load_with(path, settings, keep_going, false)
}

fn load_with(path: &Path, settings: &Settings, keep_going: &dyn Fn() -> bool, keep_full: bool) -> Result<Option<Doc>, String> {
    let t0 = sysdirs::clock::Instant::now();
    // Test hook (only with GRAINEO_DATA_DIR): GRAINEO_TEST_OPEN_DELAY_MS simulates a slow drive (e.g. the NAS)
    if let Some(ms) = crate::env::var_os("GRAINEO_DATA_DIR").and_then(|_| crate::env::var("GRAINEO_TEST_OPEN_DELAY_MS").ok()).and_then(|v| v.parse::<u64>().ok()) {
        sysdirs::thread::sleep(std::time::Duration::from_millis(ms));
    }
    // the browser's core: a finished image larger than its memory holds is refused with its size, not a failed decode
    if let Some(mp) = too_large_here(path) {
        return Err(format!("{TOO_LARGE_FOR_BROWSER}: {mp} MP, limit {} MP", browser_max_mp()));
    }
    // engine of the raw stage from the settings (graineo, Apple, automatic fallback, see `rawdev::apple`)
    let opened = if keep_full { RawDoc::open_for(path, settings, keep_going)? } else { RawDoc::open_preview_for(path, settings, keep_going)? };
    let Some(mut doc) = opened else { return Ok(None) };
    if !keep_full {
        doc.drop_decoded_full();
    }
    // from a working copy: initial values, XMP and list path belong to the photo
    let raw_entry = RAW_OPENING.lock().unwrap().iter().find(|(c, _)| c == path).cloned();
    if let Some((_, photo)) = &raw_entry {
        doc.logical_path = photo.clone();
    }
    // Orientation as in common photo apps (also rotated by hand), before initial values and crop are computed
    let t_open = t0.elapsed();
    rawdev::lightroom::apply_orientation(&mut doc);
    let path = raw_entry.map_or_else(|| path.to_path_buf(), |(_, photo)| photo);
    Ok(Some(loaded_from_doc(doc, &path, settings, keep_going, t0, t_open)))
}

/// The opened document as the app holds it (histograms, placeholder previews, the preview stage computed ahead).
/// Also for a merged photo whose pixels changed (`hdr_live.rs`): the same photo with a new document.
pub fn loaded_from_doc(doc: RawDoc, path: &Path, settings: &Settings, keep_going: &dyn Fn() -> bool, t0: sysdirs::clock::Instant, t_open: std::time::Duration) -> Doc {
    let t_orient = t0.elapsed();
    let v = &doc.preview;
    let data: Vec<f32> = v.px.iter().flat_map(|p| *p).collect();
    let lin = develop::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: v.w, height: v.h, data, detail: None };
    let factor = (doc.full_size[0] as f32 / v.w as f32).round().max(1.0) as usize;
    // a merged photo reaches `headroom` times the reference white: the histogram spans 0 … headroom, not 0 … 1
    let histograms = match doc.merged.as_ref().map(|m| m.meta.headroom).filter(|h| *h > 1.0) {
        Some(hr) => develop::layer_histograms(&develop::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: lin.width, height: lin.height, data: lin.data.iter().map(|v| v / hr).collect(), detail: None }, 256),
        None => develop::layer_histograms(&lin, 256),
    };
    let plain = Arc::new(Preview::plain(lin, factor));
    let t_hist = t0.elapsed();
    let lr_start = lightroom_start(&doc);
    let t_lr = t0.elapsed();
    let cal = Arc::new(placeholder_cal(&doc));
    // Compute noise reduction/lens correction of the preview right away (also when preloading the
    // neighbouring image) so that the first slider state appears immediately
    let stage_for = match (&lr_start, *settings == Settings::default()) {
        (Some(l), true) => l,
        _ => settings,
    };
    if keep_going() {
        // a denoised image that is there belongs into the first picture
        rawdev::ai_denoise::recall(&doc, stage_for);
        let st = doc.preview_stage(stage_for);
        let _ = st.mask(doc.lum());
    }
    if crate::env::var_os("GRAINEO_LOG").is_some() {
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        eprintln!(
            "raw load {}: open {:.0} · orientation {:.0} · histograms {:.0} · lightroom {:.0} · stage {:.0} ms",
            path.display(),
            ms(t_open),
            ms(t_orient - t_open),
            ms(t_hist - t_orient),
            ms(t_lr - t_hist),
            ms(t0.elapsed() - t_lr)
        );
    }
    let doc = Arc::new(doc);
    let previews = Previews {
        developed: plain.clone(),
        sensor: plain,
        own_key: develop::OwnKey::default(),
        path: path.to_path_buf(),
        spp: None,
        raw: Arc::new(x3f::RawImage { columns: 0, rows: 0, planes: [Vec::new(), Vec::new(), Vec::new()] }),
        foreign: Some(doc.clone()),
        doc: crate::DocId::new(),
        base: Default::default(),
        stand: 0,
    };
    let summary = doc.summary.clone();
    let handle = crate::docs::add(previews.doc, crate::docs::Entry { session: None, foreign: Some(doc.clone()), previews: Some(previews.clone()), cal: Some(cal.clone()), ..Default::default() });
    Doc {
        session: None,
        data: crate::docs::OpenedDoc {
        handle,
        previews: previews.facts(false),
        cal: Arc::new(cal.facts()),
        facts: Some(rawdev::RawFacts::of(&doc)),
        histograms,
        info: doc.info_rows.iter().map(|(k, v)| (k.clone(), v.clone().into())).collect(),
        full_size: doc.full_size,
        camera_mode: String::new(),
        saturation: 1.0,
        summary,
        start_values_from_spp: false,
        lr_start,
        lens_report: doc.lens_report(),
        apple_times: doc.apple.as_ref().map(|a| a.times()),
        prerendered: None,
        path: path.to_path_buf(),
        kind: crate::image_kind::of(path),
        damage: None,
        focal35: other_focal35(&doc),
        },
        cal,
        previews,
    }
}

/// Initial values from Lightroom: the settings taken over into the sidecar, otherwise its `crs:` fields (never the catalog).
/// Lightroom start values of an image (engine, when opening for an entry): Upright from Lightroom becomes our own straightening in the same mode
/// (Lightroom's solution is not read). A virtual copy starts from its own Lightroom settings, if it has any.
pub fn resolve_lr_start(loaded: &Doc, copy: Option<&str>) -> Option<Settings> {
    let own = copy.and_then(|k| loaded.previews.foreign.as_ref().and_then(|d| rawdev::lightroom::copy_settings(d, k)));
    let mut lr_s = own.or_else(|| loaded.lr_start.clone())?;
    if let Some(mode) = std::mem::take(&mut lr_s.raw.upright_from_lr).and_then(|m| match m {
        1 | 4 => Some(develop::upright::Mode::Auto),
        2 => Some(develop::upright::Mode::Level),
        3 => Some(develop::upright::Mode::Vertical),
        _ => None,
    }) {
        let ([fw, fh], cam) = (loaded.full_size, loaded.cal.orientation);
        let base = develop::geometry::Frame { angle: lr_s.crop_angle, ..develop::geometry::Frame::full_settings(&lr_s, fw, fh, cam) };
        let segs = develop::upright::detect(&loaded.previews.developed.lin, &base);
        match develop::upright::solve(&segs, &base, mode) {
            Ok(u) => develop::geometry::set_transform(&mut lr_s, u.angle, u.pv, u.ph, fw, fh, cam),
            Err(e) => crate::log(&format!("Upright from Lightroom: {e}")),
        }
    }
    Some(lr_s)
}

pub fn lightroom_start(doc: &RawDoc) -> Option<Settings> {
    rawdev::lightroom::initial_settings(doc)
}

/// 35 mm equivalent focal length of another photo: EXIF FocalLengthIn35mmFilm, else the real focal length times the
/// crop factor of the camera (lensfun database).
pub fn other_focal35(doc: &rawdev::RawDoc) -> Option<f32> {
    if let Some(f) = rawdev::host::get().focal_length_35mm(&doc.path).filter(|f| *f > 0) {
        return Some(f as f32);
    }
    let f = doc.info.exif.focal_length.filter(|f| f.is_finite() && *f > 0.0)?;
    let db = raw::lensfun::Database::try_active()?;
    let crop = db.camera(&doc.info.maker, &doc.info.model)?.crop;
    (crop > 0.0).then_some(f * crop)
}

/// The engine's part of `Job::MergePixels`: the new document of the merged photo `doc` with the pixels delivered for
/// the result `src`, opened like the photo (`None`: the pixels are gone, a newer result replaced them).
pub fn merged_document(doc: &rawdev::RawDoc, src: rawdev::merged::MergedSource, preview: bool, full: bool, meta: rawdev::merged::Meta, path: &std::path::Path, settings: &develop::Settings) -> Option<Doc> {
    let t = sysdirs::clock::Instant::now();
    let (preview, full) = rawdev::merged::take_delivered(src.file, &src.key, preview, full)?;
    doc.merged.as_ref()?;
    let new = doc.with_merged(preview.as_deref(), full.as_deref(), src, meta);
    let loaded = loaded_from_doc(new, path, settings, &|| true, t, std::time::Duration::ZERO);
    crate::log(&format!("hdr: new document {} in {:.0} ms", if full.is_some() { "with full resolution" } else { "preview" }, t.elapsed().as_secs_f64() * 1000.0));
    Some(loaded)
}

#[cfg(test)]
mod size_tests {
    #[test]
    fn too_large_message_round_trip() {
        let e = format!("{}: 200 MP, limit {} MP", super::TOO_LARGE_FOR_BROWSER, super::BROWSER_MAX_MP);
        assert_eq!(super::too_large_for_browser(&e), Some((200, super::BROWSER_MAX_MP)));
        assert_eq!(super::too_large_for_browser("Lässt sich nicht öffnen"), None);
    }
}
