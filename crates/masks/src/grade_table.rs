//! Colour grading of a layer given as a 3D table by the caller (process 3 of `develop`: the same kernel as the global
//! colour grading). The table maps the encoded sRGB cube 0…1 to graded encoded sRGB; this crate only samples it, so
//! it does not depend on the grading kernel. Without a table a layer grades with the offsets of `correction::Extra`.
use std::sync::Arc;

/// Encoded sRGB cube → graded encoded sRGB, `n`³ grid points (red slowest, blue fastest), 3 values each.
#[derive(Clone, Debug, PartialEq)]
pub struct GradeTable {
    n: usize,
    data: Vec<f32>,
}

impl GradeTable {
    /// `data`: `n`³ × 3 values; `None` for a wrong length or fewer than 2 points per axis.
    pub fn new(n: usize, data: Vec<f32>) -> Option<Self> {
        (n >= 2 && data.len() == n * n * n * 3).then_some(Self { n, data })
    }
    pub fn n(&self) -> usize {
        self.n
    }
    // read by the GPU path only
    pub(crate) fn data(&self) -> &[f32] {
        &self.data
    }
    /// Trilinear lookup of an encoded colour. Values outside 0…1 are looked up at the nearest edge of the cube and keep
    /// their distance to it (continuous, no clipping of HDR values). The shader does the same (`gpu.wgsl`, `graded`).
    pub fn sample(&self, enc: [f32; 3]) -> [f32; 3] {
        let n = self.n;
        let e = enc.map(|v| v.clamp(0.0, 1.0));
        let f = e.map(|v| v * (n - 1) as f32);
        let i0 = f.map(|v| (v as usize).min(n - 2));
        let t = [f[0] - i0[0] as f32, f[1] - i0[1] as f32, f[2] - i0[2] as f32];
        let mut out = [0f32; 3];
        for (dr, wr) in [(0, 1.0 - t[0]), (1, t[0])] {
            for (dg, wg) in [(0, 1.0 - t[1]), (1, t[1])] {
                for (db, wb) in [(0, 1.0 - t[2]), (1, t[2])] {
                    let w = wr * wg * wb;
                    let k = (((i0[0] + dr) * n + i0[1] + dg) * n + i0[2] + db) * 3;
                    for c in 0..3 {
                        out[c] += w * self.data[k + c];
                    }
                }
            }
        }
        std::array::from_fn(|c| out[c] + (enc[c] - e[c]))
    }
}

/// Tables of the layers of one document, by layer index (`None` or missing: the layer grades with its offsets).
pub type GradeTables = [Option<Arc<GradeTable>>];

pub(crate) fn of(tables: &GradeTables, layer: usize) -> Option<&GradeTable> {
    tables.get(layer).and_then(|t| t.as_deref())
}
