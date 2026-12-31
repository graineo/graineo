//! The columns "Titel", "Urheber" and "Credit" of the library filters: their texts are read from the library only while
//! such a column shows or filters. Until they are there the other columns go on as they are; the filters with the texts
//! are built beside them in the background and then take their place.

use super::library_facets_job::{Assignments, FacetsJob, Inputs, Poll};
use super::*;
use crate::library_filter::{texts_among, texts_remembered, Remembered};
use sysdirs::clock::Instant;

/// While the library reads the photos' texts they change all the time: built again at most this often.
const AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(4);

#[derive(Default)]
pub(super) struct TextsJob {
    job: Option<FacetsJob>,
    started: Option<Instant>,
}

#[cfg(test)]
impl TextsJob {
    /// Do not wait before the next reading.
    pub fn again(&mut self) {
        self.started = None;
    }
}

impl LibraryView {
    /// What a build of the column filters reads: the texts too when one of their columns is in use.
    pub(super) fn facets_inputs(&mut self, assignments: Assignments, remembered: &Remembered, previous: Option<&Facets>) -> Inputs {
        self.facets_texts.job = None;
        let own = self.my_filters.columns().is_some_and(|c| texts_among(c));
        let wanted = texts_remembered(remembered) || self.columns_open && own || previous.is_some_and(|f| f.wants_texts(self.columns_open));
        Inputs { assignments, texts: self.db.as_ref().filter(|_| wanted).map(|d| d.path.clone()) }
    }

    /// The filters use a text that is not read yet: the grid waits (it would flash empty).
    pub(super) fn facets_await_texts(&self) -> bool {
        self.db.is_some() && self.facets.as_ref().is_some_and(|f| f.texts.is_none() && f.wants_texts(false))
    }

    /// Every frame: read the texts when a column asks for them or they changed, and take the finished filters.
    pub(super) fn poll_facets_texts(&mut self) {
        let Some(facets) = &self.facets else { return };
        if self.facets_texts.job.is_none() {
            let current = facets.texts == Some(library::text_fields::generation());
            let soon = facets.texts.is_some() && self.facets_texts.started.is_some_and(|t| t.elapsed() < AGAIN_AFTER);
            if current || soon || !facets.wants_texts(self.columns_open) {
                return;
            }
            let Some(path) = self.db.as_ref().map(|d| d.path.clone()) else { return };
            let source = Inputs { assignments: Assignments::FromDb(path.clone()), texts: Some(path) };
            self.facets_texts.started = Some(Instant::now());
            self.facets_texts.job = FacetsJob::start(self.rows.clone(), self.keywords.clone(), source, Remembered::default(), None, true, self.quick_ctx.clone());
            return;
        }
        let Some(result) = self.facets_texts.job.as_mut().map(|j| j.poll()) else { return };
        if matches!(result, Poll::Pending) {
            return;
        }
        let job = self.facets_texts.job.take();
        let Poll::Ready(mut new) = result else { return };
        // the photos changed meanwhile: the build that belongs to them is on its way
        if job.is_none_or(|j| j.rows_len != self.rows.len()) {
            return;
        }
        let keep = self.my_filter_keeps();
        if let Some(old) = &mut self.facets {
            new.restore_keeping(&old.remember(), &keep);
            new.take_view(old);
        }
        self.facets = Some(*new);
        self.my_filter_columns_to_facets();
        self.refilter = true;
    }
}
