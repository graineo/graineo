//! Health of the vectors behind the meaning search: a stage can look complete (every photo has an entry) while most
//! entries are failed markers (preview unreadable, drive offline during the reading, a broken computation). Then
//! the search finds nothing and nothing says why. This module measures that, names it in one sentence and lets the
//! background round read the failed photos once more.

use crate::db::Db;
use crate::image_vectors::{self, VectorModel};
use std::time::Duration;

/// Below this share of usable vectors the search is not trustworthy (a few unreadable photos are normal).
const MIN_SHARE: f64 = 0.5;

/// What the library holds for the vectors of one model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coverage {
    /// photos with a usable vector
    pub usable: i64,
    /// photos that should have one
    pub eligible: i64,
}

impl Coverage {
    pub fn of(db: &Db, m: VectorModel) -> Option<Coverage> {
        image_vectors::coverage(db, m).map(|(usable, eligible)| Coverage { usable, eligible })
    }

    /// Too few usable vectors for the search to find what is there.
    pub fn too_low(self) -> bool {
        self.eligible > 0 && (self.usable as f64) < self.eligible as f64 * MIN_SHARE
    }
}

/// At most this often the failed markers of a model are cleared for a new try (a failure that repeats, e.g. files
/// no decoder reads, must not make every start read the whole library again).
const HEAL_EVERY: Duration = Duration::from_secs(7 * 24 * 3600);

/// `info` key: time (Unix seconds) of the last healing try of the model.
fn heal_key(m: VectorModel) -> String {
    format!("vector_heal_at:{}", m.key())
}

fn unix_now() -> u64 {
    sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A model that has entries but too few usable ones: remove its failed markers, at most every [`HEAL_EVERY`] (the
/// time of the last try is kept in the library), so the round that follows reads those photos again. Photos of root
/// folders that are not reachable keep their marker. The name is from the time when this was once per run.
/// Returns: markers removed.
pub fn heal_failed_once(db: &Db, m: VectorModel) -> usize {
    let Some(c) = Coverage::of(db, m).filter(|c| c.too_low()) else { return 0 };
    let now = unix_now();
    let last = db.info(&heal_key(m)).and_then(|v| v.parse::<u64>().ok());
    // a time in the future (clock set back) does not block for longer than the interval
    if last.is_some_and(|l| now.abs_diff(l) < HEAL_EVERY.as_secs()) {
        return 0;
    }
    // nothing reachable: nothing tried, the next start may
    let Some(n) = image_vectors::clear_failed(db, m) else { return 0 };
    let _ = db.set_info(&heal_key(m), &now.to_string());
    if n > 0 {
        eprintln!("vectors {}: only {} of {} photos usable, {n} failed markers cleared for a new try", m.key(), c.usable, c.eligible);
    }
    n
}

/// A query vector the ranking can use: finite and not zero.
pub fn check_query(v: &[f32]) -> Result<(), String> {
    if v.iter().any(|x| !x.is_finite()) {
        return Err("Die Anfrage ergibt keinen gültigen Vektor (ungültige Zahlen)".into());
    }
    if v.iter().all(|x| x.abs() <= 1e-6) {
        return Err("Die Anfrage ergibt einen leeren Vektor".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(n: usize, usable: usize) -> (Db, std::path::PathBuf) {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("graineo-health-{}-{}", std::process::id(), COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, ?1, 'r', 'own')", [format!("{}/", dir.display())]).unwrap();
        db.conn.execute("INSERT INTO folder(id, root, path) VALUES(1, 1, '')", []).ok();
        let m = VectorModel::ClipB32;
        for i in 0..n {
            db.conn.execute("INSERT INTO file(id, folder, name, format, status) VALUES(?1, 1, ?2, 'JPEG', 0)", rusqlite::params![i as i64 + 1, format!("{i}.jpg")]).unwrap();
            let v: Vec<f32> = if i < usable { (0..m.dim()).map(|k| if k == i % m.dim() { 1.0 } else { 0.0 }).collect() } else { vec![0.0; m.dim()] };
            let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            db.conn.execute("INSERT INTO image_vector(file, model, source, vec) VALUES(?1, ?2, 'own', ?3)", rusqlite::params![i as i64 + 1, image_vectors::CLIP_B32, blob]).unwrap();
        }
        (db, dir)
    }

    #[test]
    fn reset_removes_vectors_markers_and_counters() {
        let (db, dir) = library(12, 5);
        let m = VectorModel::ClipB32;
        let key = format!("search_selftest_rebuild:{}", m.key());
        db.set_info(&key, "1").unwrap();
        // description vectors of another table stay
        db.conn.execute("INSERT INTO image_vector_model(file, model, vec) VALUES(1, 'other/model', zeroblob(16))", []).unwrap();
        assert_eq!(image_vectors::reset(&db, m), Some(12));
        assert_eq!(image_vectors::progress_of(&db, m), Some((0, 12)));
        assert_eq!(db.info(&key).as_deref(), Some("0"));
        assert!(image_vectors::take_reset());
        assert!(!image_vectors::take_reset());
        assert!(!image_vectors::resetting());
        let other: i64 = db.conn.query_row("SELECT count(*) FROM image_vector_model", [], |r| r.get(0)).unwrap();
        assert_eq!(other, 1);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_markers_are_not_coverage() {
        let (db, dir) = library(10, 2);
        let c = Coverage::of(&db, VectorModel::ClipB32).unwrap();
        assert_eq!(c, Coverage { usable: 2, eligible: 10 });
        assert!(c.too_low());
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mostly_failed_markers_are_cleared_once() {
        let (db, dir) = library(10, 2);
        let m = VectorModel::ClipB32;
        assert_eq!(heal_failed_once(&db, m), 8);
        // the markers are gone: the next round sees 8 photos without a vector
        assert_eq!(image_vectors::progress_of(&db, m), Some((2, 10)));
        // a failure that repeats is not cleared again, also not by the next start (the time is in the library)
        for i in 3..=10 {
            db.conn.execute("INSERT INTO image_vector(file, model, source, vec) VALUES(?1, ?2, 'own', zeroblob(2048))", rusqlite::params![i as i64, image_vectors::CLIP_B32]).unwrap();
        }
        assert_eq!(heal_failed_once(&db, m), 0);
        drop(db);
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        assert_eq!(heal_failed_once(&db, m), 0, "a new start within the week");
        // six days later still not, eight days later once more
        let ago = |days: u64| (unix_now() - days * 24 * 3600).to_string();
        db.set_info(&heal_key(m), &ago(6)).unwrap();
        assert_eq!(heal_failed_once(&db, m), 0);
        db.set_info(&heal_key(m), &ago(8)).unwrap();
        assert_eq!(heal_failed_once(&db, m), 8);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Photos of a root folder that is not reachable keep their marker (they would only get it again), and a library
    /// with nothing reachable does not use up its try.
    #[test]
    fn markers_of_unreachable_root_folders_stay() {
        let (db, dir) = library(10, 2);
        let m = VectorModel::ClipB32;
        db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(2, '/Volumes/graineo-not-connected-x/', 'x', 'own')", []).unwrap();
        db.conn.execute("INSERT INTO folder(id, root, path) VALUES(2, 2, '')", []).unwrap();
        db.conn.execute("UPDATE file SET folder = 2 WHERE id > 6", []).unwrap();
        assert_eq!(heal_failed_once(&db, m), 4, "files 3 to 6; 7 to 10 are on the drive that is away");
        assert_eq!(image_vectors::progress_of(&db, m), Some((6, 10)));
        // nothing reachable: no try, no time written
        db.conn.execute("DELETE FROM info WHERE name = ?1", [heal_key(m)]).unwrap();
        db.conn.execute("UPDATE root_folder SET path = '/Volumes/graineo-not-connected-y/' WHERE id = 1", []).unwrap();
        assert_eq!(heal_failed_once(&db, m), 0);
        assert_eq!(db.info(&heal_key(m)), None);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_few_unreadable_photos_are_left_alone() {
        let (db, dir) = library(10, 8);
        assert_eq!(heal_failed_once(&db, VectorModel::ClipB32), 0);
        assert_eq!(image_vectors::progress_of(&db, VectorModel::ClipB32), Some((10, 10)));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nan_vectors_cannot_spoil_the_ranking() {
        let mut v = crate::similar::Vectors::with_dim(2);
        v.insert_into(1, &[1.0, 0.0]);
        v.insert_into(2, &[f32::NAN, 0.5]);
        v.insert_into(3, &[0.0, 1.0]);
        let sims = v.all_similarities(&[1.0, 0.0]);
        assert_eq!(sims.len(), 2);
        assert!(sims.iter().all(|(_, s)| s.is_finite()));
    }

    #[test]
    fn broken_query_vectors_are_named() {
        assert!(check_query(&[0.1, 0.2]).is_ok());
        assert!(check_query(&[0.0, 0.0]).is_err());
        assert!(check_query(&[f32::NAN, 0.2]).is_err());
    }
}
