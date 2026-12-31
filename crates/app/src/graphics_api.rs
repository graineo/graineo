//! Graphics interface of the window and the computing devices on Windows and Linux (Vulkan, Direct3D 12, OpenGL, or
//! no graphics card at all), and the automatic fallback when the graphics driver fails.
//!
//! Forum report (Windows, GeForce GTX 1050 with 2 GB, NVIDIA driver from 2022, Vulkan): several starts in a row ended
//! without any trace in the logs right after the start, before the window drew its first picture (a crash inside the
//! graphics driver ends the process without a Rust panic), and a running session ended with a lost device.
//!
//! **Setting** `graphicsApi` (Einstellungen → Entwickeln → Leistung → Grafikschnittstelle, Windows and Linux): `auto`
//! (default), `vulkan`, `dx12` (Windows), `gl`, `software`. The choice goes to wgpu as `WGPU_BACKEND` before anything
//! creates a GPU instance, so the window (egui-wgpu) and every computing device (develop, rawdev, masks, film) use the
//! same one.
//!
//! **Without a graphics card** (`software`, forum report: Intel UHD 620 with a driver from 2020 lost its Direct3D 12
//! device after every longer pause): the window draws with the system's software renderer – Direct3D 12 on WARP
//! (Windows), llvmpipe through lavapipe (Vulkan) or Mesa's OpenGL (Linux) – and nothing computes on the graphics card
//! (`pools::set_software_render`: no computing path opens a GPU device). The graphics driver is then only touched
//! while the adapters are listed at the start (wgpu opens and closes a device per adapter to read its capabilities);
//! nothing is drawn or computed with it. The top bar shows a struck-through graphics card ([`badge`]) whose card says
//! why, what it means and what helps. Not offered on macOS
//! (Metal has no software renderer).
//!
//! **A chosen interface that is not there** (`graphics_missing`): found before the window opens, this run goes the
//! automatic way.
//!
//! **Automatic fallback** (only `auto`): every start leaves `window-starting.json` until the window has drawn with
//! its device (`window_ready`). Is the marker still there at the next start, that start died inside the graphics
//! driver; a lost window device counts the same. Then the next start takes the next interface of the chain
//! (Windows: wgpu's own choice → Direct3D 12 → Vulkan → OpenGL → without graphics card; Linux: wgpu's own choice →
//! Vulkan → OpenGL → without graphics card), remembered in `graphicsApiAuto`. The interface wgpu chose by itself is
//! skipped (`graphicsApiAutoSkip`): wgpu 30 often takes Direct3D 12 on its own (forum report, Intel UHD 620), and
//! "moving on" to Direct3D 12 after a loss there changed nothing. Each loss moves on by exactly one step, without a
//! counter per day; the step stays until the setting is changed. The chain ends with the software renderer: a
//! further loss there moves nothing on, and the self-restart after a lost device (`crash_log`) happens at most once
//! in two minutes, so there is no restart loop. Reaching the end is said once in the list of activities
//! ([`take_software_notice`]), not in a dialog.
//!
//! **Mesa NVK on older NVIDIA cards** (Linux, forum report: Quadro M2000M, Maxwell, NVK's shader compiler aborted)
//! is handled before this chain: the adapter rule of `gpu_adapter` / `pools::adapter_select` lets the window take
//! another adapter, or Mesa's OpenGL driver of the card when there is no other (the first step that would otherwise
//! take two crashed starts to reach), and keeps the computations on the processor. Only when OpenGL also runs on NVK
//! (Zink) the window still tries NVK, and this chain moves on as for any driver crash.
//!
//! **Variables set for wgpu** (`WGPU_BACKEND`, Mesa's on Linux) are named in `GRAINEO_INTERNAL_GPU_ENV`; a graineo
//! started by this one (self-restart after a lost device, update, backup view) removes them first, so it takes its
//! own step of the chain instead of inheriting the previous one as "set from outside".
//!
//! **Test hooks** (only with `GRAINEO_DATA_DIR`): `GRAINEO_GRAPHICS_API=<auto|vulkan|dx12|gl|software>` uses that
//! interface for this run instead of the setting (not saved); `GRAINEO_GRAPHICS_CHAIN=1` runs the automatic chain also
//! on macOS (Windows chain; the window keeps Metal there, the steps are only remembered and logged, and the step
//! "software" switches every computation to the processor and shows the badge).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use eframe::egui;

const MARKER: &str = "window-starting.json";

/// Key of the software renderer (setting, chain, `current_backend`).
pub const SOFTWARE: &str = "software";

/// Chains of the automatic mode, in order: `""` = wgpu's own choice (Direct3D 12 or Vulkan, as wgpu decides).
pub const CHAIN_WINDOWS: [&str; 5] = ["", "dx12", "vulkan", "gl", SOFTWARE];
pub const CHAIN_LINUX: [&str; 4] = ["", "vulkan", "gl", SOFTWARE];

/// The chain of this system (macOS: the Windows chain, only for the test hook `GRAINEO_GRAPHICS_CHAIN`).
fn chain() -> &'static [&'static str] {
    if cfg!(target_os = "linux") {
        &CHAIN_LINUX
    } else {
        &CHAIN_WINDOWS
    }
}

/// Interface the window really uses (`dx12`, `vulkan`, `gl`; set when the window's device exists).
static WINDOW_BACKEND: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
/// The window's adapter is a software renderer (WARP, llvmpipe): 0 = not known yet, 1 = yes, 2 = no.
static WINDOW_SOFTWARE: AtomicU8 = AtomicU8::new(0);

/// At start: the interface of the window's device (wgpu's backend) and whether it is a software renderer.
pub fn note_window_backend(backend: eframe::egui_wgpu::wgpu::Backend, device_type: eframe::egui_wgpu::wgpu::DeviceType) {
    use eframe::egui_wgpu::wgpu::{Backend, DeviceType};
    WINDOW_SOFTWARE.store(if device_type == DeviceType::Cpu { 1 } else { 2 }, Ordering::Relaxed);
    let b = match backend {
        Backend::Dx12 => "dx12",
        Backend::Vulkan => "vulkan",
        Backend::Gl => "gl",
        _ => return,
    };
    let _ = WINDOW_BACKEND.set(b);
}

/// Choices of the setting (key, label) per system.
const CHOICES_WINDOWS: [(&str, &str); 5] = [("auto", "Automatisch"), ("vulkan", "Vulkan"), ("dx12", "Direct3D 12"), ("gl", "OpenGL"), (SOFTWARE, "Ohne Grafikkarte (Software)")];
const CHOICES_LINUX: [(&str, &str); 4] = [("auto", "Automatisch"), ("vulkan", "Vulkan"), ("gl", "OpenGL"), (SOFTWARE, "Ohne Grafikkarte (Software)")];

/// Choices of the setting on this system.
pub fn choices() -> &'static [(&'static str, &'static str)] {
    if cfg!(target_os = "linux") {
        &CHOICES_LINUX
    } else {
        &CHOICES_WINDOWS
    }
}

/// The automatic mode moved on at this start (notice due).
static NOTICE: AtomicBool = AtomicBool::new(false);
/// This session runs without the graphics card (see the module text).
static SOFTWARE_ON: AtomicBool = AtomicBool::new(false);
/// This session reached the software renderer through the automatic mode (not chosen); fixed at the start, so the card
/// keeps saying why even after "Wieder automatisch".
static SOFTWARE_AUTOMATIC: AtomicBool = AtomicBool::new(false);
/// The automatic mode reached the software renderer since the last start: say so once (list of activities).
static SOFTWARE_NOTICE: AtomicBool = AtomicBool::new(false);

/// Windows and Linux have more than one interface worth choosing (macOS: Metal only).
const ACTIVE: bool = cfg!(any(windows, target_os = "linux"));

/// Setting key: the automatic mode reached the software renderer, the next start says so once.
const SOFTWARE_NOTICE_KEY: &str = "graphicsApiSoftwareNotice";
/// Setting key: date (`YYYY-MM-DD`) the session went without the graphics card (chosen or reached automatically).
const SINCE_KEY: &str = "graphicsApiSoftwareSince";
/// Setting key: the last problem with the graphics driver the automatic mode reacted to (kind, detail, date).
const LAST_PROBLEM_KEY: &str = "graphicsApiLastProblem";
/// Variables graineo set for wgpu and Mesa (removed again in a graineo started by this one).
const OWN_ENV: &str = "GRAINEO_INTERNAL_GPU_ENV";

/// Test hook `GRAINEO_GRAPHICS_API` (only with `GRAINEO_DATA_DIR`): the interface of this run.
fn test_api() -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let v = engine::env::var("GRAINEO_GRAPHICS_API").ok()?.trim().to_ascii_lowercase();
    CHOICES_WINDOWS.iter().chain(CHOICES_LINUX.iter()).any(|(k, _)| *k == v).then_some(v)
}

/// Test hook `GRAINEO_GRAPHICS_CHAIN=1` (only with `GRAINEO_DATA_DIR`): the automatic chain on macOS too.
fn test_chain() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_GRAPHICS_CHAIN").as_deref() == Ok("1")
}

/// Is the choice of the interface active in this run (Windows, Linux, or a test hook)?
fn active() -> bool {
    ACTIVE || test_chain() || test_api().is_some()
}

/// Is the setting shown (Windows, Linux; on macOS only with a test hook, for screenshots)?
pub fn offered() -> bool {
    active()
}

/// Setting "Grafikschnittstelle" (`auto` when unset or unknown); the test hook wins for its run.
pub fn setting() -> String {
    if let Some(v) = test_api() {
        return v;
    }
    let v = library::settings::value("graphicsApi").as_str().unwrap_or("auto").to_string();
    if choices().iter().any(|(k, _)| *k == v) {
        v
    } else {
        "auto".into()
    }
}

/// The setting this session goes by: a chosen interface that this computer does not have counts as `auto`
/// (`graphics_missing`; the setting itself stays). Pure for the test.
fn in_use_of(setting: String, missing: Option<&str>) -> String {
    if missing == Some(setting.as_str()) { "auto".into() } else { setting }
}

fn in_use() -> String {
    in_use_of(setting(), crate::graphics_missing::missing())
}

/// The interface of the automatic mode reached so far (`""` = wgpu's own choice).
fn auto_step() -> &'static str {
    let v = library::settings::value("graphicsApiAuto");
    chain().iter().copied().find(|f| Some(*f) == v.as_str()).unwrap_or("")
}

/// Next interface after `current` in `chain` (`None`: already the last one), skipping `skip` (the interface wgpu's
/// own choice ended up with: trying it again by name would change nothing). Pure for the test.
pub fn next_in(chain: &[&'static str], current: &str, skip: Option<&str>) -> Option<&'static str> {
    let i = chain.iter().position(|f| *f == current).unwrap_or(0);
    chain[i + 1..].iter().copied().find(|f| Some(*f) != skip)
}

/// `WGPU_BACKEND` key for a setting and the automatic step of `chain` (`None`: leave wgpu's choice; `software`: the
/// software renderer). Pure for the test.
pub fn backend_in(chain: &[&'static str], setting: &str, auto: &str) -> Option<&'static str> {
    match setting {
        "vulkan" => Some("vulkan"),
        "dx12" => Some("dx12"),
        "gl" => Some("gl"),
        SOFTWARE => Some(SOFTWARE),
        _ => chain.iter().copied().find(|f| *f == auto).filter(|f| !f.is_empty()),
    }
}

/// Move the automatic mode on by one interface (after a start that died in the driver or a lost window device).
/// Returns the new interface, if there was one left.
fn advance(reason: &str, problem: Problem) -> Option<&'static str> {
    if !active() || in_use() != "auto" {
        return None;
    }
    note_problem(&problem);
    let step = auto_step();
    // leaving wgpu's own choice: remember which interface that was, the chain skips it
    if step.is_empty() {
        let used = WINDOW_BACKEND.get().copied().unwrap_or("");
        library::settings::set("graphicsApiAutoSkip", serde_json::json!(used));
    }
    let skip = library::settings::value("graphicsApiAutoSkip").as_str().map(str::to_string);
    let Some(next) = next_in(chain(), step, skip.as_deref().filter(|s| !s.is_empty())) else {
        crate::crash_log::start_note(&format!("graphics interface: {reason}; already at the end of the automatic chain ({step}), nothing changes"));
        return None;
    };
    library::settings::set("graphicsApiAuto", serde_json::json!(next));
    if next == SOFTWARE {
        library::settings::set(SOFTWARE_NOTICE_KEY, serde_json::json!(true));
        library::settings::set(SINCE_KEY, serde_json::json!(library::card_import::today()));
    }
    crate::crash_log::start_note(&format!("graphics interface: {reason}; the next start uses {next}"));
    Some(next)
}

fn marker_path() -> Option<std::path::PathBuf> {
    crate::app_file(MARKER)
}

/// Variables for the software renderer on Linux: lavapipe (Mesa's Vulkan on the processor) when its driver file is
/// installed, otherwise Mesa's OpenGL forced to llvmpipe (and Mesa's EGL chosen over another vendor's, if it is
/// there). Pure for the test.
pub fn linux_software_env(lavapipe_icd: Option<&std::path::Path>, mesa_egl: Option<&std::path::Path>) -> Vec<(&'static str, String)> {
    match lavapipe_icd {
        Some(icd) => {
            let icd = icd.display().to_string();
            vec![("WGPU_BACKEND", "vulkan".into()), ("VK_DRIVER_FILES", icd.clone()), ("VK_ICD_FILENAMES", icd)]
        }
        None => {
            let mut v = vec![("WGPU_BACKEND", "gl".to_string()), ("LIBGL_ALWAYS_SOFTWARE", "1".into()), ("GALLIUM_DRIVER", "llvmpipe".into())];
            if let Some(e) = mesa_egl {
                v.push(("__EGL_VENDOR_LIBRARY_FILENAMES", e.display().to_string()));
            }
            v
        }
    }
}

/// The lavapipe driver file of the Vulkan loader, if installed (Linux).
fn find_lavapipe_icd() -> Option<std::path::PathBuf> {
    ["/usr/share/vulkan/icd.d", "/usr/local/share/vulkan/icd.d", "/etc/vulkan/icd.d"].iter().find_map(|d| {
        let mut files: Vec<_> = sysdirs::vfs::read_dir(d).ok()?.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("lvp_icd") && n.ends_with(".json"))).collect();
        files.sort();
        // several architectures: the one of this program first
        files.iter().find(|p| p.to_string_lossy().contains(std::env::consts::ARCH)).or(files.first()).cloned()
    })
}

/// Mesa's EGL vendor file of glvnd, if installed (Linux).
fn find_mesa_egl() -> Option<std::path::PathBuf> {
    ["/usr/share/glvnd/egl_vendor.d/50_mesa.json", "/etc/glvnd/egl_vendor.d/50_mesa.json"].iter().map(std::path::PathBuf::from).find(|p| p.exists())
}

/// Variables for wgpu (and Mesa) of an interface key on this system.
fn env_for(backend: Option<&'static str>) -> Vec<(&'static str, String)> {
    match backend {
        None => Vec::new(),
        Some(SOFTWARE) if cfg!(target_os = "linux") => linux_software_env(find_lavapipe_icd().as_deref(), find_mesa_egl().as_deref()),
        // Windows: WARP is an adapter of Direct3D 12 (the window's adapter selector takes it, `gpu_adapter`)
        Some(SOFTWARE) => vec![("WGPU_BACKEND", "dx12".into())],
        Some(b) => vec![("WGPU_BACKEND", b.to_string())],
    }
}

/// Variables a graineo that started this one set for its own interface: remove them, they are not "from outside".
fn drop_inherited_env() {
    let Ok(list) = std::env::var(OWN_ENV) else { return };
    for k in list.split(',').map(str::trim).filter(|k| !k.is_empty()) {
        // edition 2021: before any thread reads the environment for a GPU instance
        std::env::remove_var(k);
    }
    std::env::remove_var(OWN_ENV);
}

/// First thing at the start (before any thread creates a GPU instance): fall back after a start that died in the
/// driver, then hand the interface to wgpu. A `WGPU_BACKEND` set from outside wins.
pub fn at_start() {
    drop_inherited_env();
    if !active() {
        return;
    }
    if std::env::var_os("WGPU_BACKEND").is_none() {
        crate::graphics_missing::look(&setting());
    }
    if marker_path().is_some_and(|p| p.exists()) {
        // the end of the chain is said in the list of activities, not in the dialog
        if advance("the previous start ended before the window could draw (graphics driver)", Problem::Start).is_some_and(|n| n != SOFTWARE) {
            NOTICE.store(true, Ordering::Relaxed);
        }
    }
    if let Some(p) = marker_path() {
        let _ = sysdirs::vfs::write(p, format!("{{\"api\":\"{}\"}}", current_backend().unwrap_or("auto")));
    }
    let backend = current_backend();
    if backend == Some(SOFTWARE) {
        SOFTWARE_ON.store(true, Ordering::Relaxed);
        SOFTWARE_AUTOMATIC.store(in_use() == "auto", Ordering::Relaxed);
        pools::set_software_render(true);
        // cleared only once the message was shown (a start that dies before shows it at the next one)
        if library::settings::value(SOFTWARE_NOTICE_KEY).as_bool() == Some(true) {
            SOFTWARE_NOTICE.store(true, Ordering::Relaxed);
        }
    }
    if !ACTIVE {
        // macOS with a test hook: Metal stays, nothing goes to wgpu
        crate::crash_log::start_note(&format!("graphics interface (test, macOS keeps Metal): {} (setting {})", backend.unwrap_or("wgpu default"), setting()));
        return;
    }
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // only variables not set from outside (`WGPU_BACKEND` is not, see above); a graineo started by this one
        // removes exactly these again
        let env: Vec<(&str, String)> = env_for(backend).into_iter().filter(|(k, _)| std::env::var_os(k).is_none()).collect();
        for (k, v) in &env {
            // edition 2021: before the GPU instances are created; nothing else reads it concurrently
            std::env::set_var(k, v);
        }
        if !env.is_empty() {
            std::env::set_var(OWN_ENV, env.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(","));
            if backend == Some(SOFTWARE) {
                crate::crash_log::start_note(&format!("graphics interface: software renderer, {}", env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")));
            }
        }
    }
    crate::crash_log::start_note(&format!("graphics interface: {} (setting {})", backend.unwrap_or("wgpu default"), setting()));
}

/// The interface the window really uses (`None`: before its device exists, or another system).
pub fn window_backend() -> Option<&'static str> {
    WINDOW_BACKEND.get().copied()
}

/// The interface handed to wgpu (`None`: wgpu's choice; `software`: the software renderer).
pub fn current_backend() -> Option<&'static str> {
    backend_in(chain(), &in_use(), auto_step())
}

/// This session runs without the graphics card: the window on a software renderer, every computation on the
/// processor.
pub fn software_active() -> bool {
    SOFTWARE_ON.load(Ordering::Relaxed)
}

/// Each frame: after a few drawn frames the start got through the driver (marker removed once).
pub fn frame_drawn() {
    static FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if FRAMES.fetch_add(1, Ordering::Relaxed) == 3 {
        if let Some(p) = marker_path().filter(|_| active()) {
            let _ = sysdirs::vfs::remove_file(p);
        }
        crate::crash_log::start_note("window drawn");
    }
}

/// The window's device was lost (`reason`: wgpu's text, with the Direct3D 12 removed reason when there is one): the
/// next start tries the next interface (automatic mode).
pub fn window_device_lost(reason: &str) {
    advance("the window's graphics device was lost", Problem::Lost(reason.to_string()));
}

/// Changed in the settings: the automatic mode starts again from wgpu's choice; takes effect at the next start, on
/// trial until confirmed there (`graphics_trial`).
pub fn set(choice: &str) {
    crate::graphics_trial::note_change(&setting(), choice);
    apply(choice);
}

/// Save the setting and reset the automatic chain, without a trial (settings, trial revert, emergency exit).
pub fn apply(choice: &str) {
    library::settings::set("graphicsApi", serde_json::json!(choice));
    crate::graphics_missing::forget();
    library::settings::set("graphicsApiAuto", serde_json::json!(""));
    library::settings::set("graphicsApiAutoSkip", serde_json::json!(""));
    library::settings::set(SOFTWARE_NOTICE_KEY, serde_json::json!(false));
    // the date is read only while the session runs without the graphics card, so it is written only when that is chosen
    // (the automatic mode writes it when it reaches the end of its chain)
    if choice == SOFTWARE {
        library::settings::set(SINCE_KEY, serde_json::json!(library::card_import::today()));
    }
}

/// Label of an interface (German key, translated at the place of display).
pub fn label(key: &str) -> &'static str {
    CHOICES_WINDOWS.iter().chain(CHOICES_LINUX.iter()).find(|(k, _)| *k == key).map_or("Automatisch", |(_, l)| l)
}

/// Short label of the interface the automatic mode uses now ("Automatisch (jetzt …)").
pub fn label_now(key: &str) -> &'static str {
    if key == SOFTWARE {
        "Software"
    } else {
        label(key)
    }
}

/// The notice after an automatic switch to another graphics interface, once (the switch to the software renderer is
/// said in the list of activities instead, see [`take_software_notice`]).
pub fn show_notice(ctx: &egui::Context) {
    if !NOTICE.load(Ordering::Relaxed) {
        return;
    }
    let api = current_backend().map_or_else(|| "wgpu".to_string(), |b| crate::tr(label(b)).to_string());
    let (answer, _) = crate::dialog::show_extra(
        ctx,
        "graphics-api",
        crate::tr("Andere Grafikschnittstelle"),
        crate::dialog::WIDTH,
        |ui| {
            crate::dialog::text(ui, &crate::trf!("Der letzte Start von graineo ist im Grafiktreiber abgebrochen. graineo nutzt jetzt {api}.", api = api));
            crate::dialog::hint(ui, crate::tr("Einstellungen → Entwickeln → Leistung → Grafikschnittstelle"));
        },
        crate::dialog::Buttons::close(),
        None,
    );
    if answer != crate::dialog::Answer::Open {
        NOTICE.store(false, Ordering::Relaxed);
    }
}

/// `true` once at the first start after the automatic mode reached the software renderer (a message in the
/// list of activities, like other notices of the app; no dialog).
pub fn take_software_notice() -> bool {
    let due = SOFTWARE_NOTICE.swap(false, Ordering::Relaxed);
    if due {
        library::settings::set(SOFTWARE_NOTICE_KEY, serde_json::json!(false));
    }
    due
}

/// Text of that message.
pub fn software_notice_text() -> String {
    crate::tr("Ohne Grafikkarte: nach wiederholten Problemen mit dem Grafiktreiber gewechselt").to_string()
}

/// The last problem with the graphics driver the automatic mode reacted to, as stored in `graphicsApiLastProblem`.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// A start ended inside the graphics driver before the window could draw.
    Start,
    /// The window's device was lost; the reason wgpu (and on Direct3D 12 `GetDeviceRemovedReason`) gave.
    Lost(String),
}

/// Remember the problem the automatic mode reacts to (date and kind) for the card of [`badge`].
fn note_problem(problem: &Problem) {
    let (kind, detail) = match problem {
        Problem::Start => ("start", String::new()),
        Problem::Lost(r) => ("lost", r.clone()),
    };
    library::settings::set(LAST_PROBLEM_KEY, serde_json::json!({ "kind": kind, "detail": detail, "date": library::card_import::today() }));
}

/// The stored last problem and its date (`YYYY-MM-DD`), if any.
fn last_problem() -> Option<(Problem, String)> {
    let v = library::settings::value(LAST_PROBLEM_KEY);
    let date = v.get("date").and_then(|d| d.as_str()).unwrap_or("").to_string();
    let p = match v.get("kind")?.as_str()? {
        "start" => Problem::Start,
        "lost" => Problem::Lost(v.get("detail").and_then(|d| d.as_str()).unwrap_or("").to_string()),
        _ => return None,
    };
    Some((p, date))
}

/// Short form of a lost-device reason for the card: the Direct3D 12 removed reason when there is one
/// ("0x887A0006 DXGI_ERROR_DEVICE_HUNG"), otherwise wgpu's text, at most 80 characters. Pure for the test.
pub fn reason_short(detail: &str) -> String {
    let r = match detail.split_once("removed reason ") {
        Some((_, rest)) => rest.trim_end_matches(')').trim(),
        None => detail.trim(),
    };
    if r.chars().count() > 80 {
        format!("{}…", r.chars().take(79).collect::<String>())
    } else {
        r.to_string()
    }
}

/// A stored `YYYY-MM-DD` in the interface language (the text itself if it is not such a date).
fn date_text(iso: &str) -> String {
    let p: Vec<&str> = iso.split('-').collect();
    if let [y, m, d] = p[..] {
        if let (Ok(y), Ok(m), Ok(d)) = (y.parse(), m.parse(), d.parse()) {
            return crate::menu::i18n::format::date(crate::menu::i18n::language(), y, m, d).unwrap_or_else(|| iso.to_string());
        }
    }
    iso.to_string()
}

/// The three parts of the card of [`badge`]: why, what it means, what helps (German keys translated, markup of
/// [`crate::help::body`]). `automatic`: reached by the automatic chain (otherwise chosen); `since`: date of the switch;
/// `problem`: the last problem with its date; `window_software`: the window's adapter is a software renderer (`None`:
/// not known yet); `linux`: the advice for Linux instead of Windows. Pure for the test.
pub fn card_texts(automatic: bool, since: Option<&str>, problem: Option<(&Problem, &str)>, window_software: Option<bool>, linux: bool) -> [String; 3] {
    let mut why = match (automatic, since.filter(|d| !d.is_empty())) {
        (true, Some(d)) => crate::trf!("Am {date} automatisch gewechselt: Der Grafiktreiber ist wiederholt ausgefallen.", date = date_text(d)),
        (true, None) => crate::tr("Automatisch gewechselt: Der Grafiktreiber ist wiederholt ausgefallen.").to_string(),
        (false, Some(d)) => crate::trf!("Am {date} in den Einstellungen gewählt.", date = date_text(d)),
        (false, None) => crate::tr("In den Einstellungen gewählt.").to_string(),
    };
    if let (true, Some((p, date))) = (automatic, problem) {
        let what = match p {
            Problem::Start => crate::tr("Start im Grafiktreiber abgebrochen").to_string(),
            Problem::Lost(r) if reason_short(r).is_empty() => crate::tr("Grafikgerät verloren").to_string(),
            Problem::Lost(r) => format!("{} ({})", crate::tr("Grafikgerät verloren"), reason_short(r)),
        };
        why.push('\n');
        why.push_str(&if date.is_empty() { crate::trf!("Zuletzt: {what}", what = what) } else { crate::trf!("Zuletzt am {date}: {what}", date = date_text(date), what = what) });
    }
    if window_software == Some(false) {
        why.push('\n');
        why.push_str(crate::tr("Kein Software-Renderer gefunden: Das Fenster zeichnet weiter mit der Grafikkarte."));
    }
    let meaning = crate::tr("Anzeige und Rechnen laufen nur auf dem Prozessor: langsamer, der Lüfter läuft eher an. Nur als Notlösung gedacht.").to_string();
    let helps = if linux {
        crate::tr("• **Grafiktreiber aktualisieren** – Mesa bzw. den Treiber über die Paketverwaltung der Distribution\n• **Andere Grafikschnittstelle** – Vulkan oder OpenGL wählen\n• **Grafikkarte verwenden** – getrennt ausprobieren: aus lässt die Anzeige auf der Grafikkarte und rechnet auf dem Prozessor")
    } else if cfg!(target_os = "macos") {
        // the Mac draws only with Metal: no other interface to choose
        crate::tr("• **macOS aktualisieren** – der Grafiktreiber (Metal) kommt mit dem System\n• **Neu starten** – der Rechner, dann graineo\n• **Grafikkarte verwenden** – getrennt ausprobieren: aus lässt die Anzeige auf der Grafikkarte und rechnet auf dem Prozessor")
    } else {
        crate::tr("• **Grafiktreiber aktualisieren** – über den Hersteller des Rechners oder das Werkzeug von Intel, AMD bzw. NVIDIA\n• **Andere Grafikschnittstelle** – Vulkan, Direct3D 12 oder OpenGL wählen\n• **Grafikkarte verwenden** – getrennt ausprobieren: aus lässt die Anzeige auf der Grafikkarte und rechnet auf dem Prozessor")
    }
    .to_string();
    [why, meaning, helps]
}

/// The automatic mode was set back from the card ("Wieder automatisch") in this session.
static RESET_DONE: AtomicBool = AtomicBool::new(false);

/// Can the card set the interface back to the automatic mode? Only when something is left to set back: another
/// choice than "Automatisch", or the automatic mode reached a step of its chain.
fn reset_possible() -> bool {
    !RESET_DONE.load(Ordering::Relaxed) && (setting() != "auto" || !auto_step().is_empty())
}

/// What the card shows from `settings.json`, read once when it opens (not in every frame): since when, the last
/// problem and whether a reset is possible. `None` while the card is closed.
struct CardValues {
    since: Option<String>,
    problem: Option<(Problem, String)>,
    reset_possible: bool,
}

static CARD_VALUES: std::sync::Mutex<Option<CardValues>> = std::sync::Mutex::new(None);

/// Title and test-hook name of the card (`GRAINEO_HELP_OPEN=Ohne Grafikkarte`).
const CARD_TITLE: &str = "Ohne Grafikkarte";

/// Symbol of the badge: the graphics card glyph, struck through by a diagonal with a gap in the ground colour.
fn paint_symbol(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32, ground: egui::Color32) {
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, crate::lr::Icon::GraphicsCard.glyph(), crate::lr::icon_font(16.0), color);
    let (a, b) = (rect.center() + egui::vec2(-7.0, -7.0), rect.center() + egui::vec2(7.0, 7.0));
    painter.line_segment([a, b], egui::Stroke::new(3.4, ground));
    painter.line_segment([a, b], egui::Stroke::new(1.2, color));
}

/// Symbol in the top bar while the session runs without the graphics card (left of the switches for side panels,
/// full screen and lights; nothing otherwise): a struck-through graphics card in the calm warning tone
/// ([`crate::lr::CAUTION`]), same size as those switches. The tooltip says it in a few words, a click opens a card
/// with why, what it means and what helps.
pub fn badge(ui: &mut egui::Ui) {
    if !software_active() {
        return;
    }
    let open_id = egui::Id::unique("hilfe-offen");
    let id = egui::Id::unique("software-render-badge");
    let mut open = ui.ctx().data(|d| d.get_temp::<egui::Id>(open_id)) == Some(id);
    if !open && engine::env::help_open_test(CARD_TITLE, |w| crate::tr(w).to_string()) {
        ui.ctx().data_mut(|d| d.insert_temp(open_id, id));
        open = true;
    }
    let size = crate::lr::ICON_BUTTON;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::Default);
    let ground = if resp.hovered() {
        crate::lr::HOVER_FILL()
    } else if open {
        crate::lr::ICON_BTN_ON()
    } else {
        crate::lr::IMAGE_BG()
    };
    if ground != crate::lr::IMAGE_BG() {
        ui.painter().rect_filled(rect, crate::lr::RADIUS_INNER, ground);
    }
    paint_symbol(ui.painter(), rect, crate::lr::CAUTION(), ground);
    if !open {
        crate::lr::hover_tip(ui, &resp, crate::tr("Ohne Grafikkarte – langsamer (Klick für Hinweise)"));
    }
    if resp.clicked() {
        ui.ctx().data_mut(|d| {
            if open {
                d.remove::<egui::Id>(open_id);
            } else {
                d.insert_temp(open_id, id);
            }
        });
        return;
    }
    if !open {
        *CARD_VALUES.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return;
    }
    let (since, problem, can_reset) = {
        let mut c = CARD_VALUES.lock().unwrap_or_else(|e| e.into_inner());
        let c = c.get_or_insert_with(|| CardValues {
            since: library::settings::value(SINCE_KEY).as_str().map(str::to_string),
            problem: last_problem(),
            reset_possible: reset_possible(),
        });
        (c.since.clone(), c.problem.clone(), c.reset_possible && !RESET_DONE.load(Ordering::Relaxed))
    };
    let window = match WINDOW_SOFTWARE.load(Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    };
    let automatic = SOFTWARE_AUTOMATIC.load(Ordering::Relaxed);
    let [why, meaning, helps] = card_texts(automatic, since.as_deref(), problem.as_ref().map(|(p, d)| (p, d.as_str())), window, cfg!(target_os = "linux"));
    let mut to_settings = false;
    let area = egui::Area::new(id.with("card"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(rect.right_bottom() + egui::vec2(0.0, 6.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
                ui.set_width(crate::help::WIDTH);
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, 18.0), egui::Sense::hover());
                    paint_symbol(ui.painter(), r, crate::lr::CAUTION(), crate::lr::WINDOW());
                    ui.label(egui::RichText::new(crate::tr(CARD_TITLE)).font(crate::lr::semibold(13.0)).color(crate::lr::TEXT_STRONG()));
                });
                for (head, text, color) in [("Warum", &why, crate::lr::TEXT()), ("Was das bedeutet", &meaning, crate::lr::TEXT_DIM()), ("Was hilft", &helps, crate::lr::TEXT_DIM())] {
                    ui.add_space(6.0);
                    crate::lr::subheading(ui, crate::tr(head));
                    crate::help::body(ui, text, color);
                }
                // one button per line: side by side they are wider than the card
                ui.add_space(10.0);
                if crate::lr::main_button(ui, "Grafikschnittstelle einstellen …", true).clicked() {
                    to_settings = true;
                }
                if can_reset {
                    ui.add_space(4.0);
                    if crate::lr::secondary_button(ui, None, "Wieder automatisch (nach Neustart)").clicked() {
                        set("auto");
                        RESET_DONE.store(true, Ordering::Relaxed);
                        crate::crash_log::start_note("graphics interface: set back to automatic from the card, takes effect at the next start");
                    }
                }
                if RESET_DONE.load(Ordering::Relaxed) {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(crate::tr("Beim nächsten Start wieder automatisch.")).small().color(crate::lr::TEXT_DIM()));
                }
            });
        });
    if to_settings {
        ui.ctx().data_mut(|d| d.remove::<egui::Id>(open_id));
        crate::prefs::open_row("Entwickeln", crate::tr("Grafikschnittstelle"));
        return;
    }
    let outside = ui.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !rect.contains(p)));
    if outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.ctx().data_mut(|d| d.remove::<egui::Id>(open_id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_chain_ends_without_graphics_card() {
        let c = &CHAIN_WINDOWS;
        assert_eq!(next_in(c, "", None), Some("dx12"));
        assert_eq!(next_in(c, "dx12", None), Some("vulkan"));
        assert_eq!(next_in(c, "vulkan", None), Some("gl"));
        assert_eq!(next_in(c, "gl", None), Some(SOFTWARE));
        // the end: nothing further, so a further loss changes nothing (no endless switching)
        assert_eq!(next_in(c, SOFTWARE, None), None);
        assert_eq!(next_in(c, "unknown", None), Some("dx12"));
    }

    #[test]
    fn linux_chain_ends_without_graphics_card() {
        let c = &CHAIN_LINUX;
        assert_eq!(next_in(c, "", None), Some("vulkan"));
        // wgpu took Vulkan by itself: OpenGL, then the software renderer
        assert_eq!(next_in(c, "", Some("vulkan")), Some("gl"));
        assert_eq!(next_in(c, "gl", Some("vulkan")), Some(SOFTWARE));
        assert_eq!(next_in(c, SOFTWARE, Some("vulkan")), None);
    }

    #[test]
    fn fallback_skips_the_interface_wgpu_chose_by_itself() {
        let c = &CHAIN_WINDOWS;
        // forum report: wgpu took Direct3D 12 by itself, its device was lost; the next start must not be Direct3D 12
        assert_eq!(next_in(c, "", Some("dx12")), Some("vulkan"));
        assert_eq!(next_in(c, "vulkan", Some("dx12")), Some("gl"));
        assert_eq!(next_in(c, "gl", Some("dx12")), Some(SOFTWARE));
        // wgpu took Vulkan: Direct3D 12, then OpenGL, then the software renderer
        assert_eq!(next_in(c, "", Some("vulkan")), Some("dx12"));
        assert_eq!(next_in(c, "dx12", Some("vulkan")), Some("gl"));
        assert_eq!(next_in(c, "gl", Some("vulkan")), Some(SOFTWARE));
        assert_eq!(next_in(c, SOFTWARE, Some("vulkan")), None);
    }

    /// From any start of the chain, repeated losses reach the software renderer in at most four steps and then stop.
    #[test]
    fn repeated_losses_stop_at_the_software_renderer() {
        for chain in [&CHAIN_WINDOWS[..], &CHAIN_LINUX[..]] {
            for skip in [None, Some("dx12"), Some("vulkan"), Some("gl")] {
                let mut step = "";
                let mut steps = 0;
                while let Some(n) = next_in(chain, step, skip) {
                    step = n;
                    steps += 1;
                    assert!(steps <= 4, "{chain:?} {skip:?}");
                }
                assert_eq!(step, SOFTWARE, "{chain:?} {skip:?}");
            }
        }
    }

    #[test]
    fn setting_wins_over_the_automatic_step() {
        let c = &CHAIN_WINDOWS;
        assert_eq!(backend_in(c, "auto", ""), None);
        assert_eq!(backend_in(c, "auto", "dx12"), Some("dx12"));
        assert_eq!(backend_in(c, "auto", SOFTWARE), Some(SOFTWARE));
        assert_eq!(backend_in(c, "vulkan", "gl"), Some("vulkan"));
        assert_eq!(backend_in(c, "dx12", ""), Some("dx12"));
        assert_eq!(backend_in(c, "gl", ""), Some("gl"));
        assert_eq!(backend_in(c, SOFTWARE, "gl"), Some(SOFTWARE));
        // Linux has no Direct3D 12 step
        assert_eq!(backend_in(&CHAIN_LINUX, "auto", "dx12"), None);
    }

    #[test]
    fn a_missing_choice_goes_the_automatic_way() {
        let c = &CHAIN_WINDOWS;
        let backend = |setting: &str, missing, step| backend_in(c, &in_use_of(setting.into(), missing), step);
        assert_eq!(backend("vulkan", Some("vulkan"), ""), None, "wgpu's own choice");
        assert_eq!(backend("vulkan", Some("vulkan"), "gl"), Some("gl"), "or the step reached");
        assert_eq!(backend("vulkan", None, ""), Some("vulkan"));
        // chosen since: takes effect at the next start like any choice
        assert_eq!(backend("gl", Some("vulkan"), ""), Some("gl"));
    }

    #[test]
    fn linux_software_renderer_prefers_lavapipe() {
        let icd = std::path::Path::new("/usr/share/vulkan/icd.d/lvp_icd.x86_64.json");
        let egl = std::path::Path::new("/usr/share/glvnd/egl_vendor.d/50_mesa.json");
        let v = linux_software_env(Some(icd), Some(egl));
        assert!(v.contains(&("WGPU_BACKEND", "vulkan".into())));
        assert!(v.contains(&("VK_DRIVER_FILES", icd.display().to_string())));
        assert!(!v.iter().any(|(k, _)| *k == "LIBGL_ALWAYS_SOFTWARE"));
        let v = linux_software_env(None, Some(egl));
        assert!(v.contains(&("WGPU_BACKEND", "gl".into())));
        assert!(v.contains(&("LIBGL_ALWAYS_SOFTWARE", "1".into())));
        assert!(v.contains(&("GALLIUM_DRIVER", "llvmpipe".into())));
        assert!(v.contains(&("__EGL_VENDOR_LIBRARY_FILENAMES", egl.display().to_string())));
        assert!(!linux_software_env(None, None).iter().any(|(k, _)| *k == "__EGL_VENDOR_LIBRARY_FILENAMES"));
    }

    #[test]
    fn card_says_why_and_what_helps() {
        let lost = Problem::Lost("Unknown: Device lost (removed reason 0x887A0006 DXGI_ERROR_DEVICE_HUNG)".into());
        let [why, meaning, helps] = card_texts(true, Some("2026-11-29"), Some((&lost, "2026-11-28")), Some(true), false);
        assert!(why.contains("automatisch") && why.contains("2026") && why.contains("DXGI_ERROR_DEVICE_HUNG"), "{why}");
        assert!(meaning.contains("Prozessor") && meaning.contains("Notlösung"));
        if cfg!(target_os = "macos") {
            // the Mac draws only with Metal: no other interface is recommended
            assert!(helps.contains("macOS") && !helps.contains("Direct3D") && !helps.contains("Vulkan") && helps.contains("Grafikkarte verwenden"), "{helps}");
        } else {
            assert!(helps.contains("NVIDIA") && helps.contains("Direct3D 12") && helps.contains("Grafikkarte verwenden"));
        }
        let [why, _, helps] = card_texts(false, None, Some((&lost, "")), None, true);
        // chosen: no problem of the driver is named, Linux: no Direct3D 12
        assert_eq!(why, "In den Einstellungen gewählt.");
        assert!(helps.contains("Mesa") && !helps.contains("Direct3D"));
        let [why, ..] = card_texts(true, None, Some((&Problem::Start, "")), Some(false), false);
        assert!(why.contains("Start im Grafiktreiber") && why.contains("Kein Software-Renderer"), "{why}");
    }

    #[test]
    fn lost_reason_is_short() {
        assert_eq!(reason_short("Unknown: lost (removed reason 0x887A0006 DXGI_ERROR_DEVICE_HUNG)"), "0x887A0006 DXGI_ERROR_DEVICE_HUNG");
        assert_eq!(reason_short(" Unknown: Device lost "), "Unknown: Device lost");
        assert_eq!(reason_short(&"x".repeat(200)).chars().count(), 80);
    }
}
