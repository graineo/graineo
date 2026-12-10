//! The full-resolution detail stage kept on the card has one clearing owner in the memory book: memory pressure
//! "critical" gives it back, the next crop uploads it again from the processor copy, and the crop is bit-identical to
//! the one before.
//!
//! Runs only when `GRAINEO_TEST_RAF` names a RAW (a copy; no photo with people) and the card computes; otherwise skipped.

const OWNER: &str = "full-resolution detail stages (raw)";

fn on_card(dev: &pools::GpuDevice) -> u64 {
    dev.ledger.owners().iter().find(|o| o.0 == OWNER).map_or(0, |o| o.2)
}

#[test]
fn full_stage_on_the_card_is_given_back_and_restored_bit_identical() {
    let Ok(p) = std::env::var("GRAINEO_TEST_RAF") else {
        eprintln!("GRAINEO_TEST_RAF not set, skipped");
        return;
    };
    let doc = rawdev::RawDoc::open(std::path::Path::new(&p), &|| true).unwrap().unwrap();
    let s = develop::Settings::default();
    let st = doc.full_stage(&s).expect("full stage");
    let Some(dev) = pools::gpu_device::opened() else {
        eprintln!("no graphics card, skipped");
        return;
    };
    let kept = on_card(dev);
    if kept == 0 {
        eprintln!("detail stage not kept on the card (output on the processor), skipped");
        return;
    }
    let region = [st.w / 4, st.h / 4, 512, 384];
    let before = doc.render_region(&s, region).expect("crop");

    pools::gpu_ledger::relieve(pools::gpu_ledger::Relief::Critical);
    assert_eq!(on_card(dev), 0, "still on the card after critical: {}", dev.ledger.report());

    let after = doc.render_region(&s, region).expect("crop again");
    assert_eq!(on_card(dev), kept, "not uploaded again for the crop");
    assert_eq!((before.width, before.height), (after.width, after.height));
    assert!(before.data == after.data, "crop after giving back the card stage differs");
}
