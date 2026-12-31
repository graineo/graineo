//! Facts of a photo zoomed in, as the planner (`detail_plan`) needs them: the same for the main window (`App::viewer`)
//! and the second one (`second_window_plan.rs`), so that both ask by the same rules.

use std::path::Path;

use develop::geometry::Frame;
use develop::Settings;
use engine::docs::Loaded;
use engine::DocId;
use pools::need::{self, Need, Way};

use crate::detail_plan::{Have, StageFacts};

/// A part of Sigma's base computed on its own: photo, key, rectangle.
pub(crate) type BasePart = (DocId, develop::SppKey, [usize; 4]);

/// Bounding rectangle in the source image of a visible part whose corners are `uv` (fractions of the shown photo).
pub(crate) fn visible_region(frame: &Frame, uv: [[f32; 2]; 4], full: [usize; 2]) -> [usize; 4] {
    let pts = uv.map(|u| frame.to_src(u));
    let (x0, x1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    let (y0, y1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    crate::darkroom_loupe::source_region([x0.max(0.0).floor(), y0.max(0.0).floor(), x1.min(full[0] as f32).ceil(), y1.min(full[1] as f32).ceil()], full)
}

fn pixels(l: &Loaded) -> u64 {
    (l.full_size[0] * l.full_size[1]) as u64
}

/// What the whole image of these settings needs on top of what is there (`pools::need`, the one estimate); the
/// browser's interface holds no documents: there a whole image of another format counts as not prepared.
pub(crate) fn whole_need(l: &Loaded, s: &Settings) -> Need {
    match l.previews.foreign {
        true => engine::doc_query::whole_need(l.doc(), s).unwrap_or_else(|| need::whole_image(Way::Bayer { detail: true }, pools::gpu_allowed(), pixels(l))),
        false => need::whole_image(Way::Merrill, pools::gpu_allowed(), pixels(l)),
    }
}

/// Room for the whole image of the photo on screen: memory as such, not the pressure veto of work ahead.
pub(crate) fn whole_room(need: Need) -> bool {
    use pools::platform::{memory_available_now, memory_pressure, Pressure};
    engine::mem_budget::room(memory_available_now(), need.ram) && memory_pressure() != Pressure::Critical && (need.card == 0 || pools::gpu_device::room(need.card))
}

/// Is Sigma's exact base there for these settings (or not needed)? Which base is installed is a state the engine
/// delivers with the previews (`Previews::base`), read without reaching into the session. `region`: a crop, which a
/// part of the base serves as well (the rule of `Session::spp_ready_for`); `None`: the whole image. `gave_up`: there
/// will be none; ready then only a damaged file, whose rescued part is developed without it. Any other photo keeps the
/// last good picture ([`full_missing`]).
pub(crate) fn base_ready(parts: &[BasePart], l: &Loaded, path: &Path, s: &Settings, region: Option<[usize; 4]>, gave_up: bool) -> bool {
    !l.previews.sigma
        || !develop::Session::uses_spp(s)
        || gave_up && l.damage.is_some()
        || l.previews.base.fits(develop::session::spp_key_hash(&s.spp_key(path)))
        || region.is_some_and(|r| parts.iter().any(|(d, k, at)| *d == l.doc() && develop::session::window_serves(k, *at, path, s, l.full_size, r)))
}

/// The short hint over a zoomed photo whose full resolution cannot be made.
pub(crate) fn full_missing() -> &'static str {
    crate::tr("Volle Auflösung nicht verfügbar")
}

/// What the owner of the base / detail stage says about computing a part of it (`detail_plan::stage_extent`): Sigma – a
/// Merrill colour base whose settings need nothing of the whole image, not computed on the card; other formats – their
/// detail stage (`rawdev::RawFacts::part_possible`).
pub(crate) fn stage(l: &Loaded, path: &Path, s: &Settings) -> StageFacts {
    let margin = rawdev::RawDoc::region_margin(s, l.full_size);
    let (part_possible, on_card) = match &l.facts {
        None if develop::Session::uses_spp(s) => {
            let key = s.spp_key(path);
            let possible = develop::spp::window_possible(path, &key) && !develop::session::needs_whole_base_for_parts(&s.effective(), path);
            (possible, key.engine == develop::SppEngine::Fast && pools::gpu_allowed())
        }
        Some(doc) => (doc.part_possible(s), doc.detail_on_card),
        None => (false, false),
    };
    StageFacts { margin, part_possible, on_card }
}

/// Notes the settings of the photo on screen and returns how long (s) they have rested. A new state ends the crops and
/// the whole image of the old one: old and new settings are never mixed.
pub(crate) fn settings_rest(since: &mut Option<(Settings, f64)>, edits: &engine::live::Counter, full_job: &mut Option<(Settings, (usize, u64), f64)>, s: &Settings, now: f64) -> f64 {
    if since.as_ref().is_none_or(|(of, _)| of != s) {
        *since = Some((s.clone(), now));
        edits.bump();
    }
    if full_job.as_ref().is_some_and(|(of, _, _)| of != s) {
        *full_job = None;
    }
    since.as_ref().map_or(0.0, |(_, t)| now - t)
}

/// An image held, for the planner.
pub(crate) fn have<'a, T>(slot: &'a Option<(T, [usize; 4], Settings)>) -> Option<Have<'a>> {
    slot.as_ref().map(|(_, region, settings)| Have { region: *region, settings })
}
