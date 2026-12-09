//! Parallel decoding of the TRUE entropy coding of Foveon X3F files (graineo addition, Apache-2.0 like the
//! rest of x3fuse-core).
//!
//! A TRUE stream is a sequence of prefix codes (Huffman, at most 16 bits) each followed by as many raw
//! difference bits as the code's symbol says. There are no restart markers, so the stream can only be read from
//! the start. It is decoded in parallel anyway, with published methods:
//!
//! 1. **Split and resynchronise** (Klein & Wiseman 2003, "Parallel Huffman decoding with applications to JPEG
//!    files"; Dougall Johnson 2022, "Parallelising Huffman decoding … synchronising non-self-synchronising prefix
//!    codes"): the bit stream is cut into pieces at arbitrary bit positions. Every piece is decoded speculatively
//!    from its cut; a prefix code read from a wrong bit position falls back into step with the true code
//!    boundaries after a few codes. Each piece records where its first codes start; the piece before it then
//!    decodes on (exactly) past the cut until it reaches one of those positions. From there both agree, and the
//!    exact start (bit position and code index) of every piece is known.
//! 2. **Decode the pieces with local sums**: every piece decodes its codes exactly, from its exact start, and
//!    writes the running sums of the differences as if every row segment started at zero.
//! 3. **Prefix sums** (Blelloch 1993, "Prefix sums and their applications"): the start values of the row
//!    segments follow from the few values at the start of each row and the sums at the end of each segment; a last
//!    pass adds them.
//!
//! The result is the same as decoding the whole stream from the start. Anything the sequential decoders treat
//! specially (codes outside the table, values outside 16 bits, streams that end too early, pieces that do not
//! resynchronise) makes [`decode_true_planes`] return [`Fail::Fallback`], and the caller decodes sequentially as
//! before, with exactly the old results and error reports.
//!
//! The work runs in pools sized by the purpose of the decode ([`threads`], [`Purpose`]): all performance cores for
//! the photo on screen, fewer for preloading and background work, none extra while the system is busy.

use std::sync::OnceLock;

/// Interleaved lanes per thread (Merrill planes), see the module.
pub mod lanes;

use rayon::prelude::*;

/// Why the parallel decoder did not produce a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fail {
    /// the stream needs the sequential decoder (damaged data, unusual geometry, no resynchronisation)
    Fallback,
    /// the cancel callback asked to stop
    Cancelled,
}

/// Prefix-code lookup over the next `width` bits: `(code length, number of difference bits)`; length 0 marks a
/// bit pattern that is no code.
pub struct Table {
    lut: Vec<(u8, u8)>,
    width: u32,
    /// whole codes over the next [`WIDE`] bits (see [`Table::new`]); empty when `width > WIDE`
    wide: Vec<u32>,
}

/// Bits of the wide lookup that resolves a whole code (prefix code and difference bits) in one step; 1 << 13
/// entries of 4 bytes stay in the first-level cache.
const WIDE: u32 = 13;
/// Marks a wide entry that holds the whole code: `bits used | RESOLVED | difference << 16`.
const RESOLVED: u32 = 1 << 8;

impl Table {
    /// `lut` must have `1 << width` entries, `width` 1 … 16, difference bits ≤ 31.
    pub fn new(lut: Vec<(u8, u8)>, width: u32) -> Option<Self> {
        if !(1..=16).contains(&width) || lut.len() != 1 << width {
            return None;
        }
        if lut.iter().any(|&(len, bits)| len as u32 > width || bits > 31) {
            return None;
        }
        let mut t = Self { lut, width, wide: Vec::new() };
        // Wide lookup: wherever code and difference bits fit in the next WIDE bits, one load gives the bits used
        // and the difference itself (instead of load, extraction of the difference bits and sign); other entries
        // are 0 and send `code` to the narrow lookup. Same results by construction (built with `narrow`).
        if width <= WIDE {
            t.wide = (0..1u64 << WIDE)
                .map(|i| {
                    let w = i << (64 - WIDE);
                    let (len, nb) = t.lut[(w >> (64 - width)) as usize];
                    if len == 0 || (len + nb) as u32 > WIDE {
                        return 0;
                    }
                    let (n, d) = narrow(&t, w).unwrap();
                    n | RESOLVED | (d as i16 as u16 as u32) << 16
                })
                .collect();
        }
        Some(t)
    }

    /// Table from the `(code length, code)` pairs of a TRUE section, code left-aligned in a byte (symbol = index =
    /// number of difference bits). Later entries overwrite earlier ones where codes overlap.
    pub fn from_true_pairs(pairs: &[(u8, u8)]) -> Option<Self> {
        let mut lut = vec![(0u8, 0u8); 256];
        for (symbol, &(len, code)) in pairs.iter().enumerate() {
            if len == 0 {
                continue;
            }
            if len > 8 || symbol > 31 {
                return None;
            }
            let start = ((code as usize) >> (8 - len)) << (8 - len);
            for e in &mut lut[start..start + (1 << (8 - len))] {
                *e = (len, symbol as u8);
            }
        }
        Self::new(lut, 8)
    }
}

/// Bit position reader over a byte slice (most significant bit first); past the end only zero bits follow.
struct Bits<'a> {
    data: &'a [u8],
}

impl Bits<'_> {
    /// 64 bits starting at bit `pos` (at least 57 of them valid).
    #[inline(always)]
    fn window(&self, pos: u64) -> u64 {
        let byte = (pos >> 3) as usize;
        let w = match self.data.get(byte..byte + 8) {
            Some(b) => u64::from_be_bytes(b.try_into().unwrap()),
            None => {
                let mut buf = [0u8; 8];
                let rest = self.data.get(byte..).unwrap_or(&[]);
                buf[..rest.len()].copy_from_slice(rest);
                u64::from_be_bytes(buf)
            }
        };
        w << (pos & 7)
    }
}

/// One code at bit `pos`: `(bits used, difference)`, `None` for a pattern that is no code.
#[inline(always)]
fn code(t: &Table, b: &Bits<'_>, pos: u64) -> Option<(u32, i64)> {
    let w = b.window(pos);
    if let Some(&e) = t.wide.get((w >> (64 - WIDE)) as usize) {
        if e & RESOLVED != 0 {
            return Some((e & 0xff, (e >> 16) as u16 as i16 as i64));
        }
    }
    narrow(t, w)
}

/// Code at the top of `w` from the narrow lookup.
#[inline(always)]
fn narrow(t: &Table, w: u64) -> Option<(u32, i64)> {
    let (len, nb) = t.lut[(w >> (64 - t.width)) as usize];
    if len == 0 {
        return None;
    }
    let (len, nb) = (len as u32, nb as u32);
    if nb == 0 {
        return Some((len, 0));
    }
    let raw = ((w << len) >> (64 - nb)) as i64;
    let diff = if raw >> (nb - 1) == 0 { raw - ((1i64 << nb) - 1) } else { raw };
    Some((len + nb, diff))
}

/// Code starts recorded per piece for resynchronisation.
const SYNC_CODES: usize = 4096;
/// Cancel callback polled every this many codes.
const POLL: u64 = 1 << 16;

/// Result of the speculative pass over one piece.
struct Scan {
    /// bit positions of the first [`SYNC_CODES`] code starts
    starts: Vec<u64>,
    /// number of codes from the cut up to `end`
    count: u64,
    /// position after the last code (first code boundary at or after the end of the piece)
    end: u64,
    /// index of the first pattern that is no code
    invalid: Option<u64>,
}

fn scan(t: &Table, b: &Bits<'_>, from: u64, to: u64, cancel: &(dyn Fn() -> bool + Sync)) -> Result<Scan, Fail> {
    let mut s = Scan { starts: Vec::with_capacity(SYNC_CODES), count: 0, end: from, invalid: None };
    let mut pos = from;
    while pos < to {
        if s.count % POLL == POLL - 1 && cancel() {
            return Err(Fail::Cancelled);
        }
        if s.starts.len() < SYNC_CODES {
            s.starts.push(pos);
        }
        match code(t, b, pos) {
            Some((n, _)) => pos += n as u64,
            None => {
                // garbage before the resynchronisation: step on by one bit
                s.invalid.get_or_insert(s.count);
                pos += 1;
            }
        }
        s.count += 1;
    }
    s.end = pos;
    Ok(s)
}

/// Exact range of one piece after resynchronisation.
#[derive(Clone, Copy, Debug)]
struct Piece {
    plane: usize,
    pos: u64,
    first: u64,
    count: u64,
}

/// A row segment decoded by one piece.
#[derive(Clone, Copy, Debug)]
struct Seg {
    row: u32,
    first_col: u32,
    cols: u32,
    /// local sum at the last element of each column parity (0 if the parity has no element)
    last: [i64; 2],
    min: [i64; 2],
    max: [i64; 2],
    /// difference at column 0/1 if the segment holds it (start value of the row)
    head: [Option<i64>; 2],
}

/// Where a decoded plane goes: element `(row, col)` at `ptr + row * row_stride + col * col_stride` for
/// `col < out_cols` (columns beyond are decoded but not stored).
#[derive(Clone, Copy)]
pub struct Output {
    pub ptr: *mut u16,
    pub row_stride: usize,
    pub col_stride: usize,
    pub out_cols: usize,
}

unsafe impl Send for Output {}
unsafe impl Sync for Output {}

/// One TRUE-coded plane: `rows × cols` values, start value `seed`, predictors per 2×2 position (a value is the
/// previous value of the same column parity in its row plus the difference; the first two columns continue from
/// the start of the row two above).
pub struct Plane<'a> {
    pub data: &'a [u8],
    pub seed: i32,
    pub rows: usize,
    pub cols: usize,
    pub out: Output,
}

/// What a decode is for; chooses the number of threads ([`threads`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// a photo the user opens or looks at: all performance cores
    Foreground,
    /// preloading the next photos, slide show: half of them
    Prefetch,
    /// background jobs (offline copies, Sigma base in the background): two threads
    Background,
}

static PURPOSE_HOOK: OnceLock<fn() -> Purpose> = OnceLock::new();

thread_local! {
    static PURPOSE: std::cell::Cell<Option<Purpose>> = const { std::cell::Cell::new(None) };
    static THREADS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with a fixed number of threads for the decodes it starts on this thread (overrides purpose and load;
/// for batch jobs that decide themselves, and for tests).
pub fn with_threads<R>(n: usize, f: impl FnOnce() -> R) -> R {
    let old = THREADS.with(|c| c.replace(Some(n.clamp(1, 16))));
    let r = f();
    THREADS.with(|c| c.set(old));
    r
}

/// Install how the application tells the purpose of the current thread (its pool and intent); without a hook and
/// without [`with_purpose`] decodes count as [`Purpose::Foreground`]. Only the first call counts.
pub fn set_purpose_hook(hook: fn() -> Purpose) {
    let _ = PURPOSE_HOOK.set(hook);
}

/// Run `f` with an explicit purpose for the decodes it starts on this thread (overrides the hook).
pub fn with_purpose<R>(p: Purpose, f: impl FnOnce() -> R) -> R {
    let old = PURPOSE.with(|c| c.replace(Some(p)));
    let r = f();
    PURPOSE.with(|c| c.set(old));
    r
}

fn purpose() -> Purpose {
    PURPOSE.with(|c| c.get()).or_else(|| PURPOSE_HOOK.get().map(|h| h())).unwrap_or(Purpose::Foreground)
}

/// Performance cores (macOS `hw.perflevel0.physicalcpu`), otherwise the available cores.
pub fn performance_cores() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            let mut v: libc::c_int = 0;
            let mut len = std::mem::size_of::<libc::c_int>();
            // SAFETY: valid name, output buffer of the size given
            let ok = unsafe {
                libc::sysctlbyname(c"hw.perflevel0.physicalcpu".as_ptr(), (&mut v as *mut libc::c_int).cast(), &mut len, std::ptr::null_mut(), 0)
            } == 0;
            if ok && v > 0 {
                return v as usize;
            }
        }
        std::thread::available_parallelism().map_or(1, |n| n.get())
    })
}

/// System load (1 minute) where the platform reports it.
fn load() -> Option<f64> {
    #[cfg(unix)]
    {
        let mut l = [0f64; 3];
        // SAFETY: buffer of three values
        if unsafe { libc::getloadavg(l.as_mut_ptr(), 3) } >= 1 {
            return Some(l[0]);
        }
    }
    None
}

/// Number of threads for a decode started now on this thread: `GRAINEO_X3F_DECODE_THREADS` (1 … 16) if set;
/// otherwise by [`Purpose`]: foreground = performance cores (load > 1.5 × all cores: half, > 2.5 ×: 2), preloading =
/// half of them (busy: 2, very busy: 1), background = 2 (load > performance cores: 1). 1 means: decode sequentially.
pub fn threads() -> usize {
    static FIXED: OnceLock<Option<usize>> = OnceLock::new();
    if let Some(n) = *FIXED.get_or_init(|| std::env::var("GRAINEO_X3F_DECODE_THREADS").ok().and_then(|v| v.parse::<usize>().ok()).map(|n| n.clamp(1, 16))) {
        return n;
    }
    if let Some(n) = THREADS.with(|c| c.get()) {
        return n;
    }
    // The 1-minute load is slow and counts waiting processes too (a running graineo alone shows 7–8 on 10 cores):
    // the photo on screen is reduced step by step, never made sequential; background work yields early.
    let perf = performance_cores();
    let all = std::thread::available_parallelism().map_or(perf, |n| n.get()).max(perf) as f64;
    let l = load().unwrap_or(0.0);
    let busy = l > 1.5 * all;
    let very_busy = l > 2.5 * all;
    match purpose() {
        Purpose::Foreground if very_busy => 2,
        Purpose::Foreground if busy => (perf / 2).max(2),
        Purpose::Foreground => perf,
        Purpose::Prefetch if very_busy => 1,
        Purpose::Prefetch if busy => 2,
        Purpose::Prefetch => (perf / 2).max(2),
        Purpose::Background if l > perf as f64 => 1,
        Purpose::Background => 2,
    }
    .min(16)
}

/// Is the parallel decoder switched off (`GRAINEO_X3F_SEQUENTIAL=1`, for comparisons)?
pub fn disabled() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| std::env::var("GRAINEO_X3F_SEQUENTIAL").is_ok_and(|v| v == "1"))
}

/// The decoding pool with `n` threads (one pool per size, created when first needed).
fn pool(n: usize) -> Option<&'static rayon::ThreadPool> {
    static POOLS: std::sync::Mutex<Vec<(usize, &'static rayon::ThreadPool)>> = std::sync::Mutex::new(Vec::new());
    let mut pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, p)) = pools.iter().find(|(k, _)| *k == n) {
        return Some(p);
    }
    let p = rayon::ThreadPoolBuilder::new().num_threads(n).thread_name(move |i| format!("x3f-decode-{n}-{i}")).build().ok()?;
    let p: &'static rayon::ThreadPool = Box::leak(Box::new(p));
    pools.push((n, p));
    Some(p)
}

/// Run `f` in a decoding pool sized by [`threads`] (e.g. row-parallel decoders of other formats); `None` when the
/// work should run sequentially.
pub fn run_limited<R: Send>(f: impl FnOnce() -> R + Send) -> Option<R> {
    let n = threads();
    if disabled() || n < 2 {
        return None;
    }
    pool(n).map(|p| p.install(f))
}

/// [`Fail::Fallback`], reported with `GRAINEO_X3F_DECODE_TRACE=1`.
fn fallback(why: &str) -> Fail {
    if std::env::var_os("GRAINEO_X3F_DECODE_TRACE").is_some() {
        eprintln!("x3f-entropy: sequential again: {why}");
    }
    Fail::Fallback
}

/// Smallest plane worth splitting (codes).
const MIN_PARALLEL: usize = 1 << 18;

/// Decode several TRUE planes (of one image) in parallel. On `Err(Fail::Fallback)` nothing useful was written
/// and the caller decodes sequentially; the output is then overwritten anyway.
///
/// # Safety
/// Every `Output` must be valid for writes of all elements `row < rows`, `col < out_cols`, and the outputs of
/// different planes must not overlap.
pub unsafe fn decode_true_planes(table: &Table, planes: &[Plane<'_>], cancel: &(dyn Fn() -> bool + Sync)) -> Result<(), Fail> {
    let n = threads();
    if disabled() || n < 2 || planes.iter().any(|p| p.cols < 2 || p.rows == 0 || p.rows * p.cols < MIN_PARALLEL || p.cols > u32::MAX as usize || p.rows > u32::MAX as usize) {
        return Err(Fail::Fallback);
    }
    // Worth it? The callers already decode their planes side by side, which takes as long as the largest plane;
    // the split costs about twice the sequential work, spread over `n` threads. Measured (8 performance cores,
    // 28.11.2026): planes of equal size (Merrill, Classic TRUE) never gain, even with 8 threads (92 → 94 ms); the
    // Quattro, whose top plane holds four times the pixels, gains from 3 threads on.
    let max = planes.iter().map(|p| p.data.len()).max().unwrap_or(0) as f64;
    let min = planes.iter().map(|p| p.data.len()).min().unwrap_or(0) as f64;
    let total: f64 = planes.iter().map(|p| p.data.len() as f64).sum();
    let force = std::env::var("GRAINEO_X3F_FORCE_SPLIT").is_ok_and(|v| v == "1");
    if !force && ((planes.len() > 1 && max < 2.0 * min) || 2.0 * total / n as f64 > 1.2 * max) {
        return Err(Fail::Fallback);
    }
    let pool = pool(n).ok_or(Fail::Fallback)?;
    pool.install(|| unsafe { decode_in_pool(table, planes, n, cancel) })
}

/// Steps 1 of the module documentation for several streams: exact pieces (stream, bit position, first code,
/// count) covering the first `needed` codes of every stream.
fn split(table: &Table, streams: &[(&[u8], u64)], min_piece_bits: u64, n: usize, cancel: &(dyn Fn() -> bool + Sync)) -> Result<Vec<Piece>, Fail> {
    // cuts: about three pieces per thread over all streams, in proportion to the size of each stream
    let total_bits: u64 = streams.iter().map(|s| s.0.len() as u64 * 8).sum();
    let target = (total_bits / (n as u64 * 3)).max(min_piece_bits);
    let mut cuts: Vec<(usize, u64, u64)> = Vec::new(); // (stream, from, to)
    for (i, s) in streams.iter().enumerate() {
        let bits = s.0.len() as u64 * 8;
        let n = bits.div_ceil(target).max(1);
        for k in 0..n {
            cuts.push((i, bits * k / n, bits * (k + 1) / n));
        }
    }
    // speculative pass
    let scans: Vec<Scan> = cuts
        .par_iter()
        .map(|&(i, from, to)| scan(table, &Bits { data: streams[i].0 }, from, to, cancel))
        .collect::<Result<_, _>>()?;
    // resynchronise: exact start of every piece
    let mut pieces: Vec<Piece> = Vec::with_capacity(cuts.len());
    let mut k = 0;
    while k < cuts.len() {
        let plane = cuts[k].0;
        let bits = Bits { data: streams[plane].0 };
        let needed = streams[plane].1;
        let mut first = 0u64;
        let mut sync_index = 0usize; // code index in the current scan where the exact codes begin
        let mut pos = 0u64;
        loop {
            let s = &scans[k];
            // an invalid pattern among the exact codes the stream needs (padding behind the last needed code, as
            // in CAMF sections, does not count)
            if s.invalid.is_some_and(|i| i >= sync_index as u64 && first + (i - sync_index as u64) < needed) {
                return Err(fallback("invalid code after the resynchronisation"));
            }
            let mut count = s.count - sync_index as u64;
            let last_of_plane = k + 1 == cuts.len() || cuts[k + 1].0 != plane;
            if last_of_plane {
                pieces.push(Piece { plane, pos, first, count });
                first += count;
                k += 1;
                break;
            }
            // decode on exactly from the end of this piece to a code start of the next one
            let next = &scans[k + 1];
            let mut at = s.end;
            let j = loop {
                match next.starts.binary_search(&at) {
                    Ok(j) => break j,
                    Err(j) if j >= next.starts.len() => {
                        if std::env::var_os("GRAINEO_X3F_DECODE_TRACE").is_some() {
                            eprintln!("x3f-entropy: piece {} did not resynchronise within {SYNC_CODES} codes", k + 1);
                        }
                        return Err(Fail::Fallback);
                    }
                    Err(_) => {}
                }
                let (n, _) = code(table, &bits, at).ok_or_else(|| fallback("invalid code past a cut"))?;
                at += n as u64;
                count += 1;
            };
            pieces.push(Piece { plane, pos, first, count });
            first += count;
            pos = at;
            sync_index = j;
            k += 1;
        }
        if first < needed {
            return Err(fallback("stream ends before the plane")); // stream ends before the plane does
        }
    }
    // keep only the codes the stream needs
    for pc in &mut pieces {
        pc.count = pc.count.min(streams[pc.plane].1.saturating_sub(pc.first));
    }
    Ok(pieces)
}

/// A byte stream with a single running predictor (CAMF type 5): `out[i] = (seed + d₀ + … + dᵢ) mod 256`. Pieces
/// decode their sums from zero; their start values are the prefix sums of the piece totals.
pub fn decode_running_u8(table: &Table, data: &[u8], seed: i32, out: &mut [u8], cancel: &(dyn Fn() -> bool + Sync)) -> Result<(), Fail> {
    let n = threads();
    if disabled() || n < 2 || out.len() < MIN_PARALLEL {
        return Err(Fail::Fallback);
    }
    let pool = pool(n).ok_or(Fail::Fallback)?;
    pool.install(|| {
        let pieces = split(table, &[(data, out.len() as u64)], 1 << 18, n, cancel)?;
        let b = Bits { data };
        let limit = data.len() as u64 * 8;
        // split `out` along the pieces
        let mut parts: Vec<(&Piece, &mut [u8])> = Vec::with_capacity(pieces.len());
        let mut rest = &mut *out;
        for pc in &pieces {
            let (a, r) = rest.split_at_mut(pc.count as usize);
            parts.push((pc, a));
            rest = r;
        }
        let totals: Vec<i32> = parts
            .par_iter_mut()
            .map(|(pc, o)| {
                let mut pos = pc.pos;
                let mut acc = 0i32;
                for (i, e) in o.iter_mut().enumerate() {
                    if i as u64 % POLL == POLL - 1 && cancel() {
                        return Err(Fail::Cancelled);
                    }
                    let (n, d) = code(table, &b, pos).ok_or_else(|| fallback("invalid code in a piece"))?;
                    pos += n as u64;
                    acc = acc.wrapping_add(d as i32);
                    *e = acc as u8;
                }
                if pos > limit {
                    return Err(fallback("read past the end"));
                }
                Ok(acc)
            })
            .collect::<Result<_, _>>()?;
        let mut offs = Vec::with_capacity(totals.len());
        let mut run = seed;
        for t in &totals {
            offs.push(run);
            run = run.wrapping_add(*t);
        }
        parts.par_iter_mut().zip(offs.par_iter()).for_each(|((_, o), &off)| {
            for e in o.iter_mut() {
                *e = e.wrapping_add(off as u8);
            }
        });
        Ok(())
    })
}

unsafe fn decode_in_pool(table: &Table, planes: &[Plane<'_>], n: usize, cancel: &(dyn Fn() -> bool + Sync)) -> Result<(), Fail> {
    // 1. split and resynchronise
    let streams: Vec<(&[u8], u64)> = planes.iter().map(|p| (p.data, (p.rows * p.cols) as u64)).collect();
    let pieces = split(table, &streams, 1 << 20, n, cancel)?;
    // 2. exact decoding with local sums
    let segs: Vec<Vec<Seg>> = pieces
        .par_iter()
        .map(|pc| unsafe { decode_piece(table, &planes[pc.plane], pc, cancel) })
        .collect::<Result<_, _>>()?;
    // 3. start value of every segment (sequential over the few values per row), range check
    let mut offsets: Vec<Vec<[i64; 2]>> = Vec::with_capacity(segs.len());
    let mut plane_now = usize::MAX;
    let mut row_start: Vec<[i64; 2]> = Vec::new();
    let mut row = u32::MAX;
    let mut base = [0i64; 2];
    let mut carry = [0i64; 2];
    for (pc, list) in pieces.iter().zip(&segs) {
        let p = &planes[pc.plane];
        if pc.plane != plane_now {
            plane_now = pc.plane;
            row_start = vec![[0; 2]; p.rows];
            row = u32::MAX;
        }
        let mut offs = Vec::with_capacity(list.len());
        for s in list {
            if s.row != row {
                row = s.row;
                carry = [0; 2];
                let r = s.row as usize;
                base = if r >= 2 { row_start[r - 2] } else { [p.seed as i64; 2] };
            }
            let mut off = [0i64; 2];
            for o in 0..2 {
                off[o] = base[o] + carry[o];
                if s.min[o] <= s.max[o] && (off[o] + s.min[o] < 0 || off[o] + s.max[o] > u16::MAX as i64) {
                    return Err(Fail::Fallback); // values outside 16 bits: the sequential decoders decide
                }
                if let Some(d) = s.head[o] {
                    row_start[s.row as usize][o] = base[o] + d;
                }
                carry[o] += s.last[o];
            }
            offs.push(off);
        }
        offsets.push(offs);
    }
    // apply the start values
    pieces.par_iter().zip(segs.par_iter()).zip(offsets.par_iter()).for_each(|((pc, list), offs)| {
        let out = planes[pc.plane].out;
        for (s, off) in list.iter().zip(offs) {
            let end = ((s.first_col + s.cols) as usize).min(out.out_cols);
            let row = unsafe { out.ptr.add(s.row as usize * out.row_stride) };
            for c in s.first_col as usize..end {
                unsafe {
                    let e = row.add(c * out.col_stride);
                    *e = (*e).wrapping_add(off[c & 1] as u16);
                }
            }
        }
    });
    Ok(())
}

unsafe fn decode_piece(t: &Table, p: &Plane<'_>, pc: &Piece, cancel: &(dyn Fn() -> bool + Sync)) -> Result<Vec<Seg>, Fail> {
    let b = Bits { data: p.data };
    let limit = p.data.len() as u64 * 8;
    let cols = p.cols as u64;
    let mut segs = Vec::with_capacity((pc.count / cols + 2) as usize);
    let mut pos = pc.pos;
    let mut idx = pc.first;
    let end = pc.first + pc.count;
    let out = p.out;
    while idx < end {
        if cancel() {
            return Err(Fail::Cancelled);
        }
        let row = idx / cols;
        let c0 = idx % cols;
        let c1 = cols.min(c0 + (end - idx));
        let mut s = Seg { row: row as u32, first_col: c0 as u32, cols: (c1 - c0) as u32, last: [0; 2], min: [i64::MAX; 2], max: [i64::MIN; 2], head: [None; 2] };
        let mut acc = [0i64; 2];
        let rowp = unsafe { out.ptr.add(row as usize * out.row_stride) };
        for c in c0..c1 {
            let (n, d) = code(t, &b, pos).ok_or(Fail::Fallback)?;
            pos += n as u64;
            let o = (c & 1) as usize;
            let v = acc[o] + d;
            acc[o] = v;
            if c < 2 {
                s.head[o] = Some(d);
            }
            s.min[o] = s.min[o].min(v);
            s.max[o] = s.max[o].max(v);
            if (c as usize) < out.out_cols {
                unsafe { *rowp.add(c as usize * out.col_stride) = v as u16 };
            }
        }
        if pos > limit {
            return Err(Fail::Fallback); // read past the end of the plane
        }
        s.last = acc;
        segs.push(s);
        idx += c1 - c0;
    }
    Ok(segs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simple sequential reference decoder (same rules as the decoders of the callers).
    fn reference(t: &Table, data: &[u8], seed: i32, rows: usize, cols: usize) -> Option<Vec<u16>> {
        let b = Bits { data };
        let mut pos = 0u64;
        let mut out = vec![0u16; rows * cols];
        let mut starts = [[seed as i64; 2]; 2];
        for r in 0..rows {
            let mut acc = [0i64; 2];
            for c in 0..cols {
                let (n, d) = code(t, &b, pos)?;
                pos += n as u64;
                let o = c & 1;
                let prev = if c < 2 { starts[r & 1][o] } else { acc[o] };
                let v = prev + d;
                acc[o] = v;
                if c < 2 {
                    starts[r & 1][o] = v;
                }
                if !(0..=65535).contains(&v) {
                    return None;
                }
                out[r * cols + c] = v as u16;
            }
        }
        (pos <= data.len() as u64 * 8).then_some(out)
    }

    /// JPEG-like table: symbol s (difference bits) with a canonical code.
    fn table() -> (Table, Vec<(u8, u8)>) {
        // lengths of symbols 0..=12
        // (not complete: some 8-bit patterns are no code)
        let lens = [2u8, 2, 3, 3, 4, 5, 6, 7, 8, 8, 8, 8, 8];
        let mut code = 0u32;
        let mut last = 0u8;
        let mut pairs = Vec::new();
        let mut order: Vec<usize> = (0..lens.len()).collect();
        order.sort_by_key(|&i| lens[i]);
        let mut codes = vec![(0u8, 0u8); lens.len()];
        for i in order {
            code <<= lens[i] - last;
            last = lens[i];
            codes[i] = (lens[i], (code << (8 - lens[i])) as u8);
            code += 1;
        }
        pairs.extend(codes);
        (Table::from_true_pairs(&pairs).unwrap(), pairs)
    }

    /// Encode values with the table (inverse of the decoder).
    fn encode(pairs: &[(u8, u8)], values: &[i32], seed: i32, rows: usize, cols: usize) -> Vec<u8> {
        let mut bits: Vec<bool> = Vec::new();
        let mut starts = [[seed; 2]; 2];
        for r in 0..rows {
            let mut acc = [0i32; 2];
            for c in 0..cols {
                let o = c & 1;
                let prev = if c < 2 { starts[r & 1][o] } else { acc[o] };
                let v = values[r * cols + c];
                let d = v - prev;
                acc[o] = v;
                if c < 2 {
                    starts[r & 1][o] = v;
                }
                let nb = if d == 0 { 0 } else { 32 - d.unsigned_abs().leading_zeros() };
                let (len, code) = pairs[nb as usize];
                for i in 0..len {
                    bits.push(code >> (7 - i) & 1 == 1);
                }
                let raw = if d < 0 { (d + (1 << nb) - 1) as u32 } else { d as u32 };
                for i in (0..nb).rev() {
                    bits.push(raw >> i & 1 == 1);
                }
            }
        }
        let mut out = vec![0u8; bits.len().div_ceil(8) + 16];
        for (i, &bit) in bits.iter().enumerate() {
            if bit {
                out[i / 8] |= 0x80 >> (i % 8);
            }
        }
        out
    }

    fn noise(rows: usize, cols: usize, seed: u64, amp: i32) -> Vec<i32> {
        let mut x = seed;
        (0..rows * cols)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let base = 2000 + ((i % cols) as i32 / 8) % 1500;
                (base + (x % (2 * amp as u64 + 1)) as i32 - amp).clamp(0, 4095)
            })
            .collect()
    }

    fn run(data: &[u8], seed: i32, rows: usize, cols: usize, out_cols: usize) -> Result<Vec<u16>, Fail> {
        let (t, _) = table();
        let mut out = vec![0u16; rows * out_cols];
        let plane = Plane { data, seed, rows, cols, out: Output { ptr: out.as_mut_ptr(), row_stride: out_cols, col_stride: 1, out_cols } };
        with_threads(4, || unsafe { decode_true_planes(&t, &[plane], &|| false) })?;
        Ok(out)
    }

    #[test]
    fn matches_sequential() {
        let (t, pairs) = table();
        for (rows, cols, amp) in [(640, 977, 40), (512, 1024, 3), (700, 800, 2000), (300, 2000, 0)] {
            let v = noise(rows, cols, rows as u64 * 31 + cols as u64, amp);
            let data = encode(&pairs, &v, 1800, rows, cols);
            let want = reference(&t, &data, 1800, rows, cols).unwrap();
            assert_eq!(want.iter().map(|&x| x as i32).collect::<Vec<_>>(), v);
            let got = run(&data, 1800, rows, cols, cols).unwrap();
            assert!(got == want, "{rows}×{cols} amp {amp}");
            // fewer stored columns than decoded
            let got = run(&data, 1800, rows, cols, cols - 7).unwrap();
            for r in 0..rows {
                assert_eq!(&got[r * (cols - 7)..(r + 1) * (cols - 7)], &want[r * cols..r * cols + cols - 7]);
            }
        }
    }

    #[test]
    fn damaged_streams_fall_back() {
        let (_, pairs) = table();
        let (rows, cols) = (600, 900);
        let v = noise(rows, cols, 7, 50);
        let data = encode(&pairs, &v, 1000, rows, cols);
        // cut short at many places: never a result that differs from the sequential decoder, never a panic
        for cut in [0, 1, 9, data.len() / 3, data.len() / 2, data.len() - 40] {
            let short = &data[..cut];
            assert_eq!(run(short, 1000, rows, cols, cols), Err(Fail::Fallback), "cut {cut}");
        }
        // garbage in the middle: either the result agrees with the sequential decoder or it falls back
        let mut x = 12345u64;
        for trial in 0..40 {
            let mut d = data.clone();
            let at = (trial * 7919) % (d.len() - 64);
            for b in &mut d[at..at + 1 + trial % 50] {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            let (t, _) = table();
            let want = reference(&t, &d, 1000, rows, cols);
            match run(&d, 1000, rows, cols, cols) {
                Ok(got) => assert_eq!(Some(got), want, "trial {trial}"),
                Err(e) => assert_eq!(e, Fail::Fallback),
            }
        }
        // random bytes, all zero, all ones
        for fill in [0x00u8, 0xff, 0x5a] {
            let d = vec![fill; data.len()];
            let (t, _) = table();
            let want = reference(&t, &d, 1000, rows, cols);
            match run(&d, 1000, rows, cols, cols) {
                Ok(got) => assert_eq!(Some(got), want),
                Err(e) => assert_eq!(e, Fail::Fallback),
            }
        }
    }

    #[test]
    fn running_bytes_match_sequential() {
        let (t, pairs) = table();
        // a stream of differences: encode as one row of `n` values with the TRUE predictor is not the same scheme,
        // so encode the differences directly
        let n = 1_500_000usize;
        let mut x = 99u64;
        let diffs: Vec<i32> = (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x % 401) as i32 - 200
            })
            .collect();
        let mut bits: Vec<bool> = Vec::new();
        for &d in &diffs {
            let nb = if d == 0 { 0 } else { 32 - d.unsigned_abs().leading_zeros() };
            let (len, code) = pairs[nb as usize];
            for i in 0..len {
                bits.push(code >> (7 - i) & 1 == 1);
            }
            let raw = if d < 0 { (d + (1 << nb) - 1) as u32 } else { d as u32 };
            for i in (0..nb).rev() {
                bits.push(raw >> i & 1 == 1);
            }
        }
        let mut data = vec![0u8; bits.len().div_ceil(8)];
        for (i, &bit) in bits.iter().enumerate() {
            if bit {
                data[i / 8] |= 0x80 >> (i % 8);
            }
        }
        let seed = 77i32;
        let mut acc = seed;
        let want: Vec<u8> = diffs
            .iter()
            .map(|&d| {
                acc = acc.wrapping_add(d);
                acc as u8
            })
            .collect();
        let mut got = vec![0u8; n];
        with_threads(4, || decode_running_u8(&t, &data, seed, &mut got, &|| false)).unwrap();
        assert!(got == want);
        // too short
        let mut got = vec![0u8; n];
        assert_eq!(with_threads(4, || decode_running_u8(&t, &data[..data.len() / 2], seed, &mut got, &|| false)), Err(Fail::Fallback));
    }

    #[test]
    fn cancel_stops() {
        let (t, pairs) = table();
        let (rows, cols) = (600, 900);
        let v = noise(rows, cols, 3, 50);
        let data = encode(&pairs, &v, 1000, rows, cols);
        let mut out = vec![0u16; rows * cols];
        let plane = Plane { data: &data, seed: 1000, rows, cols, out: Output { ptr: out.as_mut_ptr(), row_stride: cols, col_stride: 1, out_cols: cols } };
        assert_eq!(with_threads(4, || unsafe { decode_true_planes(&t, &[plane], &|| true) }), Err(Fail::Cancelled));
    }
}
