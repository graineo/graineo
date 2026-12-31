//! Source "Kamera": cameras connected by USB that do not appear as a drive (PTP/MTP), in the left column of the import
//! window below the cards. The import logic is the same as for a card (`library::import_source`); this module finds the
//! cameras and serves their files.
//!
//! - The device access is `library::cameras` (macOS: ImageCaptureCore, Windows: Windows Portable Devices, Linux: the
//!   distribution's libgphoto2). It looks for cameras only while the import window exists. A camera is opened only when
//!   it is chosen (or when it is the only source): session, catalog of its files (read step by step, the column shows how
//!   far), thumbnails of the visible cells, partial checksums, downloads. Cameras that mount as a drive are left out
//!   (they appear as a card).
//! - A camera that goes away (cable, switched off, asleep) keeps its row ("getrennt"); a running import waits for it and
//!   continues when it is back. A locked phone, a camera held by another program or one that asks for permission shows
//!   what to do; a missing system library has its own line ([`Cameras::missing`]).
//! - **On by default** (`GRAINEO_NO_CAMERA=1` switches it off); a test run with its own `GRAINEO_DATA_DIR` looks for cameras
//!   only with `GRAINEO_CAMERA=1`.
//! - Tests and screenshots (only with `GRAINEO_DATA_DIR` and `GRAINEO_CAMERA=1`): `GRAINEO_FAKE_CAMERA=<folder>` shows a folder as camera
//!   (`GRAINEO_FAKE_CAMERA_STATE=reading|restricted|disconnected|busy|denied|missing` for the states; `GRAINEO_FAKE_CAMERA_DRIP=<n>@<ms>` announces the files bit by bit, n more
//!   every ms, as a Canon does after its catalog). Real cameras are looked for in test runs only
//!   with `GRAINEO_CAMERA=1`; `GRAINEO_NO_CAMERA=1` switches them off everywhere; `GRAINEO_CAMERA_LOG=1` logs every
//!   request to stderr (`library::cameras`).

use super::*;
use library::import_source::{self as isrc, CamState, Row, Source};

/// The camera import is on: always, except with `GRAINEO_NO_CAMERA`; a test run (own `GRAINEO_DATA_DIR`, or a cargo
/// test program) looks for cameras only with `GRAINEO_CAMERA=1`, so no test ever talks to a real camera by itself.
pub(super) fn enabled() -> bool {
    if engine::env::var_os("GRAINEO_NO_CAMERA").is_some() {
        return false;
    }
    let test_run = engine::env::var_os("GRAINEO_DATA_DIR").is_some() || cfg!(test) || sysdirs::test_program_dir().is_some();
    !test_run || engine::env::var_os("GRAINEO_CAMERA").is_some()
}

/// A camera's list followed after it was read: the result of the job that reads it again (candidates and the number
/// of files the camera reported for that list).
pub(super) type More = Arc<Mutex<Option<Result<(Vec<Candidate>, usize), String>>>>;

/// The list of a camera is followed once its file count has not changed for this long.
const CALM: std::time::Duration = std::time::Duration::from_millis(1500);

/// `GRAINEO_FAKE_CAMERA_DRIP`: the stand-in camera announces `per` files at the start and `per` more every `every_ms`.
struct Drip {
    per: usize,
    every_ms: u64,
    started: sysdirs::clock::Instant,
    total: usize,
    /// announced after the catalog (`:late`) instead of during it (a Canon lists for minutes, then is ready)
    late: bool,
}

impl Drip {
    fn revealed(&self) -> usize {
        (self.per * (1 + (self.started.elapsed().as_millis() as u64 / self.every_ms.max(1)) as usize)).min(self.total)
    }
}

/// The cameras of the open import window.
pub(super) struct Cameras {
    fake: Option<(Arc<isrc::FolderSource>, CamState)>,
    drip: Option<Drip>,
    real: Option<library::cameras::Browser>,
    /// test aid: pretend that the system library is missing
    fake_missing: bool,
}

impl Cameras {
    pub fn new(ctx: &egui::Context) -> Cameras {
        let test = engine::env::var_os("GRAINEO_DATA_DIR").is_some();
        let fake = engine::env::var_os("GRAINEO_FAKE_CAMERA").filter(|_| test && enabled()).map(|p| {
            let src = Arc::new(isrc::FolderSource::new(Path::new(&p), "ersatz-kamera", "Ersatz-Kamera"));
            isrc::register(src.clone());
            let n = src.list().map(|l| l.len()).unwrap_or(0);
            let state = match engine::env::var("GRAINEO_FAKE_CAMERA_STATE").as_deref() {
                Ok("reading") => CamState::Catalog(40),
                Ok("restricted") => CamState::Restricted,
                Ok("disconnected") => CamState::Gone,
                Ok("busy") => CamState::Busy,
                Ok("denied") => CamState::Denied,
                _ => CamState::Ready(n),
            };
            if state != CamState::Ready(n) {
                src.plug(false);
            }
            (src, state)
        });
        let drip = fake.as_ref().and_then(|(src, _)| {
            let v = engine::env::var("GRAINEO_FAKE_CAMERA_DRIP").ok()?;
            let (v, late) = v.strip_suffix(":late").map_or((v.as_str(), false), |v| (v, true));
            let (n, ms) = v.split_once('@')?;
            let d = Drip { per: n.trim().parse().ok().filter(|&n: &usize| n > 0)?, every_ms: ms.trim().parse().ok()?, started: sysdirs::clock::Instant::now(), total: src.list().map(|l| l.len()).unwrap_or(0), late };
            src.set_limit(d.revealed());
            src.set_cataloguing(!d.late && d.revealed() < d.total);
            Some(d)
        });
        // with a stand-in camera the real ones stay out of it
        let real = enabled() && fake.is_none();
        let fake_missing = fake.is_some() && engine::env::var("GRAINEO_FAKE_CAMERA_STATE").as_deref() == Ok("missing");
        Cameras {
            fake: fake.filter(|_| !fake_missing),
            drip,
            fake_missing,
            real: if real {
                let ctx = ctx.clone();
                // the camera reports file after file: draw at most every 100 ms
                library::cameras::Browser::start(Box::new(move || ctx.request_repaint_after(std::time::Duration::from_millis(100))))
            } else {
                None
            },
        }
    }

    /// Cameras to show (in the order they were found).
    pub fn rows(&self) -> Vec<Row> {
        let mut v: Vec<Row> = self
            .fake
            .iter()
            .map(|(s, st)| {
                let state = match (&self.drip, st) {
                    (Some(d), CamState::Ready(_)) if d.late => CamState::Ready(d.revealed()),
                    (Some(d), CamState::Ready(_)) if d.revealed() < d.total => CamState::Catalog((d.revealed() * 100 / d.total.max(1)) as u32),
                    _ => st.clone(),
                };
                Row { id: s.id(), name: s.name(), state }
            })
            .collect();
        if let Some(m) = &self.real {
            v.extend(m.rows());
        }
        v
    }

    /// The system library without which cameras cannot be read, if it is missing (Linux).
    pub fn missing(&self) -> Option<String> {
        if self.fake_missing {
            return Some("libgphoto2".into());
        }
        self.real.as_ref().and_then(|b| b.missing())
    }

    /// Once per frame: the work that talks to the camera (reading an empty list again, asking for its storages) and
    /// the stand-in camera's announcements. [`Cameras::rows`] only reads.
    pub fn tick(&self, ctx: &egui::Context) {
        if let (Some((src, _)), Some(d)) = (&self.fake, &self.drip) {
            src.set_limit(d.revealed());
            src.set_cataloguing(!d.late && d.revealed() < d.total);
            if d.revealed() < d.total {
                ctx.request_repaint_after(std::time::Duration::from_millis(d.every_ms.clamp(16, 500)));
            }
        }
        if let Some(m) = &self.real {
            m.tick();
        }
    }

    /// Open the camera `id` (also one not connected yet: it is opened as soon as it appears) and return it as source.
    pub fn open(&self, id: &str) -> Option<Arc<dyn Source>> {
        if let Some((s, _)) = self.fake.as_ref().filter(|(s, _)| isrc::device_key(&s.id()) == isrc::device_key(id)) {
            return Some(s.clone());
        }
        if let Some(m) = &self.real {
            return Some(m.open(id));
        }
        None
    }

    /// Read the camera `id` again: close and open its session (its list is read anew).
    pub fn reload(&self, id: &str) {
        if let Some(m) = &self.real {
            m.reload(id);
        }
    }

    /// Something is under way (opening, catalog): draw again soon.
    pub fn busy(&self) -> bool {
        self.rows().iter().any(|r| matches!(r.state, CamState::Opening | CamState::Catalog(_)))
    }
}

impl Drop for Cameras {
    fn drop(&mut self) {
        if let Some((s, _)) = &self.fake {
            isrc::unregister(&s.id());
        }
    }
}

/// Is this source a camera?
pub(super) fn is_camera(source: Option<&Path>) -> bool {
    source.is_some_and(isrc::is_camera)
}

/// Short state line below a camera.
pub(super) fn state_text(s: &CamState) -> (String, Color32) {
    let warn = crate::lr::STATE_WARN();
    match s {
        CamState::Found => (crate::tr("angeschlossen – zum Lesen anklicken").to_string(), lr::TEXT_DIM()),
        CamState::Opening => (crate::tr("verbindet …").to_string(), lr::TEXT_DIM()),
        CamState::Catalog(p) => (crate::trf!("liest die Dateiliste … {p} %", p = p), lr::TEXT_DIM()),
        CamState::Ready(0) => (crate::tr("keine Dateien – Kamera einschalten?").to_string(), warn),
        CamState::Ready(n) => (crate::trf!("bereit · {n}", n = dialog::count(*n, crate::tr("Datei"), crate::tr("Dateien"))), lr::TEXT_DIM()),
        CamState::Restricted => (crate::tr("gesperrt – entsperren und Zugriff erlauben").to_string(), warn),
        CamState::Locked => (crate::tr("gibt Fotos nicht frei – an der Kamera entsperren").to_string(), warn),
        CamState::Busy => (crate::tr("belegt – das andere Programm schließen").to_string(), warn),
        CamState::Denied => (crate::tr("kein Zugriff – USB-Rechte fehlen").to_string(), warn),
        CamState::Gone => (crate::tr("getrennt – anschließen und einschalten").to_string(), warn),
        CamState::InfoOnly(_) => (crate::tr("nur Info-Ablage – Auswahl an der Kamera prüfen").to_string(), warn),
        CamState::Failed(e) => (crate::menu::i18n::tr_msg(e).into_owned(), crate::lr::STATE_ERROR()),
    }
}

/// Longer explanation of a state (tooltip of the state line, the empty grid).
pub(super) fn state_hint(s: &CamState) -> String {
    let t = match s {
        CamState::Found => crate::tr("Die Kamera ist per USB verbunden. Ein Klick liest ihre Fotos; die Fotos auf der Kamera bleiben unverändert."),
        CamState::Opening => crate::tr("graineo öffnet die Verbindung zur Kamera."),
        CamState::Catalog(_) => crate::tr("Die Kamera stellt die Liste ihrer Dateien zusammen. Bei vielen Fotos dauert das einen Moment."),
        CamState::Ready(0) => crate::tr("Die Kamera meldet keine Speicherkarte und keine Dateien. Meist ist sie ausgeschaltet oder im Ruhezustand und hängt nur noch zum Laden am USB, oder sie zeigt beim Anschließen eine Auswahl am Display. Kamera einschalten, Auswahl am Kamera-Display beim Anschließen prüfen (Datenübertragung wählen), Karte prüfen, dann „Neu einlesen“."),
        CamState::InfoOnly(what) => {
            return crate::trf!("Die Kamera gibt nur eine Info-Ablage frei („{a}“), nicht die Speicherkarte. Auswahl am Kamera-Display beim Anschließen prüfen (Datenübertragung wählen), prüfen, ob die Karte steckt, dann „Neu einlesen“.", a = what);
        }
        CamState::Ready(_) => crate::tr("Die Kamera ist bereit. Kopiert wird geprüft; auf der Kamera bleibt alles unverändert."),
        CamState::Locked => crate::tr("Die Kamera gibt ihre Fotos nicht frei (gesperrt). An der Kamera entsperren und Datenübertragung oder Wiedergabe wählen, dann „Neu einlesen“. Steht die USB-Verbindung auf Laden, auf Datenübertragung (MTP) oder Massenspeicher stellen; mit Massenspeicher erscheint die Karte als Laufwerk."),
        CamState::Busy => crate::tr("Ein anderes Programm hält die Kamera, oft die Dateiverwaltung. Dort auswerfen oder das Programm schließen; dann geht es von selbst weiter."),
        CamState::Denied => crate::tr("Dein Benutzerkonto darf die Kamera nicht öffnen. Kamera abziehen und neu anstecken."),
        #[cfg(not(target_os = "macos"))]
        CamState::Restricted => crate::tr("Die Kamera oder das Telefon ist gesperrt oder fragt nach Erlaubnis: entsperren und auf dem Gerät den Zugriff erlauben."),
        #[cfg(target_os = "macos")]
        CamState::Restricted => crate::tr("Die Kamera oder das Telefon ist gesperrt oder fragt, ob dieser Mac zugreifen darf: entsperren und auf dem Gerät „Erlauben“ bzw. „Vertrauen“ wählen."),
        CamState::Gone => crate::tr("Die Kamera ist nicht mehr verbunden (Kabel, ausgeschaltet oder im Ruhezustand). Sobald sie wieder da ist, geht es weiter."),
        CamState::Failed(_) => crate::tr("Die Kamera hat die Verbindung abgelehnt. Kamera aus- und einschalten, Auswahl am Kamera-Display beim Anschließen prüfen bzw. im USB-Menü der Kamera „PTP“ oder „PC-Verbindung“ wählen und erneut versuchen."),
    };
    t.to_string()
}

/// The list of the camera chosen as source follows what the camera announces: while it lists its catalog (minutes
/// for thousands of photos) and while the count its state reports keeps changing, the photos known so far are shown
/// at once ([`live`]: cheap, no checks against the library); once the count has not changed for [`CALM`] the list is
/// read again in the background with the checks and merged by [`take_more`]. The checks, the focus, the large view
/// and the scroll position stay, the grid is never emptied.
pub(super) fn follow(imp: &mut Import, ctx: &egui::Context) {
    imp.cameras.tick(ctx);
    if let Some(slot) = imp.camera_more.clone() {
        let result = slot.lock().unwrap().take();
        match result {
            Some(r) => {
                imp.camera_more = None;
                take_more(imp, r);
            }
            None => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
        }
    }
    if imp.order.is_some() || imp.finished.is_some() {
        return;
    }
    let state = chosen_state(imp);
    live(imp, ctx, state.as_ref());
    if imp.scanning {
        return;
    }
    let (Some(n), Some(CamState::Ready(m))) = (imp.camera_files, state) else {
        imp.camera_watch = None;
        return;
    };
    if m == n {
        imp.camera_watch = None;
        return;
    }
    let since = match imp.camera_watch {
        Some((w, t)) if w == m => t,
        _ => {
            let now = sysdirs::clock::Instant::now();
            imp.camera_watch = Some((m, now));
            now
        }
    };
    if since.elapsed() < CALM {
        ctx.request_repaint_after(CALM - since.elapsed() + std::time::Duration::from_millis(30));
        return;
    }
    let Some(id) = imp.source.as_deref().and_then(isrc::parts).map(|(id, _)| id) else { return };
    let Some(src) = imp.cameras.open(&id) else { return };
    trace(&format!("import: camera list changed ({n} → {m}), reading the new files"));
    let slot: More = Arc::default();
    imp.camera_more = Some(slot.clone());
    let (known, ctx) = (imp.cand.clone(), ctx.clone());
    sysdirs::thread::Builder::new()
        .name("import-kamera-mehr".into())
        .spawn(move || {
            library::preview::low_priority_thread();
            let _job = library::conn::as_job();
            let r = Db::standard().map_err(|e| e.to_string()).and_then(|db| isrc::rescan(&db, &*src, &known, &|_, _| {}));
            *slot.lock().unwrap() = Some(r);
            ctx.request_repaint();
        })
        .ok();
}

/// The camera as the source has a list that is not final: it is read again, or photos came in that are not checked
/// against the library yet. The import waits (it would copy photos that are in the library already).
pub(super) fn unsettled(imp: &Import) -> bool {
    if !is_camera(imp.source.as_deref()) {
        return false;
    }
    imp.camera_more.is_some() || !imp.camera_pending.is_empty() || matches!((imp.camera_files, chosen_state(imp)), (Some(n), Some(CamState::Ready(m))) if m != n)
}

/// How often the grid takes in the files a camera announces: at least every 250 ms, rarer for long lists (the grid is
/// built again each time, so the whole listing stays linear).
fn live_interval(files: usize) -> std::time::Duration {
    std::time::Duration::from_millis((files as u64 / 4).max(250))
}

/// The photos a camera has announced so far go into the grid while it is still listing (state "liest die Dateiliste")
/// or while its file count is still changing after that. Known photos keep what was read for them; the new ones come
/// without the checks against the library (those follow when the listing is done).
fn live(imp: &mut Import, ctx: &egui::Context, state: Option<&CamState>) {
    let listing = imp.scanning && matches!(state, Some(CamState::Opening | CamState::Catalog(_)));
    let growing = !imp.scanning && matches!((imp.camera_files, state), (Some(n), Some(CamState::Ready(m))) if *m != n);
    if !listing && !growing {
        imp.camera_live = None;
        return;
    }
    let wait = live_interval(imp.cand.len());
    if let Some(last) = imp.camera_live.filter(|t| t.elapsed() < wait) {
        ctx.request_repaint_after(wait - last.elapsed() + std::time::Duration::from_millis(10));
        return;
    }
    imp.camera_live = Some(sysdirs::clock::Instant::now());
    ctx.request_repaint_after(wait);
    let Some(src) = imp.source.as_deref().and_then(isrc::parts).and_then(|(id, _)| imp.cameras.open(&id)) else { return };
    let started = sysdirs::clock::Instant::now();
    let fresh = match isrc::partial_candidates(&*src) {
        Some(v) => v,
        None if growing => match isrc::list(&*src) {
            Ok(v) => v,
            Err(_) => return,
        },
        None => return,
    };
    if fresh.len() == imp.cand.len() {
        return;
    }
    let first = imp.cand.is_empty();
    let keep: HashMap<PathBuf, bool> = imp.cells.iter().map(|c| (c.key.clone(), c.on)).collect();
    imp.cand = isrc::merge_listed(&imp.cand, fresh);
    imp.rebuild(Some(keep.clone()));
    // what came in now is not checked against the library yet: unchecked (and the import locked) until it is
    for c in imp.cells.iter_mut() {
        if !keep.contains_key(&c.key) {
            c.on = false;
            imp.camera_pending.insert(c.key.clone());
        }
    }
    if first && imp.mode_automatic {
        if let Some(q) = imp.source.clone() {
            imp.mode = default_mode(source_kind(&q), read_mode());
        }
    }
    trace(&format!("import: camera live {} files in {:.1} ms", imp.cand.len(), started.elapsed().as_secs_f64() * 1000.0));
}

/// The camera's list read again: new photos join the grid, vanished ones leave, everything else stays as it is.
fn take_more(imp: &mut Import, r: Result<(Vec<Candidate>, usize), String>) {
    let (list, reported) = match r {
        Ok(v) => v,
        Err(e) => {
            engine::log(&format!("import: camera list not read again: {e}"));
            // do not try again for the same count
            imp.camera_files = imp.camera_watch.map(|(m, _)| m).or(imp.camera_files);
            imp.camera_pending.clear();
            return;
        }
    };
    let before = imp.cand.len();
    // photos that came in live take their default now that they are checked against the library
    let keep: HashMap<PathBuf, bool> = imp.cells.iter().filter(|c| !imp.camera_pending.contains(&c.key)).map(|c| (c.key.clone(), c.on)).collect();
    imp.camera_pending.clear();
    imp.cand = list;
    imp.rebuild(Some(keep));
    imp.camera_files = Some(reported);
    imp.camera_watch = None;
    learn_cameras(imp);
    trace(&format!("import: camera appended {:+} (total {})", imp.cand.len() as isize - before as isize, imp.cand.len()));
}

/// Test spur `GRAINEO_IMPORT_TRACE=1` (stderr) and the log.
pub(super) fn trace(line: &str) {
    engine::log(line);
    if engine::env::var_os("GRAINEO_IMPORT_TRACE").is_some() {
        eprintln!("{line}");
    }
}

/// The state of the camera chosen as source (`None`: no camera chosen or not known).
pub(super) fn chosen_state(imp: &Import) -> Option<CamState> {
    let (id, _) = isrc::parts(imp.source.as_deref()?)?;
    imp.cameras.rows().into_iter().find(|r| isrc::device_key(&r.id) == id).map(|r| r.state)
}

/// Entries for connected cameras in the source column (below the cards): name and a state line.
pub(super) fn sources(ui: &mut egui::Ui, imp: &mut Import, pick: &mut side::Picks, row: &dyn Fn(&mut egui::Ui, &str, bool) -> egui::Response) {
    let rows = imp.cameras.rows();
    for r in rows {
        let path = isrc::camera_path(&r.id, "");
        let chosen = imp.source.as_ref() == Some(&path);
        let resp = row(ui, &r.name, chosen);
        lr::hover_tip(ui, &resp, "Kamera per USB: Fotos werden geprüft kopiert, auf der Kamera bleibt alles");
        if resp.clicked() && !chosen {
            pick.camera = Some(r.id.clone());
        }
        let (t, c) = state_text(&r.state);
        let resp = ui.add(egui::Label::new(egui::RichText::new(format!("   {t}")).small().color(c)).truncate().sense(egui::Sense::hover()));
        lr::hover_tip(ui, &resp, &state_hint(&r.state));
        if chosen {
            let busy = matches!(r.state, CamState::Opening | CamState::Catalog(_)) || imp.scanning;
            let resp = ui.add_enabled_ui(!busy, |ui| crate::lr::secondary_button(ui, None, "Neu einlesen")).inner;
            lr::hover_tip(ui, &resp, "Verbindung zur Kamera neu öffnen und ihre Dateiliste noch einmal lesen");
            if resp.clicked() {
                pick.camera_reload = Some(r.id.clone());
            }
        }
    }
    if imp.cameras.busy() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
    }
}

/// The name of the camera chosen as source ("Canon EOS RP").
pub(super) fn name_of(imp: &Import) -> Option<String> {
    let (id, _) = isrc::parts(imp.source.as_deref()?)?;
    imp.cameras.rows().into_iter().find(|r| isrc::device_key(&r.id) == id).map(|r| r.name).filter(|n| !n.trim().is_empty())
}

/// A camera that appeared while no source is chosen and no card is inserted becomes the source by itself.
pub(super) fn only_camera(imp: &Import) -> Option<String> {
    if imp.source.is_some() || !imp.cards.is_empty() || imp.order.is_some() {
        return None;
    }
    let rows = imp.cameras.rows();
    match rows.as_slice() {
        [r] if r.state == CamState::Found || matches!(r.state, CamState::Ready(_)) => Some(r.id.clone()),
        _ => None,
    }
}
