//! Workaround `value_maps`: DNG OpcodeList2 value maps (MapTable, MapPolynomial).
//!
//! - **Gap in rawler:** rawler does not run the opcodes of OpcodeList2, so the value maps (e.g. the curve of a lossy DNG) are not applied to
//!   the raw values.
//! - **Affected files:** DNG with MapTable or MapPolynomial in OpcodeList2 (Lightroom lossy DNG, some converters and phones).
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler applies OpcodeList2 maps itself (its raw values then already match ours: mean ΔE76 ≤ 1).
//! - **Expiry test:** manual: open a DNG with OpcodeList2 maps (e.g. `graineo-dev make-lossy-dng` output re-saved by Lightroom, or a free
//!   file of raw.pixls.us on disk) with `raw::RawFile::open` against rawler's `raw_image` plus `crate::dng_map`; unit
//!   tests of the map formulas: `cargo test -p raw dng_map`.

use rawler::decoders::{Decoder, WellKnownIFD};
use rawler::rawimage::RawImage;
use rawler::tags::DngTag;

use crate::{dng_map, Info};

/// DNG OpcodeList2 value maps (MapTable, MapPolynomial; e.g. the curve of a lossy DNG), which the decoder does not
/// run: applied to the raw values with the black and white levels of [`RawFile::linear`], see [`dng_map`].
pub(crate) fn apply_value_maps(dec: &dyn Decoder, image: &mut RawImage, info: &Info) {
    let Some(ifd) = dec.ifd(WellKnownIFD::VirtualDngRawTags).ok().flatten() else { return };
    let Some(entry) = ifd.get_entry(DngTag::OpcodeList2) else { return };
    let bytes = match &entry.value {
        rawler::formats::tiff::Value::Undefined(b) | rawler::formats::tiff::Value::Byte(b) => b,
        _ => return,
    };
    let maps = dng_map::parse(bytes);
    if maps.is_empty() {
        return;
    }
    let (w, h, cpp) = (info.width, info.height, info.channels.max(1));
    let mut data = image.data.as_f32().into_owned();
    if data.len() != w * h * cpp {
        return;
    }
    let (bw, bh, bc) = info.black_pattern;
    let black = |x: usize, y: usize, c: usize| -> f32 {
        if info.black.is_empty() {
            return 0.0;
        }
        let idx = ((y % bh.max(1)) * bw.max(1) + x % bw.max(1)) * bc.max(1) + c.min(bc.max(1) - 1);
        info.black.get(idx).copied().unwrap_or(info.black[0])
    };
    let white = |c: usize| -> f32 { info.white.get(c).or(info.white.first()).copied().unwrap_or(65535.0) };
    dng_map::apply(&maps, &mut data, w, h, cpp, &black, &white);
    image.data = rawler::rawimage::RawImageData::Float(data);
}
