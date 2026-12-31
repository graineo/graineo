//! Shooting data from the header of a photo file (camera, lens, aperture, focal length, ISO, exposure time, capture
//! time, pixel size) without the system image reader: the readers of one file, shared by the library and the
//! engine (the browser version has no library; its engine reads the headers of a folder, `engine::Job::ReadHeaders`).
//!
//! X3F: the embedded JPEG's EXIF; other formats: the platform-independent EXIF reader (`photo_meta::exif_header`) and,
//! for RAWs it does not know, the RAW decoder's metadata (only the file start is read).

use std::path::Path;

use photo_meta::capture_detail::{resolve, CaptureDetail, Stamp};

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Capture {
    pub camera: Option<String>,
    /// EXIF Make (import by camera, [`crate::camera_names`])
    pub maker: Option<String>,
    pub lens: Option<String>,
    pub aperture: Option<f64>,
    pub focal: Option<f64>,
    pub iso: Option<i64>,
    pub time: Option<f64>,
    pub capture: Option<String>,
    /// fraction of the second and time zone of `capture`
    #[serde(default)]
    pub capture_detail: CaptureDetail,
    /// image size (unrotated); X3F from the file, on the Mac the other formats from ImageIO (`library::exif`), else with the preview
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// EXIF orientation 1–8 of the file
    pub orientation: Option<u32>,
}


pub fn read_own(path: &Path, format: &str) -> Option<Capture> {
    if format == "X3F" || format == "X3I" {
        // the small preview carries no EXIF data, the large one does: the large one first (saves one access on the NAS)
        let size = x3f::read_image_size(path);
        let e = [true, false].into_iter().find_map(|large| x3f::exif::parse_jpeg_exif(&x3f::read_embedded_jpeg_up_to(path, large, 128 * 1024).ok()?));
        let Some(e) = e else {
            // SD9 and SD10 embed no JPEG: their shooting data stand in the property list of the file
            let c = photo_meta::sigma_lens::read_props(path).map(|p| capture_of_props(&p)).unwrap_or_default();
            let c = Capture { width: size.map(|s| s.0), height: size.map(|s| s.1), ..c };
            return (c != Capture::default()).then_some(c);
        };
        // the lens as the development names it (PROP of the SD cameras, EXIF LensModel of the sd Quattro); the fixed
        // lenses of the DP cameras come from the table by camera name (`add_fixed_lens`)
        let lens = photo_meta::sigma_lens::read_foveon_lens_with(path, Some(&e)).and_then(|l| l.lens);
        return Some(Capture {
            // no camera that writes X3F names a fraction or a zone
            capture_detail: CaptureDetail::default(),
            width: size.map(|s| s.0),
            height: size.map(|s| s.1),
            camera: e.model,
            maker: e.make,
            lens,
            aperture: e.f_number,
            focal: e.focal_length,
            iso: e.iso.map(|v| v as i64),
            time: e.exposure_time,
            capture: e.date_time.as_deref().and_then(date),
            orientation: e.orientation.map(u32::from).filter(|o| (1..=8).contains(o)),
        });
    }
    // macOS: ImageIO (see `read`); elsewhere the own header reader (same fields, see `exif_header`)
    let e = photo_meta::exif_header::properties(path).or_else(|| photo_meta::formats::is_raw(format).then(|| rawler_properties(path)).flatten())?;
    Some(capture_of(e, path, format))
}


/// Shooting data from the property list of an X3F (what the cameras before the DP/SD15 generation write instead
/// of an EXIF block).
fn capture_of_props(p: &x3f::PropList) -> Capture {
    let shot = photo_meta::x3f_shot::shot_from_x3f_props(p);
    let model = shot.model.clone().unwrap_or_default();
    Capture {
        lens: photo_meta::sigma_lens::interchangeable(&model).then(|| photo_meta::sigma_lens::lens_from_props(p)).flatten(),
        camera: shot.model,
        maker: shot.make,
        aperture: shot.f_number,
        focal: shot.focal_length,
        iso: shot.iso.map(i64::from),
        time: shot.exposure_time,
        capture: shot.date.as_deref().and_then(date),
        ..Capture::default()
    }
}

pub fn capture_of(e: photo_meta::image::Properties, path: &Path, format: &str) -> Capture {
    // EXIF name, then the table of fixed-lens cameras (no file access), then what the makernote says
    let lens = e.lens.or_else(|| photo_meta::fixed_lens::fixed_lens_of(e.maker.as_deref().unwrap_or(""), e.camera.as_deref()?).map(str::to_string));
    let lens = lens.or_else(|| unnamed_lens(path, format, e.maker.as_deref(), e.camera.as_deref()));
    Capture { camera: e.camera, maker: e.maker, lens, aperture: e.aperture, focal: e.focal, iso: e.iso, time: e.time, capture: e.capture, capture_detail: e.capture_detail, width: None, height: None, orientation: e.orientation.filter(|o| (1..=8).contains(o)) }
}

/// The lens of a file whose EXIF block names none, best source first:
/// 1. a lens ID resolved by the lens database (RAWs: the decoder's makernote reader; Pentax and Ricoh camera JPEGs:
///    the K-mount ID), which gives the product name;
/// 2. the makernote's own words (`photo_meta::exif_header`: a name as text or the focal range and apertures);
/// 3. the XMP packet a RAW converter embedded (`aux:Lens`).
/// Nothing is guessed: an unknown or ambiguous ID gives no name.
fn unnamed_lens(path: &Path, format: &str, maker: Option<&str>, camera: Option<&str>) -> Option<String> {
    let raw = photo_meta::formats::is_raw(format);
    if let Some(name) = raw.then(|| makernote_lens(path)).flatten() {
        return Some(name);
    }
    let h = photo_meta::exif_header::read(path)?;
    let k_mount = || {
        let (id, sub) = h.pentax_lens_id.filter(|_| !raw)?;
        pentax_lens_name(id, sub, maker?, camera?, h.props.focal, h.props.aperture)
    };
    k_mount().or_else(|| h.maker_lens.clone()).or_else(|| h.xmp_lens())
}


/// RAW decoder on the start of the file (formats the header reader does not know, e.g. CRW): metadata only, no
/// sensor data, at most the first 6 MB (CRW: the whole file, its directory is at the end; a truncated CRW makes the
/// decoder panic).
pub fn rawler_metadata(path: &Path) -> Option<rawler::decoders::RawMetadata> {
    use std::io::Read;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let crw = path.extension().and_then(|e| e.to_str()).and_then(photo_meta::formats::extension_format) == Some("CRW");
    let limits: &[u64] = if crw { &[u64::MAX] } else { &[1 << 20, 6 << 20] };
    for &limit in limits {
        let mut b = Vec::new();
        sysdirs::vfs::File::open(path).ok()?.take(limit).read_to_end(&mut b).ok()?;
        let whole = (b.len() as u64) < limit;
        let src = rawler::rawsource::RawSource::new_from_shared_vec(std::sync::Arc::new(b)).with_path(path);
        let meta = catch_unwind(AssertUnwindSafe(|| {
            let dec = rawler::get_decoder(&src).ok()?;
            dec.raw_metadata(&src, &rawler::decoders::RawDecodeParams::default()).ok()
        }))
        .ok()
        .flatten();
        if meta.is_some() || whole {
            return meta;
        }
    }
    None
}


fn ratio(r: rawler::formats::tiff::Rational) -> f64 {
    if r.d == 0 { 0.0 } else { r.n as f64 / r.d as f64 }
}

pub fn rawler_properties(path: &Path) -> Option<photo_meta::image::Properties> {
    let m = rawler_metadata(path)?;
    let x = &m.exif;
    let pos = |v: Option<f64>| v.filter(|v| v.is_finite() && *v > 0.0);
    let text = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    let stamp = |time: &Option<String>, sub_sec: &Option<String>, offset: &Option<String>| Stamp {
        time: time.as_deref().and_then(photo_meta::image::exif_date),
        detail: CaptureDetail::from_exif(sub_sec.as_deref(), offset.as_deref()),
    };
    let capture = x.date_time_original.as_deref().or(x.create_date.as_deref()).and_then(photo_meta::image::exif_date);
    let stamps = [
        stamp(&x.date_time_original, &x.sub_sec_time_original, &x.offset_time_original),
        stamp(&x.create_date, &x.sub_sec_time_digitized, &x.offset_time_digitized),
        stamp(&x.modify_date, &x.sub_sec_time, &x.offset_time),
    ];
    Some(photo_meta::image::Properties {
        capture_detail: resolve(capture.as_deref(), &stamps),
        width: None,
        height: None,
        orientation: x.orientation.map(u32::from).filter(|o| (1..=8).contains(o)),
        capture,
        // cleaned-up names of the decoder: the model without the maker, as ImageIO's TIFF Model mostly has it
        camera: text(&m.model),
        maker: text(&m.make),
        lens: x.lens_model.as_deref().and_then(text),
        aperture: pos(x.fnumber.map(ratio)),
        focal: pos(x.focal_length.map(ratio)),
        iso: x.iso_speed_ratings.map(i64::from).or(x.iso_speed.map(i64::from)).filter(|v| *v > 0),
        time: pos(x.exposure_time.map(ratio)),
    })
}


/// Many RAWs carry no EXIF lens name: Nikon DSLRs (F mount), older Canon, Pentax, Olympus, Panasonic MFT, Sony A mount
/// write only a lens ID in the makernote. The RAW reader resolves it with its lens database, e.g. "Nikon AF-S Nikkor
/// 50mm f/1.4G" (`crate::lens_db_name`, the name of the open photo too). Only the metadata is read, not the sensor data.
fn makernote_lens(path: &Path) -> Option<String> {
    #[cfg(target_os = "macos")]
    let meta = {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        let src = rawler::rawsource::RawSource::new(path).ok()?;
        let dec = catch_unwind(AssertUnwindSafe(|| rawler::get_decoder(&src))).ok()?.ok()?;
        catch_unwind(AssertUnwindSafe(|| dec.raw_metadata(&src, &rawler::decoders::RawDecodeParams::default()))).ok()?.ok()?
    };
    // elsewhere only the start of the file (network drives); the makernote lies in the first megabyte
    #[cfg(not(target_os = "macos"))]
    let meta = rawler_metadata(path)?;
    crate::lens_db_name(&meta.lens?)
}


/// Name of a Pentax K-mount lens from its makernote ID. The focal length and f-number of the shot only tell apart
/// third-party lenses that share an ID.
pub fn pentax_lens_name(id: u8, sub: u8, maker: &str, camera: &str, focal: Option<f64>, aperture: Option<f64>) -> Option<String> {
    let rational = |v: f64| rawler::formats::tiff::Rational::new((v * 100.0).round() as u32, 100);
    let resolver = rawler::lens::LensResolver::new().with_camera_make(maker.trim()).with_camera_model(camera.trim()).with_lens_id((id as u32, sub as u32)).with_mounts(&["k-mount".into()]);
    let found = resolver.resolve_quiet().or_else(|| resolver.with_focal_len(focal.map(rational)).with_aperture(aperture.map(rational)).resolve())?;
    crate::lens_db_name(found)
}


fn date(s: &str) -> Option<String> {
    photo_meta::image::exif_date(s)
}


/// The header data of a photo for viewed folders (not in a library): the platform-independent reader on every platform
/// (also on the Mac, where the library's own files use ImageIO), with the pixel size from the header (as stored,
/// unrotated). Reads only the file header (64-192 KiB for most formats).
pub fn read_header(path: &Path, format: &str) -> Option<Capture> {
    if format == "X3F" || format == "X3I" {
        return read_own(path, format);
    }
    let e = photo_meta::exif_header::properties(path).or_else(|| photo_meta::formats::is_raw(format).then(|| rawler_properties(path)).flatten())?;
    let (width, height) = (e.width, e.height);
    Some(Capture { width, height, ..capture_of(e, path, format) })
}
