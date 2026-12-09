//! "Advance after flagging" (menu Photo, toolbar below the photo; off by default, kept in `settings.json`): after a
//! rating key on a single photo the view moves on by itself. Flags, stars and colour labels have a switch each (the
//! toolbar's menu "MEHR" and the context menu of the arrow); the toolbar arrow and the shortcut switch all at once.
//!
//! - P and X go to the next photo that is still undecided (neither picked nor rejected), forward in the current sort
//!   and filter; when there is none ahead the view stays and the status line says so.
//! - U, stars 0–5 and colour labels go to the plain next photo; at the end the view stays.
//! - Only for one photo: a rating set on a multi-selection never moves the view by itself (⇧ still steps on).
//!
//! Caps Lock as a temporary switch (as some other programs do) is left out on purpose: neither egui nor winit report
//! the lock state (winit's `ModifiersState` has no caps-lock bit, egui only sees the key itself, and not at all while
//! the window is in the background), so the app could not know reliably whether it is engaged.

use std::sync::atomic::{AtomicU8, Ordering};

use crate::rating::Change;

/// Settings key (`settings.json`): `true`/`false` (all kinds, up to 1.8) or `{"flag": …, "stars": …, "label": …}`.
const KEY: &str = "autoAdvance";
/// Shortcut id (shortcuts.rs) of the switch.
pub const SHORTCUT: &str = "auto_advance";

/// What a rating key set: it decides which switch applies (issue #9: separately for flags, stars and labels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// P, X, U
    Flag,
    /// 0–5
    Stars,
    /// 6–9
    Label,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Flag, Kind::Stars, Kind::Label];

    fn bit(self) -> u8 {
        match self {
            Kind::Flag => 1,
            Kind::Stars => 2,
            Kind::Label => 4,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Kind::Flag => "flag",
            Kind::Stars => "stars",
            Kind::Label => "label",
        }
    }

    /// Menu text of the switch.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Flag => "Nach Markierung (P, X, U) weiter",
            Kind::Stars => "Nach Sternen weiter",
            Kind::Label => "Nach Farbetikett weiter",
        }
    }

    pub fn of(c: Change) -> Kind {
        match c {
            Change::Flag(_) => Kind::Flag,
            Change::Stars(_) => Kind::Stars,
            Change::Label(_) => Kind::Label,
        }
    }
}

/// Bit 7 = read; bits 0–2 = the kinds switched on.
static STATE: AtomicU8 = AtomicU8::new(0);
const READ: u8 = 0x80;

/// The switched-on kinds from the stored value (a plain bool of older versions: all or none).
fn parse(v: &serde_json::Value) -> u8 {
    match v {
        serde_json::Value::Bool(true) => 7,
        serde_json::Value::Object(m) => Kind::ALL.iter().filter(|k| m.get(k.key()).and_then(|b| b.as_bool()).unwrap_or(false)).fold(0, |a, k| a | k.bit()),
        _ => 0,
    }
}

fn bits() -> u8 {
    let v = STATE.load(Ordering::Relaxed);
    if v & READ != 0 {
        return v & 7;
    }
    // unit tests never read the settings file (shared data folder)
    let on = if cfg!(test) { 0 } else { parse(&library::settings::value(KEY)) };
    STATE.store(READ | on, Ordering::Relaxed);
    on
}

fn store(on: u8) {
    STATE.store(READ | on, Ordering::Relaxed);
    crate::log(&format!("auto advance: flag {} stars {} label {}", on & 1 != 0, on & 2 != 0, on & 4 != 0));
    if !cfg!(test) {
        let m: serde_json::Map<String, serde_json::Value> = Kind::ALL.iter().map(|k| (k.key().to_string(), serde_json::json!(on & k.bit() != 0))).collect();
        library::settings::set(KEY, serde_json::Value::Object(m));
    }
}

/// Is "advance after flagging" switched on for any kind? Default off.
pub fn enabled() -> bool {
    bits() != 0
}

/// Is it switched on for this kind of rating?
pub fn enabled_for(k: Kind) -> bool {
    bits() & k.bit() != 0
}

/// The common switch (toolbar, menu, shortcut): anything on → all off, otherwise all on.
pub fn toggle() {
    store(if enabled() { 0 } else { 7 });
}

/// Switch one kind over.
pub fn toggle_kind(k: Kind) {
    store(bits() ^ k.bit());
}

/// Where a rating key sends the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    /// the plain next photo
    Next,
    /// the next photo that is neither picked nor rejected
    Undecided,
}

pub fn goal(c: Change) -> Goal {
    match c {
        Change::Flag(1) | Change::Flag(-1) => Goal::Undecided,
        _ => Goal::Next,
    }
}

/// Result of looking ahead from the current photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// go to this position
    To(usize),
    /// the last photo of the view: stay
    End,
    /// no undecided photo after this one (`any_before`: but there are some before it)
    NoneLeft { any_before: bool },
}

/// `flags`: the flag of every photo of the view in its order (1 picked, −1 rejected, 0 none); `from`: position of the
/// photo just rated (its new flag already in `flags`).
pub fn next(flags: &[i8], from: usize, goal: Goal) -> Outcome {
    match goal {
        Goal::Next if from + 1 < flags.len() => Outcome::To(from + 1),
        Goal::Next => Outcome::End,
        Goal::Undecided => match flags.iter().enumerate().skip(from + 1).find(|(_, f)| **f == 0) {
            Some((i, _)) => Outcome::To(i),
            None => Outcome::NoneLeft { any_before: flags.iter().take(from.min(flags.len())).any(|f| *f == 0) },
        },
    }
}

/// Status line when the view stays because nothing undecided is left.
pub fn none_left_text(any_before: bool) -> String {
    if any_before { crate::tr("Bis zum Ende alle markiert").to_string() } else { crate::tr("Alle Fotos markiert").to_string() }
}

/// How a rating moves the view afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// switch on and one photo rated: [`next`] decides
    Auto,
    /// ⇧ with the switch off (or on a multi-selection): one step on, as before
    Step,
}

/// `targets`: number of photos the rating was set on; `shift`: ⇧ held.
pub fn after_rating(on: bool, shift: bool, targets: usize) -> Option<Move> {
    if on && targets == 1 {
        Some(Move::Auto)
    } else if shift {
        Some(Move::Step)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_and_reject_go_to_the_next_undecided_photo() {
        // 0 just picked; 1 picked, 2 rejected, 3 open
        let flags = [1, 1, -1, 0, 0];
        assert_eq!(next(&flags, 0, goal(Change::Flag(1))), Outcome::To(3));
        assert_eq!(next(&flags, 0, goal(Change::Flag(-1))), Outcome::To(3));
        assert_eq!(next(&flags, 3, Goal::Undecided), Outcome::To(4));
    }

    #[test]
    fn nothing_undecided_ahead_stays() {
        assert_eq!(next(&[1, -1, 1], 0, Goal::Undecided), Outcome::NoneLeft { any_before: false });
        assert_eq!(next(&[0, 1, 1], 1, Goal::Undecided), Outcome::NoneLeft { any_before: true });
        // only forward: an open photo before the current one is not a target
        assert_eq!(next(&[0, 1], 1, Goal::Undecided), Outcome::NoneLeft { any_before: true });
        assert_eq!(next(&[1], 0, Goal::Undecided), Outcome::NoneLeft { any_before: false });
    }

    #[test]
    fn stars_labels_and_unflag_go_to_the_plain_next_photo() {
        let flags = [0, 1, -1];
        for c in [Change::Stars(3), Change::Stars(0), Change::Label(2), Change::Flag(0)] {
            assert_eq!(goal(c), Goal::Next);
            assert_eq!(next(&flags, 0, goal(c)), Outcome::To(1));
        }
        assert_eq!(next(&flags, 2, Goal::Next), Outcome::End);
    }

    #[test]
    fn only_single_photos_move_by_themselves() {
        assert_eq!(after_rating(true, false, 1), Some(Move::Auto));
        assert_eq!(after_rating(true, true, 1), Some(Move::Auto));
        assert_eq!(after_rating(false, false, 1), None);
        // a multi-selection never jumps by itself; ⇧ keeps its old meaning (one step on)
        assert_eq!(after_rating(true, false, 5), None);
        assert_eq!(after_rating(true, true, 5), Some(Move::Step));
        assert_eq!(after_rating(false, true, 1), Some(Move::Step));
    }

    #[test]
    fn stored_value_old_bool_and_per_kind() {
        assert_eq!(parse(&serde_json::json!(true)), 7);
        assert_eq!(parse(&serde_json::json!(false)), 0);
        assert_eq!(parse(&serde_json::Value::Null), 0);
        assert_eq!(parse(&serde_json::json!({"flag": true, "stars": false, "label": true})), 5);
        assert_eq!(Kind::of(Change::Stars(2)), Kind::Stars);
        assert_eq!(Kind::of(Change::Flag(0)), Kind::Flag);
        assert_eq!(Kind::of(Change::Label(1)), Kind::Label);
    }

    #[test]
    fn off_by_default_in_tests() {
        assert!(!enabled());
    }
}
