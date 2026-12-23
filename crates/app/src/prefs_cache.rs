//! The cache limit at work (setting `previewCacheLimitGB`, default automatic: `library::cache_limit::auto_gb`): quiet
//! automatic trimming and "Jetzt bereinigen …". The rules (what is trimmed, what never, the guard around the cache
//! folder) live in `library::cache_limit`; the overview and the choice are in `prefs_storage.rs`.
//!
//! Only two ways remove anything: the limit (automatic, in the background, only when `jobs::idle()`, QoS background,
//! one thread) and the button "Jetzt bereinigen …" after a confirmation.
use super::*;
use library::cache_limit as limit;
use library::preview;
use std::sync::atomic::AtomicU64;
use std::time::Duration;
use sysdirs::clock::Instant;

/// Running trim: (by hand, start)
static RUNNING: Mutex<Option<(bool, Instant)>> = Mutex::new(None);
static FREED: AtomicU64 = AtomicU64::new(0);
static PLANNED: AtomicU64 = AtomicU64::new(0);
/// Result of the last run by hand (text for the settings)
static LAST: Mutex<String> = Mutex::new(String::new());
static STARTED: std::sync::Once = std::sync::Once::new();

/// Where the Sigma bases lie. Test runs (`GRAINEO_DATA_DIR`) get `<DATA>/cache/spp` (sysdirs), never the real cache.
fn bases_folder() -> Option<std::path::PathBuf> {
    develop::diskcache::dir()
}

fn roots(cache: &preview::Cache) -> limit::Roots {
    let spp = bases_folder();
    let merged = rawdev::merged::cache_dir();
    let folder = cache.folder();
    let mut v: Vec<&std::path::Path> = vec![&folder, &merged];
    if let Some(s) = &spp {
        v.push(s);
    }
    limit::Roots::new(&v)
}

/// All candidates for trimming (stored bases, previews of photos on this Mac).
fn candidates(cache: &preview::Cache) -> Vec<limit::Item> {
    let mut v = bases_folder().map(|d| limit::scan_bases(&d, "sppc", sysdirs::clock::now())).unwrap_or_default();
    v.extend(merged_items(sysdirs::clock::now()));
    v.extend(limit::scan_bases(&preview::last_view_folder(), "jpg", sysdirs::clock::now()).into_iter().filter(|i| !crate::developed_cache::is_active_path(&i.path)));
    v.extend(limit::preview_items(&cache.inventory(), cache.protection_known(), &|k| cache.is_protected(k), &|k, l| cache.path(k, l)));
    v
}

/// Computed merges (HDR) that can be made again from their sources, as bases (oldest first, young ones left out).
fn merged_items(now: sysdirs::clock::SystemTime) -> Vec<limit::Item> {
    rawdev::merged::trimmable()
        .into_iter()
        .filter(|(_, _, t)| now.duration_since(*t).is_ok_and(|d| d.as_secs() >= limit::KEEP_YOUNG_SECS))
        .map(|(path, bytes, t)| limit::Item { path, bytes, age: t.duration_since(sysdirs::clock::UNIX_EPOCH).map_or(0, |d| d.as_secs()), kind: limit::Kind::Base })
        .collect()
}

/// What trimming would remove now: (automatic, by hand, the target is reached by hand). Runs in a background thread.
pub(super) fn plans(cache: &preview::Cache, usage: &library::storage_usage::Usage) -> (u64, u64, bool) {
    let Some(l) = limit::limit_bytes() else { return (0, 0, true) };
    let c = candidates(cache);
    let a = limit::plan(c.clone(), usage.limited(), l, 100);
    let h = limit::plan(c, usage.limited(), l, limit::TARGET_PERCENT);
    (a.bytes, h.bytes, h.reaches_target)
}

/// Trim as the limit says; `manual`: after the confirmation (goes down to 90 % even when the limit is not exceeded
/// yet, does not wait for an idle Mac). Does nothing without a limit.
fn run(cache: Arc<preview::Cache>, manual: bool) {
    if RUNNING.lock().unwrap().is_some() {
        return;
    }
    let Some(l) = limit::limit_bytes() else { return };
    *RUNNING.lock().unwrap() = Some((manual, Instant::now()));
    FREED.store(0, Ordering::Relaxed);
    PLANNED.store(0, Ordering::Relaxed);
    sysdirs::thread::background("prefs", move || {
        pools::platform::background_priority();
        let usage = library::storage_usage::count(&super::storage_ui::places(), Some(&cache));
        let plan = limit::plan(candidates(&cache), usage.limited(), l, if manual { limit::TARGET_PERCENT } else { 100 });
        PLANNED.store(plan.bytes, Ordering::Relaxed);
        let roots = roots(&cache);
        let remove = |it: &limit::Item| match it.kind {
            limit::Kind::Base => !crate::developed_cache::is_active_path(&it.path) && sysdirs::vfs::remove_file(&it.path).is_ok(),
            limit::Kind::Preview { key, level } => {
                cache.remove(key, level);
                true
            }
        };
        let idle = || manual || pools::foreground::idle();
        let mut o = limit::execute(&roots, &plan, &remove, &idle, &|b| FREED.store(b, Ordering::Relaxed));
        // the store by image ID: what it may take is the limit minus the other limited kinds. The small previews and the
        // slideshow renders (offline entries) of reachable photos on this Mac count; the offline copies of photos on other
        // drives (their own limit) and everything of unreachable photos are never touched here. Camera previews go first, then small developments, then slideshow renders of photos on this Mac.
        {
            let store = cache.store();
            // what of the store counts towards the limit: small previews and slideshow renders of reachable photos
            let small = store.counted_bytes();
            let budget = l.saturating_sub(usage.limited().saturating_sub(small).saturating_sub(o.bytes));
            if small > budget || manual {
                let target = if manual { budget / 100 * limit::TARGET_PERCENT } else { budget };
                let t = store.trim(target, preview::offline_limit_bytes(), &idle);
                o.removed += t.files;
                o.bytes += t.bytes;
            }
        }
        engine::log(&format!("Preview cache cleaned ({}): {} files, {} bytes, {} refused{}", if manual { "by hand" } else { "automatic" }, o.removed, o.bytes, o.refused, if o.stopped { ", interrupted" } else { "" }));
        if manual {
            *LAST.lock().unwrap() = crate::trf!("Zuletzt entfernt: {a} ({n} Dateien)", a = gb(o.bytes), n = thousands(o.removed as i64));
        }
        *RUNNING.lock().unwrap() = None;
        super::storage_ui::recount();
    });
}

/// Called once by the library view: the automatic trimming (first check 90 s after the start, then every 10 min).
/// Test runs: `GRAINEO_CACHE_LIMIT_SECS=<s>` sets the first delay and the interval.
pub(super) fn start(cache: Arc<preview::Cache>) {
    // the browser keeps no preview cache on a disk of its own: nothing to trim
    if cfg!(target_family = "wasm") {
        return;
    }
    STARTED.call_once(|| {
        let secs = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_CACHE_LIMIT_SECS").ok()).and_then(|s| s.parse::<u64>().ok());
        sysdirs::thread::spawn(move || {
            pools::platform::background_priority();
            // once per start: states of merged photos (HDR) that no recipe needs any more
            sysdirs::thread::sleep(Duration::from_secs(secs.unwrap_or(90).min(30)));
            let freed = rawdev::merged::sweep();
            if freed > 0 {
                engine::log(&format!("merge cache: {freed} bytes of unused states removed"));
                super::storage_ui::recount();
            }
            sysdirs::thread::sleep(Duration::from_secs(secs.unwrap_or(90).saturating_sub(30)));
            loop {
                if pools::foreground::idle() {
                    if let Some(offline_limit) = preview::offline_limit_bytes() {
                        let started = {
                            let mut running = RUNNING.lock().unwrap();
                            if running.is_none() { *running = Some((false, Instant::now())); true } else { false }
                        };
                        if started {
                            let (freed, _) = cache.trim_offline(offline_limit, &|| pools::foreground::idle());
                            // the store by image ID: only the offline copies of reachable photos above their own limit
                            let from_store = cache.store().trim(u64::MAX, Some(offline_limit), &|| pools::foreground::idle()).bytes;
                            let freed = freed + from_store;
                            *RUNNING.lock().unwrap() = None;
                            if freed > 0 { super::storage_ui::recount(); }
                        }
                    }
                    if limit::limit_bytes().is_none() {
                        sysdirs::thread::sleep(Duration::from_secs(secs.unwrap_or(600)));
                        continue;
                    }
                    run(cache.clone(), false);
                    while RUNNING.lock().unwrap().is_some() {
                        sysdirs::thread::sleep(Duration::from_secs(2));
                    }
                }
                sysdirs::thread::sleep(Duration::from_secs(secs.unwrap_or(600)));
            }
        });
    });
}

/// Entry for the activity display in the title bar while trimming runs.
pub(super) fn task() -> Option<crate::activity::Task> {
    use crate::activity::{Rank, Task};
    let (manual, _) = (*RUNNING.lock().unwrap())?;
    let (done, plan) = (FREED.load(Ordering::Relaxed), PLANNED.load(Ordering::Relaxed));
    let text = if plan > 0 { crate::trf!("Vorschau-Cache bereinigen: {a} von {b}", a = gb(done), b = gb(plan)) } else { crate::tr("Vorschau-Cache bereinigen …").to_string() };
    Some(Task::new(if manual { Rank::Started } else { Rank::Settings }, text))
}

/// State of a trim for the overview: (by hand, freed so far, planned); `None` while none runs.
pub(super) fn progress() -> Option<(bool, u64, u64)> {
    let (manual, _) = (*RUNNING.lock().unwrap())?;
    Some((manual, FREED.load(Ordering::Relaxed), PLANNED.load(Ordering::Relaxed)))
}

/// Start trimming by hand (after the confirmation).
pub(super) fn trim_now(cache: Arc<preview::Cache>) {
    run(cache, true);
}

/// Result of the last trim by hand ("" = none yet).
pub(super) fn last() -> String {
    LAST.lock().unwrap().clone()
}
