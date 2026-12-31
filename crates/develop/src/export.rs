//! Output as JPEG, JPEG XL, WebP, 16-bit TIFF, PNG or linear DNG.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{dng, srgb_icc, tiffw, Rgb16, Session, Settings};

/// Program name in TIFF/EXIF/DNG (`Software` tag); the reference checks compare image data only.
pub const SOFTWARE: &str = concat!("graineo ", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Jpeg { quality: u8 },
    Tiff16,
    /// Own linear DNG (our noise reduction, without profiles)
    Dng,
    /// DNG from x3fuse-core with embedded Sigma colour profiles, compressed
    DngProfiles,
    /// 16-bit PNG (finished image, like TIFF 16 bit)
    Png16,
    /// 32-bit floating-point TIFF, scene-linear and unclipped (see [`Options::linear_space`])
    TiffFloat,
    /// OpenEXR, scene-linear and unclipped, half or 32-bit float, ZIP compression
    Exr { half: bool },
    /// The unprocessed sensor layers as 16-bit TIFF (X3F only)
    RawLayers,
    /// JPEG XL: lossy with `quality` (1–100) or lossless with 8 or 16 bit (`bits16` applies to lossless only)
    Jxl { quality: u8, lossless: bool, bits16: bool },
    /// WebP, 8 bit: lossy with `quality` (1–100) or lossless
    Webp { quality: u8, lossless: bool },
}

/// Additional export options (defaults = previous behaviour).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    /// Own linear DNG with 32-bit floating-point samples (DNG 1.4)
    pub dng_float: bool,
    /// Embed the original X3F into the own linear DNG (OriginalRawFileData)
    pub dng_embed_original: bool,
    /// Lossless compression of TIFF files (16 bit, 32 bit, sensor layers)
    pub tiff_compression: tiffw::Compression,
    /// Working space of the scene-linear formats (TIFF 32 bit, OpenEXR)
    pub linear_space: graineo_color::LinearSpace,
    /// Scene-linear formats of Sigma photos: calibrated camera colour only, without the colour mode's compensation
    /// matrix (the reference "Standard" mode of the camera calibration instead of the shot's mode). Other RAWs: no
    /// effect, their scene-linear export carries no look anyway.
    pub camera_matrix_only: bool,
    /// Which metadata go into exported JPEG/TIFF/PNG files
    pub metadata: Metadata,
    /// Take over the location (GPS) of the original, if it has one
    pub gps: bool,
    /// "Limit file size" for the lossy formats ([`crate::size_fit`])
    pub file_size_limit: crate::size_fit::SizeLimit,
    /// 16-bit images from Sigma's base with Sigma's integer tone and gamma tables (the reference output, at most 4096
    /// levels per channel on a Merrill) instead of true 16-bit gradations. Only for the bit-identical checks
    /// (`graineo-dev develop --sigma-tables`); never stored.
    #[serde(skip)]
    pub sigma_tables: bool,
}

/// How much metadata an exported JPEG/TIFF/PNG carries. Never: serial numbers, names of people. The own DNG
/// (a raw format) writes the camera serial number and the original file name only at "All".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Metadata {
    /// Pixels and colour profile only
    None,
    /// Camera, lens, exposure, focal length, capture date, software, creator and copyright
    #[default]
    Shooting,
    /// Shooting data plus title, description, keywords, stars and label
    All,
}

impl Metadata {
    /// Name for command lines and settings: "none", "shooting", "all".
    pub fn parse(s: &str) -> Option<Metadata> {
        match s {
            "none" => Some(Metadata::None),
            "shooting" => Some(Metadata::Shooting),
            "all" => Some(Metadata::All),
            _ => None,
        }
    }
}

/// Which pipeline renders JPEG/TIFF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine {
    /// Own pipeline: all sliders, monochrome, Fill Light
    Own,
    /// Sigma's exact base (preprocessing + noise reduction via x3fuse-core) with
    /// our output stage: all sliders, colour and monochrome; with changed noise sliders
    /// our own pipeline
    Spp,
}

/// The pipeline an export of this Sigma photo really takes. The own pipeline knows nothing of the variant of a Classic
/// camera (the look "Foveon 2003" is a complete chain of its own there), so such a photo goes through the Sigma base
/// whatever engine was chosen; every other photo keeps the chosen one.
pub fn engine_for(session: &Session, s: &Settings, engine: Engine) -> Engine {
    resolve_engine(session.cal.is_classic(), s.variant, engine)
}

fn resolve_engine(classic: bool, variant: crate::RenderVariant, engine: Engine) -> Engine {
    if classic && !variant.is_standard() { Engine::Spp } else { engine }
}

#[cfg(test)]
mod watermark_tests {
    use super::*;
    use std::sync::Arc;

    fn mark(spec: watermark::Spec, text: &str) -> watermark::Prepared {
        watermark::Prepared { assets: Arc::new(watermark::Assets::new(&spec, None)), spec: Arc::new(spec), text: text.into() }
    }

    fn photo(w: usize, h: usize) -> Rgb16 {
        Rgb16 { width: w, height: h, data: vec![20000; w * h * 3] }
    }

    /// Pixels that differ from the grey ground: (left, top, right, bottom).
    fn marked(img: &Rgb16) -> Option<(usize, usize, usize, usize)> {
        let mut b: Option<(usize, usize, usize, usize)> = None;
        for y in 0..img.height {
            for x in 0..img.width {
                if img.data[(y * img.width + x) * 3] != 20000 {
                    b = Some(b.map_or((x, y, x, y), |(a, c, d, e)| (a.min(x), c.min(y), d.max(x), e.max(y))));
                }
            }
        }
        b
    }

    fn settings(spec: watermark::Spec, text: &str) -> Settings {
        Settings { output_watermark: Some(mark(spec, text)), ..Settings::default() }
    }

    /// The watermark goes in after scaling: at the output size, in the bottom right corner, the same share of the short
    /// edge whatever the output size is.
    #[test]
    fn the_export_draws_the_watermark_at_the_output_size() {
        let spec = watermark::Spec { on: true, shadow: false, opacity: 100.0, text_size: 8.0, ..Default::default() };
        let mut small = settings(spec.clone(), "© 2026 Test");
        small.output_size = Some(OutputSize::LongEdge(300));
        let a = finish_output(photo(1200, 800), &small, graineo_color::Space::Srgb).unwrap();
        assert_eq!((a.width, a.height), (300, 200));
        let (x0, y0, x1, y1) = marked(&a).expect("watermark drawn");
        assert!(x0 > 150 && y0 > 100 && x1 < 300 && y1 < 200, "{x0},{y0},{x1},{y1}");
        // the full size: the same look, scaled
        let b = finish_output(photo(1200, 800), &settings(spec, "© 2026 Test"), graineo_color::Space::Srgb).unwrap();
        let (bx0, by0, ..) = marked(&b).unwrap();
        assert!((bx0 as f32 / 4.0 - x0 as f32).abs() < 6.0 && (by0 as f32 / 4.0 - y0 as f32).abs() < 6.0, "{bx0},{by0} vs {x0},{y0}");
        // without a watermark nothing changes
        let c = finish_output(photo(300, 200), &Settings::default(), graineo_color::Space::Srgb).unwrap();
        assert!(marked(&c).is_none());
    }

    #[test]
    fn a_portrait_photo_gets_the_same_watermark_size() {
        let spec = watermark::Spec { on: true, shadow: false, opacity: 100.0, text_size: 8.0, ..Default::default() };
        let land = finish_output(photo(600, 400), &settings(spec.clone(), "Mark"), graineo_color::Space::Srgb).unwrap();
        let port = finish_output(photo(400, 600), &settings(spec, "Mark"), graineo_color::Space::Srgb).unwrap();
        let (lx0, _, lx1, _) = marked(&land).unwrap();
        let (px0, _, px1, _) = marked(&port).unwrap();
        assert!(((lx1 - lx0) as i32 - (px1 - px0) as i32).abs() <= 2, "{} vs {}", lx1 - lx0, px1 - px0);
    }
}

#[cfg(test)]
mod engine_tests {
    use super::*;
    use crate::RenderVariant::{Foveon2003, Standard};

    #[test]
    fn only_a_classic_photo_with_the_look_leaves_the_own_pipeline() {
        assert_eq!(resolve_engine(true, Foveon2003, Engine::Own), Engine::Spp);
        assert_eq!(resolve_engine(true, Standard, Engine::Own), Engine::Own);
        assert_eq!(resolve_engine(false, Foveon2003, Engine::Own), Engine::Own);
        assert_eq!(resolve_engine(true, Foveon2003, Engine::Spp), Engine::Spp);
    }
}

impl Format {
    pub fn extension(&self) -> &'static str {
        match self {
            Format::Jpeg { .. } => "jpg",
            Format::Tiff16 | Format::TiffFloat | Format::RawLayers => "tif",
            Format::Dng | Format::DngProfiles => "dng",
            Format::Png16 => "png",
            Format::Exr { .. } => "exr",
            Format::Jxl { .. } => "jxl",
            Format::Webp { .. } => "webp",
        }
    }

    /// Addition to the file name that keeps formats with the same extension apart.
    pub fn name_suffix(&self) -> &'static str {
        match self {
            Format::TiffFloat => "_linear",
            Format::RawLayers => "_layers",
            _ => "",
        }
    }

    /// Finished (display-referred) image in an RGB output colour space: JPEG, JPEG XL, WebP, TIFF 16 bit, PNG.
    pub fn is_finished_image(&self) -> bool {
        matches!(self, Format::Jpeg { .. } | Format::Jxl { .. } | Format::Webp { .. } | Format::Tiff16 | Format::Png16)
    }

    /// Finished image with 16 bits per channel (TIFF 16, PNG, JPEG XL 16).
    pub fn is_16bit(&self) -> bool {
        matches!(self, Format::Tiff16 | Format::Png16 | Format::Jxl { bits16: true, .. })
    }

    /// WebP with the defaults of the export dialog (lossy, quality 90).
    pub const WEBP_DEFAULT: Format = Format::Webp { quality: 90, lossless: false };

    /// JPEG XL with the defaults of the export dialog (lossy, quality 92).
    pub const JXL_DEFAULT: Format = Format::Jxl { quality: 92, lossless: false, bits16: true };

    /// Scene-linear floating-point image (TIFF 32 bit, OpenEXR).
    pub fn is_scene_linear(&self) -> bool {
        matches!(self, Format::TiffFloat | Format::Exr { .. })
    }

    /// Format from the file extension (JPEG with quality 92).
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_lowercase().as_str() {
            "jpg" | "jpeg" => Some(Format::Jpeg { quality: 92 }),
            "tif" | "tiff" => Some(Format::Tiff16),
            "dng" => Some(Format::Dng),
            "png" => Some(Format::Png16),
            "exr" => Some(Format::Exr { half: true }),
            "jxl" => Some(Format::JXL_DEFAULT),
            "webp" => Some(Format::WEBP_DEFAULT),
            _ => None,
        }
    }
}

pub fn write_jpeg(img: &Rgb16, path: &Path, quality: u8) -> std::io::Result<()> {
    let (width, height) = jpeg_dimensions(img.width, img.height)?;
    write_jpeg_bytes(img, path, quality, width, height, srgb_icc().as_deref())
}

/// Encode in parallel strips ([`crate::jpeg_par`], same pixels as a single-threaded encode) and write the file.
pub(crate) fn write_jpeg_bytes(img: &Rgb16, path: &Path, quality: u8, width: u16, height: u16, icc: Option<&[u8]>) -> std::io::Result<()> {
    write_jpeg_rgb8(&img.to_rgb8(), path, quality, width, height, icc)
}

/// [`write_jpeg_bytes`] from 8-bit RGB (the streaming export collects only these, [`Rgb16::to_rgb8`] per strip).
pub fn write_jpeg_rgb8(rgb: &[u8], path: &Path, quality: u8, width: u16, height: u16, icc: Option<&[u8]>) -> std::io::Result<()> {
    write_file(path, &encode_jpeg_rgb8(rgb, quality, width, height, icc)?)
}

/// The JPEG file of [`write_jpeg_rgb8`] in memory (parallel strips, [`crate::jpeg_par`]): the batch export encodes it
/// beside the next photo and adds metadata and gain map before the one write.
pub fn encode_jpeg_rgb8(rgb: &[u8], quality: u8, width: u16, height: u16, icc: Option<&[u8]>) -> std::io::Result<Vec<u8>> {
    crate::jpeg_par::encode_rgb(rgb, width, height, quality, icc).map_err(|e| std::io::Error::other(e.to_string()))
}

/// ICC profile a JPEG in `space` embeds (as [`write_jpeg`] and [`color::write_jpeg`] do): sRGB's own profile, else the
/// space's profile (an error when it cannot be made).
pub fn jpeg_icc(space: graineo_color::Space) -> std::io::Result<Option<Vec<u8>>> {
    if space == graineo_color::Space::Srgb {
        Ok(srgb_icc())
    } else {
        space.icc().map(Some).map_err(std::io::Error::other)
    }
}

/// Write `bytes` as the whole file `path`, flushed to disk ([`finish_file`]).
pub fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::io::BufWriter::new(sysdirs::vfs::File::create(path)?);
    file.write_all(bytes)?;
    finish_file(file)
}

/// Write out the buffer and report errors (full disk, network drive gone): dropping a `BufWriter` swallows the
/// error of its last write, and the export would report a truncated JPEG as saved.
pub fn finish_file(mut w: std::io::BufWriter<sysdirs::vfs::File>) -> std::io::Result<()> {
    use std::io::Write;
    w.flush()?;
    w.into_inner().map_err(|e| e.into_error())?.sync_all()
}

/// 16-bit TIFF (sRGB, with embedded ICC profile if available).
pub fn write_tiff16(img: &Rgb16, path: &Path) -> std::io::Result<()> {
    let bytes: Vec<u8> = img.data.iter().flat_map(|v| v.to_le_bytes()).collect();
    tiffw::write(std::io::BufWriter::new(sysdirs::vfs::File::create(path)?), tiff16_tags(img.width, img.height), &bytes)
}

/// JPEG dimensions (1 … 65,535 pixels), else the error the export shows. JPEG stores dimensions in 16 bits: a cast
/// would truncate a panorama e.g. from 65,537 to 1 pixel, so this is checked before the target file is opened.
pub fn jpeg_dimensions(width: usize, height: usize) -> std::io::Result<(u16, u16)> {
    let dimension = |n| u16::try_from(n).ok().filter(|&n| n > 0);
    match (dimension(width), dimension(height)) {
        (Some(w), Some(h)) => Ok((w, h)),
        _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "JPEG unterstützt Bildmaße von 1 bis 65.535 Pixeln; für größere Bilder TIFF wählen")),
    }
}

/// Tags of [`write_tiff16`] (sRGB, one uncompressed strip), shared with the streaming export.
pub fn tiff16_tags(width: usize, height: usize) -> Vec<(u16, tiffw::Value)> {
    let mut tags = tiff16_image_tags(width, height, srgb_icc());
    tags.extend(tiffw::strip_tags(height, tiffw::Samples::U16, tiffw::Compression::None));
    tags
}

/// Tags of a 16-bit RGB TIFF without the strip layout ([`tiffw::strip_tags`]): size, samples, ICC profile `icc`.
pub fn tiff16_image_tags(width: usize, height: usize, icc: Option<Vec<u8>>) -> Vec<(u16, tiffw::Value)> {
    use tiffw::Value::*;
    let mut tags = vec![
        (256, Long(vec![width as u32])),
        (257, Long(vec![height as u32])),
        (258, Short(vec![16, 16, 16])),
        (262, Short(vec![2])),
        (274, Short(vec![1])),
        (277, Short(vec![3])),
        (284, Short(vec![1])),
        (305, Ascii(SOFTWARE.into())),
    ];
    if let Some(icc) = icc {
        tags.push((34675, Undefined(icc)));
    }
    tags
}

/// 16-bit TIFF with ICC profile and optional lossless compression (none = [`write_tiff16`] layout).
pub fn write_tiff16_with(img: &Rgb16, path: &Path, icc: Option<Vec<u8>>, c: tiffw::Compression) -> std::io::Result<()> {
    let bytes: Vec<u8> = img.data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (strips, mut tags) = tiffw::strips(&bytes, img.width, 3, tiffw::Samples::U16, c);
    tags.extend(tiff16_image_tags(img.width, img.height, icc));
    tiffw::write_ifd(std::io::BufWriter::new(sysdirs::vfs::File::create(path)?), tiffw::Ifd { tags, strips, ..Default::default() })
}

/// 32-bit floating-point TIFF (RGB, linear ICC profile, optional compression with floating-point predictor).
pub fn write_tiff_float(img: &crate::Linear, path: &Path, icc: Option<Vec<u8>>, c: tiffw::Compression) -> std::io::Result<()> {
    use rayon::prelude::*;
    use tiffw::Value::*;
    let bytes: Vec<u8> = img.data.par_iter().flat_map_iter(|v| v.to_le_bytes()).collect();
    let (strips, mut tags) = tiffw::strips(&bytes, img.width, 3, tiffw::Samples::F32, c);
    tags.extend([
        (256, Long(vec![img.width as u32])),
        (257, Long(vec![img.height as u32])),
        (258, Short(vec![32, 32, 32])),
        (262, Short(vec![2])),
        (274, Short(vec![1])),
        (277, Short(vec![3])),
        (284, Short(vec![1])),
        (305, Ascii(SOFTWARE.into())),
        (339, Short(vec![3, 3, 3])),
    ]);
    if let Some(icc) = icc {
        tags.push((34675, Undefined(icc)));
    }
    tiffw::write_ifd(std::io::BufWriter::new(sysdirs::vfs::File::create(path)?), tiffw::Ifd { tags, strips, ..Default::default() })
}

/// ICC profile embedded in a finished image encoded in `space`.
pub fn output_icc(space: graineo_color::Space) -> Option<Vec<u8>> {
    if space == graineo_color::Space::Srgb { srgb_icc() } else { space.icc().ok() }
}

/// Writes a finished 16-bit image in the encoding of `space` (TIFF with compression, PNG, JPEG).
pub fn write_finished(img: &Rgb16, path: &Path, format: Format, space: graineo_color::Space, opts: &Options) -> std::io::Result<()> {
    let icc = || output_icc(space);
    match format {
        Format::Jpeg { quality } => color::write_jpeg(img, path, quality, space),
        Format::Tiff16 if opts.tiff_compression == tiffw::Compression::None => color::write_tiff16(img, path, space),
        Format::Tiff16 => write_tiff16_with(img, path, icc(), opts.tiff_compression),
        Format::Png16 => crate::png16::write(img, path, icc().as_deref().map(|p| (space.name(), p))),
        Format::Jxl { quality, lossless, bits16 } => crate::jxl::write(img, path, space, crate::jxl::Params { quality, lossless, bits16 }),
        Format::Webp { quality, lossless } => crate::webp::write(img, path, space, crate::webp::Params { quality, lossless }),
        _ => Err(std::io::Error::other("kein fertiges Bildformat")),
    }
}

/// The settings of a scene-linear export: with `opts.camera_matrix_only` without the shot's colour mode.
pub fn scene_settings<'a>(s: &'a Settings, opts: &Options) -> std::borrow::Cow<'a, Settings> {
    if opts.camera_matrix_only {
        std::borrow::Cow::Owned(Settings { color_mode: Some("Standard".into()), ..s.clone() })
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// The scene-linear picture of a Sigma photo (linear sRGB primaries, unclipped, no look stage), crop and rotation
/// applied: for the floating-point files and the gain map of a JPEG.
pub fn scene(session: &mut Session, s: &Settings, engine: Engine) -> std::io::Result<crate::Linear> {
    let spp = engine_for(session, s, engine) == Engine::Spp;
    let scene = session.render_full_scene(s, spp).map_err(std::io::Error::other)?;
    Ok(crate::geometry::apply_f32(scene, s, session.cal.orientation))
}

/// Writes a scene-linear picture ([`scene`]) as TIFF 32 bit or OpenEXR, unclipped, in the linear working space of
/// `opts`. `model` and `date` (capture date) go into the OpenEXR header.
pub fn write_scene(mut scene: crate::Linear, format: Format, path: &Path, opts: &Options, model: &str, date: Option<String>) -> std::io::Result<()> {
    use rayon::prelude::*;
    scene.data.par_iter_mut().for_each(|v| if !v.is_finite() { *v = 0.0 });
    scene.data = graineo_color::convert_to_linear_space(&scene.data, opts.linear_space).map_err(std::io::Error::other)?;
    match format {
        Format::TiffFloat => write_tiff_float(&scene, path, opts.linear_space.icc().ok(), opts.tiff_compression),
        Format::Exr { half } => {
            let mut attrs = vec![("software", SOFTWARE.to_string()), ("comments", format!("{model} · scene-linear, {}", opts.linear_space.name()))];
            attrs.extend(date.map(|d| ("capDate", d)));
            let sample = if half { crate::exr::Sample::Half } else { crate::exr::Sample::Float };
            let w = std::io::BufWriter::new(sysdirs::vfs::File::create(path)?);
            crate::exr::write(w, scene.width, scene.height, &scene.data, sample, opts.linear_space.chromaticities(), &attrs)
        }
        _ => Err(std::io::Error::other("kein Gleitkommaformat")),
    }
}

/// Maximum output size on export. Never upscales.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum OutputSize {
    /// longer side at most this many pixels
    LongEdge(u32),
    /// shorter side at most this many pixels
    ShortEdge(u32),
    /// "Abmessungen": fit into a frame width × height that rotates with the image (the larger number bounds the
    /// long side). Stored values of the former single frame type are this one, so their result never changes.
    BoundingBox {
        width: u32,
        height: u32,
    },
    /// "Breite und Höhe": fit into a fixed frame, width is width and height is height (a portrait in 3840 × 2160
    /// becomes 1440 × 2160)
    FixedBox {
        width: u32,
        height: u32,
    },
    /// at most this many megapixels
    Megapixel(f32),
}

impl OutputSize {
    /// Read a stored value; the old variant names of graineo 1.0 are translated.
    pub fn from_json(mut v: serde_json::Value) -> Result<Self, serde_json::Error> {
        legacy_names::settings_keys::upgrade_develop(&mut v);
        serde_json::from_value(v)
    }

    /// Target size for an image `w` × `h` (aspect ratio stays, never larger than the image).
    pub fn target_size(&self, w: usize, h: usize) -> (usize, usize) {
        if w == 0 || h == 0 {
            return (w, h);
        }
        let (long, short) = (w.max(h) as f64, w.min(h) as f64);
        let k = match *self {
            OutputSize::LongEdge(n) => n as f64 / long,
            OutputSize::ShortEdge(n) => n as f64 / short,
            OutputSize::BoundingBox { width, height } => {
                // the frame adapts to the orientation of the image (long side of the frame = long side of the image)
                let (rl, rk) = (width.max(height) as f64, width.min(height) as f64);
                (rl / long).min(rk / short)
            }
            OutputSize::FixedBox { width, height } => (width as f64 / w as f64).min(height as f64 / h as f64),
            OutputSize::Megapixel(mp) => ((mp as f64 * 1e6) / (w as f64 * h as f64)).sqrt(),
        };
        if !(k > 0.0) || k >= 1.0 {
            return (w, h);
        }
        (((w as f64 * k).round() as usize).max(1), ((h as f64 * k).round() as usize).max(1))
    }
}

/// Downscale the image to the output size (chosen filter, default Lanczos3, 16 bit, on the GPU when allowed – see [`crate::resize`]);
/// unchanged without a limit or if already small enough.
pub fn apply_output_size(img: Rgb16, g: Option<OutputSize>, filter: crate::resize::ResizeFilter) -> Rgb16 {
    let Some(g) = g else { return img };
    let (w, h) = g.target_size(img.width, img.height);
    if (w, h) == (img.width, img.height) {
        return img;
    }
    if img.data.len() != img.width * img.height * 3 {
        return Rgb16 { width: 0, height: 0, data: Vec::new() };
    }
    crate::resize::resize(&img, w, h, filter)
}

/// Output size (or doubling, [`Settings::output_upscale`]) and output sharpening of `s` for an image encoded in `space`
/// (the steps after border, before the file). Doubling is checked here, with the size actually written (crop and border
/// included): beyond [`crate::upscale::MAX_OUTPUT_MP`] the export stops with [`crate::upscale::TOO_LARGE`] instead of
/// silently writing the photo at its own size.
pub fn finish_output(img: Rgb16, s: &Settings, space: graineo_color::Space) -> std::io::Result<Rgb16> {
    let mut img = if s.output_upscale {
        if !crate::upscale::fits(img.width, img.height) {
            return Err(std::io::Error::other(crate::upscale::TOO_LARGE));
        }
        crate::upscale::double(&img, space)
    } else {
        apply_output_size(img, s.output_size, s.output_filter)
    };
    crate::output_sharpen::apply(&mut img, s.output_sharpen, space);
    apply_watermark(&mut img, s);
    Ok(img)
}

/// The watermark of the export, drawn into the finished pixels (after scaling and sharpening, in the output colour
/// space). Every finished-image path ends here or in [`size_fit`](crate::size_fit).
pub fn apply_watermark(img: &mut Rgb16, s: &Settings) {
    if let Some(w) = &s.output_watermark {
        watermark::apply(&mut img.data, img.width, img.height, 3, w);
    }
}

/// The values of the finished picture of a Sigma photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// sRGB as the view shows it (Sigma's integer tables), with `fine` in true 16-bit gradations
    Srgb { fine: bool },
    /// a colour space from the wide computation, clipped at the end
    Wide(graineo_color::Space),
}

/// Does this photo with these settings and this engine come from Sigma's exact base?
fn from_base(session: &Session, s: &Settings, engine: Engine) -> bool {
    engine_for(session, s, engine) == Engine::Spp && Session::uses_spp(s)
}

/// The encoding of the file `format` in `space`: 16-bit formats get true 16-bit gradations (unless `opts.sigma_tables`),
/// 8-bit formats the values of the view. The own development gives them to every format but JPEG and WebP.
pub fn encoding_for(session: &Session, s: &Settings, engine: Engine, format: Format, space: graineo_color::Space, opts: &Options) -> Encoding {
    if space != graineo_color::Space::Srgb {
        return Encoding::Wide(space);
    }
    let fine = if from_base(session, s, engine) { format.is_16bit() && !opts.sigma_tables } else { !matches!(format, Format::Jpeg { .. } | Format::Webp { .. }) };
    Encoding::Srgb { fine }
}

/// The finished picture of an output: developed at full resolution, crop, rotation and perspective (on the card together
/// with the rest when it can, see [`Session::render_full_cropped`]), border, output size, sharpening and watermark of
/// `s` applied. The film simulation and Classic cameras are defined in sRGB: other spaces are converted from that
/// picture. An error when the exact base the settings use cannot be made.
pub fn picture(session: &mut Session, s: &Settings, engine: Engine, encoding: Encoding) -> std::io::Result<Rgb16> {
    use graineo_color::Space;
    use rayon::prelude::*;
    let spp = from_base(session, s, engine);
    let finished = |img: Rgb16, space| finish_output(crate::film::apply_border(img, &s.film), s, space);
    match encoding {
        Encoding::Srgb { fine } => {
            let img = match (spp, fine) {
                (true, false) => session.render_full_cropped(s).map_err(std::io::Error::other)?,
                (true, true) => session.render_full_fine_cropped(s).map_err(std::io::Error::other)?,
                (false, false) => crate::geometry::apply(session.render_full_own(s), s, session.cal.orientation),
                (false, true) => crate::geometry::apply(session.render_full_own_fine(s), s, session.cal.orientation),
            };
            finished(img, Space::Srgb)
        }
        Encoding::Wide(space) => {
            let Some(wide) = session.render_full_wide(s, spp).map_err(std::io::Error::other)? else {
                let mut img = picture(session, s, engine, Encoding::Srgb { fine: false })?;
                img.data = graineo_color::transcode_srgb16(&img.data, space).map_err(std::io::Error::other)?;
                return Ok(img);
            };
            let linear: Vec<f32> = wide.data.par_iter().map(|&v| if v.is_finite() { graineo_color::srgb_decode(v) } else { 0.0 }).collect();
            let img = Rgb16 { width: wide.width, height: wide.height, data: graineo_color::encode_rgb16(&linear, space).map_err(std::io::Error::other)? };
            // without film the border is neutral (paper/black); the profile does not change neutrals
            finished(crate::geometry::apply(img, s, session.cal.orientation), space)
        }
    }
}

/// Exports the image of the session in sRGB. DNG contains the linear data (noise reduction according to the settings,
/// without tone curve); JPEG/TIFF the fully developed image. Returns whether Sigma's exact base was used.
pub fn export_with(session: &mut Session, s: &Settings, format: Format, engine: Engine, path: &Path) -> std::io::Result<bool> {
    export_with_opts(session, s, format, engine, path, graineo_color::Space::Srgb, &Options::default())
}

/// [`export_with`] in an output colour space and with additional options. The app makes the pictures of its files
/// through `engine::picture` and writes them with the same [`write_finished`] and [`write_scene`].
pub fn export_with_opts(session: &mut Session, s: &Settings, format: Format, engine: Engine, path: &Path, space: graineo_color::Space, opts: &Options) -> std::io::Result<bool> {
    if format.is_finished_image() {
        let encoding = encoding_for(session, s, engine, format, space, opts);
        write_finished(&picture(session, s, engine, encoding)?, path, format, space, opts)?;
    } else if format.is_scene_linear() {
        let scene = scene(session, &scene_settings(s, opts), engine)?;
        let shot = session.shot_info();
        write_scene(scene, format, path, opts, &shot.model, shot.date)?;
    } else {
        return write_data(session, s, format, engine, path, opts);
    }
    Ok(from_base(session, s, engine))
}

/// Settings for the linear image of a DNG: the sensor's geometry, without the lens profile correction (the DNG is raw
/// data; a raw converter applies its own lens profile, and the embedded preview is uncorrected as well).
fn raw_geometry(s: &Settings) -> Settings {
    let mut t = s.clone();
    t.raw.lens_image = Some(false);
    t
}

/// Shot data and preview for the own DNG.
fn dng_parts(session: &mut Session, s: &Settings) -> (dng::ShotInfo, Option<tiffw::Ifd>) {
    let shot = session.shot_info();
    let (small, factor) = session.preview_linear(1024);
    let small = session.with_highlights(small, factor);
    let mut t = s.effective().into_owned();
    t.fill_light = 0.0;
    t.view = crate::View::Developed;
    let img = crate::render(&small, &session.cal, &t, None);
    (shot, dng::preview_ifd(&img))
}

/// Writes a file that is no developed picture: a linear DNG or the sensor layers. Returns whether Sigma's processing
/// made its values.
pub fn write_data(session: &mut Session, s: &Settings, format: Format, engine: Engine, path: &Path, opts: &Options) -> std::io::Result<bool> {
    let spp = from_base(session, s, engine);
    let dng_options = dng::DngOptions { float: opts.dng_float, embed_original: opts.dng_embed_original.then(|| session.path.clone()), identifying: opts.metadata == Metadata::All };
    match format {
        // Black and white: true Foveon monochrome DNG with baked-in layer mix
        Format::DngProfiles | Format::Dng if s.monochrome => {
            let xmp = crate::xmp::lightroom_xmp(s, &session.cal, None, true);
            let (shot, preview) = dng_parts(session, s);
            let cal = session.cal.clone();
            let lin = session.linear(&raw_geometry(s));
            let meta = dng::DngMeta { shot: &shot, xmp: Some(&xmp), preview, options: &dng_options };
            dng::write_mono_dng(lin, &cal, s.normalized_mix(), meta, path)
        }
        // Classic: x3fuse-core's DNG normalises the highlights too high (magenta skies) →
        // linear DNG from our preprocessing
        Format::DngProfiles if session.cal.is_classic() => write_data(session, s, Format::Dng, engine, path, opts).map(|_| ()),
        // X3I (merged bracket): the merge lives in our preparation only → linear DNG of the merged values
        Format::DngProfiles if x3f::x3i::is_x3i(&session.path) => write_data(session, s, Format::Dng, engine, path, opts).map(|_| ()),
        Format::DngProfiles => {
            let profile = s.color_mode.clone().unwrap_or_else(|| session.cal.camera_mode.clone());
            let xmp = crate::xmp::lightroom_xmp(s, &session.cal, Some(&profile), false);
            crate::spp::write_dng(&session.path, path, s.color_mode.as_deref(), Some(xmp)).map_err(std::io::Error::other)
        }
        Format::Dng => {
            let xmp = crate::xmp::lightroom_xmp(s, &session.cal, None, false);
            let (shot, preview) = dng_parts(session, s);
            let cal = session.cal.clone();
            let lin = session.linear(&raw_geometry(s));
            let meta = dng::DngMeta { shot: &shot, xmp: Some(&xmp), preview, options: &dng_options };
            dng::write_linear_dng(lin, &cal, s.color_mode.as_deref(), meta, path)
        }
        Format::RawLayers => {
            crate::rawlayers::write(&session.path, &session.cal, path, opts.tiff_compression)?;
            return Ok(false);
        }
        _ => return Err(std::io::Error::other("no data format")),
    }?;
    Ok(spp || (format == Format::DngProfiles && !session.cal.is_classic()))
}

#[cfg(test)]
mod output_size_tests {
    use super::*;

    /// Doubling is checked with the size actually written (here 7100 × 7100 px after crop and border):
    /// beyond 200 MP the export stops with the message instead of writing the photo at its own size. The check runs
    /// before any pixel is touched (the test image has no pixel data).
    #[test]
    fn doubling_too_large_is_an_error() {
        let s = Settings { output_upscale: true, ..Settings::default() };
        let big = Rgb16 { width: 7100, height: 7100, data: Vec::new() };
        let Err(e) = finish_output(big, &s, graineo_color::Space::Srgb) else { panic!("doubled beyond the limit") };
        assert_eq!(e.to_string(), crate::upscale::TOO_LARGE);
        let small = Rgb16 { width: 4, height: 3, data: vec![30000; 4 * 3 * 3] };
        let Ok(out) = finish_output(small, &s, graineo_color::Space::Srgb) else { panic!("small photo refused") };
        assert_eq!((out.width, out.height), (8, 6));
    }
    #[test]
    fn size_keeps_aspect_and_never_upscales() {
        assert_eq!(OutputSize::LongEdge(2048).target_size(6000, 4000), (2048, 1365));
        assert_eq!(OutputSize::LongEdge(2048).target_size(4000, 6000), (1365, 2048), "Hochformat");
        assert_eq!(OutputSize::LongEdge(8000).target_size(6000, 4000), (6000, 4000), "never upscale");
        assert_eq!(OutputSize::ShortEdge(1080).target_size(6000, 4000), (1620, 1080));
        // Frame 1920 × 1080 rotates along for portrait
        assert_eq!(OutputSize::BoundingBox { width: 1920, height: 1080 }.target_size(6000, 4000), (1620, 1080));
        assert_eq!(OutputSize::BoundingBox { width: 1920, height: 1080 }.target_size(4000, 6000), (1080, 1620));
        // fixed frame: width is width, height is height
        assert_eq!(OutputSize::FixedBox { width: 3840, height: 2160 }.target_size(4000, 6000), (1440, 2160));
        assert_eq!(OutputSize::FixedBox { width: 3840, height: 2160 }.target_size(6000, 4000), (3240, 2160));
        assert_eq!(OutputSize::FixedBox { width: 3840, height: 2160 }.target_size(6500, 2400), (3840, 1418));
        assert_eq!(OutputSize::FixedBox { width: 3840, height: 2160 }.target_size(1000, 800), (1000, 800));
        // a stored value of the former frame type keeps rotating along
        let old: OutputSize = OutputSize::from_json(serde_json::json!({"BoundingBox": {"width": 3840, "height": 2160}})).unwrap();
        assert_eq!(old.target_size(4000, 6000), (2160, 3240));
        let (w, h) = OutputSize::Megapixel(6.0).target_size(6000, 4000);
        assert!((w * h) as f64 <= 6.0e6 * 1.01 && (w * h) as f64 >= 5.9e6, "{w}×{h}");
    }
    #[test]
    fn downscale_yields_target_size() {
        let img = Rgb16 { width: 400, height: 200, data: vec![30000; 400 * 200 * 3] };
        let k = apply_output_size(img, Some(OutputSize::LongEdge(100)), Default::default());
        assert_eq!((k.width, k.height, k.data.len()), (100, 50, 100 * 50 * 3));
        assert!(k.data.iter().all(|&v| (29000..=31000).contains(&v)));
        let unchanged = apply_output_size(Rgb16 { width: 40, height: 20, data: vec![1; 2400] }, Some(OutputSize::LongEdge(100)), Default::default());
        assert_eq!((unchanged.width, unchanged.height), (40, 20));
    }
}

#[cfg(test)]
mod jpeg_size_tests {
    use super::*;
    #[test]
    fn jpeg_rejects_overflow_and_empty_images_before_creating_file() {
        let dir = sysdirs::temp_dir().join(format!("graineo-jpeg-audit-{}-{}", sysdirs::process::id(), sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).unwrap().as_nanos()));
        sysdirs::vfs::create_dir(&dir).unwrap();
        let p = dir.join("keep.jpg"); sysdirs::vfs::write(&p, b"existing-file").unwrap();
        for (width, height) in [(65536, 1), (65537, 1), (1, 65537), (0, 1), (1, 0)] {
            let img = Rgb16 { width, height, data: Vec::new() };
            assert_eq!(write_jpeg(&img, &p, 92).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
            assert_eq!(sysdirs::vfs::read(&p).unwrap(), b"existing-file");
            let missing = dir.join("missing.jpg");
            assert!(write_jpeg(&img, &missing, 92).is_err());
            assert!(!missing.exists());
        }
        let img = Rgb16 { width: 2, height: 2, data: vec![20000; 12] };
        write_jpeg(&img, &dir.join("valid.jpg"), 92).unwrap();
        assert!(sysdirs::vfs::read(dir.join("valid.jpg")).unwrap().starts_with(&[0xff, 0xd8]));
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    /// The file on disk is the complete JPEG (written out and checked, not left to the `BufWriter` drop),
    /// byte for byte the same as an encoding in memory; also for the wide-gamut writer.
    #[test]
    fn jpeg_file_is_complete_and_unchanged() {
        let dir = sysdirs::temp_dir().join(format!("graineo-jpeg-flush-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let img = Rgb16 { width: 300, height: 200, data: (0..300 * 200 * 3).map(|i| (i * 37 % 65536) as u16).collect() };
        let p = dir.join("a.jpg");
        write_jpeg(&img, &p, 92).unwrap();
        let mut mem = Vec::new();
        let mut enc = jpeg_encoder::Encoder::new(&mut mem, 92);
        if let Some(icc) = srgb_icc() {
            enc.add_icc_profile(&icc).unwrap();
        }
        enc.encode(&img.to_rgb8(), 300, 200, jpeg_encoder::ColorType::Rgb).unwrap();
        assert_eq!(sysdirs::vfs::read(&p).unwrap(), mem);
        let q = dir.join("p3.jpg");
        color::write_jpeg(&img, &q, 92, graineo_color::Space::DisplayP3).unwrap();
        assert!(sysdirs::vfs::read(&q).unwrap().ends_with(&[0xff, 0xd9]));
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }
}

#[path = "export_color.rs"]
pub mod color;
