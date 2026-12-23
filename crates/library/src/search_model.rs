//! Choice of the model of the semantic search in stages, and reading the photos in again for a new
//! model.
//!
//! - **Standard** (`clip-b32`): CLIP ViT-B/32 image vectors (tables `image_vector`/`text_vector`, also from the
//!   imported ones) with the small multilingual text encoder.
//! - **Mehrsprachig** (`mclip`): the same image vectors with the larger M-CLIP text model (`xlmr.rs`);
//!   no reading in. Both CLIP stages also set the text-model setting of `semantic` (`textModel`).
//! - **Beste Treffer** (`siglip2-base`, SigLIP 2, `siglip.rs`); `siglip2-large` exists as a hidden
//!   stage (setting only, not offered in the settings window). SigLIP vectors live per model in
//!   `image_vector_model` / `text_vector_model` (column `model` = repo name), so switching never loses
//!   vectors and switching back is immediate.
//!
//! Switching to a stage whose vectors are not complete sets it as **target**: a background job
//! (QoS BACKGROUND, throttled, cancellable) computes the missing image and description vectors; the
//! search keeps using the **active** stage until the job is through, then the target becomes active.
//! Settings keys: `searchModel` (active), `searchModelTarget` (being prepared).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::db::Db;
use crate::module::{Definition, Status};
use crate::similar::Vectors;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    Fast,
    Multilingual,
    Balanced,
    Best,
}

/// Stages offered in the settings window (one card each).
pub const STAGES: [Stage; 3] = [Stage::Fast, Stage::Multilingual, Stage::Balanced];
/// All stages including the hidden SigLIP 2 Large.
pub const ALL_STAGES: [Stage; 4] = [Stage::Fast, Stage::Multilingual, Stage::Balanced, Stage::Best];

/// Facts of a stage for the choice in the settings. German texts (translated where displayed).
/// Measured values: M1 Pro, graineo's own implementation.
pub struct Info {
    /// short name of the stage
    pub title: &'static str,
    /// purpose in one sentence
    pub purpose: &'static str,
    pub strengths: &'static str,
    pub weaknesses: &'static str,
    /// recommendation: for whom the stage fits
    pub for_whom: &'static str,
    pub languages: &'static str,
    pub maker: &'static str,
    pub license: &'static str,
    /// model name(s) as on Hugging Face
    pub model: &'static str,
    /// working memory while searching (text part loaded), MB
    pub memory_search_mb: u32,
    /// working memory while reading photos (image part loaded), MB
    pub memory_read_mb: u32,
    /// one search query, ms
    pub ms_query: u32,
    /// one photo at full speed incl. reading its preview, ms
    pub ms_photo: u32,
    /// share of searched photos found at rank 1 for German / English queries (XTD10, %), own measurement
    pub r1_de: f32,
    pub r1_en: f32,
    /// quality on a scale 1…5 (from `r1_de`)
    pub quality: u8,
    /// width of the vectors
    pub dim: usize,
}

impl Stage {
    /// Value in the settings.
    pub fn key(self) -> &'static str {
        match self {
            Stage::Fast => "clip-b32",
            Stage::Multilingual => "mclip",
            Stage::Balanced => "siglip2-base",
            Stage::Best => "siglip2-large",
        }
    }

    pub fn from_key(k: &str) -> Option<Stage> {
        ALL_STAGES.into_iter().find(|s| s.key() == k)
    }

    /// Module(s) the stage needs.
    pub fn modules(self) -> &'static [&'static Definition] {
        match self {
            Stage::Fast => &[&crate::module::TEXT, &crate::module::IMAGE],
            Stage::Multilingual => &[&crate::module::MCLIP, &crate::module::IMAGE],
            Stage::Balanced => &[&crate::module::SIGLIP_BASE],
            Stage::Best => &[&crate::module::SIGLIP_LARGE],
        }
    }

    /// SigLIP module (its repo name is the value of the `model` column); `None` for the CLIP stage.
    pub fn siglip(self) -> Option<&'static Definition> {
        match self {
            Stage::Fast | Stage::Multilingual => None,
            Stage::Balanced => Some(&crate::module::SIGLIP_BASE),
            Stage::Best => Some(&crate::module::SIGLIP_LARGE),
        }
    }

    /// Model folder for queries (installed module, for tests also an existing Hugging Face cache).
    pub fn folder(self) -> Option<PathBuf> {
        match self {
            Stage::Fast => crate::semantic::text_folder(),
            Stage::Multilingual => crate::semantic::mclip_folder(),
            _ => self.siglip().and_then(|d| crate::siglip::folder(d)),
        }
    }

    /// Text model of a CLIP stage (`None` for SigLIP).
    pub fn text_model(self) -> Option<crate::semantic::TextModel> {
        match self {
            Stage::Fast => Some(crate::semantic::TextModel::Standard),
            Stage::Multilingual => Some(crate::semantic::TextModel::Multilingual),
            _ => None,
        }
    }

    /// Does choosing this stage mean reading all photos in again (own image vectors)?
    pub fn needs_reindex(self) -> bool {
        self.siglip().is_some()
    }

    /// Is `d` one of the stage's own modules? The CLIP image module belongs to "Standard"; "Mehrsprachig" only
    /// shares it (it is always there once the search works at all).
    fn owns(self, d: &Definition) -> bool {
        self == Stage::Fast || d.id != crate::module::IMAGE.id
    }

    /// Download size of the stage's own files (the CLIP image module the "Mehrsprachig" stage shares with
    /// "Standard" is counted only there).
    pub fn download_bytes(self) -> u64 {
        self.modules().iter().filter(|d| self.owns(d)).flat_map(|d| d.files.iter()).map(|f| f.size).sum()
    }

    /// Install state of the stage from the states of its modules (`status_of`, e.g. `module::status`).
    /// Its own modules decide: none of them there = `Missing`, whatever shared modules are installed; some of
    /// their files there = `Partial`. A stage whose own modules are complete still needs the shared ones to be
    /// `Installed`.
    pub fn install_status(self, status_of: impl Fn(&Definition) -> Status) -> Status {
        let (mut own_missing, mut all_installed) = (true, true);
        for d in self.modules() {
            let st = status_of(d);
            all_installed &= st == Status::Installed;
            own_missing &= !self.owns(d) || st == Status::Missing;
        }
        if all_installed {
            Status::Installed
        } else if own_missing {
            Status::Missing
        } else {
            Status::Partial
        }
    }

    pub fn info(self) -> &'static Info {
        match self {
            Stage::Fast => &FAST,
            Stage::Multilingual => &MULTILINGUAL,
            Stage::Balanced => &BALANCED,
            Stage::Best => &BEST,
        }
    }
}

pub static FAST: Info = Info {
    title: "Schnell",
    purpose: "Findet Fotos nach Inhalt mit wenig Rechenzeit und Speicher.",
    strengths: "Sofort bereit, liest neue Fotos schnell ein, braucht wenig Speicher.",
    weaknesses: "Versteht Deutsch und andere Sprachen schwächer als Englisch, übersieht öfter Einzelheiten.",
    for_whom: "Für ältere oder knappe Macs und wenn Suchwörter meist englisch sind.",
    languages: "50+ Sprachen (Englisch am besten)",
    maker: "OpenAI (Bild), sentence-transformers (Text)",
    license: "MIT / Apache-2.0",
    model: "CLIP ViT-B/32 + clip-ViT-B-32-multilingual-v1",
    memory_search_mb: MEASURED_FAST.0,
    memory_read_mb: MEASURED_FAST.1,
    ms_query: MEASURED_FAST.2,
    ms_photo: MEASURED_FAST.3,
    r1_de: MEASURED_FAST.4,
    r1_en: MEASURED_FAST.5,
    quality: 2,
    dim: 512,
};

pub static MULTILINGUAL: Info = Info {
    title: "Mehrsprachig",
    purpose: "Versteht Suchwörter auf Deutsch und in vielen anderen Sprachen deutlich besser; die Fotos bleiben eingelesen.",
    strengths: "Kein Neu-Einlesen: wirkt sofort nach dem Installieren, auf allen schon eingelesenen Fotos.",
    weaknesses: "Größerer Download, jede Anfrage dauert etwas länger; sieht Fotos so wie „Standard“.",
    for_whom: "Für alle, die auf Deutsch suchen und nicht alle Fotos neu einlesen wollen.",
    languages: "48 Trainingssprachen, weitere über XLM-RoBERTa (100 Sprachen)",
    maker: "F. Carlsson et al. (Multilingual-CLIP), OpenAI (Bild)",
    license: "MIT",
    model: "M-CLIP/XLM-Roberta-Large-Vit-B-32 + CLIP ViT-B/32",
    memory_search_mb: crate::module::MCLIP_MEMORY_MB,
    memory_read_mb: MEASURED_FAST.1,
    ms_query: crate::module::MCLIP_MS,
    ms_photo: MEASURED_FAST.3,
    r1_de: MEASURED_MCLIP.0,
    r1_en: MEASURED_MCLIP.1,
    quality: 3,
    dim: 512,
};

pub static BALANCED: Info = Info {
    title: "Beste Treffer",
    purpose: "Die besten Treffer: liest jedes Foto mit einem neuen, genaueren Bildmodell ein.",
    strengths: "Versteht Suchwörter in vielen Sprachen am besten und sieht das ganze Foto statt nur der Mitte.",
    weaknesses: "Alle Fotos werden einmal neu eingelesen (im Hintergrund, gedrosselt); Japanisch schwächer.",
    for_whom: "Für die meisten: wer oft nach Inhalten sucht und einmal Einlesezeit in Kauf nimmt.",
    languages: "109 Sprachen im Training (u. a. Deutsch, Englisch, Französisch, Spanisch, Japanisch)",
    maker: "Google (SigLIP 2 Base)",
    license: "Apache-2.0",
    model: "google/siglip2-base-patch16-256",
    memory_search_mb: MEASURED_BALANCED.0,
    memory_read_mb: MEASURED_BALANCED.1,
    ms_query: MEASURED_BALANCED.2,
    ms_photo: MEASURED_BALANCED.3,
    r1_de: MEASURED_BALANCED.4,
    r1_en: MEASURED_BALANCED.5,
    quality: 4,
    dim: 768,
};

pub static BEST: Info = Info {
    title: "Beste Treffer – groß",
    purpose: "Die genauesten Treffer, wenn Speicher und Einlesezeit keine Rolle spielen.",
    strengths: "Erkennt auch Einzelheiten und ungewöhnliche Beschreibungen am sichersten.",
    weaknesses: "Großer Download, viel Arbeitsspeicher, das Einlesen aller Fotos dauert Stunden.",
    for_whom: "Für Macs mit viel Arbeitsspeicher (32 GB und mehr).",
    languages: "109 Sprachen im Training (u. a. Deutsch, Englisch, Französisch, Spanisch, Japanisch)",
    maker: "Google (SigLIP 2 Large)",
    license: "Apache-2.0",
    model: "google/siglip2-large-patch16-256",
    memory_search_mb: MEASURED_BEST.0,
    memory_read_mb: MEASURED_BEST.1,
    ms_query: MEASURED_BEST.2,
    ms_photo: MEASURED_BEST.3,
    r1_de: MEASURED_BEST.4,
    r1_en: MEASURED_BEST.5,
    quality: 5,
    dim: 1024,
};

// measured (memory search MB, memory read MB, ms per query, ms per photo, R@1 de, R@1 en)
// M1 Pro, 16 GB, while other builds were running (load 15–70, swap full): times are upper bounds.
// Quality: XTD10 with the own Rust implementation.
pub const MEASURED_FAST: (u32, u32, u32, u32, f32, f32) = (crate::module::STD_MEMORY_MB, 650, crate::module::STD_MS, 60, 39.2, 47.9);
/// R@1 de/en of M-CLIP text with CLIP B/32 images
/// (English: PyTorch measurement of the same model, messung-textmodell.md)
const MEASURED_MCLIP: (f32, f32) = (51.9, 53.7);
pub const MEASURED_BALANCED: (u32, u32, u32, u32, f32, f32) = (410, 480, 70, 270, 62.1, 77.2);
/// Large: memory measured (footprint 1,3 GB while reading); times only estimated from the arithmetic
/// (about 3,5× Base) because the measurement ran under heavy load with swapping (2,8 s per photo).
pub const MEASURED_BEST: (u32, u32, u32, u32, f32, f32) = (1300, 1300, 250, 950, 66.3, 77.6);
pub const LARGE_QUALITY: &str = "Top-1 66,3 %, Top-10 93,8 % (Deutsch)";

/// Recommended stage ("Für die meisten").
pub const RECOMMENDED: Stage = Stage::Balanced;

// ───────────────────────────────────────────── Choice

static ROUND: AtomicU64 = AtomicU64::new(0);

/// Changes whenever the active stage or the target changes (a loaded search state must be rebuilt).
pub fn round() -> u64 {
    ROUND.load(Ordering::Relaxed)
}

/// (active, target, model of the active stage present) as last read; the settings file and the model
/// folder are read at most once a second (the settings window and the search ask every frame).
static CHOICE: Mutex<Option<(Instant, Stage, Option<Stage>)>> = Mutex::new(None);

/// Stage the search uses instead of the configured one while the self-test found the configured one defective
/// ([`crate::search_selftest`]); visible in the settings, cleared when the configured stage passes again.
static FALLBACK: Mutex<Option<Stage>> = Mutex::new(None);

/// The stage that replaces the configured one right now, if any.
pub fn fallback() -> Option<Stage> {
    *FALLBACK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Use `s` instead of the configured stage (`None`: back to the configured one); the loaded search state is rebuilt.
pub fn set_fallback(s: Option<Stage>) {
    let mut f = FALLBACK.lock().unwrap_or_else(|e| e.into_inner());
    if *f != s {
        *f = s;
        drop(f);
        forget_choice();
    }
}

/// The stage as configured (the fallback of the self-test ignored).
pub fn configured() -> Stage {
    choice_configured().0
}

fn choice() -> (Stage, Option<Stage>) {
    let (a, z) = choice_configured();
    (fallback().unwrap_or(a), z)
}

fn choice_configured() -> (Stage, Option<Stage>) {
    let mut c = CHOICE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, a, z)) = *c {
        if t.elapsed() < Duration::from_secs(1) {
            return (a, z);
        }
    }
    // the CLIP stages follow the text-model choice of `semantic` (M-CLIP as soon as it is installed,
    // unless "standard" was chosen); a SigLIP stage whose model is missing falls back to them
    let clip = match crate::semantic::selected_text_model() {
        crate::semantic::TextModel::Multilingual => Stage::Multilingual,
        crate::semantic::TextModel::Standard => Stage::Fast,
    };
    let a = match crate::settings::value("searchModel").as_str().and_then(Stage::from_key) {
        Some(s) if s.siglip().is_some() && s.folder().is_some() => s,
        _ => clip,
    };
    let z = crate::settings::value("searchModelTarget").as_str().and_then(Stage::from_key).filter(|s| *s != a);
    *c = Some((Instant::now(), a, z));
    (a, z)
}

fn forget_choice() {
    *CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    ROUND.fetch_add(1, Ordering::Relaxed);
}

/// Stage the search uses now. A SigLIP stage whose model is missing falls back to "Schnell".
pub fn active() -> Stage {
    choice().0
}

/// Stage being prepared (vectors computed in the background), if any.
pub fn target() -> Option<Stage> {
    choice().1
}

/// A module was installed or removed: read the choice again.
pub fn modules_changed() {
    forget_choice();
    crate::content_keywords::model_changed();
}

fn set_active(s: Stage) {
    if let Some(m) = s.text_model() {
        crate::semantic::set_text_model(m);
    }
    crate::settings::set("searchModel", serde_json::json!(s.key()));
    crate::settings::set("searchModelTarget", serde_json::Value::Null);
    forget_choice();
}

/// The user chooses a stage. "Schnell" (and a stage whose vectors are complete) becomes active at
/// once; otherwise it becomes the target and the job reads the photos in. Returns: active right away.
pub fn choose(db: &Db, s: Stage) -> bool {
    stop();
    // "complete" means usable vectors, not entries: a reading that failed for most photos is no reason to switch
    let complete = || {
        progress_of(db, s).is_some_and(|(done, total)| done >= total) && crate::search_health::Coverage::of(db, crate::image_vectors::VectorModel::of_stage(s)).is_none_or(|c| !c.too_low())
    };
    if !s.needs_reindex() || complete() {
        set_active(s);
        return true;
    }
    crate::settings::set("searchModelTarget", serde_json::json!(s.key()));
    forget_choice();
    false
}

/// Give up the target (the vectors computed so far stay for later).
pub fn cancel_target() {
    stop();
    crate::settings::set("searchModelTarget", serde_json::Value::Null);
    forget_choice();
}

// ───────────────────────────────────────────── Vectors

/// Image vectors of a stage: done and total (photos). `None` if the library cannot be read.
pub fn progress_of(db: &Db, s: Stage) -> Option<(i64, i64)> {
    crate::image_vectors::progress_of(db, crate::image_vectors::VectorModel::of_stage(s))
}

fn blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn load_table(db: &Db, table: &str, model: &str, dim: usize) -> Result<Vectors, String> {
    let f = |e: rusqlite::Error| e.to_string();
    let mut v = Vectors::with_dim(dim);
    let mut st = db.conn.prepare(&format!("SELECT file, vec FROM {table} WHERE model = ?1")).map_err(f)?;
    let mut rows = st.query([model]).map_err(f)?;
    let mut buf = Vec::with_capacity(dim);
    while let Some(r) = rows.next().map_err(f)? {
        let (d, b): (i64, Vec<u8>) = (r.get(0).map_err(f)?, r.get(1).map_err(f)?);
        if b.len() == dim * 4 {
            buf.clear();
            buf.extend(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
            v.insert_into(d, &buf);
        }
    }
    Ok(v)
}

/// Image and description vectors of a stage for the search.
pub fn load_vectors(db: &Db, s: Stage) -> Result<(Vectors, Option<Vectors>), String> {
    match s.siglip() {
        None => {
            let m = s.text_model().unwrap_or(crate::semantic::TextModel::Standard);
            Ok((Vectors::load(db)?, crate::similar::load_text_model(db, m).ok()))
        }
        Some(d) => {
            let dim = s.info().dim;
            Ok((crate::image_vectors::VectorModel::Siglip(d).load(db)?, load_table(db, "text_vector_model", d.repo(), dim).ok()))
        }
    }
}

/// Encoder for search queries of a stage.
pub enum QueryEncoder {
    /// CLIP space: standard or M-CLIP text model
    Clip(crate::semantic::QueryEncoder),
    Siglip(crate::siglip::TextTower),
}

impl QueryEncoder {
    pub fn load(s: Stage) -> Result<QueryEncoder, String> {
        let dir = s.folder().ok_or("Suchmodell fehlt")?;
        Ok(match s.text_model() {
            Some(m) => QueryEncoder::Clip(crate::semantic::QueryEncoder::load(m)?),
            None => QueryEncoder::Siglip(crate::siglip::TextTower::load(&dir)?),
        })
    }

    /// Like [`Self::embed`], but a vector the ranking cannot use (computation failed, empty, NaN) is an error that
    /// names the cause instead of a search that finds nothing.
    pub fn embed_checked(&self, text: &str) -> Result<Vec<f32>, String> {
        let v = match self {
            QueryEncoder::Clip(e) => e.embed(text),
            QueryEncoder::Siglip(t) => t.embed_one(text)?,
        };
        crate::search_health::check_query(&v)?;
        Ok(v)
    }

    /// Query → normalized vector (in the space of the stage's image vectors).
    pub fn embed(&self, text: &str) -> Vec<f32> {
        match self {
            QueryEncoder::Clip(e) => e.embed(text),
            QueryEncoder::Siglip(t) => t.embed_one(text).unwrap_or_else(|_| vec![0.0; t.dim()]),
        }
    }
}

// ───────────────────────────────────────────── Reading the photos in (background job)

/// State of the running job for the settings and the activity display.
#[derive(Clone, Debug)]
pub struct Progress {
    pub stage: Stage,
    /// done / all (photos, or descriptions in the second part)
    pub done: i64,
    pub total: i64,
    /// computed in this run and the time since its start (for the remaining time)
    pub run_done: i64,
    pub since: Instant,
    /// "Fotos" or "Beschreibungen"
    pub part: &'static str,
    /// seconds per photo over the last minute (`None`: too little data yet)
    pub recent: Option<f64>,
    /// when `run_done` last changed
    pub moved: Instant,
}

impl Progress {
    /// Remaining time from the real pace of the last minute (the pace of the whole run until there is one).
    pub fn remaining(&self) -> Option<Duration> {
        if self.run_done < 8 {
            return None;
        }
        let per = self.recent.unwrap_or_else(|| self.since.elapsed().as_secs_f64() / self.run_done as f64);
        Some(Duration::from_secs_f64(per * (self.total - self.done).max(0) as f64))
    }

    /// How long no photo was finished (the display says it is waiting after a minute).
    pub fn idle(&self) -> Duration {
        self.moved.elapsed()
    }
}

static PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);

/// Window of the last minute for the pace: (time, photos done in this run), and when the count last changed.
struct Pace {
    window: std::collections::VecDeque<(Instant, i64)>,
    moved: Instant,
    last: i64,
}

static PACE: Mutex<Option<Pace>> = Mutex::new(None);

/// Add the pace of the last minute and the time of the last movement to a report of [`run`].
fn track(mut p: Progress) -> Progress {
    let mut g = PACE.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let pace = g.get_or_insert_with(|| Pace { window: Default::default(), moved: now, last: 0 });
    if p.run_done < pace.last || p.run_done == 0 {
        *pace = Pace { window: Default::default(), moved: now, last: 0 };
    }
    if p.run_done != pace.last || pace.window.is_empty() {
        pace.moved = now;
        pace.last = p.run_done;
        pace.window.push_back((now, p.run_done));
    }
    while pace.window.front().is_some_and(|f| now.duration_since(f.0) > Duration::from_secs(60)) && pace.window.len() > 2 {
        pace.window.pop_front();
    }
    if let (Some(a), Some(b)) = (pace.window.front(), pace.window.back()) {
        let (dt, dn) = (b.0.duration_since(a.0).as_secs_f64(), b.1 - a.1);
        p.recent = (dt >= 5.0 && dn > 0).then(|| dt / dn as f64);
    }
    p.moved = pace.moved;
    p
}
static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

/// Error of the last run of the job (`None` after a run that ended well); shown in the settings instead of a
/// count that silently stands still.
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

pub fn last_error() -> Option<String> {
    LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn record_result(stage: Stage, r: &Result<bool, String>) {
    let e = r.as_ref().err().map(|e| e.to_string());
    if let Some(e) = &e {
        eprintln!("search model {}: {e}", stage.key());
    }
    *LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = e;
}

pub fn progress() -> Option<Progress> {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

/// Ask a running job to stop (it ends after the current photos).
pub fn stop() {
    if running() {
        CANCEL.store(true, Ordering::Relaxed);
    }
}

/// Throttle: after every batch the job pauses `factor` times as long as it computed (1.0 = at most
/// about half of the time computes). A switch the user chose (the stage is the target) and
/// `GRAINEO_REINDEX_FULL=1` (measurements) do not pause; only the quiet run for new photos does.
fn throttle_factor(stage: Stage) -> f64 {
    if std::env::var_os("GRAINEO_REINDEX_FULL").is_some() || target() == Some(stage) {
        0.0
    } else {
        1.0
    }
}

/// Stage that needs vectors now: the target, else an active SigLIP stage (new photos).
pub fn due() -> Option<Stage> {
    target().or_else(|| Some(active()).filter(|s| s.siglip().is_some()))
}

/// What the job thread does after it ran `ran`: the stage [`due`] names now, if the thread was asked to stop (the
/// user chose another stage, or gave the target up, while it read) or another stage is due than the one it ran.
/// [`start`] says no while the thread still runs, so the thread itself must go on; otherwise the new target would
/// stand at "0 of N" until the next round of the library. A stage that ended on its own (done, error, photos left
/// for later) is not run again.
fn next_stage(ran: Stage, stopped: bool, due: Option<Stage>) -> Option<Stage> {
    due.filter(|d| stopped || *d != ran)
}

/// Start the job in a background thread if a stage needs vectors and none runs. `on_change` is called
/// after the job made the target active. A change of the stage while it runs is taken up by the thread itself
/// ([`next_stage`]). Returns: started.
pub fn start(on_change: impl Fn() + Send + 'static) -> bool {
    let Some(stage) = due() else { return false };
    if stage.folder().is_none() || RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    CANCEL.store(false, Ordering::Relaxed);
    std::thread::spawn(move || {
        let mut stage = stage;
        loop {
            let stopped = run_stage(stage, &on_change);
            let next = || next_stage(stage, stopped, due()).filter(|s| s.folder().is_some());
            if let Some(n) = next() {
                stage = n;
                continue;
            }
            RUNNING.store(false, Ordering::SeqCst);
            // a choice made in this very moment found the job still running: look once more, as the only runner
            match next() {
                Some(n) if !RUNNING.swap(true, Ordering::SeqCst) => stage = n,
                _ => break,
            }
        }
    });
    true
}

/// One run of the job for `stage` in the job thread. Returns: it was asked to stop.
fn run_stage(stage: Stage, on_change: &dyn Fn()) -> bool {
    // the user waits for a switch they chose: normal priority; new photos are read in quietly at the back
    let user_switch = target() == Some(stage);
    pools::platform::set_priority(if user_switch { pools::platform::Priority::Utility } else { pools::platform::Priority::Background });
    *PACE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let r = Db::standard().map_err(|e| e.to_string()).and_then(|db| run(&db, stage, &CANCEL, &|p| *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(track(p))));
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // taken here: a request that comes later belongs to the next run
    let stopped = CANCEL.swap(false, Ordering::SeqCst);
    record_result(stage, &r);
    if r == Ok(true) && target() == Some(stage) {
        set_active(stage);
        on_change();
    }
    stopped
}

/// Compute all missing image vectors (then description vectors) of `stage`. Returns: complete
/// (`false` = cancelled). Photos whose preview cannot be read get a zero vector (not tried again;
/// the search skips zero vectors).
pub fn run(db: &Db, stage: Stage, cancel: &AtomicBool, report: &dyn Fn(Progress)) -> Result<bool, String> {
    let d = stage.siglip().ok_or("„Schnell“ liest über den bisherigen Weg ein")?;
    let dir = stage.folder().ok_or("Suchmodell fehlt")?;
    let factor = throttle_factor(stage);
    // an earlier reading that mostly failed left markers behind: read those photos again (once per run)
    crate::search_health::heal_failed_once(db, crate::image_vectors::VectorModel::Siglip(d));
    let (done, total) = progress_of(db, stage).ok_or("Bibliothek nicht lesbar")?;
    let since = Instant::now();
    if done < total {
        report(Progress { stage, done, total, run_done: 0, since, part: "Fotos", recent: None, moved: since });
        let model = crate::image_vectors::VectorModel::Siglip(d);
        let opt = crate::image_vectors::Run {
            files: None,
            cancel,
            background: false,
            throttle: factor,
            report: &|n| report(Progress { stage, done: done + n, total: total.max(done + n), run_done: n, since, part: "Fotos", recent: None, moved: since }),
            retry_failed: false,
            scoring: None,
        };
        let out = crate::image_vectors::run(db, model, &opt)?;
        if !out.complete {
            return Ok(false);
        }
    }
    // description vectors of the AI descriptions (same model, text part)
    let open: Vec<(i64, String)> = {
        let mut st = db
            .conn
            .prepare("SELECT k.file, coalesce(k.keywords,'[]'), coalesce(k.scene,''), coalesce(k.reason,'') FROM ai k WHERE k.file NOT IN (SELECT file FROM text_vector_model WHERE model = ?1)")
            .map_err(|e| e.to_string())?;
        let r = st
            .query_map([d.repo()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|(f, k, s, b)| (f, description_text(&k, &s, &b)))
            .collect();
        r
    };
    if !open.is_empty() {
        let tower = crate::siglip::TextTower::load(&dir)?;
        let (total, since) = (open.len() as i64, Instant::now());
        for (i, chunk) in open.chunks(8).enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let t = Instant::now();
            let texts: Vec<&str> = chunk.iter().map(|x| x.1.as_str()).collect();
            let vecs = tower.embed(&texts)?;
            let tx = db.bulk_tx().map_err(|e| e.to_string())?;
            for ((file, _), v) in chunk.iter().zip(&vecs) {
                tx.execute("INSERT OR REPLACE INTO text_vector_model(file, model, vec) VALUES(?1, ?2, ?3)", rusqlite::params![file, d.repo(), blob(v)]).map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())?;
            let n = ((i + 1) * 8).min(open.len()) as i64;
            report(Progress { stage, done: n, total, run_done: n, since, part: "Beschreibungen", recent: None, moved: since });
            std::thread::sleep(t.elapsed().mul_f64(factor));
        }
    }
    Ok(true)
}

/// A thumbnail the app already has for this file, read only (the cache's inventory and files stay untouched,
/// nothing is written or removed): the developed preview first (what the photo looks like in graineo), then
/// the small grid levels. `None` if none is there or it cannot be decoded. 256 px are enough for SigLIP.
pub fn cached_preview(file: i64, key: u64) -> Option<image::RgbImage> {
    let decode = |p: PathBuf| -> Option<image::RgbImage> {
        let bytes = std::fs::read(p).ok()?;
        image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok().map(|i| i.to_rgb8())
    };
    // the store by image ID first (the small preview of the original; read-only, no use is recorded)
    let store = crate::preview::standard_store();
    if let Some(image) = store.original_of(file) {
        if let Some(img) = decode(store.path(image, crate::preview::store::Kind::Small)) {
            return Some(img);
        }
    }
    let cache = crate::cache_folder();
    let developed = crate::preview::developed_folder();
    crate::preview::SMALL_CHOICES
        .iter()
        .find_map(|l| decode(developed.join(format!("{file}-{l}.jpg"))))
        .or_else(|| crate::preview::SMALL_CHOICES.iter().find_map(|l| decode(crate::preview::file_in(&cache, key, *l))))
}

/// Text of an AI description as it is embedded (keywords sorted, scene, reasoning).
pub fn description_text(keywords_json: &str, scene: &str, reason: &str) -> String {
    crate::semantic::description_text(keywords_json, scene, reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change of the stage while the job reads is taken up by the job thread itself.
    #[test]
    fn the_job_goes_on_with_the_stage_chosen_meanwhile() {
        use Stage::{Balanced, Best};
        // the user chose another stage while Balanced was read: `choose` stopped the run, Best is due
        assert_eq!(next_stage(Balanced, true, Some(Best)), Some(Best));
        // stopped and chosen again (or the target given up while the active stage still needs vectors)
        assert_eq!(next_stage(Balanced, true, Some(Balanced)), Some(Balanced));
        // the target became active and another stage is due
        assert_eq!(next_stage(Balanced, false, Some(Best)), Some(Best));
        // ended on its own (done, an error, photos left for a later round): not at once again
        assert_eq!(next_stage(Balanced, false, Some(Balanced)), None);
        assert_eq!(next_stage(Balanced, true, None), None);
    }

    #[test]
    fn keys_round_trip_and_modules() {
        for s in STAGES {
            assert_eq!(Stage::from_key(s.key()), Some(s));
            assert!(!s.modules().is_empty());
            assert!(s.download_bytes() > 0);
            let i = s.info();
            assert!((1..=5).contains(&i.quality));
        }
        assert_eq!(Stage::Balanced.info().dim, 768);
        assert_eq!(Stage::Best.info().dim, 1024);
        assert!(Stage::Fast.siglip().is_none());
    }

    #[test]
    fn install_status_follows_the_stages_own_modules() {
        use crate::module::{IMAGE, MCLIP, SIGLIP_BASE, TEXT};
        let with = |pairs: &'static [(&'static str, Status)]| move |d: &Definition| pairs.iter().find(|p| p.0 == d.id).map(|p| p.1.clone()).unwrap_or(Status::Missing);
        let m = Stage::Multilingual;
        // own module not loaded, the shared image module there: not "incomplete"
        assert_eq!(m.install_status(with(&[(IMAGE.id, Status::Installed)])), Status::Missing);
        assert_eq!(m.install_status(with(&[])), Status::Missing);
        assert_eq!(m.install_status(with(&[(MCLIP.id, Status::Partial), (IMAGE.id, Status::Installed)])), Status::Partial);
        assert_eq!(m.install_status(with(&[(MCLIP.id, Status::Installed), (IMAGE.id, Status::Installed)])), Status::Installed);
        // own module complete, the shared one gone: the setup has something left to load
        assert_eq!(m.install_status(with(&[(MCLIP.id, Status::Installed)])), Status::Partial);
        // "Standard" owns both of its modules
        assert_eq!(Stage::Fast.install_status(with(&[(IMAGE.id, Status::Installed)])), Status::Partial);
        assert_eq!(Stage::Fast.install_status(with(&[])), Status::Missing);
        assert_eq!(Stage::Fast.install_status(with(&[(TEXT.id, Status::Installed), (IMAGE.id, Status::Installed)])), Status::Installed);
        // single-module stages
        assert_eq!(Stage::Balanced.install_status(with(&[])), Status::Missing);
        assert_eq!(Stage::Balanced.install_status(with(&[(SIGLIP_BASE.id, Status::Partial)])), Status::Partial);
        assert_eq!(Stage::Balanced.install_status(with(&[(SIGLIP_BASE.id, Status::Installed)])), Status::Installed);
    }

    #[test]
    fn remaining_time_from_pace() {
        let p = Progress { stage: Stage::Balanced, done: 100, total: 1100, run_done: 4, since: Instant::now(), part: "Fotos", recent: None, moved: Instant::now() };
        assert!(p.remaining().is_none());
        let p = Progress { run_done: 100, since: Instant::now() - Duration::from_secs(100), ..p };
        let r = p.remaining().unwrap().as_secs_f64();
        assert!((r - 1000.0).abs() < 5.0, "{r}");
    }

    #[test]
    fn description_like_ai_scanner() {
        assert_eq!(description_text(r#"["b","a"]"#, "Strand", ""), "a, b. Strand");
    }

    #[test]
    fn remaining_follows_the_recent_pace_and_a_user_switch_is_not_throttled() {
        let since = Instant::now();
        let mut p = Progress { stage: Stage::Balanced, done: 100, total: 200, run_done: 100, since, part: "Fotos", recent: Some(2.0), moved: since };
        assert_eq!(p.remaining().unwrap().as_secs(), 200);
        p.recent = None;
        p.run_done = 4;
        assert!(p.remaining().is_none());
        assert!(p.idle() < Duration::from_secs(5));
    }
}
