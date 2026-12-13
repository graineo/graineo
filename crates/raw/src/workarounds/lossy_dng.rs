//! Workaround `lossy_dng`: 8-bit JPEG DNG (raw image stored as 8-bit JPEG tiles or strips, LinearRaw or monochrome).
//!
//! - **Gap in rawler:** rawler refuses 8-bit lossless JPEG streams in DNG ("ljpeg: sof.precision 8") and returns
//!   false colors for Compression 34892 ("lossy JPEG", baseline DCT, DNG 1.4).
//! - **Affected files:** DNGs from Adobe software (Lightroom "lossy compression", JPEG converted to DNG):
//!   Compression 34892, and Compression 7 with 8-bit streams (lossless SOF3 with precision 8, or baseline); LinearRaw
//!   with 3 samples per pixel (or monochrome) and a LinearizationTable that maps the 8-bit codes to linear values.
//! - **rawler version when added:** 0.8.0
//! - **Upstream report:** none
//! - **Remove when:** rawler decodes both variants (Compression 7 with 8-bit streams and 34892) and its raw values,
//!   normalized to black and white level, match this decoder within ΔE76 ≤ 1 (mean).
//! - **Expiry test:** `upstream_gap_lossy_dng` (below; `cargo test -p raw upstream_gap_`).
//!
//! How it works: rawler still parses the TIFF structure and the metadata (IFDs, camera, color matrices), the tiles are
//! decoded here with `jpeg-decoder` and put together, the LinearizationTable is applied, and a [`RawImage`] is built
//! the way rawler's DNG decoder builds it. Only files with this layout (8-bit JPEG, LinearRaw or monochrome) take this
//! path ([`detect`]); all others go to rawler unchanged.

use std::collections::HashMap;

use rawler::decoders::{Camera, Decoder, WellKnownIFD};
use rawler::formats::tiff::{IFD, Value};
use rawler::imgop::xyz::{FlatColorMatrix, Illuminant};
use rawler::imgop::{Dim2, Point, Rect};
use rawler::rawimage::{BlackLevel, RawImage, RawImageData, RawPhotometricInterpretation, WhiteLevel};
use rawler::rawsource::RawSource;
use rawler::tags::{DngTag, TiffCommonTag};
use rayon::prelude::*;

/// TIFF Compression: lossy JPEG (DNG 1.4).
const COMPRESSION_LOSSY_JPEG: u32 = 34892;
/// TIFF Compression: JPEG ("new style"); lossless or baseline depending on the SOF marker.
const COMPRESSION_JPEG: u32 = 7;
/// PhotometricInterpretation: LinearRaw.
const PHOTOMETRIC_LINEAR_RAW: u32 = 34892;
/// PhotometricInterpretation: BlackIsZero (monochrome).
const PHOTOMETRIC_BLACK_IS_ZERO: u32 = 1;

/// Does the raw IFD hold an 8-bit JPEG LinearRaw / monochrome image that this module can read?
/// Reads only the tags and the SOF marker of the first tile or strip.
pub fn detect(dec: &dyn Decoder, source: &RawSource) -> bool {
    let Some(raw) = dec.ifd(WellKnownIFD::Raw).ok().flatten() else { return false };
    layout(&raw, source).is_some()
}

struct Layout {
    width: usize,
    height: usize,
    cpp: usize,
    /// tile (or strip) size; strips are tiles of the full width
    tile_w: usize,
    tile_h: usize,
    offsets: Vec<usize>,
    counts: Vec<usize>,
}

fn u(ifd: &IFD, tag: TiffCommonTag) -> Option<usize> {
    ifd.get_entry(tag).map(|e| e.force_usize(0))
}

fn list(ifd: &IFD, tag: TiffCommonTag) -> Option<Vec<usize>> {
    let e = ifd.get_entry(tag)?;
    Some((0..e.count() as usize).map(|i| e.force_usize(i)).collect())
}

fn layout(raw: &IFD, source: &RawSource) -> Option<Layout> {
    let compression = u(raw, TiffCommonTag::Compression)? as u32;
    let photometric = u(raw, TiffCommonTag::PhotometricInt)? as u32;
    let bits = u(raw, TiffCommonTag::BitsPerSample)?;
    let cpp = u(raw, TiffCommonTag::SamplesPerPixel).unwrap_or(1);
    let width = u(raw, TiffCommonTag::ImageWidth)?;
    let height = u(raw, TiffCommonTag::ImageLength)?;
    if bits != 8 || !(compression == COMPRESSION_LOSSY_JPEG || compression == COMPRESSION_JPEG) {
        return None;
    }
    if !matches!((photometric, cpp), (PHOTOMETRIC_LINEAR_RAW, 3) | (PHOTOMETRIC_LINEAR_RAW, 1) | (PHOTOMETRIC_BLACK_IS_ZERO, 1)) {
        return None;
    }
    if width == 0 || height == 0 || width.checked_mul(height)? > crate::MAX_RAW_PIXELS {
        return None;
    }
    let (tile_w, tile_h, offsets, counts) = if let (Some(tw), Some(th)) = (u(raw, TiffCommonTag::TileWidth), u(raw, TiffCommonTag::TileLength)) {
        (tw, th, list(raw, TiffCommonTag::TileOffsets)?, list(raw, TiffCommonTag::TileByteCounts)?)
    } else {
        let rows = u(raw, TiffCommonTag::RowsPerStrip).unwrap_or(height).min(height);
        (width, rows, list(raw, TiffCommonTag::StripOffsets)?, list(raw, TiffCommonTag::StripByteCounts)?)
    };
    if tile_w == 0 || tile_h == 0 || offsets.is_empty() || offsets.len() != counts.len() {
        return None;
    }
    let needed = width.div_ceil(tile_w) * height.div_ceil(tile_h);
    if offsets.len() < needed {
        return None;
    }
    // 8-bit JPEG: baseline/extended DCT (SOF0/SOF1, lossy) or lossless (SOF3) with precision 8; rawler's lossless
    // decoder handles the usual 10…16-bit streams and keeps them
    let first = source.subview(offsets[0] as u64, counts[0] as u64).ok()?;
    if sof(first)?.1 != 8 {
        return None;
    }
    Some(Layout { width, height, cpp, tile_w, tile_h, offsets, counts })
}

/// (is DCT baseline/extended, precision) from the first SOF marker of a JPEG stream (SOF3 = lossless gives false).
fn sof(data: &[u8]) -> Option<(bool, u8)> {
    let mut i = 2usize;
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            return None;
        }
        let m = data[i + 1];
        if m == 0xFF {
            i += 1;
            continue;
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        if (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
            return Some((m == 0xC0 || m == 0xC1, *data.get(i + 4)?));
        }
        if m == 0xDA {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// Decodes the lossy raw image and builds a [`RawImage`] like rawler's DNG decoder (camera, levels, matrices,
/// white balance, active area, crop). Errors are texts for [`crate::Error`].
pub fn decode(dec: &dyn Decoder, source: &RawSource) -> Result<RawImage, String> {
    let raw = dec.ifd(WellKnownIFD::Raw).map_err(|e| e.to_string())?.ok_or("no raw IFD")?;
    let root = dec.ifd(WellKnownIFD::Root).map_err(|e| e.to_string())?.ok_or("no root IFD")?;
    let l = layout(&raw, source).ok_or("not a lossy DNG")?;
    let (w, h, cpp) = (l.width, l.height, l.cpp);
    let across = w.div_ceil(l.tile_w);
    let tiles: Vec<(usize, Vec<u8>)> = (0..across * h.div_ceil(l.tile_h))
        .into_par_iter()
        .map(|t| -> Result<(usize, Vec<u8>), String> {
            let src = source.subview(l.offsets[t] as u64, l.counts[t] as u64).map_err(|e| format!("tile {t}: {e}"))?;
            let mut d = jpeg_decoder::Decoder::new(src);
            let px = d.decode().map_err(|e| format!("tile {t}: {e}"))?;
            let info = d.info().ok_or_else(|| format!("tile {t}: no frame"))?;
            if info.width as usize > l.tile_w || info.height as usize > l.tile_h || info.pixel_format.pixel_bytes() != cpp {
                return Err(format!("tile {t}: {}×{}×{} does not match the tile {}×{}×{cpp}", info.width, info.height, info.pixel_format.pixel_bytes(), l.tile_w, l.tile_h));
            }
            Ok((info.width as usize, px))
        })
        .collect::<Result<_, _>>()?;
    // put the tiles together (tiles may be smaller than the tile size at the right and bottom edge, or padded)
    let lin = linearization(&raw);
    let mut data = vec![0u16; w * h * cpp];
    data.par_chunks_mut(w * cpp).enumerate().for_each(|(y, row)| {
        let (ty, iy) = (y / l.tile_h, y % l.tile_h);
        for tx in 0..across {
            let (tw, px) = &tiles[ty * across + tx];
            let x0 = tx * l.tile_w;
            let n = (*tw).min(w - x0);
            let src = &px[iy * tw * cpp..][..n * cpp];
            for (o, &v) in row[x0 * cpp..][..n * cpp].iter_mut().zip(src) {
                *o = lin.as_ref().map_or(v as u16, |t| t[v as usize]);
            }
        }
    });
    let photometric = if u(&raw, TiffCommonTag::PhotometricInt) == Some(PHOTOMETRIC_LINEAR_RAW as usize) {
        RawPhotometricInterpretation::LinearRaw
    } else {
        RawPhotometricInterpretation::BlackIsZero
    };
    let color_matrix = color_matrices(dec);
    let make = string(&root, TiffCommonTag::Make);
    let model = string(&root, TiffCommonTag::Model);
    let active = active_area(&raw, w, h);
    let crop = crop_area(&raw, active, w, h);
    let cam = Camera {
        make: make.clone(),
        model: model.clone(),
        clean_make: make,
        clean_model: model,
        mode: "dng".into(),
        color_matrix,
        active_area: active.map(|r| r.as_ltrb_offsets(w, h)),
        crop_area: crop.map(|r| r.as_ltrb_offsets(w, h)),
        real_bps: 16,
        ..Default::default()
    };
    let wb = white_balance(dec, &cam);
    let black = black_level(&raw, cpp);
    let white = white_level(&raw, cpp, lin.is_some());
    let mut image = RawImage::new_with_data(cam, RawImageData::Integer(data), w * cpp, h, cpp, wb, photometric, black, Some(white), false);
    image.orientation = rawler::decoders::Orientation::from_u16(u(&root, TiffCommonTag::Orientation).unwrap_or(1) as u16);
    Ok(image)
}

/// LinearizationTable as a lookup for all 256 codes (shorter tables repeat their last entry, as the DNG spec says).
fn linearization(raw: &IFD) -> Option<Vec<u16>> {
    let e = raw.get_entry(TiffCommonTag::Linearization)?;
    let n = e.count() as usize;
    if n == 0 {
        return None;
    }
    Some((0..256).map(|i| e.force_u16(i.min(n - 1))).collect())
}

fn string(ifd: &IFD, tag: TiffCommonTag) -> String {
    ifd.get_entry(tag).and_then(|e| e.as_string()).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn color_matrices(dec: &dyn Decoder) -> HashMap<Illuminant, FlatColorMatrix> {
    let mut out = HashMap::new();
    let ifds: Vec<_> = [WellKnownIFD::VirtualDngRootTags, WellKnownIFD::Root, WellKnownIFD::VirtualDngRawTags, WellKnownIFD::Raw]
        .into_iter()
        .filter_map(|k| dec.ifd(k).ok().flatten())
        .collect();
    let find = |t: DngTag| ifds.iter().find_map(|i| i.get_entry(t).cloned());
    for (cal, mat) in [(DngTag::CalibrationIlluminant1, DngTag::ColorMatrix1), (DngTag::CalibrationIlluminant2, DngTag::ColorMatrix2)] {
        let Some(m) = find(mat) else { continue };
        let il = find(cal).map(|e| e.force_u16(0)).unwrap_or(21);
        let il: Illuminant = il.try_into().unwrap_or(Illuminant::D65);
        let v: FlatColorMatrix = (0..m.count() as usize).map(|i| m.force_f32(i)).collect();
        if !v.is_empty() && v.len() <= 12 {
            out.insert(il, v);
        }
    }
    out
}

/// AsShotNeutral, otherwise AsShotWhiteXY with the first 3×3 color matrix (D65 preferred); NaN when neither is there.
fn white_balance(dec: &dyn Decoder, cam: &Camera) -> [f32; 4] {
    let ifds: Vec<_> = [WellKnownIFD::VirtualDngRootTags, WellKnownIFD::Root].into_iter().filter_map(|k| dec.ifd(k).ok().flatten()).collect();
    let find = |t: DngTag| ifds.iter().find_map(|i| i.get_entry(t).cloned());
    if let Some(n) = find(DngTag::AsShotNeutral).filter(|e| e.count() >= 3) {
        let v = [n.force_f32(0), n.force_f32(1), n.force_f32(2)];
        if v.iter().all(|x| *x > 0.0) {
            return [1.0 / v[0], 1.0 / v[1], 1.0 / v[2], f32::NAN];
        }
    }
    if let Some(xy) = find(DngTag::AsShotWhiteXY).filter(|e| e.count() >= 2) {
        let m = cam.color_matrix.get(&Illuminant::D65).or_else(|| cam.color_matrix.values().find(|m| m.len() == 9));
        if let Some(m) = m.and_then(|m| rawler::imgop::matrix::transform_1d::<3, 3>(m)) {
            let c = rawler::imgop::xyz::xy_whitepoint_to_wb_coeff(xy.force_f32(0), xy.force_f32(1), &m);
            if c.iter().all(|v| v.is_finite() && *v > 0.0) {
                return [c[0], c[1], c[2], f32::NAN];
            }
        }
    }
    [f32::NAN; 4]
}

fn black_level(raw: &IFD, cpp: usize) -> Option<BlackLevel> {
    let e = raw.get_entry(TiffCommonTag::BlackLevels)?;
    let levels: Vec<rawler::formats::tiff::Rational> = match &e.value {
        Value::Short(v) => v.iter().copied().map(Into::into).collect(),
        Value::Long(v) => v.iter().copied().map(Into::into).collect(),
        Value::Rational(v) => v.clone(),
        _ => return None,
    };
    let (rw, rh) = match raw.get_entry(DngTag::BlackLevelRepeatDim).map(|e| &e.value) {
        Some(Value::Short(v)) if v.len() == 2 => (v[1] as usize, v[0] as usize),
        _ => (1, 1),
    };
    (levels.len() == rw * rh * cpp).then(|| BlackLevel::new(&levels, rw, rh, cpp))
}

/// WhiteLevel tag; without it 255 for raw 8-bit codes, or 65535 after a LinearizationTable.
fn white_level(raw: &IFD, cpp: usize, linearized: bool) -> WhiteLevel {
    let mut v: Vec<u32> = raw.get_entry(TiffCommonTag::WhiteLevel).map(|e| (0..e.count() as usize).map(|i| e.force_u32(i)).collect()).unwrap_or_default();
    if v.is_empty() {
        v.push(if linearized { 65535 } else { 255 });
    }
    if v.len() == 1 && cpp > 1 {
        v = vec![v[0]; cpp];
    }
    WhiteLevel(v)
}

/// ActiveArea (top, left, bottom, right) as a rectangle.
fn active_area(raw: &IFD, w: usize, h: usize) -> Option<Rect> {
    let e = raw.get_entry(DngTag::ActiveArea)?;
    let (t, l, b, r) = (e.force_usize(0), e.force_usize(1), e.force_usize(2), e.force_usize(3));
    (t < b && l < r && b <= h && r <= w).then(|| Rect::new_with_points(Point::new(l, t), Point::new(r, b)))
}

/// DefaultCropOrigin/Size (relative to the active area) in full-image coordinates.
fn crop_area(raw: &IFD, active: Option<Rect>, w: usize, h: usize) -> Option<Rect> {
    let o = raw.get_entry(DngTag::DefaultCropOrigin)?;
    let s = raw.get_entry(DngTag::DefaultCropSize)?;
    let (ax, ay) = active.map_or((0, 0), |a| (a.p.x, a.p.y));
    let r = Rect::new(Point::new(o.force_f32(0) as usize + ax, o.force_f32(1) as usize + ay), Dim2::new(s.force_f32(0) as usize, s.force_f32(1) as usize));
    (r.d.w > 0 && r.d.h > 0 && r.p.x + r.d.w <= w && r.p.y + r.d.h <= h).then_some(r)
}

/// Writes a lossy DNG (for tests and test files): `rgb` (8-bit sRGB, `w`×`h`) as LinearRaw with 3 samples, baseline
/// JPEG tiles of `tile`×`tile` (Compression 7, as Lightroom writes it), a LinearizationTable for the sRGB curve, a
/// color matrix for linear sRGB primaries (D65) and the image itself as an embedded preview (SubIFD, JPEG).
pub fn write_test_dng(rgb: &[u8], w: usize, h: usize, tile: usize, quality: u8) -> Vec<u8> {
    write_test_dng_with(rgb, w, h, tile, quality, COMPRESSION_JPEG)
}

/// [`write_test_dng`] with the Compression tag of the raw image: 7 (as Lightroom's DNG 1.7 files) or 34892.
pub fn write_test_dng_with(rgb: &[u8], w: usize, h: usize, tile: usize, quality: u8, compression: u32) -> Vec<u8> {
    use image::codecs::jpeg::JpegEncoder;
    let jpeg = |px: &[u8], tw: usize, th: usize| -> Vec<u8> {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality).encode(px, tw as u32, th as u32, image::ExtendedColorType::Rgb8).expect("JPEG encode");
        out
    };
    let (across, down) = (w.div_ceil(tile), h.div_ceil(tile));
    let mut tiles = Vec::new();
    for ty in 0..down {
        for tx in 0..across {
            // full tile size, edges padded by repeating the last pixel (as the TIFF tile layout requires)
            let mut px = Vec::with_capacity(tile * tile * 3);
            for y in 0..tile {
                for x in 0..tile {
                    let (sx, sy) = ((tx * tile + x).min(w - 1), (ty * tile + y).min(h - 1));
                    px.extend_from_slice(&rgb[(sy * w + sx) * 3..][..3]);
                }
            }
            tiles.push(jpeg(&px, tile, tile));
        }
    }
    let preview = jpeg(rgb, w, h);
    let lin: Vec<u16> = (0..256).map(|i| (srgb_decode(i as f32 / 255.0) * 65535.0).round() as u16).collect();
    // XYZ (D65) → linear sRGB
    let cm = [3.2406f64, -1.5372, -0.4986, -0.9689, 1.8758, 0.0415, 0.0557, -0.2040, 1.0570];
    let t = TiffWriter::default();
    let raw = vec![
        (254u16, 4u16, Field::L(vec![0])),
        (256, 4, Field::L(vec![w as u32])),
        (257, 4, Field::L(vec![h as u32])),
        (258, 3, Field::S(vec![8, 8, 8])),
        (259, 3, Field::S(vec![compression as u16])),
        (262, 3, Field::S(vec![PHOTOMETRIC_LINEAR_RAW as u16])),
        (277, 3, Field::S(vec![3])),
        (284, 3, Field::S(vec![1])),
        (322, 4, Field::L(vec![tile as u32])),
        (323, 4, Field::L(vec![tile as u32])),
        (324, 4, Field::Blobs(tiles)),
        (50712, 3, Field::S(lin)),
        (50717, 4, Field::L(vec![65535])),
    ];
    let preview_ifd = vec![
        (254u16, 4u16, Field::L(vec![1])),
        (256, 4, Field::L(vec![w as u32])),
        (257, 4, Field::L(vec![h as u32])),
        (258, 3, Field::S(vec![8, 8, 8])),
        (259, 3, Field::S(vec![7])),
        (262, 3, Field::S(vec![6])),
        (277, 3, Field::S(vec![3])),
        (273, 4, Field::Blobs(vec![preview])),
    ];
    let root = vec![
        (254u16, 4u16, Field::L(vec![1])),
        (271, 2, Field::A("graineo".into())),
        (272, 2, Field::A("Lossy DNG test".into())),
        (274, 3, Field::S(vec![1])),
        (330, 4, Field::Ifds(vec![raw, preview_ifd])),
        (50706, 1, Field::B(vec![1, 4, 0, 0])),
        (50707, 1, Field::B(vec![1, 1, 0, 0])),
        (50708, 2, Field::A("graineo Lossy DNG test".into())),
        (50721, 10, Field::R(cm.to_vec())),
        (50728, 5, Field::R(vec![1.0, 1.0, 1.0])),
        (50778, 3, Field::S(vec![21])),
    ];
    t.write(root)
}

/// sRGB code (0…1) → linear.
fn srgb_decode(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// Value of a tag for [`TiffWriter`].
enum Field {
    B(Vec<u8>),
    A(String),
    S(Vec<u16>),
    L(Vec<u32>),
    /// RATIONAL (type 5) or SRATIONAL (type 10), as fractions over 10000
    R(Vec<f64>),
    /// data blocks written separately; the tag holds their offsets, the following tag (+1: 324→325, 273→279) the sizes
    Blobs(Vec<Vec<u8>>),
    /// SubIFDs written after the IFD
    Ifds(Vec<Vec<(u16, u16, Field)>>),
}

/// Minimal little-endian TIFF writer for [`write_test_dng`].
#[derive(Default)]
struct TiffWriter {
    out: Vec<u8>,
}

impl TiffWriter {
    fn write(mut self, root: Vec<(u16, u16, Field)>) -> Vec<u8> {
        self.out.extend_from_slice(b"II*\0\0\0\0\0");
        let at = self.ifd(root);
        self.out[4..8].copy_from_slice(&(at as u32).to_le_bytes());
        self.out
    }

    fn align(&mut self) {
        if self.out.len() % 2 == 1 {
            self.out.push(0);
        }
    }

    /// Writes the data of the IFD and its sub-IFDs first, then the IFD; returns its offset.
    fn ifd(&mut self, tags: Vec<(u16, u16, Field)>) -> usize {
        let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new();
        for (tag, ty, f) in tags {
            match f {
                Field::B(v) => entries.push((tag, ty, v.len() as u32, v)),
                Field::A(s) => {
                    let mut v = s.into_bytes();
                    v.push(0);
                    entries.push((tag, ty, v.len() as u32, v));
                }
                Field::S(v) => entries.push((tag, ty, v.len() as u32, v.iter().flat_map(|x| x.to_le_bytes()).collect())),
                Field::L(v) => entries.push((tag, ty, v.len() as u32, v.iter().flat_map(|x| x.to_le_bytes()).collect())),
                Field::R(v) => entries.push((
                    tag,
                    ty,
                    v.len() as u32,
                    v.iter().flat_map(|x| if ty == 10 { [((x * 10000.0).round() as i32).to_le_bytes(), 10000i32.to_le_bytes()].concat() } else { [((x * 10000.0).round() as u32).to_le_bytes(), 10000u32.to_le_bytes()].concat() }).collect(),
                )),
                Field::Blobs(blobs) => {
                    let mut offs = Vec::new();
                    let mut sizes = Vec::new();
                    for b in blobs {
                        self.align();
                        offs.push(self.out.len() as u32);
                        sizes.push(b.len() as u32);
                        self.out.extend_from_slice(&b);
                    }
                    let size_tag = if tag == 273 { 279 } else { tag + 1 };
                    entries.push((tag, 4, offs.len() as u32, offs.iter().flat_map(|x| x.to_le_bytes()).collect()));
                    entries.push((size_tag, 4, sizes.len() as u32, sizes.iter().flat_map(|x| x.to_le_bytes()).collect()));
                }
                Field::Ifds(list) => {
                    let offs: Vec<u32> = list.into_iter().map(|i| self.ifd(i) as u32).collect();
                    entries.push((tag, 4, offs.len() as u32, offs.iter().flat_map(|x| x.to_le_bytes()).collect()));
                }
            }
        }
        entries.sort_by_key(|e| e.0);
        // values longer than 4 bytes go before the IFD
        let mut fields = Vec::new();
        for (tag, ty, count, data) in entries {
            let value = if data.len() <= 4 {
                let mut v = data.clone();
                v.resize(4, 0);
                v
            } else {
                self.align();
                let at = self.out.len() as u32;
                self.out.extend_from_slice(&data);
                at.to_le_bytes().to_vec()
            };
            fields.push((tag, ty, count, value));
        }
        self.align();
        let at = self.out.len();
        self.out.extend_from_slice(&(fields.len() as u16).to_le_bytes());
        for (tag, ty, count, value) in fields {
            self.out.extend_from_slice(&tag.to_le_bytes());
            self.out.extend_from_slice(&ty.to_le_bytes());
            self.out.extend_from_slice(&count.to_le_bytes());
            self.out.extend_from_slice(&value);
        }
        self.out.extend_from_slice(&0u32.to_le_bytes());
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test picture: smooth gradients and saturated color patches, 8-bit sRGB.
    fn picture(w: usize, h: usize) -> Vec<u8> {
        let mut px = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let patch = (x * 6 / w) + 6 * (y * 4 / h);
                let c = match patch % 6 {
                    0 => [200, 40, 40],
                    1 => [40, 180, 60],
                    2 => [50, 70, 200],
                    3 => [220, 200, 60],
                    4 => [128, 128, 128],
                    _ => [(x * 255 / w) as u8, (y * 255 / h) as u8, 90],
                };
                px.extend_from_slice(&c);
            }
        }
        px
    }

    #[test]
    fn lossy_dng_opens_with_size_and_colors() {
        let (w, h) = (301, 203); // not a multiple of the tile size: edge tiles are padded
        let src = picture(w, h);
        let dng = write_test_dng(&src, w, h, 64, 95);
        let dir = sysdirs::temp_dir().join(format!("graineo-lossy-dng-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join("lossy.dng");
        sysdirs::vfs::write(&path, &dng).unwrap();
        if let Some(out) = std::env::var_os("GRAINEO_LOSSY_DNG_OUT") {
            sysdirs::vfs::write(out, &dng).unwrap();
        }
        // rawler alone refuses the file (the case this module exists for)
        let source = RawSource::new(&path).unwrap();
        let dec = rawler::get_decoder(&source).unwrap();
        assert!(dec.raw_image(&source, &Default::default(), false).is_err(), "rawler reads lossy DNG now: own path can go");
        assert!(detect(&*dec, &source));
        crate::check_decodable(&path).unwrap();
        let f = crate::RawFile::open(&path).unwrap();
        assert_eq!((f.info.width, f.info.height, f.info.channels, f.info.sensor), (w, h, 3, crate::Sensor::Linear));
        assert_eq!(f.info.wb, Some([1.0, 1.0, 1.0]));
        let lin = f.linear().unwrap();
        assert_eq!((lin.width, lin.height), (w, h));
        // back to sRGB codes: mean error against the source (JPEG at quality 95 + chroma subsampling)
        let m = f.camera_to_srgb().unwrap();
        let srgb = crate::camera_to_srgb(&lin, [1.0; 3], &m, false);
        let mut err = 0.0f64;
        for (p, s) in srgb.px.iter().zip(src.chunks(3)) {
            for c in 0..3 {
                err += ((crate::srgb_oetf(p[c].clamp(0.0, 1.0)) * 255.0) as f64 - s[c] as f64).abs();
            }
        }
        let mean = err / (w * h * 3) as f64;
        assert!(mean < 4.0, "mean error {mean:.2} codes");
        // embedded preview is found
        let prev = f.preview().unwrap();
        assert_eq!((prev.width() as usize, prev.height() as usize), (w, h));
        // the same picture as Compression 34892 gives the same pixels
        let path2 = dir.join("lossy-34892.dng");
        sysdirs::vfs::write(&path2, write_test_dng_with(&src, w, h, 64, 95, COMPRESSION_LOSSY_JPEG)).unwrap();
        let g = crate::RawFile::open(&path2).unwrap();
        assert_eq!(g.raw_data().as_slice(), f.raw_data().as_slice());
        sysdirs::vfs::remove_dir_all(&dir).ok();
    }

    /// CIE L*a*b* (D65) of a linear sRGB value.
    fn lab(rgb: [f32; 3]) -> [f32; 3] {
        let m = crate::color::srgb_to_xyz_d65();
        let xyz: [f32; 3] = std::array::from_fn(|r| m[r][0] * rgb[0] + m[r][1] * rgb[1] + m[r][2] * rgb[2]);
        let f = |t: f32| if t > 0.008_856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
        let (fx, fy, fz) = (f(xyz[0] / 0.950_47), f(xyz[1]), f(xyz[2] / 1.088_83));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    /// Raw values normalized to black (0) and white (1) level, per pixel (3 samples).
    fn normalized(img: &RawImage) -> Vec<[f32; 3]> {
        let data = img.data.as_f32();
        let black = img.blacklevel.as_vec();
        let white = img.whitelevel.0.iter().map(|&v| v as f32).collect::<Vec<_>>();
        let b = |c: usize| black.get(c).or(black.first()).copied().unwrap_or(0.0);
        let w = |c: usize| white.get(c).or(white.first()).copied().unwrap_or(65535.0);
        data.chunks(3).map(|p| std::array::from_fn(|c| ((p[c] - b(c)) / (w(c) - b(c)).max(1.0)).clamp(0.0, 1.0))).collect()
    }

    /// Expiry test: rawler against this decoder on synthetic lossy DNGs of both variants. Fails with "workaround
    /// obsolete" once rawler reads both with the same colors (mean ΔE76 ≤ 1).
    #[test]
    fn upstream_gap_lossy_dng() {
        let (w, h) = (192, 128);
        let src = picture(w, h);
        let dir = sysdirs::temp_dir().join(format!("graineo-gap-lossy-dng-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let mut obsolete = 0;
        for compression in [COMPRESSION_JPEG, COMPRESSION_LOSSY_JPEG] {
            let path = dir.join(format!("lossy-{compression}.dng"));
            sysdirs::vfs::write(&path, write_test_dng_with(&src, w, h, 64, 95, compression)).unwrap();
            let source = RawSource::new(&path).unwrap();
            let dec = rawler::get_decoder(&source).unwrap();
            assert!(detect(&*dec, &source), "compression {compression}: not detected as lossy DNG");
            let ours = decode(&*dec, &source).expect("own decoder");
            let theirs = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dec.raw_image(&source, &Default::default(), false)));
            let theirs = match theirs {
                Ok(Ok(img)) => img,
                Ok(Err(e)) => {
                    eprintln!("upstream gap still open (lossy_dng, compression {compression}): rawler: {e}");
                    continue;
                }
                Err(_) => {
                    eprintln!("upstream gap still open (lossy_dng, compression {compression}): rawler panics");
                    continue;
                }
            };
            let (a, b) = (normalized(&ours), normalized(&theirs));
            if a.len() != b.len() || theirs.cpp != 3 {
                eprintln!("upstream gap still open (lossy_dng, compression {compression}): rawler gives {}×{}×{}", theirs.width, theirs.height, theirs.cpp);
                continue;
            }
            let mean = a.iter().zip(&b).map(|(p, q)| {
                let (l1, l2) = (lab(*p), lab(*q));
                ((l1[0] - l2[0]).powi(2) + (l1[1] - l2[1]).powi(2) + (l1[2] - l2[2]).powi(2)).sqrt() as f64
            }).sum::<f64>() / a.len() as f64;
            if mean <= 1.0 {
                obsolete += 1;
                eprintln!("compression {compression}: rawler matches (mean ΔE76 {mean:.2})");
            } else {
                eprintln!("upstream gap still open (lossy_dng, compression {compression}): mean ΔE76 {mean:.2}");
            }
        }
        sysdirs::vfs::remove_dir_all(&dir).ok();
        assert!(obsolete < 2, "workaround obsolete: remove crates/raw/src/workarounds/lossy_dng.rs (rawler reads both lossy DNG variants with the same colors); update crates/raw/UPSTREAM-GAPS.md");
    }

    #[test]
    fn sof_marker() {
        assert_eq!(sof(&[0xFF, 0xD8, 0xFF, 0xC3, 0, 11, 16]), Some((false, 16)));
        assert_eq!(sof(&[0xFF, 0xD8, 0xFF, 0xDB, 0, 2, 0xFF, 0xC0, 0, 11, 8]), Some((true, 8)));
        assert_eq!(sof(&[0, 1, 2]), None);
    }
}
