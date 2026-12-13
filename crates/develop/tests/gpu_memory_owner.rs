//! The card memory of a Merrill base has one clearing owner: after a base with the default switches every card buffer
//! the noise reduction keeps is booked in the device's memory book and listed by an owner as resting; nothing is left
//! on the card that no stage reads (the result stays on the card only while the Sigma output stage runs there). The
//! book gives the buffers back – work ahead first under "warn", everything under "critical" or after the time unused –
//! and the same base computed afterwards is bit-identical.
//!
//! Runs only with `--features spp-gpu` on macOS when `GRAINEO_TEST_MERRILL_FILE` names a Merrill X3F (a copy; no photo
//! with people) and the card computes; otherwise skipped. Own test binary: the memory book is process-wide.

#![cfg(all(target_os = "macos", feature = "spp-gpu"))]

use pools::gpu_ledger::{Release, Relief};

fn hash(lin: &develop::Linear) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for v in &lin.data {
        v.to_bits().hash(&mut h);
    }
    if let Some(d) = &lin.detail {
        d.l.hash(&mut h);
    }
    h.finish()
}

/// Booked bytes of the resting classes and the resting bytes the owners list.
fn booked_and_listed(dev: &pools::GpuDevice) -> (u64, u64, Vec<(&'static str, usize, u64)>) {
    let st = dev.ledger.state();
    let owners = dev.ledger.owners();
    (st.resident + st.pool, owners.iter().map(|o| o.2).sum(), owners)
}

#[test]
fn merrill_card_buffers_are_booked_owned_and_given_back() {
    let Some(path) = std::env::var_os("GRAINEO_TEST_MERRILL_FILE").map(std::path::PathBuf::from) else {
        eprintln!("GRAINEO_TEST_MERRILL_FILE not set, skipped");
        return;
    };
    develop::install_gpu_hooks();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let key = develop::Settings::default().spp_key(&path).with_engine(develop::SppEngine::Fast);
    let first = develop::spp::working_key(&path, &key, &cancel).expect("base");
    if !develop::spp::last_used_gpu() {
        eprintln!("no GPU used, skipped");
        return;
    }
    let dev = pools::gpu_device::opened().expect("shared device");
    assert!(std::env::var("GRAINEO_SIGMA_OUT_GPU").as_deref() != Ok("1"), "test needs the default switches (noise reduction result read back)");

    // nothing on the card that no stage reads; everything kept is booked and has an owner
    assert_eq!(x3f_core::spp_gpu_results_on_card(), 0, "noise reduction results left on the card");
    assert_eq!(dev.ledger.state().work, 0);
    let (booked, listed, owners) = booked_and_listed(dev);
    eprintln!("after the base: {} | owners {owners:?}", dev.ledger.report());
    assert!(booked > 0);
    assert_eq!(booked, listed, "booked card memory without a clearing owner: {owners:?}");
    let cached = x3f_core::spp_gpu_cached().expect("work buffers cached").0;
    assert!(owners.iter().any(|(n, _, b)| *n == "Sigma noise reduction buffers" && *b == cached));

    // "warn": what was used just now by the shown photo stays
    pools::gpu_ledger::relieve(Relief::Warn);
    assert_eq!(booked_and_listed(dev).0, booked, "warn took buffers in use");

    // "critical": everything resting goes, nothing booked is left
    pools::gpu_ledger::relieve(Relief::Critical);
    let (after, _, owners) = booked_and_listed(dev);
    assert_eq!(after, 0, "left after critical: {owners:?} | {}", dev.ledger.report());
    assert!(x3f_core::spp_gpu_cached().is_none());

    // the same base again: buffers made anew, the preparation uploaded again, bit-identical
    let again = develop::spp::working_key(&path, &key, &cancel).expect("base again");
    assert!(develop::spp::last_used_gpu());
    assert_eq!(hash(&again), hash(&first), "base after giving back the card buffers differs");

    // a base computed ahead (a neighbour photo): its preparation on the card goes first under "warn"
    develop::merrill_source::forget(&path);
    let ahead = pools::card::with_purpose(pools::card::Purpose::Preload, || develop::spp::working_key(&path, &key, &cancel).expect("base ahead"));
    assert_eq!(hash(&ahead), hash(&first));
    let card_of = |owners: &[(&'static str, usize, u64)]| owners.iter().find(|o| o.0 == "Merrill preparations on the card").map_or(0, |o| o.2);
    assert!(card_of(&dev.ledger.owners()) > 0, "no preparation on the card after a base ahead");
    pools::gpu_ledger::relieve(Relief::Warn);
    let owners = dev.ledger.owners();
    assert_eq!(card_of(&owners), 0, "the preparation of a photo computed ahead stayed under warn: {owners:?}");
    assert!(x3f_core::spp_gpu_cached().is_some(), "warn took the work buffers used just now");

    // unused: the sweeper's rule takes the rest
    dev.ledger.release(Release::Unused(std::time::Duration::ZERO), "test");
    assert_eq!(booked_and_listed(dev).0, 0, "{}", dev.ledger.report());
}
