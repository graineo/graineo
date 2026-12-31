//! What counts as one photo, in one place for every number of the library (left panel, header of the filmstrip, bar
//! below the grid, selection): with RAW+JPEG together a pair is one photo, closed or opened, whichever half is meant;
//! with "einzeln" every file is one. Submodule of `library_ui`.

use std::collections::{HashMap, HashSet};

use library::db::{Db, Row};

use super::{LibraryView, VIEW_FOLDER};

/// Is `z` the camera JPEG of a pair that counts with its RAW (`together`: RAW+JPEG together)?
pub(super) fn with_its_raw(z: &Row, together: bool) -> bool {
    together && z.jpeg_for.is_some()
}

/// Pairs whose two halves are both in a collection, per collection.
pub(super) fn pairs_in_collections(db: &Db, rows: &[Row]) -> HashMap<i64, usize> {
    let halves: HashMap<i64, i64> = rows.iter().filter_map(|z| z.jpeg_for.map(|raw| (z.image, raw))).collect();
    library::pair_version::pairs_in_collections(&db.conn, &halves).unwrap_or_default()
}

impl LibraryView {
    /// How many photos these images are.
    pub(crate) fn photos_among(&self, images: impl IntoIterator<Item = i64>) -> usize {
        images.into_iter().map(|b| self.pair_raw(b).unwrap_or(b)).collect::<HashSet<_>>().len()
    }

    /// How many photos of the library fit; a pair does when either half does.
    pub(super) fn photos_where(&self, fits: impl Fn(&Row) -> bool) -> usize {
        let half = |z: &Row| z.sidecar_jpeg.filter(|_| self.stack && z.copy.is_none()).and_then(|j| self.index.get(&j)).is_some_and(|&j| fits(&self.rows[j]));
        self.rows.iter().filter(|z| z.folder != VIEW_FOLDER && !with_its_raw(z, self.stack) && (fits(z) || half(z))).count()
    }

    /// Photos of a collection as its row shows them (`files`: its entries).
    pub(super) fn collection_photos(&self, id: i64, files: usize) -> usize {
        files - self.collection_pairs.get(&id).copied().filter(|_| self.stack).unwrap_or(0).min(files)
    }

    /// Among the first `tiles` tiles of the list: the halves beside opened pairs, which are no photos of their own.
    pub(crate) fn halves_among(&self, tiles: usize) -> usize {
        self.visible.iter().take(tiles).filter(|&&i| self.rows.get(i).is_some_and(|z| self.pair_behind(z.image))).count()
    }

    /// RAW+JPEG together or separate, with every number that depends on it.
    pub(super) fn set_together(&mut self, on: bool) {
        self.stack = on;
        library::settings::set("rawJpegStacks", serde_json::json!(on));
        self.catalog_counts = None;
        self.build_tree();
        self.refilter = true;
    }
}

#[cfg(test)]
#[path = "library_photo_count_test.rs"]
mod tests;
