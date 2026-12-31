//! The history of exports ("where did I write that to last time?"): the last [`LIMIT`] finished exports with time,
//! name (template or format), number of photos, failures and folder. Kept in `<data_dir>/export-history.json`
//! (English keys, format id and version; newest first). A broken file starts an empty history, never an error.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE: &str = "export-history.json";
const FORMAT: &str = "graineo-export-history";
const VERSION: u32 = 1;
/// Entries kept; older ones fall out.
pub const LIMIT: usize = 50;
/// Photos remembered per entry.
pub const PHOTOS_LIMIT: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Done,
    /// some photos failed
    Partly,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// seconds since 1970 when the export ended
    pub at: u64,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    pub count: usize,
    #[serde(default)]
    pub failed: usize,
    pub outcome: Outcome,
    pub dir: PathBuf,
    /// originals this export wrote (capped at [`PHOTOS_LIMIT`]); an export written again later takes the photos out
    /// of the export index, so the entry keeps its own list
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub photos: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    format: String,
    version: u32,
    entries: Vec<Entry>,
}

#[derive(Default)]
pub(crate) struct History {
    /// last export per photo and target ("Überschreiben, wenn geändert")
    pub index: crate::export_stamps::Index,
    entries: Vec<Entry>,
    /// the file; `None` until loaded (lazily, on first use)
    path: Option<PathBuf>,
}

impl History {
    /// Photos have new paths (old, new).
    pub fn renamed(&mut self, moved: &[(PathBuf, PathBuf)]) {
        self.index.renamed(moved);
        let new: std::collections::HashMap<&PathBuf, &PathBuf> = moved.iter().map(|(a, b)| (a, b)).collect();
        let mut hit = false;
        for p in self.loaded().iter_mut().flat_map(|e| e.photos.iter_mut()) {
            if let Some(to) = new.get(p) {
                *p = (*to).clone();
                hit = true;
            }
        }
        if hit {
            self.store();
        }
    }

    fn loaded(&mut self) -> &mut Vec<Entry> {
        if self.path.is_none() {
            let path = library::data_dir().join(FILE);
            self.entries = load(&path);
            self.path = Some(path);
        }
        &mut self.entries
    }

    /// Newest first.
    pub fn entries(&mut self) -> &[Entry] {
        self.loaded()
    }

    pub fn add(&mut self, entry: Entry) {
        let list = self.loaded();
        add_to(list, entry);
        self.store();
    }

    #[cfg(test)]
    pub fn clear(&mut self) {
        self.loaded().clear();
        self.store();
    }

    fn store(&self) {
        if let Some(p) = &self.path {
            if let Err(e) = save(p, &self.entries) {
                eprintln!("export history not saved: {e}");
            }
        }
    }
}

fn add_to(list: &mut Vec<Entry>, entry: Entry) {
    list.insert(0, entry);
    list.truncate(LIMIT);
}

fn load(path: &Path) -> Vec<Entry> {
    let Ok(text) = sysdirs::vfs::read_to_string(path) else { return Vec::new() };
    match serde_json::from_str::<Stored>(&text) {
        Ok(s) if s.format == FORMAT && s.version <= VERSION => s.entries.into_iter().take(LIMIT).collect(),
        _ => Vec::new(),
    }
}

/// Side file, then rename: a crash never leaves half a file.
fn save(path: &Path, entries: &[Entry]) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(&Stored { format: FORMAT.into(), version: VERSION, entries: entries.to_vec() }).map_err(std::io::Error::other)?;
    if let Some(dir) = path.parent() {
        sysdirs::vfs::create_dir_all(dir)?;
    }
    let side = path.with_extension("json.part");
    sysdirs::vfs::write(&side, text)?;
    sysdirs::vfs::rename(&side, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(n: usize) -> Entry {
        Entry { at: n as u64, label: format!("JPEG {n}"), template: None, count: n, failed: 0, outcome: Outcome::Done, dir: PathBuf::from("/Export"), photos: Vec::new() }
    }

    #[test]
    fn newest_first_and_limited() {
        let mut list = Vec::new();
        for n in 0..LIMIT + 5 {
            add_to(&mut list, entry(n));
        }
        assert_eq!(list.len(), LIMIT);
        assert_eq!(list[0].count, LIMIT + 4);
    }

    #[test]
    fn round_trip_and_broken_file() {
        let d = sysdirs::temp_dir().join(format!("graineo-export-history-{}", sysdirs::process::id()));
        let p = d.join(FILE);
        let mut e = entry(3);
        e.template = Some("Web".into());
        e.outcome = Outcome::Partly;
        e.failed = 1;
        e.photos = vec![PathBuf::from("/p/a.x3f")];
        save(&p, &[e.clone(), entry(1)]).unwrap();
        let text = sysdirs::vfs::read_to_string(&p).unwrap();
        for key in ["\"format\": \"graineo-export-history\"", "\"outcome\": \"partly\"", "\"template\": \"Web\""] {
            assert!(text.contains(key), "{key} in {text}");
        }
        assert_eq!(load(&p), vec![e, entry(1)]);
        sysdirs::vfs::write(&p, "{ kaputt").unwrap();
        assert!(load(&p).is_empty());
        sysdirs::vfs::write(&p, format!(r#"{{"format":"{FORMAT}","version":99,"entries":[]}}"#)).unwrap();
        assert!(load(&p).is_empty(), "a newer file is not read");
        sysdirs::vfs::remove_dir_all(&d).unwrap();
    }
}
