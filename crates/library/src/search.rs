//! Search in the library: full-text index (SQLite FTS5), query language, evaluation,
//! highlighting and translation of Lightroom smart collections.
//!
//! **Index** (one document per image, rowid = image ID): file name, folder, camera, lens,
//! caption, name of the virtual copy, keywords including parent terms, AI keywords,
//! AI scene and reasoning, collection names. Two tables:
//! - `search_word`: word stems (own simple German stems, umlauts folded, ß → ss),
//!   queried as prefix – "Wände" → `wand*` finds Wand, Wände, Wandfarbe.
//! - `search_trigram`: trigrams over the folded text – finds word parts in compounds
//!   ("schimmel" in "Wandschimmel"), only for search words of 5 characters or more (shorter ones would be too imprecise).
//! - Typos: if there is no hit, stems from the vocabulary with edit distance 1
//!   (from 8 characters 2) are used.
//!
//! **Syntax** (one field): words = AND; `a | b` or `a ODER b`; `-word` = NOT; `"Phrase"`;
//! `wand*` = prefix; fields `lens:` `camera:` `aperture:<=2.8` `focal:20-35` `iso:>=1600`
//! `shutter:<=1/60` `year:2021` `date:>2009-07-24` `keyword:` `folder:` `rating:>=3` `format:`
//! `label:rot` `flag:markiert` `ai:gut` `name:`, `person:` `place:` (keywords below "Orte"/"Places") `album:`
//! `date:<30d` (in the last 30 days) `month:7` `day:15` `weekday:sa` `time:abend`, plus `no:keyword` / `has:keyword` and `no:person` / `has:person`.
//! Every field also has a short form and second names (former German names, other languages), see
//! [`crate::search_fields`]; inside, only the English base form is used.

use std::collections::{HashMap, HashSet};
use sysdirs::clock::Instant;

use rusqlite::params;

use crate::db::{Db, Row};

// ───────────────────────────────────────────── Normalizing

/// Lower case, umlauts folded (ä → a), ß → ss, other accents removed.
pub fn fold_text(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let mut out = String::with_capacity(s.len());
    for c in s.nfd() {
        match c {
            'ß' => out.push_str("ss"),
            '\u{300}'..='\u{36f}' => {}
            c => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Very simple German stem (on the folded word): strip common endings, stem ≥ 4 characters.
pub fn root(w: &str) -> String {
    for suffix in ["ungen", "heiten", "keiten", "ung", "heit", "keit", "ern", "en", "er", "es", "em", "e", "n", "s"] {
        if let Some(st) = w.strip_suffix(suffix) {
            if st.chars().count() >= 4 {
                return st.to_string();
            }
        }
    }
    w.to_string()
}

/// Words (letters/digits) of a text, folded.
pub fn words(s: &str) -> Vec<String> {
    fold_text(s).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

fn fts_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

// ───────────────────────────────────────────── Index

/// The words the file (and the last Lightroom import) gave for a photo, without those of the fields the user emptied
/// (`crate::text_fields::Own::Cleared`). The stored text no longer says which field a word came from, so the words of
/// the emptied values go and the file's other fields are added again.
fn without_emptied(c: &rusqlite::Connection, image: i64, text: &str) -> String {
    use crate::meta_fields::{by_key, FieldId as F};
    let cleared = crate::text_fields::values(c, image).cleared;
    let mut gone: HashSet<String> = HashSet::new();
    let mut kept = String::new();
    let rows = |sql: &str| -> Vec<(String, String)> {
        c.prepare_cached(sql).and_then(|mut st| st.query_map([image], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect())).unwrap_or_default()
    };
    for (key, v) in rows("SELECT t.key, t.value FROM file_text t JOIN image i ON i.file = t.file WHERE i.id = ?1") {
        match by_key(&key) {
            Some(id) if cleared.contains(&id) => gone.extend(words(&v)),
            Some(F::CameraSerial | F::LensSerial | F::Software | F::DateCreated) | None => {}
            Some(_) => {
                kept.push(' ');
                kept.push_str(&v);
            }
        }
    }
    if cleared.contains(&F::Title) {
        // the import puts Lightroom's title among the search words
        for (_, v) in rows("SELECT s.kind, s.value FROM lr_import_state s JOIN image i ON i.lr_id = s.lr_id WHERE i.id = ?1 AND s.kind = 'title'") {
            gone.extend(words(&v));
        }
    }
    let mut out = words(text).into_iter().filter(|w| !gone.contains(w)).collect::<Vec<_>>().join(" ");
    out.push_str(&kept);
    out
}

/// Texts of the index: image → all words (file name, folder, camera, …, keywords with parent terms, collections).
/// `only`: only this image (for the small update after a change), otherwise all.
fn index_texts(c: &rusqlite::Connection, only: Option<&[i64]>) -> Result<HashMap<i64, String>, String> {
    let f = |e: rusqlite::Error| e.to_string();
    // `only` are numbers, not text: safe to put into the statement (and the primary key is used)
    let (w_image, w_bs, w_sb) = match only {
        Some(ids) => {
            let l = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            (format!(" WHERE b.id IN ({l})"), format!(" WHERE image IN ({l})"), format!(" WHERE sb.image IN ({l})"))
        }
        None => (String::new(), String::new(), String::new()),
    };
    // keywords with all parent terms
    let sw: HashMap<i64, (String, Option<i64>)> = {
        let mut st = c.prepare("SELECT id, name, parent FROM keyword").map_err(f)?;
        let r = st.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
        r
    };
    let chain = |mut id: i64| -> String {
        let mut v = Vec::new();
        for _ in 0..20 {
            let Some((n, e)) = sw.get(&id) else { break };
            v.push(n.as_str());
            match e {
                Some(p) => id = *p,
                None => break,
            }
        }
        v.join(" ")
    };
    let mut texts: HashMap<i64, String> = HashMap::new();
    {
        let mut st = c
            .prepare(&format!(
                "SELECT b.id, d.name, st.name || ' ' || o.path, coalesce(d.camera,''), coalesce(d.lens,''), coalesce(b.caption,''), coalesce(b.copy,''), d.format,
                        coalesce(b.lr_text,'') || ' ' || coalesce(d.textmeta,''),
                        coalesce(b.copyright,'') || ' ' ||
                        coalesce((SELECT m.title FROM image_meta m WHERE m.image = b.id),'') || ' ' ||
                        coalesce((SELECT group_concat(x.value, ' ') FROM image_field x WHERE x.image = b.id),''),
                        coalesce((SELECT group_concat(coalesce(k.keywords,'') || ' ' || coalesce(k.scene,'') || ' ' || coalesce(k.reason,''), ' ') FROM ai k WHERE k.file = d.id), ''),
                        coalesce((SELECT p.name FROM place p WHERE p.file = d.id), ''),
                        coalesce(b.caption = '', 0) OR coalesce(b.copyright = '', 0) OR EXISTS(SELECT 1 FROM image_meta m WHERE m.image = b.id AND m.title = '')
                            OR EXISTS(SELECT 1 FROM image_field x WHERE x.image = b.id AND x.value = '')
                 FROM image b JOIN file d ON d.id=b.file JOIN folder o ON o.id=d.folder JOIN root_folder st ON st.id=o.root{w_image}"
            ))
            .map_err(f)?;
        let mut rows = st.query([]).map_err(f)?;
        while let Some(r) = rows.next().map_err(f)? {
            let (image, emptied): (i64, bool) = (r.get(0).map_err(f)?, r.get(12).map_err(f)?);
            let mut t = String::new();
            for i in 1..12 {
                let v: String = r.get(i).map_err(f)?;
                // column 8: what the file and Lightroom say
                t.push_str(&if emptied && i == 8 { without_emptied(c, image, &v) } else { v });
                t.push(' ');
            }
            texts.insert(image, t);
        }
    }
    {
        let mut st = c.prepare(&format!("SELECT image, keyword FROM image_keyword{w_bs}")).map_err(f)?;
        let mut rows = st.query([]).map_err(f)?;
        let mut cache: HashMap<i64, String> = HashMap::new();
        while let Some(r) = rows.next().map_err(f)? {
            let (b, s): (i64, i64) = (r.get(0).map_err(f)?, r.get(1).map_err(f)?);
            let k = cache.entry(s).or_insert_with(|| chain(s)).clone();
            if let Some(t) = texts.get_mut(&b) {
                t.push_str(&k);
                t.push(' ');
            }
        }
    }
    {
        let mut st = c.prepare(&format!("SELECT sb.image, s.name FROM collection_image sb JOIN collection s ON s.id=sb.collection{w_sb}")).map_err(f)?;
        let mut rows = st.query([]).map_err(f)?;
        while let Some(r) = rows.next().map_err(f)? {
            let (b, n): (i64, String) = (r.get(0).map_err(f)?, r.get(1).map_err(f)?);
            if let Some(t) = texts.get_mut(&b) {
                t.push_str(&n);
                t.push(' ');
            }
        }
    }
    Ok(texts)
}

/// The two index columns of a text: stems (`search_word`) and folded words (`search_trigram`). Every word stays in its
/// place: phrases ("Christa M") are searched as words in sequence, so words must not be dropped when they occur
/// earlier in the text (formerly a single "t" vanished this way and the phrase found nothing).
fn index_columns(t: &str) -> (String, String) {
    let ws = words(t);
    (ws.iter().map(|x| root(x)).collect::<Vec<_>>().join(" "), ws.join(" "))
}

/// Rebuild the full-text index completely. Returns: (documents, milliseconds).
///
/// Every image is written anew in short blocks ([`update_blocks`]), each entry replaced in one piece: a search during the
/// rebuild finds every photo by its old or its new texts, and the user's writes (stars, flags) never wait long. An index
/// that is not there yet (first start, restored backup) counts as there only at the end.
pub fn build_index(db: &Db) -> Result<(usize, u128), String> {
    let f = |e: rusqlite::Error| e.to_string();
    let t = Instant::now();
    let images: Vec<i64> = {
        let mut st = db.conn.prepare("SELECT id FROM image ORDER BY id").map_err(f)?;
        let r = st.query_map([], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
        r
    };
    // blocks without automatic merging (restored on every way out); merged once below
    let automerge_off = AutomergeOff::new(db);
    update_blocks(db, &images, BUILD_BLOCK)?;
    update_blocks(db, &entries_without_image(db)?, BUILD_BLOCK)?;
    drop(automerge_off);
    // merge the segments into one (fast searches; a few hundred ms for 25 000 images)
    merge_segments(db, "search_word", "search_word")?;
    merge_segments(db, "search_trigram", "search_trigram")?;
    let _ = db.set_info(CHECKED_UP_TO, "0");
    let _ = db.set_info("search_index", &crate::now().to_string());
    Ok((images.len(), t.elapsed().as_millis()))
}

/// Images per transaction while the whole index is built ([`build_index`]).
const BUILD_BLOCK: usize = 2000;

/// Time one transaction of the background index work may take ([`build_index`], [`update_images_in`]): longer than an
/// ordinary block ([`crate::write_priority::BLOCK_BUDGET`]) because every transaction leaves an FTS segment (see
/// [`UPDATE_BLOCK`]); a write of the user waits for one such block at most.
const FTS_BLOCK_BUDGET: std::time::Duration = std::time::Duration::from_millis(60);
/// Images added between two looks at the clock.
const FTS_STEP: usize = 16;

/// Pages of one merge step: a step cannot be interrupted, a write of the user waits for it.
const MERGE_PAGES: u32 = 64;

/// Merge all segments of an FTS table into one, in small steps (`merge` command, [`MERGE_PAGES`] pages each, every step its own
/// short write) instead of one `optimize` that holds the write lock for seconds.
fn merge_segments(db: &Db, table: &str, column: &str) -> Result<(), String> {
    let f = |e: rusqlite::Error| e.to_string();
    for _ in 0..100_000 {
        let before = db.conn.total_changes();
        db.conn.execute(&format!("INSERT INTO {table}({column}, rank) VALUES('merge', {MERGE_PAGES})"), []).map_err(f)?;
        if db.conn.total_changes() - before < 2 {
            break;
        }
    }
    Ok(())
}

/// Images per transaction of an incremental update ([`update_images`]). Measured with 25 000 synthetic photos
/// (1.9.0): blocks of 100 kept every lock ≤ 1.2 s but wrote 800 MB (each block leaves an FTS segment, the automatic
/// merging rewrites them again and again); larger blocks write far less, see CHANGELOG 1.9.0.
pub const UPDATE_BLOCK: usize = 1000;

fn insert_rows<'a>(c: &rusqlite::Connection, rows: impl Iterator<Item = (i64, &'a str)>) -> Result<(), String> {
    let f = |e: rusqlite::Error| e.to_string();
    let mut w = c.prepare_cached("INSERT INTO search_word(rowid, text) VALUES(?1, ?2)").map_err(f)?;
    let mut tr = c.prepare_cached("INSERT INTO search_trigram(rowid, text) VALUES(?1, ?2)").map_err(f)?;
    for (b, t) in rows {
        let (stems, raw) = index_columns(t);
        w.execute(params![b, stems]).map_err(f)?;
        tr.execute(params![b, raw]).map_err(f)?;
    }
    Ok(())
}

/// Bring the index entries of these images up to date in blocks of [`UPDATE_BLOCK`] (one short transaction each).
/// Does nothing as long as there is no index. Returns the number of images updated.
pub fn update_images(db: &Db, images: &[i64]) -> Result<usize, String> {
    update_images_in(db, images, UPDATE_BLOCK)
}

/// [`update_images`] with its own block size (measurements).
pub fn update_images_in(db: &Db, images: &[i64], block: usize) -> Result<usize, String> {
    if images.is_empty() || db.info("search_index").is_none() {
        return Ok(0);
    }
    let block = block.max(1);
    // a large update: no automatic merging between the blocks (it rewrites the segments again and again, the
    // write volume of 1.9.0); the segments are merged once at the end, in small steps
    let merge_after = images.len() > MERGE_AFTER_IMAGES;
    let automerge_off = merge_after.then(|| AutomergeOff::new(db));
    let r = update_blocks(db, images, block);
    drop(automerge_off);
    if merge_after {
        merge_segments(db, "search_word", "search_word")?;
        merge_segments(db, "search_trigram", "search_trigram")?;
    }
    r
}

/// Updates of more images than this merge the FTS segments at the end instead of while writing.
const MERGE_AFTER_IMAGES: usize = 1000;
/// FTS5's own default of `automerge`.
const AUTOMERGE_DEFAULT: i64 = 4;

/// Automatic merging of the FTS segments is off as long as this lives (the setting is stored in the index, so it is
/// put back on every way out, also on an error).
struct AutomergeOff<'a>(&'a Db);

impl<'a> AutomergeOff<'a> {
    fn new(db: &'a Db) -> Self {
        set_automerge(db, 0);
        Self(db)
    }
}

impl Drop for AutomergeOff<'_> {
    fn drop(&mut self) {
        set_automerge(self.0, AUTOMERGE_DEFAULT);
    }
}

fn set_automerge(db: &Db, n: i64) {
    for t in ["search_word", "search_trigram"] {
        let _ = db.conn.execute(&format!("INSERT INTO {t}({t}, rank) VALUES('automerge', ?1)"), [n]);
    }
}

fn update_blocks(db: &Db, images: &[i64], block: usize) -> Result<usize, String> {
    let f = |e: rusqlite::Error| e.to_string();
    let mut at = 0;
    while at < images.len() {
        at += db.write_block(|tx, timer| -> Result<usize, String> {
            let mut n = 0;
            while at + n < images.len() && n < block {
                let end = (at + n + FTS_STEP).min(images.len()).min(at + block);
                let chunk = &images[at + n..end];
                let texts = index_texts(tx, Some(chunk))?;
                let list = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                tx.execute(&format!("DELETE FROM search_word WHERE rowid IN ({list})"), []).map_err(f)?;
                tx.execute(&format!("DELETE FROM search_trigram WHERE rowid IN ({list})"), []).map_err(f)?;
                insert_rows(tx, chunk.iter().filter_map(|b| texts.get(b).map(|t| (*b, t.as_str()))))?;
                n = end - at;
                if timer.expired_after(FTS_BLOCK_BUDGET) {
                    break;
                }
            }
            Ok(n)
        })?;
    }
    Ok(images.len())
}

/// Entries whose image is gone (looks only at the index's own row tables, see [`update_missing`]).
fn entries_without_image(db: &Db) -> Result<Vec<i64>, String> {
    let f = |e: rusqlite::Error| e.to_string();
    let mut st = db
        .conn
        .prepare(
            "SELECT id FROM search_word_docsize s WHERE NOT EXISTS (SELECT 1 FROM image i WHERE i.id = s.id)
             UNION SELECT id FROM search_trigram_docsize s WHERE NOT EXISTS (SELECT 1 FROM image i WHERE i.id = s.id)",
        )
        .map_err(f)?;
    let r = st.query_map([], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
    Ok(r)
}

/// `info` keys of [`update_missing`]: every image up to this id was compared with the index; when the whole library was
/// last compared with it (seconds since 1970).
const CHECKED_UP_TO: &str = "search_checked_image";
const COMPARED: &str = "search_compared";
/// The whole library is compared with the index this often: finds what no change announced (an entry lost by an error,
/// entries of images that went by another way than [`forget`]).
const COMPARE_EVERY_S: i64 = 24 * 3600;

/// Add the images the index does not hold yet (new photos of an import or sync); once a day, and after
/// [`compare_soon`], compare the whole library with the index in both directions. Ordinarily looks only at images newer
/// than the last look. Searching only reads (the index's own `…_docsize` tables: one small row per entry, no texts);
/// writing goes by row in blocks, each row looked at again ([`update_images`]). Returns the number of images added.
pub fn update_missing(db: &Db) -> Result<usize, String> {
    // (the comparison reads much: not beside a job of the user)
    add_missing(db, crate::upkeep::job_running().is_none())
}

fn add_missing(db: &Db, may_compare: bool) -> Result<usize, String> {
    let f = |e: rusqlite::Error| e.to_string();
    if db.info("search_index").is_none() {
        return Ok(0);
    }
    let ids = |sql: &str, from: i64| -> Result<Vec<i64>, String> {
        let mut st = db.conn.prepare(sql).map_err(f)?;
        let r = st.query_map([from], |r| r.get(0)).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
        Ok(r)
    };
    let number = |key: &str| db.info(key).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let checked = number(CHECKED_UP_TO);
    let newest: i64 = db.conn.query_row("SELECT coalesce(max(id), 0) FROM image", [], |r| r.get(0)).map_err(f)?;
    let now = crate::now();
    let compare = now - number(COMPARED) >= COMPARE_EVERY_S && may_compare;
    if compare {
        // "being compared": a request that comes in meanwhile ([`compare_soon`]) removes it and stays open
        db.set_info(COMPARED, "0").map_err(f)?;
    }
    let missing = ids(
        "SELECT id FROM image WHERE id > ?1 AND (NOT EXISTS (SELECT 1 FROM search_word_docsize s WHERE s.id = image.id)
           OR NOT EXISTS (SELECT 1 FROM search_trigram_docsize s WHERE s.id = image.id)) ORDER BY id",
        if compare { i64::MIN } else { checked },
    )?;
    if compare {
        // (an image that is gone has no texts: only its entries are deleted)
        update_images(db, &entries_without_image(db)?)?;
    }
    let n = update_images(db, &missing)?;
    if newest != checked {
        db.set_info(CHECKED_UP_TO, &newest.to_string()).map_err(f)?;
    }
    if compare {
        db.update_info(COMPARED, |v| v.is_some().then(|| now.to_string())).map_err(f)?;
    }
    Ok(n)
}

/// Images came back under their old ids (⌘Z of a removal): the next [`update_missing`] compares everything.
pub(crate) fn compare_soon(tx: &rusqlite::Connection) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM info WHERE name = ?1", [COMPARED]).map(|_| ())
}

/// Images about to be deleted (in the transaction `tx`; a virtual copy alone, an original with all its images): their
/// index entries go with them. A long list is left to [`update_missing`], so that deleting stays quick.
pub(crate) fn forget(tx: &rusqlite::Connection, images: impl Iterator<Item = i64>) -> rusqlite::Result<()> {
    const AT_ONCE: usize = 200;
    let images: Vec<i64> = images.collect();
    let indexed: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM info WHERE name = 'search_index')", [], |r| r.get(0))?;
    if !indexed || images.len() > AT_ONCE {
        return Ok(());
    }
    for b in images {
        let gone: Vec<i64> = tx
            .prepare_cached("SELECT o.id FROM image i JOIN image o ON o.id = i.id OR (i.copy IS NULL AND o.file = i.file) WHERE i.id = ?1")?
            .query_map([b], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in gone {
            tx.prepare_cached("DELETE FROM search_word WHERE rowid = ?1")?.execute([id])?;
            tx.prepare_cached("DELETE FROM search_trigram WHERE rowid = ?1")?.execute([id])?;
        }
    }
    Ok(())
}

/// Bring the index entry of one image up to date (after a change of its keywords or people) instead of rebuilding
/// everything. Does nothing as long as there is no index (it is built in full the first time). Returns whether it wrote.
pub fn update_image(db: &Db, image: i64) -> Result<bool, String> {
    let f = |e: rusqlite::Error| e.to_string();
    if db.info("search_index").is_none() {
        return Ok(false);
    }
    let texts = index_texts(&db.conn, Some(&[image]))?;
    // (inside the transaction of the caller, e.g. a block of the Apple Photos import, a part of that one)
    db.write_block(|c, _| -> Result<(), String> {
        c.execute("DELETE FROM search_word WHERE rowid = ?1", [image]).map_err(f)?;
        c.execute("DELETE FROM search_trigram WHERE rowid = ?1", [image]).map_err(f)?;
        if let Some(t) = texts.get(&image) {
            let (stems, raw) = index_columns(t);
            c.execute("INSERT INTO search_word(rowid, text) VALUES(?1, ?2)", params![image, stems]).map_err(f)?;
            c.execute("INSERT INTO search_trigram(rowid, text) VALUES(?1, ?2)", params![image, raw]).map_err(f)?;
        }
        Ok(())
    })?;
    Ok(true)
}

/// Bring the index entries of the images of these files up to date (e.g. after they got a place name), incrementally
/// in short blocks however many (before, more than 500 rebuilt the whole index in one
/// transaction). Does nothing as long as there is no index. Returns the number of images updated.
pub fn update_files(db: &Db, files: &[i64]) -> Result<usize, String> {
    let f = |e: rusqlite::Error| e.to_string();
    if files.is_empty() || db.info("search_index").is_none() {
        return Ok(0);
    }
    let mut images: Vec<i64> = Vec::new();
    for chunk in files.chunks(500) {
        let list = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        // file ids are numbers from the database: safe to put into the statement
        let mut st = db.conn.prepare(&format!("SELECT id FROM image WHERE file IN ({list})")).map_err(f)?;
        let r = st.query_map([], |r| r.get::<_, i64>(0)).map_err(f)?.collect::<rusqlite::Result<Vec<_>>>().map_err(f)?;
        images.extend(r);
    }
    images.sort_unstable();
    images.dedup();
    update_images(db, &images)
}

// ───────────────────────────────────────────── Query language

#[derive(Clone, Debug, PartialEq)]
pub enum Cmp {
    /// contains (folded)
    Text(String),
    /// exactly this value (folded), written `field:="value"`; only for the text fields of [`EXACT_FIELDS`]. Country,
    /// region and city hold the key of [`crate::geo`] instead, a path of `place` stays as written
    Exact(String),
    Number(&'static str, f64),
    Between(f64, f64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// free word; `phrase`: in quotes; `prefix`: with *
    Word { text: String, phrase: bool, prefix: bool },
    Field(String, Cmp),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Term {
    pub negated: bool,
    pub kind: Kind,
}

/// Query: AND over clauses, each clause OR over terms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub clauses: Vec<Vec<Term>>,
}

/// Base form of a field name (any name of the field); unknown names stay as they are.
fn canon(field: &str) -> &str {
    crate::search_fields::field_id(field).unwrap_or(field)
}

/// ISO weekday (1 Monday … 7 Sunday) of the capture date.
pub fn weekday_of(z: &Row) -> Option<u8> {
    let a = z.capture.as_deref()?;
    let (y, m, d): (i32, i32, i32) = (a.get(0..4)?.parse().ok()?, a.get(5..7)?.parse().ok()?, a.get(8..10)?.parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Sakamoto: 0 = Sunday
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let w = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d).rem_euclid(7);
    Some(if w == 0 { 7 } else { w as u8 })
}

/// Hour of the capture time (0–23).
pub fn hour_of(z: &Row) -> Option<u8> {
    z.capture.as_deref().and_then(|a| a.get(11..13)).and_then(|h| h.parse().ok()).filter(|h| *h < 24)
}

/// Names of keyword roots that hold places ("Orte > Italien > Rom"): their descendants count as places (`ort:`).
pub fn is_place_root(name: &str) -> bool {
    matches!(fold_text(name.trim()).as_str(), "orte" | "ort" | "places" | "place" | "locations" | "location" | "lieux" | "lugares" | "luoghi" | "場所")
}

/// IDs of all keywords below a place root (not the roots themselves).
pub fn place_keywords(db: &Db) -> HashSet<i64> {
    let mut parent: HashMap<i64, (Option<i64>, String)> = HashMap::new();
    if let Ok(mut st) = db.conn.prepare_cached("SELECT id, parent, name FROM keyword") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, String>(2)?))) {
            for (id, p, n) in rows.flatten() {
                parent.insert(id, (p, n));
            }
        }
    }
    places_in(&parent)
}

/// Keywords (id → (parent, name)) below a place root.
pub fn places_in(parent: &HashMap<i64, (Option<i64>, String)>) -> HashSet<i64> {
    let mut out = HashSet::new();
    for &id in parent.keys() {
        let mut cur = parent.get(&id).and_then(|x| x.0);
        let mut steps = 0;
        while let Some(p) = cur {
            if parent.get(&p).is_some_and(|x| is_place_root(&x.1)) {
                out.insert(id);
                break;
            }
            cur = parent.get(&p).and_then(|x| x.0);
            steps += 1;
            if steps > 64 {
                break;
            }
        }
    }
    out
}

/// Age "<2d", "<10w", ">3m", "<12h" → (younger than?, seconds).
fn old_state(t: &str) -> Option<(bool, i64)> {
    let (newer, r) = if let Some(r) = t.strip_prefix('<') { (true, r) } else if let Some(r) = t.strip_prefix('>') { (false, r) } else { (true, t) };
    let r = r.trim_start_matches('=');
    let (number, unit) = r.split_at(r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len()));
    let n: i64 = number.parse().ok()?;
    let s = match unit {
        "h" => 3600,
        "d" | "" => 86400,
        "w" => 7 * 86400,
        "m" => 30 * 86400,
        "y" | "j" => 365 * 86400,
        _ => return None,
    };
    Some((newer, n.saturating_mul(s)))
}

/// Age of a capture date, `date:<30d` (in the last 30 days) or `date:>1y` (longer ago). Always with sign and unit:
/// `date:<2020` stays the date.
fn capture_age(t: &str) -> Option<(bool, i64)> {
    (t.starts_with(['<', '>']) && t.ends_with(|c: char| c.is_ascii_alphabetic())).then(|| old_state(t)).flatten()
}

/// Local wall-clock time as capture times are stored ("2026-12-05T10:00:00").
fn local_stamp(s: i64) -> String {
    let t = crate::platform::local_time(s);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", t.year, t.month, t.tag, t.hour, t.minute, t.second)
}

/// Photos taken within the last `seconds` (`newer`) or before. A camera clock may run ahead by a time zone, so up to
/// one day in the future still counts as "in the last"; a clock set to another year does not.
fn captured_within(rows: &[Row], newer: bool, seconds: i64, now: i64) -> Vec<bool> {
    let (limit, end) = (local_stamp(now.saturating_sub(seconds)), local_stamp(now + 86_400));
    rows.iter().map(|z| z.capture.as_deref().is_some_and(|c| if newer { c >= limit.as_str() && c <= end.as_str() } else { c < limit.as_str() })).collect()
}

fn read_number(s: &str, field: &str) -> Option<f64> {
    if field == "weekday" {
        return crate::search_fields::weekday_number(s).map(f64::from);
    }
    let s = s.trim().trim_start_matches("f/").trim_end_matches("mm").trim_end_matches('s').replace(',', ".");
    if field == "shutter" {
        if let Some((a, b)) = s.split_once('/') {
            return Some(a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?);
        }
    }
    s.parse().ok()
}

fn compare(field: &str, value: &str) -> Cmp {
    if field == "weekday" && crate::search_fields::is_weekend(value) {
        return Cmp::Number(">=", 6.0);
    }
    // time of day: a name ("abend") or hours ("6-9", ">=20")
    let numeric = matches!(field, "aperture" | "focal" | "iso" | "shutter" | "year" | "month" | "day" | "rating" | "weekday" | "aesthetic")
        || crate::aesthetic::choice::Choice::of_search_field(field).is_some()
        || (field == "time" && crate::search_fields::time_of_day_named(value).is_none());
    if numeric {
        for op in ["<=", ">=", "<", ">", "="] {
            if let Some(r) = value.strip_prefix(op) {
                if let Some(z) = read_number(r, field) {
                    return Cmp::Number(op, z);
                }
            }
        }
        // range a-b (for shutter speed "1/250-1/60")
        if let Some((a, b)) = value.split_once('-').filter(|(a, _)| !a.is_empty()) {
            if let (Some(a), Some(b)) = (read_number(a, field), read_number(b, field)) {
                return Cmp::Between(a.min(b), a.max(b));
            }
        }
        if let Some(z) = read_number(value, field) {
            return Cmp::Number("=", z);
        }
    }
    if field == "date" {
        for op in ["<=", ">=", "<", ">"] {
            if let Some(r) = value.strip_prefix(op) {
                return Cmp::Text(format!("{op}{r}"));
            }
        }
    }
    // exact comparison of a text field: `camera:="Canon EOS R"` (the quotes only keep the spaces together)
    if EXACT_FIELDS.contains(&field) {
        if let Some(r) = value.strip_prefix('=') {
            return Cmp::Exact(match geo_level(field) {
                Some(crate::geo::COUNTRY) => crate::geo::country_key(r),
                Some(_) => crate::geo::key(r),
                None if field == "place" && crate::geo::parse_path(r).is_some() => r.trim().to_string(),
                None => fold_text(r.trim()),
            });
        }
    }
    Cmp::Text(fold_text(value))
}

/// Parse text into a query.
pub fn parse(input: &str) -> Query {
    // raw tokens: keep quoted parts together
    // (text, was quoted, quoted from the start: a literal like "-x" or "kamera:x", never a field or a NOT)
    let mut toks: Vec<(String, bool, bool)> = Vec::new();
    let mut cur = String::new();
    let mut quote = false;
    let mut had_quote = false;
    let mut literal = false;
    let mut started = false;
    for ch in input.chars() {
        match ch {
            '"' => {
                if !started {
                    literal = true;
                }
                started = true;
                quote = !quote;
                had_quote = true;
            }
            c if c.is_whitespace() && !quote => {
                if !cur.is_empty() || had_quote {
                    toks.push((std::mem::take(&mut cur), had_quote, literal));
                }
                had_quote = false;
                literal = false;
                started = false;
            }
            // full-width colon (Japanese input) counts as a colon
            '：' => {
                started = true;
                cur.push(':');
            }
            c => {
                started = true;
                cur.push(c);
            }
        }
    }
    if !cur.is_empty() || had_quote {
        toks.push((cur, had_quote, literal));
    }
    let mut a = Query::default();
    let mut or_follows = false;
    for (t, q, literal) in toks {
        if !q && (t == "|" || t == "ODER" || t == "OR") {
            or_follows = true;
            continue;
        }
        let (negated, rest) = match t.strip_prefix('-') {
            Some(r) if !r.is_empty() && !literal => (true, r.to_string()),
            _ => (false, t.clone()),
        };
        // a|b without spaces
        let parts: Vec<String> = if q { vec![rest] } else { rest.split('|').filter(|x| !x.is_empty()).map(str::to_string).collect() };
        let mut terms = Vec::new();
        for part in parts {
            let field = if literal { None } else { part.split_once(':').and_then(|(k, v)| Some((crate::search_fields::field_id(k)?, v))) };
            let kind = match field {
                // a field without value (`camera:` or `camera:""` while typing) is no condition yet
                Some((_, v)) if v.trim().is_empty() => continue,
                Some((k, v)) => Kind::Field(k.to_string(), compare(k, v.trim())),
                None if part.is_empty() => continue,
                None => {
                    let prefix = part.ends_with('*');
                    Kind::Word { text: part.trim_end_matches('*').to_string(), phrase: q && part.contains(' '), prefix }
                }
            };
            terms.push(Term { negated, kind });
        }
        if terms.is_empty() {
            continue;
        }
        if or_follows && !a.clauses.is_empty() {
            a.clauses.last_mut().unwrap().extend(terms);
        } else {
            a.clauses.push(terms);
        }
        or_follows = false;
    }
    a
}

// ───────────────────────────────────────────── Evaluation

/// Image IDs for a free search word (full text).
pub fn word_matches(db: &Db, text: &str, phrase: bool, prefix: bool) -> HashSet<i64> {
    let ws = words(text);
    let mut out = HashSet::new();
    if ws.is_empty() {
        return out;
    }
    let query = |tab: &str, m: &str, out: &mut HashSet<i64>| {
        if let Ok(mut st) = db.conn.prepare_cached(&format!("SELECT rowid FROM {tab} WHERE {tab} MATCH ?1")) {
            if let Ok(rows) = st.query_map([m], |r| r.get::<_, i64>(0)) {
                out.extend(rows.flatten());
            }
        }
    };
    if phrase || ws.len() > 1 {
        // phrase or compound word ("EF20-35mm"): stems in sequence
        let p = ws.iter().map(|w| root(w)).collect::<Vec<_>>().join(" ");
        query("search_word", &fts_quote(&p), &mut out);
        if !phrase {
            let raw_refs = ws.join(" ");
            if raw_refs.chars().count() >= 3 {
                query("search_trigram", &fts_quote(&raw_refs), &mut out);
            }
        }
        return out;
    }
    let w = &ws[0];
    let s = if prefix { w.clone() } else { root(w) };
    query("search_word", &format!("{}*", fts_quote(&s)), &mut out);
    if w.chars().count() >= 5 {
        query("search_trigram", &fts_quote(w), &mut out);
    }
    if out.is_empty() && w.chars().count() >= 5 {
        // typos: similar stems from the vocabulary
        // only real typos: one character off, two for very long words ("geschlecht" is not a typo of "Geschichte")
        let max = if w.chars().count() >= 12 { 2 } else { 1 };
        let near: Vec<String> = vocab(db).into_iter().filter(|v| v.len().abs_diff(s.len()) <= max && distance(v, &s) <= max).collect();
        for v in near.iter().take(20) {
            query("search_word", &fts_quote(v), &mut out);
        }
    }
    out
}

fn vocab(db: &Db) -> Vec<String> {
    let Ok(mut st) = db.conn.prepare_cached("SELECT term FROM search_vocab") else { return Vec::new() };
    st.query_map([], |r| r.get::<_, String>(0)).map(|r| r.flatten().collect()).unwrap_or_default()
}

/// Edit distance (Levenshtein).
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// What the evaluation needs per row (prepared by the caller).
pub struct Context<'a> {
    /// the catalogue; `None` (browser version, a viewed folder without catalogue entries): only what the rows
    /// themselves hold is searched (name, camera, lens, format, folder, exposure, capture time, rating, label, flag)
    pub db: Option<&'a Db>,
    pub rows: &'a [Row],
    /// folder path per folder ID (absolute)
    pub folder_paths: &'a HashMap<i64, String>,
}

/// Exact value of a number field as the value lists show it: aperture and focal length to 0,1, ISO whole,
/// shutter speed as 1/n (from 1/3 s on) or in tenths of a second (negative key). Photos with the same key
/// are the same list row; the search `field:value` (single value) compares exactly this key.
pub fn value_key(field: &str, v: f64) -> i64 {
    match canon(field) {
        "aperture" | "focal" => (v * 10.0).round() as i64,
        "shutter" => {
            if v > 0.0 && 1.0 / v >= 2.75 {
                (1.0 / v).round() as i64
            } else {
                -((v * 10.0).round() as i64)
            }
        }
        _ => v.round() as i64,
    }
}

/// Seconds (for shutter speed), mm or f-number or ISO of a key of [`value_key`], for sorting and display.
pub fn key_value(field: &str, key: i64) -> f64 {
    match canon(field) {
        "aperture" | "focal" => key as f64 / 10.0,
        "shutter" => {
            if key > 0 {
                1.0 / key as f64
            } else {
                -key as f64 / 10.0
            }
        }
        _ => key as f64,
    }
}

/// Does a row satisfy a number field (`aperture`, `focal`, `iso`, `shutter`, `year`, `month`, `day`, `weekday`, `time`)
/// comparison? (for tests and callers outside; any name of the field)
pub fn number_matches(field: &str, cmp: &Cmp, z: &crate::db::Row) -> bool {
    let field = canon(field);
    match field {
        "aperture" => number_ok(z.aperture, cmp, field),
        "focal" => number_ok(z.focal, cmp, field),
        "iso" => number_ok(z.iso.map(|v| v as f64), cmp, field),
        "shutter" => number_ok(z.time, cmp, field),
        "year" => number_ok(z.year().map(|v| v as f64), cmp, field),
        "month" => number_ok(z.month().filter(|v| (1..=12).contains(v)).map(|v| v as f64), cmp, field),
        "day" => number_ok(z.day().map(|v| v as f64), cmp, field),
        "aesthetic" => number_ok(z.aesthetic.map(f64::from), cmp, field),
        f if crate::aesthetic::choice::Choice::of_search_field(f).is_some() => {
            let c = crate::aesthetic::choice::Choice::of_search_field(f);
            number_ok(c.and_then(|c| z.aesthetic_ranks.get(c)).map(f64::from), cmp, "aesthetic")
        }
        "weekday" => number_ok(weekday_of(z).map(f64::from), cmp, field),
        "time" => match cmp {
            Cmp::Text(t) => match (crate::search_fields::time_of_day_named(t), hour_of(z)) {
                (Some(want), Some(h)) => crate::search_fields::time_of_day(h) == want,
                _ => false,
            },
            _ => number_ok(hour_of(z).map(f64::from), cmp, field),
        },
        _ => false,
    }
}

fn number_ok(v: Option<f64>, cmp: &Cmp, field: &str) -> bool {
    let Some(v) = v else { return false };
    // single value: exactly the list row (no tolerance that could mix up neighbouring values)
    if let Cmp::Number("=", z) = cmp {
        if matches!(field, "aperture" | "focal" | "iso" | "shutter") {
            return value_key(field, v) == value_key(field, *z);
        }
    }
    let eps = match field {
        "aperture" => 0.05,
        "shutter" => v * 0.02,
        _ => 0.5,
    };
    match cmp {
        Cmp::Number("<=", z) => v <= z + eps,
        Cmp::Number(">=", z) => v >= z - eps,
        Cmp::Number("<", z) => v < *z - eps,
        Cmp::Number(">", z) => v > *z + eps,
        Cmp::Number(_, z) => (v - z).abs() <= eps,
        Cmp::Between(a, b) => v >= a - eps && v <= b + eps,
        Cmp::Text(_) | Cmp::Exact(_) => false,
    }
}

/// Folded, letters and digits only ("DP2M_5436.X3F" → "dp2m5436x3f").
fn only_alnum(s: &str) -> String {
    fold_text(s).chars().filter(|c| c.is_alphanumeric()).collect()
}

/// A free word as it is looked for in the middle of file names ([`only_alnum`]; "5436" and "DP2M_5436" find
/// DP2M5436.X3F), or `None` when it is too short for that: three characters, plain digits (a photo's number) two.
fn name_fragment(text: &str) -> Option<String> {
    let q = only_alnum(text);
    let digits = text.trim().bytes().all(|b| b.is_ascii_digit());
    (q.chars().count() >= if digits { 2 } else { 3 }).then_some(q)
}

/// Does the file name or the name of the virtual copy contain this [`name_fragment`]?
fn name_contains(z: &Row, fragment: &str) -> bool {
    only_alnum(&z.name).contains(fragment) || z.copy.as_deref().is_some_and(|c| only_alnum(c).contains(fragment))
}

fn text_ok(v: Option<&str>, cmp: &Cmp) -> bool {
    match (v, cmp) {
        (Some(v), Cmp::Text(t)) => fold_text(v).contains(t.as_str()),
        (Some(v), Cmp::Exact(t)) => fold_text(v) == *t,
        _ => false,
    }
}

/// Name test of the keyword, person, place and album fields: contains (`exact` false) or equals (folded).
fn name_ok(name: &str, t: &str, exact: bool) -> bool {
    let n = fold_text(name);
    if exact { n == t } else { n.contains(t) }
}

/// Text fields that know the exact comparison `field:="value"` (the others only know "contains").
pub const EXACT_FIELDS: [&str; 12] = ["camera", "lens", "format", "keyword", "person", "place", "country", "region", "city", "album", "folder", "name"];

/// Level of a location field ([`crate::geo`]).
fn geo_level(field: &str) -> Option<usize> {
    match field {
        "country" => Some(crate::geo::COUNTRY),
        "region" => Some(crate::geo::REGION),
        "city" => Some(crate::geo::CITY),
        _ => None,
    }
}

/// Test of a location field: exact by the key the filters group by, else "contains"; a country is also found by any
/// of its names and codes.
fn geo_ok(z: &Row, level: usize, cmp: &Cmp) -> bool {
    let Some(p) = z.geo.as_ref().and_then(|g| g.parts[level].as_ref()) else { return false };
    match cmp {
        Cmp::Exact(t) => p.key == *t,
        Cmp::Text(t) => fold_text(&p.text).contains(t.as_str()) || level == crate::geo::COUNTRY && crate::countries::code_of_folded(t).is_some_and(|c| p.key == c),
        _ => false,
    }
}

/// The value of a text comparison and whether it has to match exactly.
fn text_of(cmp: &Cmp) -> Option<(&str, bool)> {
    match cmp {
        Cmp::Text(t) => Some((t, false)),
        Cmp::Exact(t) => Some((t, true)),
        _ => None,
    }
}

/// Images with a confirmed face of a person whose name contains `t` (folded), or with that person as keyword
/// (people from Lightroom are keywords marked as person).
fn person_images(db: &Db, t: &str, exact: bool) -> HashSet<i64> {
    // the few people first (names folded once), then only their photos (formerly every assignment of
    // every person was read and folded, for each search word)
    let mut ids: Vec<i64> = Vec::new();
    if let Ok(mut st) = db.conn.prepare_cached("SELECT id, name FROM keyword WHERE person = 1") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
            ids = rows.flatten().filter(|(_, n)| name_ok(n, t, exact)).map(|(i, _)| i).collect();
        }
    }
    let mut out = HashSet::new();
    for id in ids {
        for sql in ["SELECT image FROM image_keyword WHERE keyword = ?1", "SELECT image FROM face WHERE person = ?1 AND status = 'confirmed'"] {
            if let Ok(mut st) = db.conn.prepare_cached(sql) {
                if let Ok(rows) = st.query_map([id], |r| r.get::<_, i64>(0)) {
                    out.extend(rows.flatten());
                }
            }
        }
    }
    out
}

/// Images with a keyword (name contains `t`, folded) or one below it. With a path (`keyword:="Orte > Paris"`, also
/// "›" or "|"): exact = exactly this keyword (the path from the top), else every keyword whose path ends so (the
/// last segment may be part of the name).
fn keyword_images(db: &Db, t: &str, exact: bool) -> HashSet<i64> {
    let mut out = HashSet::new();
    for id in keyword_ids(db, t, exact) {
        if let Ok(v) = db.images_with_keyword(id) {
            out.extend(v);
        }
    }
    out
}

/// Keywords a `keyword:` term finds (`t` as the query holds it; a path "a > b" matches from the bottom up).
pub(crate) fn keyword_ids(db: &Db, t: &str, exact: bool) -> Vec<i64> {
    let segs: Vec<String> = crate::keywords::split_typed(t).iter().map(|s| fold_text(s)).collect();
    let mut ids: Vec<i64> = Vec::new();
    if segs.len() > 1 {
        if let Ok(mut st) = db.conn.prepare_cached("SELECT id, name, parent FROM keyword") {
            if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, (fold_text(&r.get::<_, String>(1)?), r.get::<_, Option<i64>>(2)?)))) {
                let nodes: HashMap<i64, (String, Option<i64>)> = rows.flatten().collect();
                for (&id, (name, _)) in &nodes {
                    if !name_ok(name, &segs[segs.len() - 1], exact) {
                        continue;
                    }
                    // the parents from the bottom up must be the earlier segments
                    let mut cur = nodes[&id].1;
                    let mut ok = true;
                    for want in segs[..segs.len() - 1].iter().rev() {
                        match cur.and_then(|c| nodes.get(&c).map(|n| (c, n))) {
                            Some((_, (n, p))) if n == want => cur = *p,
                            _ => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok && (!exact || cur.is_none()) {
                        ids.push(id);
                    }
                }
            }
        }
    } else if let Ok(mut st) = db.conn.prepare_cached("SELECT id, name FROM keyword") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
            ids = rows.flatten().filter(|(_, n)| name_ok(n, t, exact)).map(|(i, _)| i).collect();
        }
    }
    ids
}

/// Images with a place keyword (name contains `t`, folded) or one below it, and images whose GPS position lies in
/// a place of that name (city, region, country or the whole "City, Region, Country", see [`crate::places`]).
pub(crate) fn place_images(db: &Db, t: &str, exact: bool) -> HashSet<i64> {
    let places = place_keywords(db);
    let mut out = HashSet::new();
    if let Ok(mut st) = db.conn.prepare_cached("SELECT i.id, p.name, p.city, p.region, p.country FROM place p JOIN image i ON i.file = p.file WHERE p.name IS NOT NULL") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, [r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?]))) {
            for (image, names) in rows.flatten() {
                if names.iter().any(|n| !n.is_empty() && name_ok(n, t, exact)) {
                    out.insert(image);
                }
            }
        }
    }
    if let Ok(mut st) = db.conn.prepare_cached("SELECT id, name FROM keyword") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
            for (id, _) in rows.flatten().filter(|(id, n)| places.contains(id) && name_ok(n, t, exact)) {
                if let Ok(v) = db.images_with_keyword(id) {
                    out.extend(v);
                }
            }
        }
    }
    out
}

/// Images in a collection whose name contains `t` (folded).
fn collection_images(db: &Db, t: &str, exact: bool) -> HashSet<i64> {
    let mut out = HashSet::new();
    if let Ok(mut st) = db.conn.prepare_cached("SELECT sb.image, s.name FROM collection_image sb JOIN collection s ON s.id = sb.collection") {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
            for (image, name) in rows.flatten() {
                if name_ok(&name, t, exact) {
                    out.insert(image);
                }
            }
        }
    }
    out
}

fn images_with_people(db: &Db) -> HashSet<i64> {
    let Ok(mut st) = db.conn.prepare_cached("SELECT DISTINCT image FROM face WHERE status='confirmed' AND person IS NOT NULL") else { return HashSet::new() };
    st.query_map([], |r| r.get::<_, i64>(0)).map(|r| r.flatten().collect()).unwrap_or_default()
}

fn images_with_keywords(db: &Db) -> HashSet<i64> {
    let Ok(mut st) = db.conn.prepare_cached("SELECT DISTINCT image FROM image_keyword") else { return HashSet::new() };
    st.query_map([], |r| r.get::<_, i64>(0)).map(|r| r.flatten().collect()).unwrap_or_default()
}

/// Fields only the catalogue knows (keywords, people, places, albums, has/no, AI and aesthetic ranks, edit and import
/// times): without a catalogue they find nothing.
pub fn catalog_only(field: &str) -> bool {
    matches!(canon(field), "keyword" | "person" | "place" | "country" | "region" | "city" | "album" | "has" | "no" | "ai" | "edited" | "imported") || canon(field).starts_with("aesthetic")
}

/// Does the query ask for something only the catalogue knows ([`catalog_only`])?
pub fn needs_catalog(q: &Query) -> bool {
    q.clauses.iter().flatten().any(|t| matches!(&t.kind, Kind::Field(f, _) if catalog_only(f)))
}

/// Does the query hold an age ("edited:<7d", "date:<30d")? Its result then changes with time alone.
pub fn holds_age(q: &Query) -> bool {
    q.clauses.iter().flatten().any(|t| match &t.kind {
        Kind::Field(f, cmp) if f == "date" => text_of(cmp).is_some_and(|(t, _)| capture_age(t).is_some()),
        Kind::Field(f, _) => matches!(f.as_str(), "edited" | "imported"),
        Kind::Word { .. } => false,
    })
}

/// Does the query read values that come from a file's header (camera, lens, exposure, capture time) or free words
/// (which also look into camera and lens)? Then a viewed folder's header data must be read before it is searched.
pub fn needs_file_header(q: &Query) -> bool {
    const FIELDS: [&str; 12] = ["camera", "lens", "aperture", "focal", "iso", "shutter", "date", "year", "month", "day", "weekday", "time"];
    q.clauses.iter().flatten().any(|t| match &t.kind {
        Kind::Word { .. } => true,
        Kind::Field(f, _) => FIELDS.contains(&f.as_str()),
    })
}

/// Free word without a catalogue: part of the file name, camera (stored and display name), lens, format or place.
fn row_word_hits(rows: &[Row], text: &str) -> Vec<bool> {
    let w = fold_text(text);
    let w = w.trim();
    let fragment = name_fragment(text);
    rows.iter()
        .map(|z| {
            let has = |s: &str| fold_text(s).contains(w);
            (!w.is_empty() && (has(&z.name) || z.copy.as_deref().is_some_and(has) || z.camera.as_deref().is_some_and(|c| has(c) || has(&raw::camera_label(c))) || z.lens.as_deref().is_some_and(has) || has(&z.format) || z.place.as_deref().is_some_and(has)))
                || fragment.as_deref().is_some_and(|q| name_contains(z, q))
        })
        .collect()
}

/// The camera JPEG of a RAW+JPEG pair is a hit where its RAW is one (`what`: asked for the RAW).
fn carry_to_jpegs(rows: &[Row], index: &HashMap<i64, usize>, hits: &mut [bool], what: &dyn Fn(&Row) -> bool) {
    for (i, z) in rows.iter().enumerate() {
        if let Some(&r) = z.jpeg_for.as_ref().and_then(|r| index.get(r)) {
            hits[i] = hits[i] || hits[r] && what(&rows[r]);
        }
    }
}

/// Hits of a term (without NOT) as a bit field per row.
fn eval_term(k: &Context, kind: &Kind, index: &HashMap<i64, usize>) -> Vec<bool> {
    let n = k.rows.len();
    let from_set = |m: HashSet<i64>| {
        let mut v = vec![false; n];
        for b in m {
            if let Some(&i) = index.get(&b) {
                v[i] = true;
            }
        }
        v
    };
    // what only the catalogue knows finds nothing without it (the caller says so: [`needs_catalog`])
    let in_catalog = |f: &dyn Fn(&Db) -> HashSet<i64>| k.db.map_or_else(|| vec![false; n], |db| from_set(f(db)));
    // keywords, people and places of a RAW+JPEG pair are kept with its RAW: its camera JPEG is found by them too
    let with_jpegs = |mut v: Vec<bool>| {
        carry_to_jpegs(k.rows, index, &mut v, &|_| true);
        v
    };
    match kind {
        Kind::Word { text, phrase, prefix } => {
            let Some(db) = k.db else { return row_word_hits(k.rows, text) };
            let mut v = from_set(word_matches(db, text, *phrase, *prefix));
            // (not what the RAW was found by for itself: "CR3", its file name)
            let word = fold_text(text);
            let own = |z: &Row| fold_text(&z.format).contains(word.trim()) || fold_text(&z.name).contains(word.trim());
            carry_to_jpegs(k.rows, index, &mut v, &|z| !own(z));
            // plus the photos with a confirmed face of a person with this name: live, the full-text index may not know
            // a person confirmed a moment ago ("Christa", "Christa M.")
            let folded = fold_text(text);
            let folded = folded.trim();
            if folded.chars().count() >= 3 {
                for b in person_images(db, folded, false) {
                    if let Some(&i) = index.get(&b) {
                        v[i] = true;
                    }
                }
            }
            // file name: substring regardless of _ - .
            if let Some(q) = name_fragment(text) {
                for (i, z) in k.rows.iter().enumerate() {
                    v[i] = v[i] || name_contains(z, &q);
                }
            }
            v
        }
        Kind::Field(f, cmp) => match f.as_str() {
            "keyword" => match text_of(cmp) {
                Some((t, exact)) => with_jpegs(in_catalog(&|db| keyword_images(db, t, exact))),
                None => vec![false; n],
            },
            "person" => match text_of(cmp) {
                // photos with a confirmed face of this person (name contains … / equals … with `person:="…"`)
                Some((t, exact)) => with_jpegs(in_catalog(&|db| person_images(db, t, exact))),
                None => vec![false; n],
            },
            "place" => match text_of(cmp) {
                // a place of the filter column by its path ("France > ? > Paris")
                Some((t, true)) if crate::geo::parse_path(t).is_some() => {
                    let path = crate::geo::parse_path(t).unwrap_or_default();
                    k.rows.iter().map(|z| z.geo.as_ref().is_some_and(|g| g.within(&path))).collect()
                }
                Some((t, exact)) => with_jpegs(in_catalog(&|db| place_images(db, t, exact))),
                None => vec![false; n],
            },
            "album" => match text_of(cmp) {
                Some((t, exact)) => in_catalog(&|db| collection_images(db, t, exact)),
                None => vec![false; n],
            },
            "no" | "has" => {
                // "has:person" / "no:person": photos with/without a named (confirmed) face; any name of the person
                // field counts ("personne", "人物" …)
                let person = matches!(cmp, Cmp::Text(t) if crate::search::fold_text(t).starts_with("person") || crate::search_fields::field_id(t) == Some("person"));
                let v = with_jpegs(in_catalog(&|db| if person { images_with_people(db) } else { images_with_keywords(db) }));
                if f == "no" {
                    v.into_iter().map(|x| !x).collect()
                } else {
                    v
                }
            }
            "date" if text_of(cmp).is_some_and(|(t, _)| capture_age(t).is_some()) => {
                let Some((newer, seconds)) = text_of(cmp).and_then(|(t, _)| capture_age(t)) else { return vec![false; n] };
                captured_within(k.rows, newer, seconds, crate::now())
            }
            _ => k
                .rows
                .iter()
                .map(|z| match f.as_str() {
                    "country" | "region" | "city" => geo_level(f).is_some_and(|level| geo_ok(z, level, cmp)),
                    "lens" => text_ok(z.lens.as_deref(), cmp),
                    // the stored text or its display name ("PENTAX K-1" and "Pentax K-1" both find the camera)
                    "camera" => text_ok(z.camera.as_deref(), cmp) || z.camera.as_deref().is_some_and(|c| text_ok(Some(&raw::camera_label(c)), cmp)),
                    "format" => text_ok(Some(z.format.as_str()), cmp),
                    "name" => text_ok(Some(&z.name), cmp) || text_ok(z.copy.as_deref(), cmp),
                    "folder" => text_ok(k.folder_paths.get(&z.folder).map(String::as_str), cmp),
                    "aperture" | "focal" | "iso" | "shutter" | "year" | "month" | "day" | "weekday" | "time" | "aesthetic" => number_matches(f, cmp, z),
                    f if crate::aesthetic::choice::Choice::of_search_field(f).is_some() => number_matches(f, cmp, z),
                    "rating" => number_ok(Some(z.stars as f64), cmp, "rating"),
                    "date" => match (z.capture.as_deref(), cmp) {
                        (Some(a), Cmp::Text(t)) => {
                            for op in ["<=", ">=", "<", ">"] {
                                if let Some(d) = t.strip_prefix(op) {
                                    let a = &a[..d.len().min(a.len())];
                                    return match op {
                                        "<=" => a <= d,
                                        ">=" => a >= d,
                                        "<" => a < d,
                                        _ => a > d,
                                    };
                                }
                            }
                            a.starts_with(t.as_str())
                        }
                        _ => false,
                    },
                    "label" => match cmp {
                        Cmp::Text(t) => label_value(t) == Some(z.label),
                        _ => false,
                    },
                    "edited" | "imported" => match cmp {
                        Cmp::Text(t) => {
                            let value = if f == "edited" { z.changed } else { z.imported };
                            match (old_state(t), value) {
                                (Some((newer, s)), Some(w)) => {
                                    let limit = crate::now() - s;
                                    if newer {
                                        w >= limit
                                    } else {
                                        w < limit
                                    }
                                }
                                _ => false,
                            }
                        }
                        _ => false,
                    },
                    "flag" => match cmp {
                        // an unknown word counts as "unflagged" (as before)
                        Cmp::Text(t) => flag_value(t) == Some(z.flag),
                        _ => false,
                    },
                    "ai" => match cmp {
                        Cmp::Text(t) => z.ai_quality.is_some_and(|q| q as i64 == crate::ai::quality(t).unwrap_or(-1)),
                        _ => false,
                    },
                    _ => false,
                })
                .collect(),
        },
    }
}

/// Colour label code (1 red … 5 purple, 0 none) of a value: an own label name of the library
/// ([`crate::label_names`]) or a colour word in any interface language (also after renaming).
pub fn label_value(t: &str) -> Option<u8> {
    label_value_in(&crate::label_names::active(), t)
}

fn label_value_in(names: &crate::label_names::LabelNames, t: &str) -> Option<u8> {
    let folded = fold_text(t.trim());
    if let Some(n) = (1..=5u8).find(|&n| names.set == crate::label_names::Set::Custom && !names.custom[n as usize - 1].is_empty() && fold_text(&names.custom[n as usize - 1]) == folded) {
        return Some(n);
    }
    Some(match folded.as_str() {
        "rot" | "red" | "rouge" | "rojo" | "roja" | "赤" => 1,
        "gelb" | "yellow" | "jaune" | "amarillo" | "amarilla" | "黄" => 2,
        "grun" | "gruen" | "green" | "vert" | "verte" | "verde" | "緑" => 3,
        "blau" | "blue" | "bleu" | "bleue" | "azul" | "青" => 4,
        "lila" | "violett" | "purple" | "violet" | "violette" | "morado" | "morada" | "紫" => 5,
        "ohne" | "none" | "keine" | "aucune" | "aucun" | "ninguna" | "ninguno" | "なし" => 0,
        _ => return names.known_name(t),
    })
}

/// Flag (1 picked, −1 rejected, 0 none) of a value in any interface language.
pub fn flag_value(t: &str) -> Option<i8> {
    const NAMES: [(i8, &[&str]); 3] = [
        (1, &["markiert", "ja", "picked", "flagged", "yes", "marque", "marquee", "retenu", "retenue", "oui", "marcado", "marcada", "si", "フラグ付き", "フラグあり"]),
        (-1, &["abgelehnt", "rejected", "rejete", "rejetee", "rechazado", "rechazada", "除外"]),
        (0, &["ohne", "nein", "none", "unflagged", "no", "non", "aucun", "aucune", "sans", "ninguna", "ninguno", "sin", "なし"]),
    ];
    // folded on both sides: the folding splits Japanese voiced marks (グ → ク + ゙)
    let w = fold_text(t.trim());
    NAMES.iter().find(|(_, names)| names.iter().any(|n| fold_text(n) == w)).map(|(v, _)| *v)
}

/// Does the parser understand the value of a field term (a number where a number is expected, a known word for
/// label, flag, AI quality, time of day …)? For the help texts and their test: every example must be understood.
pub fn value_understood(field: &str, cmp: &Cmp) -> bool {
    use crate::search_fields::{field_def, FieldKind};
    let Some(def) = field_def(field) else { return false };
    match (def.id, cmp) {
        (_, Cmp::Number(..) | Cmp::Between(..)) => matches!(def.kind, FieldKind::Number) || def.id == "time",
        ("time", Cmp::Text(t)) => crate::search_fields::time_of_day_named(t).is_some(),
        ("label", Cmp::Text(t)) => label_value(t).is_some(),
        ("flag", Cmp::Text(t)) => flag_value(t).is_some(),
        ("ai", Cmp::Text(t)) => crate::ai::quality(t).is_some(),
        ("has" | "no", Cmp::Text(t)) => !t.is_empty(),
        ("edited" | "imported", Cmp::Text(t)) => old_state(t).is_some(),
        ("date", Cmp::Text(t)) if capture_age(t).is_some() => true,
        ("date", Cmp::Text(t)) => t.trim_start_matches(['<', '>', '=']).starts_with(|c: char| c.is_ascii_digit()),
        (_, Cmp::Text(t) | Cmp::Exact(t)) => matches!(def.kind, FieldKind::Text) && !t.is_empty(),
    }
}

/// Evaluate a query: bit field per row (order as in `k.rows`). Empty query = everything.
pub fn evaluate(k: &Context, a: &Query) -> Vec<bool> {
    evaluate_with(k, a, &|| false).unwrap_or_default()
}

/// Like [`evaluate`], but stops between the terms as soon as `cancelled` says so (background search:
/// an outdated query is not computed to the end). `None`: cancelled.
pub fn evaluate_with(k: &Context, a: &Query, cancelled: &dyn Fn() -> bool) -> Option<Vec<bool>> {
    let n = k.rows.len();
    let mut result = vec![true; n];
    // filler words ("an", "der", "mit" …) do not count as a condition
    let clauses: Vec<&Vec<Term>> = a.clauses.iter().filter(|clause| !(clause.len() == 1 && !clause[0].negated && matches!(&clause[0].kind, Kind::Word { text, phrase: false, .. } if STOP_WORDS.contains(&fold_text(text).as_str())))).collect();
    if clauses.is_empty() {
        return Some(if a.clauses.is_empty() { result } else { vec![false; n] });
    }
    let index: HashMap<i64, usize> = k.rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
    let mut per_clause: Vec<(bool, Vec<bool>)> = Vec::new();
    for clause in &clauses {
        let mut or_clause = vec![false; n];
        for t in clause.iter() {
            if cancelled() {
                return None;
            }
            let v = eval_term(k, &t.kind, &index);
            for i in 0..n {
                or_clause[i] |= v[i] != t.negated;
            }
        }
        let word = clause.len() == 1 && !clause[0].negated && matches!(clause[0].kind, Kind::Word { phrase: false, .. });
        for i in 0..n {
            result[i] &= or_clause[i];
        }
        per_clause.push((word, or_clause));
    }
    // no hit with ≥ 3 free words: one may be missing (like "at least n−1" in search engines)
    let words = per_clause.iter().filter(|(w, _)| *w).count();
    if words >= 3 && !result.iter().any(|x| *x) {
        for i in 0..n {
            let missing_word = per_clause.iter().filter(|(w, v)| *w && !v[i]).count();
            let other_ok = per_clause.iter().filter(|(w, _)| !*w).all(|(_, v)| v[i]);
            result[i] = other_ok && missing_word <= 1;
        }
    }
    // typed name in several words ("Christa M."): the words are searched one by one above; additionally the photos
    // of a person whose name contains the whole input (live from the confirmed faces)
    let plain: Vec<&str> = clauses
        .iter()
        .filter_map(|c| match c.as_slice() {
            [Term { negated: false, kind: Kind::Word { text, phrase: false, prefix: false } }] => Some(text.as_str()),
            _ => None,
        })
        .collect();
    if plain.len() == clauses.len() && plain.len() >= 2 {
        let whole = fold_text(&plain.join(" "));
        if whole.chars().count() >= 3 {
            if let Some(db) = k.db {
                for b in person_images(db, whole.trim(), false) {
                    if let Some(&i) = index.get(&b) {
                        result[i] = true;
                    }
                }
            }
        }
    }
    Some(result)
}

/// Filler words that are ignored as free search words (folded).
const STOP_WORDS: [&str; 34] = [
    "an", "am", "auf", "aus", "bei", "das", "dem", "den", "der", "des", "die", "ein", "eine", "einem", "einen", "einer", "fur", "im", "in", "ist", "mit", "nach", "oder",
    "und", "uber", "unter", "vom", "von", "vor", "zu", "zum", "zur", "the", "of",
];

/// Free search words (for highlighting).
pub fn free_words(a: &Query) -> Vec<String> {
    a.clauses
        .iter()
        .flatten()
        .filter(|t| !t.negated)
        .filter_map(|t| match &t.kind {
            Kind::Word { text, .. } => Some(text.clone()),
            _ => None,
        })
        .flat_map(|t| words(&t))
        .collect()
}

/// Positions (byte ranges) in `text` that match the free search words.
pub fn highlight(text: &str, search_words: &[String]) -> Vec<(usize, usize)> {
    if search_words.is_empty() {
        return Vec::new();
    }
    let search_words: Vec<String> = search_words.iter().filter(|w| !STOP_WORDS.contains(&w.as_str())).cloned().collect();
    let stems: Vec<String> = search_words.iter().map(|w| root(w)).collect();
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let check = |a: usize, e: usize, out: &mut Vec<(usize, usize)>| {
        let w = fold_text(&text[a..e]);
        let st = root(&w);
        let ok = stems.iter().any(|s| st.starts_with(s.as_str()) || w.starts_with(s.as_str())) || search_words.iter().any(|s| s.chars().count() >= 5 && w.contains(s.as_str()));
        if ok {
            out.push((a, e));
        }
    };
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            start.get_or_insert(i);
        } else if let Some(a) = start.take() {
            check(a, i, &mut out);
        }
    }
    if let Some(a) = start {
        check(a, text.len(), &mut out);
    }
    out
}

// ───────────────────────────────────────────── Lightroom smart collections

/// Translate the rules of a Lightroom smart collection (Lua text) into the own search syntax.
/// `None` if a rule cannot be translated (e.g. edit time, plug-in fields).
pub fn lightroom_rules(lua: &str) -> Option<String> {
    let field = |block: &str, name: &str| -> Option<String> {
        let i = block.find(&format!("{name} = "))?;
        let r = &block[i + name.len() + 3..];
        let r = r.trim_start();
        if let Some(q) = r.strip_prefix('"') {
            Some(q[..q.find('"')?].to_string())
        } else {
            // (the block ends before its brace: a last number without a comma goes to the end)
            Some(r[..r.find([',', '\n', '}']).unwrap_or(r.len())].trim().to_string())
        }
    };
    let mut parts = Vec::new();
    let mut rest = lua;
    while let Some(i) = rest.find("criteria = ") {
        let block_end = rest[i..].find('}').map_or(rest.len(), |e| i + e);
        let block = &rest[i..block_end];
        rest = &rest[block_end..];
        let criteria = field(block, "criteria")?;
        let op = field(block, "operation").unwrap_or_default();
        let value = field(block, "value").unwrap_or_default();
        let value2 = field(block, "value2").unwrap_or_default();
        let q = |v: &str| if v.contains(' ') { format!("\"{v}\"") } else { v.to_string() };
        let cmp_op = |op: &str| match op {
            "==" | "=" => Some(""),
            ">=" => Some(">="),
            "<=" => Some("<="),
            ">" => Some(">"),
            "<" => Some("<"),
            _ => None,
        };
        let t = match criteria.as_str() {
            "rating" => format!("rating:{}{}", cmp_op(&op)?, value),
            "pick" => format!("flag:{}", if value.starts_with('1') { "markiert" } else if value.starts_with('-') { "abgelehnt" } else { "ohne" }),
            "keywords" => match op.as_str() {
                "empty" => "no:keyword".into(),
                "notEmpty" => "has:keyword".into(),
                "any" | "all" | "words" | "==" => value.split_whitespace().map(|w| format!("keyword:{}", q(w))).collect::<Vec<_>>().join(" "),
                "noneOf" => value.split_whitespace().map(|w| format!("-keyword:{}", q(w))).collect::<Vec<_>>().join(" "),
                _ => return None,
            },
            "fileFormat" => format!("format:{value}"),
            "camera" if matches!(op.as_str(), "==" | "any" | "all" | "words") => format!("camera:{}", q(&value)),
            "lens" if matches!(op.as_str(), "==" | "any" | "all" | "words") => format!("lens:{}", q(&value)),
            "filename" if matches!(op.as_str(), "any" | "all" | "words" | "==") => format!("name:{}", q(&value)),
            "captureTime" => match op.as_str() {
                "in" if !value2.is_empty() => format!("date:>={value} date:<={value2}"),
                o => format!("date:{}{value}", cmp_op(o)?),
            },
            "labelColor" | "colorLabel" => format!("label:{value}"),
            "aperture" => format!("aperture:{}{}", cmp_op(&op)?, value),
            // modification time in Lightroom (touchTime) or afterwards our own modification time
            "touchTime" if op == "inLast" => {
                let unit = match field(block, "value_units").as_deref() {
                    Some("hours") => "h",
                    Some("days") | None => "d",
                    Some("weeks") => "w",
                    Some("months") => "m",
                    Some("years") => "y",
                    _ => return None,
                };
                format!("edited:<{value}{unit}")
            }
            "isoSpeedRating" => format!("iso:{}{}", cmp_op(&op)?, value),
            "focalLength" => format!("focal:{}{}", cmp_op(&op)?, value),
            _ => return None,
        };
        parts.push(t);
    }
    if parts.is_empty() {
        return None;
    }
    let sep = if lua.contains("combine = \"union\"") { " | " } else { " " };
    Some(parts.join(sep))
}

#[cfg(test)]
mod tests {
    #[test]
    fn label_search_own_names_and_colour_words() {
        use crate::label_names::{LabelNames, Set};
        let own = LabelNames { set: Set::Custom, custom: ["Kundenwahl", "", "Fertig zum Druck", "", ""].map(String::from), ..Default::default() };
        for (q, want) in [("Kundenwahl", Some(1)), ("kundenwahl", Some(1)), ("Rot", Some(1)), ("red", Some(1)), ("Fertig zum Druck", Some(3)), ("grün", Some(3)), ("Green", Some(3)), ("Gelb", Some(2)), ("Prüfen", Some(4)), ("To Do", Some(5)), ("lila", Some(5)), ("keine", Some(0)), ("pink", None), ("", None)] {
            assert_eq!(super::label_value_in(&own, q), want, "{q:?}");
        }
        assert_eq!(super::label_value_in(&LabelNames::default(), "Kundenwahl"), None);
        assert_eq!(super::label_value_in(&LabelNames::default(), "rot"), Some(1));
    }

    use super::*;

    /// `label:urlaub` finds the photos of the label with that name; a name nobody gave finds nothing (it used to find
    /// all photos without a label).
    #[test]
    fn label_search_by_given_name() {
        use crate::label_names::{set_active, LabelNames, Set};
        let rows: Vec<Row> = [0u8, 1, 2].into_iter().map(|label| Row { image: label as i64 + 1, file: label as i64 + 1, label, ..Default::default() }).collect();
        let hits = |q: &str| evaluate(&Context { db: None, rows: &rows, folder_paths: &HashMap::new() }, &parse(q));
        assert_eq!(hits("label:urlaub"), [false, false, false], "no label has this name");
        set_active(LabelNames { set: Set::Custom, custom: ["", "Urlaub", "", "", ""].map(String::from), ..Default::default() });
        let found = (hits("label:urlaub"), hits("etikett:Urlaub"), hits("label:gelb"), hits("-label:urlaub"));
        set_active(LabelNames::default());
        assert_eq!(found, (vec![false, false, true], vec![false, false, true], vec![false, false, true], vec![true, true, false]));
        assert_eq!(hits("flag:vielleicht"), [false, false, false]);
    }

    /// 1.9: many changed files update the index incrementally (no rebuild), new photos go in, all are found.
    #[test]
    fn incremental_update_many() {
        let base = std::env::temp_dir().join(format!("graineo-search-inc-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&base).unwrap();
        let db = Db::open(&base.join("library.sqlite")).unwrap();
        let c = &db.conn;
        c.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own')", []).unwrap();
        c.execute("INSERT INTO folder(id, root, path) VALUES(1, 1, '')", []).unwrap();
        let add = |from: i64, to: i64| {
            for i in from..to {
                c.execute("INSERT INTO file(id, folder, name, format) VALUES(?1, 1, ?2, 'JPG')", params![i, format!("F{i}.JPG")]).unwrap();
                c.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [i]).unwrap();
            }
        };
        add(1, 1201);
        build_index(&db).unwrap();
        let count = |q: &str| -> i64 { c.query_row("SELECT count(*) FROM search_trigram WHERE search_trigram MATCH ?1", [q], |r| r.get(0)).unwrap() };
        assert_eq!(count("jpg"), 1200);
        // 1 200 files get a new camera: more than the former limit of 500
        c.execute("UPDATE file SET camera = 'Zebracam'", []).unwrap();
        let files: Vec<i64> = (1..1201).collect();
        let before = db.info("search_index");
        assert_eq!(update_files(&db, &files).unwrap(), 1200);
        assert_eq!(count("zebracam"), 1200);
        assert_eq!(db.info("search_index"), before, "no rebuild");
        // new photos, one removed
        add(1201, 1301);
        c.execute("DELETE FROM file WHERE id = 5", []).unwrap();
        assert_eq!(add_missing(&db, true).unwrap(), 100);
        assert_eq!(count("jpg"), 1299);
        assert_eq!(add_missing(&db, true).unwrap(), 0, "nothing new");
        // the entries of removed photos go once a day
        c.execute("DELETE FROM file WHERE id = 6", []).unwrap();
        add_missing(&db, true).unwrap();
        assert_eq!(count("jpg"), 1299);
        db.set_info(COMPARED, "0").unwrap();
        add_missing(&db, true).unwrap();
        assert_eq!(count("jpg"), 1298);
        // an entry that got lost, in either index, below the mark: the daily comparison heals it, ⌘Z asks for it at once
        for table in ["search_word", "search_trigram"] {
            c.execute(&format!("DELETE FROM {table} WHERE rowid = (SELECT id FROM image WHERE file = 7)"), []).unwrap();
            assert_eq!(add_missing(&db, true).unwrap(), 0, "{table}: not looked at every time");
            compare_soon(c).unwrap();
            assert_eq!(add_missing(&db, true).unwrap(), 1, "{table}");
        }
        assert_eq!(count("jpg"), 1298);
        drop(db);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stems() {
        assert_eq!(root(&fold_text("Wände")), "wand");
        assert_eq!(root(&fold_text("Wänden")), "wand");
        assert_eq!(root(&fold_text("Wand")), "wand");
        assert_eq!(root(&fold_text("Schimmel")), "schimmel");
        assert_eq!(fold_text("Straße"), "strasse");
        assert_eq!(distance("schimel", "schimmel"), 1);
    }

    #[test]
    fn syntax() {
        let a = parse("objektiv:20-35 blende:<=2.8 schimmel -auto \"alte wand\" a | b brennweite:20-35 zeit:<=1/60");
        assert_eq!(a.clauses.len(), 8);
        assert_eq!(a.clauses[0][0].kind, Kind::Field("lens".into(), Cmp::Text("20-35".into())));
        assert_eq!(a.clauses[1][0].kind, Kind::Field("aperture".into(), Cmp::Number("<=", 2.8)));
        assert!(a.clauses[3][0].negated);
        assert_eq!(a.clauses[4][0].kind, Kind::Word { text: "alte wand".into(), phrase: true, prefix: false });
        assert_eq!(a.clauses[5].len(), 2);
        assert_eq!(a.clauses[6][0].kind, Kind::Field("focal".into(), Cmp::Between(20.0, 35.0)));
        let z = parse("zeit:<=1/60");
        assert_eq!(z.clauses[0][0].kind, Kind::Field("shutter".into(), Cmp::Number("<=", 1.0 / 60.0)));
        assert_eq!(parse("wand ODER mauer").clauses.len(), 1);
    }

    /// A single value finds exactly its list row: neighbours are never mixed up, nothing is missed.
    #[test]
    fn single_value_exact() {
        let hit = |field: &str, q: &str, v: f64| -> bool {
            match &parse(q).clauses[0][0].kind {
                Kind::Field(f, c) => {
                    assert_eq!(f, canon(field));
                    number_ok(Some(v), c, canon(field))
                }
                _ => panic!("{q}"),
            }
        };
        // shutter speed: stored values are slightly off
        assert!(hit("zeit", "zeit:1/900", 1.0 / 900.0));
        assert!(hit("zeit", "zeit:1/900", 0.0011105));
        assert!(!hit("zeit", "zeit:1/900", 0.0011));
        assert!(!hit("zeit", "zeit:1/900", 1.0 / 800.0));
        assert!(!hit("zeit", "zeit:1/125", 1.0 / 100.0));
        assert!(hit("zeit", "zeit:1/125", 0.008));
        assert!(hit("zeit", "zeit:1/3", 0.3333));
        assert!(!hit("zeit", "zeit:1/3", 0.5));
        assert!(hit("zeit", "zeit:0,8", 0.8));
        assert!(!hit("zeit", "zeit:0,8", 1.0));
        assert!(hit("zeit", "zeit:1", 1.0));
        // focal length and aperture
        assert!(hit("brennweite", "brennweite:35", 35.0));
        assert!(!hit("brennweite", "brennweite:35", 35.5));
        assert!(hit("brennweite", "brennweite:35.5", 35.5));
        assert!(hit("blende", "blende:2", 2.0));
        assert!(!hit("blende", "blende:2", 2.2));
        assert!(hit("blende", "blende:2.8", 2.83));
        assert!(hit("iso", "iso:200", 200.0));
        assert!(!hit("iso", "iso:200", 250.0));
        // keys and back
        for (f, v) in [("zeit", 1.0 / 900.0), ("zeit", 0.8), ("brennweite", 35.5), ("blende", 2.8), ("iso", 3200.0)] {
            let k = value_key(f, v);
            assert_eq!(value_key(f, key_value(f, k)), k, "{f} {v}");
        }
        // old syntax (groups, several values) still parses and works
        assert_eq!(parse("iso:200 | iso:400").clauses[0].len(), 2);
        match &parse("brennweite:29-35").clauses[0][0].kind {
            Kind::Field(_, c) => assert!(number_ok(Some(30.0), c, "focal") && !number_ok(Some(50.0), c, "focal")),
            _ => panic!(),
        }
    }

    /// `person:` (face or person keyword), `ort:` (below "Orte"), `sammlung:`.
    #[test]
    fn person_place_collection_fields() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO file(id, folder, name, format) VALUES(1, 1, 'a.jpg', 'JPG'), (2, 1, 'b.jpg', 'JPG'), (3, 1, 'c.jpg', 'JPG');
                 INSERT INTO image(id, file) VALUES(1, 1), (2, 2), (3, 3);
                 INSERT INTO keyword(id, name, parent, person) VALUES(1, 'Orte', NULL, 0), (2, 'Italien', 1, 0), (3, 'Rom', 2, 0), (4, 'Christa M.', NULL, 1), (5, 'Rom-Reise', NULL, 0);
                 INSERT INTO image_keyword(image, keyword) VALUES(1, 3), (2, 4), (3, 5);
                 INSERT INTO collection(id, name, kind) VALUES(1, 'Urlaub 2020', 0);
                 INSERT INTO collection_image(collection, image) VALUES(1, 3);",
            )
            .unwrap();
        let rows: Vec<Row> = (1..=3).map(|i| Row { image: i, file: i, folder: 1, name: format!("{i}.jpg"), format: "JPG".into(), ..Default::default() }).collect();
        let folders = HashMap::new();
        let k = Context { db: Some(&db), rows: &rows, folder_paths: &folders };
        assert_eq!(evaluate(&k, &parse("ort:rom")), vec![true, false, false], "only the place, not the keyword Rom-Reise");
        assert_eq!(evaluate(&k, &parse("ort:italien")), vec![true, false, false], "the parent place finds its children");
        assert_eq!(evaluate(&k, &parse("person:christa")), vec![false, true, false]);
        assert_eq!(evaluate(&k, &parse("sammlung:urlaub")), vec![false, false, true]);
        // keyword: a parent term finds the photos of its children (also in smart collections, which are searches)
        assert_eq!(evaluate(&k, &parse("keyword:orte")), vec![true, false, false], "Orte › Italien › Rom");
        assert_eq!(evaluate(&k, &parse("kw:italien")), vec![true, false, false]);
        assert_eq!(evaluate(&k, &parse("keyword:rom")), vec![true, false, true], "Rom and Rom-Reise");
        assert_eq!(place_keywords(&db), HashSet::from([2, 3]));
        // paths: "Paris" below places and below people are told apart
        db.conn.execute_batch("INSERT INTO keyword(id, name, parent) VALUES(6, 'Paris', 1), (7, 'Personen', NULL), (8, 'Paris', 7); INSERT INTO image_keyword(image, keyword) VALUES(2, 6), (3, 8);").unwrap();
        assert_eq!(evaluate(&k, &parse("keyword:=\"Paris\"")), vec![false, true, true], "by name: both");
        assert_eq!(evaluate(&k, &parse("keyword:=\"Orte > Paris\"")), vec![false, true, false], "exactly the place");
        assert_eq!(evaluate(&k, &parse("keyword:=\"Personen › Paris\"")), vec![false, false, true]);
        assert_eq!(evaluate(&k, &parse("keyword:\"Italien > Rom\"")), vec![true, false, false], "the end of a path");
        assert_eq!(evaluate(&k, &parse("keyword:=\"Italien > Rom\"")), vec![false, false, false], "exact = from the top");
        assert_eq!(evaluate(&k, &parse("keyword:=\"Orte > Italien\"")), vec![true, false, false], "with the children below");
    }

    /// Without a catalogue (browser, viewed folder) the rows alone are searched: name, camera, lens, year, exposure
    /// find exactly their photos with the same syntax; what only the catalogue knows finds nothing and says so.
    #[test]
    fn rows_alone_without_catalogue() {
        let mk = |i: i64, name: &str, cam: &str, lens: &str, cap: &str, iso: i64| Row {
            image: i,
            folder: -1,
            name: name.into(),
            format: "JPG".into(),
            camera: Some(cam.into()),
            lens: Some(lens.into()),
            capture: Some(cap.into()),
            iso: Some(iso),
            focal: Some(35.0),
            ..Default::default()
        };
        let rows = vec![
            mk(1, "IMG_0001.jpg", "Canon EOS R5", "RF 35mm F1.8", "2021-05-01T10:00:00", 100),
            mk(2, "DSCF1234.jpg", "FUJIFILM X100V", "Fujinon 23mm", "2022-07-02T11:00:00", 800),
            mk(3, "IMG_0003.jpg", "Canon EOS R5", "RF 24-70mm", "2022-08-03T12:00:00", 3200),
        ];
        let folders = HashMap::new();
        let k = Context { db: None, rows: &rows, folder_paths: &folders };
        let find = |q: &str| evaluate(&k, &parse(q));
        assert_eq!(find("dscf"), vec![false, true, false], "free word: file name");
        assert_eq!(find("1234"), vec![false, true, false], "free word: part of the name");
        assert_eq!(find("fujifilm"), vec![false, true, false], "free word: camera");
        assert_eq!(find("camera:\"Canon EOS R5\""), vec![true, false, true]);
        assert_eq!(find("camera:=\"Canon EOS R5\" lens:70mm"), vec![false, false, true]);
        assert_eq!(find("year:2022"), vec![false, true, true]);
        assert_eq!(find("iso:>=800"), vec![false, true, true]);
        assert_eq!(find("-camera:canon"), vec![false, true, false]);
        assert_eq!(find("name:img year:2021"), vec![true, false, false]);
        assert_eq!(find("date:2022-07"), vec![false, true, false]);
        // the catalogue's fields: no hit, and the caller can tell
        assert_eq!(find("keyword:Rom"), vec![false; 3]);
        assert!(needs_catalog(&parse("keyword:Rom")) && needs_catalog(&parse("camera:canon person:x")));
        assert!(!needs_catalog(&parse("camera:canon iso:100 dscf")));
        assert!(needs_file_header(&parse("camera:canon")) && needs_file_header(&parse("dscf")) && !needs_file_header(&parse("name:img rating:3")));
    }

    /// Every name of a field gives the same query (base form inside), quoted values can be negated,
    /// a field without value is no condition, weekday and time of day.
    #[test]
    fn all_field_names() {
        for d in &crate::search_fields::FIELD_DEFS {
            for n in crate::search_fields::names(d) {
                let q = parse(&format!("{n}:5"));
                match &q.clauses[0][0].kind {
                    Kind::Field(f, _) => assert_eq!(f, d.id, "{n}"),
                    k => panic!("{n}: {k:?}"),
                }
            }
        }
        assert_eq!(parse("kamera:X100V"), parse("camera:X100V"));
        assert_eq!(parse("cam:X100V"), parse("camera:X100V"));
        assert_eq!(parse("カメラ：X100V"), parse("camera:X100V"));
        assert_eq!(parse("Stichwort:Baum"), parse("kw:Baum"));
        let q = parse("-camera:\"Canon EOS\"");
        assert!(q.clauses[0][0].negated);
        assert_eq!(q.clauses[0][0].kind, Kind::Field("camera".into(), Cmp::Text("canon eos".into())));
        // a quoted literal stays a word
        assert!(matches!(parse("\"-x\"").clauses[0][0].kind, Kind::Word { .. }));
        assert!(matches!(parse("\"kamera:x\"").clauses[0][0].kind, Kind::Word { .. }));
        // while typing: no condition, no full-text word "camera"
        assert!(parse("camera:").clauses.is_empty());
        assert!(parse("camera:\"\"").clauses.is_empty());
        assert_eq!(parse("rom camera:\"\"").clauses.len(), 1);
        // weekday and time of day
        let mut z = Row { image: 1, file: 1, folder: 1, name: "a".into(), format: "JPG".into(), ..Default::default() };
        z.capture = Some("2024-05-04T19:30:00".into()); // Saturday evening
        let hit = |q: &str, z: &Row| match &parse(q).clauses[0][0].kind {
            Kind::Field(f, c) => number_matches(f, c, z),
            _ => false,
        };
        assert_eq!(weekday_of(&z), Some(6));
        assert!(hit("weekday:sa", &z) && hit("wochentag:samedi", &z) && hit("wd:6", &z) && hit("weekday:wochenende", &z) && hit("weekday:fr-so", &z));
        assert!(!hit("weekday:mo", &z));
        assert!(hit("time:abend", &z) && hit("tageszeit:evening", &z) && hit("time:>=19", &z) && hit("time:18-20", &z));
        assert!(!hit("time:morgen", &z) && !hit("time:7", &z));
        // the shutter speed keeps its former German name "zeit"
        assert_eq!(parse("zeit:1/60"), parse("shutter:1/60"));
        z.capture = Some("2000-01-01T03:00:00".into());
        assert_eq!(weekday_of(&z), Some(6));
        assert!(hit("time:nacht", &z));
    }

    #[test]
    fn file_name_fragment() {
        assert!(only_alnum("DP2M5436.X3F").contains(&only_alnum("5436")));
        assert!(only_alnum("DP2M5436.X3F").contains(&only_alnum("DP2M_5436")));
        assert!(!only_alnum("DP2M5436.X3F").contains(&only_alnum("5437")));
        // plain digits from two characters on, everything else from three
        for (q, want) in [("19", Some("19")), (" 19 ", Some("19")), ("191", Some("191")), ("1", None), ("dp", None), ("2m", None), ("2.8", None), ("dp2", Some("dp2")), ("", None)] {
            assert_eq!(name_fragment(q).as_deref(), want, "{q:?}");
        }
    }

    /// Two digits find file names in the middle, two letters do not; the same with and without a catalogue.
    #[test]
    fn two_digits_find_the_middle_of_file_names() {
        let base = std::env::temp_dir().join(format!("graineo-search-digits-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&base).unwrap();
        let db = Db::open(&base.join("library.sqlite")).unwrap();
        let c = &db.conn;
        c.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own')", []).unwrap();
        c.execute("INSERT INTO folder(id, root, path) VALUES(1, 1, '')", []).unwrap();
        let names = ["DP3M0191.X3F", "IMG_1912.CR2", "IMG_5436.CR2", "19.jpg"];
        for (i, name) in names.iter().enumerate() {
            c.execute("INSERT INTO file(id, folder, name, format) VALUES(?1, 1, ?2, 'X')", params![i as i64 + 1, name]).unwrap();
            c.execute("INSERT INTO image(id, file) VALUES(?1, ?1)", [i as i64 + 1]).unwrap();
        }
        build_index(&db).unwrap();
        let rows: Vec<Row> = names.iter().enumerate().map(|(i, n)| Row { image: i as i64 + 1, file: i as i64 + 1, folder: 1, name: n.to_string(), format: "X".into(), ..Row::default() }).collect();
        let paths = HashMap::new();
        for db in [Some(&db), None] {
            let hits = |q: &str| evaluate(&Context { db, rows: &rows, folder_paths: &paths }, &parse(q));
            assert_eq!(hits("19"), [true, true, false, true], "catalogue: {}", db.is_some());
            assert_eq!(hits("191"), [true, true, false, false]);
            assert_eq!(hits("43"), [false, false, true, false]);
        }
        // two letters: beginnings of words only
        let hits = |q: &str| evaluate(&Context { db: Some(&db), rows: &rows, folder_paths: &paths }, &parse(q));
        assert_eq!(hits("mg"), [false; 4]);
        assert_eq!(hits("im"), [false; 4], "a filler word");
        drop(db);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Measurement: the name part of the search over 60 000 made-up photos
    /// (`cargo test --release -p library name_search_speed -- --ignored --nocapture`).
    #[test]
    #[ignore = "measurement"]
    fn name_search_speed() {
        let rows: Vec<Row> = (0..60_000i64).map(|i| Row { image: i + 1, file: i + 1, folder: 1, name: format!("DP{}M{:04}_{:02}.X3F", i % 3 + 1, i % 10_000, i % 97), format: "X3F".into(), ..Row::default() }).collect();
        for q in ["19", "191", "ab"] {
            let mut ms: Vec<f64> = (0..15)
                .map(|_| {
                    let t = sysdirs::clock::Instant::now();
                    let n = name_fragment(q).map_or(0, |f| rows.iter().filter(|z| name_contains(z, &f)).count());
                    std::hint::black_box(n);
                    t.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            ms.sort_by(f64::total_cmp);
            println!("name-search {q:?}: median {:.2} ms, max {:.2} ms, 60000 rows", ms[7], ms[14]);
        }
    }

    #[test]
    fn flag() {
        let t = "Schimmel an der Wand, feuchte Wände im Bad.";
        let h = highlight(t, &["wande".into(), "schimmel".into()]);
        let w: Vec<&str> = h.iter().map(|&(a, e)| &t[a..e]).collect();
        assert_eq!(w, vec!["Schimmel", "Wand", "Wände"]);
    }

    /// Field terms in every interface language: names and values the interface shows are understood.
    #[test]
    fn field_terms_in_all_languages() {
        let understood = |q: &str| {
            let a = parse(q);
            match a.clauses.as_slice() {
                [c] => match c.as_slice() {
                    [t] => match &t.kind {
                        Kind::Field(f, cmp) => value_understood(f, cmp),
                        _ => false,
                    },
                    _ => false,
                },
                _ => false,
            }
        };
        for q in [
            "lens:24-70", "objektiv:24-70", "objectif:35", "objetivo:35", "レンズ:35", "camera:X100V", "kamera:X100V",
            "aperture:<=2.8", "blende:<=2.8", "focal:20-35", "iso:>=1600", "shutter:<=1/60", "zeit:<=1/60",
            "date:>2020-05", "date:<30d", "date:>1y", "year:2020", "month:7", "day:15", "rating:>=3", "sterne:>=3",
            "weekday:sa", "weekday:sat", "weekday:sam", "weekday:sab", "weekday:土", "wochentag:sa", "weekday:6",
            "weekday:weekend", "weekday:week-end", "weekday:週末", "weekday:sábado", "weekday:土曜日",
            "time:abend", "time:evening", "time:soir", "time:noche", "time:tarde", "time:夜", "time:tagsüber",
            "time:daytime", "time:journée", "time:día", "time:日中", "time:6-9", "time:>=20",
            "label:red", "label:rot", "label:verte", "label:morada", "label:赤", "etikett:rot",
            "flag:picked", "flag:markiert", "flag:flagged", "flag:marqué", "flag:retenue", "flag:marcada", "flag:フラグ付き",
            "flag:rejected", "flag:rejetée", "flag:rechazada", "flag:除外", "flag:none", "flag:aucun", "flag:なし",
            "ai:good", "ai:gut", "ai:fair", "ai:bonne", "ai:buena", "ai:良", "ai:中", "ai:除外", "ai:rejected",
            "aesthetic:>=80", "ästhetik:50-75", "ae:90",
            "aesthetic.personal:>=75", "ästhetik.persönlich:>=75", "ae.g:90-100", "aesthetic.topiq:<50", "ästhetik.einer:>=80", "ae.all:>=60",
            "has:person", "no:keyword", "hat:person", "ohne:stichwort", "edited:<2d", "imported:<1w", "format:X3F",
        ] {
            assert!(understood(q), "{q}");
        }
        for q in ["weekday:xyz", "label:pink", "label:kunde", "flag:vielleicht", "ai:super", "time:<=1/60", "aperture:gross", "edited:bald"] {
            assert!(!understood(q), "{q}");
        }
        // Spanish "tarde" is the evening, as the interface shows it
        assert_eq!(crate::search_fields::time_of_day_named("tarde"), Some(3));
    }

    /// `date:<30d` is an age, `date:<2020` stays a date; the edges, future and missing capture times.
    #[test]
    fn capture_date_in_the_last_days() {
        let now = 1_796_000_000i64;
        let day = 86_400;
        let row = |c: Option<String>| Row { capture: c, ..Default::default() };
        let rows = vec![row(Some(local_stamp(now - 3600))), row(Some(local_stamp(now - 29 * day))), row(Some(local_stamp(now - 31 * day))), row(Some(local_stamp(now + 3600))), row(Some(local_stamp(now + 400 * day))), row(None)];
        assert_eq!(captured_within(&rows, true, 30 * day, now), [true, true, false, true, false, false]);
        assert_eq!(captured_within(&rows, false, 30 * day, now), [false, false, true, false, false, false]);
        assert_eq!(capture_age("<30d"), Some((true, 30 * day)));
        assert_eq!(capture_age(">2w"), Some((false, 14 * day)));
        for t in ["<2020", "<=2020-05", ">2020", "30d", "2020", "<30x"] {
            assert_eq!(capture_age(t), None, "{t}");
        }
        // through the language, against the clock
        let rows: Vec<Row> = [3600, 20 * day, 40 * day].iter().enumerate().map(|(i, s)| Row { image: i as i64, capture: Some(local_stamp(crate::now() - s)), ..Default::default() }).collect();
        let folders = HashMap::new();
        let find = |q: &str| evaluate(&Context { db: None, rows: &rows, folder_paths: &folders }, &parse(q));
        assert_eq!(find("date:<30d"), [true, true, false]);
        assert_eq!(find("datum:<=1m"), [true, true, false]);
        assert_eq!(find("-date:<30d"), [false, false, true]);
        assert_eq!(find("date:>30d"), [false, false, true]);
        assert_eq!(find("date:>2009-07-24"), [true; 3]);
        assert!(holds_age(&parse("rating:3 date:<30d")) && holds_age(&parse("edited:<7d")));
        assert!(!holds_age(&parse("date:<2020 date:2020-05 camera:30d")));
    }

    #[test]
    fn aesthetic_fields_per_choice() {
        use crate::aesthetic::choice::PhotoRanks;
        let z = Row { aesthetic: Some(80), aesthetic_ranks: PhotoRanks::new([Some(80), Some(40), None], [true, true, false]), ..Default::default() };
        let hit = |q: &str| match parse(q).clauses.as_slice() {
            [c] => match c.as_slice() {
                [t] => match &t.kind {
                    Kind::Field(f, cmp) => number_matches(f, cmp, &z),
                    _ => panic!("{q}"),
                },
                _ => panic!("{q}"),
            },
            _ => panic!("{q}"),
        };
        assert!(hit("aesthetic:>=75"));
        assert!(hit("ästhetik.persönlich:>=75"));
        assert!(!hit("aesthetic.general:>=75"));
        assert!(hit("ae.g:30-50"));
        assert!(!hit("aesthetic.topiq:>=0"));
        assert!(hit("ästhetik.einer:>=80"));
        assert!(!hit("ae.all:>=50"));
        assert!(hit("ae.all:40"));
    }

    #[test]
    fn smart_rules() {
        assert_eq!(lightroom_rules("s = { { criteria = \"rating\", operation = \">=\", value = 5, }, combine = \"intersect\", }").as_deref(), Some("rating:>=5"));
        assert_eq!(lightroom_rules("s = { { criteria = \"keywords\", operation = \"empty\", }, combine = \"intersect\", }").as_deref(), Some("no:keyword"));
        assert_eq!(lightroom_rules("s = { { criteria = \"captureTime\", operation = \">\", value = \"2009-07-24\", value2 = \"2009-10-24\", }, combine = \"intersect\", }").as_deref(), Some("date:>2009-07-24"));
        assert_eq!(lightroom_rules("s = { { criteria = \"camera\", operation = \"==\", value = \"iPhone\", value2 = \"\", }, combine = \"intersect\", }").as_deref(), Some("camera:iPhone"));
        assert_eq!(lightroom_rules("s = { { criteria = \"touchTime\", operation = \"inLast\", value = 2, value_units = \"days\", }, combine = \"intersect\", }").as_deref(), Some("edited:<2d"));
        assert_eq!(lightroom_rules("s = { { criteria = \"touchTime\", operation = \"inLast\", value = 10, value2 = 1, value_units = \"weeks\", }, combine = \"intersect\", }").as_deref(), Some("edited:<10w"));
        assert_eq!(old_state("<10w"), Some((true, 70 * 86400)));
        assert!(lightroom_rules("s = { { criteria = \"sdktext:com.jkeir.lightroom.finddupes2.DupesId\", operation = \"notEmpty\", }, combine = \"intersect\", }").is_none());
    }
}
