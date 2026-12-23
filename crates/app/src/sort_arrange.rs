//! "Als Sammlung ordnen …" in the sort menu: what is shown becomes a collection in the order shown, to be ordered there
//! (the own sequence exists only in collections). Submodule of `library_ui`.

use std::collections::HashSet;

use super::*;

impl LibraryView {
    /// Does the sort menu offer "Als Sammlung ordnen …"? Where the view lists library photos and has no own sequence.
    pub(super) fn arrange_offered(&self) -> bool {
        if self.own_order_offered() || self.visible.is_empty() || self.first_loading() {
            return false;
        }
        !matches!(self.source, Source::Browse(_) | Source::Similar(_) | Source::Duplicates | Source::Best | Source::Series | Source::NotInCatalog) && self.sem_from.is_none()
    }

    /// Every photo shown, in the order shown (series and RAW+JPEG partners with their tile); empty when the rows are not
    /// all library photos.
    pub(super) fn arrange_photos(&self) -> Vec<i64> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for tile in self.shown_images() {
            for b in self.tile_members(tile) {
                if seen.insert(b) {
                    out.push(b);
                }
            }
        }
        if self.needs_library(&out) {
            out.clear();
        }
        out
    }

    /// Name of the new collection: the search text, else the name of the source.
    pub(super) fn arrange_name(&self) -> String {
        let text = self.filter.text.trim();
        if !text.is_empty() {
            return text.to_string();
        }
        self.source_name()
    }
}
