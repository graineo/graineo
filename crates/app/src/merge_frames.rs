//! The frames of a focus stack as pictures lying on its result, for looking through them in the merge area
//! (`merge_area.rs`): textures of all frames in a small size, sharper ones around the frame looked at. The engine
//! develops them with the photo's settings (`Job::StackFrame`); what it needs is made with the merge, or afterwards by
//! a quiet thread ([`Maker`]) that steps back for the user and for everything else.

use eframe::egui;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Duration;
use sysdirs::clock::Instant;

/// Longest edge of the sharp pictures.
const LARGE: usize = 1700;
/// Sharp pictures kept to each side of the frame looked at.
const AROUND: usize = 6;
/// Texture memory of all small pictures together.
const SMALL_BYTES: f32 = 96e6;
/// Jobs on their way at a time. One while something is merged: they take the processor from it, and it is cancelled
/// only between two frames, which then take many times as long.
pub(crate) fn in_flight() -> usize {
    if rawdev::merged::busy_files().is_empty() { 3 } else { 1 }
}
/// A picture that was not there yet is asked for again after this.
const AGAIN: Duration = Duration::from_millis(700);

/// Longest edge of the small pictures of `n` frames: as large as the memory allows.
fn small_edge(n: usize) -> usize {
    ((SMALL_BYTES / 4.0 / n.max(1) as f32 * 1.5).sqrt() as usize).clamp(240, 800)
}

/// The order the pictures are wanted in: the frame looked at (small, then sharp), its neighbours, first those in the
/// direction of the last step, then the other small ones from near to far.
fn order(n: usize, at: usize, forward: bool, looking: bool) -> impl Iterator<Item = (usize, bool)> {
    let near = move |d: usize| {
        let (a, b) = (at.checked_add(d).filter(|i| *i < n), at.checked_sub(d));
        if forward { [a, b] } else { [b, a] }
    };
    let first = [(at, false), (at, true)].into_iter().filter(move |_| at < n).take(if looking { 2 } else { 1 });
    let small_near = (1..=AROUND).flat_map(near).flatten().map(|i| (i, false));
    let sharp = (1..=if looking { AROUND } else { 0 }).flat_map(near).flatten().map(|i| (i, true));
    let rest = (AROUND + 1..n.max(AROUND + 1)).flat_map(near).flatten().map(|i| (i, false));
    first.chain(small_near).chain(sharp).chain(rest)
}

struct Picture {
    tex: egui::TextureHandle,
    /// what it was made for ([`Frames::stand`])
    stand: u64,
}

#[derive(Default)]
pub(crate) struct Frames {
    file: i64,
    /// key of the result the pictures were first wanted for, the area they show and [`rawdev::focus_frames::laid`]
    key: String,
    area: [usize; 4],
    laid: u32,
    settings: u64,
    /// counts what the pictures depend on (another choice of frames alone changes nothing about them): earlier ones
    /// stay on screen until the new ones are there
    stand: u64,
    small_edge: usize,
    small: BTreeMap<usize, Picture>,
    large: BTreeMap<usize, Picture>,
    asked: Vec<(usize, bool, Instant)>,
    /// not there yet: asked for again after [`AGAIN`]
    waiting: Vec<(usize, bool, Instant)>,
    at: usize,
    forward: bool,
    maker: Option<Maker>,
}

/// What the pictures are made for.
pub(crate) struct Wanted<'a> {
    pub file: i64,
    pub key: &'a str,
    /// the area of the result on the sensor
    pub area: [usize; 4],
    pub settings: &'a crate::Settings,
    pub n: usize,
    pub at: usize,
    /// a frame is on screen (not the result)
    pub looking: bool,
}

impl Frames {
    /// Once per frame while the area is open: ask for what is missing. Returns the picture of the frame looked at.
    pub fn step(&mut self, ctx: &egui::Context, worker: &engine::jobs::Worker<crate::photo_display::Received>, id: engine::DocId, w: &Wanted) -> Option<egui::TextureId> {
        let settings = crate::hdr_paint::settings_hash(w.settings);
        if self.file != w.file || self.small_edge != small_edge(w.n) {
            *self = Frames { file: w.file, small_edge: small_edge(w.n), forward: true, stand: self.stand, ..Default::default() };
        }
        self.show(w.key, w.area, rawdev::focus_frames::laid(), settings);
        if self.at != w.at {
            self.forward = w.at > self.at;
            self.at = w.at;
        }
        self.large.retain(|i, _| i.abs_diff(w.at) <= AROUND + 2);
        let in_flight = in_flight();
        self.waiting.retain(|a| a.2.elapsed() < AGAIN);
        // (a lost answer does not hold its place for ever)
        self.asked.retain(|a| a.2.elapsed() < Duration::from_secs(20));
        let missing: Vec<(usize, bool)> = order(w.n, w.at, self.forward, w.looking).filter(|(i, large)| self.missing(*i, *large)).take(in_flight).collect();
        for (i, large) in missing {
            if self.asked.len() >= in_flight {
                break;
            }
            self.asked.push((i, large, Instant::now()));
            worker.send(engine::jobs::Job::StackFrame {
                id,
                key: self.key.clone(),
                i,
                edge: if large { LARGE } else { self.small_edge },
                settings: w.settings.clone(),
                settings_hash: settings,
                ahead: !(w.looking && i == w.at),
            });
        }
        if let Some(m) = &self.maker {
            m.shared.at.store(w.at, SeqCst);
            m.shared.looking.store(w.looking, SeqCst);
        }
        if !self.waiting.is_empty() {
            ctx.request_repaint_after(AGAIN);
        }
        // the sharp one of this stand, else the small one of it, else what there was before the change
        let here = |m: &BTreeMap<usize, Picture>| m.get(&w.at).map(|p| (p.stand == self.stand, p.tex.id()));
        let (large, small) = (here(&self.large), here(&self.small));
        [large.filter(|p| p.0), small.filter(|p| p.0), large, small].into_iter().flatten().next().map(|p| p.1)
    }

    /// What the pictures have to show now; all are wanted anew if that is something else than before.
    fn show(&mut self, key: &str, area: [usize; 4], laid: u32, settings: u64) {
        if self.key.is_empty() || (self.area, self.laid, self.settings) != (area, laid, settings) {
            (self.key, self.area, self.laid, self.settings) = (key.to_string(), area, laid, settings);
            self.stand += 1;
            self.asked.clear();
            self.waiting.clear();
        }
    }

    fn missing(&self, i: usize, large: bool) -> bool {
        let there = if large { &self.large } else { &self.small };
        there.get(&i).is_none_or(|p| p.stand != self.stand) && !self.asked.iter().chain(&self.waiting).any(|a| (a.0, a.1) == (i, large))
    }

    /// Answer of `Job::StackFrame`.
    pub fn arrived(&mut self, ctx: &egui::Context, key: &str, i: usize, edge: usize, settings: u64, image: Option<egui::ColorImage>) {
        if key != self.key || settings != self.settings {
            return;
        }
        let large = edge == LARGE;
        self.asked.retain(|a| (a.0, a.1) != (i, large));
        match image {
            Some(im) => {
                let tex = ctx.load_texture("stack-frame", im, egui::TextureOptions::LINEAR);
                if large { &mut self.large } else { &mut self.small }.insert(i, Picture { tex, stand: self.stand });
            }
            None => self.waiting.push((i, large, Instant::now())),
        }
        ctx.request_repaint();
    }

    /// Make the pictures that are missing, quietly (once per stack; `make` ends at once when all are there).
    pub fn make(&mut self, ctx: &egui::Context, src: &rawdev::merged::MergedSource) {
        if self.file == src.file && self.maker.as_ref().is_none_or(|m| m.key != src.key) {
            self.maker = Some(Maker::start(ctx.clone(), src.clone()));
        }
    }

    /// Is there any picture of frame `i` (also one from before a change)?
    pub fn has(&self, i: usize) -> bool {
        self.large.contains_key(&i) || self.small.contains_key(&i)
    }

    /// Small pictures there for the frames as they are now.
    pub fn ready(&self) -> usize {
        self.small.values().filter(|p| p.stand == self.stand).count()
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    at: AtomicUsize,
    looking: AtomicBool,
}

/// The quiet thread that makes the pictures of a stack merged before there were any. Ends with the area.
struct Maker {
    key: String,
    shared: Arc<Shared>,
}

impl Drop for Maker {
    fn drop(&mut self) {
        self.shared.stop.store(true, SeqCst);
    }
}

impl Maker {
    fn start(ctx: egui::Context, src: rawdev::merged::MergedSource) -> Maker {
        let shared = Arc::new(Shared::default());
        let (key, s) = (src.key.clone(), shared.clone());
        crate::hdr_ui::spawn(move || {
            pools::platform::background_priority();
            let next = |missing: &[usize]| loop {
                if s.stop.load(SeqCst) {
                    return None;
                }
                let at = s.at.load(SeqCst);
                let near = missing.iter().copied().min_by_key(|i| i.abs_diff(at));
                // the frame on screen is not there: it is made right away, everything else waits for a quiet moment
                let watched = s.looking.load(SeqCst) && near == Some(at);
                let quiet = library::upkeep::gate().is_ok() && pools::foreground::idle();
                if !library::upkeep::memory_short() && !crate::merge_jobs::any() && (watched || quiet) {
                    return near;
                }
                sysdirs::thread::sleep(Duration::from_millis(150));
            };
            if let Err(e) = rawdev::focus_frames::make(&src, &next, &|_| ctx.request_repaint()) {
                engine::log(&format!("stack frames: {e}"));
            }
        });
        Maker { key, shared }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_looked_at_comes_first_and_every_small_one_comes() {
        let o: Vec<_> = order(100, 40, true, true).collect();
        assert_eq!(o[..4], [(40, false), (40, true), (41, false), (39, false)]);
        assert_eq!(order(100, 40, false, true).nth(2), Some((39, false)));
        for i in 0..100 {
            assert_eq!(o.iter().filter(|p| **p == (i, false)).count(), 1, "{i}");
        }
        assert_eq!(o.iter().filter(|p| p.1).count(), 2 * AROUND + 1);
        assert!(order(100, 40, true, false).all(|p| !p.1), "nobody looks at a frame: no sharp ones");
        assert_eq!(order(0, 0, true, true).count(), 0);
        assert_eq!(order(2, 1, true, true).filter(|p| !p.1).count(), 2);
    }

    /// A frame left out gives another result, but every frame looks as before; another area, place or development
    /// changes them.
    #[test]
    fn only_what_changes_the_pictures_asks_for_them_anew() {
        let mut f = Frames::default();
        let whole = [0, 0, 600, 400];
        let mut stand = |key, area, laid, settings| {
            f.show(key, area, laid, settings);
            (f.stand, f.key.clone())
        };
        assert_eq!(stand("a", whole, 1, 7), (1, "a".to_string()));
        // (answers of jobs sent before still count: they carry the first key)
        assert_eq!(stand("b", whole, 1, 7), (1, "a".to_string()));
        assert_eq!(stand("c", [4, 4, 590, 390], 1, 7), (2, "c".to_string()));
        assert_eq!(stand("c", [4, 4, 590, 390], 2, 7).0, 3);
        assert_eq!(stand("c", [4, 4, 590, 390], 2, 8).0, 4);
    }

    #[test]
    fn the_small_pictures_stay_within_their_memory() {
        for n in [2, 24, 100, 200] {
            let e = small_edge(n) as f32;
            assert!((240.0..=800.0).contains(&e) && n as f32 * e * e / 1.5 * 4.0 <= SMALL_BYTES * 1.05, "{n}: {e}");
        }
    }
}
