//! What becomes of the frames that take part: from what the first pass found out about all of them ([`Survey`]) the
//! depth map, the places where something moved and the part of the picture the result shows. Nothing is read here, so
//! another choice of frames or another border costs little.

use crate::depth::{depth_map, DepthMap, Volume};
use crate::fuse::Method;
use crate::geometry::Breathing;
use crate::masked;
use crate::movement::Moved;
use crate::survey::{Survey, BLOCK};
use crate::{Border, Error, Report, Settings, Source, Warning, MIN_FRAMES};
use merge_core::align::Centre;
use merge_core::pyramid::Plane;
use merge_core::render::output_crop;
use merge_core::{profile, Control, Merged};
use rayon::prelude::*;

/// Everything the second pass needs.
pub struct Plan {
    /// sensor size
    pub w: usize,
    pub h: usize,
    pub info: raw::Info,
    pub pattern: [[u8; 6]; 6],
    pub planar: bool,
    pub wb: [f32; 3],
    /// noise of white-balanced green per photosite (a, b)
    pub noise: (f32, f32),
    /// photosites with a wrong value in all frames
    pub defects: Vec<u32>,
    pub motion: Vec<Breathing>,
    /// factor per frame and colour that brings it to the exposure of the reference
    pub gain: Vec<[f32; 3]>,
    pub depth: DepthMap,
    pub moved: Moved,
    /// the frame a moved group is taken from
    pub moved_from: Vec<usize>,
    /// neighbours between which a frame is missing
    pub gaps: Vec<(usize, usize)>,
    /// the part of the sensor the result shows
    pub area: raw::Region,
    pub report: Report,
}


impl Plan {
    /// Memory it holds.
    pub fn bytes(&self) -> u64 {
        let d = &self.depth;
        (size_of_val(&d.cells[..]) + size_of_val(&d.tight[..]) + size_of_val(&self.defects[..])) as u64
    }

    /// Frames that take part, ascending.
    pub fn used(&self) -> Vec<usize> {
        (0..self.motion.len()).filter(|i| !self.report.left_out.contains(i)).collect()
    }

    /// Weight of frame `i` per cell of the depth map.
    pub fn prior(&self, i: usize, method: &Method) -> Plane {
        let mut p = self.depth.prior(i, method);
        if matches!(method, Method::Only(_)) {
            return p;
        }
        let own = self.motion[i];
        let centre = Centre::of(self.w, self.h);
        let (cell, w) = (self.depth.cell as f64, self.depth.w);
        let m = &self.moved;
        p.v.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let g = m.group[(y / BLOCK).min(m.h - 1) * m.w + (x / BLOCK).min(m.w - 1)];
                if g != 0 && *method == Method::Auto && !self.depth.cells[y * w + x].hides {
                    *o = if self.moved_from[g as usize - 1] == i { 1.0 } else { 1e-6 };
                }
                // a frame has no say where it has no picture
                let (xs, ys) = own.at((x as f64 + 0.5) * cell, (y as f64 + 0.5) * cell, &centre);
                if xs < cell || ys < cell || xs > self.w as f64 - 1.0 - cell || ys > self.h as f64 - 1.0 - cell {
                    *o *= 1e-9;
                }
            }
        });
        p
    }
}

impl Plan {
    /// What the result tells of its noise. One line for the whole picture: areas without structure are smoother than it
    /// says, finest structure at low noise comes from fewer frames and is a little rougher.
    pub(crate) fn noise_of(&self, method: &Method) -> raw::noise::NoiseModel {
        let left = self.noise_left(method).powi(2);
        crate::fuse::noise_model((self.noise.0 * left, self.noise.1 * left), self.wb)
    }

    /// Noise of the result where it shows something, as a share of the noise of a single frame: what adding the frames
    /// with their weights leaves of it. The median over the cells whose depth is certain; 1 where hardly any is.
    fn noise_left(&self, method: &Method) -> f32 {
        let of_all = |i: usize| self.depth.cells[i].certain > 0.5;
        let certain: Vec<usize> = (0..self.depth.cells.len()).filter(|i| of_all(*i)).collect();
        // enough for a median
        let cells: Vec<usize> = certain.iter().step_by(certain.len() / 20_000 + 1).copied().collect();
        if cells.len() < 100 {
            return 1.0;
        }
        let mut sums = vec![(0f32, 0f32); cells.len()];
        for i in self.used() {
            let p = self.prior(i, method);
            sums.iter_mut().zip(&cells).for_each(|(s, c)| *s = (s.0 + p.v[*c], s.1 + p.v[*c] * p.v[*c]));
        }
        let mut left: Vec<f32> = sums.iter().map(|(w, w2)| w2.sqrt() / w.max(1e-20)).collect();
        let middle = left.len() / 2;
        *left.select_nth_unstable_by(middle, f32::total_cmp).1
    }
}

/// What the depth map shows of the picture ([`Plan::depth_picture`]).
const DEPTH_EDGE: usize = 1024;

impl Plan {
    /// The depth map over the area of the result for display and later use: red = depth (0 first frame … 1 last),
    /// green = how certain, blue = 1 where a frame is missing.
    pub fn depth_picture(&self) -> Merged {
        let (a, d) = (self.area, &self.depth);
        let f = (DEPTH_EDGE as f64 / a.w.max(a.h) as f64).min(1.0 / d.cell as f64);
        let (w, h) = (((a.w as f64 * f).round() as usize).max(1), ((a.h as f64 * f).round() as usize).max(1));
        let last = (self.motion.len().max(2) - 1) as f32;
        let at = |x: usize, y: usize| {
            let cell = |o: usize, size: usize, v: usize, n: usize, cells: usize| (((o as f64 + (v as f64 + 0.5) * size as f64 / n as f64) / d.cell as f64) as usize).min(cells - 1);
            let c = &d.cells[cell(a.y, a.h, y, h, d.h) * d.w + cell(a.x, a.w, x, w, d.w)];
            [(c.at / last).clamp(0.0, 1.0), c.certain, self.gaps.iter().any(|g| c.between(g.0, g.1)) as u8 as f32]
        };
        Merged { px: (0..w * h).into_par_iter().map(|i| at(i % w, i / w)).collect(), w, h, noise: raw::noise::NoiseModel { a: [0.0; 3], b: [0.0; 3] } }
    }
}

/// First pass and what follows from it. `preview` gets a small merge of the frames that take part, once at the end.
pub fn plan(source: &dyn Source, settings: &Settings, preview: Option<&(dyn Fn(Merged) + Sync)>, ctl: &Control) -> Result<Plan, Error> {
    plan_with(source, settings, preview, ctl, &mut crate::compare::Comparer::of_the_session())
}

pub(crate) fn plan_with(source: &dyn Source, settings: &Settings, preview: Option<&(dyn Fn(Merged) + Sync)>, ctl: &Control, by: &mut crate::compare::Comparer) -> Result<Plan, Error> {
    let survey = crate::survey::survey_with(source, preview.is_some(), ctl, by)?;
    let plan = survey.plan(settings, ctl)?;
    if let (Some(show), Some(m)) = (preview, survey.preview(&plan, ctl)?) {
        show(m);
    }
    Ok(plan)
}

impl Survey {
    /// The plan of the result with these settings: the same whether the survey was just made or kept.
    pub fn plan(&self, settings: &Settings, ctl: &Control) -> Result<Plan, Error> {
        let n = self.motion.len();
        let mut report = Report { reference: self.reference, share: self.share.clone(), empty: empty_ends(&self.share), ..Default::default() };
        report.unfit = crate::unfit::unfit(&report.empty, &self.loss, &self.level);
        report.left_out = match &settings.left_out {
            Some(l) => l.iter().copied().filter(|i| *i < n).collect(),
            None => report.empty.clone(),
        };
        if settings.skip_unfit {
            let more: Vec<usize> = report.unfit.iter().map(|u| u.frame).filter(|i| !report.left_out.contains(i)).collect();
            if report.left_out.len() + more.len() + MIN_FRAMES <= n {
                report.left_out.extend(more);
            }
        }
        report.left_out.sort_unstable();
        report.left_out.dedup();
        if n - report.left_out.len() < MIN_FRAMES {
            report.left_out.clear();
        }
        let used: Vec<usize> = (0..n).filter(|i| !report.left_out.contains(i)).collect();
        // (the map kept was made the way the files say)
        let near_last = settings.far_first.unwrap_or(self.volume.near_last);
        let depth = match self.take_whole() {
            Some(all) if report.left_out.is_empty() && near_last == self.volume.near_last => all,
            _ => profile("plan depth map", || depth_map(&self.volume, &used, near_last, self.cell, &self.hot, &self.light, ctl))?,
        };
        ctl.report(0.8);
        let mut moved = profile("plan moved", || self.coarse.moved(&used, &self.glare, ctl))?;
        let mut moved_from = sharpest_of_groups(&moved, &self.volume, &used);
        let near: Vec<Option<f32>> = depth.cells.iter().map(|c| c.hides.then_some(c.at)).collect();
        moved.forget_blur(&mut moved_from, &near, depth.w, BLOCK);
        let (w, h) = (self.w, self.h);
        let crop = output_crop(&self.info, w, h);
        let shown = |of: fn(&Breathing) -> Breathing| common_area(crop, &used.iter().map(|&i| of(&self.motion[i])).collect::<Vec<_>>(), masked::picture(&self.info, w, h), &Centre::of(w, h));
        let common = shown(|m| *m);
        let area = match settings.border {
            Border::Fill => crop,
            Border::Crop => common,
        };
        // what a camera that stood still would have kept
        let still = shown(|m| Breathing { a: [m.a[0], 0.0, 0.0, 0.0, m.a[4], 0.0], k: m.k });
        let border = 1.0 - ((common.w * common.h) as f32 / (still.w * still.h).max(1) as f32).min(1.0);
        report.area = [area.x, area.y, area.w, area.h];
        report.whole = [crop.x, crop.y, crop.w, crop.h];
        let scales: Vec<f64> = used.iter().map(|&i| self.motion[i].scale()).collect();
        let (least, most) = scales.iter().fold((f64::MAX, f64::MIN), |(a, b), s| (a.min(*s), b.max(*s)));
        report.breathing = (most / least - 1.0) as f32;
        let gaps = depth.gaps(&used);
        report.warnings = warnings(&self.motion, &self.gain, self.lost.clone(), &moved, &gaps, &used);
        let light: Vec<f32> = self.level.iter().map(|l| l - self.level[self.reference]).collect();
        let shaken = report.unfit.iter().filter(|u| used.contains(&u.frame)).filter_map(|u| if let crate::Reason::Shaken { loss } = u.why { Some((u.frame, loss)) } else { None }).max_by(|a, b| a.1.total_cmp(&b.1)).map(|s| s.0);
        report.series = crate::series::series(crate::series::pairs(&depth, &self.volume, &used), moved.share, (&self.motion, border), shaken, &light, &used, (w, h));
        ctl.check()?;
        let mut plan = Plan {
            w,
            h,
            info: self.info.clone(),
            pattern: self.pattern,
            planar: self.planar,
            wb: self.wb,
            noise: self.noise,
            defects: self.defects.clone(),
            motion: self.motion.clone(),
            gain: self.gain.clone(),
            depth,
            moved,
            moved_from,
            gaps,
            area,
            report,
        };
        plan.report.doubts = profile("plan doubts", || self.doubts(&plan));
        Ok(plan)
    }
}

/// Share of the depth map below which a frame at the end of the stack counts as empty.
const EMPTY: f32 = 0.002;

fn empty_ends(share: &[f32]) -> Vec<usize> {
    let n = share.len();
    // the frame next to one with a share stays: the depth may lie between the two
    let first = share.iter().position(|s| *s > EMPTY).unwrap_or(0).saturating_sub(1);
    let last = (share.iter().rposition(|s| *s > EMPTY).unwrap_or(n - 1) + 1).min(n - 1);
    (0..n).filter(|i| *i < first || *i > last).collect()
}

/// The frame in which a moved group is sharpest.
fn sharpest_of_groups(m: &Moved, v: &Volume, used: &[usize]) -> Vec<usize> {
    let sums: Vec<Vec<f64>> = used
        .par_iter()
        .map(|&i| {
            let mut s = vec![0f64; m.groups];
            for (j, c) in v.slices[i].iter().enumerate() {
                let g = m.group[(j / v.w / BLOCK).min(m.h - 1) * m.w + (j % v.w / BLOCK).min(m.w - 1)];
                if g != 0 {
                    s[g as usize - 1] += *c as f64;
                }
            }
            s
        })
        .collect();
    (0..m.groups).map(|g| (0..used.len()).fold(0, |b, k| if sums[k][g] > sums[b][g] { k } else { b })).map(|k| used[k]).collect()
}

/// The largest part of `crop` that every frame shows (`picture`: what of the sensor holds one): the side with
/// the most missing picture gives way.
fn common_area(crop: raw::Region, motion: &[Breathing], picture: raw::Region, c: &Centre) -> raw::Region {
    let (w, h) = (picture.w, picture.h);
    let (left, top) = (picture.x as f64, picture.y as f64);
    let (right, bottom) = (left + (w - 1) as f64, top + (h - 1) as f64);
    let (mut l, mut t, mut r, mut b) = (crop.x, crop.y, crop.x + crop.w - 1, crop.y + crop.h - 1);
    const STEPS: usize = 24;
    let missing = |x: f64, y: f64| {
        motion
            .iter()
            .map(|m| {
                let (xs, ys) = m.at(x, y, c);
                (left - xs).max(top - ys).max(xs - right).max(ys - bottom).max(0.0)
            })
            .fold(0.0, f64::max)
    };
    let edge = |x0: usize, y0: usize, x1: usize, y1: usize| {
        (1..STEPS)
            .map(|k| {
                let f = k as f64 / STEPS as f64;
                missing(x0 as f64 + f * (x1 as f64 - x0 as f64), y0 as f64 + f * (y1 as f64 - y0 as f64))
            })
            .fold(0.0, f64::max)
    };
    while r - l > w / 2 && b - t > h / 2 {
        let sides = [edge(l, t, l, b), edge(r, t, r, b), edge(l, t, r, t), edge(l, b, r, b)];
        let corners = [missing(l as f64, t as f64), missing(r as f64, t as f64), missing(l as f64, b as f64), missing(r as f64, b as f64)].into_iter().fold(0.0, f64::max);
        let worst = sides.iter().copied().fold(0.0, f64::max);
        if worst <= 0.0 && corners <= 0.0 {
            break;
        }
        let by = |v: f64| if v <= 0.0 { 0 } else { (v * 0.5).ceil() as usize };
        if worst <= 0.0 {
            let d = by(corners);
            (l, t, r, b) = (l + d, t + d, r - d, b - d);
        } else {
            (l, r, t, b) = (l + by(sides[0]), r - by(sides[1]), t + by(sides[2]), b - by(sides[3]));
        }
    }
    raw::Region { x: l, y: t, w: r + 1 - l, h: b + 1 - t }
}

fn warnings(motion: &[Breathing], gain: &[[f32; 3]], lost: Vec<usize>, moved: &Moved, gaps: &[(usize, usize)], used: &[usize]) -> Vec<Warning> {
    let mut out = Vec::new();
    // the field of view follows the focus: a clear turn in it is a turn of the focus
    let s: Vec<f64> = used.iter().map(|&i| motion[i].scale()).collect();
    let (lo, hi) = s.iter().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    if hi - lo > 0.004 && s.len() > 3 {
        let ends = (s[0].min(s[s.len() - 1]), s[0].max(s[s.len() - 1]));
        let (over, under) = (hi - ends.1, ends.0 - lo);
        if over.max(under) > 0.25 * (hi - lo) {
            let k = if over > under { s.iter().position(|v| *v == hi) } else { s.iter().position(|v| *v == lo) };
            out.push(Warning::Direction { frame: used[k.unwrap_or(0)] });
        }
    }
    if !lost.is_empty() {
        out.push(Warning::Alignment { frames: lost });
    }
    if let Some((i, ev)) = used.iter().map(|&i| (i, -gain[i][1].log2())).max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())) {
        if ev.abs() > 0.35 {
            out.push(Warning::Brightness { frame: i, ev });
        }
    }
    if moved.share > 0.0 {
        out.push(Warning::Movement { share: moved.share });
    }
    out.extend(gaps.iter().map(|g| Warning::Gap { before: g.0, after: g.1 }));
    out
}
