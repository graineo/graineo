//! The one job that computes image vectors, for every search model.
//!
//! Before 1.9.0 there were two: the app's background round for CLIP ViT-B/32 (table `image_vector`) and the
//! SigLIP job of [`crate::search_model`] (table `image_vector_model`, one row per file and model). Both now call
//! [`run`] with a [`VectorModel`]; the storage of each model stays where it was (no data migration).
//!
//! - **Failed reads** get a zero vector: the file is not tried again and again. A zero vector is the "failed"
//!   marker ([`is_failed`]); search, similar photos and the aesthetic scorers skip it.
//! - **Scoring where the vector is made:** after every saved batch the vectors go to
//!   [`crate::aesthetic::vectors_saved`] (scorers on vectors cost less than a millisecond per photo).
//! - The same job serves the quiet background (waits for its turn in [`crate::upkeep`], throttled, skips drives an
//!   import writes to) and a foreground run for a list of files ("Beste Fotos", no waiting, no throttle).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::db::Db;
use crate::module::Definition;
use crate::similar::Vectors;

/// Model name stored with the CLIP ViT-B/32 vectors (`image_vector.model`).
pub const CLIP_B32: &str = "clip-ViT-B-32";

/// An image model whose vectors the library keeps.
#[derive(Clone, Copy)]
pub enum VectorModel {
    /// CLIP ViT-B/32 (module `image-encoder`), table `image_vector`
    ClipB32,
    /// SigLIP 2 (base or large), table `image_vector_model` with `model` = repo name
    Siglip(&'static Definition),
    /// CLIP ViT-L/14 (module `clip-l14`), table `image_vector_model` with `model` = repo name: the vector of the
    /// aesthetic scorers improved-aesthetic and personal-on-L/14 (no text encoder yet, so not a search model)
    ClipL14,
}

impl PartialEq for VectorModel {
    fn eq(&self, o: &Self) -> bool {
        self.key() == o.key()
    }
}

impl Eq for VectorModel {}

impl std::fmt::Debug for VectorModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key())
    }
}

/// Where the picture for a vector comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    /// the photo's own preview, read from its file (as the B/32 vectors were always made)
    File,
    /// the app's thumbnails first (no access to the original, e.g. on the NAS), the file only as fallback
    CacheFirst,
}

impl VectorModel {
    /// Value of the `model` column (and part of the aesthetic scorer IDs).
    pub fn key(self) -> &'static str {
        match self {
            VectorModel::ClipB32 => CLIP_B32,
            VectorModel::Siglip(d) => d.repo(),
            VectorModel::ClipL14 => crate::module::CLIP_L14.repo(),
        }
    }

    /// Repo name stored in `image_vector_model.model` (`None`: kept in `image_vector`).
    pub(crate) fn table_model(self) -> Option<&'static str> {
        match self {
            VectorModel::ClipB32 => None,
            VectorModel::Siglip(d) => Some(d.repo()),
            VectorModel::ClipL14 => Some(crate::module::CLIP_L14.repo()),
        }
    }

    pub fn dim(self) -> usize {
        match self {
            VectorModel::ClipB32 => 512,
            VectorModel::ClipL14 => 768,
            VectorModel::Siglip(d) if d.id == crate::module::SIGLIP_LARGE.id => 1024,
            VectorModel::Siglip(_) => 768,
        }
    }

    /// The image model of a search stage (the CLIP stages share B/32).
    pub fn of_stage(s: crate::search_model::Stage) -> VectorModel {
        s.siglip().map_or(VectorModel::ClipB32, VectorModel::Siglip)
    }

    /// The image model of the active search stage.
    pub fn active() -> VectorModel {
        Self::of_stage(crate::search_model::active())
    }

    /// Model folder (installed module, for tests an existing Hugging Face cache); `None`: not installed.
    pub fn folder(self) -> Option<PathBuf> {
        match self {
            VectorModel::ClipB32 => crate::semantic::image_folder(),
            VectorModel::Siglip(d) => crate::siglip::folder(d),
            VectorModel::ClipL14 => {
                let d = &crate::module::CLIP_L14;
                crate::module::usable(d).then(|| crate::module::folder(d))
            }
        }
    }

    fn input(self) -> Input {
        match self {
            // the unedited preview of the file, as the aesthetic values were measured (E8)
            VectorModel::ClipB32 | VectorModel::ClipL14 => Input::File,
            VectorModel::Siglip(_) => Input::CacheFirst,
        }
    }

    /// Condition "this file has a vector of the model" (SQL on `file d`); `real`: a failed marker does not count.
    /// Correlated (one primary-key lookup per file): an `IN (SELECT …)` list is built anew on every execution of a
    /// statement, which made the per-file checks quadratic (a library of 41 000 photos hung for minutes).
    fn has_vector_sql_of(self, real: bool) -> String {
        let usable = if real { format!(" AND v.vec <> zeroblob({})", self.dim() * 4) } else { String::new() };
        match self.table_model() {
            None => format!("EXISTS (SELECT 1 FROM image_vector v WHERE v.file = d.id{usable})"),
            Some(repo) => format!("EXISTS (SELECT 1 FROM image_vector_model v WHERE v.file = d.id AND v.model = '{}'{usable})", repo.replace('\'', "''")),
        }
    }

    /// SQL listing the files with a usable vector of the model (column `file`).
    pub(crate) fn usable_files_sql(self) -> String {
        let zero = self.dim() * 4;
        match self.table_model() {
            None => format!("SELECT file FROM image_vector WHERE vec <> zeroblob({zero})"),
            Some(repo) => format!("SELECT file FROM image_vector_model WHERE model = '{}' AND vec <> zeroblob({zero})", repo.replace('\'', "''")),
        }
    }

    fn has_vector_sql(self) -> String {
        self.has_vector_sql_of(false)
    }

    /// All vectors of the model (zero vectors included; see [`is_failed`]).
    pub fn load(self, db: &Db) -> Result<Vectors, String> {
        match self.table_model() {
            None => Vectors::load(db),
            Some(repo) => {
                let f = |e: rusqlite::Error| e.to_string();
                let dim = self.dim();
                let mut v = Vectors::with_dim(dim);
                let mut st = db.conn.prepare("SELECT file, vec FROM image_vector_model WHERE model = ?1").map_err(f)?;
                let mut rows = st.query([repo]).map_err(f)?;
                let mut buf = Vec::with_capacity(dim);
                while let Some(r) = rows.next().map_err(f)? {
                    let (file, b): (i64, Vec<u8>) = (r.get(0).map_err(f)?, r.get(1).map_err(f)?);
                    if b.len() == dim * 4 {
                        buf.clear();
                        buf.extend(b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
                        v.insert_into(file, &buf);
                    }
                }
                Ok(v)
            }
        }
    }

    /// Usable vectors of these files (failed ones left out): (file, vector).
    pub fn vectors_of(self, db: &Db, files: &[i64]) -> Vec<(i64, Vec<f32>)> {
        let dim = self.dim();
        let mut out = Vec::with_capacity(files.len());
        let sql = match self.table_model() {
            None => "SELECT vec FROM image_vector WHERE file = ?1".to_string(),
            Some(_) => "SELECT vec FROM image_vector_model WHERE file = ?1 AND model = ?2".to_string(),
        };
        let Ok(mut st) = db.conn.prepare_cached(&sql) else { return out };
        for &f in files {
            let b: Option<Vec<u8>> = match self.table_model() {
                None => st.query_row([f], |r| r.get(0)).ok(),
                Some(repo) => st.query_row(rusqlite::params![f, repo], |r| r.get(0)).ok(),
            };
            if let Some(b) = b.filter(|b| b.len() == dim * 4) {
                let v: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                if !is_failed(&v) {
                    out.push((f, v));
                }
            }
        }
        out
    }

    fn save(self, tx: &rusqlite::Connection, file: i64, v: &[f32]) -> Result<(), String> {
        // a broken computation is stored as the failed marker, which the health check ([`crate::search_health`]) sees
        let zero;
        let v = if is_failed(v) {
            zero = vec![0.0f32; v.len()];
            &zero
        } else {
            v
        };
        let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        let r = match self.table_model() {
            None => tx.execute(
                "INSERT INTO image_vector(file, model, source, vec) VALUES(?1, ?2, 'own', ?3) ON CONFLICT(file) DO UPDATE SET vec=excluded.vec, source='own'",
                rusqlite::params![file, CLIP_B32, blob],
            ),
            Some(repo) => tx.execute("INSERT OR REPLACE INTO image_vector_model(file, model, vec) VALUES(?1, ?2, ?3)", rusqlite::params![file, repo, blob]),
        };
        r.map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Is this the "failed" marker (preview could not be read when the vector was computed), or a vector the model
/// computed with NaN/infinite values (never usable for a ranking: it would turn every similarity into NaN)?
pub fn is_failed(v: &[f32]) -> bool {
    v.iter().any(|x| !x.is_finite()) || v.iter().all(|x| x.abs() <= 1e-6)
}

/// Files that get a vector: present, no videos.
pub const ELIGIBLE: &str = "d.status = 0 AND d.format <> 'VIDEO'";

/// Image vectors of a model: done and total (photos). `None` if the library cannot be read.
pub fn progress_of(db: &Db, m: VectorModel) -> Option<(i64, i64)> {
    let n = |sql: &str| db.conn.query_row(sql, [], |r| r.get::<_, i64>(0)).ok();
    let total = n(&format!("SELECT count(*) FROM file d WHERE {ELIGIBLE}"))?;
    let done = n(&format!("SELECT count(*) FROM file d WHERE {ELIGIBLE} AND {}", m.has_vector_sql()))?;
    Some((done, total))
}

/// Photos with a usable vector of the model and photos that should have one (failed markers do not count). `None`
/// if the library cannot be read.
pub fn coverage(db: &Db, m: VectorModel) -> Option<(i64, i64)> {
    let n = |sql: &str| db.conn.query_row(sql, [], |r| r.get::<_, i64>(0)).ok();
    let total = n(&format!("SELECT count(*) FROM file d WHERE {ELIGIBLE}"))?;
    let usable = n(&format!("SELECT count(*) FROM file d WHERE {ELIGIBLE} AND {}", m.has_vector_sql_of(true)))?;
    Some((usable, total))
}

/// Remove the failed markers of the model so the next round reads those photos again. Markers of photos in root
/// folders that are not reachable now stay (reading them would only set the marker again). Returns: markers removed
/// (`None`: no root folder is reachable, nothing was tried).
pub(crate) fn clear_failed(db: &Db, m: VectorModel) -> Option<usize> {
    let roots = crate::sidecar_import::reachable_roots(db).ok().filter(|r| !r.is_empty())?;
    let zero = m.dim() * 4;
    let files = format!("file IN (SELECT d.id FROM file d JOIN folder o ON o.id = d.folder WHERE o.root IN ({roots}))");
    let r = match m.table_model() {
        None => db.conn.execute(&format!("DELETE FROM image_vector WHERE vec = zeroblob({zero}) AND {files}"), []),
        Some(repo) => db.conn.execute(&format!("DELETE FROM image_vector_model WHERE model = ?1 AND vec = zeroblob({zero}) AND {files}"), [repo]),
    };
    Some(r.unwrap_or(0))
}

/// Share (0–1) of the eligible photos with a usable vector of the model (failed markers do not count); `None` if
/// the library cannot be read or has no photos.
pub fn usable_share(db: &Db, m: VectorModel) -> Option<f64> {
    let n = |sql: &str| db.conn.query_row(sql, [], |r| r.get::<_, i64>(0)).ok();
    let total = n(&format!("SELECT count(*) FROM file d WHERE {ELIGIBLE}"))?;
    let done = n(&format!("SELECT count(*) FROM file d WHERE {ELIGIBLE} AND {}", m.has_vector_sql_of(true)))?;
    (total > 0).then(|| done as f64 / total as f64)
}

/// Of these files, the ones still without a vector of the model (eligible ones only). A long list asks the library
/// once for all eligible files without a vector (40 000 photos and more); a short one looks each file up.
pub fn missing_among(db: &Db, m: VectorModel, files: &[i64]) -> Vec<i64> {
    if files.len() > 256 {
        let sql = format!("SELECT d.id FROM file d WHERE {ELIGIBLE} AND NOT {}", m.has_vector_sql());
        let open: Option<std::collections::HashSet<i64>> = db.conn.prepare(&sql).and_then(|mut st| st.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect())).ok();
        return open.map(|open| files.iter().copied().filter(|f| open.contains(f)).collect()).unwrap_or_default();
    }
    let sql = format!("SELECT d.id FROM file d WHERE d.id = ?1 AND {ELIGIBLE} AND NOT {}", m.has_vector_sql());
    let Ok(mut st) = db.conn.prepare_cached(&sql) else { return Vec::new() };
    files.iter().copied().filter(|f| st.exists([f]).unwrap_or(false)).collect()
}

/// One photo to read: file, path, format, size, mtime, orientation.
pub(crate) type Item = (i64, PathBuf, String, i64, i64, Option<i64>);

pub(crate) const ITEM_COLUMNS: &str = "d.id, s.path || o.path || d.name, d.format, coalesce(d.size, 0), coalesce(d.mtime, 0), d.orientation FROM file d JOIN folder o ON o.id=d.folder JOIN root_folder s ON s.id=o.root";

pub(crate) fn item(r: &rusqlite::Row) -> rusqlite::Result<Item> {
    Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
}

/// Next photos without a vector: from the whole library, or from `files` starting at `*pos` (moved past the files
/// looked at: a long list is walked once, not from its start for every batch).
fn next_batch(db: &Db, m: VectorModel, files: Option<&[i64]>, retry_failed: bool, max: usize, pos: &mut usize) -> Result<Vec<Item>, String> {
    let e = |e: rusqlite::Error| e.to_string();
    match files {
        None => {
            let sql = format!("SELECT {ITEM_COLUMNS} WHERE {ELIGIBLE} AND NOT {} LIMIT ?1", m.has_vector_sql());
            let mut st = db.conn.prepare_cached(&sql).map_err(e)?;
            let r = st.query_map([max as i64], item).map_err(e)?.flatten().collect();
            Ok(r)
        }
        Some(list) => {
            let sql = format!("SELECT {ITEM_COLUMNS} WHERE d.id = ?1 AND {ELIGIBLE} AND NOT {}", m.has_vector_sql_of(retry_failed));
            let mut st = db.conn.prepare_cached(&sql).map_err(e)?;
            let mut out = Vec::new();
            while *pos < list.len() && out.len() < max {
                if let Ok(x) = st.query_row([list[*pos]], item) {
                    out.push(x);
                }
                *pos += 1;
            }
            Ok(out)
        }
    }
}

/// The unedited preview of a photo, upright (a rotation from the library included): from the preview cache when
/// it is there and `use_cache`, else read from the file (512 px). Returns the image and whether it came from the
/// cache.
pub(crate) fn preview_cache_first(it: &Item, use_cache: bool) -> (Option<image::RgbImage>, bool) {
    let (file, p, f, size, mtime, orient) = it;
    let key = crate::preview::cache_key(&p.to_string_lossy(), *size, *mtime);
    if let Some(hit) = use_cache.then(|| crate::search_model::cached_preview(*file, key)).flatten() {
        return (Some(hit), true);
    }
    (crate::preview::load_upright(p, f, 512, *orient).ok().map(|x| x.0), false)
}

/// A loaded image encoder.
pub(crate) enum Encoder {
    Clip(crate::semantic::ImageEncoder),
    Siglip(crate::siglip::ImageTower),
}

impl Encoder {
    pub(crate) fn load(m: VectorModel) -> Result<Encoder, String> {
        let dir = m.folder().ok_or("Bildmodell fehlt")?;
        Ok(match m {
            VectorModel::ClipB32 => Encoder::Clip(crate::semantic::ImageEncoder::load(&dir)?),
            VectorModel::ClipL14 => Encoder::Clip(crate::semantic::ImageEncoder::load_file(&dir.join(crate::module::CLIP_L14_IMAGE), crate::semantic::VIT_L14)?),
            VectorModel::Siglip(_) => Encoder::Siglip(crate::siglip::ImageTower::load(&dir)?),
        })
    }

    pub(crate) fn embed(&self, imgs: &[&image::RgbImage]) -> Vec<Vec<f32>> {
        match self {
            Encoder::Clip(e) => imgs.iter().map(|i| e.embed(i)).collect(),
            Encoder::Siglip(t) => t.embed(imgs),
        }
    }
}

/// The picture a vector of the model is made from (as [`run`] reads it): `None` if it cannot be read.
pub(crate) fn picture_for(m: VectorModel, it: &Item) -> Option<image::RgbImage> {
    match m.input() {
        Input::File => crate::preview::load(&it.1, &it.2, 512).ok().map(|x| x.0),
        Input::CacheFirst => preview_cache_first(it, true).0,
    }
}

/// Remove all vectors of the model (derived data; the background rounds read the photos in again), in small blocks
/// so a write of the user is never held back. Returns: vectors removed.
pub(crate) fn clear_all(db: &Db, m: VectorModel) -> usize {
    let (table, cond) = match m.table_model() {
        None => ("image_vector", "1=1".to_string()),
        Some(repo) => ("image_vector_model", format!("model = '{}'", repo.replace('\'', "''"))),
    };
    let mut total = 0;
    loop {
        let n = db.conn.execute(&format!("DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} WHERE {cond} LIMIT 2000)"), []).unwrap_or(0);
        if n == 0 {
            break;
        }
        total += n;
        std::thread::sleep(Duration::from_millis(20));
    }
    total
}

static RESET_DONE: AtomicBool = AtomicBool::new(false);
/// A reset is running (one at a time; a second request is a no-op).
static RESETTING: AtomicBool = AtomicBool::new(false);

/// Is a reset of the vectors running?
pub fn resetting() -> bool {
    RESETTING.load(Ordering::Relaxed)
}

/// The app asks once after a reset whether it has to drop its loaded search state and start the vector round.
pub fn take_reset() -> bool {
    RESET_DONE.swap(false, Ordering::SeqCst)
}

/// User request: remove all derived image vectors of the model (also the failed markers) and the self-test's
/// rebuild counters, wake the background round that computes them anew. Photos and description vectors stay.
/// Removal is done in small blocks ([`clear_all`]); call it from a background thread. Returns: vectors removed
/// (`None`: a reset was already running).
pub fn reset(db: &Db, m: VectorModel) -> Option<usize> {
    if RESETTING.swap(true, Ordering::SeqCst) {
        return None;
    }
    // also when the removal panics: the mark must not stay set (the button would stay locked until the next start)
    struct Running;
    impl Drop for Running {
        fn drop(&mut self) {
            RESETTING.store(false, Ordering::SeqCst);
        }
    }
    let running = Running;
    let n = clear_all(db, m);
    crate::search_selftest::reset_rebuilds(db, m);
    eprintln!("vectors {}: reset by the user, {n} vectors removed, they are computed again", m.key());
    RESET_DONE.store(true, Ordering::SeqCst);
    drop(running);
    // the user asked: no waiting behind previews or other chores (only their own pause stops it). The wish is lifted by
    // `upkeep::done`, which only the CLIP round reports: the SigLIP round runs on its own and would leave it standing
    // (the next scoring round would then run without its turn rules until it reports itself).
    if !matches!(m, VectorModel::Siglip(_)) {
        crate::upkeep::request_now(crate::upkeep::Chore::Vectors);
    }
    Some(n)
}

/// How a run behaves.
pub struct Run<'a> {
    /// only these files (foreground); `None`: the whole library (background)
    pub files: Option<&'a [i64]>,
    pub cancel: &'a AtomicBool,
    /// background: wait for the turn of [`crate::upkeep::Chore::Vectors`] and skip drives an import writes to
    pub background: bool,
    /// pause after every batch `throttle` times as long as it computed (0 = full speed)
    pub throttle: f64,
    /// called after every saved batch: vectors computed in this run so far
    pub report: &'a dyn Fn(i64),
    /// foreground list only: read files with a failed marker once more (the user asked for this photo)
    pub retry_failed: bool,
    /// part of the aesthetic scoring on this lane: obeys its pause mark and says when it waits for its turn
    /// ([`crate::aesthetic::status`]); `None`: search vectors
    pub scoring: Option<crate::aesthetic::status::Lane>,
}

impl<'a> Run<'a> {
    /// Foreground run for a list of files: no waiting, no throttle.
    pub fn files(files: &'a [i64], cancel: &'a AtomicBool, report: &'a dyn Fn(i64)) -> Run<'a> {
        Run { files: Some(files), cancel, background: false, throttle: 0.0, report, retry_failed: false, scoring: None }
    }
}

/// What a run did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// vectors written (failed ones included)
    pub computed: i64,
    /// nothing left to do (`false`: cancelled, or photos on an import target wait for a later round)
    pub complete: bool,
}

/// Compute the missing vectors of `m`. The model is loaded only when there is work.
pub fn run(db: &Db, m: VectorModel, opt: &Run) -> Result<Outcome, String> {
    let batch = match m {
        VectorModel::ClipB32 => 32,
        VectorModel::Siglip(_) | VectorModel::ClipL14 => 16,
    };
    let use_cache = std::env::var_os("GRAINEO_REINDEX_NO_CACHE").is_none();
    let mut enc: Option<Encoder> = None;
    let mut out = Outcome::default();
    let (mut from_cache, mut from_file) = (0usize, 0usize);
    // a retried file that fails again keeps its marker: try each one only once in this run
    let mut retried: Vec<i64> = Vec::new();
    let mut pos = 0;
    loop {
        if opt.cancel.load(Ordering::Relaxed) {
            return Ok(out);
        }
        // the pause of the aesthetic scoring (between two batches; nothing is lost)
        if opt.scoring.is_some() && !crate::aesthetic::status::hold(opt.cancel) {
            return Ok(out);
        }
        let mut _piece = None;
        if opt.background {
            // its turn in the upkeep, and never beside a foreground run of "Beste Fotos"
            loop {
                if !crate::aesthetic::job::foreground_running() {
                    _piece = crate::upkeep::piece(crate::upkeep::Chore::Vectors).ok();
                    if _piece.is_some() {
                        break;
                    }
                }
                if let Some(l) = opt.scoring {
                    crate::aesthetic::status::set_waiting(l, true);
                }
                // paused alone: the round ends, the thread has other chores (resuming starts a new round)
                if opt.cancel.load(Ordering::Relaxed) || crate::upkeep::chore_paused(crate::upkeep::Chore::Vectors) {
                    return Ok(out);
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            if let Some(l) = opt.scoring {
                crate::aesthetic::status::set_waiting(l, false);
            }
        }
        let mut list = next_batch(db, m, opt.files, opt.retry_failed, batch + retried.len(), &mut pos)?;
        list.retain(|x| !retried.contains(&x.0));
        list.truncate(batch);
        if opt.retry_failed {
            retried.extend(list.iter().map(|x| x.0));
        }
        let all = list.len();
        // never read from the drive an import copies to (E8): those photos come again in a later round
        let list: Vec<Item> = if opt.background { list.into_iter().filter(|x| !crate::upkeep::on_import_target(&x.1)).collect() } else { list };
        if list.is_empty() {
            if all > 0 {
                eprintln!("vectors {}: waiting for the import (photos on its target drive)", m.key());
                return Ok(out);
            }
            break;
        }
        if enc.is_none() {
            enc = Some(Encoder::load(m)?);
        }
        let encoder = enc.as_ref().expect("loaded above");
        for chunk in list.chunks(4) {
            if opt.cancel.load(Ordering::Relaxed) {
                return Ok(out);
            }
            let t = Instant::now();
            let imgs: Vec<Option<image::RgbImage>> = chunk
                .iter()
                .map(|(file, p, f, size, mtime, orient)| match m.input() {
                    Input::File => crate::preview::load(p, f, 512).ok().map(|x| x.0),
                    Input::CacheFirst => {
                        let (img, cached) = preview_cache_first(&(*file, p.clone(), f.clone(), *size, *mtime, *orient), use_cache);
                        if cached {
                            from_cache += 1;
                        } else {
                            from_file += 1;
                        }
                        img
                    }
                })
                .collect();
            let ok: Vec<&image::RgbImage> = imgs.iter().flatten().collect();
            let mut vecs = encoder.embed(&ok).into_iter();
            let dim = m.dim();
            if vecs.len() != ok.len() {
                eprintln!("vectors {}: the model returned {} vectors for {} photos", m.key(), vecs.len(), ok.len());
            }
            let saved: Vec<(i64, Vec<f32>)> = chunk
                .iter()
                .zip(&imgs)
                // an entry even on error (the "failed" marker), so the file isn't tried again and again
                .map(|((file, ..), img)| (*file, if img.is_some() { vecs.next().unwrap_or_else(|| vec![0.0; dim]) } else { vec![0.0; dim] }))
                .collect();
            db.write_block(|tx, _| -> Result<(), String> {
                for (file, v) in &saved {
                    m.save(tx, *file, v)?;
                }
                Ok(())
            })?;
            crate::aesthetic::vectors_saved(db, m, &saved);
            out.computed += saved.len() as i64;
            (opt.report)(out.computed);
            if opt.throttle > 0.0 {
                std::thread::sleep(t.elapsed().mul_f64(opt.throttle));
            }
        }
    }
    if from_cache + from_file > 0 {
        eprintln!("vectors {}: {from_cache} photos from the preview cache, {from_file} from their files", m.key());
    }
    out.complete = true;
    Ok(out)
}

/// The quiet background round of the CLIP ViT-B/32 vectors (module `image-encoder`): the whole library, in the
/// turn of [`crate::upkeep::Chore::Vectors`], 20 ms pause per photo as before. Returns: vectors computed.
pub fn background_clip(db: &Db) -> i64 {
    static NEVER: AtomicBool = AtomicBool::new(false);
    // the open work of the chore (the activity list names it with its number, also while paused)
    let missing = || progress_of(db, VectorModel::ClipB32).map_or(0, |(d, t)| (t - d).max(0) as usize);
    let Some(_piece) = crate::upkeep::turn_of(crate::upkeep::Chore::Vectors) else { return 0 };
    let n = if VectorModel::ClipB32.folder().is_some() {
        // mostly failed markers: read those photos again (once per run)
        crate::search_health::heal_failed_once(db, VectorModel::ClipB32);
        let open = missing();
        crate::upkeep::report_open(crate::upkeep::Chore::Vectors, open);
        let report = |n: i64| crate::upkeep::report_open(crate::upkeep::Chore::Vectors, open.saturating_sub(n.max(0) as usize));
        // ~20 ms pause per photo of ~40 ms work: half of the time computes
        let n = run(db, VectorModel::ClipB32, &Run { files: None, cancel: &NEVER, background: true, throttle: 0.5, report: &report, retry_failed: false, scoring: None }).map(|o| o.computed).unwrap_or_else(|e| {
            eprintln!("vectors {CLIP_B32}: {e}");
            0
        });
        // photos left for a later round (on an import target) stay counted
        crate::upkeep::report_open(crate::upkeep::Chore::Vectors, if open > 0 { missing() } else { 0 });
        n
    } else {
        0
    };
    crate::upkeep::done(crate::upkeep::Chore::Vectors);
    n
}

/// The quiet background round of the CLIP ViT-L/14 vectors (module `clip-l14`), only while the aesthetic scorer
/// improved-aesthetic is chosen and the library is scored in the background ([`crate::aesthetic::wants_l14`]): the
/// whole library, in the turn of the vector chore, computing at most a third of the time on the quiet linalg pool
/// (L/14 costs about 0.26 s per photo on the CPU). The encoder is dropped after the round. Returns: vectors computed.
pub fn background_l14(db: &Db) -> i64 {
    static NEVER: AtomicBool = AtomicBool::new(false);
    if !crate::aesthetic::wants_l14(db) {
        return 0;
    }
    use crate::aesthetic::status::{self, Doing, Lane};
    let (done, total) = progress_of(db, VectorModel::ClipL14).map_or((0, 0), |(d, t)| (d.max(0) as usize, t.max(0) as usize));
    // the activity list names this round only while there is something to read in
    let _work = (done < total).then(|| status::begin(Lane::Background, crate::aesthetic::ScorerKind::Improved, Doing::Reading, done, total));
    let report = |n: i64| status::progress(Lane::Background, crate::aesthetic::job::Progress { done: done + n as usize, total: total.max(done + n as usize) });
    let opt = Run { files: None, cancel: &NEVER, background: true, throttle: 2.0, report: &report, retry_failed: false, scoring: Some(Lane::Background) };
    let n = crate::linalg::with_quiet(|| run(db, VectorModel::ClipL14, &opt)).map(|o| o.computed).unwrap_or_else(|e| {
        eprintln!("vectors {}: {e}", VectorModel::ClipL14.key());
        0
    });
    crate::upkeep::done(crate::upkeep::Chore::Vectors);
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_marker() {
        assert!(is_failed(&[0.0; 8]));
        assert!(!is_failed(&[0.0, 0.1, 0.0]));
    }

    #[test]
    fn keys_and_dims() {
        assert_eq!(VectorModel::ClipB32.key(), CLIP_B32);
        assert_eq!(VectorModel::ClipB32.dim(), 512);
        assert_eq!(VectorModel::Siglip(&crate::module::SIGLIP_BASE).dim(), 768);
        assert_eq!(VectorModel::Siglip(&crate::module::SIGLIP_LARGE).dim(), 1024);
        assert_eq!(VectorModel::of_stage(crate::search_model::Stage::Multilingual), VectorModel::ClipB32);
        assert_eq!((VectorModel::ClipL14.key(), VectorModel::ClipL14.dim()), ("openai/clip-vit-large-patch14", 768));
        assert_eq!(VectorModel::ClipL14.table_model(), Some("openai/clip-vit-large-patch14"));
        assert_eq!(VectorModel::ClipB32.table_model(), None);
    }
}
