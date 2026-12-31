//! The steps of copying or moving photos into the library, in the order they must happen:
//!
//! 1. [`copy_group`]: one photo (RAW+JPEG, sidecars, second copy) copied and verified past the file cache;
//! 2. [`register_batch`]: a batch of copies entered in the library (exactly these files, through the sync's writer),
//!    their checksums and origin stored, all of them in the run of the import;
//! 3. [`apply_details`]: collection, keywords, rating, label, copyright;
//! 4. [`dispose_batch`] ("move" only): originals into the Trash, only for photos whose copies are verified **and**
//!    entered, after checking that each original is still the file that was planned.
//!
//! "Hinzufügen" (in place) copies nothing: its one step is [`add_in_place`] (folders and photos entered where they
//! are, the run claimed, content twins found), followed by [`apply_details`].
//!
//! The import service ([`crate::import_service`]) calls them batch by batch; [`crate::card_import::run_import`] is a
//! synchronous shell over the same steps (one batch). There is no second way.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::params;

use crate::card_import::{Candidate, CollectionTarget, Options};
use crate::db::{Db, Root};
use crate::not_in_catalog::with_retry;

/// Where the copies of an import go.
pub struct Placement<'a> {
    pub target: &'a Path,
    /// subfolders by day, laid out by `pattern`
    pub by_date: bool,
    /// folder pattern ([`crate::folder_pattern`]; empty = default `YYYY/YYYY-MM-DD`)
    pub pattern: &'a str,
    /// second, equally verified copy (same structure)
    pub backup: Option<&'a Path>,
    /// a camera as the source (files are fetched through it)
    pub camera: Option<&'a dyn crate::import_source::Source>,
    /// camera names of the order (`{Camera}`, `{Sensor}` …; the table as it was when the import started)
    pub cameras: &'a crate::camera_names::Table,
    /// new file names (`None`: the photos keep theirs)
    pub naming: Option<&'a crate::import_naming::Naming>,
}

impl Placement<'_> {
    /// The folder the file `k` goes to below `base`: by its day and, when the pattern asks for it, its camera.
    pub fn dir(&self, base: &Path, k: &Candidate) -> PathBuf {
        if !(self.by_date && crate::card_import::is_day(&k.tag)) {
            return base.to_path_buf();
        }
        if !crate::folder_pattern::uses_camera(self.pattern) {
            return base.join(crate::folder_pattern::apply(self.pattern, &k.tag));
        }
        base.join(crate::folder_pattern::apply_for(self.pattern, &k.tag, &self.vars(k)))
    }

    /// What the camera of `k` puts into the pattern; the serial number is read from the file only when the pattern
    /// uses it and the scan did not bring it (a camera over USB has none to offer before the download).
    pub fn vars(&self, k: &Candidate) -> crate::folder_pattern::CameraVars {
        let mut body = k.body.clone();
        if (crate::folder_pattern::uses_serial(self.pattern) || self.naming.is_some_and(|n| n.uses_serial())) && body.as_ref().is_some_and(|b| b.serial.is_none()) && !crate::import_source::is_camera(&k.path) {
            if let Some(b) = body.as_mut() {
                b.serial = crate::exif::serial(&k.path, &k.format);
            }
        }
        self.cameras.vars(body.as_ref(), &k.format)
    }
}

/// One photo file copied and verified.
#[derive(Clone, Debug, PartialEq)]
pub struct Copied {
    pub source: PathBuf,
    pub dst: PathBuf,
    pub sha256: String,
    pub size: u64,
    /// made now (`false`: an identical file was there already under this or a numbered name)
    pub created: bool,
}

/// What copying one photo produced.
#[derive(Clone, Debug, Default)]
pub struct GroupCopy {
    /// the photo files (not sidecars, not the second copy)
    pub files: Vec<Copied>,
    pub backed_up: usize,
    pub folders: Vec<PathBuf>,
    pub errors: Vec<(PathBuf, String)>,
}

impl GroupCopy {
    /// Every file of the photo is there and verified (both halves, sidecars, second copy).
    pub fn complete(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Copy one photo: each of its files with its XMP sidecars verified into the target (and the second copy).
/// `bytes`: bytes of this photo copied so far. Errors are collected per file; the caller decides whether the photo
/// counts (only a complete one may ever lead to disposing of originals). `index`: the photo's place in the import (its
/// running number, [`crate::import_naming`]).
pub fn copy_group(group: &[&Candidate], index: usize, at: &Placement, bytes: &mut dyn FnMut(u64)) -> GroupCopy {
    use crate::card_import::{copy_verified_as, copy_verified_placed, sidecar_xmp, xmp_name_for};
    let mut g = GroupCopy::default();
    let mut done: u64 = 0;
    let mut stem = match at.naming.map(|n| n.stem(group, index, at)).transpose() {
        Ok(s) => s,
        Err(e) => {
            g.errors.push((group.first().map(|k| k.path.clone()).unwrap_or_default(), e));
            return g;
        }
    };
    for k in group {
        let dir = at.dir(at.target, k);
        let original = k.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let ext = crate::stem_index::split(&original).1;
        let mut name = stem.as_ref().map_or(original.clone(), |s| format!("{s}{ext}"));
        let base = done;
        let mut b = |n: u64| bytes(base + n);
        let copy = if crate::import_source::is_camera(&k.path) {
            match at.camera {
                Some(s) => crate::import_source::fetch_verified(s, k, &dir, &name, &mut b).map(|(p, s)| (p, s, true)),
                None => Err(format!("{}: Kamera nicht verbunden", k.path.display())),
            }
        } else {
            copy_verified_placed(&k.path, &dir, &name, &mut b)
        };
        done += k.size;
        bytes(done);
        let first = match copy {
            Ok((dst, sha256, created)) => {
                g.files.push(Copied { source: k.path.clone(), dst: dst.clone(), sha256, size: k.size, created });
                if !g.folders.contains(&dir) {
                    g.folders.push(dir.clone());
                }
                if let Some(n) = at.naming {
                    n.note(&dst);
                    // another program took the name at the last moment: the rest of the photo follows the copy
                    name = dst.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    stem = Some(crate::stem_index::split(&name).0.to_string());
                }
                Some(dst)
            }
            Err(e) => {
                g.errors.push((k.path.clone(), e));
                None
            }
        };
        // without its photo a sidecar would have no new name
        let xmps = if at.naming.is_some() && first.is_none() { Vec::new() } else { sidecar_xmp(&k.path) };
        for x in &xmps {
            // the XMP follows the photo's name (`NAME-1.EXT` after a name clash), else it would belong to the other photo
            let xname = xmp_name_for(x, &original, first.as_deref());
            if let Err(e) = copy_verified_as(x, &dir, &xname, &mut |_| {}) {
                g.errors.push((k.path.clone(), e));
            }
        }
        if let Some(s) = at.backup {
            let backup_dir = at.dir(s, k);
            // second copy from the first one just verified (faster than reading the card a second time)
            let from = first.clone().unwrap_or_else(|| k.path.clone());
            let base = done;
            let copy = crate::card_import::copy_verified_sum(&from, &backup_dir, &name, &mut |n| bytes(base + n));
            done += k.size;
            bytes(done);
            let backup_copy = copy.as_ref().ok().map(|(p, _)| p.clone());
            match copy {
                Ok((p, _)) => {
                    g.backed_up += 1;
                    if let Some(n) = at.naming {
                        n.note(&p);
                    }
                }
                Err(e) => g.errors.push((k.path.clone(), format!("Sicherung: {e}"))),
            }
            for x in &xmps {
                let xname = xmp_name_for(x, &original, backup_copy.as_deref());
                if let Err(e) = copy_verified_as(x, &backup_dir, &xname, &mut |_| {}) {
                    g.errors.push((k.path.clone(), format!("Sicherung: {e}")));
                }
            }
        }
    }
    g
}

/// Where a copied file came from, remembered for recognising it before reading the next time (schema 22,
/// `import_origin`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// identity of the source drive ([`crate::platform::volume`])
    pub volume: String,
    /// path relative to the mount point of the drive (the same whichever folder of the card was chosen)
    pub rel: String,
    pub size: u64,
    pub mtime: i64,
}

/// A verified copy to enter.
#[derive(Clone, Debug)]
pub struct ToEnter {
    pub dst: PathBuf,
    pub sha256: String,
    pub origin: Option<Origin>,
}

/// A copy as it is in the library now.
#[derive(Clone, Debug, PartialEq)]
pub struct Entered {
    pub dst: PathBuf,
    pub image: i64,
    pub file: i64,
    /// entered by this batch (`false`: the library had it already, e.g. taken in by a sync meanwhile)
    pub new: bool,
}

/// Remember the import's choice of the metadata source ([`Options::meta_source`]) for these photos (absolute paths)
/// until they are read for the first time ([`crate::meta_source::remember`]). Call it before they are entered: entering
/// them also reads their sidecars. The default ([`crate::meta_source::MetaSource::Newer`]) stores nothing.
pub fn remember_meta_source(db: &Db, opt: &Options, paths: &[PathBuf]) -> Result<(), String> {
    with_retry(|| crate::meta_source::remember(&db.conn, paths, opt.meta_source))
}

/// Enter a batch of verified copies in the library and give all of them the import's run (also those a sync took in
/// first, so "Zuletzt importiert" shows the whole import). The folders are made durable first (the copies' names
/// survive a power cut).
///
/// - Copies in a root folder: exactly these files come in (the folder is created, a partly added folder stays one).
/// - Target outside every root folder: it becomes a root folder (whole) without walking it; what else is in it the
///   next sync takes in. A target that holds root folders (chosen a level too high): the topmost folder of each copy
///   holding none becomes the root folder instead; where there is none (the copies go straight into such a folder),
///   that folder comes in as a selection of exactly the copies.
///
/// Short transactions, each retried while another writer holds the library.
pub fn register_batch(db: &Db, target: &Path, files: &[ToEnter], run: i64) -> Result<Vec<Entered>, String> {
    let dirs: Vec<PathBuf> = files.iter().filter_map(|f| f.dst.parent().map(Path::to_path_buf)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    for d in &dirs {
        crate::files::sync_dir_best_effort(d);
    }
    // folders: root folder and entry
    let mut by_root: BTreeMap<i64, (Root, Vec<PathBuf>)> = BTreeMap::new();
    let mut created_roots = false;
    for d in &dirs {
        let (root, made) = root_for(db, target, d)?;
        created_roots |= made;
        let abs = format!("{}/", crate::slash_path(&crate::nfc(d.to_string_lossy().trim_end_matches(['/', '\\']))).trim_end_matches('/'));
        let rel = abs.strip_prefix(crate::slash_path(&root.path).as_str()).unwrap_or("").to_string();
        let excluded = crate::manage::exclusions(&db.conn, root.id);
        if crate::manage::is_partial(&excluded, &rel) {
            // a partly added folder stays one: only its chosen photos come in (these copies, entered explicitly)
            with_retry(|| crate::reconcile::enter_folder_chain(&db.conn, root.id, &rel).map_err(|e| e.to_string()))?;
        } else {
            with_retry(|| db.create_folder(root.id, &rel, None).map(|_| ()).map_err(|e| e.to_string()))?;
            let parent = rel.trim_end_matches('/').rsplit_once('/').map_or(String::new(), |(p, _)| format!("{p}/"));
            with_retry(|| crate::reconcile::enter_folder_chain(&db.conn, root.id, &parent).map_err(|e| e.to_string()))?;
        }
        by_root.entry(root.id).or_insert_with(|| (root.clone(), Vec::new()));
    }
    for f in files {
        if let Some(d) = f.dst.parent() {
            if let Some((_, v)) = by_root.values_mut().find(|(r, _)| d.starts_with(Path::new(r.path.trim_end_matches('/')))) {
                v.push(f.dst.clone());
            }
        }
    }
    let mut fresh: HashSet<i64> = HashSet::new();
    for (root, paths) in by_root.values() {
        for chunk in paths.chunks(200) {
            fresh.extend(with_retry(|| crate::reconcile::enter_files(db, root, chunk, run))?);
        }
    }
    if created_roots {
        let _ = crate::backup::write_roots(db);
    }
    let mut out = Vec::new();
    for f in files {
        let Some(image) = db.image_to_path(&f.dst) else { continue };
        let Some(file) = db.file_of(image) else { continue };
        out.push(Entered { dst: f.dst.clone(), image, file, new: fresh.contains(&file) });
    }
    // run, checksums and origin in one short transaction per block
    let by_dst: HashMap<&Path, &ToEnter> = files.iter().map(|f| (f.dst.as_path(), f)).collect();
    let rows: Vec<(i64, i64, Option<String>, String, Option<Origin>)> =
        out.iter().filter_map(|e| by_dst.get(e.dst.as_path()).map(|f| (e.image, e.file, crate::reconcile::partial_sum(&e.dst), f.sha256.clone(), f.origin.clone()))).collect();
    for chunk in rows.chunks(200) {
        let f = |e: rusqlite::Error| e.to_string();
        db.write_block(|tx, _| -> Result<(), String> {
            for (image, file, part, sum, origin) in chunk {
                tx.execute("UPDATE image SET run = ?2 WHERE id = ?1", params![image, run]).map_err(f)?;
                tx.execute("UPDATE file SET partial_hash = coalesce(?2, partial_hash), sha256 = ?3 WHERE id = ?1", params![file, part, sum]).map_err(f)?;
                if let Some(o) = origin {
                    tx.execute(
                        "INSERT INTO import_origin(volume, rel, size, mtime, file) VALUES(?1, ?2, ?3, ?4, ?5) ON CONFLICT(volume, rel, size, mtime) DO UPDATE SET file = excluded.file",
                        params![o.volume, o.rel, o.size as i64, o.mtime, file],
                    )
                    .map_err(f)?;
                }
            }
            Ok(())
        })?;
    }
    Ok(out)
}

/// The root folder a copied folder `dir` belongs to, created if needed (`true`: created now). See [`register_batch`].
pub(crate) fn root_for(db: &Db, target: &Path, dir: &Path) -> Result<(Root, bool), String> {
    if let Some(r) = db.root_to_path(dir) {
        return Ok((r, false));
    }
    let contains_root = |p: &Path| -> Result<bool, String> {
        let s = crate::path_key(&format!("{}/", crate::slash_path(p.to_string_lossy().trim_end_matches(['/', '\\']))));
        Ok(db.roots().map_err(|e| e.to_string())?.iter().any(|r| crate::path_key(&r.path).starts_with(&s)))
    };
    let top = if dir.starts_with(target) && !contains_root(target)? {
        target.to_path_buf()
    } else {
        // the topmost folder on the way from the target down to `dir` that holds no root folder
        let mut chain: Vec<&Path> = dir.ancestors().take_while(|a| a.starts_with(target) && *a != target).collect();
        chain.reverse();
        let mut found = None;
        for a in chain {
            if !contains_root(a)? {
                found = Some(a.to_path_buf());
                break;
            }
        }
        found.unwrap_or_else(|| dir.to_path_buf())
    };
    let p = format!("{}/", crate::nfc(top.to_string_lossy().trim_end_matches(['/', '\\'])));
    let name = top.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
    let id = with_retry(|| db.create_root(&p, &name, "own", None).map_err(|e| e.to_string()))?;
    with_retry(|| db.create_folder(id, "", None).map(|_| ()).map_err(|e| e.to_string()))?;
    // a folder that holds root folders itself (the copies go straight into it): it comes in as a selection – only the
    // copies, nothing else of it now or later (the root folders below stay their own)
    if contains_root(&top)? {
        with_retry(|| db.conn.execute("INSERT OR IGNORE INTO excluded_path(root, rel, time) VALUES(?1, ?2, ?3)", params![id, crate::manage::partial_marker(""), crate::now()]).map(|_| ()).map_err(|e| e.to_string()))?;
    }
    let root = db.roots().map_err(|e| e.to_string())?.into_iter().find(|r| r.id == id).ok_or("Stammordner nicht angelegt")?;
    Ok((root, true))
}

/// What [`add_in_place`] did.
#[derive(Clone, Debug, Default)]
pub struct InPlaceDone {
    /// files newly in the library
    pub added: usize,
    /// the chosen photos in the library now: (path, file id, image id, was there before)
    pub found: Vec<(PathBuf, i64, i64, bool)>,
    /// the run of the photos new in the library ("Zuletzt importiert"), `None` when nothing is new
    pub run: Option<i64>,
    pub twins: crate::folder_model::Twins,
    pub notes: Vec<String>,
}

/// "Hinzufügen": the chosen folders and photos of `candidates` (every photo of the source; see
/// [`Options::folders`]/[`Options::files`]) entered where they are – a folder wholly or as a selection, the folders
/// left out remembered as excluded, fenced when asked –, every photo new in the library claimed as one run (kind
/// `folder`), and new photos whose content is in the library elsewhere already found (taken in all the same).
/// Idempotent: running it again changes nothing that is in already.
pub fn add_in_place(db: &Db, candidates: &[Candidate], opt: &Options) -> Result<InPlaceDone, String> {
    let chosen = crate::card_import::chosen_candidates(candidates, opt);
    let paths: Vec<PathBuf> = chosen.iter().map(|k| k.path.clone()).collect();
    let before: HashSet<i64> = paths.iter().filter_map(|p| db.image_to_path(p)).collect();
    remember_meta_source(db, opt, &paths)?;
    let added = crate::card_import::add_in_place(db, candidates, opt.source.as_deref(), opt.folders.as_deref(), opt.files.as_deref())?;
    if opt.fence {
        // the source folder (all below it) and every folder of a chosen photo
        let dirs: std::collections::BTreeSet<PathBuf> = opt.source.iter().filter(|q| q.is_dir()).cloned().chain(chosen.iter().filter_map(|k| k.path.parent().map(Path::to_path_buf))).collect();
        for d in &dirs {
            with_retry(|| crate::manage::set_takes_new(db, d, false).map(|_| ()).map_err(|e| e.to_string()))?;
        }
    }
    let mut out = InPlaceDone { added, ..Default::default() };
    for p in &paths {
        let Some(i) = db.image_to_path(p) else { continue };
        let Some(f) = db.file_of(i) else { continue };
        out.found.push((p.clone(), f, i, before.contains(&i)));
    }
    // every photo this import brought is one run: "Zuletzt importiert" shows all of them, whichever root folders and
    // sync runs took them in
    let fresh: Vec<i64> = out.found.iter().filter(|x| !x.3).map(|x| x.2).collect();
    let source = opt.source.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    match with_retry(|| crate::folder_model::claim_run(db, "folder", &source, &fresh)) {
        Ok(r) => out.run = r,
        Err(x) => out.notes.push(format!("Import nicht als Lauf vermerkt: {x}")),
    }
    // photos whose content is in the library at another place already are taken in all the same, and named in one
    // line with "Zeigen"; copying and moving skip them before copying (`classify`)
    let files: Vec<i64> = out.found.iter().filter(|x| !x.3).map(|x| x.1).collect();
    match crate::folder_model::content_twins(db, &files) {
        Ok(t) => out.twins = t,
        Err(x) => out.notes.push(format!("Inhaltsgleiche Fotos nicht geprüft: {x}")),
    }
    Ok(out)
}

/// The collection the photos of an import go into: an existing one, or a new one created now (in the collection set
/// named in the options). `None`: no collection chosen, or the chosen one is gone.
pub fn resolve_collection(db: &Db, opt: &Options) -> Result<Option<(i64, String)>, String> {
    match &opt.collection {
        CollectionTarget::Nothing => Ok(None),
        CollectionTarget::Existing(id) => Ok(db.collections().ok().and_then(|s| s.into_iter().find(|x| x.id == *id)).map(|s| (s.id, s.name))),
        CollectionTarget::New(name) => with_retry(|| {
            let parent = match opt.parent_name.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
                Some(u) => Some(db.find_or_create_collection_set(u).map_err(|x| x.to_string())?),
                None => None,
            };
            db.create_collection_in(name, parent).map_err(|x| x.to_string())
        })
        .map(|id| Some((id, name.trim().to_string()))),
    }
}

/// What [`apply_details`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailsDone {
    pub keyword_images: usize,
    /// photos added to the collection
    pub collection_added: usize,
    pub notes: Vec<String>,
}

/// Collection, keywords, rating, label, template, creator and copyright for photos of an import. `images`: (image, existed) – a photo that
/// was in the library before (or whose batch is entered again after a crash) keeps a rating or label it has, unless
/// `overwrite_existing`. All of it is idempotent: entering a batch again changes nothing a second time.
pub fn apply_details(db: &Db, opt: &Options, collection: Option<i64>, images: &[(i64, bool)]) -> DetailsDone {
    let mut d = DetailsDone::default();
    if images.is_empty() {
        return d;
    }
    let ids: Vec<i64> = images.iter().map(|(i, _)| *i).collect();
    // first the template (it may replace the keywords), then the keywords of this import
    let clip = opt.metadata_clip();
    if !clip.is_empty() {
        // the photos' own metadata first: a template that replaces the keywords or empties a field acts on them
        let write = || {
            crate::store::take_over_unread(db, ids.iter().filter_map(|i| db.file_of(*i)))?;
            crate::metadata_copy::paste(db, &clip, &ids, crate::store::write_sidecars()).map(|_| ())
        };
        if let Err(x) = with_retry(write) {
            d.notes.push(format!("Metadaten nicht gesetzt: {x}"));
        }
    }
    if !opt.keywords.is_empty() {
        match with_retry(|| crate::sync::change_keywords(db, &ids, &opt.keywords, &[]).map_err(|x| x.to_string())) {
            Ok(_) => d.keyword_images = ids.len(),
            Err(x) => d.notes.push(format!("Stichwörter nicht gesetzt: {x}")),
        }
    }
    // rating and label: written into the library of this import, never through the writer of the app's own library
    // (its file numbers belong to other photos)
    if opt.rating() != (None, None) {
        let files: Vec<(i64, bool)> = images.iter().filter_map(|(b, existed)| db.file_of(*b).map(|f| (f, *existed))).collect();
        if let Err(x) = crate::store::rate_files(db, &files, |existed, old| crate::card_import::rating_after(opt, existed, old)) {
            d.notes.push(format!("Bewertung nicht gesetzt: {x}"));
        }
    }
    if let Some(id) = collection {
        match with_retry(|| db.add_to_collection(id, &ids).map_err(|x| x.to_string())) {
            Ok(n) => d.collection_added = n,
            Err(x) => d.notes.push(format!("Sammlung: {x}")),
        }
    }
    d
}

/// A planned photo file as it was when the import was planned (an original that changed since is never disposed of).
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedFile {
    pub path: PathBuf,
    pub size: u64,
    /// modification time (seconds); `None`: not known, only the size is compared
    pub mtime: Option<i64>,
    /// partial checksum, compared when resuming
    pub partial: Option<String>,
}

/// The originals of one moved photo and its copies.
#[derive(Clone, Debug)]
pub struct Disposal {
    /// photo files and their sidecars
    pub originals: Vec<PathBuf>,
    /// the photo files as planned
    pub planned: Vec<PlannedFile>,
    /// the copies in the target with their SHA-256
    pub copies: Vec<(PathBuf, String)>,
    /// resuming: read the copies again and compare their SHA-256, compare the originals' partial checksums too
    pub recheck: bool,
}

/// Result of [`dispose_batch`] for one photo.
#[derive(Clone, Debug, PartialEq)]
pub enum Disposed {
    /// originals in the Trash
    Moved,
    /// the originals were gone already, the verified copies are in the library (Trash done before a crash); also: a
    /// "copy" is the original file itself (the target is the source's folder): nothing to dispose of, the photo is
    /// where it is
    WereGone,
    /// kept, with the reason
    Kept(String),
}

/// "Move": the one place where originals leave the source – for photos whose copies are verified (all of them) and
/// entered in the library. Before each photo: every copy is in the library (and, when resuming, its SHA-256 still
/// matches), every original is the planned file (size, modification time; when resuming also the partial checksum).
/// The copies' folders are made durable first. Originals go into a Trash only (`dispose`), never deleted.
pub fn dispose_batch(db: &Db, items: &[Disposal], dispose: &dyn Fn(&[PathBuf]) -> Result<(), String>) -> Vec<Disposed> {
    let mut synced: HashSet<PathBuf> = HashSet::new();
    items
        .iter()
        .map(|d| {
            if let Some((c, _)) = d.copies.iter().find(|(c, _)| db.image_to_path(c).is_none()) {
                return Disposed::Kept(format!("Original nicht in den Papierkorb gelegt, Kopie nicht in der Bibliothek: {}", c.display()));
            }
            if d.recheck {
                for (c, sum) in &d.copies {
                    match crate::card_import::sha256_uncached(c) {
                        Ok(s) if s == *sum => {}
                        _ => return Disposed::Kept(format!("Original nicht in den Papierkorb gelegt, Kopie stimmt nicht mehr: {}", c.display())),
                    }
                }
            }
            let mut present: Vec<PathBuf> = Vec::new();
            for p in &d.planned {
                let Ok(m) = std::fs::metadata(&p.path) else { continue };
                let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|x| x.as_secs() as i64);
                let same = m.len() == p.size && (p.mtime.is_none() || mtime == p.mtime) && (!d.recheck || p.partial.is_none() || crate::reconcile::partial_sum(&p.path) == p.partial);
                if !same {
                    return Disposed::Kept(format!("Original nicht in den Papierkorb gelegt, es hat sich verändert: {}", p.path.display()));
                }
                present.push(p.path.clone());
            }
            // the last guard before anything leaves the source: a copy that IS an original (same file by identity, not by
            // path: target = source folder, a link, a second mount) means the photo is in place already; disposing of
            // the "original" would put the only file into the Trash
            if d.copies.iter().any(|(c, _)| d.originals.iter().chain(d.planned.iter().map(|p| &p.path)).any(|o| crate::export_meta::same_file(o, c))) {
                return Disposed::WereGone;
            }
            let originals: Vec<PathBuf> = d.originals.iter().filter(|o| o.exists()).cloned().collect();
            if present.is_empty() {
                // the photo files are gone (the Trash was done, the journal line was not written): the copies are verified
                // and entered, nothing more to do; leftover sidecars stay
                return Disposed::WereGone;
            }
            for dir in d.copies.iter().filter_map(|(c, _)| c.parent()) {
                if synced.insert(dir.to_path_buf()) {
                    crate::files::sync_dir_best_effort(dir);
                }
            }
            match dispose(&originals) {
                Ok(()) => Disposed::Moved,
                Err(e) => Disposed::Kept(format!("Original nicht in den Papierkorb gelegt: {e}")),
            }
        })
        .collect()
}
