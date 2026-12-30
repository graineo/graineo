//! The orderly end: a path whose shaders take long holds the end up only for a bounded time, nothing new enters the driver
//! afterwards, and the note for the next start covers exactly the time inside. Own test binary: all of it is process-wide.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

static INSIDE: AtomicU32 = AtomicU32::new(0);
static SLOW: pools::GpuPath<u32> = pools::GpuPath::new("slow path");
static LATE: pools::GpuPath<u32> = pools::GpuPath::new("late path");

#[test]
fn the_end_waits_for_the_driver_and_lets_nothing_new_in() {
    pools::ending::watch(|on| INSIDE.store(on.into(), Ordering::SeqCst));
    if pools::shared_gpu().is_err() {
        eprintln!("no graphics card, skipped");
        return;
    }
    assert_eq!(INSIDE.load(Ordering::SeqCst), 0, "opening is through");
    std::thread::spawn(|| {
        SLOW.get(|_| {
            std::thread::sleep(Duration::from_millis(1500));
            Ok(1)
        })
    });
    let start = Instant::now();
    while INSIDE.load(Ordering::SeqCst) == 0 && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(INSIDE.load(Ordering::SeqCst), 1, "noted while the shaders are built");
    let job = pools::card::turn("test").expect("the card");
    assert!(!pools::ending::finish(Duration::from_millis(100)), "the driver is still at work");
    assert!(pools::card::between_slices().is_err(), "a large job stops between two slices");
    assert!(LATE.get(|_| Ok(2)).is_none(), "a path is built although the program ends");
    drop(job);
    assert!(pools::ending::finish(Duration::from_secs(10)), "the step came to its end");
    assert!(start.elapsed() >= Duration::from_millis(1400), "ended before the driver was through");
    assert_eq!(INSIDE.load(Ordering::SeqCst), 0);
    assert!(pools::card::turn("late").is_none(), "a job begins although the program ends");
}
