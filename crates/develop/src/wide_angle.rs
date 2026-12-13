//! Wide-angle correction: eases the stretching of objects near the edges of ultra-wide rectilinear photos.
//!
//! The core is the General Pannini projection (Sharpless, Postle, German, "Pannini: A New Projection for Rendering
//! Wide Angle Perspective Images", Computational Aesthetics 2010; PanoTools/Hugin "General Panini", compression `d`).
//! Background and prior art: Zorin & Barr, "Correction of geometric perceptual distortions in pictures", SIGGRAPH 1995.
//!
//! The mapping is **separable by axis**: the horizontal mode uses a vertical cylinder (verticals stay vertical and
//! straight), the vertical mode a horizontal one, "both" chains the two. The optional per-side fine controls compress
//! each axis on its own with a one-dimensional curve (x for left/right, y for top/bottom); nothing here rescales the
//! distance to a centre point.
//!
//! Coordinates: the rectified (perspective-corrected, lens-corrected) image, in pixels, around the image centre and in
//! the axes of the straightened crop. Normalised by the focal length in pixels, a rectilinear point is `(tan φ, …)`.
//!
//! General Pannini (horizontal), rectilinear `(x, y)` → output `(X, Y)`:
//! `φ = atan x`, `S = (d + 1) / (d + cos φ)`, `X = S · sin φ`, `Y = S · y · cos φ`; `d = 0` is the identity.
//! The inverse solves `X (d + c) = (d + 1) · sin φ` for `c = cos φ` (a quadratic, see [`pannini_inv`]).

use serde::{Deserialize, Serialize};

/// Diagonal of the 35 mm frame in mm (the crop factor refers to it).
pub const DIAG_35MM: f32 = 43.266_6;
/// Strongest per-side compression: at 100 % the slope at the edge falls to `1 − EDGE_MAX`.
pub const EDGE_MAX: f32 = 0.6;
/// Share of the half image (from the centre) that the per-side controls leave unchanged.
pub const EDGE_START: f32 = 0.4;

/// Direction of the Pannini compression.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// vertical cylinder: compresses towards the left and right edges, verticals stay straight
    #[default]
    Horizontal,
    /// horizontal cylinder: compresses towards the top and bottom edges
    Vertical,
    /// both cylinders one after the other
    Both,
}

/// Settings of the wide-angle correction (part of the develop settings; left out of the stored JSON while default).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WideAngle {
    /// section switch: off keeps the values but does nothing
    #[serde(skip_serializing_if = "is_false")]
    pub on: bool,
    /// Pannini compression d, 0 … 1 (0 = rectilinear, 1 = Pannini)
    #[serde(skip_serializing_if = "is_zero")]
    pub amount: f32,
    #[serde(skip_serializing_if = "is_horizontal")]
    pub direction: Direction,
    /// extra compression towards each edge, 0 … 1
    #[serde(skip_serializing_if = "is_zero")]
    pub left: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub right: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub top: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub bottom: f32,
    /// field of view as a 35 mm equivalent focal length in mm (from EXIF or entered); 0 = unknown
    #[serde(skip_serializing_if = "is_zero")]
    pub focal35: f32,
}

fn is_false(v: &bool) -> bool {
    !*v
}
fn is_zero(v: &f32) -> bool {
    *v == 0.0
}
fn is_horizontal(d: &Direction) -> bool {
    *d == Direction::Horizontal
}

fn ok(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

impl WideAngle {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Does it change the image? (switched on, with a known field of view and a strength or a side above 0)
    pub fn is_active(&self) -> bool {
        self.on && self.focal35 > 0.0 && self.focal35.is_finite() && (self.amount > 0.0 || self.sides().iter().any(|v| *v > 0.0))
    }

    fn sides(&self) -> [f32; 4] {
        [self.left, self.right, self.top, self.bottom].map(|v| ok(v).clamp(0.0, 1.0))
    }

    /// Values back to neutral, the field of view stays.
    pub fn reset_values(&mut self) {
        *self = Self { focal35: self.focal35, ..Self::default() };
    }
}

/// Focal length in pixels of an image `ow` × `oh` for a 35 mm equivalent focal length (by the diagonal).
pub fn focal_px(focal35: f32, ow: f32, oh: f32) -> f32 {
    focal35 / DIAG_35MM * ow.hypot(oh)
}

/// Horizontal field of view in degrees of an image `ow` × `oh` (for the panel).
pub fn horizontal_fov(focal35: f32, ow: f32, oh: f32) -> f32 {
    2.0 * (ow / 2.0 / focal_px(focal35, ow, oh)).atan().to_degrees()
}

/// General Pannini, horizontal: rectilinear (normalised) → output.
pub fn pannini_fwd(d: f32, p: [f32; 2]) -> [f32; 2] {
    let phi = p[0].atan();
    let (s, c) = phi.sin_cos();
    let k = (d + 1.0) / (d + c);
    [k * s, k * p[1] * c]
}

/// Inverse of [`pannini_fwd`]; `None` beyond 90° from the axis (no rectilinear point exists there). Computed in f64:
/// `sin φ = √(1 − cos² φ)` cancels near the centre.
pub fn pannini_inv(d: f32, q: [f32; 2]) -> Option<[f32; 2]> {
    let (d, x, y) = (d as f64, q[0] as f64, q[1] as f64);
    let a = x / (d + 1.0);
    let a2 = a * a;
    let c = (-a2 * d + (1.0 + a2 * (1.0 - d * d)).max(0.0).sqrt()) / (a2 + 1.0);
    if !(c > 1e-4) {
        return None;
    }
    let s = (1.0 - c * c).max(0.0).sqrt().copysign(x);
    let k = (d + 1.0) / (d + c);
    Some([(s / c) as f32, (y / (k * c)) as f32])
}

/// Per-side curve on `u ≥ 0` (share of the half image): identity up to [`EDGE_START`], then the slope falls smoothly
/// (smoothstep) to `1 − k` at the edge and stays there. Strictly increasing for `k < 1`.
pub fn edge_curve(u: f32, k: f32) -> f32 {
    let t0 = EDGE_START;
    if u <= t0 || k <= 0.0 {
        return u;
    }
    let w = 1.0 - t0;
    if u <= 1.0 {
        let v = (u - t0) / w;
        u - k * w * (v * v * v - 0.5 * v * v * v * v)
    } else {
        u - k * w * 0.5 - k * (u - 1.0)
    }
}

/// Inverse of [`edge_curve`] (Newton from the left; the curve is concave above [`EDGE_START`], so it converges
/// monotonically).
pub fn edge_curve_inv(t: f32, k: f32) -> f32 {
    if t <= EDGE_START || k <= 0.0 {
        return t;
    }
    let mut u = t;
    for _ in 0..12 {
        let f = edge_curve(u, k) - t;
        let v = ((u - EDGE_START) / (1.0 - EDGE_START)).clamp(0.0, 1.0);
        let slope = 1.0 - k * v * v * (3.0 - 2.0 * v);
        let step = f / slope.max(1e-3);
        u -= step;
        if step.abs() < 1e-6 {
            break;
        }
    }
    u
}

/// Prepared mapping for one image (copyable, part of [`crate::geometry::Frame`]).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Map {
    /// focal length in pixels
    f: f32,
    /// Pannini compression and direction (`d = 0`: none)
    d: f32,
    dir: Direction,
    /// per-side compression: left, right, top, bottom (already × [`EDGE_MAX`])
    k: [f32; 4],
    /// half extents of the image in the output along the centre lines (pixels), for the per-side curves
    ex: f32,
    ey: f32,
    /// image centre and axes of the straightened crop
    cx: f32,
    cy: f32,
    sin: f32,
    cos: f32,
}

impl Map {
    /// The mapping for an upright image `ow` × `oh` straightened by `angle` degrees; `None` when it changes nothing.
    pub fn new(w: &WideAngle, ow: f32, oh: f32, angle: f32) -> Option<Self> {
        if !w.is_active() || !(ow > 1.0 && oh > 1.0) {
            return None;
        }
        let d = ok(w.amount).clamp(0.0, 1.0);
        let k = w.sides().map(|v| v * EDGE_MAX);
        let (sin, cos) = ok(angle).to_radians().sin_cos();
        let mut m = Self { f: focal_px(w.focal35.clamp(1.0, 2000.0), ow, oh), d, dir: w.direction, k, ex: 1.0, ey: 1.0, cx: ow / 2.0, cy: oh / 2.0, sin, cos };
        let px = m.pannini([ow / 2.0, 0.0]);
        let py = m.pannini([0.0, oh / 2.0]);
        m.ex = px[0].abs().max(1.0);
        m.ey = py[1].abs().max(1.0);
        Some(m)
    }

    /// Pannini part, local pixels (crop axes, around the centre): rectilinear → output.
    fn pannini(&self, l: [f32; 2]) -> [f32; 2] {
        if self.d == 0.0 {
            return l;
        }
        let n = [l[0] / self.f, l[1] / self.f];
        let h = |p: [f32; 2]| pannini_fwd(self.d, p);
        let v = |p: [f32; 2]| {
            let q = pannini_fwd(self.d, [p[1], p[0]]);
            [q[1], q[0]]
        };
        let q = match self.dir {
            Direction::Horizontal => h(n),
            Direction::Vertical => v(n),
            Direction::Both => v(h(n)),
        };
        [q[0] * self.f, q[1] * self.f]
    }

    fn pannini_back(&self, q: [f32; 2]) -> Option<[f32; 2]> {
        if self.d == 0.0 {
            return Some(q);
        }
        let n = [q[0] / self.f, q[1] / self.f];
        let h = |p: [f32; 2]| pannini_inv(self.d, p);
        let v = |p: [f32; 2]| pannini_inv(self.d, [p[1], p[0]]).map(|r| [r[1], r[0]]);
        let r = match self.dir {
            Direction::Horizontal => h(n)?,
            Direction::Vertical => v(n)?,
            Direction::Both => h(v(n)?)?,
        };
        Some([r[0] * self.f, r[1] * self.f])
    }

    fn edges(&self, q: [f32; 2], inverse: bool) -> [f32; 2] {
        let one = |x: f32, e: f32, k: f32| {
            let u = x.abs() / e;
            let g = if inverse { edge_curve_inv(u, k) } else { edge_curve(u, k) };
            (g * e).copysign(x)
        };
        let kx = if q[0] < 0.0 { self.k[0] } else { self.k[1] };
        let ky = if q[1] < 0.0 { self.k[2] } else { self.k[3] };
        [one(q[0], self.ex, kx), one(q[1], self.ey, ky)]
    }

    /// Rectified image → corrected image (pixels). Always defined.
    pub fn from_rect(&self, p: [f32; 2]) -> [f32; 2] {
        let (dx, dy) = (p[0] - self.cx, p[1] - self.cy);
        let l = [self.cos * dx + self.sin * dy, -self.sin * dx + self.cos * dy];
        let o = self.edges(self.pannini(l), false);
        [self.cx + self.cos * o[0] - self.sin * o[1], self.cy + self.sin * o[0] + self.cos * o[1]]
    }

    /// Corrected image → rectified image (pixels); far outside (1e9) where no rectilinear point exists.
    pub fn to_rect(&self, p: [f32; 2]) -> [f32; 2] {
        let (dx, dy) = (p[0] - self.cx, p[1] - self.cy);
        let l = [self.cos * dx + self.sin * dy, -self.sin * dx + self.cos * dy];
        let Some(r) = self.pannini_back(self.edges(l, true)) else { return [1e9, 1e9] };
        [self.cx + self.cos * r[0] - self.sin * r[1], self.cy + self.sin * r[0] + self.cos * r[1]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(amount: f32, dir: Direction) -> WideAngle {
        WideAngle { on: true, amount, direction: dir, focal35: 14.0, ..Default::default() }
    }

    #[test]
    fn zero_is_identity_and_default_is_inactive() {
        assert!(Map::new(&WideAngle::default(), 6000.0, 4000.0, 0.0).is_none());
        assert!(Map::new(&WideAngle { on: true, focal35: 14.0, ..Default::default() }, 6000.0, 4000.0, 0.0).is_none());
        // switched off: values kept, nothing happens
        assert!(Map::new(&WideAngle { on: false, ..wide(1.0, Direction::Both) }, 6000.0, 4000.0, 0.0).is_none());
        // unknown field of view: nothing happens
        assert!(Map::new(&WideAngle { focal35: 0.0, ..wide(1.0, Direction::Both) }, 6000.0, 4000.0, 0.0).is_none());
        for p in [[0.3, -0.7], [1.5, 2.0], [-3.0, 0.1]] {
            let q = pannini_fwd(0.0, p);
            assert!((q[0] - p[0]).abs() < 1e-5 && (q[1] - p[1]).abs() < 1e-5, "{p:?} {q:?}");
        }
        assert_eq!(serde_json::to_string(&WideAngle::default()).unwrap(), "{}");
    }

    #[test]
    fn round_trip_all_directions_and_sides() {
        for dir in [Direction::Horizontal, Direction::Vertical, Direction::Both] {
            for (amount, sides) in [(1.0, 0.0), (0.5, 0.0), (0.0, 1.0), (0.7, 0.6)] {
                let w = WideAngle { left: sides, right: sides * 0.5, top: sides, bottom: sides * 0.3, ..wide(amount, dir) };
                for angle in [0.0, 4.5] {
                    let m = Map::new(&w, 6000.0, 4000.0, angle).unwrap();
                    let mut worst = 0.0f32;
                    for y in 0..=20 {
                        for x in 0..=20 {
                            let p = [x as f32 * 300.0, y as f32 * 200.0];
                            let b = m.to_rect(m.from_rect(p));
                            worst = worst.max((b[0] - p[0]).abs()).max((b[1] - p[1]).abs());
                        }
                    }
                    assert!(worst < 0.02, "{dir:?} {amount} {sides} {angle}: {worst} px");
                }
            }
        }
    }

    /// Horizontal mode: a vertical line stays vertical (x depends on x only), the centre and the centre lines stay.
    #[test]
    fn horizontal_keeps_verticals_and_centre() {
        let w = WideAngle { left: 0.8, right: 0.4, ..wide(1.0, Direction::Horizontal) };
        let m = Map::new(&w, 6000.0, 4000.0, 0.0).unwrap();
        let c = m.from_rect([3000.0, 2000.0]);
        assert!((c[0] - 3000.0).abs() < 1e-3 && (c[1] - 2000.0).abs() < 1e-3);
        for x in [100.0, 900.0, 2400.0, 5100.0, 5990.0] {
            let xs: Vec<f32> = [0.0, 700.0, 2000.0, 3500.0, 4000.0].iter().map(|&y| m.from_rect([x, y])[0]).collect();
            assert!(xs.iter().all(|v| (v - xs[0]).abs() < 1e-2), "x {x}: {xs:?}");
        }
        // the centre row stays a straight horizontal line
        for x in [0.0, 1000.0, 5000.0, 6000.0] {
            assert!((m.from_rect([x, 2000.0])[1] - 2000.0).abs() < 1e-3);
        }
        // the edges are compressed towards the centre, the left more than the right (stronger side)
        let l = 3000.0 - m.from_rect([0.0, 2000.0])[0];
        let r = m.from_rect([6000.0, 2000.0])[0] - 3000.0;
        assert!(l < 3000.0 && r < 3000.0 && l < r, "{l} {r}");
        // near the centre (inside EDGE_START) only Pannini acts: the scale there is ≈ 1
        let s = m.from_rect([3010.0, 2000.0])[0] - 3000.0;
        assert!((s - 10.0).abs() < 0.01, "{s}");
    }

    /// Vertical mode: horizontals stay horizontal.
    #[test]
    fn vertical_keeps_horizontals() {
        let m = Map::new(&wide(1.0, Direction::Vertical), 4000.0, 6000.0, 0.0).unwrap();
        for y in [50.0, 1500.0, 5900.0] {
            let ys: Vec<f32> = [0.0, 1000.0, 2000.0, 4000.0].iter().map(|&x| m.from_rect([x, y])[1]).collect();
            assert!(ys.iter().all(|v| (v - ys[0]).abs() < 1e-2), "{ys:?}");
        }
    }

    /// Per-side controls act on their own axis only: "top" never moves points in x.
    #[test]
    fn sides_are_axis_separate() {
        let w = WideAngle { top: 1.0, ..wide(0.0, Direction::Horizontal) };
        let m = Map::new(&w, 6000.0, 4000.0, 0.0).unwrap();
        for p in [[100.0, 100.0], [5000.0, 300.0], [3000.0, 3900.0]] {
            assert!((m.from_rect(p)[0] - p[0]).abs() < 1e-3);
        }
        assert!(m.from_rect([3000.0, 0.0])[1] > 50.0, "top compressed");
        assert!((m.from_rect([3000.0, 4000.0])[1] - 4000.0).abs() < 1e-3, "bottom untouched");
    }

    #[test]
    fn edge_curve_monotone_and_invertible() {
        for k in [0.0, 0.3, EDGE_MAX] {
            let mut last = -1.0;
            for i in 0..=300 {
                let u = i as f32 / 200.0;
                let g = edge_curve(u, k);
                assert!(g > last);
                last = g;
                assert!((edge_curve_inv(g, k) - u).abs() < 1e-4, "{k} {u}");
            }
        }
    }

    #[test]
    fn beyond_ninety_degrees_is_outside() {
        let m = Map::new(&wide(1.0, Direction::Horizontal), 6000.0, 4000.0, 0.0).unwrap();
        let far = m.to_rect([3000.0 + 1e6, 2000.0]);
        assert!(far[0] > 1e8);
    }

    #[test]
    fn field_of_view_from_focal_length() {
        // 14 mm on a 3:2 full-frame sensor: about 104° horizontally
        let fov = horizontal_fov(14.0, 6000.0, 4000.0);
        assert!((fov - 104.3).abs() < 0.5, "{fov}");
    }
}
