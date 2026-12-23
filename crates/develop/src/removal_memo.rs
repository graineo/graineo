//! Memo of healed removals ([`crate::spots::Removal`]) and heal spots. Blending a stored fill into the photo solves a Poisson
//! equation over the marked area (`retouch`, conjugate gradients at full resolution): seconds for a large marking. Every
//! rendering of the retouch stage did that again for every removal of the photo, so each further removal made every
//! rendering slower, above all the one that prepares the model input of the next removal (it develops the photo with
//! all earlier removals): n removals in a row cost n(n−1)/2 solves instead of n.
//!
//! The result of one removal depends only on the samples of its region at this stage (the healing reads nothing else),
//! its stored fill (content name) and its marking. The memo keys exactly these (SHA-256 over the region's samples and
//! the removal) and keeps the changed rectangle, so a hit writes the same bits the solve would write. A changed
//! development, another removal before it that overlaps its region, or another fill gives another key; nothing has to
//! be invalidated by hand. Removing a removal in the middle recomputes exactly the later ones whose region it touched.
//!
//! The same holds for heal spots ([`crate::spots::Spot`]): the Poisson solve of one spot reads the samples of its
//! circle's box and of its source box (one sample wider on every side) and nothing else, so [`spot_key`] fingerprints
//! exactly these. A slider after the retouch stage (a mask, the look, geometry), zoom and pan leave every spot's key
//! alone; a slider before it (exposure …) changes the samples, so its spots are solved again, as they must.
//!
//! Bounded in memory ([`BUDGET`], least recently used goes first); nothing is written to disk.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use crate::spots::Removal;

/// Most bytes of healed samples kept (all photos together).
pub const BUDGET: usize = 256 << 20;

/// Raised when the healing of removals changes (old results must not be reused).
const VERSION: u32 = 1;

pub type Key = [u8; 32];

/// The healed samples of one removal: `rect` (x, y, w, h in image pixels), linear RGB; `None` = the healing left the
/// image unchanged (marking at the border, solver failed).
pub struct Healed {
    pub rect: [usize; 4],
    pub rgb: Vec<f32>,
}

struct Memo {
    /// most recently used last
    entries: VecDeque<(Key, Option<Arc<Healed>>)>,
    bytes: usize,
}

static MEMO: Mutex<Memo> = Mutex::new(Memo { entries: VecDeque::new(), bytes: 0 });

fn size(h: &Option<Arc<Healed>>) -> usize {
    h.as_ref().map_or(0, |h| h.rgb.len() * 4) + 64
}

/// The key of removal `r` on `lin` (linear RGB, `w × h`) with its region `region` (x, y, w, h in pixels).
pub fn key(lin: &[f32], w: usize, h: usize, region: [usize; 4], r: &Removal) -> Key {
    let mut d = Sha256::new();
    d.update(VERSION.to_le_bytes());
    for v in [w, h, region[0], region[1], region[2], region[3]] {
        d.update((v as u64).to_le_bytes());
    }
    d.update((r.patch.len() as u64).to_le_bytes());
    d.update(r.patch.as_bytes());
    for v in [r.center[0], r.center[1], r.radius] {
        d.update(v.to_bits().to_le_bytes());
    }
    d.update((r.strokes.len() as u64).to_le_bytes());
    for st in &r.strokes {
        d.update([st.erase as u8]);
        d.update(st.radius.to_bits().to_le_bytes());
        d.update((st.points.len() as u64).to_le_bytes());
        for p in &st.points {
            d.update(p[0].to_bits().to_le_bytes());
            d.update(p[1].to_bits().to_le_bytes());
        }
    }
    let [x0, y0, rw, rh] = region;
    let mut row = Vec::with_capacity(rw * 3 * 4);
    for y in y0..y0 + rh {
        row.clear();
        for v in &lin[(y * w + x0) * 3..(y * w + x0 + rw) * 3] {
            row.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        d.update(&row);
    }
    d.finalize().into()
}

/// The key of heal spot `sp` on `lin` (linear RGB, `w × h`): `bounds` (x, y, w, h) is the box of its mask, `shift`
/// the offset of the source. Fingerprint of the spot, the image size and the samples of both boxes with their one-sample
/// rim (what the heal reads).
pub fn spot_key(lin: &[f32], w: usize, h: usize, bounds: [usize; 4], shift: [i32; 2], sp: &crate::spots::Spot) -> Key {
    let mut d = Sha256::new();
    d.update(VERSION.to_le_bytes());
    d.update(b"spot");
    for v in [w, h, bounds[0], bounds[1], bounds[2], bounds[3]] {
        d.update((v as u64).to_le_bytes());
    }
    for v in shift {
        d.update(v.to_le_bytes());
    }
    d.update([sp.clone as u8]);
    for v in [sp.center[0], sp.center[1], sp.source[0], sp.source[1], sp.radius, sp.opacity] {
        d.update(v.to_bits().to_le_bytes());
    }
    let mut row = Vec::new();
    for (ox, oy) in [(0i64, 0i64), (shift[0] as i64, shift[1] as i64)] {
        let x0 = (bounds[0] as i64 + ox - 1).clamp(0, w as i64) as usize;
        let x1 = (bounds[0] as i64 + ox + bounds[2] as i64 + 1).clamp(0, w as i64) as usize;
        let y0 = (bounds[1] as i64 + oy - 1).clamp(0, h as i64) as usize;
        let y1 = (bounds[1] as i64 + oy + bounds[3] as i64 + 1).clamp(0, h as i64) as usize;
        for y in y0..y1 {
            row.clear();
            for v in &lin[(y * w + x0) * 3..(y * w + x1) * 3] {
                row.extend_from_slice(&v.to_bits().to_le_bytes());
            }
            d.update(&row);
        }
    }
    d.finalize().into()
}

/// The remembered result of `key` (`Some(None)`: the removal changes nothing).
pub fn get(key: &Key) -> Option<Option<Arc<Healed>>> {
    if bypassed() {
        return None;
    }
    let mut m = MEMO.lock().unwrap_or_else(|e| e.into_inner());
    let i = m.entries.iter().position(|(k, _)| k == key)?;
    let e = m.entries.remove(i)?;
    let v = e.1.clone();
    m.entries.push_back(e);
    Some(v)
}

/// Remember the result of `key`; the least recently used results go when the budget is exceeded.
pub fn put(key: Key, v: Option<Arc<Healed>>) {
    if bypassed() {
        return;
    }
    let n = size(&v);
    if n > BUDGET {
        return;
    }
    let mut m = MEMO.lock().unwrap_or_else(|e| e.into_inner());
    if m.entries.iter().any(|(k, _)| *k == key) {
        return;
    }
    while m.bytes + n > BUDGET {
        let Some((_, old)) = m.entries.pop_front() else { break };
        m.bytes -= size(&old);
    }
    m.bytes += n;
    m.entries.push_back((key, v));
}

/// Number of results and bytes kept.
pub fn usage() -> (usize, usize) {
    let m = MEMO.lock().unwrap_or_else(|e| e.into_inner());
    (m.entries.len(), m.bytes)
}

thread_local! {
    /// Healing solves done on this thread (tests count them).
    static SOLVES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Memo switched off on this thread (tests compare against computing everything anew).
    static BYPASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn count_solve() {
    SOLVES.with(|c| c.set(c.get() + 1));
}

/// Healing solves done on the calling thread so far.
pub fn solves() -> u64 {
    SOLVES.with(|c| c.get())
}

fn bypassed() -> bool {
    BYPASS.with(|c| c.get())
}

/// Run `f` on this thread without the memo (every removal is healed anew), for comparisons.
pub fn without<T>(f: impl FnOnce() -> T) -> T {
    let before = BYPASS.with(|c| c.replace(true));
    let out = f();
    BYPASS.with(|c| c.set(before));
    out
}
