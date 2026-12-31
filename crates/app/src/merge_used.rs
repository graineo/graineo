//! Going through the frames of a focus stack: a fine line runs around what the stack took from the frame at hand, the
//! rest steps back a little (darker). The places come from the depth map of the result, corrections included (the same that names
//! "Aus Aufnahme n" and cuts the sheets of the room); nothing is computed from the photos again. The veil is one small
//! texture per frame with its lines, laid over the photo like the other overlays: neither the result nor an export knows of it.

use eframe::egui;
use egui::{Color32, Rect};

use crate::merge_area::{Look, Stack};
use crate::{focus_panel, lr, App};

/// `settings.json`.
const KEY: &str = "mergeShowUsed";
/// Longest edge of the veil.
const EDGE: usize = 512;
/// Distance (in frames) over which the share of a frame falls off beside its depth.
const FALL: f32 = 0.45;
/// Mean over so many pixels to each side. A map is full of specks (each drop of water, each spot of a blurred ground has
/// a frame of its own): what counts is how much of the surroundings comes from the frame.
const CALM: usize = 5;
/// A thin layer never fills its surroundings: what counts is the share against the highest one of the frame itself, but
/// not less than this (a frame that gave next to nothing has specks alone).
const LEAST: f32 = 0.12;
/// Certainty of the depth from which a place counts. Where nothing has structure every frame gives something at random.
const CERTAIN: (f32, f32) = (0.15, 0.40);
/// Share from which a place is no longer veiled, the one the line follows, and the one from which nothing is.
const SHOWN: (f32, f32, f32) = (0.30, 0.45, 0.60);
/// Smallest part of the picture with a line of its own; as small a hole in one has none either.
const ISLAND: f32 = 0.002;
/// What lies over a place nothing was taken from: the photo stays legible, the line says where.
const VEIL: f32 = 0.25;
/// Veils kept: going to and fro makes none anew.
const KEPT: usize = 24;

#[derive(Default)]
pub(crate) struct State {
    /// switched on (`None`: not read from the settings yet)
    on: Option<bool>,
    /// the frame whose mark the pointer is on
    pub pointed: Option<usize>,
    /// result and frames in use the veils belong to
    of: (String, Vec<usize>),
    veils: Vec<Veil>,
}

struct Veil {
    frame: usize,
    tex: egui::TextureHandle,
    /// around the places, in fractions of the result
    lines: Vec<Vec<[f32; 2]>>,
}

/// Share (0 … 1) the frame `i` has in the picture, per pixel of a small map: 1 wherever it is the nearest in use to the
/// depth there, soft towards the neighbours, without the specks. 1 is the highest share the frame has anywhere. `depth`: per place first frame 0 … last 1, certainty, gap.
fn shares(depth: &[[f32; 3]], w: usize, h: usize, n: usize, used: &[usize], i: usize) -> (Vec<f32>, usize, usize) {
    let f = (EDGE as f32 / w.max(h).max(1) as f32).min(1.0);
    let (ow, oh) = (((w as f32 * f).round() as usize).max(1), ((h as f32 * f).round() as usize).max(1));
    let last = n.saturating_sub(1).max(1) as f32;
    let (mut own, mut certain) = (Vec::with_capacity(ow * oh), Vec::with_capacity(ow * oh));
    for k in 0..ow * oh {
        let d = depth[((k / ow) * h / oh) * w + (k % ow) * w / ow];
        let at = d[0].clamp(0.0, 1.0) * last;
        let nearest = used.iter().map(|u| (*u as f32 - at).abs()).fold(f32::INFINITY, f32::min);
        let mine = (i as f32 - at).abs();
        own.push((0.5 * (nearest.powi(2) - mine.powi(2)) / FALL.powi(2)).exp().min(1.0));
        certain.push(d[1]);
    }
    let own = mean(&own, ow, oh, CALM).into_iter().zip(mean(&certain, ow, oh, CALM));
    let mut v: Vec<f32> = own.map(|(s, c)| s * ((c - CERTAIN.0) / (CERTAIN.1 - CERTAIN.0)).clamp(0.0, 1.0)).collect();
    let mut sorted = v.clone();
    let high = sorted.len() * 995 / 1000;
    let top = sorted.select_nth_unstable_by(high, f32::total_cmp).1.max(LEAST);
    v.iter_mut().for_each(|s| *s = (*s / top).min(1.0));
    let mut v = mean(&v, ow, oh, 1);
    without_islands(&mut v, ow, oh);
    (v, ow, oh)
}

/// Small places above the line go down to nothing, small holes are filled.
fn without_islands(v: &mut [f32], w: usize, h: usize) {
    let least = (ISLAND * (w * h) as f32) as usize;
    let mut seen = vec![false; w * h];
    let (mut place, mut todo) = (Vec::new(), Vec::new());
    for start in 0..w * h {
        if std::mem::replace(&mut seen[start], true) {
            continue;
        }
        let above = v[start] > SHOWN.1;
        place.clear();
        todo.push(start);
        while let Some(k) = todo.pop() {
            place.push(k);
            let (x, y) = (k % w, k / w);
            for next in [(x > 0).then(|| k - 1), (x + 1 < w).then_some(k + 1), (y > 0).then(|| k - w), (y + 1 < h).then_some(k + w)].into_iter().flatten() {
                if !seen[next] && (v[next] > SHOWN.1) == above {
                    seen[next] = true;
                    todo.push(next);
                }
            }
        }
        if place.len() < least {
            place.iter().for_each(|k| v[*k] = if above { 0.0 } else { 1.0 });
        }
    }
}

/// The lines along which `v` passes `level` (marching squares), joined, in fractions of the picture.
fn lines(v: &[f32], w: usize, h: usize, level: f32) -> Vec<Vec<[f32; 2]>> {
    use std::collections::HashMap;
    // an edge between two pixels: twice the pixel, + 1 if it goes down
    let point = |e: usize| {
        let (k, down) = (e / 2, e % 2);
        let (a, b) = (v[k], v[if down == 1 { k + w } else { k + 1 }]);
        let t = ((level - a) / (b - a)).clamp(0.0, 1.0);
        let (x, y) = ((k % w) as f32 + if down == 1 { 0.0 } else { t }, (k / w) as f32 + if down == 1 { t } else { 0.0 });
        [(x + 0.5) / w as f32, (y + 0.5) / h as f32]
    };
    let mut next: HashMap<usize, Vec<usize>> = HashMap::new();
    for y in 0..h.saturating_sub(1) {
        for x in 0..w.saturating_sub(1) {
            let k = y * w + x;
            let up = [k, k + 1, k + w + 1, k + w].map(|k| v[k] > level);
            // the edges around the square: top, right, bottom, left
            let edges = [2 * k, 2 * (k + 1) + 1, 2 * (k + w), 2 * k + 1];
            let cut: Vec<usize> = (0..4).filter(|i| up[*i] != up[(i + 1) % 4]).map(|i| edges[i]).collect();
            for p in cut.chunks_exact(2) {
                next.entry(p[0]).or_default().push(p[1]);
                next.entry(p[1]).or_default().push(p[0]);
            }
        }
    }
    let mut out = Vec::new();
    // those that end at the border first, from their end; what is left is closed
    let mut starts: Vec<(bool, usize)> = next.iter().map(|(e, n)| (n.len() != 1, *e)).collect();
    starts.sort_unstable();
    for (_, start) in starts {
        let (mut line, mut at) = (vec![point(start)], start);
        while let Some(to) = next.get_mut(&at).and_then(Vec::pop) {
            if let Some(back) = next.get_mut(&to) {
                if let Some(i) = back.iter().position(|e| *e == at) {
                    back.swap_remove(i);
                }
            }
            line.push(point(to));
            at = to;
        }
        if line.len() > 1 {
            out.push(line);
        }
    }
    out
}

/// Mean over (2 r + 1)² pixels, twice (no visible squares).
fn mean(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let line = |src: &[f32], out: &mut Vec<f32>, len: usize| {
        let mut sum: f32 = src[..r.min(len)].iter().sum();
        for k in 0..len {
            sum += if k + r < len { src[k + r] } else { 0.0 } - if k > r { src[k - r - 1] } else { 0.0 };
            out.push(sum / ((k + r).min(len - 1) + 1 - k.saturating_sub(r)) as f32);
        }
    };
    // each pass goes along the rows and hands them on as columns: after two the picture stands upright again
    let turned = |v: &[f32], w: usize, h: usize| {
        let mut rows = Vec::with_capacity(v.len());
        v.chunks_exact(w).for_each(|row| line(row, &mut rows, w));
        (0..w * h).map(|k| rows[(k % h) * w + k / h]).collect::<Vec<f32>>()
    };
    (0..2).fold(v.to_vec(), |v, _| turned(&turned(&v, w, h), h, w))
}

impl State {
    /// The veil for frame `i` of the result `key` (`None`: its map is not there).
    fn veil(&mut self, ctx: &egui::Context, key: &str, n: usize, used: &[usize], i: usize) -> Option<&Veil> {
        if self.of.0 != key || self.of.1 != used {
            self.veils.clear();
            self.of = (key.to_string(), used.to_vec());
        }
        if let Some(k) = self.veils.iter().position(|v| v.frame == i) {
            let v = self.veils.remove(k);
            self.veils.push(v);
        } else {
            let t = sysdirs::clock::Instant::now();
            let (image, lines) = focus_panel::with_depth(key, |px, w, h| {
                let (shares, w, h) = shares(px, w, h, n, used, i);
                let veil = |s: &f32| {
                    let t = ((s - SHOWN.0) / (SHOWN.2 - SHOWN.0)).clamp(0.0, 1.0);
                    Color32::from_black_alpha(((1.0 - t * t * (3.0 - 2.0 * t)) * VEIL * 255.0).round() as u8)
                };
                (egui::ColorImage::new([w, h], shares.iter().map(veil).collect()), lines(&shares, w, h, SHOWN.1))
            })?;
            let tex = ctx.load_texture("merge-used", image, egui::TextureOptions::LINEAR);
            if engine::env::var_os("GRAINEO_MERGE_AREA_TRACE").is_some() {
                eprintln!("merge-area: used places of frame {} in {:.1} ms", i + 1, t.elapsed().as_secs_f64() * 1000.0);
            }
            if self.veils.len() >= KEPT {
                self.veils.remove(0);
            }
            self.veils.push(Veil { frame: i, tex, lines });
        }
        self.veils.last()
    }
}

impl App {
    fn merge_used_on(&mut self) -> bool {
        *self.merge_area.used.on.get_or_insert_with(|| crate::ui_memory::value(KEY).as_bool().unwrap_or(true))
    }

    /// The switch, and its key.
    pub(crate) fn merge_used_toggle(&mut self) {
        let on = !self.merge_used_on();
        self.merge_area.used.on = Some(on);
        crate::ui_memory::save(KEY, on.into());
    }

    /// Over the photo: the frame looked at, or in the result the one whose mark the pointer is on.
    pub(crate) fn merge_used_photo(&mut self, p: &crate::merge_corrections::Photo, s: &Stack, out: &std::collections::BTreeSet<usize>) {
        let i = match self.merge_area.look {
            Look::Frame => Some(self.merge_area.at).filter(|i| self.merge_area.frames.has(*i)),
            Look::Result => self.merge_area.used.pointed.filter(|_| !self.merge_area.corrections.painting()),
            Look::Depth | Look::Space | Look::Origin => None,
        };
        // (one left out gave nothing: it is looked at as it is)
        let Some(i) = i.filter(|i| !s.open && !s.info.pending && !out.contains(i)) else { return };
        if !self.merge_used_on() {
            return;
        }
        let used: Vec<usize> = (0..s.n()).filter(|k| !out.contains(k)).collect();
        if let Some(veil) = self.merge_area.used.veil(p.ui.ctx(), &s.info.key, s.n(), &used, i) {
let painter = p.painter.with_clip_rect(p.painter.clip_rect().intersect(p.rect));
            crate::paint_src_quad(&painter, veil.tex.id(), [0.0, 0.0, p.full[0], p.full[1]], p.frame, p.rect, Color32::WHITE);
            // (light with a dark seam: seen on any photo, whatever the design of the app)
            for line in &veil.lines {
                let line: Vec<egui::Pos2> = line.iter().map(|q| p.on_screen(*q)).collect();
                painter.add(egui::Shape::line(line.clone(), egui::Stroke::new(2.8, Color32::from_black_alpha(90))));
                painter.add(egui::Shape::line(line, egui::Stroke::new(1.2, Color32::from_white_alpha(215))));
            }
        }
    }

    /// The switch, in the corner of the ruler at `ruler`.
    pub(crate) fn merge_used_switch(&mut self, ctx: &egui::Context, ruler: Rect, s: &Stack) {
        // (the map is stored with the full resolution: until then nobody knows)
        let known = !s.open && !s.info.pending && focus_panel::has_depth(&s.info.key);
        let on = known && self.merge_used_on();
        let at = egui::pos2(ruler.right() - 28.0, ruler.top() + 3.0);
        let clicked = egui::Area::new(egui::Id::unique("merge-used-switch")).order(egui::Order::Foreground).fixed_pos(at).constrain(false).show(ctx, |ui| {
            let r = lr::ghost_icon_button(ui, if on { lr::Icon::Eye } else { lr::Icon::EyeSlash }, 24.0, 14.0, false, known);
            if known {
                lr::tip_key(ui, &r, "Verwendete Bereiche hervorheben", "ma_used");
            } else {
                lr::hover_tip(ui, &r, crate::tr("Erst nach dem Zusammenfügen bekannt"));
            }
            known && r.clicked()
        }).inner;
        if clicked {
            self.merge_used_toggle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map of `w` × `h` whose depth goes from the first frame on the left to the last on the right.
    fn slope(w: usize, h: usize) -> Vec<[f32; 3]> {
        (0..w * h).map(|k| [(k % w) as f32 / (w - 1) as f32, 1.0, 0.0]).collect()
    }

    /// What is named "Aus Aufnahme n" is what stays, with a soft edge to the neighbours.
    #[test]
    fn the_places_named_after_a_frame_stay() {
        let (w, h, n) = (400, 60, 5);
        let d = slope(w, h);
        let used: Vec<usize> = (0..n).collect();
        for i in 0..n {
            let (v, ow, _) = shares(&d, w, h, n, &used, i);
            assert_eq!(ow, w);
            let row = &v[30 * w..31 * w];
            let centre = (i * (w - 1)) / (n - 1);
            assert!(row[centre] > 0.98, "{i}: {}", row[centre]);
            for (x, s) in row.iter().enumerate() {
                let away = (x as f32 / (w - 1) as f32 * (n - 1) as f32 - i as f32).abs();
                assert!(away > 0.4 || *s > SHOWN.2, "{i} at {away}: {s}");
                assert!(away < 0.9 || *s < SHOWN.0, "{i} at {away}: {s}");
            }
            assert!(row.windows(2).all(|p| (p[0] - p[1]).abs() < 0.1), "a soft edge");
        }
    }

    /// A frame left out hands its places to its neighbours.
    #[test]
    fn neighbours_take_over_from_a_frame_left_out() {
        let (w, h) = (400, 40);
        let d = slope(w, h);
        let (v, ..) = shares(&d, w, h, 5, &[0, 1, 3, 4], 1);
        let x = (1.9 / 4.0 * (w - 1) as f32) as usize;
        assert!(v[20 * w + x] > 0.9, "{}", v[20 * w + x]);
    }

    /// A layer thinner than its surroundings is shown as clearly as a broad one; where nobody is certain nothing is.
    #[test]
    fn a_thin_layer_shows_and_a_random_one_does_not() {
        let (w, h) = (500, 300);
        let d: Vec<_> = (0..w * h).map(|k| [if (148..153).contains(&(k / w)) { 0.5 } else { 0.0 }, if k % w < 250 { 1.0 } else { 0.05 }, 0.0]).collect();
        let (v, ..) = shares(&d, w, h, 3, &[0, 1, 2], 1);
        assert!(v[150 * w + 100] > SHOWN.2, "{}", v[150 * w + 100]);
        assert!(v[150 * w + 400] < SHOWN.0 && v[60 * w + 100] < SHOWN.0);
        assert_eq!(lines(&v, w, h, SHOWN.1).len(), 1);
    }

    /// One line around each place, closed, and open where the place ends at the border.
    #[test]
    fn lines_run_around_the_places() {
        let (w, h) = (80, 60);
        let disc = |cx: f32, cy: f32, x: usize, y: usize| (1.0 - ((x as f32 - cx).hypot(y as f32 - cy) - 10.0) / 4.0).clamp(0.0, 1.0);
        let v: Vec<f32> = (0..w * h).map(|k| disc(20.0, 30.0, k % w, k / w).max(disc(79.0, 30.0, k % w, k / w))).collect();
        let mut l = lines(&v, w, h, 0.5);
        l.sort_by(|a, b| a[0][0].total_cmp(&b[0][0]));
        assert_eq!(l.len(), 2);
        assert!(l[0].first() == l[0].last() && l[1].first() != l[1].last());
        for q in &l[0] {
            let r = (q[0] * w as f32 - 20.5).hypot(q[1] * h as f32 - 30.5);
            assert!((r - 12.0).abs() < 0.3, "{r}");
        }
        let mut v = v;
        v[5 * w + 5] = 1.0;
        without_islands(&mut v, w, h);
        assert_eq!(lines(&v, w, h, 0.5).len(), 2);
    }

    /// Specks of other frames neither tear a place the frame gave, nor do its own specks elsewhere show.
    #[test]
    fn specks_do_not_show() {
        let (w, h) = (300, 200);
        // left frame 0, right frame 1, one pixel in twelve the other way round
        let d: Vec<_> = (0..w * h).map(|k| [((k % w >= w / 2) ^ ((k * 7919) % 97 < 8)) as u8 as f32, 1.0, 0.0]).collect();
        let (v, ..) = shares(&d, w, h, 2, &[0, 1], 0);
        for y in 0..h {
            assert!(v[y * w..y * w + w / 2 - 12].iter().all(|s| *s > SHOWN.2));
            assert!(v[y * w + w / 2 + 12..(y + 1) * w].iter().all(|s| *s < SHOWN.0));
        }
    }
}
