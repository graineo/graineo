//! Guard: only `sysdirs::cache_root` forms the places of the replaceable caches. Outside it, `app_cache_dir(` may be
//! called only for the small fixed folders that always stay at the standard place (GPU pipeline cache, film data,
//! film looks, updates, learn scan); everything else asks `cache_root`.

use std::path::{Path, PathBuf};

/// Files that may call `app_cache_dir(` (path suffix), each for a fixed small folder.
const ALLOWED: &[&str] = &[
    "sysdirs/src/lib.rs",              // the definition and its own test
    "sysdirs/src/cache_root.rs",       // the one source
    "pools/src/gpu_device.rs",         // gpu-pipelines
    "develop/src/film.rs",             // spektrafilm-<version>
    "raw/src/film_profile/manager.rs", // film-looks
    "library/src/update.rs",           // updates
    "rawdev/src/learn.rs",             // learn-look-scan.tsv
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn cache_paths_come_from_one_source() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for c in std::fs::read_dir(crates).unwrap().flatten() {
        rust_files(&c.path().join("src"), &mut files);
    }
    assert!(files.len() > 100, "crates not found: {crates:?}");
    let mut bad = Vec::new();
    for f in files {
        let rel = f.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        if ALLOWED.contains(&rel.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains("app_cache_dir(") {
                bad.push(format!("{rel}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "cache paths formed outside sysdirs::cache_root:\n{}", bad.join("\n"));
}
