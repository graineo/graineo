//! A caller waiting for the lensfun database must not starve behind the low-priority background loader: the loader
//! is raised as soon as somebody waits, and the database is loaded once. Own test binary: the database is global.

use std::sync::atomic::{AtomicUsize, Ordering};

static SETUPS: AtomicUsize = AtomicUsize::new(0);
static BOOSTS: AtomicUsize = AtomicUsize::new(0);

#[test]
fn a_waiter_raises_the_slow_background_loader() {
    raw::lensfun::set_loader_setup(|| {
        SETUPS.fetch_add(1, Ordering::SeqCst);
    });
    raw::lensfun::set_loader_boost(|| {
        BOOSTS.fetch_add(1, Ordering::SeqCst);
    });
    // an artificially slow load (as under heavy load at background priority)
    raw::lensfun::set_test_load_delay(800);
    raw::lensfun::start_loading();
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(BOOSTS.load(Ordering::SeqCst), 0, "nobody waits yet: the loader stays low");
    // a caller needs the database now
    let t = std::time::Instant::now();
    let db = raw::lensfun::Database::active();
    assert!(!db.lenses.is_empty());
    assert!(t.elapsed() < std::time::Duration::from_secs(30));
    // the loader notices the waiter at its next step
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while BOOSTS.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(BOOSTS.load(Ordering::SeqCst), 1, "the loader was raised once for the waiter");
    assert!(raw::lensfun::loader_was_boosted());
    assert_eq!(SETUPS.load(Ordering::SeqCst), 1, "one loader thread");
    // loaded once: the built-in database is the same object for everybody
    assert!(std::ptr::eq(raw::lensfun::Database::built_in(), raw::lensfun::Database::built_in()));
}
