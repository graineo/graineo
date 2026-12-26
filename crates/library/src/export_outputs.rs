//! The files graineo itself wrote as exports, outside the library: an export may replace an existing file in a folder
//! the user chose only when it is one of these (same path, size and modification time as written). Any other file of
//! that name is somebody else's and stays; the export takes a free name instead ([`crate::export_link::may_replace`]).
//!
//! Kept small in `<data_dir>/export-outputs.json` (English keys). A missing or broken file knows nothing, so every
//! existing file counts as foreign (nothing is replaced, nothing lost). Older entries of a path are overwritten.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE: &str = "export-outputs.json";
const FORMAT: &str = "graineo-export-outputs";
/// Outputs kept; the oldest fall out.
pub const LIMIT: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    path: PathBuf,
    size: u64,
    /// modification time, seconds since 1970
    mtime: u64,
    /// when it was written, seconds since 1970
    at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    format: String,
    #[serde(default)]
    outputs: Vec<Output>,
}

/// (size, modification time in seconds) of a file now.
pub(crate) fn stat(path: &Path) -> Option<(u64, u64)> {
    let m = sysdirs::vfs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((m.len(), t))
}

fn load(file: &Path) -> Vec<Output> {
    let Ok(text) = sysdirs::vfs::read_to_string(file) else { return Vec::new() };
    match serde_json::from_str::<Stored>(&text) {
        Ok(s) if s.format == FORMAT => s.outputs,
        _ => Vec::new(),
    }
}

/// Coarsest time a file system keeps for a file (FAT/exFAT: 2 s): the time read right after writing may come from the
/// cache with full precision, the one read later from the drive cut down.
pub(crate) const TIME_GRAIN: u64 = 2;

/// A path in the form it is compared in: composed (NFC). A drive may hand a name back decomposed (macOS over SMB,
/// HFS+), and "é" typed and "é" listed are one file.
fn key_of(p: &Path) -> String {
    crate::nfc(&p.to_string_lossy())
}

/// Is `p` the path with the key `key` ([`key_of`])?
fn has_key(p: &Path, key: &str) -> bool {
    let text = p.to_string_lossy();
    text == key || (!text.is_ascii() && crate::nfc(&text) == key)
}

/// Adds an output: an older entry of the same path falls out, and so do the oldest ones beyond [`LIMIT`].
fn insert(all: &mut Vec<Output>, o: Output) {
    let key = key_of(&o.path);
    all.retain(|e| !has_key(&e.path, &key));
    all.push(o);
    if all.len() > LIMIT {
        all.drain(..all.len() - LIMIT);
    }
}

/// The index of one file, held in memory: an export notes a photo after photo, and reading and rewriting the whole
/// file for each would grow with the size of the index. It is loaded once, written in bundles ([`FLUSH_AFTER`] after the
/// first change, and on [`flush`]), atomically. A crash loses at most the last bundle: those files then count as foreign
/// (an export takes a free name instead of replacing them), no harm.
struct State {
    file: PathBuf,
    outputs: Vec<Output>,
    dirty: bool,
    scheduled: bool,
}

const FLUSH_AFTER: std::time::Duration = std::time::Duration::from_secs(2);

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn write_out(s: &mut State) {
    if !s.dirty {
        return;
    }
    s.dirty = false;
    let Ok(text) = serde_json::to_string(&Stored { format: FORMAT.into(), outputs: s.outputs.clone() }) else { return };
    let tmp = s.file.with_extension("json.tmp");
    if sysdirs::vfs::write(&tmp, text).is_ok() {
        let _ = sysdirs::vfs::rename(&tmp, &s.file);
    }
}

/// Runs `f` on the state of `file` (loaded on first use; another file first writes out the one before).
fn with_state<T>(file: &Path, f: impl FnOnce(&mut State) -> T) -> T {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_some_and(|s| s.file != file) {
        if let Some(s) = g.as_mut() {
            write_out(s);
        }
        *g = None;
    }
    let s = g.get_or_insert_with(|| State { file: file.to_path_buf(), outputs: load(file), dirty: false, scheduled: false });
    f(s)
}

/// Writes out what is still held back (end of an export, quitting).
pub fn flush() {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = g.as_mut() {
        write_out(s);
    }
}

/// `written` was exported just now: remember its path, size and time.
pub fn note_at(file: &Path, written: &Path) {
    let Some((size, mtime)) = stat(written) else { return };
    let at = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let spawn = with_state(file, |s| {
        insert(&mut s.outputs, Output { path: written.to_path_buf(), size, mtime, at });
        s.dirty = true;
        #[cfg(target_family = "wasm")]
        {
            write_out(s);
            false
        }
        #[cfg(not(target_family = "wasm"))]
        !std::mem::replace(&mut s.scheduled, true)
    });
    #[cfg(not(target_family = "wasm"))]
    if spawn {
        let owned = file.to_path_buf();
        let ok = std::thread::Builder::new()
            .name("export-outputs".into())
            .spawn(move || {
                std::thread::sleep(FLUSH_AFTER);
                let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(s) = g.as_mut().filter(|s| s.file == owned) {
                    s.scheduled = false;
                    write_out(s);
                }
            })
            .is_ok();
        if !ok {
            with_state(file, |s| {
                s.scheduled = false;
                write_out(s);
            });
        }
    }
    #[cfg(target_family = "wasm")]
    let _ = spawn;
}

/// Is the file `target` still what an earlier export wrote (path, size, and time within [`TIME_GRAIN`])?
pub fn is_own_at(file: &Path, target: &Path) -> bool {
    let Some((size, mtime)) = stat(target) else { return false };
    let key = key_of(target);
    with_state(file, |s| s.outputs.iter().any(|o| o.size == size && o.mtime.abs_diff(mtime) <= TIME_GRAIN && has_key(&o.path, &key)))
}

/// [`note_at`] in the data folder.
pub fn note(written: &Path) {
    note_at(&crate::data_dir().join(FILE), written);
}

/// [`is_own_at`] in the data folder.
pub fn is_own(target: &Path) -> bool {
    is_own_at(&crate::data_dir().join(FILE), target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-export-outputs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn only_a_file_exactly_as_written_is_own() {
        let d = dir("a");
        let index = d.join(FILE);
        let own = d.join("own.jpg");
        let foreign = d.join("foreign.jpg");
        std::fs::write(&own, b"abc").unwrap();
        std::fs::write(&foreign, b"xyz").unwrap();
        assert!(!is_own_at(&index, &own), "nothing known yet");
        note_at(&index, &own);
        assert!(is_own_at(&index, &own));
        assert!(!is_own_at(&index, &foreign), "never written by an export");
        // changed afterwards (size): foreign
        std::fs::write(&own, b"abcdef").unwrap();
        assert!(!is_own_at(&index, &own));
        // a broken file knows nothing
        let broken = d.join("broken.json");
        std::fs::write(&broken, "{ broken").unwrap();
        assert!(!is_own_at(&broken, &own));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The drive cut the time after the note (exFAT keeps two seconds), or lists the name decomposed: still the own file.
    #[test]
    fn a_cut_time_and_a_decomposed_name_are_still_own() {
        use std::time::{Duration, UNIX_EPOCH};
        let d = dir("grain");
        let index = d.join(FILE);
        let own = d.join("Caf\u{e9}.jpg");
        std::fs::write(&own, b"abc").unwrap();
        let set = |secs: u64| std::fs::OpenOptions::new().write(true).open(&own).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
        set(1_700_000_001);
        note_at(&index, &own);
        set(1_700_000_000);
        assert!(is_own_at(&index, &own), "cut to two seconds");
        set(1_700_000_004);
        assert!(!is_own_at(&index, &own), "written again by somebody else");
        set(1_700_000_001);
        // the same name as the drive lists it (decomposed); on a drive that keeps names apart it is another file and not there
        let listed = d.join("Cafe\u{301}.jpg");
        if std::fs::metadata(&listed).is_ok() {
            assert!(is_own_at(&index, &listed));
        }
        assert!(has_key(&listed, &key_of(&own)) && has_key(&own, &key_of(&listed)));
        assert!(!has_key(&d.join("Cafe.jpg"), &key_of(&own)));
        let _ = std::fs::remove_dir_all(&d);
    }

    fn out(i: usize) -> Output {
        Output { path: PathBuf::from(format!("/x/{i}.jpg")), size: 1, mtime: 1, at: i as u64 }
    }

    #[test]
    fn many_entries_keep_their_order_and_the_limit() {
        let mut all = Vec::new();
        for i in 0..LIMIT + 5 {
            insert(&mut all, out(i));
        }
        assert_eq!(all.len(), LIMIT);
        assert_eq!(all[0], out(5), "the oldest fell out");
        assert_eq!(all[LIMIT - 1], out(LIMIT + 4));
        // an older entry of the same path is replaced and moves to the end
        let mut again = out(10);
        again.size = 9;
        insert(&mut all, again.clone());
        assert_eq!(all.len(), LIMIT);
        assert_eq!(all.last(), Some(&again));
        assert_eq!(all.iter().filter(|o| o.path == again.path).count(), 1);
    }

    #[test]
    fn notes_are_held_in_memory_and_written_in_a_bundle() {
        let d = dir("bundle");
        let index = d.join(FILE);
        let files: Vec<PathBuf> = (0..5).map(|i| d.join(format!("f{i}.jpg"))).collect();
        for f in &files {
            std::fs::write(f, b"abc").unwrap();
            note_at(&index, f);
        }
        assert!(files.iter().all(|f| is_own_at(&index, f)), "known from memory");
        flush();
        let on_disk = load(&index);
        assert_eq!(on_disk.iter().map(|o| o.path.clone()).collect::<Vec<_>>(), files, "all there, in order");
        let _ = std::fs::remove_dir_all(&d);
    }
}
