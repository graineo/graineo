//! The one owner of loaded models: reading and optimizing a model file costs more than a run of the small ones
//! (SAM decoder ≈ 120 ms per click against 90 ms for the run, depth 0.75–3.5 s per call), so every model of this crate
//! is loaded through [`get`] and kept for the next call.
//!
//! - **Key**: the file and the inputs the plan was optimized for (shapes, constant values, reading options); the SAM
//!   decoder therefore has one plan per number of prompt points and output size.
//! - **Budget**: least recently used plans leave first once the estimated size of all plans exceeds [`BUDGET`] (a plan
//!   is counted as twice its file: the weights plus the packed copies the optimizer makes). A single plan larger than
//!   the budget is still kept, alone.
//! - **Release**: [`relieve`] on memory pressure of the system, [`trim_idle`] after [`IDLE`] without use (both called by
//!   the app's memory watch), [`release`] when a tool is switched off.
//! - **Threads**: callers on several threads may ask at once; a file is read once, the others wait for it.
//!
//! A [`Model`] handed out stays valid after it left the cache (the plan is shared), so a release never breaks a run.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::runtime::{Input, Model, Options};

/// Estimated size of all kept plans before the least recently used leave.
pub const BUDGET: u64 = 1 << 30;
/// Plans unused this long are dropped by [`trim_idle`].
pub const IDLE: Duration = Duration::from_secs(10 * 60);
/// On memory pressure below "critical", plans unused this long are dropped.
const PRESSURE_IDLE: Duration = Duration::from_secs(30);

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    path: PathBuf,
    inputs: String,
}

struct Entry<M> {
    key: Key,
    model: M,
    bytes: u64,
    used: Instant,
}

struct Cache<M> {
    /// least recently used first
    entries: Vec<Entry<M>>,
    /// plans being read right now
    loading: Vec<Key>,
}

static CACHE: Mutex<Cache<Model>> = Mutex::new(Cache { entries: Vec::new(), loading: Vec::new() });
static LOADED: Condvar = Condvar::new();

fn lock() -> std::sync::MutexGuard<'static, Cache<Model>> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

fn signature(inputs: &[Input], options: Options) -> String {
    let mut s = format!("lenient={};", options.lenient);
    for i in inputs {
        match i {
            Input::Shape(shape) => _ = write!(s, "s{shape:?};"),
            Input::Const(t) => {
                _ = write!(s, "c{:?}=", t.shape);
                for v in &t.data {
                    _ = write!(s, "{:08x},", v.to_bits());
                }
                s.push(';');
            }
        }
    }
    s
}

impl<M: Clone> Cache<M> {
    fn hit(&mut self, key: &Key) -> Option<M> {
        let i = self.entries.iter().position(|e| &e.key == key)?;
        let mut e = self.entries.remove(i);
        e.used = Instant::now();
        let m = e.model.clone();
        self.entries.push(e);
        Some(m)
    }

    fn insert(&mut self, key: Key, model: M, bytes: u64) {
        self.entries.retain(|e| e.key != key);
        self.entries.push(Entry { key, model, bytes, used: Instant::now() });
        // least recently used leave until the rest fits; the newest stays in any case
        while self.entries.len() > 1 && self.entries.iter().map(|e| e.bytes).sum::<u64>() > BUDGET {
            self.entries.remove(0);
        }
    }
}

/// The plan of the model file `path` for these inputs: kept from an earlier call, or read and optimized now (and
/// kept). While another thread reads the same plan, this call waits for it instead of reading the file twice.
pub fn get(path: &Path, inputs: &[Input], options: Options) -> Result<Model, String> {
    let key = Key { path: path.to_path_buf(), inputs: signature(inputs, options) };
    let mut c = lock();
    loop {
        if let Some(m) = c.hit(&key) {
            return Ok(m);
        }
        if !c.loading.contains(&key) {
            break;
        }
        c = LOADED.wait(c).unwrap_or_else(|e| e.into_inner());
    }
    c.loading.push(key.clone());
    drop(c);
    let t = Instant::now();
    let loaded = Model::load(path, inputs, options);
    LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    LOAD_MS.fetch_add(t.elapsed().as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
    let mut c = lock();
    c.loading.retain(|k| k != &key);
    if let Ok(m) = &loaded {
        let bytes = std::fs::metadata(path).map_or(0, |m| m.len()).saturating_mul(2);
        c.insert(key, m.clone(), bytes);
    }
    drop(c);
    LOADED.notify_all();
    loaded
}

static LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LOAD_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Plans read and optimized so far (all models) and the milliseconds that took: the difference over a call shows
/// in the logs whether it found its model kept (diagnosis of "the second call loads again").
pub fn loads() -> (u64, u64) {
    (LOADS.load(std::sync::atomic::Ordering::Relaxed), LOAD_MS.load(std::sync::atomic::Ordering::Relaxed))
}

/// Is the plan of the model file `path` for these inputs kept (a call of [`get`] would not read the file)?
pub fn contains(path: &Path, inputs: &[Input], options: Options) -> bool {
    let key = Key { path: path.to_path_buf(), inputs: signature(inputs, options) };
    lock().entries.iter().any(|e| e.key == key)
}

/// Drop the plans of the model file `path` (a tool was switched off; the next call reads the file again).
pub fn release(path: &Path) {
    lock().entries.retain(|e| e.key.path != path);
    #[cfg(feature = "onnx")]
    crate::depth_gpu::release(path);
}

/// Memory pressure of the system: at "critical" every plan leaves, otherwise those unused for 30 s. Returns the
/// estimated bytes given back.
pub fn relieve(critical: bool) -> u64 {
    #[cfg(feature = "onnx")]
    let card = crate::depth_gpu::relieve(critical);
    #[cfg(not(feature = "onnx"))]
    let card = 0;
    card + drop_where(|e, now| critical || now.duration_since(e.used) >= PRESSURE_IDLE)
}

/// Drop the plans unused for [`IDLE`]; cheap, meant to be called now and then. Returns the estimated bytes given back.
pub fn trim_idle() -> u64 {
    #[cfg(feature = "onnx")]
    let card = crate::depth_gpu::trim_idle();
    #[cfg(not(feature = "onnx"))]
    let card = 0;
    card + drop_where(|e, now| now.duration_since(e.used) >= IDLE)
}

fn drop_where(f: impl Fn(&Entry<Model>, Instant) -> bool) -> u64 {
    let mut c = lock();
    if c.entries.is_empty() {
        return 0;
    }
    let now = Instant::now();
    let before: u64 = c.entries.iter().map(|e| e.bytes).sum();
    c.entries.retain(|e| !f(e, now));
    before - c.entries.iter().map(|e| e.bytes).sum::<u64>()
}

/// Number of kept plans and their estimated bytes.
pub fn usage() -> (usize, u64) {
    let c = lock();
    (c.entries.len(), c.entries.iter().map(|e| e.bytes).sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Tensor;

    #[test]
    fn signature_tells_shapes_and_constants_apart() {
        let a = signature(&[Input::Shape(vec![1, 2])], Options::default());
        let b = signature(&[Input::Shape(vec![1, 3])], Options::default());
        let c = signature(&[Input::Const(Tensor::new([2], vec![681.0, 1024.0]).unwrap())], Options::default());
        let d = signature(&[Input::Const(Tensor::new([2], vec![682.0, 1024.0]).unwrap())], Options::default());
        let e = signature(&[Input::Shape(vec![1, 2])], Options { lenient: true });
        assert!(a != b && c != d && a != e);
        assert_eq!(a, signature(&[Input::Shape(vec![1, 2])], Options::default()));
    }

    #[test]
    fn least_recently_used_leave_beyond_the_budget() {
        let key = |n: &str| Key { path: PathBuf::from(n), inputs: String::new() };
        let mut c = Cache::<()> { entries: Vec::new(), loading: Vec::new() };
        let third = BUDGET / 3 + 1;
        c.insert(key("a"), (), third);
        c.insert(key("b"), (), third);
        assert!(c.hit(&key("a")).is_some(), "a used again: b is now the oldest");
        c.insert(key("c"), (), third);
        let names: Vec<_> = c.entries.iter().map(|e| e.key.path.clone()).collect();
        assert_eq!(names, vec![PathBuf::from("a"), PathBuf::from("c")]);
        // one plan larger than the budget stays alone
        c.insert(key("big"), (), BUDGET * 2);
        assert_eq!(c.entries.len(), 1);
    }
}
