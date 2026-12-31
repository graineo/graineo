//! Building the column filters (`Facets`) without waiting. The keyword assignments are read with a read-only
//! connection of their own and the value lists are computed
//! - on a thread (QoS UTILITY, USER_INITIATED while the filter panel waits for them), or, where the interface has no
//!   threads (the browser, `crate::ui_threads`),
//! - in steps of the interface's own frames ([`Inline`]): a few milliseconds of each frame ([`FRAME_BUDGET`]) until
//!   done, a frame asked for only while it works.
//!
//! Both run the same [`FacetsBuilder`]. The UI takes the finished result in a later frame
//! (`LibraryView::poll_facets`); until then the filter bar shows its frame with a "loading" note. A library load that
//! changed nothing the filters read (same rows, keywords and assignments: same [`inputs_fingerprint`]) keeps the
//! previous filters.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use library::db::{Db, Keyword, Row};

use crate::library_filter::{inputs_fingerprint, Facets, FacetsBuilder, Remembered, Texts};

/// Time one frame gives the build where the interface has no threads (a frame stays under its 16 ms).
pub const FRAME_BUDGET: Duration = Duration::from_millis(4);

/// Where the keyword assignments (image → keyword IDs) come from.
pub enum Assignments {
    /// already read (a library load brings them)
    Known(HashMap<i64, Vec<i64>>),
    /// read in the job from this library file
    FromDb(PathBuf),
}

/// What a build reads besides the rows and keywords.
pub struct Inputs {
    pub assignments: Assignments,
    /// the library file to read the descriptive texts from, while one of their columns is used
    pub texts: Option<PathBuf>,
}

impl From<Assignments> for Inputs {
    fn from(assignments: Assignments) -> Self {
        Self { assignments, texts: None }
    }
}

impl Inputs {
    fn read(self) -> (HashMap<i64, Vec<i64>>, Option<Texts>) {
        let assignments = match self.assignments {
            Assignments::Known(k) => k,
            // read-only: never waits for a write lock, never migrates
            Assignments::FromDb(path) => Db::read_only(&path).map(|db| read_assignments(&db)).unwrap_or_default(),
        };
        let texts = self.texts.map(|path| Db::read_only(&path).map(|db| Texts::read(&db)).unwrap_or_default());
        (assignments, texts)
    }
}

/// [`inputs_fingerprint`] with the descriptive texts, if they were read.
fn fingerprint_of(rows: &[Row], keywords: &[Keyword], assignments: &HashMap<i64, Vec<i64>>, texts: Option<&Texts>) -> u64 {
    inputs_fingerprint(rows, keywords, assignments) ^ texts.map_or(0, |t| t.fingerprint(rows))
}

/// Result of [`FacetsJob::poll`].
pub enum Poll {
    Pending,
    Ready(Box<Facets>),
    /// the inputs are those of [`FacetsJob::previous`]: keep it
    Unchanged,
    /// the thread ended without a result
    Lost,
}

enum Outcome {
    Built(Box<Facets>),
    Unchanged,
}

/// The build in the frames of the interface: first the check against the previous filters, then the builder's steps.
struct Inline {
    stage: Stage,
    previous_fingerprint: Option<u64>,
    started: sysdirs::clock::Instant,
    ctx: Option<egui::Context>,
}

enum Stage {
    /// nothing done yet: read the assignments, compare the fingerprint
    Start { rows: Arc<Vec<Row>>, keywords: Vec<Keyword>, source: Inputs },
    Building { builder: Box<FacetsBuilder>, fingerprint: u64 },
    Finished,
}

impl Inline {
    /// A step within `budget`; the finished outcome once there is one.
    fn step(&mut self, budget: Duration) -> Option<Outcome> {
        let stage = std::mem::replace(&mut self.stage, Stage::Finished);
        match stage {
            Stage::Start { rows, keywords, source } => {
                let (assignments, texts) = source.read();
                let fingerprint = fingerprint_of(&rows, &keywords, &assignments, texts.as_ref());
                if self.previous_fingerprint == Some(fingerprint) {
                    engine::log(&format!("library: column filters unchanged, kept ({} photos)", rows.len()));
                    return Some(Outcome::Unchanged);
                }
                self.stage = Stage::Building { builder: Box::new(FacetsBuilder::new(rows, keywords, assignments).with_texts(texts)), fingerprint };
                None
            }
            Stage::Building { mut builder, fingerprint } => match builder.step(budget) {
                Some((mut built, p)) => {
                    built.fingerprint = fingerprint;
                    engine::log(&format!("library: column filters built in {:.0} ms in frames (rows {:.0}, keywords {:.0}, numbers {:.0})", self.started.elapsed().as_secs_f64() * 1000.0, p.rows, p.keywords, p.numbers));
                    Some(Outcome::Built(Box::new(built)))
                }
                None => {
                    self.stage = Stage::Building { builder, fingerprint };
                    None
                }
            },
            Stage::Finished => None,
        }
    }
}

enum Run {
    Thread { rx: Receiver<Outcome>, urgent: Arc<AtomicBool> },
    Inline(Box<Inline>),
}

/// A running build of the column filters.
pub struct FacetsJob {
    run: Run,
    /// the selection to restore on the new filters (empty: first build)
    pub remembered: Remembered,
    /// number of rows the job builds for; a result for another number is useless
    pub rows_len: usize,
    /// the filters before this build: taken again if nothing they were built from changed
    pub previous: Option<Box<Facets>>,
}

/// All keyword assignments of the library (one read, ~150 ms for 340 000).
pub fn read_assignments(db: &Db) -> HashMap<i64, Vec<i64>> {
    let mut keywords: HashMap<i64, Vec<i64>> = HashMap::new();
    if let Ok(mut st) = db.conn.prepare("SELECT image, keyword FROM image_keyword") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))) {
            for (b, k) in rows.flatten() {
                keywords.entry(b).or_default().push(k);
            }
        }
    }
    keywords
}

/// Priority of the build thread: someone waits for it, or it runs ahead of time.
fn priority(urgent: bool) -> pools::platform::Priority {
    // not BACKGROUND: a thread at the very back starves behind the preview work of a freshly opened library (3.8 s
    // for ~100 ms of computing); UTILITY still keeps clear of the UI thread
    if urgent {
        pools::platform::Priority::UserInitiated
    } else {
        pools::platform::Priority::Utility
    }
}

impl FacetsJob {
    /// Start the build: in a thread, or in the frames of the interface where there are no threads; `None` if no
    /// thread could be started. `ctx` is asked for a frame when done (in the frames: as long as it works).
    /// `previous`: the filters so far (kept if the inputs did not change); `urgent`: the filter panel waits.
    pub fn start(rows: Arc<Vec<Row>>, keywords: Vec<Keyword>, source: impl Into<Inputs>, remembered: Remembered, previous: Option<Box<Facets>>, urgent: bool, ctx: Option<egui::Context>) -> Option<Self> {
        let source = source.into();
        if crate::ui_threads::available() {
            Self::start_thread(rows, keywords, source, remembered, previous, urgent, ctx)
        } else {
            Some(Self::start_inline(rows, keywords, source, remembered, previous, ctx))
        }
    }

    /// The build in the frames of the interface (the browser's way; tests run it natively as well).
    fn start_inline(rows: Arc<Vec<Row>>, keywords: Vec<Keyword>, source: impl Into<Inputs>, remembered: Remembered, previous: Option<Box<Facets>>, ctx: Option<egui::Context>) -> Self {
        let source = source.into();
        let rows_len = rows.len();
        let previous_fingerprint = previous.as_ref().map(|f| f.fingerprint);
        if let Some(c) = &ctx {
            c.request_repaint();
        }
        let inline = Inline { stage: Stage::Start { rows, keywords, source }, previous_fingerprint, started: sysdirs::clock::Instant::now(), ctx };
        Self { run: Run::Inline(Box::new(inline)), remembered, rows_len, previous }
    }

    fn start_thread(rows: Arc<Vec<Row>>, keywords: Vec<Keyword>, source: impl Into<Inputs>, remembered: Remembered, previous: Option<Box<Facets>>, urgent: bool, ctx: Option<egui::Context>) -> Option<Self> {
        let source = source.into();
        let (tx, rx) = channel();
        let rows_len = rows.len();
        let previous_fingerprint = previous.as_ref().map(|f| f.fingerprint);
        let urgent = Arc::new(AtomicBool::new(urgent));
        let hurry = urgent.clone();
        sysdirs::thread::Builder::new()
            .name("filter-spalten".into())
            .spawn(move || {
                let mut raised = hurry.load(Ordering::Relaxed);
                pools::platform::set_priority(priority(raised));
                // between the phases: the panel was opened meanwhile
                let mut check = || {
                    if !raised && hurry.load(Ordering::Relaxed) {
                        raised = true;
                        pools::platform::set_priority(priority(true));
                    }
                };
                let t = sysdirs::clock::Instant::now();
                // test aid: makes the loading state of the filter bar visible (screenshots)
                if let Some(ms) = engine::env::var("GRAINEO_FACETS_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
                    sysdirs::thread::sleep(std::time::Duration::from_millis(ms));
                }
                check();
                let (assignments, texts) = source.read();
                let reading = t.elapsed().as_secs_f64() * 1000.0;
                check();
                let t_check = sysdirs::clock::Instant::now();
                let fingerprint = fingerprint_of(&rows, &keywords, &assignments, texts.as_ref());
                let checking = t_check.elapsed().as_secs_f64() * 1000.0;
                let outcome = if previous_fingerprint == Some(fingerprint) {
                    engine::log(&format!("library: column filters unchanged, kept ({:.0} ms: reading {reading:.0}, check {checking:.0}; {} photos)", t.elapsed().as_secs_f64() * 1000.0, rows.len()));
                    Outcome::Unchanged
                } else {
                    check();
                    let photos = rows.len();
                    let (mut built, p) = FacetsBuilder::new(rows, keywords, assignments).with_texts(texts).finish();
                    built.fingerprint = fingerprint;
                    engine::log(&format!(
                        "library: column filters built in {:.0} ms (reading {reading:.0}, check {checking:.0}, rows {:.0}, keywords {:.0}, numbers {:.0}; {photos} photos, priority {})",
                        t.elapsed().as_secs_f64() * 1000.0,
                        p.rows,
                        p.keywords,
                        p.numbers,
                        if raised { "user-initiated" } else { "utility" }
                    ));
                    Outcome::Built(Box::new(built))
                };
                let _ = tx.send(outcome);
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            })
            .ok()?;
        Some(Self { run: Run::Thread { rx, urgent }, remembered, rows_len, previous })
    }

    /// Is the result there? (every frame while the job runs; never blocks: in the frames of the interface it works a
    /// few milliseconds and asks for the next frame)
    pub fn poll(&mut self) -> Poll {
        match &mut self.run {
            Run::Thread { rx, .. } => match rx.try_recv() {
                Ok(Outcome::Built(f)) => Poll::Ready(f),
                Ok(Outcome::Unchanged) => Poll::Unchanged,
                Err(TryRecvError::Empty) => Poll::Pending,
                Err(TryRecvError::Disconnected) => Poll::Lost,
            },
            Run::Inline(inline) => match inline.step(FRAME_BUDGET) {
                Some(Outcome::Built(f)) => Poll::Ready(f),
                Some(Outcome::Unchanged) => Poll::Unchanged,
                None => {
                    if let Some(c) = &inline.ctx {
                        c.request_repaint();
                    }
                    Poll::Pending
                }
            },
        }
    }

    /// Someone waits for the filters (the panel is open): the build continues at a higher priority.
    pub fn hurry(&self) {
        if let Run::Thread { urgent, .. } = &self.run {
            urgent.store(true, Ordering::Relaxed);
        }
    }

    /// Does the job restore a selection (the grid must wait for it, otherwise it would flash unfiltered)?
    pub fn selection_active(&self) -> bool {
        !self.remembered.0.is_empty() || !self.remembered.1.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(job: &mut FacetsJob) -> Option<Box<Facets>> {
        let t = sysdirs::clock::Instant::now();
        while t.elapsed().as_secs() < 20 {
            match job.poll() {
                Poll::Ready(f) => return Some(f),
                Poll::Lost | Poll::Unchanged => return None,
                Poll::Pending => sysdirs::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        None
    }

    #[test]
    fn job_builds_in_background_and_restores_the_selection() {
        let rows = Arc::new(crate::library_filter::tests::test_rows(2000));
        let started = sysdirs::clock::Instant::now();
        let mut job = FacetsJob::start(rows.clone(), Vec::new(), Assignments::Known(HashMap::new()), (vec![(0, "Canon".to_string())], Vec::new()), None, false, None).expect("thread");
        // starting returns at once (the build is not done in the caller)
        assert!(started.elapsed().as_millis() < 500);
        assert!(job.selection_active());
        assert_eq!(job.rows_len, 2000);
        let mut f = wait(&mut job).expect("result");
        f.restore(&job.remembered);
        assert!(f.active());
        assert_eq!(f.rows_len(), 2000);
        let basis: Vec<usize> = (0..rows.len()).collect();
        let out = f.apply(&rows, &basis);
        assert!(!out.is_empty() && out.len() < rows.len());
    }

    #[test]
    fn job_reads_assignments_from_the_database() {
        let dir = sysdirs::temp_dir().join(format!("graineo-facets-job-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.sqlite");
        let db = Db::open(&path).unwrap();
        db.conn.execute("PRAGMA foreign_keys = OFF", []).ok();
        db.conn.execute("INSERT INTO keyword(id, name, person) VALUES (1, 'Rom', 0)", []).unwrap();
        db.conn.execute("INSERT INTO image_keyword VALUES (7, 1)", []).unwrap();
        drop(db);
        let read = Db::read_only(&path).map(|d| read_assignments(&d)).unwrap();
        assert_eq!(read.get(&7), Some(&vec![1]));
        let mut job = FacetsJob::start(Arc::new(Vec::new()), Vec::new(), Assignments::FromDb(path), Default::default(), None, false, None).expect("thread");
        assert!(!job.selection_active());
        assert!(wait(&mut job).is_some());
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    fn result(job: &mut FacetsJob) -> Option<Option<Box<Facets>>> {
        let t = sysdirs::clock::Instant::now();
        while t.elapsed().as_secs() < 20 {
            match job.poll() {
                Poll::Ready(f) => return Some(Some(f)),
                Poll::Unchanged => return Some(None),
                Poll::Lost => return None,
                Poll::Pending => sysdirs::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        None
    }

    /// A load that changed nothing the filters read keeps them (no rebuild); a change of a star rating, a keyword
    /// assignment or a keyword name builds them again.
    #[test]
    fn unchanged_inputs_keep_the_filters_and_changes_rebuild() {
        let kw = |id: i64, name: &str, parent: Option<i64>| Keyword { id, name: name.into(), parent, count: 1, person: false };
        let keywords = vec![kw(1, "Orte", None), kw(2, "Rom", Some(1))];
        let rows = Arc::new(crate::library_filter::tests::test_rows(500));
        let assignments = || HashMap::from([(3, vec![2]), (4, vec![1])]);
        let mut job = FacetsJob::start(rows.clone(), keywords.clone(), Assignments::Known(assignments()), Default::default(), None, false, None).unwrap();
        let first = result(&mut job).expect("result").expect("first build");
        assert_ne!(first.fingerprint, 0);
        // same inputs: kept
        let mut job = FacetsJob::start(rows.clone(), keywords.clone(), Assignments::Known(assignments()), Default::default(), Some(first), true, None).unwrap();
        assert!(result(&mut job).expect("result").is_none(), "unchanged: no rebuild");
        let first = job.previous.take().unwrap();
        // a star rating changed: rebuilt
        let mut changed = (*rows).clone();
        changed[10].stars = 4;
        let mut job = FacetsJob::start(Arc::new(changed), keywords.clone(), Assignments::Known(assignments()), Default::default(), Some(first), false, None).unwrap();
        let rebuilt = result(&mut job).expect("result").expect("rebuilt after a rating");
        let first = job.previous.take().unwrap();
        assert_ne!(rebuilt.fingerprint, first.fingerprint);
        // an assignment changed: rebuilt
        let mut other = assignments();
        other.insert(5, vec![1]);
        let mut job = FacetsJob::start(rows.clone(), keywords.clone(), Assignments::Known(other), Default::default(), Some(first), false, None).unwrap();
        assert!(result(&mut job).expect("result").is_some(), "rebuilt after an assignment");
        let first = job.previous.take().unwrap();
        // a keyword renamed: rebuilt
        let renamed = vec![kw(1, "Orte", None), kw(2, "Roma", Some(1))];
        let mut job = FacetsJob::start(rows.clone(), renamed, Assignments::Known(assignments()), Default::default(), Some(first), false, None).unwrap();
        assert!(result(&mut job).expect("result").is_some(), "rebuilt after a rename");
    }

    /// The build in the frames of the interface (the browser's way) gives the filters of the thread: the same values,
    /// counts and selection; it needs more than one frame and asks for the next one only while it works.
    #[test]
    fn inline_job_gives_the_same_filters_as_the_thread() {
        let rows = Arc::new(crate::library_filter::tests::test_rows(2000));
        let remembered = || (vec![(0, "Canon".to_string())], Vec::new());
        let mut thread = FacetsJob::start_thread(rows.clone(), Vec::new(), Assignments::Known(HashMap::new()), remembered(), None, false, None).expect("thread");
        let mut inline = FacetsJob::start_inline(rows.clone(), Vec::new(), Assignments::Known(HashMap::new()), remembered(), None, None);
        assert_eq!((inline.rows_len, inline.selection_active()), (2000, true));
        let (mut polls, mut b) = (0, None);
        let t = sysdirs::clock::Instant::now();
        while b.is_none() && t.elapsed().as_secs() < 20 {
            polls += 1;
            match inline.poll() {
                Poll::Ready(f) => b = Some(f),
                Poll::Pending => {}
                _ => panic!("built, not kept or lost"),
            }
        }
        assert!(polls >= 2, "the first frame only checks the inputs");
        let (mut a, mut b) = (wait(&mut thread).expect("thread result"), b.expect("frames result"));
        a.restore(&thread.remembered);
        b.restore(&inline.remembered);
        assert_eq!((a.rows_len(), a.active()), (b.rows_len(), b.active()));
        assert_eq!(a.fingerprint, b.fingerprint, "same inputs, same fingerprint");
        let basis: Vec<usize> = (0..rows.len()).collect();
        assert_eq!(a.apply(&rows, &basis), b.apply(&rows, &basis));
        assert_eq!(a.numbers, b.numbers);
    }

    /// In the frames: unchanged inputs keep the previous filters (no rebuild), as with the thread.
    #[test]
    fn inline_job_keeps_unchanged_filters() {
        let rows = Arc::new(crate::library_filter::tests::test_rows(300));
        let mut first = FacetsJob::start_inline(rows.clone(), Vec::new(), Assignments::Known(HashMap::new()), Default::default(), None, None);
        let built = loop {
            if let Poll::Ready(f) = first.poll() {
                break f;
            }
        };
        assert_ne!(built.fingerprint, 0);
        let mut second = FacetsJob::start_inline(rows.clone(), Vec::new(), Assignments::Known(HashMap::new()), Default::default(), Some(built), None);
        assert!(loop {
            match second.poll() {
                Poll::Unchanged => break true,
                Poll::Pending => {}
                _ => break false,
            }
        });
        assert!(second.previous.is_some());
    }
}
