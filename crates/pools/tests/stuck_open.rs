//! A driver that never comes back from opening the device: every job of the session gets "no card" after a bounded wait
//! and computes on the processor. Own test binary: the hook and the device are process-wide.

#[test]
fn a_driver_that_hangs_while_opening_leaves_the_processor() {
    // SAFETY: the only test of this process, before any other thread exists that reads the environment
    unsafe { std::env::set_var("GRAINEO_GPU_FAIL", "hang-open") };
    let started = std::time::Instant::now();
    let askers: Vec<_> = (0..4).map(|_| std::thread::spawn(|| pools::gpu_device::shared().is_err())).collect();
    assert!(askers.into_iter().all(|t| t.join().unwrap()), "a device although the driver hangs");
    assert!(started.elapsed().as_secs() < 10, "the wait was not bounded once for all: {:?}", started.elapsed());
    assert!(pools::gpu_health::gave_up());
}
