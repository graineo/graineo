//! "Überschreiben, wenn geändert" (fourth choice for a taken file name): which photos changed since their last
//! export with the same settings into the same folder. Per photo the index keeps a fingerprint of what was exported
//! (development + output settings) and when; a photo whose fingerprint is the same counts as unchanged and keeps its
//! file, every other one is written again and replaces it.
//!
//! Besides the full fingerprint (`state`: development + output settings) every stamp keeps the fingerprint of the
//! development alone (`dev`) and the name the export had ("Web 2048"): "seit Export geändert" compares the photo's
//! development now with `dev` of its latest export, whatever the target (`export_changed.rs`).
//!
//! Kept small in `<data_dir>/export-index.json` (English keys, format id and version): one line per photo and export
//! target, the oldest fall out beyond [`LIMIT`]. A broken file starts empty (everything counts as changed, nothing is
//! lost). Written when an export ends (`export_run`), never while one runs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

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
}

/// A photo of an export: the original, what it is exported with and what its development was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stamped {
    pub path: PathBuf,
    pub state: u64,
    pub dev: u64,
}

/// What the index knows of one export of a photo.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rec {
    state: u64,
    at: u64,
    dev: u64,
    label: String,
}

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
    map: Option<HashMap<(String, PathBuf), Rec>>,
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

    fn loaded(&mut self) -> &mut HashMap<(String, PathBuf), Rec> {
        let path = self.path.get_or_insert_with(|| library::data_dir().join(FILE)).clone();
        self.map.get_or_insert_with(|| load(&path))
    }

    /// Per photo: unchanged since its last export to `target` (same fingerprint)?
    pub fn unchanged(&mut self, target: &str, photos: &[Stamped]) -> Vec<bool> {
        let map = self.loaded();
        photos.iter().map(|p| map.get(&(target.to_string(), p.path.clone())).is_some_and(|r| r.state == p.state)).collect()
    }

    /// The originals exported to `target` in the export that ended at `at` (what a click in the history selects). A
    /// photo exported again later no longer belongs to the older export: the index keeps the latest per target.
    pub fn photos_at(&mut self, target: &str, at: u64) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.loaded().iter().filter(|((t, _), r)| t == target && r.at == at).map(|((_, p), _)| p.clone()).collect();
        v.sort();
        v
    }

    /// Per photo its latest export (any target).
    pub fn latest(&mut self) -> &HashMap<PathBuf, Latest> {
        if self.latest.is_none() {
            let mut m: HashMap<PathBuf, Latest> = HashMap::new();
            for ((_, p), r) in self.loaded().iter() {
                if m.get(p).is_none_or(|l| l.at < r.at) {
                    m.insert(p.clone(), Latest { at: r.at, dev: r.dev, label: r.label.clone() });
                }
            }
            self.latest = Some(m);
        }
        self.latest.as_ref().expect("just built")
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
            map.insert((target.to_string(), p.path.clone()), Rec { state: p.state, at, dev: p.dev, label: label.to_string() });
        }
        if map.len() > LIMIT {
            let mut all: Vec<_> = map.iter().map(|(k, r)| (r.at, k.clone())).collect();
            all.sort();
            for (_, k) in all.into_iter().take(map.len() - LIMIT) {
                map.remove(&k);
            }
        }
        let stamps: Vec<Stamp> = map.iter().map(|((target, photo), r)| Stamp { target: target.clone(), photo: photo.clone(), state: r.state, at: r.at, dev: r.dev, label: r.label.clone() }).collect();
        if let Some(path) = &self.path {
            if let Err(e) = save(path, stamps) {
                engine::log(&format!("export index: not saved: {e}"));
            }
        }
    }
}

fn load(path: &Path) -> HashMap<(String, PathBuf), Rec> {
    let Ok(text) = sysdirs::vfs::read_to_string(path) else { return HashMap::new() };
    match serde_json::from_str::<Stored>(&text) {
        Ok(s) if s.format == FORMAT => s.stamps.into_iter().map(|s| ((s.target, s.photo), Rec { state: s.state, at: s.at, dev: s.dev, label: s.label })).collect(),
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
        let st = |p: &PathBuf, state: u64| Stamped { path: p.clone(), state, dev: state * 10 };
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

    #[test]
    fn a_failed_photo_gets_no_stamp() {
        let st = |p: &str| Stamped { path: PathBuf::from(p), state: 1, dev: 1 };
        let kept = without_failed(&[st("/a"), st("/b"), st("/c")], &[PathBuf::from("/b")]);
        assert_eq!(kept, vec![st("/a"), st("/c")]);
    }

    #[test]
    fn broken_file_and_limit() {
        let path = tmp("b");
        sysdirs::vfs::write(&path, "{ broken").unwrap();
        let mut i = Index::at(path.clone());
        let t = target(None, Path::new("/"));
        assert_eq!(i.unchanged(&t, &[Stamped { path: PathBuf::from("/x"), state: 1, dev: 0 }]), [false]);
        let many: Vec<Stamped> = (0..LIMIT + 5).map(|n| Stamped { path: PathBuf::from(format!("/p/{n}")), state: n as u64, dev: 0 }).collect();
        i.record(&t, &many[..5], 1, "");
        i.record(&t, &many[5..], 2, "");
        assert_eq!(i.loaded().len(), LIMIT, "the oldest fall out");
        assert_eq!(i.unchanged(&t, &many[..5]), [false; 5]);
        assert_eq!(fingerprint("abc"), fingerprint("abc"));
        assert_ne!(fingerprint("abc"), fingerprint("abd"));
        let _ = sysdirs::vfs::remove_dir_all(path.parent().unwrap());
    }
}
