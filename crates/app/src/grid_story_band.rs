//! The story band: the whole own sequence of a collection as one strip above the bottom bar.
//!
//! One stroke per photo (not those set aside): the height is the brightness (20–100 %), the colour the mean colour,
//! the width follows the aspect ratio (a portrait is narrower), a chapter start leaves a small gap. A light frame shows
//! what the grid shows now; a click or a drag on the band scrolls the grid there. Only with "Eigene Reihenfolge", switched
//! on in the menu "Raster" (`library_grid_menu.rs`), remembered per view.
//!
//! The colours come from the smallest preview in the cache, read once per photo in a thread of its own (a short
//! pause between photos, nothing persistent); photos without a value yet are drawn grey and filled in when they
//! arrive. With more strokes than pixels, neighbours are merged to the mean of their colours. Submodule of `library_ui`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

/// Height of the band (points).
pub const BAND_H: f32 = 28.0;
/// Space between the strokes of two chapters.
const CHAPTER_GAP: f32 = 3.0;
/// A photo without a preview is asked again after 2, 4, 8, 16 and 32 s, then no more until previews were generated.
const MAX_RETRIES: u32 = 5;
/// Narrowest drawn stroke: neighbours are merged below it.
const MIN_STROKE: f32 = 1.5;

/// Mean colour and brightness of a photo (r, g, b, luma 0–255).
type Tint = [u8; 4];

/// State of the band.
#[derive(Default)]
pub(super) struct Band {
    tints: Arc<Mutex<HashMap<i64, Tint>>>,
    asked: HashSet<i64>,
    running: Arc<AtomicBool>,
    /// photos whose preview was not in the cache yet, and when the last batch ended (they are asked again later)
    misses: Arc<Mutex<Vec<i64>>>,
    last_done: Arc<Mutex<Option<sysdirs::clock::Instant>>>,
    /// how often the missed photos were asked again since the cache last grew (the pause doubles, see [`MAX_RETRIES`])
    retries: u32,
    /// previews generated when the retries were last counted: a higher number starts them again
    seen_generated: usize,
    /// scroll offset the grid is asked to take (a click or drag on the band)
    pub scroll: Option<f32>,
    /// where the band was drawn last frame (test aid, `GRAINEO_REORDER_TRACE`)
    pub last: Option<egui::Rect>,
}

/// A stroke of the band: the photos it stands for (positions in the shown list), its share of the width.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub first: usize,
    pub last: usize,
    pub x0: f32,
    pub x1: f32,
    pub gap_before: bool,
}

/// The strokes for photos with `weights` (aspect ratios) in a band of `width`: `chapter_start[i]`: a chapter begins at
/// photo i (a gap in front of it). Neighbours narrower than [`MIN_STROKE`] are merged; the strokes tile `0..width`.
pub fn layout(weights: &[f32], chapter_start: &[bool], width: f32) -> Vec<Stroke> {
    let n = weights.len();
    if n == 0 || width <= 0.0 {
        return Vec::new();
    }
    let gaps = (1..n).filter(|&i| chapter_start.get(i).copied().unwrap_or(false)).count() as f32 * CHAPTER_GAP;
    let total: f32 = weights.iter().map(|w| w.max(0.1)).sum();
    let scale = (width - gaps).max(1.0) / total;
    let mut out: Vec<Stroke> = Vec::new();
    let mut x = 0.0;
    for i in 0..n {
        let gap = i > 0 && chapter_start.get(i).copied().unwrap_or(false);
        if gap {
            x += CHAPTER_GAP;
        }
        let w = weights[i].max(0.1) * scale;
        match out.last_mut() {
            // narrow: joins the stroke before it (no gap between them)
            Some(s) if !gap && s.x1 - s.x0 < MIN_STROKE => {
                s.last = i;
                s.x1 = x + w;
            }
            _ => out.push(Stroke { first: i, last: i, x0: x, x1: x + w, gap_before: gap }),
        }
        x += w;
    }
    out
}

/// The photo position (in the shown list) at the horizontal offset `x` of the band.
pub fn position_at(strokes: &[Stroke], x: f32) -> Option<usize> {
    let s = strokes.iter().find(|s| x < s.x1).or(strokes.last())?;
    let span = (s.x1 - s.x0).max(f32::EPSILON);
    let f = ((x - s.x0) / span).clamp(0.0, 0.999);
    Some(s.first + (f * (s.last - s.first + 1) as f32) as usize)
}

fn tint_of(img: &image_view::Pixels) -> Tint {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    let step = ((img.w * img.h) / 400).max(1);
    for k in (0..img.w * img.h).step_by(step) {
        let p = &img.data[k * 3..k * 3 + 3];
        (r, g, b, n) = (r + p[0] as u64, g + p[1] as u64, b + p[2] as u64, n + 1);
    }
    let n = n.max(1);
    let (r, g, b) = ((r / n) as u8, (g / n) as u8, (b / n) as u8);
    let luma = ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as u8;
    [r, g, b, luma]
}

/// A decoded preview as plain bytes (the cache hands out its own image type; this is all the band reads of it).
mod image_view {
    pub struct Pixels {
        pub w: usize,
        pub h: usize,
        pub data: Vec<u8>,
    }
}

impl LibraryView {
    /// The band is shown: switched on, own sequence of a collection, something to show.
    pub(super) fn story_band_shown(&self) -> bool {
        self.story_band && self.sort_shown() == SortOrder::Own && self.sequence().is_some() && !self.visible.is_empty()
    }

    /// ⌥B-less switch of the menu "Raster" and View → "Erzählband".
    pub(crate) fn toggle_story_band(&mut self) {
        self.story_band = !self.story_band;
    }

    /// Does the band apply (own sequence of a collection shown)?
    pub(super) fn story_band_applies(&self) -> bool {
        self.sort_shown() == SortOrder::Own && self.sequence().is_some()
    }

    /// Asks a thread for the tints of the photos that have none yet (the smallest preview in the cache).
    fn story_tints_ask(&mut self, ctx: &egui::Context, images: &[i64]) {
        if self.story.running.load(Ordering::Relaxed) {
            return;
        }
        // previews that were not there yet come back after a growing pause (the cache fills in the background); more
        // previews generated since start the count afresh, with none the band stops asking
        let generated = self.generator.as_ref().map_or(0, |g| g.counter().0);
        if generated != self.story.seen_generated {
            self.story.seen_generated = generated;
            self.story.retries = 0;
        }
        let pause = |retries: u32| std::time::Duration::from_secs(2u64 << retries);
        let retry_due = self.story.retries < MAX_RETRIES && self.story.last_done.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() >= pause(self.story.retries));
        if retry_due {
            self.story.retries += 1;
            for b in std::mem::take(&mut *self.story.misses.lock().unwrap_or_else(|e| e.into_inner())) {
                self.story.asked.remove(&b);
            }
        }
        let next_retry = (self.story.retries < MAX_RETRIES).then(|| pause(self.story.retries) + std::time::Duration::from_millis(100));
        let have = self.story.tints.lock().unwrap_or_else(|e| e.into_inner());
        let missing: Vec<i64> = images.iter().copied().filter(|b| !have.contains_key(b) && !self.story.asked.contains(b)).take(256).collect();
        drop(have);
        if missing.is_empty() {
            return;
        }
        let Some(cache) = self.generator.as_ref().map(|g| g.cache().clone()) else { return };
        let work: Vec<(i64, i64)> = missing.iter().filter_map(|b| self.index.get(b).map(|&i| (*b, preview::store::store_id(*b, self.key(&self.rows[i]))))).collect();
        self.story.asked.extend(missing);
        self.story.running.store(true, Ordering::Relaxed);
        let (tints, running, ctx) = (self.story.tints.clone(), self.story.running.clone(), ctx.clone());
        let (misses, last_done) = (self.story.misses.clone(), self.story.last_done.clone());
        let spawned = sysdirs::thread::Builder::new().name("story-band".into()).spawn(move || {
            // the shared background pool (efficiency cores, one piece of work at a time): the first version read the
            // previews one by one in a thread of its own with a pause after each and needed 25 s for 5 000 photos
            let missed: Vec<i64> = pools::platform::background_run(|| {
                use rayon::prelude::*;
                work.par_iter()
                    .filter_map(|&(image, id)| {
                        if let Some((img, _)) = cache.store().read(id, preview::store::Kind::Small) {
                            let pixels = image_view::Pixels { w: img.width() as usize, h: img.height() as usize, data: img.as_raw().clone() };
                            if pixels.w * pixels.h > 0 && pixels.data.len() >= pixels.w * pixels.h * 3 {
                                tints.lock().unwrap_or_else(|e| e.into_inner()).insert(image, tint_of(&pixels));
                                return None;
                            }
                        }
                        Some(image)
                    })
                    .collect()
            });
            engine::log(&format!("story band: {} tints", tints.lock().unwrap_or_else(|e| e.into_inner()).len()));
            let again = !missed.is_empty();
            misses.lock().unwrap_or_else(|e| e.into_inner()).extend(missed);
            *last_done.lock().unwrap_or_else(|e| e.into_inner()) = Some(sysdirs::clock::Instant::now());
            running.store(false, Ordering::Relaxed);
            ctx.request_repaint();
            if let Some(wait) = next_retry.filter(|_| again) {
                ctx.request_repaint_after(wait);
            }
        });
        if spawned.is_err() {
            self.story.running.store(false, Ordering::Relaxed);
        }
    }

    /// The band under the grid (`rect`: its place); `layout`: the grid's rows, to scroll it. Returns nothing: a click
    /// or drag sets `story.scroll`.
    pub(super) fn story_band_frame(&mut self, ui: &mut egui::Ui, rect: egui::Rect, rows: &crate::grid_rows::RowTable, view_h: f32) {
        self.story.last = Some(rect);
        let Some(seq) = self.sequence() else { return };
        // the photos of the band: the shown ones without those set aside, in the order shown
        let tiles: Vec<(usize, i64)> = self.visible.iter().enumerate().filter_map(|(p, &i)| self.rows.get(i).map(|z| (p, z.image))).filter(|(_, b)| !seq.is_aside(*b)).collect();
        let weights: Vec<f32> = tiles
            .iter()
            .map(|(_, b)| {
                let z = &self.rows[self.index[b]];
                let (w, h) = (z.width.unwrap_or(3) as f32, z.height.unwrap_or(2) as f32);
                let portrait = matches!(z.orientation, Some(6 | 8));
                let a = if h > 0.0 { w / h } else { 1.0 };
                if portrait { 1.0 / a.max(0.1) } else { a }
            })
            .collect();
        let starts: Vec<bool> = tiles.iter().enumerate().map(|(k, (_, b))| k > 0 && seq.group(*b) != seq.group(tiles[k - 1].1)).collect();
        let strokes = layout(&weights, &starts, rect.width());
        let images: Vec<i64> = tiles.iter().map(|t| t.1).collect();
        self.story_tints_ask(ui.ctx(), &images);
        let tints = self.story.tints.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, lr::gray(0x14));
        let inner = rect.shrink2(egui::vec2(0.0, 3.0));
        let grey = [0x60u8, 0x60, 0x60, 0x60];
        for s in &strokes {
            // the mean of the photos the stroke stands for
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for k in s.first..=s.last {
                let t = tints.get(&images[k]).copied().unwrap_or(grey);
                for c in 0..4 {
                    acc[c] += t[c] as u32;
                }
                n += 1;
            }
            let t = [(acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8, (acc[3] / n) as u8];
            let h = inner.height() * (0.2 + 0.8 * t[3] as f32 / 255.0);
            let r = egui::Rect::from_min_max(egui::pos2(rect.left() + s.x0, inner.bottom() - h), egui::pos2((rect.left() + s.x1).max(rect.left() + s.x0 + 1.0), inner.bottom()));
            p.rect_filled(r, 0.0, egui::Color32::from_rgb(t[0], t[1], t[2]));
        }
        // the part of the sequence the grid shows now
        let (top, bottom) = (self.grid_y, self.grid_y + view_h);
        let in_view: Vec<usize> = tiles.iter().enumerate().filter(|(_, (pos, _))| rows.top_of_pos(*pos).is_some_and(|y| y + rows.pitch() > top && y < bottom)).map(|(k, _)| k).collect();
        if let (Some(&a), Some(&b)) = (in_view.first(), in_view.last()) {
            let xa = strokes.iter().find(|s| s.first <= a && a <= s.last).map_or(0.0, |s| s.x0);
            let xb = strokes.iter().find(|s| s.first <= b && b <= s.last).map_or(rect.width(), |s| s.x1);
            let frame = egui::Rect::from_min_max(egui::pos2(rect.left() + xa, rect.top() + 1.0), egui::pos2(rect.left() + xb.max(xa + 2.0), rect.bottom() - 1.0));
            p.rect_stroke(frame, 0.0, egui::Stroke::new(1.0, lr::gray(0xd8)), egui::StrokeKind::Inside);
        }
        // a click or drag scrolls the grid to that photo; the tooltip names it
        let resp = ui.interact(rect, egui::Id::new("story-band"), egui::Sense::click_and_drag());
        if let Some(pt) = resp.interact_pointer_pos().filter(|_| resp.clicked() || resp.dragged()) {
            if let Some(k) = position_at(&strokes, pt.x - rect.left()).filter(|k| *k < tiles.len()) {
                if let Some(y) = rows.top_of_pos(tiles[k].0) {
                    self.story.scroll = Some(crate::grid_jump::center_offset(y, rows.pitch(), view_h, rows.head_cover()));
                }
            }
        }
        if let Some(pt) = resp.hover_pos() {
            if let Some(k) = position_at(&strokes, pt.x - rect.left()).filter(|k| *k < tiles.len()) {
                let name = self.index.get(&tiles[k].1).map(|&i| self.rows[i].name.clone()).unwrap_or_default();
                lr::hover_tip(ui, &resp, &format!("{} · {name}", k + 1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_tile_the_width_and_follow_the_aspect() {
        let s = layout(&[1.5, 0.67, 1.5], &[false, false, false], 100.0);
        assert_eq!(s.len(), 3);
        assert!((s[0].x0 - 0.0).abs() < 1e-3 && (s[2].x1 - 100.0).abs() < 1e-3);
        assert!(s[1].x1 - s[1].x0 < s[0].x1 - s[0].x0, "a portrait is narrower");
        assert!((s[1].x0 - s[0].x1).abs() < 1e-3, "no gap inside a chapter");
    }

    #[test]
    fn a_chapter_start_leaves_a_gap() {
        let s = layout(&[1.0, 1.0, 1.0, 1.0], &[false, false, true, false], 103.0);
        assert!((s[2].x0 - s[1].x1 - CHAPTER_GAP).abs() < 1e-3, "{s:?}");
        assert!(s[2].gap_before);
        assert!((s[3].x1 - 103.0).abs() < 1e-3);
    }

    #[test]
    fn many_photos_merge_into_strokes_of_a_pixel_and_a_half() {
        let w = vec![1.0; 10_000];
        let starts = vec![false; 10_000];
        let s = layout(&w, &starts, 600.0);
        assert!(s.len() <= 400 && s.len() > 100, "{}", s.len());
        assert_eq!(s.first().unwrap().first, 0);
        assert_eq!(s.last().unwrap().last, 9_999);
        assert!(s.windows(2).all(|p| p[0].last + 1 == p[1].first), "every photo is in exactly one stroke");
    }

    #[test]
    fn a_position_maps_back_to_a_photo() {
        let s = layout(&[1.0; 10], &[false; 10], 100.0);
        assert_eq!(position_at(&s, 0.0), Some(0));
        assert_eq!(position_at(&s, 55.0), Some(5));
        assert_eq!(position_at(&s, 500.0), Some(9));
        assert_eq!(position_at(&[], 5.0), None);
    }
}
