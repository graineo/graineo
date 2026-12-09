//! TRUE planes decoded in many pieces: interleaved lanes per thread (instruction-level parallelism) and several
//! groups of lanes per plane on the decoding pool (thread-level parallelism).
//!
//! Decoding one prefix code is a chain of dependent steps (bit position → load → table → next bit position); a
//! single stream leaves most of a core's execution units idle. Each plane is therefore cut into `groups × LANES`
//! pieces at arbitrary bit positions; one loop advances the [`LANES`] pieces of a group at once, so their chains
//! overlap (the idea of interleaved streams of Huff0/FSE, Collet 2013–2015, here without entry points in the file):
//!
//! 1. **Scan** (speculative): every piece decodes from its cut, recording the bit positions of its first
//!    [`SYNC_CODES`] codes and counting codes up to the next cut. A prefix code read from a wrong position falls
//!    back into step with the true code boundaries after a few codes (Klein & Wiseman 2003, "Parallel Huffman
//!    decoding with applications to JPEG files"). Walking from the exact end of one piece into the recorded
//!    positions of the next gives the exact start (bit position and code index) of every piece.
//! 2. **Decode**: all pieces decode exactly from their starts and store the differences in the output.
//! 3. **Sum**: the TRUE predictor turns the differences into values: columns 0/1 as one short chain over the rows,
//!    then every row on its own.
//!
//! The result equals the sequential decoder. Used for the Merrill planes by graineo's own reader (`x3f`) and by the
//! loader of x3fuse-core ([`decode_planes`]). Anything unusual (codes outside the table, differences beyond 15
//! bits, values outside 16 bits, too short streams, no resynchronisation) returns `None`, and the caller takes the
//! older decoders with their damage reports.

use rayon::prelude::*;

use crate::{Output, Plane};

/// Interleaved pieces per group (one thread).
pub const LANES: usize = 4;
/// Code starts recorded per piece for resynchronisation.
const SYNC_CODES: usize = 2048;
/// Smallest group (codes); smaller ones are not worth the scan.
const MIN_CODES: usize = 1 << 16;
/// Threads from which this decoder is used: with fewer, one plane per thread decoded straight is as fast.
pub const MIN_THREADS: usize = 4;

/// Lookup over the next 8 bits: `len | nb << 8 | total << 16`; `len == 0` marks a pattern that is no code (it then
/// consumes 1 bit, as the sequential reader does).
pub struct Lut([u32; 256], Box<[u32]>);

/// Bits of the wide lookup that resolves a whole code (prefix code and difference bits) in one step.
const WIDE: u32 = 13;
/// Marks a wide entry that holds the whole code: `total | RESOLVED | diff << 16`.
const RESOLVED: u32 = 1 << 8;

impl Lut {
    /// From the table entry of every 8-bit prefix `b`: `slot(b)` = (code length, number of difference bits), length 0
    /// = no code.
    pub fn from_slots(slot: impl Fn(u8) -> (u8, u8)) -> Self {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let (len, nb) = slot(i as u8);
            let total = len.max(1) as u32 + nb as u32;
            *e = len as u32 | (nb as u32) << 8 | total << 16;
        }
        // wide lookup: wherever code and difference bits fit in the next WIDE bits, the entry holds the number of
        // bits used and the difference itself (one load per code instead of load + bit extraction); other entries
        // are 0 and send the decoder to the narrow lookup
        let wide = (0..1u64 << WIDE)
            .map(|i| {
                let w = i << (64 - WIDE);
                let e = t[(w >> 56) as usize];
                let (len, nb) = (e & 0xff, (e >> 8) & 0xff);
                if len == 0 || len + nb > WIDE {
                    return 0;
                }
                let (total, d, _) = narrow(&t, w);
                total as u32 | RESOLVED | (d as i16 as u16 as u32) << 16
            })
            .collect();
        Self(t, wide)
    }
}

struct Bits<'a> {
    data: &'a [u8],
}

impl Bits<'_> {
    /// 64 bits from bit `pos` (at least 57 valid); zero bits past the end.
    #[inline(always)]
    fn window(&self, pos: u64) -> u64 {
        let byte = (pos >> 3) as usize;
        let w = if byte + 8 <= self.data.len() {
            u64::from_be_bytes(self.data[byte..byte + 8].try_into().unwrap())
        } else {
            let mut buf = [0u8; 8];
            let rest = self.data.get(byte..).unwrap_or(&[]);
            buf[..rest.len()].copy_from_slice(rest);
            u64::from_be_bytes(buf)
        };
        w << (pos & 7)
    }
}

/// Bits used by the code at `w` (speculative scan: no difference needed).
#[inline(always)]
fn step(lut: &Lut, w: u64) -> u64 {
    (lut.0[(w >> 56) as usize] >> 16) as u64
}

/// Code at `w`: (bits used, difference, entry valid).
#[inline(always)]
fn code(lut: &Lut, w: u64) -> (u64, i32, bool) {
    // SAFETY: the index has WIDE bits and the wide lookup 1 << WIDE entries
    let e = unsafe { *lut.1.get_unchecked((w >> (64 - WIDE)) as usize) };
    if e & RESOLVED != 0 {
        return ((e & 0xff) as u64, (e >> 16) as u16 as i16 as i32, true);
    }
    narrow(&lut.0, w)
}

/// Code at `w` from the 8-bit lookup: (bits used, difference, entry valid).
#[inline(always)]
fn narrow(t: &[u32; 256], w: u64) -> (u64, i32, bool) {
    let e = t[(w >> 56) as usize];
    let len = e & 0xff;
    let nb = (e >> 8) & 0xff;
    let total = (e >> 16) as u64;
    // difference bits behind the code; `nb == 0` gives 0 (shift by 64 avoided by the double shift)
    let m = ((1u32 << nb) - 1) as i32;
    let raw = (((w << len) >> 1) >> (63 - nb)) as i32 & m;
    // leading 0 = negative difference: raw − (2^nb − 1); written without a branch (the sign is random, a branch
    // would be mispredicted half of the time); nb = 0 gives 0 − 0
    let diff = raw - (m & -((2 * raw <= m) as i32));
    (total, diff, len != 0)
}

/// Speculative scan of one group of pieces `[cut[k], cut[k + 1])`, interleaved: recorded first code starts, number
/// of codes up to the end, end position (exact once the piece is in step).
fn scan_group(lut: &Lut, b: &Bits<'_>, cut: [u64; LANES + 1]) -> [(Vec<u64>, usize, u64); LANES] {
    let mut rec: [Vec<u64>; LANES] = std::array::from_fn(|_| Vec::with_capacity(SYNC_CODES));
    let mut pos: [u64; LANES] = std::array::from_fn(|k| cut[k]);
    let end: [u64; LANES] = std::array::from_fn(|k| cut[k + 1]);
    let mut cnt = [0usize; LANES];
    for k in 0..LANES {
        while rec[k].len() < SYNC_CODES && pos[k] < end[k] {
            rec[k].push(pos[k]);
            pos[k] += step(lut, b.window(pos[k]));
            cnt[k] += 1;
        }
    }
    while (0..LANES).all(|k| pos[k] < end[k]) {
        for k in 0..LANES {
            pos[k] += step(lut, b.window(pos[k]));
            cnt[k] += 1;
        }
    }
    for k in 0..LANES {
        while pos[k] < end[k] {
            pos[k] += step(lut, b.window(pos[k]));
            cnt[k] += 1;
        }
    }
    let mut rec = rec.into_iter();
    std::array::from_fn(|k| (rec.next().unwrap(), cnt[k], pos[k]))
}

/// Exact start of every piece (bit position, first code index) from the scans, walking from the exact end of each
/// piece into the recorded code starts of the next.
fn walk(lut: &Lut, b: &Bits<'_>, scans: &[(Vec<u64>, usize, u64)], needed: usize) -> Option<Vec<(u64, usize)>> {
    let mut out = vec![(0u64, 0usize); scans.len()];
    // piece 0 starts at the stream start and is exact
    let (mut x, mut i) = (scans[0].2, scans[0].1);
    for (k, (r, cnt, end)) in scans.iter().enumerate().skip(1) {
        let mut j = r.partition_point(|&p| p < x);
        let mut extra = 0usize;
        let mut y = x;
        while j < r.len() && r[j] != y {
            if r[j] < y {
                j += 1;
                continue;
            }
            y += step(lut, b.window(y));
            extra += 1;
        }
        // no resynchronisation within the recorded codes, or the plane is complete before this piece (the count
        // of the last piece may include padding bits behind the last code: not needed)
        if j >= r.len() || i > needed {
            return None;
        }
        out[k] = (x, i);
        i += extra + (cnt - j);
        x = *end;
    }
    Some(out)
}

/// Exact decode of one group of pieces (interleaved) into `out` = codes `first[0] .. first[LANES]`, differences as
/// i16; returns the end position of every piece and whether every code was valid with a difference within 15 bits.
fn decode_group(lut: &Lut, b: &Bits<'_>, start: [u64; LANES], first: [usize; LANES + 1], out: &mut [u16]) -> ([u64; LANES], bool) {
    let base = first[0];
    let mut pos = start;
    let mut idx: [usize; LANES] = std::array::from_fn(|k| first[k] - base);
    let lim: [usize; LANES] = std::array::from_fn(|k| first[k + 1] - base);
    assert!(lim[LANES - 1] <= out.len());
    let mut good = true;
    let min = (0..LANES).map(|k| lim[k] - idx[k]).min().unwrap();
    for _ in 0..min {
        for k in 0..LANES {
            let (n, d, ok) = code(lut, b.window(pos[k]));
            pos[k] += n;
            good &= ok & (d == d as i16 as i32);
            // SAFETY: idx[k] < lim[k] <= lim[LANES - 1] <= out.len() (asserted above)
            unsafe { *out.get_unchecked_mut(idx[k]) = d as i16 as u16 };
            idx[k] += 1;
        }
    }
    for k in 0..LANES {
        while idx[k] < lim[k] {
            let (n, d, ok) = code(lut, b.window(pos[k]));
            pos[k] += n;
            good &= ok & (d == d as i16 as i32);
            out[idx[k]] = d as i16 as u16;
            idx[k] += 1;
        }
    }
    (pos, good)
}

/// Decodes one plane into `out` (`rows × cols`) with `groups` groups of [`LANES`] interleaved pieces; the groups
/// run in parallel on the current rayon pool. `None`: take the older decoders.
pub fn decode_plane(lut: &Lut, data: &[u8], seed: i32, rows: usize, cols: usize, out: &mut [u16], groups: usize) -> Option<()> {
    let needed = rows * cols;
    let groups = groups.clamp(1, 64);
    if cols < 2 || needed < MIN_CODES * groups || out.len() != needed {
        return None;
    }
    let b = Bits { data };
    let bits = data.len() as u64 * 8;
    let n = groups * LANES;
    let cut = |k: usize| bits * k as u64 / n as u64;
    // 1. scan, then exact starts
    let scans: Vec<(Vec<u64>, usize, u64)> =
        (0..groups).into_par_iter().flat_map_iter(|g| scan_group(lut, &b, std::array::from_fn(|k| cut(g * LANES + k)))).collect();
    let st = walk(lut, &b, &scans, needed)?;
    drop(scans);
    let mut first: Vec<usize> = st.iter().map(|s| s.1).collect();
    first.push(needed);
    if first.windows(2).any(|w| w[0] > w[1]) {
        return None;
    }
    // 2. exact decode, every group into its own part of `out`
    let mut parts = Vec::with_capacity(groups);
    let mut rest = &mut out[..];
    for g in 0..groups {
        let (a, r) = std::mem::take(&mut rest).split_at_mut(first[(g + 1) * LANES] - first[g * LANES]);
        parts.push((g, a));
        rest = r;
    }
    let ends: Vec<([u64; LANES], bool)> = parts
        .into_par_iter()
        .map(|(g, part)| {
            let start = std::array::from_fn(|k| st[g * LANES + k].0);
            let f = std::array::from_fn(|k| first[g * LANES + k]);
            decode_group(lut, &b, start, f, part)
        })
        .collect();
    // every piece valid, ending exactly where the next begins, the last one inside the data
    let end_pos: Vec<u64> = ends.iter().flat_map(|e| e.0).collect();
    if ends.iter().any(|e| !e.1) || (0..n - 1).any(|k| end_pos[k] != st[k + 1].0) || end_pos[n - 1] > bits {
        return None;
    }
    // 3. predictor: same row/column parity; columns 0/1 from the start of the row two above
    let mut row_start = [[seed; 2]; 2];
    let mut oob = false;
    for (r, row) in out.chunks_exact_mut(cols).enumerate() {
        let rs = &mut row_start[r & 1];
        for c in 0..2 {
            let v = rs[c] + row[c] as i16 as i32;
            rs[c] = v;
            oob |= !(0..=0xffff).contains(&v);
            row[c] = v as u16;
        }
    }
    let band = rows.div_ceil(groups * 4).max(1) * cols;
    oob |= out
        .par_chunks_mut(band)
        .map(|chunk| {
            let mut oob = false;
            for row in chunk.chunks_exact_mut(cols) {
                let mut acc = [row[0] as i32, row[1] as i32];
                let mut c = 2;
                while c + 1 < cols {
                    acc[0] += row[c] as i16 as i32;
                    acc[1] += row[c + 1] as i16 as i32;
                    oob |= ((acc[0] | acc[1]) as u32) > 0xffff;
                    row[c] = acc[0] as u16;
                    row[c + 1] = acc[1] as u16;
                    c += 2;
                }
                if c < cols {
                    acc[0] += row[c] as i16 as i32;
                    oob |= (acc[0] as u32) > 0xffff;
                    row[c] = acc[0] as u16;
                }
            }
            oob
        })
        .reduce(|| false, |a, b| a | b);
    (!oob).then_some(())
}

/// Decodes several planes with [`decode_plane`] (all of them in parallel on the current rayon pool, `groups` groups
/// each) into their [`Output`]s; `None` (nothing useful written) when any plane needs the other decoders.
///
/// # Safety
/// As [`crate::decode_true_planes`]: every `Output` valid for writes of all elements `row < rows`, `col < out_cols`;
/// the outputs of different planes do not overlap.
pub unsafe fn decode_planes(lut: &Lut, planes: &[Plane<'_>], groups: usize) -> Option<()> {
    let decoded: Vec<Option<Vec<u16>>> = planes
        .par_iter()
        .map(|p| {
            let mut v = vec![0u16; p.rows * p.cols];
            decode_plane(lut, p.data, p.seed, p.rows, p.cols, &mut v, groups).map(|_| v)
        })
        .collect();
    if decoded.iter().any(Option::is_none) {
        return None;
    }
    for (p, v) in planes.iter().zip(&decoded) {
        let v = v.as_ref()?;
        let out: Output = p.out;
        let cols = p.cols;
        v.par_chunks(cols).enumerate().for_each(|(row, src)| {
            // SAFETY: row < rows and every column < out_cols, valid by the caller's contract
            unsafe { store_row(&out, row, &src[..out.out_cols.min(cols)]) };
        });
    }
    Some(())
}

/// Writes `values` as the first columns of row `row` of `out`.
///
/// # Safety
/// `out` valid for writes of row `row`, columns `0 .. values.len()`.
unsafe fn store_row(out: &Output, row: usize, values: &[u16]) {
    let base = out.ptr.wrapping_add(row * out.row_stride);
    for (col, &value) in values.iter().enumerate() {
        unsafe { *base.add(col * out.col_stride) = value };
    }
}

/// Switched off (`GRAINEO_X3F_LANES=0`, for comparisons)?
pub fn disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("GRAINEO_X3F_LANES").is_ok_and(|v| v == "0"))
}
