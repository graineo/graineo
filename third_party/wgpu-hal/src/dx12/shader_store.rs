//! graineo: compiled shaders of FXC kept on disk, and the loop hint that makes FXC fast.
//!
//! FXC first tries to unroll every loop, also those whose number of rounds is only known on the card. For the compute shaders of
//! graineo that takes up to a minute each, at every start of the program, since Direct3D 12 has no store of its own that
//! wgpu uses. `[loop]` in front of each loop tells it not to try. What it compiled is stored under a hash of everything it
//! depends on.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Counts up when the way shaders are compiled changes.
const REVISION: u32 = 1;
/// Above this many files the store starts anew (those of earlier versions of the program are never asked for again).
const MOST: usize = 2000;

/// Pipelines the driver is making now.
static MAKING: AtomicUsize = AtomicUsize::new(0);
static CLOSING: AtomicBool = AtomicBool::new(false);

/// A pipeline being made: the process must not end while the driver works on it.
pub(super) struct Making;

impl Making {
    /// `None` once the program is ending ([`finish_pipelines`]).
    pub(super) fn start() -> Option<Self> {
        MAKING.fetch_add(1, Ordering::SeqCst);
        let making = Self;
        (!CLOSING.load(Ordering::SeqCst)).then_some(making)
    }
}

/// Held while one compute pipeline is made: compiling several at once keeps every processor core busy and leaves several
/// threads in the driver when the program is ended from outside.
pub(super) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn closing() -> bool {
    CLOSING.load(Ordering::SeqCst)
}

/// With `GRAINEO_GPU_TIMING=1`: how long the compiler (or the store) and the driver took for a pipeline.
pub(super) fn report(entry: &str, compiled: Duration, all: Duration) {
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var("GRAINEO_GPU_TIMING").is_ok_and(|v| v == "1")) {
        std::eprintln!("gpu timing: pipeline {entry}: shader {:.2} s, driver {:.2} s", compiled.as_secs_f64(), (all - compiled).as_secs_f64());
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        MAKING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Before the process ends: no pipeline is begun any more, and those being made are waited for, at most `patience`. A
/// process that ends inside the driver can stay behind there and block the card for every program until the computer is
/// started anew (Radeon R9 M370X, driver 15.200, Windows 10). `false`: one is still being made.
pub fn finish_pipelines(patience: Duration) -> bool {
    CLOSING.store(true, Ordering::SeqCst);
    let start = Instant::now();
    while MAKING.load(Ordering::SeqCst) > 0 {
        if start.elapsed() >= patience {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

/// The folder compiled shaders are stored in (made when needed); without one nothing is stored. The first call counts.
pub fn set_shader_store(dir: PathBuf) {
    if DIR.set(dir).is_ok() {
        let Some(dir) = DIR.get() else { return };
        let files = || std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "dxbc"));
        if files().count() > MOST {
            files().for_each(|p| {
                let _ = std::fs::remove_file(p);
            });
        }
    }
}

/// `source` with the hint in front of every loop naga wrote.
pub(super) fn with_loops_kept(source: &str) -> std::string::String {
    source.replace("while(true) {", "[loop] while(true) {")
}

fn fnv(parts: &[&[u8]], start: u64) -> u64 {
    parts.iter().flat_map(|p| p.iter().chain(&[0xff])).fold(start, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

pub(super) fn file(source: &str, entry: &str, target: &str, flags: u32) -> Option<PathBuf> {
    let parts = [source.as_bytes(), entry.as_bytes(), target.as_bytes(), &flags.to_le_bytes(), &REVISION.to_le_bytes()];
    let key = [0xcbf2_9ce4_8422_2325, 0x9ae1_6a3b_2f90_404f].map(|s| fnv(&parts, s));
    Some(DIR.get()?.join(std::format!("{:016x}{:016x}.dxbc", key[0], key[1])))
}

/// A stored shader; `None` when there is none or the file is damaged.
pub(super) fn read(file: &Path) -> Option<std::vec::Vec<u8>> {
    let mut data = std::fs::read(file).ok()?;
    let sum = u64::from_le_bytes(data.get(data.len().checked_sub(8)?..)?.try_into().ok()?);
    data.truncate(data.len() - 8);
    (sum == fnv(&[&data], 0) && data.starts_with(b"DXBC")).then_some(data)
}

/// Stores a shader; written beside its place first, so that a crash leaves no half file. Errors only cost time later.
pub(super) fn write(file: &Path, data: &[u8]) {
    let Some(dir) = file.parent() else { return };
    let part = file.with_extension(std::format!("{}-{:?}.tmp", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let all = [data, &fnv(&[data], 0).to_le_bytes()].concat();
    let written = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&part, all)).and_then(|()| std::fs::rename(&part, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
}
