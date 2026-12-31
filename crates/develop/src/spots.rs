//! Spot retouching ("spot removal": heal and clone) and red-eye correction on the fully developed output.
//! Coordinates refer to the unrotated, uncropped image (0…1 in width and height), radii to the image width, as
//! Lightroom stores them. Computed with the `retouch` core (Poisson healing) in linear light.
use crate::{Rgb16, Settings, View};
use crate::srgb16::{linear_lut, to_linear, to_srgb16};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// A spot: around `center` with `radius` (fraction of the image width), healed or copied from `source`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    /// Clone instead of heal
    pub clone: bool,
    pub center: [f32; 2],
    pub source: [f32; 2],
    pub radius: f32,
    pub opacity: f32,
}

/// A red pupil: ellipse around `center` with semi-axes `size` (fraction of the image width) and rotation `angle` (radians).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RedEye {
    pub center: [f32; 2],
    pub size: [f32; 2],
    pub angle: f32,
    /// Correction strength 0…1
    pub density: f32,
    /// Additional darkening of the pupil 0…1
    pub darken: f32,
}

/// A removed object: the area around `center` (radius as a fraction of the image width) is replaced by a patch an
/// inpainting model computed (LaMa, in the app); the patch covers `region` (x, y, w, h, 0…1 of the image) and is stored
/// in the library under its content name (`sha256:…`). Rendering blends it in with Poisson healing, so that its
/// brightness and colour follow the surroundings of this stage. The fill is invented content, not a photograph.
///
/// Since 1.7 the area can also be painted: `strokes` (brush strokes, painting and erasing) then replace the circle;
/// `center` and `radius` hold the circle around the painted area (hit tests, older versions of the app). Without
/// strokes the removal is the circle as before and renders unchanged.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Removal {
    pub center: [f32; 2],
    pub radius: f32,
    pub region: [f32; 4],
    /// content name of the stored patch (8-bit sRGB); empty while it is being computed
    pub patch: String,
    /// painted marking (empty: the circle `center`/`radius`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strokes: Vec<Stroke>,
}

/// A brush stroke of a painted removal: `points` (0…1 of the image width and height, like spot centres) and `radius`
/// (fraction of the image width); `erase` takes its area out of the marking again. Strokes act in their order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub points: Vec<[f32; 2]>,
    pub radius: f32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub erase: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Soft edge of painted strokes (as the circle of a removal: full weight up to 60 % of the radius).
pub const STROKE_HARDNESS: f32 = 0.6;

/// Most points of one stroke and most strokes of one removal (sanity limits far above what painting produces).
pub const STROKE_POINTS_MAX: usize = 20_000;
pub const STROKES_MAX: usize = 500;

/// A grid for [`stroke_weights`]: cell (i, j) samples the image pixel position `origin + (i + 0.5, j + 0.5) · step`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub origin: [f32; 2],
    pub step: f32,
    pub width: usize,
    pub height: usize,
}

/// Weight of a brush dab at `distance` from its centre line (smooth edge as `retouch::Mask::brush`).
fn dab_weight(distance: f32, radius: f32) -> f32 {
    if distance >= radius {
        0.0
    } else if distance <= radius * STROKE_HARDNESS {
        1.0
    } else {
        let t = (radius - distance) / (radius * (1.0 - STROKE_HARDNESS));
        t * t * (3.0 - 2.0 * t)
    }
}

/// The marking of painted `strokes` on `grid` (0…1 per cell) for an image of `image` pixels: painting takes the
/// maximum, erasing multiplies by (1 − its weight), in stroke order. `grow` widens the painting strokes (not the
/// erasing ones), e.g. for the area handed to the inpainting model.
pub fn stroke_weights(strokes: &[Stroke], image: [f32; 2], grid: Grid, grow: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; grid.width * grid.height];
    if grid.width == 0 || grid.height == 0 || !(grid.step > 0.0) || !image.iter().all(|v| *v > 0.0) {
        return out;
    }
    for st in strokes.iter().take(STROKES_MAX) {
        let r = st.radius * image[0] * if st.erase { 1.0 } else { grow };
        if st.points.is_empty() || !(r > 0.0) || !r.is_finite() {
            continue;
        }
        // in grid cells
        let pts: Vec<[f32; 2]> = st.points.iter().take(STROKE_POINTS_MAX).map(|p| [(p[0] * image[0] - grid.origin[0]) / grid.step - 0.5, (p[1] * image[1] - grid.origin[1]) / grid.step - 0.5]).collect();
        if pts.iter().flatten().any(|v| !v.is_finite()) {
            continue;
        }
        let rc = r / grid.step;
        let (lo, hi) = pts.iter().fold(([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]), |(lo, hi), p| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]));
        let clip = |v: f32, n: usize| (v.max(0.0) as usize).min(n);
        let (bx0, by0) = (clip((lo[0] - rc).floor(), grid.width), clip((lo[1] - rc).floor(), grid.height));
        let (bx1, by1) = (clip((hi[0] + rc).ceil() + 1.0, grid.width), clip((hi[1] + rc).ceil() + 1.0, grid.height));
        if bx1 <= bx0 || by1 <= by0 {
            continue;
        }
        let bw = bx1 - bx0;
        let mut cov = vec![0.0f32; bw * (by1 - by0)];
        let segments: Vec<[[f32; 2]; 2]> = if pts.len() == 1 { vec![[pts[0], pts[0]]] } else { pts.windows(2).map(|s| [s[0], s[1]]).collect() };
        for [a, b] in segments {
            let x0 = clip((a[0].min(b[0]) - rc).floor(), grid.width).max(bx0);
            let x1 = clip((a[0].max(b[0]) + rc).ceil() + 1.0, grid.width).min(bx1);
            let y0 = clip((a[1].min(b[1]) - rc).floor(), grid.height).max(by0);
            let y1 = clip((a[1].max(b[1]) + rc).ceil() + 1.0, grid.height).min(by1);
            let v = [b[0] - a[0], b[1] - a[1]];
            let vv = (v[0] * v[0] + v[1] * v[1]).max(f32::MIN_POSITIVE);
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = [x as f32, y as f32];
                    let t = (((p[0] - a[0]) * v[0] + (p[1] - a[1]) * v[1]) / vv).clamp(0.0, 1.0);
                    let d = (p[0] - a[0] - t * v[0]).hypot(p[1] - a[1] - t * v[1]);
                    let wgt = dab_weight(d, rc);
                    let c = &mut cov[(y - by0) * bw + x - bx0];
                    if wgt > *c {
                        *c = wgt;
                    }
                }
            }
        }
        for y in by0..by1 {
            let row = &cov[(y - by0) * bw..(y - by0 + 1) * bw];
            let o = &mut out[y * grid.width + bx0..y * grid.width + bx1];
            for (o, &c) in o.iter_mut().zip(row) {
                if st.erase {
                    *o *= 1.0 - c;
                } else if c > *o {
                    *o = c;
                }
            }
        }
    }
    out
}

/// Bounds of the painting strokes in image pixels `[x0, y0, x1, y1]` (radius `grow` times included); `None` without
/// painting strokes.
pub fn stroke_bounds(strokes: &[Stroke], image: [f32; 2], grow: f32) -> Option<[f32; 4]> {
    let mut b: Option<[f32; 4]> = None;
    for st in strokes.iter().filter(|s| !s.erase && s.radius > 0.0) {
        let r = st.radius * image[0] * grow;
        for p in &st.points {
            let (x, y) = (p[0] * image[0], p[1] * image[1]);
            let n = [x - r, y - r, x + r, y + r];
            b = Some(match b {
                None => n,
                Some(o) => [o[0].min(n[0]), o[1].min(n[1]), o[2].max(n[2]), o[3].max(n[3])],
            });
        }
    }
    b
}

impl Removal {
    /// A painted removal (patch still to be computed): the circle around the painting strokes as `center`/`radius`.
    pub fn painted(strokes: Vec<Stroke>) -> Removal {
        // in units of the image width and height alike (the circle only serves hit tests and older versions)
        let (center, radius) = match stroke_bounds(&strokes, [1.0, 1.0], 1.0) {
            Some(b) => ([((b[0] + b[2]) / 2.0).clamp(0.0, 1.0), ((b[1] + b[3]) / 2.0).clamp(0.0, 1.0)], ((b[2] - b[0]).hypot(b[3] - b[1]) / 2.0).max(0.001)),
            None => ([0.5, 0.5], 0.001),
        };
        Removal { center, radius, region: [0.0; 4], patch: String::new(), strokes }
    }

    /// The marking as strokes: the painted ones, or the circle as one dab.
    pub fn as_strokes(&self) -> Vec<Stroke> {
        if self.strokes.is_empty() {
            vec![Stroke { points: vec![self.center], radius: self.radius, erase: false }]
        } else {
            self.strokes.clone()
        }
    }
}

/// A stored patch: width, height, 8-bit sRGB (row-major RGB).
pub struct Patch {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

type PatchProvider = Box<dyn Fn(&str) -> Option<std::sync::Arc<Patch>> + Send + Sync>;
static PATCHES: std::sync::RwLock<Option<PatchProvider>> = std::sync::RwLock::new(None);

/// Set the resolver for removal patches (the program: from the library).
pub fn set_patch_provider(f: impl Fn(&str) -> Option<std::sync::Arc<Patch>> + Send + Sync + 'static) {
    *PATCHES.write().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
}

fn patch(id: &str) -> Option<std::sync::Arc<Patch>> {
    if id.is_empty() {
        return None;
    }
    PATCHES.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|p| p(id)).filter(|p| p.width > 0 && p.height > 0 && p.rgb.len() == p.width as usize * p.height as usize * 3)
}

/// The fills of the removals of one rendering, looked up once (a lookup is a database query and a decompression, and
/// the answer can differ between two lookups): the boxes to read and the solving of the retouch must agree on which
/// removals have a fill.
pub(crate) struct Fills(Vec<Option<std::sync::Arc<Patch>>>);

impl Fills {
    pub(crate) fn of(s: &Settings) -> Fills {
        Fills(s.removals.iter().map(|r| patch(&r.patch)).collect())
    }
}

pub fn active(s: &Settings) -> bool {
    s.view == View::Developed && (!s.spots.is_empty() || !s.red_eyes.is_empty() || s.removals.iter().any(|r| !r.patch.is_empty()))
}

/// Blend one removal into `lin` (linear RGB, `w × h`): the patch, resampled to its region, is the source of a Poisson
/// heal of the circle. `false`: patch missing or region outside. The healed samples are remembered
/// ([`crate::removal_memo`]): a rendering with the same samples in the region heals again without solving.
fn apply_removal(lin: &mut [f32], w: usize, h: usize, r: &Removal, fill: Option<&std::sync::Arc<Patch>>) -> bool {
    let Some(p) = fill else { return false };
    let x0 = (r.region[0] * w as f32).round().max(0.0) as usize;
    let y0 = (r.region[1] * h as f32).round().max(0.0) as usize;
    let rw = ((r.region[2] * w as f32).round() as usize).min(w.saturating_sub(x0));
    let rh = ((r.region[3] * h as f32).round() as usize).min(h.saturating_sub(y0));
    if rw < 8 || rh < 8 {
        return false;
    }
    let region = [x0, y0, rw, rh];
    let key = crate::removal_memo::key(lin, w, h, region, r);
    let healed = match crate::removal_memo::get(&key) {
        Some(known) => known,
        None => {
            let fresh = heal_removal(lin, [w, h], region, r, p).map(std::sync::Arc::new);
            crate::removal_memo::put(key, fresh.clone());
            fresh
        }
    };
    let Some(healed) = healed else { return false };
    let [hx, hy, hw, hh] = healed.rect;
    for y in 0..hh {
        let i = ((hy + y) * w + hx) * 3;
        lin[i..i + hw * 3].copy_from_slice(&healed.rgb[y * hw * 3..(y + 1) * hw * 3]);
    }
    true
}

/// The Poisson heal of removal `r` with fill `p` over `region` (x, y, w, h in pixels) of `lin` (linear RGB, `w`
/// pixels wide): the samples it changes (the marking's bounds; everything else in the region stays bit for bit), or
/// `None` when the marking lies at the border or the solver fails (the image stays as it is).
fn heal_removal(lin: &[f32], [w, h]: [usize; 2], region: [usize; 4], r: &Removal, p: &Patch) -> Option<crate::removal_memo::Healed> {
    crate::removal_memo::count_solve();
    let [x0, y0, rw, rh] = region;
    // working image: the region on the left, the resampled patch on the right
    let ww = 2 * rw;
    let mut work = vec![0.0f32; ww * rh * 3];
    let (pw, ph) = (p.width as usize, p.height as usize);
    for y in 0..rh {
        for x in 0..rw {
            let i = ((y0 + y) * w + x0 + x) * 3;
            let o = (y * ww + x) * 3;
            work[o..o + 3].copy_from_slice(&lin[i..i + 3]);
            let fx = ((x as f32 + 0.5) * pw as f32 / rw as f32 - 0.5).clamp(0.0, (pw - 1) as f32);
            let fy = ((y as f32 + 0.5) * ph as f32 / rh as f32 - 0.5).clamp(0.0, (ph - 1) as f32);
            let (ax, ay) = (fx as usize, fy as usize);
            let (bx, by) = ((ax + 1).min(pw - 1), (ay + 1).min(ph - 1));
            let (tx, ty) = (fx - ax as f32, fy - ay as f32);
            for c in 0..3 {
                let at = |x: usize, y: usize| to_linear((p.rgb[(y * pw + x) * 3 + c] as u16) * 257);
                let top = at(ax, ay) + (at(bx, ay) - at(ax, ay)) * tx;
                let bottom = at(ax, by) + (at(bx, by) - at(ax, by)) * tx;
                work[(y * ww + rw + x) * 3 + c] = top + (bottom - top) * ty;
            }
        }
    }
    let mask = if r.strokes.is_empty() {
        let (cx, cy) = (r.center[0] * w as f32 - x0 as f32, r.center[1] * h as f32 - y0 as f32);
        let radius = (r.radius * w as f32).max(2.0);
        retouch::Mask::circle([cx, cy], radius, 0.6).ok()?
    } else {
        painted_mask(&r.strokes, [w as f32, h as f32], [x0, y0], rw, rh)?
    };
    let image = retouch::Image::new(ww, rh, &work).ok()?;
    let options = retouch::Options { method: retouch::Method::Heal, ..Default::default() };
    // too close to the border of the image: left out like a spot
    let healed = retouch::compute(image, &mask, retouch::Source { dx: rw as i32, dy: 0 }, options).ok()?;
    // the solve writes only the mask's bounds; outside them the region keeps its samples bit for bit. Only the left
    // half (the region) goes back into the photo.
    let [mx, my, mw, mh] = healed.bounds();
    let keep = rw.saturating_sub(mx).min(mw);
    let mut rgb = Vec::with_capacity(keep * mh * 3);
    for row in healed.rgb().chunks_exact(mw * 3) {
        rgb.extend_from_slice(&row[..keep * 3]);
    }
    Some(crate::removal_memo::Healed { rect: [x0 + mx, y0 + my, keep, mh], rgb })
}

/// The mask of painted strokes inside the region `at` (pixels, `rw × rh`), in region coordinates. It keeps one pixel
/// from the region's border (the healing needs a border around it, the source sits right of the region); `None` when
/// nothing is painted inside.
fn painted_mask(strokes: &[Stroke], image: [f32; 2], at: [usize; 2], rw: usize, rh: usize) -> Option<retouch::Mask> {
    if rw < 3 || rh < 3 {
        return None;
    }
    // cell (i, j) samples pixel (x0 + i, y0 + j) as the circle of `retouch::Mask::brush` does
    let grid = Grid { origin: [at[0] as f32 - 0.5, at[1] as f32 - 0.5], step: 1.0, width: rw, height: rh };
    let wgt = stroke_weights(strokes, image, grid, 1.0);
    let (mut lo, mut hi) = ([usize::MAX; 2], [0usize; 2]);
    for y in 1..rh - 1 {
        for x in 1..rw - 1 {
            if wgt[y * rw + x] > 0.0 {
                lo = [lo[0].min(x), lo[1].min(y)];
                hi = [hi[0].max(x), hi[1].max(y)];
            }
        }
    }
    if lo[0] == usize::MAX {
        return None;
    }
    let (mw, mh) = (hi[0] - lo[0] + 1, hi[1] - lo[1] + 1);
    let mut sub = Vec::with_capacity(mw * mh);
    for y in lo[1]..=hi[1] {
        sub.extend(wgt[y * rw + lo[0]..=y * rw + hi[0]].iter().map(|v| v.clamp(0.0, 1.0)));
    }
    retouch::Mask::new(lo[0], lo[1], mw, mh, sub).ok()
}

pub fn apply(img: &mut Rgb16, s: &Settings) {
    if !active(s) {
        return;
    }
    let (w, h) = (img.width, img.height);
    if w < 8 || h < 8 {
        return;
    }
    let _step = on_processor();
    let lut = linear_lut();
    let mut lin: Vec<f32> = img.data.par_iter().map(|&v| lut[v as usize]).collect();
    if apply_linear(&mut lin, w, h, s) {
        // a sample the spots did not touch is still what the table gave, and the round trip is exact for every 16-bit
        // value (test in `srgb16`): only the changed ones are encoded
        img.data.par_iter_mut().zip(lin.par_iter()).for_each(|(o, &v)| {
            if v.to_bits() != lut[*o as usize].to_bits() {
                *o = to_srgb16(v);
            }
        });
    }
}

/// The same for encoded sRGB floats (wide-gamut display and export path; values may exceed 0…1).
pub fn apply_encoded(data: &mut [f32], w: usize, h: usize, s: &Settings) {
    if !active(s) || w < 8 || h < 8 || data.len() != w * h * 3 {
        return;
    }
    let _step = on_processor();
    let dec = |v: f32| if v.abs() <= 0.04045 { v / 12.92 } else { v.signum() * ((v.abs() + 0.055) / 1.055).powf(2.4) };
    let enc = |v: f32| if v.abs() <= 0.0031308 { v * 12.92 } else { v.signum() * (1.055 * v.abs().powf(1.0 / 2.4) - 0.055) };
    let mut lin: Vec<f32> = data.par_iter().map(|&v| dec(v)).collect();
    if apply_linear(&mut lin, w, h, s) {
        data.par_iter_mut().zip(lin.par_iter()).for_each(|(o, &v)| *o = enc(v));
    }
}

/// The retouching in the list of computing steps: refused by the card ([`crate::spots_card`]), or never offered to it.
fn on_processor() -> pools::compute_path::Step {
    use pools::compute_path::{on_processor, refusal, Cause};
    on_processor(pools::Stage::Retouch, Some(refusal(pools::Stage::Retouch).unwrap_or(Cause::Planned("picture held by the processor"))))
}

/// Spots, removals and red eyes on linear RGB; `true` if anything changed.
fn apply_linear(lin_ref: &mut Vec<f32>, w: usize, h: usize, s: &Settings) -> bool {
    let finite = !s.spots.is_empty() && lin_ref.par_iter().all(|v| v.is_finite());
    apply_linear_checked(lin_ref, w, h, s, finite, &Fills::of(s))
}

/// [`apply_linear`] with the scan for NaN/infinity done by the caller (`finite`: the samples every spot reads are
/// finite). The card path ([`crate::spots_card`]) holds only the boxes the spots read, the rest of the buffer is zero.
pub(crate) fn apply_linear_checked(lin_ref: &mut Vec<f32>, w: usize, h: usize, s: &Settings, finite: bool, fills: &Fills) -> bool {
    let mut lin = std::mem::take(lin_ref);
    let mut changed = false;
    // one scan for NaN/infinity for all spots (it was one per spot); a spot writes only its box into the image
    let mut finite = finite;
    for sp in &s.spots {
        if !finite {
            continue;
        }
        let (cx, cy) = (sp.center[0] * w as f32, sp.center[1] * h as f32);
        let r = (sp.radius * w as f32).max(2.0);
        let (dx, dy) = ((sp.source[0] * w as f32 - cx).round() as i32, (sp.source[1] * h as f32 - cy).round() as i32);
        let Ok(mask) = retouch::Mask::circle([cx, cy], r, 0.6) else { continue };
        let Ok(image) = retouch::Image::new_prechecked(w, h, &lin) else { continue };
        let options = retouch::Options { method: if sp.clone { retouch::Method::Clone } else { retouch::Method::Heal }, ..Default::default() };
        // Opacity < 1: scale the mask by the value
        let mask = if sp.opacity < 0.999 {
            let [x, y, mean, mh] = mask.bounds();
            let weights: Vec<f32> = mask.weights().iter().map(|v| v * sp.opacity.clamp(0.0, 1.0)).collect();
            match retouch::Mask::new(x, y, mean, mh, weights) {
                Ok(m) => m,
                Err(_) => continue,
            }
        } else {
            mask
        };
        // A heal spot solved on exactly these samples before (a slider after this stage, zoom, pan) is written again
        // without solving ([`crate::removal_memo::spot_key`]); a clone is a copy and needs no memo.
        let memo_key = (!sp.clone).then(|| crate::removal_memo::spot_key(&lin, w, h, mask.bounds(), [dx, dy], sp));
        if let Some(Some(known)) = memo_key.as_ref().and_then(crate::removal_memo::get) {
            let [x, y, bw, bh] = known.rect;
            for row in 0..bh {
                let at = ((y + row) * w + x) * 3;
                lin[at..at + bw * 3].copy_from_slice(&known.rgb[row * bw * 3..(row + 1) * bw * 3]);
            }
            changed = true;
            continue;
        }
        // Source or spot too close to the image border or outside: skip this spot
        if let Ok(p) = retouch::compute(image, &mask, retouch::Source { dx, dy }, options) {
            crate::removal_memo::count_solve();
            if p.apply_in_place(&mut lin, w, h).is_ok() {
                changed = true;
                // as before: an image with NaN/infinity takes no further spots
                finite = p.rgb().iter().all(|v| v.is_finite());
                if let Some(key) = memo_key {
                    crate::removal_memo::put(key, Some(std::sync::Arc::new(crate::removal_memo::Healed { rect: p.bounds(), rgb: p.rgb().to_vec() })));
                }
            }
        }
    }
    for (r, fill) in s.removals.iter().zip(&fills.0) {
        changed |= apply_removal(&mut lin, w, h, r, fill.as_ref());
    }
    for e in &s.red_eyes {
        let (cx, cy) = (e.center[0] * w as f32, e.center[1] * h as f32);
        let (a, b) = ((e.size[0] * w as f32).max(1.5), (e.size[1] * w as f32).max(1.5));
        let (sn, cs) = e.angle.sin_cos();
        let reach = (a.max(b) * 1.6).ceil() as isize;
        let (x0, x1) = ((cx as isize - reach).max(0), (cx as isize + reach).min(w as isize - 1));
        let (y0, y1) = ((cy as isize - reach).max(0), (cy as isize + reach).min(h as isize - 1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 - cx, y as f32 - cy);
                let (u, v) = ((px * cs + py * sn) / a, (-px * sn + py * cs) / b);
                let d = (u * u + v * v).sqrt();
                if d >= 1.3 {
                    continue;
                }
                // full inside, fading out softly outside
                let wgt = if d <= 1.0 { 1.0 } else { 1.0 - (d - 1.0) / 0.3 };
                let i = ((y as usize) * w + x as usize) * 3;
                let (r, g, bl) = (lin[i], lin[i + 1], lin[i + 2]);
                let target_size = ((g + bl) * 0.5) * (1.0 - 0.5 * e.darken.clamp(0.0, 1.0));
                if r > target_size {
                    lin[i] = r + (target_size - r) * wgt * e.density.clamp(0.0, 1.0);
                    changed = true;
                }
            }
        }
    }
    *lin_ref = lin;
    changed
}

/// The pixel boxes (x, y, w, h) [`apply_linear`] reads and writes on an image of `w × h`: for a spot the box of its
/// mask and the box of its source, each one sample wider on every side (what the healing reads), for a removal its
/// region, for a red eye its reach. Only the samples inside these boxes matter for the result.
pub(crate) fn touched_boxes(s: &Settings, w: usize, h: usize, fills: &Fills) -> Vec<[usize; 4]> {
    let mut out = Vec::new();
    let mut add = |x0: i64, y0: i64, x1: i64, y1: i64| {
        let (x0, y0, x1, y1) = (x0.clamp(0, w as i64), y0.clamp(0, h as i64), x1.clamp(0, w as i64), y1.clamp(0, h as i64));
        if x1 > x0 && y1 > y0 {
            out.push([x0 as usize, y0 as usize, (x1 - x0) as usize, (y1 - y0) as usize]);
        }
    };
    for sp in &s.spots {
        let (cx, cy) = (sp.center[0] * w as f32, sp.center[1] * h as f32);
        let r = (sp.radius * w as f32).max(2.0);
        let (dx, dy) = ((sp.source[0] * w as f32 - cx).round() as i64, (sp.source[1] * h as f32 - cy).round() as i64);
        let Ok(mask) = retouch::Mask::circle([cx, cy], r, 0.6) else { continue };
        let [bx, by, bw, bh] = mask.bounds().map(|v| v as i64);
        add(bx - 1, by - 1, bx + bw + 1, by + bh + 1);
        add(bx + dx - 1, by + dy - 1, bx + dx + bw + 1, by + dy + bh + 1);
    }
    for (r, fill) in s.removals.iter().zip(&fills.0) {
        if fill.is_none() {
            continue;
        }
        let x0 = (r.region[0] * w as f32).round().max(0.0) as usize;
        let y0 = (r.region[1] * h as f32).round().max(0.0) as usize;
        let rw = ((r.region[2] * w as f32).round() as usize).min(w.saturating_sub(x0));
        let rh = ((r.region[3] * h as f32).round() as usize).min(h.saturating_sub(y0));
        if rw >= 8 && rh >= 8 {
            add(x0 as i64, y0 as i64, (x0 + rw) as i64, (y0 + rh) as i64);
        }
    }
    for e in &s.red_eyes {
        let (cx, cy) = (e.center[0] * w as f32, e.center[1] * h as f32);
        let (a, b) = ((e.size[0] * w as f32).max(1.5), (e.size[1] * w as f32).max(1.5));
        let reach = (a.max(b) * 1.6).ceil() as i64;
        add(cx as i64 - reach, cy as i64 - reach, cx as i64 + reach + 1, cy as i64 + reach + 1);
    }
    out
}

/// An automatic source for a new heal or clone spot at `center` with `radius` (fraction of the image width), chosen on
/// the shown image (`rgb`, 8-bit RGB, `w × h`, the whole unturned image like the spot coordinates): a nearby place
/// whose border matches and that carries no structure of its own into the circle ([`retouch::find_source`]: no cloud
/// edge for a spot in blue sky). `None`: image too small or no place found (the caller keeps its simple choice).
pub fn suggest_source(rgb: &[u8], w: usize, h: usize, center: [f32; 2], radius: f32) -> Option<[f32; 2]> {
    if w < 16 || h < 16 || rgb.len() != w * h * 3 {
        return None;
    }
    let r = (radius * w as f32).max(2.0);
    // search up to eight radii away (at least 24 px), about 40 steps per axis
    let reach = (r * 8.0).max(24.0).min(w.max(h) as f32) as u32;
    let step = (reach / 20).max(1);
    // only the window the search can touch is converted to linear light (differences weigh as in the healing), not the
    // whole picture: the call runs when a spot is placed
    let (cx, cy) = (center[0] * w as f32, center[1] * h as f32);
    let pad = (reach as f32 + r).ceil() as i64 + 4;
    let x0 = ((cx as i64) - pad).clamp(0, w as i64 - 1) as usize;
    let y0 = ((cy as i64) - pad).clamp(0, h as i64 - 1) as usize;
    let x1 = (((cx as i64) + pad + 1).clamp(1, w as i64)) as usize;
    let y1 = (((cy as i64) + pad + 1).clamp(1, h as i64)) as usize;
    let (ww, wh) = (x1 - x0, y1 - y0);
    if ww < 16 || wh < 16 {
        return None;
    }
    let lut: Vec<f32> = (0..256u16).map(|v| to_linear(v * 257)).collect();
    let mut data = Vec::with_capacity(ww * wh * 3);
    for y in y0..y1 {
        data.extend(rgb[(y * w + x0) * 3..(y * w + x1) * 3].iter().map(|&v| lut[v as usize]));
    }
    let image = retouch::Image::new(ww, wh, &data).ok()?;
    let mask = retouch::Mask::circle([cx - x0 as f32, cy - y0 as f32], r, 0.6).ok()?;
    let found = retouch::find_source(image, &mask, retouch::Search { radius: reach, step }).ok()?;
    Some([center[0] + found.source.dx as f32 / w as f32, center[1] + found.source.dy as f32 / h as f32])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_image(w: usize, h: usize) -> Rgb16 {
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let v = (20000 + x * 60 + y * 30) as u16;
                data.extend_from_slice(&[v, v, v]);
            }
        }
        Rgb16 { width: w, height: h, data }
    }

    #[test]
    fn removal_blends_the_stored_patch() {
        let mut img = test_image(160, 100);
        for y in 40..60 {
            for x in 70..90 {
                img.data[(y * 160 + x) * 3..(y * 160 + x) * 3 + 3].copy_from_slice(&[2000, 2000, 2000]);
            }
        }
        // the "model" filled the region with a flat grey; Poisson healing adapts it to the gradient around
        set_test_patch();
        let s = Settings { removals: vec![Removal { center: [80.0 / 160.0, 50.0 / 100.0], radius: 16.0 / 160.0, region: [40.0 / 160.0, 10.0 / 100.0, 80.0 / 160.0, 80.0 / 100.0], patch: "sha256:test-patch".into(), strokes: Vec::new() }], ..Settings::default() };
        assert!(active(&s));
        apply(&mut img, &s);
        let v = img.data[(50 * 160 + 80) * 3] as i32;
        let expect = (20000 + 80 * 60 + 50 * 30) as i32;
        assert!((v - expect).abs() < 3000, "{v} vs {expect}");
        // a missing patch changes nothing
        let mut other = test_image(160, 100);
        let before = other.data.clone();
        let s = Settings { removals: vec![Removal { patch: "sha256:missing".into(), ..s.removals[0].clone() }], ..Settings::default() };
        apply(&mut other, &s);
        assert_eq!(other.data, before);
    }

    /// FNV-1a over the 16-bit samples (golden values of the rendering).
    fn digest(d: &[u16]) -> u64 {
        d.iter().fold(0xcbf29ce484222325u64, |h, v| (h ^ *v as u64).wrapping_mul(0x100000001b3))
    }

    fn removal_test_image() -> Rgb16 {
        let mut img = test_image(160, 100);
        for y in 40..60 {
            for x in 70..90 {
                img.data[(y * 160 + x) * 3..(y * 160 + x) * 3 + 3].copy_from_slice(&[2000, 2000, 2000]);
            }
        }
        img
    }

    fn set_test_patch() {
        // one provider for all tests (it is global and the tests run in parallel)
        set_patch_provider(|id| match id {
            "sha256:test-patch" => Some(std::sync::Arc::new(Patch { width: 8, height: 8, rgb: vec![150; 8 * 8 * 3] })),
            "sha256:golden-patch" => Some(std::sync::Arc::new(Patch { width: 8, height: 8, rgb: (0..8 * 8 * 3).map(|i| (100 + i % 97) as u8).collect() })),
            // fills of the memo tests (own names: the memo is shared by all tests)
            id if id.starts_with("sha256:memo-") => {
                let k = id.len() as usize * 7 + id.bytes().last().unwrap_or(0) as usize;
                Some(std::sync::Arc::new(Patch { width: 16, height: 16, rgb: (0..16 * 16 * 3).map(|i| (60 + (i * 13 + k) % 150) as u8).collect() }))
            }
            _ => None,
        });
    }

    /// The fills are looked up once for the boxes to read and for the solving: a removal without a fill is skipped by
    /// both. Before, the solving asked again, got a fill the boxes had not seen, and healed against an empty working image
    /// (a dark spot).
    #[test]
    fn a_removal_without_a_fill_in_the_lookup_is_left_alone() {
        set_test_patch();
        let (w, h) = (160usize, 100usize);
        let r: Removal = serde_json::from_str(r#"{"center":[0.5,0.5],"radius":0.1,"region":[0.25,0.1,0.5,0.8],"patch":"sha256:golden-patch"}"#).unwrap();
        let s = Settings { removals: vec![r], ..Settings::default() };
        let base: Vec<f32> = (0..w * h * 3).map(|i| 0.2 + (i % 17) as f32 * 0.01).collect();
        let missing = Fills(vec![None]);
        assert!(touched_boxes(&s, w, h, &missing).is_empty(), "no box for a removal without a fill");
        let mut lin = base.clone();
        assert!(!apply_linear_checked(&mut lin, w, h, &s, true, &missing), "nothing solved without the fill");
        assert!(lin == base, "the image stays as it is");
        let found = Fills::of(&s);
        assert!(!touched_boxes(&s, w, h, &found).is_empty());
        assert!(apply_linear_checked(&mut lin, w, h, &s, true, &found));
    }

    #[test]
    fn circle_removal_stored_before_1_7_reads_and_renders_as_before() {
        // stored by 1.6 (no "strokes"): read back unchanged, written again without the new key
        let json = r#"{"center":[0.5,0.5],"radius":0.1,"region":[0.25,0.1,0.5,0.8],"patch":"sha256:golden-patch"}"#;
        let r: Removal = serde_json::from_str(json).unwrap();
        assert!(r.strokes.is_empty());
        assert_eq!(serde_json::to_string(&r).unwrap(), json);
        set_test_patch();
        let mut img = removal_test_image();
        apply(&mut img, &Settings { removals: vec![r], ..Settings::default() });
        // golden value of 1.6.3 (same image, same patch, the rendering before painted removals existed); renewed in 1.9.3
        // for the multigrid solver of the healing (`retouch::poisson`): 2 of 48 000 samples differ by 1 of 65535 from
        // 1.6.3 (both solvers stop at relative residual 1e-7, values on a rounding edge flip); with
        // `Solver::ConjugateGradient` the value of 1.6.3 (0xb5304668a7420fb0) still comes out
        assert_eq!(digest(&img.data), CIRCLE_GOLDEN, "{:#x}", digest(&img.data));
    }

    const CIRCLE_GOLDEN: u64 = 0xb01f329f8e505330;

    #[test]
    fn painted_removal_round_trip_and_render() {
        let strokes = vec![
            Stroke { points: vec![[70.0 / 160.0, 50.0 / 100.0], [90.0 / 160.0, 50.0 / 100.0]], radius: 12.0 / 160.0, erase: false },
            Stroke { points: vec![[80.0 / 160.0, 30.0 / 100.0]], radius: 4.0 / 160.0, erase: true },
        ];
        let mut r = Removal::painted(strokes.clone());
        assert!((r.center[0] - 0.5).abs() < 1e-4 && (r.center[1] - 0.5).abs() < 1e-4, "{:?}", r.center);
        r.region = [40.0 / 160.0, 10.0 / 100.0, 80.0 / 160.0, 80.0 / 100.0];
        r.patch = "sha256:golden-patch".into();
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"strokes\"") && json.contains("\"erase\":true") && json.matches("erase").count() == 1, "{json}");
        let back: Removal = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
        set_test_patch();
        let mut img = removal_test_image();
        apply(&mut img, &Settings { removals: vec![back], ..Settings::default() });
        // the dark block under the stroke is healed towards the gradient, far outside nothing changes
        let v = img.data[(50 * 160 + 80) * 3] as i32;
        let expect = (20000 + 80 * 60 + 50 * 30) as i32;
        assert!((v - expect).abs() < 4000, "{v} vs {expect}");
        let far = (5 * 160 + 5) * 3;
        assert_eq!(img.data[far], removal_test_image().data[far]);
    }

    /// A painted removal around `x`, `y` (pixels of a 320 × 200 image) with fill `id`, region twice its extent.
    fn memo_removal(x: f32, y: f32, id: &str) -> Removal {
        let (w, h) = (320.0, 200.0);
        let mut r = Removal::painted(vec![Stroke { points: vec![[(x - 15.0) / w, y / h], [(x + 15.0) / w, (y + 6.0) / h]], radius: 10.0 / w, erase: false }]);
        r.region = [(x - 40.0) / w, (y - 40.0) / h, 80.0 / w, 80.0 / h];
        r.patch = id.into();
        r
    }

    fn memo_image() -> Rgb16 {
        let mut img = test_image(320, 200);
        for (i, v) in img.data.iter_mut().enumerate() {
            *v = v.wrapping_add(((i * 2654435761) % 1500) as u16);
        }
        img
    }

    fn render(removals: &[Removal]) -> Vec<u16> {
        let mut img = memo_image();
        apply(&mut img, &Settings { removals: removals.to_vec(), ..Settings::default() });
        img.data
    }

    /// Removing objects one after another (issue #29): the model input of each removal is the photo developed with
    /// all earlier ones. Each removal is healed once (n solves for n removals, not n(n+1)/2), and every rendering is
    /// bit for bit the one that heals everything anew.
    #[test]
    fn removals_in_a_row_heal_each_removal_once_and_render_as_computed_anew() {
        set_test_patch();
        let spots = [(100.0, 80.0), (120.0, 95.0), (110.0, 120.0), (210.0, 90.0), (125.0, 100.0)];
        let mut removals: Vec<Removal> = Vec::new();
        let mut fills = 0;
        let mut solved = 0;
        let counted = |f: &mut dyn FnMut() -> Vec<u16>, solved: &mut u64| {
            let before = crate::removal_memo::solves();
            let out = f();
            *solved += crate::removal_memo::solves() - before;
            out
        };
        for (n, &(x, y)) in spots.iter().enumerate() {
            // the model input: the photo with all removals so far (an artificial fill instead of the model)
            let input = counted(&mut || render(&removals), &mut solved);
            assert_eq!(input, crate::removal_memo::without(|| render(&removals)), "model input of removal {n}");
            fills += 1;
            removals.push(memo_removal(x, y, &format!("sha256:memo-row-{n}")));
        }
        let shown = counted(&mut || render(&removals), &mut solved);
        assert_eq!(fills, spots.len());
        // input renderings heal removals 0 … n−2 once each, the last rendering heals the last removal
        assert_eq!(solved, spots.len() as u64, "solves for {} removals in a row", spots.len());
        // the comparison without the memo solves everything again for every rendering
        let before = crate::removal_memo::solves();
        let fresh = crate::removal_memo::without(|| render(&removals));
        assert_eq!(crate::removal_memo::solves() - before, spots.len() as u64);
        assert_eq!(shown, fresh, "display and export equal computing everything anew");
        // rendering again solves nothing
        let before = crate::removal_memo::solves();
        assert_eq!(render(&removals), fresh);
        assert_eq!(crate::removal_memo::solves() - before, 0);
    }

    /// Taking back or deleting a removal in the middle: the later ones whose region it touched are healed anew, the
    /// result equals computing everything anew; another development of the photo heals everything anew.
    #[test]
    fn deleting_a_removal_in_the_middle_recomputes_from_there() {
        set_test_patch();
        let all: Vec<Removal> = [(100.0, 80.0), (120.0, 95.0), (240.0, 120.0), (110.0, 110.0)].iter().enumerate().map(|(n, &(x, y))| memo_removal(x, y, &format!("sha256:memo-mid-{n}"))).collect();
        let _ = render(&all);
        let mut fewer = all.clone();
        fewer.remove(1);
        let before = crate::removal_memo::solves();
        let shown = render(&fewer);
        // removal 0 and the far one (2) are unchanged; only the last, which overlaps the deleted one, is healed anew
        assert_eq!(crate::removal_memo::solves() - before, 1);
        assert_eq!(shown, crate::removal_memo::without(|| render(&fewer)));
        // undo (all four again): everything known
        let before = crate::removal_memo::solves();
        assert_eq!(render(&all), crate::removal_memo::without(|| render(&all)));
        assert_eq!(crate::removal_memo::solves() - before - all.len() as u64, 0, "only the comparison solved");
        // a brighter development: other samples, healed anew
        let mut img = memo_image();
        img.data.iter_mut().for_each(|v| *v = v.saturating_add(900));
        let before = crate::removal_memo::solves();
        apply(&mut img, &Settings { removals: all.clone(), ..Settings::default() });
        assert_eq!(crate::removal_memo::solves() - before, all.len() as u64);
    }

    #[test]
    fn stroke_weights_paint_erase_and_follow_the_grid() {
        let image = [200.0, 100.0];
        let paint = Stroke { points: vec![[0.25, 0.5], [0.75, 0.5]], radius: 0.05, erase: false };
        let grid = Grid { origin: [0.0, 0.0], step: 1.0, width: 200, height: 100 };
        let w = stroke_weights(std::slice::from_ref(&paint), image, grid, 1.0);
        assert_eq!(w[50 * 200 + 100], 1.0, "on the line");
        assert_eq!(w[50 * 200 + 20], 0.0, "beside the stroke");
        assert_eq!(w[30 * 200 + 100], 0.0, "radius 10 px: 20 px off the line is outside");
        assert!(w[59 * 200 + 100] > 0.0 && w[59 * 200 + 100] < 1.0, "soft edge");
        // erasing in the middle
        let erase = Stroke { points: vec![[0.5, 0.5]], radius: 0.03, erase: true };
        let w2 = stroke_weights(&[paint.clone(), erase.clone()], image, grid, 1.0);
        assert_eq!(w2[50 * 200 + 100], 0.0);
        assert_eq!(w2[50 * 200 + 60], 1.0);
        // erasing before painting has no effect (order counts)
        let w3 = stroke_weights(&[erase, paint.clone()], image, grid, 1.0);
        assert_eq!(w3[50 * 200 + 100], 1.0);
        // a coarser grid over a part of the image samples the same positions
        let half = Grid { origin: [100.0, 40.0], step: 2.0, width: 20, height: 10 };
        let wh = stroke_weights(std::slice::from_ref(&paint), image, half, 1.0);
        for j in 0..10 {
            for i in 0..20 {
                let (x, y) = (100.0 + (i as f32 + 0.5) * 2.0, 40.0 + (j as f32 + 0.5) * 2.0);
                let d = (y - 50.0).abs();
                let expect = dab_weight(d, 10.0);
                assert!((wh[j * 20 + i] - expect).abs() < 1e-4, "{i},{j} at {x},{y}: {} vs {expect}", wh[j * 20 + i]);
            }
        }
        // growing widens painting
        let grown = stroke_weights(std::slice::from_ref(&paint), image, grid, 1.5);
        assert!(grown[37 * 200 + 100] > 0.0 && w[37 * 200 + 100] == 0.0);
        assert_eq!(stroke_bounds(&[paint], image, 1.0), Some([40.0, 40.0, 160.0, 60.0]));
    }

    #[test]
    fn single_spot_is_healed() {
        let mut img = test_image(120, 80);
        // dark spot at (40, 40), radius 5
        for y in 35..46 {
            for x in 35..46 {
                if ((x as f32 - 40.0).powi(2) + (y as f32 - 40.0).powi(2)).sqrt() < 5.0 {
                    let i = (y * 120 + x) * 3;
                    img.data[i..i + 3].fill(8000);
                }
            }
        }
        let s = Settings { spots: vec![Spot { clone: false, center: [40.0 / 120.0, 40.0 / 80.0], source: [60.0 / 120.0, 40.0 / 80.0], radius: 6.0 / 120.0, opacity: 1.0 }], ..Default::default() };
        assert!(active(&s));
        apply(&mut img, &s);
        let i = (40 * 120 + 40) * 3;
        let surround = (20000 + 40 * 60 + 40 * 30) as i32;
        assert!((img.data[i] as i32 - surround).abs() < 2500, "centre {} vs. surroundings {surround}", img.data[i]);
    }

    #[test]
    fn no_spots_unchanged_and_invalid_skipped() {
        let original_img = test_image(60, 40);
        let mut img = original_img.clone_for_test();
        apply(&mut img, &Settings::default());
        assert_eq!(img.data, original_img.data);
        // Spot at the border and source outside: no crash, image unchanged
        let s = Settings { spots: vec![Spot { clone: false, center: [0.0, 0.0], source: [2.0, 2.0], radius: 0.05, opacity: 1.0 }], ..Default::default() };
        apply(&mut img, &s);
        assert_eq!(img.data, original_img.data);
    }

    #[test]
    fn red_pupil_gets_darker_and_neutral() {
        let mut img = Rgb16 { width: 40, height: 40, data: vec![30000; 40 * 40 * 3] };
        for y in 17..24 {
            for x in 17..24 {
                let i = (y * 40 + x) * 3;
                img.data[i] = 60000;
            }
        }
        let s = Settings { red_eyes: vec![RedEye { center: [20.5 / 40.0, 20.5 / 40.0], size: [5.0 / 40.0, 5.0 / 40.0], angle: 0.0, density: 1.0, darken: 0.5 }], ..Default::default() };
        apply(&mut img, &s);
        let i = (20 * 40 + 20) * 3;
        assert!(img.data[i] < 40000, "red component {} stays too high", img.data[i]);
    }

    /// A textured picture (a heal needs texture to differ from a copy), different for every `seed`.
    fn noisy(w: usize, h: usize, seed: u64) -> Rgb16 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let data = (0..w * h * 3)
            .map(|i| {
                x ^= x >> 12;
                x ^= x << 25;
                x ^= x >> 27;
                let n = (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 48) as u32 % 6000;
                (14000 + (i / 3 % w) as u32 * 50 + n) as u16
            })
            .collect();
        Rgb16 { width: w, height: h, data }
    }

    fn rendered(img: &Rgb16, s: &Settings) -> Vec<u16> {
        let mut out = img.clone_for_test();
        apply(&mut out, s);
        out.data
    }

    /// Rendering with the memo, and how many spots were solved for it (the reference without the memo counts too, so it
    /// is made before).
    fn memo_render(img: &Rgb16, s: &Settings) -> (Vec<u16>, u64) {
        let before = crate::removal_memo::solves();
        let out = rendered(img, s);
        (out, crate::removal_memo::solves() - before)
    }

    /// The memo of heal spots solves each spot once per state of the samples it reads, and never shows a stale one.
    #[test]
    fn heal_spots_are_remembered_and_never_stale() {
        let spot = |cx: f32, sx: f32| Spot { clone: false, center: [cx, 0.5], source: [sx, 0.5], radius: 0.05, opacity: 1.0 };
        let s = Settings { spots: vec![spot(0.5, 0.7)], ..Default::default() };
        let img = noisy(160, 100, 11);
        let reference = crate::removal_memo::without(|| rendered(&img, &s));
        assert_ne!(reference, img.data, "the spot changes something");
        assert_eq!(memo_render(&img, &s), (reference.clone(), 1));
        // again: no solve, same bits
        assert_eq!(memo_render(&img, &s), (reference.clone(), 0));
        // a sample far from the circle and its source (a mask or any other stage's slider moves no such sample here):
        // still remembered
        let mut far = img.clone_for_test();
        far.data[(10 * 160 + 10) * 3] ^= 0x1000;
        let far_reference = crate::removal_memo::without(|| rendered(&far, &s));
        assert_eq!(memo_render(&far, &s), (far_reference, 0));
        // a sample inside the source box, one in the circle's box and one on the rim: solved again, correct each time
        for (x, y) in [(110usize, 50usize), (80, 50), (71, 50)] {
            let mut near = img.clone_for_test();
            near.data[(y * 160 + x) * 3 + 1] ^= 0x2000;
            let near_reference = crate::removal_memo::without(|| rendered(&near, &s));
            assert_eq!(memo_render(&near, &s), (near_reference, 1), "sample {x},{y}");
        }
        // another source: another key
        let other = Settings { spots: vec![spot(0.5, 0.72)], ..Default::default() };
        let other_reference = crate::removal_memo::without(|| rendered(&img, &other));
        assert_ne!(other_reference, reference);
        assert_eq!(memo_render(&img, &other), (other_reference, 1));
    }

    /// A later spot reads what an earlier one wrote: its key sees the samples at its turn, so it is solved again when
    /// the earlier spot changes, and stays remembered when it does not.
    #[test]
    fn a_spot_after_an_overlapping_spot_follows_it() {
        let a = Spot { clone: false, center: [0.4, 0.5], source: [0.6, 0.5], radius: 0.05, opacity: 1.0 };
        // the second spot takes its source from where the first one healed
        let b = Spot { clone: false, center: [0.6, 0.3], source: [0.4, 0.5], radius: 0.05, opacity: 1.0 };
        let img = noisy(160, 100, 12);
        let both = Settings { spots: vec![a, b], ..Default::default() };
        let reference = crate::removal_memo::without(|| rendered(&img, &both));
        assert_eq!(rendered(&img, &both), reference);
        assert_eq!(rendered(&img, &both), reference);
        // the first spot changes: the second must follow
        let moved = Settings { spots: vec![Spot { source: [0.62, 0.5], ..a }, b], ..Default::default() };
        assert_eq!(rendered(&img, &moved), crate::removal_memo::without(|| rendered(&img, &moved)));
        assert_ne!(rendered(&img, &moved), reference);
        // opacity is part of the key
        let half = Settings { spots: vec![Spot { opacity: 0.5, ..a }, b], ..Default::default() };
        assert_eq!(rendered(&img, &half), crate::removal_memo::without(|| rendered(&img, &half)));
    }

    impl Rgb16 {
        fn clone_for_test(&self) -> Rgb16 {
            Rgb16 { width: self.width, height: self.height, data: self.data.clone() }
        }
    }
}
