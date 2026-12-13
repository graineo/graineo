//! Diagnostic switch `GRAINEO_WAKE_TRACE=1`: writes how eframe schedules frames into the log (its own `log::trace!`
//! lines: repaint requests reaching eframe, repaints scheduled or dropped as outdated, redraws asked of the window,
//! overdue redraws, and why the loop woke). For tracing a window that sleeps although a frame was asked for (issues
//! #19/#21, `ui_watchdog` "lost wake-up") on a tester's machine; without the switch nothing is installed.

use std::sync::atomic::{AtomicU32, Ordering};

/// Lines at most (the log file has its own size limit).
const MAX_LINES: u32 = 20_000;

static LINES: AtomicU32 = AtomicU32::new(0);

struct Trace;

impl log::Log for Trace {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.target().starts_with("eframe::native")
    }

    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let n = LINES.fetch_add(1, Ordering::Relaxed);
        if n < MAX_LINES {
            crate::log(&format!("wake trace: {}", r.args()));
        } else if n == MAX_LINES {
            crate::log("wake trace: line limit reached, no more lines");
        }
    }

    fn flush(&self) {}
}

/// Installs the trace when the switch is set (before the window is created).
pub fn install() {
    if engine::env::var("GRAINEO_WAKE_TRACE").as_deref() != Ok("1") {
        return;
    }
    static TRACE: Trace = Trace;
    if log::set_logger(&TRACE).is_ok() {
        log::set_max_level(log::LevelFilter::Trace);
        crate::log("wake trace: on (eframe's frame scheduling is logged)");
    }
}
