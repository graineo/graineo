//! The finished pictures of the photos looked at last, exactly as they were on screen: going back to one of them shows
//! that picture at once and at full quality, until the photo is opened and rendered again.
//!
//! Only a few opened photos stay in memory (`detail_plan::Plan::cache_limit`, hundreds of megabytes each). Going back
//! further than that opened the photo anew, and meanwhile a small stored preview stood in for it, magnified and dimmed:
//! brightness, sharpness and geometry jumped when the photo arrived. The finished preview texture is small (≈ 11 MB,
//! with preserved gamut ≈ 32 MB), so many more of them fit.
//!
//! A picture counts only for the same photo (path and virtual copy) with exactly the same settings.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use develop::Settings;
use eframe::egui::{TextureHandle, TextureId};

use crate::photo_display::PhotoTex;

/// Bytes of textures at most; computers with little memory and the browser hold less.
pub const BUDGET: usize = 320_000_000;
pub const BUDGET_SMALL: usize = 96_000_000;

/// The finished picture of a photo: the whole source image (drawn through the photo's frame, like the preview itself).
#[derive(Clone)]
pub struct Picture {
    pub texture: TextureHandle,
    /// the version with preserved gamut or HDR, and whether it is HDR
    pub wide: Option<(Arc<PhotoTex>, bool)>,
    /// size of the photo at full resolution and orientation of the camera, for its frame
    pub full_size: [usize; 2],
    pub orientation: u8,
}

impl Picture {
    fn bytes(&self) -> usize {
        let [w, h] = self.texture.size();
        w * h * 4 + self.wide.as_ref().map_or(0, |(t, _)| t.bytes())
    }

    /// What to draw: the wide or HDR version while the display shows such (`wide`, `hdr`), else the plain one.
    pub fn id(&self, wide: bool, hdr: bool) -> TextureId {
        match &self.wide {
            Some((t, is_hdr)) if (if *is_hdr { hdr } else { wide }) => t.id(),
            _ => self.texture.id(),
        }
    }
}

struct Entry<T> {
    path: PathBuf,
    copy: Option<String>,
    settings: Settings,
    bytes: usize,
    picture: T,
}

/// Pictures, the one left last at the end.
pub struct Views<T = Picture>(Vec<Entry<T>>);

impl<T> Default for Views<T> {
    fn default() -> Self {
        Views(Vec::new())
    }
}

impl Views {
    pub fn keep(&mut self, path: &Path, copy: Option<&str>, settings: &Settings, picture: Picture, budget: usize) {
        let bytes = picture.bytes();
        self.put(path, copy, settings, picture, bytes, budget);
    }
}

impl<T> Views<T> {
    fn put(&mut self, path: &Path, copy: Option<&str>, settings: &Settings, picture: T, bytes: usize, budget: usize) {
        self.0.retain(|e| !(e.path == path && e.copy.as_deref() == copy));
        self.0.push(Entry { path: path.to_path_buf(), copy: copy.map(str::to_string), settings: settings.clone(), bytes, picture });
        self.trim(budget);
    }

    /// The photo's file is another one now: no picture of it counts any more, its virtual copies' neither.
    pub fn forget(&mut self, path: &Path) {
        self.0.retain(|e| e.path != path);
    }

    /// Give back the pictures left longest ago until the rest fits.
    pub fn trim(&mut self, budget: usize) {
        let mut total: usize = self.0.iter().map(|e| e.bytes).sum();
        while total > budget && !self.0.is_empty() {
            total -= self.0.remove(0).bytes;
        }
    }

    pub fn find(&self, path: &Path, copy: Option<&str>, settings: &Settings) -> Option<&T> {
        self.0.iter().find(|e| e.path == path && e.copy.as_deref() == copy && e.settings == *settings).map(|e| &e.picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_photo_with_the_same_settings() {
        let (s, edited) = (Settings::default(), Settings { exposure: 0.5, ..Settings::default() });
        let mut v = Views::<u32>::default();
        v.put(Path::new("a"), None, &s, 1, 10, 100);
        v.put(Path::new("a"), Some("copy"), &edited, 2, 10, 100);
        assert_eq!(v.find(Path::new("a"), None, &s), Some(&1));
        assert_eq!(v.find(Path::new("a"), Some("copy"), &edited), Some(&2));
        assert_eq!(v.find(Path::new("a"), None, &edited), None, "edited since: not its picture any more");
        assert_eq!(v.find(Path::new("b"), None, &s), None);
        v.put(Path::new("a"), None, &edited, 3, 10, 100);
        v.put(Path::new("c"), None, &s, 4, 10, 100);
        v.forget(Path::new("c"));
        assert_eq!(v.find(Path::new("c"), None, &s), None, "file overwritten");
        assert_eq!(v.find(Path::new("a"), None, &s), None, "one picture per photo");
    }

    #[test]
    fn those_left_longest_ago_go_first() {
        let s = Settings::default();
        let mut v = Views::<u32>::default();
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            v.put(Path::new(name), None, &s, i as u32, 40, 100);
        }
        assert_eq!(v.find(Path::new("a"), None, &s), None);
        assert!(v.find(Path::new("b"), None, &s).is_some() && v.find(Path::new("c"), None, &s).is_some());
        v.trim(0);
        assert!(v.find(Path::new("c"), None, &s).is_none());
    }
}
