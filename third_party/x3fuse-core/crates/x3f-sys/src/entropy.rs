//! M5b: native Rust TRUE entropy decoder.
//!
//! Opt-in via `X3F_RUST_DECODE=1`. The C dispatch in `src/x3f_io.c`'s
//! `true_decode` checks the env var and calls [`x3f_rust_true_decode`]
//! here instead of the per-color C loop. The C side still owns:
//!   - reading the file bytes into `ID->data`
//!   - reading the Huffman table header
//!   - building the Huffman tree (`populate_true_huffman_tree`)
//!   - allocating the `TRU->x3rgb16` and `Q->top16` output buffers
//!   - computing `TRU->plane_address[]` and the per-plane geometry
//!
//! All this Rust code does is the per-color decode loop: walk the prebuilt
//! Huffman tree to read a symbol-length, read that many magnitude bits,
//! sign-extend, accumulate horizontally, and write into the output buffer.
//! It is exact integer math — Tier-3 must show byte-equality between the
//! C and Rust paths.
//!
//! Symbol export: `#[no_mangle] extern "C"` like quattro.rs. A `#[used]`
//! static anchors the symbol so cross-crate DCE does not strip it before
//! the legacy C library's call site is linked.

use std::os::raw::c_void;

// ---------------------------------------------------------------------------
// Mirrored C structs from x3f_io.h. Layout-asserted by the test below; if
// the headers change we want a hard build break, not silent mis-decoding.
// ---------------------------------------------------------------------------

#[repr(C)]
struct Area16 {
    data: *mut u16,
    buf: *mut c_void,
    rows: u32,
    columns: u32,
    channels: u32,
    row_stride: u32,
}

#[repr(C)]
struct HuffNode {
    branch: [*mut HuffNode; 2],
    leaf: u32,
}

#[repr(C)]
pub(crate) struct HuffTree {
    free_node_index: u32,
    nodes: *mut HuffNode,
}

#[repr(C)]
struct TrueHuffmanElement {
    code_size: u8,
    code: u8,
}

#[repr(C)]
struct TrueHuffmanTable {
    size: u32,
    element: *mut TrueHuffmanElement,
}

#[repr(C)]
struct Table32 {
    size: u32,
    element: *mut u32,
}

#[repr(C)]
struct Table16 {
    size: u32,
    element: *mut u16,
}

#[repr(C)]
struct Area8 {
    data: *mut u8,
    buf: *mut c_void,
    rows: u32,
    columns: u32,
    channels: u32,
    row_stride: u32,
}

#[repr(C)]
struct Huffman {
    mapping: Table16,
    table: Table32,
    tree: HuffTree,
    row_offsets: Table32,
    rgb8: Area8,
    x3rgb16: Area16,
}

const TRUE_PLANES: usize = 3;

#[repr(C)]
struct True {
    seed: [u16; TRUE_PLANES],
    unknown: u16,
    table: TrueHuffmanTable,
    plane_size: Table32,
    plane_address: [*mut u8; TRUE_PLANES],
    tree: HuffTree,
    x3rgb16: Area16,
}

#[repr(C)]
struct QuattroPlane {
    columns: u16,
    rows: u16,
}

#[repr(C)]
struct Quattro {
    plane: [QuattroPlane; TRUE_PLANES],
    unknown: u32,
    quattro_layout: i32, // C `bool_t` is `int`
    top16: Area16,
}

#[repr(C)]
pub(crate) struct ImageData {
    type_: u32,
    format: u32,
    type_format: u32,
    columns: u32,
    rows: u32,
    row_stride: u32,
    huffman: *mut Huffman,
    tru: *mut True,
    quattro: *mut Quattro,
    data: *mut c_void,
    data_size: u32,
}

// Format constants from x3f_io.h.
const X3F_IMAGE_RAW_QUATTRO: u32 = 0x0001_0023;
const X3F_IMAGE_RAW_SDQ: u32 = 0x0001_0025;
const X3F_IMAGE_RAW_SDQH: u32 = 0x0001_0027;

#[inline]
fn is_quattro_format(t: u32) -> bool {
    matches!(
        t,
        X3F_IMAGE_RAW_QUATTRO | X3F_IMAGE_RAW_SDQ | X3F_IMAGE_RAW_SDQH
    )
}

use crate::control::{Control, Error, Result};

pub(crate) struct BitReader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit: 0 }
    }
    #[inline]
    pub(crate) fn get_bit(&mut self) -> Result<u8> {
        let byte = *self
            .bytes
            .get(self.bit / 8)
            .ok_or(Error::InvalidData("truncated entropy stream"))?;
        let result = (byte >> (7 - self.bit % 8)) & 1;
        self.bit += 1;
        Ok(result)
    }
}

#[inline]
unsafe fn read_leaf(br: &mut BitReader<'_>, tree: *const HuffTree) -> Result<u32> {
    if tree.is_null() {
        return Err(Error::InvalidData("missing Huffman tree"));
    }
    let tree = unsafe { &*tree };
    if tree.nodes.is_null() || tree.free_node_index == 0 {
        return Err(Error::InvalidData("empty Huffman tree"));
    }
    let start = tree.nodes as usize;
    let bytes = tree.free_node_index as usize * std::mem::size_of::<HuffNode>();
    let mut node = tree.nodes;
    for _ in 0..=27 {
        let offset = (node as usize)
            .checked_sub(start)
            .ok_or(Error::InvalidData("Huffman node outside tree"))?;
        if offset >= bytes || offset % std::mem::size_of::<HuffNode>() != 0 {
            return Err(Error::InvalidData("Huffman node outside tree"));
        }
        let value = unsafe { &*node };
        if value.branch[0].is_null() && value.branch[1].is_null() {
            if value.leaf == u32::MAX {
                return Err(Error::InvalidData("undefined Huffman code"));
            }
            return Ok(value.leaf);
        }
        node = value.branch[br.get_bit()? as usize];
        if node.is_null() {
            return Err(Error::InvalidData("invalid Huffman code"));
        }
    }
    Err(Error::InvalidData("Huffman tree exceeds maximum depth"))
}

#[inline]
pub(crate) unsafe fn true_diff(br: &mut BitReader<'_>, tree: *const HuffTree) -> Result<i32> {
    let bits = unsafe { read_leaf(br, tree) }?;
    if bits > 31 {
        return Err(Error::InvalidData("TRUE difference exceeds 31 bits"));
    }
    if bits == 0 {
        return Ok(0);
    }
    let first = br.get_bit()?;
    let mut difference = first as i64;
    for _ in 1..bits {
        difference = (difference << 1) | br.get_bit()? as i64;
    }
    if first == 0 {
        difference -= (1i64 << bits) - 1;
    }
    Ok(difference as i32)
}

/// graineo addition: table-driven decoding of the TRUE Huffman code instead of
/// bit-by-bit tree descent (≈ 3× faster, bit-identical result). See MODIFICATIONS.md.
struct FastTrue {
    /// per prefix of length `max_len`: (code length, leaf value); length 0 = invalid code
    table: Vec<(u8, u8)>,
    max_len: u32,
}

impl FastTrue {
    unsafe fn build(tree: *const HuffTree) -> Option<Self> {
        if tree.is_null() {
            return None;
        }
        let tree = unsafe { &*tree };
        if tree.nodes.is_null() || tree.free_node_index == 0 {
            return None;
        }
        let start = tree.nodes as usize;
        let count = tree.free_node_index as usize;
        let size = std::mem::size_of::<HuffNode>();
        let valid = |node: *const HuffNode| {
            let o = (node as usize).wrapping_sub(start);
            !node.is_null() && o % size == 0 && o / size < count
        };
        // Collect codes (depth-first search)
        let mut codes: Vec<(u32, u32, u32)> = Vec::new();
        let mut stack: Vec<(*const HuffNode, u32, u32)> = vec![(tree.nodes, 0, 0)];
        while let Some((node, code, len)) = stack.pop() {
            if !valid(node) || len > 16 {
                return None;
            }
            let v = unsafe { &*node };
            if v.branch[0].is_null() && v.branch[1].is_null() {
                if v.leaf == u32::MAX || v.leaf > 31 || len == 0 {
                    continue;
                }
                codes.push((code, len, v.leaf));
            } else {
                for b in 0..2u32 {
                    let child = v.branch[b as usize];
                    if !child.is_null() {
                        stack.push((child, (code << 1) | b, len + 1));
                    }
                }
            }
        }
        let max_len = codes.iter().map(|c| c.1).max()?;
        let mut table = vec![(0u8, 0u8); 1 << max_len];
        for (code, len, leaf) in codes {
            let first = (code << (max_len - len)) as usize;
            for e in &mut table[first..first + (1 << (max_len - len))] {
                *e = (len as u8, leaf as u8);
            }
        }
        Some(Self { table, max_len })
    }
}

/// Bit reader with 64-bit lookahead (big-endian like the data stream).
struct FastBits<'a> {
    bytes: &'a [u8],
    pos: usize,
    total: usize,
}

impl<'a> FastBits<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0, total: bytes.len() * 8 }
    }
    /// The next `n` bits (n ≤ 56) without consuming them; zeros past the end.
    #[inline(always)]
    fn peek(&self, n: u32) -> u64 {
        let byte = self.pos >> 3;
        let w = if byte + 8 <= self.bytes.len() {
            u64::from_be_bytes(self.bytes[byte..byte + 8].try_into().unwrap())
        } else {
            let mut buf = [0u8; 8];
            let rest = self.bytes.get(byte..).unwrap_or(&[]);
            buf[..rest.len()].copy_from_slice(rest);
            u64::from_be_bytes(buf)
        };
        (w << (self.pos & 7)) >> (64 - n)
    }
    #[inline(always)]
    fn take(&mut self, n: u32) -> Result<u64> {
        let v = if n == 0 { 0 } else { self.peek(n) };
        self.pos += n as usize;
        if self.pos > self.total {
            return Err(Error::InvalidData("truncated entropy stream"));
        }
        Ok(v)
    }
}

unsafe fn true_decode_one_color(
    id_ptr: *const ImageData,
    color: usize,
    control: Control<'_>,
) -> Result<()> {
    let id = unsafe { &*id_ptr };
    if id.tru.is_null() || id.data.is_null() {
        return Err(Error::InvalidData("missing TRUE data"));
    }
    let tru = unsafe { &*id.tru };
    if tru.plane_size.size != 3 || tru.plane_size.element.is_null() {
        return Err(Error::InvalidData("missing TRUE plane lengths"));
    }
    let mut rows = id.rows;
    let mut cols = id.columns;
    let mut output = &tru.x3rgb16;
    let mut channel = color;
    if is_quattro_format(id.type_format) {
        if id.quattro.is_null() {
            return Err(Error::InvalidData("missing Quattro planes"));
        }
        let q = unsafe { &*id.quattro };
        rows = q.plane[color].rows as u32;
        cols = q.plane[color].columns as u32;
        if q.quattro_layout != 0 && color == 2 {
            output = &q.top16;
            channel = 0;
        }
    }
    if output.data.is_null()
        || rows != output.rows
        || cols < output.columns
        || channel >= output.channels as usize
        || output.row_stride
            < output
                .columns
                .checked_mul(output.channels)
                .ok_or(Error::Allocation)?
    {
        return Err(Error::InvalidData("invalid TRUE output geometry"));
    }
    let start = (tru.plane_address[color] as usize)
        .checked_sub(id.data as usize)
        .ok_or(Error::InvalidData("TRUE plane outside image"))?;
    let length = unsafe { *tru.plane_size.element.add(color) } as usize;
    if start
        .checked_add(length)
        .map_or(true, |end| end > id.data_size as usize)
    {
        return Err(Error::InvalidData("TRUE plane outside image"));
    }
    let bytes = unsafe { std::slice::from_raw_parts(tru.plane_address[color], length) };
    if let Some(fast) = unsafe { FastTrue::build(&tru.tree) } {
        let mut br = FastBits::new(bytes);
        let mut starts = [[tru.seed[color] as i32; 2]; 2];
        let row_stride = output.row_stride as usize;
        let channels = output.channels as usize;
        let out_cols = output.columns;
        for row in 0..rows {
            control.check()?;
            let parity = (row & 1) as usize;
            let mut acc = [0i32; 2];
            let base = row as usize * row_stride + channel;
            for col in 0..cols {
                let odd = (col & 1) as usize;
                let previous = if col < 2 { starts[parity][odd] } else { acc[odd] };
                let (len, bits) = fast.table[br.peek(fast.max_len) as usize];
                if len == 0 {
                    return Err(Error::InvalidData("invalid Huffman code"));
                }
                br.take(len as u32)?;
                let diff = if bits == 0 {
                    0
                } else {
                    let bits = bits as u32;
                    let raw = br.take(bits)? as i64;
                    if raw >> (bits - 1) == 0 {
                        (raw - ((1i64 << bits) - 1)) as i32
                    } else {
                        raw as i32
                    }
                };
                let value = previous.checked_add(diff).ok_or(Error::InvalidData("TRUE predictor overflow"))?;
                acc[odd] = value;
                if col < 2 {
                    starts[parity][odd] = value;
                }
                if col < out_cols {
                    unsafe { *output.data.add(base + col as usize * channels) = value as u16 };
                }
            }
        }
        return Ok(());
    }
    let mut br = BitReader::new(bytes);
    let mut starts = [[tru.seed[color] as i32; 2]; 2];
    for row in 0..rows {
        control.check()?;
        let parity = (row & 1) as usize;
        let mut acc = [0i32; 2];
        for col in 0..cols {
            if col % 4096 == 0 {
                control.check()?;
            }
            let odd = (col & 1) as usize;
            let previous = if col < 2 {
                starts[parity][odd]
            } else {
                acc[odd]
            };
            let diff = unsafe { true_diff(&mut br, &tru.tree) }?;
            let value = previous
                .checked_add(diff)
                .ok_or(Error::InvalidData("TRUE predictor overflow"))?;
            acc[odd] = value;
            if col < 2 {
                starts[parity][odd] = value;
            }
            if col < output.columns {
                let index = row as usize * output.row_stride as usize
                    + col as usize * output.channels as usize
                    + channel;
                unsafe { *output.data.add(index) = value as u16 };
            }
        }
    }
    Ok(())
}

pub(crate) unsafe fn true_decode(id: *mut ImageData, control: Control<'_>) -> Result<()> {
    control.check()?;
    if id.is_null() {
        return Err(Error::InvalidData("missing TRUE image"));
    }
    #[derive(Clone, Copy)]
    struct SyncId(*const ImageData);
    unsafe impl Send for SyncId {}
    unsafe impl Sync for SyncId {}
    impl SyncId {
        fn get(self) -> *const ImageData {
            self.0
        }
    }
    // graineo: split every plane at resynchronisation points and decode the pieces in parallel (x3f-entropy);
    // anything unusual (damage, values outside 16 bits, cancellation) goes the sequential way below, which
    // gives exactly the old results and errors.
    if unsafe { true_decode_parallel(id, control) } {
        return Ok(());
    }
    let shared = SyncId(id);
    use rayon::prelude::*;
    (0..3usize)
        .into_par_iter()
        .try_for_each(|color| unsafe { true_decode_one_color(shared.get(), color, control) })
}

/// graineo addition: CAMF type 4 (two-dimensional predictor, values packed as 12 bits) with the table decoder of
/// [`FastTrue`] instead of the bit-by-bit tree descent; same values and packing as the loop in `load.rs`. `false`
/// (output to be written again by that loop, which reports the error): no table, invalid code, difference beyond 31
/// bits, predictor overflow or a stream that ends early.
pub(crate) unsafe fn camf_grid_fast(tree: *const HuffTree, data: &[u8], seed: i32, rows: u32, cols: u32, out: &mut [u8]) -> bool {
    let Some(fast) = (unsafe { FastTrue::build(tree) }) else { return false };
    let mut br = FastBits::new(data);
    let size = out.len();
    let mut starts = [[seed; 2]; 2];
    let (mut at, mut odd) = (0usize, false);
    for row in 0..rows {
        let mut acc = [0i32; 2];
        for col in 0..cols {
            let channel = (col & 1) as usize;
            let previous = if col < 2 { starts[(row & 1) as usize][channel] } else { acc[channel] };
            let (len, bits) = fast.table[br.peek(fast.max_len) as usize];
            if len == 0 || bits > 31 || br.take(len as u32).is_err() {
                return false;
            }
            let diff = if bits == 0 {
                0
            } else {
                let bits = bits as u32;
                let Ok(raw) = br.take(bits) else { return false };
                let raw = raw as i64;
                (if raw >> (bits - 1) == 0 { raw - ((1i64 << bits) - 1) } else { raw }) as i32
            };
            let Some(value) = previous.checked_add(diff) else { return false };
            acc[channel] = value;
            if col < 2 {
                starts[(row & 1) as usize][channel] = value;
            }
            if !odd {
                out[at] = ((value >> 4) & 0xff) as u8;
                at += 1;
                if at >= size {
                    return true;
                }
                out[at] = ((value << 4) & 0xf0) as u8;
            } else {
                out[at] |= ((value >> 8) & 0x0f) as u8;
                at += 1;
                if at >= size {
                    return true;
                }
                out[at] = (value & 0xff) as u8;
                at += 1;
                if at >= size {
                    return true;
                }
            }
            odd = !odd;
        }
    }
    true
}

/// CAMF type 5 (single running byte predictor) in parallel pieces (graineo addition, see `x3f-entropy`);
/// `false` when the sequential loop has to run (it then overwrites `out` completely).
pub(crate) unsafe fn camf_running_parallel(tree: *const HuffTree, data: &[u8], seed: i32, out: &mut [u8], control: Control<'_>) -> bool {
    let Some(fast) = (unsafe { FastTrue::build(tree) }) else { return false };
    let Some(table) = x3f_entropy::Table::new(fast.table, fast.max_len) else { return false };
    x3f_entropy::decode_running_u8(&table, data, seed, out, &|| control.check().is_err()).is_ok()
}

/// Parallel decoding of all three TRUE planes (graineo addition, see `x3f-entropy`). Same geometry checks as
/// [`true_decode_one_color`]; returns `false` (nothing decided) whenever the sequential path has to run.
unsafe fn true_decode_parallel(id_ptr: *mut ImageData, control: Control<'_>) -> bool {
    let id = unsafe { &*id_ptr };
    if id.tru.is_null() || id.data.is_null() {
        return false;
    }
    let tru = unsafe { &*id.tru };
    if tru.plane_size.size != 3 || tru.plane_size.element.is_null() {
        return false;
    }
    let Some(fast) = (unsafe { FastTrue::build(&tru.tree) }) else { return false };
    // lookup of the lanes decoder (prefix codes of at most 8 bits), see below
    let lut = (fast.max_len <= 8).then(|| {
        let shift = 8 - fast.max_len;
        x3f_entropy::lanes::Lut::from_slots(|b| fast.table[usize::from(b) >> shift])
    });
    let Some(table) = x3f_entropy::Table::new(fast.table, fast.max_len) else { return false };
    let mut planes = Vec::with_capacity(3);
    for color in 0..3usize {
        let mut rows = id.rows;
        let mut cols = id.columns;
        let mut output = &tru.x3rgb16;
        let mut channel = color;
        if is_quattro_format(id.type_format) {
            if id.quattro.is_null() {
                return false;
            }
            let q = unsafe { &*id.quattro };
            rows = q.plane[color].rows as u32;
            cols = q.plane[color].columns as u32;
            if q.quattro_layout != 0 && color == 2 {
                output = &q.top16;
                channel = 0;
            }
        }
        let Some(min_stride) = output.columns.checked_mul(output.channels) else { return false };
        if output.data.is_null() || rows != output.rows || cols < output.columns || channel >= output.channels as usize || output.row_stride < min_stride {
            return false;
        }
        let Some(start) = (tru.plane_address[color] as usize).checked_sub(id.data as usize) else { return false };
        let length = unsafe { *tru.plane_size.element.add(color) } as usize;
        if start.checked_add(length).map_or(true, |end| end > id.data_size as usize) {
            return false;
        }
        planes.push(x3f_entropy::Plane {
            data: unsafe { std::slice::from_raw_parts(tru.plane_address[color], length) },
            seed: tru.seed[color] as i32,
            rows: rows as usize,
            cols: cols as usize,
            out: x3f_entropy::Output {
                ptr: unsafe { output.data.add(channel) },
                row_stride: output.row_stride as usize,
                col_stride: output.channels as usize,
                out_cols: output.columns as usize,
            },
        });
    }
    // graineo: planes of the same size (Merrill) first with the interleaved lanes (x3f-entropy::lanes; the split
    // decoder falls back to one thread per plane there); prefix codes of at most 8 bits only
    if let (false, false, false, Some(lut)) = (is_quattro_format(id.type_format), x3f_entropy::lanes::disabled(), x3f_entropy::disabled(), &lut) {
        let n = x3f_entropy::threads();
        if n >= x3f_entropy::lanes::MIN_THREADS {
            // about two groups per thread over the three planes, so the pool stays busy
            let groups = (2 * n).div_ceil(3);
            // SAFETY: as below
            if x3f_entropy::run_limited(|| unsafe { x3f_entropy::lanes::decode_planes(lut, &planes, groups) }).flatten().is_some() {
                return control.check().is_ok();
            }
        }
    }
    // the three outputs are different channels of one area or different areas: they never overlap
    unsafe { x3f_entropy::decode_true_planes(&table, &planes, &|| control.check().is_err()) }.is_ok()
}

#[no_mangle]
pub(crate) unsafe extern "C" fn x3f_rust_true_decode(id: *mut ImageData) {
    let _ = unsafe { true_decode(id, Control::none()) };
}

const X3F_IMAGE_RAW_HUFFMAN_X530: u32 = 0x0003_0005;
const X3F_IMAGE_RAW_HUFFMAN_10BIT: u32 = 0x0003_0006;
const X3F_IMAGE_THUMB_HUFFMAN: u32 = 0x0002_000b;

unsafe fn write_huffman_pixel(
    id: &ImageData,
    huf: &Huffman,
    row: u32,
    col: usize,
    color: usize,
    value: u32,
) -> Result<()> {
    let index = 3 * (row as usize * id.columns as usize + col) + color;
    match id.type_format {
        X3F_IMAGE_RAW_HUFFMAN_X530 | X3F_IMAGE_RAW_HUFFMAN_10BIT => {
            if huf.x3rgb16.data.is_null() {
                return Err(Error::InvalidData("missing Huffman output"));
            }
            unsafe { *huf.x3rgb16.data.add(index) = value as u16 };
        }
        X3F_IMAGE_THUMB_HUFFMAN => {
            if huf.rgb8.data.is_null() {
                return Err(Error::InvalidData("missing Huffman thumbnail output"));
            }
            unsafe { *huf.rgb8.data.add(index) = value as u8 };
        }
        _ => return Err(Error::InvalidData("unsupported Huffman format")),
    }
    Ok(())
}

unsafe fn huffman_decode_row(
    id: &ImageData,
    huf: &Huffman,
    row: u32,
    offset: i32,
    minimum: &mut i32,
    control: Control<'_>,
) -> Result<()> {
    let start = unsafe { *huf.row_offsets.element.add(row as usize) } as usize;
    let end = if row + 1 < id.rows {
        (unsafe { *huf.row_offsets.element.add(row as usize + 1) }) as usize
    } else {
        id.data_size as usize
    };
    if start >= end || end > id.data_size as usize {
        return Err(Error::InvalidData("Huffman row outside image"));
    }
    let bytes = unsafe { std::slice::from_raw_parts(id.data.cast::<u8>().add(start), end - start) };
    let mut br = BitReader::new(bytes);
    let mut acc = [offset as i16; 3];
    for col in 0..id.columns as usize {
        if col % 4096 == 0 {
            control.check()?;
        }
        for (color, value) in acc.iter_mut().enumerate() {
            let diff = unsafe { read_leaf(&mut br, &huf.tree) }? as i32;
            *value = value.wrapping_add(diff as i16);
            *minimum = (*minimum).min(*value as i32);
            unsafe {
                write_huffman_pixel(id, huf, row, col, color, (*value as i32).max(0) as u32)
            }?;
        }
    }
    Ok(())
}

/// All rows of a Huffman image in parallel; the smallest value seen (starting from 0, as the sequential loop), or
/// `None` on any error or when parallel decoding is switched off.
unsafe fn huffman_rows_parallel(id: &ImageData, huf: &Huffman, offset: i32, control: Control<'_>) -> Option<i32> {
    use rayon::prelude::*;
    if x3f_entropy::disabled() || id.rows < 64 {
        return None;
    }
    #[derive(Clone, Copy)]
    struct Shared<'a>(&'a ImageData, &'a Huffman);
    // SAFETY: the rows write disjoint parts of the output; everything else is only read
    unsafe impl Send for Shared<'_> {}
    unsafe impl Sync for Shared<'_> {}
    let s = Shared(id, huf);
    x3f_entropy::run_limited(move || {
        (0..s.0.rows)
            .into_par_iter()
            .map(|row| {
                let s = s;
                let mut m = 0i32;
                unsafe { huffman_decode_row(s.0, s.1, row, offset, &mut m, control) }.map(|()| m)
            })
            .try_reduce(|| 0, |a, b| Ok(a.min(b)))
            .ok()
    })
    .flatten()
}

pub(crate) unsafe fn huffman_decode(
    id: *mut ImageData,
    _bits: i32,
    control: Control<'_>,
) -> Result<()> {
    control.check()?;
    if id.is_null() {
        return Err(Error::InvalidData("missing Huffman image"));
    }
    let id = unsafe { &*id };
    if id.huffman.is_null() || id.data.is_null() {
        return Err(Error::InvalidData("missing Huffman data"));
    }
    let huf = unsafe { &*id.huffman };
    if huf.row_offsets.size != id.rows || huf.row_offsets.element.is_null() {
        return Err(Error::InvalidData("missing Huffman row offsets"));
    }
    let mut minimum = 0i32;
    let mut offset = unsafe { crate::legacy_offset };
    // graineo: every row has its own byte range and starts from the offset, so the rows decode in parallel
    // (limited pool of x3f-entropy). Any error: the sequential loop below repeats the work and reports the error
    // of the first bad row as before.
    if let Some(m) = unsafe { huffman_rows_parallel(id, huf, offset, control) } {
        minimum = m;
        if unsafe { crate::auto_legacy_offset } != 0 && minimum < 0 {
            offset = -minimum;
            if unsafe { huffman_rows_parallel(id, huf, offset, control) }.is_some() {
                return Ok(());
            }
        } else {
            return Ok(());
        }
    }
    let mut minimum = 0i32;
    let mut offset = unsafe { crate::legacy_offset };
    for row in 0..id.rows {
        control.check()?;
        unsafe { huffman_decode_row(id, huf, row, offset, &mut minimum, control) }?;
    }
    if unsafe { crate::auto_legacy_offset } != 0 && minimum < 0 {
        offset = -minimum;
        for row in 0..id.rows {
            control.check()?;
            unsafe { huffman_decode_row(id, huf, row, offset, &mut minimum, control) }?;
        }
    }
    Ok(())
}

pub(crate) unsafe fn simple_decode(
    id: *mut ImageData,
    bits: i32,
    row_stride: i32,
    control: Control<'_>,
) -> Result<()> {
    control.check()?;
    if id.is_null() || row_stride <= 0 || !(8..=10).contains(&bits) {
        return Err(Error::InvalidData("invalid simple decoder dimensions"));
    }
    let id = unsafe { &*id };
    if id.huffman.is_null() || id.data.is_null() {
        return Err(Error::InvalidData("missing simple image data"));
    }
    let huf = unsafe { &*id.huffman };
    let stride = row_stride as usize;
    if id.columns as usize * 4 > stride
        || stride
            .checked_mul(id.rows as usize)
            .map_or(true, |n| n > id.data_size as usize)
    {
        return Err(Error::InvalidData("simple image raster exceeds input"));
    }
    let mask = (1u32 << bits) - 1;
    for row in 0..id.rows {
        control.check()?;
        let mut acc = [0u16; 3];
        for col in 0..id.columns as usize {
            if col % 4096 == 0 {
                control.check()?;
            }
            let address = unsafe { id.data.cast::<u8>().add(row as usize * stride + col * 4) };
            let packed = unsafe { u32::from_le(ptr_read_u32(address)) };
            for (color, value) in acc.iter_mut().enumerate() {
                let index = ((packed >> (color * bits as usize)) & mask) as usize;
                let diff = if huf.mapping.size == 0 {
                    index as u16
                } else {
                    if index >= huf.mapping.size as usize || huf.mapping.element.is_null() {
                        return Err(Error::InvalidData("simple mapping index outside table"));
                    }
                    unsafe { *huf.mapping.element.add(index) }
                };
                *value = value.wrapping_add(diff);
                let positive = if id.type_format == X3F_IMAGE_THUMB_HUFFMAN {
                    (*value as u8 as i8) > 0
                } else {
                    (*value as i16) > 0
                };
                unsafe {
                    write_huffman_pixel(
                        id,
                        huf,
                        row,
                        col,
                        color,
                        if positive { *value as u32 } else { 0 },
                    )
                }?;
            }
        }
    }
    Ok(())
}

unsafe fn ptr_read_u32(pointer: *const u8) -> u32 {
    unsafe { std::ptr::read_unaligned(pointer.cast::<u32>()) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn x3f_rust_huffman_decode(
    id: *mut ImageData,
    bits: std::os::raw::c_int,
) {
    let _ = unsafe { huffman_decode(id, bits, Control::none()) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn x3f_rust_simple_decode(
    id: *mut ImageData,
    bits: std::os::raw::c_int,
    row_stride: std::os::raw::c_int,
) {
    let _ = unsafe { simple_decode(id, bits, row_stride, Control::none()) };
}

#[used]
static _ANCHOR_X3F_RUST_TRUE_DECODE: unsafe extern "C" fn(*mut ImageData) = x3f_rust_true_decode;
#[used]
static _ANCHOR_X3F_RUST_HUFFMAN_DECODE: unsafe extern "C" fn(*mut ImageData, std::os::raw::c_int) =
    x3f_rust_huffman_decode;
#[used]
static _ANCHOR_X3F_RUST_SIMPLE_DECODE: unsafe extern "C" fn(
    *mut ImageData,
    std::os::raw::c_int,
    std::os::raw::c_int,
) = x3f_rust_simple_decode;
#[cfg(test)]
mod tests {
    use super::*;

    /// Layout assertions: the mirrored structs must match the bindgen-
    /// generated FFI structs byte-for-byte. If `x3f_io.h` changes shape,
    /// catch it at test time rather than at first decode of a real file.
    #[test]
    fn struct_layouts_match_bindgen() {
        use std::mem::{align_of, size_of};

        assert_eq!(
            size_of::<Area16>(),
            size_of::<crate::x3f_area16_t>(),
            "Area16"
        );
        assert_eq!(align_of::<Area16>(), align_of::<crate::x3f_area16_t>());

        assert_eq!(size_of::<HuffNode>(), size_of::<crate::x3f_huffnode_s>());
        assert_eq!(align_of::<HuffNode>(), align_of::<crate::x3f_huffnode_s>());

        assert_eq!(size_of::<HuffTree>(), size_of::<crate::x3f_hufftree_t>());

        assert_eq!(
            size_of::<TrueHuffmanElement>(),
            size_of::<crate::x3f_true_huffman_element_t>()
        );
        assert_eq!(
            size_of::<TrueHuffmanTable>(),
            size_of::<crate::x3f_true_huffman_t>()
        );
        assert_eq!(size_of::<Table32>(), size_of::<crate::x3f_table32_t>());

        assert_eq!(size_of::<True>(), size_of::<crate::x3f_true_t>());
        assert_eq!(align_of::<True>(), align_of::<crate::x3f_true_t>());

        assert_eq!(size_of::<Quattro>(), size_of::<crate::x3f_quattro_t>());

        assert_eq!(size_of::<Table16>(), size_of::<crate::x3f_table16_t>());
        assert_eq!(size_of::<Area8>(), size_of::<crate::x3f_area8_t>());
        assert_eq!(size_of::<Huffman>(), size_of::<crate::x3f_huffman_t>());
        assert_eq!(align_of::<Huffman>(), align_of::<crate::x3f_huffman_t>());

        assert_eq!(size_of::<ImageData>(), size_of::<crate::x3f_image_data_t>());
        assert_eq!(
            align_of::<ImageData>(),
            align_of::<crate::x3f_image_data_t>()
        );
    }

    /// Round-trip the bit reader on a known byte sequence. The C reads MSB
    /// first within each byte; this test pins that ordering.
    #[test]
    fn bit_reader_msb_first_within_byte() {
        let bytes: Vec<u8> = vec![0b1010_0110, 0b1100_0011];
        let mut br = BitReader::new(&bytes);
        let mut got = 0u32;
        for _ in 0..16 {
            got = (got << 1) | br.get_bit().unwrap() as u32;
        }
        assert_eq!(got, 0b1010_0110_1100_0011);
        assert!(matches!(br.get_bit(), Err(Error::InvalidData(_))));
    }

    #[test]
    fn malformed_codes_and_cancelled_decode_return_errors() {
        for leaf in [32, u32::MAX] {
            let mut nodes = [HuffNode {
                branch: [std::ptr::null_mut(); 2],
                leaf,
            }];
            let tree = HuffTree {
                free_node_index: 1,
                nodes: nodes.as_mut_ptr(),
            };
            assert!(unsafe { true_diff(&mut BitReader::new(&[0]), &tree) }.is_err());
        }
        let token = std::sync::atomic::AtomicBool::new(true);
        assert!(matches!(
            unsafe { true_decode(std::ptr::null_mut(), Control::new(&token)) },
            Err(Error::Cancelled)
        ));
    }

    /// Synthesise a tiny TRUE-coded plane and decode it. Tree has one symbol
    /// of length 1: code 0 -> magnitude bits 0 (no bits read, diff = 0).
    /// All bits 0 -> all diffs = 0 -> all values = seed.
    #[test]
    fn decode_constant_seed_plane() {
        // Tree: single root node with two branches both leading to the
        // length-0 leaf (so both bits 0 and 1 yield 0-magnitude diffs).
        let mut nodes = [
            HuffNode {
                branch: [std::ptr::null_mut(); 2],
                leaf: u32::MAX,
            },
            HuffNode {
                branch: [std::ptr::null_mut(); 2],
                leaf: 0,
            },
        ];
        nodes[0].branch = [&mut nodes[1] as *mut HuffNode; 2];
        let tree = HuffTree {
            free_node_index: 2,
            nodes: nodes.as_mut_ptr(),
        };

        // 1 byte of bit stream is enough to satisfy a 4x4 plane: 16 reads,
        // 16 bits in 2 bytes (we provide both as 0).
        let stream = vec![0u8; 4];

        let mut buf = vec![0u16; 4 * 4 * 3];
        let area = Area16 {
            data: buf.as_mut_ptr(),
            buf: std::ptr::null_mut(),
            rows: 4,
            columns: 4,
            channels: 3,
            row_stride: 4 * 3,
        };

        let mut sizes = [4u32; 3];
        let mut tru = True {
            seed: [123, 0, 0],
            unknown: 0,
            table: TrueHuffmanTable {
                size: 0,
                element: std::ptr::null_mut(),
            },
            plane_size: Table32 {
                size: 3,
                element: sizes.as_mut_ptr(),
            },
            plane_address: [
                stream.as_ptr() as *mut u8,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ],
            tree,
            x3rgb16: area,
        };

        let id = ImageData {
            type_: 3,
            format: 0x1e,
            type_format: 0x0003_001e, // TRUE
            columns: 4,
            rows: 4,
            row_stride: 12,
            huffman: std::ptr::null_mut(),
            tru: &mut tru as *mut True,
            quattro: std::ptr::null_mut(),
            data: stream.as_ptr() as *mut c_void,
            data_size: stream.len() as u32,
        };

        unsafe { true_decode_one_color(&id as *const ImageData, 0, Control::none()) }.unwrap();

        for row in 0..4 {
            for col in 0..4 {
                let v = buf[(row * 4 + col) * 3]; // color 0 of pixel (row, col)
                assert_eq!(v, 123, "row {row} col {col}");
            }
        }
    }
}
