//! Aesthetic scores ("Beste Fotos", column "Ästhetik"): the one owner of all aesthetic values.
//!
//! - [`AestheticScorer`]: one scorer = one way to turn a photo into a raw value. The personal scorer
//!   ([`personal`]: a small logistic regression on the photo's image vector, learned from the user's own ratings),
//!   improved-aesthetic ([`improved`]: an MLP on the CLIP ViT-L/14 vector, module `clip-l14`) and TOPIQ-IAA
//!   ([`topiq`]: graineo's own network on the pixels of the preview, module `topiq-iaa`, non-commercial only).
//! - [`store`]: tables `aesthetic_score` (one row per file and scorer) and `aesthetic_model` (learned weights).
//!   The rank 0–100 is computed in memory per scorer ([`store::Ranks`]).
//! - Scoring happens where the input is made: vector scorers in [`vectors_saved`] (called by the one vector job,
//!   [`crate::image_vectors`]), after learning anew for all vectors at once; [`job`] scores a list of files in the
//!   foreground ("Beste Fotos") and computes missing vectors through the same vector job.
//! - The quiet background: [`maintain`] (learns anew by the rule of [`personal::due`], catches up on scores) and
//!   [`pixels::background`] (TOPIQ, only while chosen), run by the app's vector round in the turn of the upkeep's
//!   vector chore.
//! - [`status`]: what runs right now (the app's activity list) and the one pause mark all scoring loops obey.

pub mod choice;
pub mod disagreement;
pub mod improved;
pub mod job;
pub mod parallel;
pub mod personal;
pub mod pixels;
pub mod status;
pub mod store;
pub mod topiq;
pub mod topiq_engine;
pub mod topiq_gpu;

use std::sync::atomic::{AtomicU64, Ordering};

use crate::db::Db;
use crate::image_vectors::VectorModel;

static ROUND: AtomicU64 = AtomicU64::new(0);

/// Changes whenever values were written or the choice changed (the app reloads its ranks then).
pub fn round() -> u64 {
    ROUND.load(Ordering::Relaxed)
}

pub fn poke() {
    ROUND.fetch_add(1, Ordering::Relaxed);
}

/// What a scorer looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScorerInput {
    /// the photo's image vector of this model (computed by [`crate::image_vectors`])
    Vector(VectorModel),
    /// the unedited preview with this shorter side
    Pixels { side: u32 },
}

/// One scorer, ready to score.
pub trait AestheticScorer: Send + Sync {
    /// Stored in `aesthetic_score.scorer`, e.g. `personal:clip-ViT-B-32`.
    fn id(&self) -> String;
    /// Model revision or learning state; a stored row with another version is outdated (shown, replaced later).
    fn version(&self) -> String;
    fn input(&self) -> ScorerInput;
    /// Raw values for vectors (only for [`ScorerInput::Vector`]); one per vector, higher = better.
    fn score_vectors(&self, _v: &[&[f32]]) -> Vec<f32> {
        Vec::new()
    }
    /// Raw values for previews (only for [`ScorerInput::Pixels`]).
    fn score_pixels(&self, _img: &[&image::RgbImage]) -> Vec<f32> {
        Vec::new()
    }
    /// Does this scorer compute on the graphics card (pixel scorers; the scheduler plans its threads by it)?
    fn on_card(&self) -> bool {
        false
    }
    /// `aesthetic_score.source`: what the value is based on.
    fn source(&self) -> String {
        match self.input() {
            ScorerInput::Vector(m) => format!("vector:{}", m.key()),
            ScorerInput::Pixels { .. } => "preview".into(),
        }
    }
}

/// The scorers the user can choose (settings, quick choice in "Beste Fotos").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScorerKind {
    /// learns from the user's stars and picks, on the vectors of the active search model (or CLIP L/14, see
    /// [`personal::base_model`])
    Personal,
    /// improved-aesthetic: general taste, MLP on the CLIP ViT-L/14 vector (module `clip-l14`)
    Improved,
    /// TOPIQ-IAA: rating learned on AVA, network on the pixels of the preview (module `topiq-iaa`, non-commercial)
    Topiq,
}

/// All kinds in the order of the choice.
pub const KINDS: [ScorerKind; 3] = [ScorerKind::Personal, ScorerKind::Improved, ScorerKind::Topiq];

impl ScorerKind {
    /// Value in the settings (`aestheticScorer`).
    pub fn key(self) -> &'static str {
        match self {
            ScorerKind::Personal => "personal",
            ScorerKind::Improved => "improved",
            ScorerKind::Topiq => "topiq",
        }
    }

    pub fn from_key(k: &str) -> Option<ScorerKind> {
        KINDS.into_iter().find(|s| s.key() == k)
    }

    /// Short name (German; translated where displayed).
    pub fn title(self) -> &'static str {
        match self {
            ScorerKind::Personal => "Persönlich",
            ScorerKind::Improved => "Allgemein",
            ScorerKind::Topiq => "TOPIQ",
        }
    }

    /// Long name with what it does (German; translated where displayed).
    pub fn description(self) -> &'static str {
        match self {
            ScorerKind::Personal => "Persönlich (lernt aus deinen Sternen)",
            ScorerKind::Improved => "Allgemein (improved-aesthetic, gelernt an Bewertungen vieler Menschen)",
            ScorerKind::Topiq => "TOPIQ-IAA (nicht kommerziell)",
        }
    }

    /// ID of the stored scores of this kind right now (the personal scorer depends on the image model it learns on).
    pub fn scorer_id(self, db: &Db) -> String {
        match self {
            ScorerKind::Personal => personal::scorer_id(personal::base_model(db)),
            ScorerKind::Improved => improved::ID.into(),
            ScorerKind::Topiq => topiq::ID.into(),
        }
    }

    /// Does this kind score the pixels of the preview (expensive, its own background round [`pixels::background`])
    /// instead of an image vector?
    pub fn on_pixels(self) -> bool {
        self == ScorerKind::Topiq
    }

    /// Modules this kind needs (the personal scorer works on the vectors that are there).
    pub fn modules(self) -> &'static [&'static crate::module::Definition] {
        match self {
            ScorerKind::Personal => &[],
            ScorerKind::Improved => &[&crate::module::CLIP_L14],
            ScorerKind::Topiq => &[&crate::module::TOPIQ_IAA],
        }
    }
}

/// Why a scorer cannot score now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// the personal scorer needs more rated photos: positives so far, folders they are in
    TooFewRatings { have: usize, folders: usize },
    /// enough ratings, but not learned yet (happens in the background or with "Neu lernen")
    NotLearned,
    /// the scorer's module is not loaded (the app asks to load it)
    ModuleMissing,
}

/// The scorer of a kind, ready to score.
pub fn scorer(db: &Db, kind: ScorerKind) -> Result<Box<dyn AestheticScorer>, Unavailable> {
    match kind {
        ScorerKind::Improved => match improved::ImprovedAesthetic::installed() {
            Some(s) => Ok(Box::new(s)),
            None => Err(Unavailable::ModuleMissing),
        },
        ScorerKind::Topiq => match topiq_engine::TopiqScorer::installed() {
            Some(s) => Ok(Box::new(s)),
            None => Err(Unavailable::ModuleMissing),
        },
        ScorerKind::Personal => {
            let m = personal::base_model(db);
            if let Some(h) = personal::PersonalHead::load(db, m) {
                return Ok(Box::new(h));
            }
            let (have, folders) = personal::rated(db);
            if have < personal::MIN_POSITIVE || folders < personal::MIN_FOLDERS {
                Err(Unavailable::TooFewRatings { have, folders })
            } else {
                Err(Unavailable::NotLearned)
            }
        }
    }
}

/// Scorer chosen explicitly in the settings (`None`: automatic, see [`chosen`]).
pub fn explicit() -> Option<ScorerKind> {
    crate::settings::value("aestheticScorer").as_str().and_then(ScorerKind::from_key)
}

/// Choose the scorer in the settings (`None`: automatic).
pub fn set_chosen(k: Option<ScorerKind>) {
    crate::settings::set("aestheticScorer", serde_json::json!(k.map_or("auto", ScorerKind::key)));
    poke();
}

/// The scorer in use (column, filter, sort, preselection of "Beste Fotos"): the one chosen in the settings, else
/// automatically the personal scorer once it has learned, else the general one (improved-aesthetic).
pub fn chosen(db: &Db) -> ScorerKind {
    explicit().unwrap_or_else(|| automatic(db))
}

/// The automatic default: personal once learned (on its current image model), else general. Read again when values
/// or the choice changed ([`round`]), at most every 2 s (it is asked every frame).
pub fn automatic(db: &Db) -> ScorerKind {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(u64, sysdirs::clock::Instant, ScorerKind)>> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((r, t, k)) = *c {
        if r == round() && t.elapsed().as_secs() < 2 {
            return k;
        }
    }
    let k = automatic_for(personal::PersonalHead::load(db, personal::base_model(db)).is_some());
    *c = Some((round(), sysdirs::clock::Instant::now(), k));
    k
}

/// The automatic rule itself: personal once learned, else general.
pub fn automatic_for(personal_learned: bool) -> ScorerKind {
    if personal_learned {
        ScorerKind::Personal
    } else {
        ScorerKind::Improved
    }
}

/// "Bibliothek im Hintergrund bewerten" (default on: the personal scorer costs practically nothing).
pub fn background() -> bool {
    crate::settings::value("aestheticBackground").as_bool().unwrap_or(true)
}

pub fn set_background(on: bool) {
    crate::settings::set("aestheticBackground", serde_json::json!(on));
}

/// Should the quiet background compute CLIP L/14 vectors? Only while improved-aesthetic is the scorer in use (chosen or automatic), the
/// library is scored in the background and the module is loaded (decision of the user: L/14 only then, or for a
/// "Beste Fotos" run with improved-aesthetic, which computes its own photos in the foreground).
pub fn wants_l14(db: &Db) -> bool {
    background() && chosen(db) == ScorerKind::Improved && crate::module::usable(&crate::module::CLIP_L14)
}

/// New vectors were saved (the one vector job calls this after every batch): score them with every vector scorer
/// on that model that is ready, if the library is scored in the background. Failed vectors are left out.
pub fn vectors_saved(db: &Db, m: VectorModel, saved: &[(i64, Vec<f32>)]) {
    if !background() {
        return;
    }
    for kind in KINDS.into_iter().filter(|k| !k.on_pixels()) {
        let Ok(s) = scorer(db, kind) else { continue };
        if s.input() == ScorerInput::Vector(m) {
            let rows: Vec<(i64, &[f32])> = saved.iter().filter(|(_, v)| !crate::image_vectors::is_failed(v)).map(|(f, v)| (*f, v.as_slice())).collect();
            if let Err(e) = score_and_save(db, s.as_ref(), &rows) {
                eprintln!("aesthetic {}: {e}", s.id());
            }
        }
    }
}

/// Score these vectors and store the values.
pub(crate) fn score_and_save(db: &Db, s: &dyn AestheticScorer, rows: &[(i64, &[f32])]) -> Result<usize, String> {
    if rows.is_empty() {
        return Ok(0);
    }
    let vecs: Vec<&[f32]> = rows.iter().map(|x| x.1).collect();
    let raw = s.score_vectors(&vecs);
    let values: Vec<(i64, f32)> = rows.iter().zip(raw).map(|((f, _), r)| (*f, r)).collect();
    store::save(db, &s.id(), &s.version(), &s.source(), &values)?;
    poke();
    Ok(values.len())
}

/// Quiet background work (the app's vector round, in the turn of the vector chore): learn the personal scorer
/// anew when [`personal::due`] says so, and score photos whose vector has no current value yet (e.g. vectors taken
/// over before the scorer existed). Returns: values written.
pub fn maintain(db: &Db) -> usize {
    if !background() {
        return 0;
    }
    let Some(_piece) = crate::upkeep::turn_of(crate::upkeep::Chore::Scores) else { return 0 };
    let m = personal::base_model(db);
    if personal::due(db, m) {
        match personal::train(db, m) {
            Ok(l) => eprintln!("aesthetic: learned from {} good and {} other photos (AUC {:?})", l.n_pos, l.n_neg, l.auc),
            Err(e) => eprintln!("aesthetic: learning failed: {e}"),
        }
    }
    let mut n = 0;
    for kind in KINDS.into_iter().filter(|k| !k.on_pixels()) {
        let Ok(s) = scorer(db, kind) else { continue };
        n += job::catch_up(db, s.as_ref());
    }
    n
}
