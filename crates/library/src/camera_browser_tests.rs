//! The shared camera layer with a simulated camera: many files, the same names in several folders, pulling the cable,
//! giving up, slow reading, a camera held by another program.

use super::*;
use crate::camera_backend::{Listed, OnData, OnListed};
use crate::card_import::{self as ci, Mode, Options};
use crate::db::Db;
use std::sync::atomic::{AtomicU64, AtomicUsize};

/// A camera in memory whose behaviour the test sets.
#[derive(Default)]
struct Sim {
    plugged: AtomicBool,
    port: AtomicUsize,
    files: Mutex<Vec<(String, Vec<u8>)>>,
    /// answer of `open` instead of a session
    refuse: Mutex<Option<Problem>>,
    missing: AtomicBool,
    storages: Mutex<Option<Vec<Storage>>>,
    /// pause per piece of a download, in ms
    slow: AtomicU64,
    /// pull the cable after this many bytes of the next download
    pull_after: AtomicUsize,
    /// the next download breaks the session, the camera stays
    break_next: AtomicBool,
    opened: AtomicUsize,
    open_now: AtomicUsize,
    /// bytes handed out by downloads
    sent: AtomicUsize,
}

struct SimBackend(Arc<Sim>);
struct SimSession(Arc<Sim>, usize);

impl Sim {
    fn new(files: Vec<(String, Vec<u8>)>) -> Arc<Sim> {
        let s = Sim { files: Mutex::new(files), ..Default::default() };
        s.plugged.store(true, Ordering::SeqCst);
        s.pull_after.store(usize::MAX, Ordering::SeqCst);
        Arc::new(s)
    }
    fn plug(&self, on: bool) {
        if on {
            self.port.fetch_add(1, Ordering::SeqCst);
        }
        self.plugged.store(on, Ordering::SeqCst);
    }
    fn browser(self: &Arc<Sim>) -> Browser {
        Browser::with_backend(Arc::new(SimBackend(self.clone())), Box::new(|| {})).unwrap()
    }
}

impl Backend for SimBackend {
    fn detect(&self) -> Result<Vec<Found>, Problem> {
        if self.0.missing.load(Ordering::SeqCst) {
            return Err(Problem::Missing("libsim".into()));
        }
        Ok(self.0.plugged.load(Ordering::SeqCst).then(|| Found { id: "sim-1".into(), name: "Sim One".into(), port: self.0.port.load(Ordering::SeqCst).to_string() }).into_iter().collect())
    }
    fn open(&self, _: &Found) -> Result<Box<dyn Session>, Problem> {
        if !self.0.plugged.load(Ordering::SeqCst) {
            return Err(Problem::Gone);
        }
        if let Some(p) = lock(&self.0.refuse).clone() {
            return Err(p);
        }
        assert_eq!(self.0.open_now.fetch_add(1, Ordering::SeqCst), 0, "two sessions at the same time");
        Ok(Box::new(SimSession(self.0.clone(), self.0.opened.fetch_add(1, Ordering::SeqCst))))
    }
}

impl Drop for SimSession {
    fn drop(&mut self) {
        self.0.open_now.fetch_sub(1, Ordering::SeqCst);
    }
}

impl SimSession {
    /// Handles hold only for their session.
    fn data(&self, handle: &str) -> Result<Vec<u8>, Problem> {
        if !self.0.plugged.load(Ordering::SeqCst) {
            return Err(Problem::Other("input/output error".into()));
        }
        let (s, i) = handle.split_once(':').unwrap();
        assert_eq!(s, self.1.to_string(), "handle of an older session");
        Ok(lock(&self.0.files)[i.parse::<usize>().unwrap()].1.clone())
    }
}

impl Session for SimSession {
    fn list(&mut self, on: OnListed) -> Result<(), Problem> {
        let files: Vec<(String, u64)> = lock(&self.0.files).iter().map(|(r, d)| (r.clone(), d.len() as u64)).collect();
        for (i, (rel, size)) in files.iter().enumerate() {
            let file = SourceFile { rel: rel.clone(), size: *size, created: Some("2026-12-01T10:00:00".into()) };
            if !on(vec![Listed { file, handle: format!("{}:{i}", self.1) }], (i * 100 / files.len()) as u32) {
                return Err(Problem::Stopped);
            }
        }
        Ok(())
    }
    fn storages(&mut self) -> Option<Vec<Storage>> {
        lock(&self.0.storages).clone()
    }
    fn read(&mut self, handle: &str, offset: u64, len: u64) -> Result<Vec<u8>, Problem> {
        let d = self.data(handle)?;
        let a = (offset as usize).min(d.len());
        Ok(d[a..(a + len as usize).min(d.len())].to_vec())
    }
    fn fetch(&mut self, handle: &str, on: OnData) -> Result<(), Problem> {
        let d = self.data(handle)?;
        if self.0.break_next.swap(false, Ordering::SeqCst) {
            return Err(Problem::Other("timeout".into()));
        }
        let mut n = 0;
        for piece in d.chunks(10_000) {
            sysdirs::thread::sleep(Duration::from_millis(self.0.slow.load(Ordering::SeqCst)));
            if n >= self.0.pull_after.load(Ordering::SeqCst) {
                self.0.pull_after.store(usize::MAX, Ordering::SeqCst);
                self.0.plug(false);
                return Err(Problem::Other("input/output error".into()));
            }
            self.0.sent.fetch_add(piece.len(), Ordering::SeqCst);
            if !on(piece) {
                return Err(Problem::Stopped);
            }
            n += piece.len();
        }
        Ok(())
    }
    fn thumbnail(&mut self, handle: &str) -> Result<Vec<u8>, Problem> {
        if handle.ends_with(":1") {
            return Err(Problem::Other("no thumbnail".into()));
        }
        let mut out = Vec::new();
        image::RgbImage::new(8, 6).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg).unwrap();
        Ok(out)
    }
}

fn content(seed: usize, len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 31) ^ (i >> 8) ^ (seed * 7)) as u8).collect()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("graineo-camera-browser-{name}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Wait until `f` holds (10 s at most).
fn until(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(10), "{what}");
        sysdirs::thread::sleep(Duration::from_millis(10));
    }
}

fn state(b: &Browser) -> Option<CamState> {
    b.rows().first().map(|r| r.state.clone())
}

fn opened(b: &Browser) -> Arc<dyn Source> {
    until("found", || !b.rows().is_empty());
    let s = b.open("sim-1");
    until("ready", || s.connected());
    s
}

/// No partial file and no download folder anywhere below `dir`.
fn no_remains(dir: &Path) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        assert!(!e.file_name().to_string_lossy().starts_with('.'), "{:?}", e.path());
        if e.path().is_dir() {
            no_remains(&e.path());
        }
    }
}

/// The registry of sources is one for the program and the simulated camera has one identifier: one test at a time.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    lock(&ONE)
}

#[test]
fn many_files_and_same_names_arrive_complete() {
    let _one = alone();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for folder in 0..30 {
        for i in 0..100 {
            files.push((format!("Card/DCIM/{:03}SIM/IMG_{i:04}.JPG", 100 + folder), content(folder * 100 + i, 300 + folder)));
        }
    }
    // the second card brings the very same paths, and a name no system would take
    files.push(("Card/DCIM/100SIM/IMG_0000.JPG".into(), content(9999, 5000)));
    files.push(("Card/../IM:G\\1.JPG".into(), content(5, 100)));
    files.push(("Card/README.TXT".into(), vec![1]));
    let sim = Sim::new(files);
    let b = sim.browser();
    let s = opened(&b);
    assert_eq!(state(&b), Some(CamState::Ready(3002)));
    assert_eq!(s.name(), "Sim One");
    let list = isrc::list(&*s).unwrap();
    assert_eq!(list.len(), 3002);
    let rels: Vec<String> = s.list().unwrap().into_iter().map(|f| f.rel).collect();
    assert!(rels.contains(&"2/Card/DCIM/100SIM/IMG_0000.JPG".to_string()) && rels.contains(&"Card/_/IM_G_1.JPG".to_string()));

    // the same name from three folders into one target: three files with their own content
    let dir = tmp("names");
    let target = dir.join("Ziel");
    std::fs::create_dir_all(&target).unwrap();
    let pick: Vec<_> = list.iter().filter(|k| k.path.to_string_lossy().ends_with("IMG_0000.JPG")).take(3).cloned().collect();
    let opt = Options { mode: Mode::CopyFiles, target: Some(target.clone()), by_date: false, ..Options::default() };
    let db = dir.join("library.sqlite");
    let e = ci::run_import_from(&|| Db::open(&db).map_err(|e| e.to_string()), &*s, &pick, &opt, &AtomicBool::new(false), &|_| {});
    assert_eq!((e.copy_file.copied, e.copy_file.error.len()), (3, 0), "{e:?}");
    let mut got: Vec<Vec<u8>> = e.copy_file.target_files.iter().map(|p| std::fs::read(p).unwrap()).collect();
    got.dedup();
    assert_eq!(got.len(), 3);
    no_remains(&target);
    assert!(s.thumbnail(&rels[0], 512).is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pulled_in_the_middle_of_a_file_waits_and_goes_on() {
    let _one = alone();
    let sim = Sim::new((0..3).map(|i| (format!("DCIM/IMG_{i}.JPG"), content(i, 200_000))).collect());
    let b = sim.browser();
    let s = opened(&b);
    let list = isrc::list(&*s).unwrap();
    let dir = tmp("pulled");
    let target = dir.join("Ziel");
    std::fs::create_dir_all(&target).unwrap();
    sim.pull_after.store(50_000, Ordering::SeqCst);
    let waited = AtomicBool::new(false);
    let opt = Options { mode: Mode::CopyFiles, target: Some(target.clone()), by_date: false, ..Options::default() };
    let db = dir.join("library.sqlite");
    let back = sim.clone();
    let e = ci::run_import_from(&|| Db::open(&db).map_err(|e| e.to_string()), &*s, &list, &opt, &AtomicBool::new(false), &|st| {
        if st.waiting && !waited.swap(true, Ordering::SeqCst) {
            // nothing half is left while it waits
            no_remains(&target);
            assert_eq!(state(&b), Some(CamState::Gone));
            back.plug(true);
        }
    });
    assert!(waited.load(Ordering::SeqCst));
    assert_eq!((e.copy_file.copied, e.copy_file.error.len()), (3, 0), "{e:?}");
    assert_eq!(sim.opened.load(Ordering::SeqCst), 2);
    no_remains(&target);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_broken_session_is_opened_again() {
    let _one = alone();
    let sim = Sim::new(vec![("DCIM/A.JPG".into(), content(1, 30_000)), ("DCIM/B.JPG".into(), content(2, 30_000))]);
    let b = sim.browser();
    let s = opened(&b);
    let list = isrc::list(&*s).unwrap();
    let dir = tmp("broken");
    // a photo without a thumbnail is no broken session
    assert!(s.thumbnail("DCIM/B.JPG", 512).is_none() && s.thumbnail("DCIM/A.JPG", 512).is_some());
    assert_eq!(sim.opened.load(Ordering::SeqCst), 1);
    sim.break_next.store(true, Ordering::SeqCst);
    assert!(isrc::fetch_verified(&*s, &list[0], &dir, "A.JPG", &mut |_| {}).is_err());
    assert!(s.connected(), "the camera is still there");
    no_remains(&dir);
    // the next file goes through a new session (its handles are new)
    isrc::fetch_verified(&*s, &list[1], &dir, "B.JPG", &mut |_| {}).unwrap();
    isrc::fetch_verified(&*s, &list[0], &dir, "A.JPG", &mut |_| {}).unwrap();
    assert_eq!(sim.opened.load(Ordering::SeqCst), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn closing_the_window_stops_a_slow_download() {
    let _one = alone();
    let sim = Sim::new(vec![("DCIM/A.JPG".into(), content(1, 5_000_000))]);
    sim.slow.store(20, Ordering::SeqCst);
    let b = sim.browser();
    let s = opened(&b);
    let k = isrc::list(&*s).unwrap().remove(0);
    let dir = tmp("closed");
    let d2 = dir.clone();
    let h = std::thread::spawn(move || isrc::fetch_verified(&*s, &k, &d2, "A.JPG", &mut |_| {}));
    until("under way", || sim.sent.load(Ordering::SeqCst) > 20_000);
    // drawing never waits for the camera
    let t = Instant::now();
    let _ = (b.rows(), b.missing());
    b.tick();
    drop(b);
    assert!(t.elapsed() < Duration::from_millis(100), "{:?}", t.elapsed());
    assert!(h.join().unwrap().is_err());
    no_remains(&dir);
    until("session closed", || sim.open_now.load(Ordering::SeqCst) == 0);
    assert!(sim.sent.load(Ordering::SeqCst) < 1_000_000);
    // a new window gets the camera at once
    sim.slow.store(0, Ordering::SeqCst);
    let b = sim.browser();
    assert!(opened(&b).connected());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Cancelling an import while a camera reads slowly ends after the running file and leaves nothing half.
#[test]
fn cancelled_import_leaves_whole_files_only() {
    let _one = alone();
    let sim = Sim::new((0..20).map(|i| (format!("DCIM/IMG_{i:02}.JPG"), content(i, 100_000))).collect());
    sim.slow.store(3, Ordering::SeqCst);
    let b = sim.browser();
    let s = opened(&b);
    let list = isrc::list(&*s).unwrap();
    let dir = tmp("cancel");
    let target = dir.join("Ziel");
    std::fs::create_dir_all(&target).unwrap();
    let cancel = AtomicBool::new(false);
    let opt = Options { mode: Mode::CopyFiles, target: Some(target.clone()), by_date: false, ..Options::default() };
    let db = dir.join("library.sqlite");
    let e = ci::run_import_from(&|| Db::open(&db).map_err(|e| e.to_string()), &*s, &list, &opt, &cancel, &|st| {
        if st.file >= 2 {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(e.copy_file.copied >= 1 && e.copy_file.copied < 20, "{e:?}");
    no_remains(&target);
    for p in &e.copy_file.target_files {
        assert_eq!(std::fs::metadata(p).unwrap().len(), 100_000);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn states_tell_what_is_wrong_and_clear_by_themselves() {
    let _one = alone();
    let sim = Sim::new(vec![("DCIM/A.JPG".into(), content(1, 100))]);
    sim.missing.store(true, Ordering::SeqCst);
    let b = sim.browser();
    until("library missing", || b.missing().as_deref() == Some("libsim"));
    assert!(b.rows().is_empty());
    sim.missing.store(false, Ordering::SeqCst);
    until("installed meanwhile", || !b.rows().is_empty() && b.missing().is_none());
    assert_eq!(state(&b), Some(CamState::Found), "not opened before it is chosen");
    *lock(&sim.refuse) = Some(Problem::Busy);
    let s = b.open("sim-1");
    until("busy", || state(&b) == Some(CamState::Busy));
    assert!(!s.connected() && s.list().is_err());
    *lock(&sim.refuse) = Some(Problem::Denied);
    until("denied", || state(&b) == Some(CamState::Denied));
    *lock(&sim.refuse) = Some(Problem::Restricted);
    until("restricted", || state(&b) == Some(CamState::Restricted));
    *lock(&sim.refuse) = None;
    until("ready by itself", || s.connected());
    sim.plug(false);
    until("gone", || state(&b) == Some(CamState::Gone));
    sim.plug(true);
    until("back", || s.connected());
    b.reload("sim-1");
    until("read again", || s.connected());
}

#[test]
fn a_camera_without_photos_says_why() {
    let _one = alone();
    let sim = Sim::new(Vec::new());
    // no storage at all: a locked phone, a camera that only charges
    *lock(&sim.storages) = Some(Vec::new());
    let b = sim.browser();
    until("found", || !b.rows().is_empty());
    let s = b.open("sim-1");
    until("locked", || state(&b) == Some(CamState::Locked));
    *lock(&sim.storages) = Some(vec![Storage { id: 1, kind: 1, description: "INFO".into(), label: String::new(), capacity: 0, free: 0 }]);
    until("info only", || state(&b) == Some(CamState::InfoOnly("INFO".into())));
    *lock(&sim.storages) = None;
    until("empty", || state(&b) == Some(CamState::Ready(0)));
    lock(&sim.files).push(("DCIM/A.JPG".into(), content(1, 100)));
    until("card awake", || state(&b) == Some(CamState::Ready(1)));
    assert_eq!(s.list().unwrap().len(), 1);
}
