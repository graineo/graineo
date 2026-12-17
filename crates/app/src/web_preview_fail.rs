//! Grid tiles whose preview does not come in the browser version: a clear tile with a short reason instead of "…"
//! for ever.
//!
//! On the desktop a failed preview is tried again after a growing wait (network drives come back) and only a damaged
//! file ends as a failure tile. In the browser the files are local and the reader is the same each time, so a reader's
//! error is final at once; a job that ended with the computing core (the core restarted while reading it) is final the
//! second time (the photos read beside the one that ended the core get a new try); a preview that takes longer than
//! [`DEADLINE`] is given up. Used only when `crate::browser::ACTIVE`; the desktop keeps its way.

use std::collections::HashMap;

/// Longest wait for a requested preview in the browser (from the first frame it was wanted, a whole RAW read and
/// decoded on one thread of the computing core; the slowest measured were a few seconds).
pub const DEADLINE: std::time::Duration = std::time::Duration::from_secs(90);

/// Why a tile has no preview (German, the translation key of the tile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// the reader does not know the camera or the file type
    Unsupported,
    /// the photo needs more memory than the browser gives (the computing core ended on it, or said so)
    TooLarge,
    /// anything else (no preview in the file, a damaged file, no answer in time)
    Failed,
}

impl Why {
    /// The tile's text (translation key).
    pub fn text(self) -> &'static str {
        match self {
            Why::Unsupported => "Format nicht unterstützt",
            Why::TooLarge => "Zu groß für den Browser",
            Why::Failed => "Vorschau fehlgeschlagen",
        }
    }

    /// The tile's tooltip (translation key).
    pub fn tip(self) -> &'static str {
        match self {
            Why::Unsupported => "Die Web-Version kann diese Kamera oder dieses Dateiformat nicht lesen",
            Why::TooLarge => "Für den Speicher des Browsers zu groß",
            Why::Failed => "Aus dieser Datei entsteht im Browser keine Vorschau",
        }
    }
}

/// The error a preview job ends with when the computing core ended while it ran (`preview_maker.rs`).
pub const CORE_ENDED: &str = "preview: the engine ended the job without an answer";

/// What an error of the reader means; `None`: not final yet (the core ended while reading).
pub fn classify(error: &str) -> Option<Why> {
    let e = error.to_ascii_lowercase();
    if error == CORE_ENDED {
        return None;
    }
    if ["unknown camera", "couldn't find a decoder", "could not be determined", "is not supported", "unsupported"].iter().any(|m| e.contains(m)) {
        Some(Why::Unsupported)
    } else if ["capacity overflow", "out of memory", "memory allocation", "too large", "zu groß"].iter().any(|m| e.contains(m)) {
        Some(Why::TooLarge)
    } else {
        Some(Why::Failed)
    }
}

/// The failures and waits of the grid's previews in the browser.
#[derive(Default)]
pub struct Tracker {
    failed: HashMap<i64, Why>,
    core_ended: HashMap<i64, u8>,
    waiting_since: HashMap<i64, sysdirs::clock::Instant>,
}

impl Tracker {
    /// A preview of `file` ended with `error`: the reason when the tile shows a failure from now on.
    pub fn error(&mut self, file: i64, error: &str) -> Option<Why> {
        let why = match classify(error) {
            Some(w) => w,
            None => {
                let n = self.core_ended.entry(file).or_default();
                *n += 1;
                // twice on the photo the core ended on: it does not fit (the others beside it come back the next time)
                if *n < 2 {
                    return None;
                }
                Why::TooLarge
            }
        };
        self.waiting_since.remove(&file);
        self.failed.insert(file, why);
        Some(why)
    }

    /// The preview of `file` arrived.
    pub fn arrived(&mut self, file: i64) {
        self.waiting_since.remove(&file);
        self.core_ended.remove(&file);
    }

    /// The previews wanted now (`files`, without the ones shown): those waiting longer than `deadline` become failures
    /// and are returned; the files no longer wanted are forgotten (their wait starts anew when they are wanted again).
    pub fn waiting(&mut self, files: &[i64], now: sysdirs::clock::Instant, deadline: std::time::Duration) -> Vec<i64> {
        self.waiting_since.retain(|f, _| files.contains(f));
        let mut out = Vec::new();
        for &f in files {
            if self.failed.contains_key(&f) {
                continue;
            }
            let since = *self.waiting_since.entry(f).or_insert(now);
            if now.duration_since(since) >= deadline {
                out.push(f);
            }
        }
        for f in &out {
            self.waiting_since.remove(f);
            self.failed.insert(*f, Why::Failed);
        }
        out
    }

    /// Why the tile of `file` shows no preview (`None`: not failed here).
    pub fn why(&self, file: i64) -> Option<Why> {
        self.failed.get(&file).copied()
    }

    /// Forget a file (its photo is gone from the grid or its file changed).
    pub fn forget(&mut self, file: i64) {
        self.failed.remove(&file);
        self.core_ended.remove(&file);
        self.waiting_since.remove(&file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reader's errors of the measured formats map to the three tile texts (texts from `raw::file_preview` and
    /// rawler, measured on raw.pixls.us samples).
    #[test]
    fn reader_errors_are_final_with_their_reason() {
        let mut t = Tracker::default();
        assert_eq!(t.error(1, "Error: Unknown camera, model 'DC-FZ83', make: 'Panasonic', mode: '4:3'"), Some(Why::Unsupported));
        assert_eq!(t.error(2, "The image format could not be determined"), Some(Why::Unsupported));
        assert_eq!(t.error(3, "keine eingebettete Vorschau"), Some(Why::Failed));
        assert_eq!(t.error(4, "capacity overflow"), Some(Why::TooLarge));
        assert_eq!((t.why(1), t.why(3), t.why(9)), (Some(Why::Unsupported), Some(Why::Failed), None));
    }

    /// A job that ended with the core is tried once more; the second time the photo counts as too large.
    #[test]
    fn core_ended_twice_is_too_large() {
        let mut t = Tracker::default();
        assert_eq!(t.error(5, CORE_ENDED), None);
        assert_eq!(t.why(5), None);
        assert_eq!(t.error(5, CORE_ENDED), Some(Why::TooLarge));
        // a neighbour that arrived after one end starts again from zero
        assert_eq!(t.error(6, CORE_ENDED), None);
        t.arrived(6);
        assert_eq!(t.error(6, CORE_ENDED), None);
    }

    /// A preview that does not come within the deadline becomes a failure tile; one no longer wanted starts anew.
    #[test]
    fn waiting_past_the_deadline_fails() {
        let mut t = Tracker::default();
        let t0 = sysdirs::clock::Instant::now();
        let d = std::time::Duration::from_secs(90);
        assert!(t.waiting(&[1, 2], t0, d).is_empty());
        assert!(t.waiting(&[1], t0 + std::time::Duration::from_secs(60), d).is_empty(), "2 left the screen");
        assert_eq!(t.waiting(&[1, 2], t0 + std::time::Duration::from_secs(95), d), vec![1]);
        assert_eq!(t.why(1), Some(Why::Failed));
        assert_eq!(t.why(2), None, "2 waits since 60 s");
        t.forget(1);
        assert_eq!(t.why(1), None);
    }
}
