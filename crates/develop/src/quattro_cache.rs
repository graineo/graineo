//! Quattro and Classic: the kept preparations, one entry per photo.
//!
//! A photo has up to three results of [`crate::quattro`]'s preparation, computed once and shared
//! ([`pools::Shared`]: opening and the Sigma base run in parallel in the app):
//! - the **front**: x3fuse-core's preparation up to the layers in the camera space ([`crate::quattro::Front`]), the
//!   part the quick and the full preparation have in common; kept only until both have taken it over,
//! - the **quick** preparation for the first picture (without the first noise reduction stage), or the only one where
//!   the stage does not apply ([`Kind::Only`]),
//! - the **full** preparation per way of computing ([`Exec`]; the app uses one).
//!
//! **Budget:** at most [`MAX_PHOTOS`] photos (on screen, preloaded, previous) and [`budget`] bytes together; the least
//! recently used photo goes first, the photo used last always stays. A photo counts once with all its results, so
//! going back to the previous photo finds everything it had (with one entry per result, two photos with the first
//! stage already needed four and every opening pushed out what the way back needed).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::quattro::{Front, Prepared};
use crate::quattro_hi::gpu::Exec;
use crate::RenderVariant;

pub(crate) type Done = Result<Arc<Prepared>, String>;
pub(crate) type FrontDone = Result<Arc<Front>, String>;
type Slot = pools::Shared<Done>;

/// Most photos kept at the same time (the one on screen, the preloaded next one, the previous one).
pub const MAX_PHOTOS: usize = 3;

/// Memory for the kept preparations together: a tenth of the machine's memory, at least 0.6 GB (one photo with its
/// quick and full preparation), at most 2 GB. 16 GB: 1.6 GB = three Quattro photos at high ISO.
pub fn budget() -> usize {
    let total = pools::physical_memory().unwrap_or(8 << 30) as usize;
    (total / 10).clamp(600 << 20, 2 << 30)
}

/// Which preparation of a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// for the first picture, before the first noise reduction stage
    Quick,
    /// with the first stage, computed the way `Exec`
    Full(Exec),
    /// quick and full are the same (the first stage does not apply: capture ISO, Classic)
    Only,
}

/// One kept result and its size (0 while it is computed).
struct Kept<T> {
    slot: Arc<pools::Shared<T>>,
    bytes: usize,
}

impl<T> Kept<T> {
    fn new() -> Self {
        Self { slot: Arc::new(pools::Shared::new()), bytes: 0 }
    }
}

struct Photo {
    file: PathBuf,
    /// variant of the development ([`RenderVariant`]); only Classic photos have another than the standard, each
    /// variant is its own entry
    variant: RenderVariant,
    front: Option<Kept<FrontDone>>,
    /// [`Kind::Quick`] or [`Kind::Only`]
    first: Option<Kept<Done>>,
    full: Vec<(Exec, Kept<Done>)>,
}

impl Photo {
    fn bytes(&self) -> usize {
        self.front.as_ref().map_or(0, |k| k.bytes) + self.first.as_ref().map_or(0, |k| k.bytes) + self.full.iter().map(|(_, k)| k.bytes).sum::<usize>()
    }

    fn kept(&mut self, kind: Kind) -> &mut Kept<Done> {
        match kind {
            Kind::Quick | Kind::Only => self.first.get_or_insert_with(Kept::new),
            Kind::Full(exec) => {
                let i = match self.full.iter().position(|(e, _)| *e == exec) {
                    Some(i) => i,
                    None => {
                        self.full.push((exec, Kept::new()));
                        self.full.len() - 1
                    }
                };
                &mut self.full[i].1
            }
        }
    }

    /// The finished result `slot` (of kind `kind`): its size, or dropped after an error; the front goes once the quick
    /// and a full preparation are there.
    fn settle(&mut self, kind: Kind, slot: &Arc<Slot>, done: &Done) {
        let same = |k: &Kept<Done>| Arc::ptr_eq(&k.slot, slot);
        match (kind, done) {
            (Kind::Quick | Kind::Only, Ok(p)) => self.first.iter_mut().filter(|k| same(k)).for_each(|k| k.bytes = p.bytes()),
            (Kind::Full(_), Ok(p)) => self.full.iter_mut().filter(|(_, k)| same(k)).for_each(|(_, k)| k.bytes = p.bytes()),
            (Kind::Quick | Kind::Only, Err(_)) => {
                if self.first.as_ref().is_some_and(same) {
                    self.first = None;
                }
            }
            (Kind::Full(_), Err(_)) => self.full.retain(|(_, k)| !same(k)),
        }
        let quick_done = self.first.as_ref().is_some_and(|k| k.slot.is_done());
        if quick_done && self.full.iter().any(|(_, k)| k.slot.is_done()) {
            self.front = None;
        }
    }
}

fn cache() -> &'static Mutex<Vec<Photo>> {
    static CACHE: Mutex<Vec<Photo>> = Mutex::new(Vec::new());
    &CACHE
}

fn lock() -> std::sync::MutexGuard<'static, Vec<Photo>> {
    cache().lock().unwrap_or_else(|e| e.into_inner())
}

/// Drops the least recently used photos beyond [`MAX_PHOTOS`] or the [`budget`]; the newest stays.
fn trim(c: &mut Vec<Photo>) {
    while c.len() > MAX_PHOTOS {
        c.remove(0);
    }
    let budget = budget();
    while c.len() > 1 && c.iter().map(Photo::bytes).sum::<usize>() > budget {
        c.remove(0);
    }
}

/// The preparation `kind` of `file` (canonical path): kept, awaited, or computed by `compute` and kept. The photo
/// becomes the most recently used.
pub(crate) fn get(file: &Path, variant: RenderVariant, kind: Kind, compute: impl FnOnce() -> Done) -> Done {
    let slot = {
        let mut c = lock();
        let photo = match c.iter().position(|p| p.file == file && p.variant == variant) {
            Some(i) => c.remove(i),
            None => Photo { file: file.to_path_buf(), variant, front: None, first: None, full: Vec::new() },
        };
        c.push(photo);
        let slot = c.last_mut().expect("just pushed").kept(kind).slot.clone();
        trim(&mut c);
        slot
    };
    let r = slot.get_or_compute(compute);
    let mut c = lock();
    if let Some(p) = c.iter_mut().find(|p| p.file == file && p.variant == variant) {
        p.settle(kind, &slot, &r);
    }
    trim(&mut c);
    r
}

/// The front of `file` (x3fuse-core's part, shared by the quick and the full preparation): kept while the photo
/// still needs it, otherwise computed here for this caller only.
pub(crate) fn front(file: &Path, compute: impl FnOnce() -> FrontDone) -> FrontDone {
    let slot = {
        let mut c = lock();
        match c.iter_mut().find(|p| p.file == file) {
            Some(p) => p.front.get_or_insert_with(Kept::new).slot.clone(),
            None => return compute(),
        }
    };
    let r = slot.get_or_compute(compute);
    let mut c = lock();
    if let Some(p) = c.iter_mut().find(|p| p.file == file) {
        match (&r, p.front.as_mut().filter(|k| Arc::ptr_eq(&k.slot, &slot))) {
            (Ok(f), Some(k)) => k.bytes = f.bytes(),
            (Err(_), Some(_)) => p.front = None,
            _ => {}
        }
    }
    trim(&mut c);
    r
}

/// A finished preparation of `file` with the first stage (full or the only one), if kept; never computes or waits.
pub(crate) fn finished_full(file: &Path) -> Option<Arc<Prepared>> {
    let slot = {
        let c = lock();
        let p = c.iter().find(|p| p.file == file)?;
        let only = p.first.as_ref().filter(|_| p.full.is_empty()).map(|k| &k.slot);
        only.into_iter().chain(p.full.iter().map(|(_, k)| &k.slot)).find(|s| s.is_done())?.clone()
    };
    slot.get_or_compute(|| Err(String::new())).ok()
}

/// Is a preparation of `file` running right now? For measurements.
pub fn is_preparing(file: &Path) -> bool {
    lock().iter().filter(|p| p.file == file).any(|p| {
        p.front.as_ref().is_some_and(|k| k.slot.is_running()) || p.first.as_ref().is_some_and(|k| k.slot.is_running()) || p.full.iter().any(|(_, k)| k.slot.is_running())
    })
}

/// Drops everything kept for `file`.
pub fn forget(file: &Path) {
    lock().retain(|p| p.file != file);
}

/// Drops everything kept.
pub fn clear() {
    lock().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_is_bounded() {
        let b = budget();
        assert!((600 << 20..=2 << 30).contains(&b), "{b}");
    }

    #[test]
    fn a_photo_counts_once_with_all_its_results() {
        let mut c = Vec::new();
        for i in 0..3 {
            let mut p = Photo { file: PathBuf::from(format!("/photo{i}")), variant: RenderVariant::Standard, front: None, first: None, full: Vec::new() };
            p.kept(Kind::Quick);
            p.kept(Kind::Full(Exec::Processor));
            p.kept(Kind::Full(Exec::GraphicsCard));
            c.push(p);
        }
        trim(&mut c);
        assert_eq!(c.len(), 3, "three photos with three results each stay");
        c.push(Photo { file: PathBuf::from("/photo3"), variant: RenderVariant::Standard, front: None, first: None, full: Vec::new() });
        trim(&mut c);
        assert_eq!(c.iter().map(|p| p.file.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["/photo1", "/photo2", "/photo3"]);
    }

    #[test]
    fn the_front_goes_once_quick_and_full_are_there() {
        let mut p = Photo { file: PathBuf::from("/photo"), variant: RenderVariant::Standard, front: Some(Kept::new()), first: None, full: Vec::new() };
        let quick = p.kept(Kind::Quick).slot.clone();
        let full = p.kept(Kind::Full(Exec::Processor)).slot.clone();
        let failed: Done = Err("test".into());
        // an error drops its own result only
        let _ = quick.get_or_compute(|| failed.clone());
        p.settle(Kind::Quick, &quick, &failed);
        assert!(p.first.is_none() && p.front.is_some());
        let _ = full.get_or_compute(|| failed.clone());
        p.settle(Kind::Full(Exec::Processor), &full, &failed);
        assert!(p.full.is_empty() && p.front.is_some());
    }
}
