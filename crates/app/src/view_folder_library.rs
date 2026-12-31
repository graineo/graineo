//! "Ordner ansehen" and the library (1.7, report from a Windows tester: look through a reportage in a viewed folder,
//! delete the bad ones, then take only the good ones into the library, later a few more).
//!
//! - **One photo, one record:** a photo of the viewed folder that has a library entry is shown with its library row
//!   (stars, flag, label, develop settings of the library; changes go to the library, no second sidecar state). Its
//!   row of the viewed folder stays in the list of rows but is not shown ([`Split`]). The order stays the same (both
//!   rows have the same name), so a photo taken in keeps its place.
//! - **Mark:** such a photo carries a small library mark on the tile and in the filmstrip ([`paint_library_mark`]).
//! - **"Alle | Nicht in der Bibliothek":** a choice in the block "ORDNER ANSEHEN" (kept for the session).
//! - **Adding a selection:** "Auswahl zur Bibliothek hinzufügen …" (context menu, and the block's button while several
//!   photos without an entry are selected) opens the import with exactly these photos checked; "Hinzufügen" then
//!   takes only them and marks the folder as partly added (`library::manage::PARTIAL`): the sync takes in nothing
//!   else there, not even files that turn up later. More photos of the folder can be added the same way.
//! - **"In der Bibliothek zeigen"** (context menu of a photo with an entry): its library folder, the photo active.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use eframe::egui;
use library::db::Row;

use super::{LibraryView, Source, VIEW_FOLDER};
use crate::lr;

/// Which photos of the viewed folder are in the library (rebuilt with the viewed rows and after every reload).
#[derive(Default)]
pub struct Split {
    /// library folders shown with the viewed folder: the folder itself, with "Unterordner einbeziehen" those below it
    folders: HashSet<i64>,
    /// file IDs of viewed rows whose photo has a library entry: the library row stands for them
    shadowed: HashSet<i64>,
    /// "Nicht in der Bibliothek": only the photos without an entry (for the session, like the folder's sort order)
    pub only_new: bool,
    /// names of viewed photos whose content is in the library at another place (not new, "Hinzufügen" would skip them)
    twins: HashSet<String>,
    /// what [`twins`](Self::twins) was computed for: folder, number of photos without an entry, library load
    twins_key: Option<(PathBuf, usize, u64)>,
    /// the running comparison (background): its key and the names it found
    twins_rx: Option<(Option<(PathBuf, usize, u64)>, std::sync::mpsc::Receiver<HashSet<String>>)>,
}

/// The extra entry of a photo's context menu while a folder is viewed.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowseMenu {
    /// a photo without a library entry: "… zur Bibliothek hinzufügen …" with this text
    Add(String),
    /// a photo of the library: "In der Bibliothek zeigen"
    Show,
}

impl Split {
    /// Is the row shown while the folder is viewed?
    pub fn shows(&self, z: &Row) -> bool {
        if z.folder == VIEW_FOLDER {
            !self.shadowed.contains(&z.file) && !(self.only_new && self.twins.contains(&z.name))
        } else {
            !self.only_new && self.folders.contains(&z.folder)
        }
    }
}

/// Comparison key of a folder path ([`library::path_key`]: NFC, '/' as separator, case folded on Windows) with one
/// '/' at the end, for the viewed folder and the library's folder paths alike.
pub(crate) fn dir_key(dir: &str) -> String {
    format!("{}/", library::path_key(dir).trim_end_matches('/'))
}

/// `dir` as a comparison key (see [`dir_key`]).
fn folder_key(dir: &std::path::Path) -> String {
    dir_key(&dir.to_string_lossy())
}

impl LibraryView {
    /// Rebuild [`Split`] from the viewed rows and the library rows (after listing the folder and after a reload).
    /// A viewed photo that got a library entry (just imported, or taken in by the sync) is replaced by its library row
    /// in the active photo and the selection, so nothing jumps.
    pub(super) fn view_lib_update(&mut self) {
        let Some(dir) = self.view_tree.as_ref().map(|t| t.shown_dir()) else {
            self.view_lib.folders.clear();
            self.view_lib.shadowed.clear();
            return;
        };
        let recursive = self.viewed_listing.as_ref().is_some_and(|l| l.recursive);
        let base = folder_key(&dir);
        let folders: HashSet<i64> = self
            .folder_paths
            .iter()
            .filter(|(id, _)| **id != VIEW_FOLDER)
            .filter(|(_, p)| {
                let p = dir_key(p);
                p == base || (recursive && p.starts_with(&base))
            })
            .map(|(id, _)| *id)
            .collect();
        // library photos of these folders by path
        let mut by_path: HashMap<String, i64> = HashMap::new();
        if !folders.is_empty() {
            for z in self.rows.iter().filter(|z| z.copy.is_none() && folders.contains(&z.folder)) {
                if let Some(p) = self.folder_paths.get(&z.folder) {
                    by_path.insert(format!("{}{}", dir_key(p), library::path_key(&z.name)), z.image);
                }
            }
        }
        let mut shadowed: HashSet<i64> = HashSet::new();
        let mut to_library: HashMap<i64, i64> = HashMap::new();
        for z in self.rows.iter().filter(|z| z.folder == VIEW_FOLDER) {
            let key = format!("{base}{}", library::path_key(&z.name));
            if let Some(&b) = by_path.get(&key) {
                shadowed.insert(z.file);
                if z.copy.is_none() {
                    to_library.insert(z.image, b);
                }
            }
        }
        let changed = shadowed != self.view_lib.shadowed || folders != self.view_lib.folders;
        self.view_lib.folders = folders;
        self.view_lib.shadowed = shadowed;
        if let Some(b) = self.active.and_then(|a| to_library.get(&a)) {
            self.active = Some(*b);
        }
        if self.selection.iter().any(|b| to_library.contains_key(b)) {
            self.selection = self.selection.iter().map(|b| *to_library.get(b).unwrap_or(b)).collect();
        }
        if changed {
            self.refilter = true;
        }
        self.view_twins_start();
    }

    /// Compare the photos without an entry with the library by content (background; a copy imported elsewhere is not
    /// "new"). Restarted when the folder, those photos or the library changed.
    fn view_twins_start(&mut self) {
        let Some(dir) = self.view_tree.as_ref().map(|t| t.shown_dir()) else { return };
        let files: Vec<(String, u64)> = self.rows.iter().filter(|z| z.folder == VIEW_FOLDER && z.copy.is_none() && !self.view_lib.shadowed.contains(&z.file)).filter_map(|z| z.size.map(|s| (z.name.clone(), s as u64))).collect();
        let key = (dir.clone(), files.len(), self.loader.applied);
        if self.view_lib.twins_key.as_ref() == Some(&key) || self.view_lib.twins_rx.as_ref().is_some_and(|(k, _)| k.as_ref() == Some(&key)) {
            return;
        }
        if files.is_empty() || !library::db::CATALOG {
            self.view_lib.twins_key = Some(key);
            self.view_lib.twins.clear();
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.quick_ctx.clone();
        sysdirs::thread::background("view-folder-twins", move || {
            let found = library::db::Db::read_only(&library::db_path())
                .map(|db| {
                    let paths: Vec<(PathBuf, u64)> = files.iter().map(|(n, s)| (dir.join(n), *s)).collect();
                    library::folder_model::known_by_content(&db, &paths).into_iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect()
                })
                .unwrap_or_default();
            let _ = tx.send(found);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        self.view_lib.twins_rx = Some((Some(key), rx));
    }

    /// Take the finished comparison (every frame while the viewed folder is open).
    pub(super) fn view_twins_poll(&mut self) {
        let Some((key, rx)) = &self.view_lib.twins_rx else { return };
        let Ok(found) = rx.try_recv() else { return };
        let key = key.clone();
        self.view_lib.twins_rx = None;
        if found != self.view_lib.twins {
            self.view_lib.twins = found;
            self.refilter = true;
        }
        self.view_lib.twins_key = key;
    }

    /// Is the row shown in the viewed folder (`Source::Browse`)?
    pub(super) fn view_shows(&self, z: &Row) -> bool {
        self.view_lib.shows(z)
    }

    /// Does the photo carry the library mark (a folder is viewed and the photo is its library row)?
    pub fn in_library_mark(&self, image: i64) -> bool {
        matches!(self.source, Source::Browse(_)) && image > 0 && self.index.get(&image).is_some_and(|&i| self.view_lib.folders.contains(&self.rows[i].folder))
    }

    /// "Nicht in der Bibliothek" chosen?
    pub fn view_only_new(&self) -> bool {
        self.view_lib.only_new
    }

    /// How many photos of the viewed folder have no library entry (each file once, a RAW+JPEG pair as one photo).
    pub fn view_new_count(&self) -> usize {
        let raw_file = |z: &Row| z.jpeg_for.filter(|_| self.stack).and_then(|raw| self.index.get(&raw)).map(|&i| self.rows[i].file);
        let new = self.rows.iter().filter(|z| z.folder == VIEW_FOLDER && !self.view_lib.shadowed.contains(&z.file) && !self.view_lib.twins.contains(&z.name));
        new.map(|z| raw_file(z).unwrap_or(z.file)).collect::<HashSet<_>>().len()
    }

    /// "Alle" / "Nicht in der Bibliothek".
    pub fn set_view_only_new(&mut self, on: bool) {
        if self.view_lib.only_new != on {
            self.view_lib.only_new = on;
            self.refilter = true;
        }
    }

    /// Paths of the viewed photos (without a library entry) among `images`, each file once.
    fn viewed_paths(&self, images: &[i64]) -> Vec<PathBuf> {
        let mut seen: HashSet<i64> = HashSet::new();
        images
            .iter()
            .filter_map(|b| self.index.get(b).map(|&i| &self.rows[i]))
            .filter(|z| z.folder == VIEW_FOLDER && seen.insert(z.file))
            .map(|z| self.path_of(z))
            .collect()
    }

    /// The photos the block's button takes: the viewed photos (without an entry) of a selection of several photos;
    /// empty without one (the button then takes the whole folder).
    pub fn view_add_selection(&self) -> Vec<PathBuf> {
        if self.selection.len() < 2 || !matches!(self.source, Source::Browse(_)) {
            return Vec::new();
        }
        let sel: Vec<i64> = self.selection.iter().copied().collect();
        self.viewed_paths(&sel)
    }

    /// The extra context menu entry for `image` while a folder is viewed.
    pub fn browse_menu(&self, image: i64) -> Option<BrowseMenu> {
        if !matches!(self.source, Source::Browse(_)) {
            return None;
        }
        if image > 0 {
            return self.in_library_mark(image).then_some(BrowseMenu::Show);
        }
        // without the catalogue (`library::db::CATALOG`) there is no library to add to
        if !library::db::CATALOG {
            return None;
        }
        let several = self.selection.len() > 1 && self.selection.contains(&image);
        Some(BrowseMenu::Add(if several { crate::tr("Auswahl zur Bibliothek hinzufügen …") } else { crate::tr("Foto zur Bibliothek hinzufügen …") }.to_string()))
    }

    /// "Auswahl zur Bibliothek hinzufügen …": the import with the viewed photos of the target checked (the shown folder
    /// as its source). Photos already in the library are left out; none left: a note in the status line.
    pub(super) fn add_target_to_library(&mut self, ctx: &egui::Context) -> Option<String> {
        let target = self.target();
        let paths = self.viewed_paths(&target);
        if paths.is_empty() {
            return Some(crate::tr("Die gewählten Fotos sind schon in der Bibliothek").to_string());
        }
        self.add_paths_to_library(ctx, paths);
        None
    }

    /// The import window for these photos of the shown folder (checked; the folder is the source).
    pub(super) fn add_paths_to_library(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let Some(dir) = self.view_tree.as_ref().map(|t| t.shown_dir()) else { return };
        engine::log(&format!("view folder: {} photos of {} to the library", paths.len(), dir.display()));
        self.import_selection(ctx, dir, paths.into_iter().collect());
    }
}

/// The library mark on a photo (top right, 4 pt in): a small badge with the symbol of "Alle Fotos", on
/// [`lr::PANEL_FLOAT`] like the other badges. The photo is not dimmed. Returns its rect (for the tooltip).
pub fn paint_library_mark(p: &egui::Painter, photo: egui::Rect) -> egui::Rect {
    let size = egui::vec2(18.0, 16.0);
    let r = egui::Rect::from_min_size(egui::pos2(photo.right() - 4.0 - size.x, photo.top() + 4.0), size);
    p.rect_filled(r, 2.0, lr::PANEL_FLOAT());
    lr::paint_icon(p, egui::Rect::from_center_size(r.center(), egui::vec2(10.0, 10.0)), lr::Icon::SquaresFour, lr::TEXT_STRONG());
    r
}

/// Tooltip of the library mark.
pub fn mark_tip() -> &'static str {
    crate::tr("In der Bibliothek")
}

#[cfg(test)]
impl LibraryView {
    /// Window tests: what the split knows (for messages of failed tests).
    pub fn view_lib_debug(&self) -> String {
        let base = self.view_tree.as_ref().map(|t| folder_key(&t.shown_dir())).unwrap_or_default();
        let paths: Vec<&String> = self.folder_paths.values().filter(|p| p.contains("graineo-view-add")).collect();
        format!("base {base} folders {:?} shadowed {} paths {paths:?} rows {}", self.view_lib.folders, self.view_lib.shadowed.len(), self.rows.len())
    }
}

#[cfg(test)]
mod key_tests {
    use super::dir_key;

    #[test]
    fn windows_style_paths_give_the_same_key() {
        // the viewed folder from the file dialog (backslashes, no end separator) and the library's folder path
        // (backslashes with '/' at the end, or all '/') must match
        let viewed = dir_key(r"D:\Fotos\2024");
        assert_eq!(viewed, dir_key(r"D:\Fotos\2024/"));
        assert_eq!(viewed, dir_key("D:/Fotos/2024/"));
        assert_eq!(viewed, dir_key(r"D:\Fotos\2024\"));
        assert_eq!(viewed, library::path_key("D:/Fotos/2024/"));
        // a file below it: folder key + name key
        assert_eq!(format!("{viewed}{}", library::path_key("IMG_1.CR3")), format!("{}{}", dir_key(r"D:\Fotos\2024/"), library::path_key("IMG_1.CR3")));
        // case is folded on Windows only (NTFS is case-insensitive)
        assert_eq!(dir_key(r"d:\fotos\2024") == viewed, cfg!(windows));
    }
}
