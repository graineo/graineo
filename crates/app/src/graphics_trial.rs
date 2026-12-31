//! Trial period after a manual change of the graphics interface, and the emergency exit at the start (Issue #21:
//! a user chose OpenGL on Windows, the window stayed black although it drew, and the setting was out of reach).
//!
//! **Trial**: changing "Grafikschnittstelle" in the settings remembers the confirmed interface in `graphicsApiTrial`
//! (`{"previous", "new", "started"}`). The next start with the new interface marks the trial as started and asks
//! "Ist das Bild in Ordnung?" with a countdown; only "Behalten" ends it. "Zurück zu …", the end of the countdown, or
//! a start that finds the trial already started (the previous run ended without an answer: black window closed,
//! process killed) return to the previous interface; the first two restart graineo at once.
//!
//! **Emergency exit**: Shift held at the start (Windows: before the window exists; macOS: same moment; Linux: not
//! available without a window) sets the interface to `auto`, clears the automatic chain and any trial, and says so
//! once in the title bar.
//!
//! **Test hooks** (only with `GRAINEO_DATA_DIR`): `GRAINEO_GRAPHICS_TRIAL=<s>` length of the countdown (default 15);
//! `GRAINEO_GRAPHICS_TRIAL_ANSWER=keep|back@<s>` answers the question like the button;
//! `GRAINEO_START_SHIFT=1` behaves as if Shift were held at the start.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use eframe::egui;

const KEY: &str = "graphicsApiTrial";
const SECONDS: f64 = 15.0;

/// A pending trial as stored in the settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    pub previous: String,
    pub new: String,
    /// a start with the new interface already ran (and did not confirm)
    pub started: bool,
}

/// What the start does about the interface. Pure result of [`decide`].
#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    /// nothing pending
    Keep,
    /// first start with the new interface: ask
    Ask(Trial),
    /// the trial was not confirmed: back to the previous interface
    Revert(Trial),
    /// Shift held: back to automatic, trial and chain cleared
    ResetAuto,
}

/// Decision at the start from the stored trial and the Shift key. Pure for the test.
pub fn decide(trial: Option<Trial>, shift: bool) -> Decision {
    if shift {
        return Decision::ResetAuto;
    }
    match trial {
        None => Decision::Keep,
        Some(t) if t.started => Decision::Revert(t),
        Some(t) => Decision::Ask(t),
    }
}

/// The trial a change from `confirmed` (the interface in use before, or the `previous` of a trial still pending) to
/// `choice` leaves (`None`: back to the confirmed one, nothing to try). Pure for the test.
pub fn after_change(pending: Option<Trial>, current: &str, choice: &str) -> Option<Trial> {
    let previous = pending.map_or_else(|| current.to_string(), |t| t.previous);
    (previous != choice).then(|| Trial { previous, new: choice.to_string(), started: false })
}

fn read() -> Option<Trial> {
    let v = library::settings::value(KEY);
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    Some(Trial { previous: s("previous")?, new: s("new")?, started: v.get("started").and_then(|x| x.as_bool()).unwrap_or(false) })
}

fn write(t: Option<&Trial>) {
    let v = t.map_or(serde_json::Value::Null, |t| serde_json::json!({"previous": t.previous, "new": t.new, "started": t.started}));
    library::settings::set(KEY, v);
}

/// Called by `graphics_api::set` before the new setting is saved.
pub fn note_change(current: &str, choice: &str) {
    let t = after_change(read(), current, choice);
    match &t {
        Some(t) => crate::crash_log::start_note(&format!("graphics trial: pending {} -> {}", t.previous, t.new)),
        None => crate::crash_log::start_note("graphics trial: back to the confirmed interface, nothing pending"),
    }
    write(t.as_ref());
}

/// Clear the trial (also used by the emergency exit and when the automatic chain is reset).
pub fn clear() {
    write(None);
}

/// The interface on trial is not there: no question, the choice stays.
pub fn nothing_to_ask() {
    if ASK.lock().unwrap().take().is_some() {
        clear();
    }
}

static ASK: Mutex<Option<Trial>> = Mutex::new(None);
static SHIFT_NOTICE: AtomicBool = AtomicBool::new(false);
static STARTED_AT: Mutex<Option<f64>> = Mutex::new(None);

fn test_on() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some()
}

fn countdown() -> f64 {
    test_on().then(|| engine::env::var("GRAINEO_GRAPHICS_TRIAL").ok()?.parse::<f64>().ok()).flatten().unwrap_or(SECONDS)
}

/// Test hook `GRAINEO_GRAPHICS_TRIAL_ANSWER=keep|back@<s>`: answers like the button, s seconds after the question.
fn test_answer(elapsed: f64) -> Option<crate::dialog::Answer> {
    if !test_on() {
        return None;
    }
    let v = engine::env::var("GRAINEO_GRAPHICS_TRIAL_ANSWER").ok()?;
    let (what, at) = v.split_once('@')?;
    (elapsed >= at.trim().parse::<f64>().ok()?).then_some(())?;
    match what.trim() {
        "keep" => Some(crate::dialog::Answer::Primary),
        "back" => Some(crate::dialog::Answer::Cancel),
        _ => None,
    }
}

/// Is Shift held right now (before the window exists)?
fn shift_held() -> bool {
    if test_on() && engine::env::var("GRAINEO_START_SHIFT").as_deref() == Ok("1") {
        return true;
    }
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn GetAsyncKeyState(key: i32) -> i16;
        }
        const VK_SHIFT: i32 = 0x10;
        // high bit: the key is down now
        return unsafe { GetAsyncKeyState(VK_SHIFT) } < 0;
    }
    #[cfg(target_os = "macos")]
    {
        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGEventSourceFlagsState(state: i32) -> u64;
        }
        // kCGEventSourceStateCombinedSessionState, kCGEventFlagMaskShift
        return unsafe { CGEventSourceFlagsState(0) } & 0x0002_0000 != 0;
    }
    #[allow(unreachable_code)]
    false
}

/// First thing at the start, before `graphics_api::at_start` hands the interface to wgpu.
pub fn at_start() {
    // the emergency exit only where the interface can be chosen (Windows, Linux, test hooks)
    let shift = crate::graphics_api::offered() && shift_held();
    match decide(read(), shift) {
        Decision::Keep => {}
        Decision::ResetAuto => {
            crate::graphics_api::apply("auto");
            clear();
            SHIFT_NOTICE.store(true, Ordering::Relaxed);
            crate::crash_log::start_note("graphics trial: Shift held at the start, graphics interface reset to auto");
        }
        Decision::Revert(t) => {
            crate::graphics_api::apply(&t.previous);
            clear();
            crate::crash_log::start_note(&format!("graphics trial: {} was not confirmed (previous run ended without an answer), back to {}", t.new, t.previous));
        }
        Decision::Ask(mut t) => {
            t.started = true;
            write(Some(&t));
            crate::crash_log::start_note(&format!("graphics trial: started with {} (previous {})", t.new, t.previous));
            *ASK.lock().unwrap() = Some(t);
        }
    }
}

/// Text of the one-line message after the emergency exit, once.
pub fn take_shift_notice() -> Option<String> {
    SHIFT_NOTICE.swap(false, Ordering::Relaxed).then(|| crate::tr("Grafikschnittstelle auf Automatisch zurückgesetzt (⇧ beim Start)").to_string())
}

fn revert_and_restart(t: &Trial, why: &str) {
    crate::graphics_api::apply(&t.previous);
    clear();
    crate::crash_log::start_note(&format!("graphics trial: {why}, back to {} and restart", t.previous));
    if crate::crash_log::relaunch() {
        crate::crash_log::hard_exit(0);
    }
}

/// The question after a manual change, with its countdown (each frame while a trial runs).
pub fn show(ctx: &egui::Context) {
    let Some(t) = ASK.lock().unwrap().clone() else { return };
    let now = ctx.input(|i| i.time);
    let start = *STARTED_AT.lock().unwrap().get_or_insert(now);
    let left = (countdown() - (now - start)).max(0.0);
    if left <= 0.0 {
        *ASK.lock().unwrap() = None;
        revert_and_restart(&t, "no answer within the countdown");
        return;
    }
    let new = crate::tr(crate::graphics_api::label(&t.new)).to_string();
    let back = crate::trf!("Zurück zu {api}", api = crate::tr(crate::graphics_api::label(&t.previous)));
    let buttons = crate::dialog::Buttons { cancel: &back, primary: Some((crate::tr("Behalten"), crate::dialog::Style::Normal, true)), enter: crate::dialog::Enter::Auto };
    let answer = crate::dialog::show_closing(
        ctx,
        "graphics-trial",
        &crate::trf!("Grafikschnittstelle: {api}", api = new),
        crate::dialog::WIDTH,
        |ui| {
            crate::dialog::text(ui, crate::tr("Ist das Bild in Ordnung?"));
            crate::dialog::hint(ui, &crate::trf!("Ohne Antwort kehrt graineo in {s} s zur vorigen Einstellung zurück.", s = left.ceil() as u32));
        },
        buttons,
        crate::dialog::Closing::EscOnly,
    );
    // Esc = the safe way back; the test hook answers like a click
    let answer = test_answer(now - start).unwrap_or(answer);
    match answer {
        crate::dialog::Answer::Primary => {
            *ASK.lock().unwrap() = None;
            clear();
            crate::crash_log::start_note(&format!("graphics trial: {} confirmed", t.new));
        }
        crate::dialog::Answer::Cancel => {
            *ASK.lock().unwrap() = None;
            revert_and_restart(&t, "user chose to go back");
        }
        crate::dialog::Answer::Open => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trial(started: bool) -> Trial {
        Trial { previous: "auto".into(), new: "gl".into(), started }
    }

    #[test]
    fn start_decision_table() {
        let cases = [
            (None, false, Decision::Keep),
            (Some(trial(false)), false, Decision::Ask(trial(false))),
            (Some(trial(true)), false, Decision::Revert(trial(true))),
            (Some(trial(true)), true, Decision::ResetAuto),
            (None, true, Decision::ResetAuto),
        ];
        for (t, shift, want) in cases {
            assert_eq!(decide(t.clone(), shift), want, "{t:?} shift={shift}");
        }
    }

    #[test]
    fn confirmed_trial_keeps_the_interface() {
        // "Behalten" clears the trial: the next start keeps it
        assert_eq!(decide(None, false), Decision::Keep);
    }

    #[test]
    fn change_keeps_the_confirmed_interface_as_previous() {
        assert_eq!(after_change(None, "auto", "gl"), Some(trial(false)));
        // changing again while a trial is pending: still back to the confirmed one
        assert_eq!(after_change(Some(trial(true)), "gl", "vulkan"), Some(Trial { previous: "auto".into(), new: "vulkan".into(), started: false }));
        // back to the confirmed one: nothing to try
        assert_eq!(after_change(Some(trial(false)), "gl", "auto"), None);
    }
}
