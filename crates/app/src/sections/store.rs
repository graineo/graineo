//! Persistence of the section model (1.8.0 rebuild, step S3): reading every stored key into a [`SectionsState`] with
//! all migrations at one place, and writing it back in the same JSON format (English keys, `settings.json`).
//!
//! | key | content |
//! |---|---|
//! | [`LAYOUT_KEY`] | per tray `{ order: [keys], floating: [{section, x, y, h}] }`; 1.7 wrote `pinned`, before version 4 a field had `collapsed` |
//! | [`LAYOUT_VERSION_KEY`] | 2 = free order (1.8), formerly pinned sections set open; 3 = layouts of 1.7 migrated when read; 4 = a field's open state in [`OPEN_KEY`]; [`LAYOUT_VERSION`] = the Edit tray's new default order |
//! | [`ZONES_KEY`] | `{ v: 1, <view>: { left/right: { w, zones: [{ w, items: ["tray/key"] }] } } }` |
//! | [`OPEN_KEY`] | memory key → open |
//! | [`SOLO_KEY`], [`ARROWS_KEY`] | bool |
//! | [`FAVORITES_KEY`] | slider ids |
//!
//! Migrations, all when reading ([`load`]):
//! - a layout of 1.7 (`pinned`: the pinned sections first, every other one below them in code order) becomes the
//!   full order it showed, with the code order of that time ([`former_default_order`]);
//! - the darkroom's former tray "Rand" ([`FORMER_BORDER_TRAY`]) joins the tray "Abzug" (`darkroom-print`): its order
//!   after the order of "Abzug", its fields, its items in zones;
//! - keys of sections that were renamed or split ([`renamed`]);
//! - before version 2, the sections pinned in 1.7 (always open there) are set open once ([`formerly_pinned`]);
//! - before version 4, a floating field kept its own `collapsed`: it becomes the section's open state
//!   ([`field_open_states`]; one open state per section, wherever it lies);
//! - before version 5, an order of the Edit tray the user never re-sorted (it follows the former default order,
//!   [`follows_former_default`]) gives way to the new default order of the register ([`to_new_default`]); an order
//!   the user re-sorted stays as it is.
//!
//! Missing, broken or wrong-typed values give the defaults; nothing here is an error. The state read is normalized
//! (`SectionsState::normalize`).

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::model::{Arrangement, Floating, Layout, SectionsState, SideLayout, Side, View, Zone, HOME_W, MAX_W, MAX_ZONES, ZONE_W, item, valid_item};
use super::registry;

/// Key in `settings.json`: one layout per tray (`"edit"`, `"info"` …).
pub const LAYOUT_KEY: &str = "sectionLayout";
/// Key in `settings.json`: version of the section layout.
pub const LAYOUT_VERSION_KEY: &str = "sectionLayoutVersion";
/// 2: free order (1.8), the formerly pinned sections were set open; 3: layouts of 1.7 are migrated when read (no
/// `pinned` is written any more); 4: a floating field has no `collapsed` of its own, its section's open state counts;
/// 5: the Edit tray has a new default order (user 04.12.2026), orders following the former one were cleared.
pub const LAYOUT_VERSION: u64 = 5;
/// Key in `settings.json`: the zones of the side panels per view.
pub const ZONES_KEY: &str = "panelZones";
/// Version of the stored zones; any other version gives the default.
const ZONES_VERSION: i64 = 1;
/// Key in `settings.json`: open/closed per section.
pub const OPEN_KEY: &str = "sectionOpen";
pub const SOLO_KEY: &str = "sectionSolo";
pub const ARROWS_KEY: &str = "sectionArrows";
pub const FAVORITES_KEY: &str = "sliderFavorites";
/// The darkroom's former tray "Rand" (1.7, before its section moved into "Abzug").
pub const FORMER_BORDER_TRAY: &str = "darkroom-border";
/// The former right tray "Presets" (navigator, history; gone in 1.9.4: the presets moved into the Look fach, the steps
/// into the fach VERLAUF): its stored layout is neither read nor kept. Its zone items (`presets/history`) fall away
/// when the zones are read (an unregistered tray).
pub const FORMER_PRESETS_TRAY: &str = "presets";

/// Keys of sections that were split or renamed (1.7, reordered Edit tray): a stored `basic` stands for white balance
/// and tone, `details` for sharpening and noise. Keys folded from former titles (before they had a fixed key) map to
/// the current ones. Other keys stay as they are; a key no section uses any more is never drawn (no empty field).
pub fn renamed(key: &str) -> Vec<&str> {
    match key {
        "basic" | "grundeinstellungen" => vec!["white_balance", "tone"],
        "details" => vec!["sharpening", "noise"],
        "farbstiche" | "ausgebrannte_lichter" => vec!["color_casts"],
        "farbtonung" => vec!["color_grading"],
        "s_w_mischung_sensorschichten" | "s_w_mischung" => vec!["bw_layer_mix"],
        k => vec![k],
    }
}

/// The default order of the Edit tray until 1.8.0-test.9 (the order of its code; 1.7 had the same order with fewer
/// sections). Fixed here: the register now has the new order (user 04.12.2026: as a photographer typically works).
pub const EDIT_ORDER_BEFORE_1_8: &[&str] = &[
    "favorites", "white_balance", "tone", "presence", "tone_equalizer", "tone_curve", "color_casts", "color_mixer", "skin_tones", "color_harmony",
    "bw_layer_mix", "color_grading", "effects", "layer_mixer", "lens", "sharpening", "noise",
];

/// The start layout of the Edit tray in 1.7 (white balance, tone and presence pinned) as the full order the migration
/// of 1.7 ([`materialize_pinned`]) made of it: those three first, the rest in the former order. The favourites did not
/// exist in 1.7, so their place below presence was never a choice of the user.
const EDIT_START_OF_1_7: &[&str] = &[
    "white_balance", "tone", "presence", "favorites", "tone_equalizer", "tone_curve", "color_casts", "color_mixer", "skin_tones", "color_harmony",
    "bw_layer_mix", "color_grading", "effects", "layer_mixer", "lens", "sharpening", "noise",
];

/// The code order of tray `tray` before the register got its new order (1.7 to 1.8.0-test.9): the order a pinned list
/// of 1.7 was shown in.
pub fn former_default_order(tray: &str) -> Vec<String> {
    match tray {
        "edit" => EDIT_ORDER_BEFORE_1_8.iter().map(|k| k.to_string()).collect(),
        _ => registry::default_order(tray),
    }
}

/// Does the stored order of tray `tray` show the former default order, i.e. did the user never re-sort it? Its keys
/// of the former default stand in the former default order (also a part of it: an order written before some sections
/// existed or while a photo did not show them, or with sections in zones and fields left out of it), or in the order
/// the migration of 1.7 made of the start layout of 1.7. Keys the former default does not know (written by a newer
/// version) do not count. Only trays whose default order changed can follow a former one.
pub fn follows_former_default(tray: &str, order: &[String]) -> bool {
    let formers: &[&[&str]] = match tray {
        "edit" => &[EDIT_ORDER_BEFORE_1_8, EDIT_START_OF_1_7],
        _ => return false,
    };
    formers.iter().any(|former| {
        let ranks: Vec<usize> = order.iter().filter_map(|k| former.iter().position(|f| f == k)).collect();
        ranks.windows(2).all(|w| w[0] < w[1])
    })
}

/// The order of tray `tray` after the change of its default order (version 5): an order the user never re-sorted
/// ([`follows_former_default`]) gives way to the register's new default (its known keys dropped; keys of a newer
/// version stay listed, they are not drawn here); a re-sorted one stays as it is. Zones and fields are not touched.
pub fn to_new_default(tray: &str, order: &mut Vec<String>) {
    if follows_former_default(tray, order) {
        let former = former_default_order(tray);
        order.retain(|k| !former.contains(k));
    }
}

/// What [`load`] read.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub state: SectionsState,
    /// the stored version was older than [`LAYOUT_VERSION`]: the migrated layouts are to be written once
    pub outdated: bool,
    /// memory keys set open by the migration of 1.7 ([`formerly_pinned`])
    pub opened: Vec<String>,
}

// ---------------------------------------------------------------------------------------------------------------
// trays

/// A stored tray layout: its order (keys renamed, doubles left out) and whether it is a pinned list of 1.7, and its
/// fields. Anything missing or of the wrong type is left out; a value that is not an object gives the default.
pub fn tray_from_value(v: &Value) -> (Layout, bool) {
    let Some(o) = v.as_object() else { return (Layout::default(), false) };
    let mut l = Layout::default();
    let mut legacy = false;
    let list = match (o.get("order").and_then(Value::as_array), o.get("pinned").and_then(Value::as_array)) {
        (Some(a), _) => Some(a),
        (None, Some(a)) => {
            legacy = true;
            Some(a)
        }
        _ => None,
    };
    for s in list.into_iter().flatten().filter_map(Value::as_str).flat_map(renamed) {
        if !s.is_empty() && !l.order.iter().any(|p| p == s) {
            l.order.push(s.to_string());
        }
    }
    legacy &= !l.order.is_empty();
    for f in o.get("floating").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        let Some(stored) = f.get("section").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
        // a split section floats as its first part (the second goes back into the panel)
        let section = renamed(stored)[0];
        if l.floating(section).is_some() {
            continue;
        }
        let num = |k: &str| f.get(k).and_then(Value::as_f64).filter(|x| x.is_finite()).map(|x| x as f32);
        let offset = match (num("x"), num("y")) {
            (Some(x), Some(y)) => Some([x, y]),
            _ => None,
        };
        let height = num("h").filter(|h| *h > 0.0);
        l.floating.push(Floating { section: section.to_string(), offset, height });
    }
    (l, legacy)
}

/// A pinned list of 1.7 as the full order it showed: the listed sections first, every other one below them in the
/// code order of that time ([`former_default_order`]), listed ones it does not know at the end.
pub fn materialize_pinned(tray: &str, pinned: &[String]) -> Vec<String> {
    let code = former_default_order(tray);
    let mut d: Vec<String> = pinned.iter().filter(|k| code.contains(k)).cloned().collect();
    d.extend(code.iter().filter(|k| !pinned.contains(k)).cloned());
    for k in pinned {
        if !d.contains(k) {
            d.push(k.clone());
        }
    }
    d
}

/// The layout of `tray` from the stored object of all trays (`all`), migrated: a pinned list of 1.7 becomes the full
/// order; the former tray "Rand" ([`FORMER_BORDER_TRAY`]) joins `darkroom-print` (its order after that one's, its
/// fields; pinned when either was, or when "Abzug" had no order of its own).
pub fn tray_from_stored(tray: &str, all: &Value) -> Layout {
    let (mut l, mut legacy) = tray_from_value(all.get(tray).unwrap_or(&Value::Null));
    if tray == "darkroom-print" {
        if let Some(old) = all.get(FORMER_BORDER_TRAY) {
            let (o, old_legacy) = tray_from_value(old);
            if !o.order.is_empty() {
                legacy |= old_legacy || l.order.is_empty();
            }
            for k in o.order {
                if !l.order.contains(&k) {
                    l.order.push(k);
                }
            }
            for f in o.floating {
                if l.floating(&f.section).is_none() {
                    l.floating.push(f);
                }
            }
        }
    }
    if legacy {
        l.order = materialize_pinned(tray, &l.order);
    }
    l
}

/// The stored value of a tray layout.
pub fn tray_to_value(l: &Layout) -> Value {
    let floating: Vec<Value> = l
        .floating
        .iter()
        .map(|f| {
            let mut o = json!({ "section": f.section });
            if let Some([x, y]) = f.offset {
                o["x"] = json!((x * 10.0).round() / 10.0);
                o["y"] = json!((y * 10.0).round() / 10.0);
            }
            if let Some(h) = f.height {
                o["h"] = json!(h.round());
            }
            o
        })
        .collect();
    json!({ "order": l.order, "floating": floating })
}

/// The trays stored in `all` (the former tray "Rand" as `darkroom-print`).
fn stored_trays(all: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in all.as_object().into_iter().flat_map(|o| o.keys()).filter(|k| *k != FORMER_PRESETS_TRAY) {
        let t = if k == FORMER_BORDER_TRAY { "darkroom-print" } else { k.as_str() };
        if !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
    }
    out
}

/// Memory keys (`sectionOpen`, `<tray>/<key>`) of the sections that were pinned in 1.7 and therefore always open:
/// from the stored layouts (`all`), and white balance, tone and presence of Edit when Edit has no stored layout (they
/// were pinned by default).
pub fn formerly_pinned(all: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let o = all.as_object();
    if o.is_none_or(|o| !o.contains_key("edit")) {
        out.extend(["white_balance", "tone", "presence"].map(|k| format!("edit/{k}")));
    }
    for (panel, v) in o.into_iter().flatten() {
        let tray = if panel == FORMER_BORDER_TRAY { "darkroom-print" } else { panel.as_str() };
        if v.get("order").is_some() {
            continue;
        }
        for k in v.get("pinned").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).flat_map(renamed) {
            let m = format!("{tray}/{k}");
            if !out.contains(&m) {
                out.push(m);
            }
        }
    }
    out
}

/// The open states of the floating fields stored before version 4 (`collapsed` of their own): memory key
/// (`<tray>/<key>`, keys and the former tray "Rand" migrated as in [`tray_from_stored`]) → open. The first field of a
/// section counts.
pub fn field_open_states(all: &Value) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    // "Abzug" before the former "Rand" (its fields join it after its own)
    let mut trays: Vec<(&String, &Value)> = all.as_object().into_iter().flatten().collect();
    trays.sort_by_key(|(t, _)| *t == FORMER_BORDER_TRAY);
    for (panel, v) in trays {
        let tray = if panel == FORMER_BORDER_TRAY { "darkroom-print" } else { panel.as_str() };
        for f in v.get("floating").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
            let Some(stored) = f.get("section").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
            let Some(collapsed) = f.get("collapsed").and_then(Value::as_bool) else { continue };
            let m = format!("{tray}/{}", renamed(stored)[0]);
            if !out.iter().any(|(k, _)| *k == m) {
                out.push((m, !collapsed));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// zones

/// Read a stored arrangement of `view`: each side on its own; anything missing, of the wrong type or of another
/// version gives that side's default, unknown or doubled sections are left out, empty zones dropped, never more than
/// [`MAX_ZONES`].
pub fn arrangement_from_value(view: View, v: &Value) -> Arrangement {
    let def = Arrangement::default();
    let Some(o) = v.as_object().filter(|o| o.get("v").and_then(Value::as_i64) == Some(ZONES_VERSION)) else { return def };
    let Some(vo) = o.get(view.key()).and_then(Value::as_object) else { return def };
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let weight = |x: Option<&Value>, d: f32| x.and_then(Value::as_f64).filter(|w| w.is_finite() && *w > 0.0 && *w <= MAX_W as f64).map_or(d, |w| w as f32);
    let mut side = |s: Side| -> SideLayout {
        let Some(so) = vo.get(s.key()).and_then(Value::as_object) else { return def.side(s).clone() };
        let mut out = SideLayout { home_w: weight(so.get("w"), HOME_W), zones: Vec::new() };
        for z in so.get("zones").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
            let Some(zo) = z.as_object() else { continue };
            let mut items = Vec::new();
            for i in zo.get("items").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
                // the darkroom's former tray "Rand" (1.7): its sections went into the tray "Abzug"
                let moved = i.as_str().map(|i| i.replacen(FORMER_BORDER_TRAY, "darkroom-print", 1));
                if let Some(i) = moved.as_deref().filter(|i| valid_item(i)) {
                    // a split section (1.7): both parts take its place
                    let (tray, key) = i.split_once('/').unwrap_or((i, ""));
                    for k in renamed(key) {
                        let i = item(tray, k);
                        if seen.insert(i.clone()) {
                            items.push(i);
                        }
                    }
                }
            }
            if !items.is_empty() && out.zones.len() + 1 < MAX_ZONES {
                out.zones.push(Zone { w: weight(zo.get("w"), ZONE_W), items });
            }
        }
        out
    };
    let left = side(Side::Left);
    let right = side(Side::Right);
    Arrangement { left, right }
}

fn round(w: f32) -> f64 {
    (w as f64 * 1000.0).round() / 1000.0
}

/// The value stored for a view (inside the object of all views).
pub fn arrangement_to_value(a: &Arrangement) -> Value {
    let side = |s: &SideLayout| {
        let zones: Vec<Value> = s.zones.iter().map(|z| json!({ "w": round(z.w), "items": z.items })).collect();
        json!({ "w": round(s.home_w), "zones": zones })
    };
    json!({ "left": side(&a.left), "right": side(&a.right) })
}

// ---------------------------------------------------------------------------------------------------------------
// the other keys

/// The stored open states: booleans only.
pub fn open_from_value(v: &Value) -> BTreeMap<String, bool> {
    v.as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect()).unwrap_or_default()
}

/// The stored favourites: strings only, without empty ones or doubles (anything else is ignored).
pub fn favorites_from_value(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !id.is_empty() && !out.iter().any(|o| o == id) {
            out.push(id.to_string());
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// all of it

/// Read the whole state; `get` gives the stored value of a key (`Value::Null` when missing).
pub fn load(get: &dyn Fn(&'static str) -> Value) -> Loaded {
    let version = get(LAYOUT_VERSION_KEY).as_u64().unwrap_or(0);
    let layouts = get(LAYOUT_KEY);
    let mut s = SectionsState::default();
    for tray in stored_trays(&layouts) {
        let mut l = tray_from_stored(&tray, &layouts);
        if version < 5 {
            to_new_default(&tray, &mut l.order);
        }
        s.trays.insert(tray.clone(), l);
    }
    let zones = get(ZONES_KEY);
    for view in View::ALL {
        if zones.get(view.key()).is_some() {
            s.zones.insert(view, arrangement_from_value(view, &zones));
        }
    }
    s.open = open_from_value(&get(OPEN_KEY));
    let opened = if version < 2 { formerly_pinned(&layouts) } else { Vec::new() };
    for k in &opened {
        s.open.insert(k.clone(), true);
    }
    if version < 4 {
        // a field shows its section the way it was left there
        for (k, open) in field_open_states(&layouts) {
            s.open.insert(k, open);
        }
    }
    s.solo = get(SOLO_KEY).as_bool().unwrap_or(false);
    // the carets are on by default (user 02.12.2026); a stored choice (also "off") is kept
    s.arrows = get(ARROWS_KEY).as_bool().unwrap_or(true);
    s.favorites = favorites_from_value(&get(FAVORITES_KEY));
    s.normalize();
    Loaded { state: s, outdated: version < LAYOUT_VERSION, opened }
}

/// The stored object of the tray layouts: `base` (what is stored now) with the layouts of `trays` written over it
/// (the other stored trays stay as they are).
pub fn layouts_value<'a>(s: &SectionsState, base: Value, trays: impl IntoIterator<Item = &'a String>) -> Value {
    let mut v = if base.is_object() { base } else { json!({}) };
    if let Some(o) = v.as_object_mut() {
        o.remove(FORMER_PRESETS_TRAY);
    }
    for t in trays {
        v[t.as_str()] = tray_to_value(&s.tray(t));
    }
    v
}

/// The stored object of the zones: `base` with the arrangements of `views` written over it.
pub fn zones_value<'a>(s: &SectionsState, base: Value, views: impl IntoIterator<Item = &'a View>) -> Value {
    let mut v = if base.is_object() && base.get("v").and_then(Value::as_i64) == Some(ZONES_VERSION) { base } else { json!({ "v": ZONES_VERSION }) };
    for view in views {
        v[view.key()] = arrangement_to_value(&s.arrangement(*view));
    }
    v
}

/// The stored value of the open states.
pub fn open_value(s: &SectionsState) -> Value {
    Value::Object(s.open.iter().map(|(k, v)| (k.clone(), Value::Bool(*v))).collect())
}

/// Every key of the state as it is stored (from nothing: all trays and views of the state). The app writes the keys
/// one by one as they change (`sections::runtime`).
#[cfg(test)]
pub fn save(s: &SectionsState) -> Vec<(&'static str, Value)> {
    vec![
        (LAYOUT_KEY, layouts_value(s, Value::Null, s.trays.keys())),
        (LAYOUT_VERSION_KEY, json!(LAYOUT_VERSION)),
        (ZONES_KEY, zones_value(s, Value::Null, s.zones.keys())),
        (OPEN_KEY, open_value(s)),
        (SOLO_KEY, json!(s.solo)),
        (ARROWS_KEY, json!(s.arrows)),
        (FAVORITES_KEY, json!(s.favorites)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favourites_are_read_as_strings_once() {
        let j = json!(["tone.exposure", 3, "", "tone.exposure", "future.slider"]);
        assert_eq!(favorites_from_value(&j), vec!["tone.exposure".to_string(), "future.slider".to_string()]);
        assert!(favorites_from_value(&json!({"a": 1})).is_empty());
    }
    use crate::sections::model::{display_order, Command, Target};

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn load_json(v: Value) -> Loaded {
        load(&|k| v.get(k).cloned().unwrap_or(Value::Null))
    }

    // ---- the reading before the rebuild (1.8.0-test.7), the oracle of the difference tests

    mod before {
        use super::*;

        pub struct Layout {
            pub order: Vec<String>,
            pub legacy: bool,
        }

        /// `section_dock::display_order` of test.7.
        pub fn display_order(order: &[String], legacy: bool, code: &[String]) -> Vec<String> {
            let mut out: Vec<String> = order.iter().filter(|k| code.contains(k)).cloned().collect();
            if legacy {
                out.extend(code.iter().filter(|k| !order.contains(k)).cloned());
                return out;
            }
            for (i, k) in code.iter().enumerate() {
                if out.contains(k) {
                    continue;
                }
                let at = if i == 0 { 0 } else { out.iter().position(|o| *o == code[i - 1]).map_or(out.len(), |p| p + 1) };
                out.insert(at, k.clone());
            }
            out
        }

        fn from_value(v: &Value) -> Layout {
            let Some(o) = v.as_object() else { return Layout { order: vec![], legacy: false } };
            let mut l = Layout { order: vec![], legacy: false };
            let list = match (o.get("order").and_then(|p| p.as_array()), o.get("pinned").and_then(|p| p.as_array())) {
                (Some(a), _) => Some(a),
                (None, Some(a)) => {
                    l.legacy = true;
                    Some(a)
                }
                _ => None,
            };
            if let Some(a) = list {
                for s in a.iter().filter_map(|s| s.as_str()).flat_map(renamed) {
                    if !s.is_empty() && !l.order.iter().any(|p| p == s) {
                        l.order.push(s.to_string());
                    }
                }
            }
            l.legacy &= !l.order.is_empty();
            l
        }

        /// `section_dock::Layout::from_stored` of test.7 (order part).
        pub fn from_stored(panel: &str, all: &Value) -> Layout {
            let mut l = from_value(all.get(panel).unwrap_or(&Value::Null));
            if panel == "darkroom-print" {
                if let Some(old) = all.get(FORMER_BORDER_TRAY) {
                    let o = from_value(old);
                    if !o.order.is_empty() {
                        l.legacy |= o.legacy || l.order.is_empty();
                    }
                    for k in o.order {
                        if !l.order.contains(&k) {
                            l.order.push(k);
                        }
                    }
                }
            }
            l
        }
    }

    /// Present sets of a tray: what different photos show (subsequences of the former code order, the order the
    /// reading of test.7 saw them in).
    fn present_sets(tray: &str) -> Vec<Vec<String>> {
        let all = former_default_order(tray);
        let n = all.len();
        let mut out = vec![all.clone()];
        // drop each section on its own, and every 2nd / 3rd
        for i in 0..n {
            out.push(all.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, k)| k.clone()).collect());
        }
        for m in [2, 3] {
            for r in 0..m {
                out.push(all.iter().enumerate().filter(|(j, _)| j % m != r).map(|(_, k)| k.clone()).collect());
            }
        }
        out
    }

    /// The trays as stored by the users of 1.7, 1.8.0-test.6 and test.7 (from the QA data of test.7,
    /// `graineo-testdata/kartenfuellung`) and hand-made ones in the format of 1.7.
    fn golden() -> Vec<(&'static str, Value)> {
        vec![
            (
                "1.7 pinned, old keys, a field",
                json!({ "sectionLayout": { "edit": { "pinned": ["basic", "noise"], "floating": [{ "section": "details", "x": -340.0, "y": 120.0, "collapsed": true }] } } }),
            ),
            ("1.7 nothing stored", json!({})),
            (
                "1.7 darkroom border",
                json!({ "sectionLayout": { "darkroom-print": { "pinned": ["abzug"], "floating": [] }, "darkroom-border": { "pinned": ["rand_rahmen"], "floating": [{ "section": "rand_rahmen", "x": 10.0, "y": 20.0 }] } }, "panelZones": { "v": 1, "darkroom": { "left": { "w": 3.0, "zones": [{ "w": 2.0, "items": ["darkroom-border/rand_rahmen"] }] } } } }),
            ),
            (
                "1.7 border only, print free",
                json!({ "sectionLayout": { "darkroom-print": { "order": ["papier", "abzug"] }, "darkroom-border": { "order": ["rand_rahmen"] } }, "sectionLayoutVersion": 2 }),
            ),
            (
                "test.6 noise and tone equalizer left",
                json!({ "sectionLayoutVersion": 2, "sectionLayout": { "edit": { "order": ["white_balance", "sharpening", "tone", "presence", "tone_curve", "color_casts", "color_mixer", "skin_tones", "color_harmony", "color_grading", "effects", "lens", "noise", "tone_equalizer"] } }, "panelZones": { "develop": { "left": { "w": 3.0, "zones": [{ "items": ["edit/noise", "edit/tone_equalizer"], "w": 2.0 }] }, "right": { "w": 3.0, "zones": [] } }, "v": 1 } }),
            ),
            (
                "test.7 user flow",
                json!({ "sectionLayoutVersion": 2, "sectionLayout": { "edit": { "floating": [], "order": ["tone_equalizer", "white_balance", "noise", "sharpening", "tone", "presence", "tone_curve", "color_casts", "color_mixer", "skin_tones", "color_harmony", "color_grading", "effects", "lens"] }, "info": { "floating": [], "order": [] } }, "panelZones": { "develop": { "left": { "w": 3.0, "zones": [] }, "right": { "w": 3.0, "zones": [{ "items": ["edit/noise"], "w": 2.0 }] } }, "v": 1 } }),
            ),
            (
                "test.7 darkroom print",
                json!({ "sectionLayoutVersion": 2, "sectionLayout": { "darkroom-dodge": { "floating": [], "order": [] }, "darkroom-print": { "floating": [], "order": ["grad_und_papierton", "abzug", "rand_rahmen", "papier"] }, "edit": { "floating": [], "order": [] } } }),
            ),
        ]
    }

    /// What the user sees of stored tray `tray` (`all`: the stored layouts) after the update, compared with what the
    /// reading of test.7 showed (`before`, with the former code order) for the sections `present` (in the former code
    /// order): an order the user never re-sorted shows the new default order of the register; a re-sorted one keeps
    /// the order of the sections it lists, and shows exactly as before when it lists every present section (a section
    /// it does not list stands after its predecessor in the register, as always). Trays whose default order did not
    /// change show exactly as before.
    fn assert_seen_as_before(what: &str, tray: &str, all: &Value, new: &Layout, present: &[String]) {
        let old = before::from_stored(tray, all);
        let was = before::display_order(&old.order, old.legacy, present);
        let reg = registry::default_order(tray);
        let mut now_present = present.to_vec();
        now_present.sort_by_key(|k| reg.iter().position(|r| r == k));
        let got = display_order(&new.order, &now_present);
        let stored = tray_from_stored(tray, all).order;
        if follows_former_default(tray, &stored) {
            assert_eq!(got, now_present, "{what}: tray {tray} never re-sorted: the new default order");
        } else if former_default_order(tray) == reg || present.iter().all(|k| stored.contains(k)) {
            assert_eq!(got, was, "{what}: tray {tray}, present {present:?}");
        } else {
            let listed = |d: &[String]| d.iter().filter(|k| stored.contains(k)).cloned().collect::<Vec<_>>();
            assert_eq!(listed(&got), listed(&was), "{what}: tray {tray}, present {present:?}: the user's order");
        }
    }

    /// The display order of every stored tray, for every set of sections a photo may show, is the one the reading of
    /// test.7 gave (`display_order` with its `legacy` flag before the first draw wrote it out), up to the new default
    /// order of the Edit tray ([`assert_seen_as_before`]).
    #[test]
    fn stored_layouts_show_the_same_order_as_before() {
        for (name, v) in golden() {
            let l = load_json(v.clone());
            let all = v.get(LAYOUT_KEY).cloned().unwrap_or(Value::Null);
            for tray in registry::TRAYS.iter().map(|t| t.name) {
                for present in present_sets(tray) {
                    assert_seen_as_before(name, tray, &all, &l.state.tray(tray), &present);
                }
            }
        }
    }

    /// The same with random stored layouts (2 000): orders and pinned lists of random keys of the register in random
    /// order, with old and unknown keys, with and without the former border tray.
    #[test]
    fn random_stored_layouts_show_the_same_order_as_before() {
        let mut r = 0x5eed_0f_1a7e_57u64 | 1;
        let mut next = move |n: usize| {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            (r % n.max(1) as u64) as usize
        };
        let trays = ["edit", "info", "darkroom-print", "darkroom-dodge", "sensor"];
        for n in 0..2_000 {
            let mut all = serde_json::Map::new();
            for tray in trays.iter().chain([&FORMER_BORDER_TRAY]) {
                if next(3) == 0 {
                    continue;
                }
                let mut pool = former_default_order(if *tray == FORMER_BORDER_TRAY { "darkroom-print" } else { tray });
                pool.extend(["basic", "details", "farbtonung", "unknown_one", ""].map(String::from));
                let mut list = Vec::new();
                for _ in 0..next(pool.len() + 2) {
                    list.push(pool[next(pool.len())].clone());
                }
                let kind = if next(2) == 0 { "order" } else { "pinned" };
                all.insert(tray.to_string(), json!({ kind: list, "floating": [] }));
            }
            let all = Value::Object(all);
            let loaded = load_json(json!({ "sectionLayout": all.clone(), "sectionLayoutVersion": 2 }));
            for tray in trays {
                for present in present_sets(tray) {
                    assert_seen_as_before(&format!("{n}: stored {all}"), tray, &all, &loaded.state.tray(tray), &present);
                }
            }
        }
    }

    #[test]
    fn golden_layouts_by_hand() {
        develop::experimental::with(&["atmosphere"], golden_layouts_by_hand_all)
    }

    fn golden_layouts_by_hand_all() {
        let g = golden();
        let l = load_json(g[0].1.clone());
        let edit = l.state.tray("edit");
        assert_eq!(&edit.order[..4], &keys(&["white_balance", "tone", "noise", "favorites"]), "pinned first, then the register's order");
        // a section added after the stored layout (atmosphere, 1.11) is placed by `display_order`, not stored
        assert_eq!(edit.order.len(), registry::default_order("edit").len() - 1);
        assert_eq!(edit.floating, vec![Floating { section: "sharpening".into(), offset: Some([-340.0, 120.0]), height: None }]);
        assert_eq!(l.state.open.get("edit/sharpening"), Some(&false), "the field was collapsed: its section is closed");
        assert!(l.outdated);
        assert_eq!(l.opened, keys(&["edit/white_balance", "edit/tone", "edit/noise"]));
        assert_eq!(l.state.open.get("edit/noise"), Some(&true));
        // nothing stored (1.7 without changes): white balance, tone, presence were pinned by default
        let l = load_json(g[1].1.clone());
        assert_eq!(l.opened, keys(&["edit/white_balance", "edit/tone", "edit/presence"]));
        assert!(l.state.trays.is_empty());
        assert!(l.state.arrows, "carets on by default");
        // the former border tray
        let l = load_json(g[2].1.clone());
        let p = l.state.tray("darkroom-print");
        assert_eq!(p.order, keys(&["abzug", "rand_rahmen", "papier", "grad_und_papierton"]));
        assert_eq!(p.floating("rand_rahmen").and_then(|f| f.offset), Some([10.0, 20.0]));
        assert_eq!(l.state.arrangement(View::Darkroom).left.zones[0].items, keys(&["darkroom-print/rand_rahmen"]));
        assert!(!l.state.trays.contains_key(FORMER_BORDER_TRAY));
        // test.6: version 2, nothing opened again
        let l = load_json(g[4].1.clone());
        assert!(l.opened.is_empty());
        assert_eq!(l.state.arrangement(View::Develop).left.zones[0].items, keys(&["edit/noise", "edit/tone_equalizer"]));
    }

    #[test]
    fn broken_and_missing_values_give_defaults() {
        for v in [
            json!({ "sectionLayout": 7, "panelZones": "x", "sectionOpen": [1], "sectionSolo": "yes", "sliderFavorites": { "a": 1 } }),
            json!({ "sectionLayout": { "edit": { "order": [1, null, "", "tone", "tone"], "floating": [{ "section": "" }, { "x": 1 }, { "section": "tone", "x": "a", "h": -3 }] } }, "panelZones": { "v": 2, "develop": {} } }),
            json!({ "panelZones": { "v": 1, "develop": { "left": { "w": -1, "zones": [{ "w": 1e9, "items": ["edit/noise", "edit/noise", "sensor/ansicht", 5] }, { "items": ["edit/tone"] }] } } } }),
        ] {
            let l = load_json(v.clone());
            l.state.check_invariants().unwrap_or_else(|e| panic!("{e} for {v}"));
        }
        // (version 5: an order of the Edit tray is not cleared as following the former default)
        let l = load_json(json!({ "sectionLayoutVersion": 5, "sectionLayout": { "edit": { "order": [1, null, "", "tone", "tone"], "floating": [{ "section": "tone", "x": "a", "h": -3 }] } } }));
        assert_eq!(l.state.tray("edit").order, keys(&["tone"]));
        assert_eq!(l.state.tray("edit").floating, vec![Floating { section: "tone".into(), offset: None, height: None }]);
        let l = load_json(json!({ "panelZones": { "v": 1, "develop": { "left": { "w": -1, "zones": [{ "w": 1e9, "items": ["edit/noise", "edit/noise", "sensor/ansicht"] }, { "items": ["edit/tone"] }] } } } }));
        let a = l.state.arrangement(View::Develop);
        assert_eq!(a.left.home_w, HOME_W);
        assert_eq!(a.left.zones, vec![Zone { w: ZONE_W, items: keys(&["edit/noise"]) }], "one further zone at most");
    }

    #[test]
    fn writing_keeps_the_format_and_other_stored_trays() {
        let mut s = SectionsState::default();
        s.apply(Command::MoveBefore { tray: "edit".into(), key: "noise".into(), before: Some("tone".into()), present: registry::default_order("edit") });
        s.apply(Command::Float { view: View::Develop, tray: "edit".into(), key: "lens".into(), offset: Some([-312.34, 40.06]) });
        s.apply(Command::ResizeField { tray: "edit".into(), key: "lens".into(), height: Some(240.4) });
        let base = json!({ "info": { "order": ["rating"], "floating": [] }, "presets": { "order": ["history"], "floating": [] }, "darkroom-border": { "pinned": ["rand_rahmen"] } });
        let v = layouts_value(&s, base, ["edit".to_string()].iter());
        assert_eq!(v["info"], json!({ "order": ["rating"], "floating": [] }), "other trays stay");
        assert!(v.get("presets").is_none(), "the former tray Presets (gone in 1.9.4) is not kept");
        let f = &v["edit"]["floating"][0];
        assert_eq!((f["section"].as_str(), f.get("collapsed"), f["h"].as_f64()), (Some("lens"), None, Some(240.0)), "no open state of its own");
        // positions to a tenth of a point
        assert!((f["x"].as_f64().unwrap() + 312.3).abs() < 1e-4 && (f["y"].as_f64().unwrap() - 40.1).abs() < 1e-4, "{f}");
        assert!(v["edit"].get("pinned").is_none());
        s.apply(Command::MoveToZone { view: View::Print, item: "darkroom-dodge/abwedeln_nachbelichten".into(), target: Target::NewZone(Side::Left) });
        let z = zones_value(&s, json!({ "v": 1, "library": { "left": { "w": 3.0, "zones": [] } } }), [View::Print].iter());
        assert_eq!(z["v"], json!(1));
        assert_eq!(z["library"], json!({ "left": { "w": 3.0, "zones": [] } }));
        assert_eq!(z["print"]["left"]["zones"][0]["items"], json!(["darkroom-dodge/abwedeln_nachbelichten"]));
    }

    // ---- formerly in section_dock (1.8.0-test.7)

    #[test]
    fn the_former_border_tray_joins_the_print_tray() {
        let all = json!({
            "darkroom-print": {"pinned": ["abzug"], "floating": []},
            "darkroom-border": {"pinned": ["rand_rahmen"], "floating": [{"section": "rand_rahmen", "x": 10.0, "y": 20.0}]}
        });
        let l = tray_from_stored("darkroom-print", &all);
        // pinned: first, the others below them in code order
        assert_eq!(l.order, keys(&["abzug", "rand_rahmen", "papier", "grad_und_papierton"]));
        assert_eq!(l.floating("rand_rahmen").and_then(|f| f.offset), Some([10.0, 20.0]));
        assert_eq!(tray_from_stored("darkroom-negative", &all), Layout::default());
    }

    /// The right tray Presets is gone (1.9.4): its stored layout and its zone items are read without error and left out,
    /// everything else stays.
    #[test]
    fn the_former_presets_tray_is_dropped_when_loading() {
        let l = load_json(json!({
            "sectionLayoutVersion": LAYOUT_VERSION,
            "sectionLayout": { "presets": { "order": ["history"], "floating": [{ "section": "history", "x": 1.0, "y": 2.0 }] }, "info": { "order": ["rating"], "floating": [] } },
            "panelZones": { "v": 1, "develop": { "right": { "w": 3.0, "zones": [{ "items": ["presets/history", "edit/noise"], "w": 2.0 }] } } }
        }));
        assert!(!l.state.trays.contains_key("presets"));
        assert!(l.state.trays.contains_key("info"));
        assert_eq!(l.state.arrangement(View::Develop).right.zones, vec![Zone { w: 2.0, items: keys(&["edit/noise"]) }]);
    }

    #[test]
    fn old_keys_are_rewritten_when_loading() {
        let v = json!({
            "pinned": ["basic", "grundeinstellungen", "presence"],
            "floating": [
                { "section": "basic", "x": 10.0, "y": 20.0 },
                { "section": "details", "collapsed": true },
                { "section": "farbstiche" },
                { "section": "s_w_mischung_sensorschichten" },
                { "section": "color_casts" },
                { "section": "" },
                { "x": 5.0 },
            ]
        });
        let (l, legacy) = tray_from_value(&v);
        assert!(legacy);
        assert_eq!(l.order, keys(&["white_balance", "tone", "presence"]));
        let floating: Vec<&str> = l.floating.iter().map(|f| f.section.as_str()).collect();
        // a split section floats as its first part, duplicates and entries without a key drop out
        assert_eq!(floating, vec!["white_balance", "sharpening", "color_casts", "bw_layer_mix"]);
        assert_eq!(l.floating[0].offset, Some([10.0, 20.0]));
        assert_eq!(field_open_states(&json!({ "edit": v.clone() })), vec![("edit/sharpening".to_string(), false)], "collapsed (only where stored)");
        // the current titles still map to the stored keys
        assert_eq!(registry::key_of("Ausgebrannte Lichter"), "color_casts");
        assert_eq!(registry::key_of("Farbtonung"), "color_grading");
        assert_eq!(renamed(&registry::key_of("Color Grading")), vec!["color_grading"]);
        // written back with the new keys only, as a full order
        let (again, legacy) = tray_from_value(&tray_to_value(&l));
        assert_eq!(again, l);
        assert!(!legacy);
        assert!(tray_to_value(&l).get("pinned").is_none());
    }

    #[test]
    fn a_pinned_layout_of_1_7_looks_the_same() {
        // pinned lens and tone: first, the rest below in code order (as in 1.7)
        let all = json!({ "edit": {"pinned": ["lens", "tone"], "floating": []} });
        let l = tray_from_stored("edit", &all);
        let code = keys(&["white_balance", "tone", "presence", "effects", "lens"]);
        assert_eq!(display_order(&l.order, &code), keys(&["lens", "tone", "white_balance", "presence", "effects"]));
        assert!(tray_to_value(&l).get("order").is_some());
        // the former pinned ones are set open once (and Edit's defaults when Edit had nothing stored)
        let all = json!({"edit": {"pinned": ["basic"]}, "darkroom-border": {"pinned": ["rand_rahmen"]}, "info": {"order": ["rating"]}});
        let mut got = formerly_pinned(&all);
        got.sort();
        assert_eq!(got, keys(&["darkroom-print/rand_rahmen", "edit/tone", "edit/white_balance"]));
        assert_eq!(formerly_pinned(&json!({})), keys(&["edit/white_balance", "edit/tone", "edit/presence"]));
        // version 2 or later: nothing is opened again
        assert!(load_json(json!({ "sectionLayoutVersion": 2, "sectionLayout": all })).opened.is_empty());
    }

    #[test]
    fn a_field_collapsed_before_version_4_closes_its_section_once() {
        let layouts = json!({
            "edit": { "order": [], "floating": [{ "section": "lens", "collapsed": true }, { "section": "tone", "collapsed": false }, { "section": "noise" }] },
            "darkroom-border": { "floating": [{ "section": "rand_rahmen", "collapsed": true }] }
        });
        let l = load_json(json!({ "sectionLayoutVersion": 3, "sectionLayout": layouts.clone(), "sectionOpen": { "edit/lens": true, "edit/noise": false } }));
        assert!(l.outdated);
        assert_eq!(l.state.open.get("edit/lens"), Some(&false), "the field's state wins");
        assert_eq!(l.state.open.get("edit/tone"), Some(&true));
        assert_eq!(l.state.open.get("edit/noise"), Some(&false), "no collapsed stored: the section's own state");
        assert_eq!(l.state.open.get("darkroom-print/rand_rahmen"), Some(&false));
        // written back (version 4): the fields have no state of their own any more, the open state stays
        let back: std::collections::HashMap<&str, Value> = save(&l.state).into_iter().collect();
        assert!(back["sectionLayout"]["edit"]["floating"].as_array().unwrap().iter().all(|f| f.get("collapsed").is_none()));
        assert_eq!(back["sectionLayoutVersion"], json!(LAYOUT_VERSION));
        // version 4 and later: a stray `collapsed` is not read again
        let l = load_json(json!({ "sectionLayoutVersion": LAYOUT_VERSION, "sectionLayout": layouts, "sectionOpen": { "edit/lens": true } }));
        assert_eq!(l.state.open.get("edit/lens"), Some(&true));
        assert!(!l.outdated);
    }

    #[test]
    fn the_layout_survives_old_missing_and_broken_values() {
        // nothing stored: the code order
        assert_eq!(tray_from_value(&Value::Null).0, Layout::default());
        assert!(tray_from_value(&json!("kaputt")).0.order.is_empty());
        // wrong types are left out, duplicates dropped, the rest kept
        let v = json!({
            "pinned": ["effects", 3, "effects", "", "basic"],
            "floating": [{"section": "details", "x": -20.5, "y": 12}, {"section": 7}, {"x": 1}, {"section": "lens", "x": "a", "collapsed": true}, {"section": "details"}]
        });
        let (l, legacy) = tray_from_value(&v);
        assert!(legacy);
        // split sections (1.7): a stored `basic` becomes white balance and tone, a floating `details` floats as
        // sharpening
        assert_eq!(l.order, keys(&["effects", "white_balance", "tone"]));
        assert_eq!(l.floating, vec![
            Floating { section: "sharpening".into(), offset: Some([-20.5, 12.0]), height: None },
            Floating { section: "lens".into(), offset: None, height: None },
        ]);
        // what is written is read back the same
        assert_eq!(tray_from_value(&tray_to_value(&l)).0, l);
        // no order stored at all: the code order
        assert!(tray_from_value(&json!({"floating": []})).0.order.is_empty());
        let (empty, legacy) = tray_from_value(&json!({"pinned": []}));
        assert!(empty.order.is_empty() && !legacy);
    }

    /// The Edit tray's new default order (version 5): an order the user never re-sorted shows the new default after
    /// the update, a re-sorted one stays; zones and fields stay where they are; done once.
    #[test]
    fn the_edit_tray_gets_the_new_default_order_unless_the_user_re_sorted_it() {
        let new_default = registry::default_order("edit");
        let old_default: Vec<String> = keys(EDIT_ORDER_BEFORE_1_8);
        let without = |drop: &[&str]| old_default.iter().filter(|k| !drop.contains(&k.as_str())).cloned().collect::<Vec<String>>();
        let edit = |order: Vec<String>| json!({ "sectionLayoutVersion": 4, "sectionLayout": { "edit": { "order": order, "floating": [] } } });
        let test6f = keys(&["white_balance", "sharpening", "tone", "presence", "tone_curve", "color_casts", "color_mixer", "skin_tones", "color_harmony", "color_grading", "effects", "lens", "noise", "tone_equalizer"]);
        let swapped = {
            let mut o = old_default.clone();
            o.swap(1, 2);
            o
        };
        // (case, stored settings, expected order of the Edit tray after loading)
        let cases: Vec<(&str, Value, Vec<String>)> = vec![
            ("old default, full", edit(old_default.clone()), vec![]),
            // written before the favourites, the tone equalizer, skin tones and harmony existed (sections added later
            // were only appended by the reading)
            ("old default, an earlier version", edit(without(&["favorites", "tone_equalizer", "skin_tones", "color_harmony"])), vec![]),
            ("old default, written with a Fuji photo in colour", edit(without(&["bw_layer_mix", "layer_mixer"])), vec![]),
            ("old default, written in black & white", edit(without(&["color_mixer", "skin_tones", "color_harmony", "layer_mixer"])), vec![]),
            ("start layout of 1.7, pinned", json!({ "sectionLayout": { "edit": { "pinned": ["white_balance", "tone", "presence"] } } }), vec![]),
            ("start layout of 1.7 as test.1 to test.9 wrote it", edit(keys(EDIT_START_OF_1_7)), vec![]),
            ("old default and a key of a newer version", edit([old_default.clone(), keys(&["future_section"])].concat()), keys(&["future_section"])),
            ("re-sorted (test.6)", edit(test6f.clone()), test6f.clone()),
            ("re-sorted, two swapped", edit(swapped.clone()), swapped.clone()),
            ("re-sorted, favourites at the end", edit([without(&["favorites"]), keys(&["favorites"])].concat()), [without(&["favorites"]), keys(&["favorites"])].concat()),
            ("1.7 pinned by the user", json!({ "sectionLayout": { "edit": { "pinned": ["lens", "tone"] } } }), materialize_pinned("edit", &keys(&["lens", "tone"]))),
            ("an empty order", edit(vec![]), vec![]),
            // version 5: done once, a stored order is the user's
            ("version 5", json!({ "sectionLayoutVersion": 5, "sectionLayout": { "edit": { "order": old_default.clone() } } }), old_default.clone()),
        ];
        for (name, v, want) in cases {
            let l = load_json(v);
            assert_eq!(l.state.tray("edit").order, want, "{name}");
            l.state.check_invariants().unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        // shown: the new default for every photo
        let shown = |v: Value, present: &[String]| display_order(&load_json(v).state.tray("edit").order, present);
        assert_eq!(shown(edit(old_default.clone()), &new_default), new_default);
        let bw: Vec<String> = without(&["color_mixer", "skin_tones", "color_harmony", "layer_mixer"]);
        let bw_now: Vec<String> = new_default.iter().filter(|k| bw.contains(k)).cloned().collect();
        assert_eq!(
            shown(edit(bw.clone()), &bw_now),
            keys(&["favorites", "white_balance", "tone", "presence", "tone_curve", "tone_equalizer", "bw_layer_mix", "color_grading", "sharpening", "noise", "lens", "color_casts", "effects"]),
            "black & white: the B&W mix at the place of the colour mixer"
        );
        // nothing stored: no tray, the register's order
        let l = load_json(json!({}));
        assert!(l.state.trays.is_empty());
        assert_eq!(display_order(&l.state.tray("edit").order, &new_default), new_default);
        // zones and fields stay where they are, only the order changes
        let v = json!({
            "sectionLayoutVersion": 4,
            "sectionLayout": { "edit": { "order": old_default.clone(), "floating": [{ "section": "lens", "x": -300.0, "y": 80.0 }] } },
            "panelZones": { "v": 1, "develop": { "left": { "w": 3.0, "zones": [{ "w": 2.0, "items": ["edit/noise", "edit/tone_equalizer"] }] }, "right": { "w": 3.0, "zones": [] } } }
        });
        let l = load_json(v.clone());
        assert!(l.outdated, "written back once");
        let e = l.state.tray("edit");
        assert!(e.order.is_empty());
        assert_eq!(e.floating, vec![Floating { section: "lens".into(), offset: Some([-300.0, 80.0]), height: None }]);
        assert_eq!(l.state.arrangement(View::Develop).left.zones[0].items, keys(&["edit/noise", "edit/tone_equalizer"]));
        let tray_now: Vec<String> = new_default.iter().filter(|k| !["lens", "noise", "tone_equalizer"].contains(&k.as_str())).cloned().collect();
        assert_eq!(l.state.shown(View::Develop, "edit", &new_default), tray_now);
        // a re-sorted order with zones: all of it stays
        let mut v = v;
        v["sectionLayout"]["edit"]["order"] = json!(test6f);
        let l = load_json(v);
        assert_eq!(l.state.tray("edit").order, test6f);
        assert_eq!(l.state.arrangement(View::Develop).left.zones[0].items, keys(&["edit/noise", "edit/tone_equalizer"]));
        // written and read again: nothing changes any more
        let once = load_json(json!({ "sectionLayoutVersion": 4, "sectionLayout": { "edit": { "order": old_default } } })).state;
        let again = load_json(Value::Object(save(&once).into_iter().map(|(k, v)| (k.to_string(), v)).collect())).state;
        assert_eq!(again, once);
        // other trays: their default order did not change, nothing follows a former one
        assert!(!follows_former_default("info", &registry::default_order("info")));
        assert_eq!(former_default_order("info"), registry::default_order("info"));
    }

    /// The former default order of the Edit tray holds the same sections as the register (only their order changed).
    #[test]
    fn the_former_edit_order_has_the_registered_sections() {
        let mut a = keys(EDIT_ORDER_BEFORE_1_8);
        // sections added after 1.8 have no place in the former orders (they follow the register's order)
        let mut b = registry::default_order("edit");
        b.retain(|k| k != "atmosphere");
        let mut c = keys(EDIT_START_OF_1_7);
        a.sort();
        b.sort();
        c.sort();
        assert_eq!(a, b);
        assert_eq!(c, b);
        assert_eq!(materialize_pinned("edit", &keys(&["white_balance", "tone", "presence"])), keys(EDIT_START_OF_1_7));
    }

    /// I6: what is written reads back the same (up to the rounding of positions and weights when written), and
    /// written again it is identical; for random states from command sequences.
    #[test]
    fn saved_states_load_back_the_same() {
        let mut r = 0x1234_5678_9abc_def1u64;
        let mut next = move || {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            r
        };
        let trays = ["edit", "info", "darkroom-print", "darkroom-dodge"];
        for n in 0..500 {
            let mut s = SectionsState::default();
            for _ in 0..(next() % 60) {
                let tray = trays[(next() % trays.len() as u64) as usize];
                let reg = registry::default_order(tray);
                let key = reg[(next() % reg.len() as u64) as usize].clone();
                let view = View::ALL[(next() % 4) as usize];
                let side = if next() % 2 == 0 { Side::Left } else { Side::Right };
                let c = match next() % 8 {
                    0 => Command::MoveBefore { tray: tray.into(), key, before: reg.get((next() % 30) as usize).cloned(), present: reg.clone() },
                    1 => Command::MoveToZone { view, item: item(tray, &key), target: if next() % 2 == 0 { Target::NewZone(side) } else { Target::Zone { side, zone: 1, index: (next() % 4) as usize } } },
                    2 => Command::Float { view, tray: tray.into(), key, offset: Some([(next() % 1000) as f32 * -0.37, (next() % 900) as f32 * 0.91]) },
                    3 => Command::ResizeField { tray: tray.into(), key, height: Some(36.0 + (next() % 800) as f32 * 0.77) },
                    4 => Command::SetOpen { key: item(tray, &key), open: next() % 2 == 0 },
                    5 => Command::SetZoneWeights { view, side, weights: vec![0.1 + (next() % 70) as f32 * 0.113, 0.1 + (next() % 70) as f32 * 0.071] },
                    6 => Command::SetFavorites((0..next() % 5).map(|i| format!("tone.{}", (i + next()) % 4)).collect()),
                    _ => Command::SetSolo(next() % 2 == 0),
                };
                s.apply(c);
            }
            let once = load_json(Value::Object(save(&s).into_iter().map(|(k, v)| (k.to_string(), v)).collect())).state;
            let twice = load_json(Value::Object(save(&once).into_iter().map(|(k, v)| (k.to_string(), v)).collect())).state;
            assert_eq!(twice, once, "{n}: written again it is identical");
            // up to rounding the same as before
            assert_eq!(once.open, s.open, "{n}");
            assert_eq!(once.favorites, s.favorites, "{n}");
            assert_eq!(once.solo, s.solo, "{n}");
            for (t, l) in &s.trays {
                let m = once.tray(t);
                assert_eq!(m.order, l.order, "{n} {t}");
                assert_eq!(m.floating.len(), l.floating.len(), "{n} {t}");
                for (a, b) in m.floating.iter().zip(&l.floating) {
                    assert_eq!(a.section, b.section);
                    assert!(a.offset.zip(b.offset).is_none_or(|(a, b)| (a[0] - b[0]).abs() < 0.06 && (a[1] - b[1]).abs() < 0.06), "{n}: {a:?} {b:?}");
                    assert!(a.height.zip(b.height).is_none_or(|(a, b)| (a - b).abs() <= 0.5), "{n}: {a:?} {b:?}");
                }
            }
            for (v, a) in &s.zones {
                let b = once.arrangement(*v);
                for side in [Side::Left, Side::Right] {
                    let (x, y) = (a.side(side), b.side(side));
                    assert_eq!(x.zones.iter().map(|z| &z.items).collect::<Vec<_>>(), y.zones.iter().map(|z| &z.items).collect::<Vec<_>>(), "{n}");
                    for (p, q) in x.weights().iter().zip(y.weights()) {
                        assert!((p - q).abs() < 0.001, "{n}: weights {p} {q}");
                    }
                }
            }
        }
    }
}
