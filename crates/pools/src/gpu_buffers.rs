//! Reusable GPU buffers: a [`BufferPool`] per GPU device keeps the buffers of a finished job for the next one, so a
//! series of jobs of the same size (slider drags, exports, the next photo of the same camera) does not allocate and
//! page-fault hundreds of MB every time.
//!
//! Rules:
//! - Buffers are taken per job ([`BufferPool::job`]); a job that ends with [`Job::finish`]`(true)` returns them, a
//!   failed or dropped job lets them go (their state is unknown).
//! - A reused buffer holds whatever the previous job left: callers write before they read (or clear).
//! - Memory: the idle buffers of all pools together stay below [`idle_budget`]; they are given back after
//!   [`KEEP`] without a job, when a device is lost ([`crate::gpu_lost`]), after an out-of-memory error, and before
//!   a job whose estimated need would not fit beside them ([`make_room`]).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// How long idle buffers stay for the next job (a series of exports or slider steps reuses them; afterwards the
/// memory is given back).
pub const KEEP: Duration = Duration::from_secs(20);

/// Share of the physical memory the idle buffers of all pools may hold (GPU buffers count towards the process on
/// Apple Silicon); half of the share one job may take ([`crate::GPU_MEMORY_SHARE`]).
const IDLE_SHARE: f64 = crate::GPU_MEMORY_SHARE / 2.0;
/// Idle budget when the physical memory is unknown.
const IDLE_FALLBACK: u64 = 1 << 30;

/// Bytes held by idle buffers of all pools.
static IDLE_BYTES: AtomicU64 = AtomicU64::new(0);
/// Buffers handed out again instead of allocated (statistics for measurements, `GRAINEO_GPU_POOL_TRACE`).
static REUSED: AtomicU64 = AtomicU64::new(0);
static ALLOCATED: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Idle {
    /// idle buffers with their bytes in the shared device's memory book (`None` on other devices, e.g. in tests)
    free: Vec<(wgpu::Buffer, Option<crate::gpu_ledger::Booking>)>,
    last_use: Option<Instant>,
}

impl Idle {
    fn bytes(&self) -> u64 {
        self.free.iter().map(|(b, _)| b.size()).sum()
    }

    fn release(&mut self) -> u64 {
        let bytes = self.bytes();
        for (b, _) in self.free.drain(..) {
            b.destroy();
        }
        IDLE_BYTES.fetch_sub(bytes, Ordering::Relaxed);
        bytes
    }
}

/// The idle buffers of all pools as one owner in the shared device's memory book: under pressure the pool used
/// least recently gives its buffers back.
struct IdleOwner;

impl crate::gpu_ledger::Evict for IdleOwner {
    fn oldest(&self) -> Option<Instant> {
        let pools = registry().try_lock().ok()?;
        pools.iter().filter_map(Weak::upgrade).filter_map(|p| p.try_lock().ok().filter(|i| !i.free.is_empty()).and_then(|i| i.last_use)).min()
    }

    fn evict_oldest(&self) -> u64 {
        let Ok(pools) = registry().try_lock() else { return 0 };
        let oldest = pools.iter().filter_map(Weak::upgrade).filter_map(|p| {
            let t = p.try_lock().ok().filter(|i| !i.free.is_empty()).and_then(|i| i.last_use)?;
            Some((t, p))
        });
        let Some((_, pool)) = oldest.min_by_key(|(t, _)| *t) else { return 0 };
        let freed = pool.try_lock().map_or(0, |mut i| i.release());
        freed
    }
}

/// The memory book of the shared device when it is open (never opens it), with the idle buffers registered as owner.
fn shared_ledger() -> Option<&'static crate::gpu_ledger::Ledger> {
    let ledger = &crate::gpu_device::opened()?.ledger;
    static OWNER: OnceLock<Arc<dyn crate::gpu_ledger::Evict>> = OnceLock::new();
    OWNER.get_or_init(|| {
        let o: Arc<dyn crate::gpu_ledger::Evict> = Arc::new(IdleOwner);
        ledger.register("idle pool buffers", &o);
        o
    });
    Some(ledger)
}

/// All pools, for releasing their idle buffers together.
fn registry() -> &'static Mutex<Vec<Weak<Mutex<Idle>>>> {
    static R: OnceLock<Mutex<Vec<Weak<Mutex<Idle>>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bytes the idle buffers of all pools may hold together.
pub fn idle_budget() -> u64 {
    crate::physical_memory().map_or(IDLE_FALLBACK, |m| (m as f64 * IDLE_SHARE) as u64)
}

/// Gives back the idle buffers of every pool (lost device, out of memory, memory needed elsewhere).
///
/// Called from wgpu callbacks too, which may run while this thread holds a pool: locks it only if free (a pool busy
/// right now gives its buffers back with its job or the sweeper).
pub fn release_idle_buffers() {
    let Ok(pools) = registry().try_lock() else { return };
    for pool in pools.iter().filter_map(Weak::upgrade) {
        if let Ok(mut idle) = pool.try_lock() {
            idle.release();
        }
    }
}

/// A job is about to need about `bytes` of GPU memory: if that and the idle buffers together would exceed the share
/// one job may take, the idle buffers are given back first (budget checked beforehand instead of after an
/// out-of-memory error).
pub fn make_room(bytes: u64) {
    if let Some(ledger) = shared_ledger() {
        ledger.make_room(bytes);
    }
    let share = crate::physical_memory().map_or(u64::MAX, |m| (m as f64 * crate::GPU_MEMORY_SHARE) as u64);
    if bytes.saturating_add(IDLE_BYTES.load(Ordering::Relaxed)) > share {
        release_idle_buffers();
    }
}

/// (reused, allocated) buffers so far.
pub fn pool_stats() -> (u64, u64) {
    (REUSED.load(Ordering::Relaxed), ALLOCATED.load(Ordering::Relaxed))
}

/// Gives back the buffers of pools without a job for [`KEEP`]; one thread for all pools, started with the first.
fn start_sweeper() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("gpu buffer sweeper".into()).spawn(|| loop {
            std::thread::sleep(KEEP / 4);
            let mut pools = lock(registry());
            pools.retain(|w| w.strong_count() > 0);
            for pool in pools.iter().filter_map(Weak::upgrade) {
                let mut idle = lock(&pool);
                if idle.last_use.is_some_and(|t| t.elapsed() >= KEEP) {
                    idle.release();
                    idle.last_use = None;
                }
            }
        });
    });
}

/// Idle buffers of one GPU device (buffers cannot move between devices).
pub struct BufferPool {
    idle: Arc<Mutex<Idle>>,
}

impl Default for BufferPool {
    fn default() -> Self {
        Self::new()
    }
}

impl BufferPool {
    pub fn new() -> Self {
        let idle = Arc::new(Mutex::new(Idle::default()));
        lock(registry()).push(Arc::downgrade(&idle));
        start_sweeper();
        BufferPool { idle }
    }

    /// Starts a job on `device`: its buffers come from this pool and go back with [`Job::finish`].
    pub fn job<'a>(&'a self, device: &'a wgpu::Device) -> Job<'a> {
        Job { pool: self, device, taken: Vec::new() }
    }

    /// Bytes of idle buffers of this pool.
    pub fn idle_bytes(&self) -> u64 {
        lock(&self.idle).bytes()
    }

    fn take(&self, size: u64, usage: wgpu::BufferUsages) -> Option<wgpu::Buffer> {
        let mut idle = lock(&self.idle);
        let i = idle.free.iter().enumerate().filter(|(_, (b, _))| b.usage() == usage && b.size() >= size && b.size() <= size.saturating_mul(2)).min_by_key(|(_, (b, _))| b.size()).map(|(i, _)| i)?;
        let (b, _booking) = idle.free.swap_remove(i);
        IDLE_BYTES.fetch_sub(b.size(), Ordering::Relaxed);
        Some(b)
    }

    fn give_back(&self, buffers: Vec<wgpu::Buffer>) {
        let mut idle = lock(&self.idle);
        idle.last_use = Some(Instant::now());
        if !crate::gpu_allowed() {
            idle.release();
            return;
        }
        let budget = idle_budget();
        let ledger = shared_ledger();
        for b in buffers {
            let size = b.size();
            if IDLE_BYTES.load(Ordering::Relaxed).saturating_add(size) > budget {
                // over the budget: the oldest idle buffers of this pool go first, then the new one if still too big
                while !idle.free.is_empty() && IDLE_BYTES.load(Ordering::Relaxed).saturating_add(size) > budget {
                    let (old, _booking) = idle.free.remove(0);
                    IDLE_BYTES.fetch_sub(old.size(), Ordering::Relaxed);
                    old.destroy();
                }
                if IDLE_BYTES.load(Ordering::Relaxed).saturating_add(size) > budget {
                    b.destroy();
                    continue;
                }
            }
            // the memory book of the device: room for it beside resident images, or it goes
            let booking = match ledger {
                Some(l) => match l.book(crate::gpu_ledger::Class::Pool, size) {
                    Some(bk) => Some(bk),
                    None => {
                        b.destroy();
                        continue;
                    }
                },
                None => None,
            };
            IDLE_BYTES.fetch_add(size, Ordering::Relaxed);
            idle.free.push((b, booking));
        }
    }
}

impl Drop for BufferPool {
    fn drop(&mut self) {
        lock(&self.idle).release();
    }
}

/// The buffers of one running job (see [`BufferPool::job`]). Dropped without [`Job::finish`], the buffers are not
/// reused.
pub struct Job<'a> {
    pool: &'a BufferPool,
    device: &'a wgpu::Device,
    taken: Vec<wgpu::Buffer>,
}

impl Job<'_> {
    /// A buffer of at least `bytes` (rounded up to 16) with exactly `usage`; content undefined (a reused buffer
    /// holds the previous job's data). `mapped_at_creation` is not offered: map a `MAP_WRITE` buffer or use
    /// [`Job::filled`].
    pub fn buffer(&mut self, label: &str, bytes: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let size = bytes.max(16).div_ceil(16) * 16;
        let b = match self.pool.take(size, usage) {
            Some(b) => {
                REUSED.fetch_add(1, Ordering::Relaxed);
                b
            }
            None => {
                ALLOCATED.fetch_add(1, Ordering::Relaxed);
                self.device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
            }
        };
        self.taken.push(b.clone());
        b
    }

    /// A buffer with `usage | COPY_DST` holding `data` (written through the queue; the rest of a reused buffer keeps
    /// old data, so shaders must only read the first `data.len()` bytes or callers pad `data`).
    pub fn filled(&mut self, queue: &wgpu::Queue, label: &str, data: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let b = self.buffer(label, data.len() as u64, usage | wgpu::BufferUsages::COPY_DST);
        let whole = data.len() / 4 * 4;
        if whole > 0 {
            queue.write_buffer(&b, 0, &data[..whole]);
        }
        if whole < data.len() {
            let mut tail = [0u8; 4];
            tail[..data.len() - whole].copy_from_slice(&data[whole..]);
            queue.write_buffer(&b, whole as u64, &tail);
        }
        b
    }

    /// The job is over and the card is done with its buffers: `keep` returns them to the pool, otherwise (after a
    /// failure) they are given back to the driver.
    pub fn finish(mut self, keep: bool) {
        let taken = std::mem::take(&mut self.taken);
        if keep {
            self.pool.give_back(taken);
        } else {
            self.pool.give_back(Vec::new());
            for b in taken {
                b.destroy();
            }
        }
    }
}

impl Drop for Job<'_> {
    fn drop(&mut self) {
        for b in self.taken.drain(..) {
            b.destroy();
        }
    }
}

#[cfg(test)]
mod tests {
    /// the tests release the idle buffers of all pools: one at a time
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
    }

    #[test]
    fn buffers_of_a_finished_job_are_reused_failed_ones_not() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let Some((device, queue)) = device() else { return };
        let pool = super::BufferPool::new();
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let mut job = pool.job(&device);
        let a = job.buffer("a", 1000, usage);
        job.finish(true);
        assert_eq!(pool.idle_bytes(), a.size());
        // same usage, size within 2×: the same buffer
        let mut job = pool.job(&device);
        let b = job.buffer("b", 900, usage);
        assert_eq!(a, b);
        assert_eq!(pool.idle_bytes(), 0);
        // other usage: a new one
        let c = job.filled(&queue, "c", &[1, 2, 3], wgpu::BufferUsages::STORAGE);
        assert_ne!(b, c);
        drop(job);
        assert_eq!(pool.idle_bytes(), 0);
        // much smaller request: not the large buffer
        let mut job = pool.job(&device);
        let big = job.buffer("big", 1 << 20, usage);
        job.finish(true);
        let mut job = pool.job(&device);
        let small = job.buffer("small", 1000, usage);
        assert_ne!(big, small);
        job.finish(false);
        super::release_idle_buffers();
        assert_eq!(pool.idle_bytes(), 0);
    }

    #[test]
    fn a_job_too_large_beside_the_idle_buffers_releases_them() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let Some((device, _)) = device() else { return };
        let pool = super::BufferPool::new();
        let mut job = pool.job(&device);
        job.buffer("a", 1 << 20, wgpu::BufferUsages::STORAGE);
        job.finish(true);
        super::make_room(1 << 10);
        assert!(pool.idle_bytes() > 0, "a small job keeps them");
        super::make_room(u64::MAX / 2);
        assert_eq!(pool.idle_bytes(), 0);
    }
}
