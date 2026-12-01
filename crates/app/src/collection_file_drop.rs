//! Files and folders dragged from the Finder straight onto a collection of the left panel: added in place like
//! "Hinzufügen" of the import window ([`library::card_import::add_dropped`]) and put into exactly this collection,
//! without the window. Only plain collections take a drop (also inside sets); sets, smart collections, duplicate
//! collections and albums of Apple Photos are no target. A drop anywhere else opens the import window as before.
//!
//! The system tells the window neither where files are dragged nor where they are dropped (winit only reports that
//! files hover), so the pointer is read from the system while files hover and at the drop.
//!
//! Test aids (only with `GRAINEO_DATA_DIR`): `GRAINEO_LIBRARY_TEST="filehover=<collection>"` highlights a collection
//! as if files hovered over it; `"filedrop=<collection>:<path>|<path>"` drops these paths on it, as the drop does.

use std::path::PathBuf;

use eframe::egui;

use super::*;

/// The pointer in the window's points while the system drags files over it (`None`: not known on this system).
fn pointer_in_window(ctx: &egui::Context) -> Option<egui::Pos2> {
    #[cfg(target_os = "macos")]
    {
        use objc2::{msg_send, runtime::AnyClass, runtime::AnyObject};
        use objc2_core_foundation::{CGPoint, CGRect};
        let inner = ctx.input(|i| i.viewport().inner_rect)?;
        // SAFETY: class methods of AppKit without side effects; read on the UI thread
        let (p, height) = unsafe {
            let event = AnyClass::get(c"NSEvent")?;
            let screen = AnyClass::get(c"NSScreen")?;
            let p: CGPoint = msg_send![event, mouseLocation];
            let screens: *mut AnyObject = msg_send![screen, screens];
            if screens.is_null() {
                return None;
            }
            let first: *mut AnyObject = msg_send![screens, firstObject];
            if first.is_null() {
                return None;
            }
            let frame: CGRect = msg_send![first, frame];
            (p, frame.size.height)
        };
        // AppKit counts from the bottom of the main screen, egui from the top
        return Some(egui::pos2(p.x as f32 - inner.left(), (height - p.y) as f32 - inner.top()));
    }
    #[cfg(not(target_os = "macos"))]
    ctx.input(|i| i.pointer.latest_pos())
}

static TEST_HOVER: std::sync::Mutex<Option<i64>> = std::sync::Mutex::new(None);

impl LibraryView {
    /// A collection that takes dropped files: plain, not the duplicates of a collection, not an album of Apple Photos.
    fn takes_files(&self, id: i64) -> bool {
        self.collections.iter().any(|c| c.id == id && c.kind == 0 && !c.duplicates && !c.apple && Some(c.id) != self.quick_id)
    }

    /// Collection row drawn (collection_drag.rs): highlighted as a drop target while files hover over it.
    pub(super) fn file_drop_row(&mut self, ui: &egui::Ui, id: i64, rect: egui::Rect) {
        if !self.takes_files(id) {
            return;
        }
        self.file_drop_pass = ui.ctx().cumulative_pass_nr();
        let test = *TEST_HOVER.lock().unwrap_or_else(|e| e.into_inner()) == Some(id);
        let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        if test || (hovering && pointer_in_window(ui.ctx()).is_some_and(|p| rect.contains(p))) {
            // the look of a drop target of the panel (photos dragged onto a collection)
            ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(1.0, crate::lr::gray(0xe0)), egui::StrokeKind::Inside);
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// Files dropped on the window: the collection under the pointer that takes them, if the panel was drawn just now.
    pub fn collection_under_drop(&self, ctx: &egui::Context) -> Option<i64> {
        if ctx.cumulative_pass_nr().saturating_sub(self.file_drop_pass) > 2 {
            return None;
        }
        let p = pointer_in_window(ctx)?;
        self.collection_drag.row_at(p).filter(|&id| self.takes_files(id))
    }

    /// Add the dropped files and folders in place and put them into the collection; one line as the result, ⌘Z takes
    /// them out of the collection again (they stay in the library).
    pub fn drop_files_on_collection(&mut self, id: i64, paths: Vec<PathBuf>) {
        let name = self.collections.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
        self.in_background(
            move |db| {
                let path = db.path.clone();
                let open = || library::db::Db::open(&path).map_err(|e| e.to_string());
                let mut e = library::card_import::add_dropped(&open, &paths, library::card_import::CollectionTarget::Nothing);
                if let Some(x) = e.catalog_error.take() {
                    return Err(x);
                }
                let (n, snap) = library::manage::add_to_collection(db, id, &e.images).map_err(|x| x.to_string())?;
                e.collection = Some((name, n));
                Ok((e, snap))
            },
            move |b, actions, r| match r {
                Ok((e, snap)) => {
                    b.after_collections_changed();
                    let text = if e.images.is_empty() {
                        crate::tr("Keine Fotos darin").to_string()
                    } else {
                        import_ui::finished_line(library::card_import::Mode::InPlace, &e, 0)
                    };
                    actions.push(Action::Status(text.clone()));
                    if e.collection.as_ref().is_some_and(|c| c.1 > 0) {
                        b.manage.push(library_manage::Undo::Added { label: text, snap });
                    }
                    b.not_in_catalog.trigger_research();
                    b.reload_then(|_, _| {});
                }
                Err(x) => b.dialog = Some(Dialog::Error(x)),
            },
        );
    }

    /// Test aids, see the module.
    pub(super) fn file_drop_test(&mut self, key: &str, v: &str) {
        let id_of = |b: &LibraryView, n: &str| b.collections.iter().find(|c| c.name == n.trim()).map(|c| c.id);
        match key {
            "filehover" => *TEST_HOVER.lock().unwrap_or_else(|e| e.into_inner()) = id_of(self, v),
            "filedrop" => {
                let Some((n, paths)) = v.split_once(':') else { return };
                if let Some(id) = id_of(self, n).filter(|&id| self.takes_files(id)) {
                    self.drop_files_on_collection(id, paths.split('|').map(PathBuf::from).collect());
                }
            }
            _ => {}
        }
    }
}
