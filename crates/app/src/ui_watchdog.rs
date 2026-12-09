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
//!   the frame code: drawing and presenting (graphics driver), or the event loop of the window.
//!
//! A hang is reported in the trace log, the start log and `crash.log` (all in the logs folder) with the place, the
//! state of the window at the last frame (focus, minimized, popup open) and the stack of the UI thread: on Windows
//! the return addresses as `module+offset` (the UI thread is held for a moment, its stack walked with the unwind
//! tables of the modules), on macOS a `sample` of the whole process next to the logs (`hang-sample-<n>.txt`). It is
//! reported again after a minute (two stacks tell a spinning loop from a wait) and when the window answers again.
//! The watchdog never ends or changes anything – it only writes.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui;

/// Seconds without an answer that count as a hang.
const HANG_S: u64 = 10;
/// Seconds after the first report before the second (a second stack).
const AGAIN_S: u64 = 60;

/// Milliseconds since [`epoch`] (0 = never).
static FRAME_BEGIN: AtomicU64 = AtomicU64::new(0);
static FRAME_END: AtomicU64 = AtomicU64::new(0);
/// Passes of the event loop for the app (`App::logic`: every frame, and also while the window is hidden, when eframe
/// runs no frame at all).
static BEAT: AtomicU64 = AtomicU64::new(0);
/// The window was hidden (minimized or covered) at the last pass.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// Window state at the last frame.
static FOCUSED: AtomicBool = AtomicBool::new(true);
static MINIMIZED: AtomicBool = AtomicBool::new(false);
static POPUP: AtomicBool = AtomicBool::new(false);
/// Part of the frame code the UI thread is in (`frame_watch::section`), for the report.
static PLACE: Mutex<&'static str> = Mutex::new("");
static CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();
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

/// Start of the app's frame code (every frame, UI thread). Starts the watchdog at the first frame.
pub fn frame_begin(ctx: &egui::Context) {
    FRAME_BEGIN.store(now_ms(), Ordering::Relaxed);
    let (focused, minimized) = ctx.input(|i| (i.viewport().focused.unwrap_or(true), i.viewport().minimized.unwrap_or(false)));
    FOCUSED.store(focused, Ordering::Relaxed);
    MINIMIZED.store(minimized, Ordering::Relaxed);
    POPUP.store(egui::Popup::is_any_open(ctx) || ctx.any_popup_open(), Ordering::Relaxed);
    set_place("frame code");
    if CTX.set(ctx.clone()).is_ok() {
        start();
    }
}

/// Each pass of the event loop for the app (`App::logic`, UI thread): the loop is alive, also while the window is
/// hidden and no frame runs.
pub fn beat(ctx: &egui::Context) {
    HIDDEN.store(ctx.input(|i| i.viewport().visible() == Some(false)), Ordering::Relaxed);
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
    /// report a hang (first or again)
    Report,
    /// the window answers again after a reported hang
    Recovered,
}

#[derive(Default, Debug)]
struct Watch {
    /// when a pass was asked for (ms), and the pass count seen then
    probe: Option<(u64, u64)>,
    /// reports of the current hang (ms of the last), pass count it belongs to, number
    reported: Option<(u64, u64, u32)>,
    /// the window was a background window at the last frame (not focused or minimized, so no input reached it):
    /// macOS lets such a window go without frames (tester logs 1.8.0: false hang reports with samples). No probe and
    /// no report outside the frame code then; a hang inside the frame code is still reported, marked as such.
    background: bool,
}

impl Watch {
    /// `begin`, `end`: marks of the frame code; `beat`: passes of the event loop.
    fn step(&mut self, begin: u64, end: u64, beat: u64, now: u64) -> Step {
        let hang_ms = HANG_S * 1000;
        // a new pass since the hang was reported: answering again
        if let Some((_, seen, _)) = self.reported {
            if beat != seen {
                self.reported = None;
                self.probe = None;
                return Step::Recovered;
            }
        }
        let stuck = match where_now(begin, end, now) {
            Where::Start => false,
            Where::FrameCode(ms) => ms >= hang_ms,
            Where::After(_) if self.background => {
                self.probe = None;
                false
            }
            Where::After(ms) => {
                match self.probe {
                    // a pass came after the probe: idle (or hidden), all well
                    Some((_, seen)) if seen != beat => {
                        self.probe = None;
                        false
                    }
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

fn start() {
    #[cfg(windows)]
    windows_stack::remember_ui_thread();
    let _ = std::thread::Builder::new().name("ui-watchdog".into()).spawn(|| {
        let mut w = Watch::default();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let (begin, end, beat, now) = (FRAME_BEGIN.load(Ordering::Relaxed), FRAME_END.load(Ordering::Relaxed), BEAT.load(Ordering::Relaxed), now_ms());
            w.background = background_window();
            match w.step(begin, end, beat, now) {
                Step::Nothing => {}
                Step::Probe => {
                    if let Some(c) = CTX.get() {
                        c.request_repaint();
                    }
                }
                Step::Report => report(where_now(begin, end, now), w.reported.map_or(1, |r| r.2)),
                Step::Recovered => {
                    crate::log("ui watchdog: the window answers again");
                    crate::crash_log::start_note("ui watchdog: the window answers again");
                }
            }
        }
    });
}

/// Not focused or minimized at the last frame (see [`Watch::background`]).
fn background_window() -> bool {
    !FOCUSED.load(Ordering::Relaxed) || MINIMIZED.load(Ordering::Relaxed)
}

fn report(at: Where, n: u32) {
    let place = PLACE.try_lock().map(|p| *p).unwrap_or("?");
    let what = match at {
        Where::FrameCode(ms) => format!("inside the frame code of graineo for {:.0} s{}", ms as f64 / 1000.0, if place.is_empty() || place == "frame code" { String::new() } else { format!(" (in: {place})") }),
        Where::After(ms) => format!(
            "outside the frame code for {:.0} s and no pass of the event loop after asking for one: drawing/presenting (graphics driver) or the event loop of the window",
            ms as f64 / 1000.0
        ),
        Where::Start => "before the first frame".into(),
    };
    let state = format!(
        "window at the last frame: focused {}, minimized {}, hidden at the last pass {}, popup or menu open {}; graphics interface {} (window: {})",
        FOCUSED.load(Ordering::Relaxed),
        MINIMIZED.load(Ordering::Relaxed),
        HIDDEN.load(Ordering::Relaxed),
        POPUP.load(Ordering::Relaxed),
        crate::graphics_api::current_backend().unwrap_or("default"),
        crate::graphics_api::window_backend().unwrap_or("?"),
    );
    // Windows: did messages reach the UI thread at all (an idle event loop that gets them but runs no pass, or none)?
    #[cfg(windows)]
    let state = format!("{state}; {}", windows_stack::messages_text());
    let background = if background_window() { " [background window]" } else { "" };
    let head = format!("ui watchdog: the UI thread does not answer ({n}. report){background}: {what}");
    crate::log(&format!("{head}; {state}"));
    let stack = ui_stack();
    for l in stack.lines() {
        crate::log(&format!("ui watchdog:   {l}"));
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
        let Some((dir, _)) = crate::crash_log::folder() else { return String::new() };
        let file = dir.join(format!("hang-sample-{}.txt", REPORTS.fetch_add(1, Ordering::Relaxed) + 1));
        let child = std::process::Command::new("/usr/bin/sample")
            .args([std::process::id().to_string(), "1".into(), "-mayDie".into(), "-file".into()])
            .arg(&file)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match child {
            Ok(mut c) => {
                std::thread::spawn(move || c.wait());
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
    if crate::env::var_os("GRAINEO_DATA_DIR").is_none() || DONE.load(Ordering::Relaxed) {
        return;
    }
    let Some(t) = crate::env::var("GRAINEO_HANG_TEST").ok().and_then(|v| v.parse::<f64>().ok()) else { return };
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(w.step(1_000, 1_010, 1, 12_000), Step::Probe);
        assert_eq!(w.step(12_005, 12_020, 2, 13_000), Step::Nothing);
        assert!(w.probe.is_none());
        // frame code since 10 s: report
        assert_eq!(w.step(20_000, 12_020, 3, 25_000), Step::Nothing);
        assert_eq!(w.step(20_000, 12_020, 3, 30_000), Step::Report);
        assert_eq!(w.step(20_000, 12_020, 3, 31_000), Step::Nothing);
        assert_eq!(w.step(20_000, 12_020, 3, 90_000), Step::Report, "again after a minute");
        assert_eq!(w.step(20_000, 12_020, 3, 95_000), Step::Nothing);
        // the frame ended and a new pass came: answering again
        assert_eq!(w.step(96_000, 95_500, 4, 96_100), Step::Recovered);
        assert_eq!(w.step(96_000, 96_010, 4, 97_000), Step::Nothing);
    }

    /// No frame after the probe: the UI thread hangs outside the frame code (drawing, presenting, event loop).
    #[test]
    fn no_answer_to_the_probe_is_a_hang() {
        let mut w = Watch::default();
        assert_eq!(w.step(1_000, 1_010, 1, 11_500), Step::Probe);
        // (a background window going without frames is never probed or reported: see background_window_is_not_probed)
        assert_eq!(w.step(1_000, 1_010, 1, 15_000), Step::Nothing);
        assert_eq!(w.step(1_000, 1_010, 1, 21_500), Step::Report);
        assert_eq!(w.step(1_000, 1_010, 1, 22_500), Step::Nothing);
    }

    /// A hidden window (minimized, covered) runs no frames, only passes of the event loop: never a hang.
    #[test]
    fn hidden_window_without_frames_is_no_hang() {
        let mut w = Watch::default();
        // each probe is answered by a pass (App::logic), no frame begins
        let mut beat = 1;
        for t in (11_000..120_000).step_by(1_000) {
            let s = w.step(1_000, 1_010, beat, t);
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
        // no frame for a long time while unfocused: neither a probe nor a report
        for t in [12_000, 30_000, 120_000] {
            assert_eq!(w.step(1_000, 1_010, 1, t), Step::Nothing);
        }
        // stuck inside the frame code: still reported
        assert_eq!(w.step(200_000, 1_010, 1, 215_000), Step::Report);
    }
}
