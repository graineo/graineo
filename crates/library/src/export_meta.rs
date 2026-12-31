//! Metadata of exported images (JPEG, JPEG XL, WebP, TIFF, PNG): what goes into the file and a small writer that
//! works on every platform.
//!
//! - [`Shot`]: shooting data in neutral form (camera, lens, exposure, date). Sources: the X3F
//!   properties (ImageIO cannot read X3F), the EXIF of a JPEG, or the RAW decoder (filled by the caller).
//! - On macOS ImageIO writes the metadata ([`crate::imageio::write_metadata`]): it reads the
//!   original's EXIF (RAW, HEIC, JPEG …) and takes over only the fields allowed by [`allowed_tag`];
//!   [`Shot`] fills what ImageIO does not know.
//! - Without macOS [`write_own`] writes EXIF (camera block, location with the option "GPS") and XMP (copyright,
//!   personal fields) itself: JPEG APP1, PNG `eXIf`/`iTXt`, TIFF IFD0 + EXIF/GPS IFD appended to the file. The
//!   shooting data come from the original's header first ([`from_original`]), as ImageIO reads them on macOS.
//! - JPEG XL (all platforms): `Exif` and `xml ` boxes of the container ([`jxl_with`]). On macOS their content is
//!   what ImageIO writes for a JPEG (so exactly the fields of the JPEG export), elsewhere the own writer's.
//! - WebP (all platforms): `EXIF` and `XMP ` chunks of the extended format ([`webp_with`]), filled like JPEG XL.
//!
//! Never written: serial numbers of camera and lens, owner names, names of people.

use std::path::Path;

pub use crate::imageio_common::ExportFields;


use photo_meta::capture_detail::CaptureDetail;
use photo_meta::x3f_shot::text;

pub use photo_meta::date::{exif_date_from_secs, normalize_date};
pub use photo_meta::export_meta::{Prop, Shot};
#[cfg(test)]
use photo_meta::export_meta::{exposure_rational, rat, srat};

// shooting data of an X3F (shared with the engine, `photo_meta::x3f_shot`)
pub use photo_meta::x3f_shot::{shot_from_x3f, shot_from_x3f_props};

/// From the file header of any format the own reader knows (for platforms without ImageIO; see
/// [`crate::exif_header`]).
pub fn shot_from_header(path: &Path) -> Option<Shot> {
    shot_from_header_data(crate::exif_header::read(path)?)
}

fn shot_from_header_data(h: crate::exif_header::Header) -> Option<Shot> {
    let p = h.props;
    let s = Shot {
        make: text(p.maker.as_deref()),
        model: text(p.camera.as_deref()),
        lens_make: text(h.lens_make.as_deref()),
        lens: text(p.lens.as_deref()),
        date: p.capture.as_deref().and_then(normalize_date),
        date_detail: p.capture_detail,
        exposure_time: p.time,
        f_number: p.aperture,
        iso: p.iso.and_then(|v| u32::try_from(v).ok()),
        focal_length: p.focal,
        focal_length_35mm: h.focal_length_35mm,
        exposure_bias: h.exposure_bias,
        exposure_program: h.exposure_program,
    };
    (!s.is_empty()).then_some(s)
}

fn has_extension(p: &Path, exts: &[&str]) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Writes the metadata of an exported JPEG/JPEG XL/TIFF/PNG (the one entry point for the app and graineo-dev):
/// shooting data of `original` and copyright always; personal fields and location as `fields` says.
/// X3F: shooting data from the X3F properties. Returns: short report.
pub fn write(target: &Path, original: &Path, fields: &ExportFields) -> Result<String, String> {
    // never touch the original, whatever the caller passes (hard links and different spellings included)
    if same_file(target, original) {
        return Err("export target is the original photo".into());
    }
    let mut f = fields.clone();
    if has_extension(original, &["x3f", "x3i"]) {
        f.shot = shot_from_x3f(original).or(f.shot);
    } else if cfg!(not(target_os = "macos")) {
        from_original(original, &mut f);
    }
    if has_extension(target, &["jxl"]) {
        return write_jxl(target, original, &f);
    }
    if has_extension(target, &["webp"]) {
        return write_webp(target, original, &f);
    }
    let (w, h) = crate::imageio::properties(target).map(|e| (e.width.unwrap_or(0), e.height.unwrap_or(0))).unwrap_or((0, 0));
    let report = crate::imageio::write_metadata(target, original, w, h, &f)?;
    // TIFF: ImageIO puts the capture date only into XMP/Photoshop data, not into the EXIF block: add it there
    #[cfg(target_os = "macos")]
    if has_extension(target, &["tif", "tiff"]) {
        // … and it writes the pixel size as SHORT, which libtiff refuses ("Wrong data type 3 for PixelXDimension")
        let shot = crate::imageio::original_shot(original).unwrap_or_default().or(f.shot.clone());
        let data = std::fs::read(target).map_err(|e| e.to_string())?;
        if let Some(out) = tiff_exif_fix(&data, shot.date.as_deref().map(|d| (d, shot.date_detail)))? {
            replace_file(target, &out)?;
        }
        // … and no Artist/Copyright into IFD0: added there
        let data = std::fs::read(target).map_err(|e| e.to_string())?;
        let description = f.description.as_ref().filter(|_| f.personal);
        let texts: Vec<(u16, String)> = [(0x013B, &f.creator), (0x8298, &f.copyright), (0x010E, &description.cloned())].into_iter().filter_map(|(t, v)| Some((t, v.as_deref()?.trim().to_string()))).filter(|(_, v)| !v.is_empty()).collect();
        // … and drops dc:description from the XMP packet of a TIFF
        let xmp: Vec<(&str, &str)> = description.map(|d| ("dc:description", d.as_str())).into_iter().collect();
        if let Some(out) = tiff_ifd0_edit(&data, &texts, &xmp)? {
            replace_file(target, &out)?;
        }
    }
    // JPEG: ImageIO keeps EXIF Artist out of the EXIF block (only XMP dc:creator): added there
    #[cfg(target_os = "macos")]
    if has_extension(target, &["jpg", "jpeg"]) {
        let texts: Vec<(u16, String)> = [(0x013B, &f.creator), (0x8298, &f.copyright)].into_iter().filter_map(|(t, v)| Some((t, v.as_deref()?.trim().to_string()))).filter(|(_, v)| !v.is_empty()).collect();
        let data = std::fs::read(target).map_err(|e| e.to_string())?;
        if let Some(out) = jpeg_exif_texts(&data, &texts)? {
            replace_file(target, &out)?;
        }
    }
    // PNG: depending on the metadata, ImageIO writes only XMP or only the EXIF chunk; add what is missing
    #[cfg(target_os = "macos")]
    if has_extension(target, &["png"]) {
        let shot = crate::imageio::original_shot(original).unwrap_or_default().or(f.shot.clone());
        let own = OwnFields { fields: ExportFields { shot: Some(shot), ..f.clone() }, width: w, height: h };
        let data = std::fs::read(target).map_err(|e| e.to_string())?;
        let chunks = png_chunks(&data)?;
        let has_exif = chunks.iter().any(|(k, ..)| *k == b"eXIf");
        let has_xmp = chunks.iter().any(|(k, b, _)| *k == b"iTXt" && b.starts_with(PNG_XMP));
        let exif = (!has_exif).then(|| exif_block(&own));
        let xmp = if has_xmp { None } else { xmp_packet(&own) };
        if exif.is_some() || xmp.is_some() {
            let out = png_with(&data, exif.as_deref(), xmp.as_deref())?;
            replace_file(target, &out)?;
        }
    }
    Ok(report)
}

/// Without ImageIO: what the original's own header holds (read with [`crate::exif_header`]) comes first, as ImageIO's
/// reading of the original on macOS; the shooting data the caller knows (RAW decoder: lens from the makernote or the
/// lens database, e.g. ORF/PEF/RW2) fill the gaps. Before, the caller's data replaced the header entirely, so a
/// developed JPEG or RAW lost lens maker, 35 mm focal length, exposure bias and program. The location only with `gps`.
pub fn from_original(original: &Path, f: &mut ExportFields) {
    let Some(h) = crate::exif_header::read(original) else { return };
    let position = h.gps;
    let header = shot_from_header_data(h);
    f.shot = match header {
        Some(s) => Some(s.or(f.shot.take())),
        None => f.shot.take(),
    };
    if f.gps {
        f.position = position;
    }
}

/// Are `a` and `b` the same file on disk (same path after resolving, or the same inode)?
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(x), Ok(y)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return x.dev() == y.dev() && x.ino() == y.ino();
        }
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Replaces `target` by `data` via a side file ([`crate::files::write_atomic`]: waits briefly while another program
/// holds the file, as an image viewer does with a freshly exported JPEG on Windows).
fn replace_file(target: &Path, data: &[u8]) -> Result<(), String> {
    crate::files::write_atomic(target, data).map_err(|e| e.to_string())
}

/// Is an XMP tag (prefix:name) of the original allowed into the export? Shooting data only;
/// GPS only with `gps`. Serial numbers, owner names and everything personal stay out.
pub fn allowed_tag(path: &str, gps: bool) -> bool {
    const SHOOTING: &[&str] = &[
        "tiff:Make",
        "tiff:Model",
        "exif:ExposureTime",
        "exif:FNumber",
        "exif:ExposureProgram",
        "exif:ISOSpeedRatings",
        "exif:DateTimeOriginal",
        "exif:DateTimeDigitized",
        "exif:ShutterSpeedValue",
        "exif:ApertureValue",
        "exif:ExposureBiasValue",
        "exif:MaxApertureValue",
        "exif:MeteringMode",
        "exif:Flash",
        "exif:FocalLength",
        "exif:FocalLengthIn35mmFilm",
        // ImageIO's name for EXIF FocalLengthIn35mmFilm
        "exif:FocalLenIn35mmFilm",
        "exif:ExposureMode",
        "exif:WhiteBalance",
        "exif:SceneCaptureType",
        "exifEX:LensMake",
        "exifEX:LensModel",
        "exifEX:LensSpecification",
        "exifEX:PhotographicSensitivity",
        "exifEX:SensitivityType",
        "exifEX:RecommendedExposureIndex",
        "exifEX:OffsetTime",
        "exifEX:OffsetTimeOriginal",
        "exifEX:OffsetTimeDigitized",
        "aux:Lens",
        "aux:LensInfo",
    ];
    if SHOOTING.contains(&path) {
        return true;
    }
    gps && path.strip_prefix("exif:GPS").is_some()
}

// the own writer (all platforms, bytes only) lives in `photo_meta::meta_writer`; files are written here
pub use photo_meta::meta_writer::{is_jxl, is_webp, jxl_size, jxl_with, software, webp_size, webp_with};
use photo_meta::meta_writer::*;
pub use photo_meta::export_meta::OwnFields;

/// Metadata of an exported WebP: EXIF and XMP as chunks, without touching the image data.
fn write_webp(target: &Path, original: &Path, f: &ExportFields) -> Result<String, String> {
    let data = std::fs::read(target).map_err(|e| e.to_string())?;
    let (width, height) = webp_size(&data).ok_or("damaged WebP")?;
    let (exif, xmp, report) = container_metadata(target, original, f, width, height)?;
    let out = webp_with(&data, Some(&exif), xmp.as_deref())?;
    replace_file(target, &out)?;
    Ok(report)
}

/// Metadata of an exported JPEG XL: EXIF and XMP as boxes of the container, without touching the codestream.
fn write_jxl(target: &Path, original: &Path, f: &ExportFields) -> Result<String, String> {
    let data = std::fs::read(target).map_err(|e| e.to_string())?;
    let (width, height) = jxl_size(&data).ok_or("damaged JPEG XL")?;
    let (exif, xmp, report) = container_metadata(target, original, f, width, height)?;
    let out = jxl_with(&data, Some(&exif), xmp.as_deref())?;
    replace_file(target, &out)?;
    Ok(report)
}

/// EXIF block and XMP packet for a JPEG XL or WebP: on macOS ImageIO writes them into a small JPEG next to the
/// target (the same function and fields as for the JPEG export), they are taken from there.
#[cfg(target_os = "macos")]
fn container_metadata(target: &Path, original: &Path, f: &ExportFields, width: u32, height: u32) -> Result<(Vec<u8>, Option<String>, String), String> {
    let carrier = target.with_file_name(format!(".{}.metadata.jpg", target.file_name().unwrap_or_default().to_string_lossy()));
    let result = (|| {
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8)).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).map_err(|e| e.to_string())?;
        std::fs::write(&carrier, &jpeg).map_err(|e| e.to_string())?;
        let report = crate::imageio::write_metadata(&carrier, original, width, height, f)?;
        let (exif, xmp) = jpeg_app1(&std::fs::read(&carrier).map_err(|e| e.to_string())?);
        Ok((exif.ok_or("no EXIF written")?, xmp, report))
    })();
    let _ = std::fs::remove_file(&carrier);
    result
}

#[cfg(not(target_os = "macos"))]
fn container_metadata(_target: &Path, _original: &Path, f: &ExportFields, width: u32, height: u32) -> Result<(Vec<u8>, Option<String>, String), String> {
    let own = OwnFields { fields: f.clone(), width, height };
    Ok((exif_block(&own), xmp_packet(&own), own_report(&own)))
}

/// EXIF (TIFF block) and XMP packet from the APP1 segments of a JPEG.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn jpeg_app1(data: &[u8]) -> (Option<Vec<u8>>, Option<String>) {
    let (mut exif, mut xmp) = (None, None);
    let mut i = 2;
    while i + 4 <= data.len() && data[i] == 0xFF {
        let m = data[i + 1];
        if m == 0xDA || m == 0xD9 {
            break;
        }
        let end = (i + 2 + u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize).min(data.len());
        let body = &data[(i + 4).min(end)..end];
        if m == 0xE1 {
            if let Some(b) = body.strip_prefix(b"Exif\0\0") {
                exif.get_or_insert_with(|| b.to_vec());
            } else if let Some(b) = body.strip_prefix(XMP_ID) {
                xmp.get_or_insert_with(|| String::from_utf8_lossy(b).into_owned());
            }
        }
        i = end;
    }
    (exif, xmp)
}

/// TIFF with an EXIF IFD: DateTimeOriginal and DateTimeDigitized added with fraction and zone (if `date` and missing) and
/// PixelX/YDimension stored as LONG as EXIF asks (a copy of the EXIF IFD is appended, the pointer in IFD0 changed
/// in place; everything else stays where it is). None: nothing to do (no EXIF IFD, nothing missing or wrong).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn tiff_exif_fix(data: &[u8], date: Option<(&str, CaptureDetail)>) -> Result<Option<Vec<u8>>, String> {
    let le = match data.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return Err("not a TIFF".into()),
    };
    let e = Enc { le };
    let r16 = |o: usize| data.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let r32 = |o: usize| data.get(o..o + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let entries = |at: usize| -> Option<Vec<(usize, u16, u16, u32)>> {
        let n = r16(at)? as usize;
        (0..n).map(|k| { let p = at + 2 + 12 * k; Some((p, r16(p)?, r16(p + 2)?, r32(p + 4)?)) }).collect()
    };
    let at0 = r32(4).ok_or("damaged TIFF")? as usize;
    let ifd0 = entries(at0).ok_or("damaged TIFF")?;
    let Some(&(pointer_at, ..)) = ifd0.iter().find(|(_, t, ..)| *t == 0x8769) else { return Ok(None) };
    let exif_at = r32(pointer_at + 8).ok_or("damaged TIFF")? as usize;
    let exif = entries(exif_at).ok_or("damaged TIFF")?;
    let date = date.filter(|_| !exif.iter().any(|(_, t, ..)| *t == 0x9003));
    let short_size = |tag: u16, typ: u16, count: u32| matches!(tag, 0xA002 | 0xA003) && typ == 3 && count == 1;
    if date.is_none() && !exif.iter().any(|&(_, tag, typ, count)| short_size(tag, typ, count)) {
        return Ok(None);
    }
    let mut new: Vec<(u16, Val)> = exif
        .iter()
        .map(|&(p, tag, typ, count)| {
            if short_size(tag, typ, count) {
                return (tag, Val::Long(r16(p + 8).unwrap_or(0) as u32));
            }
            let mut b = [0u8; 4];
            b.copy_from_slice(&data[p + 8..p + 12]);
            (tag, Val::Keep(typ, count, b))
        })
        .collect();
    if let Some((date, detail)) = date {
        let own = date_entries(date, detail);
        new.retain(|(tag, _)| !own.iter().any(|(t, _)| t == tag));
        new.extend(own);
    }
    let mut out = data.to_vec();
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let new_at = out.len() as u32;
    let next = r32(exif_at + 2 + 12 * exif.len()).unwrap_or(0);
    out.extend_from_slice(&e.ifd(new, new_at, next));
    out[pointer_at + 8..pointer_at + 12].copy_from_slice(&e.u32(new_at));
    Ok(Some(out))
}

/// JPEG: the text tags added to IFD0 of the first APP1 EXIF segment ([`tiff_ifd0_texts`]); `None`: nothing to add
/// or no EXIF segment.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn jpeg_exif_texts(data: &[u8], texts: &[(u16, String)]) -> Result<Option<Vec<u8>>, String> {
    if texts.is_empty() || data.get(..2) != Some(&[0xFF, 0xD8]) {
        return Ok(None);
    }
    let mut pos = 2usize;
    while pos + 4 <= data.len() && data[pos] == 0xFF {
        let marker = data[pos + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        let Some(seg) = data.get(pos + 4..pos + 2 + len) else { break };
        if marker == 0xE1 && seg.starts_with(b"Exif\0\0") {
            let Some(tiff) = tiff_ifd0_texts(&seg[6..], texts)? else { return Ok(None) };
            let new_len = tiff.len() + 6 + 2;
            if new_len > 0xFFFF {
                return Ok(None);
            }
            let mut out = data[..pos].to_vec();
            out.extend_from_slice(&[0xFF, 0xE1]);
            out.extend_from_slice(&(new_len as u16).to_be_bytes());
            out.extend_from_slice(b"Exif\0\0");
            out.extend_from_slice(&tiff);
            out.extend_from_slice(&data[pos + 2 + len..]);
            return Ok(Some(out));
        }
        pos += 2 + len;
    }
    Ok(None)
}

/// TIFF: text tags (`texts`, ASCII) added to IFD0 where it has none of them: a new IFD0 with the old entries is
/// appended, the header points to it. `None`: nothing to add.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn tiff_ifd0_texts(data: &[u8], texts: &[(u16, String)]) -> Result<Option<Vec<u8>>, String> {
    tiff_ifd0_edit(data, texts, &[])
}

/// [`tiff_ifd0_texts`], and texts set in the XMP packet of IFD0 (tag 700) where it lacks them.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn tiff_ifd0_edit(data: &[u8], texts: &[(u16, String)], xmp_texts: &[(&str, &str)]) -> Result<Option<Vec<u8>>, String> {
    let le = match data.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return Err("not a TIFF".into()),
    };
    let e = Enc { le };
    let r16 = |o: usize| data.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let r32 = |o: usize| data.get(o..o + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let at0 = r32(4).ok_or("damaged TIFF")? as usize;
    let n = r16(at0).ok_or("damaged TIFF")? as usize;
    let old: Vec<(u16, u16, u32, [u8; 4])> = (0..n)
        .map(|k| {
            let p = at0 + 2 + 12 * k;
            let mut b = [0u8; 4];
            b.copy_from_slice(data.get(p + 8..p + 12)?);
            Some((r16(p)?, r16(p + 2)?, r32(p + 4)?, b))
        })
        .collect::<Option<_>>()
        .ok_or("damaged TIFF")?;
    let add: Vec<&(u16, String)> = texts.iter().filter(|(t, _)| !old.iter().any(|o| o.0 == *t)).collect();
    // the XMP packet: texts it lacks are set in it
    let packet = old.iter().find(|o| o.0 == 0x02BC).and_then(|&(_, typ, c, b)| {
        let at = if c <= 4 { return None } else { (if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }) as usize };
        let _ = typ;
        std::str::from_utf8(data.get(at..at + c as usize)?).ok().map(str::to_string)
    });
    let missing: Vec<(&str, Option<&str>)> = xmp_texts.iter().filter(|(n, _)| packet.as_deref().is_some_and(|p| crate::xmp::named_text(p, n).is_none())).map(|(n, v)| (*n, Some(*v))).collect();
    let new_packet = match (&packet, missing.is_empty()) {
        (Some(p), false) => crate::xmp::set_texts_in(p, &missing),
        _ => None,
    };
    if add.is_empty() && new_packet.is_none() {
        return Ok(None);
    }
    let mut new: Vec<(u16, Val)> = old.iter().filter(|o| new_packet.is_none() || o.0 != 0x02BC).map(|&(t, typ, c, b)| (t, Val::Keep(typ, c, b))).collect();
    if let Some(p) = new_packet {
        new.push((0x02BC, Val::Bytes(p.into_bytes())));
    }
    new.extend(add.into_iter().map(|(t, v)| (*t, Val::Ascii(v.clone()))));
    let mut out = data.to_vec();
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let new_at = out.len() as u32;
    let next = r32(at0 + 2 + 12 * n).unwrap_or(0);
    out.extend_from_slice(&e.ifd(new, new_at, next));
    out[4..8].copy_from_slice(&e.u32(new_at));
    Ok(Some(out))
}

/// Writes metadata into a finished JPEG/JPEG XL/PNG/TIFF without touching the image data (no recompression).
/// Writes to a side file first, then replaces the target. Returns: short report.
pub fn write_own(target: &Path, f: &OwnFields) -> Result<String, String> {
    let data = std::fs::read(target).map_err(|e| e.to_string())?;
    let out = with_metadata(&data, f)?;
    replace_file(target, &out)?;
    Ok(own_report(f))
}

/// [`write`] for an exported JPEG still in memory, where graineo writes the metadata itself (Windows, Linux): the JPEG
/// with its metadata and the report, the same bytes [`write`] leaves in the file, without reading the file back and
/// writing it a second time. `None` on macOS, where ImageIO writes the metadata into the file: write it first, then
/// [`write`].
pub fn jpeg_in_memory(data: &[u8], original: &Path, fields: &ExportFields) -> Option<Result<(Vec<u8>, String), String>> {
    if cfg!(target_os = "macos") {
        return None;
    }
    Some(own_jpeg(data, original, fields))
}

/// The own writer's part of [`jpeg_in_memory`] (also on macOS, for tests).
fn own_jpeg(data: &[u8], original: &Path, fields: &ExportFields) -> Result<(Vec<u8>, String), String> {
    let mut f = fields.clone();
    if has_extension(original, &["x3f", "x3i"]) {
        f.shot = shot_from_x3f(original).or(f.shot);
    } else {
        from_original(original, &mut f);
    }
    let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Jpeg).into_dimensions().unwrap_or((0, 0));
    let own = OwnFields { fields: f, width, height };
    Ok((with_metadata(data, &own)?, own_report(&own)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot() -> Shot {
        Shot {
            date_detail: Default::default(),
            make: Some("SIGMA".into()),
            model: Some("SIGMA DP2 Merrill".into()),
            lens_make: Some("SIGMA".into()),
            lens: Some("SIGMA 30mm f/2.8".into()),
            date: Some("2014:07:16 14:02:02".into()),
            exposure_time: Some(1.0 / 320.0),
            f_number: Some(7.1),
            iso: Some(100),
            focal_length: Some(30.0),
            focal_length_35mm: Some(45),
            exposure_bias: Some(-0.3),
            exposure_program: Some(2),
        }
    }

    /// Minimal reader for the tests: IFD0 + EXIF IFD of a TIFF block → (tag, text of the value).
    pub(crate) fn read_tags(t: &[u8]) -> Vec<(u16, String)> {
        let le = &t[..2] == b"II";
        let r16 = |o: usize| if le { u16::from_le_bytes([t[o], t[o + 1]]) } else { u16::from_be_bytes([t[o], t[o + 1]]) };
        let r32 = |o: usize| if le { u32::from_le_bytes([t[o], t[o + 1], t[o + 2], t[o + 3]]) } else { u32::from_be_bytes([t[o], t[o + 1], t[o + 2], t[o + 3]]) };
        let mut out = Vec::new();
        let mut todo = vec![r32(4) as usize];
        while let Some(at) = todo.pop() {
            for k in 0..r16(at) as usize {
                let p = at + 2 + 12 * k;
                let (tag, typ, count) = (r16(p), r16(p + 2), r32(p + 4) as usize);
                let size = count * match typ { 3 => 2, 4 => 4, 5 | 10 => 8, _ => 1 };
                let vo = if size <= 4 { p + 8 } else { r32(p + 8) as usize };
                let s = match typ {
                    2 => String::from_utf8_lossy(&t[vo..vo + count]).trim_end_matches('\0').to_string(),
                    3 => r16(vo).to_string(),
                    4 => r32(vo).to_string(),
                    5 => format!("{}/{}", r32(vo), r32(vo + 4)),
                    10 => format!("{}/{}", r32(vo) as i32, r32(vo + 4) as i32),
                    _ => String::from_utf8_lossy(&t[vo..vo + size.min(8)]).to_string(),
                };
                if tag == 0x8769 {
                    todo.push(r32(p + 8) as usize);
                }
                out.push((tag, s));
            }
        }
        out
    }

    pub(crate) fn tag(tags: &[(u16, String)], t: u16) -> Option<String> {
        tags.iter().find(|(k, _)| *k == t).map(|(_, v)| v.clone())
    }

    /// The camera block reads back field by field (round trip), date in EXIF form.
    #[test]
    fn exif_block_round_trip() {
        let f = OwnFields { fields: ExportFields { shot: Some(shot()), copyright: Some("© 2026 Test".into()), ..Default::default() }, width: 640, height: 480 };
        let t = read_tags(&exif_block(&f));
        assert_eq!(tag(&t, 0x010F).as_deref(), Some("SIGMA"));
        assert_eq!(tag(&t, 0x0110).as_deref(), Some("SIGMA DP2 Merrill"));
        assert_eq!(tag(&t, 0x0112).as_deref(), Some("1"));
        assert_eq!(tag(&t, 0x8298).as_deref(), Some("© 2026 Test"));
        assert_eq!(tag(&t, 0x829A).as_deref(), Some("1/320"));
        assert_eq!(tag(&t, 0x829D).as_deref(), Some("71/10"));
        assert_eq!(tag(&t, 0x8827).as_deref(), Some("100"));
        assert_eq!(tag(&t, 0x9003).as_deref(), Some("2014:07:16 14:02:02"));
        assert_eq!(tag(&t, 0x9204).as_deref(), Some("-3/10"));
        assert_eq!(tag(&t, 0x920A).as_deref(), Some("30/1"));
        assert_eq!(tag(&t, 0xA405).as_deref(), Some("45"));
        assert_eq!(tag(&t, 0xA434).as_deref(), Some("SIGMA 30mm f/2.8"));
        assert_eq!(tag(&t, 0xA002).as_deref(), Some("640"));
        assert!(tag(&t, 0x0131).unwrap().starts_with("graineo "));
        // never: serial numbers
        assert!(tag(&t, 0xA431).is_none() && tag(&t, 0xC62F).is_none() && tag(&t, 0xA435).is_none());
    }

    #[test]
    fn x3f_props_to_shot() {
        let p = x3f::PropList {
            pairs: [
                ("CAMMANUF", "SIGMA"),
                ("CAMMODEL", "SIGMA DP2 Merrill"),
                ("CAMSERIAL", "90406517"),
                ("TIME", "1405519322"),
                ("SHUTTER", "0.00301"),
                ("SH_DESC", "1/320"),
                ("APERTURE", "7.02501"),
                ("AP_DESC", "7.1"),
                ("ISO", "100"),
                ("FLENGTH", "30"),
                ("FLEQ35MM", "45"),
                ("EXPCOMP", "+0.30"),
                ("PMODE", "P"),
            ]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        };
        let s = shot_from_x3f_props(&p);
        assert_eq!(s.date.as_deref(), Some("2014:07:16 14:02:02"));
        assert_eq!(s.lens.as_deref(), Some("SIGMA 30mm f/2.8"));
        assert_eq!(s.f_number, Some(7.1));
        assert_eq!(s.iso, Some(100));
        assert_eq!(s.focal_length_35mm, Some(45));
        assert_eq!(s.exposure_bias, Some(0.3));
        assert_eq!(s.exposure_program, Some(2));
        assert_eq!(exposure_rational(s.exposure_time.unwrap()), (1, 320));
        // interchangeable lens (SD1): from the ranges; aperture range reversed in older models
        let p = x3f::PropList { pairs: vec![("CAMMODEL".into(), "SIGMA SD10".into()), ("LENSFRANGE".into(), "18 to 50".into()), ("LENSARANGE".into(), "22 to 2.8".into()), ("TIME".into(), "2017:02:06 11:55:24".into())] };
        let s = shot_from_x3f_props(&p);
        assert_eq!(s.lens.as_deref(), Some("18-50mm f/2.8"));
        assert_eq!(s.date.as_deref(), Some("2017:02:06 11:55:24"));
        let props = s.exif_properties();
        assert!(props.contains(&("DateTimeOriginal", Prop::Text("2017:02:06 11:55:24".to_string()))));
    }

    #[test]
    fn long_exposure_is_rational() {
        assert_eq!(exposure_rational(0.32421), (3, 10));
        assert_eq!(exposure_rational(2.5), (25, 10));
        assert_eq!(rat(2.8), (28, 10));
        assert_eq!(srat(-1.0 / 3.0), (-33, 100));
    }

    #[test]
    fn allowed_tags() {
        for p in ["tiff:Make", "exifEX:LensModel", "exif:DateTimeOriginal", "exif:FocalLengthIn35mmFilm"] {
            assert!(allowed_tag(p, false), "{p}");
        }
        for p in ["exifEX:BodySerialNumber", "aux:SerialNumber", "exifEX:LensSerialNumber", "aux:OwnerName", "exifEX:CameraOwnerName", "exif:GPSLatitude", "dc:subject", "xmp:Rating", "tiff:Artist", "photoshop:Headline", "Iptc4xmpExt:PersonInImage", "mwg-rs:Regions"] {
            assert!(!allowed_tag(p, false), "{p}");
        }
        assert!(allowed_tag("exif:GPSLatitude", true));
        assert!(!allowed_tag("exifEX:BodySerialNumber", true));
    }

    /// PNG by hand (signature, IHDR, IEND): enough for the chunk logic.
    fn png_bytes() -> Vec<u8> {
        let ihdr = [0, 0, 0, 4, 0, 0, 0, 3, 8, 2, 0, 0, 0];
        [&b"\x89PNG\r\n\x1a\n"[..], &png_chunk(b"IHDR", &ihdr), &png_chunk(b"IEND", &[])].concat()
    }

    /// The JPEG in memory gets the bytes the file writer leaves on disk (Windows/Linux export, one write).
    #[test]
    fn jpeg_in_memory_matches_the_file_writer() {
        let data = jpeg_bytes();
        let fields = ExportFields { copyright: Some("© test".into()), creator: Some("A".into()), shot: Some(shot()), ..Default::default() };
        let original = std::path::Path::new("/nonexistent/original.jpg");
        let (memory, report) = own_jpeg(&data, original, &fields).unwrap();
        let dir = std::env::temp_dir().join(format!("graineo-meta-mem-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("out.jpg");
        std::fs::write(&file, &data).unwrap();
        let file_report = write_own(&file, &OwnFields { fields, width: 16, height: 8 }).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), memory);
        assert_eq!(report, file_report);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn jpeg_bytes() -> Vec<u8> {
        let mut v = Vec::new();
        let img = image::RgbImage::from_pixel(16, 8, image::Rgb([120, 90, 60]));
        image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut v), image::ImageFormat::Jpeg).unwrap();
        v
    }

    fn app1_exif(j: &[u8]) -> Option<Vec<u8>> {
        let mut i = 2;
        while i + 4 <= j.len() && j[i] == 0xFF && j[i + 1] != 0xDA {
            let len = u16::from_be_bytes([j[i + 2], j[i + 3]]) as usize;
            let body = &j[i + 4..i + 2 + len];
            if j[i + 1] == 0xE1 && body.starts_with(b"Exif\0\0") {
                return Some(body[6..].to_vec());
            }
            i += 2 + len;
        }
        None
    }

    #[test]
    fn multiline_description_survives_export() {
        let d = "Bœuf / Cattle\nKingdom : Animalia\n\tSub & more";
        let fields = ExportFields { personal: true, description: Some(d.into()), ..Default::default() };
        let f = OwnFields { fields, width: 16, height: 8 };
        let x = xmp_packet(&f).unwrap();
        let out = jpeg_with(&jpeg_bytes(), &exif_block(&f), Some(&x)).unwrap();
        let s = String::from_utf8_lossy(&out).into_owned();
        // read back through the library's XMP reader: the line breaks stay
        assert_eq!(crate::xmp::named_text(&s, "dc:description").as_deref(), Some(d));
    }

    /// Every field given arrives in every format, also with a creator (ImageIO dropped label, country and more when the
    /// creator was given twice).
    #[test]
    fn a_creator_costs_no_other_field() {
        let d = std::env::temp_dir().join(format!("graineo-export-fields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::new(64, 48));
        let original = d.join("original.jpg");
        img.save(&original).unwrap();
        let fields = ExportFields {
            personal: true,
            stars: 3,
            label: "Rot".into(),
            keywords: vec!["Dom".into(), "Rhein".into()],
            title: Some("Titel".into()),
            description: Some("a < b".into()),
            creator: Some("Anna; Ben".into()),
            copyright: Some("© A".into()),
            texts: vec![
                ("xmpRights:UsageTerms", "privat".into()),
                ("photoshop:Instructions", "Anweisung".into()),
                ("Iptc4xmpCore:CiAdrCity", "Bonn".into()),
                ("Iptc4xmpCore:CiEmailWork", "a@example.org".into()),
                ("Iptc4xmpCore:Location", "Dom".into()),
                ("photoshop:City", "Köln".into()),
                ("photoshop:Country", "Deutschland".into()),
            ],
            ..Default::default()
        };
        for ext in ["jpg", "tif", "png"] {
            let p = d.join(format!("out.{ext}"));
            if ext == "tif" {
                let mut f = std::io::BufWriter::new(std::fs::File::create(&p).unwrap());
                tiff::encoder::TiffEncoder::new(&mut f).unwrap().write_image::<tiff::encoder::colortype::RGB8>(64, 48, &vec![0u8; 64 * 48 * 3]).unwrap();
            } else {
                img.save(&p).unwrap();
            }
            write(&p, &original, &fields).unwrap();
            let data = std::fs::read(&p).unwrap();
            let all = String::from_utf8_lossy(&data);
            let x = &all[all.rfind("<x:xmpmeta").unwrap()..];
            let x = &x[..x.find("</x:xmpmeta>").unwrap()];
            let mut want: Vec<(&str, &str)> = fields.texts.iter().map(|(n, v)| (*n, v.as_str())).collect();
            want.extend([("xmp:Label", "Rot"), ("dc:subject", "Dom; Rhein"), ("dc:title", "Titel"), ("dc:description", "a < b"), ("dc:creator", "Anna; Ben"), ("dc:rights", "© A"), ("xmp:Rating", "3")]);
            for (n, v) in want {
                assert_eq!(crate::xmp::named_text(x, n).as_deref(), Some(v), "{ext} {n}");
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn jpeg_keeps_image_and_gets_exif_and_xmp() {
        let j = jpeg_bytes();
        let fields = ExportFields { personal: true, stars: 4, keywords: vec!["Meer & Sand".into()], shot: Some(shot()), ..Default::default() };
        let f = OwnFields { fields, width: 16, height: 8 };
        let out = jpeg_with(&j, &exif_block(&f), xmp_packet(&f).as_deref()).unwrap();
        let t = read_tags(&app1_exif(&out).unwrap());
        assert_eq!(tag(&t, 0xA434).as_deref(), Some("SIGMA 30mm f/2.8"));
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("xmp:Rating=\"4\"") && s.contains("Meer &amp; Sand"));
        // image unchanged: decodes to the same pixels
        let a = image::load_from_memory(&j).unwrap().to_rgb8();
        let b = image::load_from_memory(&out).unwrap().to_rgb8();
        assert_eq!(a, b);
        // written twice: still one EXIF segment
        let again = jpeg_with(&out, &exif_block(&f), None).unwrap();
        assert_eq!(String::from_utf8_lossy(&again).matches("Exif\0\0").count(), 1);
        assert!(!String::from_utf8_lossy(&again).contains("xmp:Rating"));
    }

    /// Keywords with parents in dc:subject and the paths in lr:hierarchicalSubject (only when given).
    #[test]
    fn keyword_hierarchy_in_the_packet() {
        let fields = ExportFields { personal: true, keywords: vec!["Rom".into(), "Italien".into(), "Orte".into()], hierarchy: vec!["Orte|Italien|Rom".into()], ..Default::default() };
        let xmp = xmp_packet(&OwnFields { fields: fields.clone(), width: 1, height: 1 }).unwrap();
        assert!(xmp.contains("<rdf:li>Orte|Italien|Rom</rdf:li>") && xmp.contains("<lr:hierarchicalSubject>") && xmp.contains("<rdf:li>Italien</rdf:li>"));
        let back = crate::xmp::read_text(&xmp).unwrap();
        assert_eq!(back.keywords, vec!["Orte|Italien|Rom".to_string()], "read back: parents are no extra keywords");
        let plain = xmp_packet(&OwnFields { fields: ExportFields { hierarchy: Vec::new(), ..fields }, width: 1, height: 1 }).unwrap();
        assert!(!plain.contains("hierarchicalSubject"));
    }

    /// A huge title (Lightroom allows megabytes) neither removes the other metadata nor the copyright.
    #[test]
    fn huge_title_keeps_the_other_metadata() {
        let j = jpeg_bytes();
        let fields = ExportFields {
            personal: true,
            stars: 3,
            copyright: Some("© Test Person".into()),
            title: Some("T".repeat(200_000)),
            description: Some("D".repeat(100_000)),
            keywords: vec!["Meer".into(), "k".repeat(100_000)],
            shot: Some(shot()),
            ..Default::default()
        };
        let f = OwnFields { fields, width: 16, height: 8 };
        let xmp = xmp_packet(&f).unwrap();
        assert!(xmp.len() < 60_000, "{}", xmp.len());
        let out = jpeg_with(&j, &exif_block(&f), Some(&xmp)).unwrap();
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("xmp:Rating=\"3\"") && s.contains("Test Person") && s.contains("Meer"));
        assert_eq!(tag(&read_tags(&app1_exif(&out).unwrap()), 0xA434).as_deref(), Some("SIGMA 30mm f/2.8"));
        // an oversized packet loses only itself
        let huge = "x".repeat(70_000);
        let out = jpeg_with(&j, &exif_block(&f), Some(&huge)).unwrap();
        assert_eq!(tag(&read_tags(&app1_exif(&out).unwrap()), 0xA434).as_deref(), Some("SIGMA 30mm f/2.8"));
    }

    #[test]
    fn png_gets_exif_chunk() {
        let p = png_bytes();
        let f = OwnFields { fields: ExportFields { shot: Some(shot()), ..Default::default() }, width: 4, height: 3 };
        let out = png_with(&p, Some(&exif_block(&f)), None).unwrap();
        let at = out.windows(4).position(|w| w == b"eXIf").unwrap();
        let len = u32::from_be_bytes([out[at - 4], out[at - 3], out[at - 2], out[at - 1]]) as usize;
        let t = read_tags(&out[at + 4..at + 4 + len]);
        assert_eq!(tag(&t, 0x0110).as_deref(), Some("SIGMA DP2 Merrill"));
        assert_eq!(crc32(&[b"IEND"]), 0xAE42_6082);
    }

    #[test]
    fn tiff_gets_new_ifd0_and_keeps_old_entries() {
        // little TIFF by hand: 2×1 RGB 8 bit, one strip
        let e = Enc { le: false };
        let pixels = [1u8, 2, 3, 4, 5, 6];
        let entries = vec![
            (256, Val::Short(2)),
            (257, Val::Short(1)),
            (262, Val::Short(2)),
            (273, Val::Long(8)),
            (277, Val::Short(3)),
            (278, Val::Short(1)),
            (279, Val::Long(6)),
            (0x0131, Val::Ascii("alt".into())),
        ];
        let mut t = b"MM\0*".to_vec();
        t.extend_from_slice(&e.u32(14));
        t.extend_from_slice(&pixels);
        t.extend_from_slice(&e.ifd(entries.clone(), 14, 0));
        let f = OwnFields { fields: ExportFields { shot: Some(shot()), copyright: Some("C".into()), ..Default::default() }, width: 2, height: 1 };
        let out = tiff_with(&t, &f, xmp_packet(&f).as_deref()).unwrap();
        let tags = read_tags(&out);
        assert_eq!(tag(&tags, 256).as_deref(), Some("2"));
        assert_eq!(tag(&tags, 273).as_deref(), Some("8"));
        assert!(tag(&tags, 0x0131).unwrap().starts_with("graineo"));
        assert_eq!(tag(&tags, 0x9003).as_deref(), Some("2014:07:16 14:02:02"));
        assert_eq!(&out[8..14], &pixels);
        assert!(tag(&tags, 0x02BC).is_some());
        // a TIFF whose EXIF block lacks the date (as ImageIO writes it) gets it, the rest stays
        let no_date = OwnFields { fields: ExportFields { shot: Some(Shot { date: None, ..shot() }), ..Default::default() }, width: 2, height: 1 };
        let t2 = tiff_with(&t, &no_date, None).unwrap();
        assert_eq!(tag(&read_tags(&t2), 0x9003), None);
        let t3 = tiff_exif_fix(&t2, Some(("2014:07:16 14:02:02", CaptureDetail::default()))).unwrap().unwrap();
        let tags = read_tags(&t3);
        assert_eq!(tag(&tags, 0x9003).as_deref(), Some("2014:07:16 14:02:02"));
        assert_eq!(tag(&tags, 0xA434).as_deref(), Some("SIGMA 30mm f/2.8"));
        assert_eq!(&t3[8..14], &pixels);
        assert!(tiff_exif_fix(&t3, Some(("2014:07:16 14:02:02", CaptureDetail::default()))).unwrap().is_none());
        assert!(tiff_exif_fix(&t3, None).unwrap().is_none());

        // ImageIO writes PixelX/YDimension as SHORT: rewritten as LONG with the same value, the date not needed
        let mut s = b"MM\0*".to_vec();
        s.extend_from_slice(&e.u32(14));
        s.extend_from_slice(&pixels);
        let exif_at = s.len() as u32;
        s.extend_from_slice(&e.ifd(vec![(0xA002, Val::Short(2)), (0xA003, Val::Short(1))], exif_at, 0));
        let ifd0_at = s.len() as u32;
        let mut ifd0 = entries.clone();
        ifd0.push((0x8769, Val::Long(exif_at)));
        s.extend_from_slice(&e.ifd(ifd0, ifd0_at, 0));
        s[4..8].copy_from_slice(&e.u32(ifd0_at));
        let types = |d: &[u8]| -> Vec<(u16, u16)> {
            let r16 = |o: usize| u16::from_be_bytes([d[o], d[o + 1]]);
            let r32 = |o: usize| u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) as usize;
            let ifd = |at: usize| (0..r16(at) as usize).map(move |k| at + 2 + 12 * k);
            let ptr = ifd(r32(4)).find(|&p| r16(p) == 0x8769).unwrap();
            ifd(r32(ptr + 8)).map(|p| (r16(p), r16(p + 2))).collect()
        };
        assert_eq!(types(&s), vec![(0xA002, 3), (0xA003, 3)]);
        let fixed = tiff_exif_fix(&s, None).unwrap().unwrap();
        assert_eq!(types(&fixed), vec![(0xA002, 4), (0xA003, 4)]);
        let tags = read_tags(&fixed);
        assert_eq!((tag(&tags, 0xA002).as_deref(), tag(&tags, 0xA003).as_deref()), (Some("2"), Some("1")));
        assert!(tiff_exif_fix(&fixed, None).unwrap().is_none());
    }

    /// A JPEG XL file of `w` × `h` (lossless, 8 bit) from the encoder of the export.
    fn jxl_bytes(w: usize, h: usize) -> Vec<u8> {
        let px: Vec<u8> = (0..w * h * 3).map(|i| (i * 37 % 251) as u8).collect();
        jixel::encode_image(&px, w, h, &jixel::EncodeConfig::default().with_lossless(true).with_speed(jixel::Speed::Fastest)).unwrap()
    }

    fn jxl_pixels(b: &[u8]) -> Vec<f32> {
        let img = jxl_oxide::JxlImage::builder().read(std::io::Cursor::new(b)).unwrap();
        img.render_frame(0).unwrap().image_all_channels().buf().to_vec()
    }

    /// Bare codestream of a JPEG XL file (as some encoders write it).
    fn bare(b: &[u8]) -> Vec<u8> {
        if b.starts_with(JXL_CODESTREAM) {
            return b.to_vec();
        }
        jxl_boxes(b).unwrap().iter().find(|(k, ..)| k == b"jxlc").map(|(_, body, _)| body.to_vec()).expect("jxlc box")
    }

    #[test]
    fn jxl_size_from_the_codestream() {
        // small (multiples of 8), the fixed ratios and free sizes in every coding range
        for (w, h) in [(1, 1), (8, 8), (16, 24), (40, 30), (64, 36), (300, 200), (513, 7), (9000, 2), (2, 300_000)] {
            let b = jxl_bytes(w, h);
            assert_eq!(jxl_size(&b), Some((w as u32, h as u32)), "{w}×{h}");
            assert_eq!(jxl_size(&bare(&b)), Some((w as u32, h as u32)), "{w}×{h} bare");
        }
        assert_eq!(jxl_size(b"\xFF\x0A"), None);
        assert_eq!(jxl_size(&jpeg_bytes()), None);
    }

    /// EXIF and XMP as boxes, the codestream unchanged, from a bare codestream and from a container; written
    /// twice: still one box of each kind.
    #[test]
    fn jxl_gets_exif_and_xmp_boxes() {
        let fields = ExportFields { personal: true, stars: 4, keywords: vec!["Meer & Sand".into()], shot: Some(shot()), copyright: Some("© 2026 Test".into()), ..Default::default() };
        let f = OwnFields { fields, width: 40, height: 30 };
        let container = jxl_bytes(40, 30);
        for data in [bare(&container), container.clone()] {
            let pixels = jxl_pixels(&data);
            let out = jxl_with(&data, Some(&exif_block(&f)), xmp_packet(&f).as_deref()).unwrap();
            let out = jxl_with(&out, Some(&exif_block(&f)), xmp_packet(&f).as_deref()).unwrap();
            let boxes = jxl_boxes(&out).unwrap();
            let kinds: Vec<[u8; 4]> = boxes.iter().map(|(k, ..)| *k).collect();
            assert_eq!(kinds.iter().filter(|k| *k == b"Exif").count(), 1, "{kinds:?}");
            assert_eq!(kinds.iter().filter(|k| *k == b"xml ").count(), 1);
            assert_eq!(&kinds[..2], &[*b"JXL ", *b"ftyp"]);
            let exif = boxes.iter().find(|(k, ..)| k == b"Exif").unwrap().1;
            let t = read_tags(&exif[4..]);
            assert_eq!(tag(&t, 0x0110).as_deref(), Some("SIGMA DP2 Merrill"));
            assert_eq!(tag(&t, 0x9003).as_deref(), Some("2014:07:16 14:02:02"));
            assert_eq!(tag(&t, 0x8298).as_deref(), Some("© 2026 Test"));
            assert_eq!(tag(&t, 0xA002).as_deref(), Some("40"));
            let xmp = String::from_utf8_lossy(boxes.iter().find(|(k, ..)| k == b"xml ").unwrap().1).into_owned();
            assert!(xmp.contains("xmp:Rating=\"4\"") && xmp.contains("Meer &amp; Sand"));
            // the reference decoder sees the same image and the metadata boxes
            assert_eq!(jxl_pixels(&out), pixels);
            assert_eq!(jxl_size(&out), Some((40, 30)));
            // without personal fields: the XMP box goes, the EXIF box is replaced
            let shooting = OwnFields { fields: ExportFields { shot: Some(shot()), ..Default::default() }, width: 40, height: 30 };
            let out = jxl_with(&out, Some(&exif_block(&shooting)), None).unwrap();
            assert_eq!(jxl_boxes(&out).unwrap().iter().filter(|(k, ..)| k == b"Exif").count(), 1);
            assert_eq!(jxl_pixels(&out), pixels);
        }
        assert!(jxl_with(&jpeg_bytes(), None, None).is_err());
    }

    /// A WebP file of `w` × `h` (lossless, simple format without `VP8X`) and its pixels.
    fn webp_bytes(w: u32, h: u32) -> (Vec<u8>, Vec<u8>) {
        let px: Vec<u8> = (0..w * h * 3).map(|i| (i * 37 % 251) as u8).collect();
        let mut out = Vec::new();
        image_webp::WebPEncoder::new(&mut out).encode(&px, w, h, image_webp::ColorType::Rgb8).unwrap();
        (out, px)
    }

    fn webp_pixels(b: &[u8]) -> (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>) {
        let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(b)).unwrap();
        let icc = d.icc_profile().unwrap();
        let exif = d.exif_metadata().unwrap();
        let xmp = d.xmp_metadata().unwrap();
        let mut buf = vec![0u8; d.output_buffer_size().unwrap()];
        d.read_image(&mut buf).unwrap();
        (buf, icc, exif, xmp)
    }

    /// Writing metadata with the original as target is refused and leaves the file byte for byte (also via a hard
    /// link or a path with `..`).
    #[test]
    fn write_refuses_the_original_as_target() {
        let dir = std::env::temp_dir().join(format!("graineo-meta-same-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let orig = dir.join("photo.jpg");
        std::fs::write(&orig, b"original bytes").unwrap();
        let link = dir.join("link.jpg");
        let _ = std::fs::remove_file(&link);
        std::fs::hard_link(&orig, &link).unwrap();
        let f = ExportFields::default();
        for target in [orig.clone(), dir.join("sub/../photo.jpg"), link.clone()] {
            assert!(write(&target, &orig, &f).is_err(), "{}", target.display());
        }
        assert_eq!(std::fs::read(&orig).unwrap(), b"original bytes");
        assert!(!same_file(&orig, &dir.join("other.jpg")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fuzz-style: truncated and bit-flipped WebP files never panic in size reading or metadata writing; what comes
    /// out is again a readable RIFF/WEBP container.
    #[test]
    fn damaged_webp_never_panics() {
        let (good, _) = webp_bytes(23, 17);
        let with = webp_with(&good, Some(b"Exif\0\0MM"), Some("<x/>")).unwrap();
        let mut state = 0x2545_f491_u32;
        let mut rnd = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        for base in [&good, &with] {
            for cut in 0..base.len() {
                let d = &base[..cut];
                let _ = webp_size(d);
                let _ = webp_with(d, Some(b"Exif"), None);
            }
            for _ in 0..3000 {
                let mut d = base.clone();
                for _ in 0..1 + rnd() % 4 {
                    let i = rnd() as usize % d.len();
                    d[i] ^= 1 << (rnd() % 8);
                }
                let _ = webp_size(&d);
                if let Ok(out) = webp_with(&d, Some(b"Exif"), Some("<x/>")) {
                    assert!(is_webp(&out));
                    assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()) as usize + 8, out.len());
                }
            }
        }
    }

    /// A `VP8 ` chunk with a 0 × 0 frame header is damaged: no size, and adding metadata fails instead of writing a
    /// canvas of 2^24 × 2^24 (underflow of `width - 1`).
    #[test]
    fn webp_zero_size_is_damaged() {
        let mut body = vec![0u8; 10];
        body[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        let mut data = b"RIFF".to_vec();
        data.extend_from_slice(&(4 + 8 + 10u32).to_le_bytes());
        data.extend_from_slice(b"WEBP");
        data.extend(webp_chunk(b"VP8 ", &body));
        assert_eq!(webp_size(&data), None);
        assert!(webp_with(&data, Some(b"Exif"), None).is_err());
    }

    /// EXIF and XMP as chunks of the extended format, the image unchanged; written twice: still one of each; an ICC
    /// chunk stays in front of the image.
    #[test]
    fn webp_gets_exif_and_xmp_chunks() {
        let fields = ExportFields { personal: true, stars: 4, keywords: vec!["Meer & Sand".into()], shot: Some(shot()), copyright: Some("© 2026 Test".into()), ..Default::default() };
        let f = OwnFields { fields, width: 41, height: 29 };
        let (simple, px) = webp_bytes(41, 29);
        assert_eq!(webp_size(&simple), Some((41, 29)));
        // with an ICC chunk (as the export writes it): VP8X + ICCP + image
        let image = webp_chunks(&simple).unwrap().into_iter().find(|(k, ..)| k == b"VP8L").unwrap().2.to_vec();
        let mut body = b"WEBP".to_vec();
        body.extend(webp_chunk(b"VP8X", &[0x20, 0, 0, 0, 40, 0, 0, 28, 0, 0]));
        body.extend(webp_chunk(b"ICCP", b"fake icc profile"));
        body.extend(image);
        let mut extended = b"RIFF".to_vec();
        extended.extend_from_slice(&(body.len() as u32).to_le_bytes());
        extended.extend(body);
        for (data, icc) in [(simple, None), (extended, Some(b"fake icc profile".to_vec()))] {
            let out = webp_with(&data, Some(&exif_block(&f)), xmp_packet(&f).as_deref()).unwrap();
            let out = webp_with(&out, Some(&exif_block(&f)), xmp_packet(&f).as_deref()).unwrap();
            let kinds: Vec<[u8; 4]> = webp_chunks(&out).unwrap().iter().map(|(k, ..)| *k).collect();
            assert_eq!(kinds.iter().filter(|k| *k == b"EXIF").count(), 1, "{kinds:?}");
            assert_eq!(kinds.iter().filter(|k| *k == b"XMP ").count(), 1);
            assert_eq!(kinds[0], *b"VP8X");
            assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()) as usize + 8, out.len());
            let (pixels, read_icc, exif, xmp) = webp_pixels(&out);
            assert_eq!(pixels, px);
            assert_eq!(read_icc, icc);
            let t = read_tags(&exif.expect("EXIF chunk"));
            assert_eq!(tag(&t, 0x0110).as_deref(), Some("SIGMA DP2 Merrill"));
            assert_eq!(tag(&t, 0x9003).as_deref(), Some("2014:07:16 14:02:02"));
            assert_eq!(tag(&t, 0x8298).as_deref(), Some("© 2026 Test"));
            let xmp = String::from_utf8(xmp.expect("XMP chunk")).unwrap();
            assert!(xmp.contains("xmp:Rating=\"4\"") && xmp.contains("Meer &amp; Sand"));
            // without personal fields: the XMP chunk stays only if not replaced; EXIF replaced
            let shooting = OwnFields { fields: ExportFields { shot: Some(shot()), ..Default::default() }, width: 41, height: 29 };
            let again = webp_with(&out, Some(&exif_block(&shooting)), None).unwrap();
            assert_eq!(webp_chunks(&again).unwrap().iter().filter(|(k, ..)| k == b"EXIF").count(), 1);
            assert_eq!(webp_pixels(&again).0, px);
        }
        assert!(webp_with(&jpeg_bytes(), None, None).is_err());
    }

    /// The export entry point on a .webp: shooting data of the original in the EXIF chunk.
    #[test]
    fn write_puts_the_shooting_data_into_a_webp() {
        let dir = std::env::temp_dir().join(format!("graineo-webp-meta-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("camera.jpg");
        let shot = Shot { make: Some("FUJIFILM".into()), model: Some("X-T5".into()), date: Some("2025:06:01 10:20:30".into()), f_number: Some(1.4), ..Default::default() };
        std::fs::write(&original, jpeg_bytes()).unwrap();
        write_own(&original, &OwnFields { fields: ExportFields { shot: Some(shot.clone()), ..Default::default() }, width: 16, height: 8 }).unwrap();
        let target = dir.join("export.webp");
        std::fs::write(&target, webp_bytes(64, 48).0).unwrap();
        let fields = ExportFields { personal: true, stars: 3, shot: Some(shot), copyright: Some("C".into()), ..Default::default() };
        write(&target, &original, &fields).unwrap();
        let (_, _, exif, xmp) = webp_pixels(&std::fs::read(&target).unwrap());
        let t = read_tags(&exif.expect("EXIF chunk"));
        assert_eq!(tag(&t, 0x010F).as_deref(), Some("FUJIFILM"));
        assert_eq!(tag(&t, 0x0110).as_deref(), Some("X-T5"));
        assert_eq!(tag(&t, 0x9003).as_deref(), Some("2025:06:01 10:20:30"));
        assert_eq!(tag(&t, 0xA002).as_deref(), Some("64"));
        let xmp = String::from_utf8(xmp.expect("XMP chunk")).unwrap();
        assert!(xmp.contains("Rating") && xmp.contains('3'), "{xmp}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The export entry point on a .jxl: metadata of the original in the boxes, on macOS through ImageIO (as for the
    /// JPEG export), elsewhere through the own writer.
    #[test]
    fn write_puts_the_shooting_data_into_a_jxl() {
        let dir = std::env::temp_dir().join(format!("graineo-jxl-meta-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("camera.jpg");
        let shot = Shot { make: Some("FUJIFILM".into()), model: Some("X-T5".into()), date: Some("2025:06:01 10:20:30".into()), f_number: Some(1.4), ..Default::default() };
        std::fs::write(&original, jpeg_bytes()).unwrap();
        write_own(&original, &OwnFields { fields: ExportFields { shot: Some(shot.clone()), ..Default::default() }, width: 16, height: 8 }).unwrap();
        let target = dir.join("export.jxl");
        let data = jxl_bytes(64, 48);
        std::fs::write(&target, &data).unwrap();
        let fields = ExportFields { personal: true, stars: 3, shot: Some(shot), copyright: Some("C".into()), ..Default::default() };
        write(&target, &original, &fields).unwrap();
        let out = std::fs::read(&target).unwrap();
        let boxes = jxl_boxes(&out).unwrap();
        let exif = boxes.iter().find(|(k, ..)| k == b"Exif").expect("Exif box").1;
        let t = read_tags(&exif[4..]);
        assert_eq!(tag(&t, 0x010F).as_deref(), Some("FUJIFILM"));
        assert_eq!(tag(&t, 0x0110).as_deref(), Some("X-T5"));
        assert_eq!(tag(&t, 0x9003).as_deref(), Some("2025:06:01 10:20:30"));
        assert_eq!(tag(&t, 0xA002).as_deref(), Some("64"));
        assert_eq!(tag(&t, 0xA003).as_deref(), Some("48"));
        assert_eq!(tag(&t, 0x0112).as_deref(), Some("1"));
        let xmp = String::from_utf8_lossy(boxes.iter().find(|(k, ..)| k == b"xml ").expect("xml box").1).into_owned();
        assert!(xmp.contains("Rating") && xmp.contains('3'), "{xmp}");
        assert_eq!(jxl_pixels(&out), jxl_pixels(&data));
        // nothing left next to the file (carrier JPEG, side file)
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn tiny_jpeg(path: &Path) {
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 8, image::Rgb([90, 120, 150]))).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        std::fs::write(path, jpeg).unwrap();
    }

    /// The way of the platforms without ImageIO (Windows, Linux), run on every platform: a developed photo whose
    /// decoder knows only part of the shooting data (as rawdev for a JPEG or a RAW) keeps everything the original's
    /// header holds, the decoder fills the gaps (lens of ORF/PEF/RW2 from the makernote), and the location is written
    /// only with the option on. Before, the decoder's data replaced the header: lens maker, 35 mm focal length, exposure
    /// bias and program were lost, and the location never came along.
    #[test]
    fn own_way_takes_the_original_header_first() {
        let dir = std::env::temp_dir().join(format!("graineo-meta-original-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("camera.jpg");
        tiny_jpeg(&original);
        let at_camera = OwnFields { fields: ExportFields { shot: Some(Shot { lens: None, ..shot() }), gps: true, position: Some((48.1, -11.5)), ..Default::default() }, width: 16, height: 8 };
        write_own(&original, &at_camera).unwrap();
        // what the RAW decoder reports: camera and exposure, no lens maker/35 mm/bias/program, but a lens name
        let decoder = Shot { make: Some("SIGMA".into()), model: Some("SIGMA DP2 Merrill".into()), lens: Some("30mm F2.8 (makernote)".into()), f_number: Some(7.1), ..Default::default() };
        for gps in [true, false] {
            let mut f = ExportFields { shot: Some(decoder.clone()), gps, ..Default::default() };
            from_original(&original, &mut f);
            let s = f.shot.clone().unwrap();
            assert_eq!(s.lens_make.as_deref(), Some("SIGMA"));
            assert_eq!(s.focal_length_35mm, Some(45));
            assert_eq!(s.exposure_bias, Some(-0.3));
            assert_eq!(s.exposure_program, Some(2));
            assert_eq!(s.date.as_deref(), Some("2014:07:16 14:02:02"));
            // the header has no lens name: the decoder's
            assert_eq!(s.lens.as_deref(), Some("30mm F2.8 (makernote)"));
            let target = dir.join(format!("export-{gps}.jpg"));
            tiny_jpeg(&target);
            write_own(&target, &OwnFields { fields: f, width: 16, height: 8 }).unwrap();
            let h = crate::exif_header::read(&target).unwrap();
            assert_eq!(h.lens_make.as_deref(), Some("SIGMA"));
            assert_eq!(h.focal_length_35mm, Some(45));
            assert_eq!(h.exposure_bias, Some(-0.3));
            assert_eq!(h.exposure_program, Some(2));
            assert_eq!(h.props.lens.as_deref(), Some("30mm F2.8 (makernote)"));
            match h.gps {
                Some((lat, lon)) => {
                    assert!(gps);
                    assert!((lat - 48.1).abs() < 1e-6 && (lon + 11.5).abs() < 1e-6, "{lat} {lon}");
                }
                None => assert!(!gps),
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The location also goes into an exported TIFF (own GPS IFD next to the EXIF IFD), readable again.
    #[test]
    fn tiff_and_png_carry_the_location() {
        let dir = std::env::temp_dir().join(format!("graineo-meta-gps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = OwnFields { fields: ExportFields { shot: Some(shot()), gps: true, position: Some((-33.856, 151.215)), ..Default::default() }, width: 4, height: 3 };
        // little TIFF by hand (4×3 RGB 8 bit, one strip) and a PNG
        let e = Enc { le: true };
        let entries = vec![(256, Val::Short(4)), (257, Val::Short(3)), (262, Val::Short(2)), (273, Val::Long(8)), (277, Val::Short(3)), (278, Val::Short(3)), (279, Val::Long(36))];
        let mut tiff = b"II*\0".to_vec();
        tiff.extend_from_slice(&e.u32(44));
        tiff.extend_from_slice(&[7u8; 36]);
        tiff.extend_from_slice(&e.ifd(entries, 44, 0));
        std::fs::write(dir.join("a.tif"), &tiff).unwrap();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 3, image::Rgb([10, 20, 30]))).save_with_format(dir.join("a.png"), image::ImageFormat::Png).unwrap();
        for name in ["a.tif", "a.png"] {
            let p = dir.join(name);
            write_own(&p, &f).unwrap();
            let h = crate::exif_header::read(&p).unwrap_or_else(|| panic!("{name}"));
            let (lat, lon) = h.gps.unwrap_or_else(|| panic!("{name}: no location"));
            assert!((lat + 33.856).abs() < 1e-6 && (lon - 151.215).abs() < 1e-6, "{name}: {lat} {lon}");
            assert_eq!(h.props.camera.as_deref(), Some("SIGMA DP2 Merrill"), "{name}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// The XMP packet of the own writer (tests of other modules).
#[cfg(test)]
pub(crate) fn xmp_packet_for_tests(f: &OwnFields) -> Option<String> {
    xmp_packet(f)
}
