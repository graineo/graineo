//! Watchdog of the UI thread: notices when the window stops answering and leaves a trace of where it hangs.
//!
//! Forum report (Windows, 1.6.0): context menu of the filmstrip open, Alt-Tab to the browser and back – the window
//! showed but did not answer any more, one processor core stayed busy (11–13 % on 8 cores) for 15 minutes, the window
//! could not be closed. Without a console nothing showed where the UI thread was.
//!
//! The UI thread marks every frame: start of the app's frame code, end of the frame code (then eframe draws and
//! presents, and the event loop waits). A thread of its own looks once a second:
//! - **inside the frame code** for longer than [`HANG_S`]: the app's own code hangs or spins;
//! - **no frame** for longer than [`HANG_S`]: it asks for one frame ([`egui::Context::request_repaint`]); an idle
//!   window answers within milliseconds. Does no frame come within [`HANG_S`] after that, the UI thread hangs outside
//!   the frame code: in the painter of the window (`egui_wgpu::PAINT_STAGE`: acquiring a surface image, submitting,
//!   presenting – the graphics driver) or in the event loop of the window.
//! - **lost wake-up**: a frame was asked for (any `request_repaint*`, seen by egui's repaint observer) and is overdue
//!   by [`LATE_MS`], but the event loop ran no pass at all since – it sleeps although egui believes a frame is on its
//!   way. egui calls the integration's wake-up only when a request makes the next frame come sooner, so after one lost
//!   wake-up every further request would be swallowed until some input arrives. The watchdog then asks the window
//!   itself to redraw (`winit::Window::request_redraw`, past egui and eframe), logs the lost wake-up when a pass
//!   follows, and reports a hang only when none follows either.
//!
//! A pass is counted in `App::logic` ([`beat`]), which eframe runs for every pass, also for a minimized window that
//! gets no frames. Until 1.9.1 only the start screen of a library conversion counted passes; in a normal start the
//! count stayed 0, a probe never counted as answered, and an idle or minimized window was reported as hanging "outside
//! the frame code" (issues #19/#21, Windows: 200 s, the UI thread idle in `MsgWaitForMultipleObjectsEx`).
//!
//! A hang is reported in the trace log, the start log and `crash.log` (all in the logs folder) with the place, the
//! state of the window at the last frame (focus, minimized, popup open) and the stack of the UI thread: on Windows
//! the return addresses as `module+offset` (the UI thread is held for a moment, its stack walked with the unwind
//! tables of the modules), on macOS a `sample` of the whole process next to the logs (`hang-sample-<n>.txt`). It is
//! reported again after a minute (two stacks tell a spinning loop from a wait) and when the window answers again.
//! The watchdog never ends or changes anything – it only writes, and wakes a sleeping window.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use eframe::egui;

/// Seconds without an answer that count as a hang.
const HANG_S: u64 = 10;
/// Seconds after the first report before the second (a second stack).
const AGAIN_S: u64 = 60;
/// A frame asked for and overdue by this long without any pass of the event loop counts as a lost wake-up (eframe
/// runs a pass within 250 ms of a due frame, also when the window withholds its redraw).
const LATE_MS: u64 = 1500;
/// No frame asked for.
const NONE: u64 = u64::MAX;
/// Repaint requests further ahead than this are not watched (timers of minutes).
const WATCH_AHEAD_MS: u64 = 3_600_000;

/// Milliseconds since [`epoch`] (0 = never).
static FRAME_BEGIN: AtomicU64 = AtomicU64::new(0);
static FRAME_END: AtomicU64 = AtomicU64::new(0);
/// Passes of the event loop for the app (`App::logic`: every frame, and also while the window is hidden, when eframe
/// runs no frame at all).
static BEAT: AtomicU64 = AtomicU64::new(0);
/// The window was hidden (minimized or covered) at the last pass.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// Window state at the last frame or pass.
static FOCUSED: AtomicBool = AtomicBool::new(true);
static MINIMIZED: AtomicBool = AtomicBool::new(false);
static POPUP: AtomicBool = AtomicBool::new(false);
/// Part of the frame code the UI thread is in (`frame_watch::section`), for the report.
static PLACE: Mutex<&'static str> = Mutex::new("");
/// What the window showed at the last frame ("area photos-single, tool Retouch, dialog prefs:Bibliothek"): fixed names
/// only, no paths, file names or other data of the user.
static SHOWN_NOW: Mutex<String> = Mutex::new(String::new());
static CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();
/// Earliest time (ms) a frame was asked for since the last frame began ([`NONE`]: none), from egui's repaint observer.
static DUE: AtomicU64 = AtomicU64::new(NONE);
/// Asks the window itself to redraw (set once the window exists); false when the window is gone.
type WakeFn = Box<dyn Fn() -> bool + Send + Sync>;
static WAKE: std::sync::OnceLock<WakeFn> = std::sync::OnceLock::new();
/// Lost wake-ups so far.
static LOST_WAKES: AtomicU64 = AtomicU64::new(0);
/// Reports so far (macOS: numbers the sample files).
#[cfg(target_os = "macos")]
static REPORTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The window's context once the first frame ran (background checks wake the UI with it).
pub fn ui_ctx() -> Option<&'static egui::Context> {
    CTX.get()
}

fn epoch() -> Instant {
    static E: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *E.get_or_init(Instant::now)
}

fn now_ms() -> u64 {
    epoch().elapsed().as_millis() as u64 + 1
}

/// The root window, for waking it past egui and eframe (from the creation context, before the first frame).
pub fn set_window(cc: &eframe::CreationContext) {
    // (the browser has no window of its own to wake: the page's frames come from the browser)
    #[cfg(target_family = "wasm")]
    let _ = cc;
    #[cfg(not(target_family = "wasm"))]
    set_winit_window(cc);
}

#[cfg(not(target_family = "wasm"))]
fn set_winit_window(cc: &eframe::CreationContext) {
    let Some(window) = cc.winit_window() else { return };
    let weak = std::sync::Arc::downgrade(window);
    let _ = WAKE.set(Box::new(move || {
        let Some(w) = weak.upgrade() else { return false };
        // thread-safe in winit (Windows: `RedrawWindow`; macOS: queued on the main thread)
        w.request_redraw();
        // never close the window from this thread (macOS would wait for the main thread): when the app let go of it
        // meanwhile, it stays until the process ends
        if std::sync::Arc::strong_count(&w) == 1 {
            std::mem::forget(w);
        }
        true
    }));
}

/// Say what the window shows (once per frame, UI thread; `text` is only copied when it changed).
pub fn set_shown(text: &str) {
    if let Ok(mut g) = SHOWN_NOW.try_lock() {
        if *g != text {
            g.clear();
            g.push_str(text);
        }
    }
}

/// What the window showed at the last frame (without waiting: `?` when the UI thread holds the lock).
fn shown_now() -> String {
    SHOWN_NOW.try_lock().map(|g| g.clone()).unwrap_or_else(|_| "?".into())
}

/// Start of the app's frame code (every frame, UI thread). Starts the watchdog at the first frame.
pub fn frame_begin(ctx: &egui::Context) {
    // this frame serves every request made before it (later ones set a new due time)
    DUE.store(NONE, Ordering::Relaxed);
    FRAME_BEGIN.store(now_ms(), Ordering::Relaxed);
    let (focused, minimized) = ctx.input(|i| (i.viewport().focused.unwrap_or(true), i.viewport().minimized.unwrap_or(false)));
    FOCUSED.store(focused, Ordering::Relaxed);
    MINIMIZED.store(minimized, Ordering::Relaxed);
    POPUP.store(egui::Popup::is_any_open(ctx) || ctx.any_popup_open(), Ordering::Relaxed);
    set_place("frame code");
    // the browser's interface module has no threads: a hang there stops the worker, there is nobody to watch it
    if CTX.set(ctx.clone()).is_ok() && !cfg!(all(target_arch = "wasm32", target_os = "unknown")) {
        // every repaint request, also those egui does not pass on to eframe (not sooner than one already asked for);
        // called with the context locked: atomics only
        ctx.set_repaint_observer(|info| {
            // a frame of the second window is nothing the main window owes
            if crate::second_window::relay::observe(info.viewport_id) {
                return;
            }
            let ms = info.delay.as_millis();
            if ms <= WATCH_AHEAD_MS as u128 {
                DUE.fetch_min(now_ms() + ms as u64, Ordering::Relaxed);
            }
        });
        start();
    }
}

/// Each pass of the event loop for the app (`App::logic`, UI thread): the loop is alive, also while the window is
/// hidden and no frame runs.
pub fn beat(ctx: &egui::Context) {
    // also the window state: a minimized window runs passes without frames (the state of the last frame is stale then)
    let (hidden, focused, minimized) =
        ctx.input(|i| (i.viewport().visible() == Some(false), i.viewport().focused.unwrap_or(true), i.viewport().minimized.unwrap_or(false)));
    HIDDEN.store(hidden, Ordering::Relaxed);
    FOCUSED.store(focused, Ordering::Relaxed);
    MINIMIZED.store(minimized, Ordering::Relaxed);
    BEAT.fetch_add(1, Ordering::Relaxed);
}

/// End of the app's frame code (end of pass): eframe draws and presents next, then the event loop waits.
pub fn frame_end() {
    set_place("");
    FRAME_END.store(now_ms(), Ordering::Relaxed);
    #[cfg(windows)]
    windows_stack::frame_end();
}

/// The UI thread enters a named part of the frame code; returns the place before (to set back).
pub fn set_place(place: &'static str) -> &'static str {
    match PLACE.lock() {
        Ok(mut p) => std::mem::replace(&mut *p, place),
        Err(_) => "",
    }
}

/// Where the UI thread is, from the marks: `(inside the frame code, since ms)`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Where {
    /// inside the app's frame code since that many ms
    FrameCode(u64),
    /// the frame code ended that many ms ago (drawing, presenting, waiting for events)
    After(u64),
    /// no frame yet
    Start,
}

/// Pure for the test.
fn where_now(begin: u64, end: u64, now: u64) -> Where {
    if begin == 0 {
        Where::Start
    } else if begin > end {
        Where::FrameCode(now.saturating_sub(begin))
    } else {
        Where::After(now.saturating_sub(end))
    }
}

/// What the watchdog does at one look. Pure for the test.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Nothing,
    /// ask the idle UI thread for a frame
    Probe,
    /// a frame is overdue and the event loop ran no pass: ask the window itself to redraw
    Wake,
    /// a pass followed the direct wake: the wake-up was lost (ms the frame was overdue)
    LostWake(u64),
    /// report a hang (first or again)
    Report,
    /// the window answers again after a reported hang
    Recovered,
}

/// What the watchdog sees at one look.
#[derive(Clone, Copy, Debug)]
struct Look {
    /// marks of the frame code (ms)
    begin: u64,
    end: u64,
    /// passes of the event loop
    beat: u64,
    /// earliest frame asked for since the last frame began ([`NONE`]: none)
    due: u64,
    /// the painter of the window is busy (acquire, submit, present)
    painting: bool,
    now: u64,
}

#[derive(Default, Debug)]
struct Watch {
    /// when a pass was asked for (ms), and the pass count seen then
    probe: Option<(u64, u64)>,
    /// direct wake of the window: when (ms), pass count then, the due time it was for
    woken: Option<(u64, u64, u64)>,
    /// pass count at the last look, and when (ms) it last changed
    quiet: (u64, u64),
    /// reports of the current hang (ms of the last), pass count it belongs to, number
    reported: Option<(u64, u64, u32)>,
    /// the window was a background window at the last frame (not focused or minimized, so no input reached it):
    /// macOS lets such a window go without frames (tester logs 1.8.0: false hang reports with samples). No probe, no
    /// wake and no report outside the frame code then; a hang inside the frame code is still reported, marked as such.
    background: bool,
}

impl Watch {
    fn step(&mut self, l: Look) -> Step {
        let Look { begin, end, beat, due, painting, now } = l;
        let hang_ms = HANG_S * 1000;
        if beat != self.quiet.0 {
            self.quiet = (beat, now);
        }
        // a new pass since the hang was reported: answering again
        if let Some((_, seen, _)) = self.reported {
            if beat != seen {
                self.reported = None;
                self.probe = None;
                self.woken = None;
                return Step::Recovered;
            }
        }
        // a pass after the direct wake: the event loop had slept through a due frame
        if let Some((_, seen, was_due)) = self.woken {
            if beat != seen {
                self.woken = None;
                self.probe = None;
                return Step::LostWake(self.quiet.1.saturating_sub(was_due));
            }
        }
        let stuck = match where_now(begin, end, now) {
            Where::Start => false,
            Where::FrameCode(ms) => ms >= hang_ms,
            Where::After(_) if self.background => {
                self.probe = None;
                self.woken = None;
                false
            }
            Where::After(ms) => {
                // a pass came after the probe: idle (or hidden), all well
                if matches!(self.probe, Some((_, seen)) if seen != beat) {
                    self.probe = None;
                }
                // overdue, and no pass at all since it was due (the last pass was seen before): wake the window once
                if self.woken.is_none() && !painting && due != NONE && now >= due.saturating_add(LATE_MS) && self.quiet.1 <= due {
                    self.woken = Some((now, beat, due));
                    return Step::Wake;
                }
                match self.probe {
                    Some((asked, _)) => now.saturating_sub(asked) >= hang_ms,
                    None if ms >= hang_ms => {
                        self.probe = Some((now, beat));
                        return Step::Probe;
                    }
                    None => false,
                }
            }
        };
        if !stuck {
            return Step::Nothing;
        }
        match self.reported {
            None => {
                self.reported = Some((now, beat, 1));
                Step::Report
            }
            Some((last, frame, n)) if n < 3 && now.saturating_sub(last) >= AGAIN_S * 1000 * n as u64 => {
                self.reported = Some((now, frame, n + 1));
                Step::Report
            }
            Some(_) => Step::Nothing,
        }
    }
}

/// The step of the window's painter (`egui_wgpu::PAINT_STAGE`) as text; `None` outside the painter.
fn paint_stage_text(stage: u8) -> Option<&'static str> {
    use eframe::egui_wgpu as w;
    match stage {
        w::PAINT_IDLE => None,
        w::PAINT_ACQUIRE => Some("acquiring the next image of the window surface (get_current_texture)"),
        w::PAINT_SUBMIT => Some("submitting the drawing to the graphics card (queue submit)"),
        w::PAINT_PRESENT => Some("presenting the image (present)"),
        _ => Some("preparing the drawing (textures, buffers, surface)"),
    }
}

fn paint_stage() -> u8 {
    eframe::egui_wgpu::PAINT_STAGE.load(Ordering::Relaxed)
}

fn start() {
    #[cfg(windows)]
    windows_stack::remember_ui_thread();
    let _ = sysdirs::thread::Builder::new().name("ui-watchdog".into()).spawn(|| {
        let mut w = Watch::default();
        loop {
            sysdirs::thread::sleep(Duration::from_secs(1));
            let look = Look {
                begin: FRAME_BEGIN.load(Ordering::Relaxed),
                end: FRAME_END.load(Ordering::Relaxed),
                beat: BEAT.load(Ordering::Relaxed),
                due: DUE.load(Ordering::Relaxed),
                painting: paint_stage() != eframe::egui_wgpu::PAINT_IDLE,
                now: now_ms(),
            };
            w.background = background_window() || HIDDEN.load(Ordering::Relaxed);
            match w.step(look) {
                Step::Nothing => {}
                Step::Probe => {
                    if let Some(c) = CTX.get() {
                        c.request_repaint();
                    }
                }
                Step::Wake => {
                    if let Some(wake) = WAKE.get() {
                        wake();
                    }
                }
                Step::LostWake(late) => lost_wake(late),
                Step::Report => report(where_now(look.begin, look.end, look.now), w.reported.map_or(1, |r| r.2), w.woken.is_some()),
                Step::Recovered => {
                    engine::log("ui watchdog: the window answers again");
                    crate::crash_log::start_note("ui watchdog: the window answers again");
                }
            }
        }
    });
}

/// A pass followed the direct wake of the window: log the lost wake-up (the first 20, then every 100th).
fn lost_wake(late_ms: u64) {
    let n = LOST_WAKES.fetch_add(1, Ordering::Relaxed) + 1;
    if n > 20 && n % 100 != 0 {
        return;
    }
    let pending = CTX.get().is_some_and(|c| c.has_requested_repaint());
    #[cfg(windows)]
    let pending = format!("{pending}; {}", windows_stack::messages_text());
    crate::log(&format!(
        "ui watchdog: lost wake-up ({n}. time) – a frame was due and the event loop ran no pass for {:.1} s (egui still \
         expects a frame: {pending}); the window was asked to redraw directly and a pass followed",
        late_ms as f64 / 1000.0
    ));
    if n == 1 {
        crate::crash_log::start_note("ui watchdog: lost wake-up of the event loop, the window was woken directly");
    }
}

/// Not focused or minimized at the last frame (see [`Watch::background`]).
fn background_window() -> bool {
    !FOCUSED.load(Ordering::Relaxed) || MINIMIZED.load(Ordering::Relaxed)
}

/// `woken`: the window was also asked to redraw directly (past egui and eframe) without a pass following.
fn report(at: Where, n: u32, woken: bool) {
    let place = PLACE.try_lock().map(|p| *p).unwrap_or("?");
    let what = match at {
        Where::FrameCode(ms) => format!("inside the frame code of graineo for {:.0} s{}", ms as f64 / 1000.0, if place.is_empty() || place == "frame code" { String::new() } else { format!(" (in: {place})") }),
        Where::After(ms) => match paint_stage_text(paint_stage()) {
            Some(stage) => format!("outside the frame code for {:.0} s, in the painter of the window: {stage} – graphics driver", ms as f64 / 1000.0),
            None => format!(
                "outside the frame code and outside the painter for {:.0} s: the event loop of the window ran no pass although a frame was asked for ({}) – it waits for window messages or is held in a loop of the system (moving, resizing, menu)",
                ms as f64 / 1000.0,
                if woken { "through egui and directly at the window" } else { "through egui" }
            ),
        },
        Where::Start => "before the first frame".into(),
    };
    // the context is only read when the UI thread is outside the frame code (inside, it may hold the lock)
    let pending = match at {
        Where::After(_) => CTX.get().map_or("?".to_string(), |c| c.has_requested_repaint().to_string()),
        _ => "?".to_string(),
    };
    let state = format!(
        "window showed: {}; window at the last pass: focused {}, minimized {}, hidden {}, popup or menu open {}; graphics interface {} (window: {}); egui expects a frame: {pending}; frames presented: {}; lost wake-ups so far: {}",
        shown_now(),
        FOCUSED.load(Ordering::Relaxed),
        MINIMIZED.load(Ordering::Relaxed),
        HIDDEN.load(Ordering::Relaxed),
        POPUP.load(Ordering::Relaxed),
        crate::graphics_api::current_backend().unwrap_or("default"),
        crate::graphics_api::window_backend().unwrap_or("?"),
        eframe::egui_wgpu::FRAMES_PRESENTED.load(Ordering::Relaxed),
        LOST_WAKES.load(Ordering::Relaxed),
    );
    // Windows: did messages reach the UI thread at all (an idle event loop that gets them but runs no pass, or none)?
    #[cfg(windows)]
    let state = format!("{state}; {}", windows_stack::messages_text());
    let background = if background_window() { " [background window]" } else { "" };
    let head = format!("ui watchdog: the UI thread does not answer ({n}. report){background}: {what}");
    engine::log(&format!("{head}; {state}"));
    let stack = ui_stack();
    for l in stack.lines() {
        engine::log(&format!("ui watchdog:   {l}"));
    }
    crate::crash_log::start_note(&format!("{head}; {state}"));
    crate::crash_log::note_hang(&head, &format!("{state}\n{stack}"));
}

/// The stack of the UI thread as text (as far as this system allows).
fn ui_stack() -> String {
    #[cfg(windows)]
    {
        windows_stack::capture()
    }
    #[cfg(target_os = "macos")]
    {
        // `sample` writes every thread with symbols next to the logs (one file per report). It samples for a second
        // and then needs a while for the symbols: not waited for, the watchdog goes on looking
        let Some((dir, _)) = engine::log::folder() else { return String::new() };
        let file = dir.join(format!("hang-sample-{}.txt", REPORTS.fetch_add(1, Ordering::Relaxed) + 1));
        let child = sysdirs::process::Command::new("/usr/bin/sample")
            .args([sysdirs::process::id().to_string(), "1".into(), "-mayDie".into(), "-file".into()])
            .arg(&file)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match child {
            Ok(mut c) => {
                sysdirs::thread::spawn(move || c.wait());
                format!("stack: sample of all threads in {}", file.display())
            }
            Err(e) => format!("stack: sample failed: {e}"),
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        "stack: not available on this system".into()
    }
}

/// Windows: the return addresses of the UI thread, walked with the unwind tables (x64) while it is held for a moment.
#[cfg(windows)]
mod windows_stack {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    static UI_THREAD: AtomicU32 = AtomicU32::new(0);

    /// Called on the UI thread.
    pub fn remember_ui_thread() {
        // SAFETY: plain call without arguments
        let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        UI_THREAD.store(id, Ordering::Relaxed);
        install_message_hooks(id);
    }

    /// Window messages the UI thread took from its queue or received (sent messages) so far, and the last one.
    static MESSAGES: AtomicU64 = AtomicU64::new(0);
    static LAST_MESSAGE: AtomicU32 = AtomicU32::new(0);
    /// [`MESSAGES`] at the end of the last frame.
    static MESSAGES_AT_FRAME: AtomicU64 = AtomicU64::new(0);

    /// Counts the window messages of the UI thread (hooks of this thread only): a report can then tell an event loop
    /// that gets no messages at all from one that gets them but runs no pass. Costs two atomic stores per message.
    fn install_message_hooks(thread: u32) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowsHookExW, WH_CALLWNDPROC, WH_GETMESSAGE};
        // SAFETY: hooks of our own thread with procedures of this module (no module handle needed for a thread hook)
        unsafe {
            SetWindowsHookExW(WH_GETMESSAGE, Some(got_message), std::ptr::null_mut(), thread);
            SetWindowsHookExW(WH_CALLWNDPROC, Some(sent_message), std::ptr::null_mut(), thread);
        }
    }

    fn count(message: u32) {
        MESSAGES.fetch_add(1, Ordering::Relaxed);
        LAST_MESSAGE.store(message, Ordering::Relaxed);
    }

    unsafe extern "system" fn got_message(code: i32, w: usize, l: isize) -> isize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CallNextHookEx, MSG, PM_REMOVE};
        // WH_GETMESSAGE: `l` points to the MSG; count each message once (when it is removed from the queue)
        if code >= 0 && w == PM_REMOVE as usize && l != 0 {
            count(unsafe { (*(l as *const MSG)).message });
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
    }

    unsafe extern "system" fn sent_message(code: i32, w: usize, l: isize) -> isize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CallNextHookEx, CWPSTRUCT};
        if code >= 0 && l != 0 {
            count(unsafe { (*(l as *const CWPSTRUCT)).message });
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
    }

    /// End of a frame (UI thread).
    pub fn frame_end() {
        MESSAGES_AT_FRAME.store(MESSAGES.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    /// For the report: messages since the last frame.
    pub fn messages_text() -> String {
        let since = MESSAGES.load(Ordering::Relaxed).saturating_sub(MESSAGES_AT_FRAME.load(Ordering::Relaxed));
        format!("window messages to the UI thread since the last frame: {since} (last 0x{:04x})", LAST_MESSAGE.load(Ordering::Relaxed))
    }

    #[cfg(target_arch = "x86_64")]
    pub fn capture() -> String {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Diagnostics::Debug::{GetThreadContext, RtlLookupFunctionEntry, RtlVirtualUnwind, CONTEXT, CONTEXT_FULL_AMD64, UNW_FLAG_NHANDLER};
        use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME};

        #[repr(C, align(16))]
        struct Aligned(CONTEXT);

        let id = UI_THREAD.load(Ordering::Relaxed);
        if id == 0 {
            return "stack: UI thread unknown".into();
        }
        // everything that allocates happens before the thread is held or after it runs again: the held thread may
        // own the heap lock
        let mut pcs = [0u64; 64];
        let mut n = 0usize;
        // SAFETY: Win32 calls on a thread handle of our own process; the context is aligned and zeroed as required
        unsafe {
            let h = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id);
            if h.is_null() {
                return "stack: UI thread not accessible".into();
            }
            if SuspendThread(h) == u32::MAX {
                CloseHandle(h);
                return "stack: UI thread could not be held".into();
            }
            let mut ctx: Aligned = std::mem::zeroed();
            ctx.0.ContextFlags = CONTEXT_FULL_AMD64;
            if GetThreadContext(h, &mut ctx.0) != 0 {
                let c = &mut ctx.0;
                while n < pcs.len() && c.Rip != 0 {
                    pcs[n] = c.Rip;
                    n += 1;
                    let mut base = 0u64;
                    let f = RtlLookupFunctionEntry(c.Rip, &mut base, std::ptr::null_mut());
                    if f.is_null() {
                        // leaf function: the return address lies on top of the stack
                        c.Rip = *(c.Rsp as *const u64);
                        c.Rsp += 8;
                    } else {
                        let mut data = std::ptr::null_mut();
                        let mut frame = 0u64;
                        RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, c.Rip, f, c, &mut data, &mut frame, std::ptr::null_mut());
                    }
                }
            }
            ResumeThread(h);
            CloseHandle(h);
        }
        if n == 0 {
            return "stack: empty".into();
        }
        let mut out = String::from("stack of the UI thread (module+offset, innermost first):");
        for &pc in &pcs[..n] {
            out.push_str(&format!("\n  {}", crate::crash_log::address_text(pc)));
        }
        out
    }

    #[cfg(not(target_arch = "x86_64"))]
    pub fn capture() -> String {
        "stack: only on x64".into()
    }
}

/// Test hook `GRAINEO_HANG_TEST=<s>` (only with `GRAINEO_DATA_DIR`): the UI thread spins in its frame code for 15 s,
/// that many seconds after the start – checks the report of the watchdog.
pub fn test_hang(ctx: &egui::Context) {
    static DONE: AtomicBool = AtomicBool::new(false);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() || DONE.load(Ordering::Relaxed) {
        return;
    }
    let Some(t) = engine::env::var("GRAINEO_HANG_TEST").ok().and_then(|v| v.parse::<f64>().ok()) else { return };
    if ctx.input(|i| i.time) < t {
        ctx.request_repaint_after(Duration::from_millis(200));
        return;
    }
    DONE.store(true, Ordering::Relaxed);
    let prev = set_place("hang test");
    let until = Instant::now() + Duration::from_secs(15);
    let mut x = 0u64;
    while Instant::now() < until {
        x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
    }
    set_place(prev);
}

/// Test hook `GRAINEO_WATCHDOG_TEST="lost@<s>,minimize@<s>,…"` (only with `GRAINEO_DATA_DIR`), each at that many
/// seconds after the start:
/// - `lost`: a frame counts as asked for (as the repaint observer would note it) without egui or eframe hearing of it –
///   a wake-up lost on its way. The watchdog must wake the window directly within about 2 s and log "ui watchdog: lost
///   wake-up". The window must otherwise be idle.
/// - `minimize`: minimizes the window (eframe then runs passes without frames). No hang may be reported.
///
/// Asks for no frame in between (an idle window stays idle), only one at each `minimize` time.
pub fn test_watchdog(ctx: &egui::Context) {
    static PLAN: std::sync::OnceLock<Vec<(bool, f64)>> = std::sync::OnceLock::new();
    static DONE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let mut first = false;
    // (minimize?, seconds)
    let plan = PLAN.get_or_init(|| {
        first = true;
        engine::env::var("GRAINEO_WATCHDOG_TEST")
            .unwrap_or_default()
            .split(',')
            .filter_map(|p| {
                let (kind, t) = p.trim().split_once('@')?;
                Some((kind == "minimize", t.parse().ok()?))
            })
            .collect()
    });
    let now = ctx.input(|i| i.time);
    if first {
        let start = Instant::now() - Duration::from_secs_f64(now.max(0.0));
        let lost: Vec<f64> = plan.iter().filter(|(m, _)| !m).map(|&(_, t)| t).collect();
        if !lost.is_empty() {
            let _ = sysdirs::thread::Builder::new().name("watchdog-test".into()).spawn(move || {
                for t in lost {
                    sysdirs::thread::sleep((start + Duration::from_secs_f64(t)).saturating_duration_since(Instant::now()));
                    crate::log(&format!("test: a wake-up gets lost ({t} s)"));
                    DUE.fetch_min(now_ms(), Ordering::Relaxed);
                }
            });
        }
    }
    let mut next: Option<f64> = None;
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    for (i, &(minimize, t)) in plan.iter().enumerate() {
        if !minimize || done.contains(&i) {
            continue;
        }
        if now >= t {
            done.push(i);
            crate::log(&format!("test: window minimized ({t} s)"));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        } else {
            next = Some(next.map_or(t, |n: f64| n.min(t)));
        }
    }
    if let Some(t) = next {
        ctx.request_repaint_after(Duration::from_secs_f64((t - now).max(0.01)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A look without a frame asked for and with an idle painter.
    fn look(begin: u64, end: u64, beat: u64, now: u64) -> Look {
        Look { begin, end, beat, due: NONE, painting: false, now }
    }

    /// The report names what the window showed; fixed names are copied only when they change.
    #[test]
    fn shown_text_is_kept() {
        set_shown("area photos-single, tool Retouch, dialog prefs:Bibliothek");
        assert_eq!(shown_now(), "area photos-single, tool Retouch, dialog prefs:Bibliothek");
        set_shown("area print");
        assert_eq!(shown_now(), "area print");
    }

    #[test]
    fn place_from_the_marks() {
        assert_eq!(where_now(0, 0, 500), Where::Start);
        assert_eq!(where_now(1000, 900, 4000), Where::FrameCode(3000));
        assert_eq!(where_now(1000, 1010, 4000), Where::After(2990));
    }

    /// An idle window is asked for a frame and answers: no report. A spinning frame code is reported once, again after
    /// a minute, and the recovery is said.
    #[test]
    fn idle_is_no_hang_but_a_spinning_frame_is() {
        let mut w = Watch::default();
        // idle 11 s after the last frame: probe, a frame comes, nothing reported
        assert_eq!(w.step(look(1_000, 1_010, 1, 12_000)), Step::Probe);
        assert_eq!(w.step(look(12_005, 12_020, 2, 13_000)), Step::Nothing);
        assert!(w.probe.is_none());
        // frame code since 10 s: report
        assert_eq!(w.step(look(20_000, 12_020, 3, 25_000)), Step::Nothing);
        assert_eq!(w.step(look(20_000, 12_020, 3, 30_000)), Step::Report);
        assert_eq!(w.step(look(20_000, 12_020, 3, 31_000)), Step::Nothing);
        assert_eq!(w.step(look(20_000, 12_020, 3, 90_000)), Step::Report, "again after a minute");
        assert_eq!(w.step(look(20_000, 12_020, 3, 95_000)), Step::Nothing);
        // the frame ended and a new pass came: answering again
        assert_eq!(w.step(look(96_000, 95_500, 4, 96_100)), Step::Recovered);
        assert_eq!(w.step(look(96_000, 96_010, 4, 97_000)), Step::Nothing);
    }

    /// No frame after the probe: the UI thread hangs outside the frame code (drawing, presenting, event loop).
    #[test]
    fn no_answer_to_the_probe_is_a_hang() {
        let mut w = Watch::default();
        assert_eq!(w.step(look(1_000, 1_010, 1, 11_500)), Step::Probe);
        // (a background window going without frames is never probed or reported: see background_window_is_not_probed)
        assert_eq!(w.step(look(1_000, 1_010, 1, 15_000)), Step::Nothing);
        assert_eq!(w.step(look(1_000, 1_010, 1, 21_500)), Step::Report);
        assert_eq!(w.step(look(1_000, 1_010, 1, 22_500)), Step::Nothing);
    }

    /// The probe is a repaint request too (due at once): unanswered, the window is woken directly; a pass then is a
    /// lost wake-up, not a hang. Without a pass after the wake it is reported as before.
    #[test]
    fn a_swallowed_probe_wakes_the_window() {
        let mut w = Watch::default();
        assert_eq!(w.step(look(1_000, 1_010, 1, 11_500)), Step::Probe);
        let due = 11_500;
        assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 1, 12_500) }), Step::Nothing, "not yet overdue");
        assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 1, 13_500) }), Step::Wake);
        assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 1, 14_500) }), Step::Nothing, "woken once");
        // the pass after the wake
        assert!(matches!(w.step(look(15_000, 15_010, 2, 15_500)), Step::LostWake(_)));
        assert_eq!(w.step(look(15_000, 15_010, 2, 16_500)), Step::Nothing);

        // no pass after the wake either: a hang, reported once
        let mut w = Watch::default();
        assert_eq!(w.step(look(1_000, 1_010, 1, 11_500)), Step::Probe);
        assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 1, 13_500) }), Step::Wake);
        assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 1, 21_500) }), Step::Report);
        assert!(w.woken.is_some(), "the report says the window was woken directly");
    }

    /// A frame asked for (here 500 ms ahead) that does not come within LATE_MS after it was due, without any pass in
    /// between: woken long before the 10 s of the probe.
    #[test]
    fn an_overdue_frame_without_a_pass_is_a_lost_wake_up() {
        let mut w = Watch::default();
        assert_eq!(w.step(look(1_000, 1_010, 1, 1_100)), Step::Nothing);
        let due = 1_600;
        assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 1, 2_100) }), Step::Nothing);
        assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 1, 3_100) }), Step::Wake);
        assert_eq!(w.step(look(3_200, 3_210, 2, 4_100)), Step::LostWake(4_100 - due));
    }

    /// No wake when a pass came after the due time (eframe ran the app logic only, e.g. a window that withholds its
    /// redraw), while the painter is busy (that is the graphics driver, reported as a hang), or inside the frame code.
    #[test]
    fn no_wake_while_passes_come_or_the_painter_or_frame_code_runs() {
        let due = 1_600;
        let mut w = Watch::default();
        assert_eq!(w.step(look(1_000, 1_010, 1, 1_100)), Step::Nothing);
        // a logic-only pass at 2 s (no frame: the due time stays)
        assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 2, 2_100) }), Step::Nothing);
        for now in [3_100, 4_100, 8_100] {
            assert_eq!(w.step(Look { due, ..look(1_000, 1_010, 2, now) }), Step::Nothing);
        }

        let mut w = Watch::default();
        assert_eq!(w.step(look(1_000, 1_010, 1, 1_100)), Step::Nothing);
        for now in [3_100, 4_100, 8_100] {
            assert_eq!(w.step(Look { due, painting: true, ..look(1_000, 1_010, 1, now) }), Step::Nothing);
        }

        let mut w = Watch::default();
        assert_eq!(w.step(look(1_000, 900, 1, 1_100)), Step::Nothing);
        for now in [3_100, 4_100, 8_100] {
            assert_eq!(w.step(Look { due, ..look(1_000, 900, 1, now) }), Step::Nothing);
        }
    }

    /// A hidden window (minimized, covered) runs no frames, only passes of the event loop: never a hang.
    #[test]
    fn hidden_window_without_frames_is_no_hang() {
        let mut w = Watch::default();
        // each probe is answered by a pass (App::logic), no frame begins
        let mut beat = 1;
        for t in (11_000..120_000).step_by(1_000) {
            let s = w.step(look(1_000, 1_010, beat, t));
            assert!(matches!(s, Step::Nothing | Step::Probe), "{s:?} at {t}");
            if s == Step::Probe {
                beat += 1;
            }
        }
        assert!(beat > 2, "probed while hidden");
    }

    #[test]
    fn background_window_is_not_probed() {
        let mut w = Watch { background: true, ..Watch::default() };
        // no frame for a long time while unfocused: neither a probe, a wake nor a report
        for t in [12_000, 30_000, 120_000] {
            assert_eq!(w.step(Look { due: 5_000, ..look(1_000, 1_010, 1, t) }), Step::Nothing);
        }
        // stuck inside the frame code: still reported
        assert_eq!(w.step(look(200_000, 1_010, 1, 215_000)), Step::Report);
    }
}
