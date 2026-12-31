//! What an import will make, before it starts (compact target overview of the import window) and what it made
//! afterwards (details of the result). Before: sums only (cameras, new folders, photos, bytes) and, per camera, its
//! number of photos and where they go; never single files or days. After: the folders with their photos and the
//! files that got another name. Pure functions over the candidates; the window runs [`overview`] in the background
//! (it checks which folders exist).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::card_import::Candidate;
use crate::import_steps::Placement;

/// One camera of the overview.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CameraRow {
    /// the camera as the file names it ("SIGMA DP2 Quattro"; [`crate::camera_names::UNKNOWN`] without a model)
    pub label: String,
    /// the folders its photos go to, as far as they are the same for all ("FOVEON/DP2Q"; empty when they share no
    /// level, e.g. the day comes first)
    pub folder: String,
    pub photos: usize,
    /// number of distinct folders its photos go to
    pub folders: usize,
}

/// The overview of an import that copies (or moves).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overview {
    /// sorted by label
    pub cameras: Vec<CameraRow>,
    /// photos (RAW+JPEG = one)
    pub photos: usize,
    pub bytes: u64,
    /// distinct folders below the target the photos go to (relative)
    pub folders: usize,
    /// of those, how many do not exist yet
    pub new_folders: usize,
    /// photos without a capture date in the file (they go by the file's date)
    pub no_date: usize,
    /// photos without a camera model (`Unknown`), counted only when the pattern uses the camera
    pub no_model: usize,
}

/// The overview for `cands` (the files that will be copied; duplicates already left out) placed by `at` below
/// `at.target`. `exists` says whether a folder exists (called once per distinct folder). `None` when `stop` was set
/// meanwhile (the window asked for another overview).
pub fn overview(cands: &[Candidate], at: &Placement, exists: &dyn Fn(&Path) -> bool, stop: &AtomicBool) -> Option<Overview> {
    let groups = crate::card_import::photos(cands);
    let by_camera = crate::folder_pattern::uses_camera(at.pattern);
    let mut o = Overview { photos: groups.len(), bytes: cands.iter().map(|k| k.size).sum(), ..Default::default() };
    let mut all: BTreeSet<PathBuf> = BTreeSet::new();
    let mut per: BTreeMap<String, (usize, BTreeSet<PathBuf>)> = BTreeMap::new();
    for g in &groups {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let k = g[0];
        let label = k.body.as_ref().and_then(|b| b.model.as_deref()).map(|m| label_of(at, m, k)).unwrap_or_else(|| crate::camera_names::UNKNOWN.to_string());
        if k.capture.is_none() {
            o.no_date += 1;
        }
        if by_camera && k.body.as_ref().and_then(|b| b.model.as_ref()).is_none() {
            o.no_model += 1;
        }
        let e = per.entry(label).or_default();
        e.0 += 1;
        for m in g {
            let d = at.dir(Path::new(""), m);
            e.1.insert(d.clone());
            all.insert(d);
        }
    }
    o.folders = all.len();
    o.new_folders = all.iter().filter(|d| !d.as_os_str().is_empty() && !exists(&at.target.join(d))).count();
    o.cameras = per.into_iter().map(|(label, (photos, dirs))| CameraRow { label, folder: common_prefix(&dirs), photos, folders: dirs.len() }).collect();
    Some(o)
}

/// "SIGMA DP2 Quattro" for a model, from the table when it is there.
fn label_of(at: &Placement, model: &str, k: &Candidate) -> String {
    match at.cameras.entry(model) {
        Some(e) => e.label(),
        None => crate::camera_names::Entry { model: model.to_string(), make: k.body.as_ref().and_then(|b| b.make.clone()).unwrap_or_default(), folder: String::new(), sensor: crate::camera_names::Sensor::Bayer }.label(),
    }
}

/// The leading folder levels all of `dirs` share, joined with `/`.
fn common_prefix(dirs: &BTreeSet<PathBuf>) -> String {
    let mut it = dirs.iter();
    let Some(first) = it.next() else { return String::new() };
    let mut common: Vec<String> = first.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    for d in it {
        let n = d.components().zip(&common).take_while(|(a, b)| a.as_os_str().to_string_lossy() == b.as_str()).count();
        common.truncate(n);
    }
    common.join("/")
}

/// What an import made, for "Details" of the result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Made {
    /// folders (relative to the target, `/`-separated) with the number of files copied into them
    pub folders: Vec<(String, usize)>,
    /// files that got another name because one of that name was there already (`NAME-1.EXT`)
    pub renamed: usize,
}

/// [`Made`] from the files copied (`sources[i]` → `targets[i]`) below `target`.
pub fn made(target: &Path, sources: &[PathBuf], targets: &[PathBuf]) -> Made {
    let mut folders: BTreeMap<String, usize> = BTreeMap::new();
    for t in targets {
        let dir = t.parent().unwrap_or(Path::new(""));
        let rel = dir.strip_prefix(target).unwrap_or(dir);
        let rel = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
        *folders.entry(rel).or_default() += 1;
    }
    let renamed = sources.iter().zip(targets).filter(|(s, t)| s.file_name() != t.file_name()).count();
    Made { folders: folders.into_iter().collect(), renamed }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_names::{Body, Table};

    fn cand(name: &str, make: &str, model: Option<&str>, day: &str, size: u64) -> Candidate {
        Candidate {
            path: PathBuf::from("/card/DCIM").join(name),
            size,
            format: crate::format_from_extension(name).unwrap_or("JPG").to_string(),
            tag: day.into(),
            capture: Some(format!("{day}T10:00:00")),
            body: model.map(|m| Body::new(Some(make), Some(m), None)),
            ..Default::default()
        }
    }

    fn placement<'a>(target: &'a Path, pattern: &'a str, t: &'a Table) -> Placement<'a> {
        Placement { target, by_date: true, pattern, backup: None, camera: None, cameras: t, naming: None }
    }

    /// A mixed card: photos of three cameras go to three camera folders; RAW+JPEG counts once; a photo without a
    /// model goes to `Unknown`.
    #[test]
    fn mixed_card_goes_to_camera_folders() {
        let mut t = Table::default();
        t.learn(&Body::new(Some("SIGMA"), Some("SIGMA DP2 Quattro"), None), "X3F");
        t.learn(&Body::new(Some("RICOH IMAGING COMPANY, LTD."), Some("RICOH GR IIIx"), None), "DNG");
        t.cameras[0].folder = "DP2Q".into();
        t.cameras[1].folder = "RICOH/GR3X".into();
        t.sensor_names = ["FOVEON".into(), "BAYER".into(), String::new()];
        let cands = vec![
            cand("DP2Q_0412.X3F", "SIGMA", Some("SIGMA DP2 Quattro"), "2026-12-13", 50),
            cand("DP2Q_0413.X3F", "SIGMA", Some("SIGMA DP2 Quattro"), "2026-12-12", 50),
            cand("GR3X_0098.DNG", "RICOH IMAGING COMPANY, LTD.", Some("RICOH GR IIIx"), "2026-12-13", 30),
            cand("GR3X_0098.JPG", "RICOH IMAGING COMPANY, LTD.", Some("RICOH GR IIIx"), "2026-12-13", 10),
            cand("DSCF0001.RAF", "FUJIFILM", Some("X-T5"), "2026-12-13", 40),
            Candidate { capture: None, ..cand("SCAN.JPG", "", None, "2026-12-13", 5) },
        ];
        let target = Path::new("/lib");
        let existing = [PathBuf::from("/lib/FOVEON/DP2Q/20261212")];
        let at = placement(target, "{Sensor}/{Camera}/{YYYY}{MM}{DD}", &t);
        let o = overview(&cands, &at, &|p| existing.iter().any(|e| e == p), &AtomicBool::new(false)).unwrap();
        assert_eq!(o.photos, 5);
        assert_eq!(o.bytes, 185);
        assert_eq!((o.folders, o.new_folders), (5, 4));
        assert_eq!((o.no_date, o.no_model), (1, 1));
        let rows: Vec<(&str, &str, usize, usize)> = o.cameras.iter().map(|r| (r.label.as_str(), r.folder.as_str(), r.photos, r.folders)).collect();
        assert_eq!(
            rows,
            vec![
                ("FUJIFILM X-T5", "X-Trans/X-T5/20261213", 1, 1),
                ("RICOH GR IIIx", "BAYER/RICOH/GR3X/20261213", 1, 1),
                ("SIGMA DP2 Quattro", "FOVEON/DP2Q", 2, 2),
                ("Unknown", "Unknown/Unknown/20261213", 1, 1),
            ]
        );
        // the default pattern: the camera does not matter, no "Unknown" counted
        let at = placement(target, "", &t);
        let o = overview(&cands, &at, &|_| false, &AtomicBool::new(false)).unwrap();
        assert!(overview(&cands, &at, &|_| false, &AtomicBool::new(true)).is_none(), "stopped");
        assert_eq!((o.folders, o.new_folders, o.no_model), (2, 2, 0));
    }

    /// The same name twice in one target folder: the second gets `-1` and is counted as renamed.
    #[test]
    fn made_counts_folders_and_renamed_files() {
        let target = Path::new("/lib");
        let sources = [PathBuf::from("/a/DCIM/100/IMG_1.JPG"), PathBuf::from("/a/DCIM/101/IMG_1.JPG"), PathBuf::from("/a/DCIM/101/IMG_2.JPG")];
        let targets = [PathBuf::from("/lib/Bayer/X/2026-12-13/IMG_1.JPG"), PathBuf::from("/lib/Bayer/X/2026-12-13/IMG_1-1.JPG"), PathBuf::from("/lib/Bayer/X/2026-12-14/IMG_2.JPG")];
        let m = made(target, &sources, &targets);
        assert_eq!(m.folders, vec![("Bayer/X/2026-12-13".to_string(), 2), ("Bayer/X/2026-12-14".to_string(), 1)]);
        assert_eq!(m.renamed, 1);
    }
}
