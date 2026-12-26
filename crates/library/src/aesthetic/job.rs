//! Scoring a list of files: the one way for the foreground ("Beste Fotos": only these photos, at once) and the
//! background catch-up ([`catch_up`]). Missing vectors are computed by the one vector job
//! ([`crate::image_vectors::run`]); while a foreground run is going, the background vector round waits.

use std::sync::atomic::{AtomicBool, Ordering};

use super::status::{self, Doing, Lane};
use super::{scorer, store, AestheticScorer, ScorerInput, ScorerKind, Unavailable};
use crate::db::Db;
use crate::image_vectors::{self, VectorModel};

static FOREGROUND: AtomicBool = AtomicBool::new(false);

/// Is a foreground run going (the background vector round pauses meanwhile)?
pub fn foreground_running() -> bool {
    FOREGROUND.load(Ordering::Relaxed)
}

/// What a run for these files would do.
#[derive(Clone, Debug, PartialEq)]
pub struct Estimate {
    pub total: usize,
    /// already scored with the current version
    pub scored: usize,
    /// photos without a usable vector that the run would compute
    pub vectors_missing: usize,
    /// expected time of the run in seconds (vectors, or the network on the pixels; scoring a vector costs nothing)
    pub seconds: f32,
    /// the image model of the vectors is not installed: the photos without a vector stay without a value
    pub model_missing: bool,
    /// the scorer cannot score now
    pub unavailable: Option<Unavailable>,
}

impl Estimate {
    /// Does the run take long enough to ask first (window with count and time)?
    pub fn worth_asking(&self) -> bool {
        self.unavailable.is_none() && !self.model_missing && self.seconds >= 3.0
    }
}

/// CLIP ViT-L/14 per photo (ms, graineo's own encoder, without reading the preview). macOS: measured with
/// Accelerate on an M-series Mac (356 ms). Elsewhere `matrixmultiply` on the linalg pool: measured 6.6 s on the
/// efficiency cores of the same Mac; a desktop x86 with AVX2 is several times faster, so this is a rough middle.
#[cfg(target_os = "macos")]
const MS_L14: u32 = 400;
#[cfg(not(target_os = "macos"))]
const MS_L14: u32 = 3000;

/// Time per photo for a vector (ms, measured; reading the preview included).
fn ms_per_vector(m: VectorModel) -> u32 {
    match m {
        VectorModel::ClipB32 => crate::search_model::MEASURED_FAST.3,
        VectorModel::Siglip(d) if d.id == crate::module::SIGLIP_LARGE.id => crate::search_model::MEASURED_BEST.3,
        VectorModel::Siglip(_) => crate::search_model::MEASURED_BALANCED.3,
        VectorModel::ClipL14 => MS_L14,
    }
}

pub fn estimate(db: &Db, kind: ScorerKind, files: &[i64]) -> Estimate {
    let mut e = Estimate { total: files.len(), scored: 0, vectors_missing: 0, seconds: 0.0, model_missing: false, unavailable: None };
    let s = match scorer(db, kind) {
        Ok(s) => s,
        Err(u) => {
            e.unavailable = Some(u);
            return e;
        }
    };
    e.scored = files.len() - store::missing_among(db, &s.id(), &s.version(), files).len();
    match s.input() {
        ScorerInput::Vector(m) => {
            e.vectors_missing = image_vectors::missing_among(db, m, files).len();
            e.model_missing = e.vectors_missing > 0 && m.folder().is_none();
            e.seconds = e.vectors_missing as f32 * ms_per_vector(m) as f32 / 1000.0;
        }
        ScorerInput::Pixels { .. } => e.seconds = (e.total - e.scored) as f32 * super::parallel::ms_per_photo() / 1000.0,
    }
    e
}

/// Progress of a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// Score these files with `kind` now: missing vectors first (foreground, no throttle), then every file without a
/// current value. Cancelling keeps what was computed. Returns: values written.
pub fn run(db: &Db, kind: ScorerKind, files: &[i64], cancel: &AtomicBool, report: &dyn Fn(Progress)) -> Result<usize, String> {
    let s = scorer(db, kind).map_err(|u| format!("{u:?}"))?;
    FOREGROUND.store(true, Ordering::Relaxed);
    let work = status::begin(Lane::Foreground, kind, if kind.on_pixels() { Doing::Scoring } else { Doing::Reading }, 0, 0);
    let r = run_with(db, s.as_ref(), files, cancel, &|p| {
        status::progress(Lane::Foreground, p);
        report(p)
    });
    drop(work);
    FOREGROUND.store(false, Ordering::Relaxed);
    r
}

fn run_with(db: &Db, s: &dyn AestheticScorer, files: &[i64], cancel: &AtomicBool, report: &dyn Fn(Progress)) -> Result<usize, String> {
    match s.input() {
        ScorerInput::Vector(m) => {
            let missing = image_vectors::missing_among(db, m, files);
            let total = missing.len();
            if total > 0 && m.folder().is_some() {
                report(Progress { done: 0, total });
                let rep = |n: i64| report(Progress { done: n as usize, total });
                image_vectors::run(db, m, &image_vectors::Run { scoring: Some(Lane::Foreground), ..image_vectors::Run::files(&missing, cancel, &rep) })?;
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(0);
            }
            status::doing(Lane::Foreground, Doing::Scoring);
            score_missing(db, s, m, files, cancel, report)
        }
        ScorerInput::Pixels { .. } => super::pixels::score_files(db, s, files, &super::pixels::Run { cancel, report, background: false, throttle: 0.0 }),
    }
}

/// Score the files of the list that have a usable vector but no current value, in pieces (progress, pause and
/// cancel between two pieces).
fn score_missing(db: &Db, s: &dyn AestheticScorer, m: VectorModel, files: &[i64], cancel: &AtomicBool, report: &dyn Fn(Progress)) -> Result<usize, String> {
    let todo = store::missing_among(db, &s.id(), &s.version(), files);
    let total = todo.len();
    let mut n = 0;
    for (i, chunk) in todo.chunks(500).enumerate() {
        if !status::hold(cancel) {
            break;
        }
        let vecs = m.vectors_of(db, chunk);
        let rows: Vec<(i64, &[f32])> = vecs.iter().map(|(f, v)| (*f, v.as_slice())).collect();
        n += super::score_and_save(db, s, &rows)?;
        report(Progress { done: (i * 500 + chunk.len()).min(total), total });
    }
    Ok(n)
}

/// Background: score every photo whose vector has no current value of this scorer (cheap for vector scorers;
/// only the missing vectors are read).
pub fn catch_up(db: &Db, s: &dyn AestheticScorer) -> usize {
    let ScorerInput::Vector(m) = s.input() else { return 0 };
    let sql = format!("{} AND file NOT IN (SELECT file FROM aesthetic_score WHERE scorer = ?1 AND version = ?2)", m.usable_files_sql());
    let todo: Vec<i64> = match db.conn.prepare(&sql) {
        Ok(mut st) => st.query_map([s.id(), s.version()], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default(),
        Err(_) => return 0,
    };
    let mut n = 0;
    for chunk in todo.chunks(2000) {
        // paused alone: later (the thread has other chores)
        let Some(_piece) = crate::upkeep::turn_of(crate::upkeep::Chore::Scores) else { break };
        let vecs = m.vectors_of(db, chunk);
        let rows: Vec<(i64, &[f32])> = vecs.iter().map(|(f, v)| (*f, v.as_slice())).collect();
        n += super::score_and_save(db, s, &rows).unwrap_or(0);
    }
    crate::upkeep::done(crate::upkeep::Chore::Scores);
    n
}
