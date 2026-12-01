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

/// Reads the header only (`dummy` decode, no pixel data) and refuses sizes above [`MAX_RAW_PIXELS`].
pub(crate) fn check_dimensions(decoder: &dyn rawler::decoders::Decoder, source: &RawSource, params: &RawDecodeParams) -> Result<()> {
    let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decoder.raw_image(source, params, true))).map_err(|_| Error::Rawler("panic in the decoder".into()))?.map_err(rl)?;
    match probe.width.checked_mul(probe.height) {
        Some(n) if n > 0 && n <= MAX_RAW_PIXELS => Ok(()),
        _ => Err(Error::Rawler(format!("implausible image size {}×{}", probe.width, probe.height))),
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
