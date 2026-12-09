//! Scoring on pixels (TOPIQ-IAA): the unedited preview of each photo goes through the scorer's network. The one
//! way for a list of files ("Beste Fotos", [`super::job::run`]) and for the quiet background ([`background`]).
//!
//! - Previews come from the preview cache when there, else from the file (as the image vectors,
//!   [`crate::image_vectors::preview_cache_first`]).
//! - Background: only while TOPIQ is the chosen scorer and the library is scored in the background; in the turn of
//!   the vector chore, never beside a foreground run, never from the drive an import copies to, on the quiet linalg
//!   pool and computing at most a third of the time. The network (about 0.5 GB) is loaded only when there is work and
//!   dropped after the round.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::job::Progress;
use super::{store, AestheticScorer, ScorerKind};
use crate::db::Db;
use crate::image_vectors::{self, Item, ELIGIBLE, ITEM_COLUMNS};

/// Time per photo on the CPU (ms; network only, measured with graineo's implementation on an M-series Mac: 690 ms
/// with Accelerate; the portable backend on the same Mac's efficiency cores 8–23 s, a desktop x86 with AVX2 several
/// times faster, so a rough middle elsewhere).
#[cfg(target_os = "macos")]
pub const MS_PER_PHOTO: u32 = 800;
#[cfg(not(target_os = "macos"))]
pub const MS_PER_PHOTO: u32 = 5000;

/// Photos whose preview could not be read in this session (tried once per session, not again and again).
static FAILED: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

fn failed(file: i64) -> bool {
    FAILED.lock().map(|f| f.as_ref().is_some_and(|s| s.contains(&file))).unwrap_or(false)
}

fn mark_failed(file: i64) {
    if let Ok(mut f) = FAILED.lock() {
        f.get_or_insert_with(HashSet::new).insert(file);
    }
}

/// How a run behaves.
pub(crate) struct Run<'a> {
    pub cancel: &'a AtomicBool,
    pub report: &'a dyn Fn(Progress),
    /// wait for the turn of the vector chore, skip drives an import writes to
    pub background: bool,
    /// pause after every photo `throttle` times as long as it computed (0 = full speed)
    pub throttle: f64,
}

/// Score these files (those without a current value), in this order. Returns: values written.
pub(crate) fn score_files(db: &Db, s: &dyn AestheticScorer, files: &[i64], opt: &Run) -> Result<usize, String> {
    let todo: Vec<i64> = store::missing_among(db, &s.id(), &s.version(), files).into_iter().filter(|f| !failed(*f)).collect();
    let total = todo.len();
    if total == 0 {
        return Ok(0);
    }
    (opt.report)(Progress { done: 0, total });
    let sql = format!("SELECT {ITEM_COLUMNS} WHERE d.id = ?1 AND {ELIGIBLE}");
    let mut done = 0;
    let mut written = 0;
    for f in todo {
        if opt.cancel.load(Ordering::Relaxed) {
            break;
        }
        if opt.background {
            while crate::upkeep::may_run(crate::upkeep::Chore::Vectors).is_err() || super::job::foreground_running() {
                if opt.cancel.load(Ordering::Relaxed) {
                    return Ok(written);
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        let item: Option<Item> = db.conn.prepare_cached(&sql).ok().and_then(|mut st| st.query_row([f], image_vectors::item).ok());
        done += 1;
        let Some(item) = item else { continue };
        if opt.background && crate::upkeep::on_import_target(&item.1) {
            continue;
        }
        let t = Instant::now();
        let (img, _) = image_vectors::preview_cache_first(&item, true);
        let Some(img) = img else {
            mark_failed(f);
            (opt.report)(Progress { done, total });
            continue;
        };
        let raw = s.score_pixels(&[&img]);
        store::save(db, &s.id(), &s.version(), &s.source(), &[(f, raw.first().copied().unwrap_or(f32::NAN))])?;
        written += 1;
        super::poke();
        (opt.report)(Progress { done, total });
        if opt.throttle > 0.0 {
            std::thread::sleep(t.elapsed().mul_f64(opt.throttle));
        }
    }
    Ok(written)
}

/// Should the quiet background score on pixels now? Only while TOPIQ is chosen, the library is scored in the
/// background and the module is usable.
pub fn wanted(db: &Db) -> bool {
    super::background() && super::chosen(db) == ScorerKind::Topiq && crate::module::usable(&crate::module::TOPIQ_IAA)
}

/// Files of the library without a current TOPIQ value (eligible ones only).
fn unscored(db: &Db, id: &str, version: &str) -> Vec<i64> {
    let sql = format!("SELECT d.id FROM file d WHERE {ELIGIBLE} AND d.id NOT IN (SELECT file FROM aesthetic_score WHERE scorer = ?1 AND version = ?2) ORDER BY d.id DESC");
    match db.conn.prepare(&sql) {
        Ok(mut st) => st.query_map([id, version], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// The quiet background round of the pixel scorer (see the module text). Returns: values written.
pub fn background(db: &Db) -> usize {
    static NEVER: AtomicBool = AtomicBool::new(false);
    if !wanted(db) {
        return 0;
    }
    let todo: Vec<i64> = unscored(db, super::topiq::ID, super::topiq::VERSION).into_iter().filter(|f| !failed(*f)).collect();
    if todo.is_empty() {
        return 0;
    }
    let Ok(s) = super::scorer(db, ScorerKind::Topiq) else { return 0 };
    let opt = Run { cancel: &NEVER, report: &|_| {}, background: true, throttle: 2.0 };
    let n = crate::linalg::with_quiet(|| score_files(db, s.as_ref(), &todo, &opt)).unwrap_or_else(|e| {
        eprintln!("aesthetic {}: {e}", s.id());
        0
    });
    crate::upkeep::done(crate::upkeep::Chore::Vectors);
    n
}

/// Photos of the library with a current TOPIQ value, and all eligible photos (settings: how far the background is).
pub fn progress(db: &Db) -> Option<(i64, i64)> {
    let total: i64 = db.conn.query_row(&format!("SELECT count(*) FROM file d WHERE {ELIGIBLE}"), [], |r| r.get(0)).ok()?;
    let done: i64 = db
        .conn
        .query_row(
            &format!("SELECT count(*) FROM file d WHERE {ELIGIBLE} AND d.id IN (SELECT file FROM aesthetic_score WHERE scorer = ?1 AND version = ?2)"),
            [super::topiq::ID, super::topiq::VERSION],
            |r| r.get(0),
        )
        .ok()?;
    Some((done, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aesthetic::ScorerInput;

    /// Scores the mean brightness of the preview.
    struct Bright;
    impl AestheticScorer for Bright {
        fn id(&self) -> String {
            "test-bright".into()
        }
        fn version(&self) -> String {
            "1".into()
        }
        fn input(&self) -> ScorerInput {
            ScorerInput::Pixels { side: 64 }
        }
        fn score_pixels(&self, img: &[&image::RgbImage]) -> Vec<f32> {
            img.iter().map(|i| i.pixels().map(|p| p.0[0] as f32).sum::<f32>() / (i.width() * i.height()) as f32).collect()
        }
    }

    #[test]
    fn scores_previews_once_and_skips_unreadable() {
        let dir = std::env::temp_dir().join(format!("graineo-aesth-pixels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(40, 30, image::Rgb([200, 10, 10])).save(dir.join("a.png")).unwrap();
        image::RgbImage::from_pixel(40, 30, image::Rgb([50, 10, 10])).save(dir.join("b.png")).unwrap();
        std::fs::write(dir.join("c.png"), b"not an image").unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn
            .execute(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, ?1, 'x', 'own')",
                [format!("{}/", dir.display())],
            )
            .unwrap();
        db.conn.execute_batch("INSERT INTO folder(id, root, path) VALUES(1, 1, ''); INSERT INTO file(id, folder, name, format, status) VALUES(10, 1, 'a.png', 'PNG', 0), (11, 1, 'b.png', 'PNG', 0), (12, 1, 'c.png', 'PNG', 0);").unwrap();
        let never = AtomicBool::new(false);
        let seen = Mutex::new(Vec::new());
        let report = |p: Progress| seen.lock().unwrap().push((p.done, p.total));
        let opt = Run { cancel: &never, report: &report, background: false, throttle: 0.0 };
        assert_eq!(score_files(&db, &Bright, &[10, 11, 12], &opt).unwrap(), 2);
        let r = store::Ranks::load(&db, "test-bright");
        assert_eq!((r.raw(10), r.raw(11), r.raw(12)), (Some(200.0), Some(50.0), None));
        assert_eq!(seen.lock().unwrap().last(), Some(&(3, 3)));
        // a second run has nothing to do (the unreadable one is not tried again in this session)
        assert_eq!(score_files(&db, &Bright, &[10, 11, 12], &opt).unwrap(), 0);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
