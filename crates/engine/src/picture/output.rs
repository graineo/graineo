//! The pictures of an output: the photo of a file or a print, opened once ([`Opened`]) for every picture the output needs
//! of it (its image or the rows of it, the light for its gain map).

use super::render::{Live, Made};
use super::{plan, Base, Facts, Origin, Output, Part, Photo, Picture, Pixels, Quality, Refused, Request, Size, Source};
use crate::image_kind::ImageKind;
use crate::jobs::OutputSource;
use develop::export::{self, Encoding, Engine};
use develop::{Session, Settings};
use rawdev::RawDoc;
use std::sync::{Mutex, MutexGuard};

/// A photo opened for an output, as its file is on disk.
pub enum Opened {
    /// (the session keeps what it computed, so rendering changes it)
    Sigma(Mutex<Session>),
    Other(RawDoc),
}

impl Opened {
    /// Open the photo of `src`. [`Size::Fitted`]: only for pictures of that size (a large JPEG is decoded reduced). A
    /// merged photo not computed yet is merged first, the neural denoising of its settings is waited for.
    pub fn open(src: &OutputSource, size: Size, live: Live) -> Result<Opened, Refused> {
        let s = &src.settings;
        if crate::image_kind::of(&src.path) == ImageKind::Foveon {
            if size != Size::Full {
                // refused before the file is read
                return Err(Refused::NoWay("a Sigma output is developed in full"));
            }
            return Session::open_for(&src.path, s).map(|sess| Opened::Sigma(Mutex::new(sess))).map_err(|e| Refused::Failed(e.to_string()));
        }
        let doc = if size == Size::Fitted { RawDoc::open_preview_for(&src.path, s, live) } else { RawDoc::open_ahead_for_output(&src.path, s, live) };
        Self::of(doc.map_err(Refused::Failed)?.ok_or(Refused::Superseded)?, s, live)
    }

    /// A document of another camera, opened ahead with [`RawDoc::open_ahead_for_output`].
    pub(crate) fn of(mut doc: RawDoc, s: &Settings, live: Live) -> Result<Opened, Refused> {
        if !doc.stands_in() {
            rawdev::ai_denoise::ensure(&doc, s, live).map_err(Refused::Failed)?;
        }
        // oriented as on opening (also rotated by hand in Lightroom): crop and rotation refer to it
        rawdev::lightroom::apply_orientation(&mut doc);
        Ok(Opened::Other(doc))
    }

    /// The Sigma session; `None`: a photo of another camera.
    pub(crate) fn session(&self) -> Option<MutexGuard<'_, Session>> {
        match self {
            Opened::Sigma(s) => Some(s.lock().unwrap_or_else(|e| e.into_inner())),
            Opened::Other(_) => None,
        }
    }

    /// The values the file `format` in `space` consists of.
    pub(crate) fn output_for(&self, s: &Settings, quality: Quality, format: export::Format, space: graineo_color::Space, options: &export::Options) -> Output {
        match self.session() {
            _ if format.is_scene_linear() => Output::Scene,
            Some(sess) => export::encoding_for(&sess, s, engine_of(quality), format, space, options).into(),
            None if space != graineo_color::Space::Srgb => Output::Space(space),
            None if format.is_16bit() => Output::Srgb16,
            None => Output::Srgb8Tables,
        }
    }
}

/// The picture of an output whose photo is needed only once (a print): opened, developed, closed.
pub fn render_output(src: &OutputSource, size: Size, quality: Quality, output: Output, live: Live) -> Result<Picture, Refused> {
    let opened = Opened::open(src, size, live)?;
    super::render(&Request { photo: Photo::Output(&opened), settings: &src.settings, part: Part::Whole, size, quality, output, purpose: pools::card::purpose() }, live)
}

/// The way of the Sigma photo in `develop::export`.
pub(crate) fn engine_of(quality: Quality) -> Engine {
    if quality == Quality::Draft { Engine::Own } else { Engine::Spp }
}

/// The picture finished with crop, border and output size (the light and the picture of the scene: with crop).
pub(super) fn render(r: &Request, opened: &Opened, live: Live) -> Result<Made, Refused> {
    match opened {
        Opened::Sigma(_) => foveon(r, &mut opened.session().expect("a Sigma photo"), live),
        Opened::Other(doc) => other(r, doc),
    }
}

fn foveon(r: &Request, sess: &mut Session, live: Live) -> Result<Made, Refused> {
    let (s, engine) = (r.settings, engine_of(r.quality));
    let failed = |e: std::io::Error| Refused::Failed(e.to_string());
    let facts = Facts::sigma(sess, s, sess.has_spp_for(s));
    let way = plan(r, &facts)?;
    crate::jobs::ensure_sigma_for(sess, s, engine, live).map_err(Refused::Failed)?;
    if way.source == (Source::Base { make: true }) {
        match sess.ensure_spp(&s.effective()) {
            Err(e) if !facts.damaged => return Err(Refused::NoBase(e)),
            _ => {}
        }
    }
    let picture = |sess: &mut Session, e| export::picture(sess, s, engine, e).map(Pixels::Rgb16).map_err(failed);
    let pixels = match r.output {
        Output::Srgb8Tables => picture(sess, Encoding::Srgb { fine: false })?,
        Output::Srgb16 => picture(sess, Encoding::Srgb { fine: true })?,
        Output::Space(space) => picture(sess, Encoding::Wide(space))?,
        Output::Scene => Pixels::Scene(export::scene(sess, s, engine).map_err(failed)?),
        Output::Light => {
            let scene = export::scene(sess, s, engine).map_err(failed)?;
            Pixels::Light(rawdev::export::HdrPlan::Scene((rawdev::export::luminance(&scene.data), scene.width, scene.height)))
        }
        Output::Extended => unreachable!("refused by the plan"),
    };
    let rescued = facts.damaged && facts.base != Base::NotUsed && way.source != Source::Own && !sess.has_spp_for(s);
    Ok((pixels, if rescued { Origin::Rescued } else { way.origin }, way.source, 1))
}

fn other(r: &Request, doc: &RawDoc) -> Result<Made, Refused> {
    let s = r.settings;
    let space = if let Output::Space(space) = r.output { space } else { graineo_color::Space::Srgb };
    let in_rows = matches!(r.part, Part::Rows(_)) && rawdev::strip_export::picture(doc, s, space).is_some();
    let way = plan(r, &Facts { in_rows, ..Facts::other(doc, s) })?;
    let pixels = match (r.output, r.part, r.size) {
        (Output::Scene, ..) => rawdev::export::scene(doc, s).map(Pixels::Scene),
        (Output::Light, ..) => rawdev::export::hdr_plan(doc, s).map(Pixels::Light),
        (_, Part::Rows([from, to]), _) => rawdev::export::render_rows(doc, s, space, from..to).map(Pixels::Rgb16),
        (.., Size::Fitted) => rawdev::export::render_color_preview(doc, s, space).map(Pixels::Rgb16),
        _ => rawdev::export::render_color(doc, s, space).map(Pixels::Rgb16),
    };
    Ok((pixels.map_err(Refused::Failed)?, way.origin, way.source, 1))
}
