//! Merrill ColorDQ lookup tables (moved here from `x3f-sys`'s `merrill` module; the tile step uses them).

use crate::wasm_fma::merrill::Fma as _;
use crate::{Error, Result};

/// Tanh LUT as the native one, with the tile step's fixed B={0.8,0.8,0.8}.
#[derive(Clone, Debug)]
pub struct ColorDq {
    tables: [Vec<i16>; 3],
    mask: usize,
}

impl ColorDq {
    #[allow(clippy::approx_constant)] // Native literals are not exact pi/2*pi.
    pub fn new(strengths: [f64; 3]) -> Result<Self> {
        let ratios = strengths.map(|v| v / 0.8);
        if !ratios.iter().all(|v| v.is_finite() && *v > 0.0) {
            return Err(Error::InvalidData("invalid Merrill ColorDQ strength"));
        }
        let step = (0.5 / ratios.into_iter().fold(0.0_f64, f64::max)) * 0.5;
        if !step.is_finite() || step <= 0.0 {
            return Err(Error::InvalidData("unsupported Merrill ColorDQ extent"));
        }
        // Rust's saturating cast agrees with ARM FCVTZS for this positive input.
        let requested = (6.2853 / step) as i32;
        let size = match requested {
            ..=512 => 512,
            ..=1024 => 1024,
            ..=2048 => 2048,
            ..=4096 => 4096,
            _ => 8192,
        };
        let mut tables = std::array::from_fn(|_| vec![0_i16; size]);
        for i in 0..size / 2 {
            let phase = step * i as f64;
            let window = if phase < 3.1416 {
                (phase.cos() + 1.0) * 0.5
            } else {
                0.0
            };
            for (table, strength) in tables.iter_mut().zip(strengths) {
                table[i] = ((strength * window).fma((0.8 * i as f64 / strength).tanh(), 0.5)
                    as i32) as i16;
            }
        }
        for table in &mut tables {
            for i in 1..size / 2 {
                table[size - i] = table[i].wrapping_neg();
            }
            table[size / 2] = table[size / 2 + 1];
        }
        Ok(Self {
            tables,
            mask: size - 1,
        })
    }

    /// Return the three signed lookup tables in RGB channel order.
    /// All tables have the same power-of-two length. The index mask is `len() - 1`.
    pub fn tables(&self) -> [&[i16]; 3] {
        self.tables.each_ref().map(Vec::as_slice)
    }

    /// The matrix and ColorDQ step, after its matrix multiply.
    /// The residual step that follows this operation bounds RGB to [0,32766].
    pub fn apply(&self, q: [f64; 3]) -> [f32; 3] {
        let residual = std::array::from_fn::<_, 3, _>(|c| {
            let i = ((q[c] + 1.5e-8) + 6755399441055744.0).to_bits() as i32;
            i.wrapping_sub(self.tables[c][i as usize & self.mask] as i32)
        });
        let mean = residual[0]
            .wrapping_add(residual[1].wrapping_shl(1))
            .wrapping_add(residual[2])
            >> 2;
        std::array::from_fn(|c| {
            (q[c] - self.tables[c][residual[c].wrapping_sub(mean) as usize & self.mask] as f64)
                as f32
        })
    }
}
