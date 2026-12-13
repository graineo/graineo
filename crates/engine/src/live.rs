//! Live control values a job carries besides its data, and the identity of loaded photos ([`DocId`]).

// Control values a job carries besides its data: how the interface tells a running job that it is no longer wanted.
// Natively they are shared atomics (the job and the interface live in one process, a check is one load); a browser
// link mirrors them into the core's shared command buffer (the newest value per key, like the demo 0d) or sends an
// abort message. Callers only use these types, never the atomics below them.

use crate::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Which exact Sigma base the engine has installed for a loaded photo ([`develop::session::spp_key_hash`], 0 = none):
/// a state the engine reports to the interface, delivered with the photo's previews. A live value like the others
/// here: natively the session's own atomic, across the wire a cell the core keeps equal to it ([`Cell::of_atomic`]).
/// Non-Sigma photos: none.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct BaseStand(Option<Cell>);

impl BaseStand {
    pub fn of(installed: Arc<AtomicU64>) -> Self {
        BaseStand(Some(Cell::of_atomic(installed)))
    }

    /// Is the installed base the one of key hash `key` (see `Session::has_spp_for`)?
    pub fn fits(&self, key: u64) -> bool {
        self.0.as_ref().is_some_and(|c| {
            let h = c.load();
            h != 0 && h == key
        })
    }

    /// Key hash of the installed base (0 = none; the log of [`crate::spp_accept::Delivered`]).
    pub fn installed(&self) -> u64 {
        self.0.as_ref().map_or(0, |c| c.load())
    }
}

/// The photo the interface shows now ([`crate::DocId`], 0 = none): a releasing job leaves the data of a
/// photo alone that became the shown one again while the job waited (quick paging back and forth).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Shown(Cell);

impl Shown {
    pub fn set(&self, doc: crate::DocId) {
        self.0.store(doc.get());
    }

    /// No photo shown (the old one left, the next not there yet).
    pub fn clear(&self) {
        self.0.store(0);
    }

    pub fn is(&self, doc: crate::DocId) -> bool {
        self.0.load() == doc.get()
    }
}

/// A counter the interface moves on and jobs compare against (the image change `App::open_generation`, the settings
/// state `App::edit_generation`, the newest key of a series). Clones share it; live across the wire
/// ([`crate::engine_cell`]).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Counter(Cell);

impl Counter {
    pub fn new(v: u64) -> Self {
        Counter(Cell::new(v))
    }

    pub fn get(&self) -> u64 {
        self.0.load()
    }

    pub fn set(&self, v: u64) {
        self.0.store(v)
    }

    /// Move on by one, returning the new value.
    pub fn bump(&self) -> u64 {
        self.0.fetch_add(1) + 1
    }
}

/// The image change a job was sent for: outdated once the interface moved on to another photo
/// (`App::open_generation`).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Generation {
    sent: usize,
    current: Counter,
}

impl Generation {
    /// Sent for state `sent` of the counter `current`.
    pub fn at(sent: usize, current: Counter) -> Self {
        Generation { sent, current }
    }

    /// Sent for the state the counter has now.
    pub fn now(current: &Counter) -> Self {
        Generation { sent: current.get() as usize, current: current.clone() }
    }

    /// The state the job was sent for.
    pub fn sent(&self) -> usize {
        self.sent
    }

    /// Still the photo the interface shows (no image change since sending)?
    pub fn is_current(&self) -> bool {
        self.current.get() as usize == self.sent
    }
}

/// Stop request of a job that can stop half-way (preloading, Sigma base). Clones share the request.
///
/// The computing functions poll an `AtomicBool` of their own ([`Cancel::flag`]). Across the wire the request is a
/// shared cell; on the computing side a watcher copies it into that flag ([`crate::cell::watch`]), so the
/// computing crates stay as they are.
#[derive(Clone, Debug, Default)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
    /// the request on the shared table (browser), `None` on the desktop
    cell: Option<Cell>,
}

impl Cancel {
    pub fn new() -> Self {
        let cell = Cell::new(0);
        Cancel { flag: Arc::default(), cell: cell.slot().is_some().then_some(cell) }
    }

    /// Ask every holder to stop.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        if let Some(c) = &self.cell {
            c.store(1);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        if let Some(c) = self.cell.as_ref().filter(|c| c.load() != 0) {
            let _ = c;
            self.flag.store(true, Ordering::SeqCst);
        }
        self.flag.load(Ordering::SeqCst)
    }

    /// The flag for computing functions that poll it themselves (`develop::diskcache::working_key`); a request
    /// across the wire reaches it through the watcher.
    pub fn flag(&self) -> &AtomicBool {
        if let Some(c) = &self.cell {
            crate::cell::watch(c.clone(), self.flag.clone());
        }
        &self.flag
    }
}

impl serde::Serialize for Cancel {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.cell {
            Some(c) => c.serialize(s),
            None => Cell::local(self.flag.load(Ordering::SeqCst) as u64).serialize(s),
        }
    }
}

impl<'de> serde::Deserialize<'de> for Cancel {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let c = Cell::deserialize(d)?;
        let flag = Arc::new(AtomicBool::new(c.load() != 0));
        Ok(Cancel { flag, cell: c.slot().is_some().then_some(c) })
    }
}

/// A job of a series where only the newest counts (grid previews after a multi-edit, film tiles): it carries its key
/// and stops once the interface has moved the series on to another key.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Latest {
    key: u64,
    valid: Counter,
}

impl Latest {
    /// Key `key` of the series whose newest key the interface keeps in `valid`.
    pub fn new(key: u64, valid: Counter) -> Self {
        Latest { key, valid }
    }

    pub fn key(&self) -> u64 {
        self.key
    }

    /// Still the newest job of its series?
    pub fn is_latest(&self) -> bool {
        self.valid.get() == self.key
    }
}

/// A choice the interface keeps changing while a job runs and the job follows (the frame held down while the sharp
/// crops of a merge are rendered: that frame goes first). Live across the wire like the other values here. `None` =
/// nothing chosen.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Choice(Cell);

impl Default for Choice {
    fn default() -> Self {
        Choice(Cell::new(u64::MAX))
    }
}

impl Choice {
    /// The interface sets the choice.
    pub fn set(&self, v: Option<usize>) {
        self.0.store(v.map_or(u64::MAX, |v| v as u64));
    }

    /// The job reads it.
    pub fn get(&self) -> Option<usize> {
        let v = self.0.load();
        (v != u64::MAX).then_some(v as usize)
    }
}

/// Stable identity of one loaded photo (one opening: the same file opened again is another document).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DocId(u64);

impl DocId {
    /// A new identity, never handed out before in this process – nor by an earlier computing core of the same page:
    /// the numbers start at the process's start time (milliseconds, shifted), so a core started again after a crash
    /// (browser, [`crate::wire::Wire::restart`]) never hands out the number of a photo the interface still holds.
    #[allow(clippy::new_without_default)]
    pub fn new() -> DocId {
        static NEXT: std::sync::LazyLock<AtomicU64> = std::sync::LazyLock::new(|| {
            let ms = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            AtomicU64::new((ms << 16).max(1))
        });
        DocId(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The number (hashing of job origins).
    pub fn get(self) -> u64 {
        self.0
    }
}

