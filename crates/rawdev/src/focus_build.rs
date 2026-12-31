//! Watching a focus stack come together: while the first pass reads the frames, a quiet thread
//! merges their small pictures one by one ([`focus::growing`]) and keeps the stand in memory for whoever asks
//! ([`developed`]). It works only while somebody asks, never writes a file, and the stand goes with the computation: it
//! is a picture on the way, not a result. The pass itself hands over pictures it makes anyway and waits for nothing.

use crate::merged::MergedSource;
use focus::growing::{Arrival, Ground, Growing};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::Duration;
use sysdirs::clock::Instant;

/// Somebody who has not asked for this long does not watch any more.
const GONE: Duration = Duration::from_secs(2);

/// What is in the picture so far.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stand {
    /// the computation it belongs to; another one begins anew
    pub build: u64,
    /// the frames in it, in the order they came
    pub done: Vec<usize>,
    /// share of the picture each frame of the stack has so far
    pub share: Vec<f32>,
}

struct Now {
    id: u64,
    file: i64,
    stand: Stand,
    picture: Option<Arc<hdr::Merged>>,
    pattern: [[u8; 6]; 6],
}

static NOW: Mutex<Option<Now>> = Mutex::new(None);
/// The photo asked for last, and when. Beside [`NOW`]: the question comes before the first frame.
static ASKED: Mutex<Option<(i64, Instant)>> = Mutex::new(None);

fn now() -> MutexGuard<'static, Option<Now>> {
    NOW.lock().unwrap_or_else(|e| e.into_inner())
}

fn watched(file: i64) -> bool {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|(f, t)| f == file && t.elapsed() < GONE)
}

/// One computation that can be watched. Dropped, its stand is gone and its thread ends.
pub(crate) struct Build {
    id: u64,
    stop: Arc<AtomicBool>,
    to: Mutex<mpsc::Sender<(Ground, Arrival)>>,
}

impl Drop for Build {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        now().take_if(|n| n.id == self.id);
    }
}

impl Build {
    /// Ready to be watched from now on or later: nothing is computed before somebody asks. (`GRAINEO_STACK_BUILD=0`:
    /// never, for measuring.)
    pub fn start(src: &MergedSource, settings: &focus::Settings) -> Option<Build> {
        static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        if std::env::var("GRAINEO_STACK_BUILD").is_ok_and(|v| v == "0") {
            return None;
        }
        let (to, from) = mpsc::channel();
        let (id, stop) = (ID.fetch_add(1, Relaxed), Arc::new(AtomicBool::new(false)));
        let (file, n, out) = (src.file, src.sources.len(), settings.left_out.clone().unwrap_or_default());
        *now() = Some(Now { id, file, stand: Stand { build: id, ..Default::default() }, picture: None, pattern: [[1; 6]; 6] });
        let ended = stop.clone();
        sysdirs::thread::spawn(move || {
            let Some(pool) = quiet_pool() else { return };
            pool.install(move || grow(id, file, n, &out, &from, &ended));
        });
        Some(Build { id, stop, to: Mutex::new(to) })
    }

    /// The pass has measured a frame.
    pub fn arrived(&self, ground: &Ground, a: Arrival) {
        let _ = self.to.lock().unwrap_or_else(|e| e.into_inner()).send((*ground, a));
    }
}

/// One thread that steps back: the cores belong to the pass.
fn quiet_pool() -> Option<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new().num_threads(1).start_handler(|_| pools::platform::set_priority(pools::platform::Priority::Utility)).build().ok()
}

fn grow(id: u64, file: i64, n: usize, out: &[usize], from: &mpsc::Receiver<(Ground, Arrival)>, ended: &AtomicBool) {
    let ctl = focus::Control { cancel: ended, progress: &|_| {} };
    let mut growing: Option<Growing> = None;
    while let Ok((ground, a)) = from.recv() {
        if out.contains(&a.i) {
            continue;
        }
        // (held: what is seen stands still as well, though frames measured before may wait here)
        while (!watched(file) || growing.is_some() && crate::merged::is_held(file)) && !ended.load(Relaxed) {
            sysdirs::thread::sleep(Duration::from_millis(100));
        }
        let g = growing.get_or_insert_with(|| Growing::new(&ground));
        if hdr::profile("focus-build", || g.add(&a, &ctl)).is_err() {
            return;
        }
        let (picture, share) = hdr::profile("focus-build picture", || (Arc::new(g.picture()), g.share(n)));
        let mut now = now();
        let Some(now) = now.as_mut().filter(|n| n.id == id) else { return };
        now.stand.done.push(a.i);
        now.stand.share = share;
        (now.picture, now.pattern) = (Some(picture), ground.pattern);
    }
}

/// Watch the merge of the stack `doc` stands for: its stand, and the picture developed like the photo if there is more in
/// it than in the one shown (`after`: its computation and number of frames; `None`: show anew). `None`: nothing is
/// computed that can be watched. Asking keeps it going.
pub fn developed(doc: &crate::RawDoc, after: Option<(u64, usize)>, settings: &develop::Settings) -> Option<(Stand, Option<develop::Rgb16>)> {
    let m = doc.merged.as_ref().filter(|m| m.pending)?;
    let file = m.source.file;
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some((file, Instant::now()));
    let (stand, picture, pattern) = {
        let now = now();
        let n = now.as_ref().filter(|n| n.file == file)?;
        (n.stand.clone(), n.picture.clone(), n.pattern)
    };
    let Some(picture) = picture.filter(|_| after != Some((stand.build, stand.done.len()))) else { return Some((stand, None)) };
    let meta = crate::merged::Meta { pattern, ..m.meta.clone() };
    // (the card goes to the pass first: as a picture to look at this would keep it waiting at every frame)
    let shown = pools::card::with_purpose(pools::card::Purpose::Background, || hdr::profile("focus-build develop", || doc.with_merged(Some(&picture), None, m.source.clone(), meta).render_preview(settings)));
    Some((stand, Some(shown)))
}
