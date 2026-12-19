//! Hidden switches for features that are built but not shown to users yet (1.11: "atmosphere").
//!
//! One owner, one question: [`enabled`]. A feature is on when
//! - the environment variable `GRAINEO_EXPERIMENTAL` lists it (comma separated, e.g. `atmosphere,other`), or
//! - the hidden key `experimental` of `settings.json` lists it (`"experimental": ["atmosphere"]`; there is no switch
//!   in the preferences; the app hands the list in once at the start with [`set_from_settings`]).
//!
//! Everything is off by default. A feature that is off is neither drawn nor computed: it is not in the section
//! register, the transfer dialogs and the preferences search, and the stages ignore its stored settings.
//! Tests switch a feature on for their own thread with [`with`] (no global state, so tests that expect it off run
//! in parallel with the others).

use std::cell::RefCell;
use std::sync::{OnceLock, RwLock};

/// Names listed by the environment variable, read once.
fn from_env() -> &'static [String] {
    static ENV: OnceLock<Vec<String>> = OnceLock::new();
    ENV.get_or_init(|| parse(&std::env::var("GRAINEO_EXPERIMENTAL").unwrap_or_default()))
}

/// Names from `settings.json` (set once at the start, after reading the settings).
static FROM_SETTINGS: RwLock<Vec<String>> = RwLock::new(Vec::new());

thread_local! {
    /// Names switched on for the current thread by [`with`].
    static OVERRIDE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn parse(list: &str) -> Vec<String> {
    list.split(',').map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()).collect()
}

/// Is the experimental feature `name` switched on?
pub fn enabled(name: &str) -> bool {
    from_env().iter().any(|n| n == name)
        || FROM_SETTINGS.read().unwrap_or_else(|e| e.into_inner()).iter().any(|n| n == name)
        || OVERRIDE.with(|o| o.borrow().iter().any(|n| n == name))
}

/// The hidden `experimental` list of `settings.json` (the value as stored; anything but a list of texts is ignored).
pub fn set_from_settings(value: &serde_json::Value) {
    let names = value.as_array().map(|a| a.iter().filter_map(|v| v.as_str()).map(|n| n.trim().to_ascii_lowercase()).collect()).unwrap_or_default();
    *FROM_SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = names;
}

/// Run `f` with the features `names` switched on for this thread (tests).
pub fn with<R>(names: &[&str], f: impl FnOnce() -> R) -> R {
    struct Restore(Vec<String>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OVERRIDE.with(|o| *o.borrow_mut() = std::mem::take(&mut self.0));
        }
    }
    let _restore = Restore(OVERRIDE.with(|o| std::mem::replace(&mut *o.borrow_mut(), names.iter().map(|n| n.to_string()).collect())));
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_on_per_thread() {
        assert!(!enabled("nothing-like-this"));
        with(&["atmosphere"], || {
            assert!(enabled("atmosphere") && !enabled("other"));
            with(&[], || assert!(!enabled("atmosphere")));
            assert!(enabled("atmosphere"));
        });
    }

    #[test]
    fn lists_are_comma_separated_and_trimmed() {
        assert_eq!(parse(" Atmosphere, other ,,"), vec!["atmosphere", "other"]);
    }
}
