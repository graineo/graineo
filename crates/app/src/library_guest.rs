//! A photo shown without being one of the view: looking into a merged photo of another folder changes neither the
//! source nor the filters, the selection or the place in the grid. The photo is put at the end of the list the single
//! views share until the user is back.

use super::*;

/// The library as it was left, to come back to it.
#[derive(Clone)]
pub(crate) struct Place {
    active: Option<i64>,
    selected: HashSet<i64>,
    nothing: bool,
    /// where the grid was left
    grid: Option<GridState>,
    /// what the view showed (choosing photos to add may leave it)
    source: Source,
    filter: Filter,
}

impl LibraryView {
    /// Where the user is now (`in_grid`: looking at the grid, else at a photo of it).
    pub(crate) fn place(&mut self, in_grid: bool) -> Place {
        let before = self.grid_remembered.clone();
        if in_grid {
            self.remember_grid();
        }
        let grid = std::mem::replace(&mut self.grid_remembered, before);
        Place { active: self.active, selected: self.selection.clone(), nothing: self.nothing_selected, grid, source: self.source.clone(), filter: self.filter.clone() }
    }

    /// The same, looking at `image`.
    pub(crate) fn place_at(&mut self, image: i64) -> Place {
        Place { active: Some(image), ..self.place(false) }
    }

    /// Make `image` the active photo for the single views, whatever the view holds.
    pub(crate) fn look_at(&mut self, image: i64) {
        if !self.index.contains_key(&image) {
            return;
        }
        if self.in_view(image) && self.guest != Some(image) {
            self.drop_guest();
        } else if self.guest != Some(image) {
            self.guest = Some(image);
            self.refilter = true;
        }
        self.active = Some(image);
        self.apply_filter();
        self.active = Some(image);
    }

    /// Does the view show the folder, collection … of `place`?
    pub(crate) fn is_at(&self, place: &Place) -> bool {
        self.source == place.source
    }

    pub(crate) fn has_guest(&self) -> bool {
        self.guest.is_some()
    }

    /// The view is only the user's again.
    pub(crate) fn drop_guest(&mut self) {
        if self.guest.take().is_some() {
            self.refilter = true;
        }
    }

    /// At the end of the filter: the guest is there although nothing asked for it.
    pub(super) fn add_guest(&self, shown: &mut Vec<usize>) {
        if let Some(&i) = self.guest.and_then(|g| self.index.get(&g)).filter(|i| !shown.contains(i)) {
            shown.push(i);
        }
    }

    /// Back where [`Self::place`] was taken: the grid is restored to it when it opens.
    pub(crate) fn return_to(&mut self, place: Place) {
        self.drop_guest();
        if self.source != place.source {
            self.set_source(place.source);
        }
        if self.filter != place.filter {
            self.filter = place.filter;
            self.refilter = true;
        }
        self.active = place.active;
        self.selection = place.selected;
        self.nothing_selected = place.nothing;
        self.apply_filter();
        // (the photo may be folded into the stack just made of it: its tile stands for it now)
        let active = self.active;
        self.guest_y = place.grid.as_ref().filter(|g| g.anchor_dy.is_none()).map(|g| g.y);
        self.grid_remembered = place.grid.map(|g| GridState { active: if g.active == place.active { active } else { g.active }, ..g });
    }

    /// After [`Self::return_to`] and [`Self::restore_grid`]: the grid stays where it was scrolled to even when the
    /// active photo is not in sight there.
    pub(crate) fn hold_grid_place(&mut self) {
        if let Some(y) = self.guest_y.take() {
            (self.grid_y, self.grid_back_y, self.to_active) = (y, Some(y), false);
        }
    }
}
