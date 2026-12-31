//! One import for all file types: the import session (source read, cells, choice, mode, target, template values;
//! [`session`]) with the scan, the start of an order and its result. The session is drawn by the import window
//! ([`window`], `import_window/`: source list, grid, mode and summaries, footer with the one gold button) and by the
//! import tray ([`tray`]); both are views of the same session.
//!
//! Every mode ("Hinzufügen", copy, move) becomes an order of the import service ([`status`],
//! `library::import_service`); after the start the window closes, the tray, the activity tray and the title bar show
//! the progress and the result. Journals of 1.8 (format 1) are still offered once at the start ([`resume`]).
//!
//! Photos dragged onto the window also open this dialog (the photo's folder as source, the dragged photos checked, the
//! others in the folder not). Submodule of `library_ui` (accesses its fields).

use super::*;
use crate::dialog::{self, Answer, Buttons};
use library::card_import::{self as ci, Candidate, CollectionTarget, Mode, Options};
use library::import_select::{self as sel, Status};

#[path = "import_apply.rs"]
mod apply;
#[path = "import_camera_install.rs"]
mod camera_install;
#[path = "import_camera.rs"]
pub(crate) mod camera;
#[path = "import_grid.rs"]
mod grid;
#[path = "import_resume.rs"]
mod resume;
#[path = "import_session.rs"]
mod session;
/// The one import session of the library view (tray and window), see `import_session.rs`.
pub(super) type ImportSession = session::Session<Import>;
#[path = "import_runs_ui.rs"]
mod runs;
pub(crate) use runs::RunsCache;
#[path = "import_side.rs"]
mod side;
#[path = "import_status.rs"]
mod status;
#[path = "import_targets.rs"]
mod targets;
#[path = "import_template_ui.rs"]
mod template_ui;
pub(crate) use status::ImportStatus;
#[path = "import_thumbs.rs"]
mod thumbs;
#[path = "import_start_hook.rs"]
mod start_hook;
#[path = "import_watch.rs"]
mod watch;
pub(crate) use watch::ImportWatch;
#[path = "import_tree_ui.rs"]
mod tree_ui;
#[path = "import_window/mod.rs"]
mod window;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Nothing,
    Existing(i64),
    New,
}

/// One cell of the grid: a photo (RAW+JPEG = one cell, the RAW first).
pub(super) struct Cell {
    members: Vec<usize>,
    /// selected in the grid (keys, clicks, rubber band); not the same as `on`
    sel: bool,
    /// path of the first file: names the cell across a `rebuild` (focus, large view, checks)
    key: PathBuf,
    on: bool,
    day: usize,
    /// against the library (RAW+JPEG: the RAW decides), see `library::import_select`
    status: Status,
}

/// Photos of one capture day.
pub(super) struct Day {
    tag: String,
    cells: Vec<usize>,
}

#[derive(Default)]
struct Scan {
    /// right after listing: all photos, capture dates follow
    early: Option<Vec<Candidate>>,
    /// Capture dates read (read, total)
    state_key: (usize, usize),
    finished: Option<Vec<Candidate>>,
    /// the source could not be read (a camera that refused its list)
    error: Option<String>,
    /// a camera: number of files in its list when it was read (a list that changed afterwards is read again)
    camera_files: Option<usize>,
}

/// The result shown in the window after the run.
#[derive(Clone)]
struct Finished {
    /// photos the run brought in (the progress view's "Fertig · 1 204 Fotos")
    photos: usize,
    verdict: dialog::Verdict,
    summary: String,
    rows: Vec<String>,
    details: Vec<String>,
    /// a card the photos came from (button "Karte auswerfen")
    card: Option<PathBuf>,
    ejected: Option<Result<(), String>>,
    /// in place: new photos whose content is in the library at another place already, with those (for "Zeigen")
    twins: Vec<i64>,
    twins_new: usize,
}

pub(super) struct Import {
    source: Option<PathBuf>,
    cards: Vec<PathBuf>,
    /// drives that appeared and are still being read (names)
    reading: Vec<String>,
    /// the card that was the source and has been taken out (taken again when it comes back)
    card_gone: Option<PathBuf>,
    scan: Arc<Mutex<Scan>>,
    scanning: bool,
    cand: Vec<Candidate>,
    cells: Vec<Cell>,
    days: Vec<Day>,
    /// file types switched off and "RAW+JPEG: RAW only" (setting `importRawOnly`): filtered files are not shown,
    /// not chosen and not imported
    filter: sel::Filter,
    show_existing: bool,
    show_identical: bool,
    mode: Mode,
    target: Option<PathBuf>,
    /// the remembered main folder (setting `importDest`) is not reachable right now (drive not connected): it is
    /// taken as soon as it is back, until then the dialog says so instead of choosing another place by itself
    target_missing: Option<PathBuf>,
    by_date: bool,
    /// folder pattern of `by_date` (setting `importFolderPattern`; empty = default)
    folder_pattern: String,
    /// file names of the copies
    names: crate::name_pattern_ui::Names,
    backup: Option<PathBuf>,
    collection: Choice,
    new_collection: String,
    /// put the new collection into the "Imports" set
    under_imports: bool,
    /// the name of the new collection has already been prefilled once (after that it belongs to the user)
    name_prefilled: bool,
    keywords: String,
    /// develop preset applied after the import ("" = none), also for JPEG/HEIC?
    preset: String,
    preset_jpeg: bool,
    stars: u8,
    label: u8,
    copyright: String,
    creator: String,
    /// metadata template (its id, "" = none); creator and copyright typed here go before its values
    metadata: String,
    /// which source wins where a photo has metadata in its file and in an XMP file (not remembered between windows)
    meta_source: library::meta_source::MetaSource,
    notify: bool,
    /// "Hinzufügen": folders and whether they are added
    folders: Vec<(PathBuf, usize, bool)>,
    folders_on: HashMap<PathBuf, bool>,
    /// "Hinzufügen": the folder whose photos are shown below the list (view only; the first folder by default)
    folder_focus: Option<PathBuf>,
    /// the source lies inside a root folder of the library (otherwise "Hinzufügen" makes it a new one)
    source_in_library: bool,
    /// the order of the import service this window started (its progress and result; every mode)
    order: Option<String>,
    finished: Option<Finished>,
    /// dragged photos: only these are checked after reading
    preselection: Option<HashSet<PathBuf>>,
    /// choose the mode by itself after reading the source (as long as the user has not chosen anything)
    mode_automatic: bool,
    thumbs: thumbs::Thumbs,
    /// focus and anchor of the keyboard and ⇧ ranges (cell indices), see [`crate::grid_selection`]
    cursor: crate::grid_selection::Cursor,
    /// grid structure kept while nothing it depends on changes (`grid::layout`)
    layout: Option<Arc<grid::Layout>>,
    /// bumped by every `rebuild` (the layout depends on the cells)
    grid_version: u64,
    /// rubber band in progress
    band: Option<grid::Band>,
    /// the focus moved by key or menu: scroll it into view once
    follow_focus: bool,
    /// ⌘A / ⌘D / ⇧⌘A from the menu (true = all): the grid takes it under the same rule as its keys
    menu_select: Option<bool>,
    /// cell under the pointer (space bar opens it large)
    hovered: Option<usize>,
    /// large view of this cell
    big: Option<usize>,
    cell_w: f32,
    /// free space at the target: (target, bytes), read in the background
    free: Arc<Mutex<Option<(PathBuf, Option<u64>)>>>,
    /// cameras connected by USB without a drive (found only while the window exists)
    cameras: camera::Cameras,
    /// why the source could not be read
    source_error: Option<String>,
    /// a camera: number of files in the list the candidates were read from
    camera_files: Option<usize>,
    /// a camera: the number its state reports now and since when (the list is followed once that rests)
    camera_watch: Option<(usize, sysdirs::clock::Instant)>,
    /// a camera: the list is being read again after it changed (the result arrives here)
    camera_more: Option<camera::More>,
    /// a camera: when the grid last took in the files announced so far (`camera::live`)
    camera_live: Option<sysdirs::clock::Instant>,
    /// a camera: photos that came into the grid live and were not checked against the library yet (unchecked until
    /// they are, then checked like any new photo)
    camera_pending: HashSet<PathBuf>,
    /// the result view was asked for ("Details"): the full window with the result instead of the small view
    result_open: bool,
    /// kind of source chosen in the switch at the top (follows the source once one is read)
    kind: SourceKind,
    /// a folder as the source: its folder tree, read lazily in the background (cards and cameras are read whole)
    tree: Option<library::import_tree::Tree>,
    lister: Option<library::import_tree::Lister>,
    /// the tree's version the photos were last taken from
    tree_version: u64,
    /// folders to check once the tree reaches them (photos dragged from several folders, a viewed folder's selection)
    want_on: HashSet<PathBuf>,
    /// "Hinzufügen" from a folder: "Später neue Fotos in diesen Ordnern hinzufügen" (off: the folders are fenced, only the
    /// photos chosen now). On by default, off for the catch-all folders ([`take_new_by_default`])
    pub(super) take_new: bool,
    /// test aid: folders already checked by `GRAINEO_IMPORT_TREE`
    collection_test_done: HashSet<String>,
    /// camera names for the folder pattern (setting `importCameraNames`; read when the window opens and after a
    /// source brought new cameras)
    camera_names: library::camera_names::Table,
    /// compact target overview (sums, hints, folders per camera)
    targets: targets::Targets,
    /// import templates (menu "Vorlage")
    templates: template_ui::State,
    /// the placeholder editor of the subfolders, open as a sheet over the right column
    subfolder_editor: Option<crate::token_editor::TokenEditor>,
    /// the camera names, open as a sheet over the right column
    cameras_sheet: bool,
    /// an import was started from this session: the source is read again once no order
    /// runs (its photos are no longer new)
    quick_ran: bool,
}

impl session::WindowState for Import {
    fn window_closed(&mut self) {
        // an order the window started belongs to the import service; reading the source again shows what is new now
        if self.order.take().is_some() {
            self.quick_ran = true;
        }
        self.finished = None;
        self.result_open = false;
        self.big = None;
        self.hovered = None;
        self.cursor = Default::default();
        self.band = None;
    }

    fn window_busy(&self) -> bool {
        self.order.is_some() && self.finished.is_none()
    }
}

/// Default of "Später neue Fotos in diesen Ordnern hinzufügen" for a source folder: off for the catch-all folders
/// (Downloads, Desktop, Documents, home, [`sysdirs::catch_all_dirs`]) where files land from everywhere, else on.
pub(super) fn take_new_by_default(q: &Path) -> bool {
    take_new_default_in(q, &sysdirs::catch_all_dirs())
}

fn take_new_default_in(q: &Path, catch_all: &[PathBuf]) -> bool {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches(['/', '\\']).to_lowercase();
    !catch_all.iter().any(|c| norm(c) == norm(q))
}

/// Does the source allow the mode? A camera is only copied, a card never only added. A mode that does not fit (kept
/// from the source before) stays visible and blocks the start ([`MODE_NOT_ALLOWED`]): the mode never changes silently.
fn mode_allowed(mode: Mode, kind: SourceKind, camera: bool) -> bool {
    if camera {
        mode == Mode::CopyFiles
    } else {
        kind != SourceKind::Card || mode != Mode::InPlace
    }
}

/// Why the start is blocked while the mode does not fit the source.
const MODE_NOT_ALLOWED: &str = "Wähle einen passenden Modus für diese Quelle";

fn read_mode() -> Mode {
    Mode::from_key(library::settings::value("importMode").as_str().unwrap_or("copy"))
}

/// Kind of source (the catalogs have windows of their own and are no source of this import).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SourceKind {
    /// memory card or camera
    Card,
    Folder,
}

/// Mode a source starts with (as long as the user has not chosen one in this window): a card or camera is copied
/// (from a camera only copying is possible; for a card the operation chosen last time, copy or move); a folder on a
/// disk is added where it is – an archive must not be doubled by accident.
pub(super) fn default_mode(kind: SourceKind, remembered_for_cards: Mode) -> Mode {
    match kind {
        SourceKind::Card if remembered_for_cards == Mode::InPlace => Mode::CopyFiles,
        SourceKind::Card => remembered_for_cards,
        SourceKind::Folder => Mode::InPlace,
    }
}

/// Why the import button is disabled, in plain words (shown next to it); `None`: it can start.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn block_reason(source: bool, scanning: bool, photos: usize, mode: Mode, target: bool, target_unreachable: bool, chosen: usize, folders: usize, collection_name_missing: bool) -> Option<&'static str> {
    block_reason_ex(source, scanning, photos, mode, target, target_unreachable, chosen, folders, collection_name_missing, None)
}

/// Like [`block_reason`]; `existing`: only photos already in the library are chosen (`Some(nothing_to_apply)`): the
/// button then hands them the collection and details, which needs no target, but something to apply.
#[allow(clippy::too_many_arguments)]
pub(super) fn block_reason_ex(source: bool, scanning: bool, photos: usize, mode: Mode, target: bool, target_unreachable: bool, chosen: usize, folders: usize, collection_name_missing: bool, existing: Option<bool>) -> Option<&'static str> {
    if let Some(nothing) = existing.filter(|_| source && !scanning && photos > 0) {
        if collection_name_missing {
            return Some("Gib der neuen Sammlung einen Namen");
        }
        if nothing {
            return Some("Alle gewählten Fotos sind schon da – wähle eine Sammlung, Stichwörter oder eine Bewertung");
        }
        return None;
    }
    if !source {
        return Some("Wähle zuerst eine Quelle: Karte, Kamera oder Ordner");
    }
    if scanning {
        return Some("Liest die Fotos …");
    }
    if photos == 0 {
        return Some("In dieser Quelle sind keine Fotos");
    }
    if mode == Mode::InPlace {
        if folders == 0 {
            return Some("Wähle mindestens einen Ordner");
        }
    } else {
        if !target {
            return Some("Wähle zuerst einen Zielordner");
        }
        if target_unreachable {
            return Some("Der Zielordner ist gerade nicht erreichbar");
        }
        if chosen == 0 {
            return Some("Wähle mindestens ein Foto");
        }
    }
    if collection_name_missing {
        return Some("Gib der neuen Sammlung einen Namen");
    }
    None
}

pub(super) fn is_card(p: &Path) -> bool {
    library::card_watch::is_on_card(p)
}

/// Card or camera, otherwise a folder.
pub(super) fn source_kind(p: &Path) -> SourceKind {
    if is_card(p) || library::import_source::is_camera(p) {
        SourceKind::Card
    } else {
        SourceKind::Folder
    }
}

/// Recently used source folders (setting `importRecent`, newest first, at most 5; cards are not remembered).
fn recent_sources() -> Vec<PathBuf> {
    library::settings::value("importRecent").as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(PathBuf::from)).collect()).unwrap_or_default()
}

fn remember_source(p: &Path) {
    if is_card(p) || library::import_source::is_camera(p) {
        return;
    }
    let mut v = recent_sources();
    v.retain(|x| x != p);
    v.insert(0, p.to_path_buf());
    v.truncate(5);
    library::settings::set("importRecent", serde_json::json!(v.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>()));
}

/// Where the source dialog opens: the last source folder; not reachable (drive not connected, folder gone) -> its
/// nearest parent that is; none at all (or nothing remembered) -> `None`, the system's default.
pub(super) fn source_dialog_start(last: Option<&Path>, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut p = last?;
    loop {
        // a bare root (the system root, a drive letter) says nothing about the last import
        p.parent()?;
        if exists(p) {
            return Some(p.to_path_buf());
        }
        p = p.parent()?;
    }
}

impl Import {
    /// Is this member of a cell part of the import (file type filter, "RAW+JPEG: RAW only")?
    fn member_on(&self, cell: &Cell, i: usize) -> bool {
        self.filter.includes(&self.cand, &cell.members, i)
    }

    fn cell_duplicate(&self, c: &Cell) -> bool {
        c.status == Status::There
    }
    fn cell_probable(&self, c: &Cell) -> bool {
        c.status == Status::Probable
    }
    fn cell_identical(&self, c: &Cell) -> bool {
        c.status == Status::Identical
    }

    /// Is the cell shown with the current filters?
    fn cell_visible(&self, ci: usize) -> bool {
        let c = &self.cells[ci];
        self.filter.shows(&self.cand, &c.members) && (self.show_existing || !self.cell_duplicate(c)) && (self.show_identical || !self.cell_identical(c))
    }

    /// Can the cell be checked (a file left that passes the filters and is not in the library yet)?
    fn selectable(&self, ci: usize) -> bool {
        !self.filter.files(&self.cand, &self.cells[ci].members).is_empty()
    }

    /// Cells that are imported: shown, checked, selectable.
    fn chosen(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.cells.len()).filter(|&ci| self.cells[ci].on && self.selectable(ci) && self.cell_visible(ci))
    }

    /// Files of the chosen cells (without the files filtered out, without those already in the library).
    fn chosen_files(&self) -> Vec<Candidate> {
        self.chosen().flat_map(|ci| self.filter.files(&self.cand, &self.cells[ci].members)).map(|i| self.cand[i].clone()).collect()
    }

    /// What the import takes: photos, files per type, bytes (the footer and the button count this).
    fn chosen_tally(&self) -> sel::Tally {
        sel::tally(&self.cand, self.chosen().map(|ci| self.cells[ci].members.as_slice()), &self.filter)
    }

    /// Group the candidates into cells and days; `keep`: checks of the cells shown so far (by the path of their first file).
    fn rebuild(&mut self, keep: Option<HashMap<PathBuf, bool>>) {
        let preselection = self.preselection.clone();
        // focus, anchor and the large view stay with their photos (by the path of the first file of the cell)
        let path_of = |imp: &Import, ci: Option<usize>| ci.and_then(|ci| imp.cells.get(ci)).map(|c| c.key.clone());
        let (focus, anchor, big) = (path_of(self, self.cursor.focus), path_of(self, self.cursor.anchor), path_of(self, self.big));
        let selected: HashSet<PathBuf> = self.cells.iter().filter(|c| c.sel).map(|c| c.key.clone()).collect();
        // photos: RAW+JPEG of one shot = one cell, the RAW first
        let mut cells: Vec<Cell> = sel::group(&self.cand).into_iter().map(|members| Cell { status: sel::status(&self.cand, &members), key: self.cand[members[0]].path.clone(), members, on: false, sel: false, day: 0 }).collect();
        // days, oldest first; within a day by path
        let mut by_day: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (ci, c) in cells.iter().enumerate() {
            by_day.entry(self.cand[c.members[0]].tag.clone()).or_default().push(ci);
        }
        let days: Vec<Day> = by_day.into_iter().map(|(tag, cells)| Day { tag, cells }).collect();
        for (d, day) in days.iter().enumerate() {
            for &ci in &day.cells {
                cells[ci].day = d;
            }
        }
        self.cells = cells;
        self.days = days;
        for ci in 0..self.cells.len() {
            let c = &self.cells[ci];
            let first = self.cand[c.members[0]].path.clone();
            let fresh = sel::preselected(c.status);
            // photos chosen beforehand: in their folders only these; a folder without one (checked later) takes all
            let pre = preselection.as_ref().is_none_or(|v| {
                let dir = self.cand[c.members[0]].path.parent();
                c.members.iter().any(|&i| v.contains(&self.cand[i].path)) || !v.iter().any(|x| x.parent() == dir)
            });
            // a cell that turned out to be already there (or uncertain) loses its check; a new one keeps the user's choice
            let on = match keep.as_ref().and_then(|k| k.get(&first)) {
                Some(&was) => was && fresh,
                None => fresh && pre,
            };
            self.cells[ci].on = on;
        }
        // folders for "Hinzufügen" (the ones whose photos are all in the library start unchecked; with photos chosen
        // beforehand, only the folders holding one of them)
        self.folders = ci::folders_of(&self.cand);
        let with_pick: HashSet<PathBuf> = self.cells.iter().filter(|c| c.on).filter_map(|c| self.cand[c.members[0]].path.parent().map(Path::to_path_buf)).collect();
        for (p, _, all_there) in &self.folders {
            let on = if preselection.is_some() { with_pick.contains(p) } else { !*all_there };
            self.folders_on.entry(p.clone()).or_insert(on);
        }
        if !self.folder_focus.as_ref().is_some_and(|f| self.folders.iter().any(|(p, _, _)| p == f)) {
            let first_pick = self.folders.iter().find(|(p, _, _)| preselection.is_some() && with_pick.contains(p));
            self.folder_focus = first_pick.or(self.folders.first()).map(|(p, _, _)| p.clone());
        }
        self.grid_version += 1;
        if !selected.is_empty() {
            for c in &mut self.cells {
                c.sel = selected.contains(&c.key);
            }
        }
        let find = |imp: &Import, p: &Option<PathBuf>| p.as_ref().and_then(|p| imp.cells.iter().position(|c| &c.key == p));
        self.cursor = crate::grid_selection::Cursor::at(find(self, &focus), find(self, &anchor));
        self.big = find(self, &big);
        let order = self.visible_order();
        self.cursor.retarget(&order);
    }

    /// Positions of the visible cells in display order (day by day).
    fn visible_order(&self) -> Vec<usize> {
        self.days.iter().flat_map(|d| d.cells.iter().copied()).filter(|&ci| self.cell_visible(ci)).collect()
    }

    /// Check or uncheck a folder of the source; its photos follow in the grid (copy and move take the checked photos,
    /// so a folder left out stays out whichever way the import goes).
    pub(super) fn set_folder(&mut self, p: &Path, on: bool) {
        self.folders_on.insert(p.to_path_buf(), on);
        for ci in 0..self.cells.len() {
            let c = &self.cells[ci];
            if self.cand[c.members[0]].path.parent() == Some(p) {
                self.cells[ci].on = on && sel::preselected(c.status);
            }
        }
    }

    /// Folders "Hinzufügen" takes: checked, and with at least one checked photo where it has photos to choose (a
    /// folder whose photos were all unchecked one by one is left out like an unchecked folder).
    fn folders_chosen(&self) -> Vec<PathBuf> {
        self.folders
            .iter()
            .filter(|(p, _, _)| self.folders_on.get(p).copied().unwrap_or(false))
            .filter(|(p, _, _)| {
                let mut cells = (0..self.cells.len()).filter(|&ci| self.cand[self.cells[ci].members[0]].path.parent() == Some(p.as_path()) && self.selectable(ci)).peekable();
                cells.peek().is_none() || cells.any(|ci| self.cells[ci].on)
            })
            .map(|(p, _, _)| p.clone())
            .collect()
    }

    /// "Hinzufügen" with photos unchecked in a chosen folder: the files of the checked photos of the chosen folders
    /// (RAW+JPEG with both files), so only they become library entries (`Options::files`); `None`: every chosen folder
    /// as a whole.
    fn in_place_files(&self) -> Option<Vec<PathBuf>> {
        let folders: HashSet<PathBuf> = self.folders_chosen().into_iter().collect();
        let in_chosen = |ci: usize| self.cand[self.cells[ci].members[0]].path.parent().is_some_and(|p| folders.contains(p));
        let partial = (0..self.cells.len()).any(|ci| in_chosen(ci) && self.selectable(ci) && !self.cells[ci].on);
        partial.then(|| (0..self.cells.len()).filter(|&ci| in_chosen(ci) && self.selectable(ci) && self.cells[ci].on).flat_map(|ci| self.cells[ci].members.iter().map(|&i| self.cand[i].path.clone())).collect())
    }

    /// Photos or folders chosen beforehand (a drop, a viewed folder's selection) that do not lie directly in the source
    /// folder: the source folder itself starts unchecked, so its own photos do not come along unasked.
    pub(super) fn fence_root(&mut self) {
        if let Some(t) = self.tree.as_mut() {
            if t.nodes.first().is_some_and(|r| !self.want_on.contains(&r.path)) {
                t.set_alone(0, false);
            }
        }
    }

    /// Only photos already in the library are chosen: how many (the button then "In Sammlung übernehmen" /
    /// "Angaben übernehmen" hands them the collection, keywords, rating and label). `None`: something new is chosen,
    /// or nothing at all.
    pub(super) fn only_existing(&self) -> Option<usize> {
        if self.cand.is_empty() || self.scanning {
            return None;
        }
        let there = |ci: usize| self.cells[ci].status == Status::There;
        let n = if self.mode == Mode::InPlace {
            let folders: HashSet<PathBuf> = self.folders_chosen().into_iter().collect();
            if folders.is_empty() {
                return None;
            }
            let cells: Vec<usize> = (0..self.cells.len()).filter(|&ci| self.cand[self.cells[ci].members[0]].path.parent().is_some_and(|p| folders.contains(p))).collect();
            if cells.iter().any(|&ci| !there(ci)) {
                return None;
            }
            cells.len()
        } else {
            if self.chosen().next().is_some() {
                return None;
            }
            let pre = &self.preselection;
            (0..self.cells.len()).filter(|&ci| there(ci) && self.cells[ci].members.iter().any(|&i| pre.as_ref().is_none_or(|v| v.contains(&self.cand[i].path)))).count()
        };
        (n > 0).then_some(n)
    }

    /// Something to hand photos already in the library: a collection, keywords, a rating or a label.
    fn has_details(&self) -> bool {
        self.collection != Choice::Nothing || !self.keywords.trim().is_empty() || self.stars > 0 || self.label > 0 || self.metadata_template().is_some_and(|t| !t.values.is_empty())
    }

    /// The chosen metadata template as it is now.
    fn metadata_template(&self) -> Option<library::metadata_template::Template> {
        super::metadata_copy_ui::metadata_templates::by_id(&self.metadata)
    }

    /// Another template was chosen: what it carries comes from it, no longer from the window's own fields.
    fn metadata_template_chosen(&mut self) {
        use library::meta_fields::FieldId;
        let Some(v) = self.metadata_template().map(|t| t.values) else { return };
        for (id, own) in [(FieldId::Creator, &mut self.creator), (FieldId::Copyright, &mut self.copyright)] {
            if v.texts.contains_key(&id) {
                own.clear();
            }
        }
        if v.stars.is_some() {
            self.stars = 0;
        }
        if v.label.is_some() {
            self.label = 0;
        }
    }

    /// Photos "Hinzufügen" takes when it takes only some ([`Self::in_place_files`]): checked cells of chosen folders.
    fn in_place_photos(&self) -> Option<usize> {
        self.in_place_files()?;
        let folders: HashSet<PathBuf> = self.folders_chosen().into_iter().collect();
        Some((0..self.cells.len()).filter(|&ci| self.cells[ci].on && self.selectable(ci) && self.cand[self.cells[ci].members[0]].path.parent().is_some_and(|p| folders.contains(p))).count())
    }

    /// A photo's check clicked while "Hinzufügen" is chosen (the folder's preview): in a checked folder the photo
    /// alone; in an unchecked one the folder is checked with only this photo.
    pub(super) fn toggle_in_place(&mut self, ci: usize) {
        if !self.selectable(ci) {
            return;
        }
        let Some(folder) = self.cand[self.cells[ci].members[0]].path.parent().map(Path::to_path_buf) else { return };
        if !self.folders_on.get(&folder).copied().unwrap_or(false) {
            self.folders_on.insert(folder.clone(), true);
            for c in 0..self.cells.len() {
                if self.cand[self.cells[c].members[0]].path.parent() == Some(folder.as_path()) {
                    self.cells[c].on = false;
                }
            }
            self.cells[ci].on = true;
            return;
        }
        self.cells[ci].on = !self.cells[ci].on;
    }
}

impl LibraryView {
    /// Open the import window (memory card if one is inserted, otherwise empty); an open window stays as it is.
    pub fn open_import(&mut self, ctx: &egui::Context) {
        if self.import.window_open() {
            return;
        }
        // the tray's session (its source is not read again); a window of its own only without one
        if !self.import.show_window() {
            self.import_open_with(ctx, None, None);
        }
    }

    /// Is the import window shown? (An order of the import service runs without it: the app stays usable.)
    pub fn import_open(&self) -> bool {
        self.import.window_open()
    }

    /// The import that works now as the ring of the import symbol shows it: (photos copied, photos, share 0…1, `None` =
    /// no count yet).
    pub(crate) fn import_progress_ring(&self) -> Option<(usize, usize, Option<f32>)> {
        let o = self.import_status.current().filter(|o| matches!(o.status, library::import_service::Status::Running | library::import_service::Status::Waiting(_) | library::import_service::Status::Halted(_)))?;
        let share = (o.mode != Mode::InPlace).then(|| if o.bytes_total > 0 { o.bytes as f32 / o.bytes_total as f32 } else { o.copied as f32 / o.photos.max(1) as f32 });
        Some((o.copied, o.photos, share))
    }

    /// The ring of the import symbol was clicked: the window with the progress view of the running import.
    pub(crate) fn import_show_progress(&mut self, ctx: &egui::Context) {
        let Some(id) = self.import_status.current().map(|o| o.id.clone()) else { return };
        // a window that is open already goes first: its own order or its source is never replaced
        if self.import.window_open() {
            return;
        }
        self.open_import(ctx);
        if let Some(imp) = self.import.window_mut() {
            if imp.order.is_none() && imp.finished.is_none() {
                imp.order = Some(id);
            }
        }
    }

    /// ⌘A / ⌘D / ⇧⌘A from the menu while the import window is open: check or uncheck every photo it shows.
    pub(crate) fn import_select(&mut self, all: bool) {
        if let Some(imp) = self.import.window_mut() {
            if imp.big.is_none() && imp.order.is_none() {
                imp.menu_select = Some(all);
            }
        }
    }

    /// The Lightroom or Capture One catalog window is open (modal: rating and arrow keys belong to it).
    pub fn catalog_window_open(&self) -> bool {
        self.lr_window || self.foreign_catalog.is_some()
    }

    /// The metadata template chosen in its window ("Für den Import wählen").
    pub(super) fn import_choose_metadata(&mut self, id: &str) {
        if let Some(imp) = self.import.window_mut().filter(|imp| imp.metadata != id) {
            imp.metadata = id.to_string();
            imp.metadata_template_chosen();
        }
    }

    /// A new import session shown in the window (it replaces the current one, see [`ImportSession::open`]).
    fn import_open_with(&mut self, ctx: &egui::Context, source: Option<PathBuf>, preselection: Option<HashSet<PathBuf>>) {
        if let Some(imp) = self.import_new(ctx, source, preselection) {
            self.import.open(imp);
        }
    }

    /// Build a new import session (source read when given); `None` while importing is refused.
    fn import_new(&mut self, ctx: &egui::Context, source: Option<PathBuf>, preselection: Option<HashSet<PathBuf>>) -> Option<Import> {
        // viewing a backup: importing is refused (the button is disabled, the band says how to go back); a build
        // without the catalogue has nothing to import into
        if !library::db::CATALOG || library::backup_view::active().is_some() {
            return None;
        }
        // the remembered main folder (also on the NAS or an external drive); only without one the largest root folder
        let remembered = library::settings::value("importDest").as_str().filter(|p| !p.is_empty()).map(PathBuf::from);
        let target_missing = remembered.clone().filter(|p| !crate::path_check::folder_exists(p));
        let target = match &remembered {
            Some(p) => target_missing.is_none().then(|| p.clone()),
            None => self.root_rows.iter().filter(|(s, _)| crate::path_check::folder_exists(Path::new(&s.path))).max_by_key(|(_, k)| self.nodes[*k].count).map(|(s, _)| PathBuf::from(&s.path)),
        };
        // cards come from the card service (a drive that is still being mounted must not hold up the window); with no
        // other source the first card is taken as soon as it is there
        let mode_test = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_IMPORT_MODE").ok()).map(|m| Mode::from_key(&m));
        // staged thumbnails of an earlier window are no longer needed (a running import keeps its window)
        thumbs::clear_staging();
        let s = |k: &str| library::settings::value(k);
        let mut imp = Import {
            source: None,
            cards: Vec::new(),
            reading: Vec::new(),
            card_gone: None,
            scan: Arc::default(),
            scanning: false,
            cand: Vec::new(),
            cells: Vec::new(),
            days: Vec::new(),
            filter: sel::Filter { raw_only: s("importRawOnly").as_bool().unwrap_or(true), ..Default::default() },
            show_existing: false,
            show_identical: false,
            mode: mode_test.unwrap_or_else(read_mode),
            target,
            target_missing,
            by_date: s("importByDate").as_bool().unwrap_or(true),
            folder_pattern: s("importFolderPattern").as_str().unwrap_or("").to_string(),
            names: crate::name_pattern_ui::Names::new(s("importNamePattern").as_str().unwrap_or(""), s("importNameStart").as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(1)),
            backup: None,
            collection: Choice::Nothing,
            new_collection: String::new(),
            under_imports: s("importUnderFolder").as_bool().unwrap_or(true),
            name_prefilled: false,
            keywords: String::new(),
            preset: s("importPreset").as_str().unwrap_or("").to_string(),
            preset_jpeg: s("importPresetJpeg").as_bool().unwrap_or(false),
            stars: 0,
            label: 0,
            copyright: s("importCopyright").as_str().unwrap_or("").to_string(),
            creator: s("importCreator").as_str().unwrap_or("").to_string(),
            metadata: s("importMetadataTemplate").as_str().unwrap_or("").to_string(),
            meta_source: library::meta_source::MetaSource::default(),
            notify: crate::system_notice::enabled(),
            folders: Vec::new(),
            folders_on: HashMap::new(),
            folder_focus: None,
            source_in_library: false,
            order: None,
            finished: None,
            preselection,
            mode_automatic: mode_test.is_none(),
            thumbs: thumbs::Thumbs::new(ctx),
            cursor: Default::default(),
            layout: None,
            grid_version: 0,
            band: None,
            follow_focus: false,
            menu_select: None,
            hovered: None,
            big: None,
            cell_w: s("importCellSize").as_f64().map(|v| v as f32).unwrap_or(128.0).clamp(96.0, 220.0),
            free: Arc::default(),
            cameras: camera::Cameras::new(ctx),
            source_error: None,
            camera_files: None,
            camera_watch: None,
            camera_more: None,
            camera_live: None,
            camera_pending: HashSet::new(),
            result_open: false,
            kind: SourceKind::Card,
            tree: None,
            lister: None,
            tree_version: 0,
            want_on: HashSet::new(),
            collection_test_done: HashSet::new(),
            take_new: true,
            camera_names: library::camera_names::load(),
            targets: targets::Targets::default(),
            templates: template_ui::State::new(Default::default()),
            subfolder_editor: None,
            cameras_sheet: false,
            quick_ran: false,
        };
        // "Standard" is the window as it opens: the mode follows the source
        imp.templates = template_ui::State::new(library::import_template::Values { mode: None, ..template_ui::values_of(&imp) });
        if let Some(q) = source {
            self.import_start_scan(&mut imp, q, ctx);
        }
        Some(imp)
    }

    fn import_start_scan(&mut self, imp: &mut Import, q: PathBuf, ctx: &egui::Context) {
        crate::import_bench::scan_started();
        let previous_mode = imp.source.as_ref().map(|_| imp.mode);
        imp.kind = source_kind(&q);
        imp.take_new = take_new_by_default(&q);
        imp.source = Some(q.clone());
        imp.scanning = true;
        imp.cand.clear();
        imp.cells.clear();
        imp.days.clear();
        imp.folders.clear();
        imp.folders_on.clear();
        imp.folder_focus = None;
        imp.cursor = Default::default();
        imp.band = None;
        imp.big = None;
        imp.source_error = None;
        imp.card_gone = None;
        imp.camera_files = None;
        imp.camera_watch = None;
        imp.camera_more = None;
        imp.camera_live = None;
        imp.camera_pending.clear();
        imp.source_in_library = self.db.as_ref().and_then(|db| db.root_to_path(&q)).is_some();
        // the template used for this source last time fills the fields
        template_ui::on_source(imp, &q);
        if let Some(mode) = previous_mode {
            imp.mode = mode;
            imp.mode_automatic = false;
        }
        let scan = Arc::new(Mutex::new(Scan::default()));
        imp.scan = scan.clone();
        let ctx = ctx.clone();
        imp.tree = None;
        imp.lister = None;
        imp.tree_version = 0;
        if library::import_source::is_camera(&q) {
            camera_scan(imp, &q, scan, ctx);
            return;
        }
        if imp.kind == SourceKind::Folder {
            // a folder: only the folder itself at first, the tree is read lazily (never the whole subtree at once)
            let c2 = ctx.clone();
            imp.lister = Some(library::import_tree::Lister::start(std::sync::Arc::new(move || c2.request_repaint()), std::sync::Arc::new(|| Db::standard().ok())));
            imp.tree = Some(library::import_tree::Tree::new(&q));
            imp.want_on = imp.preselection.iter().flatten().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
            if imp.preselection.is_some() {
                imp.fence_root();
            }
            return;
        }
        sysdirs::thread::Builder::new()
            .name("import-scan".into())
            .spawn(move || {
                let (s1, c1, s2, c2) = (scan.clone(), ctx.clone(), scan.clone(), ctx.clone());
                let early = move |v: Vec<Candidate>| {
                    s1.lock().unwrap().early = Some(v);
                    c1.request_repaint();
                };
                // test aid (only with GRAINEO_DATA_DIR): GRAINEO_IMPORT_SCAN_DELAY_MS slows reading per file (screenshots of the check)
                let delay = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_IMPORT_SCAN_DELAY_MS").ok()).and_then(|v| v.parse::<u64>().ok());
                let progress = move |i: usize, n: usize| {
                    s2.lock().unwrap().state_key = (i, n);
                    c2.request_repaint();
                    if let Some(ms) = delay {
                        sysdirs::thread::sleep(std::time::Duration::from_millis(ms));
                    }
                };
                let _job = library::conn::as_job();
                let k = Db::standard().map(|db| ci::scan_with(&db, &q, &early, &progress)).unwrap_or_default();
                scan.lock().unwrap().finished = Some(k);
                ctx.request_repaint();
            })
            .ok();
    }

    /// The import window for photos of a viewed folder ("Auswahl zur Bibliothek hinzufügen …"): the folder is the
    /// source, exactly these photos are checked, and "Hinzufügen" takes only them. An import running in the background
    /// keeps its window (shown instead).
    pub(super) fn import_selection(&mut self, ctx: &egui::Context, folder: PathBuf, photos: HashSet<PathBuf>) {
        if self.import_window_busy() {
            return;
        }
        self.import_open_with(ctx, Some(folder), Some(photos));
    }

    /// The window shows the progress of its order (it is not replaced by another source).
    fn import_window_busy(&self) -> bool {
        self.import.window_busy()
    }

    /// The import window with this folder as the source ("Not in the library" → "Import …" of a row).
    pub(super) fn import_folder(&mut self, ctx: &egui::Context, folder: PathBuf) {
        self.import_open_with(ctx, Some(folder), None);
    }

    /// Test hook: preset the source and read it.
    pub fn test_import_source(&mut self, ctx: &egui::Context, q: PathBuf) {
        self.import_open_with(ctx, Some(q), None);
    }

    /// Photos or folders dragged onto the window: already in the catalog → show them there, otherwise open the import.
    /// Returns: was any of it recognised as a photo (otherwise the drop belongs to someone else, e.g. film profiles)?
    pub fn import_store(&mut self, ctx: &egui::Context, paths: &[PathBuf]) -> bool {
        let is_photo = |p: &Path| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('.') && library::format_from_extension(n).is_some());
        let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_file() && is_photo(p)).cloned().collect();
        let folder: Vec<PathBuf> = paths
            .iter()
            .filter(|p| p.is_dir() && dir_has_photo(p, &is_photo, 4, &mut 4000))
            .cloned()
            .collect();
        if files.is_empty() && folder.is_empty() {
            return false;
        }
        if let (Some(db), true) = (&self.db, folder.is_empty()) {
            let images: Vec<i64> = files.iter().filter_map(|p| db.image_to_path(p)).collect();
            if images.len() == files.len() {
                // everything already in the catalog: jump to the first dragged photo
                self.show_folder(images[0]);
                self.set_active(images[0]);
                return true;
            }
        }
        // the window of a running order stays
        if self.import_window_busy() {
            return true;
        }
        let (source, pre, want) = drop_source(&folder, &files);
        self.import_open_with(ctx, source, pre);
        // dropped folders are checked with all their photos (beside photos dropped with them)
        if let Some(imp) = self.import.window_mut() {
            if !want.is_empty() {
                imp.want_on.extend(want);
                imp.fence_root();
            }
        }
        true
    }

    /// Take over the results of reading the source.
    fn import_take_scan(&mut self, imp: &mut Import) {
        if imp.tree.is_some() {
            import_take_tree(imp);
            return;
        }
        if !imp.scanning {
            return;
        }
        let (early, finished) = {
            let mut g = imp.scan.lock().unwrap();
            (g.early.take(), g.finished.take())
        };
        // final (with capture dates and checksums): checks of the list already shown stay, whatever turns out to be
        // already present (or uncertain) loses its check
        {
            let mut g = imp.scan.lock().unwrap();
            if let Some(e) = g.error.take() {
                imp.source_error = Some(e);
            }
            if let Some(n) = g.camera_files.take() {
                imp.camera_files = Some(n);
            }
        }
        if let (Some(k), false) = (&finished, imp.cand.is_empty()) {
            // only the checks of photos that were new in the first look count as the user's choice (one provisionally
            // "already there" by name and size starts checked if it turns out to be new)
            let keep: HashMap<PathBuf, bool> = imp.cells.iter().filter(|c| sel::preselected(c.status) && !imp.camera_pending.contains(&c.key)).map(|c| (imp.cand[c.members[0]].path.clone(), c.on)).collect();
            imp.camera_pending.clear();
            imp.cand = k.clone();
            imp.rebuild(Some(keep));
            imp.scanning = false;
            imp.preselection = None;
            learn_cameras(imp);
            return;
        }
        let k = if imp.cand.is_empty() { finished.clone().or(early) } else { None };
        let Some(k) = k else { return };
        imp.scanning = finished.is_none();
        imp.cand = k;
        imp.rebuild(None);
        if imp.mode_automatic {
            if let Some(q) = imp.source.clone() {
                imp.mode = default_mode(source_kind(&q), read_mode());
            }
        }
        if !imp.scanning {
            imp.preselection = None;
            learn_cameras(imp);
        }
    }

    /// Cards inserted or taken out while the window is open: the list follows the watcher. A card that appears while no
    /// source is chosen (or the card that was taken out comes back) is read right away; the card being read or shown
    /// that goes away empties the selection (nothing of it can be imported any more) and says so. A running import
    /// is not touched (it waits for its drive by itself).
    fn import_cards(&mut self, imp: &mut Import, ctx: &egui::Context) {
        self.import_watch.frame(ctx, self.import_status.busy());
        let v = self.import_watch.volumes();
        imp.reading = v.reading;
        if v.cards == imp.cards {
            return;
        }
        let gone: Vec<PathBuf> = imp.cards.iter().filter(|c| !v.cards.contains(c)).cloned().collect();
        let came: Vec<PathBuf> = v.cards.iter().filter(|c| !imp.cards.contains(c)).cloned().collect();
        engine::log(&format!("import: cards {:?} → {:?}", imp.cards, v.cards));
        imp.cards = v.cards;
        if imp.order.is_some() || imp.finished.is_some() {
            return;
        }
        if let Some(root) = imp.source.as_ref().and_then(|q| gone.iter().find(|r| q.starts_with(r))).cloned() {
            let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            imp.scan = Arc::default();
            imp.scanning = false;
            imp.source = None;
            imp.cand.clear();
            imp.cells.clear();
            imp.days.clear();
            imp.folders.clear();
            imp.folders_on.clear();
            imp.folder_focus = None;
            imp.cursor = Default::default();
            imp.band = None;
            imp.big = None;
            imp.hovered = None;
            imp.preselection = None;
            imp.source_error = Some(crate::trf!("Die Karte „{n}“ wurde entfernt.", n = name));
            imp.card_gone = Some(root);
        }
        let back = came.iter().find(|c| imp.card_gone.as_ref() == Some(*c)).cloned();
        if let Some(c) = back.or_else(|| came.first().cloned().filter(|_| imp.source.is_none())) {
            self.import_start_scan(imp, c, ctx);
        }
    }

    /// The window ("Fotos importieren"), every frame; also receives the result of the run.
    pub(super) fn import_dialog(&mut self, ctx: &egui::Context) {
        self.import_start_hook(ctx);
        if crate::import_bench::frame(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let Some(mut imp) = self.import.take_window() else {
            self.import_resume(ctx);
            return;
        };
        imp.thumbs.poll(ctx);
        if crate::import_bench::active() {
            crate::import_bench::listed(imp.cand.len(), !imp.scanning);
        }
        self.import_take_scan(&mut imp);
        self.import_cards(&mut imp, ctx);
        targets::refresh(&mut imp, ctx);
        // a camera: the list follows what it announces (never read again from scratch)
        camera::follow(&mut imp, ctx);
        // Results of the system dialogs
        if let Some(d) = crate::file_dialog::fetch_one("imp-quelle") {
            remember_source(&d);
            self.import_start_scan(&mut imp, d, ctx);
        }
        if let Some(d) = crate::file_dialog::fetch_one("imp-ziel") {
            imp.target = Some(d);
            imp.target_missing = None;
        }
        if let Some(d) = crate::file_dialog::fetch_one("imp-sicherung") {
            imp.backup = Some(d);
        }
        // remembered main folder back (drive connected): take it
        if let Some(p) = imp.target_missing.clone() {
            if crate::path_check::folder_exists(&p) {
                if imp.target.is_none() {
                    imp.target = Some(p);
                }
                imp.target_missing = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs(2));
            }
        }
        let copies = imp.mode != Mode::InPlace;
        // chosen target not reachable (drive disconnected in the meantime)
        let target_gone = copies && imp.target.as_ref().is_some_and(|p| !crate::path_check::folder_exists(p));
        if target_gone {
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
        let running = imp.order.is_some() && imp.finished.is_none();
        let done = imp.finished.is_some();
        // the order of this window in the import service (progress), and whether a new one would wait behind another
        let order_view = imp.order.as_ref().and_then(|id| self.import_status.view(id).cloned());
        let queue_behind = !running && !done && self.import_status.busy();
        let in_place = imp.mode == Mode::InPlace;
        let chosen = imp.chosen().count();
        let folders = imp.folders_chosen().len();
        let existing = imp.only_existing();
        let reason = if imp.source.is_some() && !mode_allowed(imp.mode, imp.kind, camera::is_camera(imp.source.as_deref())) {
            Some(MODE_NOT_ALLOWED)
        } else {
            block_reason_ex(imp.source.is_some(), imp.scanning || camera::unsettled(&imp), imp.cand.len(), imp.mode, imp.target.is_some(), target_gone, chosen, folders, imp.collection == Choice::New && imp.new_collection.trim().is_empty(), existing.map(|_| !imp.has_details()))
                .or((!imp.metadata.is_empty() && imp.metadata_template().is_none()).then_some("Die gewählte Metadaten-Vorlage fehlt"))
        };
        let can = !running && !done && reason.is_none();
        let photos = |n: usize| dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"));
        // the button names what happens
        let some_photos = if in_place { imp.in_place_photos() } else { None };
        let button = match imp.mode {
            // only photos already in the library: they get the collection and details
            _ if existing.is_some() && imp.collection != Choice::Nothing => crate::tr("In Sammlung übernehmen").to_string(),
            _ if existing.is_some() => crate::tr("Angaben übernehmen").to_string(),
            Mode::InPlace => match some_photos {
                Some(n) => crate::trf!("{a} hinzufügen", a = photos(n)),
                None => crate::trf!("{a} hinzufügen", a = dialog::count(folders, crate::tr("Ordner"), crate::tr("Ordner"))),
            },
            _ if queue_behind => crate::trf!("{a} einreihen", a = photos(chosen)),
            Mode::CopyFiles => crate::trf!("{a} kopieren", a = photos(chosen)),
            Mode::MoveFiles => crate::trf!("{a} verschieben", a = photos(chosen)),
        };
        let collections: Vec<(i64, String)> = self.collections.iter().filter(|s| s.kind == 0 && Some(s.id) != self.quick_id).map(|s| (s.id, s.name.clone())).collect();
        let frame = window::Frame { running, done, order_view: order_view.as_ref(), queue_behind, reason, button, collections: &collections, target_gone };
        let window::Out { answer, mut pick, eject, show_twins } = window::show(ctx, &mut imp, &frame);
        if pick.lightroom {
            // the Lightroom catalog has its own window (reads only, checks first)
            self.lr_window = true;
            self.import_window_closed(imp, ctx);
            return;
        }
        if pick.capture_one {
            self.foreign_catalog_open();
            self.import_window_closed(imp, ctx);
            return;
        }
        if let Some(card) = pick.eject_card.take() {
            match eject_card(&card) {
                Ok(()) => engine::log(&format!("import: card {} ejected", card.display())),
                Err(e) => imp.source_error = Some(e),
            }
        }
        if pick.source {
            // opens where the last import came from (or its nearest folder still reachable), deep trees without clicking
            let start = source_dialog_start(recent_sources().first().map(PathBuf::as_path), &crate::path_check::folder_exists);
            crate::file_dialog::folder(ctx, "imp-quelle", move |d| {
                let d = d.set_title(crate::tr("Quelle für den Import"));
                match start {
                    Some(s) => d.set_directory(s),
                    None => d,
                }
            });
        }
        if pick.target {
            let cur = imp.target.clone();
            crate::file_dialog::target_folder(ctx, "imp-ziel", move |d| {
                let d = d.set_title(crate::tr("Zielordner für den Import"));
                match cur {
                    Some(c) => d.set_directory(c),
                    None => d,
                }
            });
        }
        if pick.backup {
            crate::file_dialog::target_folder(ctx, "imp-sicherung", |d| d.set_title(crate::tr("Ordner für die zweite Kopie")));
        }
        if let Some(k) = pick.card {
            remember_source(&k);
            self.import_start_scan(&mut imp, k, ctx);
        }
        // "Neu einlesen": new session, then the list again
        if let Some(id) = pick.camera_reload.take() {
            imp.cameras.reload(&id);
            self.import_start_scan(&mut imp, library::import_source::camera_path(&id, ""), ctx);
        }
        // a camera chosen, or the only camera that appeared while nothing else is there
        if let Some(id) = pick.camera.take().or_else(|| camera::only_camera(&imp)) {
            self.import_start_scan(&mut imp, library::import_source::camera_path(&id, ""), ctx);
        }
        if show_twins {
            if let Some(f) = &imp.finished {
                let twins = f.twins.clone();
                self.show_twins(twins);
            }
        }
        if eject {
            if let Some(f) = &mut imp.finished {
                f.ejected = f.card.as_deref().map(eject_card);
            }
        }
        self.import_test_hooks(ctx, &mut imp);
        // Test hook (only with GRAINEO_DATA_DIR): GRAINEO_IMPORT_YES=<s> confirms, GRAINEO_IMPORT_BG=<s> continues in the background
        let answer = match engine::env::var("GRAINEO_IMPORT_YES").ok().and_then(|v| v.parse::<f64>().ok()) {
            Some(t) if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && answer == Answer::Open && can => {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
                if ctx.input(|i| i.time) > t {
                    Answer::Primary
                } else {
                    answer
                }
            }
            _ => answer,
        };
        let answer = match engine::env::var("GRAINEO_IMPORT_BG").ok().and_then(|v| v.parse::<f64>().ok()) {
            Some(t) if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && answer == Answer::Open && running && ctx.input(|i| i.time) > t => Answer::Primary,
            _ => answer,
        };
        // GRAINEO_IMPORT_SHOW=<s>: after the result "Zuletzt importiert zeigen" (screenshots of the grid after an import)
        let answer = match engine::env::var("GRAINEO_IMPORT_SHOW").ok().and_then(|v| v.parse::<f64>().ok()) {
            Some(t) if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && answer == Answer::Open && done && ctx.input(|i| i.time) > t => Answer::Primary,
            _ => answer,
        };
        // GRAINEO_IMPORT_CLOSE=<s>: after the result "Schließen" (screenshots of the viewed folder after adding a selection)
        let answer = match engine::env::var("GRAINEO_IMPORT_CLOSE").ok().and_then(|v| v.parse::<f64>().ok()) {
            Some(t) if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && answer == Answer::Open && done && ctx.input(|i| i.time) > t => Answer::Cancel,
            _ => answer,
        };
        match answer {
            // the service's order: cancelling asks first (what is copied stays)
            Answer::Cancel if running => {
                if let Some(id) = imp.order.clone() {
                    self.import_ask_cancel(&id);
                }
                self.import.put(imp);
            }
            // closed (also after the result): the window and its thumbnails go away, the session stays (tray)
            Answer::Cancel => self.import_window_closed(imp, ctx),
            // the service's order goes on without the window: it closes completely (thumbnails freed); the first time,
            // graineo asks whether it may send a system notice at the end
            Answer::Primary if running => {
                crate::system_notice::ask_if(ctx, imp.notify);
                self.import_window_closed(imp, ctx);
            }
            Answer::Primary if done => {
                self.set_source(Source::Recent);
                self.import_window_closed(imp, ctx);
            }
            Answer::Primary if can => {
                self.import_start(&mut imp);
                // the order belongs to the import service now; the window turns into the small progress view
                // (`import_window/progress.rs`), "Im Hintergrund" closes it and the run goes on; an order that could not
                // be queued keeps the window with its error as the result
                if imp.order.is_some() {
                    crate::system_notice::ask_if(ctx, imp.notify);
                }
                self.import.put(imp);
            }
            _ => self.import.put(imp),
        }
    }

    /// The window was closed after its frame: the session goes back without the window's run and thumbnails.
    fn import_window_closed(&mut self, mut imp: Import, ctx: &egui::Context) {
        imp.thumbs = thumbs::Thumbs::new(ctx);
        self.import.put_closed(imp);
    }

    /// Hand the chosen photos to the import service as an order.
    fn import_start(&mut self, imp: &mut Import) {
        let existing_only = imp.only_existing().is_some();
        let mut candidates: Vec<Candidate> = if imp.mode == Mode::InPlace {
            imp.cand.clone()
        } else {
            imp.chosen_files()
        };
        if imp.collection == Choice::New && imp.new_collection.trim().is_empty() {
            imp.new_collection = crate::trf!("Import {a}", a = ci::today());
        }
        // copy and move: the photos of the source already in the library (the ones dragged in, else all) are not
        // copied again, but they get the collection, keywords, rating and label like the others
        if imp.mode != Mode::InPlace {
            let pre = imp.preselection.clone();
            // a set, not a search through the list: tens of thousands of photos would freeze the window here
            let mut taken: HashSet<PathBuf> = candidates.iter().map(|x| x.path.clone()).collect();
            for c in imp.cells.iter().filter(|c| c.status == Status::There) {
                for &i in &c.members {
                    let k = &imp.cand[i];
                    if k.duplicate && pre.as_ref().is_none_or(|v| v.contains(&k.path)) && taken.insert(k.path.clone()) {
                        candidates.push(k.clone());
                    }
                }
            }
        }
        let keywords: Vec<String> = imp.keywords.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        let opt = Options {
            mode: imp.mode,
            source: imp.source.clone(),
            target: imp.target.clone(),
            by_date: imp.by_date,
            folder_pattern: imp.folder_pattern.trim().to_string(),
            name_pattern: imp.names.stored(),
            name_start: imp.names.start,
            cameras: imp.camera_names.clone(),
            backup: imp.backup.clone(),
            collection: match imp.collection {
                Choice::Nothing => CollectionTarget::Nothing,
                Choice::Existing(id) => CollectionTarget::Existing(id),
                Choice::New => CollectionTarget::New(imp.new_collection.trim().to_string()),
            },
            parent_name: (imp.collection == Choice::New && imp.under_imports).then(|| "Importe".to_string()),
            keywords,
            folders: (imp.mode == Mode::InPlace).then(|| imp.folders_chosen()),
            // "Hinzufügen" with photos unchecked: only the checked ones (copy and move get the chosen files already)
            files: if imp.mode == Mode::InPlace { imp.in_place_files() } else { None },
            stars: imp.stars,
            label: imp.label,
            copyright: imp.copyright.trim().to_string(),
            creator: imp.creator.trim().to_string(),
            fence: imp.mode == Mode::InPlace && imp.kind == SourceKind::Folder && !imp.take_new,
            overwrite_existing: existing_only,
            metadata: imp.metadata_template(),
            meta_source: imp.meta_source,
        };
        let set = library::settings::set;
        let camera = camera::is_camera(imp.source.as_deref());
        // remembered only for cards (copy or move); from a camera only copying is possible, a folder starts with
        // "Hinzufügen" every time
        if !camera && imp.kind == SourceKind::Card {
            set("importMode", serde_json::json!(imp.mode.key()));
        }
        if let Some(z) = &imp.target {
            set("importDest", serde_json::json!(z.to_string_lossy()));
        }
        set("importByDate", serde_json::json!(imp.by_date));
        set("importFolderPattern", serde_json::json!(imp.folder_pattern.trim()));
        set("importNamePattern", serde_json::json!(imp.names.stored()));
        set("importNameStart", serde_json::json!(imp.names.start));
        set("importUnderFolder", serde_json::json!(imp.under_imports));
        set("importPreset", serde_json::json!(imp.preset));
        set("importPresetJpeg", serde_json::json!(imp.preset_jpeg));
        set("importCopyright", serde_json::json!(imp.copyright.trim()));
        set("importCreator", serde_json::json!(imp.creator.trim()));
        set("importMetadataTemplate", serde_json::json!(imp.metadata));
        set("importNotify", serde_json::json!(imp.notify));
        set("importCellSize", serde_json::json!(imp.cell_w));
        let files = ci::photos(&candidates.iter().filter(|k| !k.duplicate).cloned().collect::<Vec<_>>()).len();
        // every mode is an order of the import service (it owns the run, the journal and the result; the window may
        // close at once)
        let mut extra = serde_json::json!({"mode": imp.mode.key(), "details": imp.has_details(), "notify": imp.notify});
        // for the result's details: where the copies went, and how many photos had no capture date (file date used)
        if imp.mode != Mode::InPlace {
            extra["target"] = serde_json::json!(imp.target.as_ref().map(|p| p.to_string_lossy()));
            extra["no_date"] = serde_json::json!(ci::photos(&candidates.iter().filter(|k| !k.duplicate).cloned().collect::<Vec<_>>()).iter().filter(|g| g[0].capture.is_none()).count());
        }
        template_ui::remember(imp);
        if apply::chosen(&imp.preset).is_some() {
            extra["preset"] = serde_json::json!(imp.preset);
            extra["preset_jpeg"] = serde_json::json!(imp.preset_jpeg);
        }
        // a camera: the service reaches it through the list of active sources
        if let Some(src) = imp.source.as_deref().and_then(library::import_source::parts).and_then(|(id, _)| if camera { imp.cameras.open(&id) } else { None }) {
            library::import_source::register(src);
        }
        crate::import_bench::run_started(files);
        imp.big = None;
        match self.import_enqueue(library::import_service::Order { options: opt, candidates, extra }) {
            Ok(id) => imp.order = Some(id),
            Err(e) => imp.finished = Some(finished_view(imp.mode, imp.source.as_deref(), &ci::Outcome { catalog_error: Some(e), ..Default::default() }, None, &serde_json::Value::Null)),
        }
    }

    /// Previews of the photos just imported, right away and before the rest of the background: the thumbnail the import
    /// window already read (staged JPEG of the small level), otherwise from the file on the card while it is still there
    /// (same bytes, checked by the copy; reading the card is faster than the NAS), afterwards from the copy. First the
    /// small ones, then the offline copies of the photos on other drives (the development for RAWs).
    fn import_previews(&mut self, targets: &[PathBuf], sources: &[PathBuf], kept: &HashMap<PathBuf, PathBuf>, big: bool) {
        let Some(e) = &self.generator else { return };
        if targets.is_empty() {
            return;
        }
        let by_path: HashMap<String, usize> = self.rows.iter().enumerate().map(|(i, z)| (library::nfc(&self.path_of(z).to_string_lossy()), i)).collect();
        let (small, large) = (preview::small(), preview::large());
        let (mut smalls, mut larges) = (Vec::new(), Vec::new());
        let mut staged_n = 0;
        // the thumbnail of the window: kept for the order when it was queued, else still in the staging folder
        let staged_of = |source: &Path| kept.get(source).filter(|p| p.is_file()).cloned().or_else(|| thumbs::staged(source));
        // RAW+JPEG: the window read only the JPEG half; the same photo serves the RAW's small preview too
        let mut staged_pair: HashMap<(PathBuf, String), PathBuf> = HashMap::new();
        for source in sources {
            if let Some(p) = staged_of(source) {
                staged_pair.insert(ci::pair_key(source), p);
            }
        }
        for (target, source) in targets.iter().zip(sources) {
            let Some(&i) = by_path.get(&library::nfc(&target.to_string_lossy())) else { continue };
            let mut job = self.task(&self.rows[i], small);
            // the file on the card while it is there (moving: the copy once the original is in the Trash)
            if source.is_file() {
                job.path = source.clone();
            }
            if preview::offline_enabled() && large > small && !library::platform::on_cache_volume(target) {
                larges.push(Job { level: large, ..job.clone() });
            }
            // the thumbnail of the window: already upright, a JPEG of exactly this level
            if let Some(p) = staged_of(source).or_else(|| staged_pair.get(&ci::pair_key(source)).cloned()) {
                job.path = p;
                job.format = "JPG".into();
                job.orientation = None;
                self.stand_in_previews.insert(job.file);
                staged_n += 1;
            }
            smalls.push(job);
        }
        engine::log(&format!("import: {} small previews ({staged_n} from the import window) and {} offline copies queued{}", smalls.len(), larges.len(), if big { ", large ones in the background" } else { "" }));
        if big {
            // a big import: 60 000 developments must not stand before every other preview
            e.soon(smalls);
            e.background(larges);
        } else {
            smalls.extend(larges);
            e.soon(smalls);
        }
    }

    /// Test hooks for screenshots (only with GRAINEO_DATA_DIR): GRAINEO_IMPORT_VIEW=large opens the large view of the
    /// first photo, `inplace` switches to "Hinzufügen" (`inplace:<n>`: with the photos of the n-th folder); `…;off=<n>,…`
    /// unchecks folders like a click on their check.
    fn import_test_hooks(&mut self, ctx: &egui::Context, imp: &mut Import) {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() || imp.scanning || imp.cand.is_empty() {
            return;
        }
        // GRAINEO_IMPORT_WINDOW="editor=1;cameras=1;mode=inplace|copy|move;source=newer|photo|sidecar;cards=<pt>": the placeholder editor or the camera
        // names as a sheet over the card column, the mode, the card column scrolled by <pt> (once)
        if let Ok(v) = engine::env::var("GRAINEO_IMPORT_WINDOW") {
            let id = egui::Id::unique("import-test-window");
            if ctx.data(|d| d.get_temp::<bool>(id)).is_none() {
                ctx.data_mut(|d| d.insert_temp(id, true));
                for part in v.split(';') {
                    match part.split_once('=') {
                        Some(("cards", y)) => {
                            if let Ok(y) = y.parse::<f32>() {
                                ctx.data_mut(|d| d.insert_temp(egui::Id::unique(window::CARDS_SCROLL_ID), y));
                            }
                        }
                        Some(("open", g)) => window::test_open(ctx, Some(g), None),
                        Some(("more", m)) => window::test_open(ctx, None, Some(m)),
                        Some(("source", k)) => imp.meta_source = library::meta_source::MetaSource::from_key(k).unwrap_or_default(),
                        Some(("editor", "1")) => window::open_subfolders(imp),
                        Some(("names", p)) => imp.names = crate::name_pattern_ui::Names::new(p, imp.names.start),
                        Some(("start", n)) => imp.names.start = n.parse().unwrap_or(1),
                        Some(("nameeditor", "1")) => imp.names.open_editor("import-names"),
                        Some(("cameras", "1")) => imp.cameras_sheet = true,
                        Some(("mode", m)) => {
                            imp.mode = Mode::from_key(m);
                            imp.mode_automatic = false;
                        }
                        _ => {}
                    }
                }
            }
        }
        // GRAINEO_IMPORT_APPLY="collection=<name>;keywords=a,b;stars=<n>;label=<n>;backup=<folder>": "apply on import"
        // and the second copy preset once (window tests of every way in)
        if let Ok(v) = engine::env::var("GRAINEO_IMPORT_APPLY") {
            let id = egui::Id::new("import-test-apply");
            if ctx.data(|d| d.get_temp::<bool>(id)).is_none() {
                ctx.data_mut(|d| d.insert_temp(id, true));
                for part in v.split(';') {
                    match part.split_once('=') {
                        Some(("collection", n)) => {
                            imp.collection = Choice::New;
                            imp.new_collection = n.to_string();
                        }
                        Some(("keywords", k)) => imp.keywords = k.to_string(),
                        Some(("stars", n)) => imp.stars = n.parse().unwrap_or(0),
                        Some(("label", n)) => imp.label = n.parse().unwrap_or(0),
                        Some(("backup", p)) => imp.backup = Some(PathBuf::from(p)),
                        _ => {}
                    }
                }
            }
        }
        let Ok(v) = engine::env::var("GRAINEO_IMPORT_VIEW") else { return };
        let id = egui::Id::unique("import-testansicht");
        if ctx.data(|d| d.get_temp::<bool>(id)).is_some() {
            return;
        }
        ctx.data_mut(|d| d.insert_temp(id, true));
        // `…;off=<n>,<m>`: uncheck these folders (from 1) the way a click on their check does
        let (v, off) = v.split_once(";off=").unwrap_or((v.as_str(), ""));
        for n in off.split(',').filter_map(|n| n.trim().parse::<usize>().ok()) {
            if let Some((p, _, _)) = imp.folders.get(n.saturating_sub(1)).cloned() {
                imp.set_folder(&p, false);
            }
        }
        match v {
            "large" => imp.big = imp.visible_order().first().copied(),
            v if v.starts_with("inplace") => {
                imp.mode = Mode::InPlace;
                imp.mode_automatic = false;
                // `inplace:<n>`: show the photos of the n-th folder (from 1)
                if let Some(n) = v.strip_prefix("inplace:").and_then(|n| n.parse::<usize>().ok()) {
                    if let Some((p, _, _)) = imp.folders.get(n.saturating_sub(1)) {
                        imp.folder_focus = Some(p.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
impl LibraryView {
    /// Window tests: the import window's state once its source is read: (mode, photos checked for "Hinzufügen" when
    /// it takes only some, the button's text). `None` while reading or without a window.
    pub(crate) fn import_test_state(&self) -> Option<(Mode, Option<usize>, Vec<PathBuf>)> {
        let imp = self.import.window()?;
        if imp.scanning || imp.cand.is_empty() {
            return None;
        }
        Some((imp.mode, imp.in_place_photos(), imp.in_place_files().unwrap_or_default()))
    }

    /// Window tests: the import button, as a click on it does.
    pub(crate) fn import_test_start(&mut self, _ctx: &egui::Context) {
        let Some(mut imp) = self.import.take_window() else { return };
        self.import_start(&mut imp);
        self.import.put(imp);
    }

    /// Window tests: a new collection for the import.
    pub(crate) fn import_test_collection(&mut self, name: &str) {
        if let Some(imp) = self.import.window_mut() {
            imp.collection = Choice::New;
            imp.new_collection = name.to_string();
        }
    }

    /// Window tests: the result line.
    pub(crate) fn import_test_summary(&self) -> Option<String> {
        self.import.window()?.finished.as_ref().map(|f| f.summary.clone())
    }

    /// Window tests: the run is through and its result shown.
    pub(crate) fn import_test_done(&self) -> bool {
        self.import.window().is_some_and(|i| i.finished.is_some())
    }

    /// Window tests: close the window ("Schließen").
    pub(crate) fn import_test_close(&mut self) {
        self.import.close_window();
    }

    /// Window tests: what the import window does now (debugging a test).
    pub(crate) fn import_test_debug(&self) -> String {
        match self.import.window() {
            None => "no window".into(),
            Some(i) => format!("source {:?} scanning {} cand {} error {:?} kind {:?}", i.source, i.scanning, i.cand.len(), i.source_error, i.kind as u8),
        }
    }

    /// Window tests: open the import window with a folder as the source.
    pub(crate) fn import_test_open(&mut self, ctx: &egui::Context, source: PathBuf) {
        self.import_open_with(ctx, Some(source), None);
    }

    /// Window tests: the mode and target as chosen in the window (date folders off: the photos go straight there).
    pub(crate) fn import_test_mode(&mut self, mode: Mode, target: Option<PathBuf>) {
        if let Some(imp) = self.import.window_mut() {
            imp.mode = mode;
            imp.mode_automatic = false;
            imp.target = target;
            imp.by_date = false;
        }
    }
}

/// A folder as the source: take what the tree's readers delivered, check the folders wanted, and take the photos of
/// the checked folders into the grid when they changed (checks of photos shown so far stay).
fn import_take_tree(imp: &mut Import) {
    let (Some(tree), Some(lister)) = (imp.tree.as_mut(), imp.lister.as_ref()) else { return };
    lister.pump(tree);
    if !imp.want_on.is_empty() {
        let wanted = imp.want_on.clone();
        for i in 0..tree.nodes.len() {
            let p = tree.nodes[i].path.clone();
            if wanted.contains(&p) && !tree.nodes[i].on {
                tree.set_alone(i, true);
            }
            // a folder on the way to a wanted one opens (its subfolders are read)
            if i > 0 && !tree.nodes[i].open && wanted.iter().any(|w| w != &p && w.starts_with(&p)) {
                tree.nodes[i].open = true;
            }
        }
        lister.pump(tree);
    }
    // test aid (only with GRAINEO_DATA_DIR): GRAINEO_IMPORT_TREE="open;check=<name>;collection=<name>" opens the
    // subfolders of the chosen folder, checks a folder by name as a click on its check does, names a new collection
    if let Some(v) = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_IMPORT_TREE").ok()) {
        for part in v.split(';') {
            match part.split_once('=') {
                None if part == "open" => {
                    for n in tree.nodes.iter_mut().filter(|n| n.depth == 1) {
                        n.open = true;
                    }
                }
                Some(("check", name)) => {
                    if let Some(i) = tree.nodes.iter().position(|n| n.name == name && n.children.is_some() && !n.on && !n.follow) {
                        if !imp.collection_test_done.contains(name) {
                            imp.collection_test_done.insert(name.to_string());
                            tree.toggle(i);
                        }
                    }
                }
                Some(("collection", name)) if imp.collection == Choice::Nothing => {
                    imp.collection = Choice::New;
                    imp.new_collection = name.to_string();
                }
                _ => {}
            }
        }
        lister.pump(tree);
    }
    let busy = tree.busy();
    if tree.version != imp.tree_version {
        imp.tree_version = tree.version;
        let keep: HashMap<PathBuf, bool> = imp.cells.iter().filter(|c| sel::preselected(c.status)).map(|c| (imp.cand[c.members[0]].path.clone(), c.on)).collect();
        imp.cand = tree.chosen_photos();
        imp.rebuild(if keep.is_empty() { None } else { Some(keep) });
        // the tree holds the folder checks: every folder with a photo in the grid is a checked one
        imp.folders_on = imp.folders.iter().map(|(p, _, _)| (p.clone(), true)).collect();
        if imp.mode_automatic {
            imp.mode = default_mode(SourceKind::Folder, read_mode());
        }
        learn_cameras(imp);
    }
    imp.scanning = busy;
}

/// New cameras of the source go into the table of camera names (Settings → Import) with their defaults.
fn learn_cameras(imp: &mut Import) {
    let new: Vec<(&library::camera_names::Body, &str)> = imp.cand.iter().filter_map(|k| k.body.as_ref().filter(|b| b.model.as_ref().is_some_and(|m| imp.camera_names.entry(m).is_none())).map(|b| (b, k.format.as_str()))).collect();
    if !new.is_empty() && library::camera_names::learn_from(new) > 0 {
        imp.camera_names = library::camera_names::load();
    }
}

/// Read a camera as source: wait until it is connected and has listed its files (the source column shows how far it
/// is), then the photos as for a card. Ends by itself when the window closes or another source is chosen.
fn camera_scan(imp: &mut Import, q: &Path, scan: Arc<Mutex<Scan>>, ctx: egui::Context) {
    let Some((id, _)) = library::import_source::parts(q) else { return };
    let Some(src) = imp.cameras.open(&id) else {
        imp.scanning = false;
        imp.source_error = Some(crate::tr("Kamera nicht gefunden").to_string());
        return;
    };
    let weak = Arc::downgrade(&scan);
    drop(scan);
    sysdirs::thread::Builder::new()
        .name("import-kamera".into())
        .spawn(move || {
            library::preview::low_priority_thread();
            loop {
                if weak.strong_count() == 0 {
                    return;
                }
                if src.connected() {
                    break;
                }
                sysdirs::thread::sleep(std::time::Duration::from_millis(300));
            }
            let Some(scan) = weak.upgrade() else { return };
            let (s1, c1, s2, c2) = (scan.clone(), ctx.clone(), scan.clone(), ctx.clone());
            let early = move |v: Vec<Candidate>| {
                s1.lock().unwrap().early = Some(v);
                c1.request_repaint();
            };
            let progress = move |i: usize, n: usize| {
                s2.lock().unwrap().state_key = (i, n);
                c2.request_repaint_after(std::time::Duration::from_millis(100));
            };
            let _job = library::conn::as_job();
            let r = Db::standard().map_err(|e| e.to_string()).and_then(|db| library::import_source::scan_counted(&db, &*src, &early, &progress));
            let mut g = scan.lock().unwrap();
            match r {
                Ok((k, reported)) => {
                    g.camera_files = Some(reported);
                    g.finished = Some(k);
                }
                Err(e) => {
                    g.error = Some(e);
                    g.finished = Some(Vec::new());
                }
            }
            drop(g);
            ctx.request_repaint();
        })
        .ok();
}

/// Column heading in capitals (like the panels of the library).
/// Heading of a part of the import dialog: the small spaced capitals of `lr::subheading` (1.7), without its hairline
/// (the parts are already separated by `lr::section_rule`).
pub(super) fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(2.0);
    let g = lr::caps_spaced(ui.painter(), text, egui::FontId::proportional(lr::SUBHEAD_SIZE), lr::SUBHEAD_LABEL(), 1.5);
    let (r, _) = ui.allocate_exact_size(egui::vec2(g.size().x, 18.0), egui::Sense::hover());
    lr::subheading_paint_ex(ui.painter(), r.expand2(egui::vec2(0.0, 0.0)), text, lr::SUBHEAD_LABEL(), false);
}

/// Seconds still needed (by bytes), once there is a speed to go by.
/// Result in the middle column. Returns: "eject card" clicked, "Zeigen" of the photos already elsewhere clicked.
fn result_view(ui: &mut egui::Ui, f: &Finished) -> (bool, bool) {
    heading(ui, "Import abgeschlossen");
    ui.add_space(6.0);
    let mut eject = false;
    let mut twins = false;
    egui::ScrollArea::vertical().id_salt("import-ergebnis").auto_shrink([false, false]).max_height(ui.available_height() - 40.0).show(ui, |ui| {
        // the notes stay visible, only the errors go into "Details"
        dialog::outcome(ui, f.verdict, &f.summary, &f.details);
        for r in &f.rows {
            dialog::text(ui, r);
        }
        // the same content at another place of the library: taken in all the same, one line with "Zeigen"
        if f.twins_new > 0 {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(crate::trf!("{a} schon an anderer Stelle in der Bibliothek", a = dialog::count(f.twins_new, crate::tr("Foto ist"), crate::tr("Fotos sind")))).color(lr::TEXT()));
                ui.add_space(8.0);
                twins = lr::secondary_button(ui, None, crate::tr("Zeigen")).clicked();
            });
        }
    });
    if let Some(card) = &f.card {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let name = card.ancestors().find(|a| a.parent() == Some(Path::new("/Volumes"))).and_then(|a| a.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if ui.add_enabled(cfg!(target_os = "macos") && f.ejected.is_none(), egui::Button::new(crate::trf!("Karte „{n}“ auswerfen", n = name))).clicked() {
                eject = true;
            }
            match &f.ejected {
                Some(Ok(())) => {
                    ui.label(egui::RichText::new(crate::tr("ausgeworfen")).color(lr::TEXT_DIM()));
                }
                Some(Err(e)) => {
                    ui.label(egui::RichText::new(e).color(lr::TEXT_DIM()));
                }
                None => {}
            }
        });
    }
    (eject, twins)
}

/// Eject the card (volume) the photos came from.
fn eject_card(p: &Path) -> Result<(), String> {
    let volume = p.ancestors().find(|a| a.parent() == Some(Path::new("/Volumes"))).ok_or_else(|| crate::tr("keine Karte").to_string())?;
    #[cfg(target_os = "macos")]
    {
        let out = sysdirs::process::Command::new("/usr/sbin/diskutil").arg("eject").arg(volume).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = volume;
        Err(crate::tr("Auswerfen ist hier nicht möglich").to_string())
    }
}

/// Remaining time, short: "40 s", "3 min", "1 h 10 min".
fn remaining_time(secs: f64) -> String {
    let s = secs.round().max(1.0) as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s.div_ceil(60)),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source dialog opens at the last source folder, else at its nearest reachable parent, else the default.
    #[test]
    fn source_dialog_starts_at_last_reachable_folder() {
        let there = |p: &Path| p.starts_with("/Volumes/NAS/Fotos") && !p.starts_with("/Volumes/NAS/Fotos/2026");
        assert_eq!(source_dialog_start(None, &there), None);
        assert_eq!(source_dialog_start(Some(Path::new("/Volumes/NAS/Fotos/2025/Reise")), &there), Some(PathBuf::from("/Volumes/NAS/Fotos/2025/Reise")));
        assert_eq!(source_dialog_start(Some(Path::new("/Volumes/NAS/Fotos/2026/Herbst/Tag 1")), &there), Some(PathBuf::from("/Volumes/NAS/Fotos")), "gone: nearest parent");
        assert_eq!(source_dialog_start(Some(Path::new("/Volumes/Karte/DCIM")), &there), None, "nothing reachable: system default, no error");
    }

    /// A card is copied (or moved, if chosen last time), a folder is added where it is.
    #[test]
    fn source_mode_must_be_explicitly_compatible() {
        assert!(mode_allowed(Mode::InPlace, SourceKind::Folder, false));
        assert!(!mode_allowed(Mode::InPlace, SourceKind::Card, false));
        assert!(mode_allowed(Mode::MoveFiles, SourceKind::Card, false));
        assert!(!mode_allowed(Mode::MoveFiles, SourceKind::Card, true));
        assert!(mode_allowed(Mode::CopyFiles, SourceKind::Card, true));
    }

    #[test]
    fn default_mode_per_source() {
        assert_eq!(default_mode(SourceKind::Card, Mode::CopyFiles), Mode::CopyFiles);
        assert_eq!(default_mode(SourceKind::Card, Mode::MoveFiles), Mode::MoveFiles);
        assert_eq!(default_mode(SourceKind::Card, Mode::InPlace), Mode::CopyFiles, "a card is never only added");
        let catch_all = [PathBuf::from("/Users/x/Downloads"), PathBuf::from("/Users/x/Desktop"), PathBuf::from("/Users/x")];
        assert!(!take_new_default_in(Path::new("/Users/x/Downloads/"), &catch_all), "Downloads: fenced by default");
        assert!(!take_new_default_in(Path::new("/Users/x"), &catch_all), "home: fenced by default");
        assert!(take_new_default_in(Path::new("/Users/x/Downloads/Urlaub"), &catch_all), "a folder in it is a normal folder");
        assert!(take_new_default_in(Path::new("/Volumes/Fotos/2024"), &catch_all));
        assert_eq!(default_mode(SourceKind::Folder, Mode::CopyFiles), Mode::InPlace, "an archive is not doubled by accident");
        assert_eq!(default_mode(SourceKind::Folder, Mode::MoveFiles), Mode::InPlace);
    }

    /// The import's own notes (German texts of the library crate, shown through `tr_msg`) have an entry in every language.
    #[test]
    fn notes_of_an_import_are_translated() {
        let tables = [include_str!("../locales/en-ui.tsv"), include_str!("../locales/fr-ui.tsv"), include_str!("../locales/es-ui.tsv"), include_str!("../locales/ja-ui.tsv")];
        let sources = [include_str!("../../library/src/import_steps.rs"), include_str!("../../library/src/import_service.rs"), include_str!("../../library/src/card_import.rs")];
        let mut n = 0;
        for text in sources.iter().flat_map(|s| s.split("notes.push(format!(\"").skip(1)) {
            let start = text.split(['{', '"']).next().unwrap();
            for t in &tables {
                assert!(t.lines().any(|l| l.starts_with(start) && l[start.len()..].starts_with('{')), "not translated: {start}");
            }
            n += 1;
        }
        assert!(n >= 8, "{n}");
    }

    /// The disabled import button names the first thing missing.
    #[test]
    fn block_reason_names_what_is_missing() {
        assert_eq!(block_reason(false, false, 0, Mode::CopyFiles, false, false, 0, 0, false), Some("Wähle zuerst eine Quelle: Karte, Kamera oder Ordner"));
        assert_eq!(block_reason(true, true, 0, Mode::CopyFiles, false, false, 0, 0, false), Some("Liest die Fotos …"));
        assert_eq!(block_reason(true, false, 0, Mode::CopyFiles, true, false, 0, 0, false), Some("In dieser Quelle sind keine Fotos"));
        assert_eq!(block_reason(true, false, 7, Mode::CopyFiles, false, false, 7, 0, false), Some("Wähle zuerst einen Zielordner"));
        assert_eq!(block_reason(true, false, 7, Mode::MoveFiles, true, true, 7, 0, false), Some("Der Zielordner ist gerade nicht erreichbar"));
        assert_eq!(block_reason(true, false, 7, Mode::CopyFiles, true, false, 0, 0, false), Some("Wähle mindestens ein Foto"));
        assert_eq!(block_reason(true, false, 7, Mode::CopyFiles, true, false, 7, 0, false), None);
        // adding needs no target, only folders
        assert_eq!(block_reason(true, false, 7, Mode::InPlace, false, false, 0, 2, false), None);
        assert_eq!(block_reason(true, false, 7, Mode::InPlace, false, false, 0, 0, false), Some("Wähle mindestens einen Ordner"));
        assert_eq!(block_reason(true, false, 7, Mode::InPlace, false, false, 0, 1, true), Some("Gib der neuen Sammlung einen Namen"));
        // only photos already in the library: no target needed, but something to hand them
        assert_eq!(block_reason_ex(true, false, 4, Mode::CopyFiles, false, false, 0, 0, false, Some(false)), None);
        assert_eq!(block_reason_ex(true, false, 4, Mode::CopyFiles, false, false, 0, 0, false, Some(true)), Some("Alle gewählten Fotos sind schon da – wähle eine Sammlung, Stichwörter oder eine Bewertung"));
        assert_eq!(block_reason_ex(true, false, 4, Mode::InPlace, false, false, 0, 1, true, Some(false)), Some("Gib der neuen Sammlung einen Namen"));
        // a drop of folders and photos together: nothing of it is lost
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(drop_source(&[p("/D/Reise")], &[]), (Some(p("/D/Reise")), None, vec![]));
        let (q, pre, want) = drop_source(&[p("/D/Reise"), p("/D/tief")], &[p("/D/a.jpg")]);
        assert_eq!((q, want), (Some(p("/D")), vec![p("/D/Reise"), p("/D/tief")]));
        assert_eq!(pre, Some([p("/D/a.jpg")].into_iter().collect()));
        // the result line then names only them
        let mut e = ci::Outcome { collection: Some(("X".into(), 4)), ..Default::default() };
        e.copy_file.duplicate = 4;
        assert_eq!(finished_line(Mode::CopyFiles, &e, 0), "4 Fotos waren schon da · in Sammlung „X“");
        // a failed entry never reads like success: what was copied, and that nothing came in
        let mut e = ci::Outcome { catalog_error: Some("database is locked".into()), ..Default::default() };
        e.copy_file.copied = 52_000;
        assert_eq!(finished_line(Mode::CopyFiles, &e, 8_000), "52\u{202f}000 Fotos kopiert, nicht in die Bibliothek eingetragen · 8\u{202f}000 fehlgeschlagen");
        assert_eq!(finished_line(Mode::InPlace, &ci::Outcome { catalog_error: Some("x".into()), ..Default::default() }, 0), "Nichts in die Bibliothek eingetragen");
    }
}

/// Does the folder hold a photo, directly or in a subfolder (up to `depth` levels, looking at no more than
/// `budget` entries in all, so that dropping a huge tree stays quick)? A folder that only holds subfolders with
/// photos (a drop of "all my series") must open the import like any other folder.
fn dir_has_photo(dir: &Path, is_photo: &dyn Fn(&Path) -> bool, depth: u32, budget: &mut u32) -> bool {
    let Ok(rd) = sysdirs::vfs::read_dir(dir) else { return false };
    let mut subs = Vec::new();
    for e in rd.flatten() {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let path = e.path();
        if path.is_file() {
            if is_photo(&path) {
                return true;
            }
        } else if depth > 0 && path.is_dir() && !e.file_name().to_string_lossy().starts_with('.') {
            subs.push(path);
        }
    }
    subs.iter().any(|d| dir_has_photo(d, is_photo, depth - 1, budget))
}

/// The deepest folder holding all of `dirs`.
/// What a drop from the Finder opens the import window with: the source folder, the photos chosen beforehand, the
/// folders to check whole. One folder alone is the source itself; several folders, or folders and photos together,
/// have their common folder as the source with each dropped folder checked and of the photos' folders only these
/// photos (before, everything but the first folder was lost).
pub(super) fn drop_source(folders: &[PathBuf], files: &[PathBuf]) -> (Option<PathBuf>, Option<HashSet<PathBuf>>, Vec<PathBuf>) {
    if let ([one], true) = (folders, files.is_empty()) {
        return (Some(one.clone()), None, Vec::new());
    }
    let source = common_folder(folders.iter().map(PathBuf::as_path).chain(files.iter().filter_map(|p| p.parent())));
    let pre = (!files.is_empty()).then(|| files.iter().cloned().collect());
    // a dropped folder that is the source itself is shown anyway
    let want = folders.iter().filter(|f| Some(*f) != source.as_ref()).cloned().collect();
    (source, pre, want)
}

pub(super) fn common_folder<'a>(dirs: impl Iterator<Item = &'a Path>) -> Option<PathBuf> {
    let mut common: Option<PathBuf> = None;
    for d in dirs {
        common = Some(match common {
            None => d.to_path_buf(),
            Some(c) => c.ancestors().find(|a| d.starts_with(a)).map(Path::to_path_buf).unwrap_or_default(),
        });
    }
    common.filter(|c| !c.as_os_str().is_empty())
}

/// Files that could not be imported (a cancel is not a failure).
fn files_failed(k: &ci::Report) -> usize {
    k.error.iter().filter(|x| x.as_str() != "abgebrochen").count()
}

/// The result in one line, without paths: what happened to how many photos, how many were in already, the collection,
/// the size of copies, failures. E.g. "20 Fotos kopiert und hinzugefügt · in Sammlung „Testbilder“ (644 MB)".
pub(super) fn finished_line(mode: Mode, e: &ci::Outcome, failed: usize) -> String {
    let k = &e.copy_file;
    let photos = |n: usize| dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"));
    let in_library = added_photos(e).max(e.added);
    // photos chosen that were in the library already (they only go into the collection)
    let there = match mode {
        Mode::InPlace => in_library.saturating_sub(e.added),
        _ => k.duplicate,
    };
    // nothing new: only the photos that were there already ("4 Fotos waren schon da · in Sammlung „X“")
    let nothing_new = e.added == 0 && k.copied == 0 && there > 0;
    let mut s = match mode {
        // copied, but entering them into the library failed: say what is where
        Mode::CopyFiles | Mode::MoveFiles if e.catalog_error.is_some() && e.added == 0 && k.copied > 0 => crate::trf!("{a} kopiert, nicht in die Bibliothek eingetragen", a = photos(k.copied)),
        _ if e.catalog_error.is_some() && e.added == 0 => crate::tr("Nichts in die Bibliothek eingetragen").to_string(),
        _ if nothing_new && there == 1 => crate::tr("1 Foto war schon da").to_string(),
        _ if nothing_new => crate::trf!("{a} waren schon da", a = photos(there)),
        Mode::InPlace => crate::trf!("{a} hinzugefügt", a = photos(e.added)),
        Mode::CopyFiles => crate::trf!("{a} kopiert und hinzugefügt", a = photos(in_library.min(k.copied.max(e.added)))),
        Mode::MoveFiles => crate::trf!("{a} verschoben und hinzugefügt", a = photos(in_library.min(k.copied.max(e.added)))),
    };
    if there == 1 && !nothing_new {
        s += crate::tr(" · 1 war schon da");
    } else if there > 0 && !nothing_new {
        s += &crate::trf!(" · {a} waren schon da", a = dialog::number(there));
    }
    if let Some((n, _)) = &e.collection {
        s += &crate::trf!(" · in Sammlung „{n}“", n = n);
    }
    if failed > 0 {
        s += &crate::trf!(" · {a} fehlgeschlagen", a = dialog::number(failed));
    }
    if mode != Mode::InPlace && k.bytes > 0 {
        s += &format!(" ({})", dialog::size(k.bytes));
    }
    s
}

/// The result for the window (and the result window of the title bar): traffic light, one line, notes, errors.
fn finished_view(mode: Mode, source: Option<&Path>, e: &ci::Outcome, preset: Option<(String, usize)>, extra: &serde_json::Value) -> Finished {
    let k = &e.copy_file;
    let photos = |n: usize| dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"));
    let errors = files_failed(k);
    let summary = finished_line(mode, e, errors);
    let mut rows: Vec<String> = Vec::new();
    if k.cancelled {
        rows.push(crate::tr("Abgebrochen – schon Kopiertes ist geprüft und eingetragen.").to_string());
    }
    if k.moved > 0 && source.is_some_and(is_card) {
        rows.push(crate::tr("Die Originale liegen im Papierkorb; der Platz auf der Karte wird frei, wenn er geleert ist.").to_string());
    }
    let from_camera = camera::is_camera(source);
    if from_camera && k.copied > 0 {
        rows.push(crate::tr("Auf der Kamera ist alles unverändert geblieben.").to_string());
    }
    if let Some((n, m)) = &preset {
        rows.push(crate::trf!("Vorgabe „{n}“ auf {m} angewendet", n = crate::tr(n), m = photos(*m)));
    }
    if let Some(x) = &e.catalog_error {
        // the reason in the window itself (one line), not only under "Details"
        let reason: String = x.lines().next().unwrap_or("").chars().take(140).collect();
        rows.push(crate::trf!("Nicht in die Bibliothek eingetragen: {x}", x = crate::menu::i18n::tr_msg(&reason)));
    }
    rows.extend(e.notes.iter().map(|n| crate::menu::i18n::tr_msg(n).into_owned()));
    // details (fold-out): the files that failed and why, a failed entry; then where the copies went
    let mut details: Vec<String> = k.error.iter().filter(|x| x.as_str() != "abgebrochen").take(50).cloned().collect();
    details.extend(made_details(k, extra));
    if errors > 50 {
        details.push(crate::trf!("… und {a} weitere Fehler", a = errors - 50));
    }
    if let Some(x) = &e.catalog_error {
        details.push(x.clone());
    }
    let verdict = if errors > 0 || e.catalog_error.is_some() {
        dialog::Verdict::Red
    } else if !e.notes.is_empty() || k.cancelled {
        dialog::Verdict::Yellow
    } else {
        dialog::Verdict::Green
    };
    let card = source.filter(|q| is_card(q) && mode != Mode::InPlace).map(Path::to_path_buf);
    let twins: Vec<i64> = e.twins.new.iter().chain(&e.twins.others).copied().collect();
    Finished { photos: e.added.max(k.copied), verdict, summary, rows, details, card, ejected: None, twins, twins_new: e.twins.new.len() }
}

/// Details of what the copies made: the folders (relative to the target, with their files), files that got another
/// name, photos placed by the file date (shown only in the result, never asked before).
fn made_details(k: &ci::Report, extra: &serde_json::Value) -> Vec<String> {
    let Some(target) = extra["target"].as_str().map(Path::new) else { return Vec::new() };
    if k.target_files.is_empty() {
        return Vec::new();
    }
    let m = library::import_overview::made(target, &k.source_files, &k.target_files);
    let files = |n: usize| dialog::count(n, crate::tr("Datei"), crate::tr("Dateien"));
    let mut v: Vec<String> = m.folders.iter().take(40).map(|(f, n)| format!("{}/ · {}", if f.is_empty() { "." } else { f }, files(*n))).collect();
    if m.folders.len() > 40 {
        v.push(crate::trf!("… und {a} weitere Ordner", a = m.folders.len() - 40));
    }
    if m.renamed > 0 {
        v.push(crate::trf!("{a} mit angehängter Nummer (Name schon vorhanden)", a = files(m.renamed)));
    }
    let no_date = extra["no_date"].as_u64().unwrap_or(0) as usize;
    if no_date > 0 {
        v.push(crate::trf!("{a} ohne Aufnahmedatum: nach Dateidatum abgelegt", a = dialog::count(no_date, crate::tr("Foto"), crate::tr("Fotos"))));
    }
    v
}

/// Photos an import brought into the library (for the one-line message).
fn finished_photos(e: &ci::Outcome) -> usize {
    added_photos(e).max(e.added)
}

/// Photos an import added, as the library counts them: the distinct photos of the files taken in (a RAW+JPEG pair is
/// one photo); the number of files where the photos are not known.
fn added_photos(e: &ci::Outcome) -> usize {
    if e.images.is_empty() {
        return e.added;
    }
    let mut v = e.images.clone();
    v.sort_unstable();
    v.dedup();
    v.len()
}
