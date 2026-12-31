//! The second window ("Zweites Fenster"): the active photo, large and without panels, e.g. on a second screen. Raster,
//! Develop, darkroom and every control stay in the main window.
//!
//! - **One owner:** [`SecondWindow`], a field of `App`. It says whether the window is open and which photo it shows.
//!   What changes the window ([`Event`]) goes through one pure function ([`State::apply`]).
//! - **A deferred viewport:** the window draws by itself (`second_window_view.rs`) from [`Shared`], without a pass of
//!   the main window, and the main window without one of it. `App` publishes a [`Scene`] at the end of each of its
//!   passes, only when it changed; the window owns nothing but its view (zoom and place in the photo).
//! - **Input:** eframe hands the raw input of every window to `App` first. The keys of this window go to the main
//!   window ([`SecondWindow::input`], [`SecondWindow::hand_over`]), so a key does the same whichever of the two is in
//!   front. Only zoom, full screen and Esc are its own ([`key`]).
//! - **Pictures:** while the main window develops the photo, its own textures ([`Live`]), so the window follows every
//!   step of a slider and nothing is computed for it. Else the stored versions of the library, in the size of the
//!   window through `screen_picture.rs`. Zoomed in, the one planner decides what is computed at full resolution
//!   (`second_window_plan.rs`).
//! - **Colour:** each window is drawn in the profile of the screen it is on (`display_color.rs`, `display_profile.rs`). An
//!   HDR photo glows here where this screen can show it, from the texture made for the main window; a held one is SDR.
//!
//! - **Which photo:** the active one, the one under the pointer, or a held one in the state it had then
//!   (`second_window_mode.rs`); chosen in the small bar over the photo (`second_window_bar.rs`), in the menu of the
//!   button in the rail, or with ⇧⌘↩.
//!
//! - **Screens:** it opens where it was last (`second_window_place.rs`), also at the start of graineo if it was open then.
//!   It gives way ([`State::Away`]) and comes back by itself when its screen is unplugged and returns, and for a
//!   slideshow on its screen. Started without its screen, it waits for it the same way.
//!
//! Not in the browser: a page has one window.
//!
//! Test hooks (with `GRAINEO_DATA_DIR`): `GRAINEO_SECOND_WINDOW="open@3;mode=hold@5;zoom=100@6;key=5@7;fullscreen@8;close@9"`,
//! `GRAINEO_SECOND_WINDOW_SHOT="<png>@<s>"`, `GRAINEO_SECOND_WINDOW_FRAMES=1` (`second_window_test.rs`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use eframe::egui;
use egui::Vec2;

use crate::external_screen::{self, Screen};
use crate::screen_picture::{Request, ScreenPictures};
use crate::second_window_bar::{Bar, Press};
use crate::second_window_grow::Grow;
use crate::second_window_mode::{Choice, Held, Mode, Pointer};
use crate::native_window::Which;
use crate::second_window_place::{self as place, Memory, Target};
use crate::second_window_plan::{Asked, Guest, Rested, Sharp};
use crate::second_window_view::{self as view, View};
use crate::App;

/// A photo is developed for this window only once the main window rested on it this long (s): paging develops nothing.
pub(crate) const REST: f64 = 0.3;
/// Seconds the main window must have been idle before a photo is developed for this window: between two steps of a slider
/// nothing begins.
const IDLE: f64 = 1.0;
/// How long (s) a stored version being read is waited for before the photo is developed after all.
const STORED_WAIT: f64 = 10.0;
/// "Überfahren": how long (s) the photo before stays while a stored version is read; most are there by then, and the
/// photo comes in its full size at once.
const GRACE: f64 = 0.1;
/// How long (s) after opening until its place counts as chosen by the user.
const SETTLED: f64 = 1.0;

/// Is there a second window in this build (menu entry, button, shortcut, the window itself)?
pub(crate) fn available() -> bool {
    !crate::browser::ACTIVE
}

/// There right now.
static OPEN: AtomicBool = AtomicBool::new(false);

/// There, or away only for the moment (menu check mark).
static ON: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub(crate) fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// A photo is held right now (menu check mark).
static HOLDING: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_holding() -> bool {
    HOLDING.load(Ordering::Relaxed)
}

/// Open and zoomed in, so perhaps to another place than the main window.
static ZOOMED: AtomicBool = AtomicBool::new(false);

pub(crate) fn zoomed() -> bool {
    is_open() && ZOOMED.load(Ordering::Relaxed)
}

pub(crate) fn set_zoomed(on: bool) {
    ZOOMED.store(on, Ordering::Relaxed);
}

pub(crate) fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("second-window")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum State {
    #[default]
    Closed,
    Window,
    FullScreen,
    /// not there, but it comes back by itself
    Away(Why),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// its screen was unplugged, or is not there at the start of graineo
    Screen,
    /// a slideshow runs on its screen
    Show,
    /// it opens again on another screen in the next pass
    Move,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// menu, shortcut or button; `full`: it would fill the screen it opens on
    Toggle { full: bool },
    /// it has to go for a while
    Leave(Why),
    /// at the start of graineo: it was open, but its screen is not there
    Missing,
    /// it can come back, or open at the start of graineo
    Back { full: bool },
    /// the window's close button
    CloseRequested,
    /// F or ⌥⇧F in this window
    FullScreenKey,
    /// Esc in this window: ends its full screen, never closes it
    Escape,
    /// the window went into or out of full screen (also by the system's own button)
    Reported(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    Nothing,
    Open,
    /// gone until it comes back
    Leave,
    Close,
    /// ask the window for full screen (or back)
    FullScreen(bool),
}

impl State {
    /// What an event does. `may_fill`: the window may take a whole screen (never in a background test run).
    pub fn apply(self, event: Event, may_fill: bool) -> (State, Effect) {
        use Event::*;
        use State::*;
        let open = |full: bool| (if full && may_fill { FullScreen } else { Window }, Effect::Open);
        match (self, event) {
            (Closed | Away(Why::Screen), Toggle { full }) => open(full),
            (Closed | Away(_), Back { full }) => open(full),
            (Closed, Missing) => (Away(Why::Screen), Effect::Nothing),
            (Closed, _) => (Closed, Effect::Nothing),
            // away for a moment: the user does not want it back
            (Away(_), Toggle { .. }) => (Closed, Effect::Close),
            (Away(Why::Show), Leave(Why::Screen)) => (Away(Why::Screen), Effect::Nothing),
            (Away(_), _) => (self, Effect::Nothing),
            (_, Leave(why)) => (Away(why), Effect::Leave),
            (_, Toggle { .. } | CloseRequested) => (Closed, Effect::Close),
            (Window, FullScreenKey) if may_fill => (FullScreen, Effect::FullScreen(true)),
            (FullScreen, FullScreenKey | Escape) => (Window, Effect::FullScreen(false)),
            (_, Reported(true)) => (FullScreen, Effect::Nothing),
            (_, Reported(false)) => (Window, Effect::Nothing),
            (Window, FullScreenKey | Escape) | (_, Back { .. } | Missing) => (self, Effect::Nothing),
        }
    }
}

/// A key of this window that stays here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnKey {
    ZoomToggle,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    FullScreen,
    Escape,
}

/// Where a keyboard event of this window goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyWay {
    /// it stays here; `None`: its release or repeat, which does nothing
    Own(Option<OwnKey>),
    /// to the main window
    Main,
    /// not a keyboard event
    NoKey,
}

/// Which way an input event goes. The keys are the main window's own shortcuts for the same thing.
pub(crate) fn key(e: &egui::Event) -> KeyWay {
    const OWN: [(&str, OwnKey); 7] = [
        ("zoom", OwnKey::ZoomToggle),
        ("image_zoom_in", OwnKey::ZoomIn),
        ("image_zoom_in_us", OwnKey::ZoomIn),
        ("image_zoom_out", OwnKey::ZoomOut),
        ("image_zoom_fit", OwnKey::ZoomFit),
        ("full_preview", OwnKey::FullScreen),
        ("full_preview_screen", OwnKey::FullScreen),
    ];
    match e {
        egui::Event::Key { key, pressed, repeat, modifiers, .. } => {
            let own = if *key == egui::Key::Escape && !modifiers.any() { Some(OwnKey::Escape) } else { OWN.iter().find(|(id, _)| crate::shortcuts::is_key_of(e, id)).map(|(_, k)| *k) };
            match own {
                Some(k) => KeyWay::Own((*pressed && !*repeat).then_some(k)),
                None => KeyWay::Main,
            }
        }
        egui::Event::Text(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) | egui::Event::ModifiersChanged(_) => KeyWay::Main,
        _ => KeyWay::NoKey,
    }
}

/// Do keys of this window reach the main window? Not while somebody would type blindly into a field or a dialog on the
/// other screen. Changed modifier keys always do, or one would stay held there.
pub(crate) fn handed_over(e: &egui::Event, typing: bool, dialog: bool) -> bool {
    matches!(e, egui::Event::ModifiersChanged(_)) || !(typing || dialog)
}

/// What the window shows. Immutable; `App` publishes a new one when something changed.
#[derive(Clone, Default)]
pub(crate) struct Scene {
    pub picture: Option<Picture>,
}

#[derive(Clone)]
pub(crate) struct Picture {
    /// library image id
    pub image: i64,
    /// pixels of the photo at 100 %
    pub full: Vec2,
    pub source: Source,
    /// "Überfahren": only the library's preview; drawn small until the version in the size of the window is there
    pub stand_in: bool,
    /// that version is on its way
    pub waiting: bool,
}

#[derive(Clone)]
pub(crate) enum Source {
    /// a finished picture of the photo as it is, and what of it was computed at full resolution
    Stored(egui::TextureHandle, Option<Sharp>),
    /// what the main window shows of the photo it develops
    Live(Live),
}

/// The textures of the main window's current photo.
#[derive(Clone)]
pub(crate) struct Live {
    /// the interactive preview: the whole photo, not turned or cropped yet
    pub preview: egui::TextureHandle,
    /// number of its render (the texture is updated in place)
    render: u64,
    /// the same render with preserved gamut
    pub wide: Option<Arc<crate::photo_display::PhotoTex>>,
    /// the same render in HDR, drawn where the screen of this window can show it
    pub hdr: Option<Arc<crate::photo_display::PhotoTex>>,
    /// turn, crop and perspective
    pub frame: develop::geometry::Frame,
    /// pixels of the whole photo
    pub sensor: [f32; 2],
    /// preview pixels per pixel of the photo
    pub preview_scale: f32,
    /// what was computed at full resolution for these settings, drawn in this order
    pub details: Vec<Arc<crate::DetailTex>>,
}

impl Live {
    fn same(&self, o: &Live) -> bool {
        fn one(a: &Option<Arc<crate::photo_display::PhotoTex>>, b: &Option<Arc<crate::photo_display::PhotoTex>>) -> bool {
            match (a, b) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
        }
        one(&self.wide, &o.wide)
            && one(&self.hdr, &o.hdr)
            && self.preview.id() == o.preview.id()
            && self.render == o.render
            && self.frame == o.frame
            && self.details.len() == o.details.len()
            && self.details.iter().zip(&o.details).all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

impl Scene {
    /// Would the window look the same?
    fn same(&self, other: &Scene) -> bool {
        match (&self.picture, &other.picture) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.image == b.image
                    && a.full == b.full
                    && (a.stand_in, a.waiting) == (b.stand_in, b.waiting)
                    && match (&a.source, &b.source) {
                        (Source::Stored(a, x), Source::Stored(b, y)) => {
                            a.id() == b.id()
                                && match (x, y) {
                                    (None, None) => true,
                                    (Some(x), Some(y)) => x.same(y),
                                    _ => false,
                                }
                        }
                        (Source::Live(a), Source::Live(b)) => a.same(b),
                        _ => false,
                    }
            }
            _ => false,
        }
    }
}

/// Where the picture of the photo followed comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// the textures of the main window
    Live,
    /// what the window shows already stays
    Keep,
    /// the library's versions
    Stored,
}

/// `developed`: the main window has this photo developed and shows it (in the grid: with its current settings).
/// `helper`: a view meant for the main window only is on its texture (a step of the pipeline), or its crop is being
/// changed. `shown`: this window shows the photo already.
fn way(developed: bool, helper: bool, shown: bool) -> Way {
    match (developed, helper, shown) {
        (true, false, _) => Way::Live,
        (true, true, true) => Way::Keep,
        _ => Way::Stored,
    }
}

/// The same finished photo (the view chosen in the main window does not count)?
fn same_photo(a: &develop::Settings, b: &develop::Settings) -> bool {
    a == b || (a.view != b.view && develop::Settings { view: b.view, ..a.clone() } == *b)
}

/// Between `App` and the window's own drawing (both on the UI thread, never at the same time).
#[derive(Default)]
pub(crate) struct Shared {
    pub scene: Arc<Scene>,
    pub full_screen: bool,
    /// zoom keys for the next pass of the window
    pub keys: Vec<OwnKey>,
    pub view: View,
    /// the part of the photo looked at, taken along to the next one
    pub carried: Option<crate::zoom::Carried>,
    /// size of the photo shown when fitted (points)
    pub fitted: Vec2,
    pub gesture: view::Gesture,
    /// the view at rest, while the picture has too few pixels for it
    pub rested: Option<Rested>,
    /// this photo cannot be shown in full resolution (`view_facts::full_missing`)
    pub missing: Option<i64>,
    /// size of the drawing area in physical pixels at the last pass (zero before the first)
    pub area_px: Vec2,
    /// the screen the window is on shows brightness above SDR white
    pub hdr_screen: bool,
    /// which photo is shown, for the bar and the pin
    pub mode: Mode,
    pub bar: Bar,
    /// the photo growing from its preview to its full size
    pub grow: Grow<egui::TextureHandle>,
    /// the loading circle (`quiet_spinner`)
    pub spinner: (f32, f64, Option<f64>),
    /// pressed in the bar since the main window's last pass
    pub pressed: Vec<Press>,
}

/// Settings of a photo the list of Develop does not hold yet (the grid shows another selection of photos).
struct Loose {
    image: i64,
    path: PathBuf,
    copy: Option<String>,
    name: String,
    settings: develop::Settings,
    stored: bool,
    /// can be developed (there, no video)
    there: bool,
}

#[derive(Default)]
pub(crate) struct SecondWindow {
    state: State,
    shared: Arc<Mutex<Shared>>,
    /// options of the open window (the same in every pass)
    builder: egui::ViewportBuilder,
    /// full screen still to be asked for (the window must be there first)
    fill_pending: bool,
    /// full screen as the window reported it last
    reported: bool,
    opened_at: f64,
    /// where the window is going to open
    target: Option<Target>,
    /// the screen it is on, or was before it went away
    at: Option<Screen>,
    /// still to be moved to its place (the window must be there first)
    put_pending: bool,
    started: bool,
    memory: Memory,
    /// as written last
    remembered: Option<Memory>,
    /// the place compared last
    framed: Option<egui::Rect>,
    /// screens that were there when its own was unplugged: none of them is the one that comes back
    others: Vec<u32>,
    /// changes of the screens looked at (`screen_watch`)
    screens_seen: u64,
    /// its screen was unplugged and nobody said so yet
    unplugged: bool,
    pictures: ScreenPictures,
    /// long edge (pixels) of the photo fitted into the window
    need: u32,
    /// fingerprint of the settings compared last (computed once per state)
    fingerprint: Option<(develop::Settings, u64)>,
    /// the photo followed and since when
    subject: Option<(i64, f64)>,
    choice: Choice,
    pointer: Pointer,
    /// the held photo; `None` with [`Mode::Hold`]: the active one is held as soon as there is a finished picture of it
    held: Option<Held>,
    loose: Option<Loose>,
    /// when the main window worked last ([`App::main_window_works`])
    main_worked: Option<f64>,
    /// the photo shown while the main window does not have it developed
    pub guest: Guest,
    /// crops asked for of the main window's photo and the guest
    pub asked: Asked,
    /// keyboard events for the main window's next pass
    keys: Vec<egui::Event>,
}

impl SecondWindow {
    pub fn open(&self) -> bool {
        matches!(self.state, State::Window | State::FullScreen)
    }

    pub fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Something happened to the window.
    pub fn event(&mut self, ctx: &egui::Context, event: Event) {
        let there = self.open();
        self.note(ctx);
        if there && !self.open() {
            // its screen turned out to be gone, that was the answer
            return;
        }
        let (state, effect) = self.state.apply(event, may_fill());
        if state != self.state || effect != Effect::Nothing {
            crate::second_window_test::trace(&format!("{event:?} -> {state:?}"));
        }
        self.state = state;
        OPEN.store(self.open(), Ordering::Relaxed);
        ON.store(!matches!(state, State::Closed | State::Away(Why::Screen)), Ordering::Relaxed);
        self.shared().full_screen = state == State::FullScreen;
        match effect {
            Effect::Nothing => {}
            Effect::Open => self.opened(ctx),
            Effect::Leave => self.left(),
            Effect::Close => {
                self.left();
                if self.choice.mode == Mode::Hold {
                    self.choose(self.choice.toggle_hold());
                }
                self.held = None;
                crate::screen_watch::stop();
            }
            Effect::FullScreen(on) => ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Fullscreen(on)),
        }
        if self.open() {
            self.memory.full_screen = Some(state == State::FullScreen);
        }
        self.remember();
        // the window exists (or not) from the main window's next pass on
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    fn opened(&mut self, ctx: &egui::Context) {
        let target = self.target.take();
        let monitor = ctx.input(|i| i.raw.viewports.get(&egui::ViewportId::ROOT).and_then(|v| v.monitor_size));
        self.builder = builder(target.as_ref(), external_screen::unit(ctx), monitor);
        self.fill_pending = self.state == State::FullScreen;
        // elsewhere screens may differ in scale, and egui places by the main window's
        self.put_pending = !cfg!(target_os = "macos") && target.is_some();
        self.at = target.as_ref().map(|t| t.screen.clone());
        self.memory.screen = self.at.as_ref().map(|s| (s.name.clone(), s.rect));
        self.memory.window = target.map(|t| t.window.translate(-t.screen.rect.min.to_vec2()));
        self.framed = None;
        self.screens_seen = crate::screen_watch::changes();
        crate::screen_watch::start(ctx);
        self.reported = false;
        self.opened_at = ctx.input(|i| i.time);
        self.pictures.open("second window");
        *self.shared() = Shared { full_screen: self.state == State::FullScreen, mode: self.choice.mode, ..Default::default() };
        relay::start(ctx);
    }

    /// The window is gone, with everything only it needed. Which photo it shows, also a held one, stays.
    fn left(&mut self) {
        if self.choice.mode == Mode::Hover {
            self.pictures.only(None);
        }
        self.pictures.close();
        self.subject = None;
        self.loose = None;
        self.guest.clear();
        self.fill_pending = false;
        self.put_pending = false;
        set_zoomed(false);
        // modifier keys held in the window that is gone must not stay held in the main window
        self.keys = vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)];
        *self.shared() = Shared::default();
        #[cfg(not(target_family = "wasm"))]
        crate::display_profile::closed();
        relay::stop();
    }

    /// Decides where the window opens next. Returns whether it fills that screen.
    fn aim(&mut self, ctx: &egui::Context) -> bool {
        // a background test run stays off the real screens
        self.target = self.memory.target(&external_screen::desktop(), external_screen::main_screen(ctx)).filter(|t| !t.screen.is_real() || may_fill());
        self.target.as_ref().is_some_and(|t| t.full)
    }

    /// First pass of the main window: the window is there again if it was at the end of the last session. Without its
    /// screen it waits for it, as after unplugging.
    fn start(&mut self, ctx: &egui::Context) {
        if std::mem::replace(&mut self.started, true) || !remembers() {
            return;
        }
        self.memory = Memory::from_json(&crate::ui_memory::value(place::KEY));
        self.remembered = Some(self.memory.clone());
        self.choice = Choice::default().choose(self.memory.mode);
        if self.memory.open {
            // (a system that names no screens has none to wait for)
            if self.memory.screen.is_none() || self.memory.screen_in(&external_screen::desktop()).is_some() {
                let full = self.aim(ctx);
                self.event(ctx, Event::Back { full });
            } else {
                self.wait_for_screen(ctx, Event::Missing);
            }
        }
        self.remember();
    }

    /// Away until its screen comes (back): none of those there now is it.
    fn wait_for_screen(&mut self, ctx: &egui::Context, event: Event) {
        self.others = external_screen::desktop().iter().map(|s| s.id).collect();
        self.screens_seen = crate::screen_watch::changes();
        crate::screen_watch::start(ctx);
        self.event(ctx, event);
    }

    /// Every pass of the main window: its screen gone or back, a slideshow on it (`show`: the screen of the show).
    fn screens(&mut self, ctx: &egui::Context, show: Option<u32>) {
        let changes = crate::screen_watch::changes();
        let changed = std::mem::replace(&mut self.screens_seen, changes) != changes;
        if changed && self.open() {
            self.check_screen(ctx);
        }
        let covered = show.is_some() && show == self.at.as_ref().map(|s| s.id);
        match self.state {
            State::Window | State::FullScreen if covered => self.event(ctx, Event::Leave(Why::Show)),
            State::Away(Why::Show) if !covered => self.come_back(ctx),
            State::Away(Why::Move) => {
                let full = self.aim(ctx);
                self.event(ctx, Event::Back { full });
            }
            State::Away(Why::Screen) if changed => {
                let there: Vec<Screen> = external_screen::desktop().into_iter().filter(|s| !self.others.contains(&s.id)).collect();
                if self.memory.screen_in(&there).is_some() {
                    self.come_back(ctx);
                }
            }
            _ => {}
        }
    }

    /// After a slideshow or with its screen: back where it was, or away until that screen is there.
    fn come_back(&mut self, ctx: &egui::Context) {
        if self.memory.screen_in(&external_screen::desktop()).is_some() {
            let full = self.aim(ctx);
            self.event(ctx, Event::Back { full });
        } else {
            self.wait_for_screen(ctx, Event::Leave(Why::Screen));
        }
    }

    /// Is its screen still there? If not, the window goes: the system would put it over the main window.
    fn check_screen(&mut self, ctx: &egui::Context) -> bool {
        let Some(at) = &self.at else { return true };
        let there = external_screen::desktop();
        if there.iter().any(|s| s.id == at.id) {
            return true;
        }
        self.others = there.iter().map(|s| s.id).collect();
        self.unplugged = true;
        // (what the system made of its place since does not count)
        self.framed = Which::Second.frame();
        self.event(ctx, Event::Leave(Why::Screen));
        false
    }

    /// Remembers screen and place of the window when they changed.
    fn note(&mut self, ctx: &egui::Context) {
        if !self.open() || self.fill_pending || self.put_pending || ctx.input(|i| i.time) - self.opened_at < SETTLED {
            return;
        }
        let frame = Which::Second.frame();
        if frame.is_none() || frame == self.framed {
            return;
        }
        if !self.check_screen(ctx) {
            return;
        }
        self.framed = frame;
        let there = external_screen::desktop();
        let Some((frame, screen)) = frame.and_then(|f| Some((f, place::screen_at(&there, f)?))) else { return };
        self.memory.screen = Some((screen.name.clone(), screen.rect));
        if self.state == State::Window {
            self.memory.window = Some(frame.translate(-screen.rect.min.to_vec2()));
        }
        self.at = Some(screen.clone());
        self.remember();
    }

    /// Writes what is remembered, if it changed.
    fn remember(&mut self) {
        if !remembers() {
            return;
        }
        self.memory.open = self.state != State::Closed;
        let m = Memory { mode: self.choice.lasting(), ..self.memory.clone() };
        if self.remembered.as_ref() != Some(&m) {
            crate::ui_memory::save(place::KEY, m.to_json());
            self.remembered = Some(m);
        }
    }

    /// The screen the window is on.
    pub fn screen(&self) -> Option<u32> {
        self.at.as_ref().filter(|_| self.open()).map(|s| s.id)
    }

    /// End of graineo: the last place.
    pub fn quit(&mut self, ctx: &egui::Context) {
        self.note(ctx);
        crate::ui_memory::flush();
    }

    /// Which photo from now on. Holding again takes the active photo anew.
    fn choose(&mut self, choice: Choice) {
        crate::second_window_test::trace(&format!("mode {:?}", choice.mode));
        self.choice = choice;
        self.held = None;
        self.shared().mode = choice.mode;
        HOLDING.store(choice.mode == Mode::Hold, Ordering::Relaxed);
        self.remember();
    }

    /// Which photo the open window shows.
    pub fn mode(&self) -> Option<Mode> {
        self.open().then_some(self.choice.mode)
    }

    /// Is this texture the held picture, which nothing may be written into?
    pub fn holds(&self, tex: &egui::TextureHandle) -> bool {
        self.held.as_ref().is_some_and(|h| h.texture() == tex.id())
    }

    /// Every pass of the event loop (also while the main window is hidden): keeps the window. One not asked for in a
    /// pass is removed by egui.
    pub fn keep(&mut self, ctx: &egui::Context) {
        if !self.open() {
            return;
        }
        let shared = self.shared.clone();
        ctx.show_viewport_deferred(viewport_id(), self.builder.clone(), move |ui, _class| view::show(ui, &shared));
        crate::background_window::park_other(ctx, viewport_id(), self.builder.position, self.opened_at);
        let there = (self.put_pending || self.fill_pending) && ctx.input(|i| i.raw.viewports.contains_key(&viewport_id())) && self.shared().area_px != Vec2::ZERO;
        if self.put_pending && there {
            self.put_pending = false;
            if let (Some(at), Some(w)) = (&self.at, self.memory.window) {
                Which::Second.put(w.translate(at.rect.min.to_vec2()));
            }
        }
        // full screen once the window is there, on its screen
        if self.fill_pending && there {
            self.fill_pending = false;
            #[cfg(not(any(target_os = "macos", target_family = "wasm")))]
            if let Some(at) = &self.at {
                Which::Second.fill(at.id);
                return;
            }
            ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Fullscreen(true));
        }
    }

    /// The raw input of this window, before its pass (`App::raw_input_hook`).
    pub fn input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::second_window_test::input(ctx, raw);
        let info = raw.viewport();
        let (close, full, focused) = (info.close_requested(), info.fullscreen, info.focused);
        if close {
            self.event(ctx, Event::CloseRequested);
            return;
        }
        // (also when the system takes it out of full screen because its screen is gone)
        self.note(ctx);
        if full.is_some_and(|f| f != self.reported) && !self.check_screen(ctx) || !self.open() {
            return;
        }
        if let Some(full) = full.filter(|f| *f != self.reported) {
            self.reported = full;
            self.event(ctx, Event::Reported(full));
        }
        if raw.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. })) {
            pools::foreground::note_input();
        }
        let before = self.keys.len();
        let mut own = Vec::new();
        for e in &raw.events {
            match key(e) {
                KeyWay::Own(k) => own.extend(k),
                KeyWay::Main => self.keys.push(e.clone()),
                KeyWay::NoKey => {}
            }
            if matches!(e, egui::Event::WindowFocused(false)) && focused != Some(true) {
                self.keys.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
            }
        }
        if self.keys.len() != before {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        // the window itself needs the modifier keys (⌥ + wheel), nothing else of the keyboard
        raw.events.retain(|e| key(e) == KeyWay::NoKey || matches!(e, egui::Event::ModifiersChanged(_)));
        for k in own {
            crate::second_window_test::trace(&format!("key {k:?} stays here"));
            match k {
                OwnKey::FullScreen => self.event(ctx, Event::FullScreenKey),
                OwnKey::Escape => self.event(ctx, Event::Escape),
                zoom => self.shared().keys.push(zoom),
            }
        }
    }

    /// The raw input of the main window: adds the keys pressed in this window since its last pass, each once.
    pub fn hand_over(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput, dialog: bool) {
        if self.keys.is_empty() {
            return;
        }
        let typing = crate::main_focus::keyboard(ctx);
        for e in std::mem::take(&mut self.keys) {
            let over = handed_over(&e, typing, dialog);
            if let egui::Event::Key { key, pressed: true, .. } = &e {
                crate::second_window_test::trace(&format!("key {key:?} {}", if over { "to the main window" } else { "dropped (text field or dialog)" }));
            }
            if over {
                raw.events.push(e);
            }
        }
    }

    /// Does the window draw this texture now?
    pub fn shows(&self, tex: &egui::TextureHandle) -> bool {
        self.open() && matches!(&self.shared().scene.picture, Some(Picture { source: Source::Live(l), .. }) if l.preview.id() == tex.id())
    }

    /// Memory is short: only the version shown stays.
    pub fn relieve(&mut self) {
        let view = self.shared().rested;
        self.guest.relieve(view);
        if let Some(h) = &mut self.held {
            h.relieve();
        }
        self.pictures.trim(self.subject.map(|s| s.0));
    }

    /// The view at rest on `image`, where it lacks pixels.
    pub fn rested(&self, image: i64) -> Option<Rested> {
        self.shared().rested.filter(|r| r.image == image)
    }

    /// Whether the full resolution of the zoomed photo `image` cannot be made: the window then says so.
    pub fn full_missing(&mut self, ctx: &egui::Context, image: i64, missing: bool) {
        let mut s = self.shared();
        let now = if missing { Some(image) } else { s.missing.filter(|&i| i != image) };
        if s.missing != now {
            s.missing = now;
            drop(s);
            ctx.request_repaint_of(viewport_id());
        }
    }

    /// Show `scene` from now on.
    fn publish(&mut self, ctx: &egui::Context, scene: Scene) {
        let mut s = self.shared();
        if s.scene.same(&scene) {
            return;
        }
        crate::second_window_test::trace(&match &scene.picture {
            Some(Picture { image, source: Source::Stored(t, sharp), stand_in, waiting, .. }) => {
                let state = format!("{}{}", if *stand_in { " stand-in" } else { "" }, if *waiting { " waiting" } else { "" });
                format!("shows image {image} stored {}x{} details {}{state}", t.size()[0], t.size()[1], sharp.as_ref().map_or(0, |s| s.details.len()))
            }
            Some(Picture { image, source: Source::Live(l), .. }) => format!("shows image {image} live render {} details {}{}", l.render, l.details.len(), if l.hdr.is_some() { " hdr" } else if l.wide.is_some() { " wide" } else { "" }),
            None => "shows nothing".to_owned(),
        });
        s.scene = Arc::new(scene);
        drop(s);
        ctx.request_repaint_of(viewport_id());
    }
}

/// May the window take a whole screen? A background test run never does.
fn may_fill() -> bool {
    !crate::background_window::active()
}

/// Is the window remembered in this run? Not where a background test run has parked it.
fn remembers() -> bool {
    available() && !cfg!(test) && (may_fill() || external_screen::fake_configured())
}

/// Window options. `unit`: units of the desktop per point; `monitor`: size of the main window's screen (points), for a
/// system that names no screens.
fn builder(target: Option<&Target>, unit: f32, monitor: Option<Vec2>) -> egui::ViewportBuilder {
    let title = crate::tr("Zweites Fenster");
    // it opens without taking the focus: the keys stay where the user works
    let window = egui::ViewportBuilder::default().with_title(title).with_active(false).with_min_inner_size([240.0, 180.0]);
    match target {
        // the test screen: a rectangle on the machine's own screen, nothing there takes the focus
        Some(t) if !t.screen.is_real() => {
            let r = if t.full { t.screen.rect } else { t.window } / unit;
            external_screen::cover(&t.screen).with_title(title).with_position(r.min).with_inner_size(r.size())
        }
        // also before it fills its screen: so it does it there, and has this size when it leaves full screen
        Some(t) => window.with_position((t.window / unit).min).with_inner_size((t.window / unit).size()),
        None => crate::background_window::second(window.with_inner_size(monitor.map_or(Vec2::new(960.0, 600.0), |m| m * place::SHARE))),
    }
}

/// egui sends a plain `request_repaint` to the window whose pass is running. Work in the background that finishes
/// during a pass of the second window means the main window, which would sleep on. The repaint observer names such
/// requests here; a thread passes them on (the observer runs with egui's context locked and cannot).
pub(crate) mod relay {
    use super::*;
    use std::sync::mpsc;
    use std::sync::OnceLock;

    static TO_MAIN: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);
    static UI_THREAD: OnceLock<std::thread::ThreadId> = OnceLock::new();

    pub fn start(ctx: &egui::Context) {
        let _ = UI_THREAD.set(std::thread::current().id());
        let (tx, rx) = mpsc::channel::<()>();
        *TO_MAIN.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let ctx = ctx.clone();
        // ends with the sender (`stop`)
        let _ = sysdirs::thread::Builder::new().name("second-window-relay".into()).spawn(move || {
            while rx.recv().is_ok() {
                while rx.try_recv().is_ok() {}
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        });
    }

    pub fn stop() {
        *TO_MAIN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// A repaint was asked for window `id` (repaint observer, any thread). Returns whether it is this window's, so
    /// nothing the main window owes.
    pub fn observe(id: egui::ViewportId) -> bool {
        if !is_open() || id != viewport_id() {
            return false;
        }
        if UI_THREAD.get().is_some_and(|t| *t != std::thread::current().id()) {
            if let Some(tx) = &*TO_MAIN.lock().unwrap_or_else(|e| e.into_inner()) {
                let _ = tx.send(());
            }
        }
        true
    }
}

impl App {
    /// Menu, shortcut and button.
    pub(crate) fn toggle_second_window(&mut self, ctx: &egui::Context) {
        if available() && !ctx.embed_viewports() {
            let full = !self.second_window.open() && self.second_window.aim(ctx);
            self.second_window.event(ctx, Event::Toggle { full });
        }
    }

    /// Menu of the button: the window goes to this screen, or opens there.
    pub(crate) fn second_window_go(&mut self, ctx: &egui::Context, screen: Screen) {
        let sw = &mut self.second_window;
        if sw.screen() == Some(screen.id) {
            return;
        }
        sw.note(ctx);
        sw.memory.screen = Some((screen.name, screen.rect));
        if sw.open() {
            sw.framed = Which::Second.frame();
            sw.event(ctx, Event::Leave(Why::Move));
        } else if sw.state != State::Away(Why::Show) {
            self.toggle_second_window(ctx);
        }
    }

    /// Bar, menu of the button and shortcut: which photo the window shows (`None`: ⇧⌘↩, hold or release). Opens it.
    pub(crate) fn second_window_choose(&mut self, ctx: &egui::Context, mode: Option<Mode>) {
        if matches!(self.second_window.state, State::Closed | State::Away(Why::Screen)) {
            self.toggle_second_window(ctx);
        }
        if self.second_window.state == State::Closed {
            return;
        }
        let choice = self.second_window.choice;
        self.second_window.choose(mode.map_or_else(|| choice.toggle_hold(), |m| choice.choose(m)));
        ctx.request_repaint_of(viewport_id());
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    /// End of each pass of the main window: show what it shows now.
    pub(crate) fn second_window_follow(&mut self, ctx: &egui::Context) {
        if available() {
            self.second_window.start(ctx);
            let show = self.slideshow.external.as_ref().filter(|_| self.slideshow.open).map(|s| s.id);
            self.second_window.screens(ctx, show);
            if std::mem::take(&mut self.second_window.unplugged) {
                self.notes.complete(engine::text::Text::of("Bildschirm getrennt"), ctx.input(|i| i.time), None);
            }
        }
        crate::second_window_test::step(self, ctx);
        let under_pointer = self.lib.under_pointer.take();
        if self.second_window.open() {
            let pressed = std::mem::take(&mut self.second_window.shared().pressed);
            for p in pressed {
                match p {
                    Press::Mode(m) => self.second_window_choose(ctx, Some(m)),
                    Press::FullScreen => self.second_window.event(ctx, Event::FullScreenKey),
                }
            }
            // a slideshow in the main window: the photo stays (the show is not followed)
            if !self.slideshow.takes_window() {
                self.second_window_show(ctx, under_pointer);
            }
        }
        // an edit in the library renews its preview in another texture than the held one
        self.lib.held_texture = self.second_window.held.as_ref().map(|h| h.texture());
    }

    fn second_window_show(&mut self, ctx: &egui::Context, under_pointer: Option<i64>) {
        let now = ctx.input(|i| i.time);
        self.second_window.pictures.receive(ctx, now);
        if self.second_window.held.is_some() {
            self.second_window_held(ctx, now);
            return;
        }
        // the photo followed; while there is none for a moment (people, a new list) the last one stays
        if let Some(image) = self.second_window_subject(ctx, now, under_pointer) {
            if self.second_window.subject.is_none_or(|(i, _)| i != image) {
                if self.second_window.choice.mode == Mode::Hover {
                    // the pointer went on: nothing more for the photo before
                    if let Some((before, _)) = self.second_window.subject {
                        self.lib.stored_version_unwanted(before);
                    }
                    self.second_window.pictures.only(Some(image));
                }
                self.second_window.subject = Some((image, now));
                self.second_window.loose = None;
            }
        } else if self.entries.is_empty() && self.lib.active_image().is_none() {
            self.second_window.subject = None;
        }
        let Some((image, since)) = self.second_window.subject else {
            self.second_window.publish(ctx, Scene::default());
            return;
        };
        let hold = self.second_window.choice.mode == Mode::Hold;
        let shown = self.second_window.shared().scene.picture.as_ref().is_some_and(|p| p.image == image);
        let (developed, helper) = self.second_window_developed(image);
        let way = way(developed, helper, shown);
        match way {
            Way::Live => {
                self.second_window.guest.clear();
                self.second_window_sharpen(ctx, now);
            }
            Way::Stored => self.second_window_guest(ctx, now, image, now - since, None),
            Way::Keep => {
                // held behind a helper view: what is shown, in settings nobody knows any more
                let picture = self.second_window.shared().scene.picture.clone().filter(|_| hold);
                self.second_window.held = picture.map(|p| Held::new(p, None, now));
                return;
            }
        }
        let stored = self.second_window_stored(ctx, now, image, now - since);
        let picture = match way {
            Way::Live => {
                let live = self.second_window_live(image);
                // the finished version in the size of the window is sharper than the preview of the running development
                // (zoomed in only until something of the place shown is there)
                let zoomed_details = zoomed() && matches!(&live, Some((Picture { source: Source::Live(l), .. }, _)) if !l.details.is_empty());
                // (it has no light above white)
                let glows = self.second_window.shared().hdr_screen && matches!(&live, Some((Picture { source: Source::Live(l), .. }, _)) if l.hdr.is_some());
                let exact = !zoomed_details && !glows && live.as_ref().is_some_and(|(l, whole)| !*whole && self.second_window_exact(l.image));
                if exact { stored } else { live.map(|l| l.0).or(stored) }
            }
            _ => stored,
        };
        // a stored version is read in a moment: what is shown stays until then
        let left = GRACE - (now - since);
        if !shown && left > 0.0 && self.second_window.choice.mode == Mode::Hover && way == Way::Stored && self.second_window.pictures.reading(image) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left + 0.005));
            return;
        }
        if let Some(picture) = picture {
            if hold {
                // (while a slider moves the render lags behind the settings: held once they agree)
                let state = self.second_window_state(image).filter(|(s, _)| way != Way::Live || self.second_window_renders(image, s));
                self.second_window.held = state.map(|s| Held::new(picture.clone(), Some(s), now));
            }
            self.second_window.publish(ctx, Scene { picture: Some(picture) });
        } else if self.second_window.shared().scene.picture.as_ref().is_some_and(|p| p.image != image) {
            // nothing of the new photo yet: never the old one under its name
            self.second_window.publish(ctx, Scene::default());
        }
    }

    /// A photo is held: its picture stays; sharper parts of exactly its state are added.
    fn second_window_held(&mut self, ctx: &egui::Context, now: f64) {
        let Some(mut held) = self.second_window.held.take() else { return };
        let image = held.image;
        if let Some((s, stored)) = held.state.clone() {
            let (developed, helper) = self.second_window_developed(image);
            let same = self.second_window_unchanged(image, &s);
            if same && developed && !helper && self.second_window_renders(image, &s) {
                self.second_window.guest.clear();
                self.second_window_sharpen(ctx, now);
                if let Some((p, _)) = self.second_window_live(image) {
                    held.sharpen(p);
                }
            } else if held.whole() {
                self.second_window.guest.clear();
            } else {
                let rest = now - held.since;
                if same {
                    let need = self.second_window_need(ctx, held.full());
                    self.second_window_want(ctx, now, image, need, rest);
                    if let Some(p) = self.second_window.pictures.exact(image, engine::fingerprint::settings_fp(&s), need) {
                        held.sharpen(Picture { image, full: held.full(), source: Source::Stored(p.tex.clone(), None), stand_in: false, waiting: false });
                    }
                }
                self.second_window_guest(ctx, now, image, rest, Some((&s, stored)));
                held.add(self.second_window.guest.sharp(image));
            }
        }
        let picture = held.picture();
        self.second_window.held = Some(held);
        self.second_window.publish(ctx, Scene { picture: Some(picture) });
    }

    /// The settings of a photo now and whether they are its own (`Entry::stored`).
    fn second_window_state(&mut self, image: i64) -> Option<(develop::Settings, bool)> {
        let (s, stored) = match self.entries.iter().position(|e| e.image == image) {
            Some(i) => {
                self.ensure_entry(i);
                (self.entries[i].settings.clone(), self.entries[i].stored)
            }
            None => {
                self.second_window_read(image);
                self.second_window.loose.as_ref().filter(|l| l.image == image).map(|l| (l.settings.clone(), l.stored))?
            }
        };
        Some((develop::Settings { view: develop::View::Developed, ..s }, stored))
    }

    /// Does the photo still have the settings `s`?
    fn second_window_unchanged(&self, image: i64, s: &develop::Settings) -> bool {
        match self.entries.iter().find(|e| e.image == image) {
            Some(e) => e.loaded && same_photo(&e.settings, s),
            None => self.second_window.loose.as_ref().is_some_and(|l| l.image == image && same_photo(&l.settings, s)),
        }
    }

    /// Does the texture of the main window show `image` in the settings `s`?
    fn second_window_renders(&self, image: i64, s: &develop::Settings) -> bool {
        self.current.as_ref().is_some_and(|c| c.image == image && c.render.as_ref().is_some_and(|(_, r)| same_photo(r, s)))
    }

    /// The photo the window follows (library image id): the active one, or the one under the pointer.
    fn second_window_subject(&mut self, ctx: &egui::Context, now: f64, under_pointer: Option<i64>) -> Option<i64> {
        if self.in_people() {
            return None;
        }
        if self.second_window.choice.mode == Mode::Hover {
            let (image, wait) = self.second_window.pointer.see(under_pointer, now);
            if let Some(s) = wait {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(s));
            }
            if image.is_some() {
                return image;
            }
        }
        if self.in_grid() {
            return self.lib.active_image();
        }
        self.active_entry().map(|i| self.entries[i].image)
    }

    /// Does the main window have `image` developed (`true, _`), and is its texture or crop a helper view (`_, true`)?
    fn second_window_developed(&self, image: i64) -> (bool, bool) {
        let Some(c) = self.current.as_ref().filter(|c| c.image == image && c.texture.is_some()) else { return (false, false) };
        let (Some((_, rendered)), Some(e)) = (&c.render, self.entries.get(c.index)) else { return (false, false) };
        // in the grid nothing renders: a texture from before an edit (several photos at once) is an old picture
        let developed = e.image == image && (!self.in_grid() || *rendered == e.settings);
        (developed, self.crop_mode.is_some() || rendered.view != develop::View::Developed || develop::reveal::in_look(rendered))
    }

    /// The main window's textures of its photo `image`; the flag: the whole photo is there at full resolution.
    fn second_window_live(&self, image: i64) -> Option<(Picture, bool)> {
        let c = self.current.as_ref()?;
        let (preview, (render, rendered)) = (c.texture.clone()?, c.render.as_ref()?);
        let s = &self.entries.get(c.index)?.settings;
        let [w, h] = c.loaded.full_size;
        let frame = develop::geometry::Frame::from_settings(s, w, h, c.loaded.cal.orientation);
        // as in the main window (`viewer`): coarse to fine, only what shows these settings
        let mut details: Vec<Arc<crate::DetailTex>> = Vec::new();
        details.extend(c.detail_half.iter().filter(|(_, hs)| hs == s).map(|(t, _)| t.clone()));
        details.extend(c.detail_kept.of(s).map(|k| k.tex.clone()));
        for (t, _, ds) in c.detail_prev.iter().chain(&c.detail) {
            if ds == s {
                details.push(t.clone());
            }
        }
        let whole = c.detail.as_ref().is_some_and(|(_, r, ds)| ds == s && *r == [0, 0, w, h]);
        let live = Live {
            preview,
            render: *render,
            wide: self.display.wide_preview(c.index, rendered).cloned(),
            hdr: self.display.hdr_preview(c.index, rendered).cloned(),
            frame,
            sensor: [w as f32, h as f32],
            preview_scale: c.loaded.previews.developed_size[0] as f32 / (w as f32).max(1.0),
            details,
        };
        Some((Picture { image, full: Vec2::new(frame.w, frame.h), source: Source::Live(live), stand_in: false, waiting: false }, whole))
    }

    /// Is a version in the size of the window here that shows exactly the current settings?
    fn second_window_exact(&mut self, image: i64) -> bool {
        let Some(s) = self.current.as_ref().and_then(|c| self.entries.get(c.index)).map(|e| &e.settings) else { return false };
        let sw = &mut self.second_window;
        if sw.fingerprint.as_ref().is_none_or(|(of, _)| of != s) {
            sw.fingerprint = Some((s.clone(), engine::fingerprint::settings_fp(s)));
        }
        sw.fingerprint.as_ref().is_some_and(|(_, fp)| sw.pictures.exact(image, *fp, sw.need).is_some())
    }

    /// The picture of a photo from the library's store: the version in the size of the window, before it is there the
    /// preview. `rest`: how long the photo has been the active one.
    fn second_window_stored(&mut self, ctx: &egui::Context, now: f64, image: i64, rest: f64) -> Option<Picture> {
        let preview = self.lib.large_preview(image).map(|t| t.0);
        let need = self.second_window_need(ctx, preview.as_ref().map(|t| t.size_vec2()).unwrap_or(Vec2::new(3.0, 2.0)));
        let waiting = self.second_window_want(ctx, now, image, need, rest);
        let sized = self.second_window.pictures.get(image).map(|p| p.tex.clone());
        let hover = self.second_window.choice.mode == Mode::Hover;
        let (stand_in, waiting) = (hover && sized.is_none(), hover && sized.is_none() && waiting);
        let tex = sized.or(preview)?;
        // 100 % are the pixels of the photo, also where the stored picture holds fewer of them
        let size = tex.size_vec2();
        let long = self.second_window_long_edge(image).unwrap_or(need as f32).max(1.0);
        let sharp = self.second_window.guest.sharp(image);
        let full = sharp.as_ref().map_or(size * (long / size.max_elem().max(1.0)), |s| Vec2::new(s.frame.w, s.frame.h));
        // (zoomed in: the whole photo at full resolution)
        let stand_in = stand_in && !sharp.as_ref().is_some_and(Sharp::is_whole);
        Some(Picture { image, full, source: Source::Stored(tex, sharp), stand_in, waiting: stand_in && waiting })
    }

    /// Long edge (pixels) of a photo of these proportions fitted into the window.
    fn second_window_need(&mut self, ctx: &egui::Context, aspect: Vec2) -> u32 {
        let area = self.second_window.shared().area_px;
        let need = (aspect * (area.x / aspect.x).min(area.y / aspect.y)).max_elem().round() as u32;
        self.second_window.need = need.min(ctx.input(|i| i.max_texture_side) as u32);
        self.second_window.need
    }

    /// Long edge of the photo in its own pixels, cropped as its settings say (once they are read).
    fn second_window_long_edge(&self, image: i64) -> Option<f32> {
        let row = self.lib.row_of_image(image)?;
        let (w, h) = (row.width.filter(|w| *w > 0)?, row.height.filter(|h| *h > 0)?);
        let turned = match row.orientation {
            Some(5 | 6) => 1,
            Some(3 | 4) => 2,
            Some(7 | 8) => 3,
            _ => 0,
        };
        let listed = self.entries.iter().find(|e| e.image == image && e.loaded).map(|e| &e.settings);
        let settings = listed.or_else(|| self.second_window.loose.as_ref().filter(|l| l.image == image).map(|l| &l.settings));
        Some(match settings {
            Some(s) => {
                let f = develop::geometry::Frame::from_settings(s, w as usize, h as usize, turned);
                f.w.max(f.h)
            }
            None => w.max(h) as f32,
        })
    }

    /// Read the settings of a photo that is not in the list of Develop.
    fn second_window_read(&mut self, image: i64) {
        if self.second_window.loose.as_ref().is_none_or(|l| l.image != image) {
            let Some(s) = self.lib.source_of(image) else { return };
            let (settings, _, stored) = crate::sidecar::load_entry(&s.path, s.copy.as_deref());
            self.second_window.loose = Some(Loose { image, there: s.state == 0 && s.format != "VIDEO", path: s.path, copy: s.copy, name: s.name, settings, stored });
        }
    }

    /// Ask for the version in the size of the window. Returns whether it is still to come.
    fn second_window_want(&mut self, ctx: &egui::Context, now: f64, image: i64, need: u32, rest: f64) -> bool {
        if need == 0 || self.second_window.pictures.failed(image) {
            return false;
        }
        let resting = rest >= REST;
        if self.main_window_works(ctx) {
            self.second_window.main_worked = Some(now);
        }
        let idle = self.second_window.main_worked.map_or(IDLE, |t| now - t);
        let turn = Moment {
            resting,
            active: self.active_entry().is_some_and(|i| self.entries[i].image == image),
            grid: self.in_grid(),
            tool: self.editing_tool_open(),
            whole_comes: self.second_window.guest.brings_whole(self.second_window.rested(image)),
            saving: crate::perf_mode::saving().is_some(),
            main_works: idle < IDLE,
        }
        .turn();
        if turn == Turn::Later {
            self.second_window.pictures.stop();
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((IDLE - idle).max(0.01)));
        }
        let (wanted, now_free) = (turn != Turn::Never, turn == Turn::Now);
        if !resting {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((REST - rest).max(0.01)));
        }
        let lane = engine::threads::Lane::Ahead;
        if let Some(pos) = self.entries.iter().position(|e| e.image == image) {
            self.ensure_entry(pos);
            let e = &self.entries[pos];
            let there = e.state == 0 && e.format != "VIDEO";
            let develop = now_free && there;
            let request = Request { image, name: &e.name, path: &e.path, copy: e.copy.as_deref(), settings: &e.settings, stored: e.stored, need, wait: STORED_WAIT, lane, develop };
            self.second_window.pictures.want(ctx, now, &mut self.lib, &request);
            wanted && there && !self.second_window.pictures.settled(image)
        } else if resting || self.second_window.choice.mode == Mode::Hover && self.lib.has_stored_version(image) {
            // the list of Develop follows the grid only when needed: read this one photo
            self.second_window_read(image);
            let SecondWindow { loose: Some(l), pictures, .. } = &mut self.second_window else { return false };
            if l.image != image {
                return false;
            }
            let (there, develop) = (l.there, now_free && l.there);
            let request = Request { image, name: &l.name, path: &l.path, copy: l.copy.as_deref(), settings: &l.settings, stored: l.stored, need, wait: STORED_WAIT, lane, develop };
            pictures.want(ctx, now, &mut self.lib, &request);
            wanted && there && !pictures.settled(image)
        } else {
            false
        }
    }
}

/// What decides whether the photo shown is developed in the size of the window.
#[derive(Clone, Copy, Default)]
struct Moment {
    /// shown for [`REST`]
    resting: bool,
    /// the active photo of the main window
    active: bool,
    /// the main window shows the grid
    grid: bool,
    /// an editing tool is open there
    tool: bool,
    /// the zoomed window brings the whole photo anyway
    whole_comes: bool,
    /// battery, heat or memory pressure
    saving: bool,
    /// the main window works, or did less than [`IDLE`] ago
    main_works: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Never,
    /// once the main window has finished; what runs stops
    Later,
    Now,
}

impl Moment {
    fn turn(self) -> Turn {
        // the main window develops its photo itself (in the grid only for an editing tool): never a second time
        let own = self.active && (!self.grid || self.tool);
        if !self.resting || own || self.whole_comes || self.saving {
            Turn::Never
        } else if self.main_works {
            Turn::Later
        } else {
            Turn::Now
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers};

    #[test]
    fn a_resting_photo_is_developed_also_beside_an_open_tool() {
        let rest = Moment { resting: true, grid: true, ..Default::default() };
        let table = [
            (rest, Turn::Now),
            (Moment { tool: true, ..rest }, Turn::Now),
            (Moment { tool: true, grid: false, ..rest }, Turn::Now),
            (Moment { active: true, ..rest }, Turn::Now),
            // its own photo the main window develops itself
            (Moment { active: true, tool: true, ..rest }, Turn::Never),
            (Moment { active: true, grid: false, ..rest }, Turn::Never),
            // the main window first
            (Moment { tool: true, main_works: true, ..rest }, Turn::Later),
            (Moment { main_works: true, ..rest }, Turn::Later),
            (Moment { resting: false, tool: true, ..rest }, Turn::Never),
            (Moment { saving: true, tool: true, ..rest }, Turn::Never),
            (Moment { whole_comes: true, tool: true, ..rest }, Turn::Never),
        ];
        for (i, (moment, turn)) in table.into_iter().enumerate() {
            assert_eq!(moment.turn(), turn, "row {i}");
        }
    }

    #[test]
    fn every_transition() {
        use Effect as X;
        use Event as E;
        use State::*;
        use Why::*;
        let table = [
            // (from, event, may fill a screen, to, effect)
            (Closed, E::Toggle { full: false }, true, Window, X::Open),
            (Closed, E::Toggle { full: true }, true, FullScreen, X::Open),
            (Closed, E::Toggle { full: true }, false, Window, X::Open),
            (Closed, E::Back { full: true }, true, FullScreen, X::Open),
            (Closed, E::Leave(Screen), true, Closed, X::Nothing),
            // started without its screen: as after unplugging
            (Closed, E::Missing, true, Away(Screen), X::Nothing),
            (Window, E::Missing, true, Window, X::Nothing),
            (FullScreen, E::Missing, true, FullScreen, X::Nothing),
            (Away(Screen), E::Missing, true, Away(Screen), X::Nothing),
            (Closed, E::CloseRequested, true, Closed, X::Nothing),
            (Closed, E::FullScreenKey, true, Closed, X::Nothing),
            (Closed, E::Escape, true, Closed, X::Nothing),
            (Closed, E::Reported(true), true, Closed, X::Nothing),
            (Closed, E::Reported(false), true, Closed, X::Nothing),
            (Window, E::Toggle { full: true }, true, Closed, X::Close),
            (Window, E::CloseRequested, true, Closed, X::Close),
            (Window, E::FullScreenKey, true, FullScreen, X::FullScreen(true)),
            (Window, E::FullScreenKey, false, Window, X::Nothing),
            (Window, E::Escape, true, Window, X::Nothing),
            (Window, E::Reported(true), true, FullScreen, X::Nothing),
            (Window, E::Reported(false), true, Window, X::Nothing),
            (FullScreen, E::Toggle { full: false }, true, Closed, X::Close),
            (FullScreen, E::CloseRequested, true, Closed, X::Close),
            (FullScreen, E::FullScreenKey, true, Window, X::FullScreen(false)),
            (FullScreen, E::Escape, true, Window, X::FullScreen(false)),
            (FullScreen, E::Reported(true), true, FullScreen, X::Nothing),
            (FullScreen, E::Reported(false), true, Window, X::Nothing),
            (Window, E::Back { full: true }, true, Window, X::Nothing),
            (FullScreen, E::Back { full: false }, true, FullScreen, X::Nothing),
            (Window, E::Leave(Show), true, Away(Show), X::Leave),
            (FullScreen, E::Leave(Screen), true, Away(Screen), X::Leave),
            (FullScreen, E::Leave(Move), true, Away(Move), X::Leave),
            (Away(Screen), E::Back { full: true }, true, FullScreen, X::Open),
            (Away(Screen), E::Back { full: true }, false, Window, X::Open),
            (Away(Show), E::Back { full: false }, true, Window, X::Open),
            (Away(Move), E::Back { full: true }, true, FullScreen, X::Open),
            // wanted again before its screen is back; not wanted any more after the slideshow
            (Away(Screen), E::Toggle { full: false }, true, Window, X::Open),
            (Away(Show), E::Toggle { full: false }, true, Closed, X::Close),
            (Away(Move), E::Toggle { full: true }, true, Closed, X::Close),
            // the screen goes during the slideshow
            (Away(Show), E::Leave(Screen), true, Away(Screen), X::Nothing),
            (Away(Screen), E::Leave(Show), true, Away(Screen), X::Nothing),
            // late news of the window that is gone
            (Away(Screen), E::Reported(false), true, Away(Screen), X::Nothing),
            (Away(Show), E::CloseRequested, true, Away(Show), X::Nothing),
            (Away(Show), E::FullScreenKey, true, Away(Show), X::Nothing),
            (Away(Show), E::Escape, true, Away(Show), X::Nothing),
        ];
        for (from, event, may, to, effect) in table {
            assert_eq!(from.apply(event, may), (to, effect), "{from:?} {event:?} {may}");
        }
    }

    fn press(key: Key, modifiers: Modifiers, repeat: bool) -> egui::Event {
        egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat, modifiers }
    }

    #[test]
    fn only_zoom_full_screen_and_esc_stay_here() {
        let (n, c) = (Modifiers::NONE, Modifiers::COMMAND);
        let sa = Modifiers { shift: true, alt: true, ..n };
        for (key_, m, own) in [
            (Key::Z, n, OwnKey::ZoomToggle),
            (Key::Plus, c, OwnKey::ZoomIn),
            (Key::Minus, c, OwnKey::ZoomOut),
            (Key::Num0, c, OwnKey::ZoomFit),
            (Key::F, n, OwnKey::FullScreen),
            (Key::F, sa, OwnKey::FullScreen),
            (Key::Escape, n, OwnKey::Escape),
        ] {
            assert_eq!(key(&press(key_, m, false)), KeyWay::Own(Some(own)), "{key_:?}");
            // held or let go: still not the main window's
            assert_eq!(key(&press(key_, m, true)), KeyWay::Own(None), "{key_:?} repeated");
        }
        for (k, m) in [(Key::Num0, n), (Key::Num5, n), (Key::P, n), (Key::X, n), (Key::U, n), (Key::ArrowRight, n), (Key::ArrowLeft, n), (Key::Z, c), (Key::F, c), (Key::Escape, c), (Key::Tab, n), (Key::Space, n), (Key::Enter, c)] {
            assert_eq!(key(&press(k, m, false)), KeyWay::Main, "{k:?}");
        }
        assert_eq!(key(&egui::Event::Text("5".into())), KeyWay::Main);
        assert_eq!(key(&egui::Event::Copy), KeyWay::Main);
        assert_eq!(key(&egui::Event::PointerGone), KeyWay::NoKey);
    }

    #[test]
    fn nothing_is_typed_blindly() {
        let five = press(Key::Num5, Modifiers::NONE, false);
        for (typing, dialog, over) in [(false, false, true), (true, false, false), (false, true, false), (true, true, false)] {
            assert_eq!(handed_over(&five, typing, dialog), over);
            assert_eq!(handed_over(&egui::Event::Text("5".into()), typing, dialog), over);
            assert!(handed_over(&egui::Event::ModifiersChanged(Modifiers::NONE), typing, dialog), "a modifier key never stays held");
        }
    }

    #[test]
    fn a_key_reaches_the_main_window_once() {
        let ctx = egui::Context::default();
        let mut w = SecondWindow { state: State::Window, ..Default::default() };
        let mut raw = egui::RawInput { viewport_id: viewport_id(), events: vec![press(Key::Num5, Modifiers::NONE, false), press(Key::Z, Modifiers::NONE, false), egui::Event::PointerGone], ..Default::default() };
        raw.viewports.insert(viewport_id(), Default::default());
        w.input(&ctx, &mut raw);
        assert_eq!(raw.events, vec![egui::Event::PointerGone], "the window keeps no key");
        assert_eq!(w.shared().keys, vec![OwnKey::ZoomToggle]);
        let mut main = egui::RawInput::default();
        w.hand_over(&ctx, &mut main, false);
        assert_eq!(main.events, vec![press(Key::Num5, Modifiers::NONE, false)]);
        let mut next = egui::RawInput::default();
        w.hand_over(&ctx, &mut next, false);
        assert!(next.events.is_empty());
    }

    #[test]
    fn where_the_picture_comes_from() {
        for (developed, helper, shown, expected) in [
            (true, false, false, Way::Live),
            (true, false, true, Way::Live),
            // crop open or a step of the pipeline: the finished photo stays
            (true, true, true, Way::Keep),
            (true, true, false, Way::Stored),
            (false, false, false, Way::Stored),
            (false, false, true, Way::Stored),
            (false, true, true, Way::Stored),
        ] {
            assert_eq!(way(developed, helper, shown), expected, "{developed} {helper} {shown}");
        }
    }

    #[test]
    fn opens_without_focus_and_on_its_screen() {
        let r = |x: f32, y: f32, w: f32, h: f32| egui::Rect::from_min_size(egui::pos2(x, y), Vec2::new(w, h));
        let tv = Screen { id: 3, name: "TV".into(), rect: r(1500.0, 0.0, 1920.0, 1080.0) };
        let mut t = Target { screen: tv, full: true, window: r(1980.0, 270.0, 960.0, 540.0) };
        // (also at an interface size of 200 %)
        for (unit, at, size) in [(1.0, egui::pos2(1980.0, 270.0), Vec2::new(960.0, 540.0)), (2.0, egui::pos2(990.0, 135.0), Vec2::new(480.0, 270.0))] {
            let b = builder(Some(&t), unit, None);
            assert_eq!((b.active, b.position, b.inner_size), (Some(false), Some(at), Some(size)));
        }
        t.screen.id = external_screen::FAKE_ID;
        let b = builder(Some(&t), 1.0, None);
        assert_eq!((b.active, b.position, b.inner_size), (Some(false), Some(egui::pos2(1500.0, 0.0)), Some(Vec2::new(1920.0, 1080.0))));
        let b = builder(None, 1.0, Some(Vec2::new(1512.0, 982.0)));
        assert_eq!((b.active, b.inner_size), (Some(false), Some(Vec2::new(756.0, 491.0))));
    }
}
