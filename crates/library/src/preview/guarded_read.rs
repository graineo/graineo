//! Reading a finished image (JPEG, HEIC, TIFF, PNG) through ImageIO for a preview, protected against files that make
//! ImageIO hang: a TIFF is checked structurally first ([`crate::tiff_check`]), and the decode runs on a helper
//! thread that is abandoned after [`TIME_LIMIT`]. Tester logs 1.8.0: truncated TIFFs (strip offsets beyond the end of
//! the file) kept ImageIO's TIFF decoder spinning, five workers stayed busy for good and a restart met the same files
//! again. Such a failure is final for the file version ([`failed_for_good`]); the generator remembers it.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Longest wait for one ImageIO decode; a preview of a sane file takes well under a second.
const TIME_LIMIT: Duration = Duration::from_secs(20);

/// Start of every error that is final for this version of the file (damaged, ImageIO gave up or hung).
const FINAL: &str = "Vorschau fehlgeschlagen: ";

/// Helper threads that missed the time limit and may still be running inside ImageIO (logged; never joined).
static ABANDONED: AtomicUsize = AtomicUsize::new(0);

/// Is this error final for the file version (not tried again until the file changes)?
pub fn failed_for_good(error: &str) -> bool {
    error.starts_with(FINAL)
}

/// Error text for a final failure.
pub fn final_error(why: &str) -> String {
    format!("{FINAL}{why}")
}

/// Number of abandoned ImageIO threads so far (status line, tests).
pub fn abandoned() -> usize {
    ABANDONED.load(Ordering::Relaxed)
}

/// Thumbnail of at most `max` pixels edge through ImageIO: the embedded thumbnail when it is large enough
/// (≥ 90 % of `max`), otherwise decoded downscaled. ImageIO failing on the first attempt is final: the second,
/// full decode (`always`) is not tried then (it met the same damage and only cost time).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn thumb(path: &Path, format: &str, max: u32) -> Result<(u32, u32, Vec<u8>), String> {
    thumb_with(path, format, max, TIME_LIMIT, decode)
}

#[cfg(target_os = "macos")]
fn decode(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>), String> {
    let embedded = crate::imageio::thumb(path, max, false).ok_or_else(|| final_error("ImageIO kann die Datei nicht lesen"))?;
    if embedded.0.max(embedded.1) >= max * 9 / 10 {
        return Ok(embedded);
    }
    crate::imageio::thumb(path, max, true).ok_or_else(|| final_error("ImageIO kann die Datei nicht lesen"))
}

#[cfg(not(target_os = "macos"))]
fn decode(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>), String> {
    crate::imageio::thumb(path, max, true).ok_or_else(|| final_error("Datei nicht lesbar"))
}

fn thumb_with(path: &Path, format: &str, max: u32, limit: Duration, decode: fn(&Path, u32) -> Result<(u32, u32, Vec<u8>), String>) -> Result<(u32, u32, Vec<u8>), String> {
    if format == "TIFF" {
        crate::tiff_check::check(path).map_err(|e| final_error(&e))?;
    }
    // a file that is not there (offline drive) is no damage: the generator tries it again later
    if !path.is_file() {
        return Err("Datei nicht erreichbar".into());
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let owned = path.to_path_buf();
    let spawned = std::thread::Builder::new().name("preview-imageio".into()).spawn(move || {
        // the caller's priority (background QoS for background previews) holds for the helper as well
        crate::preview::low_priority_thread();
        let _ = tx.send(decode(&owned, max));
    });
    if spawned.is_err() {
        // no thread to spare: decode here, without the time limit
        return decode(path, max);
    }
    match rx.recv_timeout(limit) {
        Ok(r) => r,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            let n = ABANDONED.fetch_add(1, Ordering::Relaxed) + 1;
            eprintln!("preview: ImageIO did not finish within {} s on {}, abandoned (thread {n})", limit.as_secs(), path.display());
            Err(final_error("read timed out"))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(final_error("reader crashed")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hangs(_: &Path, _: u32) -> Result<(u32, u32, Vec<u8>), String> {
        std::thread::sleep(Duration::from_secs(5));
        Ok((1, 1, vec![0; 3]))
    }

    #[test]
    fn a_hanging_decoder_is_abandoned_and_final() {
        let dir = std::env::temp_dir().join(format!("graineo-guarded-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.png");
        std::fs::write(&p, b"x").unwrap();
        let t = sysdirs::clock::Instant::now();
        let r = thumb_with(&p, "PNG", 64, Duration::from_millis(200), hangs);
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(r.as_ref().is_err_and(|e| failed_for_good(e)), "{r:?}");
        assert!(abandoned() >= 1);
        // a missing file is not final
        let r = thumb_with(&dir.join("gone.png"), "PNG", 64, Duration::from_millis(200), hangs);
        assert!(r.is_err_and(|e| !failed_for_good(&e)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
