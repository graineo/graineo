//! Keywords and "Metadaten kopieren/einfügen" for photos of a folder only being viewed: they have no library entry,
//! so their metadata goes into their XMP sidecar (`library::viewed_meta`), always – as their ratings, texts and
//! development do. One ⌘Z puts the sidecars back (`library_manage::Undo::Viewed`). A selection mixing library photos
//! and viewed ones is refused with the reason (one undo step per store).

use super::*;
use library::metadata_copy::{Clip, Scope};
use library::viewed_meta;

/// The keywords of the viewed photo shown in INFO, read from its sidecar once per change.
#[derive(Default)]
pub(super) struct Shown {
    key: Option<(i64, u64)>,
    keywords: Vec<(i64, String)>,
}

impl LibraryView {
    /// The sidecar of a viewed photo (`None`: not one of the viewed folder).
    pub(super) fn viewed_sidecar(&self, image: i64) -> Option<PathBuf> {
        let z = &self.rows[*self.index.get(&image)?];
        if z.folder != VIEW_FOLDER {
            return None;
        }
        let path = self.path_of(z);
        Some(library::sidecar::path(&path, &z.format, library::sync::raw_beside(&path, &z.format)))
    }

    /// All `images` are photos of the viewed folder (`Some(sidecars)`), none (`None`); a mix is refused (`Err`).
    pub(super) fn viewed_targets(&self, images: &[i64]) -> Result<Option<Vec<PathBuf>>, String> {
        let viewed: Vec<PathBuf> = images.iter().filter_map(|&b| self.viewed_sidecar(b)).collect();
        if viewed.is_empty() {
            Ok(None)
        } else if viewed.len() == images.len() {
            Ok(Some(viewed))
        } else {
            Err(crate::tr(view_folder_guard::NEEDS_LIBRARY).to_string())
        }
    }

    /// The keywords of a viewed photo as INFO shows them: (index, shown path).
    pub(super) fn viewed_keywords(&mut self, image: i64) -> Vec<(i64, String)> {
        let key = (image, self.text_generation);
        if self.viewed_shown.key != Some(key) {
            let kw = self.viewed_sidecar(image).map(|p| viewed_meta::keywords(&p)).unwrap_or_default();
            self.viewed_shown = Shown { key: Some(key), keywords: kw.into_iter().enumerate().map(|(i, k)| (i as i64, k)).collect() };
        }
        self.viewed_shown.keywords.clone()
    }

    /// Add or remove a keyword in the sidecars of viewed photos (in the background; ⌘Z puts them back).
    pub(super) fn change_viewed_keywords(&mut self, sidecars: Vec<PathBuf>, add: Option<String>, remove: Option<String>, label: String) {
        let (add, remove): (Vec<String>, Vec<String>) = (add.into_iter().collect(), remove.into_iter().collect());
        self.in_background(
            move |_| viewed_meta::change_keywords(&sidecars, &add, &remove),
            move |b, actions, r| {
                b.text_generation += 1;
                match r {
                    Ok(before) if !before.is_empty() => {
                        b.manage.push(library_manage::Undo::Viewed { label: label.clone(), images: Vec::new(), before });
                        b.last_was_rating = false;
                        actions.push(Action::Status(label.to_string()));
                    }
                    Ok(_) => {}
                    Err(e) => actions.push(Action::Status(crate::trf!("Stichwörter: {e}", e = e))),
                }
            },
        );
    }

    /// "Metadaten kopieren" from a viewed photo: what its sidecar carries, else its file (when read, see
    /// [`Self::viewed_file_read`]).
    pub(super) fn capture_viewed(&self, image: i64, scope: &Scope) -> Option<Clip> {
        let file = self.viewed_file(image);
        Some(viewed_meta::capture(&self.viewed_sidecar(image)?, file.as_deref(), image, scope))
    }

    /// The texts of a viewed photo's own file; `None` while they are read in the background.
    fn viewed_file(&self, image: i64) -> Option<Arc<library::meta_read::FileMeta>> {
        let z = &self.rows[*self.index.get(&image)?];
        self.file_meta.get(&self.path_of(z), self.quick_ctx.as_ref())
    }

    /// Has the file of a viewed photo been read (asks for it otherwise)?
    pub(super) fn viewed_file_read(&self, image: i64) -> bool {
        self.viewed_file(image).is_some()
    }

    /// "Metadaten einfügen" onto viewed photos.
    pub(super) fn paste_viewed(&mut self, clip: Clip, images: Vec<i64>, sidecars: Vec<PathBuf>, label: String) {
        self.meta_copy.paste_started();
        self.in_background(
            move |_| viewed_meta::paste(&clip, &sidecars),
            move |b, actions, r| {
                b.meta_copy.paste_finished();
                match r {
                Ok(before) => {
                    b.after_viewed_change(&images, actions);
                    if before.is_empty() {
                        actions.push(Action::Status(crate::tr("Metadaten eingefügt – nichts geändert").to_string()));
                    } else {
                        b.manage.push(library_manage::Undo::Viewed { label: label.clone(), images, before });
                        b.last_was_rating = false;
                        actions.push(Action::Status(label.to_string()));
                    }
                }
                Err(e) => actions.push(Action::Status(crate::trf!("Nicht gespeichert: {e}", e = e))),
                }
            },
        );
    }

    /// ⌘Z of a change of viewed photos' sidecars.
    pub(super) fn undo_viewed(&mut self, label: String, images: Vec<i64>, before: Vec<viewed_meta::Before>) {
        self.in_background(
            move |_| viewed_meta::restore(&before),
            move |b, actions, r| {
                b.after_viewed_change(&images, actions);
                b.manage_message = Some(match r {
                    Ok(()) => crate::trf!("Rückgängig: {a}", a = label),
                    Err(e) => crate::trf!("Nicht gespeichert: {e}", e = e),
                });
            },
        );
    }

    /// The sidecars of these viewed photos changed: their marks in the grid and the filmstrip follow, INFO reads
    /// again.
    fn after_viewed_change(&mut self, images: &[i64], actions: &mut Vec<Action>) {
        self.text_generation += 1;
        self.file_meta.forget_all();
        let mut values = Vec::new();
        for &image in images {
            let Some(p) = self.viewed_sidecar(image) else { continue };
            let w = match library::xmp::read(&p) {
                library::xmp::ReadResult::Ok(w) => w,
                _ => library::xmp::Values::default(),
            };
            let Some(&i) = self.index.get(&image) else { continue };
            let z = &mut Arc::make_mut(&mut self.rows)[i];
            if (z.stars, z.label) != (w.stars, w.label) {
                (z.stars, z.label) = (w.stars, w.label);
                let flag = z.flag;
                values.push((image, w.stars, flag, w.label));
                self.keep_viewed_rating(image, (w.stars, flag, w.label));
            }
        }
        if !values.is_empty() {
            actions.push(Action::Rated(values));
        }
    }
}
