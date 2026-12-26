//! Starts the housekeeping of this installation once per start ([`library::housekeeping`]): in a background thread
//! at utility priority (BACKGROUND throttles the many small reads to minutes), after a short idle wait, after the resumption of interrupted moves, and only while the user has
//! not paused the background work.

/// Seconds after the start before the housekeeping looks at its folders (the first photos load first).
const DELAY_SECS: u64 = 8;

/// Once per process (the library view can be built again).
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn start() {
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let _ = sysdirs::thread::Builder::new().name("housekeeping".into()).spawn(|| {
        pools::platform::set_priority(pools::platform::Priority::Utility);
        sysdirs::thread::sleep(std::time::Duration::from_secs(DELAY_SECS));
        // never next to a running resumption: it owns the open move journals
        crate::move_folder_ui::wait_for_resume();
        let Some(_piece) = library::upkeep::wait_for(library::upkeep::Chore::Care, &library::upkeep::stopping) else { return };
        let t = sysdirs::clock::Instant::now();
        let lines = library::housekeeping::run(develop::film::embedded_data_place());
        for l in &lines {
            engine::log(l);
        }
        engine::log(&format!("housekeeping: done in {} ms", t.elapsed().as_millis()));
    });
}
