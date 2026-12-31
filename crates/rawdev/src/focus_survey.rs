//! What the first pass over a focus stack found out ([`focus::Survey`]), kept: leaving a frame out, taking it back and
//! another border need no file read for their first picture, and the files only once for the full resolution.
//!
//! One survey stays in memory, that of the photo worked on, as long as the operating mode leaves room for it and the
//! system is not short of memory. The same survey lies in the cache of the merges (`<key>-survey.hdrc`, one per stack,
//! under a key that knows nothing of the settings; trimmed, tidied and emptied like the results).

use crate::focus_build::Build;
use crate::merged::{beside, cache_dir, is_live, memory_limit, MergedSource};
use focus::{Control, Error, Source, Survey};
use pools::platform::{memory_pressure, Pressure};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Stands in the place of the settings in the key ([`crate::merged`] keeps the files of this key with the photo).
pub(crate) const KEY: &str = "survey";

struct Kept {
    file: i64,
    id: Vec<u8>,
    survey: Arc<Survey>,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn kept() -> std::sync::MutexGuard<'static, Option<Kept>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a survey depends on: the algorithm and the files in their order. `None`: a file does not tell its time – then
/// nothing says whether it is still the same, and nothing is kept.
pub(crate) fn id(sources: &[PathBuf]) -> Option<Vec<u8>> {
    let mut id = focus::ALGO_VERSION.to_le_bytes().to_vec();
    for p in sources {
        let m = sysdirs::vfs::metadata(p).ok()?;
        let t = m.modified().ok()?.duration_since(sysdirs::clock::UNIX_EPOCH).ok()?;
        let name = p.file_name()?.as_encoded_bytes();
        id.extend([name.len() as u64, m.len()].into_iter().flat_map(u64::to_le_bytes));
        id.extend(t.as_nanos().to_le_bytes());
        id.extend(name);
    }
    Some(id)
}

fn path(file: i64) -> Option<PathBuf> {
    let key = crate::host::get().merge_keys_for(file, &[KEY])?.pop()?;
    Some(cache_dir().join(format!("{key}-survey.hdrc")))
}

/// Where the survey of a stack would come from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Known {
    Memory,
    File,
    No,
}

/// What [`of`] will find, for judging how long it takes (a file that turns out not to fit is noticed there).
pub(crate) fn known(src: &MergedSource) -> Known {
    let id = id(&src.sources);
    if id.is_some() && kept().as_ref().map(|k| &k.id) == id.as_ref() {
        Known::Memory
    } else if id.is_some() && path(src.file).is_some_and(|p| p.is_file()) {
        Known::File
    } else {
        Known::No
    }
}

/// The survey of the stack `src`: from memory, from the cache, or made now.
pub(crate) fn of(src: &MergedSource, source: &dyn Source, ctl: &Control) -> Result<Arc<Survey>, Error> {
    of_at(src, path(src.file), source, None, ctl)
}

/// [`of`]; `build` is told every frame, if they have to be read.
pub(crate) fn watched(src: &MergedSource, source: &dyn Source, build: Option<&Build>, ctl: &Control) -> Result<Arc<Survey>, Error> {
    of_at(src, path(src.file), source, build, ctl)
}

fn of_at(src: &MergedSource, path: Option<PathBuf>, source: &dyn Source, build: Option<&Build>, ctl: &Control) -> Result<Arc<Survey>, Error> {
    let id = id(&src.sources);
    if let (Some(id), Some(k)) = (&id, kept().as_ref()) {
        if k.id == *id {
            return Ok(k.survey.clone());
        }
    }
    let stored = match (&id, &path) {
        (Some(id), Some(path)) => hdr::profile("focus-survey-read", || Survey::read(path, id, source, ctl))?,
        _ => None,
    };
    let made = stored.is_none();
    let survey = Arc::new(match stored {
        Some(s) => s,
        None => match build {
            Some(b) => focus::survey_watched(source, &|ground, a| b.arrived(ground, a), ctl)?,
            None => focus::survey(source, true, ctl)?,
        },
    });
    if let Some(id) = id {
        if let (true, Some(path)) = (made, path) {
            let (survey, id) = (survey.clone(), id.clone());
            beside(move || {
                let _ = store(&survey, &path, &id);
            });
        }
        keep(src.file, id, &survey);
    }
    Ok(survey)
}

fn store(survey: &Survey, path: &Path, id: &[u8]) -> std::io::Result<()> {
    sysdirs::cache_root::create_dir_all(cache_dir())?;
    survey.write(path, id)
}

fn keep(file: i64, id: Vec<u8>, survey: &Arc<Survey>) {
    *kept() = None;
    if !is_live(file) || survey.bytes() > memory_limit() || memory_pressure() != Pressure::Normal {
        return;
    }
    *kept() = Some(Kept { file, id, survey: survey.clone() });
    watch(survey);
}

/// Gives the memory back as soon as the system is short of it.
fn watch(survey: &Arc<Survey>) {
    let watched = Arc::downgrade(survey);
    sysdirs::thread::spawn(move || {
        let same = |k: &Option<Kept>| k.as_ref().is_some_and(|k| std::ptr::eq(Arc::as_ptr(&k.survey), watched.as_ptr()));
        while same(&kept()) {
            if memory_pressure() != Pressure::Normal {
                crate::focus_corrected::release();
                let mut k = kept();
                if same(&k) {
                    *k = None;
                }
                return;
            }
            sysdirs::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// The user works on the photo `file` now (−1: on none): what was kept for another one goes.
pub(crate) fn live(file: i64) {
    kept().take_if(|k| k.file != file);
}

/// Bytes kept in memory now.
pub(crate) fn bytes() -> u64 {
    kept().as_ref().map_or(0, |k| k.survey.bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use focus::synth::{scene, Shot, Stack};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct Counted(Stack, AtomicUsize);

    impl Source for Counted {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn load(&self, i: usize) -> Result<focus::frames::Frame, Error> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.load(i)
        }
    }

    /// Memory, then the cache, then the files: a survey is used as long as it belongs to these files, and only the photo
    /// worked on keeps it in memory.
    #[test]
    fn a_survey_is_made_once() {
        const FILE: i64 = 4711;
        let dir = std::env::temp_dir().join(format!("graineo-focus-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sources: Vec<PathBuf> = (0..3).map(|i| dir.join(format!("{i}.dng"))).collect();
        sources.iter().for_each(|p| std::fs::write(p, b"frame").unwrap());
        let shot = Shot { w: 320, h: 240, n: 3, blur: 1.1, breathing: 0.0025, radial: 0.0, shake: 0.0, drift: 0.0, gain: 0.0004, read: 1e-6 };
        let source = Counted(Stack::new(scene("slope", &shot), shot, 1), AtomicUsize::new(0));
        let src = MergedSource::new_focus(FILE, sources.clone(), Default::default(), "k".into(), String::new());
        let file = dir.join("k-survey.hdrc");
        let cancel = AtomicBool::new(false);
        let ctl = Control { cancel: &cancel, progress: &|_| {} };
        // files read for it
        let loads = || {
            let before = source.1.load(Ordering::Relaxed);
            of_at(&src, Some(file.clone()), &source, None, &ctl).unwrap();
            while crate::merged::cache_busy() {
                std::thread::sleep(Duration::from_millis(5));
            }
            source.1.load(Ordering::Relaxed) - before
        };
        // not worked on: nothing stays in memory, the file does
        assert_eq!((loads(), bytes()), (3, 0));
        crate::merged::set_live(Some(FILE));
        assert_eq!(loads(), 1, "from the cache, with the reference frame");
        if memory_pressure() == Pressure::Normal {
            assert!(bytes() > 0);
            assert_eq!(loads(), 0, "from memory");
        }
        // a file changed: made again, and the one in the cache replaced
        std::fs::write(&sources[1], b"another frame").unwrap();
        assert_eq!(loads(), 3);
        crate::merged::set_live(None);
        assert_eq!(bytes(), 0);
        assert_eq!(loads(), 1);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(loads(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
