//! The `readerFormat` mark of interpolated RAWs (linear DNG, Canon sRAW/mRAW) with the highlight reconstruction for
//! large areas ([`develop::settings::RawAdjust::linear_highlight_recovery`]): 1.7 left these photos without
//! reconstruction, so such an edit must carry `readerFormat` 3. The mark depends on the photo, not on the settings
//! alone, so it is set centrally on every save ([`mark`]) – presets, pasting, camera defaults and the editor alike.

use develop::Settings;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

fn cache() -> &'static Mutex<HashMap<PathBuf, bool>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Remember whether the RAW at `path` arrives interpolated (called when a photo is opened, so saving needs no decode).
pub fn remember(path: &Path, sensor: raw::Sensor) {
    cache().lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), sensor == raw::Sensor::Linear);
}

/// Is the RAW at `path` interpolated? From the cache; otherwise its header is read once (no decode; only needed when
/// the reconstruction is on, which is rare). Unreadable files count as not interpolated.
fn interpolated(path: &Path) -> bool {
    if let Some(v) = cache().lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        return *v;
    }
    let linear = raw::sensor_of(path).is_ok_and(|s| s == raw::Sensor::Linear);
    cache().lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), linear);
    linear
}

/// Set the mark for the photo at `path` (see the module text).
pub fn mark(path: &Path, s: &mut Settings) {
    let on = !s.raw.highlight_recovery.is_standard() && interpolated(path);
    mark_with(s, on);
}

/// The mark itself: on only together with the reconstruction for large areas.
pub fn mark_with(s: &mut Settings, interpolated: bool) {
    s.raw.linear_highlight_recovery = interpolated && !s.raw.highlight_recovery.is_standard();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_follows_photo_and_choice_on_every_save() {
        let lin = Path::new("/nonexistent/linear.dng");
        let mosaic = Path::new("/nonexistent/mosaic.cr2");
        remember(lin, raw::Sensor::Linear);
        remember(mosaic, raw::Sensor::Bayer);
        // e.g. a preset with "large areas" applied to photos whose section was never shown
        // process 2, so only the mark decides between readerFormat 3 and 2 (the default process 3 alone is 3)
        let mut s = Settings { process: develop::process::MODERN, ..Settings::default() };
        s.raw.highlight_recovery = develop::HighlightRecovery::Segments;
        let mut a = s.clone();
        mark(lin, &mut a);
        assert!(a.raw.linear_highlight_recovery);
        assert_eq!(a.reader_format(), Some(3));
        let mut b = s.clone();
        b.raw.linear_highlight_recovery = true; // pasted from a linear RAW onto a mosaic RAW
        mark(mosaic, &mut b);
        assert!(!b.raw.linear_highlight_recovery);
        assert_eq!(b.reader_format(), Some(2));
        // back to standard: the mark goes, the edit is as before
        let mut c = a.clone();
        c.raw.highlight_recovery = develop::HighlightRecovery::Standard;
        mark(lin, &mut c);
        assert!(!c.raw.linear_highlight_recovery);
        // unreadable file: not interpolated
        let mut d = s.clone();
        mark(Path::new("/nonexistent/unknown.dng"), &mut d);
        assert!(!d.raw.linear_highlight_recovery);
    }
}
