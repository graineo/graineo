//! Storage of the aesthetic values (tables `aesthetic_score`, `aesthetic_model`; both in the library and in its
//! backup, computing them again takes time). Only this module reads and writes them.
//!
//! The rank 0–100 is not stored: [`Ranks`] computes it per scorer when loading (the share of scored photos with a
//! lower raw value). A filter "ab 80" becomes a raw threshold with [`Ranks::raw_at`].

use std::collections::HashMap;

use crate::db::Db;

/// Store raw values of one scorer (replaces older values of these files).
pub fn save(db: &Db, scorer: &str, version: &str, source: &str, values: &[(i64, f32)]) -> Result<(), String> {
    let e = |e: rusqlite::Error| e.to_string();
    let now = crate::now();
    let tx = db.conn.unchecked_transaction().map_err(e)?;
    {
        let mut st = tx
            .prepare_cached("INSERT OR REPLACE INTO aesthetic_score(file, scorer, version, raw, source, computed) VALUES(?1, ?2, ?3, ?4, ?5, ?6)")
            .map_err(e)?;
        for (f, r) in values {
            if r.is_finite() {
                st.execute(rusqlite::params![f, scorer, version, *r as f64, source, now]).map_err(e)?;
            }
        }
    }
    tx.commit().map_err(e)
}

/// Of these files, the ones without a value of `scorer` in `version`. A long list reads the scored files of the
/// scorer once (one query, for libraries of 40 000 photos and more); a short one looks each file up.
pub fn missing_among(db: &Db, scorer: &str, version: &str, files: &[i64]) -> Vec<i64> {
    if files.len() > 256 {
        let scored: Option<std::collections::HashSet<i64>> = db
            .conn
            .prepare_cached("SELECT file FROM aesthetic_score WHERE scorer = ?1 AND version = ?2")
            .and_then(|mut st| st.query_map([scorer, version], |r| r.get(0)).map(|rows| rows.flatten().collect()))
            .ok();
        let Some(scored) = scored else { return files.to_vec() };
        return files.iter().copied().filter(|f| !scored.contains(f)).collect();
    }
    let Ok(mut st) = db.conn.prepare_cached("SELECT 1 FROM aesthetic_score WHERE file = ?1 AND scorer = ?2 AND version = ?3") else { return files.to_vec() };
    files.iter().copied().filter(|f| !st.exists(rusqlite::params![f, scorer, version]).unwrap_or(false)).collect()
}

/// Number of files with a value of `scorer` (any version).
pub fn count(db: &Db, scorer: &str) -> i64 {
    db.conn.query_row("SELECT count(*) FROM aesthetic_score WHERE scorer = ?1", [scorer], |r| r.get(0)).unwrap_or(0)
}

/// Ranks 0–100 of one scorer, computed in memory from the stored raw values.
#[derive(Clone, Debug, Default)]
pub struct Ranks {
    pub scorer: String,
    rank: HashMap<i64, u8>,
    raw: HashMap<i64, f32>,
    /// all raw values, ascending
    sorted: Vec<f32>,
}

impl Ranks {
    pub fn load(db: &Db, scorer: &str) -> Ranks {
        let mut raw: HashMap<i64, f32> = HashMap::new();
        if let Ok(mut st) = db.conn.prepare("SELECT file, raw FROM aesthetic_score WHERE scorer = ?1") {
            if let Ok(rows) = st.query_map([scorer], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)? as f32))) {
                raw.extend(rows.flatten().filter(|x| x.1.is_finite()));
            }
        }
        Self::from_raw(scorer, raw)
    }

    pub fn from_raw(scorer: &str, raw: HashMap<i64, f32>) -> Ranks {
        let mut sorted: Vec<f32> = raw.values().copied().collect();
        sorted.sort_by(f32::total_cmp);
        let rank = raw.iter().map(|(f, r)| (*f, rank_in(&sorted, *r))).collect();
        Ranks { scorer: scorer.to_string(), rank, raw, sorted }
    }

    /// Rank 0–100 of a file (`None`: no value).
    pub fn get(&self, file: i64) -> Option<u8> {
        self.rank.get(&file).copied()
    }

    /// Raw value of a file.
    pub fn raw(&self, file: i64) -> Option<f32> {
        self.raw.get(&file).copied()
    }

    pub fn len(&self) -> usize {
        self.sorted.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sorted.is_empty()
    }

    /// Lowest raw value with at least this rank (for a filter "ab …").
    pub fn raw_at(&self, rank: u8) -> Option<f32> {
        self.sorted.iter().copied().find(|r| rank_in(&self.sorted, *r) >= rank)
    }
}

/// Rank 0–100 of `r` among `sorted` (ascending): share of values below it.
fn rank_in(sorted: &[f32], r: f32) -> u8 {
    let n = sorted.len();
    if n <= 1 {
        return 100;
    }
    let below = sorted.partition_point(|x| *x < r);
    ((below as f64 * 100.0 / (n - 1) as f64).round() as i64).clamp(0, 100) as u8
}

/// Learned weights of a scorer (`aesthetic_model`).
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub version: String,
    pub weights: Vec<f32>,
    pub n_pos: i64,
    pub n_neg: i64,
    pub auc: Option<f32>,
    pub trained: i64,
}

pub fn save_model(db: &Db, scorer: &str, m: &Model) -> Result<(), String> {
    let blob: Vec<u8> = m.weights.iter().flat_map(|x| x.to_le_bytes()).collect();
    db.conn
        .execute(
            "INSERT OR REPLACE INTO aesthetic_model(scorer, version, weights, n_pos, n_neg, auc, trained) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![scorer, m.version, blob, m.n_pos, m.n_neg, m.auc.map(|a| a as f64), m.trained],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn load_model(db: &Db, scorer: &str) -> Option<Model> {
    db.conn
        .query_row("SELECT version, weights, n_pos, n_neg, auc, trained FROM aesthetic_model WHERE scorer = ?1", [scorer], |r| {
            let b: Vec<u8> = r.get(1)?;
            Ok(Model {
                version: r.get(0)?,
                weights: b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
                n_pos: r.get(2)?,
                n_neg: r.get(3)?,
                auc: r.get::<_, Option<f64>>(4)?.map(|a| a as f32),
                trained: r.get(5)?,
            })
        })
        .ok()
}

/// Fill the ranks of all scorers and the value of the scorer in use into the rows of the grid.
pub fn fill_ranks(db: &Db, rows: &mut [crate::db::Row]) {
    let all = super::disagreement::AllRanks::load(db);
    if !all.any() {
        return;
    }
    let c = super::choice::Choice::Scorer(super::chosen(db));
    for z in rows {
        z.aesthetic_ranks = all.photo(z.file);
        z.aesthetic = z.aesthetic_ranks.get(c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_from_raw() {
        let raw: HashMap<i64, f32> = [(1, -2.0), (2, 0.0), (3, 1.0), (4, 5.0), (5, 0.0)].into_iter().collect();
        let r = Ranks::from_raw("t", raw);
        assert_eq!(r.get(1), Some(0));
        assert_eq!(r.get(4), Some(100));
        assert_eq!(r.get(2), r.get(5));
        assert!(r.get(3) > r.get(2));
        assert_eq!(r.get(9), None);
        assert_eq!(r.raw_at(100), Some(5.0));
        assert_eq!(r.raw_at(0), Some(-2.0));
        assert_eq!(Ranks::from_raw("t", [(7, 3.0)].into_iter().collect()).get(7), Some(100));
    }

    #[test]
    fn stored_and_cascaded() {
        let dir = std::env::temp_dir().join(format!("graineo-aesth-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, ''); INSERT INTO file(id, folder, name, format, status) VALUES(10, 1, 'a.jpg', 'JPEG', 0), (11, 1, 'b.jpg', 'JPEG', 0);").unwrap();
        save(&db, "s", "v1", "vector:x", &[(10, 0.5), (11, 1.5)]).unwrap();
        assert_eq!(count(&db, "s"), 2);
        assert_eq!(missing_among(&db, "s", "v2", &[10, 11]), vec![10, 11]);
        assert!(missing_among(&db, "s", "v1", &[10, 11]).is_empty());
        // a long list takes the one-query way: the same answer
        let long: Vec<i64> = (0..300).map(|i| if i % 2 == 0 { 10 } else { 100 + i }).collect();
        let want: Vec<i64> = long.iter().copied().filter(|f| *f != 10).collect();
        assert_eq!(missing_among(&db, "s", "v1", &long), want);
        let r = Ranks::load(&db, "s");
        assert_eq!((r.get(10), r.get(11)), (Some(0), Some(100)));
        db.conn.execute_batch("PRAGMA foreign_keys = ON; DELETE FROM file WHERE id = 10;").unwrap();
        assert_eq!(count(&db, "s"), 1);
        let m = Model { version: "1#50".into(), weights: vec![0.5, -1.0], n_pos: 50, n_neg: 250, auc: Some(0.7), trained: 5 };
        save_model(&db, "s", &m).unwrap();
        assert_eq!(load_model(&db, "s"), Some(m));
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
