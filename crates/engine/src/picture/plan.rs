//! The way of a picture, decided from plain facts: no card, no file, no pixels.

use super::{Origin, Output, Part, Quality, Refused, Request, Size};
use pools::compute_path::Cause;
use pools::Stage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camera {
    Sigma,
    Other,
}

/// Sigma's exact base for these settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    /// these settings do not use it (noise reduction off, sensor views), or the camera has none
    NotUsed,
    Ready,
    Missing,
}

/// What a plan needs to know about the photo, the settings and the computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub camera: Camera,
    pub base: Base,
    /// a damaged Sigma file of which only a part could be rescued
    pub damaged: bool,
    /// a merged photo whose result is not computed yet: another picture stands in
    pub stands_in: bool,
    /// (Sigma) the look of these settings exists only from the exact base, there is no draft of it
    pub no_draft: bool,
    /// (output) the picture can be made in rows
    pub in_rows: bool,
    /// why there is no wide-gamut picture with these settings
    pub no_wide: Option<&'static str>,
    /// what keeps the output stage of these settings on the processor
    pub output_on_processor: Option<&'static str>,
    /// what keeps the output stage of every photo there (the session, the setting)
    pub session: Option<Cause>,
}

/// What the picture is made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Sigma's exact base; `make`: it is computed first (seconds)
    Base { make: bool },
    /// the preview made from Sigma's exact base
    ReducedBase,
    /// Sigma's sensor layers with the own development
    Own,
    /// the document of another camera
    Stage,
}

/// Where a stage computes, and why not on the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub stage: Stage,
    pub processor: Option<Cause>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub source: Source,
    pub origin: Origin,
    /// the output stage; whether the picture itself (too small, too large) sends it to the processor after all, the slip
    /// says
    pub output: Step,
}

/// The way of the picture `r` asks for.
pub fn plan(r: &Request, f: &Facts) -> Result<Plan, Refused> {
    let file = matches!(r.photo, super::Photo::Output(..));
    way(file, r.part, r.size, r.quality, r.output, develop::local::active(r.settings), f)
}

/// [`plan`] without the photo (tests need none). `local`: local adjustments are on.
fn way(file: bool, part: Part, size: Size, quality: Quality, output: Output, local: bool, f: &Facts) -> Result<Plan, Refused> {
    use Refused::NoWay;
    match (file, output) {
        (true, Output::Srgb8Tables | Output::Srgb16 | Output::Space(_) | Output::Scene | Output::Light) | (false, Output::Srgb8Tables) => {}
        (false, Output::Extended) => {
            if let Some(why) = f.no_wide {
                return Err(NoWay(why));
            }
            if part != Part::Whole && local {
                return Err(NoWay("local adjustments need the whole picture"));
            }
        }
        (true, Output::Extended) => return Err(NoWay("an output asks for its colour space")),
        (false, _) => return Err(NoWay("a view shows sRGB or the wide gamut")),
    }
    let sigma = f.camera == Camera::Sigma;
    match (part, size) {
        (Part::Whole, _) | (_, Size::Full) => {}
        _ => return Err(NoWay("a crop has the full resolution")),
    }
    match part {
        Part::Whole => {}
        Part::Rows(_) if file && f.in_rows && !matches!(output, Output::Scene | Output::Light) => {}
        Part::Rows(_) => return Err(NoWay("this picture is made as a whole")),
        _ if file => return Err(NoWay("an output is the whole picture")),
        _ => {}
    }
    if file && quality == Quality::Preview {
        return Err(NoWay("an output is exact or a draft"));
    }
    if matches!(part, Part::Loupe { .. }) && output == Output::Extended {
        return Err(NoWay("the film's output is defined in sRGB"));
    }
    match size {
        Size::Half if sigma || file || output != Output::Srgb8Tables => return Err(NoWay("half size only for the view of other cameras")),
        Size::Fitted if file && sigma => return Err(NoWay("a Sigma output is developed in full")),
        Size::Fitted if file && f.stands_in => return Err(NoWay("merged photo not computed yet")),
        Size::Fitted if matches!(output, Output::Scene | Output::Light) => return Err(NoWay("the scene is developed in full")),
        _ => {}
    }
    let reduced = if size == Size::Full { Origin::Exact } else { Origin::ExactReduced };
    let (source, origin) = match (f.camera, f.base) {
        (Camera::Other, _) => (Source::Stage, reduced),
        (Camera::Sigma, Base::NotUsed) => (Source::Own, reduced),
        (Camera::Sigma, _) if quality == Quality::Draft && !f.no_draft => (Source::Own, Origin::QuickPreview),
        (Camera::Sigma, Base::Ready) if size == Size::Fitted => (Source::ReducedBase, reduced),
        (Camera::Sigma, Base::Ready) => (Source::Base { make: false }, reduced),
        (Camera::Sigma, Base::Missing) if size == Size::Full => (Source::Base { make: true }, reduced),
        // the fitted view never waits for the base
        (Camera::Sigma, Base::Missing) if quality == Quality::Exact => return Err(Refused::NoBase("not computed yet".into())),
        (Camera::Sigma, Base::Missing) => (Source::Own, if f.damaged { Origin::Rescued } else { Origin::QuickPreview }),
    };
    let stage = if sigma { Stage::SigmaOut } else { Stage::RawFusion };
    let of_part = match (part, output) {
        (Part::Loupe { .. }, _) => Some("grain loupe"),
        (Part::Crop { stage: Some(_), .. }, Output::Extended) => Some("part of the detail stage"),
        (_, Output::Scene | Output::Light) if sigma => Some("linear picture of the scene (gain map, float files)"),
        (_, Output::Space(s)) if !sigma && size == Size::Full && s != graineo_color::Space::Srgb => Some("file in a wide colour space"),
        _ => None,
    };
    let processor = f.session.or(of_part.or(f.output_on_processor).map(Cause::Planned));
    Ok(Plan { source, origin, output: Step { stage, processor } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use graineo_color::Space;

    const SIGMA: Facts = Facts { camera: Camera::Sigma, base: Base::Ready, damaged: false, stands_in: false, no_draft: false, in_rows: false, no_wide: None, output_on_processor: None, session: None };
    const OTHER: Facts = Facts { camera: Camera::Other, base: Base::NotUsed, ..SIGMA };
    const CROP: Part = Part::Crop { region: [10, 10, 400, 300], stage: None };

    fn view(part: Part, size: Size, quality: Quality, output: Output, f: &Facts) -> Result<Plan, Refused> {
        way(false, part, size, quality, output, false, f)
    }

    fn file(size: Size, space: Space, f: &Facts) -> Result<Plan, Refused> {
        way(true, Part::Whole, size, Quality::Exact, Output::Space(space), false, f)
    }

    #[test]
    fn a_sigma_picture_comes_from_the_exact_base_or_says_so() {
        let missing = Facts { base: Base::Missing, ..SIGMA };
        let unused = Facts { base: Base::NotUsed, ..SIGMA };
        for output in [Output::Srgb8Tables, Output::Extended] {
            for part in [Part::Whole, CROP] {
                let source = |f| view(part, Size::Full, Quality::Exact, output, f).map(|p| (p.source, p.origin));
                assert_eq!(source(&SIGMA), Ok((Source::Base { make: false }, Origin::Exact)));
                assert_eq!(source(&missing), Ok((Source::Base { make: true }, Origin::Exact)));
                assert_eq!(source(&unused), Ok((Source::Own, Origin::Exact)));
            }
            let fitted = |q, f| view(Part::Whole, Size::Fitted, q, output, f).map(|p| (p.source, p.origin));
            assert_eq!(fitted(Quality::Exact, &SIGMA), Ok((Source::ReducedBase, Origin::ExactReduced)));
            assert!(matches!(fitted(Quality::Exact, &missing), Err(Refused::NoBase(_))));
            assert_eq!(fitted(Quality::Preview, &missing), Ok((Source::Own, Origin::QuickPreview)));
            assert_eq!(fitted(Quality::Preview, &Facts { damaged: true, ..missing.clone() }), Ok((Source::Own, Origin::Rescued)));
        }
    }

    /// Whatever is asked: a request for the exact picture never plans the quick development.
    #[test]
    fn exact_is_never_the_quick_development() {
        for base in [Base::NotUsed, Base::Ready, Base::Missing] {
            for damaged in [false, true] {
                for (part, size) in [(Part::Whole, Size::Full), (Part::Whole, Size::Fitted), (CROP, Size::Full), (Part::Loupe { region: [0; 4], factor: 2 }, Size::Full)] {
                    let f = Facts { base, damaged, ..SIGMA };
                    if let Ok(p) = view(part, size, Quality::Exact, Output::Srgb8Tables, &f) {
                        assert!(matches!(p.origin, Origin::Exact | Origin::ExactReduced), "{part:?} {size:?} {f:?}: {p:?}");
                    }
                }
            }
        }
    }

    /// A draft is asked for by name and says what it is; the exact file waits for the base.
    #[test]
    fn only_a_draft_is_the_quick_development_of_a_file() {
        for output in [Output::Srgb8Tables, Output::Srgb16, Output::Space(Space::DisplayP3), Output::Scene, Output::Light] {
            let of = |quality, f: &Facts| way(true, Part::Whole, Size::Full, quality, output, false, f).map(|p| (p.source, p.origin));
            for base in [Base::Ready, Base::Missing] {
                let f = Facts { base, ..SIGMA };
                let exact = Ok((Source::Base { make: base == Base::Missing }, Origin::Exact));
                assert_eq!(of(Quality::Exact, &f), exact);
                assert_eq!(of(Quality::Draft, &f), Ok((Source::Own, Origin::QuickPreview)));
                assert_eq!(of(Quality::Draft, &Facts { no_draft: true, ..f }), exact);
            }
            assert_eq!(of(Quality::Draft, &Facts { base: Base::NotUsed, ..SIGMA }), Ok((Source::Own, Origin::Exact)));
            assert_eq!(of(Quality::Draft, &OTHER), Ok((Source::Stage, Origin::Exact)));
        }
    }

    #[test]
    fn the_output_stage_names_its_reason() {
        let step = |p: Result<Plan, Refused>| p.unwrap().output;
        let whole = |f: &Facts| step(view(Part::Whole, Size::Full, Quality::Exact, Output::Srgb8Tables, f));
        assert_eq!(whole(&SIGMA), Step { stage: Stage::SigmaOut, processor: None });
        assert_eq!(whole(&OTHER), Step { stage: Stage::RawFusion, processor: None });
        assert_eq!(whole(&Facts { output_on_processor: Some("film"), ..SIGMA }).processor, Some(Cause::Planned("film")));
        // the session stands above the settings
        let off = Cause::Planned("setting-off");
        assert_eq!(whole(&Facts { output_on_processor: Some("film"), session: Some(off), ..SIGMA }).processor, Some(off));
        let loupe = view(Part::Loupe { region: [0, 0, 100, 100], factor: 2 }, Size::Full, Quality::Exact, Output::Srgb8Tables, &SIGMA);
        assert_eq!(step(loupe).processor, Some(Cause::Planned("grain loupe")));
        let part = Part::Crop { region: [0, 0, 100, 100], stage: Some([0, 0, 200, 200]) };
        assert_eq!(step(view(part, Size::Full, Quality::Exact, Output::Extended, &OTHER)).processor, Some(Cause::Planned("part of the detail stage")));
        assert_eq!(step(file(Size::Full, Space::Srgb, &OTHER)).processor, None);
        assert_eq!(step(file(Size::Full, Space::DisplayP3, &OTHER)).processor, Some(Cause::Planned("file in a wide colour space")));
        assert_eq!(step(file(Size::Fitted, Space::DisplayP3, &OTHER)).processor, None);
    }

    #[test]
    fn what_does_not_exist_is_refused() {
        let no = |p: Result<Plan, Refused>| assert!(matches!(p, Err(Refused::NoWay(_))), "{p:?}");
        let film = Facts { no_wide: Some("film"), ..SIGMA };
        no(view(Part::Whole, Size::Full, Quality::Exact, Output::Extended, &film));
        no(way(false, CROP, Size::Full, Quality::Exact, Output::Extended, true, &SIGMA));
        no(view(CROP, Size::Fitted, Quality::Exact, Output::Srgb8Tables, &SIGMA));
        no(view(Part::Whole, Size::Half, Quality::Exact, Output::Srgb8Tables, &SIGMA));
        no(view(Part::Whole, Size::Full, Quality::Exact, Output::Space(Space::Srgb), &SIGMA));
        no(way(true, Part::Whole, Size::Full, Quality::Exact, Output::Extended, false, &SIGMA));
        no(way(true, Part::Whole, Size::Full, Quality::Preview, Output::Srgb8Tables, false, &SIGMA));
        no(view(Part::Whole, Size::Full, Quality::Exact, Output::Scene, &SIGMA));
        no(way(true, Part::Whole, Size::Fitted, Quality::Exact, Output::Light, false, &OTHER));
        no(way(true, Part::Rows([0, 10]), Size::Full, Quality::Exact, Output::Srgb16, false, &OTHER));
        assert!(way(true, Part::Rows([0, 10]), Size::Full, Quality::Exact, Output::Srgb16, false, &Facts { in_rows: true, ..OTHER }).is_ok());
        no(file(Size::Fitted, Space::Srgb, &SIGMA));
        no(file(Size::Fitted, Space::Srgb, &Facts { stands_in: true, ..OTHER }));
        assert!(file(Size::Fitted, Space::Srgb, &OTHER).is_ok() && file(Size::Full, Space::Srgb, &SIGMA).is_ok());
        assert!(view(Part::Whole, Size::Half, Quality::Exact, Output::Srgb8Tables, &OTHER).is_ok());
    }
}
