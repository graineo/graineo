//! The lasting history of imports: every run of kind 'import' or 'folder' (see [`crate::folder_model::claim_run`]) with
//! its source, time, number of photos and – for copying and moving imports – what makes the source safe to wipe:
//! every file copied and verified (SHA-256), a second verified copy when one was asked for. The safety facts are kept
//! in the run's `report` (JSON, English keys) when the import ends, so they stay after a restart.

use rusqlite::params;
use serde_json::json;

use crate::db::Db;

/// What an ended import says about the safety of its source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Safety {
    /// "copy", "move" or "inplace"
    pub mode: String,
    /// photos copied (each file compared with the source after writing)
    pub verified: usize,
    /// a second copy was asked for
    pub second_copy: bool,
    /// photos with a verified second copy
    pub second_verified: usize,
    /// photos that failed (the source must not be wiped)
    pub errors: usize,
}

impl Safety {
    /// Copies are in the library and verified; nothing failed.
    pub fn copies_ok(&self) -> bool {
        self.mode != "inplace" && self.verified > 0 && self.errors == 0
    }

    /// The source (card) may be formatted: verified copies, and the second copy where one was asked for.
    pub fn source_may_be_wiped(&self) -> bool {
        self.copies_ok() && (!self.second_copy || self.second_verified >= self.verified)
    }

    fn json(&self) -> serde_json::Value {
        json!({ "mode": self.mode, "verified": self.verified, "secondCopy": self.second_copy, "secondVerified": self.second_verified, "errors": self.errors })
    }

    fn from_json(v: &serde_json::Value) -> Option<Safety> {
        let mode = v["mode"].as_str()?.to_string();
        let n = |k: &str| v[k].as_u64().unwrap_or(0) as usize;
        Some(Safety { mode, verified: n("verified"), second_copy: v["secondCopy"].as_bool().unwrap_or(false), second_verified: n("secondVerified"), errors: n("errors") })
    }
}

/// One import of the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRow {
    pub id: i64,
    /// seconds since 1970
    pub started: i64,
    /// the folder or card the photos came from ("" when unknown)
    pub source: String,
    pub photos: usize,
    /// `None` for runs without safety facts (in place, older imports)
    pub safety: Option<Safety>,
}

/// Keep the safety facts of the import `run` (merged into its report; the other keys stay).
pub fn record_safety(db: &Db, run: i64, safety: &Safety) {
    let old: Option<String> = db.conn.query_row("SELECT report FROM run WHERE id = ?1", [run], |r| r.get(0)).ok().flatten();
    let mut report = old.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).filter(|v| v.is_object()).unwrap_or_else(|| json!({}));
    report["safety"] = safety.json();
    let r = crate::not_in_catalog::with_retry(|| db.conn.execute("UPDATE run SET report = ?2 WHERE id = ?1", params![run, report.to_string()]).map(|_| ()).map_err(|e| e.to_string()));
    if let Err(e) = r {
        eprintln!("import: safety of run {run} not kept: {e}");
    }
}

/// The newest `limit` imports, newest first. Runs without photos are left out.
pub fn list(db: &Db, limit: usize) -> Vec<RunRow> {
    let Ok(mut st) = db.conn.prepare(
        "SELECT r.id, r.started, COALESCE(r.source, ''), (SELECT count(*) FROM image i WHERE i.run = r.id), r.report \
         FROM run r WHERE r.kind IN ('import', 'folder') AND r.added > 0 ORDER BY r.id DESC LIMIT ?1",
    ) else {
        return Vec::new();
    };
    let rows = st.query_map([limit as i64], |r| {
        let report: Option<String> = r.get(4)?;
        let safety = report.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| Safety::from_json(&v["safety"]));
        Ok(RunRow { id: r.get(0)?, started: r.get(1)?, source: r.get(2)?, photos: r.get::<_, i64>(3)? as usize, safety })
    });
    rows.map(|it| it.filter_map(|x| x.ok()).filter(|r| r.photos > 0).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_is_kept_with_the_run_and_read_back() {
        let dir = std::env::temp_dir().join(format!("graineo-import-runs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        let run = db.new_run("import", "/Volumes/SIGMA/DCIM").unwrap();
        db.conn.execute("INSERT INTO run(kind, source, started, added) VALUES('sync', '', 1, 5)", []).unwrap();
        db.finish_run(run, 3, "{\"x\":1}").unwrap();
        let s = Safety { mode: "copy".into(), verified: 3, second_copy: true, second_verified: 3, errors: 0 };
        record_safety(&db, run, &s);
        // no photos in the run: not listed
        assert!(list(&db, 10).is_empty());
        let report: String = db.conn.query_row("SELECT report FROM run WHERE id = ?1", [run], |r| r.get(0)).unwrap();
        assert!(report.contains("\"x\":1") && report.contains("secondVerified"), "{report}");
        assert_eq!(Safety::from_json(&serde_json::from_str::<serde_json::Value>(&report).unwrap()["safety"]), Some(s.clone()));
        assert!(s.source_may_be_wiped());
        let mut half = s.clone();
        half.second_verified = 2;
        assert!(half.copies_ok() && !half.source_may_be_wiped(), "a missing second copy keeps the card unsafe");
        assert!(!Safety { mode: "inplace".into(), verified: 9, ..Default::default() }.copies_ok());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
