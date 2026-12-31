//! Exposure compensation of the camera (EXIF ExposureBiasValue) for the Info panel and the info bar in the photo
//! (issue #13). The library does not store it; it is read from the file header on a helper thread (a few KB per
//! file, X3F: only the start of the embedded JPEG) and kept per path. The UI only asks and never waits.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Label of the row in METADATEN (and the key of the comparison of a multiple selection); short, it stands right under
/// "Belichtung" ("Belichtungskorrektur" was cut off in the label column).
pub const LABEL: &str = "Korrektur";

#[derive(Default)]
struct Inner {
    /// read: the value, `None` = the file names none
    known: HashMap<PathBuf, Option<f64>>,
    queue: VecDeque<PathBuf>,
    queued: HashSet<PathBuf>,
    worker: bool,
    /// counts finished reads (a multiple selection compares again)
    generation: u64,
    ctx: Option<egui::Context>,
}

/// Cache of the exposure compensation per path, filled in the background.
#[derive(Clone, Default)]
pub struct ExposureComp {
    inner: Arc<Mutex<Inner>>,
}

/// Most entries kept (a browsed folder of thousands of photos); beyond that the cache starts again.
const MAX_KNOWN: usize = 20_000;

impl ExposureComp {
    /// Files have new names: read them again.
    pub fn forget(&self) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).known.clear();
    }

    /// The compensation in EV when known; `None` while it is read or when the file names none. Asks for the read.
    pub fn get(&self, path: &Path, ctx: Option<&egui::Context>) -> Option<f64> {
        // the browser's interface module reads no photos (they reach only the computing core, through the page's I/O
        // worker) and has no threads: the row stays empty there instead of queuing reads that never happen
        if crate::browser::ACTIVE {
            return None;
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = g.known.get(path) {
            return *v;
        }
        if g.ctx.is_none() {
            g.ctx = ctx.cloned();
        }
        if g.queued.insert(path.to_path_buf()) {
            g.queue.push_back(path.to_path_buf());
        }
        if !g.worker {
            g.worker = true;
            let inner = self.inner.clone();
            if sysdirs::thread::Builder::new().name("exposure-comp".into()).spawn(move || work(inner)).is_err() {
                g.queue.clear();
            }
        }
        None
    }

    /// Changes whenever a value arrived.
    pub fn generation(&self) -> u64 {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).generation
    }
}

fn work(inner: Arc<Mutex<Inner>>) {
    pools::platform::set_priority(pools::platform::Priority::Utility);
    loop {
        let next = {
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            match g.queue.pop_front() {
                Some(p) => p,
                None => {
                    g.worker = false;
                    return;
                }
            }
        };
        let v = read(&next);
        let ctx = {
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.known.len() >= MAX_KNOWN {
                g.known.clear();
            }
            g.queued.remove(&next);
            g.known.insert(next, v);
            g.generation += 1;
            g.ctx.clone()
        };
        if let Some(c) = ctx {
            c.request_repaint();
        }
    }
}

/// The compensation stored in the file (`None`: none, or not readable).
pub fn read(path: &Path) -> Option<f64> {
    let x3f = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f") || e.eq_ignore_ascii_case("x3i"));
    let v = if x3f {
        // the EXIF stands at the start of the embedded JPEG
        let jpg = x3f::read_embedded_jpeg_up_to(path, true, 64 * 1024).ok()?;
        x3f::exif::parse_jpeg_exif(&jpg)?.exposure_bias
    } else {
        library::exif_header::read(path)?.exposure_bias
    };
    v.filter(|v| v.is_finite() && v.abs() < 20.0)
}

/// "+0,7 EV", "−1,3 EV", "0 EV" (one decimal, thirds rounded; German decimal mark like the other rows).
pub fn text(ev: f64) -> String {
    let r = (ev * 10.0).round() / 10.0;
    if r == 0.0 {
        return "0 EV".into();
    }
    let sign = if r > 0.0 { "+" } else { "−" };
    let n = r.abs();
    let num = if n.fract() == 0.0 { format!("{n:.0}") } else { format!("{n:.1}") };
    crate::menu::i18n::DeComma::de_comma(format!("{sign}{num} EV").as_str())
}

/// The value of an opened photo's details ("Korrektur", e.g. "+0.33 EV" from the X3F properties).
pub fn from_details(v: &str) -> Option<f64> {
    let t = v.trim().trim_end_matches("EV").trim().replace(',', ".").replace('−', "-");
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_has_sign_one_decimal_and_no_sign_at_zero() {
        assert_eq!(text(2.0 / 3.0), crate::menu::i18n::DeComma::de_comma("+0.7 EV"));
        assert_eq!(text(-4.0 / 3.0), crate::menu::i18n::DeComma::de_comma("−1.3 EV"));
        assert_eq!(text(1.0), "+1 EV");
        assert_eq!(text(0.0), "0 EV");
        assert_eq!(text(-0.01), "0 EV");
    }

    #[test]
    fn details_value_is_read_back() {
        assert_eq!(from_details("+0,33 EV"), Some(0.33));
        assert_eq!(from_details("-1.00 EV"), Some(-1.0));
        assert_eq!(from_details("–"), None);
    }

    #[test]
    fn jpeg_with_bias_is_read() {
        let dir = std::env::temp_dir().join(format!("graineo-expcomp-{}", std::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.jpg");
        let data: Vec<u16> = (0..16 * 16 * 3).map(|i| (i * 97 % 65536) as u16).collect();
        develop::export::write_jpeg(&develop::Rgb16 { width: 16, height: 16, data }, &p, 90).unwrap();
        let shot = library::export_meta::Shot { exposure_bias: Some(-2.0 / 3.0), ..Default::default() };
        let fields = library::imageio::ExportFields { shot: Some(shot), ..Default::default() };
        library::export_meta::write_own(&p, &library::export_meta::OwnFields { fields, width: 16, height: 16 }).unwrap();
        let v = read(&p).unwrap();
        assert!((v + 2.0 / 3.0).abs() < 0.01, "{v}");
        let c = ExposureComp::default();
        assert_eq!(c.get(&p, None), None);
        for _ in 0..200 {
            if c.generation() > 0 {
                break;
            }
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(c.get(&p, None).is_some_and(|v| (v + 2.0 / 3.0).abs() < 0.01));
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }
}
