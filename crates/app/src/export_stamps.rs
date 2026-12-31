//! "Überschreiben, wenn geändert" (fourth choice for a taken file name): which photos changed since their last
//! export with the same settings into the same folder. Per photo the index keeps a fingerprint of what was exported
//! (development + output settings) and when; a photo whose fingerprint is the same counts as unchanged and keeps its
//! file, every other one is written again and replaces it.
//!
//! Besides the full fingerprint (`state`: development + output settings) every stamp keeps the fingerprint of the
//! development alone (`dev`) and the name the export had ("Web 2048"): "seit Export geändert" compares the photo's
//! development now with `dev` of its latest export, whatever the target (`export_changed.rs`).
//!
//! It also keeps the running number and the file of the export: an export repeated for a part of the photos gives every
//! photo its number again and replaces only its own file ([`Index::again`]). Stamps of earlier versions have neither.
//!
//! Kept small in `<data_dir>/export-index.json` (English keys, format id and version): one line per photo and export
//! target, the oldest fall out beyond [`LIMIT`]. A broken file starts empty (everything counts as changed, nothing is
//! lost). Written when an export ends (`export_run`), never while one runs.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use engine::export_names::Past;
use serde::{Deserialize, Serialize};

pub const FILE: &str = "export-index.json";
const FORMAT: &str = "graineo-export-index";
const VERSION: u32 = 1;
/// Photos kept; the least recently exported fall out.
pub const LIMIT: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stamp {
    /// export target: template (or "") and folder
    target: String,
    photo: PathBuf,
    /// fingerprint of development and output settings
    state: u64,
    /// seconds since 1970
    at: u64,
    /// fingerprint of the development alone (0: unknown, the photo is never reported as changed)
    #[serde(default)]
    dev: u64,
    /// what the export was called ("Web 2048", "JPEG 85 · 2048 px")
    #[serde(default)]
    label: String,
    /// virtual copy (empty: the photo itself)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    copy: String,
    /// value of `{n}`, when the rules had one
    #[serde(default, skip_serializing_if = "Option::is_none")]
    number: Option<u32>,
    /// the file got a name of its own beside the planned one ("-2"): `number` stands for the file of another photo
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    beside: bool,
    /// the file written
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<PathBuf>,
}

/// A photo of an export: the original, what it is exported with and what its development was.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stamped {
    pub path: PathBuf,
    /// virtual copy (empty: the photo itself)
    pub copy: String,
    pub state: u64,
    pub dev: u64,
    /// value of `{n}`, when the rules have one
    pub number: Option<u32>,
    /// file name as planned
    pub planned: String,
    /// the file written (`None`: nothing written, the photo was skipped)
    pub file: Option<PathBuf>,
}

/// A photo of an export: original and virtual copy (empty: the photo itself).
pub(crate) type Photo = (PathBuf, String);

/// What earlier exports say about a repeated one ([`Index::again`]).
#[derive(Default)]
pub(crate) struct Again {
    /// per photo, its number and file in this target
    pub past: Vec<Past>,
    /// numbers other photos have in this target
    pub used: HashSet<u32>,
    /// files with a known photo, by their path in lower case
    owners: HashMap<String, Photo>,
    /// original file names (lower case, without extension) exported by versions that did not note the file
    unknown: HashMap<String, HashSet<PathBuf>>,
}

impl Again {
    /// May `photo` replace an existing `file`? Its own one, yes; the one of another photo, never. A file nobody is
    /// noted for (exported by an earlier version) only when its name comes from the original's (`by_name`) and no
    /// other photo of that name was exported.
    pub fn may_replace(&self, photo: &Photo, file: &Path, by_name: bool) -> bool {
        match self.owners.get(&file_key(file)) {
            Some(owner) => owner == photo,
            None => by_name && self.unknown.get(&stem_key(&photo.0)).is_none_or(|p| p.iter().all(|p| *p == photo.0)),
        }
    }
}

fn file_key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

fn stem_key(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// What the index knows of one export of a photo.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rec {
    state: u64,
    at: u64,
    dev: u64,
    label: String,
    number: Option<u32>,
    beside: bool,
    file: Option<PathBuf>,
}

/// Export target, original, virtual copy.
type Key = (String, PathBuf, String);

/// The latest export of a photo: when, with which development, under which name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Latest {
    pub at: u64,
    pub dev: u64,
    pub label: String,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    format: String,
    version: u32,
    stamps: Vec<Stamp>,
}

/// The index; loaded on first use.
#[derive(Default)]
pub(crate) struct Index {
    map: Option<HashMap<Key, Rec>>,
    path: Option<PathBuf>,
    /// per photo its latest export (any target); built when asked for, dropped by `record`
    latest: Option<HashMap<PathBuf, Latest>>,
    /// counts every `record`: whoever caches an answer built from the index compares it
    pub version: u64,
}

/// The target of an export: template (or none) and folder ("next to the original": "/").
pub(crate) fn target(template: Option<&str>, dir: &Path) -> String {
    format!("{}\u{1}{}", template.unwrap_or(""), dir.to_string_lossy())
}

/// Fingerprint of a text (FNV-1a, stable across versions, unlike `DefaultHasher`).
pub(crate) fn fingerprint(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// What makes a photo's file besides its stored development: the output size, the resampling filter, the output
/// sharpening and the doubling. They are set per export and never saved with the settings (`serde(skip)`), so the
/// serialised settings do not carry them; the fingerprint has to.
pub(crate) fn made_of(st: &develop::Settings) -> String {
    format!("{:?}|{:?}|{:?}|{}", st.output_size, st.output_filter, st.output_sharpen, st.output_upscale)
}

/// `stamps` without the photos that failed (`failed`: their originals): a failed photo gets no new stamp.
pub(crate) fn without_failed(stamps: &[Stamped], failed: &[PathBuf]) -> Vec<Stamped> {
    stamps.iter().filter(|s| !failed.contains(&s.path)).cloned().collect()
}

impl Index {
    #[cfg(test)]
    fn at(path: PathBuf) -> Index {
        Index { map: None, path: Some(path), ..Default::default() }
    }

    fn loaded(&mut self) -> &mut HashMap<Key, Rec> {
        let path = self.path.get_or_insert_with(|| library::data_dir().join(FILE)).clone();
        self.map.get_or_insert_with(|| load(&path))
    }

    /// Per photo: unchanged since its last export to `target` (same fingerprint)?
    pub fn unchanged(&mut self, target: &str, photos: &[Stamped]) -> Vec<bool> {
        let map = self.loaded();
        photos
            .iter()
            .map(|p| {
                let rec = |copy: &str| map.get(&(target.to_string(), p.path.clone(), copy.to_string()));
                // earlier versions kept one stamp for a photo and its copies
                rec(&p.copy).or_else(|| rec("").filter(|r| r.file.is_none())).is_some_and(|r| r.state == p.state)
            })
            .collect()
    }

    /// What a repeated export of `photos` to `target` has to keep. `beside` ("next to the original": the folder of the
    /// target is the one of the first photo of that export): any export with the same template beside the original.
    pub fn again(&mut self, target: &str, beside: bool, photos: &[Photo]) -> Again {
        let template = |t: &str| t.split('\u{1}').next().unwrap_or("").to_string();
        let here = |t: &str, path: &Path, r: &Rec| match beside {
            true => template(t) == template(target) && r.file.as_deref().and_then(Path::parent).zip(path.parent()).is_some_and(|(f, p)| f.starts_with(p)),
            false => t == target,
        };
        let chosen: HashSet<&Photo> = photos.iter().collect();
        let mut again = Again::default();
        let mut latest: HashMap<Photo, (u64, Past)> = HashMap::new();
        for ((t, path, copy), r) in self.loaded().iter() {
            let photo = (path.clone(), copy.clone());
            match &r.file {
                Some(f) => {
                    again.owners.insert(file_key(f), photo.clone());
                }
                None => {
                    again.unknown.entry(stem_key(path)).or_default().insert(path.clone());
                }
            }
            if !here(t, path, r) {
                continue;
            }
            if !chosen.contains(&photo) {
                again.used.extend(r.number.filter(|_| !r.beside));
            } else if latest.get(&photo).is_none_or(|(at, _)| *at < r.at) {
                latest.insert(photo, (r.at, Past { number: r.number, file: r.file.clone() }));
            }
        }
        again.past = photos.iter().map(|p| latest.get(p).map(|l| l.1.clone()).unwrap_or_default()).collect();
        again
    }

    /// Files written just now belong to the photos in `written`: no other photo has them any more (also when the
    /// export was cancelled afterwards and gets no stamps).
    pub fn claim(&mut self, written: &[Stamped]) {
        let owners: HashMap<String, (&PathBuf, &String)> = written.iter().filter_map(|s| Some((file_key(s.file.as_ref()?), (&s.path, &s.copy)))).collect();
        let mut changed = false;
        for ((_, path, copy), r) in self.loaded().iter_mut() {
            if r.file.as_ref().and_then(|f| owners.get(&file_key(f))).is_some_and(|o| *o != (path, copy)) {
                r.file = None;
                changed = true;
            }
        }
        if changed {
            self.version += 1;
            self.save();
        }
    }

    /// The originals exported to `target` in the export that ended at `at` (what a click in the history selects). A
    /// photo exported again later no longer belongs to the older export: the index keeps the latest per target.
    pub fn photos_at(&mut self, target: &str, at: u64) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.loaded().iter().filter(|((t, ..), r)| t == target && r.at == at).map(|((_, p, _), _)| p.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    /// Per photo its latest export (any target).
    pub fn latest(&mut self) -> &HashMap<PathBuf, Latest> {
        if self.latest.is_none() {
            let mut m: HashMap<PathBuf, Latest> = HashMap::new();
            for ((_, p, _), r) in self.loaded().iter() {
                if m.get(p).is_none_or(|l| l.at < r.at) {
                    m.insert(p.clone(), Latest { at: r.at, dev: r.dev, label: r.label.clone() });
                }
            }
            self.latest = Some(m);
        }
        self.latest.as_ref().expect("just built")
    }

    /// The photos have new paths (old, new); two may have swapped theirs.
    pub fn renamed(&mut self, moved: &[(PathBuf, PathBuf)]) {
        let new: HashMap<&PathBuf, &PathBuf> = moved.iter().map(|(a, b)| (a, b)).collect();
        let map = self.loaded();
        let taken: Vec<_> = map.keys().filter(|(_, p, _)| new.contains_key(p)).cloned().collect();
        if taken.is_empty() {
            return;
        }
        let recs: Vec<_> = taken.into_iter().filter_map(|k| map.remove(&k).map(|r| (k, r))).collect();
        for ((target, p, copy), r) in recs {
            let to = new[&p].clone();
            map.insert((target, to, copy), r);
        }
        self.latest = None;
        self.version += 1;
        self.save();
    }

    /// The photos were exported to `target` now.
    pub fn record(&mut self, target: &str, photos: &[Stamped], at: u64, label: &str) {
        if photos.is_empty() {
            return;
        }
        self.latest = None;
        self.version += 1;
        let map = self.loaded();
        for p in photos {
            let key = (target.to_string(), p.path.clone(), p.copy.clone());
            let (number, beside, file) = match (&p.file, map.get(&key)) {
                (Some(f), _) => (p.number, !f.file_name().is_some_and(|n| n.to_string_lossy() == p.planned), Some(f.clone())),
                // skipped: its file is still the one of the export before
                (None, Some(r)) => (r.number, r.beside, r.file.clone()),
                (None, None) => (None, false, None),
            };
            map.insert(key, Rec { state: p.state, at, dev: p.dev, label: label.to_string(), number, beside, file });
        }
        if map.len() > LIMIT {
            let mut all: Vec<_> = map.iter().map(|(k, r)| (r.at, k.clone())).collect();
            all.sort();
            for (_, k) in all.into_iter().take(map.len() - LIMIT) {
                map.remove(&k);
            }
        }
        self.save();
    }

    fn save(&mut self) {
        let stamps: Vec<Stamp> = self
            .loaded()
            .iter()
            .map(|((target, photo, copy), r)| Stamp { target: target.clone(), photo: photo.clone(), state: r.state, at: r.at, dev: r.dev, label: r.label.clone(), copy: copy.clone(), number: r.number, beside: r.beside, file: r.file.clone() })
            .collect();
        if let Some(path) = &self.path {
            if let Err(e) = save(path, stamps) {
                engine::log(&format!("export index: not saved: {e}"));
            }
        }
    }
}

fn load(path: &Path) -> HashMap<Key, Rec> {
    let Ok(text) = sysdirs::vfs::read_to_string(path) else { return HashMap::new() };
    match serde_json::from_str::<Stored>(&text) {
        Ok(s) if s.format == FORMAT => s.stamps.into_iter().map(|s| ((s.target, s.photo, s.copy), Rec { state: s.state, at: s.at, dev: s.dev, label: s.label, number: s.number, beside: s.beside, file: s.file })).collect(),
        _ => HashMap::new(),
    }
}

fn save(path: &Path, mut stamps: Vec<Stamp>) -> std::io::Result<()> {
    stamps.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.photo.cmp(&b.photo)));
    let text = serde_json::to_string(&Stored { format: FORMAT.into(), version: VERSION, stamps }).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    sysdirs::vfs::write(&tmp, text)?;
    sysdirs::vfs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_follow_renamed_photos() {
        let file = tmp("renamed");
        let mut x = Index::at(file.clone());
        let p = |n: &str| PathBuf::from(format!("/p/{n}.jpg"));
        let st = |n: &str, state| Stamped { path: p(n), state, dev: state, ..Default::default() };
        x.record("t", &[st("a", 1), st("b", 2), st("c", 3)], 10, "");
        x.renamed(&[(p("a"), p("b")), (p("b"), p("a")), (p("z"), p("y"))]);
        let mut y = Index::at(file);
        for i in [&mut x, &mut y] {
            assert_eq!(i.unchanged("t", &[st("a", 2), st("b", 1), st("c", 3), st("a", 1)]), [true, true, true, false]);
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = sysdirs::temp_dir().join(format!("graineo-export-index-{name}-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&d).unwrap();
        d.join(FILE)
    }

    #[test]
    fn unchanged_only_with_the_same_fingerprint_and_target() {
        let path = tmp("a");
        let mut i = Index::at(path.clone());
        let a = PathBuf::from("/p/a.x3f");
        let b = PathBuf::from("/p/b.x3f");
        let web = target(Some("Web"), Path::new("/out"));
        let st = |p: &PathBuf, state: u64| Stamped { path: p.clone(), state, dev: state * 10, ..Default::default() };
        assert_eq!(i.unchanged(&web, &[st(&a, 1)]), [false], "never exported");
        i.record(&web, &[st(&a, 1), st(&b, 2)], 10, "Web 2048");
        assert_eq!(i.unchanged(&web, &[st(&a, 1), st(&b, 3)]), [true, false], "b was edited");
        assert_eq!(i.unchanged(&target(Some("Druck"), Path::new("/out")), &[st(&a, 1)]), [false], "other template");
        assert_eq!(i.photos_at(&web, 10), vec![a.clone(), b.clone()]);
        assert!(i.photos_at(&web, 11).is_empty());
        // the latest export of a photo, whatever the target
        i.record(&target(Some("Druck"), Path::new("/out")), &[st(&a, 5)], 20, "Druck");
        let latest = i.latest().clone();
        assert_eq!(latest[&a], Latest { at: 20, dev: 50, label: "Druck".into() });
        assert_eq!(latest[&b], Latest { at: 10, dev: 20, label: "Web 2048".into() });
        // read back from the file
        let mut again = Index::at(path.clone());
        assert_eq!(again.unchanged(&web, &[st(&a, 1), st(&b, 2)]), [true, true]);
        assert_eq!(again.latest()[&b].label, "Web 2048");
        let _ = sysdirs::vfs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_output_options_that_are_not_stored_are_part_of_the_fingerprint() {
        let base = develop::Settings::default();
        let made = |f: &dyn Fn(&mut develop::Settings)| {
            let mut s = base.clone();
            f(&mut s);
            // the stored settings do not carry them: the same JSON for all
            assert_eq!(serde_json::to_string(&s).unwrap(), serde_json::to_string(&base).unwrap());
            made_of(&s)
        };
        let plain = made_of(&base);
        let sized = made(&|s| s.output_size = Some(develop::export::OutputSize::LongEdge(1600)));
        let doubled = made(&|s| s.output_upscale = true);
        let sharp = made(&|s| s.output_sharpen = develop::output_sharpen::OutputSharpen { target: develop::output_sharpen::Target::Screen, ..Default::default() });
        let filtered = made(&|s| s.output_filter = develop::resize::ResizeFilter::Soft);
        let all = [plain, sized, doubled, sharp, filtered];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    fn photo(p: &str) -> Photo {
        (PathBuf::from(p), String::new())
    }

    fn written(p: &str, number: u32, planned: &str, file: &str) -> Stamped {
        Stamped { path: PathBuf::from(p), state: 1, number: Some(number), planned: planned.into(), file: Some(PathBuf::from(file)), ..Default::default() }
    }

    #[test]
    fn number_and_file_are_kept_and_belong_to_one_photo() {
        let path = tmp("again");
        let web = target(Some("Web"), Path::new("/out"));
        let mut i = Index::at(path.clone());
        i.record(&web, &[written("/a/1.x3f", 1, "R_1.jpg", "/out/R_1.jpg"), written("/a/2.x3f", 2, "R_2.jpg", "/out/R_2.jpg"), written("/a/3.x3f", 1, "R_1.jpg", "/out/R_1-2.jpg")], 10, "Web");
        // skipped later: number and file stay
        i.record(&web, &[Stamped { path: "/a/2.x3f".into(), state: 1, ..Default::default() }], 20, "Web");
        let mut i = Index::at(path.clone());
        let a = i.again(&web, false, &[photo("/a/2.x3f"), photo("/a/4.x3f")]);
        assert_eq!(a.past, [Past { number: Some(2), file: Some("/out/R_2.jpg".into()) }, Past::default()]);
        assert_eq!(a.used, HashSet::from([1]));
        assert!(a.may_replace(&photo("/a/2.x3f"), Path::new("/out/r_2.JPG"), false), "its own file");
        assert!(!a.may_replace(&photo("/a/2.x3f"), Path::new("/out/R_1.jpg"), true), "the file of another photo");
        assert!(!a.may_replace(&("/a/2.x3f".into(), "Kopie 1".into()), Path::new("/out/R_2.jpg"), true), "the file of the original of a copy");
        assert!(i.again(&target(None, Path::new("/out")), false, &[photo("/a/2.x3f")]).past[0].number.is_none(), "another target");
        // another photo wrote over it: the file changed hands
        i.claim(&[written("/a/9.x3f", 2, "R_2.jpg", "/out/R_2.jpg")]);
        assert!(!i.again(&web, false, &[photo("/a/2.x3f")]).may_replace(&photo("/a/2.x3f"), Path::new("/out/R_2.jpg"), false));
        let _ = sysdirs::vfs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn stamps_of_earlier_versions_never_replace_a_file_that_may_be_another_ones() {
        let path = tmp("old");
        let web = target(None, Path::new("/out"));
        let stamp = |p: &str| format!(r#"{{"target":"\u0001/out","photo":"{p}","state":7,"at":5,"dev":3,"label":"JPEG"}}"#);
        sysdirs::vfs::write(&path, format!(r#"{{"format":"{FORMAT}","version":1,"stamps":[{},{},{}]}}"#, stamp("/a/1.x3f"), stamp("/b/1.x3f"), stamp("/a/2.x3f"))).unwrap();
        let mut i = Index::at(path.clone());
        assert_eq!(i.unchanged(&web, &[Stamped { path: "/a/1.x3f".into(), state: 7, ..Default::default() }]), [true], "still read");
        let a = i.again(&web, false, &[photo("/a/1.x3f"), photo("/a/2.x3f")]);
        assert_eq!(a.past, [Past::default(), Past::default()]);
        assert!(a.may_replace(&photo("/a/2.x3f"), Path::new("/out/2.jpg"), true), "named after the original, only one of that name");
        assert!(!a.may_replace(&photo("/a/2.x3f"), Path::new("/out/R_1.jpg"), false), "a running number tells nothing");
        assert!(!a.may_replace(&photo("/a/1.x3f"), Path::new("/out/1.jpg"), true), "two photos of that name");
        let _ = sysdirs::vfs::remove_dir_all(path.parent().unwrap());
    }

    /// "Next to the original": the export's target names the folder of its first photo only.
    #[test]
    fn beside_the_original_finds_the_file_from_any_selection() {
        let path = tmp("beside");
        let mut i = Index::at(path.clone());
        i.record(&target(None, Path::new("/a")), &[written("/a/1.x3f", 1, "R_1.jpg", "/a/R_1.jpg"), written("/b/2.x3f", 2, "R_2.jpg", "/b/R_2.jpg")], 10, "");
        assert_eq!(i.again(&target(None, Path::new("/b")), true, &[photo("/b/2.x3f")]).past[0].number, Some(2));
        let _ = sysdirs::vfs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_failed_photo_gets_no_stamp() {
        let st = |p: &str| Stamped { path: PathBuf::from(p), state: 1, dev: 1, ..Default::default() };
        let kept = without_failed(&[st("/a"), st("/b"), st("/c")], &[PathBuf::from("/b")]);
        assert_eq!(kept, vec![st("/a"), st("/c")]);
    }

    #[test]
    fn broken_file_and_limit() {
        let path = tmp("b");
        sysdirs::vfs::write(&path, "{ broken").unwrap();
        let mut i = Index::at(path.clone());
        let t = target(None, Path::new("/"));
        assert_eq!(i.unchanged(&t, &[Stamped { path: PathBuf::from("/x"), state: 1, ..Default::default() }]), [false]);
        let many: Vec<Stamped> = (0..LIMIT + 5).map(|n| Stamped { path: PathBuf::from(format!("/p/{n}")), state: n as u64, ..Default::default() }).collect();
        i.record(&t, &many[..5], 1, "");
        i.record(&t, &many[5..], 2, "");
        assert_eq!(i.loaded().len(), LIMIT, "the oldest fall out");
        assert_eq!(i.unchanged(&t, &many[..5]), [false; 5]);
        assert_eq!(fingerprint("abc"), fingerprint("abc"));
        assert_ne!(fingerprint("abc"), fingerprint("abd"));
        let _ = sysdirs::vfs::remove_dir_all(path.parent().unwrap());
    }
}
