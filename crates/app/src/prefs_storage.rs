//! Settings → Storage → "Speicherplatz": what the app keeps on disk per kind (one row each: name, thin bar, size,
//! "Leeren", show in the file manager), the sum and the free space, pauses for lack of space, the cache limit and
//! trimming by hand. The kinds, counting and emptying live in `library::storage_usage`; the limit in
//! `library::cache_limit`, its trimming in `prefs_cache.rs`.
//!
//! Counting runs in a background thread (QoS background), at most every 20 s while the page is shown; the rows keep
//! their place and show "wird gezählt …" until the kind is counted for the first time. A new count starts from the
//! old values and replaces one kind after the other (never back to "wird gezählt …"); "Belegt" appears with the last
//! kind, the plans of the cache limit follow without holding it up.
//!
//! Test hook (with `GRAINEO_DATA_DIR`): `GRAINEO_STORAGE_TEST="delay=<ms>;ask=<kind>;clear=<kind>@<s>"` delays each
//! count, opens the confirmation of a kind, or empties a kind (as after the click and the confirmation) s seconds after
//! the page is first shown. Kind ids: `library::storage_usage::KINDS` (`small`, `offline`, `cache`, …). In the
//! confirmation of the offline copies `unreachable=1` ticks "Auch Kopien nicht verbundener Laufwerke".
use super::*;
use library::cache_limit as limit;
use library::storage_usage::{self as su, Clear, Kind};
use std::time::Duration;
use sysdirs::clock::Instant;

/// One count with what belongs to it.
#[derive(Clone)]
struct Snapshot {
    usage: su::Usage,
    /// what the cache limit would trim now (automatic / by hand) and whether that reaches the target
    plan_auto: u64,
    plan_manual: u64,
    reaches: bool,
    ready: [bool; su::KINDS.len()],
    complete: bool,
    /// the preview store does not write (free space below its minimum)
    previews_paused: bool,
    min_free: u64,
    /// the store of the Sigma bases does not write
    foveon_paused: bool,
}

static SNAPSHOT: Mutex<Option<(Snapshot, Instant)>> = Mutex::new(None);
static COUNTING: AtomicBool = AtomicBool::new(false);
/// something changed while a count was running: count once more right after it
static RECOUNT: AtomicBool = AtomicBool::new(false);
/// confirmation open for this kind
static ASK: Mutex<Option<Kind>> = Mutex::new(None);
/// the box "Auch Kopien nicht verbundener Laufwerke" of the confirmation of the offline copies is ticked
static ASK_UNREACHABLE: AtomicBool = AtomicBool::new(false);

/// Open the confirmation of a kind: the box starts unticked every time.
fn open_ask(k: Kind) {
    ASK_UNREACHABLE.store(false, Ordering::SeqCst);
    *ASK.lock().unwrap() = Some(k);
}

/// Close the confirmation (cancelled, or the kind is being emptied): the box does not stay ticked.
fn close_ask() {
    ASK_UNREACHABLE.store(false, Ordering::SeqCst);
    *ASK.lock().unwrap() = None;
}
/// emptying runs: (kind, start)
static CLEARING: Mutex<Option<(Kind, Instant)>> = Mutex::new(None);
/// result of the last emptying
static CLEARED: Mutex<String> = Mutex::new(String::new());
/// confirmation of "Jetzt bereinigen …" open
static CONFIRM_TRIM: AtomicBool = AtomicBool::new(false);
/// first time the page was shown (test hook)
static SHOWN: Mutex<Option<Instant>> = Mutex::new(None);

/// Where the kinds lie (opens the database for the backup targets: call from a background thread).
pub(super) fn places() -> su::Places {
    let backups = library::db::Db::read_only(&library::db_path())
        .map(|db| {
            let mut v = vec![library::backup::target(&db)];
            v.extend(library::backup::second_target(&db).filter(|t| t.is_dir()));
            v
        })
        .unwrap_or_default();
    let mut p = su::Places::standard(develop::diskcache::dir(), rawdev::merged::cache_dir(), library::apple_originals::cache(), backups);
    p.merges_clearable = !rawdev::merged::other_library();
    // the unpacked film data of this version: app data in the cache that cannot be emptied, like fingerprints and faces
    p.other.extend(develop::film::embedded_data_place().map(|(cache, name)| cache.join(name)));
    p
}

/// Count again soon (after emptying or trimming); the old values stay on screen until then.
pub(super) fn recount() {
    if COUNTING.load(Ordering::SeqCst) {
        RECOUNT.store(true, Ordering::SeqCst);
    } else {
        recount_now();
    }
}

fn recount_now() {
    if let Some(s) = SNAPSHOT.lock().unwrap().as_mut() {
        s.1 = Instant::now() - Duration::from_secs(3600);
    }
}

#[derive(Default)]
struct TestHook {
    delay_ms: u64,
    ask: Option<Kind>,
    ask_unreachable: bool,
    clear: Option<(Kind, f64)>,
}

fn test_hook() -> &'static TestHook {
    static HOOK: std::sync::OnceLock<TestHook> = std::sync::OnceLock::new();
    HOOK.get_or_init(|| {
        let mut h = TestHook::default();
        let Some(spec) = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_STORAGE_TEST").ok()) else { return h };
        for part in spec.split(';') {
            match part.split_once('=') {
                Some(("delay", v)) => h.delay_ms = v.parse().unwrap_or(0),
                Some(("ask", v)) => h.ask = Kind::from_id(v),
                Some(("unreachable", v)) => h.ask_unreachable = v == "1",
                Some(("clear", v)) => {
                    let (id, at) = v.split_once('@').unwrap_or((v, "0"));
                    h.clear = Kind::from_id(id).map(|k| (k, at.parse().unwrap_or(0.0)));
                }
                _ => {}
            }
        }
        h
    })
}

/// Look up where the kinds lie (once, in the background); counting waits for it so that the first count already
/// includes the backup targets.
fn known_places() -> Option<su::Places> {
    let known = PLACES.get_or_init(|| Mutex::new(None)).lock().unwrap().clone();
    if known.is_none() {
        static LOOKING: AtomicBool = AtomicBool::new(false);
        if !LOOKING.swap(true, Ordering::SeqCst) {
            sysdirs::thread::spawn(|| {
                let p = places();
                *PLACES.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(p);
            });
        }
    }
    known
}

/// Publish a snapshot (the page repaints on its own while counting).
fn publish(snap: Snapshot) {
    *SNAPSHOT.lock().unwrap() = Some((snap, Instant::now()));
}

/// The last count; starts counting in the background when there is none or it is older than 20 s. A new count starts
/// from the old values and replaces one kind after the other, so rows never fall back to "wird gezählt …".
fn snapshot(ui: &egui::Ui) -> Option<Snapshot> {
    let s = SNAPSHOT.lock().unwrap().clone();
    let stale = s.as_ref().is_none_or(|s| s.1.elapsed() > Duration::from_secs(20));
    let places = known_places();
    if stale && places.is_some() && !COUNTING.swap(true, Ordering::SeqCst) {
        let cache = PREVIEW_CACHE.lock().unwrap().clone();
        let before = s.as_ref().map(|s| s.0.clone());
        let p = places.clone().unwrap();
        sysdirs::thread::spawn(move || {
            pools::platform::background_priority();
            let delay = test_hook().delay_ms;
            if delay > 0 {
                sysdirs::thread::sleep(Duration::from_millis(delay));
            }
            let min_free = cache.as_deref().map_or(0, |c| c.min_free);
            let mut current = before.unwrap_or_else(|| Snapshot { usage: su::Usage::default(), plan_auto: 0, plan_manual: 0, reaches: true, ready: [false; su::KINDS.len()], complete: false, previews_paused: false, min_free, foveon_paused: false });
            current.min_free = min_free;
            let begin = Instant::now();
            let cpu0 = su::thread_cpu_ms();
            let usage = su::count_progress(&p, cache.as_deref(), |kind, partial| {
                if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_STORAGE_TEST").is_ok() { eprintln!("storage count {}: {} ms (cpu {} ms)", kind.spec().id, begin.elapsed().as_millis(), su::thread_cpu_ms() - cpu0); }
                current.take_kind(kind, partial);
                publish(current.clone());
            });
            // "Belegt" does not wait for the plans below (they read the candidates of the limit once more)
            current.usage = usage.clone();
            current.previews_paused = cache.is_some() && usage.free.is_some_and(|f| f < min_free);
            current.foveon_paused = develop::diskcache::paused();
            current.complete = true;
            publish(current.clone());
            if let Some(c) = cache.as_deref() {
                (current.plan_auto, current.plan_manual, current.reaches) = super::cache_limit_ui::plans(c, &usage);
                publish(current);
            }
            COUNTING.store(false, Ordering::SeqCst);
            if RECOUNT.swap(false, Ordering::SeqCst) { recount_now(); }
        });
    }
    if stale || COUNTING.load(Ordering::SeqCst) || places.is_none() {
        ui.ctx().request_repaint_after(Duration::from_millis(300));
    }
    s.map(|s| s.0)
}

impl Snapshot {
    /// Take the finished values of one kind from a running count; everything else stays as it was.
    fn take_kind(&mut self, k: Kind, from: &su::Usage) {
        let i = k.index();
        self.usage.bytes[i] = from.bytes[i];
        self.usage.clearable[i] = from.clearable[i];
        if k == Kind::OfflineCopies {
            self.usage.offline_unreachable = from.offline_unreachable;
        }
        if k == Kind::SmallPreviews {
            self.usage.not_trimmed = from.not_trimmed;
        }
        self.ready[i] = true;
    }
}

/// What emptying a kind costs (tooltip of "Leeren").
fn cost(k: Kind) -> &'static str {
    match k {
        Kind::SmallPreviews => crate::tr("Entstehen im Hintergrund neu; die Vorschauen von Fotos auf gerade nicht verbundenen Laufwerken bleiben."),
        Kind::OfflineCopies => crate::tr("Offline-Kopien von Fotos auf verbundenen Laufwerken werden gelöscht und bei Bedarf neu erzeugt. Die Kopien nicht verbundener Laufwerke bleiben."),
        Kind::Intermediates => crate::tr("Bereits gerechnete Zwischenstände, z. B. von Sigma-Fotos und HDR. Entstehen bei Bedarf neu."),
        Kind::ApplePhotos => crate::tr("In Apple Fotos ändert sich nichts; Originale werden beim Bearbeiten neu geladen."),
        _ => "",
    }
}

/// Why a kind cannot be emptied here (tooltip of the size).
fn kept(k: Kind) -> &'static str {
    match k {
        Kind::Other => crate::tr("Merkt sich die Bearbeitungsstände der Vorschauen; dazu Gesichtsbilder und entpackte Filmdaten. Wird nie geleert."),
        Kind::Modules => crate::tr("Verwalten unter Einstellungen → Module"),
        Kind::Logs => crate::tr("Für Fehlerberichte"),
        Kind::Backups => crate::tr("Sicherungen werden hier nie gelöscht"),
        Kind::Library => crate::tr("Bewertungen, Stichwörter und Bearbeitungen; wird hier nie geleert"),
        _ => "",
    }
}

/// Empty a kind (in the calling thread). `with_unreachable`: the offline copies of photos on drives that are not
/// connected go too. Returns the bytes freed.
fn clear(k: Kind, with_unreachable: bool) -> u64 {
    let cache = PREVIEW_CACHE.lock().unwrap().clone();
    match k {
        Kind::SmallPreviews | Kind::OfflineCopies => {
            let places = known_places().unwrap_or_else(places);
            cache.map_or(0, |c| su::clear_previews(&c, &places, k, with_unreachable))
        }
        Kind::Intermediates => {
            let (b, _) = develop::diskcache::stats();
            develop::diskcache::clear();
            b.saturating_sub(develop::diskcache::stats().0) + rawdev::merged::clear_cache()
        }
        Kind::ApplePhotos => su::clear_folder(&library::apple_originals::cache()),
        _ => 0,
    }
}

fn start_clear(k: Kind, with_unreachable: bool) {
    let mut c = CLEARING.lock().unwrap();
    if c.is_some() {
        return;
    }
    *c = Some((k, Instant::now()));
    close_ask();
    sysdirs::thread::spawn(move || {
        pools::platform::background_priority();
        let freed = clear(k, with_unreachable);
        crate::log(&format!("storage: {} emptied by hand{}, {freed} bytes", k.spec().id, if with_unreachable { " (with unreachable)" } else { "" }));
        *CLEARED.lock().unwrap() = crate::trf!("{n} geleert: {a} frei geworden", n = crate::tr(k.spec().name), a = gb(freed));
        *CLEARING.lock().unwrap() = None;
        recount();
    });
}

fn busy() -> bool {
    CLEARING.lock().unwrap().is_some() || super::cache_limit_ui::progress().is_some()
}

const SIZE_W: f32 = 76.0;
const CLEAR_W: f32 = 104.0;

/// One kind: name, thin bar (share of the sum), size, "Leeren", show in the file manager.
fn kind_row(ui: &mut egui::Ui, spec: &su::Spec, snap: Option<&Snapshot>, folder: Option<&std::path::Path>) {
    let k = spec.kind;
    let snap = snap.filter(|s| s.ready[k.index()]);
    row(ui, crate::tr(spec.name), None, |ui| {
        let r = ui.add_enabled_ui(folder.is_some(), |ui| lr::icon_button_hint(ui, lr::Icon::FolderOpen, false, crate::system::show_label())).inner;
        if r {
            if let Some(f) = folder {
                crate::system::show(f);
            }
        }
        ui.allocate_ui_with_layout(egui::vec2(CLEAR_W, 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_min_width(CLEAR_W);
            if spec.clear == Clear::No {
                return;
            }
            // the confirmation of the offline copies can also take those of drives that are not connected
            let free = snap.map_or(0, |s| s.usage.clearable_of(k));
            let can = if k == Kind::OfflineCopies { snap.map_or(0, |s| s.usage.of(k)) } else { free };
            let blocked = busy();
            let label = if spec.clear == Clear::Ask { "Leeren …" } else { "Leeren" };
            let reason = blocked.then_some(crate::tr("Gesperrt, solange aufgeräumt wird"));
            let resp = lr::locked(ui, reason, |ui| ui.add_enabled_ui(can > 0, |ui| lr::secondary_button(ui, None, label)).inner);
            if resp.clicked() {
                if spec.clear == Clear::Ask {
                    open_ask(k);
                } else {
                    start_clear(k, false);
                }
            }
            if reason.is_none() {
                lr::hover_tip(ui, &resp, &crate::trf!("Gibt {a} frei. {c}", a = gb(free), c = cost(k)));
            }
        });
        let size_width = if k == Kind::OfflineCopies && library::preview::offline_limit_bytes().is_some() { 140.0 } else { SIZE_W };
        let size = ui.allocate_ui_with_layout(egui::vec2(size_width, 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_min_width(SIZE_W);
            if let Some(s) = snap {
                let text = if k == Kind::OfflineCopies {
                    library::preview::offline_limit_bytes().map_or_else(|| gb(s.usage.of(k)), |limit| crate::trf!("{a} von {b}", a = gb(s.usage.of(k)), b = gb(limit)))
                } else { gb(s.usage.of(k)) };
                ui.label(egui::RichText::new(text).color(lr::TEXT_DIM()));
            }
        });
        if k == Kind::OfflineCopies {
            if let (Some(s), Some(limit)) = (snap, library::preview::offline_limit_bytes()) {
                if s.usage.of(k) > limit {
                    lr::hover_tip(ui, &size.response, &crate::trf!("Grenze überschritten · {a} auf nicht erreichbaren Laufwerken", a = gb(s.usage.offline_unreachable)));
                }
            }
        }
        if spec.clear == Clear::No && snap.is_some() {
            lr::hover_tip(ui, &size.response, kept(k));
        }
        // the bar fills the rest of the row (share of the sum)
        // fixed width: the bars of all rows start and end in the same place
        let w = (ui.available_width() - 12.0).clamp(24.0, 280.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 24.0), egui::Sense::hover());
        match snap {
            Some(s) => {
                let track = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), 4.0));
                ui.painter().rect_filled(track, 0.0, lr::gray(0x2c));
                let share = if s.usage.total() > 0 { s.usage.of(k) as f32 / s.usage.total() as f32 } else { 0.0 };
                if share > 0.0 {
                    let mut fill = track;
                    fill.set_width((track.width() * share).max(1.0));
                    ui.painter().rect_filled(fill, 0.0, lr::gray(0x8a));
                }
            }
            None => {
                ui.painter().text(rect.right_center(), egui::Align2::RIGHT_CENTER, crate::tr("wird gezählt …"), egui::FontId::proportional(lr::UI_SIZE - 1.5), lr::TEXT_DIM());
            }
        }
    });
    if let Some(text) = offline_over_limit_line(k, snap) {
        ui.add(egui::Label::new(egui::RichText::new(text).small().color(lr::STATE_WARN())).wrap());
        ui.add_space(2.0);
    }
}

/// Visible short line under the offline copies: over the limit, and what is left cannot be trimmed because it
/// belongs to drives that are not connected (details stay in the tooltip of the size).
fn offline_over_limit_line(k: Kind, snap: Option<&Snapshot>) -> Option<&'static str> {
    let (s, limit) = (snap?, library::preview::offline_limit_bytes()?);
    let used = s.usage.of(k);
    (k == Kind::OfflineCopies && used > limit && s.usage.offline_unreachable > 0 && used.saturating_sub(s.usage.offline_unreachable) <= limit)
        .then(|| crate::tr("Überschritten, Laufwerk fehlt"))
}

/// Text of the confirmation (matches the kind and its freed size). `with_unreachable`: the box of the offline copies.
fn ask_hint(k: Kind, free: u64, with_unreachable: bool) -> String {
    match k {
        Kind::OfflineCopies if with_unreachable => crate::trf!("Gibt {a} frei. Alle Offline-Kopien werden gelöscht und bei Bedarf neu erzeugt.", a = gb(free)),
        _ => crate::trf!("Gibt {a} frei. {c}", a = gb(free), c = cost(k)),
    }
}

/// Label of the destructive button of the confirmation (matches the kind).
fn delete_label(k: Kind) -> &'static str {
    match k {
        Kind::OfflineCopies => "Offline-Kopien löschen",
        _ => "Leeren",
    }
}

/// The confirmation of the offline copies (or another kind that asks first): a dialog with the destructive button
/// of all confirmations (`dialog::Buttons::destructive`).
fn ask_window(ctx: &egui::Context, k: Kind, snap: Option<&Snapshot>) {
    let with_unreachable = k == Kind::OfflineCopies && ASK_UNREACHABLE.load(Ordering::SeqCst);
    let free = snap.map_or(0, |s| if with_unreachable { s.usage.of(k) } else { s.usage.clearable_of(k) });
    let answer = crate::dialog::show(
        ctx,
        "storage-clear",
        k.spec().name,
        crate::dialog::WIDTH,
        |ui| {
            crate::dialog::text(ui, &ask_hint(k, free, with_unreachable));
            if k == Kind::OfflineCopies {
                let mut on = with_unreachable;
                if lr::checkbox(ui, &mut on, crate::tr("Auch Kopien nicht verbundener Laufwerke")).changed() {
                    ASK_UNREACHABLE.store(on, Ordering::SeqCst);
                }
                if on {
                    crate::dialog::warning(ui, crate::tr("Diese Fotos zeigen kein Bild, bis das Laufwerk wieder verbunden ist."));
                }
            }
        },
        crate::dialog::Buttons::destructive(crate::tr(delete_label(k)), free > 0 && !busy()),
    );
    match answer {
        crate::dialog::Answer::Open => {}
        crate::dialog::Answer::Cancel => close_ask(),
        crate::dialog::Answer::Primary => start_clear(k, with_unreachable),
    }
}

/// Test hook: open a confirmation / empty a kind after a delay.
fn run_test_hook(snap: Option<&Snapshot>) {
    let h = test_hook();
    let since = SHOWN.lock().unwrap().get_or_insert_with(Instant::now).elapsed().as_secs_f64();
    if let Some(k) = h.ask {
        static ASKED: std::sync::Once = std::sync::Once::new();
        ASKED.call_once(|| {
            open_ask(k);
            ASK_UNREACHABLE.store(h.ask_unreachable, Ordering::SeqCst);
        });
    }
    if let Some((k, at)) = h.clear {
        static DONE: AtomicBool = AtomicBool::new(false);
        if since >= at && snap.is_some() && !DONE.swap(true, Ordering::SeqCst) {
            start_clear(k, h.ask_unreachable);
        }
    }
}

/// Group "Speicherplatz": sum, free space, one row per kind, pauses, running work.
pub(super) fn overview(ui: &mut egui::Ui) {
    let snap = snapshot(ui);
    run_test_hook(snap.as_ref());
    let known = known_places();
    group(ui, crate::tr("Speicherplatz"), |ui| {
        super::cache_location_ui::row_and_windows(ui);
        separator(ui);
        row(ui, crate::tr("Belegt"), None, |ui| {
            crate::help::info(ui, "prefs-speicherplatz", "Speicherplatz", &crate::help::STORAGE);
            match snap.as_ref().filter(|s| s.complete) {
                Some(s) => {
                    let free = s.usage.free.unwrap_or(0);
                    let signal = if free < 10_000_000_000 { Signal::Red } else if free < 20_000_000_000 { Signal::Yellow } else { Signal::Green };
                    let text = match s.usage.volume {
                        Some(v) => crate::trf!("{a} · frei {f} von {v}", a = gb(s.usage.total()), f = gb(free), v = gb(v)),
                        None => crate::trf!("{a} · frei {f}", a = gb(s.usage.total()), f = gb(free)),
                    };
                    value(ui, &text, signal);
                }
                None => determining(ui),
            }
        });
        let ask = *ASK.lock().unwrap();
        for spec in su::KINDS.iter().filter(|s| cfg!(target_os = "macos") || s.kind != Kind::ApplePhotos) {
            separator(ui);
            let folder = known.as_ref().and_then(|p| p.folder(spec.kind));
            kind_row(ui, spec, snap.as_ref(), folder.as_deref());
            if ask == Some(spec.kind) {
                ask_window(ui.ctx(), spec.kind, snap.as_ref());
            }
        }
        // what runs now, and why nothing is written
        let clearing = *CLEARING.lock().unwrap();
        if let Some((k, since)) = clearing {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
            crate::dialog::pending(ui, &crate::trf!("{n} werden geleert … ({s} s)", n = crate::tr(k.spec().name), s = since.elapsed().as_secs()));
        } else if let Some((manual, done, plan)) = super::cache_limit_ui::progress() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
            let text = if manual {
                crate::trf!("Bereinigt den Cache: {a} von {b}", a = gb(done), b = gb(plan))
            } else {
                crate::trf!("Räumt auf, weil die Obergrenze überschritten ist: {a} von {b}", a = gb(done), b = gb(plan))
            };
            crate::dialog::pending(ui, &text);
        } else {
            let last = CLEARED.lock().unwrap().clone();
            if !last.is_empty() {
                dialog_hint_small(ui, &last);
            }
        }
        if let Some(s) = &snap {
            let free = gb(s.usage.free.unwrap_or(0));
            if s.previews_paused {
                hint_yellow(ui, &crate::trf!("Vorschauen pausiert: nur noch {f} frei, neue entstehen erst wieder ab {m}. Es wird nichts gelöscht.", f = free, m = gb(s.min_free)));
            }
            if s.foveon_paused {
                hint_yellow(ui, &crate::trf!("Zwischenspeicher pausiert: nur noch {f} frei.", f = free));
            }
        }
    });
}

static PLACES: std::sync::OnceLock<Mutex<Option<su::Places>>> = std::sync::OnceLock::new();

/// Group "Obergrenze des Caches": the choice, what counts towards it, trimming by hand.
pub(super) fn limit_group(ui: &mut egui::Ui) {
    let snap = snapshot(ui);
    let cache = PREVIEW_CACHE.lock().unwrap().clone();
    let volume = snap.as_ref().and_then(|s| s.usage.volume);
    let chosen = limit::chosen();
    let in_force = limit::bytes_of(chosen, volume);
    group(ui, crate::tr("Obergrenze des Caches"), |ui| {
        // the six segments need the room of the fixed name column (row_wide), else they shrink without padding
        row_wide(ui, crate::tr("Obergrenze"), |ui| {
            crate::help::info(ui, "prefs-cachegrenze", "Obergrenze des Caches", &crate::help::CACHE_LIMIT);
            const AUTO: u32 = u32::MAX;
            let mut g = match chosen {
                limit::Limit::Auto => AUTO,
                limit::Limit::Unlimited => 0,
                limit::Limit::Gb(g) => g as u32,
            };
            let auto = crate::trf!("Auto ({g} GB)", g = limit::auto_gb(volume));
            let labels: Vec<(u32, String)> = vec![(AUTO, auto), (10, "10 GB".into()), (20, "20 GB".into()), (50, "50 GB".into()), (100, "100 GB".into()), (0, crate::tr("Unbegrenzt").to_string())];
            let opts: Vec<(u32, &str)> = labels.iter().map(|(v, l)| (*v, l.as_str())).collect();
            if lr::segmented_pad(ui, &mut g, &opts, 6.0) {
                limit::choose(match g {
                    AUTO => limit::Limit::Auto,
                    0 => limit::Limit::Unlimited,
                    g => limit::Limit::Gb(g as u64),
                });
                CONFIRM_TRIM.store(false, Ordering::SeqCst);
                recount();
            }
        });
        separator(ui);
        row(ui, crate::tr("Zählt zur Obergrenze"), None, |ui| match (&snap, in_force) {
            (Some(s), Some(l)) => {
                let r = ui.label(egui::RichText::new(crate::trf!("{a} von {b}", a = gb(s.usage.limited()), b = gb(l))).color(lr::TEXT_DIM()));
                lr::hover_tip(ui, &r, crate::tr("Vorschauen (auch mit Entwicklung, auch von verbundenen externen Laufwerken), Diashow-Bilder von Fotos auf diesem Mac und Zwischenspeicher. Offline-Kopien anderer Laufwerke zählen nicht; Vorschauen nicht erreichbarer Fotos werden nie gekürzt."));
                let over = s.usage.limited() > l;
                let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, if over { lr::STATE_WARN() } else { lr::STATE_OK() });
            }
            (Some(s), None) => value(ui, &gb(s.usage.limited()), Signal::Gray),
            (None, _) => determining(ui),
        });
        separator(ui);
        let running = super::cache_limit_ui::progress();
        if CONFIRM_TRIM.load(Ordering::SeqCst) && in_force.is_some() {
            let plan = snap.as_ref().map_or(0, |s| s.plan_manual);
            row(ui, crate::tr("Vorschau-Cache bereinigen"), None, |ui| {
                if ui.add_enabled_ui(plan > 0 && running.is_none(), |ui| lr::secondary_button(ui, None, "Bereinigen")).inner.clicked() {
                    CONFIRM_TRIM.store(false, Ordering::SeqCst);
                    if let Some(c) = &cache {
                        super::cache_limit_ui::trim_now(c.clone());
                    }
                }
                if lr::secondary_button(ui, None, "Abbrechen").clicked() {
                    CONFIRM_TRIM.store(false, Ordering::SeqCst);
                }
            });
            let text = if plan == 0 {
                crate::tr("Es gibt nichts zu entfernen.").to_string()
            } else {
                crate::trf!("Es werden etwa {a} entfernt: die ältesten Zwischenspeicher und die am längsten nicht angesehenen Vorschauen erreichbarer Fotos. Sie entstehen bei Bedarf neu. Offline-Kopien anderer Laufwerke und Vorschauen nicht erreichbarer Fotos bleiben.", a = gb(plan))
            };
            dialog_hint_small(ui, &text);
            if plan > 0 && snap.as_ref().is_some_and(|s| !s.reaches) {
                hint_yellow(ui, &crate::tr("Die Obergrenze wird dadurch nicht erreicht: der Rest ist geschützt oder erst kürzlich benutzt."));
            }
        } else {
            row(ui, crate::tr("Vorschau-Cache bereinigen"), None, |ui| {
                let can = running.is_none() && cache.is_some() && snap.as_ref().is_some_and(|s| s.plan_manual > 0);
                let reason = in_force.is_none().then_some(crate::tr("Zuerst eine Obergrenze wählen"));
                let r = lr::locked(ui, reason, |ui| ui.add_enabled_ui(can, |ui| lr::secondary_button(ui, None, "Jetzt bereinigen …")).inner);
                if r.clicked() && reason.is_none() {
                    CONFIRM_TRIM.store(true, Ordering::SeqCst);
                }
            });
            let last = super::cache_limit_ui::last();
            if running.is_none() && !last.is_empty() {
                dialog_hint_small(ui, &last);
            }
            if in_force.is_some() && running.is_none() {
                if let Some(s) = snap.as_ref().filter(|s| s.plan_auto > 0) {
                    dialog_hint_small(ui, &crate::trf!("Über der Obergrenze: etwa {a} werden im Hintergrund entfernt, sobald der Mac nichts anderes tut.", a = gb(s.plan_auto)));
                    if !s.reaches {
                        hint_yellow(ui, &crate::tr("Die Obergrenze wird dadurch nicht erreicht: der Rest ist geschützt oder erst kürzlich benutzt."));
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot_of(bytes: u64) -> Snapshot {
        let mut usage = su::Usage::default();
        usage.bytes = [bytes; su::KINDS.len()];
        usage.clearable = [bytes / 2; su::KINDS.len()];
        Snapshot { usage, plan_auto: 7, plan_manual: 9, reaches: false, ready: [true; su::KINDS.len()], complete: true, previews_paused: true, min_free: 1, foveon_paused: true }
    }

    #[test]
    fn the_confirmation_fits_each_kind() {
        let gib = 5_000_000;
        for spec in su::KINDS.iter().filter(|s| s.clear != Clear::No) {
            let (hint, label) = (ask_hint(spec.kind, gib, false), delete_label(spec.kind));
            assert!(hint.contains(&gb(gib)), "{}: size missing in {hint}", spec.id);
            let offline = hint.contains("Offline-Kopien");
            assert_eq!(offline, spec.kind == Kind::OfflineCopies, "{}: {hint}", spec.id);
            assert_eq!(label == "Offline-Kopien löschen", spec.kind == Kind::OfflineCopies, "{}", spec.id);
            assert_eq!(hint, format!("Gibt {} frei. {}", gb(gib), cost(spec.kind)), "{}", spec.id);
        }
        // the box takes the copies of drives that are not connected: the text says all of them
        let all = ask_hint(Kind::OfflineCopies, gib, true);
        assert!(all.contains("Alle Offline-Kopien") && !all.contains("bleiben"), "{all}");
    }

    /// The box of the offline confirmation starts unticked on every opening and does not stay ticked after cancelling
    /// or emptying.
    #[test]
    fn the_unreachable_box_never_stays_ticked() {
        open_ask(Kind::OfflineCopies);
        ASK_UNREACHABLE.store(true, Ordering::SeqCst);
        close_ask(); // "Abbrechen"
        assert!(!ASK_UNREACHABLE.load(Ordering::SeqCst) && ASK.lock().unwrap().is_none());
        ASK_UNREACHABLE.store(true, Ordering::SeqCst);
        open_ask(Kind::OfflineCopies); // opened again
        assert!(!ASK_UNREACHABLE.load(Ordering::SeqCst));
        ASK_UNREACHABLE.store(true, Ordering::SeqCst);
        close_ask(); // what `start_clear` does after reading the box
        assert!(!ASK_UNREACHABLE.load(Ordering::SeqCst));
    }

    #[test]
    fn a_running_count_keeps_the_old_values_of_the_other_kinds() {
        let mut current = snapshot_of(100);
        let fresh = snapshot_of(5).usage;
        current.take_kind(Kind::Intermediates, &fresh);
        for spec in su::KINDS.iter() {
            let (b, c) = (current.usage.of(spec.kind), current.usage.clearable_of(spec.kind));
            if spec.kind == Kind::Intermediates { assert_eq!((b, c), (5, 2)); } else { assert_eq!((b, c), (100, 50), "{}", spec.id); }
        }
        assert!(current.complete && current.ready.iter().all(|r| *r));
        assert_eq!((current.plan_auto, current.plan_manual, current.reaches, current.previews_paused, current.foveon_paused), (7, 9, false, true, true));
        // a first count: only the finished kind is ready
        let mut first = Snapshot { ready: [false; su::KINDS.len()], complete: false, ..snapshot_of(0) };
        first.take_kind(Kind::SmallPreviews, &fresh);
        assert_eq!(first.ready.iter().filter(|r| **r).count(), 1);
        assert!(first.ready[Kind::SmallPreviews.index()] && !first.complete);
    }
}
