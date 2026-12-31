//! What the room of the merge area (`merge_space.rs`) shows, prepared once beside the window: the picture of the result
//! taken apart into one sheet per frame, each with only the places that frame made sharp.
//!
//! Every place belongs to exactly one frame, so all sheets together are small: they are stored as square pieces in one
//! texture and only pieces with something on them exist. The relief (which frame made the corners of a piece sharp) goes
//! with them; bending the sheets is then only a matter of where the corners are drawn.

use eframe::egui;
use egui::{Color32, Pos2, Rect};
use engine::shown_pixels::ShownPixels;
use rayon::prelude::*;
use std::sync::Arc;

use crate::merge_space_nearness::Nearness;
use crate::merge_space_shape::Slabs;
use depth::Field;

#[path = "merge_space_depth.rs"]
mod depth;

/// Longest edge of the picture the sheets are cut from; smaller ones when the pieces do not fit into the texture.
const EDGES: [usize; 4] = [1280, 960, 640, 400];
/// Side of a piece, and with its rim (so that nothing of the neighbour in the texture shines in).
const PIECE: usize = 16;
const SLOT: usize = PIECE + 2;
const ATLAS_W: usize = 2048;
const ATLAS_H: usize = 4096;
/// Longest edge of the depth ([`Field`]), and how far around a corner of a piece it is averaged.
const FIELD: usize = 640;
const REACH: usize = 5;
/// Belongs to no frame.
const NONE: u16 = u16::MAX;

/// What of the picture the sheets show.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Extent {
    /// the subject found in it (name of its weights, `masks::raster`)
    Subject(String),
    /// no subject is known: all but a ground with nothing sharp on it
    Sharp,
    Whole,
}

/// The result and its depth map, as handed to the thread.
pub(crate) struct Source {
    pub shown: ShownPixels,
    /// per place of the whole result: first frame 0 … last 1, certainty, gap
    pub depth: Vec<[f32; 3]>,
    pub size: [usize; 2],
    pub n: usize,
    /// frames in use
    pub used: Vec<usize>,
    pub extent: Extent,
    /// what a depth network sees, once it is known
    pub form: Option<Arc<Nearness>>,
}

/// One piece of a sheet.
struct Piece {
    frame: u16,
    /// place in the picture (in pieces)
    x: u16,
    y: u16,
    /// depth of each corner on the closed surface, in frames (left to right, top to bottom)
    corners: [f32; 4],
}

/// A piece as it is drawn: its corners in the picture (fractions), their depth on the closed surface in frames, its place in the texture.
pub(crate) struct Quad {
    pub at: Rect,
    pub corners: [f32; 4],
    pub uv: Rect,
}

pub(crate) struct Sheets {
    pieces: Vec<Piece>,
    /// where the pieces of a frame begin
    starts: Vec<usize>,
    /// size of the picture in pieces, and of the texture in pixels
    grid: [usize; 2],
    atlas: [usize; 2],
    owner: Vec<u16>,
    /// height of the photo in its widths
    pub high: f32,
}

/// The frame in use nearest to each frame.
fn nearest_used(n: usize, used: &[usize]) -> Vec<u16> {
    (0..n).map(|i| used.iter().min_by_key(|u| u.abs_diff(i)).map_or(NONE, |u| *u as u16)).collect()
}

/// The calm depth of the picture as it is shown.
fn calm_field(s: &Source, w: usize, h: usize) -> Field {
    let last = s.n.saturating_sub(1).max(1) as f32;
    let f = &s.shown.frame;
    let raw: Vec<Option<[f32; 2]>> = (0..w * h).into_par_iter().map(|i| {
        let p = f.to_src([((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32]);
        let (u, v) = (p[0] / f.sw.max(1.0), p[1] / f.sh.max(1.0));
        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return None;
        }
        let d = s.depth[(v * s.size[1] as f32) as usize * s.size[0] + (u * s.size[0] as f32) as usize];
        Some([d[0].clamp(0.0, 1.0) * last, d[1].clamp(0.0, 1.0)])
    }).collect();
    let subject = match &s.extent {
        Extent::Subject(id) => masks::raster::resolve(id).map(|m| depth::Extent::Told((0..w * h).into_par_iter().map(|i| {
            let p = f.to_src([((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32]);
            weight(&m, p[0] / f.sw.max(1.0), p[1] / f.sh.max(1.0))
        }).collect())),
        Extent::Sharp => None,
        Extent::Whole => Some(depth::Extent::Whole),
    };
    let near = s.form.as_ref().map(|f| segment::resize(&f.near, f.w, f.h, w, h));
    Field::new(&raw, &resized(&s.shown, w, h), subject.unwrap_or(depth::Extent::Sharp), near.as_deref(), w, h, last, |at, range| Slabs::share(at, range))
}

/// Weight 0 … 1 of a mask over the picture there (fractions).
fn weight(m: &masks::RasterData, u: f32, v: f32) -> f32 {
    let (w, h) = (m.width as usize, m.height as usize);
    if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) || m.data.len() < w * h {
        return 0.0;
    }
    m.data[(v * h as f32) as usize * w + (u * w as f32) as usize] as f32 / 255.0
}

/// The photo in `w` × `h` pixels.
pub(crate) fn resized(p: &ShownPixels, w: usize, h: usize) -> Vec<[u8; 3]> {
    (0..w * h).into_par_iter().map(|i| {
        let span = |k: usize, of: usize, n: usize| { let a = k * n / of; (a, ((k + 1) * n).div_ceil(of).clamp(a + 1, n)) };
        let ((x0, x1), (y0, y1)) = (span(i % w, w, p.width), span(i / w, h, p.height));
        let mut sum = [0u32; 3];
        for y in y0..y1 {
            for c in p.rgb[(y * p.width + x0) * 3..(y * p.width + x1) * 3].chunks_exact(3) {
                (0..3).for_each(|k| sum[k] += c[k] as u32);
            }
        }
        let k = ((x1 - x0) * (y1 - y0)) as u32;
        sum.map(|s| ((s + k / 2) / k) as u8)
    }).collect()
}

/// How much of a pixel shows on the sheet of `frame`: a little beyond the places of the frame, so that two sheets one
/// upon the other close without a seam, and soft from there.
fn cover(owner: &[u16], w: usize, h: usize, x: usize, y: usize, frame: u16) -> f32 {
    let mut own = 0;
    for v in y.saturating_sub(2)..(y + 3).min(h) {
        own += owner[v * w + x.saturating_sub(2)..v * w + (x + 3).min(w)].iter().filter(|o| **o == frame).count();
    }
    (own as f32 / 10.0).min(1.0)
}

impl Sheets {
    /// The sheets and their texture. `None`: nothing to show.
    pub fn new(s: &Source) -> Option<(Sheets, egui::ColorImage)> {
        let (pw, ph) = (s.shown.width, s.shown.height);
        if pw == 0 || ph == 0 || s.n == 0 || s.used.is_empty() || s.depth.len() < s.size[0] * s.size[1] || s.depth.is_empty() {
            return None;
        }
        let fit = |edge: usize| { let k = edge as f32 / pw.max(ph) as f32; [pw, ph].map(|v| (v as f32 * k).round().max(1.0) as usize) };
        let [fw, fh] = fit(FIELD);
        let field = calm_field(s, fw, fh);
        let mut last = None;
        for edge in EDGES {
            // (whole pieces; the picture is laid over them by fractions, so nothing is distorted)
            let grid = fit(edge.min(pw.max(ph))).map(|v| v.div_ceil(PIECE));
            let sheets = Sheets::cut(s, &field, grid);
            let fits = sheets.pieces.len() <= (ATLAS_W / SLOT) * (ATLAS_H / SLOT);
            last = Some(sheets);
            if fits {
                break;
            }
        }
        let mut sheets = last?;
        sheets.pieces.truncate((ATLAS_W / SLOT) * (ATLAS_H / SLOT));
        let count = sheets.pieces.len();
        sheets.starts.iter_mut().for_each(|k| *k = (*k).min(count));
        sheets.high = ph as f32 / pw as f32;
        let image = sheets.paint(&s.shown, &field);
        Some((sheets, image))
    }

    fn cut(s: &Source, field: &Field, grid: [usize; 2]) -> Sheets {
        let [w, h] = grid.map(|v| v * PIECE);
        let used = nearest_used(s.n, &s.used);
        let owner: Vec<u16> = (0..w * h).into_par_iter().map(|i| {
            let (u, v) = (((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32);
            if field.there(u, v) < 0.02 {
                return NONE;
            }
            used[(field.at(u, v).round() as usize).min(s.n - 1)]
        }).collect();
        // pushed together the pieces of a surface share the depth of their corners; across a jump they do not reach
        let across = grid[0] + 1;
        let skin: Vec<Vec<[f32; 3]>> = (0..across * (grid[1] + 1)).into_par_iter().map(|i| field.surfaces((i % across) as f32 / grid[0] as f32, (i / across) as f32 / grid[1] as f32, REACH)).collect();
        let mut pieces: Vec<Piece> = (0..grid[0] * grid[1]).into_par_iter().flat_map_iter(|i| {
            let (x, y) = (i % grid[0], i / grid[0]);
            let mut here: Vec<u16> = Vec::new();
            for v in (y * PIECE).saturating_sub(2)..((y + 1) * PIECE + 2).min(h) {
                for o in &owner[v * w + (x * PIECE).saturating_sub(2)..v * w + ((x + 1) * PIECE + 2).min(w)] {
                    if *o != NONE && !here.contains(o) {
                        here.push(*o);
                    }
                }
            }
            let first = y * across + x;
            let around = [first, first + 1, first + across, first + across + 1];
            let middle = place(x, y, grid).center();
            let surfaces = field.surfaces(middle.x, middle.y, REACH + (field.w / grid[0]).max(field.h / grid[1]) / 2 + 1);
            here.into_iter().map(|frame| {
                // the surface this frame lies on within the piece, and at each corner what belongs to it
                let own = frame as f32;
                let off = |c: &[f32; 3], [a, b]: [f32; 2]| (c[0] - b).max(a - c[1]).max(0.0);
                let nearest = |from: &[[f32; 3]], range: [f32; 2]| from.iter().copied().min_by(|a, b| off(a, range).total_cmp(&off(b, range))).filter(|c| off(c, range) <= field.jump);
                let range = nearest(&surfaces, [own; 2]).map_or([own; 2], |c| [c[0], c[1]]);
                let depth = |k: usize| nearest(&skin[k], range).map_or(own, |c| c[2]);
                Piece { frame, x: x as u16, y: y as u16, corners: around.map(depth) }
            }).collect::<Vec<_>>()
        }).collect();
        pieces.sort_by_key(|p| p.frame);
        let starts = (0..=s.n).map(|i| pieces.partition_point(|p| (p.frame as usize) < i)).collect();
        Sheets { pieces, starts, grid, atlas: [ATLAS_W, SLOT], owner, high: 1.0 }
    }

    fn paint(&mut self, shown: &ShownPixels, field: &Field) -> egui::ColorImage {
        let [w, h] = self.grid.map(|v| v * PIECE);
        let photo = resized(shown, w, h);
        let columns = ATLAS_W / SLOT;
        self.atlas[1] = self.pieces.len().div_ceil(columns).max(1) * SLOT;
        let mut pixels = vec![Color32::TRANSPARENT; self.atlas[0] * self.atlas[1]];
        pixels.par_chunks_mut(ATLAS_W * SLOT).enumerate().for_each(|(row, out)| {
            for (k, p) in self.pieces.iter().enumerate().skip(row * columns).take(columns) {
                for v in 0..SLOT {
                    for u in 0..SLOT {
                        let x = (p.x as usize * PIECE + u).saturating_sub(1).min(w - 1);
                        let y = (p.y as usize * PIECE + v).saturating_sub(1).min(h - 1);
                        let [r, g, b] = photo[y * w + x];
                        let a = (255.0 * cover(&self.owner, w, h, x, y, p.frame) * field.there((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32)).round() as u8;
                        out[v * ATLAS_W + k % columns * SLOT + u] = Color32::from_rgba_unmultiplied(r, g, b, a);
                    }
                }
            }
        });
        egui::ColorImage::new(self.atlas, pixels)
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    /// The frames that have something on their sheet.
    pub fn frames(&self) -> Vec<usize> {
        self.starts.windows(2).enumerate().filter(|(_, p)| p[0] < p[1]).map(|(i, _)| i).collect()
    }

    /// The pieces of the sheet of `frame`.
    pub fn of(&self, frame: usize) -> impl Iterator<Item = Quad> + '_ {
        let range = if frame + 1 < self.starts.len() { self.starts[frame]..self.starts[frame + 1] } else { 0..0 };
        let columns = ATLAS_W / SLOT;
        range.map(move |k| {
            let p = &self.pieces[k];
            let px = |x: usize, y: usize| egui::pos2(x as f32 / self.atlas[0] as f32, y as f32 / self.atlas[1] as f32);
            let (x, y) = (k % columns * SLOT + 1, k / columns * SLOT + 1);
            Quad { at: place(p.x as usize, p.y as usize, self.grid), corners: p.corners, uv: Rect::from_min_max(px(x, y), px(x + PIECE, y + PIECE)) }
        })
    }

    /// How much hangs together: number of separate parts over all slabs, share of the area that lies in the largest part
    /// of its slab, and share in the largest part whatever the slab (`slab` of a frame).
    pub fn wholeness(&self, slab: impl Fn(usize) -> usize) -> (usize, f32, f32) {
        let w = self.grid[0] * PIECE;
        let label = |o: u16| if o == NONE { None } else { Some(slab(o as usize)) };
        let parts = |label: &dyn Fn(u16) -> Option<usize>| {
            let mut seen = vec![false; self.owner.len()];
            let mut found: Vec<(usize, usize)> = Vec::new();
            for start in 0..seen.len() {
                let Some(own) = label(self.owner[start]).filter(|_| !seen[start]) else { continue };
                seen[start] = true;
                let (mut part, mut k) = (vec![start], 0);
                while let Some(&i) = part.get(k) {
                    k += 1;
                    let x = i % w;
                    let next = [(x > 0).then(|| i - 1), (x + 1 < w).then_some(i + 1), i.checked_sub(w), Some(i + w).filter(|j| *j < seen.len())];
                    for j in next.into_iter().flatten() {
                        if !seen[j] && label(self.owner[j]) == Some(own) {
                            seen[j] = true;
                            part.push(j);
                        }
                    }
                }
                found.push((own, part.len()));
            }
            found
        };
        let apart = parts(&label);
        let all = apart.iter().map(|p| p.1).sum::<usize>().max(1) as f32;
        let mut largest = std::collections::HashMap::new();
        apart.iter().for_each(|(s, n)| { let l = largest.entry(*s).or_insert(0); *l = (*l).max(*n); });
        let whole = parts(&|o| label(o).map(|_| 0)).iter().map(|p| p.1).max().unwrap_or(0);
        (apart.len(), largest.values().sum::<usize>() as f32 / all, whole as f32 / all)
    }

    /// Whose place this is (fractions of the picture).
    pub fn owner(&self, at: Pos2) -> Option<usize> {
        let [w, h] = self.grid.map(|v| v * PIECE);
        let (x, y) = ((at.x * w as f32) as usize, (at.y * h as f32) as usize);
        Some(self.owner[y.min(h - 1) * w + x.min(w - 1)]).filter(|o| *o != NONE).map(|o| o as usize)
    }
}

/// Where a piece lies in the picture (fractions).
fn place(x: usize, y: usize, grid: [usize; 2]) -> Rect {
    let p = |x: usize, y: usize| egui::pos2(x as f32 / grid[0] as f32, y as f32 / grid[1] as f32);
    Rect::from_min_max(p(x, y), p(x + 1, y + 1))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A picture of 320 × 160 whose depth and certainty are given by the place (fractions).
    pub fn source(n: usize, used: Vec<usize>, at: impl Fn(f32, f32) -> [f32; 2]) -> Source {
        photo(n, used, at, |_, _| true)
    }

    /// `sharp`: where the photo has fine structure.
    fn photo(n: usize, used: Vec<usize>, at: impl Fn(f32, f32) -> [f32; 2], sharp: impl Fn(f32, f32) -> bool) -> Source {
        let (w, h) = (320, 160);
        let depth = (0..w * h).map(|i| { let [d, c] = at((i % w) as f32 / w as f32, (i / w) as f32 / h as f32); [d, c, 0.0] }).collect();
        let mut shown = ShownPixels::plain(w, h, (0..w * h).flat_map(|i| [if sharp((i % w) as f32 / w as f32, (i / w) as f32 / h as f32) && (i % w / 2 + i / w / 2) % 2 == 0 { 120 } else { 200 }; 3]).collect());
        shown.frame = crate::Frame::full(w, h, 0);
        Source { shown, depth, size: [w, h], n, used, extent: Extent::Sharp, form: None }
    }

    fn alpha(s: &Sheets, im: &egui::ColorImage, frame: usize, at: Pos2) -> f32 {
        let at = |q: Quad| q.at.contains(at).then(|| {
            let t = (at - q.at.min) / q.at.size();
            let p = q.uv.min + t * q.uv.size();
            im.pixels[(p.y * im.size[1] as f32) as usize * im.size[0] + (p.x * im.size[0] as f32) as usize].a() as f32 / 255.0
        });
        s.of(frame).find_map(at).unwrap_or(0.0)
    }

    #[test]
    fn together_the_sheets_leave_no_gap_and_no_frame_out() {
        let (s, im) = Sheets::new(&source(12, (0..12).collect(), |x, _| [x, 1.0])).unwrap();
        for k in 0..400 {
            let at = egui::pos2((k as f32 + 0.5) / 400.0, 0.37);
            assert!((0..12).any(|f| alpha(&s, &im, f, at) > 0.99), "a gap at {at:?}");
        }
        assert!((0..12).all(|f| s.of(f).count() > 0));
        // and each has only its own part
        assert_eq!(alpha(&s, &im, 0, egui::pos2(0.5, 0.5)), 0.0);
        assert_eq!((s.owner(egui::pos2(0.01, 0.5)), s.owner(egui::pos2(0.99, 0.5))), (Some(0), Some(11)));
    }

    #[test]
    fn a_frame_left_out_gives_its_places_to_its_neighbours() {
        let (s, _) = Sheets::new(&source(5, vec![0, 1, 3, 4], |x, _| [x, 1.0])).unwrap();
        assert_eq!(s.of(2).count(), 0);
        assert!(matches!(s.owner(egui::pos2(0.5, 0.5)), Some(1 | 3)));
    }

    #[test]
    fn two_objects_stay_two() {
        // (told apart in the photo as well: the left one is dark)
        let mut s = source(11, (0..11).collect(), |x, _| [if x < 0.5 { 0.0 } else { 1.0 }, 1.0]);
        let mut rgb = s.shown.rgb.to_vec();
        rgb.iter_mut().enumerate().filter(|(i, _)| i / 3 % 320 < 160).for_each(|(_, v)| *v /= 4);
        s.shown.rgb = rgb.into();
        let (s, _) = Sheets::new(&s).unwrap();
        assert_eq!([0.1, 0.46, 0.54, 0.9].map(|x| s.owner(egui::pos2(x, 0.5))), [Some(0), Some(0), Some(10), Some(10)]);
        // and pushed together nothing is drawn across the jump
        assert!((0..11).flat_map(|f| s.of(f)).all(|q| q.corners.iter().all(|c| *c <= 3.0) || q.corners.iter().all(|c| *c >= 7.0)));
    }

    #[test]
    fn only_the_subject_when_it_is_known() {
        let mask = masks::RasterData { width: 32, height: 16, data: (0..32 * 16).map(|i| if i % 32 < 16 { 255 } else { 0 }).collect() };
        let known = Extent::Subject(masks::raster::remember(Arc::new(mask)));
        let left_right = |extent: Extent| {
            let (s, _) = Sheets::new(&Source { extent, ..source(5, (0..5).collect(), |_, _| [0.5, 1.0]) }).unwrap();
            [0.2, 0.8].map(|x| s.owner(egui::pos2(x, 0.5)))
        };
        assert_eq!(left_right(known), [Some(2), None]);
        assert_eq!(left_right(Extent::Whole), [Some(2); 2]);
        // (its weights are gone: as if none was known)
        assert_eq!(left_right(Extent::Subject("gone".into())), [Some(2); 2]);
    }

    #[test]
    fn a_surface_has_no_cracks() {
        let (s, _) = Sheets::new(&source(12, (0..12).collect(), |x, _| [x, 1.0])).unwrap();
        let mut depth = std::collections::HashMap::new();
        for q in (0..12).flat_map(|f| s.of(f)) {
            for (p, c) in [q.at.left_top(), q.at.right_top(), q.at.left_bottom(), q.at.right_bottom()].into_iter().zip(q.corners) {
                assert_eq!(*depth.entry([p.x.to_bits(), p.y.to_bits()]).or_insert(c), c);
            }
        }
    }

    #[test]
    fn a_speckle_goes() {
        let (s, _) = Sheets::new(&source(11, (0..11).collect(), |x, y| if (x - 0.3).abs() < 0.004 && (y - 0.3).abs() < 0.008 { [1.0, 0.3] } else { [0.0, 1.0] })).unwrap();
        assert_eq!(s.of(10).count(), 0);
    }

    #[test]
    fn only_a_ground_that_runs_out_of_the_picture_goes() {
        let all = || (0..5).collect::<Vec<_>>();
        let inside = |x: f32, y: f32| (x - 0.5).hypot((y - 0.5) / 2.0) < 0.2;
        let rim = move |x: f32, y: f32| inside(x, y) && (x - 0.5).hypot((y - 0.5) / 2.0) > 0.17;
        let depth = move |x: f32, y: f32| [if inside(x, y) { 0.2 } else { 0.8 }, 1.0];
        let shows = |s: &Source, x: f32| Sheets::new(s).unwrap().0.owner(egui::pos2(x, 0.5)).is_some();
        let s = photo(5, all(), depth, inside);
        assert_eq!((shows(&s, 0.5), shows(&s, 0.05)), (true, false));
        let s = photo(5, all(), depth, rim);
        assert_eq!((shows(&s, 0.5), shows(&s, 0.05)), (true, false), "a smooth object stays");
        let s = photo(5, all(), depth, |x, y| !inside(x, y));
        assert_eq!((shows(&s, 0.5), shows(&s, 0.05)), (true, true));
        let s = photo(5, all(), depth, |_, _| false);
        assert!(shows(&s, 0.5) && shows(&s, 0.05), "nothing sharp anywhere: everything stays");
    }
}
