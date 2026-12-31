//! Carries a plan out: the ways of the open document of a view (those of an output: `output.rs`).

use super::{output, plan, sigma, Base, Camera, Facts, Origin, Output, Part, Photo, Picture, Pixels, Refused, Request, Size, Slip, Source};
use crate::docs::Entry;
use crate::jobs::with_denoised;
use develop::{Rgb16, Session, Settings};
use pools::compute_path::Cause;
use pools::Stage;
use rawdev::RawDoc;
use std::sync::Mutex;

pub(super) type Live<'a> = &'a (dyn Fn() -> bool + Sync);
/// The pixels, what they are, what they were made from, and the enlargement of the grain.
pub(super) type Made = (Pixels, Origin, Source, usize);

/// Develops the picture `r` asks for ([`plan`] decides the way). `keep_going`: does anybody still wait for it?
pub fn render(r: &Request, keep_going: Live) -> Result<Picture, Refused> {
    let (made, rows) = pools::card::with_purpose(r.purpose, || {
        pools::compute_path::collect(|| match r.photo {
            Photo::Open(Entry { foreign: Some(doc), .. }) => other(r, doc),
            Photo::Open(e @ Entry { session: Some(session), .. }) => foveon(r, e, session, keep_going),
            Photo::Open(_) => Err(Refused::Failed("the photo is not open any more".into())),
            Photo::Output(opened) => output::render(r, opened, keep_going),
        })
    });
    let (pixels, origin, source, factor) = made?;
    Ok(Picture { pixels, origin, source, factor, slip: Slip(rows) })
}

/// What keeps the stage of every photo on the processor.
fn session_cause(stage: Stage) -> Option<Cause> {
    pools::compute_path::session_reason().map(Cause::from).or_else(|| (!pools::exec::stage(stage)).then_some(Cause::Planned("stage planned on the processor")))
}

impl Facts {
    /// Of a photo of another camera.
    pub fn other(doc: &RawDoc, s: &Settings) -> Facts {
        let no_wide = if s.film.is_active() { Some("film") } else { s.tone_eq_mask.then_some("tone equalizer mask view") };
        Facts { camera: Camera::Other, base: Base::NotUsed, damaged: false, stands_in: doc.stands_in(), no_draft: false, in_rows: false, no_wide, output_on_processor: doc.output_on_processor(s), session: session_cause(Stage::RawFusion) }
    }

    /// Of a Sigma photo; `ready`: its exact base for these settings is there.
    pub fn sigma(session: &Session, s: &Settings, ready: bool) -> Facts {
        let s = &*s.effective();
        Facts {
            camera: Camera::Sigma,
            base: if !sigma::uses_base(s) { Base::NotUsed } else if ready { Base::Ready } else { Base::Missing },
            damaged: session.damage.is_some(),
            stands_in: false,
            no_draft: session.cal.is_classic() && !s.variant.is_standard(),
            in_rows: false,
            no_wide: develop::session::no_wide_display(&session.cal, s),
            output_on_processor: develop::session::output_on_processor(&session.cal, s, sigma::uses_base(s) && s.spp_key(&session.path).mono),
            session: session_cause(Stage::SigmaOut),
        }
    }
}

fn extended(width: usize, height: usize, rgb: Vec<f32>) -> Pixels {
    Pixels::Extended { width, height, rgb }
}

const NO_WIDE: Refused = Refused::NoWay("no wide-gamut output");

/// The open document of another camera.
fn other(r: &Request, doc: &RawDoc) -> Result<Made, Refused> {
    let s = r.settings;
    let way = plan(r, &Facts::other(doc, s))?;
    let image = |img: Rgb16| Ok((Pixels::Rgb16(img), way.origin, way.source, 1));
    let made = |f: &dyn Fn() -> Result<Rgb16, String>| with_denoised(Some(doc), s, f).map_err(Refused::Failed);
    if r.output == Output::Extended {
        let wide = with_denoised(Some(doc), s, || match (r.part, r.size) {
            (Part::Crop { region, stage }, _) => rawdev::color::render_region_encoded_in(doc, s, region, stage),
            (_, Size::Fitted) => rawdev::color::render_preview_encoded(doc, s),
            _ => rawdev::color::render_full_encoded(doc, s),
        });
        let w = wide.map_err(Refused::Failed)?.ok_or(NO_WIDE)?;
        return Ok((extended(w.width, w.height, w.rgb), way.origin, way.source, 1));
    }
    match (r.part, r.size) {
        (Part::Crop { region, stage }, _) => image(made(&|| doc.render_region_in(s, region, stage))?),
        (Part::Loupe { region, factor }, _) => match made(&|| doc.render_grain_region(s, region, factor)) {
            Ok(img) => Ok((Pixels::Rgb16(img), way.origin, way.source, factor)),
            Err(e) => {
                eprintln!("grain loupe: {e}; full pixel view");
                image(made(&|| doc.render_region(s, region))?)
            }
        },
        (Part::Rows(_), _) => unreachable!("refused by the plan"),
        (Part::Whole, Size::Full) => image(made(&|| doc.render_full(s))?),
        (Part::Whole, Size::Half) => image(made(&|| doc.render_half(s))?),
        (Part::Whole, Size::Fitted) => image(made(&|| Ok(doc.render_preview(s)))?),
    }
}

/// The open document of a Sigma photo.
fn foveon(r: &Request, e: &Entry, session: &Mutex<Session>, live: Live) -> Result<Made, Refused> {
    let s = r.settings;
    let gone = || Refused::Failed("the photo is not open any more".into());
    let fitted = match r.size {
        Size::Fitted => Some(crate::jobs::sigma_preview(e.previews.as_ref().ok_or_else(gone)?, s).clone()),
        _ => None,
    };
    let (way, damaged) = {
        let sess = crate::jobs::timed_session_lock(session);
        let ready = match (&fitted, r.part.region()) {
            (Some(p), _) => p.spp.is_some(),
            (None, Some(region)) => sess.spp_ready_for(s, region),
            (None, None) => sess.has_spp_for(s),
        };
        (plan(r, &Facts::sigma(&sess, s, ready))?, sess.damage.is_some())
    };
    if let Some(p) = fitted {
        let cal = e.cal.as_ref().ok_or_else(gone)?;
        let pixels = match r.output {
            Output::Extended => p.render_wide(cal, s).map_err(Refused::Failed)?.map(|i| extended(i.width, i.height, i.data)).ok_or(NO_WIDE)?,
            _ => Pixels::Rgb16(p.render(cal, s)),
        };
        return Ok((pixels, way.origin, way.source, 1));
    }
    let (pixels, factor) = match (r.output, r.part) {
        (Output::Extended, part) => {
            let i = sigma::wide(session, s, part.region(), live)?.ok_or(NO_WIDE)?;
            (extended(i.width, i.height, i.data), 1)
        }
        (_, Part::Whole | Part::Rows(_)) => (Pixels::Rgb16(sigma::whole(session, s, live)?), 1),
        (_, Part::Crop { region, .. }) => (Pixels::Rgb16(sigma::crop(session, s, region, 1, live)?.0), 1),
        (_, Part::Loupe { region, factor }) => {
            let (img, factor) = sigma::crop(session, s, region, factor, live)?;
            (Pixels::Rgb16(img), factor)
        }
    };
    // a damaged file whose base could not be made after all
    let rescued = damaged && way.source == (Source::Base { make: true }) && !crate::jobs::timed_session_lock(session).has_spp_for(s);
    Ok((pixels, if rescued { Origin::Rescued } else { way.origin }, way.source, factor))
}
