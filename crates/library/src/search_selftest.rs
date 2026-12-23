//! Self-test of the meaning search: not only "are there vectors" ([`crate::search_health`]) but "does the chain
//! give sensible results". It runs only when something asks for it: a free-text search that finds nothing or
//! looks suspicious (at most once per model state, then again after 10 minutes), or the button in the settings.
//! Never on a timer.
//!
//! Checks (each on the stage that is configured):
//! - **query vectors**: fixed test queries give finite, non-empty vectors of the model's width that differ from
//!   each other (catches zero/constant/NaN results, e.g. a platform error in a portable compute path);
//! - **picture vectors**: synthetic solid-colour pictures built in the code (no foreign images) give valid vectors
//!   that differ from each other, and each colour word ranks its own colour first (end to end, text against image);
//! - **stored vectors**: a spread sample of the library's vectors is valid, not all alike, of the right width, and
//!   recomputing a few of them from their previews gives (almost) the same vector (catches a wrong or old model,
//!   mixed-up files, drift).
//!
//! Healing, quiet and capped, only ever touching derived data: reload the model once; fall back to the older CLIP
//! stage if that passes the test (shown, never silent); read the vectors of a model in again once (only when the
//! current chain is healthy, counted in the library so it does not repeat every start); a damaged module is
//! reported and the existing question "Laden" is offered (nothing is downloaded silently).

use crate::db::Db;
use crate::image_vectors::{self, VectorModel};
use crate::search_model::{self, QueryEncoder, Stage};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

/// What was found. The app turns each into one short sentence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    /// a test query gives an invalid or empty vector
    QueryInvalid,
    /// different test queries give (nearly) the same vector
    QueriesAlike,
    /// a vector has not the width of the model
    WrongWidth,
    /// a test picture gives an invalid or empty vector, or all pictures give the same one
    PictureInvalid,
    /// the colour words do not find their colours
    EndToEnd,
    /// stored vectors are (nearly) all alike
    StoredAlike,
    /// stored vectors differ from vectors computed now
    StoredMismatch,
    /// part of the stored vectors has the wrong width
    StoredWidth,
    /// too few photos have a usable vector (reading in)
    CoverageLow,
    /// a module file is damaged or missing
    ModuleDamaged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Good,
    Degraded(Finding),
    Broken(Finding),
}

impl Verdict {
    pub fn finding(self) -> Option<Finding> {
        match self {
            Verdict::Good => None,
            Verdict::Degraded(f) | Verdict::Broken(f) => Some(f),
        }
    }

    fn rank(self) -> u8 {
        match self {
            Verdict::Good => 0,
            Verdict::Degraded(_) => 1,
            Verdict::Broken(_) => 2,
        }
    }

    /// The worse of two verdicts (the first one on a tie).
    fn worse(self, o: Verdict) -> Verdict {
        if o.rank() > self.rank() {
            o
        } else {
            self
        }
    }
}

/// One line of the report: what was checked and what came out (English, no paths, no search texts).
#[derive(Clone, Debug)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub verdict: Verdict,
    /// seconds since 1970
    pub at: u64,
    pub stage: &'static str,
    pub checks: Vec<Check>,
    /// healing done in this run
    pub actions: Vec<String>,
    /// the stage used instead of the configured one
    pub fallback: Option<&'static str>,
}

/// Why a run was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// "Selbsttest jetzt" in the settings
    Button,
    /// an empty or suspicious search
    Search,
    /// the check after a healing step (reload)
    Recheck,
}

// ───────────────────────────────────────────── the chain under test

/// The encoders under test (a stub in tests).
pub trait Probe {
    /// width of the model's vectors
    fn dim(&self) -> usize;
    fn query(&self, text: &str) -> Result<Vec<f32>, String>;
    /// `None`: the image model is not available (the picture parts are skipped)
    fn picture(&self, img: &image::RgbImage) -> Option<Result<Vec<f32>, String>>;
}

struct Real<'a> {
    text: &'a QueryEncoder,
    image: Option<image_vectors::Encoder>,
    dim: usize,
}

impl Probe for Real<'_> {
    fn dim(&self) -> usize {
        self.dim
    }

    fn query(&self, text: &str) -> Result<Vec<f32>, String> {
        self.text.embed_checked(text)
    }

    fn picture(&self, img: &image::RgbImage) -> Option<Result<Vec<f32>, String>> {
        let e = self.image.as_ref()?;
        Some(e.embed(&[img]).into_iter().next().ok_or_else(|| "no vector returned".to_string()))
    }
}

/// Colour test pairs: the word, the colour of the picture.
const COLOURS: [(&str, [u8; 3]); 6] = [("red", [220, 20, 20]), ("green", [20, 170, 20]), ("blue", [20, 40, 220]), ("yellow", [240, 220, 20]), ("black", [10, 10, 10]), ("white", [245, 245, 245])];
/// Further queries that only have to give valid, different vectors.
const EXTRA_QUERIES: [&str; 3] = ["a horse in a green meadow", "Pferd auf grüner Wiese", "night city"];
/// Right colours of 6 for "good"; below `RIGHT_DEGRADED` the chain is broken (chance level is about 1 of 6).
const RIGHT_GOOD: usize = 4;
const RIGHT_DEGRADED: usize = 3;
/// Cosine above which two things that must differ count as the same.
const ALIKE: f32 = 0.985;

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut d, mut x, mut y) = (0f64, 0f64, 0f64);
    for (p, q) in a.iter().zip(b) {
        d += (*p as f64) * (*q as f64);
        x += (*p as f64).powi(2);
        y += (*q as f64).powi(2);
    }
    if x <= 0.0 || y <= 0.0 {
        0.0
    } else {
        (d / (x.sqrt() * y.sqrt())) as f32
    }
}

fn max_pair(v: &[Vec<f32>]) -> f32 {
    let mut m = -1.0f32;
    for i in 0..v.len() {
        for j in i + 1..v.len() {
            m = m.max(cosine(&v[i], &v[j]));
        }
    }
    m
}

fn solid(c: [u8; 3]) -> image::RgbImage {
    image::RgbImage::from_pixel(256, 256, image::Rgb(c))
}

/// Query and picture parts of the test. Returns the verdict and the lines of the report.
pub fn check_chain(p: &dyn Probe) -> (Verdict, Vec<Check>) {
    let mut checks = Vec::new();
    let mut words: Vec<&str> = COLOURS.iter().map(|c| c.0).collect();
    words.extend(EXTRA_QUERIES);
    let mut q = Vec::new();
    for w in &words {
        match p.query(w) {
            Ok(v) if v.len() == p.dim() => q.push(v),
            Ok(v) => {
                checks.push(Check { name: "query vectors", ok: false, detail: format!("width {} instead of {}", v.len(), p.dim()) });
                return (Verdict::Broken(Finding::WrongWidth), checks);
            }
            Err(e) => {
                checks.push(Check { name: "query vectors", ok: false, detail: format!("invalid result ({e})") });
                return (Verdict::Broken(Finding::QueryInvalid), checks);
            }
        }
    }
    let alike = max_pair(&q);
    if alike > ALIKE {
        checks.push(Check { name: "query vectors", ok: false, detail: format!("different queries give the same vector (cosine {alike:.3})") });
        return (Verdict::Broken(Finding::QueriesAlike), checks);
    }
    checks.push(Check { name: "query vectors", ok: true, detail: format!("{} queries, largest similarity between two: {alike:.3}", q.len()) });
    // pictures
    let mut pics = Vec::new();
    for (name, c) in COLOURS {
        match p.picture(&solid(c)) {
            None => {
                checks.push(Check { name: "picture vectors", ok: true, detail: "image model not available, skipped".into() });
                return (Verdict::Good, checks);
            }
            Some(Ok(v)) if v.len() == p.dim() && !image_vectors::is_failed(&v) => pics.push(v),
            Some(Ok(v)) => {
                let wrong = v.len() != p.dim();
                checks.push(Check { name: "picture vectors", ok: false, detail: format!("{name}: {}", if wrong { format!("width {}", v.len()) } else { "invalid or empty".into() }) });
                return (Verdict::Broken(if wrong { Finding::WrongWidth } else { Finding::PictureInvalid }), checks);
            }
            Some(Err(e)) => {
                checks.push(Check { name: "picture vectors", ok: false, detail: format!("{name}: {e}") });
                return (Verdict::Broken(Finding::PictureInvalid), checks);
            }
        }
    }
    let alike = max_pair(&pics);
    if alike > 0.995 {
        checks.push(Check { name: "picture vectors", ok: false, detail: format!("different pictures give the same vector (cosine {alike:.3})") });
        return (Verdict::Broken(Finding::PictureInvalid), checks);
    }
    checks.push(Check { name: "picture vectors", ok: true, detail: format!("{} pictures, largest similarity between two: {alike:.3}", pics.len()) });
    // end to end: every colour word ranks its own picture first
    let right = (0..COLOURS.len())
        .filter(|&i| {
            let best = (0..pics.len()).max_by(|&a, &b| cosine(&q[i], &pics[a]).total_cmp(&cosine(&q[i], &pics[b])));
            best == Some(i)
        })
        .count();
    let ok = right >= RIGHT_GOOD;
    checks.push(Check { name: "colour words", ok, detail: format!("{right} of {} colours found", COLOURS.len()) });
    let v = if ok {
        Verdict::Good
    } else if right >= RIGHT_DEGRADED {
        Verdict::Degraded(Finding::EndToEnd)
    } else {
        Verdict::Broken(Finding::EndToEnd)
    };
    (v, checks)
}

// ───────────────────────────────────────────── stored vectors

/// Photos recomputed from their previews and compared with the stored vector.
const RECOMPUTE: usize = 24;
/// From this many recomputed photos on a mismatch counts as broken (which removes the stored vectors, [`heal`]);
/// fewer can only warn: a handful of edited photos must not cost the vectors of the whole library.
const RECOMPUTED_MIN: usize = 12;
/// Photos of the spread sample.
const SAMPLE: usize = 200;
/// Fewer usable vectors than this: the stored part is not judged.
const MIN_SAMPLE: usize = 8;

/// Spread sample of `n` of the files (every k-th, from an offset).
fn spread<T: Copy>(all: &[T], n: usize, offset: usize) -> Vec<T> {
    if all.len() <= n {
        return all.to_vec();
    }
    let step = all.len() as f64 / n as f64;
    (0..n).map(|i| all[(((i as f64 + (offset % 7) as f64 / 7.0) * step) as usize).min(all.len() - 1)]).collect()
}

/// Judge stored vectors: `vectors` = sample (file, vector), `recompute(file)` = the vector made now from its preview.
pub fn check_stored(vectors: &[(i64, Vec<f32>)], wrong_width: i64, total_rows: i64, recompute: &dyn Fn(i64) -> Option<Vec<f32>>) -> (Verdict, Vec<Check>) {
    let mut checks = Vec::new();
    let mut v = Verdict::Good;
    if wrong_width > 0 {
        let most = wrong_width * 2 > total_rows;
        checks.push(Check { name: "stored width", ok: false, detail: format!("{wrong_width} of {total_rows} vectors have the wrong width") });
        v = v.worse(if most { Verdict::Broken(Finding::StoredWidth) } else { Verdict::Degraded(Finding::StoredWidth) });
    }
    if vectors.len() < MIN_SAMPLE {
        checks.push(Check { name: "stored sample", ok: true, detail: format!("only {} usable vectors, not judged", vectors.len()) });
        return (v, checks);
    }
    let plain: Vec<Vec<f32>> = vectors.iter().map(|x| x.1.clone()).collect();
    // mean similarity of neighbours in the sample (photos of one folder are in a row, the sample is spread)
    let (mut sum, mut n) = (0.0f64, 0usize);
    for i in 0..plain.len() {
        for j in i + 1..plain.len().min(i + 12) {
            sum += cosine(&plain[i], &plain[j]) as f64;
            n += 1;
        }
    }
    let mean = (sum / n.max(1) as f64) as f32;
    if mean > 0.97 {
        checks.push(Check { name: "stored spread", ok: false, detail: format!("{} vectors, mean similarity {mean:.3}: nearly all alike", plain.len()) });
        v = v.worse(Verdict::Broken(Finding::StoredAlike));
    } else {
        checks.push(Check { name: "stored spread", ok: true, detail: format!("{} vectors, mean similarity {mean:.3}", plain.len()) });
    }
    // recompute a few: the same preview must give (almost) the same vector. The preview the vector was made from
    // can have changed since (an edited photo), a different compute path rounds differently: generous limits.
    let mut cos = Vec::new();
    let idx: Vec<usize> = (0..vectors.len()).collect();
    for i in spread(&idx, RECOMPUTE, 0) {
        let (f, old) = (vectors[i].0, &vectors[i].1);
        if let Some(new) = recompute(f).filter(|n| n.len() == old.len() && !image_vectors::is_failed(n)) {
            cos.push(cosine(old, &new));
        }
    }
    if cos.len() >= 3 {
        cos.sort_by(f32::total_cmp);
        let median = cos[cos.len() / 2];
        let ok = median >= 0.9;
        checks.push(Check { name: "stored recomputed", ok, detail: format!("{} photos, median similarity to the stored vector {median:.3}", cos.len()) });
        if median < 0.5 && cos.len() >= RECOMPUTED_MIN {
            v = v.worse(Verdict::Broken(Finding::StoredMismatch));
        } else if median < 0.9 {
            v = v.worse(Verdict::Degraded(Finding::StoredMismatch));
        }
    } else {
        checks.push(Check { name: "stored recomputed", ok: true, detail: format!("only {} photos readable, not judged", cos.len()) });
    }
    (v, checks)
}

fn stored_of_library(db: &Db, m: VectorModel, p: &dyn Probe) -> (Verdict, Vec<Check>) {
    let dim = m.dim();
    // rows of the wrong width
    let (table_where, _) = match m.table_model() {
        None => ("1=1".to_string(), ()),
        Some(r) => (format!("model = '{}'", r.replace('\'', "''")), ()),
    };
    let table = if m.table_model().is_none() { "image_vector" } else { "image_vector_model" };
    let count = |extra: &str| db.conn.query_row(&format!("SELECT count(*) FROM {table} WHERE {table_where}{extra}"), [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    let total = count("");
    let wrong = count(&format!(" AND length(vec) <> {}", dim * 4));
    let files: Vec<i64> = db.conn.prepare(&m.usable_files_sql()).and_then(|mut st| st.query_map([], |r| r.get(0)).map(|r| r.flatten().collect())).unwrap_or_default();
    let offset = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as usize);
    let sample = m.vectors_of(db, &spread(&files, SAMPLE, offset));
    let recompute = |file: i64| -> Option<Vec<f32>> {
        let it = db.conn.query_row(&format!("SELECT {} WHERE d.id = ?1", image_vectors::ITEM_COLUMNS), [file], image_vectors::item).ok()?;
        let img = image_vectors::picture_for(m, &it)?;
        p.picture(&img)?.ok()
    };
    check_stored(&sample, wrong, total, &recompute)
}

// ───────────────────────────────────────────── state (kept in the program)

static LAST: Mutex<Option<Report>> = Mutex::new(None);
static HISTORY: Mutex<Vec<String>> = Mutex::new(Vec::new());
static RUNNING: AtomicBool = AtomicBool::new(false);
static RELOAD: AtomicBool = AtomicBool::new(false);
static MODULE_ASK: Mutex<Option<&'static str>> = Mutex::new(None);
/// Counts every healing step: part of the "model state" after which an automatic run is allowed again.
static HEALED: AtomicU64 = AtomicU64::new(0);
/// Model state and time of the last automatic run.
static LAST_AUTO: Mutex<Option<(u64, Instant)>> = Mutex::new(None);
/// Stages for which the model was already reloaded by a healing step, and modules fully verified in this run.
static RELOADED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// After this long an automatic run may repeat for the same model state.
pub const AUTO_AGAIN: Duration = Duration::from_secs(600);

fn token() -> u64 {
    search_model::round().wrapping_mul(1000).wrapping_add(HEALED.load(Ordering::Relaxed))
}

/// The last report (`None`: not checked yet).
pub fn last() -> Option<Report> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

/// May a search that found nothing start a run now? Once per model state (stage, reload, healing step), then again
/// after [`AUTO_AGAIN`]. Registers the run when it says yes.
pub fn auto_allowed() -> bool {
    if running() {
        return false;
    }
    let t = token();
    let mut l = LAST_AUTO.lock().unwrap_or_else(|e| e.into_inner());
    if l.is_some_and(|(tok, at)| tok == t && at.elapsed() < AUTO_AGAIN) {
        return false;
    }
    *l = Some((t, Instant::now()));
    true
}

/// The healing asks the app to drop the loaded search state (and to test again once it is loaded).
pub fn take_reload_request() -> bool {
    RELOAD.swap(false, Ordering::SeqCst)
}

/// A damaged module the app should offer to load again (the existing question; nothing is loaded silently).
pub fn take_module_request() -> Option<&'static str> {
    MODULE_ASK.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn note(report: &mut Report, what: String) {
    eprintln!("bedeutungssuche: selbsttest: {what}");
    report.actions.push(what.clone());
    let mut h = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    h.push(what);
    let n = h.len();
    if n > 20 {
        h.drain(..n - 20);
    }
    HEALED.fetch_add(1, Ordering::Relaxed);
}

// ───────────────────────────────────────────── stubs for the screenshots (with a data folder only)

enum Fake {
    Good,
    Weak,
    Zero,
    Nan,
    Same,
}

fn fake() -> Option<Fake> {
    std::env::var_os("GRAINEO_DATA_DIR")?;
    Some(match std::env::var("GRAINEO_SEARCH_SELFTEST_FAKE").ok()?.as_str() {
        "good" => Fake::Good,
        "weak" => Fake::Weak,
        "zero" => Fake::Zero,
        "nan" => Fake::Nan,
        "same" => Fake::Same,
        _ => return None,
    })
}

/// Stub encoder: colour words and colour pictures meet on three axes, everything else is hashed.
struct Stub(Fake);

impl Stub {
    fn hashed(text: &str) -> Vec<f32> {
        let mut h = 0xcbf29ce484222325u64;
        let mut v = vec![0.0f32; 16];
        for (i, b) in text.bytes().enumerate() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            v[3 + i % 13] += ((h >> 33) % 100) as f32 / 100.0;
        }
        v
    }
}

impl Probe for Stub {
    fn dim(&self) -> usize {
        16
    }

    fn query(&self, text: &str) -> Result<Vec<f32>, String> {
        match self.0 {
            // like the real encoder: a vector the ranking cannot use is an error
            Fake::Zero => return crate::search_health::check_query(&[0.0; 16]).map(|_| Vec::new()),
            Fake::Nan => return crate::search_health::check_query(&[f32::NAN; 16]).map(|_| Vec::new()),
            Fake::Same => return Ok(vec![1.0; 16]),
            _ => {}
        }
        let mut v: Vec<f32> = Self::hashed(text).iter().map(|x| x * 0.05).collect();
        if let Some(i) = COLOURS.iter().position(|c| c.0 == text) {
            v[i] += 1.0;
            // "weak": yellow, black and white lean towards the picture of another colour (red, green, blue)
            if matches!(self.0, Fake::Weak) && i >= 3 {
                v[i] -= 0.5;
                v[i - 3] += 0.6;
            }
        }
        crate::search_health::check_query(&v).map(|_| v)
    }

    fn picture(&self, img: &image::RgbImage) -> Option<Result<Vec<f32>, String>> {
        let p = img.get_pixel(0, 0).0;
        let mut v: Vec<f32> = Self::hashed(&format!("{p:?}")).iter().map(|x| x * 0.05).collect();
        if let Some(i) = COLOURS.iter().position(|c| c.1 == p) {
            v[i] += 1.0;
        }
        Some(Ok(v))
    }
}

// ───────────────────────────────────────────── the run

/// Run the self-test of the configured stage. `enc` = the loaded query encoder of the search (its stage is
/// `search_model::active()`); a transient one is loaded only when the configured stage is not the active one.
/// Heals what it can. Meant for a background thread (it lowers its own priority); never call it from the UI thread.
pub fn run(db: &Db, enc: Option<&QueryEncoder>, trigger: Trigger) -> Report {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return last().unwrap_or_else(|| empty_report("-"));
    }
    pools::platform::background_priority();
    let r = run_inner(db, enc, trigger);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.clone());
    let _ = db.set_info(
        "search_selftest",
        &serde_json::json!({"at": r.at, "stage": r.stage, "verdict": format!("{:?}", r.verdict)}).to_string(),
    );
    eprintln!("bedeutungssuche: selbsttest ({trigger:?}): {:?} [{}]", r.verdict, r.checks.iter().map(|c| format!("{}={}", c.name, if c.ok { "ok" } else { "FAIL" })).collect::<Vec<_>>().join(", "));
    RUNNING.store(false, Ordering::SeqCst);
    r
}

fn now() -> u64 {
    sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn empty_report(stage: &'static str) -> Report {
    Report { verdict: Verdict::Good, at: now(), stage, checks: Vec::new(), actions: Vec::new(), fallback: search_model::fallback().map(Stage::key) }
}

fn run_inner(db: &Db, enc: Option<&QueryEncoder>, trigger: Trigger) -> Report {
    let stage = search_model::configured();
    let m = VectorModel::of_stage(stage);
    let mut report = empty_report(stage.key());
    let t = Instant::now();

    // 1. the chain: the stub of a test run, or the real encoders
    let transient;
    let chain_result = if let Some(f) = fake() {
        check_chain(&Stub(f))
    } else {
        let text = match enc.filter(|_| search_model::active() == stage) {
            Some(e) => Some(e),
            None => match QueryEncoder::load(stage) {
                Ok(e) => {
                    transient = e;
                    Some(&transient)
                }
                Err(e) => {
                    report.checks.push(Check { name: "text model", ok: false, detail: format!("does not load ({e})") });
                    None
                }
            },
        };
        match text {
            None => (Verdict::Broken(Finding::QueryInvalid), Vec::new()),
            Some(text) => {
                let image = image_vectors::Encoder::load(m).ok();
                let real = Real { text, image, dim: m.dim() };
                let (v, mut checks) = check_chain(&real);
                report.checks.append(&mut checks);
                // 2. the stored vectors (only when the chain itself is healthy)
                let mut verdict = v;
                if verdict.rank() < 2 && real.image.is_some() {
                    let (sv, mut sc) = stored_of_library(db, m, &real);
                    report.checks.append(&mut sc);
                    verdict = verdict.worse(sv);
                }
                (verdict, Vec::new())
            }
        }
    };
    let (mut verdict, mut checks) = chain_result;
    report.checks.append(&mut checks);
    if fake().is_some() {
        // stored vectors against the stub make no sense; the library part only
        let (sv, mut sc) = check_stored(&[], 0, 0, &|_| None);
        report.checks.append(&mut sc);
        verdict = verdict.worse(sv);
    }
    // coverage
    if let Some(c) = crate::search_health::Coverage::of(db, m).filter(|c| c.too_low()) {
        report.checks.push(Check { name: "coverage", ok: false, detail: format!("{} of {} photos have a usable vector", c.usable, c.eligible) });
        verdict = verdict.worse(Verdict::Degraded(Finding::CoverageLow));
    } else {
        report.checks.push(Check { name: "coverage", ok: true, detail: "enough photos have a usable vector".into() });
    }

    // 3. healing
    if fake().is_none() {
        verdict = heal(db, stage, m, verdict, trigger, &mut report);
    }
    if verdict == Verdict::Good && search_model::fallback().is_some() {
        search_model::set_fallback(None);
        note(&mut report, "configured model passes again, fallback removed".into());
        RELOAD.store(true, Ordering::SeqCst);
    }
    report.verdict = verdict;
    report.fallback = search_model::fallback().map(Stage::key);
    report.checks.push(Check { name: "duration", ok: true, detail: format!("{} ms", t.elapsed().as_millis()) });
    report
}

fn heal(db: &Db, stage: Stage, m: VectorModel, verdict: Verdict, trigger: Trigger, report: &mut Report) -> Verdict {
    // a good verdict does not give the automatic rebuild back (it stays once per model, see below)
    let Some(f) = verdict.finding() else { return verdict };
    let chain_broken = matches!(f, Finding::QueryInvalid | Finding::QueriesAlike | Finding::WrongWidth | Finding::PictureInvalid | Finding::EndToEnd) && matches!(verdict, Verdict::Broken(_));
    if chain_broken {
        // a damaged module explains it: offer the existing question, load nothing
        if let Some(d) = damaged_module(stage) {
            note(report, format!("module {d} is damaged or incomplete: offered to load it again"));
            *MODULE_ASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(d);
            return Verdict::Broken(Finding::ModuleDamaged);
        }
        // first step: load the model once more (dropped state, tested again when loaded)
        let first = {
            let mut r = RELOADED.lock().unwrap_or_else(|e| e.into_inner());
            if r.contains(&stage.key()) {
                false
            } else {
                r.push(stage.key());
                true
            }
        };
        if first && trigger != Trigger::Recheck {
            note(report, format!("model {} loaded again", stage.key()));
            RELOAD.store(true, Ordering::SeqCst);
            return verdict;
        }
        // second step: the older CLIP stage, if it passes the test
        if let Some(fb) = fallback_stage(db, stage) {
            search_model::set_fallback(Some(fb));
            note(report, format!("fallback to {}", fb.key()));
            RELOAD.store(true, Ordering::SeqCst);
            return Verdict::Degraded(f);
        }
        return verdict;
    }
    // the chain works but the stored vectors do not fit it: read them in again, on its own only once per model (the
    // count is kept in the library; only the user's "Neu berechnen" gives it back, [`reset_rebuilds`])
    if matches!(verdict, Verdict::Broken(Finding::StoredAlike | Finding::StoredMismatch | Finding::StoredWidth)) {
        let key = format!("search_selftest_rebuild:{}", m.key());
        let done: u32 = db.info(&key).and_then(|v| v.parse().ok()).unwrap_or(0);
        if done < 1 {
            let n = image_vectors::clear_all(db, m);
            let _ = db.set_info(&key, &(done + 1).to_string());
            note(report, format!("{n} derived vectors of {} removed, they are read in again", m.key()));
            return Verdict::Degraded(Finding::CoverageLow);
        }
    }
    verdict
}

/// The user had the vectors of the model computed anew ([`image_vectors::reset`]): the self-test may remove them on
/// its own once more.
pub(crate) fn reset_rebuilds(db: &Db, m: VectorModel) {
    let key = format!("search_selftest_rebuild:{}", m.key());
    if db.info(&key).is_some_and(|v| v != "0") {
        let _ = db.set_info(&key, "0");
    }
}

/// A module of the stage whose files are missing or of the wrong size; with the sizes in order the files are
/// verified against their checksums (once per run of the program and stage).
fn damaged_module(stage: Stage) -> Option<&'static str> {
    static VERIFIED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    for d in stage.modules() {
        if crate::module::status(d).0 != crate::module::Status::Installed {
            return Some(d.id);
        }
    }
    if !VERIFIED.lock().unwrap_or_else(|e| e.into_inner()).contains(&stage.key()) {
        VERIFIED.lock().unwrap_or_else(|e| e.into_inner()).push(stage.key());
        for d in stage.modules() {
            if crate::module::verify(d).is_err() {
                return Some(d.id);
            }
        }
    }
    None
}

/// The older CLIP stage that can stand in: installed, vectors there, and passing the chain test itself.
fn fallback_stage(db: &Db, stage: Stage) -> Option<Stage> {
    let candidates: &[Stage] = match stage {
        Stage::Fast | Stage::Multilingual => &[],
        Stage::Balanced | Stage::Best => &[Stage::Multilingual, Stage::Fast],
    };
    let clip = VectorModel::ClipB32;
    if crate::search_health::Coverage::of(db, clip).is_none_or(|c| c.usable == 0 || c.too_low()) {
        return None;
    }
    for &c in candidates {
        let Ok(text) = QueryEncoder::load(c) else { continue };
        let real = Real { text: &text, image: image_vectors::Encoder::load(clip).ok(), dim: clip.dim() };
        if real.image.is_some() && check_chain(&real).0.rank() < 2 {
            return Some(c);
        }
    }
    None
}

// ───────────────────────────────────────────── diagnosis for the user to send

/// Compact report for a bug report: no paths, no search texts, no photo names.
pub fn diagnosis(db: &Db, version: &str) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let _ = writeln!(s, "graineo {version} · {} {}", std::env::consts::OS, std::env::consts::ARCH);
    let (cfg, act) = (search_model::configured(), search_model::active());
    let _ = writeln!(s, "search model: configured {} ({}), active {}{}", cfg.key(), VectorModel::of_stage(cfg).key(), act.key(), if cfg != act { " (fallback)" } else { "" });
    for d in cfg.modules() {
        let (st, bytes) = crate::module::status(d);
        let _ = writeln!(s, "module {}: {:?}, {} bytes", d.id, st, bytes);
    }
    for m in [VectorModel::ClipB32, VectorModel::of_stage(cfg)].iter().copied().fold(Vec::new(), |mut v: Vec<VectorModel>, m| {
        if !v.contains(&m) {
            v.push(m);
        }
        v
    }) {
        let entries = image_vectors::progress_of(db, m);
        let cov = crate::search_health::Coverage::of(db, m);
        let _ = writeln!(
            s,
            "vectors {}: usable {} of {} photos, entries {} (failed markers {})",
            m.key(),
            cov.map_or(-1, |c| c.usable),
            cov.map_or(-1, |c| c.eligible),
            entries.map_or(-1, |e| e.0),
            match (entries, cov) {
                (Some(e), Some(c)) => (e.0 - c.usable).max(0),
                _ => -1,
            }
        );
    }
    if let Some(e) = search_model::last_error() {
        let _ = writeln!(s, "last reading error: {}", scrub(&e));
    }
    match last() {
        None => {
            let _ = writeln!(s, "self-test: not run yet");
        }
        Some(r) => {
            let _ = writeln!(s, "self-test: {:?}, {} s ago, stage {}", r.verdict, now().saturating_sub(r.at), r.stage);
            for c in &r.checks {
                let _ = writeln!(s, "  {} {}: {}", if c.ok { "ok  " } else { "FAIL" }, c.name, scrub(&c.detail));
            }
        }
    }
    for a in HISTORY.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        let _ = writeln!(s, "healing: {a}");
    }
    s
}

/// Messages can carry a path (a file that did not open): cut anything that looks like one.
fn scrub(t: &str) -> String {
    t.split_whitespace().map(|w| if w.contains('/') || w.contains('\\') { "…" } else { w }).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
pub(crate) fn forget_state() {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *LAST_AUTO.lock().unwrap_or_else(|e| e.into_inner()) = None;
    RELOADED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).clear();
    RELOAD.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test encoder with settable faults.
    struct Fault {
        dim: usize,
        query: Box<dyn Fn(&str) -> Result<Vec<f32>, String>>,
        picture: Box<dyn Fn(&image::RgbImage) -> Option<Result<Vec<f32>, String>>>,
    }

    impl Probe for Fault {
        fn dim(&self) -> usize {
            self.dim
        }
        fn query(&self, t: &str) -> Result<Vec<f32>, String> {
            (self.query)(t)
        }
        fn picture(&self, i: &image::RgbImage) -> Option<Result<Vec<f32>, String>> {
            (self.picture)(i)
        }
    }

    fn verdict(f: Fake) -> Verdict {
        check_chain(&Stub(f)).0
    }

    #[test]
    fn a_good_encoder_passes() {
        assert_eq!(verdict(Fake::Good), Verdict::Good);
    }

    #[test]
    fn zero_nan_and_constant_queries_are_broken() {
        assert_eq!(verdict(Fake::Zero), Verdict::Broken(Finding::QueryInvalid));
        assert_eq!(verdict(Fake::Nan), Verdict::Broken(Finding::QueryInvalid));
        assert_eq!(verdict(Fake::Same), Verdict::Broken(Finding::QueriesAlike));
    }

    #[test]
    fn colour_words_that_find_little_are_not_good() {
        // three colours of six are found: limited, not broken
        assert_eq!(verdict(Fake::Weak), Verdict::Degraded(Finding::EndToEnd));
    }

    #[test]
    fn a_wrong_width_is_named() {
        let p = Fault { dim: 16, query: Box::new(|_| Ok(vec![1.0; 8])), picture: Box::new(|_| None) };
        assert_eq!(check_chain(&p).0, Verdict::Broken(Finding::WrongWidth));
    }

    #[test]
    fn pictures_that_all_look_alike_are_broken() {
        let s = Stub(Fake::Good);
        let p = Fault { dim: 16, query: Box::new(move |t| s.query(t)), picture: Box::new(|_| Some(Ok(vec![0.5; 16]))) };
        assert_eq!(check_chain(&p).0, Verdict::Broken(Finding::PictureInvalid));
        let s = Stub(Fake::Good);
        let p = Fault { dim: 16, query: Box::new(move |t| s.query(t)), picture: Box::new(|_| Some(Ok(vec![f32::NAN; 16]))) };
        assert_eq!(check_chain(&p).0, Verdict::Broken(Finding::PictureInvalid));
    }

    #[test]
    fn without_an_image_model_only_the_queries_are_judged() {
        let s = Stub(Fake::Good);
        let p = Fault { dim: 16, query: Box::new(move |t| s.query(t)), picture: Box::new(|_| None) };
        let (v, checks) = check_chain(&p);
        assert_eq!(v, Verdict::Good);
        assert!(checks.iter().any(|c| c.detail.contains("skipped")));
    }

    fn vecs(n: usize, f: impl Fn(usize) -> Vec<f32>) -> Vec<(i64, Vec<f32>)> {
        (0..n).map(|i| (i as i64, f(i))).collect()
    }

    fn unit(i: usize, dim: usize) -> Vec<f32> {
        let mut v = vec![0.05; dim];
        v[i % dim] = 1.0;
        v
    }

    #[test]
    fn stored_vectors_are_judged() {
        let good = vecs(40, |i| unit(i, 16));
        let same = |i: i64| Some(unit(i as usize, 16));
        assert_eq!(check_stored(&good, 0, 40, &same).0, Verdict::Good);
        // all alike
        let alike = vecs(40, |_| vec![1.0; 16]);
        assert_eq!(check_stored(&alike, 0, 40, &|_| None).0, Verdict::Broken(Finding::StoredAlike));
        // recomputed vectors point elsewhere: wrong or old model
        assert_eq!(check_stored(&good, 0, 40, &|i| Some(unit(i as usize + 5, 16))).0, Verdict::Broken(Finding::StoredMismatch));
        // too few photos could be recomputed (the others are away or unreadable): a warning, never "broken"
        let few = |i: i64| (i < 11).then(|| unit(i as usize + 5, 16));
        assert_eq!(check_stored(&good[..20], 0, 20, &few).0, Verdict::Degraded(Finding::StoredMismatch));
        let enough = |i: i64| (i < 12).then(|| unit(i as usize + 5, 16));
        assert_eq!(check_stored(&good[..20], 0, 20, &enough).0, Verdict::Broken(Finding::StoredMismatch));
        // a slight drift is only a warning, a small difference is fine
        let drift = |i: i64| {
            let mut v = unit(i as usize, 16);
            v[(i as usize + 1) % 16] = 0.8;
            Some(v)
        };
        assert!(matches!(check_stored(&good, 0, 40, &drift).0, Verdict::Degraded(Finding::StoredMismatch) | Verdict::Good));
        // wrong width in part / in most of the rows
        assert_eq!(check_stored(&good, 5, 40, &same).0, Verdict::Degraded(Finding::StoredWidth));
        assert_eq!(check_stored(&good, 30, 40, &same).0, Verdict::Broken(Finding::StoredWidth));
        // too few vectors: not judged
        assert_eq!(check_stored(&good[..3], 0, 3, &|_| None).0, Verdict::Good);
    }

    #[test]
    fn the_sample_is_spread_over_the_whole_list() {
        let all: Vec<usize> = (0..1000).collect();
        let s = spread(&all, 10, 0);
        assert_eq!(s.len(), 10);
        assert!(s[9] > 850 && s[0] < 100);
        assert_eq!(spread(&all[..5], 10, 0).len(), 5);
    }

    #[test]
    fn automatic_runs_are_debounced_and_never_periodic() {
        forget_state();
        assert!(auto_allowed(), "first empty search of this model state");
        assert!(!auto_allowed(), "not again for the same state");
        assert!(!auto_allowed());
        // a healing step changes the model state: allowed once more
        HEALED.fetch_add(1, Ordering::Relaxed);
        assert!(auto_allowed());
        assert!(!auto_allowed());
        // after the pause it may repeat
        *LAST_AUTO.lock().unwrap() = Some((token(), Instant::now() - AUTO_AGAIN - Duration::from_secs(1)));
        assert!(auto_allowed());
        // no run is started while one runs
        RUNNING.store(true, Ordering::SeqCst);
        *LAST_AUTO.lock().unwrap() = None;
        assert!(!auto_allowed());
        RUNNING.store(false, Ordering::SeqCst);
    }

    fn library_with_vectors(n: usize) -> (Db, std::path::PathBuf) {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("graineo-selftest-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/r/', 'r', 'own')", []).ok();
        db.conn.execute("INSERT INTO folder(id, root, path) VALUES(1, 1, '')", []).ok();
        for i in 0..n {
            db.conn.execute("INSERT INTO file(id, folder, name, format, status) VALUES(?1, 1, ?2, 'JPEG', 0)", rusqlite::params![i as i64 + 1, format!("{i}.jpg")]).unwrap();
            let blob: Vec<u8> = unit(i, 512).iter().flat_map(|x| x.to_le_bytes()).collect();
            db.conn.execute("INSERT INTO image_vector(file, model, source, vec) VALUES(?1, ?2, 'own', ?3)", rusqlite::params![i as i64 + 1, image_vectors::CLIP_B32, blob]).unwrap();
        }
        (db, dir)
    }

    #[test]
    fn rebuilding_stored_vectors_stops_after_one_try() {
        forget_state();
        let (db, dir) = library_with_vectors(12);
        let m = VectorModel::ClipB32;
        let mut r = empty_report("fast");
        let v = heal(&db, Stage::Fast, m, Verdict::Broken(Finding::StoredMismatch), Trigger::Button, &mut r);
        assert_eq!(v, Verdict::Degraded(Finding::CoverageLow));
        assert_eq!(db.conn.query_row("SELECT count(*) FROM image_vector", [], |x| x.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(r.actions.len(), 1);
        // the vectors came back wrong again: no second removal, the finding stays
        let (db2, dir2) = library_with_vectors(12);
        db2.set_info(&format!("search_selftest_rebuild:{}", m.key()), "1").unwrap();
        let mut r2 = empty_report("fast");
        let v = heal(&db2, Stage::Fast, m, Verdict::Broken(Finding::StoredMismatch), Trigger::Button, &mut r2);
        assert_eq!(v, Verdict::Broken(Finding::StoredMismatch));
        assert!(r2.actions.is_empty());
        assert_eq!(db2.conn.query_row("SELECT count(*) FROM image_vector", [], |x| x.get::<_, i64>(0)).unwrap(), 12);
        // a good verdict in between does not give the automatic removal back: it stays once per model
        let v = heal(&db2, Stage::Fast, m, Verdict::Good, Trigger::Button, &mut r2);
        assert_eq!(v, Verdict::Good);
        assert_eq!(db2.info(&format!("search_selftest_rebuild:{}", m.key())).as_deref(), Some("1"));
        let v = heal(&db2, Stage::Fast, m, Verdict::Broken(Finding::StoredMismatch), Trigger::Button, &mut r2);
        assert_eq!(v, Verdict::Broken(Finding::StoredMismatch));
        assert_eq!(db2.conn.query_row("SELECT count(*) FROM image_vector", [], |x| x.get::<_, i64>(0)).unwrap(), 12);
        // only the user's "Neu berechnen" does
        assert_eq!(image_vectors::reset(&db2, m), Some(12));
        assert_eq!(db2.info(&format!("search_selftest_rebuild:{}", m.key())).as_deref(), Some("0"));
        drop((db, db2));
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(dir2);
    }

    #[test]
    fn a_broken_chain_is_first_reloaded_once_then_stays() {
        forget_state();
        let (db, dir) = library_with_vectors(4);
        let mut r = empty_report("fast");
        // the modules of a test machine may be installed or not; skip the damaged-module branch there
        if damaged_module(Stage::Fast).is_some() {
            let v = heal(&db, Stage::Fast, VectorModel::ClipB32, Verdict::Broken(Finding::QueryInvalid), Trigger::Search, &mut r);
            assert_eq!(v, Verdict::Broken(Finding::ModuleDamaged));
            assert!(take_module_request().is_some());
        } else {
            let v = heal(&db, Stage::Fast, VectorModel::ClipB32, Verdict::Broken(Finding::QueryInvalid), Trigger::Search, &mut r);
            assert_eq!(v, Verdict::Broken(Finding::QueryInvalid));
            assert!(take_reload_request());
            assert_eq!(r.actions.len(), 1);
            // after the reload it is still broken: no second reload, no endless loop
            let mut r2 = empty_report("fast");
            let v = heal(&db, Stage::Fast, VectorModel::ClipB32, Verdict::Broken(Finding::QueryInvalid), Trigger::Recheck, &mut r2);
            assert_eq!(v, Verdict::Broken(Finding::QueryInvalid));
            assert!(!take_reload_request());
        }
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// With the CLIP modules installed (a test machine: `GRAINEO_SHARED_MODULES`): the real chain passes.
    #[test]
    fn the_real_clip_chain_passes() {
        let Ok(text) = QueryEncoder::load(Stage::Fast) else { return };
        let Ok(image) = image_vectors::Encoder::load(VectorModel::ClipB32) else { return };
        let real = Real { text: &text, image: Some(image), dim: 512 };
        let (v, checks) = check_chain(&real);
        for c in &checks {
            eprintln!("{} {}: {}", c.ok, c.name, c.detail);
        }
        assert_eq!(v, Verdict::Good);
    }

    #[test]
    fn the_diagnosis_has_no_paths() {
        forget_state();
        let (db, dir) = library_with_vectors(3);
        let d = diagnosis(&db, "9.9.9");
        assert!(d.starts_with("graineo 9.9.9"));
        assert!(d.contains("vectors clip-ViT-B-32: usable 3 of 3"));
        assert!(!d.contains("/Users") && !d.contains(dir.to_str().unwrap()) && !d.contains("graineo-selftest"));
        assert_eq!(scrub("could not read /Users/anna/a.jpg now"), "could not read … now");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
