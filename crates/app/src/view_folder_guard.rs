//! Photos of a folder only being viewed ("Ordner ansehen", `Source::Browse`) have no library entry. Functions that
//! need one (collections, stacks, virtual copies, capture time, similar photos, rename and move with their
//! journal, "show in library folder", removing from the library) refuse them the same way: the entry is greyed with
//! the reason as a tooltip, a key or a drop puts the reason in the status line; nothing is written, there is no undo
//! step and no error dialog. Exporting, printing, developing, rating, keywords, texts and copying/pasting metadata
//! (always into the XMP sidecar next to the photo, `view_folder_meta.rs`), "Show in Finder" and moving to the Trash
//! keep working.
//!
//! New functions that act on library photos: check [`needs_library`] (or [`Menu::needs_library`] for a context menu
//! entry) before writing and show [`NEEDS_LIBRARY`].

use eframe::egui;

use super::{LibraryView, Menu, QUICK_REFUSED};

/// The reason, the same everywhere (tooltip, status line; the quick collection uses it too).
pub const NEEDS_LIBRARY: &str = QUICK_REFUSED;

/// The reason, translated: in the browser version, which has no library at all, that the library is only in the
/// desktop app (`web_limits`); on the desktop "Erst zur Bibliothek hinzufügen".
pub fn reason() -> String {
    crate::web_limits::reason(crate::web_limits::Feature::Library).unwrap_or_else(|| crate::tr(NEEDS_LIBRARY).to_string())
}

/// Is this the ID of a photo of a viewed folder? Only `view_id` hands out negative IDs; library IDs are row IDs
/// (> 0).
pub fn viewed(image: i64) -> bool {
    image < 0
}

/// Does any of these photos lack the library entry the function needs?
pub fn needs_library(images: &[i64]) -> bool {
    images.iter().any(|&b| viewed(b))
}

/// The reason as a tooltip over a widget greyed because it needs the library (a disabled widget reports no hover
/// itself).
pub fn why_tip(ui: &egui::Ui, resp: &egui::Response) {
    let probe = ui.interact(resp.rect, resp.id.with("needs-library"), egui::Sense::hover());
    crate::lr::hover_tip(ui, &probe, &reason());
}

impl Menu {
    /// Does this context menu command need a library entry for its photos?
    pub fn needs_library(self) -> bool {
        matches!(
            self,
            Menu::Quick | Menu::VirtualCopy | Menu::MergeHdr | Menu::MergeFocus | Menu::MergeHdrAll | Menu::Similar | Menu::Best | Menu::Time | Menu::Reread | Menu::Rename | Menu::Move | Menu::CopyTo | Menu::ShowFolder | Menu::RemoveFromLibrary | Menu::RemoveFromCollection | Menu::ToCollection(_) | Menu::NewCollection
        )
    }
}

impl LibraryView {
    /// The reason if a command needing the library is refused for these photos (`None`: it may go ahead).
    pub(super) fn refuse_viewed(&self, images: &[i64]) -> Option<String> {
        needs_library(images).then(reason)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Action, Dialog, Source};
    use super::*;
    use std::path::Path;

    fn png(p: &Path) {
        sysdirs::vfs::create_dir_all(p.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(24, 16, image::Rgb([60, 100, 80])).save(p).unwrap();
    }

    #[test]
    fn which_commands_need_the_library() {
        let need = [Menu::Quick, Menu::VirtualCopy, Menu::Similar, Menu::Time, Menu::Reread, Menu::Rename, Menu::Move, Menu::CopyTo, Menu::ShowFolder, Menu::RemoveFromLibrary, Menu::RemoveFromCollection];
        let free = [Menu::CopyMetadata, Menu::PasteMetadata, Menu::MetadataTemplates, Menu::Export, Menu::Print, Menu::Finder, Menu::Delete, Menu::CopySettings, Menu::PasteSettings, Menu::Auto(0), Menu::UpdateProcess];
        assert!(need.iter().all(|m| m.needs_library()));
        assert!(free.iter().all(|m| !m.needs_library()));
        assert!(needs_library(&[3, -2]) && !needs_library(&[3, 4]) && !needs_library(&[]));
    }

    /// A viewed folder: every library-only command refuses with the reason in the status line; no dialog, no
    /// question, no background job, no undo step, the source stays the viewed folder. Before: rename closed
    /// silently, "show in library folder" did nothing, capture time and "remove from library" ran against the
    /// database without a matching entry, keywords and collections failed with a database error.
    #[test]
    fn library_commands_refused_while_viewing() {
        assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
        // the view's database writer is shared with the apps of the other tests: its "busy" must be this test's own
        let _app_lock = crate::ui_test::app_lock();
        let root = sysdirs::temp_dir().join(format!("graineo-view-guard-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&root);
        png(&root.join("a.png"));
        png(&root.join("b.png"));
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        // Opening the view may start a job of its own (RAW+JPEG pairs of other tests in the shared test library get
        // their marks adopted): let it finish, the check below is about what the commands start.
        let settled = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while !b.db_writer.all_written() && sysdirs::clock::Instant::now() < settled {
            sysdirs::thread::sleep(std::time::Duration::from_millis(5));
        }
        for finished in b.db_writer.fetch(&ctx) {
            finished(&mut b, &mut Vec::new());
        }
        b.browse_folder(&root, None);
        // the photos of the viewed folder (the shared test library may hold photos of other tests next to them)
        let ids: Vec<i64> = b.rows.iter().filter(|z| z.folder == super::super::VIEW_FOLDER).map(|z| z.image).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.iter().all(|&i| viewed(i)), "viewed photos carry negative IDs: {ids:?}");
        assert!(b.needs_library(&ids));
        b.active = ids.first().copied();
        let undo_before = b.manage.undo.len();
        let ops_before = b.ops;
        let reason = crate::tr(NEEDS_LIBRARY).to_string();
        for m in [Menu::Quick, Menu::VirtualCopy, Menu::Similar, Menu::Time, Menu::Reread, Menu::Rename, Menu::Move, Menu::CopyTo, Menu::ShowFolder, Menu::RemoveFromLibrary] {
            let mut actions = Vec::new();
            b.menu(m, &ctx, &mut actions);
            assert!(matches!(actions.as_slice(), [Action::Status(t)] if *t == reason), "{m:?}: {:?}", actions.len());
            assert!(b.dialog.is_none() && b.manage.ask.is_none() && b.similar_state.is_none(), "{m:?} opened something");
            assert!(matches!(b.source, Source::Browse(_)), "{m:?} left the viewed folder");
        }
        // drop onto a collection, a new collection with the selection, bundling: refused before any job
        b.drop_on_collection(1, ids.clone());
        assert_eq!(b.manage_message.take().as_deref(), Some(reason.as_str()));
        b.selection = ids.iter().copied().collect();
        b.nothing_selected = false;
        b.nothing_selected = false;
        b.ask_new_collection(library::manage::COLLECTION, None);
        assert!(matches!(&b.manage.ask, Some(super::super::library_manage::Ask::NewCollection { with_selection: false, selected, .. }) if selected.is_empty()), "a new collection never takes viewed photos");
        b.manage.ask = None;
        let mut actions = Vec::new();
        b.series_command(super::super::library_series::StackCmd::Group, ids[0], &mut actions);
        assert!(matches!(actions.as_slice(), [Action::Status(t)] if *t == reason));
        assert_eq!((b.manage.undo.len(), b.ops), (undo_before, ops_before), "no undo step, no operation");
        assert!(!b.db_writer.busy(), "no background job started");
        assert!(!matches!(b.dialog, Some(Dialog::Error(_))));
        let _ = sysdirs::vfs::remove_dir_all(&root);
    }

    /// "Beste Fotos" on a viewed folder: refused, the folder stays (before: an empty view with the welcome page).
    /// Several viewed photos selected: a field not every photo knows, or with different values, is "‹verschieden›".
    #[test]
    fn best_refused_and_differing_fields_while_viewing() {
        assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
        let root = std::env::temp_dir().join(format!("graineo-view-best-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        png(&root.join("a.png"));
        png(&root.join("b.png"));
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        b.browse_folder(&root, None);
        let idx: Vec<usize> = (0..b.rows.len()).filter(|&i| b.rows[i].folder == super::super::VIEW_FOLDER).collect();
        assert_eq!(idx.len(), 2);
        b.best_request(None);
        assert!(matches!(b.source, Source::Browse(_)), "the viewed folder stays");

        let ids: Vec<i64> = idx.iter().map(|&i| b.rows[i].image).collect();
        b.selection = ids.iter().copied().collect();
        b.nothing_selected = false;
        b.active = Some(ids[0]);
        // same camera, the exposure only known for the active photo, different sizes
        for (n, &i) in idx.iter().enumerate() {
            std::sync::Arc::make_mut(&mut b.rows)[i].camera = Some("SIGMA DP3 Merrill".into());
            std::sync::Arc::make_mut(&mut b.rows)[i].width = Some(4704 - n as i64);
            std::sync::Arc::make_mut(&mut b.rows)[i].height = Some(3136);
        }
        std::sync::Arc::make_mut(&mut b.rows)[idx[0]].iso = Some(100);
        let c = b.meta_differing();
        assert!(!c.contains(&crate::tr("Kamera")), "same camera: one value");
        assert!(c.contains(&crate::tr("Belichtung")), "known for one photo only");
        assert!(c.contains(&crate::tr("Maße")), "different sizes");
        // values read in later change the comparison (no stale cache)
        std::sync::Arc::make_mut(&mut b.rows)[idx[1]].camera = Some("SIGMA dp2 Quattro".into());
        assert!(b.meta_differing().contains(&crate::tr("Kamera")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
