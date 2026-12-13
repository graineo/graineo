//! The folder tree of an import from a folder: read lazily in the background, so choosing a large folder (a whole
//! Downloads folder with a thousand subfolders) never holds up the window.
//!
//! - **Default:** only the chosen folder itself is checked; its subfolders are listed (names and photo counts follow
//!   one by one) but not checked, and their nodes start closed.
//! - **Lazily:** a folder is listed (its own photos and the names of its subfolders, never deeper) when it becomes
//!   visible: the chosen folder at once, its subfolders next, the subfolders of an opened node when it is opened.
//!   Checking a node "with subfolders" lists its whole subtree, bounded by [`MAX_NODES`].
//! - **Check:** a check on a node switches its subfolders with it (also those listed later); a node whose subtree is
//!   partly checked shows the mixed state ([`Check::Mixed`]).
//! - **Skipped:** hidden folders, packages and libraries of other programs (`.app`, `.photoslibrary`, `node_modules`,
//!   `.git`, ...), see [`skip_dir`] (the sync's rules plus some more).
//! - **Below:** each visible folder also gets the number of photos in its whole subtree (without its own), counted
//!   by a third background thread ([`count_below`]: cached per folder, bounded by [`MAX_COUNT_DIRS`], cancellable).
//!   Until it is there the row says so; it never shows a provisional 0.
//! - **Cancel:** [`Lister`] stops at once when its flag is set (a new source, the window closed, "Abbrechen").

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::card_import::{self, Candidate};
use crate::db::Db;

/// At most this many folders are listed per source (a deep tree checked "with subfolders" stops there and says so).
pub const MAX_NODES: usize = 5000;

/// The count "below" a folder visits at most this many folders per request (a larger subtree shows "≥ N").
pub const MAX_COUNT_DIRS: usize = 20_000;

/// Folders an import never looks into: the sync's rules ([`crate::reconcile::skip`]: hidden folders, photo libraries
/// of other programs, applications, bundles) and folders of developer tools and archives that hold no photos of the user.
pub fn skip_dir(name: &str) -> bool {
    if crate::reconcile::skip(name) {
        return true;
    }
    let lower = name.to_lowercase();
    ["node_modules", "__macosx", "__pycache__", "bower_components", ".git", ".svn"].contains(&lower.as_str())
        || [".xcodeproj", ".xcworkspace", ".xcassets", ".framework", ".plugin", ".kext", ".pkg", ".mpkg", ".dtbase2", ".lrlibrary", ".rcproj", ".photosLibrary", ".logicx", ".band"]
            .iter()
            .any(|e| lower.ends_with(&e.to_lowercase()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    On,
    Off,
    Mixed,
}

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub parent: Option<usize>,
    /// subfolders; `None` until the folder is listed
    pub children: Option<Vec<usize>>,
    /// photos directly in the folder (provisional "already there" by name and size); `None` until listed
    pub photos: Option<Vec<Candidate>>,
    /// photos with capture date and "already there" by content (only for checked folders)
    pub complete: bool,
    /// the folder itself is checked (its own photos are imported)
    pub on: bool,
    /// subfolders listed later take the check of this node
    pub follow: bool,
    pub open: bool,
    /// a listing or completion was asked for
    pub asked: bool,
    pub asked_complete: bool,
    /// the folder could not be read
    pub error: bool,
    /// photos in the subtree below this folder (without its own); `None` while being counted
    pub below: Option<usize>,
    /// the count below hit [`MAX_COUNT_DIRS`] or was cancelled: `below` is a lower bound
    pub below_capped: bool,
    pub asked_below: bool,
}

impl Node {
    /// Number of photos (RAW+JPEG of one shot = one photo).
    pub fn photo_count(&self) -> Option<usize> {
        self.photos.as_ref().map(|p| crate::import_select::group(p).len())
    }

    /// Nothing at all in this folder and below (known for sure): the row is dimmed.
    pub fn empty_subtree(&self) -> bool {
        self.photo_count() == Some(0) && self.below == Some(0) && !self.below_capped
    }

    /// Photos already in the library (the RAW decides).
    pub fn photos_there(&self) -> usize {
        let Some(p) = &self.photos else { return 0 };
        crate::import_select::group(p).iter().filter(|m| crate::import_select::status(p, m) == crate::import_select::Status::There).count()
    }
}

/// The tree of one source folder.
#[derive(Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
    /// the node limit was reached: deeper folders are not listed
    pub limited: bool,
    /// bumped on every change of checked photos (the grid is rebuilt from it)
    pub version: u64,
}

impl Tree {
    /// A tree with only `root`, checked (its subfolders follow unchecked).
    pub fn new(root: &Path) -> Tree {
        let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
        Tree { nodes: vec![Node { path: root.to_path_buf(), name, on: true, open: true, ..Default::default() }], limited: false, version: 1 }
    }

    pub fn root(&self) -> Option<&Node> {
        self.nodes.first()
    }

    fn descendants(&self, i: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = vec![i];
        while let Some(n) = stack.pop() {
            for &c in self.nodes[n].children.iter().flatten() {
                out.push(c);
                stack.push(c);
            }
        }
        out
    }

    /// The check shown on node `i`: on, off, or mixed when its subtree is partly checked.
    pub fn check(&self, i: usize) -> Check {
        let n = &self.nodes[i];
        let mut any_on = n.on;
        let mut any_off = !n.on;
        for c in n.children.iter().flatten() {
            match self.check(*c) {
                Check::On => any_on = true,
                Check::Off => any_off = true,
                Check::Mixed => return Check::Mixed,
            }
            if any_on && any_off {
                return Check::Mixed;
            }
        }
        match (any_on, any_off) {
            (true, false) => Check::On,
            (false, true) => Check::Off,
            _ => Check::Mixed,
        }
    }

    /// Check or uncheck node `i` with its whole subtree (subfolders listed later follow).
    pub fn set(&mut self, i: usize, on: bool) {
        for n in std::iter::once(i).chain(self.descendants(i)) {
            self.nodes[n].on = on;
            self.nodes[n].follow = on;
        }
        self.version += 1;
    }

    /// Check or uncheck node `i` alone (its subfolders keep their checks).
    pub fn set_alone(&mut self, i: usize, on: bool) {
        self.nodes[i].on = on;
        self.nodes[i].follow = false;
        self.version += 1;
    }

    /// The click on a node's check: a checked node is unchecked with its subtree, an unchecked or mixed one checked
    /// with its subtree.
    pub fn toggle(&mut self, i: usize) {
        let on = self.check(i) != Check::On;
        self.set(i, on);
    }

    /// "Alle": every folder listed so far (not deeper).
    pub fn all(&mut self, on: bool) {
        for n in &mut self.nodes {
            n.on = on;
            n.follow = false;
        }
        self.version += 1;
    }

    /// Take a listing of node `i`.
    pub fn listed(&mut self, i: usize, dirs: Vec<PathBuf>, photos: Option<Vec<Candidate>>) {
        let (depth, on, follow) = (self.nodes[i].depth, self.nodes[i].on, self.nodes[i].follow);
        let mut kids = Vec::new();
        for d in dirs {
            if self.nodes.len() >= MAX_NODES {
                self.limited = true;
                break;
            }
            let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            kids.push(self.nodes.len());
            self.nodes.push(Node { path: d, name, depth: depth + 1, parent: Some(i), on: on && follow, follow, ..Default::default() });
        }
        let n = &mut self.nodes[i];
        n.error = photos.is_none();
        n.photos = Some(photos.unwrap_or_default());
        n.children = Some(kids);
        if n.on {
            self.version += 1;
        }
    }

    /// Take the completed photos of node `i` (capture dates, "already there" by content).
    pub fn completed(&mut self, i: usize, photos: Vec<Candidate>) {
        let n = &mut self.nodes[i];
        n.photos = Some(photos);
        n.complete = true;
        self.version += 1;
    }

    /// Nodes to list now: the root, the subfolders of an open node (their counts), every node of a followed subtree.
    pub fn want_listing(&self) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&i| {
                let n = &self.nodes[i];
                !n.asked && n.children.is_none() && n.parent.is_none_or(|p| self.nodes[p].open || self.nodes[p].follow || n.on)
            })
            .collect()
    }

    /// Visible nodes whose count below is not asked yet.
    pub fn want_below(&self) -> Vec<usize> {
        self.visible().into_iter().filter(|&i| !self.nodes[i].asked_below).collect()
    }

    /// Take the count below node `i`.
    pub fn counted_below(&mut self, i: usize, below: usize, capped: bool) {
        self.nodes[i].below = Some(below);
        self.nodes[i].below_capped = capped;
    }

    /// Checked nodes whose photos are listed but not completed yet.
    pub fn want_completion(&self) -> Vec<usize> {
        (0..self.nodes.len()).filter(|&i| self.nodes[i].on && !self.nodes[i].asked_complete && self.nodes[i].photos.as_ref().is_some_and(|p| !p.is_empty())).collect()
    }

    /// Still reading what the import takes (a checked node not listed or not completed; a followed subtree not done)?
    pub fn busy(&self) -> bool {
        self.nodes.iter().any(|n| (n.on || n.follow) && (n.children.is_none() || (!n.complete && n.photos.as_ref().is_some_and(|p| !p.is_empty()))))
    }

    /// The photos of the checked folders, in tree order.
    pub fn chosen_photos(&self) -> Vec<Candidate> {
        self.order().into_iter().filter(|&i| self.nodes[i].on).flat_map(|i| self.nodes[i].photos.clone().unwrap_or_default()).collect()
    }

    /// The checked folders that hold photos.
    pub fn chosen_folders(&self) -> Vec<PathBuf> {
        self.nodes.iter().filter(|n| n.on && n.photos.as_ref().is_some_and(|p| !p.is_empty())).map(|n| n.path.clone()).collect()
    }

    /// All nodes depth first (children by name).
    pub fn order(&self) -> Vec<usize> {
        let mut out = Vec::new();
        if self.nodes.is_empty() {
            return out;
        }
        let mut stack = vec![0];
        while let Some(i) = stack.pop() {
            out.push(i);
            for &c in self.nodes[i].children.iter().flatten().rev() {
                stack.push(c);
            }
        }
        out
    }

    /// The rows shown: the root and the children of open nodes.
    pub fn visible(&self) -> Vec<usize> {
        let mut out = Vec::new();
        if self.nodes.is_empty() {
            return out;
        }
        let mut stack = vec![0];
        while let Some(i) = stack.pop() {
            out.push(i);
            if self.nodes[i].open {
                for &c in self.nodes[i].children.iter().flatten().rev() {
                    stack.push(c);
                }
            }
        }
        out
    }
}

/// One listing: subfolders (by name, skipped ones left out) and the photos directly in `dir`, with "already there"
/// by name and size. `None` for the photos: the folder could not be read.
pub fn list_dir(db: Option<&Db>, dir: &Path, cancel: &AtomicBool) -> (Vec<PathBuf>, Option<Vec<Candidate>>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return (Vec::new(), None) };
    let mut dirs = Vec::new();
    for e in rd.flatten() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) && !skip_dir(&e.file_name().to_string_lossy()) {
            dirs.push(e.path());
        }
    }
    dirs.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let mut photos = card_import::list_flat(dir);
    if let Some(db) = db {
        for k in &mut photos {
            k.duplicate = card_import::known_by_name(db, k);
        }
    }
    (dirs, Some(photos))
}

/// Photos directly in `dir` (RAW+JPEG of one shot = one photo), without reading metadata.
fn own_photos(dir: &Path) -> (usize, Vec<PathBuf>) {
    let mut cand = Vec::new();
    let mut dirs = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            if !skip_dir(&n) {
                dirs.push(e.path());
            }
        } else if t.is_file() && !n.starts_with('.') {
            if let Some(f) = crate::format_from_extension(&n) {
                cand.push(Candidate { path: e.path(), format: f.to_string(), ..Default::default() });
            }
        }
    }
    (crate::import_select::group(&cand).len(), dirs)
}

/// Photos in the whole subtree of `dir` (its own included). `cache` holds finished subtrees (`(total, capped)`),
/// `budget` the folders still allowed to be read. Returns `(total, capped)`; capped: the budget ran out or `cancel`
/// was set, the total is a lower bound and not cached.
pub fn count_tree(dir: &Path, cache: &mut std::collections::HashMap<PathBuf, (usize, bool)>, budget: &mut usize, cancel: &AtomicBool) -> (usize, bool) {
    if let Some(&(n, false)) = cache.get(dir) {
        return (n, false);
    }
    if *budget == 0 || cancel.load(Ordering::Relaxed) {
        return (0, true);
    }
    *budget -= 1;
    let (own, dirs) = own_photos(dir);
    let (mut total, mut capped) = (own, false);
    for d in dirs {
        let (n, c) = count_tree(&d, cache, budget, cancel);
        total += n;
        capped |= c;
    }
    if !capped {
        cache.insert(dir.to_path_buf(), (total, false));
    }
    (total, capped)
}

/// Photos below `dir` (in its subfolders, not its own): `(count, capped)`.
pub fn count_below(dir: &Path, cache: &mut std::collections::HashMap<PathBuf, (usize, bool)>, cancel: &AtomicBool) -> (usize, bool) {
    let mut budget = MAX_COUNT_DIRS;
    let (_, dirs) = own_photos(dir);
    let (mut total, mut capped) = (0, false);
    for d in dirs {
        let (n, c) = count_tree(&d, cache, &mut budget, cancel);
        total += n;
        capped |= c;
    }
    (total, capped)
}

enum Job {
    List(usize, PathBuf),
    Complete(usize, Vec<Candidate>),
    Below(usize, PathBuf),
}

/// What the background threads delivered.
pub enum Done {
    Listed(usize, Vec<PathBuf>, Option<Vec<Candidate>>),
    Completed(usize, Vec<Candidate>),
    Below(usize, usize, bool),
}

/// The background reader of one tree: one thread lists folders, one completes the photos of checked folders (capture
/// dates, checksums), both at low priority. Dropped or cancelled: both stop after the current folder.
pub struct Lister {
    lists: Arc<(Mutex<VecDeque<Job>>, std::sync::Condvar)>,
    completes: Arc<(Mutex<VecDeque<Job>>, std::sync::Condvar)>,
    belows: Arc<(Mutex<VecDeque<Job>>, std::sync::Condvar)>,
    pub done: Arc<Mutex<Vec<Done>>>,
    pub cancel: Arc<AtomicBool>,
}

impl Lister {
    /// `wake`: called after each result (repaint); `db`: opens the library for the comparison.
    pub fn start(wake: Arc<dyn Fn() + Send + Sync>, db: Arc<dyn Fn() -> Option<Db> + Send + Sync>) -> Lister {
        let l = Lister { lists: Arc::default(), completes: Arc::default(), belows: Arc::default(), done: Arc::default(), cancel: Arc::default() };
        for which in [0, 1, 2] {
            let q = [&l.lists, &l.completes, &l.belows][which].clone();
            let (done, cancel, wake, db) = (l.done.clone(), l.cancel.clone(), wake.clone(), db.clone());
            std::thread::Builder::new()
                .name(["import-list", "import-complete", "import-count"][which].into())
                .spawn(move || {
                    crate::preview::low_priority_thread();
                    let db = if which == 2 { None } else { db() };
                    let mut cache = std::collections::HashMap::new();
                    loop {
                        let job = {
                            let (m, cv) = &*q;
                            let mut g = m.lock().unwrap();
                            loop {
                                if cancel.load(Ordering::Relaxed) {
                                    return;
                                }
                                if let Some(j) = g.pop_front() {
                                    break j;
                                }
                                g = cv.wait_timeout(g, std::time::Duration::from_millis(200)).unwrap().0;
                            }
                        };
                        let out = match job {
                            Job::List(i, p) => {
                                let (d, ph) = list_dir(db.as_ref(), &p, &cancel);
                                Done::Listed(i, d, ph)
                            }
                            Job::Complete(i, mut photos) => {
                                if let Some(db) = &db {
                                    card_import::complete(db, &mut photos, &|_, _| {});
                                }
                                Done::Completed(i, photos)
                            }
                            Job::Below(i, p) => {
                                let (n, c) = count_below(&p, &mut cache, &cancel);
                                Done::Below(i, n, c)
                            }
                        };
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        done.lock().unwrap().push(out);
                        wake();
                    }
                })
                .ok();
        }
        l
    }

    fn push(q: &Arc<(Mutex<VecDeque<Job>>, std::sync::Condvar)>, j: Job) {
        q.0.lock().unwrap().push_back(j);
        q.1.notify_one();
    }

    /// Take what was delivered into `tree` and ask for what it needs next. Returns: anything changed?
    pub fn pump(&self, tree: &mut Tree) -> bool {
        let done: Vec<Done> = std::mem::take(&mut *self.done.lock().unwrap());
        let changed = !done.is_empty();
        for d in done {
            match d {
                Done::Listed(i, dirs, photos) if i < tree.nodes.len() => tree.listed(i, dirs, photos),
                Done::Completed(i, photos) if i < tree.nodes.len() => tree.completed(i, photos),
                Done::Below(i, n, c) if i < tree.nodes.len() => tree.counted_below(i, n, c),
                _ => {}
            }
        }
        if self.cancel.load(Ordering::Relaxed) {
            return changed;
        }
        for i in tree.want_listing() {
            tree.nodes[i].asked = true;
            Self::push(&self.lists, Job::List(i, tree.nodes[i].path.clone()));
        }
        for i in tree.want_completion() {
            tree.nodes[i].asked_complete = true;
            Self::push(&self.completes, Job::Complete(i, tree.nodes[i].photos.clone().unwrap_or_default()));
        }
        for i in tree.want_below() {
            tree.nodes[i].asked_below = true;
            Self::push(&self.belows, Job::Below(i, tree.nodes[i].path.clone()));
        }
        changed
    }

    /// Stop reading (nodes not listed stay unknown; a followed subtree stops where it is).
    pub fn stop(&self, tree: &mut Tree) {
        self.cancel.store(true, Ordering::Relaxed);
        self.lists.1.notify_all();
        self.completes.1.notify_all();
        self.belows.1.notify_all();
        for n in &mut tree.nodes {
            n.follow = false;
        }
    }
}

impl Drop for Lister {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.lists.1.notify_all();
        self.completes.1.notify_all();
        self.belows.1.notify_all();
    }
}

/// Paths of a tree's checked folders as a set (tests and the import).
pub fn chosen_set(tree: &Tree) -> HashSet<PathBuf> {
    tree.chosen_folders().into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-import-tree-{name}-{}-{}", std::process::id(), crate::now()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn jpg(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"not really a jpeg").unwrap();
    }

    /// Run the lister until nothing is asked any more (or `until` holds).
    fn settle(l: &Lister, t: &mut Tree) {
        let deadline = sysdirs::clock::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            l.pump(t);
            let pending = t.nodes.iter().any(|n| (n.asked && n.children.is_none()) || (n.asked_complete && !n.complete));
            if !pending && t.want_listing().is_empty() && t.want_completion().is_empty() {
                break;
            }
            assert!(sysdirs::clock::Instant::now() < deadline, "tree did not settle");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn lister() -> Lister {
        Lister::start(Arc::new(|| {}), Arc::new(|| None))
    }

    /// Default: only the chosen folder; its subfolders are listed (counts) but unchecked and closed, nothing deeper.
    #[test]
    fn only_the_chosen_folder_by_default() {
        let d = lab("default");
        jpg(&d.join("a.jpg"));
        jpg(&d.join("x/b.jpg"));
        jpg(&d.join("x/y/c.jpg"));
        jpg(&d.join("z/c.jpg"));
        let mut t = Tree::new(&d);
        let l = lister();
        settle(&l, &mut t);
        let listed = |t: &Tree| t.nodes.iter().filter(|n| n.children.is_some()).count();
        assert_eq!(listed(&t), 3, "root and its two subfolders, nothing deeper");
        assert_eq!(t.chosen_photos().len(), 1);
        assert_eq!(t.check(0), Check::Mixed, "the folder alone: its subfolders are not checked");
        let x = t.nodes.iter().position(|n| n.name == "x").unwrap();
        assert_eq!((t.nodes[x].photo_count(), t.nodes[x].on, t.nodes[x].open), (Some(1), false, false));
        assert!(t.nodes[x].children.is_some(), "listed for its count");
        // opening x lists y
        t.nodes[x].open = true;
        settle(&l, &mut t);
        assert_eq!(listed(&t), 4);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A check switches the subtree with it, also folders listed later; the parent shows the mixed state.
    #[test]
    fn check_follows_into_the_subtree_and_shows_mixed() {
        let d = lab("check");
        jpg(&d.join("a.jpg"));
        jpg(&d.join("x/b.jpg"));
        jpg(&d.join("x/y/c.jpg"));
        jpg(&d.join("x/y/w/e.jpg"));
        jpg(&d.join("z/c.jpg"));
        let mut t = Tree::new(&d);
        let l = lister();
        settle(&l, &mut t);
        let x = t.nodes.iter().position(|n| n.name == "x").unwrap();
        t.toggle(x);
        settle(&l, &mut t);
        assert_eq!(t.check(x), Check::On);
        assert_eq!(t.chosen_photos().len(), 4, "a + x + y + w, listed when checked");
        assert_eq!(t.check(0), Check::Mixed, "z is not checked");
        let y = t.nodes.iter().position(|n| n.name == "y").unwrap();
        t.set_alone(y, false);
        assert_eq!(t.check(x), Check::Mixed);
        t.toggle(x);
        assert_eq!(t.check(x), Check::On, "mixed → on with the subtree");
        t.toggle(x);
        assert_eq!(t.check(x), Check::Off, "on → off with the subtree");
        t.toggle(0);
        assert_eq!(t.check(0), Check::On);
        t.all(false);
        assert_eq!(t.check(0), Check::Off);
        assert!(t.chosen_photos().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder with nothing of its own but photos deep below: its own count 0, the count below 2 (never a
    /// provisional 0), an empty subtree is known as such; the count is bounded.
    #[test]
    fn counts_photos_below() {
        let d = lab("below");
        for i in 0..400 {
            std::fs::create_dir_all(d.join(format!("viele/s{i:03}"))).unwrap();
        }
        jpg(&d.join("viele/s007/tief/a.jpg"));
        jpg(&d.join("viele/s300/b.jpg"));
        jpg(&d.join("viele/s300/b.cr2"));
        jpg(&d.join("leer/x/notes.txt"));
        jpg(&d.join("c.jpg"));
        let mut t = Tree::new(&d);
        let l = lister();
        let deadline = sysdirs::clock::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            l.pump(&mut t);
            if t.visible().iter().all(|&i| t.nodes[i].below.is_some()) && t.nodes[0].children.is_some() {
                break;
            }
            for n in &t.nodes {
                assert!(n.below != Some(0) || n.asked_below, "no 0 before counting");
            }
            assert!(sysdirs::clock::Instant::now() < deadline, "counts did not arrive");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let viele = t.nodes.iter().position(|n| n.name == "viele").unwrap();
        assert_eq!((t.nodes[viele].photo_count(), t.nodes[viele].below, t.nodes[viele].below_capped), (Some(0), Some(2), false), "RAW+JPEG = one photo");
        assert_eq!((t.nodes[0].photo_count(), t.nodes[0].below), (Some(1), Some(2)));
        let leer = t.nodes.iter().position(|n| n.name == "leer").unwrap();
        assert!(t.nodes[leer].empty_subtree());
        assert!(!t.nodes[viele].empty_subtree());
        // bounded
        let mut cache = std::collections::HashMap::new();
        let mut budget = 10;
        let (_, capped) = count_tree(&d.join("viele"), &mut cache, &mut budget, &AtomicBool::new(false));
        assert!(capped, "budget of 10 folders runs out");
        assert!(count_below(&d, &mut std::collections::HashMap::new(), &AtomicBool::new(true)).1, "cancelled = capped");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Hidden folders, packages and folders of other programs are skipped.
    #[test]
    fn skipped_folders() {
        for n in [".git", "node_modules", "Photos Library.photoslibrary", "Foo.app", ".hidden", "X.xcodeproj", "Lightroom Catalog Previews.lrdata", "__MACOSX", "$RECYCLE.BIN"] {
            assert!(skip_dir(n), "{n}");
        }
        for n in ["Urlaub 2024", "DCIM", "app", "git", "Library"] {
            assert!(!skip_dir(n), "{n}");
        }
        let d = lab("skip");
        jpg(&d.join("node_modules/a.jpg"));
        jpg(&d.join(".git/a.jpg"));
        jpg(&d.join("Fotos/a.jpg"));
        let (dirs, _) = list_dir(None, &d, &AtomicBool::new(false));
        assert_eq!(dirs, vec![d.join("Fotos")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A thousand subfolders: the root is there at once, the reading can be cancelled and stops, and a checked
    /// deep subtree stops at the node limit.
    #[test]
    fn lazy_reading_cancels_and_is_bounded() {
        let d = lab("many");
        for i in 0..1000 {
            jpg(&d.join(format!("f{i:04}/a.jpg")));
        }
        let t0 = sysdirs::clock::Instant::now();
        let mut t = Tree::new(&d);
        let l = lister();
        // the root listing alone
        let deadline = sysdirs::clock::Instant::now() + std::time::Duration::from_secs(5);
        while t.nodes[0].children.is_none() {
            l.pump(&mut t);
            assert!(sysdirs::clock::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        eprintln!("import tree: 1000 subfolders, first rows after {:?}", t0.elapsed());
        assert!(t0.elapsed() < std::time::Duration::from_millis(500), "first rows after {:?}", t0.elapsed());
        assert_eq!(t.nodes.len(), 1001);
        l.stop(&mut t);
        std::thread::sleep(std::time::Duration::from_millis(300));
        l.pump(&mut t);
        let listed = t.nodes.iter().filter(|n| n.children.is_some()).count();
        std::thread::sleep(std::time::Duration::from_millis(300));
        l.pump(&mut t);
        assert_eq!(listed, t.nodes.iter().filter(|n| n.children.is_some()).count(), "nothing listed after the cancel");
        assert!(!t.busy() || t.nodes.iter().all(|n| !n.follow));
        // bounded: a tree never grows over the limit
        let mut big = Tree::new(&d);
        big.nodes[0].follow = true;
        let l2 = lister();
        settle(&l2, &mut big);
        assert!(big.nodes.len() <= MAX_NODES);
        let _ = std::fs::remove_dir_all(&d);
    }
}
