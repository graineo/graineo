//! Safe start after a crash of the whole computer while graineo computed on the graphics card, and quiet GPU warm-ups.
//!
//! Forum report (Windows, integrated Intel GPU): a blue screen without opening a photo, only menus clicked; another
//! Foveon program did the same on that computer. Without a photo, the GPU work of graineo is the window itself and
//! the warm-ups at the start (devices of the Sigma noise reduction and of the other RAW formats, their shaders
//! compiled ahead).
//!
//! **Start marker:** every start leaves `session-running.json` in the data folder (start time, whether the graphics
//! card may compute); a clean quit removes it. Is it still there at the next start, the computer has started again
//! since then (boot time later than the marker; on Windows also no orderly shutdown recorded since), and that session
//! computed on the graphics card, graineo starts with "Grafikkarte verwenden" switched off (saved like the setting)
//! and says so once, with a button to switch it back on.
//!
//! No endless fallback: a session without the graphics card never triggers it, and a program that only ended (crash,
//! force quit, update) neither – only a restart of the whole computer does. The window always draws with the graphics
//! card; this guard covers the computing paths and the warm-ups.
//! Only macOS and Windows: there an orderly shutdown either ends graineo cleanly (macOS asks every program to quit) or
//! is recorded by the system (Windows `ShutdownTime`); on Linux a shutdown simply ends the process.
//!
//! **Ended inside the driver:** the marker also notes while the driver opens the card or builds shaders (`card`, from
//! `pools::ending::watch`). A process that ends in that time can block the card for every program until the computer is
//! started anew (seen under Direct3D 12). graineo itself never ends there ([`end_card_work`], on every way it ends by
//! itself); is the note still there at the next start, it was ended from outside or the driver never came back, and under
//! Windows that one session computes on the processor ([`HELD`], the setting stays as it is) and says so, with the button
//! back to the card.
//!
//! **Warm-ups:** one after another on one thread at background priority, a few seconds after the start and only when
//! the graphics card may compute; skipped on an integrated Intel GPU under Windows (the device is then created by the
//! first photo that needs it, 1–2 s once per session) and with Direct3D 12: its compiler can take minutes for the whole
//! list, so there each path is built when a photo first needs it, one after another, while the processor computes.

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use eframe::egui_wgpu::wgpu;
use serde::{Deserialize, Serialize};

const MARKER: &str = "session-running.json";

/// The guard is active on these systems (see the module text).
const ACTIVE: bool = cfg!(any(windows, target_os = "macos"));

/// Seconds of tolerance between the boot time and the marker (Windows derives the boot time from the uptime).
const SLACK: u64 = 2;

/// The notice is due (set at the start, cleared by the dialog).
static NOTICE: AtomicBool = AtomicBool::new(false);
/// Why: the computer started again (false) or the window lost its graphics device twice within a day (true).
static NOTICE_LOST: AtomicBool = AtomicBool::new(false);
/// The previous session ended while the driver was opening the card or building shaders: this one computes on the
/// processor, until the user switches the card on again.
static HELD: AtomicBool = AtomicBool::new(false);

/// Does this session leave the card alone although the setting allows it?
pub fn held() -> bool {
    HELD.load(Ordering::Relaxed)
}

/// Who switched "Grafikkarte verwenden" off last (`user`, or `guard: …` with the reason), for the report.
const OFF_BY_KEY: &str = "gpuOffBy";

/// Who switched "Grafikkarte verwenden" off last (`None`: unknown, e.g. switched off before 1.9.1).
pub fn off_by() -> Option<String> {
    library::settings::value(OFF_BY_KEY).as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// Times of lost window devices (seconds since 1970), kept for a day.
const LOST_FILE: &str = "gpu-lost.json";
const DAY: u64 = 24 * 3600;

/// Times of lost devices within the day before `now`, `now` added. Pure for the test.
fn lost_times(mut times: Vec<u64>, now: u64) -> Vec<u64> {
    times.retain(|&t| t <= now && now - t < DAY);
    times.push(now);
    times
}

/// The window's device was lost (from `crash_log::check_device_lost`): remember the time; a second loss within a day
/// switches "Grafikkarte verwenden" off and the next start says so. Returns the earlier losses of that day.
pub fn note_device_lost(now: u64) -> Vec<u64> {
    let path = crate::app_file(LOST_FILE);
    let before: Vec<u64> = path.as_ref().and_then(|p| sysdirs::vfs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let times = lost_times(before, now);
    if let (Some(p), Ok(json)) = (path, serde_json::to_vec(&times)) {
        let _ = sysdirs::vfs::write(p, json);
    }
    if times.len() >= 2 && gpu_on() {
        library::settings::set("useGpu", serde_json::json!(false));
        library::settings::set(OFF_BY_KEY, serde_json::json!("guard: the window lost its graphics device twice within a day"));
        library::settings::set("gpuOffAfterLostDevice", serde_json::json!(true));
        crate::crash_log::start_note("gpu guard: second lost device within a day, graphics card computing switched off");
    }
    times[..times.len() - 1].to_vec()
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marker {
    /// start of the session, seconds since 1970
    pub started: u64,
    /// the graphics card was allowed to compute in this session (at the start or later)
    pub gpu: bool,
    /// the driver is opening the card or building shaders right now
    #[serde(default)]
    pub card: bool,
}

/// Did the computer go down while the session of `marker` computed on the graphics card? `boot`: start of the system
/// now running; `clean_shutdown`: last orderly shutdown or restart the system recorded (Windows), if known.
pub fn system_crashed_with_gpu(marker: Option<Marker>, boot: Option<u64>, clean_shutdown: Option<u64>) -> bool {
    let (Some(m), Some(boot)) = (marker, boot) else { return false };
    m.gpu && boot > m.started + SLACK && !clean_shutdown.is_some_and(|c| c >= m.started)
}

fn now() -> u64 {
    sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn marker_path() -> Option<std::path::PathBuf> {
    crate::app_file(MARKER)
}

/// The marker of this session and whether graineo is quitting in order.
static CURRENT: std::sync::Mutex<Option<(Marker, bool)>> = std::sync::Mutex::new(None);

/// Changes the marker of this session and brings the file in line: gone once graineo quits in order and the driver is
/// empty.
fn update_marker(change: impl FnOnce(&mut Marker, &mut bool)) {
    let mut current = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    let (Some((m, quitting)), Some(p)) = (current.as_mut(), marker_path()) else { return };
    change(m, quitting);
    if *quitting && !m.card {
        let _ = sysdirs::vfs::remove_file(p);
    } else if let Ok(json) = serde_json::to_vec(m) {
        let _ = sysdirs::vfs::write(p, json);
    }
}

/// Before the process ends, on every way it ends by itself: no new work enters the graphics driver, what is in it comes to
/// its end (20 s at most, usually at once; the window is gone meanwhile).
pub fn end_card_work() {
    if pools::ending::finish(pools::ending::PATIENCE) {
        crate::crash_log::start_note("graphics driver left in order");
    } else {
        crate::crash_log::start_note("the graphics driver did not come back, the process ends inside it");
    }
}

/// May the graphics card compute (setting, `GRAINEO_GPU=0`, not without graphics card)?
fn gpu_on() -> bool {
    crate::prefs::gpu_setting() && engine::env::var("GRAINEO_GPU").as_deref() != Ok("0") && !pools::software_render()
}

/// Test hook (only with `GRAINEO_DATA_DIR`): `GRAINEO_TEST_BOOT_TIME=<seconds since 1970>|now` pretends the system
/// started then (`now`: just now, i.e. after every earlier marker).
fn test_boot_time() -> Option<u64> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    match engine::env::var("GRAINEO_TEST_BOOT_TIME").ok()?.trim() {
        "now" => Some(now()),
        v => v.parse().ok(),
    }
}

/// At the start, before the window: read the marker of the previous session, fall back to the processor after a
/// crash of the computer, and leave the marker of this session.
pub fn at_start() {
    if !ACTIVE {
        return;
    }
    let previous = marker_path().and_then(|p| sysdirs::vfs::read(p).ok()).and_then(|b| serde_json::from_slice::<Marker>(&b).ok());
    let boot = test_boot_time().or_else(library::platform::boot_time);
    if system_crashed_with_gpu(previous, boot, library::platform::last_clean_shutdown()) {
        engine::log(&format!("gpu guard: the computer started again (boot {boot:?}) after the session of {:?} that computed on the graphics card; this session computes on the processor", previous.map(|m| m.started)));
        library::settings::set("useGpu", serde_json::json!(false));
        library::settings::set(OFF_BY_KEY, serde_json::json!("guard: the computer started again after a session that computed on the graphics card"));
        NOTICE.store(true, Ordering::Relaxed);
    }
    // test hook (only with `GRAINEO_DATA_DIR`): `GRAINEO_TEST_CARD_NOTE=1` answers the note also outside Windows
    let answers = cfg!(windows) || (engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_TEST_CARD_NOTE").is_some());
    if answers && !NOTICE.load(Ordering::Relaxed) && previous.is_some_and(|m| m.card) && gpu_on() {
        crate::crash_log::start_note("gpu guard: the previous session ended inside the graphics driver; this session computes on the processor");
        HELD.store(true, Ordering::Relaxed);
        NOTICE.store(true, Ordering::Relaxed);
    }
    if library::settings::value("gpuOffAfterLostDevice").as_bool() == Some(true) {
        library::settings::set("gpuOffAfterLostDevice", serde_json::json!(false));
        NOTICE.store(true, Ordering::Relaxed);
        NOTICE_LOST.store(true, Ordering::Relaxed);
    }
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some((Marker { started: now(), gpu: gpu_on(), card: false }, false));
    update_marker(|_, _| ());
    pools::ending::watch(|inside| update_marker(|m, _| m.card = inside));
}

/// Clean quit: the session ended in order.
pub fn at_quit() {
    update_marker(|_, quitting| *quitting = true);
}

/// The setting "Grafikkarte verwenden" changed while running: save, apply, and note in the marker that this session
/// may compute on the graphics card (a later crash of the computer then counts).
pub fn set_gpu(on: bool) {
    HELD.store(false, Ordering::Relaxed);
    library::settings::set("useGpu", serde_json::json!(on));
    library::settings::set(OFF_BY_KEY, serde_json::json!(if on { "" } else { "user" }));
    crate::prefs::apply_gpu_setting();
    if ACTIVE && gpu_on() {
        update_marker(|m, _| m.gpu = true);
    }
}

/// The notice after the fallback, once (dialog with "Schließen" and "Grafikkarte wieder verwenden").
pub fn show_notice(ctx: &egui::Context) {
    if !NOTICE.load(Ordering::Relaxed) {
        return;
    }
    // without graphics card nothing computes on it anyway; the badge in the title bar says so (graphics_api)
    if crate::graphics_api::software_active() {
        NOTICE.store(false, Ordering::Relaxed);
        return;
    }
    let (answer, again) = crate::dialog::show_extra(
        ctx,
        "gpu-guard",
        crate::tr("graineo rechnet ohne Grafikkarte"),
        crate::dialog::WIDTH,
        |ui| {
            if NOTICE_LOST.load(Ordering::Relaxed) {
                crate::dialog::text(ui, crate::tr("Die Grafikkarte wurde zweimal an einem Tag zurückgesetzt, während graineo lief. Zur Sicherheit rechnet graineo jetzt nur auf dem Prozessor; das Fenster nutzt die Grafikkarte weiter."));
            } else if held() {
                crate::dialog::text(ui, crate::tr("Beim letzten Mal wurde graineo beendet, während der Grafiktreiber noch arbeitete. Dieses Mal rechnet graineo deshalb nur auf dem Prozessor. Nach einem Neustart des Rechners ist die Grafikkarte sicher wieder frei."));
            } else {
                crate::dialog::text(ui, crate::tr("Der Rechner wurde neu gestartet, während graineo lief (z. B. nach einem Bluescreen). Zur Sicherheit rechnet graineo jetzt nur auf dem Prozessor."));
            }
            crate::dialog::hint(ui, crate::tr("Einstellungen → Entwickeln → Leistung → Grafikkarte verwenden"));
        },
        crate::dialog::Buttons::close(),
        Some(crate::tr("Grafikkarte wieder verwenden")),
    );
    if again {
        set_gpu(true);
        engine::log("gpu guard: graphics card switched on again from the notice");
    }
    if again || answer != crate::dialog::Answer::Open {
        NOTICE.store(false, Ordering::Relaxed);
    }
}

/// Name and kind of the window's graphics adapter (from `photo_display::init`). The window and the computing devices
/// use the same card (the one chosen in the settings, see `gpu_adapter`), so this decides for the warm-ups too.
static WINDOW_ADAPTER: std::sync::OnceLock<(u32, bool, bool)> = std::sync::OnceLock::new();

/// Remember the window's adapter: vendor id, whether it is an integrated GPU, whether it is used through Direct3D 12.
pub fn note_window_adapter(info: &wgpu::AdapterInfo) {
    let _ = WINDOW_ADAPTER.set((info.vendor, info.device_type == wgpu::DeviceType::IntegratedGpu, info.backend == wgpu::Backend::Dx12));
}

/// Skip the warm-ups: integrated Intel GPU (PCI vendor 0x8086) under Windows, or Direct3D 12. Pure for the test.
fn skip_warm_up(windows: bool, vendor: u32, integrated: bool, direct3d: bool) -> bool {
    windows && (direct3d || integrated && vendor == 0x8086)
}

/// Format of the first photo opened in this session: its GPU paths are warmed first ([`pools::gpu_warm`]).
static FIRST_OPENED: std::sync::OnceLock<pools::WarmFormat> = std::sync::OnceLock::new();

/// Note the kind of a photo being opened (only the first one counts). Cheap; called on every photo change.
pub fn note_opened(kind: engine::image_kind::ImageKind) {
    use engine::image_kind::ImageKind;
    let format = match kind {
        ImageKind::Foveon => pools::WarmFormat::Sigma,
        ImageKind::Raw | ImageKind::Done => pools::WarmFormat::Mosaic,
        ImageKind::Other => return,
    };
    let _ = FIRST_OPENED.set(format);
}

/// Warm the GPU paths up (device, shaders, pipelines) so that the first photo is refined quickly: every path in the
/// list of [`pools::gpu_warm`], one after another on one thread, from the start on (while the splash stands), only
/// when the graphics card may compute. Never in the way of the user's own work: before each path the thread waits
/// while a photo is being opened or preloaded ([`warm_up_pause`]), and the paths of the first photo's format go next
/// as soon as one is opened ([`note_opened`]).
pub fn warm_up_later() {
    // the browser computes without a card (`pools::gpu_allowed`) and its interface module has no threads
    if cfg!(all(target_arch = "wasm32", target_os = "unknown")) {
        return;
    }
    develop::register_gpu_warm_up();
    rawdev::register_gpu_warm_up();
    masks::register_gpu_warm_up();
    focus::register_gpu_warm_up();
    let _ = sysdirs::thread::Builder::new().name("gpu-warm-up".into()).spawn(|| {
        pools::platform::background_priority();
        // its test jobs on the card go after every job a view or an export waits for (`pools::card`)
        pools::set_intent(pools::Intent::Idle);
        if let Some(&(vendor, integrated, direct3d)) = WINDOW_ADAPTER.get() {
            if skip_warm_up(cfg!(windows), vendor, integrated, direct3d) {
                engine::log("gpu warm-up: skipped (integrated Intel GPU under Windows, or Direct3D 12; each path is built by the first photo that needs it)");
                return;
            }
        }
        if !pools::gpu_allowed() {
            engine::log("gpu warm-up: skipped (graphics card switched off)");
            return;
        }
        crate::log("gpu warm-up: started");
        // The paths are one-time initialisations (`OnceLock`) that every GPU job of the photo on screen waits for
        // while they are being made; a waiting thread lends no priority to the one building them. At background
        // priority the build lands on the efficiency cores and, with the computer busy, took 46.8 s in
        // 1.9.0-test.1 while the photo on screen waited behind it (its wide-gamut job sat at the gate `RENDER_WIDE`
        // behind a job blocked in `rawdev::gpu::gpu()`). So they are made at the priority of near-future work, and
        // the thread goes back to the background afterwards.
        pools::platform::set_priority(pools::platform::Priority::Utility);
        let t = sysdirs::clock::Instant::now();
        let n = pools::gpu_warm::run(&|| FIRST_OPENED.get().copied(), &warm_up_pause);
        pools::platform::background_priority();
        crate::log(&format!("gpu warm-up: {n} paths in {:.1} s (first: {:?})", t.elapsed().as_secs_f64(), FIRST_OPENED.get()));
    });
}

/// Before each warm-up path: wait while the user's own work computes (a photo being opened or preloaded; at most
/// 20 s at a time, so that a hang elsewhere does not stop the warm-up). This replaces the former fixed 4 s delay at
/// the start: a photo opened at the start (or right after) gets processor and card first; the warm-up only finishes
/// the path it is building. Test aid `GRAINEO_GPU_WARM_DELAY_MS=<ms>` (with `GRAINEO_DATA_DIR`): this long a pause
/// before each path (splash screenshots of the progress line).
fn warm_up_pause() {
    static DELAY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let delay = *DELAY.get_or_init(|| {
        engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_GPU_WARM_DELAY_MS").ok()).and_then(|v| v.parse().ok()).unwrap_or(0)
    });
    if delay > 0 {
        sysdirs::thread::sleep(std::time::Duration::from_millis(delay));
    }
    let t = sysdirs::clock::Instant::now();
    while library::foreground::computing() && t.elapsed() < std::time::Duration::from_secs(20) {
        sysdirs::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(started: u64, gpu: bool) -> Option<Marker> {
        Some(Marker { started, gpu, card: false })
    }

    /// Only a restart of the whole computer after a session that computed on the graphics card counts.
    #[test]
    fn fallback_only_after_a_system_restart_with_gpu() {
        // clean quit (no marker), unknown boot time
        assert!(!system_crashed_with_gpu(None, Some(2_000), None));
        assert!(!system_crashed_with_gpu(m(1_000, true), None, None));
        // the computer kept running: the program only ended (crash, force quit, update)
        assert!(!system_crashed_with_gpu(m(1_000, true), Some(500), None));
        assert!(!system_crashed_with_gpu(m(1_000, true), Some(1_001), None), "within the tolerance of the boot time");
        // the computer started again after the session: blue screen, power cut, hard reset
        assert!(system_crashed_with_gpu(m(1_000, true), Some(1_300), None));
        // ... but the session computed on the processor only: no fallback (no endless fallback either)
        assert!(!system_crashed_with_gpu(m(1_000, false), Some(1_300), None));
        // Windows recorded an orderly shutdown or restart after the start: not a crash
        assert!(!system_crashed_with_gpu(m(1_000, true), Some(1_300), Some(1_200)));
        // the last orderly shutdown was before the session: crash
        assert!(system_crashed_with_gpu(m(1_000, true), Some(1_300), Some(900)));
    }

    /// Losses older than a day are forgotten; the new one is added.
    #[test]
    fn lost_devices_counted_within_a_day() {
        assert_eq!(lost_times(vec![], 100_000), vec![100_000]);
        assert_eq!(lost_times(vec![100_000 - DAY - 1, 99_000], 100_000), vec![99_000, 100_000]);
    }

    #[test]
    fn marker_round_trip() {
        let a = Marker { started: 1_795_564_800, gpu: true, card: true };
        let b: Marker = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        assert_eq!(a, b);
        assert!(serde_json::from_slice::<Marker>(b"{").is_err(), "a damaged marker counts as none");
        assert!(!serde_json::from_slice::<Marker>(br#"{"started":1,"gpu":true}"#).unwrap().card, "the marker of an earlier version");
    }

    #[test]
    fn warm_up_skipped_on_integrated_intel_and_direct3d() {
        assert!(skip_warm_up(true, 0x8086, true, false));
        assert!(!skip_warm_up(true, 0x8086, false, false), "Intel Arc (discrete)");
        assert!(!skip_warm_up(true, 0x10de, false, false), "NVIDIA");
        assert!(!skip_warm_up(true, 0x1002, true, false), "AMD integrated");
        assert!(!skip_warm_up(false, 0x8086, true, false), "Intel Mac");
        assert!(skip_warm_up(true, 0x10de, false, true), "Direct3D 12 compiles for minutes");
    }
}
