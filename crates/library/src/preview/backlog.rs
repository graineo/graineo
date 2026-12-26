//! The generator's work off the screen: jobs to do soon (right after an import) and the background (the rest of the
//! library). Grid previews (small level) and offline copies (large level, a development each for a RAW) wait in lanes
//! of their own, so a grid preview is never stuck behind offline copies; the open work is counted once per preview
//! and leaves the count as soon as the preview exists, whoever made it.
//!
//! Before 1.8.1 both queues were one list each: an offline copy at the head of "soon" waiting for the one heavy slot
//! held up every grid preview behind it (also those of the background), and the progress counted the background list
//! as set at its last rebuild – entries made long ago through "soon" stayed in "Vorschauen: noch …" until the next
//! rebuild (tester report 1.8.0: "the last 200–300 previews are never made").

use std::collections::{HashSet, VecDeque};

use super::{is_heavy, Job};

/// One queue split into grid previews (`light`) and offline copies (`heavy`), each in its order.
#[derive(Default)]
struct Lane {
    light: VecDeque<Job>,
    heavy: VecDeque<Job>,
}

impl Lane {
    fn push(&mut self, a: Job) {
        if is_heavy(a.level) {
            self.heavy.push_back(a);
        } else {
            self.light.push_back(a);
        }
    }

    fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.light.iter().chain(self.heavy.iter())
    }
}

/// What [`Backlog::next`] may hand out now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Allowed {
    /// the background is switched on (the jobs "soon" run anyway)
    pub back: bool,
    /// offline copies of the background lane (in a free slot of `heavy`)
    pub heavy_back: bool,
    /// a slot for an offline copy is free
    pub heavy: bool,
}

/// Where a job handed out came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum From {
    Soon,
    Back,
}

/// Jobs to do soon and the background, with the open work counted once per preview.
#[derive(Default)]
pub(super) struct Backlog {
    soon: Lane,
    back: Lane,
    /// previews still to make, each once (a photo of an import is queued in both "soon" and the background)
    open: HashSet<(u64, u32)>,
    /// of these: offline copies
    open_heavy: usize,
}

impl Backlog {
    fn count(&mut self, a: &Job) {
        if self.open.insert((a.key, a.level)) && is_heavy(a.level) {
            self.open_heavy += 1;
        }
    }

    /// Jobs to do soon, added at the end of their lane.
    pub fn push_soon(&mut self, jobs: impl IntoIterator<Item = Job>) {
        for a in jobs {
            self.count(&a);
            self.soon.push(a);
        }
    }

    /// A new background (replaces the previous one). `open` says whether a job still has work (the list was made a
    /// moment ago in another thread: what was made meanwhile does not count).
    pub fn set_back(&mut self, jobs: Vec<Job>, open: &dyn Fn(&Job) -> bool) {
        self.back = Lane::default();
        self.open.clear();
        self.open_heavy = 0;
        let soon: Vec<Job> = self.soon.jobs().cloned().collect();
        for a in soon.iter().filter(|a| open(a)) {
            self.count(a);
        }
        for a in jobs {
            if open(&a) {
                self.count(&a);
                self.back.push(a);
            }
        }
    }

    /// The preview exists now (or was given up): it leaves the open work. A copy still queued is dropped when its turn
    /// comes.
    pub fn done(&mut self, key: u64, level: u32) {
        if self.open.remove(&(key, level)) && is_heavy(level) {
            self.open_heavy -= 1;
        }
    }

    /// Is this preview still open work (queued, not yet made)?
    pub fn is_open(&self, key: u64, level: u32) -> bool {
        self.open.contains(&(key, level))
    }

    /// Open work: (grid previews, offline copies).
    pub fn open(&self) -> (usize, usize) {
        (self.open.len() - self.open_heavy, self.open_heavy)
    }

    /// Jobs queued to do soon (not yet handed out).
    pub fn soon_len(&self) -> usize {
        self.soon.light.len() + self.soon.heavy.len()
    }

    /// Queued jobs (soon, background) as (light, heavy) – for measurements.
    pub fn queued(&self) -> [(usize, usize); 2] {
        [(self.soon.light.len(), self.soon.heavy.len()), (self.back.light.len(), self.back.heavy.len())]
    }

    /// Is a job of this preview queued "soon"?
    pub fn soon_has(&self, key: u64, level: u32) -> bool {
        self.soon.jobs().any(|j| j.key == key && j.level == level)
    }

    /// The next job: grid previews first (soon, then the background), then offline copies (soon, then the
    /// background) while a slot for one is free. `busy`: the preview is being made right now (the job is dropped, its
    /// run takes it out of the open work); `to_do`: it still has work (otherwise dropped and no longer open).
    /// Each call takes only from the heads of the lanes: the time per job does not grow with the backlog.
    pub fn next(&mut self, allowed: Allowed, busy: &dyn Fn(&Job) -> bool, to_do: &dyn Fn(&Job) -> bool) -> Option<(Job, From)> {
        for heavy in [false, true] {
            if heavy && !allowed.heavy {
                return None;
            }
            for from in [From::Soon, From::Back] {
                if from == From::Back && !(if heavy { allowed.heavy_back } else { allowed.back }) {
                    continue;
                }
                loop {
                    let lane = if from == From::Soon { &mut self.soon } else { &mut self.back };
                    let Some(a) = (if heavy { lane.heavy.pop_front() } else { lane.light.pop_front() }) else { break };
                    if busy(&a) {
                        continue;
                    }
                    if !to_do(&a) {
                        self.done(a.key, a.level);
                        continue;
                    }
                    return Some((a, from));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SMALL: u32 = 512;
    const LARGE: u32 = 2560;

    fn job(file: i64, level: u32) -> Job {
        Job { file, path: PathBuf::from(format!("/nowhere/{file}.X3F")), format: "X3F".into(), key: file as u64, level, orientation: None, image: 0, copy: false }
    }

    const ALL: Allowed = Allowed { back: true, heavy_back: true, heavy: true };

    /// Grid previews of the background come before offline copies queued "soon": before 1.8.1 an offline copy at the
    /// head of "soon" waiting for the heavy slot held them up for as long as the developments took.
    #[test]
    fn grid_previews_never_wait_behind_offline_copies() {
        let mut b = Backlog::default();
        b.push_soon([job(1, SMALL), job(1, LARGE), job(2, LARGE)]);
        b.set_back(vec![job(3, SMALL), job(3, LARGE)], &|_| true);
        let no = |_: &Job| false;
        let yes = |_: &Job| true;
        let heavy_taken = Allowed { back: true, heavy_back: true, heavy: false };
        let first: Vec<(i64, u32, From)> = std::iter::from_fn(|| b.next(heavy_taken, &no, &yes)).map(|(a, f)| (a.file, a.level, f)).collect();
        assert_eq!(first, vec![(1, SMALL, From::Soon), (3, SMALL, From::Back)], "both grid previews while the heavy slot is taken");
        let rest: Vec<(i64, u32, From)> = std::iter::from_fn(|| b.next(ALL, &no, &yes)).map(|(a, f)| (a.file, a.level, f)).collect();
        assert_eq!(rest, vec![(1, LARGE, From::Soon), (2, LARGE, From::Soon), (3, LARGE, From::Back)]);
    }

    /// The open work counts each preview once (queued soon and in the background) and drops it when it is made,
    /// whoever made it; a new background list does not bring back what was made meanwhile.
    #[test]
    fn open_work_counts_each_preview_once_and_follows_what_is_made() {
        let mut b = Backlog::default();
        b.push_soon([job(1, SMALL), job(2, SMALL), job(1, LARGE)]);
        b.set_back(vec![job(1, SMALL), job(2, SMALL), job(3, SMALL), job(1, LARGE)], &|_| true);
        assert_eq!(b.open(), (3, 1));
        // made by a shown job (grid tile), not by the backlog
        b.done(2, SMALL);
        assert_eq!(b.open(), (2, 1));
        // a background list made before that knows nothing of it: the check at setting keeps it out
        b.set_back(vec![job(1, SMALL), job(2, SMALL), job(3, SMALL)], &|a| a.file != 2);
        assert_eq!(b.open(), (2, 1));
        // its copy in "soon" is dropped at its turn
        let made = |a: &Job| a.file != 2;
        let order: Vec<i64> = std::iter::from_fn(|| b.next(ALL, &|_| false, &made)).map(|(a, _)| a.file).collect();
        assert_eq!(order, vec![1, 1, 3, 1], "soon 1, (soon 2 dropped), back 1 again (its run had not finished), back 3, soon 1 large");
    }

    /// Handing out the next job takes the same time with 100 or 100 000 jobs queued (only the heads of the lanes are
    /// looked at, also when many done jobs are dropped on the way – each only once).
    #[test]
    fn next_job_time_does_not_grow_with_the_backlog() {
        let per_job = |n: i64| {
            let mut b = Backlog::default();
            b.push_soon((0..n).map(|i| job(i, LARGE)));
            b.set_back((0..n).map(|i| job(n + i, SMALL)).collect(), &|_| true);
            let t = sysdirs::clock::Instant::now();
            let mut k = 0;
            // the heavy slot taken: every call hands out a grid preview of the background
            while k < 100 && b.next(Allowed { back: true, heavy_back: true, heavy: false }, &|_| false, &|_| true).is_some() {
                k += 1;
            }
            assert_eq!(k, 100);
            t.elapsed().as_secs_f64() / 100.0
        };
        let (small, large) = (per_job(100), per_job(100_000));
        eprintln!("next job: {:.2} µs with 100 queued, {:.2} µs with 100 000", small * 1e6, large * 1e6);
        assert!(large < small * 20.0 + 5e-6, "time per job grows with the backlog: {small} s → {large} s");
    }
}
