//! graineo addition (Apache-2.0, like the x3fuse-core code it was taken from): the Merrill SPP render.
//!
//! Formerly `x3f-sys/src/process/spp.rs` with its stages and the `spp_base` / `spp_source` entry points. The render
//! is composed of the low-level building blocks of `x3f-sys` (`x3f_sys::spp_blocks`: preparation, calibration,
//! output tables) and the tiled noise reduction of `x3f-spp-denoise`. `x3f-core` sends every conversion with
//! `ProcessingOptions::spp_denoise` here ([`get_image_controlled`]); `x3f-sys` itself no longer renders SPP.
//!
//! Like `x3f-sys`, the entry points take the raw `*mut x3f_t` of a loaded data set; `x3f-core` owns the reader and
//! is the safe interface.

use x3f_sys::sysabi as libc;
use x3f_sys::{x3f_area16_t, x3f_color_encoding_t, x3f_get_wb, x3f_image_levels_t, x3f_t, Control, ProcessingOptions};

mod render;
pub use render::{ResidentBase, SppEngine, SppSource, SppTileCache, SppWorking};
pub use x3f_sys::{SppCaCorrection, SppNoiseSliders};

#[cfg(test)]
mod dispatch_tests;

/// The SPP conversion of a Merrill photo (`options.spp_denoise`) with the contract of
/// `x3f_sys::get_image_controlled`: the same checks in the same order, the image in `image` (its buffer freed and
/// cleared on error or cancellation).
///
/// # Safety
/// Inputs obey the same ownership and valid image contracts as `x3f_sys::get_image_controlled`.
#[allow(clippy::too_many_arguments)]
pub unsafe fn get_image_controlled(
    x3f: *mut x3f_t,
    image: *mut x3f_area16_t,
    ilevels: *mut x3f_image_levels_t,
    encoding: x3f_color_encoding_t,
    crop: libc::c_int,
    fix_bad: libc::c_int,
    denoise: libc::c_int,
    apply_sgain: libc::c_int,
    wb: *mut libc::c_char,
    options: ProcessingOptions,
    control: Control<'_>,
) -> x3f_sys::Result<x3f_sys::ProcessingInfo> {
    control.check()?;
    if x3f.is_null() || image.is_null() {
        return Err(x3f_sys::Error::InvalidData("missing processing image"));
    }
    let result = unsafe { render_checked(x3f, image, ilevels, encoding, crop, fix_bad, denoise, apply_sgain, wb, options, control) };
    let result = control.check().and(result);
    if result.is_err() {
        unsafe {
            libc::free((*image).buf);
            (*image).buf = std::ptr::null_mut();
            (*image).data = std::ptr::null_mut();
        }
    }
    result?;
    Ok(x3f_sys::ProcessingInfo { highlight_scale: 1.0, shoulder_ceiling: 1.0 })
}

/// The request checks and colour mode resolution in front of the render (formerly at the head of
/// `x3f-sys`'s `get_image_impl`).
#[allow(clippy::too_many_arguments)]
unsafe fn render_checked(
    x3f: *mut x3f_t,
    image: *mut x3f_area16_t,
    ilevels: *mut x3f_image_levels_t,
    encoding: x3f_color_encoding_t,
    crop: libc::c_int,
    fix_bad: libc::c_int,
    denoise: libc::c_int,
    apply_sgain: libc::c_int,
    mut wb: *mut libc::c_char,
    options: ProcessingOptions,
    control: Control<'_>,
) -> x3f_sys::Result<()> {
    if !options.spp_denoise {
        return Err(x3f_sys::Error::InvalidData("x3f-spp only renders SPP conversions"));
    }
    if control.denoise_options != x3f_sys::DenoiseOptions::default() {
        return Err(x3f_sys::Error::InvalidData("SPP denoising requires default denoise options"));
    }
    if options.rgb_chroma_lut == Some(true) {
        return Err(x3f_sys::Error::InvalidData(
            "SPP processing cannot combine with RGB chroma LUT recovery; select one pipeline",
        ));
    }
    render::validate_mode(
        encoding,
        options.cineon,
        denoise,
        control.denoise_backend,
        unsafe { x3f_sys::spp_blocks::is_merrill_model(x3f) },
        &unsafe { x3f_sys::spp_blocks::merrill_resolution_string(x3f) },
    )?;
    if wb.is_null() {
        wb = unsafe { x3f_get_wb(x3f) };
    }
    let resolved = if let Some(mode) = options.color_mode {
        // validate_mode admits only rendered colour encodings without Cineon, as colour modes require
        control.check()?;
        Some(unsafe { x3f_sys::resolve_color_mode(x3f, mode) }?)
    } else {
        None
    };
    unsafe {
        render::render(x3f, image, ilevels, encoding, crop != 0, fix_bad != 0, apply_sgain != 0, wb, control, resolved.as_ref())
    }
}

/// graineo addition: what [`spp_base`] computes. One request for every kind of SPP working image (colour or
/// monochrome, processor or graphics card, noise sliders, Foveon detail, CA correction), with an optional kept
/// preparation and tile stand of the photo.
pub struct SppRequest<'a> {
    /// Colour mode; `None`: the legacy matrix of the as-shot setting (no colour mode resolved)
    pub color_mode: Option<x3f_sys::ColorMode>,
    /// The way of computing ([`SppEngine`]): the bit-exact reference or the fast way (graphics card where usable,
    /// `SppWorking::used_gpu` tells), visually indistinguishable from the reference.
    pub engine: SppEngine,
    /// Noise sliders luminance and colour (0…1 in quarter steps, 0.5 = SPP's middle position) and Foveon detail gains
    pub sliders: SppNoiseSliders,
    /// Chromatic aberration correction as in SPP (`None` = without, bit-identical to the result before it existed)
    pub ca: Option<&'a SppCaCorrection>,
    /// Monochrome working image with this B/W mix (`m_ColorMixing`, SPP default 0.33/0.33/0.34) instead of colour
    pub mono_mix: Option<[f64; 3]>,
    /// The kept preparation of the photo ([`spp_source`]), made the same way (`gpu`; monochrome: processor)
    pub source: Option<&'a SppSource>,
    /// The kept tile stand of the photo for the processor noise reduction (filled or used, see [`SppTileCache`])
    pub tiles: Option<&'a mut SppTileCache>,
    /// The application's highlight reconstruction for a preparation computed here (without `source`); a kept
    /// preparation brings its own result
    pub highlight: Option<x3f_sys::HighlightHook>,
    /// Test overrides of noise parameters (`key=value,…`, see `render::apply_test_overrides`); only for the developer
    /// tools (rarely active paths, sensitivity tests), never in the application: the caches do not know them
    pub test_overrides: Option<&'a str>,
    /// graineo: only this part of the working image (x, y, width, height of the active area) must be exact: the
    /// processor tile noise reduction computes only the tiles it needs, every other value of the result is unspecified
    /// (the card computes the whole image). `None`: the whole image. The part equals the same part of the whole result
    /// bit for bit.
    pub only: Option<[usize; 4]>,
}

/// graineo addition (not part of x3fuse-core): the SPP working image of a Merrill photo before the tone curve and
/// output matrix – RGB counts (f32, interleaved) of the active area after Sigma's preparation, noise reduction,
/// colour matrix and ColorDQ (colour), or grey counts after Sigma's monochrome noise reduction and base sharpening
/// (monochrome), with the detail image "L" of the sharpening. Expects loaded CAMF, PROP and thumbnail sections and,
/// without `request.source`, the loaded RAW section.
///
/// # Safety
/// `x3f` must be a valid, loaded Merrill data set.
pub unsafe fn spp_base(x3f: *mut x3f_t, request: SppRequest<'_>, control: Control<'_>) -> x3f_sys::Result<SppWorking> {
    let wb = unsafe { x3f_get_wb(x3f) };
    if let Some(mix) = request.mono_mix {
        return unsafe { render::mono_working(x3f, wb, control, request.sliders, mix, request.source, request.highlight) };
    }
    let resolved = match request.color_mode {
        Some(mode) => Some(unsafe { x3f_sys::resolve_color_mode(x3f, mode) }?),
        None => None,
    };
    unsafe {
        render::working(
            x3f,
            wb,
            true,
            true,
            control,
            resolved.as_ref(),
            request.engine,
            request.sliders,
            request.ca,
            request.source,
            request.tiles,
            request.highlight,
            request.test_overrides,
            request.only,
        )
    }
}

/// graineo addition: the preparation of a Merrill photo for [`spp_base`] (see [`SppSource`]) for the way of
/// computing `engine` (the reference's is also the one of the monochrome path), with the application's highlight
/// reconstruction `highlight` (its result: `SppSource::highlight`).
/// Expects loaded CAMF, RAW, PROP and thumbnail sections.
///
/// # Safety
/// `x3f` must be a valid, loaded Merrill data set.
pub unsafe fn spp_source(
    x3f: *mut x3f_t,
    engine: SppEngine,
    highlight: Option<x3f_sys::HighlightHook>,
    control: Control<'_>,
) -> x3f_sys::Result<SppSource> {
    let wb = unsafe { x3f_get_wb(x3f) };
    unsafe { render::source(x3f, wb, engine, highlight, control) }
}

