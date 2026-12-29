//! Taking over another program's catalog (Capture One; also a folder of DxO/Nikon/XMP sidecars) into the library.
//!
//! The readers (crate `foreign_catalog`) turn the source into neutral photos; this module finds or brings each one
//! into the library ([`crate::foreign_place`]) and applies its values:
//! - origin (`foreign_origin`, one row per photo and per variant: importing again never makes a duplicate),
//! - the foreign label kept raw (`foreign_label`) and mapped with [`crate::foreign_label_map::map`]: only a clear
//!   mapping changes the photo's label; ambiguous or unknown values stay open questions
//!   ([`crate::foreign_questions`]) and leave the label as it is,
//! - stars, flag, label and keywords by the three-way rule ([`crate::foreign_merge`], base `foreign_state`):
//!   a catalog value is taken only while the graineo value is unchanged since the last import; conflicts are
//!   reported, nothing is overwritten silently,
//! - albums as collections below one collection set per program (smart albums are named in the report: their rule is
//!   not evaluated and they have no members); a photo joins its albums on its first import or when the album is new,
//!   so a photo taken out of a collection in graineo is not put back,
//! - further variants (Capture One) and copies (DxO) as virtual copies of the photo, each with its own values.
//!
//! No develop settings are taken over. The run of the takeover is kind `foreign` (like the Lightroom takeover it is not
//! "Zuletzt importiert").
//!
//! Work in the background ([`start`]) in blocks: reading the disk and copying outside any transaction, then one short
//! transaction per block (retried while another writer holds the library), a pause between blocks, stepping back
//! while background work is paused (`crate::upkeep`), cancellable ([`Control::cancel`]); what is done stays done, and
//! running it again continues (everything is found again by its origin or content).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use foreign_catalog::{CollectionKind, ForeignImport, ForeignPhoto, ReadOptions, SourceKind, Storage};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::Db;
use crate::foreign_label_map::{self, Mapping, Program};
use crate::foreign_merge::{self, Field, Values};
use crate::foreign_store::{self, Kept, Origin};
use crate::not_in_catalog::with_retry;

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Groups (photo with its variants) per block: one short transaction each.
const BLOCK: usize = 200;

/// The library's program key for a reader's program.
pub fn program_of(p: foreign_catalog::Program) -> Program {
    match p {
        foreign_catalog::Program::CaptureOne => Program::CaptureOne,
        foreign_catalog::Program::DxoPhotoLab => Program::DxO,
        foreign_catalog::Program::Nikon => Program::Nikon,
        foreign_catalog::Program::Xmp => Program::Xmp,
    }
}

/// Name of a program in collection sets and keywords made from its data (a proper name, not translated).
pub fn program_name(p: Program) -> &'static str {
    match p {
        Program::Lightroom => "Lightroom",
        Program::CaptureOne => "Capture One",
        Program::DxO => "DxO PhotoLab",
        Program::Nikon => "Nikon",
        Program::Xmp => "XMP",
    }
}

/// What to do with originals kept inside the catalog ("managed").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Managed {
    /// copy them (verified) into this folder and take the copies in
    Copy { target: PathBuf },
    /// take them in where they are (inside the catalog package)
    InPlace,
    /// leave them out (counted as skipped)
    Skip,
}

/// A takeover to run.
#[derive(Clone, Debug)]
pub struct Plan {
    pub source: PathBuf,
    pub kind: SourceKind,
    /// further variants / copies as virtual copies (default on); off: only the selected variant
    pub variants_as_copies: bool,
    pub collections: bool,
    pub keywords: bool,
    /// title and caption by the three-way rule (default on; only where the photo has none on the first import)
    pub titles: bool,
    pub managed: Managed,
    /// confirmed folder moves for missing photos ([`crate::foreign_place::suggest_moves`])
    pub moves: Vec<crate::foreign_place::Move>,
}

impl Plan {
    pub fn new(source: PathBuf, kind: SourceKind, managed: Managed) -> Plan {
        Plan { source, kind, variants_as_copies: true, collections: true, keywords: true, titles: true, managed, moves: Vec::new() }
    }

    pub fn read_options(&self) -> ReadOptions {
        ReadOptions { all_variants: self.variants_as_copies, ..ReadOptions::default() }
    }
}

/// Counts of one kind (photos or virtual copies). `total` = the sum of the others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub total: usize,
    /// new in the library
    pub added: usize,
    /// in the library already (same source, same file, or same content): values merged
    pub present: usize,
    /// file missing (or its photo missing, for a copy): nothing added
    pub not_found: usize,
    /// left out by the plan (managed originals with [`Managed::Skip`])
    pub skipped: usize,
    pub failed: usize,
    /// not reached (cancelled)
    pub left: usize,
}

impl Counts {
    pub fn adds_up(&self) -> bool {
        self.added + self.present + self.not_found + self.skipped + self.failed + self.left == self.total
    }
}

/// A photo whose own values kept different catalog values out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Conflict {
    pub image: i64,
    pub name: String,
    pub fields: Vec<&'static str>,
}

/// Summary of a takeover.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub source: String,
    pub program: String,
    pub catalog_id: String,
    pub run: i64,
    pub photos: Counts,
    pub copies: Counts,
    /// photos with at least one conflict (listed up to 2000 in `conflicts`)
    pub conflict_count: usize,
    pub conflicts: Vec<Conflict>,
    /// photos and copies whose label waits for an answer
    pub open_labels: usize,
    pub collections_created: usize,
    pub smart_albums: Vec<String>,
    /// files of the photos not found (up to 2000)
    pub missing: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub cancelled: bool,
    pub ms: u128,
    /// the longest transaction applying a block (the library is locked for writing that long at most by this step)
    pub longest_block_ms: u128,
}

/// Steering and progress of a running takeover (shared with the caller).
#[derive(Default)]
pub struct Control {
    cancel: AtomicBool,
    pause: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
}

impl Control {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    /// Hold the takeover between two blocks (what is done stays; [`Control::cancel`] ends a paused run too).
    pub fn set_paused(&self, on: bool) {
        self.pause.store(on, Ordering::SeqCst);
    }
    pub fn paused(&self) -> bool {
        self.pause.load(Ordering::SeqCst)
    }
    /// (photos and copies handled, all)
    pub fn progress(&self) -> (usize, usize) {
        (self.done.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed))
    }
}

/// A takeover running in the background.
pub struct Job {
    pub control: Arc<Control>,
    result: Mutex<Option<R<Report>>>,
}

impl Job {
    /// The report when finished.
    pub fn result(&self) -> Option<R<Report>> {
        self.result.lock().ok()?.clone()
    }
}

/// Run `plan` on its own thread at background priority with its own connection to the library at `db_path`.
pub fn start(db_path: PathBuf, plan: Plan) -> Arc<Job> {
    let job = Arc::new(Job { control: Arc::new(Control::default()), result: Mutex::new(None) });
    let j = job.clone();
    let _ = std::thread::Builder::new().name("foreign-import".into()).spawn(move || {
        let _job = crate::conn::as_job();
        pools::platform::background_priority();
        let r = Db::open(&db_path).map_err(|e| e.to_string()).and_then(|db| import(&db, &plan, &j.control));
        if let Ok(mut g) = j.result.lock() {
            *g = Some(r);
        }
    });
    job
}

/// One photo with its further variants (virtual copies), all of the same file.
struct Group {
    master: usize,
    copies: Vec<usize>,
}

fn groups(photos: &[ForeignPhoto]) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut by_path: HashMap<&Path, usize> = HashMap::new();
    for (i, p) in photos.iter().enumerate() {
        match by_path.get(p.path.as_path()) {
            Some(&g) if p.is_virtual_copy || p.variant_index.unwrap_or(0) > 0 => out[g].copies.push(i),
            _ => {
                by_path.insert(p.path.as_path(), out.len());
                out.push(Group { master: i, copies: Vec::new() });
            }
        }
    }
    out
}

/// Read the source of `plan` and take it over (see module docs). Runs on the calling thread.
pub fn import(db: &Db, plan: &Plan, control: &Control) -> R<Report> {
    if crate::move_job::active() {
        return Err("Ein Verschieben läuft oder ist angehalten – Übernahme erst, wenn es fertig oder beendet ist".into());
    }
    let source = foreign_catalog::read(&plan.source, plan.kind, &plan.read_options()).map_err(|e| e.to_string())?;
    import_read(db, plan, source, control)
}

/// [`import`] for a source read already.
pub fn import_read(db: &Db, plan: &Plan, mut source: ForeignImport, control: &Control) -> R<Report> {
    let t0 = sysdirs::clock::Instant::now();
    let program = program_of(source.source.program);
    let catalog_id = source.source.catalog_id.clone().unwrap_or_default();
    let mut rep = Report { source: plan.source.display().to_string(), program: program.key().into(), catalog_id: catalog_id.clone(), ..Default::default() };
    rep.warnings = source.warnings.iter().map(|w| format!("{:?}: {}", w.code, w.detail)).collect();
    if source.skipped.trashed > 0 {
        rep.warnings.push(format!("{} photos in the program's trash left out", source.skipped.trashed));
    }
    for p in source.photos.iter_mut().filter(|p| !p.online) {
        if let Some(q) = crate::foreign_place::relocate(&p.path, &plan.moves) {
            p.path = q;
            p.online = true;
        }
    }
    let list = groups(&source.photos);
    rep.photos.total = list.len();
    rep.copies.total = list.iter().map(|g| g.copies.len()).sum();
    control.total.store(source.photos.len(), Ordering::Relaxed);
    let kind = match plan.kind {
        SourceKind::CaptureOneCatalog => foreign_store::SourceKind::Catalog,
        SourceKind::NikonEmbedded => foreign_store::SourceKind::Embedded,
        _ => foreign_store::SourceKind::Sidecar,
    };
    let run = with_retry(|| db.new_run("foreign", &plan.source.to_string_lossy()).map_err(f))?;
    rep.run = run;
    let albums = if plan.collections { collections(db, program, &source, &mut rep)? } else { HashMap::new() };
    let ctx = Ctx { program, catalog_id: &catalog_id, kind, run, plan, albums: &albums, names: crate::label_names::active() };
    let mut handled = 0usize;
    for (n, block) in list.chunks(BLOCK).enumerate() {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        while control.paused() && !control.cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        if control.cancelled() || !crate::upkeep::wait_while_paused(&|| control.cancelled()) {
            rep.cancelled = true;
            let rest: Vec<&Group> = list[n * BLOCK..].iter().collect();
            rep.photos.left += rest.len();
            rep.copies.left += rest.iter().map(|g| g.copies.len()).sum::<usize>();
            break;
        }
        let placed = place_block(db, &ctx, &source.photos, block, &mut rep);
        let tb = sysdirs::clock::Instant::now();
        let applied = with_retry(|| apply_block(db, &ctx, &source.photos, block, &placed))?;
        rep.longest_block_ms = rep.longest_block_ms.max(tb.elapsed().as_millis());
        count(block, &placed, applied, &mut rep);
        handled += block.iter().map(|g| 1 + g.copies.len()).sum::<usize>();
        control.done.store(handled, Ordering::Relaxed);
    }
    rep.open_labels = db
        .conn
        .query_row(
            "SELECT count(*) FROM foreign_label fl JOIN foreign_origin fo ON fo.image_id = fl.image_id AND fo.program = fl.program AND fo.catalog_id = fl.catalog_id
             WHERE fo.run = ?1 AND fl.state IN ('ambiguous', 'unmapped')",
            [run],
            |r| r.get::<_, i64>(0),
        )
        .map_err(f)? as usize;
    rep.ms = t0.elapsed().as_millis();
    let json = serde_json::to_string(&rep).unwrap_or_default();
    let _ = with_retry(|| db.finish_run(run, (rep.photos.added + rep.copies.added) as i64, &json).map_err(f));
    if rep.photos.added > 0 {
        crate::upkeep::wake(false);
    }
    debug_assert!(rep.photos.adds_up() && rep.copies.adds_up());
    Ok(rep)
}

struct Ctx<'a> {
    program: Program,
    catalog_id: &'a str,
    kind: foreign_store::SourceKind,
    run: i64,
    plan: &'a Plan,
    albums: &'a HashMap<Vec<String>, i64>,
    names: crate::label_names::LabelNames,
}

/// Where the photo of a group is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placed {
    Present(i64),
    Added(i64),
    NotFound,
    Skipped,
    Failed,
}

impl Placed {
    fn image(self) -> Option<i64> {
        match self {
            Placed::Present(i) | Placed::Added(i) => Some(i),
            _ => None,
        }
    }
}

/// Find or bring in the photo of every group (disk work and short registering transactions, no long lock).
fn place_block(db: &Db, ctx: &Ctx, photos: &[ForeignPhoto], block: &[Group], rep: &mut Report) -> Vec<Placed> {
    let mut out = vec![Placed::Failed; block.len()];
    let mut in_place: BTreeMap<PathBuf, Vec<(usize, PathBuf)>> = BTreeMap::new();
    let mut paths = crate::foreign_place::Paths::new(db);
    let note = |rep: &mut Report, e: String| {
        if rep.errors.len() < 200 {
            rep.errors.push(e);
        }
    };
    for (gi, g) in block.iter().enumerate() {
        let p = &photos[g.master];
        match crate::foreign_place::known(db, &mut paths, ctx.program, ctx.catalog_id, &p.source_key, &p.path) {
            Ok(Some(i)) => {
                out[gi] = Placed::Present(i);
                continue;
            }
            Ok(None) => {}
            Err(e) => {
                note(rep, format!("{}: {e}", p.path.display()));
                continue;
            }
        }
        if !p.online {
            out[gi] = Placed::NotFound;
            if rep.missing.len() < 2000 {
                rep.missing.push(p.path.display().to_string());
            }
            continue;
        }
        let managed = p.storage == Storage::Managed;
        match (&ctx.plan.managed, managed) {
            (Managed::Skip, true) => out[gi] = Placed::Skipped,
            (Managed::Copy { target }, true) => {
                if let Some(i) = crate::foreign_place::content_in_library(db, &p.path) {
                    out[gi] = Placed::Present(i);
                    continue;
                }
                match crate::foreign_place::copy_managed(db, target, &p.path, ctx.run) {
                    Ok(i) => out[gi] = Placed::Added(i),
                    Err(e) => note(rep, format!("{}: {e}", p.path.display())),
                }
            }
            _ => {
                if let Some(d) = p.path.parent() {
                    in_place.entry(d.to_path_buf()).or_default().push((gi, p.path.clone()));
                }
            }
        }
    }
    for (dir, items) in in_place {
        let files: Vec<PathBuf> = items.iter().map(|(_, p)| p.clone()).collect();
        match crate::foreign_place::admit_in_place(db, &dir, &files, ctx.run) {
            Ok(found) => {
                for (gi, p) in items {
                    if let Some(&i) = found.get(&p) {
                        out[gi] = Placed::Added(i);
                    }
                }
            }
            Err(e) => note(rep, format!("{}: {e}", dir.display())),
        }
    }
    out
}

/// Count the outcome of a block that went through.
fn count(block: &[Group], placed: &[Placed], out: Applied, rep: &mut Report) {
    for (g, pl) in block.iter().zip(placed) {
        let c = &mut rep.photos;
        match pl {
            Placed::Present(_) => c.present += 1,
            Placed::Added(_) => c.added += 1,
            Placed::NotFound => c.not_found += 1,
            Placed::Skipped => c.skipped += 1,
            Placed::Failed => c.failed += 1,
        }
        if pl.image().is_none() {
            let n = g.copies.len();
            match pl {
                Placed::Skipped => rep.copies.skipped += n,
                Placed::Failed => rep.copies.failed += n,
                _ => rep.copies.not_found += n,
            }
        }
    }
    rep.copies.added += out.copies_added;
    rep.copies.present += out.copies_present;
    rep.copies.failed += out.copies_failed;
    rep.conflict_count += out.conflicts.len();
    for c in out.conflicts {
        if rep.conflicts.len() < 2000 {
            rep.conflicts.push(c);
        }
    }
}

/// What an [`apply_block`] that went through did.
#[derive(Default)]
struct Applied {
    copies_added: usize,
    copies_present: usize,
    copies_failed: usize,
    conflicts: Vec<Conflict>,
}

/// Apply the values of one block in one short transaction.
fn apply_block(db: &Db, ctx: &Ctx, photos: &[ForeignPhoto], block: &[Group], placed: &[Placed]) -> R<Applied> {
    let tx = db.begin_write()?;
    let mut out = Applied::default();
    for (g, pl) in block.iter().zip(placed) {
        let Some(image) = pl.image() else { continue };
        let first = matches!(pl, Placed::Added(_));
        let p = &photos[g.master];
        if let Some(c) = apply_photo(&tx, db, ctx, image, p, first)? {
            out.conflicts.push(c);
        }
        let file: i64 = tx.query_row("SELECT file FROM image WHERE id = ?1", [image], |r| r.get(0)).map_err(f)?;
        for &ci in &g.copies {
            let cp = &photos[ci];
            let found = foreign_store::image_of_source(&tx, ctx.program, ctx.catalog_id, &cp.source_key)?;
            let (copy, new) = match found {
                Some(c) => (c, false),
                None => {
                    let name = crate::sync::free_copy_name(&tx, file, None)?;
                    tx.execute("INSERT INTO image(file, copy, rating_time, changed, run) VALUES(?1, ?2, ?3, ?3, ?4)", params![file, name, crate::now(), ctx.run]).map_err(f)?;
                    (tx.last_insert_rowid(), true)
                }
            };
            match apply_photo(&tx, db, ctx, copy, cp, new) {
                Ok(c) => {
                    out.conflicts.extend(c);
                    if new {
                        out.copies_added += 1;
                    } else {
                        out.copies_present += 1;
                    }
                }
                Err(_) => out.copies_failed += 1,
            }
        }
    }
    tx.commit().map_err(f)?;
    Ok(out)
}

/// The photo's keyword paths ('|'-joined).
fn keyword_paths(conn: &Connection, image: i64) -> R<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for id in crate::keywords::ids_of(conn, image)? {
        out.insert(crate::keywords::segments(conn, id)?.join("|"));
    }
    Ok(out)
}

/// The keyword for a path, created if missing.
fn keyword_of(conn: &Connection, path: &[String]) -> R<Option<i64>> {
    let mut parent = None;
    for seg in path.iter().filter(|s| !s.trim().is_empty()) {
        parent = Some(crate::keywords::child(conn, parent, seg)?);
    }
    Ok(parent)
}

/// What a foreign label means for this photo: the mapping, a remembered non-label answer, and the label value for the
/// three-way rule (`None`: not clear, the label is left alone).
pub(crate) fn label_value(conn: &Connection, program: Program, native: &str, names: &crate::label_names::LabelNames) -> R<(Mapping, Option<Kept>, Option<u8>)> {
    let kept = foreign_store::saved_kept(conn, program, native)?;
    let saved = foreign_store::saved_choice(conn, program, native)?;
    let m = foreign_label_map::map(program, native, saved, names);
    let v = if kept.is_some() { None } else { m.label() };
    Ok((m, kept, v))
}

/// Apply one photo's (or variant's) values to library photo `image`. `first`: the photo is new in the library (it
/// joins its albums). Returns a conflict if own values kept catalog values out.
fn apply_photo(tx: &Connection, db: &Db, ctx: &Ctx, image: i64, p: &ForeignPhoto, first: bool) -> R<Option<Conflict>> {
    let (stars, flag, label, file, caption): (i64, i64, i64, i64, Option<String>) =
        tx.query_row("SELECT stars, flag, label, file, caption FROM image WHERE id = ?1", [image], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(f)?;
    let title: Option<String> = tx.query_row("SELECT title FROM image_meta WHERE image = ?1", [image], |r| r.get(0)).optional().map_err(f)?.flatten();
    // a text emptied in graineo stays empty (`text_fields::Own::Cleared`)
    let (title_cleared, caption_cleared) = (title.as_deref() == Some(""), caption.as_deref() == Some(""));
    let own = Values {
        stars: Some(stars.clamp(0, 5) as u8),
        flag: Some(flag.clamp(-1, 1) as i8),
        label: Some(label.clamp(0, 5) as u8),
        keywords: Some(keyword_paths(tx, image)?),
        title: Some(title.unwrap_or_default().trim().to_string()),
        caption: Some(caption.unwrap_or_default().trim().to_string()),
    };
    let old: Option<Values> = tx
        .query_row("SELECT value FROM foreign_state WHERE image_id = ?1 AND program = ?2 AND catalog_id = ?3", params![image, ctx.program.key(), ctx.catalog_id], |r| r.get::<_, String>(0))
        .optional()
        .map_err(f)?
        .and_then(|t| serde_json::from_str(&t).ok());
    let prev = foreign_store::label(tx, image, ctx.program, ctx.catalog_id)?;
    let native = p.label.as_ref().map(|l| l.native.clone());
    let (mapping, kept, label_v) = match &native {
        Some(n) => label_value(tx, ctx.program, n, &ctx.names)?,
        None => (Mapping::Mapped { label: 0, reason: foreign_label_map::Reason::NoLabel }, None, Some(0)),
    };
    let foreign = Values {
        stars: p.rating,
        flag: p.flag.map(|fl| match fl {
            foreign_catalog::Flag::Pick => 1,
            foreign_catalog::Flag::Reject => -1,
        }),
        label: label_v,
        keywords: ctx.plan.keywords.then(|| p.keywords.iter().map(|k| k.join("|")).collect()),
        title: ctx.plan.titles.then(|| p.title.clone().unwrap_or_default().trim().to_string()),
        caption: ctx.plan.titles.then(|| p.caption.clone().unwrap_or_default().trim().to_string()),
    };
    // the label's base is what was applied from the foreign label last time (an answer given since moved it); its
    // conflict needs a change of the raw value in the program, not only a new mapping
    let old = old.map(|o| Values { label: prev.as_ref().map(|s| s.applied.unwrap_or(0)).or(o.label), ..o });
    let mut merged = foreign_merge::merge(&own, old.as_ref(), &foreign);
    let native_changed = prev.as_ref().map(|s| s.native.as_str()) != Some(native.as_deref().unwrap_or(""));
    if !native_changed {
        merged.conflicts.retain(|c| *c != Field::Label);
    }
    let now = crate::now();
    let s = &merged.set;
    if s.stars.is_some() || s.flag.is_some() || s.label.is_some() {
        tx.execute(
            "UPDATE image SET stars = coalesce(?2, stars), flag = coalesce(?3, flag), label = coalesce(?4, label), rating_time = ?5, changed = ?5 WHERE id = ?1",
            params![image, s.stars.map(i64::from), s.flag.map(i64::from), s.label.map(i64::from), now],
        )
        .map_err(f)?;
    }
    if let Some(kw) = &s.keywords {
        let mut ids = Vec::new();
        for k in kw {
            let path: Vec<String> = k.split('|').map(str::to_string).collect();
            ids.extend(keyword_of(tx, &path)?);
        }
        // a catalog taken over by the user is a change like any other: a later reading of a sidecar (Foto/XMP-Datei) does not replace it
        crate::keywords::set_ids(db, image, &ids, now, true)?;
    }
    if let Some(t) = s.title.as_ref().filter(|_| !title_cleared) {
        let t = (!t.is_empty()).then_some(t.as_str());
        tx.execute("INSERT INTO image_meta(image, title) VALUES(?1, ?2) ON CONFLICT(image) DO UPDATE SET title = excluded.title", params![image, t]).map_err(f)?;
    }
    if let Some(c) = s.caption.as_ref().filter(|_| !caption_cleared) {
        let c = (!c.is_empty()).then_some(c.as_str());
        tx.execute("UPDATE image SET caption = ?2, changed = ?3 WHERE id = ?1", params![image, c, now]).map_err(f)?;
    }
    // the foreign label, kept raw; `applied` = the graineo label it gives when the photo has it now
    let final_label = s.label.map(i64::from).unwrap_or(label);
    if let Some(n) = &native {
        let applied = label_v.filter(|v| i64::from(*v) == final_label);
        foreign_store::put_label(tx, image, ctx.program, ctx.catalog_id, n, &mapping, applied)?;
        if let Some(k) = kept {
            tx.execute("UPDATE foreign_label SET state = ?4 WHERE image_id = ?1 AND program = ?2 AND catalog_id = ?3", params![image, ctx.program.key(), ctx.catalog_id, k.state()]).map_err(f)?;
            if k == Kept::AsKeyword {
                crate::foreign_questions::add_label_keyword(tx, image, ctx.program, n)?;
            }
        }
    } else if prev.is_some() {
        // the label was removed in the program: the row follows (raw value empty), the photo by the rule above
        foreign_store::put_label(tx, image, ctx.program, ctx.catalog_id, "", &mapping, (final_label == 0).then_some(0))?;
    }
    let state = serde_json::to_string(&foreign).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO foreign_state(image_id, program, catalog_id, value) VALUES(?1, ?2, ?3, ?4) ON CONFLICT(image_id, program, catalog_id) DO UPDATE SET value = excluded.value",
        params![image, ctx.program.key(), ctx.catalog_id, state],
    )
    .map_err(f)?;
    foreign_store::put_origin(tx, image, &Origin { program: ctx.program, catalog_id: ctx.catalog_id, source_key: &p.source_key, kind: ctx.kind, run: Some(ctx.run) })?;
    // albums: on the photo's first import from this source, or albums made now
    let first_here = first || old.is_none();
    for c in &p.collections {
        if let Some(&id) = ctx.albums.get(&c.path) {
            let made_now: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM foreign_collection_new WHERE id = ?1)", [id], |r| r.get(0)).unwrap_or(false);
            if first_here || made_now {
                Db::add_to_collection_in(tx, id, &[image]).map_err(f)?;
            }
        }
    }
    crate::store::queue_sidecar(tx, file)?;
    Ok((!merged.conflicts.is_empty()).then(|| Conflict { image, name: p.file_name.clone(), fields: merged.conflicts.iter().map(|c: &Field| c.key()).collect() }))
}

/// The collection tree of the source below one collection set per program; returns album path → collection. Smart
/// albums are named in the report. Collections that exist (same name at the same place) are used again.
fn collections(db: &Db, program: Program, source: &ForeignImport, rep: &mut Report) -> R<HashMap<Vec<String>, i64>> {
    let mut all: Vec<&foreign_catalog::ForeignCollection> = source.collections.iter().collect();
    for p in &source.photos {
        all.extend(p.collections.iter());
    }
    let mut out = HashMap::new();
    with_retry(|| {
        let tx = db.begin_write()?;
        // albums made by this run (temporary: photos already known join them too)
        tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS foreign_collection_new(id INTEGER PRIMARY KEY); DELETE FROM foreign_collection_new;").map_err(f)?;
        let top = crate::collection_order::find_or_create_set(&tx, program_name(program)).map_err(f)?;
        let mut made = 0usize;
        let mut smart = Vec::new();
        out.clear();
        for c in &all {
            if c.path.is_empty() || out.contains_key(&c.path) {
                continue;
            }
            if c.kind == CollectionKind::Smart {
                let name = c.path.join(" › ");
                if !smart.contains(&name) {
                    smart.push(name);
                }
                continue;
            }
            let mut parent = top;
            for (i, seg) in c.path.iter().enumerate() {
                let leaf = i + 1 == c.path.len();
                let kind = if leaf { 0 } else { 1 };
                let found: Option<i64> = tx.query_row("SELECT id FROM collection WHERE parent = ?1 AND name = ?2 AND kind = ?3", params![parent, seg, kind], |r| r.get(0)).optional().map_err(f)?;
                parent = match found {
                    Some(id) => id,
                    None => {
                        tx.execute("INSERT INTO collection(name, kind, parent) VALUES(?1, ?2, ?3)", params![seg, kind, parent]).map_err(f)?;
                        let id = tx.last_insert_rowid();
                        if leaf {
                            tx.execute("INSERT OR IGNORE INTO foreign_collection_new(id) VALUES(?1)", [id]).map_err(f)?;
                            made += 1;
                        }
                        id
                    }
                };
            }
            out.insert(c.path.clone(), parent);
        }
        tx.commit().map_err(f)?;
        rep.collections_created = made;
        rep.smart_albums = smart;
        Ok(())
    })?;
    if !rep.smart_albums.is_empty() {
        rep.warnings.push(format!("{} smart albums not taken over (their rules are not evaluated)", rep.smart_albums.len()));
    }
    Ok(out)
}
