//! Pasting settings onto photos whose original is not reachable (network drive disconnected).
//!
//! The library is the main store, so the settings go there at once; the sidecar waits in the queue of
//! `library::store` and the previews wait as notes of `library::preview::renew` until the drive is back. Left out are
//! only photos whose current settings nobody can know without the file: an X3F without settings of its own (its start
//! values from SIGMA Photo Pro or the camera are inside the file) and a photo whose sidecar was never read.

use engine::image_kind::{self, ImageKind};

use crate::App;

impl App {
    /// The photos of a paste: (those that take it, number left out because the original is needed first).
    pub(crate) fn paste_targets(&self, indices: Vec<usize>) -> (Vec<usize>, usize) {
        let (on, off): (Vec<usize>, Vec<usize>) = indices.into_iter().partition(|&i| {
            self.entries.get(i).is_none_or(|e| {
                // by name only: the file cannot be asked
                let kind = image_kind::from_extension(e.path.extension().and_then(|x| x.to_str()).unwrap_or(""));
                e.state != 2 || kind.editable() && library::store::develop_known(e.file, e.copy.as_deref(), kind == ImageKind::Foveon)
            })
        });
        (on, off.len())
    }

    /// The previews of the photos among `targets` that are not reachable are made again once they are.
    pub(crate) fn note_offline_edits(&mut self, targets: &[usize]) {
        let files: Vec<i64> = targets.iter().filter_map(|&i| self.entries.get(i)).filter(|e| e.state == 2).map(|e| e.file).collect();
        if !files.is_empty() {
            self.lib.note_offline_edits(files);
        }
    }
}

impl crate::library_ui::LibraryView {
    fn note_offline_edits(&mut self, files: Vec<i64>) {
        self.in_background(
            move |db| library::preview::renew::note_edited(db, &files).map_err(|e| e.to_string()),
            |_, _, r| {
                if let Err(e) = r {
                    engine::log(&format!("previews of unreachable photos not noted: {e}"));
                }
            },
        );
    }
}
