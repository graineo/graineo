//! HEIC/HEIF without a decoder: the library built without its `heic` feature (the browser build carries no HEVC
//! decoder, see the web-version plan). Same interface as the decoder module (`heif_lib.rs`): nothing is
//! recognised as HEIF, so the fallback reader treats such files like any format it does not know (no size from the
//! decoder, no pixels).

use std::path::Path;

const NOT_SUPPORTED: &str = "HEIC/HEIF not supported in this build";

/// Always `false`: without the decoder no file is handled as HEIF.
pub fn is_heif(_path: &Path) -> bool {
    false
}

/// Always `false`: nothing is decoded, so nothing is turned upright here.
pub fn applies_orientation(_path: &Path) -> bool {
    false
}

/// Always `None`.
pub fn size(_path: &Path) -> Option<(u32, u32)> {
    None
}

/// Always an error ("not supported").
pub fn linear(_path: &Path) -> Result<(usize, usize, Vec<[f32; 3]>), String> {
    Err(NOT_SUPPORTED.into())
}

/// Always `None`.
pub fn thumbnail(_path: &Path) -> Option<(usize, usize, Vec<[f32; 3]>)> {
    None
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn heif_is_an_unknown_format() {
        let p = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/heic/srgb.heic"));
        assert!(!super::is_heif(p));
        assert!(!super::applies_orientation(p));
        assert_eq!(super::size(p), None);
        assert!(super::linear(p).is_err());
        assert!(super::thumbnail(p).is_none());
    }
}
