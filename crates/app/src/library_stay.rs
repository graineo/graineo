//! A photo that no longer matches after a change stays until one moves on: rated out of the open smart collection (or
//! out of a filter) it keeps its place and stays active, so that the next key still means the same photo. This is the
//! one owner of what stays; `apply_filter` asks it once per run and keeps those photos in the list.
//!
//! What stays are the *selected* photos that were in the list before, as long as the question itself is the same
//! (source, rule, filters). Once a photo that stays is no longer selected, the list is filtered again and it leaves.
//! Submodule of `library_ui` (accesses its fields).

use super::*;

#[derive(Default)]
pub(super) struct Stay {
    /// photos in the list only because they stay
    kept: HashSet<i64>,
    /// source, filters, rule and search answered of the last run
    asked: Option<(library_filter_place::Mark, Option<String>, Option<String>)>,
    /// the search text the shown hits belong to (they come from the background, later than the text)
    answered: Option<String>,
    /// the photos rated last, with the active photo and the selection of that moment: the filmstrip beside the single
    /// image keeps a selection of its own, which only the rating brings here
    rated: Option<(Option<i64>, HashSet<i64>, HashSet<i64>)>,
}

impl LibraryView {
    /// Number of photos in the list that no longer match (they are not counted).
    pub(crate) fn staying(&self) -> usize {
        self.stay.kept.len()
    }

    /// These photos were rated together.
    pub(super) fn stay_rated(&mut self, images: &[i64]) {
        self.stay.rated = Some((self.active, self.selection.clone(), images.iter().copied().collect()));
    }

    /// The photos one is at: the selected ones, and those rated together as long as nothing else was chosen.
    fn stay_at(&self) -> HashSet<i64> {
        let mut out = self.selected_ids();
        if let Some((_, _, rated)) = self.stay.rated.as_ref().filter(|(active, selection, _)| !self.nothing_selected && *active == self.active && *selection == self.selection) {
            out.extend(rated);
        }
        out
    }

    /// Before every look at `refilter`: has one moved on from a photo that stays?
    pub(super) fn stay_moved_on(&mut self) {
        if self.stay.kept.is_empty() {
            return;
        }
        let selected = self.stay_at();
        // (the halves of a RAW+JPEG pair are one photo)
        if self.stay.kept.iter().any(|b| !selected.contains(b) && !self.pair_partner(*b).is_some_and(|p| selected.contains(&p))) {
            self.refilter = true;
        }
    }

    /// The photos this run of the filter may not take away.
    pub(super) fn stay_candidates(&mut self) -> HashSet<i64> {
        self.stay.kept.clear();
        let rule = match self.source {
            Source::Smart(id) => self.collections.iter().find(|c| c.id == id).and_then(|c| c.search.clone()),
            _ => None,
        };
        // (`None`: the same search runs again, the hits shown are still those of the last one)
        if self.query_for.is_some() {
            self.stay.answered = self.query_for.clone();
        }
        let asked = Some((self.filter_mark_now(), rule, self.stay.answered.clone()));
        if std::mem::replace(&mut self.stay.asked, asked.clone()) != asked {
            return HashSet::new();
        }
        let selected = self.stay_at();
        let mut out: HashSet<i64> = self.visible.iter().filter_map(|&i| self.rows.get(i)).map(|z| z.image).filter(|b| selected.contains(b)).collect();
        let partners: Vec<i64> = out.iter().filter_map(|&b| self.pair_partner(b)).collect();
        out.extend(partners);
        out
    }

    /// The photos of the finished list that do not match any more.
    pub(super) fn stay_kept(&mut self, kept: HashSet<i64>) {
        self.stay.kept = kept;
    }
}

#[cfg(test)]
#[path = "library_stay_test.rs"]
mod tests;
