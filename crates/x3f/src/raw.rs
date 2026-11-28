//! RAW image data of the Merrill sensors (TRUE compression).
//!
//! The Foveon sensor measures three stacked silicon layers at every
//! pixel. The file stores these three planes separately, each at
//! full resolution. The planes are called R/G/B here as at Sigma, but are
//! NOT colour channels in the usual sense: the top layer responds broadband
//! (with a blue centroid), the deeper layers see increasingly longer-wave
//! light. Only a colour matrix turns them into real colours.

use rayon::prelude::*;

use crate::container::{u16_at, u32_at, ImageHeader};
use crate::error::{corrupt, Error, Result};
use crate::huffman::{decode_true_stream, scan_true_stream, StreamCheck, TrueHuffman};

/// Unprocessed sensor data: three planes of `rows × columns` values each (planar).
pub struct RawImage {
    pub columns: usize,
    pub rows: usize,
    pub planes: [Vec<u16>; 3],
}

impl RawImage {
    #[inline]
    pub fn pixel(&self, row: usize, col: usize) -> [u16; 3] {
        let i = row * self.columns + col;
        [self.planes[0][i], self.planes[1][i], self.planes[2][i]]
    }

    /// Interleaved (RGBRGB…), e.g. for TIFF output.
    pub fn interleaved(&self) -> Vec<u16> {
        let n = self.columns * self.rows;
        let mut out = vec![0u16; n * 3];
        out.par_chunks_mut(3).enumerate().for_each(|(i, p)| {
            p[0] = self.planes[0][i];
            p[1] = self.planes[1][i];
            p[2] = self.planes[2][i];
        });
        out
    }

    /// Decodes the content of a Merrill RAW section (without the 28-byte header).
    ///
    /// Layout:
    /// ```text
    /// u16 seed[3]          start value of the prediction per plane
    /// u16 unknown
    /// (u8 len, u8 code)*   Huffman table, terminated by len == 0
    /// u32 plane_size[3]    compressed size of each plane
    /// data                 planes one after another, each aligned to 16 bytes
    /// ```
    pub fn decode_merrill(body: &[u8], h: ImageHeader) -> Result<Self> {
        let TrueLayout { seeds, pairs, plane_size, starts, data } = TrueLayout::parse(body)?;
        let huff = TrueHuffman::new(&pairs)?;
        let (rows, cols) = (h.rows as usize, h.columns as usize);

        // Fast way with at least 4 threads (as many as the purpose of the decode allows, `x3f_entropy::threads`):
        // every plane cut into groups of interleaved pieces (`true_lanes`). Bit-identical; anything unusual, and
        // fewer threads, take the ways below.
        if !crate::true_lanes::disabled() && !x3f_entropy::disabled() {
            if let Some(img) = Self::decode_merrill_lanes(&huff, seeds, plane_size, starts, data, rows, cols) {
                return Ok(img);
            }
        }
        Self::decode_merrill_split(&huff, &pairs, seeds, plane_size, starts, data, rows, cols)
    }

    fn decode_merrill_lanes(huff: &TrueHuffman, seeds: [u16; 3], plane_size: [u32; 3], starts: [usize; 3], data: &[u8], rows: usize, cols: usize) -> Option<Self> {
        let n = x3f_entropy::threads();
        if n < crate::true_lanes::MIN_THREADS {
            return None;
        }
        // about two groups per thread over the three planes, so the pool stays busy
        let groups = (2 * n).div_ceil(3);
        let lut = crate::true_lanes::Lut::new(huff);
        let one = |c: usize| -> Option<Vec<u16>> {
            let mut p = vec![0u16; rows * cols];
            crate::true_lanes::decode_plane(&lut, &data[starts[c]..starts[c] + plane_size[c] as usize], seeds[c] as i32, rows, cols, &mut p, groups)?;
            Some(p)
        };
        let planes: Vec<Option<Vec<u16>>> = x3f_entropy::run_limited(|| (0..3).into_par_iter().map(one).collect())?;
        if planes.iter().any(|p| p.is_none()) && std::env::var_os("GRAINEO_X3F_DECODE_TRACE").is_some() {
            eprintln!("x3f lanes: sequential again ({:?})", planes.iter().map(|p| p.is_some()).collect::<Vec<_>>());
        }
        let mut it = planes.into_iter();
        Some(Self { columns: cols, rows, planes: [it.next()??, it.next()??, it.next()??] })
    }

    /// The sequential-per-plane decoder (and the split decoder of x3f-entropy before it), with damage reports;
    /// reference for the lanes decoder.
    pub fn decode_merrill_reference(body: &[u8], h: ImageHeader) -> Result<Self> {
        let TrueLayout { seeds, pairs, plane_size, starts, data } = TrueLayout::parse(body)?;
        let huff = TrueHuffman::new(&pairs)?;
        Self::decode_merrill_split(&huff, &pairs, seeds, plane_size, starts, data, h.rows as usize, h.columns as usize)
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_merrill_split(huff: &TrueHuffman, pairs: &[(u8, u8)], seeds: [u16; 3], plane_size: [u32; 3], starts: [usize; 3], data: &[u8], rows: usize, cols: usize) -> Result<Self> {
        // Fast way: every plane split at resynchronisation points, pieces decoded in parallel (x3f-entropy).
        // Bit-identical; damaged or unusual streams return `Err` there and take the way below, which reports
        // the damage as before.
        if let Some(table) = x3f_entropy::Table::from_true_pairs(pairs) {
            let mut out: [Vec<u16>; 3] = std::array::from_fn(|_| vec![0u16; rows * cols]);
            let planes: Vec<x3f_entropy::Plane> = out
                .iter_mut()
                .enumerate()
                .map(|(c, p)| x3f_entropy::Plane {
                    data: &data[starts[c]..starts[c] + plane_size[c] as usize],
                    seed: seeds[c] as i32,
                    rows,
                    cols,
                    out: x3f_entropy::Output { ptr: p.as_mut_ptr(), row_stride: cols, col_stride: 1, out_cols: cols },
                })
                .collect();
            // SAFETY: every output holds rows × cols values, the three are separate vectors
            if unsafe { x3f_entropy::decode_true_planes(&table, &planes, &|| false) }.is_ok() {
                return Ok(Self { columns: cols, rows, planes: out });
            }
        }

        // The three planes are coded independently → decode in parallel.
        // Codes outside the table or a stream longer than the plane only occur in damaged
        // files (parts overwritten with zeros or foreign data): then refuse instead of showing a
        // garbled image.
        let planes: Vec<Result<Vec<u16>>> = (0..3)
            .into_par_iter()
            .map(|c| {
                let src = &data[starts[c]..starts[c] + plane_size[c] as usize];
                let mut plane = vec![0u16; rows * cols];
                let first_bad = decode_true_stream(huff, src, seeds[c] as i32, rows, cols, |r, col, v| {
                    plane[r * cols + col] = v.clamp(0, u16::MAX as i32) as u16;
                    true
                })
                .map_err(|_| Error::Damaged { plane: c, first_row: None, rows })?;
                if first_bad.is_some() {
                    return Err(Error::Damaged { plane: c, first_row: first_bad, rows });
                }
                Ok(plane)
            })
            .collect();

        // several damaged planes: report the earliest damage (missing end counts as last)
        let earliest = planes
            .iter()
            .filter_map(|p| match p {
                Err(Error::Damaged { plane, first_row, .. }) => Some((first_row.unwrap_or(usize::MAX), *plane, *first_row)),
                _ => None,
            })
            .min();
        if let Some((_, plane, first_row)) = earliest {
            return Err(Error::Damaged { plane, first_row, rows });
        }
        let mut planes = planes.into_iter().collect::<Result<Vec<_>>>()?.into_iter();
        let planes = [planes.next().unwrap(), planes.next().unwrap(), planes.next().unwrap()];
        Ok(Self { columns: cols, rows, planes })
    }

    /// Checks the three compressed planes of a Merrill RAW section (without the 28-byte header)
    /// without keeping the image: invalid codes, values outside 12 bits, stream length versus
    /// plane size. Intact files give three clean results ([`StreamCheck::is_clean`]).
    pub fn check_merrill(body: &[u8], h: ImageHeader) -> Result<[StreamCheck; 3]> {
        let t = TrueLayout::parse(body)?;
        let huff = TrueHuffman::new(&t.pairs)?;
        let (rows, cols) = (h.rows as usize, h.columns as usize);
        let mut checks = (0..3)
            .into_par_iter()
            .map(|c| {
                let src = &t.data[t.starts[c]..t.starts[c] + t.plane_size[c] as usize];
                scan_true_stream(&huff, src, t.seeds[c] as i32, rows, cols, 4095)
            })
            .collect::<Vec<_>>()
            .into_iter();
        Ok([checks.next().unwrap(), checks.next().unwrap(), checks.next().unwrap()])
    }
}

/// Parsed head of a TRUE-compressed RAW section.
pub struct TrueLayout<'a> {
    pub seeds: [u16; 3],
    pub pairs: Vec<(u8, u8)>,
    pub plane_size: [u32; 3],
    /// start of each plane in `data`
    pub starts: [usize; 3],
    pub data: &'a [u8],
}

impl<'a> TrueLayout<'a> {
    pub fn parse(body: &'a [u8]) -> Result<Self> {
        let seeds = [u16_at(body, 0)?, u16_at(body, 2)?, u16_at(body, 4)?];
        let mut pos = 8;
        let mut pairs = Vec::new();
        loop {
            let (len, code) = match body.get(pos..pos + 2) {
                Some(b) => (b[0], b[1]),
                None => return corrupt("Huffman-Tabelle nicht abgeschlossen"),
            };
            pos += 2;
            if len == 0 {
                break;
            }
            pairs.push((len, code));
        }
        let plane_size = [u32_at(body, pos)?, u32_at(body, pos + 4)?, u32_at(body, pos + 8)?];
        pos += 12;
        let data = body.get(pos..).unwrap_or(&[]);

        let mut starts = [0usize; 3];
        for i in 1..3 {
            starts[i] = starts[i - 1] + (plane_size[i - 1] as usize).div_ceil(16) * 16;
        }
        if starts[2] + plane_size[2] as usize > data.len() {
            return corrupt("komprimierte Ebenen größer als die Sektion");
        }
        Ok(Self { seeds, pairs, plane_size, starts, data })
    }
}
