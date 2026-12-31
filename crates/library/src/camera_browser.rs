//! Cameras connected by USB on systems that only offer blocking calls (Windows, Linux): the counterpart of
//! `camera_mac::Browser` with the same functions, over a [`Backend`]. It exists as long as the import window.
//!
//! - One thread looks for cameras every two seconds. A chosen camera gets its own thread, which holds the session and
//!   answers one request after the other; thumbnails, checksums and downloads wait for it on their helper threads.
//!   Nothing here blocks the thread that draws.
//! - A camera held by another program, locked or refused is tried again by itself; a pulled one keeps its row and
//!   is opened again when it is back (an import waits for it).
//! - Downloads come in pieces and are written by the thread that asked for them: when it gives up, no file stays open
//!   behind its back and [`crate::import_source::fetch_verified`] can remove the partial file.
//! - Names from the camera are untrusted: they are cleaned before they become paths ([`clean_rel`]).

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use sysdirs::clock::Instant;

use crate::camera_backend::{Backend, Found, Problem, Session};
use crate::import_source::{self as isrc, CamState, Row, Source, SourceFile, Storage};

/// How often the search looks for cameras.
const SEARCH: Duration = Duration::from_secs(2);
/// A camera that could not be opened or shows nothing is tried again after this time.
const RETRY: Duration = Duration::from_secs(3);
/// An empty list is read again this often (cards that wake up late).
const EMPTY_TRIES: u32 = 10;
/// Longest wait for an answer (also between two pieces of a download).
const ANSWER: Duration = Duration::from_secs(60);
/// Longest wait for a pulled camera to leave the system's list.
const SETTLE: Duration = Duration::from_millis(300);

fn log(m: &str) {
    if std::env::var_os("GRAINEO_CAMERA_LOG").is_some() {
        eprintln!("camera [{}] {m}", std::thread::current().name().unwrap_or("?"));
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A request to the thread of a camera.
enum Job {
    Read { rel: String, offset: u64, len: u64, reply: mpsc::Sender<Result<Vec<u8>, String>>, given_up: Arc<AtomicBool> },
    /// the thumbnail and the start of the file (it says how the camera was held)
    Thumbnail { rel: String, reply: mpsc::Sender<Result<(Vec<u8>, Vec<u8>), String>>, given_up: Arc<AtomicBool> },
    Fetch { rel: String, pieces: mpsc::SyncSender<Piece>, given_up: Arc<AtomicBool> },
}

enum Piece {
    Data(Vec<u8>),
    End(Result<(), String>),
}

struct Entry {
    id: String,
    name: String,
    /// connected now
    found: Option<Found>,
    state: CamState,
    /// chosen as source: opened again when it comes back
    wanted: bool,
    catalog: Catalog,
    jobs: Option<mpsc::Sender<Job>>,
    /// counts the sessions: a thread whose number is no longer current ends
    session: u64,
}

impl Entry {
    /// End the session (its thread notices) and forget its list.
    fn end_session(&mut self) {
        self.session += 1;
        self.jobs = None;
        self.catalog = Catalog::default();
    }
}

/// The files of a camera under their paths, with what its session needs to read them.
#[derive(Default)]
struct Catalog {
    files: Vec<SourceFile>,
    handles: HashMap<String, String>,
}

impl Catalog {
    /// Take in files of the camera. Two files can come under the same path (a second card): the later one gets its own
    /// folder in front, as with `camera_mac`.
    fn add(&mut self, files: Vec<crate::camera_backend::Listed>) {
        for l in files {
            let mut f = l.file;
            f.rel = clean_rel(&f.rel);
            if crate::format_from_extension(&f.rel).is_none() {
                continue;
            }
            let base = f.rel.clone();
            let mut n = 2;
            while self.handles.contains_key(&f.rel) {
                f.rel = format!("{n}/{base}");
                n += 1;
            }
            self.handles.insert(f.rel.clone(), l.handle);
            self.files.push(f);
        }
    }
}

/// A path from the camera with names every system accepts: they end up in the target folder.
fn clean_rel(rel: &str) -> String {
    let name = |s: &str| -> String {
        let t: String = s.chars().map(|c| if c.is_control() || "\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
        if t == "." || t == ".." {
            "_".into()
        } else {
            t
        }
    };
    rel.split('/').filter(|s| !s.is_empty()).map(name).collect::<Vec<_>>().join("/")
}

struct Shared {
    backend: Arc<dyn Backend>,
    entries: Mutex<Vec<Entry>>,
    missing: Mutex<Option<String>>,
    /// the window is closed: all threads end
    closed: AtomicBool,
    /// wakes the search before its time
    wake: (Mutex<bool>, Condvar),
    repaint: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn with<R>(&self, id: &str, f: impl FnOnce(&mut Entry) -> R) -> Option<R> {
        lock(&self.entries).iter_mut().find(|e| e.id == id).map(f)
    }

    /// Run `f` on the camera if `session` is still its current one.
    fn during<R>(&self, id: &str, session: u64, f: impl FnOnce(&mut Entry) -> R) -> Option<R> {
        if self.closed.load(Ordering::SeqCst) {
            return None;
        }
        self.with(id, |e| (e.session == session).then(|| f(e))).flatten()
    }

    fn set_state(&self, id: &str, session: u64, state: CamState) {
        let changed = self.during(id, session, |e| std::mem::replace(&mut e.state, state.clone()) != state);
        if changed == Some(true) {
            log(&format!("{id}: {state:?}"));
            (self.repaint)();
        }
    }

    fn wake_search(&self) {
        *lock(&self.wake.0) = true;
        self.wake.1.notify_all();
    }

    /// Compare the cameras found with the known ones.
    fn merge(self: &Arc<Self>, found: Vec<Found>) {
        let mut start = Vec::new();
        {
            let mut v = lock(&self.entries);
            for f in &found {
                match v.iter_mut().find(|e| e.id == f.id) {
                    Some(e) if e.found.as_ref() == Some(f) => {}
                    // new at this port (also unplugged and back between two looks)
                    Some(e) => {
                        e.end_session();
                        e.name = f.name.clone();
                        e.found = Some(f.clone());
                        e.state = CamState::Found;
                        if e.wanted {
                            start.push(e.id.clone());
                        }
                    }
                    None => v.push(Entry { id: f.id.clone(), name: f.name.clone(), found: Some(f.clone()), state: CamState::Found, wanted: false, catalog: Catalog::default(), jobs: None, session: 0 }),
                }
            }
            for e in v.iter_mut().filter(|e| e.found.is_some() && !found.iter().any(|f| f.id == e.id)) {
                log(&format!("{}: gone", e.id));
                e.end_session();
                e.found = None;
                e.state = CamState::Gone;
            }
            // a camera nobody chose simply disappears
            v.retain(|e| e.wanted || e.found.is_some());
        }
        for id in start {
            self.start_session(&id);
        }
    }

    /// Start the thread of a chosen, connected camera that has none.
    fn start_session(self: &Arc<Self>, id: &str) {
        let begun = self.with(id, |e| {
            e.wanted = true;
            let found = e.found.clone()?;
            if e.jobs.is_some() {
                return None;
            }
            let (tx, rx) = mpsc::channel();
            e.jobs = Some(tx);
            e.state = CamState::Opening;
            Some((found, rx, e.session))
        });
        let Some((found, rx, session)) = begun.flatten() else { return };
        let shared = self.clone();
        let spawned = sysdirs::thread::Builder::new().name("camera-session".into()).spawn(move || {
            crate::preview::low_priority_thread();
            serve(&shared, &found, session, &rx);
        });
        if let Err(e) = spawned {
            self.with(id, |x| {
                x.jobs = None;
                x.state = CamState::Failed(e.to_string());
            });
        }
        (self.repaint)();
    }
}

/// One session at a time per camera in the whole program: a new one waits until the thread before it has let go.
fn turn_of(id: &str) -> Arc<Mutex<()>> {
    static TURNS: Mutex<Vec<(String, Arc<Mutex<()>>)>> = Mutex::new(Vec::new());
    let mut g = lock(&TURNS);
    if let Some((_, t)) = g.iter().find(|(k, _)| k == id) {
        return t.clone();
    }
    let t: Arc<Mutex<()>> = Arc::default();
    g.push((id.to_string(), t.clone()));
    t
}

fn state_of(p: &Problem) -> CamState {
    match p {
        Problem::Busy => CamState::Busy,
        Problem::Denied => CamState::Denied,
        Problem::Restricted => CamState::Restricted,
        Problem::Gone => CamState::Gone,
        Problem::Missing(m) => CamState::Failed(m.clone()),
        Problem::Stopped => CamState::Failed("Verbindung zur Kamera unterbrochen".into()),
        Problem::Request(m) | Problem::Other(m) => CamState::Failed(m.clone()),
    }
}

fn message(p: &Problem) -> String {
    match p {
        Problem::Gone | Problem::Stopped => "Verbindung zur Kamera unterbrochen".into(),
        Problem::Busy => "Kamera von einem anderen Programm belegt".into(),
        Problem::Denied | Problem::Restricted => "Kamera verweigert den Zugriff".into(),
        Problem::Missing(m) | Problem::Request(m) | Problem::Other(m) => m.clone(),
    }
}

/// The thread of one camera: open it (again and again until it works), read its list, answer requests.
fn serve(shared: &Arc<Shared>, found: &Found, session: u64, jobs: &mpsc::Receiver<Job>) {
    let id = found.id.as_str();
    let turn = turn_of(id);
    let _turn = lock(&turn);
    let current = || shared.during(id, session, |_| ()).is_some();
    let mut empty_tries = 0;
    while current() {
        let mut open = match begin(shared, found, session) {
            Ok(s) => s,
            Err(p) => {
                log(&format!("{id}: {p:?}"));
                shared.set_state(id, session, state_of(&p));
                if p == Problem::Gone {
                    shared.wake_search();
                }
                pause(&current);
                continue;
            }
        };
        let empty = shared.during(id, session, |e| e.catalog.files.is_empty()).unwrap_or(true);
        if empty {
            let storages = open.storages();
            log(&format!("{id}: no photos, storages {storages:?}"));
            let state = match storages {
                Some(s) if s.is_empty() => CamState::Locked,
                Some(s) if !s.iter().any(Storage::holds_photos) => CamState::InfoOnly(s.iter().map(|s| if s.description.is_empty() { format!("{:08x}", s.id) } else { s.description.clone() }).collect::<Vec<_>>().join(", ")),
                _ => CamState::Ready(0),
            };
            // a locked camera is asked until it opens up, an empty one only for a while
            let again = state == CamState::Locked || empty_tries < EMPTY_TRIES;
            shared.set_state(id, session, state);
            if again {
                empty_tries += 1;
                drop(open);
                pause(&current);
                continue;
            }
        }
        if answer(shared, found, session, &mut *open, jobs) {
            return;
        }
        // the session broke while the camera is still there: open it again, the list stays
    }
}

/// Wait before the next try, in small steps so that a closed window does not keep the thread.
fn pause(current: &dyn Fn() -> bool) {
    let t = Instant::now();
    while t.elapsed() < RETRY && current() {
        sysdirs::thread::sleep(Duration::from_millis(100));
    }
}

/// Open the camera and read its list. After a broken session the old list stays in view until the new one is
/// complete (the handles of a file may differ in every session).
fn begin(shared: &Shared, found: &Found, session: u64) -> Result<Box<dyn Session>, Problem> {
    let id = found.id.as_str();
    let mut open = shared.backend.open(found)?;
    let quiet = shared.during(id, session, |e| {
        let quiet = matches!(e.state, CamState::Ready(n) if n > 0);
        if !quiet {
            e.catalog = Catalog::default();
            // an empty camera asked again keeps saying so
            if !matches!(e.state, CamState::Ready(0) | CamState::Locked | CamState::InfoOnly(_)) {
                e.state = CamState::Catalog(0);
            }
        }
        quiet
    });
    let quiet = quiet.ok_or(Problem::Stopped)?;
    let mut fresh = Catalog::default();
    let mut painted = Instant::now();
    let r = open.list(&mut |files, percent| {
        let go_on = shared.during(id, session, |e| {
            if quiet {
                fresh.add(files);
                return;
            }
            e.catalog.add(files);
            if !e.catalog.files.is_empty() {
                e.state = CamState::Catalog(percent.min(99));
            }
        });
        if painted.elapsed() > Duration::from_millis(100) {
            painted = Instant::now();
            (shared.repaint)();
        }
        go_on.is_some()
    });
    let n = shared.during(id, session, |e| {
        // half a list must not pass for the whole one
        if quiet || r.is_err() {
            e.catalog = fresh;
        }
        e.catalog.files.len()
    });
    r?;
    let n = n.ok_or(Problem::Stopped)?;
    if n > 0 {
        shared.set_state(id, session, CamState::Ready(n));
    }
    Ok(open)
}

/// Answer requests until the session is over (`true`) or has to be opened again (`false`).
fn answer(shared: &Shared, found: &Found, session: u64, open: &mut dyn Session, jobs: &mpsc::Receiver<Job>) -> bool {
    let id = found.id.as_str();
    loop {
        let job = match jobs.recv_timeout(Duration::from_millis(500)) {
            Ok(j) => j,
            Err(mpsc::RecvTimeoutError::Timeout) if shared.during(id, session, |_| ()).is_some() => continue,
            Err(_) => return true,
        };
        if shared.during(id, session, |_| ()).is_none() {
            return true;
        }
        // after an error, before the asker hears of it: is the camera still there?
        let after = |p: &Problem| -> After {
            match p {
                Problem::Stopped | Problem::Request(_) => return After::GoOn,
                Problem::Gone => {}
                _ => {
                    sysdirs::thread::sleep(SETTLE);
                    if !matches!(shared.backend.detect(), Ok(v) if !v.contains(found)) {
                        return After::Reopen;
                    }
                }
            }
            shared.during(id, session, |e| {
                e.end_session();
                e.found = None;
                e.state = CamState::Gone;
            });
            shared.wake_search();
            (shared.repaint)();
            After::End
        };
        // the handle of this session (the request may be older than it)
        let handle = |rel: &str| shared.during(id, session, |e| e.catalog.handles.get(rel).cloned()).flatten().ok_or_else(|| Problem::Request(format!("{rel}: nicht mehr auf der Kamera")));
        let size = |rel: &str| shared.during(id, session, |e| e.catalog.files.iter().find(|f| f.rel == rel).map(|f| f.size)).flatten().unwrap_or(0);
        let r = match job {
            Job::Read { given_up, .. } | Job::Thumbnail { given_up, .. } | Job::Fetch { given_up, .. } if given_up.load(Ordering::SeqCst) => continue,
            Job::Read { rel, offset, len, reply, .. } => finish(handle(&rel).and_then(|h| open.read(&h, offset, len)), &after, |r| {
                let _ = reply.send(r);
            }),
            Job::Thumbnail { rel, reply, .. } => finish(handle(&rel).and_then(|h| with_head(open, &h, size(&rel))), &|p| match after(p) {
                // many RAW files have none, and cameras say so in many ways: no reason to list everything again
                After::Reopen => After::GoOn,
                a => a,
            }, |r| {
                let _ = reply.send(r);
            }),
            Job::Fetch { rel, pieces, given_up } => {
                let r = handle(&rel).and_then(|h| open.fetch(&h, &mut |b| !given_up.load(Ordering::SeqCst) && shared.during(id, session, |_| ()).is_some() && pieces.send(Piece::Data(b.to_vec())).is_ok()));
                finish(r, &after, |r| {
                    let _ = pieces.send(Piece::End(r));
                })
            }
        };
        match r {
            After::GoOn => {}
            After::Reopen => return false,
            After::End => return true,
        }
    }
}

fn with_head(open: &mut dyn Session, handle: &str, size: u64) -> Result<(Vec<u8>, Vec<u8>), Problem> {
    let jpeg = open.thumbnail(handle)?;
    let head = if open.quick_parts() { open.read(handle, 0, size.min(65536)).unwrap_or_default() } else { Vec::new() };
    Ok((jpeg, head))
}

/// How the thread of a camera goes on after a request.
enum After {
    GoOn,
    Reopen,
    End,
}

/// Judge an error first, then hand the result over: an import that hears of the error asks right away whether the
/// camera is still connected.
fn finish<T>(r: Result<T, Problem>, after: &dyn Fn(&Problem) -> After, send: impl FnOnce(Result<T, String>)) -> After {
    let next = match &r {
        Ok(_) => After::GoOn,
        Err(p) => {
            log(&format!("request failed: {p:?}"));
            after(p)
        }
    };
    send(r.map_err(|p| message(&p)));
    next
}

/// The search for cameras and the chosen ones, while the import window exists.
pub struct Browser {
    shared: Arc<Shared>,
}

impl Browser {
    /// Start the search with what this system offers (`None`: nothing).
    pub fn start(repaint: Box<dyn Fn() + Send + Sync>) -> Option<Browser> {
        #[cfg(windows)]
        let backend: Option<Arc<dyn Backend>> = Some(Arc::new(crate::camera_wpd::Wpd));
        #[cfg(target_os = "linux")]
        let backend: Option<Arc<dyn Backend>> = Some(Arc::new(crate::camera_gphoto::Gphoto::default()));
        #[cfg(not(any(windows, target_os = "linux")))]
        let backend: Option<Arc<dyn Backend>> = None;
        Browser::with_backend(backend?, repaint)
    }

    /// Start the search over `backend` (tests: a simulated camera).
    pub fn with_backend(backend: Arc<dyn Backend>, repaint: Box<dyn Fn() + Send + Sync>) -> Option<Browser> {
        let shared = Arc::new(Shared { backend, entries: Mutex::default(), missing: Mutex::default(), closed: AtomicBool::new(false), wake: Default::default(), repaint });
        let s = shared.clone();
        sysdirs::thread::Builder::new()
            .name("camera-search".into())
            .spawn(move || {
                crate::preview::low_priority_thread();
                search(&s);
            })
            .ok()?;
        Some(Browser { shared })
    }

    /// Nothing to do per frame (the threads work by themselves); see `camera_mac::Browser::tick`.
    pub fn tick(&self) {}

    /// The system library without which no camera can be read, if it is missing.
    pub fn missing(&self) -> Option<String> {
        lock(&self.shared.missing).clone()
    }

    /// The cameras with their states.
    pub fn rows(&self) -> Vec<Row> {
        lock(&self.shared.entries).iter().map(|e| Row { id: e.id.clone(), name: e.name.clone(), state: e.state.clone() }).collect()
    }

    /// Choose camera `id`: it is opened, now or when it appears.
    pub fn open(&self, id: &str) -> Arc<dyn Source> {
        let id = isrc::device_key(id);
        {
            let mut v = lock(&self.shared.entries);
            if !v.iter().any(|e| e.id == id) {
                v.push(Entry { id: id.clone(), name: "Kamera".into(), found: None, state: CamState::Gone, wanted: true, catalog: Catalog::default(), jobs: None, session: 0 });
            }
        }
        self.shared.start_session(&id);
        let name = self.shared.with(&id, |e| e.name.clone()).unwrap_or_default();
        let s: Arc<dyn Source> = Arc::new(CameraSource { id, name, shared: self.shared.clone() });
        isrc::register(s.clone());
        s
    }

    /// Read camera `id` again: a new session with a new list.
    pub fn reload(&self, id: &str) {
        let id = isrc::device_key(id);
        self.shared.with(&id, |e| e.end_session());
        self.shared.start_session(&id);
        self.shared.wake_search();
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.wake_search();
        for e in std::mem::take(&mut *lock(&self.shared.entries)) {
            isrc::unregister(&e.id);
        }
    }
}

fn search(shared: &Arc<Shared>) {
    while !shared.closed.load(Ordering::SeqCst) {
        let r = shared.backend.detect();
        if shared.closed.load(Ordering::SeqCst) {
            return;
        }
        let missing = match &r {
            Err(Problem::Missing(m)) => Some(m.clone()),
            _ => None,
        };
        let changed = std::mem::replace(&mut *lock(&shared.missing), missing.clone()) != missing;
        let before = lock(&shared.entries).iter().map(|e| (e.id.clone(), e.state.clone())).collect::<Vec<_>>();
        match r {
            Ok(found) => shared.merge(found),
            // the list of cameras stays as it is until the system answers again
            Err(p) => {
                if changed || missing.is_none() {
                    log(&format!("search: {p:?}"));
                }
            }
        }
        let after = lock(&shared.entries).iter().map(|e| (e.id.clone(), e.state.clone())).collect::<Vec<_>>();
        if changed || before != after {
            (shared.repaint)();
        }
        let mut woken = lock(&shared.wake.0);
        if !*woken {
            woken = shared.wake.1.wait_timeout(woken, SEARCH).unwrap_or_else(|e| e.into_inner()).0;
        }
        *woken = false;
    }
}

/// A camera as import source.
struct CameraSource {
    id: String,
    name: String,
    shared: Arc<Shared>,
}

/// Tells the camera's thread that nobody waits for the answer any more.
struct GiveUp(Arc<AtomicBool>);

impl Drop for GiveUp {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl CameraSource {
    /// Send a request for the file `rel`; also while the list is still being read (then it is answered afterwards).
    fn send(&self, rel: &str, job: impl FnOnce(String, Arc<AtomicBool>) -> Job) -> Result<GiveUp, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let guard = GiveUp(stop.clone());
        let sent = self.shared.with(&self.id, |e| {
            let jobs = e.jobs.as_ref().filter(|_| matches!(e.state, CamState::Ready(_) | CamState::Catalog(_)))?;
            Some(jobs.send(job(rel.to_string(), stop)).map_err(|_| "Kamera nicht verbunden".to_string()))
        });
        sent.flatten().unwrap_or_else(|| Err("Kamera nicht verbunden".into()))?;
        Ok(guard)
    }

    /// Wait for the next message of the camera's thread, as long as the camera is there. The camera answers one
    /// request after the other: `limit` has to leave room for those before this one.
    fn wait<T>(&self, rx: &mpsc::Receiver<T>, limit: Duration) -> Result<T, String> {
        let t = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(v) => return Ok(v),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Verbindung zur Kamera unterbrochen".into()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !self.shared.with(&self.id, |e| matches!(e.state, CamState::Ready(_) | CamState::Catalog(_))).unwrap_or(false) {
                        return Err("Verbindung zur Kamera unterbrochen".into());
                    }
                    if t.elapsed() > limit {
                        return Err("Kamera antwortet nicht".into());
                    }
                }
            }
        }
    }
}

impl Source for CameraSource {
    fn id(&self) -> String {
        self.id.clone()
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    fn connected(&self) -> bool {
        self.shared.with(&self.id, |e| e.found.is_some() && matches!(e.state, CamState::Ready(_))).unwrap_or(false)
    }
    fn list(&self) -> Result<Vec<SourceFile>, String> {
        self.shared.with(&self.id, |e| matches!(e.state, CamState::Ready(_)).then(|| e.catalog.files.clone())).flatten().ok_or_else(|| "Kamera nicht bereit".to_string())
    }
    fn listed_so_far(&self) -> Option<Vec<SourceFile>> {
        self.shared.with(&self.id, |e| matches!(e.state, CamState::Opening | CamState::Catalog(_)).then(|| e.catalog.files.clone())).flatten()
    }
    fn read_range(&self, rel: &str, offset: u64, len: u64) -> Result<Vec<u8>, String> {
        let (reply, rx) = mpsc::channel();
        let _guard = self.send(rel, |rel, given_up| Job::Read { rel, offset, len, reply, given_up })?;
        // it may have to wait for a long download that was asked for before
        self.wait(&rx, 10 * ANSWER)?
    }
    fn download(&self, rel: &str, dir: &Path, name: &str, bytes: &mut dyn FnMut(u64)) -> Result<PathBuf, String> {
        let target = dir.join(name);
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        // few pieces under way: the camera waits for a slow target instead of filling the memory
        let (pieces, rx) = mpsc::sync_channel(4);
        let _guard = self.send(rel, |rel, given_up| Job::Fetch { rel, pieces, given_up })?;
        let mut n = 0u64;
        let mut limit = 10 * ANSWER;
        loop {
            match self.wait(&rx, limit)? {
                Piece::Data(b) => {
                    out.write_all(&b).map_err(|e| format!("{}: {e}", target.display()))?;
                    n += b.len() as u64;
                    bytes(n);
                    limit = ANSWER;
                }
                Piece::End(r) => {
                    r?;
                    break;
                }
            }
        }
        out.sync_all().map_err(|e| format!("{}: {e}", target.display()))?;
        Ok(target)
    }
    fn thumbnail(&self, rel: &str, _edge: u32) -> Option<image::RgbImage> {
        let (reply, rx) = mpsc::channel();
        let _guard = self.send(rel, |rel, given_up| Job::Thumbnail { rel, reply, given_up }).ok()?;
        let (jpeg, head) = self.wait(&rx, 10 * ANSWER).ok()?.ok()?;
        let img = image::load_from_memory(&jpeg).ok()?.to_rgb8();
        // thumbnails come as the sensor saw them; one that is upright already stays
        let turned = photo_meta::exif_header::orientation_of_head(&head).filter(|_| img.width() > img.height());
        Some(match turned {
            Some(6) => image::imageops::rotate90(&img),
            Some(8) => image::imageops::rotate270(&img),
            _ => img,
        })
    }
}

#[cfg(test)]
#[path = "camera_browser_tests.rs"]
mod tests;
