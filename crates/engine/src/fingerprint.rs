//! Fingerprints of development settings: a stored preview counts as current while its fingerprint matches the
//! settings of the photo. One rule for the engine (rendering previews) and the interface (keeping them on screen).
//!
//! Stable across versions: the fingerprint hashes the settings' JSON (fields in declaration order), but a field that
//! holds its default value and was added after the frozen field list ([`FROZEN_KEYS`]) is left out. So an update that
//! adds a setting does not turn every stored preview stale, and the fingerprints of all settings known at the freeze
//! are exactly the ones earlier versions wrote (no transition needed: stored `.fp` files stay valid).

use develop::{Settings, View};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;
use std::collections::HashSet;
use std::sync::OnceLock;

/// Revision of the development: raise it when the rendering changes visibly, so that stored previews no longer
/// count as current (their fingerprints stop matching).
pub const REVISION: u64 = 1;

/// Field paths of [`Settings`] (objects joined with `.`) as of the freeze. Never edit by hand except to append: a field
/// listed here always counts, a field missing here counts only when it differs from its default.
const FROZEN_KEYS: &str = include_str!("fingerprint_keys.txt");

/// FNV-1a over `bytes`.
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn normalized(s: &Settings) -> Settings {
    // the view and the recipe a photo came from change nothing in the rendered image
    Settings { view: View::Developed, look_origin: None, ..s.clone() }
}

/// Fingerprint of the standard development of an unedited photo (Lightroom initial values or the defaults).
pub fn start_fp() -> u64 {
    fnv(b"start") ^ REVISION.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// Fingerprint of settings (the defaults count as the standard development; the view does not count).
pub fn settings_fp(s: &Settings) -> u64 {
    let n = normalized(s);
    let defaults = normalized(&Settings::default());
    if n == defaults {
        return start_fp();
    }
    let json = serde_json::to_string(&n).unwrap_or_default();
    let canonical = canonical_json(&json, defaults_json(), frozen());
    fnv(canonical.as_bytes()) ^ REVISION.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

fn frozen() -> &'static HashSet<&'static str> {
    static F: OnceLock<HashSet<&'static str>> = OnceLock::new();
    F.get_or_init(|| FROZEN_KEYS.lines().map(str::trim).filter(|l| !l.is_empty()).collect())
}

/// The defaults' JSON (normalized view), the reference for "holds its default".
fn defaults_json() -> &'static str {
    static D: OnceLock<String> = OnceLock::new();
    D.get_or_init(|| serde_json::to_string(&normalized(&Settings::default())).unwrap_or_default())
}

/// `json` (serde_json output) without the fields that hold their default (same text as in `defaults`) and are not
/// frozen. Every value is copied as the text it was written with (`RawValue`): numbers never go through a float
/// parse, so with nothing left out the result is the input byte for byte.
///
/// Known limit: objects inside lists (spots, red eyes, removals, curve points …) have no default of their own; a field
/// added to them later changes the fingerprint of photos that use them.
fn canonical_json(json: &str, defaults: &str, frozen: &HashSet<&str>) -> String {
    let mut out = String::with_capacity(json.len());
    if !write_object(json, Some(defaults), "", frozen, &mut out) {
        return json.to_string();
    }
    out
}

/// Object fields in document order, each value as its raw text.
struct Fields<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> Deserialize<'de> for Fields<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<'a>(std::marker::PhantomData<&'a ()>);
        impl<'de: 'a, 'a> Visitor<'de> for V<'a> {
            type Value = Fields<'a>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Fields<'a>, A::Error> {
                let mut v = Vec::new();
                while let Some((k, n)) = a.next_entry::<String, &'de RawValue>()? {
                    v.push((k, n));
                }
                Ok(Fields(v))
            }
        }
        d.deserialize_map(V(std::marker::PhantomData))
    }
}

/// Writes the object `json` to `out`; `false` if it is no object.
fn write_object(json: &str, defaults: Option<&str>, path: &str, frozen: &HashSet<&str>, out: &mut String) -> bool {
    let Ok(Fields(fields)) = serde_json::from_str::<Fields>(json) else { return false };
    let defaults: Vec<(String, &RawValue)> = defaults.and_then(|d| serde_json::from_str::<Fields>(d).ok()).map(|f| f.0).unwrap_or_default();
    out.push('{');
    let mut first = true;
    for (k, v) in &fields {
        let key_path = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
        let d = defaults.iter().find(|(dk, _)| dk == k).map(|(_, dv)| dv.get());
        if d == Some(v.get()) && !frozen.contains(key_path.as_str()) {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&serde_json::to_string(k).unwrap_or_default());
        out.push(':');
        let text = v.get();
        if !(text.starts_with('{') && write_object(text, d, &key_path, frozen, out)) {
            out.push_str(text);
        }
    }
    out.push('}');
    true
}

/// All object field paths of the object `json` (for the frozen list and its test).
#[cfg(test)]
fn key_paths(json: &str, path: &str, out: &mut Vec<String>) {
    if let Ok(Fields(fields)) = serde_json::from_str::<Fields>(json) {
        for (k, v) in fields {
            let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
            out.push(p.clone());
            if v.get().starts_with('{') {
                key_paths(v.get(), &p, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fingerprint up to 1.10.1: the hash of the whole JSON.
    fn legacy_fp(s: &Settings) -> u64 {
        let n = normalized(s);
        if n == normalized(&Settings::default()) {
            return start_fp();
        }
        fnv(serde_json::to_string(&n).unwrap().as_bytes()) ^ REVISION.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }

    fn edited() -> Settings {
        Settings { exposure: -1.5, ..Settings::default() }
    }

    #[test]
    fn defaults_and_view_do_not_count() {
        assert_eq!(settings_fp(&Settings::default()), start_fp());
        let s = Settings { view: View::RawComposite, ..Settings::default() };
        assert_eq!(settings_fp(&s), start_fp());
    }

    /// Every field known today is frozen: the fingerprints are those earlier versions stored (no stale `.fp` files
    /// after the update that brought this rule).
    #[test]
    fn same_values_as_before_for_all_known_fields() {
        let mut s = edited();
        s.monochrome = true;
        s.saturation = 0.25;
        assert_eq!(settings_fp(&edited()), legacy_fp(&edited()));
        assert_eq!(settings_fp(&s), legacy_fp(&s));
        let mut paths = Vec::new();
        key_paths(defaults_json(), "", &mut paths);
        let missing: Vec<&String> = paths.iter().filter(|p| !frozen().contains(p.as_str())).collect();
        assert!(missing.is_empty(), "fields not in fingerprint_keys.txt (fine for new fields, but then this test must list them): {missing:?}");
    }

    /// Atmosphere (1.11): a photo without it keeps the fingerprint it had before the field existed; with it, every
    /// value counts, and so does the depth map (it names the depth the fog was computed with).
    #[test]
    fn atmosphere_counts_only_when_it_is_used() {
        let plain = edited();
        assert_eq!(settings_fp(&plain), legacy_fp(&plain), "default atmosphere: as before the field");
        let mut fog = plain.clone();
        fog.atmosphere.amount = 0.4;
        assert_ne!(settings_fp(&fog), settings_fp(&plain));
        let mut other_depth = fog.clone();
        other_depth.atmosphere.depth_map = "sha256:aaaa".into();
        assert_ne!(settings_fp(&other_depth), settings_fp(&fog));
        let mut other_map = other_depth.clone();
        other_map.atmosphere.depth_map = "sha256:bbbb".into();
        assert_ne!(settings_fp(&other_map), settings_fp(&other_depth));
        // only the section switch (the fog stays off the image)
        let mut off = plain.clone();
        off.bypass.atmosphere = true;
        assert_ne!(settings_fp(&off), settings_fp(&plain));
    }

    #[test]
    fn same_settings_same_value_and_a_real_change_counts() {
        assert_eq!(settings_fp(&edited()), settings_fp(&edited()));
        let other = Settings { exposure: -1.0, ..Settings::default() };
        assert_ne!(settings_fp(&edited()), settings_fp(&other));
    }

    /// A field added later with its default value leaves the fingerprint alone; a value off its default counts.
    #[test]
    fn a_new_field_with_its_default_does_not_change_the_value() {
        let json = serde_json::to_string(&normalized(&edited())).unwrap();
        assert_eq!(canonical_json(&json, defaults_json(), frozen()), json, "nothing left out while every field is frozen");
        // the same settings in a version with a new field `newKnob` (default 0) at the top and one in `film`
        let grow = |t: &str, v: &str| t.replacen('{', &format!("{{\"newKnob\":{v},"), 1).replacen("\"film\":{", &format!("\"film\":{{\"newFilmKnob\":{v},"), 1);
        let d = grow(defaults_json(), "0");
        assert_eq!(canonical_json(&grow(&json, "0"), &d, frozen()), json);
        assert_ne!(canonical_json(&grow(&json, "1"), &d, frozen()), json);
    }

    /// xorshift, fixed seed
    struct Rng(u64);
    impl Rng {
        fn n(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn f(&mut self) -> f64 {
            (self.n() >> 11) as f64 / (1u64 << 53) as f64
        }
        /// realistic slider values, extremes, negative zero, tiny and huge numbers, arbitrary bit patterns
        fn number(&mut self) -> f64 {
            match self.n() % 9 {
                0 => self.f() * 10.0 - 5.0,
                1 => (self.f() * 10.0 - 5.0) as f32 as f64,
                2 => self.f() * 1e-7,
                3 => self.f() * 1e15,
                4 => -0.0,
                5 => ((self.n() % 200) as f64 - 100.0) / 7.0,
                6 => f32::from_bits(self.n() as u32 & 0x7f7f_ffff) as f64,
                7 => f64::from_bits(self.n() & 0x7fef_ffff_ffff_ffff),
                _ => (self.f() * 2.0 - 1.0) as f32 as f64,
            }
        }
    }

    fn mutate(v: &mut serde_json::Value, r: &mut Rng, p: f64) {
        use serde_json::Value;
        match v {
            Value::Object(m) => m.iter_mut().for_each(|(_, x)| mutate(x, r, p)),
            Value::Array(a) => {
                a.iter_mut().for_each(|x| mutate(x, r, p));
                // lists of numbers grow (curves, points)
                if r.f() < p && a.first().is_some_and(|x| x.is_f64()) {
                    let x = r.number();
                    a.push(serde_json::Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null));
                }
            }
            Value::Bool(b) if r.f() < p => *b = !*b,
            Value::Number(n) if r.f() < p => {
                *v = if n.is_f64() { serde_json::Number::from_f64(r.number()).map(Value::Number).unwrap_or(Value::Null) } else { Value::from(r.n() % 5) };
            }
            _ => {}
        }
    }

    /// Fixed fuzz test: for many random settings the fingerprint is exactly the one up to 1.10.1 (stored `.fp` files
    /// stay valid). Numbers are never parsed and written again, so no float text changes.
    #[test]
    fn random_settings_keep_their_old_fingerprint() {
        let base = serde_json::to_value(Settings::default()).unwrap();
        let mut r = Rng(0x1234_5678_9abc_def1);
        let (mut checked, mut diff) = (0, 0);
        for i in 0..40_000 {
            let mut v = base.clone();
            mutate(&mut v, &mut r, [0.01, 0.05, 0.3, 1.0][i % 4]);
            let Ok(s) = serde_json::from_value::<Settings>(v) else { continue };
            checked += 1;
            if settings_fp(&s) != legacy_fp(&s) {
                diff += 1;
                if diff < 4 {
                    eprintln!("differs: {}", serde_json::to_string(&s).unwrap());
                }
            }
        }
        assert!(checked > 10_000, "only {checked} settings accepted");
        assert_eq!(diff, 0, "{diff} of {checked} differ");
        // and the realistic sliders on their own
        for _ in 0..100_000 {
            let mut s = Settings::default();
            s.exposure = r.f() * 10.0 - 5.0;
            s.contrast = (r.f() * 2.0 - 1.0) as _;
            s.shadow = (r.f() * 2.0 - 1.0) as _;
            s.highlight = (r.f() * 2.0 - 1.0) as _;
            s.nr_luma = r.f() as _;
            s.nr_chroma = r.f() as _;
            assert_eq!(settings_fp(&s), legacy_fp(&s));
        }
    }
}

/// Writes the field paths of today's settings to `KEYS_OUT` (used once to freeze `fingerprint_keys.txt`).
#[cfg(test)]
#[test]
#[ignore]
fn print_key_paths() {
    let mut paths = Vec::new();
    key_paths(defaults_json(), "", &mut paths);
    std::fs::write(std::env::var("KEYS_OUT").unwrap(), paths.join("\n") + "\n").unwrap();
}
