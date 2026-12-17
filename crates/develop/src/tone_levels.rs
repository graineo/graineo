//! Whites and blacks of Sigma photos: a levels step on the output tone table.
//!
//! Sigma's tone curve has no whites/blacks sliders of its own (contrast, shadows and highlights shape the curve). The
//! two sliders move the white and black point of the finished tone table instead: in display encoding (sRGB, the space
//! the shown values and a levels auto live in) the input range `[black, white]` is stretched linearly to `[0, 1]`:
//!
//! `out = (in − black) / (white − black)`, `white = 1 − WHITE_RANGE · whites`, `black = −BLACK_RANGE · blacks`.
//!
//! - whites +1 puts the white point at 0.5 (everything above clips to white), −1 at 1.5 (white becomes 0.67, darker);
//! - blacks −1 puts the black point at 0.1 (deeper blacks), +1 at −0.1 (black lifted to 0.09).
//!
//! The step is applied to the table after it is built, so Sigma's curve itself stays as it is: at whites = blacks = 0
//! the table is returned unchanged (the same `Arc`), which keeps the Sigma development bit-exact. The table is shared
//! by the processor and the card (both read the same `output_tone`), so both see the same levels.

use std::sync::{Arc, Mutex};

/// Input display value that becomes white at whites = +1 is `1 − WHITE_RANGE`.
pub const WHITE_RANGE: f64 = 0.5;
/// Input display value that becomes black at blacks = −1.
pub const BLACK_RANGE: f64 = 0.1;

/// Black and white point in display encoding (input values that map to 0 and 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    pub black: f64,
    pub white: f64,
}

impl Levels {
    /// The levels of the sliders (−1 … +1, clamped); `None` when both are neutral.
    pub fn of(whites: f32, blacks: f32) -> Option<Levels> {
        if whites == 0.0 && blacks == 0.0 {
            return None;
        }
        let (w, b) = (f64::from(whites).clamp(-1.0, 1.0), f64::from(blacks).clamp(-1.0, 1.0));
        Some(Levels { black: -BLACK_RANGE * b, white: 1.0 - WHITE_RANGE * w })
    }

    /// One display value through the levels (below the black point: 0; above white values > 1 are left to the caller).
    #[inline]
    pub fn map(&self, e: f64) -> f64 {
        ((e - self.black) / (self.white - self.black)).max(0.0)
    }

    /// One linear value (`white_ref` = display white) through the levels, in display encoding.
    pub fn map_linear(&self, y: f64, white_ref: f64) -> f64 {
        decode(self.map(encode((y / white_ref).max(0.0)))) * white_ref
    }

    /// `table` (linear values, `white_ref` = display white) with the levels applied to every entry; values are
    /// clamped to `ceiling` (the largest value the table may hold).
    pub fn apply(&self, table: &mut [u16], white_ref: f64, ceiling: u16) {
        for v in table.iter_mut() {
            *v = (self.map_linear(f64::from(*v), white_ref) + 0.5).clamp(0.0, f64::from(ceiling)) as u16;
        }
    }
}

fn encode(v: f64) -> f64 {
    if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn decode(e: f64) -> f64 {
    if e <= 0.04045 { e / 12.92 } else { ((e + 0.055) / 1.055).powf(2.4) }
}

/// The output tone table `lut` (linear 0 … 65535, the display white) with the whites/blacks of `whites`/`blacks`; the
/// same `Arc` when both are neutral. A few tables are kept (building one costs about a millisecond).
pub fn with_levels(lut: Arc<Vec<u16>>, whites: f32, blacks: f32) -> Arc<Vec<u16>> {
    let Some(l) = Levels::of(whites, blacks) else { return lut };
    type Entry = (Arc<Vec<u16>>, [u32; 2], Arc<Vec<u16>>);
    static CACHE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
    let key = [whites.to_bits(), blacks.to_bits()];
    if let Some((_, _, out)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(base, k, _)| Arc::ptr_eq(base, &lut) && *k == key) {
        return out.clone();
    }
    let mut table = (*lut).clone();
    l.apply(&mut table, 65535.0, u16::MAX);
    let out = Arc::new(table);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 8 {
        cache.remove(0);
    }
    // the base table is held in the entry, so its address cannot be reused by another table while it is cached
    cache.push((lut, key, out.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp() -> Arc<Vec<u16>> {
        Arc::new((0..65536u32).map(|i| i as u16).collect())
    }

    #[test]
    fn neutral_is_the_same_table() {
        let t = ramp();
        assert!(Arc::ptr_eq(&with_levels(t.clone(), 0.0, 0.0), &t));
        assert_eq!(Levels::of(0.0, 0.0), None);
    }

    #[test]
    fn end_points_follow_the_sliders() {
        assert_eq!(Levels::of(1.0, -1.0), Some(Levels { black: 0.1, white: 0.5 }));
        assert_eq!(Levels::of(-1.0, 1.0), Some(Levels { black: -0.1, white: 1.5 }));
        // clamped
        assert_eq!(Levels::of(3.0, 0.0), Levels::of(1.0, 0.0));
    }

    #[test]
    fn levels_stay_monotone_and_act_where_expected() {
        for (w, b) in [(0.5, 0.0), (-0.7, 0.0), (0.0, -0.8), (0.0, 0.6), (0.8, -1.0), (-1.0, 1.0)] {
            let t = with_levels(ramp(), w, b);
            assert!(t.windows(2).all(|p| p[1] >= p[0]), "monotone {w} {b}");
            let mid = 0.184 * 65535.0;
            let at = |y: f64| f64::from(t[y as usize]);
            if w > 0.0 {
                assert!(at(mid) > mid && t[65535] == 65535, "whites + brighten {w}");
                assert_eq!(at(65535.0 * 0.8), 65535.0, "whites + clip the top {w}");
            }
            if w < 0.0 {
                assert!(t[65535] < 65000, "whites − hold white back {w}");
            }
            if b < 0.0 {
                assert_eq!(t[300], 0, "blacks − deepen the darkest values {b}");
            }
            if b > 0.0 {
                assert!(t[0] > 0, "blacks + lift black {b}");
            }
        }
    }

    /// Display values map linearly between the end points (the levels act in display encoding).
    #[test]
    fn linear_in_display_encoding() {
        let l = Levels::of(0.4, -0.5).unwrap();
        for e in [0.1, 0.3, 0.5, 0.7] {
            let y = decode(e);
            let got = encode(l.map_linear(y, 1.0));
            assert!((got - (e - l.black) / (l.white - l.black)).abs() < 1e-9, "{e}");
        }
    }
}
