//! The personal scorer: a small logistic regression on the photo's image vector, learned from the user's own
//! ratings. Model-independent: it works on the vectors of the active search model (CLIP B/32, SigLIP …); the
//! scorer ID carries the model name, so each model has its own weights and values.
//!
//! - **Good** (positive): at least 3 stars or picked. Edited does not count (separates weakly).
//! - **Other** (negative): unrated, unpicked photos from the same folders as the good ones (otherwise it learns the
//!   folders, not the taste), at most 5 per good photo, chosen at random but reproducibly; rejected photos count as
//!   negative with double weight once there are at least 20.
//! - **From when:** 50 good photos in at least 5 folders.
//! - **Learning anew** ([`due`]): 25 new good photos or 10 % more since the last time, at most once per day; at
//!   once with [`train`] ("Neu lernen"). Learning takes well under a second for a few thousand rows; then all values
//!   of the scorer are computed anew (one dot product per vector).
//! - **Accuracy:** AUC of predictions from 5 folds split by folder (a series is never in training and test at once).

use std::collections::{HashMap, HashSet};

use super::store;
use super::{AestheticScorer, ScorerInput};
use crate::db::Db;
use crate::image_vectors::{is_failed, VectorModel};

pub const MIN_POSITIVE: usize = 50;
pub const MIN_FOLDERS: usize = 5;
const NEG_PER_POS: usize = 5;
const MIN_REJECTS: usize = 20;
const RETRAIN_NEW: i64 = 25;
const RETRAIN_SHARE: f64 = 0.10;
const RETRAIN_AFTER_S: i64 = 24 * 3600;

/// Share of the photos that must have a CLIP L/14 vector before the personal scorer learns on L/14.
const L14_COVERAGE: f64 = 0.95;

/// Image model the personal scorer learns on: CLIP ViT-L/14 once (almost) every photo has its vector (it ranks a
/// little better, measured AUC 0.74 against 0.71, and the vector is there anyway for improved-aesthetic), else that
/// of the active search stage. Each model has its own weights and values (the scorer ID carries the model).
/// The coverage is read at most once a minute: counting the usable vectors reads all of them (the app asks for the
/// scorer's ID on the UI thread).
pub fn base_model(db: &Db) -> VectorModel {
    let l14 = VectorModel::ClipL14;
    let covered = crate::module::usable(&crate::module::CLIP_L14) && l14_covered(db);
    if covered {
        l14
    } else {
        VectorModel::active()
    }
}

pub fn scorer_id(m: VectorModel) -> String {
    format!("personal:{}", m.key())
}

/// Good photos (files) right now and the number of folders they are in.
pub fn rated(db: &Db) -> (usize, usize) {
    let q = "SELECT count(*), count(DISTINCT d.folder) FROM file d WHERE d.id IN (SELECT file FROM image WHERE stars >= 3 OR flag = 1)";
    db.conn.query_row(q, [], |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize))).unwrap_or((0, 0))
}

/// Is (almost) every photo covered by a usable L/14 vector? Counting reads all vectors (0.7 s for 30 000 of them),
/// and the app asks for the scorer's ID on the UI thread: the answer is kept, after a minute it is counted anew on
/// a thread of its own while the kept one still answers; only the very first question counts at once.
fn l14_covered(db: &Db) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    type Kept = Option<(std::path::PathBuf, sysdirs::clock::Instant, bool)>;
    static KEPT: Mutex<Kept> = Mutex::new(None);
    static COUNTING: AtomicBool = AtomicBool::new(false);
    fn count(db: &Db) -> bool {
        crate::image_vectors::usable_share(db, VectorModel::ClipL14).is_some_and(|s| s >= L14_COVERAGE)
    }
    let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|k| k.0 == db.path).map(|k| (k.1.elapsed().as_secs() < 60, k.2));
    match kept {
        Some((true, v)) => v,
        Some((false, v)) => {
            if !COUNTING.swap(true, Ordering::SeqCst) {
                let path = db.path.clone();
                let started = sysdirs::thread::spawn_named("aesthetic-coverage", move || {
                    if let Ok(db) = Db::read_only(&path) {
                        let v = count(&db);
                        *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some((path, sysdirs::clock::Instant::now(), v));
                    }
                    COUNTING.store(false, Ordering::SeqCst);
                });
                if started.is_err() {
                    COUNTING.store(false, Ordering::SeqCst);
                }
            }
            v
        }
        None => {
            let v = count(db);
            *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some((db.path.clone(), sysdirs::clock::Instant::now(), v));
            v
        }
    }
}

/// The learned scorer of a model (`None`: never learned).
pub struct PersonalHead {
    model: VectorModel,
    /// weights for the scaled vector, bias last
    weights: Vec<f32>,
    version: String,
}

impl PersonalHead {
    pub fn load(db: &Db, m: VectorModel) -> Option<PersonalHead> {
        let s = store::load_model(db, &scorer_id(m))?;
        (s.weights.len() == m.dim() + 1).then_some(PersonalHead { model: m, weights: s.weights, version: s.version })
    }
}

impl AestheticScorer for PersonalHead {
    fn id(&self) -> String {
        scorer_id(self.model)
    }
    fn version(&self) -> String {
        self.version.clone()
    }
    fn input(&self) -> ScorerInput {
        ScorerInput::Vector(self.model)
    }
    fn score_vectors(&self, v: &[&[f32]]) -> Vec<f32> {
        v.iter().map(|x| logit(&self.weights, &features(x))).collect()
    }
}

/// Learning state for the settings.
pub fn state(db: &Db, m: VectorModel) -> Option<store::Model> {
    store::load_model(db, &scorer_id(m))
}

/// Is it time to learn anew (or for the first time)?
pub fn due(db: &Db, m: VectorModel) -> bool {
    let (have, folders) = rated(db);
    if have < MIN_POSITIVE || folders < MIN_FOLDERS {
        return false;
    }
    match state(db, m) {
        None => true,
        Some(s) => due_by_rule(s.n_pos, have as i64, crate::now() - s.trained),
    }
}

fn due_by_rule(learned_from: i64, have: i64, age_s: i64) -> bool {
    let new = have - learned_from;
    age_s >= RETRAIN_AFTER_S && (new >= RETRAIN_NEW || new as f64 >= RETRAIN_SHARE * learned_from.max(1) as f64)
}

/// Result of learning.
#[derive(Clone, Debug)]
pub struct Learned {
    pub n_pos: i64,
    pub n_neg: i64,
    pub auc: Option<f32>,
}

/// One training row: features, target (1 good, 0 other), weight, folder.
struct Sample {
    x: Vec<f32>,
    y: f32,
    w: f32,
    folder: i64,
}

/// Learn the scorer of model `m` from the ratings, store it and compute all its values anew.
pub fn train(db: &Db, m: VectorModel) -> Result<Learned, String> {
    // the activity list names it (background round and "Neu lernen" alike); a foreground run keeps its own line
    let _learning = super::status::begin(super::status::Lane::Background, super::ScorerKind::Personal, super::status::Doing::Learning, 0, 0);
    let vectors = m.load(db)?;
    let real: HashMap<i64, &[f32]> = vectors.entries().filter(|(_, v)| !is_failed(v)).collect();
    // files: (folder, best stars, picked, rejected)
    let mut info: HashMap<i64, (i64, i64, bool, bool)> = HashMap::new();
    {
        let mut st = db
            .conn
            .prepare("SELECT d.id, d.folder, max(b.stars), max(b.flag = 1), max(b.flag = -1) FROM file d JOIN image b ON b.file = d.id WHERE d.status = 0 GROUP BY d.id")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?, r.get::<_, bool>(4)?))))
            .map_err(|e| e.to_string())?;
        info.extend(rows.flatten().filter(|(f, _)| real.contains_key(f)));
    }
    let pos: Vec<i64> = sorted(info.iter().filter(|(_, i)| i.1 >= 3 || i.2).map(|(f, _)| *f));
    let folders: HashSet<i64> = pos.iter().map(|f| info[f].0).collect();
    if pos.len() < MIN_POSITIVE || folders.len() < MIN_FOLDERS {
        return Err(format!("too few good photos with a vector: {} in {} folders", pos.len(), folders.len()));
    }
    let mut neg: Vec<i64> = sorted(info.iter().filter(|(_, i)| folders.contains(&i.0) && i.1 == 0 && !i.2 && !i.3).map(|(f, _)| *f));
    shuffle(&mut neg, 0x6772_6169_6e65_6f);
    neg.truncate(pos.len() * NEG_PER_POS);
    let rejects: Vec<i64> = sorted(info.iter().filter(|(_, i)| i.3 && i.1 < 3 && !i.2).map(|(f, _)| *f));
    let rejects = if rejects.len() >= MIN_REJECTS { rejects } else { Vec::new() };
    if neg.is_empty() && rejects.is_empty() {
        return Err("no unrated photos in the folders of the good ones".into());
    }
    let n_neg = (neg.len() + rejects.len()) as i64;
    // balanced: both classes weigh the same in total
    let wp = n_neg as f32 / pos.len() as f32;
    let mut samples: Vec<Sample> = Vec::with_capacity(pos.len() + neg.len() + rejects.len());
    samples.extend(pos.iter().map(|f| Sample { x: features(real[f]), y: 1.0, w: wp, folder: info[f].0 }));
    samples.extend(neg.iter().map(|f| Sample { x: features(real[f]), y: 0.0, w: 1.0, folder: info[f].0 }));
    samples.extend(rejects.iter().map(|f| Sample { x: features(real[f]), y: 0.0, w: 2.0, folder: info[f].0 }));
    let auc = grouped_auc(&samples, m.dim());
    let weights = fit(&samples.iter().collect::<Vec<_>>(), m.dim(), EPOCHS);
    let trained = crate::now();
    let model = store::Model { version: format!("{trained}#{}", pos.len()), weights, n_pos: pos.len() as i64, n_neg, auc, trained };
    store::save_model(db, &scorer_id(m), &model)?;
    // all values of this scorer anew (one dot product per vector)
    let head = PersonalHead { model: m, weights: model.weights.clone(), version: model.version.clone() };
    let rows: Vec<(i64, &[f32])> = real.iter().map(|(f, v)| (*f, *v)).collect();
    super::score_and_save(db, &head, &rows)?;
    Ok(Learned { n_pos: model.n_pos, n_neg, auc })
}

fn sorted(it: impl Iterator<Item = i64>) -> Vec<i64> {
    let mut v: Vec<i64> = it.collect();
    v.sort_unstable();
    v
}

/// Reproducible shuffle (xorshift).
fn shuffle(v: &mut [i64], mut seed: u64) {
    for i in (1..v.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        v.swap(i, (seed % (i as u64 + 1)) as usize);
    }
}

/// The vector normalized and scaled to unit variance per component (any model width).
fn features(v: &[f32]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    let k = (v.len() as f32).sqrt() / n;
    v.iter().map(|x| x * k).collect()
}

fn logit(w: &[f32], x: &[f32]) -> f32 {
    let d = x.len();
    w[..d].iter().zip(x).map(|(a, b)| a * b).sum::<f32>() + w[d]
}

const EPOCHS: usize = 300;
const L2: f32 = 1e-2;

/// Weighted logistic regression with L2 (full batch, Adam). Returns weights + bias.
fn fit(s: &[&Sample], dim: usize, epochs: usize) -> Vec<f32> {
    let mut w = vec![0f32; dim + 1];
    let (mut m1, mut m2) = (vec![0f32; dim + 1], vec![0f32; dim + 1]);
    let (b1, b2, lr, eps) = (0.9f32, 0.999f32, 0.01f32, 1e-8f32);
    let total: f32 = s.iter().map(|x| x.w).sum::<f32>().max(1e-12);
    let mut g = vec![0f32; dim + 1];
    for t in 1..=epochs {
        g.iter_mut().for_each(|x| *x = 0.0);
        for x in s {
            let p = 1.0 / (1.0 + (-logit(&w, &x.x)).exp());
            let e = x.w * (p - x.y) / total;
            for (gi, xi) in g[..dim].iter_mut().zip(&x.x) {
                *gi += e * xi;
            }
            g[dim] += e;
        }
        for i in 0..dim {
            g[i] += L2 * w[i];
        }
        let (c1, c2) = (1.0 - b1.powi(t as i32), 1.0 - b2.powi(t as i32));
        for i in 0..=dim {
            m1[i] = b1 * m1[i] + (1.0 - b1) * g[i];
            m2[i] = b2 * m2[i] + (1.0 - b2) * g[i] * g[i];
            w[i] -= lr * (m1[i] / c1) / ((m2[i] / c2).sqrt() + eps);
        }
    }
    w
}

/// AUC of out-of-fold predictions, 5 folds split by folder. `None` if a class is missing.
fn grouped_auc(s: &[Sample], dim: usize) -> Option<f32> {
    const FOLDS: i64 = 5;
    let mut pred: Vec<(f32, bool)> = Vec::with_capacity(s.len());
    for k in 0..FOLDS {
        let fold = |x: &Sample| x.folder.rem_euclid(FOLDS) == k;
        let train: Vec<&Sample> = s.iter().filter(|x| !fold(x)).collect();
        if !train.iter().any(|x| x.y > 0.5) || !train.iter().any(|x| x.y < 0.5) {
            continue;
        }
        let w = fit(&train, dim, EPOCHS / 2);
        pred.extend(s.iter().filter(|x| fold(x)).map(|x| (logit(&w, &x.x), x.y > 0.5)));
    }
    auc(&pred)
}

/// Area under the ROC curve (Mann-Whitney, ties count half).
fn auc(pred: &[(f32, bool)]) -> Option<f32> {
    let mut v = pred.to_vec();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (np, nn) = (v.iter().filter(|x| x.1).count() as f64, v.iter().filter(|x| !x.1).count() as f64);
    if np == 0.0 || nn == 0.0 {
        return None;
    }
    let mut rank_sum = 0.0;
    let mut i = 0;
    while i < v.len() {
        let mut j = i;
        while j + 1 < v.len() && v[j + 1].0 == v[i].0 {
            j += 1;
        }
        let r = (i + j) as f64 / 2.0 + 1.0;
        rank_sum += r * v[i..=j].iter().filter(|x| x.1).count() as f64;
        i = j + 1;
    }
    Some(((rank_sum - np * (np + 1.0) / 2.0) / (np * nn)) as f32)
}

/// Quality step of a learned scorer for the settings: 2 good, 1 medium, 0 still learning (AUC in the tooltip).
pub fn quality_step(auc: Option<f32>) -> u8 {
    match auc {
        Some(a) if a >= 0.75 => 2,
        Some(a) if a >= 0.6 => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auc_basic() {
        assert_eq!(auc(&[(0.1, false), (0.9, true)]), Some(1.0));
        assert_eq!(auc(&[(0.9, false), (0.1, true)]), Some(0.0));
        assert_eq!(auc(&[(0.5, false), (0.5, true)]), Some(0.5));
        assert_eq!(auc(&[(0.5, true)]), None);
    }

    #[test]
    fn retrain_rule() {
        // 25 new ones or 10 % more, at most once a day
        assert!(!due_by_rule(1000, 1024, 2 * RETRAIN_AFTER_S));
        assert!(due_by_rule(1000, 1025, RETRAIN_AFTER_S));
        assert!(!due_by_rule(100, 109, 2 * RETRAIN_AFTER_S));
        assert!(due_by_rule(100, 110, 2 * RETRAIN_AFTER_S));
        assert!(!due_by_rule(100, 140, 3600));
    }

    /// Two clusters in vector space: the regression separates them, the grouped AUC sees it.
    #[test]
    fn learns_a_direction() {
        let dim = 16;
        let mut seed = 7u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 40) as f32 / 16777216.0 - 0.5
        };
        let mut s = Vec::new();
        for i in 0..400 {
            let good = i % 4 == 0;
            let mut v: Vec<f32> = (0..dim).map(|_| rnd()).collect();
            v[0] += if good { 1.0 } else { -1.0 };
            s.push(Sample { x: features(&v), y: if good { 1.0 } else { 0.0 }, w: if good { 3.0 } else { 1.0 }, folder: i % 13 });
        }
        let a = grouped_auc(&s, dim).unwrap();
        assert!(a > 0.9, "{a}");
        let w = fit(&s.iter().collect::<Vec<_>>(), dim, EPOCHS);
        let mut up = vec![0.0; dim];
        up[0] = 1.0;
        let mut down = vec![0.0; dim];
        down[0] = -1.0;
        assert!(logit(&w, &features(&up)) > logit(&w, &features(&down)));
    }

    #[test]
    fn quality_steps() {
        assert_eq!(quality_step(Some(0.8)), 2);
        assert_eq!(quality_step(Some(0.7)), 1);
        assert_eq!(quality_step(Some(0.55)), 0);
        assert_eq!(quality_step(None), 0);
    }
}
