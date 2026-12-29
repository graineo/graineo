//! The one owner of denoised images: every image is computed once and used by everybody who asks for it (the view, the
//! export, print, copy, stored previews). Nobody else runs the network.
//!
//! - **Key** ([`Key`]): the file as it is on disk, the raw stage and the network – not the strength, which is a mix.
//! - **Asking** ([`Store::obtain`]): from memory, from disk, from the computation of the same key already running, from
//!   a computation that stopped half way, else computed. The caller waits and may give up at any time.
//! - **One computation at a time**, on one thread. Whoever waits holds a claim; the photo on screen goes before outputs,
//!   outputs before photos the user left ([`Store::leave`]: at most [`LEFT`], only while the gate for background work
//!   is open). A higher claim interrupts at the next tile; the interrupted image goes on later where it stopped,
//!   bit-identically (`raw::ai_denoise::Partial`).
//! - **Memory**: the documents hold the images they show, the store only weak references. An interrupted image goes to
//!   disk and out of memory; only when the disk does not take it one stays in memory, until memory is short.
//! - **Disk**: the folder, file format and share of Sigma's bases (`develop::diskcache`). Nothing computed while the
//!   graphics card reported an error is written.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use raw::ai_denoise::{Partial, TileEngine};
use raw::color::M3;
use sysdirs::clock::Instant;

use super::{Fault, Finished, Status};
use crate::doc::Stage;

/// So many photos left before their image was complete are computed to the end; older ones keep their part on disk.
pub const LEFT: usize = 3;
/// A photo left keeps its pixels in memory for this long while the gate for background work is closed.
const HOLD: Duration = Duration::from_secs(20);
/// What an interrupted or withdrawn request answers.
pub const CANCELLED: &str = "cancelled";

/// Which image: the photo's file and the text naming everything it is computed from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub path: PathBuf,
    pub text: Arc<str>,
}

/// What the network computes from: the stage and the way into its colour space and back.
pub(crate) struct Input {
    pub stage: Arc<Stage>,
    pub to: M3,
    pub from: M3,
}

/// Where an image comes from and where it is kept.
pub(crate) trait Source: Send + Sync {
    /// Read the pixels again (a photo that was left). `None`: `keep_going` turned false.
    fn input(&self, keep_going: &(dyn Fn() -> bool + Sync)) -> Result<Option<Input>, String>;
    /// Is the file still the one of the key?
    fn valid(&self) -> bool;
    /// Last step on the finished image.
    fn finish(&self, _input: &Input, _out: &mut Vec<[f32; 3]>) {}
    /// The finished image from disk.
    fn recall(&self) -> Option<Arc<Stage>>;
    /// Write the finished image to disk.
    fn keep(&self, st: &Stage) -> bool;
}

/// An engine that can say what it computed on (`card`, `processor`, `card+processor`).
pub(crate) trait Engine: TileEngine {
    fn used(&self) -> &'static str;
    /// Does the graphics card do the work?
    fn on_card(&self) -> bool {
        false
    }
}

/// Who asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    /// a photo the user left (no claim, [`Store::leave`])
    Left,
    /// export, print, copy
    Output,
    /// the photo on screen
    Screen,
}

/// The world around the store (tests bring their own).
pub(crate) struct Around {
    pub engine: Box<dyn Fn(Rank) -> Result<Box<dyn Engine>, String> + Send + Sync>,
    /// May a photo the user left be computed now? With the memory it needs before it begins, `None` between two tiles.
    pub gate: Box<dyn Fn(Option<u64>) -> bool + Send + Sync>,
    /// how many photos the user left are open
    pub report: Box<dyn Fn(usize) + Send + Sync>,
}

struct Job {
    key: Key,
    source: Arc<dyn Source>,
    claims: Vec<(u64, Rank)>,
    /// computed to the end although nobody waits (counts up, the newest first)
    left: Option<u64>,
    /// the stage was switched off for the photo: nothing goes on by itself
    withdrawn: bool,
    /// order of the last request
    asked: u64,
    input: Option<Input>,
    part: Option<Partial>,
    done: usize,
    total: usize,
    pixels: usize,
    /// seconds of the earlier parts of the computation
    spent: f32,
    /// the graphics card reported an error while it was computed: never written
    doubtful: bool,
    started: Instant,
    tile_started: Instant,
    per_tile: Option<f32>,
    end: Option<Result<Arc<Stage>, String>>,
}

impl Job {
    fn rank(&self) -> Option<Rank> {
        if self.end.is_some() {
            return None;
        }
        self.claims.iter().map(|c| c.1).max().or(self.left.map(|_| Rank::Left))
    }

    /// Order among the jobs: the rank, then the newest photo on screen or left, the oldest output.
    fn order(&self) -> Option<(Rank, i64)> {
        let r = self.rank()?;
        let n = match r {
            Rank::Left => self.left.unwrap_or(0) as i64,
            Rank::Output => -(self.claims.iter().map(|c| c.0).min().unwrap_or(0) as i64),
            Rank::Screen => self.claims.iter().filter(|c| c.1 == Rank::Screen).map(|c| c.0).max().unwrap_or(0) as i64,
        };
        Some((r, n))
    }
}

#[derive(Default)]
struct State {
    jobs: Vec<Job>,
    seq: u64,
    running: Option<Arc<str>>,
    worker: bool,
    /// finished images somebody still holds
    images: Vec<(Arc<str>, Weak<Stage>)>,
    /// the finished image the disk did not take
    held: Option<(Arc<str>, Arc<Stage>)>,
    errors: Vec<(PathBuf, Fault)>,
    finished: Option<Finished>,
    /// photos completed, with the generation of each (the last ones)
    ready: Vec<(u64, PathBuf)>,
    last_per_tile: Option<f32>,
    /// images begun from the first tile, images completed
    begun: u64,
    completed: u64,
    generation: u64,
    engine_used: Option<&'static str>,
}

impl State {
    fn job(&mut self, text: &str) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| &*j.key.text == text)
    }

    fn image(&mut self, text: &str) -> Option<Arc<Stage>> {
        self.images.retain(|(_, w)| w.strong_count() > 0);
        self.images.iter().find(|(t, _)| &**t == text).and_then(|(_, w)| w.upgrade())
    }

    fn remember(&mut self, text: &Arc<str>, st: &Arc<Stage>) {
        self.images.retain(|(t, w)| t != text && w.strong_count() > 0);
        self.images.push((text.clone(), Arc::downgrade(st)));
    }

    fn best(&self) -> Option<&Job> {
        self.jobs.iter().filter(|j| j.order().is_some()).max_by_key(|j| j.order())
    }

    fn left(&self) -> usize {
        self.jobs.iter().filter(|j| j.left.is_some() && j.end.is_none()).count()
    }

    fn drop_claim(&mut self, text: &str, id: u64) {
        if let Some(j) = self.job(text) {
            j.claims.retain(|c| c.0 != id);
        }
        self.tidy();
    }

    /// Jobs nobody waits for any more: a finished one goes; one with tiles done stays as a note that
    /// [`Store::leave`] can take up (its part is on disk), the newest few.
    fn tidy(&mut self) {
        let running = self.running.clone();
        self.jobs.retain(|j| !j.claims.is_empty() || running.as_ref() == Some(&j.key.text) || (j.end.is_none() && !j.withdrawn && (j.left.is_some() || j.done > 0)));
        let mut idle: Vec<u64> = self.jobs.iter().filter(|j| j.rank().is_none() && j.claims.is_empty() && running.as_ref() != Some(&j.key.text)).map(|j| j.asked).collect();
        idle.sort_unstable();
        if idle.len() > 8 {
            let from = idle[idle.len() - 8];
            self.jobs.retain(|j| !(j.rank().is_none() && j.claims.is_empty() && j.asked < from && running.as_ref() != Some(&j.key.text)));
        }
    }

    fn error(&mut self, path: &Path, e: Option<Fault>) {
        self.errors.retain(|(p, _)| p != path);
        if let Some(e) = e {
            self.errors.push((path.to_path_buf(), e));
            if self.errors.len() > 64 {
                self.errors.remove(0);
            }
        }
    }
}

pub(crate) struct Store {
    around: Around,
    state: Mutex<State>,
    changed: Condvar,
    /// one image is read from disk at a time (two requests for the same image read it once)
    reading: Mutex<()>,
}

/// A request in progress; its claim ends with it.
struct Claim<'a> {
    store: &'a Store,
    text: Arc<str>,
    id: u64,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.store.lock().drop_claim(&self.text, self.id);
        self.store.changed.notify_all();
    }
}

fn log(f: impl FnOnce() -> String) {
    if std::env::var_os("GRAINEO_LOG").is_some() {
        eprintln!("ai denoise: {}", f());
    }
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn part_text(key: &Key) -> String {
    format!("{}part\n", key.text)
}

impl Store {
    pub fn new(around: Around) -> Arc<Store> {
        Arc::new(Store { around, state: Mutex::default(), changed: Condvar::new(), reading: Mutex::new(()) })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The finished image without computing: from memory, else from disk.
    pub fn recall(&self, key: &Key, source: &dyn Source) -> Option<Arc<Stage>> {
        if let Some(st) = self.lock().image(&key.text) {
            return Some(st);
        }
        let _one = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = self.lock().image(&key.text) {
            return Some(st);
        }
        let st = source.recall()?;
        log(|| format!("{} read from disk", name(&key.path)));
        self.lock().remember(&key.text, &st);
        Some(st)
    }

    /// The finished image, computed if it is not there. `input` brings the pixels when this request is the one that
    /// needs them. `Err(CANCELLED)`: `keep_going` turned false, or the request was withdrawn ([`Self::withdraw`]); every
    /// other error is the text of a [`Fault`] (what exactly went wrong is in the log).
    pub fn obtain(self: &Arc<Self>, key: &Key, source: Arc<dyn Source>, rank: Rank, input: &dyn Fn() -> Result<Input, String>, keep_going: &dyn Fn() -> bool) -> Result<Arc<Stage>, String> {
        if let Some(st) = self.recall(key, &*source) {
            return Ok(st);
        }
        let mut pixels = None;
        if self.wants_pixels(key) {
            if !keep_going() {
                return Err(CANCELLED.into());
            }
            pixels = Some(input().map_err(|e| self.unreadable(key, e))?);
        }
        let claim = match self.join(key, rank, &mut pixels) {
            Some(c) => c,
            // (it ended meanwhile: finished, or given up)
            None => {
                let there = self.lock().image(&key.text);
                match (there, pixels) {
                    (Some(st), _) => return Ok(st),
                    (None, Some(p)) => self.begin(key, source, rank, p),
                    (None, None) => self.begin(key, source, rank, input().map_err(|e| self.unreadable(key, e))?),
                }
            }
        };
        self.start_worker()?;
        self.changed.notify_all();
        loop {
            // (asked without the lock: it is the caller's code and may ask the store itself)
            let goes_on = keep_going();
            let mut g = self.lock();
            match g.job(&key.text) {
                None => return Err(CANCELLED.into()),
                Some(j) if !j.claims.iter().any(|c| c.0 == claim.id) => return Err(CANCELLED.into()),
                Some(j) => {
                    if let Some(end) = &j.end {
                        let end = end.clone();
                        drop(g);
                        return end;
                    }
                }
            }
            if !goes_on {
                // (the claim ends with its own lock)
                drop(g);
                return Err(CANCELLED.into());
            }
            drop(self.changed.wait_timeout(g, Duration::from_millis(100)));
        }
    }

    /// Does a request of this key have to bring the pixels (no computation there, or one that let go of them)?
    fn wants_pixels(&self, key: &Key) -> bool {
        let mut g = self.lock();
        let running = g.running.as_ref() == Some(&key.text);
        g.job(&key.text).is_none_or(|j| j.end.is_some() || (j.input.is_none() && !running))
    }

    /// Join a computation of this key that is there (running, waiting or stopped half way), with the pixels for it.
    fn join(&self, key: &Key, rank: Rank, pixels: &mut Option<Input>) -> Option<Claim<'_>> {
        let mut g = self.lock();
        g.seq += 1;
        let id = g.seq;
        let running = g.running.as_ref() == Some(&key.text);
        let j = g.job(&key.text).filter(|j| j.end.is_none())?;
        j.claims.push((id, rank));
        j.asked = id;
        j.withdrawn = false;
        if !running && j.input.is_none() {
            j.input = pixels.take();
        }
        Some(Claim { store: self, text: key.text.clone(), id })
    }

    fn begin(&self, key: &Key, source: Arc<dyn Source>, rank: Rank, input: Input) -> Claim<'_> {
        let mut g = self.lock();
        g.seq += 1;
        let id = g.seq;
        let now = Instant::now();
        let (w, h) = (input.stage.w, input.stage.h);
        // (one that just ended with an error: its waiters read the end they were given, the new one begins afresh)
        g.jobs.retain(|j| j.key != *key);
        let per_tile = g.last_per_tile;
        g.jobs.push(Job {
            key: key.clone(),
            source,
            claims: vec![(id, rank)],
            left: None,
            withdrawn: false,
            asked: id,
            input: Some(input),
            part: None,
            done: 0,
            total: raw::ai_denoise::tiles(w, h),
            pixels: w * h,
            spent: 0.0,
            doubtful: false,
            started: now,
            tile_started: now,
            per_tile,
            end: None,
        });
        g.error(&key.path, None);
        Claim { store: self, text: key.text.clone(), id }
    }

    /// The user left the photo: its view waits no longer; an image with at least one tile done is computed to the end in
    /// the background.
    pub fn leave(self: &Arc<Self>, path: &Path) {
        {
            let mut g = self.lock();
            g.seq += 1;
            let seq = g.seq;
            g.jobs.iter_mut().filter(|j| j.key.path == path).for_each(|j| j.claims.retain(|c| c.1 != Rank::Screen));
            if let Some(j) = g.jobs.iter_mut().filter(|j| j.key.path == path && j.end.is_none() && !j.withdrawn && j.done > 0).max_by_key(|j| j.asked) {
                j.left = Some(seq);
            }
            let mut order: Vec<u64> = g.jobs.iter().filter_map(|j| j.left).collect();
            order.sort_unstable();
            if order.len() > LEFT {
                let from = order[order.len() - LEFT];
                g.jobs.iter_mut().filter(|j| j.left.is_some_and(|l| l < from)).for_each(|j| j.left = None);
            }
            g.tidy();
        }
        let _ = self.start_worker();
        self.changed.notify_all();
    }

    /// The stage is switched off for this photo: its open computation ends (what is done stays on disk), an error is
    /// forgotten. Outputs that wait for the image keep it going.
    pub fn withdraw(&self, path: &Path) {
        let mut g = self.lock();
        for j in g.jobs.iter_mut().filter(|j| j.key.path == path) {
            j.left = None;
            j.withdrawn = true;
            j.claims.retain(|c| c.1 == Rank::Output);
        }
        g.tidy();
        g.error(path, None);
        drop(g);
        self.changed.notify_all();
    }

    /// Give up the photos the user left (the button of the activity list); what is done stays on disk.
    pub fn cancel_left(&self) {
        let mut g = self.lock();
        g.jobs.iter_mut().for_each(|j| j.left = None);
        g.tidy();
        drop(g);
        self.changed.notify_all();
    }

    pub fn left(&self) -> usize {
        self.lock().left()
    }

    pub fn error_for(&self, path: &Path) -> Option<Fault> {
        self.lock().errors.iter().find(|(p, _)| p == path).map(|(_, e)| *e)
    }

    /// Forget the failure of this photo: the next request tries again.
    pub fn forget_error(&self, path: &Path) {
        self.lock().error(path, None);
    }

    /// The pixels for the network cannot be had: noted for the photo like a failure of the computation. Returns what
    /// the caller answers.
    fn unreadable(&self, key: &Key, e: String) -> String {
        if e == CANCELLED {
            return e;
        }
        eprintln!("ai denoise {}: {e}", key.path.display());
        self.lock().error(&key.path, Some(Fault::File));
        Fault::File.text().into()
    }

    pub fn finished(&self) -> Option<Finished> {
        self.lock().finished.clone()
    }

    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// Photos completed since the generation `since`.
    pub fn ready_since(&self, since: u64) -> Vec<PathBuf> {
        self.lock().ready.iter().filter(|(n, _)| *n > since).map(|(_, p)| p.clone()).collect()
    }

    /// Images begun from the first tile, and completed, since the program started.
    pub fn runs(&self) -> (u64, u64) {
        let g = self.lock();
        (g.begun, g.completed)
    }

    pub fn engine_used(&self) -> Option<&'static str> {
        self.lock().engine_used
    }

    /// Progress of the computation of `path` somebody waits for (running or waiting for its turn).
    pub fn status_for(&self, path: &Path) -> Option<Status> {
        let g = self.lock();
        g.jobs.iter().filter(|j| j.key.path == path && j.end.is_none() && !j.claims.is_empty()).max_by_key(|j| j.asked).map(|j| status_of(j, &g))
    }

    /// The computation running now, that of `prefer` first.
    pub fn status(&self, prefer: Option<&Path>) -> Option<Status> {
        if let Some(s) = prefer.and_then(|p| self.status_for(p)) {
            return Some(s);
        }
        let g = self.lock();
        let r = g.running.as_ref()?;
        g.jobs.iter().find(|j| j.key.text == *r && j.end.is_none()).map(|j| status_of(j, &g))
    }

    fn start_worker(self: &Arc<Self>) -> Result<(), String> {
        let mut g = self.lock();
        if g.worker {
            return Ok(());
        }
        let me = self.clone();
        sysdirs::thread::Builder::new().name("ai-denoise".into()).spawn(move || me.work()).map_err(|e| {
            eprintln!("ai denoise: {e}");
            Fault::Other.text()
        })?;
        g.worker = true;
        Ok(())
    }

    fn work(self: Arc<Self>) {
        let mut reported = 0;
        loop {
            let left = self.left();
            if left != reported {
                (self.around.report)(left);
                reported = left;
            }
            let next = {
                let g = self.lock();
                match g.best() {
                    Some(j) => Some((j.key.clone(), j.rank() == Some(Rank::Left), j.pixels)),
                    None => {
                        // (a change between the report and here is seen again at the latest after the timeout)
                        let wait = if left > 0 { Duration::from_millis(500) } else { Duration::from_secs(5) };
                        drop(self.changed.wait_timeout(g, wait));
                        None
                    }
                }
            };
            let Some((key, left, pixels)) = next else { continue };
            if left && !(self.around.gate)(Some(pools::need::denoise(pixels as u64).ram)) {
                let g = self.lock();
                drop(self.changed.wait_timeout(g, Duration::from_millis(500)));
                continue;
            }
            self.run(&key);
        }
    }

    /// Must the running computation stop before its next tile? A photo that was left waits here while the gate is
    /// closed, for a while.
    fn goes_on(&self, key: &Key, began_as: Rank) -> bool {
        let closed = Instant::now();
        loop {
            {
                let g = self.lock();
                let Some(best) = g.best() else { return false };
                if best.key.text != key.text {
                    let mine = g.jobs.iter().find(|j| j.key.text == key.text).and_then(|j| j.order());
                    // an older request of the same kind waits until this one is through
                    let same = mine.is_some_and(|m| Some(m.0) == best.rank() && m.0 != Rank::Screen);
                    if !same {
                        return false;
                    }
                } else if best.rank() > Some(began_as) && began_as == Rank::Left {
                    // the user is back: go on at once with the priority of the view
                    return false;
                } else if best.rank() == Some(Rank::Left) && began_as != Rank::Left {
                    // the user left: go on quietly
                    return false;
                }
                if began_as != Rank::Left {
                    return true;
                }
            }
            if (self.around.gate)(None) {
                return true;
            }
            if closed.elapsed() > HOLD || pools::platform::memory_pressure() != pools::platform::Pressure::Normal {
                return false;
            }
            sysdirs::thread::sleep(Duration::from_millis(200));
        }
    }

    fn run(&self, key: &Key) {
        let text = &key.text;
        let (source, rank, input, part, mut spent, mut doubtful) = {
            let mut g = self.lock();
            let Some(j) = g.job(text) else { return };
            let Some(rank) = j.rank() else { return };
            let taken = (j.source.clone(), rank, j.input.take(), j.part.take(), j.spent, j.doubtful);
            g.running = Some(text.clone());
            taken
        };
        let go = || self.goes_on(key, rank);
        // (a panic in a decoder must not end the one thread everybody waits for)
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.compute(key, &*source, rank, input, part, &mut spent, &mut doubtful, &go))).unwrap_or_else(|_| Outcome::Failed(Fault::Other, "internal error".into()));
        match r {
            Outcome::Complete(st) => {
                {
                    let mut g = self.lock();
                    g.remember(text, &st);
                    g.completed += 1;
                    g.finished = Some(Finished { path: key.path.clone(), seconds: spent, complete: true, seq: g.finished.as_ref().map_or(1, |f| f.seq + 1), at: Instant::now() });
                    if let Some(j) = g.job(text) {
                        j.end = Some(Ok(st.clone()));
                        j.left = None;
                    }
                    g.generation += 1;
                    let n = g.generation;
                    g.ready.push((n, key.path.clone()));
                    let over = g.ready.len().saturating_sub(256);
                    g.ready.drain(..over);
                }
                self.changed.notify_all();
                let t = Instant::now();
                let kept = !doubtful && source.valid() && source.keep(&st);
                log(|| format!("{} {} ({:.1} s)", name(&key.path), if kept { "kept on disk" } else { "not kept on disk" }, t.elapsed().as_secs_f32()));
                if kept {
                    develop::diskcache::forget_image(&key.path, &part_text(key));
                }
                let mut g = self.lock();
                if !kept && source.valid() && pools::platform::memory_pressure() == pools::platform::Pressure::Normal {
                    g.held = Some((text.clone(), st));
                } else if g.held.as_ref().is_some_and(|(t, _)| t == text) {
                    g.held = None;
                }
                g.running = None;
                g.tidy();
            }
            Outcome::Stopped(input, part) => self.set_aside(key, &*source, input, part, spent, doubtful),
            Outcome::Gone => {
                let mut g = self.lock();
                g.running = None;
                g.jobs.retain(|j| j.key.text != *text);
            }
            Outcome::Failed(fault, e) => {
                eprintln!("ai denoise {}: {e}", key.path.display());
                let mut g = self.lock();
                g.error(&key.path, Some(fault));
                g.finished = Some(Finished { path: key.path.clone(), seconds: spent, complete: false, seq: g.finished.as_ref().map_or(1, |f| f.seq + 1), at: Instant::now() });
                if let Some(j) = g.job(text) {
                    j.end = Some(Err(fault.text().into()));
                    j.left = None;
                }
                g.generation += 1;
                g.running = None;
                g.tidy();
            }
        }
        self.changed.notify_all();
    }

    /// An interrupted image: the part to disk and out of memory, unless it goes on at once (a photo that was left:
    /// while the gate is open).
    fn set_aside(&self, key: &Key, source: &dyn Source, input: Option<Input>, part: Option<Partial>, spent: f32, doubtful: bool) {
        let text = &key.text;
        let (w, h) = input.as_ref().map_or((0, 0), |i| (i.stage.w, i.stage.h));
        let open = (self.around.gate)(None);
        let mut g = self.lock();
        g.running = None;
        let again = g.best().is_some_and(|j| j.key.text == *text && (open || j.rank() > Some(Rank::Left)));
        let mut part = part;
        if let Some(j) = g.job(text) {
            j.spent = spent;
            j.doubtful = doubtful;
            if again {
                j.input = input;
                j.part = part;
                return;
            }
            // (the pixels of a photo somebody waits for are held by that document anyway)
            j.input = input.filter(|_| !j.claims.is_empty());
        }
        drop(g);
        let Some(p) = part.take().filter(|p| p.next > 0 && source.valid()) else {
            self.lock().tidy();
            return;
        };
        let t = Instant::now();
        let kept = !doubtful && develop::diskcache::keep_image(&key.path, &part_text(key), &format!("next={}\n", p.next), w, h, p.out.as_flattened(), None).is_ok();
        log(|| format!("{} set aside after {} tiles ({}, {:.1} s)", name(&key.path), p.next, if kept { "on disk" } else { "in memory" }, t.elapsed().as_secs_f32()));
        let mut g = self.lock();
        if !kept {
            // one at a time in memory, and none while memory is short
            let room = pools::platform::memory_pressure() == pools::platform::Pressure::Normal;
            for j in g.jobs.iter_mut() {
                if j.part.take().is_some() {
                    j.done = 0;
                }
            }
            if let Some(j) = g.job(text) {
                if room {
                    j.part = Some(p);
                } else {
                    j.done = 0;
                }
            }
        }
        g.tidy();
    }

    #[allow(clippy::too_many_arguments)]
    fn compute(&self, key: &Key, source: &dyn Source, rank: Rank, input: Option<Input>, part: Option<Partial>, spent: &mut f32, doubtful: &mut bool, go: &(dyn Fn() -> bool + Sync)) -> Outcome {
        let text = &key.text;
        // the user came back and an image was completed by another program of the same cache, or the file changed
        if input.is_none() && !source.valid() {
            return Outcome::Gone;
        }
        let input = match input {
            Some(i) => i,
            None => match source.input(go) {
                Ok(Some(i)) => i,
                Ok(None) => return Outcome::Stopped(None, part),
                Err(e) if e == CANCELLED => return Outcome::Gone,
                Err(e) => return Outcome::Failed(Fault::File, e),
            },
        };
        let (w, h) = (input.stage.w, input.stage.h);
        let part = part.or_else(|| {
            let k = develop::diskcache::kept_image(&key.path, &part_text(key)).filter(|k| (k.width, k.height) == (w, h))?;
            let next = k.note.strip_prefix("next=")?.trim_end().parse().ok().filter(|n| *n <= raw::ai_denoise::tiles(w, h))?;
            Some(Partial { out: pixels(k.data), next })
        });
        let mut part = part.unwrap_or_else(|| Partial::new(w, h));
        let first = part.next;
        let begun = Instant::now();
        {
            let mut g = self.lock();
            if first == 0 {
                g.begun += 1;
            }
            let per_tile = g.last_per_tile;
            if let Some(j) = g.job(text) {
                (j.done, j.total, j.started, j.tile_started) = (first, raw::ai_denoise::tiles(w, h), begun, begun);
                j.per_tile = j.per_tile.or(per_tile);
            }
        }
        log(|| format!("{} {w}×{h} from tile {first} of {} ({rank:?})", name(&key.path), raw::ai_denoise::tiles(w, h)));
        let progress = |done: usize, total: usize| {
            let mut g = self.lock();
            if let Some(j) = g.job(text) {
                (j.done, j.total, j.tile_started) = (done, total, Instant::now());
                if done > first {
                    j.per_tile = Some(begun.elapsed().as_secs_f32() / (done - first) as f32);
                }
            }
        };
        let errors = pools::gpu_errors();
        let engine = match (self.around.engine)(rank) {
            Ok(e) => e,
            Err(e) => return Outcome::Failed(Fault::Module, e),
        };
        // (on the card the threads only bring and fetch the tiles: at the lowest priority a busy computer lets them wait
        // for seconds, with the card in their hands and the view waiting for it)
        let r = super::pool(rank == Rank::Left && !engine.on_card()).install(|| raw::ai_denoise::resume(&*engine, &input.stage.px, w, h, &input.to, &input.from, &mut part, &progress, go));
        *spent += begun.elapsed().as_secs_f32();
        *doubtful |= pools::gpu_errors() != errors;
        {
            let mut g = self.lock();
            g.engine_used = Some(engine.used());
            let per = g.job(text).map(|j| {
                j.done = part.next;
                j.per_tile
            });
            if part.next > first {
                g.last_per_tile = per.flatten().or(g.last_per_tile);
            }
        }
        crate::timings::lap(if engine.used() == "processor" { "CPU AI denoise" } else { "GPU AI denoise" }, begun.elapsed());
        match r {
            Err(e) => Outcome::Failed(Fault::Other, e),
            Ok(false) => Outcome::Stopped(Some(input), Some(part)),
            Ok(true) => {
                log(|| format!("{} complete: {:.1} s in all, {}", name(&key.path), *spent, engine.used()));
                let mut out = part.out;
                source.finish(&input, &mut out);
                // at full strength no noise is left for the classic noise reduction
                Outcome::Complete(Arc::new(Stage::new(out, w, h, None)))
            }
        }
    }
}

enum Outcome {
    Complete(Arc<Stage>),
    Stopped(Option<Input>, Option<Partial>),
    /// the file changed or is gone
    Gone,
    Failed(Fault, String),
}

fn status_of(j: &Job, g: &State) -> Status {
    Status {
        path: j.key.path.clone(),
        done: j.done,
        total: j.total,
        started: j.started,
        tile_started: j.tile_started,
        per_tile: j.per_tile,
        running: g.running.as_ref() == Some(&j.key.text),
        left: j.claims.is_empty(),
    }
}

/// Interleaved values as pixels, without copying where the allocation allows it.
pub(crate) fn pixels(data: Vec<f32>) -> Vec<[f32; 3]> {
    bytemuck::allocation::try_cast_vec(data).unwrap_or_else(|(_, data)| data.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect())
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
