//! The return in the output stage ([`Return`]) and what a picture carries for it ([`Carried`]).
//!
//! The brightness of the surroundings always comes from the whole photo, also for crops and downscaled previews, so every
//! zoom step and the export decide alike.

use super::surroundings::{Kept, Shelf};
use super::{choice, Found, HighlightReturn, Shoulder, FULL};
use crate::tone_eq::{DetailLevel, DetailLimit, Grid, Mask};
use crate::{Calibration, Linear, Settings};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// What is known of a whole photo; filled in when a rendering first needs it.
#[derive(Default)]
struct Whole {
    path: PathBuf,
    /// lens correction of the pictures of this photo
    lens: Option<crate::lens::GeoKey>,
    /// the base the pictures come from, while it lives
    base: Option<Weak<crate::session::SppBase>>,
    /// no base will follow: develop one for the measurement
    alone: bool,
    /// surroundings, from the counts of the whole base
    grid: OnceLock<Arc<Grid>>,
    /// surroundings from a preview itself, as long as there is no whole base (width, height, grid)
    provisional: Mutex<Vec<(usize, usize, Arc<Grid>)>>,
    found: OnceLock<Arc<Found>>,
    /// the measurement on the first picture ([`super::first`]), as long as there is no other
    first: OnceLock<Arc<Found>>,
}

/// A picture's share of the knowledge of its whole photo, and where the picture lies in it.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(from = "Sent", into = "Sent")]
pub struct Carried {
    whole: Arc<Whole>,
    size: [usize; 2],
    x0: f32,
    y0: f32,
    step: f32,
    /// the picture is one of the own pipeline with reconstructed highlights ([`crate::highlight_preview`])
    pub(crate) rescued: bool,
    /// surroundings of its pixels, once a rendering on the processor needed them
    kept: Shelf,
}

/// [`Carried`] on its way to another process.
#[derive(serde::Serialize, serde::Deserialize)]
struct Sent {
    grid: Option<Arc<Grid>>,
    found: Option<Arc<Found>>,
    size: [usize; 2],
    place: [f32; 3],
    #[serde(default)]
    rescued: bool,
}

impl From<Sent> for Carried {
    fn from(s: Sent) -> Self {
        let whole = Whole::default();
        if let Some(g) = s.grid {
            let _ = whole.grid.set(g);
        }
        if let Some(f) = s.found {
            let _ = whole.found.set(f);
        }
        Self { whole: Arc::new(whole), size: s.size, x0: s.place[0], y0: s.place[1], step: s.place[2], rescued: s.rescued, kept: Shelf::default() }
    }
}

impl From<Carried> for Sent {
    fn from(c: Carried) -> Self {
        Self { grid: c.whole.grid.get().cloned(), found: c.whole.found.get().or(c.whole.first.get()).cloned(), size: c.size, place: [c.x0, c.y0, c.step], rescued: c.rescued }
    }
}

impl Carried {
    /// For the whole base `base` of the photo at `path`, `size` pixels.
    pub(crate) fn of_base(path: &Path, lens: Option<crate::lens::GeoKey>, size: [usize; 2], base: Weak<crate::session::SppBase>) -> Self {
        Self::new(Whole { path: path.to_path_buf(), lens, base: Some(base), ..Whole::default() }, size)
    }

    /// For a picture of `size` pixels from the own pipeline. `alone`: Sigma's base is not computed for these settings, so
    /// an unknown photo is measured on a base made for it (seconds, once per photo); otherwise the exact picture follows.
    pub(crate) fn of_own(path: &Path, lens: Option<crate::lens::GeoKey>, size: [usize; 2], alone: bool) -> Self {
        Self::new(Whole { path: path.to_path_buf(), lens, alone, ..Whole::default() }, size)
    }

    /// Notes that the picture has reconstructed highlights.
    pub(crate) fn rescued(self) -> Self {
        Self { rescued: true, ..self }
    }

    /// Takes over [`Self::rescued`] from the picture this one was made of (before the lens correction).
    pub(crate) fn made_of(self, before: Option<Self>) -> Self {
        Self { rescued: before.is_some_and(|b| b.rescued), ..self }
    }

    fn new(whole: Whole, size: [usize; 2]) -> Self {
        Self { whole: Arc::new(whole), size, x0: 0.0, y0: 0.0, step: 1.0, rescued: false, kept: Shelf::default() }
    }

    pub fn crop(&self, x: usize, y: usize) -> Self {
        Self { x0: self.x0 + x as f32 * self.step, y0: self.y0 + y as f32 * self.step, kept: Shelf::default(), ..self.clone() }
    }

    pub fn downsampled(&self, factor: usize) -> Self {
        Self { step: self.step * factor as f32, kept: Shelf::default(), ..self.clone() }
    }

    /// The measurement of the photo, made now from the base if it is not known.
    fn found(&self, cal: &Calibration) -> Option<&Arc<Found>> {
        let w = &*self.whole;
        if let Some(f) = w.found.get() {
            return Some(f);
        }
        let base = w.base.as_ref().and_then(Weak::upgrade);
        let f = match (&base, w.alone) {
            (Some(b), _) => super::find(&w.path, cal, Some((&b.key, &b.counts))),
            (None, true) => super::find(&w.path, cal, None),
            (None, false) => super::recall(&w.path),
        };
        let Some(f) = f else {
            if w.first.get().is_none() {
                let f = super::first(&w.path)?;
                let _ = w.first.set(f.through_lens(&w.path, w.lens.as_ref()));
            }
            return w.first.get();
        };
        Some(w.found.get_or_init(|| f.through_lens(&w.path, w.lens.as_ref())))
    }

    /// The surroundings of the whole base, computed now if it is at hand.
    fn grid(&self, cal: &Calibration) -> Option<&Arc<Grid>> {
        let w = &*self.whole;
        if let Some(g) = w.grid.get() {
            return Some(g);
        }
        let base = w.base.as_ref()?.upgrade()?;
        Some(w.grid.get_or_init(|| base.companions.toneq(crate::companions::Picture::of(&base.counts), cal.max_count(), &crate::sh_zones::mask_settings())))
    }

    /// Takes the surroundings from `lin`, the whole picture of the own pipeline (white of its values: `white`).
    pub(crate) fn analyse(&self, lin: &Linear, white: f32) {
        self.whole.grid.get_or_init(|| Arc::new(crate::companions::toneq(crate::companions::Picture::of(lin), white, &crate::sh_zones::mask_settings())));
    }

    /// Surroundings of the picture `lin` this belongs to (white of its values: `white`). Without the whole base a picture
    /// that shows the whole photo is analysed itself; a crop has nothing then.
    fn mask(&self, lin: &Linear, white: f32, cal: &Calibration) -> Option<Mask> {
        let (w, h) = (lin.width, lin.height);
        if let Some(g) = self.grid(cal) {
            return Some(Mask::placed(g.clone(), [self.x0, self.y0], self.step, w, h));
        }
        let covers = |n: usize, whole: usize| (n as f32 + 1.0) * self.step > whole as f32;
        if (self.x0, self.y0) != (0.0, 0.0) || !covers(w, self.size[0]) || !covers(h, self.size[1]) {
            return None;
        }
        let mut own = self.whole.provisional.lock().unwrap_or_else(|e| e.into_inner());
        let kept = own.iter().find(|(a, b, _)| (*a, *b) == (w, h)).map(|(_, _, g)| g.clone());
        let grid = kept.unwrap_or_else(|| {
            let g = Arc::new(crate::companions::toneq(crate::companions::Picture::of(lin), white, &crate::sh_zones::mask_settings()));
            if own.len() >= 2 {
                own.remove(0);
            }
            own.push((w, h, g.clone()));
            g
        });
        Some(Mask::full(grid))
    }
}

/// The tint of a guessed place acts fully once the return darkens by 1 / this.
const TINT_ONSET: f32 = 30.0;

/// Around a large burnt core there is nothing to bring back for the automatic, and pulling down only its surroundings would turn the soft run
/// into white into a white disc with an edge. So the return fades out towards it: share of measured places in the wider
/// surroundings below which nothing is brought back and from which everything is. A spark or a lamp hardly lowers that
/// share, a burnt cheek does. A value of one's own opens it again ([`Course`]).
const FADE: (f32, f32) = (0.7, 1.0);
/// Radius of these surroundings as a part of the longer edge.
const FADE_REACH: f32 = 1.0 / 7.0;

/// Share of the return for each cell of the trust `cells`.
pub(super) fn fade(cells: &[f32], gw: usize, gh: usize) -> Vec<f32> {
    let r = ((gw.max(gh) as f32 * FADE_REACH).round() as usize).max(1);
    super::bell(cells, gw, gh, r).iter().map(|v| crate::look::smoothstep(FADE.0, FADE.1, *v)).collect()
}

/// How near guessed places are, 0 … 1, for each cell of the trust `cells`: 1 in and right around them, gliding to 0 over
/// some 20 cells; little for a single spark.
fn near(cells: &[f32], gw: usize, gh: usize) -> Vec<f32> {
    let guess: Vec<f32> = cells.iter().map(|v| 1.0 - v).collect();
    let wide: Vec<f32> = super::bell(&guess, gw, gh, NEAR.0).iter().map(|v| (v * NEAR.1).min(1.0)).collect();
    super::bell(&wide, gw, gh, NEAR.0)
}
const NEAR: (usize, f32) = (3, 3.0);
/// Share of guesses in a cell ([`super::found::Trust`]) between which its top glides to the brightness measured beside
/// them: only the last cells before a core, so that what was measured farther off keeps its drawing.
const BESIDE: (f32, f32) = (0.2, 0.8);
/// Step from the measured to the guessed brightness (EV) up to which one runs into the other, and from which it is an
/// edge of the scene that stays one.
const EDGE: (f32, f32) = (0.7, 1.0);
/// At 1 a guess gets only this much less dark than its estimated brightness says: a wrong estimate shows as a grey ring,
/// a right one as soft drawing.
const LIFTED: f32 = 0.5;

/// The slider's way from 0 to 1 ([`Course::at`]): up to the value the photo suggests it is the automatic picture in the
/// making, from there on everything the automatic holds back opens evenly. At 1 it acts in full at every place and
/// reaches the brightest measured one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Course {
    /// strength where the automatic does not hold back, times its share of the place ([`fade`])
    held: f32,
    /// strength that acts at every place alike
    free: f32,
    /// top (EV above white)
    top: f32,
    /// how far it is on the way from the automatic to 1
    open: f32,
}

impl Course {
    /// `strength`, `top`: of the automatic; `suggested`: the value it shows; `peak`: top at the end of the way.
    fn at(choice: HighlightReturn, strength: f32, suggested: f32, top: f32, peak: f32) -> Self {
        match choice {
            HighlightReturn::Auto => Self { held: if suggested > 0.0 { strength } else { 0.0 }, free: 0.0, top, open: 0.0 },
            HighlightReturn::Own(v) if v < suggested => Self { held: strength * v / suggested, free: 0.0, top, open: 0.0 },
            HighlightReturn::Own(v) => {
                let open = if suggested < 1.0 { (v - suggested) / (1.0 - suggested) } else { 1.0 };
                let held = if suggested > 0.0 { strength * (1.0 - open) } else { 0.0 };
                Self { held, free: open, top: top + (peak - top) * open, open }
            }
        }
    }

    /// The top at a place, `auto`: the one of the automatic, `near`: how near a guess of the brightness `level` (EV above
    /// white) is. What the sensor clipped is to stay as bright as today: with the top of the whole photo a guess below it
    /// would become a grey core, and leaving out only the guess would give it an edge. So around a guess its own
    /// brightness lands on white, and what was measured beside it runs softly up to it.
    fn top_at(&self, auto: f32, fade: f32, near: f32, level: f32) -> f32 {
        let core = level.max(auto * fade).max(super::TOP.0);
        self.top + (auto + (core - auto) * self.open - self.top) * near
    }

    /// [`Self::top_at`] for each cell of the trust `cells`; `level`: brightness of the guesses and of the measured ones
    /// right beside them (EV above white). Empty: the same everywhere. The rebuild often lies far above what was measured
    /// beside it; that would end below white, in an edge around the white core. So right there the top glides down to it.
    fn tops(&self, cells: &[f32], gw: usize, gh: usize, auto: f32, level: Option<&[Vec<f32>; 2]>) -> Vec<f32> {
        let Some([guess, rim]) = level.filter(|l| self.open > 0.0 && l.iter().all(|l| l.len() == cells.len())) else { return Vec::new() };
        let (fade, near) = (fade(cells, gw, gh), near(cells, gw, gh));
        (0..cells.len()).map(|i| {
            let top = self.top_at(auto, fade[i], near[i], guess[i]);
            let gap = (top.min(guess[i]) - rim[i].max(super::TOP.0)).max(0.0);
            let beside = crate::look::smoothstep(BESIDE.0, BESIDE.1, 1.0 - cells[i]) * (1.0 - crate::look::smoothstep(EDGE.0, EDGE.1, gap));
            top - gap * beside * self.open
        }).collect()
    }

    /// The strength at a place whose share is `fade`.
    fn strength(&self, fade: f32) -> f32 {
        self.held * fade + self.free
    }
}

/// Top a value of one's own has at least where an edit brightens before the curve by an amount only the picture knows (EV).
const PUSHED: f32 = 0.5;

/// Does an edit brighten places before the output curve by something the measurement cannot foresee?
fn pushes(s: &Settings) -> bool {
    let film = s.film.is_active();
    s.fill_light > 0.0 || s.saturation > 0.0 || s.vibrance > 0.0 || s.dehaze != 0.0 || s.tone_eq.active() || s.color_mode.is_some()
        || (!film && s.highlight > 0.0) || crate::atmosphere::active(s) || crate::layers::active(s).is_some()
        || (s.monochrome && s.normalized_mix() != Settings::default().normalized_mix())
}

/// EV by which the white balance of `s` raises the brightest channel of a neutral against the one of the measurement.
fn warmed(cal: &Calibration, s: &Settings) -> f32 {
    let Some(back) = cal.output_matrix(&Settings::default()).inverse() else { return 0.0 };
    let m = cal.output_matrix(s).mul(&back).0;
    (0..3).map(|r| m[3 * r] + m[3 * r + 1] + m[3 * r + 2]).fold(1.0, f64::max).log2() as f32
}

/// EV above white (`full`: its log2 count) up to which a value of one's own reaches; 0 or less: nothing is too bright.
fn reach(found: &Found, cal: &Calibration, s: &Settings, full: f32) -> f32 {
    let peak = if s.monochrome { found.grey_peak } else { found.peak } - full + warmed(cal, s);
    if pushes(s) { peak.max(PUSHED) } else { peak }
}

/// The value of the slider at which the picture is the automatic one, `full`: log2 count of white. 0 under a film, where
/// the automatic is off, and gliding to 0 where these settings bring everything it looks at below white.
fn suggested(found: &Found, s: &Settings, full: f32) -> f32 {
    if s.film.is_active() {
        return 0.0;
    }
    let top = if s.monochrome { found.grey_top } else { found.top } - full;
    found.suggested(s.monochrome) * (top / super::TOP.0).clamp(0.0, 1.0)
}

/// Header of the pack for the card ([`Return::pack`]).
const HEADER: usize = 15;

/// The detail limit of Shadows/Highlights, with sums that round alike on the card and on the processor.
fn detail_limit() -> DetailLimit {
    let exact = |level: DetailLevel| DetailLevel { centred: true, ..level };
    let limit = crate::sh_zones::SH_DETAIL_LIMIT_GLINTS;
    DetailLimit { coarse: None, fine: exact(limit.fine), mid: limit.mid.map(exact), ..limit }
}

/// The return for one rendering.
pub(crate) struct Return {
    mask: Mask,
    kept: Option<Arc<Kept>>,
    limit: DetailLimit,
    strength: f32,
    shoulder: Shoulder,
    /// log2 of the count where the output curve ends
    pub(super) full: f32,
    /// count from which the output does not get any brighter
    brightest: f32,
    trust: Option<Places>,
    /// at the end of the slider: nothing more can be brought back
    pub(super) all: bool,
}

/// Trust cells and how a pixel of the picture finds them: cell = offset + pixel · step.
struct Places {
    cells: Vec<f32>,
    /// share of the return ([`fade`]), same grid
    fade: Vec<f32>,
    /// top of the shoulder ([`Course::top_at`]), same grid; empty: the same everywhere
    tops: Vec<f32>,
    /// how much less a guess is darkened ([`LIFTED`]), 0 without `tops`
    lift: f32,
    gw: usize,
    gh: usize,
    offset: [f32; 2],
    step: [f32; 2],
}

impl Places {
    #[inline]
    fn at(&self, cells: &[f32], x: usize, y: usize) -> f32 {
        super::between(cells, self.gw, self.gh, self.offset[0] + x as f32 * self.step[0], self.offset[1] + y as f32 * self.step[1])
    }
}

/// Do these settings bring highlights back in the picture they show (cameras aside)? Not in the sensor views, and under a
/// film, which rolls the highlights off itself, only with a value of one's own.
pub fn asked(s: &Settings) -> Option<HighlightReturn> {
    let s = &*crate::reveal::with_its_film(s);
    let acts = choice(s).filter(|c| s.view == crate::View::Developed && !(s.film.is_active() && *c == HighlightReturn::Auto));
    // the picture of the slider shows what there is to bring back also where nothing is brought back
    acts.or(crate::reveal::of_return(s).then_some(HighlightReturn::Own(0.0)))
}

/// Log2 of the count where the output curve ends, and the count from which nothing gets any brighter. `scene`: of a film
/// (`None`: it has no end).
pub(super) fn output_end(cal: &Calibration, s: &Settings, tone: &[u16], scene: bool) -> Option<(f32, f32)> {
    if scene {
        let end = crate::film::white_level(&s.film)? / crate::film::scene_gain(cal, s);
        return Some((end.log2(), end));
    }
    Some((super::output_level(cal, s, tone, FULL).log2(), super::output_level(cal, s, tone, 1.0)))
}

/// What the slider shows for a photo with its settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// value at which the picture is the automatic one
    pub auto: f32,
    /// is anything too bright? `false`: no value would change more than stray pixels
    pub too_bright: bool,
}

/// [`Shown`] for the photo at `path` with these settings. `None`: not known (yet); never computes anything slow.
pub fn shown(path: &Path, cal: &Calibration, s: &Settings) -> Option<Shown> {
    if !super::possible(cal) {
        return None;
    }
    let s = &*s.effective();
    let s = &*crate::reveal::with_its_film(s);
    let found = super::known(path).or_else(|| super::first(path))?;
    let full = if s.film.is_active() {
        match crate::film::known_white_level(&s.film)? {
            Some(white) => (white / crate::film::scene_gain(cal, s)).log2(),
            None => return Some(Shown { auto: 0.0, too_bright: false }),
        }
    } else {
        super::output_level(cal, s, &crate::output_tone(cal, s, cal.mode(s.color_mode.as_deref())), FULL).log2()
    };
    let bright = if s.monochrome { found.grey_bright } else { found.bright };
    Some(Shown { auto: suggested(&found, s, full), too_bright: pushes(s) || bright + warmed(cal, s) > full })
}

/// Do these settings change the photo at `path`? `true` while its measurement is not known.
pub fn acts(s: &Settings, path: &Path) -> bool {
    match asked(s) {
        None => false,
        Some(HighlightReturn::Own(_)) => true,
        Some(HighlightReturn::Auto) => super::known(path).is_none_or(|f| f.suggested(s.monochrome) > 0.0),
    }
}

impl Return {
    /// The return of `s` for the picture `lin` (white of its values: `white`) with the output curve `tone`; `None` when it
    /// changes nothing or nothing is known of the photo. `scene`: the output is the exposure of a film, whose own end
    /// takes the place of white.
    pub(crate) fn of(lin: &Linear, white: f32, cal: &Calibration, s: &Settings, tone: &[u16], scene: bool) -> Option<Self> {
        let choice = asked(s).filter(|_| super::possible(cal) && !s.tone_eq_mask && s.film.is_active() == scene)?;
        let carried = lin.highlights.as_ref()?;
        let found = carried.found(cal)?;
        let (full, brightest) = output_end(cal, s, tone, scene)?;
        let (strength, top) = if s.monochrome { (found.grey_strength, found.grey_top) } else { (found.strength, found.top) };
        let top = (top - full).max(0.0);
        let course = Course::at(choice, strength, suggested(found, s, full), top, reach(found, cal, s, full).max(top));
        if (course.strength(1.0) <= 0.0 || course.top <= 0.0) && !crate::reveal::of_return(s) {
            return None;
        }
        let trust = found.trust.as_ref().map(|t| {
            let per = [t.across[0] / carried.size[0] as f32, t.across[1] / carried.size[1] as f32];
            let place = [carried.x0, carried.y0];
            let cells = t.cells();
            let level = if s.monochrome { &found.grey_guessed } else { &found.guessed };
            let level = level.as_ref().map(|[guess, rim]| {
                let above = |t: &super::found::Trust| t.level_cells().iter().map(|l| l - full).collect::<Vec<f32>>();
                [above(guess), above(rim)]
            });
            Places {
                lift: LIFTED * course.open,
                tops: course.tops(&cells, t.gw, t.gh, top, level.as_ref()),
                fade: fade(&cells, t.gw, t.gh).iter().map(|f| course.strength(*f) / course.strength(1.0).max(1e-6)).collect(),
                cells,
                gw: t.gw,
                gh: t.gh,
                offset: std::array::from_fn(|i| (place[i] + 0.5 * carried.step) * per[i] - 0.5),
                step: per.map(|p| p * carried.step),
            }
        });
        let mask = carried.mask(lin, white, cal)?;
        Some(Self {
            kept: carried.kept.of(mask.grid(), lin.width, lin.height),
            mask,
            limit: detail_limit(),
            strength: course.strength(1.0),
            shoulder: Shoulder::new(course.top),
            full,
            brightest,
            trust,
            all: course.open >= 1.0,
        })
    }

    /// For the whole picture `lin` with its own surroundings, without a photo behind it.
    #[cfg(test)]
    pub(super) fn for_test(lin: &Linear, trust: Option<&[f32]>, e: &super::Evidence, level: Option<f32>, choice: HighlightReturn, full: f32, brightest: f32) -> Option<Self> {
        let course = Course::at(choice, e.strength, super::AUTO_FULL * e.strength * e.share, e.top, e.peak);
        let (strength, top) = (course.strength(1.0), course.top);
        let (w, h) = (lin.width, lin.height);
        let mask = Mask::full(Arc::new(Grid::analyze(&lin.data, w, h, full, &crate::sh_zones::mask_settings())));
        let trust = trust.and_then(|t| super::found::Trust::of(t, w, h, 1)).map(|t| Places { lift: LIFTED * course.open, tops: course.tops(&t.cells(), t.gw, t.gh, e.top, level.map(|l| [l, l].map(|l| vec![l; t.gw * t.gh])).as_ref()), fade: fade(&t.cells(), t.gw, t.gh).iter().map(|f| course.strength(*f) / course.strength(1.0).max(1e-6)).collect(), cells: t.cells(), gw: t.gw, gh: t.gh, offset: [0.5 / 16.0 - 0.5; 2], step: [1.0 / 16.0; 2] });
        let limit = detail_limit();
        (strength > 0.0 && top > 0.0).then(|| Self { mask, kept: None, limit, strength, shoulder: Shoulder::new(top), full: full.log2(), brightest, trust, all: course.open >= 1.0 })
    }

    /// Brightness of the surroundings relative to the pixel's own (EV); `p`: the pixel as the mask knows it.
    #[inline]
    fn around(&self, x: usize, y: usize, p: [f32; 3]) -> f32 {
        let find = || self.mask.ev_detail_limited(x, y, p, &self.limit) - self.mask.pixel_ev(p);
        match &self.kept {
            Some(k) => k.at(x, y, crate::tone_eq::brightness(p), find),
            None => find(),
        }
    }

    /// The strength at pixel (x, y).
    #[inline]
    fn strength(&self, x: usize, y: usize) -> f32 {
        self.trust.as_ref().map_or(self.strength, |t| self.strength * t.at(&t.fade, x, y))
    }

    /// Share of measured pixels around pixel (x, y).
    #[inline]
    pub(super) fn sure(&self, x: usize, y: usize) -> f32 {
        self.trust.as_ref().map_or(1.0, |t| t.at(&t.cells, x, y))
    }

    /// The shoulder at pixel (x, y).
    #[inline]
    fn shoulder(&self, x: usize, y: usize) -> Shoulder {
        self.trust.as_ref().filter(|t| !t.tops.is_empty()).map_or(self.shoulder, |t| Shoulder::new(t.at(&t.tops, x, y)))
    }

    /// The colour `rgb` (counts right before the output curve) of pixel (x, y) brought back.
    #[inline]
    pub(crate) fn pixel(&self, x: usize, y: usize, p: [f32; 3], rgb: [f32; 3]) -> [f32; 3] {
        let back = self.shoulder(x, y).pixel(rgb, self.around(x, y, p) - self.full, self.strength(x, y));
        if back == rgb {
            return rgb;
        }
        let sure = self.sure(x, y);
        if sure >= 1.0 {
            return back;
        }
        // the tint visible today: burnt channels stand at the brightest output (a lower cap left a guessed core darker
        // than the white around it)
        let size = crate::tone_eq::brightness;
        let tint = rgb.map(|v| v.min(self.brightest));
        let k = (size(back) / size(tint).max(1.0)).min(1.0);
        let k = k + (1.0 - k) * self.trust.as_ref().filter(|t| !t.tops.is_empty()).map_or(0.0, |t| t.lift);
        // fades in with the first percent of the return: no edge where it sets in
        let guess = (1.0 - sure) * ((1.0 - size(back) / size(rgb)) * TINT_ONSET).clamp(0.0, 1.0);
        std::array::from_fn(|c| back[c] * (1.0 - guess) + tint[c] * k * guess)
    }

    /// The grey value `l` of pixel (x, y) brought back.
    #[inline]
    pub(crate) fn grey(&self, x: usize, y: usize, p: [f32; 3], l: f32) -> f32 {
        self.shoulder(x, y).pixel([l; 3], self.around(x, y, p) - self.full, self.strength(x, y))[0]
    }

    /// Everything the card needs (`back_*` in `sigma_out_gpu.wgsl`): header, trust cells, their share of the return, their tops, the mask as
    /// [`crate::tone_eq::Apply::pack`] with an added table that hands the brightness of the surroundings through.
    pub(crate) fn pack(&self) -> Vec<f32> {
        let through = crate::tone_eq::ExtraCurve::monotone(|z| z, -16.0, 4.0, 0.0, 1.0);
        let settings = crate::sh_zones::mask_settings();
        let mask = crate::tone_eq::Apply::new(&settings, &self.mask, 0.0, false).with_extra(Some(through)).with_detail_limit(Some(self.limit)).pack();
        let (gw, gh, offset, step, cells, fade, tops) = self.trust.as_ref().map_or((0, 0, [0.0; 2], [0.0; 2], &[][..], &[][..], &[][..]), |t| (t.gw, t.gh, t.offset, t.step, &t.cells[..], &t.fade[..], &t.tops[..]));
        let mut v = vec![self.strength, self.shoulder.knee, self.shoulder.top, self.shoulder.slope, self.full, self.brightest, gw as f32, gh as f32, offset[0], offset[1], step[0], step[1], (HEADER + cells.len() + fade.len() + tops.len()) as f32, self.trust.as_ref().filter(|_| !tops.is_empty()).map_or(0.0, |t| t.lift), f32::from(u8::from(self.all))];
        debug_assert_eq!(v.len(), HEADER);
        v.extend_from_slice(cells);
        v.extend_from_slice(fade);
        v.extend_from_slice(tops);
        v.extend_from_slice(&mask);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tops of a row of cells from measured (left) to burnt (right), the guess `guess` and the measured rim `rim` above white.
    fn row(choice: HighlightReturn, guess: f32, rim: f32) -> Vec<f32> {
        let cells: Vec<f32> = (0..60).map(|x| 1.0 - crate::look::smoothstep(28.0, 32.0, x as f32)).collect();
        Course::at(choice, 0.8, 0.0, 0.5, 2.0).tops(&cells, 60, 1, 0.5, Some(&[vec![guess; 60], vec![rim; 60]]))
    }

    /// Where the rebuild lies a little above what was measured beside it, that lands on white right at the core, so there is no edge;
    /// farther off nothing changes. A guess far above it is an edge of the scene and one below it is none: both stay.
    #[test]
    fn the_rim_of_a_core_runs_into_white() {
        let (soft, hard) = (row(HighlightReturn::Own(1.0), 1.5, 1.0), row(HighlightReturn::Own(1.0), 1.5, 1.5));
        assert!((soft[32] - 1.0).abs() < 0.05, "{}", soft[32]);
        assert_eq!(soft[..29], hard[..29]);
        assert!(soft.windows(2).all(|w| w[1] <= w[0] + 1e-4), "no ring: {soft:?}");
        assert_eq!(row(HighlightReturn::Own(1.0), 1.5, 0.3), hard, "an edge");
        assert_eq!(row(HighlightReturn::Own(1.0), 0.8, 1.2), row(HighlightReturn::Own(1.0), 0.8, 0.8), "a darker guess");
        assert!(row(HighlightReturn::Auto, 1.5, 1.0).is_empty(), "the automatic knows no tops");
    }
}
