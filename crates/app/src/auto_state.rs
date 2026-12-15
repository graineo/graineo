//! Whether an automatic setting (white balance, tone, tone curve, perspective) is "on" for a photo (issue #42).
//!
//! The state follows the values, not the display: applying an automatic setting remembers which settings it changed
//! (their values before and after). It is on while all of them still hold the automatic values; moving one of them
//! (a slider, ⌘Z, a preset …) switches it off, ⇧⌘Z back to the automatic values switches it on again. A second click
//! while it is on restores the values from before (one ⌘Z step). Nothing is stored in the photo: the records live for
//! the session, per photo (path and virtual copy), so they survive switching photos and reopening.

use std::collections::HashMap;
use std::path::PathBuf;

use engine::auto::Auto;
use serde_json::Value;

/// One leaf of the settings' JSON form (object keys from the root; arrays count as one leaf).
type Path = Vec<String>;

/// What one application of an automatic setting changed: each changed leaf with its value before and after.
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    changes: Vec<(Path, Option<Value>, Option<Value>)>,
}

/// The leaves in which `before` and `after` differ (a leaf missing on one side counts as differing).
fn diff(before: &Value, after: &Value, at: &mut Path, out: &mut Vec<(Path, Option<Value>, Option<Value>)>) {
    match (before, after) {
        (Value::Object(b), Value::Object(a)) => {
            let mut keys: Vec<&String> = b.keys().chain(a.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                at.push(k.clone());
                match (b.get(k), a.get(k)) {
                    (Some(x), Some(y)) => diff(x, y, at, out),
                    (x, y) => out.push((at.clone(), x.cloned(), y.cloned())),
                }
                at.pop();
            }
        }
        (b, a) if b != a => out.push((at.clone(), Some(b.clone()), Some(a.clone()))),
        _ => {}
    }
}

fn get<'a>(v: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(v, |v, k| v.get(k))
}

fn set(v: &mut Value, path: &[String], to: Option<&Value>) {
    let Some((last, parents)) = path.split_last() else { return };
    let mut cur = v;
    for k in parents {
        let Some(next) = cur.get_mut(k) else { return };
        cur = next;
    }
    let Some(obj) = cur.as_object_mut() else { return };
    match to {
        Some(x) => {
            obj.insert(last.clone(), x.clone());
        }
        None => {
            obj.remove(last);
        }
    }
}

impl Applied {
    /// What an automatic setting changed from `before` to `after` (JSON forms, `history::value`); `None` when it
    /// changed nothing (then there is no state to show and nothing to restore).
    pub fn new(before: &Value, after: &Value) -> Option<Applied> {
        let mut changes = Vec::new();
        diff(before, after, &mut Vec::new(), &mut changes);
        (!changes.is_empty()).then_some(Applied { changes })
    }

    /// On: every setting the automatic setting changed still holds its automatic value in `current`.
    pub fn is_on(&self, current: &Value) -> bool {
        self.changes.iter().all(|(p, _, after)| get(current, p) == after.as_ref())
    }

    /// `current` with the settings the automatic setting changed set back to their values before it (everything else
    /// kept).
    pub fn restore(&self, current: &Value) -> Value {
        let mut v = current.clone();
        for (p, before, _) in &self.changes {
            set(&mut v, p, before.as_ref());
        }
        v
    }
}

/// The records of the session: per photo (path, virtual copy) and automatic setting the last application.
#[derive(Default)]
pub struct Store {
    applied: HashMap<(PathBuf, Option<String>, usize), Applied>,
}

/// Place of `a` in the auto row (the key; `Auto` itself is not hashable).
fn slot(a: Auto) -> usize {
    Auto::ALL.iter().position(|x| *x == a).unwrap_or(0)
}

impl Store {
    pub fn note(&mut self, photo: (PathBuf, Option<String>), a: Auto, applied: Option<Applied>) {
        let key = (photo.0, photo.1, slot(a));
        match applied {
            Some(x) => {
                self.applied.insert(key, x);
            }
            None => {
                self.applied.remove(&key);
            }
        }
    }

    /// The record of `a` for the photo when it is on with the settings `current`.
    pub fn on(&self, photo: (PathBuf, Option<String>), a: Auto, current: &Value) -> Option<&Applied> {
        self.applied.get(&(photo.0, photo.1, slot(a))).filter(|x| x.is_on(current))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn before() -> Value {
        json!({ "exposure": 0.0, "contrast": 0.0, "sharpen": 0.5, "raw": { "wb_mode": "as_shot", "x": 1 }, "curve": [0, 1] })
    }
    fn after() -> Value {
        json!({ "exposure": 0.4, "contrast": 0.2, "sharpen": 0.5, "raw": { "wb_mode": "auto", "x": 1 }, "curve": [0, 2] })
    }

    #[test]
    fn applied_is_on() {
        let a = Applied::new(&before(), &after()).unwrap();
        assert!(a.is_on(&after()));
        assert!(!a.is_on(&before()));
    }

    #[test]
    fn unchanged_values_keep_it_on_and_other_sliders_do_not_matter() {
        let a = Applied::new(&before(), &after()).unwrap();
        let mut v = after();
        v["sharpen"] = json!(0.9);
        assert!(a.is_on(&v));
    }

    #[test]
    fn a_moved_slider_switches_it_off() {
        let a = Applied::new(&before(), &after()).unwrap();
        for (k, x) in [("exposure", json!(0.5)), ("curve", json!([0, 3]))] {
            let mut v = after();
            v[k] = x;
            assert!(!a.is_on(&v), "{k}");
        }
        let mut v = after();
        v["raw"]["wb_mode"] = json!("daylight");
        assert!(!a.is_on(&v));
    }

    #[test]
    fn restore_brings_back_the_values_before_and_keeps_the_rest() {
        let a = Applied::new(&before(), &after()).unwrap();
        let mut v = after();
        v["sharpen"] = json!(0.9);
        let r = a.restore(&v);
        let mut want = before();
        want["sharpen"] = json!(0.9);
        assert_eq!(r, want);
        assert!(!a.is_on(&r));
    }

    #[test]
    fn missing_fields_are_restored_as_missing() {
        let b = json!({ "a": 1 });
        let f = json!({ "a": 1, "white_balance": "Auto" });
        let x = Applied::new(&b, &f).unwrap();
        assert!(x.is_on(&f));
        assert_eq!(x.restore(&f), b);
    }

    #[test]
    fn no_change_no_state() {
        assert!(Applied::new(&before(), &before()).is_none());
    }

    #[test]
    fn store_per_photo_and_auto() {
        let mut s = Store::default();
        let p = (PathBuf::from("/x/a.x3f"), None);
        s.note(p.clone(), Auto::Tone, Applied::new(&before(), &after()));
        assert!(s.on(p.clone(), Auto::Tone, &after()).is_some());
        assert!(s.on(p.clone(), Auto::WhiteBalance, &after()).is_none());
        assert!(s.on((p.0.clone(), Some("Kopie 1".into())), Auto::Tone, &after()).is_none());
        // reset (⌘Z to before): off; redo: on again
        assert!(s.on(p.clone(), Auto::Tone, &before()).is_none());
        assert!(s.on(p.clone(), Auto::Tone, &after()).is_some());
        s.note(p.clone(), Auto::Tone, None);
        assert!(s.on(p, Auto::Tone, &after()).is_none());
    }
}
