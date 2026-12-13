//! Settings → Storage → "Speicherplatz": what the app keeps on disk per kind (one row each: name, thin bar, size,
//! "Leeren", show in the file manager), the sum and the free space, pauses for lack of space, the cache limit and
//! trimming by hand. The kinds, counting and emptying live in `library::storage_usage`; the limit in
//! `library::cache_limit`, its trimming in `prefs_cache.rs`.
//!
//! Counting runs in a background thread (QoS background), at most every 20 s while the page is shown; the rows keep
//! their place and show "wird gezählt …" until the first count is there.
//!
//! Test hook (with `GRAINEO_DATA_DIR`): `GRAINEO_STORAGE_TEST="delay=<ms>;ask=<kind>;clear=<kind>@<s>"` delays each
//! count, opens the confirmation of a kind, or empties a kind (as after the click and the confirmation) s seconds after
//! the page is first shown. Kind ids: `library::storage_usage::KINDS` (`small`, `large`, `offline`, …).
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
    /// the preview store does not write (free space below its minimum)
    previews_paused: bool,
    min_free: u64,
    /// the store of the Sigma bases does not write
    foveon_paused: bool,
}

static SNAPSHOT: Mutex<Option<(Snapshot, Instant)>> = Mutex::new(None);
static COUNTING: AtomicBool = AtomicBool::new(false);
/// confirmation open for this kind
static ASK: Mutex<Option<Kind>> = Mutex::new(None);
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
    let backups = library::db::Db::standard()
        .map(|db| {
            let mut v = vec![library::backup::target(&db)];
            v.extend(library::backup::second_target(&db).filter(|t| t.is_dir()));
            v
        })
        .unwrap_or_default();
    su::Places::standard(develop::diskcache::dir(), rawdev::merged::cache_dir(), library::apple_originals::cache(), backups)
}

/// Count again soon (after emptying or trimming); the old values stay on screen until then.
pub(super) fn recount() {
    if let Some(s) = SNAPSHOT.lock().unwrap().as_mut() {
        s.1 = Instant::now() - Duration::from_secs(3600);
    }
}

#[derive(Default)]
struct TestHook {
    delay_ms: u64,
    ask: Option<Kind>,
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

/// The last count; starts counting in the background when there is none or it is older than 20 s.
fn snapshot(ui: &egui::Ui) -> Option<Snapshot> {
    let s = SNAPSHOT.lock().unwrap().clone();
    let stale = s.as_ref().is_none_or(|s| s.1.elapsed() > Duration::from_secs(20));
    if stale && !COUNTING.swap(true, Ordering::SeqCst) {
        let cache = PREVIEW_CACHE.lock().unwrap().clone();
        sysdirs::thread::spawn(move || {
            pools::platform::background_priority();
            let delay = test_hook().delay_ms;
            if delay > 0 {
                sysdirs::thread::sleep(Duration::from_millis(delay));
            }
            let usage = su::count(&places(), cache.as_deref());
            let (plan_auto, plan_manual, reaches) = cache.as_deref().map_or((0, 0, true), |c| super::cache_limit_ui::plans(c, &usage));
            let min_free = cache.as_deref().map_or(0, |c| c.min_free);
            let snap = Snapshot {
                previews_paused: cache.is_some() && usage.free.is_some_and(|f| f < min_free),
                min_free,
                foveon_paused: develop::diskcache::paused(),
                usage,
                plan_auto,
                plan_manual,
                reaches,
            };
            *SNAPSHOT.lock().unwrap() = Some((snap, Instant::now()));
            COUNTING.store(false, Ordering::SeqCst);
        });
    }
    if stale || COUNTING.load(Ordering::SeqCst) {
        ui.ctx().request_repaint_after(Duration::from_millis(300));
    }
    s.map(|s| s.0)
}

/// What emptying a kind costs (tooltip of "Leeren").
fn cost(k: Kind) -> &'static str {
    match k {
        Kind::SmallPreviews => crate::tr("Entstehen im Hintergrund neu; die Vorschauen von Fotos auf anderen Laufwerken bleiben."),
        Kind::LargePreviews => crate::tr("Diashow und große Ansicht rechnen sie bei Bedarf neu."),
        Kind::OfflineCopies => crate::tr("Fotos auf nicht verbundenen Laufwerken sind danach nicht mehr groß zu sehen."),
        Kind::FoveonBases => crate::tr("Sigma-Fotos öffnen danach einmal langsamer."),
        Kind::Merges => crate::tr("HDR-Fotos bleiben; ihr Bild wird beim Öffnen aus den Quellen neu berechnet"),
        Kind::ApplePhotos => crate::tr("In Apple Fotos ändert sich nichts; Originale werden beim Bearbeiten neu geladen."),
        _ => "",
    }
}

/// Why a kind cannot be emptied here (tooltip of the size).
fn kept(k: Kind) -> &'static str {
    match k {
        Kind::DevelopedPreviews => crate::tr("Zeigen deine Entwicklung im Raster; neu rechnen unter „Entwickelte Vorschauen“"),
        Kind::Other => crate::tr("Für Duplikat- und Gesichtssuche"),
        Kind::Modules => crate::tr("Verwalten unter Einstellungen → Module"),
        Kind::Logs => crate::tr("Für Fehlerberichte"),
        Kind::Backups => crate::tr("Sicherungen werden hier nie gelöscht"),
        Kind::Library => crate::tr("Bewertungen, Stichwörter und Bearbeitungen; wird hier nie geleert"),
        _ => "",
    }
}

/// Empty a kind (in the calling thread). Returns the bytes freed.
fn clear(k: Kind) -> u64 {
    let cache = PREVIEW_CACHE.lock().unwrap().clone();
    match k {
        Kind::SmallPreviews | Kind::LargePreviews | Kind::OfflineCopies => cache.map_or(0, |c| su::clear_previews(&c, k)),
        Kind::FoveonBases => {
            let (b, _) = develop::diskcache::stats();
            develop::diskcache::clear();
            b.saturating_sub(develop::diskcache::stats().0)
        }
        Kind::Merges => rawdev::merged::clear_cache(),
        Kind::ApplePhotos => su::clear_folder(&library::apple_originals::cache()),
        _ => 0,
    }
}

fn start_clear(k: Kind) {
    let mut c = CLEARING.lock().unwrap();
    if c.is_some() {
        return;
    }
    *c = Some((k, Instant::now()));
    *ASK.lock().unwrap() = None;
    sysdirs::thread::spawn(move || {
        pools::platform::background_priority();
        let freed = clear(k);
        crate::log(&format!("storage: {} emptied by hand, {freed} bytes", k.spec().id));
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
            let free = snap.map_or(0, |s| s.usage.clearable_of(k));
            let blocked = busy() || (k == Kind::Merges && rawdev::merged::other_library());
            let label = if spec.clear == Clear::Ask { "Leeren …" } else { "Leeren" };
            let resp = ui.add_enabled_ui(free > 0 && !blocked, |ui| lr::secondary_button(ui, None, label)).inner;
            if resp.clicked() {
                if spec.clear == Clear::Ask {
                    *ASK.lock().unwrap() = Some(k);
                } else {
                    start_clear(k);
                }
            }
            let tip = if busy() { crate::tr("Gesperrt, solange aufgeräumt wird").to_string() } else { crate::trf!("Gibt {a} frei. {c}", a = gb(free), c = cost(k)) };
            lr::hover_tip(ui, &resp, &tip);
        });
        let size = ui.allocate_ui_with_layout(egui::vec2(SIZE_W, 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_min_width(SIZE_W);
            if let Some(s) = snap {
                ui.label(egui::RichText::new(gb(s.usage.of(k))).color(lr::TEXT_DIM()));
            }
        });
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
}

/// The confirmation below the offline copies (or another kind that asks first).
fn ask_rows(ui: &mut egui::Ui, k: Kind, snap: Option<&Snapshot>) {
    let free = snap.map_or(0, |s| s.usage.clearable_of(k));
    dialog_hint_small(ui, &crate::trf!("Gibt {a} frei. Fotos auf nicht verbundenen Laufwerken sind danach nicht mehr groß zu sehen, bis das Laufwerk wieder verbunden ist; dann entstehen die Offline-Kopien im Hintergrund neu. Originale und Bearbeitungen bleiben.", a = gb(free)));
    actions(ui, |ui| {
        let del = ui.add_enabled(free > 0 && !busy(), egui::Button::new(egui::RichText::new(crate::tr("Offline-Kopien löschen")).color(crate::lr::ui_accent(Color32::from_rgb(0xe0, 0x6c, 0x5a)))));
        if del.clicked() {
            start_clear(k);
        }
        if lr::secondary_button(ui, None, "Abbrechen").clicked() {
            *ASK.lock().unwrap() = None;
        }
    });
}

/// Test hook: open a confirmation / empty a kind after a delay.
fn run_test_hook(snap: Option<&Snapshot>) {
    let h = test_hook();
    let since = SHOWN.lock().unwrap().get_or_insert_with(Instant::now).elapsed().as_secs_f64();
    if let Some(k) = h.ask {
        static ASKED: std::sync::Once = std::sync::Once::new();
        ASKED.call_once(|| *ASK.lock().unwrap() = Some(k));
    }
    if let Some((k, at)) = h.clear {
        static DONE: AtomicBool = AtomicBool::new(false);
        if since >= at && snap.is_some() && !DONE.swap(true, Ordering::SeqCst) {
            start_clear(k);
        }
    }
}

/// Group "Speicherplatz": sum, free space, one row per kind, pauses, running work.
pub(super) fn overview(ui: &mut egui::Ui) {
    let snap = snapshot(ui);
    run_test_hook(snap.as_ref());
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
    group(ui, crate::tr("Speicherplatz"), |ui| {
        row(ui, crate::tr("Belegt"), None, |ui| {
            crate::help::info(ui, "prefs-speicherplatz", "Speicherplatz", &crate::help::STORAGE);
            match &snap {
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
                ask_rows(ui, spec.kind, snap.as_ref());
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
                hint_yellow(ui, &crate::trf!("Foveon-Zwischenspeicher pausiert: nur noch {f} frei.", f = free));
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
                lr::hover_tip(ui, &r, crate::tr("Was neu berechnet werden kann: Vorschauen von Fotos auf diesem Mac, Foveon- und HDR-Zwischenspeicher"));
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
                crate::trf!("Es werden etwa {a} entfernt: die ältesten Foveon- und HDR-Zwischenspeicher und die am längsten nicht angesehenen Vorschauen von Fotos auf diesem Mac. Sie werden bei Bedarf neu erzeugt; das kostet beim Blättern Rechenzeit, besonders bei Sigma Quattro. Originale, Bearbeitungen, Offline-Kopien und entwickelte Vorschauen bleiben.", a = gb(plan))
            };
            dialog_hint_small(ui, &text);
            if plan > 0 && snap.as_ref().is_some_and(|s| !s.reaches) {
                hint_yellow(ui, &crate::tr("Die Obergrenze wird dadurch nicht erreicht: der Rest ist geschützt oder erst kürzlich benutzt."));
            }
        } else {
            row(ui, crate::tr("Vorschau-Cache bereinigen"), None, |ui| {
                let can = in_force.is_some() && running.is_none() && cache.is_some() && snap.as_ref().is_some_and(|s| s.plan_manual > 0);
                let r = ui.add_enabled_ui(can, |ui| lr::secondary_button(ui, None, "Jetzt bereinigen …")).inner;
                if r.clicked() {
                    CONFIRM_TRIM.store(true, Ordering::SeqCst);
                }
                if in_force.is_none() {
                    lr::hover_tip(ui, &r, crate::tr("Zuerst eine Obergrenze wählen"));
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
