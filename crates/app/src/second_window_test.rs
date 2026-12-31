//! Test hooks of the second window (`second_window.rs`), only with `GRAINEO_DATA_DIR`:
//!
//! - `GRAINEO_SECOND_WINDOW="open@3;zoom=100@6;key=5@7;fullscreen@8;close@9"`: each once, seconds after the first
//!   frame. `open`/`close` press the button, `zoom=100`/`zoom=fit` press Z/⌘0 in the window, `key=[cmd+][shift+][alt+]<egui name>`
//!   presses a key in the second window (through its raw input, like a real one), `fullscreen` presses F there,
//!   `mode=follow|hover|hold` chooses in the menu of the button (hold: takes the active photo anew), `click=u:v`,
//!   `move=u:v` (the bar appears), `drag=u:v:u2:v2` and `wheel=u:v:<notches>` use the mouse there (fractions of the window),
//!   `slow=<n>` makes the growing photo ("Überfahren") n times slower (screenshots of its stages),
//!   `place=x:y:w:h` drags the window there (units of the desktop), `screen=<name>` chooses a screen in the menu. What
//!   happens is written to stderr as `second-window: …`.
//! - `GRAINEO_SECOND_WINDOW_SHOT="<png>@<s>[,<png>@<s>]"`: screenshots of the second window.
//! - `GRAINEO_SECOND_WINDOW_FRAMES=1`: `second-window-frames main=<n> second=<n> ui=<ms>` each second: frames of both
//!   windows and what the UI thread computed (its processor time, so a busy machine does not change it; 0 on Windows).
//!   Asks for no frame itself.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use eframe::egui;
use sysdirs::clock::Instant;

use crate::second_window::viewport_id;
use crate::second_window_mode::Mode;
use crate::App;

fn var(name: &str) -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    engine::env::var(name).ok().filter(|v| !v.is_empty())
}

fn hooked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| var("GRAINEO_SECOND_WINDOW").is_some())
}

/// A line of the trace.
pub(crate) fn trace(text: &str) {
    if hooked() {
        eprintln!("second-window: {text}");
    }
}

pub(crate) fn view(percent: f32, pan: egui::Vec2, moving: bool) {
    if !moving {
        trace(&format!("view {percent:.0} % pan {:.0},{:.0}", pan.x, pan.y));
    }
}

/// How many times slower a photo grows (thousandths).
static PACE: AtomicU32 = AtomicU32::new(1000);

pub(crate) fn pace() -> f64 {
    PACE.load(Ordering::Relaxed) as f64 / 1000.0
}

/// A pass of the second window: how the growing photo is drawn (`None`: nothing grows). Traces its first and last pass.
pub(crate) fn grows(step: Option<crate::second_window_grow::Step>) {
    static RUNNING: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
    if !hooked() {
        return;
    }
    let mut run = RUNNING.lock().unwrap();
    match (step, run.as_mut()) {
        (Some(_), Some((_, n))) => *n += 1,
        (Some(s), None) => {
            trace(&format!("grows from {:.0}x{:.0}", s.under.x, s.under.y));
            *run = Some((Instant::now(), 1));
        }
        (None, Some((t, n))) => {
            trace(&format!("grown in {} ms, {n} frames", t.elapsed().as_millis()));
            *run = None;
        }
        (None, None) => {}
    }
}

/// What the hook does at a time.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Open,
    Close,
    /// a key pressed in the second window
    Key(egui::Key, egui::Modifiers),
    Click([f32; 2]),
    /// from, to
    Drag([f32; 4]),
    /// place, notches
    Wheel([f32; 3]),
    Shot(String),
    /// the behaviour chosen as in the menu of the button
    Mode(Mode),
    /// the growing photo this many times slower
    Slow(f32),
    /// pointer moved to a place
    Move([f32; 2]),
    /// the window dragged there (units of the desktop)
    Place([f32; 4]),
    /// a screen chosen in the menu of the button
    Screen(String),
}

fn key(spec: &str) -> Option<Step> {
    let mut m = egui::Modifiers::NONE;
    let mut name = spec.trim();
    while let Some((pre, rest)) = name.split_once('+').filter(|(_, r)| !r.is_empty()) {
        m = m | match pre {
            "cmd" => egui::Modifiers::COMMAND,
            "shift" => egui::Modifiers::SHIFT,
            "alt" => egui::Modifiers::ALT,
            _ => return None,
        };
        name = rest;
    }
    Some(Step::Key(egui::Key::from_name(name)?, m))
}

fn numbers<const N: usize>(spec: &str) -> Option<[f32; N]> {
    spec.split(':').map(|n| n.trim().parse().ok()).collect::<Option<Vec<f32>>>()?.try_into().ok()
}

/// Steps with their time (s), in order; unknown ones are left out.
fn parse(spec: &str, shots: &str) -> Vec<(f64, Step)> {
    let timed = |t: &str| t.rsplit_once('@').and_then(|(a, s)| Some((a.trim().to_owned(), s.trim().parse::<f64>().ok()?)));
    let mut out: Vec<(f64, Step)> = spec
        .split(';')
        .filter_map(timed)
        .filter_map(|(what, s)| {
            let step = match what.split_once('=') {
                None if what == "open" => Step::Open,
                None if what == "close" => Step::Close,
                None if what == "fullscreen" => key("F")?,
                Some(("zoom", "100")) => key("Z")?,
                Some(("zoom", "fit")) => key("cmd+0")?,
                Some(("key", k)) => key(k)?,
                Some(("mode", "follow")) => Step::Mode(Mode::Follow),
                Some(("mode", "hover")) => Step::Mode(Mode::Hover),
                Some(("mode", "hold")) => Step::Mode(Mode::Hold),
                Some(("place", p)) => Step::Place(numbers(p)?),
                Some(("slow", n)) => Step::Slow(n.parse().ok()?),
                Some(("screen", name)) => Step::Screen(name.to_owned()),
                Some(("move", p)) => Step::Move(numbers(p)?),
                Some(("click", p)) => Step::Click(numbers(p)?),
                Some(("drag", p)) => Step::Drag(numbers(p)?),
                Some(("wheel", p)) => Step::Wheel(numbers(p)?),
                _ => return None,
            };
            Some((s, step))
        })
        .collect();
    out.extend(shots.split(',').filter_map(timed).map(|(p, s)| (s, Step::Shot(p))));
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

struct Run {
    start: Instant,
    steps: Vec<(f64, Step)>,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);
/// Input of the hook in the second window.
enum Input {
    Key(egui::Key, egui::Modifiers),
    /// pointer moved to a place (fractions of the window)
    Move([f32; 2]),
    Button([f32; 2], bool),
    Wheel(f32),
}

/// Input for the second window: one entry per pass, in order.
static INPUT: Mutex<VecDeque<Input>> = Mutex::new(VecDeque::new());

fn feed(ctx: &egui::Context, input: impl IntoIterator<Item = Input>) {
    INPUT.lock().unwrap().extend(input);
    ctx.request_repaint_of(viewport_id());
}
static MAIN: AtomicU32 = AtomicU32::new(0);
static SECOND: AtomicU32 = AtomicU32::new(0);
/// processor time of the UI thread since it started (µs), as of the last frame of either window
static UI_TIME: AtomicU64 = AtomicU64::new(0);

/// End of each pass of the main window.
pub(crate) fn step(app: &mut App, ctx: &egui::Context) {
    MAIN.fetch_add(1, Ordering::Relaxed);
    note_ui_time();
    static FIRST: OnceLock<()> = OnceLock::new();
    if FIRST.set(()).is_ok() {
        if counting() {
            count();
        }
        let steps = parse(&var("GRAINEO_SECOND_WINDOW").unwrap_or_default(), &var("GRAINEO_SECOND_WINDOW_SHOT").unwrap_or_default());
        if !steps.is_empty() {
            // a clock of its own: waiting for the next step causes no frames
            let (wake, at) = (ctx.clone(), steps.iter().map(|(s, _)| *s).collect::<Vec<_>>());
            let start = Instant::now();
            let _ = sysdirs::thread::Builder::new().name("second-window-test".into()).spawn(move || {
                for s in at {
                    sysdirs::thread::sleep(Duration::from_secs_f64(s).saturating_sub(start.elapsed()) + Duration::from_millis(5));
                    wake.request_repaint_of(egui::ViewportId::ROOT);
                }
            });
            *RUN.lock().unwrap() = Some(Run { start, steps });
        }
    }
    loop {
        let due = match RUN.lock().unwrap().as_mut() {
            Some(r) if r.steps.first().is_some_and(|(s, _)| r.start.elapsed().as_secs_f64() >= *s) => r.steps.remove(0).1,
            _ => return,
        };
        trace(&format!("test {due:?}"));
        match due {
            Step::Open if !app.second_window.open() => app.toggle_second_window(ctx),
            Step::Close if app.second_window.open() => app.toggle_second_window(ctx),
            Step::Open | Step::Close => {}
            Step::Key(k, m) => feed(ctx, [Input::Key(k, m)]),
            Step::Slow(n) => PACE.store((n * 1000.0) as u32, Ordering::Relaxed),
            Step::Mode(m) => app.second_window_choose(ctx, Some(m)),
            Step::Place([x, y, w, h]) => {
                crate::native_window::Which::Second.put(egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)));
                ctx.request_repaint_of(viewport_id());
            }
            Step::Screen(name) => {
                if let Some(s) = crate::external_screen::desktop().into_iter().find(|s| s.name == name) {
                    app.second_window_go(ctx, s);
                }
            }
            Step::Move(p) => feed(ctx, [Input::Move(p)]),
            Step::Click(p) => feed(ctx, [Input::Move(p), Input::Button(p, true), Input::Button(p, false)]),
            Step::Drag([u, v, u2, v2]) => {
                let at = |t: f32| [u + (u2 - u) * t, v + (v2 - v) * t];
                let way = (1..=10).map(|i| Input::Move(at(i as f32 / 10.0)));
                feed(ctx, [Input::Move([u, v]), Input::Button([u, v], true)].into_iter().chain(way).chain([Input::Button([u2, v2], false)]));
            }
            Step::Wheel([u, v, n]) => feed(ctx, [Input::Move([u, v]), Input::Wheel(n)]),
            Step::Shot(path) => {
                let save = egui::ScreenshotCallback::new(move |img: std::sync::Arc<egui::ColorImage>| {
                    let [w, h] = img.size;
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    let done = image::RgbaImage::from_raw(w as u32, h as u32, rgba).map(|b| b.save(&path));
                    // the PNG is 8 bit: what the float surface held beyond it
                    let float = crate::photo_display::capture_stats([0, 0, w as u32, h as u32]).map_or(String::new(), |(_, bright, max)| format!(", above 1 {:.2} %, largest value {max:.3}", bright * 100.0));
                    eprintln!("second-window: screenshot {path} {w}x{h} {}{float}", if matches!(done, Some(Ok(()))) { "saved" } else { "failed" });
                });
                ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Screenshot(save));
                ctx.request_repaint_of(viewport_id());
            }
        }
    }
}

/// The raw input of the second window: adds the next one of the hook.
pub(crate) fn input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    let mut queue = INPUT.lock().unwrap();
    let Some(next) = queue.pop_front() else { return };
    let modifiers = egui::Modifiers::NONE;
    let window = raw.screen_rect.unwrap_or_else(|| ctx.input_for(viewport_id(), |i| i.content_rect()));
    let place = |[u, v]: [f32; 2]| window.min + window.size() * egui::vec2(u, v);
    match next {
        Input::Key(key, modifiers) => {
            for pressed in [true, false] {
                raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers });
            }
        }
        Input::Move(p) => raw.events.push(egui::Event::PointerMoved(place(p))),
        Input::Button(p, pressed) => raw.events.push(egui::Event::PointerButton { pos: place(p), button: egui::PointerButton::Primary, pressed, modifiers }),
        Input::Wheel(n) => raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, n), modifiers, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel }),
    }
    if !queue.is_empty() {
        ctx.request_repaint_of(viewport_id());
    }
}

/// A frame of the second window.
pub(crate) fn frame() {
    SECOND.fetch_add(1, Ordering::Relaxed);
    note_ui_time();
}

fn note_ui_time() {
    if counting() {
        UI_TIME.store(thread_time_us(), Ordering::Relaxed);
    }
}

fn counting() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| var("GRAINEO_SECOND_WINDOW_FRAMES").is_some())
}

#[cfg(unix)]
fn thread_time_us() -> u64 {
    extern "C" {
        fn clock_gettime(clock: i32, time: *mut [i64; 2]) -> i32;
    }
    const THREAD_CPUTIME: i32 = if cfg!(target_os = "macos") { 16 } else { 3 };
    let mut t = [0i64; 2];
    // SAFETY: fills the two 64-bit fields (s, ns) of a timespec, laid out so on every Unix graineo is built for
    if unsafe { clock_gettime(THREAD_CPUTIME, &mut t) } == 0 { t[0] as u64 * 1_000_000 + t[1] as u64 / 1000 } else { 0 }
}

#[cfg(not(unix))]
fn thread_time_us() -> u64 {
    0
}

fn count() {
    let _ = sysdirs::thread::Builder::new().name("second-window-frames".into()).spawn(|| {
        let mut before = UI_TIME.load(Ordering::Relaxed);
        loop {
            sysdirs::thread::sleep(Duration::from_secs(1));
            let ui = UI_TIME.load(Ordering::Relaxed);
            eprintln!("second-window-frames main={} second={} ui={}", MAIN.swap(0, Ordering::Relaxed), SECOND.swap(0, Ordering::Relaxed), (ui - before) / 1000);
            before = ui;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_in_order() {
        let s = parse("close@9;open@3; zoom=100@6;key=5@7;key=cmd+shift+Z@7.5;fullscreen@8;mode=hover@4;mode=nope@4;move=0.5:0.9@4.5;place=1:2:3:4@4.6;screen=TV@4.7;key=Nope@5;click=0.5:0.25@8.5;wheel=1:2@8.6", "/tmp/a.png@6.5");
        let k = |k, m| Step::Key(k, m);
        use egui::{Key, Modifiers as M};
        assert_eq!(
            s,
            vec![
                (3.0, Step::Open),
                (4.0, Step::Mode(Mode::Hover)),
                (4.5, Step::Move([0.5, 0.9])),
                (4.6, Step::Place([1.0, 2.0, 3.0, 4.0])),
                (4.7, Step::Screen("TV".into())),
                (6.0, k(Key::Z, M::NONE)),
                (6.5, Step::Shot("/tmp/a.png".into())),
                (7.0, k(Key::Num5, M::NONE)),
                (7.5, k(Key::Z, M::COMMAND | M::SHIFT)),
                (8.0, k(Key::F, M::NONE)),
                (8.5, Step::Click([0.5, 0.25])),
                (9.0, Step::Close),
            ]
        );
    }
}
