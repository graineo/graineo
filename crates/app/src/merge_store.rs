//! The series begun in the merge area, kept until they are merged or thrown away: `<data>/merge-series.json`.
//!
//! This module owns the stored state ([`Store`]): which series were begun, their photos (by the ids of the library,
//! which are never given twice), what was left out and set, and the frame looked at last. The list on screen
//! (`merge_series.rs`) is made from it and tells it every change. Nothing here touches the photos or the library.
//!
//! The file is read once, when the library is open. Writing happens on a thread of its own, the latest state only,
//! and replaces the file whole. A file that cannot be read, or that belongs to another library, is put aside before
//! the first write (`library::files::set_aside_broken`), never written over. Entries this version cannot read are
//! kept as they are.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::merge_kind::Kind;

pub(crate) const FILE: &str = "merge-series.json";
const FORMAT: &str = "graineo-merge-series";
const VERSION: u32 = 1;
/// A larger file counts as unreadable instead of filling memory.
const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Changes within this time are written together.
const REST: Duration = Duration::from_millis(400);

/// A photo of a series.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Photo {
    pub file: i64,
    pub image: i64,
    /// to name it when the library does not hold it any more
    pub name: String,
}

/// A series begun.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    /// its own number, never given twice
    pub id: u64,
    #[serde(with = "kind_key")]
    pub kind: Kind,
    /// in the order they were taken; the settings count them by their place
    pub photos: Vec<Photo>,
    /// what it is to be merged with, as in the recipe of a merged photo of this kind
    pub settings: Value,
    /// the frame looked at last
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<usize>,
    /// time of the first photo (seconds)
    #[serde(default)]
    pub captured: i64,
}

/// `"focus"` · `"hdr"`, as the library calls them.
mod kind_key {
    use super::Kind;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(k: &Kind, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(k.key())
    }

    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<Kind, D::Error> {
        let key = String::deserialize(d)?;
        [Kind::Focus, Kind::Hdr].into_iter().find(|k| k.key() == key).ok_or_else(|| serde::de::Error::custom(format!("unknown kind {key}")))
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    format: String,
    version: u32,
    /// identity of the library the ids belong to
    library: String,
    series: Vec<Value>,
}

/// What a file held.
#[derive(Debug, Default, PartialEq)]
struct Read {
    records: Vec<Arc<Record>>,
    /// entries of a kind or form not known here
    unknown: Vec<Value>,
    /// the file has to be put aside before it is replaced
    aside: bool,
}

fn read(path: &Path, library: &str) -> Read {
    let text = match sysdirs::vfs::read_to_string_limited(path, MAX_BYTES) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::default(),
        Err(e) => {
            engine::log(&format!("merge series: {} not read: {e}", path.display()));
            return Read { aside: true, ..Default::default() };
        }
    };
    let stored = match serde_json::from_str::<Stored>(&text) {
        Ok(s) if s.format == FORMAT && s.version <= VERSION && s.library == library => s,
        Ok(_) => {
            engine::log("merge series: the file is of another library or a newer version");
            return Read { aside: true, ..Default::default() };
        }
        Err(e) => {
            engine::log(&format!("merge series: the file is broken: {e}"));
            return Read { aside: true, ..Default::default() };
        }
    };
    let mut out = Read::default();
    for v in stored.series {
        match serde_json::from_value::<Record>(v.clone()) {
            Ok(r) if !r.photos.is_empty() && !out.records.iter().any(|o| o.id == r.id) => out.records.push(Arc::new(r)),
            _ => out.unknown.push(v),
        }
    }
    out
}

/// One state to write.
struct Write {
    path: PathBuf,
    library: String,
    records: Vec<Arc<Record>>,
    unknown: Vec<Value>,
}

impl Write {
    fn carry_out(&self, aside: &mut bool) -> Result<(), String> {
        let series = self.records.iter().map(|r| serde_json::to_value(&**r)).chain(self.unknown.iter().cloned().map(Ok)).collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(&Stored { format: FORMAT.into(), version: VERSION, library: self.library.clone(), series }).map_err(|e| e.to_string())?;
        if let Some(d) = self.path.parent() {
            sysdirs::vfs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        if *aside {
            match library::files::set_aside_broken(&self.path) {
                Ok(to) => engine::log(&format!("merge series: old file put aside as {}", to.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
            *aside = false;
        }
        library::files::write_atomic(&self.path, text.as_bytes()).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
struct Line {
    next: Option<Write>,
    /// the thread is there (and will take `next`)
    running: bool,
    aside: bool,
    /// nobody waits for more changes: the app ends
    hurry: bool,
    error: Option<String>,
}

/// The writing thread's side; the thread ends when there is nothing to write.
#[derive(Default)]
struct Writer {
    line: Mutex<Line>,
    changed: Condvar,
}

impl Writer {
    fn line(&self) -> std::sync::MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn put(self: &Arc<Self>, w: Write) {
        let mut l = self.line();
        l.next = Some(w);
        if !std::mem::replace(&mut l.running, true) {
            let me = self.clone();
            sysdirs::thread::spawn(move || me.run());
        }
    }

    fn run(&self) {
        let mut l = self.line();
        loop {
            if !l.hurry {
                l = self.changed.wait_timeout_while(l, REST, |l| !l.hurry).unwrap_or_else(|e| e.into_inner()).0;
            }
            let Some(w) = l.next.take() else { break };
            let mut aside = l.aside;
            drop(l);
            let r = w.carry_out(&mut aside);
            l = self.line();
            l.aside = aside;
            if let Err(e) = r {
                engine::log(&format!("merge series: not written: {e}"));
                l.error = Some(e);
            }
            if l.next.is_none() {
                break;
            }
        }
        l.running = false;
    }
}

#[derive(Default)]
pub(crate) struct Store {
    /// file and library (`None`: not opened yet, or a library nothing is kept for)
    place: Option<(PathBuf, String)>,
    opened: bool,
    records: Vec<Arc<Record>>,
    unknown: Vec<Value>,
    writer: Arc<Writer>,
}

impl Store {
    pub fn opened(&self) -> bool {
        self.opened
    }

    /// Read what is kept for the library `library`.
    pub fn open(&mut self, path: PathBuf, library: String) {
        let r = read(&path, &library);
        self.writer.line().aside = r.aside;
        (self.records, self.unknown, self.place, self.opened) = (r.records, r.unknown, Some((path, library)), true);
    }

    /// Keep nothing beyond this session (looking at a backup).
    pub fn open_empty(&mut self) {
        self.opened = true;
    }

    pub fn records(&self) -> &[Arc<Record>] {
        &self.records
    }

    /// Add a series or change it: the one changed last stands last.
    pub fn put(&mut self, record: Record) {
        if self.records.iter().any(|r| **r == record) {
            return;
        }
        self.records.retain(|r| r.id != record.id);
        self.records.push(Arc::new(record));
        self.write();
    }

    /// Take out series; returns whether one was there.
    pub fn remove(&mut self, gone: impl Fn(&Record) -> bool) -> bool {
        let n = self.records.len();
        self.records.retain(|r| !gone(r));
        let changed = self.records.len() != n;
        if changed {
            self.write();
        }
        changed
    }

    fn write(&self) {
        if let Some((path, library)) = &self.place {
            self.writer.put(Write { path: path.clone(), library: library.clone(), records: self.records.clone(), unknown: self.unknown.clone() });
        }
    }

    /// Is a change still on its way into the file? The end of the app waits for it: it is written at once then.
    pub fn storing(&self) -> bool {
        let mut l = self.writer.line();
        l.hurry = true;
        self.writer.changed.notify_all();
        l.running
    }

    /// The last failure to write, once.
    pub fn take_error(&self) -> Option<String> {
        self.writer.line().error.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(tag: &str) -> PathBuf {
        let d = sysdirs::temp_dir().join(format!("graineo-merge-store-{tag}-{}-{}", sysdirs::process::id(), crate::undo_order::tick()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn record(id: u64) -> Record {
        let photos = (1..5).map(|n| Photo { file: n, image: n + 100, name: format!("A{n}.DNG") }).collect();
        let settings = serde_json::to_value(focus::Settings { left_out: Some(vec![2]), border: focus::Border::Fill, ..Default::default() }).unwrap();
        Record { id, kind: Kind::Focus, photos, settings, frame: Some(3), captured: 77 }
    }

    fn opened(path: &Path, library: &str) -> Store {
        let mut s = Store::default();
        s.open(path.to_path_buf(), library.into());
        s
    }

    fn written(s: &Store) {
        let t = std::time::Instant::now();
        while s.storing() {
            assert!(t.elapsed() < Duration::from_secs(20), "never written");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(s.take_error(), None);
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn series_come_back_as_they_were() {
        let d = folder("back");
        let p = d.join(FILE);
        let mut s = opened(&p, "lib");
        assert!(s.records().is_empty() && !p.exists(), "reading writes nothing");
        s.put(record(1));
        s.put(Record { kind: Kind::Hdr, frame: None, ..record(2) });
        s.put(Record { frame: Some(0), ..record(1) });
        written(&s);
        let again = opened(&p, "lib");
        assert_eq!(again.records().iter().map(|r| (**r).clone()).collect::<Vec<_>>(), [Record { kind: Kind::Hdr, frame: None, ..record(2) }, Record { frame: Some(0), ..record(1) }], "changed last, last");
        let set: focus::Settings = serde_json::from_value(again.records()[1].settings.clone()).unwrap();
        assert_eq!((set.left_out, set.border), (Some(vec![2]), focus::Border::Fill));
        s.remove(|r| r.id == 1);
        written(&s);
        assert_eq!(opened(&p, "lib").records().iter().map(|r| r.id).collect::<Vec<_>>(), [2]);
        assert_eq!(names(&d), [FILE], "nothing left beside it");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn what_cannot_be_read_is_put_aside_not_written_over() {
        let other = serde_json::json!({"format": FORMAT, "version": VERSION, "library": "other", "series": []}).to_string();
        let newer = serde_json::json!({"format": FORMAT, "version": VERSION + 1, "library": "lib", "series": []}).to_string();
        for (tag, text) in [("broken", "{\"format\": \"graineo-mer"), ("empty", ""), ("list", "[]"), ("other", &other), ("newer", &newer)] {
            let d = folder(tag);
            let p = d.join(FILE);
            std::fs::write(&p, text).unwrap();
            let mut s = opened(&p, "lib");
            assert!(s.records().is_empty(), "{tag}");
            assert_eq!(std::fs::read_to_string(&p).unwrap(), text, "{tag}: looking changes nothing");
            s.put(record(1));
            written(&s);
            s.put(record(2));
            written(&s);
            let files = names(&d);
            assert_eq!(files.len(), 2, "{tag}: {files:?}");
            let aside = files.iter().find(|f| f.starts_with("merge-series.json.broken-")).expect(tag);
            assert_eq!(std::fs::read_to_string(d.join(aside)).unwrap(), text, "{tag}");
            assert_eq!(opened(&p, "lib").records().len(), 2, "{tag}");
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn entries_not_known_here_stay_in_the_file() {
        let d = folder("unknown");
        let p = d.join(FILE);
        let odd = serde_json::json!({"id": 9, "kind": "panorama", "tiles": [1, 2]});
        std::fs::write(&p, serde_json::json!({"format": FORMAT, "version": 1, "library": "lib", "series": [odd, record(1)]}).to_string()).unwrap();
        let mut s = opened(&p, "lib");
        assert_eq!(s.records().len(), 1);
        s.put(record(2));
        written(&s);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["series"].as_array().unwrap().len(), 3);
        assert!(v["series"].as_array().unwrap().contains(&odd));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_failed_write_is_told_and_the_next_one_tries_again() {
        let d = folder("fail");
        // (a file where the folder should be)
        let block = d.join("block");
        std::fs::write(&block, "x").unwrap();
        let mut s = opened(&block.join(FILE), "lib");
        s.put(record(1));
        while s.storing() {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(s.take_error().is_some());
        assert_eq!(s.records().len(), 1, "kept in this session");
        std::fs::remove_file(&block).unwrap();
        s.put(record(2));
        written(&s);
        assert_eq!(opened(&block.join(FILE), "lib").records().len(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }
}
