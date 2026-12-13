//! Camera and lens of a photo as the lens profile assignment sees them (looked up by the engine on opening, shown and
//! assigned by the interface, `lens_assign` of the app).

/// Camera and lens of a photo as the assignment sees them.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub maker: String,
    pub model: String,
    /// lens name from the file; `None` = none (manual lens, adapter)
    pub lens: Option<String>,
    /// Sigma X3F (distortion and vignetting act on the Foveon base, `develop::lens::correct_base`)
    pub foveon: bool,
}

impl Identity {
    pub fn new(maker: String, model: String, lens: Option<String>) -> Self {
        let lens = lens.map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
        Identity { maker, model, lens, foveon: false }
    }

    /// A Sigma X3F: camera and lens as the file names them (`develop::lens::foveon_lens`: PROP lens ID or range of the
    /// SD cameras, EXIF LensModel of the sd Quattro), the fixed lens of a compact camera; `camera` when unreadable.
    pub fn foveon(camera: &str, path: &std::path::Path) -> Self {
        let host = rawdev::host::get();
        let found = develop::lens::foveon_lens(path);
        let model = found.as_ref().map_or_else(|| camera.trim().to_string(), |f| f.model.clone());
        let lens = found.and_then(|f| f.lens).or_else(|| host.fixed_lens(&model).or_else(|| host.fixed_lens(camera.trim())).map(str::to_string));
        Identity { maker: "SIGMA".into(), model, lens, foveon: true }
    }

    /// "SIGMA sd Quattro" (the maker once).
    pub fn camera_label(&self) -> String {
        let (a, b) = (self.maker.trim(), self.model.trim());
        if b.to_ascii_lowercase().starts_with(&a.to_ascii_lowercase()) || a.is_empty() { b.to_string() } else { format!("{a} {b}") }
    }
}
