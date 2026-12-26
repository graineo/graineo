//! The engine seam over a message channel: the second implementation of [`EngineLink`] besides the desktop's
//! [`crate::link::InProcess`].
//!
//! In the browser the interface runs in one worker (WebAssembly without threads) and the computing core in another
//! (WebAssembly with threads); they share no memory except the table of live values ([`crate::cell`]). A job
//! crosses as a [`Frame`]: a JSON head (the serde form of [`Job`]/[`JobResult`]) plus the heavy pixel buffers as
//! separate byte buffers, which the page hands over as transferable `ArrayBuffer`s instead of numbers in JSON
//! ([`bulk`]). The interface side is [`Wire`]; the computing side is [`serve`], which runs the job exactly like the
//! desktop does ([`crate::jobs::run`] on the worker threads of its lane). How frames travel (`postMessage`, a
//! loopback of the tests) is a [`Transport`].
//!
//! Besides jobs two more messages: [`ToEngine::Switches`] – the app's process-wide switches ([`crate::switches`]) – and
//! [`ToEngine::Doc`] – the interface dropped the last handle of a loaded photo
//! ([`crate::docs::Handle`], the core forgets its data) or changed the previews it uses (the core keeps the same).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::link::{EngineLink, Reply};
use crate::frame::{decode, encode, Frame, Teller, Transport};
use crate::jobs::{Job, JobResult};

/// Interface → core.
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ToEngine {
    Job { id: u64, job: Job },
    /// about a loaded photo (released, previews changed): applied on arrival, before later jobs run
    Doc(crate::docs::DocMsg),
    /// the app's process-wide switches ([`crate::switches`]): applied on arrival, before later jobs run
    Switches(crate::switches::Switches),
}

/// Core → interface.
#[derive(serde::Serialize, serde::Deserialize)]
pub enum FromEngine {
    Result { id: u64, result: JobResult },
    /// the job ended (after its last result; also after a crash, then preceded by its terminal result)
    Done { id: u64 },
    /// the merge stand moved on ([`EngineLink::merge_stand`])
    MergeStand(u32),
}

// ───────────────────────────────────────────── interface side

/// The reply of a waiting job is shared so [`Wire::receive`] can call it after releasing the table: a reply may submit
/// the next job on the same wire (the preview pump does), which takes the table again – on the interface's single
/// thread a held lock there is a recursive lock (a panic in the browser, a deadlock natively).
struct Waiting {
    reply: Arc<dyn Fn(JobResult) + Send + Sync>,
    done: Option<Box<dyn FnOnce() + Send>>,
    /// the result that ends the job when the core is gone ([`crate::jobs::terminal_result`])
    on_fail: Option<JobResult>,
    /// the job's frame, kept for jobs a new core can simply run again ([`crate::jobs::survives_core_restart`])
    again: Option<Vec<u8>>,
}

/// Interface side: jobs become frames to the core, frames from it become results ([`Wire::receive`]).
pub struct Wire {
    transport: Arc<dyn Transport>,
    next: std::sync::atomic::AtomicU64,
    waiting: Arc<Mutex<HashMap<u64, Waiting>>>,
    merge_stand: Arc<std::sync::atomic::AtomicU32>,
    /// which core the interface talks to: raised by [`Wire::restart`]; handles of photos of an earlier core stay silent
    core: Arc<std::sync::atomic::AtomicU64>,
    /// the last switches sent: a new core gets them before any job
    switches: Mutex<Option<crate::switches::Switches>>,
}

/// What [`Wire::restart`] did with the jobs that were waiting.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Restarted {
    /// sent again to the new core (they need nothing of the old one)
    pub again: usize,
    /// ended with their terminal result (they worked on photos of the old core)
    pub ended: usize,
}

impl Wire {
    pub fn new(transport: Arc<dyn Transport>) -> Self {
        Wire { transport, next: 1.into(), waiting: Default::default(), merge_stand: Default::default(), core: Default::default(), switches: Mutex::new(None) }
    }

    /// The teller handed to decoded handles: tell the core – the core that sent the handle; once that core was
    /// replaced ([`Wire::restart`]) its photos are gone and the handle tells nobody.
    fn teller(&self) -> Teller {
        let t = self.transport.clone();
        let (core, mine) = (self.core.clone(), self.core.load(std::sync::atomic::Ordering::SeqCst));
        Arc::new(move |m| {
            if core.load(std::sync::atomic::Ordering::SeqCst) != mine {
                return;
            }
            if let Ok(f) = encode(&ToEngine::Doc(m)) {
                t.send(f);
            }
        })
    }

    /// The computing core stopped and a new one starts behind the same transport (browser: a thread of the core
    /// aborted). Everything of the old core is gone: its photos
    /// (handles received from it no longer tell anything), its merge stand and its running jobs. Jobs that need nothing
    /// of it (reading previews, the film catalogue) are sent to the new core again; every other waiting job ends with
    /// its terminal result, as after a crash, so no waiting state stays behind. The switches go first. Frames the
    /// transport still held for the old core must be dropped by the caller before.
    pub fn restart(&self) -> Restarted {
        use std::sync::atomic::Ordering;
        self.core.fetch_add(1, Ordering::SeqCst);
        self.merge_stand.store(0, Ordering::SeqCst);
        let last = *self.switches.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = last {
            self.send_switches(&s);
        }
        let (mut ended, mut out) = (Vec::new(), Restarted::default());
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            let gone: Vec<u64> = waiting.iter().filter(|(_, w)| w.again.is_none()).map(|(id, _)| *id).collect();
            for (_, w) in waiting.iter() {
                if let Some(again) = &w.again {
                    if let Some(f) = Frame::from_bytes(again) {
                        self.transport.send(f);
                        out.again += 1;
                    }
                }
            }
            for id in gone {
                if let Some(w) = waiting.remove(&id) {
                    ended.push(w);
                }
            }
        }
        // the replies run without the table (they may submit the next job, see [`Waiting`])
        out.ended = ended.len();
        for w in ended {
            if let Some(r) = w.on_fail {
                (w.reply)(r);
            }
            if let Some(done) = w.done {
                done();
            }
        }
        out
    }

    fn send_switches(&self, switches: &crate::switches::Switches) {
        match encode(&ToEngine::Switches(*switches)) {
            Ok(f) => self.transport.send(f),
            Err(e) => crate::log(&format!("engine wire: switches not encodable: {e}")),
        }
    }

    /// A frame from the core arrived (the page calls this from the worker's message handler).
    pub fn receive(&self, frame: Frame) {
        match decode::<FromEngine>(frame, Some(self.teller())) {
            Ok(FromEngine::Result { id, result }) => {
                // the lock ends with this statement: the reply runs without it (see [`Waiting`])
                let reply = self.waiting.lock().unwrap_or_else(|e| e.into_inner()).get(&id).map(|w| w.reply.clone());
                match reply {
                    Some(reply) => reply(result),
                    None => crate::log(&format!("engine wire: result of unknown job {id}")),
                }
            }
            Ok(FromEngine::Done { id }) => {
                // as above: `done` runs without the lock (it may submit the next job)
                let w = self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                if let Some(Waiting { done: Some(done), .. }) = w {
                    done();
                }
            }
            Ok(FromEngine::MergeStand(s)) => self.merge_stand.store(s, std::sync::atomic::Ordering::SeqCst),
            Err(e) => crate::log(&format!("engine wire: undecodable frame: {e}")),
        }
    }
}

impl EngineLink for Wire {
    fn submit(&self, job: Job, reply: Reply, done: Box<dyn FnOnce() + Send>) {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let on_fail = crate::jobs::terminal_result(&job);
        let again = crate::jobs::survives_core_restart(&job);
        match encode(&ToEngine::Job { id, job }) {
            Ok(f) => {
                let again = again.then(|| f.to_bytes());
                self.waiting.lock().unwrap_or_else(|e| e.into_inner()).insert(id, Waiting { reply: Arc::from(reply), done: Some(done), on_fail, again });
                self.transport.send(f);
            }
            Err(e) => {
                crate::log(&format!("engine wire: job not encodable: {e}"));
                if let Some(r) = on_fail {
                    reply(r);
                }
                done();
            }
        }
    }

    fn merge_stand(&self) -> u32 {
        self.merge_stand.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn switches(&self, switches: crate::switches::Switches) {
        self.send_switches(&switches);
        *self.switches.lock().unwrap_or_else(|e| e.into_inner()) = Some(switches);
    }
}

// ───────────────────────────────────────────── computing side

/// The job a thread of [`serve`] is running.
struct Running {
    id: u64,
    on_crash: Option<JobResult>,
    out: Arc<dyn Transport>,
}

thread_local! {
    static RUNNING: std::cell::RefCell<Option<Running>> = const { std::cell::RefCell::new(None) };
}

/// For builds where a panic aborts its thread instead of unwinding (the browser's engine, `wasm32-wasip1-threads`):
/// the panic hook calls this, so the job of the panicking thread still sends its terminal result and its end – the
/// interface would otherwise wait for it for ever (a preview tile loading endlessly, a busy marker that never clears).
/// Does nothing on a thread without a job. With unwinding, [`serve`] does the same after `catch_unwind`.
pub fn end_job_of_panicking_thread() {
    let Some(r) = RUNNING.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.take())) else { return };
    crate::log(&format!("job {} crashed", r.id));
    let send = |m: FromEngine| {
        if let Ok(f) = encode(&m) {
            r.out.send(f);
        }
    };
    if let Some(res) = r.on_crash {
        send(FromEngine::Result { id: r.id, result: res });
    }
    send(FromEngine::Done { id: r.id });
}

/// Computing side: handle one frame from the interface. Jobs run like on the desktop (worker thread of their lane,
/// terminal result after a crash); their results and the merge stand go back through `out`.
pub fn serve(frame: Frame, out: Arc<dyn Transport>) {
    let send = move |out: &Arc<dyn Transport>, m: FromEngine| match encode(&m) {
        Ok(f) => out.send(f),
        Err(e) => crate::log(&format!("engine wire: result not encodable: {e}")),
    };
    if test_panic_due("main") {
        panic!("test panic of the core's main loop (GRAINEO_TEST_CORE_PANIC)");
    }
    match decode::<ToEngine>(frame, None) {
        Ok(ToEngine::Doc(m)) => crate::docs::apply(m),
        Ok(ToEngine::Switches(s)) => s.apply(),
        Ok(ToEngine::Job { id, job }) => {
            let on_crash = crate::jobs::terminal_result(&job);
            let panic_now = test_panic_due("job");
            crate::threads::spawn(crate::jobs::lane(&job), move || {
                // the merge stand goes along whenever it moved since it was last sent (merges run inside jobs)
                static SENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let stand = || {
                    let now = rawdev::merged::generation();
                    if SENT.swap(now, std::sync::atomic::Ordering::SeqCst) != now {
                        send(&out, FromEngine::MergeStand(now));
                    }
                };
                let reply = |r: JobResult| {
                    send(&out, FromEngine::Result { id, result: r });
                    stand();
                };
                // where a panic aborts (wasm), the panic hook ends this job through [`end_job_of_panicking_thread`]
                RUNNING.with(|r| *r.borrow_mut() = Some(Running { id, on_crash: crate::jobs::terminal_result(&job), out: out.clone() }));
                let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if panic_now {
                        panic!("test panic of a job of the core (GRAINEO_TEST_CORE_PANIC)");
                    }
                    crate::jobs::run(job, &reply)
                }))
                .is_err();
                RUNNING.with(|r| r.borrow_mut().take());
                if crashed {
                    crate::log("background job crashed");
                    if let Some(r) = on_crash {
                        reply(r);
                    }
                }
                stand();
                send(&out, FromEngine::Done { id });
            });
        }
        Err(e) => crate::log(&format!("engine wire: undecodable frame: {e}")),
    }
}

/// Test hook of the browser's core restart (with `GRAINEO_DATA_DIR`, which the browser's core always has; the page
/// sets it only for its first core with `?corepanic=`, local only): `GRAINEO_TEST_CORE_PANIC=job@<n>` – the n-th job
/// panics in its thread; `at@<s>` – the first job that starts s seconds or later after the core's first frame panics
/// in its thread; `main@<n>` – the n-th frame panics in the serving loop.
fn test_panic_due(kind: &str) -> bool {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static SPEC: std::sync::OnceLock<Option<(String, f64)>> = std::sync::OnceLock::new();
    static START: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();
    static SEEN: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
    static FIRED: AtomicBool = AtomicBool::new(false);
    let spec = SPEC.get_or_init(|| {
        crate::env::var_os("GRAINEO_DATA_DIR")?;
        let v = crate::env::var("GRAINEO_TEST_CORE_PANIC").ok()?;
        let (k, n) = v.split_once('@')?;
        Some((k.to_string(), n.trim().parse().ok()?))
    });
    let start = *START.get_or_init(sysdirs::clock::Instant::now);
    let Some((k, n)) = spec.as_ref() else { return false };
    let due = match (k.as_str(), kind) {
        ("main", "main") => SEEN[0].fetch_add(1, Ordering::SeqCst) + 1 == *n as u64,
        ("job", "job") => SEEN[1].fetch_add(1, Ordering::SeqCst) + 1 == *n as u64,
        ("at", "job") => start.elapsed().as_secs_f64() >= *n,
        _ => false,
    };
    due && !FIRED.swap(true, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A transport into a channel (the loopback stands in for `postMessage`).
    struct Into(Mutex<mpsc::Sender<Frame>>);

    impl Transport for Into {
        fn send(&self, frame: Frame) {
            let _ = self.0.lock().unwrap().send(frame);
        }
    }

    fn channel() -> (Arc<dyn Transport>, mpsc::Receiver<Frame>) {
        let (tx, rx) = mpsc::channel();
        (Arc::new(Into(Mutex::new(tx))), rx)
    }

    #[test]
    fn pixels_travel_as_buffers_not_as_json_numbers() {
        let px = crate::wide::WidePixels { width: 64, height: 32, rgba: vec![half::f16::from_f32(0.5); 64 * 32 * 4], nearest: true, whole: false };
        let f = encode(&px).unwrap();
        assert_eq!(f.buffers.len(), 1);
        assert_eq!(f.buffers[0].len(), 64 * 32 * 4 * 2);
        assert!(f.head.len() < 200, "head {}", f.head);
        let back: crate::wide::WidePixels = decode(f, None).unwrap();
        assert_eq!(back.rgba, px.rgba);
        // outside a frame the same type still serializes on its own (inline)
        let j = serde_json::to_string(&px).unwrap();
        let again: crate::wide::WidePixels = serde_json::from_str(&j).unwrap();
        assert_eq!(again.rgba.len(), px.rgba.len());
    }

    #[test]
    fn a_job_runs_on_the_core_side_and_answers_over_the_wire() {
        let dir = sysdirs::process::temp_dir().join(format!("graineo-wire-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::create_dir_all(&dir);
        let path = dir.join("look.cube");
        // interface → core and core → interface
        let (to_core, core_in) = channel();
        let (to_ui, ui_in) = channel();
        let wire = Arc::new(Wire::new(to_core));
        sysdirs::thread::spawn(move || {
            while let Ok(f) = core_in.recv() {
                serve(f, to_ui.clone());
            }
        });
        let got: Arc<Mutex<Vec<String>>> = Default::default();
        let (g, done) = (got.clone(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let d = done.clone();
        wire.submit(
            Job::ExportLut { settings: Default::default(), name: "probe".into(), path: path.clone() },
            Box::new(move |r| g.lock().unwrap().push(format!("{}", matches!(r, JobResult::LutExported { result: Ok(_) })))),
            Box::new(move || d.store(true, std::sync::atomic::Ordering::SeqCst)),
        );
        let t0 = sysdirs::clock::Instant::now();
        while !done.load(std::sync::atomic::Ordering::SeqCst) {
            let f = ui_in.recv_timeout(std::time::Duration::from_secs(20)).expect("answer");
            wire.receive(f);
            assert!(t0.elapsed() < std::time::Duration::from_secs(30));
        }
        assert_eq!(*got.lock().unwrap(), vec!["true".to_string()]);
        assert!(sysdirs::vfs::metadata(&path).is_ok_and(|m| m.len() > 1000), "the core wrote the LUT");
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// A reply (and a `done`) that submits the next job on the same wire, as the preview pump does: the browser build
    /// panicked here ("cannot recursively acquire mutex") and natively it would deadlock.
    #[test]
    fn a_reply_may_submit_the_next_job() {
        let (to_core, core_in) = channel();
        let wire = Arc::new(Wire::new(to_core));
        let (tx, rx) = mpsc::channel();
        let w2 = wire.clone();
        sysdirs::thread::spawn(move || {
            let lut = || Job::ExportLut { settings: Default::default(), name: "probe".into(), path: "/nowhere.cube".into() };
            let (w3, w4) = (w2.clone(), w2.clone());
            w2.submit(lut(), Box::new(move |_| w3.submit(lut(), Box::new(|_| {}), Box::new(|| {}))), Box::new(move || w4.submit(lut(), Box::new(|_| {}), Box::new(|| {}))));
            let result = |id| encode(&FromEngine::Result { id, result: JobResult::LutExported { result: Ok(()) } }).unwrap();
            w2.receive(result(1));
            w2.receive(encode(&FromEngine::Done { id: 1 }).unwrap());
            let _ = tx.send(());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the reply and done ran without holding the wire's table");
        // the first job, the one its reply submitted and the one its done submitted
        assert_eq!(core_in.try_iter().count(), 3);
    }

    /// A new core after a crash: jobs that need nothing of the old core go to it again, the others end with their
    /// terminal result; handles of the old core's photos tell the new one nothing; the switches go first.
    #[test]
    fn a_restarted_core_gets_what_it_can_run_and_the_rest_ends() {
        let (to_core, core_in) = channel();
        let wire = Arc::new(Wire::new(to_core));
        let sw = crate::switches::Switches::current();
        wire.switches(sw);
        let headers = Job::ReadHeaders { files: vec![("/web/1/a.jpg".into(), "JPG".into())] };
        let preview = Job::PreviewLoad { job: crate::preview_maker::Request { path: "/web/1/a.jpg".into(), format: "jpg".into(), key: 7, level: 256, orientation: None } };
        let ended: Arc<Mutex<Vec<&'static str>>> = Default::default();
        let (e1, e2, e3, e4) = (ended.clone(), ended.clone(), ended.clone(), ended.clone());
        wire.submit(headers, Box::new(move |_| e1.lock().unwrap().push("headers answered")), Box::new(|| {}));
        // a preview read is not sent again (the file may be what ended the core): it ends
        wire.submit(preview, Box::new(|_| {}), Box::new(move || e4.lock().unwrap().push("preview ended")));
        wire.submit(
            Job::ExportLut { settings: Default::default(), name: "probe".into(), path: "/nowhere.cube".into() },
            Box::new(move |r| e2.lock().unwrap().push(if matches!(r, JobResult::LutExported { result: Err(_) }) { "lut failed" } else { "lut other" })),
            Box::new(move || e3.lock().unwrap().push("lut done")),
        );
        // a photo the old core sent
        let id = crate::DocId::new();
        let f = encode(&crate::docs::add(id, Default::default())).unwrap();
        let old_handle: crate::docs::Handle = decode(f, Some(wire.teller())).unwrap();
        let _ = core_in.try_iter().count();
        let r = wire.restart();
        assert_eq!(r, Restarted { again: 1, ended: 2 });
        let mut got = ended.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["lut done", "lut failed", "preview ended"]);
        let sent: Vec<ToEngine> = core_in.try_iter().map(|f| decode(f, None).unwrap()).collect();
        assert!(matches!(sent.as_slice(), [ToEngine::Switches(s), ToEngine::Job { job: Job::ReadHeaders { .. }, .. }] if *s == sw), "switches, then the headers again");
        drop(old_handle);
        assert_eq!(core_in.try_iter().count(), 0, "the old photo is not released in the new core");
        // the headers' answer from the new core still reaches its reply
        let id_again = match &sent[1] { ToEngine::Job { id, .. } => *id, _ => unreachable!() };
        wire.receive(encode(&FromEngine::Result { id: id_again, result: JobResult::Headers { items: Vec::new() } }).unwrap());
        assert!(ended.lock().unwrap().contains(&"headers answered"));
    }

    /// Photo numbers of a core started later never repeat those of an earlier one (they start at the start time).
    #[test]
    fn doc_ids_do_not_start_at_one() {
        assert!(crate::DocId::new().get() > 1 << 40);
    }

    /// Without unwinding the panic hook ends the job of the panicking thread: terminal result, then its end.
    #[test]
    fn a_panicking_thread_still_ends_its_job() {
        let (to_ui, ui_in) = channel();
        RUNNING.with(|r| *r.borrow_mut() = Some(Running { id: 9, on_crash: Some(JobResult::PreviewLoaded { key: 3, level: 256, result: Err("x".into()) }), out: to_ui }));
        end_job_of_panicking_thread();
        let got: Vec<FromEngine> = ui_in.try_iter().map(|f| decode(f, None).unwrap()).collect();
        assert!(matches!(got.as_slice(), [FromEngine::Result { id: 9, result: JobResult::PreviewLoaded { key: 3, .. } }, FromEngine::Done { id: 9 }]));
        // a thread without a job: nothing
        end_job_of_panicking_thread();
    }

    #[test]
    fn stands_stay_live_across_the_wire() {
        let t = crate::cell::MemoryTable::leaked(8);
        let (job, valid) = crate::cell::with_table(t, || {
            let valid = crate::live::Counter::new(3);
            let cancel = crate::live::Cancel::new();
            (Job::Thumbnails { images: vec![], latest: crate::live::Latest::new(3, valid.clone()), large: false, visible: false }, (valid, cancel))
        });
        let f = encode(&ToEngine::Job { id: 1, job }).unwrap();
        let ToEngine::Job { job: Job::Thumbnails { latest, .. }, .. } = crate::cell::with_table(t, || decode::<ToEngine>(f, None)).unwrap() else { panic!() };
        assert!(latest.is_latest());
        valid.0.bump();
        assert!(!latest.is_latest(), "the core sees the interface move the series on");
        // a stop request reaches the flag the computing functions poll
        let f = encode(&valid.1).unwrap();
        let core: crate::live::Cancel = crate::cell::with_table(t, || decode(f, None)).unwrap();
        let flag = core.flag();
        assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));
        valid.1.cancel();
        assert!(core.is_cancelled());
        let t0 = sysdirs::clock::Instant::now();
        while !flag.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(t0.elapsed() < std::time::Duration::from_secs(2), "watcher copies the request");
            sysdirs::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn dropping_the_received_handle_releases_the_photo_in_the_core() {
        let id = crate::DocId::new();
        let core_handle = crate::docs::add(id, Default::default());
        let f = encode(&core_handle).unwrap();
        drop(core_handle);
        assert!(crate::docs::get(id).is_some(), "the sender gave the entry away");
        let (to_core, core_in) = channel();
        let wire = Wire::new(to_core.clone());
        let ui_handle: crate::docs::Handle = decode(f, Some(wire.teller())).unwrap();
        assert_eq!(ui_handle.id(), id);
        drop(ui_handle);
        let (to_ui, _ui_in) = channel();
        serve(core_in.recv_timeout(std::time::Duration::from_secs(1)).expect("release message"), to_ui);
        assert!(crate::docs::get(id).is_none(), "the core forgot the photo");
    }
}
