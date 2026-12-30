//! What the surroundings of every pixel of a preview are, kept from one rendering to the next: finding them (local means
//! at two scales) is most of the work of the return on the processor, and it does not depend on the slider.
//!
//! Every value carries the brightness of the pixel it belongs to, so a step that changes the pixels first (dehaze) finds
//! nothing here and computes as before.

use crate::tone_eq::Grid;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// Pictures up to this many pixels keep their surroundings (8 bytes each): previews, never a whole base.
const MOST: usize = 5_000_000;

/// The surroundings of the pixels of one picture under one grid.
pub(super) struct Kept {
    grid: Arc<Grid>,
    w: usize,
    h: usize,
    /// brightness of the pixel (bits + 1, 0: nothing kept) and its surroundings
    cells: OnceLock<Vec<AtomicU64>>,
}

impl Kept {
    /// The surroundings of pixel (x, y) of the brightness `l`; `find` computes them if they are not known.
    #[inline]
    pub(super) fn at(&self, x: usize, y: usize, l: f32, find: impl FnOnce() -> f32) -> f32 {
        let cells = self.cells.get_or_init(|| (0..self.w * self.h).map(|_| AtomicU64::new(0)).collect());
        let key = u64::from(l.to_bits()) + 1;
        let cell = &cells[y * self.w + x];
        let had = cell.load(Ordering::Relaxed);
        if had >> 32 == key {
            return f32::from_bits(had as u32);
        }
        let v = find();
        if had == 0 {
            cell.store(key << 32 | u64::from(v.to_bits()), Ordering::Relaxed);
        }
        v
    }
}

/// The place for them in a picture, shared by its copies.
#[derive(Clone, Default)]
pub(super) struct Shelf(Arc<Mutex<Option<Arc<Kept>>>>);

impl Shelf {
    /// What is kept for the picture of `w × h` pixels under `grid`; `None` for a picture too large to keep it.
    pub(super) fn of(&self, grid: &Arc<Grid>, w: usize, h: usize) -> Option<Arc<Kept>> {
        if w * h > MOST {
            return None;
        }
        let mut kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = kept.as_ref().filter(|k| Arc::ptr_eq(&k.grid, grid) && (k.w, k.h) == (w, h)) {
            return Some(k.clone());
        }
        let new = Arc::new(Kept { grid: grid.clone(), w, h, cells: OnceLock::new() });
        *kept = Some(new.clone());
        Some(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_found_again_for_the_same_pixel_only() {
        let analysed = || Arc::new(Grid::analyze(&[0.5; 64 * 64 * 3], 64, 64, 1.0, &crate::sh_zones::mask_settings()));
        let grid = analysed();
        let shelf = Shelf::default();
        let kept = shelf.of(&grid, 64, 64).expect("small");
        assert_eq!(kept.at(3, 4, 0.0, || 7.0), 7.0);
        assert_eq!(kept.at(3, 4, 0.0, || panic!("known")), 7.0);
        assert_eq!(kept.at(3, 4, 0.25, || 8.0), 8.0, "another brightness");
        assert_eq!(kept.at(3, 4, 0.0, || panic!("still known")), 7.0);
        assert!(Arc::ptr_eq(&kept, &shelf.clone().of(&grid, 64, 64).expect("small")));
        assert!(!Arc::ptr_eq(&kept, &shelf.of(&analysed(), 64, 64).expect("small")), "another grid");
        assert!(shelf.of(&grid, 10_000, 10_000).is_none());
    }
}
