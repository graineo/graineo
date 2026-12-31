//! New file names of an import that copies or moves ([`crate::name_pattern`]): one stem per photo, the same for its RAW,
//! its JPEG, their sidecars and the second copy.
//!
//! The running number comes from the photo's place in the order, not from what is on disk: an import that goes on after
//! an interruption gives every photo the number it had. A stem that another file has in the target or in the second
//! copy gets `-1`, `-2` …; the photo's own copies of an interrupted run are recognised by their content and used again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::card_import::Candidate;
use crate::import_steps::Placement;
use crate::name_pattern::{self, Photo};
use crate::stem_index::{key, split, StemIndex};

/// The naming of one import.
#[derive(Debug, Default)]
pub struct Naming {
    pattern: String,
    start: u32,
    /// the folders looked at so far
    folders: RefCell<HashMap<PathBuf, StemIndex>>,
    /// per folders and wanted stem the number to try next: the lower ones went to earlier photos of this run
    next: RefCell<HashMap<(Vec<PathBuf>, String), usize>>,
}

impl Naming {
    /// `None`: the photos keep their names.
    pub fn new(pattern: &str, start: u32) -> Option<Naming> {
        (!name_pattern::keeps_names(pattern)).then(|| Naming { pattern: pattern.to_string(), start, ..Default::default() })
    }

    pub fn uses_serial(&self) -> bool {
        name_pattern::uses_serial(&self.pattern)
    }

    /// The stem the pattern gives the photo `group`, the `index`-th of the order (before looking at the folders).
    pub fn wanted(&self, group: &[&Candidate], index: usize, at: &Placement) -> String {
        let Some(lead) = group.iter().find(|k| crate::is_raw(&k.format)).or(group.first()) else { return String::new() };
        let name = file_name(&lead.path);
        let camera = if name_pattern::uses_camera(&self.pattern) { at.vars(lead) } else { crate::folder_pattern::CameraVars::unknown() };
        let capture = lead.capture.as_deref().or(Some(lead.tag.as_str()).filter(|t| crate::card_import::is_day(t)));
        name_pattern::stem_for(&self.pattern, &Photo { stem: split(&name).0, capture, camera: &camera, number: u64::from(self.start) + index as u64 })
    }

    /// The stem for the copies of `group`: [`Naming::wanted`], or with a number behind it when another photo has it.
    pub fn stem(&self, group: &[&Candidate], index: usize, at: &Placement) -> Result<String, String> {
        let wanted = self.wanted(group, index, at);
        let mut dirs: Vec<PathBuf> = Vec::new();
        for k in group {
            for d in std::iter::once(at.target).chain(at.backup).map(|b| at.dir(b, k)) {
                if !dirs.contains(&d) {
                    dirs.push(d);
                }
            }
        }
        let mut sums: Vec<Option<Option<String>>> = vec![None; group.len()];
        let place = (dirs.clone(), key(&wanted));
        let first = self.next.borrow().get(&place).copied().unwrap_or(0);
        for n in first.. {
            let stem = if n == 0 { wanted.clone() } else { format!("{wanted}-{n}") };
            let mut free = true;
            for d in &dirs {
                if !self.free(d, &stem, group, &mut sums, at)? {
                    free = false;
                    break;
                }
            }
            if free {
                self.next.borrow_mut().insert(place, n + 1);
                return Ok(stem);
            }
        }
        Ok(wanted)
    }

    /// Has no other photo the stem in `dir`? Copies of this photo itself do not count, nor do sidecars beside them.
    fn free(&self, dir: &Path, stem: &str, group: &[&Candidate], sums: &mut [Option<Option<String>>], at: &Placement) -> Result<bool, String> {
        let mut folders = self.folders.borrow_mut();
        let index = match folders.entry(dir.to_path_buf()) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(StemIndex::read(dir).map_err(|e| format!("{}: {e}", dir.display()))?),
        };
        // a file that came since the folder was read
        for k in group {
            let n = format!("{stem}{}", split(&file_name(&k.path)).1);
            if std::fs::symlink_metadata(dir.join(&n)).is_ok() {
                index.add(n);
            }
        }
        let names: Vec<String> = index.with_stem(stem).to_vec();
        let mut own = false;
        for n in names.iter().filter(|n| !n.to_lowercase().ends_with(".xmp")) {
            let Ok(m) = std::fs::metadata(dir.join(n)) else { continue };
            let Some(i) = group.iter().position(|k| key(&format!("{stem}{}", split(&file_name(&k.path)).1)) == key(n)) else { return Ok(false) };
            if m.len() != group[i].size {
                return Ok(false);
            }
            let ours = sums[i].get_or_insert_with(|| sum_of(group[i], at)).clone();
            if ours.is_none() || crate::reconcile::partial_sum(&dir.join(n)) != ours {
                return Ok(false);
            }
            own = true;
        }
        Ok(own || !names.iter().any(|n| dir.join(n).exists()))
    }

    /// `path` is there now.
    pub fn note(&self, path: &Path) {
        let Some(dir) = path.parent() else { return };
        if let Some(i) = self.folders.borrow_mut().get_mut(dir) {
            i.add(file_name(path));
        }
    }
}

fn sum_of(k: &Candidate, at: &Placement) -> Option<String> {
    if k.partial.is_some() {
        return k.partial.clone();
    }
    if crate::import_source::is_camera(&k.path) {
        let (_, rel) = crate::import_source::parts(&k.path)?;
        return crate::import_source::partial_of(at.camera?, &rel, k.size).ok();
    }
    crate::reconcile::partial_sum(&k.path)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
