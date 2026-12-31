//! Sigma base: development via x3fuse-core (Apache-2.0, © 2026 Sang Lee;
//! based on Kalpanika x3f, BSD). Source: third_party/x3fuse-core.
//!
//! x3fuse-core contains a Merrill pipeline (preparation, noise reduction, colour). It works
//! at full resolution on the CPU (or the GPU) with neutral sliders.

use std::path::Path;

use x3f_core::{ColorEncoding, ColorMode, ProcessOptions, Reader};

use crate::Rgb16;

/// The way of computing Sigma's Merrill base: `Reference` (bit-exact, every stage on the processor; `scripts/check.sh`)
/// or `Fast` (visually indistinguishable by [`crate::visual_equivalence`]; graphics card where usable). Chosen once, in
/// the base key ([`crate::SppKey::engine`], from [`crate::Settings::spp_key`]); everything below follows the key.
pub use x3f_core::SppEngine;

/// The user's choice of the exact way (setting `sigmaEngine` = `"exact"`, applied by the application at start and on
/// change). Off by default: the fast way.
static EXACT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Choose the exact (bit-exact, slower) way for Sigma bases instead of the fast one (setting "Sigma: genau").
pub fn set_exact(on: bool) {
    EXACT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Has the user chosen the exact way?
pub fn exact_chosen() -> bool {
    EXACT.load(std::sync::atomic::Ordering::Relaxed)
}

/// The application's way of computing Sigma bases (preview, full view, export): fast unless the user chose the exact
/// way ([`set_exact`]) or the way of computing is `Reference` ([`pools::exec`]). Without the graphics card (setting "Grafikkarte verwenden" off, device lost, software
/// rendering) always the reference: the fast way would run its processor fallback, which is not faster than the
/// reference in a way worth a second result, so a session without card keeps the bit-exact result.
pub fn preferred_engine() -> SppEngine {
    engine(pools::gpu_allowed() && !exact_chosen() && pools::exec::mode() == pools::Exec::Fast)
}

/// `Fast` when `gpu`, otherwise `Reference` (measuring tools that compare the two).
pub fn engine(gpu: bool) -> SppEngine {
    if gpu {
        SppEngine::Fast
    } else {
        SppEngine::Reference
    }
}

fn color_mode(name: Option<&str>) -> Option<ColorMode> {
    Some(match name? {
        "SunsetRed" => ColorMode::SunsetRed,
        "ForestGreen" => ColorMode::ForestGreen,
        "FCYellow" => ColorMode::FCYellow,
        "Cinema" => ColorMode::Cinema,
        "TealAndOrange" => ColorMode::TealAndOrange,
        "Standard" | crate::settings::LINEAR_MODE => ColorMode::Standard,
        "Vivid" => ColorMode::Vivid,
        "Neutral" => ColorMode::Neutral,
        "Portrait" => ColorMode::Portrait,
        "Landscape" => ColorMode::Landscape,
        "FCBlue" => ColorMode::FCBlue,
        _ => return None,
    })
}

/// The file with its camera data (directory, embedded JPEG, properties, CAMF), without the RAW section.
fn open_meta(path: &Path) -> Result<Reader, String> {
    let t = sysdirs::clock::Instant::now();
    let mut r = Reader::open(path).map_err(|e| e.to_string())?;
    let t_open = t.elapsed();
    // The embedded JPEG provides the EXIF colour space, by which the source matrix is chosen (as in SPP).
    let _ = r.load_thumbnail_jpeg();
    let t_jpeg = t.elapsed();
    let _ = r.load_property_list();
    r.load_camf().map_err(|e| e.to_string())?;
    if std::env::var_os("X3F_SPP_TIMING").is_some() {
        eprintln!("SPP load file: {:.0?} (open {t_open:.0?}, JPEG {:.0?}, PROP+CAMF {:.0?})", t.elapsed(), t_jpeg - t_open, t.elapsed() - t_jpeg);
    }
    Ok(r)
}

/// The file with its camera data and the decoded RAW section (developing with x3fuse-core's own output).
fn open(path: &Path) -> Result<Reader, String> {
    let mut r = open_meta(path)?;
    let t = sysdirs::clock::Instant::now();
    r.load_raw().map_err(|e| e.to_string())?;
    if std::env::var_os("X3F_SPP_TIMING").is_some() {
        eprintln!("SPP decode RAW: {:.0?}", t.elapsed());
    }
    Ok(r)
}

fn options(mode: Option<&str>) -> ProcessOptions {
    ProcessOptions {
        color_encoding: ColorEncoding::Srgb,
        color_mode: Some(color_mode(mode).unwrap_or(ColorMode::AsShot)),
        spp_denoise: true,
        rgb_chroma_lut: Some(false),
        ..Default::default()
    }
}

/// Without a selected colour mode, "as shot" applies. If the camera was set to black and white or sepia (the RAW data is still
/// in colour), Sigma's processing has no mode for it; then "Standard" is used instead of failing entirely.
fn with_fallback_color_mode<T>(mode: Option<&str>, f: impl Fn(ColorMode) -> Result<T, String>) -> Result<T, String> {
    let chosen = color_mode(mode);
    match f(chosen.unwrap_or(ColorMode::AsShot)) {
        Err(e) if chosen.is_none() && e.contains("as-shot monochrome and sepia") => f(ColorMode::Standard),
        r => r,
    }
}

/// Full resolution, sRGB-encoded, 16 bit, with Sigma's pipeline (≈ 4 s).
pub fn render(path: &Path, mode: Option<&str>) -> Result<Rgb16, String> {
    let r = open(path)?;
    let img = with_fallback_color_mode(mode, |m| r.get_image(&ProcessOptions { color_mode: Some(m), ..options(mode) }).map_err(|e| e.to_string()))?;
    let (w, h) = (img.columns as usize, img.rows as usize);
    let mut data = Vec::with_capacity(w * h * 3);
    for row in 0..img.rows {
        data.extend_from_slice(&img.row(row)[..w * 3]);
    }
    Ok(Rgb16 { width: w, height: h, data })
}

/// DNG from x3fuse-core: linear data with embedded camera profiles per Sigma colour mode
/// (selectable in Lightroom), losslessly compressed.
/// `xmp`: Lightroom settings to embed (see [`crate::xmp`]).
pub fn write_dng(path: &Path, out: &Path, mode: Option<&str>, xmp: Option<String>) -> Result<(), String> {
    let r = open(path)?;
    let opts = ProcessOptions {
        color_encoding: ColorEncoding::None,
        color_mode: Some(color_mode(mode).unwrap_or(ColorMode::AsShot)),
        compress: true,
        xmp_packet: xmp,
        ..Default::default()
    };
    match r.dump_dng(out, &opts) {
        Ok(()) => Ok(()),
        // sd Quattro (H): x3fuse-core has no colour modes there → DNG without colour mode profiles
        Err(_) if crate::quattro::is_prepared(path) => {
            let r = open(path)?;
            r.dump_dng(out, &ProcessOptions { color_mode: None, ..opts }).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// SPP working image (via our addition to x3fuse-core): RGB counts after Sigma's
/// preprocessing, noise reduction, colour matrix of the colour mode and ColorDQ, before
/// tone curve and gamma, with neutral sliders. Basis for [`crate::render_counts`] (full resolution). Merrill: the
/// reference way (bit-exact); the fingerprint of `graineo-dev spphash`.
pub fn working(path: &Path, mode: Option<&str>) -> Result<crate::Linear, String> {
    working_with(path, mode, SppEngine::Reference)
}

/// [`working`] computed the way `engine` (`graineo-dev spphash --fast`: fingerprint of the fast way).
pub fn working_with(path: &Path, mode: Option<&str>, engine: SppEngine) -> Result<crate::Linear, String> {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    if crate::quattro::is_prepared(path) {
        return quattro_working(path, mode, engine, &cancel);
    }
    let request = MerrillRequest { mode, engine, sliders: x3f_core::SppNoiseSliders::NEUTRAL, ca: None, mono_mix: None, test_overrides: None, only: None };
    let w = merrill_base(path, &request, &cancel)?;
    Ok(crate::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w.width, height: w.height, data: w.data, detail: None })
}

/// What [`merrill_base`] computes (see `x3f_core::SppRequest`).
struct MerrillRequest<'a> {
    mode: Option<&'a str>,
    engine: SppEngine,
    sliders: x3f_core::SppNoiseSliders,
    ca: Option<&'a x3f_core::SppCaCorrection>,
    mono_mix: Option<[f64; 3]>,
    /// Test overrides of noise parameters (`x3f_core::SppRequest::test_overrides`), developer tools only
    test_overrides: Option<&'a str>,
    /// only this part of the base must be exact (`x3f_core::SppRequest::only`; x, y, width, height)
    only: Option<[usize; 4]>,
}

thread_local! {
    /// Did the last [`merrill_base`] on this thread start from a kept preparation?
    static LAST_KEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Did the graphics card compute the noise reduction of the last Merrill base (process-wide; the app's timing log asks
/// from another thread)? Set from what the computation reports (`SppWorking::used_gpu`).
static LAST_USED_GPU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Did the last Merrill base on this thread start from a kept preparation ([`crate::merrill_source`])? Such a base
/// is no measure of the whole computation (the app's self-measurement skips it). Ask on the same thread right after.
pub fn last_was_kept() -> bool {
    LAST_KEPT.with(|k| k.get())
}

/// The one way to Sigma's working image of a Merrill photo: the file's camera data, the kept preparation of the photo
/// ([`crate::merrill_source`], computed on first use from the session's decoded planes or the file), the noise
/// reduction (on the processor with the kept tile stand), the colour matrix and ColorDQ or the monochrome path.
/// Records the weight of the own highlight rebuild for the photo ([`crate::highlight_post`]).
fn merrill_base(path: &Path, request: &MerrillRequest<'_>, cancel: &std::sync::atomic::AtomicBool) -> Result<x3f_core::SppWorking, String> {
    // the GPU paths of x3fuse-core fail on silently discarded GPU work and take the processor (see `install_gpu_hooks`)
    crate::install_gpu_hooks();
    let mut r = open_meta(path)?;
    let mono = request.mono_mix.is_some();
    let started = sysdirs::clock::Instant::now();
    // the monochrome path computes the reference way
    let engine = if mono { SppEngine::Reference } else { request.engine };
    let kept = crate::merrill_source::prepared(path, &mut r, engine, cancel)?;
    LAST_KEPT.with(|k| k.set(!kept.computed));
    // the tile stand of the photo serves whichever processor tile stage runs (colour only)
    let mut tiles = (!mono).then(|| kept.take_tiles());
    let run = |m: x3f_core::ColorMode, tiles: Option<&mut x3f_core::SppTileCache>| {
        let req = x3f_core::SppRequest {
            color_mode: (!mono).then_some(m),
            engine,
            sliders: request.sliders,
            ca: request.ca,
            mono_mix: request.mono_mix,
            source: Some(&kept.prepared.source),
            tiles,
            // the kept preparation carries the highlight rebuild already
            highlight: None,
            test_overrides: request.test_overrides,
            only: request.only,
        };
        r.spp_base(req, cancel).map_err(|e| e.to_string())
    };
    // Without a selected colour mode, "as shot" applies; a camera set to black and white or sepia has no mode in
    // Sigma's processing: then "Standard" (see [`with_fallback_color_mode`])
    let chosen = color_mode(request.mode);
    let mut w = run(chosen.unwrap_or(ColorMode::AsShot), tiles.as_mut());
    if matches!(&w, Err(e) if chosen.is_none() && !mono && e.contains("as-shot monochrome and sepia")) {
        w = run(ColorMode::Standard, tiles.as_mut());
    }
    if let Some(tiles) = tiles {
        kept.keep_tiles(tiles);
    }
    let w = w?;
    LAST_USED_GPU.store(w.used_gpu, std::sync::atomic::Ordering::Relaxed);
    if w.used_gpu {
        pools::compute_path::note_card_work();
    }
    note_noise_reduction(w.used_gpu, mono, engine, started.elapsed());
    if !mono {
        if let Some(wt) = crate::merrill_highlights::weight_of(kept.prepared.source.highlight(), w.width, w.height) {
            crate::highlight_post::remember(path, wt);
        }
    }
    Ok(w)
}

/// The Merrill base in the list of computing steps: where its noise reduction ran, with the time of the whole base.
fn note_noise_reduction(card: bool, mono: bool, engine: SppEngine, time: std::time::Duration) {
    use pools::compute_path::{cause, ran, Cause};
    let stage = pools::Stage::SigmaNoise;
    let why = match (card, mono, engine) {
        (true, ..) => None,
        (_, true, _) => Some(Cause::Planned("black and white from Sigma's base")),
        (_, _, SppEngine::Reference) => Some(Cause::Planned("exact way chosen")),
        _ => Some(cause(stage)),
    };
    ran(stage, why, time);
}

/// SPP working image for a base key (colour mode + noise sliders, see
/// [`crate::Settings::spp_key`]): Sigma's noise reduction with the slider steps as in SPP, computed the way of
/// [`crate::SppKey::engine`]. With detail image "L" for the sharpness slider ([`crate::Linear::detail`]).
/// Never `Ok` with a picture without pixels ([`crate::Linear::check_filled`]).
pub fn working_key(path: &Path, key: &crate::SppKey, cancel: &std::sync::atomic::AtomicBool) -> Result<crate::Linear, String> {
    let lin = working_key_with(path, key, None, cancel, None)?;
    lin.check_filled()?;
    Ok(lin)
}

/// Can a part of the base of this key be computed on its own ([`window_key`])? Merrill colour bases whose steps after
/// the noise reduction work pixel by pixel: not Quattro or Classic (`key.prepared`), not black and white, without lens
/// profile, neural denoising, moved highlight sliders or the chroma prototype of the developer tools. Cheap (asked per
/// frame by the view's planner).
pub fn window_possible(_path: &Path, key: &crate::SppKey) -> bool {
    !key.prepared
        && !key.mono
        && key.ai == 0
        && key.wavelet.is_none()
        && key.lens.is_none()
        && !(key.highlight.on && !key.highlight.is_default())
        && std::env::var_os("GRAINEO_CHROMA_BM3D").is_none()
}

/// A part of the base of `key`: only the tiles of Sigma's noise reduction that the rectangle `rect` (x, y, width,
/// height of the base, clamped to it) needs are computed on the processor (the card computes the whole base, see
/// `x3f_core::SppRequest::only`); returns the rectangle and where it lies. Its values (and its detail image) equal the
/// same part of [`working_key`] bit for bit (test `window_equals_the_whole_base`). Only where [`window_possible`].
pub fn window_key(path: &Path, key: &crate::SppKey, rect: [usize; 4], cancel: &std::sync::atomic::AtomicBool) -> Result<(crate::Linear, [usize; 4]), String> {
    if !window_possible(path, key) {
        return Err("Ausschnitt der Basis für diese Einstellungen nicht möglich".into());
    }
    let whole = working_key_with(path, key, None, cancel, Some(rect))?;
    let (w, h) = (whole.width, whole.height);
    let (x0, y0) = (rect[0].min(w), rect[1].min(h));
    let (x1, y1) = ((rect[0] + rect[2]).min(w), (rect[1] + rect[3]).min(h));
    let r = [x0, y0, x1 - x0, y1 - y0];
    let mut data = Vec::with_capacity(r[2] * r[3] * 3);
    for y in y0..y1 {
        data.extend_from_slice(&whole.data[(y * w + x0) * 3..(y * w + x1) * 3]);
    }
    let detail = whole.detail.as_ref().map(|d| {
        let mut l = Vec::with_capacity(r[2] * r[3]);
        for y in y0..y1 {
            l.extend_from_slice(&d.l[y * w + x0..y * w + x1]);
        }
        std::sync::Arc::new(crate::sharpness::SharpDetail { l, base: d.base, scale: d.scale })
    });
    Ok((crate::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: r[2], height: r[3], data, detail }, r))
}

/// [`working_key`] with test overrides of the noise parameters (`key=value,…`, see `x3f_core::SppRequest::test_overrides`;
/// Merrill only). Developer tools only: neither the disk cache nor the kept tile stand knows them.
pub fn working_key_test(path: &Path, key: &crate::SppKey, overrides: &str, cancel: &std::sync::atomic::AtomicBool) -> Result<crate::Linear, String> {
    working_key_with(path, key, Some(overrides), cancel, None)
}

/// `only`: a part of the base that must be exact ([`window_key`]; `None`: the whole base).
fn working_key_with(path: &Path, key: &crate::SppKey, test: Option<&str>, cancel: &std::sync::atomic::AtomicBool, only: Option<[usize; 4]>) -> Result<crate::Linear, String> {
    // lens profile (distortion, vignetting): on the base without it
    if let Some(g) = &key.lens {
        let plain = crate::SppKey { lens: None, ..key.clone() };
        return working_key_with(path, &plain, test, cancel, None).map(|lin| crate::lens::correct_base(path, g, lin));
    }
    if crate::quattro::is_prepared(path) {
        return quattro_working_nr(path, key, cancel);
    }
    let s = key.sliders();
    // Black and white: grey base from the preprocessed layers (see crate::mono)
    if key.mono {
        let sliders = x3f_core::SppNoiseSliders { luma: s.luma, chroma: s.chroma, texture: [1.0, 1.0], banding: key.banding_position() };
        let mix = if key.mono_mix == [0; 3] { [0.33, 0.33, 0.34] } else { key.mono_mix.map(|m| f64::from(m) / 1000.0) };
        let request = MerrillRequest { mode: None, engine: SppEngine::Reference, sliders, ca: None, mono_mix: Some(mix), test_overrides: test, only: None };
        return Ok(crate::mono::base(merrill_base(path, &request, cancel)?));
    }
    // highlight sliders of the Merrill rebuild away from the middle: on the kept base, no new development
    // ([`crate::highlight_post`])
    if key.highlight.on && !key.highlight.is_default() && crate::highlight_rebuild::enabled_merrill() {
        let mut k0 = key.clone();
        k0.highlight = crate::HighlightSliders::new(0.5, 0.5);
        // without a known weight the base is developed here (the hook runs and leaves it), not read from the disk cache
        let known = crate::highlight_post::weight(path).is_some();
        let base = crate::highlight_post::base(path, &k0, || if known { crate::diskcache::working_key(path, &k0, cancel) } else { working_key_with(path, &k0, test, cancel, None) })?;
        let mut lin = (*base).clone();
        if let Some(Some(w)) = crate::highlight_post::weight(path) {
            crate::highlight_post::apply(&mut lin, &w, key.highlight.colour(), key.highlight.structure());
        }
        return Ok(lin);
    }
    // Lens correction (CA) as in SPP; off or without a profile → `None`, bit-identical as before.
    let ca = crate::lens::correction(path, &key.ca);
    let sliders = x3f_core::SppNoiseSliders { luma: s.luma, chroma: s.chroma, texture: key.texture_gains(), banding: key.banding_position() };
    let request = MerrillRequest { mode: key.mode.as_deref(), engine: key.engine, sliders, ca: ca.as_ref(), mono_mix: None, test_overrides: test, only };
    let w = merrill_base(path, &request, cancel)?;
    // Detail image "L" for the sharpness slider (Δ relative to sharpness 0, see crate::sharpness)
    let detail = crate::sharpness::SharpDetail { l: w.sharp_l, base: w.sharpen_base, scale: 1.0 };
    let mut data = w.data;
    // Prototype: `GRAINEO_CHROMA_BM3D=strength[,y]`: BM3D only on the colour of the
    // working image; only for graineo-dev comparisons. The disk cache does not know the variable,
    // so only together with `GRAINEO_NO_DISK_CACHE` (otherwise the result would end up under the
    // normal key).
    let proto = std::env::var_os("GRAINEO_NO_DISK_CACHE").and(std::env::var("GRAINEO_CHROMA_BM3D").ok());
    #[cfg(feature = "spp-gpu")]
    let prototype = proto.is_some();
    if let Some((strength, guided)) = proto.and_then(|v| {
        let (a, b) = v.split_once(',').map_or((v.as_str(), ""), |(a, b)| (a, b));
        Some((a.parse::<f32>().ok()?, b == "y"))
    }) {
        let t = sysdirs::clock::Instant::now();
        let control = x3f_core::Control::new(cancel)
            .with_denoise_backend(if key.engine == SppEngine::Fast { x3f_core::DenoiseBackend::Auto } else { x3f_core::DenoiseBackend::Cpu });
        let info = x3f_core::chroma_bm3d_rgb(&mut data, w.width, w.height, strength, guided, control)
            .map_err(|e| e.to_string())?;
        eprintln!("chroma BM3D strength {strength} {}: σ U/V {:.3}/{:.3}, {} {:.2?}",
            if guided { "(search on Y)" } else { "" }, info.sigma[0], info.sigma[1],
            if info.gpu { "GPU" } else { "CPU" }, t.elapsed());
    }
    // the counts as the tile noise reduction left them on the shared device: the output stage reads them there
    #[cfg(feature = "spp-gpu")]
    if let (Some(r), false, None) = (w.resident, prototype, only) {
        if r.width == w.width && r.height == w.height {
            crate::sigma_out_gpu::adopt(&data, r.buffer);
        }
    }
    Ok(crate::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w.width, height: w.height, data, detail: Some(std::sync::Arc::new(detail)) })
}

/// Quattro: in the middle position the noise reduction of the preparation is kept (first stage on the colour grid,
/// see [`crate::quattro_nr`]); changed sliders act as before via our own noise reduction.
fn quattro_working_nr(path: &Path, key: &crate::SppKey, cancel: &std::sync::atomic::AtomicBool) -> Result<crate::Linear, String> {
    if key.texture == crate::TEXTURE_NEUTRAL {
        return quattro_working_nr_base(path, key, cancel);
    }
    // Foveon detail bands after the noise reduction (Quattro and Classic, see crate::foveon_texture), on the base
    // without them, which is kept for the next move of the detail sliders
    let mut lin = before_texture(path, key, cancel)?;
    let (w, h) = (lin.width, lin.height);
    crate::foveon_texture::apply(&mut lin.data, w, h, key.texture_gains());
    Ok(lin)
}

/// The Quattro/Classic base without Foveon detail bands for `key`, kept once (the last photo and key whose detail
/// sliders moved): a move of only the detail sliders starts at the bands. Filled only once a detail slider is away
/// from neutral, so an ordinary opening holds nothing extra. Tied to the prepared file it came from (a new
/// preparation, e.g. after [`crate::quattro::forget`], computes it again).
fn before_texture(path: &Path, key: &crate::SppKey, cancel: &std::sync::atomic::AtomicBool) -> Result<crate::Linear, String> {
    type Entry = (std::path::PathBuf, crate::SppKey, std::sync::Weak<crate::quattro::Prepared>, std::sync::Arc<crate::Linear>);
    static KEPT: std::sync::Mutex<Option<Entry>> = std::sync::Mutex::new(None);
    let k0 = crate::SppKey { texture: crate::TEXTURE_NEUTRAL, ..key.clone() };
    let q = crate::quattro::prepared_for(path, key.engine, key.variant)?;
    let hit = KEPT.lock().unwrap().as_ref().filter(|(p, k, prep, _)| p == path && *k == k0 && std::sync::Weak::as_ptr(prep) == std::sync::Arc::as_ptr(&q)).map(|e| e.3.clone());
    let base = match hit {
        Some(b) => b,
        None => {
            // drop the previous entry before computing the next one (peak memory)
            *KEPT.lock().unwrap() = None;
            let b = std::sync::Arc::new(quattro_working_nr_base(path, &k0, cancel)?);
            *KEPT.lock().unwrap() = Some((path.to_path_buf(), k0, std::sync::Arc::downgrade(&q), b.clone()));
            b
        }
    };
    Ok((*base).clone())
}

fn quattro_working_nr_base(path: &Path, key: &crate::SppKey, cancel: &std::sync::atomic::AtomicBool) -> Result<crate::Linear, String> {
    // the preparation and the chain stop between their steps once the photo is left (`pools::abandon`)
    pools::abandon::scope(cancel, || quattro_working_nr_base_in(path, key, cancel))
}

fn quattro_working_nr_base_in(path: &Path, key: &crate::SppKey, cancel: &std::sync::atomic::AtomicBool) -> Result<crate::Linear, String> {
    let q = crate::quattro::prepared_for(path, key.engine, key.variant)?;
    if key.neutral_noise() {
        return finished(cancel, crate::quattro::counts_hl(&q, key.mode.as_deref(), key.binning, key.highlight));
    }
    pools::abandon::check()?;
    // high-ISO path: the sliders move from the preparation's result (see `crate::quattro::counts_with_sliders`)
    if let Some(lin) = crate::quattro::counts_with_sliders_hl(&q, key.mode.as_deref(), key.binning, key.nr, key.detail, key.highlight) {
        return finished(cancel, lin);
    }
    pools::abandon::check()?;
    // Classic: the chain again with the sliders (they act in its range-based reconstruction)
    if q.classic.is_some() {
        let [sw, sh] = q.stored_size.unwrap_or([q.raw.columns, q.raw.rows]);
        let mut lin = crate::classic_new::sliders::linear(path, &q.cal, sw, sh, key.nr, key.variant).ok_or("Classic-Kette mit Reglern nicht verfügbar")?;
        // reduced resolution with non-square pixels: to the output size like the prepared image
        if q.stored_size.is_some() {
            lin = crate::quattro::resample_linear(&lin, q.raw.columns, q.raw.rows);
        }
        return finished(cancel, crate::quattro::counts_from_linear(&q, &lin, key.mode.as_deref(), key.binning));
    }
    let mut lin = match q.classic.as_ref() {
        Some(l) => (**l).clone(),
        None => crate::linearize(&q.raw, &q.cal),
    };
    crate::denoise::denoise(&mut lin, &q.cal, key.sliders());
    finished(cancel, crate::quattro::counts_from_linear(&q, &lin, key.mode.as_deref(), key.binning))
}

/// The end of every Quattro/Classic base: the cancel flag is asked only after the computation, since the photo can be
/// left while the chain computes – the chain then stops early and leaves an empty picture (`pools::abandon`), which is
/// never a base. A base without pixels is refused for any other reason as well ([`crate::Linear::check_filled`]).
fn finished(cancel: &std::sync::atomic::AtomicBool, lin: crate::Linear) -> Result<crate::Linear, String> {
    if cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(pools::abandon::ABANDONED.into());
    }
    lin.check_filled()?;
    Ok(lin)
}

/// Quattro: working image from x3fuse-core's preprocessing (no SPP-accurate base; see
/// [`crate::quattro`]). The preprocessing itself cannot be cancelled, but is cached.
fn quattro_working(path: &Path, mode: Option<&str>, engine: SppEngine, cancel: &std::sync::atomic::AtomicBool) -> Result<crate::Linear, String> {
    let q = pools::abandon::scope(cancel, || crate::quattro::prepared(path, engine))?;
    finished(cancel, crate::quattro::counts(&q, mode, crate::Binning::Off))
}

/// The finished image of a Sigma photo at full resolution (16-bit sRGB, as the export), computed the way `engine`
/// from the base of `settings`. Returns whether the graphics card computed (Merrill: the noise reduction; Quattro: the
/// chain's card parts were allowed). For comparing the ways ([`crate::visual_equivalence`]); without the disk cache.
pub fn render_full(path: &Path, settings: &crate::Settings, engine: SppEngine) -> Result<(Rgb16, bool), String> {
    let settings = crate::Settings { sigma_engine: Some(engine), ..settings.clone() };
    let session = crate::Session::open(path).map_err(|e| e.to_string())?;
    let key = settings.spp_key(path);
    let lin = working_key(path, &key, &std::sync::atomic::AtomicBool::new(false))?;
    let used_gpu = if crate::quattro::is_prepared(path) { crate::quattro_hi::gpu::Exec::for_engine(engine).uses_card() } else { last_used_gpu() };
    let base = crate::session::SppBase::new(key, lin, path);
    let img = crate::session::full_from_base(&session.cal, &base, &settings).ok_or("settings do not use the Sigma base")?;
    Ok((img, used_gpu))
}

/// Did the graphics card compute the noise reduction of the last Merrill base (process-wide)?
pub fn last_used_gpu() -> bool {
    LAST_USED_GPU.load(std::sync::atomic::Ordering::Relaxed)
}

/// GPU adapter for the SPP noise reduction (or the reason why none is available).
/// Warm-up entry of the Sigma noise reduction and the Merrill preparation ([`pools::gpu_warm`]).
pub(crate) static GPU_WARM: pools::Warm = pools::Warm { label: "Sigma noise reduction", formats: &[pools::WarmFormat::Sigma], run: || {
    let _ = gpu_ready();
} };

/// The noise reduction's shaders, built aside like those of every path ([`pools::GpuPath`]).
static SETUP: pools::GpuPath<()> = pools::GpuPath::new("Sigma noise reduction");

/// May the noise reduction compute on the card now? `false` also while its shaders are still being compiled: that job
/// computes on the processor.
pub(crate) fn gpu_ready() -> bool {
    crate::install_gpu_hooks();
    SETUP.get(|_| gpu_adapter().map(drop).map_err(pools::NoDevice::Failed)).is_some()
}


pub fn gpu_adapter() -> Result<String, String> {
    // the noise reduction's device is the shared one only when the hooks are in place before its first use
    crate::install_gpu_hooks();
    x3f_core::spp_gpu_adapter()
}

/// Writes a lost GPU device of the Sigma noise reduction where it uses a device of its own (x3fuse-core without the
/// process's device; it computes on the processor by itself) to the card's log ([`pools::gpu_health`]). The shared
/// device is not touched: on it, a loss is the shared device's own. Cheap; called per frame.
pub fn sync_gpu_lost() {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if x3f_core::gpu_device_lost() && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        pools::gpu_health::note_foreign_loss("Sigma noise reduction", "device lost");
    }
}

/// Frees the cached GPU buffers of the noise reduction (≈ 0.9 GB), waiting for a running job (measurements; in the
/// app the memory book gives them back, see [`register_gpu_owner`]).
pub fn gpu_release() {
    x3f_core::spp_gpu_release();
}

/// The cached card buffers of the Merrill noise reduction (work buffers ≈ 0.9 GB, prefilter, readbacks) as one owner in
/// the device's memory book: given back after a while unused, under memory pressure and when another owner needs
/// room; the next noise reduction makes them again (tens of milliseconds).
struct NoiseCacheOwner;

impl pools::gpu_ledger::Evict for NoiseCacheOwner {
    fn resting(&self) -> Vec<pools::gpu_ledger::Resting> {
        x3f_core::spp_gpu_cached().map(|(bytes, used)| vec![pools::gpu_ledger::Resting { id: 0, used: sysdirs::clock::from_std(used), ahead: false, bytes, costly: false }]).unwrap_or_default()
    }

    fn evict(&self, _: u64) -> u64 {
        x3f_core::spp_gpu_release_if_idle()
    }
}

/// Registers [`NoiseCacheOwner`] with the book of `dev` (once; the noise reduction books its buffers there).
pub(crate) fn register_gpu_owner(dev: &pools::GpuDevice) {
    static OWNER: std::sync::OnceLock<std::sync::Arc<dyn pools::gpu_ledger::Evict>> = std::sync::OnceLock::new();
    OWNER.get_or_init(|| {
        let o: std::sync::Arc<dyn pools::gpu_ledger::Evict> = std::sync::Arc::new(NoiseCacheOwner);
        dev.ledger.register("Sigma noise reduction buffers", &o);
        o
    });
}

#[cfg(test)]
mod base_end_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn filled() -> crate::Linear {
        crate::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: 2, height: 1, data: vec![1.0; 6], detail: None }
    }

    /// The cancel flag is asked after the computation, and a picture without pixels is never a base.
    #[test]
    fn a_base_ends_only_with_pixels_and_without_cancel() {
        let go = AtomicBool::new(false);
        assert!(finished(&go, filled()).is_ok());
        let empty = crate::Linear { width: 0, height: 0, data: Vec::new(), ..filled() };
        assert!(finished(&go, empty).is_err());
        let short = crate::Linear { data: vec![1.0; 5], ..filled() };
        assert!(finished(&go, short).is_err());
        let left = AtomicBool::new(true);
        assert_eq!(finished(&left, filled()).err().as_deref(), Some(pools::abandon::ABANDONED));
    }

    /// Real file (only with `GRAINEO_TEST_QUATTRO_HI_PHOTO=<dp/sd Quattro X3F at ISO ≥ 400>`): the photo is left while
    /// the high-ISO chain computes (the cancel flag turns while the chain runs, after any check before it). The chain
    /// stops early with an empty picture; the base must end with an error, never with that picture (1.9.0-test.6:
    /// it became the base, was stored in the disk cache, and every opening crashed in the output stage).
    #[test]
    fn a_quattro_base_left_during_the_chain_is_no_base() {
        let Some(path) = std::env::var_os("GRAINEO_TEST_QUATTRO_HI_PHOTO").map(std::path::PathBuf::from).filter(|p| p.is_file()) else {
            eprintln!("GRAINEO_TEST_QUATTRO_HI_PHOTO not set, skipped");
            return;
        };
        let q = crate::quattro::prepared(&path, SppEngine::Fast).unwrap();
        assert!(q.full.is_some(), "the file takes the high-ISO chain");
        let cancel = AtomicBool::new(false);
        let r = pools::abandon::scope(&cancel, || {
            // left: as the job's flag turns while the chain computes
            cancel.store(true, Ordering::SeqCst);
            let lin = crate::quattro::counts(&q, None, crate::Binning::Off);
            assert_eq!((lin.width, lin.height), (0, 0), "the chain stops early for a left photo");
            finished(&cancel, lin)
        });
        assert!(r.is_err());
        // not left: a full base
        let lin = pools::abandon::scope(&AtomicBool::new(false), || crate::quattro::counts(&q, None, crate::Binning::Off));
        assert!(finished(&AtomicBool::new(false), lin).is_ok());
    }
}
