//! What the engine (`rawdev`) asks of the program around it: the photo library's stored data, settings, modules and
//! thread priorities, and image I/O of finished images.
//!
//! The trait is defined here, beside the plain data it speaks in, so both sides depend only on `photo_meta`: the library
//! implements it (`library::engine_host`), the engine keeps the one installed implementation (`rawdev::host`, set once
//! at start by the app and `graineo-dev`) and falls back to a stand-in without a library (engine-only builds such as
//! the browser version).

use crate::export_meta::ExportFields;
use crate::image::{GainMap, HdrInfo, Mapping, Properties};
use crate::merge::Recipe;
use std::path::{Path, PathBuf};

/// Lightroom data of a photo taken over once from a catalog (settings text and orientation code).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightroomData {
    /// the catalog's settings text (`s = { Exposure2012 = 0.35, … }`)
    pub develop: Option<String>,
    /// orientation in Lightroom (`AB`, `BC`, `CD`, `DA` …, including a rotation by hand)
    pub orientation: Option<String>,
}

/// Settings of an image or a virtual copy as a catalog holds them (`copy` = name of the copy).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CatalogEntry {
    pub copy: Option<String>,
    pub text: String,
    pub orientation: Option<String>,
}

/// One file of an "Original" export: where it is read from, the name it gets, and its file id in the library (for
/// the sidecar).
#[derive(Clone, Debug, PartialEq)]
pub struct OriginalFile {
    pub path: PathBuf,
    pub name: String,
    pub file: Option<i64>,
}

impl OriginalFile {
    /// The file at `path` under its own name.
    pub fn of(path: &Path, file: Option<i64>) -> OriginalFile {
        OriginalFile { path: path.to_path_buf(), name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), file }
    }
}

/// Merge recipe of a photo with the current paths of its sources.
pub type RecipePaths = (Recipe, Vec<PathBuf>);

/// A library preview read from a file ([`Host::preview_upright`]).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PreviewRead {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
    /// size of the photo, capture time and camera, where the file tells them
    pub photo_width: Option<u32>,
    pub photo_height: Option<u32>,
    pub capture: Option<String>,
    pub camera: Option<String>,
}

/// Services of the program around the engine. Every method is cheap to call from any thread; none is called per
/// pixel. Without a library the answers are "nothing stored": no merges, no Lightroom data, no modules.
pub trait Host: Send + Sync {
    /// Folder of the program's data (`GRAINEO_DATA_DIR` in tests).
    fn data_dir(&self) -> PathBuf;
    /// Folder of learned camera looks in the data folder (kept by the backup).
    fn looks_dir(&self) -> PathBuf;
    /// Is another library than the user's own one open (a test library, a backup being viewed)? Then cached merge
    /// results of the own library must not be touched.
    fn other_library(&self) -> bool;

    /// A stored setting (`Null` when unset).
    fn setting(&self, key: &str) -> serde_json::Value;
    /// Store a setting.
    fn set_setting(&self, key: &str, value: serde_json::Value);

    /// The network file of the neural denoising module, when the module is installed.
    fn ai_denoise_model(&self) -> Option<PathBuf>;

    /// Lightroom data of the photo `image` (of its virtual copy `copy`), from the library or the sidecar next to it.
    fn lightroom_for(&self, image: &Path, copy: Option<&str>) -> LightroomData;
    /// Text of the XMP sidecar next to `image`.
    fn sidecar_text(&self, image: &Path) -> Option<String>;
    /// Entries of `image` in the Lightroom catalog `catalog` (read only; measuring tools).
    fn catalog_entries(&self, catalog: &Path, image: &Path) -> Result<Vec<CatalogEntry>, String>;
    /// Name of the fixed lens of a camera model.
    fn fixed_lens(&self, camera: &str) -> Option<&'static str>;

    /// Recipe, source paths and cache key of the merged photo at `path` (`None` for every ordinary photo).
    fn merge_recipe_for_path(&self, path: &Path) -> Option<(Recipe, Vec<PathBuf>, String)>;
    /// Recipe and source paths of the merged file `file`.
    fn merge_recipe_of_file(&self, file: i64) -> Option<RecipePaths>;
    /// Cache keys of the merged file `file` for the given settings JSONs.
    fn merge_keys_for(&self, file: i64, settings: &[&str]) -> Option<Vec<String>>;
    /// All merged files with their source paths (`None`: no library to read).
    fn merge_all_virtual(&self) -> Option<Vec<(i64, Vec<PathBuf>)>>;

    /// Can the program open a finished image with this extension?
    fn is_finished_image_extension(&self, ext: &str) -> bool;
    /// Properties of a finished image (size, orientation, colour, camera data).
    fn image_properties(&self, path: &Path) -> Option<Properties>;
    /// A finished image decoded to linear values (width, height, pixels, EXIF orientation).
    fn image_linear_full(&self, path: &Path) -> Option<(usize, usize, Vec<[f32; 3]>, u32)>;
    /// [`Self::image_linear_full`] of a file already read into memory (the same decoder, the same values), without the
    /// orientation; `None` where this decoder cannot take bytes (then from the file).
    fn image_linear_full_from(&self, bytes: &[u8]) -> Option<(usize, usize, Vec<[f32; 3]>)>;
    /// A JPEG in memory decoded at a reduced size by DCT scaling: the largest of 1/2, 1/4, 1/8 that keeps `min_edge`
    /// pixels on the long edge. `None`: not reducible (other format, too small) or no such decoder.
    fn image_linear_reduced_from(&self, _bytes: &[u8], _min_edge: usize) -> Option<crate::image::Reduced> {
        None
    }
    /// A JPEG in memory decoded at exactly 1/`scale` (2, 4 or 8) by DCT scaling; `None` where that is not possible.
    fn image_linear_scaled_from(&self, _bytes: &[u8], _scale: usize) -> Option<crate::image::Reduced> {
        None
    }
    /// HDR description of a finished image.
    fn image_hdr_info(&self, path: &Path) -> Option<HdrInfo>;
    /// Gain map of a finished image.
    fn image_gain_map(&self, path: &Path) -> Option<GainMap>;
    /// Append the gain map of `original` to the exported `target` (`Ok(false)`: nothing to append).
    fn append_gain_map(&self, target: &Path, original: &Path, mapping: Option<&Mapping>, quality: f32) -> Result<bool, String>;
    /// Replace `target` with `content` in one step (no reader sees half a file).
    fn write_atomic(&self, target: &Path, content: &[u8]) -> std::io::Result<()>;

    /// The library's part of an export's metadata for `original` (the photo `image` of the library, `0` for a photo
    /// of a viewed folder): creator, copyright and the further IPTC texts (graineo's value, else the original's) and,
    /// with `fields.personal`, title and description, and for a library photo keywords (never people) and keyword
    /// paths (when chosen). `Err`: the keywords could not be read (the rest is filled; the export goes on without
    /// them).
    fn export_library_fields(&self, image: i64, original: &Path, fields: &mut ExportFields) -> Result<(), String>;
    /// The `xmp:Label` text of colour label `n` (1–5) in the names in use (`library::label_names`); without a library
    /// the English colour word (as Lightroom and Bridge name their default set).
    fn label_xmp_text(&self, n: u8) -> String {
        crate::label::COLOR_WORDS_EN.get(n as usize).copied().unwrap_or("").to_string()
    }
    /// Write the metadata `fields` into the exported `target` (shooting data of `original`); returns a report for the log.
    fn write_export_metadata(&self, target: &Path, original: &Path, fields: &ExportFields) -> Result<String, String>;
    /// [`Self::write_export_metadata`] for an exported JPEG still in memory, where the program writes the metadata
    /// itself: the JPEG with its metadata and the report, the bytes the file would get, without writing and reading
    /// the file twice. `None` where the metadata go into the written file (macOS: ImageIO): write it, then
    /// [`Self::write_export_metadata`].
    fn export_metadata_in_memory(&self, _jpeg: &[u8], _original: &Path, _fields: &ExportFields) -> Option<Result<(Vec<u8>, String), String>> {
        None
    }
    /// May an export replace the existing file `target` of the photo `image` (it is that photo's own earlier export)?
    /// `beside`: the target was planned next to the original, not in an export folder the user chose; there nothing
    /// outside the library is replaced (it may be another photo's original).
    fn export_may_replace(&self, target: &Path, image: i64, beside: bool) -> bool;
    /// An export wrote the file `written`: remembered, so a later export may replace it (and only such files).
    fn export_note_output(&self, _written: &Path) {}
    /// Note the file `written`, exported from `image`: it joins the library, stacked with its original, when the batch
    /// has ended ([`Self::export_batch_ended`]). Never waits for the library.
    fn export_take_in(&self, written: &Path, image: i64) -> Result<(), String>;
    /// The batch has ended (also cancelled): the noted files that lie in a folder of the library join it.
    fn export_batch_ended(&self) -> Result<(), String> {
        Ok(())
    }
    /// Move the existing file `target` to the trash (system trash; on network drives the drive's own trash folder).
    /// Never deletes: without a trash this fails.
    fn trash(&self, target: &Path) -> Result<(), String>;
    /// The largest stored preview of the library photo with the preview key `key` (width, height, RGB 8 bit).
    fn stored_preview(&self, key: u64) -> Option<(u32, u32, Vec<u8>)>;
    /// A library preview read from the photo's file as the library's generator makes it (embedded or fast preview,
    /// upright, at most `max` px; `orientation`: the library's EXIF orientation): RGB 8 bit and what the file told.
    /// Without a library: none.
    fn preview_upright(&self, _path: &Path, _format: &str, _max: u32, _orientation: Option<i64>) -> Result<PreviewRead, String> {
        Err("keine Bibliothek".into())
    }
    /// Has the photo at `path` an own development stored (library, otherwise its XMP sidecar)? `true` when it
    /// cannot be told (a stored development wins over start values of another program).
    fn has_own_develop(&self, _path: &Path) -> bool {
        false
    }
    /// Edge length of the small preview level of the library (grid tiles).
    fn small_preview_edge(&self) -> u32 {
        512
    }
    /// The camera's own preview of a RAW file (embedded JPEG), at most `max` pixels on the long edge, as stored
    /// (width, height, RGB 8 bit).
    fn camera_preview(&self, _path: &Path, _max: u32) -> Option<(u32, u32, Vec<u8>)> {
        None
    }

    /// Why the original at `path` is not there, as the state of a file in the library: 1 its place is reachable but the
    /// file is gone, 2 its drive or folder is not connected. `None`: it is there, or nobody knows. Reads the disk.
    fn original_gone(&self, _path: &Path) -> Option<u8> {
        None
    }

    /// Is `path` a photo of an Apple Photos library?
    fn in_photos_library(&self, _path: &Path) -> bool {
        false
    }
    /// The file this photo is, in full size. A photo of an Apple Photos library: its original or the version edited
    /// there (what Photos shows), in the Photos library or as a working copy (from iCloud if necessary; waits for it),
    /// never a small preview. Other photos: the path itself.
    fn photo_file(&self, path: &Path) -> Result<PathBuf, String> {
        Ok(path.to_path_buf())
    }
    /// Name of the original of the library photo `image` where it differs from the file name (Apple Photos:
    /// `IMG_1234.HEIC` instead of the identifier).
    fn original_name(&self, _image: i64) -> Option<String> {
        None
    }

    /// The file an "Original" export copies for the photo at `path` (library photo `image`): the readable original
    /// (Apple Photos: fetched, named as there) with its file id.
    fn original_source(&self, path: &Path, _image: i64) -> Result<OriginalFile, String> {
        Ok(OriginalFile::of(path, None))
    }
    /// The file of the library photo `image` as an original to copy (the camera JPEG of a RAW+JPEG pair).
    fn original_of_image(&self, _image: i64) -> Option<OriginalFile> {
        None
    }
    /// Copy `photo` (with `pair`, named like the copied photo) into `dir`, verified, never replacing anything;
    /// `sidecars`: an XMP next to each copy. Returns the files written (photo first).
    fn export_original(&self, photo: &OriginalFile, pair: Option<&OriginalFile>, dir: &Path, sidecars: bool) -> Result<Vec<PathBuf>, String>;

    /// May the program write into the folder `dir`? (Never into an Apple Photos library or another program's
    /// package.) `Err`: the reason for the user.
    fn check_write_target(&self, _dir: &Path) -> Result<(), String> {
        Ok(())
    }
    /// Is `path` taken by a photo without a file (a merged photo, shown as `<name>-HDR`)? Such a path is never an
    /// export target.
    fn is_reserved_path(&self, _path: &Path) -> bool {
        false
    }
    /// A free name for a side file next to `target` that another writer creates itself (same extension).
    fn side_path(&self, target: &Path) -> std::io::Result<PathBuf> {
        let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = target.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "kein Dateiname"))?.to_string_lossy().into_owned();
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(dir.join(format!(".export-{n}-{name}")))
    }
    /// Rename `from` to `to` without ever replacing anything there (`AlreadyExists` then).
    fn rename_no_replace(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        if to.symlink_metadata().is_ok() {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        sysdirs::vfs::rename(from, to)
    }
    /// Remove an own file (a side file of an export).
    fn remove_file(&self, path: &Path) -> std::io::Result<()> {
        sysdirs::vfs::remove_file(path)
    }
    /// EXIF FocalLengthIn35mmFilm of a photo (`None`: not stored or unreadable).
    fn focal_length_35mm(&self, _path: &Path) -> Option<u32> {
        None
    }
    /// Write a whole export file and check it reached the disk. May be called twice for the same target (the second
    /// round of a size-limited export); the library waits briefly while an image viewer still holds the file.
    fn write_export(&self, target: &Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::io::BufWriter::new(sysdirs::vfs::File::create(target)?);
        f.write_all(bytes)?;
        f.flush()?;
        f.into_inner().map_err(|e| e.into_error())?.sync_all()
    }
}
