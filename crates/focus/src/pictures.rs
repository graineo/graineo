//! The frames of a stack small, for the early picture of a result: the sharpest coefficients of those that take part. It
//! is there long before the full resolution, and again right after another choice of frames.

use crate::fuse::Method;
use crate::growing::Layers;
use crate::plan::Plan;
use crate::survey::Survey;
use half::f16;
use merge_core::frames::Frame;
use merge_core::render::binned_rgb;
use merge_core::{profile, Control, Error, Merged};
use rayon::prelude::*;
use std::sync::Arc;

/// Longest edge of the early picture.
const EDGE: usize = 1600;
/// Most memory all pictures of a stack take (bytes): 28 frames of 24 MP at the full edge, a stack of 100 at half of it.
const ROOM: usize = 256 << 20;

/// How the pictures come from the sensor.
#[derive(Clone, Copy)]
pub(crate) struct Size {
    pub w: usize,
    pub h: usize,
    /// proxy pixels per pixel and side
    pub by: usize,
    /// sensor pixels per pixel and side
    pub px: usize,
}

/// Linear white-balanced colour of every frame as it lies on the sensor.
pub(crate) struct Pictures {
    pub size: Size,
    pub frames: Vec<Arc<Vec<[f16; 3]>>>,
}

impl Size {
    /// For the frame `f` of a stack of `n`.
    fn of(f: &Frame, n: usize) -> Size {
        let mut by = 1;
        while f.g.w.max(f.g.h) / by > EDGE || (f.g.w / by) * (f.g.h / by) * size_of::<[f16; 3]>() * n > ROOM {
            by += 1;
        }
        Size { w: f.g.w / by, h: f.g.h / by, by, px: by * f.pf }
    }

    pub fn take(&self, f: &Frame, wb: [f32; 3]) -> Vec<[f16; 3]> {
        let rgb = binned_rgb(f, wb);
        let (w, by, pw) = (self.w, self.by, f.g.w);
        (0..w * self.h)
            .into_par_iter()
            .map(|i| {
                let mut s = [0f32; 3];
                for y in 0..by {
                    for p in &rgb[((i / w) * by + y) * pw + (i % w) * by..][..by] {
                        for c in 0..3 {
                            s[c] += p[c];
                        }
                    }
                }
                s.map(|v| f16::from_f32(v / (by * by) as f32))
            })
            .collect()
    }
}

impl Pictures {
    pub fn of(f: &Frame, n: usize) -> Pictures {
        Pictures { size: Size::of(f, n), frames: vec![Default::default(); n] }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn bytes(&self) -> u64 {
        self.frames.iter().map(|f| size_of_val(&f[..]) as u64).sum()
    }
}

impl Survey {
    /// Sensor pixels per pixel and side of the small pictures.
    pub(crate) fn picture_px(&self) -> Option<usize> {
        self.pictures.as_ref().map(|p| p.size.px)
    }

    /// A small merge of the frames `plan` (made from this survey) uses, showing the same part of the picture; `None`:
    /// the survey was made without pictures.
    pub fn preview(&self, plan: &Plan, ctl: &Control) -> Result<Option<Merged>, Error> {
        let Some(p) = &self.pictures else { return Ok(None) };
        profile("plan preview", || self.merge_small(p, plan, ctl)).map(Some)
    }

    fn merge_small(&self, p: &Pictures, plan: &Plan, ctl: &Control) -> Result<Merged, Error> {
        let Size { w, h, px, .. } = p.size;
        let mut layers = Layers::new(p.size, (self.w, self.h), self.noise);
        let used = plan.used();
        for (k, &i) in used.iter().enumerate() {
            ctl.report(k as f32 / used.len() as f32);
            ctl.check()?;
            layers.add(&p.frames[i], &self.motion[i], self.gain[i], ctl)?;
        }
        let area = plan.area;
        let (x0, y0) = (area.x / px, area.y / px);
        let (cw, ch) = ((area.w / px).min(w - x0).max(1), (area.h / px).min(h - y0).max(1));
        let v = layers.picture((x0, y0), (cw, ch));
        Ok(Merged { px: v, w: cw, h: ch, noise: plan.noise_of(&Method::Auto) })
    }
}
