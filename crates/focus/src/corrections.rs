//! Places of a stack the user corrects ([`merge_core::corrections`]): stacked again from the frames of a range, or taken
//! from one frame. A place is computed alone, from its frames alone, by the same second pass as the stack
//! ([`crate::fuse()`], on the card or the processor); the stack itself is not touched. [`Places`] belongs to one result:
//! its report and settings tell what the picture shows and which frames take part.

use crate::fuse::margin;
use crate::survey::Survey;
use crate::{fuse, Method, Plan, Report, Settings, Source};
use merge_core::corrections::{sample, Lies};
use merge_core::render::DemosaicHook;
use merge_core::{Control, Error, Merged};
use raw::Region;

pub use merge_core::corrections::{Correction, Side, Within};

/// The coarsest step of the pyramid: a place is computed on this grid.
const STEP: usize = 64;

/// A place computed: what the strokes reach of the result, taken from the frames of the correction.
pub struct Patch {
    /// where it lies on the sensor
    pub at: Region,
    pub picture: Merged,
    /// its depth, as [`Plan::depth_picture`] shows it
    pub depth: Merged,
}

impl Patch {
    pub fn bytes(&self) -> u64 {
        ((self.picture.px.len() + self.depth.px.len()) * 12) as u64
    }
}

/// The corrections of one result.
pub struct Places<'a> {
    pub survey: &'a Survey,
    /// settings of the stack they lie on
    pub settings: &'a Settings,
    /// what is known of that stack
    pub report: &'a Report,
}

fn region(r: [usize; 4]) -> Region {
    Region { x: r[0], y: r[1], w: r[2], h: r[3] }
}

/// `r` with `by` around it on the grid `step`, not beyond `limit`.
fn widened(r: Region, by: usize, step: usize, limit: Region) -> Region {
    let low = |v: usize, l: usize| (v.saturating_sub(by) / step * step).max(l);
    let high = |v: usize, l: usize| (v + by).next_multiple_of(step).min(l);
    let (x, y) = (low(r.x, limit.x), low(r.y, limit.y));
    Region { x, y, w: high(r.x + r.w, limit.x + limit.w) - x, h: high(r.y + r.h, limit.y + limit.h) - y }
}

fn cut(m: &Merged, from: Region, to: Region) -> Merged {
    let (x, y) = (to.x - from.x, to.y - from.y);
    Merged { px: (0..to.h).flat_map(|r| &m.px[(y + r) * from.w + x..][..to.w]).copied().collect(), w: to.w, h: to.h, noise: m.noise }
}

/// What the strokes of `c` reach of the result `report` tells of (on the sensor); `None`: nothing of it.
pub fn reach(c: &Correction, report: &Report) -> Option<Region> {
    let (whole, area) = (region(report.whole), region(report.area));
    let r = c.reach(whole.w, whole.h)?;
    let (x0, y0) = ((whole.x + r.x).max(area.x), (whole.y + r.y).max(area.y));
    let (x1, y1) = ((whole.x + r.x + r.w).min(area.x + area.w), (whole.y + r.y + r.h).min(area.y + area.h));
    (x1 > x0 && y1 > y0).then(|| Region { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// Lay a computed place into a picture of the result, at any size; `depth`: the picture is the depth map.
pub fn lay(picture: &mut Merged, report: &Report, c: &Correction, place: &Merged, at: Region, depth: bool) -> Result<(), Error> {
    Lies { picture, area: region(report.area), whole: region(report.whole) }.blend(c, depth, &|x, y| sample(place, at, x, y))
}

impl Places<'_> {
    /// The frames `c` takes its place from.
    pub fn frames(&self, c: &Correction) -> Vec<usize> {
        c.frames(self.survey.frames(), &self.report.left_out)
    }

    /// The plan of the place, and how its frames are merged.
    fn plan(&self, c: &Correction, ctl: &Control) -> Result<Option<(Plan, Method)>, Error> {
        let (n, frames) = (self.survey.frames(), self.frames(c));
        let Some(&first) = frames.first() else { return Ok(None) };
        // (a depth map needs two frames, one alone needs none)
        let beside = if first + 1 < n { first + 1 } else { first.saturating_sub(1) };
        let left_out = (0..n).filter(|i| !frames.contains(i) && !(frames.len() == 1 && *i == beside)).collect();
        let settings = Settings { left_out: Some(left_out), corrections: Vec::new(), ..self.settings.clone() };
        let mut plan = self.survey.plan(&settings, ctl)?;
        if frames.len() > 1 {
            return Ok(Some((plan, Method::Auto)));
        }
        plan.report.left_out = (0..n).filter(|i| *i != first).collect();
        Ok(Some((plan, Method::Only(first))))
    }

    /// The place from the small pictures of the survey, and where it lies; `None`: there are none, or nothing to show.
    pub fn small(&self, c: &Correction, ctl: &Control) -> Result<Option<(Merged, Region)>, Error> {
        let Some(at) = reach(c, self.report) else { return Ok(None) };
        let Some(px) = self.survey.picture_px() else { return Ok(None) };
        let Some((mut plan, _)) = self.plan(c, ctl)? else { return Ok(None) };
        let (w, h) = self.survey.size();
        plan.area = widened(at, 2 * px, px, Region { x: 0, y: 0, w: w / px * px, h: h / px * px });
        Ok(self.survey.preview(&plan, ctl)?.map(|m| {
            let at = Region { w: m.w * px, h: m.h * px, ..plan.area };
            (m, at)
        }))
    }

    /// The place at full resolution; `None`: the result shows nothing of it.
    pub fn full(&self, source: &dyn Source, c: &Correction, hook: Option<&DemosaicHook>, ctl: &Control) -> Result<Option<Patch>, Error> {
        self.full_by(c, ctl, &mut |plan, method| fuse(source, plan, method, hook, ctl))
    }

    pub(crate) fn full_by(&self, c: &Correction, ctl: &Control, merge: &mut dyn FnMut(&Plan, Method) -> Result<Merged, Error>) -> Result<Option<Patch>, Error> {
        let Some(at) = reach(c, self.report) else { return Ok(None) };
        let Some((mut plan, method)) = self.plan(c, ctl)? else { return Ok(None) };
        let whole = region(self.report.whole);
        // as far around the place as the coarsest step of the whole picture looks
        let area = widened(at, margin(whole), STEP, whole);
        plan.area = at;
        let mut depth = plan.depth_picture();
        if let Method::Only(i) = method {
            let v = i as f32 / (self.survey.frames().max(2) - 1) as f32;
            depth.px.fill([v, 1.0, 0.0]);
        }
        plan.area = area;
        let m = merge(&plan, method)?;
        Ok(Some(Patch { at, picture: cut(&m, area, at), depth }))
    }
}
