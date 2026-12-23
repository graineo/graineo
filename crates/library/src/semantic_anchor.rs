//! Library-independent relevance of a text query for one photo.
//!
//! The query similarity of a photo is compared with the similarities of the same photo to a fixed
//! bank of everyday concepts ("a dog", "a city street", …): z = (cos(query) − mean) / sd over the
//! bank. A beach photo scores high for "beach" whatever else is in the library, and the value does
//! not depend on the cosine scale of the model (CLIP, SigLIP, …).
//!
//! It replaces the earlier z value against the distribution over all photos, which fails when the
//! searched subject dominates the library (measured on a library of 552 mostly beach photos:
//! "beach" reached z 2.69 against a threshold of 3.50, so nothing was shown).
use crate::similar::Vectors;

/// Concept bank (English: every text model of the search understands it).
pub const BANK: [&str; 32] = [
    "a dog", "a cat", "a car", "a city street", "a building", "food on a plate", "a person", "a portrait of a face",
    "a forest", "a mountain", "a flower", "a room interior", "a document with text", "a bird", "a bicycle", "a tree",
    "a computer", "a crowd", "a road", "a field of grass", "a night scene", "a river", "a beach", "the sea",
    "a sunset", "snow", "a boat", "a horse", "a kitchen", "a painting", "a train", "a garden",
];

/// Bank entries this close to the query (text cosine) describe the query itself and are left out.
const SAME_CONCEPT: f32 = 0.8;

/// Bank vectors and the bank similarities of every photo (row-major, aligned with `Vectors::entries`).
pub struct Anchors {
    bank: Vec<Vec<f32>>,
    image: Vec<f32>,
    text: Option<Vec<f32>>,
}

fn table(v: &Vectors, bank: &[Vec<f32>]) -> Vec<f32> {
    let mut out = Vec::with_capacity(v.count() * bank.len());
    for (_, x) in v.entries() {
        out.extend(bank.iter().map(|b| dot(b, x)));
    }
    out
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

impl Anchors {
    /// `bank`: the vectors of [`BANK`] in the space of the vectors (same encoder as the queries).
    pub fn new(bank: Vec<Vec<f32>>, image: &Vectors, text: Option<&Vectors>) -> Anchors {
        let image_t = table(image, &bank);
        let text_t = text.map(|t| table(t, &bank));
        Anchors { bank, image: image_t, text: text_t }
    }

    /// Encode the bank with `embed` and build the tables.
    pub fn build(embed: &dyn Fn(&str) -> Vec<f32>, image: &Vectors, text: Option<&Vectors>) -> Anchors {
        Anchors::new(BANK.iter().map(|t| embed(t)).collect(), image, text)
    }

    /// Bank entries used for this query (those that mean the query itself are left out).
    pub fn mask(&self, q: &[f32]) -> Vec<bool> {
        let m: Vec<bool> = self.bank.iter().map(|b| dot(b, q) < SAME_CONCEPT).collect();
        if m.iter().filter(|x| **x).count() < 8 {
            return vec![true; self.bank.len()];
        }
        m
    }

    /// Relevance of every photo of `v` (image vectors, or the description vectors if `is_text`): (file, z, cosine).
    pub fn relevance(&self, v: &Vectors, is_text: bool, q: &[f32], mask: &[bool]) -> Vec<(i64, f32, f32)> {
        let t = if is_text { self.text.as_deref() } else { Some(self.image.as_slice()) };
        let Some(t) = t else { return Vec::new() };
        let k = self.bank.len();
        let mut out = Vec::with_capacity(v.count());
        for (j, (file, x)) in v.entries().enumerate() {
            if crate::image_vectors::is_failed(x) {
                continue;
            }
            let Some(row) = t.get(j * k..(j + 1) * k) else { continue };
            let (mut n, mut s, mut s2) = (0.0f32, 0.0f32, 0.0f32);
            for (c, on) in row.iter().zip(mask) {
                if *on {
                    n += 1.0;
                    s += c;
                    s2 += c * c;
                }
            }
            let mean = s / n;
            let sd = (s2 / n - mean * mean).max(0.0).sqrt().max(1e-4);
            let cos = dot(q, x);
            out.push((file, (cos - mean) / sd, cos));
        }
        out
    }
}
