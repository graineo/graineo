//! Moving files into the system Trash with a few retries for passing locks, and errors in plain words.
//!
//! On Windows the `trash` crate hands the files to the shell (`IFileOperation` without any dialog). When one file of
//! the call is held open by another program (Explorer's thumbnail or preview pane, a virus scanner reading a freshly
//! imported RAW, the search indexer, or graineo itself while a photo is still opened), the shell cannot ask and
//! skips it; the crate then only reports "Some operations were aborted". Such locks are mostly gone a moment later, so
//! a call that failed that way is tried again after a short wait (150, 400, 900 ms) with the files still there. Other
//! errors are reported at once. Nothing here ever deletes permanently: a file that cannot go to the Trash stays.
//!
//! The Trash call and the waiting are parameters ([`retry`]), so the logic runs in tests with a stand-in.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Waits before the 2nd, 3rd and 4th try.
pub const DELAYS: [Duration; 3] = [Duration::from_millis(150), Duration::from_millis(400), Duration::from_millis(900)];

/// What kind of failure an error of the Trash call is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// the file is held open by a program, or the shell gave up on some files without saying why (Windows)
    InUse,
    /// no permission (on Windows also a short-lived lock by a virus scanner)
    Denied,
    /// anything else (no trash on the drive, odd path …): not tried again
    Other,
}

impl Kind {
    /// Worth another try after a short wait?
    pub fn passing(self) -> bool {
        matches!(self, Kind::InUse | Kind::Denied)
    }
}

/// Kind of an error text of the `trash` crate (or the OS error inside it).
pub fn classify(error: &str) -> Kind {
    let e = error.to_ascii_lowercase();
    // Windows: shell aborted part of the operation; sharing violation (ERROR_SHARING_VIOLATION = 32, HRESULT
    // 0x80070020 = -2147024864), lock violation (33, 0x80070021); macOS/Linux: "resource busy"
    const IN_USE: [&str; 9] = ["some operations were aborted", "being used by another process", "sharing violation", "os error 32", "os error 33", "0x80070020", "0x80070021", "-2147024864", "resource busy"];
    // ERROR_ACCESS_DENIED = 5, HRESULT 0x80070005 = -2147024891
    const DENIED: [&str; 5] = ["access is denied", "permission denied", "os error 5)", "0x80070005", "-2147024891"];
    if IN_USE.iter().any(|k| e.contains(k)) {
        Kind::InUse
    } else if DENIED.iter().any(|k| e.contains(k)) {
        Kind::Denied
    } else {
        Kind::Other
    }
}

/// A failed move into the Trash: the kind and the technical text (for the log and the details).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: Kind,
    pub detail: String,
    /// tries made
    pub tries: usize,
}

/// Move `files` with `op`; after a passing failure wait (`sleep`, one entry of `delays` per retry) and try again with
/// the files that are still there (`gone`: a file the failed call did move). All gone counts as done.
pub fn retry(files: &[PathBuf], op: &mut dyn FnMut(&[PathBuf]) -> Result<(), String>, delays: &[Duration], sleep: &mut dyn FnMut(Duration), gone: &dyn Fn(&Path) -> bool) -> Result<(), Failure> {
    let mut left: Vec<PathBuf> = files.to_vec();
    let mut tries = 0;
    loop {
        tries += 1;
        let detail = match op(&left) {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        left.retain(|p| !gone(p));
        if left.is_empty() {
            return Ok(());
        }
        let kind = classify(&detail);
        match delays.get(tries - 1) {
            Some(d) if kind.passing() => sleep(*d),
            _ => return Err(Failure { kind, detail, tries }),
        }
    }
}

/// The system Trash with retries ([`DELAYS`]). The caller logs a [`Failure`] (this crate has no log).
#[cfg(not(target_family = "wasm"))]
pub fn delete_all(files: &[PathBuf]) -> Result<(), Failure> {
    let mut op = |f: &[PathBuf]| ::trash::delete_all(f).map_err(|e| e.to_string());
    retry(files, &mut op, &DELAYS, &mut |d| std::thread::sleep(d), &crate::files::is_gone)
}

/// No system Trash in the browser: always an error (moving into the trash is never silently skipped).
#[cfg(target_family = "wasm")]
pub fn delete_all(_files: &[PathBuf]) -> Result<(), Failure> {
    Err(Failure { kind: Kind::Other, detail: "no trash in the browser".into(), tries: 1 })
}

/// Like [`delete_all`] with the error as text (the [`crate::trash_batch`] callers).
pub fn delete_all_text(files: &[PathBuf]) -> Result<(), String> {
    delete_all(files).map_err(|f| f.detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashSet;

    const WINDOWS_ABORT: &str = "Error during a `trash` operation: Unknown { description: \"Some operations were aborted\" }";

    #[test]
    fn classifies_windows_and_unix_texts() {
        assert_eq!(classify(WINDOWS_ABORT), Kind::InUse);
        assert_eq!(classify("Error during a `trash` operation: Os { code: -2147024864, description: \"windows error: …\" }"), Kind::InUse);
        assert_eq!(classify("The process cannot access the file because it is being used by another process. (os error 32)"), Kind::InUse);
        assert_eq!(classify("Access is denied. (os error 5)"), Kind::Denied);
        assert_eq!(classify("Os { code: -2147024891, description: \"windows error\" }"), Kind::Denied);
        assert_eq!(classify("Error during canonicalization of \"D:/x\""), Kind::Other);
        assert!(!Kind::Other.passing());
    }

    /// A stand-in Trash: each file fails as many times as given (aborted), then moves; a call moves the files that
    /// may go even when another of the call fails (the shell does that too).
    struct Fake {
        fails: RefCell<std::collections::HashMap<PathBuf, usize>>,
        moved: RefCell<HashSet<PathBuf>>,
        calls: RefCell<Vec<Vec<PathBuf>>>,
        error: &'static str,
    }

    impl Fake {
        fn new(fails: &[(&str, usize)], error: &'static str) -> Self {
            Fake { fails: RefCell::new(fails.iter().map(|(p, n)| (PathBuf::from(p), *n)).collect()), moved: RefCell::default(), calls: RefCell::default(), error }
        }
        fn op(&self, files: &[PathBuf]) -> Result<(), String> {
            self.calls.borrow_mut().push(files.to_vec());
            let mut bad = false;
            for f in files {
                let mut fails = self.fails.borrow_mut();
                match fails.get_mut(f) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        bad = true;
                    }
                    _ => {
                        self.moved.borrow_mut().insert(f.clone());
                    }
                }
            }
            if bad { Err(self.error.into()) } else { Ok(()) }
        }
    }

    fn run(fake: &Fake, files: &[&str]) -> (Result<(), Failure>, Vec<Duration>) {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        let mut slept = Vec::new();
        let r = retry(&files, &mut |f| fake.op(f), &DELAYS, &mut |d| slept.push(d), &|p| fake.moved.borrow().contains(p));
        (r, slept)
    }

    #[test]
    fn passing_lock_succeeds_on_a_later_try_with_only_the_files_left() {
        let fake = Fake::new(&[("D:/Bilder/DSCF1184.RAF", 2)], WINDOWS_ABORT);
        let (r, slept) = run(&fake, &["D:/Bilder/DSCF1184.RAF", "D:/Bilder/DSCF1184.xmp"]);
        assert_eq!(r, Ok(()));
        assert_eq!(slept, DELAYS[..2].to_vec());
        let calls = fake.calls.borrow();
        assert_eq!(calls.len(), 3);
        // the XMP went with the first call; later calls carry only the RAW
        assert_eq!(calls[1], vec![PathBuf::from("D:/Bilder/DSCF1184.RAF")]);
    }

    #[test]
    fn lasting_lock_gives_up_after_four_tries() {
        let fake = Fake::new(&[("a.RAF", 99)], WINDOWS_ABORT);
        let (r, slept) = run(&fake, &["a.RAF"]);
        let f = r.unwrap_err();
        assert_eq!((f.kind, f.tries), (Kind::InUse, 4));
        assert_eq!(f.detail, WINDOWS_ABORT);
        assert_eq!(slept, DELAYS.to_vec());
    }

    #[test]
    fn other_errors_are_not_retried() {
        let fake = Fake::new(&[("a.RAF", 1)], "no trash on this drive");
        let (r, slept) = run(&fake, &["a.RAF"]);
        assert_eq!(r.unwrap_err().kind, Kind::Other);
        assert!(slept.is_empty());
        assert_eq!(fake.calls.borrow().len(), 1);
    }

    #[test]
    fn failed_call_that_moved_everything_counts_as_done() {
        // the shell may report "aborted" although every file arrived
        let files = vec![PathBuf::from("a.RAF")];
        let mut calls = 0;
        let r = retry(&files, &mut |_| { calls += 1; Err(WINDOWS_ABORT.into()) }, &DELAYS, &mut |_| {}, &|_| true);
        assert_eq!((r, calls), (Ok(()), 1));
    }
}
