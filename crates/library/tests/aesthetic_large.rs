//! "Beste Fotos" on a very large library: the lookups that decide what a run would do must stay fast with tens of
//! thousands of photos (a report: the view hung on a library of 41 692 photos). Artificial data, no photos.
//!
//! `GRAINEO_TEST_AESTHETIC_N=<photos>` changes the size (default 60 000), `GRAINEO_TEST_AESTHETIC_ROOT` the photos'
//! folder; `GRAINEO_TEST_AESTHETIC_KEEP=<folder>`
//! builds the library in `<folder>/library.sqlite` and keeps it (a data folder for trying the app with
//! `GRAINEO_DATA_DIR`: a learned personal scorer on CLIP B/32 with values for a third of the photos).

use std::time::Instant;

use library::aesthetic::{disagreement::AllRanks, store};
use library::db::Db;
use library::image_vectors::{self, VectorModel};

fn n() -> usize {
    std::env::var("GRAINEO_TEST_AESTHETIC_N").ok().and_then(|s| s.parse().ok()).unwrap_or(60_000)
}

/// A library with `n` photos: CLIP B/32 vectors for 80 %, L/14 vectors for half, values of two scorers.
fn build(dir: &std::path::Path, n: usize) -> Db {
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    let tx = db.conn.unchecked_transaction().unwrap();
    // `GRAINEO_TEST_AESTHETIC_ROOT=<folder>`: the photos `p1.jpg` … live there (made by the caller), else a folder
    // that does not exist
    let root = std::env::var("GRAINEO_TEST_AESTHETIC_ROOT").map(|r| format!("{}/", r.trim_end_matches('/'))).unwrap_or_else(|_| "/x/".into());
    tx.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, ?1, 'x', 'own')", [&root]).unwrap();
    tx.execute_batch("INSERT INTO folder(id, root, path) VALUES(1, 1, '');").unwrap();
    {
        let mut file = tx.prepare("INSERT INTO file(id, folder, name, format, status) VALUES(?1, 1, ?2, 'JPEG', 0)").unwrap();
        let mut image = tx.prepare("INSERT INTO image(file) VALUES(?1)").unwrap();
        let mut b32 = tx.prepare("INSERT INTO image_vector(file, model, source, vec) VALUES(?1, 'clip-ViT-B-32', 'own', ?2)").unwrap();
        let mut l14 = tx.prepare("INSERT INTO image_vector_model(file, model, vec) VALUES(?1, ?2, ?3)").unwrap();
        let v512: Vec<u8> = (0..512u32).flat_map(|i| (i as f32 * 0.001 + 0.1).to_le_bytes()).collect();
        let v768: Vec<u8> = (0..768u32).flat_map(|i| (i as f32 * 0.001 + 0.1).to_le_bytes()).collect();
        for i in 1..=n as i64 {
            file.execute(rusqlite::params![i, format!("p{i}.jpg")]).unwrap();
            image.execute([i]).unwrap();
            if i % 5 != 0 {
                b32.execute(rusqlite::params![i, v512]).unwrap();
            }
            if i % 2 == 0 {
                l14.execute(rusqlite::params![i, library::module::CLIP_L14.repo(), v768]).unwrap();
            }
        }
    }
    tx.commit().unwrap();
    let improved: Vec<(i64, f32)> = (1..=n as i64).filter(|i| i % 2 == 0).map(|i| (i, (i % 997) as f32)).collect();
    store::save(&db, "test-improved", "1", "vector:x", &improved).unwrap();
    let personal: Vec<(i64, f32)> = (1..=n as i64).filter(|i| i % 3 == 0).map(|i| (i, (i % 389) as f32)).collect();
    store::save(&db, "test-personal", "1", "vector:x", &personal).unwrap();
    // the same values under the IDs the app uses (a learned personal scorer on B/32, improved-aesthetic)
    store::save(&db, "personal:clip-ViT-B-32", "test", "vector:clip-ViT-B-32", &personal).unwrap();
    store::save(&db, library::aesthetic::improved::ID, "test", "vector:x", &improved).unwrap();
    let weights: Vec<f32> = (0..513).map(|i| ((i % 7) as f32 - 3.0) * 0.01).collect();
    store::save_model(&db, "personal:clip-ViT-B-32", &store::Model { version: "test".into(), weights, n_pos: 60, n_neg: 300, auc: Some(0.7), trained: 1 }).unwrap();
    db
}

#[test]
fn lookups_stay_fast_on_a_large_library() {
    let n = n();
    let keep = std::env::var_os("GRAINEO_TEST_AESTHETIC_KEEP").map(std::path::PathBuf::from);
    let dir = keep.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("graineo-aesthetic-large-{}", std::process::id())));
    let _ = std::fs::remove_file(dir.join("library.sqlite"));
    if keep.is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    std::fs::create_dir_all(&dir).unwrap();
    let db = build(&dir, n);
    let files: Vec<i64> = (1..=n as i64).collect();

    let t = Instant::now();
    let missing = store::missing_among(&db, "test-improved", "1", &files);
    let t_scores = t.elapsed();
    assert_eq!(missing.len(), n - n / 2);

    let t = Instant::now();
    let no_l14 = image_vectors::missing_among(&db, VectorModel::ClipL14, &files);
    let t_l14 = t.elapsed();
    assert_eq!(no_l14.len(), n - n / 2);

    let t = Instant::now();
    let no_b32 = image_vectors::missing_among(&db, VectorModel::ClipB32, &files);
    let t_b32 = t.elapsed();
    assert_eq!(no_b32.len(), n / 5);

    let t = Instant::now();
    let share = image_vectors::usable_share(&db, VectorModel::ClipL14);
    let t_share = t.elapsed();
    assert_eq!(share, Some((n / 2) as f64 / n as f64));

    let t = Instant::now();
    let r = store::Ranks::load(&db, "test-improved");
    let t_ranks = t.elapsed();
    assert_eq!(r.len(), n / 2);

    let t = Instant::now();
    let _ = AllRanks::load(&db);
    let t_all = t.elapsed();

    eprintln!(
        "aesthetic large ({n} photos): scores missing {:?}, L/14 missing {:?}, B/32 missing {:?}, L/14 share {:?}, ranks {:?}, all ranks {:?}",
        t_scores, t_l14, t_b32, t_share, t_ranks, t_all
    );
    // generous bound (a test machine under full load measured up to 6.4 s for L/14), far under what the per-photo
    // `IN (SELECT …)` checks took before 1.9.3: B/32 35 s for 6 000 photos, growing with the square (≈ 1 h for 60 000)
    if n >= 50_000 {
        let limit = std::time::Duration::from_secs(30);
        assert!(t_scores < limit && t_l14 < limit && t_b32 < limit, "lookups too slow");
    }
    drop(db);
    if keep.is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}
