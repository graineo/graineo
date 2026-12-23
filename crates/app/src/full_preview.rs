//! "Photo only" (F) and the window in the system full screen (⌥⇧F): two independent axes, one owner.
//!
//! * Axis 1, **photo only**: panels, filmstrip and toolbar away, the photo on black; what was visible before comes back.
//! * Axis 2, **full screen**: a property of the window, read from the system (the green button, ⌃⌘F and the menu entry
//!   change it as well).
//!
//! F switches axis 1 and never touches the window. ⌥⇧F outside the full screen switches both on; inside the full
//! screen (however the window got there, panels visible or not) it switches both off. Esc ends "photo only", and the
//! full screen with it when ⌥⇧F switched it on. Panel keys end "photo only" and show their panels; the window stays.
//!
//! The state machine ([`State`]) knows nothing of egui or the app and is tested alone (table of all transitions); the
//! `impl App` below applies it to the panels and the window. Nobody else sends a full screen command for the main
//! window in these views.

use crate::App;
use eframe::egui;

/// Seconds the system gets to bring the window into (or out of) the full screen after it was asked; after that the
/// window counts as it reports itself.
const SETTLE: f64 = 3.0;

/// What the user did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// F: "photo only" on/off
    PhotoOnly,
    /// ⌥⇧F: into the full screen with "photo only", or out of both
    Screen,
    /// Esc (also the corner button and the activity list)
    Escape,
    /// a key that shows panels (Tab, ⇧Tab, F6 – F8, ⇧T)
    PanelKey,
    /// the menu entry "Vollbild" and F11: only the window
    WindowToggle,
}

/// Both axes and what is under way at the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct State {
    /// axis 1
    pub photo_only: bool,
    /// ⌥⇧F switched the full screen on, so Esc switches it off together with "photo only"
    pub owns_screen: bool,
    /// the full screen state asked of the window that it does not report yet (the system animates for most of a
    /// second and takes no second command meanwhile), and when it was asked
    asked: Option<(bool, f64)>,
}

impl State {
    /// Axis 2 as the user means it: where the window is going, else where it reports to be. A key during the
    /// animation of the system therefore acts on the state the animation ends in.
    pub(crate) fn fullscreen(&self, reported: bool) -> bool {
        self.asked.map_or(reported, |(wanted, _)| wanted)
    }

    fn ask(&mut self, on: bool, reported: bool, now: f64) -> Option<bool> {
        // also when the window reports that state already: an earlier command the other way may still be waiting
        // behind the animation, and the latest one counts
        let cmd = (self.asked.is_some() || reported != on).then_some(on);
        self.asked = (reported != on).then_some((on, now));
        cmd
    }

    /// One event. `reported`: the window reports full screen; `allowed`: the system full screen may be used here.
    /// Returns the command for the window (`Some(on)` = set the full screen to `on`).
    pub(crate) fn apply(&mut self, event: Event, reported: bool, allowed: bool, now: f64) -> Option<bool> {
        let fs = self.fullscreen(reported);
        match event {
            Event::PhotoOnly => {
                self.photo_only = !self.photo_only;
                None
            }
            Event::Screen if fs => {
                (self.photo_only, self.owns_screen) = (false, false);
                self.ask(false, reported, now)
            }
            Event::Screen if allowed => {
                (self.photo_only, self.owns_screen) = (true, true);
                self.ask(true, reported, now)
            }
            // no system full screen here (browser, background test window): the key is F
            Event::Screen => {
                self.photo_only = !self.photo_only;
                None
            }
            Event::Escape if self.photo_only => {
                self.photo_only = false;
                if std::mem::take(&mut self.owns_screen) && fs { self.ask(false, reported, now) } else { None }
            }
            // nothing of the preview left: Esc leaves the full screen as the outermost layer
            Event::Escape => {
                self.owns_screen = false;
                if fs { self.ask(false, reported, now) } else { None }
            }
            Event::PanelKey => {
                self.photo_only = false;
                None
            }
            Event::WindowToggle if allowed => {
                self.owns_screen = false;
                self.ask(!fs, reported, now)
            }
            Event::WindowToggle => None,
        }
    }

    /// Every frame, with what the window reports. A window that is not full screen (and not on its way there) was
    /// not put there by ⌥⇧F any more: the green button, ⌃⌘F or the system took it out. "Photo only" stays as it is.
    /// True while a command is under way (look again soon).
    pub(crate) fn observe(&mut self, reported: bool, now: f64) -> bool {
        if let Some((wanted, at)) = self.asked {
            if reported == wanted || now - at > SETTLE {
                self.asked = None;
            }
        }
        if self.asked.is_none() && !reported {
            self.owns_screen = false;
        }
        self.asked.is_some()
    }
}

/// What a panel key brings back (`App::reveal_from_preview`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reveal {
    /// ⇧Tab: side panels and filmstrip
    All,
    /// Tab: the side panels
    Side,
    /// F6
    Strip,
    /// F7
    Left,
    /// F8
    Right,
    /// ⇧T
    Toolbar,
}

/// What "photo only" hid, to bring back when it ends.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Saved {
    film: bool,
    left: bool,
    right: bool,
    /// darkroom: the "image only" switch
    image_only: bool,
    /// opened from the library grid: its left/right panel, the grid comes back
    from_grid: Option<(bool, bool)>,
}

/// Both axes as the app holds them.
#[derive(Default)]
pub(crate) struct FullPreview {
    state: State,
    /// present exactly while "photo only" is on
    saved: Option<Saved>,
    /// what the trace last said about the window
    traced: Option<bool>,
}

/// The system full screen is used neither in a background test window nor in the browser (no gesture there).
fn screen_allowed() -> bool {
    !cfg!(all(target_arch = "wasm32", target_os = "unknown")) && engine::env::var_os("GRAINEO_BACKGROUND_WINDOW").is_none()
}

fn reported_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

fn tracing() -> bool {
    engine::env::var_os("GRAINEO_FULL_PREVIEW").is_some()
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

impl App {
    /// "Photo only" is on (panels hidden, black ground).
    pub(crate) fn full_preview_on(&self) -> bool {
        self.full_preview.state.photo_only
    }

    /// Every key, menu entry and button of the two axes ends here: the state machine decides, the panels and the
    /// window follow. `why` names the source in the trace.
    pub(crate) fn full_preview_event(&mut self, ctx: &egui::Context, event: Event, why: &str) {
        let (reported, allowed, now) = (reported_fullscreen(ctx), screen_allowed(), ctx.input(|i| i.time));
        let state = &self.full_preview.state;
        let opens = !state.photo_only && (event == Event::PhotoOnly || (event == Event::Screen && !state.fullscreen(reported)));
        // nothing to show alone; Print has no "photo only"
        if (opens && self.entries.is_empty()) || (self.print_room.open && matches!(event, Event::PhotoOnly | Event::Screen)) {
            return;
        }
        let cmd = self.full_preview.state.apply(event, reported, allowed, now);
        self.follow_photo_only();
        if let Some(on) = cmd {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
        // look again while the system animates, and once after its time is up
        ctx.request_repaint();
        if tracing() {
            let s = self.full_preview.state;
            let window = cmd.map_or(String::new(), |on| format!(" window->{}", on_off(on)));
            eprintln!(
                "full-preview: {event:?} ({why}) -> photo-only={} fullscreen={}{}{window}",
                on_off(s.photo_only),
                on_off(s.fullscreen(reported)),
                if s.owns_screen { " (own)" } else { "" }
            );
        }
    }

    /// The panels follow axis 1: hide and remember on entering, bring back on leaving.
    fn follow_photo_only(&mut self) {
        match (self.full_preview.state.photo_only, self.full_preview.saved.take()) {
            (true, None) => {
                let from_grid = self.in_grid().then(|| (self.left_open(), self.show_right));
                if from_grid.is_some() {
                    // the photo in view comes up as the single image; the grid is back on leaving
                    self.to_single_image();
                }
                let saved = Saved { film: self.show_filmstrip, left: self.left_open(), right: self.show_right, image_only: self.darkroom.image_only, from_grid };
                (self.show_filmstrip, self.show_right) = (false, false);
                self.set_left_open(false);
                self.grid = false;
                if self.darkroom_active() {
                    self.darkroom.image_only = true;
                }
                self.full_preview.saved = Some(saved);
            }
            (false, Some(saved)) => {
                (self.show_filmstrip, self.show_right) = (saved.film, saved.right);
                self.set_left_open(saved.left);
                self.darkroom.image_only = saved.image_only;
                if let Some((left, right)) = saved.from_grid {
                    self.to_grid();
                    self.set_left_open(left);
                    self.set_right_open(right);
                }
            }
            (_, saved) => self.full_preview.saved = saved,
        }
    }

    /// End "photo only" from outside (the corner button, the activity list): as Esc. Nothing happens without it.
    pub(crate) fn leave_full_preview(&mut self, ctx: &egui::Context, why: &str) {
        if self.full_preview_on() {
            self.full_preview_event(ctx, Event::Escape, why);
        }
    }

    /// Esc with nothing else to close: the window leaves the full screen. False = it was not full screen.
    pub(crate) fn escape_full_screen(&mut self, ctx: &egui::Context) -> bool {
        let fs = self.full_preview.state.fullscreen(reported_fullscreen(ctx));
        if fs {
            self.full_preview_event(ctx, Event::Escape, "Esc");
        }
        fs
    }

    /// A key that shows panels (Tab, ⇧Tab, F6 – F8, ⇧T, the menu entry) during "photo only": it ends (the window
    /// stays where it is) and the panels the key stands for are visible, never a part of them.
    /// True = it was on (the key is done; no toggling on top, which would hide again what was just brought back).
    pub(crate) fn reveal_from_preview(&mut self, ctx: &egui::Context, what: Reveal) -> bool {
        if !self.full_preview_on() {
            return false;
        }
        self.full_preview_event(ctx, Event::PanelKey, "panel key");
        self.darkroom.image_only = false;
        match what {
            Reveal::All => {
                self.show_filmstrip = true;
                self.set_left_open(true);
                self.set_right_open(true);
            }
            Reveal::Side => {
                self.set_left_open(true);
                self.set_right_open(true);
            }
            Reveal::Strip => self.show_filmstrip = true,
            Reveal::Left => self.set_left_open(true),
            Reveal::Right => self.set_right_open(true),
            Reveal::Toolbar => self.show_toolbar = true,
        }
        true
    }

    /// Every frame: read axis 2 from the window.
    pub(crate) fn sync_full_preview(&mut self, ctx: &egui::Context) {
        let (reported, now) = (reported_fullscreen(ctx), ctx.input(|i| i.time));
        let owned = self.full_preview.state.owns_screen;
        if self.full_preview.state.observe(reported, now) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if tracing() && self.full_preview.traced.replace(reported) != Some(reported) {
            let lost = owned && !self.full_preview.state.owns_screen;
            eprintln!("full-preview: window reports fullscreen={}{}", on_off(reported), if lost { " (left from outside)" } else { "" });
        }
    }

    /// Test hook `GRAINEO_FULL_PREVIEW`: `1` = F once after 5 s; or steps `name@<s>` separated by `;`, each once from
    /// that second on, while a photo is open: `f` = F, `screen` = ⌥⇧F, `esc` = Esc, `tab` = Tab, `menu` = the menu
    /// entry "Vollbild", `enterwindow`/`exitwindow` = the window enters/leaves the full screen like the green button.
    pub(crate) fn full_preview_hook(&mut self, ctx: &egui::Context) {
        static STEPS: std::sync::Mutex<Option<Vec<(String, f64, bool)>>> = std::sync::Mutex::new(None);
        let Ok(spec) = engine::env::var("GRAINEO_FULL_PREVIEW") else { return };
        if self.current.is_none() {
            return;
        }
        let now = ctx.input(|i| i.time);
        let (due, waiting): (Vec<String>, bool) = {
            let mut g = STEPS.lock().unwrap_or_else(|e| e.into_inner());
            let steps = g.get_or_insert_with(|| parse_steps(&spec));
            let due = steps.iter_mut().filter(|s| !s.2 && now >= s.1).map(|s| { s.2 = true; s.0.clone() }).collect();
            (due, steps.iter().any(|s| !s.2))
        };
        for step in due {
            match step.as_str() {
                "f" => self.full_preview_event(ctx, Event::PhotoOnly, "test"),
                "screen" => self.full_preview_event(ctx, Event::Screen, "test"),
                "esc" => self.full_preview_event(ctx, Event::Escape, "test"),
                "tab" => {
                    self.reveal_from_preview(ctx, Reveal::Side);
                }
                "menu" => self.full_preview_event(ctx, Event::WindowToggle, "test"),
                // past the owner on purpose: the system changes the window
                "enterwindow" => ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true)),
                "exitwindow" => ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false)),
                _ => {}
            }
        }
        if waiting {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
}

/// `1` → F at 5 s; else `name@seconds` separated by `;`.
fn parse_steps(spec: &str) -> Vec<(String, f64, bool)> {
    if spec == "1" {
        return vec![("f".into(), 5.0, false)];
    }
    spec.split(';')
        .filter_map(|p| {
            let (name, at) = p.split_once('@')?;
            Some((name.trim().to_string(), at.trim().parse().ok()?, false))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Event::*;

    /// A window as the system moves it: a command takes `ANIMATION` seconds, a second one during that time waits and
    /// runs afterwards (the latest wins), and the window reports the state it is going to only for the first one.
    #[derive(Default)]
    struct Window {
        reported: bool,
        /// end of the running animation
        busy_until: f64,
        /// command waiting behind the animation
        waiting: Option<bool>,
    }
    const ANIMATION: f64 = 0.8;

    impl Window {
        fn command(&mut self, on: bool, now: f64) {
            if now < self.busy_until {
                self.waiting = Some(on);
            } else if on != self.reported {
                self.reported = on;
                self.busy_until = now + ANIMATION;
            }
        }
        fn tick(&mut self, now: f64) {
            if now >= self.busy_until {
                if let Some(on) = self.waiting.take() {
                    self.command(on, now);
                }
            }
        }
    }

    /// Runs events at their times against the simulated window, with a frame every 50 ms, until `end`.
    fn run(start: (State, bool), events: &[(f64, Event)], allowed: bool, end: f64) -> (State, bool, Vec<Option<bool>>) {
        let (mut state, mut window) = (start.0, Window { reported: start.1, ..Default::default() });
        let (mut cmds, mut next) = (Vec::new(), 0);
        let mut t = 0.0;
        while t <= end {
            window.tick(t);
            state.observe(window.reported, t);
            while next < events.len() && events[next].0 <= t {
                let cmd = state.apply(events[next].1, window.reported, allowed, t);
                if let Some(on) = cmd {
                    window.command(on, t);
                }
                cmds.push(cmd);
                next += 1;
            }
            t += 0.05;
        }
        (state, window.reported, cmds)
    }

    fn state(photo_only: bool, owns_screen: bool) -> State {
        State { photo_only, owns_screen, asked: None }
    }

    /// Every start (full screen × photo only × who switched the full screen on) with every event: the state after it
    /// and the command for the window. Columns: full screen, photo only, own | event | full screen, photo only, own,
    /// command.
    #[test]
    fn table_of_all_transitions() {
        const ON: Option<bool> = Some(true);
        const OFF: Option<bool> = Some(false);
        #[rustfmt::skip]
        let table: &[((bool, bool, bool), Event, (bool, bool, bool), Option<bool>)] = &[
            // window normal, panels visible
            ((false, false, false), PhotoOnly,    (false, true,  false), None),
            ((false, false, false), Screen,       (true,  true,  true),  ON),
            ((false, false, false), Escape,       (false, false, false), None),
            ((false, false, false), PanelKey,     (false, false, false), None),
            ((false, false, false), WindowToggle, (true,  false, false), ON),
            // window normal, photo only (F)
            ((false, true,  false), PhotoOnly,    (false, false, false), None),
            ((false, true,  false), Screen,       (true,  true,  true),  ON),
            ((false, true,  false), Escape,       (false, false, false), None),
            ((false, true,  false), PanelKey,     (false, false, false), None),
            ((false, true,  false), WindowToggle, (true,  true,  false), ON),
            // full screen by ⌥⇧F, photo only
            ((true,  true,  true),  PhotoOnly,    (true,  false, true),  None),
            ((true,  true,  true),  Screen,       (false, false, false), OFF),
            ((true,  true,  true),  Escape,       (false, false, false), OFF),
            ((true,  true,  true),  PanelKey,     (true,  false, true),  None),
            ((true,  true,  true),  WindowToggle, (false, true,  false), OFF),
            // full screen by ⌥⇧F, panels visible (after F or a panel key)
            ((true,  false, true),  PhotoOnly,    (true,  true,  true),  None),
            ((true,  false, true),  Screen,       (false, false, false), OFF),
            ((true,  false, true),  Escape,       (false, false, false), OFF),
            ((true,  false, true),  PanelKey,     (true,  false, true),  None),
            ((true,  false, true),  WindowToggle, (false, false, false), OFF),
            // full screen from outside (green button, ⌃⌘F, menu), photo only
            ((true,  true,  false), PhotoOnly,    (true,  false, false), None),
            ((true,  true,  false), Screen,       (false, false, false), OFF),
            ((true,  true,  false), Escape,       (true,  false, false), None),
            ((true,  true,  false), PanelKey,     (true,  false, false), None),
            ((true,  true,  false), WindowToggle, (false, true,  false), OFF),
            // full screen from outside, panels visible
            ((true,  false, false), PhotoOnly,    (true,  true,  false), None),
            ((true,  false, false), Screen,       (false, false, false), OFF),
            ((true,  false, false), Escape,       (false, false, false), OFF),
            ((true,  false, false), PanelKey,     (true,  false, false), None),
            ((true,  false, false), WindowToggle, (false, false, false), OFF),
        ];
        // the table is complete: 6 starts × 5 events
        assert_eq!(table.len(), 30);
        for &((fs, photo, own), event, (fs2, photo2, own2), cmd) in table {
            let (after, reported, cmds) = run((state(photo, own), fs), &[(1.0, event)], true, 6.0);
            let row = format!("{:?} + {event:?}", (fs, photo, own));
            assert_eq!(cmds, vec![cmd], "{row}: command");
            assert_eq!((reported, after.photo_only, after.owns_screen), (fs2, photo2, own2), "{row}: state");
            assert_eq!(after.asked, None, "{row}: nothing under way at the end");
        }
    }

    /// The window changed from outside (green button, ⌃⌘F): only axis 2 moves; ⌥⇧F no longer owns a full screen that
    /// was left, and never one that was entered from outside.
    #[test]
    fn full_screen_changed_from_outside() {
        for photo in [false, true] {
            // left from outside
            let mut s = state(photo, true);
            s.observe(false, 10.0);
            assert_eq!(s, state(photo, false));
            // entered from outside
            let mut s = state(photo, false);
            s.observe(true, 10.0);
            assert_eq!(s, state(photo, false));
            // left and entered again from outside: Esc ends photo only and leaves the window alone
            let mut s = state(true, true);
            s.observe(false, 10.0);
            s.observe(true, 12.0);
            assert_eq!(s.apply(Escape, true, true, 13.0), None);
            assert_eq!(s, state(false, false));
        }
    }

    /// Keys while the system animates: each acts on the state the animation ends in, none is lost, and the window
    /// ends where the last key wanted it.
    #[test]
    fn keys_during_the_animation() {
        let normal = (state(false, false), false);
        // ⌥⇧F, F at once, F: in the full screen all the time, photo only off and on again (user case c)
        let (s, fs, cmds) = run(normal, &[(1.0, Screen), (1.2, PhotoOnly)], true, 6.0);
        assert_eq!((fs, s.photo_only, s.owns_screen, cmds), (true, false, true, vec![Some(true), None]));
        let (s, fs, _) = run(normal, &[(1.0, Screen), (1.2, PhotoOnly), (1.4, PhotoOnly)], true, 6.0);
        assert_eq!((fs, s.photo_only, s.owns_screen), (true, true, true));
        // ⌥⇧F twice in a row: back out, once the system has arrived
        let (s, fs, cmds) = run(normal, &[(1.0, Screen), (1.2, Screen)], true, 6.0);
        assert_eq!((fs, s.photo_only, s.owns_screen, cmds), (false, false, false, vec![Some(true), Some(false)]));
        // three times: in
        let (s, fs, _) = run(normal, &[(1.0, Screen), (1.2, Screen), (1.4, Screen)], true, 6.0);
        assert_eq!((fs, s.photo_only, s.owns_screen), (true, true, true));
        // ⌥⇧F, Esc during the animation: out again
        let (s, fs, _) = run(normal, &[(1.0, Screen), (1.3, Escape)], true, 6.0);
        assert_eq!((fs, s.photo_only, s.owns_screen), (false, false, false));
        // out and in again while the window is still leaving
        let inside = (state(true, true), true);
        let (s, fs, cmds) = run(inside, &[(1.0, Screen), (1.2, Screen)], true, 6.0);
        assert_eq!((fs, s.photo_only, s.owns_screen, cmds), (true, true, true, vec![Some(false), Some(true)]));
        // the menu entry during the animation of ⌥⇧F: only the window turns back
        let (s, fs, _) = run(normal, &[(1.0, Screen), (1.2, WindowToggle)], true, 6.0);
        assert_eq!((fs, s.photo_only, s.owns_screen), (false, true, false));
    }

    /// The sequences of the user report (1.12.0-test.5) and of the check list, state after every step.
    #[test]
    fn sequences() {
        let step = |events: &[Event]| -> Vec<(bool, bool)> {
            // (full screen, photo only) after each event, 3 s apart
            (1..=events.len())
                .map(|n| {
                    let timed: Vec<(f64, Event)> = events[..n].iter().enumerate().map(|(i, e)| (1.0 + 3.0 * i as f64, *e)).collect();
                    let (s, fs, _) = run((state(false, false), false), &timed, true, 3.0 * n as f64 + 1.0);
                    (fs, s.photo_only)
                })
                .collect()
        };
        const IN_PHOTO: (bool, bool) = (true, true);
        const IN_PANELS: (bool, bool) = (true, false);
        const OUT_PHOTO: (bool, bool) = (false, true);
        const OUT_PANELS: (bool, bool) = (false, false);
        // a) ⌥⇧F enters, ⌥⇧F leaves
        assert_eq!(step(&[Screen, Screen]), [IN_PHOTO, OUT_PANELS]);
        // b) F in the full screen only switches the panels
        assert_eq!(step(&[Screen, PhotoOnly, PhotoOnly, Screen]), [IN_PHOTO, IN_PANELS, IN_PHOTO, OUT_PANELS]);
        assert_eq!(step(&[PhotoOnly, Screen, PhotoOnly, Screen]), [OUT_PHOTO, IN_PHOTO, IN_PANELS, OUT_PANELS]);
        assert_eq!(step(&[Screen, PanelKey, PhotoOnly, Screen]), [IN_PHOTO, IN_PANELS, IN_PHOTO, OUT_PANELS]);
        assert_eq!(step(&[Screen, Escape]), [IN_PHOTO, OUT_PANELS]);
        // panels shown with F inside the full screen of ⌥⇧F: Esc leaves it as the outermost layer
        assert_eq!(step(&[Screen, PhotoOnly, Escape]), [IN_PHOTO, IN_PANELS, OUT_PANELS]);
        // the menu entry is only the window
        assert_eq!(step(&[WindowToggle, PhotoOnly, PhotoOnly, WindowToggle]), [IN_PANELS, IN_PHOTO, IN_PANELS, OUT_PANELS]);
        assert_eq!(step(&[WindowToggle, PhotoOnly, Escape, Escape]), [IN_PANELS, IN_PHOTO, IN_PANELS, OUT_PANELS]);
        assert_eq!(step(&[PhotoOnly, WindowToggle, Screen]), [OUT_PHOTO, IN_PHOTO, OUT_PANELS]);
    }

    /// Where the system full screen is not available (browser, background test window) ⌥⇧F is F and nothing is
    /// asked of the window.
    #[test]
    fn without_system_full_screen() {
        let mut s = State::default();
        assert_eq!(s.apply(Screen, false, false, 0.0), None);
        assert_eq!(s, state(true, false));
        assert_eq!(s.apply(Screen, false, false, 1.0), None);
        assert_eq!(s, state(false, false));
        assert_eq!(s.apply(WindowToggle, false, false, 2.0), None);
        assert_eq!(s, state(false, false));
    }

    /// A window that never gets there (the system refused): after the time is up it counts as it reports itself.
    #[test]
    fn a_refused_command_is_forgotten() {
        let mut s = State::default();
        assert_eq!(s.apply(Screen, false, true, 0.0), Some(true));
        assert!(s.fullscreen(false));
        assert!(s.observe(false, 1.0));
        assert!(!s.observe(false, SETTLE + 0.1));
        assert!(!s.fullscreen(false) && !s.owns_screen && s.photo_only);
        // the next ⌥⇧F tries again
        assert_eq!(s.apply(Screen, false, true, 10.0), Some(true));
    }

    #[test]
    fn test_steps_parse() {
        assert_eq!(parse_steps("1").len(), 1);
        let s = parse_steps("f@3;screen@6.5;esc@9;bad");
        assert_eq!(s.iter().map(|s| (s.0.as_str(), s.1)).collect::<Vec<_>>(), vec![("f", 3.0), ("screen", 6.5), ("esc", 9.0)]);
    }
}
