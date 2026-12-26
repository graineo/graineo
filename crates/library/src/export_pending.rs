//! Exports written but not yet entered into the library: the export never waits for the library.
//!
//! The export notes every finished file here ([`note`]: one line appended to `<data_dir>/export-pending.jsonl`) and
//! goes on with the next photo. After the batch [`settle`] enters all of them together ([`crate::export_link::enter`])
//! and drops their lines. The lines survive a crash or quitting in between: the next export, the next sync and the
//! upkeep thread settle what is left.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::db::Db;

pub const FILE: &str = "export-pending.jsonl";

/// One exported file as it was written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub path: PathBuf,
    /// the exported photo (a virtual copy: the copy)
    pub image: i64,
    pub size: u64,
    /// modification time, seconds since 1970
    pub mtime: u64,
}

impl Pending {
    fn of(path: &Path, image: i64) -> Option<Pending> {
        let (size, mtime) = crate::export_outputs::stat(path)?;
        Some(Pending { path: path.to_path_buf(), image, size, mtime })
    }

    /// The file is still the one the export wrote.
    pub fn unchanged(&self) -> bool {
        crate::export_outputs::stat(&self.path).is_some_and(|(size, mtime)| size == self.size && mtime.abs_diff(self.mtime) <= crate::export_outputs::TIME_GRAIN)
    }
}

/// Guards the file; one [`settle`] at a time holds [`SETTLING`].
static JOURNAL: Mutex<()> = Mutex::new(());
static SETTLING: Mutex<()> = Mutex::new(());

fn read(file: &Path) -> Vec<Pending> {
    // a line torn by a crash is skipped
    std::fs::read_to_string(file).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// `written` was exported from photo `image`: remember it until the library has it.
pub fn note_at(file: &Path, written: &Path, image: i64) -> Result<(), String> {
    let Some(p) = Pending::of(written, image) else { return Ok(()) };
    // (a line break in front as well: a line torn by a crash does not swallow this one)
    let line = format!("\n{}\n", serde_json::to_string(&p).map_err(|e| e.to_string())?);
    let _g = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(file).map_err(|e| e.to_string())?;
    f.write_all(line.as_bytes()).map_err(|e| e.to_string())
}

/// Enter everything noted in `file` into the library `db`. What fails (the library is locked) stays noted.
/// Returns the number of files entered.
pub fn settle_at(db: &Db, file: &Path) -> Result<usize, String> {
    let _one = SETTLING.lock().unwrap_or_else(|e| e.into_inner());
    let all = {
        let _g = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
        read(file)
    };
    if all.is_empty() {
        return Ok(0);
    }
    // (an export that ends meanwhile waits for this lock)
    let _job = db.conn.as_job().map_err(|e| e.to_string())?;
    let (mut at, mut entered) = (0, 0);
    while at < all.len() {
        let (looked, n) = crate::export_link::enter(db, &all[at..])?;
        at += looked;
        entered += n;
        // these are in the library: their lines go, lines added meanwhile stay
        let _g = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
        let rest: Vec<Pending> = read(file).into_iter().skip(looked).collect();
        if rest.is_empty() {
            let _ = std::fs::remove_file(file);
        } else {
            let text: String = rest.iter().filter_map(|p| serde_json::to_string(p).ok()).map(|l| l + "\n").collect();
            crate::files::write_atomic(file, text.as_bytes()).map_err(|e| e.to_string())?;
        }
    }
    Ok(entered)
}

/// The photo `target` was exported from, while the export is not entered yet and the file is unchanged.
pub fn source_of_at(file: &Path, target: &Path) -> Option<i64> {
    let key = crate::nfc(&target.to_string_lossy());
    let all = {
        let _g = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
        read(file)
    };
    all.into_iter().rev().find(|p| crate::nfc(&p.path.to_string_lossy()) == key).filter(Pending::unchanged).map(|p| p.image)
}

fn file() -> PathBuf {
    crate::data_dir().join(FILE)
}

/// [`note_at`] in the data folder.
pub fn note(written: &Path, image: i64) -> Result<(), String> {
    note_at(&file(), written, image)
}

/// [`settle_at`] in the data folder.
pub fn settle(db: &Db) -> Result<usize, String> {
    settle_at(db, &file())
}

/// [`source_of_at`] in the data folder.
pub fn source_of(target: &Path) -> Option<i64> {
    source_of_at(&file(), target)
}
