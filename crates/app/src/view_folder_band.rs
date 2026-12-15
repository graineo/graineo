//! "Ordner ansehen" (⌘O) in the left panel (1.7): while a folder outside the library is only being viewed
//! (`Source::Browse`), the left panel starts with the block "OFFENER ORDNER" (view_folder_tree.rs `view_section`): the
//! folder with its path, a menu with "Unterordner einbeziehen", "Bewertungen als XMP" and "Ordner neu
//! einlesen", ✕ to close it, its subfolders, the limit note and a row "n Fotos · m neu" (the filter) with "+ Aufnehmen"; a help card in the menu explains what
//! is saved where. Below it the library stays open (1.8, user: BIBLIOTHEK, ORDNER, SAMMLUNGEN as in the library). The
//! former band below the top bar is gone; everything it offered is in the block.
//!
//! Only presentation: what is stored (develop edits always as a sidecar next to the photo, ratings only with the
//! switch) is decided elsewhere (`raw_app::save_settings`, `LibraryView::rate_images`).

use std::path::Path;

use eframe::egui;

use super::{LibraryView, Source};
#[cfg(test)]
use crate::lr;

/// Name of the viewed folder as the block shows it (last path component; the whole path for a root like "/").
pub fn folder_name(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| dir.display().to_string())
}

impl LibraryView {
    /// The folder only being viewed (⌘O), if any.
    pub fn viewed_folder(&self) -> Option<&Path> {
        match &self.source {
            Source::Browse(p) => Some(p.as_path()),
            _ => None,
        }
    }

    /// The block "OFFENER ORDNER" (see the module text).
    pub fn open_folder_block(&mut self, ui: &mut egui::Ui) {
        self.view_section(ui)
    }

    /// The folder opened with "Ordner ansehen", while it is open – also while another source of the library is shown
    /// (it stays in the block "OFFENER ORDNER" and in the spine until ✕; issue #45).
    pub fn open_viewed_folder(&self) -> Option<&Path> {
        self.view_tree.as_ref().map(|t| t.root.as_path())
    }

    /// Back to the open viewed folder (its spine button, issue #45): the folder or subfolder chosen last, as a grid.
    pub fn return_to_viewed_folder(&mut self) {
        let Some(rel) = self.view_tree.as_ref().map(|t| t.sel.clone()) else { return };
        let same = matches!(self.source, Source::Browse(_));
        self.view_select(&rel);
        self.want_grid(!same);
    }

    /// Which entries of the collapsed left panel's spine are the shown source: the viewed folder, "Alle Fotos",
    /// "Schnellsammlung", "Zuletzt importiert".
    pub fn spine_marks(&self) -> [bool; 4] {
        let marked = |q: Source| self.source_marked(&q);
        [self.viewed_folder().is_some(), marked(Source::All), marked(Source::Quick), marked(Source::Recent)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn block_names_the_folder() {
        assert_eq!(folder_name(&PathBuf::from("/Volumes/Karte/DCIM/100CANON")), "100CANON");
        assert_eq!(folder_name(&PathBuf::from("/Users/x/Bilder/")), "Bilder");
        assert_eq!(folder_name(&PathBuf::from("/")), "/");
    }

    /// The block draws its heading, the folder, the way in; ✕ leaves the folder; nothing is drawn while the
    /// library is shown.
    #[test]
    fn block_shows_the_folder_and_close_leaves_it() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
        let dir = sysdirs::temp_dir().join(format!("graineo-band-view-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..2 {
            image::RgbImage::from_pixel(24, 16, image::Rgb([60, 100, 80])).save(dir.join(format!("image-{i}.png"))).unwrap();
        }
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut b = LibraryView::new(&ctx);
        let library_before = b.library_photo_count();
        b.browse_folder(&dir, None);
        assert_eq!(b.viewed_folder(), Some(dir.as_path()));
        // review 5.3: the viewed photos never count as library photos ("Alle Fotos"); other tests may share the data
        // folder's library, so compare with the count before viewing
        assert_eq!(b.visible.len(), 2);
        assert_eq!(b.library_photo_count(), library_before);
        assert_eq!(b.library_photo_count() + 2, b.rows.len());
        assert_eq!(b.library_is_empty(), library_before == 0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(264.0, 600.0));
        let texts = |out: &egui::FullOutput| -> Vec<String> {
            out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) => Some(t.galley.text().to_string()), _ => None }).collect()
        };
        let mut frame = |b: &mut LibraryView, t: f64, events: Vec<egui::Event>| {
            crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(screen), time: Some(t), events, ..Default::default() }, |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    b.open_folder_block(ui);
                });
            })
        };
        // issue #45: "Alle Fotos" keeps the viewed folder open (spine and block); its button leads back to it
        b.show_source(Source::All);
        assert_eq!((b.viewed_folder(), b.open_viewed_folder()), (None, Some(dir.as_path())));
        assert!(!b.spine_marks()[0] && b.spine_marks()[1]);
        b.return_to_viewed_folder();
        assert_eq!(b.viewed_folder(), Some(dir.as_path()));
        assert_eq!(b.visible.len(), 2, "the viewed photos are back");
        let out = frame(&mut b, 0.0, vec![]);
        let all = texts(&out).join(" | ");
        let name = folder_name(&dir);
        for t in [name.as_str(), crate::tr("+ Aufnehmen"), &crate::tr("Offener Ordner").to_uppercase()] {
            assert!(all.contains(t), "{t}: {all}");
        }
        // ✕ at the right end of the folder row
        let close_pos = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("open-folder-close-rect"))).expect("close button").center();
        let press = |pressed| egui::Event::PointerButton { pos: close_pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut b, 1.0, vec![egui::Event::PointerMoved(close_pos), press(true)]);
        frame(&mut b, 1.05, vec![press(false)]);
        assert_eq!(b.viewed_folder(), None, "✕ leaves the viewed folder");
        assert!(b.source == Source::All);
        let out = frame(&mut b, 2.0, vec![]);
        assert!(!texts(&out).iter().any(|t| t.contains(&name)), "no block in the library");
    }
}
