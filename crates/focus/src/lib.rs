//! Focus stacks: many frames of one scene, each focused at another distance, become one linear image that is sharp
//! throughout. The result has the same form as a merged exposure bracket (white-balanced camera RGB of the reference,
//! before tone and look), so everything after it works as on a single RAW.
//!
//! Two passes over the files, never more than two of them in memory:
//! 1. [`survey`]: how every frame lies on the reference ([`geometry`], [`tie`], [`settle`]), its exposure, where it is
//!    sharp ([`measure`]); for all frames, so it holds for every
//!    choice among them. [`Survey::plan`] makes of it the depth map ([`depth`]) and the places where something moved
//!    ([`movement`]) for the frames that take part.
//! 2. [`fuse`]: Laplacian pyramids of the aligned frames, weighted by sharpness **and** by the depth map. Where the
//!    depth is certain only the frames around it count (smooth tones, no foreign halos), where two depths compete
//!    (overlaps, bristles) or nothing is certain the sharper coefficient wins among all.
//!
//! Sources: Burt & Adelson 1983 (Laplacian pyramid), Nayar & Nakagawa 1994 (shape from focus, peak between the frames),
//! Mertens et al. 2007 (weighted fusion in a pyramid); that a dilated mask keeps
//! what surrounds strong contrast out of the depth map is an idea of focus-stack by Petteri Aimonen (MIT licence), here
//! for blown highlights. No code was taken over.

pub mod calm;
#[cfg(test)]
mod calm_tests;
mod card;
mod compare;
mod compare_card;
pub mod doubts;
pub mod corrections;
#[cfg(test)]
mod corrections_tests;
#[cfg(test)]
mod doubts_tests;
#[cfg(test)]
mod bench;
#[cfg(test)]
mod limits;
#[cfg(test)]
mod card_tests;
pub mod defects;
pub mod depth;
pub mod files;
pub mod fuse;
pub mod geometry;
pub mod growing;
pub mod glare;
#[cfg(test)]
mod glare_tests;
pub mod masked;
pub mod memory;
pub mod measure;
pub mod movement;
mod pictures;
pub mod plan;
pub mod recognize;
pub mod sections;
pub mod settle;
pub mod series;
pub mod specks;
#[cfg(test)]
mod specks_tests;
#[cfg(test)]
mod series_tests;
mod stack;
pub mod survey;
mod survey_file;
pub mod unfit;
#[cfg(test)]
mod survey_tests;
pub mod tie;
#[cfg(any(test, feature = "synth"))]
pub mod synth;
#[cfg(test)]
mod unfit_tests;
#[cfg(test)]
mod tests;

pub use corrections::Correction;
pub use doubts::Doubt;
pub use fuse::{fuse, Method};
pub use merge_core::{frames, store, Control, Error, Merged};
pub use plan::{plan, Plan};
pub use series::{Fine, Join, Pair, Series};
pub use survey::{survey, survey_watched, Survey};
pub use unfit::{Reason, Unfit};

/// Hands the paths of this crate on the graphics card to the warm-up list ([`pools::gpu_warm`]).
pub fn register_gpu_warm_up() {
    pools::gpu_warm::register(&[&compare_card::WARM, &card::WARM]);
}

use serde::{Deserialize, Serialize};

/// Version of the algorithm; stored with every result. 2: frames taller than wide lie where they belong. 3: far
/// frames share their weight. 4: in a stack taken from far to near the front hides the ground, not the ground the front.
/// 5: fine points of light are not taken for defects of the sensor. 6: patterns that repeat are laid on the right
/// repetition; an even bright ground is not taken for blown. 7: defects of the sensor leave no trail in finished pictures
/// either. 8: each of many blown highlights tells the depth of its own surroundings only.
pub const ALGO_VERSION: u32 = 8;
pub const MIN_FRAMES: usize = 2;
pub const MAX_FRAMES: usize = 400;

/// Where the frames of a stack come from: they are loaded one after the other, some of them twice.
pub trait Source: Sync {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Frame `i` in the order of focusing.
    fn load(&self, i: usize) -> Result<merge_core::frames::Frame, Error>;
    /// Bytes it keeps of the frames it has loaded.
    fn holds(&self) -> u64 {
        0
    }
    /// The distance frame `i` was focused at (meters) as the camera wrote it.
    fn distance(&self, _i: usize) -> Option<f32> {
        None
    }
}

/// Frame `i` of a stack as both passes see it.
pub(crate) fn load(source: &dyn Source, i: usize) -> Result<merge_core::frames::Frame, Error> {
    source.load(i).map(merge_core::frames::proven_clip)
}

/// Is the first frame the near one? From the distances of the first and the last ([`Source::distance`]); `None`: not
/// known. How the picture grows or shrinks is no proof, that depends on the lens.
pub fn near_first(first: Option<f32>, last: Option<f32>) -> Option<bool> {
    // closer together than this fraction they say nothing: cameras round them
    const CLEAR: f32 = 0.05;
    let (a, b) = (first?, last?);
    let usable = a > 0.0 && b > 0.0 && (a - b).abs() > CLEAR * a.min(b);
    usable.then_some(a < b)
}

/// What to do with the margins that not every frame shows (focus breathing, camera movement).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Border {
    /// only the area all frames show
    #[default]
    Crop,
    /// the whole picture of the reference, the margins from the frames that show them
    Fill,
}

/// User settings of a focus stack (stored as JSON with the merge).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub border: Border,
    /// frames that do not take part; `None`: the empty frames at the ends are left out ([`Report::empty`])
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_out: Option<Vec<usize>>,
    /// besides those, whatever is unfit is left out ([`Report::unfit`])
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skip_unfit: bool,
    /// the frames run from far to near; `None`: as their distances tell ([`near_first`])
    #[serde(skip_serializing_if = "Option::is_none")]
    pub far_first: Option<bool>,
    /// places taken from other frames ([`corrections`]), the later ones over the earlier
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub corrections: Vec<Correction>,
    /// places looked at and found good (fractions of the whole picture); no pixel depends on them
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checked: Vec<[f32; 2]>,
}

impl Settings {
    /// The settings of the stack the corrections lie on.
    pub fn base(&self) -> Settings {
        Settings { corrections: Vec::new(), ..self.clone() }
    }

    /// Do both make the same picture?
    pub fn same_picture(&self, other: &Settings) -> bool {
        Settings { checked: Vec::new(), ..self.clone() } == Settings { checked: Vec::new(), ..other.clone() }
    }
}

/// Something the user should know about a stack (the UI words it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Warning {
    /// the focus turns round within the stack, at this frame
    Direction { frame: usize },
    /// these frames could not be aligned; their neighbours say where they lie
    Alignment { frames: Vec<usize> },
    /// the brightness of a frame deviates by this many EV
    Brightness { frame: usize, ev: f32 },
    /// something moved in this share of the picture
    Movement { share: f32 },
    /// between these neighbouring frames nothing is sharp in part of the picture
    Gap { before: usize, after: usize },
}

/// What was found out about a stack, for storing and display.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub reference: usize,
    /// share of the depth map that is sharpest in this frame, per frame (sum 1)
    pub share: Vec<f32>,
    /// frames at the ends of the stack that are sharpest nowhere
    pub empty: Vec<usize>,
    /// frames that did not take part
    pub left_out: Vec<usize>,
    /// change of the field of view over the stack (fraction)
    pub breathing: f32,
    pub warnings: Vec<Warning>,
    /// frames that had better stay out, ascending, whether they take part or not
    pub unfit: Vec<Unfit>,
    /// what the stack is like as a series
    pub series: Series,
    /// the result on the sensor (x, y, w, h)
    pub area: [usize; 4],
    /// the whole picture of the reference on the sensor
    pub whole: [usize; 4],
    /// places worth a look, the clearest first
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub doubts: Vec<Doubt>,
}

impl Report {
    /// Size of the whole picture and the result within it, when it is only a part.
    pub fn part(&self) -> Option<([usize; 2], raw::Region)> {
        let ([ax, ay, w, h], [x, y, ww, wh]) = (self.area, self.whole);
        (w > 0 && h > 0 && self.area != self.whole && ax >= x && ay >= y).then_some(([ww, wh], raw::Region { x: ax - x, y: ay - y, w, h }))
    }
}
