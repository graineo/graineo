//! Non-Sigma RAWs (CR2/CR3/RAF/DNG/ARW …) in the Develop module: opening (placeholders for the
//! Sigma fields of [`Loaded`]), sidecar (XMP with `graineo:DevelopSettings`, virtual
//! copies), initial values from Lightroom edits, profile thumbnails and the controls that exist only for
//! these formats. The computation itself lives in `crates/rawdev`.

use std::path::Path;
use std::sync::{Arc, Mutex};

use develop::session::Preview;
use develop::Settings;
use eframe::egui;
use rawdev::RawDoc;

use crate::jobs::{Loaded, Previews};
use crate::lr;
use crate::sidecar::{Flag, Meta};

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
        sigma_wb_ev: Vec::new(),
        pending_sharpen: 0.0,
        exposure_gain: 1.0,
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

/// Opening for the app (background thread).
pub fn load(path: &Path, settings: &Settings, keep_going: &dyn Fn() -> bool) -> Result<Option<Loaded>, String> {
    // a finished image is decoded whole only where the planner computes at full resolution ahead; elsewhere a large
    // JPEG opens at a reduced size and other finished images give back their decoded full resolution
    load_with(path, settings, keep_going, crate::detail_plan::keep_decoded_full(&crate::detail_plan::plan()))
}

/// [`load`] for a grid or filmstrip tile: a large JPEG is decoded at a reduced size whatever the planner says (the tile
/// is a preview; 50 MP whole: 0.9–1.4 s on an M1 Pro).
pub fn load_for_tile(path: &Path, settings: &Settings, keep_going: &dyn Fn() -> bool) -> Result<Option<Loaded>, String> {
    load_with(path, settings, keep_going, false)
}

fn load_with(path: &Path, settings: &Settings, keep_going: &dyn Fn() -> bool, keep_full: bool) -> Result<Option<Loaded>, String> {
    let t0 = std::time::Instant::now();
    // Test hook (only with GRAINEO_DATA_DIR): GRAINEO_TEST_OPEN_DELAY_MS simulates a slow drive (e.g. the NAS)
    if let Some(ms) = crate::env::var_os("GRAINEO_DATA_DIR").and_then(|_| crate::env::var("GRAINEO_TEST_OPEN_DELAY_MS").ok()).and_then(|v| v.parse::<u64>().ok()) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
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
pub fn loaded_from_doc(doc: RawDoc, path: &Path, settings: &Settings, keep_going: &dyn Fn() -> bool, t0: std::time::Instant, t_open: std::time::Duration) -> Loaded {
    let t_orient = t0.elapsed();
    let v = &doc.preview;
    let data: Vec<f32> = v.px.iter().flat_map(|p| *p).collect();
    let lin = develop::Linear { mono: false, haze: None, toneq: None, width: v.w, height: v.h, data, detail: None };
    let factor = (doc.full_size[0] as f32 / v.w as f32).round().max(1.0) as usize;
    // a merged photo reaches `headroom` times the reference white: the histogram spans 0 … headroom, not 0 … 1
    let histograms = match doc.merged.as_ref().map(|m| m.meta.headroom).filter(|h| *h > 1.0) {
        Some(hr) => develop::layer_histograms(&develop::Linear { mono: false, haze: None, toneq: None, width: lin.width, height: lin.height, data: lin.data.iter().map(|v| v / hr).collect(), detail: None }, 256),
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
    };
    let summary = doc.summary.clone();
    Loaded {
        session: None,
        cal,
        previews,
        histograms,
        info: doc.info_rows.clone(),
        full_size: doc.full_size,
        camera_mode: String::new(),
        saturation: 1.0,
        summary,
        start_values_from_spp: false,
        lr_start,
        prerendered: None,
        path: path.to_path_buf(),
        kind: crate::image_kind::of(path),
        damage: None,
        focal35: crate::wide_angle_ui::other_focal35(&doc),
    }
}

/// Initial values from Lightroom: the settings taken over into the sidecar, otherwise its `crs:` fields (never the catalog).
pub fn lightroom_start(doc: &RawDoc) -> Option<Settings> {
    rawdev::lightroom::initial_settings(doc)
}

// ---------------------------------------------------------------------------------------------
// Sidecar

/// Sidecar: `NAME.xmp`; a JPEG/HEIC/TIFF next to a RAW with the same name gets
/// `NAME.JPG.xmp` (as in the library, [`library::xmp::path`]).
fn xmp_path(p: &Path) -> std::path::PathBuf {
    library::xmp::path_to(p)
}

/// Initial values per image (remembered on load): only what differs from them is saved.
static INITIAL_VALUES: Mutex<Vec<(std::path::PathBuf, Option<String>, Settings)>> = Mutex::new(Vec::new());

fn remember_start(p: &Path, copy_name: Option<&str>, s: &Settings) {
    let mut v = INITIAL_VALUES.lock().unwrap();
    v.retain(|(q, k, _)| !(q == p && k.as_deref() == copy_name));
    v.push((p.to_path_buf(), copy_name.map(str::to_string), s.clone()));
    if v.len() > 4096 {
        v.drain(..1024);
    }
}

/// Apply initial values (e.g. from Lightroom) if the image has no own settings yet.
pub fn set_start_values(p: &Path, copy_name: Option<&str>, s: &Settings) {
    remember_start(p, copy_name, s);
}

pub fn start_value(p: &Path, copy_name: Option<&str>) -> Option<Settings> {
    INITIAL_VALUES.lock().unwrap().iter().find(|(q, k, _)| q == p && k.as_deref() == copy_name).map(|(_, _, s)| s.clone())
}

fn meta_from(w: &library::xmp::Values) -> Meta {
    Meta { rating: w.stars, flag: Flag::from_i8(w.flag), label: w.label }
}

/// Load: (settings, rating, own settings present?). Photo of the library: from the library (the main store,
/// [`library::store`]); otherwise from the sidecar next to it.
pub fn load_settings(p: &Path, copy_name: Option<&str>) -> (Settings, Meta, bool) {
    if let Some(loc) = library::store::locate(p) {
        return load_from_library(p, loc, copy_name);
    }
    load_from_sidecar(p, copy_name)
}

fn meta_of(m: (u8, i8, u8)) -> Meta {
    Meta { rating: m.0, flag: Flag::from_i8(m.1), label: m.2 }
}

fn load_from_library(p: &Path, loc: (i64, bool), copy_name: Option<&str>) -> (Settings, Meta, bool) {
    let file = loc.0;
    let Some(m) = library::store::meta(file, copy_name) else {
        // a copy the library does not know
        return (Settings::default(), Meta::default(), false);
    };
    let meta = meta_of(m);
    let json = library::store::develop_at(p, Some(loc), copy_name).ok().flatten();
    if copy_name.is_none() {
        crate::develop_guard::note_loaded(p, json.as_deref());
    }
    let own = json.and_then(|j| serde_json::from_str::<Settings>(&j).ok());
    match (own, copy_name) {
        (Some(s), None) => {
            remember_start(p, None, &s);
            (s, meta, true)
        }
        (Some(s), Some(_)) => (s, meta, true),
        (None, copy) => (unedited(p, copy), meta, false),
    }
}

fn load_from_sidecar(p: &Path, copy_name: Option<&str>) -> (Settings, Meta, bool) {
    let xp = xmp_path(p);
    let (values, broken) = match library::xmp::read(&xp) {
        library::xmp::ReadResult::Ok(w) => (Some(w), false),
        library::xmp::ReadResult::Broken => (None, true),
        library::xmp::ReadResult::Missing => (None, false),
    };
    let _ = broken;
    if let Some(k) = copy_name {
        let copies = library::sidecar::read_copies(values.as_ref().and_then(|w| w.copies_json.as_deref()));
        let Some(copy) = copies.into_iter().find(|x| x.name == k) else {
            return (Settings::default(), Meta::default(), false);
        };
        let meta = Meta { rating: copy.stars, flag: Flag::from_i8(copy.flag), label: copy.label };
        return match copy.settings.and_then(|v| serde_json::from_value::<Settings>(v).ok()) {
            Some(s) => (s, meta, true),
            None => (Settings::default(), meta, false),
        };
    }
    let meta = values.as_ref().map(meta_from).unwrap_or_default();
    let json = library::xmp::read_develop(&xp).ok().flatten();
    crate::develop_guard::note_loaded(p, json.as_deref());
    match json.and_then(|j| serde_json::from_str::<Settings>(&j).ok()) {
        Some(s) => {
            remember_start(p, None, &s);
            (s, meta, true)
        }
        None => (unedited(p, None), meta, false),
    }
}

/// The settings of a photo (or virtual copy) without its own development: graineo's start values for its format
/// (`camera_defaults::unedited`); for a finished image they are remembered as its start values, so that showing it
/// stores nothing.
fn unedited(p: &Path, copy_name: Option<&str>) -> Settings {
    let s = crate::camera_defaults::unedited(p);
    if copy_name.is_none() && s != Settings::default() {
        remember_start(p, None, &s);
    }
    s
}

/// Save: development only if it differs from the initial values; rating always
/// (foreign XMP fields stay). Virtual copy: entry in `graineo:VirtualCopies`.
pub fn save_settings(p: &Path, copy_name: Option<&str>, s: &Settings, meta: &Meta) -> Result<(), String> {
    if let Some(local)=&s.local {local.validate()?;}
    // `readerFormat` mark of interpolated RAWs, whatever path set the reconstruction (editor, preset, paste, defaults)
    let mut marked = s.clone();
    rawdev::linear_highlights::mark(p, &mut marked);
    let s = &marked;
    // a library that cannot be asked right now is no reason to write a sidecar next to a photo of it
    if let Some(loc) = library::store::lookup(p).map_err(|e| crate::trf!("Bibliothek nicht erreichbar, nicht gespeichert: {e}", e = e))? {
        return save_to_library(p, loc, copy_name, s, meta);
    }
    save_to_sidecar(p, copy_name, s, meta)
}

/// Save into the library (in the background, [`library::store`]): development only if it differs from the initial
/// values, rating only on change. The sidecar next to the photo follows only if writing sidecars is on.
fn save_to_library(p: &Path, loc: (i64, bool), copy_name: Option<&str>, s: &Settings, meta: &Meta) -> Result<(), String> {
    let file = loc.0;
    let stored_json = library::store::develop_at(p, Some(loc), copy_name)?;
    // a development this version cannot read (newer version: unknown fields, masks) is never overwritten or removed
    // (`develop_guard.rs`), for originals and virtual copies alike; ratings are still saved below
    let blocked = crate::develop_guard::check(stored_json.as_deref());
    let s = Settings { view: develop::View::Developed, ..s.clone() };
    let new_meta = (meta.rating, meta.flag.as_i8(), meta.label);
    let old_meta = library::store::meta(file, copy_name);
    if let Some(k) = copy_name {
        if old_meta.is_none() {
            return Err(crate::trf!("Kopie „{k}“ fehlt in der Bibliothek", k = k));
        }
        let old: Settings = stored_json.as_deref().and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default();
        if old_meta != Some(new_meta) {
            library::store::set_meta(file, copy_name, new_meta);
        }
        if let Some(r) = crate::develop_guard::stop(blocked, copy_shown(p, &s)) {
            return r;
        }
        if old != s {
            let json = (s != Settings::default()).then(|| serde_json::to_string(&s)).transpose().map_err(|e| e.to_string())?;
            library::store::set_develop(file, copy_name, json);
        }
        return Ok(());
    }
    if old_meta.is_some_and(|m| m != new_meta) {
        library::store::set_meta(file, None, new_meta);
    }
    let start = start_value(p, None).unwrap_or_default();
    if let Some(r) = crate::develop_guard::stop(blocked, s == start || s == Settings::default()) {
        return r;
    }
    let stored = stored_json.as_deref().and_then(|j| serde_json::from_str::<Settings>(j).ok());
    if stored.as_ref() == Some(&s) || (stored.is_none() && s == start) {
        return Ok(());
    }
    let json = serde_json::to_string(&s).map_err(|e| e.to_string())?;
    library::store::set_develop(file, None, Some(json));
    Ok(())
}

/// Save into the sidecar next to a photo outside the library.
fn save_to_sidecar(p: &Path, copy_name: Option<&str>, s: &Settings, meta: &Meta) -> Result<(), String> {
    let xp = xmp_path(p);
    let s = Settings { view: develop::View::Developed, ..s.clone() };
    let mut w = match library::xmp::read(&xp) {
        library::xmp::ReadResult::Ok(w) => w,
        library::xmp::ReadResult::Missing => library::xmp::Values::default(),
        library::xmp::ReadResult::Broken => return Err(crate::trf!("{a} ist nicht lesbar und wird nicht überschrieben", a = xp.display())),
    };
    let now = library::now();
    if let Some(k) = copy_name {
        let mut copies = library::sidecar::read_copies(w.copies_json.as_deref());
        let Some(copy) = copies.iter_mut().find(|x| x.name == k) else { return Err(crate::trf!("Kopie „{k}“ fehlt in {a}", k = k, a = xp.display())) };
        // a development of a newer version stays (`develop_guard.rs`); the rating of the copy is still saved
        if let Err(e) = crate::develop_guard::check_value(copy.settings.as_ref()) {
            let new_meta = (meta.rating, meta.flag.as_i8(), meta.label);
            if (copy.stars, copy.flag, copy.label) != new_meta {
                (copy.stars, copy.flag, copy.label) = new_meta;
                w.copies_json = library::sidecar::copies_text(&copies);
                library::xmp::write(&xp, &w)?;
            }
            return crate::develop_guard::stop(Err(e), copy_shown(p, &s)).unwrap_or(Ok(()));
        }
        let old: Settings = copy.settings.clone().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        if old == s && (copy.stars, copy.flag, copy.label) == (meta.rating, meta.flag.as_i8(), meta.label) {
            return Ok(()); // unchanged: do not touch the file
        }
        copy.settings = (s != Settings::default()).then(|| serde_json::to_value(&s).unwrap_or_default());
        copy.stars = meta.rating;
        copy.flag = meta.flag.as_i8();
        copy.label = meta.label;
        w.copies_json = library::sidecar::copies_text(&copies);
        return library::xmp::write(&xp, &w);
    }
    // write the rating only if it has changed (otherwise the file stays untouched)
    let old_meta = (w.stars, w.flag, w.label);
    let new_meta = (meta.rating, meta.flag.as_i8(), meta.label);
    if old_meta != new_meta {
        (w.stars, w.flag, w.label) = new_meta;
        w.rating_time = Some(now);
        library::xmp::write(&xp, &w)?;
    }
    let stored_json = library::xmp::read_develop(&xp)?;
    let start = start_value(p, None).unwrap_or_default();
    // a development this version cannot read is never overwritten (`develop_guard.rs`); the rating is saved above
    if let Some(r) = crate::develop_guard::stop(crate::develop_guard::check(stored_json.as_deref()), s == start || s == Settings::default()) {
        return r;
    }
    let stored = stored_json.and_then(|j| serde_json::from_str::<Settings>(&j).ok());
    if stored.as_ref() == Some(&s) || (stored.is_none() && s == start) {
        return Ok(());
    }
    let json = serde_json::to_string(&s).map_err(|e| e.to_string())?;
    library::xmp::write_develop(&xp, Some(&json))
}

/// The settings a virtual copy shows when its own development is not readable: the defaults, for a Sigma X3F the
/// initial values of the file (see `sidecar::load_entry`). Saving them is no change of the user.
fn copy_shown(p: &Path, s: &Settings) -> bool {
    *s == Settings::default() || *s == crate::camera_defaults::unedited(p) || (crate::image_kind::of(p) == crate::image_kind::ImageKind::Foveon && *s == crate::sidecar::baseline(p))
}

// ---------------------------------------------------------------------------------------------
// Profiles (camera looks)

/// Title of a film profile pack (folder name of the Camera Raw settings → short German label).
pub fn package_title(group: &str) -> String {
    let g = group.trim_end_matches(" - profiles").trim_end_matches(" - Pro");
    let (brand, kind) = match g.strip_prefix("RNI FILMS 5 ") {
        Some(rest) => ("RNI Films 5", rest),
        None => return g.to_string(),
    };
    let kind = match kind {
        "BW" => crate::tr("Schwarzweiß"),
        "Negative" => crate::tr("Negativfilm"),
        "Slide" => crate::tr("Diafilm"),
        "Vintage" => "Vintage",
        "Instant" => crate::tr("Sofortbild"),
        a => a,
    };
    format!("{brand} · {kind}")
}

/// Installed film profiles (Camera Raw looks with an RGB table, e.g. RNI Films), grouped by pack:
/// (title of the pack, [(key, name, look value `film:<UUID>`)]).
pub fn film_profile_groups() -> Vec<(String, Vec<(String, String, String)>)> {
    let mut g: Vec<(String, String, Vec<(String, String, String)>)> = Vec::new();
    for p in raw::film_profile::visible_profiles().iter() {
        let look = crate::trf!("film:{a}", a = p.uuid);
        let entry = (format!("look:{look}"), p.name.clone(), look);
        match g.iter_mut().find(|(gr, _, _)| *gr == p.group) {
            Some((_, _, v)) => v.push(entry),
            None => g.push((p.group.clone(), package_title(&p.group), vec![entry])),
        }
    }
    g.into_iter().map(|(_, t, v)| (t, v)).collect()
}

/// Display name of a look (`camera/style`).
pub fn look_name(n: &str) -> String {
    if let Some(u) = n.strip_prefix("film:") {
        return raw::film_profile::by_uuid(u).map_or_else(|| crate::tr("Look (nicht verfügbar)").to_string(), |p| p.name);
    }
    if n == rawdev::learn::MATCHED_LOOK {
        return crate::tr("An Kamera-JPEG angleichen").to_string();
    }
    if n == rawdev::learn::LINEAR_LOOK {
        return crate::tr("Linear (Szene)").to_string();
    }
    let style = n.rsplit('/').next().unwrap_or(n);
    let s = match style {
        "faithful" | "natural" => crate::tr("Natürlich").to_string(),
        "bw" => crate::tr("Schwarzweiß").to_string(),
        "bw-high-contrast" => crate::tr("S/W Hochkontrast").to_string(),
        "bw-toned" => crate::tr("S/W getont").to_string(),
        "monotone" => crate::tr("Monoton").to_string(),
        "monotone-hard" => crate::tr("Monoton hart").to_string(),
        "monotone-soft" => crate::tr("Monoton weich").to_string(),
        "monochrome" => crate::tr("Monochrom").to_string(),
        "monochrome-ye" => crate::tr("Monochrom + Ye").to_string(),
        "positive-film" => crate::tr("Positivfilm").to_string(),
        "negative-film" => crate::tr("Negativfilm").to_string(),
        "vivid" => crate::tr("Lebendig").to_string(),
        "landscape" => crate::tr("Landschaft").to_string(),
        "cross-processing" => crate::tr("Cross-Entwicklung").to_string(),
        "high-saturation" => crate::tr("Hohe Sättigung").to_string(),
        "low-saturation" => crate::tr("Niedrige Sättigung").to_string(),
        "fine-detail" => crate::tr("Feindetail").to_string(),
        "unknown" => crate::tr("Unbekannt").to_string(),
        "pro-neg-std" => "Pro Neg. Std".to_string(),
        "acros-ye" => crate::tr("Acros + Ye").to_string(),
        s if s.starts_with("user") => {
            let (b, rest) = s.split_once('-').unwrap_or((s, ""));
            crate::trf!("Benutzer {a}{b}", a = b.trim_start_matches("user"), b = if rest.is_empty() { String::new() } else { format!(" ({})", rest.to_uppercase()) })
        }
        s => s.split('-').map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }).collect::<Vec<_>>().join(" "),
    };
    s
}

/// Key, title and subline of the profile card for a RAW. An unedited photo (empty look) is neutral; the
/// camera's look (picture style of the shot) is only mentioned in the subline and applied when chosen.
pub fn profile_card(doc: &RawDoc, s: &Settings) -> (String, String, String) {
    if let Some(path) = s.raw.camera_profile.as_deref().filter(|_| !s.film.is_active()) {
        let p = rawdev::render::camera_profile(path);
        let name = p.as_ref().map(|p| p.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
            std::path::Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or(path).to_string()
        });
        let sub = match &p {
            Some(p) => crate::trf!("Kameraprofil · {a}", a = p.camera),
            None => crate::tr("Kameraprofil nicht gefunden – Matrizen der Datei").into(),
        };
        return (format!("dcp:{path}"), name, sub);
    }
    match s.raw.look.as_str() {
        "" | "neutral" if !s.film.is_active() && doc.learned_look().is_some() => {
            let key = doc.learn_key.clone().unwrap_or_default();
            let meta = rawdev::learn::entries().iter().find(|(e, _)| e.key == key).and_then(|(_, m)| m.clone());
            let camera = doc.picture_style.as_ref().map(|b| b.model.trim().to_string()).unwrap_or_default();
            ("look:".into(), crate::learn_look_ui::learned_label(&key, &camera, meta.as_ref()), crate::tr("Standardentwicklung · gelernter Look dieser Kamera").into())
        }
        "" | "neutral" => (
            "look:".into(),
            "Neutral".into(),
            match (&doc.auto_look, &doc.picture_style) {
                (Some(n), _) => crate::trf!("Standardentwicklung · Kamera: {a}", a = look_name(n)),
                (None, Some(b)) => crate::trf!("Standardentwicklung · Kamera: {a} (kein Look)", a = look_name(&b.style)),
                (None, None) => crate::tr("Standardentwicklung").into(),
            },
        ),
        n if n.starts_with("film:") => {
            let package = raw::film_profile::by_uuid(&n[5..]).map(|p| package_title(&p.group));
            (format!("look:{n}"), if s.raw.look_name.is_empty() { look_name(n) } else { s.raw.look_name.clone() }, package.unwrap_or_else(|| s.raw.look_package.clone()))
        }
        n if n == rawdev::learn::MATCHED_LOOK => (
            format!("look:{n}"),
            look_name(n),
            if doc.matched_error().is_some() { crate::tr("Kein passendes Kamera-JPEG – neutral entwickelt") } else { crate::tr("Tonkurve dieses Fotos aus seinem Kamera-JPEG") }.into(),
        ),
        n if n == rawdev::learn::LINEAR_LOOK => (format!("look:{n}"), look_name(n), crate::tr("Ohne Kurve, Look, Schärfen, Entrauschen").into()),
        // a camera look stored by name that is neither in the data folder nor bundled (e.g. a personal style whose
        // file is missing): the photo develops neutral, say so instead of naming the look as if it acted
        n if n != rawdev::learn::IDENTITY_LOOK && rawdev::looks::source(n).is_none() => {
            (format!("look:{n}"), look_name(n), crate::tr("Kamera-Look nicht gefunden – neutral entwickelt").into())
        }
        n if doc.auto_look.as_deref() == Some(n) => (format!("look:{n}"), look_name(n), crate::tr("Wie Kamera · Kamera-Look").into()),
        n => (format!("look:{n}"), look_name(n), crate::tr("Kamera-Look").into()),
    }
}

/// Entries of the profile browser: (key, name, look value). "Neutral" is the default; the look matching the
/// shot's picture style comes right after it as "Wie Kamera: …" and is applied only on click.
pub fn profile_entries(doc: &RawDoc) -> Vec<(String, String, String)> {
    let mut v = vec![("look:".to_string(), "Neutral".to_string(), String::new())];
    if let Some(n) = &doc.auto_look {
        v.push((format!("look:{n}"), crate::trf!("Wie Kamera: {a}", a = look_name(n)), n.clone()));
    }
    for n in doc.looks.iter().filter(|n| doc.auto_look.as_ref() != Some(*n)) {
        v.push((format!("look:{n}"), look_name(n), n.clone()));
    }
    // tone curve matched per photo to the camera's rendering (every camera, also without a look of its own)
    if !doc.finished {
        let n = rawdev::learn::MATCHED_LOOK;
        v.push((format!("look:{n}"), look_name(n), n.to_string()));
        // linear scene rendering: what the sensor measured, as a starting point
        let n = rawdev::learn::LINEAR_LOOK;
        v.push((format!("look:{n}"), look_name(n), n.to_string()));
    }
    v
}

/// Camera profiles (DCP) installed for the photo's camera: (tile key `dcp:<reference>`, name, reference = file name, `raw::dcp::reference`).
pub fn camera_profile_entries(doc: &RawDoc) -> Vec<(String, String, String)> {
    if doc.finished || doc.apple.is_some() {
        return Vec::new();
    }
    raw::dcp::for_camera_cached(&doc.info.maker, &doc.info.model)
        .into_iter()
        .map(|(name, p)| {
            let r = raw::dcp::reference(&p);
            (format!("dcp:{r}"), name, r)
        })
        .collect()
}

/// Thumbnails for the profile browser: camera looks (`look:…`) and all films.
pub fn profile_thumbnails(doc: &RawDoc, settings: &Settings, modes: &[String]) -> Vec<(String, usize, usize, Vec<u8>)> {
    let mut out = Vec::new();
    let mut base = settings.clone();
    base.film.active = false;
    base.profile_amount = 1.0;
    let st = doc.small(&base, 240);
    for m in modes {
        let mut t = base.clone();
        if let Some(path) = m.strip_prefix("dcp:") {
            t.raw.look = String::new();
            t.raw.camera_profile = Some(path.to_string());
        } else if let Some(look) = m.strip_prefix("look:") {
            t.raw.look = look.to_string();
            t.raw.camera_profile = None;
        } else {
            continue;
        }
        let img = doc.render_stage(&st, &t);
        out.push((m.clone(), img.width, img.height, img.to_rgb8()));
    }
    let ids: Vec<&str> = modes.iter().filter(|m| !m.starts_with("look:") && !m.starts_with("dcp:")).map(String::as_str).collect();
    if !ids.is_empty() {
        let (scene, geo) = doc.film_scene(&st, settings);
        out.extend(develop::film::thumbnails(&scene, &settings.film, geo, Some(&ids)).into_iter().filter_map(|t| t.image.ok().map(|img| (t.stock.id.clone(), img.width, img.height, img.to_rgb8()))));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Controls

/// White balance presets: (value, icon, name).
const WB: [(&str, lr::Icon, &str); 8] = [
    ("as_shot", lr::Icon::Camera, "Wie Aufnahme"),
    ("auto", lr::Icon::Auto, "Automatisch"),
    ("daylight", lr::Icon::Sun, "Tageslicht"),
    ("cloudy", lr::Icon::Cloud, "Bewölkt"),
    ("shade", lr::Icon::Shade, "Schatten"),
    ("tungsten", lr::Icon::Bulb, "Kunstlicht"),
    ("fluorescent", lr::Icon::Tube, "Leuchtstofflampe"),
    ("flash", lr::Icon::Flash, "Blitz"),
];

/// Hint "Initial values from Lightroom" with reset (fixed row, only with Lightroom initial values).
pub fn lightroom_hint(ui: &mut egui::Ui, s: &mut Settings) {
    if !s.raw.from_lightroom {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(crate::tr("Startwerte aus Lightroom")).small().color(lr::TEXT_DIM()));
        crate::help::info(ui, "lr-start", "Startwerte aus Lightroom", &crate::help::RAW_LR_START);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(egui::Button::new(egui::RichText::new(crate::tr("Zurücksetzen")).small()).min_size(egui::vec2(0.0, 18.0))).clicked() {
                let view = s.view;
                *s = Settings { view, ..Settings::default() };
            }
        });
    });
}

/// Switch a section of the Edit tray on or off when its header switch moved (`was` → `now`), keeping older stored
/// switch fields where they still apply (`Settings::set_section_off`).
pub fn switch_section(s: &mut Settings, sec: develop::settings::Section, was: bool, now: bool) {
    if was != now {
        s.set_section_off(sec, now);
    }
}

/// Summary of the white balance fine adjustment of a RAW or finished image while folded: the values of its sliders.
fn wb_summary(doc: &RawDoc, s: &Settings) -> String {
    let (t, g) = doc.temp_tint(s);
    if doc.finished {
        let (rt, rg) = rawdev::wb::relative_from(t, g);
        format!("{:+.0} · {:+.0}", rt.round(), rg.round())
    } else {
        format!("{:.0} K · {:+.0}", t.round(), g.round())
    }
}

/// "White balance" section for RAWs and finished images: the preset list with the picker, temperature and tint
/// folded under "Feineinstellung". `wb_picker`: color picker active. `auto_tip`: tooltip of the automatic button in
/// the header. Returns whether that button was clicked.
pub fn white_balance(ui: &mut egui::Ui, s: &mut Settings, doc: &RawDoc, wb_picker: &mut bool, auto_tip: String) -> bool {
    use develop::settings::Section;
    let dr = develop::settings::RawAdjust::default();
    let changed = s.raw.wb_mode != dr.wb_mode;
    let was = s.bypass.off(Section::WhiteBalance);
    let mut off = was;
    let summary = wb_summary(doc, s);
    let head = crate::sections::Section::new("Weißabgleich").changed(changed).switch(&mut off).auto(crate::hist_block::Auto::WhiteBalance, auto_tip).show(ui, |ui| {
        // Finished images: only "As Shot" and "Auto" (illuminant presets make no sense there)
        let wb: Vec<&(&str, lr::Icon, &str)> = WB.iter().filter(|w| !doc.finished || matches!(w.0, "as_shot" | "auto")).collect();
        let items: Vec<(lr::Icon, &str)> = wb.iter().map(|(_, i, n)| (*i, *n)).collect();
        let selected = wb.iter().position(|(v, ..)| *v == s.raw.wb_mode);
        let (picked, picker) = lr::icon_select(ui, "wb-raw", "", &items, selected, (lr::Icon::Custom, "Eigener"), lr::Icon::Picker, *wb_picker, &lr::with_shortcut("Pipette: neutrale Bildstelle anklicken", "eyedropper"));
        if picker {
            *wb_picker = !*wb_picker;
            if *wb_picker {
                crate::photo_modes::activated(crate::photo_modes::Mode::WhiteBalance);
            }
        }
        if let Some(i) = picked {
            s.raw.wb_mode = wb[i].0.to_string();
            *wb_picker = false;
        }
        let custom = s.raw.wb_mode == "custom";
        lr::fold_summary(ui, "wb-fine", "Feineinstellung", &summary, custom, |ui| {
            // Moving one slider switches to "Eigener" (crate::slider_registry)
            crate::slider_registry::draw(ui, "white_balance.temperature", s, Some(doc));
            crate::slider_registry::draw(ui, "white_balance.tint", s, Some(doc));
        });
    });
    let reset = head.reset;
    switch_section(s, Section::WhiteBalance, was, off);
    if reset {
        s.raw.wb_mode = dr.wb_mode.clone();
    }
    head.action
}

/// "Tone" section for RAWs and finished images, "Automatisch" in its header.
pub fn tone(ui: &mut egui::Ui, s: &mut Settings, doc: &RawDoc) {
    use develop::settings::Section;
    let d = Settings::default();
    let changed = s.exposure != d.exposure
        || s.contrast != d.contrast
        || s.highlight != d.highlight
        || s.shadow != d.shadow
        || s.raw.whites != 0.0
        || s.raw.blacks != 0.0
        || s.hdr != d.hdr;
    let was = s.bypass.off(Section::Tone);
    let mut off = was;
    let head = crate::sections::Section::new("Tonwert").changed(changed).switch(&mut off).auto(crate::hist_block::Auto::Tone, crate::sections::api::auto_tip(crate::hist_block::Auto::Tone, "Tonwert automatisch")).show(ui, |ui| {
        for id in ["tone.exposure", "tone.contrast", "tone.highlights", "tone.shadows", "tone.whites", "tone.blacks"] {
            crate::slider_registry::draw(ui, id, s, Some(doc));
        }
        crate::hdr_output_ui::section(ui, s, rawdev::export::hdr_auto(doc));
    });
    let reset = head.reset;
    if head.action {
        doc.auto_tone(s);
    }
    switch_section(s, Section::Tone, was, off);
    if reset {
        s.exposure = 0.0;
        s.contrast = 0.0;
        s.highlight = 0.0;
        s.shadow = 0.0;
        s.raw.whites = 0.0;
        s.raw.blacks = 0.0;
        // the HDR row has no group heading of its own: the section header resets it
        s.hdr = d.hdr;
    }
}

/// "Presence" section for RAWs and finished images (1.7: a section of its own, pinned by default). Its switch also
/// switches dehaze off (`Bypass::dehaze`). Clarity and texture stand in "Details" since 1.8 ([`clarity_texture`]).
pub fn presence(ui: &mut egui::Ui, s: &mut Settings, doc: &RawDoc) {
    use develop::settings::Section;
    let d = Settings::default();
    let changed = s.vibrance != d.vibrance || s.saturation != d.saturation || s.dehaze != d.dehaze || s.sky_protect != d.sky_protect;
    let was = s.bypass.off(Section::Presence);
    let mut off = was;
    let reset = crate::sections::Section::new("Präsenz").changed(changed).switch(&mut off).show(ui, |ui| {
        for id in ["presence.dehaze", "presence.sky_protect", "presence.vibrance", "presence.saturation"] {
            crate::slider_registry::draw(ui, id, s, Some(doc));
        }
    }).reset;
    switch_section(s, Section::Presence, was, off);
    if reset {
        s.dehaze = d.dehaze;
        s.sky_protect = d.sky_protect;
        s.vibrance = 0.0;
        s.saturation = 0.0;
    }
}

/// Clarity and texture in the section "Details", right below the detail graph (1.8; until 1.7 in "Präsenz"). Other
/// cameras (`raw`) show both in percent; Sigma photos have clarity only, on its own scale as before.
pub fn clarity_texture(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&RawDoc>) {
    crate::slider_registry::draw(ui, "sharpening.clarity", s, doc);
    if doc.is_some() {
        crate::slider_registry::draw(ui, "sharpening.texture", s, doc);
    }
}

/// Is there a reconstruction of blown highlights for this photo? In the mosaic graineo decodes itself (Bayer/X-Trans
/// RAW) and, since 1.8, in RAWs that arrive already interpolated (linear DNG, Canon sRAW/mRAW).
pub fn recovery_available(doc: &RawDoc) -> bool {
    !doc.finished && doc.apple.is_none() && doc.merged.is_none() && matches!(doc.info.sensor, raw::Sensor::Bayer | raw::Sensor::XTrans | raw::Sensor::Linear)
}

/// The reconstruction choice (Standard · Große Flächen), in "Ausgebrannte Lichter".
/// `linear`: the RAW arrives interpolated (linear DNG, sRAW); there "Standard" leaves blown places as recorded.
pub fn recovery(ui: &mut egui::Ui, s: &mut Settings, linear: bool) {
    use develop::HighlightRecovery as H;
    let tips: [&str; 2] = if linear {
        ["Ausgebrannte Stellen bleiben wie aufgenommen", "Farbe ausgebrannter Stellen aus den Nachbarfarben und der Umgebung ergänzen"]
    } else {
        ["Ausgebrannte Stellen aus den Nachbarfarben ergänzen", "Für große ausgebrannte Flächen wie Himmel, Sonne oder Lampen"]
    };
    lr::labeled_segmented(
        ui,
        "Rekonstruktion",
        &mut s.raw.highlight_recovery,
        &[(H::Standard, "Standard"), (H::Segments, "Große Flächen")],
        lr::SegRow { tips: &tips, pad: 6.0, ..lr::SegRow::DEFAULT },
    );
    // marks edits that 1.7 would render differently (`readerFormat` 3)
    s.raw.linear_highlight_recovery = linear && !s.raw.highlight_recovery.is_standard();
    ui.add_space(6.0);
}

/// "Kalibrierung" in the Look tool below the intensity since 1.7, collapsed by default: for RAWs and finished images
/// (`sliders`) the primaries of the profile and the shadow tint; for every photo the colour chart correction (1.8,
/// [`chart_row`]). Returns whether "Einmessen …" was clicked.
pub fn calibration(ui: &mut egui::Ui, s: &mut Settings, sliders: bool) -> bool {
    let mut off = s.bypass.calibration;
    let calib_changed = s.raw.calibration.iter().any(|v| *v != 0.0) || s.chart.is_some();
    let mut measure = false;
    let reset_calib = crate::sections::Section::new("Kalibrierung").changed(calib_changed).switch(&mut off).show(ui, |ui| {
        if sliders {
            calibration_sliders(ui, s);
        }
        measure = chart_row(ui, s);
    }).reset;
    s.bypass.calibration = off;
    if reset_calib {
        s.raw.calibration = [0.0; 7];
        s.chart = None;
    }
    measure
}

/// The colour chart correction: its result (mean ΔE00 before → after) or "none", "Einmessen …" and, when set, a
/// button that removes it. Returns whether "Einmessen …" was clicked.
fn chart_row(ui: &mut egui::Ui, s: &mut Settings) -> bool {
    lr::subheading(ui, "Farbtafel");
    let mut measure = false;
    ui.horizontal(|ui| {
        let status = match &s.chart {
            Some(c) => crate::trf!("ΔE00 Ø {a} → {b}", a = format!("{:.1}", c.delta_e[0]), b = format!("{:.1}", c.delta_e[1])).to_string(),
            None => crate::tr("Keine").to_string(),
        };
        ui.label(egui::RichText::new(status).color(if s.chart.is_some() { lr::TEXT() } else { lr::TEXT_DIM() }));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if s.chart.is_some() {
                if lr::icon_button_hint(ui, lr::Icon::X, false, "Farbtafel-Korrektur entfernen") {
                    s.chart = None;
                }
                ui.add_space(lr::ITEM_GAP);
            }
            let b = lr::secondary_button(ui, None, "Einmessen …");
            lr::hover_tip(ui, &b, crate::tr("Korrektur aus dem Foto einer ColorChecker-Tafel (24 Felder) messen"));
            measure = b.clicked();
        });
    });
    measure
}

/// Primaries of the profile (hue and saturation of red, green, blue) and the shadow tint.
pub(crate) fn calibration_sliders(ui: &mut egui::Ui, s: &mut Settings) {
    for (name, key) in [("Rot", "red"), ("Grün", "green"), ("Blau", "blue")] {
        lr::subheading(ui, name);
        // ids of the register (slider_registry.rs): "calibration.red_hue" …
        let [hue, sat] = match key {
            "red" => ["calibration.red_hue", "calibration.red_saturation"],
            "green" => ["calibration.green_hue", "calibration.green_saturation"],
            _ => ["calibration.blue_hue", "calibration.blue_saturation"],
        };
        crate::slider_registry::draw(ui, hue, s, None);
        crate::slider_registry::draw(ui, sat, s, None);
    }
    ui.add_space((lr::SUBHEAD_GAP - ui.spacing().item_spacing.y).max(0.0));
    crate::slider_registry::draw(ui, "calibration.shadow_tint", s, None);
}

/// "S/W-Mischung" of RAWs and finished images: brightness per colour range when converting to grey (1.7: a section of
/// its own, as with Sigma).
pub fn bw_mix(ui: &mut egui::Ui, s: &mut Settings, off: &mut bool) {
    let changed = s.gray_mix.iter().any(|v| *v != 0.0);
    let reset = crate::sections::Section::new("S/W-Mischung").changed(changed).switch(off).show(ui, |ui| {
        for k in ["red", "orange", "yellow", "green", "aqua", "blue", "purple", "magenta"] {
            let id = crate::slider_registry::ENTRIES.iter().find(|e| e.id.strip_prefix("bw_layer_mix.") == Some(k)).map(|e| e.id);
            if let Some(id) = id {
                crate::slider_registry::draw(ui, id, s, None);
            }
        }
    }).reset;
    if reset {
        s.gray_mix = [0.0; 8];
    }
}

/// Noise brake (Off · Colour · Colour + grain) as a steps control right under the brightening sliders, Sigma and other
/// cameras. It always has its fixed place, so neither brightening (a slider, Auto) nor undoing it changes the
/// length of the panel; while the image is not brightened (`lifted`) it has no effect and is dimmed, but stays
/// adjustable. `hint` selects the help card (empty: Sigma/Fill Light).
pub fn noise_brake(ui: &mut egui::Ui, value: &mut develop::NoiseBrake, lifted: bool, hint: &str) {
    use develop::NoiseBrake as B;
    ui.scope(|ui| {
        if !lifted {
            ui.multiply_opacity(crate::lr::DIM_OPACITY());
        }
        lr::steps(ui, "Rauschbremse", value, &[(B::Off, "Aus"), (B::Color, "Farbe"), (B::ColorGrain, "Farbe + Korn")], B::Off, hint);
    });
}

/// Lens correction of non-Sigma photos – part of the "Lens corrections" section, laid out like the lens tools of other
/// raw converters: the lens on top, one line with the profile in use and "Ändern …", the on/off switch with lateral
/// colour, everything else folded under "Feineinstellung". Fixed heights, nothing jumps.
pub fn lens(ui: &mut egui::Ui, s: &mut Settings, doc: &RawDoc, ident: Option<&crate::lens_assign::Identity>) {
    let known = if doc.finished { Some(None) } else { doc.lens_source_known() };
    if known.is_none() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    let source = known.unwrap_or(Some("…"));
    let i = &doc.info;
    // finished images: lensfun, automatically off (camera/phone have usually corrected already)
    let status = doc.finished.then(|| doc.lens_status());
    let hand = ident.map(|id| lensprof::assign::source(&id.maker, &id.model, id.lens.as_deref(), s.raw.lens_profile.as_deref()));
    let hand = match hand {
        Some(lensprof::assign::Source::Photo(p)) if !p.is_empty() => Some(crate::tr("von Hand")),
        Some(lensprof::assign::Source::Rule(p)) if !p.is_empty() => Some(crate::tr("Vorgabe")),
        _ => None,
    };
    // 1. + 2.: lens and profile line
    let (line, tip, found) = match &status {
        Some(b) => match &b.profile {
            Some(p) => (format!("{}: lensfun", crate::tr("Profil")), p.clone(), true),
            None => (crate::tr("Kein Profil gefunden").to_string(), crate::tr(b.reason).to_string(), false),
        },
        None => match doc.lens_parts_known() {
            None => (format!("{}: …", crate::tr("Profil")), String::new(), true),
            Some((None, None)) => {
                let why = raw::lens::no_profile_reason(&i.maker, &i.model, i.exif.lens.as_deref());
                (crate::tr("Kein Profil gefunden").to_string(), crate::tr(why).to_string(), false)
            }
            Some((g, v)) => {
                let mut short = parts_short(g.as_deref(), v.as_deref());
                if let Some(h) = hand {
                    short = format!("{short} · {h}");
                }
                (format!("{}: {short}", crate::tr("Profil")), parts_tip(g.as_deref(), v.as_deref()), true)
            }
        },
    };
    lens_head(ui, &lens_label(&i.maker, &i.model, i.exif.lens.as_deref()), &line, &tip, found, ident.is_some());
    // 3.: switch and lateral colour
    let on = match &status {
        Some(b) => {
            let mut on = s.raw.lens_image.unwrap_or(b.default_on);
            ui.add_enabled_ui(b.profile.is_some(), |ui| {
                if lr::choice(ui, "Profil", &mut on, &[(false, "Aus"), (true, "An")], "") {
                    s.raw.lens_image = Some(on);
                }
            });
            on && b.profile.is_some()
        }
        None => {
            lr::choice(ui, "Profil", &mut s.raw.lens, &[(false, "Aus"), (true, "An")], "");
            s.raw.lens && source.is_some()
        }
    };
    ui.add_enabled_ui(on, |ui| {
        lr::switch_label(ui, &mut s.raw.lens_ca, "Farbquerfehler entfernen");
    });
    // 4.: fine adjustment, folded
    let d = develop::settings::RawAdjust::default();
    let changed = s.raw.lens_distortion != d.lens_distortion || s.raw.lens_vignette != d.lens_vignette || has_manual(s);
    fine_fold(ui, changed, |ui| {
        ui.add_enabled_ui(on, |ui| {
            crate::slider_registry::draw(ui, "lens.distortion", s, Some(doc));
            crate::slider_registry::draw(ui, "lens.vignetting", s, Some(doc));
        });
        manual(ui, s);
    });
    ui.add_space(4.0);
}

/// Lines 1 and 2 of the lens tools (Sigma and other cameras): the lens name, below it dimmed and left-aligned the
/// profile in use (`tip`: breakdown per part as a tooltip) and at the end of that row a small pencil that opens the
/// manual choice with search.
pub fn lens_head(ui: &mut egui::Ui, lens: &str, line: &str, tip: &str, _found: bool, can_choose: bool) {
    let w = ui.available_width();
    let max = ((w / 6.9).floor() as usize).max(12);
    let shown = mid_ellipsis(lens, max);
    let r = ui.add(egui::Label::new(egui::RichText::new(&shown).color(lr::TEXT())).sense(egui::Sense::hover()).truncate());
    if shown != lens {
        lr::hover_tip(ui, &r, lens);
    }
    let icon = 22.0;
    ui.allocate_ui_with_layout(egui::vec2(w, icon), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let room = ((w - icon - 6.0) / 6.4).floor() as usize;
        let shown = mid_ellipsis(line, room.max(10));
        let r = ui
            .allocate_ui_with_layout(egui::vec2(w - icon - 4.0, icon), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(w - icon - 4.0);
                ui.add(egui::Label::new(egui::RichText::new(&shown).small().color(lr::TEXT_DIM())).sense(egui::Sense::hover()).truncate())
            })
            .inner;
        let t = if tip.is_empty() && shown != line { line } else { tip };
        lr::hover_tip(ui, &r, t);
        if can_choose && lr::icon_button_sized(ui, lr::Icon::Pencil, false, "Profil wählen", egui::vec2(icon, icon), 13.0) {
            crate::lens_assign::request(crate::lens_assign::Request::Assign);
        }
    });
}

const FINE_KEY: &str = "lensFineOpen";
/// "Feineinstellung" open: read from the settings once, then kept in memory (the file is not read per frame).
static FINE_OPEN: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
/// Latest value waiting to be written; the writer holds the lock while writing, so the last change wins.
static FINE_PENDING: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

fn fine_open() -> bool {
    // tests share one settings file: the memory stays off there (as panel_memory.rs)
    *FINE_OPEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| !cfg!(test) && library::settings::value(FINE_KEY).as_bool().unwrap_or(false))
}

/// Keep the new state in memory and write it on a helper thread (the UI never waits for the file).
fn set_fine_open(open: bool) {
    *FINE_OPEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(open);
    if cfg!(test) {
        return;
    }
    *FINE_PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(open);
    std::thread::spawn(|| {
        let mut p = FINE_PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = p.take() {
            library::settings::set(FINE_KEY, serde_json::json!(v));
        }
    });
}

/// Folded subheading "Feineinstellung" (state kept in the settings, `lensFineOpen`); a dot after the title while
/// something inside differs from the standard.
pub fn fine_fold(ui: &mut egui::Ui, changed: bool, add: impl FnOnce(&mut egui::Ui)) {
    let mut open = fine_open();
    ui.add_space(4.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), lr::SUBHEAD_HEIGHT), egui::Sense::click());
    let p = ui.painter();
    let c = if resp.hovered() { lr::TEXT() } else { lr::SUBHEAD_LABEL() };
    // caret (as every fold row), then the title
    let text_rect = rect.with_min_x(lr::paint_fold_caret(p, rect.left(), rect.center().y, lr::FOLD_CARET_SIZE, open, c));
    lr::subheading_paint(p, text_rect, "Feineinstellung", c);
    if changed {
        // at the right end of the hairline: something inside differs from the standard
        p.circle_filled(egui::pos2(rect.right() - 4.0, rect.center().y), 3.0, lr::ACCENT());
    }
    lr::hover_tip(ui, &resp, if open { "Einklappen" } else { "Aufklappen" });
    if resp.clicked() {
        open = !open;
        set_fine_open(open);
    }
    if open {
        lr::fold_body(ui, lr::FOLD_INDENT, add);
    }
}

fn has_manual(s: &Settings) -> bool {
    s.raw.lens_manual_distortion != 0.0 || s.raw.lens_manual_ca_red != 0.0 || s.raw.lens_manual_ca_blue != 0.0
}

/// Name of the lens for the lens tools: the lens name of the file, for a fixed lens the camera's lens, otherwise
/// "Objektiv unbekannt".
pub fn lens_label(maker: &str, model: &str, lens: Option<&str>) -> String {
    match lens.map(str::trim).filter(|l| !l.is_empty()) {
        Some(l) => crate::cell_info::lens_label(l),
        None => match library::exif::fixed_lens_of(maker, model) {
            Some(f) => f.to_string(),
            None => crate::tr("Objektiv unbekannt").to_string(),
        },
    }
}

/// Short profile text: one kind ("lensfun", "Kamera", "Adobe LCP" …) or two joined ("Kamera + lensfun").
pub(crate) fn parts_short(g: Option<&str>, v: Option<&str>) -> String {
    let mut kinds: Vec<&str> = Vec::new();
    for x in [g, v].into_iter().flatten() {
        let k = source_kind(x).0;
        if !kinds.contains(&k) {
            kinds.push(k);
        }
    }
    kinds.iter().map(|k| crate::tr(k).to_string()).collect::<Vec<_>>().join(" + ")
}

/// Full breakdown for the tooltip: which part from which source, with the full profile name.
pub(crate) fn parts_tip(g: Option<&str>, v: Option<&str>) -> String {
    let part = |label: &str, x: &str| match source_kind(x) {
        (k, Some(n)) => format!("{}: {} – {n}", crate::tr(label), crate::tr(k)),
        (k, None) => format!("{}: {}", crate::tr(label), crate::tr(k)),
    };
    [g.map(|x| part("Verzeichnung", x)), v.map(|x| part("Vignettierung", x))].into_iter().flatten().collect::<Vec<_>>().join("\n")
}

/// Kind and name of a correction source text ("lensfun: X" → ("lensfun", X), "Olympus (eingebettet)" → ("Kamera", –)).
fn source_kind(t: &str) -> (&str, Option<&str>) {
    if let Some(n) = t.strip_prefix("lensfun: ") {
        return ("lensfun", Some(n));
    }
    if t.ends_with("(eingebettet)") || t.starts_with("DNG") {
        return ("Kamera", None);
    }
    match t.split_once(": ") {
        Some((k, n)) => (k, Some(n)),
        None => (t, None),
    }
}

/// Shorten in the middle to at most `max` characters ("Olympus M.Zuiko … 17mm f/1.2 Pro").
pub fn mid_ellipsis(t: &str, max: usize) -> String {
    let n = t.chars().count();
    if n <= max || max < 5 {
        return t.to_string();
    }
    let head = (max - 1) / 2;
    let tail = max - 1 - head;
    let a: String = t.chars().take(head).collect();
    let b: String = t.chars().skip(n - tail).collect();
    format!("{}…{}", a.trim_end(), b.trim_start())
}

/// Manual distortion and lateral color (inside "Feineinstellung"): act with or without a profile, on top of it.
fn manual(ui: &mut egui::Ui, s: &mut Settings) {
    for id in ["lens.manual_distortion", "lens.manual_fringe_red", "lens.manual_fringe_blue"] {
        crate::slider_registry::draw(ui, id, s, None);
    }
}

/// Noise reduction (`crs:` sliders) – part of the "Detail" section; first the optional neural denoising
/// ([`crate::ai_denoise_ui`]), then the classic sliders (they act on what it leaves).
pub fn noise(ui: &mut egui::Ui, s: &mut Settings, possible: bool, xtrans: bool, doc: Option<&rawdev::RawDoc>) {
    // the section header "Rauschen" resets these values (no subheading of its own, R4)
    crate::ai_denoise_ui::section(ui, s, doc);
    ui.add_enabled_ui(possible, |ui| {
        // the register dims the detail sliders while their amount is 0 (slider_registry.rs)
        for id in ["noise.raw_luminance", "noise.raw_luminance_detail", "noise.raw_color", "noise.raw_color_detail"] {
            crate::slider_registry::draw(ui, id, s, doc);
        }
        if xtrans {
            crate::slider_registry::draw(ui, "noise.false_color", s, doc);
        }
    });
    if !possible {
        ui.label(egui::RichText::new(crate::tr("Für dieses Format nicht verfügbar (bereits entwickelte Daten)")).small().color(lr::TEXT_DIM()));
    }
}

#[cfg(test)]
mod tests {
    use develop::Settings;

    /// Finished images start without noise reduction (decision of 10.12.2026); a stored development keeps its values,
    /// and showing an unedited photo stores nothing. RAWs start as before.
    #[test]
    fn finished_images_start_without_noise_reduction() {
        let dir = std::env::temp_dir().join(format!("graineo-finished-start-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let jpg = dir.join("a.jpg");
        image::RgbImage::from_pixel(32, 32, image::Rgb([120, 130, 140])).save(&jpg).unwrap();
        let (s, meta, own) = super::load_settings(&jpg, None);
        assert!(!own);
        assert_eq!((s.raw.nr_luma, s.raw.nr_color), (0.0, 0.0), "unedited finished image");
        assert_eq!(s, Settings::default().finished_start());
        // showing (saving the unchanged values) stores no development
        super::save_settings(&jpg, None, &s, &meta).unwrap();
        assert_eq!(library::xmp::read_develop(&super::xmp_path(&jpg)).unwrap(), None, "nothing stored for an unedited photo");
        // a stored development (made with the old start value 25) stays as it is
        let edited = Settings { exposure: 0.5, ..Settings::default() };
        assert_eq!(edited.raw.nr_color, 25.0);
        super::save_settings(&jpg, None, &edited, &meta).unwrap();
        let (back, _, own) = super::load_settings(&jpg, None);
        assert!(own);
        assert_eq!(back, edited, "stored development unchanged");
        // the reset and the slider defaults of finished images, RAWs unchanged
        assert_eq!(crate::sidecar::reset(develop::View::Developed, &jpg).raw.nr_color, 0.0);
        assert_eq!(crate::camera_defaults::unedited(std::path::Path::new("x.CR3")), Settings::default());
        assert_eq!(crate::camera_defaults::unedited(std::path::Path::new("x.X3F")), Settings::default());
        for e in ["heic", "tif", "png", "JPG"] {
            assert_eq!(crate::camera_defaults::unedited(std::path::Path::new(&format!("x.{e}"))).raw.nr_color, 0.0, "{e}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fine_fold_state_stays_in_memory() {
        // tests never touch settings.json; the state lives in memory
        super::set_fine_open(true);
        assert!(super::fine_open());
        super::set_fine_open(false);
        assert!(!super::fine_open());
    }

    /// Each calibration slider can be dragged on its own: dragging at any height moves at most one value, and every
    /// one of the seven values is reachable (1.7.0: the hue/saturation sliders of red, green and blue shared ids).
    #[test]
    fn calibration_sliders_move_independently() {
        use eframe::egui::{self, Event, PointerButton, RawInput};
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 700.0));
        let mut reached = [false; 7];
        for y in (0..700).step_by(3) {
            let ctx = egui::Context::default();
            let mut s = develop::settings::Settings::default();
            let (x, y) = (160.0, y as f32);
            let press = |pressed, pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            let frames = [
                vec![],
                vec![Event::PointerMoved(egui::pos2(x, y)), press(true, egui::pos2(x, y))],
                vec![Event::PointerMoved(egui::pos2(x + 30.0, y))],
                vec![Event::PointerMoved(egui::pos2(x + 60.0, y))],
                vec![press(false, egui::pos2(x + 60.0, y))],
            ];
            for (n, events) in frames.into_iter().enumerate() {
                let input = RawInput { time: Some(n as f64 / 60.0), predicted_dt: 1.0 / 60.0, screen_rect: Some(screen), events, ..Default::default() };
                let _ = ctx.run_ui(input, |ui| super::calibration_sliders(ui, &mut s));
            }
            let moved: Vec<usize> = (0..7).filter(|&i| s.raw.calibration[i] != 0.0).collect();
            assert!(moved.len() <= 1, "a drag at y {y} moved {moved:?}");
            if let [i] = moved[..] {
                reached[i] = true;
            }
        }
        assert_eq!(reached, [true; 7], "every calibration slider must be draggable");
    }
}
