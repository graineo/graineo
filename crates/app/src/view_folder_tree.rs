//! "Ordner ansehen" (⌘O): the section "ANGESEHEN" at the top of the left panel. The root is the chosen folder,
//! below it a folder tree that reads one level when a folder is opened (no depth limit; hidden folders and packages
//! are left out, see `view_folder::children`). A click on a folder shows its photos; the switch "Unterordner
//! einbeziehen" (default on) decides whether the photos of its subfolders are shown too. The section stays while the
//! folder is viewed, also when another source of the library is chosen; it goes with "Schließen".
//!
//! Refreshing (button, ⌥⌘R, and quietly when the window gets the focus back, at most every few seconds) reads the
//! shown folder and the open tree nodes again in a background thread; there is no file system watching and no
//! polling. New photos appear, removed ones go, selection and active photo stay where possible.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;
use sysdirs::clock::Instant;

use eframe::egui;
use library::db::Row;

use super::{view_id, Action, Filter, LibraryView, Source, VIEW_FOLDER};
use crate::lr;
use crate::view_folder::{self, Child, Listing};

/// Setting: include the photos of subfolders (default on: the root shows everything, as before).
pub const SUBFOLDERS_KEY: &str = "viewFolderSubfolders";

/// Quiet look at the folder when the window gets the focus back: not more often than this.
pub const FOCUS_CHECK_EVERY: Duration = Duration::from_secs(5);

pub fn include_subfolders() -> bool {
    library::settings::value(SUBFOLDERS_KEY).as_bool().unwrap_or(true)
}

/// `a` + `/` + `b` for relative tree paths ("" is the root).
pub fn rel_join(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.to_string()
    } else {
        format!("{a}/{b}")
    }
}

/// Folder of a relative tree path (component by component, so Windows paths get their own separators).
pub fn dir_of(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').filter(|t| !t.is_empty()).fold(root.to_path_buf(), |p, t| p.join(t))
}

/// What a background refresh found.
pub(super) struct Refreshed {
    root: PathBuf,
    sel: String,
    recursive: bool,
    manual: bool,
    listing: Listing,
    /// rows for the photos not shown before
    new_rows: Vec<Row>,
    /// subfolders of the open nodes, read again
    children: Vec<(String, Option<Vec<Child>>)>,
}

/// The shown folder read in the background (opening, another folder of the tree, the switch).
struct Listed {
    listing: Listing,
    rows: Vec<Row>,
}

/// A listing on its way: started when, for which folder (a newer one replaces it).
struct ListingJob {
    rx: Receiver<Listed>,
    since: Instant,
}

/// State of the viewed folder's tree.
pub(super) struct ViewTree {
    pub root: PathBuf,
    /// shown folder, relative to the root ("" = the root)
    pub sel: String,
    /// open nodes (the root is open from the start)
    pub open: HashSet<String>,
    /// subfolders of the nodes read so far (`None`: not readable)
    pub children: HashMap<String, Option<Vec<Child>>>,
    loading: HashSet<String>,
    tx: Sender<(String, Option<Vec<Child>>)>,
    rx: Receiver<(String, Option<Vec<Child>>)>,
    /// photos of the root (last time it was listed) and whether that hit the limit
    pub root_count: (usize, bool),
    refresh: Option<Receiver<Refreshed>>,
    /// manual refresh asked while one runs: say the result
    refresh_manual: bool,
    pub last_check: Instant,
    focused: bool,
    /// the shown folder is being read (a hanging network drive must not freeze the window)
    listing: Option<ListingJob>,
    /// photo to make active once the listing is there (a file opened from the Finder or the command line)
    pub want_active: Option<PathBuf>,
    /// IDs of the photos seen in this folder (path → file ID): a photo keeps its ID when another folder of the tree
    /// is chosen and back (active photo, previews, loaded settings stay)
    ids: HashMap<PathBuf, i64>,
}

impl ViewTree {
    pub fn new(root: PathBuf) -> Self {
        let (tx, rx) = channel();
        ViewTree {
            root,
            sel: String::new(),
            open: HashSet::from([String::new()]),
            children: HashMap::new(),
            loading: HashSet::new(),
            tx,
            rx,
            root_count: (0, false),
            refresh: None,
            refresh_manual: false,
            last_check: Instant::now(),
            focused: true,
            listing: None,
            want_active: None,
            ids: HashMap::new(),
        }
    }

    /// The folder shown now.
    pub fn shown_dir(&self) -> PathBuf {
        dir_of(&self.root, &self.sel)
    }

    /// Read the subfolders of `rel` (once; in the background unless `now`).
    fn want_children(&mut self, rel: &str, now: bool, ctx: Option<&egui::Context>) {
        if self.children.contains_key(rel) || self.loading.contains(rel) {
            return;
        }
        let dir = dir_of(&self.root, rel);
        if now {
            self.children.insert(rel.to_string(), view_folder::children(&dir));
            return;
        }
        self.loading.insert(rel.to_string());
        let (tx, rel, ctx) = (self.tx.clone(), rel.to_string(), ctx.cloned());
        sysdirs::thread::background("view-folder-tree", move || {
            let _ = tx.send((rel, view_folder::children(&dir)));
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    fn take_children(&mut self) {
        while let Ok((rel, c)) = self.rx.try_recv() {
            self.loading.remove(&rel);
            self.children.insert(rel, c);
        }
    }
}

/// Rows for photos of a viewed folder (rating and virtual copies from the sidecar, read only). `ids`: known file IDs
/// by path (a new ID otherwise).
pub(super) fn viewed_rows(dir: &Path, names: &[String], ids: &HashMap<PathBuf, i64>) -> Vec<Row> {
    let raw_stems: HashSet<String> = names.iter().filter(|n| library::format_from_extension(n).is_some_and(library::is_raw)).filter_map(|n| n.rsplit_once('.').map(|(s, _)| s.to_lowercase())).collect();
    let mut rows: Vec<Row> = Vec::new();
    for n in names {
        let Some(f) = library::format_from_extension(n) else { continue };
        let path = dir.join(n);
        let raw_beside = !library::is_raw(f) && n.rsplit_once('.').is_some_and(|(s, _)| raw_stems.contains(&s.to_lowercase()));
        let values = match library::sidecar::read(&path, f, raw_beside).0 {
            library::xmp::ReadResult::Ok(w) => w,
            _ => library::xmp::Values::default(),
        };
        let m = sysdirs::vfs::metadata(&path).ok();
        let basis = Row {
            image: 0,
            file: 0,
            folder: VIEW_FOLDER,
            name: n.clone(),
            format: f.to_string(),
            copy: None,
            stars: values.stars,
            flag: values.flag,
            label: values.label,
            status: 0,
            camera: None,
            capture: None,
            run: None,
            size: m.as_ref().map(|m| m.len() as i64),
            mtime: m.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(sysdirs::clock::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64),
            width: None,
            height: None,
            orientation: None,
            lens: None,
            aperture: None,
            focal: None,
            iso: None,
            time: None,
            ai_quality: None,
            aesthetic: None,
            aesthetic_ranks: Default::default(),
            changed: None,
            imported: None,
            from_lightroom: false,
            sidecar_jpeg: None,
            jpeg_for: None,
            place: None,
        };
        let file = ids.get(&path).copied().unwrap_or_else(view_id);
        rows.push(Row { image: file, file, ..basis.clone() });
        for k in library::sidecar::read_copies(values.copies_json.as_deref()) {
            let id = view_id();
            rows.push(Row { image: id, file, copy: Some(k.name), stars: k.stars, flag: k.flag, label: k.label, ..basis.clone() });
        }
    }
    rows
}

/// Status text after a refresh (`None`: nothing to say).
pub fn refresh_text(new: usize, gone: usize, manual: bool) -> Option<String> {
    match (new, gone) {
        (0, 0) if manual => Some(crate::tr("Ordner aktualisiert – keine Änderung").to_string()),
        (0, 0) => None,
        (n, 0) => Some(crate::trf!("{a} neu", a = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")))),
        (0, g) => Some(crate::trf!("{a} entfernt", a = crate::dialog::count(g, crate::tr("Foto"), crate::tr("Fotos")))),
        (n, g) => Some(crate::trf!("{a} neu, {b} entfernt", a = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")), b = g)),
    }
}

impl LibraryView {
    /// Start viewing `dir` (⌘O, command line, "graineo <file>"): new tree, the root shown.
    pub(super) fn view_open(&mut self, dir: &Path) {
        // a newly opened folder starts with the default order again: no reading of all headers for it
        self.view_sort_chosen = false;
        let mut tree = ViewTree::new(dir.to_path_buf());
        tree.want_children("", self.loader.foreground, self.quick_ctx.as_ref());
        self.view_tree = Some(tree);
        self.view_list();
        self.source = Source::All; // forces the switch below
        self.set_source(Source::Browse(dir.to_path_buf()));
        // search and column filters apply to the library: in a foreign folder they would
        // silently hide everything (no keywords, no capture dates in the database)
        if self.filter != Filter::default() || self.facets.as_ref().is_some_and(|f| f.active()) {
            engine::log("view folder: filter reset");
            self.filter = Filter::default();
            if let Some(f) = &mut self.facets {
                f.reset();
            }
        }
        self.refilter = true;
        let pending = TEST_SELECT.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(rel) = pending {
            self.view_open_down(&rel);
        }
        // test aid: photos picked in the folder opened from the command line
        self.view_test_pending();
    }

    /// List the shown folder of the tree and take its rows. Listing, sidecars and `stat` per file run in a background
    /// thread (a hanging network drive must not freeze the window); the rows come in [`Self::view_poll`], meanwhile the
    /// block and the grid say that the folder is being read. Test runs list in the foreground.
    pub(super) fn view_list(&mut self) {
        let foreground = self.loader.foreground || self.view_list_now;
        let ctx = self.quick_ctx.clone();
        let Some(tree) = &mut self.view_tree else { return };
        let (dir, recursive, ids) = (tree.shown_dir(), include_subfolders(), tree.ids.clone());
        let job = {
            let dir = dir.clone();
            move || {
                crate::test_delay::io(&dir);
                let listing = view_folder::list(&dir, recursive);
                let rows = viewed_rows(&dir, &listing.names, &ids);
                Listed { listing, rows }
            }
        };
        // a refresh still running read an older state
        tree.refresh = None;
        if foreground {
            tree.listing = None;
            let l = job();
            self.view_take_listing(l);
            return;
        }
        let (tx, rx) = channel();
        sysdirs::thread::background("view-folder-list", move || {
            let _ = tx.send(job());
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        tree.listing = Some(ListingJob { rx, since: Instant::now() });
        self.viewed_listing = None;
        // the photos of another folder go at once; the same folder (after deleting, the switch) keeps them meanwhile
        if self.viewed.as_ref().is_none_or(|(d, _)| d != &dir) {
            self.insert_viewed(&dir, Vec::new());
        }
    }

    /// Take a listing of the shown folder.
    fn view_take_listing(&mut self, l: Listed) {
        let Some(tree) = &mut self.view_tree else { return };
        let dir = tree.shown_dir();
        let mut rows = l.rows;
        library::db::mark_pairs(&mut rows);
        for z in rows.iter().filter(|z| z.copy.is_none()) {
            tree.ids.insert(dir.join(&z.name), z.file);
        }
        if tree.sel.is_empty() {
            tree.root_count = (photo_count(&l.listing.names), l.listing.truncated);
        }
        tree.last_check = Instant::now();
        self.viewed_listing = Some(l.listing);
        self.insert_viewed(&dir, rows);
    }

    /// The shown folder is being read: since when (`None`: not reading).
    pub(super) fn view_listing_since(&self) -> Option<Instant> {
        self.view_tree.as_ref().and_then(|t| t.listing.as_ref()).map(|j| j.since)
    }

    /// Take a listing that came from the background: rows in, filter, the wanted or first photo active.
    fn view_poll_listing(&mut self) {
        let Some(tree) = &mut self.view_tree else { return };
        let Some(job) = &tree.listing else { return };
        let Ok(l) = job.rx.try_recv() else { return };
        tree.listing = None;
        let want = tree.want_active.take();
        self.view_take_listing(l);
        self.refilter = true;
        self.apply_filter();
        if let Some(b) = want.and_then(|a| self.visible_photo_at(&a)) {
            self.set_active(b);
        }
        self.view_activate_first();
        self.view_test_pending();
    }

    /// A folder of the tree clicked: show its photos (the library source becomes the viewed folder again).
    pub(super) fn view_select(&mut self, rel: &str) {
        let Some(tree) = &mut self.view_tree else { return };
        tree.sel = rel.to_string();
        let root = tree.root.clone();
        self.view_list();
        // to the top of the new list, like any other source
        self.source = Source::All;
        self.set_source(Source::Browse(root));
        self.refilter = true;
        self.apply_filter();
        self.view_activate_first();
    }

    /// Test aid (`GRAINEO_LIBRARY_TEST="view=A/B"`): open the tree down to `rel` (read in the foreground) and show it.
    pub(super) fn view_test_select(&mut self, rel: &str) {
        // the hook can run before the folder from the command line is opened (again): then also right after that
        *TEST_SELECT.lock().unwrap_or_else(|e| e.into_inner()) = Some(rel.to_string());
        self.view_open_down(rel);
    }

    fn view_open_down(&mut self, rel: &str) {
        let Some(tree) = &mut self.view_tree else { return };
        let mut part = String::new();
        for t in std::iter::once("").chain(rel.split('/').filter(|t| !t.is_empty())) {
            part = rel_join(&part, t);
            tree.want_children(&part, true, None);
            tree.open.insert(part.clone());
        }
        self.view_select(rel);
    }

    /// "Unterordner einbeziehen" switched: list the shown folder again.
    pub(super) fn view_set_subfolders(&mut self, on: bool) {
        library::settings::set(SUBFOLDERS_KEY, serde_json::json!(on));
        if self.view_tree.is_some() {
            self.view_list();
            self.refilter = true;
            self.apply_filter();
            self.view_activate_first();
        }
    }

    /// The active photo is not in the list (any more): the first one becomes active.
    fn view_activate_first(&mut self) {
        if !self.active.is_some_and(|a| self.visible.iter().any(|&i| self.rows[i].image == a)) {
            if let Some(&i) = self.visible.first() {
                let b = self.rows[i].image;
                self.set_active(b);
            }
        }
    }

    /// Read the shown folder and the open tree nodes again (button, ⌥⌘R, focus back). In a background thread; the
    /// result is taken in [`Self::view_poll`]. `manual`: say the result also when nothing changed.
    pub fn refresh_viewed(&mut self, manual: bool) {
        let foreground = self.loader.foreground;
        let ctx = self.quick_ctx.clone();
        let Some(tree) = &mut self.view_tree else { return };
        tree.last_check = Instant::now();
        tree.refresh_manual |= manual;
        if tree.refresh.is_some() {
            return;
        }
        let (root, sel, recursive) = (tree.root.clone(), tree.sel.clone(), include_subfolders());
        let known: HashSet<String> = self.viewed.as_ref().map(|(_, z)| z.iter().filter(|z| z.copy.is_none()).map(|z| z.name.clone()).collect()).unwrap_or_default();
        let open: Vec<String> = tree.open.iter().filter(|r| tree.children.contains_key(*r)).cloned().collect();
        let job = move || {
            let dir = dir_of(&root, &sel);
            let listing = view_folder::list(&dir, recursive);
            let fresh: Vec<String> = listing.names.iter().filter(|n| !known.contains(*n)).cloned().collect();
            let new_rows = viewed_rows(&dir, &fresh, &HashMap::new());
            let children = open.into_iter().map(|r| {
                let c = view_folder::children(&dir_of(&root, &r));
                (r, c)
            }).collect();
            Refreshed { root, sel, recursive, manual, listing, new_rows, children }
        };
        let (tx, rx) = channel();
        if foreground {
            let _ = tx.send(job());
        } else {
            let _ = sysdirs::thread::Builder::new().name("ansehen-aktualisieren".into()).spawn(move || {
                let _ = tx.send(job());
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            });
        }
        tree.refresh = Some(rx);
    }

    /// Every frame while a folder is viewed: take loaded tree levels and a finished refresh; look again quietly when
    /// the window gets the focus back.
    pub(super) fn view_poll(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        self.view_poll_listing();
        let Some(tree) = &mut self.view_tree else { return };
        tree.take_children();
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let back = focused && !tree.focused;
        tree.focused = focused;
        if back && tree.refresh.is_none() && tree.listing.is_none() && tree.last_check.elapsed() >= FOCUS_CHECK_EVERY {
            self.refresh_viewed(false);
        } else if test_refresh_due() {
            self.refresh_viewed(true);
        }
        let Some(tree) = &mut self.view_tree else { return };
        let Some(rx) = &tree.refresh else { return };
        let Ok(r) = rx.try_recv() else { return };
        tree.refresh = None;
        let manual = std::mem::take(&mut tree.refresh_manual) || r.manual;
        if let Some(t) = self.view_take_refresh(r, manual) {
            actions.push(Action::Status(t));
        }
    }

    /// Take a finished refresh: new photos in, removed ones out, the rest (IDs, ratings shown) unchanged. Returns the
    /// status text.
    pub(super) fn view_take_refresh(&mut self, r: Refreshed, manual: bool) -> Option<String> {
        let tree = self.view_tree.as_mut()?;
        if r.root != tree.root {
            return None;
        }
        for (rel, c) in r.children {
            tree.children.insert(rel, c);
        }
        // another folder or the switch changed meanwhile: that listing is newer
        if r.sel != tree.sel || r.recursive != include_subfolders() {
            return None;
        }
        let dir = tree.shown_dir();
        if tree.sel.is_empty() {
            tree.root_count = (photo_count(&r.listing.names), r.listing.truncated);
        }
        let keep: HashSet<&str> = r.listing.names.iter().map(String::as_str).collect();
        let mut rows: Vec<Row> = self.viewed.as_ref().map(|(_, z)| z.clone()).unwrap_or_default();
        let before: HashSet<String> = rows.iter().filter(|z| z.copy.is_none()).map(|z| z.name.clone()).collect();
        let gone = before.iter().filter(|n| !keep.contains(n.as_str())).count();
        let new = r.new_rows.iter().filter(|z| z.copy.is_none() && !before.contains(&z.name)).count();
        if gone == 0 && new == 0 {
            self.viewed_listing = Some(r.listing);
            return refresh_text(0, 0, manual);
        }
        rows.retain(|z| keep.contains(z.name.as_str()));
        rows.extend(r.new_rows.into_iter().filter(|z| !before.contains(&z.name)));
        for z in rows.iter_mut() {
            (z.sidecar_jpeg, z.jpeg_for) = (None, None);
        }
        library::db::mark_pairs(&mut rows);
        for z in rows.iter().filter(|z| z.copy.is_none()) {
            tree.ids.insert(dir.join(&z.name), z.file);
        }
        self.viewed_listing = Some(r.listing);
        self.insert_viewed(&dir, rows);
        let ids: HashSet<i64> = self.index.keys().copied().collect();
        self.selection.retain(|b| ids.contains(b));
        self.apply_filter();
        if matches!(self.source, Source::Browse(_)) {
            self.view_activate_first();
        }
        refresh_text(new, gone, manual)
    }

    /// Leave the viewed folder entirely (band "Schließen", menu of the root).
    pub(super) fn view_close(&mut self) {
        self.view_tree = None;
    }

    /// The block "OFFENER ORDNER" at the top of the left panel (1.7), a surface of its own while a folder is viewed
    /// (⌘O): header with "?" (what works here); the folder row with name, the
    /// menu ⋯ ("Unterordner einbeziehen", "Bewertungen als XMP", "Ordner neu einlesen") and ✕ (close); below it the
    /// subfolders when opened, the limit note, and "Zur Bibliothek hinzufügen …". The path is the folder row's tooltip.
    /// It replaces the former section "ANGESEHEN" and the band below the top bar.
    pub(super) fn view_section(&mut self, ui: &mut egui::Ui) {
        if self.view_tree.is_none() {
            return;
        }
        let browsing = matches!(self.source, Source::Browse(_)) && !self.grid_replaced();
        let foreground = self.loader.foreground;
        let ctx = ui.ctx().clone();
        let mut select: Option<String> = None;
        let (mut subfolders, mut close, mut add, mut refresh) = (None::<bool>, false, false, false);
        // the way in names a selection of several photos without a library entry, otherwise the folder
        let pick = self.view_add_selection();
        let (mut add_pick, mut only_new) = (false, None::<bool>);
        let only_new_now = self.view_only_new();
        let open_id = ui.scope_id().with("open-folder-open");
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(true);
        // header: caret and title (a click folds the block), "?" at the right (the panel's collapse button sits in the
        // panel's title band, left_band.rs)
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(egui::vec2(w, lr::SECTION_HEAD_H), egui::Sense::hover());
        {
            let p = ui.painter();
            let caret = if open { lr::Icon::CaretDown } else { lr::Icon::CaretRight };
            lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(head.left() + 12.0 + 5.5, head.center().y), egui::vec2(11.0, 11.0)), caret, lr::TEXT_DIM());
            let g = lr::caps(p, crate::tr("Offener Ordner"), lr::semibold(11.5), lr::TEXT_STRONG());
            p.galley(egui::pos2(head.left() + 28.0, head.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        }
        let buttons = egui::Rect::from_min_max(egui::pos2(head.right() - 4.0 - lr::ICON_BUTTON, head.top()), egui::pos2(head.right() - 4.0, head.bottom()));
        // caret and title fold the block; the "?" at the right has its own area (no click area under it)
        let fold = egui::Rect::from_min_max(head.min, egui::pos2(buttons.left() - lr::ITEM_GAP, head.bottom()));
        let head_resp = ui.interact(fold, ui.id().with("open-folder-head"), egui::Sense::click());
        // a child that does not move the block's cursor (the header row is already allocated in full)
        let mut b = ui.new_child(egui::UiBuilder::new().max_rect(buttons).layout(egui::Layout::right_to_left(egui::Align::Center)));
        b.allocate_ui_with_layout(egui::vec2(lr::ICON_BUTTON, lr::ICON_BUTTON), egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
            crate::help::info(ui, "ordner-ansehen", "Ordner ansehen", &crate::help::VIEW_FOLDER);
        });
        if head_resp.clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_temp(open_id, open));
        }
        if open {
            let note = self.viewed_listing.as_ref().and_then(Listing::limit_note);
            let reading = self.view_listing_since();
            if let Some(tree) = &mut self.view_tree {
                tree.take_children();
                let name = super::view_folder_band::folder_name(&tree.root);
                let has = tree.children.get("").map(|c| c.as_ref().is_some_and(|c| !c.is_empty())).unwrap_or(true);
                let tree_open = tree.open.contains("");
                let row = folder_row(ui, &name, browsing && tree.sel.is_empty(), has.then_some(tree_open));
                lr::hover_tip(ui, &row.resp, &tree.root.display().to_string());
                row.resp.context_menu(|ui| {
                    if lr::menu_item(ui, crate::tr("Schließen"), "", true) {
                        close = true;
                    }
                });
                egui::Popup::menu(&row.menu).show(|ui| {
                    ui.set_min_width(220.0);
                    let mut sub = include_subfolders();
                    if check_item(ui, sub, crate::tr("Unterordner einbeziehen"), crate::tr("Aus: nur die Fotos direkt im gewählten Ordner")) {
                        sub = !sub;
                        subfolders = Some(sub);
                    }
                    // browser: sidecars are kept in the browser; next to the photos only with write access (browser.rs)
                    if crate::browser::ACTIVE {
                        let on = crate::browser::sidecars_in_folder();
                        if check_item(ui, on, crate::tr("XMP neben die Fotos schreiben"), crate::tr("Bearbeitungen und Bewertungen zusätzlich als NAME.xmp in den Ordner schreiben (Chrome, Edge; fragt einmal nach Schreibzugriff). Aus: nur im Browser gesichert")) {
                            crate::browser::set_sidecars_in_folder(!on);
                        }
                        let folder = tree.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        if lr::menu_item(ui, crate::tr("XMP herunterladen (ZIP)"), "", true) {
                            crate::browser::download_sidecars(&folder);
                        }
                    }
                    ui.separator();
                    if lr::menu_item(ui, crate::tr("Ordner neu einlesen"), &crate::shortcuts::display("refresh_folder"), true) {
                        refresh = true;
                    }
                    // while the button below names the selection, the whole folder is here
                    if library::db::CATALOG && !pick.is_empty() && lr::menu_item(ui, crate::tr("Ganzen Ordner zur Bibliothek hinzufügen …"), "", true) {
                        add = true;
                    }
                });
                lr::hover_tip(ui, &row.menu, crate::tr("Ordneroptionen"));
                // without the catalogue (browser) there is no "Alle Fotos" to go back to
                lr::hover_tip(ui, &row.close, if library::db::CATALOG { crate::tr("Ordner nicht mehr ansehen – zurück zu „Alle Fotos“") } else { crate::tr("Ordner schließen") });
                close |= row.close.clicked();
                if row.triangle {
                    if tree_open {
                        tree.open.remove("");
                    } else {
                        tree.open.insert(String::new());
                    }
                }
                if row.clicked {
                    select = Some(String::new());
                }
                if tree.open.contains("") {
                    // the subfolders below the folder row, inside the block's margins
                    let inner = ui.available_rect_before_wrap().shrink2(egui::vec2(8.0, 0.0));
                    let r = ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                        Self::view_nodes(ui, tree, "", 1, browsing, foreground, &ctx, &mut select);
                    });
                    ui.advance_cursor_after_rect(r.response.rect);
                }
            }
            if let Some(since) = reading {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    crate::activity::calm_spinner(ui, 12.0, lr::TEXT_DIM());
                    ui.add(egui::Label::new(egui::RichText::new(reading_text(since)).small().color(lr::TEXT_DIM())).wrap());
                });
            }
            if let Some(note) = note {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    lr::paint_icon(ui.painter(), egui::Rect::from_min_size(ui.cursor().min + egui::vec2(0.0, 2.0), egui::vec2(12.0, 12.0)), lr::Icon::Warning, lr::STATE_WARN());
                    ui.add_space(16.0);
                    ui.add(egui::Label::new(egui::RichText::new(note).small().color(lr::STATE_WARN())).wrap());
                });
            }
            // second row (1.9 proposal): the count, "n neu" as the filter "Nicht in der Bibliothek" and the way in
            ui.add_space(4.0);
            let (total, new) = (self.view_tree.as_ref().map(|t| t.root_count), self.view_new_count());
            let total = total.map_or_else(String::new, |(n, cut)| if cut { format!("{}+", super::thousands(n)) } else { super::thousands(n) });
            let r = summary_row(ui, &total, new, only_new_now, pick.len(), library::db::CATALOG);
            if r.filter {
                only_new = Some(!only_new_now);
            }
            if r.add && pick.is_empty() {
                add = true;
            } else if r.add {
                add_pick = true;
            }
        }
        if let Some(v) = only_new {
            self.set_view_only_new(v);
        }
        if close {
            self.close_view_folder();
        } else if add_pick {
            self.add_paths_to_library(&ctx, pick);
        } else if add {
            if let Some(root) = self.viewed_folder().map(Path::to_path_buf) {
                self.import_folder(&ctx, root);
            }
        } else if refresh {
            self.refresh_viewed(true);
        } else if let Some(on) = subfolders {
            self.view_set_subfolders(on);
        } else if let Some(rel) = select {
            // a row of the folder tree: its grid, also for the folder shown (lib::show_source)
            let same = matches!(self.source, Source::Browse(_)) && self.view_tree.as_ref().is_some_and(|t| t.sel == rel);
            self.view_select(&rel);
            self.want_grid(!same);
        }
    }

    /// The subfolders of `rel` (loaded on demand), recursively for the open ones.
    #[allow(clippy::too_many_arguments)]
    fn view_nodes(ui: &mut egui::Ui, tree: &mut ViewTree, rel: &str, depth: usize, browsing: bool, foreground: bool, ctx: &egui::Context, select: &mut Option<String>) {
        tree.want_children(rel, foreground, Some(ctx));
        let Some(kids) = tree.children.get(rel).cloned() else {
            // reading (a network drive can take a moment): a quiet placeholder of one row
            Self::list_row_text(ui, "…", None, false, depth, None, true);
            return;
        };
        let Some(kids) = kids else {
            Self::list_row_text(ui, crate::tr("nicht lesbar"), None, false, depth, None, true);
            return;
        };
        for c in kids {
            let r = rel_join(rel, &c.name);
            let open = tree.open.contains(&r);
            let count = (c.photos > 0).then(|| super::thousands(c.photos));
            let (click, triangle, _) = Self::list_row_text(ui, &c.name, count, browsing && tree.sel == r, depth, c.has_dirs.then_some(open), false);
            if triangle {
                if open {
                    tree.open.remove(&r);
                } else {
                    tree.open.insert(r.clone());
                }
            }
            if click {
                *select = Some(r.clone());
                if c.has_dirs {
                    tree.open.insert(r.clone());
                }
            }
            if tree.open.contains(&r) {
                Self::view_nodes(ui, tree, &r, depth + 1, browsing, foreground, ctx, select);
            }
        }
    }
}

/// The folder row of the block "OFFENER ORDNER": what was clicked on it.
struct FolderRow {
    resp: egui::Response,
    clicked: bool,
    triangle: bool,
    menu: egui::Response,
    close: egui::Response,
}

/// Photos among these files (relative paths) as the grid shows them: a RAW+JPEG pair (same folder and name) is one
/// photo, like the count below the grid.
/// "Ordner wird gelesen …", after a second with the time so far (a slow network drive is visible as such).
pub(super) fn reading_text(since: Instant) -> String {
    let s = since.elapsed().as_secs();
    if s >= 1 {
        crate::trf!("Ordner wird gelesen … {s} s", s = s)
    } else {
        crate::tr("Ordner wird gelesen …").to_string()
    }
}

fn photo_count(names: &[String]) -> usize {
    names.iter().map(|n| n.rsplit_once('.').map_or(n.as_str(), |(stem, _)| stem).to_lowercase()).collect::<HashSet<_>>().len()
}

/// The folder row (1.7 design): 28 high, 8 in from the block's edges, on [`lr::HOVER_FILL`] while its photos are
/// shown; a triangle when it has subfolders (`open`), folder symbol, name, count, ⋯ and ✕ (24 × 24 each).
fn folder_row(ui: &mut egui::Ui, name: &str, active: bool, open: Option<bool>) -> FolderRow {
    let w = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(egui::vec2(w, 28.0), egui::Sense::hover());
    let rect = outer.shrink2(egui::vec2(8.0, 0.0));
    let resp = ui.interact(rect, ui.scope_id().with("open-folder-row"), egui::Sense::click());
    let close_rect = egui::Rect::from_center_size(egui::pos2(rect.right() - 2.0 - 12.0, rect.center().y), egui::vec2(24.0, 24.0));
    let menu_rect = close_rect.translate(egui::vec2(-24.0, 0.0));
    let menu = ui.interact(menu_rect, ui.scope_id().with("open-folder-menu"), egui::Sense::click());
    let close = ui.interact(close_rect, ui.scope_id().with("open-folder-close"), egui::Sense::click());
    // where ✕ lies (UI tests click it)
    ui.data_mut(|d| d.insert_temp(egui::Id::unique("open-folder-close-rect"), close_rect));
    let tri_rect = egui::Rect::from_min_size(rect.min, egui::vec2(20.0, rect.height()));
    let on_triangle = open.is_some() && resp.interact_pointer_pos().is_some_and(|p| tri_rect.contains(p));
    let p = ui.painter();
    if active || resp.hovered() {
        p.rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    if let Some(o) = open {
        lr::paint_icon(p, egui::Rect::from_center_size(tri_rect.center(), egui::vec2(10.0, 10.0)), if o { lr::Icon::CaretDown } else { lr::Icon::CaretRight }, lr::TEXT_DIM());
    }
    lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0 + 7.0, rect.center().y), egui::vec2(14.0, 14.0)), lr::Icon::Folder, lr::TEXT_DIM());
    let font = egui::TextStyle::Body.resolve(ui.style());
    let name_right = menu_rect.left() - 4.0;
    let name_left = rect.left() + 42.0;
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), font, lr::TEXT_STRONG());
    job.wrap = egui::text::TextWrapping { max_width: (name_right - 4.0 - name_left).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let ng = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(egui::pos2(name_left, rect.center().y - ng.size().y / 2.0), ng, lr::TEXT_STRONG());
    for (r, icon, size) in [(&menu, lr::Icon::DotsThree, 14.0), (&close, lr::Icon::X, 12.0)] {
        let hot = r.hovered();
        if hot {
            p.rect_filled(r.rect, lr::RADIUS_INNER, lr::ICON_BTN_ON());
        }
        lr::paint_icon(p, egui::Rect::from_center_size(r.rect.center(), egui::vec2(size, size)), icon, if hot { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
    }
    let clicked = resp.clicked() && !on_triangle;
    FolderRow { triangle: resp.clicked() && on_triangle, clicked, resp, menu, close }
}

/// What was clicked in the block's second row.
struct SummaryRow {
    filter: bool,
    add: bool,
}

/// The block's second row (1.9 proposal): "n Fotos · m neu" at the left, "m neu" switches the filter "Nicht in der
/// Bibliothek" (shown on [`lr::ICON_BTN_ON`] while on); at the right the way in "+ Aufnehmen" ("+ k aufnehmen" for a
/// selection of `picked` photos). Everything already in the library: only "n Fotos · alle in der Bibliothek". Without a
/// `library` (the browser has no catalogue): only "n Fotos".
fn summary_row(ui: &mut egui::Ui, total: &str, new: usize, filter_on: bool, picked: usize, library: bool) -> SummaryRow {
    let w = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(egui::vec2(w, 26.0), egui::Sense::hover());
    let rect = outer.shrink2(egui::vec2(8.0, 0.0));
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut out = SummaryRow { filter: false, add: false };
    let count = crate::trf!("{n} Fotos", n = total);
    let p = ui.painter().clone();
    let cg = p.layout_no_wrap(count, font.clone(), lr::TEXT_DIM());
    let x0 = rect.left() + 6.0;
    p.galley(egui::pos2(x0, rect.center().y - cg.size().y / 2.0), cg.clone(), lr::TEXT_DIM());
    if !library {
        return out;
    }
    let mut x = x0 + cg.size().x;
    let dot = p.layout_no_wrap(" · ".to_string(), font.clone(), lr::TEXT_DIM());
    p.galley(egui::pos2(x, rect.center().y - dot.size().y / 2.0), dot.clone(), lr::TEXT_DIM());
    x += dot.size().x;
    if new == 0 && !filter_on {
        let g = p.layout_no_wrap(crate::tr("alle in der Bibliothek").to_string(), font, lr::TEXT_DIM());
        p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
        return out;
    }
    // the filter: a small chip around "m neu"
    let g = p.layout_no_wrap(crate::trf!("{n} neu", n = new), font, lr::TEXT());
    let chip = egui::Rect::from_min_size(egui::pos2(x - 4.0, rect.center().y - 10.0), egui::vec2(g.size().x + 8.0, 20.0));
    let r = ui.interact(chip, ui.scope_id().with("open-folder-only-new"), egui::Sense::click());
    let fill = if r.hovered() { lr::HOVER_FILL() } else if filter_on { lr::ICON_BTN_ON() } else { egui::Color32::TRANSPARENT };
    p.rect_filled(chip, lr::RADIUS_INNER, fill);
    if filter_on {
        p.rect_stroke(chip, lr::RADIUS_INNER, egui::Stroke::new(1.0, lr::BTN2_FRAME()), egui::StrokeKind::Inside);
    }
    let color = if filter_on || r.hovered() { lr::TEXT_STRONG() } else { lr::TEXT() };
    p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, color);
    lr::hover_tip(ui, &r, crate::tr("Nur Fotos zeigen, die nicht in der Bibliothek sind"));
    out.filter = r.clicked();
    // the way in at the right end of the row
    let mut text = if picked == 0 { crate::tr("+ Aufnehmen").to_string() } else { crate::trf!("+ {n} aufnehmen", n = picked) };
    // never over "m neu" (longer words in French, a narrow panel): then only "+" (or "+ k"), the tooltip says the rest
    let button_w = p.layout_no_wrap(text.clone(), egui::TextStyle::Button.resolve(ui.style()), lr::TEXT()).size().x + 20.0;
    if rect.right() - button_w < chip.right() + 8.0 {
        text = if picked == 0 { "+".to_string() } else { format!("+ {picked}") };
    }
    let b = ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| lr::secondary_button(ui, None, &text)).inner;
    if picked == 0 {
        lr::hover_tip(ui, &b, crate::tr("Öffnet den Import mit diesem Ordner"));
    } else {
        lr::hover_tip(ui, &b, crate::tr("Öffnet den Import mit den ausgewählten Fotos; der Rest des Ordners bleibt draußen"));
    }
    out.add = b.clicked();
    out
}

/// A menu row with a check mark in front when `on` (the options of the folder menu); the tooltip explains it.
fn check_item(ui: &mut egui::Ui, on: bool, label: &str, tip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(200.0), 28.0), egui::Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    if on {
        lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(rect.left() + 8.0 + 7.0, rect.center().y), egui::vec2(13.0, 13.0)), lr::Icon::Check, lr::TEXT_STRONG());
    }
    let g = p.layout_no_wrap(label.to_string(), egui::TextStyle::Body.resolve(ui.style()), lr::TEXT());
    p.galley(egui::pos2(rect.left() + 30.0, rect.center().y - g.size().y / 2.0), g, lr::TEXT());
    lr::hover_tip(ui, &resp, tip);
    resp.clicked()
}

/// Test aid `GRAINEO_VIEW_REFRESH_TEST=<s>` (own data folder only): once, that many seconds after the start, like the
/// button "Aktualisieren" (screenshots of a refresh in the background).
fn test_refresh_due() -> bool {
    static START: std::sync::OnceLock<Option<(Instant, f64)>> = std::sync::OnceLock::new();
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some((t0, s)) = *START.get_or_init(|| {
        let s: f64 = engine::env::var("GRAINEO_VIEW_REFRESH_TEST").ok()?.parse().ok()?;
        engine::env::var_os("GRAINEO_DATA_DIR").map(|_| (Instant::now(), s))
    }) else {
        return false;
    };
    t0.elapsed().as_secs_f64() >= s && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed)
}

/// Test aid: folder of the tree to show once the viewed folder is open (`GRAINEO_LIBRARY_TEST="view=…"`).
static TEST_SELECT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Colour of the limit note (amber, like other warnings of the left panel).

impl LibraryView {
    /// Test aid: the last look at the viewed folder is long ago (the next focus return looks again).
    #[cfg(test)]
    pub fn view_test_age(&mut self) {
        if let Some(t) = &mut self.view_tree {
            t.last_check = Instant::now() - FOCUS_CHECK_EVERY * 2;
        }
    }

    /// Test aid: "Schließen" in the band of the viewed folder.
    #[cfg(test)]
    pub fn view_test_close(&mut self) {
        self.close_view_folder();
    }
}

/// Rows of the viewed folder now (tests).
#[cfg(test)]
pub(super) fn viewed_names(b: &LibraryView) -> Vec<String> {
    let mut v: Vec<String> = b.visible.iter().map(|&i| b.rows[i].name.clone()).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Audit 1.7 (C): the block counts photos as the grid does (a RAW+JPEG pair is one).
    #[test]
    fn block_counts_photos_not_files() {
        let names: Vec<String> = ["DSCF6853.RAF", "DSCF6853.JPG", "a/x.jpg", "b/x.jpg", "y.dng"].iter().map(|s| s.to_string()).collect();
        assert_eq!(super::photo_count(&names), 4);
    }

    #[test]
    fn relative_paths() {
        assert_eq!(rel_join("", "A"), "A");
        assert_eq!(rel_join("A", "B"), "A/B");
        assert_eq!(dir_of(Path::new("/x"), ""), PathBuf::from("/x"));
        assert_eq!(dir_of(Path::new("/x"), "A/B"), PathBuf::from("/x").join("A").join("B"));
    }

    /// The two UI tests share the setting "Unterordner einbeziehen": one after the other.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn png(p: &Path) {
        sysdirs::vfs::create_dir_all(p.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(24, 16, image::Rgb([60, 100, 80])).save(p).unwrap();
    }

    fn texts(out: &egui::FullOutput) -> Vec<String> {
        out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) => Some(t.galley.text().to_string()), _ => None }).collect()
    }

    /// The tree: the root shows everything (subfolders included, any depth), a folder clicked shows its photos, the
    /// switch limits them to the folder itself; refreshing brings new photos and drops removed ones, the active photo
    /// stays; "Schließen" removes the section.
    #[test]
    fn tree_select_switch_refresh_close() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let root = sysdirs::temp_dir().join(format!("graineo-view-tree-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&root);
        for f in ["top.png", "A/a1.png", "A/deep/er/d.png", "B/b.png"] {
            png(&root.join(f));
        }
        library::settings::set(SUBFOLDERS_KEY, serde_json::json!(true));
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut b = LibraryView::new(&ctx);
        b.browse_folder(&root, None);
        assert_eq!(viewed_names(&b), vec!["A/a1.png", "A/deep/er/d.png", "B/b.png", "top.png"]);
        let tree = b.view_tree.as_ref().unwrap();
        assert_eq!(tree.root_count, (4, false));
        let kids = tree.children.get("").cloned().flatten().unwrap();
        assert_eq!(kids.iter().map(|c| (c.name.as_str(), c.photos, c.has_dirs)).collect::<Vec<_>>(), vec![("A", 1, true), ("B", 1, false)]);
        // the section: header, switch, root with its count, the first level
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(260.0, 600.0));
        let frame = |b: &mut LibraryView, t: f64| {
            crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(screen), time: Some(t), ..Default::default() }, |root| {
                egui::CentralPanel::default().show(root, |ui| b.view_section(ui));
            })
        };
        let all = texts(&frame(&mut b, 0.0)).join(" | ");
        for t in [crate::tr("Offener Ordner").to_uppercase().as_str(), crate::tr("+ Aufnehmen"), &crate::library_ui::view_folder_band::folder_name(&root), "A", "B"] {
            assert!(all.contains(t), "{t}: {all}");
        }
        // a folder clicked: its photos with its subfolders, relative to it; the same photos keep their IDs
        let d_id = b.rows.iter().find(|z| z.name == "A/deep/er/d.png").unwrap().image;
        b.view_select("A");
        assert_eq!(viewed_names(&b), vec!["a1.png", "deep/er/d.png"]);
        assert_eq!(b.rows.iter().find(|z| z.name == "deep/er/d.png").unwrap().image, d_id, "same photo, same ID");
        assert!(matches!(b.source, Source::Browse(ref p) if p == &root), "the source stays the viewed root");
        assert_eq!(b.view_tree.as_ref().unwrap().root_count, (4, false), "the root keeps its count");
        // without subfolders: only the photos directly in it
        b.view_set_subfolders(false);
        assert_eq!(viewed_names(&b), vec!["a1.png"]);
        b.view_set_subfolders(true);
        b.set_active(d_id);
        // refresh: one new, one removed, the active photo stays
        png(&root.join("A/neu.png"));
        sysdirs::vfs::remove_file(root.join("A/a1.png")).unwrap();
        b.refresh_viewed(true);
        let mut actions = Vec::new();
        b.view_poll(&ctx, &mut actions);
        assert_eq!(viewed_names(&b), vec!["deep/er/d.png", "neu.png"]);
        assert_eq!(b.active, Some(d_id));
        let said: Vec<String> = actions.iter().filter_map(|a| match a { Action::Status(t) => Some(t.clone()), _ => None }).collect();
        assert_eq!(said, vec![refresh_text(1, 1, true).unwrap()]);
        // nothing changed: a manual refresh says so, a quiet one says nothing
        b.refresh_viewed(false);
        let mut actions = Vec::new();
        b.view_poll(&ctx, &mut actions);
        assert!(actions.is_empty());
        // the root again: everything
        b.view_select("");
        assert_eq!(viewed_names(&b), vec!["A/deep/er/d.png", "A/neu.png", "B/b.png", "top.png"]);
        // another source of the library keeps the section; closing removes it and the rows
        b.set_source(Source::All);
        assert!(b.view_tree.is_some());
        b.close_view_folder();
        assert!(b.view_tree.is_none());
        assert!(b.rows.iter().all(|z| z.folder != VIEW_FOLDER));
        assert!(texts(&frame(&mut b, 1.0)).is_empty(), "no section without a viewed folder");
        let _ = sysdirs::vfs::remove_dir_all(&root);
    }

    /// A slow drive (simulated, 1.5 s per listing): opening returns at once, the block and the grid say that the folder
    /// is being read, the rows come later and the file opened becomes active.
    #[test]
    fn slow_drive_lists_in_the_background() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let root = sysdirs::temp_dir().join(format!("{}{}", crate::test_delay::SLOW_MARK, sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&root);
        for f in ["a.png", "b.png"] {
            png(&root.join(f));
        }
        library::settings::set(SUBFOLDERS_KEY, serde_json::json!(true));
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut b = LibraryView::new(&ctx);
        b.loader.foreground = false;
        let t0 = Instant::now();
        b.browse_folder(&root, Some(&root.join("b.png")));
        assert!(t0.elapsed() < Duration::from_millis(500), "opening waited for the drive: {:?}", t0.elapsed());
        assert!(b.view_listing_since().is_some());
        assert!(viewed_names(&b).is_empty());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(260.0, 600.0));
        let out = crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |r| {
            egui::CentralPanel::default().show(r, |ui| b.view_section(ui));
        });
        assert!(texts(&out).iter().any(|t| t.starts_with(crate::tr("Ordner wird gelesen …"))), "{:?}", texts(&out));
        let mut actions = Vec::new();
        while b.view_listing_since().is_some() && t0.elapsed() < Duration::from_secs(20) {
            let t = Instant::now();
            b.view_poll(&ctx, &mut actions);
            assert!(t.elapsed() < Duration::from_millis(200), "a frame waited for the drive");
            sysdirs::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(viewed_names(&b), vec!["a.png", "b.png"]);
        let active = b.active.and_then(|a| b.rows.iter().find(|z| z.image == a)).map(|z| z.name.clone());
        assert_eq!(active.as_deref(), Some("b.png"), "the file opened is active");
        let _ = sysdirs::vfs::remove_dir_all(&root);
    }

    /// More than 5000 photos: the first 5000 are shown and the block "OFFENER ORDNER" says so; a subfolder that is
    /// small shows everything and no note.
    #[test]
    fn limit_shown_in_the_open_folder_block() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let root = sysdirs::temp_dir().join(format!("graineo-view-limit-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&root);
        let seed = root.join("klein/seed.png");
        png(&seed);
        sysdirs::vfs::create_dir_all(root.join("viele")).unwrap();
        for i in 0..view_folder::MAX_FILES + 2 {
            let p = root.join("viele").join(format!("f{i:05}.png"));
            if sysdirs::vfs::hard_link(&seed, &p).is_err() {
                sysdirs::vfs::copy(&seed, &p).unwrap();
            }
        }
        library::settings::set(SUBFOLDERS_KEY, serde_json::json!(true));
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut b = LibraryView::new(&ctx);
        b.browse_folder(&root, None);
        assert_eq!(b.visible.len(), view_folder::MAX_FILES);
        let note = b.viewed_listing.as_ref().and_then(Listing::limit_note).expect("limit note");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 700.0));
        let frame = |b: &mut LibraryView, t: f64| {
            crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(screen), time: Some(t), ..Default::default() }, |root| {
                egui::Panel::left("l").exact_size(260.0).show(root, |ui| b.view_section(ui));
                egui::CentralPanel::default().show(root, |_| {});
            })
        };
        let all = texts(&frame(&mut b, 0.0));
        assert_eq!(all.iter().filter(|t| **t == note).count(), 1, "the block says it once: {all:?}");
        assert!(all.iter().any(|t| t.contains("+ ") && !t.contains(crate::tr("+ Aufnehmen"))), "the root count says there are more: {all:?}");
        b.view_select("klein");
        assert_eq!(b.visible.len(), 1);
        let all = texts(&frame(&mut b, 1.0));
        assert!(!all.iter().any(|t| *t == note), "{all:?}");
        b.view_select("viele");
        let all = texts(&frame(&mut b, 2.0));
        assert_eq!(all.iter().filter(|t| **t == note).count(), 1, "per folder clicked: {all:?}");
        let _ = sysdirs::vfs::remove_dir_all(&root);
    }

    /// The quick collection cannot hold photos of a viewed folder (no library entry): B, the badge and a drop say
    /// why and change nothing; no undo step, nothing written. Before, B marked the photo, the write failed
    /// ("FOREIGN KEY constraint failed") and the mark vanished again.
    #[test]
    fn quick_collection_refused_while_viewing() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some(), "UI tests need their own data folder");
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let root = sysdirs::temp_dir().join(format!("graineo-view-quick-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&root);
        png(&root.join("a.png"));
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        b.browse_folder(&root, None);
        let id = b.active.unwrap();
        assert!(!b.quick_possible(id));
        let undo_before = b.manage.undo.len();
        let sent_before = b.loader.quick_sent;
        assert_eq!(b.quick_toggle(&[id]).as_deref(), Some(crate::tr(super::super::QUICK_REFUSED)));
        assert_eq!(b.drop_on_quick(vec![id]), crate::tr(super::super::QUICK_REFUSED));
        assert!(!b.in_quick(id));
        assert_eq!((b.manage.undo.len(), b.loader.quick_sent), (undo_before, sent_before), "no undo step, nothing sent to the writer");
        let _ = sysdirs::vfs::remove_dir_all(&root);
    }

    /// Finding for the report (not changed here): collections and keywords refuse photos of a viewed folder only
    /// in the database (foreign key), the app shows that error text.
    #[test]
    fn library_only_functions_fail_in_the_database_for_viewed_photos() {
        let db = library::db::Db::open(&library::db_path()).unwrap();
        let c = library::manage::create_collection(&db, library::manage::COLLECTION, &format!("probe-{}", sysdirs::process::id()), None, None).unwrap();
        let viewed = view_id();
        assert!(library::manage::add_to_collection(&db, c, &[viewed]).is_err());
        let kw = match library::keywords::resolve(&db, &format!("probe{}", sysdirs::process::id()), true).unwrap() {
            library::keywords::Resolved::Existing(k) | library::keywords::Resolved::Created(k) => k,
            _ => unreachable!(),
        };
        assert!(library::keywords::change(&db, &[viewed], &[kw], &[]).is_err());
        // the other library-only commands, as they ran before the guard (`view_folder_guard`): nothing to act on
        // (capture time, remove from library: no change, yet reported as done), or a database error (virtual copy,
        // stack, move/rename)
        let other = view_id();
        let time = library::time_correction::relocate(&db, &[viewed], 3600, false).map(|r| r.changed);
        let removed = library::manage::remove_photos(&db, &[viewed]).map(|s| s.is_empty());
        let copy = library::sync::create_copy(&db, viewed, None);
        let stack = library::series::create(&db, &[viewed, other], viewed).map(|_| ());
        let moved = library::relocate::plan_files(&db, &[viewed], &sysdirs::temp_dir(), Some("x")).map(|o| o.steps.len());
        eprintln!("viewed photo against the library: time {time:?}, remove {removed:?}, copy {copy:?}, stack {stack:?}, move {moved:?}");
        assert_eq!(time, Ok(0));
        assert_eq!(removed, Ok(true));
        assert!(copy.is_err());
    }

    #[test]
    fn refresh_texts() {
        assert_eq!(refresh_text(0, 0, false), None);
        assert!(refresh_text(0, 0, true).is_some());
        assert!(refresh_text(2, 0, false).unwrap().contains("2"));
        assert!(refresh_text(0, 1, false).unwrap().contains("entfernt"));
    }

    /// The block's second row in its states: new photos (filter and "+ Aufnehmen"), a selection ("+ n aufnehmen"),
    /// everything in the library (only the count).
    #[test]
    fn summary_row_states() {
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(264.0, 200.0));
        let row_in = |new: usize, on: bool, picked: usize, library: bool| -> String {
            let out = crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    summary_row(ui, "4", new, on, picked, library);
                });
            });
            texts(&out).join(" | ")
        };
        let row = |new: usize, on: bool, picked: usize| row_in(new, on, picked, true);
        // without a library (browser): the count only – no "neu", no way into a library
        let all = row_in(4, false, 2, false);
        assert!(all.contains(&crate::trf!("{n} Fotos", n = "4")) && !all.contains(&crate::trf!("{n} neu", n = 4)) && !all.contains(&crate::trf!("+ {n} aufnehmen", n = 2)) && !all.contains(crate::tr("alle in der Bibliothek")), "{all}");
        let all = row(4, false, 0);
        assert!(all.contains(&crate::trf!("{n} neu", n = 4)) && all.contains(crate::tr("+ Aufnehmen")), "{all}");
        let all = row(4, false, 3);
        assert!(all.contains(&crate::trf!("+ {n} aufnehmen", n = 3)), "{all}");
        let all = row(0, false, 0);
        assert!(all.contains(crate::tr("alle in der Bibliothek")), "{all}");
        assert!(!all.contains(crate::tr("+ Aufnehmen")) && !all.contains(&crate::trf!("{n} neu", n = 0)), "no filter, no button: {all}");
        // the filter on although nothing is new any more: it stays visible, so it can be switched off
        let all = row(0, true, 0);
        assert!(all.contains(&crate::trf!("{n} neu", n = 0)), "{all}");
    }
}
