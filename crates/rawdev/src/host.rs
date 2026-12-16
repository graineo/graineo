//! The program around the engine: the one installed [`Host`] (the photo library's data, settings, modules, thread
//! priorities, image I/O of finished images; trait and data in `photo_meta::host`).
//!
//! The app and `graineo-dev` install the library's implementation once at start ([`set`], `library::engine_host`).
//! Until then, and in engine-only builds (the WebAssembly module of a browser version, which has no SQLite and no
//! system image I/O), [`NoLibrary`] answers: nothing is stored, merges and Lightroom data are absent, of the finished
//! images only JPEG opens (decoded with the `image` crate, orientation from EXIF; no HEIC/TIFF/PNG, no gain maps).
//! RAW development itself does not depend on any of it. With the feature `library` (native builds, the app) and in
//! this crate's unit tests the library's implementation is the default, so code that runs before [`set`] (tests)
//! behaves as the program does.

pub use photo_meta::host::{CatalogEntry, Host, LightroomData, RecipePaths};
use photo_meta::export_meta::ExportFields;
use photo_meta::image::{GainMap, HdrInfo, Mapping, Properties};
use photo_meta::merge::Recipe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

static HOST: RwLock<Option<Arc<dyn Host>>> = RwLock::new(None);

/// Install the host (once at start; a later call replaces it, e.g. in tests).
pub fn set(host: Arc<dyn Host>) {
    *HOST.write().unwrap_or_else(|e| e.into_inner()) = Some(host);
}

/// The installed host, else the default ([`NoLibrary`]; in this crate's unit tests the library).
pub fn get() -> Arc<dyn Host> {
    if let Some(h) = HOST.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return h.clone();
    }
    let mut w = HOST.write().unwrap_or_else(|e| e.into_inner());
    w.get_or_insert_with(default_host).clone()
}

#[cfg(not(any(test, feature = "library")))]
fn default_host() -> Arc<dyn Host> {
    Arc::new(NoLibrary::default())
}

#[cfg(any(test, feature = "library"))]
fn default_host() -> Arc<dyn Host> {
    Arc::new(library::engine_host::LibraryHost)
}

/// Reads a library preview from a file (see [`Host::preview_upright`]).
pub type PreviewReader = fn(&Path, &str, u32, Option<i64>) -> Result<photo_meta::host::PreviewRead, String>;

/// The host without a library (engine-only builds). `previews`: how library previews are read, when the program
/// around the engine has a reader without a library of its own (the browser's engine worker reads them for the
/// interface's grid, `Job::PreviewLoad`); `None` = none.
#[derive(Default)]
pub struct NoLibrary {
    pub previews: Option<PreviewReader>,
}

impl Host for NoLibrary {
    /// `GRAINEO_DATA_DIR`, else the temporary folder (engine-only builds keep nothing).
    fn data_dir(&self) -> PathBuf {
        std::env::var_os("GRAINEO_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| sysdirs::temp_dir().join(sysdirs::APP))
    }
    fn looks_dir(&self) -> PathBuf {
        self.data_dir().join("looks")
    }
    fn other_library(&self) -> bool {
        false
    }
    fn setting(&self, _key: &str) -> serde_json::Value {
        serde_json::Value::Null
    }
    fn set_setting(&self, _key: &str, _value: serde_json::Value) {}
    fn ai_denoise_model(&self) -> Option<PathBuf> {
        None
    }
    fn lightroom_for(&self, _image: &Path, _copy: Option<&str>) -> LightroomData {
        LightroomData::default()
    }
    fn sidecar_text(&self, _image: &Path) -> Option<String> {
        None
    }
    fn catalog_entries(&self, _catalog: &Path, _image: &Path) -> Result<Vec<CatalogEntry>, String> {
        Err("no library in this build".into())
    }
    fn fixed_lens(&self, camera: &str) -> Option<&'static str> {
        photo_meta::fixed_lens::fixed_lens(camera)
    }
    fn merge_recipe_for_path(&self, _path: &Path) -> Option<(Recipe, Vec<PathBuf>, String)> {
        None
    }
    fn merge_recipe_of_file(&self, _file: i64) -> Option<RecipePaths> {
        None
    }
    fn merge_keys_for(&self, _file: i64, _settings: &[&str]) -> Option<Vec<String>> {
        None
    }
    fn merge_all_virtual(&self) -> Option<Vec<(i64, Vec<PathBuf>)>> {
        None
    }
    /// Finished images: only JPEG without the library's image I/O.
    fn is_finished_image_extension(&self, ext: &str) -> bool {
        ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg")
    }
    fn image_properties(&self, path: &Path) -> Option<Properties> {
        jpeg_properties(path)
    }
    fn image_linear_full(&self, path: &Path) -> Option<(usize, usize, Vec<[f32; 3]>, u32)> {
        jpeg_linear_full(path)
    }
    fn image_linear_full_from(&self, bytes: &[u8]) -> Option<(usize, usize, Vec<[f32; 3]>)> {
        jpeg_linear_from(bytes).map(|(w, h, px, _)| (w, h, px))
    }
    fn image_hdr_info(&self, _path: &Path) -> Option<HdrInfo> {
        None
    }
    fn image_gain_map(&self, _path: &Path) -> Option<GainMap> {
        None
    }
    fn append_gain_map(&self, _target: &Path, _original: &Path, _mapping: Option<&Mapping>, _quality: f32) -> Result<bool, String> {
        Ok(false)
    }
    /// Write a side file next to the target, then rename it over the target. The library's version additionally
    /// retries while another program holds the target open (Windows) and refuses Apple Photos libraries; neither
    /// exists for the engine-only builds this stand-in serves.
    fn write_atomic(&self, target: &Path, content: &[u8]) -> std::io::Result<()> {
        let name = target.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name"))?.to_string_lossy().into_owned();
        let tmp = target.with_file_name(format!(".{name}.tmp"));
        let r = sysdirs::vfs::write(&tmp, content).and_then(|_| sysdirs::vfs::rename(&tmp, target));
        if r.is_err() {
            let _ = sysdirs::vfs::remove_file(&tmp);
        }
        r
    }
    /// No library: nothing to add (copyright, keywords and titles live there).
    fn export_library_fields(&self, _image: i64, _original: &Path, _fields: &mut ExportFields) -> Result<(), String> {
        Ok(())
    }
    /// The own writer of `photo_meta` on the exported file (the library additionally reads the original's header for
    /// the shooting data; here they come from the RAW decoder through `fields.shot`).
    fn write_export_metadata(&self, target: &Path, original: &Path, fields: &ExportFields) -> Result<String, String> {
        let data = sysdirs::vfs::read(target).map_err(|e| e.to_string())?;
        let (out, report) = own_metadata(&data, original, fields)?;
        self.write_atomic(target, &out).map_err(|e| e.to_string())?;
        Ok(report)
    }
    fn export_metadata_in_memory(&self, jpeg: &[u8], original: &Path, fields: &ExportFields) -> Option<Result<(Vec<u8>, String), String>> {
        Some(own_metadata(jpeg, original, fields))
    }
    fn export_may_replace(&self, _target: &Path, _image: i64, _beside: bool) -> bool {
        false
    }
    fn export_take_in(&self, _written: &Path, _image: i64) -> Result<(), String> {
        Ok(())
    }
    fn trash(&self, _target: &Path) -> Result<(), String> {
        Err("no trash in this build".into())
    }
    fn export_original(&self, _photo: &photo_meta::host::OriginalFile, _pair: Option<&photo_meta::host::OriginalFile>, _dir: &Path, _sidecars: bool) -> Result<Vec<PathBuf>, String> {
        Err("ohne Bibliothek".into())
    }
    fn stored_preview(&self, _key: u64) -> Option<(u32, u32, Vec<u8>)> {
        None
    }
    fn preview_upright(&self, path: &Path, format: &str, max: u32, orientation: Option<i64>) -> Result<photo_meta::host::PreviewRead, String> {
        let read = self.previews.ok_or("keine Bibliothek")?;
        read(path, format, max, orientation)
    }
}

/// JPEG: size from the frame header, orientation from EXIF (the only property the development needs).
fn jpeg_properties(path: &Path) -> Option<Properties> {
    let bytes = sysdirs::vfs::read(path).ok()?;
    let (w, h) = jpeg_size(&bytes)?;
    Some(Properties { width: Some(w), height: Some(h), orientation: Some(exif_orientation(&bytes).unwrap_or(1)), ..Default::default() })
}

/// JPEG decoded to linear sRGB (as the library's portable fallback does), with its EXIF orientation.
fn jpeg_linear_full(path: &Path) -> Option<(usize, usize, Vec<[f32; 3]>, u32)> {
    jpeg_linear_from(&sysdirs::vfs::read(path).ok()?)
}

/// A JPEG in memory as linear RGB with its EXIF orientation.
fn jpeg_linear_from(bytes: &[u8]) -> Option<(usize, usize, Vec<[f32; 3]>, u32)> {
    let o = exif_orientation(bytes).unwrap_or(1);
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?.to_rgb32f();
    let lin = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let (w, h) = (img.width() as usize, img.height() as usize);
    let px = img.pixels().map(|p| [lin(p[0]), lin(p[1]), lin(p[2])]).collect();
    Some((w, h, px, o))
}

/// Width and height from the first SOF segment of a JPEG.
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let m = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            return Some((u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32, u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32));
        }
        i += 2 + len;
    }
    None
}

/// EXIF orientation (tag 0x0112 of IFD0) from the APP1 segment of a JPEG.
fn exif_orientation(b: &[u8]) -> Option<u32> {
    let mut i = 2;
    while i + 4 < b.len() && b[i] == 0xFF {
        let m = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if m == 0xE1 && b.get(i + 4..i + 10) == Some(b"Exif\0\0") {
            let t = b.get(i + 10..i + 2 + len)?;
            let le = t.get(0..2)? == b"II";
            let u16_at = |o: usize| t.get(o..o + 2).map(|x| if le { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) });
            let u32_at = |o: usize| t.get(o..o + 4).map(|x| if le { u32::from_le_bytes([x[0], x[1], x[2], x[3]]) } else { u32::from_be_bytes([x[0], x[1], x[2], x[3]]) });
            let ifd = u32_at(4)? as usize;
            for k in 0..u16_at(ifd)? as usize {
                let e = ifd + 2 + 12 * k;
                if u16_at(e)? == 0x0112 {
                    return u16_at(e + 8).map(u32::from);
                }
            }
            return None;
        }
        if m == 0xDA {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// The exported file `data` with the metadata `fields` of the own writer (`photo_meta::meta_writer`, all formats of
/// the export) and its report. A Sigma original gives its shooting data from its properties (as the library does).
fn own_metadata(data: &[u8], original: &Path, fields: &ExportFields) -> Result<(Vec<u8>, String), String> {
    use photo_meta::meta_writer;
    let (width, height) = meta_writer::jxl_size(data)
        .or_else(|| meta_writer::webp_size(data))
        .or_else(|| image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?.into_dimensions().ok())
        .ok_or("unknown image format")?;
    let mut fields = fields.clone();
    if original.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("x3f") || e.eq_ignore_ascii_case("x3i")) {
        fields.shot = photo_meta::x3f_shot::shot_from_x3f(original).or(fields.shot);
    }
    let own = photo_meta::export_meta::OwnFields { fields, width, height };
    Ok((meta_writer::with_metadata(data, &own)?, meta_writer::own_report(&own)))
}
