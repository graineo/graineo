//! Test aid of the snapshots (only with `GRAINEO_DATA_DIR`):
//! `GRAINEO_SNAPSHOT_TEST="make=<Name>@<s>;hover=<n>@<s>;apply=<n>@<s>;rename=<n>:<Name>@<s>;edit=<n>@<s>;menu=<n>@<s>;
//! compare=<n>@<s>;replace=<n>@<s>;delete=<n>@<s>;undo@<s>;exposure=<v>@<s>;mono=<0|1>@<s>"` – each event once, the
//! given seconds after the card was first drawn; `n` is the row (0 = top). stderr `snapshot test: …` with the list
//! (name, ● = equal to the current state).

use crate::App;

#[derive(Default)]
pub(crate) struct State {
    parsed: bool,
    events: Vec<Event>,
    first: Option<f64>,
    /// the row the card shows as hovered
    pub(crate) hover: Option<usize>,
    /// the row whose context menu the card opens once
    pub(crate) menu: Option<usize>,
}

struct Event {
    at: f64,
    what: What,
    done: bool,
}

#[derive(Clone)]
enum What {
    Make(String),
    Hover(usize),
    Apply(usize),
    Rename(usize, String),
    Edit(usize),
    Menu(usize),
    Compare(usize),
    Replace(usize),
    Delete(usize),
    Select(usize),
    Undo,
    Exposure(f64),
    Mono(bool),
}

fn parse(spec: &str) -> Vec<Event> {
    let mut v = Vec::new();
    for part in spec.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (body, at) = part.rsplit_once('@').unwrap_or((part, "0"));
        let at = at.parse::<f64>().unwrap_or(0.0);
        let (key, value) = body.split_once('=').unwrap_or((body, ""));
        let n = || value.split(':').next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
        let what = match key {
            "make" => What::Make(value.to_string()),
            "hover" => What::Hover(n()),
            "apply" => What::Apply(n()),
            "rename" => What::Rename(n(), value.split_once(':').map(|(_, t)| t.to_string()).unwrap_or_default()),
            "edit" => What::Edit(n()),
            "menu" => What::Menu(n()),
            "compare" => What::Compare(n()),
            "replace" => What::Replace(n()),
            "delete" => What::Delete(n()),
            "select" => What::Select(n()),
            "undo" => What::Undo,
            "exposure" => What::Exposure(value.parse().unwrap_or(0.0)),
            "mono" => What::Mono(value == "1"),
            _ => continue,
        };
        v.push(Event { at, what, done: false });
    }
    v
}

impl App {
    /// Run the due events (every frame, cheap without the variable).
    pub(crate) fn snapshot_test_hook(&mut self) {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return;
        }
        if !self.snapshots.test.parsed {
            self.snapshots.test.parsed = true;
            self.snapshots.test.events = engine::env::var("GRAINEO_SNAPSHOT_TEST").map(|s| parse(&s)).unwrap_or_default();
        }
        if self.snapshots.test.events.is_empty() || self.snapshots.card_frame == 0 {
            return;
        }
        let now = self.egui_ctx.input(|i| i.time);
        let first = *self.snapshots.test.first.get_or_insert(now);
        self.egui_ctx.request_repaint_after(std::time::Duration::from_millis(200));
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        for i in 0..self.snapshots.test.events.len() {
            let ev = &self.snapshots.test.events[i];
            if ev.done || now - first < ev.at {
                continue;
            }
            self.snapshots.test.events[i].done = true;
            let id_of = |app: &App, n: usize| app.snapshots.list().get(n).map(|s| s.id);
            let what = self.snapshots.test.events[i].what.clone();
            let label = match what {
                What::Make(name) => {
                    let state = self.entries[index].settings.clone();
                    self.snapshot_create_from(state, Some(name.clone()));
                    self.snapshots.editing = None;
                    format!("make {name}")
                }
                What::Hover(n) => {
                    self.snapshots.test.hover = Some(n);
                    format!("hover {n}")
                }
                What::Apply(n) => {
                    if let Some(id) = id_of(self, n) {
                        self.snapshot_apply(id);
                    }
                    format!("apply {n}")
                }
                What::Rename(n, name) => {
                    if let Some(id) = id_of(self, n) {
                        self.snapshot_rename(id, &name, None);
                    }
                    format!("rename {n} {name}")
                }
                What::Edit(n) => {
                    if let Some(id) = id_of(self, n) {
                        self.snapshot_begin_rename(id);
                    }
                    format!("edit {n}")
                }
                What::Menu(n) => {
                    self.snapshots.test.menu = Some(n);
                    format!("menu {n}")
                }
                What::Compare(n) => {
                    if let Some(id) = id_of(self, n) {
                        self.before.source = crate::compare_view::BeforeSource::Snapshot(id);
                        self.start_before_compare();
                    }
                    format!("compare {n}")
                }
                What::Replace(n) => {
                    if let Some(id) = id_of(self, n) {
                        self.snapshot_replace(id);
                    }
                    format!("replace {n}")
                }
                What::Delete(n) => {
                    if let Some(id) = id_of(self, n) {
                        self.snapshot_delete(id);
                    }
                    format!("delete {n}")
                }
                What::Select(n) => {
                    // as a click on the row: chosen, and the card has the keyboard
                    self.snapshots.selected = id_of(self, n);
                    self.snapshots.focus = true;
                    format!("select {n}")
                }
                What::Undo => {
                    self.snapshot_undo();
                    "undo".to_string()
                }
                What::Exposure(v) => {
                    self.entries[index].settings.exposure = v;
                    format!("exposure {v}")
                }
                What::Mono(on) => {
                    develop::process::set_monochrome(&mut self.entries[index].settings, on);
                    format!("mono {on}")
                }
            };
            let current = crate::history::value(&self.entries[index].settings);
            let ids: Vec<i64> = self.snapshots.list().iter().map(|s| s.id).collect();
            let list: Vec<String> = ids
                .iter()
                .map(|&id| {
                    let same = self.snapshots.same_as(id, &current);
                    format!("{}{}", self.snapshots.get(id).map(|s| s.name.clone()).unwrap_or_default(), if same { "●" } else { "" })
                })
                .collect();
            let line = format!("snapshot test: {label} -> [{}]", list.join(", "));            engine::log(&line);
            eprintln!("{line}");
            // one event per frame: the next one sees what this one did
            break;
        }
    }
}
