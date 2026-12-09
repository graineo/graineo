//! improved-aesthetic (C. Schuhmann, Apache-2.0): a small MLP on the CLIP ViT-L/14 image vector that predicts the
//! mean aesthetic rating (about 1–10) people gave photos (SAC, LAION-Logos, AVA). No ratings of the user needed:
//! the general fallback of the personal scorer.
//!
//! - Input: the normalized L/14 vector of [`VectorModel::ClipL14`] (computed by the one vector job).
//! - Network: five linear layers 768 → 1024 → 128 → 64 → 16 → 1 without activations (dropout only in training),
//!   so it is one affine map in effect; kept as layers to stay identical to the reference numerically.
//! - Weights: `sac+logos+ava1-l14-linearMSE.pth` in the module `clip-l14`, a PyTorch zip archive. No pickle is run:
//!   the file is pinned by its SHA-256, so the archive entries `data/0` … `data/9` are read as the raw little-endian
//!   f32 tensors they are, in the fixed order and shapes of [`LAYERS`] (taken once from the file's pickle record);
//!   every entry must have exactly the expected size.

use std::path::Path;

use super::{AestheticScorer, ScorerInput};
use crate::image_vectors::VectorModel;

/// File of the MLP in the module folder of `clip-l14`.
pub const MLP_FILE: &str = "sac+logos+ava1-l14-linearMSE.pth";

/// Scorer ID (`aesthetic_score.scorer`).
pub const ID: &str = "improved:openai/clip-vit-large-patch14";

/// Version of the stored values: weights file and preprocessing.
const VERSION: &str = "sac+logos+ava1-l14@6934dd8";

/// (out, in) of each linear layer; the archive holds weight then bias of each, `data/0` … `data/9`.
const LAYERS: [(usize, usize); 5] = [(1024, 768), (128, 1024), (64, 128), (16, 64), (1, 16)];

struct Linear {
    out: usize,
    inn: usize,
    w: Vec<f32>,
    b: Vec<f32>,
}

/// The loaded improved-aesthetic MLP.
pub struct ImprovedAesthetic {
    layers: Vec<Linear>,
}

impl ImprovedAesthetic {
    /// From the module folder of `clip-l14`.
    pub fn load_dir(dir: &Path) -> Result<ImprovedAesthetic, String> {
        Self::load(&dir.join(MLP_FILE))
    }

    pub fn load(file: &Path) -> Result<ImprovedAesthetic, String> {
        let zip = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let entry = |i: usize, n: usize| -> Result<Vec<f32>, String> {
            let b = crate::module::zip_entry(&zip, &format!("/data/{i}"), 16 << 20)?;
            if b.len() != n * 4 {
                return Err(format!("{MLP_FILE}: data/{i} has {} bytes, expected {}", b.len(), n * 4));
            }
            Ok(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
        };
        let mut layers = Vec::with_capacity(LAYERS.len());
        for (k, &(out, inn)) in LAYERS.iter().enumerate() {
            layers.push(Linear { out, inn, w: entry(2 * k, out * inn)?, b: entry(2 * k + 1, out)? });
        }
        Ok(ImprovedAesthetic { layers })
    }

    /// The MLP of the installed module (`None`: module not installed or file unreadable).
    pub fn installed() -> Option<ImprovedAesthetic> {
        let dir = VectorModel::ClipL14.folder()?;
        Self::load_dir(&dir).map_err(|e| eprintln!("aesthetic improved: {e}")).ok()
    }

    /// Predicted rating of one normalized L/14 vector.
    pub fn score(&self, v: &[f32]) -> f32 {
        let mut x: Vec<f64> = v.iter().map(|&a| a as f64).collect();
        for l in &self.layers {
            if x.len() != l.inn {
                return f32::NAN;
            }
            x = (0..l.out).map(|o| l.b[o] as f64 + l.w[o * l.inn..(o + 1) * l.inn].iter().zip(&x).map(|(w, a)| *w as f64 * a).sum::<f64>()).collect();
        }
        x.first().copied().unwrap_or(f64::NAN) as f32
    }
}

impl AestheticScorer for ImprovedAesthetic {
    fn id(&self) -> String {
        ID.into()
    }
    fn version(&self) -> String {
        VERSION.into()
    }
    fn input(&self) -> ScorerInput {
        ScorerInput::Vector(VectorModel::ClipL14)
    }
    fn score_vectors(&self, v: &[&[f32]]) -> Vec<f32> {
        v.iter().map(|x| self.score(x)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip (stored) with the ten tensors of a tiny affine MLP whose result is easy to compute.
    fn archive(values: impl Fn(usize, usize) -> Vec<f32>) -> Vec<u8> {
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        for (k, &(out, inn)) in LAYERS.iter().enumerate() {
            entries.push((format!("archive/data/{}", 2 * k), values(out, inn).iter().flat_map(|x| x.to_le_bytes()).collect()));
            entries.push((format!("archive/data/{}", 2 * k + 1), vec![0u8; out * 4]));
        }
        stored_zip(&entries)
    }

    /// A minimal zip archive with stored (uncompressed) entries.
    fn stored_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let (mut z, mut central) = (Vec::new(), Vec::new());
        for (name, data) in entries {
            let local = z.len() as u32;
            z.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            z.extend_from_slice(&[20, 0, 0, 0, 0, 0]);
            z.extend_from_slice(&[0; 8]);
            z.extend_from_slice(&(data.len() as u32).to_le_bytes());
            z.extend_from_slice(&(data.len() as u32).to_le_bytes());
            z.extend_from_slice(&(name.len() as u16).to_le_bytes());
            z.extend_from_slice(&0u16.to_le_bytes());
            z.extend_from_slice(name.as_bytes());
            z.extend_from_slice(data);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&local.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd = z.len() as u32;
        let n = entries.len() as u16;
        z.extend_from_slice(&central);
        z.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        z.extend_from_slice(&[0, 0, 0, 0]);
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(central.len() as u32).to_le_bytes());
        z.extend_from_slice(&cd.to_le_bytes());
        z.extend_from_slice(&[0, 0]);
        z
    }

    #[test]
    fn reads_layers_and_scores() {
        // weights 1/in: every layer averages its input, so a constant vector c stays c
        let z = archive(|out, inn| vec![1.0 / inn as f32; out * inn]);
        let dir = std::env::temp_dir().join(format!("graineo-improved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(MLP_FILE);
        std::fs::write(&p, z).unwrap();
        let m = ImprovedAesthetic::load(&p).unwrap();
        assert!((m.score(&[0.25; 768]) - 0.25).abs() < 1e-6);
        assert!(m.score(&[0.25; 512]).is_nan());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_sizes_are_refused() {
        let z = archive(|out, inn| vec![0.0; out * inn - 1]);
        let dir = std::env::temp_dir().join(format!("graineo-improved-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(MLP_FILE);
        std::fs::write(&p, z).unwrap();
        assert!(ImprovedAesthetic::load(&p).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
