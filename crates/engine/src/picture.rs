//! The one place that develops a picture of a photo: who needs one says what it needs ([`Request`]), [`plan`] decides the
//! way and [`render`] takes it. The answer says what the picture is ([`Origin`]) and lists what really ran ([`Slip`]).
//!
//! What is needed when, and which crop, is decided by the views; here only how. Two kinds of photo: the open document of
//! a view ([`Photo::Open`], in sensor orientation, without crop, border and output size) and the photo opened for an
//! output ([`Photo::Output`]: files and prints, finished with all of them). Files that hold no developed picture (DNG,
//! sensor layers, the unchanged original) do not come from here.
//!
//! A picture that cannot be made as asked is an error ([`Refused`]), never quietly another one.

mod output;
mod plan;
mod render;
pub(crate) mod sigma;
mod slip;
#[cfg(test)]
mod tests;

pub use output::{render_output, Opened};
pub use plan::{plan, Base, Camera, Facts, Plan, Source, Step};
pub use render::render;
pub use slip::Slip;

use develop::Settings;

/// What a picture is needed for. No defaults: whoever asks says every part.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub photo: Photo<'a>,
    pub settings: &'a Settings,
    pub part: Part,
    pub size: Size,
    pub quality: Quality,
    pub output: Output,
    /// the place in the order in which the card serves the pictures
    pub purpose: pools::card::Purpose,
}

#[derive(Clone, Copy)]
pub enum Photo<'a> {
    /// the document of a view
    Open(&'a crate::docs::Entry),
    /// the photo opened for a file or a print
    Output(&'a Opened),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Whole,
    /// x, y, width, height of the whole picture; `stage`: the part of the detail stage to make for it (weak computers),
    /// `None`: the whole stage
    Crop { region: [usize; 4], stage: Option<[usize; 4]> },
    /// rows (from, to) of the finished picture of an output that is written while it is developed
    Rows([usize; 2]),
    /// a crop with the film's grain enlarged by `factor`
    Loupe { region: [usize; 4], factor: usize },
}

impl Part {
    fn region(self) -> Option<[usize; 4]> {
        match self {
            Part::Whole | Part::Rows(_) => None,
            Part::Crop { region, .. } | Part::Loupe { region, .. } => Some(region),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Full,
    /// half the edges (weak computers, photos of other cameras)
    Half,
    /// the size of the fitted view (at most [`crate::jobs::OUTPUT_SMALL_EDGE`] pixels long)
    Fitted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// the photo as set, or an error
    Exact,
    /// the quick development of a Sigma photo may stand in while its exact base is not there (fitted size only)
    Preview,
    /// the quick development of a Sigma photo, whatever is there: a file the user exports as a draft. Photos of other
    /// cameras have none, they are exact
    Draft,
}

/// The values the picture consists of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Output {
    /// sRGB as the 8-bit view and the 8-bit files show it (Sigma: its integer tables)
    Srgb8Tables,
    /// sRGB in true 16-bit gradations, for 16-bit files (other cameras: the same picture as [`Output::Srgb8Tables`])
    Srgb16,
    /// extended sRGB floats for a wide-gamut view
    Extended,
    /// an output colour space from the wide computation, clipped at the end; also with sRGB (JPEG with a size limit),
    /// where a Sigma photo with look sliders then differs from [`Output::Srgb8Tables`]
    Space(graineo_color::Space),
    /// scene-linear sRGB primaries, unclipped, without look stage: floating-point files
    Scene,
    /// the light of the scene for the gain map of a JPEG
    Light,
}

impl Output {
    /// The values of a printed page in `space`: in sRGB those of the 16-bit sRGB file, which looks like the view.
    pub fn for_print(space: graineo_color::Space) -> Output {
        if space == graineo_color::Space::Srgb { Output::Srgb16 } else { Output::Space(space) }
    }
}

impl From<develop::export::Encoding> for Output {
    fn from(e: develop::export::Encoding) -> Output {
        use develop::export::Encoding;
        match e {
            Encoding::Srgb { fine: false } => Output::Srgb8Tables,
            Encoding::Srgb { fine: true } => Output::Srgb16,
            Encoding::Wide(space) => Output::Space(space),
        }
    }
}

/// What a picture is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// the photo as set, at full resolution
    Exact,
    /// the same way at a reduced size
    ExactReduced,
    /// Sigma's quick development instead of the exact base (also a draft)
    QuickPreview,
    /// a damaged Sigma file whose exact base cannot be made: what could be rescued, with the own development
    Rescued,
}

pub enum Pixels {
    Rgb16(develop::Rgb16),
    /// extended sRGB-encoded floats
    Extended { width: usize, height: usize, rgb: Vec<f32> },
    /// scene-linear
    Scene(develop::Linear),
    Light(rawdev::export::HdrPlan),
}

pub struct Picture {
    pub pixels: Pixels,
    pub origin: Origin,
    pub source: Source,
    /// enlargement of the grain in the picture (1 when the loupe could not be computed and the plain crop stands in)
    pub factor: usize,
    pub slip: Slip,
}

impl Picture {
    /// May a view call this picture the photo at full resolution?
    pub fn is_exact(&self) -> bool {
        self.origin == Origin::Exact
    }

    pub fn into_rgb16(self) -> Result<develop::Rgb16, Refused> {
        match self.pixels {
            Pixels::Rgb16(img) => Ok(img),
            _ => Err(Refused::NoWay("no 16-bit image")),
        }
    }

    pub fn into_scene(self) -> Result<develop::Linear, Refused> {
        match self.pixels {
            Pixels::Scene(img) => Ok(img),
            _ => Err(Refused::NoWay("no scene-linear image")),
        }
    }

    pub fn into_light(self) -> Result<rawdev::export::HdrPlan, Refused> {
        match self.pixels {
            Pixels::Light(plan) => Ok(plan),
            _ => Err(Refused::NoWay("no light of the scene")),
        }
    }
}

/// Why there is no picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Sigma's exact base is missing and could not be made
    NoBase(String),
    /// this kind of picture does not exist for this photo and these settings (the reason)
    NoWay(&'static str),
    /// nobody waits for it any more
    Superseded,
    Failed(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NoBase(e) => write!(f, "exact base not possible: {e}"),
            Refused::NoWay(e) => write!(f, "no such picture: {e}"),
            Refused::Superseded => write!(f, "superseded"),
            Refused::Failed(e) => write!(f, "{e}"),
        }
    }
}

impl Refused {
    /// For the person who asked for the file or the print.
    pub fn message(&self) -> crate::text::Text {
        use crate::text::Text;
        match self {
            Refused::Superseded => crate::text::CANCELLED,
            Refused::NoBase(e) | Refused::Failed(e) if e == "abgebrochen" => crate::text::CANCELLED,
            Refused::NoBase(e) => crate::text!("Volle Auflösung nicht verfügbar ({e})", e = e),
            Refused::Failed(e) => Text::message(e),
            Refused::NoWay(e) => Text::message(e),
        }
    }
}
