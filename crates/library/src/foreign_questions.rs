//! Open questions about foreign labels and their answers (API for the interface of stage 2b).
//!
//! A foreign label value that maps to no graineo label without asking (orange, pink, brown, cyan, gray, unknown names;
//! `foreign_label.state` 'ambiguous'/'unmapped') leaves the photo's label as it is and becomes one question per
//! (program, value) – never blocking: the photos are in the library, only their label waits.
//!
//! - [`pending_questions`] / [`pending_question_count`]: what is open (with counts, candidates and example photos);
//! - [`answer`]: the user's choice for a value: a graineo label (remembered, applied), a keyword "Program › value",
//!   only keeping the raw value, or ignoring it. The answer is remembered (`foreign_label_map`), later imports follow it;
//! - [`remap`]: a new choice for a value answered before: only photos whose label is still the one last applied from
//!   it change (a label set in graineo since stays). In blocks of short transactions. It returns every change with
//!   the label before, so the interface can offer one undo step (the library has no shared undo stack for bulk label
//!   changes; the app's own stack takes such a list);
//! - [`distribution`]: counts per foreign value (scan summaries), [`legacy_pink_candidates`]: photos whose sidecar
//!   says "Pink" and whose label is still purple from before 1.9.4 (old behaviour stays; only there the
//!   interface asks).

use std::collections::BTreeMap;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::Db;
use crate::foreign_label_map::{self, Mapping, Program};
use crate::foreign_store::{self, Kept};
use crate::not_in_catalog::with_retry;

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Which foreign labels to look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    Program(Program),
    /// the photos of one takeover (`foreign_origin.run`)
    Run(i64),
}

impl Scope {
    /// SQL condition on `fl` (foreign_label) and its parameter.
    fn sql(self) -> (&'static str, Option<String>) {
        match self {
            Scope::All => ("1", None),
            Scope::Program(p) => ("fl.program = ?1", Some(p.key().to_string())),
            Scope::Run(r) => (
                "EXISTS(SELECT 1 FROM foreign_origin fo WHERE fo.image_id = fl.image_id AND fo.program = fl.program AND fo.catalog_id = fl.catalog_id AND fo.run = ?1)",
                Some(r.to_string()),
            ),
        }
    }
}

/// One open question: a foreign value of a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub program: Program,
    /// the value as stored (first spelling seen)
    pub native: String,
    pub canonical: Option<String>,
    /// photos and virtual copies with it
    pub count: usize,
    /// graineo labels nearest first (empty: no colour fits)
    pub candidates: Vec<u8>,
    /// up to 6 photos to show
    pub example_images: Vec<i64>,
}

/// The user's answer to a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// this graineo label (0 = none), remembered
    Label(u8),
    /// the keyword "Program › value" on the photos, no label
    Keyword,
    /// keep only the raw value, no label
    RememberOnly,
    Ignore,
}

/// Rows of foreign labels in `scope` with the given states: (program, normalized value, raw, canonical, image).
fn rows(conn: &Connection, scope: Scope, states: &str) -> R<Vec<(String, String, Option<String>, i64)>> {
    let (cond, p) = scope.sql();
    let sql = format!("SELECT fl.program, fl.native, fl.canonical, fl.image_id FROM foreign_label fl WHERE fl.state IN ({states}) AND {cond} ORDER BY fl.image_id");
    let mut st = conn.prepare(&sql).map_err(f)?;
    let map = |r: &rusqlite::Row| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
    let v = match p {
        Some(p) => st.query_map([p], map).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>(),
        None => st.query_map([], map).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>(),
    };
    v.map_err(f)
}

/// The open questions in `scope`, most photos first.
pub fn pending_questions(conn: &Connection, scope: Scope) -> R<Vec<Question>> {
    let names = crate::label_names::active();
    let mut by: BTreeMap<(String, String), Question> = BTreeMap::new();
    for (program, native, canonical, image) in rows(conn, scope, "'ambiguous', 'unmapped'")? {
        let Some(p) = Program::from_key(&program) else { continue };
        let q = by.entry((program, foreign_label_map::saved_key(&native))).or_insert_with(|| {
            let candidates = match foreign_label_map::map(p, &native, None, &names) {
                Mapping::Ambiguous { candidates } => candidates,
                _ => Vec::new(),
            };
            Question { program: p, native: native.clone(), canonical: canonical.clone(), count: 0, candidates, example_images: Vec::new() }
        });
        q.count += 1;
        if q.example_images.len() < 6 {
            q.example_images.push(image);
        }
    }
    let mut v: Vec<Question> = by.into_values().collect();
    v.sort_by(|a, b| b.count.cmp(&a.count).then(a.native.cmp(&b.native)));
    Ok(v)
}

/// Open questions in the whole library: (values, photos) – for a notice "N labels need a mapping".
pub fn pending_question_count(conn: &Connection) -> R<(usize, usize)> {
    let qs = pending_questions(conn, Scope::All)?;
    Ok((qs.len(), qs.iter().map(|q| q.count).sum()))
}

/// Counts per foreign value in `scope` (all states): (program, value, canonical, state, count).
pub fn distribution(conn: &Connection, scope: Scope) -> R<Vec<(Program, String, Option<String>, String, usize)>> {
    let (cond, p) = scope.sql();
    let sql = format!("SELECT fl.program, fl.native, fl.canonical, fl.state, count(*) FROM foreign_label fl WHERE {cond} GROUP BY fl.program, fl.native, fl.state ORDER BY count(*) DESC");
    let mut st = conn.prepare(&sql).map_err(f)?;
    let map = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)? as usize));
    let raw = match p {
        Some(p) => st.query_map([p], map).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>(),
        None => st.query_map([], map).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>(),
    }
    .map_err(f)?;
    // spellings of one value counted together
    let mut by: BTreeMap<(String, String, String), (Program, String, Option<String>, String, usize)> = BTreeMap::new();
    for (prog, native, canonical, state, n) in raw {
        let Some(p) = Program::from_key(&prog) else { continue };
        by.entry((prog, foreign_label_map::saved_key(&native), state.clone())).or_insert_with(|| (p, native, canonical, state, 0)).4 += n;
    }
    let mut v: Vec<_> = by.into_values().collect();
    v.sort_by(|a, b| b.4.cmp(&a.4));
    Ok(v)
}

/// Photos whose foreign sidecar says pink and whose label is purple (taken as purple before 1.9.4; that stays, the
/// interface may ask about them).
pub fn legacy_pink_candidates(conn: &Connection) -> R<Vec<i64>> {
    let mut st = conn
        .prepare("SELECT fl.image_id FROM foreign_label fl JOIN image i ON i.id = fl.image_id WHERE fl.catalog_id = '' AND fl.canonical = 'pink' AND fl.state = 'ambiguous' AND i.label = 5 ORDER BY fl.image_id")
        .map_err(f)?;
    let v = st.query_map([], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<Vec<i64>>>().map_err(f)?;
    Ok(v)
}

/// The answer to the one-time question about [`legacy_pink_candidates`]: `None` keeps their purple label, `Some(n)`
/// sets label `n` (0 = none). Either way the photos' pink counts as answered for them (applied = their label now), so
/// they are not asked again; nothing is remembered for other photos. Returns the label changes (one undo step).
pub fn settle_legacy_pink(db: &Db, label: Option<u8>) -> R<Vec<Change>> {
    if label.is_some_and(|n| n > 5) {
        return Err("label out of range".into());
    }
    let ids = legacy_pink_candidates(&db.conn)?;
    let mut out = Vec::new();
    for block in ids.chunks(500) {
        out.extend(with_retry(|| {
            let tx = db.begin_write()?;
            let now = crate::now();
            let mut v = Vec::new();
            for image in block {
                let (old, file): (i64, i64) = tx.query_row("SELECT label, file FROM image WHERE id = ?1", [image], |r| Ok((r.get(0)?, r.get(1)?))).map_err(f)?;
                let new = label.map(i64::from).unwrap_or(old);
                if new != old {
                    tx.execute("UPDATE image SET label = ?2, rating_time = ?3, changed = ?3 WHERE id = ?1", params![image, new, now]).map_err(f)?;
                    crate::store::queue_sidecar(&tx, file)?;
                    v.push((*image, old.clamp(0, 5) as u8, new as u8));
                }
                tx.execute(
                    "UPDATE foreign_label SET state = 'mapped', applied = ?2, updated_at = ?3 WHERE image_id = ?1 AND catalog_id = '' AND canonical = 'pink' AND state = 'ambiguous'",
                    params![image, new, now],
                )
                .map_err(f)?;
            }
            tx.commit().map_err(f)?;
            Ok(v)
        })?);
    }
    Ok(out)
}

/// Name of a foreign value in the keyword (and in the interface) "Program › value": its colour name if it has one (Capture One stores
/// numbers), else the raw text.
pub fn value_name(program: Program, native: &str) -> String {
    // Nikon's 8 is magenta (counted as pink for the mapping, but a name of its own)
    if program == Program::Nikon && native.trim() == "8" {
        return "Magenta".into();
    }
    match foreign_label_map::canonical(program, native) {
        Some(c) if !native.trim().chars().all(|ch| ch.is_alphabetic() || ch == ' ') => {
            let k = c.key();
            k[..1].to_uppercase() + &k[1..]
        }
        _ => native.trim().to_string(),
    }
}

/// Add the keyword "Program › value" to `image` (keeps its other keywords).
pub(crate) fn add_label_keyword(conn: &Connection, image: i64, program: Program, native: &str) -> R<()> {
    let top = crate::keywords::child(conn, None, crate::foreign_import::program_name(program))?;
    let kw = crate::keywords::child(conn, Some(top), &value_name(program, native))?;
    conn.execute("INSERT OR IGNORE INTO image_keyword(image, keyword) VALUES(?1, ?2)", params![image, kw]).map_err(f)?;
    conn.execute("UPDATE image SET keywords_time = ?2 WHERE id = ?1", params![image, crate::now()]).map_err(f)?;
    Ok(())
}

/// The remembered answer for (`program`, `native`), if any.
pub fn saved(conn: &Connection, program: Program, native: &str) -> R<Option<Choice>> {
    if let Some(k) = foreign_store::saved_kept(conn, program, native)? {
        return Ok(Some(match k {
            Kept::AsKeyword => Choice::Keyword,
            Kept::RawOnly => Choice::RememberOnly,
            Kept::Ignored => Choice::Ignore,
        }));
    }
    Ok(foreign_store::saved_choice(conn, program, native)?.map(Choice::Label))
}

/// Remember `choice` for (`program`, `native`) without applying it (answers given before a takeover: the takeover
/// applies them); `None` forgets the answer (the value is asked again).
pub fn remember(conn: &Connection, program: Program, native: &str, choice: Option<Choice>) -> R<()> {
    match choice {
        Some(Choice::Label(n)) => foreign_store::save_choice(conn, program, native, n),
        Some(Choice::Keyword) => foreign_store::save_kept(conn, program, native, Kept::AsKeyword),
        Some(Choice::RememberOnly) => foreign_store::save_kept(conn, program, native, Kept::RawOnly),
        Some(Choice::Ignore) => foreign_store::save_kept(conn, program, native, Kept::Ignored),
        None => conn
            .execute("DELETE FROM foreign_label_map WHERE program = ?1 AND native = ?2", params![program.key(), foreign_label_map::saved_key(native)])
            .map(|_| ())
            .map_err(f),
    }
}

/// Every foreign value in the library with its photos (all states, spellings together): (program, raw value, photos).
pub fn values(conn: &Connection) -> R<Vec<(Program, String, usize)>> {
    let mut by: BTreeMap<(String, String), (Program, String, usize)> = BTreeMap::new();
    for (p, native, _, _, n) in distribution(conn, Scope::All)? {
        by.entry((p.key().to_string(), foreign_label_map::saved_key(&native))).or_insert_with(|| (p, native, 0)).2 += n;
    }
    Ok(by.into_values().collect())
}

/// Undo of [`answer`]/[`remap`]: put the labels of `changes` back where the photo still has the label the change set
/// (a label changed since stays), and mark that label as the one applied from the foreign value. Returns how many
/// photos changed back.
pub fn restore(db: &Db, program: Program, changes: &[Change]) -> R<usize> {
    let mut n = 0;
    for block in changes.chunks(500) {
        n += with_retry(|| {
            let tx = db.begin_write()?;
            let now = crate::now();
            let mut k = 0;
            for (image, before, after) in block {
                let file: Option<i64> = tx
                    .query_row("SELECT file FROM image WHERE id = ?1 AND label = ?2", params![image, i64::from(*after)], |r| r.get(0))
                    .optional()
                    .map_err(f)?;
                let Some(file) = file else { continue };
                tx.execute("UPDATE image SET label = ?2, rating_time = ?3, changed = ?3 WHERE id = ?1", params![image, i64::from(*before), now]).map_err(f)?;
                tx.execute("UPDATE foreign_label SET applied = ?3, updated_at = ?4 WHERE image_id = ?1 AND program = ?2", params![image, program.key(), i64::from(*before), now]).map_err(f)?;
                crate::store::queue_sidecar(&tx, file)?;
                k += 1;
            }
            tx.commit().map_err(f)?;
            Ok(k)
        })?;
    }
    Ok(n)
}

/// A label changed by an answer: (photo, label before, label now).
pub type Change = (i64, u8, u8);

/// Answer the question for (`program`, `native`): remember the choice and apply it to every photo with this value
/// (see [`remap`]). Returns the label changes (for one undo step).
pub fn answer(db: &Db, program: Program, native: &str, choice: Choice) -> R<Vec<Change>> {
    with_retry(|| match choice {
        Choice::Label(n) => foreign_store::save_choice(&db.conn, program, native, n),
        Choice::Keyword => foreign_store::save_kept(&db.conn, program, native, Kept::AsKeyword),
        Choice::RememberOnly => foreign_store::save_kept(&db.conn, program, native, Kept::RawOnly),
        Choice::Ignore => foreign_store::save_kept(&db.conn, program, native, Kept::Ignored),
    })?;
    remap(db, program, native, choice, &|| false)
}

/// Apply `choice` to every photo with the foreign value `native` of `program`, in blocks of 500 (one short
/// transaction each, a pause between, `stop` checked before each block). A label goes only where the photo's label is
/// still the one last applied from the value (or none, when nothing was applied); every row is marked answered.
/// Does not remember the choice (see [`answer`]).
pub fn remap(db: &Db, program: Program, native: &str, choice: Choice, stop: &dyn Fn() -> bool) -> R<Vec<Change>> {
    if let Choice::Label(n) = choice {
        if n > 5 {
            return Err(format!("label {n} out of range"));
        }
    }
    let key = foreign_label_map::saved_key(native);
    let all: Vec<(i64, String, String)> = {
        let mut st = db.conn.prepare("SELECT image_id, catalog_id, native FROM foreign_label WHERE program = ?1 ORDER BY image_id").map_err(f)?;
        let v = st.query_map([program.key()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>().map_err(f)?;
        v
    };
    let rows: Vec<(i64, String)> = all.into_iter().filter(|(_, _, n)| foreign_label_map::saved_key(n) == key).map(|(i, c, _)| (i, c)).collect();
    let mut changes = Vec::new();
    for (n, block) in rows.chunks(500).enumerate() {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if stop() {
            break;
        }
        changes.extend(with_retry(|| remap_block(db, program, native, choice, block))?);
    }
    Ok(changes)
}

fn remap_block(db: &Db, program: Program, native: &str, choice: Choice, block: &[(i64, String)]) -> R<Vec<Change>> {
    let tx = db.begin_write()?;
    let now = crate::now();
    let mut out = Vec::new();
    for (image, catalog) in block {
        let (label, file, applied): (i64, i64, Option<i64>) = tx
            .query_row(
                "SELECT i.label, i.file, fl.applied FROM image i JOIN foreign_label fl ON fl.image_id = i.id WHERE i.id = ?1 AND fl.program = ?2 AND fl.catalog_id = ?3",
                params![image, program.key(), catalog],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(f)?;
        let untouched = label == applied.unwrap_or(0);
        let (state, new_applied) = match choice {
            Choice::Label(t) => {
                if untouched {
                    if label != i64::from(t) {
                        tx.execute("UPDATE image SET label = ?2, rating_time = ?3, changed = ?3 WHERE id = ?1", params![image, i64::from(t), now]).map_err(f)?;
                        crate::store::queue_sidecar(&tx, file)?;
                        out.push((*image, label.clamp(0, 5) as u8, t));
                    }
                    ("mapped", Some(i64::from(t)))
                } else {
                    ("mapped", applied)
                }
            }
            Choice::Keyword => {
                add_label_keyword(&tx, *image, program, native)?;
                crate::store::queue_sidecar(&tx, file)?;
                (Kept::AsKeyword.state(), applied)
            }
            Choice::RememberOnly => (Kept::RawOnly.state(), applied),
            Choice::Ignore => (Kept::Ignored.state(), applied),
        };
        tx.execute(
            "UPDATE foreign_label SET state = ?4, applied = ?5, updated_at = ?6 WHERE image_id = ?1 AND program = ?2 AND catalog_id = ?3",
            params![image, program.key(), catalog, state, new_applied, now],
        )
        .map_err(f)?;
    }
    tx.commit().map_err(f)?;
    Ok(out)
}
