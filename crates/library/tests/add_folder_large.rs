//! "+" in FOLDERS on a large tree of folders: adding must take time in proportion to the photos (no step that grows
//! with the square of them) and report its progress all along (a report: a tree of four levels with 176 168 photos
//! showed no progress after the first folders and the window stopped answering). Artificial data: tiny files.
//!
//! `GRAINEO_TEST_TREE_N=<photos>` changes the size (default 6 000; 60 000 for a measurement),
//! `GRAINEO_TEST_TREE_DIR=<folder>` takes a tree made beforehand (`Y*/M*/D*/set/IMG_*.jpg`) instead of making one.

use std::sync::Mutex;
use std::time::Instant;

use library::db::Db;

fn n() -> usize {
    std::env::var("GRAINEO_TEST_TREE_N").ok().and_then(|s| s.parse().ok()).unwrap_or(6_000)
}

/// A tree of four levels (years / months / days / set) with `n` tiny distinct JPEG files, 75 per folder.
fn make_tree(root: &std::path::Path, n: usize) {
    // a valid JPEG header is not needed: the files are only listed, entered and their headers asked for
    let mut k = 0usize;
    'all: for a in 0.. {
        for b in 0..10 {
            for c in 0..10 {
                let dir = root.join(format!("Y{a}/M{b:02}/D{c:02}/set"));
                std::fs::create_dir_all(&dir).unwrap();
                for _ in 0..75 {
                    if k >= n {
                        break 'all;
                    }
                    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xD9];
                    bytes.extend_from_slice(&(k as u32).to_le_bytes());
                    std::fs::write(dir.join(format!("IMG_{k:06}.jpg")), bytes).unwrap();
                    k += 1;
                }
            }
        }
    }
}

#[test]
fn add_large_tree_in_linear_time_with_progress() {
    let base = std::env::temp_dir().join(format!("graineo-add-folder-large-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let (tree, n) = match std::env::var("GRAINEO_TEST_TREE_DIR") {
        Ok(d) => (std::path::PathBuf::from(d), 0),
        Err(_) => {
            let t = base.join("tree");
            make_tree(&t, n());
            (t, n())
        }
    };
    let db = Db::open(&base.join("library.sqlite")).unwrap();
    let t0 = Instant::now();
    let steps: Mutex<Vec<(f64, String)>> = Mutex::new(Vec::new());
    let report = |s: &str| steps.lock().unwrap().push((t0.elapsed().as_secs_f64(), s.to_string()));
    let (_, b, added) = library::reconcile::add_folder(&db, &tree, &report).unwrap();
    let total = t0.elapsed().as_secs_f64();
    let steps = steps.into_inner().unwrap();
    for (t, s) in &steps {
        eprintln!("{t:8.2} s  {s}");
    }
    eprintln!("added {} photos in {total:.1} s ({:.2} ms per photo), listing {} ms", added.new, total * 1000.0 / added.new.max(1) as f64, b.list_ms);
    if n > 0 {
        assert_eq!(added.new, n);
    }
    // progress all along: no gap between two messages longer than a tenth of the run (and at least 2 s)
    let mut last = 0.0;
    for (t, s) in steps.iter().chain(std::iter::once(&(total, "end".to_string()))) {
        assert!(t - last <= (total / 10.0).max(2.0), "no progress for {:.1} s before \"{s}\"", t - last);
        last = *t;
    }
    // linear: well below 1 ms per tiny photo on any disk this runs on (it was 3.8 ms on an SSD before)
    assert!(total * 1000.0 / added.new.max(1) as f64 <= 1.5, "{total:.1} s for {} photos", added.new);
    drop(db);
    let _ = std::fs::remove_dir_all(&base);
}
