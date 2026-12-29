//! Reports of the system about photos that may have been saved over in place: collected per file and, once a file has
//! been quiet for a moment, looked at in the background ([`library::overwritten`]). What changed gets new previews and
//! is opened again by [`crate::preview_renew`]. Nothing runs without a report.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use library::overwritten::{self, Checked};
use library::upkeep::{self, Chore};
use library::watch::Reported;
use sysdirs::clock::Instant;

/// A program saving a file reports it several times; it is looked at this long after the last report.
const QUIET: Duration = Duration::from_secs(2);
/// A file that could not be judged yet is looked at again after this long.
const AGAIN: Duration = Duration::from_secs(5);

/// What a look in the background leaves to do.
#[derive(Default)]
struct Left {
    files: Vec<PathBuf>,
    /// the full sync is still to be asked for
    incomplete: bool,
}

#[derive(Default)]
pub struct OverwrittenFiles {
    /// reported files and when each is due
    due: HashMap<PathBuf, Instant>,
    /// reports were lost: a full sync is to be asked for
    incomplete: bool,
    /// the look in the background, until its result is taken
    look: Option<Arc<Mutex<Option<Left>>>>,
}

impl OverwrittenFiles {
    pub fn report(&mut self, r: &Reported, now: Instant) {
        self.incomplete |= r.incomplete;
        self.due.extend(r.paths.iter().filter(|p| overwritten::concerns(p)).map(|p| (p.clone(), now + QUIET)));
    }

    /// Takes the files that are due; none while an earlier look runs.
    fn take_due(&mut self, now: Instant) -> Vec<PathBuf> {
        if let Some(look) = &self.look {
            let Some(left) = look.lock().unwrap_or_else(|e| e.into_inner()).take() else { return Vec::new() };
            self.look = None;
            self.incomplete |= left.incomplete;
            for p in left.files {
                self.due.entry(p).or_insert(now + AGAIN);
            }
        }
        let list: Vec<PathBuf> = self.due.iter().filter(|(_, t)| **t <= now).map(|(p, _)| p.clone()).collect();
        for p in &list {
            self.due.remove(p);
        }
        list
    }

    /// Called with the library's maintenance (every few seconds). Waits where the automatic sync waits (pause of the
    /// user, export, import) and while a folder is being moved.
    pub fn step(&mut self, now: Instant) {
        if (self.due.is_empty() && !self.incomplete && self.look.is_none()) || library::move_folder::busy() || upkeep::may_run(Chore::Sync).is_err() {
            return;
        }
        let list = self.take_due(now);
        let incomplete = self.look.is_none() && std::mem::take(&mut self.incomplete);
        if list.is_empty() && !incomplete {
            return;
        }
        let look = Arc::new(Mutex::new(None));
        self.look = Some(look.clone());
        sysdirs::thread::background("overwritten-files", move || {
            let r = pools::platform::background_run(|| look_at(&list, incomplete));
            *look.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        });
    }
}

fn look_at(list: &[PathBuf], incomplete: bool) -> Left {
    let all = || Left { files: list.to_vec(), incomplete };
    let Ok(_piece) = upkeep::piece(Chore::Sync) else { return all() };
    let run = || -> library::db::Result<Checked> {
        let db = library::db::Db::standard()?;
        if incomplete {
            engine::log("changed files: the system lost reports, full sync asked for");
            library::reconcile::want_full(&db)?;
        }
        overwritten::check(&db, list)
    };
    match run() {
        Ok(r) => {
            if r.changed > 0 {
                engine::log(&format!("changed files: {} photo(s) saved over by another program", r.changed));
                // their shooting data are read again
                upkeep::wake(false);
            }
            Left { files: r.later, incomplete: false }
        }
        // e.g. the library was busy: nothing is lost
        Err(e) => {
            engine::log(&format!("changed files: {e}"));
            all()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reported(p: &str) -> Reported {
        Reported { paths: vec![p.into(), "/x/notes.txt".into()], incomplete: false }
    }

    /// Many reports about one file are one look, after the last of them; a file still being written comes again.
    #[test]
    fn reports_are_gathered_and_unsettled_files_come_again() {
        let (mut o, t) = (OverwrittenFiles::default(), Instant::now());
        for k in 0..10 {
            o.report(&reported("/x/a.jpg"), t + Duration::from_secs(k));
        }
        assert!(o.take_due(t + Duration::from_secs(10)).is_empty(), "still being written");
        assert_eq!(o.take_due(t + Duration::from_secs(11)), [PathBuf::from("/x/a.jpg")]);
        // the look runs: nothing else starts, reports are kept
        let look = Arc::new(Mutex::new(None));
        o.look = Some(look.clone());
        o.report(&reported("/x/b.jpg"), t + Duration::from_secs(11));
        assert!(o.take_due(t + Duration::from_secs(20)).is_empty());
        *look.lock().unwrap() = Some(Left { files: vec!["/x/a.jpg".into()], incomplete: true });
        assert_eq!(o.take_due(t + Duration::from_secs(20)), [PathBuf::from("/x/b.jpg")]);
        assert_eq!(o.take_due(t + Duration::from_secs(25)), [PathBuf::from("/x/a.jpg")]);
        assert!(o.due.is_empty() && o.incomplete);
    }
}
