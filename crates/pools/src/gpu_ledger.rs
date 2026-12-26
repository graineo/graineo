//! The memory book of the compute device: every image-sized buffer that lives longer than one stage books its bytes
//! here, against one budget – the one owner of the card's budget ([`Ledger::budget`]).
//!
//! **The budget** is what the card gives the process, as the native API reports it when the device opens (patched
//! wgpu-hal, [`crate::gpu_device::card_memory`]; wgpu itself reports no memory size), [`NATIVE_SHARE`] of it (the
//! window's textures and the driver need the rest); integrated cards share the physical memory and keep the share
//! [`crate::GPU_MEMORY_SHARE`] of it ([`card_budget`]). An out-of-memory error lowers it for the session
//! ([`Ledger::learn_out_of_memory`]): jobs that no longer fit compute on the processor one by one, the card stays on.
//! There is one book for the process ([`process_book`]); a device opened again after a loss ([`crate::gpu_health`])
//! sets its own card's budget in the same book, so owners stay registered across devices.
//!
//! **What is really free** (discrete cards, [`Meter`]): the card also holds what no booking knows – the window's
//! textures, buffers of a running job, the blocks the allocator keeps, other programs. Where the native API reports
//! the usage, the book reads it before a job ([`Ledger::measure`]) and plans with what is left ([`room_for_bookings`]);
//! its own bookings are part of the reported usage and are not taken off twice. The reading is taken only while no job
//! has the card ([`look`]), so a job's own buffers never count against itself. Before, the book planned with a fixed
//! share of the card and learnt the rest from out-of-memory errors: with the card filled by the window it fell to
//! [`FLOOR`] with nothing booked, and stayed low for minutes after the card was free again.
//!
//! Before, five places kept their own accounts next to [`crate::GpuDevice::fits`], which only checked one request
//! against the budget: the resident images of the Sigma output (4 images / 1 GB), the inputs of the Quattro chain,
//! the idle buffers of the buffer pools (a share of the memory), the resident detail stage of other RAW formats
//! (no account at all) and the images of the card chain. Together they could exceed the card's memory without any of
//! them noticing.
//!
//! Now:
//! - A buffer books its bytes in a [`Class`] and gets a [`Booking`]; dropping the booking gives the bytes back.
//! - Owners of resting buffers (kept for a later job: resident images, idle pool buffers, the cached work buffers and
//!   the prepared images of the Sigma noise reduction) register an [`Evict`]: they list what rests ([`Resting`]) and
//!   give one back on request. The book is their one clearing owner:
//!   - [`Ledger::book`] (and `fits`) make room first, least recently used first across all owners, until the request
//!     fits; what does not fit even then is refused (the caller computes on the processor instead of the card running
//!     out of memory);
//!   - after [`KEEP`] without use a resting buffer is given back (one sweeper thread per book): on Apple Silicon the
//!     card's memory is the machine's memory, on small graphics cards every byte left lying counts. Not a costly one
//!     ([`Resting::costly`]: it would have to be computed again), which goes only under pressure or for room;
//!   - under memory pressure ([`relieve`]): "warn" gives back what was kept only for work ahead (neighbour photos) and
//!     what rested [`WARN_KEEP`]; "critical" everything resting.
//! - The state goes to stderr as one line (`gpu memory: …`) whenever buffers are given back (unused, pressure), and –
//!   with `GRAINEO_GPU_TIMING=1` – after every eviction and refusal and whenever it changed after a job or while idle. [`Ledger::state`] gives
//!   it to tests, [`Ledger::report`] as text.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use sysdirs::clock::Instant;

/// How long a resting buffer stays unused before the book gives it back. A series of slider steps or exports reuses
/// it; a photo looked at for longer than this pays one new allocation (tens of milliseconds) at its next change.
pub const KEEP: Duration = Duration::from_secs(20);

/// Under memory pressure "warn": resting buffers unused this long go at once (a slider drag in progress keeps its own).
pub const WARN_KEEP: Duration = Duration::from_secs(5);

/// Share of the native card budget the computing paths plan with: the window's textures (the photo at full size as
/// f16, 8 bytes per pixel) and the driver need the rest.
pub const NATIVE_SHARE: f64 = 0.75;

/// A learnt budget never goes below this (previews and small jobs stay on the card).
pub const FLOOR: u64 = 128 << 20;

/// A budget lowered by out-of-memory errors comes back step by step: after this long without another one it rises by
/// [`RECOVER_STEP`] of the gap to the card's budget. Out-of-memory errors are often passing (another program or the
/// window held card memory for a while); a budget that only ever fell left a small card at its floor for the rest of
/// the session (it fell 705 → 528 → 396 MB on a 2 GB card and never rose again).
pub const RECOVER_AFTER: Duration = Duration::from_secs(120);
/// Share of the gap a step gives back (one quarter: four quiet periods bring back about two thirds of it).
pub const RECOVER_STEP: u64 = 4;

/// How long a reading of the card's usage serves ([`Ledger::measure`]).
pub const READING: Duration = Duration::from_millis(100);

/// What the card itself says: the memory the system gives the process now, and what the process has in use of it
/// (every device of the process, this book's bookings included).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub budget: u64,
    pub usage: u64,
}

/// Reads the card's usage ([`crate::gpu_device::meter`]); `None` when the API says nothing (any more).
pub type Meter = Arc<dyn Fn() -> Option<Reading> + Send + Sync>;

/// What stays free of a measured card: the window's next texture and the difference between a job's estimate and its
/// buffers. A sixteenth of the card, at least 64 MB.
fn reserve(card: u64) -> u64 {
    (card / 16).max(64 << 20)
}

/// The bytes all bookings together may take on a card that reads `r` while `booked` bytes are booked: the card less
/// what others hold (the usage without the bookings, which are part of it) and the [`reserve`]. Pure for the test.
pub fn room_for_bookings(r: Reading, booked: u64) -> u64 {
    let others = r.usage.saturating_sub(booked);
    r.budget.saturating_sub(others).saturating_sub(reserve(r.budget))
}

/// Budget of a compute device when it opens: `native` is the card's own budget as the native API reports it
/// ([`crate::gpu_device::card_memory`]). Integrated cards share the physical memory (a share of it, as before);
/// a discrete card [`NATIVE_SHARE`] of its own memory; unknown: a share of the physical memory, at most 4 GB (2 GB
/// when that is unknown too). Pure for the test.
pub fn card_budget(kind: wgpu::DeviceType, physical: Option<u64>, native: Option<u64>) -> u64 {
    let share = physical.map(|m| (m as f64 * crate::GPU_MEMORY_SHARE) as u64).unwrap_or(2 << 30);
    match (kind, native) {
        (wgpu::DeviceType::IntegratedGpu, _) => share,
        (_, Some(n)) if n > 0 => ((n as f64 * NATIVE_SHARE) as u64).max(FLOOR),
        _ => share.min(4 << 30),
    }
}

/// What a booked buffer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// an input kept on the card between jobs (Sigma base, Quattro inputs, detail stage of other formats)
    Resident = 0,
    /// images of a running chain ([`crate::GpuImage`])
    Work = 1,
    /// idle buffers of the buffer pools and cached work buffers
    Pool = 2,
}

const CLASSES: usize = 3;
const NAMES: [&str; CLASSES] = ["resident", "work", "pool"];

/// One resting buffer (or set of buffers given back together) of an owner.
#[derive(Clone, Copy, Debug)]
pub struct Resting {
    /// the owner's name for it, handed back to [`Evict::evict`]
    pub id: u64,
    /// when a job used it last
    pub used: Instant,
    /// kept only for work ahead (a neighbour photo computed ahead, see [`crate::card::ahead`])
    pub ahead: bool,
    pub bytes: u64,
    /// giving it back means computing it again (not just a new allocation or an upload): it stays while unused and
    /// goes only as work ahead, under memory pressure "critical" or when another owner needs the room
    pub costly: bool,
}

/// An owner of resting buffers that can give them back.
pub trait Evict: Send + Sync {
    /// Its resting buffers that could be given back right now (busy ones are left out). Must not wait for a lock a
    /// job holds: the book asks while a job books its buffers.
    fn resting(&self) -> Vec<Resting>;
    /// Gives back the resting buffer `id`; the bytes freed (0 when it is busy or gone meanwhile). Must not wait either.
    fn evict(&self, id: u64) -> u64;
}

/// Which resting buffers [`Ledger::release`] gives back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// unused for at least this long
    Unused(Duration),
    /// kept only for work ahead, of any age
    Ahead,
    /// all
    All,
}

/// Memory pressure of the system, for [`relieve`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relief {
    Warn,
    Critical,
}

/// The bytes of one buffer in the book; given back on drop.
pub struct Booking {
    ledger: Arc<Inner>,
    class: Class,
    bytes: u64,
}

impl Booking {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for Booking {
    fn drop(&mut self) {
        self.ledger.used[self.class as usize].fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

impl std::fmt::Debug for Booking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Booking({:?}, {} bytes)", self.class, self.bytes)
    }
}

type Owners = Vec<(&'static str, Weak<dyn Evict>)>;

struct Inner {
    /// the card's budget ([`card_budget`] of the device in use)
    budget: AtomicU64,
    /// lowered by out-of-memory errors (`u64::MAX`: nothing learnt), see [`Ledger::learn_out_of_memory`]
    learnt: AtomicU64,
    /// the last out-of-memory error or recovery step (see [`RECOVER_AFTER`])
    learnt_at: Mutex<Option<Instant>>,
    /// how the card's usage is read (`None`: unknown, or a card that shares the machine's memory)
    meter: Mutex<Option<Meter>>,
    /// when it was read last (`None`: read at the next occasion), and what it said
    read: Mutex<(Option<Instant>, Option<Reading>)>,
    /// [`room_for_bookings`] of the last reading (`u64::MAX`: not measured)
    measured: AtomicU64,
    /// the least measured since the last out-of-memory error: with clearly more the lesson is over
    tightest: AtomicU64,
    used: [AtomicU64; CLASSES],
    owners: Mutex<Owners>,
    /// one eviction round at a time (an owner's `evict` may book again)
    evicting: Mutex<()>,
    refused: AtomicU64,
    evicted: AtomicU64,
    /// bytes given back by [`Ledger::release`] (unused, pressure)
    released: AtomicU64,
    /// the sweeper thread runs
    sweeping: std::sync::Once,
    /// the state written last (`log_if_changed`)
    logged: Mutex<String>,
}

/// The state of a book, for tests and measurements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub resident: u64,
    pub work: u64,
    pub pool: u64,
    pub evicted: u64,
    pub refused: u64,
    pub released: u64,
}

/// Test hook `GRAINEO_GPU_BUDGET_MB=<n>` (with `GRAINEO_DATA_DIR`, or in a cargo test program): the card's budget,
/// whatever the card reports (a small card on a large one).
pub fn test_budget() -> Option<u64> {
    static B: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *B.get_or_init(|| {
        if std::env::var_os("GRAINEO_DATA_DIR").is_none() && sysdirs::test_program_dir().is_none() {
            return None;
        }
        let mb: u64 = std::env::var("GRAINEO_GPU_BUDGET_MB").ok()?.trim().parse().ok()?;
        (mb > 0).then_some(mb << 20)
    })
}

/// A memory book (the process has one, [`process_book`]; tests make their own).
#[derive(Clone)]
pub struct Ledger(Arc<Inner>);

/// The one book of the process: every compute device books here, also one opened again after a loss.
pub fn process_book() -> &'static Ledger {
    static BOOK: std::sync::OnceLock<Ledger> = std::sync::OnceLock::new();
    BOOK.get_or_init(|| Ledger::new(card_budget(wgpu::DeviceType::Other, crate::physical_memory(), None)))
}

impl Ledger {
    pub fn new(budget: u64) -> Ledger {
        Ledger(Arc::new(Inner {
            budget: AtomicU64::new(budget),
            learnt: AtomicU64::new(u64::MAX),
            learnt_at: Mutex::new(None),
            meter: Mutex::new(None),
            read: Mutex::new((None, None)),
            measured: AtomicU64::new(u64::MAX),
            tightest: AtomicU64::new(u64::MAX),
            used: Default::default(),
            owners: Mutex::new(Vec::new()),
            evicting: Mutex::new(()),
            refused: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
            released: AtomicU64::new(0),
            sweeping: std::sync::Once::new(),
            logged: Mutex::new(String::new()),
        }))
    }

    /// The bytes all booked buffers may take together: the card's budget, lowered by what is really free as last read
    /// ([`Self::measure`]) and by what out-of-memory errors taught.
    pub fn budget(&self) -> u64 {
        self.0.budget.load(Ordering::Relaxed).min(self.0.learnt.load(Ordering::Relaxed)).min(self.0.measured.load(Ordering::Relaxed))
    }

    /// How the usage of the device in use is read (`None`: not at all, the budget is the card's share as before).
    pub fn set_meter(&self, meter: Option<Meter>) {
        *lock(&self.0.meter) = meter;
        *lock(&self.0.read) = (None, None);
        self.0.measured.store(u64::MAX, Ordering::Relaxed);
        self.0.tightest.store(u64::MAX, Ordering::Relaxed);
        self.measure(Instant::now());
    }

    /// Reads what is really free on the card, unless the last reading is younger than [`READING`]. Only while no job
    /// computes (its buffers are not booked and would count against it): the callers are [`look`] and the start of a
    /// job's turn. A card with clearly more room than at its tightest since an out-of-memory error (an eighth of the
    /// budget) ends that lesson at once instead of step by step ([`Self::recover`]).
    pub fn measure(&self, now: Instant) {
        // another thread reads right now: its reading will do
        let Ok(mut read) = self.0.read.try_lock() else { return };
        if read.0.is_some_and(|t| now.saturating_duration_since(t) < READING) {
            return;
        }
        let Some(meter) = lock(&self.0.meter).clone() else { return };
        let reading = meter();
        *read = (Some(now), reading);
        let room = reading.map_or(u64::MAX, |r| room_for_bookings(r, self.used()));
        self.0.measured.store(room, Ordering::Relaxed);
        drop(read);
        if reading.is_none() || self.0.learnt.load(Ordering::Relaxed) == u64::MAX {
            return;
        }
        let tightest = self.0.tightest.fetch_min(room, Ordering::Relaxed).min(room);
        if room - tightest >= (self.0.budget.load(Ordering::Relaxed) / 8).max(1) {
            self.0.learnt.store(u64::MAX, Ordering::Relaxed);
            crate::gpu_health::note_card_free_again(self.budget());
        }
    }

    /// The card's own memory as last read (`None`: not measured).
    pub fn reading(&self) -> Option<Reading> {
        lock(&self.0.read).1
    }

    /// The card's budget (a device opened, also again after a loss). `same_card`: the card did not change, so what an
    /// out-of-memory error taught stays; on another card it is forgotten.
    pub fn set_card_budget(&self, bytes: u64, same_card: bool) {
        self.0.budget.store(bytes, Ordering::Relaxed);
        if !same_card {
            self.0.learnt.store(u64::MAX, Ordering::Relaxed);
        }
    }

    /// A job that tried to take `tried` more bytes (besides what is booked) ran out of card memory: the budget goes
    /// below what was booked plus that (three quarters of it, at least [`FLOOR`]), and every resting buffer is given
    /// back. Jobs that no longer fit then compute on the processor one by one instead of the card being switched off.
    /// On a measured card at most by half: what fills the card is read ([`Self::measure`]), so a small job that failed
    /// on a full card says little about how much the card holds. The new budget.
    pub fn learn_out_of_memory(&self, tried: u64) -> u64 {
        let before = self.budget();
        let at = self.used().saturating_add(tried).min(before);
        let measured = self.0.measured.load(Ordering::Relaxed) != u64::MAX;
        let least = if measured { FLOOR.max(before / 2) } else { FLOOR };
        let lowered = (at / 4 * 3).max(least).min(before);
        self.0.learnt.fetch_min(lowered, Ordering::AcqRel);
        *lock(&self.0.learnt_at) = Some(Instant::now());
        // read again at the next occasion; the tightest reading counts from this error on
        self.0.tightest.store(u64::MAX, Ordering::Relaxed);
        if let Ok(mut read) = self.0.read.try_lock() {
            read.0 = None;
        }
        self.release(Release::All, "out of card memory");
        lowered
    }

    /// After [`RECOVER_AFTER`] without an out-of-memory error, a lowered budget rises by [`RECOVER_STEP`] of the gap
    /// (asked by the sweeper; `now` for tests). The new budget when it rose.
    pub fn recover(&self, now: Instant) -> Option<u64> {
        let card = self.0.budget.load(Ordering::Relaxed);
        let learnt = self.0.learnt.load(Ordering::Relaxed);
        if learnt >= card {
            return None;
        }
        let mut at = self.0.learnt_at.lock().unwrap_or_else(|e| e.into_inner());
        if at.is_some_and(|t| now.saturating_duration_since(t) < RECOVER_AFTER) {
            return None;
        }
        *at = Some(now);
        // the last step closes the gap (below 1/16 of the card it is not worth another wait)
        let gap = card - learnt;
        let raised = if gap <= card / 16 { u64::MAX } else { learnt + (gap / RECOVER_STEP).max(1) };
        self.0.learnt.store(raised, Ordering::Relaxed);
        Some(self.budget())
    }

    /// Bytes booked in all classes.
    pub fn used(&self) -> u64 {
        self.0.used.iter().map(|u| u.load(Ordering::Relaxed)).sum()
    }

    /// Bytes booked in `class`.
    pub fn used_in(&self, class: Class) -> u64 {
        self.0.used[class as usize].load(Ordering::Relaxed)
    }

    /// Is there room for `bytes` more without giving anything back (a look, no booking)?
    pub fn has_room(&self, bytes: u64) -> bool {
        self.used().saturating_add(bytes) <= self.budget()
    }

    /// Registers an owner of resting buffers (kept as long as the caller keeps its `Arc`); the first one starts the
    /// sweeper that gives back what rested [`KEEP`].
    pub fn register(&self, name: &'static str, owner: &Arc<dyn Evict>) {
        let mut o = self.0.owners.lock().unwrap_or_else(|e| e.into_inner());
        o.retain(|(_, w)| w.strong_count() > 0);
        o.push((name, Arc::downgrade(owner)));
        drop(o);
        self.0.sweeping.call_once(|| {
            let book = Arc::downgrade(&self.0);
            let _ = sysdirs::thread::Builder::new().name("gpu memory sweeper".into()).spawn(move || loop {
                sysdirs::thread::sleep(KEEP / 4);
                let Some(inner) = book.upgrade() else { return };
                let ledger = Ledger(inner);
                if !crate::card::busy() {
                    ledger.measure(Instant::now());
                }
                if let Some(b) = ledger.recover(Instant::now()) {
                    crate::gpu_health::note_budget_recovered(b);
                }
                if ledger.release(Release::Unused(KEEP), "unused 20 s") == 0 {
                    ledger.log_if_changed();
                }
            });
        });
    }

    /// The resting buffers of all owners, least recently used first.
    fn resting(&self) -> Vec<(&'static str, Arc<dyn Evict>, Resting)> {
        let owners: Vec<(&'static str, Arc<dyn Evict>)> = self.0.owners.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(|(n, w)| w.upgrade().map(|o| (*n, o))).collect();
        let mut all: Vec<(&'static str, Arc<dyn Evict>, Resting)> = owners.iter().flat_map(|(n, o)| o.resting().into_iter().map(move |r| (*n, o.clone(), r))).collect();
        all.sort_by_key(|(_, _, r)| r.used);
        all
    }

    /// Makes room for `bytes` more by giving back resting buffers, least recently used first across all owners;
    /// `true` when they fit then.
    pub fn make_room(&self, bytes: u64) -> bool {
        let budget = self.budget();
        if self.used().saturating_add(bytes) <= budget {
            return true;
        }
        if bytes > budget {
            return false;
        }
        // an owner evicting books nothing, but a nested request (from an owner's lock) must not wait for this round
        let Ok(_round) = self.0.evicting.try_lock() else { return self.used().saturating_add(bytes) <= budget };
        for (name, owner, r) in self.resting() {
            if self.used().saturating_add(bytes) <= budget {
                break;
            }
            // busy right now: the next one
            let freed = owner.evict(r.id);
            if freed > 0 {
                self.0.evicted.fetch_add(1, Ordering::Relaxed);
                if crate::gpu_timing::enabled() {
                    eprintln!("[{}] gpu memory: evicted {} MB of {name}; {}", crate::gpu_timing::stamp(), freed >> 20, self.report());
                }
            }
        }
        self.used().saturating_add(bytes) <= budget
    }

    /// Could [`Self::make_room`] make room for `bytes` more (giving back every resting buffer)? A plain question: nothing
    /// is given back.
    pub fn could_make_room(&self, bytes: u64) -> bool {
        let budget = self.budget();
        if self.used().saturating_add(bytes) <= budget {
            return true;
        }
        let resting: u64 = self.resting().iter().map(|(_, _, r)| r.bytes).sum();
        self.used().saturating_sub(resting).saturating_add(bytes) <= budget
    }

    /// Books `bytes` in `class` after making room; `None` when they do not fit (the caller computes on the processor).
    pub fn book(&self, class: Class, bytes: u64) -> Option<Booking> {
        self.book_for(class, bytes, true)
    }

    /// [`Self::book`] for a buffer that is only kept for later (an idle buffer of a pool): `None` costs a new
    /// allocation later, not work on the processor, so it is not counted as a processor fallback of the job.
    pub fn book_idle(&self, class: Class, bytes: u64) -> Option<Booking> {
        self.book_for(class, bytes, false)
    }

    fn book_for(&self, class: Class, bytes: u64, work: bool) -> Option<Booking> {
        if !self.make_room(bytes) {
            self.0.refused.fetch_add(1, Ordering::Relaxed);
            if work {
                crate::compute_path::note_fallback(crate::compute_path::Reason::Memory);
            }
            if crate::gpu_timing::enabled() {
                eprintln!("[{}] gpu memory: refused {} MB {}; {}", crate::gpu_timing::stamp(), bytes >> 20, NAMES[class as usize], self.report());
            }
            return None;
        }
        Some(self.book_anyway(class, bytes))
    }

    /// Books `bytes` without checking (a buffer that exists already, e.g. handed over by another stage).
    pub fn book_anyway(&self, class: Class, bytes: u64) -> Booking {
        self.0.used[class as usize].fetch_add(bytes, Ordering::Relaxed);
        Booking { ledger: self.0.clone(), class, bytes }
    }

    /// Gives back the resting buffers `what` names, across all owners; writes one line (`why`) when it gave back any.
    /// The bytes freed.
    pub fn release(&self, what: Release, why: &str) -> u64 {
        let now = Instant::now();
        let Ok(_round) = self.0.evicting.try_lock() else { return 0 };
        let mut freed = 0;
        let mut names: Vec<&'static str> = Vec::new();
        for (name, owner, r) in self.resting() {
            let take = match what {
                Release::Unused(d) => !r.costly && now.saturating_duration_since(r.used) >= d,
                Release::Ahead => r.ahead,
                Release::All => true,
            };
            if !take {
                continue;
            }
            let f = owner.evict(r.id);
            if f > 0 {
                freed += f;
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        self.0.released.fetch_add(freed, Ordering::Relaxed);
        // one line per release of at least 1 MB (small idle pool buffers come and go all the time)
        if freed >= 1 << 20 {
            let line = self.report();
            eprintln!("[{}] gpu memory: gave back {:.1} MB ({why}: {}); {line}", crate::gpu_timing::stamp(), freed as f64 / (1 << 20) as f64, names.join(", "));
            *self.0.logged.lock().unwrap_or_else(|e| e.into_inner()) = line;
        }
        freed
    }

    /// The state for tests and measurements.
    pub fn state(&self) -> State {
        let u = |c: Class| self.used_in(c);
        State {
            resident: u(Class::Resident),
            work: u(Class::Work),
            pool: u(Class::Pool),
            evicted: self.0.evicted.load(Ordering::Relaxed),
            refused: self.0.refused.load(Ordering::Relaxed),
            released: self.0.released.load(Ordering::Relaxed),
        }
    }

    /// The resting buffers per owner right now: (name, count, bytes), for tests and measurements.
    pub fn owners(&self) -> Vec<(&'static str, usize, u64)> {
        let mut out: Vec<(&'static str, usize, u64)> = Vec::new();
        for (name, _, r) in self.resting() {
            match out.iter_mut().find(|(n, _, _)| *n == name) {
                Some(e) => {
                    e.1 += 1;
                    e.2 += r.bytes;
                }
                None => out.push((name, 1, r.bytes)),
            }
        }
        out
    }

    /// The state as one line: `used/budget MB (resident …, work …, pool …), evicted n, refused n, released n MB`.
    pub fn report(&self) -> String {
        let mb = |c: usize| self.0.used[c].load(Ordering::Relaxed) >> 20;
        let card = self.reading().map_or_else(String::new, |r| format!("; card: {} of {} MB in use", r.usage >> 20, r.budget >> 20));
        format!(
            "{}/{} MB (resident {}, work {}, pool {}), evicted {}, refused {}, given back {} MB{card}",
            self.used() >> 20,
            self.budget() >> 20,
            mb(0),
            mb(1),
            mb(2),
            self.0.evicted.load(Ordering::Relaxed),
            self.0.refused.load(Ordering::Relaxed),
            self.0.released.load(Ordering::Relaxed) >> 20
        )
    }

    /// With `GRAINEO_GPU_TIMING=1`: the state as one line when it changed since the last one (after a job, while idle).
    pub fn log_if_changed(&self) {
        if !crate::gpu_timing::enabled() {
            return;
        }
        let now = self.report();
        let mut last = self.0.logged.lock().unwrap_or_else(|e| e.into_inner());
        if *last != now {
            eprintln!("[{}] gpu memory: {now}", crate::gpu_timing::stamp());
            *last = now;
        }
    }
}

/// Before a plan: the process's book reads what is free on the card now, unless a job has the card (then the reading
/// from its start stands).
pub fn look() {
    if !crate::card::busy() {
        process_book().measure(Instant::now());
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Memory pressure of the system: gives back resting card buffers of the shared device (never opens it). "Warn": what
/// was kept only for work ahead, and what rested [`WARN_KEEP`]; "critical": everything resting, also the idle buffers
/// of pools outside the book. The photo's work in progress is never touched: only resting buffers go.
pub fn relieve(level: Relief) -> u64 {
    if crate::gpu_device::opened().is_none() {
        return 0;
    }
    let freed = relieve_on(process_book(), level);
    if level == Relief::Critical {
        crate::gpu_buffers::release_idle_buffers();
    }
    freed
}

/// [`relieve`] for one book.
fn relieve_on(ledger: &Ledger, level: Relief) -> u64 {
    match level {
        Relief::Warn => ledger.release(Release::Ahead, "memory pressure warn") + ledger.release(Release::Unused(WARN_KEEP), "memory pressure warn"),
        Relief::Critical => ledger.release(Release::All, "memory pressure critical"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lowered_budget_recovers_step_by_step() {
        let book = super::Ledger::new(2048 << 20);
        let t0 = sysdirs::clock::Instant::now();
        let low = book.learn_out_of_memory(800 << 20);
        assert_eq!(low, 600 << 20);
        assert_eq!(book.recover(t0), None, "not right after the error");
        let mut t = t0;
        let mut last = low;
        for _ in 0..20 {
            t += super::RECOVER_AFTER + std::time::Duration::from_secs(1);
            match book.recover(t) {
                Some(b) => {
                    assert!(b > last);
                    last = b;
                }
                None => break,
            }
        }
        assert_eq!(book.budget(), 2048 << 20, "back at the card's budget");
        // a new error lowers it again, and the wait starts anew
        book.learn_out_of_memory(400 << 20);
        assert!(book.budget() < 2048 << 20);
        assert_eq!(book.recover(sysdirs::clock::Instant::now()), None);
    }

    use super::*;

    struct Owner {
        ledger: Ledger,
        kept: Mutex<Vec<(Instant, bool, Booking)>>,
    }

    impl Evict for Owner {
        fn resting(&self) -> Vec<Resting> {
            self.kept.lock().unwrap().iter().enumerate().map(|(i, (t, ahead, b))| Resting { id: i as u64, used: *t, ahead: *ahead, bytes: b.bytes(), costly: false }).collect()
        }
        fn evict(&self, id: u64) -> u64 {
            let mut k = self.kept.lock().unwrap();
            if id as usize >= k.len() {
                return 0;
            }
            // the ids are positions: leave a hole instead of shifting the others
            let b = std::mem::replace(&mut k[id as usize].2, self.ledger.book_anyway(Class::Work, 0));
            k[id as usize].0 = Instant::now() + Duration::from_secs(3600);
            b.bytes()
        }
    }

    fn owner(l: &Ledger) -> Arc<Owner> {
        Arc::new(Owner { ledger: l.clone(), kept: Mutex::new(Vec::new()) })
    }

    #[test]
    fn books_evicts_least_recent_across_owners_and_refuses() {
        let l = Ledger::new(100);
        let a = owner(&l);
        let b = owner(&l);
        let (ad, bd): (Arc<dyn Evict>, Arc<dyn Evict>) = (a.clone(), b.clone());
        l.register("a", &ad);
        l.register("b", &bd);
        let t0 = Instant::now();
        a.kept.lock().unwrap().push((t0, false, a.ledger.book(Class::Resident, 40).unwrap()));
        b.kept.lock().unwrap().push((t0 + Duration::from_millis(1), false, b.ledger.book(Class::Pool, 40).unwrap()));
        assert_eq!(l.used(), 80);
        // 30 more: the oldest (a's) goes
        let w = l.book(Class::Work, 30).unwrap();
        assert_eq!(l.used(), 70);
        assert_eq!(l.used_in(Class::Resident), 0);
        // more than the budget: refused, nothing evicted for it
        assert!(l.book(Class::Work, 101).is_none());
        // 80 more: b's goes, then still too much → refused
        assert!(l.book(Class::Work, 80).is_none());
        assert_eq!(l.used_in(Class::Pool), 0);
        drop(w);
        assert_eq!(l.used(), 0);
        assert!(l.report().contains("refused 2"));
        assert_eq!(l.state().evicted, 2);
    }

    #[test]
    fn release_takes_unused_ahead_or_all() {
        let l = Ledger::new(1000);
        let a = owner(&l);
        let ad: Arc<dyn Evict> = a.clone();
        l.register("a", &ad);
        let now = Instant::now();
        let old = now - Duration::from_secs(30);
        {
            let mut k = a.kept.lock().unwrap();
            k.push((old, false, l.book(Class::Pool, 100).unwrap()));
            k.push((now, true, l.book(Class::Resident, 200).unwrap()));
            k.push((now, false, l.book(Class::Resident, 300).unwrap()));
        }
        assert_eq!(l.owners(), vec![("a", 3, 600)]);
        // unused 20 s: only the old one
        assert_eq!(l.release(Release::Unused(KEEP), "test"), 100);
        // ahead: the neighbour's
        assert_eq!(l.release(Release::Ahead, "test"), 200);
        assert_eq!(l.state().resident, 300);
        // all: the rest
        l.release(Release::All, "test");
        assert_eq!(l.used(), 0);
        assert_eq!(l.state().released, 600);
    }

    #[test]
    fn costly_buffers_stay_while_unused() {
        struct Costly(Mutex<Option<Booking>>, Instant);
        impl Evict for Costly {
            fn resting(&self) -> Vec<Resting> {
                self.0.lock().unwrap().as_ref().map(|b| vec![Resting { id: 0, used: self.1, ahead: false, bytes: b.bytes(), costly: true }]).unwrap_or_default()
            }
            fn evict(&self, _: u64) -> u64 {
                self.0.lock().unwrap().take().map_or(0, |b| b.bytes())
            }
        }
        let l = Ledger::new(1000);
        let c = Arc::new(Costly(Mutex::new(l.book(Class::Resident, 300)), Instant::now() - Duration::from_secs(60)));
        let cd: Arc<dyn Evict> = c.clone();
        l.register("c", &cd);
        assert_eq!(l.release(Release::Unused(KEEP), "test"), 0);
        assert_eq!(relieve_on(&l, Relief::Warn), 0);
        assert_eq!(l.release(Release::All, "test"), 300);
    }

    /// A 2-GB card (GTX 1050 under Vulkan/Direct3D 12) gets three quarters of what the system gives the process, not
    /// a share of the machine's memory (before 1.9.1: 4 GB on a 16-GB notebook, twice the card).
    #[test]
    fn the_budget_comes_from_the_card() {
        const GB: u64 = 1 << 30;
        let discrete = wgpu::DeviceType::DiscreteGpu;
        assert_eq!(card_budget(discrete, Some(16 * GB), Some(2 * GB)), 3 * GB / 2);
        assert_eq!(card_budget(discrete, Some(64 * GB), None), 4 * GB, "unknown card memory: capped share of the machine");
        assert_eq!(card_budget(wgpu::DeviceType::IntegratedGpu, Some(16 * GB), Some(GB)), 4 * GB, "integrated: share of the machine");
        assert_eq!(card_budget(discrete, None, Some(64 << 20)), FLOOR);
        assert_eq!(card_budget(wgpu::DeviceType::IntegratedGpu, None, None), 2 * GB);
    }

    const MB: u64 = 1 << 20;

    #[test]
    fn the_room_is_what_others_leave() {
        // (card, in use, booked) → room for all bookings together, in MB
        let cases = [
            // an empty card: all but a sixteenth
            ((1600, 0, 0), 1500),
            // the window, the driver: 720 MB nobody booked
            ((1600, 720, 0), 780),
            // the bookings are part of the usage: the same room, not taken off twice
            ((1600, 720 + 400, 400), 780),
            // booked but not on the card yet (or on another heap)
            ((1600, 100, 400), 1500),
            // the system took the card away (another program in front)
            ((500, 720, 0), 0),
            ((1600, 1590, 0), 0),
            // a small card keeps 64 MB
            ((512, 0, 0), 448),
            ((0, 0, 0), 0),
        ];
        for ((card, usage, booked), want) in cases {
            assert_eq!(room_for_bookings(Reading { budget: card * MB, usage: usage * MB }, booked * MB) / MB, want, "card {card}, in use {usage}, booked {booked}");
        }
    }

    /// A card of the test: what others hold on it, `None` when it says nothing.
    fn metered(card: u64, budget: u64) -> (Ledger, Arc<Mutex<Option<u64>>>) {
        let l = Ledger::new(budget * MB);
        let others = Arc::new(Mutex::new(Some(0)));
        let (o, book) = (others.clone(), Arc::downgrade(&l.0));
        l.set_meter(Some(Arc::new(move || {
            let booked = book.upgrade().map_or(0, |i| Ledger(i).used());
            (*o.lock().unwrap()).map(|m| Reading { budget: card * MB, usage: m * MB + booked })
        })));
        (l, others)
    }

    #[test]
    fn the_budget_follows_the_card_and_comes_back_with_it() {
        let (l, others) = metered(1600, 1200);
        let mut now = Instant::now() + READING;
        let mut read = |l: &Ledger| {
            now += READING;
            l.measure(now);
            l.budget() / MB
        };
        assert_eq!(read(&l), 1200, "an empty card: the card's share");
        *others.lock().unwrap() = Some(720);
        assert_eq!(read(&l), 780);
        let held = l.book(Class::Work, 400 * MB).unwrap();
        assert_eq!(read(&l), 780, "own bookings do not shrink the budget");
        assert!(l.has_room(380 * MB) && !l.has_room(381 * MB));
        drop(held);
        *others.lock().unwrap() = Some(1500);
        assert_eq!(read(&l), 0, "a full card: nothing, without any error");
        assert!(!l.make_room(57 * MB));
        *others.lock().unwrap() = Some(0);
        assert_eq!(read(&l), 1200, "free again: at once");
        *others.lock().unwrap() = None;
        assert_eq!(read(&l), 1200, "no reading: the card's share as before");
    }

    #[test]
    fn a_reading_serves_for_a_moment() {
        let (l, others) = metered(1600, 1200);
        let t = Instant::now() + READING * 2;
        l.measure(t);
        *others.lock().unwrap() = Some(1000);
        l.measure(t + READING / 2);
        assert_eq!(l.budget() / MB, 1200);
        l.measure(t + READING);
        assert_eq!(l.budget() / MB, 500);
    }

    #[test]
    fn a_lesson_ends_when_the_card_is_freer() {
        // the window filled the card between the reading and the job: a small job (57 MB) fails
        let (l, others) = metered(1600, 1200);
        *others.lock().unwrap() = Some(700);
        let mut now = Instant::now() + READING;
        now += READING;
        l.measure(now);
        assert_eq!(l.budget() / MB, 800);
        assert_eq!(l.learn_out_of_memory(57 * MB) / MB, 400, "at most half, not the floor");
        *others.lock().unwrap() = Some(1450);
        now += READING;
        l.measure(now);
        assert_eq!(l.budget() / MB, 50, "the reading says how full it is");
        *others.lock().unwrap() = Some(700);
        now += READING;
        l.measure(now);
        assert_eq!(l.budget() / MB, 800, "free again: the lesson is over");
        // nothing changed on the card: the job was larger than its estimate, the lesson stays (until `recover`)
        assert_eq!(l.learn_out_of_memory(700 * MB) / MB, 525);
        now += READING;
        l.measure(now);
        assert_eq!(l.budget() / MB, 525);
        assert!(l.recover(Instant::now() + RECOVER_AFTER * 2).is_some_and(|b| b > 525 * MB));
    }

    /// An out-of-memory error lowers the budget below what was booked plus the job, gives back what rests, and a
    /// device opened again on the same card keeps the lesson (another card forgets it).
    #[test]
    fn out_of_memory_lowers_the_budget_once_per_lesson() {
        let l = Ledger::new(2000 << 20);
        let o = owner(&l);
        o.kept.lock().unwrap().push((Instant::now(), false, l.book(Class::Resident, 400 << 20).unwrap()));
        let od: Arc<dyn Evict> = o.clone();
        l.register("o", &od);
        let held = l.book(Class::Work, 600 << 20).unwrap();
        // 400 resting + 600 work + 800 tried = 1800 → 1350
        assert_eq!(l.learn_out_of_memory(800 << 20), 1350 << 20);
        assert_eq!(l.budget(), 1350 << 20);
        assert_eq!(l.used_in(Class::Resident), 0, "resting buffers given back");
        drop(held);
        l.set_card_budget(2000 << 20, true);
        assert_eq!(l.budget(), 1350 << 20, "same card: the lesson stays");
        l.set_card_budget(3000 << 20, false);
        assert_eq!(l.budget(), 3000 << 20, "another card: forgotten");
        assert_eq!(Ledger::new(256 << 20).learn_out_of_memory(1 << 30), 192 << 20);
        assert_eq!(Ledger::new(100 << 20).learn_out_of_memory(1 << 30), 100 << 20, "never above the budget");
    }
}
