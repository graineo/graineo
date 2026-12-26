//! What reading the card's memory costs ([`pools::gpu_device::card_memory`]): the memory book reads it before a job, at
//! most every `gpu_ledger::READING`.

#[test]
fn a_reading_is_cheap() {
    let Ok(dev) = pools::gpu_device::shared() else { return };
    let backend = dev.info.backend;
    if pools::gpu_device::card_memory(&dev.device, backend).is_none() {
        return;
    }
    const N: u32 = 1000;
    let t = std::time::Instant::now();
    for _ in 0..N {
        std::hint::black_box(pools::gpu_device::card_memory(&dev.device, backend));
    }
    let each = t.elapsed() / N;
    println!("card reading ({backend:?}): {:.1} µs", each.as_secs_f64() * 1e6);
    assert!(each < pools::gpu_ledger::READING / 50, "{each:?}");
}
