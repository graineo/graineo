//! Computing a focus stack for [`crate::merged`]: what is known of every frame ([`crate::focus_survey`]:
//! read once, kept for the next change), the plan and an early preview from it, the
//! full resolution (every frame read again), both a frame at a time; the preview kept is the full resolution made
//! smaller. Beside the result lies its depth map (`<key>-depth.hdrc`, [`depth`]).

use crate::merged::{depth_path, store_full, store_preview, MergedSource, Meta, Phase, PREVIEW_EDGE};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

/// The files of a stack: mosaics through [`focus::files`], which decodes them once if there is room, X3F through their
/// linear layers, finished pictures as they open.
pub struct Files<'a> {
    paths: &'a [PathBuf],
    mosaics: focus::files::RawFiles,
}

impl<'a> Files<'a> {
    pub fn new(paths: &'a [PathBuf]) -> Files<'a> {
        Files { paths, mosaics: focus::files::RawFiles::new(paths.to_vec()) }
    }

    /// One frame as the stack reads it, nothing of it kept.
    pub(crate) fn frame(path: &PathBuf) -> Result<focus::frames::Frame, focus::Error> {
        if crate::finished_frames::is_finished(path) {
            return crate::finished_frames::frame(path);
        }
        let mut f = [crate::merged::load_frame(path)?];
        if crate::foveon_frames::is_foveon(path) {
            crate::foveon_frames::share_clip(&mut f);
        }
        let [f] = f;
        Ok(f)
    }
}

impl focus::Source for Files<'_> {
    fn len(&self) -> usize {
        self.paths.len()
    }

    fn load(&self, i: usize) -> Result<focus::frames::Frame, focus::Error> {
        let path = &self.paths[i];
        if crate::foveon_frames::is_foveon(path) || crate::finished_frames::is_finished(path) {
            return Files::frame(path);
        }
        self.mosaics.load(i)
    }

    fn holds(&self) -> u64 {
        self.mosaics.holds()
    }

    fn distance(&self, i: usize) -> Option<f32> {
        self.mosaics.distance(i)
    }
}

/// The files of the second pass: a frame read for it leaves its small picture behind ([`crate::focus_frames`]).
struct Keeping<'a> {
    files: &'a Files<'a>,
    /// key of the pictures and how the frames lie
    lay: Option<(String, crate::focus_frames::Lay)>,
}

impl focus::Source for Keeping<'_> {
    fn len(&self) -> usize {
        focus::Source::len(self.files)
    }

    fn load(&self, i: usize) -> Result<focus::frames::Frame, focus::Error> {
        let f = self.files.load(i)?;
        if let Some((key, lay)) = &self.lay {
            // (a picture that cannot be written is missing later, the stack is not)
            let _ = hdr::profile("focus-picture", || crate::focus_frames::keep(key, lay, i, &f));
        }
        Ok(f)
    }

    fn holds(&self) -> u64 {
        self.files.holds()
    }
}

fn meta_of(plan: &focus::Plan) -> Meta {
    let summary = hdr::Summary { reference: plan.report.reference, ev: Vec::new(), shift: Vec::new(), warnings: Vec::new() };
    Meta { summary, headroom: 1.0, algo: focus::ALGO_VERSION, pattern: plan.pattern, base: None, focus: Some(plan.report.clone()) }
}

pub(crate) fn smaller(m: &hdr::Merged, edge: usize) -> hdr::Merged {
    let f = (edge as f32 / m.w.max(m.h) as f32).min(1.0);
    let (w, h) = (((m.w as f32 * f).round() as usize).max(1), ((m.h as f32 * f).round() as usize).max(1));
    hdr::Merged { px: raw::development::downscale(&m.px, m.w, m.h, w, h), w, h, noise: m.noise }
}

/// What the steps of a stack take, in units of a frame in the second pass (measured on stacks of 10, 21 and 100 frames of
/// 24 MP): a frame in the first pass; the survey from its file; the depth map and the
/// early picture, per frame; everything after the last frame, most of it storing the result.
const MEASURED: f32 = 0.8;
const FROM_FILE: f32 = 0.7;
const EARLY: f32 = 0.14;
pub(crate) const STORED: f32 = 2.5;

/// Shares of the first pass and of the early picture in the work ahead for `src`; the full resolution is the rest.
pub(crate) fn shares(src: &MergedSource, settings: &focus::Settings) -> [f32; 2] {
    let n = src.sources.len();
    if !settings.corrections.is_empty() && crate::merged::cached(&src.base_key) {
        let frames = crate::focus_corrected::frames_ahead(settings, n) as f32;
        let early = EARLY * frames;
        let all = early + frames + STORED;
        return [0.0, early / all];
    }
    let used = n - settings.left_out.as_ref().map_or(0, |l| l.iter().filter(|i| **i < n).count());
    let survey = match crate::focus_survey::known(src) {
        crate::focus_survey::Known::Memory => 0.0,
        crate::focus_survey::Known::File => FROM_FILE,
        crate::focus_survey::Known::No => MEASURED * n as f32,
    };
    let early = EARLY * used as f32;
    let all = survey + early + used as f32 + STORED;
    [survey / all, early / all]
}

/// Part of [`crate::merged::compute_with`] for a focus stack that is not in the cache.
pub(crate) fn compute(src: &MergedSource, settings: &focus::Settings, cancel: &AtomicBool, progress: &(dyn Fn(Phase, f32) + Sync), on_preview: &mut dyn FnMut(&hdr::Merged, &Meta), on_full: &mut dyn FnMut(&hdr::Merged, &Meta)) -> Result<Meta, String> {
    let gone = src.missing();
    if !gone.is_empty() {
        return Err(format!("{}{}", crate::merged::MISSING, crate::merged::names(&gone)));
    }
    let text = |e: focus::Error| e.to_string();
    let files = Files::new(&src.sources);
    let analyze = |f: f32| progress(Phase::Analyze, f);
    let ctl = focus::Control { cancel, progress: &analyze };
    // what holds for every choice of frames and border is kept from the last time
    // (its thread ends with this computation, whichever way that goes)
    let build = crate::focus_build::Build::start(src, settings);
    let survey = hdr::profile("focus-survey", || crate::focus_survey::watched(src, &files, build.as_ref(), &ctl)).map_err(text)?;
    // half of the early part is the depth map, the other half the picture
    let plan_part = |f: f32| progress(Phase::Preview, 0.5 * f);
    let ctl = focus::Control { cancel, progress: &plan_part };
    let plan = hdr::profile("focus-plan", || survey.plan(settings, &ctl)).map_err(text)?;
    let meta = meta_of(&plan);
    let picture_part = |f: f32| progress(Phase::Preview, 0.5 + 0.5 * f);
    let ctl = focus::Control { cancel, progress: &picture_part };
    let mut keeping = Keeping { files: &files, lay: None };
    if let Some(m) = hdr::profile("focus-early", || survey.preview(&plan, &ctl)).map_err(text)? {
        let lay = crate::focus_frames::Lay::of(&survey);
        keeping.lay = crate::focus_frames::key_of(src).filter(|key| crate::focus_frames::store_lay(key, &lay).is_ok()).map(|key| (key, lay));
        on_preview(&m, &meta);
    }
    drop((survey, build));
    let hook = crate::merged::demosaic_hook();
    let used = plan.used().len() as f32;
    let frames = used / (used + STORED);
    let full = |f: f32| progress(Phase::Full, frames * f);
    let ctl = focus::Control { cancel, progress: &full };
    let mut m = hdr::profile("focus-full", || focus::fuse(&keeping, &plan, focus::Method::Auto, Some(&hook), &ctl)).map_err(text)?;
    ctl.check().map_err(text)?;
    hdr::profile("focus-quantize", || hdr::store::quantize(&mut m));
    ctl.check().map_err(text)?;
    let pv = hdr::profile("focus-smaller", || smaller(&m, PREVIEW_EDGE));
    ctl.check().map_err(text)?;
    on_preview(&pv, &meta);
    sysdirs::cache_root::create_dir_all(crate::merged::cache_dir()).map_err(|e| e.to_string())?;
    hdr::store::write(&depth_path(&src.key), &plan.depth_picture()).map_err(|e| e.to_string())?;
    drop(plan);
    store_preview(src, &pv, &meta)?;
    drop(pv);
    on_full(&m, &meta);
    hdr::profile("focus-store", || store_full(src, &m, &|part| {
        progress(Phase::Full, frames + (1.0 - frames) * part);
        ctl.goes_on()
    }))?;
    Ok(meta)
}

/// The depth map stored beside the result `key`: per pixel depth (0 first frame … 1 last), how certain it is, and 1
/// where a frame is missing. It covers the area of the result.
pub fn depth(key: &str) -> Option<hdr::Merged> {
    hdr::store::read(&depth_path(key)).ok()
}

/// [`depth`] as it is looked at ([`focus::calm`]): computed each time from the stored map and the preview of the result.
/// For the eye only: where the picture came from, the stored map says.
pub fn calm_depth(key: &str) -> Option<hdr::Merged> {
    let frames = crate::merged::read_meta(key)?.focus?.share.len();
    let map = depth(key)?;
    Some(hdr::profile("focus-calm", || focus::calm::calm(&map, crate::merged::read_preview(key).as_ref(), frames)))
}

/// Is there a depth map of `key` (a focus stack, finished)?
pub fn has_depth(key: &str) -> bool {
    depth_path(key).is_file()
}
