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
use std::time::Duration;

use super::job::Progress;
use super::status::{self, Doing, Lane};
use super::{store, AestheticScorer, ScorerKind};
use crate::db::Db;
use crate::image_vectors::{self, Item, ELIGIBLE, ITEM_COLUMNS};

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

/// Score these files (those without a current value), in this order. Returns: values written. The foreground computes
/// several photos at once ([`super::parallel::plan`]); the background one at a time.
pub(crate) fn score_files(db: &Db, s: &dyn AestheticScorer, files: &[i64], opt: &Run) -> Result<usize, String> {
    let plan = if opt.background { super::parallel::QUIET } else { super::parallel::plan(s.on_card()) };
    score_with_plan(db, s, files, opt, plan)
}

/// [`score_files`] with the plan given (tests).
pub(crate) fn score_with_plan(db: &Db, s: &dyn AestheticScorer, files: &[i64], opt: &Run, plan: super::parallel::Plan) -> Result<usize, String> {
    let todo: Vec<i64> = store::missing_among(db, &s.id(), &s.version(), files).into_iter().filter(|f| !failed(*f)).collect();
    let total = todo.len();
    if total == 0 {
        return Ok(0);
    }
    (opt.report)(Progress { done: 0, total });
    if plan.photos > 1 {
        eprintln!("aesthetic {}: {} photos at once, {} threads each{}", s.id(), plan.photos, plan.threads, if s.on_card() { " (graphics card)" } else { "" });
    }
    let sql = format!("SELECT {ITEM_COLUMNS} WHERE d.id = ?1 AND {ELIGIBLE}");
    let started = sysdirs::clock::Instant::now();
    // reads the preview and scores it (on a worker of the plan, or here)
    let compute = |item: &Item| -> Option<f32> {
        let (img, _) = image_vectors::preview_cache_first(item, true);
        let img = img?;
        let raw = if plan.threads > 0 { crate::linalg::with_threads(plan.threads, || s.score_pixels(&[&img])) } else { s.score_pixels(&[&img]) };
        Some(raw.first().copied().unwrap_or(f32::NAN))
    };
    let mut done = 0;
    let mut written = 0;
    let lane = if opt.background { Lane::Background } else { Lane::Foreground };
    sysdirs::thread::scope(|scope| -> Result<(), String> {
        let mut workers = super::parallel::Workers::start(scope, plan, &compute);
        // a finished photo: store its value (or remember that its preview cannot be read)
        let finished = |d: super::parallel::Done, done: &mut usize, written: &mut usize| -> Result<(), String> {
            *done += 1;
            match d.value {
                Some(v) => {
                    store::save(db, &s.id(), &s.version(), &s.source(), &[(d.file, v)])?;
                    *written += 1;
                    super::poke();
                }
                None => mark_failed(d.file),
            }
            (opt.report)(Progress { done: *done, total });
            if opt.throttle > 0.0 {
                std::thread::sleep(d.took.mul_f64(opt.throttle));
            }
            Ok(())
        };
        for f in todo {
            // store what is finished before a pause can begin
            for d in workers.ready() {
                finished(d, &mut done, &mut written)?;
            }
            // cancelled, or paused (waits here before handing in the next photo; the photos in progress finish and
            // are stored, nothing is lost)
            if !status::hold(opt.cancel) {
                break;
            }
            if opt.background {
                while crate::upkeep::may_run(crate::upkeep::Chore::Scores).is_err() || super::job::foreground_running() {
                    status::set_waiting(lane, true);
                    if opt.cancel.load(Ordering::Relaxed) || crate::upkeep::chore_paused(crate::upkeep::Chore::Scores) {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
                status::set_waiting(lane, false);
            }
            let item: Option<Item> = db.conn.prepare_cached(&sql).ok().and_then(|mut st| st.query_row([f], image_vectors::item).ok());
            let skip = match &item {
                None => true,
                Some(it) => opt.background && crate::upkeep::on_import_target(&it.1),
            };
            match item {
                Some(item) if !skip => {
                    for d in workers.put(f, item) {
                        finished(d, &mut done, &mut written)?;
                    }
                }
                _ => {
                    done += 1;
                    (opt.report)(Progress { done, total });
                }
            }
        }
        // the photos still in progress (also after cancelling: what was computed is kept)
        for d in workers.finish() {
            finished(d, &mut done, &mut written)?;
        }
        Ok(())
    })?;
    if !opt.background {
        super::parallel::learn_speed(s.on_card(), plan, written, started.elapsed());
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
    let _work = status::begin(Lane::Background, ScorerKind::Topiq, Doing::Scoring, 0, todo.len());
    let opt = Run { cancel: &NEVER, report: &|p| status::progress(Lane::Background, p), background: true, throttle: 2.0 };
    let Some(_piece) = crate::upkeep::turn_of(crate::upkeep::Chore::Scores) else { return 0 };
    let n = crate::linalg::with_quiet(|| score_files(db, s.as_ref(), &todo, &opt)).unwrap_or_else(|e| {
        eprintln!("aesthetic {}: {e}", s.id());
        0
    });
    crate::upkeep::done(crate::upkeep::Chore::Scores);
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
        assert_eq!(score_with_plan(&db, &Bright, &[10, 11, 12], &opt, super::super::parallel::QUIET).unwrap(), 2);
        let r = store::Ranks::load(&db, "test-bright");
        assert_eq!((r.raw(10), r.raw(11), r.raw(12)), (Some(200.0), Some(50.0), None));
        assert_eq!(seen.lock().unwrap().last(), Some(&(3, 3)));
        // a second run has nothing to do (the unreadable one is not tried again in this session)
        assert_eq!(score_files(&db, &Bright, &[10, 11, 12], &opt).unwrap(), 0);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_photos_at_once_store_the_same_values() {
        let dir = std::env::temp_dir().join(format!("graineo-aesth-parallel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rows = Vec::new();
        for i in 0..14u8 {
            let name = format!("p{i}.png");
            if i == 5 {
                std::fs::write(dir.join(&name), b"not an image").unwrap();
            } else {
                image::RgbImage::from_pixel(32, 24, image::Rgb([i * 15, 0, 0])).save(dir.join(&name)).unwrap();
            }
            rows.push(format!("({}, 1, '{name}', 'PNG', 0)", 100 + i as i64));
        }
        let run = |plan: crate::aesthetic::parallel::Plan, sub: &str| {
            let db = Db::open(&dir.join(format!("{sub}.sqlite"))).unwrap();
            db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, ?1, 'x', 'own')", [format!("{}/", dir.display())]).unwrap();
            db.conn.execute_batch(&format!("INSERT INTO folder(id, root, path) VALUES(1, 1, ''); INSERT INTO file(id, folder, name, format, status) VALUES {};", rows.join(", "))).unwrap();
            let never = AtomicBool::new(false);
            let opt = Run { cancel: &never, report: &|_| {}, background: false, throttle: 0.0 };
            let files: Vec<i64> = (100..114).collect();
            // (the unreadable one is remembered for the session: the second run does not try it again)
            assert_eq!(score_with_plan(&db, &Bright, &files, &opt, plan).unwrap(), 13);
            let r = store::Ranks::load(&db, "test-bright");
            files.iter().map(|f| r.raw(*f)).collect::<Vec<_>>()
        };
        let serial = run(super::super::parallel::QUIET, "serial");
        let parallel = run(super::super::parallel::Plan { photos: 4, threads: 1 }, "parallel");
        assert_eq!(serial, parallel);
        assert_eq!(serial[5], None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
