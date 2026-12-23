//! Photos set aside in the own sequence of a collection stay in the collection but are left out where "the whole view"
//! is meant: the slideshow without a selection, the export scopes "Gefilterte" and "Alle", and a contact sheet filled
//! from the view. An explicit selection takes them along (whoever chooses them wants them). The one place that says so.

use crate::App;

impl App {
    /// `items` (entry indices of the whole view) without the photos set aside in the collection shown.
    pub(crate) fn without_aside(&self, items: Vec<usize>) -> Vec<usize> {
        items.into_iter().filter(|&i| self.entries.get(i).is_none_or(|e| !self.lib.is_aside(e.image))).collect()
    }
}
