//! Photos keep their identity when their path changes (rename, move, ⌘Z of either): what the app remembers by path in
//! this session follows, or is dropped where it is read again anyway. With a swap (`a` ↔ `b`) a path belongs to another
//! photo afterwards, so nothing may stay behind under the old one.

use std::path::PathBuf;

use crate::library_ui::SourceImage;

impl crate::App {
    /// Before the photo list is rebuilt from `list`: the entries whose photo has another path now take it, so a change
    /// not saved yet goes to the right photo.
    pub(crate) fn follow_renamed(&mut self, list: &[SourceImage]) {
        let now: std::collections::HashMap<i64, &PathBuf> = list.iter().filter(|q| q.file > 0).map(|q| (q.image, &q.path)).collect();
        let mut paths = Vec::new();
        for e in self.entries.iter_mut().filter(|e| e.file > 0) {
            if let Some(p) = now.get(&e.image).filter(|p| ***p != e.path) {
                paths.push(std::mem::replace(&mut e.path, (*p).clone()));
                paths.push(e.path.clone());
            }
        }
        if paths.is_empty() {
            return;
        }
        // read again from the library or the file
        for p in &paths {
            self.history.forget_path(p);
            self.auto_state.forget_path(p);
            self.lens_profiles.remove(p);
            crate::photo_state::forget(p);
        }
        crate::focus_frame::forget();
    }

    /// Files of the library have new paths: what is kept by path on disk follows.
    pub(crate) fn paths_changed(&mut self, moved: &[(PathBuf, PathBuf)]) {
        self.lib.exposure_comp.forget();
        self.export_history.renamed(moved);
    }
}
