//! Workaround `canon_sraw_black`: black level 0 for Canon sRAW/mRAW.
//!
//! - **Gap in rawler:** rawler gives Canon sRAW/mRAW (CR2, 3 channels) the black level of the mosaic data (e.g. 1023), but its YCbCr→RGB
//!   conversion already delivers black-subtracted values (median of the raw values ~500 < 1023).
//! - **Affected files:** Canon CR2 in sRAW or mRAW mode (e.g. 5D Mark II).
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler reports black level 0 (or subtracts consistently) for sRAW/mRAW.
//! - **Expiry test:** manual: with a CR2 sRAW (free file of raw.pixls.us, only if on disk) check rawler's `blacklevel`; with the correction
//!   the development matches the camera preview (5D Mark II: ΔE76 18 → 6).

/// Sets the black level of a Canon sRAW/mRAW to 0 and notes the correction.
pub(crate) fn correct(format: &str, channels: usize, black: &mut [f32], corrections: &mut Vec<&'static str>) {
    if format == "CR2" && channels == 3 {
        black.iter_mut().for_each(|v| *v = 0.0);
        corrections.push("Canon sRAW: Schwarzpunkt 0 statt rawler-Wert");
    }
}
