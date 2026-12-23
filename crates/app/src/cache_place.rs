//! The place of the cache while the program runs: what the interface does when `sysdirs::cache_root` changes (a place
//! was chosen, standard again, the drive is gone or back) and the line in the activity list while it is not there.
//! The decisions live in `sysdirs::cache_root` and `library::cache_location`; the watcher runs in its own thread.
//!
//! Test hook (with `GRAINEO_DATA_DIR`): `GRAINEO_CACHE_LOCATION_TEST="gone@<s>;back@<s>;slowcheck=<ms>;kind=removable|network|internal;pick=<parent>@<s>;confirm@<s>;default@<s>"`
//! – the place counts as gone / back from second s on (no real drive needed), every probe takes `slowcheck` ms more
//! (a hanging network drive), `kind` forces the drive kind of the warning line, `pick`, `confirm` and `default` run
//! the window of Settings → Storage without the mouse (`prefs_cache_location.rs`). stderr `cache-location test: …`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use sysdirs::cache_root::{self, CacheState};

/// What the hook asks for, read once.
#[derive(Default)]
pub struct Spec {
    pub gone: Option<f64>,
    pub back: Option<f64>,
    pub slowcheck: Option<u64>,
    pub kind: Option<library::cache_location::VolumeKind>,
    pub pick: Option<(String, f64)>,
    pub confirm: Option<f64>,
    pub switch: Option<f64>,
    pub pause: Option<f64>,
    pub resume: Option<f64>,
    pub cancel: Option<f64>,
    pub default: Option<f64>,
}

/// The hook, only in a run with its own data folder.
pub fn spec() -> &'static Spec {
    static SPEC: OnceLock<Spec> = OnceLock::new();
    SPEC.get_or_init(|| {
        let mut s = Spec::default();
        let (Some(_), Some(text)) = (engine::env::var_os("GRAINEO_DATA_DIR"), engine::env::var("GRAINEO_CACHE_LOCATION_TEST").ok()) else { return s };
        for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let at = |v: &str| v.rsplit_once('@').and_then(|(_, t)| t.parse::<f64>().ok());
            let (key, value) = part.split_once(['=', '@']).map_or((part, ""), |(k, v)| (k, v));
            match key {
                "gone" => s.gone = part.split_once('@').and_then(|(_, t)| t.parse().ok()),
                "back" => s.back = part.split_once('@').and_then(|(_, t)| t.parse().ok()),
                "slowcheck" => s.slowcheck = value.parse().ok(),
                "kind" => {
                    use library::cache_location::VolumeKind as K;
                    s.kind = match value {
                        "removable" => Some(K::Removable),
                        "network" => Some(K::Network),
                        "internal" => Some(K::Internal),
                        _ => None,
                    }
                }
                "pick" => s.pick = value.rsplit_once('@').and_then(|(p, t)| Some((p.to_string(), t.parse().ok()?))),
                "confirm" => s.confirm = part.split_once('@').and_then(|(_, t)| t.parse().ok()),
                "switch" => s.switch = part.split_once('@').and_then(|(_, t)| t.parse().ok()),
                "pause" => s.pause = part.split_once('@').and_then(|(_, t)| t.parse().ok()),
                "resume" => s.resume = part.split_once('@').and_then(|(_, t)| t.parse().ok()),
                "cancel" => s.cancel = part.split_once('@').and_then(|(_, t)| t.parse().ok()),
                "default" => s.default = at(part),
                _ => {}
            }
        }
        if let Some(ms) = s.slowcheck {
            library::cache_location::slow_probe(ms);
        }
        s
    })
}

/// Name of the drive of the chosen place while it is not there (`None`: all is well or no place is chosen), and
/// whether the reason is another library's cache.
pub fn missing() -> Option<String> {
    if !cache_root::is_custom() || !matches!(cache_root::state(), CacheState::Missing) {
        return None;
    }
    Some(library::cache_location::drive_name(&cache_root::root()))
}

/// The chosen place is not used because its cache belongs to another library.
pub fn mismatch() -> bool {
    library::cache_location::library_mismatch()
}

/// Has the place changed since the last call (chosen, switched back, gone, back)? Once per change.
pub fn take_change() -> bool {
    static SEEN: AtomicU64 = AtomicU64::new(0);
    let g = cache_root::generation();
    SEEN.swap(g, Ordering::AcqRel) != g
}

/// The stored Sigma bases may take a fixed share of the automatic cache limit of their drive (not a setting): set at
/// the start and again whenever the place changes (the drive may be another one now).
pub fn refresh_bases_limit() {
    // the drive of the place is asked in a helper thread (a drive that does not answer must not stop a frame)
    sysdirs::thread::background("bases-limit", || {
        if let Some(d) = develop::diskcache::dir() {
            let auto = library::cache_limit::auto_gb(library::volume_size(&d));
            develop::diskcache::set_cache_base(auto * library::preview::GB);
        }
    });
}

/// Every frame: the hooks `gone` and `back` (seconds since the start of the program).
pub fn test_tick(now: f64) {
    let s = spec();
    for (at, gone, name) in [(s.gone, true, "gone"), (s.back, false, "back")] {
        static DONE: [std::sync::atomic::AtomicBool; 2] = [std::sync::atomic::AtomicBool::new(false), std::sync::atomic::AtomicBool::new(false)];
        let i = usize::from(!gone);
        if at.is_some_and(|t| now >= t) && !DONE[i].swap(true, Ordering::SeqCst) {
            library::cache_location::force_gone(Some(gone));
            eprintln!("cache-location test: {name} -> {:?} {}", cache_root::state(), cache_root::root().display());
        }
    }
}
