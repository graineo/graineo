//! The last developed view per image: the small preview of the store by image ID (`library::preview::store`).
//!
//! On the next open it serves as a placeholder until the image is re-rendered: what you last saw appears
//! first (with the settings and initial values), not the camera JPEG, which looks different. The same file is the
//! tile in the grid. It is written by [`crate::library_ui::LibraryUi::store_developed`] after every render and
//! can be made again at any time. Files of the earlier store (`last-view` folder, one per image) are only read until
//! the migration has moved them over.

use std::path::PathBuf;

use eframe::egui::ColorImage;
use library::preview::store::{Kind, Look};

static ACTIVE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// The image currently displayed in Develop; trimming must leave its placeholder alone.
pub fn set_active(image: Option<i64>) {
    ACTIVE.store(image.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
    library::preview::standard_store().set_active(image.filter(|i| *i > 0));
}

/// Is this a file of the earlier store (`last-view` folder) of the image open in Develop?
pub fn is_active_path(path: &std::path::Path) -> bool {
    let id = ACTIVE.load(std::sync::atomic::Ordering::Relaxed);
    id > 0 && path.parent() == Some(folder().as_path()) && path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<i64>().ok()) == Some(id)
}

fn folder() -> PathBuf {
    library::preview::last_view_folder()
}

fn old_path(image_id: i64) -> PathBuf {
    folder().join(format!("{image_id}.jpg"))
}

/// Drop the stored view of an image (a pure cache; the next render stores it again).
pub fn discard(image_id: i64) {
    if image_id > 0 {
        library::preview::standard_store().remove(image_id, Kind::Small);
        let _ = sysdirs::vfs::remove_file(old_path(image_id));
    }
}

/// The photo was turned by hand (`quarters` clockwise): a stored view of the state before (`before` fingerprint)
/// is turned along and counts for the state after; any other one is outdated anyway and stays as it is.
pub fn turn(image_id: i64, quarters: u8, before: u64, after: u64) {
    if image_id > 0 {
        // the small preview of the store is turned with the other previews (`library_turn`); here the stored
        // fingerprint follows, and a file of the earlier store, if there is one
        crate::browse::turn_developed(image_id, before, after, || {
            let _ = library::preview::turn::turn_file(&old_path(image_id), quarters);
            true
        });
    }
}

/// Most recently stored view, if any and if it shows this photo (`owner`, [`crate::browse::owner`]): a view is
/// only used for the photo whose state it was stored for.
pub fn load(image_id: i64, owner: u64) -> Option<ColorImage> {
    // a place of the cache that is not there is not read (the interface thread must never wait for a drive)
    if image_id <= 0 || !sysdirs::cache_root::readable() || crate::browse::developed(image_id, owner).is_none() {
        return None;
    }
    let b = match library::preview::standard_store().read(image_id, Kind::Small) {
        Some((img, mark)) if mark.look == Look::Developed => img,
        // before the migration: the file of the earlier store
        _ => image::open(old_path(image_id)).ok()?.to_rgb8(),
    };
    Some(ColorImage::from_rgb([b.width() as usize, b.height() as usize], b.as_raw()))
}
