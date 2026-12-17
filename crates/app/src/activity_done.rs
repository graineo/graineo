//! Completed user tasks kept only for this process.

use std::collections::VecDeque;
use std::path::PathBuf;

/// Keep the count and its noun separate so both are rendered in the current language.
pub(crate) fn count(n: usize, one: &'static str, many: &'static str) -> engine::text::Text {
    engine::text::Text::Parts(vec![engine::text::Text::Verbatim(format!("{} ", crate::dialog::number(n))), engine::text::Text::of(if n == 1 { one } else { many })])
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Target {
    Import(String),
    Directory(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub text: engine::text::Text,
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
    fn completed_message_follows_language_switch() {
        use crate::menu::i18n::{locale::TestLanguage, Language};
        let _de = TestLanguage::set(Language::De);
        let mut history = History::default();
        history.push(Entry { text: engine::text!("Serien gesucht · {n} ungesichtet", n = "6 080"), at: 1.0, target: None });
        assert_eq!(crate::show_text(&history.entries().next().unwrap().text), "Serien gesucht · 6 080 ungesichtet");
        let _fr = TestLanguage::set(Language::Fr);
        let french = crate::show_text(&history.entries().next().unwrap().text);
        assert!(french.contains("6 080") && !french.contains("Serien gesucht"), "{french}");
        let _en = TestLanguage::set(Language::En);
        let english = crate::show_text(&history.entries().next().unwrap().text);
        assert!(english.contains("6 080") && !english.contains("Serien gesucht"), "{english}");
    }

    #[test]
    fn history_is_bounded_and_seen_is_independent_of_entries() {
        let mut h = History::default();
        for n in 0..25 { h.push(Entry { text: n.to_string().into(), at: n as f64, target: None }); }
        assert_eq!(h.entries().count(), 20);
        assert_eq!(h.entries().next().unwrap().text.untranslated(), "5");
        assert!(h.unseen());
        h.mark_seen();
        assert!(!h.unseen());
        assert_eq!(h.entries().count(), 20);
        h.clear();
        assert_eq!(h.entries().count(), 0);
    }
}
