//! graineo addition: the ways of computing Sigma's Merrill base ([`SppEngine`]) and the stages in which they differ.
//!
//! A way of computing is one fixed chain of stages: preparation (black level, gains, defects, highlights, despeckle,
//! row offsets), tile noise reduction (with the sharpening image), colour matrix and ColorDQ. The ways differ only in
//! how two stages are executed – the patch fits of the row offset correction ([`x3f_sys::spp_blocks::Fits`]) and the tile
//! noise reduction ([`TileDenoiser`]) – never in the order of the stages or their parameters. The caller chooses the
//! way once ([`SppEngine`] in `SppRequest` and `spp_source`); below that the stages are objects, not `if gpu` branches
//! through the code.
//!
//! Rules for every stage implementation (the reference ones, the graphics card ones and later fast ones):
//! - **Footprint:** a stage states how far around a pixel it reads ([`TileDenoiser::footprint`]), so a part of the
//!   image computed with that margin equals the same part of the whole image exactly.
//! - **In place:** a stage overwrites its input when it is the last reader of it (the tile noise reduction works on
//!   the caller's buffer); a buffer someone else still reads is copied once, by its owner (a kept preparation,
//!   `SppSource::copy_for`), never inside a stage.

use super::{denoise_image, NoiseParams, Pipeline, SppSource, SppTileCache};
use x3f_spp_denoise::bilateral_simd::BilateralPrecision;
use x3f_sys::Control;

/// The way Sigma's Merrill base is computed, chosen once by the caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SppEngine {
    /// Bit-exact: every stage on the processor in the reference order (checked by `scripts/check.sh`).
    #[default]
    Reference,
    /// Visually indistinguishable from the reference (the application holds it to its criterion): row offset fits over
    /// row moments, tile noise reduction on the graphics card (feature `spp-gpu`). Where no card is usable (none,
    /// feature off, parameters the card does not implement, driver error) the processor tile stage computes, with the
    /// bilateral filter in f32 ([`BilateralPrecision::Fast`]).
    Fast,
}

// graineo: the tile grid and halo are defined with the tile layout in the SPP pipeline crate.
pub(crate) use x3f_spp_denoise::tiling::{TILE_GRID, TILE_HALO};

impl SppEngine {
    /// How the patch fits of the row offset correction are computed: the fast way over row moments on the processor
    /// (≈ 10 × faster than the reference and faster than fits on the graphics card, which needed an upload of the whole
    /// image and processor sums), the reference bit-exact.
    ///
    /// graineo: with the tile noise reduction on the card (feature `spp-gpu`) the fast way also computes despeckle and
    /// the row offsets there and keeps the prepared image on the card for the tiles (`Fits::Card`; the processor where
    /// the card cannot).
    pub(crate) fn offset_fits(self) -> x3f_sys::spp_blocks::Fits {
        match self {
            #[cfg(all(feature = "spp-gpu", not(target_arch = "wasm32")))]
            SppEngine::Fast if x3f_base::spp_switches::prepare_on_card() => x3f_sys::spp_blocks::Fits::Card,
            SppEngine::Fast => x3f_sys::spp_blocks::Fits::Moments,
            SppEngine::Reference => x3f_sys::spp_blocks::Fits::Processor,
        }
    }

    /// The arithmetic of the processor bilateral filter of this way (tiles and whole-image prefilter): f32 distances
    /// for the fast way (about twice as fast, visually identical), the bit-exact one for the reference.
    pub(crate) fn bilateral(self) -> BilateralPrecision {
        match self {
            SppEngine::Fast => BilateralPrecision::Fast,
            SppEngine::Reference => BilateralPrecision::Exact,
        }
    }

    /// The tile noise reduction of this way; `kept`: the photo's kept tile stand for the processor stages (filled or
    /// used, see [`SppTileCache`]).
    pub(crate) fn tiles<'a>(self, kept: Option<&'a mut SppTileCache>) -> Box<dyn TileDenoiser + 'a> {
        match self {
            #[cfg(all(feature = "spp-gpu", not(target_arch = "wasm32")))]
            SppEngine::Fast => Box::new(GpuTiles { fallback: ProcessorTiles { kept }, used: false }),
            _ => Box::new(ProcessorTiles { kept }),
        }
    }
}

/// The image the tile noise reduction works on: the prepared sensor image (interleaved RGB, `stride` floats per row)
/// of `size`, of which `active` (left, top, right, bottom) is the active area.
pub(crate) struct TileImage<'a> {
    pub data: &'a mut [f32],
    pub stride: usize,
    pub size: [usize; 2],
    pub active: [usize; 4],
    /// graineo: only this part (left, top, right, bottom) must be exact: the processor stage computes only the tiles
    /// it needs; the card computes the whole image (`None`: the whole image)
    pub only: Option<[usize; 4]>,
}

/// Sigma's tile noise reduction: 8 × 8 tiles with a halo, each through the stages of `Pipeline::process_tile`, blended
/// back into the image in place, then sharpened; returns the sharpening image "L". On error `image.data` is unchanged.
pub(crate) trait TileDenoiser {
    fn denoise(&mut self, image: TileImage<'_>, noise: &NoiseParams, pipeline: &Pipeline, control: Control<'_>) -> x3f_sys::Result<Vec<i16>>;

    /// Did the graphics card compute the last [`Self::denoise`]?
    fn used_gpu(&self) -> bool {
        false
    }

    /// How far around a pixel the stage reads (pixels): the tile halo. A tile's result depends only on its core and
    /// this margin.
    fn footprint(&self) -> usize {
        TILE_HALO
    }

    /// graineo: the noise reduction of a kept preparation without a processor copy of it, returning only the active
    /// area (`image.active`); `None` where the stage cannot (then the caller copies the preparation and calls
    /// [`Self::denoise`]). Same result as copying, [`Self::denoise`] and cropping.
    fn denoise_source(&mut self, _source: &SppSource, _image: SourceImage, _noise: &NoiseParams, _pipeline: &Pipeline, _control: Control<'_>) -> Option<x3f_sys::Result<Cropped>> {
        None
    }
}

/// The geometry of a kept preparation for [`TileDenoiser::denoise_source`]: `stride` floats per row, `size`, active
/// area (left, top, right, bottom).
#[derive(Clone, Copy)]
pub(crate) struct SourceImage {
    pub stride: usize,
    pub size: [usize; 2],
    pub active: [usize; 4],
}

/// The active area after the noise reduction (see [`TileDenoiser::denoise_source`]).
pub(crate) struct Cropped {
    pub data: Vec<f32>,
    pub sharp_l: Vec<i16>,
    pub width: usize,
    pub height: usize,
    pub resident: Option<crate::ResidentBase>,
}

/// The processor tile noise reduction (with the kept tile stand of the photo); bit-exact with the reference pipeline,
/// the bilateral filter's arithmetic comes from the pipeline (`Pipeline::set_bilateral`).
struct ProcessorTiles<'a> {
    kept: Option<&'a mut SppTileCache>,
}

impl TileDenoiser for ProcessorTiles<'_> {
    fn denoise(&mut self, image: TileImage<'_>, noise: &NoiseParams, pipeline: &Pipeline, control: Control<'_>) -> x3f_sys::Result<Vec<i16>> {
        denoise_image(image.data, image.stride, image.size, image.active, noise, pipeline, control, self.kept.as_deref_mut(), image.only)
    }
}

/// The tile noise reduction on the graphics card (f32); where the card cannot compute, the processor stage.
#[cfg(all(feature = "spp-gpu", not(target_arch = "wasm32")))]
struct GpuTiles<'a> {
    fallback: ProcessorTiles<'a>,
    used: bool,
}

#[cfg(all(feature = "spp-gpu", not(target_arch = "wasm32")))]
impl TileDenoiser for GpuTiles<'_> {
    fn denoise(&mut self, image: TileImage<'_>, noise: &NoiseParams, pipeline: &Pipeline, control: Control<'_>) -> x3f_sys::Result<Vec<i16>> {
        self.used = false;
        // graineo: the host's turn for the card, before the noise reduction locks its context (`x3f_base::gpu_host`)
        let Ok(_turn) = x3f_base::gpu_host::turn("Sigma noise reduction") else {
            return self.fallback.denoise(image, noise, pipeline, control);
        };
        match x3f_spp_denoise::gpu::denoise_image(image.data, image.stride, image.size, image.active, noise, pipeline, control) {
            Ok(sharp) => {
                self.used = true;
                Ok(sharp)
            }
            Err(x3f_sys::Error::Cancelled) => Err(x3f_sys::Error::Cancelled),
            Err(error) => {
                eprintln!("SPP GPU not usable, computing on the CPU: {error}");
                self.fallback.denoise(image, noise, pipeline, control)
            }
        }
    }

    fn used_gpu(&self) -> bool {
        self.used
    }

    /// The preparation goes up to the card once per photo (kept with it, see `SppSource::card`); every noise
    /// reduction then starts from it there and reads back only the active area. Only on the host's shared device.
    fn denoise_source(&mut self, source: &SppSource, image: SourceImage, noise: &NoiseParams, pipeline: &Pipeline, control: Control<'_>) -> Option<x3f_sys::Result<Cropped>> {
        self.used = false;
        // `X3F_SPP_KEPT_CARD=0`: the previous way (processor copy, upload per call), for comparisons
        static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *OFF.get_or_init(|| std::env::var("X3F_SPP_KEPT_CARD").as_deref() == Ok("0")) {
            return None;
        }
        // graineo: the host's turn for the card, before the kept preparation and the noise reduction lock theirs
        let _turn = x3f_base::gpu_host::turn("Sigma noise reduction").ok()?;
        let result = source.on_card(|kept| x3f_spp_denoise::gpu::denoise_kept(kept, image.stride, image.size, image.active, noise, pipeline, control))?;
        match result {
            Ok(c) => {
                self.used = true;
                let resident = c.card.map(|buffer| crate::ResidentBase { buffer, width: c.width, height: c.height });
                Some(Ok(Cropped { data: c.data, sharp_l: c.sharp_l, width: c.width, height: c.height, resident }))
            }
            Err(x3f_sys::Error::Cancelled) => Some(Err(x3f_sys::Error::Cancelled)),
            Err(error) => {
                eprintln!("SPP GPU (kept preparation) not usable, computing from a copy: {error}");
                None
            }
        }
    }
}
