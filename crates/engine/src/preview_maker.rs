//! Library previews read by the engine (`Job::PreviewLoad`): what a generator without threads of its own (the
//! browser's interface worker, `library::preview::Generator::with_maker`) asks for. The engine reads the file through
//! its host exactly as the desktop's generator threads do (`photo_meta::host::Host::preview_upright`).

/// Which preview of which photo (the plain data of a `library::preview::Job`).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Request {
    pub path: std::path::PathBuf,
    pub format: String,
    /// preview key and level of the library's cache (the answer carries them back)
    pub key: u64,
    pub level: u32,
    /// the library's EXIF orientation
    pub orientation: Option<i64>,
}

/// A preview read by the engine (RGB, 8 bit) and what the file told.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Loaded {
    pub width: u32,
    pub height: u32,
    #[serde(with = "crate::frame::bulk")]
    pub rgb: Vec<u8>,
    pub photo_width: Option<u32>,
    pub photo_height: Option<u32>,
    pub capture: Option<String>,
    pub camera: Option<String>,
}

/// The engine's part of `Job::PreviewLoad`.
pub fn load(r: &Request) -> Result<Loaded, String> {
    let p = rawdev::host::get().preview_upright(&r.path, &r.format, r.level, r.orientation)?;
    Ok(Loaded { width: p.width, height: p.height, rgb: p.rgb, photo_width: p.photo_width, photo_height: p.photo_height, capture: p.capture, camera: p.camera })
}

/// The preview reader of an engine without a library (the browser's engine worker installs it in its host,
/// `rawdev::host::NoLibrary`): the shared reader of embedded previews (`raw::file_preview::read`).
pub fn read_file(path: &std::path::Path, format: &str, max: u32, _orientation: Option<i64>) -> Result<photo_meta::host::PreviewRead, String> {
    let (img, m) = raw::file_preview::read(path, format, max)?;
    Ok(photo_meta::host::PreviewRead { width: img.width(), height: img.height(), rgb: img.into_raw(), photo_width: m.width, photo_height: m.height, capture: m.capture, camera: m.camera })
}
