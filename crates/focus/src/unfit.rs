//! Frames that had better stay out: empty, shaken, wrongly exposed. They are only named; the user leaves them out.

use crate::depth::Volume;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Why a frame had better stay out.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Reason {
    /// at an end of the stack and sharpest nowhere
    Empty,
    /// blurred where its neighbours say it should be sharpest: `loss` of detail (log2 of the energy)
    Shaken { loss: f32 },
    /// `ev` brighter (> 0) or darker than its neighbours, as without the flash
    Exposure { ev: f32 },
}

/// A frame that had better stay out.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Unfit {
    pub frame: usize,
    #[serde(flatten)]
    pub why: Reason,
}

/// Loss of detail from which a frame counts as shaken. In good stacks it is at most 0.11 (seven synthetic scenes, two
/// real stacks); a shake of 5 pixels makes 0.18 (`steps`) … 0.50 (`bristles`), one of 9 pixels 0.50 … 1.18; in the real
/// ones one of 4 pixels 0.17 and 0.21, one of 8 pixels 0.43 and 0.46.
const SHAKEN: f32 = 0.2;
/// Deviation from the neighbours that counts as a wrong exposure (EV).
const EXPOSURE: f32 = 0.7;

/// Loss of detail per frame: whatever has its focus between the frame before and the one after is sharper in the frame
/// between than in those two. How much sharper depends on the steps of the focus and is much the same all along the
/// stack; a frame that falls behind the others in this is blurred as a whole. 0 for the first and the last, of which
/// nobody knows.
pub(crate) fn losses(v: &Volume, light: &[f32]) -> Vec<f32> {
    let n = v.slices.len();
    let mut out = vec![0f32; n];
    // the worst first; the ones beside it are then judged without it, as without wrongly exposed ones (detail counts
    // against the noise: the brighter, the more of it)
    let mut trusted: Vec<usize> = (0..n).filter(|i| off(light, *i).abs() <= EXPOSURE).collect();
    // what is usual, by the whole stack: with frames taken out the median wanders to whatever is left
    let mut usual = None;
    loop {
        let found: Vec<Option<f32>> = (0..trusted.len()).into_par_iter().map(|k| if k == 0 || k + 1 == trusted.len() { None } else { behind(v, light, &trusted, k) }).collect();
        // (one that is not even as sharp as its neighbours is blurred whatever the others are)
        let usual = *usual.get_or_insert_with(|| median(&mut found.iter().flatten().copied().collect::<Vec<_>>()).min(0.0));
        let mut worst = (0, 0.0);
        for (k, f) in found.iter().enumerate() {
            let loss = f.map_or(0.0, |f| (f - usual).max(0.0));
            out[trusted[k]] = loss;
            if loss > worst.1 {
                worst = (k, loss);
            }
        }
        if worst.1 <= SHAKEN || trusted.len() <= 3 {
            return exceptions(out);
        }
        trusted.remove(worst.0);
    }
}

/// A shake is an exception. When more than a third of the frames fall behind, it is the series the measure does not suit
/// (steps so wide that neighbours share no sharp place, as in a thinned-out stack of a microscope), and nobody knows.
pub(crate) fn exceptions(loss: Vec<f32>) -> Vec<f32> {
    if loss.iter().filter(|l| **l > SHAKEN).count() * 3 > loss.len() { vec![0.0; loss.len()] } else { loss }
}

/// How far frame `of[k]` lies below the middle of its neighbours (log2 of the energy; < 0: above), in the places that
/// are sharpest around it. `None`: there are too few. Detail is counted against the noise, and with half the light its energy
/// falls by half in this measure: that is taken out, a frame a little darker is not blurred.
fn behind(v: &Volume, light: &[f32], of: &[usize], k: usize) -> Option<f32> {
    // detail that stands out of the noise (log2 of the energy), and how far the other neighbour may be behind
    const CLEAR: f32 = 3.0;
    const BEHIND: f32 = 1.5;
    // so many places tell, and so many are enough
    const FEW: usize = 200;
    const MOST: usize = 100_000;
    let [a, m, b] = [k - 1, k, k + 1].map(|k| &v.slices[of[k]]);
    // where a frame beside this one is judged without, the other one lies nearer and says more: half and half, a frame at
    // the edge of the gap would fall behind for the gap alone, then the next one, until nobody counts ([`exceptions`])
    let far = (of[k] - of[k - 1]) as f32 / (of[k + 1] - of[k - 1]) as f32;
    let middle = |a: f32, b: f32| a + far * (b - a);
    let darker = middle(light[of[k - 1]], light[of[k + 1]]) - light[of[k]];
    let step = (v.w * v.h / MOST).max(1);
    let mut lost: Vec<f32> = (0..v.w * v.h)
        .step_by(step)
        .filter_map(|i| {
            let (x, y) = (Volume::log(a[i]), Volume::log(b[i]));
            let (high, low) = (x.max(y), x.min(y));
            let next = low > CLEAR && low > high - BEHIND && of.iter().enumerate().all(|(j, f)| j.abs_diff(k) <= 1 || Volume::log(v.slices[*f][i]) <= high);
            next.then(|| middle(x, y) - Volume::log(m[i]) - darker)
        })
        .collect();
    (lost.len() * step >= FEW).then(|| median(&mut lost))
}

pub(crate) fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let k = v.len() / 2;
    *v.select_nth_unstable_by(k, f32::total_cmp).1
}

/// By how much frame `i` is brighter than its neighbours (EV): the two on either side; at the ends those there are.
fn off(light: &[f32], i: usize) -> f32 {
    let mut near: Vec<f32> = (i.saturating_sub(2)..(i + 3).min(light.len())).filter(|k| *k != i).map(|k| light[k]).collect();
    near.sort_by(f32::total_cmp);
    light[i] - 0.5 * (near[(near.len() - 1) / 2] + near[near.len() / 2])
}

/// The frames that had better stay out, ascending.
pub(crate) fn unfit(empty: &[usize], loss: &[f32], light: &[f32]) -> Vec<Unfit> {
    let n = light.len();
    (0..n)
        .filter_map(|frame| {
            let ev = off(light, frame);
            let why = if ev.abs() > EXPOSURE {
                Reason::Exposure { ev }
            } else if loss[frame] > SHAKEN {
                Reason::Shaken { loss: loss[frame] }
            } else if empty.contains(&frame) {
                Reason::Empty
            } else {
                return None;
            };
            Some(Unfit { frame, why })
        })
        .collect()
}
