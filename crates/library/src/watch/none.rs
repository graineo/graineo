//! Systems without change notifications (browser build): no watcher; the app syncs at start and once a day.

use super::Reported;
use std::path::PathBuf;

pub struct Watcher;

impl Watcher {
    pub fn start(_local_items: &[PathBuf], _latency: f64) -> Option<Watcher> {
        None
    }

    pub fn fetch(&self) -> Reported {
        Reported::default()
    }
}
