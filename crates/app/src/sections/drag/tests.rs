//! Table tests of the drag (no egui): every source (tray, zone, field; sections open and closed) over every kind of
//! target (upper and lower half of every card, the gap, the fill, a zone, a new zone, a side that has its maximum of
//! zones, the photo, a panel that takes nothing) with every event (move, let go, Escape, focus lost). After letting go
//! the commands are applied to a model: its invariants hold and the section lies where the target said.

use super::*;
use crate::sections::model::{Place, SectionsState, Zone, ZONE_W};

const TRAY: &str = "edit";
const KEYS: [&str; 5] = ["white_balance", "tone", "presence", "tone_curve", "noise"];
/// the right panel (home zone, a tray) and the drop field "Neuer Bereich" below it
const HOME: Rect = Rect { min: Pos2 { x: 1000.0, y: 46.0 }, max: Pos2 { x: 1300.0, y: 850.0 } };
const NEW_RIGHT: Rect = Rect { min: Pos2 { x: 1000.0, y: 856.0 }, max: Pos2 { x: 1300.0, y: 894.0 } };
/// the left panel: its home zone (no tray), a second zone below it, a drop field inside the home zone (that side has
/// its maximum of zones already)
const LEFT_HOME: Rect = Rect { min: Pos2 { x: 6.0, y: 46.0 }, max: Pos2 { x: 280.0, y: 500.0 } };
const LEFT_ZONE: Rect = Rect { min: Pos2 { x: 6.0, y: 506.0 }, max: Pos2 { x: 280.0, y: 894.0 } };
const NEW_LEFT: Rect = Rect { min: Pos2 { x: 6.0, y: 460.0 }, max: Pos2 { x: 280.0, y: 498.0 } };
const ANCHORS: Anchors = Anchors { stack_x: 714.0, top: 46.0, photo_left: 290.0, w: 280.0 };
const BOUNDS: Rect = Rect { min: Pos2 { x: 6.0, y: 46.0 }, max: Pos2 { x: 1294.0, y: 894.0 } };
const FIELD: Rect = Rect { min: Pos2 { x: 400.0, y: 200.0 }, max: Pos2 { x: 680.0, y: 400.0 } };

#[derive(Clone, Copy, Debug, PartialEq)]
enum Src {
    Tray,
    Zone,
    Field,
}

/// The held key per source: `tone` in the tray, `noise` in the left zone, `presence` as a floating field.
fn held_key(s: Src) -> &'static str {
    match s {
        Src::Tray => "tone",
        Src::Zone => "noise",
        Src::Field => "presence",
    }
}

/// A model where the held section lies where the source says.
fn model(s: Src) -> SectionsState {
    let mut m = SectionsState::default();
    m.tray_mut(TRAY).order = KEYS.iter().map(|k| k.to_string()).collect();
    m.arrangement_mut(View::Develop).left.zones.push(Zone { w: ZONE_W, items: vec!["edit/noise".into(), "edit/sharpening".into()] });
    if s == Src::Field {
        m.tray_mut(TRAY).detach("presence");
        m.tray_mut(TRAY).floating[0].offset = Some([FIELD.left() - ANCHORS.stack_x, FIELD.top() - ANCHORS.top]);
    }
    m.check_invariants().expect("start");
    m
}

/// Head height: sections open (a body below) or closed.
fn card_h(open: bool) -> f32 {
    if open {
        150.0
    } else {
        34.0
    }
}

/// The geometry drawn last frame for `s`: the tray's docked sections (the held one's box closed, a gap opened before
/// `tone_curve`), the zone with its two sections, the drop fields, the field.
fn hitmap(s: Src, open: bool) -> HitMap {
    let m = model(s);
    let h = card_h(open);
    let mut slots = Vec::new();
    let mut y = 50.0;
    for k in KEYS {
        if m.place_of(View::Develop, TRAY, k) != Place::Tray {
            continue;
        }
        if k == "tone_curve" {
            // the gap opened while held
            y += 34.0;
        }
        let hh = if s == Src::Tray && k == held_key(s) { 0.0 } else { h };
        slots.push((k.to_string(), Rect::from_min_size(egui::pos2(1006.0, y), egui::vec2(288.0, hh))));
        y += hh + if hh > 0.0 { 6.0 } else { 0.0 };
    }
    let tray = TrayHit { tray: TRAY.into(), rect: Some(Rect::from_min_max(egui::pos2(1006.0, 50.0), egui::pos2(1294.0, y))), slots, code: KEYS.iter().map(|k| k.to_string()).chain(["sharpening".to_string()]).collect() };
    let zone_items = vec![("edit/noise".to_string(), Rect::from_min_size(egui::pos2(6.0, 506.0), egui::vec2(274.0, h))), ("edit/sharpening".to_string(), Rect::from_min_size(egui::pos2(6.0, 512.0 + h), egui::vec2(274.0, h)))];
    HitMap {
        view: Some(View::Develop),
        arrangement: m.arrangement(View::Develop),
        trays: vec![tray],
        zones: vec![ZoneHit { side: Side::Left, index: 1, surface: LEFT_ZONE, inner: LEFT_ZONE, items: zone_items }],
        tool_rails: vec![],
        homes: vec![HOME],
        panels: vec![HOME, LEFT_HOME, LEFT_ZONE],
        new_zones: vec![(Side::Right, NEW_RIGHT), (Side::Left, NEW_LEFT)],
        fields: if s == Src::Field { vec![(TRAY.into(), "presence".into(), FIELD)] } else { vec![] },
        anchors: Some(ANCHORS),
        bounds: Some(BOUNDS),
        lists: vec![],
    }
}

/// The held section and where it was pressed (24 pt into its header).
fn held(s: Src, hit: &HitMap) -> (Held, Pos2) {
    let key = held_key(s);
    let head = match s {
        Src::Tray => Rect::from_min_size(egui::pos2(1006.0, 90.0), egui::vec2(288.0, 30.0)),
        Src::Zone => Rect::from_min_size(hit.zones[0].items[0].1.min, egui::vec2(274.0, 30.0)),
        Src::Field => Rect::from_min_size(FIELD.min, egui::vec2(280.0, FLOAT_HEAD_H)),
    };
    let source = match s {
        Src::Tray => Source::Tray,
        Src::Zone => Source::Zone,
        Src::Field => Source::Field { start: FIELD.min },
    };
    (Held { tray: TRAY.into(), key: key.into(), source, title: key.into(), head }, head.min + egui::vec2(24.0, 12.0))
}

/// What a place on screen is, and what letting go there must do.
#[derive(Clone, Debug, PartialEq)]
enum Expect {
    /// in the tray before this section (None: the end)
    Before(Option<String>),
    ZoneAt(usize),
    NewZoneRight,
    Photo,
    Nothing,
}

/// Every place to test for `s`: (name, point, expectation).
fn places(s: Src, hit: &HitMap) -> Vec<(String, Pos2, Expect)> {
    let key = held_key(s);
    let others: Vec<(String, Rect)> = hit.trays[0].slots.iter().filter(|(k, _)| k != key).cloned().collect();
    let mut v = Vec::new();
    for (i, (k, r)) in others.iter().enumerate() {
        let next = others.get(i + 1).map(|o| o.0.clone());
        v.push((format!("upper half of {k}"), egui::pos2(r.center().x, r.top() + r.height() * 0.25), Expect::Before(Some(k.clone()))));
        v.push((format!("lower half of {k}"), egui::pos2(r.center().x, r.top() + r.height() * 0.75), Expect::Before(next)));
    }
    if let Some((k, r)) = others.iter().find(|(k, _)| k == "tone_curve") {
        v.push(("the gap".into(), egui::pos2(r.center().x, r.top() - 17.0), Expect::Before(Some(k.clone()))));
    }
    let last = others.last().map(|o| o.1.bottom()).unwrap_or(50.0);
    v.push(("the fill".into(), egui::pos2(1150.0, last + 30.0), Expect::Before(None)));
    v.push(("the top of the zone".into(), egui::pos2(100.0, 508.0), Expect::ZoneAt(0)));
    v.push(("the bottom of the zone".into(), egui::pos2(100.0, 890.0), Expect::ZoneAt(if s == Src::Zone { 1 } else { 2 })));
    v.push(("a new zone".into(), NEW_RIGHT.center(), Expect::NewZoneRight));
    v.push(("a new zone on a full side".into(), NEW_LEFT.center(), Expect::Nothing));
    v.push(("a panel that takes nothing".into(), egui::pos2(100.0, 100.0), Expect::Nothing));
    v.push(("the photo".into(), egui::pos2(600.0, 600.0), Expect::Photo));
    v
}

/// Did `target` say what `e` expects for source `s`?
fn target_matches(s: Src, e: &Expect, t: &Target) -> bool {
    match (e, t) {
        (Expect::Before(b), Target::TrayBefore(x)) => s != Src::Zone && b == x,
        (Expect::Before(b), Target::Home(x)) => s == Src::Zone && b == x,
        (Expect::ZoneAt(i), Target::Zone { side: Side::Left, zone: 1, index }) => i == index,
        (Expect::NewZoneRight, Target::NewZone(Side::Right)) => true,
        (Expect::Photo, Target::Photo(_)) => s != Src::Field,
        (Expect::Photo, Target::FieldPlace { .. }) => s == Src::Field,
        (Expect::Nothing, Target::None) => true,
        _ => false,
    }
}

fn input(down: bool, p: Pos2, t: f64) -> Input {
    Input { down, pos: Some(p), esc: false, lost: false, now: t, force: false }
}

/// Press, move past the threshold and on to `p`: the state while held there.
fn drag_to(s: Src, open: bool, p: Pos2) -> (Drag, HitMap, Pos2) {
    let hit = hitmap(s, open);
    let (h, at) = held(s, &hit);
    let d = press(Drag::Idle, h, at, false);
    let (d, out) = step(d, &input(true, at + egui::vec2(0.0, THRESHOLD + 1.0), 1.0), &hit);
    assert!(out.commands.is_empty() && out.effects.is_empty());
    assert!(matches!(d, Drag::Dragging { .. }), "past the threshold it is dragged");
    let (d, out) = step(d, &input(true, p, 1.1), &hit);
    assert!(out.commands.is_empty(), "moving changes nothing");
    (d, hit, at)
}

#[test]
fn every_source_over_every_target_with_every_event() {
    let mut cases = 0;
    for s in [Src::Tray, Src::Zone, Src::Field] {
        for open in [false, true] {
            let hit = hitmap(s, open);
            for (name, p, e) in places(s, &hit) {
                let ctx = format!("{s:?} open {open} over {name} at {p:?}");
                // move: held there, the target is what is under the pointer
                let (d, hit, _) = drag_to(s, open, p);
                let Drag::Dragging { target, .. } = &d else { panic!("{ctx}: not dragged") };
                assert!(target_matches(s, &e, target), "{ctx}: target {target:?}, expected {e:?}");
                // Escape (button still held, or let go in the same frame) and focus lost: nothing changes
                for (esc, lost, down, want) in [(true, false, true, Drag::Cancelled), (true, false, false, Drag::Idle), (false, true, true, Drag::Idle)] {
                    let (n, out) = step(d.clone(), &Input { down, pos: Some(p), esc, lost, now: 2.0, force: false }, &hit);
                    assert_eq!(n, want, "{ctx}: esc {esc} lost {lost} down {down}");
                    assert!(out.commands.is_empty(), "{ctx}: cancelled, yet {:?}", out.commands);
                    assert!(!out.effects.iter().any(|e| matches!(e, Effect::Toggle { .. })));
                    // after the cancel nothing happens until the button is let go, then rest
                    let (n2, out2) = step(n.clone(), &input(true, egui::pos2(1150.0, 300.0), 2.1), &hit);
                    assert_eq!(n2, n, "{ctx}: moving after the cancel");
                    assert!(out2.commands.is_empty());
                    let (n3, out3) = step(n2, &input(false, egui::pos2(1150.0, 300.0), 2.2), &hit);
                    assert_eq!(n3, Drag::Idle);
                    assert!(out3.commands.is_empty() && out3.effects.is_empty(), "{ctx}: letting go after the cancel does nothing");
                }
                // let go: the commands move it where the target said, the model stays valid
                let (n, out) = step(d.clone(), &input(false, p, 2.0), &hit);
                assert_eq!(n, Drag::Idle, "{ctx}");
                let mut m = model(s);
                for c in &out.commands {
                    m.apply(c.clone());
                    m.check_invariants().unwrap_or_else(|v| panic!("{ctx}: {c:?} broke the model: {v}"));
                }
                check_result(s, &e, &m, &out, &hit, &ctx);
                cases += 1;
            }
        }
    }
    assert!(cases >= 3 * 2 * 14, "{cases} cases");
}

/// Where the held section of `s` lies after letting go over what `e` expects.
fn check_result(s: Src, e: &Expect, m: &SectionsState, out: &Out, hit: &HitMap, ctx: &str) {
    let key = held_key(s);
    let it = item(TRAY, key);
    let place = m.place_of(View::Develop, TRAY, key);
    let shown = m.shown(View::Develop, TRAY, &hit.trays[0].code);
    let start = model(s);
    match e {
        Expect::Before(b) => {
            assert_eq!(place, Place::Tray, "{ctx}: back in the tray");
            let i = shown.iter().position(|k| k == key).expect("shown");
            assert_eq!(shown.get(i + 1), b.as_ref(), "{ctx}: {shown:?}");
            assert_eq!(shown.iter().filter(|k| *k == key).count(), 1);
            assert!(out.effects.iter().any(|e| matches!(e, Effect::Settle { .. })), "{ctx}: the copy glides into place");
        }
        Expect::ZoneAt(i) => {
            assert_eq!(place, Place::Zone { side: Side::Left, zone: 1 }, "{ctx}");
            let z = &m.arrangement(View::Develop).left.zones[0].items;
            assert_eq!(z.iter().position(|x| *x == it), Some(*i), "{ctx}: {z:?}");
        }
        Expect::NewZoneRight => {
            assert_eq!(place, Place::Zone { side: Side::Right, zone: 1 }, "{ctx}");
        }
        Expect::Photo => {
            assert_eq!(place, Place::Floating, "{ctx}");
            let f = m.tray(TRAY).floating(key).cloned().expect("a field");
            let o = f.offset.expect("its own place");
            let at = egui::pos2(ANCHORS.stack_x + o[0], ANCHORS.top + o[1]);
            assert!(BOUNDS.contains(at), "{ctx}: inside the window: {at:?}");
            if s == Src::Field {
                // moved with the pointer: from 24 pt into its header at the start to the pointer
                assert!((at - (egui::pos2(600.0, 600.0) - egui::vec2(24.0, 12.0))).length() < SNAP_MAX, "{ctx}: {at:?}");
            }
            assert!(!out.effects.iter().any(|e| matches!(e, Effect::Settle { .. })), "{ctx}: no glide onto the photo");
        }
        Expect::Nothing if s == Src::Field => {
            // the field stays where it waited on the photo (it had moved a few points before it was lifted)
            assert_eq!(place, Place::Floating, "{ctx}");
            let o = m.tray(TRAY).floating(key).and_then(|f| f.offset).expect("its own place");
            let at = egui::pos2(ANCHORS.stack_x + o[0], ANCHORS.top + o[1]);
            assert!((at - FIELD.min).length() < SNAP_MAX + THRESHOLD + 2.0, "{ctx}: {at:?}");
        }
        Expect::Nothing => {
            assert_eq!(*m, start, "{ctx}: nothing changes");
        }
    }
}

/// Snapping moves a field at most this far.
const SNAP_MAX: f32 = crate::section_dock::SNAP + 0.01;

#[test]
fn a_tray_section_let_go_at_its_own_place_stores_nothing() {
    // tone held; before presence is where it is
    let hit = hitmap(Src::Tray, false);
    let p = hit.trays[0].slots.iter().find(|s| s.0 == "presence").unwrap().1;
    let (d, hit, _) = drag_to(Src::Tray, false, egui::pos2(1150.0, p.top() + 4.0));
    let (_, out) = step(d, &input(false, egui::pos2(1150.0, p.top() + 4.0), 3.0), &hit);
    assert!(out.commands.is_empty(), "{:?}", out.commands);
}

#[test]
fn a_click_toggles_a_tremble_starts_nothing_and_a_covered_click_belongs_to_the_sticky_copy() {
    for s in [Src::Tray, Src::Zone, Src::Field] {
        let hit = hitmap(s, false);
        let (h, at) = held(s, &hit);
        let d = press(Drag::Idle, h.clone(), at, false);
        let (d, out) = step(d, &input(true, at + egui::vec2(2.0, 2.0), 1.0), &hit);
        assert!(matches!(d, Drag::Pressed { .. }) && out == Out::default(), "{s:?}: a small tremble starts nothing");
        let (d, out) = step(d, &input(false, at, 1.1), &hit);
        assert_eq!(d, Drag::Idle);
        assert_eq!(out.effects, vec![Effect::Toggle { tray: TRAY.into(), key: h.key.clone() }], "{s:?}");
        assert!(out.commands.is_empty());
        // under a sticky copy: no click of its own
        let d = press(Drag::Idle, h.clone(), at, true);
        let (_, out) = step(d, &input(false, at, 1.2), &hit);
        assert!(out.effects.is_empty(), "{s:?}: the sticky copy takes that click");
        // Escape and focus lost while pressed
        let d = press(Drag::Idle, h.clone(), at, false);
        assert_eq!(step(d.clone(), &Input { esc: true, ..input(true, at, 1.3) }, &hit).0, Drag::Cancelled);
        assert_eq!(step(d, &Input { lost: true, ..input(true, at, 1.3) }, &hit).0, Drag::Idle);
    }
}

#[test]
fn a_press_while_dragging_or_cancelled_is_ignored_and_rest_stays_rest() {
    let hit = hitmap(Src::Tray, false);
    let (h, at) = held(Src::Tray, &hit);
    let (d, _, _) = drag_to(Src::Tray, false, egui::pos2(1150.0, 300.0));
    assert_eq!(press(d.clone(), h.clone(), at, false), d);
    assert_eq!(press(Drag::Cancelled, h, at, false), Drag::Cancelled);
    for i in [input(true, at, 1.0), input(false, at, 1.0), Input { esc: true, ..input(true, at, 1.0) }, Input { lost: true, ..input(false, at, 1.0) }] {
        assert_eq!(step(Drag::Idle, &i, &hit), (Drag::Idle, Out::default()));
    }
}

#[test]
fn the_header_vanishing_mid_drag_does_not_end_it() {
    // the tray is not drawn any more (another tool): the drag goes on and ends when let go
    let (d, mut hit, _) = drag_to(Src::Tray, false, egui::pos2(1150.0, 300.0));
    hit.trays.clear();
    let (d, out) = step(d, &input(true, egui::pos2(1150.0, 320.0), 2.0), &hit);
    assert!(matches!(d, Drag::Dragging { .. }) && out.commands.is_empty());
    let (d, out) = step(d, &input(false, egui::pos2(1150.0, 320.0), 2.1), &hit);
    assert_eq!(d, Drag::Idle);
    assert!(out.commands.is_empty(), "nowhere to go: {:?}", out.commands);
    // a section of a zone let go over a tray that is not drawn: back to its old place in the tray
    let (d, mut hit, _) = drag_to(Src::Zone, false, egui::pos2(1150.0, 300.0));
    hit.trays.clear();
    let (_, out) = step(d, &input(false, egui::pos2(1150.0, 300.0), 2.1), &hit);
    assert_eq!(out.commands, vec![Command::MoveToZone { view: View::Develop, item: "edit/noise".into(), target: ZoneTarget::Home }]);
}

#[test]
fn a_field_follows_on_the_photo_waits_over_a_panel_and_esc_leaves_it() {
    let hit = hitmap(Src::Field, false);
    let (h, at) = held(Src::Field, &hit);
    let (d, _) = step(press(Drag::Idle, h, at, false), &input(true, at + egui::vec2(0.0, 10.0), 1.0), &hit);
    // on the photo: caught at the stack column (within the catch distance)
    let p = egui::pos2(ANCHORS.stack_x + 24.0 - 8.0, 300.0);
    let (d, _) = step(d, &input(true, p, 1.1), &hit);
    let Drag::Dragging { target: Target::FieldPlace { at: place, in_stack }, lifted: None, .. } = &d else { panic!("{d:?}") };
    assert_eq!(place.x, ANCHORS.stack_x);
    assert!(*in_stack);
    // lifted over a panel that takes nothing: it waits where it was
    let (d, _) = step(d, &input(true, egui::pos2(100.0, 100.0), 1.2), &hit);
    let Drag::Dragging { target: Target::None, lifted: Some(_), field: Some((w, true)), .. } = &d else { panic!("{d:?}") };
    assert_eq!(w.x, ANCHORS.stack_x);
    // let go there: back into the stack where it waited
    let (_, out) = step(d.clone(), &input(false, egui::pos2(100.0, 100.0), 1.3), &hit);
    assert_eq!(out.commands, vec![Command::MoveField { tray: TRAY.into(), key: "presence".into(), offset: None }]);
    // Escape: nothing stored, the field stays where it was
    let (n, out) = step(d, &Input { esc: true, ..input(true, egui::pos2(100.0, 100.0), 1.3) }, &hit);
    assert_eq!(n, Drag::Cancelled);
    assert!(out.commands.is_empty() && out.effects.is_empty());
}

#[test]
fn the_drop_line_follows_the_drawn_slots_including_the_gap() {
    let slots: Vec<(String, Rect)> = [("a", 0.0, 30.0), ("b", 70.0, 30.0), ("c", 110.0, 30.0)].iter().map(|(k, t, h)| (k.to_string(), Rect::from_min_size(egui::pos2(0.0, *t), egui::vec2(100.0, *h)))).collect();
    assert_eq!(drop_before(&slots, "x", 10.0).as_deref(), Some("a"));
    assert_eq!(drop_before(&slots, "x", 20.0).as_deref(), Some("b"));
    // in the gap above b (30 … 70)
    assert_eq!(drop_before(&slots, "x", 50.0).as_deref(), Some("b"));
    assert_eq!(drop_before(&slots, "x", 200.0), None);
    // the held one is never a target
    assert_eq!(drop_before(&slots, "b", 80.0).as_deref(), Some("c"));
    assert_eq!(insert_index(&[100.0, 200.0, 300.0], 150.0), 1);
    assert_eq!(insert_index(&[], 10.0), 0);
}

// ---- the rows of a list (the slider favourites) -----------------------------------------------------------------

const ROWS: [&str; 5] = ["tone.exposure", "tone.contrast", "presence.dehaze", "noise.luminance", "lens.vignette"];

/// The favourites as drawn: five rows of 36 pt in the Edit tray, a hidden favourite between the second and third.
fn rows_hit() -> HitMap {
    let rows = ROWS.iter().enumerate().map(|(i, k)| (k.to_string(), Rect::from_min_size(egui::pos2(1006.0, 100.0 + 36.0 * i as f32), egui::vec2(288.0, 36.0)))).collect();
    HitMap { lists: vec![(FAVORITES_LIST.to_string(), rows)], ..hitmap(Src::Tray, true) }
}

fn rows_model() -> SectionsState {
    let mut full: Vec<String> = ROWS.iter().map(|k| k.to_string()).collect();
    full.insert(2, "sigma.only".into());
    SectionsState { favorites: full, ..SectionsState::default() }
}

fn row_held(k: &str, hit: &HitMap) -> (Held, Pos2) {
    let r = hit.lists[0].1.iter().find(|(x, _)| x == k).unwrap().1;
    (Held { tray: FAVORITES_LIST.into(), key: k.into(), source: Source::Row, title: k.into(), head: Rect::from_min_size(r.min, egui::vec2(80.0, r.height())) }, r.min + egui::vec2(20.0, 18.0))
}

/// Every row held over every place of the list (upper and lower half of every row, above the first, below the last,
/// beside the list at the same height, nowhere) with every event: the order changes as the gap said, hidden favourites
/// keep their slots, nothing else of the model changes, Escape and focus lost change nothing, a click does nothing.
#[test]
fn every_row_over_every_place_with_every_event() {
    let hit = rows_hit();
    let rows = hit.lists[0].1.clone();
    let mut cases = 0;
    for held_k in ROWS {
        let (h, at) = row_held(held_k, &hit);
        // a click: no toggle, no command
        let (d, out) = step(press(Drag::Idle, h.clone(), at, false), &input(false, at, 1.0), &hit);
        assert_eq!((d, out), (Drag::Idle, Out::default()), "{held_k}: a click on a row");
        let mut places: Vec<(String, f32, Option<String>)> = Vec::new();
        let others: Vec<&(String, Rect)> = rows.iter().filter(|(k, _)| k != held_k).collect();
        for (i, (k, r)) in others.iter().enumerate() {
            places.push((format!("upper half of {k}"), r.top() + 9.0, Some(k.clone())));
            places.push((format!("lower half of {k}"), r.bottom() - 9.0, others.get(i + 1).map(|o| o.0.clone())));
        }
        places.push(("above the list".into(), 20.0, Some(others[0].0.clone())));
        places.push(("below the list".into(), 900.0, None));
        for (name, y, before) in places {
            for x in [1150.0, 600.0] {
                let ctx = format!("{held_k} over {name} (x {x})");
                let p = egui::pos2(x, y);
                let d = press(Drag::Idle, h.clone(), at, false);
                let (d, _) = step(d, &input(true, at + egui::vec2(0.0, THRESHOLD + 1.0), 1.0), &hit);
                let (d, out) = step(d, &input(true, p, 1.1), &hit);
                assert!(out.commands.is_empty() && out.effects.is_empty(), "{ctx}: moving changes nothing");
                let Drag::Dragging { target, .. } = &d else { panic!("{ctx}: not dragged") };
                assert_eq!(*target, Target::RowBefore(before.clone()), "{ctx}");
                for (esc, lost, down) in [(true, false, true), (true, false, false), (false, true, true)] {
                    let (_, out) = step(d.clone(), &Input { down, pos: Some(p), esc, lost, now: 2.0, force: false }, &hit);
                    assert_eq!(out, Out { log: out.log.clone(), ..Out::default() }, "{ctx}: cancelled");
                }
                let (n, out) = step(d.clone(), &input(false, p, 2.0), &hit);
                assert_eq!(n, Drag::Idle);
                assert!(out.effects.is_empty(), "{ctx}: a row has no copy gliding");
                let mut m = rows_model();
                for c in &out.commands {
                    m.apply(c.clone());
                }
                m.check_invariants().unwrap_or_else(|v| panic!("{ctx}: {v}"));
                // expected: the shown ones in the new order, the hidden one in its slot
                let mut shown: Vec<String> = ROWS.iter().map(|k| k.to_string()).filter(|k| k != held_k).collect();
                let i = before.as_ref().map_or(shown.len(), |b| shown.iter().position(|k| k == b).unwrap());
                shown.insert(i, held_k.to_string());
                let mut want = shown.clone();
                want.insert(2, "sigma.only".into());
                assert_eq!(m.favorites, want, "{ctx}");
                assert_eq!(SectionsState { favorites: Vec::new(), ..m }, SectionsState::default(), "{ctx}: only the favourites change");
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 5 * (2 * 4 + 2) * 2);
}

#[test]
fn a_row_of_a_list_not_drawn_goes_nowhere() {
    let hit = rows_hit();
    let (h, at) = row_held("tone.contrast", &hit);
    let (d, _) = step(press(Drag::Idle, h, at, false), &input(true, at + egui::vec2(0.0, 30.0), 1.0), &hit);
    let empty = HitMap { lists: vec![], ..rows_hit() };
    let (d, _) = step(d, &input(true, egui::pos2(1150.0, 300.0), 1.1), &empty);
    let Drag::Dragging { target: Target::None, .. } = &d else { panic!("{d:?}") };
    let (n, out) = step(d, &input(false, egui::pos2(1150.0, 300.0), 1.2), &empty);
    assert_eq!(n, Drag::Idle);
    assert!(out.commands.is_empty() && out.effects.is_empty());
}

#[test]
fn whole_tool_drops_only_on_the_other_rail_and_can_be_cancelled() {
    let left = Rect::from_min_size(egui::pos2(5.0, 20.0), egui::vec2(48.0, 400.0));
    let right = Rect::from_min_size(egui::pos2(950.0, 20.0), egui::vec2(48.0, 400.0));
    let first = Rect::from_min_size(egui::pos2(10.0, 80.0), egui::vec2(36.0, 34.0));
    let mut hit = hitmap(Src::Tray, true);
    hit.tool_rails = vec![ToolRailHit { side: Side::Left, rect: left, tools: vec![("info".into(), first)], fixed: vec![] }, ToolRailHit { side: Side::Right, rect: right, tools: vec![], fixed: vec![] }];
    let head = Rect::from_min_size(egui::pos2(955.0, 80.0), egui::vec2(36.0, 34.0));
    let held = Held { tray: "tool".into(), key: "filmLook".into(), title: "Look".into(), source: Source::Tool { side: Side::Right, view: Some(View::Develop) }, head };
    assert_eq!(hit.target(&held, head.center(), right.center()), Target::None);
    assert_eq!(hit.target(&held, head.center(), first.center() - egui::vec2(0.0, 10.0)), Target::ToolRail { side: Side::Left, before: Some("info".into()) });
    let start = press(Drag::Idle, held.clone(), head.center(), false);
    let input = Input { down: true, pos: Some(left.center()), esc: false, lost: false, now: 1.0, force: true };
    let (dragging, _) = step(start, &input, &hit);
    let (idle, out) = step(dragging.clone(), &Input { down: false, ..input }, &hit);
    assert_eq!(idle, Drag::Idle);
    assert_eq!(out.tool_drop, Some(("filmLook".into(), Side::Left, None, Some(View::Develop))));
    let (_, out) = step(dragging.clone(), &Input { esc: true, ..input }, &hit);
    assert!(out.tool_drop.is_none());
    let mut switched = hit.clone();
    switched.view = Some(View::Library);
    let (_, out) = step(dragging, &Input { down: false, ..input }, &switched);
    assert!(out.tool_drop.is_none());
}
