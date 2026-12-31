//! Finding the focus stacks of a folder without anybody pointing at them. Times and exposures name what may be one
//! (`library_hdr.rs`), any burst among it; whether it is one the pictures say (`focus::recognize`): seven small ones of
//! each series, those the library keeps for its grid. That happens once per series on one quiet thread, while the
//! folder is open in the grid; what is found waits here until the merge area lists it (`merge_series.rs`).

use eframe::egui;
use focus::recognize::{looked_at, signs, EDGE};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use crate::hdr_ui::SourceRow;
use crate::merge_series::Series;
use crate::App;

/// More photos are no folder to search.
const MOST: usize = 3000;

/// What the pictures said, by the files of a series: true for a focus stack.
type Verdicts = Arc<Mutex<HashMap<Vec<i64>, bool>>>;

/// Photos that may be one stack; where the pictures say no, some of them close in time may be one.
struct Candidate {
    whole: Series,
    parts: Vec<Series>,
}

#[derive(Default)]
pub(crate) struct Finder {
    /// the view the candidates are of
    view: Option<(u64, (usize, i64))>,
    candidates: Vec<Candidate>,
    /// the exposure brackets: their shooting data say it
    brackets: Vec<Series>,
    verdicts: Verdicts,
    stop: Option<Arc<AtomicBool>>,
}

fn files(rows: &[SourceRow]) -> Vec<i64> {
    rows.iter().map(|r| r.file).collect()
}

/// `whole` with those of `close` that are a part of it; those of `close` that are part of none stand for themselves.
fn candidates([whole, close]: [Vec<Series>; 2]) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = whole.into_iter().map(|whole| Candidate { whole, parts: Vec::new() }).collect();
    for s in close {
        match out.iter_mut().find(|c| s.part_of(&c.whole)) {
            Some(c) if s.rows.len() < c.whole.rows.len() => c.parts.push(s),
            Some(_) => {}
            None => out.push(Candidate { whole: s, parts: Vec::new() }),
        }
    }
    out
}

impl Finder {
    /// Is a stack among the photos of the view, as far as they were looked at?
    pub fn any(&self) -> bool {
        !self.brackets.is_empty() || !self.candidates.is_empty() && {
            let v = self.verdicts.lock().unwrap_or_else(|e| e.into_inner());
            let is = |s: &Series| v.get(&files(&s.rows)).copied();
            self.candidates.iter().any(|c| is(&c.whole) == Some(true) || is(&c.whole) == Some(false) && c.parts.iter().any(|p| is(p) == Some(true)))
        }
    }

    /// The stacks found since the last time.
    pub fn take(&mut self) -> Vec<Series> {
        let mut found = std::mem::take(&mut self.brackets);
        if self.candidates.is_empty() {
            return found;
        }
        let v = self.verdicts.lock().unwrap_or_else(|e| e.into_inner());
        let mut open = std::mem::take(&mut self.candidates);
        while let Some(c) = open.pop() {
            match v.get(&files(&c.whole.rows)) {
                Some(true) => found.push(c.whole),
                Some(false) => open.extend(c.parts.into_iter().map(|whole| Candidate { whole, parts: Vec::new() })),
                None => self.candidates.push(c),
            }
        }
        found
    }

    /// Look at the candidates nobody looked at yet; what runs for another view ends.
    fn search(&mut self, series: [Vec<Series>; 2], ctx: &egui::Context) {
        if let Some(s) = self.stop.take() {
            s.store(true, Relaxed);
        }
        self.candidates = candidates(series);
        if self.candidates.is_empty() {
            return;
        }
        let todo: Vec<Vec<Vec<SourceRow>>> = self.candidates.iter().map(|c| std::iter::once(&c.whole).chain(&c.parts).map(|s| s.rows.clone()).collect()).collect();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        let (verdicts, ctx) = (self.verdicts.clone(), ctx.clone());
        sysdirs::thread::spawn(move || {
            library::preview::background_priority_thread();
            for rows in todo {
                for (i, rows) in rows.iter().enumerate() {
                    if stop.load(Relaxed) {
                        return;
                    }
                    let key = files(rows);
                    let known = verdicts.lock().unwrap_or_else(|e| e.into_inner()).get(&key).copied();
                    // (a photo that cannot be read now may be there the next time)
                    let Some(stack) = known.or_else(|| look(rows)) else { break };
                    verdicts.lock().unwrap_or_else(|e| e.into_inner()).insert(key, stack);
                    if stack {
                        ctx.request_repaint();
                    }
                    if stack && i == 0 {
                        break;
                    }
                }
            }
        });
    }
}

/// Do the pictures of these photos show a focus stack? `None`: one is missing.
fn look(rows: &[SourceRow]) -> Option<bool> {
    let t = sysdirs::clock::Instant::now();
    let mut size = None;
    let mut frames = Vec::new();
    for i in looked_at(rows.len()) {
        let r = &rows[i];
        let kept = library::preview::read_stored_of_file(r.file, EDGE);
        let p = match kept {
            Some(p) => p,
            None => library::preview::load(&r.path, &r.format, EDGE).ok()?.0,
        };
        let p = image::DynamicImage::ImageRgb8(p);
        // (all alike: one of them may have been kept in another size)
        let (w, h) = *size.get_or_insert_with(|| {
            let f = (EDGE as f32 / p.width().max(p.height()).max(1) as f32).min(1.0);
            (((p.width() as f32 * f) as u32).max(1), ((p.height() as f32 * f) as u32).max(1))
        });
        let p = if (p.width(), p.height()) == (w, h) { p.to_luma8() } else { p.resize_exact(w, h, image::imageops::FilterType::Triangle).to_luma8() };
        frames.push(p.as_raw().iter().map(|v| *v as f32).collect::<Vec<f32>>());
    }
    let (w, h) = size?;
    let s = signs(&frames, w as usize, h as usize);
    if engine::env::var_os("GRAINEO_MERGE_AREA_TRACE").is_some() {
        eprintln!("merge-find: {} photos from {}: {} (sweep {:.2}, together {:.2}, change {:.3}, places {}) in {:.0} ms", rows.len(), rows[0].name, if s.stack() { "stack" } else { "none" }, s.sweep, s.together, s.change, s.places, t.elapsed().as_secs_f64() * 1000.0);
    }
    Some(s.stack())
}

impl App {
    /// The selection rests in the grid: search the view when it is another one. Returns whether a stack is known in it.
    pub(crate) fn merge_find_start(&mut self, ctx: &egui::Context) -> bool {
        // (another folder shown only to choose photos to add is not the place the area belongs to)
        let elsewhere = self.merge_area.adding.back.as_ref().is_some_and(|b| !self.lib.is_at(&b.place));
        if self.in_grid() && !elsewhere {
            let view = (self.lib.list_version(), self.lib.view_mark());
            if self.merge_area.find.view != Some(view) {
                self.merge_area.find.view = Some(view);
                let candidates = self.lib.focus_series_of_view(MOST);
                self.merge_area.find.search(candidates, ctx);
                self.merge_area.find.brackets = self.lib.brackets_of_view(MOST);
            }
        }
        self.merge_area.find.any()
    }

    /// The area closes: what it took is known again the next time.
    pub(crate) fn merge_find_again(&mut self) {
        self.merge_area.find.view = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A burst with a moving focus and one without, as pictures on the disk: only the first is found, and handed over once.
    #[test]
    fn the_pictures_decide() {
        let dir = sysdirs::temp_dir().join(format!("merge-find-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let burst = |first: i64, wanders: bool| {
            let rows = (0..5)
                .map(|i| {
                    let path = dir.join(format!("B{:03}.png", first + i));
                    // stripes that are strong where the focus is
                    image::RgbImage::from_fn(480, 320, |x, y| {
                        let off = if wanders { (x as f32 / 96.0 - 0.5 - i as f32).abs() } else { 0.0 };
                        let v = 120.0 + if (x / 3 + y / 3) % 2 == 0 { 60.0 } else { -60.0 } / (1.0 + 4.0 * off * off);
                        image::Rgb([v as u8; 3])
                    })
                    .save(&path)
                    .unwrap();
                    SourceRow { file: -first - i, image: first + i, path, name: format!("B{:03}.png", first + i), format: "PNG".into(), camera: None, time: Some(0.01), iso: None, aperture: None, focal: None, capture: Some(first + i), nanos: None, width: Some(480), height: Some(320) }
                })
                .collect();
            crate::merge_series::of_rows(rows, first)
        };
        let mut f = Finder::default();
        // (a stack and the same place right after it are none together, the first part alone is one)
        let part = burst(300, true);
        let mut rows = part.rows.clone();
        rows.extend(burst(400, false).rows);
        let both = crate::merge_series::of_rows(rows, 300);
        f.search([vec![burst(100, true), burst(200, false), both], vec![burst(100, true), part]], &egui::Context::default());
        // (the search runs at background priority: on a busy computer it waits its turn)
        for _ in 0..6000 {
            if f.verdicts.lock().unwrap().len() == 4 {
                break;
            }
            sysdirs::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(f.verdicts.lock().unwrap().len(), 4);
        assert!(f.any());
        let mut found: Vec<(i64, usize)> = f.take().iter().map(|s| (s.stand_in, s.rows.len())).collect();
        found.sort();
        assert_eq!(found, [(100, 5), (300, 5)]);
        assert!(!f.any() && f.take().is_empty(), "handed over once");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
