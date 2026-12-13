//! Sigma noise reduction on the GPU (Merrill): when the driver discards the GPU work silently (an aborted Metal
//! command buffer, no wgpu error), the base must come from the processor path – bit-identical to it – and must not be
//! stored in the disk cache; the GPU error count moves.
//!
//! The test hook `pools::set_discard_gpu_work` drops every compute submission unrun, as an abort does (the buffers keep
//! the previous photo's data). Own test binary: the hook is process-wide.
//!
//! Runs only with `--features spp-gpu` on macOS when `GRAINEO_TEST_MERRILL_PHOTOS` names two Merrill X3F files
//! (`a.X3F,b.X3F` or `a.X3F:b.X3F` as `scripts/gpu-equivalence.sh` sets it; copies, no photos with people) and the
//! GPU is used; otherwise skipped.

#![cfg(all(target_os = "macos", feature = "spp-gpu"))]

use std::path::{Path, PathBuf};

fn photos() -> Option<(PathBuf, PathBuf)> {
    let v = std::env::var("GRAINEO_TEST_MERRILL_PHOTOS").ok()?;
    let mut files = v.split([',', ':']).map(str::trim).filter(|f| !f.is_empty());
    Some((PathBuf::from(files.next()?), PathBuf::from(files.next()?)))
}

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

fn cache_files(dir: &Path) -> usize {
    walk(dir).into_iter().filter(|p| p.extension().is_some_and(|e| e == "sppc")).count()
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in sysdirs::vfs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
    }
    out
}

#[test]
fn discarded_gpu_work_takes_the_processor_and_is_not_cached() {
    let Some((a, b)) = photos() else {
        eprintln!("GRAINEO_TEST_MERRILL_PHOTOS not set, skipped");
        return;
    };
    let cache = std::env::temp_dir().join(format!("graineo-gpu-discard-{}", std::process::id()));
    sysdirs::vfs::create_dir_all(&cache).unwrap();
    // SAFETY: set before any thread of this test binary reads the environment
    unsafe { std::env::set_var("GRAINEO_CACHE_DIR", &cache) };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    // GPU work goes the fast way
    let key = develop::SppKey::default().with_engine(develop::SppEngine::Fast);
    let wait = || develop::diskcache::wait_for_memory(std::time::Duration::from_secs(60));

    // photo A on the GPU: the GPU buffers now hold A's data, A's base goes into the cache
    develop::diskcache::working_key(&a, &key, &cancel).expect("GPU base A");
    if !develop::spp::last_used_gpu() {
        eprintln!("no GPU used, skipped");
        return;
    }
    wait();
    let stored = cache_files(&cache);
    assert!(stored >= 1, "the GPU base of A was not stored (cache directory {})", cache.display());

    // photo B while the driver discards every GPU job
    let errors = pools::gpu_errors();
    pools::set_discard_gpu_work(true);
    let res = develop::diskcache::working_key(&b, &key, &cancel);
    let used_gpu = develop::spp::last_used_gpu();
    pools::set_discard_gpu_work(false);
    wait();
    let base_b = res.expect("base B");

    // what the GPU work falls back to: the fast way with the reference tile stage on the processor (not the reference
    // way, whose row offset differs). After the error the card is no longer used, so photo B again gives that base.
    let cpu_b = develop::spp::working_key(&b, &key, &cancel).expect("CPU base B");
    assert!(!develop::spp::last_used_gpu(), "the GPU is still used after its error; no processor base to compare with");

    let wrong = base_b.data.iter().zip(&cpu_b.data).filter(|(x, y)| x != y).count();
    let stored_after = cache_files(&cache);
    eprintln!("base B: {wrong} of {} values differ from the processor's; cache files {stored} -> {stored_after}", cpu_b.data.len());
    assert_eq!(hash(&base_b), hash(&cpu_b), "base B is not the processor's (stale GPU buffers taken)");
    assert_eq!(stored_after, stored, "a base computed during a GPU error was stored in the disk cache");
    assert!(!used_gpu, "the GPU result was taken although its work was discarded");
    assert!(pools::gpu_errors() > errors, "the discarded GPU work was not counted");
    let _ = sysdirs::vfs::remove_dir_all(&cache);
}
