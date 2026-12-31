//! The one planner of the photo on screen: what is computed, in which resolution, when – for every format and every
//! computer class. A set of pure functions of the facts of one moment (photo, view, class), without egui and without
//! the jobs, so that its rules are tested directly, line by line of the decision table below. `App` collects the facts,
//! asks, and carries out the answer (sending the job, setting `spp_due` / `full_due` / `full_job`, the repaint).
//!
//! The computer class comes from `perf_mode` (measured job times, hardware start value, or the user's choice
//! "Genau"/"Sparsam") – lasting properties only. Temporary states (battery, Low Power Mode, heat, memory) are the
//! saving state beside it: it never changes what the view shows, only the background work ([`plan_for`]). The planner
//! turns both into decisions. Decision table (S = strong, W = weak, B = browser):
//!
//! | situation | S | W | B |
//! |---|---|---|---|
//! | fitted, Sigma | preview at once, exact base with the opening ([`sigma_base`]) | preview only (own pipeline with its noise reduction, no mark on the photo); exact base when asked: zoom, base sliders, export, or a preview too rough to show. Per format switchable in `Tuning` (`weak_preview_merrill`, `weak_preview_quattro`; off = base after the dwell) | as W |
//!
//! The own Sigma preview deviates from the exact base (measured 09.12.2026 with `graineo-dev preview-delta` at
//! preview size, default settings): DP3M0454 ΔE00 mean 0.51 / p99 2.19, DP1MhSLI0100 1.19 / 6.62, SDQ_0812 (Quattro,
//! ISO 100) 4.95 / 18.58. Weak computers show it, so that they stay usable at all.
//! | fitted, preview smaller than the photo on screen (high density or large screen, any crop; S also when it is reduced only a little) | as zoomed in: the full resolution, once view and settings rested ([`fitted_sharp`]) | the same after a longer rest; Sigma only once its exact base is there | as W, in parts ([`FITTED_PART`]) |
//! | fitted, other formats | preview stage; full resolution after a dwell if memory allows ([`full_ahead_dwell`], [`full_ahead_now`]) | preview stage only; a finished image gives back its decoded full resolution ([`keep_decoded_full`]) | as W |
//! | fitted, resting (S) | whole image at full resolution prepared in the background, so that zooming computes nothing ([`idle_whole`]) | nothing | nothing |
//! | zoom, whole image of the state there | nothing (zoom guard) | nothing | nothing |
//! | zoom below 50 %, large JPEG | crops at full resolution (unchanged: the whole image follows) | the half-resolution stage, decoded by DCT scaling from the bytes held ([`Request::Half`], [`half_fills`]); full resolution from 50 % on | as W |
//! | zoom, base missing | wait for it ([`Request::WaitForSpp`], whole) | wait for the part of the base the crop needs: only its tiles on the processor (`develop::spp::window_key`); whole where no part is possible (Quattro, Classic, dehaze / tone equalizer of Sigma, film, local adjustments) or the card computes ([`stage_extent`]). Whole-image companions of a part come from the preview (a view stage): Sigma's Fill Light map, the luminance map, dehaze and tone equalizer of other formats; the noise brake from the part itself | as W |
//! | zoom, output stage | crop with margin, then the whole image once the settings rest ([`decide`]) | crop; the rest of the image only on mains power, cool, memory permitting, after a rest without input ([`whole_after_crop`]), in the background | crop only |
//! | zoom, base / detail stage | whole (computed once, every later crop draws from it) | the rectangle of the crop plus the margin its stages declare ([`stage_extent`]), nothing else | as W |
//! | pan (zoomed) | nothing once the whole image is there | nothing once the rest is there (mains); else the part not computed yet, after the view rested ([`SETTLED`]); crops of the same settings stay and are drawn together ([`Facts::kept`]), panning back computes nothing | as W, never the rest |
//! | second window zoomed ([`second_view`]), the photo of the main window | the whole image, once for both windows | the visible part, after the main window has its own | never |
//! | second window zoomed, another photo | opened through the opening cache, its whole image once | opened likewise, the visible part only | never |
//! | second window, saving state | nothing (what is there, enlarged) | nothing | nothing |
//! | export | whole, exact | whole, exact | whole, exact |
//! | next photo ahead | base / full resolution ahead | nothing at full resolution | nothing |
//!
//! "Crop instead of whole" for the base and the detail stage is an answer of this planner ([`Extent`] in
//! [`Request`]), not a switch: the owner of the stage (Sigma's base build, the detail stage of other formats) computes
//! what the answer names and keeps what it computed for the settings state.
//!
//! The rest of a zoomed photo on a weak computer: in the saving state (battery, Low
//! Power Mode, hot, memory critical) never; on mains power it follows once the user rested without input for `Tuning::weak_mains_rest` seconds,
//! nothing else is on its way for the photo and memory and the card's book have room for it (`pools::need`) – in the
//! background lane, stopped by any input or slider (`weak_rest`). Afterwards panning computes nothing, as on a strong
//! computer. Sigma's whole base it needs is computed first, quietly, where only parts of it are there
//! ([`Request::RestBase`]). The browser never.
//!
//! The zoom guard of [`decide`]: **on a strong computer a photo is computed once per settings state as a whole image
//! at full resolution; afterwards every zoom in or out and every pan draws only from that image and computes nothing,
//! until a slider moves or the photo changes.** The first crop with a margin before the whole image stays (fast sharp
//! view of the visible part), but only while the whole image is not on its way yet: beside it, the crop takes the same
//! processor and card, comes hardly earlier and delays the whole image (6240 × 4160: 2.7 s instead of 1.3 s).

use develop::Settings;

use crate::{contains, region_with_margin as with_margin};

use crate::perf_mode::Tuning;

/// The computer class the planner decides for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// graphics card or processor fast enough for the whole image: "Genau"
    Strong,
    /// slow, small card, on battery, hot, memory short, or "Sparsam" chosen
    Weak,
    /// the browser version: 4 GB address space, processor
    Browser,
}

/// What the class means for the planning (numbers from [`Tuning`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub class: Class,
    /// Sigma: dwell after the photo appeared before its exact base starts (s), where the class wants the base without
    /// being asked; zoom and base sliders cut it short
    pub base_dwell: f64,
    /// Sigma: compute the base of the next photo ahead
    pub base_ahead: bool,
    /// other formats: dwell before the full resolution is prepared ahead (s); `None`: never ahead, only when zoomed
    pub full_dwell: Option<f64>,
    /// opened photos kept in memory besides the one on screen
    pub cache_limit: usize,
    /// preload the photo behind as well (otherwise only the next one in the direction of travel)
    pub neighbours_behind: bool,
    /// fitted view resting this long (s): the whole image at full resolution is prepared (strong computers only)
    pub idle_whole_rest: Option<f64>,
    /// Sigma (Merrill, Quattro): the fitted view stays on the own preview until the exact base is asked for
    pub fitted_from_preview: [bool; 2],
    /// weak computers: zoomed in and no input for this long (s) on mains power, the rest of the photo follows
    /// ([`whole_after_crop`])
    pub mains_rest: Option<f64>,
    /// the zoomed second window gets its own full resolution ([`second_view`]); else it enlarges what is there
    pub second_view: bool,
}

/// The plan of a class (pure, tests). `memory_short`: the system reported memory pressure within the last minute –
/// nothing is computed ahead and fewer photos stay in memory, but the photo on screen keeps the dwell of its class
/// (its base comes anyway; waiting saves no memory). `saving`: the temporary saving state (battery, Low Power Mode,
/// heat, memory critical) – the same, and no whole image while resting either; what the view shows stays that of the
/// class (a strong computer on battery shows the exact image).
pub fn plan_for(class: Class, small_memory: bool, memory_short: bool, saving: bool, t: &Tuning) -> Plan {
    let strong = class == Class::Strong;
    let ahead = strong && !memory_short && !saving;
    Plan {
        class,
        base_dwell: if strong { t.exact_base_dwell } else { t.saving_base_dwell },
        base_ahead: ahead,
        full_dwell: ahead.then_some(t.exact_full_dwell),
        cache_limit: if ahead && !small_memory { t.exact_cache } else { t.saving_cache },
        neighbours_behind: ahead,
        // the whole image of the photo on screen is no work ahead: memory pressure "Warn" keeps it (it asks for room)
        idle_whole_rest: (strong && !saving).then_some(t.idle_whole_rest),
        fitted_from_preview: [!strong && t.weak_preview_merrill, !strong && t.weak_preview_quattro],
        // on battery, in Low Power Mode, hot or with memory critical (the saving state): never
        mains_rest: (class == Class::Weak && !saving).then_some(t.weak_mains_rest),
        second_view: class != Class::Browser && !saving,
    }
}

/// The plan now (cheap: atomics and a cached copy of the tuning).
pub fn plan() -> Plan {
    plan_for(crate::perf_mode::class(), crate::perf_mode::small_memory(), crate::perf_mode::memory_short(), crate::perf_mode::saving().is_some(), &crate::perf_mode::tuning())
}

/// When Sigma's exact base of the photo on screen starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BaseStart {
    /// together with opening the photo
    WithOpening,
    /// this many seconds after the photo appeared
    After(f64),
    /// only when asked for (zoom, base sliders, export): the fitted view stays on the own preview
    WhenAsked,
}

/// The facts about the exact base of a Sigma photo.
#[derive(Clone, Copy, Debug, Default)]
pub struct SigmaFacts {
    /// the settings use the exact base (developed view, not switched off)
    pub uses_base: bool,
    /// the own preview is too rough to be shown at this ISO (`preview_hold`): the base is the only picture
    pub preview_withheld: bool,
    /// the user asked for what only the base shows: a base slider changed since opening, or settings the preview
    /// cannot show ([`preview_cannot_show`])
    pub asked: bool,
    /// paging fast right now (the base would be cancelled by the next photo)
    pub paging_fast: bool,
    /// a Quattro photo (else Merrill; Classic cameras open with the exact view anyway)
    pub quattro: bool,
    /// zoomed in, and the base of these settings can be computed in parts (`StageFacts::part_possible`): a weak
    /// computer's zoomed view asks for the parts it shows ([`Request::WaitForSpp`] with a rectangle), not the whole base
    pub zoomed_parts: bool,
}

/// Settings whose effect only the exact base shows (the own preview ignores them): neural denoising, the Foveon
/// detail bands, the lens profile correction of the base, the Quattro detail step and highlight sliders.
pub fn preview_cannot_show(key: &develop::SppKey) -> bool {
    // (the highlight rebuild itself is on by default for Merrill: only moved sliders count)
    key.ai > 0 || key.wavelet.is_some() || key.texture != develop::TEXTURE_NEUTRAL || key.lens.is_some() || key.detail != 0 || !key.highlight.is_default()
}

/// Did a slider whose effect is judged on the exact base move since the photo was opened (noise reduction, Quattro
/// detail, chromatic aberration, neural denoising, Foveon detail bands, highlight sliders)? Colour mode, black & white
/// and binning are not among them: the preview shows them.
pub fn base_sliders_changed(opened: &develop::SppKey, now: &develop::SppKey) -> bool {
    opened.nr != now.nr || opened.detail != now.detail || opened.ca != now.ca || opened.ai != now.ai || opened.wavelet != now.wavelet || opened.texture != now.texture || opened.highlight != now.highlight
}

/// When the exact base of the photo on screen starts.
pub fn sigma_base(p: &Plan, f: &SigmaFacts) -> BaseStart {
    if !f.uses_base {
        return BaseStart::WhenAsked;
    }
    match p.class {
        Class::Strong if f.paging_fast => BaseStart::After(p.base_dwell),
        Class::Strong => BaseStart::WithOpening,
        // zoomed in: the parts of the base the view shows come by themselves (`decide`); the whole base only for the
        // fitted view, the export, or where no part can be computed
        Class::Weak | Class::Browser if f.zoomed_parts => BaseStart::WhenAsked,
        Class::Weak | Class::Browser if f.asked => BaseStart::After(0.0),
        Class::Weak | Class::Browser if f.preview_withheld || !p.fitted_from_preview[usize::from(f.quattro)] => BaseStart::After(p.base_dwell),
        Class::Weak | Class::Browser => BaseStart::WhenAsked,
    }
}

/// Does the exact base follow the opening without being asked (then the first preview may skip its own noise
/// reduction for the few tenths of a second, `preview_hold::first_preview_denoised`)?
pub fn base_follows(p: &Plan, f: &SigmaFacts) -> bool {
    sigma_base(p, f) == BaseStart::WithOpening
}

/// Other formats: seconds after the photo appeared before its full resolution is prepared ahead; `None`: only when
/// zoomed (or exported).
pub fn full_ahead_dwell(p: &Plan) -> Option<f64> {
    p.full_dwell
}

/// Finished images (JPEG, HEIC, TIFF, PNG) are decoded whole on opening: keep that full resolution (strong
/// computers, so that zooming and the full resolution ahead find it), or give it back until zoom or export read the
/// file again (weak computers: ≈ 600 MB less at 50 MP while the photo is fitted; decoding at a reduced size from the
/// start is a step of its own).
pub fn keep_decoded_full(p: &Plan) -> bool {
    p.class == Class::Strong
}

/// Hand the rules the computing core applies while opening a photo to it (`engine::plan_rules`): does Sigma's base
/// follow the opening ([`base_follows`], `preview_hold::first_preview_denoised`), is the decoded full resolution of
/// another format kept ([`keep_decoded_full`]). (The browser's computing core runs apart and keeps its defaults.)
pub fn install_engine_rules() {
    engine::plan_rules::set(engine::plan_rules::Rules {
        base_follows: |uses_base, key| base_follows(&plan(), &SigmaFacts { uses_base, asked: preview_cannot_show(key), quattro: key.prepared, ..Default::default() }),
        keep_decoded_full: || keep_decoded_full(&plan()),
        saving: || crate::perf_mode::class() != Class::Strong || crate::perf_mode::saving().is_some() || crate::perf_mode::memory_short(),
        memory_short: crate::perf_mode::memory_short,
    });
}

/// The facts when the dwell for the full resolution ahead is over.
pub struct FullAheadFacts<'a> {
    /// the full resolution of these settings is there already
    pub full_ready: bool,
    /// a merged photo (HDR, panorama) whose full resolution is not in the cache: preparing it would merge it unasked
    pub merge_needed: bool,
    /// the test switch `GRAINEO_NO_FULL_AHEAD`
    pub switched_off: bool,
    /// the sensor view (inspects visible crops only)
    pub sensor_view: bool,
    /// memory room for it (asked last: logs when there is none)
    pub room: &'a dyn Fn() -> bool,
}

/// Prepare the full resolution of another format ahead now?
pub fn full_ahead_now(p: &Plan, f: &FullAheadFacts) -> bool {
    p.full_dwell.is_some() && !f.full_ready && !f.merge_needed && !f.switched_off && !f.sensor_view && (f.room)()
}

/// The facts of a fitted photo whose preview may be too small for the screen.
pub struct FittedFacts {
    pub class: Class,
    /// screen pixels per image pixel, preview pixels per image pixel
    pub display: f32,
    pub preview: f32,
    /// visible part of the image, in source pixels
    pub pixels: usize,
    /// Sigma's exact base is there, or the photo needs none
    pub base_ready: bool,
    /// the system reports that memory is critical
    pub memory_critical: bool,
}

/// Preview reduced to this share of its size and more: visibly softened by the sampling on screen.
const SLIGHTLY_REDUCED: std::ops::Range<f32> = 0.75..0.98;
/// Below this scale the half level of the full resolution would skip texels (moiré); the reduced preview is better there.
const HALF_LEVEL_FROM: f32 = 0.2;

/// Fitted view: draw and compute the full resolution as if zoomed in? The preview has fewer pixels than the photo takes
/// on the screen (high density or large screens, any crop), so it would be magnified and look soft while 100 % is sharp.
/// Little tolerance: a preview shown one to one is sharp. A strong computer also takes it where the preview is reduced a
/// little ([`SLIGHTLY_REDUCED`]): the screen samples it bilinearly, which costs up to 17 % of the fine contrast (measured
/// at 0.75 … 1 of a 2048 px preview); from the full resolution's half level nothing is lost. Not where memory is critical, not above what the textures may
/// take, and a weak computer does not start Sigma's base for it (it shows its own preview, see the table).
pub fn fitted_sharp(f: &FittedFacts) -> bool {
    let bytes_per_pixel = if f.class == Class::Browser { 8 } else { 5 };
    f.display.is_finite()
        && f.preview > 0.0
        && (f.display > f.preview * 1.02 || f.class == Class::Strong && f.display >= HALF_LEVEL_FROM && SLIGHTLY_REDUCED.contains(&(f.display / f.preview)))
        && f.pixels * bytes_per_pixel <= BUDGET_BYTES
        && !f.memory_critical
        && (f.class == Class::Strong || f.base_ready)
}

/// Seconds the photo, the view and the settings rest before [`fitted_sharp`] computes: short, but paging and slider
/// drags compute nothing; longer where the full resolution takes long.
pub fn fitted_rest(class: Class) -> f64 {
    if class == Class::Strong { 0.3 } else { 0.8 }
}

/// Largest part (pixels) the browser computes at once for a fitted photo: the whole image next to the photo's
/// preparation does not fit its address space.
pub const FITTED_PART: usize = 12_000_000;

/// The first part of `crop` of at most `max` pixels: its longer side halved until it fits.
pub fn part_of(crop: [usize; 4], max: usize) -> [usize; 4] {
    let [x, y, mut w, mut h] = crop;
    while w * h > max.max(1) {
        if w >= h { w = w.div_ceil(2) } else { h = h.div_ceil(2) }
    }
    [x, y, w, h]
}

/// The facts of the fitted view resting on a photo.
pub struct IdleFacts<'a> {
    /// size of the image at full resolution
    pub full: [usize; 2],
    /// seconds the view has rested (no zoom, pan) and the settings have rested
    pub since_view_change: f64,
    pub settings_rest: f64,
    /// a whole-image texture is allowed in this view (not the sensor view), the photo has no HDR gain map, no preset
    /// is hovered
    pub allow_full: bool,
    pub has_gain_map: bool,
    pub hovering: bool,
    pub settings: &'a Settings,
    /// the whole-image slot of the photo
    pub whole: Option<Have<'a>>,
    /// a crop on its way, a whole image on its way / waiting / failed, crops paused
    pub detail_pending: bool,
    pub full_job: Option<&'a Settings>,
    pub full_waiting: bool,
    pub full_failed: Option<&'a Settings>,
    pub blocked: bool,
    /// what the whole image is computed from is there for these settings (Sigma's base, the full resolution of other
    /// formats), so that nothing is computed twice
    pub ready: &'a dyn Fn(&Settings) -> bool,
    /// memory (RAM and the card's book) for the whole image (`pools::need::whole_image`; asked last)
    pub room: &'a dyn Fn() -> bool,
}

/// Strong computer, fitted view resting: prepare the whole image at full resolution of this settings state in the
/// background, so that a zoom finds it (the "computing once more" after zooming in disappears).
pub fn idle_whole(p: &Plan, f: &IdleFacts) -> bool {
    let Some(rest) = p.idle_whole_rest else { return false };
    let [fw, fh] = f.full;
    let bytes = fw * fh * 5;
    let have = f.whole.is_some_and(|h| h.settings == f.settings && contains(h.region, [0, 0, fw, fh]));
    f.allow_full
        && !f.has_gain_map
        && !f.hovering
        && bytes <= BUDGET_BYTES
        && !have
        && f.full_job.is_none()
        && !f.full_waiting
        && f.full_failed != Some(f.settings)
        && !f.blocked
        && !f.detail_pending
        && f.since_view_change >= rest
        && f.settings_rest >= rest
        && (f.ready)(f.settings)
        && (f.room)()
}

/// The facts for the rest of a zoomed photo on a weak computer (mains power, not hot: [`Plan::mains_rest`]).
pub struct RestFacts<'a> {
    /// seconds without input (keys, clicks, scrolling, zoom, pan, sliders)
    pub idle: f64,
    /// memory and the card's book have room for the rest (`pools::need`; asked last)
    pub room: &'a dyn Fn() -> bool,
}

/// Zoomed: may the whole image follow the sharp visible part without being asked? Strong always (the zoom guard);
/// weak only without saving state ([`Plan::mains_rest`]: on mains power, cool), after that rest without input and with
/// room for it; the browser never (pans compute the part they lack).
pub fn whole_after_crop(p: &Plan, r: &RestFacts) -> bool {
    match p.class {
        Class::Strong => true,
        Class::Browser => false,
        Class::Weak => p.mains_rest.is_some_and(|rest| r.idle >= rest) && (r.room)(),
    }
}

/// Seconds until the rest may start on a weak computer that is otherwise ready for it (the view schedules a repaint
/// then); `None`: nothing to wait for.
pub fn rest_due_in(p: &Plan, idle: f64) -> Option<f64> {
    let rest = p.mains_rest.filter(|_| p.class == Class::Weak)?;
    (idle < rest).then_some(rest - idle)
}

/// How much of the base (Sigma) or the detail stage (other formats) an answer needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    /// the whole stage
    Whole,
    /// this rectangle of the stage (x, y, w, h in image pixels; the output crop plus the declared margin of the stages
    /// in between); the owner of the stage rounds it out to its own grid (tiles, demosaic raster) and computes only
    /// what it does not hold yet for these settings
    Rect([usize; 4]),
}

/// What the owner of the base / detail stage says about computing a part of it for the settings now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageFacts {
    /// the reach (image pixels) of the stages between the base / detail stage and the output
    pub margin: usize,
    /// a part can be computed on its own, equal to the same part of the whole stage (Sigma: Merrill colour bases
    /// without whole-image companions, `develop::spp::window_possible`)
    pub part_possible: bool,
    /// the stage would compute on the graphics card (fast for the whole image anyway: a Merrill base in 0.13 s)
    pub on_card: bool,
}

/// The part of the base / detail stage a crop at full resolution needs: strong computers the whole stage (computed
/// once per settings state; every later crop and the whole image draw from it); weak computers and the browser only
/// the crop plus the declared margin – where the stage can compute a part on its own and would not compute on the card
/// (the card computes the whole stage about as fast as the processor a part) – unless that is
/// nearly all of the image anyway.
pub fn stage_extent(class: Class, crop: [usize; 4], full: [usize; 2], stage: StageFacts) -> Extent {
    if class == Class::Strong || !stage.part_possible || stage.on_card {
        return Extent::Whole;
    }
    let stage_margin = stage.margin;
    let [fw, fh] = full;
    let (x0, y0) = (crop[0].saturating_sub(stage_margin), crop[1].saturating_sub(stage_margin));
    let (x1, y1) = ((crop[0] + crop[2] + stage_margin).min(fw), (crop[1] + crop[3] + stage_margin).min(fh));
    let rect = [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)];
    if (rect[2] * rect[3]) as f64 >= NEARLY_ALL * (fw * fh) as f64 {
        Extent::Whole
    } else {
        Extent::Rect(rect)
    }
}

/// Without zoom or pan for this long the view counts as resting (no crop during a gesture).
pub const SETTLED: f64 = 0.15;

/// How the view was last zoomed or moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomWay {
    /// a click on the photo (animated to a known end; its crop is planned for the end, `zoom::Transition::target`)
    Click,
    /// Z / space, ⌘+ ⌘− ⌘0, the toolbar's − / + and percentage
    Key,
    /// the zoom levels of the toolbar's menu ("Einpassen", "100 %" …)
    Menu,
    /// mouse wheel notches (egui smooths them over several frames)
    Wheel,
    /// trackpad pinch, ⌘ / ⌥ + scrolling
    Pinch,
    /// dragging the photo or the navigator frame, two-finger swipe
    Drag,
}

/// Is the end of this way known when it starts (a jump or an animation to a fixed view)? Then its crop is asked for at
/// once; a continuous gesture (wheel, pinch, drag) only once it rested [`SETTLED`] – nothing is computed for its
/// intermediate steps, the enlarged preview and what is already computed stand in meanwhile.
pub fn known_end(way: ZoomWay) -> bool {
    matches!(way, ZoomWay::Click | ZoomWay::Key | ZoomWay::Menu)
}

/// Seconds the view counts as resting for [`Facts::since_view_change`]: `since` the last change; a way with a known
/// end counts as resting from its start. `None`: the way of the last change is not known (counts as a gesture).
pub fn view_rest(way: Option<ZoomWay>, since: f64) -> f64 {
    match way {
        Some(w) if known_end(w) => since.max(SETTLED + 0.001),
        _ => since,
    }
}
/// A hovered preset gets its crop only after the view rested this long.
pub const HOVER_SETTLED: f64 = 0.25;
/// The whole image in the background (visible part already sharp) only once the settings rested this long.
pub const SETTINGS_REST: f64 = 0.5;
/// Margin around the visible part for the first crop (share of its size on each side).
pub const MARGIN: f32 = 0.25;
/// A crop with margin covering at least this share of the image: the whole image right away.
pub const NEARLY_ALL: f64 = 0.6;
/// Crops of the zoomed view kept on a weak computer besides the newest one (all of the same settings): at most this
/// many bytes of textures – about the whole-image texture of a large photo; the oldest go first.
pub const KEPT_BYTES: usize = 256_000_000;
/// Pixels two neighbouring crops overlap (bilinear filtering of a rotated view samples one pixel beyond an edge).
pub const OVERLAP: usize = 2;
/// Texture budget of the whole image plus its half level in 8 bit (bytes per pixel × pixels ≤ 256 MB, ≈ 51 MP);
/// larger images stay with crops. With preserved gamut (8 bytes per pixel) up to 45 MP (`WIDE_FULL_MAX_PIXELS` in
/// `main.rs`), above that the 8-bit whole image (`detail_job`).
pub const BUDGET_BYTES: usize = 256_000_000;

/// An image at full resolution the view holds: its source rectangle and the settings it was computed with.
#[derive(Clone, Copy)]
pub struct Have<'a> {
    pub region: [usize; 4],
    pub settings: &'a Settings,
}

/// The facts of one frame of the zoomed view.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    /// visible part of the image in source pixels
    pub region: [usize; 4],
    /// size of the image at full resolution
    pub full: [usize; 2],
    /// magnification of the film grain loupe (1: plain view)
    pub factor: usize,
    /// seconds since the last zoom or pan
    pub since_view_change: f64,
    /// seconds the current settings have been resting
    pub settings_rest: f64,
    /// largest crop to ask for at once (pixels, [`FITTED_PART`]); the rest follows
    pub max_part: Option<usize>,
    /// while the settings move, ask for the visible part without margin (`engine::sharp_hold::crop_region`)
    pub tight_while_editing: bool,
    /// HDR gain map: its EDR layer works on crops, never the whole image
    pub has_gain_map: bool,
    /// Whether a full-resolution whole-image texture is allowed in this view.
    pub allow_full: bool,
    /// the whole image may follow the sharp visible part without being asked ([`whole_after_crop`])
    pub whole_after_crop: bool,
    /// current settings of the photo
    pub settings: &'a Settings,
    /// hovered preset or film (only when it differs from the settings) and whether it is still the hovered one
    pub hover: Option<&'a Settings>,
    pub hover_is_preset: bool,
    /// the class of the computer: weak computers and the browser keep the crops they computed ([`Self::kept`]) and
    /// ask only for the part that is missing; their base / detail stage only for the rectangle ([`stage_extent`])
    pub class: Class,
    /// what the owner of the base / detail stage says about computing a part of it ([`stage_extent`])
    pub stage: StageFacts,
    /// earlier crops still held (weak computers, or beside the zoomed second window; factor 1): drawn below the
    /// newest, they count for what is covered
    pub kept: &'a [Have<'a>],
    /// the photo has a stage at half resolution (a large JPEG held as bytes, `RawDoc::half_possible`)
    pub half_possible: bool,
    /// screen pixels per image pixel of the view planned for
    pub view_scale: f32,
    /// settings of the half-resolution image held
    pub half: Option<&'a Settings>,
    /// the detail image for `factor` (grain loupe: its own slot), the whole-image slot, the hover crop
    pub detail: Option<Have<'a>>,
    pub whole: Option<Have<'a>>,
    pub detail_hover: Option<Have<'a>>,
    /// a crop job is on its way; a failed one pauses further attempts (`blocked`)
    pub detail_pending: bool,
    pub blocked: bool,
    /// settings of the whole image being computed, a finished one waiting for the view to rest, settings for which
    /// the whole image failed
    pub full_job: Option<&'a Settings>,
    pub full_waiting: bool,
    pub full_failed: Option<&'a Settings>,
    /// Sigma's exact base is there for these settings (or not needed): for the whole image (`None`) or for a crop – a
    /// part of the base computed on its own serves a crop inside it; asked only where it decides something
    pub ready: &'a dyn Fn(&Settings, Option<[usize; 4]>) -> bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    Nothing,
    /// the base for these settings is missing: wait (the view keeps the zoomed preview), look again in 100 ms;
    /// `stage`: how much of the base the crop needs
    WaitForSpp { stage: Extent },
    /// the whole photo at half resolution (weak computers below 50 %, [`half_fills`])
    Half,
    /// crop at full resolution (`hover`: with the hovered settings, without margin); `stage`: how much of the base /
    /// detail stage it needs
    Region { hover: bool, region: [usize; 4], stage: Extent },
    /// whole image (`nearly_all`: the visible part was nearly all of it; else in the background, sharp already);
    /// `quiet`: the rest of a weak computer – background lane, stopped by the next input (`weak_rest`)
    Full { nearly_all: bool, quiet: bool },
    /// the rest of a weak computer needs Sigma's whole base, only parts of it are there: compute it quietly (background,
    /// stopped by the next input; the crops shown stay, they are equal to the same parts of the whole base)
    RestBase,
    /// nothing yet, look again after this many seconds (the settings have not rested long enough)
    Later(f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decision {
    /// the visible part is not sharp yet for the current settings (loading spinner, log "sharp after")
    pub stale: bool,
    pub request: Request,
}

fn covers(have: Option<Have>, settings: &Settings, region: [usize; 4]) -> bool {
    have.is_some_and(|h| h.settings == settings && (h.region == region || contains(h.region, region)))
}

/// `a` without `b`: up to four rectangles (empty ones left out).
fn subtract(a: [usize; 4], b: [usize; 4]) -> Vec<[usize; 4]> {
    let (ax1, ay1, bx1, by1) = (a[0] + a[2], a[1] + a[3], b[0] + b[2], b[1] + b[3]);
    let (ix0, iy0, ix1, iy1) = (a[0].max(b[0]), a[1].max(b[1]), ax1.min(bx1), ay1.min(by1));
    if ix0 >= ix1 || iy0 >= iy1 {
        return vec![a];
    }
    let mut out = Vec::with_capacity(4);
    // above and below the overlap (full width), left and right of it (its height)
    if a[1] < iy0 {
        out.push([a[0], a[1], a[2], iy0 - a[1]]);
    }
    if iy1 < ay1 {
        out.push([a[0], iy1, a[2], ay1 - iy1]);
    }
    if a[0] < ix0 {
        out.push([a[0], iy0, ix0 - a[0], iy1 - iy0]);
    }
    if ix1 < ax1 {
        out.push([ix1, iy0, ax1 - ix1, iy1 - iy0]);
    }
    out
}

/// The parts of `region` none of `haves` covers.
pub fn uncovered(region: [usize; 4], haves: &[[usize; 4]]) -> Vec<[usize; 4]> {
    let mut parts = vec![region];
    for &h in haves {
        parts = parts.into_iter().flat_map(|p| subtract(p, h)).collect();
        if parts.is_empty() {
            break;
        }
    }
    parts
}

fn bounding(parts: &[[usize; 4]]) -> Option<[usize; 4]> {
    let x0 = parts.iter().map(|p| p[0]).min()?;
    let y0 = parts.iter().map(|p| p[1]).min()?;
    let x1 = parts.iter().map(|p| p[0] + p[2]).max()?;
    let y1 = parts.iter().map(|p| p[1] + p[3]).max()?;
    Some([x0, y0, x1 - x0, y1 - y0])
}

/// The crop for the part of the visible `region` that `haves` lack (weak computers after a pan): the bounding
/// rectangle of what is missing (`tight`: without margin, while the settings move), else grown by the margin of a first
/// crop ([`MARGIN`] of the visible size) and trimmed again where a held crop already covers a whole side (keeping
/// [`OVERLAP`] pixels). `None`: nothing is missing.
pub fn missing_crop(region: [usize; 4], haves: &[[usize; 4]], full: [usize; 2], tight: bool) -> Option<[usize; 4]> {
    let need = bounding(&uncovered(region, haves))?;
    if tight {
        return Some(need);
    }
    let (mx, my) = ((region[2] as f32 * MARGIN) as usize, (region[3] as f32 * MARGIN) as usize);
    let (mut x0, mut y0) = (need[0].saturating_sub(mx), need[1].saturating_sub(my));
    let (mut x1, mut y1) = ((need[0] + need[2] + mx).min(full[0]), (need[1] + need[3] + my).min(full[1]));
    loop {
        let before = (x0, y0, x1, y1);
        for h in haves {
            let (hx0, hy0, hx1, hy1) = (h[0], h[1], h[0] + h[2], h[1] + h[3]);
            let spans_rows = hy0 <= y0 && hy1 >= y1;
            let spans_cols = hx0 <= x0 && hx1 >= x1;
            // a held crop covering the whole height from the left (right) edge: start (end) where it ends
            if spans_rows && hx0 <= x0 && hx1 > x0 {
                x0 = x0.max(hx1.saturating_sub(OVERLAP)).min(need[0]);
            }
            if spans_rows && hx1 >= x1 && hx0 < x1 {
                x1 = x1.min(hx0 + OVERLAP).max(need[0] + need[2]);
            }
            if spans_cols && hy0 <= y0 && hy1 > y0 {
                y0 = y0.max(hy1.saturating_sub(OVERLAP)).min(need[1]);
            }
            if spans_cols && hy1 >= y1 && hy0 < y1 {
                y1 = y1.min(hy0 + OVERLAP).max(need[1] + need[3]);
            }
        }
        if (x0, y0, x1, y1) == before {
            break;
        }
    }
    Some([x0, y0, x1 - x0, y1 - y0])
}

/// The half-resolution stage fills a view of this many screen pixels per image pixel without enlarging.
pub const HALF_FILLS: f32 = 0.5;

/// Does the view show the half-resolution stage instead of crops at full resolution? Weak computers and the browser
/// (strong ones keep their crops and the whole image of the zoom guard), a photo that has the stage, the plain view
/// (no grain loupe, no sensor view, no gain-map HDR, whose EDR layer works on crops), at most [`HALF_FILLS`] – the
/// smallest stage that fills the view without enlarging; from there on the full resolution.
pub fn half_fills(f: &Facts) -> bool {
    f.class != Class::Strong && f.half_possible && f.factor == 1 && f.allow_full && !f.has_gain_map && f.view_scale <= HALF_FILLS
}

/// What the zoomed view asks for in this frame.
pub fn decide(f: &Facts) -> Decision {
    let settled = f.since_view_change > SETTLED;
    // hovered preset: its own crop (never the whole image)
    if let Some(hs) = f.hover {
        let hover_stale = !covers(f.detail_hover, hs, f.region);
        let request = if hover_stale && f.hover_is_preset && !f.detail_pending && !f.blocked && f.since_view_change > HOVER_SETTLED && (f.ready)(hs, Some(f.region)) {
            Request::Region { hover: true, region: f.region, stage: stage_extent(f.class, f.region, f.full, f.stage) }
        } else {
            Request::Nothing
        };
        return Decision { stale: false, request };
    }
    let s = f.settings;
    if half_fills(f) {
        // the whole image at full resolution (the rest of a weak computer) serves as well
        let [fw, fh] = f.full;
        let have = f.half == Some(s) || f.whole.is_some_and(|h| h.settings == s && contains(h.region, [0, 0, fw, fh]));
        let request = if !have && settled && !f.detail_pending && !f.blocked { Request::Half } else { Request::Nothing };
        return Decision { stale: !have, request };
    }
    // weak computers, and two windows zoomed to different places: the crops held for these settings together (factor 1;
    // the grain loupe has its own slot)
    let held: Vec<[usize; 4]> = if (f.class != Class::Strong || !f.kept.is_empty()) && f.factor == 1 {
        f.detail.iter().chain(f.kept).filter(|h| h.settings == s).map(|h| h.region).collect()
    } else {
        Vec::new()
    };
    let stale = !covers(f.detail, s, f.region) && (held.is_empty() || !uncovered(f.region, &held).is_empty());
    let [fw, fh] = f.full;
    let full_have = f.whole.is_some_and(|h| h.settings == s && contains(h.region, [0, 0, fw, fh]));
    let full_running = f.full_job == Some(s);
    let within_budget = fw * fh * 5 <= BUDGET_BYTES;
    let full_free = f.allow_full && f.factor == 1 && !f.has_gain_map && within_budget && !full_have && f.full_job.is_none() && !f.full_waiting && f.full_failed != Some(s) && !f.blocked;
    // first a crop around the visible part (fast) with a generous margin, so that small pans stay sharp; if that would
    // be nearly the whole image anyway, the whole image right away
    let request = with_margin(f.region, MARGIN, f.full);
    let nearly_all = f.factor == 1 && (request[2] * request[3]) as f64 >= NEARLY_ALL * (fw * fh) as f64;
    let resting = f.settings_rest >= SETTINGS_REST;
    let tight = f.tight_while_editing && !resting;
    let crop = match missing_crop(f.region, &held, f.full, tight) {
        // weak computers after a pan: only the part the held crops lack
        Some(c) if !held.is_empty() => c,
        _ => engine::sharp_hold::crop_region(f.tight_while_editing, !resting, f.region, request),
    };
    let crop = f.max_part.map_or(crop, |max| part_of(crop, max));
    let stage = stage_extent(f.class, crop, f.full, f.stage);
    // the whole image needs the whole base; a crop the part that serves it
    let ready = || (f.ready)(s, None);
    let crop_ready = || ready() || (f.ready)(s, Some(crop));
    let weak = f.class != Class::Strong;
    let request = if stale && full_free && nearly_all && settled && !ready() && !f.detail_pending && !f.blocked {
        Request::WaitForSpp { stage: Extent::Whole }
    } else if stale && !f.detail_pending && !f.blocked && settled && !crop_ready() {
        Request::WaitForSpp { stage }
    } else if stale && full_free && nearly_all && settled && ready() {
        Request::Full { nearly_all: true, quiet: false }
    } else if stale && !(full_running && (nearly_all || f.class == Class::Strong)) && !f.detail_pending && !f.blocked && settled {
        Request::Region { hover: false, region: crop, stage }
    } else if !stale && full_free && f.whole_after_crop && resting && !f.detail_pending && ready() {
        Request::Full { nearly_all: false, quiet: weak }
    } else if weak && !stale && full_free && f.whole_after_crop && resting && !f.detail_pending {
        Request::RestBase
    } else if !stale && full_free && f.whole_after_crop && !resting {
        Request::Later(0.15)
    } else {
        Request::Nothing
    };
    Decision { stale, request }
}

/// What the zoomed second window asks for, with the facts of its own view (`f`): the same rules, slots and jobs as the
/// main window, so a picture either of them has serves both. Nothing in the saving state and while the main window has
/// something to wait for (`main_waits`: its visible part is not sharp, a photo is being opened, …). Only for settings at
/// rest: a slider moves the enlarged preview. A strong computer goes straight to the whole image – a crop first would
/// be computed twice –, where it is allowed and has room (`room`, asked last); a weak one gets the visible part.
pub fn second_view(p: &Plan, f: &Facts, main_waits: bool, room: &dyn Fn() -> bool) -> Request {
    if !p.second_view || main_waits || f.hover.is_some() || f.detail_pending || f.blocked {
        return Request::Nothing;
    }
    let d = decide(&Facts { whole_after_crop: false, ..*f });
    if !d.stale {
        return Request::Nothing;
    }
    if f.settings_rest < SETTINGS_REST {
        return Request::Later(SETTINGS_REST - f.settings_rest);
    }
    let whole_possible = f.class == Class::Strong && f.allow_full && f.factor == 1 && !f.has_gain_map && f.full[0] * f.full[1] * 5 <= BUDGET_BYTES && f.full_failed != Some(f.settings);
    if !whole_possible || f.since_view_change <= SETTLED {
        return d.request;
    }
    if f.full_job.is_some() || f.full_waiting {
        return Request::Nothing;
    }
    if !(f.ready)(f.settings, None) {
        return Request::WaitForSpp { stage: Extent::Whole };
    }
    if room() { Request::Full { nearly_all: false, quiet: false } } else { d.request }
}

#[cfg(test)]
mod second_view_tests {
    //! The rows "second window" of the module head, class by class.
    use super::tests::facts_for;
    use super::*;

    fn plan(class: Class, saving: bool) -> Plan {
        plan_for(class, false, false, saving, &Tuning::default())
    }

    const WHOLE: Request = Request::Full { nearly_all: false, quiet: false };

    fn ask(class: Class, change: impl Fn(&mut Facts)) -> Request {
        let s = Settings::default();
        let mut f = Facts { class, ..facts_for(&s) };
        change(&mut f);
        second_view(&plan(class, false), &f, false, &|| true)
    }

    #[test]
    fn each_class() {
        assert_eq!(ask(Class::Strong, |_| ()), WHOLE);
        assert!(matches!(ask(Class::Weak, |_| ()), Request::Region { hover: false, .. }));
        assert_eq!(ask(Class::Browser, |_| ()), Request::Nothing);
    }

    #[test]
    fn nothing_in_the_saving_state_and_while_the_main_window_waits() {
        let s = Settings::default();
        for class in [Class::Strong, Class::Weak, Class::Browser] {
            let f = Facts { class, ..facts_for(&s) };
            assert_eq!(second_view(&plan(class, true), &f, false, &|| true), Request::Nothing, "{class:?} saving");
            assert_eq!(second_view(&plan(class, false), &f, true, &|| true), Request::Nothing, "{class:?} main window first");
        }
    }

    #[test]
    fn no_job_twice() {
        let s = Settings::default();
        for class in [Class::Strong, Class::Weak] {
            assert_eq!(ask(class, |f| f.detail_pending = true), Request::Nothing, "a crop is on its way");
            assert_eq!(ask(class, |f| f.blocked = true), Request::Nothing);
            // the whole image is there, from either window
            let whole = Have { region: [0, 0, 4704, 3136], settings: &s };
            let f = Facts { class, detail: Some(whole), whole: Some(whole), ..facts_for(&s) };
            assert_eq!(second_view(&plan(class, false), &f, false, &|| true), Request::Nothing);
        }
        let f = Facts { full_job: Some(&s), ..facts_for(&s) };
        assert_eq!(second_view(&plan(Class::Strong, false), &f, false, &|| true), Request::Nothing);
        assert_eq!(ask(Class::Strong, |f| f.full_waiting = true), Request::Nothing);
    }

    #[test]
    fn a_slider_is_waited_for() {
        for class in [Class::Strong, Class::Weak] {
            assert_eq!(ask(class, |f| f.settings_rest = 0.2), Request::Later(SETTINGS_REST - 0.2));
        }
    }

    #[test]
    fn the_base_first() {
        assert_eq!(ask(Class::Strong, |f| f.ready = &|_, _| false), Request::WaitForSpp { stage: Extent::Whole });
        let part = |f: &mut Facts| {
            f.ready = &|_, _| false;
            f.stage = StageFacts { margin: 32, part_possible: true, on_card: false };
        };
        assert!(matches!(ask(Class::Weak, part), Request::WaitForSpp { stage: Extent::Rect(_) }));
    }

    #[test]
    fn a_crop_where_the_whole_image_cannot_be() {
        let s = Settings::default();
        assert!(matches!(ask(Class::Strong, |f| f.has_gain_map = true), Request::Region { .. }));
        assert!(matches!(ask(Class::Strong, |f| f.full = [9000, 6000]), Request::Region { .. }));
        let f = Facts { full_failed: Some(&s), ..facts_for(&s) };
        assert!(matches!(second_view(&plan(Class::Strong, false), &f, false, &|| true), Request::Region { .. }));
        assert!(matches!(second_view(&plan(Class::Strong, false), &facts_for(&s), false, &|| false), Request::Region { .. }), "no room");
    }

    /// Both windows zoomed to different places of a photo too large for a whole image: the crops stay side by side.
    #[test]
    fn two_places_do_not_take_turns() {
        let s = Settings::default();
        let (a, b) = ([0, 0, 1500, 1000], [6000, 4000, 1500, 1000]);
        let kept = [Have { region: a, settings: &s }];
        for region in [a, b] {
            let f = Facts { full: [9000, 6000], region, detail: Some(Have { region: b, settings: &s }), kept: &kept, ..facts_for(&s) };
            assert!(!decide(&f).stale);
            assert_eq!(second_view(&plan(Class::Strong, false), &f, false, &|| true), Request::Nothing);
        }
    }
}

#[cfg(test)]
mod plan_tests {
    //! The decision table of the module head, row by row and class by class.
    use super::*;

    const CLASSES: [Class; 3] = [Class::Strong, Class::Weak, Class::Browser];

    fn plan(c: Class) -> Plan {
        plan_for(c, false, false, false, &Tuning::default())
    }

    /// The browser's computing core runs without the planner's rules (`engine::plan_rules` keeps its defaults: no base
    /// with the opening, nothing kept decoded); that is right only as long as the class "Browser" answers the same.
    #[test]
    fn browser_answers_like_the_cores_defaults() {
        let p = plan(Class::Browser);
        assert!(!keep_decoded_full(&p));
        for bits in 0..64u8 {
            let b = |i: u8| bits & (1 << i) != 0;
            let f = SigmaFacts { uses_base: b(0), preview_withheld: b(1), asked: b(2), paging_fast: b(3), quattro: b(4), zoomed_parts: b(5) };
            assert!(!base_follows(&p, &f), "{bits:06b}");
        }
    }

    #[test]
    fn plans_of_the_classes() {
        let t = Tuning::default();
        let s = plan(Class::Strong);
        assert!(s.base_ahead && s.neighbours_behind && s.cache_limit == t.exact_cache);
        assert_eq!((s.base_dwell, s.full_dwell, s.idle_whole_rest), (t.exact_base_dwell, Some(t.exact_full_dwell), Some(t.idle_whole_rest)));
        for c in [Class::Weak, Class::Browser] {
            let w = plan(c);
            assert!(!w.base_ahead && !w.neighbours_behind && w.cache_limit == t.saving_cache, "{c:?}");
            assert_eq!((w.base_dwell, w.full_dwell, w.idle_whole_rest), (t.saving_base_dwell, None, None), "{c:?}");
            assert_eq!(w.fitted_from_preview, [t.weak_preview_merrill, t.weak_preview_quattro]);
        }
        assert_eq!(s.fitted_from_preview, [false, false]);
        assert_eq!((s.mains_rest, plan(Class::Weak).mains_rest, plan(Class::Browser).mains_rest), (None, Some(t.weak_mains_rest), None));
        // small memory: fewer photos kept, also on a strong computer
        assert_eq!(plan_for(Class::Strong, true, false, false, &t).cache_limit, t.saving_cache);
    }

    /// Memory pressure "Warn" saves memory only: nothing ahead, fewer photos kept – the photo on screen gets its base
    /// without a dwell, as without pressure.
    #[test]
    fn short_memory_keeps_the_dwell_of_the_photo_on_screen() {
        let t = Tuning::default();
        let p = plan_for(Class::Strong, false, true, false, &t);
        assert_eq!(p.base_dwell, t.exact_base_dwell);
        assert_eq!(sigma_base(&p, &SigmaFacts { uses_base: true, ..Default::default() }), BaseStart::WithOpening);
        assert!(!p.base_ahead && !p.neighbours_behind && p.full_dwell.is_none());
        // the whole image of the photo on screen stays (no work ahead; its own room check decides)
        assert_eq!(p.idle_whole_rest, Some(t.idle_whole_rest));
        assert_eq!(p.cache_limit, t.saving_cache);
    }

    /// The saving state (battery, Low Power Mode, heat, memory critical) on a strong computer: the view stays exact –
    /// the base with the opening, the whole image after the crop when zoomed, the base whole (no parts) –; only the
    /// background saves: nothing ahead, no whole image while resting, fewer photos kept. A weak computer stays weak.
    #[test]
    fn saving_state_saves_in_the_background_only() {
        let t = Tuning::default();
        let s = plan_for(Class::Strong, false, false, true, &t);
        assert_eq!(s.class, Class::Strong);
        assert_eq!(sigma_base(&s, &SigmaFacts { uses_base: true, ..Default::default() }), BaseStart::WithOpening);
        assert_eq!(s.fitted_from_preview, [false, false]);
        assert!(whole_after_crop(&s, &RestFacts { idle: 0.0, room: &|| false }));
        assert!(keep_decoded_full(&s));
        assert_eq!(stage_extent(s.class, [1000, 800, 1500, 1000], [4704, 3136], StageFacts { margin: 300, part_possible: true, on_card: false }), Extent::Whole);
        assert!(!s.base_ahead && !s.neighbours_behind && s.full_dwell.is_none() && s.idle_whole_rest.is_none());
        assert_eq!(s.cache_limit, t.saving_cache);
        let w = plan_for(Class::Weak, false, false, true, &t);
        // a weak computer plans the same, only the rest on mains power and the second window's own resolution are off
        assert_eq!(w.mains_rest, None);
        assert_eq!(Plan { mains_rest: Some(t.weak_mains_rest), second_view: true, ..w }, plan_for(Class::Weak, false, false, false, &t));
    }

    /// Row "fitted, Sigma".
    #[test]
    fn sigma_base_by_class() {
        let base = SigmaFacts { uses_base: true, ..Default::default() };
        let dwell = Tuning::default().saving_base_dwell;
        // strong: with the opening; paging fast: after the (zero) dwell, once the user stays
        assert_eq!(sigma_base(&plan(Class::Strong), &base), BaseStart::WithOpening);
        assert_eq!(sigma_base(&plan(Class::Strong), &SigmaFacts { paging_fast: true, ..base }), BaseStart::After(Tuning::default().exact_base_dwell));
        for c in [Class::Weak, Class::Browser] {
            let mut p = plan(c);
            // as measured: the base follows after the dwell
            p.fitted_from_preview = [false; 2];
            assert_eq!(sigma_base(&p, &base), BaseStart::After(dwell), "{c:?}");
            // once the preview is close enough: only when asked
            p.fitted_from_preview = [true; 2];
            assert_eq!(sigma_base(&p, &base), BaseStart::WhenAsked, "{c:?}");
            // asked (zoom, base sliders, settings the preview cannot show): at once
            assert_eq!(sigma_base(&p, &SigmaFacts { asked: true, ..base }), BaseStart::After(0.0), "{c:?}");
            // a preview too rough to be shown: the base is the only picture
            assert_eq!(sigma_base(&p, &SigmaFacts { preview_withheld: true, ..base }), BaseStart::After(dwell), "{c:?}");
            // zoomed in with parts possible: the view asks for its parts, a moved base slider starts no whole base
            assert_eq!(sigma_base(&p, &SigmaFacts { asked: true, zoomed_parts: true, ..base }), BaseStart::WhenAsked, "{c:?}");
            assert!(!base_follows(&p, &base));
        }
        assert!(base_follows(&plan(Class::Strong), &base));
        // strong computers keep the whole base when zoomed (the zoom guard)
        assert_eq!(sigma_base(&plan(Class::Strong), &SigmaFacts { zoomed_parts: true, ..base }), BaseStart::WithOpening);
        // the base not used (sensor view, noise reduction off): never
        for c in CLASSES {
            assert_eq!(sigma_base(&plan(c), &SigmaFacts::default()), BaseStart::WhenAsked, "{c:?}");
        }
    }

    #[test]
    fn what_the_preview_cannot_show() {
        let k = develop::SppKey::default();
        assert!(!preview_cannot_show(&k));
        assert!(preview_cannot_show(&develop::SppKey { ai: 40, ..k.clone() }));
        assert!(preview_cannot_show(&develop::SppKey { texture: [130, 100], ..k.clone() }));
        // the highlight rebuild on by default (Merrill) with neutral sliders: the preview stands in
        assert!(!preview_cannot_show(&develop::SppKey { highlight: develop::HighlightSliders::new(0.5, 0.5), ..k.clone() }));
        assert!(preview_cannot_show(&develop::SppKey { highlight: develop::HighlightSliders::new(0.8, 0.5), ..k.clone() }));
        assert!(!base_sliders_changed(&k, &k));
        assert!(base_sliders_changed(&k, &develop::SppKey { nr: (2, 0), ..k.clone() }));
        // colour mode and black & white: the preview shows them
        assert!(!base_sliders_changed(&k, &develop::SppKey { mono: true, mode: Some("vivid".into()), ..k.clone() }));
    }

    /// Row "fitted, other formats".
    #[test]
    fn full_resolution_ahead_by_class() {
        let room_calls = std::cell::Cell::new(0);
        let room = || {
            room_calls.set(room_calls.get() + 1);
            true
        };
        let facts = |full_ready, merge_needed, switched_off, sensor_view| FullAheadFacts { full_ready, merge_needed, switched_off, sensor_view, room: &room };
        assert_eq!(full_ahead_dwell(&plan(Class::Strong)), Some(Tuning::default().exact_full_dwell));
        assert!(full_ahead_now(&plan(Class::Strong), &facts(false, false, false, false)));
        for blocked in [facts(true, false, false, false), facts(false, true, false, false), facts(false, false, true, false), facts(false, false, false, true)] {
            assert!(!full_ahead_now(&plan(Class::Strong), &blocked));
        }
        let before = room_calls.get();
        for c in [Class::Weak, Class::Browser] {
            assert_eq!(full_ahead_dwell(&plan(c)), None, "{c:?}");
            assert!(!full_ahead_now(&plan(c), &facts(false, false, false, false)), "{c:?}");
        }
        assert_eq!(room_calls.get(), before, "a weak computer does not even look for memory");
        assert!(keep_decoded_full(&plan(Class::Strong)));
        assert!(!keep_decoded_full(&plan(Class::Weak)) && !keep_decoded_full(&plan(Class::Browser)));
    }

    fn idle<'a>(s: &'a Settings, ready: &'a dyn Fn(&Settings) -> bool, room: &'a dyn Fn() -> bool) -> IdleFacts<'a> {
        IdleFacts {
            full: [4704, 3136],
            since_view_change: 5.0,
            settings_rest: 5.0,
            allow_full: true,
            has_gain_map: false,
            hovering: false,
            settings: s,
            whole: None,
            detail_pending: false,
            full_job: None,
            full_waiting: false,
            full_failed: None,
            blocked: false,
            ready,
            room,
        }
    }

    /// Row "fitted, resting": a strong computer prepares the whole image once per settings state; nothing elsewhere.
    /// The fitted photo is soft where it takes more pixels than its preview has: high density screens and any crop.
    #[test]
    fn fitted_photo_larger_than_its_preview() {
        let preview = 2000.0 / 6000.0;
        let f = |class, display| FittedFacts { class, display, preview, pixels: 24_000_000, base_ready: true, memory_critical: false };
        for c in CLASSES {
            assert!(!fitted_sharp(&f(c, 1122.0 / 6000.0)), "{c:?}: plain screen");
            assert!(!fitted_sharp(&f(c, preview)), "{c:?}: one to one");
            assert_eq!(fitted_sharp(&f(c, preview * 0.85)), c == Class::Strong, "{c:?}: reduced a little");
            assert!(!fitted_sharp(&f(c, 0.19)), "{c:?}: too small for the half level");
            assert!(fitted_sharp(&f(c, 2244.0 / 6000.0)), "{c:?}: high density");
            assert!(fitted_sharp(&FittedFacts { pixels: 2_800_000, ..f(c, 802.0 / 2040.0) }), "{c:?}: cropped, plain screen");
            assert!(!fitted_sharp(&FittedFacts { memory_critical: true, ..f(c, 1.0) }));
            assert!(!fitted_sharp(&f(c, f32::NAN)));
            assert_eq!(fitted_sharp(&FittedFacts { base_ready: false, ..f(c, 1.0) }), c == Class::Strong, "{c:?}: Sigma's base");
        }
        assert!(!fitted_sharp(&FittedFacts { pixels: 50_000_000, ..f(Class::Browser, 1.0) }), "more than the browser may hold");
    }

    /// The browser computes a fitted photo in parts that together cover it, each once.
    #[test]
    fn fitted_photo_in_parts() {
        let full = [6000, 4000];
        let mut held: Vec<[usize; 4]> = Vec::new();
        while let Some(crop) = missing_crop([0, 0, 6000, 4000], &held, full, false) {
            let part = part_of(crop, FITTED_PART);
            assert!(part[2] * part[3] <= FITTED_PART);
            held.push(part);
            assert!(held.len() <= 4, "{held:?}");
        }
        assert!(held.len() >= 2);
        assert_eq!(part_of([10, 20, 300, 200], FITTED_PART), [10, 20, 300, 200]);
    }

    #[test]
    fn idle_whole_image_by_class() {
        let s = Settings::default();
        let yes = |_: &Settings| true;
        let room = || true;
        assert!(idle_whole(&plan(Class::Strong), &idle(&s, &yes, &room)));
        assert!(!idle_whole(&plan(Class::Weak), &idle(&s, &yes, &room)));
        assert!(!idle_whole(&plan(Class::Browser), &idle(&s, &yes, &room)));
        let p = plan(Class::Strong);
        let rest = Tuning::default().idle_whole_rest;
        let no = |_: &Settings| false;
        let full = || false;
        let whole = Have { region: [0, 0, 4704, 3136], settings: &s };
        let other = Settings { exposure: 0.2, ..Settings::default() };
        let cases: Vec<(&str, IdleFacts)> = vec![
            ("view moved", IdleFacts { since_view_change: rest - 0.1, ..idle(&s, &yes, &room) }),
            ("settings moving", IdleFacts { settings_rest: rest - 0.1, ..idle(&s, &yes, &room) }),
            ("base / full resolution not there", idle(&s, &no, &room)),
            ("no memory", idle(&s, &yes, &full)),
            ("already there", IdleFacts { whole: Some(whole), ..idle(&s, &yes, &room) }),
            ("running", IdleFacts { full_job: Some(&s), ..idle(&s, &yes, &room) }),
            ("waiting for upload", IdleFacts { full_waiting: true, ..idle(&s, &yes, &room) }),
            ("failed for this state", IdleFacts { full_failed: Some(&s), ..idle(&s, &yes, &room) }),
            ("crop on its way", IdleFacts { detail_pending: true, ..idle(&s, &yes, &room) }),
            ("paused", IdleFacts { blocked: true, ..idle(&s, &yes, &room) }),
            ("sensor view", IdleFacts { allow_full: false, ..idle(&s, &yes, &room) }),
            ("gain map", IdleFacts { has_gain_map: true, ..idle(&s, &yes, &room) }),
            ("preset hovered", IdleFacts { hovering: true, ..idle(&s, &yes, &room) }),
            ("too large for the texture budget", IdleFacts { full: [12000, 8000], ..idle(&s, &yes, &room) }),
        ];
        for (why, f) in &cases {
            assert!(!idle_whole(&p, f), "{why}");
        }
        // the whole image of other settings does not count: the new state gets its own
        assert!(idle_whole(&p, &IdleFacts { whole: Some(Have { region: [0, 0, 4704, 3136], settings: &other }), ..idle(&s, &yes, &room) }));
    }

    fn rest(idle: f64, room: &dyn Fn() -> bool) -> RestFacts<'_> {
        RestFacts { idle, room }
    }

    /// Row "zoom, output stage": the whole image after the crop – strong always; weak only on mains power, cool, after
    /// the rest without input and with room; the browser never.
    #[test]
    fn whole_image_after_the_crop_by_class() {
        let yes = || true;
        let no = || false;
        let t = Tuning::default().weak_mains_rest;
        // strong: always, whatever the power, the input or the room (its own room check is the job's)
        for r in [rest(0.0, &no), rest(100.0, &yes)] {
            assert!(whole_after_crop(&plan(Class::Strong), &r));
            assert!(whole_after_crop(&plan_for(Class::Strong, false, false, true, &Tuning::default()), &r), "strong in the saving state");
        }
        // weak: as in the decision table above
        let w = plan(Class::Weak);
        let saving = plan_for(Class::Weak, false, false, true, &Tuning::default());
        let cases: [(&str, &Plan, RestFacts, bool); 6] = [
            ("mains, rested, room", &w, rest(t, &yes), true),
            ("mains, rested long", &w, rest(60.0, &yes), true),
            ("battery / Low Power Mode / hot / memory critical", &saving, rest(60.0, &yes), false),
            ("input just now", &w, rest(0.0, &yes), false),
            ("not rested long enough", &w, rest(t - 0.1, &yes), false),
            ("no room in memory or on the card", &w, rest(60.0, &no), false),
        ];
        for (why, p, r, want) in &cases {
            assert_eq!(whole_after_crop(p, r), *want, "{why}");
        }
        // the browser never
        assert!(!whole_after_crop(&plan(Class::Browser), &rest(60.0, &yes)));
        // room is asked only once everything else allows it (it reads the system's memory)
        let asked = std::cell::Cell::new(0);
        let count = || {
            asked.set(asked.get() + 1);
            true
        };
        whole_after_crop(&saving, &rest(60.0, &count));
        whole_after_crop(&w, &rest(0.0, &count));
        assert_eq!(asked.get(), 0);
        // repaint for the rest: only weak on mains, until the rest is over
        assert_eq!(rest_due_in(&w, 1.0), Some(t - 1.0));
        assert_eq!(rest_due_in(&w, t + 1.0), None);
        assert_eq!(rest_due_in(&saving, 1.0), None);
        assert_eq!(rest_due_in(&plan(Class::Strong), 1.0), None);
        assert_eq!(rest_due_in(&plan(Class::Browser), 1.0), None);
        // in the zoomed view: the crop is there, the settings rest – no whole image without it, but the visible part
        // that is nearly all of the image is computed whole in every class
        let s = Settings::default();
        let mut f = super::tests::facts_for(&s);
        let crop = Have { region: with_margin(f.region, MARGIN, f.full), settings: &s };
        f.detail = Some(crop);
        f.whole = Some(crop);
        // weak with the rest allowed: the whole image quietly; with only parts of Sigma's base: that base first
        f.class = Class::Weak;
        assert_eq!(decide(&f).request, Request::Full { nearly_all: false, quiet: true });
        f.ready = &|_, r| r.is_some();
        assert_eq!(decide(&f).request, Request::RestBase);
        // … but not while a crop is on its way, the settings move or a whole image runs
        f.detail_pending = true;
        assert_eq!(decide(&f).request, Request::Nothing);
        f.detail_pending = false;
        f.settings_rest = 0.1;
        assert_ne!(decide(&f).request, Request::RestBase);
        f.settings_rest = 1.0;
        f.full_job = Some(&s);
        assert_eq!(decide(&f).request, Request::Nothing);
        // strong never asks for a quiet base (its base comes with the opening)
        f.full_job = None;
        f.class = Class::Strong;
        assert_eq!(decide(&f).request, Request::Nothing);
        let mut f = super::tests::facts_for(&s);
        let crop = Have { region: with_margin(f.region, MARGIN, f.full), settings: &s };
        f.detail = Some(crop);
        f.whole = Some(crop);
        f.whole_after_crop = false;
        assert_eq!(decide(&f).request, Request::Nothing);
        let mut f = super::tests::facts_for(&s);
        f.whole_after_crop = false;
        f.region = [200, 200, 4000, 2600];
        assert_eq!(decide(&f).request, Request::Full { nearly_all: true, quiet: false });
    }

    /// Row "zoom below 50 %, large JPEG": weak and browser show the half-resolution stage up to 50 %, the full
    /// resolution above; strong computers and photos without the stage keep their crops.
    #[test]
    fn half_stage_below_half_zoom() {
        let s = Settings::default();
        for c in CLASSES {
            for (scale, possible) in [(0.25, true), (0.5, true), (0.51, true), (1.0, true), (0.3, false)] {
                let mut f = super::tests::facts_for(&s);
                f.class = c;
                f.half_possible = possible;
                f.view_scale = scale;
                let half = c != Class::Strong && possible && scale <= HALF_FILLS;
                let r = decide(&f).request;
                assert_eq!(r == Request::Half, half, "{c:?} {scale} {possible}: {r:?}");
                if !half {
                    assert!(matches!(r, Request::Region { .. }), "{c:?} {scale} {possible}: {r:?}");
                }
            }
        }
        let mut f = super::tests::facts_for(&s);
        f.class = Class::Weak;
        f.half_possible = true;
        f.view_scale = 0.3;
        // during a gesture: nothing yet; a crop on its way or paused: nothing
        f.since_view_change = 0.05;
        assert_eq!(decide(&f), Decision { stale: true, request: Request::Nothing });
        f.since_view_change = 1.0;
        f.detail_pending = true;
        assert_eq!(decide(&f).request, Request::Nothing);
        f.detail_pending = false;
        // the half image of these settings is there: nothing, not stale; of old settings: asked again
        f.half = Some(&s);
        assert_eq!(decide(&f), Decision { stale: false, request: Request::Nothing });
        let old = Settings { exposure: 0.3, ..Settings::default() };
        f.half = Some(&old);
        assert_eq!(decide(&f), Decision { stale: true, request: Request::Half });
        // the whole image at full resolution (the rest on mains power) serves as well
        f.half = None;
        f.whole = Some(Have { region: [0, 0, f.full[0], f.full[1]], settings: &s });
        assert_eq!(decide(&f).request, Request::Nothing);
        // grain loupe, sensor view, gain-map HDR: crops as before
        for case in 0..3 {
            let mut f = super::tests::facts_for(&s);
            f.class = Class::Weak;
            f.half_possible = true;
            f.view_scale = 0.3;
            match case {
                0 => f.factor = 2,
                1 => f.allow_full = false,
                _ => f.has_gain_map = true,
            }
            assert_ne!(decide(&f).request, Request::Half, "case {case}");
        }
    }

    /// Row "zoom, base / detail stage": strong the whole stage; weak and browser the crop plus the declared margin,
    /// clamped to the image, whole when that is nearly all of it.
    #[test]
    fn stage_extent_by_class() {
        let full = [4704, 3136];
        let crop = [1000, 800, 1500, 1000];
        let part = StageFacts { margin: 300, part_possible: true, on_card: false };
        assert_eq!(stage_extent(Class::Strong, crop, full, part), Extent::Whole);
        for c in [Class::Weak, Class::Browser] {
            assert_eq!(stage_extent(c, crop, full, part), Extent::Rect([700, 500, 2100, 1600]), "{c:?}");
            // at the image edge: clamped
            assert_eq!(stage_extent(c, [0, 0, 800, 600], full, part), Extent::Rect([0, 0, 1100, 900]), "{c:?}");
            assert_eq!(stage_extent(c, [4000, 2800, 704, 336], full, part), Extent::Rect([3700, 2500, 1004, 636]), "{c:?}");
            // nearly the whole image: whole
            assert_eq!(stage_extent(c, [200, 200, 4000, 2600], full, part), Extent::Whole, "{c:?}");
            // the stage cannot compute a part (Quattro, Classic, whole-image companions …), or it computes on the
            // card (the whole base there takes about as long as a part on the processor): whole
            assert_eq!(stage_extent(c, crop, full, StageFacts { part_possible: false, ..part }), Extent::Whole, "{c:?}");
            assert_eq!(stage_extent(c, crop, full, StageFacts { on_card: true, ..part }), Extent::Whole, "{c:?}");
        }
        // the zoomed view asks with the extent of its class
        let s = Settings::default();
        let mut f = super::tests::facts_for(&s);
        f.class = Class::Weak;
        f.stage = part;
        let want = with_margin(f.region, MARGIN, f.full);
        assert_eq!(decide(&f).request, Request::Region { hover: false, region: want, stage: stage_extent(Class::Weak, want, f.full, part) });
        // no base: wait for the part of the base the crop needs
        f.ready = &|_, _| false;
        assert_eq!(decide(&f).request, Request::WaitForSpp { stage: stage_extent(Class::Weak, want, f.full, part) });
        // a part of the base serves the crop (not the whole image): the crop is computed from it
        f.ready = &|_, r| r.is_some();
        assert!(matches!(decide(&f).request, Request::Region { hover: false, .. }));
        // the visible part is nearly all of the image: the whole base
        f.region = [200, 200, 4000, 2600];
        assert_eq!(decide(&f).request, Request::WaitForSpp { stage: Extent::Whole });
    }

    /// Row "pan (zoomed)", weak: after a pan only the part the held crops lack is asked for; the crops held together
    /// cover a pan back (nothing asked); a settings change makes them count for nothing.
    #[test]
    fn weak_pan_asks_for_the_missing_part_only() {
        let s = Settings::default();
        let full = [4704, 3136];
        let first = [1000, 800, 1500, 1000];
        let first_crop = with_margin(first, MARGIN, full);
        let mut f = super::tests::facts_for(&s);
        f.class = Class::Weak;
        f.whole_after_crop = false;
        f.region = first;
        f.detail = Some(Have { region: first_crop, settings: &s });
        f.whole = f.detail;
        assert_eq!(decide(&f), Decision { stale: false, request: Request::Nothing });
        // pan right by half a window (750 px): the margin (375 px) holds part of it, 375 px are missing
        let panned = [1750, 800, 1500, 1000];
        f.region = panned;
        let d = decide(&f);
        assert!(d.stale);
        let Request::Region { hover: false, region: got, stage } = d.request else { panic!("{:?}", d.request) };
        let have_x1 = first_crop[0] + first_crop[2];
        assert_eq!(got[0], have_x1 - OVERLAP, "starts where the held crop ends: {got:?}");
        assert!(contains(got, [have_x1, 800, panned[0] + panned[2] - have_x1, 1000]), "covers the missing part: {got:?}");
        assert!(got[2] < first_crop[2], "smaller than a new crop with margin: {got:?}");
        assert_eq!(stage, stage_extent(Class::Weak, got, full, StageFacts { margin: 0, part_possible: false, on_card: false }));
        // the new crop arrives: the first one is kept; the view and a pan back are covered, nothing asked
        let kept = [Have { region: first_crop, settings: &s }];
        f.kept = &kept;
        f.detail = Some(Have { region: got, settings: &s });
        f.whole = f.detail;
        assert_eq!(decide(&f), Decision { stale: false, request: Request::Nothing });
        f.region = first;
        assert_eq!(decide(&f), Decision { stale: false, request: Request::Nothing }, "panning back computes nothing");
        // a view across both crops is covered as well
        f.region = [1400, 900, 1500, 1000];
        assert_eq!(decide(&f).request, Request::Nothing);
        // the settings moved: the held crops count for nothing, a whole new crop
        let other = Settings { exposure: 0.4, ..Settings::default() };
        f.settings = &other;
        f.region = first;
        let d = decide(&f);
        assert!(d.stale);
        assert!(matches!(d.request, Request::Region { hover: false, .. }));
        // strong computers hold none, but beside the zoomed second window: what is held counts there as well
        let mut f = super::tests::facts_for(&s);
        f.detail = Some(Have { region: [3000, 800, 1000, 1000], settings: &s });
        f.region = first;
        assert!(decide(&f).stale);
        f.kept = &kept;
        assert!(!decide(&f).stale);
    }

    /// Every zoom way, frame by frame (16 ms): a way with a known end asks for the crop of its end in its first frame;
    /// a continuous gesture asks for nothing while it goes on (no computing per intermediate step) and for one crop
    /// once it rested.
    #[test]
    fn zoom_ways_ask_at_once_or_after_the_gesture() {
        let s = Settings::default();
        let ways = [ZoomWay::Click, ZoomWay::Key, ZoomWay::Menu, ZoomWay::Wheel, ZoomWay::Pinch, ZoomWay::Drag];
        for class in CLASSES {
            for way in ways {
                // the gesture goes on for 0.5 s (events every frame), then the view rests
                let gesture = if known_end(way) { 0.0 } else { 0.5 };
                let mut asked = Vec::new();
                for frame in 0..60 {
                    let t = frame as f64 * 0.016;
                    let since = if t <= gesture { 0.0 } else { t - gesture };
                    let mut f = super::tests::facts_for(&s);
                    f.class = class;
                    f.since_view_change = view_rest(Some(way), since);
                    if let Request::Region { .. } = decide(&f).request {
                        asked.push(t);
                    }
                }
                if known_end(way) {
                    assert_eq!(asked.first().copied(), Some(0.0), "{class:?} {way:?}: asked in the first frame");
                } else {
                    assert!(asked.iter().all(|&t| t > gesture + SETTLED), "{class:?} {way:?}: nothing during the gesture: {asked:?}");
                    assert!(!asked.is_empty(), "{class:?} {way:?}: asked once it rested");
                }
            }
            // an unknown way counts as a gesture
            assert_eq!(view_rest(None, 0.0), 0.0);
        }
    }

    #[test]
    fn rectangle_arithmetic() {
        assert_eq!(uncovered([0, 0, 10, 10], &[[0, 0, 10, 10]]), Vec::<[usize; 4]>::new());
        assert_eq!(uncovered([0, 0, 10, 10], &[[20, 20, 5, 5]]), vec![[0, 0, 10, 10]]);
        let parts = uncovered([0, 0, 10, 10], &[[2, 2, 4, 4]]);
        assert_eq!(parts.iter().map(|p| p[2] * p[3]).sum::<usize>(), 100 - 16);
        assert_eq!(uncovered([0, 0, 10, 10], &[[0, 0, 6, 10], [5, 0, 5, 10]]), Vec::<[usize; 4]>::new());
        // missing crop: tight is the bounding box of what is missing
        assert_eq!(missing_crop([0, 0, 10, 10], &[[0, 0, 6, 10]], [100, 100], true), Some([6, 0, 4, 10]));
        assert_eq!(missing_crop([0, 0, 10, 10], &[[0, 0, 10, 10]], [100, 100], false), None);
        // random views and held crops: the missing crop always covers what is missing and stays in the image
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as usize % n.max(1)
        };
        for _ in 0..500 {
            let full = [2000 + rnd(4000), 1500 + rnd(3000)];
            let r = |rnd: &mut dyn FnMut(usize) -> usize| {
                let w = 50 + rnd(full[0] / 2);
                let h = 50 + rnd(full[1] / 2);
                [rnd(full[0] - w), rnd(full[1] - h), w, h]
            };
            let region = r(&mut rnd);
            let haves: Vec<[usize; 4]> = (0..rnd(4)).map(|_| r(&mut rnd)).collect();
            for tight in [false, true] {
                match missing_crop(region, &haves, full, tight) {
                    None => assert!(uncovered(region, &haves).is_empty()),
                    Some(c) => {
                        assert!(c[0] + c[2] <= full[0] && c[1] + c[3] <= full[1], "{c:?} in {full:?}");
                        let mut with = haves.clone();
                        with.push(c);
                        assert!(uncovered(region, &with).is_empty(), "region {region:?} haves {haves:?} crop {c:?}");
                    }
                }
            }
        }
    }

    /// Class W without zoom: nothing at full resolution starts – a simulated fitted view, 30 s in steps of 0.1 s, counts
    /// every request at full resolution the planner gives (other formats: none at all; Sigma: none, unless the format is
    /// switched off in `Tuning` (then the one base after the dwell)). Class S for comparison.
    #[test]
    fn weak_fitted_view_starts_nothing_at_full_resolution() {
        let s = Settings::default();
        let yes = |_: &Settings| true;
        let room = || true;
        let ok = || true;
        let count = |p: &Plan, sigma: bool| {
            let mut n = 0;
            let mut base_started = false;
            let mut full_started = false;
            let mut whole_started = false;
            for step in 0..300 {
                let t = step as f64 * 0.1;
                if sigma {
                    match sigma_base(p, &SigmaFacts { uses_base: true, ..Default::default() }) {
                        BaseStart::WithOpening if !base_started => {
                            base_started = true;
                            n += 1;
                        }
                        BaseStart::After(d) if t >= d && !base_started => {
                            base_started = true;
                            n += 1;
                        }
                        _ => {}
                    }
                } else if !full_started && full_ahead_dwell(p).is_some_and(|d| t >= d) && full_ahead_now(p, &FullAheadFacts { full_ready: false, merge_needed: false, switched_off: false, sensor_view: false, room: &ok }) {
                    full_started = true;
                    n += 1;
                }
                let f = IdleFacts { since_view_change: t, settings_rest: t, ..idle(&s, &yes, &room) };
                if !whole_started && idle_whole(p, &f) {
                    whole_started = true;
                    n += 1;
                }
            }
            n
        };
        for c in [Class::Weak, Class::Browser] {
            let mut p = plan(c);
            assert_eq!(count(&p, false), 0, "{c:?} other formats");
            p.fitted_from_preview = [true; 2];
            assert_eq!(count(&p, true), 0, "{c:?} Sigma, preview shown");
            p.fitted_from_preview = [false; 2];
            assert_eq!(count(&p, true), 1, "{c:?} Sigma, base after the dwell (format switched off)");
        }
        // strong: full resolution ahead plus the whole image once resting (other formats); base plus whole image (Sigma)
        assert_eq!(count(&plan(Class::Strong), false), 2);
        assert_eq!(count(&plan(Class::Strong), true), 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The facts of the zoomed view used by the tests (also of `plan_tests`).
    pub(super) fn facts_for(s: &Settings) -> Facts<'_> {
        facts(s)
    }

    const FULL: [usize; 2] = [4704, 3136];

    fn facts<'a>(s: &'a Settings) -> Facts<'a> {
        Facts {
            region: [1000, 800, 1200, 800],
            full: FULL,
            factor: 1,
            since_view_change: 1.0,
            settings_rest: 1.0,
            max_part: None,
            tight_while_editing: true,
            has_gain_map: false,
            allow_full: true,
            whole_after_crop: true,
            settings: s,
            hover: None,
            hover_is_preset: false,
            class: Class::Strong,
            stage: StageFacts { margin: 0, part_possible: false, on_card: false },
            kept: &[],
            half_possible: false,
            view_scale: 1.0,
            half: None,
            detail: None,
            whole: None,
            detail_hover: None,
            detail_pending: false,
            blocked: false,
            full_job: None,
            full_waiting: false,
            full_failed: None,
            ready: &|_, _| true,
        }
    }

    /// small pseudo-random numbers without a dependency
    fn rng(seed: &mut u64) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 11) as usize
    }

    /// The zoom guard as a unit test: the whole image of the current settings is there – 200 random zoom and pan
    /// positions (visible parts of every size, also during and right after a gesture) ask for nothing.
    #[test]
    fn zoom_pan_after_full_requests_nothing() {
        let s = Settings::default();
        let whole = Have { region: [0, 0, FULL[0], FULL[1]], settings: &s };
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..200 {
            let w = 50 + rng(&mut seed) % (FULL[0] - 50);
            let h = 50 + rng(&mut seed) % (FULL[1] - 50);
            let x = rng(&mut seed) % (FULL[0] - w + 1);
            let y = rng(&mut seed) % (FULL[1] - h + 1);
            // strong, and weak once its rest is there (mains power): panning computes nothing
            for class in [Class::Strong, Class::Weak] {
                let mut f = facts(&s);
                f.class = class;
                f.region = [x, y, w, h];
                f.detail = Some(whole);
                f.whole = Some(whole);
                f.since_view_change = (rng(&mut seed) % 2000) as f64 / 1000.0;
                f.settings_rest = (rng(&mut seed) % 2000) as f64 / 1000.0;
                let d = decide(&f);
                assert_eq!(d, Decision { stale: false, request: Request::Nothing }, "{class:?} region {:?}", f.region);
            }
        }
    }

    /// Zoomed into a small part: first a crop with margin around it (not the whole image), but only once the view rests.
    #[test]
    fn first_crop_with_margin_before_whole() {
        let s = Settings::default();
        let mut f = facts(&s);
        f.since_view_change = 0.05;
        assert_eq!(decide(&f), Decision { stale: true, request: Request::Nothing }, "nothing during the gesture");
        f.since_view_change = 0.3;
        let d = decide(&f);
        assert!(d.stale);
        assert_eq!(d.request, Request::Region { hover: false, region: with_margin(f.region, MARGIN, FULL), stage: Extent::Whole });
        // once the crop is there and the settings rest: the whole image in the background
        let crop = Have { region: with_margin(f.region, MARGIN, FULL), settings: &s };
        f.detail = Some(crop);
        f.whole = Some(crop);
        assert_eq!(decide(&f), Decision { stale: false, request: Request::Full { nearly_all: false, quiet: false } });
        // settings still moving: look again later, nothing requested
        f.settings_rest = 0.2;
        assert_eq!(decide(&f).request, Request::Later(0.15));
    }

    /// The visible part is nearly the whole image: the whole image at once, no crop first.
    #[test]
    fn nearly_all_requests_full() {
        let s = Settings::default();
        let mut f = facts(&s);
        f.region = [200, 200, 4000, 2600];
        assert_eq!(decide(&f), Decision { stale: true, request: Request::Full { nearly_all: true, quiet: false } });
        // the whole image is already on its way: no crop besides it
        f.full_job = Some(&s);
        assert_eq!(decide(&f).request, Request::Nothing);
    }

    /// A hovered preset gets a crop of its own (without margin), never the whole image.
    #[test]
    fn hover_never_requests_full() {
        let s = Settings::default();
        let h = Settings { exposure: 0.5, ..Settings::default() };
        let mut f = facts(&s);
        f.region = [0, 0, FULL[0], FULL[1]];
        f.hover = Some(&h);
        f.hover_is_preset = true;
        assert_eq!(decide(&f), Decision { stale: false, request: Request::Region { hover: true, region: f.region, stage: Extent::Whole } });
        f.detail_hover = Some(Have { region: f.region, settings: &h });
        assert_eq!(decide(&f).request, Request::Nothing);
        // the pointer has moved on to another preset (the old one is no longer the hovered one)
        f.detail_hover = None;
        f.hover_is_preset = false;
        assert_eq!(decide(&f).request, Request::Nothing);
    }

    #[test]
    fn sensor_view_requests_visible_crops_without_full_image_prefetch() {
        let s = Settings::default();
        let mut f = facts(&s);
        f.allow_full = false;
        let region = match decide(&f).request {
            Request::Region { hover: false, region, .. } => region,
            other => panic!("expected a visible crop, got {other:?}"),
        };
        f.detail = Some(Have { region, settings: &s });
        assert_eq!(decide(&f).request, Request::Nothing);
        f.detail = None;
        f.region = [0, 0, FULL[0], FULL[1]];
        assert!(matches!(decide(&f).request, Request::Region { hover: false, .. }));
    }

    /// Grain loupe (factor > 1): enlarged crops only, never the whole image.
    #[test]
    fn grain_loupe_factor_gt_1_never_full() {
        let s = Settings::default();
        let mut f = facts(&s);
        f.factor = 2;
        f.region = [0, 0, FULL[0], FULL[1]];
        assert!(matches!(decide(&f).request, Request::Region { hover: false, .. }));
        let crop = Have { region: f.region, settings: &s };
        f.detail = Some(crop);
        assert_eq!(decide(&f).request, Request::Nothing);
    }

    /// While a crop is on its way or after a failure (pause), nothing new is requested; without the base: wait.
    #[test]
    fn no_request_while_pending_or_blocked() {
        let s = Settings::default();
        let mut f = facts(&s);
        f.detail_pending = true;
        assert_eq!(decide(&f).request, Request::Nothing);
        f.detail_pending = false;
        f.blocked = true;
        assert_eq!(decide(&f).request, Request::Nothing);
        f.blocked = false;
        f.ready = &|_, _| false;
        assert_eq!(decide(&f).request, Request::WaitForSpp { stage: Extent::Whole });
    }

    /// Settings changed: the whole image of the old settings no longer counts, a crop of the new ones is asked for;
    /// the old whole image still on its way blocks no crop and no second whole image is requested beside it.
    #[test]
    fn settings_change_makes_the_old_whole_image_stale() {
        let old = Settings::default();
        let new = Settings { exposure: 0.3, ..Settings::default() };
        let whole = Have { region: [0, 0, FULL[0], FULL[1]], settings: &old };
        let mut f = facts(&new);
        f.detail = Some(whole);
        f.whole = Some(whole);
        let d = decide(&f);
        assert!(d.stale);
        assert!(matches!(d.request, Request::Region { hover: false, .. }));
        // a whole image of the new settings is running: no second one
        f.full_job = Some(&new);
        f.detail = Some(Have { region: with_margin(f.region, MARGIN, FULL), settings: &new });
        assert_eq!(decide(&f).request, Request::Nothing);
    }

    /// Zoomed in while the whole image of these settings is being computed: a strong computer waits for it, one step to
    /// sharp; a weak one never computes it in the foreground and takes its crop.
    #[test]
    fn zoom_during_the_whole_image_waits_for_it() {
        let s = Settings::default();
        let mut f = facts(&s);
        f.full_job = Some(&s);
        for class in [Class::Strong, Class::Weak] {
            f.class = class;
            let d = decide(&f);
            assert!(d.stale);
            assert_eq!(d.request == Request::Nothing, class == Class::Strong, "{class:?}: {:?}", d.request);
        }
        // the one on its way is of other settings: the crop
        let old = Settings { exposure: 0.3, ..Settings::default() };
        f.class = Class::Strong;
        f.full_job = Some(&old);
        assert!(matches!(decide(&f).request, Request::Region { .. }));
    }

    /// The whole image failed for these settings, or a gain-map HDR or an oversized image: crops only.
    #[test]
    fn no_whole_image_when_failed_hdr_or_over_budget() {
        let s = Settings::default();
        for case in 0..3 {
            let mut f = facts(&s);
            match case {
                0 => f.full_failed = Some(&s),
                1 => f.has_gain_map = true,
                _ => f.full = [12000, 8000],
            }
            let crop = Have { region: with_margin(f.region, MARGIN, f.full), settings: &s };
            f.detail = Some(crop);
            f.whole = Some(crop);
            assert_eq!(decide(&f).request, Request::Nothing, "case {case}");
        }
    }
}
