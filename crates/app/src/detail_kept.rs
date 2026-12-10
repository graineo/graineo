//! Crops of the zoomed view held besides the newest one on a weak computer (`detail_plan`, row "pan (zoomed)"): a
//! weak computer never computes the whole image by itself, so after a pan it asks only for the part that is missing
//! and keeps the crops it already has. They are drawn below the newest one and count for what is covered, so that
//! panning back computes nothing. All of them belong to one settings state: a crop of other settings ends them
//! (a slider moved: computed anew, as before). The owner is `Current` (the photo on screen); its other detail slots
//! are untouched.
//!
//! Generic over the texture so that the rules are tested without a graphics context.

use develop::Settings;

/// One held crop: its texture, its rectangle in image pixels, the settings it shows, the bytes of its textures.
pub struct Held<T> {
    pub tex: T,
    pub region: [usize; 4],
    pub settings: Settings,
    pub bytes: usize,
}

pub struct Kept<T> {
    tiles: Vec<Held<T>>,
    /// bytes of textures at most (the oldest go first)
    budget: usize,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Kept { tiles: Vec::new(), budget: crate::detail_plan::KEPT_BYTES }
    }
}

fn contains(outer: [usize; 4], inner: [usize; 4]) -> bool {
    inner[0] >= outer[0] && inner[1] >= outer[1] && inner[0] + inner[2] <= outer[0] + outer[2] && inner[1] + inner[3] <= outer[1] + outer[3]
}

impl<T> Kept<T> {
    #[cfg(test)]
    fn with_budget(budget: usize) -> Self {
        Kept { tiles: Vec::new(), budget }
    }

    /// Nothing held any more (the photo's pixels or the whole image changed).
    pub fn clear(&mut self) {
        self.tiles.clear();
    }

    /// A new newest crop `region` of `settings` takes the place of `old` (the previous newest one, if any). `keep`
    /// (weak computers, factor 1): `old` is held when it shows the same settings and adds something; held crops of
    /// other settings and those the new one covers go; then the oldest go while over the budget.
    pub fn retire(&mut self, old: Option<Held<T>>, region: [usize; 4], settings: &Settings, keep: bool) {
        self.tiles.retain(|t| t.settings == *settings && !contains(region, t.region));
        if !keep {
            self.tiles.clear();
            return;
        }
        if let Some(o) = old.filter(|o| o.settings == *settings && !contains(region, o.region)) {
            self.tiles.push(o);
        }
        let mut total: usize = self.tiles.iter().map(|t| t.bytes).sum();
        while total > self.budget && !self.tiles.is_empty() {
            total -= self.tiles.remove(0).bytes;
        }
    }

    /// The held crops of `settings`, oldest first (drawing order).
    pub fn of<'a>(&'a self, settings: &'a Settings) -> impl Iterator<Item = &'a Held<T>> + 'a {
        self.tiles.iter().filter(move |t| t.settings == *settings)
    }

    /// The held crops, to attach a late result (HDR version) to the one with this region and settings.
    pub fn find_mut(&mut self, region: [usize; 4], settings: &Settings) -> Option<&mut Held<T>> {
        self.tiles.iter_mut().find(|t| t.region == region && t.settings == *settings)
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn bytes(&self) -> usize {
        self.tiles.iter().map(|t| t.bytes).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(id: u32, region: [usize; 4], s: &Settings, bytes: usize) -> Option<Held<u32>> {
        Some(Held { tex: id, region, settings: s.clone(), bytes })
    }

    #[test]
    fn crops_of_one_settings_state_are_held() {
        let s = Settings::default();
        let mut k = Kept::with_budget(1000);
        // first crop: nothing to retire
        k.retire(None, [0, 0, 100, 100], &s, true);
        assert_eq!(k.len(), 0);
        // second crop beside it: the first is held
        k.retire(held(1, [0, 0, 100, 100], &s, 400), [90, 0, 100, 100], &s, true);
        assert_eq!(k.of(&s).map(|t| t.tex).collect::<Vec<_>>(), vec![1]);
        // a crop covering an older one: that one goes, the newest before it is held
        k.retire(held(2, [90, 0, 100, 100], &s, 400), [0, 0, 100, 100], &s, true);
        assert_eq!(k.of(&s).map(|t| t.tex).collect::<Vec<_>>(), vec![2]);
        // over the budget: the oldest goes
        k.retire(held(3, [0, 0, 100, 100], &s, 400), [500, 500, 100, 100], &s, true);
        k.retire(held(4, [500, 500, 100, 100], &s, 400), [800, 800, 100, 100], &s, true);
        assert_eq!(k.of(&s).map(|t| t.tex).collect::<Vec<_>>(), vec![3, 4]);
        assert!(k.bytes() <= 1000);
    }

    #[test]
    fn other_settings_or_a_strong_computer_hold_nothing() {
        let s = Settings::default();
        let other = Settings { exposure: 0.5, ..Settings::default() };
        let mut k = Kept::with_budget(10_000);
        k.retire(held(1, [0, 0, 100, 100], &s, 10), [200, 0, 100, 100], &s, true);
        assert_eq!(k.len(), 1);
        // a slider moved: the crop of the new settings ends the old ones; the old newest is not held either
        k.retire(held(2, [200, 0, 100, 100], &s, 10), [400, 0, 100, 100], &other, true);
        assert_eq!(k.len(), 0);
        // a strong computer: nothing held
        k.retire(held(3, [400, 0, 100, 100], &other, 10), [600, 0, 100, 100], &other, false);
        assert_eq!(k.len(), 0);
        assert_eq!(k.of(&s).count(), 0);
    }
}
