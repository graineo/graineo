//! The store with a stand-in for the network: what is computed when, and that everybody gets the same bits. No photo,
//! no model; the disk is the cache of the test program.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use super::*;

const ONE: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
/// 9 tiles
const SIZE: (usize, usize) = (1000, 910);

/// Computes a tile when a permit is there (or freely), counts the tiles.
struct Net {
    tiles: AtomicUsize,
    permits: AtomicUsize,
    free: AtomicBool,
    broken: AtomicBool,
}

struct Run(Arc<Net>);

impl TileEngine for Run {
    fn run_tile(&self, x: &[f32], _h: usize, _w: usize) -> Result<Vec<f32>, String> {
        while !self.0.free.load(SeqCst) && self.0.permits.fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_err() {
            std::thread::sleep(Duration::from_millis(2));
        }
        if self.0.broken.load(SeqCst) {
            return Err("damaged model".into());
        }
        self.0.tiles.fetch_add(1, SeqCst);
        Ok(x.iter().map(|v| -2.0 * v + 0.01).collect())
    }
}

impl Engine for Run {
    fn used(&self) -> &'static str {
        "processor"
    }
}

/// A photo: a file of its own in the test's folder.
struct Photo {
    key: Key,
    opened: AtomicUsize,
}

fn stage(seed: usize) -> Arc<Stage> {
    let (w, h) = SIZE;
    Arc::new(Stage::new((0..w * h).map(|i| [0.1 + ((i + seed) % 97) as f32 * 0.01, 0.3, 0.2 + (i % 31) as f32 * 0.01]).collect(), w, h, None))
}

impl Photo {
    fn new(name: &str) -> Arc<Photo> {
        std::env::set_var("GRAINEO_CACHE_MIN_FREE_GB", "0");
        let dir = sysdirs::temp_dir().join(format!("graineo-denoise-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, name).unwrap();
        let text = develop::diskcache::denoised_key(&path, "test\n").unwrap();
        Arc::new(Photo { key: Key { path, text: text.into() }, opened: AtomicUsize::new(0) })
    }

    fn input(&self) -> Input {
        Input { stage: stage(self.key.path.to_string_lossy().len()), to: ONE, from: ONE }
    }
}

impl Source for Photo {
    fn input(&self, _: &(dyn Fn() -> bool + Sync)) -> Result<Option<Input>, String> {
        self.opened.fetch_add(1, SeqCst);
        Ok(Some(Photo::input(self)))
    }
    fn valid(&self) -> bool {
        develop::diskcache::denoised_key(&self.key.path, "test\n").as_deref() == Some(&*self.key.text)
    }
    fn recall(&self) -> Option<Arc<Stage>> {
        let k = develop::diskcache::kept_image(&self.key.path, &self.key.text)?;
        Some(Arc::new(Stage::new(pixels(k.data), k.width, k.height, None)))
    }
    fn keep(&self, st: &Stage) -> bool {
        develop::diskcache::keep_image(&self.key.path, &self.key.text, "", st.w, st.h, st.px.as_flattened(), None).is_ok()
    }
}

struct Bench {
    store: Arc<Store>,
    net: Arc<Net>,
    gate: Arc<AtomicBool>,
}

/// The tiles of all stores are computed in the same two pools: a test holding its tiles back must not hold another one.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// (a test that failed leaves no tile waiting in the pool)
impl Drop for Bench {
    fn drop(&mut self) {
        self.net.free.store(true, SeqCst);
    }
}

fn bench() -> Bench {
    let net = Arc::new(Net { tiles: AtomicUsize::new(0), permits: AtomicUsize::new(0), free: AtomicBool::new(true), broken: AtomicBool::new(false) });
    let gate = Arc::new(AtomicBool::new(true));
    let (n, g) = (net.clone(), gate.clone());
    let store = Store::new(Around { engine: Box::new(move |_| Ok(Box::new(Run(n.clone())))), gate: Box::new(move |_| g.load(SeqCst)), report: Box::new(|_| {}) });
    Bench { store, net, gate }
}

impl Bench {
    fn ask(&self, p: &Arc<Photo>, rank: Rank) -> Result<Arc<Stage>, String> {
        self.store.obtain(&p.key, p.clone(), rank, &|| Ok(Photo::input(p)), &|| true)
    }

    /// The request of a view on its own thread; the flag ends it (the photo is left).
    fn view(&self, p: &Arc<Photo>, rank: Rank) -> (Arc<AtomicBool>, std::thread::JoinHandle<Result<Arc<Stage>, String>>) {
        let live = Arc::new(AtomicBool::new(true));
        let (s, p, l) = (self.store.clone(), p.clone(), live.clone());
        (live, std::thread::spawn(move || s.obtain(&p.key, p.clone(), rank, &|| Ok(Photo::input(&p)), &|| l.load(SeqCst))))
    }

    /// The request of `p` waits in the store.
    fn asked(&self, p: &Photo) {
        until("asked", || self.store.status_for(&p.key.path).is_some());
    }

    /// `n` tiles were computed in all, those of `p` before the last one are in its image.
    fn computed(&self, p: &Photo, n: usize) {
        until("tiles", || self.net.tiles.load(SeqCst) == n && self.store.status_for(&p.key.path).is_some_and(|s| s.done > 0));
    }

    fn step(&self, n: usize) {
        self.net.free.store(false, SeqCst);
        self.net.permits.fetch_add(n, SeqCst);
    }
}

fn until(what: &str, f: impl Fn() -> bool) {
    let t = std::time::Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn same(a: &Stage, b: &Stage) -> bool {
    a.px.len() == b.px.len() && a.px.iter().zip(&b.px).all(|(x, y)| x.map(f32::to_bits) == y.map(f32::to_bits))
}

/// The image of the photo computed in one pass (another store, nothing on disk).
fn in_one_pass(p: &Photo) -> Stage {
    let i = Photo::input(p);
    let b = bench();
    let px = raw::ai_denoise::denoise(&Run(b.net.clone()), &i.stage.px, i.stage.w, i.stage.h, &ONE, &ONE, &|_, _| {}, &|| true).unwrap().unwrap();
    Stage::new(px, i.stage.w, i.stage.h, None)
}

/// View, stored preview and export together: one run of the network; after a restart (another store) none.
#[test]
fn everybody_shares_one_computation() {
    let _alone = alone();
    let (b, p) = (bench(), Photo::new("shared.raw"));
    let asked: Vec<_> = [Rank::Screen, Rank::Output, Rank::Output].map(|r| b.view(&p, r)).into_iter().collect();
    let all: Vec<_> = asked.into_iter().map(|(_, t)| t.join().unwrap().unwrap()).collect();
    assert!(all.iter().all(|s| Arc::ptr_eq(s, &all[0])));
    assert_eq!((b.store.runs(), b.net.tiles.load(SeqCst)), ((1, 1), 9));
    assert!(Arc::ptr_eq(&b.ask(&p, Rank::Output).unwrap(), &all[0]));
    until("on disk", || develop::diskcache::has_image(&p.key.path, &p.key.text));
    let later = bench();
    let again = later.ask(&p, Rank::Output).unwrap();
    assert!(same(&again, &all[0]) && same(&again, &in_one_pass(&p)));
    assert_eq!(later.net.tiles.load(SeqCst), 0);
    // the file changed: another image
    std::fs::write(&p.key.path, "another content").unwrap();
    assert!(!p.valid());
    let changed = develop::diskcache::denoised_key(&p.key.path, "test\n").unwrap();
    assert!(develop::diskcache::kept_image(&p.key.path, &changed).is_none());
}

/// GitHub #70: photo 1 half done, photo 2 opened, back to photo 1. Nothing begins anew, both are completed.
#[test]
fn switching_between_two_photos_loses_nothing() {
    let _alone = alone();
    let (b, p1, p2) = (bench(), Photo::new("one.raw"), Photo::new("two.raw"));
    b.step(3);
    let (live1, t1) = b.view(&p1, Rank::Screen);
    b.computed(&p1, 3);
    // the user goes to photo 2 (as `Caches::release` does it)
    b.store.leave(&p1.key.path);
    live1.store(false, SeqCst);
    assert_eq!(t1.join().unwrap().err().as_deref(), Some(CANCELLED));
    let (_live2, t2) = b.view(&p2, Rank::Screen);
    b.asked(&p2);
    b.step(1); // the tile of photo 1, if one was running (else it stopped after three)
    until("photo 2 computes", || b.store.status_for(&p2.key.path).is_some_and(|s| s.running));
    assert_eq!(b.store.left(), 1);
    b.step(2);
    until("two tiles of photo 2", || b.net.tiles.load(SeqCst) == 6);
    // and back: the progress goes on, it does not start at 0
    let (_live1, t1) = b.view(&p1, Rank::Screen);
    b.asked(&p1);
    b.step(1);
    until("photo 1 goes on", || b.store.status_for(&p1.key.path).is_some_and(|s| s.running && s.done >= 3));
    b.net.free.store(true, SeqCst);
    let (one, two) = (t1.join().unwrap().unwrap(), t2.join().unwrap().unwrap());
    assert!(same(&one, &in_one_pass(&p1)) && same(&two, &in_one_pass(&p2)));
    assert_eq!((b.net.tiles.load(SeqCst), b.store.runs()), (18, (2, 2)), "no tile twice");
}

/// A photo that was left is computed to the end when the gate is open, with nobody waiting; one hardly looked at is not.
#[test]
fn photos_left_are_completed_quietly() {
    let _alone = alone();
    let (b, p, brief) = (bench(), Photo::new("left.raw"), Photo::new("brief.raw"));
    b.gate.store(false, SeqCst);
    b.step(2);
    let (live, t) = b.view(&p, Rank::Screen);
    b.computed(&p, 2);
    b.store.leave(&p.key.path);
    live.store(false, SeqCst);
    b.net.free.store(true, SeqCst);
    let _ = t.join();
    until("set aside", || b.store.status(None).is_none());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((b.net.tiles.load(SeqCst), b.store.left()), (3, 1), "the gate is closed");
    b.gate.store(true, SeqCst);
    until("completed", || b.store.left() == 0 && develop::diskcache::has_image(&p.key.path, &p.key.text));
    assert_eq!((b.net.tiles.load(SeqCst), p.opened.load(SeqCst)), (9, 1));
    assert!(same(&p.recall().unwrap(), &in_one_pass(&p)));
    assert!(!develop::diskcache::has_image(&p.key.path, &part_text(&p.key)), "the part is gone");
    // paged past before the first tile was done: nothing is left behind
    b.step(0);
    let (live, t) = b.view(&brief, Rank::Screen);
    until("asked", || b.store.status_for(&brief.key.path).is_some());
    b.store.leave(&brief.key.path);
    live.store(false, SeqCst);
    let _ = t.join();
    assert_eq!(b.store.left(), 0);
    b.net.free.store(true, SeqCst);
}

/// Four photos left: the three newest go on, the oldest keeps its part and goes on from there when opened again.
#[test]
fn only_the_newest_photos_left_go_on() {
    let _alone = alone();
    let b = bench();
    b.gate.store(false, SeqCst);
    let photos: Vec<_> = (0..4).map(|i| Photo::new(&format!("many-{i}.raw"))).collect();
    for (i, p) in photos.iter().enumerate() {
        let before = b.net.tiles.load(SeqCst);
        b.step(2);
        let (live, t) = b.view(p, Rank::Screen);
        b.computed(p, before + 2);
        b.store.leave(&p.key.path);
        live.store(false, SeqCst);
        b.step(1);
        let _ = t.join();
        until("set aside", || develop::diskcache::has_image(&p.key.path, &part_text(&p.key)));
        assert_eq!(b.store.left(), (i + 1).min(LEFT));
    }
    b.net.free.store(true, SeqCst);
    b.gate.store(true, SeqCst);
    until("three completed", || b.store.left() == 0 && photos[1..].iter().all(|p| develop::diskcache::has_image(&p.key.path, &p.key.text)));
    assert_eq!(b.net.tiles.load(SeqCst), 3 * 9 + 3);
    assert!(same(&b.ask(&photos[0], Rank::Screen).unwrap(), &in_one_pass(&photos[0])));
    assert_eq!(b.net.tiles.load(SeqCst), 4 * 9);
    // given up in the activity list
    let p = Photo::new("given-up.raw");
    b.gate.store(false, SeqCst);
    b.step(2);
    let before = b.net.tiles.load(SeqCst);
    let (live, t) = b.view(&p, Rank::Screen);
    b.computed(&p, before + 2);
    b.store.leave(&p.key.path);
    live.store(false, SeqCst);
    let _ = t.join();
    b.store.cancel_left();
    assert_eq!(b.store.left(), 0);
    b.net.free.store(true, SeqCst);
}

/// An output goes before a photo that was left, the photo on screen before an output.
#[test]
fn the_photo_on_screen_goes_first() {
    let _alone = alone();
    let (b, out, seen) = (bench(), Photo::new("export.raw"), Photo::new("seen.raw"));
    b.step(2);
    let (_l, t_out) = b.view(&out, Rank::Output);
    until("the export computes", || b.net.tiles.load(SeqCst) == 2);
    let (_l2, t_seen) = b.view(&seen, Rank::Screen);
    until("asked", || b.store.status_for(&seen.key.path).is_some());
    b.step(1 + 9);
    let seen_st = t_seen.join().unwrap().unwrap();
    assert!(!t_out.is_finished());
    b.net.free.store(true, SeqCst);
    assert!(same(&t_out.join().unwrap().unwrap(), &in_one_pass(&out)) && same(&seen_st, &in_one_pass(&seen)));
    assert_eq!((b.net.tiles.load(SeqCst), out.opened.load(SeqCst)), (18, 0));
}

/// A failing network is an error for whoever waits, never an image; switching the stage off forgets it.
#[test]
fn a_failure_is_reported() {
    let _alone = alone();
    let (b, p) = (bench(), Photo::new("broken.raw"));
    b.net.broken.store(true, SeqCst);
    assert_eq!(b.ask(&p, Rank::Output).err().as_deref(), Some(Fault::Other.text()));
    assert_eq!(b.store.error_for(&p.key.path), Some(Fault::Other));
    assert!(b.store.finished().is_some_and(|f| !f.complete));
    b.net.broken.store(false, SeqCst);
    b.store.withdraw(&p.key.path);
    assert!(b.store.error_for(&p.key.path).is_none());
    assert!(b.ask(&p, Rank::Output).is_ok());
}

/// Switched off while it computes: it ends and does not go on by itself; on again: it goes on where it was. A file that
/// is gone is dropped.
#[test]
fn switching_off_ends_it() {
    let _alone = alone();
    let (b, p) = (bench(), Photo::new("off.raw"));
    b.step(2);
    let (live, t) = b.view(&p, Rank::Screen);
    b.computed(&p, 2);
    live.store(false, SeqCst);
    b.store.withdraw(&p.key.path);
    let _ = t.join();
    b.step(1);
    until("set aside", || develop::diskcache::has_image(&p.key.path, &part_text(&p.key)));
    b.store.leave(&p.key.path);
    assert_eq!(b.store.left(), 0);
    b.net.free.store(true, SeqCst);
    assert!(same(&b.ask(&p, Rank::Screen).unwrap(), &in_one_pass(&p)));
    assert_eq!(b.net.tiles.load(SeqCst), 9);
    let gone = Photo::new("gone.raw");
    b.gate.store(false, SeqCst);
    b.step(2);
    let (live, t) = b.view(&gone, Rank::Screen);
    b.computed(&gone, 11);
    b.store.leave(&gone.key.path);
    live.store(false, SeqCst);
    let _ = t.join();
    std::fs::remove_file(&gone.key.path).unwrap();
    b.net.free.store(true, SeqCst);
    b.gate.store(true, SeqCst);
    until("dropped", || b.store.left() == 0);
    assert_eq!(gone.opened.load(SeqCst), 0);
}

/// Whoever waits may ask the store in its `keep_going` (that is the caller's code, never run under the lock).
#[test]
fn the_waiting_caller_may_ask_the_store() {
    let _alone = alone();
    let (b, p) = (bench(), Photo::new("asks.raw"));
    b.step(0);
    let (store, q) = (b.store.clone(), p.clone());
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = store.obtain(&q.key, q.clone(), Rank::Output, &|| Ok(Photo::input(&q)), &|| store.runs().0 < 1);
        done.send(r.err()).unwrap();
    });
    assert_eq!(ended.recv_timeout(Duration::from_secs(20)).expect("the store waits for itself").as_deref(), Some(CANCELLED));
}
