//! Completed user tasks kept only for this process.

use std::collections::VecDeque;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Target {
    Import(String),
    Directory(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub text: String,
    pub at: f64,
    pub target: Option<Target>,
}

#[derive(Default)]
pub(crate) struct History {
    entries: VecDeque<Entry>,
    unseen: bool,
}

impl History {
    pub fn push(&mut self, entry: Entry) {
        if self.entries.len() == 20 { self.entries.pop_front(); }
        self.entries.push_back(entry);
        self.unseen = true;
    }
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &Entry> { self.entries.iter() }
    pub fn clear(&mut self) { self.entries.clear(); self.unseen = false; }
    pub fn mark_seen(&mut self) { self.unseen = false; }
    pub fn unseen(&self) -> bool { self.unseen }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded_and_seen_is_independent_of_entries() {
        let mut h = History::default();
        for n in 0..25 { h.push(Entry { text: n.to_string(), at: n as f64, target: None }); }
        assert_eq!(h.entries().count(), 20);
        assert_eq!(h.entries().next().unwrap().text, "5");
        assert!(h.unseen());
        h.mark_seen();
        assert!(!h.unseen());
        assert_eq!(h.entries().count(), 20);
        h.clear();
        assert_eq!(h.entries().count(), 0);
    }
}
