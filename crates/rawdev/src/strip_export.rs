//! Export of very large finished images (JPEG, PNG, TIFF of ≈ 200 MP) in strips: the output stage runs on one tile of
//! a band of rows at a time, with the margin every stage with a neighbourhood needs ([`RawDoc::render_region`],
//! `develop::region::margin`), and each band goes straight to the encoder. The whole image never exists as 16-bit
//! output plus its intermediate floating-point stages at once (≈ 75 bytes per pixel before, 15 GB at 200 MP); only the
//! linear stage of the original stays, and for JPEG the 8-bit image the encoder needs.
//!
//! The result is the whole-image rendering ([`crate::export::render_color`]): each tile is the crop path of the zoomed
//! view, whose margin makes it come out as in the whole image, and the geometry reads exactly the source rectangle of
//! its tile ([`develop::geometry::source_rect`]). Output sharpening is local too: each tile is rendered with the
//! sharpening's reach around it ([`develop::output_sharpen::margin`]), sharpened and cut back. Colour spaces other than
//! sRGB take the wide-gamut crop path ([`crate::color::render_region_encoded`]) and are encoded per tile, as the whole
//! image is.
//!
//! Only where nothing after the geometry needs the whole image: no border, output size or 2× enlargement, no film, no
//! retouching spots (they need the whole image), no local adjustments outside sRGB (the wide crop path has none); JPEG,
//! PNG and 16-bit TIFF (uncompressed, LZW or Deflate). Every other export takes the whole-image path ([`plan`] says
//! which).

use std::io::Write;
use std::path::Path;

use develop::export::Format;
use develop::geometry::{self, Frame};
use develop::{tiffw, Rgb16, Settings};
use graineo_color::Space;
use rayon::prelude::*;

use crate::RawDoc;

/// From this many output pixels on, an export goes in strips (below, the whole image is faster and small enough).
pub const FROM_PIXELS: usize = 50_000_000;

/// Output pixels of one tile (its margin comes on top).
const TILE_PIXELS: usize = 6_000_000;

/// How an export in strips goes: the image frame, the output size and its encoding.
pub struct Plan {
    frame: Frame,
    full: [usize; 2],
    out: (usize, usize),
    /// margin of the crop path around each strip ([`RawDoc::region_margin`])
    margin: usize,
    /// colour space the samples are encoded in
    space: Space,
    /// output sharpening and its reach in output pixels (0 when off)
    sharpen: develop::output_sharpen::OutputSharpen,
    sharpen_margin: usize,
    tiff_compression: tiffw::Compression,
}

/// The plan of a strip export, or `None` for the whole-image path (image below `from_pixels` output pixels, a format
/// or setting that needs the whole image, see the module text).
pub fn plan(doc: &RawDoc, s: &Settings, format: Format, space: Space, opts: &develop::export::Options, from_pixels: usize) -> Option<Plan> {
    let e = doc.effective_settings(s);
    let streamable = matches!(format, Format::Jpeg { .. } | Format::Tiff16 | Format::Png16);
    let finishing = s.output_upscale || s.output_size.is_some() || s.output_watermark.is_some() || develop::film::border_fractions(&s.film).is_some();
    let local = develop::local::active(&e);
    let local_whole = local && !develop::local::region_possible(&e);
    // the wide-gamut crop path has no local adjustments and no tone-equalizer mask view
    let wide_unsupported = space != Space::Srgb && (local || e.tone_eq_mask);
    if !doc.finished || !streamable || finishing || e.film.is_active() || local_whole || wide_unsupported {
        return None;
    }
    let full = doc.full_size;
    let frame = Frame::from_settings(s, full[0], full[1], doc.orientation);
    let out = geometry::output_size(&frame);
    let margin = RawDoc::region_margin(&e, full);
    let sharpen_margin = develop::output_sharpen::margin(s.output_sharpen, out.0.max(out.1));
    (out.0 * out.1 >= from_pixels).then_some(Plan { frame, full, out, margin, space, sharpen: s.output_sharpen, sharpen_margin, tiff_compression: opts.tiff_compression })
}

impl Plan {
    /// Output size in pixels.
    pub fn size(&self) -> (usize, usize) {
        self.out
    }

    /// Edge of a tile in output pixels: about [`TILE_PIXELS`], but at least twice the margin, so that the margin
    /// computed with every tile (clarity at 200 MP reaches > 1000 pixels) costs at most twice the tile again.
    fn tile(&self) -> usize {
        ((TILE_PIXELS as f64).sqrt() as usize).max(2 * self.margin).max(16)
    }

    /// Output rows `rows` of the finished image (16-bit samples in the plan's colour space, the output width),
    /// computed in tiles across.
    pub fn render_rows(&self, doc: &RawDoc, s: &Settings, rows: std::ops::Range<usize>) -> Result<Rgb16, String> {
        let (ow, n) = (self.out.0, rows.len());
        let step = self.tile();
        let mut data = vec![0u16; ow * n * 3];
        for x0 in (0..ow).step_by(step) {
            let rect = [x0, rows.start, step.min(ow - x0), n];
            let tile = self.finished_rect(doc, s, rect)?;
            for (i, line) in tile.data.chunks_exact(rect[2] * 3).enumerate() {
                data[(i * ow + x0) * 3..(i * ow + x0 + rect[2]) * 3].copy_from_slice(line);
            }
        }
        Ok(Rgb16 { width: ow, height: n, data })
    }

    /// One output rectangle (x, y, w, h) with output sharpening: rendered with the sharpening's reach around it (within
    /// the image), sharpened, cut back.
    fn finished_rect(&self, doc: &RawDoc, s: &Settings, rect: [usize; 4]) -> Result<Rgb16, String> {
        let m = self.sharpen_margin;
        if m == 0 {
            return self.render_rect(doc, s, rect);
        }
        let [x, y, w, h] = rect;
        let (ex, ey) = (x.saturating_sub(m), y.saturating_sub(m));
        let (ew, eh) = ((x + w + m).min(self.out.0) - ex, (y + h + m).min(self.out.1) - ey);
        let mut wide = self.render_rect(doc, s, [ex, ey, ew, eh])?;
        develop::output_sharpen::apply_part(&mut wide, self.sharpen, self.space, self.out.0.max(self.out.1));
        let mut data = Vec::with_capacity(w * h * 3);
        for row in wide.data.chunks_exact(ew * 3).skip(y - ey).take(h) {
            data.extend_from_slice(&row[(x - ex) * 3..(x - ex + w) * 3]);
        }
        Ok(Rgb16 { width: w, height: h, data })
    }

    /// One output rectangle (x, y, w, h): the crop path, through the geometry when the frame is not the whole image.
    fn render_rect(&self, doc: &RawDoc, s: &Settings, rect: [usize; 4]) -> Result<Rgb16, String> {
        if self.frame.is_identity() {
            return self.region(doc, s, rect);
        }
        // a rectangle wholly outside the image (perspective) gets the outside colour from the resampling with any source
        let src_rect = geometry::source_rect(&self.frame, self.full, rect).unwrap_or([0, 0, 1, 1]);
        let src = self.region(doc, s, src_rect)?;
        let data = geometry::render_rect(&self.frame, &geometry::Window { data: &src.data, rect: src_rect, full: self.full }, rect);
        Ok(Rgb16 { width: rect[2], height: rect[3], data })
    }

    /// One rectangle of the image before the geometry, encoded in the plan's colour space: the sRGB crop path, or the
    /// wide-gamut one, encoded as the whole image is ([`crate::color::render`]).
    fn region(&self, doc: &RawDoc, s: &Settings, rect: [usize; 4]) -> Result<Rgb16, String> {
        if self.space == Space::Srgb {
            return doc.render_region(s, rect);
        }
        let wide = crate::color::render_region_encoded(doc, s, rect)?.ok_or("no colour-space region for these settings")?;
        let linear: Vec<f32> = wide.rgb.par_iter().map(|&v| graineo_color::srgb_decode(v)).collect();
        Ok(Rgb16 { width: wide.width, height: wide.height, data: graineo_color::encode_rgb16(&linear, self.space)? })
    }

    /// The output rows of each strip (one row of tiles), from the top.
    pub fn strips(&self) -> Vec<std::ops::Range<usize>> {
        let step = self.tile();
        (0..self.out.1).step_by(step).map(|y| y..(y + step).min(self.out.1)).collect()
    }

    /// Render strip after strip and hand each to `sink` (rows from the top).
    fn each_strip(&self, doc: &RawDoc, s: &Settings, mut sink: impl FnMut(Rgb16) -> Result<(), String>) -> Result<(), String> {
        for rows in self.strips() {
            sink(self.render_rows(doc, s, rows)?)?;
        }
        Ok(())
    }

    /// Develop and write the image (`format` as accepted by [`plan`]). For a JPEG its SDR luminance at half size, made
    /// from the 8-bit pixels it was encoded from (as the whole-image path, [`crate::export::export_color_sdr`]), so the
    /// gain map does not decode the file again.
    pub fn write(&self, doc: &RawDoc, s: &Settings, format: Format, path: &Path) -> Result<Option<crate::export::SdrLuminance>, String> {
        crate::film_profiles::check(s)?;
        let (w, h) = self.out;
        let icc = develop::export::output_icc(self.space);
        if !matches!(format, Format::Jpeg { .. }) {
            eprintln!("export in strips: {w}×{h}, {} strips, {}, {:?}", self.strips().len(), self.space.name(), format);
        }
        match format {
            Format::Jpeg { quality } => {
                let (jw, jh) = develop::export::jpeg_dimensions(w, h).map_err(io)?;
                let rgb = self.render_rgb8(doc, s)?;
                develop::export::write_jpeg_rgb8(&rgb, path, quality, jw, jh, icc.as_deref()).map_err(io)?;
                Ok(Some(gainmap::sdr_luminance_half(&rgb, w, h)))
            }
            Format::Png16 => {
                let mut png = develop::png16::Stream::new(create(path)?, w, h, icc.as_deref().map(|p| (self.space.name(), p))).map_err(io)?;
                self.each_strip(doc, s, |img| png.rows(&img.data).map_err(io))?;
                develop::export::finish_file(png.finish().map_err(io)?).map_err(io).map(|_| None)
            }
            Format::Tiff16 if self.tiff_compression == tiffw::Compression::None => {
                let mut tags = develop::export::tiff16_image_tags(w, h, icc);
                tags.extend(tiffw::strip_tags(h, tiffw::Samples::U16, tiffw::Compression::None));
                let header = tiffw::header(tags, w * h * 6).map_err(io)?;
                let mut file = create(path)?;
                file.write_all(&header).map_err(io)?;
                self.each_strip(doc, s, |img| file.write_all(&le_bytes(&img.data)).map_err(io))?;
                develop::export::finish_file(file).map_err(io).map(|_| None)
            }
            Format::Tiff16 => self.write_compressed_tiff(doc, s, path, icc).map(|_| None),
            _ => Err("no format for the strip export".into()),
        }
    }

    /// The whole image as 8-bit RGB for the JPEG encoder, which needs it at once (3 bytes per pixel): rendered strip by
    /// strip. Checks the JPEG size limit first (nothing is rendered for an image JPEG cannot hold).
    pub fn render_rgb8(&self, doc: &RawDoc, s: &Settings) -> Result<Vec<u8>, String> {
        crate::film_profiles::check(s)?;
        let (w, h) = self.out;
        develop::export::jpeg_dimensions(w, h).map_err(io)?;
        eprintln!("export in strips: {w}×{h}, {} strips, {}, JPEG", self.strips().len(), self.space.name());
        let mut rgb = Vec::with_capacity(w * h * 3);
        self.each_strip(doc, s, |img| {
            rgb.extend_from_slice(&img.to_rgb8());
            Ok(())
        })?;
        Ok(rgb)
    }

    /// 16-bit TIFF with LZW/Deflate: the rows of the render strips are regrouped into TIFF strips of a fixed height
    /// ([`tiffw::rows_per_strip`], as the whole-image writer), compressed in parallel and written as soon as they are
    /// complete; the directory follows at the end ([`tiffw::StreamWriter`]).
    fn write_compressed_tiff(&self, doc: &RawDoc, s: &Settings, path: &Path, icc: Option<Vec<u8>>) -> Result<(), String> {
        let (w, h) = self.out;
        let c = self.tiff_compression;
        let row_bytes = w * 6;
        let rows = tiffw::rows_per_strip(row_bytes, h, c);
        let group = rows * row_bytes;
        let mut tiff = tiffw::StreamWriter::new(create(path)?).map_err(io)?;
        let mut pending: Vec<u8> = Vec::new();
        // compress and write the complete TIFF strips of `pending` (with `all` also the shorter last one)
        let mut put = |pending: &mut Vec<u8>, all: bool| -> Result<(), String> {
            let n = if all { pending.len() } else { pending.len() / group * group };
            let strips: Vec<Vec<u8>> = pending[..n].par_chunks(group).map(|g| tiffw::compress_strip(g, row_bytes, 3, tiffw::Samples::U16, c)).collect();
            for strip in &strips {
                tiff.push(strip).map_err(io)?;
            }
            pending.drain(..n);
            Ok(())
        };
        self.each_strip(doc, s, |img| {
            pending.extend_from_slice(&le_bytes(&img.data));
            put(&mut pending, false)
        })?;
        put(&mut pending, true)?;
        let mut tags = develop::export::tiff16_image_tags(w, h, icc);
        tags.extend(tiffw::strip_tags(rows, tiffw::Samples::U16, c));
        develop::export::finish_file(tiff.finish(tags).map_err(io)?).map_err(io)
    }
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

fn create(path: &Path) -> Result<std::io::BufWriter<sysdirs::vfs::File>, String> {
    Ok(std::io::BufWriter::with_capacity(1 << 20, sysdirs::vfs::File::create(path).map_err(io)?))
}

/// 16-bit samples as little-endian bytes (the TIFF byte order).
fn le_bytes(data: &[u16]) -> Vec<u8> {
    let mut out = vec![0u8; data.len() * 2];
    out.par_chunks_mut(2).zip(data.par_iter()).for_each(|(o, v)| o.copy_from_slice(&v.to_le_bytes()));
    out
}
