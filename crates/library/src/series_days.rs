//! Which capture days the series detection still has to look at.
//!
//! Every day the grouping knows has a row in `stack_day_state` with the version it was grouped with. A change of a photo
//! that matters for the grouping marks its day there ([`CHANGED`]), in the transaction of the change: by temporary
//! triggers of every connection to the library ([`watch`]), so no code that writes can forget it and nothing is lost
//! when the program ends. A pass reads the few marked days ([`open`]) instead of the photos of the whole library.
//!
//! The triggers belong to the connection, not to the file: its format does not change, and an older version of graineo
//! takes a marked day for one of another grouping version and groups it again.

use crate::series::ALGO;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

type R<T> = Result<T, String>;

fn e(x: rusqlite::Error) -> String {
    x.to_string()
}

/// A photo of the day changed since it was grouped (the fingerprint of then is kept; 0: group it in any case).
const CHANGED: i64 = 0;
/// Grouped although some photos were not complete (no preview for a long time): looked at again in each pass, grouped
/// again when something came.
const INCOMPLETE: i64 = -1;
/// Row for the library as a whole: photos left it or a stack, stacks may have too few members.
const STACKS: &str = "";
/// `info` key: all days were looked at since the changes are noted (absent: first run, or a new library).
const NOTED: &str = "series_days_noted";

/// Note the changed days from now on (this connection).
pub(crate) fn watch(conn: &Connection) -> rusqlite::Result<()> {
    // two statements instead of an upsert: the conflict rule of the statement that fires a trigger would replace it
    let mark = |days: &str, set: &str| {
        format!(
            "UPDATE stack_day_state SET algo = {CHANGED}{set} WHERE day IN ({days});
             INSERT INTO stack_day_state(day, fingerprint, algo) SELECT day, 0, {CHANGED} FROM ({days}) WHERE day NOT IN (SELECT day FROM stack_day_state);"
        )
    };
    let day = |time: &str| format!("SELECT substr({time}, 1, 10) AS day WHERE {time} IS NOT NULL");
    let of_file = |id: &str| format!("SELECT substr(capture_time, 1, 10) AS day FROM file WHERE id = {id} AND capture_time IS NOT NULL");
    let of_image = |id: &str| format!("SELECT substr(d.capture_time, 1, 10) AS day FROM image b JOIN file d ON d.id = b.file WHERE b.id = {id} AND d.capture_time IS NOT NULL");
    let stacks = mark(&format!("SELECT '{STACKS}' AS day"), "");
    conn.execute_batch(&format!(
        "CREATE TEMP TRIGGER IF NOT EXISTS days_file AFTER UPDATE OF capture_time, folder, camera, aperture, time, status, mtime ON main.file
         WHEN (OLD.capture_time IS NOT NEW.capture_time OR OLD.folder <> NEW.folder OR OLD.camera IS NOT NEW.camera
               OR (OLD.aperture IS NULL) <> (NEW.aperture IS NULL) OR (OLD.time IS NULL) <> (NEW.time IS NULL)
               OR (OLD.status IN (3, 4)) <> (NEW.status IN (3, 4)) OR OLD.mtime IS NOT NEW.mtime)
              AND NEW.id NOT IN (SELECT file FROM exported_file)
         BEGIN {old_day} {new_day} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_file_hidden AFTER UPDATE OF status ON main.file WHEN NEW.status = 4 AND OLD.status <> 4
         BEGIN {stacks} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_file_gone AFTER DELETE ON main.file BEGIN {old_day} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_image AFTER INSERT ON main.image WHEN NEW.copy IS NULL BEGIN {new_file} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_image_gone AFTER DELETE ON main.image WHEN OLD.copy IS NULL BEGIN {old_file} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_signature AFTER INSERT ON main.image_quality WHEN NEW.signature IS NOT NULL AND {photo} BEGIN {new_file} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_signature_set AFTER UPDATE OF signature ON main.image_quality
         WHEN (OLD.signature IS NULL) <> (NEW.signature IS NULL) BEGIN {new_file} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_vector AFTER INSERT ON main.image_vector WHEN {photo} BEGIN {new_file} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_vector_gone AFTER DELETE ON main.image_vector BEGIN {old_file} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_stacked AFTER INSERT ON main.stack_image BEGIN {new_image} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_restacked AFTER UPDATE OF stack, pinned ON main.stack_image
         WHEN OLD.stack <> NEW.stack OR OLD.pinned <> NEW.pinned BEGIN {new_image} {stacks} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_unstacked AFTER DELETE ON main.stack_image BEGIN {old_image} {stacks} END;
         CREATE TEMP TRIGGER IF NOT EXISTS days_stack_fixed AFTER UPDATE OF origin, reviewed ON main.stack
         WHEN OLD.origin <> NEW.origin OR (OLD.reviewed IS NULL) <> (NEW.reviewed IS NULL) BEGIN {members} END;",
        // (an export of a photo is no reason to search its day again)
        photo = "NEW.file NOT IN (SELECT file FROM exported_file)",
        old_day = mark(&day("OLD.capture_time"), ""),
        new_day = mark(&day("NEW.capture_time"), ""),
        new_file = mark(&of_file("NEW.file"), ""),
        old_file = mark(&of_file("OLD.file"), ""),
        new_image = mark(&of_image("NEW.image"), ", fingerprint = 0"),
        old_image = mark(&of_image("OLD.image"), ", fingerprint = 0"),
        members = mark("SELECT DISTINCT substr(d.capture_time, 1, 10) AS day FROM stack_image si JOIN image b ON b.id = si.image JOIN file d ON d.id = b.file WHERE si.stack = NEW.id AND d.capture_time IS NOT NULL", ", fingerprint = 0"),
    ))
}

/// The days to look at.
#[derive(Clone, Debug, Default)]
pub struct Open {
    /// every day of the library (first run, or ordered): `days` is not complete
    pub all: bool,
    /// the marked days, sorted
    pub days: Vec<String>,
    /// stacks may have lost members
    pub stacks: bool,
}

impl Open {
    pub fn is_empty(&self) -> bool {
        !self.all && self.days.is_empty() && !self.stacks
    }

    /// The days as a filter of a query (JSON list; `None`: every day).
    pub(crate) fn filter(&self) -> Option<String> {
        (!self.all).then(|| serde_json::json!(self.days).to_string())
    }
}

/// The days that changed since they were grouped. Reads one short row per capture day, no photo.
pub fn open(conn: &Connection) -> R<Open> {
    let all = conn.query_row("SELECT 1 FROM info WHERE name = ?1", [NOTED], |_| Ok(())).optional().map_err(e)?.is_none();
    let mut st = conn.prepare_cached("SELECT day FROM stack_day_state WHERE algo <> ?1 ORDER BY day").map_err(e)?;
    let mut days: Vec<String> = st.query_map([ALGO], |r| r.get(0)).map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
    let n = days.len();
    days.retain(|d| d != STACKS);
    Ok(Open { all, stacks: all || days.len() < n, days })
}

/// State of the days at their last grouping: fingerprint, and whether it is up to date apart from photos that were not
/// complete then.
pub(crate) fn states(conn: &Connection) -> R<HashMap<String, State>> {
    let mut st = conn.prepare_cached("SELECT day, fingerprint, algo FROM stack_day_state WHERE day <> ?1").map_err(e)?;
    let v = st.query_map([STACKS], |r| Ok((r.get::<_, String>(0)?, State { print: r.get(1)?, algo: r.get(2)? }))).map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
    Ok(v)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct State {
    print: i64,
    algo: i64,
}

impl State {
    /// Were the same photos grouped the same way already?
    pub fn grouped(&self, print: i64) -> bool {
        self.print == print && [ALGO, CHANGED, INCOMPLETE].contains(&self.algo)
    }

    /// The row says so as well: nothing to write.
    pub fn is_noted(&self, complete: bool) -> bool {
        self.algo == if complete { ALGO } else { INCOMPLETE }
    }
}

/// The day was grouped with this fingerprint (last in its transaction: writing the stacks marks it as changed).
pub(crate) fn grouped(tx: &Connection, day: &str, print: i64, complete: bool) -> R<()> {
    tx.execute(
        "INSERT INTO stack_day_state(day, fingerprint, algo) VALUES(?1, ?2, ?3) ON CONFLICT(day) DO UPDATE SET fingerprint = excluded.fingerprint, algo = excluded.algo",
        params![day, print, if complete { ALGO } else { INCOMPLETE }],
    )
    .map(|_| ())
    .map_err(e)
}

/// Look at the days of these images in the next pass, whatever their fingerprint says.
pub(crate) fn mark_days_of(conn: &Connection, images: &[i64]) -> R<()> {
    let mut st = conn
        .prepare_cached(&format!(
            "INSERT INTO stack_day_state(day, fingerprint, algo)
             SELECT substr(d.capture_time, 1, 10), 0, {CHANGED} FROM image b JOIN file d ON d.id = b.file WHERE b.id = ?1 AND d.capture_time IS NOT NULL
             ON CONFLICT(day) DO UPDATE SET fingerprint = 0, algo = {CHANGED}"
        ))
        .map_err(e)?;
    for i in images {
        st.execute([i]).map_err(e)?;
    }
    Ok(())
}

/// Days left for later are marked, also when they had no row yet.
pub(crate) fn wait_for(tx: &Connection, days: &[&str]) -> R<()> {
    let mut st = tx.prepare_cached(&format!("INSERT INTO stack_day_state(day, fingerprint, algo) VALUES(?1, 0, {CHANGED}) ON CONFLICT(day) DO UPDATE SET algo = {CHANGED}")).map_err(e)?;
    for d in days {
        st.execute([d]).map_err(e)?;
    }
    Ok(())
}

pub(crate) fn forget(tx: &Connection, day: &str) -> R<()> {
    tx.execute("DELETE FROM stack_day_state WHERE day = ?1", [day]).map(|_| ()).map_err(e)
}

/// The stacks were checked for lost members (last in that transaction).
pub(crate) fn stacks_checked(tx: &Connection) -> R<()> {
    forget(tx, STACKS)
}

/// Every day was looked at: from now on the marks are complete.
pub(crate) fn all_seen(tx: &Connection) -> R<()> {
    tx.execute("INSERT OR IGNORE INTO info(name, value) VALUES(?1, '1')", [NOTED]).map(|_| ()).map_err(e)
}

/// Run `work`, which stacks an export with its original: that is no reason to search the day again.
pub(crate) fn unchanged<T>(tx: &Connection, image: i64, work: impl FnOnce() -> R<T>) -> R<T> {
    const ROW: &str = "SELECT day, fingerprint, algo FROM stack_day_state WHERE day = (SELECT substr(d.capture_time, 1, 10) FROM image b JOIN file d ON d.id = b.file WHERE b.id = ?1)";
    let before: Option<(String, i64, i64)> = tx.query_row(ROW, [image], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().map_err(e)?;
    let out = work()?;
    if let Some((day, print, algo)) = before {
        tx.execute("UPDATE stack_day_state SET fingerprint = ?2, algo = ?3 WHERE day = ?1", params![day, print, algo]).map_err(e)?;
    }
    Ok(out)
}
