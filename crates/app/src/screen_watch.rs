//! Notices while the app idles that a screen came or went: egui passes no such event on. A thread compares the screens
//! every two seconds, only while somebody wants to know (`second_window.rs`), and wakes the main window on a change.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use eframe::egui;

const POLL: Duration = Duration::from_secs(2);

static CHANGES: AtomicU64 = AtomicU64::new(0);
static STOP: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);

/// Number of changes so far.
pub(crate) fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

pub(crate) fn start(ctx: &egui::Context) {
    let mut stop = STOP.lock().unwrap_or_else(|e| e.into_inner());
    if stop.is_some() {
        return;
    }
    let (tx, rx) = mpsc::channel::<()>();
    let ctx = ctx.clone();
    let _ = sysdirs::thread::Builder::new().name("screen-watch".into()).spawn(move || {
        let mut last = screens();
        let mut settling = false;
        // ends with the sender (`stop`)
        while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(POLL) {
            let now = screens();
            let changed = now != last;
            // once more a moment later: the system moves windows and names the screen only then
            if changed || settling {
                CHANGES.fetch_add(1, Ordering::Relaxed);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            settling = changed;
            last = now;
        }
    });
    *stop = Some(tx);
}

pub(crate) fn stop() {
    *STOP.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Something that differs when a screen comes, goes or changes its size.
fn screens() -> Vec<i64> {
    let mut v = platform();
    v.push(crate::external_screen::fake_screen().is_some() as i64);
    v
}

#[cfg(target_os = "macos")]
fn platform() -> Vec<i64> {
    use objc2_core_graphics::{CGDisplayBounds, CGGetActiveDisplayList};
    let (mut ids, mut n) = ([0u32; 16], 0u32);
    // SAFETY: fills at most 16 ids; may be called on any thread
    let _ = unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut n) };
    ids.iter()
        .take(n as usize)
        .flat_map(|id| {
            let r = CGDisplayBounds(*id);
            [*id as i64, r.origin.x as i64, r.origin.y as i64, r.size.width as i64, r.size.height as i64]
        })
        .collect()
}

#[cfg(windows)]
fn platform() -> Vec<i64> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
    // SAFETY: plain reads
    [SM_CMONITORS, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|m| unsafe { GetSystemMetrics(m) } as i64).to_vec()
}

/// The connectors of the graphics cards: 1 = something is plugged in.
#[cfg(all(unix, not(target_os = "macos")))]
fn platform() -> Vec<i64> {
    let mut list: Vec<_> = std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten().map(|e| e.path()).collect();
    list.sort();
    list.iter().filter_map(|p| std::fs::read_to_string(p.join("status")).ok()).map(|s| (s.trim() == "connected") as i64).collect()
}

#[cfg(target_family = "wasm")]
fn platform() -> Vec<i64> {
    Vec::new()
}
