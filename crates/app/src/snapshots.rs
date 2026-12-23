//! Snapshots: named, lasting develop states of the open photo or virtual copy (`library::develop_snapshot`).
//!
//! - They stand beside the history, not in it: compacting, summarising or deleting the history never touches them,
//!   and creating one adds no step. Only applying one is a step of the history (kind `snapshot`).
//! - One owner: [`Snapshots`] (the list of the open photo, the ⌘Z stack, the state of the card). The card is drawn by
//!   `snapshots_card.rs`; the library holds the data (`library::store::queue_snapshots`, written in the background).
//! - ⌘Z takes back creating, renaming, replacing and deleting through its own stack ([`crate::undo_order::Stack::Snapshot`]);
//!   applying goes through the history of the photo.
//! - Photos outside the library (a viewed folder) and the browser version have none: the card is there, "+" is
//!   locked with the reason; ⇧Y holds the state for the comparison only ([`crate::compare_view`]).

use std::collections::HashMap;
use std::time::Duration;
use sysdirs::clock::Instant;

use develop::{Settings, View};
use library::develop_snapshot::{self as ds, Op, Snapshot};
use serde_json::Value;

use crate::{history, App};

/// ⌘Z entries kept.
const UNDO_MAX: usize = 100;
/// How long an existing snapshot stays lit after "the same state is already there".
pub(crate) const FLASH: Duration = Duration::from_millis(600);
/// Memory key of the card (`Section::local("history-snapshots", …)`).
const CARD_KEY: &str = "local/history-snapshots";

/// The list of the open photo.
struct Open {
    key: history::Key,
    /// library file; `None`: no snapshots possible (viewed folder, browser)
    file: Option<i64>,
    /// newest on top
    list: Vec<Snapshot>,
}

/// One entry of the ⌘Z stack: the changes that take the action back.
struct Undo {
    stamp: u64,
    key: history::Key,
    file: i64,
    ops: Vec<Op>,
}

/// The name field of a row (it ends by itself when the card is not drawn).
pub(crate) type Editing = crate::lr::RenameField;
/// A click waits at most this long for its double-click time to pass; a card not drawn meanwhile forgets it.
const PENDING_APPLY_MAX: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct Snapshots {
    open: Option<Open>,
    undo: Vec<Undo>,
    pub(crate) editing: Option<Editing>,
    /// the snapshot lit after "the same state is already there", and since when
    pub(crate) flash: Option<(i64, Instant)>,
    /// the row to roll into view
    pub(crate) scroll_to: Option<i64>,
    /// the row chosen with the keys
    pub(crate) selected: Option<i64>,
    /// the card has the keyboard (↑ ↓ ↩ ⌫ Esc)
    pub(crate) focus: bool,
    /// a click that applies unless it turns out to be the first of a double click: (snapshot, when)
    pub(crate) pending_apply: Option<(i64, Instant)>,
    /// last frame the card was drawn in
    pub(crate) card_frame: u64,
    /// parsed values of the snapshots (key: id and `updated`), for "equal to the current state"
    values: HashMap<(i64, i64), Value>,
    pub(crate) test: crate::snapshots_test::State,
}

impl Snapshots {
    /// The snapshots of the open photo, newest on top.
    pub(crate) fn list(&self) -> &[Snapshot] {
        self.open.as_ref().map_or(&[], |o| &o.list)
    }

    pub(crate) fn get(&self, id: i64) -> Option<&Snapshot> {
        self.list().iter().find(|s| s.id == id)
    }

    /// Does snapshot `id` hold the state `current` (as stored)?
    pub(crate) fn same_as(&mut self, id: i64, current: &Value) -> bool {
        let Some(s) = self.get(id).cloned() else { return false };
        self.value_of(&s) == current
    }

    fn value_of(&mut self, s: &Snapshot) -> &Value {
        self.values.entry((s.id, s.updated)).or_insert_with(|| serde_json::from_str::<Settings>(&s.settings).map(|x| history::value(&x)).unwrap_or(Value::Null))
    }

    /// The id of a snapshot that holds exactly `state`.
    fn equal_to(&mut self, state: &Value) -> Option<i64> {
        let list: Vec<Snapshot> = self.list().to_vec();
        list.iter().find(|s| self.value_of(s) == state).map(|s| s.id)
    }

    /// Is the name taken by another snapshot of the photo?
    fn name_taken(&self, name: &str, except: Option<i64>) -> bool {
        self.list().iter().any(|s| s.name == name && Some(s.id) != except)
    }

    pub(crate) fn flashing(&self, id: i64) -> bool {
        self.flash.is_some_and(|(i, t)| i == id && t.elapsed() < FLASH)
    }

    /// When ⌘Z would take back the last action on the photo `key` (the action's time).
    pub(crate) fn undo_stamp(&self, key: &history::Key) -> Option<u64> {
        self.undo.iter().rev().find(|u| u.key == *key).map(|u| u.stamp)
    }

    fn reset_ui(&mut self) {
        self.editing = None;
        self.selected = None;
        self.focus = false;
        self.pending_apply = None;
        self.flash = None;
        self.scroll_to = None;
    }
}

/// `base`, or `base 2`, `base 3` … the first not in `taken`.
pub(crate) fn unique_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} {n}")).find(|c| !taken(c)).expect("a free number")
}

/// The name suggested for a new snapshot of `state`: the film, "S/W" for black and white, else "Schnappschuss";
/// a name already taken gets " 2", " 3" …
pub(crate) fn suggest_name(state: &Settings, taken: impl Fn(&str) -> bool) -> String {
    let base = if state.film.is_active() {
        crate::film_look::current_look_name(state, None, "")
    } else if state.monochrome {
        crate::tr("S/W").to_string()
    } else {
        crate::tr("Schnappschuss").to_string()
    };
    unique_name(&base, taken)
}

/// The stored form of settings (as `develop_state.settings`).
fn stored_json(s: &Settings) -> String {
    serde_json::to_string(&Settings { view: View::Developed, ..s.clone() }).unwrap_or_default()
}

impl App {
    /// The photo the snapshots belong to follows the open photo (every frame, cheap): read when it changes.
    pub(crate) fn snapshots_follow(&mut self) {
        let want = self.current.as_ref().map(|c| c.index).filter(|&i| i < self.entries.len()).map(|i| (self.history_key(i), self.entries[i].file, self.entries[i].image));
        match want {
            None => {
                if self.snapshots.open.take().is_some() {
                    self.snapshots.reset_ui();
                }
            }
            Some((key, ..)) if self.snapshots.open.as_ref().is_some_and(|o| o.key == key) => {}
            Some((key, file, image)) => {
                self.snapshots.reset_ui();
                let usable = image >= 0 && !crate::browser::ACTIVE;
                let list = if usable { library::store::load_snapshots(file, key.copy.as_deref()).unwrap_or_default() } else { Vec::new() };
                self.snapshots.open = Some(Open { key, file: usable.then_some(file), list });
            }
        }
        // the card is not drawn (another fach, the fach closed): a name field would wait invisibly and a click would
        // apply out of sight later, both end
        let hidden = self.snapshots.card_frame + 2 < self.egui_ctx.cumulative_frame_nr();
        if hidden {
            self.snapshots.editing = None;
        }
        if self.snapshots.pending_apply.is_some_and(|(_, at)| hidden || at.elapsed() > PENDING_APPLY_MAX) {
            self.snapshots.pending_apply = None;
        }
    }

    /// Why no snapshot can be made now (`None`: it can); the text is the tooltip of "+".
    pub(crate) fn snapshot_blocker(&self) -> Option<String> {
        let Some(o) = self.snapshots.open.as_ref() else { return Some(crate::tr("Kein Foto offen").to_string()) };
        if o.file.is_none() {
            return Some(crate::library_ui::view_folder_guard::reason());
        }
        (o.list.len() >= ds::MAX_PER_PHOTO).then(|| crate::tr("Höchstens 50 Schnappschüsse").to_string())
    }

    /// Does the open photo belong to the library (a snapshot can be kept)?
    pub(crate) fn snapshots_possible(&self) -> bool {
        self.snapshots.open.as_ref().is_some_and(|o| o.file.is_some())
    }

    /// Queue `forward` for the open photo (list in memory and library) and keep `inverse` for ⌘Z (`None`: the change
    /// belongs to the step before it, which takes it back as well).
    fn snapshot_commit(&mut self, forward: Vec<Op>, inverse: Option<Vec<Op>>) {
        let Some(o) = self.snapshots.open.as_mut() else { return };
        let Some(file) = o.file else { return };
        ds::apply_ops_mem(&mut o.list, &forward);
        library::store::queue_snapshots(file, o.key.copy.as_deref(), forward);
        library::store::send_history();
        self.lib.rating_not_recent();
        let Some(inverse) = inverse else { return };
        let Some(o) = self.snapshots.open.as_ref() else { return };
        let (key, stamp) = (o.key.clone(), crate::undo_order::tick());
        self.snapshots.undo.push(Undo { stamp, key, file, ops: inverse });
        if self.snapshots.undo.len() > UNDO_MAX {
            self.snapshots.undo.remove(0);
        }
    }

    /// Make a snapshot of `state` of the open photo. The name field opens in its row. Where the same state is already
    /// kept, no second one is made: that one lights up and rolls into view. `None`: not possible (the reason is in
    /// the status line) – otherwise the id of the new or the existing snapshot.
    pub(crate) fn snapshot_create_from(&mut self, state: Settings, name: Option<String>) -> Option<i64> {
        if !self.snapshots_possible() {
            self.status = self.snapshot_blocker().unwrap_or_default();
            return None;
        }
        if let Some(id) = self.snapshots.equal_to(&history::value(&state)) {
            self.snapshots.flash = Some((id, Instant::now()));
            self.snapshots.scroll_to = Some(id);
            crate::sections::runtime::set_open(CARD_KEY, true);
            self.egui_ctx.request_repaint_after(FLASH);
            return Some(id);
        }
        if let Some(why) = self.snapshot_blocker() {
            self.status = why;
            return None;
        }
        let o = self.snapshots.open.as_ref()?;
        let taken = |n: &str| o.list.iter().any(|s| s.name == n);
        let name = match name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
            Some(n) => unique_name(&n, taken),
            None => suggest_name(&state, taken),
        };
        let id = crate::undo_order::tick() as i64;
        let now = library::now();
        let position = o.list.iter().map(|s| s.position).fold(0.0, f64::max) + 1.0;
        let snap = Snapshot { id, name: name.clone(), position, settings: stored_json(&state), created: now, updated: now, origin: ds::ORIGIN_OWN.into(), app_version: Some(env!("CARGO_PKG_VERSION").into()) };
        self.snapshot_commit(vec![Op::Insert(snap)], Some(vec![Op::Delete { id }]));
        // the name typed right away is part of making the snapshot: one ⌘Z step
        let made = self.snapshots.undo.last().map(|u| u.stamp);
        self.snapshots.editing = Some(Editing::new(id, name).joining(made));
        self.snapshots.selected = Some(id);
        self.snapshots.scroll_to = Some(id);
        crate::sections::runtime::set_open(CARD_KEY, true);
        Some(id)
    }

    /// A snapshot of the current state of the open photo (the "+" of the card).
    pub(crate) fn snapshot_create_current(&mut self) -> Option<i64> {
        let index = self.current.as_ref().map(|c| c.index)?;
        let state = self.entries[index].settings.clone();
        self.snapshot_create_from(state, None)
    }

    /// The state of snapshot `id` as it applies to the open photo (fields never stored from `current`) and its name.
    pub(crate) fn snapshot_state(&self, id: i64, current: &Settings) -> Option<(Settings, String)> {
        let s = self.snapshots.get(id)?;
        let state: Settings = serde_json::from_str(&s.settings).ok()?;
        Some((history::with_unsaved(state, current), s.name.clone()))
    }

    /// Apply snapshot `id`: one step of the history ("Schnappschuss „…“"); ⌘Z takes it back. Nothing if the photo
    /// already shows that state.
    pub(crate) fn snapshot_apply(&mut self, id: i64) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let key = self.history_key(index);
        let current = Settings { view: View::Developed, ..self.entries[index].settings.clone() };
        let Some((state, name)) = self.snapshot_state(id, &current) else { return };
        if history::value(&state) == history::value(&current) {
            return;
        }
        // a change not recorded yet becomes a step first, then the snapshot's name goes to the step that follows
        self.history_commit_open(index, &key, &current);
        history::hint(index, history::Hint::snapshot(&name));
        let view = self.entries[index].settings.view;
        self.entries[index].settings = Settings { view, ..state };
        self.hover_preset = None;
    }

    /// Rename snapshot `id` (the name is trimmed; empty or unchanged: nothing; a name already taken gets a number).
    /// Give snapshot `id` the name `name`. `joins`: the ⌘Z step that made the snapshot a moment ago; while it is still
    /// the newest one the name belongs to it (⌘Z takes the snapshot back, not only its name).
    pub(crate) fn snapshot_rename(&mut self, id: i64, name: &str, joins: Option<u64>) {
        let Some(old) = self.snapshots.get(id).cloned() else { return };
        let name = name.trim();
        if name.is_empty() || name == old.name {
            return;
        }
        let name = unique_name(name, |n| self.snapshots.name_taken(n, Some(id)));
        if name == old.name {
            return;
        }
        let now = library::now();
        let joined = joins.is_some() && self.snapshots.undo.last().map(|u| u.stamp) == joins;
        let inverse = (!joined).then(|| vec![Op::Rename { id, name: old.name, updated: old.updated }]);
        self.snapshot_commit(vec![Op::Rename { id, name, updated: now }], inverse);
    }

    /// Snapshot `id` takes the current state of the photo.
    pub(crate) fn snapshot_replace(&mut self, id: i64) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let Some(old) = self.snapshots.get(id).cloned() else { return };
        let settings = stored_json(&self.entries[index].settings);
        if settings == old.settings {
            return;
        }
        let now = library::now();
        self.snapshot_commit(vec![Op::Replace { id, settings, updated: now }], Some(vec![Op::Replace { id, settings: old.settings, updated: old.updated }]));
    }

    pub(crate) fn snapshot_delete(&mut self, id: i64) {
        let Some(old) = self.snapshots.get(id).cloned() else { return };
        if self.snapshots.editing.as_ref().is_some_and(|e| e.id == id) {
            self.snapshots.editing = None;
        }
        self.snapshots.selected = self.snapshots.selected.filter(|&s| s != id);
        self.snapshot_commit(vec![Op::Delete { id }], Some(vec![Op::Restore(old)]));
    }

    /// Delete every snapshot of the photo (one ⌘Z brings all back).
    pub(crate) fn snapshot_delete_all(&mut self) {
        let all: Vec<Snapshot> = self.snapshots.list().to_vec();
        if all.is_empty() {
            return;
        }
        self.snapshots.editing = None;
        self.snapshots.selected = None;
        let forward = all.iter().map(|s| Op::Delete { id: s.id }).collect();
        let inverse = all.into_iter().map(Op::Restore).collect();
        self.snapshot_commit(forward, Some(inverse));
    }

    /// ⌘Z: take back the last action on the snapshots of the open photo.
    pub(crate) fn snapshot_undo(&mut self) {
        let Some(key) = self.snapshots.open.as_ref().map(|o| o.key.clone()) else { return };
        let Some(at) = self.snapshots.undo.iter().rposition(|u| u.key == key) else { return };
        let u = self.snapshots.undo.remove(at);
        if let Some(o) = self.snapshots.open.as_mut() {
            ds::apply_ops_mem(&mut o.list, &u.ops);
            library::store::queue_snapshots(u.file, o.key.copy.as_deref(), u.ops);
            library::store::send_history();
        }
        self.snapshots.editing = None;
        self.lib.rating_not_recent();
    }

    /// The left sides the comparison offers for the open photo: (id, label).
    pub(crate) fn snapshot_choices(&self) -> Vec<(i64, String)> {
        self.snapshots.list().iter().map(|s| (s.id, crate::trf!("Schnappschuss · {name}", name = s.name))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_get_numbers() {
        let taken = |n: &str| ["Schnappschuss", "Schnappschuss 2"].contains(&n);
        assert_eq!(unique_name("Schnappschuss", taken), "Schnappschuss 3");
        assert_eq!(unique_name("Anders", taken), "Anders");
        assert_eq!(unique_name("Schnappschuss 2", taken), "Schnappschuss 2 2");
    }

    #[test]
    fn suggested_name_follows_the_state() {
        let plain = Settings::default();
        assert_eq!(suggest_name(&plain, |_| false), crate::tr("Schnappschuss"));
        let bw = Settings { monochrome: true, ..Settings::default() };
        assert_eq!(suggest_name(&bw, |_| false), crate::tr("S/W"));
        let name = crate::tr("S/W");
        assert_eq!(suggest_name(&bw, |n| n == name), format!("{name} 2"));
    }

    /// The stored form and the value compared are the same for a state before and after a round trip.
    #[test]
    fn stored_form_equals_the_state() {
        let s = Settings { exposure: 0.5, monochrome: true, ..Settings::default() };
        let back: Settings = serde_json::from_str(&stored_json(&s)).unwrap();
        assert_eq!(history::value(&back), history::value(&s));
    }
    /// An app whose open photo (not a real one) keeps its snapshots in the library file 9001.
    fn app_with_open_photo() -> (eframe::egui::Context, App) {
        let ctx = eframe::egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc);
        let key = history::Key { path: "/test/a.jpg".into(), copy: None };
        app.snapshots.open = Some(Open { key, file: Some(9001), list: Vec::new() });
        (ctx, app)
    }

    fn names(app: &App) -> Vec<String> {
        app.snapshots.list().iter().map(|s| s.name.clone()).collect()
    }

    #[test]
    fn make_rename_delete_and_take_back() {
        let _app_lock = crate::ui_test::app_lock();
        let (_ctx, mut app) = app_with_open_photo();
        let a = Settings { exposure: 0.5, ..Settings::default() };
        let b = Settings { exposure: -0.5, ..Settings::default() };
        let ida = app.snapshot_create_from(a.clone(), Some("Hell".into())).unwrap();
        let idb = app.snapshot_create_from(b.clone(), Some("Hell".into())).unwrap();
        assert_eq!(names(&app), ["Hell 2", "Hell"], "newest on top, a taken name gets a number");
        // the same state again: no second snapshot, the existing one is chosen
        assert_eq!(app.snapshot_create_from(a, None), Some(ida));
        assert_eq!(app.snapshots.list().len(), 2);
        assert!(app.snapshots.flashing(ida));
        // rename: empty and unchanged do nothing, a taken name gets a number
        app.snapshot_rename(idb, "  ", None);
        app.snapshot_rename(idb, "Hell 2", None);
        assert_eq!(app.snapshots.undo.len(), 2);
        app.snapshot_rename(idb, "Hell", None);
        assert_eq!(names(&app), ["Hell 2", "Hell"]);
        app.snapshot_rename(idb, "Dunkel", None);
        assert_eq!(names(&app), ["Dunkel", "Hell"]);
        // delete, then ⌘Z: the same snapshot (id, name, place) is back; the rename is taken back after that
        app.snapshot_delete(idb);
        assert_eq!(names(&app), ["Hell"]);
        app.snapshot_undo();
        assert_eq!((app.snapshots.list()[0].id, app.snapshots.list()[0].name.as_str()), (idb, "Dunkel"));
        app.snapshot_undo();
        assert_eq!(names(&app), ["Hell 2", "Hell"], "the rename is taken back");
        // all at once, all back at once
        app.snapshot_delete_all();
        assert!(app.snapshots.list().is_empty());
        app.snapshot_undo();
        assert_eq!(names(&app), ["Hell 2", "Hell"]);
        // the comparison offers every snapshot of the photo
        let choices = app.snapshot_choices();
        assert_eq!(choices.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [idb, ida]);
        assert!(choices[0].1.ends_with("Hell 2"));
    }

    /// The name typed right after making a snapshot belongs to the making: one ⌘Z takes the snapshot back.
    #[test]
    fn the_first_name_joins_the_step_that_made_the_snapshot() {
        let _app_lock = crate::ui_test::app_lock();
        let (_ctx, mut app) = app_with_open_photo();
        let id = app.snapshot_create_from(Settings { exposure: 0.5, ..Settings::default() }, None).unwrap();
        let joins = app.snapshots.editing.take().and_then(|e| e.joins);
        assert!(joins.is_some());
        app.snapshot_rename(id, "Abend", joins);
        assert_eq!(names(&app), ["Abend"]);
        assert_eq!(app.snapshots.undo.len(), 1);
        // a later rename is a step of its own
        app.snapshot_rename(id, "Nacht", None);
        assert_eq!(app.snapshots.undo.len(), 2);
        // and a name that comes after another step does not join any more
        app.snapshot_rename(id, "Spät", joins);
        assert_eq!(app.snapshots.undo.len(), 3);
        app.snapshot_undo();
        app.snapshot_undo();
        assert_eq!(names(&app), ["Abend"]);
        app.snapshot_undo();
        assert!(app.snapshots.list().is_empty(), "one step takes the named snapshot back");
    }

    #[test]
    fn fifty_is_the_limit_and_outside_the_library_there_are_none() {
        let _app_lock = crate::ui_test::app_lock();
        let (_ctx, mut app) = app_with_open_photo();
        for i in 0..ds::MAX_PER_PHOTO {
            let s = Settings { exposure: i as f64 / 100.0, ..Settings::default() };
            assert!(app.snapshot_create_from(s, None).is_some());
        }
        assert_eq!(app.snapshot_blocker().as_deref(), Some(crate::tr("Höchstens 50 Schnappschüsse")));
        let before = app.snapshots.list().len();
        assert!(app.snapshot_create_from(Settings { exposure: 9.0, ..Settings::default() }, None).is_none());
        assert_eq!(app.snapshots.list().len(), before);
        // a photo of a viewed folder: no snapshots, the reason is the one of the other library functions
        app.snapshots.open.as_mut().unwrap().file = None;
        assert!(!app.snapshots_possible());
        assert_eq!(app.snapshot_blocker(), Some(crate::library_ui::view_folder_guard::reason()));
        assert!(app.snapshot_create_from(Settings::default(), None).is_none());
    }

    /// ⌘Z of snapshots belongs to the photo it was made on.
    #[test]
    fn undo_belongs_to_its_photo() {
        let _app_lock = crate::ui_test::app_lock();
        let (_ctx, mut app) = app_with_open_photo();
        app.snapshot_create_from(Settings::default(), None).unwrap();
        let key = app.snapshots.open.as_ref().unwrap().key.clone();
        assert!(app.snapshots.undo_stamp(&key).is_some());
        let other = history::Key { path: "/test/b.jpg".into(), copy: None };
        assert!(app.snapshots.undo_stamp(&other).is_none());
        let copy = history::Key { path: key.path.clone(), copy: Some("Kopie".into()) };
        assert!(app.snapshots.undo_stamp(&copy).is_none(), "a virtual copy has a list of its own");
    }
}
