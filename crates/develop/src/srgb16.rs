//! 16-bit sRGB <-> linear light for the stages that work on linear floats (retouching, local adjustments).
//!
//! The forward conversion is a table (one `powf` per 16-bit value, not per sample); the way back is exact for every
//! 16-bit value (test below), so a stage that leaves a sample alone can leave its 16-bit value alone without encoding
//! it again.

/// sRGB transfer of a 16-bit value to linear light.
pub(crate) fn to_linear(v: u16) -> f32 {
    let v = v as f32 / 65535.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// [`to_linear`] for every 16-bit value.
pub(crate) fn linear_lut() -> &'static [f32] {
    static LUT: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| (0..=u16::MAX).map(to_linear).collect())
}

/// Linear light to the sRGB-encoded 16-bit value (negative values to 0, above 1 to 65535).
pub(crate) fn to_srgb16(v: f32) -> u16 {
    let v = v.max(0.0);
    let s = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s.clamp(0.0, 1.0) * 65535.0).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Back to 16 bit, an untouched sample comes out as it went in: what lets a stage encode only what it changed.
    #[test]
    fn the_16_bit_round_trip_through_linear_light_is_exact() {
        let lut = linear_lut();
        let bad: Vec<u32> = (0..=u16::MAX as u32).filter(|&v| to_srgb16(lut[v as usize]) as u32 != v).collect();
        assert!(bad.is_empty(), "{} values change, first {:?}", bad.len(), &bad[..bad.len().min(5)]);
    }
}
