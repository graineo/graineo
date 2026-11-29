//! TRUE planes decoded in interleaved lanes: the decoder lives in [`x3f_entropy::lanes`] (shared with the loader of
//! x3fuse-core); here only the lookup from this crate's Huffman table.

pub use x3f_entropy::lanes::{decode_plane, disabled, Lut, LANES, MIN_THREADS};

use crate::huffman::TrueHuffman;

/// Lookup of the lanes decoder for a TRUE Huffman table.
pub fn lut(h: &TrueHuffman) -> Lut {
    Lut::from_slots(|b| h.slot(b))
}
