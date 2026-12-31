//! Managing the library in the left panel: remove folders and photos from the library, the list of imports,
//! create, rename, move and delete collections, sets, smart collections, keywords and people, and dragging
//! photos onto a collection.
//!
//! Rules for everything that removes entries: the files stay untouched; a dialog names what is lost; the
//! writing runs in the background (`library_writer`), the UI never waits; ⌘Z puts it back
//! (`library::manage::undo`).

use super::*;
use library::manage::{self, Loss, Snapshot};

#[path = "keyword_arrange.rs"]
mod keyword_arrange;

/// Limits of the ⌘Z stack of the management: at most this many steps and rows (older steps drop out).
const UNDO_STEPS: usize = 50;
const UNDO_ROWS: usize = 200_000;

/// Photos dragged from the grid or the filmstrip (egui drag and drop payload).
#[derive(Clone, Debug)]
pub struct PhotoDrag {
    pub images: Vec<i64>,
    /// file of the photo grabbed (thumbnail of the drag image)
    pub file: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    Collection(i64),
    Keyword(i64),
}

/// Open question of the management (one at a time).
pub(super) enum Ask {
    RemoveFolder { root: i64, rel: String, name: String, loss: Option<Result<Loss, String>> },
    /// `pairs`: what happens to RAW+JPEG pairs among them (`PairScope::lines`), `pictures`: photos as counted in the grid
    RemovePhotos { images: Vec<i64>, pictures: usize, pairs: Vec<String>, loss: Option<Result<Loss, String>> },
    /// remove merged photos (HDR) that carry work of their own; `undo`: asked by ⌘Z of the step that made them
    RemoveMerge { files: Vec<i64>, name: String, lines: Vec<String>, undo: bool },
    /// `shown`: the photos are all that is shown, in the order shown ("Als Sammlung ordnen …"), not the selection
    NewCollection { kind: i64, name: String, parent: Option<i64>, with_selection: bool, selected: Vec<i64>, shown: bool },
    Rename { target: Target, name: String },
    /// renaming a keyword onto a name that exists at the same place: merge `from` into `into`
    MergeKeyword { from: i64, into: i64 },
    /// merging several keywords into one (dialog "Stichwörter ordnen …", ⌥-drag)
    MergeKeywords { from: Vec<i64>, into: i64 },
    /// "never export" marks from the Lightroom catalog: the keywords that would be marked (background)
    LightroomMarks { ids: Option<Result<Vec<i64>, String>> },
    /// applying suggestions for ordering: (change, shown text), photos touched (background)
    ApplySuggestions { items: Vec<(library::keyword_suggest::Change, String)>, impact: Option<Result<usize, String>> },
    /// deleting a keyword with terms below it: everything, or only it (its children move up one level)
    DeleteKeyword { id: i64, name: String, keep_children: bool, loss: Option<Result<(usize, usize, usize), String>> },
    Delete { target: Target, name: String, detail: Option<Result<String, String>> },
    MoveKeyword { id: i64, filter: String },
    Imports { list: Option<Result<Vec<manage::Import>, String>> },
    RemoveImport { run: i64, label: String, entry_only: bool, loss: Option<Result<Loss, String>> },
}

pub(super) enum Undo {
    Snap { label: String, snap: Snapshot, keywords: bool, smart: bool },
    /// own order of collections (collection_order_ui.rs): only the list is loaded again afterwards
    Order { label: String, snap: Snapshot },
    /// own sequence of the photos of a collection (grid_reorder.rs): the positions of the rows a move changed
    Sequence { label: String, collection: i64, before: library::collection_sequence::State },
    Added { label: String, snap: Snapshot },
    Quick { label: String, images: Vec<i64> },
    /// photos taken out of the quick collection: ⌘Z puts them back in
    QuickRemoved { label: String, images: Vec<i64> },
    /// a change of series and stacks (library_series.rs)
    Stack { label: String, change: library::series::Change },
    /// the user's own order of a series (library_series_order.rs); the one step here ⇧⌘Z does again
    SeriesOrder { label: String, change: library::series::Change },
    /// a face named outside the people view (frame in the single image, Info): its state before
    Faces { label: String, snap: library::face_index::Snapshot },
    /// a merged photo (HDR) created: ⌘Z stops its computation, removes it and restores the stacks
    Merge { label: String, file: i64, key: String, change: Option<library::series::Change> },
    /// a batch of merged photos (HDR, all brackets): ⌘Z stops the batch, removes the merges and restores the stacks
    MergeBatch { label: String, items: Vec<(i64, String, Option<library::series::Change>)> },
    /// photos added to a focus stack (library_merge_add.rs): its photos and the stack in the grid before
    MergeSources { label: String, file: i64, name: String, before: super::library_merge_add::Before },
    /// merged photos taken out of the library (⌘Z puts them back; their cached results go when the step expires)
    MergeRemoved { label: String, snap: Snapshot, files: Vec<i64> },
    /// "Metadaten neu einlesen": the library's values before (metadata_reread_ui.rs)
    Reread { label: String, undo: library::metadata_reread::Undo },
    /// shown versions of RAW+JPEG pairs changed: their states before (library_pair_view.rs)
    Pair { label: String, before: Vec<(i64, library::pair_version::Shown)> },
    /// a descriptive text set in METADATEN (library_text_edit.rs): the values before
    Texts { label: String, field: library::meta_fields::FieldId, before: Vec<(i64, library::text_fields::Own)>, viewed: Vec<(std::path::PathBuf, library::text_fields::Own)> },
    /// "Metadaten einfügen" (metadata_copy_ui.rs): the targets' values before
    Metadata { label: String, undo: library::metadata_copy::Undo },
    /// keywords or pasted metadata of viewed photos (view_folder_meta.rs): their sidecars before
    Viewed { label: String, images: Vec<i64>, before: Vec<library::viewed_meta::Before> },
    /// labels set by answers about foreign labels (`foreign_ui_jobs.rs`): (photo, before, after)
    ForeignLabels { label: String, program: library::foreign_label_map::Program, changes: Vec<library::foreign_questions::Change> },
    /// the saved filters changed (my_filters.rs): the list before
    MyFilters { label: String, before: super::my_filters::List },
}

#[derive(Default)]
pub(super) struct Manage {
    pub ask: Option<Ask>,
    pub undo: Vec<Undo>,
    /// when each step was made (parallel to `undo`, [`crate::undo_order::tick`])
    pub undo_at: Vec<u64>,
    /// ordering steps of a series taken back: (when, label, the change that does it again); gone with the next step
    pub series_redo: Vec<(u64, String, library::series::Change)>,
    /// a rating step and a step of this stack that belong together (tournament "Übernehmen": ratings and cover):
    /// (time of the rating step, time of the step here) – ⌘Z of one takes the other back as well
    pub with_rating: Option<(u64, u64)>,
    /// ⌘Z of creating merged photos was confirmed for these files (they carry work of their own)
    pub merge_undo_confirmed: Vec<i64>,
    /// merged photos to take out of the library (`LibraryView::remove_merge_now`), carried out by the app
    pub merge_removals: Vec<Vec<i64>>,
    /// merged photos whose creation ⌘Z asked to take back while their first computation ran: the step is carried out
    /// (or dropped) when that job says what became of the photo
    pub merge_undo_waiting: Vec<i64>,
    /// ⌘Z of a batch of merges was asked for while the batch ran: it was told to stop, the step is carried out when
    /// its thread has ended (then every photo of the batch that is still there goes)
    pub batch_undo_waiting: bool,
    /// the open dialog "Stichwörter ordnen …"
    pub(super) arrange: Option<keyword_arrange::Arrange>,
}

impl Manage {
    /// A new undoable step of the management.
    pub(super) fn push(&mut self, u: Undo) {
        self.series_redo.clear();
        self.undo.push(u);
        self.undo_at.push(crate::undo_order::tick());
    }

    /// Put a step back that could not be undone (its order kept: steps made meanwhile stay newer).
    pub(super) fn put_back(&mut self, u: Undo, at: u64) {
        let k = self.undo_at.iter().position(|&t| t > at).unwrap_or(self.undo_at.len()).min(self.undo.len());
        self.undo.insert(k, u);
        self.undo_at.insert(k, at);
    }
}

impl Undo {
    /// Rows the step holds (limit of the stack).
    fn size(&self) -> usize {
        match self {
            Undo::Snap { snap, .. } | Undo::Order { snap, .. } | Undo::Added { snap, .. } | Undo::MergeRemoved { snap, .. } => snap.size(),
            Undo::Quick { images, .. } | Undo::QuickRemoved { images, .. } => images.len(),
            Undo::Sequence { before, .. } => before.photos.len(),
            Undo::Stack { .. } | Undo::SeriesOrder { .. } | Undo::Faces { .. } | Undo::Merge { .. } | Undo::MergeSources { .. } => 1,
            Undo::MergeBatch { items, .. } => items.len(),
            Undo::MyFilters { before, .. } => before.filters.len().max(1),
            Undo::Reread { undo, .. } => undo.size(),
            Undo::Metadata { undo, .. } => undo.size(),
            Undo::Viewed { before, .. } => before.len(),
            Undo::Pair { before, .. } => before.len(),
            Undo::ForeignLabels { changes, .. } => changes.len(),
            Undo::Texts { before, viewed, .. } => before.len() + viewed.len(),
        }
    }
}

/// Loss as dialog lines ("12 Fotos", "3 bearbeitete Fotos" …), only what is there. The places in collections are not
/// among them: they are kept until the photos are in the library again (`library::collection_keep`).
pub(super) fn loss_lines(l: &Loss) -> Vec<String> {
    use crate::dialog::count;
    let mut v = vec![count(l.photos, crate::tr("Foto"), crate::tr("Fotos"))];
    for (n, one, many) in [
        (l.copies, "virtuelle Kopie", "virtuelle Kopien"),
        (l.edited, "bearbeitetes Foto (Entwicklung)", "bearbeitete Fotos (Entwicklung)"),
        (l.rated, "bewertetes Foto (Sterne, Markierung, Etikett)", "bewertete Fotos (Sterne, Markierung, Etikett)"),
        (l.keywords, "Stichwort-Zuordnung", "Stichwort-Zuordnungen"),
        (l.faces, "benanntes Gesicht", "benannte Gesichter"),
    ] {
        if n > 0 {
            v.push(count(n, crate::tr(one), crate::tr(many)));
        }
    }
    v
}

/// Date of an import (local, short).
fn import_date(t: i64) -> String {
    use crate::menu::i18n;
    let l = library::platform::local_time(t);
    let date = i18n::format::date(i18n::language(), l.year, l.month as u8, l.tag as u8).unwrap_or_default();
    let time = i18n::format::time(l.hour as u8, l.minute as u8, None).unwrap_or_default();
    format!("{date} {time}")
}

fn import_kind(kind: &str) -> String {
    match kind {
        "lightroom" => crate::tr("Lightroom").into(),
        "folder" | "root_folder" => crate::tr("Ordner hinzugefügt").into(),
        "import" => crate::tr("Import").into(),
        "sync" => crate::tr("Abgleich").into(),
        other => other.to_string(),
    }
}

impl LibraryView {
    // ───────────────────────────────────────── Requests (from context menus)

    pub(super) fn ask_remove_folder(&mut self, root: i64, rel: String, name: String) {
        self.manage.ask = Some(Ask::RemoveFolder { root, rel: rel.clone(), name, loss: None });
        self.in_background(
            move |db| manage::folder_loss(db, root, &rel).map(|l| (rel, l)),
            move |b, _, r| {
                if let Some(Ask::RemoveFolder { root: r0, rel: rel0, loss, .. }) = &mut b.manage.ask {
                    match r {
                        Ok((rel, l)) if *r0 == root && *rel0 == rel => *loss = Some(Ok(l)),
                        Err(e) => *loss = Some(Err(e)),
                        _ => {}
                    }
                }
            },
        );
    }

    /// "Aus der Bibliothek entfernen …" for these photos ([`LibraryView::pair_scope`]: pairs as the grid shows them).
    pub(super) fn ask_remove_photos(&mut self, scope: super::PairScope) {
        if scope.images.is_empty() {
            return;
        }
        let (pictures, pairs) = (scope.pictures(), scope.lines());
        let images = scope.images;
        let v = images.clone();
        self.manage.ask = Some(Ask::RemovePhotos { images, pictures, pairs, loss: None });
        self.in_background(
            move |db| manage::photos_loss(db, &v),
            |b, _, r| {
                if let Some(Ask::RemovePhotos { loss, .. }) = &mut b.manage.ask {
                    *loss = Some(r);
                }
            },
        );
    }

    /// The answer "Entfernen" of [`Self::ask_remove_photos`]: the entries go in the background, one ⌘Z step
    /// (`pictures`: the photos as the grid counts them, for the status line).
    pub(super) fn remove_photos_now(&mut self, images: Vec<i64>, pictures: usize) {
        let label = crate::trf!("{a} aus der Bibliothek entfernt", a = crate::dialog::count(pictures, crate::tr("Foto"), crate::tr("Fotos")));
        self.photos_job(label, move |db| manage::remove_photos(db, &images));
    }

    /// "New collection …" (⌘N, "+" at SAMMLUNGEN, menu): kind 0 collection, 1 set, 2 smart collection; `parent`: in this set.
    pub fn ask_new_collection(&mut self, kind: i64, parent: Option<i64>) {
        // photos of a viewed folder cannot go into a collection (no library entry): then it starts empty
        let selected = if self.nothing_selected || self.needs_library(&self.target()) { Vec::new() } else { self.in_view_order(self.target()) };
        let with_selection = kind == manage::COLLECTION && !selected.is_empty();
        let name = match kind {
            manage::SET => crate::tr("Neuer Sammlungssatz"),
            _ => crate::tr("Neue Sammlung"),
        }
        .to_string();
        self.manage.ask = Some(Ask::NewCollection { kind, name, parent, with_selection, selected, shown: false });
    }

    /// "Als Sammlung ordnen …" in the sort menu: a new collection with every photo shown, in the order shown; it opens
    /// with its own sequence.
    pub(super) fn ask_new_collection_from_view(&mut self) {
        let selected = self.arrange_photos();
        let name = self.arrange_name();
        let name = if name.trim().is_empty() { crate::tr("Neue Sammlung").to_string() } else { name };
        self.manage.ask = Some(Ask::NewCollection { kind: manage::COLLECTION, name, parent: None, with_selection: !selected.is_empty(), selected, shown: true });
    }

    pub fn ask_imports_external(&mut self) {
        self.ask_imports();
    }

    pub(super) fn ask_imports(&mut self) {
        self.manage.ask = Some(Ask::Imports { list: None });
        self.in_background(
            manage::imports,
            |b, _, r| {
                if let Some(Ask::Imports { list }) = &mut b.manage.ask {
                    *list = Some(r);
                }
            },
        );
    }

    fn ask_remove_import(&mut self, run: i64, label: String, entry_only: bool) {
        self.manage.ask = Some(Ask::RemoveImport { run, label, entry_only, loss: None });
        if !entry_only {
            self.in_background(
                move |db| manage::import_loss(db, run),
                |b, _, r| {
                    if let Some(Ask::RemoveImport { loss, .. }) = &mut b.manage.ask {
                        *loss = Some(r);
                    }
                },
            );
        }
    }

    pub(super) fn ask_delete(&mut self, target: Target, name: String) {
        self.manage.ask = Some(Ask::Delete { target, name, detail: None });
        self.in_background(
            move |db| match target {
                Target::Collection(id) => {
                    let (n, photos) = manage::collection_loss(db, id)?;
                    let mut t = crate::trf!("Fotos in ihr: {a}", a = photos);
                    if n > 1 {
                        t = crate::trf!("{a} Sammlungen und Sätze darin, Fotos in ihnen: {b}", a = n - 1, b = photos);
                    }
                    Ok(t)
                }
                Target::Keyword(id) => manage::keyword_loss(db, id).map(|n| crate::trf!("Fotos mit diesem Stichwort (oder einem darunter): {a}", a = n)),
            },
            |b, _, r| {
                if let Some(Ask::Delete { detail, .. }) = &mut b.manage.ask {
                    *detail = Some(r);
                }
            },
        );
    }

    // ───────────────────────────────────────── Context menus

    /// Context menu of a collection, set or smart collection.
    pub(super) fn collection_menu(&mut self, ui: &mut egui::Ui, c: &library::db::Collection) {
        let id = c.id;
        let lr_set = |ui: &mut egui::Ui| ui.separator();
        // the set "Apple Fotos" mirrors Apple Photos: nothing is created in it
        if c.kind == 1 && !c.apple {
            if lr::menu_item(ui, crate::tr("Sammlung erstellen …"), "", true) {
                self.ask_new_collection(manage::COLLECTION, Some(id));
            }
            if lr::menu_item(ui, crate::tr("Smart-Sammlung erstellen …"), "", true) {
                self.new_smart_rule(Some(id), "");
            }
            if lr::menu_item(ui, crate::tr("Sammlungssatz erstellen …"), "", true) {
                self.ask_new_collection(manage::SET, Some(id));
            }
            lr_set(ui);
        }
        if c.kind == 2 && !c.duplicates && lr::menu_item(ui, crate::tr("Regel bearbeiten …"), "", true) {
            self.edit_smart_rule(id);
        }
        if lr::menu_item(ui, crate::tr("Umbenennen …"), "", true) {
            self.manage.ask = Some(Ask::Rename { target: Target::Collection(id), name: c.name.clone() });
        }
        // own order within the level (collection_order_ui.rs); a set: its content by name again
        self.order_menu(ui, c);
        if c.kind == 1 {
            self.sort_by_name_item(ui, Some(id));
        }
        // move: top level or into another set (never into itself or below, Apple Photos only within its set)
        let free = !Self::ordering_locked();
        let allowed = |list: &[library::db::Collection], to: Option<i64>| library::collection_order::check(list, id, to).is_ok();
        let sets: Vec<(i64, String)> = {
            let mut v: Vec<(i64, String)> = self.collections.iter().filter(|s| s.kind == 1 && allowed(&self.collections, Some(s.id))).map(|s| (s.id, self.collection_path(s.id))).collect();
            v.sort_by_key(|(_, p)| p.to_lowercase());
            v
        };
        let top = allowed(&self.collections, None);
        let moved = ui.add_enabled_ui(free && (top || !sets.is_empty()), |ui| ui.menu_button(crate::tr("Verschieben nach"), |ui| {
            let why = if c.parent.is_none() { crate::tr("Steht schon auf der obersten Ebene") } else { crate::tr("Alben aus Apple Fotos bleiben in ihrem Satz") };
            if lr::menu_item_why(ui, crate::tr("Oberste Ebene"), "", top && c.parent.is_some(), why) {
                self.move_collection(id, None);
            }
            if !sets.is_empty() {
                ui.separator();
            }
            let picked = lr::list_menu(ui, ("move-collection", id), sets.len(), |ui, f| {
                let mut picked = None;
                for (s, path) in sets.iter().filter(|(_, p)| f.shows(p)) {
                    let enabled = c.parent != Some(*s);
                    if lr::menu_item(ui, path, "", enabled) || (enabled && f.take_enter()) {
                        picked = Some(*s);
                    }
                }
                picked
            });
            if let Some(s) = picked {
                ui.close();
                self.move_collection(id, Some(s));
            }
        }));
        if !free {
            // a disabled widget reports no hover: the reason on a hover area over the same place
            let probe = ui.interact(moved.response.rect, moved.response.id.with("warum"), egui::Sense::hover());
            lr::hover_tip(ui, &probe, Self::locked_why());
        }
        if c.kind != 1 && lr::menu_item(ui, crate::tr("Beste Fotos in dieser Sammlung …"), "", true) {
            self.best_request(Some(if c.kind == 2 { Source::Smart(id) } else { Source::Collection(id) }));
        }
        self.collection_exchange_menu(ui, c);
        lr_set(ui);
        let text = match c.kind {
            1 => crate::tr("Sammlungssatz löschen …"),
            2 => crate::tr("Smart-Sammlung löschen …"),
            _ => crate::tr("Sammlung löschen …"),
        };
        if lr::menu_item(ui, text, "", true) {
            self.ask_delete(Target::Collection(id), c.name.clone());
        }
    }

    /// Context menu of a keyword (also a person).
    /// A keyword action from the context menu of the keyword column of the metadata filter.
    pub(super) fn keyword_action(&mut self, id: i64, action: crate::library_filter::KeywordAction) {
        use crate::library_filter::KeywordAction as A;
        let Some(k) = self.keywords.iter().find(|k| k.id == id).cloned() else { return };
        match action {
            A::Rename => self.manage.ask = Some(Ask::Rename { target: Target::Keyword(id), name: k.name.clone() }),
            A::Move => self.manage.ask = Some(Ask::MoveKeyword { id, filter: String::new() }),
            A::ToTop => self.move_keyword(id, None),
            A::Delete => self.ask_delete_keyword(id),
            A::NewChild => self.open_arrange_with_child(id),
            A::Arrange => self.open_arrange(Some(id)),
        }
    }

    /// Delete a keyword: with terms below it the question offers both ways (everything / only it), else the plain
    /// question.
    pub(super) fn ask_delete_keyword(&mut self, id: i64) {
        let Some(k) = self.keywords.iter().find(|k| k.id == id).cloned() else { return };
        if !self.keywords.iter().any(|c| c.parent == Some(id)) {
            self.ask_delete(Target::Keyword(id), k.name.clone());
            return;
        }
        self.manage.ask = Some(Ask::DeleteKeyword { id, name: k.name.clone(), keep_children: false, loss: None });
        self.in_background(
            move |db| library::keyword_arrange::delete_loss(db, id),
            move |b, _, r| {
                if let Some(Ask::DeleteKeyword { id: i, loss, .. }) = &mut b.manage.ask {
                    if *i == id {
                        *loss = Some(r);
                    }
                }
            },
        );
    }

    /// Move a keyword below `parent` (`None`: top level). A keyword of the same name already there (ignoring case)
    /// is never duplicated: the question to merge into it comes instead.
    fn move_keyword(&mut self, id: i64, parent: Option<i64>) {
        let Some(k) = self.keywords.iter().find(|k| k.id == id).cloned() else { return };
        let name = k.name.trim().to_lowercase();
        if let Some(into) = self.keywords.iter().find(|x| x.id != id && x.parent == parent && x.name.trim().to_lowercase() == name).map(|x| x.id) {
            self.manage.ask = Some(Ask::MergeKeyword { from: id, into });
            return;
        }
        self.keyword_job(crate::trf!("„{a}“ verschoben", a = k.name), move |db| manage::move_keyword(db, id, parent));
    }

    /// "Set › Subset" for menus.
    pub(super) fn collection_path(&self, id: i64) -> String {
        let mut v = Vec::new();
        let mut cur = Some(id);
        for _ in 0..20 {
            let Some(c) = cur.and_then(|c| self.collections.iter().find(|s| s.id == c)) else { break };
            v.push(c.name.clone());
            cur = c.parent;
        }
        v.reverse();
        v.join(" › ")
    }

    // ───────────────────────────────────────── Jobs in the background

    pub(super) fn collection_job(&mut self, label: String, smart: bool, work: impl FnOnce(&Db) -> Result<Snapshot, String> + Send + 'static) {
        self.in_background(
            move |db| {
                let snap = work(db)?;
                if smart {
                    // optional copy of the smart collections in the root folder (only with "write sidecars")
                    let _ = library::collection_file::write_if_enabled(db);
                }
                Ok(snap)
            },
            move |b, _, r| match r {
                Ok(snap) => {
                    b.after_collections_changed();
                    b.manage.push(Undo::Snap { label, snap, keywords: false, smart });
                    b.ops += 1;
                }
                Err(e) => b.dialog = Some(Dialog::Error(e)),
            },
        );
    }

    fn keyword_job(&mut self, label: String, work: impl FnOnce(&Db) -> Result<Snapshot, String> + Send + 'static) {
        let ticket = self.load_ticket();
        self.in_background(
            move |db| work(db).map(|s| (s, ticket.load(db).ok())),
            move |b, actions, r| match r {
                Ok((snap, loaded)) => {
                    b.reload_keywords();
                    b.adopt_or_reload(loaded);
                    // rules of smart collections may have followed a rename or a merge
                    b.after_collections_changed();
                    actions.extend(keyword_status(&snap).map(Action::Status));
                    b.manage.push(Undo::Snap { label, snap, keywords: true, smart: true });
                    b.ops += 1;
                }
                Err(e) => b.dialog = Some(Dialog::Error(e)),
            },
        );
    }

    /// Removal of photos (folder, import, selection): re-read the list afterwards.
    fn photos_job(&mut self, label: String, work: impl FnOnce(&Db) -> Result<Snapshot, String> + Send + 'static) {
        let ticket = self.load_ticket();
        self.in_background(
            move |db| work(db).map(|s| (s, ticket.load(db).ok())),
            move |b, actions, r| match r {
                Ok((snap, loaded)) => {
                    b.adopt_or_reload(loaded);
                    b.build_tree();
                    if matches!(b.source, Source::Folder(..)) && !b.folder_source_exists() {
                        b.set_source(Source::All);
                    }
                    actions.push(Action::Status(label.clone()));
                    b.manage.push(Undo::Snap { label, snap, keywords: false, smart: false });
                    b.ops += 1;
                }
                Err(e) => b.dialog = Some(Dialog::Error(e)),
            },
        );
    }

    fn folder_source_exists(&self) -> bool {
        match &self.source {
            Source::Folder(root, path) => self.folder.iter().any(|o| o.root == *root && o.path.starts_with(path.as_str())) || self.roots.iter().any(|r| r.id == *root) && path.is_empty(),
            _ => true,
        }
    }

    pub(super) fn after_collections_changed(&mut self) {
        if let Some(db) = &self.db {
            let list = db.collections_shown(crate::apple_photos_ui::shown()).unwrap_or_default();
            self.collection_pairs = super::library_photo_count::pairs_in_collections(db, &self.rows);
            self.set_collections(list);
        }
        let gone = match self.source {
            Source::Collection(id) | Source::Smart(id) => !self.collections.iter().any(|c| c.id == id),
            _ => false,
        };
        if gone {
            self.set_source(Source::All);
        }
    }

    /// "Verschieben nach": to the end of the target level (shown at once, `collection_order_ui.rs`).
    fn move_collection(&mut self, id: i64, parent: Option<i64>) {
        self.place_collection(id, parent, None);
    }

    /// The job that computed the merged photo `file` for the first time ended; `removed`: it took the photo out of the
    /// library again. The step "HDR zusammenfügen" of a photo that is gone goes with it (it could never be carried
    /// out, and would block the steps below it); a ⌘Z that waited for the job is carried out now.
    pub fn merge_job_ended(&mut self, file: i64, removed: bool) -> Vec<Action> {
        let mut actions = Vec::new();
        let waiting = self.manage.merge_undo_waiting.contains(&file);
        self.manage.merge_undo_waiting.retain(|f| *f != file);
        let Some(k) = self.manage.undo.iter().position(|u| matches!(u, Undo::Merge { file: f, .. } if *f == file)) else { return actions };
        if removed {
            let Undo::Merge { label, .. } = self.manage.undo.remove(k) else { return actions };
            if k < self.manage.undo_at.len() {
                self.manage.undo_at.remove(k);
            }
            if waiting {
                actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
            }
        } else if waiting && !crate::hdr_ui::creating(file) {
            // as the newest step (it was, when ⌘Z was pressed)
            let u = self.manage.undo.remove(k);
            let at = if k < self.manage.undo_at.len() { self.manage.undo_at.remove(k) } else { crate::undo_order::tick() };
            self.manage.undo.push(u);
            self.manage.undo_at.push(at);
            self.manage_undo();
        }
        actions
    }

    /// The step that created the merged photos `files` ("HDR zusammenfügen" of one of them, or the batch that holds
    /// them): its place in the ⌘Z steps.
    fn merge_step_of(&self, files: &[i64]) -> Option<usize> {
        self.manage.undo.iter().rposition(|u| match u {
            Undo::Merge { file, .. } => files.contains(file),
            Undo::MergeBatch { items, .. } => items.iter().any(|i| files.contains(&i.0)),
            _ => false,
        })
    }

    /// "HDR entfernen" in the question about the work of merged photos, asked by a ⌘Z of the step that made them:
    /// exactly that step is undone now, also when other steps were made since the question was asked (it may open
    /// long after the ⌘Z: when the first computation ends). Nothing happens when the step is gone by now.
    pub(super) fn confirm_merge_undo(&mut self, files: Vec<i64>) {
        let Some(k) = self.merge_step_of(&files) else { return };
        let u = self.manage.undo.remove(k);
        let at = if k < self.manage.undo_at.len() { self.manage.undo_at.remove(k) } else { crate::undo_order::tick() };
        self.manage.undo.push(u);
        self.manage.undo_at.push(at);
        self.manage.merge_undo_confirmed = files;
        self.manage_undo();
    }

    /// ⌘Z steps "HDR zusammenfügen" that wait for the first computation of their photo although no job of it is
    /// alive any more (it ended overtaken by a change, which sends no event): carried out now.
    pub fn merge_undo_overdue(&mut self) -> Vec<Action> {
        let overdue: Vec<i64> = self.manage.merge_undo_waiting.iter().copied().filter(|f| !crate::hdr_ui::creating(*f)).collect();
        let mut actions = Vec::new();
        for f in overdue {
            actions.extend(self.merge_job_ended(f, false));
        }
        actions
    }

    /// The batch of merges ended: a ⌘Z that waited for it is carried out (as the newest step, which it was).
    pub fn merge_batch_ended(&mut self) {
        if !std::mem::take(&mut self.manage.batch_undo_waiting) {
            return;
        }
        let Some(k) = self.manage.undo.iter().rposition(|u| matches!(u, Undo::MergeBatch { .. })) else { return };
        let u = self.manage.undo.remove(k);
        let at = if k < self.manage.undo_at.len() { self.manage.undo_at.remove(k) } else { crate::undo_order::tick() };
        self.manage.undo.push(u);
        self.manage.undo_at.push(at);
        self.manage_undo();
    }

    /// ⌘Z of the management: the newest step. Returns: something was undone.
    pub(super) fn manage_undo(&mut self) -> bool {
        let Some(u) = self.manage.undo.pop() else { return false };
        let at = self.manage.undo_at.pop().unwrap_or_else(crate::undo_order::tick);
        match u {
            Undo::MyFilters { label, before } => {
                self.put_my_filters(before);
                self.manage_message = Some(crate::trf!("Rückgängig: {a}", a = label));
            }
            Undo::ForeignLabels { label, program, changes } => {
                self.in_background(
                    move |db| library::foreign_questions::restore(db, program, &changes).map(|_| ()),
                    move |b, _, r| {
                        b.reload();
                        crate::foreign_ui_jobs::poke();
                        b.manage_message = Some(match r {
                            Ok(()) => crate::trf!("Rückgängig: {a}", a = label),
                            Err(e) => crate::trf!("Nicht gespeichert: {e}", e = e),
                        });
                    },
                );
            }
            Undo::Pair { label, before } => {
                self.pair_put(&before);
                self.manage_message = Some(crate::trf!("Rückgängig: {a}", a = label));
            }
            Undo::Texts { label, field, before, viewed } => {
                let cache = self.file_meta.clone();
                self.in_background(
                    move |db| {
                        library::text_fields::restore(&db.conn, field, &before)?;
                        library::text_fields::restore_sidecars(&viewed, field)?;
                        cache.forget_all();
                        let images: Vec<i64> = before.iter().map(|(b, _)| *b).collect();
                        let _ = library::search::update_images(db, &images);
                        Ok(())
                    },
                    move |b, _, r| {
                        b.text_generation += 1;
                        b.follow_location(field);
                        b.manage_message = Some(match r {
                            Ok(()) => crate::trf!("Rückgängig: {a}", a = label),
                            Err(e) => crate::trf!("Nicht gespeichert: {e}", e = e),
                        });
                    },
                );
            }
            Undo::SeriesOrder { label, change } => self.series_order_restore(label, change, at, false),
            Undo::Stack { label, change } => {
                let kept = change.clone();
                // the rating step made together with it (taken back with it, unless ⌘Z came from there)
                let rating = self.manage.with_rating.filter(|l| l.1 == at).map(|l| l.0);
                if rating.is_some() {
                    self.manage.with_rating = None;
                }
                self.in_background(
                    move |db| library::series::restore(db, &change),
                    move |b, actions, r| match r {
                        Ok(()) => {
                            if rating.is_some() && b.rating_stamp() == rating {
                                b.rating_recent();
                                if let Some(old) = b.undo_rating_change() {
                                    actions.push(Action::Rated(old));
                                }
                            }
                            crate::series_job::changed();
                            actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                        }
                        Err(e) => {
                            // nothing was changed (one transaction): the step stays, ⌘Z can try again
                            b.manage.put_back(Undo::Stack { label, change: kept }, at);
                            actions.push(Action::Status(crate::trf!("Stapel nicht geändert: {e}", e = e)));
                        }
                    },
                );
            }
            Undo::MergeSources { label, file, name, before } => self.undo_merge_sources(label, file, name, before, at),
            Undo::Merge { label, file, key, change } => {
                // its first computation still runs: cancelling it takes the photo out again (the job cleans up,
                // hdr_ui::run) – unless a change is waiting to take over, then the photo is removed here
                if crate::hdr_ui::creating(file) && crate::hdr_ui::wanted(file).is_none_or(|w| w.key == key) {
                    crate::hdr_ui::cancel(file);
                    // The step stays until the job says what became of the photo ([`Self::merge_job_ended`]): cancelled
                    // early it takes the photo out itself; a job that was past its last check (the result is being
                    // stored) finishes – then the step is carried out here. Never a step used up with the photo left.
                    self.manage.put_back(Undo::Merge { label, file, key, change }, at);
                    if !self.manage.merge_undo_waiting.contains(&file) {
                        self.manage.merge_undo_waiting.push(file);
                    }
                    return true;
                }
                // a later change is being computed: it stops, the photo is removed as usual
                // (also a job that waits for its turn: it would compute and write cache files for a photo that is gone)
                if crate::hdr_ui::job_alive(file) {
                    // (while the creating job still winds down it must go on seeing that it was overtaken)
                    if !crate::hdr_ui::creating(file) {
                        crate::hdr_ui::unwant(file);
                    }
                    crate::hdr_ui::cancel(file);
                }
                // worked on since it was made (areas, a development by hand): asked first, the step stays
                let lines = self.merge_work_lines(file);
                let confirmed = std::mem::take(&mut self.manage.merge_undo_confirmed).contains(&file);
                if !lines.is_empty() && !confirmed {
                    let name = self.rows.iter().find(|r| r.file == file).map(|z| library::merge::shown_name(&z.name, z.status as i64)).unwrap_or_default();
                    self.manage.put_back(Undo::Merge { label, file, key, change }, at);
                    self.manage.ask = Some(Ask::RemoveMerge { files: vec![file], name, lines, undo: true });
                    return true;
                }
                let worked = !lines.is_empty();
                let kind = self.merge_kind_of(file);
                let kept = (key.clone(), change.clone());
                self.in_background(
                    // the stack back and the photo out in one transaction
                    move |db| {
                        // (develop settings on their way belong to the photo, see `remove_merge_now`)
                        library::store::flush(std::time::Duration::from_secs(5));
                        library::merge::undo_create(db, &[(file, change)])
                    },
                    move |b, actions, r| match r {
                        Ok(snap) => {
                            if worked {
                                // its work is not lost: one more ⌘Z brings the photo back
                                b.manage.push(Undo::MergeRemoved { label: kind.remove().to_string(), snap, files: vec![file] });
                            } else {
                                crate::hdr_ui::forget_file(file);
                            }
                            crate::series_job::changed();
                            b.reload();
                            actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                        }
                        Err(e) => {
                            b.manage.put_back(Undo::Merge { label, file, key: kept.0, change: kept.1 }, at);
                            actions.push(Action::Status(kind.not_removed(&e)));
                        }
                    },
                );
            }
            Undo::MergeBatch { label, items } => {
                // the running batch stops: the merge in progress and the ones waiting take themselves out again
                let files: Vec<i64> = items.iter().map(|i| i.0).collect();
                // worked on since they were made: asked first, the step stays
                let worked: Vec<(i64, Vec<String>)> = files.iter().map(|f| (*f, self.merge_work_lines(*f))).filter(|(_, l)| !l.is_empty()).collect();
                let confirmed = std::mem::take(&mut self.manage.merge_undo_confirmed);
                if !worked.is_empty() && !worked.iter().all(|(f, _)| confirmed.contains(f)) {
                    let name = crate::dialog::count(worked.len(), crate::tr("HDR-Foto"), crate::tr("HDR-Fotos"));
                    let mut lines: Vec<String> = Vec::new();
                    for l in worked.iter().flat_map(|(_, l)| l.iter()) {
                        if !lines.contains(l) {
                            lines.push(l.clone());
                        }
                    }
                    self.manage.put_back(Undo::MergeBatch { label, items }, at);
                    self.manage.ask = Some(Ask::RemoveMerge { files: worked.into_iter().map(|(f, _)| f).collect(), name, lines, undo: true });
                    return true;
                }
                let worked: Vec<i64> = worked.into_iter().map(|(f, _)| f).collect();
                // The batch still runs: it is told to stop (the merge in progress and the waiting ones take themselves
                // out again, unless they show a picture or carry work). The step stays until the batch thread has
                // ended ([`Self::merge_batch_ended`]) and is carried out then – for every photo of the batch that is
                // still there: the one that was just being finished, the ones kept at the stop. Never a step used up
                // with photos of the batch left behind.
                if crate::hdr_batch::active() && files.iter().any(|f| crate::hdr_batch::pending(*f)) {
                    crate::hdr_batch::cancel();
                    for f in &files {
                        crate::hdr_ui::cancel(*f);
                    }
                    self.manage.put_back(Undo::MergeBatch { label, items }, at);
                    self.manage.batch_undo_waiting = true;
                    self.manage.merge_undo_confirmed = confirmed;
                    return true;
                }
                // (jobs of single photos of the batch – opened and changed meanwhile – stop and leave the photos alone)
                for f in &files {
                    if crate::hdr_ui::job_alive(*f) {
                        crate::hdr_ui::cancel_and_keep(*f);
                    }
                }
                let kept = items.clone();
                self.in_background(
                    move |db| {
                        library::store::flush(std::time::Duration::from_secs(5));
                        // every photo of the batch the library still has; last created first: every stack goes back as
                        // it was; all or nothing (one transaction)
                        let items: Vec<(i64, Option<library::series::Change>)> = items.iter().rev().filter(|(f, _, _)| library::merge::is_virtual(&db.conn, *f)).map(|(f, _, c)| (*f, c.clone())).collect();
                        let gone: Vec<i64> = items.iter().map(|i| i.0).collect();
                        let snap = library::merge::undo_create(db, &items)?;
                        Ok((snap, gone))
                    },
                    move |b, actions, r| match r {
                        Ok((snap, gone)) => {
                            if worked.iter().any(|f| gone.contains(f)) {
                                // their work is not lost: one more ⌘Z brings the photos back
                                b.manage.push(Undo::MergeRemoved { label: crate::tr("HDR entfernen").to_string(), snap, files: gone });
                            } else {
                                for f in &gone {
                                    crate::hdr_ui::forget_file(*f);
                                }
                            }
                            crate::series_job::changed();
                            b.reload();
                            actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                        }
                        Err(e) => {
                            b.manage.put_back(Undo::MergeBatch { label, items: kept }, at);
                            actions.push(Action::Status(crate::trf!("HDR nicht entfernt: {e}", e = e)));
                        }
                    },
                );
            }
            Undo::MergeRemoved { label, snap, files } => {
                let kept = snap.clone();
                self.in_background(
                    move |db| {
                        library::merge::bring_back(db, &snap)?;
                        // rows an older version marked missing meanwhile
                        let _ = library::merge::repair(db);
                        Ok(())
                    },
                    move |b, actions, r| match r {
                        Ok(()) => {
                            crate::series_job::changed();
                            b.reload();
                            actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                        }
                        Err(e) => {
                            b.manage.put_back(Undo::MergeRemoved { label, snap: kept, files }, at);
                            actions.push(Action::Status(crate::trf!("Foto nicht zurückgeholt: {e}", e = crate::menu::i18n::tr_msg(&e))));
                        }
                    },
                );
            }
            Undo::Faces { label, snap } => {
                self.in_background(
                    move |db| library::face_index::restore(db, &snap),
                    move |b, actions, r| {
                        match r {
                            Ok(()) => actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label))),
                            Err(e) => b.dialog = Some(Dialog::Error(e)),
                        }
                        b.reload();
                        actions.push(Action::FacesChanged);
                    },
                );
            }
            Undo::Metadata { label, undo } => self.undo_metadata_paste(label, undo),
            Undo::Viewed { label, images, before } => self.undo_viewed(label, images, before),
            Undo::Reread { label, undo } => {
                self.in_background(
                    move |db| library::metadata_reread::undo(db, &undo),
                    move |b, actions, r| match r {
                        Ok(_) => {
                            b.reload();
                            b.reload_keywords();
                            actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                        }
                        Err(e) => b.dialog = Some(Dialog::Error(e)),
                    },
                );
            }
            Undo::Quick { label, images } => {
                for b in &images {
                    self.quick.remove(b);
                }
                self.quick_send(QuickJob::Set(images, false));
                self.manage_message = Some(crate::trf!("Rückgängig: {a}", a = label));
            }
            Undo::QuickRemoved { label, images } => {
                self.quick.extend(images.iter().copied());
                if self.source == Source::Quick {
                    self.source_changed();
                }
                self.quick_send(QuickJob::Set(images, true));
                self.manage_message = Some(crate::trf!("Rückgängig: {a}", a = label));
            }
            Undo::Added { label, snap } => {
                self.in_background(
                    move |db| manage::undo_add(db, &snap),
                    move |b, actions, r| match r {
                        Ok(()) => {
                            b.after_collections_changed();
                            b.reload();
                            actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                        }
                        Err(e) => b.dialog = Some(Dialog::Error(e)),
                    },
                );
            }
            Undo::Sequence { label, collection, before } => self.undo_sequence(label, collection, before),
            Undo::Order { label, snap } => {
                self.in_background(
                    move |db| manage::undo(db, &snap),
                    move |b, actions, r| {
                        b.after_collections_changed();
                        match r {
                            Ok(()) => actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label))),
                            Err(e) => b.dialog = Some(Dialog::Error(e)),
                        }
                    },
                );
            }
            Undo::Snap { label, snap, keywords, smart } => {
                let ticket = self.load_ticket();
                self.in_background(
                    move |db| {
                        manage::undo(db, &snap)?;
                        // the undo is committed: sidecars and search entries following it only warn
                        let warning = if keywords { manage::after_keyword_undo(db, &snap).err() } else { None };
                        if let Some(e) = &warning {
                            eprintln!("undo of a keyword change: follow-up failed: {e}");
                        }
                        if smart {
                            let _ = library::collection_file::write_if_enabled(db);
                        }
                        Ok((ticket.load(db).ok(), warning))
                    },
                    move |b, actions, r| match r {
                        Ok((loaded, warning)) => {
                            b.after_collections_changed();
                            b.reload_keywords();
                            b.adopt_or_reload(loaded);
                            b.build_tree();
                            let mut text = crate::trf!("Rückgängig: {a}", a = label);
                            if let Some(e) = warning {
                                text = format!("{text} · {}", crate::trf!("Gespeichert, aber nicht alles nachgezogen: {e}", e = e));
                            }
                            actions.push(Action::Status(text));
                        }
                        Err(e) => b.dialog = Some(Dialog::Error(e)),
                    },
                );
            }
        }
        true
    }

    // ───────────────────────────────────────── Taking photos out of a collection

    /// The collection the grid shows, if photos can be taken out of it (a plain collection or the quick
    /// collection): its name. `None` everywhere else (folders, smart collections, search …).
    pub fn removable_collection(&self) -> Option<String> {
        match self.source {
            Source::Quick => Some(crate::tr("Schnellsammlung").to_string()),
            Source::Collection(id) => {
                self.collections.iter().find(|c| c.id == id && c.kind as i64 == manage::COLLECTION).map(|c| c.name.clone())
            }
            _ => None,
        }
    }

    /// Take `images` out of the collection shown (⌫ in a collection, context menu): only the assignment, the
    /// photos and their files stay; ⌘Z puts them back. Nothing happens outside a collection.
    pub fn remove_from_collection(&mut self, images: Vec<i64>) {
        let Some(name) = self.removable_collection() else { return };
        if images.is_empty() {
            return;
        }
        // a pair tile stands for both files: the collection may hold the RAW or the JPEG (`pair_scope`)
        let scope = self.pair_scope(&images, super::PairAction::Remove);
        let (n, images) = (scope.pictures(), scope.images);
        let label = crate::trf!("{a} aus „{b}“ entfernt", a = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")), b = name);
        match self.source {
            Source::Quick => {
                let inside: Vec<i64> = images.into_iter().filter(|b| self.quick.contains(b)).collect();
                if inside.is_empty() {
                    return;
                }
                for b in &inside {
                    self.quick.remove(b);
                }
                self.source_changed();
                self.quick_send(QuickJob::Set(inside.clone(), false));
                self.manage.push(Undo::QuickRemoved { label, images: inside });
            }
            Source::Collection(id) => {
                let ticket = self.load_ticket();
                self.in_background(
                    move |db| manage::remove_from_collection(db, id, &images).map(|(n, snap)| (n, snap, ticket.load(db).ok())),
                    move |b, _, r| match r {
                        Ok((0, _, _)) => {}
                        Ok((_, snap, loaded)) => {
                            b.after_collections_changed();
                            b.adopt_or_reload(loaded);
                            b.manage.push(Undo::Snap { label, snap, keywords: false, smart: false });
                        }
                        Err(e) => b.dialog = Some(Dialog::Error(e)),
                    },
                );
            }
            _ => {}
        }
    }


    // ───────────────────────────────────────── Drag and drop onto collections

    /// Add dragged photos to a collection (or the quick collection).
    pub(super) fn drop_on_collection(&mut self, id: i64, images: Vec<i64>) {
        // photos of a viewed folder have no library entry: refused with the reason (before: database error dialog)
        if let Some(t) = self.refuse_viewed(&images) {
            self.manage_message = Some(t);
            return;
        }
        let name = self.collections.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
        self.in_background(
            move |db| manage::add_to_collection(db, id, &images),
            move |b, actions, r| match r {
                Ok((n, snap)) => {
                    b.after_collections_changed();
                    crate::recent_picks::note_collection(id);
                    let text = if n == 0 {
                        crate::trf!("Schon in „{a}“", a = name)
                    } else {
                        crate::trf!("{a} zu „{b}“ hinzugefügt", a = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")), b = name)
                    };
                    actions.push(Action::Status(text.clone()));
                    if n > 0 {
                        b.manage.push(Undo::Added { label: text, snap });
                    }
                }
                Err(e) => b.dialog = Some(Dialog::Error(e)),
            },
        );
    }

    pub(super) fn drop_on_quick(&mut self, images: Vec<i64>) -> String {
        // photos of a viewed folder have no library entry: refused with the reason
        let images: Vec<i64> = images.into_iter().filter(|&b| self.quick_possible(b)).collect();
        if images.is_empty() {
            return super::view_folder_guard::reason();
        }
        let new: Vec<i64> = images.into_iter().filter(|b| !self.quick.contains(b)).collect();
        if new.is_empty() {
            return crate::tr("Schon in der Schnellsammlung").into();
        }
        self.quick.extend(new.iter().copied());
        self.quick_send(QuickJob::Set(new.clone(), true));
        let text = crate::trf!("{a} zur Schnellsammlung hinzugefügt", a = crate::dialog::count(new.len(), crate::tr("Foto"), crate::tr("Fotos")));
        self.manage.push(Undo::Quick { label: text.clone(), images: new });
        text
    }

    /// The photos a drag takes: the whole selection if the grabbed photo belongs to it, otherwise only that one.
    pub fn drag_payload(&self, image: i64, file: i64) -> PhotoDrag {
        let sel = if self.nothing_selected { Vec::new() } else { self.target() };
        // in the order the grid shows them: they go into a collection in that order (grid_reorder.rs)
        let images = if sel.len() > 1 && sel.contains(&image) { self.in_view_order(sel) } else { vec![image] };
        PhotoDrag { images, file }
    }

    /// Drag image at the pointer: small thumbnail with the number of photos.
    pub fn paint_drag(&mut self, ctx: &egui::Context) {
        let Some(p) = egui::DragAndDrop::payload::<PhotoDrag>(ctx) else { return };
        let Some(pos) = ctx.pointer_latest_pos() else { return };
        let level = preview::small();
        let tex = self.textures.get(&(p.file, level)).map(|(t, _)| t.clone());
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("photo-drag")));
        let at = pos + egui::vec2(14.0, 10.0);
        let size = match &tex {
            Some(t) => {
                let s = t.size_vec2();
                s * (64.0 / s.x.max(s.y))
            }
            None => egui::vec2(64.0, 44.0),
        };
        let r = egui::Rect::from_min_size(at, size);
        if p.images.len() > 1 {
            painter.rect_filled(r.translate(egui::vec2(4.0, 4.0)), 0.0, crate::lr::gray(0x50));
        }
        match &tex {
            Some(t) => {
                painter.image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::from_white_alpha(230));
            }
            None => {
                painter.rect_filled(r, 0.0, crate::lr::gray(0x30));
            }
        }
        painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, crate::lr::gray(0xc0)), egui::StrokeKind::Outside);
        let n = p.images.len().to_string();
        let g = painter.layout_no_wrap(n, egui::FontId::proportional(10.5), crate::lr::photo_chip_text());
        let badge = egui::Rect::from_min_size(r.right_top() + egui::vec2(-g.size().x - 6.0, -8.0), g.size() + egui::vec2(8.0, 4.0));
        painter.rect_filled(badge, 0.0, crate::lr::photo_chip_fill(true));
        painter.galley(badge.min + egui::vec2(4.0, 2.0), g, crate::lr::photo_chip_text());
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    /// Drop target row of the left panel: highlight while photos hover over it (blocked targets visibly dimmed),
    /// returns the photos dropped onto an allowed target.
    pub(super) fn drop_target(ui: &egui::Ui, resp: &egui::Response, allowed: bool) -> Option<Vec<i64>> {
        let hovering = resp.dnd_hover_payload::<PhotoDrag>().is_some();
        if hovering {
            if allowed {
                ui.painter().rect_stroke(resp.rect, 0.0, egui::Stroke::new(1.0, crate::lr::gray(0xe0)), egui::StrokeKind::Inside);
            } else {
                ui.painter().rect_filled(resp.rect, 0.0, Color32::from_black_alpha(110));
                ui.ctx().set_cursor_icon(egui::CursorIcon::NoDrop);
            }
        }
        if !allowed || !hovering {
            return None;
        }
        // only with photos: egui's release takes any payload before checking its type (a dragged collection would be lost)
        resp.dnd_release_payload::<PhotoDrag>().map(|p| p.images.clone())
    }

    // ───────────────────────────────────────── Dialogs

    pub(super) fn manage_dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        use crate::dialog::{self, Answer, Buttons};
        if let Some(m) = self.manage_message.take() {
            actions.push(Action::Status(m));
        }
        // the ⌘Z stack keeps the newest steps (large merges hold many rows)
        let mut dropped = 0;
        while self.manage.undo.len() > UNDO_STEPS || self.manage.undo.len() > 1 && self.manage.undo.iter().map(Undo::size).sum::<usize>() > UNDO_ROWS {
            // a removed merged photo cannot come back any more: its cached results go now
            if let Undo::MergeRemoved { files, .. } = self.manage.undo.remove(0) {
                sysdirs::thread::spawn(move || files.iter().for_each(|f| crate::hdr_ui::forget_file(*f)));
            }
            self.manage.undo_at.remove(0);
            dropped += 1;
        }
        if dropped > 0 {
            actions.push(Action::Status(crate::trf!("Ältere Schritte lassen sich nicht mehr rückgängig machen ({n})", n = dropped)));
        }
        // the dialog "Stichwörter ordnen …" lies below the questions it opens
        self.arrange_dialog(ctx, actions);
        let Some(mut ask) = self.manage.ask.take() else { return };
        let mut keep = true;
        match &mut ask {
            Ask::RemoveFolder { root, rel, name, loss } => {
                let ready = matches!(loss, Some(Ok(_)));
                let a = dialog::show(
                    ctx,
                    "bib-ordner-entfernen",
                    &crate::trf!("„{a}“ aus der Bibliothek entfernen?", a = name),
                    dialog::WIDTH,
                    |ui| {
                        dialog::text(ui, crate::tr("Die Dateien auf dem Datenträger bleiben unverändert. Aus der Bibliothek verschwinden, mit allen Unterordnern:"));
                        match loss {
                            None => dialog::pending(ui, crate::tr("wird ermittelt …")),
                            Some(Ok(l)) => loss_lines(l).iter().for_each(|t| dialog::chip(ui, t)),
                            Some(Err(e)) => dialog::warning(ui, e),
                        }
                        if !rel.is_empty() {
                            dialog::hint(ui, crate::tr("Der Abgleich nimmt den Ordner nicht wieder auf."));
                        }
                    },
                    Buttons::destructive(crate::tr("Entfernen"), ready),
                );
                match a {
                    Answer::Primary => {
                        let (root, rel) = (*root, rel.clone());
                        self.photos_job(crate::trf!("„{a}“ aus der Bibliothek entfernt", a = name), move |db| manage::remove_folder(db, root, &rel));
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            // (the step this question belongs to was carried out or dropped meanwhile: nothing left to ask)
            Ask::RemoveMerge { files, undo: true, .. } if self.merge_step_of(files).is_none() => keep = false,
            Ask::RemoveMerge { files, name, lines, undo } => {
                let kind = self.merge_kind_of(files.first().copied().unwrap_or(-1));
                let title = if files.len() == 1 { crate::trf!("„{a}“ entfernen?", a = name) } else { crate::trf!("{a} entfernen?", a = name) };
                let a = dialog::show(
                    ctx,
                    "bib-hdr-entfernen",
                    &title,
                    dialog::WIDTH,
                    |ui| {
                        dialog::text(ui, crate::tr("Die Quellen bleiben. Mit dem Foto verschwinden:"));
                        lines.iter().for_each(|t| dialog::chip(ui, t));
                    },
                    Buttons::confirm(kind.remove(), true),
                );
                match a {
                    Answer::Primary => {
                        if *undo {
                            // the step that made these photos is undone – that step, whatever was done since
                            self.confirm_merge_undo(files.clone());
                        } else {
                            self.remove_merge_now(files.clone());
                        }
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::RemovePhotos { images, pictures, pairs, loss } => {
                let ready = matches!(loss, Some(Ok(_)));
                let title = crate::trf!("{a} aus der Bibliothek entfernen?", a = dialog::count(*pictures, crate::tr("Foto"), crate::tr("Fotos")));
                let a = dialog::show(
                    ctx,
                    "bib-fotos-entfernen",
                    &title,
                    dialog::WIDTH,
                    |ui| {
                        dialog::text(ui, crate::tr("Die Dateien bleiben unverändert und kommen nicht in den Papierkorb. Aus der Bibliothek verschwinden:"));
                        pairs.iter().for_each(|t| dialog::chip(ui, t));
                        match loss {
                            None => dialog::pending(ui, crate::tr("wird ermittelt …")),
                            Some(Ok(l)) => loss_lines(l).iter().for_each(|t| dialog::chip(ui, t)),
                            Some(Err(e)) => dialog::warning(ui, e),
                        }
                        dialog::hint(ui, crate::tr("Der Abgleich nimmt die Fotos nicht wieder auf."));
                    },
                    Buttons::destructive(crate::tr("Entfernen"), ready),
                );
                match a {
                    Answer::Primary => {
                        let (v, n) = (images.clone(), *pictures);
                        self.remove_photos_now(v, n);
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::NewCollection { kind, name, parent, with_selection, selected, shown } => {
                let title = match *kind {
                    manage::SET => crate::tr("Sammlungssatz erstellen"),
                    _ => crate::tr("Sammlung erstellen"),
                };
                let sets = self.set_choices();
                let can = !name.trim().is_empty();
                let a = dialog::show(
                    ctx,
                    "bib-neue-sammlung",
                    title,
                    dialog::WIDTH,
                    |ui| {
                        dialog::input(ui, crate::tr("Name"), name);
                        ui.add_space(4.0);
                        Self::set_choice(ui, "bib-neue-sammlung-satz", &sets, parent);
                        if *kind == manage::COLLECTION {
                            ui.add_space(4.0);
                            let label = if *shown { crate::trf!("Gezeigte Fotos hinzufügen ({a})", a = selected.len()) } else { crate::trf!("Ausgewählte Fotos hinzufügen ({a})", a = selected.len()) };
                            ui.add_enabled_ui(!selected.is_empty(), |ui| {
                                dialog::option(ui, with_selection, &label, "", None);
                            });
                        }
                    },
                    Buttons::confirm(crate::tr("Erstellen"), can),
                );
                match a {
                    Answer::Primary => {
                        let (kind, name, parent, arranged) = (*kind, name.trim().to_string(), *parent, *shown);
                        let images = if *with_selection { selected.clone() } else { Vec::new() };
                        let filled = !images.is_empty();
                        if let Some(p) = parent {
                            self.open_collections.insert(p);
                        }
                        self.in_background(
                            move |db| {
                                let id = manage::create_collection(db, kind, &name, parent, None)?;
                                if !images.is_empty() {
                                    manage::add_to_collection(db, id, &images)?;
                                }
                                Ok(id)
                            },
                            move |b, _, r| match r {
                                Ok(id) => {
                                    b.after_collections_changed();
                                    if filled {
                                        crate::recent_picks::note_collection(id);
                                    }
                                    // in an ordered level it comes last: show it there
                                    b.open_parents_of(id);
                                    b.collection_drag.scroll_to = Some(id);
                                    b.collection_drag.flash(id);
                                    // the new collection is chosen (a set is opened)
                                    match kind {
                                        manage::SET => {
                                            b.open_collections.insert(id);
                                        }
                                        _ => {
                                            b.set_source(Source::Collection(id));
                                            if arranged {
                                                b.choose_sort(SortOrder::Own);
                                                b.refilter = true;
                                            }
                                        }
                                    }
                                }
                                Err(e) => b.dialog = Some(Dialog::Error(e)),
                            },
                        );
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::Rename { target, name } => {
                let old = match target {
                    Target::Collection(id) => self.collections.iter().find(|c| c.id == *id).map(|c| c.name.clone()),
                    Target::Keyword(id) => self.keywords.iter().find(|k| k.id == *id).map(|k| k.name.clone()),
                }
                .unwrap_or_default();
                let can = !name.trim().is_empty() && name.trim() != old;
                // a keyword of this name at the same place: renaming becomes merging (with its own question)
                let clash = match *target {
                    Target::Keyword(id) => {
                        let parent = self.keywords.iter().find(|k| k.id == id).and_then(|k| k.parent);
                        self.keywords.iter().find(|k| k.id != id && k.parent == parent && k.name.trim().to_lowercase() == name.trim().to_lowercase()).map(|k| k.id)
                    }
                    Target::Collection(_) => None,
                };
                let button = if clash.is_some() { crate::tr("Zusammenführen …") } else { crate::tr("Umbenennen") };
                let a = dialog::show(ctx, "bib-umbenennen", &crate::trf!("„{a}“ umbenennen", a = old), dialog::WIDTH, |ui| {
                    dialog::input(ui, crate::tr("Neuer Name"), name);
                    if clash.is_some() {
                        dialog::warning(ui, &crate::trf!("„{a}“ gibt es hier schon.", a = name.trim()));
                    }
                }, Buttons::confirm(button, can));
                match a {
                    Answer::Primary if clash.is_some() => {
                        if let (Target::Keyword(from), Some(into)) = (*target, clash) {
                            self.manage.ask = Some(Ask::MergeKeyword { from, into });
                        }
                        keep = false;
                    }
                    Answer::Primary => {
                        let new = name.trim().to_string();
                        let label = crate::trf!("„{a}“ umbenannt in „{b}“", a = old, b = new);
                        match *target {
                            Target::Collection(id) => {
                                let smart = self.collections.iter().any(|c| c.id == id && c.kind == 2);
                                self.collection_job(label, smart, move |db| manage::rename_collection(db, id, &new));
                            }
                            Target::Keyword(id) => self.keyword_job(label, move |db| library::keyword_arrange::rename(db, id, &new)),
                        }
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::MergeKeyword { from, into } => {
                let (from, into) = (*from, *into);
                let kw = |id: i64| self.keywords.iter().find(|k| k.id == id).cloned();
                let (Some(a_kw), Some(b_kw)) = (kw(from), kw(into)) else {
                    self.manage.ask = None;
                    return;
                };
                // the paths: after a move the two may lie in different branches
                let (a_path, b_path) = (self.kw_path(from).replace('|', " › "), self.kw_path(into).replace('|', " › "));
                let a = dialog::show(ctx, "bib-stichwort-zusammenfuehren", &crate::trf!("„{a}“ mit „{b}“ zusammenführen?", a = a_kw.name, b = b_kw.name), dialog::WIDTH, |ui| {
                    dialog::text(ui, &crate::trf!("Alle Fotos mit „{a}“ bekommen „{b}“. „{a}“ verschwindet; Stichwörter darunter liegen danach unter „{b}“.", a = a_kw.name, b = b_kw.name));
                    dialog::chip(ui, &crate::trf!("„{a}“: {n}", a = a_path, n = crate::dialog::count(a_kw.count, crate::tr("Foto"), crate::tr("Fotos"))));
                    dialog::chip(ui, &crate::trf!("„{a}“: {n}", a = b_path, n = crate::dialog::count(b_kw.count, crate::tr("Foto"), crate::tr("Fotos"))));
                }, Buttons::confirm(crate::tr("Zusammenführen"), true));
                match a {
                    Answer::Primary => {
                        let label = crate::trf!("„{a}“ mit „{b}“ zusammengeführt", a = a_kw.name, b = b_kw.name);
                        self.keyword_job(label, move |db| {
                            // a merge touching many photos: a backup of the library first (besides ⌘Z)
                            if manage::keyword_loss(db, from)? >= library::keywords::BACKUP_FROM {
                                library::backup::create_action_backup(db, "merge")?;
                            }
                            library::keyword_arrange::merge_keywords(db, &[from], into)
                        });
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::MergeKeywords { from, into } => {
                let into = *into;
                let kw = |id: i64| self.keywords.iter().find(|k| k.id == id).cloned();
                let Some(target) = kw(into) else {
                    self.manage.ask = None;
                    return;
                };
                let froms: Vec<Keyword> = from.iter().filter_map(|f| kw(*f)).collect();
                let a = dialog::show(ctx, "bib-stichwoerter-zusammenfuehren", &crate::trf!("{n} Stichwörter mit „{b}“ zusammenführen?", n = froms.len(), b = target.name), dialog::WIDTH, |ui| {
                    dialog::text(ui, &crate::trf!("Alle Fotos mit diesen Stichwörtern bekommen „{b}“. Die Stichwörter verschwinden; Begriffe darunter liegen danach unter „{b}“.", b = target.name));
                    for k in froms.iter().take(8) {
                        dialog::chip(ui, &crate::trf!("„{a}“: {n}", a = self.kw_path(k.id).replace('|', " › "), n = crate::dialog::count(k.count, crate::tr("Foto"), crate::tr("Fotos"))));
                    }
                    if froms.len() > 8 {
                        dialog::hint(ui, &crate::trf!("und {n} weitere", n = froms.len() - 8));
                    }
                    dialog::chip(ui, &crate::trf!("Ziel „{a}“: {n}", a = self.kw_path(into).replace('|', " › "), n = crate::dialog::count(target.count, crate::tr("Foto"), crate::tr("Fotos"))));
                }, Buttons::confirm(crate::tr("Zusammenführen"), !froms.is_empty()));
                match a {
                    Answer::Primary => {
                        let ids: Vec<i64> = froms.iter().map(|k| k.id).collect();
                        let label = crate::trf!("{n} Stichwörter mit „{b}“ zusammengeführt", n = ids.len(), b = target.name);
                        self.keyword_job(label, move |db| {
                            let mut n = 0;
                            for k in &ids {
                                n += manage::keyword_loss(db, *k)?;
                            }
                            if n >= library::keywords::BACKUP_FROM {
                                library::backup::create_action_backup(db, "merge")?;
                            }
                            library::keyword_arrange::merge_keywords(db, &ids, into)
                        });
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::LightroomMarks { ids } => {
                let n = matches!(ids, Some(Ok(v)) if !v.is_empty());
                let a = dialog::show(ctx, "bib-lr-marken", crate::tr("Marken aus Lightroom übernehmen?"), dialog::WIDTH, |ui| {
                    match ids {
                        None => dialog::pending(ui, crate::tr("Lightroom-Katalog wird gelesen …")),
                        Some(Err(e)) => dialog::warning(ui, e),
                        Some(Ok(v)) if v.is_empty() => dialog::text(ui, crate::tr("Alle Stichwörter, die Lightroom nicht exportiert, sind hier schon markiert.")),
                        Some(Ok(v)) => {
                            dialog::text(ui, &crate::trf!("{n} Stichwörter würden als „nicht exportieren“ markiert (mit allem darunter).", n = v.len()));
                            for id in v.iter().take(8) {
                                dialog::chip(ui, &self.kw_path(*id).replace('|', " › "));
                            }
                            if v.len() > 8 {
                                dialog::hint(ui, &crate::trf!("und {n} weitere", n = v.len() - 8));
                            }
                        }
                    }
                    dialog::hint(ui, crate::tr("Der Katalog wird nur gelesen."));
                }, Buttons::confirm(crate::tr("Markieren"), n));
                match a {
                    Answer::Primary => {
                        if let Some(Ok(v)) = ids.take() {
                            let label = crate::trf!("{n} Stichwörter werden nicht exportiert", n = v.len());
                            self.keyword_job(label, move |db| library::keyword_arrange::set_export(db, &v, false));
                        }
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::ApplySuggestions { items, impact } => {
                use library::keyword_suggest::Change;
                let below = items.iter().filter(|x| matches!(x.0, Change::Below { .. })).count();
                let merged = items.len() - below;
                let ready = matches!(impact, Some(Ok(_)));
                let a = dialog::show(ctx, "bib-vorschlaege-anwenden", &crate::trf!("{n} Vorschläge anwenden?", n = items.len()), dialog::WIDTH, |ui| {
                    match impact {
                        None => dialog::pending(ui, crate::tr("wird ermittelt …")),
                        Some(Err(e)) => dialog::warning(ui, e),
                        Some(Ok(p)) => dialog::text(ui, &crate::trf!("{a} Stichwörter werden untergeordnet, {b} zusammengeführt; {c} betroffen.", a = below, b = merged, c = crate::dialog::count(*p, crate::tr("Foto"), crate::tr("Fotos")))),
                    }
                    for (_, t) in items.iter().take(6) {
                        dialog::chip(ui, t);
                    }
                    if items.len() > 6 {
                        dialog::hint(ui, &crate::trf!("und {n} weitere", n = items.len() - 6));
                    }
                }, Buttons::confirm(crate::tr("Anwenden"), ready));
                match a {
                    Answer::Primary => {
                        let changes: Vec<Change> = items.iter().map(|x| x.0).collect();
                        let ticket = self.load_ticket();
                        self.in_background(
                            move |db| {
                                // always a backup first: suggestions change many keywords at once
                                library::backup::create_action_backup(db, "suggestions")?;
                                let r = library::keyword_suggest::apply(db, &changes)?;
                                Ok((r, ticket.load(db).ok()))
                            },
                            move |b, actions, r| match r {
                                Ok(((snap, done, skipped), loaded)) => {
                                    b.reload_keywords();
                                    b.adopt_or_reload(loaded);
                                    b.after_collections_changed();
                                    let label = if skipped.is_empty() { crate::trf!("{n} Vorschläge angewendet", n = done) } else { crate::trf!("{n} Vorschläge angewendet, {m} übersprungen", n = done, m = skipped.len()) };
                                    actions.push(Action::Status(std::iter::once(label.clone()).chain(keyword_status(&snap)).collect::<Vec<_>>().join(" · ")));
                                    if !snap.is_empty() {
                                        b.manage.push(Undo::Snap { label, snap, keywords: true, smart: true });
                                    }
                                    if let Some(a) = &mut b.manage.arrange {
                                        a.close_suggestions();
                                    }
                                }
                                Err(e) => b.dialog = Some(Dialog::Error(e)),
                            },
                        );
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::DeleteKeyword { id, name, keep_children, loss } => {
                let id = *id;
                let ready = matches!(loss, Some(Ok(_)));
                let a = dialog::show(ctx, "bib-oberbegriff-loeschen", &crate::trf!("„{a}“ löschen?", a = name), dialog::WIDTH, |ui| {
                    match loss {
                        None => dialog::pending(ui, crate::tr("wird ermittelt …")),
                        Some(Err(e)) => dialog::warning(ui, e),
                        Some(Ok((all, own, children))) => {
                            let all_text = crate::trf!("Mit allen Unterbegriffen löschen ({n} Unterbegriffe; {p} verlieren Stichwörter)", n = children, p = crate::dialog::count(*all, crate::tr("Foto"), crate::tr("Fotos")));
                            let own_text = crate::trf!("Nur „{a}“ löschen; Unterbegriffe rücken eine Ebene hoch ({p} verlieren „{a}“)", a = name, p = crate::dialog::count(*own, crate::tr("Foto"), crate::tr("Fotos")));
                            ui.radio_value(keep_children, false, all_text);
                            ui.radio_value(keep_children, true, own_text);
                        }
                    }
                    dialog::hint(ui, crate::tr("Die Fotos bleiben in der Bibliothek."));
                }, Buttons::destructive(crate::tr("Löschen"), ready));
                match a {
                    Answer::Primary => {
                        let keep_kids = *keep_children;
                        let label = crate::trf!("„{a}“ gelöscht", a = name);
                        self.keyword_job(label, move |db| {
                            let (all, own, _) = library::keyword_arrange::delete_loss(db, id)?;
                            if (if keep_kids { own } else { all }) >= library::keywords::BACKUP_FROM {
                                library::backup::create_action_backup(db, "delete-keywords")?;
                            }
                            if keep_kids { library::keyword_arrange::delete_keep_children(db, id) } else { library::keyword_arrange::delete_with_children(db, id) }
                        });
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::Delete { target, name, detail } => {
                let (title, text) = match target {
                    Target::Collection(id) => {
                        let kind = self.collections.iter().find(|c| c.id == *id).map_or(0, |c| c.kind);
                        let what = match kind {
                            1 => crate::tr("Der Satz und alles darin werden gelöscht. Die Fotos bleiben in der Bibliothek, ihre Dateien unverändert."),
                            2 => crate::tr("Die Smart-Sammlung (ihre Regel) wird gelöscht. Die Fotos bleiben in der Bibliothek."),
                            _ => crate::tr("Die Sammlung wird gelöscht. Die Fotos bleiben in der Bibliothek, ihre Dateien unverändert."),
                        };
                        (crate::trf!("„{a}“ löschen?", a = name), what)
                    }
                    Target::Keyword(id) => {
                        let person = self.keywords.iter().any(|k| k.id == *id && k.person);
                        let what = if person {
                            crate::tr("Die Person wird gelöscht; ihre Gesichter bleiben, aber ohne Namen. Die Fotos bleiben in der Bibliothek.")
                        } else {
                            crate::tr("Das Stichwort und alle darunter werden gelöscht und von den Fotos genommen. Die Fotos bleiben in der Bibliothek.")
                        };
                        (crate::trf!("„{a}“ löschen?", a = name), what)
                    }
                };
                let ready = matches!(detail, Some(Ok(_)));
                let a = dialog::show(ctx, "bib-loeschen-eintrag", &title, dialog::WIDTH, |ui| {
                    dialog::text(ui, text);
                    match detail {
                        None => dialog::pending(ui, crate::tr("wird ermittelt …")),
                        Some(Ok(t)) => dialog::chip(ui, t),
                        Some(Err(e)) => dialog::warning(ui, e),
                    }
                }, Buttons::destructive(crate::tr("Löschen"), ready));
                match a {
                    Answer::Primary => {
                        let label = crate::trf!("„{a}“ gelöscht", a = name);
                        match *target {
                            Target::Collection(id) => {
                                let smart = self.collections.iter().any(|c| c.id == id && c.kind == 2);
                                self.collection_job(label, smart, move |db| manage::delete_collection(db, id));
                            }
                            Target::Keyword(id) => self.keyword_job(label, move |db| {
                                if manage::keyword_loss(db, id)? >= library::keywords::BACKUP_FROM {
                                    library::backup::create_action_backup(db, "delete-keywords")?;
                                }
                                library::keyword_arrange::delete_with_children(db, id)
                            }),
                        }
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
            Ask::MoveKeyword { id, filter } => {
                let me = *id;
                let name = self.keywords.iter().find(|k| k.id == me).map(|k| k.name.clone()).unwrap_or_default();
                // never below itself
                let mut below = HashSet::from([me]);
                let mut grew = true;
                while grew {
                    grew = false;
                    for k in &self.keywords {
                        if k.parent.is_some_and(|p| below.contains(&p)) && below.insert(k.id) {
                            grew = true;
                        }
                    }
                }
                let f = filter.trim().to_lowercase();
                let mut choices: Vec<(i64, String)> = self
                    .keywords
                    .iter()
                    .filter(|k| !below.contains(&k.id) && (f.is_empty() || k.name.to_lowercase().contains(&f)))
                    .map(|k| (k.id, self.kw_path(k.id).replace('|', " › ")))
                    .collect();
                choices.sort_by_key(|(_, p)| p.to_lowercase());
                choices.truncate(200);
                let mut chosen = None;
                let a = dialog::show(ctx, "bib-stichwort-verschieben", &crate::trf!("„{a}“ verschieben", a = name), dialog::WIDTH, |ui| {
                    dialog::input(ui, crate::tr("Unter das Stichwort (filtern)"), filter);
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for (k, p) in &choices {
                            if lr::list_item(ui, p, false).clicked() {
                                chosen = Some(*k);
                            }
                        }
                    });
                }, Buttons::close());
                if let Some(k) = chosen {
                    self.manage.ask = None;
                    self.move_keyword(me, Some(k));
                    keep = false;
                } else if a != Answer::Open {
                    keep = false;
                }
            }
            Ask::Imports { list } => {
                let mut request: Option<(i64, String, bool)> = None;
                let a = dialog::show(ctx, "bib-importe", crate::tr("Importe"), 620.0, |ui| {
                    match list {
                        None => dialog::pending(ui, crate::tr("wird ermittelt …")),
                        Some(Err(e)) => dialog::warning(ui, e),
                        Some(Ok(v)) if v.is_empty() => dialog::text(ui, crate::tr("Keine Importe")),
                        Some(Ok(v)) => {
                            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                                egui::Grid::new("bib-importe-liste").num_columns(4).spacing(egui::vec2(14.0, 6.0)).striped(true).show(ui, |ui| {
                                    for h in ["Datum", "Quelle", "Fotos", ""] {
                                        ui.label(egui::RichText::new(crate::tr(h)).small().color(lr::TEXT_DIM()));
                                    }
                                    ui.end_row();
                                    for i in v.iter() {
                                        let when = import_date(i.begin);
                                        let source = if i.source.is_empty() { import_kind(&i.kind) } else { format!("{} · {}", import_kind(&i.kind), i.source) };
                                        ui.label(&when);
                                        ui.allocate_ui_with_layout(egui::vec2(330.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(&source).truncate()));
                                        ui.label(crate::library_ui::thousands(i.photos));
                                        let label = format!("{when} · {source}");
                                        ui.menu_button("…", |ui| {
                                            if lr::menu_item(ui, crate::tr("Fotos dieses Imports aus der Bibliothek entfernen …"), "", i.photos > 0) {
                                                request = Some((i.id, label.clone(), false));
                                            }
                                            ui.separator();
                                            if lr::menu_item(ui, crate::tr("Eintrag löschen …"), "", true) {
                                                request = Some((i.id, label.clone(), true));
                                            }
                                        });
                                        ui.end_row();
                                    }
                                });
                            });
                        }
                    }
                }, Buttons::close());
                if let Some((run, label, entry_only)) = request {
                    self.ask_remove_import(run, label, entry_only);
                    return;
                }
                if a != Answer::Open {
                    keep = false;
                }
            }
            Ask::RemoveImport { run, label, entry_only, loss } => {
                let ready = *entry_only || matches!(loss, Some(Ok(_)));
                let title = if *entry_only { crate::tr("Eintrag des Imports löschen?") } else { crate::tr("Fotos des Imports aus der Bibliothek entfernen?") };
                let a = dialog::show(ctx, "bib-import-entfernen", title, dialog::WIDTH, |ui| {
                    dialog::chip(ui, label);
                    if *entry_only {
                        dialog::text(ui, crate::tr("Nur der Eintrag in der Liste geht. Die Fotos bleiben in der Bibliothek; sie zählen dann nicht mehr als „Zuletzt importiert“."));
                    } else {
                        dialog::text(ui, crate::tr("Die Dateien bleiben unverändert. Aus der Bibliothek verschwinden:"));
                        match loss {
                            None => dialog::pending(ui, crate::tr("wird ermittelt …")),
                            Some(Ok(l)) => loss_lines(l).iter().for_each(|t| dialog::chip(ui, t)),
                            Some(Err(e)) => dialog::warning(ui, e),
                        }
                        dialog::hint(ui, crate::tr("Der Abgleich nimmt die Fotos nicht wieder auf."));
                    }
                }, Buttons::destructive(if *entry_only { crate::tr("Eintrag löschen") } else { crate::tr("Entfernen") }, ready));
                match a {
                    Answer::Primary => {
                        let run = *run;
                        if *entry_only {
                            self.photos_job(crate::tr("Import-Eintrag gelöscht").into(), move |db| manage::delete_import_entry(db, run));
                        } else {
                            self.photos_job(crate::tr("Fotos des Imports aus der Bibliothek entfernt").into(), move |db| manage::remove_import_photos(db, run));
                        }
                        keep = false;
                    }
                    Answer::Cancel => keep = false,
                    Answer::Open => {}
                }
            }
        }
        if keep && self.manage.ask.is_none() {
            self.manage.ask = Some(ask);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loss_lines_name_only_what_is_lost() {
        let l = Loss { photos: 3, copies: 0, edited: 2, rated: 0, keywords: 0, collections: 1, faces: 0 };
        let v = loss_lines(&l);
        assert_eq!(v.len(), 2, "the places in collections are kept, not lost: {v:?}");
        assert!(v[0].contains('3'));
    }
}

/// Status text after a keyword change: the label, the smart collections that followed or were kept unchanged
/// (ambiguous terms), and a follow-up step that failed after the change was saved (the change stands, ⌘Z works).
/// What a change of keywords brought along beyond itself (smart collections, files not written); `None`: nothing.
pub(crate) fn keyword_status(snap: &Snapshot) -> Option<String> {
    let mut parts = Vec::new();
    match snap.smart_changed() {
        0 => {}
        1 => parts.push(crate::tr("1 Smart-Sammlung angepasst").to_string()),
        n => parts.push(crate::trf!("{n} Smart-Sammlungen angepasst", n = n)),
    }
    if !snap.smart_kept().is_empty() {
        parts.push(crate::trf!("Smart-Sammlungen unverändert (Begriff mehrdeutig): {a}", a = snap.smart_kept().join(", ")));
    }
    if let Some(w) = snap.warnings().first() {
        parts.push(crate::trf!("Gespeichert, aber nicht alles nachgezogen: {e}", e = w));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod put_back_tests {
    use super::*;

    /// A step put back after a failed ⌘Z keeps its place: newer steps stay newer.
    #[test]
    fn put_back_keeps_the_order() {
        let mut m = Manage::default();
        let step = |n: &str| Undo::Quick { label: n.into(), images: Vec::new() };
        m.push(step("a"));
        m.push(step("b"));
        let at = m.undo_at[1];
        let b = m.undo.pop().unwrap();
        m.undo_at.pop();
        m.push(step("c"));
        m.put_back(b, at);
        let labels: Vec<&str> = m.undo.iter().map(|u| match u {
            Undo::Quick { label, .. } => label.as_str(),
            _ => "",
        }).collect();
        assert_eq!(labels, ["a", "b", "c"]);
        assert!(m.undo_at.windows(2).all(|w| w[0] <= w[1]));
    }
}
