//! Write test of the export target in the background: a hanging network drive must not freeze the interface.
//! `start` runs `library::write_target::probe` in a helper thread; the UI polls `poll` once per frame.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;
use sysdirs::clock::Instant;

/// How long the target may take before the export is refused with "not answering".
pub const LIMIT: Duration = Duration::from_secs(20);

pub enum Poll {
    Waiting,
    Ready,
    Failed(String),
}

pub struct ExportProbe {
    rx: mpsc::Receiver<Result<(), String>>,
    started: Instant,
    pub dir: PathBuf,
}

impl ExportProbe {
    pub fn start(ctx: &egui::Context, dir: PathBuf) -> Self {
        // browser: the downloads folder belongs to the engine worker (its files go to the browser's downloads);
        // nothing to test here, the interface has no threads and no files of its own
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        if dir == std::path::Path::new(crate::file_dialog::DOWNLOADS) {
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(Ok(()));
            return Self { rx, started: Instant::now(), dir };
        }
        Self::start_with(ctx, dir.clone(), move |d| library::write_target::probe(d))
    }

    /// Like [`Self::start`] for the export window: a folder on a drive that is not connected (`/Volumes/NAS/…` without
    /// `/Volumes/NAS`) fails at once with "Laufwerk „NAS“ ist nicht verbunden" – the export itself would report it
    /// only when it starts. The other answers are the same.
    pub fn start_before_export(ctx: &egui::Context, dir: PathBuf) -> Self {
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        return Self::start(ctx, dir);
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        Self::start_with(ctx, dir.clone(), move |d| {
            if let Some(volume) = missing_volume(d) {
                return Err(format!("Laufwerk „{a}“ ist nicht verbunden", a = volume));
            }
            library::write_target::probe(d)
        })
    }

    fn start_with(ctx: &egui::Context, dir: PathBuf, probe: impl FnOnce(&std::path::Path) -> Result<(), String> + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let (d, ctx) = (dir.clone(), ctx.clone());
        let spawned = sysdirs::thread::Builder::new().name("export-probe".into()).spawn(move || {
            let _ = tx.send(probe(&d));
            ctx.request_repaint();
        });
        let _ = spawned;
        Self { rx, started: Instant::now(), dir }
    }

    pub fn poll(&self) -> Poll {
        match self.rx.try_recv() {
            Ok(Ok(())) => Poll::Ready,
            Ok(Err(e)) => Poll::Failed(e),
            Err(mpsc::TryRecvError::Empty) if self.started.elapsed() < LIMIT => Poll::Waiting,
            Err(mpsc::TryRecvError::Empty) => Poll::Failed(format!("Zielordner antwortet nicht: {}", sysdirs::display_path(&self.dir))),
            Err(mpsc::TryRecvError::Disconnected) => Poll::Failed(format!("Zielordner nicht beschreibbar: {}", sysdirs::display_path(&self.dir))),
        }
    }
}

/// The name of the drive of `dir` when it is not connected: the first folder below a mount root (`/Volumes`, `/mnt`,
/// `/media`) that does not exist.
fn missing_volume(dir: &std::path::Path) -> Option<String> {
    let mut parts = dir.components();
    let root = parts.next()?;
    let mount = parts.next()?.as_os_str().to_str()?;
    if !matches!(root, std::path::Component::RootDir) || !matches!(mount, "Volumes" | "mnt" | "media") {
        return None;
    }
    let name = parts.next()?.as_os_str().to_string_lossy().into_owned();
    let volume = std::path::Path::new("/").join(mount).join(&name);
    sysdirs::vfs::metadata(&volume).is_err().then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_that_is_not_connected_is_named() {
        assert_eq!(missing_volume(std::path::Path::new("/Volumes/graineo-no-such-drive/Fotos/Export")).as_deref(), Some("graineo-no-such-drive"));
        assert_eq!(missing_volume(std::path::Path::new("/Users/x/Bilder")), None);
        assert_eq!(missing_volume(std::path::Path::new("/Volumes")), None);
    }

    fn wait(p: &ExportProbe) -> Poll {
        for _ in 0..200 {
            match p.poll() {
                Poll::Waiting => sysdirs::thread::sleep(Duration::from_millis(10)),
                other => return other,
            }
        }
        Poll::Waiting
    }

    /// The probe runs off the calling thread: a slow target leaves `poll` waiting instead of blocking.
    #[test]
    fn slow_probe_does_not_block_the_caller() {
        let ctx = egui::Context::default();
        let t0 = Instant::now();
        let p = ExportProbe::start_with(&ctx, PathBuf::from("/x"), |_| {
            sysdirs::thread::sleep(Duration::from_millis(300));
            Ok(())
        });
        assert!(t0.elapsed() < Duration::from_millis(200));
        assert!(matches!(p.poll(), Poll::Waiting));
        assert!(matches!(wait(&p), Poll::Ready));
    }

    #[test]
    fn failure_is_reported() {
        let ctx = egui::Context::default();
        let p = ExportProbe::start_with(&ctx, PathBuf::from("/x"), |_| Err("Zielordner nicht beschreibbar: /x".into()));
        assert!(matches!(wait(&p), Poll::Failed(e) if e.contains("nicht beschreibbar")));
    }
}
