//! Live control values shared by the interface and the computing core: the storage behind the stands of
//! [`crate::live`] (`Generation`, `Cancel`, `Latest`, `Choice`, `Shown`, `BaseStand`, the edit stamp).
//!
//! A [`Cell`] is one 64-bit number that one side writes and the other reads while a job runs. Where it lives depends on
//! where the two sides run, never on the caller:
//! - **desktop** (both sides in one process): an atomic of its own, shared by `Arc` – one load per check, as before;
//! - **browser** (interface and core in two WebAssembly modules without common memory): a slot of a [`Table`] that
//!   both modules map, a `SharedArrayBuffer` of 64-bit cells read and written with `Atomics`. The interface allocates
//!   the slots; on the wire a cell is its slot number, and the receiving side gets a cell on the same slot, so a value
//!   written later is seen by the running job.
//!
//! The table is chosen once at start ([`install`], by the browser runner of each module); without it every cell is a
//! local atomic. Encoding for the wire may also name a table for the cells it reads ([`with_table`], the loopback of
//! the tests), so that the wire format can be checked natively.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// Slots of 64-bit numbers both sides can read and write (browser: a `SharedArrayBuffer` with `Atomics`).
pub trait Table: Send + Sync {
    fn load(&self, slot: u32) -> u64;
    fn store(&self, slot: u32, v: u64);
    fn fetch_add(&self, slot: u32, v: u64) -> u64;
    /// A free slot (interface side), `None` when all are taken (the cell then stays local: correct, only not live
    /// across the wire).
    fn alloc(&self) -> Option<u32>;
    /// The slot is free again (the side that allocated it dropped the last clone of its cell).
    fn free(&self, slot: u32);
    /// A free slot for a value this side keeps equal to one of its own atomics for the other side to read
    /// ([`Cell::of_atomic`]). The interface takes it from [`Table::alloc`]; the computing core, which allocates nothing
    /// else, has a range of its own ([`core_slots`]) – without it the installed Sigma base was never seen by the
    /// interface in the browser (the zoomed view asked for the base again and again).
    fn alloc_mirror(&self) -> Option<u32> {
        self.alloc()
    }
}

/// Slots of a table of `n` the interface hands out (slot 0 is never handed out: an unset slot number must not hit a
/// live cell).
pub fn interface_slots(n: u32) -> std::ops::Range<u32> {
    1..n / 2
}

/// The slot of a table of `n` where the computing core keeps the bytes it has left (browser: its 4 GB address space;
/// `pools::platform::install_memory_probe` on both sides), 0 = not known yet.
pub fn memory_slot(n: u32) -> u32 {
    n / 2
}

/// Slots of a table of `n` the computing core hands out for the values it mirrors ([`Table::alloc_mirror`]).
pub fn core_slots(n: u32) -> std::ops::Range<u32> {
    memory_slot(n) + 1..n
}

static TABLE: OnceLock<&'static dyn Table> = OnceLock::new();

/// Use `table` for every cell created from now on (once, at the start of a browser module).
pub fn install(table: &'static dyn Table) {
    let _ = TABLE.set(table);
}

thread_local! {
    static SCOPED: std::cell::Cell<Option<&'static dyn Table>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with `table` as the table of this thread (cells created and decoded inside use it).
pub fn with_table<R>(table: &'static dyn Table, f: impl FnOnce() -> R) -> R {
    let old = SCOPED.with(|s| s.replace(Some(table)));
    let r = f();
    SCOPED.with(|s| s.set(old));
    r
}

fn table() -> Option<&'static dyn Table> {
    SCOPED.with(|s| s.get()).or_else(|| TABLE.get().copied())
}

enum Inner {
    Local(AtomicU64),
    /// an atomic another part of this process owns and writes (the installed Sigma base of a session)
    Borrowed(Arc<AtomicU64>),
    /// `owned`: this side allocated the slot and frees it when the last clone goes
    Shared { table: &'static dyn Table, slot: u32, owned: bool },
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Inner::Shared { table, slot, owned: true } = self {
            table.free(*slot);
        }
    }
}

/// One live number (see the module). Clones share it.
#[derive(Clone)]
pub struct Cell(Arc<Inner>);

impl Cell {
    pub fn new(v: u64) -> Self {
        Self::on_table(v, |t| t.alloc())
    }

    /// A cell with `v` on a slot `alloc` gives, a local one without a table or slot.
    fn on_table(v: u64, alloc: impl FnOnce(&'static dyn Table) -> Option<u32>) -> Self {
        if let Some(table) = table() {
            if let Some(slot) = alloc(table) {
                table.store(slot, v);
                return Cell(Arc::new(Inner::Shared { table, slot, owned: true }));
            }
        }
        Cell(Arc::new(Inner::Local(AtomicU64::new(v))))
    }

    pub fn load(&self) -> u64 {
        match &*self.0 {
            Inner::Local(a) => a.load(Ordering::SeqCst),
            Inner::Borrowed(a) => a.load(Ordering::SeqCst),
            Inner::Shared { table, slot, .. } => table.load(*slot),
        }
    }

    pub fn store(&self, v: u64) {
        match &*self.0 {
            Inner::Local(a) => a.store(v, Ordering::SeqCst),
            Inner::Borrowed(a) => a.store(v, Ordering::SeqCst),
            Inner::Shared { table, slot, .. } => table.store(*slot, v),
        }
    }

    /// Add `v`, returning the value before.
    pub fn fetch_add(&self, v: u64) -> u64 {
        match &*self.0 {
            Inner::Local(a) => a.fetch_add(v, Ordering::SeqCst),
            Inner::Borrowed(a) => a.fetch_add(v, Ordering::SeqCst),
            Inner::Shared { table, slot, .. } => table.fetch_add(*slot, v),
        }
    }

    /// A cell of its own whatever the table (a value only sent, never shared).
    pub fn local(v: u64) -> Self {
        Cell(Arc::new(Inner::Local(AtomicU64::new(v))))
    }

    /// A cell that shows `source`, an atomic written elsewhere in this process. Without a table it is that atomic
    /// itself (one load, as before); with a table it is a slot that a watcher keeps equal to `source` ([`mirror`]),
    /// so the other side sees the value live.
    pub fn of_atomic(source: Arc<AtomicU64>) -> Self {
        let cell = Cell::on_table(source.load(Ordering::SeqCst), |t| t.alloc_mirror());
        if cell.slot().is_none() {
            return Cell(Arc::new(Inner::Borrowed(source)));
        }
        mirror(source, &cell);
        cell
    }

    /// The slot on the shared table (`None`: a local cell).
    pub fn slot(&self) -> Option<u32> {
        match &*self.0 {
            Inner::Local(_) | Inner::Borrowed(_) => None,
            Inner::Shared { slot, .. } => Some(*slot),
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Cell::new(0)
    }
}

impl std::fmt::Debug for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.slot() {
            Some(s) => write!(f, "Cell(slot {s} = {})", self.load()),
            None => write!(f, "Cell({})", self.load()),
        }
    }
}

/// On the wire: a shared cell is its slot (`{"s": n}`), a local one its value when sent (`{"v": n}`; desktop jobs never
/// cross a wire).
#[derive(serde::Serialize, serde::Deserialize)]
enum Wire {
    #[serde(rename = "s")]
    Slot(u32),
    #[serde(rename = "v")]
    Value(u64),
}

impl serde::Serialize for Cell {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.slot() {
            Some(slot) => Wire::Slot(slot),
            None => Wire::Value(self.load()),
        }
        .serialize(s)
    }
}

impl<'de> serde::Deserialize<'de> for Cell {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Wire::deserialize(d)? {
            Wire::Slot(slot) => match table() {
                Some(table) => Cell(Arc::new(Inner::Shared { table, slot, owned: false })),
                // no table on this side: the value is unknown, the job counts as current
                None => Cell(Arc::new(Inner::Local(AtomicU64::new(0)))),
            },
            Wire::Value(v) => Cell(Arc::new(Inner::Local(AtomicU64::new(v)))),
        })
    }
}

/// Copy a stop request on the shared table into `flag` that computing functions poll themselves (computing side of
/// [`crate::live::Cancel`]): one watcher thread for all, every 10 ms, until the flag is set or nobody holds it
/// any more. Only cells on a table get here (desktop: never).
pub fn watch(cell: Cell, flag: Arc<std::sync::atomic::AtomicBool>) {
    type Watched = Vec<(Cell, std::sync::Weak<std::sync::atomic::AtomicBool>)>;
    static WATCHED: std::sync::Mutex<Watched> = std::sync::Mutex::new(Vec::new());
    static STARTED: std::sync::Once = std::sync::Once::new();
    {
        let mut w = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
        if w.iter().any(|(_, f)| std::ptr::eq(f.as_ptr(), Arc::as_ptr(&flag))) {
            return;
        }
        w.push((cell, Arc::downgrade(&flag)));
    }
    STARTED.call_once(|| {
        sysdirs::thread::spawn(|| loop {
            WATCHED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(c, f)| match f.upgrade() {
                Some(f) if c.load() != 0 => {
                    f.store(true, Ordering::SeqCst);
                    false
                }
                Some(_) => true,
                None => false,
            });
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        });
    });
}

/// Keep the slot of `cell` equal to `source` (computing side of [`Cell::of_atomic`]): one watcher thread for all,
/// every 10 ms, as long as anybody holds the cell.
fn mirror(source: Arc<AtomicU64>, cell: &Cell) {
    type Mirrored = Vec<(Arc<AtomicU64>, std::sync::Weak<Inner>)>;
    static MIRRORED: std::sync::Mutex<Mirrored> = std::sync::Mutex::new(Vec::new());
    static STARTED: std::sync::Once = std::sync::Once::new();
    MIRRORED.lock().unwrap_or_else(|e| e.into_inner()).push((source, Arc::downgrade(&cell.0)));
    STARTED.call_once(|| {
        sysdirs::thread::spawn(|| loop {
            MIRRORED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(a, w)| match w.upgrade() {
                Some(inner) => {
                    let c = Cell(inner);
                    let v = a.load(Ordering::SeqCst);
                    if c.load() != v {
                        c.store(v);
                    }
                    true
                }
                None => false,
            });
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        });
    });
}

/// A table in this process (tests: the loopback of the wire; one table per test, leaked).
pub struct MemoryTable {
    cells: Vec<AtomicU64>,
    free: std::sync::Mutex<Vec<u32>>,
}

impl MemoryTable {
    pub fn leaked(n: u32) -> &'static MemoryTable {
        Box::leak(Box::new(MemoryTable { cells: (0..n).map(|_| AtomicU64::new(0)).collect(), free: std::sync::Mutex::new((0..n).rev().collect()) }))
    }

    /// Slots in use.
    pub fn used(&self) -> usize {
        self.cells.len() - self.free.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

impl Table for MemoryTable {
    fn load(&self, slot: u32) -> u64 {
        self.cells[slot as usize].load(Ordering::SeqCst)
    }
    fn store(&self, slot: u32, v: u64) {
        self.cells[slot as usize].store(v, Ordering::SeqCst)
    }
    fn fetch_add(&self, slot: u32, v: u64) -> u64 {
        self.cells[slot as usize].fetch_add(v, Ordering::SeqCst)
    }
    fn alloc(&self) -> Option<u32> {
        self.free.lock().unwrap_or_else(|e| e.into_inner()).pop()
    }
    fn free(&self, slot: u32) {
        self.free.lock().unwrap_or_else(|e| e.into_inner()).push(slot);
    }
}

/// Browser, interface module: the table on the `SharedArrayBuffer` the page shares with the computing core's worker
/// (64-bit cells, `Atomics` on a `BigInt64Array`). The page creates the buffer; the runner of the interface installs
/// the table with it before the app starts ([`install`]). The core maps the same buffer.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub mod web {
    use js_sys::{Atomics, BigInt64Array, SharedArrayBuffer};

    pub struct SabTable {
        cells: BigInt64Array,
        free: std::sync::Mutex<Vec<u32>>,
    }

    // The interface module has one thread; the table is only touched from it.
    unsafe impl Send for SabTable {}
    unsafe impl Sync for SabTable {}

    impl SabTable {
        /// The table on `buffer`; slot 0 stays reserved (the page may use it for its own wake-up word).
        pub fn leaked(buffer: &SharedArrayBuffer) -> &'static SabTable {
            let cells = BigInt64Array::new(buffer.as_ref());
            let n = cells.length();
            Box::leak(Box::new(SabTable { cells, free: std::sync::Mutex::new(super::interface_slots(n).rev().collect()) }))
        }
    }

    impl super::Table for SabTable {
        fn load(&self, slot: u32) -> u64 {
            Atomics::load_bigint(&self.cells, slot as i64).unwrap_or(0) as u64
        }
        fn store(&self, slot: u32, v: u64) {
            let _ = Atomics::store_bigint(&self.cells, slot, v as i64);
        }
        fn fetch_add(&self, slot: u32, v: u64) -> u64 {
            Atomics::add_bigint(&self.cells, slot, v as i64).unwrap_or(0) as u64
        }
        fn alloc(&self) -> Option<u32> {
            self.free.lock().unwrap_or_else(|e| e.into_inner()).pop()
        }
        fn free(&self, slot: u32) {
            let _ = Atomics::store_bigint(&self.cells, slot, 0);
            self.free.lock().unwrap_or_else(|e| e.into_inner()).push(slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_cells_send_their_value() {
        let c = Cell::new(7);
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(j, r#"{"v":7}"#);
        let d: Cell = serde_json::from_str(&j).unwrap();
        c.store(9);
        assert_eq!(d.load(), 7, "a local cell is a copy on the other side");
    }

    #[test]
    fn shared_cells_stay_live_across_the_wire_and_free_their_slot() {
        let t = MemoryTable::leaked(4);
        let (sent, slot) = with_table(t, || {
            let c = Cell::new(1);
            (c.clone(), c.slot())
        });
        assert!(slot.is_some());
        let j = serde_json::to_string(&sent).unwrap();
        let other: Cell = with_table(t, || serde_json::from_str(&j).unwrap());
        sent.fetch_add(1);
        assert_eq!(other.load(), 2, "the receiver sees a later write");
        drop(other);
        assert_eq!(t.used(), 1, "the receiving side never frees");
        drop(sent);
        assert_eq!(t.used(), 0);
    }

    #[test]
    fn a_borrowed_atomic_is_the_value_itself_or_mirrored_onto_the_table() {
        let a = Arc::new(AtomicU64::new(3));
        let local = Cell::of_atomic(a.clone());
        a.store(4, Ordering::SeqCst);
        assert_eq!(local.load(), 4, "without a table the cell is the atomic");

        let t = MemoryTable::leaked(4);
        let shared = with_table(t, || Cell::of_atomic(a.clone()));
        let j = serde_json::to_string(&shared).unwrap();
        let other: Cell = with_table(t, || serde_json::from_str(&j).unwrap());
        a.store(11, Ordering::SeqCst);
        let t0 = std::time::Instant::now();
        while other.load() != 11 && t0.elapsed() < std::time::Duration::from_secs(2) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(other.load(), 11, "the other side sees the atomic's later value");
    }

    /// The computing core's table hands out no slots for its own cells ([`Table::alloc`] is `None`), only for mirrored
    /// atomics from its own range: the installed Sigma base (`live::BaseStand`) must reach the interface live.
    #[test]
    fn the_core_mirrors_onto_slots_of_its_own_range() {
        struct Core(&'static MemoryTable, std::sync::Mutex<Vec<u32>>);
        impl Table for Core {
            fn load(&self, slot: u32) -> u64 {
                self.0.load(slot)
            }
            fn store(&self, slot: u32, v: u64) {
                self.0.store(slot, v)
            }
            fn fetch_add(&self, slot: u32, v: u64) -> u64 {
                self.0.fetch_add(slot, v)
            }
            fn alloc(&self) -> Option<u32> {
                None
            }
            fn alloc_mirror(&self) -> Option<u32> {
                self.1.lock().unwrap().pop()
            }
            fn free(&self, slot: u32) {
                self.0.store(slot, 0);
                self.1.lock().unwrap().push(slot);
            }
        }
        let shared = MemoryTable::leaked(8);
        let core: &'static Core = Box::leak(Box::new(Core(shared, std::sync::Mutex::new(core_slots(8).rev().collect()))));
        assert!(with_table(core, || Cell::new(1)).slot().is_none(), "plain cells of the core stay local");
        let a = Arc::new(AtomicU64::new(0));
        let mirrored = with_table(core, || Cell::of_atomic(a.clone()));
        let slot = mirrored.slot().expect("a slot of the core's range");
        assert!(core_slots(8).contains(&slot) && !interface_slots(8).contains(&slot) && slot != memory_slot(8));
        let j = serde_json::to_string(&mirrored).unwrap();
        let seen: Cell = with_table(shared, || serde_json::from_str(&j).unwrap());
        a.store(42, Ordering::SeqCst);
        let t0 = std::time::Instant::now();
        while seen.load() != 42 && t0.elapsed() < std::time::Duration::from_secs(2) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(seen.load(), 42, "the interface sees the base installed later");
        drop(seen);
        drop(mirrored);
        // the mirroring thread may hold the cell for a moment
        let t0 = std::time::Instant::now();
        while core.1.lock().unwrap().len() != core_slots(8).len() && t0.elapsed() < std::time::Duration::from_secs(2) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(core.1.lock().unwrap().len(), core_slots(8).len(), "the core's slot is free again");
    }
}
