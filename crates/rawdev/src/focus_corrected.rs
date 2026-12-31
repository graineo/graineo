//! Computing a focus stack with corrections for [`crate::merged`]: the stack beneath is a result of its own (its own
//! key, computed only when it is missing), every correction computes its place alone ([`focus::corrections`]), and the
//! places are laid over it. Changing one correction therefore reads the few frames of its range and nothing else;
//! switching one off or on reads no frame at all while the photo is worked on.

use crate::focus_merged::{smaller, Files, STORED};
use crate::merged::{cached, compute_beneath, depth_path, is_live, memory_limit, read_full, read_meta, read_preview, store_full, store_preview, MergedSource, Meta, Phase, PREVIEW_EDGE};
use focus::corrections::{lay, reach, Patch, Places};
use focus::Correction;
use pools::platform::{memory_pressure, Pressure};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// What the photo worked on keeps in memory for the next change.
#[derive(Default)]
struct Kept {
    /// the stack beneath at full resolution
    beneath: Option<(String, Arc<hdr::Merged>)>,
    /// places computed, the last used first
    places: Vec<(Place, Arc<Patch>)>,
}

/// What a computed place depends on, but for where it lies.
#[derive(Clone, PartialEq)]
struct Place {
    sources: Vec<u8>,
    far_first: Option<bool>,
    frames: Vec<usize>,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn kept<T>(f: impl FnOnce(&mut Kept) -> T) -> T {
    f(KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default))
}

/// Give the memory back (another photo, or the system is short of it).
pub(crate) fn release() {
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn pixels(m: &hdr::Merged) -> u64 {
    (m.px.len() * 12) as u64
}

pub(crate) fn bytes() -> u64 {
    kept(|k| k.beneath.as_ref().map_or(0, |b| pixels(&b.1)) + k.places.iter().map(|p| p.1.bytes()).sum::<u64>())
}

fn may_keep(src: &MergedSource) -> bool {
    is_live(src.file) && memory_pressure() == Pressure::Normal
}

/// A computed place that holds all of `at`.
fn known(place: &Place, at: raw::Region) -> Option<Arc<Patch>> {
    let holds = |o: raw::Region| o.x <= at.x && o.y <= at.y && o.x + o.w >= at.x + at.w && o.y + o.h >= at.y + at.h;
    kept(|k| {
        let i = k.places.iter().position(|(p, patch)| p == place && holds(patch.at))?;
        let found = k.places.remove(i);
        k.places.insert(0, found);
        Some(k.places[0].1.clone())
    })
}

fn keep_place(src: &MergedSource, place: Place, patch: &Arc<Patch>) {
    if !may_keep(src) {
        return;
    }
    kept(|k| {
        k.places.insert(0, (place, patch.clone()));
        let (mut sum, limit) = (0, memory_limit() / 4);
        k.places.retain(|(_, p)| {
            sum += p.bytes();
            sum <= limit
        });
    })
}

/// The stack beneath at full resolution, for changing: a copy of the one in memory, or read from the cache.
fn beneath(src: &MergedSource) -> Result<hdr::Merged, String> {
    if let Some(b) = kept(|k| k.beneath.as_ref().filter(|b| b.0 == src.base_key).map(|b| b.1.clone())) {
        return Ok(hdr::Merged { px: b.px.clone(), ..*b });
    }
    let m = hdr::profile("focus-beneath-read", || read_full(&src.base_key)).ok_or("focus stack: the result beneath does not read")?;
    if may_keep(src) && 2 * pixels(&m) <= memory_limit() {
        let own = hdr::Merged { px: m.px.clone(), ..m };
        kept(|k| k.beneath = Some((src.base_key.clone(), Arc::new(m))));
        return Ok(own);
    }
    Ok(m)
}

/// The corrections of `settings` that have an effect.
fn effective(settings: &focus::Settings) -> Vec<&Correction> {
    settings.corrections.iter().filter(|c| !c.off).collect()
}

/// Frames read for the full resolution when the stack beneath is there.
pub(crate) fn frames_ahead(settings: &focus::Settings, n: usize) -> usize {
    let left_out = settings.left_out.clone().unwrap_or_default();
    effective(settings).iter().map(|c| c.frames(n, &left_out).len()).sum()
}

/// Share of the stack beneath in the full resolution, where it has to be computed as well.
const BENEATH: f32 = 0.85;

/// Part of [`crate::merged::compute_with`] for a focus stack with corrections that is not in the cache.
pub(crate) fn compute(src: &MergedSource, settings: &focus::Settings, cancel: &AtomicBool, progress: &(dyn Fn(Phase, f32) + Sync), on_preview: &mut dyn FnMut(&hdr::Merged, &Meta), on_full: &mut dyn FnMut(&hdr::Merged, &Meta)) -> Result<Meta, String> {
    let text = |e: focus::Error| e.to_string();
    let below = src.beneath(settings.base());
    let missing = !cached(&below.key) || read_meta(&below.key).is_none() || read_preview(&below.key).is_none();
    if missing {
        // (its picture is shown as soon as it is there; the corrections follow)
        let most = |phase: Phase, f: f32| progress(phase, if phase == Phase::Full { BENEATH * f } else { f });
        compute_beneath(&below, cancel, &most, on_preview)?;
    }
    let progress = &|phase: Phase, f: f32| match (missing, phase) {
        (false, _) => progress(phase, f),
        (true, Phase::Full) => progress(phase, BENEATH + (1.0 - BENEATH) * f),
        (true, _) => {}
    };
    let mut meta = read_meta(&below.key).ok_or("focus stack: the result beneath does not read")?;
    let report = meta.focus.clone().ok_or("focus stack: no report")?;
    meta.base = Some(below.key.clone());
    let corrections = effective(settings);
    let (n, sources) = (src.sources.len(), crate::focus_survey::id(&src.sources));
    // where every correction lies, and what of it is computed already
    let mut places: Vec<(&Correction, Place, raw::Region, Option<Arc<Patch>>)> = Vec::new();
    for c in corrections {
        let Some(at) = reach(c, &report) else { continue };
        let place = Place { sources: sources.clone().unwrap_or_default(), far_first: settings.far_first, frames: c.frames(n, &report.left_out) };
        let patch = sources.is_some().then(|| known(&place, at)).flatten();
        places.push((c, place, at, patch));
    }
    let files = Files::new(&src.sources);
    let survey = if places.iter().any(|p| p.3.is_none()) {
        let gone = src.missing();
        if !gone.is_empty() {
            return Err(format!("{}{}", crate::merged::MISSING, crate::merged::names(&gone)));
        }
        let part = |f: f32| progress(Phase::Analyze, f);
        Some(hdr::profile("focus-survey", || crate::focus_survey::of(src, &files, &focus::Control { cancel, progress: &part })).map_err(text)?)
    } else {
        None
    };
    let base = settings.base();
    let made = survey.as_ref().map(|survey| Places { survey, settings: &base, report: &report });
    // the quick picture
    let quiet = |_: f32| {};
    let ctl = focus::Control { cancel, progress: &quiet };
    let mut quick = read_preview(&below.key).ok_or("focus stack: the preview beneath does not read")?;
    hdr::profile("focus-correct-early", || -> Result<(), focus::Error> {
        for (k, (c, _, _, patch)) in places.iter().enumerate() {
            progress(Phase::Preview, k as f32 / places.len() as f32);
            match (patch, &made) {
                (Some(p), _) => lay(&mut quick, &report, c, &p.picture, p.at, false)?,
                (None, Some(made)) => {
                    if let Some((small, at)) = made.small(c, &ctl)? {
                        lay(&mut quick, &report, c, &small, at, false)?;
                    }
                }
                (None, None) => {}
            }
            ctl.check()?;
        }
        Ok(())
    })
    .map_err(text)?;
    on_preview(&quick, &meta);
    drop(quick);
    // the places at full resolution
    let hook = crate::merged::demosaic_hook();
    let reads = |p: &(&Correction, Place, raw::Region, Option<Arc<Patch>>)| if p.3.is_none() { p.1.frames.len() as f32 } else { 0.0 };
    let all = places.iter().map(reads).sum::<f32>() + STORED;
    let mut done = 0.0;
    for p in &mut places {
        let frames = reads(p);
        if let (None, Some(made)) = (&p.3, &made) {
            let part = |f: f32| progress(Phase::Full, (done + frames * f) / all);
            let ctl = focus::Control { cancel, progress: &part };
            let patch = hdr::profile("focus-correct-place", || made.full(&files, p.0, Some(&hook), &ctl)).map_err(text)?;
            p.3 = patch.map(Arc::new);
            if let (Some(patch), true) = (&p.3, sources.is_some()) {
                keep_place(src, p.1.clone(), patch);
            }
        }
        done += frames;
    }
    drop(made);
    drop(survey);
    ctl.check().map_err(text)?;
    let mut m = beneath(src)?;
    let mut depth = crate::focus_merged::depth(&below.key);
    hdr::profile("focus-correct-lay", || -> Result<(), focus::Error> {
        for (c, _, _, patch) in &places {
            let Some(p) = patch else { continue };
            lay(&mut m, &report, c, &p.picture, p.at, false)?;
            if let Some(d) = &mut depth {
                lay(d, &report, c, &p.depth, p.at, true)?;
            }
            ctl.check()?;
        }
        Ok(())
    })
    .map_err(text)?;
    drop(places);
    hdr::store::quantize(&mut m);
    on_full(&m, &meta);
    let pv = smaller(&m, PREVIEW_EDGE);
    on_preview(&pv, &meta);
    if let Some(d) = depth {
        hdr::store::write(&depth_path(&src.key), &d).map_err(|e| e.to_string())?;
    }
    store_preview(src, &pv, &meta)?;
    drop(pv);
    let frames = done / all;
    hdr::profile("focus-store", || store_full(src, &m, &|part| {
        progress(Phase::Full, frames + (1.0 - frames) * part);
        ctl.goes_on()
    }))?;
    Ok(meta)
}
