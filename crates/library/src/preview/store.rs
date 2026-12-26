//! The preview store keyed by image ID (two sizes per photo, every file replaceable).
//!
//! One store, one place, one owner. Per photo (`image.id`, so a virtual copy has its own files):
//! - `<id>-s.jpg`: the small preview (grid, placeholder in Develop, search), edge [`EDGE_CHOICES`];
//! - `<id>-o.jpg`: the offline copy (large), only for photos on other drives.
//!
//! The file itself says what it shows: a comment segment [`Mark`] holds the look (camera picture or development),
//! the fingerprint of the settings, the version of the original it was made from (size, mtime) and the revision of
//! the development. A move to another folder or drive therefore needs no re-keying, and a changed modification time
//! only marks the preview as outdated (it keeps showing until a new one is made). Files without a mark are camera
//! previews; the older mark `graineo:developed` reads as a development of unknown settings.
//!
//! Everything may be tidied away by [`Store::trim`] (least recently used first: camera previews, then small
//! developments, then offline copies) except the previews of photos whose original is not reachable right now
//! ([`Store::set_unreachable`]; they cannot be made again) and the photo open in Develop ([`Store::set_active`]).
//! Camera previews and offline copies are not written below the free-space minimum; the small development after an
//! edit is ([`Space::Force`]), otherwise the grid would keep showing the state before the edit.
//!
//! Photos without an image ID (a folder viewed without the library) are stored the same way under a stand-in ID made
//! from their file version key ([`stand_in_id`]); they are the first to be tidied away and no library list names them.
//!
//! The one store of all previews: [`super::Cache`] only still reads the older key folders until the migration
//! ([`super::migrate`]) has moved them over.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use image::RgbImage;

use super::{encode_jpeg, rotate};

/// Choices of the small edge. Older choices (256) read as 512.
pub const EDGE_CHOICES: [u32; 4] = [512, 1024, 1280, 2048];
pub const EDGE_DEFAULT: u32 = 1280;
const QUALITY_CAMERA: u8 = 82;
const QUALITY_DEVELOPED: u8 = 88;
/// Recency is persisted as the file time; a read refreshes it at most this often.
const TOUCH_EVERY: Duration = Duration::from_secs(600);
/// How much of a file is read to find its mark.
const HEAD: usize = 256;
const MARK_PREFIX: &str = "graineo:mark ";
const LEGACY_MARK_SUFFIX: &[u8] = b":developed";

/// Stand-in IDs for photos without an image ID (a folder viewed without the library): above every library ID, made
/// from the file version key. Their previews live in the same store and follow the same rules (sizes, space, tidying),
/// except that no library row names them ([`Store::retain_ids`] leaves them alone, the least recently used go first).
pub const STAND_IN_BASE: i64 = 1 << 62;

/// The stand-in ID of a photo outside the library with this file version key (path, size, time).
pub fn stand_in_id(key: u64) -> i64 {
    STAND_IN_BASE | (key & (STAND_IN_BASE as u64 - 1)) as i64
}

/// Is this ID a stand-in ([`stand_in_id`]) and not the ID of a photo of the library?
pub fn is_stand_in(id: i64) -> bool {
    id >= STAND_IN_BASE
}

/// The ID a photo's previews are stored under: its image ID, or for a photo outside the library (`image` <= 0) the
/// stand-in of its file version key.
pub fn store_id(image: i64, key: u64) -> i64 {
    if image > 0 { image } else { stand_in_id(key) }
}

/// A valid small edge for any stored value (nearest choice, ties go up; garbage gives the default).
pub fn parse_edge(v: u32) -> u32 {
    if v == 0 || v == 1 { return EDGE_DEFAULT; }
    *EDGE_CHOICES.iter().min_by_key(|&&c| (c.abs_diff(v), std::cmp::Reverse(c))).unwrap_or(&EDGE_DEFAULT)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Small,
    Offline,
}

impl Kind {
    fn tag(self) -> char {
        match self { Kind::Small => 's', Kind::Offline => 'o' }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    /// the picture the camera embedded (or the image file scaled down)
    Camera,
    /// graineo's own development
    Developed,
}

/// What a stored preview says about itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mark {
    pub look: Look,
    /// fingerprint of the settings a development shows (`None`: camera picture, or an older mark)
    pub fp: Option<u64>,
    /// (size, mtime) of the original when this was made
    pub src: Option<(i64, i64)>,
    /// revision of the development
    pub rev: u32,
}

impl Mark {
    pub fn camera(src: Option<(i64, i64)>) -> Mark {
        Mark { look: Look::Camera, fp: None, src, rev: 0 }
    }

    /// A development of settings not known (a file of an earlier store).
    pub fn developed_unknown(src: Option<(i64, i64)>) -> Mark {
        Mark { look: Look::Developed, fp: None, src, rev: 0 }
    }

    pub fn developed(fp: u64, src: Option<(i64, i64)>, rev: u32) -> Mark {
        Mark { look: Look::Developed, fp: Some(fp), src, rev }
    }

    fn text(&self) -> String {
        let look = if self.look == Look::Developed { "developed" } else { "camera" };
        let mut t = format!("{MARK_PREFIX}look={look}");
        if let Some(fp) = self.fp { t += &format!(" fp={fp:016x}"); }
        if let Some((size, mtime)) = self.src { t += &format!(" src={size}:{mtime}"); }
        t + &format!(" rev={}", self.rev)
    }

    fn parse(text: &[u8]) -> Option<Mark> {
        if let Ok(t) = std::str::from_utf8(text) {
            if let Some(rest) = t.strip_prefix(MARK_PREFIX) {
                let mut m = Mark::camera(None);
                for part in rest.split(' ') {
                    match part.split_once('=')? {
                        ("look", "developed") => m.look = Look::Developed,
                        ("look", "camera") => m.look = Look::Camera,
                        ("fp", v) => m.fp = Some(u64::from_str_radix(v, 16).ok()?),
                        ("src", v) => { let (a, b) = v.split_once(':')?; m.src = Some((a.parse().ok()?, b.parse().ok()?)); }
                        ("rev", v) => m.rev = v.parse().ok()?,
                        _ => {}
                    }
                }
                return Some(m);
            }
        }
        // marks of the previous store: only "this is the development"
        (text.len() > LEGACY_MARK_SUFFIX.len() && text.ends_with(LEGACY_MARK_SUFFIX)).then(|| Mark { look: Look::Developed, fp: None, src: None, rev: 0 })
    }

    /// What the current state of the photo asks of this preview.
    pub fn need(&self, want: &Want) -> Need {
        let src_changed = matches!((self.src, want.src), (Some(a), Some(b)) if a != b);
        match self.look {
            Look::Camera if want.fp.is_some() => Need::Develop,
            Look::Camera if src_changed => Need::Refresh,
            Look::Camera => Need::Nothing,
            Look::Developed => {
                let settings_differ = want.fp.is_some() && self.fp != want.fp;
                if settings_differ || self.rev != want.rev { Need::Develop } else if src_changed { Need::Refresh } else { Need::Nothing }
            }
        }
    }
}

/// The state of the photo a preview is compared with.
#[derive(Clone, Copy, Debug, Default)]
pub struct Want {
    /// fingerprint of the current settings (`None`: the photo has none, the camera picture is right)
    pub fp: Option<u64>,
    pub src: Option<(i64, i64)>,
    pub rev: u32,
}

/// What to do about a stored preview: it is shown in every case.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Need {
    Nothing,
    /// the original changed: read the camera picture again (develop again if it is a development)
    Refresh,
    /// shows the camera picture or older settings: develop in the background
    Develop,
}

/// Free-space rule of a write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    /// nothing is written below the minimum
    Keep,
    /// written anyway (the small development after an edit)
    Force,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Written {
    Yes,
    /// below the free-space minimum
    NoSpace,
    Failed,
}

struct Entry {
    bytes: u64,
    /// larger = used more recently
    last: u64,
    /// the file time as last set
    touched: SystemTime,
    look: Look,
}

#[derive(Default)]
struct State {
    files: HashMap<(i64, Kind), Entry>,
    /// previews looked for on the disk and not found while the inventory was still being read ([`Store::known`]):
    /// each is looked for once; emptied when the inventory is there
    absent: HashSet<(i64, Kind)>,
    /// previews removed while the inventory was still being read: the reader may have listed them before they went, so
    /// they are not entered; emptied when the inventory is there
    removed: HashSet<(i64, Kind)>,
    clock: u64,
    unreachable: HashSet<i64>,
    /// image ID → path of its original; checked at deletion time (a drive unmounted since the last status check)
    paths: HashMap<i64, PathBuf>,
    /// the library has told which originals are not reachable (before that nothing is tidied away)
    protection_known: bool,
    /// image IDs of the photos known to lie on this Mac (the startup volume): only their large files count as cache
    /// (under the cache limit); every other large file is an offline copy (own limit), also that of a photo the library
    /// does not know yet; `None` until the library has told (until then every large file is an offline copy)
    local_images: Option<HashSet<i64>>,
    active: Option<i64>,
    /// library file ID → image ID of its original (for readers that know a file, not an image)
    originals: HashMap<i64, i64>,
    /// file version key (path, size, time) → image ID of the original, for readers that only have the key
    keys: HashMap<u64, i64>,
    /// the highest image ID any file of the store ever had since it was opened (stand-ins do not count); never lowered
    highest: i64,
}

/// Bytes and counts of the store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub small_bytes: u64,
    pub offline_bytes: u64,
    pub files: usize,
}

/// What [`Store::trim`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trimmed {
    pub files: usize,
    pub bytes: u64,
}

/// A file of the store folder: its preview, size and time.
type Listed = ((i64, Kind), u64, SystemTime);

pub struct Store {
    dir: PathBuf,
    pub min_free: u64,
    state: Mutex<State>,
    /// the inventory is read (a store made with [`Store::empty`] reads it in a helper thread)
    loaded: std::sync::atomic::AtomicBool,
    loaded_signal: (Mutex<()>, std::sync::Condvar),
}

/// The file of a preview in a store folder (for readers that only need the path, e.g. the remote access).
pub fn file_in(dir: &Path, id: i64, kind: Kind) -> PathBuf {
    dir.join(format!("{:02x}", id & 0xff)).join(format!("{id}-{}.jpg", kind.tag()))
}

fn split_name(name: &str) -> Option<(i64, Kind)> {
    let stem = name.strip_suffix(".jpg")?;
    let (id, tag) = stem.rsplit_once('-')?;
    let kind = match tag { "s" => Kind::Small, "o" => Kind::Offline, _ => return None };
    Some((id.parse().ok().filter(|i| *i > 0)?, kind))
}

/// The highest image ID any file of the store folder `dir` names (stand-ins do not count): a library that starts again
/// (a restored backup, a rebuild) must never give an ID that these files already belong to another photo under.
pub fn highest_image_id(dir: &Path) -> i64 {
    let mut highest = 0;
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    for sub in rd.flatten() {
        if !sub.file_name().to_str().is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_hexdigit())) { continue; }
        let Ok(rd2) = std::fs::read_dir(sub.path()) else { continue };
        for f in rd2.flatten() {
            if let Some((id, _)) = f.file_name().to_str().and_then(split_name) {
                if !is_stand_in(id) { highest = highest.max(id); }
            }
        }
    }
    highest
}

/// The comment segment of a JPEG right after the start marker (or `None`).
fn comment_of(head: &[u8]) -> Option<&[u8]> {
    if head.len() < 6 || head[..4] != [0xFF, 0xD8, 0xFF, 0xFE] { return None; }
    let n = (u16::from_be_bytes([head[4], head[5]]) as usize).saturating_sub(2);
    head.get(6..6 + n)
}

/// What a file's start says it shows: no mark = camera picture.
pub fn mark_of_bytes(head: &[u8]) -> Mark {
    comment_of(head).and_then(Mark::parse).unwrap_or_else(|| Mark::camera(None))
}

fn with_mark(buf: Vec<u8>, mark: &Mark) -> Vec<u8> {
    if buf.len() < 2 || buf[..2] != [0xFF, 0xD8] { return buf; }
    // a comment right after the start (the mark of an older store) is replaced
    let rest = if buf.len() >= 6 && buf[2..4] == [0xFF, 0xFE] {
        let n = u16::from_be_bytes([buf[4], buf[5]]) as usize;
        buf.get(4 + n..).unwrap_or(&buf[2..])
    } else {
        &buf[2..]
    };
    let text = mark.text();
    let len = (text.len() + 2) as u16;
    let mut out = Vec::with_capacity(rest.len() + text.len() + 6);
    out.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xFE]);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(rest);
    out
}

/// Test aid: the reading of the inventory takes this much longer (a large store on a slow drive). Only in runs with
/// their own data folder.
fn load_delay_for_tests() {
    if std::env::var_os("GRAINEO_DATA_DIR").is_none() { return; }
    if let Some(ms) = std::env::var("GRAINEO_TEST_STORE_LOAD_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

impl Store {
    /// Opens the store and reads the inventory from the file names, sizes and times (recent last).
    pub fn open(dir: &Path) -> Store {
        let s = Store::empty(dir);
        s.load();
        s
    }

    /// A store whose inventory is not read yet (nothing in it, like a place that is not there): [`Store::load`] reads
    /// it, from any thread. The interface makes the store this way and lets a helper thread load it, so a slow drive
    /// never stops a frame.
    pub fn empty(dir: &Path) -> Store {
        Store {
            dir: dir.to_path_buf(),
            min_free: if cfg!(test) { 0 } else { super::min_free_default() },
            state: Mutex::new(State::default()),
            loaded: std::sync::atomic::AtomicBool::new(false),
            loaded_signal: (Mutex::new(()), std::sync::Condvar::new()),
        }
    }

    /// Reads the inventory from the file names, sizes and times; what was written meanwhile stays (it is newer).
    /// What was removed meanwhile stays away.
    pub fn load(&self) {
        load_delay_for_tests();
        self.enter_inventory(self.list_files());
        let _g = self.loaded_signal.0.lock().unwrap_or_else(|e| e.into_inner());
        self.loaded_signal.1.notify_all();
    }

    /// The files of the store folder with size and time, oldest first.
    fn list_files(&self) -> Vec<Listed> {
        let dir = &self.dir;
        let _ = sysdirs::cache_root::create_dir_all(dir);
        let mut list: Vec<Listed> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for sub in rd.flatten() {
                if !sub.file_name().to_str().is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_hexdigit())) { continue; }
                let Ok(rd2) = std::fs::read_dir(sub.path()) else { continue };
                for f in rd2.flatten() {
                    let Some(key) = f.file_name().to_str().and_then(split_name) else { continue };
                    if let Ok(m) = f.metadata() { list.push((key, m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH))); }
                }
            }
        }
        list.sort_by_key(|e| e.2);
        list
    }

    /// Takes the listed files into the inventory, which is complete from then on.
    fn enter_inventory(&self, mut list: Vec<Listed>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let removed = std::mem::take(&mut state.removed);
        list.retain(|e| !removed.contains(&e.0));
        // what was written while the inventory was read is younger than all of this: it moves behind
        let n = list.len() as u64;
        for e in state.files.values_mut() {
            e.last += n;
        }
        state.clock += n;
        for (i, (key, bytes, touched)) in list.into_iter().enumerate() {
            // the look of a file is only read when needed; the inventory assumes the cheaper class
            state.files.entry(key).or_insert(Entry { bytes, last: i as u64, touched, look: Look::Camera });
        }
        state.highest = state.files.keys().map(|k| k.0).filter(|id| !is_stand_in(*id)).max().unwrap_or(0).max(state.highest);
        state.absent = HashSet::new();
        // inside the lock: [`Store::known`] decides under the same lock whether the inventory is the whole truth
        self.loaded.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Is the inventory read?
    pub fn is_loaded(&self) -> bool {
        self.loaded.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits until the inventory is read, at most `limit`; whether it is.
    pub fn wait_loaded(&self, limit: Duration) -> bool {
        // without threads (the browser's interface module) the loader runs at the next frame of the interface
        // (`sysdirs::thread::background`): nothing can finish it while this call waits
        if !sysdirs::thread::AVAILABLE {
            return self.is_loaded();
        }
        let end = sysdirs::clock::Instant::now() + limit;
        let mut g = self.loaded_signal.0.lock().unwrap_or_else(|e| e.into_inner());
        while !self.is_loaded() {
            let left = end.saturating_duration_since(sysdirs::clock::Instant::now());
            if left.is_zero() {
                return false;
            }
            g = self.loaded_signal.1.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }

    pub fn folder(&self) -> &Path { &self.dir }

    /// The highest image ID of any file this store has held (read at opening, raised by every write): the library must
    /// never give a new photo such an ID. Answers without looking at the disk.
    pub fn highest_image(&self) -> i64 {
        let known = self.state.lock().unwrap_or_else(|e| e.into_inner()).highest;
        // still being read (a helper thread loads it): look at the folder here, never answer too low
        if self.is_loaded() { known } else { known.max(highest_image_id(&self.dir)) }
    }

    /// Removes the temporary files (`.tmp`, `.turn`) a hard stop left behind, older than `age` (a write in progress
    /// is younger). Only the store's own key folders are looked at. Returns: files removed.
    pub fn sweep_leftovers(&self, age: Duration) -> usize {
        let mut n = 0;
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return 0 };
        for sub in rd.flatten() {
            if !sub.file_name().to_str().is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_hexdigit())) { continue; }
            let Ok(rd2) = std::fs::read_dir(sub.path()) else { continue };
            for f in rd2.flatten() {
                let path = f.path();
                if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "tmp" || e == "turn") { continue; }
                let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d >= age);
                if old && std::fs::remove_file(&path).is_ok() { n += 1; }
            }
        }
        n
    }

    pub fn path(&self, id: i64, kind: Kind) -> PathBuf { file_in(&self.dir, id, kind) }

    pub fn has(&self, id: i64, kind: Kind) -> bool {
        self.known(id, kind)
    }

    /// Is this preview in the store? The one place that answers it. With the inventory read, the inventory is the
    /// answer. While a helper thread still reads it (start with a large store or a slow drive), the file itself is
    /// looked for, once per preview, and a file found is entered: otherwise every stored preview would count as
    /// missing until the inventory is there and would be made again from its original.
    fn known(&self, id: i64, kind: Kind) -> bool {
        let key = (id, kind);
        {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.files.contains_key(&key) { return true; }
            if self.is_loaded() || s.absent.contains(&key) || s.removed.contains(&key) { return false; }
        }
        // one look at the file, outside the lock (a slow drive must not hold up the other threads)
        let found = std::fs::metadata(self.path(id, kind)).ok().filter(|m| m.is_file());
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.files.contains_key(&key) { return true; }
        // removed between the look at the file and now: what was found is gone
        if self.is_loaded() || s.removed.contains(&key) { return false; }
        match found {
            Some(m) => {
                Self::enter(&mut s, key, m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH), Look::Camera);
                true
            }
            None => {
                s.absent.insert(key);
                false
            }
        }
    }

    /// Enters a file into the inventory as just used.
    fn enter(s: &mut State, key: (i64, Kind), bytes: u64, touched: SystemTime, look: Look) {
        s.clock += 1;
        let last = s.clock;
        s.files.insert(key, Entry { bytes, last, touched, look });
        s.absent.remove(&key);
        s.removed.remove(&key);
        if !is_stand_in(key.0) { s.highest = s.highest.max(key.0); }
    }

    pub fn usage(&self) -> Usage {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut u = Usage { files: s.files.len(), ..Usage::default() };
        for (k, e) in &s.files {
            match k.1 { Kind::Small => u.small_bytes += e.bytes, Kind::Offline => u.offline_bytes += e.bytes }
        }
        u
    }

    /// Photos whose original is not reachable right now: their previews are the only view and are never tidied away.
    pub fn set_unreachable(&self, ids: HashSet<i64>) {
        self.set_protection(ids, HashMap::new());
    }

    /// [`Store::set_unreachable`] with the paths of the originals (image ID → path). Deleting looks at the file again
    /// right before it goes ([`Store::reachable_now`]), so a drive taken away after the last check protects as well.
    /// Until the first call nothing is tidied away ([`Store::protection_known`]).
    pub fn set_protection(&self, ids: HashSet<i64>, paths: HashMap<i64, PathBuf>) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.unreachable = ids;
        s.paths = paths;
        s.protection_known = true;
    }

    /// The photos known to lie on this Mac (the startup volume). Only their large files (what the slideshow stored)
    /// are ordinary cache and count towards the cache limit ([`Store::counted_bytes`]). Every other large file is an
    /// offline copy and belongs to the offline limit: those of photos on other drives, and those of photos the library
    /// does not know yet (imported since it last told). Photos outside the library (stand-in IDs) are cache. Until this
    /// is called every large file counts as an offline copy and nothing is trimmed for the cache limit.
    pub fn set_local_images(&self, ids: HashSet<i64>) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).local_images = Some(ids);
    }

    /// Is the large file of this photo ordinary cache (a photo on this Mac, reachable; what the slideshow stored)
    /// and not an offline copy? See [`Store::set_local_images`].
    pub fn is_local_offline(&self, id: i64) -> bool {
        Self::local_offline_in(&self.state.lock().unwrap_or_else(|e| e.into_inner()), id)
    }

    fn local_offline_in(s: &State, id: i64) -> bool {
        !s.unreachable.contains(&id) && s.local_images.as_ref().is_some_and(|l| is_stand_in(id) || l.contains(&id))
    }

    /// What counts towards the cache limit: the small previews of reachable photos and the offline entries of
    /// reachable photos on this Mac. Not: real offline copies (own limit) and everything of unreachable photos.
    pub fn counted_bytes(&self) -> u64 {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.files.iter().filter(|(k, _)| !s.unreachable.contains(&k.0) && (k.1 == Kind::Small || Self::local_offline_in(&s, k.0))).map(|(_, e)| e.bytes).sum()
    }

    /// Has the library told which originals are not reachable? Before that the store removes nothing that can be made again.
    pub fn protection_known(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).protection_known
    }

    /// Is the original of this image reachable right now (not marked unreachable, and its file there)? Answered from
    /// the disk at the time of asking; an image without a known path counts as reachable. Never call under the lock.
    fn reachable_now(&self, id: i64, memo: &mut HashMap<i64, bool>) -> bool {
        if let Some(&r) = memo.get(&id) { return r; }
        let (marked, path) = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (s.unreachable.contains(&id), s.paths.get(&id).cloned())
        };
        let r = !marked && path.is_none_or(|p| p.is_file());
        memo.insert(id, r);
        r
    }

    /// Number of images whose original the library reported as not reachable.
    pub fn unreachable_count(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).unreachable.len()
    }

    /// Bytes of the offline copies whose originals are not reachable right now (marked so, or their folder not there;
    /// a drive taken away since the last check counts). Call off the UI thread: it looks at the disk.
    pub fn offline_unreachable_bytes(&self) -> u64 {
        let items: Vec<(u64, bool, Option<PathBuf>)> = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.files.iter().filter(|(k, _)| k.1 == Kind::Offline).map(|(k, e)| (e.bytes, s.unreachable.contains(&k.0), s.paths.get(&k.0).cloned())).collect()
        };
        let mut folders = HashMap::<PathBuf, bool>::new();
        items.into_iter().filter(|(_, gone, path)| {
            if *gone { return true; }
            let Some(parent) = path.as_ref().and_then(|p| p.parent()) else { return false };
            !*folders.entry(parent.to_path_buf()).or_insert_with(|| parent.is_dir())
        }).map(|(bytes, _, _)| bytes).sum()
    }

    /// Every stored file: (image ID, kind, bytes, original not reachable).
    pub fn inventory(&self) -> Vec<(i64, Kind, u64, bool)> {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.files.iter().map(|(k, e)| (k.0, k.1, e.bytes, s.unreachable.contains(&k.0))).collect()
    }

    /// Which image is the original of which file (set by the library after it has read its rows).
    pub fn set_originals(&self, originals: HashMap<i64, i64>) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).originals = originals;
    }

    /// Which image is the original of which file version key (set by the library with [`Store::set_originals`]).
    pub fn set_keys(&self, keys: HashMap<u64, i64>) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).keys = keys;
    }

    /// The image ID of the original with this file version key, if the library has told.
    pub fn image_of_key(&self, key: u64) -> Option<i64> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).keys.get(&key).copied()
    }

    /// The image ID of the original of a library file, if the library has told.
    pub fn original_of(&self, file: i64) -> Option<i64> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).originals.get(&file).copied()
    }

    /// The photo open in Develop: its placeholder is left alone.
    pub fn set_active(&self, id: Option<i64>) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).active = id;
    }

    /// Long edge of a stored preview in pixels (reads only the header).
    pub fn edge(&self, id: i64, kind: Kind) -> Option<u32> {
        if !self.has(id, kind) { return None; }
        image::image_dimensions(self.path(id, kind)).ok().map(|(w, h)| w.max(h))
    }

    /// The mark of a stored preview (reads only the start of the file).
    pub fn mark(&self, id: i64, kind: Kind) -> Option<Mark> {
        use std::io::Read;
        if !self.has(id, kind) { return None; }
        let mut head = vec![0u8; HEAD];
        let n = std::fs::File::open(self.path(id, kind)).and_then(|mut f| f.read(&mut head)).ok()?;
        head.truncate(n);
        Some(mark_of_bytes(&head))
    }

    /// Reads a preview with its mark and records the use (in memory, and in the file time at most every
    /// [`TOUCH_EVERY`]). An unreadable file is removed.
    pub fn read(&self, id: i64, kind: Kind) -> Option<(RgbImage, Mark)> {
        let path = self.path(id, kind);
        let bytes = std::fs::read(&path).ok()?;
        let Ok(img) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) else {
            self.remove(id, kind);
            return None;
        };
        let mark = mark_of_bytes(&bytes[..bytes.len().min(HEAD)]);
        let touch = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            // read before the inventory knew the file (it is still being read): the file is there, enter it
            // (unless it was removed since: then there is nothing to enter)
            if !s.files.contains_key(&(id, kind)) && !s.removed.contains(&(id, kind)) {
                let touched = std::fs::metadata(&path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                Self::enter(&mut s, (id, kind), bytes.len() as u64, touched, mark.look);
            }
            s.clock += 1;
            let clock = s.clock;
            let Some(e) = s.files.get_mut(&(id, kind)) else { return Some((img.to_rgb8(), mark)) };
            e.last = clock;
            e.look = mark.look;
            let due = e.touched.elapsed().map_or(true, |d| d > TOUCH_EVERY);
            if due { e.touched = sysdirs::clock::now(); }
            due
        };
        if touch {
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) { let _ = f.set_modified(sysdirs::clock::now()); }
        }
        Some((img.to_rgb8(), mark))
    }

    /// Writes a preview with its mark (atomic: side file, then rename).
    pub fn write(&self, id: i64, kind: Kind, img: &RgbImage, mark: &Mark, space: Space) -> Written {
        if id <= 0 { return Written::Failed; }
        if space == Space::Keep && crate::free(&self.dir).unwrap_or(0) < self.min_free { return Written::NoSpace; }
        let quality = if mark.look == Look::Developed { QUALITY_DEVELOPED } else { QUALITY_CAMERA };
        let Some(buf) = encode_jpeg(img, quality) else { return Written::Failed };
        let buf = with_mark(buf, mark);
        let target = self.path(id, kind);
        if let Some(d) = target.parent() { let _ = sysdirs::cache_root::create_dir_all(d); }
        let tmp = target.with_extension("tmp");
        if std::fs::write(&tmp, &buf).is_err() || std::fs::rename(&tmp, &target).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Written::Failed;
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::enter(&mut s, (id, kind), buf.len() as u64, sysdirs::clock::now(), mark.look);
        Written::Yes
    }

    /// The original of a preview was changed without changing what it shows (graineo wrote metadata into the JPEG file,
    /// `crate::embed_writer`): the mark's version of the original (size, mtime) is renewed, so the preview is not made
    /// again. Only a preview whose mark says `old` is touched; the pixels stay. Returns: renewed.
    pub fn restamp(&self, id: i64, kind: Kind, old: (i64, i64), new: (i64, i64)) -> bool {
        if !self.has(id, kind) { return false; }
        let path = self.path(id, kind);
        let Ok(bytes) = std::fs::read(&path) else { return false };
        let mut mark = mark_of_bytes(&bytes[..bytes.len().min(HEAD)]);
        if mark.src != Some(old) { return false; }
        mark.src = Some(new);
        let out = with_mark(bytes, &mark);
        let tmp = path.with_extension("restamp");
        if std::fs::write(&tmp, &out).is_err() || std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        if let Some(e) = self.state.lock().unwrap_or_else(|e| e.into_inner()).files.get_mut(&(id, kind)) { e.bytes = out.len() as u64; }
        true
    }

    /// Takes a finished JPEG into the store under a new mark without decoding it again (the migration of the earlier
    /// stores). The bytes must decode; after the rename the mark is read back. `Failed` leaves the store untouched.
    pub fn adopt(&self, id: i64, kind: Kind, jpeg: &[u8], mark: &Mark) -> Written {
        if id <= 0 { return Written::Failed; }
        if image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).is_err() { return Written::Failed; }
        let buf = with_mark(jpeg.to_vec(), mark);
        let target = self.path(id, kind);
        if let Some(d) = target.parent() { let _ = sysdirs::cache_root::create_dir_all(d); }
        let tmp = target.with_extension("tmp");
        if std::fs::write(&tmp, &buf).is_err() || std::fs::rename(&tmp, &target).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Written::Failed;
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::enter(&mut s, (id, kind), buf.len() as u64, sysdirs::clock::now(), mark.look);
        drop(s);
        match self.mark(id, kind) {
            Some(m) if m.look == mark.look => Written::Yes,
            _ => { self.remove(id, kind); Written::Failed }
        }
    }

    /// [`Store::remove`] for tidying: only when the library has said which originals are unreachable and this one is
    /// reachable right now. Returns: removed.
    pub fn remove_if_reachable(&self, id: i64, kind: Kind) -> bool {
        if !super::store_cleanup_allowed() || !self.protection_known() || !self.reachable_now(id, &mut HashMap::new()) { return false; }
        self.remove(id, kind);
        true
    }

    pub fn remove(&self, id: i64, kind: Kind) {
        {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.files.remove(&(id, kind));
            // (decided under the lock [`Store::load`] sets `loaded` in)
            if !self.is_loaded() { s.removed.insert((id, kind)); }
        }
        let _ = std::fs::remove_file(self.path(id, kind));
    }

    /// Removes both files of a photo (photo removed from the library, "regenerate").
    pub fn remove_all(&self, id: i64) {
        self.remove(id, Kind::Small);
        self.remove(id, Kind::Offline);
    }

    /// Removes the camera previews (not the developments) of photos whose original is reachable, so they are made
    /// again: after a change of the sizes or "regenerate". Returns: files removed.
    pub fn clear_cameras(&self) -> usize {
        if !super::store_cleanup_allowed() { return 0; }
        let candidates: Vec<(i64, Kind)> = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !s.protection_known { return 0; }
            s.files.keys().copied().filter(|k| !s.unreachable.contains(&k.0)).collect()
        };
        let mut n = 0;
        let mut memo = HashMap::new();
        for (id, kind) in candidates {
            if self.mark(id, kind).is_some_and(|m| m.look == Look::Camera) && self.reachable_now(id, &mut memo) {
                self.remove(id, kind);
                n += 1;
            }
        }
        n
    }

    /// Removes every preview (small and offline copy, camera picture and development alike) of the photos whose
    /// original is reachable right now: "regenerate all previews". Those of photos that are not reachable stay (they
    /// cannot be made again). Returns: files removed.
    pub fn clear_all_reachable(&self) -> usize {
        if !super::store_cleanup_allowed() { return 0; }
        let candidates: Vec<(i64, Kind)> = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !s.protection_known { return 0; }
            s.files.keys().copied().filter(|k| !s.unreachable.contains(&k.0)).collect()
        };
        let mut n = 0;
        let mut memo = HashMap::new();
        for (id, kind) in candidates {
            if self.reachable_now(id, &mut memo) {
                self.remove(id, kind);
                n += 1;
            }
        }
        n
    }

    /// Removes the files of photos that are no longer in the library (`known`). Returns: files removed.
    pub fn retain_ids(&self, known: &HashSet<i64>) -> usize {
        self.retain_ids_older(known, Duration::ZERO)
    }

    /// [`Store::retain_ids`] but leaving files touched within `age` (a photo imported while the list was read).
    pub fn retain_ids_older(&self, known: &HashSet<i64>, age: Duration) -> usize {
        if !super::store_cleanup_allowed() { return 0; }
        let gone: Vec<(i64, Kind)> = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.files.iter().filter(|(k, e)| !is_stand_in(k.0) && !known.contains(&k.0) && e.touched.elapsed().map_or(false, |d| d >= age)).map(|(k, _)| *k).collect()
        };
        for &(id, kind) in &gone { self.remove(id, kind); }
        gone.len()
    }

    /// Turns the stored files of a photo by `quarters` clockwise (the single way for a rotation). `developed_only`:
    /// camera previews do not carry the photo's own turns, only a change of the library orientation turns them.
    /// An unreadable file is removed (made again rather than shown the wrong way round). Returns: files turned.
    pub fn turn(&self, id: i64, quarters: u8, developed_only: bool) -> usize {
        [Kind::Small, Kind::Offline].into_iter().filter(|&kind| self.turn_kind(id, kind, quarters, developed_only)).count()
    }

    /// [`Store::turn`] for one of the two files. Returns: turned.
    pub fn turn_kind(&self, id: i64, kind: Kind, quarters: u8, developed_only: bool) -> bool {
        if quarters % 4 == 0 { return false; }
        let Some(mark) = self.mark(id, kind) else { return false };
        if developed_only && mark.look != Look::Developed { return false; }
        let path = self.path(id, kind);
        let Ok(bytes) = std::fs::read(&path) else { return false };
        let Ok(img) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) else {
            self.remove(id, kind);
            return false;
        };
        let quality = if mark.look == Look::Developed { QUALITY_DEVELOPED } else { QUALITY_CAMERA };
        let Some(out) = encode_jpeg(&rotate(img.to_rgb8(), quarters), quality) else { return false };
        let out = with_mark(out, &mark);
        let tmp = path.with_extension("turn");
        if std::fs::write(&tmp, &out).is_err() || std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        if let Some(e) = self.state.lock().unwrap_or_else(|e| e.into_inner()).files.get_mut(&(id, kind)) { e.bytes = out.len() as u64; }
        true
    }

    /// One rule for tidying. First the offline copies of reachable originals above `offline_limit` (their own limit).
    /// Then, if the previews that count towards `limit` are above it, least recently used first in the order previews
    /// of photos outside the library, camera previews, small developments, offline entries of photos on this Mac
    /// (slideshow renders). What counts towards `limit` ([`Store::counted_bytes`]): the small previews of reachable
    /// photos and those offline entries; real offline copies (photos on other drives) never count and are never
    /// removed for it. Never touched: previews of unreachable originals, the active photo and the
    /// [`crate::cache_limit::KEEP_RECENT`] most recent files.
    /// Returns what was removed.
    pub fn trim(&self, limit: u64, offline_limit: Option<u64>, go_on: &dyn Fn() -> bool) -> Trimmed {
        if !super::store_cleanup_allowed() { return Trimmed::default(); }
        struct Item { key: (i64, Kind), bytes: u64, last: u64, class: u8 }
        let (mut items, mut total) = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !s.protection_known { return Trimmed::default(); }
            let mut by_recency: Vec<u64> = s.files.values().map(|e| e.last).collect();
            by_recency.sort_unstable();
            let keep = crate::cache_limit::KEEP_RECENT.min(by_recency.len());
            let recent_from = if keep == 0 { u64::MAX } else { by_recency[by_recency.len() - keep] };
            let items: Vec<Item> = s.files.iter().filter(|(k, e)| {
                !s.unreachable.contains(&k.0) && s.active != Some(k.0) && e.last < recent_from
            }).map(|(k, e)| Item { key: *k, bytes: e.bytes, last: e.last, class: if is_stand_in(k.0) { 0 } else { match (k.1, e.look) { (Kind::Offline, _) => 3, (_, Look::Developed) => 2, _ => 1 } } }).collect();
            let counted = s.files.iter().filter(|(k, _)| !s.unreachable.contains(&k.0) && (k.1 == Kind::Small || Self::local_offline_in(&s, k.0))).map(|(_, e)| e.bytes).sum::<u64>();
            (items, counted)
        };
        // the look of files read from disk at the start is unknown to the inventory: ask the files of the candidates
        for it in items.iter_mut().filter(|i| i.key.1 == Kind::Small) {
            if self.state.lock().unwrap_or_else(|e| e.into_inner()).files.get(&it.key).is_some_and(|e| e.look == Look::Camera) {
                if let Some(m) = self.mark(it.key.0, it.key.1) { if !is_stand_in(it.key.0) { it.class = if m.look == Look::Developed { 2 } else { 1 }; } }
            }
        }
        let mut out = Trimmed::default();
        let mut memo = HashMap::new();
        // false when the original is not reachable right now (a drive taken away since the last check): kept
        let mut drop_item = |it: &Item, total: &mut u64| {
            if !self.reachable_now(it.key.0, &mut memo) { return false; }
            self.remove(it.key.0, it.key.1);
            *total = total.saturating_sub(it.bytes);
            out.files += 1;
            out.bytes += it.bytes;
            true
        };
        if let Some(cap) = offline_limit {
            let reachable_offline: u64 = {
                let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                s.files.iter().filter(|(k, _)| k.1 == Kind::Offline && !s.unreachable.contains(&k.0) && !Self::local_offline_in(&s, k.0)).map(|(_, e)| e.bytes).sum()
            };
            let mut over = reachable_offline.saturating_sub(cap);
            let local: HashSet<i64> = { let s = self.state.lock().unwrap_or_else(|e| e.into_inner()); items.iter().filter(|i| i.key.1 == Kind::Offline && Self::local_offline_in(&s, i.key.0)).map(|i| i.key.0).collect() };
            let mut offline: Vec<&Item> = items.iter().filter(|i| i.key.1 == Kind::Offline && !local.contains(&i.key.0)).collect();
            offline.sort_by_key(|i| i.last);
            for it in offline {
                if over == 0 || !go_on() { break; }
                // (offline copies do not count towards `limit`)
                if drop_item(it, &mut 0) { over = over.saturating_sub(it.bytes); }
            }
            items.retain(|i| self.has(i.key.0, i.key.1));
        }
        // real offline copies are not trimmed for the limit; the offline entries of photos on this Mac are
        {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            items.retain(|i| i.key.1 == Kind::Small || Self::local_offline_in(&s, i.key.0));
        }
        items.sort_by_key(|i| (i.class, i.last));
        for it in &items {
            if total <= limit || !go_on() { break; }
            drop_item(it, &mut total);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-store-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn img(w: u32, h: u32, v: u8) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| image::Rgb([v, (x % 255) as u8, (y % 255) as u8]))
    }

    #[test]
    fn mark_round_trip_and_legacy() {
        let m = Mark::developed(0xdead_beef_0123_4567, Some((12345, -7)), 3);
        assert_eq!(Mark::parse(m.text().as_bytes()), Some(m));
        let c = Mark::camera(Some((1, 2)));
        assert_eq!(Mark::parse(c.text().as_bytes()), Some(c));
        let legacy = Mark::parse(b"graineo:developed").unwrap();
        assert_eq!((legacy.look, legacy.fp), (Look::Developed, None));
        assert_eq!(mark_of_bytes(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0]), Mark::camera(None));
        assert_eq!(Mark::parse(b"unrelated"), None);
    }

    /// A preview removed while the inventory is read does not come back with it, whatever the reader had listed before;
    /// one written again after that counts.
    #[test]
    fn a_preview_removed_while_the_inventory_is_read_stays_away() {
        let d = temp("loading-remove");
        let first = Store::open(&d);
        let (pic, mark) = (img(64, 40, 90), Mark::camera(None));
        for id in 1..=4 { assert_eq!(first.write(id, Kind::Small, &pic, &mark, Space::Keep), Written::Yes); }
        drop(first);
        let s = Store::empty(&d);
        let listed = s.list_files();
        assert_eq!(listed.len(), 4);
        // never looked for, looked for before, written again after
        s.remove(1, Kind::Small);
        assert!(s.has(2, Kind::Small));
        s.remove(2, Kind::Small);
        s.remove(3, Kind::Small);
        assert_eq!(s.write(3, Kind::Small, &pic, &mark, Space::Keep), Written::Yes);
        assert!(!s.has(1, Kind::Small) && !s.has(2, Kind::Small));
        s.enter_inventory(listed);
        assert!(s.is_loaded());
        assert!(!s.has(1, Kind::Small) && !s.has(2, Kind::Small), "removed ones stay away");
        assert!(s.has(3, Kind::Small) && s.has(4, Kind::Small));
        assert_eq!(s.usage().files, 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A store whose inventory is still being read (large store, slow drive) knows the previews that are on the disk:
    /// nothing counts as missing only because the helper thread has not listed it yet.
    #[test]
    fn previews_are_found_while_the_inventory_is_still_read() {
        let d = temp("loading");
        let first = Store::open(&d);
        let mark = Mark::developed(9, Some((1, 2)), 1);
        assert_eq!(first.write(7, Kind::Small, &img(64, 40, 90), &mark, Space::Keep), Written::Yes);
        assert_eq!(first.write(8, Kind::Offline, &img(64, 40, 90), &Mark::camera(None), Space::Keep), Written::Yes);
        drop(first);
        let s = Store::empty(&d);
        assert!(!s.is_loaded());
        assert!(s.has(7, Kind::Small), "found on the disk");
        assert_eq!(s.mark(7, Kind::Small), Some(mark));
        assert!(!s.has(7, Kind::Offline) && !s.has(99, Kind::Small), "what is not there stays missing");
        assert!(s.read(8, Kind::Offline).is_some(), "read without asking first");
        assert_eq!(s.usage().files, 2, "both are entered");
        // a preview written after it was looked for is known at once
        assert_eq!(s.write(99, Kind::Small, &img(64, 40, 10), &Mark::camera(None), Space::Keep), Written::Yes);
        assert!(s.has(99, Kind::Small));
        s.load();
        assert!(s.is_loaded());
        assert_eq!(s.usage().files, 3, "the inventory enters nothing twice");
        assert!(s.has(7, Kind::Small) && !s.has(7, Kind::Offline));
        // with the inventory read it alone answers: a file put there behind its back is not looked for
        std::fs::copy(s.path(7, Kind::Small), s.path(7, Kind::Offline)).unwrap();
        assert!(!s.has(7, Kind::Offline));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn edge_choices() {
        assert_eq!(parse_edge(256), 512);
        assert_eq!(parse_edge(768), 1024);
        assert_eq!(parse_edge(1280), 1280);
        assert_eq!(parse_edge(0), EDGE_DEFAULT);
        assert_eq!(parse_edge(4000), 2048);
    }

    #[test]
    fn need_matrix() {
        let src = Some((10, 20));
        let want = |fp, src| Want { fp, src, rev: 1 };
        // camera picture, photo without settings: fine; with settings: develop; file changed: refresh
        let cam = Mark::camera(src);
        assert_eq!(cam.need(&want(None, src)), Need::Nothing);
        assert_eq!(cam.need(&want(Some(5), src)), Need::Develop);
        assert_eq!(cam.need(&want(None, Some((10, 21)))), Need::Refresh);
        // development: same settings fine; other settings or revision: develop; only the file: refresh
        let dev = Mark::developed(5, src, 1);
        assert_eq!(dev.need(&want(Some(5), src)), Need::Nothing);
        assert_eq!(dev.need(&want(Some(6), src)), Need::Develop);
        assert_eq!(dev.need(&Want { fp: Some(5), src, rev: 2 }), Need::Develop);
        assert_eq!(dev.need(&want(Some(5), Some((11, 20)))), Need::Refresh);
        // an older mark without settings shows an unknown state
        assert_eq!(Mark { look: Look::Developed, fp: None, src: None, rev: 1 }.need(&want(Some(5), src)), Need::Develop);
    }

    #[test]
    fn write_read_reopen_and_move_needs_no_rekey() {
        let d = temp("rw");
        let st = Store::open(&d);
        let m = Mark::developed(9, Some((100, 200)), 1);
        assert_eq!(st.write(7, Kind::Small, &img(64, 48, 10), &m, Space::Keep), Written::Yes);
        assert_eq!(st.write(7, Kind::Offline, &img(128, 96, 20), &Mark::camera(None), Space::Keep), Written::Yes);
        let (back, mark) = st.read(7, Kind::Small).unwrap();
        assert_eq!((back.width(), back.height(), mark), (64, 48, m));
        // another photo (virtual copy) has its own files
        assert!(!st.has(8, Kind::Small));
        let again = Store::open(&d);
        assert_eq!(again.usage().files, 2);
        assert_eq!(again.mark(7, Kind::Small), Some(m));
        assert_eq!(again.mark(7, Kind::Offline), Some(Mark::camera(None)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn turn_keeps_mark_and_developed_only() {
        let d = temp("turn");
        let st = Store::open(&d);
        let m = Mark::developed(1, None, 0);
        st.write(1, Kind::Small, &img(40, 20, 1), &m, Space::Keep);
        st.write(1, Kind::Offline, &img(80, 40, 2), &Mark::camera(None), Space::Keep);
        // only developed ones carry the photo's own turns
        assert_eq!(st.turn(1, 1, true), 1);
        let (small, mark) = st.read(1, Kind::Small).unwrap();
        assert_eq!((small.width(), small.height(), mark), (20, 40, m));
        assert_eq!(st.read(1, Kind::Offline).unwrap().0.width(), 80);
        // a change of the library orientation turns everything
        assert_eq!(st.turn(1, 1, false), 2);
        assert_eq!(st.read(1, Kind::Offline).unwrap().0.width(), 40);
        assert_eq!(st.turn(1, 0, false), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn force_writes_below_minimum_keep_does_not() {
        let d = temp("space");
        let mut st = Store::open(&d);
        st.min_free = u64::MAX;
        let m = Mark::camera(None);
        assert_eq!(st.write(1, Kind::Small, &img(8, 8, 1), &m, Space::Keep), Written::NoSpace);
        assert_eq!(st.write(1, Kind::Small, &img(8, 8, 1), &Mark::developed(1, None, 0), Space::Force), Written::Yes);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn small_store_is_all_recent() {
        let d = temp("trim");
        let st = Store::open(&d);
        for id in 1..=10 { st.write(id, Kind::Small, &img(32, 32, id as u8), &Mark::camera(None), Space::Keep); }
        // the 2000 most recent files are never tidied: nothing goes from a store this small
        assert_eq!(st.trim(0, None, &|| true), Trimmed::default());
        assert_eq!(st.usage().files, 10);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The same rule with a big store: only files beyond the 2000 most recent can go.
    #[test]
    fn trim_rule_on_a_big_store() {
        let d = temp("trim-big");
        let st = Store::open(&d);
        let tiny = img(8, 8, 0);
        // old, in this order of writing: camera (1..=20), developed (21..=40), offline (41..=60)
        for id in 1..=20 { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        for id in 21..=40 { st.write(id, Kind::Small, &tiny, &Mark::developed(1, None, 0), Space::Keep); }
        for id in 41..=60 { st.write(id, Kind::Offline, &tiny, &Mark::camera(None), Space::Keep); }
        // then 2000 recent ones that are never tidied
        for id in 1001..=3000 { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        st.set_unreachable([1, 41].into_iter().collect());
        st.set_active(Some(2));
        let per = st.usage().small_bytes / (st.usage().files as u64 - 20).max(1);
        let all = st.usage().small_bytes - per; // the limit counts the small previews of reachable photos (1 is not)
        // remove about 25 files: camera first (18 allowed: 1 unreachable, 2 active), then 7 developed
        let t = st.trim(all - 25 * per, None, &|| true);
        assert!(t.files >= 25 && t.files <= 27, "removed {}", t.files);
        assert!(st.has(1, Kind::Small) && st.has(2, Kind::Small), "unreachable and active stay");
        assert!((3..=20).all(|id| !st.has(id, Kind::Small)), "camera previews go first");
        assert!((21..=40).filter(|id| !st.has(*id, Kind::Small)).count() >= 6);
        assert!((41..=60).all(|id| st.has(id, Kind::Offline)), "offline copies last");
        assert!((1001..=3000).all(|id| st.has(id, Kind::Small)), "recent ones stay");
        // everything possible: only protected and recent files remain
        st.trim(0, None, &|| true);
        let left = st.usage();
        assert_eq!(left.files, 2000 + 3 + 19, "2000 recent + unreachable 1 and 41 + active 2 + the offline copies (the limit never takes them)");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The limit of the cache counts the previews of reachable photos only. Previews of photos that are not reachable
    /// never count against it, and offline copies are never touched by it (they have their own limit).
    #[test]
    fn the_cache_limit_ignores_unreachable_previews_and_offline_copies() {
        let d = temp("limit-scope");
        let st = Store::open(&d);
        let tiny = img(8, 8, 0);
        // old: previews of photos on a drive that is away (101..=140), offline copies of reachable photos (1..=20) and
        // camera previews of reachable photos (21..=30)
        for id in 101..=140 { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        for id in 1..=20 { st.write(id, Kind::Offline, &tiny, &Mark::camera(None), Space::Keep); }
        for id in 21..=30 { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        // then the 2000 most recent files that are never tidied
        for id in 1001..=3000 { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        st.set_unreachable((101..=140).collect());
        let per = st.usage().small_bytes / (40 + 10 + 2000);
        let reachable_small = (10 + 2000) * per;
        // the limit leaves room for 5 reachable previews fewer than there are
        let budget = reachable_small - 5 * per;
        let t = st.trim(budget, None, &|| true);
        assert_eq!(t.files, 5, "only what the limit asks for: {t:?}");
        assert!((1..=20).all(|id| st.has(id, Kind::Offline)), "the limit never touches offline copies");
        assert!((101..=140).all(|id| st.has(id, Kind::Small)), "previews of unreachable photos stay");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What the slideshow stored for photos on this Mac (an offline entry) is ordinary cache: it counts towards the
    /// cache limit and is trimmed; the real offline copies of photos on other drives are not.
    #[test]
    fn slideshow_renders_of_photos_on_this_mac_count_towards_the_cache_limit() {
        let d = temp("local-offline");
        let st = Store::open(&d);
        let tiny = img(8, 8, 0);
        // old: renders of photos on this Mac (1..=10, offline entries), real offline copies of a NAS (101..=110)
        for id in 101..=110 { st.write(id, Kind::Offline, &tiny, &Mark::camera(None), Space::Keep); }
        for id in 1..=10 { st.write(id, Kind::Offline, &tiny, &Mark::camera(None), Space::Keep); }
        for id in 1001..=3000 { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        st.set_unreachable(HashSet::new());
        let per = st.usage().small_bytes / 2000;
        // until the library has told which photos are on other drives, every offline entry is an offline copy
        assert!(!st.is_local_offline(1));
        st.set_local_images((1..=10).collect());
        assert!(st.is_local_offline(1) && !st.is_local_offline(101));
        // a photo the library does not know yet is not local: its large file stays an offline copy
        assert!(!st.is_local_offline(555) && st.is_local_offline(stand_in_id(7)));
        assert_eq!(st.counted_bytes(), (2000 + 10) * per);
        // room for 4 files fewer: the oldest renders go, the NAS copies stay
        let t = st.trim(st.counted_bytes() - 4 * per, None, &|| true);
        assert_eq!(t.files, 4, "{t:?}");
        assert_eq!((1..=10).filter(|id| st.has(*id, Kind::Offline)).count(), 6);
        assert!((101..=110).all(|id| st.has(id, Kind::Offline)));
        // the offline limit looks at the real copies only
        let t = st.trim(u64::MAX, Some(0), &|| true);
        assert_eq!(t.files, 10);
        assert!((1..=10).filter(|id| st.has(*id, Kind::Offline)).count() == 6 && !(101..=110).any(|id| st.has(id, Kind::Offline)));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// "Regenerate all previews" deletes everything of reachable photos (developments and offline copies too), and
    /// nothing of photos whose drive is away, marked or not yet marked.
    #[test]
    fn regenerating_removes_all_of_reachable_photos_and_none_of_unreachable_ones() {
        let d = temp("regen");
        let st = Store::open(&d);
        let tiny = img(8, 8, 0);
        let here = d.join("here.dng");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&here, b"x").unwrap();
        let gone = d.join("drive-not-mounted").join("gone.dng");
        for id in [1, 2, 3] {
            st.write(id, Kind::Small, &tiny, &if id == 1 { Mark::developed(5, None, 1) } else { Mark::camera(None) }, Space::Keep);
            st.write(id, Kind::Offline, &tiny, &Mark::developed(5, None, 1), Space::Keep);
        }
        // nothing before the library has told
        assert_eq!(st.clear_all_reachable(), 0);
        // 1 reachable (developed), 2 marked unreachable, 3 not marked but its file is not there
        st.set_protection([2].into_iter().collect(), [(1, here), (3, gone)].into_iter().collect());
        assert_eq!(st.clear_all_reachable(), 2);
        assert!(!st.has(1, Kind::Small) && !st.has(1, Kind::Offline), "developments and offline copies go too");
        assert!(st.has(2, Kind::Small) && st.has(2, Kind::Offline));
        assert!(st.has(3, Kind::Small) && st.has(3, Kind::Offline));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn offline_limit_spares_unreachable_and_orphans_go() {
        let d = temp("offline");
        let st = Store::open(&d);
        let tiny = img(16, 16, 3);
        for id in 1..=6 { st.write(id, Kind::Offline, &tiny, &Mark::camera(None), Space::Keep); }
        st.set_unreachable([1, 2].into_iter().collect());
        let one = st.usage().offline_bytes / 6;
        // KEEP_RECENT protects everything in a store this small: the limit acts on the rest, i.e. nothing here
        assert_eq!(st.trim(u64::MAX, Some(one), &|| true).files, 0);
        let known: HashSet<i64> = [1, 2, 3].into_iter().collect();
        assert_eq!(st.retain_ids(&known), 3);
        assert_eq!(st.usage().files, 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn leftovers_of_a_hard_stop_are_swept_but_not_young_ones() {
        let d = temp("sweep");
        let st = Store::open(&d);
        st.write(5, Kind::Small, &img(8, 8, 1), &Mark::camera(None), Space::Keep);
        let dir = st.path(5, Kind::Small).parent().unwrap().to_path_buf();
        std::fs::write(dir.join("5-s.tmp"), b"x").unwrap();
        std::fs::write(dir.join("9-o.turn"), b"x").unwrap();
        assert_eq!(st.sweep_leftovers(Duration::from_secs(3600)), 0, "young: a write may be running");
        assert_eq!(st.sweep_leftovers(Duration::ZERO), 2);
        assert!(st.has(5, Kind::Small) && st.path(5, Kind::Small).is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A drive taken away while the library has not looked at the files yet (status 0): nothing of it goes.
    #[test]
    fn unmounted_drive_protects_at_deletion_time() {
        let d = temp("unmounted");
        let st = Store::open(&d);
        let tiny = img(8, 8, 0);
        let here = d.join("original-here.dng");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&here, b"x").unwrap();
        let gone = d.join("drive-not-mounted").join("original-gone.dng");
        for id in [1, 2] { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        st.write(2, Kind::Offline, &tiny, &Mark::camera(None), Space::Keep);
        // the library has not told anything yet: nothing is tidied away
        assert!(!st.protection_known());
        assert_eq!(st.clear_cameras(), 0);
        assert_eq!(st.trim(0, None, &|| true), Trimmed::default());
        assert!(!st.remove_if_reachable(1, Kind::Small));
        // told, but both photos have status 0 (not marked unreachable): the disk decides at deletion time
        st.set_protection(HashSet::new(), [(1, here.clone()), (2, gone.clone())].into_iter().collect());
        assert_eq!(st.clear_cameras(), 1, "photo 1 only, nothing of photo 2");
        assert!(!st.has(1, Kind::Small) && st.has(2, Kind::Small) && st.has(2, Kind::Offline));
        // the same for tidying: the unreachable one stays, even beyond the recent files
        for id in 1001..=3100 { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        st.trim(0, None, &|| true);
        assert!(st.has(2, Kind::Small) && st.has(2, Kind::Offline), "the original is not there: its previews stay");
        assert!(!st.remove_if_reachable(2, Kind::Small));
        // the drive is back: regular again
        std::fs::create_dir_all(gone.parent().unwrap()).unwrap();
        std::fs::write(&gone, b"x").unwrap();
        st.clear_cameras();
        assert!(!st.has(2, Kind::Small) && !st.has(2, Kind::Offline), "reachable again: camera previews go as usual");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Measurement for a big library (run by hand): `cargo test -p library --release store_50000 -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn store_50000() {
        let d = temp("50k");
        let st = Store::open(&d);
        let tiny = img(8, 8, 0);
        let t0 = sysdirs::clock::Instant::now();
        for id in 1..=50_000 { st.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep); }
        eprintln!("write 50000: {:?}", t0.elapsed());
        let t1 = sysdirs::clock::Instant::now();
        let again = Store::open(&d);
        eprintln!("open 50000: {:?} ({} files)", t1.elapsed(), again.usage().files);
        let t2 = sysdirs::clock::Instant::now();
        let t = again.trim(0, None, &|| true);
        eprintln!("trim: {:?}, removed {}", t2.elapsed(), t.files);
        let _ = std::fs::remove_dir_all(&d);
    }
}
