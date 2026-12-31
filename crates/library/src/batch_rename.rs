//! Renaming the chosen photos of the library by a name pattern ([`crate::name_pattern`]).
//!
//! **What belongs together** ([`gather`]): a photo is renamed with everything that carries its name – the camera JPEG
//! of a RAW ([`crate::pair_version`]), `NAME.EXT.xmp`, `NAME.xmp` and other sidecars, the film of a Live Photo – and
//! all of them get the same new stem. Virtual copies share their file and follow by themselves.
//!
//! **Names** ([`Source::plan`]): the pattern gives the stem, the extension stays. A stem another photo of the folder
//! has or gets (also one the library misses) is taken: the later photo gets `-1`, `-2` …; nothing is ever replaced.
//!
//! **On disk** ([`rename`]) in two halves, so swaps, chains (a→b, b→a) and changes of upper/lower case work: first every
//! file whose name is needed steps aside under a hidden name of its own, then all get their final names. Every single
//! rename refuses an existing target ([`crate::files::rename_no_replace`]); contents are never touched or copied.
//!
//! **Crash safety**: the journal of [`crate::relocate`] (kind [`KIND`]) holds the whole plan before the first rename
//! and which stage is under way (`phase` = finished stages of the current direction: first half, second half, library;
//! backwards the same in reverse). Within a stage every target name is unused beforehand, so what is done shows on disk:
//! the old name is gone and the new one is there. Every file has exactly one name at any moment. An error
//! goes back to the old names, an interruption goes on where it was ([`resume`]); while a drive is away its rename waits
//! and the sync leaves the folder alone ([`crate::rename_watch`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rusqlite::{params, OptionalExtension};

use crate::db::Db;
use crate::folder_pattern::CameraVars;
use crate::name_pattern::{self, Photo};
use crate::relocate::{Change, Operation, Step};
use crate::rename_watch::Renaming;
use crate::stem_index::{key, split, stem_of, StemIndex};

type R<T> = Result<T, String>;

/// [`Operation::kind`] of a batch rename.
pub const KIND: &str = "rename";
/// Start of the hidden names files have between the two halves.
const SIDE: &str = ".graineo-rename-";
/// Sidecars named after the photo without its extension (`IMG_1.xmp`), besides everything named `IMG_1.CR3.*`.
const SIDECARS: [&str; 14] = ["xmp", "dop", "pp3", "cos", "cot", "cop", "arp", "nks", "on1", "rrdata", "thm", "aae", "wav", "lrv"];
/// Longest file name in bytes.
const NAME_MAX: usize = 255;

fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

// ─────────────────────────────────────────────── what is renamed

#[derive(Clone, Debug)]
struct Member {
    /// as on disk
    name: String,
    /// its row in the library, if it is a photo of its own there
    id: Option<i64>,
    /// what follows the stem (`.CR3`, `.CR3.xmp`)
    suffix: String,
}

#[derive(Clone, Debug)]
struct Unit {
    folder: usize,
    stem: String,
    /// the photo first, then what goes with it
    members: Vec<Member>,
    capture: Option<String>,
    camera: CameraVars,
}

#[derive(Clone, Debug, Default)]
struct Folder {
    id: i64,
    root: i64,
    /// relative to the root folder, with `/` at the end (or empty)
    rel: String,
    dir: PathBuf,
    disk: StemIndex,
    /// rows of the library: NFC name → (file, format)
    rows: HashMap<String, (i64, String)>,
    /// names of files that stay, by stem
    others: HashMap<String, Vec<String>>,
    /// files left out of the library (relative to the root folder)
    excluded: HashSet<String>,
}

/// The chosen photos with all their files, read once ([`gather`]); [`Source::plan`] then needs no disk.
#[derive(Clone, Debug, Default)]
pub struct Source {
    units: Vec<Unit>,
    folders: Vec<Folder>,
}

/// New name of one photo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// folder of the photo
    pub dir: PathBuf,
    pub old: String,
    pub new: String,
    /// files that go with it
    pub companions: usize,
    /// the pattern's name was taken: it has a number of its own (`-1`)
    pub evaded: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub photos: Vec<Named>,
    /// new stem per unit
    stems: Vec<String>,
}

impl Plan {
    /// Photos whose name changes.
    pub fn changed(&self) -> usize {
        self.photos.iter().filter(|n| n.old != n.new).count()
    }

    pub fn evaded(&self) -> usize {
        self.photos.iter().filter(|n| n.evaded).count()
    }
}

/// What a pattern needs to know about the cameras (read from the files, so only on demand).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub camera: bool,
    pub serial: bool,
}

impl Needs {
    pub fn of(pattern: &str) -> Needs {
        Needs { camera: name_pattern::uses_camera(pattern), serial: name_pattern::uses_serial(pattern) }
    }

    /// Does a source read for `self` do for `other`?
    pub fn covers(self, other: Needs) -> bool {
        (self.camera || !other.camera) && (self.serial || !other.serial)
    }
}

fn camera_of(p: &Path, format: &str, serial: bool, names: &crate::camera_names::Table) -> CameraVars {
    let serial = if serial { crate::exif::serial(p, format) } else { None };
    let body = crate::exif::read(p, format).map(|e| crate::camera_names::Body::new(e.maker.as_deref(), e.camera.as_deref(), serial.as_deref()));
    names.vars(body.as_ref(), format)
}

/// Look up the photos `files` (file ids in the order of the running number) with everything that goes with them.
/// Refuses the whole selection when one of them cannot be renamed (drive away, file missing, folder read-only, Apple
/// Photos, merged photo without a file).
pub fn gather(db: &Db, files: &[i64], needs: Needs) -> R<Source> {
    crate::backup_view::refuse()?;
    let mut src = Source::default();
    let mut folder_of: HashMap<i64, usize> = HashMap::new();
    let mut taken: HashSet<(usize, String)> = HashSet::new();
    let cameras = crate::camera_names::load();
    let mut formats: Vec<String> = Vec::new();
    for &file in files {
        let file = crate::pair_version::mark_owner_file(&db.conn, file);
        let Some((folder, name, format, status, capture)) = db
            .conn
            .prepare_cached("SELECT folder, name, format, status, capture_time FROM file WHERE id = ?1")
            .map_err(f)?
            .query_row([file], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<String>>(4)?)))
            .optional()
            .map_err(f)?
        else {
            return Err("Ein Foto ist nicht mehr in der Bibliothek".into());
        };
        if status == 3 {
            return Err(format!("{name}: zusammengefügte Fotos haben keine eigene Datei"));
        }
        let at = match folder_of.get(&folder) {
            Some(&i) => i,
            None => {
                src.folders.push(open_folder(db, folder)?);
                folder_of.insert(folder, src.folders.len() - 1);
                src.folders.len() - 1
            }
        };
        let fo = &src.folders[at];
        let (file, name, format, capture) = match live_still(fo, &name) {
            Some((id, n, fm)) => (id, n, fm, db.conn.query_row("SELECT capture_time FROM file WHERE id = ?1", [id], |r| r.get(0)).map_err(f)?),
            None => (file, name, format, capture),
        };
        if taken.contains(&(at, name.clone())) {
            continue; // its RAW, still or another copy was chosen as well
        }
        let members = members_of(db, fo, file, &name, &format, &|n| taken.contains(&(at, crate::nfc(n))))?;
        taken.extend(members.iter().map(|m| (at, crate::nfc(&m.name))));
        let camera = if needs.camera { camera_of(&fo.dir.join(&members[0].name), &format, needs.serial, &cameras) } else { CameraVars::unknown() };
        formats.push(format);
        src.units.push(Unit { folder: at, stem: split(&crate::nfc(&members[0].name)).0.to_string(), members, capture, camera });
    }
    if !needs.camera {
        // the editor shows what the camera placeholders stand for with a few photos, also before the pattern has one
        let undated = src.units.iter().position(|u| u.capture.is_none());
        for i in [Some(0), src.units.len().checked_sub(1), undated].into_iter().flatten().filter(|&i| i < formats.len()) {
            let u = &src.units[i];
            let camera = camera_of(&src.folders[u.folder].dir.join(&u.members[0].name), &formats[i], true, &cameras);
            src.units[i].camera = camera;
        }
    }
    for (i, fo) in src.folders.iter_mut().enumerate() {
        let stays = |n: &str| !taken.contains(&(i, crate::nfc(n)));
        let mut others: HashMap<String, Vec<String>> = HashMap::new();
        for n in fo.disk.names().chain(fo.rows.keys()).filter(|n| stays(n)) {
            others.entry(key(stem_of(n))).or_default().push(key(n));
        }
        fo.others = others;
    }
    Ok(src)
}

fn open_folder(db: &Db, id: i64) -> R<Folder> {
    let (root, rel, root_path): (i64, String, String) =
        db.conn.query_row("SELECT o.root, o.path, s.path FROM folder o JOIN root_folder s ON s.id = o.root WHERE o.id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(f)?;
    let dir = PathBuf::from(format!("{root_path}{rel}"));
    if crate::apple_photos::in_photos_library(&dir) {
        return Err("Fotos aus Apple Fotos lassen sich nicht umbenennen".into());
    }
    reachable(&dir)?;
    crate::write_target::check(&dir)?;
    crate::write_target::probe(&dir)?;
    let d = dir.to_string_lossy();
    if crate::import_service::writes_into(&d) {
        return Err(format!("{}: ein Import läuft", dir.display()));
    }
    if crate::move_folder::touches_busy(&d) || crate::relocate::touches(&d) {
        return Err(format!("{}: wird gerade verschoben", dir.display()));
    }
    let disk = StemIndex::read(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut st = db.conn.prepare_cached("SELECT name, id, format FROM file WHERE folder = ?1").map_err(f)?;
    let rows = st.query_map([id], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?)))).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
    Ok(Folder { id, root, rel, dir, disk, rows, others: HashMap::new(), excluded: crate::manage::exclusions(&db.conn, root) })
}

fn reachable(dir: &Path) -> R<()> {
    if crate::relink::volume_present(dir) && dir.is_dir() {
        Ok(())
    } else {
        Err(format!("Ordner nicht erreichbar: {}", dir.display()))
    }
}

fn same_stem(a: &str, b: &str) -> bool {
    key(split(a).0) == key(split(b).0)
}

fn is_film(name: &str) -> bool {
    split(name).1.eq_ignore_ascii_case(".mov")
}

/// The still a film `name` belongs to (Live Photo: `IMG_1.HEIC` + `IMG_1.MOV`), the RAW first.
fn live_still(fo: &Folder, name: &str) -> Option<(i64, String, String)> {
    if !is_film(name) {
        return None;
    }
    let mut v: Vec<(bool, String, i64, String)> = fo
        .disk
        .with_stem(stem_of(name))
        .iter()
        .filter(|n| same_stem(n, name))
        .filter_map(|n| fo.rows.get(&crate::nfc(n)).map(|(id, fm)| (!crate::is_raw(fm), crate::nfc(n), *id, fm.clone())))
        .filter(|(.., fm)| fm != "VIDEO")
        .collect();
    v.sort();
    v.into_iter().next().map(|(_, n, id, fm)| (id, n, fm))
}

/// The photo `name` and the files that carry its name.
fn members_of(db: &Db, fo: &Folder, file: i64, name: &str, format: &str, taken: &dyn Fn(&str) -> bool) -> R<Vec<Member>> {
    let beside = fo.disk.with_stem(stem_of(name));
    let own = beside.iter().find(|n| crate::nfc(n) == name).or_else(|| beside.iter().find(|n| key(n) == key(name)));
    let Some(own) = own else { return Err(format!("{name}: Datei nicht gefunden")) };
    let raw = crate::is_raw(format);
    let raw_beside = !raw && beside.iter().any(|n| same_stem(n, own) && crate::format_from_extension(n).is_some_and(crate::is_raw));
    let mut photos = vec![own.clone()];
    let mut side = Vec::new();
    for n in beside.iter().filter(|n| *n != own && !taken(n) && same_stem(n, own)) {
        let ext = split(n).1.trim_start_matches('.').to_ascii_lowercase();
        if raw && crate::format_from_extension(n) == Some("JPG") {
            if !matches!(crate::pair_version::jpeg_beside(&db.conn, file, n), crate::pair_version::Beside::Own) {
                photos.push(n.clone());
            }
        } else if raw_beside {
            // `NAME.xmp` and the film belong to the RAW
        } else if is_film(n) && format != "VIDEO" {
            photos.push(n.clone());
        } else if SIDECARS.contains(&ext.as_str()) {
            side.push(n.clone());
        }
    }
    // `NAME.EXT.xmp`, `NAME.EXT.dop` … of each of them
    let named_after: Vec<String> = beside.iter().filter(|n| !taken(n) && crate::format_from_extension(n).is_none() && photos.iter().any(|p| key(n).starts_with(&format!("{}.", key(p))))).cloned().collect();
    let chars = split(&crate::nfc(own)).0.chars().count();
    let mut out: Vec<Member> = Vec::new();
    for n in photos.into_iter().chain(side).chain(named_after) {
        if out.iter().any(|m| m.name == n) {
            continue;
        }
        let nfc = crate::nfc(&n);
        let id = if out.is_empty() { Some(file) } else { fo.rows.get(&nfc).map(|r| r.0) };
        out.push(Member { suffix: nfc.chars().skip(chars).collect(), id, name: n });
    }
    Ok(out)
}

impl Source {
    /// Photos to rename (a RAW+JPEG pair is one).
    pub fn len(&self) -> usize {
        self.units.len()
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// What the photo `i` offers the pattern, for the samples of the editor: (file name, capture time, camera).
    pub fn sample(&self, i: usize) -> Option<(&str, Option<&str>, &CameraVars)> {
        self.units.get(i).map(|u| (u.members[0].name.as_str(), u.capture.as_deref(), &u.camera))
    }

    fn dirs(&self) -> Vec<PathBuf> {
        self.folders.iter().map(|f| f.dir.clone()).collect()
    }

    /// The new names: `start` is the running number of the first photo.
    pub fn plan(&self, pattern: &str, start: u32) -> Plan {
        // names given so far: (folder, stem) → (old stem of the photo, its full names)
        let mut given: HashMap<(usize, String), Vec<(String, Vec<String>)>> = HashMap::new();
        // numbers used up behind a stem
        let mut next: HashMap<(usize, String), usize> = HashMap::new();
        let mut plan = Plan::default();
        for (i, u) in self.units.iter().enumerate() {
            let wanted = name_pattern::stem_for(pattern, &Photo { stem: &u.stem, capture: u.capture.as_deref(), camera: &u.camera, number: u64::from(start) + i as u64 });
            let old_key = key(stem_of(&u.members[0].name));
            let names = |stem: &str| u.members.iter().map(|m| key(&format!("{stem}{}", m.suffix))).collect::<Vec<_>>();
            // a stem is shared only by photos that shared one before (and only while the full names differ)
            let free = |stem: &str| {
                let k = key(stem_of(&format!("{stem}{}", u.members[0].suffix)));
                let mine = names(stem);
                let differ = |theirs: &[String]| theirs.iter().all(|t| !mine.contains(t));
                self.folders[u.folder].others.get(&k).is_none_or(|o| k == old_key && differ(o)) && given.get(&(u.folder, k)).is_none_or(|g| g.iter().all(|(old, theirs)| *old == old_key && differ(theirs)))
            };
            let mut stem = wanted.clone();
            if !free(&stem) {
                let n = next.entry((u.folder, key(&wanted))).or_insert(1);
                loop {
                    let mut end = wanted.len().min(name_pattern::MAX_STEM);
                    while !wanted.is_char_boundary(end) {
                        end -= 1;
                    }
                    stem = format!("{}-{n}", &wanted[..end]);
                    *n += 1;
                    if free(&stem) {
                        break;
                    }
                }
            }
            given.entry((u.folder, key(stem_of(&format!("{stem}{}", u.members[0].suffix))))).or_default().push((old_key.clone(), names(&stem)));
            plan.photos.push(Named {
                dir: self.folders[u.folder].dir.clone(),
                old: crate::nfc(&u.members[0].name),
                new: format!("{stem}{}", u.members[0].suffix),
                companions: u.members.len() - 1,
                evaded: stem != wanted,
            });
            plan.stems.push(stem);
        }
        plan
    }

    /// The steps on disk and in the library for `plan`.
    fn operation(&self, plan: &Plan) -> R<Operation> {
        let id = crate::relocate::new_id();
        let mut renames: Vec<(usize, String, String)> = Vec::new();
        let mut changes = Vec::new();
        for (u, stem) in self.units.iter().zip(&plan.stems) {
            let fo = &self.folders[u.folder];
            for m in &u.members {
                let new = format!("{stem}{}", m.suffix);
                if new == crate::nfc(&m.name) {
                    continue;
                }
                if new.len() > NAME_MAX {
                    return Err(format!("{new}: Name zu lang"));
                }
                match m.id {
                    Some(f) => changes.push(Change::File(f, fo.id, crate::nfc(&m.name), fo.id, new.clone())),
                    None => {
                        // left out of the library: it stays left out under its new name
                        let rel = format!("{}{}", fo.rel, crate::nfc(&m.name));
                        if fo.excluded.contains(&rel) {
                            changes.push(Change::Excluded(fo.root, rel, format!("{}{new}", fo.rel)));
                        }
                    }
                }
                renames.push((u.folder, m.name.clone(), new));
            }
        }
        let wanted: HashSet<(usize, String)> = renames.iter().map(|(f, _, new)| (*f, key(new))).collect();
        let (mut first, mut second) = (Vec::new(), Vec::new());
        for (n, (at, old, new)) in renames.iter().enumerate() {
            let dir = &self.folders[*at].dir;
            let (from, to) = (dir.join(old), dir.join(new));
            if wanted.contains(&(*at, key(old))) {
                let side = dir.join(side_name(&id, n, old));
                first.push(Step::new(from, side.clone()));
                second.push(Step::new(side, to));
            } else {
                second.push(Step::new(from, to));
            }
        }
        first.append(&mut second);
        let title = match plan.photos.iter().find(|n| n.old != n.new) {
            Some(n) if plan.changed() == 1 => format!("{} → {}", n.old, n.new),
            _ => format!("{} Fotos umbenennen", plan.changed()),
        };
        Ok(Operation { id, title, steps: first, changes, status: "planned".into(), message: String::new(), kind: KIND.into(), phase: 0, cleanup: None, finished: None })
    }
}

/// The hidden name of a file between the halves; it ends with the old name, so a person finds it, too.
fn side_name(id: &str, n: usize, old: &str) -> String {
    let head = format!("{SIDE}{id}-{n}-");
    let mut from = (head.len() + old.len()).saturating_sub(NAME_MAX);
    while !old.is_char_boundary(from) {
        from += 1;
    }
    format!("{head}{}", &old[from..])
}

fn is_side(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(SIDE))
}

// ─────────────────────────────────────────────── carrying it out

/// Message of a rename whose folder does not look like the preview any more.
pub const CHANGED: &str = "Der Ordner hat sich geändert";
const INTERRUPTED: &str = "unterbrochen";

/// Control of a run.
pub struct Control<'a> {
    pub cancel: &'a AtomicBool,
    /// (files done, files in all)
    pub progress: &'a dyn Fn(usize, usize),
    /// tests: end like a crash before the rename number `n` of stage `phase`, or before the stage is noted (`usize::MAX`)
    pub crash: &'a dyn Fn(&str, u8, usize) -> bool,
}

impl Default for Control<'_> {
    fn default() -> Self {
        static NEVER: AtomicBool = AtomicBool::new(false);
        Control { cancel: &NEVER, progress: &|_, _| {}, crash: &|_, _, _| false }
    }
}

/// One rename at a time.
static RUN: Mutex<()> = Mutex::new(());
/// Renames that stopped half way (drive gone): their folders stay marked until they went on.
static WAITING: Mutex<Vec<(String, Renaming)>> = Mutex::new(Vec::new());

/// Rename the photos `files` as `expected` showed it. Looks at the folders once more under the guard: when something
/// changed there since the preview, nothing is renamed ([`CHANGED`]).
pub fn rename(db: &Db, files: &[i64], pattern: &str, start: u32, seen: &Source, expected: &Plan, c: &Control) -> R<Operation> {
    let _one = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let guard = Renaming::new(&seen.dirs());
    let src = gather(db, files, Needs::of(pattern))?;
    if src.plan(pattern, start) != *expected {
        return Err(CHANGED.into());
    }
    let mut op = src.operation(expected)?;
    if op.steps.is_empty() {
        return Err("Kein Name ändert sich".into());
    }
    drive(db, &mut op, c, guard)?;
    Ok(op)
}

/// Take a rename back (⌘Z): all of it or nothing.
pub(crate) fn undo(db: &Db, op: &mut Operation) -> R<()> {
    undo_with(db, op, &Control::default())
}

/// [`undo`] with a control (tests: crashes on the way back).
pub fn undo_with(db: &Db, op: &mut Operation, c: &Control) -> R<()> {
    crate::backup_view::refuse()?;
    if op.status != "done" {
        return Err("Vorgang ist nicht abgeschlossen".into());
    }
    let _one = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let guard = Renaming::new(&dirs_of(op));
    for d in dirs_of(op) {
        reachable(&d)?;
        let s = d.to_string_lossy();
        if crate::import_service::writes_into(&s) || crate::move_folder::touches_busy(&s) || crate::relocate::touches(&s) {
            return Err(format!("{}: ein Import oder Verschieben läuft", d.display()));
        }
    }
    add_new_sidecars(op);
    can_go_back(op)?;
    op.status = "undoing".into();
    op.phase = 0;
    drive(db, op, c, guard)
}

/// Finish the renames that were interrupted (at the start, and when a sync finds their drive again). Returns messages.
pub fn resume(db: &Db) -> Vec<String> {
    let _one = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for mut op in crate::relocate::journals().into_iter().filter(|v| v.kind == KIND && is_open(&v.status)) {
        let held = {
            let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
            w.iter().position(|(id, _)| *id == op.id).map(|i| w.remove(i).1)
        };
        let guard = held.unwrap_or_else(|| Renaming::new(&dirs_of(&op)));
        // while the drive is away nothing can be told from its files
        if let Some(e) = dirs_of(&op).iter().find_map(|d| reachable(d).err()) {
            WAITING.lock().unwrap_or_else(|e| e.into_inner()).push((op.id.clone(), guard));
            out.push(format!("{}: {e}", op.title));
            continue;
        }
        match drive(db, &mut op, &Control::default(), guard) {
            Ok(()) => out.push(format!("fortgesetzt: {}", op.title)),
            Err(e) => out.push(format!("{}: {e}", op.title)),
        }
    }
    out
}

/// [`resume`] when this run of the app has a rename waiting for its drive (cheap otherwise).
pub fn resume_waiting(db: &Db) {
    if WAITING.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    for m in resume(db) {
        eprintln!("batch rename: {m}");
    }
}

/// Is a journal with this status unfinished?
pub fn is_open(status: &str) -> bool {
    matches!(status, "planned" | "running" | "rolling_back" | "undoing" | "restoring")
}

/// Is the operation on its way to the new names?
fn forward(op: &Operation) -> bool {
    matches!(op.status.as_str(), "planned" | "running" | "restoring")
}

/// Run to an end: to the goal, or after an error back to where it began.
fn drive(db: &Db, op: &mut Operation, c: &Control, guard: Renaming) -> R<()> {
    let _busy = crate::relocate::BusyGuard::new(dirs_of(op));
    if op.status == "planned" {
        op.status = "running".into();
        op.phase = 0;
    }
    op.save()?;
    let turned = match op.status.as_str() {
        "running" => Some("rolling_back"),
        "undoing" => Some("restoring"),
        _ => None, // already on the way back
    };
    let failure = match stages(db, op, c, turned.is_none()) {
        Ok(()) => {
            // the way back also ends here after an interruption: the operation as a whole did not succeed then
            let e = std::mem::take(&mut op.message);
            return if turned.is_some() || e.is_empty() { Ok(()) } else { Err(e) };
        }
        Err(e) if e == INTERRUPTED => return Err(e),
        Err(e) => e,
    };
    let Some(back) = turned else {
        WAITING.lock().unwrap_or_else(|e| e.into_inner()).push((op.id.clone(), guard));
        return Err(failure);
    };
    // the stage that failed is the first one of the way back
    op.phase = [1, 0, 0][op.phase.min(2) as usize];
    op.status = back.into();
    op.message = failure.clone();
    let r = op.save().and_then(|_| stages(db, op, c, true));
    match r {
        Ok(()) => Err(failure),
        Err(e) if e == INTERRUPTED => Err(e),
        Err(e) => {
            WAITING.lock().unwrap_or_else(|e| e.into_inner()).push((op.id.clone(), guard));
            Err(format!("{failure}; Zurücknehmen unterbrochen: {e}"))
        }
    }
}

/// The remaining stages of the current direction. `recovering`: on the way back after an error; a file that is at its
/// destination already never left it, whatever lies under the other name.
fn stages(db: &Db, op: &mut Operation, c: &Control, recovering: bool) -> R<()> {
    let fwd = forward(op);
    let halves = halves(op);
    let total = op.steps.len();
    let resumed = std::cell::Cell::new(0usize);
    while op.phase < 2 {
        let half = if fwd { op.phase } else { 1 - op.phase } as usize;
        for (n, i) in halves[half].iter().copied().enumerate() {
            if (c.crash)(&op.status, op.phase, n) {
                return Err(INTERRUPTED.into());
            }
            if op.status == "running" && c.cancel.load(Ordering::Relaxed) {
                return Err(crate::relocate::CANCELLED.into());
            }
            let s = &op.steps[i];
            let (from, to) = if fwd { (&s.from, &s.by_key) } else { (&s.by_key, &s.from) };
            one(from, to, recovering, !fwd)?;
            resumed.set(resumed.get() + 1);
            (c.progress)(resumed.get(), total);
        }
        // a drive that went away looks like files that are gone: only a folder still there counts
        for d in dirs_of(op) {
            reachable(&d)?;
            crate::files::sync_dir_best_effort(&d);
        }
        if (c.crash)(&op.status, op.phase, usize::MAX) {
            return Err(INTERRUPTED.into());
        }
        op.phase += 1;
        op.save()?;
    }
    crate::not_in_catalog::with_retry(|| switch_library(db, &op.changes, !fwd))?;
    if (c.crash)(&op.status, op.phase, 0) {
        return Err(INTERRUPTED.into());
    }
    let status = match op.status.as_str() {
        "running" | "restoring" => "done",
        "undoing" => "undone",
        _ => "failed",
    };
    op.status = status.into();
    op.save()
}

/// Rename one file, or see that it is done. `lost_ok`: a file that is under neither name is no error (deleted by the
/// user after the rename; the photos themselves were checked before).
fn one(from: &Path, to: &Path, recovering: bool, lost_ok: bool) -> R<()> {
    let there = |p: &Path| std::fs::symlink_metadata(p).map(|_| true).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(false) } else { Err(format!("{}: {e}", p.display())) });
    match (there(from)?, there(to)?) {
        (true, false) => crate::files::rename_no_replace(from, to).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!("{}: gibt es schon", to.display()),
            _ => format!("{}: {e}", from.display()),
        }),
        (false, true) => Ok(()),
        // interrupted between giving the new name and taking the old one (drives without an exclusive rename)
        (true, true) if same_file(from, to) => crate::files::remove_file(from).map_err(|e| format!("{}: {e}", from.display())),
        (true, true) if recovering => Ok(()),
        (true, true) => Err(format!("{}: gibt es schon", to.display())),
        (false, false) if lost_ok && from.parent().is_some_and(|d| reachable(d).is_ok()) => Ok(()),
        (false, false) => Err(format!("{}: Datei nicht gefunden", from.display())),
    }
}

/// Two names of one file (hard link).
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)), (Ok(x), Ok(y)) if x.is_file() && x.nlink() > 1 && (x.dev(), x.ino()) == (y.dev(), y.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        false
    }
}

/// Steps of the first and of the second half.
fn halves(op: &Operation) -> [Vec<usize>; 2] {
    let (a, b) = (0..op.steps.len()).partition(|&i| is_side(&op.steps[i].by_key));
    [a, b]
}

fn dirs_of(op: &Operation) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = op.steps.iter().filter_map(|s| s.by_key.parent().map(Path::to_path_buf)).collect();
    v.sort();
    v.dedup();
    v
}

/// Sidecars written since the rename (`NEW.xmp`) go back with their photo.
fn add_new_sidecars(op: &mut Operation) {
    let known: HashSet<PathBuf> = op.steps.iter().map(|s| s.by_key.clone()).collect();
    let photos: Vec<(PathBuf, String, String)> = op
        .changes
        .iter()
        .filter_map(|c| match c {
            Change::File(_, _, old, _, new) => op.steps.iter().find(|s| s.by_key.file_name().is_some_and(|n| n.to_string_lossy() == *new)).and_then(|s| s.by_key.parent()).map(|d| (d.to_path_buf(), old.clone(), new.clone())),
            _ => None,
        })
        .collect();
    let mut n = op.steps.len();
    for (dir, old, new) in photos {
        for (o, w) in [(format!("{old}.xmp"), format!("{new}.xmp")), (format!("{}.xmp", split(&old).0), format!("{}.xmp", split(&new).0))] {
            let (old, new) = (dir.join(&o), dir.join(&w));
            if o == w || known.contains(&new) || op.steps.iter().any(|s| s.by_key == new) || !new.is_file() {
                continue;
            }
            let side = dir.join(side_name(&op.id, n, &o));
            n += 1;
            // a file that goes back to the place of this sidecar has to wait until it left
            if let Some(i) = op.steps.iter().position(|s| s.from == new && !is_side(&s.by_key)) {
                let wait = dir.join(side_name(&op.id, n, &w));
                n += 1;
                let to = std::mem::replace(&mut op.steps[i].by_key, wait.clone());
                op.steps.push(Step::new(wait, to));
            }
            op.steps.push(Step::new(old, side.clone()));
            op.steps.push(Step::new(side, new));
        }
    }
}

/// Are all photos there under their new names, and are the old names free?
fn can_go_back(op: &Operation) -> R<()> {
    let photos: HashSet<&str> = op.changes.iter().filter_map(|c| if let Change::File(.., new) = c { Some(new.as_str()) } else { None }).collect();
    let path_key = |p: &Path| (p.parent().map(Path::to_path_buf), p.file_name().map(|n| key(&n.to_string_lossy())));
    let ours: HashSet<_> = op.steps.iter().filter(|s| !is_side(&s.by_key)).map(|s| path_key(&s.by_key)).collect();
    for s in &op.steps {
        let there = |p: &Path| std::fs::symlink_metadata(p).is_ok();
        if !is_side(&s.by_key) && !there(&s.by_key) && s.by_key.file_name().is_some_and(|n| photos.contains(&*n.to_string_lossy())) {
            return Err(format!("{}: Datei nicht gefunden", s.by_key.display()));
        }
        if !is_side(&s.from) && there(&s.from) && !ours.contains(&path_key(&s.from)) {
            return Err(format!("{}: gibt es schon", s.from.display()));
        }
    }
    Ok(())
}

/// The library follows in one transaction (names trade places through temporary ones). Done already: nothing.
fn switch_library(db: &Db, changes: &[Change], back: bool) -> R<()> {
    db.write_block(|tx, _| -> R<()> {
        let mut files: Vec<(i64, &str)> = Vec::new();
        let mut left_out: Vec<(i64, &str, &str)> = Vec::new();
        for c in changes {
            match c {
                Change::File(id, _, old, _, new) => {
                    let (from, to) = if back { (new, old) } else { (old, new) };
                    let now: Option<String> = tx.query_row("SELECT name FROM file WHERE id = ?1", [id], |r| r.get(0)).optional().map_err(f)?;
                    match now {
                        Some(n) if n == *from => files.push((*id, to)),
                        Some(n) if n == *to => return Ok(()), // all of it happened in one transaction
                        _ => {}                               // left the library meanwhile
                    }
                }
                Change::Excluded(root, old, new) => left_out.push(if back { (*root, new, old) } else { (*root, old, new) }),
                _ => {}
            }
        }
        for (id, _) in &files {
            tx.execute("UPDATE file SET name = ?2 WHERE id = ?1", params![id, format!("\u{1}rename-{id}")]).map_err(f)?;
        }
        for (id, name) in &files {
            tx.execute("UPDATE file SET name = ?2 WHERE id = ?1", params![id, name]).map_err(f)?;
        }
        let mut again = Vec::new();
        for (root, from, to) in left_out {
            if let Some(t) = tx.query_row("DELETE FROM excluded_path WHERE root = ?1 AND rel = ?2 RETURNING time", params![root, from], |r| r.get::<_, i64>(0)).optional().map_err(f)? {
                again.push((root, to, t));
            }
        }
        for (root, to, t) in again {
            tx.execute("INSERT OR REPLACE INTO excluded_path(root, rel, time) VALUES(?1, ?2, ?3)", params![root, to, t]).map_err(f)?;
        }
        crate::merge::refresh_sources(tx, &files.iter().map(|x| x.0).collect::<Vec<_>>())?;
        Ok(())
    })
}

/// Old and new path of every photo of a finished (`undone`: taken back) rename, for what the app remembers by path.
pub fn moved_paths(op: &Operation) -> Vec<(PathBuf, PathBuf)> {
    let sides: HashMap<&Path, &Path> = op.steps.iter().filter(|s| is_side(&s.by_key)).map(|s| (s.by_key.as_path(), s.from.as_path())).collect();
    let back = op.status == "undone";
    op.steps
        .iter()
        .filter(|s| !is_side(&s.by_key))
        .map(|s| {
            let old = sides.get(s.from.as_path()).copied().unwrap_or(&s.from).to_path_buf();
            if back { (s.by_key.clone(), old) } else { (old, s.by_key.clone()) }
        })
        .collect()
}
