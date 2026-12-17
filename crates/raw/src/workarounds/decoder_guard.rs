//! Workaround `decoder_guard`: size check before decoding and panics of the decoder caught.
//!
//! - **Gap in rawler:** rawler trusts the image size of the header (a damaged or hostile header allocates gigabytes before failing), and its
//!   decoders can panic; `RawLoader::decode` catches that, the decoder methods called directly do not.
//! - **Affected files:** damaged or hostile files of any format; truncated copies (aborted copy, card error).
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler checks plausible sizes and returns errors instead of panics on its decoder methods.
//! - **Expiry test:** manual: open a truncated copy and a copy with an inflated ImageWidth/ImageLength of a test RAW (own copy in a test
//!   folder) through rawler alone; while it panics or allocates, keep the guard.

use rawler::decoders::{Decoder, RawDecodeParams};
use rawler::rawimage::RawImage;
use rawler::rawsource::RawSource;

use crate::{rl, Error, Result};

/// Largest sensor raster decoded (width × height); the biggest current sensors are around 200 MP. Larger
/// sizes come from damaged or hostile headers and would allocate gigabytes before failing.
pub const MAX_RAW_PIXELS: usize = 400_000_000;

/// Marker of the error for an image too large for the browser's computing core (the engine and the interface search for
/// it in the error text: size and limit in megapixels follow, `engine::raw_open::too_large_for_browser`).
pub const TOO_LARGE_FOR_BROWSER: &str = "image too large for the browser";

/// Largest sensor raster (megapixels) a RAW file may have in the browser's computing core (WebAssembly: a fixed address
/// space of 4 GB). Estimated, not measured with a file of that size: the finished image of the same core takes 0.88 GiB
/// plus 0.030 GiB per megapixel at the export (`engine::raw_open::BROWSER_MAX_MP`, measured); a RAW holds its file and
/// its decoded sensor data on top (about 6 bytes per pixel), so 0.88 + 0.040 × 65 = 3.5 GiB, which leaves room for the
/// grid's previews. Measured fine: Foveon up to the sd Quattro H (about 26 MP per layer).
#[cfg(target_arch = "wasm32")]
const BROWSER_MAX_RAW_MP: u64 = 65;

/// Refuses a raster of `width` × `height` pixels above `limit_mp` megapixels with the [`TOO_LARGE_FOR_BROWSER`] error.
pub(crate) fn check_browser_limit(width: usize, height: usize, limit_mp: u64) -> Result<()> {
    let mp = (width as u64 * height as u64).div_ceil(1_000_000);
    if mp > limit_mp {
        return Err(Error::Rawler(format!("{TOO_LARGE_FOR_BROWSER}: {mp} MP, limit {limit_mp} MP")));
    }
    Ok(())
}

/// Is a raster of `width` × `height` within the browser core's limit ([`BROWSER_MAX_RAW_MP`])? Always on the desktop.
pub(crate) fn within_browser_memory(width: usize, height: usize) -> bool {
    #[cfg(target_arch = "wasm32")]
    return check_browser_limit(width, height, BROWSER_MAX_RAW_MP).is_ok();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (width, height);
        true
    }
}

/// Reads the header only (`dummy` decode, no pixel data) and refuses sizes above [`MAX_RAW_PIXELS`] (and, in the
/// browser's core, above its memory: [`BROWSER_MAX_RAW_MP`]).
pub(crate) fn check_dimensions(decoder: &dyn rawler::decoders::Decoder, source: &RawSource, params: &RawDecodeParams) -> Result<()> {
    let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decoder.raw_image(source, params, true))).map_err(|_| Error::Rawler("panic in the decoder".into()))?.map_err(rl)?;
    match probe.width.checked_mul(probe.height) {
        Some(n) if n > 0 && n <= MAX_RAW_PIXELS => {}
        _ => return Err(Error::Rawler(format!("implausible image size {}×{}", probe.width, probe.height))),
    }
    #[cfg(target_arch = "wasm32")]
    check_browser_limit(probe.width, probe.height, BROWSER_MAX_RAW_MP)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The error names size and limit in the form the interface's message reads.
    #[test]
    fn browser_limit_error_carries_size_and_limit() {
        assert!(check_browser_limit(8000, 8000, 65).is_ok(), "64 MP is within the limit");
        let e = check_browser_limit(10_000, 10_000, 65).unwrap_err().to_string();
        assert!(e.contains(TOO_LARGE_FOR_BROWSER) && e.ends_with("100 MP, limit 65 MP"), "{e}");
    }
}

/// rawler's decode with the size check before it; panics of the decoder become errors.
pub(crate) fn decode_rawler(decoder: &dyn Decoder, source: &RawSource, params: &RawDecodeParams) -> Result<RawImage> {
    check_dimensions(decoder, source, params)?;
    // rawler catches panics in `decode`, but not in the decoder directly → catch them ourselves
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decoder.raw_image(source, params, false)))
        .map_err(|_| Error::Rawler("panic in the decoder".into()))?
        .map_err(rl)
}
