//! The one owner of the section model at run time (1.8.0 rebuild, step S3): the [`SectionsState`] read once from
//! `settings.json` ([`store::load`], all migrations there) and written back through [`store`] only. `section_dock`
//! (trays, floating fields) and `panel_zones` (zones) read and change their part here; nothing else keeps a copy.
//!
//! Per UI thread (the app has one; each test thread its own). Writing goes through `ui_memory::save` (a helper thread,
//! a change waiting to be written is read back by [`store::load`] through `ui_memory::value`). Only the trays and
//! views changed by this owner are written, over what is stored – a tray never touched here stays as it is in the file.
//!
//! Since step S4 it also owns which sections are open ([`is_open`], [`set_open`]; one state per section wherever it
//! lies – tray, zone or floating field – egui's collapsing state only animates it), the solo mode and "all open/closed"
//! as changes of the model acting on a group ([`open_solo`], [`set_all`], `model::Group`), and the switches solo mode
//! and carets ([`solo`], [`arrows`]). Since step S7 also the slider favourites ([`favorites`]; changed through
//! `Command::SetFavorites` / `MoveFavorite`).
//!
//! Unit tests neither read nor write the open states, the solo mode, the carets and the favourites of `settings.json`
//! (one settings file shared by all tests; each test thread has an owner of its own).

use std::cell::RefCell;
use std::collections::BTreeSet;

use super::model::{Arrangement, Command, Group, Layout, SectionsState, View};
use super::store;

#[derive(Default)]
struct Owner {
    state: Option<SectionsState>,
    /// trays and views changed here: written over what is stored
    trays: BTreeSet<String>,
    views: BTreeSet<View>,
    /// the test hook (`GRAINEO_PANELS_TEST`) shows its own arrangement: no arrangement is written
    zones_frozen: bool,
}

thread_local!(static OWNER: RefCell<Owner> = RefCell::new(Owner::default()));

fn with<R>(f: impl FnOnce(&mut Owner) -> R) -> R {
    OWNER.with(|o| {
        let mut o = o.borrow_mut();
        if o.state.is_none() {
            o.state = Some(read());
        }
        f(&mut o)
    })
}

/// Read the model; a version older than the current one is written back once (layouts migrated, the open states
/// with the sections pinned in 1.7 and the fields' former own states; not in tests). Test switches (own data folder):
/// `GRAINEO_SECTION_SOLO=0|1`, `GRAINEO_SECTION_ARROWS=0|1` for this run.
fn read() -> SectionsState {
    let loaded = store::load(&|k| crate::ui_memory::value(k));
    let mut state = loaded.state;
    if loaded.outdated && !cfg!(test) {
        let trays: Vec<String> = state.trays.keys().cloned().collect();
        crate::ui_memory::save(store::LAYOUT_KEY, store::layouts_value(&state, crate::ui_memory::value(store::LAYOUT_KEY), trays.iter()));
        crate::ui_memory::save(store::OPEN_KEY, store::open_value(&state));
        crate::ui_memory::save(store::LAYOUT_VERSION_KEY, serde_json::json!(store::LAYOUT_VERSION));
    }
    if cfg!(test) {
        state.open.clear();
        state.solo = false;
        state.favorites.clear();
    }
    if let Some(on) = super::test_hooks::switch("GRAINEO_SECTION_SOLO") {
        state.solo = on;
    }
    if let Some(on) = super::test_hooks::switch("GRAINEO_SECTION_ARROWS") {
        state.arrows = on;
    }
    state
}

/// Carry out `c` on the model and write what it changed: the trays and views it touched (over what is stored), the
/// open states, the solo mode, the carets, the favourites (those four not in tests). Returns: changed.
pub fn apply(c: Command) -> bool {
    apply_with(c, true)
}

/// [`apply`] without writing: while a gesture still runs (the line between two zones dragged); its end writes
/// ([`save_zones`]).
pub fn apply_unsaved(c: Command) -> bool {
    apply_with(c, false)
}

/// The model's invariants (`SectionsState::check_invariants`) as a message (`Err`), checked after every command in
/// debug builds and by the monkey test after every step.
pub fn invariants() -> Result<(), String> {
    with(|o| o.state.as_ref().map_or(Ok(()), |s| s.check_invariants().map_err(|e| e.to_string())))
}

fn apply_with(c: Command, store: bool) -> bool {
    let (changed, writes, layouts, zones) = with(|o| {
        let s = o.state.as_mut().expect("read above");
        let before = s.clone();
        if !s.apply(c) {
            return (false, Vec::new(), false, false);
        }
        debug_assert!(s.check_invariants().is_ok(), "section model: {:?}", s.check_invariants());
        let mut w = Vec::new();
        if s.open != before.open {
            w.push((store::OPEN_KEY, store::open_value(s)));
        }
        if s.solo != before.solo {
            w.push((store::SOLO_KEY, serde_json::json!(s.solo)));
        }
        if s.arrows != before.arrows {
            w.push((store::ARROWS_KEY, serde_json::json!(s.arrows)));
        }
        if s.favorites != before.favorites {
            w.push((store::FAVORITES_KEY, serde_json::json!(s.favorites)));
        }
        let trays: Vec<String> = s.trays.iter().filter(|(k, l)| before.trays.get(*k) != Some(*l)).map(|(k, _)| k.clone()).collect();
        let views: Vec<View> = s.zones.iter().filter(|(k, a)| before.zones.get(*k) != Some(*a)).map(|(k, _)| *k).collect();
        let (layouts, zones) = (!trays.is_empty(), !views.is_empty());
        o.trays.extend(trays);
        o.views.extend(views);
        (true, w, layouts, zones)
    });
    if !store {
        return changed;
    }
    if !cfg!(test) {
        for (k, v) in writes {
            crate::ui_memory::save(k, v);
        }
    }
    if layouts {
        let v = with(|o| store::layouts_value(o.state.as_ref().expect("read above"), crate::ui_memory::value(store::LAYOUT_KEY), o.trays.iter()));
        crate::ui_memory::save(store::LAYOUT_KEY, v);
    }
    if zones {
        save_zones();
    }
    changed
}

/// Is section (or fold) `key` open – a memory key: `"<tray>/<key>"`, `"local/<salt>"`, `"panel/<key>"`,
/// `"fold/<id>"` …? `None`: never opened or closed, its default applies.
pub fn is_open(key: &str) -> Option<bool> {
    with(|o| o.state.as_ref().and_then(|s| s.open.get(key).copied()))
}

/// Open or close `key` (remembered for the next start).
pub fn set_open(key: &str, open: bool) {
    apply(Command::SetOpen { key: key.to_string(), open });
}

/// The group of section `key` of `tray` in `view` (the surface it lies on: its tray, a zone, its field).
pub fn group_of(view: View, tray: &str, key: &str) -> Group {
    with(|o| o.state.as_ref().expect("read above").group_of(view, tray, key))
}

/// Solo mode: open `item` (memory key) and close every other section of `group` – drawn or not.
pub fn open_solo(group: Group, item: &str, present: Vec<String>) {
    apply(Command::OpenSolo { group, item: item.to_string(), present });
}

/// Every section of `group` open or closed (⌘-click on a header, its menu) – drawn or not.
pub fn set_all(group: Group, open: bool, present: Vec<String>) {
    apply(Command::SetAll { group, open, present });
}

/// Is the solo mode on (Settings → Interface, the menus of the headers)?
pub fn solo() -> bool {
    with(|o| o.state.as_ref().is_some_and(|s| s.solo))
}

pub fn set_solo(on: bool) {
    apply(Command::SetSolo(on));
}

/// The slider favourites' ids in their order (unknown ids from a newer version included).
pub fn favorites() -> Vec<String> {
    with(|o| o.state.as_ref().map(|s| s.favorites.clone()).unwrap_or_default())
}

/// Are the carets of the headers shown (Settings → Interface)?
pub fn arrows() -> bool {
    with(|o| o.state.as_ref().is_some_and(|s| s.arrows))
}

pub fn set_arrows(on: bool) {
    apply(Command::SetArrows(on));
}

/// The layout of `tray`.
pub fn layout(tray: &str) -> Layout {
    with(|o| o.state.as_ref().map(|s| s.tray(tray)).unwrap_or_default())
}

/// Change the layout of `tray`; `store`: write it (tests set up layouts with it; the app uses [`apply`]).
#[cfg(test)]
pub fn change_layout<R>(tray: &str, store: bool, f: impl FnOnce(&mut Layout) -> R) -> R {
    let (r, value) = with(|o| {
        let s = o.state.as_mut().expect("read above");
        let r = f(s.tray_mut(tray));
        o.trays.insert(tray.to_string());
        let value = store.then(|| store::layouts_value(s, crate::ui_memory::value(store::LAYOUT_KEY), o.trays.iter()));
        (r, value)
    });
    if let Some(v) = value {
        crate::ui_memory::save(store::LAYOUT_KEY, v);
    }
    r
}

/// The arrangement of `view`.
pub fn arrangement(view: View) -> Arrangement {
    with(|o| o.state.as_ref().map(|s| s.arrangement(view)).unwrap_or_default())
}

/// Change the arrangement of `view` (`f` says whether it changed); `store`: a change is written. Nothing is written
/// while the test hook shows its own arrangement ([`set_zones_for_test`]). Tests set up arrangements with it; the app
/// uses [`apply`].
#[cfg(test)]
pub fn change_zones(view: View, store: bool, f: impl FnOnce(&mut Arrangement) -> bool) -> bool {
    let changed = with(|o| {
        let changed = f(o.state.as_mut().expect("read above").arrangement_mut(view));
        if changed {
            o.views.insert(view);
        }
        changed
    });
    if changed && store {
        save_zones();
    }
    changed
}

/// Write the arrangements changed here.
pub fn save_zones() {
    let value = with(|o| {
        let s = o.state.as_ref().expect("read above");
        (!o.zones_frozen).then(|| store::zones_value(s, crate::ui_memory::value(store::ZONES_KEY), o.views.iter()))
    });
    if let Some(v) = value {
        crate::ui_memory::save(store::ZONES_KEY, v);
    }
}

/// Test hook (`GRAINEO_PANELS_TEST`): `view` shows arrangement `a` in this run; no arrangement is written any more.
pub fn set_zones_for_test(view: View, a: Arrangement) {
    with(|o| {
        o.zones_frozen = true;
        o.state.as_mut().expect("read above").zones.insert(view, a);
    });
}
