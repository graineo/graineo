//! Moves the previews of the earlier stores into the store by image ID (`library::preview::migrate`) once, in the
//! background, and tidies the store afterwards: files of photos that are no longer in the library go.
//!
//! Quiet: one thread at the lowest priority, a short pause after every photo, waits while the user has paused the
//! background work (`library::upkeep`), resumes at the next start if it did not finish. The old files stay until
//! the new ones are checked.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use library::preview::{self, migrate};

static STARTED: AtomicBool = AtomicBool::new(false);

/// What runs once the migration is over (the old files are gone): tidying the levels of the old key folders.
pub type After = Box<dyn FnOnce() + Send>;

/// Starts the run once per process (a second call does nothing). `after` runs in the same thread, only when the
/// migration is complete (marker set): the old files of another level are not tidied before they were taken over.
pub fn start(cache: Arc<preview::Cache>, after: After) {
    // a viewed backup lists other photos than the shared store holds: neither taking over nor tidying by its IDs
    if cfg!(test) || !preview::store_cleanup_allowed() || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    sysdirs::thread::Builder::new()
        .name("preview-migration".into())
        .spawn(move || {
            pools::platform::background_priority();
            run(&cache, after);
        })
        .ok();
}

fn run(cache: &preview::Cache, after: After) {
    let t = sysdirs::clock::Instant::now();
    let Ok(db) = library::db::Db::standard() else { return };
    let rows = match migrate::rows_of(&db.conn) {
        Ok(r) => r,
        Err(e) => {
            engine::log(&format!("preview migration: library not read ({e}), later"));
            return;
        }
    };
    drop(db);
    // an empty list is more likely a failed read than an empty library: nothing is moved, no marker is set
    if rows.is_empty() {
        return;
    }
    if !migrate::done(cache) {
        let rep = migrate::run(cache, &rows, &|| {
            // the user may pause the background work; a pause after each photo keeps the disk calm
            drop(library::upkeep::wait_for(library::upkeep::Chore::Care, &library::upkeep::stopping));
            sysdirs::thread::sleep(Duration::from_millis(2));
            true
        });
        engine::log(&format!("preview migration: {rep:?} in {:.1} s", t.elapsed().as_secs_f32()));
        migrate::finish(cache, &rep);
        if rep.aborted {
            return;
        }
    }
    if migrate::done(cache) {
        after();
    }
    // leftovers of a hard stop (temporary files older than an hour)
    let swept = cache.store().sweep_leftovers(Duration::from_secs(3600));
    if swept > 0 {
        engine::log(&format!("preview store: {swept} leftover temporary files removed"));
    }
    // photos that are no longer in the library: their files go. The list is read again right now (a photo imported
    // during a pause is in it); never with an empty list (a failed read), never a photo touched within the hour.
    let known: HashSet<i64> = match library::db::Db::standard().and_then(|db| migrate::rows_of(&db.conn).map_err(Into::into)) {
        Ok(rows) => rows.iter().map(|r| r.image).collect(),
        Err(_) => return,
    };
    if !known.is_empty() {
        let n = cache.store().retain_ids_older(&known, Duration::from_secs(3600));
        if n > 0 {
            engine::log(&format!("preview store: {n} files of photos no longer in the library removed"));
        }
    }
}
