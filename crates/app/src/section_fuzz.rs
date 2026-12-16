//! Test hook `GRAINEO_SECTION_FUZZ` (only with `GRAINEO_DATA_DIR`): a long-running random test ("monkey test") of the
//! sections of the trays, inside the running app, with real input events.
//!
//! - `GRAINEO_SECTION_FUZZ="seed=7;steps=300"` (short: `7:300`): a reproducible random sequence of steps. Each step is
//!   one user action, sent as raw pointer/key events through `raw_input_hook` (the same path as the mouse): click,
//!   ⌘-click, ⌥-click and double click on a header; dragging a header within its tray (onto the upper part, middle or
//!   lower part of another header, below the last one), into the other side panel ("Neuer Bereich" or an existing
//!   zone), onto the photo (floating field) and back, Escape in the middle of a drag; scrolling a tray; dragging the
//!   width grip of a panel; Color ↔ black & white (V). Switching the tool (Edit, Masks, Info, Film & Look,
//!   darkroom trays, Print), the photo, the solo mode and restarting the app go through the same functions as their
//!   buttons (`choose_tool`, `select` …), not through pointer events.
//! - `GRAINEO_SECTION_FUZZ=plan`: a fixed plan instead: every section of every tray opened and closed once (Edit, Masks,
//!   Info, darkroom, Print), for each photo kind of the folder and in colour and black & white, then the user
//!   flow of 1.8.0-test.6/7 (Noise and the tone equalizer to the left, back to the right, Noise to the very bottom).
//! - More keys: `upto=<n>` stops after step n and keeps the window open (`hold=1`) – replaying a finding;
//!   `shots=<n>` takes a screenshot after each of the last n steps before `upto`.
//! - `GRAINEO_SECTION_FUZZ_OUT=<dir>`: where the step log, the findings and screenshots go (default
//!   `<data>/section-fuzz`). `GRAINEO_SECTION_FUZZ_RESTART=1` (set by `scripts/section-fuzz.py`): the step "restart"
//!   is allowed – the app writes what it shows to `resume.json`, quits, and the script starts it again; the new start
//!   compares what it shows with it and goes on with the next step.
//!
//! After every step, once the layout stands still, the invariants are checked (see [`check`]): every section of the
//! shown tray exactly once on screen (tray, zones, floating fields), no other doubled section header, the order on
//! screen equals the order of the model, the model equals `settings.json`, no header outside the window, no two headers
//! of a tray on top of each other, two neighbouring cards exactly one card gap apart, a header out of view can be scrolled into view, a click on a header opens/closes it,
//! the solo mode keeps one section of the tray open, frames keep coming (a gap over 2 s is reported). A finding is
//! written to stderr (`section-fuzz FINDING …`), to `findings.txt` and with a screenshot.
//!
//! What is on screen is read from the accessibility tree of the frame (headers report themselves as disclosure
//! triangles with their title and open state) and the widget rects of egui – not from the sections' own bookkeeping,
//! so a section that the model lists but nobody draws is found. Purely observing: nothing of the panels is changed
//! except through the input events and the functions named above.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write as _;
use std::path::PathBuf;

use eframe::egui;
use egui::{Event, Modifiers, Pos2, Rect};

use crate::panel_zones::{self, Side};
use crate::section_dock;
use crate::workspace::ToolTab;
use crate::{App, Tab};

/// Frames further apart than this are a finding (seconds).
const FRAME_GAP_S: f64 = 2.0;
/// A step's layout must stand still this many frames before it is checked.
const STILL_FRAMES: u32 = 5;
/// Longest wait for a still layout (seconds) – longer is a finding ("does not come to rest").
const SETTLE_MAX_S: f64 = 5.0;
/// Longest wait for a photo to load (seconds).
const LOAD_MAX_S: f64 = 60.0;

// ---------------------------------------------------------------------------------------------------------------
// configuration

#[derive(Clone, Debug)]
struct Config {
    seed: u64,
    steps: u32,
    plan: bool,
    upto: Option<u32>,
    hold: bool,
    shots: u32,
    out: PathBuf,
    restart: bool,
}

fn config() -> Option<&'static Config> {
    static C: std::sync::OnceLock<Option<Config>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let data = engine::env::var("GRAINEO_DATA_DIR").ok()?;
        let spec = engine::env::var("GRAINEO_SECTION_FUZZ").ok()?;
        let mut c = Config { seed: 1, steps: 300, plan: false, upto: None, hold: false, shots: 0, out: PathBuf::from(&data).join("section-fuzz"), restart: engine::env::var("GRAINEO_SECTION_FUZZ_RESTART").as_deref() == Ok("1") };
        if let Ok(o) = engine::env::var("GRAINEO_SECTION_FUZZ_OUT") {
            c.out = PathBuf::from(o);
        }
        for part in spec.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            match part.split_once('=') {
                Some(("seed", v)) => c.seed = v.parse().unwrap_or(1),
                Some(("steps", v)) => c.steps = v.parse().unwrap_or(300),
                Some(("upto", v)) => c.upto = v.parse().ok(),
                Some(("hold", v)) => c.hold = v == "1",
                Some(("shots", v)) => c.shots = v.parse().unwrap_or(0),
                None if part == "plan" => c.plan = true,
                None => {
                    if let Some((s, n)) = part.split_once(':') {
                        c.seed = s.parse().unwrap_or(1);
                        c.steps = n.parse().unwrap_or(300);
                    }
                }
                _ => {}
            }
        }
        let _ = sysdirs::vfs::create_dir_all(&c.out);
        Some(c)
    })
    .as_ref()
}

/// Is the monkey test running?
pub fn on() -> bool {
    config().is_some()
}

// ---------------------------------------------------------------------------------------------------------------
// what is on screen

/// A section header drawn this frame.
#[derive(Clone, Debug)]
struct Head {
    key: String,
    label: String,
    rect: Rect,
    /// the part not clipped away (empty: scrolled out of view)
    clip: Rect,
    open: bool,
    enabled: bool,
    /// the header of a floating field (a click on its title moves it; its caret on the right opens/closes it)
    field: bool,
}

impl Head {
    fn visible(&self) -> bool {
        self.clip.is_positive() && self.clip.height() >= 0.8 * self.rect.height()
    }
    /// where a click on the header lands: on its title, away from the buttons on the right
    fn grab(&self) -> Pos2 {
        let c = self.clip.intersect(self.rect);
        egui::pos2(self.rect.left() + 40.0f32.min(self.rect.width() * 0.3), c.center().y)
    }
}

#[derive(Clone, Debug, Default)]
struct TrayObs {
    name: String,
    /// all sections the tray's code drew this frame (also floating ones and those in zones)
    code: Vec<String>,
    /// the docked ones in display order
    shown: Vec<String>,
    floating: Vec<String>,
}

#[derive(Clone, Debug)]
struct Obs {
    t: f64,
    heads: Vec<Head>,
    trays: Vec<TrayObs>,
    screen: Rect,
    /// context: view, tool, photo, kind, black & white, loading
    view: String,
    tool: String,
    photo: Option<usize>,
    kind: String,
    mono: bool,
    loading: bool,
    photos: usize,
    drag: bool,
    /// zone frames per side: (index, surface)
    zones: Vec<(Side, usize, Rect)>,
    /// width grips: (panel key, hit rect)
    grips: Vec<(&'static str, Rect)>,
    /// zone items of the shown view
    zone_items: Vec<String>,
    /// placeholder cards of further zones this frame (item, rect)
    placeholders: Vec<(String, Rect)>,
    /// a wheel notch is still being smoothed out: the scroll areas go on moving
    scrolling: bool,
    placement: serde_json::Value,
    left_is_tray: bool,
}

impl Obs {
    fn head(&self, key: &str) -> Option<&Head> {
        self.heads.iter().find(|h| h.key == key)
    }
    fn tray(&self, name: &str) -> Option<&TrayObs> {
        self.trays.iter().find(|t| t.name == name)
    }
    /// sections the checks know: those of the shown trays and of the zones
    fn known(&self) -> HashSet<String> {
        let mut s: HashSet<String> = self.trays.iter().flat_map(|t| t.code.iter().cloned()).collect();
        s.extend(self.zone_items.iter().filter_map(|i| i.split_once('/').map(|(_, k)| k.to_string())));
        s
    }
    fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for x in &self.heads {
            x.key.hash(&mut h);
            ((x.rect.top() * 2.0) as i64, (x.rect.left() * 2.0) as i64, (x.clip.height() * 2.0) as i64, x.open).hash(&mut h);
        }
        (self.drag, self.loading, &self.view, &self.tool, self.photo, self.mono).hash(&mut h);
        h.finish()
    }
    fn home(&self, side: Side) -> Option<Rect> {
        self.zones.iter().find(|z| z.0 == side && z.1 == 0).map(|z| z.2)
    }
}

/// The trays the shown view draws (their sections must all be on screen).
fn active_trays(app: &App) -> Vec<&'static str> {
    if app.print_room.open { return Vec::new(); }
    if app.current.is_none() || app.in_grid() { return Vec::new(); }
    // the darkroom's fächer are fixed cards: they hold no sections to find
    if app.darkroom_active() { return Vec::new(); }
    let tray = |tool| match tool {
        ToolTab::Edit => Some("edit"), ToolTab::Masks => Some("masks"), ToolTab::Retouch => Some("retouch"),
        ToolTab::Info => Some("info"), ToolTab::Sensor => Some("sensor"),
        _ => None,
    };
    let mut result = Vec::new();
    if app.show_right || app.peek[3] {
        if let Some(name) = tray(app.tool_rail_active()) { result.push(name); }
    }
    if app.left_open() || app.peek[2] {
        if let Some(name) = app.placement.view(app.placement_view()).left_tool().and_then(tray) {
            if !result.contains(&name) { result.push(name); }
        }
    }
    result
}

fn view_name(app: &App) -> String {
    if app.print_room.open {
        "print".into()
    } else if app.darkroom_active() {
        "darkroom".into()
    } else if app.in_grid() {
        "library".into()
    } else {
        match app.tab { Tab::Develop => "develop", Tab::Sensor => "sensor", Tab::Library => "library" }.into()
    }
}

fn tool_name(app: &App) -> String {
    if app.darkroom_active() {
        return format!("darkroom-{:?}", app.darkroom.tool).to_lowercase();
    }
    if app.profile_browser {
        return "filmlook".into();
    }
    format!("{:?}", app.tool_rail_active()).to_lowercase()
}

fn photo_kind(app: &App, i: usize) -> String {
    let ext = app.entries.get(i).and_then(|e| e.path.extension()).map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "x3f" => "sigma".into(),
        "png" | "jpg" | "jpeg" | "tif" | "tiff" => "image".into(),
        _ => "raw".into(),
    }
}

fn read_obs(app: &App, ctx: &egui::Context) -> Obs {
    use egui::accesskit::{Role, Toggled};
    // read under the context's lock only: nothing else of the context is asked inside
    let raw: Vec<(String, Rect, Rect, bool, bool)> = ctx.viewport(|vp| {
        let Some(st) = vp.this_pass.accesskit_state.as_ref() else { return Vec::new() };
        st.nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::DisclosureTriangle)
            .filter_map(|(id, n)| {
                let w = vp.this_pass.widgets.get(*id)?;
                let label = n.label()?.to_string();
                Some((label, w.rect, w.interact_rect, n.toggled() == Some(Toggled::True), !n.is_disabled()))
            })
            .collect()
    });
    let mut heads: Vec<Head> = raw.into_iter().map(|(label, rect, clip, open, enabled)| Head { key: section_dock::key_of(&label), label, rect, clip, open, enabled, field: false }).collect();
    heads.sort_by(|a, b| (a.rect.left() as i64, a.rect.top() as i64).cmp(&(b.rect.left() as i64, b.rect.top() as i64)));
    // floating fields: their header reports nothing to the accessibility tree; found by the rect drawn this frame at
    // the field's place
    let fields = section_dock::field_rects();
    for t in active_trays(app) {
        for f in section_dock::layout(t).floating {
            let Some(p) = section_dock::field_place(t, &f.section) else { continue };
            if let Some(r) = fields.iter().find(|r| (r.min - p).length() < 4.0) {
                let head = Rect::from_min_size(r.min, egui::vec2(r.width(), section_dock::FLOAT_HEAD_H));
                heads.push(Head { key: f.section.clone(), label: format!("[field] {}", f.section), rect: head, clip: head, open: r.height() > section_dock::FLOAT_HEAD_H + 1.0, enabled: true, field: true });
            }
        }
    }
    let grip_keys: [&'static str; 2] = ["left", "right"];
    let grips: Vec<(&'static str, Rect)> = grip_keys
        .iter()
        .filter_map(|k| {
            let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::new(("panel-grip", *k)));
            let r = ctx.viewport(|vp| vp.this_pass.widgets.get_layer(layer).map(|w| w.rect).fold(Rect::NOTHING, |a, b| a.union(b)));
            r.is_positive().then_some((*k, r))
        })
        .collect();
    let trays = active_trays(app)
        .into_iter()
        .map(|t| TrayObs { name: t.to_string(), code: crate::sections::geometry::code_order(t), shown: crate::sections::geometry::shown_order(t), floating: section_dock::layout(t).floating.iter().map(|f| f.section.clone()).collect() })
        .collect();
    let mut zones = Vec::new();
    for side in [Side::Left, Side::Right] {
        for i in 0..panel_zones::MAX_ZONES {
            if let Some(f) = panel_zones::frame(side, i) {
                zones.push((side, i, f.surface));
            }
        }
    }
    // the left panel's home (library sources, film list) is no tray: its own collapsible groups ("Sammlungen" …) are
    // left out, the fach DRUCKEN (fixed parts) included
    if app.print_room.open || app.darkroom_active() || app.placement.view(app.placement_view()).left_tool().is_none() {
        if let Some(home) = zones.iter().find(|z| z.0 == Side::Left && z.1 == 0).map(|z| z.2) {
            heads.retain(|h| !home.contains(h.rect.center()));
        }
    }
    let zone_items = panel_zones::current().map(|a| [Side::Left, Side::Right].iter().flat_map(|s| a.side(*s).zones.iter().flat_map(|z| z.items.clone()).collect::<Vec<_>>()).collect()).unwrap_or_default();
    let photo = app.current.as_ref().map(|c| c.index);
    Obs {
        t: ctx.input(|i| i.time),
        scrolling: ctx.input(|i| i.is_scrolling()),
        heads,
        trays,
        screen: ctx.content_rect(),
        view: view_name(app),
        tool: tool_name(app),
        photo,
        kind: photo.map(|i| photo_kind(app, i)).unwrap_or_default(),
        mono: photo.and_then(|i| app.entries.get(i)).is_some_and(|e| e.settings.monochrome),
        // Print shows its own pages (the photo of Develop is not loaded there)
        loading: !app.print_room.open && (app.loading.is_some() || app.current.as_ref().is_some_and(|c| c.texture.is_none())),
        photos: app.entries.len(),
        drag: crate::sections::interact::running(),
        zones,
        grips,
        zone_items,
        placeholders: panel_zones::placeholders(),
        placement: app.placement.to_json(),
        left_is_tray: !app.darkroom_active() && app.placement.view(app.placement_view()).left_tool().is_some(),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// actions

#[derive(Clone, Copy, Debug, PartialEq)]
enum ClickKind {
    Plain,
    Cmd,
    Alt,
    Double,
}

/// Where a drag goes (resolved every frame from what is on screen).
#[derive(Clone, Debug)]
enum Target {
    /// onto the header of `key` at this fraction of its height (0 = top edge)
    Head(String, f32),
    /// below the last docked header of the tray, `f` of the way to the bottom of the panel
    Below(String, f32),
    /// the drop field "Neuer Bereich" of a side (bottom of its panel as it was when the drag started)
    NewZone(Side),
    /// zone `index` of a side at this fraction of its height
    Zone(Side, usize, f32),
    /// over the photo at these fractions of the area between the panels
    Photo(f32, f32),
    /// the middle of the right panel
    RightHome(f32),
}

#[derive(Clone, Debug)]
enum Action {
    Click(String, ClickKind),
    Drag { key: String, to: Target, esc: bool },
    Scroll { right: bool, f: f32, dy: f32 },
    Reach(String),
    Solo(bool),
    Photo(usize),
    Mono,
    Width(&'static str, f32),
    Tool(ToolSel),
    ToolDrag,
    Restart,
    /// fixed plan: open and close every section of the shown trays
    OpenEach,
    /// fixed plan: a photo of this kind (and colour / black & white)
    PhotoKind(String, bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ToolSel {
    Edit,
    Masks,
    Info,
    Look,
    Darkroom(crate::darkroom_panel::RightTab),
    Print,
}

impl std::fmt::Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// One frame's worth of input, or a wait.
enum Op {
    /// the pointer to `at` (no button)
    Hover(PointTo),
    Press(PointTo, Modifiers),
    Release(Modifiers),
    /// modifier keys held from now on
    Mods(Modifiers),
    /// wait until the header of `key` stands still for a few frames (a scroll glides; a click on where it was a frame
    /// ago would miss it)
    Steady { key: String, last: Rect, same: u32, left: u32 },
    /// one step of a drag towards the target: step i of n from `from`
    DragMove { to: Target, i: u32, n: u32 },
    Key(egui::Key, Modifiers),
    Wheel(Pos2, f32),
    Frames(u32),
    /// scroll the header of `key` into view (one wheel step per frame, at most `left` more)
    ReachStep { key: String, left: u32, dir: f32 },
    /// a call into the app (switching tool, photo …)
    Call(&'static str, Box<dyn FnOnce(&mut App)>),
    /// remember the state of `key` now (for the check of a click)
    Note(String),
    /// resolve the start of a drag: the bottom of the panels as they are now (the drop fields open later)
    DragBegin,
}

#[derive(Clone, Debug)]
enum PointTo {
    Head(String),
    At(Pos2),
}

/// What a step expects once it is still.
#[derive(Clone, Debug)]
enum Expect {
    None,
    /// the header of `key` was open/closed: a click turns it
    Toggled { key: String, was: bool },
    /// unchanged (a double click opens and closes again)
    Same { key: String, was: bool },
    /// ⌘-click: every docked section of the tray as `key` is now
    AllAs { key: String, tray: String, was: bool },
    /// after the restart: what was shown before it
    Restored(Box<Snapshot>),
    /// the tray of `key` reached it into view
    Reached(String),
    ToolMoved { key: String, side: Side },
}

// ---------------------------------------------------------------------------------------------------------------
// snapshot for the restart

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Snapshot {
    step: u32,
    rng: u64,
    plan_pos: usize,
    photo: Option<usize>,
    view: String,
    tool: String,
    mono: bool,
    solo: bool,
    /// tray → docked order
    shown: Vec<(String, Vec<String>)>,
    /// tray → floating sections
    floating: Vec<(String, Vec<String>)>,
    /// open state of the headers of the shown trays
    open: Vec<(String, bool)>,
    zones: Vec<String>,
    #[serde(default)]
    placement: serde_json::Value,
    findings: u32,
}

fn snapshot(st: &State, o: &Obs) -> Snapshot {
    let keys: HashSet<String> = o.trays.iter().flat_map(|t| t.code.iter().cloned()).collect();
    let mut open: Vec<(String, bool)> = o.heads.iter().filter(|h| keys.contains(&h.key)).map(|h| (h.key.clone(), h.open)).collect();
    open.sort();
    Snapshot {
        step: st.step,
        rng: st.rng.0,
        plan_pos: st.plan_pos,
        photo: o.photo,
        view: o.view.clone(),
        tool: o.tool.clone(),
        mono: o.mono,
        solo: crate::section_solo::on(),
        shown: o.trays.iter().map(|t| (t.name.clone(), t.shown.clone())).collect(),
        floating: o.trays.iter().map(|t| (t.name.clone(), t.floating.clone())).collect(),
        open,
        zones: o.zone_items.clone(),
        placement: o.placement.clone(),
        findings: st.findings,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// state

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
    fn f(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> Option<&'a T> {
        (!v.is_empty()).then(|| &v[self.below(v.len())])
    }
}

#[derive(Default, PartialEq)]
enum Phase {
    /// waiting for the first photo
    #[default]
    Start,
    Ops,
    Settle,
    Done,
}

struct State {
    rng: Rng,
    step: u32,
    phase: Phase,
    ops: VecDeque<Op>,
    action: Option<Action>,
    expect: Expect,
    /// settling: since when, last signature, how many frames it stayed
    settle_t0: f64,
    sig: u64,
    still: u32,
    obs: Option<Obs>,
    last_obs_t: Option<sysdirs::clock::Instant>,
    pointer: Pos2,
    /// a drag: where it started, the bottoms of the panels then
    drag_from: Pos2,
    drag_bottoms: HashMap<Side, f32>,
    noted: HashMap<String, bool>,
    findings: u32,
    /// distinct findings (kind + subject) already reported, and how often each came again
    seen: HashMap<String, u32>,
    plan: Vec<Action>,
    /// top-level position in the plan (stored for a restart)
    plan_pos: usize,
    /// actions an `OpenEach` of the plan expanded to, still to run
    pending: VecDeque<Action>,
    /// per context (tray, kind, black & white): the sections the tray drew the first time
    lists: HashMap<String, Vec<String>>,
    resumed: Option<Snapshot>,
    shot_this_step: bool,
    started: sysdirs::clock::Instant,
}

thread_local!(static ST: RefCell<Option<State>> = const { RefCell::new(None) });

fn log_line(line: &str) {
    eprintln!("section-fuzz {line}");
    if let Some(c) = config() {
        if let Ok(mut f) = sysdirs::vfs::OpenOptions::new().create(true).append(true).open(c.out.join(format!("steps-{}.log", tag(c)))) {
            let _ = writeln!(f, "{line}");
        }
    }
}

fn tag(c: &Config) -> String {
    if c.plan { "plan".into() } else { format!("seed{}", c.seed) }
}

fn new_state(c: &Config) -> State {
    let mut st = State {
        rng: Rng(c.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        step: 0,
        phase: Phase::Start,
        ops: VecDeque::new(),
        action: None,
        expect: Expect::None,
        settle_t0: 0.0,
        sig: 0,
        still: 0,
        obs: None,
        last_obs_t: None,
        pointer: Pos2::ZERO,
        drag_from: Pos2::ZERO,
        drag_bottoms: HashMap::new(),
        noted: HashMap::new(),
        findings: 0,
        seen: HashMap::new(),
        plan: if c.plan { fixed_plan() } else { Vec::new() },
        plan_pos: 0,
        pending: VecDeque::new(),
        lists: HashMap::new(),
        resumed: None,
        shot_this_step: false,
        started: sysdirs::clock::Instant::now(),
    };
    // a restart: go on where the run before it stopped
    let resume = c.out.join(format!("resume-{}.json", tag(c)));
    if let Some(s) = sysdirs::vfs::read(&resume).ok().and_then(|b| serde_json::from_slice::<Snapshot>(&b).ok()) {
        let _ = sysdirs::vfs::rename(&resume, c.out.join(format!("resume-{}.used.json", tag(c))));
        st.step = s.step;
        st.rng = Rng(s.rng);
        st.plan_pos = s.plan_pos;
        st.findings = s.findings;
        log_line(&format!("resumed after the restart at step {}", s.step));
        st.resumed = Some(s);
    } else {
        log_line(&format!("start {} steps={} (seed {})", tag(c), c.steps, c.seed));
    }
    st
}

// ---------------------------------------------------------------------------------------------------------------
// hooks

/// Every pass of the event loop (also while the window is hidden): a sign of life for the script.
pub fn beat(ctx: &egui::Context) {
    if !on() {
        return;
    }
    static LAST: std::sync::Mutex<Option<sysdirs::clock::Instant>> = std::sync::Mutex::new(None);
    let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if l.is_none_or(|t| t.elapsed().as_secs_f64() > 0.5) {
        *l = Some(sysdirs::clock::Instant::now());
        let hidden = ctx.input(|i| i.viewport().visible() == Some(false));
        eprintln!("section-fuzz beat loop hidden={}", hidden as u8);
    }
}

/// End of the frame (`App::ui`): what is on screen now.
pub fn observe(app: &App, ctx: &egui::Context) {
    let Some(_c) = config() else { return };
    ctx.enable_accesskit();
    let o = read_obs(app, ctx);
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.get_or_insert_with(|| new_state(_c));
        let now = sysdirs::clock::Instant::now();
        if let Some(prev) = st.last_obs_t {
            let gap = now.duration_since(prev).as_secs_f64();
            let hidden = ctx.input(|i| i.viewport().visible() == Some(false));
            if gap > FRAME_GAP_S && !hidden && st.phase != Phase::Start {
                let what = st.action.as_ref().map(|a| a.to_string()).unwrap_or_default();
                finding(st, None, "frame-gap", &format!("no frame for {gap:.1} s (step {}: {what})", st.step));
            }
        }
        st.last_obs_t = Some(now);
        {
            static BEAT: std::sync::Mutex<Option<sysdirs::clock::Instant>> = std::sync::Mutex::new(None);
            let mut b = BEAT.lock().unwrap_or_else(|e| e.into_inner());
            if b.is_none_or(|t| t.elapsed().as_secs_f64() > 0.5) {
                *b = Some(now);
                eprintln!("section-fuzz beat frame step={}", st.step);
            }
        }
        st.obs = Some(o);
    });
    if ST.with(|s| s.borrow().as_ref().is_some_and(|st| st.phase != Phase::Done)) {
        ctx.request_repaint();
    }
}

/// Start of the frame (`raw_input_hook`): the next input events of the running step, or the next step.
pub fn input(app: &mut App, ctx: &egui::Context, raw: &mut egui::RawInput) {
    let Some(c) = config() else { return };
    raw.focused = true;
    let mut calls: Vec<(&'static str, Box<dyn FnOnce(&mut App)>)> = Vec::new();
    let mut shot: Option<String> = None;
    let mut close = false;
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let Some(st) = s.as_mut() else { return };
        let Some(o) = st.obs.clone() else { return };
        match st.phase {
            Phase::Start => {
                if o.photo.is_some() && !o.loading && o.t > 3.0 {
                    if let Some(snap) = st.resumed.clone() {
                        // back after a restart: the photo, view and tool of before, then compare
                        restore_ops(st, &snap);
                        st.expect = Expect::Restored(Box::new(snap));
                        st.action = Some(Action::Restart);
                        st.phase = Phase::Ops;
                    } else {
                        st.phase = Phase::Settle;
                        st.action = None;
                        st.settle_t0 = o.t;
                    }
                }
            }
            Phase::Ops => {
                // one frame's input at a time; ops that send nothing (notes, a header already in view) let the next
                // one run in the same frame
                while let Some(op) = st.ops.pop_front() {
                    let before = raw.events.len();
                    if let Some(call) = run_op(st, &o, op, raw) {
                        calls.push(call);
                        break;
                    }
                    if raw.events.len() > before {
                        break;
                    }
                }
                if st.ops.is_empty() {
                    st.phase = Phase::Settle;
                    st.settle_t0 = o.t;
                    st.still = 0;
                }
            }
            Phase::Settle => {
                let sig = o.signature();
                st.still = if sig == st.sig { st.still + 1 } else { 0 };
                st.sig = sig;
                let waited = o.t - st.settle_t0;
                let limit = if o.loading { LOAD_MAX_S } else { SETTLE_MAX_S };
                let still = st.still >= STILL_FRAMES && waited >= 0.3 && !o.loading && !o.drag;
                if still || waited > limit {
                    if !still {
                        let what = st.action.as_ref().map(|a| a.to_string()).unwrap_or_default();
                        let kind = if o.loading { "photo-load" } else if o.drag { "drag-stuck" } else { "restless" };
                        finding(st, Some(&o), kind, &format!("the layout did not come to rest within {waited:.1} s after {what}"));
                    }
                    let shots_from = c.upto.map(|u| u.saturating_sub(c.shots));
                    if st.action.is_some() {
                        check(st, &o);
                        if shots_from.is_some_and(|f| st.step > f) && c.shots > 0 && !st.shot_this_step {
                            shot = Some(c.out.join(format!("{}-step{:04}.png", tag(c), st.step)).display().to_string());
                        }
                    }
                    if st.shot_this_step {
                        shot = Some(c.out.join(format!("{}-step{:04}-finding.png", tag(c), st.step)).display().to_string());
                    }
                    st.shot_this_step = false;
                    // next step
                    if c.upto.is_some_and(|u| st.step >= u) || (!c.plan && st.step >= c.steps) || (c.plan && st.plan_pos >= st.plan.len() && st.pending.is_empty()) {
                        log_line(&format!("done steps={} findings={}", st.step, st.findings));
                        st.phase = Phase::Done;
                        close = !(c.hold || c.upto.is_some());
                        return;
                    }
                    st.step += 1;
                    let a = next_action(st, &o, c);
                    log_line(&format!("step {} [{} {} {} photo={:?} {}{}] {a}", st.step, o.view, o.tool, o.kind, o.photo, if o.mono { "bw" } else { "color" }, if crate::section_solo::on() { " solo" } else { "" }));
                    if matches!(a, Action::Restart) {
                        let snap = snapshot(st, &o);
                        let path = c.out.join(format!("resume-{}.json", tag(c)));
                        if let Ok(b) = serde_json::to_vec_pretty(&snap) {
                            let _ = sysdirs::vfs::write(&path, b);
                        }
                        log_line("restart");
                        st.phase = Phase::Done;
                        close = true;
                        return;
                    }
                    plan_ops(st, &o, &a);
                    st.action = Some(a);
                    st.phase = Phase::Ops;
                }
            }
            Phase::Done => {}
        }
    });
    for (what, call) in calls {
        engine::log(&format!("section fuzz: {what}"));
        call(app);
    }
    if let Some(p) = shot {
        crate::test_image::add(ctx, p);
    }
    if close {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

fn restore_ops(st: &mut State, s: &Snapshot) {
    let photo = s.photo;
    let mono = s.mono;
    st.ops.push_back(Op::Call("restore photo", Box::new(move |app: &mut App| {
        if let Some(i) = photo.filter(|i| app.current.as_ref().is_none_or(|c| c.index != *i) && *i < app.entries.len()) {
            app.select(i, false);
        }
    })));
    st.ops.push_back(Op::Frames(30));
    st.ops.push_back(Op::Call("restore colour", Box::new(move |app: &mut App| {
        if let Some(i) = app.current.as_ref().map(|c| c.index) {
            app.entries[i].settings.monochrome = mono;
        }
    })));
    let tool = match s.tool.as_str() {
        "edit" => Some(ToolSel::Edit),
        "masks" => Some(ToolSel::Masks),
        "info" => Some(ToolSel::Info),
        "filmlook" => Some(ToolSel::Look),
        "darkroom-paper" => Some(ToolSel::Darkroom(crate::darkroom_panel::RightTab::Paper)),
        "darkroom-dodge" => Some(ToolSel::Darkroom(crate::darkroom_panel::RightTab::Dodge)),
        "darkroom-recipes" => Some(ToolSel::Darkroom(crate::darkroom_panel::RightTab::Recipes)),
        _ => None,
    };
    let tool = if s.view == "print" { Some(ToolSel::Print) } else { tool };
    if let Some(t) = tool {
        st.ops.push_back(Op::Call("restore tool", tool_call(t)));
    }
    let solo = s.solo;
    st.ops.push_back(Op::Call("restore solo", Box::new(move |_| crate::section_solo::set(solo))));
    st.ops.push_back(Op::Frames(20));
}

// ---------------------------------------------------------------------------------------------------------------
// choosing the next step

fn fixed_plan() -> Vec<Action> {
    use crate::darkroom_panel::RightTab as Dk;
    let tools = [ToolSel::Edit, ToolSel::Masks, ToolSel::Info, ToolSel::Darkroom(Dk::Paper), ToolSel::Darkroom(Dk::Dodge), ToolSel::Darkroom(Dk::Recipes), ToolSel::Print];
    let mut p = Vec::new();
    for kind in ["sigma", "raw"] {
        for mono in [false, true] {
            p.push(Action::PhotoKind(kind.into(), mono));
            for t in tools {
                p.push(Action::Tool(t));
                p.push(Action::OpenEach);
            }
        }
    }
    // the user flow of 1.8.0-test.6/7: Noise and the tone equalizer to the left, back to the right, Noise to the very bottom
    p.push(Action::PhotoKind("sigma".into(), false));
    p.push(Action::Tool(ToolSel::Edit));
    p.push(Action::Drag { key: "@noise".into(), to: Target::NewZone(Side::Left), esc: false });
    p.push(Action::Drag { key: "tone_equalizer".into(), to: Target::Zone(Side::Left, 1, 0.95), esc: false });
    p.push(Action::PhotoKind("raw".into(), false));
    p.push(Action::PhotoKind("sigma".into(), true));
    p.push(Action::Drag { key: "@noise".into(), to: Target::RightHome(0.5), esc: false });
    p.push(Action::Drag { key: "tone_equalizer".into(), to: Target::RightHome(0.3), esc: false });
    p.push(Action::Drag { key: "@noise".into(), to: Target::Below("edit".into(), 0.6), esc: false });
    p.push(Action::OpenEach);
    p.push(Action::PhotoKind("raw".into(), true));
    p.push(Action::OpenEach);
    p.push(Action::ToolDrag);
    p.push(Action::Restart);
    p.push(Action::OpenEach);
    p
}

fn next_action(st: &mut State, o: &Obs, c: &Config) -> Action {
    if c.plan {
        let a = match st.pending.pop_front() {
            Some(a) => a,
            None => {
                st.plan_pos += 1;
                st.plan.get(st.plan_pos - 1).cloned().unwrap_or(Action::Solo(false))
            }
        };
        // "@noise": the noise section of the photo shown (Sigma and other RAWs call it differently)
        if let Action::Drag { key, to, esc } = &a {
            if key == "@noise" {
                let k = o.trays.iter().flat_map(|t| t.code.iter()).find(|k| k.contains("noise") || k.contains("rauschen")).cloned().unwrap_or_else(|| "noise".into());
                return Action::Drag { key: k, to: to.clone(), esc: *esc };
            }
        }
        if let (Action::Restart, false) = (&a, c.restart) {
            return Action::Solo(false);
        }
        return a;
    }
    let tray = o.trays.first().cloned().unwrap_or_default();
    let known = o.known();
    let heads: Vec<Head> = o.heads.iter().filter(|h| known.contains(&h.key) && h.enabled).cloned().collect();
    let docked: Vec<String> = o.trays.iter().flat_map(|t| t.shown.iter().cloned()).collect();
    let floating: Vec<String> = o.trays.iter().flat_map(|t| t.floating.iter().cloned()).collect();
    let in_zones: Vec<String> = o.zone_items.iter().filter_map(|i| i.split_once('/').map(|(_, k)| k.to_string())).filter(|k| o.head(k).is_some()).collect();
    let r = &mut st.rng;
    let any_head = |r: &mut Rng| r.pick(&heads).map(|h| h.key.clone());
    let roll = r.below(100);
    if heads.is_empty() || roll >= 90 {
        // the context: tool, photo, colour, width, solo, restart
        let k = r.below(100);
        return if k < 12 && !crate::sections::interact::tool_rails_for_test().is_empty() {
            Action::ToolDrag
        } else if k < 40 {
            use crate::darkroom_panel::RightTab as Dk;
            let t = [ToolSel::Edit, ToolSel::Edit, ToolSel::Edit, ToolSel::Masks, ToolSel::Info, ToolSel::Look, ToolSel::Darkroom(Dk::Paper), ToolSel::Darkroom(Dk::Dodge), ToolSel::Darkroom(Dk::Recipes), ToolSel::Print];
            Action::Tool(*r.pick(&t).unwrap())
        } else if k < 60 && o.photos > 1 {
            Action::Photo(r.below(o.photos))
        } else if k < 72 {
            Action::Mono
        } else if k < 85 && !o.grips.is_empty() {
            let g = r.pick(&o.grips).unwrap().0;
            Action::Width(g, (r.f() - 0.5) * 300.0)
        } else if k < 93 || !c.restart {
            Action::Solo(!crate::section_solo::on())
        } else {
            Action::Restart
        };
    }
    let Some(key) = any_head(r) else { return Action::Solo(false) };
    match roll {
        0..=21 => Action::Click(key, ClickKind::Plain),
        22..=25 => Action::Click(key, ClickKind::Cmd),
        26..=29 => Action::Click(key, ClickKind::Alt),
        30..=33 => Action::Click(key, ClickKind::Double),
        34..=53 => {
            // within the tray
            let k = r.below(10);
            let to = if k < 7 && !docked.is_empty() {
                let other = r.pick(&docked).unwrap().clone();
                let f = [0.1, 0.5, 0.9][r.below(3)];
                Target::Head(other, f)
            } else {
                Target::Below(tray.name.clone(), r.f())
            };
            Action::Drag { key, to, esc: r.below(12) == 0 }
        }
        54..=61 => {
            let to = if o.zones.iter().any(|z| z.0 == Side::Left && z.1 == 1) && r.below(2) == 0 { Target::Zone(Side::Left, 1, r.f()) } else { Target::NewZone(Side::Left) };
            Action::Drag { key, to, esc: r.below(10) == 0 }
        }
        62..=64 => Action::Drag { key, to: Target::NewZone(Side::Right), esc: false },
        65..=70 => Action::Drag { key, to: Target::Photo(r.f(), r.f()), esc: r.below(8) == 0 },
        71..=76 => {
            // a floating field or a section of a zone: back, or somewhere else
            let from: Vec<String> = floating.iter().chain(in_zones.iter()).cloned().collect();
            match r.pick(&from).cloned() {
                Some(k) => {
                    let to = match r.below(4) {
                        0 => Target::Photo(r.f(), r.f()),
                        1 if !docked.is_empty() => Target::Head(r.pick(&docked).unwrap().clone(), 0.5),
                        2 => Target::Zone(Side::Left, 1, r.f()),
                        _ => Target::RightHome(r.f()),
                    };
                    Action::Drag { key: k, to, esc: false }
                }
                None => Action::Click(key, ClickKind::Plain),
            }
        }
        77..=81 => Action::Scroll { right: r.below(4) != 0, f: r.f(), dy: (r.f() - 0.5) * 900.0 },
        82..=85 => {
            let mut hidden: Vec<String> = heads.iter().filter(|h| !h.visible()).map(|h| h.key.clone()).collect();
            hidden.extend(o.zone_items.iter().filter_map(|i| i.split_once('/')).filter(|(t, k)| o.tray(t).is_some_and(|t| t.code.iter().any(|c| c == k))).map(|(_, k)| k.to_string()).filter(|k| o.head(k).is_none()));
            Action::Reach(r.pick(&hidden).cloned().unwrap_or(key))
        }
        _ => Action::Drag { key, to: Target::Photo(r.f(), r.f()), esc: true },
    }
}

fn tool_call(t: ToolSel) -> Box<dyn FnOnce(&mut App)> {
    Box::new(move |app: &mut App| {
        if app.print_room.open && t != ToolSel::Print {
            app.close_print_room();
        }
        match t {
            ToolSel::Darkroom(tool) => {
                app.enter_darkroom();
                app.darkroom.tool = tool;
                app.darkroom.right_closed = false;
            }
            ToolSel::Print => {
                if !app.print_room.open {
                    app.darkroom.active = false;
                    app.open_print_room(None, None);
                }
            }
            _ => {
                app.darkroom.active = false;
                let w = match t {
                    ToolSel::Edit => ToolTab::Edit,
                    ToolSel::Masks => ToolTab::Masks,
                    ToolSel::Info => ToolTab::Info,
                    _ => ToolTab::FilmLook,
                };
                if w == ToolTab::FilmLook {
                    app.tool_open = Some(ToolTab::FilmLook);
                    app.profile_browser = true;
                } else {
                    app.profile_browser = false;
                }
                app.choose_tool(w);
            }
        }
    })
}

/// The input events (and waits) of an action.
fn plan_ops(st: &mut State, o: &Obs, a: &Action) {
    st.expect = Expect::None;
    let ops = &mut st.ops;
    let reach = |ops: &mut VecDeque<Op>, key: &str| {
        if o.head(key).is_none_or(|h| !h.visible()) {
            let dir = if o.head(key).is_some_and(|h| h.rect.center().y > o.screen.center().y) { -1.0 } else { 1.0 };
            ops.push_back(Op::ReachStep { key: key.to_string(), left: 60, dir });
            ops.push_back(Op::Frames(4));
        }
    };
    match a {
        Action::Click(key, kind) => {
            reach(ops, key);
            ops.push_back(Op::Note(key.clone()));
            let mods = match kind {
                ClickKind::Cmd => Modifiers { command: true, mac_cmd: cfg!(target_os = "macos"), ..Default::default() },
                ClickKind::Alt => Modifiers { alt: true, ..Default::default() },
                _ => Modifiers::NONE,
            };
            ops.push_back(Op::Steady { key: key.clone(), last: Rect::NOTHING, same: 0, left: 90 });
            // a floating field opens/closes with its caret (right end of its header), not with its title
            let field = o.head(key).filter(|h| h.field).map(|h| egui::pos2(h.rect.right() - 18.0, h.rect.center().y));
            let at = || field.map_or(PointTo::Head(key.clone()), PointTo::At);
            ops.push_back(Op::Hover(at()));
            ops.push_back(Op::Press(at(), mods));
            ops.push_back(Op::Release(mods));
            if *kind == ClickKind::Double {
                ops.push_back(Op::Press(at(), mods));
                ops.push_back(Op::Release(mods));
            }
            let was = o.head(key).is_some_and(|h| h.open);
            let tray = o.trays.iter().find(|t| t.shown.contains(key)).map(|t| t.name.clone());
            st.expect = match (kind, tray) {
                (ClickKind::Plain, _) if field.is_some() => Expect::Toggled { key: key.clone(), was },
                _ if field.is_some() => Expect::None,
                (ClickKind::Plain, _) => Expect::Toggled { key: key.clone(), was },
                (ClickKind::Double, _) => Expect::Same { key: key.clone(), was },
                (ClickKind::Cmd, Some(tray)) => Expect::AllAs { key: key.clone(), tray, was },
                _ => Expect::None,
            };
            ops.push_back(Op::Frames(2));
            // the pointer off the header (no hover tooltips in the check)
            ops.push_back(Op::Hover(PointTo::At(egui::pos2(o.screen.center().x, o.screen.top() + 4.0))));
        }
        Action::Drag { key, to, esc } => {
            reach(ops, key);
            ops.push_back(Op::Steady { key: key.clone(), last: Rect::NOTHING, same: 0, left: 90 });
            ops.push_back(Op::Hover(PointTo::Head(key.clone())));
            ops.push_back(Op::Press(PointTo::Head(key.clone()), Modifiers::NONE));
            ops.push_back(Op::DragBegin);
            let n = 16;
            for i in 1..=n {
                ops.push_back(Op::DragMove { to: to.clone(), i, n });
                if *esc && i == n / 2 {
                    ops.push_back(Op::Key(egui::Key::Escape, Modifiers::NONE));
                }
            }
            // held over the target a moment (the gap and the drop fields open)
            for _ in 0..8 {
                ops.push_back(Op::DragMove { to: to.clone(), i: n, n });
            }
            ops.push_back(Op::Release(Modifiers::NONE));
            ops.push_back(Op::Frames(3));
            ops.push_back(Op::Hover(PointTo::At(egui::pos2(o.screen.center().x, o.screen.top() + 4.0))));
        }
        Action::ToolDrag => {
            let rails = crate::sections::interact::tool_rails_for_test();
            let pair = rails.iter().find_map(|source| {
                let target = rails.iter().find(|r| r.side != source.side && r.rect.is_positive())?;
                let (key, rect) = source.tools.iter().find(|(key, _)| crate::ui_memory::tool_from_key(key).is_some_and(|t| crate::tool_table::get(t).allow_left))?;
                Some((key.clone(), rect.center(), target.rect.center(), target.side))
            });
            if let Some((key, from, to, side)) = pair {
                st.expect = Expect::ToolMoved { key, side };
                ops.push_back(Op::Hover(PointTo::At(from)));
                ops.push_back(Op::Press(PointTo::At(from), Modifiers::NONE));
                for i in 1..=16 { ops.push_back(Op::Hover(PointTo::At(from.lerp(to, i as f32 / 16.0)))); }
                ops.push_back(Op::Release(Modifiers::NONE));
                ops.push_back(Op::Frames(5));
            }
        }
        Action::Scroll { right, f, dy } => {
            let x = if *right { o.home(Side::Right).map(|r| r.center().x) } else { o.home(Side::Left).map(|r| r.center().x) };
            if let Some(x) = x {
                let y = o.screen.top() + 80.0 + f * (o.screen.height() - 160.0);
                for _ in 0..4 {
                    ops.push_back(Op::Wheel(egui::pos2(x, y), dy / 4.0));
                }
            }
        }
        Action::Reach(key) => {
            if o.head(key).is_none_or(|h| !h.visible()) {
                reach(ops, key);
                st.expect = Expect::Reached(key.clone());
            }
        }
        Action::Solo(on) => {
            let on = *on;
            ops.push_back(Op::Call("solo", Box::new(move |_| crate::section_solo::set(on))));
        }
        Action::Photo(i) => {
            let i = *i;
            ops.push_back(Op::Call("photo", Box::new(move |app: &mut App| {
                // the module Print has its own photo list: back to Develop first
                if app.print_room.open {
                    app.close_print_room();
                }
                if i < app.entries.len() {
                    app.select(i, false);
                }
            })));
            ops.push_back(Op::Frames(10));
        }
        Action::PhotoKind(kind, mono) => {
            let (kind, mono) = (kind.clone(), *mono);
            ops.push_back(Op::Call("photo kind", Box::new(move |app: &mut App| {
                if app.print_room.open {
                    app.close_print_room();
                }
                if let Some(i) = (0..app.entries.len()).find(|i| photo_kind(app, *i) == kind) {
                    if app.current.as_ref().is_none_or(|c| c.index != i) {
                        app.select(i, false);
                    }
                }
            })));
            ops.push_back(Op::Frames(30));
            ops.push_back(Op::Call("colour", Box::new(move |app: &mut App| {
                if let Some(i) = app.current.as_ref().map(|c| c.index) {
                    app.entries[i].settings.monochrome = mono;
                }
            })));
            ops.push_back(Op::Frames(10));
        }
        Action::Mono => {
            // the key V (Color ↔ black & white), like the user; in the darkroom and Print it does nothing
            ops.push_back(Op::Hover(PointTo::At(o.screen.center())));
            ops.push_back(Op::Key(egui::Key::V, Modifiers::NONE));
            ops.push_back(Op::Frames(10));
        }
        Action::Width(grip, dx) => {
            if let Some(r) = o.grips.iter().find(|g| g.0 == *grip).map(|g| g.1) {
                let from = r.center();
                let to = from + egui::vec2(*dx, 0.0);
                ops.push_back(Op::Hover(PointTo::At(from)));
                ops.push_back(Op::Press(PointTo::At(from), Modifiers::NONE));
                for i in 1..=10 {
                    ops.push_back(Op::Hover(PointTo::At(from.lerp(to, i as f32 / 10.0))));
                }
                ops.push_back(Op::Release(Modifiers::NONE));
                ops.push_back(Op::Frames(4));
            }
        }
        Action::Tool(t) => {
            ops.push_back(Op::Call("tool", tool_call(*t)));
            ops.push_back(Op::Frames(20));
        }
        Action::OpenEach => {
            // every section of the shown trays: click it (it opens or closes), check, click again (back)
            let keys: Vec<String> = o.trays.iter().flat_map(|t| t.code.iter().cloned()).collect();
            let mut plan: Vec<Action> = Vec::new();
            for k in keys {
                plan.push(Action::Click(k.clone(), ClickKind::Plain));
                plan.push(Action::Click(k, ClickKind::Plain));
            }
            st.pending.extend(plan);
        }
        Action::Restart => {}
    }
}

/// Run one op; a call into the app is handed back (run after the state is released).
fn run_op(st: &mut State, o: &Obs, op: Op, raw: &mut egui::RawInput) -> Option<(&'static str, Box<dyn FnOnce(&mut App)>)> {
    let point = |st: &State, p: &PointTo| match p {
        PointTo::Head(k) => o.head(k).filter(|h| h.visible()).map(Head::grab).unwrap_or(st.pointer),
        PointTo::At(p) => *p,
    };
    match op {
        Op::Hover(p) => {
            let p = point(st, &p);
            st.pointer = p;
            raw.events.push(Event::PointerMoved(p));
        }
        Op::Press(p, mods) => {
            if let PointTo::Head(k) = &p {
                if !o.head(k).is_some_and(|h| h.visible()) {
                    // the header is not on screen (gone, or out of view after scrolling): no click anywhere else
                    log_line(&format!("skipped: header {k} not on screen"));
                    st.ops.clear();
                    st.expect = Expect::None;
                    return None;
                }
            }
            if let PointTo::Head(k) = &p {
                if let Some(h) = o.head(k) {
                    log_line(&format!("  press {k} at ({:.0},{:.0}), header {:.0},{:.0}–{:.0},{:.0}", h.grab().x, h.grab().y, h.rect.left(), h.rect.top(), h.rect.right(), h.rect.bottom()));
                }
            }
            let p = point(st, &p);
            st.pointer = p;
            raw.events.push(Event::ModifiersChanged(mods));
            raw.events.push(Event::PointerMoved(p));
            raw.events.push(Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: mods });
        }
        Op::Release(mods) => {
            raw.events.push(Event::ModifiersChanged(mods));
            raw.events.push(Event::PointerButton { pos: st.pointer, button: egui::PointerButton::Primary, pressed: false, modifiers: mods });
            if mods != Modifiers::NONE {
                // the keys are let go in the next frame (the click is evaluated with them held)
                st.ops.push_front(Op::Mods(Modifiers::NONE));
            }
        }
        Op::DragBegin => {
            st.drag_from = st.pointer;
            st.drag_bottoms.clear();
            for side in [Side::Left, Side::Right] {
                let b = o.zones.iter().filter(|z| z.0 == side).map(|z| z.2.bottom()).fold(f32::NAN, f32::max);
                if b.is_finite() {
                    st.drag_bottoms.insert(side, b);
                }
            }
            st.ops.push_front(Op::Frames(1));
        }
        Op::DragMove { to, i, n } => {
            let target = resolve(st, o, &to).unwrap_or(st.pointer);
            let p = st.drag_from.lerp(target, i as f32 / n as f32);
            st.pointer = p;
            raw.events.push(Event::PointerMoved(p));
        }
        Op::Key(key, modifiers) => {
            raw.events.push(Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
            raw.events.push(Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers });
        }
        Op::Wheel(p, dy) => {
            st.pointer = p;
            raw.events.push(Event::PointerMoved(p));
            raw.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, dy), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Modifiers::NONE });
        }
        Op::Frames(n) => {
            if let Expect::Reached(key) = &st.expect {
                if let Some(h) = o.head(key) {
                    log_line(&format!("  wait {n}: {key} header y {:.1}–{:.1}, clip {:.1}–{:.1}, visible {}", h.rect.top(), h.rect.bottom(), h.clip.top(), h.clip.bottom(), h.visible()));
                }
            }
            if n > 1 {
                st.ops.push_front(Op::Frames(n - 1));
            }
            // an empty frame: nothing sent
            raw.events.push(Event::PointerMoved(st.pointer));
        }
        Op::ReachStep { key, left, dir } => {
            // egui smooths every wheel notch over several frames: the scroll areas go on moving after it was sent. A
            // notch per frame piled up a backlog of hundreds of points that carried a header just come into view out of
            // it again (seed 2, step 15: 18 notches sent, 1503 pt scrolled when it came into view, 289 pt more in the
            // next 3 frames). One notch at a time, judged once it has run out – as a hand on the wheel does.
            if o.scrolling {
                st.ops.push_front(Op::ReachStep { key, left, dir });
                raw.events.push(Event::PointerMoved(st.pointer));
                return None;
            }
            let Some(h) = o.head(&key) else {
                // a section of a further zone scrolled far out of it is not drawn at all: scroll that zone, first up,
                // then down, until its header comes
                let in_zone = o.zone_items.iter().any(|i| i.split_once('/').is_some_and(|(_, k)| *k == key));
                let Some(z) = o.zones.iter().find(|z| z.1 > 0).map(|z| z.2).filter(|_| in_zone) else { return None };
                if left == 0 {
                    finding(st, Some(o), "unreachable", &format!("section {key} of a zone does not come into view when the zone is scrolled"));
                    return None;
                }
                let p = z.center();
                st.pointer = p;
                raw.events.push(Event::PointerMoved(p));
                raw.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, if left > 30 { 120.0 } else { -120.0 }), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Modifiers::NONE });
                st.ops.push_front(Op::ReachStep { key, left: left - 1, dir });
                return None;
            };
            log_line(&format!("  reach {key}: header y {:.1}–{:.1}, clip {:.1}–{:.1}, visible {}, wheel left {left}", h.rect.top(), h.rect.bottom(), h.clip.top(), h.clip.bottom(), h.visible()));
            if h.visible() {
                return None;
            }
            if left == 0 {
                finding(st, Some(o), "unreachable", &format!("section {key} ({}) cannot be scrolled into view (at y {:.0}, window {:.0})", h.label, h.rect.top(), o.screen.height()));
                return None;
            }
            // the wheel over the zone the section is in: a further zone when it was moved there, else the home zone of
            // the side its header is on (by its x)
            let x = h.rect.center().x;
            let in_zone = o.zone_items.iter().any(|i| i.split_once('/').is_some_and(|(_, k)| k == key));
            let column: Vec<&(Side, usize, Rect)> = o.zones.iter().filter(|z| z.2.x_range().contains(x)).collect();
            let zone = column.iter().find(|z| (z.1 > 0) == in_zone).or(column.first()).map(|z| z.2);
            let p = zone.map_or(egui::pos2(x, o.screen.center().y), |r| r.center());
            st.pointer = p;
            raw.events.push(Event::PointerMoved(p));
            raw.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, if zone.is_some() { if h.rect.center().y < p.y { 120.0 } else { -120.0 } } else { dir * 120.0 }), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Modifiers::NONE });
            st.ops.push_front(Op::ReachStep { key, left: left - 1, dir });
        }
        Op::Mods(m) => raw.events.push(Event::ModifiersChanged(m)),
        Op::Steady { key, last, same, left } => {
            let now = o.head(&key).map_or(Rect::NOTHING, |h| h.rect);
            let same = if now == last { same + 1 } else { 0 };
            if same < 3 && left > 0 {
                st.ops.push_front(Op::Steady { key, last: now, same, left: left - 1 });
                raw.events.push(Event::PointerMoved(st.pointer));
            }
        }
        Op::Call(what, f) => return Some((what, f)),
        Op::Note(key) => {
            if let Some(h) = o.head(&key) {
                st.noted.insert(key, h.open);
            }
        }
    }
    None
}

fn resolve(st: &State, o: &Obs, t: &Target) -> Option<Pos2> {
    let right = o.home(Side::Right);
    let left = o.home(Side::Left);
    let between = || {
        let l = left.map_or(o.screen.left() + 60.0, |r| r.right());
        let r = right.map_or(o.screen.right() - 60.0, |r| r.left());
        (l, r)
    };
    match t {
        Target::Head(k, f) => o.head(k).filter(|h| h.visible()).map(|h| egui::pos2(h.rect.center().x, h.rect.top() + f * h.rect.height())),
        Target::Below(tray, f) => {
            let tr = o.tray(tray)?;
            let last = tr.shown.iter().filter_map(|k| o.head(k)).filter(|h| h.visible()).max_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))?;
            let bottom = right.map_or(o.screen.bottom(), |r| r.bottom());
            let y = last.rect.bottom() + f * (bottom - last.rect.bottom() - 4.0).max(0.0);
            Some(egui::pos2(last.rect.center().x, y.min(bottom - 4.0)))
        }
        Target::NewZone(side) => {
            let home = o.home(*side)?;
            let bottom = st.drag_bottoms.get(side).copied().unwrap_or(home.bottom());
            Some(egui::pos2(home.center().x, bottom - panel_zones::FIELD_H / 2.0))
        }
        Target::Zone(side, i, f) => o.zones.iter().find(|z| z.0 == *side && z.1 == *i).map(|z| egui::pos2(z.2.center().x, z.2.top() + 6.0 + f * (z.2.height() - 12.0))),
        Target::Photo(fx, fy) => {
            let (l, r) = between();
            let x = l + 40.0 + fx * (r - l - 80.0).max(0.0);
            let y = o.screen.top() + 80.0 + fy * (o.screen.height() - 200.0);
            Some(egui::pos2(x, y))
        }
        Target::RightHome(f) => right.map(|r| egui::pos2(r.center().x, r.top() + 20.0 + f * (r.height() - 40.0))),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// the checks

fn finding(st: &mut State, o: Option<&Obs>, kind: &str, text: &str) {
    let Some(c) = config() else { return };
    let subject = format!("{kind}|{text}");
    let n = st.seen.entry(subject).or_insert(0);
    *n += 1;
    if *n > 1 {
        // reported already (the same finding stays until the layout changes): only counted
        if *n == 2 || n.is_power_of_two() {
            log_line(&format!("again ({}×) {kind}: {text}", n));
        }
        return;
    }
    st.findings += 1;
    let ctx = o.map(|o| format!(" [{} {} {} photo={:?} {}]", o.view, o.tool, o.kind, o.photo, if o.mono { "bw" } else { "color" })).unwrap_or_default();
    let line = format!("FINDING {} step {} {kind}: {text}{ctx}", tag(c), st.step);
    log_line(&line);
    if let Ok(mut f) = sysdirs::vfs::OpenOptions::new().create(true).append(true).open(c.out.join("findings.txt")) {
        let _ = writeln!(f, "{line}");
    }
    st.shot_this_step = true;
}

/// The invariants (after every step, once the layout stands still).
fn check(st: &mut State, o: &Obs) {
    // 0. the model's invariants (one place per section, valid zones and fields, …: `sections::model`)
    if let Err(e) = crate::sections::runtime::invariants() {
        finding(st, Some(o), "model", &format!("invariant broken: {e}"));
    }
    for view in ["library", "develop"] {
        let left = o.placement[view]["leftTools"].as_array();
        let right = o.placement[view]["rightOrder"].as_array();
        if let (Some(left), Some(right)) = (left, right) {
            for tool in crate::tool_table::ALL {
                let key = crate::ui_memory::tool_key(tool);
                let l = left.iter().filter(|v| v.as_str() == Some(key)).count();
                let r = right.iter().filter(|v| v.as_str() == Some(key)).count();
                if l + r != 1 || (l > 0 && !crate::tool_table::get(tool).allow_left) {
                    finding(st, Some(o), "tool-placement", &format!("{view}: {key} has left={l}, right={r}"));
                }
            }
        }
    }
    let known = o.known();
    // 1. every section of a shown tray exactly once; no known section twice
    let mut count: HashMap<&str, Vec<&Head>> = HashMap::new();
    for h in &o.heads {
        // the library panel on the left (its own collapsible groups, e.g. "Sammlungen") is no tray
        let library = o.view != "print" && !o.left_is_tray && o.zones.iter().any(|z| z.0 == Side::Left && z.1 == 0 && z.2.contains(h.rect.center()));
        if known.contains(&h.key) && !library {
            count.entry(h.key.as_str()).or_default().push(h);
        }
    }
    for t in &o.trays {
        // what the tray drew is registered for it, in register order (`sections::registry`)
        if let Some(e) = crate::sections::registry::check_code_order(&t.name, &t.code) {
            finding(st, Some(o), "registry", &e);
        }
        for k in &t.code {
            // a section of a further zone scrolled out of it is not drawn (its zone scrolls; `Reach` checks that)
            let zoned = o.zone_items.contains(&format!("{}/{k}", t.name)) && o.zones.iter().any(|z| z.1 > 0);
            if !count.contains_key(k.as_str()) && !zoned {
                finding(st, Some(o), "missing", &format!("section {}/{k} is drawn by its tray but no header is on screen", t.name));
            }
        }
        // the list of sections per context stays the same
        let ctx_key = format!("{}|{}|{}", t.name, o.kind, o.mono);
        let mut sorted = t.code.clone();
        sorted.sort();
        match st.lists.get(&ctx_key) {
            Some(prev) if *prev != sorted => {
                let gone: Vec<&String> = prev.iter().filter(|k| !sorted.contains(k)).collect();
                let new: Vec<&String> = sorted.iter().filter(|k| !prev.contains(k)).collect();
                finding(st, Some(o), "list-changed", &format!("tray {} ({} {}) drew other sections than before: gone {gone:?}, new {new:?}", t.name, o.kind, if o.mono { "bw" } else { "color" }));
                st.lists.insert(ctx_key, sorted);
            }
            None => {
                st.lists.insert(ctx_key, sorted);
            }
            _ => {}
        }
    }
    for (k, hs) in &count {
        if hs.len() > 1 {
            let at: Vec<String> = hs.iter().map(|h| format!("({:.0},{:.0})", h.rect.left(), h.rect.top())).collect();
            finding(st, Some(o), "double", &format!("section {k} ({}) has {} headers on screen at {}", hs[0].label, hs.len(), at.join(" ")));
        }
    }
    // 2. order on screen == order of the model; model == settings.json
    for t in &o.trays {
        let mut drawn: Vec<&Head> = t.shown.iter().filter_map(|k| o.head(k)).collect();
        // the docked ones of the tray: in one column (the tray's x)
        if let Some(x) = drawn.first().map(|h| h.rect.left()) {
            drawn.retain(|h| (h.rect.left() - x).abs() < 30.0);
        }
        drawn.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()));
        let seen: Vec<String> = drawn.iter().map(|h| h.key.clone()).collect();
        let model: Vec<String> = t.shown.iter().filter(|k| seen.contains(k)).cloned().collect();
        if seen != model {
            finding(st, Some(o), "order", &format!("tray {}: order on screen {seen:?} differs from the model {model:?}", t.name));
        }
        // 3. no two headers of the tray on top of each other
        for w in drawn.windows(2) {
            if w[1].rect.top() < w[0].rect.bottom() - 1.0 {
                finding(st, Some(o), "overlap", &format!("tray {}: header {} (y {:.0}–{:.0}) lies on {} (y {:.0})", t.name, w[1].key, w[1].rect.top(), w[1].rect.bottom(), w[0].key, w[0].rect.top()));
            }
        }
        let stored = crate::sections::store::tray_to_value(&crate::sections::store::tray_from_stored(&t.name, &library::settings::value(crate::sections::store::LAYOUT_KEY)));
        let live = crate::sections::store::tray_to_value(&section_dock::layout(&t.name));
        if stored != live {
            finding(st, Some(o), "stored", &format!("tray {}: layout in settings.json {stored} differs from the one shown {live}", t.name));
        }
    }
    // 4. two neighbouring cards stand exactly one card gap apart: a closed section is its header card, so the next
    // header in the same column (its tray, a zone below its home zone) begins one gap below it (1.8.0-test.7: 14 pt
    // between the last card of the tray and a zone below)
    let gap = crate::sections::card::gap();
    let registered = |k: &str| crate::sections::registry::SECTIONS.iter().any(|d| d.key == k);
    // (key, header rect, open): the headers on screen, and the placeholder cards of further zones (a section the photo
    // does not have: a closed card without header widget; seen 1.8.0 S7 as a gap of 38 pt = placeholder + two gaps)
    // (key, header rect, open, fully visible). A card cut off or hidden by the end of a scrolled home zone, laid out
    // exactly one gap below, is the neighbour: else the card of the zone below seemed the neighbour of the last visible
    // one and the scroll position of the home zone a gap (S9, seed 2 steps 19/25/30/38/80/100: 8.5–37 pt). Otherwise
    // the nearest fully visible card below (a hidden card of a long home zone may lie anywhere under a zone).
    let mut cards: Vec<(String, Rect, bool, bool)> = o.heads.iter().filter(|h| !h.field && h.enabled && registered(&h.key)).map(|h| (h.key.clone(), h.rect, h.open, (h.clip.height() - h.rect.height()).abs() < 0.5)).collect();
    cards.extend(o.placeholders.iter().map(|(item, r)| (item.split_once('/').map_or(item.as_str(), |(_, k)| k).to_string(), *r, false, true)));
    for a in cards.iter().filter(|c| !c.2 && c.3) {
        let column = |b: &&(String, Rect, bool, bool)| (b.1.left() - a.1.left()).abs() < 3.0 && b.1.top() > a.1.top() + 0.5;
        if cards.iter().filter(column).any(|b| !b.3 && (b.1.top() - a.1.bottom() - gap).abs() <= 0.75) {
            continue;
        }
        // the next fully visible card below it in the same column
        let next = cards.iter().filter(column).filter(|b| b.3).min_by(|x, y| x.1.top().total_cmp(&y.1.top()));
        if let Some(b) = next {
            let d = b.1.top() - a.1.bottom();
            if (d - gap).abs() > 0.75 {
                finding(st, Some(o), "gap", &format!("cards {} and {} lie {d:.1} pt apart (gap {gap})", a.0, b.0));
            }
        }
    }
    if let Some(view) = panel_zones::view() {
        let stored = crate::sections::store::arrangement_to_value(&crate::sections::store::arrangement_from_value(view, &library::settings::value(crate::sections::store::ZONES_KEY)));
        let live = crate::sections::store::arrangement_to_value(&panel_zones::arrangement(view));
        if stored != live {
            finding(st, Some(o), "stored", &format!("zones of {view:?}: settings.json {stored} differs from the one shown {live}"));
        }
    }
    // 4. every header inside the window (sideways), a visible one also vertically
    for h in o.heads.iter().filter(|h| known.contains(&h.key)) {
        let r = h.rect;
        if !r.is_finite() || r.left() < o.screen.left() - 1.0 || r.right() > o.screen.right() + 1.0 || r.width() < 20.0 {
            finding(st, Some(o), "outside", &format!("header {} at {r:?} lies outside the window {:?}", h.key, o.screen));
        }
        if h.visible() && (h.clip.top() < o.screen.top() - 1.0 || h.clip.bottom() > o.screen.bottom() + 1.0) {
            finding(st, Some(o), "outside", &format!("header {} visible at {:?} outside the window", h.key, h.clip));
        }
    }
    // 5. what the step itself expects
    match std::mem::replace(&mut st.expect, Expect::None) {
        Expect::Toggled { key, was } => {
            let was = st.noted.remove(&key).unwrap_or(was);
            match o.head(&key) {
                Some(h) if h.open == was => finding(st, Some(o), "click", &format!("a click on the header of {key} did not {} it", if was { "close" } else { "open" })),
                Some(h) if h.open && crate::section_solo::on() => {
                    // solo: the other sections of its tray (docked) are closed
                    if let Some(t) = o.trays.iter().find(|t| t.shown.contains(&key)) {
                        let open: Vec<&String> = t.shown.iter().filter(|k| **k != key && o.head(k).is_some_and(|h| h.open)).collect();
                        if !open.is_empty() {
                            finding(st, Some(o), "solo", &format!("solo mode: {key} opened, but {open:?} of tray {} stay open", t.name));
                        }
                    }
                }
                None => finding(st, Some(o), "missing", &format!("section {key} gone after a click on its header")),
                _ => {}
            }
        }
        Expect::Same { key, was } => {
            if o.head(&key).is_some_and(|h| h.open != was) {
                finding(st, Some(o), "double-click", &format!("a double click on {key} left it {}", if was { "closed" } else { "open" }));
            }
        }
        Expect::AllAs { key, tray, was } => {
            if let Some(t) = o.tray(&tray) {
                let want = !was;
                let odd: Vec<&String> = t.shown.iter().filter(|k| o.head(k).is_some_and(|h| h.open != want)).collect();
                if !odd.is_empty() {
                    finding(st, Some(o), "cmd-click", &format!("⌘-click on {key} ({}) should {} all of tray {tray}, these are not: {odd:?}", if want { "open" } else { "close" }, if want { "open" } else { "close" }));
                }
            }
        }
        Expect::ToolMoved { key, side } => {
            let view = if o.view == "library" { "library" } else { "develop" };
            let on_left = o.placement[view]["leftTools"].as_array().is_some_and(|items| items.iter().any(|v| v.as_str() == Some(&key)));
            if on_left != (side == Side::Left) {
                finding(st, Some(o), "tool-drag", &format!("tool {key} did not move to {}", side.key()));
            }
        }
        Expect::Reached(key) => {
            if o.head(&key).is_some_and(|h| !h.visible()) {
                finding(st, Some(o), "unreachable", &format!("section {key} still out of view after scrolling"));
            }
        }
        Expect::Restored(snap) => {
            if !snap.placement.is_null() && o.placement != snap.placement {
                finding(st, Some(o), "restart", "tool placement changed after restart");
            }
            for (tray, shown) in &snap.shown {
                if let Some(t) = o.tray(tray) {
                    if t.shown != *shown {
                        finding(st, Some(o), "restart", &format!("tray {tray}: after the restart {:?}, before {shown:?}", t.shown));
                    }
                } else {
                    finding(st, Some(o), "restart", &format!("tray {tray} not shown after the restart ({} {})", o.view, o.tool));
                }
            }
            for (tray, fl) in &snap.floating {
                if let Some(t) = o.tray(tray) {
                    if t.floating != *fl {
                        finding(st, Some(o), "restart", &format!("tray {tray}: floating after the restart {:?}, before {fl:?}", t.floating));
                    }
                }
            }
            if o.zone_items != snap.zones && o.view == snap.view {
                finding(st, Some(o), "restart", &format!("zones after the restart {:?}, before {:?}", o.zone_items, snap.zones));
            }
            for (k, open) in &snap.open {
                if o.head(k).is_some_and(|h| h.open != *open) {
                    finding(st, Some(o), "restart", &format!("section {k} is {} after the restart, was {}", if *open { "closed" } else { "open" }, if *open { "open" } else { "closed" }));
                }
            }
        }
        Expect::None => {}
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    /// Scroll a tall list (a view 360 pt high, like a tray below its sticky header) with wheel notches until a row (30 pt
    /// high, 2000 pt down) comes into view, as the
    /// monkey test's reach step does; then 30 frames without input. `wait`: the next notch only once egui's smoothing
    /// of the last one has run out. Returns whether the row is in view at the end and how far it moved after it came
    /// into view.
    fn reach(wait: bool) -> (bool, f32) {
        let ctx = egui::Context::default();
        let mut t = 0.0;
        let row = egui::Rect::from_min_size(egui::pos2(0.0, 2000.0), egui::vec2(300.0, 30.0));
        let mut frame = |events: Vec<egui::Event>| -> (egui::Rect, egui::Rect, bool) {
            t += 1.0 / 60.0;
            let input = egui::RawInput { events, time: Some(t), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 360.0))), ..Default::default() };
            let mut seen = (egui::Rect::NOTHING, egui::Rect::NOTHING);
            let mut scrolling = false;
            let _ = ctx.run_ui(input, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let top = ui.min_rect().top();
                    ui.allocate_space(egui::vec2(300.0, 4000.0));
                    seen = (row.translate(egui::vec2(0.0, top)), ui.clip_rect());
                });
                scrolling = ui.input(|i| i.is_scrolling());
            });
            (seen.0, seen.1, scrolling)
        };
        let visible = |r: egui::Rect, clip: egui::Rect| r.intersect(clip).height() >= 0.8 * r.height();
        let p = egui::pos2(160.0, 180.0);
        let mut state = frame(vec![egui::Event::PointerMoved(p)]);
        let mut came = None;
        for _ in 0..600 {
            if visible(state.0, state.1) {
                came = Some(state.0.top());
                break;
            }
            let notch = !(wait && state.2);
            let mut ev = vec![egui::Event::PointerMoved(p)];
            if notch {
                ev.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -120.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE });
            }
            state = frame(ev);
        }
        let came = came.expect("the row comes into view");
        for _ in 0..30 {
            state = frame(vec![egui::Event::PointerMoved(p)]);
        }
        (visible(state.0, state.1), (state.0.top() - came).abs())
    }

    /// The finding "unreachable" of seed 2 (Fuji, color_casts/sharpening) was the reach step's own doing: a notch every
    /// frame piles up egui's smoothing, and the backlog carries the header out of view again after it came. One notch
    /// at a time (waiting for `is_scrolling` to end) stops within that notch.
    #[test]
    fn a_reach_step_waits_for_the_smoothing_of_its_notch() {
        let (kept, moved) = reach(false);
        assert!(!kept && moved > 200.0, "a notch per frame overshoots (the old reach step): kept {kept}, moved on {moved:.0} pt");
        let (kept, moved) = reach(true);
        // at most the rest of the one notch running when it came
        assert!(kept && moved < 120.0, "one notch at a time stays: kept {kept}, moved on {moved:.0} pt");
    }
}
