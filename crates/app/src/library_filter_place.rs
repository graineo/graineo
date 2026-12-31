//! The active photo stays in view when a filter is set, changed or taken away: at the same height on screen if it was
//! in view and still is in the list, otherwise the grid scrolls to it. Where the list starts anew on purpose (another
//! source, a new search) nothing is done here. Submodule of `library_ui` (accesses its fields).

use super::*;

/// Everything that filters the list of one source.
#[derive(Clone, PartialEq)]
pub(super) struct Mark {
    source: u64,
    filter: Filter,
    columns: Vec<(&'static str, String)>,
    stack: bool,
    kind: u8,
}

/// What the grid does after the list changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Follow {
    Nothing,
    /// the photo was in view, this far below the top
    Keep(i64, f32),
    Show,
}

impl LibraryView {
    /// Before the new list is taken over: did a filter change, and where does the active photo stand?
    pub(super) fn filter_place(&mut self) -> Follow {
        let now = self.filter_mark_now();
        self.follow_of(now)
    }

    /// The source and everything that filters it, as they are now.
    pub(super) fn filter_mark_now(&self) -> Mark {
        Mark {
            source: self.source_nr,
            filter: self.filter.clone(),
            columns: self.facets.as_ref().map(|f| f.active_columns()).unwrap_or_default(),
            stack: self.stack,
            kind: self.kind,
        }
    }

    fn follow_of(&mut self, now: Mark) -> Follow {
        let before = self.filter_mark.replace(now.clone());
        let new_search = |b: &Mark| b.filter.text != now.filter.text && !now.filter.text.trim().is_empty();
        if self.nothing_selected || before.is_none_or(|b| b == now || b.source != now.source || new_search(&b)) {
            return Follow::Nothing;
        }
        let Some(active) = self.active else { return Follow::Nothing };
        let old = self.visible.iter().position(|&i| self.rows.get(i).is_some_and(|z| z.image == active));
        let dy = old.filter(|_| self.grid_cell > 0.0).and_then(|p| self.grid_rows_now().top_of_pos(p)).map(|t| t - self.grid_y);
        match dy.filter(|dy| *dy > -self.grid_cell && *dy < self.grid_view_h) {
            // (cut off at an edge or under the stuck group heading: fully in view afterwards)
            Some(dy) => {
                let cover = self.grid_rows_now().head_cover();
                Follow::Keep(active, dy.clamp(cover, (self.grid_view_h - self.grid_cell).max(cover)))
            }
            None => Follow::Show,
        }
    }

    /// After the new list is there.
    pub(super) fn follow_filter(&mut self, follow: Follow) {
        match follow {
            Follow::Nothing => {}
            Follow::Keep(image, dy) if self.active == Some(image) => {
                self.grid_top = false;
                self.grid_anchor = Some((image, dy, 3));
            }
            Follow::Keep(..) | Follow::Show => {
                self.grid_top = false;
                self.to_active = true;
            }
        }
    }
}
