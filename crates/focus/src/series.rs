//! What a stack is like as a series: how the focus joins from frame to frame, whether something moved, whether the
//! camera stood still and the light was even. Values only; what they mean for the next stack the user interface says.

use crate::depth::{DepthMap, Volume};
use crate::geometry::Breathing;
use crate::unfit::median;
use merge_core::align::Centre;
use serde::{Deserialize, Serialize};

/// How the focus of two neighbours joins.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    /// hardly anything in the picture lies between them
    #[default]
    Unknown,
    Enough,
    /// visibly softer half way
    Thin,
    /// a frame is missing
    Gap,
}

/// Two neighbours that take part.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    pub before: usize,
    pub after: usize,
    /// what is left of the detail half way between them (0 … 1, 1: nothing is lost); 1 if unknown
    pub overlap: f32,
    pub join: Join,
}

/// What the series is like.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Series {
    /// the neighbours that take part, in order
    pub pairs: Vec<Pair>,
    /// share of the picture in which something moved
    pub movement: f32,
    /// per frame: how far it lies from the path of its neighbours (pixels of the sensor)
    pub wobble: Vec<f32>,
    /// share of the picture the crop loses because the frames lie beside each other (what the breathing takes is not in it)
    pub border: f32,
    /// the most shaken frame that takes part: no alignment brings its detail back
    pub shaken: Option<usize>,
    /// per frame: brightness against the reference (EV)
    pub light: Vec<f32>,
    /// which of the four are as they should be
    pub fine: Fine,
}

/// Is there nothing to do better the next time?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fine {
    /// no thin place, no gap
    pub overlap: bool,
    /// (almost) nothing moved in the picture
    pub movement: bool,
    /// the camera stood still as far as the result can tell: wobble that the alignment takes back is no flaw
    pub calm: bool,
    /// even light
    pub light: bool,
}

impl Default for Fine {
    fn default() -> Fine {
        Fine { overlap: true, movement: true, calm: true, light: true }
    }
}

impl Series {
    /// The weakest of the pairs that are known.
    pub fn weakest(&self) -> Option<&Pair> {
        self.pairs.iter().filter(|p| p.join != Join::Unknown).min_by(|a, b| a.overlap.total_cmp(&b.overlap))
    }
}

/// Loss (log2 of the energy) half way between two frames from which their overlap is thin: a sixth of the energy, as
/// for the gaps of the depth map (`GAP_LOSS`).
const THIN: f32 = 0.25;
/// So many times the loss between the frames around them makes a gap of it. A missing frame doubles the way: measured
/// 1.4 to 1.7 times where the steps are wide, more where they are small. Along a real stack with wide steps the loss
/// changes by up to 1.3 times. (Little room between the two: what is no gap for this is still told as thin.)
const MISSING: f32 = 1.4;
/// Pairs to either side a pair is compared with.
const AROUND: usize = 2;
/// Share of the picture that may move: three real stacks of things that stand still have 0.002 … 0.012.
const MOVES: f32 = 0.02;
/// Share of the certain cells next to two frames that says something about them, and how many it takes.
const TELLS: (f32, usize) = (0.002, 60);
/// Share of the picture that may go at the border. A hand-held step of 16 of 6000 pixels takes about 1 %, and the frames
/// lie on each other all the same (`limits_corners`): that nobody misses.
const BORDER: f32 = 0.03;
/// Change of the brightness from one frame to the next in even light (EV).
const EVEN: f32 = 0.2;

/// The pairs of the frames `used`. What is in focus in one of two neighbours has lost detail in the other; half way
/// between them it is a quarter of that (blur grows with the distance, the loss with its square). So each pair is
/// measured by itself, whatever lies on its other sides.
pub(crate) fn pairs(d: &DepthMap, v: &Volume, used: &[usize]) -> Vec<Pair> {
    let mut lost: Vec<Vec<f32>> = vec![Vec::new(); used.len().saturating_sub(1)];
    let mut certain = 0;
    for (i, c) in d.cells.iter().enumerate().filter(|(_, c)| c.certain > 0.5 && !c.lit && !c.hides) {
        certain += 1;
        let after = used.partition_point(|f| (*f as f32) < c.at).min(used.len() - 1);
        let k = if after > 0 && c.at - (used[after - 1] as f32) < used[after] as f32 - c.at { after - 1 } else { after };
        let level = |k: usize| Volume::log(v.slices[used[k]][i]);
        if k > 0 {
            lost[k - 1].push(0.25 * (level(k) - level(k - 1)));
        }
        if k + 1 < used.len() {
            lost[k].push(0.25 * (level(k) - level(k + 1)));
        }
    }
    let least = TELLS.1.max((TELLS.0 * certain as f32) as usize);
    let known: Vec<Option<f32>> = lost.iter_mut().map(|l| (l.len() >= least).then(|| median(l).max(0.0))).collect();
    let around = |k: usize| median(&mut (k.saturating_sub(AROUND)..(k + AROUND + 1).min(known.len())).filter(|i| *i != k).filter_map(|i| known[i]).collect::<Vec<_>>());
    used.windows(2)
        .enumerate()
        .map(|(k, p)| {
            let loss = known[k];
            let join = match loss {
                None => Join::Unknown,
                Some(l) if l <= THIN => Join::Enough,
                Some(l) if known.len() > 1 && l > MISSING * around(k) => Join::Gap,
                Some(_) => Join::Thin,
            };
            Pair { before: p[0], after: p[1], overlap: (-loss.unwrap_or(0.0)).exp2(), join }
        })
        .collect()
}

/// Per frame of `used` its distance from half way between its neighbours, at the worst of five places.
fn wobble(motion: &[Breathing], used: &[usize], w: usize, h: usize) -> Vec<f32> {
    let c = Centre::of(w, h);
    let places = [(0.5, 0.5), (0.1, 0.1), (0.9, 0.1), (0.1, 0.9), (0.9, 0.9)].map(|(x, y)| (x * w as f64, y * h as f64));
    let mut out = vec![0f32; motion.len()];
    for p in used.windows(3) {
        out[p[1]] = places
            .iter()
            .map(|&(x, y)| {
                let [a, m, b] = [p[0], p[1], p[2]].map(|i| motion[i].at(x, y, &c));
                let t = (p[1] - p[0]) as f64 / (p[2] - p[0]) as f64;
                (m.0 - a.0 - t * (b.0 - a.0)).hypot(m.1 - a.1 - t * (b.1 - a.1)) as f32
            })
            .fold(0.0, f32::max);
    }
    out
}

pub(crate) fn series(pairs: Vec<Pair>, movement: f32, (motion, border): (&[Breathing], f32), shaken: Option<usize>, light: &[f32], used: &[usize], (w, h): (usize, usize)) -> Series {
    let wobble = wobble(motion, used, w, h);
    let fine = Fine {
        overlap: pairs.iter().all(|p| !matches!(p.join, Join::Thin | Join::Gap)),
        movement: movement <= MOVES,
        calm: border <= BORDER && shaken.is_none(),
        light: used.windows(2).all(|p| (light[p[1]] - light[p[0]]).abs() <= EVEN),
    };
    Series { pairs, movement, wobble, border, shaken, light: light.to_vec(), fine }
}
