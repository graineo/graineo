//! The plain data of an opened non-Sigma photo that the user interface reads: camera, kind, white balance values,
//! looks, engine, merge and HDR state. Taken once from the [`RawDoc`] when it is opened ([`RawFacts::of`]); the
//! document itself (pixels, caches, decoder) stays with the engine. Serialisable, so that it can cross a message
//! boundary (web version) unchanged.

use crate::doc::{apple, RawDoc};
use develop::Settings;
use serde::{Deserialize, Serialize};

/// Plain data of an opened non-Sigma photo (see the module documentation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawFacts {
    /// file the engine opened (for an archived RAW the cached copy)
    pub path: std::path::PathBuf,
    pub maker: String,
    pub model: String,
    pub sensor: raw::Sensor,
    /// lens named in the file
    pub lens: Option<String>,
    pub iso: Option<u32>,
    /// sensor kind and container ("Bayer CR3", "X-Trans RAF", "JPEG" …), no name, no path
    pub family: String,
    /// level per channel at which the white balance sample counts as blown (camera RGB of a graineo RAW times the
    /// as-shot gains, a merged photo its headroom times that; 1 for finished images and the Apple path)
    pub sample_white: [f32; 3],
    /// finished image (JPEG/HEIC/TIFF/PNG): without demosaic, tone curve, lens profile, camera look
    pub finished: bool,
    /// finished image whose own pixels go above SDR white
    pub above_white: bool,
    /// as-shot white balance as (Kelvin, tint)
    pub as_shot: (f32, f32),
    /// automatic white balance as (Kelvin, tint)
    pub auto_temp_tint: (f32, f32),
    /// all bundled looks of this camera
    pub looks: Vec<String>,
    /// bundled look matching the picture style of the shot
    pub auto_look: Option<String>,
    /// key of a learned look for this shot (`camera/style`)
    pub learn_key: Option<String>,
    /// picture style of the shot
    pub picture_style: Option<Style>,
    /// Apple path: the system RAW engine decodes
    pub apple: Option<Apple>,
    /// merged photo (HDR)
    pub merged: Option<Merged>,
    /// largest brightening of the HDR gain map (iPhone etc.), if the photo has one
    pub hdr_headroom: Option<f32>,
    /// noise of the middle detail layer per channel, when the photo has a noise profile (own noise reduction possible)
    pub noise_layers: Option<[f32; 6]>,
    /// the own noise reduction can work on this photo ([`RawDoc::noise_possible`]; a finished image's noise model follows
    /// once a noise reduction is set)
    #[serde(default)]
    pub noise_possible: bool,
    /// the value of `RawAdjust::engine` the document was opened for
    pub engine_request: Option<String>,
    /// what the white balance picker needs to turn a sample into a light
    pub wb_pick: crate::wb_pick::Basis,
    /// why the tone curve matched to the camera JPEG ([`crate::learn::MATCHED_LOOK`]) could not be computed (after a
    /// try; the engine reports a later try with the render, see [`RawDoc::matched_error`])
    #[serde(default)]
    pub matched_error: Option<String>,
    /// finished image: the lensfun profile found and whether it applies automatically
    #[serde(default)]
    pub lens_status: Option<crate::LensStatus>,
    /// what decides whether the detail stage can be computed in parts ([`Self::part_possible`])
    #[serde(default)]
    pub parts: PartFacts,
    /// the graphics card computes the detail stage ([`RawDoc::detail_on_card`], when the photo was opened)
    #[serde(default)]
    pub detail_on_card: bool,
}

/// The document's side of [`part_possible`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PartFacts {
    /// neither the Apple path nor a merged photo, and a finished image or a Bayer/X-Trans mosaic
    pub base: bool,
    /// the neural denoising can run on this photo ([`crate::ai_denoise::applicable`]; the module is asked when deciding)
    pub ai_applicable: bool,
    /// the highlight method exists for this photo (the mosaic of a RAW graineo decodes)
    pub highlight_method: bool,
}

impl PartFacts {
    pub fn of(doc: &RawDoc) -> Self {
        let others = doc.finished || doc.apple.is_some() || doc.merged.is_some();
        PartFacts {
            base: doc.apple.is_none() && doc.merged.is_none() && (doc.finished || matches!(doc.info.sensor, raw::Sensor::Bayer | raw::Sensor::XTrans)),
            ai_applicable: crate::ai_denoise::applicable(doc),
            highlight_method: !others,
        }
    }
}

/// Can the detail stage of these settings be computed in parts (`RawDoc::part_possible`, the view's planner)? Not with
/// the neural denoising or the highlight method at work, film, local adjustments, the Apple path or a merged photo.
pub fn part_possible(f: &PartFacts, s: &Settings) -> bool {
    let eff = RawDoc::effective_of(s);
    let e = &*eff;
    // as `RawDoc::detail_key`: neural denoising only where it can run, the highlight method only where it exists
    let ai = crate::ai_denoise::percent(e) > 0 && f.ai_applicable && crate::ai_denoise::module_ready();
    let hl = f.highlight_method && e.raw.highlight_recovery == develop::HighlightRecovery::Segments;
    f.base && !ai && !hl && !e.film.is_active() && !develop::local::active(e)
}

/// Picture style of the shot (what the interface shows of it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Style {
    pub model: String,
    pub style: String,
}

/// The Apple engine of the document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Apple {
    /// decoder version used
    pub used: String,
    /// automatic fallback (graineo cannot decode the file) rather than chosen
    pub fallback: bool,
    /// settings value that pins the version used
    pub pin_value: String,
    /// the version requested in the document when the system does not offer it
    pub pinned_missing: Option<String>,
    /// what the engine says about the file (versions offered)
    pub probe: raw::apple::Probe,
    /// why graineo cannot decode the file, if known
    pub graineo_blocked: Option<String>,
}

/// Merge state of a merged photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Merged {
    /// the result is not there yet: the reference frame stands in
    pub pending: bool,
    /// recipe, sources and cache key of the result shown
    pub source: crate::merged::MergedSource,
    /// stored facts of the result shown (summary, headroom)
    pub meta: crate::merged::Meta,
    /// the reference frame is not there (see [`crate::doc::Merged::offline`])
    pub offline: bool,
}

impl RawFacts {
    /// See [`RawDoc::part_possible`].
    pub fn part_possible(&self, s: &Settings) -> bool {
        part_possible(&self.parts, s)
    }

    pub fn of(doc: &RawDoc) -> Self {
        RawFacts {
            path: doc.path.clone(),
            maker: doc.info.maker.clone(),
            model: doc.info.model.clone(),
            sensor: doc.info.sensor,
            lens: doc.info.exif.lens.clone(),
            iso: doc.info.exif.iso,
            family: family(doc),
            sample_white: if !doc.finished && doc.apple.is_none() {
                merged_white(doc.info.wb.unwrap_or([1.0; 3]), doc.merged.as_ref().map(|m| m.meta.headroom))
            } else {
                [1.0; 3]
            },
            finished: doc.finished,
            above_white: doc.above_white,
            as_shot: doc.as_shot,
            auto_temp_tint: doc.auto_temp_tint(),
            looks: doc.looks.clone(),
            auto_look: doc.auto_look.clone(),
            learn_key: doc.learn_key.clone(),
            picture_style: doc.picture_style.as_ref().map(|b| Style { model: b.model.clone(), style: b.style.clone() }),
            apple: doc.apple.as_ref().map(|a| Apple { used: a.used.clone(), fallback: a.reason == apple::Reason::Fallback, pin_value: a.pin_value(), pinned_missing: a.pinned_missing.clone(), probe: a.probe.clone(), graineo_blocked: a.graineo_blocked.clone() }),
            merged: doc.merged.as_ref().map(|m| Merged { pending: m.pending, source: m.source.clone(), meta: m.meta.clone(), offline: m.offline }),
            // (reads the gain map with the opening: the interface has no later way to ask the document)
            hdr_headroom: doc.hdr().map(|h| h.headroom),
            noise_layers: doc.known_profile(&doc.preview).map(|p| p.sigma[1]),
            noise_possible: doc.noise_possible(),
            engine_request: doc.engine_request.clone(),
            wb_pick: crate::wb_pick::Basis::of(doc),
            matched_error: doc.matched_error(),
            lens_status: doc.finished.then(|| doc.lens_status()),
            parts: PartFacts::of(doc),
            detail_on_card: doc.detail_on_card(),
        }
    }

    /// Is a learned look of this camera active for this photo (see [`learned_active`])?
    pub fn learned_look(&self) -> Option<(std::sync::Arc<raw::looks::Look>, f32)> {
        learned_active(self.finished, self.learn_key.as_deref())
    }

    /// See [`RawDoc::stands_in`].
    pub fn stands_in(&self) -> bool {
        self.merged.as_ref().is_some_and(|m| m.pending)
    }

    /// See [`RawDoc::engine_fits`].
    pub fn engine_fits(&self, s: &Settings) -> bool {
        engine_fits(self.finished, &self.engine_request, self.apple.as_ref().map(|a| (a.fallback, a.pin_value.as_str())), s)
    }

    /// See [`RawDoc::temp_tint`].
    pub fn temp_tint(&self, s: &Settings) -> (f32, f32) {
        temp_tint(s, self.as_shot, self.auto_temp_tint)
    }

    /// See [`crate::export::hdr_auto`].
    pub fn hdr_auto(&self) -> bool {
        hdr_auto(self.merged.as_ref().is_some_and(|m| m.source.focus.is_none()), self.hdr_headroom.is_some(), self.hdr_source())
    }

    /// See [`crate::export::hdr_source`].
    pub fn hdr_source(&self) -> bool {
        hdr_source(self.finished, self.merged.is_some(), self.hdr_headroom.is_some(), self.above_white)
    }

    /// See [`RawDoc::look_name`].
    pub fn look_name(&self, s: &Settings) -> Option<String> {
        look_name(s)
    }

    /// See [`RawDoc::look_exportable`].
    pub fn look_exportable(&self, s: &Settings) -> bool {
        look_exportable(s)
    }

    pub fn xtrans(&self) -> bool {
        self.sensor == raw::Sensor::XTrans
    }

    /// Is there a reconstruction of blown highlights for this photo? In the mosaic graineo decodes itself (Bayer/X-Trans
    /// RAW) and, since 1.8, in RAWs that arrive already interpolated (linear DNG, Canon sRAW/mRAW).
    pub fn recovery_available(&self) -> bool {
        own_sensor_data(self.finished, self.apple.is_some(), self.merged.is_some(), self.sensor)
    }

    /// See [`crate::ai_denoise::applicable`].
    pub fn ai_denoise_applicable(&self) -> bool {
        own_sensor_data(self.finished, self.apple.is_some(), self.merged.is_some(), self.sensor)
    }

    /// Display name of the camera.
    pub fn camera(&self) -> String {
        raw::camera_display(&self.maker, &self.model)
    }
}

/// White level of a sample: the gains times the headroom of a merged photo (at least 1).
pub fn merged_white(gains: [f32; 3], headroom: Option<f32>) -> [f32; 3] {
    let h = headroom.unwrap_or(1.0).max(1.0);
    gains.map(|g| g * h)
}

/// "Bayer CR3", "X-Trans RAF", "JPEG" …: sensor kind and container format of a non-Sigma photo.
pub fn family(doc: &RawDoc) -> String {
    let ext = doc.path.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default();
    if doc.finished {
        return if ext.is_empty() { "image".into() } else { ext };
    }
    let kind = match doc.info.sensor {
        raw::Sensor::Bayer => "Bayer",
        raw::Sensor::XTrans => "X-Trans",
        raw::Sensor::Linear => "Linear",
        raw::Sensor::Mono => "Mono",
        _ => "Mosaic",
    };
    format!("{kind} {}", if doc.info.format.is_empty() { ext } else { doc.info.format.to_uppercase() })
}

// The rules below are shared by `RawDoc` and `RawFacts` (one place each).

/// Single-frame sensor data graineo decodes itself (Bayer/X-Trans mosaic or already interpolated linear data).
pub(crate) fn own_sensor_data(finished: bool, apple: bool, merged: bool, sensor: raw::Sensor) -> bool {
    !finished && !apple && !merged && matches!(sensor, raw::Sensor::Bayer | raw::Sensor::XTrans | raw::Sensor::Linear)
}

pub(crate) fn look_name(s: &Settings) -> Option<String> {
    match s.raw.look.as_str() {
        "" | "neutral" | crate::learn::LINEAR_LOOK => None,
        n => Some(n.to_string()),
    }
}

/// The learned look for a photo: none for finished images, else the active entry of the learned list for its key.
/// One rule for [`RawDoc::learned_look`] (which also leaves it out while learning renders the plain development) and
/// [`RawFacts::learned_look`].
pub(crate) fn learned_active(finished: bool, learn_key: Option<&str>) -> Option<(std::sync::Arc<raw::looks::Look>, f32)> {
    if finished {
        return None;
    }
    crate::learn::active(learn_key?)
}

pub(crate) fn look_exportable(s: &Settings) -> bool {
    !s.film.is_active() && look_name(s).is_some()
}

pub(crate) fn engine_fits(finished: bool, request: &Option<String>, apple: Option<(bool, &str)>, s: &Settings) -> bool {
    if finished || s.raw.engine == *request {
        return true;
    }
    request.is_none() && apple.is_some_and(|(fallback, pin)| fallback && s.raw.engine.as_deref() == Some(pin))
}

pub(crate) fn temp_tint(s: &Settings, as_shot: (f32, f32), auto: (f32, f32)) -> (f32, f32) {
    let r = &s.raw;
    match r.wb_mode.as_str() {
        "custom" => (r.temperature, r.tint),
        "auto" => auto,
        v => crate::wb::preset(v).unwrap_or(as_shot),
    }
}

pub(crate) fn hdr_auto(merged: bool, gain_map: bool, source: bool) -> bool {
    merged || gain_map || (develop::HdrOutput::default_on() && source)
}

pub(crate) fn hdr_source(finished: bool, merged: bool, gain_map: bool, above_white: bool) -> bool {
    !finished || merged || gain_map || above_white
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_round_trip() {
        let f = RawFacts {
            path: "/x/a.raf".into(),
            maker: "FUJIFILM".into(),
            model: "X100F".into(),
            sensor: raw::Sensor::XTrans,
            lens: Some("23mm".into()),
            iso: Some(200),
            family: "X-Trans RAF".into(),
            sample_white: [2.0, 1.0, 1.5],
            finished: false,
            above_white: false,
            as_shot: (5200.0, 3.0),
            auto_temp_tint: (5000.0, -2.0),
            looks: vec!["x100f/provia".into()],
            auto_look: Some("x100f/provia".into()),
            learn_key: Some("x100f/provia".into()),
            picture_style: Some(Style { model: "X100F".into(), style: "provia".into() }),
            apple: Some(Apple { used: "8".into(), fallback: true, pin_value: "apple:8".into(), pinned_missing: None, probe: raw::apple::Probe { versions: vec!["8".into()], engine_default: "8".into(), native: [6000, 4000], baseline_exposure: 0.0, as_shot: (5200.0, 3.0) }, graineo_blocked: None }),
            merged: Some(Merged { pending: true, source: crate::merged::MergedSource::new(5, vec!["a.dng".into(), "b.dng".into()], hdr::Settings::default(), "k".into(), "b".into()), meta: crate::merged::Meta { summary: hdr::Summary { reference: 0, ev: vec![0.0, 2.0], shift: vec![0.0; 2], warnings: Vec::new() }, headroom: 4.0, algo: 1, pattern: [[0; 6]; 6], base: None, focus: None }, offline: false }),
            hdr_headroom: Some(3.8),
            noise_layers: Some([1.0; 6]),
            noise_possible: true,
            parts: PartFacts { base: true, ai_applicable: false, highlight_method: true },
            detail_on_card: true,
            engine_request: None,
            wb_pick: crate::wb_pick::Basis::Matrices { gains: [2.0, 1.0, 1.5], calibration: vec![raw::color::Calibration { kelvin: 6504.0, color: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], forward: None }], analog_balance: None },
            matched_error: None,
            lens_status: Some(crate::LensStatus { profile: Some("p".into()), reason: "r".into(), default_on: false }),
        };
        let back: RawFacts = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
        assert_eq!(back, f);
        assert!(back.stands_in() && back.xtrans() && !back.recovery_available());
    }

    /// The look card reads the facts instead of the document: learned look and matched-curve state agree (also after
    /// a try of the matched curve, which the engine reports with `JobResult::MatchedLook`).
    #[test]
    fn look_state_equals_the_document() {
        let dir = sysdirs::temp_dir().join(format!("graineo-facts-look-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let jpg = dir.join("grey.jpg");
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([120 + (x % 9) as u8, 118, 110 + (y % 7) as u8])).save(&jpg).unwrap();
        let mut files = vec![jpg];
        if let Some(d) = std::env::var_os("GRAINEO_TEST_AUTO_DIR") {
            files.push(std::path::Path::new(&d).join("DSCF7106.RAF"));
        }
        for f in files {
            let doc = RawDoc::open(&f, &|| true).unwrap().unwrap();
            let facts = RawFacts::of(&doc);
            assert_eq!(facts.learned_look().map(|l| l.1), doc.learned_look().map(|l| l.1), "{}", f.display());
            assert_eq!(facts.matched_error, doc.matched_error());
            let _ = doc.matched_look();
            assert_eq!(RawFacts::of(&doc).matched_error, doc.matched_error(), "after the try: {}", f.display());
            eprintln!("{}: learned {:?}, matched error {:?}", f.display(), facts.learned_look().is_some(), doc.matched_error());
        }
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// The lens tools read the report and the facts instead of the document: same source, parts and status.
    #[test]
    fn lens_report_equals_the_document() {
        let Some(d) = std::env::var_os("GRAINEO_TEST_AUTO_DIR") else { return };
        let doc = RawDoc::open(&std::path::Path::new(&d).join("DSCF7106.RAF"), &|| true).unwrap().unwrap();
        let _ = doc.render_preview(&Settings::default());
        let r = doc.lens_report().expect("determined with the development");
        assert_eq!(Some(r.source.as_deref()), doc.lens_source_known());
        assert_eq!(Some(r.parts.clone()), doc.lens_parts_known());
        assert_eq!(RawFacts::of(&doc).lens_status, None, "only finished images");
        eprintln!("DSCF7106 lens: {r:?}");
    }
}
