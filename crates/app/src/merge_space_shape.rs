//! Geometry of the room of the merge area (`merge_space.rs`): where the sheets stand for a distance between them, and
//! how that comes to the screen. Pure; lengths in widths of the photo, z grows away from the eye, 0 = middle of the cube.

use eframe::egui;
use egui::{Pos2, Rect, Vec2};
use std::ops::RangeInclusive;

/// The eye in front of the middle.
const EYE: f32 = 3.0;
/// Depth of the cube with the sheets apart (at most) and pushed together, and distance of two neighbours at most.
const APART: f32 = 0.64;
const TOGETHER: f32 = 0.42;
const GAP: f32 = 0.34;
/// So many sheets are told apart; longer stacks share them.
const SHEETS: usize = 10;
/// How far the view turns: there is nothing behind the sheets.
const YAW: RangeInclusive<f32> = -62.0..=62.0;
const PITCH: RangeInclusive<f32> = -38.0..=38.0;

pub(crate) fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// How the user turned it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
}

impl Default for View {
    fn default() -> View {
        View { yaw: -38.0, pitch: 14.0, zoom: 1.0 }
    }
}

impl View {
    pub fn turn(&mut self, by: Vec2) {
        self.yaw = (self.yaw - by.x).clamp(*YAW.start(), *YAW.end());
        self.pitch = (self.pitch + by.y).clamp(*PITCH.start(), *PITCH.end());
    }

    /// On the way from the photo seen from the front (0) to this view (1).
    fn opened(&self, t: f32) -> View {
        View { yaw: self.yaw * t, pitch: self.pitch * t, zoom: mix(1.0, self.zoom, t) }
    }
}

/// Which frames share a sheet while they are apart.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Slabs {
    /// slab of each frame (one left out: that of its neighbour)
    of: Vec<usize>,
    count: usize,
    /// first and last frame in use
    ends: [f32; 2],
}

impl Slabs {
    pub fn new(n: usize, used: &[usize]) -> Slabs {
        let count = used.len().min(SHEETS).max(1);
        let slab = |i: usize| used.partition_point(|u| *u <= i).saturating_sub(1) * count / used.len().max(1);
        let end = |i: Option<&usize>| i.copied().unwrap_or(0) as f32;
        Slabs { of: (0..n).map(slab).collect(), count, ends: [end(used.first()), end(used.last())] }
    }

    /// Which sheet a depth goes to when the frames from `range` are in use.
    pub fn share(at: f32, [first, last]: [f32; 2]) -> usize {
        let (first, last) = (first.round(), last.round());
        let count = (last - first + 1.0).max(1.0);
        (((at.round() - first) * (SHEETS as f32).min(count) / count).max(0.0) as usize).min(SHEETS - 1)
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn of(&self, frame: usize) -> usize {
        self.of.get(frame).copied().unwrap_or(0)
    }

    /// −0.5 … 0.5: the place of a frame (or between two) by itself.
    fn own(&self, at: f32) -> f32 {
        let [a, b] = self.ends;
        if b > a { ((at - a) / (b - a)).clamp(0.0, 1.0) - 0.5 } else { 0.0 }
    }

    /// The place of a slab.
    fn shared(&self, slab: usize) -> f32 {
        if self.count() > 1 { slab as f32 / (self.count() - 1) as f32 - 0.5 } else { 0.0 }
    }
}

/// The cube for one moment.
pub(crate) struct Shape<'a> {
    slabs: &'a Slabs,
    /// signed: negative when the first frame is the far one
    deep: f32,
    /// 0 the frames of a slab lie together, 1 each stands at its own place
    pub fanned: f32,
    /// 0 flat sheets, 1 all on the surface the depth map tells
    pub bent: f32,
}

impl<'a> Shape<'a> {
    /// `spacing`: 1 apart, 0 together. `open`: 0 the flat photo, 1 the cube.
    pub fn new(slabs: &'a Slabs, spacing: f32, open: f32, near_first: bool) -> Shape<'a> {
        let apart = APART.min(GAP * slabs.count().saturating_sub(1) as f32).max(TOGETHER);
        let deep = mix(TOGETHER, apart, spacing) * open;
        Shape { slabs, deep: if near_first { deep } else { -deep }, fanned: 1.0 - smooth(0.4, 0.95, spacing), bent: 1.0 - smooth(0.0, 0.7, spacing) }
    }

    /// Where frame `at` stands by itself.
    pub fn own(&self, at: f32) -> f32 {
        self.slabs.own(at) * self.deep
    }

    /// Where the flat sheet of `frame` stands; `lifted` (0 … 1) out of its slab to its own place.
    pub fn flat(&self, frame: usize, lifted: f32) -> f32 {
        mix(self.slabs.shared(self.slabs.of(frame)) * self.deep, self.own(frame as f32), self.fanned.max(lifted))
    }

    /// All `n` frames as they stand, the far one first. (One lifted out of its slab may pass others of that slab.)
    pub fn far_to_near(&self, n: usize, lifted: impl Fn(usize) -> f32) -> Vec<usize> {
        let z: Vec<f32> = (0..n).map(|i| self.flat(i, lifted(i))).collect();
        let mut order: Vec<usize> = if self.deep < 0.0 { (0..n).collect() } else { (0..n).rev().collect() };
        order.sort_by(|a, b| z[*b].total_cmp(&z[*a]));
        order
    }

    /// A place of a sheet that stands at `flat` and was made sharp by frame `at`.
    pub fn place(&self, flat: f32, at: f32) -> f32 {
        mix(flat, self.own(at), self.bent)
    }

    /// Corners of the cube.
    fn corners(&self, high: f32) -> [[f32; 3]; 8] {
        std::array::from_fn(|i| {
            let side = |bit: usize| if i >> bit & 1 == 1 { 0.5 } else { -0.5 };
            [side(0), side(1) * high, side(2) * self.deep]
        })
    }
}

/// From the cube to the screen.
pub(crate) struct Camera {
    center: Pos2,
    width: f32,
    yaw: (f32, f32),
    pitch: (f32, f32),
}

impl Camera {
    pub fn new(center: Pos2, width: f32, v: &View) -> Camera {
        Camera { center, width, yaw: v.yaw.to_radians().sin_cos(), pitch: v.pitch.to_radians().sin_cos() }
    }

    /// The whole cube within `room`; while it opens on the way from the photo at `photo`.
    pub fn fitted(shape: &Shape, high: f32, view: &View, room: Rect, photo: Rect, open: f32) -> Camera {
        let corners = shape.corners(high);
        let bounds = |v: &View| {
            let c = Camera::new(Pos2::ZERO, 1.0, v);
            corners.iter().fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(c.project(*p), c.project(*p))))
        };
        let fit = |b: Rect| (room.width() / b.width()).min(room.height() / b.height());
        let now = view.opened(open);
        let seen = bounds(&now);
        // (turning does not change the size unless something would run out)
        let width = fit(bounds(&View::default())).min(fit(seen)) * now.zoom;
        let center = room.center() - seen.center().to_vec2() * width;
        Camera::new(photo.center().lerp(center, open), mix(photo.width(), width, open), &now)
    }

    /// Moved so that `p` comes `by` (0 … 1) of the way to `to`.
    pub fn towards(mut self, p: [f32; 3], to: Pos2, by: f32) -> Camera {
        self.center += (to - self.project(p)) * by;
        self
    }

    pub fn project(&self, [x, y, z]: [f32; 3]) -> Pos2 {
        let ((sy, cy), (sp, cp)) = (self.yaw, self.pitch);
        let (x, z) = (x * cy + z * sy, z * cy - x * sy);
        let (y, z) = (y * cp - z * sp, y * sp + z * cp);
        self.center + Vec2::new(x, y) * (self.width * EYE / (EYE + z))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slabs(n: usize) -> Slabs {
        Slabs::new(n, &(0..n).collect::<Vec<_>>())
    }

    #[test]
    fn long_stacks_share_sheets_and_short_ones_do_not() {
        for n in [1, 2, 9, 21, 80, 200] {
            let s = slabs(n);
            assert_eq!(s.count(), n.min(SHEETS));
            assert_eq!((s.of[0], s.of[n - 1]), (0, s.count() - 1));
            assert!(s.of.windows(2).all(|p| p[1] == p[0] || p[1] == p[0] + 1));
        }
        assert_eq!(Slabs::new(5, &[0, 1, 4]).of, [0, 1, 1, 1, 2]);
    }

    #[test]
    fn a_lifted_frame_stays_between_the_slabs_beside_its_own() {
        for n in [3, 21, 80] {
            let s = slabs(n);
            for (spacing, near_first) in [(0.0, true), (0.3, true), (0.7, false), (1.0, true), (1.0, false)] {
                let shape = Shape::new(&s, spacing, 1.0, near_first);
                for lifted in 0..n {
                    let lift = |i: usize| (i == lifted) as u8 as f32;
                    let order = shape.far_to_near(n, lift);
                    assert!(order.windows(2).all(|p| shape.flat(p[0], lift(p[0])) >= shape.flat(p[1], lift(p[1]))));
                    let mut slabs: Vec<usize> = order.iter().map(|i| s.of(*i)).collect();
                    slabs.dedup();
                    if near_first {
                        slabs.reverse();
                    }
                    assert_eq!(slabs, (0..s.count()).collect::<Vec<_>>(), "{n} {spacing} {lifted}");
                }
            }
        }
    }

    #[test]
    fn pushed_together_all_sheets_lie_on_one_surface() {
        let s = slabs(30);
        let shape = Shape::new(&s, 0.0, 1.0, true);
        for at in [0.0, 7.5, 12.2, 29.0] {
            assert!((0..30).all(|i| (shape.place(shape.flat(i, 0.0), at) - shape.own(at)).abs() < 1e-6));
        }
        // and apart each is flat
        let shape = Shape::new(&s, 1.0, 1.0, true);
        assert_eq!(shape.place(shape.flat(9, 0.0), 3.0), shape.place(shape.flat(9, 0.0), 20.0));
    }

    #[test]
    fn the_cube_fits_however_it_is_turned() {
        let room = Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 500.0));
        let s = slabs(21);
        for spacing in [0.0, 0.5, 1.0] {
            let shape = Shape::new(&s, spacing, 1.0, true);
            for by in [Vec2::ZERO, egui::vec2(-300.0, 200.0), egui::vec2(300.0, -200.0)] {
                let mut v = View::default();
                v.turn(by);
                let c = Camera::fitted(&shape, 0.7, &v, room, room, 1.0);
                assert!(shape.corners(0.7).iter().all(|p| room.expand(0.5).contains(c.project(*p))), "{spacing} {by:?}");
            }
        }
    }

    #[test]
    fn it_opens_out_of_the_photo_as_it_stands() {
        let photo = Rect::from_min_size(egui::pos2(30.0, 40.0), egui::vec2(600.0, 400.0));
        let s = slabs(21);
        let c = Camera::fitted(&Shape::new(&s, 0.0, 0.0, true), 400.0 / 600.0, &View::default(), photo.shrink(50.0), photo, 0.0);
        assert!(c.project([-0.5, -1.0 / 3.0, 0.0]).distance(photo.min) < 0.01 && c.project([0.5, 1.0 / 3.0, 0.0]).distance(photo.max) < 0.01);
    }
}
