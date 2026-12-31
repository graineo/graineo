//! "Library" module: catalog, folders, collections and keywords on the left,
//! grid with filter bar or large view (loupe) in the middle,
//! metadata on the right. Data: `crates/library` (own SQLite database, preview cache).
//!
//! Ratings apply immediately (grid, filmstrip); [`crate::rating::Writer`] writes the database and
//! sidecars in the background in key order.

use crate::hist_block::AutoUi as _;
use crate::sections::Section;
use crate::menu::i18n::DeComma as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use library::upkeep::Chore;
use library::db::{Db, Folder, Collection, Root, Keyword, Row};
use library::preview::{self, Job, Cache, Generator};
use eframe::egui;
use egui::{Color32, TextureHandle};

/// `GRAINEO_LIBRARY_TEST` waiting for the folder opened from the command line (see `test_filter`).
static VIEW_TEST_PENDING: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[path = "not_in_catalog_ui.rs"]
mod not_in_catalog_ui;
#[path = "folder_tree.rs"]
mod folder_tree;
#[path = "folder_model_ui.rs"]
mod folder_model_ui;
#[path = "held_folders_ui.rs"]
mod held_folders_ui;
#[path = "import_ui.rs"]
mod import_ui;
#[path = "library_facets_job.rs"]
mod library_facets_job;
#[path = "library_filter_bar.rs"]
mod library_filter_bar;
#[path = "library_load.rs"]
mod library_load;
#[path = "library_resort_gate.rs"]
mod library_resort_gate;
#[path = "library_view_memory.rs"]
mod library_view_memory;
#[path = "my_filters.rs"]
pub(crate) mod my_filters;
#[path = "library_facets_texts.rs"]
mod library_facets_texts;
#[path = "library_manage.rs"]
mod library_manage;
#[path = "batch_rename_ui.rs"]
mod batch_rename_ui;
#[path = "photo_copy_ui.rs"]
pub(crate) mod photo_copy_ui;
#[path = "metadata_copy_ui.rs"]
pub(crate) mod metadata_copy_ui;
#[path = "metadata_reread_ui.rs"]
pub(crate) mod metadata_reread_ui;
#[path = "content_keywords_ui.rs"]
mod content_keywords_ui;
#[path = "collection_order_ui.rs"]
mod collection_order_ui;
#[path = "grid_reorder.rs"]
pub(crate) mod grid_reorder;
#[path = "library_series_order.rs"]
mod library_series_order;
#[path = "grid_reorder_test.rs"]
mod grid_reorder_test;
#[path = "grid_lift.rs"]
mod grid_lift;
#[path = "grid_sequence.rs"]
mod grid_sequence;
#[path = "grid_sequence_writes.rs"]
mod grid_sequence_writes;
#[cfg(test)]
#[path = "grid_sequence_writes_test.rs"]
mod grid_sequence_writes_test;
#[path = "grid_chapter_ui.rs"]
mod grid_chapter_ui;
#[path = "grid_order_tray.rs"]
mod grid_order_tray;
#[path = "grid_story_band.rs"]
mod grid_story_band;
#[path = "sort_arrange.rs"]
mod sort_arrange;
#[path = "collection_drag.rs"]
mod collection_drag;
#[path = "smart_counts.rs"]
mod smart_counts;
#[path = "collection_file_drop.rs"]
mod collection_file_drop;
#[path = "collection_exchange_ui.rs"]
mod collection_exchange_ui;
#[path = "library_pairs.rs"]
mod library_pairs;
// RAW+JPEG pairs in the grid: shown version, badge, opening a pair (1.9.0)
#[path = "library_pair_view.rs"]
mod library_pair_view;
#[path = "library_photo_count.rs"]
mod library_photo_count;
#[path = "library_photo_menu.rs"]
mod library_photo_menu;
#[path = "library_filter_place.rs"]
mod library_filter_place;
#[path = "library_text_edit.rs"]
mod library_text_edit;
#[path = "view_folder_meta.rs"]
mod view_folder_meta;
#[path = "keyword_chip.rs"]
mod keyword_chip;
use keyword_chip::{chip_remove, chips_row};
pub use library_pair_view::{paint_pair_badge, PairAction, PairScope};
// Cleaning up duplicates (group view, suggestion, Trash)
#[path = "library_dupes.rs"]
mod library_dupes;
#[path = "library_series.rs"]
mod library_series;
#[path = "library_best.rs"]
mod library_best;
// sorting by a text field of the catalogue (1.9.1)
#[path = "library_sort_fields.rs"]
pub(crate) mod library_sort_fields;
// the "Raster" menu of the bottom bar (jump bar, group headings)
#[path = "library_grid_menu.rs"]
mod library_grid_menu;
// the section BIBLIOTHEK of the left panel: which rows it shows, chosen in its menu ⋮
#[path = "library_rows.rs"]
mod library_rows;
// "Alle offenen Serien übernehmen …": the default choice for every open series shown, one ⌘Z
#[path = "library_series_accept.rs"]
mod library_series_accept;
// HDR merge from the library (candidates, creating the merged photo, ⌘Z)
#[path = "library_merge_add.rs"]
pub(crate) mod library_merge_add;
#[path = "library_merges.rs"]
pub(crate) mod library_merges;
#[path = "library_merge_pick.rs"]
pub(crate) mod library_merge_pick;
#[path = "library_merge_marks.rs"]
mod library_merge_marks;
#[path = "library_merge_find.rs"]
mod library_merge_find;
#[path = "library_guest.rs"]
pub(crate) mod library_guest;
#[path = "library_hdr.rs"]
pub(crate) mod library_hdr;
// Photo comparison: hints, series decisions (the view itself: photo_compare_ui.rs)
#[path = "library_compare.rs"]
mod library_compare;
pub use library_compare::{CompareRequest, PreviewSource};
// Typed completion in the search field
#[path = "library_stay.rs"]
mod library_stay;
#[path = "smart_rule_count.rs"]
mod smart_rule_count;
#[path = "smart_rule_strip.rs"]
mod smart_rule_strip;
#[path = "smart_rule_ui.rs"]
mod smart_rule_ui;
#[path = "smart_rule_words.rs"]
mod smart_rule_words;
#[path = "search_suggest.rs"]
mod search_suggest;
// Search in the background, soft transitions of the grid
#[path = "search_job.rs"]
mod search_job;
#[path = "search_motion.rs"]
mod search_motion;
use search_suggest::Suggestion;

/// Room for a mark left of the count of a folder row (ring of a selection, "not connected").
const MARK_ROOM: f32 = 12.0;

thread_local! {
    /// The last row drawn by `list_row_sense` was shortened (its full name belongs in the tooltip).
    static ROW_ELIDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tooltip of a tree row: `tip` (translated), with the full name in front when the row is shortened.
fn row_tip(ui: &egui::Ui, resp: &egui::Response, name: &str, tip: Option<&str>) {
    lr::truncated_tip(ui, resp, name, ROW_ELIDED.with(|c| c.get()), tip.map(crate::tr));
}
/// Field table of the search card.
pub fn search_field_table(ui: &mut egui::Ui) {
    search_suggest::field_table(ui);
}
// which view the centre shows, its chip and how to leave it; "+" for folders
#[path = "library_views.rs"]
mod library_views;
// "Ordner ansehen" (⌘O): the band in every view and the note in the left panel
#[path = "view_folder_band.rs"]
pub mod view_folder_band;
// "Ordner ansehen": the section with the folder tree at the top of the left panel, refreshing
#[path = "view_folder_tree.rs"]
mod view_folder_tree;
// "Ordner ansehen": library-only functions refuse photos without a library entry, all in the same way
#[path = "view_folder_guard.rs"]
pub mod view_folder_guard;
pub use view_folder_guard::needs_library;
#[path = "view_exif.rs"]
mod view_exif;
// "Ordner ansehen": photos of the viewed folder that are in the library, adding a selection, "Nicht in der Bibliothek"
#[path = "view_folder_library.rs"]
pub mod view_folder_library;
#[cfg(test)]
#[path = "grid_width_test.rs"]
mod grid_width_test;
#[cfg(test)]
#[path = "grid_sticky_test.rs"]
mod grid_sticky_test;
#[cfg(test)]
#[path = "add_folder_test.rs"]
mod add_folder_test;
#[cfg(test)]
#[path = "folder_model_test.rs"]
mod folder_model_test;
#[cfg(test)]
#[path = "paste_test.rs"]
mod paste_test;
#[cfg(test)]
#[path = "pair_action_test.rs"]
mod pair_action_test;
#[cfg(test)]
#[path = "pair_filter_test.rs"]
mod pair_filter_test;
#[cfg(test)]
#[path = "pair_size_test.rs"]
mod pair_size_test;
#[cfg(test)]
#[path = "held_folders_test.rs"]
mod held_folders_test;
#[cfg(test)]
#[path = "library_rows_test.rs"]
mod rows_test;
#[cfg(test)]
#[path = "filter_notice_test.rs"]
mod filter_notice_test;
/// Status text after reading a viewed folder again (tests of the app).
#[cfg(test)]
pub fn view_folder_tree_text(new: usize, gone: usize) -> String {
    view_folder_tree::refresh_text(new, gone, true).unwrap_or_default()
}
pub use library_manage::PhotoDrag;
pub use library_load::Loaded;
pub use library_series::ScopeKind;
pub use library_series::StackMenu;
pub use library_series::{paint_strip_number, series_all_button, strip_number_rect};
pub use library_hdr::Doubt;
use crate::library_filter::Facets;
use library_rows::PanelRow;
use library_view_memory::{CELL_MAX, CELL_MIN, CELL_STEP};

/// Selection of the column filters and the filters themselves, kept across a rebuild (see `take_facets_state`).
type FacetsState = (crate::library_filter::Remembered, Option<Box<Facets>>);
use crate::lr;
use crate::merge_kind::Kind;
use library::similar::Vectors;
use library::search;

/// What the app should do after an image of the library.
pub enum Action {
    Selection,
    Export,
    /// "Drucken …" from the context menu: the module Print with the selection
    Print,
    /// look into this merged photo, at the frame made of this file
    OpenMerged { image: i64, frame: Option<i64> },
    /// photos for this merged photo are to be chosen in the grid (merge_add.rs)
    PickFor(i64),
    /// the choice ends: `take` them, or cancelled
    PickEnd { take: bool },
    /// open the active image in single-image view (double-click, Return, D)
    Develop,
    /// ratings changed (image, stars, flag, label) → update the filmstrip
    Rated(Vec<crate::rating::Value>),
    Status(String),
    /// A completed import for this session's activity history.
    ActivityDone { text: engine::text::Text, target: Option<crate::activity_done::Target> },
    /// create a virtual copy of this image (the app takes over settings and opens the copy)
    VirtualCopy(i64),
    /// delete the selected photos (confirmation, trash)
    Delete,
    /// virtual copy created in the background (source, new image ID)
    CopyCreated(i64, Result<i64, String>),
    /// virtual copies of several photos made: (original, copy) each, and what stopped it (`photo_treat.rs`)
    CopiesCreated(Vec<(i64, i64)>, Option<String>),
    /// "Entwicklung ▸" of the photo menu on the selection (`photo_treat.rs`)
    Treat(crate::photo_treat::Treat),
    /// "Alle Looks …": the fach Look
    AllLooks,
    /// faces of an image changed (re-read the single image)
    FacesChanged,
    /// "Copy settings …" of this photo (context menu)
    CopySettings(i64),
    /// paste the copied settings onto the selection (context menu)
    PasteSettings,
    /// "Auto anwenden ▸" on the selection (context menu; bit i = `engine::auto::Auto::ALL[i]`, auto_multi.rs)
    Auto(u8),
    /// move the selection to the current process version (context menu, `develop::process`)
    UpdateProcess,
    /// turn the selected photos by 90° (buttons above the grid; `true` = clockwise)
    Turn(bool),
    /// "Ordner" in the Info panel clicked: Bibliothek, source = the photo's folder, the photo active and in view
    ShowFolder(i64),
    /// "Umbenennen" of several photos was confirmed: save the open photo, then `batch_rename_start`
    BatchRename,
    /// photos have new paths (old, new)
    PathsChanged(Vec<(PathBuf, PathBuf)>),
    /// open the fach ORDNEN on the right (photo menu → Ordnen → "Im Fach ordnen")
    OpenOrder,
    /// import: render the grid previews of these photos again (image, file, path, settings)
    Redevelop(Vec<(i64, i64, PathBuf, develop::Settings)>),
}

/// Which photos of the export tray's scope a source of kind [`Source::ExportState`] shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExportState {
    /// developed again since their last export
    Changed,
    /// never exported
    Never,
}

/// Image source on the left (catalog, folder, collection, keyword).
#[derive(Clone, PartialEq, Debug)]
enum Source {
    All,
    Recent,
    /// the photos of one import (a click in the history of the import tray)
    Run(i64),
    /// photos by their state of export (a click in the export tray): `LibraryView::export_state_set`
    ExportState(ExportState),
    /// file is really missing (folder reachable, file gone)
    Missing,
    /// volume not connected (file not reachable, not lost)
    Offline,
    /// folder including subfolders (root ID, relative path)
    Folder(i64, String),
    Collection(i64),
    /// quick collection
    Quick,
    Keyword(i64),
    /// smart collection: saved search query
    Smart(i64),
    /// similar to this file (CLIP image vectors)
    Similar(i64),
    /// duplicates (identical or very similar), grouped
    Duplicates,
    /// every merged photo of the library (HDR, focus stacks)
    Merged,
    /// series and stacks, one tile each (not reviewed first)
    Series,
    /// "Beste Fotos": the photos of a scope by aesthetic value (`library_best.rs`)
    Best,
    /// folders on disk whose photos the catalog doesn't know
    NotInCatalog,
    /// only view a folder (⌘O), not in the library: own rows with negative IDs
    Browse(PathBuf),
    /// By date: capture day, month or year ("2026", "2026-09", "2026-09-19"), empty = without date.
    /// Camera photos and Apple Photos mixed; just a view, no file is moved.
    Date(String),
}

/// One year of the "By date" list.
struct DateYear {
    key: String,
    count: usize,
    months: Vec<DateMonth>,
}

struct DateMonth {
    /// "2026-09"
    key: String,
    count: usize,
    /// ("2026-09-19", count), newest first
    days: Vec<(String, usize)>,
}

/// "2026-09" → "September"
pub(crate) fn month_name(key: &str) -> String {
    const MONTHS: [&str; 12] = ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"];
    key.get(5..7).and_then(|m| m.parse::<usize>().ok()).and_then(|m| MONTHS.get(m.wrapping_sub(1))).map(|m| crate::tr(m).to_string()).unwrap_or_else(|| key.to_string())
}

/// "2026-09-19" → "Sa 19."
fn tag_name(key: &str) -> String {
    let parts: Vec<i64> = key.split('-').filter_map(|t| t.parse().ok()).collect();
    let [j, m, t] = parts[..] else { return key.to_string() };
    // Weekday after Sakamoto (0 = Sunday)
    const MONTH_OFFSET: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let jj = if m < 3 { j - 1 } else { j };
    let w = (jj + jj / 4 - jj / 100 + jj / 400 + MONTH_OFFSET.get((m - 1).clamp(0, 11) as usize).copied().unwrap_or(0) + t).rem_euclid(7);
    const DAYS: [&str; 7] = ["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"];
    format!("{} {t}.", crate::tr(DAYS[w as usize]))
}

/// Write job for the quick collection (a background thread processes them in order).
enum QuickJob {
    /// photos in (`true`) or out
    Set(Vec<i64>, bool),
    Clear,
    /// save as an ordinary collection with this name
    Save(String),
}

/// Confirmation for the quick collection.
#[derive(Clone, PartialEq)]
enum QuickQuery {
    Off,
    Clear,
    /// name of the new collection, clear afterwards?
    Save(String, bool),
}

/// Folder ID of the "View folder" rows (not in the database).
const VIEW_FOLDER: i64 = -1;

/// Why the quick collection refuses photos of a viewed folder (they have no library entry to hold; status line,
/// tooltips). Nothing is added to the library silently.
pub const QUICK_REFUSED: &str = "Erst zur Bibliothek hinzufügen";


/// ID for a photo of a viewed folder (not in the library): negative and unique for the whole session. Numbered per
/// folder (−2, −3 …) the photos of two viewed folders shared their IDs – the app then took the first folder's loaded
/// photo, settings and preview for the photo of the second one at the same place.
fn view_id() -> i64 {
    static NEXT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-2);
    NEXT.fetch_sub(1, std::sync::atomic::Ordering::Relaxed)
}

/// Pending or failed "Similar photos" request.
#[derive(Clone)]
enum SimilarState {
    Load,
    Computing,
    Error(String),
}

/// Displayed file name: for photos from Apple Photos the original name (`IMG_1234.HEIC`) instead of the identifier.
fn display_name(z: &Row) -> String {
    crate::apple_photos_ui::original_name(z.file).unwrap_or_else(|| library::merge::shown_name(&z.name, z.status as i64))
}

/// Why file commands are greyed for a merged photo.
pub(crate) const NOT_A_FILE: &str = "Ein zusammengefügtes Foto liegt nicht als Datei vor";

/// "virtuell · aus 5 Aufnahmen" for a merged photo (info box, tooltip of a cell); `None` for every other photo.
pub(crate) fn virtual_note(file: i64, status: i64) -> Option<String> {
    if status != library::merge::STATUS_VIRTUAL {
        return None;
    }
    let n = library::merge::source_count(file)?;
    Some(crate::trf!("virtuell · aus {n} Aufnahmen", n = n))
}


/// A finished sync changed nothing the views show: no reload (no flicker). `missing_rows`: photos the views show as
/// missing (state 1). A change of state alone (e.g. a network drive back: "not reachable" → present) counts as a
/// change – without it the grid and Develop kept "Original nicht erreichbar" until the next start.
fn sync_changed_nothing(v: &serde_json::Value, missing_rows: usize) -> bool {
    let a = &v["sync"];
    v["kind"] == "sync" && ["newly_added", "relinked", "sidecar_new", "from_sidecar", "status_changed", "files_changed"].iter().all(|k| a[*k].as_u64().unwrap_or(0) == 0) && a["missing"].as_u64() == Some(missing_rows as u64)
}

/// What the activity list says after "Ordner neu einlesen".
fn folder_read_text(sync: &serde_json::Value, nothing: bool) -> String {
    if nothing {
        return crate::tr("Ordner aktualisiert – keine Änderung").to_string();
    }
    let of = |k: &str| sync[k].as_u64().unwrap_or(0) as usize;
    let mut parts = Vec::new();
    if of("newly_added") > 0 {
        parts.push(crate::trf!("{n} neu", n = crate::dialog::number(of("newly_added"))));
    }
    if of("files_changed") > 0 {
        parts.push(crate::trf!("{a} geändert", a = crate::dialog::number(of("files_changed"))));
    }
    if parts.is_empty() { crate::tr("Ordner aktualisiert").to_string() } else { crate::trf!("Ordner aktualisiert · {a}", a = parts.join(" · ")) }
}

/// An image of the shared image source (Library ↔ Develop).
#[derive(Clone, Debug)]
pub struct SourceImage {
    pub image: i64,
    pub file: i64,
    pub path: PathBuf,
    pub name: String,
    pub copy: Option<String>,
    pub format: String,
    pub state: u8,
    pub stars: u8,
    pub flag: i8,
    pub label: u8,
    /// aspect ratio of the upright photo (width of its filmstrip cell), if the library knows the dimensions
    pub aspect: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SortOrder {
    CaptureTime,
    Name,
    Stars,
    /// aesthetic value of the column's choice (`library_best.rs`); photos without a value at the end
    Aesthetic,
    /// a text field of the catalogue (`library_sort_fields.rs`); photos without a value at the end
    Field(library::meta_fields::FieldId),
    /// the own sequence of a collection (`collection_image.position`, `grid_reorder.rs`); only offered in collections
    Own,
}

impl SortOrder {
    /// All orders in the order of the menus.
    /// `Own` is last here (the strip's sort index); the menus put it first where it is offered.
    const ALL: [SortOrder; 5] = [SortOrder::CaptureTime, SortOrder::Name, SortOrder::Stars, SortOrder::Aesthetic, SortOrder::Own];
}

/// Flag selection (bits): picked, unflagged, rejected. 0 = all.
const FLAG_PICKED: u8 = 1;
const FLAG_NONE: u8 = 2;
const FLAG_REJECTED: u8 = 4;

/// Search field and attributes (flags, stars, labels); the metadata columns are in [`Facets`].
#[derive(Clone, PartialEq, Default)]
struct Filter {
    text: String,
    /// bits `FLAGGE_*`; 0 = no restriction
    flags: u8,
    /// at least this many stars; 0 = no restriction
    stars_min: u8,
    /// bit n = label n (1 red … 5 purple); 0 = no restriction
    labels: u8,
    /// kinds of merged photos: a set of [`MERGED_HDR`] and [`MERGED_FOCUS`]; 0 = no restriction
    merged: u8,
    /// file type: a set of [`FILE_RAW`], [`FILE_JPEG`], [`FILE_OTHER`] (HEIC, TIFF, PNG …; Issue #46), [`FILE_ALL`] = no
    /// restriction. Any mix: "RAW and JPEG" shows single RAWs, single JPEGs and the RAW+JPEG pairs.
    file_type: u8,
}

/// Filter for merged photos: bits of a set (several: either kind).
const MERGED_HDR: u8 = 1;
const MERGED_FOCUS: u8 = 2;
const MERGED_ALL: u8 = MERGED_HDR | MERGED_FOCUS;

/// The bit of a merged photo's kind; 0: an ordinary photo.
fn merged_bit(z: &Row) -> u8 {
    use crate::merge_kind::Kind;
    if z.status as i64 != library::merge::STATUS_VIRTUAL {
        return 0;
    }
    match Kind::of_name(&z.name) {
        Kind::Hdr => MERGED_HDR,
        Kind::Focus => MERGED_FOCUS,
    }
}

/// File type filter (row 2 of the filter block): bits of a set; 0 asks for every file.
const FILE_ALL: u8 = 0;
const FILE_RAW: u8 = 1;
const FILE_JPEG: u8 = 2;
const FILE_OTHER: u8 = 4;

/// File type class of a stored format: [`FILE_RAW`], [`FILE_JPEG`], [`FILE_OTHER`] (HEIC, TIFF, PNG, WebP …) or
/// `None` for videos (they belong to the photo/video switch).
fn file_type_class(format: &str) -> Option<u8> {
    if format == "VIDEO" {
        None
    } else if library::is_raw(format) {
        Some(FILE_RAW)
    } else if format.eq_ignore_ascii_case("JPG") || format.eq_ignore_ascii_case("JPEG") {
        Some(FILE_JPEG)
    } else {
        Some(FILE_OTHER)
    }
}

/// Place of a class in the counts of the group: 1 RAW, 2 JPEG, 3 other (0 = all).
fn file_type_slot(class: u8) -> usize {
    class.trailing_zeros() as usize + 1
}

/// Does a file of `format` pass the file type set `t`? Videos only pass "all".
fn file_type_matches(t: u8, format: &str) -> bool {
    t == FILE_ALL || file_type_class(format).is_some_and(|c| t & c != 0)
}

/// Is a row shown under the file type set `t`? `stacked_half` = camera JPEG of a RAW+JPEG pair shown as one photo: the
/// RAW stands for the pair whenever RAWs are asked for (or everything); only without RAW in the set the JPEG is a tile
/// of its own.
fn file_type_shows(t: u8, format: &str, stacked_half: bool) -> bool {
    file_type_matches(t, format) && (!stacked_half || (t != FILE_ALL && t & FILE_RAW == 0))
}

/// Set of file types from a test hook text: "raw", "jpeg", "other", combined with "+" or ",", "all".
fn file_type_parse(v: &str) -> u8 {
    v.split(['+', ',']).fold(FILE_ALL, |m, w| {
        m | match w.trim() {
            "raw" => FILE_RAW,
            "jpeg" => FILE_JPEG,
            "other" => FILE_OTHER,
            _ => FILE_ALL,
        }
    })
}

impl Filter {
    /// Image matches flags, stars and labels.
    fn attributes_match(&self, flag: i8, stars: u8, label: u8, merged: u8) -> bool {
        let flag = match flag {
            1 => FLAG_PICKED,
            -1 => FLAG_REJECTED,
            _ => FLAG_NONE,
        };
        (self.merged == 0 || self.merged & merged != 0)
            && (self.flags == 0 || self.flags & flag != 0)
            && stars >= self.stars_min
            && (self.labels == 0 || (label > 0 && self.labels & (1 << label) != 0))
    }

    fn attributes_active(&self) -> bool {
        self.flags != 0 || self.stars_min != 0 || self.labels != 0 || self.merged != 0 || self.file_type != FILE_ALL
    }

    fn clear_attributes(&mut self) {
        self.flags = 0;
        self.stars_min = 0;
        self.labels = 0;
        self.merged = 0;
        self.file_type = FILE_ALL;
    }
}

/// Node in the folder tree.
#[derive(Default, Clone)]
struct Node {
    root: i64,
    path: String,
    name: String,
    children: Vec<usize>,
    count: usize,
    /// photos below that are on disk but not in the catalog
    foreign: usize,
    /// folder exists only on disk (not in the catalog), e.g. an intermediate folder
    disk_only: bool,
    /// this folder itself contains photos the catalog doesn't know (count)
    disk: Option<usize>,
    /// group node: a common parent of folders of the library, not in it itself (`root` = [`folder_tree::GROUP`],
    /// `path` absolute)
    group: bool,
    /// a selection: only the photos chosen are in the library (`library::folder_model`)
    selection: bool,
    parent: Option<usize>,
}

/// Stop flags of the background jobs of library views ([`LibraryView::start_job`]) still running in this process.
static JOBS_RUNNING: Mutex<Vec<Arc<AtomicBool>>> = Mutex::new(Vec::new());

/// Does a job of the library run (it writes; the upkeep thread waits meanwhile, one writer at a time)?
pub fn jobs_running() -> bool {
    !JOBS_RUNNING.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// Registers a running background job for [`jobs_orphaned`] while it lives (also when its thread panics).
struct JobRunning(Arc<AtomicBool>);

impl JobRunning {
    fn new(stop: &Arc<AtomicBool>) -> JobRunning {
        JOBS_RUNNING.lock().unwrap_or_else(|e| e.into_inner()).push(stop.clone());
        JobRunning(stop.clone())
    }
}

impl Drop for JobRunning {
    fn drop(&mut self) {
        let mut v = JOBS_RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = v.iter().position(|s| Arc::ptr_eq(s, &self.0)) {
            v.swap_remove(i);
        }
    }
}

/// Background jobs still running although their library view is gone (they stop at their next step). The window
/// tests wait for 0 before the next app starts (`ui_test::app_lock`).
#[cfg(test)]
pub fn jobs_orphaned() -> usize {
    JOBS_RUNNING.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|s| s.load(Ordering::Relaxed)).count()
}

impl Drop for LibraryView {
    /// The view goes away (app quitting, test app dropped): its background job stops at its next step instead of
    /// running on against the library (it only stops where nothing is half written, see `library::reconcile::Options::stop`).
    fn drop(&mut self) {
        self.job_stop.store(true, Ordering::Relaxed);
        self.work.lock().unwrap_or_else(|e| e.into_inner()).cancel.store(true, Ordering::Relaxed);
    }
}

/// Background work (Lightroom import, sync, add folder).
#[derive(Default)]
struct Work {
    running: bool,
    /// kind of the running job ("lightroom", "lr_uebergabe", "pruefen" …)
    kind: &'static str,
    message: String,
    /// share done when the total is known (handover of the edits), otherwise `None` (indeterminate bar)
    fraction: Option<f32>,
    /// the handover of the edits has started in this job (the Lightroom dialog shows the progress there)
    handover_seen: bool,
    outcome: Option<Result<serde_json::Value, String>>,
    /// results of earlier jobs (kind, outcome) not reported yet when this one started (`check_work` takes them first)
    unread: Vec<(&'static str, Result<serde_json::Value, String>)>,
    /// the run has committed new capture dates (columns and filters should already show them)
    interim: bool,
    /// start of the running job (for "running for …" in dialogs that wait for it)
    started: Option<sysdirs::clock::Instant>,
    /// duration of the last run of the same kind (sync), for the waiting hint when the share is not known
    last: Option<std::time::Duration>,
    /// start of the current phase and the time it yielded to the foreground since (remaining time over active time)
    phase_started: Option<sysdirs::clock::Instant>,
    yielded: std::time::Duration,
    /// stops this job between its steps: the view goes away, or a job of the user replaces an automatic one
    cancel: Arc<AtomicBool>,
    /// the folder a running "folder" job adds ("+" of the same folder or one inside it joins it)
    folder: Option<PathBuf>,
}

impl Work {
    /// Time the current phase really worked (yields to the foreground not counted).
    fn active(&self) -> std::time::Duration {
        self.phase_started.map(|t| t.elapsed().saturating_sub(self.yielded)).unwrap_or_default()
    }

    /// A job runs (the library's states may still change). The post-processing is upkeep work of its own since 1.9.0
    /// (`library::upkeep`): faces and the user's jobs never wait for it.
    fn syncing(&self) -> bool {
        self.running
    }

    /// An automatic job is running that a job of the user may replace (it stops between steps, the post-processing
    /// and the next sync pick up what is left).
    fn preemptible(&self) -> bool {
        self.running && automatic(self.kind)
    }
}

/// Is this an automatic sync (started by the app, quiet, in the background)?
/// The library has no search index yet (first start, restored backup): the full-text search finds nothing until the
/// background job built it; the empty grid says so instead of "Keine Treffer".
pub(crate) static INDEX_MISSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn automatic(kind: &str) -> bool {
    matches!(kind, "sync" | "sync_full")
}

/// Why buttons wait for a running job of the library (sentence after "Gerade läuft: …").
pub const BLOCKED_WHY: &str = "Bis dahin sind die Knöpfe gesperrt, damit nicht zwei Aufträge gleichzeitig in die Bibliothek schreiben.";

/// Running job of the library for dialogs outside the library view (settings); updated every frame.
static JOB_NOW: Mutex<Option<crate::dialog::Running>> = Mutex::new(None);

/// The running job of the library (sync, Lightroom import, check …), if any – for the explanation of locked buttons.
pub fn running_job() -> Option<crate::dialog::Running> {
    JOB_NOW.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Test aid for measurements (only with `GRAINEO_DATA_DIR`): `GRAINEO_PREVIEW_TRACE=<s>` writes the state of the preview
/// queues and the activity list into the log every s seconds.
fn preview_trace_due() -> bool {
    static EVERY: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    static LAST: Mutex<Option<sysdirs::clock::Instant>> = Mutex::new(None);
    let Some(every) = *EVERY.get_or_init(|| engine::env::var_os("GRAINEO_DATA_DIR").and(engine::env::var("GRAINEO_PREVIEW_TRACE").ok()).and_then(|v| v.parse().ok())) else { return false };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|t| t.elapsed().as_secs_f64() < every) {
        return false;
    }
    *last = Some(sysdirs::clock::Instant::now());
    true
}

/// Maximum number of new textures per frame – keeps scrolling smooth.
const TEXTURES_PER_FRAME: usize = 48;
/// Open background previews from which the generator catches up faster while the user is idle (`Generator::set_bulk`).
const BULK_PREVIEWS: usize = 300;
/// at most this many textures of the large level (single image and the ones decoded ahead while paging: the current,
/// three ahead, one behind and the last few seen – ≈ 17 MB each at 2560 px, ≈ 43 MB at 4000 px)
/// The comparison shows up to [`crate::photo_compare::MAX_ALL`] fields with large previews; one more for the photo of
/// the single view and one spare. With 8 a ninth large texture still in use (a merged photo without a small preview
/// in the filmstrip kept its large one fresh) pushed out a field's texture every frame, which was asked for again:
/// about 80 % of a core while idle.
const LARGE_TEXTURES_MAX: usize = crate::photo_compare::MAX_ALL + 2;
/// grid measurement logged once per run
static GRID_COMPLETE_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tidy away previews of levels no longer in use (background thread, lowest priority; stops when the levels change
/// again – the change then tidies once more).
fn tidy_previews(cache: &preview::Cache, why: &str) {
    pools::platform::background_priority();
    if !preview::offline_enabled() { return; }
    let (small, large) = (preview::small(), preview::large());
    let t = sysdirs::clock::Instant::now();
    let (derived, removed) = cache.tidy_levels(small, large, &|| preview::offline_enabled() && (preview::small(), preview::large()) == (small, large));
    engine::log(&format!("previews tidied ({why}): {derived} derived from larger levels, {removed} of other levels removed, {:.1} s", t.elapsed().as_secs_f64()));
}

/// What the sections of the Info tray share while they are drawn (`LibraryView::right`, `sections::dispatch`): the
/// library view and the actions for the app.
struct InfoPass<'a> {
    lib: &'a mut LibraryView,
    actions: &'a mut Vec<Action>,
}

/// Previews kept by [`LibraryView::small_from_store`] (a full comparison without reading any twice).
const STORED_SMALL_MAX: usize = 16;

pub struct LibraryView {
    /// "Exportieren …" clicked in the left column (the app opens the export dialog)
    pub export_requested: bool,
    /// a row of the left panel showing photos was clicked: the app goes to the grid (`Some(true)`: a different
    /// source, the grid starts at the top; `Some(false)`: the source shown, the grid finds the photo last shown)
    pub grid_requested: Option<bool>,
    db: Option<Db>,
    /// last interim reload during a run
    interim_loaded: Option<sysdirs::clock::Instant>,
    /// throttles the re-sorting by loads while an import runs
    resort_gate: library_resort_gate::ResortGate,
    /// the search index was missing at the last look ([`INDEX_MISSING`]): when it is there, the search runs again
    index_was_missing: bool,
    /// write ratings in the background (database, sidecars)
    writer: crate::rating::Writer,
    /// previous values per rating (⌘Z), newest last
    rating_undo: Vec<Vec<crate::rating::Value>>,
    /// when each rating change was made (parallel to `rating_undo`, [`crate::undo_order::tick`])
    rating_at: Vec<u64>,
    /// moves / renames finished in this session: (time, journal id), oldest first. ⌘Z takes back only these; journals
    /// of earlier sessions are never touched by ⌘Z (see `undo_order.rs`)
    pub(crate) moves: Vec<(u64, String)>,
    /// "Kopieren nach …" under way (`photo_copy_ui.rs`)
    pub(crate) photo_copy: photo_copy_ui::State,
    /// the last undoable action was a rating
    last_was_rating: bool,
    /// show RAW+JPEG pairs as one image (setting `rawJpegStacks`, on by default)
    stack: bool,
    /// Photos of the source per file type (all, RAW, JPEG, other image files), counted while filtering (Issue #46).
    file_type_counts: [usize; 4],
    /// kind: 0 photos only (default), 1 videos only, 2 all (setting `libraryKind`)
    kind: u8,
    pub error: Option<String>,
    /// shared with the background search; changes through `Arc::make_mut`
    rows: Arc<Vec<Row>>,
    index: HashMap<i64, usize>,
    /// left the people view for Develop: the grid's source, active photo, selection and "nothing selected" from before
    people_return: Option<(Source, Option<i64>, HashSet<i64>, bool)>,
    folder_paths: Arc<HashMap<i64, String>>,
    roots: Vec<Root>,
    folder: Vec<Folder>,
    nodes: Vec<Node>,
    /// root node per root folder (root, node index)
    root_rows: Vec<(Root, usize)>,
    /// FOLDERS per volume (`folder_tree.rs`)
    volumes: Vec<folder_tree::Volume>,
    /// folder to expand and select once the tree holds it
    pending_reveal: Option<(i64, String)>,
    /// selection folders (root, relative path), `library::folder_model::selection_folders`
    selections: HashSet<(i64, String)>,
    /// "Ganzen Ordner hinzufügen" / "+" on a folder only partly in the library (`folder_model_ui.rs`)
    whole: folder_model_ui::WholeAsk,
    held: held_folders_ui::HeldAsk,
    open_folders: HashSet<(i64, String)>,
    /// By date: year → month → day with count; plus the number of photos without date
    date_tree: Vec<DateYear>,
    without_date: usize,
    open_dates: HashSet<String>,
    collections: Vec<Collection>,
    /// members of every level of `collections` in the panel's order (built when the list changes, `set_collections`)
    collection_tree: library::collection_order::Tree,
    open_collections: HashSet<i64>,
    /// open sets as last written to the settings (`None` until restored after the first load)
    open_collections_saved: Option<HashSet<i64>>,
    /// dragging collections in the left panel (collection_drag.rs)
    collection_drag: collection_drag::DragState,
    collection_exchange: collection_exchange_ui::State,
    /// pass in which the collection rows taking dropped files were last drawn (collection_file_drop.rs)
    file_drop_pass: u64,
    keywords: Vec<Keyword>,
    /// flat list of the visible keyword rows (depth, index), rebuilt on change
    last_run: Option<i64>,
    /// RAW+JPEG pairs with both halves in a collection, per collection (`library_photo_count.rs`)
    collection_pairs: HashMap<i64, usize>,
    /// counts of the catalog entries (recent, archived, missing, not connected), with time, number of rows and last run
    catalog_counts: Option<(sysdirs::clock::Instant, usize, Option<i64>, [usize; 3])>,
    source: Source,
    source_ids: Option<HashSet<i64>>,
    filter: Filter,
    /// evaluated search query (text) and hits per row
    query_for: Option<String>,
    /// whether `query_matches` was evaluated against the catalogue (not: viewed folder, browser version)
    search_catalog_used: bool,
    /// the last search asked for something only the catalogue knows, and there is none (hint in the field)
    search_catalog_missing: bool,
    query: search::Query,
    query_matches: Option<Vec<bool>>,
    search_time_ms: f64,
    facets: Option<Facets>,
    /// column filters being built in the background (see `library_facets_job`)
    facets_job: Option<library_facets_job::FacetsJob>,
    columns_open: bool,
    /// Where the lights stay on while they are dimmed (L): the grid or its preview below the filter block, set each
    /// frame by [`Self::grid_center`] (the comparison sets its own area)
    pub lights_keep: Option<egui::Rect>,
    /// search only in the selected folder/collection (default: whole library)
    search_in_source: bool,
    /// face detection in the background: status text, cancel, started?
    people_status: Arc<Mutex<String>>,
    people_cancel: Arc<std::sync::atomic::AtomicBool>,
    people_started: bool,
    /// Notice before the first model download (face recognition): shown / answered "Later" for this session
    face_model_notice: bool,
    face_model_later: bool,
    /// number of names a human should review (refreshed every 10 s)
    review_n: usize,
    /// number of name suggestions
    suggestion_n: usize,
    review_checked: Option<sysdirs::clock::Instant>,
    /// the people view changed names: re-read the photos when it is left
    people_stale: bool,
    /// counts of names to review and suggestions, made in the background (see `people_maintenance`)
    people_counts: Arc<Mutex<Option<(usize, usize)>>>,
    /// open work around people (photos without face search, outdated suggestions), measured with the counts
    people_work: Arc<Mutex<library::people_state::Work>>,
    /// a face run or suggestion refresh is running in the background
    people_active: Arc<AtomicBool>,
    /// end of the last background run, and when the open work was first seen (waiting time before a new run)
    people_ended: Arc<Mutex<Option<sysdirs::clock::Instant>>>,
    people_waiting_since: Option<sysdirs::clock::Instant>,
    /// background face work is switched on (then the open work is shown in the status line)
    people_follow: bool,
    people_counting: Arc<AtomicBool>,
    /// files whose sidecar write waits for their location (`library::location`), and when it was counted
    pending_sidecars: usize,
    pending_checked: Option<sysdirs::clock::Instant>,
    /// start face detection no earlier than this point in time (after program start)
    people_not_before: Option<sysdirs::clock::Instant>,
    sort_order: SortOrder,
    /// the sort order was chosen by the user for the viewed folder (only then is the whole folder read for the capture
    /// times: reading thousands of headers is not done for the default order)
    view_sort_chosen: bool,
    /// "Aufnahme" was chosen while a collection was shown (otherwise a collection shows its own sequence)
    time_chosen_in_collection: bool,
    /// sort direction reversed (arrow next to the sort order)
    sort_reversed: bool,
    /// values of the field sorted by and the chooser "Weiteres Feld …" (`library_sort_fields.rs`)
    field_sort: library_sort_fields::FieldSortCache,
    /// view as last written to the settings (library_view_memory.rs); `None` until restored at startup
    remembered_view: Option<library_view_memory::ViewState>,
    /// metadata column values remembered from the last session, for the first build of the filters
    facets_startup: Option<crate::library_filter::Remembered>,
    /// column filters with the descriptive texts, being built while the others stay (library_facets_texts.rs)
    facets_texts: library_facets_texts::TextsJob,
    /// the saved filters (my_filters.rs)
    my_filters: my_filters::State,
    /// version of the visible list (incremented on every refilter) – Develop syncs against it
    list_version: u64,
    /// fingerprint of the visible list as Develop sees it (see `list_fingerprint`)
    list_fingerprint: u64,
    /// photos of the selected source before all filters (header: "118 of 130")
    source_total: usize,
    /// folder the left panel should scroll to once (root, path)
    scroll_to_folder: Option<(i64, String)>,
    remembered_active: Option<i64>,
    /// "View folder" (⌘O): folder and its rows (kept on reload)
    viewed: Option<(PathBuf, Vec<Row>)>,
    /// what "View folder" found (for the reason of an empty grid)
    viewed_listing: Option<crate::view_folder::Listing>,
    /// list a viewed folder in the foreground (the folder from the command line at the start: before the window)
    pub(crate) view_list_now: bool,
    /// tree of the viewed folder (left panel), shown folder, refreshing
    view_tree: Option<view_folder_tree::ViewTree>,
    /// the viewed folder's photos that are in the library (view_folder_library.rs)
    view_lib: view_folder_library::Split,
    /// header data of the viewed photos, read on demand (view_exif.rs)
    view_exif: view_exif::ViewExif,
    /// width of the centre between the sidebars (grid and bars end there)
    centre_width: f32,
    /// photos that no longer match and stay until one moves on (library_stay.rs)
    stay: library_stay::Stay,
    /// the window of a smart collection (smart_rule_ui.rs)
    smart_rule: Option<smart_rule_ui::Window>,
    smart_counts: smart_counts::SmartCounts,
    suggestion: usize,
    /// names for the completion in the search field (built in the background)
    suggest: Arc<Mutex<search_suggest::Shared>>,
    /// Background search and the fade of the grid
    search_job: search_job::SearchJob,
    motion: search_motion::Motion,
    vectors: Arc<Mutex<Option<Result<Vectors, String>>>>,
    vectors_running: bool,
    similar_order: HashMap<i64, usize>,
    /// "Beste Fotos" (library_best.rs)
    best: library_best::BestView,
    /// "Similar photos" is pending or failed for this file; shown right at the button
    similar_state: Option<(i64, SimilarState)>,
    /// keyword suggestions from the picture content of the shown photo (content_keywords_ui.rs)
    content_ideas: content_keywords_ui::ContentIdeas,
    /// Info with several selected: (selection sorted, active photo) → rows that differ
    meta_comparison: Option<((Vec<i64>, Option<i64>, u64), MetaComparison)>,
    /// test: last stored preview (file, mean brightness)
    #[cfg(test)]
    pub last_stored: Option<(i64, f32)>,
    /// result of the image vector computation for a single photo (helper thread)
    similar_result: Arc<Mutex<Option<(i64, Result<Vec<f32>, String>)>>>,
    visible: Vec<usize>,
    /// the visible list (images) before the last load was adopted: keeps the active photo's place
    visible_before: Option<Vec<i64>>,
    /// loading in the background (see `library_load`)
    loader: library_load::Loader,
    /// preview keys of the rows as loaded (file, key), made by the load in the background (see `key_at`)
    row_keys: Vec<(i64, u64)>,
    refilter: bool,
    cameras: Vec<(String, usize)>,
    formats: Vec<(String, usize)>,
    years: BTreeMap<u16, [usize; 13]>,
    selection: HashSet<i64>,
    /// 90° turn asked for with a button above the grid (handed on as `Action::Turn`)
    turn_request: Option<bool>,
    /// counts library operations (move, rename, remove …): after one, ⌘Z belongs to it, not to an earlier turn
    pub(crate) ops: u64,
    /// quarter turns still to show on tiles until their re-rendered preview arrives
    pub(crate) turned: crate::library_turn::Turned,
    /// ⇧+arrow selection in progress (anchor and moving end)
    sel_ext: Option<crate::library_select::Ext>,
    /// rubber band on free space and the scroll position it asks for (autoscroll)
    band: Option<crate::library_select::Band>,
    band_scroll: Option<f32>,
    /// test aid `band=x0,y0,x1,y1` (content coordinates): a rubber band that stays held
    band_test: Option<(egui::Pos2, egui::Pos2)>,
    /// tests: screen rectangle of every grid cell drawn in the last frame (photo id, rect)
    #[cfg(test)]
    pub(crate) test_cells: Vec<(i64, egui::Rect)>,
    /// Photos (image ID) in the cells drawn in the last frame of the grid (their previews are renewed first)
    pub(crate) on_screen: Vec<i64>,
    /// Grid: nothing selected (click on free space, ⌘D, Esc). `active` stays as the last active photo,
    /// which actions without a selection use; the single views always show it.
    nothing_selected: bool,
    /// copied settings are there (the app sets it per frame; context menu "Paste settings")
    pub can_paste: bool,
    /// managing the library (remove, rename, move, delete; ⌘Z of it), see `library_manage`
    manage: library_manage::Manage,
    /// RAW+JPEG twice in the library, see `library_pairs`
    pairs: library_pairs::PairsState,
    /// place and count for the bottom bar of a special view (set by the view each frame, 1.7)
    special_bar: Option<(String, String)>,
    dupes: library_dupes::DupesState,
    /// series and stacks (library_series.rs)
    series: library_series::SeriesView,
    /// RAW+JPEG pairs: shown versions, opened pairs, badges (library_pair_view.rs)
    pair: library_pair_view::PairView,
    /// own sequence of a collection: drag, keys, test aids (grid_reorder.rs)
    reorder: grid_reorder::State,
    /// the photo comparison (drawn by the app in the centre of the library and of Develop, photo_compare_ui.rs)
    pub(crate) compare: Option<crate::photo_compare::Compare>,
    /// a wish to open the comparison, taken by the app
    compare_request: Option<CompareRequest>,
    /// previews requested for the comparison
    compare_requested: Vec<(i64, u32)>,
    /// the comparison's hints by file (a copy, readable while the app draws the comparison)
    compare_hints: HashMap<i64, crate::photo_compare::Hint>,
    manage_message: Option<String>,
    /// photos being chosen for a merged photo (library_merge_pick.rs)
    picking: Option<library_merge_pick::Picking>,
    /// which photos are merged to what (library_merges.rs); how often it was read again
    pub(crate) merges: library_merges::Merges,
    merges_read: u64,
    /// the search among them (library_merge_find.rs)
    merge_search: library_merge_find::MergeSearch,
    /// a photo shown although the view does not hold it (library_guest.rs)
    guest: Option<i64>,
    /// where the grid was scrolled to when the guest came, its active photo out of sight
    guest_y: Option<f32>,
    /// folders chosen with "+" in FOLDERS, added one after the other once no other job runs (library_views.rs)
    queued_folders: Vec<PathBuf>,
    /// a folder just queued behind a running job: one status line (library_views.rs)
    queued_notice: Option<String>,
    /// active image (image ID)
    active: Option<i64>,
    pub loupe: bool,
    cell_size: f32,
    columns: usize,
    to_active: bool,
    /// "jump to the selection" (key C, button, file name in the info): the active photo goes to the middle of the grid
    jump_request: bool,
    /// frames in which the grid still checks that the active photo is in view (after `to_active`)
    active_settle: u8,
    // Previews
    generator: Option<Generator>,
    textures: HashMap<(i64, u32), (TextureHandle, u64)>,
    /// small previews of the photos waited for (single photo, fields of the comparison; the last few), read from the store
    /// because the grid's picture was not in memory (`None`: it could not be read)
    stored_small: Vec<(i64, Option<TextureHandle>)>,
    /// photo whose missing small preview was asked for last, and when ([`Self::small_from_store`])
    small_asked: Option<(i64, sysdirs::clock::Instant)>,
    /// preview of one photo in full size for the single photo ([`Self::small_in_full`]): image, grid texture it belongs to,
    /// texture (`None`: the grid texture is what there is)
    /// (the last few: the single photo and the photos of a slide)
    full_small: Vec<(i64, egui::TextureId, Option<TextureHandle>)>,
    /// [`Self::clock`] at the last pass of the texture budget: what was used since is on screen
    clock_before: u64,
    /// budget of all textures now, and whether the grid is open (large previews not in use then give way first)
    texture_room: (u64, bool),
    /// preview of a hovered preset or film for the selected photo (replaces its thumbnail in the grid)
    clock: u64,
    requested: Vec<(i64, u32)>,
    /// images whose small preview was made again in the store: the tile keeps its picture until the new one is loaded
    renewed: HashSet<i64>,
    /// files whose preview failed for good (damaged file; `preview::guarded_read`): the tile says so
    preview_failed: HashSet<i64>,
    /// browser: why a tile has no preview, and how long it waits (web_preview_fail.rs)
    web_fail: crate::web_preview_fail::Tracker,
    /// file IDs that stand for another photo since the last load, with the preview key they had before
    /// (`library_load`, `drop_reassigned_previews`): results for the old key still on their way are dropped
    reassigned: HashMap<i64, u64>,
    queue: Vec<preview::Outcome>,
    meta_pending: Vec<(i64, preview::Meta)>,
    /// a job writing the completions is queued or running: what arrives meanwhile collects in `meta_pending`
    meta_writing: bool,
    /// files whose small preview is made from a stand-in (the import window's thumbnail JPEG): its dimensions,
    /// date and camera are not the photo's and must not reach the database
    stand_in_previews: HashSet<i64>,
    background_set: bool,
    /// protection state the background list was built with (rebuilt when it changes)
    background_protection: u64,
    // large view
    zoom100: bool,
    pan: egui::Vec2,
    // background work
    work: Arc<Mutex<Work>>,
    /// set when this view goes away (app quitting, test app dropped): its background job stops between steps
    job_stop: Arc<AtomicBool>,
    /// a job of the user that replaced an automatic one: starts as soon as that one has stopped
    pending_job: Option<(&'static str, Option<PathBuf>)>,
    /// an automatic sync asked for while the user paused the background work: starts once they resume
    sync_deferred: Option<(&'static str, Option<PathBuf>)>,
    /// the search vectors were paused alone at the last look
    vectors_paused: bool,
    pub lr_window: bool,
    /// the window "Capture-One-Katalog übernehmen" (`foreign_ui_catalog.rs`)
    pub foreign_catalog: Option<crate::foreign_ui_catalog::Window>,
    /// the notice band of foreign labels (`foreign_ui_banner.rs`)
    pub foreign_band: crate::foreign_ui_banner::Band,
    /// state of the Lightroom dialog (catalog, last import, last handover) – read when opening and after each run
    lr_state: Option<crate::lightroom_state::LrState>,
    /// "Prüfen" of the Lightroom dialog: (catalog, state of the read-only check)
    lr_check: Arc<Mutex<Option<(PathBuf, crate::lightroom_state::Check)>>>,
    /// the last Lightroom run could not read this catalog (catalog, error)
    lr_failed: Option<(PathBuf, String)>,
    /// catalog of the Lightroom run going on (for its error)
    lr_job_catalog: Option<PathBuf>,
    /// catalogs found in Lightroom's folder (`None` while still looking), looked for once
    lr_found: Arc<Mutex<Option<Vec<PathBuf>>>>,
    lr_search_started: bool,
    /// Lightroom has the catalog open (catalog, open, looked at)
    lr_in_use: Option<(PathBuf, bool, sysdirs::clock::Instant)>,
    /// collection set the catalog's collections go into (`None`: not set yet, the catalog's name)
    lr_set_name: Option<String>,
    /// confirmation "Rebuild library?" open
    rebuild_confirm: bool,
    /// confirmation "remove missing entries?" ("Missing photos" view) and result of the background run
    missing_confirm: bool,
    missing_result: Arc<Mutex<Option<Result<usize, String>>>>,
    /// quick collection: image IDs (the display updates immediately, the database follows in the background)
    quick: HashSet<i64>,
    /// ID of the quick collection in the database, if already created (only for hiding it in "Collections")
    quick_id: Option<i64>,
    quick_query: QuickQuery,
    quick_tx: Option<std::sync::mpsc::Sender<QuickJob>>,
    /// jobs not yet written
    quick_pending: Arc<std::sync::atomic::AtomicUsize>,
    /// feedback from the writer: (new collection created, error text)
    quick_feedback_queue: Arc<Mutex<Vec<(bool, Option<String>)>>>,
    /// to wake up the UI when the writer is done
    quick_ctx: Option<egui::Context>,
    /// exposure compensation of the files, read on a helper thread (Info, info bar; issue #13)
    pub(crate) exposure_comp: crate::exposure_comp::ExposureComp,
    /// fields of METADATEN read from the active photo's file (`file_meta.rs`)
    file_meta: crate::file_meta::FileMetaCache,
    /// the row of METADATEN being edited (`library_text_edit.rs`)
    text_edit: Option<library_text_edit::TextEdit>,
    /// counts the texts written (the comparison of a multiple selection is made again)
    text_generation: u64,
    /// keywords of the viewed photo shown in INFO (view_folder_meta.rs)
    viewed_shown: view_folder_meta::Shown,
    /// test hook of the text fields: edit done, undo done
    text_test_done: (bool, bool),
    /// "Metadaten kopieren … / einfügen": dialog and copied metadata (metadata_copy_ui.rs)
    meta_copy: metadata_copy_ui::State,
    /// "Umbenennen …" of several photos (batch_rename_ui.rs)
    batch_rename: Option<batch_rename_ui::Batch>,
    /// other write operations of the UI (copy, faces, keywords, move …) in the background
    db_writer: crate::library_writer::Writer,
    report: Option<serde_json::Value>,
    /// measurement: grid duration per frame (ms, moving average)
    pub raster_ms: f64,
    pub start_ms: f64,
    /// file whose large preview was last requested (single image)
    large_requested: Option<i64>,
    /// the photo under the pointer in this pass, set by the grid and the filmstrip, taken by the second window
    pub under_pointer: Option<i64>,
    /// texture held by the second window: an edit makes a new one instead of writing into it
    pub held_texture: Option<egui::TextureId>,
    /// stored large versions being read for [`LibraryView::stored_version`] (files, jobs handed to the generator)
    stored_requested: Vec<(i64, preview::Job)>,
    /// regenerating previews in the background (cleanup running)
    preview_cleanup: Arc<AtomicBool>,
    /// creation time (measurement of the grid previews)
    opened_at: sysdirs::clock::Instant,
    grid_y: f32,
    /// direction the grid is scrolling in (1 down, -1 up, 0 still or jumped): thumbnails are requested from the
    /// leading edge on
    scroll_dir: i8,
    /// last frame the grid moved (the direction counts a moment longer: inertia and set positions skip frames)
    scroll_moved: Option<sysdirs::clock::Instant>,
    grid_remembered: Option<GridState>,
    grid_back_y: Option<f32>,
    /// back from single image view: keep this photo at the same height on screen for a few frames,
    /// even if the layout or the list settles only after the first frame (image, distance from the top, frames left)
    grid_anchor: Option<(i64, f32, u8)>,
    /// the filters the list shown was made with (library_filter_place.rs)
    filter_mark: Option<library_filter_place::Mark>,
    /// row table of the grid (grid_rows.rs), rebuilt when the list, columns or cell size change
    grid_rows: crate::grid_rows::Cached,
    /// jump bar in place of the grid's scroll bar (grid_jump_bar.rs) and the offset it asked for
    jump_bar: crate::grid_jump_bar::JumpBar,
    jump_scroll: Option<f32>,
    /// group dividers in the grid (rows of the row table, groups of the jump bar; key `dividers`)
    pub(super) group_dividers: bool,
    /// the story band above the bottom bar (grid_story_band.rs, menu "Raster")
    pub(super) story_band: bool,
    story: grid_story_band::Band,
    /// test hook `gridmenu=1` (after "Alle Fotos") or `=2` (at once): open the "Raster" menu once (`library_grid_menu.rs`)
    grid_menu_test: u8,
    /// counts every new `visible` list (the jump bar rebuilds its groups on a change)
    visible_gen: u64,
    /// row pitch (cell height plus spacing) of the last drawn grid frame
    grid_cell: f32,
    /// visible height of the grid in the last drawn frame
    grid_view_h: f32,
    /// source changed: grid back to the top without scrolling (unless it should show a specific photo)
    grid_top: bool,
    /// counts source changes; the filmstrip then also jumps to the start
    pub source_nr: u64,
    /// test aid scrolling: start, frames, longest frame (ms)
    measurement: Option<(sysdirs::clock::Instant, u64, f64)>,
    /// test aid GRAINEO_GRID_SCROLL_TEST: scrolling at a fixed speed with measurement
    scroll_test: Option<crate::grid_scroll_test::ScrollTest>,
    /// test aid GRAINEO_GRID_BENCH: scrolling and jumping program with per-frame measurement (grid_bench.rs)
    grid_bench: Option<crate::grid_bench::GridBench>,
    // Milestone 3
    dup: Arc<Mutex<Option<Vec<library::duplicates::Group>>>>,
    dup_running: bool,
    dup_order: HashMap<i64, (usize, usize)>,
    kw_input: String,
    /// extra details read from the opened file (Develop): exposure program, focus, colour mode, sensor … – shown in the
    /// Info panel below the metadata (image ID, rows)
    pub(crate) file_details: Option<(i64, Vec<(String, String)>)>,
    /// chosen suggestion below the keyword field (0 = none, n = n-th)
    kw_pick: usize,
    kw_sets: Vec<(String, Vec<String>)>,
    /// dialog "Save keyword set": name, keywords
    kw_set_dialog: Option<(String, Vec<String>)>,
    kw_set: usize,
    dialog: Option<Dialog>,
    /// result of a running time correction (background)
    time_result: Arc<Mutex<Option<Result<library::time_correction::Report, String>>>>,
    watcher: Option<library::watch::Watcher>,
    overwritten: crate::overwritten_files::OverwrittenFiles,
    watched: Vec<PathBuf>,
    last_auto_sync: Option<sysdirs::clock::Instant>,
    changed_since: Option<sysdirs::clock::Instant>,
    /// root folders with changes since `changed_since` (FSEvents); `None` in it: unknown where → all
    changed_roots: HashSet<Option<PathBuf>>,
    /// last check whether the daily full sync is due
    full_checked: Option<sysdirs::clock::Instant>,
    last_round: sysdirs::clock::Instant,
    net_round: sysdirs::clock::Instant,
    reachable: HashMap<i64, bool>,
    /// root folders the last sync found unreachable (see [`sync_changed_nothing`] and the mount check in `maintenance`)
    offline_roots: HashSet<i64>,
    /// volume answers (`path_check`, never waited for) the folder tree was built with: a changed answer rebuilds it
    tree_volumes: Vec<(PathBuf, Option<bool>)>,
    /// the one import session, shared by the import tray and the import window (`import_session.rs`)
    import: import_ui::ImportSession,
    /// the import service: queue, runs, results (`import_status.rs`)
    import_status: import_ui::ImportStatus,
    /// the lasting list of imports in the import tray (`import_runs_ui.rs`)
    import_runs: import_ui::RunsCache,
    /// the inserted memory cards and what is new on them (`import_watch.rs`)
    import_watch: import_ui::ImportWatch,
    /// the photos of `Source::ExportState`
    export_state_set: HashSet<i64>,
    backup_status: Arc<Mutex<Option<String>>>,
    // semantic search
    semantic: Arc<Mutex<Option<Result<Arc<SemState>, String>>>>,
    sem_loading: bool,
    /// test the search chain once more as soon as the model is loaded again (after a healing step)
    selftest_recheck: bool,
    /// the last load of model and vectors failed: reason and time (tried again after [`SEM_RETRY`])
    sem_failed: Option<(String, sysdirs::clock::Instant)>,
    /// file → rank in the semantic list (for the current query)
    sem_rank: HashMap<i64, usize>,
    sem_for: String,
    /// strictness for which `sem_rank` was built
    sem_applied: f32,
    sem_ms: f64,
    /// start of the "Similar in meaning" part in `visible`
    sem_from: Option<usize>,
    /// relevance values and strictness of the semantic part (semantic_ui.rs)
    sem_view: crate::semantic_ui::View,
    vector_job: Arc<AtomicBool>,
    vector_round: Option<sysdirs::clock::Instant>,
    /// "Neu berechnen" was clicked: the next vector round runs even if the quiet background round is off
    vector_forced: bool,
    /// photos in the library at the last vector round: new ones start the next round at once, not after 10 minutes
    vector_photos: usize,
    /// `library::search_model::round` at the last check (stage switched: reload the search state)
    search_model_round: u64,
    /// `library::semantic::text_model_round` at the last check (switching the text model)
    text_model_round: u64,
    /// "Not in catalog": search, display, add
    not_in_catalog: not_in_catalog_ui::NotInCatalogState,
    /// "Move to …" for folders (target, confirmation, progress)
    move_folder: crate::move_folder_ui::MoveFolder,
    relink: crate::relink_ui::Relink,
}

/// Loaded models and vectors of the semantic search.
pub struct SemState {
    // encoder of the active search model stage (library::search_model, Settings → Search)
    pub(crate) enc: library::search_model::QueryEncoder,
    pub(crate) image: Vectors,
    pub(crate) text: Option<Vectors>,
    /// photos with a usable vector of the stage when it was loaded (`None`: the library could not be counted)
    pub(crate) coverage: Option<library::search_health::Coverage>,
    /// concept bank of the relevance values, built with the first query (`library::semantic_anchor`)
    pub(crate) anchors: std::sync::OnceLock<library::semantic_anchor::Anchors>,
}

/// "Import from Lightroom …" (settings): opens the Lightroom dialog in the next frame.
static LIGHTROOM_REQUEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn request_lightroom() {
    LIGHTROOM_REQUEST.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// File → "Aus Capture One importieren …": opens the Capture One catalog window in the next frame.
static CAPTURE_ONE_REQUEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn request_capture_one() {
    CAPTURE_ONE_REQUEST.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Maintenance from the settings (Library → Maintenance): "pruefen" (check the library) or "neuaufbau"
/// (asks first); runs in the library view in the next frame.
static MAINTENANCE_REQUEST: Mutex<Option<&'static str>> = Mutex::new(None);

pub fn request_maintenance(kind: &'static str) {
    *MAINTENANCE_REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(kind);
}

/// Small windows of the library.
enum Dialog {
    Rename { file: i64, name: String },
    /// Correct capture time: files, capture time of the active photo, kind (0 set to time, 1 hours,
    /// 2 restore), input of the correct time, hours
    /// `files`: the files to correct (with the camera JPEGs of RAW+JPEG stacks), `photos`: how many photos that is
    Time { files: Vec<i64>, photos: usize, reference: Option<String>, kind: u8, input: String, hours: i32 },
    RenameFolder { folder: i64, name: String },
    Error(String),
    /// Completion of an operation (e.g. import) in a dialog instead of a notice: status light, summary, further
    /// lines (visible), details (collapsed)
    Outcome { title: String, verdict: crate::dialog::Verdict, summary: String, rows: Vec<String>, details: Vec<String> },
    /// "Metadaten neu einlesen": sidecars lie beside some photos – take over rating, label, keywords too? (`take`)
    Reread { files: Vec<i64>, photos: usize, sidecars: usize, take: bool, source: library::meta_source::MetaSource },
}


/// Last component of a path for messages.
fn file_name(p: &std::path::Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Load the library in the UI thread for the whole run: test hooks that need the rows at once (filters, image number,
/// selection; in a test run also a folder or file on the command line).
fn foreground_start() -> bool {
    ["GRAINEO_LIBRARY_TEST", "GRAINEO_IMAGE", "GRAINEO_SELECTION"].iter().any(|k| std::env::var_os(k).is_some())
        || (started_with_path() && engine::env::var_os("GRAINEO_DATA_DIR").is_some())
}

/// Started with a folder or file (Explorer menu "Mit graineo ansehen", "Öffnen mit", command line): only the first
/// load happens before the first frame, so the path finds its rows. Everything after it stays in the background as in
/// every other start – before, the whole run loaded in the UI thread, including the new look into a viewed folder
/// each time the window got the focus back.
fn started_with_path() -> bool {
    std::env::args().nth(1).is_some_and(|a| !a.starts_with("-psn"))
}

/// `v` (indices into `rows`) in the order "newest first, without date at the end; same time by name, original before
/// its copies" – if `v` is in the opposite order of the capture times (as `Db::rows` delivers): the groups of equal
/// capture time are turned round, their inside stays. `None`: not in that order (sort instead).
fn newest_first(rows: &[Row], v: &[usize]) -> Option<Vec<usize>> {
    let oldest_first = |a: &Row, b: &Row| a.cmp_capture(b).then_with(|| a.name.cmp(&b.name)).then_with(|| a.copy.is_some().cmp(&b.copy.is_some())).is_le();
    if !v.windows(2).all(|w| oldest_first(&rows[w[0]], &rows[w[1]])) {
        return None;
    }
    let dated = v.iter().take_while(|&&i| rows[i].capture.is_some()).count();
    let mut out = Vec::with_capacity(v.len());
    let mut end = dated;
    while end > 0 {
        let last = &rows[v[end - 1]];
        let mut start = end - 1;
        while start > 0 && rows[v[start - 1]].cmp_capture(last).is_eq() {
            start -= 1;
        }
        out.extend_from_slice(&v[start..end]);
        end = start;
    }
    out.extend_from_slice(&v[dated..]);
    Some(out)
}

/// Order of the thumbnail requests of the grid (the workers take them in this order): still, the visible tiles top
/// to bottom, then the rows after and before them; while scrolling, the leading edge first (down: from the last row
/// after the view upwards, up: from the row before the view downwards). When the workers fall behind (a slow disk, a
/// busy Mac), top-first kept them loading the tiles about to leave the view: the screen stayed empty for seconds
/// although thumbnails kept arriving.
fn request_order(scroll_dir: i8, shown: &[usize], after: &[usize], before: &[usize]) -> Vec<usize> {
    match scroll_dir {
        1 => after.iter().rev().chain(shown.iter().rev()).chain(before.iter().rev()).copied().collect(),
        -1 => before.iter().chain(shown).chain(after).copied().collect(),
        _ => shown.iter().chain(after).chain(before).copied().collect(),
    }
}

/// Path of a row's file.
fn row_path(folder_paths: &HashMap<i64, String>, z: &Row) -> String {
    format!("{}{}", folder_paths.get(&z.folder).map(String::as_str).unwrap_or(""), z.name)
}

/// `row_path` (any separators) names the file whose [`library::path_key`] is `target_key`.
fn same_photo_path(row_path: &str, target_key: &str) -> bool {
    library::path_key(row_path) == target_key
}

/// Preview key of a row (path, size, time).
fn row_key(folder_paths: &HashMap<i64, String>, z: &Row) -> u64 {
    preview::cache_key(&row_path(folder_paths, z), z.size.unwrap_or(0), z.mtime.unwrap_or(0))
}

/// Test aid `GRAINEO_RELOAD_TEST=<seconds>` (only with `GRAINEO_DATA_DIR`): re-read the library every n seconds, like the
/// interim reloads during a sync – for measuring frame times.
fn reload_test_due() -> bool {
    static EVERY: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    static LAST: Mutex<Option<sysdirs::clock::Instant>> = Mutex::new(None);
    let every = EVERY.get_or_init(|| {
        engine::env::var_os("GRAINEO_DATA_DIR")?;
        engine::env::var("GRAINEO_RELOAD_TEST").ok()?.parse::<f64>().ok().filter(|s| *s > 0.0)
    });
    let Some(every) = every else { return false };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = sysdirs::clock::Instant::now();
    match *last {
        Some(t) if (now - t).as_secs_f64() < *every => false,
        None => {
            *last = Some(now);
            false
        }
        _ => {
            *last = Some(now);
            engine::log("reload test: re-reading library");
            true
        }
    }
}

/// The files "Verschieben nach …" moves out of the selection `(file, is a merged photo without a file)`, and how many
/// merged photos are left out.
fn move_selection(rows: &[(i64, bool)]) -> (Vec<i64>, usize) {
    (rows.iter().filter(|r| !r.1).map(|r| r.0).collect(), rows.iter().filter(|r| r.1).count())
}

impl LibraryView {
    pub fn new(ctx: &egui::Context) -> Self {
        let t = sysdirs::clock::Instant::now();
        // one-time: English file and folder names (old location → new location)
        let catalog = library::db::CATALOG;
        if catalog {
            for m in library::migrate() {
                engine::log(&format!("umbenannt: {m}"));
            }
        }
        let mut b = Self {
            export_requested: false,
            grid_requested: None,
            db: None,
            writer: crate::rating::Writer::new(catalog.then(library::db_path)),
            rating_undo: Vec::new(),
            rating_at: Vec::new(),
            moves: Vec::new(),
            photo_copy: Default::default(),
            last_was_rating: false,
            stack: library::settings::value("rawJpegStacks").as_bool().unwrap_or(true),
            file_type_counts: [0; 4],
            kind: library::settings::value("libraryKind").as_u64().map_or(0, |v| v.min(2) as u8),
            error: None,
            rows: Arc::new(Vec::new()),
            people_return: None,
            index: HashMap::new(),
            folder_paths: Arc::new(HashMap::new()),
            roots: Vec::new(),
            folder: Vec::new(),
            nodes: Vec::new(),
            root_rows: Vec::new(),
            volumes: Vec::new(),
            pending_reveal: None,
            selections: HashSet::new(),
            whole: Default::default(),
            held: Default::default(),
            open_folders: HashSet::new(),
            date_tree: Vec::new(),
            without_date: 0,
            open_dates: HashSet::new(),
            collections: Vec::new(),
            collection_tree: Default::default(),
            open_collections: HashSet::new(),
            open_collections_saved: None,
            collection_drag: Default::default(),
            collection_exchange: Default::default(),
            file_drop_pass: 0,
            keywords: Vec::new(),
            last_run: None,
            collection_pairs: HashMap::new(),
            catalog_counts: None,
            source: Source::All,
            source_ids: None,
            filter: Filter::default(),
            query_for: None,
            search_catalog_used: true,
            search_catalog_missing: false,
            query: search::Query::default(),
            query_matches: None,
            search_time_ms: 0.0,
            facets: None,
            facets_job: None,
            // the filter block starts closed; the remembered state wins
            columns_open: false,
            lights_keep: None,
            search_in_source: false,
            people_status: Arc::new(Mutex::new(String::new())),
            people_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            people_started: false,
            face_model_notice: false,
            face_model_later: false,
            review_n: 0,
            suggestion_n: 0,
            review_checked: None,
            people_stale: false,
            people_counts: Arc::default(),
            people_work: Arc::default(),
            people_active: Arc::default(),
            people_ended: Arc::default(),
            people_waiting_since: None,
            people_follow: false,
            people_counting: Arc::default(),
            pending_sidecars: 0,
            pending_checked: None,
            people_not_before: None,
            sort_order: SortOrder::CaptureTime,
            field_sort: Default::default(),
            view_sort_chosen: false,
            time_chosen_in_collection: false,
            sort_reversed: false,
            remembered_view: None,
            facets_startup: None,
            facets_texts: Default::default(),
            my_filters: Default::default(),
            centre_width: f32::INFINITY,
            list_version: 0,
            list_fingerprint: 0,
            source_total: 0,
            scroll_to_folder: None,
            remembered_active: None,
            viewed: None,
            viewed_listing: None,
            view_list_now: false,
            view_tree: None,
            view_lib: Default::default(),
            view_exif: Default::default(),
            stay: Default::default(),
            smart_rule: None,
            smart_counts: Default::default(),
            suggestion: 0,
            search_job: Default::default(),
            motion: Default::default(),
            suggest: Default::default(),
            vectors: Arc::new(Mutex::new(None)),
            vectors_running: false,
            similar_order: HashMap::new(),
            best: Default::default(),
            similar_state: None,
            content_ideas: Default::default(),
            meta_comparison: None,
            #[cfg(test)]
            last_stored: None,
            similar_result: Arc::new(Mutex::new(None)),
            visible: Vec::new(),
            visible_before: None,
            loader: Default::default(),
            row_keys: Vec::new(),
            interim_loaded: None,
            resort_gate: Default::default(),
            index_was_missing: false,
            refilter: true,
            cameras: Vec::new(),
            formats: Vec::new(),
            years: BTreeMap::new(),
            selection: HashSet::new(),
            turn_request: None,
            ops: 0,
            turned: Default::default(),
            sel_ext: None,
            band: None,
            band_scroll: None,
            band_test: None,
            #[cfg(test)]
            test_cells: Vec::new(),
            on_screen: Vec::new(),
            nothing_selected: false,
            can_paste: false,
            manage: Default::default(),
            pairs: Default::default(),
            special_bar: None,
            dupes: Default::default(),
            series: Default::default(),
            pair: Default::default(),
            reorder: Default::default(),
            compare: None,
            compare_request: None,
            compare_requested: Vec::new(),
            compare_hints: HashMap::new(),
            manage_message: None,
            picking: None,
            merges: Default::default(),
            merges_read: 0,
            merge_search: Default::default(),
            guest: None,
            guest_y: None,
            queued_folders: Vec::new(),
            queued_notice: None,
            active: None,
            loupe: false,
            cell_size: 180.0,
            columns: 1,
            to_active: false,
            jump_request: false,
            active_settle: 0,
            generator: None,
            textures: HashMap::new(),
            stored_small: Vec::new(),
            small_asked: None,
            full_small: Vec::new(),
            clock_before: 0,
            texture_room: (crate::texture_budget::total(), false),
            clock: 0,
            requested: Vec::new(),
            renewed: HashSet::new(),
            preview_failed: HashSet::new(),
            web_fail: Default::default(),
            reassigned: HashMap::new(),
            queue: Vec::new(),
            meta_pending: Vec::new(),
            meta_writing: false,
            stand_in_previews: HashSet::new(),
            background_set: false,
            background_protection: 0,
            zoom100: false,
            pan: egui::Vec2::ZERO,
            work: Arc::new(Mutex::new(Work::default())),
            job_stop: Arc::default(),
            pending_job: None,
            sync_deferred: None,
            vectors_paused: false,
            lr_window: false,
            foreign_catalog: None,
            foreign_band: Default::default(),
            lr_state: None,
            lr_check: Arc::new(Mutex::new(None)),
            lr_failed: None,
            lr_job_catalog: None,
            lr_found: Arc::new(Mutex::new(None)),
            lr_search_started: false,
            lr_in_use: None,
            lr_set_name: None,
            rebuild_confirm: false,
            missing_confirm: false,
            missing_result: Arc::new(Mutex::new(None)),
            quick: HashSet::new(),
            quick_id: None,
            quick_query: QuickQuery::Off,
            quick_tx: None,
            quick_pending: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            quick_feedback_queue: Arc::new(Mutex::new(Vec::new())),
            quick_ctx: None,
            db_writer: Default::default(),
            report: None,
            raster_ms: 0.0,
            start_ms: 0.0,
            large_requested: None,
            under_pointer: None,
            held_texture: None,
            stored_requested: Vec::new(),
            preview_cleanup: Arc::new(AtomicBool::new(false)),
            opened_at: sysdirs::clock::Instant::now(),
            grid_y: 0.0,
            scroll_dir: 0,
            scroll_moved: None,
            grid_remembered: None,
            grid_back_y: None,
            grid_anchor: None,
            filter_mark: None,
            grid_rows: Default::default(),
            jump_bar: Default::default(),
            jump_scroll: None,
            group_dividers: true,
            story_band: false,
            story: Default::default(),
            grid_menu_test: 0,
            visible_gen: 0,
            grid_cell: 0.0,
            grid_view_h: 0.0,
            grid_top: false,
            source_nr: 0,
            measurement: None,
            scroll_test: crate::grid_scroll_test::ScrollTest::from_env(),
            grid_bench: crate::grid_bench::GridBench::from_env(),
            dup: Arc::new(Mutex::new(None)),
            dup_running: false,
            dup_order: HashMap::new(),
            kw_input: String::new(),
            exposure_comp: Default::default(),
            file_meta: Default::default(),
            text_edit: None,
            text_generation: 0,
            viewed_shown: Default::default(),
            text_test_done: (false, false),
            meta_copy: Default::default(),
            batch_rename: None,
            file_details: None,
            kw_pick: 0,
            kw_sets: load_kw_sets(),
            kw_set_dialog: None,
            kw_set: 0,
            dialog: None,
            time_result: Arc::new(Mutex::new(None)),
            watcher: None,
            overwritten: Default::default(),
            watched: Vec::new(),
            last_auto_sync: None,
            changed_since: None,
            changed_roots: HashSet::new(),
            full_checked: None,
            last_round: sysdirs::clock::Instant::now(),
            net_round: sysdirs::clock::Instant::now(),
            reachable: HashMap::new(),
            offline_roots: HashSet::new(),
            tree_volumes: Vec::new(),
            import: Default::default(),
            import_status: Default::default(),
            import_runs: Default::default(),
            import_watch: Default::default(),
            export_state_set: HashSet::new(),
            backup_status: Arc::new(Mutex::new(None)),
            semantic: Arc::new(Mutex::new(None)),
            sem_loading: false,
            selftest_recheck: false,
            sem_failed: None,
            sem_rank: HashMap::new(),
            sem_for: String::new(),
            sem_applied: -1.0,
            sem_ms: 0.0,
            sem_from: None,
            sem_view: crate::semantic_ui::View::new(),
            vector_job: Arc::new(AtomicBool::new(false)),
            vector_round: None,
            vector_forced: false,
            vector_photos: 0,
            search_model_round: u64::MAX,
            text_model_round: library::semantic::text_model_round(),
            not_in_catalog: Default::default(),
            move_folder: Default::default(),
            relink: Default::default(),
        };
        // folder and file moves interrupted at the last run: finish or revert them in the background; the first sync
        // waits for it
        // Without the catalogue the view only shows folders ("Ordner ansehen"): no database, nothing to resume.
        if catalog {
            crate::move_folder_ui::resume_at_start();
            // reports, finished move journals, film data of older versions: cut in the background
            crate::housekeeping_start::start();
            match Db::standard() {
                Ok(db) => {
                    // the cache at a chosen place must belong to this library (`cache_location::set_library_id`)
                    library::cache_location::set_library_id(&library::library_uid(&db));
                    b.db = Some(db)
                }
                Err(e) => b.error = Some(crate::trf!("Bibliothek nicht zu öffnen: {e}", e = e)),
            }
        }
        // restore from a backup carried out at this start (see `library::backup::apply_pending_restore`)
        if let Some(r) = library::backup::take_restore_message() {
            let (verdict, summary) = match r {
                Ok(r) => (
                    crate::dialog::Verdict::Green,
                    match &r.kept {
                        // file names only: both lie in the data folder or the backup folder, full paths fill the dialog
                        Some(k) => crate::trf!("{n} Fotos aus {a} wiederhergestellt; die bisherige Bibliothek liegt als {b}", n = r.images, a = file_name(&r.backup), b = file_name(k)),
                        None => crate::trf!("{n} Fotos aus {a} wiederhergestellt", n = r.images, a = file_name(&r.backup)),
                    },
                ),
                Err(e) => (crate::dialog::Verdict::Yellow, crate::trf!("Nicht wiederhergestellt, die Bibliothek ist unverändert: {e}", e = e)),
            };
            b.dialog = Some(Dialog::Outcome { title: crate::tr("Bibliothek wiederherstellen").to_string(), verdict, summary, rows: Vec::new(), details: Vec::new() });
        }
        b.quick_ctx = Some(ctx.clone());
        b.loader.foreground = cfg!(test) || foreground_start();
        let c = ctx.clone();
        let cache = Arc::new(Cache::standard());
        crate::prefs::register_previews(cache.clone());
        // the chosen place of the cache: looked at every 10 s without blocking the interface
        {
            let c = ctx.clone();
            library::cache_location::spawn_watch(move || c.request_repaint());
        }
        // offline copies of RAWs show the development (standard development for unedited photos), not the camera JPEG
        preview::set_developer(Box::new(|path, level| {
            let t = sysdirs::clock::Instant::now();
            let (r, tm) = crate::large_preview::render_offline_timed(path, level);
            match &r {
                Ok(img) => engine::log(&format!(
                    "offline copy {}: {}×{} in {:.1} s (waited {:.1} s for paging/opening, read {:.1} s, developed {:.1} s)",
                    path.display(),
                    img.width(),
                    img.height(),
                    t.elapsed().as_secs_f32(),
                    tm.waited,
                    tm.open,
                    tm.develop
                )),
                Err(e) => engine::log(&format!("offline copy {}: {e}", path.display())),
            }
            r
        }));
        // 4 threads: an offline copy in the background occupies one for its whole development (two while idle), the
        // others decode visible tiles and the large previews ahead while paging
        let wake: Box<dyn Fn(bool) + Send + Sync> = Box::new(move |visible| if visible { c.request_repaint() } else { c.request_repaint_after(std::time::Duration::from_secs(1)) });
        // the browser's interface worker has no threads: the engine reads the previews (`Job::PreviewLoad`)
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        let generator = Generator::with_maker(cache, std::sync::Arc::new(crate::preview_maker::EngineMaker), wake);
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        let generator = Generator::new(cache, 4, wake);
        b.generator = Some(generator);
        // the window shows at once; the rows follow from the background (test runs and a path on the command line:
        // right away)
        if b.loader.foreground || started_with_path() {
            b.reload_now();
        } else {
            b.reload();
        }
        engine::log(&format!("library: opened in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0));
        b
    }

    /// After the first load: last source and active photo, test filters, sync or search index in the background.
    fn after_first_load(&mut self) {
        let Some(ctx) = self.quick_ctx.clone() else { return };
        self.restore_open_collections();
        self.restore_source();
        self.restore_view();
        self.test_filter(&ctx);
        self.start_ms = self.opened_at.elapsed().as_secs_f64() * 1000.0;
        engine::log(&format!("library: {} images ready after {:.0} ms", self.rows.len(), self.start_ms));
        if let Some(cache) = self.generator.as_ref().map(|g| g.cache().clone()) {
            crate::series_job::start(cache);
        }
        // merged photos (HDR) an older version marked missing show again at once, not only after the next sync
        // (asked with a read first: nothing is written when there is nothing to repair)
        if self.db.as_ref().is_some_and(|d| library::merge::needs_repair(&d.conn)) {
            self.in_background_bulk(
                |db| library::merge::repair(db),
                |b, _, r| {
                    if let Ok(n @ 1..) = r {
                        engine::log(&format!("library: {n} merged photos set back to virtual"));
                        b.reload();
                    }
                },
            );
        }
        // the upkeep thread (post-processing in short pieces, `library::upkeep`) runs from now on
        crate::upkeep::start(&ctx);
        // sync with the disk at startup (read-only, ~0.5 s), the result reloads silently
        // without a search index (first version 2): AI data, capture dates and index in the background
        let without_index = self.db.as_ref().is_some_and(|d| d.info("search_index").is_none());
        INDEX_MISSING.store(without_index && !self.rows.is_empty(), Ordering::Relaxed);
        if self.db.is_some() && !self.rows.is_empty() && without_index {
            self.start_job(&ctx, "index", None);
        } else if self.db.is_some() && !self.rows.is_empty() && engine::env::var_os("GRAINEO_LIBRARY_NO_SYNC").is_none() {
            self.start_job(&ctx, "sync", None);
        }
    }

    /// Test aid `GRAINEO_LIBRARY_TEST="source=all;search=beach;columns=1;lens=EF20-35mm f/2.8L;aperture=1-4;folder=2024/;collection=Name;cell=240;active=12;sort=stars;loupe=1;quick=1;select=1+2;compare=1"`.
    fn test_filter(&mut self, ctx: &egui::Context) {
        let Ok(spec) = engine::env::var("GRAINEO_LIBRARY_TEST") else { return };
        // photos of a folder opened from the command line: picked once that folder is shown (`view_open`)
        if self.view_tree.is_none() && started_with_path() && (spec.contains("pick=") || spec.contains("onlynew=") || spec.contains("filetype=")) {
            *VIEW_TEST_PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(spec);
            return;
        }
        self.test_filter_spec(ctx, &spec);
    }

    /// The test aid of a folder opened from the command line, once it is shown.
    pub(super) fn view_test_pending(&mut self) {
        let Some(spec) = VIEW_TEST_PENDING.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let Some(ctx) = self.quick_ctx.clone() else { return };
        self.test_filter_spec(&ctx, &spec);
    }

    fn test_filter_spec(&mut self, ctx: &egui::Context, spec: &str) {
        for part in spec.split(';') {
            let Some((k, v)) = part.split_once('=') else { continue };
            if self.my_filters_test(k.trim(), v) {
                continue;
            }
            match k.trim() {
                "search" | "text" => {
                    self.filter.text = v.to_string();
                    self.search_job.sync_next = true;
                }
                // Focus in the search field (suggestion list for screenshots)
                "focus" => search_suggest::TEST_FOCUS.store(v == "1", Ordering::Relaxed),
                "picked" => self.filter.flags = FLAG_PICKED,
                // quick filters for screenshots of the filter block (1.7): flags=picked,none,rejected; stars=3;
                // labels=1,3; hdr=1
                "flags" => {
                    for f in v.split(',') {
                        self.filter.flags |= match f.trim() { "picked" => FLAG_PICKED, "none" => FLAG_NONE, "rejected" => FLAG_REJECTED, _ => 0 };
                    }
                }
                "stars" => self.filter.stars_min = v.parse().unwrap_or(0).min(5),
                "labels" => {
                    for l in v.split(',').filter_map(|l| l.trim().parse::<u8>().ok()).filter(|l| (1..=5).contains(l)) {
                        self.filter.labels |= 1 << l;
                    }
                }
                "hdr" | "focusstack" => {
                    let bit = if k.trim() == "hdr" { MERGED_HDR } else { MERGED_FOCUS };
                    self.filter.merged = if v == "1" { self.filter.merged | bit } else { self.filter.merged & !bit };
                }
                "filetype" => self.filter.file_type = file_type_parse(v),
                // "+" in FOLDERS as a click (with GRAINEO_FILE_DIALOG_RESULT the chosen folder; large-tree measurements)
                "addfolder" if v == "1" => crate::file_dialog::folder(ctx, library_views::ADD_FOLDER, |d| d),
                "kind" => self.kind = v.parse().unwrap_or(0).min(2),
                "date" => {
                    for n in [4, 7] {
                        if v.len() >= n {
                            self.open_dates.insert(v[..n].to_string());
                        }
                    }
                    self.set_source(Source::Date(v.to_string()));
                }
                "cell" => self.cell_size = v.parse::<f32>().ok().filter(|c| c.is_finite()).map_or(self.cell_size, |c| c.clamp(CELL_MIN, CELL_MAX)),
                "source" if v == "all" => self.set_source(Source::All),
                // the overview "Nicht in der Bibliothek", as a click on its row (count and list side by side)
                "source" if v == "notincat" => {
                    self.set_source(Source::NotInCatalog);
                    self.not_in_catalog.trigger_research();
                }
                "columns" => self.columns_open = v == "1",
                // the sort menu of the filter block open / the chooser "Weiteres Feld …" with a search (1.9.1)
                "sortmenu" => self.field_sort.open_menu = v == "1",
                "gridmenu" => self.grid_menu_test = v.parse().unwrap_or(0),
                "sortpick" => self.open_sort_picker(v),
                "sort" => {
                    self.choose_sort(SortOrder::from_key(v).unwrap_or(SortOrder::CaptureTime));
                    if let SortOrder::Field(id) = self.sort_order {
                        self.sort_by_field(id);
                    }
                }
                "lens" | "camera" | "place" | "country" | "region" | "city" => {
                    let k = ["camera", "lens", "place", "country", "region", "city"].iter().position(|x| *x == k).map_or(0, |i| [0, 1, 13, 14, 15, 16][i]);
                    self.facets_now();
                    if let Some(f) = &mut self.facets {
                        f.choose_name(k, v);
                    }
                    self.columns_open = true;
                }
                "aperture" | "focal" | "iso" => {
                    let r = ["aperture", "focal", "iso"].iter().position(|x| *x == k).unwrap_or(0);
                    self.facets_now();
                    if let (Some(f), Some((a, e))) = (&mut self.facets, v.split_once('-')) {
                        f.choose_range(&self.rows, r, a.parse().unwrap_or(1.0), e.parse().unwrap_or(32.0));
                    }
                    self.columns_open = true;
                }
                "folder" => {
                    if let Some(o) = self.folder.iter().find(|o| o.path == v) {
                        let (s, p) = (o.root, o.path.clone());
                        let mut q = String::new();
                        for t in p.split('/').filter(|t| !t.is_empty()) {
                            self.open_folders.insert((s, q.clone()));
                            q.push_str(t);
                            q.push('/');
                        }
                        self.set_source(Source::Folder(s, p));
                    }
                }
                "collection" => {
                    if let Some(x) = self.collections.iter().find(|x| x.name == v).cloned() {
                        self.open_parents_of(x.id);
                        self.set_source(if x.kind == 2 { Source::Smart(x.id) } else { Source::Collection(x.id) });
                    }
                }
                // all sets open (screenshots of the order)
                "open_collections" if v == "all" => {
                    self.open_collections.extend(self.collections.iter().filter(|c| c.kind == 1).map(|c| c.id));
                }
                // a drag held still for screenshots: "drag=Source>Target:0.5" (names; 0.5 = middle of the target row)
                "drag" => self.collection_drag.test = collection_drag::test_drag(&self.collections, v),
                "active" => {
                    self.apply_filter();
                    if let Some(&i) = v.parse::<usize>().ok().and_then(|n| self.visible.get(n)) {
                        self.active = Some(self.rows[i].image);
                        self.to_active = true;
                    }
                }
                "loupe" => self.loupe = v == "1",
                // a selection by image IDs ("select=16+17+18"), the first one active (HDR and other menu tests)
                "select" => {
                    let ids: Vec<i64> = v.split('+').filter_map(|t| t.trim().parse().ok()).collect();
                    if let Some(&first) = ids.first() {
                        self.active = Some(first);
                        self.selection = ids.iter().copied().collect();
                        self.nothing_selected = false;
                        self.to_active = true;
                    }
                }
                // the comparison of the selection ("select=…;compare=1")
                "compare" if v == "1" => self.request_compare(None, None),
                // a viewed folder (⌘O): "subfolders=0" switches "Unterordner einbeziehen" off, "view=A/B" opens the
                // tree down to that folder and shows it (screenshots)
                "subfolders" => self.view_set_subfolders(v != "0"),
                "view" => self.view_test_select(v),
                // a viewed folder: select photos by their place in the grid ("pick=2+5+9", from 0), the first active;
                // "addpick=1" then opens the import like "Auswahl zur Bibliothek hinzufügen …"; "onlynew=1" chooses
                // "Nicht in der Bibliothek" (screenshots)
                "pick" => {
                    self.apply_filter();
                    let ids: Vec<i64> = v.split('+').filter_map(|t| t.trim().parse::<usize>().ok()).filter_map(|n| self.visible.get(n)).map(|&i| self.rows[i].image).collect();
                    if let Some(&first) = ids.first() {
                        self.active = Some(first);
                        self.selection = if ids.len() > 1 { ids.iter().copied().collect() } else { HashSet::new() };
                        self.nothing_selected = false;
                    }
                }
                "addpick" if v == "1" => {
                    let _ = self.add_target_to_library(ctx);
                }
                "onlynew" => self.set_view_only_new(v == "1"),
                // the context menu of the active photo, drawn open next to it (screenshots)
                "menu" => TEST_PHOTO_MENU.store(v == "1", Ordering::Relaxed),
                // like ⌫ in a collection on the active photo
                "remove" if v == "1" => {
                    let target = self.target();
                    self.remove_from_collection(target);
                }
                // rubber band held from (x0, y0) to (x1, y1), content coordinates of the grid
                "band" => {
                    let n: Vec<f32> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
                    if n.len() == 4 {
                        self.band_test = Some((egui::pos2(n[0], n[1]), egui::pos2(n[2], n[3])));
                    }
                }
                // like the B key on the active image
                "quick" if v == "1" => {
                    let target = self.target();
                    let _ = self.quick_toggle(&target);
                }
                "import" => self.test_import_source(ctx, PathBuf::from(v)),
                "filehover" | "filedrop" => self.file_drop_test(k.trim(), v),
                "lr-window" => self.lr_window = true,
                // "Metadaten neu einlesen" on the selection, as the menu does (screenshots of the question and the result)
                "reread" if v == "1" => {
                    let mut a = Vec::new();
                    self.reread_metadata(ctx, &mut a);
                }
                "check" => {
                    if let Some(a) = self.db.as_ref().and_then(|db| library::reconcile::reconcile(db, None, &|_| {}).ok()) {
                        self.dialog = Some(sync_outcome(crate::tr("Bibliothek geprüft"), &serde_json::json!({"kind": "check", "sync": a.json()})));
                    }
                }
                "duplicates" => self.show_duplicates(),
                "merged" => self.set_source(Source::Merged),
                // like "Save these photos as a smart collection" in the status row (dialog with the proposed name)
                "smartsave" => self.save_filters_as_smart(),
                // its window: "smartnew=<rule>" new, "smartedit=<name>" for an existing one, "smarttext=1" as search expression
                "smartnew" => self.new_smart_rule(None, v),
                "smartedit" => {
                    if let Some(id) = self.collections.iter().find(|x| x.kind == 2 && x.name == v).map(|x| x.id) {
                        self.edit_smart_rule(id);
                    }
                }
                "smarttext" if v == "1" => self.smart_rule_as_text(),
                // add a folder to the library like "+" in FOLDERS (test libraries under /private/tmp)
                "add" => self.queue_add_folder(PathBuf::from(v)),
                // "Similar photos" of the active photo (chip test); `active=<n>` before it picks the photo
                "similar" => {
                    self.apply_filter();
                    if self.active.is_none() {
                        self.active = self.visible.first().map(|&i| self.rows[i].image);
                    }
                    self.show_similar(&ctx);
                }
                _ => {}
            }
        }
        self.refilter = true;
    }

    /// Start building the column filters when needed (background thread, never waits): until they are there the filter
    /// bar shows its frame with a note ([`Self::poll_facets`] takes the result).
    fn facets_ready(&mut self) {
        if self.facets.is_some() || self.facets_job.is_some() {
            return;
        }
        let Some(source) = self.facet_assignments() else { return };
        let remembered = self.facets_startup.take().unwrap_or_default();
        self.start_facets((remembered, None), source);
    }

    /// Where the column filters take the keyword assignments from: the library file; without the catalogue (the
    /// browser version, only viewed folders) there are none, the columns come from the rows alone. `None`: the
    /// library is not open yet.
    fn facet_assignments(&self) -> Option<library_facets_job::Assignments> {
        match &self.db {
            Some(db) => Some(library_facets_job::Assignments::FromDb(db.path.clone())),
            None if !library::db::CATALOG => Some(library_facets_job::Assignments::Known(HashMap::new())),
            None => None,
        }
    }

    /// The rows changed in a way the column filters read (a viewed folder's rows or header data): build them again,
    /// keeping the selection. Nothing while they are not in use.
    pub(super) fn rebuild_facets(&mut self) {
        if let Some(g) = self.take_facets_state() {
            if let Some(source) = self.facet_assignments() {
                self.start_facets(g, source);
            }
        }
    }

    /// Start (or restart) the background build; the remembered selection is restored on the result, the previous
    /// filters are kept if nothing they were built from changed.
    fn start_facets(&mut self, (remembered, previous): FacetsState, source: library_facets_job::Assignments) {
        let source = self.facets_inputs(source, &remembered, previous.as_deref());
        self.facets = None;
        self.facets_job = library_facets_job::FacetsJob::start(self.rows.clone(), self.keywords.clone(), source, remembered, previous, self.columns_open, self.quick_ctx.clone());
    }

    /// The selection of the column filters (also while they are being rebuilt) and the filters themselves for a
    /// rebuild: the filters are taken away; `None` if they are not in use at all.
    fn take_facets_state(&mut self) -> Option<FacetsState> {
        match self.facets.take() {
            Some(f) => {
                self.facets_job = None;
                Some((f.remember(), Some(Box::new(f))))
            }
            None => self.facets_job.take().map(|j| (j.remembered, j.previous)),
        }
    }

    /// Every frame: take the finished column filters (restores the selection, then the grid is filtered again).
    fn poll_facets(&mut self) {
        let Some(job) = &mut self.facets_job else { return };
        // the new filters, or `None`: the inputs are unchanged, the previous ones stay
        let built = match job.poll() {
            library_facets_job::Poll::Pending => return,
            library_facets_job::Poll::Lost => {
                self.facets_job = None;
                self.refilter = true;
                return;
            }
            library_facets_job::Poll::Unchanged => None,
            library_facets_job::Poll::Ready(f) => Some(f),
        };
        let Some(mut job) = self.facets_job.take() else { return };
        if job.rows_len != self.rows.len() {
            // the list changed meanwhile: build again for the current one
            if let Some(source) = self.facet_assignments() {
                self.start_facets((job.remembered, job.previous), source);
            }
            return;
        }
        let Some(mut f) = built.or_else(|| job.previous.take()) else {
            self.refilter = true;
            return;
        };
        // the same names again (also on the kept filters: the selection may have been cleared meanwhile)
        f.reset();
        f.restore_keeping(&job.remembered, &self.my_filter_keeps());
        self.facets = Some(*f);
        self.my_filter_columns_to_facets();
        self.refilter = true;
    }

    /// Test setup only: the column filters right now (the rows must be loaded).
    fn facets_now(&mut self) {
        if self.facets.is_some() {
            return;
        }
        let Some(db) = &self.db else { return };
        let keywords = library_facets_job::read_assignments(db);
        self.facets_job = None;
        self.facets = Some(Facets::build(&self.rows, &self.keywords, &keywords));
        self.refilter = true;
    }

    /// Tell the preview store which photos lie on other drives than the startup volume or are not reachable right
    /// now (their previews are never evicted). The drives are checked in the background (per root folder, never
    /// inside a mounted volume); after the first check of a run, previews of earlier levels are tidied away.
    /// Every frame: the place of the cache changed (chosen, standard again, gone, back): the cache reads its folder,
    /// store and inventory anew, the protection of the photos on other drives is told again, the share of the Sigma
    /// bases follows the new drive.
    pub(crate) fn cache_place_tick(&mut self, now: f64) {
        crate::cache_place::test_tick(now);
        if crate::cache_place::take_change() {
            if self.generator.as_ref().is_some_and(|e| e.cache().rebind()) {
                self.update_protection();
            }
            crate::cache_place::refresh_bases_limit();
            self.reload();
        }
        // the inventory of the new place was read in a helper thread: tell the protection sets again
        if self.generator.as_ref().is_some_and(|e| e.cache().take_inventory_ready()) {
            self.update_protection();
        }
    }

    fn update_protection(&self) {
        let Some(e) = &self.generator else { return };
        let root_of: HashMap<i64, i64> = self.folder.iter().map(|o| (o.id, o.root)).collect();
        let root_path: HashMap<i64, &String> = self.roots.iter().map(|s| (s.id, &s.path)).collect();
        // place per row: the path of its root folder, otherwise the folder's own path (browsed folder)
        let mut places: Vec<String> = Vec::new();
        let mut place_index: HashMap<String, usize> = HashMap::new();
        let mut place_of_folder: HashMap<i64, usize> = HashMap::new();
        let mut rows: Vec<(u64, i64, usize, bool, PathBuf, i64, bool)> = Vec::with_capacity(self.rows.len());
        for (n, z) in self.rows.iter().enumerate() {
            let folder = z.folder;
            let i = *place_of_folder.entry(folder).or_insert_with(|| {
                let place = root_of.get(&folder).and_then(|r| root_path.get(r).copied()).or_else(|| self.folder_paths.get(&folder)).cloned().unwrap_or_default();
                *place_index.entry(place.clone()).or_insert_with(|| {
                    places.push(place);
                    places.len() - 1
                })
            });
            rows.push((self.key_at(n), z.file, i, matches!(z.status, 2 | 3), PathBuf::from(row_path(&self.folder_paths, z)), z.image, z.copy.is_none()));
        }
        let cache = e.cache().clone();
        static GENERATION: AtomicU64 = AtomicU64::new(0);
        static TIDIED: AtomicBool = AtomicBool::new(false);
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let tidy = !TIDIED.swap(true, Ordering::SeqCst);
        let running = self.preview_cleanup.clone();
        sysdirs::thread::background("preview-protection", move || {
            let on_this_mac: Vec<bool> = places.iter().map(|p| p.is_empty() || library::platform::needs_no_offline_copy(Path::new(p))).collect();
            let (mut other, mut unreachable) = (HashSet::new(), HashSet::new());
            let (mut offline_files, mut local_files) = (HashSet::new(), HashSet::new());
            let mut paths = HashMap::new();
            // the images whose original is not reachable: the store by image ID leaves their previews alone
            let mut unreachable_images = HashSet::new();
            // the images known to lie on this Mac (only their large files are cache; the rest are offline copies)
            let mut local_images = HashSet::new();
            let mut originals = HashMap::new();
            let mut key_images = HashMap::new();
            let mut image_paths = HashMap::new();
            for (key, file, place, gone, path, image, original) in rows {
                image_paths.insert(image, path.clone());
                paths.insert(key, path);
                if original {
                    originals.insert(file, image);
                    key_images.insert(key, image);
                }
                if gone {
                    unreachable_images.insert(image);
                    unreachable.insert(key);
                    offline_files.insert(file);
                } else if !on_this_mac[place] {
                    other.insert(key);
                    offline_files.insert(file);
                } else {
                    local_images.insert(image);
                    local_files.insert(file);
                }
            }
            // a newer reload already knows better
            if GENERATION.load(Ordering::SeqCst) == generation || tidy {
                crate::prefs::set_offline_photo_count(offline_files.len());
                crate::prefs::set_photo_count(offline_files.len() + local_files.len());
                cache.set_protection_with_paths(other, unreachable, paths);
                // the sets of the store first (reachability and which photos are local), then the protection that tells
                // the store it may tidy
                cache.store().set_local_images(local_images);
                cache.store().set_protection(unreachable_images, image_paths);
                cache.store().set_originals(originals);
                cache.store().set_keys(key_images);
            }
            if tidy {
                // the old previews are taken over first; tidying the old levels follows in the migration's thread once
                // it is complete (earlier it would delete files the migration still wants to take over)
                let tidy_cache = cache.clone();
                crate::preview_migration::start(cache.clone(), Box::new(move || {
                    running.store(true, Ordering::SeqCst);
                    tidy_previews(&tidy_cache, "Start");
                    // developed large previews of photos on this Mac (no offline copy here)
                    let small = preview::small();
                    let n: usize = local_files.into_iter().filter(|f| !offline_files.contains(f)).map(|f| preview::remove_developed_large(f, small)).sum();
                    if n > 0 {
                        engine::log(&format!("previews: {n} developed large previews of photos on this Mac removed"));
                    }
                    running.store(false, Ordering::SeqCst);
                }));
            }
        });
    }

    /// The stored previews of this file were made again: they are loaded again. Until then the tile keeps the picture it
    /// has; the large one goes at once, the small one stands in for it.
    fn previews_renewed(&mut self, file: i64) {
        let images = self.images_of_files(&HashSet::from([file]));
        let small = preview::small();
        self.textures.retain(|k, _| k.1 == small || !images.contains(&k.0));
        self.stored_small.clear();
        self.requested.retain(|k| !images.contains(&k.0));
        if self.large_requested.is_some_and(|i| images.contains(&i)) {
            self.large_requested = None;
        }
        self.renewed.extend(images.into_iter().filter(|i| self.textures.contains_key(&(*i, small))));
    }

    /// Levels changed or "regenerate" requested in the settings, large previews developed: apply (cleanup in
    /// the background, then visible ones first, then the rest).
    fn preview_requests(&mut self) {
        // previews renewed in the background (see `sigma_refresh`, `edited_thumbs`, `preview_renew`)
        for file in crate::sigma_refresh::take_finished() {
            self.previews_renewed(file);
        }
        // a slideshow render stored as the large version: its texture loads again (the store's entry stays)
        for file in crate::stored_view::take_replaced() {
            let Some(image) = self.image_of_file(file) else { continue };
            self.textures.remove(&(image, preview::large()));
            self.stored_requested.retain(|(i, _)| *i != image);
            if self.large_requested == Some(image) {
                self.large_requested = None;
            }
        }
        for file in crate::large_preview::take_finished() {
            let large = preview::large();
            if let (Some(e), Some(z)) = (&self.generator, self.rows.iter().find(|z| z.file == file)) {
                let key = self.key(z);
                if preview::offline_enabled() || !e.cache().is_protected(key) {
                    e.cache().remove(key, large);
                }
            }
            for image in self.images_of_files(&HashSet::from([file])) {
                self.textures.remove(&(image, large));
                if self.large_requested == Some(image) {
                    self.large_requested = None;
                }
            }
        }
        let changed = preview::take_levels_changed();
        let regenerate = preview::take_regenerate();
        if !(changed || regenerate) {
            return;
        }
        let Some(e) = &self.generator else { return };
        let cache = e.cache().clone();
        let done = self.preview_cleanup.clone();
        done.store(true, Ordering::SeqCst);
        sysdirs::thread::background("previews-tidy", move || {
            if regenerate {
                // all previews of reachable photos, developments and offline copies included; the edited ones are developed
                // again in the background (throttled, `edited_thumbs`), the others made from the camera picture
                let n = cache.store().clear_all_reachable() + cache.clear_unprotected();
                engine::log(&format!("previews: {n} removed (to be regenerated)"));
                crate::edited_thumbs::rescan();
            } else {
                // the camera previews of the store by image ID go (made again at the chosen sizes, visible ones first)
                cache.store().clear_cameras();
                tidy_previews(&cache, "Stufen geändert");
            }
            done.store(false, Ordering::SeqCst);
        });
        self.discard_all_textures();
        self.large_requested = None;
        self.background_set = false;
    }

    fn build_tree(&mut self) {
        self.build_tree_with(None);
    }

    /// Per frame: a volume answer that came in since the tree was built (checked off the UI thread) rebuilds it.
    pub(super) fn tree_volumes_changed(&mut self) {
        if self.tree_volumes.iter().any(|(p, v)| crate::path_check::peek(p, crate::path_check::Kind::Volume) != *v) {
            self.build_tree();
        }
    }

    /// Folder tree and date list; `dates` already counted (by a load in the background) or counted here.
    fn build_tree_with(&mut self, dates: Option<(Vec<DateYear>, usize)>) {
        (self.date_tree, self.without_date) = dates.unwrap_or_else(|| library_load::dates_of(&self.rows, self.stack));
        self.nodes.clear();
        self.root_rows.clear();
        let mut per_folder: HashMap<i64, usize> = HashMap::new();
        for z in self.rows.iter().filter(|z| !library_photo_count::with_its_raw(z, self.stack)) {
            *per_folder.entry(z.folder).or_default() += 1;
        }
        let mut pos: HashMap<(i64, String), usize> = HashMap::new();
        for s in &self.roots {
            let i = self.nodes.len();
            self.nodes.push(Node { root: s.id, path: String::new(), name: s.name.clone(), ..Default::default() });
            pos.insert((s.id, String::new()), i);
            self.root_rows.push((s.clone(), i));
        }
        let mut folder = self.folder.clone();
        folder.sort_by(|a, b| a.path.cmp(&b.path));
        // Apple Photos: don't show Apple's internal subfolders (0–F), only the root with the total count
        let apple: Vec<i64> = self.roots.iter().filter(|s| s.origin == library::apple_photos::ORIGIN).map(|s| s.id).collect();
        for o in &folder {
            if apple.contains(&o.root) {
                if let Some(&w) = pos.get(&(o.root, String::new())) {
                    self.nodes[w].count += per_folder.get(&o.id).copied().unwrap_or(0);
                }
                continue;
            }
            // create a node for every path component (including intermediate folders without their own entry)
            let mut parent = match pos.get(&(o.root, String::new())) {
                Some(&p) => p,
                None => continue,
            };
            let mut path = String::new();
            for part in o.path.split('/').filter(|t| !t.is_empty()) {
                path.push_str(part);
                path.push('/');
                let key = (o.root, path.clone());
                let i = match pos.get(&key) {
                    Some(&i) => i,
                    None => {
                        let i = self.nodes.len();
                        self.nodes.push(Node { root: o.root, path: path.clone(), name: part.to_string(), ..Default::default() });
                        self.nodes[parent].children.push(i);
                        pos.insert(key, i);
                        i
                    }
                };
                parent = i;
            }
            let n = per_folder.get(&o.id).copied().unwrap_or(0);
            // add the count to all ancestors
            let mut p = String::new();
            if let Some(&w) = pos.get(&(o.root, String::new())) {
                self.nodes[w].count += n;
            }
            for part in o.path.split('/').filter(|t| !t.is_empty()) {
                p.push_str(part);
                p.push('/');
                if let Some(&i) = pos.get(&(o.root, p.clone())) {
                    self.nodes[i].count += n;
                }
            }
        }
        for k in &mut self.nodes {
            k.selection = self.selections.contains(&(k.root, k.path.clone()));
        }
        let nested = self.nest_roots(&mut pos);
        // children alphabetically
        let names: Vec<String> = self.nodes.iter().map(|k| k.name.to_lowercase()).collect();
        for k in &mut self.nodes {
            k.children.sort_by(|a, b| names[*a].cmp(&names[*b]));
        }
        self.not_in_catalog_in_tree();
        // every root folder at its real place, per volume (the Photos library on its own)
        let tops: Vec<(usize, String, bool)> = self
            .root_rows
            .iter()
            .filter(|(s, _)| !nested.contains(&s.id) && s.origin != library::apple_photos::ORIGIN)
            .map(|(s, i)| (*i, s.path.clone(), self.offline_roots.contains(&s.id) || !crate::path_check::folder_shown(Path::new(&s.path)) || !crate::path_check::volume_shown(Path::new(&s.path))))
            .collect();
        self.place_tops(&tops);
        self.tree_volumes = self.root_rows.iter().map(|(s, _)| PathBuf::from(&s.path)).map(|p| { let v = crate::path_check::peek(&p, crate::path_check::Kind::Volume); (p, v) }).collect();
        let apple: Vec<usize> = self.root_rows.iter().filter(|(s, _)| s.origin == library::apple_photos::ORIGIN).map(|(_, i)| *i).collect();
        if !apple.is_empty() {
            self.volumes.push(folder_tree::Volume { name: crate::tr("Apple Fotos").to_string(), offline: false, rows: apple });
        }
        self.link_parents();
        self.reveal_pending();
        self.reveal_waiting_dir();
    }

    /// A root folder inside another root folder (a Lightroom one, or one the merge left as it was,
    /// `library::folder_model`): shown once, at its place below its parent (not at the top of the tree as well). Its
    /// count is added to the parent's folders above it. Returns the root folders placed this way.
    fn nest_roots(&mut self, pos: &mut HashMap<(i64, String), usize>) -> HashSet<i64> {
        let mut nested = HashSet::new();
        let mut roots: Vec<(i64, String)> = self.roots.iter().filter(|s| s.origin != library::apple_photos::ORIGIN).map(|s| (s.id, s.path.clone())).collect();
        // innermost first: a root folder's count already holds those nested in it when it is added to the one around
        // it (three levels: the outermost counts all, whatever the order of the list)
        roots.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
        for (inner, inner_path) in &roots {
            // the closest root folder around it
            let Some((outer, outer_path)) = roots.iter().filter(|(id, p)| id != inner && p.len() < inner_path.len() && inner_path.starts_with(p.as_str()) && p.ends_with('/')).max_by_key(|(_, p)| p.len()) else { continue };
            let (Some(&top), Some(&outer_top)) = (pos.get(&(*inner, String::new())), pos.get(&(*outer, String::new()))) else { continue };
            let rel = &inner_path[outer_path.len()..];
            let parts: Vec<&str> = rel.split('/').filter(|t| !t.is_empty()).collect();
            let Some((last, between)) = parts.split_last() else { continue };
            let count = self.nodes[top].count;
            // the folders between the two (created when they hold no photos of the outer root folder)
            let mut parent = outer_top;
            self.nodes[outer_top].count += count;
            let mut path = String::new();
            for part in between {
                path.push_str(part);
                path.push('/');
                let key = (*outer, path.clone());
                let i = match pos.get(&key) {
                    Some(&i) => i,
                    None => {
                        let i = self.nodes.len();
                        self.nodes.push(Node { root: *outer, path: path.clone(), name: part.to_string(), ..Default::default() });
                        self.nodes[parent].children.push(i);
                        pos.insert(key, i);
                        i
                    }
                };
                self.nodes[i].count += count;
                parent = i;
            }
            self.nodes[top].name = last.to_string();
            self.nodes[parent].children.push(top);
            nested.insert(*inner);
        }
        nested
    }

    /// "By date" list: years, expanded months, within them days.
    fn date_list(&mut self, ui: &mut egui::Ui) {
        let tree = std::mem::take(&mut self.date_tree);
        for j in &tree {
            if self.date_row(ui, &j.key, j.key.clone(), j.count, 0, true) {
                for mo in &j.months {
                    if self.date_row(ui, &mo.key, month_name(&mo.key), mo.count, 1, true) {
                        for (t, n) in &mo.days {
                            self.date_row(ui, t, tag_name(t), *n, 2, false);
                        }
                    }
                }
            }
        }
        if self.without_date > 0 {
            self.date_row(ui, "", crate::tr("Ohne Datum").into(), self.without_date, 0, false);
        }
        if tree.is_empty() && self.without_date == 0 && !self.first_loading() {
            ui.label(egui::RichText::new(crate::tr("Keine Fotos")).color(lr::TEXT_DIM()));
        }
        self.date_tree = tree;
    }

    /// One row of the date list; returns: expanded?
    fn date_row(&mut self, ui: &mut egui::Ui, key: &str, text: String, n: usize, depth: usize, collapsible: bool) -> bool {
        let open = self.open_dates.contains(key);
        let active = self.source_marked(&Source::Date(key.to_string()));
        let (click, triangle, _) = Self::list_row(ui, &text, Some(n), active, depth, collapsible.then_some(open), false);
        if triangle {
            if open {
                self.open_dates.remove(key);
            } else {
                self.open_dates.insert(key.to_string());
            }
        }
        if click {
            self.show_source(Source::Date(key.to_string()));
            if collapsible {
                self.open_dates.insert(key.to_string());
            }
        }
        self.open_dates.contains(key)
    }

    /// IDs of the current source (collection/keyword) from the database.
    fn source_changed(&mut self) {
        let Some(db) = &self.db else { return };
        self.source_ids = match &self.source {
            Source::Collection(id) => Some(db.images_of_collection(*id).unwrap_or_default().into_iter().collect()),
            Source::Quick => Some(self.quick.clone()),
            Source::Keyword(id) => {
                let mut ids: HashSet<i64> = db.images_with_keyword(*id).unwrap_or_default().into_iter().collect();
                // the camera JPEG of a pair carries the keywords of its RAW
                ids.extend(self.rows.iter().filter(|z| z.jpeg_for.is_some_and(|r| ids.contains(&r))).map(|z| z.image).collect::<Vec<_>>());
                Some(ids)
            }
            _ => None,
        };
        self.refilter = true;
    }

    /// Text search across the whole library although a folder/collection is selected?
    fn search_global(&self) -> bool {
        !self.search_in_source && !self.filter.text.trim().is_empty() && matches!(self.source, Source::Folder(..) | Source::Collection(_) | Source::Keyword(_))
    }

    /// A row of the left panel clicked: show `q` in the grid, also when it is the source already shown (from the
    /// single view a click on the row leads back to its grid). Programmatic switches use `set_source`.
    #[cfg(test)]
    pub(crate) fn test_show_all(&mut self) { self.show_source(Source::All); }

    pub(super) fn show_source(&mut self, q: Source) {
        let changed = self.source != q;
        self.set_source(q);
        self.want_grid(changed);
    }

    /// Ask the app for the grid (main.rs takes it after drawing the left panel); `changed`: a different source.
    pub(super) fn want_grid(&mut self, changed: bool) {
        self.grid_requested = Some(changed || self.grid_requested == Some(true));
    }

    /// Back in the grid after a click on a different source: its start, not the photo of the old list.
    pub fn grid_to_start(&mut self) {
        self.to_active = false;
        self.grid_top = true;
        self.grid_back_y = None;
        self.grid_anchor = None;
    }

    fn set_source(&mut self, q: Source) {
        self.sel_ext = None;
        crate::people_ui::close();
        self.pairs.open = false;
        if self.source != q {
            // whoever searches the whole library and then clicks a folder leaves the search
            if self.search_global() {
                self.filter.text.clear();
            }
            self.search_in_source = false;
            self.source = q;
            remember_source(&self.source);
            self.source_changed();
            self.loupe = false;
            // to the start instead of the active photo, which may be somewhere in the middle of the new list
            self.to_active = false;
            self.active_settle = 0;
            self.grid_top = true;
            self.grid_back_y = None;
            // a pending return to the place in the old list must not win over the new list
            self.grid_anchor = None;
            self.source_nr += 1;
        }
    }

    /// Show a finished search.
    fn take_search(&mut self, done: search_job::Done) {
        // a new query starts at the top of the grid (instead of jumping to wherever the active photo landed)
        if self.query_for.as_deref() != Some(done.text.as_str()) && !self.to_active {
            self.grid_top = true;
        }
        self.query = done.query;
        self.query_matches = done.matches;
        self.search_catalog_missing = done.catalog_missing;
        self.search_time_ms = done.ms;
        self.query_for = Some(done.text);
        self.refilter = true;
        self.motion.pending = true;
    }

    /// Does the search use the catalogue? Not in the browser version and not in a viewed folder: there the rows alone
    /// are searched (name, header data read from the files, rating/label/flag), see `library::search::Context`.
    pub(super) fn search_catalog(&self) -> bool {
        library::db::CATALOG && !matches!(self.source, Source::Browse(_))
    }

    /// Only the search text was typed: the search follows in the background, the grid stays.
    fn search_typed(&mut self) {
        let text = self.filter.text.trim().to_string();
        if text.is_empty() {
            self.refilter = true;
        } else if self.query_for.as_deref() == Some(text.as_str()) {
            // back to the text shown: nothing to search
            self.search_job.cancel();
        } else {
            self.search_job.wish(&text);
        }
    }

    fn evaluate_query(&self, a: &search::Query) -> Option<Vec<bool>> {
        let db = self.db.as_ref()?;
        let k = search::Context { db: Some(db), rows: &self.rows, folder_paths: &self.folder_paths };
        Some(search::evaluate(&k, a))
    }

    fn apply_filter(&mut self) {
        self.stay_moved_on();
        if !self.refilter {
            return;
        }
        // column filters with a selection are being rebuilt: wait for them (the grid would flash unfiltered)
        if self.facets.is_none() && self.facets_job.as_ref().is_some_and(|j| j.selection_active()) || self.facets_await_texts() {
            return;
        }
        self.refilter = false;
        let _t = crate::frame_watch::section("library: filter");
        // re-evaluate the search query (full text + fields) only when the text changed
        // Evaluated in the background (search_job.rs); until the result is there, the last one stays
        let text = self.filter.text.trim().to_string();
        // another kind of search (catalogue or rows alone): the result shown is not valid any more
        let catalog = self.search_catalog();
        if std::mem::replace(&mut self.search_catalog_used, catalog) != catalog {
            self.query_for = None;
        }
        if self.query_for.as_deref() != Some(text.as_str()) {
            if text.is_empty() {
                self.search_catalog_missing = false;
                self.search_job.cancel();
                self.query = search::Query::default();
                self.query_matches = None;
                self.search_time_ms = 0.0;
                self.query_for = Some(text);
            } else if std::mem::take(&mut self.search_job.sync_next) {
                if self.db.is_some() || !catalog {
                    let done = search_job::SearchJob::now(self.db.as_ref().filter(|_| catalog), &text, &self.rows, &self.folder_paths);
                    self.take_search(done);
                }
            } else {
                self.search_job.wish(&text);
            }
        }
        if let Source::Smart(id) = &self.source {
            let rule = self.collections.iter().find(|s| s.id == *id).and_then(|s| s.search.clone());
            self.source_ids = None;
            let matches = rule.map(|r| self.evaluate_query(&search::parse(&r)).unwrap_or_default());
            self.source_ids = Some(
                matches
                    .map(|v| v.iter().enumerate().filter(|(_, ok)| **ok).map(|(i, _)| self.rows[i].image).collect())
                    .unwrap_or_default(),
            );
        }
        let folder_ids: Option<HashSet<i64>> = match &self.source {
            // every folder at or below its absolute path, whichever root folder holds it (a Lightroom root folder lying
            // inside an own one is shown below it)
            Source::Folder(root, path) => {
                let top = self.roots.iter().find(|r| r.id == *root).map(|r| library::path_key(&format!("{}{path}", library::slash_path(&r.path))));
                Some(
                    self.folder
                        .iter()
                        .filter(|o| (o.root == *root && o.path.starts_with(path.as_str())) || top.as_ref().is_some_and(|t| self.folder_paths.get(&o.id).is_some_and(|p| library::path_key(p).starts_with(t.as_str()))))
                        .map(|o| o.id)
                        .collect(),
                )
            }
            _ => None,
        };
        let run = self.last_run;
        let search_global = self.search_global();
        // semantic extension (only with free words and an installed text encoder); only hits for the query shown
        let sem_current = self.update_semantic();
        let empty_rank = HashMap::new();
        let sem_rank = if sem_current { std::mem::take(&mut self.sem_rank) } else { empty_rank };
        let fields: Option<Vec<bool>> = if sem_rank.is_empty() {
            None
        } else {
            let fields_only = search::Query { clauses: self.query.clauses.iter().filter(|k| k.iter().all(|t| matches!(t.kind, search::Kind::Field(..)))).cloned().collect() };
            self.evaluate_query(&fields_only)
        };
        // while comparing, all members of the compared series stay visible (filters of marks, search and columns
        // do not hide them): others of the series can be taken into the comparison from the filmstrip
        // series membership of a shown camera JPEG follows its RAW (library_pair_view.rs)
        self.pair_series_partners();
        let held = self.held_images();
        // photos that no longer match stay until one moves on (library_stay.rs)
        let stay = self.stay_candidates();
        let rule_shown = matches!(self.source, Source::Smart(_));
        let mut stayed: HashSet<i64> = HashSet::new();
        // a series compared as a whole: only its members (whatever the source and the filters)
        let series_only = self.compare_series_only();
        let t_loop = crate::frame_watch::section("filter: rows");
        let mut v2: Vec<usize> = Vec::new();
        let mut v: Vec<usize> = Vec::with_capacity(self.rows.len());
        let mut total = 0usize;
        let source_of = |z: &Row| -> bool {
            match &self.source {
                _ if search_global => z.folder != VIEW_FOLDER,
                Source::All => z.folder != VIEW_FOLDER,
                Source::Browse(_) => self.view_shows(z),
                Source::Recent => run.is_some() && z.run == run,
                Source::Run(r) => z.run == Some(*r),
                Source::ExportState(_) => self.export_state_set.contains(&z.image),
                Source::Missing => z.status == 1,
                Source::Offline => z.status == 2,
                Source::Duplicates => self.dup_order.contains_key(&z.file),
                Source::Merged => self.merges.get(z.image).is_some(),
                Source::Series => self.series.by_image.contains_key(&z.image),
                Source::Best => self.best.scope.contains(&z.file),
                Source::NotInCatalog => false,
                Source::Folder(..) => folder_ids.as_ref().is_some_and(|s| s.contains(&z.folder)),
                Source::Date(d) if d.is_empty() => z.folder != VIEW_FOLDER && z.capture.as_deref().is_none_or(|a| a.len() < 10),
                Source::Date(d) => z.folder != VIEW_FOLDER && z.capture.as_deref().is_some_and(|a| a.len() >= 10 && a.starts_with(d.as_str())),
                Source::Similar(_) => self.similar_order.contains_key(&z.file),
                Source::Collection(_) | Source::Quick | Source::Keyword(_) | Source::Smart(_) => self.source_ids.as_ref().is_some_and(|s| s.contains(&z.image)),
            }
        };
        // RAW+JPEG together: the RAW stands for its pair (library_pair_view.rs); the pair is in the source and matches
        // the search when either half does (a collection may hold the shown JPEG)
        let partner = |z: &Row| -> Option<usize> { if self.stack && z.copy.is_none() { z.sidecar_jpeg.and_then(|j| self.index.get(&j).copied()) } else { None } };
        let mut counts = [0usize; 4];
        for (i, z) in self.rows.iter().enumerate() {
            let jpeg_half = partner(z);
            let source_ok = source_of(z) || jpeg_half.is_some_and(|j| source_of(&self.rows[j]));
            // members of a compared series from outside the source (a series across two folders) stand beside the
            // others while comparing; they do not count as photos of the source
            let kept = held.contains(&z.image) && z.folder != VIEW_FOLDER;
            if series_only.as_ref().is_some_and(|o| !o.contains(&z.image)) {
                continue;
            }
            let kept = kept || series_only.is_some();
            let stays = stay.contains(&z.image) && (source_ok || rule_shown);
            let compared = kept;
            let kept = kept || stays;
            if !source_ok && !kept {
                continue;
            }
            // camera JPEGs in a stack are not photos of their own and don't count
            if source_ok && !(self.stack && z.jpeg_for.is_some()) {
                total += 1;
            }
            // stack: a RAW's camera JPEG is part of its image
            // kind: photos, videos or both
            if (self.kind == 0 && z.format == "VIDEO") || (self.kind == 1 && z.format != "VIDEO") {
                continue;
            }
            // file type: counted over the source (videos aside); a camera JPEG of a stack counts and shows as a JPEG
            // of its own when only JPEGs are asked for (the RAW stands for the pair otherwise)
            if let Some(class) = file_type_class(&z.format).filter(|_| source_ok) {
                counts[0] += !(self.stack && z.jpeg_for.is_some()) as usize;
                counts[file_type_slot(class)] += 1;
            }
            if !file_type_shows(self.filter.file_type, &z.format, self.stack && z.jpeg_for.is_some()) {
                continue;
            }
            let mark_ok = self.filter.attributes_match(z.flag, z.stars, z.label, merged_bit(z));
            if !mark_ok && !kept {
                continue;
            }
            // the last result may come from an older list (the new one is still being computed): rows beyond it count as hits
            let missed = |k: usize| self.query_matches.as_ref().is_some_and(|t| t.get(k).is_some_and(|hit| !hit));
            let hidden = missed(i) && jpeg_half.is_none_or(missed);
            if !compared && hidden {
                // not in the full text: maybe "similar in meaning" (fields must still match)
                if sem_rank.contains_key(&z.file) && fields.as_ref().is_none_or(|f| f[i]) {
                    v2.push(i);
                    continue;
                }
                if !stays {
                    continue;
                }
            }
            if stays && !compared && !(source_ok && mark_ok && !hidden) {
                stayed.insert(z.image);
            }
            v.push(i);
        }
        drop(t_loop);
        self.file_type_counts = counts;
        let t_order = crate::frame_watch::section("filter: columns");
        // column filters (count even when there is no selection – for the display)
        if let Some(f) = self.facets.as_mut().filter(|f| f.rows_len() == self.rows.len()) {
            if f.active() || self.columns_open {
                // a pair shown as one tile passes a column when either half does ("Format: JPG" finds the pair)
                let halves: HashMap<usize, usize> = if self.stack {
                    v.iter().filter_map(|&i| self.rows[i].sidecar_jpeg.filter(|_| self.rows[i].copy.is_none()).and_then(|j| self.index.get(&j)).map(|&j| (i, j))).collect()
                } else {
                    HashMap::new()
                };
                let all = std::mem::take(&mut v);
                let mut basis = all.clone();
                basis.extend(halves.values().copied());
                let raw_of: HashMap<usize, usize> = halves.iter().map(|(r, j)| (*j, *r)).collect();
                let hit: HashSet<usize> = f.apply_pairs(&basis, &raw_of).into_iter().collect();
                v = all
                    .into_iter()
                    .filter(|i| {
                        if hit.contains(i) || halves.get(i).is_some_and(|j| hit.contains(j)) || held.contains(&self.rows[*i].image) {
                            return true;
                        }
                        let stays = stay.contains(&self.rows[*i].image);
                        if stays {
                            stayed.insert(self.rows[*i].image);
                        }
                        stays
                    })
                    .collect();
            }
        }
        drop(t_order);
        let t_order = crate::frame_watch::section("filter: order");
        // order
        // the order as shown in the menu (a viewed folder by name until an order is chosen): one source for both
        let order = self.sort_shown();
        // chapters and photos set aside of the collection shown (grid_sequence.rs)
        self.load_sequence();
        match (&self.source, order) {
            (Source::Similar(_), _) => v.sort_by_key(|&i| self.similar_order.get(&self.rows[i].file).copied().unwrap_or(usize::MAX)),
            (Source::Best, _) => self.best_order(&mut v),
            (Source::Duplicates, _) => v.sort_by_key(|&i| self.dup_order.get(&self.rows[i].file).copied().unwrap_or((usize::MAX, 0))),
            // the own sequence of a collection (grid_reorder.rs): by position, photos without one at the end
            (Source::Collection(_) | Source::Quick, SortOrder::Own) => self.sort_own(&mut v),
            // never reached (the own sequence is only shown in a collection)
            (_, SortOrder::Own) => {}
            (_, SortOrder::Name) => v.sort_by(|&a, &b| self.rows[a].name.to_lowercase().cmp(&self.rows[b].name.to_lowercase())),
            (_, SortOrder::Stars) => v.sort_by_key(|&i| std::cmp::Reverse(self.rows[i].stars)),
            // the direction is applied here: photos without a value stay at the end both ways
            (_, SortOrder::Aesthetic) => v.sort_by(|&a, &b| library::aesthetic::choice::cmp_values(self.rows[a].aesthetic, self.rows[b].aesthetic, !self.sort_reversed)),
            // a text field: the direction is applied there (photos without a value at the end both ways)
            (_, SortOrder::Field(id)) => self.order_by_field(id, &mut v),
            // capture time: newest first, without date at the end;
            // same time by name, original before its copies
            (_, SortOrder::CaptureTime) => {
                // the rows come from the database oldest first (`Db::rows`): then only the order of the capture times is
                // turned round (linear); otherwise (e.g. rows of a viewed folder in between) sorted
                match newest_first(&self.rows, &v) {
                    Some(w) => v = w,
                    // By a rank computed once per load (comparing texts took 10–60 ms per search)
                    None => {
                        let rank = self.search_job.capture_rank(&self.rows);
                        v.sort_unstable_by_key(|&i| rank[i]);
                    }
                }
            }
        }
        // "Beste Fotos" and the aesthetic order place photos without a value at the end themselves
        if self.sort_reversed && !matches!(self.source, Source::Similar(_) | Source::Duplicates | Source::Best) && !matches!(order, SortOrder::Aesthetic | SortOrder::Field(_)) && !(order == SortOrder::Own && self.sequence().is_some()) {
            v.reverse();
        }
        // series and stacks: collapsed ones keep one tile, open ones stand together (library_series.rs)
        v = self.series_collapse(v);
        // RAW+JPEG pairs: the shown version in place of the RAW, opened pairs with both halves (library_pair_view.rs)
        self.pair.marks.clear();
        v = self.pair_apply(v);
        // part 2: semantic hits (column filters apply here too), sorted by meaning
        if let Some(f) = self.facets.as_mut().filter(|f| f.rows_len() == self.rows.len()) {
            if f.active() && !v2.is_empty() {
                v2 = f.apply_pairs(&v2, &HashMap::new());
            }
        }
        v2.sort_by_key(|&i| sem_rank.get(&self.rows[i].file).copied().unwrap_or(usize::MAX));
        v2 = self.pair_apply(v2);
        // the separator row (with the strictness slider) also stands when the threshold cuts everything off but a lenient setting would show hits
        self.sem_from = (!v2.is_empty() || (sem_current && self.sem_view.row)).then_some(v.len());
        if sem_current {
            self.sem_rank = sem_rank;
        }
        v.extend(v2);
        self.add_guest(&mut v);
        // if the active image drops out (e.g. rejected while rejected photos are hidden), the
        // next one takes its place instead of jumping to the start
        let old_pos = match self.visible_before.take() {
            Some(before) => self.active.and_then(|a| before.iter().position(|&b| b == a)),
            None => self.active.and_then(|a| self.visible.iter().position(|&i| self.rows.get(i).is_some_and(|z| z.image == a))),
        };
        let follow = self.filter_place();
        // (one that is not shown on its own, inside a collapsed series, is none that stays)
        stayed.retain(|b| v.iter().any(|&i| self.rows[i].image == *b));
        self.stay_kept(stayed);
        self.visible = v;
        self.visible_gen += 1;
        self.source_total = total;
        drop(t_order);
        let _t_print = crate::frame_watch::section("filter: fingerprint");
        // Develop re-reads the list only when what it shows changed (a reload with the same photos costs it nothing)
        let fingerprint = self.list_fingerprint();
        if fingerprint != self.list_fingerprint {
            self.list_fingerprint = fingerprint;
            self.list_version += 1;
            // a new search result: the grid opens like a curtain (search_motion.rs)
            if self.motion.pending {
                self.motion.start(sysdirs::clock::Instant::now());
            }
        }
        self.motion.pending = false;
        if self.active.is_none_or(|a| !self.visible.iter().any(|&i| self.rows[i].image == a)) {
            // the active photo is no longer shown on its own: the tile of its own series first (a collapsed series
            // now covers it, the view "Serien"), else one of the photos it was stacked with (⌘Z of an HDR: one of its
            // sources) – never the photo that happens to sit at its old place, perhaps of another series (before:
            // rating or deleting would hit a photo the user did not choose)
            let shown: HashSet<i64> = self.visible.iter().map(|&i| self.rows[i].image).collect();
            let own = self.active.map(|a| self.tile_for(a)).filter(|t| shown.contains(t));
            let peer = || self.series.active_peers.iter().map(|&p| self.tile_for(p)).find(|t| shown.contains(t));
            self.active = match own.or_else(peer) {
                Some(t) => Some(t),
                None => {
                    let pos = old_pos.unwrap_or(0).min(self.visible.len().saturating_sub(1));
                    self.visible.get(pos).map(|&i| self.rows[i].image)
                }
            };
        }
        // the photos the active one is stacked with, for the next time it drops out of the list (see above)
        self.series.active_peers = self.active.and_then(|a| self.series.of(a)).map(|k| self.series.stacks[k].images.clone()).unwrap_or_default();
        self.background_set = false;
        self.follow_filter(follow);
    }

    /// Fingerprint of everything [`Self::list`] hands to Develop: order, paths (via the preview key), names, states, ratings.
    fn list_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.visible.len().hash(&mut h);
        for &i in &self.visible {
            let z = &self.rows[i];
            (z.image, z.file, self.key_at(i), z.folder, &z.name, &z.copy, &z.format).hash(&mut h);
            (z.status, z.stars, z.flag, z.label).hash(&mut h);
        }
        // never 0 (the start value): the first list always counts as new
        h.finish() | 1
    }

    /// "Similar photos" for the active image. Loads the image vectors the first time and computes a
    /// missing vector right away; while that takes, the status is shown at the button (`similar_state`),
    /// afterwards it continues by itself (`similar_continue`).
    fn show_similar(&mut self, ctx: &egui::Context) {
        let Some(&i) = self.active.and_then(|a| self.index.get(&a)) else { return };
        let file = self.rows[i].file;
        self.similar_state = None;
        let loaded = self.vectors.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|r| r.as_ref().map(|v| v.has_real(file)).map_err(|e| e.clone()));
        match loaded {
            None => {
                if !self.vectors_running {
                    self.vectors_running = true;
                    let target = self.vectors.clone();
                    let c = ctx.clone();
                    sysdirs::thread::spawn(move || {
                        let r = Db::standard().map_err(|e| e.to_string()).and_then(|db| Vectors::load(&db));
                        *target.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                        c.request_repaint();
                    });
                }
                self.similar_state = Some((file, SimilarState::Load));
            }
            Some(Err(e)) => self.similar_state = Some((file, SimilarState::Error(e))),
            Some(Ok(false)) => self.compute_image_vector(file, ctx),
            Some(Ok(true)) => {
                let list = self.vectors.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|r| r.as_ref().ok()).map(|v| v.similar_items(file, 300)).unwrap_or_default();
                self.similar_order = std::iter::once(file).chain(list.iter().map(|(d, _)| *d)).enumerate().map(|(r, d)| (d, r)).collect();
                self.enter_special_source();
                self.source = Source::Similar(file);
                self.source_ids = None;
                self.loupe = false;
                self.refilter = true;
                self.to_active = true;
            }
        }
    }

    /// Compute the image vector of a single photo right away (image module from "Modules").
    fn compute_image_vector(&mut self, file: i64, ctx: &egui::Context) {
        let Some(dir) = library::semantic::image_folder() else {
            self.similar_state = Some((file, SimilarState::Error(crate::tr("Dafür fehlt das Bildmodul (Einstellungen → Module)").into())));
            return;
        };
        self.similar_state = Some((file, SimilarState::Computing));
        let target = self.similar_result.clone();
        let c = ctx.clone();
        sysdirs::thread::spawn(move || {
            let r = (|| {
                let _job = library::conn::as_job();
                let db = Db::standard().map_err(|e| e.to_string())?;
                let _ = dir;
                let model = library::image_vectors::VectorModel::ClipB32;
                let never = std::sync::atomic::AtomicBool::new(false);
                let files = [file];
                let opt = library::image_vectors::Run { retry_failed: true, ..library::image_vectors::Run::files(&files, &never, &|_| {}) };
                library::image_vectors::run(&db, model, &opt)?;
                let v = model.vectors_of(&db, &files).pop().map(|x| x.1).ok_or_else(|| crate::tr("Die Vorschau dieses Fotos ist nicht lesbar").to_string())?;
                Ok(v)
            })();
            *target.lock().unwrap_or_else(|e| e.into_inner()) = Some((file, r));
            c.request_repaint();
        });
    }

    /// Per frame: continue a pending "Similar photos" as soon as the vectors or the image vector are there;
    /// discard the status if another photo has become active in the meantime.
    fn similar_continue(&mut self, ctx: &egui::Context) {
        let Some((file, state)) = self.similar_state.clone() else { return };
        let active = self.active.and_then(|a| self.index.get(&a)).map(|&i| self.rows[i].file);
        if active != Some(file) {
            self.similar_state = None;
            return;
        }
        match state {
            SimilarState::Load => {
                if self.vectors.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    self.show_similar(ctx);
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
            }
            SimilarState::Computing => match { let r = self.similar_result.lock().unwrap_or_else(|e| e.into_inner()).take(); r } {
                Some((d, Ok(v))) if d == file => {
                    if let Some(Ok(vectors)) = self.vectors.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                        vectors.insert_into(file, &v);
                    }
                    if v.iter().any(|x| x.abs() > 1e-6) {
                        self.show_similar(ctx);
                    } else {
                        self.similar_state = Some((file, SimilarState::Error(crate::tr("Die Vorschau dieses Fotos ist nicht lesbar").into())));
                    }
                }
                Some((d, Err(e))) if d == file => self.similar_state = Some((file, SimilarState::Error(e))),
                _ => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            },
            SimilarState::Error(_) => {}
        }
    }

    /// Exposure compensation of a photo: from the opened file's details, otherwise read from its header (later).
    fn exposure_comp_of(&self, z: &Row, details: &[(String, String)]) -> Option<f64> {
        if let Some(v) = crate::info_rows::detail(details, "Korrektur") {
            return crate::exposure_comp::from_details(v);
        }
        if z.status as i64 == library::merge::STATUS_VIRTUAL {
            return None;
        }
        self.exposure_comp.get(&self.path_of(z), self.quick_ctx.as_ref())
    }

    /// Exposure compensation of the photo with this image ID (info bar in the photo); `None` while unknown.
    pub(crate) fn exposure_comp_image(&self, image: i64) -> Option<f64> {
        let z = self.index.get(&image).map(|&i| &self.rows[i])?;
        self.exposure_comp_of(z, &[])
    }

    /// Metadata rows of the info for a photo (label, value): every field the photo has, and the system rows.
    fn meta_rows_with(&self, z: &Row, file: bool) -> Vec<(&'static str, String)> {
        self.meta_values(z, file).labelled()
    }

    /// The values of METADATEN for a photo (`info_fields.rs` chooses and orders them). `file`: complete with the
    /// details of the opened file (only for the photo they belong to; the comparison of a multiple selection leaves
    /// them out). Only what the library and the opened file know; the fields read from the file are added by
    /// [`Self::file_values`].
    fn meta_values(&self, z: &Row, file: bool) -> crate::info_fields::Values {
        use library::meta_fields::FieldId as F;
        let path = self.path_of(z);
        let details: &[(String, String)] = match self.file_details.as_ref().filter(|(img, _)| file && *img == z.image) {
            Some((_, d)) => d,
            None => &[],
        };
        let from_file = |k: &str| crate::info_rows::detail(details, k).map(str::to_string);
        let mut v = crate::info_fields::Values::default();
        v.put(F::FileName, Some(display_name(z)));
        v.copy = z.copy.clone();
        // the file names the time as EXIF does ("2013:03:15 15:19:47"): shown like the library's
        let exif_time = |t: String| match (t.get(0..4), t.get(5..7), t.get(8..10), t.get(11..19)) {
            (Some(y), Some(m), Some(d), Some(h)) if t.as_bytes().get(4) == Some(&b':') => capture_date(&format!("{y}-{m}-{d}T{h}")),
            _ => t,
        };
        v.put(F::CaptureTime, z.capture.as_ref().map(|a| [Some(capture_date(a)), z.capture_zone()].into_iter().flatten().collect::<Vec<_>>().join(" ")).or_else(|| from_file("Aufnahme").map(exif_time)));
        v.put(F::Camera, z.camera.as_deref().map(raw::camera_label).or_else(|| from_file("Kamera")));
        // the lens by name (the X3F details name only the focal and aperture range: those stay below)
        let lens = z.lens.clone().or_else(|| from_file("Objektiv").filter(|o| !o.contains("mm · f/")));
        v.put(F::Lens, lens.map(|o| crate::cell_info::lens_label(&o)));
        // merged photo: time and ISO of its reference frame where its own row has none
        let merged = z.status as i64 == library::merge::STATUS_VIRTUAL;
        let reference = if merged && (z.time.is_none() || z.iso.is_none()) { merge_reference_file(z.file).and_then(|f| self.rows.iter().find(|r| r.file == f)) } else { None };
        let (time, iso) = (z.time.or(reference.and_then(|r| r.time)), z.iso.or(reference.and_then(|r| r.iso)));
        let exposure = if time.is_some() || z.aperture.is_some() || iso.is_some() || z.focal.is_some() {
            crate::info_rows::exposure_line(
                time.map(|v| crate::library_filter::value_text(3, v)),
                z.aperture.map(|v| crate::library_filter::value_text(0, v)),
                iso.map(|v| format!("ISO {v}")),
                z.focal.map(|v| format!("{} mm", v.round())),
                crate::info_rows::detail(details, "Brennweite"),
            )
        } else {
            from_file("Belichtung").and_then(|b| crate::info_rows::exposure_line(None, Some(b.de_comma()), None, None, crate::info_rows::detail(details, "Brennweite")))
        };
        v.put(F::Exposure, exposure);
        v.put(F::ExposureBias, self.exposure_comp_of(z, details).map(crate::exposure_comp::text));
        // size in pixels as the photo is shown (upright): the opened photo knows its output size and crop; otherwise
        // the size the library read, turned by the EXIF orientation (a folder only viewed has none before opening)
        let stored = match (z.width, z.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                let (w, h) = crate::info_rows::upright(w, h, z.orientation);
                Some(crate::info_rows::size_text(w as usize, h as usize))
            }
            _ => None,
        };
        v.put(F::Pixels, from_file(crate::info_rows::SIZE).or(stored));
        v.put(F::Crop, from_file(crate::info_rows::CROPPED));
        v.put(F::FileSize, z.size.map(|g| format!("{:.1} MB", g as f64 / 1e6).de_comma()));
        v.put(F::Format, Some(self.format_text(z)));
        v.put(F::Folder, Some(path.parent().map(|p| p.display().to_string()).unwrap_or_default()));
        // the condition only when something is wrong
        let state = match z.status {
            1 => Some(crate::tr("fehlt").to_string()),
            2 => Some(match volume_name(&path) {
                Some(v) => crate::trf!("Speicherort „{v}“ nicht erreichbar", v = v),
                None => crate::tr("Speicherort nicht erreichbar").into(),
            }),
            // conditions of the photo found on opening (damaged, Sigma-exact unavailable …, see `photo_state`)
            _ => Some(crate::photo_state::get(&path).into_iter().map(|n| n.state).collect::<Vec<_>>().join(" · ")).filter(|t| !t.is_empty()),
        };
        if let Some(t) = state {
            v.system.push((crate::tr("Zustand"), t));
        }
        if let Some(db) = self.db.as_ref() {
            if library::location::is_pending(db, z.file) {
                v.system.push((crate::tr("Begleitdatei"), crate::tr("wartet auf Speicherort").into()));
            }
            if let Some(e) = db.label_lr_of(z.image) {
                v.system.push((crate::tr("LR-Etikett"), e));
            }
            v.put(F::Title, db.title_of(z.image));
            v.put(F::Caption, db.image_text_of(z.image));
            // the editable texts (`library::text_fields`): the caption is the description
            v.put(F::Description, db.image_text_of(z.image));
            v.put(F::Creator, library::text_fields::get(&db.conn, z.image, F::Creator));
            v.put(F::Gps, db.position_of(z.image).map(|(lat, lon)| format!("{lat:.5}, {lon:.5}")));
            // copyright from the import
            v.put(F::Copyright, db.copyright_of(z.image));
        }
        // place name of the position (offline from the built-in GeoNames data, `library::places`)
        v.put(F::Place, z.place.clone());
        // what the opened file's details name of the further fields
        v.put(F::Program, from_file("Programm"));
        v.put(F::WhiteBalance, from_file("Weißabgleich"));
        v.put(F::CameraSerial, from_file("Seriennummer"));
        v.put(F::Firmware, from_file("Firmware"));
        v
    }

    /// The fields read from the photo's file (`file_meta.rs`), added where the library has no value; asks for the
    /// read in the background (a merged photo has no file of its own).
    fn file_values(&self, z: &Row, v: &mut crate::info_fields::Values) {
        // the texts the library read from the file (1.9.1): no look at the file; the file itself only while the
        // library has not read it yet, for fields read when shown, and for photos outside the library
        if let Some(stored) = self.db.as_ref().filter(|_| z.image > 0).map(|db| library::text_fields::values(&db.conn, z.image)) {
            crate::info_fields::add_stored_values(v, &stored);
            if stored.read && !crate::info_fields::needs_codes() {
                return;
            }
        }
        if z.status as i64 == library::merge::STATUS_VIRTUAL || z.status == 1 || z.status == 2 {
            return;
        }
        if let Some(m) = self.file_meta.get(&self.path_of(z), self.quick_ctx.as_ref()) {
            crate::info_fields::add_file_values(v, &m);
        }
    }

    /// Labels of the metadata rows in which the selected photos differ (empty for one photo), as a test for the rows
    /// the panel shows: a row counts as differing when its values differ or when not every selected photo knows it
    /// (the active photo's value from its opened file says nothing about the others). Computed again when the
    /// selection, the active photo or the compared values change; at most 500 photos.
    fn meta_differing(&mut self) -> MetaComparison {
        let target = self.target();
        if target.len() < 2 {
            return MetaComparison::default();
        }
        let mut sorted = target.clone();
        sorted.sort_unstable();
        use std::hash::{Hash, Hasher};
        // the values read in later (preview generation, a viewed folder's headers) change the comparison
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for b in sorted.iter().take(500) {
            if let Some(&i) = self.index.get(b) {
                let z = &self.rows[i];
                (&z.capture, z.capture_detail, &z.camera, &z.lens, z.iso, z.width, z.height, z.size, z.status, &z.place).hash(&mut h);
                (z.time.map(f64::to_bits), z.aperture.map(f64::to_bits), z.focal.map(f64::to_bits)).hash(&mut h);
            }
        }
        self.exposure_comp.generation().hash(&mut h);
        self.text_generation.hash(&mut h);
        let key = (sorted, self.active, h.finish());
        if let Some((k, v)) = &self.meta_comparison {
            if *k == key {
                return v.clone();
            }
        }
        let mut values: HashMap<&'static str, String> = HashMap::new();
        let mut c = MetaComparison { multiple: true, ..MetaComparison::default() };
        let mut first = true;
        for b in target.iter().take(500) {
            let Some(&i) = self.index.get(b) else { continue };
            let here: HashMap<&'static str, String> = self.meta_rows_with(&self.rows[i], false).into_iter().collect();
            if first {
                c.common = here.keys().copied().collect();
                values = here;
                first = false;
                continue;
            }
            c.common.retain(|k| here.contains_key(k));
            for (k, v) in &values {
                if here.get(k).is_some_and(|w| w != v) {
                    c.differing.insert(*k);
                }
            }
        }
        self.meta_comparison = Some((key, c.clone()));
        c
    }

    /// File type for Info, unambiguous: "X3F · Foveon RAW", "JPEG · camera JPEG for X.X3F" …
    fn format_text(&self, z: &Row) -> String {
        // a merged photo is no file: not the format of its pixel cache
        if z.status as i64 == library::merge::STATUS_VIRTUAL {
            return crate::trf!("{k} · virtuell", k = Kind::of_name(&z.name).name());
        }
        let name_of = |b: i64| self.index.get(&b).map(|&i| library::merge::shown_name(&self.rows[i].name, self.rows[i].status as i64)).unwrap_or_default();
        let kind = match engine::image_kind::from_extension(z.format.as_str()) {
            engine::image_kind::ImageKind::Foveon => crate::trf!("{a} · Foveon-RAW", a = z.format.as_str()),
            engine::image_kind::ImageKind::Raw => format!("{} · RAW", z.format.as_str()),
            engine::image_kind::ImageKind::Done if z.format == "JPG" => "JPEG".to_string(),
            _ => z.format.as_str().to_string(),
        };
        if let Some(r) = z.jpeg_for {
            return crate::trf!("JPEG · Kamera-JPEG zu {a}", a = name_of(r));
        }
        match z.sidecar_jpeg {
            Some(j) => crate::trf!("{kind} + Kamera-JPEG ({a})", kind = kind, a = name_of(j)),
            None => kind,
        }
    }

    /// File of the image.
    fn path_of(&self, z: &Row) -> PathBuf {
        PathBuf::from(row_path(&self.folder_paths, z))
    }

    /// Discard all grid textures (the stack recomputed previews): the visible ones are requested again.
    pub fn discard_all_textures(&mut self) {
        self.textures.clear();
        self.stored_small.clear();
        self.requested.clear();
        self.renewed.clear();
    }

    fn key(&self, z: &Row) -> u64 {
        row_key(&self.folder_paths, z)
    }

    /// Preview key of the original image of a file (`None`: not in the library rows).
    pub fn preview_key(&self, file: i64) -> Option<u64> {
        self.rows.iter().position(|z| z.file == file && z.copy.is_none()).map(|i| self.key_at(i))
    }

    /// The neural denoising of the photo at `path` is there: its offline copies that waited for it are made.
    pub fn develop_again(&self, path: &std::path::Path) {
        if let Some(g) = &self.generator {
            g.develop_again(path);
        }
    }

    /// The preview store of the library (once the generator runs).
    pub fn preview_cache(&self) -> Option<Arc<Cache>> {
        self.generator.as_ref().map(|g| g.cache().clone())
    }

    /// Context for a repaint from a helper thread.
    pub fn repaint_ctx(&self) -> Option<egui::Context> {
        self.quick_ctx.clone()
    }

    /// The stored previews of these files changed on disk (turned): their textures are read again.
    pub fn reload_previews(&mut self, files: &HashSet<i64>) {
        let images = self.images_of_files(files);
        self.textures.retain(|(i, _), _| !images.contains(i));
        self.stored_small.clear();
        self.requested.retain(|(i, _)| !images.contains(i));
    }

    /// Preview key of row `i`: computed by the load in the background, otherwise here.
    fn key_at(&self, i: usize) -> u64 {
        let z = &self.rows[i];
        match self.row_keys.get(i) {
            Some(&(file, key)) if file == z.file => key,
            _ => self.key(z),
        }
    }

    fn task(&self, z: &Row, level: u32) -> Job {
        Job { file: z.file, path: self.path_of(z), format: z.format.clone(), key: self.key(z), level: level, orientation: z.orientation, image: z.image, copy: z.copy.is_some() }
    }

    /// Counts of the catalog entries in the left panel: recent import, archived, missing, not connected. Counted at most
    /// once a second (four passes over every photo of the library in each frame cost 5–10 ms per frame).
    fn catalog_counts(&mut self) -> [usize; 3] {
        if let Some((t, n, run, c)) = self.catalog_counts {
            if n == self.rows.len() && run == self.last_run && t.elapsed() < std::time::Duration::from_secs(1) {
                return c;
            }
        }
        let c = [self.photos_where(|z| self.last_run.is_some() && z.run == self.last_run), self.photos_where(|z| z.status == 1), self.photos_where(|z| z.status == 2)];
        self.catalog_counts = Some((sysdirs::clock::Instant::now(), self.rows.len(), self.last_run, c));
        c
    }

    /// Take over finished thumbnails as textures.
    fn results(&mut self, ctx: &egui::Context) {
        let Some(e) = &self.generator else { return };
        // a second offline copy only while nothing happens (paging and editing keep the processor)
        e.set_heavy_limit(if pools::foreground::idle() { 2 } else { 1 });
        // the priority list of the upkeep: previews first, the chores after them wait (`library::upkeep`)
        {
            let (small, offline) = e.open_split();
            let paused = e.cache().paused();
            library::upkeep::report_open(Chore::Raster, if paused { 0 } else { small });
            library::upkeep::report_open(Chore::Offline, offline);
        }
        // catch-up for a large backlog (new library, large import): faster while nobody works, quiet again below it
        // (only on mains power: quiet mode on battery)
        let mass = e.open_set() >= BULK_PREVIEWS;
        e.set_bulk(pools::foreground::idle() && mass && crate::upkeep::on_mains());
        let faces_runnable = self.people_follow && (library::people::model_present() || library::people::download_allowed());
        crate::upkeep::follow_power(self.people_work.lock().unwrap_or_else(|e| e.into_inner()).photos, faces_runnable, mass);
        if preview_trace_due() {
            let tasks: Vec<String> = self.activities().into_iter().map(|t| t.text).collect();
            engine::log(&format!(
                "preview trace: {} | grid developed {} turned {} | {} | idle {}",
                e.trace_line(),
                engine::jobs::THUMBS_RENDERED.load(Ordering::Relaxed),
                crate::library_turn::TURNS.load(Ordering::Relaxed),
                tasks.join(" ; "),
                pools::foreground::idle()
            ));
        }
        self.queue.extend(e.fetch());
        // at most one large preview per frame: each is up to 16 MP – converting and uploading several in one frame
        // (the large previews decoded ahead arrive together) stalled the window while paging
        let mut n = 0;
        let mut large_seen = false;
        while n < self.queue.len().min(TEXTURES_PER_FRAME) {
            let q = &self.queue[n];
            let large = q.image.is_some() && q.level > preview::small();
            if large && large_seen {
                break;
            }
            large_seen |= large;
            n += 1;
        }
        for r in self.queue.drain(..n).collect::<Vec<_>>() {
            if self.is_reassigned(r.file, r.key) {
                continue;
            }
            // a preview made from the import window's thumbnail carries that JPEG's size, not the photo's
            let stand_in = r.level == preview::small() && if r.error.is_none() { self.stand_in_previews.remove(&r.file) } else { self.stand_in_previews.contains(&r.file) };
            if let Some(m) = r.meta.filter(|_| !stand_in) {
                if m.capture.is_some() || m.camera.is_some() || m.width.is_some() {
                    self.meta_pending.push((r.file, m));
                }
            }
            // an offline copy made in the background (e.g. the development replacing the camera JPEG): show it anew
            if r.image.is_none() && r.error.is_none() && r.level == preview::large() && r.level > preview::small() && self.textures.remove(&(r.image_id, r.level)).is_some() && self.large_requested == Some(r.image_id) {
                self.large_requested = None;
            }
            if let Some(img) = r.image {
                let ci = egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw());
                let tex = ctx.load_texture(format!("bib-{}-{}", r.image_id, r.level), ci, egui::TextureOptions::LINEAR);
                self.clock += 1;
                self.textures.insert((r.image_id, r.level), (tex, self.clock));
                if r.level == preview::small() {
                    self.renewed.remove(&r.image_id);
                }
            }
            // a failed one stays requested: the generator tries it again after a growing wait (preview.rs, RETRY_DELAYS);
            // one failed for good (damaged file) is not tried again and its tile says so
            let final_failure = r.error.as_deref().is_some_and(preview::guarded_read::failed_for_good);
            // browser: the reader's error is final at once, with its reason on the tile (web_preview_fail.rs)
            let web_final = crate::browser::ACTIVE
                && match r.error.as_deref() {
                    Some(e) => self.web_fail.error(r.file, e).is_some(),
                    None => {
                        self.web_fail.arrived(r.file);
                        false
                    }
                };
            if final_failure || web_final {
                self.preview_failed.insert(r.file);
            }
            if r.error.is_none() {
                self.requested.retain(|k| *k != (r.image_id, r.level));
            }
        }
        if !self.queue.is_empty() {
            ctx.request_repaint();
        }
        // browser: a preview that does not come in time becomes a failure tile
        if crate::browser::ACTIVE {
            let open: Vec<i64> = self.requested.iter().filter(|k| !self.textures.contains_key(k)).filter_map(|k| self.index.get(&k.0).and_then(|&i| self.rows.get(i)).map(|z| z.file)).collect();
            for f in self.web_fail.waiting(&open, sysdirs::clock::Instant::now(), crate::web_preview_fail::DEADLINE) {
                engine::log(&format!("grid: preview of file {f} not there after {} s", crate::web_preview_fail::DEADLINE.as_secs()));
                self.preview_failed.insert(f);
            }
            if !open.is_empty() {
                ctx.request_repaint_after(std::time::Duration::from_secs(5));
            }
        }
        // collected extra knowledge into the database (empty fields only)
        // (a flag left over by a job that never reported back, a refused or a crashed one, is stale once the writer has no
        // job outstanding: the next batch must not wait for it for the rest of the session)
        if (!self.meta_writing || !self.db_writer.busy()) && (self.meta_pending.len() >= 64 || (!self.meta_pending.is_empty() && self.queue.is_empty())) {
            // written by the background writer (the UI never writes or waits for the database: before 0.108 this ran
            // here and afterwards left the UI connection at a 3 s busy timeout for every later read)
            let pending = std::mem::take(&mut self.meta_pending);
            let n = pending.len();
            let dated = completes_capture_times(&pending);
            // pixel sizes of files that stand in a RAW+JPEG pair: the pair is judged again with them (below)
            let sized: Vec<(i64, (i64, i64))> = pending.iter().filter_map(|(d, m)| Some((*d, (i64::from(m.width?), i64::from(m.height?))))).collect();
            let times: Vec<(i64, String)> = pending.iter().filter_map(|(d, m)| Some((*d, m.capture.clone()?))).collect();
            self.meta_writing = self.in_background_bulk(
                move |db| {
                    db.write_block(|_, _| -> Result<(), String> {
                        for (d, m) in &pending {
                            db.complete_file(*d, m.width, m.height, m.capture.as_deref(), m.camera.as_deref()).map_err(|e| e.to_string())?;
                        }
                        Ok(())
                    })
                },
                move |lib, _, r| {
                  lib.meta_writing = false;
                  if r.is_ok() && lib.sizes_change_pairs(&sized) {
                      lib.reload();
                  }
                  match r {
                    Err(e) => engine::log(&format!("library: {n} completions (size, date, camera) not written: {e}")),
                    // a capture time read only with the preview (import in place): the series job groups that day
                    // again (before, a bracket stayed split until some later change: GX7 _01 + _02 a series, _03 alone);
                    // the grid sorts and groups again with the new times (once per batch)
                    Ok(_) if dated => {
                        crate::series_job::poke();
                        lib.adopt_capture_times(&times);
                    }
                    Ok(_) => {}
                  }
                },
            );
        }
        // large previews are big textures (up to full resolution): keep only the last few
        let large = preview::large();
        if large > preview::small() {
            let mut big: Vec<((i64, u32), u64)> = self.textures.iter().filter(|(k, _)| k.1 == large).map(|(k, v)| (*k, v.1)).collect();
            if big.len() > LARGE_TEXTURES_MAX {
                big.sort_by_key(|e| std::cmp::Reverse(e.1));
                for (k, _) in big.into_iter().skip(LARGE_TEXTURES_MAX) {
                    self.textures.remove(&k);
                }
            }
        }
        // in the grid the large previews of the photos seen before are of no use: they go before any tile does
        let (room, grid) = self.texture_room;
        if grid && large > preview::small() && self.textures.values().map(|v| crate::texture_budget::bytes(&v.0)).sum::<u64>() > room {
            let unused = self.clock_before;
            self.textures.retain(|k, v| k.1 != large || v.1 >= unused);
        }
        // LRU of the thumbnails within a memory budget (texture_budget.rs)
        let large_bytes: u64 = self.textures.iter().filter(|(k, _)| k.1 == large && large > preview::small()).map(|(_, v)| crate::texture_budget::bytes(&v.0)).sum();
        let thumbs: Vec<((i64, u32), u64, u64)> = self.textures.iter().filter(|(k, _)| !(k.1 == large && large > preview::small())).map(|(k, v)| (*k, v.1, crate::texture_budget::bytes(&v.0))).collect();
        // (used since the last pass: on screen, or read for the rows next to it)
        for k in crate::texture_budget::to_drop(thumbs, crate::texture_budget::for_thumbnails(room, large_bytes), self.clock_before) {
            self.textures.remove(&k);
        }
        self.clock_before = self.clock;
    }

    /// A batch of pixel sizes was written: do they decide a pair shown now (then the grid reads again, the pair is a
    /// pair or two photos by the sizes; before, a panorama named like a RAW stayed its hidden half until the next start)?
    fn sizes_change_pairs(&self, sizes: &[(i64, (i64, i64))]) -> bool {
        self.stack && sizes_decide_pairs(&self.rows, sizes)
    }

    /// Capture times read with the previews (written as one batch): into the loaded rows, then the grid sorts again
    /// and the jump bar and the dividers regroup (a new list generation). Nothing happens if no row lacked one.
    fn adopt_capture_times(&mut self, times: &[(i64, String)]) {
        let by_file: HashMap<i64, &str> = times.iter().map(|(f, t)| (*f, t.as_str())).collect();
        if !self.rows.iter().any(|z| z.capture.is_none() && by_file.contains_key(&z.file)) {
            return;
        }
        let n = fill_capture_times(Arc::make_mut(&mut self.rows).as_mut_slice(), &by_file);
        self.search_job.forget_capture_rank();
        engine::log(&format!("library: {n} capture times taken over from previews"));
        // only an order by capture time changes (not a collection's own order); the photo at the top of the view keeps
        // its place on screen, so the grid moves only where the order really changed
        if self.sort_shown() != SortOrder::CaptureTime {
            return;
        }
        if let Some(image) = self.first_image_in_view().filter(|_| self.grid_cell > 0.0 && self.grid_y > 0.5) {
            let pos = self.visible.iter().position(|&i| self.rows[i].image == image);
            if let Some(dy) = pos.and_then(|p| self.grid_rows_now().top_of_pos(p)).map(|t| t - self.grid_y) {
                self.grid_anchor = Some((image, dy, 3));
            }
        }
        self.refilter = true;
    }

    /// A preview result for a file ID that stands for another photo now (made for the photo that had the ID before).
    fn is_reassigned(&self, file: i64, key: u64) -> bool {
        self.reassigned.get(&file) == Some(&key)
    }

    /// Get the texture for an image (records the use); prefers the requested level.
    fn texture(&mut self, image: i64, level: u32) -> Option<TextureHandle> {
        self.clock += 1;
        let clock = self.clock;
        for s in [level, preview::large(), preview::small()] {
            if let Some(t) = self.textures.get_mut(&(image, s)) {
                t.1 = clock;
                return Some(t.0.clone());
            }
        }
        None
    }

    /// Is the preview of `image` in this level a development (not the camera's picture)?
    pub fn developed_level(&self, image: i64, level: u32) -> bool {
        self.index.get(&image).and_then(|&i| self.rows.get(i)).is_some_and(|r| self.generator.as_ref().is_some_and(|e| e.cache().holds_developed(r.image, self.key(r), level)) || (r.copy.is_none() && preview::has_developed(r.file, level)))
    }

    /// As after short memory: no picture of the grid left.
    #[cfg(test)]
    pub fn forget_textures(&mut self) {
        self.textures.clear();
    }

    /// The grid's preview (small level) of an image if it is loaded, never the large one: it follows every edit, also
    /// one made to many photos at once, while the large level is developed again only later.
    pub fn small_view(&mut self, image: i64) -> Option<TextureHandle> {
        self.clock += 1;
        let clock = self.clock;
        let t = self.textures.get_mut(&(image, preview::small()))?;
        t.1 = clock;
        Some(t.0.clone())
    }

    /// The small preview from the store, for the photo waited for when [`Self::small_view`] has nothing: the grid's
    /// pictures leave the memory (paging far, short memory) and come back only with the filmstrip, until then the view
    /// was black. Read here and now, once per photo; one that was never made is asked for.
    pub fn small_from_store(&mut self, ctx: &egui::Context, image: i64) -> Option<TextureHandle> {
        if let Some((_, t)) = self.stored_small.iter().find(|s| s.0 == image) {
            return t.clone();
        }
        let row = self.rows.get(*self.index.get(&image)?)?;
        let (key, level) = (self.key(row), preview::small());
        let cache = self.generator.as_ref()?.cache().clone();
        if !sysdirs::cache_root::readable() {
            return None;
        }
        if !cache.holds(image, key, level) {
            // none yet (just imported): the camera's picture is read before anything else and shown as soon as it is
            // there; asked again after a while, another urgent job may have taken its place
            let waits = self.small_asked.is_some_and(|(i, t)| i == image && t.elapsed() < std::time::Duration::from_secs(1));
            if !waits && row.status == 0 && !self.preview_failed.contains(&row.file) {
                let job = self.task(row, level);
                if self.generator.as_ref().is_some_and(|e| e.urgent_if_free(job)) {
                    self.small_asked = Some((image, sysdirs::clock::Instant::now()));
                }
            }
            return None;
        }
        let read = cache.store().read(preview::store::store_id(image, key), preview::store::Kind::Small).map(|(img, _)| img).or_else(|| cache.read(key, level));
        let texture = read.map(|img| {
            let ci = egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw());
            ctx.load_texture(format!("bib-{image}-stored"), ci, egui::TextureOptions::LINEAR)
        });
        if self.stored_small.len() >= STORED_SMALL_MAX {
            self.stored_small.remove(0);
        }
        self.stored_small.push((image, texture.clone()));
        texture
    }

    /// The small preview for the single photo: the grid keeps at most [`preview::TILE_MAX`] in memory, a larger preview
    /// is read from the store once per photo. `tile`: the grid's texture of the image, returned when there is no more.
    pub fn small_in_full(&mut self, ctx: &egui::Context, image: i64, tile: TextureHandle) -> TextureHandle {
        let [w, h] = tile.size();
        let long = w.max(h) as u32;
        if long >= preview::small() || long != preview::TILE_MAX || image <= 0 {
            return tile;
        }
        // read already while the grid's picture was not there yet
        if let Some((_, Some(t))) = self.stored_small.iter().find(|s| s.0 == image) {
            return t.clone();
        }
        if !self.full_small.iter().any(|(i, t, _)| (*i, *t) == (image, tile.id())) {
            let read = sysdirs::cache_root::readable().then(|| preview::standard_store().read(image, preview::store::Kind::Small)).flatten();
            let full = read.map(|(img, _)| {
                let ci = egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw());
                ctx.load_texture(format!("bib-{image}-full"), ci, egui::TextureOptions::LINEAR)
            });
            self.full_small.retain(|f| f.0 != image);
            if self.full_small.len() >= 6 {
                self.full_small.remove(0);
            }
            self.full_small.push((image, tile.id(), full));
        }
        self.full_small.iter().find(|f| f.0 == image).and_then(|f| f.2.clone()).unwrap_or(tile)
    }

    /// [`Self::large_preview`] for a view that fills the screen: while the large level is not there, the small preview in
    /// its full size instead of the grid's picture.
    pub fn large_preview_in_full(&mut self, ctx: &egui::Context, image: i64) -> Option<TextureHandle> {
        let (t, large) = self.large_preview(image)?;
        Some(if large { t } else { self.small_in_full(ctx, image, t) })
    }

    /// Background generation: everything present without a thumbnail, visible order first.
    fn background(&mut self) {
        let Some(e) = &self.generator else { return };
        let protection = e.cache().protection_generation();
        if self.background_set && protection == self.background_protection {
            return;
        }
        self.background_set = true;
        self.background_protection = protection;
        // The order runs over every photo of the library (66 000: 100–200 ms) – in a thread, after
        // every new search result it blocked the window
        static ROUND: AtomicU64 = AtomicU64::new(0);
        let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
        let (cache, generator) = (e.cache().clone(), e.clone());
        let (rows, folders, row_keys, visible) = (self.rows.clone(), self.folder_paths.clone(), self.row_keys.clone(), self.visible.clone());
        let on = engine::env::var("GRAINEO_PREVIEW_BACKGROUND").map_or(true, |v| v != "0") && library::settings::value("previewsBackground").as_bool().unwrap_or(true);
        sysdirs::thread::background("preview-order", move || {
            let key_at = |i: usize| match row_keys.get(i) {
                Some(&(file, key)) if file == rows[i].file => key,
                _ => row_key(&folders, &rows[i]),
            };
            let mut seen = HashSet::new();
            let mut list = Vec::new();
            let mut larges = Vec::new();
            let (small, large) = (preview::small(), preview::large());
            for i in visible.iter().copied().chain(0..rows.len()) {
                if ROUND.load(Ordering::SeqCst) != round {
                    return;
                }
                let z = &rows[i];
                if z.status != 0 || !seen.insert(z.file) {
                    continue;
                }
                // the key once per photo (it is the same for both levels); the job only where one is needed
                let key = key_at(i);
                if !cache.holds(z.image, key, small) {
                    list.push(Job { file: z.file, path: PathBuf::from(row_path(&folders, z)), format: z.format.clone(), key, level: small, orientation: z.orientation, image: z.image, copy: z.copy.is_some() });
                }
                larges.push((i, key));
            }
            // then the offline copy (large level), in the same order, only for photos on other drives (needed once the
            // drive is disconnected); photos on this Mac get none. Before the drives are known (protection 0), none at all.
            // `rows` is the whole library (not only the list shown), so the order only puts the visible ones first.
            // Offline copies already developed are not queued at all: the counter "Previews: x left" then shows the
            // work really left (checking the mark reads the start of each file).
            for (i, key) in larges {
                if protection > 0 && cache.is_protected(key) {
                    let z = &rows[i];
                    let a = Job { file: z.file, path: PathBuf::from(row_path(&folders, z)), format: z.format.clone(), key: row_key(&folders, z), level: large, orientation: z.orientation, image: z.image, copy: z.copy.is_some() };
                    if !cache.holds(a.image, a.key, large) || (preview::develops(&a.format) && !cache.holds_developed(a.image, a.key, a.level)) {
                        list.push(a);
                    }
                }
            }
            if ROUND.load(Ordering::SeqCst) != round {
                return;
            }
            generator.background(list);
            // the previews present but made for a smaller size (once the drives are known)
            if on && protection > 0 && crate::preview_regrow::wanted(small, cache.store().unreachable_count(), rows.len()) {
                let mut seen = HashSet::new();
                let of = |z: &Row| crate::preview_regrow::Candidate { image: z.image, file: z.file, path: PathBuf::from(row_path(&folders, z)), format: z.format.clone(), orientation: z.orientation };
                let list = visible.iter().copied().chain(0..rows.len()).map(|i| &rows[i]).filter(|z| z.image > 0 && seen.insert(z.image)).map(of).collect();
                crate::preview_regrow::start(cache.clone(), list);
            }
            // keys of all photos whose offline copy is developed (RAW/X3F on other drives, reachable or not): progress
            // counter "Offline copies developed: x of y" in the settings
            let mut seen = HashSet::new();
            let keys: Vec<(i64, u64)> = if protection > 0 {
                rows.iter().filter(|z| seen.insert(z.file) && preview::develops(&z.format)).map(|z| (z.image, row_key(&folders, z))).filter(|k| cache.is_protected(k.1)).collect()
            } else {
                Vec::new()
            };
            crate::prefs::set_offline_develop_keys(keys);
        });
        e.background_on(on && !self.rows.is_empty());
    }

    // ───────────────────────────────────────────── Background work

    fn start_job(&mut self, ctx: &egui::Context, kind: &'static str, arg: Option<PathBuf>) {
        // an automatic sync the planner holds (an export runs, paused) comes once afterwards, however often it was due:
        // one root folder while only that one changed, a full sync asked for meanwhile wins over a plain one
        if automatic(kind) && library::upkeep::may_run(Chore::Sync).is_err() {
            self.sync_deferred = Some(match self.sync_deferred.take() {
                None => (kind, arg),
                Some((k, a)) => (if k == "sync_full" { k } else { kind }, a.filter(|a| arg.as_ref() == Some(a))),
            });
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut a = self.work.lock().unwrap_or_else(|e| e.into_inner());
            if a.running {
                // a job of the user replaces an automatic sync or its post-processing: that one stops at its next
                // step and this job starts right after it (`start_pending`); everything else waits as before
                if a.preemptible() && !automatic(kind) {
                    engine::log(&format!("library job {}: stopped for the user's job {kind}", a.kind));
                    a.cancel.store(true, Ordering::Relaxed);
                    self.pending_job = Some((kind, arg));
                }
                return;
            }
            let now = Some(sysdirs::clock::Instant::now());
            let folder = if kind == "folder" { arg.clone() } else { None };
            // the job before may have ended after this frame's `check_work`: its result is reported all the same
            let mut unread = std::mem::take(&mut a.unread);
            let ended = a.kind;
            unread.extend(a.outcome.take().map(|o| (ended, o)));
            *a = Work { running: true, kind, started: now, phase_started: now, cancel: cancel.clone(), folder, unread, ..Work::default() };
        }
        let work = self.work.clone();
        let stop = cancel;
        if self.job_stop.load(Ordering::Relaxed) {
            stop.store(true, Ordering::Relaxed);
        }
        let c = ctx.clone();
        if matches!(kind, "lightroom" | "lr_handover") {
            self.lr_job_catalog = arg.clone();
        }
        // the catalog's collections go into this set (empty: at the top level as in Lightroom)
        let lr_options = library::lightroom::Options { collection_set: self.lr_set_name.clone().filter(|n| !n.trim().is_empty()) };
        let running = JobRunning::new(&stop);
        let previews = self.preview_cache();
        sysdirs::thread::spawn(move || {
            let _running = running;
            let started = sysdirs::clock::Instant::now();
            let stopped = || stop.load(Ordering::Relaxed);
            // the walk over the disk runs at "utility" also for automatic syncs: it costs little processor time and
            // holds no lock, but "background" throttles its disk access on macOS. It yields
            // briefly while the foreground computes (`sync_pause`); the expensive post-processing sets its own pace
            pools::platform::set_priority(pools::platform::Priority::Utility);
            let step = |fraction: Option<f32>, s: &str| {
                let mut a = work.lock().unwrap_or_else(|e| e.into_inner());
                a.message = s.to_string();
                a.fraction = fraction;
                a.handover_seen |= fraction.is_some();
                c.request_repaint();
            };
            let report = |s: &str| step(None, s);
            // sync: text of the step without resetting the share, and the share of the folders done
            let sync_text = |s: &str| {
                work.lock().unwrap_or_else(|e| e.into_inner()).message = s.to_string();
                c.request_repaint();
            };
            let sync_count = |done: usize, total: usize| {
                work.lock().unwrap_or_else(|e| e.into_inner()).fraction = Some(done as f32 / total.max(1) as f32);
                c.request_repaint();
            };
            // the automatic sync is a chore of the planner; what the user ordered holds the background off the library
            let piece = if automatic(kind) { library::upkeep::wait_for(Chore::Sync, &stopped) } else { None };
            let _work = (!automatic(kind) && kind != "index").then(|| library::upkeep::job(library::upkeep::JobKind::Library));
            // yields while the foreground really computes (at most 2 s each, within a budget), not once the view is gone
            let yielding = library::foreground::Yield::new();
            let sync_pause = || {
                let t = sysdirs::clock::Instant::now();
                if let Some(p) = &piece {
                    p.next(&stopped);
                }
                let waited = yielding.now(&stopped).max(t.elapsed());
                if !waited.is_zero() {
                    work.lock().unwrap_or_else(|e| e.into_inner()).yielded += waited;
                }
            };
            if crate::move_folder_ui::resuming() {
                step(None, crate::tr("Unterbrochenes Verschieben wird abgeschlossen …"));
                crate::move_folder_ui::wait_for_resume();
            }
            if automatic(kind) || kind == "check" {
                work.lock().unwrap_or_else(|e| e.into_inner()).last = crate::lightroom_state::newest_sync_duration(&library::data_dir().join("reports"));
            }
            // what the user started is not held up by the background work; the automatic runs are part of it
            let _class = library::conn::run_as(if automatic(kind) || kind == "index" { library::conn::Class::Background } else { library::conn::Class::Job });
            let outcome = (|| -> Result<serde_json::Value, String> {
                if stopped() {
                    return Err(library::reconcile::STOPPED.to_string());
                }
                let db = Db::standard().map_err(|e| e.to_string())?;
                match kind {
                    "lightroom" => {
                        let k = arg.ok_or_else(|| crate::tr("Kein Lightroom-Katalog gewählt").to_string())?;
                        let t = sysdirs::clock::Instant::now();
                        let b = library::lightroom::import_with(&db, &k, &lr_options, &report)?;
                        // turned in Lightroom since the last import: the stored previews turn along (nothing is made again)
                        if let Some(cache) = &previews {
                            library::preview::turn::follow_orientation(&db, cache, &b.orientation_changed);
                        }
                        let ti = t.elapsed().as_millis();
                        let a = library::reconcile::reconcile(&db, None, &report)?;
                        let turned: Vec<i64> = b.orientation_changed.iter().map(|c| c.0).collect();
                        let mut v = serde_json::json!({"kind": "lightroom", "import": b.json(), "sync": a.json(), "import_duration_ms": ti, "turned_files": turned});
                        // the develop data goes into the library right away: afterwards nothing needs the catalog
                        match lightroom_handover(&db, &k, &step) {
                            Ok(u) => v["handover"] = u,
                            Err(e) => v["handover_error"] = e.into(),
                        }
                        // sidecars of the newly imported photos are read once in the background
                        library::sidecar_import::wake();
                        Ok(v)
                    }
                    "lr_handover" => {
                        let k = arg.ok_or_else(|| crate::tr("Kein Lightroom-Katalog gewählt").to_string())?;
                        let u = lightroom_handover(&db, &k, &step)?;
                        return Ok(serde_json::json!({"kind": "lr_handover", "handover": u}));
                    }
                    "folder" => {
                        let o = arg.ok_or(crate::tr("kein Ordner"))?;
                        engine::log(&format!("add folder: start {}", o.display()));
                        // a folder that is gone (or a drive that is not connected) is not added as a root folder
                        if !o.is_dir() {
                            return Err(missing_folder_reason(&o));
                        }
                        // each step in the log (with the time since the start), and the photos written so far come into
                        // the grid while the walk goes on (`check_work` reloads at most every 30 s): before, a large
                        // tree showed nothing for minutes and the job looked hung (176 168 photos, Windows)
                        let logged = std::cell::RefCell::new(String::new());
                        let folder_step = |s: &str| {
                            report(s);
                            work.lock().unwrap_or_else(|e| e.into_inner()).interim = true;
                            let mut l = logged.borrow_mut();
                            let head = s.split([':', '…']).next().unwrap_or(s);
                            if !l.starts_with(head) {
                                engine::log(&format!("add folder: {s} ({} ms)", started.elapsed().as_millis()));
                                *l = s.to_string();
                            }
                        };
                        let (_, a, added) = library::reconcile::add_folder(&db, &o, &folder_step).inspect_err(|e| engine::log(&format!("add folder: failed: {e}")))?;
                        engine::log(&format!("add folder: done, {} new, {} existing, {} subfolders ({} new)", added.new, added.existing, added.subfolders, added.new_subfolders));
                        // "+" counts as an import ("Zuletzt importiert"): `add_folder` marks its run
                        Ok(serde_json::json!({"kind": "folder", "folder": o, "sync": a.json(), "added": added.json()}))
                    }
                    "index" => Ok(serde_json::json!({"kind": "index"})),
                    // the answer to the question for held folders (held_folders_ui.rs)
                    "held" => held_folders_ui::run_answer(&db, &report),
                    "check" => {
                        let t = sysdirs::clock::Instant::now();
                        let a = library::reconcile::run(&db, None, &library::reconcile::Options { depth: library::reconcile::Depth::Full, write_now: None, progress: &sync_text, count: &sync_count, pause: &|| {}, ask_large: true, stop: Some(&stop) })?;
                        Ok(serde_json::json!({"kind": "check", "sync": a.json(), "duration_ms": t.elapsed().as_millis()}))
                    }
                    "rebuild" => {
                        let target = db.path.with_file_name("library-rebuild.sqlite");
                        let w = library::backup::roots_file(&db.path);
                        let k = db.info("lightroom_catalog").map(PathBuf::from);
                        let t = sysdirs::clock::Instant::now();
                        // the previous library stays as it is; a packed backup before the rebuild as well (a damaged
                        // library may refuse the check: then the file next to the rebuild is the safety)
                        report(&crate::tr("Sicherung der Bibliothek"));
                        if let Err(e) = library::backup::create_action_backup(&db, "rebuild") {
                            engine::log(&format!("rebuild: no backup before the rebuild: {e}"));
                        }
                        let mut v = library::backup::rebuild(&target, &w, k, &report)?;
                        v["kind"] = "rebuild".into();
                        v["file"] = serde_json::json!(target);
                        v["duration_ms"] = serde_json::json!(t.elapsed().as_millis());
                        return Ok(v);
                    }
                    // "Ordner neu einlesen": every file of this folder is checked, the rest of its root folder quickly
                    "sync_folder" => {
                        let dir = arg.as_deref().ok_or("sync_folder: no folder")?;
                        let root = db.root_to_path(dir).ok_or("Ordner nicht in der Bibliothek")?;
                        let whole = format!("{}/", library::nfc(dir.to_string_lossy().trim_end_matches('/')));
                        let rel = whole.strip_prefix(&root.path).unwrap_or("");
                        let a = library::reconcile::run_folder(&db, root.id, rel, &library::reconcile::Options { depth: library::reconcile::Depth::Quick, write_now: None, progress: &sync_text, count: &sync_count, pause: &sync_pause, ask_large: true, stop: Some(&stop) })?;
                        Ok(serde_json::json!({"kind": "sync", "asked": true, "sync": a.json()}))
                    }
                    _ => {
                        // one root folder (FSEvents/network drive) or all. Quick (unchanged folders are not checked
                        // file by file); a full check once a day while the user is away, or when asked for
                        let root = arg.as_deref().and_then(|p| db.root_to_path(p)).map(|s| s.id);
                        let depth = if kind == "sync_full" { library::reconcile::Depth::Full } else { library::reconcile::Depth::Quick };
                        let a = library::reconcile::run(&db, root, &library::reconcile::Options { depth, write_now: None, progress: &sync_text, count: &sync_count, pause: &sync_pause, ask_large: true, stop: Some(&stop) })?;
                        Ok(serde_json::json!({"kind": "sync", "sync": a.json()}))
                    }
                }
            })();
            // the post-processing (shooting data, texts, places, search index) is upkeep work of its own now
            // (`library::upkeep`): the job ends here, the upkeep thread continues in short pieces
            if outcome.is_ok() {
                library::upkeep::wake(matches!(kind, "index" | "lightroom" | "check"));
            }
            if stopped() {
                engine::log(&format!("library job {kind}: stopped after {} ms (view gone)", started.elapsed().as_millis()));
            }
            // report as a file (for "Show report")
            if let Ok(v) = &outcome {
                let dir = library::data_dir().join("reports");
                let _ = sysdirs::vfs::create_dir_all(&dir);
                let name = format!("{}-{}.json", v["kind"].as_str().unwrap_or("run"), library::now());
                let _ = sysdirs::vfs::write(dir.join(name), serde_json::to_string_pretty(v).unwrap_or_default());
            }
            let mut a = work.lock().unwrap_or_else(|e| e.into_inner());
            a.running = false;
            a.outcome = Some(outcome);
            c.request_repaint();
        });
    }

    /// The user's job that replaced an automatic one starts once that one has ended.
    fn start_pending(&mut self, ctx: &egui::Context) {
        if self.sync_deferred.is_some() && library::upkeep::may_run(Chore::Sync).is_ok() && !self.work.lock().unwrap_or_else(|e| e.into_inner()).running {
            if let Some((kind, root)) = self.sync_deferred.take() {
                self.start_job(ctx, kind, root);
            }
        }
        if self.pending_job.is_some() && !self.work.lock().unwrap_or_else(|e| e.into_inner()).running {
            if let Some((kind, arg)) = self.pending_job.take() {
                self.start_job(ctx, kind, arg);
            }
        }
    }

    fn check_work(&mut self) -> Option<Action> {
        // the search index just got built: a search typed meanwhile runs again at once (not only after the job's reload)
        let missing = INDEX_MISSING.load(Ordering::Relaxed);
        if std::mem::replace(&mut self.index_was_missing, missing) && !missing {
            self.query_for = None;
            self.refilter = true;
        }
        let (finished, interim, kind) = {
            let mut a = self.work.lock().unwrap_or_else(|e| e.into_inner());
            let interim = std::mem::take(&mut a.interim) | crate::upkeep::take_interim();
            // one result per call, the oldest first
            let (kind, finished) = if a.unread.is_empty() {
                (a.kind, a.outcome.take())
            } else {
                let (kind, outcome) = a.unread.remove(0);
                (kind, Some(outcome))
            };
            (finished, interim, kind)
        };
        // the upkeep thread finished a post-processing that committed capture dates: load once more
        if crate::upkeep::take_done_with_changes() && finished.is_none() {
            engine::log("library: reload after the post-processing");
            self.reload();
        }
        // a Lightroom run that could not read the catalog: the dialog shows it (with the path and the reason) and
        // keeps its import button disabled, instead of only a status line
        if let (Some(Err(e)), true) = (&finished, matches!(kind, "lightroom" | "lr_handover")) {
            if let Some(k) = self.lr_job_catalog.clone().filter(|_| e.contains("Katalog nicht lesbar") || e.contains("not a database") || e.contains("no such table")) {
                self.lr_failed = Some((k, e.clone()));
                self.lr_state = None;
                self.lr_window = true;
            }
        }
        // interim state of the capture dates (the grid sorts by them): reload at most every 30 s – each load reads the
        // whole library; the end of the run reloads anyway
        if interim && finished.is_none() && self.interim_loaded.is_none_or(|t| t.elapsed().as_secs() >= 30) {
            self.interim_loaded = Some(sysdirs::clock::Instant::now());
            engine::log(&format!("library: interim reload during job {kind}"));
            // the list follows when the load is adopted (`adopt_load` filters again)
            self.reload();
        }
        match finished? {
            Ok(v) => {
                let quiet = v["kind"] == "sync" || v["kind"] == "index";
                // previews turned on disk (rotation from Lightroom): read again
                let turned: HashSet<i64> = v["turned_files"].as_array().into_iter().flatten().filter_map(|f| f.as_i64()).collect();
                if !turned.is_empty() {
                    self.reload_previews(&turned);
                }
                if v["kind"] == "rebuild" {
                    return Some(self.swap_rebuild(&v));
                }
                // silent sync without changes: don't reload (no flicker)
                let nothing = sync_changed_nothing(&v, self.rows.iter().filter(|z| z.status == 1).count());
                // root folders the sync found unreachable: when they come back, the next round syncs them, also when
                // they were connected before the first round looked (start with the network drive still mounting)
                if v["kind"] == "sync" {
                    // a root folder entered since the view last loaded (by an import, another window) is not in
                    // `self.roots` yet: looked up in the library, else its mark was lost and the volume showed as
                    // connected until the next sync
                    let mut entered: Option<Vec<library::db::Root>> = None;
                    for o in v["sync"]["offline"].as_array().into_iter().flatten() {
                        let Some(p) = o["path"].as_str() else { continue };
                        let id = self.roots.iter().find(|s| s.path == p).map(|s| s.id).or_else(|| {
                            let all = entered.get_or_insert_with(|| self.db.as_ref().and_then(|d| d.roots().ok()).unwrap_or_default());
                            all.iter().find(|s| s.path == p).map(|s| s.id)
                        });
                        if let Some(id) = id {
                            self.offline_roots.insert(id);
                        }
                    }
                }
                if !nothing {
                    self.reload();
                }
                // new folders held back by the sync: the question (held_folders_ui.rs)
                if matches!(v["kind"].as_str(), Some("sync" | "check" | "lightroom" | "folder" | "held")) {
                    self.held_after_sync(&v);
                }
                if v["kind"] == "held" {
                    let n = v["added"].as_u64().unwrap_or(0) as usize;
                    if n > 0 {
                        self.duplicates_stale();
                    }
                    return Some(Action::Status(crate::trf!("{a} hinzugefügt, {b} ausgelassen", a = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")), b = crate::dialog::count(v["left_out"].as_u64().unwrap_or(0) as usize, crate::tr("Ordner"), crate::tr("Ordner")))));
                }
                // new files in a selection: one line, once per change
                let notice = if v["kind"] == "sync" || v["kind"] == "check" { folder_model_ui::selection_notice(&v) } else { None };
                // read again on request: always an answer
                if v["asked"] == true {
                    return Some(Action::ActivityDone { text: folder_read_text(&v["sync"], nothing).into(), target: None });
                }
                // silent sync without change: no message
                if nothing {
                    return notice.map(Action::Status);
                }
                if let Some(n) = notice.filter(|_| quiet) {
                    return Some(Action::Status(n));
                }
                if v["kind"] == "index" {
                    return None;
                }
                if quiet {
                    let a = &v["sync"];
                    return Some(Action::Status(crate::menu::i18n::sync_status(a["existing"].as_u64(), a["missing"].as_u64(), a["newly_added"].as_u64())));
                }
                // everything else answers in its own window
                if v["kind"] == "lightroom" || v["kind"] == "lr_handover" {
                    // the Lightroom dialog shows the new state and the result of the run
                    self.report = Some(v);
                    self.lr_state = None;
                    self.lr_failed = None;
                    // the check described the state before the run: done now
                    *self.lr_check.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    self.lr_window = true;
                } else {
                    // added folder: expanded, selected and in view; photos already elsewhere in the
                    // library named with "Zeigen"; the duplicate search is out of date
                    if v["kind"] == "folder" {
                        if let Some(dir) = v["folder"].as_str() {
                            self.reveal_after_reload(PathBuf::from(dir));
                        }
                        let ids = |k: &str| v["added"][k].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect::<Vec<i64>>()).unwrap_or_default();
                        let (new, others) = (ids("twins_new"), ids("twins_others"));
                        self.whole.twins = new.iter().chain(&others).copied().collect();
                        if v["added"]["new"].as_u64().unwrap_or(0) > 0 {
                            self.duplicates_stale();
                        }
                    }
                    // check of the library, added folder: result in its own dialog
                    self.dialog = Some(if v["kind"] == "folder" { folder_outcome(&v) } else { sync_outcome(if v["kind"] == "check" { crate::tr("Bibliothek geprüft") } else { crate::tr("Bibliothek aktualisiert") }, &v) });
                }
                None
            }
            // "+" in FOLDERS: always a window, also when it failed, with the reason
            Err(e) if kind == "folder" => {
                engine::log(&format!("add folder: failed: {e}"));
                let reason = if e.contains("locked") || e.contains("busy") { crate::tr("Die Bibliothek war gerade belegt. Bitte den Ordner noch einmal hinzufügen.").to_string() } else { crate::menu::i18n::tr_msg(&e).into_owned() };
                self.dialog = Some(Dialog::Error(crate::trf!("Ordner nicht hinzugefügt: {e}", e = reason)));
                None
            }
            // "database is locked": another part wrote longer than the timeout; the sync catches up later
            // stopped for a job of the user or because the view goes away: nothing to report
            Err(e) if e == library::reconcile::STOPPED => None,
            Err(e) if e.contains("locked") || e.contains("busy") => Some(Action::Status(crate::tr("Bibliothek belegt – abgebrochen").into())),
            Err(e) => Some(Action::Status(crate::trf!("Bibliothek: {e}", e = e))),
        }
    }

    // ───────────────────────────────────────────── Rating

    /// Target images: the selection (if the active image belongs to it), otherwise the active image.
    fn target(&self) -> Vec<i64> {
        match self.active {
            Some(a) if self.selection.contains(&a) && self.selection.len() > 1 => self.selection.iter().copied().collect(),
            Some(a) => vec![a],
            None => Vec::new(),
        }
    }

    fn rate(&mut self, stars: Option<u8>, flag: Option<i8>, label: Option<u8>, actions: &mut Vec<Action>) {
        let target = self.target();
        let new = self.rate_images(&target, stars, flag, label);
        if !new.is_empty() {
            actions.push(Action::Rated(new));
        }
    }

    /// Set the rating of these images immediately (grid, filter); database and sidecars in the
    /// background. Label: pressing the same key again removes it.
    /// Returns: new values (for the filmstrip).
    /// A rating changed outside the grid and is already saved (browser access): show it.
    pub fn show_rating(&mut self, image: i64, stars: u8, flag: i8, label: u8) {
        // the other half of a RAW+JPEG pair shows the same (shared rating)
        for b in [Some(image), self.pair_partner(image)].into_iter().flatten() {
            if let Some(&i) = self.index.get(&b) {
                let z = &mut Arc::make_mut(&mut self.rows)[i];
                z.stars = stars;
                z.flag = flag;
                z.label = label;
                if z.folder == VIEW_FOLDER {
                    self.keep_viewed_rating(b, (stars, flag, label));
                }
            }
        }
    }

    /// A rating of a photo of the viewed folder also into the rows kept for it (`viewed`): every reload of the library
    /// appends those again, and the folder's rescans start from them.
    fn keep_viewed_rating(&mut self, image: i64, (stars, flag, label): (u8, i8, u8)) {
        if let Some((_, kept)) = &mut self.viewed {
            if let Some(z) = kept.iter_mut().find(|z| z.image == image) {
                (z.stars, z.flag, z.label) = (stars, flag, label);
            }
        }
    }

    /// The other file of the RAW+JPEG pair `image` belongs to (whatever the switch "zusammen | einzeln"): the pair
    /// shares its marks.
    pub(super) fn pair_partner(&self, image: i64) -> Option<i64> {
        let z = &self.rows[*self.index.get(&image)?];
        if z.copy.is_some() {
            return None;
        }
        z.sidecar_jpeg.or(z.jpeg_for).filter(|b| self.index.contains_key(b))
    }

    /// Do all these photos (at least one) carry flag `n` (1 picked, −1 rejected)?
    pub(crate) fn all_flagged(&self, target: &[i64], n: i8) -> bool {
        let mut known = target.iter().filter_map(|b| self.index.get(b)).peekable();
        known.peek().is_some() && known.all(|&i| self.rows[i].flag == n)
    }

    pub fn rate_images(&mut self, target: &[i64], stars: Option<u8>, flag: Option<i8>, label: Option<u8>) -> Vec<crate::rating::Value> {
        let label = label.map(|e| {
            let all_same = target.iter().all(|b| self.index.get(b).is_some_and(|&i| self.rows[i].label == e));
            if all_same {
                0
            } else {
                e
            }
        });
        // a RAW+JPEG pair shares its rating (the RAW owns it, `library::pair_version`): both halves show the new
        // values, whichever was rated and also with "RAW+JPEG einzeln"
        let mut target = target.to_vec();
        let extra: Vec<i64> = target.iter().filter_map(|&b| self.pair_partner(b)).collect();
        for b in extra {
            if !target.contains(&b) {
                target.push(b);
            }
        }
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for b in &target {
            let Some(&i) = self.index.get(b) else { continue };
            let z = &mut Arc::make_mut(&mut self.rows)[i];
            old.push((*b, z.stars, z.flag, z.label));
            if let Some(s) = stars {
                z.stars = s;
            }
            if let Some(m) = flag {
                z.flag = m;
            }
            if let Some(e) = label {
                z.label = e;
            }
            new.push((*b, z.stars, z.flag, z.label));
        }
        if new.is_empty() || old == new {
            return new;
        }
        self.rating_undo.push(old);
        self.rating_at.push(crate::undo_order::tick());
        if self.rating_undo.len() > 200 {
            self.rating_undo.remove(0);
            self.rating_at.remove(0);
        }
        self.last_was_rating = true;
        self.stay_rated(&target);
        self.write_rating(&new);
        // filter again, but the active image stays until you move on
        self.refilter = true;
        new
    }

    /// Undo the last rating (⌘Z right after it). Returns: the restored values.
    pub fn undo_rating_change(&mut self) -> Option<Vec<crate::rating::Value>> {
        if !self.last_was_rating {
            return None;
        }
        let old = self.rating_undo.pop()?;
        let at = self.rating_at.pop();
        // a step of the stacks made together with this rating (tournament: the cover) goes back with it
        if let Some((_, m)) = self.manage.with_rating.filter(|l| Some(l.0) == at) {
            self.manage.with_rating = None;
            if self.manage.undo_at.last() == Some(&m) {
                self.manage_undo();
            }
        }
        for &(b, s, m, e) in &old {
            if let Some(&i) = self.index.get(&b) {
                let z = &mut Arc::make_mut(&mut self.rows)[i];
                (z.stars, z.flag, z.label) = (s, m, e);
            }
        }
        self.last_was_rating = !self.rating_undo.is_empty();
        self.write_rating(&old);
        self.refilter = true;
        Some(old)
    }

    /// When the rating change ⌘Z would take back was made (`None`: none left).
    pub fn rating_stamp(&self) -> Option<u64> {
        self.rating_at.last().copied()
    }

    /// ⌘Z chose the rating as the most recent action: take it back even if other actions were flagged since.
    pub fn rating_recent(&mut self) {
        self.last_was_rating = !self.rating_undo.is_empty();
    }

    /// When the step ⌘Z of the library takes back was made: the management (collections, keywords …) or a move of
    /// this session (`None`: nothing of this session to take back).
    pub fn external_stamp(&self) -> Option<u64> {
        self.manage.undo_at.last().copied().max(self.moves.last().map(|m| m.0))
    }

    /// Another undoable action (slider, move) came after the last rating.
    pub fn rating_not_recent(&mut self) {
        self.last_was_rating = false;
    }

    /// Is this image still being written? (Then the rating in memory applies.)
    pub fn rating_pending(&self, image: i64) -> bool {
        self.writer.writing(image)
    }

    /// Sidecars still to write next to the photos (0 while writing them is off).
    pub fn sidecars_waiting(&self) -> usize {
        self.pending_sidecars
    }

    pub fn ratings_written(&self) -> bool {
        self.writer.all_written()
    }

    /// Ratings and other library writes all carried out, and none waiting for its turn (closing the window waits for it)?
    pub fn writes_finished(&self) -> bool {
        self.writes_carried_out() && !self.reorder.line.pending()
    }

    /// Ratings and other library writes handed to the writer threads all carried out (at the very end: no frame runs any
    /// more that could start a waiting one)?
    pub fn writes_carried_out(&self) -> bool {
        self.writer.all_written() && self.db_writer.all_written()
    }

    /// Write jobs: library (database + sidecars of existing files) or, for
    /// "View folder", the sidecar directly.
    fn write_rating(&mut self, values: &[crate::rating::Value]) {
        use crate::rating::Task;
        self.loader.rated(values.iter().map(|w| w.0));
        let mut lib_entries = Vec::new();
        let mut sidecar = Vec::new();
        for w in values {
            let Some(&i) = self.index.get(&w.0) else { continue };
            let z = &self.rows[i];
            if z.folder == VIEW_FOLDER {
                // the kept rows of the viewed folder follow (a reload of the library puts them back: issue #5, marks
                // vanished after a while and came back only with a restart)
                let (image, values) = (z.image, (w.1, w.2, w.3));
                self.keep_viewed_rating(image, values);
                // always into the sidecar next to the photo, never into the original
                let z = &self.rows[i];
                let a = Task::File { image: w.0, path: self.path_of(z), format: z.format.clone(), copy: z.copy.clone(), value: (w.1, w.2, w.3) };
                self.writer.send(a);
                continue;
            }
            lib_entries.push(*w);
            // location not reachable (2): the sidecar write waits in the queue (`library::location`);
            // missing file: database only
            if matches!(z.status, 0 | 2) && !sidecar.contains(&z.file) {
                sidecar.push(z.file);
            }
        }
        if !lib_entries.is_empty() && self.db.is_some() {
            self.writer.send(Task::Library { values: lib_entries, sidecar });
        }
    }

    /// Double-click: single image (even non-developable files show the large preview there).
    fn open(&mut self, image: i64, actions: &mut Vec<Action>) {
        if !self.index.contains_key(&image) {
            return;
        }
        actions.push(Action::Develop);
    }

    /// Row table of the grid as last drawn (built afresh with the last pitches when the list or the column count
    /// changed since).
    pub(crate) fn grid_rows_now(&self) -> std::rc::Rc<crate::grid_rows::RowTable> {
        self.grid_rows.now(self.grid_shape(), self.columns, self.grid_cell)
    }

    /// The list as the row table sees it: group dividers when they apply and the groups are those of this list.
    fn grid_shape(&self) -> crate::grid_rows::Shape<'_> {
        let heads = (self.group_dividers && self.jump_bar_applies()).then(|| self.jump_bar.groups(self.visible_gen)).flatten();
        crate::grid_rows::Shape { total: self.visible.len(), sem_from: self.sem_from, heads: heads.map(|groups| crate::grid_rows::Heads { generation: self.visible_gen, groups }) }
    }

    /// Groups of the list as sorted (one source for the jump bar and the dividers), built when the list changed.
    fn refresh_groups(&mut self) {
        if self.jump_bar_applies() && (self.jump_bar.on || self.group_dividers) && !self.jump_bar.is_built_for(self.visible_gen) {
            let grouping = crate::grid_groups::grouping(self.group_keys(self.sort_shown()));
            self.jump_bar.refresh(self.visible_gen, || grouping);
        }
    }

    /// The group keys of the visible photos, in list order, for the sort order `order`.
    fn group_keys(&self, order: SortOrder) -> Vec<crate::grid_groups::GroupKey> {
        use crate::grid_groups as g;
        let rows = &self.rows;
        match order {
            SortOrder::CaptureTime => self.visible.iter().map(|&i| g::GroupKey::month_of(rows.get(i).and_then(|z| z.capture.as_deref()))).collect(),
            SortOrder::Name => {
                let names: Vec<&str> = self.visible.iter().map(|&i| rows.get(i).map_or("", |z| z.name.as_str())).collect();
                g::name_keys(&names)
            }
            SortOrder::Stars => self.visible.iter().map(|&i| g::star_key(rows.get(i).map_or(0, |z| z.stars))).collect(),
            SortOrder::Aesthetic => self.visible.iter().map(|&i| g::band_key(rows.get(i).and_then(|z| z.aesthetic))).collect(),
            SortOrder::Field(id) => self.field_group_keys(id),
            // chapters and "Beiseite" (`jump_bar_applies`: only where the sequence has groups)
            SortOrder::Own => self.own_group_keys(),
        }
    }

    /// ↑/↓ in the grid: the position one row up or down from `pos` (dividers skipped).
    fn vertical_delta(&self, pos: usize, down: bool) -> isize {
        self.grid_rows_now().vertical(pos, down) as isize - pos as isize
    }

    /// Step in the grid (arrow keys, ⇧ after rating).
    pub fn step_external(&mut self, d: isize) {
        self.step(d);
    }

    /// ↑/↓ in the grid: one row up or down (same column, dividers skipped); `extend`: ⇧ extends the selection.
    pub fn step_row_external(&mut self, down: bool, extend: bool) {
        let from = if extend { self.ext_ends().map(|(_, h)| h) } else { self.step_from() };
        let d = from.map_or(if down { 1 } else { -1 }, |p| self.vertical_delta(p, down));
        if extend {
            self.extend_external(d);
        } else {
            self.step(d);
        }
    }

    /// Home/End/Page Up/Page Down in the grid (page_nav.rs): the active photo goes to the target; `extend` (⇧) moves
    /// the end of the selection there instead.
    pub fn jump_external(&mut self, jump: crate::page_nav::Jump, extend: bool) {
        let from = if extend { self.ext_ends().map(|(_, h)| h) } else { self.step_from() }.unwrap_or(0);
        let table = self.grid_rows_now();
        let rows = crate::page_nav::rows_per_page(self.grid_view_h - table.head_cover(), table.pitch());
        let d = crate::page_nav::grid_target(&table, from, jump, rows) as isize - from as isize;
        if extend {
            self.extend_external(d);
        } else {
            self.step(d);
        }
    }

    /// Anchor and moving end of a ⇧ extension (list positions).
    fn ext_ends(&self) -> Option<(usize, usize)> {
        if self.visible.is_empty() {
            return None;
        }
        let now = self.selected_ids();
        let kept = self.sel_ext.as_ref().filter(|e| e.made == now && self.active == Some(e.anchor)).and_then(|e| Some((self.position_of(e.anchor)?, self.position_of(e.head)?)));
        Some(kept.unwrap_or_else(|| {
            let a = self.active.and_then(|a| self.position_of(a)).unwrap_or(0);
            let chosen: Vec<usize> = now.iter().filter_map(|&b| self.position_of(b)).collect();
            crate::library_select::start_state(a, &chosen)
        }))
    }

    /// Position a plain step starts from.
    fn step_from(&self) -> Option<usize> {
        let current = self.sel_ext.as_ref().filter(|e| self.active == Some(e.anchor) && e.made == self.selected_ids()).map(|e| e.head).or(self.active);
        current.and_then(|a| self.visible.iter().position(|&i| self.rows[i].image == a))
    }

    /// Flags of the photos of the view in their order and the position of the active one (auto advance).
    pub fn view_flags(&self) -> Option<(Vec<i8>, usize)> {
        let p = self.position_of(self.active?)?;
        Some((self.visible.iter().map(|&i| self.rows[i].flag).collect(), p))
    }

    /// What counts as selected now: the selection, or just the active photo (a single photo is not stored in
    /// `selection`), or nothing.
    fn selected_ids(&self) -> HashSet<i64> {
        if self.nothing_selected {
            HashSet::new()
        } else if self.selection.is_empty() {
            self.active.into_iter().collect()
        } else {
            self.selection.clone()
        }
    }

    fn position_of(&self, image: i64) -> Option<usize> {
        self.visible.iter().position(|&i| self.rows[i].image == image)
    }

    /// ⇧+arrow: extend the selection from the anchor (the active photo when it started) towards the arrow;
    /// the opposite direction shrinks it back. `d`: ±1 (←/→) or ±columns (↑/↓). The anchor stays active;
    /// the moving end is scrolled into view.
    pub fn extend_external(&mut self, d: isize) {
        use crate::library_select as sel;
        let n = self.visible.len();
        if n == 0 {
            return;
        }
        let Some((anchor, head)) = self.ext_ends() else { return };
        let head = sel::next_head(head, d, n);
        let images: Vec<i64> = sel::span(anchor, head).map(|p| self.rows[self.visible[p]].image).collect();
        let (anchor_image, head_image) = (self.rows[self.visible[anchor]].image, self.rows[self.visible[head]].image);
        let made: HashSet<i64> = images.iter().copied().collect();
        self.selection = if images.len() > 1 { made.clone() } else { HashSet::new() };
        self.active = Some(anchor_image);
        self.nothing_selected = false;
        self.to_active = true;
        self.zoom100 = false;
        self.pan = egui::Vec2::ZERO;
        self.sel_ext = Some(sel::Ext { anchor: anchor_image, head: head_image, made });
    }

    /// Rubber band on free space of the grid: press and drag selects the photos the frame touches (⇧ adds, ⌘ toggles).
    /// Works from the position in rows and columns, not from what was drawn. Returns `true` while a band is dragged
    /// or when one just ended (then the release is no click on free space).
    fn band_update(&mut self, ui: &egui::Ui, view: egui::Rect, geo: crate::library_select::GridGeometry) -> bool {
        use crate::library_select as sel;
        let (pressed, down, pos, dt) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.latest_pos(), i.stable_dt.min(0.1)));
        let mods = crate::click_mods::at_press(ui.ctx());
        let offset = self.grid_y;
        let to_content = |p: egui::Pos2| egui::pos2(p.x - view.left(), p.y - view.top() + offset);
        let (down, pos) = match self.band_test {
            Some((a, b)) => {
                if self.band.is_none() {
                    self.band = Some(sel::Band { origin: a, pointer: egui::pos2(view.left() + b.x, view.top() + b.y - offset), mode: sel::BandMode::Replace, before: HashSet::new(), moved: false });
                }
                (true, self.band.as_ref().map(|x| x.pointer))
            }
            None => (down, pos),
        };
        if self.band.is_none() && pressed {
            if let Some(p) = pos {
                // Free space starts a normal band; Shift also permits starting on a photo.
                if view.contains(p) && !crate::sticky::covers(ui.ctx(), p) && p.x < view.right() - 14.0 && ui.rect_contains_pointer(view) && (mods.shift || geo.position_at(to_content(p)).is_none()) {
                    let mode = if mods.shift { sel::BandMode::Add } else { sel::band_mode(false, mods.command) };
                    self.band = Some(sel::Band { origin: to_content(p), pointer: p, mode, before: self.selected_ids(), moved: false });
                }
            }
        }
        let Some(mut b) = self.band.take() else { return false };
        if !down {
            // released: the selection stays as the last frame made it
            return b.moved;
        }
        if let Some(p) = pos {
            b.pointer = p;
        }
        let end = to_content(b.pointer);
        if !b.moved && (end - b.origin).length() > sel::BAND_THRESHOLD {
            b.moved = true;
        }
        if b.moved {
            self.sel_ext = None;
            let r = egui::Rect::from_two_pos(b.origin, end);
            let touched: Vec<i64> = geo.touched(r).into_iter().filter_map(|p| self.visible.get(p)).map(|&i| self.rows[i].image).collect();
            let result = sel::band_result(&b.before, &touched, b.mode);
            if result.len() > 1 {
                if self.active.is_none_or(|a| !result.contains(&a)) {
                    self.active = result.iter().filter_map(|&x| self.position_of(x).map(|p| (p, x))).min().map(|(_, x)| x);
                }
                self.selection = result;
                self.nothing_selected = false;
            } else if let Some(&only) = result.iter().next() {
                self.selection.clear();
                self.active = Some(only);
                self.nothing_selected = false;
            } else {
                self.selection.clear();
                self.nothing_selected = true;
            }
            // frame (clipped to the view), scrolls with the content
            let screen = egui::Rect::from_min_max(
                egui::pos2(view.left() + r.min.x, view.top() + r.min.y - offset),
                egui::pos2(view.left() + r.max.x, view.top() + r.max.y - offset),
            );
            let p = ui.painter_at(view);
            p.rect_filled(screen, 0.0, crate::lr::overlay(0x1c));
            p.rect_stroke(screen, 0.0, egui::Stroke::new(1.0, crate::lr::gray(0xb4)), egui::StrokeKind::Inside);
            // near or beyond the top/bottom edge the view follows, calmly
            let speed = sel::autoscroll_speed(b.pointer.y, view.top(), view.bottom());
            if speed != 0.0 {
                self.band_scroll = Some((offset + speed * dt).max(0.0));
                ui.ctx().request_repaint();
            }
        }
        self.band = Some(b);
        true
    }

    fn step(&mut self, d: isize) {
        let pos = self.step_from();
        self.sel_ext = None;
        let new = match pos {
            Some(p) => (p as isize + d).clamp(0, self.visible.len() as isize - 1) as usize,
            None => 0,
        };
        if let Some(&i) = self.visible.get(new) {
            self.active = Some(self.rows[i].image);
            self.nothing_selected = false;
            self.selection.clear();
            self.to_active = true;
            self.zoom100 = false;
            self.pan = egui::Vec2::ZERO;
        }
    }

    // ───────────────────────────────────────────── Keys

    /// ⌘A in the menu: select all visible photos.
    /// Select exactly these photos (a click on an export of the history); those the library does not hold or the filters
    /// hide stay out. Returns how many are selected.
    pub fn select_images(&mut self, images: &HashSet<i64>) -> usize {
        self.sel_ext = None;
        let shown: Vec<i64> = self.visible.iter().map(|&i| self.rows[i].image).filter(|i| images.contains(i)).collect();
        self.selection = if shown.len() > 1 { shown.iter().copied().collect() } else { HashSet::new() };
        self.nothing_selected = shown.is_empty();
        if let Some(&first) = shown.first() {
            self.active = Some(first);
            self.to_active = true;
        }
        shown.len()
    }

    /// Is the source the one of this state of export?
    pub fn shows_export_state(&self, state: ExportState) -> bool {
        self.source == Source::ExportState(state)
    }

    /// Show exactly these photos as a source of their own ("Seit Export geändert", "Noch nicht exportiert").
    pub fn show_export_state(&mut self, state: ExportState, images: HashSet<i64>) {
        self.export_state_set = images;
        self.set_source(Source::ExportState(state));
    }

    pub fn select_all(&mut self) {
        self.sel_ext = None;
        self.selection = self.visible.iter().map(|&i| self.rows[i].image).collect();
        self.nothing_selected = false;
        if self.active.is_none_or(|a| !self.selection.contains(&a)) {
            self.active = self.visible.first().map(|&i| self.rows[i].image);
        }
    }

    /// Is a photo of the view flagged as picked?
    pub fn shows_picked(&self) -> bool {
        self.visible.iter().any(|&i| self.rows[i].flag == 1)
    }

    /// "Markierte auswählen": the picked photos of the view and nothing else (none there: nothing changes).
    pub fn select_picked(&mut self) {
        let picked: Vec<i64> = self.visible.iter().map(|&i| &self.rows[i]).filter(|z| z.flag == 1).map(|z| z.image).collect();
        let Some(&first) = picked.first() else { return };
        self.sel_ext = None;
        self.selection = picked.into_iter().collect();
        self.nothing_selected = false;
        if self.active.is_none_or(|a| !self.selection.contains(&a)) {
            self.active = Some(first);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (cmd, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        let p = |k: egui::Key| ctx.input(|i| i.key_pressed(k));
        // the comparison has its own keys (photo_compare_ui.rs, handled by the app)
        if self.compare.is_some() {
            return;
        }
        if cmd {
            if crate::shortcuts::pressed(ctx, "virtual_copy") {
                self.menu(Menu::VirtualCopy, ctx, actions);
            }
            if p(egui::Key::Z) && !shift {
                match self.undo_rating_change() {
                    Some(old) => {
                        actions.push(Action::Rated(old));
                    }
                    None => self.undo(actions),
                }
            }
            if p(egui::Key::A) {
                self.select_all();
            }
            // not ⇧⌘D: that is a virtual copy
            if p(egui::Key::D) && !shift {
                self.clear_selection();
            }
            return;
        }
        // Esc in the grid, when nothing else needs it (no fullscreen to leave): nothing selected any more
        // (choosing photos for a stack: back into it)
        if self.picking.is_some() && p(egui::Key::Escape) && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
            return actions.push(Action::PickEnd { take: false });
        }
        // Esc first leaves "Similar photos" / "Duplicates" (the chip shows it), then clears the selection
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        if p(egui::Key::Escape) && !fullscreen && self.leave_special_source() {
        } else if p(egui::Key::Escape) && !self.nothing_selected && !fullscreen {
            self.clear_selection();
        }
        // ⌥J / ⌥H: jump bar and group headings (library_grid_menu.rs); the menu bar mirrors them
        self.grid_switch_keys(ctx);
        // ⇧F: the filter row open/closed (1.7; until the filter block of stage 4 it opens the metadata columns)
        if crate::shortcuts::pressed(ctx, "filter_row") {
            self.columns_open = !self.columns_open;
            self.refilter = true;
        }
        // F2 as in the context menu: not for a photo without a file at hand
        if crate::shortcuts::pressed(ctx, "rename") && self.active.is_some_and(|a| !self.is_merged_image(a) && self.index.get(&a).is_some_and(|&i| self.rows[i].status == 0)) {
            self.menu(Menu::Rename, ctx, actions);
        }
        // arrows and rating keys: in event order in `App::shortcuts_ordered`
        // ↩ on a collapsed stack opens it (the keyboard's double click of the filmstrip, library_series.rs); otherwise
        // ↩ opens the single photo as before
        if ctx.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.is_none()) && self.enter_expand() {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        }
        // single image: Return/Space/D (workspace without modules, the app switches the view)
        if p(egui::Key::Enter) || p(egui::Key::Space) || p(egui::Key::D) {
            if self.active.is_some_and(|a| self.index.contains_key(&a)) {
                actions.push(Action::Develop);
                // The key is used up: the single image view handles its keys in the same frame, where Space
                // would otherwise at once switch to 100 % (a crop from the middle instead of the whole photo).
                ctx.input_mut(|i| {
                    for k in [egui::Key::Enter, egui::Key::Space, egui::Key::D] {
                        i.consume_key(egui::Modifiers::NONE, k);
                    }
                });
            }
        }
    }

    // ───────────────────────────────────────────── Parts for the workspace

    /// Per frame before drawing: fetch background work, grid keys, filter the list.
    pub fn prepare(&mut self, ctx: &egui::Context, shortcuts: bool) -> Vec<Action> {
        self.heal_visible();
        let mut actions = Vec::new();
        if let Some(a) = self.check_work() {
            actions.push(a);
        }
        self.start_pending(ctx);
        self.take_added_folders(ctx);
        if let Some(t) = self.queued_notice.take() {
            actions.push(Action::Status(t));
        }
        for f in self.writer.error() {
            actions.push(Action::Status(f));
        }
        self.quick_ctx.get_or_insert_with(|| ctx.clone());
        if LIGHTROOM_REQUEST.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.lr_window = true;
        }
        if CAPTURE_ONE_REQUEST.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.foreign_catalog_open();
        }
        *JOB_NOW.lock().unwrap_or_else(|e| e.into_inner()) = self.running_blocking();
        let request = MAINTENANCE_REQUEST.lock().unwrap_or_else(|e| e.into_inner()).take();
        match request {
            // a job is running: the check starts right after it (instead of being dropped)
            Some("check") if self.running_blocking().is_some() => *MAINTENANCE_REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = request,
            Some("check") => self.start_job(ctx, "check", None),
            Some("rebuild") => self.rebuild_confirm = true,
            _ => {}
        }
        self.quick_feedback(&mut actions);
        for finished in self.db_writer.fetch(ctx) {
            finished(self, &mut actions);
        }
        self.poll_load(&mut actions);
        self.view_poll(ctx, &mut actions);
        self.view_exif_poll(ctx);
        self.poll_facets();
        self.poll_facets_texts();
        // the view and its filters are remembered from every view (a filter can change in Develop too)
        self.remember_view(ctx);
        {
            let _t = crate::frame_watch::section("library: textures");
            self.results(ctx);
        }
        if !self.preview_cleanup.load(Ordering::SeqCst) {
            self.preview_requests();
        }
        if shortcuts {
            self.shortcuts(ctx, &mut actions);
        }
        self.similar_continue(ctx);
        crate::apple_photos_ui::update(ctx);
        crate::apple_photos_ui::held_dialog(ctx);
        if crate::apple_photos_ui::reload_needed() {
            // the list follows when the load is adopted (`adopt_load` filters again)
            self.reload();
        }
        if reload_test_due() {
            // the list follows when the load is adopted (`adopt_load` filters again)
            self.reload();
        }
        // A finished background search replaces the shown result in one go
        if let Some(done) = self.search_job.poll(ctx, &self.rows, &self.folder_paths, self.search_catalog()) {
            if self.filter.text.trim() == done.text {
                self.take_search(done);
            }
        }
        // the sort a load deferred while an import runs: once the interval has passed or the import is over
        let now = sysdirs::clock::Instant::now();
        let importing = library::import_service::active();
        if self.resort_gate.trailing_due(now, importing) {
            self.refilter = true;
        } else if let Some(wait) = self.resort_gate.wait(now) {
            ctx.request_repaint_after(wait);
        }
        self.apply_filter();
        // moves by key that waited for the sorted list (grid_sequence_writes.rs)
        self.next_sequence_write();
        self.background();
        actions
    }

    /// Left panel: sources (catalog, folders, collections, keywords).
    pub fn sources(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let _t = crate::frame_watch::section("library: sources");
        self.left_panel(ui, &ctx);
    }

    /// "Info" tab: rating, metadata, AI, keywords, collections.
    pub fn info(&mut self, ui: &mut egui::Ui, in_grid: bool, side: crate::panel_zones::Side) -> Vec<Action> {
        let mut actions = Vec::new();
        let _t = crate::frame_watch::section("library: info");
        if in_grid && crate::people_ui::is_open() {
            // people view: navigator with the chosen face, below it the details of its photo
            Section::new("Navigator").show(ui, |ui| crate::people_ui::navigator(ui));
            let shown = crate::people_ui::focus_image().filter(|i| self.index.contains_key(i));
            // the library's own choice stays as it is (the grid finds it again when the people view closes)
            let kept = (self.active, std::mem::take(&mut self.selection), self.jump_request);
            self.active = shown;
            self.right(ui, &mut actions, false, side);
            self.active = kept.0;
            self.selection = kept.1;
            self.jump_request = kept.2;
            return actions;
        }
        self.right(ui, &mut actions, in_grid, side);
        actions
    }

    /// The photo of the face chosen in the people view – while it is open the current photo of the app (ratings, tool
    /// rail, Develop). `None`: the view is closed or no single face is chosen.
    pub fn people_focus(&self) -> Option<i64> {
        crate::people_ui::is_open().then(crate::people_ui::focus_image).flatten().filter(|i| self.index.contains_key(i))
    }

    /// From the people view to Develop: the chosen face's photo becomes the active one, shown in its folder (the
    /// filmstrip there); the people view and the grid as they were come back with [`Self::resume_people`].
    pub fn people_to_develop(&mut self) {
        if !crate::people_ui::is_open() {
            return;
        }
        let focus = self.people_focus();
        let back = (self.source.clone(), self.active, self.selection.clone(), self.nothing_selected);
        // leave the view first (it notes whether the large photo was shown), then choose the folder
        crate::people_ui::suspend();
        if let Some(image) = focus {
            self.show_folder(image);
            // column filters or a search that hide the photo: off, so that Develop shows exactly this photo
            if self.position_of(image).is_none() {
                self.reset_all_filters();
                self.filter.text.clear();
                self.apply_filter();
                self.active = Some(image);
                self.to_active = true;
            }
        }
        crate::people_ui::suspend();
        self.people_return = Some(back);
    }

    /// Tests: stars of a photo as the library holds them.
    #[cfg(test)]
    pub fn stars_of(&self, image: i64) -> Option<u8> {
        self.index.get(&image).map(|&i| self.rows[i].stars)
    }

    /// Left for Develop from the people view and not yet back?
    pub fn people_pending(&self) -> bool {
        crate::people_ui::resume_pending()
    }

    /// Back to the grid from Develop: the people view comes back as it was if Develop was opened from it – the same
    /// person, face, filters and scroll position; below it the grid's source and choice from before.
    pub fn resume_people(&mut self) {
        if !crate::people_ui::resume_pending() {
            self.people_return = None;
            return;
        }
        if let Some((source, active, selection, nothing)) = self.people_return.take() {
            // choosing the source closes the people view and forgets the way back: mark it again right after
            self.set_source(source);
            self.apply_filter();
            self.active = active;
            self.selection = selection;
            self.nothing_selected = nothing;
            self.to_active = true;
            crate::people_ui::suspend();
        }
        if crate::people_ui::resume() {
            self.pairs.open = false;
            self.loupe = false;
        }
    }

    /// Centre in the grid: filter bar and grid.
    pub fn grid_center(&mut self, ui: &mut egui::Ui) -> Vec<Action> {
        let mut actions = Vec::new();
        self.centre_width = ui.available_width();
        self.lights_keep = Some(ui.max_rect());
        let clip = ui.clip_rect().intersect(ui.max_rect().expand2(egui::vec2(8.0, 6.0)));
        ui.set_clip_rect(clip);
        self.loupe = false;
        if !self.pairs.open && !crate::people_ui::is_open() && std::mem::take(&mut self.people_stale) {
            self.reload();
        }
        // special views instead of the photo grid (RAW+JPEG twice, people, not in the library, duplicates as groups):
        // 1.7 gives them the same frame as the grid – their head as a surface like the filter block (drawn by each
        // view) and the bottom bar with the place and a count
        let special = self.pairs.open || crate::people_ui::is_open() || self.source == Source::NotInCatalog || (self.source == Source::Duplicates && !self.dupes.grid);
        if special {
            let avail = ui.available_rect_before_wrap();
            let bar = egui::Rect::from_min_max(egui::pos2(avail.left(), avail.bottom() - lr::TOOLBAR_H), avail.max);
            let body = egui::Rect::from_min_max(avail.min, egui::pos2(avail.right(), (bar.top() - lr::GAP).max(avail.top())));
            self.lights_keep = Some(body);
            let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
            body_ui.set_clip_rect(body_ui.clip_rect().intersect(body.expand2(egui::vec2(8.0, 0.0))));
            self.special_bar = None;
            let people = self.special_center(&mut body_ui, &mut actions);
            ui.painter().rect_filled(bar, lr::RADIUS_SURFACE, lr::PANEL());
            let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(4.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            bar_ui.set_clip_rect(bar);
            if people {
                crate::people_ui::bottom_bar(&mut bar_ui);
            } else {
                let (place, count) = self.special_bar.take().unwrap_or_default();
                special_bar_text(&mut bar_ui, &place, &count);
            }
            ui.allocate_rect(avail, egui::Sense::hover());
            return actions;
        }
        let spacing_y;
        {
            let _t = crate::frame_watch::section("library: filter bar");
            // 1.7: the filter block is a surface of its own above the grid, exactly [`lr::GAP`] above the grid (no
            // item spacing between its rows or after it; the grid keeps its own spacing below)
            spacing_y = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.0;
            lr::surface(egui::Margin { bottom: lr::GAP_I, ..Default::default() }, egui::Margin::symmetric(4, 0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let w = self.centre_width;
                self.centre_width = ui.available_width();
                self.filter_bar(ui);
                self.centre_width = w;
            });
        }
        // the rule of the smart collection shown (smart_rule_strip.rs)
        self.smart_rule_strip(ui);
        ui.spacing_mut().item_spacing.y = spacing_y;
        // 1.7: the bottom bar (place, count, preview size, turn) is a surface of its own below the grid
        let avail = ui.available_rect_before_wrap();
        let bar = egui::Rect::from_min_max(egui::pos2(avail.left(), avail.bottom() - lr::TOOLBAR_H), avail.max);
        let grid = egui::Rect::from_min_max(avail.min, egui::pos2(avail.right(), (bar.top() - lr::GAP).max(avail.top())));
        ui.painter().rect_filled(bar, lr::RADIUS_SURFACE, lr::PANEL());
        {
            let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(4.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let w = self.centre_width;
            self.centre_width = bar_ui.available_width();
            self.bottom_bar(&mut bar_ui);
            self.centre_width = w;
        }
        // the lights (L) leave the grid lit, not the filter block above it
        self.lights_keep = Some(grid);
        let mut grid_ui = ui.new_child(egui::UiBuilder::new().max_rect(grid).layout(egui::Layout::top_down(egui::Align::Min)));
        grid_ui.set_clip_rect(grid_ui.clip_rect().intersect(grid.expand2(egui::vec2(8.0, 0.0))));
        self.not_in_catalog_banner(&mut grid_ui);
        self.dupes_banner(&mut grid_ui);
        self.foreign_band(&mut grid_ui);
        {
            let _t = crate::frame_watch::section("library: grid");
            self.raster(&mut grid_ui, &mut actions);
        }
        ui.allocate_rect(avail, egui::Sense::hover());
        actions
    }

    /// The special views in the area above the bottom bar; `true` for the people view (it draws its own bar).
    fn special_center(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) -> bool {
        // RAW+JPEG twice: own view instead of the photo grid
        if self.pairs.open {
            self.pairs_center(ui);
            return false;
        }
        // people: own view instead of the photo grid
        if crate::people_ui::is_open() {
            let people = crate::people_ui::view(ui, self.db.as_ref());
            // names changed: the photos are re-read once the view is left (not after every answer)
            self.people_stale |= people.changed;
            if people.counts_changed {
                self.review_checked = None;
            }
            if self.people_stale && (people.search.is_some() || people.open.is_some()) {
                self.people_stale = false;
                self.reload();
            }
            if let Some(t) = people.search {
                self.filter.text = t;
                self.search_in_source = false;
                self.refilter = true;
                self.review_checked = None;
            }
            // Develop with the chosen face's photo: `App::to_single_image` → `people_to_develop`
            if people.open.is_some() {
                actions.push(Action::Develop);
            }
            return true;
        }
        if self.source == Source::NotInCatalog {
            self.not_in_catalog_center(ui);
            return false;
        }
        // Duplicates as groups side by side (library_dupes.rs); "Als Raster" shows the grid
        self.dupes_center(ui);
        false
    }

    /// After drawing: windows and maintenance.
    pub fn after(&mut self, ctx: &egui::Context) -> Vec<Action> {
        let mut actions = Vec::new();
        self.lr_dialog(ctx);
        self.foreign_catalog_dialog(ctx);
        self.rebuild_dialog(ctx);
        self.missing_dialog(ctx);
        self.quick_dialogs(ctx);
        self.smart_rule_dialog(ctx);
        self.kw_set_dialog(ctx);
        self.face_model_dialog(ctx);
        self.dialogs(ctx, &mut actions);
        self.metadata_copy_frame(ctx, &mut actions);
        self.batch_rename_frame(ctx, &mut actions);
        self.collection_exchange_dialogs();
        self.manage_dialogs(ctx, &mut actions);
        self.pairs_dialogs(ctx);
        self.dupes_dialogs(ctx, &mut actions);
        self.series_dialogs(ctx, &mut actions);
        self.best_poll(ctx, &mut actions);
        self.best_dialogs(ctx);
        self.series_accept_dialog(ctx);
        self.series_off_frame();
        self.paint_drag(ctx);
        let cache = self.generator.as_ref().map(|g| g.cache().clone());
        let job = self.running();
        let (roots, folders) = (&self.roots, &self.folder);
        let folder_of = |p: &Path| -> Option<i64> {
            let s = format!("{}/", library::nfc(p.to_string_lossy().trim_end_matches('/')));
            folders.iter().find(|o| roots.iter().any(|r| r.id == o.root && format!("{}{}", r.path, o.path) == s)).map(|o| o.id)
        };
        let moved = self.move_folder.update(ctx, cache.clone(), job.as_ref(), &folder_of);
        let relinked = self.relink.update(ctx, cache, job.as_ref(), &folder_of);
        if self.move_folder.take_reload() && moved.is_none() {
            // a move job paused or stopped: the folders done so far are at the target
            self.reload();
        }
        if let Some(d) = moved {
            self.reload();
            if d.verdict != crate::dialog::Verdict::Red {
                actions.push(Action::ActivityDone { text: format!("{} · {}", d.title, d.summary).into(), target: None });
            }
            self.dialog = Some(Dialog::Outcome { title: d.title, verdict: d.verdict, summary: d.summary, rows: d.rows, details: d.details });
        }
        if self.dialog.is_none() {
            if let Some(m) = crate::move_folder_ui::take_resumed().filter(|m| !m.is_empty()) {
                self.reload();
                self.dialog = Some(Dialog::Outcome {
                    title: crate::tr("Unterbrochene Vorgänge").to_string(),
                    verdict: crate::dialog::Verdict::Yellow,
                    summary: crate::tr("Beim letzten Beenden unterbrochenes Verschieben oder Umbenennen wurde abgeschlossen bzw. zurückgenommen.").to_string(),
                    rows: m,
                    details: Vec::new(),
                });
            }
        }
        if let Some(r) = relinked {
            let d = r.done;
            self.reload();
            // sync the root folder: photos still missing, new ones in the folder
            if let Some(p) = r.sync_root.filter(|_| engine::env::var_os("GRAINEO_LIBRARY_NO_SYNC").is_none()) {
                if self.work.lock().unwrap_or_else(|e| e.into_inner()).running {
                    self.changed_since.get_or_insert(sysdirs::clock::Instant::now());
                    self.changed_roots.insert(Some(p));
                } else {
                    self.start_job(ctx, "sync", Some(p));
                }
            }
            self.dialog = Some(Dialog::Outcome { title: d.title, verdict: d.verdict, summary: d.summary, rows: d.rows, details: d.details });
        }
        if let Some(target) = crate::file_dialog::fetch_one("bib-verschieben") {
            let (files, merged) = self.files_of_target();
            if merged > 0 {
                let n = crate::dialog::count(merged, crate::tr("zusammengefügtes Foto"), crate::tr("zusammengefügte Fotos"));
                actions.push(Action::Status(if files.is_empty() { crate::trf!("{a} ohne eigene Datei – nichts zu verschieben", a = n) } else { crate::trf!("{a} ohne eigene Datei bleiben, wo sie sind", a = n) }));
            }
            if !files.is_empty() {
                self.operation(move |db| library::relocate::plan_files(db, &files, &target, None));
            }
        }
        self.photo_copy_frame(ctx, &mut actions);
        self.import_service_frame(ctx, &mut actions);
        self.import_dialog(ctx);
        self.metadata_templates_frame(ctx, &mut actions);
        self.my_filters_frame(ctx);
        self.not_in_catalog_done(ctx, &mut actions);
        self.maintenance(ctx);
        self.semantic_maintenance(ctx);
        self.remember_active();
        actions
    }

    /// "Show in library folder": source = the image's folder, expand the tree and scroll
    /// there, activate the image. Images outside the library ("View folder") stay there.
    pub fn show_folder(&mut self, image: i64) {
        if let Some(t) = self.refuse_viewed(&[image]) {
            self.manage_message = Some(t);
            return;
        }
        let Some(&i) = self.index.get(&image) else { return };
        let folder = self.rows[i].folder;
        if let Some(o) = self.folder.iter().find(|o| o.id == folder).cloned() {
            let mut q = String::new();
            for t in o.path.split('/').filter(|t| !t.is_empty()) {
                self.open_folders.insert((o.root, q.clone()));
                q.push_str(t);
                q.push('/');
            }
            self.set_source(Source::Folder(o.root, o.path.clone()));
            self.scroll_to_folder = Some((o.root, o.path));
        }
        self.apply_filter();
        self.active = Some(image);
        self.nothing_selected = false;
        self.selection.clear();
        self.to_active = true;
    }

    /// ⌘D / Edit → Select None: in the grid nothing is selected any more; the last active photo stays for actions
    /// without a selection and for the single views.
    /// The entry "Auf Bildberechnung … umstellen" for `image` (its selection, if it belongs to one: the photos the
    /// command acts on), from the edits as stored in the library (with changes not written yet). A photo of a viewed
    /// folder is not in the library: unknown, the entry stays active. Read only while the menu is drawn, at most once a second per selection.
    fn process_update_offer(&self, image: i64) -> crate::process_ui::Offer {
        let images = if self.selection.len() > 1 && self.selection.contains(&image) { self.selection() } else { vec![image] };
        if images.iter().any(|&i| view_folder_guard::viewed(i)) {
            return crate::process_ui::Offer::Update;
        }
        let (rows, cameras): (Vec<(i64, Option<String>)>, Vec<_>) = images.iter().filter_map(|&i| self.row_of_image(i)).map(|r| ((r.file, r.copy.clone()), crate::process_ui::camera_of(r.camera.as_deref().unwrap_or_default()))).unzip();
        let outdated = crate::process_ui::cached_outdated(&rows, || crate::process_ui::any_outdated(rows.iter().zip(&cameras).map(|((f, c), camera)| (*camera, library::store::develop(*f, c.as_deref())))));
        crate::process_ui::offer(&cameras, outdated)
    }

    /// How many photos "Vergleichen" on `image` would compare: the selection if the photo belongs to it, else 1.
    /// How many photos "Vergleichen" in the menu of `image` compares: the selection it belongs to, otherwise its series
    /// as a whole (as N; before: greyed on a collapsed series although N compared it), else only itself.
    fn compare_count(&self, image: i64) -> usize {
        if self.selection.len() > 1 && self.selection.contains(&image) {
            return self.selection.len();
        }
        self.series.of(image).map_or(1, |k| self.stack_pictures(&self.series.stacks[k]).max(1))
    }

    /// Carry out a photo command from outside the grid (on the active photo / the selection set before).
    pub fn menu_external(&mut self, m: Menu, ctx: &egui::Context) -> Vec<Action> {
        let mut a = Vec::new();
        self.menu(m, ctx, &mut a);
        a
    }

    /// Selection from outside (filmstrip): `active` and the photos an action applies to.
    pub fn set_selection(&mut self, active: i64, images: &[i64]) {
        self.sel_ext = None;
        self.active = Some(active);
        self.nothing_selected = false;
        self.selection = if images.len() > 1 { images.iter().copied().collect() } else { HashSet::new() };
    }

    pub fn clear_selection(&mut self) {
        self.sel_ext = None;
        self.selection.clear();
        self.nothing_selected = true;
    }

    /// Nothing selected in the grid?
    pub fn nothing_selected(&self) -> bool {
        self.nothing_selected
    }

    /// The single views always have an active photo: leaving the grid ends "nothing selected".
    pub fn keep_active(&mut self) {
        self.nothing_selected = false;
    }

    /// Images an action refers to: the selection, otherwise the active image.
    pub fn target_images(&self) -> Vec<i64> {
        self.target()
    }

    /// Selected images (image IDs) in the grid; empty = only the active one.
    pub fn selection(&self) -> Vec<i64> {
        self.selection.iter().copied().collect()
    }

    // ───────────────────────────────────────────── UI

    /// Row of the left panel: indentation, optional disclosure triangle, name, count on the right.
    /// Returns: (name clicked, triangle clicked).
    fn list_row(ui: &mut egui::Ui, text: &str, count: Option<usize>, active: bool, depth: usize, open: Option<bool>, dimmed: bool) -> (bool, bool, egui::Response) {
        Self::list_row_text(ui, text, count.map(thousands), active, depth, open, dimmed)
    }

    /// Like [`Self::list_row`] with freely chosen text on the right (e.g. "+179").
    fn list_row_text(ui: &mut egui::Ui, text: &str, right: Option<String>, active: bool, depth: usize, open: Option<bool>, dimmed: bool) -> (bool, bool, egui::Response) {
        Self::list_row_icon(ui, None, text, right, active, depth, open, dimmed)
    }

    /// Special row of the BIBLIOTHEK section with a small symbol in front (folders, collections and
    /// keywords have none): symbol in a fixed column, dimmed, in the marked row in the colour of the text.
    pub(super) fn special_row(ui: &mut egui::Ui, icon: lr::Icon, text: &str, count: Option<usize>, active: bool, dimmed: bool) -> (bool, bool, egui::Response) {
        Self::list_row_icon(ui, Some(icon), text, count.map(thousands), active, 0, None, dimmed)
    }

    #[allow(clippy::too_many_arguments)]
    fn list_row_icon(ui: &mut egui::Ui, icon: Option<lr::Icon>, text: &str, right: Option<String>, active: bool, depth: usize, open: Option<bool>, dimmed: bool) -> (bool, bool, egui::Response) {
        Self::list_row_sense(ui, egui::Sense::click(), icon, text, right, active, depth, open, dimmed, 0.0)
    }

    /// [`Self::list_row_icon`] with its own sense (collections: click and drag).
    #[allow(clippy::too_many_arguments)]
    /// `reserve`: extra room kept free left of the count (a mark drawn there by the caller, e.g. the ring of a selection).
    fn list_row_sense(ui: &mut egui::Ui, sense: egui::Sense, icon: Option<lr::Icon>, text: &str, right: Option<String>, active: bool, depth: usize, open: Option<bool>, dimmed: bool, reserve: f32) -> (bool, bool, egui::Response) {
        // 1.7 (design): rows of 28 pt, the hover and the marked row a rounded fill in [`lr::HOVER_FILL`]
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), LIST_ROW_H), sense);
        ROW_ELIDED.with(|c| c.set(false));
        if !ui.is_rect_visible(rect) {
            return (false, false, resp);
        }
        let x0 = rect.left() + 8.0 + depth as f32 * 12.0;
        let triangle = egui::Rect::from_center_size(egui::pos2(x0 + 5.0, rect.center().y), egui::vec2(14.0, 18.0));
        let over_triangle = open.is_some() && resp.hover_pos().is_some_and(|p| triangle.contains(p));
        let painter = ui.painter();
        if active || resp.hovered() {
            painter.rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
        }
        if let Some(o) = open {
            let c = egui::Rect::from_center_size(triangle.center(), egui::vec2(10.0, 10.0));
            lr::paint_icon(painter, c, if o { lr::Icon::CaretDown } else { lr::Icon::CaretRight }, if over_triangle { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
        }
        let color = if dimmed { crate::lr::DIMMED() } else if active || resp.hovered() { crate::lr::TEXT_STRONG() } else { lr::TEXT() };
        let font = egui::TextStyle::Body.resolve(ui.style());
        let right_free = 52.0 + reserve;
        // symbol (special rows only) in the marker column of the rows – where the other sections show the triangle of
        // a folder –, so its left edge keeps the same indent as their content; the names follow flush
        let tx = if let Some(icon) = icon {
            let r = egui::Rect::from_min_size(egui::pos2(x0, rect.center().y - 7.0), egui::vec2(14.0, 14.0));
            lr::paint_icon(ui.painter(), r, icon, if active { color } else { lr::TEXT_DIM() });
            x0 + 20.0
        } else {
            x0 + 14.0
        };
        let max_w = rect.right() - right_free - tx;
        // too wide: shortened in the middle ("~/Pictures/…/2026-08-14"), the full name as tooltip
        let width = |s: &str| ui.painter().layout_no_wrap(s.to_string(), font.clone(), color).size().x;
        let shown = folder_tree::elide_path(text, |s| width(s) <= max_w.max(10.0));
        let elided = shown != text;
        ROW_ELIDED.with(|c| c.set(elided));
        let galley = ui.painter().layout(shown, font.clone(), color, f32::INFINITY);
        let painter = ui.painter_at(egui::Rect::from_min_max(egui::pos2(tx, rect.top()), egui::pos2(tx + max_w.max(10.0), rect.bottom())));
        painter.galley(egui::pos2(tx, rect.center().y - galley.size().y / 2.0), galley, color);
        if let Some(t) = right {
            ui.painter().text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, t, egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
        }
        let click = resp.clicked();
        (click && !over_triangle, click && over_triangle, resp)
    }

    fn left_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Import and Export are icon buttons of the head QUELLE (left_band.rs); importing from
        // Lightroom is in the menu (File → Import from Lightroom …), on the tiles of the empty library and in the settings.
        let [n_recent, n_missing, n_offline] = self.catalog_counts();
        // the scroll area of every side panel (sections::host): a list of rows with sticky headers; it holds a header
        // clicked in solo mode in place and keeps its scroll bar while sections open and close; its fades and the need
        // of the home zone for the heights of the zones below (panel_zones.rs)
        crate::sections::host::TrayHost::new(ui).id_salt("bib-links-scroll").max_width().no_sticky().hold("library-left").home(crate::panel_zones::Side::Left, 0.0).show(ui, |ui| {
            self.collection_drag.content_top = ui.cursor().min.y;
            if let Some(f) = &self.error {
                ui.label(egui::RichText::new(crate::menu::i18n::tr_msg(f)).color(crate::lr::STATE_ERROR()));
            }
            // an empty library shows only what already means something (no rows of zeros); the fixed places return
            // with the first photo
            let empty = self.library_is_empty();
            let n_all = self.library_photo_count();
            // a folder only being viewed (⌘O): the block "ORDNER ANSEHEN" above, this list is then not drawn (main.rs)
            let series = crate::series_job::enabled() || !self.series.stacks.is_empty();
            let rows = library_rows::Rows { choice: library_rows::Choice::current(), missing: n_missing, offline: n_offline, merged: self.merges.all().len(), series };
            Section::local("library-library", "Bibliothek").card().menu_ticks(if series { library_rows::menu } else { library_rows::menu_without_series }).show(ui, |ui| {
                for (row, q, icon, name, n) in [
                    (PanelRow::All, Source::All, lr::Icon::SquaresFour, crate::tr("Alle Fotos"), n_all),
                    (PanelRow::Quick, Source::Quick, lr::Icon::PlusCircle, crate::tr("Schnellsammlung +"), self.photos_among(self.quick.iter().copied())),
                    (PanelRow::Recent, Source::Recent, lr::Icon::TrayArrowDown, crate::tr("Zuletzt importiert"), n_recent),
                    (PanelRow::Missing, Source::Missing, lr::Icon::ImageBroken, crate::tr("Fehlende Fotos"), n_missing),
                    (PanelRow::Offline, Source::Offline, lr::Icon::LinkBreak, crate::tr("Nicht verbunden"), n_offline),
                    (PanelRow::Merged, Source::Merged, lr::Icon::Stack, crate::tr("Zusammengefügt"), self.merges.all().len()),
                ] {
                    let active = self.source_marked(&q);
                    if !rows.shows(row, active) {
                        continue;
                    }
                    let is_quick = q == Source::Quick;
                    let (click, _, resp) = Self::special_row(ui, icon, name, Some(n).filter(|_| !empty), active, false);
                    if is_quick {
                        resp.context_menu(|ui| self.quick_context(ui));
                        if let Some(images) = Self::drop_target(ui, &resp, true) {
                            let t = self.drop_on_quick(images);
                            self.manage_message = Some(t);
                        }
                    }
                    if q == Source::Recent {
                        resp.context_menu(|ui| {
                            if lr::menu_item(ui, crate::tr("Importe verwalten …"), "", true) {
                                self.ask_imports();
                            }
                        });
                    }
                    if click {
                        self.show_source(q);
                    }
                }
                if empty {
                    return;
                }
                if rows.shows(PanelRow::Duplicates, self.source_marked(&Source::Duplicates)) {
                    let n_dup = self.dup.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|g| g.iter().map(|x| x.files.len()).sum::<usize>());
                    if Self::special_row(ui, lr::Icon::Copy, crate::tr("Duplikate"), n_dup, self.source_marked(&Source::Duplicates), false).0 {
                        self.dupes_only(None);
                        self.show_duplicates();
                        self.want_grid(true);
                    }
                }
                if rows.shows(PanelRow::Series, self.source_marked(&Source::Series)) {
                    self.series_row(ui);
                }
                if rows.shows(PanelRow::Best, self.source_marked(&Source::Best)) {
                    self.best_row(ui);
                } else {
                    self.best_row_hidden();
                }
                self.pairs_list_row(ui);
                if rows.shows(PanelRow::People, crate::people_ui::is_open()) {
                    let review = if self.review_n + self.suggestion_n > 0 { Some(self.review_n + self.suggestion_n) } else { None };
                    if Self::special_row(ui, lr::Icon::User, crate::tr("Personen"), review, crate::people_ui::is_open(), false).0 {
                        // to where something needs doing
                        let tab = if self.review_n > 0 {
                            crate::people_ui::ToolTab::Check
                        } else if self.suggestion_n > 0 {
                            crate::people_ui::ToolTab::Suggestions
                        } else {
                            crate::people_ui::ToolTab::People
                        };
                        if !crate::people_ui::is_open() {
                            self.open_people(tab);
                        }
                        self.want_grid(true);
                    }
                }
                if rows.shows(PanelRow::NotInLibrary, self.source_marked(&Source::NotInCatalog)) {
                    // the number counts photos (like every other row); the folders are in the tooltip
                    let counts = self.not_in_catalog_count();
                    let row = Self::special_row(ui, lr::Icon::FolderDashed, crate::tr("Nicht in der Bibliothek"), counts.map(|(_, photos)| photos), self.source_marked(&Source::NotInCatalog), false);
                    if let Some((folders, photos)) = counts {
                        lr::hover_tip(ui, &row.2, &crate::trf!("Fotos, die noch nicht in der Bibliothek sind: {a} · Ordner: {b}", a = crate::dialog::number(photos), b = crate::dialog::number(folders)));
                    }
                    if row.0 {
                        self.show_source(Source::NotInCatalog);
                        self.not_in_catalog.trigger_research();
                    }
                }
            });
            if !empty {
                Section::local("library-date", "Nach Datum").card().show(ui, |ui| self.date_list(ui));
            }
            // "+" in the header of ORDNER: add a folder to the library (library_views.rs)
            let folders = Section::local("library-folders", "Ordner").card().plus(crate::tr("Ordner zur Bibliothek hinzufügen – bleibt an Ort und Stelle")).show(ui, |ui| {
                // new folders waiting for the user's decision (held_folders_ui.rs)
                self.held_row(ui);
                self.folder_volumes(ui);
                if self.root_rows.is_empty() && !self.first_loading() {
                    ui.label(egui::RichText::new(crate::tr("Keine Ordner")).color(lr::TEXT_DIM()));
                }
            });
            if folders.plus.is_some_and(|p| p.clicked) {
                self.choose_folder_to_add(ui.ctx());
            }
            // "+" in the header of SAMMLUNGEN: create collection, smart collection, set; own order per level
            // (collection_order_ui.rs), dragging (collection_drag.rs)
            let collections = Section::local("library-collections", "Sammlungen").card().plus(crate::tr("Sammlung erstellen")).show(ui, |ui| self.collection_list(ui));
            self.remember_open_collections();
            if let Some(plus) = collections.plus {
                // right click on the header: sort by name
                let header = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), plus.rect.center().y - 15.0), egui::pos2(plus.rect.left() - 2.0, plus.rect.center().y + 15.0));
                self.collections_header_menu(ui, header);
                let Some(resp) = ui.ctx().read_response(plus.id) else { return ((), false) };
                egui::Popup::menu(&resp).show(|ui| {
                    if lr::menu_item(ui, crate::tr("Sammlung erstellen …"), &crate::shortcuts::display("new_collection"), true) {
                        self.ask_new_collection(library::manage::COLLECTION, None);
                    }
                    if lr::menu_item(ui, crate::tr("Smart-Sammlung erstellen …"), "", true) {
                        // (filters that are set are its first conditions)
                        let rule = if self.filtering() { self.smart_rule().unwrap_or_default() } else { String::new() };
                        self.new_smart_rule(None, &rule);
                    }
                    if lr::menu_item(ui, crate::tr("Sammlungssatz erstellen …"), "", true) {
                        self.ask_new_collection(library::manage::SET, None);
                    }
                    ui.separator();
                    if lr::menu_item(ui, crate::tr("Sammlung importieren …"), "", true) {
                        self.import_collection(ui.ctx());
                    }
                });
            }
            ((), false)
        });
    }

    /// Why "Ordner neu einlesen" has to wait (`None`: it may start; it replaces an automatic sync).
    fn read_again_blocked(&self, offline: bool) -> Option<String> {
        if offline {
            return Some(crate::tr("Nicht verbunden").to_string());
        }
        if let Some(r) = self.running_blocking() {
            return Some(crate::trf!("Gerade läuft: {a}", a = r.what));
        }
        (self.move_folder.busy() || library::move_job::active()).then(|| crate::trf!("Gerade läuft: {a}", a = crate::tr("Ordner verschieben")))
    }

    fn folder_node(&mut self, ui: &mut egui::Ui, k: usize, depth: usize, offline: bool) {
        let (root, path, name, n, has_children, disk_only, disk, foreign, group, selection) = {
            let node = &self.nodes[k];
            (node.root, node.path.clone(), node.name.clone(), node.count, !node.children.is_empty(), node.disk_only, node.disk, node.foreign, node.group, node.selection)
        };
        let key = (root, path.clone());
        let open = self.open_folders.contains(&key);
        // a group node: common parent of folders of the library, not in it itself – grey, only groups
        if group {
            let (click, triangle, resp) = Self::list_row_text(ui, &name, Some(thousands(n)), false, depth, Some(open), true);
            row_tip(ui, &resp, &name, Some("Nicht selbst in der Bibliothek – enthält Ordner der Bibliothek"));
            resp.context_menu(|ui| self.group_menu(ui, &path));
            if click || triangle {
                if open {
                    self.open_folders.remove(&key);
                } else {
                    self.open_folders.insert(key.clone());
                }
            }
            if self.open_folders.contains(&key) {
                for c in self.nodes[k].children.clone() {
                    self.folder_node(ui, c, depth + 1, offline);
                }
            }
            return;
        }
        let active = if disk_only {
            match &self.source {
                Source::Browse(p) if !self.grid_replaced() => self.root_rows.iter().find(|(s, _)| s.id == root).is_some_and(|(s, _)| p == &PathBuf::from(format!("{}{}", s.path, path.trim_end_matches('/')))),
                _ => false,
            }
        } else {
            self.source_marked(&Source::Folder(root, path.clone()))
        };
        let name_for_menu = name.clone();
        let display = name;
        // folder only on disk: dimmed, "+count" on the right instead of the catalog count
        let (number, dimmed) = if disk_only { (Some(format!("+{}", thousands(disk.unwrap_or(foreign)))), true) } else { (Some(thousands(n)), offline) };
        // the ring of a selection and the mark of an unreachable root sit left of the count: the name stops before them
        let marked = (selection && !disk_only) || (offline && depth == 0);
        let (click, triangle, resp) = Self::list_row_sense(ui, egui::Sense::click(), None, &display, number, active, depth, has_children.then_some(open), dimmed, if marked { MARK_ROOM } else { 0.0 });
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(("test-folder-row", root, &path)), resp.rect));
        let selection_tip = (selection && !disk_only).then_some("Nur ausgewählte Fotos – neue Dateien in diesem Ordner kommen nicht von selbst dazu");
        row_tip(ui, &resp, &display, selection_tip);
        // a selection: only the photos chosen are in the library, nothing new comes in by itself –
        // a small ring with a dot before the count
        if selection && !disk_only {
            if ui.is_rect_visible(resp.rect) {
                let c = egui::pos2(resp.rect.right() - 48.0, resp.rect.center().y);
                let col = crate::lr::gray(0x9a);
                ui.painter().circle_stroke(c, 4.5, egui::Stroke::new(1.2, col));
                ui.painter().circle_filled(c, 1.8, col);
            }
        }
        // root folder on an unreachable location: small "not connected" mark (crossed-out circle) before the count
        if offline && depth == 0 && ui.is_rect_visible(resp.rect) {
            let c = egui::pos2(resp.rect.right() - 48.0, resp.rect.center().y);
            let stroke = egui::Stroke::new(1.2, crate::lr::gray(0x8c));
            ui.painter().circle_stroke(c, 4.5, stroke);
            ui.painter().line_segment([c + egui::vec2(-3.2, 3.2), c + egui::vec2(3.2, -3.2)], stroke);
        }
        if self.scroll_to_folder.as_ref() == Some(&key) {
            resp.scroll_to_me(Some(egui::Align::Center));
            self.scroll_to_folder = None;
        }
        if disk_only && disk.is_some() {
            resp.context_menu(|ui| self.not_in_catalog_menu(ui, root, &path));
        } else if !disk_only {
            let folder_id = self.folder.iter().find(|o| o.root == root && o.path == path).map(|o| o.id);
            let apple = self.roots.iter().any(|x| x.id == root && x.origin == library::apple_photos::ORIGIN);
            resp.context_menu(|ui| {
                // groups: show – file commands – remove (destructive last)
                if lr::menu_item(ui, crate::system::show_label(), "", true) {
                    if let Some(s) = self.roots.iter().find(|x| x.id == root) {
                        crate::system::show(format!("{}{}", s.path, path));
                    }
                }
                if lr::menu_item(ui, crate::tr("Beste Fotos in diesem Ordner …"), "", true) {
                    self.best_request(Some(Source::Folder(root, path.clone())));
                }
                if !apple {
                    let why = self.read_again_blocked(offline);
                    if lr::menu_item_why(ui, crate::tr("Ordner neu einlesen"), "", why.is_none(), why.as_deref().unwrap_or("")) {
                        if let Some(s) = self.roots.iter().find(|x| x.id == root) {
                            let here = PathBuf::from(format!("{}{}", s.path, path).trim_end_matches('/'));
                            self.start_job(ui.ctx(), "sync_folder", Some(here));
                        }
                    }
                }
                ui.separator();
                // (not a root folder shown again inside its parent, `nest_roots`)
                if depth > 0 && !path.is_empty() && lr::menu_item(ui, crate::tr("Ordner umbenennen …"), "", folder_id.is_some()) {
                    if let Some(o) = folder_id {
                        let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
                        self.dialog = Some(Dialog::RenameFolder { folder: o, name });
                    }
                }
                // between locations (to the NAS and back): copy with check, previews prepared beforehand
                let can_move = folder_id.is_some() && !offline && !apple && !self.move_folder.busy();
                if lr::menu_item(ui, crate::tr("Verschieben nach …"), "", can_move) {
                    if let (Some(o), Some(s)) = (folder_id, self.roots.iter().find(|x| x.id == root)) {
                        let source = PathBuf::from(format!("{}{}", s.path, path).trim_end_matches('/'));
                        self.move_folder.request(ui.ctx(), o, source);
                    }
                }
                // moved or renamed in the Finder (the folder is gone, its volume is connected): link it again
                if let (Some(o), Some(s), false) = (folder_id, self.roots.iter().find(|x| x.id == root), apple) {
                    let here = PathBuf::from(format!("{}{}", s.path, path).trim_end_matches('/'));
                    let root_there = depth == 0 || !offline;
                    // the menu is drawn every frame: no waiting, the entry appears once the check said "missing"
                    let volume = library::relink::volume_root(&here).is_none_or(|v| crate::path_check::folder_shown(&v));
                    if root_there && volume && crate::path_check::peek(&here, crate::path_check::Kind::Any) == Some(false) {
                        let free = !self.relink.busy() && !self.move_folder.busy() && !library::move_job::active();
                        if lr::menu_item(ui, crate::tr("Fehlenden Ordner suchen …"), "", free) {
                            self.relink.request(ui.ctx(), o, here);
                        }
                    }
                }
                // "Neue Fotos automatisch hinzufügen": off = fenced (only the photos in the library now, the sync takes in
                // nothing new there, `library::manage::set_takes_new`); on again: the next sync takes in what is new
                if let (Some(s), false, true) = (self.roots.iter().find(|x| x.id == root), apple, selection) {
                    // a selection: taken in as a whole only after a question with the numbers
                    let here = PathBuf::from(format!("{}{}", s.path, path).trim_end_matches('/'));
                    ui.separator();
                    if lr::menu_item(ui, crate::tr("Ganzen Ordner hinzufügen …"), "", !self.work.lock().unwrap_or_else(|e| e.into_inner()).running) {
                        self.ask_whole_folder(ui.ctx(), here);
                        ui.close();
                    }
                } else if let (Some(s), false) = (self.roots.iter().find(|x| x.id == root), apple) {
                    let here = PathBuf::from(format!("{}{}", s.path, path).trim_end_matches('/'));
                    if let Some(was) = self.db.as_ref().and_then(|db| library::manage::takes_new(db, &here)) {
                        ui.separator();
                        let mut on = was;
                        let r = lr::switch_text(ui, &mut on, "Neue Fotos automatisch hinzufügen");
                        lr::hover_tip(ui, &r, "Aus: nur die Fotos, die jetzt in der Bibliothek sind; neue Dateien in diesem Ordner und darunter kommen nicht dazu");
                        if on != was {
                            // written by the background writer (the UI never waits for the library lock); the
                            // sync that takes in the new photos starts once the switch is stored
                            let at = here.clone();
                            self.in_background(
                                move |db| library::manage::set_takes_new(db, &at, on).map_err(|e| e.to_string()),
                                move |b, _, r| match r {
                                    Err(e) => eprintln!("folder {}: switching new photos failed: {e}", here.display()),
                                    Ok(_) if on => {
                                        if let Some(ctx) = b.quick_ctx.clone() {
                                            b.start_job(&ctx, "sync", None);
                                        }
                                    }
                                    // off: the folder is a selection now; the tree and its menu read that from the
                                    // loaded state, so load it again (else the switch stayed, showing "off")
                                    Ok(_) => b.reload(),
                                },
                            );
                            ui.close();
                        }
                    }
                }
                ui.separator();
                // database only, the files stay; never for the Photos library (its sync brings everything back)
                let free = !apple && !self.move_folder.busy() && !library::move_job::active();
                if lr::menu_item(ui, crate::tr("Aus der Bibliothek entfernen …"), "", free) {
                    self.ask_remove_folder(root, path.clone(), name_for_menu.clone());
                }
            });
        }
        if triangle {
            if open {
                self.open_folders.remove(&key);
            } else {
                self.open_folders.insert(key.clone());
            }
        }
        if click {
            if disk_only {
                if disk.is_some() {
                    self.view_not_in_catalog(root, &path);
                    self.want_grid(true);
                } else if let Some((source, _)) = self.root_rows.iter().find(|(source, _)| source.id == root) {
                    let dir = PathBuf::from(format!("{}{}", source.path, path.trim_end_matches('/')));
                    self.browse_folder(&dir, None);
                    self.want_grid(true);
                }
            } else {
                self.show_source(Source::Folder(root, path));
            }
            if has_children && !open {
                self.open_folders.insert(key.clone());
            }
        }
        if self.open_folders.contains(&key) {
            let children = self.nodes[k].children.clone();
            for c in children {
                self.folder_node(ui, c, depth + 1, offline);
            }
        }
    }

    /// "View folder" without photos: says why instead of an empty grid.
    fn browse_empty(&mut self, ui: &mut egui::Ui) {
        if let Some(since) = self.view_listing_since() {
            ui.add_space(36.0);
            ui.vertical_centered(|ui| {
                crate::activity::calm_spinner(ui, 16.0, lr::TEXT_DIM());
                ui.add_space(6.0);
                ui.label(egui::RichText::new(view_folder_tree::reading_text(since)).size(16.0).color(lr::TEXT()));
            });
            return;
        }
        let Some(reason) = self.viewed_listing.as_ref().and_then(|l| l.empty_reason()) else { return };
        ui.add_space(36.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(crate::tr("Keine Fotos in diesem Ordner")).size(16.0).color(lr::TEXT()));
            ui.add_space(6.0);
            ui.label(egui::RichText::new(reason).color(lr::TEXT_DIM()));
        });
    }

    /// Leave a viewed folder: its photos go out of the list, back to the library.
    fn close_view_folder(&mut self) {
        self.edit_rows(|all| all.retain(|z| z.folder != VIEW_FOLDER));
        self.viewed = None;
        self.viewed_listing = None;
        self.view_close();
        self.selection.clear();
        self.active = None;
        self.set_source(Source::All);
        self.refilter = true;
    }

    /// No photo in the library (the photos of a folder only being viewed do not count).
    /// The grid has rows (something to export): the condition of the export button in the top bar.
    pub fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    /// No photo at all, neither in the library nor viewed (empty start); None while the library is still loading.
    pub fn empty_start(&self) -> Option<bool> {
        (self.db.is_some() && !self.first_loading()).then(|| self.rows.is_empty())
    }

    fn library_is_empty(&self) -> bool {
        !self.rows.iter().any(|z| z.folder != VIEW_FOLDER)
    }

    /// Photos in the library ("Alle Fotos"): without those of a folder only being viewed.
    fn library_photo_count(&self) -> usize {
        self.photos_where(|_| true)
    }

    /// Empty library (first start): three small tiles (symbol and title, the explanation in the tooltip) for the three
    /// ways in – import photos, import from Lightroom, only view a folder – and below them (Mac, only with a Photos
    /// library) a quiet line for Apple Photos. No gold here: the gold
    /// button is "Importieren …" on the left.
    fn library_empty(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            // "Willkommen bei" and the name as the word mark (brand font, aperture in the "o"), never in the UI font
            ui.label(egui::RichText::new(crate::tr("Willkommen bei")).size(14.0).color(lr::TEXT_DIM()));
            ui.add_space(2.0);
            match crate::brand::wordmark(ui.ctx()) {
                Some(t) => {
                    let w = 168.0;
                    ui.add(egui::Image::new((t.id(), egui::vec2(w, w * t.size()[1] as f32 / t.size()[0] as f32))));
                }
                None => {
                    ui.label(egui::RichText::new("graineo").font(lr::brand(30.0)).color(crate::lr::ui_rgb(0xf2, 0xef, 0xe6)));
                }
            }
            ui.add_space(6.0);
            ui.label(egui::RichText::new(crate::tr("Wie möchtest du anfangen?")).color(lr::TEXT_DIM()));
        });
        ui.add_space(18.0);
        // small tiles: symbol and a short title, the explanation only in the tooltip
        // (tile, action): the first two need the catalogue; without it (`library::db::CATALOG`) only viewing a folder is
        // left
        let tiles: Vec<_> = [
            ((lr::Icon::TrayArrowDown, crate::tr("Importieren"), "Von Karte, Kamera oder aus einem Ordner. Die Fotos bleiben, werden kopiert oder verschoben.", "import"), Some(0)),
            ((lr::Icon::Images, crate::tr("Aus Lightroom"), "Fotos, Sterne, Sammlungen und Bearbeitungen übernehmen. Der Katalog wird nur gelesen.", ""), Some(1)),
            ((lr::Icon::SquaresFour, crate::tr("Aus Capture One"), "Fotos, Sterne, Etiketten, Stichwörter und Alben übernehmen. Der Katalog wird nur gelesen.", ""), Some(3)),
            ((lr::Icon::FolderOpen, crate::tr("Ordner ansehen"), "Ordner ansehen, ohne zur Bibliothek hinzuzufügen", "open_folder"), None),
        ]
        .into_iter()
        .filter(|(_, action)| library::db::CATALOG || action.is_none())
        .map(|((icon, title, tip, key), action)| (icon, title, tip, key, action.unwrap_or(2)))
        .collect();
        let clicked = crate::start_tiles::show(ui, &tiles);
        match clicked {
            Some(0) => self.open_import(&ctx),
            Some(1) => self.lr_window = true,
            Some(3) => request_capture_one(),
            Some(2) => crate::file_dialog::folder(&ctx, "ordner-oeffnen", |d| d),
            _ => {}
        }
        recent_folder_links(ui);
        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            // browser: the page's privacy notice as a quiet link
            if crate::browser::ACTIVE {
                if lr::link_text(ui, egui::RichText::new(crate::tr("Datenschutz")).small(), lr::TEXT_DIM()).clicked() {
                    crate::browser::open_link(crate::browser::privacy_page());
                }
            }
            // Apple Photos: a quiet line, no tile, only when a Photos library exists; asking for access only after
            // the click (in the settings)
            #[cfg(target_os = "macos")]
            if apple_photos_present() {
                ui.add_space(4.0);
                // the app's blue (switch, progress), as a clickable line with an arrow – not a button, not gold
                let r = lr::link_text(ui, egui::RichText::new(format!("{}  →", crate::tr("Apple-Fotos-Bibliothek verbinden …"))), lr::BLUE_TEXT());
                lr::hover_tip(ui, &r, "Öffnet Einstellungen › Bibliothek › Apple Fotos");
                if r.clicked() {
                    crate::prefs::open_section("Bibliothek");
                }
            }
        });
    }

    /// Dialog "Save keyword set": enter a name; the keywords are shown as marks below.
    fn kw_set_dialog(&mut self, ctx: &egui::Context) {
        use crate::dialog;
        let Some((name, words)) = &mut self.kw_set_dialog else { return };
        let title = if words.len() == 1 { crate::tr("Stichwortsatz mit 1 Stichwort sichern").to_string() } else { crate::trf!("Stichwortsatz mit {a} Stichwörtern sichern", a = dialog::number(words.len())) };
        let ok = !name.trim().is_empty();
        let list = words.iter().map(|w| w.rsplit('|').next().unwrap_or(w).to_string()).collect::<Vec<_>>().join(" · ");
        let a = dialog::show(
            ctx,
            "stichwortsatz",
            &title,
            dialog::WIDTH,
            |ui| {
                dialog::input(ui, crate::tr("Name"), name);
                ui.add_space(2.0);
                dialog::chip(ui, &list);
            },
            dialog::Buttons::confirm(crate::tr("Sichern"), ok),
        );
        match a {
            dialog::Answer::Primary if ok => {
                if let Some((n, w)) = self.kw_set_dialog.take() {
                    self.kw_sets.push((n.trim().to_string(), w));
                    self.kw_set = self.kw_sets.len() - 1;
                    save_kw_sets(&self.kw_sets);
                }
            }
            dialog::Answer::Cancel => self.kw_set_dialog = None,
            _ => {}
        }
    }

    /// Plain-language reason why the face model could not be downloaded (German key text, translated here).
    fn face_download_failure_text(f: &library::people::DownloadFailure) -> String {
        use library::people::DownloadCause as C;
        let why = match f.cause {
            C::NoCurl => crate::tr("Das Programm „curl“ lässt sich nicht starten."),
            C::Connection => crate::tr("Keine Verbindung zum Server (Internet, DNS, Proxy oder Firewall prüfen)."),
            C::Timeout => crate::tr("Zeitüberschreitung beim Laden (Verbindung zu langsam oder blockiert)."),
            C::Tls => crate::tr("Sichere Verbindung fehlgeschlagen (Zertifikat, Uhrzeit oder Proxy mit Zertifikatsprüfung)."),
            C::Http => crate::tr("Der Server hat die Anfrage abgelehnt."),
            C::Write => crate::tr("Die Datei konnte nicht gespeichert werden (Platz oder Schreibrechte im Datenordner prüfen)."),
            C::Checksum => crate::tr("Die geladene Datei ist beschädigt (Prüfsumme stimmt nicht)."),
            C::Other => crate::tr("Unbekannter Fehler beim Laden."),
        };
        crate::trf!("Gesichtsmodell konnte nicht geladen werden: {a} Details stehen im Fehlerbericht.", a = why)
    }

    /// Notice before the one-time model download of the face recognition (in the app window, not a system dialog).
    /// "Load" starts the download and the search, "Later" does nothing until the next start.
    fn face_model_dialog(&mut self, ctx: &egui::Context) {
        use crate::dialog;
        if !self.face_model_notice {
            return;
        }
        let mb = library::people::model_download_bytes().div_ceil(1_000_000) as usize;
        let a = dialog::show(
            ctx,
            "gesichtsmodell",
            crate::tr("Gesichtserkennung vorbereiten"),
            dialog::WIDTH,
            |ui| {
                dialog::text(ui, &crate::trf!("graineo lädt einmalig {a} MB für die Gesichtserkennung. Danach arbeitet sie ohne Internet.", a = dialog::number(mb)));
                if let Some(f) = library::people::last_download_failure() {
                    // the last attempt failed: say why; "Laden" tries again
                    dialog::text(ui, &Self::face_download_failure_text(&f));
                }
                dialog::text(ui, crate::tr("Abschalten: Einstellungen → Entwickeln → Personen → „Gesichter automatisch erkennen“"));
            },
            dialog::Buttons { cancel: "Später", primary: Some(("Laden", dialog::Style::Normal, true)), enter: dialog::Enter::Auto },
        );
        // Test aid `GRAINEO_FACE_RUN=allow`: 3 s after the dialog appeared, take the "Laden" path (same code as the
        // button below, no separate route). `GRAINEO_FACE_RUN=1` only opens the dialog.
        static SHOWN: Mutex<Option<sysdirs::clock::Instant>> = Mutex::new(None);
        static FIRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let a = if matches!(a, dialog::Answer::Open) && engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_FACE_RUN").is_ok_and(|v| v == "allow") && !FIRED.load(Ordering::SeqCst) {
            let t = *SHOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(sysdirs::clock::Instant::now);
            if t.elapsed().as_secs() >= 3 {
                FIRED.store(true, Ordering::SeqCst); // once: after a failure the dialog stays for the screenshot
                dialog::Answer::Primary
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
                a
            }
        } else {
            a
        };
        match a {
            dialog::Answer::Primary => {
                self.face_model_notice = false;
                library::people::allow_download();
                self.spawn_people_work(ctx, true);
            }
            dialog::Answer::Cancel => {
                self.face_model_notice = false;
                self.face_model_later = true;
            }
            dialog::Answer::Open => {}
        }
    }

    fn source_name(&self) -> String {
        match &self.source {
            Source::All => crate::tr("Alle Fotos").into(),
            Source::Recent => crate::tr("Zuletzt importiert").into(),
            Source::Run(_) => crate::tr("Import").into(),
            Source::ExportState(ExportState::Changed) => crate::tr("Seit Export geändert").into(),
            Source::ExportState(ExportState::Never) => crate::tr("Noch nicht exportiert").into(),
            Source::Missing => crate::tr("Fehlende Fotos").into(),
            Source::Offline => crate::tr("Nicht verbunden").into(),
            // the folder shown: a subfolder chosen in the tree of the viewed folder, otherwise the folder itself
            Source::Browse(p) => {
                let shown = self.view_tree.as_ref().filter(|t| &t.root == p).map(|t| t.shown_dir()).unwrap_or_else(|| p.clone());
                crate::menu::i18n::fill_names(crate::tr("Ordner ansehen · {a}"), &[("a", &shown.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())])
            }
            Source::NotInCatalog => crate::tr("Nicht in der Bibliothek").into(),
            Source::Date(d) if d.is_empty() => crate::tr("Ohne Datum").into(),
            Source::Date(d) => match d.len() {
                4 => d.clone(),
                // `get` instead of slicing: a date from a test hook or an odd capture time never panics while drawing
                7 => format!("{} {}", month_name(d), d.get(..4).unwrap_or(d)),
                _ => format!("{} {} {}", tag_name(d), month_name(d.get(..7).unwrap_or(d)), d.get(..4).unwrap_or(d)),
            },
            Source::Series => crate::trf!("Serien · {n} noch nicht gesichtet", n = thousands(self.series.open_count())),
            Source::Merged => crate::tr("Zusammengefügt").into(),
            Source::Best => crate::tr("Beste Fotos").into(),
            Source::Duplicates => match self.dup.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                Some(g) => crate::trf!("Duplikate · {a} gleich, {b} ähnlich (Gruppen)", a = g.iter().filter(|x| x.kind == library::duplicates::Kind::Identical).count(), b = g.iter().filter(|x| x.kind == library::duplicates::Kind::Similar).count()),
                None => crate::tr("Duplikate · werden gesucht …").into(),
            },
            Source::Folder(s, p) => {
                let root = self.roots.iter().find(|x| x.id == *s).map(|x| x.name.clone()).unwrap_or_default();
                if p.is_empty() {
                    root
                } else {
                    format!("{root} / {}", p.trim_end_matches('/'))
                }
            }
            Source::Collection(id) | Source::Smart(id) => self.collections.iter().find(|s| s.id == *id).map(|s| s.name.clone()).unwrap_or_default(),
            Source::Quick => crate::tr("Schnellsammlung").into(),
            Source::Similar(d) => crate::menu::i18n::fill_names(crate::tr("Ähnlich zu {a}"), &[("a", &self.rows.iter().find(|z| z.file == *d).map(|z| z.name.clone()).unwrap_or_default())]),
            Source::Keyword(id) => self.keywords.iter().find(|s| s.id == *id).map(|s| crate::menu::i18n::fill_names(crate::tr("Stichwort {a}"), &[("a", &s.name)])).unwrap_or_default(),
        }
    }

    /// Place and count of the grid for the bottom bar: the place ("Alle Fotos", the folder …) and the count text
    /// ("21 Fotos", "4 von 21", with search time and selection).
    fn place_and_count(&self) -> (String, String) {
        let place = if self.search_global() {
            crate::tr("Gesamte Bibliothek").to_string()
        } else if matches!(self.source, Source::All) {
            // "All photos" follows the kind filter (photos / videos / both); the source in the side panel keeps its name
            crate::tr(count_words(self.kind).0).to_string()
        } else {
            self.source_name()
        };
        // count in the selected source; "of" only when a filter or the search hides something. The half beside an
        // opened RAW+JPEG pair is no photo of its own (library_pair_view.rs)
        // (one that stays only until one moves on is not counted, like in the number beside the collection)
        let shown = self.visible.len() - self.staying() - self.halves_among(self.visible.len());
        let mut count = if self.first_loading() {
            crate::tr("Bibliothek wird geladen …").to_string()
        } else if shown == self.source_total && self.source_total == 1 {
            match self.kind {
                1 => crate::tr("1 Video").to_string(),
                2 => crate::tr("1 Medium").to_string(),
                _ => crate::tr("1 Foto").to_string(),
            }
        } else if shown == self.source_total {
            match self.kind {
                1 => crate::trf!("{n} Videos", n = thousands(shown)),
                2 => crate::trf!("{n} Medien", n = thousands(shown)),
                _ => crate::trf!("{n} Fotos", n = thousands(shown)),
            }
        } else {
            crate::menu::i18n::fill_names(crate::tr("{b} von {c}"), &[("b", &thousands(shown)), ("c", &thousands(self.source_total))])
        };
        if self.search_job.busy() && !self.filter.text.trim().is_empty() {
            count.push_str(crate::tr(" · sucht …"));
        } else if self.query_matches.is_some() {
            count.push_str(&crate::trf!(" · Suche {a} ms", a = format!("{:.0}", self.search_time_ms.max(1.0))));
            if let Some(n1) = self.sem_from {
                count.push_str(&crate::trf!(" · {a} Wort-Treffer, {b} ähnlich in der Bedeutung ({c} ms)", a = n1, b = self.visible.len() - n1, c = format!("{:.0}", self.sem_ms)));
            } else if self.sem_loading {
                count.push_str(crate::tr(" · Bedeutungssuche lädt …"));
            }
            if !self.sem_loading && self.sem_view.busy(&self.sem_for) {
                count.push_str(crate::tr(" · Bedeutungssuche läuft …"));
            }
        }
        let selected = self.photos_among(self.selection.iter().copied());
        if selected > 1 {
            count.push_str(&crate::trf!(" · {a} ausgewählt", a = thousands(selected)));
        }
        count.push_str(&self.lift_footer());
        count.push_str(&self.aside_footer());
        (place, count)
    }

    /// The bottom bar of the grid (1.7, design, [`lr::TOOLBAR_H`]): place and "x von y" (with "save as smart
    /// collection" while something filters) on the left; on the right the preview size (slider, − and + also as keys),
    /// expand/collapse all series, jump to the selection, turn left/right.
    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        let (place, count) = self.place_and_count();
        let width = ui.available_width();
        self.publish_grid_switches();
        self.publish_order_menu();
        ui.allocate_ui_with_layout(egui::vec2(width, lr::TOOLBAR_H), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_max_width(width);
            ui.spacing_mut().item_spacing.x = 0.0;
            // turn and jump act on the selection (library_filter_bar.rs)
            self.selection_actions(ui);
            ui.add_space(4.0);
            // expand / collapse all series (⇧S): always in its place, greyed with the reason when there is nothing to do
            self.series_all_cell(ui);
            ui.add_space(12.0);
            if !self.loupe {
                self.size_slider(ui);
                ui.add_space(10.0);
                self.grid_options(ui);
            }
            // only the notice that previews are paused for lack of space (the progress is shown at the top in the title bar)
            if self.generator.as_ref().is_some_and(|e| e.cache().paused()) {
                let w = (ui.available_width() * 0.4).clamp(60.0, 230.0);
                ui.add_space(12.0);
                ui.add_sized([w, 18.0], egui::Label::new(egui::RichText::new(crate::tr("Vorschauen pausiert: wenig Platz")).small().color(lr::TEXT_DIM())).truncate());
                // clear of the place and count on its left (lr::ITEM_GAP)
                ui.add_space(lr::ITEM_GAP);
            }
            if matches!(self.source, Source::Missing) && !self.visible.is_empty() {
                ui.add_space(12.0);
                if lr::secondary_button(ui, None, crate::tr("Einträge entfernen …")).clicked() {
                    self.missing_confirm = true;
                }
            }
            // place and count, and while something filters "Save these photos as a smart collection" (library_filter_bar.rs)
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                self.status_left(ui, place, count);
            });
        });
    }

    /// Do the jump bar and the group dividers apply? Every order of the menus forms groups; not in a collection's
    /// own order, not in the meaning-sorted or scored views, not in a viewed folder
    /// (its photos carry no capture time, stars or values).
    fn jump_bar_applies(&self) -> bool {
        // the own sequence forms groups only where it has chapters or photos set aside (grid_sequence.rs)
        let own_order = self.sort_shown() == SortOrder::Own && !self.sequence_has_groups();
        self.sem_from.is_none() && !own_order && !matches!(self.source, Source::Similar(_) | Source::Duplicates | Source::Best | Source::Browse(_))
    }

    /// A group divider row of the grid: the group's name (month, letter, stars, value ...) in small spaced capitals
    /// (as a subheading), a hairline filling the rest of the row on the height of the text, ending
    /// [`crate::grid_jump_bar::DIVIDER_GAP`] before the jump bar's lane; no count. `r`: its row in the list, or the band
    /// at the top of the view while it sticks there (grid_sticky.rs).
    fn paint_group_divider(&mut self, ui: &mut egui::Ui, group: usize, r: egui::Rect) {
        let Some(key) = self.jump_bar.groups(self.visible_gen).and_then(|gs| gs.get(group)).map(|g| g.key.clone()) else { return };
        // the heading of a chapter answers to a double click and the right mouse button (grid_chapter_ui.rs)
        let chapter = match &key {
            crate::grid_groups::GroupKey::Chapter { id: Some(id), title, .. } if self.reorder_writable() => Some((*id, title.clone())),
            _ => None,
        };
        // the click area ends where the jump bar's lane begins (no overlap with it)
        let click = egui::Rect::from_min_max(r.min, egui::pos2(self.jump_bar.divider_end(r.right() - 6.0).max(r.left() + 20.0), r.max.y));
        let resp = ui.interact(click, egui::Id::new(("chapter-head", group)), if chapter.is_some() { egui::Sense::click() } else { egui::Sense::hover() });
        let color = lr::SUBHEAD_LABEL();
        let text = key.text(r.width() < crate::grid_jump_bar::NARROW);
        let title = lr::caps_spaced(ui.painter(), &text, egui::FontId::proportional(lr::SUBHEAD_SIZE), color, lr::SUBHEAD_SPACING);
        let (x, w, h) = (r.left() + 6.0, title.size().x, title.size().y);
        let y = r.bottom() - 8.0 - h;
        let editing = match &chapter {
            Some((id, t)) => self.chapter_heading(ui, r, &resp, *id, t, egui::pos2(x, y)),
            None => false,
        };
        let p = ui.painter();
        if !editing {
            p.galley(egui::pos2(x, y), title, color);
        }
        self.reorder_trace_heading(group, &key, egui::pos2(x + w / 2.0, y + h / 2.0));
        let w = if editing { 260.0_f32.min(r.width() - 24.0) } else { w };
        // the hairline fills the rest of the row, on the height of the text (as the subheadings of the panels)
        let lx = x + w + 10.0;
        let end = self.jump_bar.divider_end(r.right() - 6.0);
        if lx + 4.0 < end {
            let ly = (y + h / 2.0).round() + 0.5;
            p.line_segment([egui::pos2(lx, ly), egui::pos2(end, ly)], egui::Stroke::new(1.0, lr::RULE()));
        }
    }

    /// Preview size in the bottom bar (design): a slider 140 wide, keys − and +.
    fn size_slider(&mut self, ui: &mut egui::Ui) {
        let tip = format!("{} (− / +)", crate::tr("Vorschaugröße"));
        lr::size_slider(ui, &mut self.cell_size, CELL_MIN..=CELL_MAX, 140.0, &tip);
    }

    /// Is a sync/import of the library running right now? (Then states like "missing" may still be outdated.)
    /// The post-processing runs on the upkeep thread (the activity list puts "Jetzt fertig rechnen" next to its line).
    pub fn post_processing(&self) -> bool {
        library::upkeep::status().is_some()
    }

    pub fn work_running(&self) -> bool {
        self.work.lock().unwrap_or_else(|e| e.into_inner()).syncing()
    }

    /// The running job as dialogs show it when their buttons wait for it, without an automatic sync: a job of the user
    /// replaces that one ([`Self::start_job`]).
    pub fn running_blocking(&self) -> Option<crate::dialog::Running> {
        if self.work.lock().unwrap_or_else(|e| e.into_inner()).preemptible() {
            return None;
        }
        self.running()
    }

    /// The library's background work for the status in the title bar (activity.rs): sync/import (paths shortened to the
    /// name of the root folder), face search, previews with counter, import, moving a folder.
    /// The running job as dialogs show it when their buttons wait for it ([`crate::dialog::blocked`]).
    pub fn running(&self) -> Option<crate::dialog::Running> {
        let a = self.work.lock().unwrap_or_else(|e| e.into_inner());
        if !a.running {
            return None;
        }
        let roots: Vec<(&str, &str)> = self.roots.iter().map(|r| (r.path.as_str(), r.name.as_str())).collect();
        let step = crate::activity::short_message(&a.message, &roots);
        let step = step.trim_end_matches('…').trim_end_matches('.').trim();
        let label = match a.kind {
            "sync" | "sync_full" | "sync_folder" => crate::tr("Abgleich"),
            "check" => crate::tr("Bibliothek prüfen"),
            "lightroom" => crate::tr("Lightroom-Import"),
            "lr_handover" => crate::tr("Lightroom-Bearbeitungen übernehmen"),
            "folder" => crate::tr("Ordner hinzufügen"),
            "index" => crate::tr("Suchindex aufbauen"),
            "rebuild" => crate::tr("Bibliothek neu aufbauen"),
            _ => crate::tr("Bibliothek"),
        };
        // "Abgleich · Pictures (NAS)": the step already names the sync
        let rest = step.strip_prefix(&format!("{} · ", crate::tr("Abgleich"))).unwrap_or(step);
        let what = if rest.is_empty() || rest == label { label.to_string() } else { format!("{label} · {rest}") };
        Some(crate::dialog::Running { what, since: a.started.map(|t| t.elapsed()).unwrap_or_default(), fraction: a.fraction, last: a.last })
    }

    pub fn activities(&self) -> Vec<crate::activity::Task> {
        use crate::activity::{Rank, Task};
        let mut v = Vec::new();
        v.extend(self.import_tasks());
        v.extend(self.meta_copy.activity());
        v.extend(self.photo_copy.activity());
        if library::move_folder::busy() {
            v.push(Task::new(Rank::Move, crate::move_folder_ui::status_text()));
        }
        {
            let a = self.work.lock().unwrap_or_else(|e| e.into_inner());
            if a.running {
                let roots: Vec<(&str, &str)> = self.roots.iter().map(|r| (r.path.as_str(), r.name.as_str())).collect();
                let mut t = crate::activity::short_message(&a.message, &roots);
                if t.is_empty() {
                    t = crate::tr(if automatic(a.kind) { "Abgleich" } else { "Bibliothek" }).to_string();
                }
                // known share (sync: folders, post-processing: files): percent and the time still needed over the
                // active time, only once reliable; otherwise how long it runs
                t.push_str(&crate::upkeep::progress_tail(a.fraction, a.active()));
                // a check or rebuild started by the user counts as their work; the automatic sync is background
                v.push(if automatic(a.kind) { Task::new(Rank::Library, t).of(Chore::Sync) } else { Task::new(Rank::Started, t) });
            }
        }
        // folders chosen with "+" while a job runs: listed as waiting, so a second "+" is not taken for a click that
        // did nothing (it waited silently before)
        v.extend(self.queued_folders.iter().map(|f| {
            let name = f.file_name().map_or_else(|| f.display().to_string(), |n| n.to_string_lossy().into_owned());
            Task::new(Rank::Started, crate::trf!("Ordner „{name}“ wartet auf den laufenden Vorgang", name = name))
        }));
        // paused by the user: one row per kind with its open work instead of the rows below (`bg_pause.rs`)
        let paused = crate::bg_pause::paused();
        v.extend(crate::bg_pause::waiting_tasks());
        if let Some(t) = crate::upkeep::status_task().filter(|_| !paused) {
            v.push(t);
        }
        if let Some(t) = crate::upkeep::quiet_line() {
            v.push(Task::new(Rank::Library, t));
        }
        v.extend(crate::prefs::cache_task());
        v.extend(crate::prefs_search_model::task());
        if self.backup_status.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(crate::tr("läuft")) {
            v.push(Task::new(Rank::Backup, crate::tr("Sicherung der Bibliothek").to_string()));
        }
        // the second backup target was not reachable: said once, for a minute (caught up by itself)
        if let Some(dir) = library::backup::second_notice(std::time::Duration::from_secs(60)) {
            v.push(Task::new(Rank::Library, crate::trf!("Zweites Sicherungsziel nicht erreichbar ({d}) – wird nachgeholt", d = dir)));
        }
        // an unreadable settings.json was put aside (nothing lost): said once, for a minute
        if let Some(name) = library::settings::set_aside_notice(std::time::Duration::from_secs(60)) {
            v.push(Task::new(Rank::Library, crate::trf!("Einstellungen waren unlesbar, gesichert als {n}", n = name)));
        }
        let st = self.people_status.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((got, total)) = library::people::download_progress() {
            // the one-time model download: size so far from the growing partial file
            v.push(Task::new(Rank::FaceModel, crate::trf!("Gesichtsmodell wird geladen … {a} von {b} MB", a = got / 1_000_000, b = total.div_ceil(1_000_000))));
        } else if library::people::download_done_within(6) {
            v.push(Task::new(Rank::FaceModel, crate::tr("Gesichtserkennung bereit").to_string()));
        } else if let Some(f) = library::people::last_download_failure().filter(|_| !library::people::model_present() && !self.people_active.load(Ordering::SeqCst)) {
            // the cause of the last failed download stays in the bar until the next attempt
            v.push(Task::new(Rank::FaceModel, Self::face_download_failure_text(&f)));
        } else if paused {
            // the row of `bg_pause::waiting_tasks` says it
        } else if !st.is_empty() {
            let t = crate::menu::i18n::tr_msg(&st).into_owned();
            // "Gesichter: wartet auf Vorschauen": the row says "Wartet" with what is open, the reason is its tooltip
            let open = library::upkeep::open(Chore::Faces);
            let mut row = crate::activity_row::Row::from_text(&t);
            // the status set while it waits for its turn (`faces_turn`); compared in the shown language
            if st.starts_with(&crate::trf!("Gesichter: wartet auf {w}", w = "")) {
                row = crate::activity_row::Row::new(crate::tr("Gesichter")).waiting(t.clone());
                if open > 0 {
                    row = row.left(open);
                }
            }
            v.push(Task::new(Rank::Faces, t).with_row(row).of(Chore::Faces));
        } else if self.people_follow {
            // open work that has not started yet (waiting time, or other work first): says what is still to do
            let w = *self.people_work.lock().unwrap_or_else(|e| e.into_inner());
            if w.photos > 0 {
                // it has not asked for its turn yet, so the planner names no reason: a long job is one
                let why = match library::upkeep::job_running() {
                    Some(k) if k != library::upkeep::JobKind::Library => crate::trf!("Wartet auf {w}", w = crate::upkeep::wait_text(library::upkeep::Wait::Job(k))),
                    _ => crate::tr("beginnt gleich").to_string(),
                };
                let row = crate::activity_row::Row::new(crate::tr("Gesichter")).left(w.photos).waiting(why);
                v.push(Task::new(Rank::Faces, crate::trf!("Gesichter aktualisieren: noch {n}", n = thousands(w.photos))).with_row(row).of(Chore::Faces));
            } else if w.suggestions {
                v.push(Task::new(Rank::Faces, crate::tr("Namensvorschläge folgen").to_string()).of(Chore::Faces));
            }
        }
        if let Some(t) = crate::apple_photos_ui::status() {
            v.push(Task::new(Rank::Library, t).of(Chore::ApplePhotos));
        }
        if let Some(t) = crate::series_job::status().filter(|_| !paused) {
            // the short name of the other rows: the sentence of the search does not fit beside the buttons
            let mut row = crate::activity_row::Row::from_text(&t);
            row.name = crate::tr("Serien").to_string();
            v.push(Task::new(Rank::Series, t).with_row(row).of(Chore::Series));
        }
        let vectors = library::upkeep::open(Chore::Vectors);
        if vectors > 0 && !paused {
            let row = crate::activity_row::Row::new(crate::tr("Suchvektoren")).left(vectors);
            v.push(Task::new(Rank::Vectors, crate::trf!("Suchvektoren: noch {n}", n = thousands(vectors))).with_row(row).of(Chore::Vectors));
        }
        if let Some(t) = crate::style_scan::status() {
            v.push(Task::new(Rank::Library, t).of(Chore::Styles));
        }
        // previews of the photos visible in the grid that are still missing (what the user is looking at)
        let level = preview::small();
        let visible_missing = self.requested.iter().filter(|k| k.1 == level && !self.textures.contains_key(k)).count();
        if visible_missing > 0 {
            v.push(Task::new(Rank::Visible, crate::trf!("Vorschauen hier: noch {a}", a = thousands(visible_missing))));
        }
        if let Some(e) = self.generator.as_ref() {
            let (small, offline) = e.open_split();
            if e.cache().paused() && small + offline > 0 {
                // never a silent stop: the title bar says why nothing moves (also outside the grid's bottom bar)
                let t = crate::trf!("Vorschauen pausiert: weniger als {a} GB frei", a = e.cache().min_free >> 30);
                v.push(Task::new(Rank::Previews, t.clone()).with_row(crate::activity_row::Row::new(crate::tr("Vorschauen")).left(small + offline).waiting(t)));
            } else if small + offline > 0 && e.background_running() && !paused {
                // offline copies (a development per RAW on another drive) are named apart: they take most of the time
                // (tester feedback 1.7.0: an hour for 5000 photos on an external SSD, without saying why)
                if small > 0 {
                    let row = crate::activity_row::Row::new(crate::tr("Vorschauen")).left(small);
                    v.push(Task::new(Rank::Previews, crate::trf!("Vorschauen: noch {a}", a = thousands(small))).with_row(row).of(Chore::Raster));
                }
                if offline > 0 {
                    let row = crate::activity_row::Row::new(crate::tr("Offline-Kopien")).left(offline);
                    v.push(Task::new(Rank::Previews, crate::trf!("Offline-Kopien: noch {a}", a = thousands(offline))).with_row(row).of(Chore::Offline));
                }
            }
        }
        v
    }

    fn raster(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let t0 = sysdirs::clock::Instant::now();
        self.heal_visible();
        // a viewed folder: the band below the navigation says so in every view (view_folder_band.rs)
        // "View folder" without photos: the reason below the header row (which keeps its place)
        if self.visible.is_empty() && !self.refilter && matches!(self.source, Source::Browse(_)) {
            self.browse_empty(ui);
        }
        // "Serien" without series yet: what the detection is doing instead of an empty middle
        if self.visible.is_empty() && !self.refilter && self.source == Source::Series && self.series.stacks.is_empty() {
            self.series_empty(ui);
        }
        // "Beste Fotos" without values to sort by: why, and one fix (library_best.rs)
        if self.visible.is_empty() && !self.refilter && self.source == Source::Best {
            self.best_empty(ui);
        }
        // first start / empty library: a calm hint with the way in instead of an empty middle
        if self.library_is_empty() && (self.db.is_some() || !library::db::CATALOG) && !self.refilter && !self.first_loading() && !matches!(self.source, Source::Browse(_)) {
            self.library_empty(ui);
        }
        // a filter hides everything: centred in the empty grid, below the status row (library_filter_bar.rs)
        if self.no_matches_shown() {
            self.no_matches(ui);
        }
        if let Some(clockwise) = self.turn_request.take() {
            actions.push(Action::Turn(clockwise));
        }
        if crate::shortcuts::pressed(ui.ctx(), "jump_to_selection") {
            self.jump_request = true;
        }
        // − and +: preview size in steps (bottom bar)
        if crate::shortcuts::pressed(ui.ctx(), "grid_smaller") {
            self.cell_size = (self.cell_size - CELL_STEP).max(CELL_MIN);
        } else if crate::shortcuts::pressed(ui.ctx(), "grid_larger") || crate::shortcuts::pressed(ui.ctx(), "grid_larger_us") {
            self.cell_size = (self.cell_size + CELL_STEP).min(CELL_MAX);
        }
        // S, ⇧S, ⌘G, ⇧⌘G, N, ⌥ + rating key: series and stacks (library_series.rs)
        self.series_keys(ui.ctx(), actions);
        // ⌥R: the other version of a RAW+JPEG pair (library_pair_view.rs)
        self.pair_keys(ui.ctx(), actions);
        // ⌥⌘↑ / ⌥⌘↓: the collection shown moves within its level (collection_order_ui.rs)
        self.collection_order_keys(ui.ctx());
        // ⌘←/⌘→ (⇧: start/end): the selection moves in the own sequence of the collection (grid_reorder.rs)
        self.reorder_keys(ui.ctx());
        // The scroll bar takes its band ([`lr::SCROLL_BAND`]) off the content once the rows are taller than the view:
        // the cells are laid out for the width that is left, so the last column is never cut off at the right
        // (before: the right card ran under the edge)
        let full = self.centre_width.min(ui.available_width());
        let info_rows = crate::cell_info::extra_height(crate::cell_info::shown().len());
        self.refresh_groups();
        let gap = ui.spacing().item_spacing.y;
        // the story band takes its height off the grid, only while it is shown (no jumping while scrolling)
        let story_shown = self.story_band_shown();
        let view_h = if story_shown { (ui.available_height() - grid_story_band::BAND_H - 2.0).max(60.0) } else { ui.available_height() };
        // counted with the group headings and the rows each group leaves unfinished: without them a few photos in
        // several groups seemed to fit, the scroll bar came all the same and cut off the last column
        let fits = |w: f32| {
            let columns = ((w / self.cell_size).floor() as usize).max(1);
            let pitch = cell_height(w / columns as f32, info_rows) + gap;
            self.grid_shape().height(columns, pitch, crate::grid_rows::SEP_H + gap, crate::grid_rows::HEAD_H + gap, gap) <= view_h
        };
        // the jump bar takes a lane of its own (grid_jump_bar.rs) when it is on, applies, has ≥ 2 groups and the grid
        // scrolls: then the grid is narrower by the lane, and the lane stands in place of the scroll bar
        let fits_full = fits(full);
        let lane = self.jump_bar.on && self.jump_bar_applies() && self.jump_bar.groups(self.visible_gen).is_some_and(|g| g.len() >= 2) && !fits_full;
        let width = grid_width(full, lane, fits_full);
        self.pick_step();
        let columns = ((width / self.cell_size).floor() as usize).max(1);
        self.columns = columns;
        let cell = width / columns as f32;
        // info lines below the photo (cell_info.rs): the cell grows by their fixed height, only when on
        let info = crate::cell_info::shown();
        let cell_h = cell_height(cell, crate::cell_info::extra_height(info.len()));
        // rows: full-text hits, then (if any) a separator row and "Similar in meaning" (row table: grid_rows.rs)
        let n1 = self.sem_from.unwrap_or(self.visible.len()).min(self.visible.len());
        // always the small level (exactly two levels; 1024 px for large cells is a choice in the settings)
        let level = preview::small();
        // modifier keys as held at the press: with a slow frame ⌘/⇧ may already be let go when the release arrives
        let (cmd, shift) = { let m = crate::click_mods::at_press(ui.ctx()); (m.command, m.shift) };
        let mut clicked = None;
        let mut double_click = None;
        let mut menu: Option<(Menu, i64)> = None;
        let mut stack_cmd: Option<(library_series::StackCmd, i64, bool)> = None;
        let mut pair_cmd: Option<(library_pair_view::PairCmd, i64)> = None;
        let mut quick_click: Option<i64> = None;
        let mut star_click: Option<(i64, u8)> = None;
        let mut cell_hovered = false;
        let mut shown: Vec<usize> = Vec::new();
        #[cfg(test)]
        self.test_cells.clear();
        let mut area = egui::ScrollArea::vertical().id_salt("bib-raster").auto_shrink([false; 2]);
        if story_shown {
            area = area.max_height(view_h);
        }
        if let Some(y) = self.story.scroll.take() {
            area = area.vertical_scroll_offset(y);
        }
        // test aid: GRAINEO_LIBRARY_SCROLL=<points per frame> scrolls by itself and measures
        if let Some(px) = engine::env::var("GRAINEO_LIBRARY_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
            area = area.vertical_scroll_offset(self.grid_y + px);
            self.scroll_measure(ui.ctx());
        }
        let mut scroll_test_y = None;
        if let Some(t) = self.scroll_test.as_mut() {
            scroll_test_y = t.offset(sysdirs::clock::Instant::now(), self.opened_at.elapsed().as_secs_f32(), !self.visible.is_empty());
            if let Some(y) = scroll_test_y {
                area = area.vertical_scroll_offset(y);
            }
            ui.ctx().request_repaint();
        }
        // the app places the grid itself this frame (list change, return, jump): see `placed` below
        let mut placed = false;
        if std::mem::take(&mut self.grid_top) && !self.to_active {
            area = area.vertical_scroll_offset(0.0);
            self.grid_y = 0.0;
            placed = true;
        }
        if let Some(y) = self.grid_back_y.take() {
            // position from back then; if the active photo is not in view with it (the grid has changed in the meantime),
            // the "to the active photo" check below still applies
            area = area.vertical_scroll_offset(y);
            placed = true;
        }
        // back from single image view: the photo opened stays at the same height on screen. Applied for a
        // few frames, because the list or the layout may still settle after the first frame; any scrolling ends it.
        // row pitch of show_rows: cell height plus the spacing between rows
        let pitch = cell_h + ui.spacing().item_spacing.y;
        // The separator row is low (grid_rows::SEP_H), the rows after it move up
        // the cache is taken out for the call: the shape borrows the list and the month groups
        let mut cache = std::mem::take(&mut self.grid_rows);
        let layout = cache.get(self.grid_shape(), columns, pitch, crate::grid_rows::SEP_H + gap, crate::grid_rows::HEAD_H + gap);
        self.grid_rows = cache;
        let rows_n = layout.len();
        // grid row of a position in the list (after the hits, the separator row comes first)
        let row_of = |pos: usize| layout.row_of_pos(pos).unwrap_or(rows_n);
        if let Some(b) = self.grid_bench.as_mut() {
            let before = crate::grid_bench::Before { now: sysdirs::clock::Instant::now(), since_open: self.opened_at.elapsed().as_secs_f32(), ready: !self.visible.is_empty() && self.sem_from.is_none(), pitch, rows: rows_n, view_h: self.grid_view_h };
            if let Some(y) = b.offset(before) {
                area = area.vertical_scroll_offset(y);
            }
            ui.ctx().request_repaint();
        }
        if let Some((image, dy, left)) = self.grid_anchor.take() {
            let scrolled = ui.input(|i| i.smooth_scroll_delta.y != 0.0);
            if !scrolled {
                match self.visible.iter().position(|&i| self.rows[i].image == image) {
                    Some(pos) => {
                        let y = layout.scroll_for(pos, dy).unwrap_or(0.0);
                        area = area.vertical_scroll_offset(y);
                        placed = true;
                        if left > 1 {
                            self.grid_anchor = Some((image, dy, left - 1));
                        }
                    }
                    // list not there yet: wait (counts down, so it never waits forever)
                    None if left > 1 => self.grid_anchor = Some((image, dy, left - 1)),
                    None => self.to_active = true,
                }
            }
        }
        // Scroll the active photo into view. Checked again for a few frames: right after switching from the
        // single view the list or the layout (columns, panels) may still change, and a single scroll would then
        // leave the photo outside. Scrolling by the user ends it.
        if std::mem::take(&mut self.jump_request) {
            // explicit jump: always to the middle (also when the photo is already in view), the selection stays
            if let Some(pos) = self.active.and_then(|a| self.visible.iter().position(|&i| self.rows[i].image == a)) {
                let row = row_of(pos);
                area = area.vertical_scroll_offset(crate::grid_jump::center_offset(layout.top(row), cell_h, ui.available_height(), layout.head_cover()));
                placed = true;
            }
            self.active_settle = 0;
        }
        if std::mem::take(&mut self.to_active) {
            self.active_settle = 8;
        }
        if self.active_settle > 0 {
            if ui.input(|i| i.smooth_scroll_delta.y != 0.0) {
                self.active_settle = 0;
            } else {
                self.active_settle -= 1;
                let follow = self.sel_ext.as_ref().filter(|e| self.active == Some(e.anchor) && self.selection.contains(&e.head)).map(|e| e.head).or(self.active);
                if let Some(pos) = follow.and_then(|a| self.visible.iter().position(|&i| self.rows[i].image == a)) {
                    // row pitch as in show_rows (cell plus spacing); with the cell height alone the target drifted
                    // by the spacing per row (in long lists by whole screens)
                    let y = layout.top(row_of(pos));
                    let view_h = ui.available_height();
                    let old = self.grid_y;
                    let cover = layout.head_cover();
                    if y - cover < old || y + cell_h > old + view_h {
                        area = area.vertical_scroll_offset(crate::grid_jump::center_offset(y, cell_h, view_h, cover));
                        placed = true;
                    }
                }
            }
            ui.ctx().request_repaint();
        }
        // Whenever the app places the grid (list change, return from the single view, jump to the active photo,
        // remembered place), the scroll area still has the state of the last grid frame: kinetic velocity from
        // scrolling before would let the grid coast on, and with the content height of the old list (e.g. a short
        // collection before "All photos") a target past its end counted as overscroll: the rubber band pulled it
        // back with a large velocity, and the grid then coasted for seconds to an unrelated place (report 1.3.2).
        // Both off in such a frame (decay 0 also clears the stored velocity): the grid lands once and stays.
        let kinetic = ui.spacing().scroll.kinetic;
        if self.grid_anchor.is_some() || placed {
            ui.spacing_mut().scroll.kinetic.rubber_band = false;
            ui.spacing_mut().scroll.kinetic.decay_time = 0.0;
        }
        // the jump bar in place of the scroll bar (grid_jump_bar.rs): with ≥ 2 views of content
        let content_h = layout.height(ui.spacing().item_spacing.y);
        let timeline = lane;
        if timeline {
            area = area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            if let Some(y) = self.jump_scroll.take() {
                area = area.vertical_scroll_offset(y);
            }
        } else {
            self.jump_scroll = None;
        }
        if let Some(y) = self.band_scroll.take().filter(|_| self.band.is_some()) {
            area = area.vertical_scroll_offset(y);
        }
        // a photo dragged at the top or bottom edge: the grid follows (grid_reorder.rs)
        if let Some(y) = self.reorder.scroll.take() {
            area = area.vertical_scroll_offset(y);
        }
        let reorder_dragged = self.reorder_dragged(ui.ctx());
        let aside_faded = self.sort_shown() != SortOrder::Own;
        // Opacity of the rows (curtain after a new result, dimmed while a newer search is pending)
        let (now, outdated) = (sysdirs::clock::Instant::now(), self.search_job.outdated_since());
        let grid_y = self.grid_y;
        // the pointer on the stuck group heading is not on the photo below it (grid_sticky.rs)
        let on_heading = ui.ctx().pointer_latest_pos().is_some_and(|p| crate::sticky::covers(ui.ctx(), p));
        let out = crate::grid_jump::show_rows(area, ui, &layout, |ui, range, view_y| {
            let view_top = ui.max_rect().top() - layout.top(range.start) + view_y;
            let stuck = crate::grid_sticky::pick_row(&layout, view_y);
            for order in range {
                if let Some(g) = layout.header(order) {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), crate::grid_rows::HEAD_H), egui::Sense::hover());
                    if stuck.is_none_or(|s| s.index != g) {
                        self.paint_group_divider(ui, g, r);
                    }
                    continue;
                }
                let Some((start, count)) = layout.photos(order) else {
                    // separator row
                    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), crate::grid_jump::SEP_H), egui::Sense::hover());
                    let y = r.top() + 28.0;
                    ui.painter().line_segment([egui::pos2(r.left() + 4.0, y), egui::pos2(r.right() - 4.0, y)], egui::Stroke::new(1.0, crate::lr::gray(0x44)));
                    let g = lr::caps(ui.painter(), crate::tr("Ähnlich in der Bedeutung"), lr::semibold(11.0), crate::lr::gray(0xc8));
                    let gr = egui::Rect::from_min_size(egui::pos2(r.left() + 16.0, y - g.size().y / 2.0), g.size()).expand(6.0);
                    ui.painter().rect_filled(gr, 0.0, lr::IMAGE_BG());
                    ui.painter().galley(gr.min + egui::vec2(6.0, 6.0), g, crate::lr::gray(0xc8));
                    if self.visible.len() > n1 {
                        ui.painter().text(egui::pos2(r.left() + 16.0, y + 22.0), egui::Align2::LEFT_TOP, crate::trf!("{a} Fotos nach Bild- und Beschreibungsinhalt, ohne passendes Wort", a = self.visible.len() - n1), egui::FontId::proportional(10.5), lr::TEXT_DIM());
                    } else {
                        ui.painter().text(egui::pos2(r.left() + 16.0, y + 22.0), egui::Align2::LEFT_TOP, crate::tr("Keine ausreichend ähnlichen Fotos"), egui::FontId::proportional(10.5), lr::TEXT_DIM());
                    }
                    let (changed, released) = crate::semantic_ui::strictness_slider(ui, r, y + 28.0, &mut self.sem_view.strict);
                    if changed {
                        self.refilter = true;
                    }
                    if released {
                        crate::semantic_ui::save(self.sem_view.strict);
                    }
                    continue;
                };
                let end = start + count;
                let alpha = self.motion.alpha(((layout.top(order) - grid_y).max(0.0) / pitch) as usize, now, outdated);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if alpha < 1.0 {
                        ui.multiply_opacity(alpha);
                    }
                    for sp in 0..columns {
                        let pos = start + sp;
                        if pos >= end {
                            break;
                        }
                        let Some(&i) = self.visible.get(pos) else { break };
                        // `visible` can briefly outlive `rows` (a reload that came back empty while the
                        // grid was still drawing the old selection): never index blindly, refilter instead.
                        let Some(z) = self.rows.get(i).cloned() else {
                            self.refilter = true;
                            break;
                        };
                        shown.push(i);
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(cell, cell_h), egui::Sense::click_and_drag());
                        if resp.contains_pointer() && !on_heading {
                            self.under_pointer = Some(z.image);
                        }
                        #[cfg(test)]
                        self.test_cells.push((z.image, rect));
                        let tex = self.texture(z.image, level);
                        self.paint_series_ground(ui.painter(), rect, z.image, sp == 0, sp + 1 == columns);
                        let hit = self.paint_cell(ui, rect, &resp, &z, tex.as_ref(), pos + 1, &info);
                        // a photo set aside stands faded where another order shows it (in its own order it has its group)
                        if reorder_dragged.as_ref().is_some_and(|d| d.images.contains(&z.image)) || self.is_lifted(z.image) || (aside_faded && self.is_aside(z.image)) {
                            self.paint_reorder_source(ui, rect);
                        }
                        if !aside_faded && self.is_aside(z.image) {
                            grid_order_tray::paint_aside_mark(ui.painter(), rect);
                        }
                        self.pick_veil(ui, rect, &resp, z.image);
                        let badge = hit.quick;
                        if let Some(k) = hit.star {
                            star_click = Some((z.image, k));
                        }
                        if let Some(c) = self.paint_series_mark(ui, rect, &z, tex.as_ref(), hit.ground) {
                            stack_cmd = Some((c, z.image, true));
                        }
                        if hit.pair {
                            pair_cmd = Some((library_pair_view::PairCmd::Badge, z.image));
                        }
                        if let Some((image, frame)) = hit.merged {
                            actions.push(Action::OpenMerged { image, frame });
                        }
                        // `contains_pointer`: also under the number button on the tile (a click there is no click on
                        // free space, which would clear the selection)
                        cell_hovered |= resp.contains_pointer() && !on_heading || resp.context_menu_opened();
                        resp.context_menu(|ui| {
                            match self.grid_photo_menu(ui, z.image) {
                                Some(library_photo_menu::Picked::Photo(m)) => menu = Some((m, z.image)),
                                Some(library_photo_menu::Picked::Stack(c)) => stack_cmd = Some((c, z.image, false)),
                                Some(library_photo_menu::Picked::Pair(c)) => pair_cmd = Some((c, z.image)),
                                None => {}
                            }
                        });
                        // drag onto a collection on the left: the whole selection if this photo belongs to it
                        if resp.drag_started() && !shift && self.band.is_none() {
                            resp.dnd_set_drag_payload(self.drag_payload(z.image, z.file));
                        }
                        if badge {
                            quick_click = Some(z.image);
                        } else if hit.star.is_some() || hit.pair || hit.merged.is_some() {
                        } else if resp.double_clicked() {
                            double_click = Some(z.image);
                        } else if resp.clicked() {
                            clicked = Some(z.image);
                        }
                    }
                });
            }
            if let Some(s) = stuck {
                if let Some(r) = crate::grid_sticky::ground(ui, "bib-raster", view_top, crate::grid_rows::HEAD_H, ui.available_width(), s.shift, lr::IMAGE_BG()) {
                    self.paint_group_divider(ui, s.index, r);
                }
            }
        });
        ui.spacing_mut().scroll.kinetic = kinetic;
        if self.motion.moving(now, outdated) {
            ui.ctx().request_repaint();
        }
        let dy = out.state.clamped_offset().y - self.grid_y;
        self.grid_y = out.state.clamped_offset().y;
        // a jump (more than a screen) has no direction; a still frame keeps the last one for a moment
        if dy.abs() > out.inner_rect.height() {
            self.scroll_dir = 0;
        } else if dy.abs() > 0.5 {
            self.scroll_dir = if dy > 0.0 { 1 } else { -1 };
            self.scroll_moved = Some(sysdirs::clock::Instant::now());
        } else if self.scroll_moved.is_none_or(|t| t.elapsed().as_millis() > 200) {
            self.scroll_dir = 0;
        }
        if let (Some(t), Some(wanted)) = (self.scroll_test.as_mut(), scroll_test_y) {
            let large = preview::large();
            let tiles: Vec<(i64, bool)> = shown.iter().map(|&i| self.rows[i].image).map(|f| (f, self.textures.contains_key(&(f, level)) || self.textures.contains_key(&(f, large)))).collect();
            let bytes: u64 = self.textures.values().map(|(t, _)| t.size()[0] as u64 * t.size()[1] as u64 * 4).sum();
            if let Some(report) = t.frame(sysdirs::clock::Instant::now(), &tiles, bytes, self.textures.len(), wanted, self.grid_y) {
                engine::log(&format!("{report}; level {level} px, cell {:.0} pt × {:.1} = {:.0} px, {columns} columns", cell, ui.ctx().pixels_per_point(), cell * ui.ctx().pixels_per_point()));
                self.scroll_test = None;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if self.grid_bench.is_some() || crate::import_bench::active() {
            self.grid_bench_frame(ui.ctx(), &shown, &layout, &row_of, cell_h, out.inner_rect.height(), t0, level);
        }
        self.grid_cell = pitch;
        self.on_screen = shown.iter().map(|&i| self.rows[i].image).collect();
        if TEST_PHOTO_MENU.load(Ordering::Relaxed) {
            self.test_photo_menu(ui);
        }
        self.pick_bar(ui, out.inner_rect, actions);
        self.grid_view_h = out.inner_rect.height();
        if timeline {
            let right = out.inner_rect.left() + full;
            let band = egui::Rect::from_x_y_ranges(right - crate::grid_jump_bar::LANE_W..=right, out.inner_rect.y_range());
            let f = crate::grid_jump_bar::Frame { band, rows: &layout, content_h, view_h: out.inner_rect.height(), offset: self.grid_y, grid_w: full };
            self.jump_scroll = self.jump_bar.show(ui, f);
        } else {
            self.jump_bar.hide_lane();
        }
        let geometry = crate::library_select::GridGeometry { columns, rows: layout.clone(), cell, cell_h };
        if story_shown {
            ui.add_space(2.0);
            let (band, _) = ui.allocate_exact_size(egui::vec2(full, grid_story_band::BAND_H), egui::Sense::hover());
            self.story_band_frame(ui, band, &layout, out.inner_rect.height());
        } else {
            self.story.last = None;
        }
        let band_busy = self.band_update(ui, out.inner_rect, geometry.clone());
        // a photo dragged over the grid in the own sequence: line, scrolling, drop (grid_reorder.rs)
        self.reorder_frame(ui, out.inner_rect, &geometry);
        // request thumbnails: visible ones first, then one row before and two after
        // while the jump bar is dragged, previews wait for 150 ms of rest (no flood of requests)
        let previews_wait = timeline && self.jump_bar.previews_wait();
        if previews_wait {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }
        // the miniatures the fach ORDNEN could not draw join the same request (one list of what is wanted)
        let tray: Vec<usize> = self.take_order_minis();
        if !previews_wait && (!shown.is_empty() || !tray.is_empty()) {
            let pos_a = shown.first().and_then(|&first| self.visible.iter().position(|&i| i == first)).unwrap_or(0);
            let pos_b = shown.last().and_then(|&last| self.visible.iter().position(|&i| i == last)).unwrap_or(0);
            self.clock += 1;
            let mut wanted: Vec<(i64, u32)> = Vec::new();
            let mut jobs = Vec::new();
            let (after, before): (&[usize], &[usize]) = if shown.is_empty() {
                (&[], &[])
            } else {
                (&self.visible[(pos_b + 1).min(self.visible.len())..(pos_b + 1 + columns * 2).min(self.visible.len())], &self.visible[pos_a.saturating_sub(columns)..pos_a])
            };
            let grid = request_order(self.scroll_dir, &shown, after, before).into_iter().map(|i| (i, level));
            for (i, level) in grid.chain(tray.into_iter().map(|i| (i, preview::small()))) {
                let z = &self.rows[i];
                if let Some(t) = self.textures.get_mut(&(z.image, level)) {
                    // the rows next to the screen count as in use: given up, they would be read again at once
                    t.1 = self.clock;
                    if level != preview::small() || !self.renewed.contains(&z.image) {
                        continue;
                    }
                }
                if wanted.contains(&(z.image, level)) {
                    continue;
                }
                // browser: a failed preview is not asked again (it keeps a slot of the computing core otherwise)
                if crate::browser::ACTIVE && self.preview_failed.contains(&z.file) {
                    continue;
                }
                // missing/archived files: only from the cache
                // (a merged photo has no file: its developed preview, stored when it was computed, serves the job)
                let merged_preview = z.status as i64 == library::merge::STATUS_VIRTUAL && preview::has_merge_result(z.file);
                if z.status != 0 && !merged_preview && !self.generator.as_ref().is_some_and(|e| e.cache().holds(z.image, self.key(z), level)) {
                    continue;
                }
                wanted.push((z.image, level));
                jobs.push(self.task(z, level));
            }
            if wanted != self.requested {
                if let Some(e) = &self.generator {
                    e.visible(jobs);
                }
                self.requested = wanted;
            }
        }
        if let Some(b) = quick_click.filter(|_| self.picking.is_some()) {
            // (the box of a photo while frames are chosen)
            self.click(b, true, false);
            actions.push(Action::Selection);
        } else if let Some(b) = quick_click {
            // badge: if the image belongs to the selection, it applies to the whole selection, otherwise only to this image
            let target = if self.selection.contains(&b) && self.selection.len() > 1 { self.selection.iter().copied().collect() } else { vec![b] };
            if let Some(t) = self.quick_toggle(&target) {
                actions.push(Action::Status(t));
            }
        }
        if let Some((b, k)) = star_click {
            // a star on a card rates that photo (the selection, when the photo belongs to it), as the Info panel does
            if !self.selection.contains(&b) {
                self.selection.clear();
            }
            self.active = Some(b);
            self.nothing_selected = false;
            let now = self.index.get(&b).map_or(0, |&i| self.rows[i].stars);
            self.rate(Some(if now == k { 0 } else { k }), None, None, actions);
            actions.push(Action::Selection);
        }
        if let Some(b) = clicked.filter(|_| !band_busy) {
            self.click(b, cmd, shift);
            actions.push(Action::Selection);
        } else if !band_busy && quick_click.is_none() && double_click.is_none() && !cell_hovered && !self.nothing_selected && !shift && ui.input(|i| i.pointer.primary_clicked()) && ui.rect_contains_pointer(out.inner_rect) {
            // click on free space between or after the photos: nothing selected any more
            self.clear_selection();
        }
        if let Some(b) = double_click {
            self.active = Some(b);
            // the view "Serien" shows one tile per series: a double click opens the series in the comparison
            // (a series opened there shows its photos: a double click on one of them opens it as everywhere)
            let tile = self.series.marks.get(&b).is_some_and(|m| m.collapsed);
            match (self.source == Source::Series && tile).then(|| self.series.of(b)).flatten() {
                Some(k) => self.request_compare(Some(self.series.stacks[k].id), None),
                None => self.open(b, actions),
            }
        }
        if let Some((m, b)) = menu {
            if !self.selection.contains(&b) {
                self.selection.clear();
            }
            self.active = Some(b);
            self.menu(m, ui.ctx(), actions);
        }
        if let Some((c, b)) = pair_cmd {
            // the badge is its own button: opening or closing a pair keeps the selection (library_pair_view.rs)
            self.pair_command(c, b, actions);
        }
        if let Some((c, b, number)) = stack_cmd {
            // the number on a tile is its own button: opening or closing a stack by it never changes the selection
            // (closing makes the cover active only when the active photo was in that stack, `series_command`)
            if !(number && c == library_series::StackCmd::Toggle) {
                if c != library_series::StackCmd::Group && !self.selection.contains(&b) {
                    self.selection.clear();
                }
                self.active = Some(b);
            }
            self.series_command(c, b, actions);
        }
        // measurement: time from opening the library until the grid shows its first tiles (once per run)
        static GRID_FIRST_LOGGED: AtomicBool = AtomicBool::new(false);
        if !shown.is_empty() && !GRID_FIRST_LOGGED.swap(true, Ordering::Relaxed) {
            engine::log(&format!("grid: first {} tiles after {:.0} ms", shown.len(), self.opened_at.elapsed().as_secs_f64() * 1000.0));
        }
        // measurement: time from opening the library until all visible tiles have their preview (once per run)
        if !shown.is_empty() && !GRID_COMPLETE_LOGGED.load(std::sync::atomic::Ordering::Relaxed) && shown.iter().all(|&i| self.textures.contains_key(&(self.rows[i].image, level))) {
            GRID_COMPLETE_LOGGED.store(true, std::sync::atomic::Ordering::Relaxed);
            engine::log(&format!("grid: all {} visible previews after {:.0} ms", shown.len(), self.opened_at.elapsed().as_secs_f64() * 1000.0));
        }
        // measurement: draw time per visible image (moving average)
        if !shown.is_empty() {
            let ms = t0.elapsed().as_secs_f64() * 1000.0 / shown.len() as f64;
            self.raster_ms = if self.raster_ms == 0.0 { ms } else { self.raster_ms * 0.95 + ms * 0.05 };
        }
    }

    /// GRAINEO_GRID_BENCH: hands the frame to the bench (tiles inside the view and whether they show their thumbnail).
    #[allow(clippy::too_many_arguments)]
    fn grid_bench_frame(&mut self, ctx: &egui::Context, shown: &[usize], layout: &crate::grid_rows::RowTable, row_of: &dyn Fn(usize) -> usize, cell: f32, view_h: f32, t0: sysdirs::clock::Instant, level: u32) {
        let (y, large) = (self.grid_y, preview::large());
        let first = shown.first().and_then(|f| self.visible.iter().position(|i| i == f)).unwrap_or(0);
        let mut tiles = Vec::with_capacity(shown.len());
        let mut span = (usize::MAX, 0);
        for (k, &i) in shown.iter().enumerate() {
            let row = row_of(first + k);
            let top = layout.top(row);
            if top < y + view_h && top + cell > y {
                let f = self.rows[i].image;
                tiles.push((f, self.textures.contains_key(&(f, level)) || self.textures.contains_key(&(f, large))));
                span = (span.0.min(row), span.1.max(row));
            }
        }
        if crate::import_bench::active() {
            crate::import_bench::grid(tiles.len(), tiles.iter().filter(|t| t.1).count());
        }
        let Some(b) = self.grid_bench.as_mut() else { return };
        b.info = format!("{} photos, {} columns, cell {:.0} pt × {:.1} = {:.0} px, thumbnails {level} px, view {:.0} pt high", self.visible.len(), self.columns, cell, ctx.pixels_per_point(), cell * ctx.pixels_per_point(), view_h);
        let drawn = crate::grid_bench::Drawn { now: sysdirs::clock::Instant::now(), tiles: &tiles, row_span: (span.0.min(span.1), span.1), y, build_ms: t0.elapsed().as_secs_f64() * 1000.0 };
        if b.frame(drawn) {
            self.grid_bench = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn scroll_measure(&mut self, ctx: &egui::Context) {
        let now = sysdirs::clock::Instant::now();
        let m = self.measurement.get_or_insert((now, 0, 0.0));
        m.1 += 1;
        m.2 = m.2.max(ctx.input(|i| i.unstable_dt) as f64 * 1000.0);
        let duration = now.duration_since(m.0).as_secs_f64();
        if duration >= 3.0 {
            engine::log(&format!(
                "grid measurement: {:.0} frames/s, longest {:.1} ms, drawing {:.3} ms per tile, y {:.0}, textures {}",
                m.1 as f64 / duration,
                m.2,
                self.raster_ms,
                self.grid_y,
                self.textures.len()
            ));
            self.measurement = None;
        }
        ctx.request_repaint();
    }

    fn click(&mut self, b: i64, cmd: bool, shift: bool) {
        self.sel_ext = None;
        if std::mem::take(&mut self.nothing_selected) {
            // from "nothing selected" every click starts a new selection at the clicked photo
            self.selection.clear();
            self.active = Some(b);
            return;
        }
        if cmd {
            let selected = self.selection.contains(&b) || self.active == Some(b);
            if selected {
                // ⌘-click on a selected photo deselects it; if it was the active one, another selected one becomes active;
                // the last one: nothing is selected any more (the photo stays the last active one)
                if let Some(a) = self.active {
                    self.selection.insert(a);
                }
                if self.selection.len() <= 1 {
                    self.selection.clear();
                    self.active = Some(b);
                    self.nothing_selected = true;
                } else {
                    self.selection.remove(&b);
                    if self.active == Some(b) {
                        let next = self.visible.iter().map(|&i| self.rows[i].image).find(|x| self.selection.contains(x));
                        self.active = next.or_else(|| self.selection.iter().next().copied());
                    }
                    if self.selection.len() == 1 {
                        self.selection.clear();
                    }
                }
            } else {
                if let Some(a) = self.active {
                    self.selection.insert(a);
                }
                self.selection.insert(b);
                self.active = Some(b);
            }
        } else if shift {
            let pa = self.active.and_then(|a| self.visible.iter().position(|&i| self.rows[i].image == a));
            let pb = self.visible.iter().position(|&i| self.rows[i].image == b);
            if let (Some(x), Some(y)) = (pa, pb) {
                for &i in &self.visible[x.min(y)..=x.max(y)] {
                    self.selection.insert(self.rows[i].image);
                }
            }
        } else {
            self.selection.clear();
            self.active = Some(b);
        }
    }

    /// One grid cell (1.7): its ground after [`cell_look`] (plain by default, a card with `GRAINEO_CARD_STYLE=panel`;
    /// series and HDR groups in their tone) and 6 pt padding; at the top number, name and flag, the quick-collection
    /// circle at the right; the photo in its 3:2 area ([`cell_height`]) with [`lr::RADIUS_INNER`]; at the bottom
    /// clickable stars and a small label square. The active photo has a quiet 1 pt frame, the selected ones a
    /// lighter ground; a rejected photo is shown at 45 % opacity. Badges
    /// (HDR, video length) sit small on the photo in [`lr::PANEL_FLOAT`]; series and stacks add theirs
    /// (`paint_series_mark`). Returns what was clicked on the card's own buttons.
    #[allow(clippy::too_many_arguments)]
    fn paint_cell(&self, ui: &egui::Ui, rect: egui::Rect, resp: &egui::Response, z: &Row, tex: Option<&TextureHandle>, number: usize, info: &[crate::cell_info::Field]) -> CellHit {
        let p = ui.painter();
        let info_h = crate::cell_info::extra_height(info.len());
        let parts = card_parts(rect, info_h);
        let card = parts.card;
        // the active photo hidden in a collapsed stack: its tile is the active one
        let active = !self.nothing_selected && self.active.is_some_and(|a| a == z.image || self.tile_for(a) == z.image);
        let selected = !self.nothing_selected && self.selection.contains(&z.image);
        let mut look = cell_look(card_style(), self.group_tone(z.image), active, selected, self.selection.len() > 1, resp.hovered());
        // both halves of an opened RAW+JPEG pair stand on the same card surface (library_pair_view.rs)
        if look.fill.is_none() && self.pair_open_half(z.image) {
            look.fill = Some(lr::PANEL());
            look.ground = lr::PANEL();
        }
        if let Some(f) = look.fill {
            p.rect_filled(card, look.radius, f);
        }
        // the colour under the photo's corners (the corner masks round the photo on it)
        let ground = look.ground;
        // lighter ground (selected/active): empty stars and the dim marks in TEXT_DIM (contrast_tests)
        let fill = if look.lifted { lr::ICON_BTN_ON() } else { ground };
        if let Some(stroke) = look.stroke {
            p.rect_stroke(card, look.radius, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
        } else if self.sel_ext.as_ref().is_some_and(|e| self.active == Some(e.anchor) && e.head == z.image && selected) {
            p.line_segment([card.left_bottom() + egui::vec2(6.0, -2.0), card.right_bottom() + egui::vec2(-6.0, -2.0)], egui::Stroke::new(2.0, lr::TEXT_DIM()));
        }
        // Header row (`cell_label.rs`): state and number on the left, the name with its marks, the flag, the quick
        // collection at the right in its own zone; nothing overlaps.
        let header = parts.header;
        // the photo leads: at rest number, name, stars and the quick-collection disc step back
        // (TILE_HEAD / TEXT_DIM, ≥ 3:1, contrast_tests); hovered, active or selected they take the bright values
        let lit = active || selected || ui.rect_contains_pointer(card);
        let warning = matches!(z.status, 1 | 2);
        let number_x = header.left() + if warning { 18.0 } else { 0.0 };
        let flag_w = if z.flag != 0 { crate::cell_label::FLAG_W } else { 0.0 };
        {
            use crate::cell_label as cl;
            let measure = cl::measurer(p, cl::SIZE);
            let zone_right = header.right() - cl::QUICK_W - cl::GAP - flag_w;
            let number_text = number.to_string();
            let number_w = measure(&number_text).max(12.0);
            let score = self.sem_view.score.get(&z.file).filter(|_| self.sem_from.is_some_and(|n1| number > n1)).copied();
            // the search score next to the number only where `cell_value` draws it
            let score_w = if score.is_some() && header.right() - 25.0 - (number_x + number_w + 4.0) >= 74.0 { 38.0 } else { 0.0 };
            let copy_no = z.copy.as_deref().map(cl::copy_number);
            let copy_w = copy_no.map_or(0.0, |n| cl::copy_width(n, &measure));
            let name = display_name(z);
            let h = cl::header(zone_right - number_x, number_w + score_w, &name, copy_w, &measure);
            let mut x = number_x;
            if h.number {
                p.text(egui::pos2(number_x, header.center().y), egui::Align2::LEFT_CENTER, number_text, egui::FontId::proportional(cl::SIZE), if lit { lr::TEXT_DIM() } else { lr::TILE_HEAD() });
                if let Some(pc) = score.filter(|_| score_w > 0.0) {
                    crate::semantic_ui::cell_value(ui, header, number_x + number_w, pc);
                }
                x += number_w + score_w + cl::GAP;
            }
            if let Some(n) = &h.name {
                let color = if active { lr::TEXT_STRONG() } else if lit { lr::TEXT() } else { lr::TEXT_DIM() };
                let g = p.text(egui::pos2(x, header.center().y), egui::Align2::LEFT_CENTER, n, egui::FontId::proportional(cl::SIZE), color);
                if h.shortened {
                    let tip = ui.interact(g, egui::Id::unique(("zellname", z.image)), egui::Sense::hover());
                    lr::hover_tip(ui, &tip, &name);
                }
                x = g.right() + cl::GAP;
            }
            if h.copy {
                let r = cl::paint_copy(p, egui::pos2(x, header.center().y), copy_no.flatten(), lr::TEXT_DIM());
                let tip = ui.interact(r.expand(2.0), egui::Id::unique(("zellkopie", z.image)), egui::Sense::hover());
                lr::hover_tip(ui, &tip, &cl::copy_tip(z.copy.as_deref().unwrap_or_default()));
            }
            // flag: tick for a pick (strong), cross for a rejected one (dim), right before the quick collection
            if z.flag != 0 {
                let at = egui::pos2(zone_right + cl::GAP + flag_w / 2.0, header.center().y);
                lr::paint_flag(p, at, 13.0, z.flag as i8, false, if z.flag == 1 { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
                let tip = ui.interact(egui::Rect::from_center_size(at, egui::vec2(16.0, 16.0)), egui::Id::unique(("zellflagge", z.image)), egui::Sense::hover());
                lr::hover_tip(ui, &tip, &if z.flag == 1 { lr::with_shortcut("Als Auswahl markieren", "pick") } else { lr::with_shortcut("Ablehnen", "reject") });
            }
        }
        let image = parts.image;
        let mut pair_click = false;
        let mut open_merged = None;
        self.paint_info_lines(ui, egui::Rect::from_min_max(egui::pos2(image.left(), image.bottom() + 2.0), egui::pos2(image.right(), image.bottom() + info_h)), z, info);
        // no box behind the photo: a photo of another shape than 3:2 sits on the cell's own ground
        match tex {
            Some(t) => {
                // a photo just turned shows the turn at once, until its re-rendered preview arrives
                let quarters = self.turned.quarters(z.image);
                let s = crate::library_turn::turned_size(t.size_vec2(), quarters);
                let stacked = self.stacked_tile(z.image);
                let r = photo_rect(image, s, stacked);
                // rejected photos at 45 % (design); missing files greyed; the half behind of an opened RAW+JPEG pair
                // dimmed (library_pair_view.rs)
                let tint = if z.flag == -1 {
                    Color32::WHITE.gamma_multiply(0.45)
                } else if z.status == 1 || z.status == 2 {
                    Color32::from_gray(110)
                } else if self.pair_behind(z.image) {
                    // opaque: the card's ground must not shine through the photo
                    Color32::from_gray(150)
                } else {
                    Color32::WHITE
                };
                crate::library_turn::paint_image(p, t.id(), r, quarters, tint);
                let top_right = if stacked { lr::STACK_PLATE() } else { ground };
                lr::paint_corner_masks_each(p, r, lr::RADIUS_INNER, [ground, top_right, ground, ground]);
                // video: duration at the bottom left of the photo
                if z.format == "VIDEO" {
                    let text = library::video::duration(&self.path_of(z)).map_or("▶".to_string(), |d| library::video::duration_text(d));
                    paint_badge(p, r, &text, true);
                }
                // RAW+JPEG pair: its badge at the bottom left of the photo (never a video or an HDR result)
                pair_click = self.pair_badge(ui, r, z);
                // merged photo (HDR, focus stack) or a frame of one: its badge there, right of the pair's
                open_merged = self.merge_mark(ui, r, z, self.pair_badge_width(ui, z));
                // "Beste Fotos": the rank 0–100 at the bottom right (library_best.rs)
                if self.source == Source::Best && !stacked {
                    self.best_badge(ui, p, r, z.file);
                } else if !stacked {
                    // sorted or filtered by aesthetic value: the value of the column's choice
                    self.aesthetic_tile_value(ui, p, r, z);
                }
                // virtual copy: folded corner at the top left
                if z.copy.is_some() {
                    let c = r.left_top();
                    p.add(egui::Shape::convex_polygon(vec![c, c + egui::vec2(12.0, 0.0), c + egui::vec2(0.0, 12.0)], lr::TEXT(), egui::Stroke::NONE));
                }
                // a photo of a viewed folder that is in the library: the library mark at the top right
                if self.in_library_mark(z.image) {
                    let m = view_folder_library::paint_library_mark(p, r);
                    let tip = ui.interact(m, egui::Id::unique(("zellbibliothek", z.image)), egui::Sense::hover());
                    lr::hover_tip(ui, &tip, view_folder_library::mark_tip());
                }
            }
            None if z.status == 0 && self.preview_failed.contains(&z.file) => {
                let (text, tip) = match self.web_fail.why(z.file).filter(|_| crate::browser::ACTIVE) {
                    Some(why) => (why.text(), why.tip()),
                    None => ("Vorschau fehlgeschlagen", "Die Datei ist beschädigt oder abgeschnitten und lässt sich nicht lesen"),
                };
                p.text(image.center(), egui::Align2::CENTER_CENTER, crate::tr(text), egui::FontId::proportional(11.0), lr::TEXT_DIM());
                if resp.hovered() {
                    lr::hover_tip(ui, resp, crate::tr(tip));
                }
            }
            None => {
                let t = if z.status != 0 { "" } else { "…" };
                p.text(image.center(), egui::Align2::CENTER_CENTER, t, egui::FontId::proportional(11.0), lr::TEXT_DIM());
            }
        }
        // state: missing / volume missing
        let badge = match z.status {
            1 => Some(lr::STATE_MISSING()),
            2 => Some(lr::STATE_OFFLINE()),
            _ => None,
        };
        if let Some(c) = badge {
            let at = egui::pos2(header.left() + 7.0, header.center().y);
            // on a small disc of the panel colour: legible on a hovered or selected card as well
            p.circle_filled(at, 7.5, if look.lifted { lr::PANEL() } else { ground });
            p.circle_stroke(at, 6.0, egui::Stroke::new(1.0, c));
            p.text(at, egui::Align2::CENTER_CENTER, "!", egui::FontId::proportional(10.0), c);
        }
        // bottom: stars (each a button, a click on the given number clears) and the label square at the right
        let bottom = parts.bottom;
        let mut hit = CellHit { ground, pair: pair_click, merged: open_merged, ..CellHit::default() };
        let label_w = 16.0;
        // star colours from one source (lr::STAR_*, contrast ≥ 3:1 on every card ground, contrast_tests); set stars are
        // drawn filled, so they stand apart from the empty outlines also at rest
        let off_star = lr::STAR_OFF();
        let on_star = if lit { lr::STAR_ON() } else { lr::STAR_HOVER() };
        if bottom.width() - label_w >= 5.0 * STAR_CELL {
            for k in 1..=5u8 {
                let r = egui::Rect::from_min_size(egui::pos2(bottom.left() + (k - 1) as f32 * STAR_CELL, bottom.top()), egui::vec2(STAR_CELL, bottom.height()));
                let sr = ui.interact(r, egui::Id::unique(("zellstern", z.image, k)), egui::Sense::click());
                let on = z.stars >= k;
                if on && !lit && !sr.hovered() {
                    // set stars of a card at rest no brighter than its name
                    lr::paint_star_filled(p, r.center(), 5.5, on_star);
                } else {
                    lr::paint_rating_star(p, r.center(), 11.0, on, sr.hovered());
                }
                lr::hover_tip(ui, &sr, &format!("{} ({k})", if k == 1 { crate::tr("1 Stern").to_string() } else { crate::trf!("{n} Sterne", n = k) }));
                if sr.clicked() {
                    hit.star = Some(k);
                }
            }
        } else if let Some(stars) = crate::cell_label::stars(z.stars, bottom.width() - label_w, &crate::cell_label::measurer(p, crate::cell_label::SIZE)) {
            p.text(bottom.left_center(), egui::Align2::LEFT_CENTER, stars, egui::FontId::proportional(crate::cell_label::SIZE), if z.stars > 0 { on_star } else { off_star });
        }
        if z.label > 0 {
            let sq = egui::Rect::from_center_size(egui::pos2(bottom.right() - 5.0, bottom.center().y), egui::vec2(10.0, 10.0));
            p.rect_filled(sq, 2.0, lr::LABEL(z.label));
        }
        // quick collection: circle on the right of the header row (filled = in, empty = not in)
        let inside = self.quick.contains(&z.image);
        let possible = z.folder != VIEW_FOLDER;
        let middle = egui::pos2(header.right() - 8.0, header.center().y);
        if self.picking.is_some() {
            hit.quick = self.pick_box(ui, middle, z.image, resp.hovered());
        } else {
            let matches = ui.interact(egui::Rect::from_center_size(middle, egui::vec2(20.0, 20.0)), egui::Id::unique(("schnell-plakette", z.image)), egui::Sense::click());
            hit.quick = matches.clicked();
            if possible {
                lr::tip_key(ui, &matches, if inside { "Aus der Schnellsammlung entfernen" } else { "Zur Schnellsammlung hinzufügen" }, "quick");
            } else {
                lr::hover_tip(ui, &matches, &view_folder_guard::reason());
            }
            let hovered = matches.hovered() && possible;
            let p = ui.painter();
            // always shown ("important information"): empty = a quiet ring (DIMMED, ≥ 3:1 on the
            // card), brighter while the card or the circle is under the pointer; filled = a clear disc
            if !possible {
                // a viewed folder: a faint ring, never white on hover
                p.circle_stroke(middle, 6.0, egui::Stroke::new(1.0, lr::RULE()));
            } else if inside {
                p.circle_filled(middle, 6.0, if hovered { lr::TEXT_STRONG() } else if lit { lr::TEXT() } else { lr::TEXT_DIM() });
            } else {
                p.circle_stroke(middle, 5.5, egui::Stroke::new(1.0, if hovered { lr::TEXT_STRONG() } else if resp.hovered() { lr::TEXT_DIM() } else { lr::DIMMED() }));
            }
        }
        hit
    }

    /// The info lines of a cell in `area` (one [`crate::cell_info::LINE_H`] each): small dim text, cut with "…",
    /// the full text as a tooltip; a missing value leaves its line empty (the cell keeps its height).
    fn paint_info_lines(&self, ui: &egui::Ui, area: egui::Rect, z: &Row, info: &[crate::cell_info::Field]) {
        if info.is_empty() {
            return;
        }
        let lang = crate::menu::i18n::language();
        let name = display_name(z);
        let p = ui.painter();
        for (k, f) in info.iter().enumerate() {
            let Some(t) = crate::cell_info::text(*f, z, &name, lang) else { continue };
            let mut job = egui::text::LayoutJob::simple_singleline(t.clone(), egui::FontId::proportional(crate::cell_info::SIZE), crate::lr::gray(0x8c));
            job.wrap = egui::text::TextWrapping { max_width: area.width().max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let g = p.layout_job(job);
            let line = egui::Rect::from_min_size(egui::pos2(area.left(), area.top() + k as f32 * crate::cell_info::LINE_H), egui::vec2(area.width(), crate::cell_info::LINE_H));
            let at = egui::pos2(line.left(), line.center().y - g.size().y / 2.0);
            let shown = egui::Rect::from_min_size(at, g.size());
            let elided = g.elided;
            p.galley(at, g, crate::lr::gray(0x8c));
            if elided {
                let tip = ui.interact(shown, egui::Id::unique(("zellinfo", z.image, k)), egui::Sense::hover());
                lr::hover_tip(ui, &tip, &t);
            }
        }
    }

    /// The Info panel: in the grid the photo on top (design), then the sections rating, metadata, AI, people,
    /// keywords, collections – a tray like Edit (re-sorted, moved into zones, detached as floating fields).
    fn right(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>, preview: bool, side: crate::panel_zones::Side) {
        // content never wider than the panel (otherwise it grows to the left over the centre)
        // test hook GRAINEO_SIDEBAR_SCROLL also scrolls the info panel (screenshots of its lower sections)
        let ready = !self.rows.is_empty();
        // the tray's scroll area as every tray's (sections::host): never wider than its viewport, the bar's band always
        // kept free (no trembling), sections as cards (sections/card.rs)
        crate::sections::host::TrayHost::new(ui).id_salt("bib-rechts-scroll").max_width().test_scroll(ui, "library-info", ready).home(side, 0.0).show(ui, |ui| {
            let mut info = |ui: &mut egui::Ui| {
            let Some(&i) = self.active.and_then(|a| self.index.get(&a)) else {
                Section::new("Metadaten").show(ui, |ui| {
                    ui.label(egui::RichText::new(crate::tr("Kein Foto gewählt")).color(lr::TEXT_DIM()));
                });
                return;
            };
            let z = self.rows[i].clone();
            if preview && self.info_preview(ui, &z) {
                self.open(z.image, actions);
            }
            crate::section_dock::scope(ui, "info", |ui| {
            // details from the opened file (only in Develop, once the photo is loaded): what the library does not know
            // Only what METADATEN does not show, in groups (technique · sensor · camera)
            let details = self.file_details.as_ref().filter(|(img, _)| *img == z.image).map(|(_, d)| crate::info_rows::groups(d)).filter(|groups| groups.iter().any(|g| !g.is_empty()));
            // keywords with their id: removing and the keyword sets act on exactly the keyword meant
            let (mut keywords, collections) = self.db.as_ref().map_or((Vec::new(), Vec::new()), |d| (library::keywords::shown_of(&d.conn, z.image).unwrap_or_default(), d.collections_of(z.image).unwrap_or_default()));
            // a viewed photo: its keywords live in its sidecar
            if view_folder_guard::viewed(z.image) {
                keywords = self.viewed_keywords(z.image);
            }
            // AI keywords in Lightroom (written by an AI tool, mostly without a parent term, partly under
            // "KI-Stichworte"/"KI-Analyse") visibly separated: same words as in the AI description
            let ai = self.db.as_ref().and_then(|d| d.ai_of(z.file));
            let ai_set: HashSet<String> = ai.as_ref().map(|k| k.keywords.iter().map(|w| search::fold_text(w)).collect()).unwrap_or_default();
            let (ai_kw, keywords): (Vec<(i64, String)>, Vec<(i64, String)>) =
                keywords.into_iter().partition(|(_, s)| s.starts_with("KI-") || ai_set.contains(&search::fold_text(s.rsplit(" › ").next().unwrap_or(s))));
            let words = search::free_words(&self.query);
            // people in the photo: confirmed names, suggestions to confirm, faces without names
            let faces = self.db.as_ref().map(|d| library::people::faces_to_image(&d.conn, z.image)).unwrap_or_default();
            // the sections in the order they are shown (sections::dispatch)
            let mut tray = crate::sections::dispatch::Tray::<InfoPass>::new();
            tray.add("Bewertung", |ui: &mut egui::Ui, cx: &mut InfoPass| {
                let InfoPass { lib: this, actions } = cx;
                Section::new("Bewertung").show(ui, |ui| {
                    ui.scope(|ui| {
                    lr::split_row(ui, 28.0, 96.0, |ui| lr::field_label(ui, crate::tr("Sterne")), |ui| {
                        ui.allocate_ui_with_layout(egui::vec2(110.0, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for n in 1..=5u8 {
                            let on = z.stars >= n;
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(22.0, 24.0), egui::Sense::click());
                            lr::paint_rating_star(ui.painter(), r.center(), 15.0, on, resp.hovered());
                            lr::hover_tip(ui, &resp, &format!("{} ({n})", if n == 1 { crate::tr("1 Stern").to_string() } else { crate::trf!("{n} Sterne", n = n) }));
                            if resp.clicked() {
                                this.rate(Some(if z.stars == n { 0 } else { n }), None, None, actions);
                            }
                        }
                        });
                    });
                    lr::split_row(ui, 28.0, 96.0, |ui| lr::field_label(ui, crate::tr("Markierung")), |ui| {
                        // Tick / circle / cross, the active one filled on a light ground
                        let tips = [lr::with_shortcut("Als Auswahl markieren", "pick"), lr::with_shortcut("Markierung aufheben", "unflag"), lr::with_shortcut("Ablehnen", "reject")];
                        let cells = [(lr::Cell::Flag(1), z.flag == 1, tips[0].as_str()), (lr::Cell::Flag(0), z.flag == 0, tips[1].as_str()), (lr::Cell::Flag(-1), z.flag == -1, tips[2].as_str())];
                        if let Some(k) = lr::seg_cells(ui, "info-markierung", &cells, &[28.0; 3], 28.0) {
                            let m = [1i8, 0, -1][k];
                            if m != z.flag {
                                this.rate(None, Some(m), None, actions);
                            }
                        }
                    });
                    lr::split_row(ui, 28.0, 96.0, |ui| lr::field_label(ui, crate::tr("Etikett")), |ui| {
                        // the same rectangular cells as the filter bar and the import window
                        let tips = crate::label_names_ui::tips(true);
                        let cells: Vec<_> = (1..=5u8).map(|e| {
                            (lr::Cell::Color(lr::LABEL(e)), z.label == e, tips[e as usize - 1].as_str())
                        }).collect();
                        if let Some(i) = crate::label_names_ui::cells(ui, "info", |ui| lr::seg_cells(ui, "info-etikett", &cells, &[22.0; 5], 28.0)) {
                            this.rate(None, None, Some(i as u8 + 1), actions);
                        }
                    });
                    });
                    this.aesthetic_bars(ui, z.file);
                });
            });
            // RAW+JPEG pair: which version the grid shows (library_pair_view.rs)
            if let Some(raw) = self.pair_raw(z.image) {
                tray.add("Paar", move |ui: &mut egui::Ui, cx: &mut InfoPass| {
                    let InfoPass { lib: this, actions } = cx;
                    this.pair_section(ui, raw, actions);
                });
            }
            if self.has_part_of(&z) {
                tray.add(if self.merges.get(z.image).is_some() { "Zusammengefügt" } else { "Teil von" }, |ui: &mut egui::Ui, cx: &mut InfoPass| {
                    let InfoPass { lib: this, actions } = cx;
                    this.part_of_section(ui, &z, actions);
                });
            }
            tray.add("Metadaten", |ui: &mut egui::Ui, cx: &mut InfoPass| {
                let InfoPass { lib: this, actions } = cx;
                Section::new("Metadaten").menu_block(crate::info_fields::menu).show(ui, |ui| {
                    // the values of the photo; the fields of its file are read only when a chosen field needs them
                    // ("Kompakt" shows the library's values alone, as before)
                    let choice = crate::info_fields::choice();
                    let mut values = this.meta_values(&z, true);
                    let mut all = values.clone();
                    if crate::info_fields::needs_file() {
                        this.file_values(&z, &mut all);
                        if choice.preset != library::meta_fields::Preset::Compact {
                            values = all.clone();
                        }
                    }
                    if crate::info_fields::window_open() {
                        crate::info_fields::set_preview(all);
                    }
                    this.text_test_hook(ui.ctx());
                    let lines = crate::info_fields::lines(&values, &choice);
                    // several selected: fields that differ show "‹verschieden›" instead of the active photo's value
                    let differing = this.meta_differing();
                    let name_key = crate::tr("Dateiname");
                    let folder_key = crate::tr("Ordner");
                    // the folder leads to its photos in the Bibliothek, only for photos in the library (a folder only
                    // viewed with ⌘O has no library folder)
                    let in_library = z.image > 0 && this.folder.iter().any(|o| o.id == z.folder);
                    let folder_tip = lr::with_shortcut("In der Bibliothek zeigen", "show_in_library_folder");
                    for line in lines {
                        let (k, mut v, id) = match line {
                            crate::info_fields::Line::Heading(h) => {
                                lr::subheading(ui, crate::tr(h));
                                continue;
                            }
                            crate::info_fields::Line::Row(k, v, id) => (k, v, id),
                        };
                        if differing.contains(k) {
                            v = crate::tr("‹verschieden›").to_string();
                        }
                        // title, description, creator, copyright: edited in place (library_text_edit.rs)
                        if let Some(id) = id.filter(|id| library::text_fields::editable(*id)) {
                            let file = values.is_from_file(id) && !differing.contains(k);
                            this.text_row(ui, &z, k, &v, id, differing.contains(k), file, actions);
                            continue;
                        }
                        let folder = k == folder_key && in_library && !differing.contains(k);
                        let clickable = k == name_key && !differing.contains(k) || folder;
                        let tip = if folder { folder_tip.as_str() } else { "" };
                        if lr::kv_row_tip(ui, k, &v, clickable, tip).clicked() {
                            if folder {
                                actions.push(Action::ShowFolder(z.image));
                            } else if clickable {
                                this.jump_request = true;
                            }
                        }
                    }
                });
            });
            if let Some(groups) = &details {
                tray.add("Aufnahmedetails", |ui: &mut egui::Ui, cx: &mut InfoPass| {
                    let _ = cx;
                    Section::new("Aufnahmedetails").show(ui, |ui| {
                        let mut first = true;
                        for (n, group) in groups.iter().enumerate().filter(|(_, g)| !g.is_empty()) {
                            if !first {
                                ui.add_space(6.0);
                            }
                            if n == 1 {
                                ui.label(egui::RichText::new(crate::tr("Sensor")).small().color(lr::TEXT_DIM()));
                            }
                            first = false;
                            for (k, v) in group {
                                let r = lr::kv_row(ui, crate::tr(k), &crate::menu::i18n::tr_msg(v), false);
                                if k == "Startwerte" {
                                    lr::hover_tip(ui, &r, "SIGMA Photo Pro speichert seine Einstellungen in der X3F-Datei. Weil du dieses Foto in graineo noch nicht bearbeitet hast, startet graineo mit diesen Werten.\nDeine eigenen Änderungen überschreiben sie; Zurücksetzen stellt neutral.");
                                }
                            }
                        }
                    });
                });
            }
            // AI keywords and captions live in the catalogue: without it no section; and no section without AI data of
            // the photo. Quality, technical and delete scores are no longer shown.
            if let (true, Some(k)) = (library::db::CATALOG, &ai) {
                tray.add("KI", |ui: &mut egui::Ui, cx: &mut InfoPass| {
                    let this = &mut *cx.lib;
                    let mut search_word: Option<String> = None;
                    Section::new("KI").show(ui, |ui| {
                        for t in [&k.scene, &k.reason].into_iter().flatten() {
                            highlighted(ui, t, &words);
                            ui.add_space(3.0);
                        }
                        let chips: Vec<String> = if k.keywords.is_empty() { ai_kw.iter().map(|(_, s)| s.rsplit(" › ").next().unwrap_or(s).to_string()).collect() } else { k.keywords.clone() };
                        if let Some(w) = chips_row(ui, &chips) {
                            search_word = Some(w);
                        }
                        if k.nonsense {
                            ui.label(egui::RichText::new(crate::tr("KI-Beschreibung als unsicher markiert")).small().color(lr::TEXT_DIM()));
                        }
                        ui.label(egui::RichText::new(k.model.clone().unwrap_or_default()).small().color(crate::lr::gray(0x9a)));
                    });
                    if let Some(w) = search_word {
                        let q = if w.contains(' ') { format!("\"{w}\"") } else { w };
                        let t = this.filter.text.trim().to_string();
                        this.filter.text = if t.is_empty() { q } else { format!("{t} {q}") };
                        this.refilter = true;
                    }
                });
            }
            if !faces.is_empty() {
                tray.add("Personen", |ui: &mut egui::Ui, cx: &mut InfoPass| {
                    let this = &mut *cx.lib;
                    let mut suggestion_answer: Option<(i64, bool)> = None;
                    let mut person_search: Option<String> = None;
                    Section::new("Personen").show(ui, |ui| {
                        let mut without = 0;
                        for g in &faces {
                            match g.status.as_str() {
                                "confirmed" => {
                                    // name as a link: click searches all photos of this person
                                    let r = lr::link_text(ui, egui::RichText::new(&g.name), lr::TEXT());
                                    if r.clicked() {
                                        person_search = Some(g.name.clone());
                                    }
                                }
                                "suggested" => {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(egui::RichText::new(crate::trf!("Vorschlag: {a}", a = g.name)).color(crate::lr::ui_accent(Color32::from_rgb(0xe0, 0xc2, 0x4a))));
                                        ui.label(egui::RichText::new(format!("{:.2}", g.confidence)).small().color(lr::TEXT_DIM()));
                                        if crate::lr::secondary_button_sized(ui, None, "Ja", 0.0, 20.0).clicked() {
                                            suggestion_answer = Some((g.id, true));
                                        }
                                        if crate::lr::secondary_button_sized(ui, None, "Nein", 0.0, 20.0).clicked() {
                                            suggestion_answer = Some((g.id, false));
                                        }
                                    });
                                }
                                _ => without += 1,
                            }
                        }
                        if without > 0 {
                            ui.label(egui::RichText::new(crate::trf!("{a} Gesichter ohne Namen", a = without)).small().color(lr::TEXT_DIM()));
                        }
                    });
                    if let Some(n) = person_search {
                        // exactly the faces confirmed as this person (live), not a free-text search of the name (index)
                        this.filter.text = format!("person:\"{}\"", n.replace('"', ""));
                        this.refilter = true;
                    }
                    if let Some((id, accept)) = suggestion_answer {
                        this.in_background(move |d| library::people::answer_suggestion(d, id, accept), |b, _, _| b.review_checked = None);
                        this.review_checked = None;
                    }
                });
            }
            // keywords and collections live in the catalogue: without it (`library::db::CATALOG`) no sections
            if library::db::CATALOG {
                tray.add("Stichwörter", |ui: &mut egui::Ui, cx: &mut InfoPass| {
                    let InfoPass { lib: this, actions } = cx;
                    let mut kw_remove: Option<(i64, String)> = None;
                    let mut content_answer: Option<content_keywords_ui::Answer> = None;
                    // chosen keyword (id) or typed text (resolved in the background)
                    let mut kw_add: Option<(Option<i64>, String)> = None;
                    // a viewed folder: keywords go into the sidecars; a selection mixing it with library photos is refused
                    let viewed_target = this.viewed_targets(&this.target());
                    let kw_refused = viewed_target.is_err();
                    Section::new("Stichwörter").menu_block(metadata_copy_ui::keywords_menu).show(ui, |ui| {
                        if kw_refused {
                            ui.label(egui::RichText::new(crate::tr(view_folder_guard::NEEDS_LIBRARY)).small().color(lr::TEXT_DIM()));
                            ui.disable();
                        }
                        let n = this.target().len();
                        if n > 1 {
                            ui.label(egui::RichText::new(crate::trf!("Änderungen gelten für {n} Fotos", n = n)).small().color(lr::TEXT_DIM()));
                        }
                        if keywords.is_empty() && ai_kw.is_empty() && !kw_refused {
                            ui.label(egui::RichText::new(crate::tr("Keine")).color(lr::TEXT_DIM()));
                        }
                        // keyword chips with × to remove; keywords that are also words of the AI description come
                        // after them, dimmed (a keyword added here that the AI also named must not disappear)
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                            for ((id, s), dim) in keywords.iter().map(|s| (s, false)).chain(ai_kw.iter().map(|s| (s, true))) {
                                if chip_remove(ui, s, dim) {
                                    kw_remove = Some((*id, s.clone()));
                                }
                            }
                        });
                        // suggestions from the picture content (shown photo only)
                        // (they become library keywords: not for a viewed photo)
                        if !view_folder_guard::viewed(z.image) {
                            content_answer = this.content_ideas_row(ui, z.image);
                        }
                        // add with completion ("Orte > Italien > Rom" for hierarchy). The suggestions depend on the focus
                        // at the start of the frame: a click on a suggestion takes the focus from the field in this frame
                        // (egui), and the list must still be there to receive that click.
                        let id = egui::Id::unique("library-keyword-input");
                        let focused = ui.memory(|m| m.has_focus(id));
                        let t = search::fold_text(this.kw_input.trim());
                        // a name in several branches ("Paris" below places and people) is not taken from the typed text alone:
                        // all of them come first in the list and one has to be chosen
                        let same_name = if t.contains(['>', '›', '|']) { 0 } else { this.keywords.iter().filter(|s| search::fold_text(&s.name) == t).count() };
                        let suggestions: Vec<(i64, String)> = if focused && (t.chars().count() >= 2 || same_name > 1) {
                            let mut v: Vec<&Keyword> = this.keywords.iter().filter(|s| search::fold_text(&s.name).starts_with(t.as_str())).collect();
                            v.sort_by(|a, b| (search::fold_text(&b.name) == t).cmp(&(search::fold_text(&a.name) == t)).then(b.count.cmp(&a.count)));
                            v.into_iter().take(same_name.max(6)).map(|s| (s.id, this.kw_path(s.id))).collect()
                        } else {
                            Vec::new()
                        };
                        // ↓/↑ choose a suggestion, ↩ takes it (or the typed text when none is chosen)
                        if suggestions.is_empty() {
                            this.kw_pick = 0;
                        } else {
                            ui.input_mut(|i| {
                                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                                    this.kw_pick = (this.kw_pick + 1).min(suggestions.len());
                                }
                                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                                    this.kw_pick = this.kw_pick.saturating_sub(1);
                                }
                            });
                            this.kw_pick = this.kw_pick.min(suggestions.len());
                        }
                        let r = crate::lr::quiet_field(ui, &mut this.kw_input, id, crate::tr("Stichwort hinzufügen"), ui.available_width() - 4.0, 28.0, lr::UI_SIZE, true);
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !this.kw_input.trim().is_empty() {
                            match suggestions.get(this.kw_pick.wrapping_sub(1)) {
                                Some((id, path)) => kw_add = Some((Some(*id), path.replace('|', " › "))),
                                None if same_name > 1 => {
                                    // ambiguous: the field keeps the text, a suggestion has to be chosen
                                    ui.memory_mut(|m| m.request_focus(id));
                                }
                                None => kw_add = Some((None, this.kw_input.trim().to_string())),
                            }
                        }
                        if same_name > 1 && this.kw_pick == 0 {
                            ui.label(egui::RichText::new(crate::trf!("„{a}“ gibt es mehrfach – bitte wählen", a = this.kw_input.trim())).small().color(lr::TEXT_DIM()));
                        }
                        for (n, (kid, path)) in suggestions.iter().enumerate() {
                            if lr::list_item(ui, &path.replace('|', " › "), this.kw_pick == n + 1).clicked() {
                                kw_add = Some((Some(*kid), path.replace('|', " › ")));
                            }
                        }
                        if kw_add.is_some() {
                            // the field stays ready for the next keyword
                            this.kw_input.clear();
                            this.kw_pick = 0;
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                        // keyword sets: one click sets or removes the keyword
                        if !this.kw_sets.is_empty() {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                lr::field_label(ui, crate::tr("Satz"));
                                let names: Vec<String> = this.kw_sets.iter().map(|x| x.0.clone()).collect();
                                crate::lr::combo("bib-sw-satz").selected_text(names.get(this.kw_set).cloned().unwrap_or_default()).width(150.0).height(f32::INFINITY).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
                                    lr::list_menu(ui, "bib-sw-satz", names.len(), |ui, f| {
                                        for (i, n) in names.iter().enumerate().filter(|(_, n)| f.shows(n)) {
                                            if ui.selectable_value(&mut this.kw_set, i, n).clicked() || f.take_enter() {
                                                this.kw_set = i;
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                            });
                            let set_words = this.kw_sets.get(this.kw_set).map(|x| x.1.clone()).unwrap_or_default();
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                for w in &set_words {
                                    // the keyword of the photo this set word means: the same path, or for a plain name the same leaf
                                    let segs = library::keywords::split_typed(w);
                                    let leaf = segs.last().cloned().unwrap_or_default();
                                    let shown = segs.join(library::keywords::SHOWN_SEPARATOR);
                                    let have = keywords.iter().find(|(_, p)| search::fold_text(p) == search::fold_text(&shown) || segs.len() == 1 && search::fold_text(p.rsplit(" › ").next().unwrap_or(p)) == search::fold_text(&leaf));
                                    if ui.selectable_label(have.is_some(), &leaf).clicked() {
                                        match have {
                                            Some(h) => kw_remove = Some(h.clone()),
                                            None => kw_add = Some((None, w.clone())),
                                        }
                                    }
                                }
                            });
                        }
                        ui.add_space(6.0);
                        if ui.add_enabled_ui(!keywords.is_empty(), |ui| lr::secondary_button_full(ui, None, "Als Stichwortsatz sichern …")).inner.clicked() {
                            let n = crate::trf!("Satz {a}", a = this.kw_sets.len() + 1);
                            this.kw_set_dialog = Some((n, keywords.iter().map(|(_, s)| s.replace(" › ", "|")).collect()));
                        }
                        // photos that look alike (the button used to sit in the section "KI", which only exists with AI data)
                        ui.add_space(4.0);
                        let state = this.similar_state.as_ref().map(|(_, s)| s.clone());
                        let waiting = matches!(state, Some(SimilarState::Load | SimilarState::Computing));
                        let viewed = view_folder_guard::viewed(z.image);
                        let r = ui.add_enabled_ui(!waiting && !viewed, |ui| lr::secondary_button_full(ui, None, "Ähnliche Fotos")).inner;
                        if viewed {
                            view_folder_guard::why_tip(ui, &r);
                        }
                        if r.clicked() {
                            this.show_similar(ui.ctx());
                        }
                        // status right here, not down in the status bar
                        match state {
                            Some(SimilarState::Load) => {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(egui::Spinner::new().size(11.0));
                                    ui.label(egui::RichText::new(crate::tr("Bildvektoren werden geladen …")).small().color(lr::TEXT_DIM()));
                                });
                            }
                            Some(SimilarState::Computing) => {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(egui::Spinner::new().size(11.0));
                                    ui.label(egui::RichText::new(crate::tr("Bildvektor für dieses Foto wird berechnet …")).small().color(lr::TEXT_DIM()));
                                });
                            }
                            Some(SimilarState::Error(e)) => {
                                ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(&e)).small().color(lr::TEXT_DIM())).wrap());
                            }
                            None => {}
                        }
                    });
                    if kw_refused {
                        (kw_add, kw_remove, content_answer) = (None, None, None);
                    }
                    if let Some(a) = content_answer {
                        this.content_ideas_answer(z.image, a);
                    }
                    if let (Ok(Some(sidecars)), true) = (&viewed_target, kw_add.is_some() || kw_remove.is_some()) {
                        let label = match (&kw_add, &kw_remove) {
                            (Some((_, t)), _) => crate::trf!("Stichwort „{a}“ zugewiesen", a = t),
                            (None, Some((_, t))) => crate::trf!("Stichwort „{a}“ entfernt", a = t),
                            _ => String::new(),
                        };
                        let add = kw_add.take().map(|(id, t)| id.map_or(t, |id| this.kw_path(id)));
                        this.change_viewed_keywords(sidecars.clone(), add, kw_remove.take().map(|x| x.1), label);
                    }
                    if kw_add.is_some() || kw_remove.is_some() {
                        this.forget_content_ideas();
                        let target = this.target();
                        let label = match (&kw_add, &kw_remove) {
                            (Some((_, t)), _) => crate::trf!("Stichwort „{a}“ zugewiesen", a = t),
                            (None, Some((_, t))) => crate::trf!("Stichwort „{a}“ entfernt", a = t),
                            _ => String::new(),
                        };
                        // database and sidecars in the background, by id (exactly the keyword meant); ⌘Z takes it back
                        this.in_background(
                            move |db| {
                                let mut add = Vec::new();
                                match kw_add {
                                    Some((Some(id), _)) => add.push(id),
                                    Some((None, text)) => match library::keywords::resolve(db, &text, true)? {
                                        library::keywords::Resolved::Existing(id) | library::keywords::Resolved::Created(id) => add.push(id),
                                        library::keywords::Resolved::Missing => {}
                                        library::keywords::Resolved::Ambiguous(paths) => return Err(library::keywords::ambiguous_message(&text, &paths)),
                                    },
                                    None => {}
                                }
                                let remove: Vec<i64> = kw_remove.into_iter().map(|x| x.0).collect();
                                library::keywords::change(db, &target, &add, &remove)
                            },
                            move |b, actions, r| {
                                match r {
                                    Ok((_, snap)) => {
                                        actions.extend(library_manage::keyword_status(&snap).map(Action::Status));
                                        if !snap.is_empty() {
                                            b.manage.push(library_manage::Undo::Snap { label, snap, keywords: true, smart: false });
                                        }
                                    }
                                    Err(e) => actions.push(Action::Status(crate::trf!("Stichwörter: {e}", e = e))),
                                }
                                b.reload_keywords();
                            },
                        );
                    }
                });
                tray.add("Sammlungen", |ui: &mut egui::Ui, cx: &mut InfoPass| {
                    let _ = cx;
                    Section::new("Sammlungen").show(ui, |ui| {
                        if collections.is_empty() {
                            ui.label(egui::RichText::new(crate::tr("Keine")).color(lr::TEXT_DIM()));
                        }
                        for s in collections {
                            ui.label(s);
                        }
                    });
                });
            }
            let mut cx = InfoPass { lib: self, actions };
            tray.run(ui, &mut cx);
            });
            };
            info(ui);
            ((), false)
        });
    }

    /// The photo at the top of the Info panel (design): 3:2 on the window ground, the photo fitted in with rounded
    /// corners; a double click opens it in Develop like the grid.
    fn info_preview(&mut self, ui: &mut egui::Ui, z: &Row) -> bool {
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, (w / 1.5).round()), egui::Sense::click());
        ui.painter().rect_filled(rect, lr::RADIUS_INNER, lr::IMAGE_BG());
        let tex = self.texture(z.image, preview::small());
        if let Some(t) = tex {
            let quarters = self.turned.quarters(z.image);
            let s = crate::library_turn::turned_size(t.size_vec2(), quarters);
            let k = (rect.width() / s.x).min(rect.height() / s.y);
            let r = egui::Rect::from_center_size(rect.center(), s * k);
            crate::library_turn::paint_image(ui.painter(), t.id(), r, quarters, Color32::WHITE);
            lr::paint_corner_masks(ui.painter(), r, lr::RADIUS_INNER, lr::IMAGE_BG());
        }
        lr::hover_tip(ui, &resp, crate::tr("Doppelklick: im Entwickeln öffnen"));
        ui.add_space(8.0);
        resp.double_clicked()
    }

    /// Confirmation and background run "remove missing entries" ("Missing photos" view).
    fn missing_dialog(&mut self, ctx: &egui::Context) {
        // result of the background run "remove missing entries"
        let finished = self.missing_result.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(r) = finished {
            if let Err(e) = &r {
                eprintln!("Remove missing entries: {e}");
            }
            self.reload();
        }
        if self.missing_confirm {
            let ids: Vec<i64> = self.visible.iter().map(|&i| &self.rows[i]).filter(|z| z.status == 1 && z.folder != VIEW_FOLDER).map(|z| z.image).collect();
            let a = crate::dialog::show(
                ctx,
                "fehlend-raus",
                &crate::trf!("{a} entfernen?", a = crate::dialog::count(ids.len(), crate::tr("fehlenden Eintrag"), crate::tr("fehlende Einträge"))),
                crate::dialog::WIDTH,
                |ui| {
                    crate::dialog::text(ui, crate::tr("Zu diesen Einträgen gibt es keine Datei mehr. Entfernt werden nur die Einträge aus der Bibliothek, es wird keine Datei angefasst. Der Lightroom-Import legt sie nicht wieder an."));
                    crate::dialog::chip(ui, &crate::dialog::count(ids.len(), crate::tr("Eintrag"), crate::tr("Einträge")));
                },
                crate::dialog::Buttons::destructive(crate::tr("Einträge entfernen"), !ids.is_empty()),
            );
            match a {
                crate::dialog::Answer::Primary => {
                    self.missing_confirm = false;
                    let result = self.missing_result.clone();
                    sysdirs::thread::spawn(move || {
                        let _user = library::conn::as_user();
                        let r = Db::open(&library::db_path()).map_err(|e| e.to_string()).and_then(|db| db.remove_images(&ids, &[]).map_err(|e| e.to_string()));
                        *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                    });
                }
                crate::dialog::Answer::Cancel => self.missing_confirm = false,
                crate::dialog::Answer::Open => {}
            }
        }
    }

    // ───────────────────────────────────────────── Quick collection

    /// Read the quick collection from the database – not while jobs are still in flight
    /// (the display is then already more current than the database).
    fn quick_read(&mut self) {
        if self.quick_pending.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return;
        }
        let Some(db) = &self.db else { return };
        self.quick_id = db.quick_id();
        self.quick = self.quick_id.map(|id| db.images_of_collection(id).unwrap_or_default().into_iter().collect()).unwrap_or_default();
    }

    /// Job for the writer thread (started the first time); the UI never waits for the database.
    fn quick_send(&mut self, a: QuickJob) {
        use std::sync::atomic::Ordering;
        let feedback = self.quick_feedback_queue.clone();
        let open = self.quick_pending.clone();
        let ctx = self.quick_ctx.clone();
        let tx = self.quick_tx.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<QuickJob>();
            sysdirs::thread::spawn(move || {
                let _user = library::conn::as_user();
                while let Ok(a) = rx.recv() {
                    let new_collection = matches!(a, QuickJob::Save(_));
                    let r = Db::open(&library::db_path()).map_err(|e| e.to_string()).and_then(|db| {
                        match a {
                            QuickJob::Set(b, add) => db.quick_set(&b, add).map(|_| ()),
                            QuickJob::Clear => db.quick_clear().map(|_| ()),
                            QuickJob::Save(n) => db.quick_as_collection(&n).map(|_| ()),
                        }
                        .map_err(|e| e.to_string())
                    });
                    open.fetch_sub(1, Ordering::SeqCst);
                    feedback.lock().unwrap_or_else(|e| e.into_inner()).push((new_collection && r.is_ok(), r.err()));
                    if let Some(c) = &ctx {
                        c.request_repaint();
                    }
                }
            });
            tx
        });
        self.quick_pending.fetch_add(1, Ordering::SeqCst);
        self.loader.quick_sent += 1;
        let _ = tx.send(a);
    }

    /// Fetch finished jobs: report errors, re-read if needed (after "save as collection" the whole library).
    fn quick_feedback(&mut self, actions: &mut Vec<Action>) {
        if self.quick_pending.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return;
        }
        let feedback = std::mem::take(&mut *self.quick_feedback_queue.lock().unwrap_or_else(|e| e.into_inner()));
        if feedback.is_empty() {
            return;
        }
        let mut new_collection = false;
        let mut error = false;
        for (new, f) in feedback {
            new_collection |= new;
            if let Some(f) = f {
                error = true;
                actions.push(Action::Status(crate::trf!("Schnellsammlung: {f}", f = f)));
            }
        }
        if new_collection {
            self.reload();
        } else if error {
            // the display had run ahead: back to the state of the database
            self.quick_read();
            if self.source == Source::Quick {
                self.source_changed();
            }
        } else if self.quick_id.is_none() {
            // the first write created the collection: remember the ID for the display
            self.quick_read();
        }
    }

    /// Is the photo in the quick collection?
    pub fn in_quick(&self, image: i64) -> bool {
        self.quick.contains(&image)
    }

    /// Can the quick collection hold this photo? Not one of a folder only being viewed (no library entry).
    pub fn quick_possible(&self, image: i64) -> bool {
        !view_folder_guard::viewed(image)
    }

    /// Do any of these photos lack a library entry (photos of a viewed folder)? Then library-only functions refuse
    /// them ([`view_folder_guard`]).
    pub fn needs_library(&self, images: &[i64]) -> bool {
        needs_library(images)
    }

    /// B: these photos into the quick collection, or out of it when all are in. Returns why not, if refused.
    pub fn quick_toggle(&mut self, target: &[i64]) -> Option<String> {
        if target.is_empty() {
            return None;
        }
        // photos of a viewed folder: refused with the reason (before, the write failed and the mark vanished again)
        let target: Vec<i64> = self.in_view_order(target.iter().copied().filter(|&b| self.quick_possible(b)).collect());
        if target.is_empty() {
            return Some(view_folder_guard::reason());
        }
        let target = target.as_slice();
        let add = !target.iter().all(|b| self.quick.contains(b));
        // ⌘Z takes back exactly what changed (photos already in stay in)
        let changed: Vec<i64> = target.iter().copied().filter(|b| self.quick.contains(b) != add).collect();
        if add {
            self.quick.extend(target.iter().copied());
        } else {
            for b in target {
                self.quick.remove(b);
            }
        }
        if self.source == Source::Quick {
            self.source_changed();
        }
        self.quick_send(QuickJob::Set(target.to_vec(), add));
        let n = target.len();
        let label = match (add, n) {
            (true, 1) => crate::tr("Zur Schnellsammlung hinzugefügt").to_string(),
            (true, n) => crate::trf!("{n} Fotos zur Schnellsammlung hinzugefügt", n = n),
            (false, 1) => crate::tr("Aus der Schnellsammlung entfernt").to_string(),
            (false, n) => crate::trf!("{n} Fotos aus der Schnellsammlung entfernt", n = n),
        };
        self.manage.push(if add { library_manage::Undo::Quick { label, images: changed } } else { library_manage::Undo::QuickRemoved { label, images: changed } });
        self.last_was_rating = false;
        None
    }

    /// Empty the quick collection; ⌘Z puts the photos back in.
    fn quick_clear_undoable(&mut self) {
        let images: Vec<i64> = self.quick.drain().collect();
        if self.source == Source::Quick {
            self.source_changed();
        }
        self.quick_send(QuickJob::Clear);
        if !images.is_empty() {
            let label = crate::tr("Schnellsammlung geleert").to_string();
            self.manage.push(library_manage::Undo::QuickRemoved { label, images });
            self.last_was_rating = false;
        }
    }

    /// ⌘B: show the quick collection.
    pub fn show_quick(&mut self) {
        self.set_source(Source::Quick);
    }

    /// ⇧⌘B (clear) or ⌥⌘B (save as collection): open the confirmation.
    pub fn quick_ask(&mut self, save: bool) {
        if self.quick.is_empty() {
            return;
        }
        self.quick_query = if save { QuickQuery::Save(format!("Schnellsammlung {}", &library::backup::today()[..7]), true) } else { QuickQuery::Clear };
    }

    fn quick_context(&mut self, ui: &mut egui::Ui) {
        let empty = self.quick.is_empty();
        if lr::menu_item(ui, crate::tr("Als Sammlung sichern …"), &crate::shortcuts::display("quick_save"), !empty) {
            self.quick_ask(true);
        }
        ui.separator();
        if lr::menu_item(ui, crate::tr("Schnellsammlung leeren …"), &crate::shortcuts::display("quick_clear"), !empty) {
            self.quick_ask(false);
        }
    }

    /// Confirmations "Clear quick collection?" and "Save as collection".
    fn quick_dialogs(&mut self, ctx: &egui::Context) {
        use crate::dialog;
        let n = self.quick.len();
        match self.quick_query.clone() {
            QuickQuery::Off => {}
            QuickQuery::Clear => {
                let a = dialog::show(
                    ctx,
                    "schnell-leeren",
                    crate::tr("Schnellsammlung leeren?"),
                    dialog::WIDTH,
                    |ui| {
                        dialog::text(ui, crate::tr("Die Fotos bleiben in der Bibliothek."));
                        dialog::chip(ui, &dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")));
                    },
                    dialog::Buttons::destructive(crate::tr("Leeren"), n > 0),
                );
                match a {
                    dialog::Answer::Primary => {
                        self.quick_query = QuickQuery::Off;
                        self.quick_clear_undoable();
                    }
                    dialog::Answer::Cancel => self.quick_query = QuickQuery::Off,
                    dialog::Answer::Open => {}
                }
            }
            QuickQuery::Save(mut name, mut clear) => {
                let buttons = dialog::Buttons::confirm(crate::tr("Sichern"), n > 0 && !name.trim().is_empty());
                let a = dialog::show(
                    ctx,
                    "schnell-sichern",
                    crate::tr("Schnellsammlung als Sammlung sichern"),
                    dialog::WIDTH,
                    |ui| {
                        dialog::input(ui, crate::tr("Name der neuen Sammlung"), &mut name);
                        dialog::chip(ui, &dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")));
                        dialog::options(ui, |ui| {
                            dialog::option(ui, &mut clear, crate::tr("Schnellsammlung danach leeren"), crate::tr("Aus: die Fotos bleiben zusätzlich in der Schnellsammlung"), None);
                        });
                    },
                    buttons,
                );
                match a {
                    dialog::Answer::Primary => {
                        self.quick_query = QuickQuery::Off;
                        self.quick_send(QuickJob::Save(name.trim().to_string()));
                        if clear {
                            self.quick_clear_undoable();
                        }
                    }
                    dialog::Answer::Cancel => self.quick_query = QuickQuery::Off,
                    dialog::Answer::Open => self.quick_query = QuickQuery::Save(name, clear),
                }
            }
        }
    }

    /// "Aus Lightroom importieren": one flow – choose the catalog (one found in the Pictures folder is suggested),
    /// check it (reads only: what would come and what is already there), import (writes; the edits come along in the
    /// same run). The gold main button is always the step needed now ([`crate::lightroom_state::Step`]); a catalog that
    /// cannot be read says why in the dialog, and the import button stays disabled with the reason.
    fn lr_dialog(&mut self, ctx: &egui::Context) {
        use crate::dialog;
        use crate::lightroom_state::{date, default_set_name, failure_text, Check, LrState, Step};
        if !self.lr_window {
            self.lr_state = None;
            return;
        }
        let (running, kind, message, fraction, handover_seen) = {
            let a = self.work.lock().unwrap_or_else(|e| e.into_inner());
            (a.running, a.kind, a.message.clone(), a.fraction, a.handover_seen)
        };
        let handover_now = HANDOVER_RUNNING.load(std::sync::atomic::Ordering::SeqCst);
        let lr_running = running && matches!(kind, "lightroom" | "lr_handover");
        // other work blocks the buttons: what runs, why, for how long and how much longer
        let running_other = self.running_blocking().filter(|_| !lr_running);
        // state once when opening and after every run (no file access per frame)
        let st = self.lr_state.get_or_insert_with(|| self.db.as_ref().map(LrState::read).unwrap_or_default()).clone();
        // without a chosen catalog: list Lightroom's folder once in the background (only names, nothing is opened)
        if st.catalog.is_none() && !self.lr_search_started {
            self.lr_search_started = true;
            let (found, c) = (self.lr_found.clone(), ctx.clone());
            sysdirs::thread::spawn(move || {
                let v = crate::lightroom_state::search_dir().map(|d| library::lightroom::find_catalogs(&d)).unwrap_or_default();
                *found.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
                c.request_repaint();
            });
        }
        let suggestion = self.lr_found.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|v| v.first().cloned()).filter(|_| st.catalog.is_none());
        let check: Option<Check> = self.lr_check.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(k, _)| Some(k) == st.catalog.as_ref()).map(|(_, c)| c.clone());
        let failed: Option<String> = self.lr_failed.as_ref().filter(|(k, _)| Some(k) == st.catalog.as_ref()).map(|(_, e)| e.clone());
        let step = st.step(check.as_ref(), failed.is_some(), suggestion.is_some(), lr_running);
        // Lightroom open (lock file, changes in the WAL): looked at every two seconds, only file metadata
        if let Some(k) = st.catalog.as_ref().filter(|_| st.catalog_found) {
            let stale = self.lr_in_use.as_ref().is_none_or(|(p, _, t)| p != k || t.elapsed().as_secs() >= 2);
            if stale {
                self.lr_in_use = Some((k.clone(), library::lightroom::catalog_in_use(k), sysdirs::clock::Instant::now()));
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
        let in_use = self.lr_in_use.as_ref().is_some_and(|(p, u, _)| Some(p) == st.catalog.as_ref() && *u);
        if self.lr_set_name.is_none() {
            if let Some(k) = st.catalog.as_ref().or(suggestion.as_ref()) {
                self.lr_set_name = Some(default_set_name(k));
            }
        }
        let (mut choose, mut check_now, mut import, mut handover, mut show_report) = (false, false, false, false, false);
        let report = self.report.clone().filter(|v| v["kind"] == "lightroom" || v["kind"] == "lr_handover");
        let mut set_name = self.lr_set_name.clone().unwrap_or_default();
        let set_before = set_name.clone();
        let answer = dialog::show(
            ctx,
            "lightroom",
            crate::tr("Aus Lightroom importieren"),
            520.0,
            |ui| {
                dialog::text(ui, crate::tr("graineo liest den Lightroom-Katalog nur."));
                ui.add_space(4.0);
                // ── Catalog: the chosen (or found) catalog in its own field, the button to change it beside it
                lr_section_head(ui, crate::tr("Katalog"), None);
                match (&st.catalog, &suggestion) {
                    (Some(k), _) if !st.catalog_found => lr_status_row(ui, Some(dialog::Verdict::Red), &failure_text("", k), |_| {}),
                    (None, Some(_)) => dialog::hint(ui, crate::tr("Gefunden:")),
                    _ => {}
                }
                let shown = st.catalog.as_ref().or(suggestion.as_ref()).map(|k| k.display().to_string());
                let empty = if st.catalog.is_none() && suggestion.is_none() && self.lr_found.lock().unwrap_or_else(|e| e.into_inner()).is_none() { "Sucht nach Katalogen …" } else { "Noch nichts gewählt" };
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // the main button already chooses: no second button for the same
                        if step != Step::Choose && ui.add_enabled(!lr_running, egui::Button::new(crate::tr(if st.catalog.is_some() { "Ändern …" } else { "Anderen wählen …" }))).clicked() {
                            choose = true;
                        }
                        lr::value_field(ui, shown.as_deref(), empty);
                    });
                });
                if st.catalog.is_none() && suggestion.is_none() && self.lr_found.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    // test runs without a search folder look nowhere: then there is nothing to say
                    if let Some(dir) = crate::lightroom_state::search_dir() {
                        dialog::hint(ui, &crate::trf!("In „{a}“ ist keiner.", a = dir.display()));
                    }
                }
                if in_use {
                    dialog::warning(ui, crate::tr("Lightroom ist geöffnet: Die neuesten Änderungen fehlen."));
                }
                lr_separator(ui);
                // ── Import: check (reads only), then import; the edits come along
                lr_section_head(ui, crate::tr("Importieren"), Some(("lr-import", &crate::help::LR_IMPORT)));
                if lr_running {
                    let cancellable = kind == "lr_handover" || handover_now || handover_seen;
                    lr_progress(ui, fraction, &message, cancellable && handover_now);
                } else if let (Some(e), Some(k)) = (failed.as_ref().or(match &check {
                    Some(Check::Failed(e)) => Some(e),
                    _ => None,
                }), st.catalog.as_ref())
                {
                    lr_status_row(ui, Some(dialog::Verdict::Red), &failure_text(e, k), |ui| {
                        if ui.add_enabled(!running, egui::Button::new(crate::tr("Erneut prüfen"))).clicked() {
                            check_now = true;
                        }
                    });
                    egui::CollapsingHeader::new(egui::RichText::new(crate::tr("Details")).small().color(lr::TEXT_DIM())).id_salt("lr-fehler").default_open(false).show(ui, |ui| {
                        dialog::hint(ui, e);
                    });
                } else {
                    match &check {
                        Some(Check::Running) => {
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), LR_ROW_H), egui::Layout::left_to_right(egui::Align::Center), |ui| dialog::pending(ui, crate::tr("Liest den Katalog …")));
                        }
                        Some(Check::Done(p)) => {
                            let photos = |n: usize| dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"));
                            lr_status_row(ui, Some(dialog::Verdict::Green), &crate::trf!("{a}, davon {b} neu", a = photos(p.images), b = dialog::number(p.new_images)), |_| {});
                            let mut parts = vec![
                                dialog::count(p.collections + p.smart_collections, crate::tr("Sammlung"), crate::tr("Sammlungen")),
                                dialog::count(p.keywords, crate::tr("Stichwort"), crate::tr("Stichwörter")),
                                edited_photos(p.edited),
                            ];
                            if p.collection_sets > 0 {
                                parts.insert(1, dialog::count(p.collection_sets, crate::tr("Sammlungssatz"), crate::tr("Sammlungssätze")));
                            }
                            dialog::text(ui, &parts.join(" · "));
                            if let Some(v) = p.catalog_version.filter(|_| p.newer_format()) {
                                dialog::warning(ui, &newer_format_text(v));
                            }
                            if !p.catalog_gaps.is_empty() {
                                dialog::hint(ui, &crate::trf!("Im Katalog fehlt: {a}. Diese Angaben bleiben leer.", a = p.catalog_gaps.join(", ")));
                            }
                            if !p.roots_unreachable.is_empty() {
                                dialog::warning(ui, &crate::trf!("{a} gerade nicht erreichbar: {b}", a = dialog::count(p.roots_unreachable.len(), crate::tr("Ordner"), crate::tr("Ordner")), b = p.roots_unreachable.join(", ")));
                            }
                            if !p.roots_network.is_empty() {
                                dialog::hint(ui, &crate::trf!("{a} im Netzwerk, nicht geprüft: {b}", a = dialog::count(p.roots_network.len(), crate::tr("Ordner"), crate::tr("Ordner")), b = p.roots_network.join(", ")));
                            }
                        }
                        _ => {
                            let (verdict, text) = match &st.import {
                                Some(i) => (Some(dialog::Verdict::Green), crate::trf!("Zuletzt importiert: {d} · {n}", d = date(i.time), n = dialog::count(i.photos, crate::tr("Foto"), crate::tr("Fotos")))),
                                None => (None, crate::tr("Noch nicht importiert").to_string()),
                            };
                            lr_status_row(ui, verdict.filter(|_| st.catalog_found), &text, |ui| {
                                if st.import.is_some() && st.catalog_found && ui.add_enabled(!running, egui::Button::new(crate::tr("Erneut prüfen"))).clicked() {
                                    check_now = true;
                                }
                            });
                            if st.import.is_some() {
                                // the edits came along; a cancelled handover can be continued
                                let text = match &st.handover {
                                    Some(h) if h.cancelled => crate::trf!("Bearbeitungen: abgebrochen am {d} · {n} übernommen", d = date(h.time), n = dialog::number(h.taken)),
                                    Some(h) => crate::trf!("Bearbeitungen: {n} übernommen · {d}", n = dialog::number(h.taken), d = date(h.time)),
                                    None => crate::tr("Bearbeitungen: noch nicht übernommen").to_string(),
                                };
                                dialog::hint(ui, &text);
                            }
                        }
                    }
                }
                // collection set: the catalog's collections go into one set (empty: at the top as in Lightroom)
                if st.catalog_found || suggestion.is_some() {
                    ui.add_space(4.0);
                    ui.add_enabled_ui(!lr_running, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(crate::tr("Sammlungssatz")).color(lr::TEXT_DIM()));
                            let r = crate::lr::edit_field(ui, egui::TextEdit::singleline(&mut set_name).hint_text(crate::tr("Oberste Ebene")).desired_width(240.0));
                            lr::hover_tip(ui, &r, "Die Sammlungen aus Lightroom kommen in diesen Sammlungssatz");
                        });
                    });
                }
                // ── Other work blocks the buttons: what runs, why, for how long and how much longer
                if let Some(r) = running_other.as_ref() {
                    lr_separator(ui);
                    dialog::blocked(ui, BLOCKED_WHY, r);
                }
                // ── Result of the last run in this session (details collapsed)
                if let Some(v) = report.as_ref().filter(|_| !lr_running) {
                    lr_separator(ui);
                    let u = &v["handover"];
                    let i = &v["import"];
                    let conflicts = i["conflicts"].as_array().map_or(0, |x| x.len()) + v["sync"]["conflicts"].as_array().map_or(0, |x| x.len());
                    let open = u["unreachable"].as_u64().unwrap_or(0) + u["errors"].as_u64().unwrap_or(0) + u["conflicts"].as_u64().unwrap_or(0);
                    let mut parts = Vec::new();
                    if !i.is_null() {
                        parts.push(crate::trf!("{n} neu importiert", n = dialog::count(i["new_images"].as_u64().unwrap_or(0) as usize, crate::tr("Foto"), crate::tr("Fotos"))));
                    }
                    if !u.is_null() {
                        // the same count as "bearbeitet" when checking: photos Lightroom marks as edited
                        let edited = u["edited"].as_u64().or_else(|| u["written"].as_u64()).unwrap_or(0) as usize;
                        parts.push(crate::trf!("{n} übernommen", n = edited_photos(edited)));
                    }
                    if let Some(e) = v["handover_error"].as_str() {
                        parts.push(crate::trf!("Bearbeitungen: {e}", e = e));
                    }
                    if conflicts as u64 + open > 0 {
                        parts.push(crate::trf!("{n} offen", n = conflicts as u64 + open));
                    }
                    let verdict = if conflicts as u64 + open > 0 || u["cancelled"] == true || !v["handover_error"].is_null() { dialog::Verdict::Yellow } else { dialog::Verdict::Green };
                    dialog::outcome(ui, verdict, &format!("{}: {}", crate::tr("Fertig"), parts.join(" · ")), &[]);
                    if let Some(t) = not_taken_text(v) {
                        dialog::hint(ui, &crate::trf!("Nicht übernommen: {a}", a = t));
                    }
                    if let Some(n) = i["catalog_version"].as_i64().filter(|_| i["newer_format"] == true) {
                        dialog::warning(ui, &newer_format_text(n));
                    }
                    egui::CollapsingHeader::new(egui::RichText::new(crate::tr("Details")).small().color(lr::TEXT_DIM())).id_salt("lr-details").default_open(false).show(ui, |ui| {
                        report_table(ui, v);
                        if ui.button(crate::system::show_report_label()).clicked() {
                            show_report = true;
                        }
                    });
                }
            },
            dialog::Buttons {
                // running: closing does not stop the run (it goes on in the background); the handover has its own "Abbrechen"
                cancel: if lr_running { crate::tr("Im Hintergrund fortsetzen") } else { crate::tr("Schließen") },
                primary: match step {
                    Step::Choose => Some((crate::tr("Katalog wählen …"), dialog::Style::Normal, !lr_running)),
                    Step::CheckSuggestion | Step::Check => Some((crate::tr("Prüfen"), dialog::Style::Normal, !running)),
                    Step::Import => Some((crate::tr("Importieren"), dialog::Style::Normal, !running)),
                    Step::Handover => Some((crate::tr("Bearbeitungen übernehmen"), dialog::Style::Normal, !running)),
                    // shown, but disabled: the dialog says why
                    Step::Blocked => Some((crate::tr("Importieren"), dialog::Style::Normal, false)),
                    Step::Wait if !lr_running => Some((crate::tr("Prüfen"), dialog::Style::Normal, false)),
                    Step::Wait | Step::Done => None,
                },
                enter: dialog::Enter::Auto,
            },
        );
        // still unset (no catalog known yet): stays unset, so the catalog's name comes in as soon as there is one
        if self.lr_set_name.is_some() || set_name != set_before {
            self.lr_set_name = Some(set_name);
        }
        match answer {
            dialog::Answer::Cancel => self.lr_window = false,
            dialog::Answer::Primary => match step {
                Step::Choose => choose = true,
                Step::CheckSuggestion => {
                    if let Some(s) = suggestion.clone() {
                        self.lr_use_catalog(ctx, s);
                    }
                }
                Step::Check => check_now = true,
                Step::Import => import = true,
                Step::Handover => handover = true,
                Step::Blocked | Step::Wait | Step::Done => {}
            },
            dialog::Answer::Open => {}
        }
        if choose {
            crate::file_dialog::file(ctx, "lr-katalog-wahl", |d| d.add_filter(crate::tr("Lightroom-Katalog"), &["lrcat"]));
        }
        if let Some(p) = crate::file_dialog::fetch_one("lr-katalog-wahl") {
            self.lr_set_name = None;
            self.lr_use_catalog(ctx, p);
        }
        if check_now {
            if let Some(k) = st.catalog.clone() {
                self.lr_start_check(ctx, k);
            }
        }
        if import {
            self.report = None;
            self.lr_failed = None;
            self.start_job(ctx, "lightroom", st.catalog.clone());
        }
        if handover {
            self.report = None;
            self.lr_failed = None;
            self.start_job(ctx, "lr_handover", st.catalog.clone());
        }
        if show_report {
            // reading the folder (many reports, slow disk) stays out of the drawing thread
            sysdirs::thread::spawn(|| {
                if let Some(p) = crate::lightroom_state::newest_report(&library::data_dir().join("reports")) {
                    crate::system::show(p);
                }
            });
        }
    }

    /// Take this catalog: remembered in the background (never wait for the write lock in the UI), then checked right
    /// away (reads only).
    fn lr_use_catalog(&mut self, ctx: &egui::Context, catalog: PathBuf) {
        self.lr_failed = None;
        let k = catalog.clone();
        self.in_background(move |db| db.set_info("lightroom_catalog", &k.to_string_lossy()).map_err(|e| e.to_string()), |s, _, _| s.lr_state = None);
        // shown as chosen right away (the state is read again once it is stored)
        if let Some(st) = &mut self.lr_state {
            st.catalog_found = catalog.exists();
            st.catalog = Some(catalog.clone());
        }
        self.lr_start_check(ctx, catalog);
    }

    /// "Prüfen": read the catalog and compare it with the library, without writing to either.
    fn lr_start_check(&mut self, ctx: &egui::Context, catalog: PathBuf) {
        self.lr_failed = None;
        *self.lr_check.lock().unwrap_or_else(|e| e.into_inner()) = Some((catalog.clone(), crate::lightroom_state::Check::Running));
        let (slot, c) = (self.lr_check.clone(), ctx.clone());
        sysdirs::thread::spawn(move || {
            pools::platform::set_priority(pools::platform::Priority::Utility);
            let r = Db::read_only(&library::db_path()).map_err(|e| e.to_string()).and_then(|db| library::lightroom::preview(&db, &catalog));
            let v = match r {
                Ok(p) => crate::lightroom_state::Check::Done(p),
                Err(e) => crate::lightroom_state::Check::Failed(e),
            };
            let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
            // a newer check (another catalog) replaces this one
            if g.as_ref().is_some_and(|(k, _)| *k == catalog) {
                *g = Some((catalog, v));
            }
            drop(g);
            c.request_repaint();
        });
    }

    /// Confirmation "Rebuild library?" (requested from the settings, Library → Maintenance).
    fn rebuild_dialog(&mut self, ctx: &egui::Context) {
        if !self.rebuild_confirm {
            return;
        }
        let n = self.rows.iter().filter(|z| z.folder != VIEW_FOLDER).count();
        let busy = self.running_blocking();
        let a = crate::dialog::show(
            ctx,
            "rebuild",
            crate::tr("Bibliothek neu aufbauen?"),
            crate::dialog::WIDTH,
            |ui| {
                crate::dialog::text(ui, crate::tr("Erzeugt die Bibliothek frisch aus Ordnern, Begleitdateien und Lightroom-Katalog. Bearbeitungen, Stichwörter und Sammlungen kommen aus der bisherigen Bibliothek mit. Sie bleibt als Datei liegen, dazu entsteht eine Sicherung."));
                crate::dialog::chip(ui, &crate::trf!("heute {a}", a = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"))));
                if let Some(r) = &busy {
                    crate::dialog::blocked(ui, BLOCKED_WHY, r);
                }
            },
            crate::dialog::Buttons::confirm(crate::tr("Neu aufbauen"), busy.is_none()),
        );
        match a {
            crate::dialog::Answer::Primary if busy.is_none() => {
                self.rebuild_confirm = false;
                self.start_job(ctx, "rebuild", None);
            }
            crate::dialog::Answer::Cancel => self.rebuild_confirm = false,
            _ => {}
        }
    }
}

/// Section heading of the Lightroom dialog: capitals, optionally "?" with a help card.
fn lr_section_head(ui: &mut egui::Ui, title: &str, help: Option<(&str, &crate::help::Card)>) {
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        let g = lr::caps(ui.painter(), title, lr::semibold(10.5), lr::TEXT_DIM());
        let (r, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
        ui.painter().galley(r.min, g, lr::TEXT_DIM());
        if let Some((salt, card)) = help {
            crate::help::info(ui, salt, title, card);
        }
    });
}

/// One line of state (status dot, text) with the section's own button on the right – fixed height, so that
/// the progress taking its place does not move anything.
fn lr_status_row(ui: &mut egui::Ui, verdict: Option<crate::dialog::Verdict>, text: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), LR_ROW_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::hover());
        if let Some(v) = verdict {
            let c = match v {
                crate::dialog::Verdict::Green => crate::lr::STATE_OK(),
                crate::dialog::Verdict::Yellow => crate::lr::STATE_WARN(),
                crate::dialog::Verdict::Red => crate::lr::STATE_ERROR(),
            };
            ui.painter().circle_filled(r.center(), 4.0, c);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            right(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(text)).color(lr::TEXT())).truncate());
            });
        });
    });
}

const LR_ROW_H: f32 = 40.0;

/// Progress in place of the state line (the section heading names the action): bar with the real share when the
/// total is known, "Cancel" next to it when the step can be cancelled, below it the current step.
/// Wording of the count line for the kind filter (0 photos, 1 videos, 2 both): the name of "all" and what is counted.
fn count_words(kind: u8) -> (&'static str, &'static str) {
    match kind {
        1 => ("Alle Videos", "Videos"),
        2 => ("Alle Medien", "Medien"),
        _ => ("Alle Fotos", "Fotos"),
    }
}

fn lr_progress(ui: &mut egui::Ui, fraction: Option<f32>, message: &str, cancellable: bool) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), LR_ROW_H), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 22.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if cancellable && crate::lr::secondary_button_sized(ui, None, "Abbrechen", 0.0, 20.0).clicked() {
                HANDOVER_CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 0.0, crate::lr::gray(0x33));
            let blue = lr::BLUE();
            match fraction {
                Some(f) => {
                    ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(r.width() * f.clamp(0.0, 1.0), r.height())), 0.0, blue);
                }
                None => {
                    // indeterminate: a short segment moving through
                    let t = ui.input(|i| i.time) as f32;
                    let x = r.left() + (t * 0.6).fract() * (r.width() + 80.0) - 80.0;
                    ui.painter().rect_filled(egui::Rect::from_x_y_ranges(x.max(r.left())..=(x + 80.0).min(r.right()), r.y_range()), 0.0, blue);
                    ui.ctx().request_repaint();
                }
            }
        });
        let share = fraction.map(|f| format!(" · {} %", (f * 100.0).floor() as u32)).unwrap_or_default();
        ui.add(egui::Label::new(egui::RichText::new(format!("{}{share}", crate::menu::i18n::tr_msg(message))).small().color(lr::TEXT_DIM())).truncate());
    });
}

fn lr_separator(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 9.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, crate::lr::gray(0x2c)));
}

/// Cancels a running handover of the Lightroom edits (after the current photo; a new run continues).
static HANDOVER_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HANDOVER_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Take over the Lightroom develop data into the sidecars ([`library::lr_handover`]), with protocol in the reports folder.
fn lightroom_handover(db: &Db, catalog: &std::path::Path, step: &dyn Fn(Option<f32>, &str)) -> Result<serde_json::Value, String> {
    use std::sync::atomic::Ordering;
    HANDOVER_CANCEL.store(false, Ordering::SeqCst);
    HANDOVER_RUNNING.store(true, Ordering::SeqCst);
    let r = library::lr_handover::run_with(
        db,
        catalog,
        true,
        &|done, total| step((total > 0).then(|| done as f32 / total as f32), &crate::trf!("Lightroom-Bearbeitungen übernehmen … {a} von {b}", a = thousands(done), b = thousands(total))),
        &HANDOVER_CANCEL,
        &rawdev::lr_masks::not_taken,
    );
    HANDOVER_RUNNING.store(false, Ordering::SeqCst);
    let r = r?;
    let mut v = r.json();
    // Lightroom keeps AI edits beside the catalog (`NAME.lrcat-data`); a catalog copied without that folder has lost
    // them in Lightroom itself as well
    if r.not_taken.get(rawdev::lr_masks::AI_MASKS).is_some_and(|n| *n > 0) {
        let mut data = catalog.as_os_str().to_owned();
        data.push("-data");
        v["ai_data_missing"] = (!std::path::Path::new(&data).is_dir()).into();
    }
    if let Some(p) = library::lr_handover::save_protocol(&r) {
        v["log"] = serde_json::json!(p);
    }
    Ok(v)
}

/// "11 bearbeitete Fotos": photos (originals and virtual copies) Lightroom marks as edited – one term and one count
/// when checking and after the handover.
/// Library file of the reference frame of merged photo `file` (recipe: the chosen reference, else the middle frame;
/// read at most twice a second).
fn merge_reference_file(file: i64) -> Option<i64> {
    static CACHE: std::sync::Mutex<Option<(i64, sysdirs::clock::Instant, Option<i64>)>> = std::sync::Mutex::new(None);
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((f, t, v)) = g.as_ref() {
        if *f == file && t.elapsed() < std::time::Duration::from_millis(500) {
            return *v;
        }
    }
    let v = library::merge::recipe_of_file(file).and_then(|(r, _)| {
        let reference = serde_json::from_str::<hdr::Settings>(&r.settings).ok().and_then(|s| s.reference).unwrap_or(r.sources.len() / 2);
        r.sources.get(reference.min(r.sources.len().saturating_sub(1))).map(|s| s.file)
    });
    *g = Some((file, sysdirs::clock::Instant::now(), v));
    v
}

fn edited_photos(n: usize) -> String {
    crate::dialog::count(n, crate::tr("bearbeitetes Foto"), crate::tr("bearbeitete Fotos"))
}

fn newer_format_text(version: i64) -> String {
    crate::trf!(
        "Neueres Katalogformat als getestet ({a}, getestet: {b}). graineo importiert trotzdem; was fehlt, steht im Bericht.",
        a = version,
        b = library::lightroom::TESTED_DB_VERSION
    )
}

/// What the catalog has and graineo did not take over (import and handover of one run), as one line; `None` if
/// nothing. Kinds of the develop settings: [`rawdev::lr_masks::not_taken`].
fn not_taken_text(v: &serde_json::Value) -> Option<String> {
    let i = &v["import"]["not_taken"];
    let u = &v["handover"]["not_taken"];
    let get = |x: &serde_json::Value, k: &str| x[k].as_u64().unwrap_or(0) as usize;
    let kinds: [(usize, &str, &str); 9] = [
        (get(u, rawdev::lr_masks::AI_MASKS), crate::tr("KI-Maske"), crate::tr("KI-Masken")),
        (get(u, rawdev::lr_masks::RANGE_MASKS), crate::tr("Bereichsmaske"), crate::tr("Bereichsmasken")),
        (get(u, rawdev::lr_masks::SUBTRACTIONS), crate::tr("Maske mit Subtraktion"), crate::tr("Masken mit Subtraktion")),
        (get(u, rawdev::lr_masks::OTHER_MASKS), crate::tr("andere Maske"), crate::tr("andere Masken")),
        (get(u, rawdev::lr_masks::POINT_COLOR), crate::tr("Punktfarbe"), crate::tr("Punktfarben")),
        (get(u, rawdev::lr_masks::REMOVE_SPOTS), crate::tr("Entfernen-Punkt"), crate::tr("Entfernen-Punkte")),
        (get(i, "synonyms"), crate::tr("Stichwort-Synonym"), crate::tr("Stichwort-Synonyme")),
        (get(i, "stacks"), crate::tr("Stapel"), crate::tr("Stapel")),
        (get(i, "unknown_labels"), crate::tr("Etikett ohne Farbe (nur Text)"), crate::tr("Etiketten ohne Farbe (nur Text)")),
    ];
    let mut parts: Vec<String> = kinds.iter().filter(|(n, ..)| *n > 0).map(|(n, one, many)| crate::dialog::count(*n, one, many)).collect();
    if v["handover"]["ai_data_missing"] == true {
        parts.push(crate::tr("KI-Daten des Katalogs fehlen (Ordner „.lrcat-data“)").to_string());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn report_table(ui: &mut egui::Ui, v: &serde_json::Value) {
    let i = &v["import"];
    let a = &v["sync"];
    let n = |x: &serde_json::Value| x.as_u64().map_or("–".to_string(), |n| thousands(n as usize));
    // long values wrap inside the dialog width instead of widening the window
    let value_width = (ui.available_width() - 190.0).max(160.0);
    egui::Grid::new("lr-bericht").num_columns(2).spacing([16.0, 3.0]).max_col_width(value_width).striped(true).show(ui, |ui| {
        let mut row = |k: &str, w: String| {
            ui.label(egui::RichText::new(k).color(lr::TEXT_DIM()));
            ui.add(egui::Label::new(w).wrap());
            ui.end_row();
        };
        if !i.is_null() {
            row(crate::tr("Fotos"), crate::trf!("{a} (davon {b} neu, {c} virtuelle Kopien)", a = n(&i["images"]), b = n(&i["new_images"]), c = n(&i["virtual_copies"])));
            let formats = i["per_format"].as_object().map(|o| o.iter().map(|(k, v)| format!("{k} {}", n(v))).collect::<Vec<_>>().join(" · ")).unwrap_or_default();
            row(crate::tr("Dateien"), format!("{} – {formats}", n(&i["files"])));
            row(crate::tr("Ordner"), crate::trf!("{a} in {b} Stammordnern", a = n(&i["folder"]), b = n(&i["roots"])));
            row(crate::tr("Bewertungen"), crate::trf!("{a} mit Sternen · {b} markiert · {c} abgelehnt · {d} mit Etikett", a = n(&i["with_stars"]), b = n(&i["flagged"]), c = n(&i["rejected"]), d = n(&i["with_label"])));
            row(crate::tr("Stichwörter"), crate::trf!("{a} ({b} Zuordnungen)", a = n(&i["keywords"]), b = n(&i["keyword_assignments"])));
            row(crate::tr("Sammlungen"), crate::trf!("{a} · {b} Sätze · {c} Smart ({d} mit Regel)", a = n(&i["collections"]), b = n(&i["collection_sets"]), c = n(&i["smart_collections"]), d = n(&i["smart_translated"])) + &match i["own_sequence_kept"].as_u64().unwrap_or(0) {
                0 => String::new(),
                k => crate::trf!(" · {a} mit eigener Reihenfolge behalten", a = k),
            });
            row(crate::tr("Titel · GPS"), crate::trf!("{a} mit Titel · {b} mit GPS-Position", a = n(&i["with_title"]), b = n(&i["with_position"])));
            if let Some(o) = i["unknown_labels"].as_object().filter(|o| !o.is_empty()) {
                row(crate::tr("Etiketten ohne Farbe"), o.iter().map(|(k, v)| format!("„{k}“ {}", n(v))).collect::<Vec<_>>().join(" · "));
            }
            let conflicts_n = i["conflicts"].as_array().map_or(0, |a| a.len());
            row(crate::tr("Konflikte"), conflicts_n.to_string());
            if let Some(version) = i["catalog_version"].as_i64() {
                let newer = if i["newer_format"] == true { crate::trf!(" – neuer als getestet ({a})", a = library::lightroom::TESTED_DB_VERSION) } else { String::new() };
                row(crate::tr("Katalogformat"), format!("{version}{newer}"));
            }
            if let Some(g) = i["catalog_gaps"].as_array().filter(|g| !g.is_empty()) {
                row(crate::tr("Im Katalog fehlt"), g.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "));
            }
            row(crate::tr("Dauer"), format!("{} ms", n(&v["import_duration_ms"])));
        }
        let u = &v["handover"];
        if !u.is_null() {
            row(
                crate::tr("Lightroom-Bearbeitungen"),
                crate::trf!(
                    "{a} geschrieben · {b} schon vorhanden · {c} Foto nicht gefunden · {d} Ziel nicht erreichbar",
                    a = n(&u["written"]),
                    b = n(&u["already"]),
                    c = n(&u["not_found"]),
                    d = n(&u["unreachable"])
                ),
            );
            row(crate::tr("Davon Kopien"), n(&u["copies"]));
            row(crate::tr("Bearbeitet (in Lightroom)"), n(&u["edited"]));
            row(crate::tr("Fehler"), format!("{} · {}", n(&u["errors"]), crate::trf!("{a} Konflikte", a = n(&u["conflicts"]))));
        }
        if let Some(t) = not_taken_text(v) {
            row(crate::tr("Nicht übernommen"), t);
        }
        if !a.is_null() {
            row(crate::tr("Vorhanden"), n(&a["existing"]));
            row(crate::tr("Fehlend"), n(&a["missing"]));
            let off = a["offline"].as_array().map(|l| l.iter().map(|o| format!("{} ({})", o["path"].as_str().unwrap_or(""), n(&o["files"]))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            row(crate::tr("Nicht verbunden"), if off.is_empty() { "–".into() } else { off });
            row(crate::tr("Neu von der Platte"), n(&a["newly_added"]));
            row(crate::tr("Begleit-JPEGs (RAW+JPEG)"), n(&a["sidecars"]));
            row(crate::tr("Ordner nicht in der Bibliothek"), crate::trf!("{a} mit {b} Fotos", a = a["unknown_folders"].as_object().map_or(0, |o| o.len()), b = n(&a["unknown_folders_images"])));
            row(crate::tr("Begleitdateien"), crate::trf!("{a} neu geschrieben ({b} waren defekt) · {c} aus Datei übernommen · {d} in Datei geschrieben · {e} offen (Anlegen aus)", a = n(&a["sidecar_new"]), b = n(&a["sidecar_broken"]), c = n(&a["from_sidecar"]), d = n(&a["in_sidecar"]), e = n(&a["sidecar_would"])));
            row(crate::tr("Wieder verknüpft"), n(&a["relinked"]));
        }
    });
}

/// Why a chosen folder cannot be added: its drive is not connected (macOS `/Volumes/<name>` missing) or the folder
/// itself is gone.
fn missing_folder_reason(o: &std::path::Path) -> String {
    let mut c = o.components();
    let drive_gone = matches!((c.next(), c.next(), c.next()), (Some(std::path::Component::RootDir), Some(v), Some(name)) if v.as_os_str() == "Volumes" && !std::path::Path::new("/Volumes").join(name).exists());
    if drive_gone { crate::tr("Laufwerk nicht verbunden").to_string() } else { crate::tr("Ordner nicht gefunden").to_string() }
}

/// Result dialog of a check of the library (or a rebuild, an added folder): new, missing, conflicts; the counts
/// below, the noteworthy sidecars as details.
/// Result of "Ordner hinzufügen": one line on what came in (with subfolders), counted for the chosen folder only.
fn folder_outcome(v: &serde_json::Value) -> Dialog {
    let a = &v["sync"];
    let d = &v["added"];
    let u = |x: &serde_json::Value| x.as_u64().unwrap_or(0) as usize;
    let (new, existing, subs, new_subs) = (u(&d["new"]), u(&d["existing"]), u(&d["subfolders"]), u(&d["new_subfolders"]));
    let conflicts = a["conflicts"].as_array().map_or(0, |x| x.len());
    let offline = a["offline"].as_array().is_some_and(|l| !l.is_empty());
    let verdict = if conflicts > 0 || offline { crate::dialog::Verdict::Yellow } else { crate::dialog::Verdict::Green };
    let summary = match (new, new_subs) {
        (0, _) => crate::trf!("Nichts Neues – {e} Fotos schon in der Bibliothek", e = thousands(existing)),
        (_, 0) => crate::trf!("{n} neu, {e} schon vorhanden", n = thousands(new), e = thousands(existing)),
        (_, 1) => crate::trf!("{n} neu aus 1 Unterordner, {e} schon vorhanden", n = thousands(new), e = thousands(existing)),
        _ => crate::trf!("{n} neu aus {k} Unterordnern, {e} schon vorhanden", n = thousands(new), k = new_subs, e = thousands(existing)),
    };
    let mut rows = vec![crate::trf!("Unterordner mit Fotos: {n}", n = subs)];
    let twins = d["twins_new"].as_array().map_or(0, |a| a.len());
    if twins > 0 {
        rows.push(crate::trf!("{a} schon an anderer Stelle in der Bibliothek", a = crate::dialog::count(twins, crate::tr("Foto ist"), crate::tr("Fotos sind"))));
    }
    if offline {
        rows.push(crate::tr("Laufwerk nicht verbunden").to_string());
    }
    let details: Vec<String> = a["conflicts"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    Dialog::Outcome { title: crate::tr("Ordner hinzugefügt").to_string(), verdict, summary, rows, details }
}

fn sync_outcome(title: &str, v: &serde_json::Value) -> Dialog {
    let a = &v["sync"];
    let n = |x: &serde_json::Value| thousands(x.as_u64().unwrap_or(0) as usize);
    let conflicts = a["conflicts"].as_array().map_or(0, |x| x.len());
    let missing = a["missing"].as_u64().unwrap_or(0);
    // a rebuild: what it took over from the previous library, and what it could not
    let carried = &v["carried"];
    let carry_trouble = carried["errors"].as_array().is_some_and(|e| !e.is_empty()) || carried["leftBehind"].as_u64().unwrap_or(0) > 0;
    let verdict = if conflicts > 0 || missing > 0 || carry_trouble { crate::dialog::Verdict::Yellow } else { crate::dialog::Verdict::Green };
    let summary = crate::trf!("{new} neu, {missing} fehlen, {conflicts} Konflikte", new = n(&a["newly_added"]), missing = missing, conflicts = conflicts);
    let mut rows = vec![
        crate::trf!("Vorhanden: {n}", n = n(&a["existing"])),
        crate::trf!("Begleitdateien: {a} neu geschrieben · {b} aus Datei übernommen · {c} in Datei geschrieben", a = n(&a["sidecar_new"]), b = n(&a["from_sidecar"]), c = n(&a["in_sidecar"])),
    ];
    if !carried.is_null() {
        rows.push(crate::trf!("Bearbeitungen übernommen: {a} Fotos, {b} Entwicklungen, {c} Stichwörter", a = n(&carried["ratings"]), b = n(&carried["develop"]), c = n(&carried["keywords"])));
        if carry_trouble {
            rows.push(crate::trf!("Nicht übernommen: {a} Fotos, {b} Fehler – die bisherige Bibliothek bleibt als Datei und Sicherung erhalten", a = n(&carried["leftBehind"]), b = carried["errors"].as_array().map_or(0, |e| e.len())));
        }
    }
    if let Some(off) = a["offline"].as_array().filter(|l| !l.is_empty()) {
        rows.push(crate::trf!("Nicht verbunden: {n}", n = off.iter().filter_map(|o| o["path"].as_str()).collect::<Vec<_>>().join(", ")));
    }
    let mut details: Vec<String> = a["conflicts"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    details.extend(a["sidecar_list"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_string)).take(50).collect::<Vec<_>>()).unwrap_or_default());
    Dialog::Outcome { title: title.to_string(), verdict, summary, rows, details }
}

/// Small capital label before a filter (not clickable).
/// Raw tokens of the search field (keep quoted text together).
fn raw_tokens(t: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut q = false;
    for c in t.chars() {
        if c == '"' {
            q = !q;
            cur.push(c);
        } else if c.is_whitespace() && !q {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Label and color of a chip: field (blue), NOT (red), word (grey).
fn chip_text(t: &str) -> (String, Color32) {
    let (not, r) = match t.strip_prefix('-') {
        Some(r) if !r.is_empty() => (true, r),
        _ => (false, t),
    };
    let r = r.trim_matches('"');
    let field = r.split_once(':').filter(|(k, _)| library::search_fields::field_id(k).is_some());
    let text = match field {
        Some((k, v)) => format!("{}{} {}", if not { crate::tr("nicht ") } else { "" }, k, v.trim_matches('"').replace("<=", "≤ ").replace(">=", "≥ ")),
        None => format!("{}{r}", if not { crate::tr("nicht ") } else { "" }),
    };
    let color = if not {
        Color32::from_rgb(0x7a, 0x34, 0x34)
    } else if field.is_some() {
        Color32::from_rgb(0x2e, 0x4c, 0x74)
    } else {
        crate::lr::gray(0x44)
    };
    (text, color)
}

/// Text with highlighted search hits (wrapping).
fn highlighted(ui: &mut egui::Ui, text: &str, words: &[String]) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    let mut pos = 0;
    let normal = egui::TextFormat { font_id: font.clone(), color: lr::TEXT(), ..Default::default() };
    let mark = egui::TextFormat { font_id: font, color: Color32::BLACK, background: Color32::from_rgb(0xe0, 0xc2, 0x4a), ..Default::default() };
    for (a, e) in search::highlight(text, words) {
        job.append(&text[pos..a], 0.0, normal.clone());
        job.append(&text[a..e], 0.0, mark.clone());
        pos = e;
    }
    job.append(&text[pos..], 0.0, normal);
    ui.label(job);
}

/// Height of a row of the left panel (design).
pub(super) const LIST_ROW_H: f32 = 28.0;

/// What was clicked on a grid card's own buttons.
#[derive(Default)]
struct CellHit {
    /// the quick-collection circle
    quick: bool,
    /// a star (1–5)
    star: Option<u8>,
    /// the RAW+JPEG badge on the photo
    pair: bool,
    /// the badge of a merged photo (HDR, focus stack) or of one of its frames: what to open
    merged: Option<library_merge_marks::Open>,
    /// the card's colour under the photo (stack plates)
    ground: Color32,
}

/// Width of a star button at the bottom of a card.
const STAR_CELL: f32 = 14.0;

/// The parts of a grid card in cell `rect` (1.7, design): the card (3 pt in from the cell, so neighbours are 6 pt
/// apart), its header row, the photo area and the bottom row (stars, label). `info_h`: height of the info lines
/// below the photo (`cell_info`).
#[derive(Clone, Copy, Debug)]
pub(super) struct CardParts {
    pub card: egui::Rect,
    pub header: egui::Rect,
    pub image: egui::Rect,
    pub bottom: egui::Rect,
}

pub(super) fn card_parts(rect: egui::Rect, info_h: f32) -> CardParts {
    // whole points (whole pixels at 1× and 2×): the card, its fills, frame and the series ground close exactly
    let card = rect.shrink(3.0);
    let card = egui::Rect::from_min_max(card.min.round(), card.max.round());
    let header = egui::Rect::from_min_size(card.min + egui::vec2(6.0, 6.0), egui::vec2((card.width() - 12.0).max(0.0), 20.0));
    let bottom = egui::Rect::from_min_max(egui::pos2(card.left() + 6.0, card.bottom() - 7.0 - 20.0), egui::pos2(card.right() - 6.0, card.bottom() - 7.0));
    let image = egui::Rect::from_min_max(egui::pos2(card.left() + 6.0, header.bottom() + 5.0), egui::pos2(card.right() - 6.0, (bottom.top() - 6.0 - info_h).max(header.bottom() + 8.0)));
    let image = egui::Rect::from_min_max(image.min.round(), image.max.round());
    CardParts { card, header, image, bottom }
}

/// The photo inside the image area of a card: fitted and centred, on whole points. A collapsed stack (`stacked`)
/// gives up the plates' offset at the top and right ([`lr::stack_plate_offset`]), so the plates stay inside the
/// image area, apart from the header row and the neighbour; the tile keeps its size.
pub(super) fn photo_rect(area: egui::Rect, size: egui::Vec2, stacked: bool) -> egui::Rect {
    let area = if stacked {
        let d = 2.0 * lr::stack_plate_offset(area);
        egui::Rect::from_min_max(egui::pos2(area.left(), area.top() + d), egui::pos2(area.right() - d, area.bottom()))
    } else {
        area
    };
    let k = (area.width() / size.x).min(area.height() / size.y);
    let r = egui::Rect::from_center_size(area.center(), size * k);
    egui::Rect::from_min_max(r.min.round(), r.max.round())
}

/// Height of a grid cell `cell` wide: its photo area is 3:2 (landscape), so a typical 3:2 photo fills it without a
/// border; other shapes are fitted in on the cell's ground. `info_h`: the info lines below it.
pub(super) fn cell_height(cell: f32, info_h: f32) -> f32 {
    // card_parts: 34 pt above the photo (inset, padding, header, gap), 36 pt below it (gap, stars, padding, inset)
    ((cell - 18.0).max(0.0) * 2.0 / 3.0 + 70.0 + info_h).round()
}

/// How the grid cards look: `Plain` (default since 1.7.0-test.2): no surface of its own, the cell stays calm on the
/// grid's ground, hover and selection as a quiet fill, the active photo a little lighter with a fine frame (as before
/// 1.7); `Panel` (test switch `GRAINEO_CARD_STYLE=panel`, for comparison): each card a rounded surface.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CardStyle {
    Plain,
    Panel,
}

pub(super) fn card_style() -> CardStyle {
    static STYLE: std::sync::OnceLock<CardStyle> = std::sync::OnceLock::new();
    *STYLE.get_or_init(|| if engine::env::var("GRAINEO_CARD_STYLE").is_ok_and(|v| v == "panel") { CardStyle::Panel } else { CardStyle::Plain })
}

/// The look of one cell: its fill (none = the ground shows), the colour under the photo, the frame of the active
/// photo, the corner radius and whether the ground is the lighter one of a selection.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct CellLook {
    pub fill: Option<Color32>,
    pub ground: Color32,
    pub stroke: Option<Color32>,
    pub radius: f32,
    pub lifted: bool,
}

/// [`CellLook`] of a cell. `tone`: the cell belongs to an expanded series or HDR group – then it takes the group's
/// tone (lighter when active, selected or hovered), so the whole group reads as one surface without grey cards in
/// it (as before 1.7). `many`: more than one photo selected.
pub(super) fn cell_look(style: CardStyle, tone: Option<Color32>, active: bool, selected: bool, many: bool, hovered: bool) -> CellLook {
    let lifted = selected || (active && many);
    if let Some(t) = tone {
        let k = if active { 0.65 } else if selected { 0.45 } else if hovered { 0.2 } else { 0.0 };
        // dark themes lift the tone towards light; on the light ground of the Light theme it goes darker instead
        // (lighter there ran into a glaring near-white)
        let light = t.r() as u16 + t.g() as u16 + t.b() as u16 > 3 * 128;
        let f = if light { library_series::lighter(t, -0.3 * k) } else { library_series::lighter(t, k) };
        return CellLook { fill: (k > 0.0).then_some(f), ground: f, stroke: active.then(lr::TILE_ACTIVE_RING), radius: lr::RADIUS_TILE, lifted: false };
    }
    match style {
        CardStyle::Panel => {
            let f = if lifted { lr::ICON_BTN_ON() } else if hovered { lr::HOVER_FILL() } else { lr::PANEL() };
            CellLook { fill: Some(f), ground: f, stroke: active.then(lr::TILE_ACTIVE_RING), radius: lr::RADIUS_TILE, lifted }
        }
        CardStyle::Plain => {
            let f = if active { Some(lr::TILE_ACTIVE()) } else if selected { Some(lr::HOVER_FILL()) } else if hovered { Some(lr::PANEL()) } else { None };
            CellLook { fill: f, ground: f.unwrap_or_else(lr::IMAGE_BG), stroke: active.then(lr::TILE_ACTIVE_RING), radius: lr::RADIUS_TILE, lifted: active || selected }
        }
    }
}

/// A small badge on a photo (design): [`lr::PANEL_FLOAT`], 16 pt high, 10 pt text in [`lr::TEXT_STRONG`]; at the
/// bottom left (`left`) or bottom right of `photo`, 4 pt in.
pub(crate) fn paint_badge(p: &egui::Painter, photo: egui::Rect, text: &str, left: bool) -> egui::Rect {
    let g = p.layout_no_wrap(text.to_string(), egui::FontId::proportional(10.0), lr::TEXT_STRONG());
    let size = egui::vec2((g.size().x + 10.0).round(), 16.0);
    let min = if left { photo.left_bottom() + egui::vec2(4.0, -4.0 - size.y) } else { photo.right_bottom() - size - egui::vec2(4.0, 4.0) };
    let r = egui::Rect::from_min_size(min, size);
    p.rect_filled(r, 2.0, lr::PANEL_FLOAT());
    p.galley(r.center() - g.size() / 2.0, g, lr::TEXT_STRONG());
    r
}

/// Display text of the selected flags ("Markiert · Ohne Flagge").
fn flags_text(f: u8) -> String {
    let mut t = Vec::new();
    for (bit, name) in [(FLAG_PICKED, "Markiert"), (FLAG_NONE, "Ohne Flagge"), (FLAG_REJECTED, "Abgelehnt")] {
        if f & bit != 0 {
            t.push(crate::tr(name));
        }
    }
    t.join(" · ")
}

/// Display text of the selected labels ("Rot, Blau").
fn labels_text(bits: u8) -> String {
    crate::label_names_ui::list(bits)
}

fn header(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    let g = lr::caps(ui.painter(), text, egui::FontId::proportional(10.0), crate::lr::gray(0x8a));
    let (rect, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
    ui.painter().galley(rect.min, g, crate::lr::gray(0x8a));
}

/// 44275 → "44 275"
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// "2024-05-11T14:03:22" → "11.05.2024 14:03" (in the UI language's date format)
fn capture_date(a: &str) -> String {
    crate::cell_info::capture_text(a, crate::menu::i18n::language()).unwrap_or_else(|| a.to_string())
}


#[derive(Clone)]
struct GridState {
    source: Source,
    active: Option<i64>,
    selection: HashSet<i64>,
    y: f32,
    /// distance of the active photo's row from the top of the visible grid (points)
    anchor_dy: Option<f32>,
}

/// Test aid `GRAINEO_LIBRARY_TEST="menu=1"`: the context menu of the active photo stays drawn open.
static TEST_PHOTO_MENU: AtomicBool = AtomicBool::new(false);

/// Actions from the context menu of a photo (grid, filmstrip, single image).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Menu {
    Export,
    Print,
    /// slideshow of the selection (slideshow.rs)
    Slideshow,
    /// the same on another screen: its id (`crate::external_screen::Screen::id`) (slideshow_external.rs)
    SlideshowOn(u32),
    /// "HDR zusammenfügen …" (hdr_ui.rs)
    MergeHdr,
    /// "Fokus-Stapel zusammenfügen …"
    MergeFocus,
    /// "Fotos hinzufügen …" of a merged photo (merge_add.rs)
    PickFor,
    /// "Alle Reihen zusammenfügen …": every bracket of the selection (hdr_batch.rs)
    MergeHdrAll,
    /// merged photo: open its stack with the sources
    HdrSources,
    /// look into this merged photo (image), from itself or from one of its frames
    OpenMerged(i64),
    /// merged photo: take it out of the library, the sources stay
    HdrRemove,
    /// add to or remove from the quick collection
    Quick,
    VirtualCopy,
    Rename,
    Move,
    /// "Kopieren nach …"
    CopyTo,
    Finder,
    Similar,
    /// "Beste Fotos" of the selection (library_best.rs)
    Best,
    /// show the image's folder in the sources on the left
    ShowFolder,
    /// delete the selection (trash, with confirmation)
    Delete,
    /// correct the capture time of the selection
    Time,
    CopySettings,
    PasteSettings,
    /// "Metadaten kopieren …" / "einfügen" (metadata_copy_ui.rs)
    CopyMetadata,
    PasteMetadata,
    /// "Metadaten-Vorlagen …" (metadata_templates.rs)
    MetadataTemplates,
    /// "Auto anwenden ▸": automatic settings of the auto row on the selection, each photo measured on itself (bit i =
    /// `engine::auto::Auto::ALL[i]`)
    Auto(u8),
    UpdateProcess,
    /// open the fach ORDNEN (the photo menu's submenu "Ordnen")
    OrderPanel,
    /// remove from the library (database only, the files stay)
    RemoveFromLibrary,
    /// take out of the collection shown (the photo stays in the library)
    RemoveFromCollection,
    /// move the selection within the own sequence of the collection shown (grid_reorder.rs)
    Order(grid_reorder::Move),
    /// take the selection up (⌘X) / put the taken-up photos down in front of this photo (⌘V), see `grid_lift.rs`
    OrderLift,
    OrderDrop,
    /// a chapter begins in front of this photo (grid_chapter_ui.rs)
    OrderChapter,
    /// the photos go to the end of this chapter (the submenu "In Kapitel", grid_reorder.rs)
    OrderInto(i64),
    /// set the photos aside (`true`) / put them back (`false`)
    OrderAside(bool),
    /// compare the selection (photo_compare_ui.rs)
    Compare,
    /// compare with this photo held as the reference
    CompareWith,
    /// read the shooting data of the selection again from the files (metadata_reread_ui.rs)
    Reread,
    /// write the metadata of the selection into the JPEG files now (`embed_ui.rs`, only with the option on)
    WriteEmbedded,
    /// "Ordner ansehen": the import with the viewed photos of the selection checked (view_folder_library.rs)
    AddToLibrary,
    /// "Ordner ansehen": the photo's library folder, the photo active
    ShowInLibrary,
    /// stars, flag or label of the selection (the row at the top of the photo menu)
    Rate(crate::rating::Change),
    /// "Zu Sammlung hinzufügen ▸": into this collection / a new one
    ToCollection(i64),
    NewCollection,
    /// "Entwicklung ▸" on the selection (`photo_treat.rs`)
    Treat(crate::photo_treat::Treat),
    /// "Alle Looks …"
    AllLooks,
}

/// Saved keyword sets (`keyword-sets.json` in Application Support).
fn kw_sets_file() -> PathBuf {
    library::data_dir().join("keyword-sets.json")
}

fn load_kw_sets() -> Vec<(String, Vec<String>)> {
    let p = kw_sets_file();
    let v: serde_json::Value = match sysdirs::vfs::read_to_string(&p) {
        Ok(t) => serde_json::from_str(&t).unwrap_or_else(|_| {
            // keep the broken file instead of overwriting it with the next save
            let _ = library::files::set_aside_broken(&p);
            serde_json::json!({})
        }),
        Err(_) => serde_json::json!({}),
    };
    v["keywordSets"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| Some((x["name"].as_str()?.to_string(), x["keywords"].as_array()?.iter().filter_map(|k| k.as_str().map(str::to_string)).collect()))).collect())
        .unwrap_or_default()
}

fn save_kw_sets(s: &[(String, Vec<String>)]) {
    let v = serde_json::json!({"keywordSets": s.iter().map(|(n, k)| serde_json::json!({"name": n, "keywords": k})).collect::<Vec<_>>()});
    let p = kw_sets_file();
    if sysdirs::vfs::read_to_string(&p).is_ok_and(|t| serde_json::from_str::<serde_json::Value>(&t).is_err()) {
        let _ = library::files::set_aside_broken(&p);
    }
    let _ = library::files::write_atomic(&p, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes());
}

impl LibraryView {
    /// Exposure line from the library ("1/60 s · f/2.2 · ISO 1600 · 50 mm"): shown in the info overlay while the photo
    /// itself is still loading, so the box is there right away.
    pub(crate) fn exposure_line(&self, image: i64) -> Option<String> {
        let r = self.rows.iter().find(|r| r.image == image)?;
        let mut parts = Vec::new();
        if let Some(t) = r.time.filter(|t| *t > 0.0) {
            parts.push(if t >= 0.5 { format!("{} s", ((t * 10.0).round() / 10.0).to_string().de_comma()) } else { format!("1/{} s", (1.0 / t).round()) });
        }
        if let Some(a) = r.aperture.filter(|a| *a > 0.0) {
            parts.push(format!("f/{}", ((a * 10.0).round() / 10.0)).de_comma());
        }
        if let Some(iso) = r.iso.filter(|v| *v > 0) {
            parts.push(format!("ISO {iso}"));
        }
        if let Some(f) = r.focal.filter(|f| *f > 0.0) {
            parts.push(format!("{} mm", f.round()));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}


/// Is the root folder on a local drive? Asked once per folder in a helper thread (`statfs` on a network drive that does
/// not answer would stop every frame); until the answer is there the folder counts as not local, so it is not watched
/// yet. The answer only changes when the drive is mounted again, which a new run takes care of.
fn root_is_local(ctx: &egui::Context, p: &Path) -> bool {
    static LOCAL: Mutex<Option<HashMap<PathBuf, Option<bool>>>> = Mutex::new(None);
    let mut g = LOCAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    match m.get(p) {
        Some(Some(v)) => *v,
        Some(None) => false,
        None => {
            m.insert(p.to_path_buf(), None);
            let (path, ctx) = (p.to_path_buf(), ctx.clone());
            sysdirs::thread::background("root-local", move || {
                let v = library::watch::local(&path);
                LOCAL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path, Some(v));
                ctx.request_repaint();
            });
            false
        }
    }
}

/// The daily backup is due: the folder is looked at in a helper thread (it may be on a network drive), the answer of the
/// last look is used (every 15 s).
static BACKUP_DUE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn backup_due(db: &Db) -> bool {
    static LOOKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOOKING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let dir = library::backup::target(db);
        sysdirs::thread::background("backup-due", move || {
            BACKUP_DUE.store(library::backup::due_at(&dir), std::sync::atomic::Ordering::SeqCst);
            LOOKING.store(false, std::sync::atomic::Ordering::SeqCst);
        });
    }
    BACKUP_DUE.load(std::sync::atomic::Ordering::SeqCst)
}


impl LibraryView {
    /// keyword path "A|B|C".
    fn kw_path(&self, id: i64) -> String {
        let mut v = Vec::new();
        let mut cur = Some(id);
        for _ in 0..20 {
            let Some(c) = cur else { break };
            let Some(s) = self.keywords.iter().find(|s| s.id == c) else { break };
            v.push(s.name.clone());
            cur = s.parent;
        }
        v.reverse();
        v.join("|")
    }

    fn menu(&mut self, m: Menu, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(&i) = self.active.and_then(|a| self.index.get(&a)) else { return };
        let z = self.rows[i].clone();
        if crate::browser::desktop_only_entry(m) {
            actions.push(Action::Status(crate::tr(crate::browser::UNAVAILABLE).to_string()));
            return;
        }
        if m.needs_library() {
            let mut target = self.target();
            target.push(z.image);
            if let Some(t) = self.refuse_viewed(&target) {
                actions.push(Action::Status(t));
                return;
            }
        }
        match m {
            Menu::Export => actions.push(Action::Export),
            // one photo of a series (also its collapsed tile): the series as a whole, as N
            Menu::Compare => self.request_compare(self.button_series(), None),
            Menu::CompareWith => self.request_compare(None, Some(z.image)),
            Menu::Print => actions.push(Action::Print),
            Menu::Slideshow => crate::slideshow::request(),
            Menu::SlideshowOn(id) => crate::slideshow_external::request_on(id),
            Menu::MergeHdr => crate::hdr_ui::ask(Kind::Hdr, self.merge_candidates(Kind::Hdr, Some(z.image))),
            Menu::MergeFocus => crate::hdr_ui::ask(Kind::Focus, self.merge_candidates(Kind::Focus, Some(z.image))),
            Menu::PickFor => actions.push(Action::PickFor(z.image)),
            Menu::HdrSources => self.show_sources(z.image, actions),
            Menu::OpenMerged(image) => actions.push(Action::OpenMerged { image, frame: (image != z.image).then(|| self.frame_file(image, &z)) }),
            Menu::HdrRemove => self.remove_merge(z.file, actions),
            Menu::MergeHdrAll => {
                // (what is selected is what the area is entered with)
                crate::hdr_ui::open_area_next();
            }
            Menu::Delete => actions.push(Action::Delete),
            Menu::Time => {
                let (files, photos) = capture_time_files(&self.target(), |b| self.index.get(&b).map(|&j| &self.rows[j]), self.stack);
                let input = z.capture.as_deref().map(time_display).unwrap_or_default();
                self.dialog = Some(Dialog::Time { files, photos, reference: z.capture.clone(), kind: 0, input, hours: 0 });
            }
            Menu::Reread => self.reread_metadata(ctx, actions),
            Menu::WriteEmbedded => crate::embed_ui::queue_images(self.target()),
            Menu::VirtualCopy => actions.push(Action::VirtualCopy(z.image)),
            Menu::Rename if self.target().len() > 1 => {
                let images = self.target();
                self.batch_rename_open(&images);
            }
            Menu::Rename => {
                let stem = Path::new(&z.name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                self.dialog = Some(Dialog::Rename { file: z.file, name: stem });
            }
            Menu::Move => {
                if !self.series_ask_scope(library_series::ScopeKind::Move) {
                    self.menu_move(ctx);
                }
            }
            Menu::CopyTo => {
                if !self.photo_copy.busy() && !self.series_ask_scope(library_series::ScopeKind::Copy) {
                    self.menu_copy(ctx);
                }
            }
            Menu::Finder => {
                crate::system::show(self.path_of(&z));
            }
            Menu::ShowFolder | Menu::ShowInLibrary => self.show_folder(z.image),
            Menu::AddToLibrary => {
                if let Some(t) = self.add_target_to_library(ctx) {
                    actions.push(Action::Status(t));
                }
            }
            Menu::Quick => {
                let target = self.target();
                if let Some(t) = self.quick_toggle(&target) {
                    actions.push(Action::Status(t));
                }
            }
            Menu::Similar => {
                self.show_similar(ctx);
            }
            Menu::Best => self.best_request(None),
            Menu::CopySettings => actions.push(Action::CopySettings(z.image)),
            Menu::PasteSettings => actions.push(Action::PasteSettings),
            Menu::CopyMetadata => {
                if let Some(t) = self.copy_metadata(z.image, self.target()) {
                    actions.push(Action::Status(t));
                }
            }
            Menu::PasteMetadata => {
                // (asks only with something copied, as the paste itself)
                if self.meta_copy.has_clip() && self.series_ask_scope(library_series::ScopeKind::PasteMetadata) {
                } else if let Some(t) = self.paste_metadata(self.target()) {
                    actions.push(Action::Status(t));
                }
            }
            Menu::MetadataTemplates => self.open_metadata_templates(Some(z.image), self.target()),
            Menu::Auto(m) => actions.push(Action::Auto(m)),
            Menu::UpdateProcess => actions.push(Action::UpdateProcess),
            Menu::RemoveFromLibrary => {
                let scope = self.pair_scope(&self.target(), PairAction::Remove);
                self.ask_remove_photos(scope);
            }
            Menu::RemoveFromCollection => {
                let target = self.target();
                self.remove_from_collection(target);
            }
            Menu::Rate(c) => self.rate_change(c, actions),
            Menu::ToCollection(id) => {
                let photos = self.in_view_order(self.target());
                self.drop_on_collection(id, photos);
            }
            Menu::NewCollection => {
                // the photo clicked is meant, also after a click beside the photos
                self.nothing_selected = false;
                self.ask_new_collection(library::manage::COLLECTION, None);
            }
            Menu::Treat(t) => actions.push(Action::Treat(t)),
            Menu::AllLooks => actions.push(Action::AllLooks),
            Menu::Order(m) => self.reorder_step(m),
            Menu::OrderPanel => actions.push(Action::OpenOrder),
            Menu::OrderLift => self.lift_selection(),
            Menu::OrderDrop => self.drop_before(z.image),
            Menu::OrderChapter => self.begin_chapter_before(z.image, false),
            Menu::OrderInto(chapter) => self.send_to_chapter(z.image, chapter),
            Menu::OrderAside(aside) => {
                let tiles = self.menu_tiles(z.image);
                self.set_aside_tiles(&tiles, aside);
            }
        }
    }

    /// The files "Verschieben nach …" and "Kopieren nach …" work on, and how many merged photos are left out: those
    /// have no file (they stay where they are and are named). A RAW+JPEG pair goes as a whole (`pair_scope`).
    fn files_of_target(&self) -> (Vec<i64>, usize) {
        let rows: Vec<(i64, bool)> = self.pair_scope(&self.target(), PairAction::Move).images.iter().filter_map(|b| self.index.get(b).map(|&i| (self.rows[i].file, self.rows[i].status as i64 == library::merge::STATUS_VIRTUAL))).collect();
        let (mut files, merged) = move_selection(&rows);
        files.sort();
        files.dedup();
        (files, merged)
    }

    /// "Verschieben nach …": choose the target folder (the move follows when the dialog answers).
    fn menu_move(&mut self, ctx: &egui::Context) {
        self.ask_photo_target(ctx, "bib-verschieben");
    }

    /// The folder dialog of both, starting in the folder of the active photo.
    fn ask_photo_target(&mut self, ctx: &egui::Context, dialog: &'static str) {
        let Some(&i) = self.active.and_then(|a| self.index.get(&a)) else { return };
        let z = self.rows[i].clone();
        let start = self.path_of(&z).parent().map(|p| p.to_path_buf());
        crate::file_dialog::target_folder(ctx, dialog, move |d| match start {
            Some(s) => d.set_directory(s),
            None => d,
        });
    }

    /// Plan and run an operation (move/rename); errors as a window.
    fn operation(&mut self, plan: impl FnOnce(&Db) -> Result<library::relocate::Operation, String> + Send + 'static) {
        self.last_was_rating = false;
        self.ops += 1;
        // moving files (to the NAS: copy and verify) takes time: in the background, the UI stays usable
        // the list is re-read in the same job: correct the moment the move is done
        let ticket = self.load_ticket();
        self.in_background(
            move |db| plan(db).and_then(|mut v| library::relocate::execute_step(db, &mut v, &crate::move_folder_ui::dispose).map(|_| (v, ticket.load(db).ok()))),
            |b, actions, r| match r {
                Ok((v, loaded)) => {
                    actions.push(Action::ActivityDone { text: v.title.clone().into(), target: None });
                    b.moves.push((crate::undo_order::tick(), v.id.clone()));
                    b.adopt_or_reload(loaded);
                }
                Err(e) => b.dialog = Some(Dialog::Error(e)),
            },
        );
    }

    /// Undo the last move/rename operation.
    /// Revert the last move/rename (menu "Undo" in the grid).
    pub fn undo_external(&mut self) -> Vec<Action> {
        let mut a = Vec::new();
        self.undo(&mut a);
        a
    }

    fn undo(&mut self, _actions: &mut Vec<Action>) {
        // the newer of the newest management step (remove, rename collections, drop onto a collection …) and the
        // newest move of this session
        let manage_at = self.manage.undo_at.last().copied();
        if manage_at.is_some() && manage_at > self.moves.last().map(|m| m.0) {
            self.manage_undo();
            return;
        }
        let Some((_, id)) = self.moves.pop() else {
            self.manage_message = Some(crate::tr("Nichts rückgängig zu machen").into());
            return;
        };
        // in the background; the message comes with the result, after a move still running (jobs run in order)
        let ticket = self.load_ticket();
        self.in_background(
            move |db| {
                let Some(mut v) = library::relocate::journals().into_iter().find(|v| v.id == id && v.status == "done") else { return Ok(None) };
                library::relocate::undo(db, &mut v, &crate::move_folder_ui::dispose).map(|_| Some((if v.kind == library::photo_copy::KIND { Vec::new() } else { library::batch_rename::moved_paths(&v) }, v.title, ticket.load(db).ok())))
            },
            |b, actions, r| match r {
                Ok(Some((moved, title, loaded))) => {
                    if !moved.is_empty() {
                        actions.push(Action::PathsChanged(moved));
                    }
                    actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = title)));
                    b.adopt_or_reload(loaded);
                }
                Ok(None) => actions.push(Action::Status(crate::tr("Nichts rückgängig zu machen").into())),
                Err(e) => b.dialog = Some(Dialog::Error(e)),
            },
        );
    }

    /// Search for duplicates (in the background, image vectors are loaded once for it) and show them.
    fn show_duplicates(&mut self) {
        self.enter_special_source();
        self.source = Source::Duplicates;
        self.source_ids = None;
        self.loupe = false;
        self.refilter = true;
        if self.dup.lock().unwrap_or_else(|e| e.into_inner()).is_some() || self.dup_running {
            self.build_dup_order();
            return;
        }
        self.dup_running = true;
        let target = self.dup.clone();
        sysdirs::thread::spawn(move || {
            let _job = library::conn::as_job();
            let r = Db::standard().ok().and_then(|db| {
                let v = Vectors::load(&db).ok();
                library::duplicates::find(&db, v.as_ref()).ok()
            });
            *target.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.unwrap_or_default());
        });
    }

    fn build_dup_order(&mut self) {
        self.dup_order.clear();
        if let Some(g) = self.dup.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            for (gi, gr) in g.iter().enumerate() {
                for (j, d) in gr.files.iter().enumerate() {
                    self.dup_order.entry(*d).or_insert((gi, j));
                }
            }
        }
        self.refilter = true;
    }

    fn dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        use crate::dialog;
        // time correction done: re-read and show the result
        let finished = self.time_result.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(e) = finished {
            self.reload();
            self.dialog = Some(match e {
                Ok(b) => {
                    let mut rows = Vec::new();
                    if b.apple > 0 {
                        rows.push(crate::trf!("{a} aus Apple Fotos unverändert", a = dialog::count(b.apple, crate::tr("Foto"), crate::tr("Fotos"))));
                    }
                    if b.without_time > 0 {
                        rows.push(crate::trf!("{a} ohne Aufnahmezeit", a = dialog::count(b.without_time, crate::tr("Foto"), crate::tr("Fotos"))));
                    }
                    let verdict = if b.error.is_empty() { dialog::Verdict::Green } else { dialog::Verdict::Yellow };
                    Dialog::Outcome { title: crate::tr("Aufnahmezeit korrigiert").into(), verdict, summary: crate::trf!("{a} geändert", a = dialog::count(b.changed, crate::tr("Foto"), crate::tr("Fotos"))), rows, details: b.error }
                }
                Err(e) => Dialog::Error(e),
            });
        }
        self.reread_poll(ctx, actions);
        let Some(d) = self.dialog.take() else { return };
        if matches!(d, Dialog::Reread { .. }) {
            self.dialog = self.reread_dialog(ctx, d);
            return;
        }
        let mut d = d;
        let old_name = match &d {
            Dialog::Rename { file, .. } => self.rows.iter().find(|z| z.file == *file).map(|z| z.name.clone()).unwrap_or_default(),
            Dialog::RenameFolder { folder, .. } => self.folder.iter().find(|o| o.id == *folder).map(|o| o.path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()).unwrap_or_default(),
            Dialog::Error(_) | Dialog::Outcome { .. } | Dialog::Time { .. } | Dialog::Reread { .. } => String::new(),
        };
        let title = match &d {
            Dialog::Rename { .. } => crate::trf!("„{old_name}“ umbenennen", old_name = old_name),
            Dialog::RenameFolder { .. } => crate::trf!("Ordner „{old_name}“ umbenennen", old_name = old_name),
            Dialog::Error(_) => crate::tr("Vorgang nicht ausgeführt").to_string(),
            Dialog::Outcome { title, .. } => title.clone(),
            Dialog::Time { photos, .. } => crate::trf!("Aufnahmezeit korrigieren · {a}", a = dialog::count(*photos, crate::tr("Foto"), crate::tr("Fotos"))),
            Dialog::Reread { .. } => String::new(),
        };
        let buttons = match &d {
            Dialog::Rename { name, .. } | Dialog::RenameFolder { name, .. } => dialog::Buttons::confirm(crate::tr("Umbenennen"), !name.trim().is_empty()),
            Dialog::Error(_) | Dialog::Outcome { .. } | Dialog::Reread { .. } => dialog::Buttons::close(),
            Dialog::Time { reference, kind, input, hours, .. } => {
                let enabled = match kind {
                    0 => time_offset(reference.as_deref(), input).is_some_and(|d| d != 0),
                    1 => *hours != 0,
                    _ => true,
                };
                dialog::Buttons::confirm(if *kind == 2 { crate::tr("Wiederherstellen") } else { crate::tr("Korrigieren") }, enabled)
            }
        };
        // the result of "+" with photos already elsewhere in the library: "Zeigen" beside "Schließen"
        let twins = matches!(d, Dialog::Outcome { .. }) && !self.whole.twins.is_empty();
        let (answer, show_twins) = dialog::show_extra(
            ctx,
            "umbenennen",
            &title,
            dialog::WIDTH,
            |ui| match &mut d {
                Dialog::Rename { name, .. } => {
                    dialog::input(ui, crate::tr("Neuer Name (ohne Endung)"), name);
                    dialog::hint(ui, crate::tr("Begleitdateien (XMP, Einstellungen, Kamera-JPEG) bekommen denselben Namen."));
                }
                Dialog::RenameFolder { name, .. } => {
                    dialog::input(ui, crate::tr("Neuer Name"), name);
                    dialog::hint(ui, crate::tr("Der Ordner wird auf der Platte umbenannt; die Bibliothek folgt."));
                }
                Dialog::Error(t) => {
                    let mut rows = t.lines();
                    let first = rows.next().unwrap_or("").to_string();
                    let rest: Vec<String> = rows.map(str::to_string).filter(|l| !l.trim().is_empty()).collect();
                    dialog::outcome(ui, dialog::Verdict::Red, &first, &rest);
                }
                Dialog::Time { photos, reference, kind, input, hours, .. } => {
                    lr::segmented(ui, kind, &[(0u8, crate::tr("Auf Datum und Uhrzeit")), (1u8, crate::tr("Um Stunden verschieben")), (2u8, crate::tr("Ursprüngliche Zeit"))]);
                    ui.add_space(6.0);
                    match *kind {
                        0 => {
                            let old = reference.as_deref().map(time_display).unwrap_or_else(|| crate::tr("ohne Aufnahmezeit").into());
                            dialog::hint(ui, &crate::trf!("Aktives Foto, jetzt: {old}", old = old));
                            dialog::input(ui, crate::tr("Richtige Aufnahmezeit (TT.MM.JJJJ hh:mm:ss)"), input);
                            match time_offset(reference.as_deref(), input) {
                                Some(d) => dialog::hint(ui, &crate::trf!("Abstand {d} – alle {n} um denselben Abstand", d = offset_text(d), n = dialog::number(*photos))),
                                None => dialog::hint(ui, crate::tr("Zeit nicht lesbar")),
                            }
                        }
                        1 => {
                            ui.horizontal(|ui| {
                                crate::lr::text_field(ui, egui::DragValue::new(hours).range(-48..=48).clamp_existing_to_range(false).suffix(" h"));
                            });
                        }
                        _ => dialog::hint(ui, crate::tr("Korrigierte Fotos bekommen wieder die Zeit der Kamera.")),
                    }
                    ui.add_space(4.0);
                    let place = if library::store::write_sidecars() {
                        crate::tr("Die Originale bleiben unverändert; die Zeit steht in der Bibliothek und in der Begleitdatei (auch für Lightroom). Fotos aus Apple Fotos bleiben unverändert.")
                    } else {
                        crate::tr("Die Originale bleiben unverändert; die Zeit steht in der Bibliothek. Fotos aus Apple Fotos bleiben unverändert.")
                    };
                    dialog::hint(ui, place);
                }
                Dialog::Reread { .. } => {}
                Dialog::Outcome { verdict, summary, rows, details, .. } => {
                    dialog::outcome(ui, *verdict, summary, details);
                    for z in rows.iter() {
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            ui.add(egui::Label::new(egui::RichText::new(z.as_str()).color(lr::TEXT_DIM())).wrap());
                        });
                    }
                }
            },
            buttons,
            twins.then(|| crate::tr("Zeigen")),
        );
        if show_twins {
            let images = std::mem::take(&mut self.whole.twins);
            self.show_twins(images);
            return;
        }
        if answer != dialog::Answer::Open && matches!(d, Dialog::Outcome { .. }) {
            self.whole.twins.clear();
        }
        let go = answer == dialog::Answer::Primary && !matches!(d, Dialog::Error(_) | Dialog::Outcome { .. });
        if go {
            if let Dialog::Time { files, reference, kind, input, hours, .. } = &d {
                let offset = match kind {
                    0 => time_offset(reference.as_deref(), input),
                    1 => Some(*hours as i64 * 3600),
                    _ => None,
                };
                let (files, kind) = (files.clone(), *kind);
                let outcome = self.time_result.clone();
                let c = ctx.clone();
                sysdirs::thread::spawn(move || {
                    let _user = library::conn::as_user();
                    let e = Db::standard().map_err(|e| e.to_string()).and_then(|db| {
                        let sidecar = library::reconcile::write_allowed(&db);
                        match (kind, offset) {
                            (2, _) => library::time_correction::restore(&db, &files, sidecar),
                            (_, Some(a)) => library::time_correction::relocate(&db, &files, a, sidecar),
                            _ => Err(crate::tr("Zeit nicht lesbar").into()),
                        }
                    });
                    *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                    c.request_repaint();
                });
                return;
            }
        }
        let open = answer == dialog::Answer::Open;
        if go {
            match d {
                Dialog::Rename { file, name } => {
                    let dir = self.db.as_ref().and_then(|db| db.file_path(file)).and_then(|p| p.parent().map(|x| x.to_path_buf()));
                    if let Some(dir) = dir {
                        self.operation(move |db| library::relocate::plan_files(db, &[file], &dir, Some(name.trim())));
                    }
                }
                Dialog::RenameFolder { folder, name } => {
                    self.operation(move |db| library::relocate::plan_folder(db, folder, name.trim()));
                }
                Dialog::Error(_) | Dialog::Outcome { .. } | Dialog::Time { .. } | Dialog::Reread { .. } => {}
            }
            return;
        }
        if open {
            self.dialog = Some(d);
        }
    }

    /// Background maintenance per frame: duplicate result, FSEvents (local), network drives, mounting,
    /// interrupted operations, daily backup.
    /// Start face detection in the background (once per program start, unless switched off) and refresh the number of
    /// names to review.
    fn people_maintenance(&mut self, ctx: &egui::Context) {
        let now = sysdirs::clock::Instant::now();
        if library::people::download_progress().is_some() || library::people::download_done_within(6) {
            ctx.request_repaint_after(std::time::Duration::from_millis(400));
        }
        // a model download just failed: the dialog comes back with the cause and "Laden" to try again
        if FACE_DOWNLOAD_FAILED.swap(false, Ordering::SeqCst) {
            self.face_model_notice = true;
            ctx.request_repaint();
        }
        if let Some((review, suggestions)) = self.people_counts.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.review_n = review;
            self.suggestion_n = suggestions;
        }
        // counted in a thread with its own connection: both scan the faces (100 000 and more), which took up to seconds
        // in the UI thread every 10 s – also while paging in Develop
        if self.db.is_some() && self.review_checked.is_none_or(|t| now.duration_since(t).as_secs() >= 10) && !self.people_counting.swap(true, Ordering::SeqCst) {
            self.review_checked = Some(now);
            let (out, running, c, work) = (self.people_counts.clone(), self.people_counting.clone(), ctx.clone(), self.people_work.clone());
            let spawned = sysdirs::thread::Builder::new().name("people-counts".into()).spawn(move || {
                library::preview::low_priority_thread();
                // one read-only connection for the whole session instead of opening the library every 10 s
                static COUNT_DB: Mutex<Option<Db>> = Mutex::new(None);
                let mut g = COUNT_DB.lock().unwrap_or_else(|e| e.into_inner());
                if g.as_ref().is_none_or(|d| d.path != library::db_path()) {
                    *g = Db::read_only(&library::db_path()).or_else(|_| Db::standard()).ok();
                }
                if let Some(db) = g.as_ref() {
                    let counts = (library::people::check_count(&db.conn), library::people::suggestion_count(&db.conn));
                    // open work: count of photos without search (the exact list only when the cheap count changed)
                    static KNOWN: Mutex<Option<(usize, usize)>> = Mutex::new(None);
                    *work.lock().unwrap_or_else(|e| e.into_inner()) = library::people_state::measure(db, &mut KNOWN.lock().unwrap_or_else(|e| e.into_inner()));
                    *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(counts);
                    c.request_repaint();
                }
                running.store(false, Ordering::SeqCst);
            });
            if spawned.is_err() {
                self.people_counting.store(false, Ordering::SeqCst);
            }
        }
        let forced = engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_FACE_RUN").is_some();
        let env_ok = forced || (engine::env::var_os("GRAINEO_LIBRARY_NO_SYNC").is_none() && engine::env::var_os("GRAINEO_FACE_OFF").is_none());
        let allowed = env_ok && (forced || library::people::automatic_enabled());
        self.people_follow = allowed;
        // faces wait for the sync, not for its post-processing (fix e, 1.9.0): that only reads headers and texts
        if self.db.is_none() || self.work.lock().unwrap_or_else(|e| e.into_inner()).syncing() {
            return;
        }
        if !allowed {
            // automatic face search switched off: the one-time steps after an update (box repair, Lightroom
            // revision) still come once, quietly, a while after the start
            if env_ok && !self.people_started {
                let not_before = *self.people_not_before.get_or_insert(now + std::time::Duration::from_secs(25));
                if now >= not_before {
                    self.people_started = true;
                    self.spawn_people_once(ctx);
                } else {
                    ctx.request_repaint_after(not_before - now);
                }
            }
            return;
        }
        if self.people_started {
            self.people_follow_up(ctx, now);
            return;
        }
        let not_before = *self.people_not_before.get_or_insert(now + std::time::Duration::from_secs(if forced { 3 } else { 25 }));
        if now < not_before {
            return;
        }
        if !self.faces_turn(ctx) {
            return;
        }
        self.people_started = true;
        self.spawn_people_work(ctx, true);
    }

    /// The automatic face search waits for its turn in the upkeep's priority list (after previews, shooting data
    /// and index, then taking turns with offline copies, vectors and series; not while an import copies). The
    /// status says what it waits for.
    fn faces_turn(&mut self, ctx: &egui::Context) -> bool {
        // no model and no consent: the search cannot start, so it asks for no turn (the others would wait for it)
        if !library::people::model_present() && !library::people::download_allowed() {
            library::upkeep::set_available(Chore::Faces, false);
            return true;
        }
        match library::upkeep::may_run(Chore::Faces) {
            Ok(()) => true,
            Err(w) => {
                *self.people_status.lock().unwrap_or_else(|e| e.into_inner()) = crate::trf!("Gesichter: wartet auf {w}", w = crate::upkeep::wait_text(w));
                ctx.request_repaint_after(std::time::Duration::from_secs(5));
                false
            }
        }
    }

    /// After the first run: run again when there is open work – new photos without face search (from an import or the
    /// Apple Photos sync), or suggestions that are out of date after confirmations. A waiting time first, so that a series
    /// of confirmations does not start a computation each time.
    fn people_follow_up(&mut self, ctx: &egui::Context, now: sysdirs::clock::Instant) {
        // while someone answers in the people view, the suggestions stay as they are (they would change under their hands)
        if crate::people_ui::active_within(120) {
            ctx.request_repaint_after(std::time::Duration::from_secs(10));
            return;
        }
        let work = *self.people_work.lock().unwrap_or_else(|e| e.into_inner());
        if self.people_active.load(Ordering::SeqCst) || work.none() {
            if work.none() {
                self.people_waiting_since = None;
            }
            return;
        }
        let since = *self.people_waiting_since.get_or_insert(now);
        let after_run = self.people_ended.lock().unwrap_or_else(|e| e.into_inner()).is_none_or(|t| now.duration_since(t).as_secs() >= 60);
        let wait = if work.photos > 0 { 30 } else { 15 };
        ctx.request_repaint_after(std::time::Duration::from_secs(5));
        if now.duration_since(since).as_secs() >= wait && after_run && (work.photos == 0 || self.faces_turn(ctx)) {
            self.people_waiting_since = None;
            self.spawn_people_work(ctx, work.photos > 0);
        }
    }

    /// Background thread for the one-time steps after an update only (automatic face search switched off).
    fn spawn_people_once(&mut self, ctx: &egui::Context) {
        let (status, cancel, c) = (self.people_status.clone(), self.people_cancel.clone(), ctx.clone());
        let (active, ended) = (self.people_active.clone(), self.people_ended.clone());
        active.store(true, Ordering::SeqCst);
        let _ = sysdirs::thread::Builder::new().name("people-once".into()).spawn(move || {
            pools::platform::background_priority();
            let _piece = library::upkeep::wait_for(Chore::Care, &|| cancel.load(Ordering::Relaxed));
            let report = |t: String| {
                *status.lock().unwrap_or_else(|e| e.into_inner()) = t;
                c.request_repaint();
            };
            if let Ok(db) = library::db::Db::standard() {
                if library::people::once_pending(&db) {
                    for n in library::people::once_after_update(&db, &cancel, &report) {
                        engine::log(&n);
                    }
                }
            }
            active.store(false, Ordering::SeqCst);
            *ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(sysdirs::clock::Instant::now());
            report(String::new());
        });
    }

    /// Background thread: `search` = face search of the open photos (then suggestions), otherwise only the suggestions.
    fn spawn_people_work(&mut self, ctx: &egui::Context, search: bool) {
        // catalogue work (vectors, people): none without the catalogue (browser)
        if !library::db::CATALOG {
            return;
        }
        // The search needs the face model: if it is not there yet, ask before the first download.
        if search && !library::people::model_present() && !library::people::download_allowed() {
            // only when there are photos to search (an empty library needs no model); later the follow-up asks
            if !self.face_model_later && self.people_work.lock().unwrap_or_else(|e| e.into_inner()).photos > 0 {
                self.face_model_notice = true;
                ctx.request_repaint();
            }
            return;
        }
        let (status, cancel, c) = (self.people_status.clone(), self.people_cancel.clone(), ctx.clone());
        let (active, ended) = (self.people_active.clone(), self.people_ended.clone());
        active.store(true, Ordering::SeqCst);
        report_start(&status, &c, search);
        sysdirs::thread::spawn(move || {
            let _piece = library::upkeep::wait_for(Chore::Faces, &|| cancel.load(Ordering::Relaxed));
            let report = |t: String| {
                *status.lock().unwrap_or_else(|e| e.into_inner()) = t;
                c.request_repaint();
            };
            if let Ok(db) = library::db::Db::standard() {
                if search {
                    // the one-time steps after an update first, logged at once (the search after them can take long)
                    for n in library::people::once_after_update(&db, &cancel, &report) {
                        engine::log(&n);
                    }
                    match library::people::run(&db, &cancel, &report) {
                        Ok(b) => {
                            for n in &b.notes {
                                engine::log(n);
                            }
                            engine::log(&format!("faces: {} photos scanned, {} faces, {} errors", b.images, b.faces, b.error));
                        }
                        Err(e) => {
                            engine::log(&format!("Gesichter: {e}"));
                            library::upkeep::done(Chore::Faces);
                            active.store(false, Ordering::SeqCst);
                            *ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(sysdirs::clock::Instant::now());
                            // a failed model download gets its cause in plain words (the technical line is in the log above)
                            match library::people::last_download_failure() {
                                Some(f) if !library::people::model_present() => {
                                    // the permission is used up: the next search asks again, the dialog shows the cause
                                    library::people::revoke_download();
                                    FACE_DOWNLOAD_FAILED.store(true, Ordering::SeqCst);
                                    report(Self::face_download_failure_text(&f));
                                }
                                _ => report(crate::trf!("Gesichter: {e}", e = e)),
                            }
                            return;
                        }
                    }
                } else {
                    pools::platform::background_priority();
                    let r = library::people::assign(&db.conn, &library::people::Thresholds::default());
                    engine::log(&format!("people: suggestions recomputed: {r:?}"));
                }
            }
            library::upkeep::done(Chore::Faces);
            active.store(false, Ordering::SeqCst);
            *ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(sysdirs::clock::Instant::now());
            report(String::new());
        });
    }

    fn maintenance(&mut self, ctx: &egui::Context) {
        self.people_maintenance(ctx);
        // waiting sidecar writes (cheap count, read only)
        if self.pending_checked.is_none_or(|t| t.elapsed().as_secs() >= 3) {
            self.pending_checked = Some(sysdirs::clock::Instant::now());
            self.pending_sidecars = self.db.as_ref().map_or(0, |db| library::store::sidecars_waiting(&db.conn));
        }
        self.update_not_in_catalog(ctx);
        if self.dup_running && self.dup.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            self.dup_running = false;
            self.build_dup_order();
        }
        if engine::env::var_os("GRAINEO_LIBRARY_NO_SYNC").is_some() {
            return;
        }
        let now = sysdirs::clock::Instant::now();
        // watchers for all local, reachable root folders
        let local_roots: Vec<PathBuf> = self.roots.iter().filter(|s| s.origin != library::apple_photos::ORIGIN).map(|s| PathBuf::from(&s.path)).filter(|p| crate::path_check::folder_exists(p) && root_is_local(ctx, p)).collect();
        if local_roots != self.watched {
            self.watcher = library::watch::Watcher::start_scan(&local_roots, 1.0);
            self.watched = local_roots;
        }
        if let Some(b) = &self.watcher {
            let ev = b.fetch();
            self.overwritten.report(&ev, now);
            for p in ev.paths.iter().filter(|p| library::watch::relevant(p)) {
                self.changed_since.get_or_insert(now);
                // only the root folder with the change is synced (not every root, e.g. on the network drive)
                let s = library::nfc(&p.to_string_lossy());
                let root = self.watched.iter().filter(|r| s.starts_with(&*r.to_string_lossy())).max_by_key(|r| r.as_os_str().len()).cloned();
                self.changed_roots.insert(root);
            }
        }
        self.overwritten.step(now);
        // batched: sync 2 s after the first change
        // at most every minute: ongoing mass changes (e.g. archiving) shouldn't keep the database busy all the time
        let idle = self.last_auto_sync.is_none_or(|t| now.duration_since(t).as_secs() >= 60);
        // a root folder an import is copying into syncs once after the import (fix g, 1.9.0): every copy is a change,
        // and the import enters its copies itself
        let importing = self.changed_roots.iter().any(|r| r.as_ref().map_or(library::import_service::active(), |r| library::import_service::writes_into(&r.to_string_lossy())));
        if self.changed_since.is_some_and(|t| now.duration_since(t).as_secs_f64() > 2.0) && idle && !importing && !self.work.lock().unwrap_or_else(|e| e.into_inner()).running && !library::move_folder::busy() {
            self.changed_since = None;
            self.last_auto_sync = Some(now);
            let roots = std::mem::take(&mut self.changed_roots);
            let one = if roots.len() == 1 { roots.into_iter().next().flatten() } else { None };
            self.start_job(ctx, "sync", one);
        }
        // once a day a full sync (every file's size and time), only while the user is away: finds the files overwritten
        // in place that the system did not report (`library::overwritten`)
        if self.full_checked.is_none_or(|t| now.duration_since(t).as_secs() >= 60) && pools::foreground::idle() && !self.work.lock().unwrap_or_else(|e| e.into_inner()).running && !library::move_folder::busy() {
            self.full_checked = Some(now);
            if self.db.as_ref().is_some_and(library::reconcile::full_due) {
                self.start_job(ctx, "sync_full", None);
            }
        }
        if now.duration_since(self.last_round).as_secs() >= 15 {
            self.last_round = now;
            // volume (re)mounted → sync right away. Also a root the last sync found unreachable and that is there now
            // (the drive was mounted before this check first looked, e.g. while the start sync ran); for those the
            // volume must really be mounted – an empty mount point left on the system disk would sync every round
            let mut back: Vec<PathBuf> = Vec::new();
            for s in &self.roots {
                let p = Path::new(&s.path);
                let da = crate::path_check::folder_exists(p);
                let was = self.reachable.insert(s.id, da);
                if da && (was == Some(false) || (self.offline_roots.contains(&s.id) && crate::path_check::peek(p, crate::path_check::Kind::Volume) == Some(true))) {
                    self.offline_roots.remove(&s.id);
                    back.push(PathBuf::from(&s.path));
                }
            }
            // several roots on the same drive come back together: sync all of them (one root per round lost the others)
            let new_available = match back.len() {
                0 => None,
                1 => Some(back.pop()),
                _ => Some(None),
            };
            // network drives: check every 15 minutes, one root folder per round (all of them in turn)
            let net_due = now.duration_since(self.net_round).as_secs() >= 900;
            let net: Option<PathBuf> = if net_due {
                static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                let nets: Vec<PathBuf> = self.roots.iter().map(|s| PathBuf::from(&s.path)).filter(|p| crate::path_check::folder_exists(p) && !root_is_local(ctx, p)).collect();
                (!nets.is_empty()).then(|| nets[NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % nets.len()].clone())
            } else {
                None
            };
            if net_due {
                self.net_round = now;
            }
            if let Some(p) = new_available {
                // another job is running (e.g. the post-processing of the start sync): queue the root instead of
                // dropping it, the reachable state is already remembered and would not trigger again
                if self.work.lock().unwrap_or_else(|e| e.into_inner()).running {
                    self.changed_since.get_or_insert(now);
                    self.changed_roots.insert(p);
                } else {
                    self.start_job(ctx, "sync", p);
                }
            } else if let Some(p) = net {
                self.start_job(ctx, "sync", Some(p));
            }
            // daily backup (background, own connection)
            if self.db.as_ref().is_some_and(|db| backup_due(db)) && self.backup_status.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
                BACKUP_DUE.store(false, std::sync::atomic::Ordering::SeqCst);
                *self.backup_status.lock().unwrap_or_else(|e| e.into_inner()) = Some(crate::tr("läuft").into());
                let st = self.backup_status.clone();
                sysdirs::thread::spawn(move || {
                    let r = Db::standard().map_err(|e| e.to_string()).and_then(|db| {
                        let r = library::backup::create_backup(&db);
                        // after a successful backup only: rasters of bitmap masks that nothing names any more (own
                        // presets included; see `mask_raster::sweep` for what keeps a raster)
                        let stop = library::upkeep::stopping;
                        if let Some(_piece) = r.is_ok().then(|| library::upkeep::wait_for(Chore::Care, &stop)).flatten() {
                            match library::mask_raster::sweep(&db, library::now(), 500, &[library::data_dir().join("presets.json")]) {
                                Ok(0) => {}
                                Ok(n) => engine::log(&format!("mask rasters: {n} unused removed")),
                                Err(e) => engine::log(&format!("mask rasters: clean-up skipped: {e}")),
                            }
                        }
                        r
                    });
                    *st.lock().unwrap_or_else(|e| e.into_inner()) = Some(match r {
                        Ok((p, n)) => format!("{} ({:.0} MB)", p.display(), n as f64 / 1e6),
                        Err(e) => crate::trf!("Fehler: {e}", e = e),
                    });
                });
            } else if self.db.as_ref().is_some_and(library::backup::claim_second_catch_up) {
                // the second target (NAS) was not reachable at the daily backup: caught up once it is back
                sysdirs::thread::spawn(move || {
                    let r = Db::standard().map_err(|e| e.to_string()).and_then(|db| library::backup::catch_up_second(&db));
                    crate::log(&format!("second backup target, catching up: {r:?}"));
                });
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(2000));
    }

    /// After the rebuild: the new file takes the place of the old one at the next start (the old one is kept next to
    /// it). Swapping it while the app runs lost writes: the background writers (ratings, keywords, people) kept their
    /// connection to the renamed old file, and a failed rename left an empty new library.
    fn swap_rebuild(&mut self, v: &serde_json::Value) -> Action {
        let new = PathBuf::from(v["file"].as_str().unwrap_or(""));
        let db_path = self.db.as_ref().map(|d| d.path.clone()).unwrap_or_else(library::db_path);
        match library::backup::schedule_restore(&db_path, &new) {
            Ok(_) => {
                self.dialog = Some(sync_outcome(crate::tr("Bibliothek neu aufgebaut"), v));
                Action::Status(crate::tr("Bibliothek neu aufgebaut – gilt ab dem nächsten Start. Die alte bleibt erhalten.").into())
            }
            Err(e) => Action::Status(crate::trf!("Neuaufbau nicht verwendbar: {e}", e = e)),
        }
    }

    /// Camera JPEG of a stack (image ID), if stacked.
    pub fn sidecar_jpeg_of(&self, image: i64) -> Option<i64> {
        self.stack.then(|| self.index.get(&image).and_then(|&i| self.rows[i].sidecar_jpeg)).flatten()
    }

    /// After deleting: re-read the library (or take the list the job loaded right after deleting); "View folder"
    /// re-reads its folder.
    pub fn after_delete(&mut self, loaded: Option<Loaded>) {
        if matches!(self.source, Source::Browse(_)) && self.view_tree.is_some() {
            self.view_list();
            self.refilter = true;
        } else {
            self.adopt_or_reload(loaded);
        }
        self.apply_filter();
    }

    /// Test aid (`GRAINEO_DIALOG`): open a dialog of the library.
    pub fn test_dialog(&mut self, ctx: &egui::Context, name: &str) {
        match name {
            // managing the library (screenshots): first subfolder / first collection / the grid photos
            "remove-folder" => {
                if let Some(o) = self.folder.iter().find(|o| !o.path.is_empty()).cloned() {
                    let name = o.path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
                    self.ask_remove_folder(o.root, o.path, name);
                }
            }
            "remove-photos" => {
                let v: Vec<i64> = self.visible.iter().take(3).map(|&i| self.rows[i].image).collect();
                self.ask_remove_photos(self.pair_scope(&v, PairAction::Remove));
            }
            "new-collection" => {
                self.selection = self.visible.iter().take(2).map(|&i| self.rows[i].image).collect();
                self.active = self.selection.iter().next().copied();
                self.ask_new_collection(library::manage::COLLECTION, None);
            }
            "imports" => self.ask_imports(),
            // the question of "Metadaten neu einlesen" for the grid photos (help card screenshots)
            "metadata-reread" => {
                let (files, photos) = self.reread_files();
                self.dialog = Some(Dialog::Reread { files, photos, sidecars: 0, take: false, source: Default::default() });
            }
            // "rename:<new name>": the rename dialog of the first photo, filled in (⌘Z tests)
            n if n.starts_with("rename:") => {
                if let Some(z) = self.visible.first().map(|&i| self.rows[i].clone()) {
                    self.dialog = Some(Dialog::Rename { file: z.file, name: n["rename:".len()..].to_string() });
                }
            }
            "delete-collection" => {
                if let Some(c) = self.collections.iter().find(|c| c.kind == 1).cloned() {
                    self.ask_delete(library_manage::Target::Collection(c.id), c.name);
                }
            }
            "smart" => self.new_smart_rule(None, "kamera:merrill"),
            "lightroom" => self.lr_window = true,
            // the read-only check of the catalog of the (test) library, as after choosing it
            "lr-check" => {
                self.lr_window = true;
                if let Some(k) = self.db.as_ref().and_then(library::lightroom_catalog) {
                    self.lr_start_check(ctx, k);
                }
            }
            "rebuild" => self.rebuild_confirm = true,
            // start the import / the handover of the edits with the catalog of the (test) library
            "lr-import" | "lr-handover" => {
                self.lr_window = true;
                let k = self.db.as_ref().and_then(library::lightroom_catalog);
                self.start_job(ctx, if name == "lr-import" { "lightroom" } else { "lr_handover" }, k);
            }
            // screenshots of the progress (a tiny test catalog is done too fast): only the displayed state, no work
            "lr-running-import" | "lr-running-handover" => {
                self.lr_window = true;
                let mut a = self.work.lock().unwrap_or_else(|e| e.into_inner());
                a.running = true;
                if name == "lr-running-import" {
                    (a.kind, a.message, a.fraction) = ("lightroom", "39 165 Fotos übernehmen …".into(), None);
                } else {
                    (a.kind, a.message, a.fraction) = ("lr_handover", "Lightroom-Bearbeitungen übernehmen … 1 600 von 39 165".into(), Some(1600.0 / 39165.0));
                    HANDOVER_RUNNING.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
            // screenshots of the explanation of locked buttons: a sync of the first root folder runs (only the displayed
            // state, no work) – in the Lightroom dialog and in "Rebuild library?"
            "lr-locked" | "rebuild-locked" => {
                if name == "lr-locked" {
                    self.lr_window = true;
                } else {
                    self.rebuild_confirm = true;
                }
                let root = self.roots.first().map(|r| r.path.clone()).unwrap_or_default();
                let mut a = self.work.lock().unwrap_or_else(|e| e.into_inner());
                a.running = true;
                (a.kind, a.message, a.fraction) = ("sync", format!("Abgleich {root} …"), Some(0.42));
                a.started = sysdirs::clock::Instant::now().checked_sub(std::time::Duration::from_secs(75));
            }
            "card" => self.open_import(ctx),
            "rename" => {
                if let Some(z) = self.active.and_then(|a| self.index.get(&a)).map(|&i| self.rows[i].clone()) {
                    let stem = Path::new(&z.name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    self.dialog = Some(Dialog::Rename { file: z.file, name: stem });
                }
            }
            // the window "Umbenennen" for the photos of the grid (GRAINEO_BATCH_RENAME)
            "batch-rename" => {
                let images = self.visible_images();
                self.batch_rename_open(&images);
            }
            "import-done" => {
                self.dialog = Some(Dialog::Outcome {
                    title: crate::tr("Import abgeschlossen").into(),
                    verdict: crate::dialog::Verdict::Green,
                    summary: crate::trf!("{a} kopiert und geprüft", a = crate::dialog::count(58, crate::tr("Foto"), crate::tr("Fotos"))),
                    rows: vec![crate::trf!("in der Sammlung „{n}“ ({m})", n = "Herbst 2026", m = 58)],
                    details: Vec::new(),
                })
            }
            "error" => self.dialog = Some(Dialog::Error(crate::tr("Ziel existiert schon: DP2M5436.X3F\n/Users/…/2012-05-30/DP2M5436.X3F\n/Users/…/2012-05-30/DP2M5436.xmp").into())),
            "keyword-set" => self.kw_set_dialog = Some(("Satz 1".into(), vec!["Natur|Baum".into(), "Familie".into(), "Urlaub|Ostsee".into()])),
            _ => {}
        }
    }

}


/// Pause before a failed load of the meaning search is tried again.
const SEM_RETRY: std::time::Duration = std::time::Duration::from_secs(15);

impl LibraryView {
    /// Compute the semantic ranking for the current query (loads model and vectors in the
    /// background the first time). Only with free words, an installed text encoder and the setting on.
    /// Returns: the semantic hits at hand belong to the query shown (never hits of an older query).
    fn update_semantic(&mut self) -> bool {
        let words: Vec<String> = self
            .query
            .clauses
            .iter()
            .flatten()
            .filter(|t| !t.negated)
            .filter_map(|t| match &t.kind {
                search::Kind::Word { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        let text = words.join(" ");
        let on = library::settings::value("semanticSearch").as_bool().unwrap_or(true);
        // active search model (stage) available? (library::search_model)
        if text.is_empty() || !on || library::search_model::active().folder().is_none() {
            self.sem_rank.clear();
            self.sem_view.clear();
            self.sem_for.clear();
            return false;
        }
        if self.sem_for == text {
            // only the strictness changed: filter the values at hand, no recomputation
            if self.sem_applied != self.sem_view.strict {
                self.sem_rank = self.sem_view.apply();
                self.sem_applied = self.sem_view.strict;
            }
            return true;
        }
        // never compute here: remember the wish; `semantic_poll` starts the calculation (debounced, in the background)
        self.sem_view.wish(&text);
        false
    }

    /// One sentence for an empty result: why the meaning search cannot have found anything (a model that does not
    /// load, a query without a vector, too few photos read in), `None` if nothing is wrong.
    pub(crate) fn semantic_problem(&self) -> Option<String> {
        let base = self.semantic_problem_core();
        let searching = !self.filter.text.trim().is_empty() && library::settings::value("semanticSearch").as_bool().unwrap_or(true);
        // the self-test found something: say it in the same sentence
        match (base, crate::search_selftest_ui::problem_hint().filter(|_| searching)) {
            (Some(b), Some(h)) if !b.contains(&h) => Some(format!("{b} · {h}")),
            (None, Some(h)) => Some(crate::trf!("Bedeutungssuche: {a}", a = h)),
            (b, _) => b,
        }
    }

    fn semantic_problem_core(&self) -> Option<String> {
        if self.filter.text.trim().is_empty() || !library::settings::value("semanticSearch").as_bool().unwrap_or(true) {
            return None;
        }
        if let Some((e, _)) = &self.sem_failed {
            return Some(crate::trf!("Bedeutungssuche: Modell lässt sich nicht laden ({e})", e = crate::menu::i18n::tr_msg(e)));
        }
        if let Some(e) = &self.sem_view.failure {
            return Some(crate::trf!("Bedeutungssuche: Anfrage nicht berechenbar ({e})", e = crate::menu::i18n::tr_msg(e)));
        }
        let state = self.semantic.try_lock().ok()?;
        let c = state.as_ref()?.as_ref().ok()?.coverage?;
        c.too_low().then(|| crate::trf!("Bedeutungssuche: erst {a} von {b} Fotos eingelesen", a = thousands(c.usable as usize), b = thousands(c.eligible as usize)))
    }

    /// Per frame: pick up a finished calculation, start the wished one after the typing pause,
    /// load model and vectors in the background the first time. Never computes or waits itself.
    fn semantic_poll(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.sem_view.take_result() {
            // nothing found, or no vector for the query: test the chain once (library::search_selftest)
            if r.list.is_empty() || r.failure.is_some() {
                crate::search_selftest_ui::on_suspicious(ctx);
            }
            self.sem_rank = self.sem_view.set(r.list, r.lib_size);
            self.sem_applied = self.sem_view.strict;
            self.sem_ms = r.ms;
            self.sem_view.failure = r.failure;
            self.sem_for = r.text;
            self.refilter = true;
        }
        let Some(text) = self.sem_view.wanted().map(str::to_string) else { return };
        if self.sem_for == text || self.sem_view.started_for(&text) {
            return;
        }
        let mut failed: Option<String> = None;
        let state = match self.semantic.try_lock() {
            Ok(g) => match g.as_ref() {
                Some(Ok(z)) => Some(Some(z.clone())),
                Some(Err(e)) => {
                    failed = Some(e.clone());
                    None
                }
                None => Some(None),
            },
            Err(_) => None,
        };
        if let Some(e) = failed {
            // never a silent empty search, and never failed for good: say why, try again after a pause (a locked
            // database during a big update is gone a moment later)
            let since = match &self.sem_failed {
                Some((_, t)) => *t,
                None => {
                    engine::log(&format!("bedeutungssuche: laden fehlgeschlagen: {e}"));
                    crate::search_selftest_ui::on_suspicious(ctx);
                    sysdirs::clock::Instant::now()
                }
            };
            if since.elapsed() >= SEM_RETRY {
                *self.semantic.lock().unwrap_or_else(|x| x.into_inner()) = None;
                self.sem_failed = None;
            } else {
                self.sem_failed = Some((e, since));
                ctx.request_repaint_after(SEM_RETRY - since.elapsed());
            }
            self.sem_view.clear();
            return;
        }
        let Some(state) = state else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        };
        if let Some(z) = state.as_ref().filter(|z| z.coverage.is_some_and(|c| c.too_low())) {
            crate::search_selftest_ui::register(z);
            crate::search_selftest_ui::on_suspicious(ctx);
        } else if let Some(z) = &state {
            crate::search_selftest_ui::register(z);
        }
        let Some(z) = state else {
            if !self.sem_loading {
                self.sem_loading = true;
                let target = self.semantic.clone();
                sysdirs::thread::spawn(move || {
                    let r = (|| -> Result<std::sync::Arc<SemState>, String> {
                        let db = Db::standard().map_err(|e| e.to_string())?;
                        // vectors and encoder of the active stage (library::search_model)
                        let stage = library::search_model::active();
                        let enc = library::search_model::QueryEncoder::load(stage)?;
                        let (mut image, text) = library::search_model::load_vectors(&db, stage)?;
                        if let Some(n) = engine::env::var("GRAINEO_SEM_FAKE").ok().and_then(|v| v.parse::<usize>().ok()) {
                            image.pad_for_test(n);
                        }
                        let coverage = library::search_health::Coverage::of(&db, library::image_vectors::VectorModel::of_stage(stage));
                        engine::log(&format!("bedeutungssuche: {} geladen, {} Vektoren, nutzbar {:?}", stage.key(), image.count(), coverage));
                        Ok(std::sync::Arc::new(SemState { enc, image, text, coverage, anchors: Default::default() }))
                    })();
                    *target.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                });
            }
            return;
        };
        match self.sem_view.pause_left() {
            Some(left) => ctx.request_repaint_after(left),
            None => self.sem_view.start(z, text, ctx.clone()),
        }
    }

    /// Per frame: take over finished semantics, image/text vectors for new photos in the background.
    fn semantic_maintenance(&mut self, ctx: &egui::Context) {
        // catalogue work (vectors, people): none without the catalogue (browser)
        if !library::db::CATALOG {
            return;
        }
        self.semantic_poll(ctx);
        // healing of the self-test: load the model anew (tested again once it is loaded); a damaged module is offered
        // through the existing question, nothing is loaded silently
        if library::search_selftest::take_reload_request() && !self.sem_loading {
            *self.semantic.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.sem_view.clear();
            self.sem_for.clear();
            self.refilter = true;
            self.selftest_recheck = true;
        }
        // vectors reset by the user (settings): drop the loaded state, the round computes them anew
        if library::image_vectors::take_reset() {
            *self.semantic.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.sem_view.clear();
            self.sem_for.clear();
            self.refilter = true;
            self.vector_round = None;
            self.vector_forced = true;
        }
        if self.selftest_recheck && self.semantic.try_lock().is_ok_and(|g| matches!(g.as_ref(), Some(Ok(_)))) {
            self.selftest_recheck = false;
            crate::search_selftest_ui::start(library::search_selftest::Trigger::Recheck, ctx.clone());
        }
        if let Some(id) = library::search_selftest::take_module_request() {
            if let Some(d) = library::module::ALL.iter().copied().find(|d| d.id == id) {
                crate::module_ask::ask("search-selftest", "Suche", vec![d]);
            }
        }
        if crate::module_ask::show(ctx, "search-selftest") == crate::module_ask::Event::Ready {
            *self.semantic.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.sem_view.clear();
            self.sem_for.clear();
            self.selftest_recheck = true;
        }
        if self.sem_loading && self.semantic.try_lock().is_ok_and(|g| g.is_some()) {
            self.sem_loading = false;
            self.sem_for.clear();
            self.refilter = true;
        }
        if self.sem_loading {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
        // search model stage (prefs_search_model.rs): reload after a switch; read the photos in for a new stage
        // right away (the user chose it), for new photos of an active SigLIP stage with the normal round below
        let round = library::search_model::round();
        if round != self.search_model_round {
            if self.search_model_round != u64::MAX && !self.sem_loading {
                *self.semantic.lock().unwrap_or_else(|e| e.into_inner()) = None;
                // the running query belongs to the old model: ask again with the new one
                self.sem_view.clear();
                self.sem_for.clear();
                self.refilter = true;
            }
            self.search_model_round = round;
            if library::search_model::target().is_some() {
                library::search_model::start(|| {});
            }
        }
        // text model switched in the settings (M-CLIP): reload encoder and description vectors, and
        // compute the descriptions of the new model right away
        let round = library::semantic::text_model_round();
        if round != self.text_model_round {
            self.text_model_round = round;
            if !self.sem_loading {
                *self.semantic.lock().unwrap_or_else(|e| e.into_inner()) = None;
                self.sem_view.clear();
                self.sem_for.clear();
                self.refilter = true;
            }
            self.vector_round = None;
        }
        // paused alone the round ended early: resumed, a new one starts at once
        let paused = library::upkeep::chore_paused(Chore::Vectors);
        if std::mem::replace(&mut self.vectors_paused, paused) && !paused {
            self.vector_round = None;
        }
        // vectors for photos without a vector (image encoder) or AI descriptions without a text vector
        let due = self.vector_round.is_none_or(|t| t.elapsed().as_secs() > 600) || self.rows.len() > self.vector_photos;
        // the user's "Neu berechnen" computes even where the quiet background round is switched off
        let on = self.vector_forced || library::settings::value("imageEncoderBackground").as_bool().unwrap_or(true);
        if due && on && !self.vector_job.load(std::sync::atomic::Ordering::Relaxed) && engine::env::var_os("GRAINEO_LIBRARY_NO_SYNC").is_none() {
            self.vector_round = Some(sysdirs::clock::Instant::now());
            self.vector_photos = self.rows.len();
            self.vector_forced = false;
            let (image_dir, text_model) = (library::semantic::image_folder(), library::semantic::description_model());
            // the aesthetic scores are kept in the same round (learning anew, scoring vectors without a value)
            if !vector_round_needed(image_dir.is_some(), text_model.is_some(), library::search_model::due().is_some()) && !library::aesthetic::background() {
                return;
            }
            let run = self.vector_job.clone();
            run.store(true, std::sync::atomic::Ordering::Relaxed);
            let sem = self.semantic.clone();
            sysdirs::thread::spawn(move || {
                // low priority (efficiency cores)
                pools::platform::background_priority();
                let n = backfill_vectors(image_dir, text_model);
                // vectors of an active SigLIP stage for new photos (library::search_model)
                library::search_model::start(|| {});
                if n > 0 {
                    // re-read the loaded vectors on the next search
                    *sem.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                engine::log(&format!("vectors: {n} recomputed"));
                run.store(false, std::sync::atomic::Ordering::Relaxed);
            });
        }
    }
}

/// Do these completions from the preview generation bring a capture time (the series of that day change)?
/// Width the cells are laid out for: the whole centre when the rows fit, less the scroll bar's band when they
/// scroll, less the jump bar's lane when it stands (it replaces the scroll bar).
fn grid_width(full: f32, lane: bool, fits: bool) -> f32 {
    let taken = if lane { crate::grid_jump_bar::LANE_W } else if fits { 0.0 } else { lr::SCROLL_BAND };
    (full - taken).max(1.0)
}

/// Capture times (per file) into the rows that have none yet; returns how many rows got one.
fn fill_capture_times(rows: &mut [Row], times: &HashMap<i64, &str>) -> usize {
    let mut n = 0;
    for z in rows.iter_mut().filter(|z| z.capture.is_none()) {
        if let Some(t) = times.get(&z.file) {
            z.capture = Some(t.to_string());
            n += 1;
        }
    }
    n
}

/// Does a pixel size that was missing until now decide a RAW+JPEG pair (`library::pair_version::camera_jpeg_fits`)?
/// Only files of a pair (a RAW with a JPEG of its name, or that JPEG) with a size that is not yet in the rows count.
fn sizes_decide_pairs(rows: &[Row], sizes: &[(i64, (i64, i64))]) -> bool {
    let by_file: HashMap<i64, (i64, i64)> = sizes.iter().copied().collect();
    rows.iter().any(|z| z.copy.is_none() && z.width.is_none() && by_file.contains_key(&z.file) && (z.sidecar_jpeg.is_some() || z.jpeg_for.is_some()))
}

fn completes_capture_times(pending: &[(i64, preview::Meta)]) -> bool {
    pending.iter().any(|(_, m)| m.capture.is_some())
}

/// Is there anything for the vector round to do: CLIP image or description vectors, or the vectors of an active
/// SigLIP stage for new photos. A library with only a SigLIP model installed (no CLIP modules) must still get the
/// round: 1.7.0 returned early then, so "Aktiv · N neue Fotos folgen" never moved and the new photos stayed
/// unsearchable (reported on Linux, the same on every system).
fn vector_round_needed(clip_image: bool, clip_text: bool, siglip_due: bool) -> bool {
    clip_image || clip_text || siglip_due
}

/// Compute missing image and description vectors (throttled). Returns: count.
fn backfill_vectors(image_dir: Option<PathBuf>, text_model: Option<library::semantic::TextModel>) -> usize {
    let Ok(db) = Db::standard() else { return 0 };
    // image vectors: the one vector job of the library (crates/library: image_vectors), which also scores them
    let mut n = if image_dir.is_some() { library::image_vectors::background_clip(&db) as usize } else { 0 };
    // CLIP L/14 only while improved-aesthetic is the chosen scorer (quiet: duty cycle, small linalg pool)
    n += library::image_vectors::background_l14(&db) as usize;
    // TOPIQ on the pixels of the previews only while it is the chosen scorer (quiet: duty cycle, small linalg pool)
    let scored = library::aesthetic::maintain(&db) + library::aesthetic::pixels::background(&db);
    if scored > 0 {
        engine::log(&format!("aesthetic: {scored} values"));
    }
    if let Some(model) = text_model {
        // description vectors (standard model if installed; crates/library: semantic_backfill)
        n += library::semantic_backfill::descriptions(&db, model);
    }
    // new image vectors make the series more exact
    if n > 0 {
        crate::series_job::poke();
    }
    n
}

/// Name of the volume of a path under `/Volumes/NAME/…` (otherwise `None`, e.g. startup volume).
fn volume_name(p: &std::path::Path) -> Option<String> {
    let mut c = p.components();
    c.next()?; // "/"
    match (c.next()?.as_os_str().to_str()?, c.next()?.as_os_str().to_str()?) {
        ("Volumes", v) => Some(v.to_string()),
        _ => None,
    }
}

/// Remember the source for the next start (`settings.json`, key "librarySource").
fn remember_source(q: &Source) {
    let t = match q {
        Source::All => "all".to_string(),
        Source::Recent => "recent".into(),
        // a run id is only good for this session: remembered as the latest import
        Source::Run(_) => "recent".into(),
        Source::ExportState(_) => "all".into(),
        Source::Missing => "missing".into(),
        Source::Offline => "offline".into(),
        Source::Folder(s, p) => format!("folder:{s}:{p}"),
        Source::Collection(id) => format!("collection:{id}"),
        Source::Quick => "quick".into(),
        Source::Keyword(id) => format!("keyword:{id}"),
        Source::Smart(id) => format!("smart:{id}"),
        Source::Browse(p) => format!("browse:{}", p.display()),
        Source::NotInCatalog => "uncatalogued".into(),
        Source::Merged => "merged".into(),
        Source::Date(d) => format!("date:{d}"),
        Source::Similar(_) | Source::Duplicates | Source::Series | Source::Best => return,
    };
    library::settings::set("librarySource", serde_json::json!(t));
}

fn read_source() -> Option<Source> {
    let v = library::settings::value("librarySource");
    let t = v.as_str()?;
    let (k, r) = t.split_once(':').unwrap_or((t, ""));
    Some(match k {
        "all" => Source::All,
        "recent" => Source::Recent,
        "missing" => Source::Missing,
        "offline" => Source::Offline,
        "uncatalogued" => Source::NotInCatalog,
        "merged" => Source::Merged,
        "quick" => Source::Quick,
        "folder" => {
            let (s, p) = r.split_once(':')?;
            Source::Folder(s.parse().ok()?, p.to_string())
        }
        "collection" => Source::Collection(r.parse().ok()?),
        "keyword" => Source::Keyword(r.parse().ok()?),
        "smart" => Source::Smart(r.parse().ok()?),
        "browse" => Source::Browse(PathBuf::from(r)),
        "date" => Source::Date(r.to_string()),
        _ => return None,
    })
}

// ───────────────────────────────────────────── Shared image source (Develop)

impl LibraryView {
    /// Version of the visible list; when it changes, Develop rebuilds the filmstrip.
    /// Flag filter (bits picked/unflagged/rejected, 0 = all) – also usable above the filmstrip.
    pub fn flag_filter(&self) -> u8 {
        self.filter.flags
    }

    /// Photos of the selected source before any filter (camera JPEGs of a stack not counted): the "64" of "0 von 64".
    pub fn source_total(&self) -> usize {
        self.source_total
    }

    /// Do the filters hide every photo of a source that has some? (Then the other modules explain their empty
    /// centre with [`crate::filter_notice::empty_state`], like the grid does.)
    pub fn filters_hide_all(&self) -> bool {
        self.no_matches_shown() && self.source_total > 0
    }

    /// "Filter aufheben" from any module (filmstrip ×, empty centre): the same as the reset of the filter block.
    pub fn clear_filters(&mut self) {
        self.reset_all_filters();
    }

    /// Toggle one bit of the flag filter (0 = picked, 1 = unflagged, 2 = rejected).
    pub fn toggle_flag_filter(&mut self, n: usize) {
        self.filter.flags ^= [FLAG_PICKED, FLAG_NONE, FLAG_REJECTED][n.min(2)];
        self.refilter = true;
    }

    pub fn list_version(&self) -> u64 {
        self.list_version
    }

    /// The visible list (source, search, column filters, sort order) for the filmstrip.
    pub fn list(&self) -> Vec<SourceImage> {
        self.visible.iter().filter_map(|&i| self.rows.get(i)).map(|z| self.source_image(z)).collect()
    }

    /// `image` as an image of the shared source, also when it is not in the list (the other half of a RAW+JPEG pair
    /// for the export).
    pub fn source_of(&self, image: i64) -> Option<SourceImage> {
        self.index.get(&image).map(|&i| self.source_image(&self.rows[i]))
    }

    fn source_image(&self, z: &Row) -> SourceImage {
        SourceImage {
            image: z.image,
            file: z.file,
            path: self.path_of(z),
            name: display_name(z),
            copy: z.copy.clone(),
            format: z.format.clone(),
            state: z.status,
            stars: z.stars,
            flag: z.flag,
            label: z.label,
            aspect: crate::filmstrip_layout::aspect(z.width, z.height, z.orientation),
        }
    }

    /// Name of the source (for the header of the filmstrip).
    pub fn source_title(&self) -> String {
        self.source_name()
    }

    /// Selection and scroll position belong to the grid, not to the filmstrip.
    pub fn remember_grid(&mut self) {
        let anchor_dy = self.active.and_then(|a| self.visible.iter().position(|&i| self.rows[i].image == a)).filter(|_| self.grid_cell > 0.0)
            .and_then(|pos| Some(self.grid_rows_now().top_of_pos(pos)? - self.grid_y))
            // only if the photo was fully in view; otherwise the grid scrolls it into view on return
            .filter(|&dy| dy >= self.grid_rows_now().head_cover() - 1.0 && dy + self.grid_cell <= self.grid_view_h + 1.0);
        self.grid_remembered = Some(GridState { source: self.source.clone(), active: self.active, selection: self.selection.clone(), y: self.grid_y, anchor_dy });
    }
    /// Back to the grid: the photo last shown in single-image view (`self.active`) stays active. If it was
    /// the same as when leaving the grid, the selection and scroll position from back then apply; otherwise
    /// the grid scrolls to it (instead of jumping to the photo from back then or to the start).
    pub fn restore_grid(&mut self) {
        let visible: HashSet<_> = self.visible.iter().map(|&i| self.rows[i].image).collect();
        let now = self.active.filter(|a| visible.contains(a));
        let Some(z) = self.grid_remembered.take().filter(|z| z.source == self.source) else {
            self.grid_back_y = None;
            self.grid_anchor = None;
            self.to_active = now.is_some();
            return;
        };
        match now {
            Some(a) if z.active != Some(a) => {
                self.selection.clear();
                self.to_active = true;
                self.grid_back_y = None;
                self.grid_anchor = None;
            }
            _ => {
                self.selection = z.selection.intersection(&visible).copied().collect();
                self.active = now.or(z.active.filter(|a| visible.contains(a))).or_else(|| self.visible.first().map(|&i| self.rows[i].image));
                self.grid_y = z.y;
                self.grid_back_y = Some(z.y);
                self.grid_anchor = match (self.active, z.anchor_dy) {
                    (Some(a), Some(dy)) if z.active == Some(a) => Some((a, dy, 30)),
                    _ => None,
                };
                self.to_active = self.grid_anchor.is_none();
            }
        }
    }
    pub fn active_image(&self) -> Option<i64> {
        self.active
    }
    /// tests: the selected photos as the grid shows them (active one included; empty when nothing is selected)
    #[cfg(test)]
    pub(crate) fn selected_for_test(&self) -> HashSet<i64> {
        if self.nothing_selected { HashSet::new() } else { self.selected_ids() }
    }
    /// Should the grid jump to the active photo right away (e.g. "Show in folder")?
    pub fn open_to_active(&self) -> bool {
        self.to_active
    }

    /// Set the active image from outside (Develop pages through) – the grid scrolls along.
    /// Create a virtual copy of `image` in the background; then reload the list and report `Action::CopyCreated`.
    /// `false`: no library.
    pub fn create_copy_for(&mut self, image: i64) -> bool {
        self.create_copy_named(image, None)
    }

    /// [`Self::create_copy_for`] with a name for the copy (taken if free, else "Kopie N").
    pub fn create_copy_named(&mut self, image: i64, name: Option<String>) -> bool {
        let ticket = self.load_ticket();
        self.in_background(
            move |db| library::sync::create_copy(db, image, name.as_deref()).map(|c| (c, ticket.load(db).ok())),
            move |b, actions, r| {
                let r = match r {
                    Ok((c, loaded)) => {
                        b.adopt_or_reload(loaded);
                        Ok(c)
                    }
                    Err(e) => Err(e),
                };
                actions.push(Action::CopyCreated(image, r));
            },
        )
    }

    /// Write operation in the background (the UI never waits for the database or for files); `finished`
    /// runs in the next frame afterwards. `false`: no library open.
    pub(crate) fn in_background<R: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Db) -> Result<R, String> + Send + 'static,
        finished: impl FnOnce(&mut LibraryView, &mut Vec<Action>, Result<R, String>) + Send + 'static,
    ) -> bool {
        let Some(path) = self.db.as_ref().map(|d| d.path.clone()) else { return false };
        self.db_writer.task(path, work, finished);
        true
    }

    /// Background write (completions of previews, repairs): behind the queued writes of the user, see
    /// [`crate::library_writer::Writer::task_bulk`]. `false`: no library open.
    fn in_background_bulk<R: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Db) -> Result<R, String> + Send + 'static,
        finished: impl FnOnce(&mut LibraryView, &mut Vec<Action>, Result<R, String>) + Send + 'static,
    ) -> bool {
        let Some(path) = self.db.as_ref().map(|d| d.path.clone()) else { return false };
        self.db_writer.task_bulk(path, work, finished);
        true
    }

    /// Re-read the keyword list (after a change), update facets and filters.
    fn reload_keywords(&mut self) {
        self.forget_content_ideas();
        let Some(db) = &self.db else { return };
        self.keywords = db.keywords_shown(crate::apple_photos_ui::shown()).unwrap_or_default();
        if let Some(g) = self.take_facets_state() {
            if let Some(path) = self.db.as_ref().map(|d| d.path.clone()) {
                self.start_facets(g, library_facets_job::Assignments::FromDb(path));
            }
        }
        self.query_for = None;
        self.refilter = true;
    }

    pub fn set_active(&mut self, image: i64) {
        self.nothing_selected = false;
        if self.active != Some(image) {
            self.sel_ext = None;
            self.active = Some(image);
            self.selection.clear();
            self.to_active = true;
        }
    }

    /// Remember the active image for the next start (only on change).
    fn remember_active(&mut self) {
        if self.active.is_some() && self.active != self.remembered_active {
            self.remembered_active = self.active;
            library::settings::set("libraryActive", serde_json::json!(self.active));
        }
    }

    /// Preview cache and keys of the given files (for a background thread reading stand-in images); `None` without cache.
    pub fn preview_source(&self, files: &[i64]) -> Option<(std::sync::Arc<preview::Cache>, Vec<Option<u64>>)> {
        let e = self.generator.as_ref()?;
        let keys = files.iter().map(|f| self.rows.iter().position(|z| z.file == *f).map(|i| self.key_at(i))).collect();
        Some((e.cache().clone(), keys))
    }

    /// Title of an image (library), if any.
    pub fn title_of(&self, image: i64) -> Option<String> {
        self.db.as_ref().and_then(|d| d.title_of(image))
    }

    /// The photos a command of the selection acts on, as (image, virtual copy, path, file name, file present or a
    /// merged photo) – for work that needs no open photo ("Auto anwenden", auto_multi.rs).
    pub fn target_files(&self) -> Vec<(i64, Option<String>, PathBuf, String, bool)> {
        self.target_images()
            .into_iter()
            .filter_map(|image| self.row_of_image(image))
            .map(|r| (r.image, r.copy.clone(), self.path_of(r), r.name.clone(), r.status == 0 || r.status as i64 == library::merge::STATUS_VIRTUAL))
            .collect()
    }

    /// The library row of an image (print captions: date, camera, exposure).
    pub fn row_of_image(&self, image: i64) -> Option<&Row> {
        match self.index.get(&image).and_then(|&i| self.rows.get(i)) {
            Some(r) if r.image == image => Some(r),
            _ => self.rows.iter().find(|r| r.image == image),
        }
    }

    /// Labels changed by answers about foreign labels (`foreign_ui_jobs.rs`): one undo step, and the grid shows them.
    pub(crate) fn push_foreign_undo(&mut self, label: String, program: library::foreign_label_map::Program, changes: Vec<library::foreign_questions::Change>) {
        self.manage.push(library_manage::Undo::ForeignLabels { label, program, changes });
        self.reload();
    }

    /// The root folder with the most photos that is reachable now.
    pub(crate) fn largest_root(&self) -> Option<PathBuf> {
        self.root_rows.iter().filter(|(s, _)| crate::path_check::folder_exists(Path::new(&s.path))).max_by_key(|(_, k)| self.nodes[*k].count).map(|(s, _)| PathBuf::from(&s.path))
    }

    /// Thumbnail of an image (from the library's preview cache), if already loaded.
    pub fn thumbnail(&mut self, file: i64) -> Option<TextureHandle> {
        let image = self.image_of_file(file)?;
        self.texture(image, preview::small())
    }

    /// [`Self::thumbnail`]; not loaded yet: its image goes to `missing`, for [`Self::request_thumbnails`] (lists that show
    /// photos the grid and the filmstrip do not show at the moment).
    pub fn thumbnail_or_note(&mut self, file: i64, missing: &mut Vec<i64>) -> Option<TextureHandle> {
        let image = self.image_of_file(file)?;
        let t = self.texture(image, preview::small());
        if t.is_none() {
            missing.push(image);
        }
        t
    }

    /// Grid thumbnail of an image (a virtual copy has its own).
    pub fn thumbnail_of_image(&mut self, image: i64) -> Option<TextureHandle> {
        self.texture(image, preview::small())
    }

    /// The original's image ID of a file (`None`: not in the library rows).
    pub fn image_of_file(&self, file: i64) -> Option<i64> {
        self.rows.iter().find(|z| z.file == file && z.copy.is_none()).map(|z| z.image)
    }

    /// Image IDs of all rows of these files (the original and its virtual copies).
    fn images_of_files(&self, files: &HashSet<i64>) -> HashSet<i64> {
        self.rows.iter().filter(|z| files.contains(&z.file)).map(|z| z.image).collect()
    }

    /// After editing: the developed view of a photo (an original or a virtual copy: each has its own) becomes its
    /// preview in the grid, in the filmstrip and as the placeholder in Develop, immediately (textures) and permanently
    /// (the small preview in the store by image ID, written even when the free space is low: otherwise the grid would
    /// keep showing the state before the edit).
    /// `fingerprint`: of the settings it shows (`None`: not known, e.g. a merged photo).
    /// `large_current`: the large preview (offline copy) already shows exactly this development (fingerprint) – it stays.
    /// Before, every look at a photo threw it away and it was developed again at full resolution (3–10 s each time).
    pub fn store_developed(&mut self, ctx: &egui::Context, image: i64, img: image::RgbImage, fingerprint: Option<u64>, persistent: bool, large_current: bool) {
        // the small level from the render; the large level is developed separately at full resolution
        // ([`crate::large_preview`]), until then the small developed level stands in for it
        let (small_level, large_level) = (preview::small(), preview::large());
        let small = preview::downscale(img, small_level);
        self.stored_small.retain(|s| s.0 != image);
        let tile = preview::for_tile(small.clone(), small_level);
        let ci = egui::ColorImage::from_rgb([tile.width() as usize, tile.height() as usize], tile.as_raw());
        self.clock += 1;
        self.renewed.remove(&image);
        match self.textures.get_mut(&(image, small_level)) {
            Some((t, u)) if self.held_texture != Some(t.id()) => {
                t.set(ci, egui::TextureOptions::LINEAR);
                *u = self.clock;
                // the file follows in the background: until another photo is shown the new tile stands for it
                if let Some(f) = self.full_small.iter_mut().find(|f| f.0 == image) {
                    *f = (image, t.id(), None);
                }
            }
            _ => {
                let tex = ctx.load_texture(format!("bib-{image}-{small_level}"), ci, egui::TextureOptions::LINEAR);
                self.textures.insert((image, small_level), (tex, self.clock));
            }
        }
        // the large texture shows the previous development: requested again
        if !large_current {
            self.textures.remove(&(image, large_level));
            self.requested.retain(|k| *k != (image, large_level));
        }
        #[cfg(test)]
        {
            self.last_stored = Some((image, small.pixels().map(|p| (p.0[0] as f32 + p.0[1] as f32 + p.0[2] as f32) / 3.0).sum::<f32>() / small.pixels().len().max(1) as f32));
        }
        if !persistent || image <= 0 {
            return;
        }
        let row = self.index.get(&image).and_then(|&i| self.rows.get(i));
        let key = row.map(|z| self.key(z));
        // which photo the stored view shows (the Develop placeholder is used only for its own photo)
        let owner = row.map(|z| crate::browse::owner(&self.path_of(z), z.copy.as_deref()));
        let cache = self.generator.as_ref().map(|e| e.cache().clone());
        let store = cache.as_ref().map(|c| c.store().clone()).unwrap_or_else(preview::standard_store);
        // in order with turns by hand (`library_turn`): a turn queued later turns this preview, never the other way round
        crate::library_turn::in_order(move || {
            let mark = preview::store::Mark { look: preview::store::Look::Developed, fp: fingerprint, src: None, rev: 0 };
            // the same development is there in more pixels (made at full resolution in the background): it stays
            let sharper = fingerprint.is_some()
                && store.mark(image, preview::store::Kind::Small).is_some_and(|m| m.look == preview::store::Look::Developed && m.fp == fingerprint)
                && store.edge(image, preview::store::Kind::Small).is_some_and(|e| e > small.width().max(small.height()) && e <= small_level);
            if sharper || store.write(image, preview::store::Kind::Small, &small, &mark, preview::store::Space::Force) == preview::store::Written::Yes {
                if let (Some(fp), Some(owner)) = (fingerprint, owner) {
                    crate::browse::set_developed(image, owner, fp);
                }
                // outdated: the offline copy of the previous edit (made again soon, [`crate::large_preview`]), unless it
                // shows this development or is the only view of a photo on another drive that is not to be kept
                let keep_offline = !preview::offline_enabled() && key.zip(cache.as_ref()).is_some_and(|(key, cache)| cache.is_protected(key));
                if !large_current && !keep_offline {
                    store.remove(image, preview::store::Kind::Offline);
                }
            }
        });
    }

    /// Large preview of an image (for non-developable images in Develop); requests it.
    /// Names of all people (for suggestions when naming in the single view).
    pub fn person_names(&self) -> Vec<(i64, String)> {
        self.db.as_ref().map(|d| library::people::person_names(&d.conn)).unwrap_or_default()
    }

    /// Name a face (existing or new person); an empty name removes the name. Afterwards it counts as decided by a human.
    /// In the background; errors come as a status message.
    pub fn name_face(&mut self, face: i64, name: &str) {
        let name = name.to_string();
        let label = if name.trim().is_empty() { crate::tr("Name des Gesichts entfernt").to_string() } else { crate::trf!("Gesicht „{a}“ benannt", a = name.trim()) };
        self.in_background(
            move |db| {
                // the state before, for ⌘Z (as in the people view)
                let snap = library::face_index::snapshot(db, &[face], None)?;
                if name.trim().is_empty() {
                    library::people::apply_answer(db, face, library::people::Answer::RemoveName)?;
                } else {
                    library::people::apply_answer_with_name(db, face, &name)?;
                }
                Ok(snap)
            },
            |b, actions, r| {
                match r {
                    Ok(snap) => {
                        b.manage.push(library_manage::Undo::Faces { label, snap });
                        b.last_was_rating = false;
                    }
                    Err(e) => actions.push(Action::Status(e)),
                }
                b.reload();
                actions.push(Action::FacesChanged);
            },
        );
    }

    /// Hand-drawn frame (normalised x, y, width, height on the upright image): create a face in the background;
    /// `then` gets (on the main thread) the ID of the new face.
    pub fn manual_face(&mut self, image: i64, r: [f32; 4], then: impl FnOnce(i64) + Send + 'static) {
        self.in_background(
            move |db| library::people::manual_face(db, image, r[0], r[1], r[2], r[3]),
            |_, actions, r| {
                match r {
                    Ok(id) => then(id),
                    Err(e) => actions.push(Action::Status(e)),
                }
                actions.push(Action::FacesChanged);
            },
        );
    }

    pub fn discard_manual_face(&mut self, face: i64) {
        self.in_background(move |db| library::people::discard_manual_face(db, face), |_, actions, _| actions.push(Action::FacesChanged));
    }

    /// Has the photo already been searched for faces (1), not yet (0), or did the search fail (2)?
    pub fn faces_version(&self, image: i64) -> i64 {
        self.db.as_ref().map(|d| library::people::search_state(&d.conn, image)).unwrap_or(1)
    }

    /// Faces of a photo (frames normalised to the upright image) for the single view.
    pub fn faces_of(&self, image: i64) -> Vec<library::people::FaceInfo> {
        // (cropped in Apple Photos after it was developed here: the boxes lie on Apple's version, not on this one)
        if self.rows.iter().find(|z| z.image == image).is_some_and(|z| library::apple_versions::faces_elsewhere(&self.path_of(z))) {
            return Vec::new();
        }
        self.db.as_ref().map(|d| library::people::faces_to_image(&d.conn, image)).unwrap_or_default()
    }

    pub fn large_view(&mut self, image: i64) -> Option<TextureHandle> {
        let small = self.large_ready(image)?;
        Some(small)
    }

    /// Large preview of an image if it is already loaded; otherwise it is requested (before everything else) and
    /// the best texture present so far is returned. `bool`: it is the large level.
    pub fn large_preview(&mut self, image: i64) -> Option<(TextureHandle, bool)> {
        let &i = self.index.get(&image)?;
        let z = self.rows[i].clone();
        let large = preview::large();
        if let Some(t) = self.textures.get_mut(&(z.image, large)) {
            self.clock += 1;
            t.1 = self.clock;
            return Some((t.0.clone(), true));
        }
        // offline copy only for photos on other drives; on this Mac the small one stands in until the original is loaded
        if !self.generator.as_ref().is_some_and(|e| e.cache().is_protected(self.key(&z))) {
            return self.texture(z.image, preview::small()).map(|t| (t, false));
        }
        if self.large_requested != Some(z.image) {
            if let Some(e) = &self.generator {
                e.urgent(self.task(&z, large));
            }
            self.large_requested = Some(z.image);
        }
        self.texture(z.image, preview::small()).map(|t| (t, false))
    }

    /// Best stored version of a photo for `need` pixels (long edge) and the development state `expected` (fingerprint,
    /// [`crate::browse::expected`]): the large level of the preview store – offline copy, developed large level or a
    /// slideshow render – only when it shows exactly that state and is large enough ([`crate::stored_view`]). Reads a
    /// stored one in the background (never makes a new one: no job for a level not in the store). Virtual copies share
    /// the file's preview with the original: never theirs.
    pub fn stored_version(&mut self, image: i64, expected: u64, need: u32) -> crate::stored_view::Version<TextureHandle> {
        use crate::stored_view::{decide, Version};
        let Some(&i) = self.index.get(&image) else { return Version::Missing };
        let z = self.rows[i].clone();
        if z.copy.is_some() {
            return Version::Missing;
        }
        let path = self.path_of(&z);
        let stamp_current = crate::stored_view::current(crate::stored_view::stamp(&path), expected);
        if !stamp_current {
            return Version::Missing;
        }
        let large = preview::large();
        let loaded = self.textures.get_mut(&(z.image, large)).map(|t| {
            t.1 = self.clock + 1;
            let sz = t.0.size();
            (t.0.clone(), sz[0].max(sz[1]) as u32)
        });
        if loaded.is_some() {
            self.clock += 1;
            self.stored_requested.retain(|(i, _)| *i != z.image);
            return decide(true, loaded, true, need);
        }
        if self.stored_requested.iter().any(|(i, _)| *i == z.image) {
            // handed over again: another caller (paging ahead) may have replaced the generator's list meanwhile
            if let Some(e) = &self.generator {
                e.ahead(self.stored_requested.iter().map(|(_, j)| j.clone()).collect());
            }
            return Version::Loading;
        }
        let key = self.key(&z);
        let Some(e) = &self.generator else { return Version::Missing };
        // only a developed one (the stamp belongs to a development; an unmarked file is a camera JPEG left over)
        let in_store = e.cache().holds_developed(z.image, key, large) || preview::has_developed(z.file, large);
        let v = decide::<TextureHandle>(true, None, in_store, need);
        if matches!(v, Version::Loading) {
            self.stored_requested.push((z.image, self.task(&z, large)));
            e.ahead(self.stored_requested.iter().map(|(_, j)| j.clone()).collect());
        }
        v
    }

    /// Is there a stored large version of a development of this photo (perhaps an older one)? Cheap, needs no settings.
    pub fn has_stored_version(&self, image: i64) -> bool {
        self.index.get(&image).map(|&i| &self.rows[i]).is_some_and(|z| z.copy.is_none() && crate::stored_view::stamp(&self.path_of(z)).is_some())
    }

    /// The stored version of this photo is not wanted any more: not read if that has not begun.
    pub fn stored_version_unwanted(&mut self, image: i64) {
        let before = self.stored_requested.len();
        self.stored_requested.retain(|(i, _)| *i != image);
        if let Some(e) = self.generator.as_ref().filter(|_| self.stored_requested.len() != before) {
            e.ahead(self.stored_requested.iter().map(|(_, j)| j.clone()).collect());
        }
    }

    /// Where a render of this photo in screen size is stored as its large version ([`crate::stored_view::store`]);
    /// `None` for a virtual copy (it shares the file's preview) or while the preview store is not open.
    pub fn stored_target(&self, image: i64, fingerprint: u64) -> Option<crate::stored_view::Target> {
        let z = &self.rows[*self.index.get(&image)?];
        if z.copy.is_some() {
            return None;
        }
        let cache = self.generator.as_ref()?.cache().clone();
        Some(crate::stored_view::Target { cache, image: z.image, key: self.key(z), file: z.file, path: self.path_of(z), fingerprint })
    }

    /// Check for [`crate::large_preview::schedule`]: does the offline copy of this file in the preview store show the
    /// development (not the camera JPEG)? Reads the start of the file only when called.
    /// Preview store and the preview jobs (small level) of these files – for the one-off check of the developed previews
    /// ([`crate::preview_repair`]). `None` while the preview store is not open yet.
    pub fn preview_check_jobs(&self, files: &HashSet<i64>) -> Option<(Arc<preview::Cache>, Vec<preview::Job>)> {
        // only once the library has been read (in the background): before that the rows are empty
        if self.db.is_none() || self.first_loading() || self.reloading() {
            return None;
        }
        let cache = self.generator.as_ref()?.cache().clone();
        let jobs = self.rows.iter().filter(|z| z.copy.is_none() && z.folder != VIEW_FOLDER && files.contains(&z.file)).map(|z| self.task(z, preview::small())).collect();
        Some((cache, jobs))
    }

    /// Jobs (small level) for these photos, virtual copies included (each has its own image ID); `None` until the
    /// library has been read.
    pub fn preview_jobs_of_images(&self, images: &HashSet<i64>) -> Option<(Arc<preview::Cache>, Vec<preview::Job>)> {
        if self.db.is_none() || self.first_loading() || self.reloading() {
            return None;
        }
        let cache = self.generator.as_ref()?.cache().clone();
        let jobs = self.rows.iter().filter(|z| z.folder != VIEW_FOLDER && images.contains(&z.image)).map(|z| self.task(z, preview::small())).collect();
        Some((cache, jobs))
    }

    /// Memory for textures as things are now (every two seconds, `App::relieve_memory`).
    pub fn set_texture_room(&mut self, pressure: pools::platform::Pressure, grid: bool) {
        self.texture_room = (crate::texture_budget::total_at(pressure), grid);
    }

    /// Photos (image IDs) of the tiles on screen (for background jobs that serve visible photos first).
    pub fn on_screen_images(&self) -> Vec<i64> {
        self.on_screen.clone()
    }

    /// Non-Sigma RAWs (originals) with their lens name, for [`crate::lens_matching`]. `None` until the library has been
    /// read.
    pub fn lens_matching_candidates(&self) -> Option<(Arc<preview::Cache>, Vec<(crate::sigma_refresh::Candidate, Option<String>)>)> {
        if self.db.is_none() || self.first_loading() || self.reloading() {
            return None;
        }
        let cache = self.generator.as_ref()?.cache().clone();
        let cands = self
            .rows
            .iter()
            .filter(|z| z.copy.is_none() && z.folder != VIEW_FOLDER && library::is_raw(&z.format) && z.format != "X3F" && z.format != "X3I")
            .map(|z| {
                let c = crate::sigma_refresh::Candidate { image: z.image, file: z.file, path: self.path_of(z), key: self.key(z), group: crate::sigma_refresh::Group::CameraLook, camera: z.camera.clone().unwrap_or_default() };
                (c, z.lens.clone())
            })
            .collect();
        Some((cache, cands))
    }

    /// Photos that may need a new preview (see `sigma_refresh`): X3F of the Sigma cameras affected by the changes of
    /// 0.95.0, and the other RAWs (camera look no longer automatic), originals only. `None` until the library has been
    /// read.
    pub fn sigma_refresh_candidates(&self) -> Option<(Arc<preview::Cache>, Vec<crate::sigma_refresh::Candidate>)> {
        if self.db.is_none() || self.first_loading() || self.reloading() {
            return None;
        }
        let cache = self.generator.as_ref()?.cache().clone();
        let mut cands: Vec<crate::sigma_refresh::Candidate> = self
            .rows
            .iter()
            .filter(|z| z.copy.is_none() && z.folder != VIEW_FOLDER && library::is_raw(&z.format))
            .filter_map(|z| {
                let group = if z.format == "X3F" || z.format == "X3I" { crate::sigma_refresh::group_of(z.camera.as_deref()?, z.iso)? } else { crate::sigma_refresh::Group::CameraLook };
                Some(crate::sigma_refresh::Candidate { image: z.image, file: z.file, path: self.path_of(z), key: self.key(z), group, camera: z.camera.clone().unwrap_or_default() })
            })
            .collect();
        // film grain (any format): which ones are affected is decided from their settings
        cands.extend(self.rows.iter().filter(|z| z.copy.is_none() && z.folder != VIEW_FOLDER).map(|z| crate::sigma_refresh::Candidate {
            image: z.image,
            file: z.file,
            path: self.path_of(z),
            key: self.key(z),
            group: crate::sigma_refresh::Group::FilmGrain,
            camera: z.camera.clone().unwrap_or_default(),
        }));
        Some((cache, cands))
    }

    /// Non-Sigma RAWs of the library (originals, reachable when the library was read) for "Learn this camera's look":
    /// path, shooting day and folder. Empty until the library has been read.
    pub fn learn_candidates(&self) -> Vec<rawdev::learn::Candidate> {
        if self.db.is_none() || self.first_loading() {
            return Vec::new();
        }
        let small = preview::small();
        let cache = self.generator.as_ref().map(|e| e.cache().clone());
        self.rows
            .iter()
            .filter(|z| z.copy.is_none() && z.folder != VIEW_FOLDER && z.status == 0 && z.format != "X3F" && z.format != "X3I" && library::is_raw(&z.format))
            .filter_map(|z| {
                let day = z.capture.as_deref()?.get(..10)?.to_string();
                let path = self.path_of(z);
                let folder = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                // the small preview in the cache (statistics and filmstrip of "Kamera-Looks"; never the original)
                let key = self.key(z);
                let thumb = cache.as_ref().and_then(|c| if c.store().has(z.image, preview::store::Kind::Small) { Some(c.store().path(z.image, preview::store::Kind::Small)) } else { c.has(key, small).then(|| c.path(key, small)) });
                Some(rawdev::learn::Candidate { path, day, folder, camera: z.camera.clone().unwrap_or_default(), thumb })
            })
            .collect()
    }

    pub fn offline_developed(&self, file: i64) -> impl FnOnce() -> bool + use<> {
        let job = self.rows.iter().find(|z| z.file == file).map(|z| (self.key(z), preview::large()));
        let cache = self.generator.as_ref().map(|e| e.cache().clone());
        move || match (job, cache) {
            (Some((key, level)), Some(c)) => c.has(key, level) && c.is_developed(key, level),
            _ => false,
        }
    }

    /// Decode the large previews (offline copies) of these images ahead, while paging in the single view: the next
    /// images then appear sharp at once. Only photos with an offline copy; replaces the previous request.
    pub fn prefetch_large(&mut self, images: &[i64]) {
        let large = preview::large();
        let Some(e) = &self.generator else { return };
        let mut jobs = Vec::new();
        for b in images {
            let Some(&i) = self.index.get(b) else { continue };
            let z = &self.rows[i];
            let present = e.cache().holds(z.image, self.key(z), large) || (z.copy.is_none() && preview::has_developed(z.file, large));
            // only offline copies that exist (never decode an original on the NAS just for paging)
            if self.textures.contains_key(&(z.image, large)) || !e.cache().is_protected(self.key(z)) || !present {
                continue;
            }
            jobs.push(self.task(z, large));
        }
        e.ahead(jobs);
    }

    fn large_ready(&mut self, image: i64) -> Option<TextureHandle> {
        self.large_preview(image).map(|(t, _)| t)
    }

    /// Request thumbnails for these images (visible part of the filmstrip).
    pub fn request_thumbnails(&mut self, images: &[i64]) {
        self.clock += 1;
        let mut wanted = Vec::new();
        let mut jobs = Vec::new();
        for b in images {
            let Some(&i) = self.index.get(b) else { continue };
            let z = &self.rows[i];
            let k = (z.image, preview::small());
            if let Some(t) = self.textures.get_mut(&k) {
                t.1 = self.clock;
                if !self.renewed.contains(&z.image) {
                    continue;
                }
            }
            if wanted.contains(&k) {
                continue;
            }
            // a merged photo (HDR) has no file: its developed preview serves the job, as in the grid (before:
            // the filmstrip of Develop showed "DNG" instead of it)
            let merged_preview = z.status as i64 == library::merge::STATUS_VIRTUAL && preview::has_merge_result(z.file);
            if z.status != 0 && !merged_preview && !self.generator.as_ref().is_some_and(|e| e.cache().holds(z.image, self.key(z), k.1)) {
                continue;
            }
            wanted.push(k);
            jobs.push(self.task(z, k.1));
        }
        if !wanted.is_empty() && wanted != self.requested {
            if let Some(e) = &self.generator {
                e.visible(jobs);
            }
            self.requested = wanted;
        }
    }

    /// View folder (⌘O): if it is in the library, its folder source; otherwise a
    /// temporary source with the folder's images (not added to the library).
    /// `active`: activate this image.
    pub(crate) fn folder_is_whole(&self, dir: &std::path::Path) -> bool {
        let target = view_folder_library::dir_key(&dir.to_string_lossy());
        self.folder.iter().any(|o| self.folder_paths.get(&o.id).is_some_and(|p| view_folder_library::dir_key(p) == target))
            && self.db.as_ref().is_some_and(|db| !library::manage::is_partial_dir(db, dir) && !library::folder_model::partly_in(db, dir))
    }

    pub(crate) fn add_whole_from_open(&mut self, ctx: &egui::Context, dir: PathBuf) {
        self.ask_whole_folder(ctx, dir);
    }

    pub fn browse_folder(&mut self, dir: &std::path::Path, active: Option<&std::path::Path>) {
        let target = view_folder_library::dir_key(&dir.to_string_lossy());
        let known = self.folder.iter().find(|o| self.folder_paths.get(&o.id).is_some_and(|p| view_folder_library::dir_key(p) == target)).map(|o| (o.root, o.path.clone()));
        // a partly added folder ("Auswahl zur Bibliothek hinzufügen") is viewed as a folder: its photos in the library
        // with their entries, the others to look through and add later
        let known = known.filter(|_| !self.db.as_ref().is_some_and(|db| library::manage::is_partial_dir(db, dir)));
        match known {
            Some((s, p)) => {
                self.set_source(Source::Folder(s, p));
            }
            None => {
                self.view_open(dir);
                // listed in the background: the file opened becomes active when the rows are there
                let reading = self.view_listing_since().is_some();
                if let Some(t) = self.view_tree.as_mut().filter(|_| reading) {
                    t.want_active = active.map(Path::to_path_buf);
                }
            }
        }
        self.apply_filter();
        if let Some(b) = active.and_then(|a| self.visible_photo_at(a)) {
            self.set_active(b);
        }
        // activate the first image if the active one is not in the list
        if !self.active.is_some_and(|a| self.visible.iter().any(|&i| self.rows[i].image == a)) {
            if let Some(&i) = self.visible.first() {
                let b = self.rows[i].image;
                self.set_active(b);
            }
        }
        // while the listing still runs in the background the counts are those before it (0 for a new folder)
        let listing = if self.view_listing_since().is_some() { " (listing in the background)" } else { "" };
        engine::log(&format!("view folder {}: {} files, {} visible{listing}", dir.display(), self.viewed.as_ref().map_or(0, |a| a.1.len()), self.visible.len()));
    }

    /// The visible photo at path `a` (a stack's camera JPEG also finds its RAW). Compared by [`library::path_key`]:
    /// a viewed row's path is built as `<dir>/` + name, which on Windows mixes `\\` and `/` (GitHub 16: the photo
    /// chosen in the Explorer never matched, the first one became active).
    pub(super) fn visible_photo_at(&self, a: &Path) -> Option<i64> {
        let target = library::path_key(&a.to_string_lossy());
        let same = |z: &Row| same_photo_path(&row_path(&self.folder_paths, z), &target);
        self.visible.iter().map(|&i| &self.rows[i]).find(|z| same(z) || z.sidecar_jpeg.and_then(|j| self.index.get(&j)).is_some_and(|&j| same(&self.rows[j]))).map(|z| z.image)
    }

    /// Swap the rows of "View folder" without re-reading the library (that took half a second
    /// in the foreground for large libraries).
    fn insert_viewed(&mut self, dir: &std::path::Path, rows: Vec<Row>) {
        self.edit_rows(|all| {
            all.retain(|z| z.folder != VIEW_FOLDER);
            all.extend(rows.iter().cloned());
        });
        Arc::make_mut(&mut self.folder_paths).insert(VIEW_FOLDER, format!("{}/", dir.display()));
        self.viewed = Some((dir.to_path_buf(), rows));
        self.view_lib_update();
        // values read before (another folder of the tree and back, a refresh)
        self.view_exif_fill(dir);
        // column filters compute per row → rebuild (selection is kept via the names)
        self.rebuild_facets();
        self.query_for = None;
        self.refilter = true;
    }

    /// At startup: restore the last selected source and active image.
    /// A source that no longer exists (folder, collection or keyword removed in the meantime) falls back to "All photos";
    /// a remembered folder is expanded in the tree so that it can be seen as selected.
    fn restore_source(&mut self) {
        // off in tests (one shared settings file, parallel tests), as `restore_view`: a source another test remembered
        // would hide this test's rows
        if cfg!(test) {
            return;
        }
        match read_source() {
            // checked off the UI thread (at most a short wait): a remembered folder on a stalled NAS must not hang the start
            Some(Source::Browse(p)) if crate::path_check::folder_exists(&p) => self.browse_folder(&p, None),
            Some(Source::Browse(_)) | None => {}
            Some(q) => {
                let q = self.existing_source(q);
                if let Source::Folder(r, p) = &q {
                    let mut part = String::new();
                    for t in p.split('/').filter(|t| !t.is_empty()) {
                        self.open_folders.insert((*r, part.clone()));
                        part.push_str(t);
                        part.push('/');
                    }
                    self.scroll_to_folder = Some((*r, p.clone()));
                }
                if let Source::Collection(id) | Source::Smart(id) = &q {
                    self.open_parents_of(*id);
                }
                self.source = q;
                self.source_changed();
            }
        }
        // the photo only if it still exists in the library (otherwise the grid starts at the top)
        if let Some(b) = library::settings::value("libraryActive").as_i64().filter(|b| self.index.contains_key(b)) {
            self.active = Some(b);
            self.remembered_active = Some(b);
            self.to_active = true;
        }
    }

    /// `q` if it still exists in the library, otherwise "All photos".
    fn existing_source(&self, q: Source) -> Source {
        let exists = match &q {
            Source::Folder(r, p) => self.roots.iter().any(|x| x.id == *r) && (p.is_empty() || self.folder.iter().any(|o| o.root == *r && o.path == *p)),
            Source::Collection(id) | Source::Smart(id) => self.collections.iter().any(|x| x.id == *id),
            Source::Keyword(id) => self.db.as_ref().is_some_and(|db| db.images_with_keyword(*id).is_ok_and(|v| !v.is_empty())),
            _ => true,
        };
        if exists {
            q
        } else {
            engine::log("library: remembered source no longer exists, showing all photos");
            Source::All
        }
    }
}



/// An Apple Photos library exists (checked once per run): only then the empty start offers to connect it.
#[cfg(target_os = "macos")]
fn apple_photos_present() -> bool {
    static PRESENT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PRESENT.get_or_init(|| library::apple_photos::standard().is_some())
}

#[cfg(test)]
mod request_order_tests {
    use super::{request_order, sync_changed_nothing};

    #[test]
    fn still_keeps_top_first_and_scrolling_starts_at_the_leading_edge() {
        let (before, shown, after) = ([0, 1], [2, 3, 4, 5], [6, 7]);
        assert_eq!(request_order(0, &shown, &after, &before), vec![2, 3, 4, 5, 6, 7, 0, 1]);
        assert_eq!(request_order(1, &shown, &after, &before), vec![7, 6, 5, 4, 3, 2, 1, 0]);
        assert_eq!(request_order(-1, &shown, &after, &before), vec![0, 1, 2, 3, 4, 5, 6, 7]);
        // at the ends of the list the rows before or after are missing
        assert_eq!(request_order(1, &shown, &[], &[]), vec![5, 4, 3, 2]);
    }

    #[test]
    fn sync_with_only_state_changes_reloads() {
        let quiet = serde_json::json!({"kind": "sync", "sync": {"newly_added": 0, "missing": 0, "status_changed": 0}});
        assert!(sync_changed_nothing(&quiet, 0));
        // network drive back: "not reachable" → present, nothing added or missing – the views must reload
        let back = serde_json::json!({"kind": "sync", "sync": {"newly_added": 0, "missing": 0, "status_changed": 2}});
        assert!(!sync_changed_nothing(&back, 0));
        // missing count differs from the shown one
        assert!(!sync_changed_nothing(&quiet, 3));
    }
}

#[cfg(test)]
mod media_library_tests {
    use super::*;

    /// Three root folders inside each other: the outermost counts the photos of all three, whatever
    /// the order of the root folders in the list.
    #[test]
    fn nested_root_counts_do_not_depend_on_order() {
        let ctx = egui::Context::default();
        let root = |id: i64, path: &str| library::db::Root { id, path: path.into(), name: path.into(), origin: "lightroom".into() };
        let all = [root(1, "/x/"), root(2, "/x/b/"), root(3, "/x/b/c/")];
        for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0], [0, 2, 1]] {
            let mut b = LibraryView::new(&ctx);
            b.nodes.clear();
            b.roots = order.iter().map(|&i| all[i].clone()).collect();
            let mut pos = HashMap::new();
            for (i, (id, count)) in [(1i64, 1usize), (2, 2), (3, 4)].into_iter().enumerate() {
                b.nodes.push(Node { root: id, path: String::new(), name: String::new(), count, ..Default::default() });
                pos.insert((id, String::new()), i);
            }
            let nested = b.nest_roots(&mut pos);
            assert_eq!(nested, HashSet::from([2, 3]), "{order:?}");
            assert_eq!((b.nodes[0].count, b.nodes[1].count, b.nodes[2].count), (7, 6, 4), "{order:?}");
        }
    }

    /// Inject the scan result and exercise the real folder row without starting a background scan.
    #[test]
    fn disk_only_parent_click_opens_recursive_browse() {
        let _lock = crate::ui_test::app_lock();
        let base = sysdirs::temp_dir().join(format!("graineo-disk-parent-{}", sysdirs::process::id()));
        for name in ["a/b/x.png", "a/c/y.png"] {
            let path = base.join(name);
            sysdirs::vfs::create_dir_all(path.parent().unwrap()).unwrap();
            image::RgbImage::from_pixel(8, 8, image::Rgb([30, 60, 90])).save(path).unwrap();
        }
        library::settings::set(super::view_folder_tree::SUBFOLDERS_KEY, serde_json::json!(true));
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        let root_path = format!("{}/", base.display());
        let root = library::db::Root { id: 1, path: root_path.clone(), name: "root".into(), origin: "lightroom".into() };
        b.nodes = vec![Node { root: 1, ..Default::default() }];
        b.root_rows = vec![(root, 0)];
        let scan = |rel: &str| library::not_in_catalog::Entry { root: 1, root_path: root_path.clone(), rel: rel.into(), count: 1, bytes: 0, formats: vec![], reason: library::not_in_catalog::Reason::LightroomRoot, hint: None, known: 0 };
        b.not_in_catalog.copy = vec![scan("a/b/"), scan("a/c/")];
        b.not_in_catalog_in_tree();
        let index = b.nodes.iter().position(|node| node.path == "a/").unwrap();
        assert_eq!(b.nodes[index].disk, None);
        let frame = |b: &mut LibraryView, time, events| {
            let input = egui::RawInput { time: Some(time), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 400.0))), events, ..Default::default() };
            crate::ui_test::run(&ctx, input, |ui| { egui::CentralPanel::default().show(ui, |ui| b.folder_node(ui, index, 0, false)); });
        };
        let click = |b: &mut LibraryView, time: f64| {
            frame(b, time, vec![]);
            let r = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique(("test-folder-row", 1_i64, "a/")))).unwrap();
            let pos = egui::pos2(r.left() + 55.0, r.center().y);
            let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(b, time + 0.1, vec![egui::Event::PointerMoved(pos), press(true)]);
            frame(b, time + 0.2, vec![press(false)]);
        };
        click(&mut b, 1.0);
        assert_eq!(b.viewed_folder(), Some(base.join("a").as_path()));
        assert_eq!(b.visible.len(), 2);
        b.show_source(Source::All);
        image::RgbImage::from_pixel(8, 8, image::Rgb([70, 40, 20])).save(base.join("a/own.png")).unwrap();
        b.nodes[index].disk = Some(1);
        b.not_in_catalog.copy.push(scan("a/"));
        click(&mut b, 3.0);
        assert_eq!(b.viewed_folder(), Some(base.join("a").as_path()));
        assert_eq!(b.visible.len(), 3);
    }

    #[test]
    fn arrow_extension_keeps_main_photo_and_steps_from_head() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-selection-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..6 {
            image::RgbImage::from_pixel(24, 16, image::Rgb([60, 100, 80])).save(dir.join(format!("image-{i}.png"))).unwrap();
        }
        let ctx = egui::Context::default();
        let mut library = LibraryView::new(&ctx);
        library.browse_folder(&dir, None);
        let ids: Vec<_> = library.visible.iter().map(|&i| library.rows[i].image).collect();
        library.active = Some(ids[2]);
        library.nothing_selected = false;
        library.selection.clear();
        library.extend_external(1);
        library.extend_external(1);
        assert_eq!(library.active, Some(ids[2]));
        assert_eq!(library.selected_ids(), ids[2..=4].iter().copied().collect());
        assert_eq!(library.sel_ext.as_ref().map(|e| e.head), Some(ids[4]));
        library.extend_external(-1);
        assert_eq!(library.active, Some(ids[2]));
        assert_eq!(library.selected_ids(), ids[2..=3].iter().copied().collect());
        library.step_external(1);
        assert_eq!(library.active, Some(ids[4]));
        assert_eq!(library.selected_ids(), HashSet::from([ids[4]]));
        assert!(library.sel_ext.is_none());
        library.click(ids[1], false, true);
        assert_eq!(library.active, Some(ids[4]));
        assert_eq!(library.selected_ids(), ids[1..=4].iter().copied().collect());
    }

    #[test]
    fn shift_drag_on_a_photo_adds_to_selection() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-band-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..3 {
            image::RgbImage::from_pixel(24, 16, image::Rgb([60, 100, 80])).save(dir.join(format!("image-{i}.png"))).unwrap();
        }
        let ctx = egui::Context::default();
        let mut library = LibraryView::new(&ctx);
        library.browse_folder(&dir, None);
        let ids: Vec<_> = library.visible.iter().map(|&i| library.rows[i].image).collect();
        assert_eq!(ids.len(), 3);
        library.active = Some(ids[2]);
        library.nothing_selected = false;
        library.selection.clear();
        let geometry = crate::library_select::GridGeometry { columns: 4, rows: std::rc::Rc::new(crate::grid_rows::RowTable::for_list(3, None, 4, 100.0, 100.0)), cell: 100.0, cell_h: 100.0 };
        let view = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let shift = egui::Modifiers { shift: true, ..Default::default() };
        let mut frame = |time, mut events: Vec<egui::Event>, modifiers| {
            events.insert(0, egui::Event::ModifiersChanged(modifiers));
            let input = egui::RawInput { time: Some(time), screen_rect: Some(view), events, ..Default::default() };
            let _ = crate::ui_test::run(&ctx, input, |ui| { library.band_update(ui, view, geometry.clone()); });
        };
        let start = egui::pos2(10.0, 50.0);
        let end = egui::pos2(190.0, 70.0);
        frame(0.0, vec![egui::Event::PointerMoved(start)], shift);
        frame(0.1, vec![egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: shift }], shift);
        frame(0.2, vec![egui::Event::PointerMoved(end)], shift);
        frame(0.3, vec![egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: shift }], shift);
        drop(frame);
        assert_eq!(library.active, Some(ids[2]));
        assert_eq!(library.selected_ids(), ids.iter().copied().collect());
        let input = egui::RawInput {
            time: Some(0.5), screen_rect: Some(view),
            events: vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE), egui::Event::PointerMoved(start), egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }],
            ..Default::default()
        };
        let _ = crate::ui_test::run(&ctx, input, |ui| { library.band_update(ui, view, geometry.clone()); });
        assert!(library.band.is_none(), "ordinary drag on a photo stays available for drag and drop");
    }

    #[test]
    fn grid_shift_drag_selects_and_plain_drag_keeps_payload() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-drag-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..3 {
            image::RgbImage::from_pixel(24, 16, image::Rgb([60, 100, 80])).save(dir.join(format!("image-{i}.png"))).unwrap();
        }
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut library = LibraryView::new(&ctx);
        library.browse_folder(&dir, None);
        library.centre_width = 580.0;
        library.cell_size = 140.0;
        let ids: Vec<_> = library.visible.iter().map(|&i| library.rows[i].image).collect();
        library.active = Some(ids[2]);
        library.nothing_selected = false;
        library.selection.clear();
        let tex = ctx.load_texture("drag-test", egui::ColorImage::filled([24, 16], Color32::GRAY), Default::default());
        let file = library.rows[library.visible[0]].file;
        library.textures.insert((file, preview::small()), (tex.clone(), 0));
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let mut frame = |time, events| {
            let input = egui::RawInput { time: Some(time), screen_rect: Some(screen), events, ..Default::default() };
            let mut actions = Vec::new();
            crate::ui_test::run(&ctx, input, |root| { egui::CentralPanel::default().show(root, |ui| library.raster(ui, &mut actions)); })
        };
        let output = frame(0.0, vec![]);
        let rect = output.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Mesh(m) if m.texture_id == tex.id() => Some(egui::Rect::from_min_max(
                egui::pos2(m.vertices.iter().map(|v| v.pos.x).fold(f32::INFINITY, f32::min), m.vertices.iter().map(|v| v.pos.y).fold(f32::INFINITY, f32::min)),
                egui::pos2(m.vertices.iter().map(|v| v.pos.x).fold(f32::NEG_INFINITY, f32::max), m.vertices.iter().map(|v| v.pos.y).fold(f32::NEG_INFINITY, f32::max)),
            )),
            _ => None,
        }).expect("first synthetic photo is visible");
        let start = rect.center();
        let end = start + egui::vec2(145.0, 12.0);
        let shift = egui::Modifiers { shift: true, ..Default::default() };
        frame(0.1, vec![egui::Event::ModifiersChanged(shift), egui::Event::PointerMoved(start)]);
        frame(0.2, vec![egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: shift }]);
        frame(0.3, vec![egui::Event::PointerMoved(end)]);
        assert!(!egui::DragAndDrop::has_any_payload(&ctx), "Shift drag must not start photo drag and drop");
        frame(0.4, vec![egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: shift }]);
        frame(0.5, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE), egui::Event::PointerMoved(start)]);
        frame(0.6, vec![egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }]);
        frame(0.7, vec![egui::Event::PointerMoved(end)]);
        assert!(egui::DragAndDrop::has_payload_of_type::<PhotoDrag>(&ctx), "plain drag must keep photo drag and drop");
        frame(0.8, vec![egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }]);
        drop(frame);
        assert_eq!(library.active, Some(ids[2]));
        assert_eq!(library.selected_ids(), ids.into_iter().collect());
    }

    #[test]
    fn grid_return_and_clickable_header() {
        assert!(
            crate::test_data_guard::own_data(),
            "UI tests need their own data folder"
        );
        let dir = sysdirs::temp_dir().join(format!("graineo-grid-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..12 {
            image::RgbImage::from_pixel(24, 16, image::Rgb([60, 100, 80]))
                .save(dir.join(format!("image-{i:02}.png")))
                .unwrap();
        }
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut b = LibraryView::new(&ctx);
        b.browse_folder(&dir, None);
        let ids: Vec<_> = b.visible.iter().map(|&i| b.rows[i].image).collect();
        assert_eq!(ids.len(), 12);
        b.active = Some(ids[3]);
        b.selection = HashSet::from([ids[2], ids[3]]);
        b.grid_y = 310.0;
        b.remember_grid();
        // paged on in single-image view: the photo last shown stays active, the grid scrolls there
        b.set_active(ids[5]);
        b.grid_y = 0.0;
        b.restore_grid();
        assert_eq!(b.active, Some(ids[5]));
        assert!(b.selection.is_empty());
        assert_eq!(b.grid_back_y, None);
        assert!(b.to_active);
        // stayed on the same photo: selection and scroll position from back then
        b.active = Some(ids[3]);
        b.selection = HashSet::from([ids[2], ids[3]]);
        b.grid_y = 310.0;
        b.remember_grid();
        b.grid_y = 0.0;
        b.restore_grid();
        assert_eq!(b.active, Some(ids[3]));
        assert_eq!(b.selection, HashSet::from([ids[2], ids[3]]));
        assert_eq!(b.grid_back_y, Some(310.0));
        // the active photo must be in view afterwards: the check stays on (only applies if it isn't visible)
        assert!(b.to_active);
        b.remember_grid();
        b.source = Source::Quick;
        b.active = Some(ids[0]);
        b.restore_grid();
        assert_eq!(
            b.active,
            Some(ids[0]),
            "Neue Quelle darf nicht überschrieben werden"
        );
        b.source = Source::Browse(dir.clone());
        b.selection.clear();
        b.grid_y = 0.0;
        b.grid_back_y = Some(0.0);
        // A real texture makes it testable that the icons lie fully above the photo.
        let texture = ctx.load_texture(
            "synthetic-grid-photo",
            egui::ColorImage::filled([24, 16], crate::lr::gray(150)),
            Default::default(),
        );
        let ti = b.visible[0];
        let file = b.rows[ti].file;
        b.textures
            .insert((file, preview::small()), (texture.clone(), 0));
        b.quick.insert(ids[0]);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 440.0));
        let mut run = |time, events| {
            let mut actions = Vec::new();
            let out = crate::ui_test::run(&ctx,
                egui::RawInput {
                    screen_rect: Some(rect),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| b.raster(ui, &mut actions));
                },
            );
            (out, actions)
        };
        let (frame, _) = run(0.0, vec![]);
        let circle = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Circle(c) if c.radius == 6.0 => Some(c.center),
                _ => None,
            })
            .unwrap();
        let photo_top = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(m) if m.texture_id == texture.id() => Some(
                    m.vertices
                        .iter()
                        .map(|v| v.pos.y)
                        .fold(f32::INFINITY, f32::min),
                ),
                _ => None,
            })
            .unwrap();
        assert!(
            circle.y + 10.0 < photo_top,
            "quick collection must not lie on the photo"
        );
        let event = |pressed| egui::Event::PointerButton {
            pos: circle,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        run(1.0, vec![egui::Event::PointerMoved(circle), event(true)]);
        let (_, a) = run(1.02, vec![event(false)]);
        assert!(a
            .iter()
            .all(|a| !matches!(a, Action::Develop | Action::Selection)));
        run(1.1, vec![event(true)]);
        let (_, a) = run(1.12, vec![event(false)]);
        assert!(
            a.iter()
                .all(|a| !matches!(a, Action::Develop | Action::Selection)),
            "double-click on the circle must not open the photo"
        );
        drop(run);
        assert!(
            b.quick.contains(&ids[0]),
            "two clicks toggle off and on again"
        );
        // After viewing another image, the real ScrollArea returns so that the active photo is in view.
        b.active = Some(ids[ids.len() - 1]);
        b.grid_y = 250.0;
        b.remember_grid();
        b.grid_y = 0.0;
        b.restore_grid();
        let _ = crate::ui_test::run(&ctx,
            egui::RawInput {
                screen_rect: Some(rect),
                time: Some(2.0),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| b.raster(ui, &mut Vec::new()));
            },
        );
        // the last photo lies below the remembered viewport: the grid keeps scrolling to it instead of stopping at 250 (3:2 cells since 1.7: the end of the grid is near 300)
        assert!(b.grid_y > 250.0, "raster_y = {}", b.grid_y);
        // If the active photo is not in view at the remembered position (the grid has changed),
        // the grid scrolls to it instead of staying at the wrong place.
        b.active = Some(ids[0]);
        b.remember_grid();
        b.grid_y = 0.0;
        b.restore_grid();
        let _ = crate::ui_test::run(&ctx,
            egui::RawInput {
                screen_rect: Some(rect),
                time: Some(3.0),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| b.raster(ui, &mut Vec::new()));
            },
        );
        assert!(b.grid_y < 310.0 - 1.0, "active photo must be in view, raster_y = {}", b.grid_y);
        // Back from single image view while the grid layout changes (other column count in the first
        // frame): the photo opened stays at the same height on screen instead of the grid jumping.
        let frame = |b: &mut LibraryView, t: f64| {
            let _ = crate::ui_test::run(&ctx,
                egui::RawInput { screen_rect: Some(rect), time: Some(t), ..Default::default() },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| b.raster(ui, &mut Vec::new()));
                },
            );
        };
        b.cell_size = 180.0;
        b.active = Some(ids[6]);
        b.grid_back_y = Some(300.0);
        frame(&mut b, 4.0);
        let (cell, columns) = (b.grid_cell, b.columns);
        let dy = (6 / columns) as f32 * cell - b.grid_y;
        b.remember_grid();
        b.cell_size = 250.0; // two columns (with the scroll band 290 left only one)
        b.restore_grid();
        assert!(!b.to_active, "anchor instead of scrolling to the photo");
        for k in 0..6 {
            frame(&mut b, 5.0 + k as f64 * 0.05);
        }
        let row_y = (6 / b.columns) as f32 * b.grid_cell;
        assert_ne!(b.columns, columns, "test needs a changed column count");
        assert!((row_y - b.grid_y - dy).abs() < 1.0 || b.grid_y == 0.0 && row_y < dy + 1.0, "photo moved on screen: before {dy}, now {} (grid_y {}, pitch {}, columns {} -> {})", row_y - b.grid_y, b.grid_y, b.grid_cell, columns, b.columns);
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }

    /// User report (1.3.2): a short collection in the grid, a photo opened, "All photos" chosen, back to the grid: the
    /// grid must show the active photo at once and stay there. Before, the jump went past the end of the old (short)
    /// content, egui's rubber band pulled it back with a huge velocity, and the grid then coasted for seconds to some
    /// unrelated place.
    #[test]
    fn list_switch_lands_on_the_active_photo_and_stays() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-list-jump-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..600 {
            image::RgbImage::from_pixel(8, 6, image::Rgb([60, 100, 80])).save(dir.join(format!("p-{i:04}.png"))).unwrap();
        }
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut b = LibraryView::new(&ctx);
        b.browse_folder(&dir, None);
        b.centre_width = 580.0;
        b.cell_size = 140.0;
        let all = b.visible.clone();
        assert_eq!(all.len(), 600);
        let ids: Vec<i64> = all.iter().map(|&i| b.rows[i].image).collect();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 440.0));
        let mut time = 0.0;
        let mut frame = |b: &mut LibraryView| {
            time += 1.0 / 60.0;
            let _ = crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(rect), time: Some(time), ..Default::default() }, |root| {
                egui::CentralPanel::default().show(root, |ui| b.raster(ui, &mut Vec::new()));
            });
        };
        // "collection": the first 40 photos (taller than the view), the 21st active
        b.source = Source::Quick;
        b.visible = all[..40].to_vec();
        b.active = Some(ids[20]);
        for _ in 0..5 {
            frame(&mut b);
        }
        // single image view, "All photos" there, back to the grid with the photo at position 400
        b.remember_grid();
        b.set_source(Source::Browse(dir.clone()));
        b.visible = all.clone();
        b.refilter = false;
        b.set_active(ids[400]);
        b.restore_grid();
        let mut ys = Vec::new();
        for _ in 0..200 {
            frame(&mut b);
            ys.push(b.grid_y);
        }
        eprintln!("grid_y after the switch (every 0.25 s): {:?}", ys.iter().step_by(15).map(|y| y.round()).collect::<Vec<_>>());
        let top = (400 / b.columns) as f32 * b.grid_cell;
        let view_h = b.grid_view_h;
        assert!(crate::grid_jump::in_view(top, b.grid_cell - 2.0, b.grid_y, view_h + 2.0, 0.0), "active photo not in view: row top {top}, grid_y {}, view {view_h}", b.grid_y);
        // no coasting: from the third frame on the position never changes
        let settled = ys[2];
        let drift = ys[2..].iter().map(|y| (y - settled).abs()).fold(0.0, f32::max);
        assert!(drift < 1.0, "grid kept moving after the jump by up to {drift} pt (positions {:?} … {:?})", &ys[..12], &ys[ys.len() - 3..]);
        // the same in the grid itself: a list change goes to the start and stays there
        b.set_source(Source::Quick);
        b.visible = all[..40].to_vec();
        b.refilter = false;
        let mut ys = Vec::new();
        for _ in 0..60 {
            frame(&mut b);
            ys.push(b.grid_y);
        }
        assert!(ys.iter().all(|&y| y == 0.0), "list change in the grid must stay at the start: {:?}", &ys[..10]);
        sysdirs::vfs::remove_dir_all(dir).unwrap();
    }
}

/// Files whose capture time "Edit capture time …" changes for these images: once per file (virtual copies share
/// the capture time), and with RAW+JPEG stacks also the stacked camera JPEG (as with the rating), so that the pair
/// keeps the same time. Returns the files and the number of photos (stacked JPEGs not counted).
fn capture_time_files<'a>(target: &[i64], row: impl Fn(i64) -> Option<&'a Row>, stack: bool) -> (Vec<i64>, usize) {
    let mut files: Vec<i64> = Vec::new();
    let mut extra: Vec<i64> = Vec::new();
    for &b in target {
        let Some(z) = row(b) else { continue };
        if !files.contains(&z.file) {
            files.push(z.file);
        }
        if stack {
            if let Some(j) = z.sidecar_jpeg.and_then(&row) {
                extra.push(j.file);
            }
        }
    }
    let photos = files.len();
    for f in extra {
        if !files.contains(&f) {
            files.push(f);
        }
    }
    (files, photos)
}

#[cfg(test)]
mod date_tests {
    #[test]
    fn count_line_follows_the_kind_filter() {
        assert_eq!(super::count_words(0).0, "Alle Fotos");
        assert_eq!(super::count_words(1).0, "Alle Videos");
        assert_eq!(super::count_words(2).0, "Alle Medien");
        assert_eq!(super::count_words(9).0, "Alle Fotos");
    }

    use super::*;

    #[test]
    fn weekday_and_month() {
        assert_eq!(tag_name("2024-05-05"), "So 5.");
        assert_eq!(tag_name("2026-11-01"), "So 1.");
        assert_eq!(tag_name("2000-02-29"), "Di 29.");
        assert_eq!(month_name("2026-09"), "September");
        assert_eq!(month_name("2026-13"), "2026-13");
    }

    fn row(image: i64, capture: Option<&str>, name: &str, copy: Option<&str>) -> Row {
        Row {
            image,
            file: image,
            folder: 1,
            name: name.into(),
            format: "JPG".into(),
            copy: copy.map(Into::into),
            stars: 0,
            flag: 0,
            label: 0,
            status: 0,
            camera: None,
            capture: capture.map(Into::into),
            capture_detail: Default::default(),
            run: None,
            size: None,
            mtime: None,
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
            geo: None,
        }
    }

    /// The jump bar's lane narrows the grid by its width and replaces the scroll bar's band; without it the grid
    /// keeps the whole width (rows fit) or loses only the band.
    #[test]
    fn grid_width_with_and_without_the_lane() {
        use crate::grid_jump_bar::LANE_W;
        for full in [1000.0f32, 1512.0, 700.0] {
            assert_eq!(grid_width(full, false, true), full);
            assert_eq!(grid_width(full, false, false), full - lr::SCROLL_BAND);
            assert_eq!(grid_width(full, true, false), full - LANE_W);
            // columns as the grid counts them, cell 180
            let cols = |w: f32| ((w / 180.0).floor() as usize).max(1);
            assert!(cols(grid_width(full, true, false)) <= cols(full));
        }
        // 1000 wide with the info panel open (centre ≈ 560): one column less only where the lane tips it over
        assert_eq!(((grid_width(560.0, true, false) / 180.0).floor() as usize), 2);
        assert_eq!(grid_width(10.0, true, false), 1.0, "never zero");
    }

    /// Photos added in place get their capture time only with the preview (written later, in one batch): the grid
    /// sorts again, and the groups of the jump bar and the dividers follow (test-build report: 82 photos stayed
    /// "Ohne Datum" and in name order).
    #[test]
    fn capture_times_from_previews_regroup_the_grid() {
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        let rows: Vec<Row> = (1..=4).map(|i| { let mut z = row(i, None, &format!("p{i}.jpg"), None); z.file = 10 + i; z }).collect();
        b.rows = Arc::new(rows);
        b.index = b.rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
        b.sort_order = SortOrder::CaptureTime;
        b.apply_filter();
        let names = |b: &LibraryView| b.visible.iter().map(|&i| b.rows[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&b), ["p1.jpg", "p2.jpg", "p3.jpg", "p4.jpg"]);
        b.refresh_groups();
        let gen0 = b.visible_gen;
        assert_eq!(b.jump_bar.groups(gen0).map(|g| g.len()), Some(1), "all without date");
        // the batch arrives: two photos of 2024-03, one of 2023-11, one still without
        b.adopt_capture_times(&[(11, "2023-11-02T10:00:00".into()), (13, "2024-03-05T10:00:00".into()), (14, "2024-03-01T10:00:00".into())]);
        assert!(b.refilter);
        b.apply_filter();
        assert!(b.visible_gen > gen0);
        assert_eq!(names(&b), ["p3.jpg", "p4.jpg", "p1.jpg", "p2.jpg"]);
        b.refresh_groups();
        let g = b.jump_bar.groups(b.visible_gen).unwrap();
        use crate::grid_groups::GroupKey::Month;
        assert_eq!(g.iter().map(|g| (g.key.clone(), g.count)).collect::<Vec<_>>(), vec![(Month(Some((2024, 3))), 2), (Month(Some((2023, 11))), 1), (Month(None), 1)]);
        let t = b.grid_rows_now();
        assert_eq!(t.header(0), Some(0), "dividers follow the new groups");
        // the same batch again: nothing to take over, no new list
        b.refilter = false;
        b.adopt_capture_times(&[(11, "2023-11-02T10:00:00".into())]);
        assert!(!b.refilter);
    }

    /// A viewed folder shows "Dateiname" until an order is chosen: the grid follows the menu, also when the previews
    /// bring capture times (the stored order may be "Aufnahme").
    #[test]
    fn viewed_folder_stays_in_name_order_when_times_arrive() {
        let dir = std::env::temp_dir().join(format!("graineo-view-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["a.png", "b.png", "c.png"] {
            image::RgbImage::from_pixel(8, 8, image::Rgb([90, 90, 90])).save(dir.join(n)).unwrap();
        }
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        b.sort_order = SortOrder::CaptureTime;
        b.browse_folder(&dir, None);
        b.view_sort_chosen = false;
        b.apply_filter();
        let names = |b: &LibraryView| b.visible.iter().map(|&i| b.rows[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(b.sort_shown(), SortOrder::Name);
        assert_eq!(names(&b), ["a.png", "b.png", "c.png"]);
        let files: Vec<i64> = b.visible.iter().map(|&i| b.rows[i].file).collect();
        b.refilter = false;
        b.adopt_capture_times(&[(files[0], "2020-01-01T10:00:00".into()), (files[2], "2025-01-01T10:00:00".into())]);
        assert!(!b.refilter);
        b.apply_filter();
        assert_eq!(names(&b), ["a.png", "b.png", "c.png"], "still by name, as the menu says");
        assert!(!b.jump_bar_applies());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Sorted by file name (also a viewed folder before an order is chosen): times arriving later change nothing in
    /// the order (test build 1.11.0-test.2: the grid re-sorted itself by capture time and jumped).
    #[test]
    fn capture_times_keep_another_order() {
        let ctx = egui::Context::default();
        let mut b = LibraryView::new(&ctx);
        let rows: Vec<Row> = (1..=3).map(|i| { let mut z = row(i, None, &format!("p{i}.jpg"), None); z.file = 10 + i; z }).collect();
        b.rows = Arc::new(rows);
        b.index = b.rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
        b.sort_order = SortOrder::Name;
        b.apply_filter();
        b.refilter = false;
        b.adopt_capture_times(&[(13, "2024-03-05T10:00:00".into()), (11, "2020-01-01T10:00:00".into())]);
        assert!(!b.refilter, "no new order");
        assert_eq!(b.rows[2].capture.as_deref(), Some("2024-03-05T10:00:00"), "the rows still learn the time");
        b.apply_filter();
        assert_eq!(b.visible.iter().map(|&i| b.rows[i].name.as_str()).collect::<Vec<_>>(), ["p1.jpg", "p2.jpg", "p3.jpg"]);
    }

    /// "Edit capture time …" on a RAW of a RAW+JPEG stack also corrects the stacked camera JPEG (as the rating does);
    /// without stacks, or for a virtual copy, only the photo's own file.
    #[test]
    fn capture_time_takes_the_stacked_jpeg_along() {
        let mut raw = row(1, Some("2024-01-01T10:00:00"), "A.CR3", None);
        raw.sidecar_jpeg = Some(2);
        let mut jpeg = row(2, Some("2024-01-01T10:00:00"), "A.JPG", None);
        jpeg.jpeg_for = Some(1);
        let mut copy = row(3, Some("2024-01-01T10:00:00"), "A.CR3", Some("Kopie 1"));
        copy.file = 1;
        copy.sidecar_jpeg = Some(2);
        let other = row(4, None, "B.JPG", None);
        let rows = [raw, jpeg, copy, other];
        let find = |b: i64| rows.iter().find(|z| z.image == b);
        assert_eq!(capture_time_files(&[1], find, true), (vec![1, 2], 1));
        assert_eq!(capture_time_files(&[1], find, false), (vec![1], 1));
        // original and virtual copy share the file: once each, still one photo
        assert_eq!(capture_time_files(&[1, 3, 4], find, true), (vec![1, 4, 2], 2));
    }

    /// The linear "newest first" gives the same order as sorting.
    #[test]
    fn newest_first_like_sorting() {
        let (a, b, c) = (Some("2024-01-01T10:00:00"), Some("2024-01-01T10:00:00"), Some("2025-03-02T08:00:00"));
        let mut rows = vec![
            row(1, a, "A.JPG", None),
            row(2, b, "B.JPG", None),
            row(3, b, "B.JPG", Some("Kopie 1")),
            row(4, c, "C.JPG", None),
            row(5, None, "X.JPG", None),
            row(6, None, "Y.JPG", Some("K")),
        ];
        rows[1].capture_detail.nanos = Some(200_000_000);
        rows[2].capture_detail.nanos = Some(200_000_000);
        rows.push(row(7, b, "0.JPG", None));
        rows.last_mut().unwrap().capture_detail.nanos = Some(900_000_000);
        rows.sort_by(|a, b| a.cmp_capture(b).then_with(|| a.name.cmp(&b.name)).then_with(|| a.copy.cmp(&b.copy)));
        assert_eq!(rows.iter().map(|r| r.image).collect::<Vec<_>>(), [1, 2, 3, 7, 4, 5, 6], "the fraction before the name");
        let sorted = |v: &[usize]| {
            let mut v = v.to_vec();
            v.sort_by(|&x, &y| rows[x].cmp_newest_first(&rows[y]));
            v
        };
        for v in [vec![0, 1, 2, 3, 4, 5, 6], vec![1, 2, 4], vec![0, 3], vec![5], vec![]] {
            assert_eq!(newest_first(&rows, &v), Some(sorted(&v)), "{v:?}");
        }
        assert_eq!(newest_first(&rows, &[3, 0]), None);
    }
}

/// 'YYYY-MM-DDThh:mm:ss' → 'DD.MM.YYYY hh:mm:ss'
fn time_display(t: &str) -> String {
    match (t.get(0..4), t.get(5..7), t.get(8..10), t.get(11..19)) {
        (Some(j), Some(m), Some(d), Some(z)) => format!("{d}.{m}.{j} {z}"),
        _ => t.to_string(),
    }
}

/// Input 'DD.MM.YYYY hh:mm[:ss]' (or 'YYYY-MM-DD hh:mm:ss') → 'YYYY-MM-DDThh:mm:ss'
fn time_input(t: &str) -> Option<String> {
    let t = t.trim();
    let (capture_date, clock) = t.split_once(' ').map(|(a, b)| (a.trim(), b.trim())).unwrap_or((t, "00:00:00"));
    let clock = if clock.matches(':').count() == 1 { format!("{clock}:00") } else { clock.to_string() };
    let parts: Vec<&str> = clock.split(':').collect();
    let clock = if parts.len() == 3 { format!("{:0>2}:{:0>2}:{:0>2}", parts[0], parts[1], parts[2]) } else { return None };
    let iso = if capture_date.contains('.') {
        let d: Vec<&str> = capture_date.split('.').collect();
        if d.len() != 3 {
            return None;
        }
        format!("{:0>4}-{:0>2}-{:0>2}T{clock}", d[2], d[1], d[0])
    } else {
        format!("{capture_date}T{clock}")
    };
    library::time_correction::seconds(&iso).map(library::time_correction::text)
}

/// Difference in seconds between the time of the active photo and the entered one.
fn time_offset(reference: Option<&str>, input: &str) -> Option<i64> {
    let old = library::time_correction::seconds(reference?)?;
    let new = library::time_correction::seconds(&time_input(input)?)?;
    Some(new - old)
}

/// "+1 Tag 2 h 5 min 3 s"
fn offset_text(d: i64) -> String {
    let sign = if d < 0 { "−" } else { "+" };
    let a = d.unsigned_abs();
    let (t, h, m, s) = (a / 86_400, a % 86_400 / 3600, a % 3600 / 60, a % 60);
    let mut v = Vec::new();
    if t > 0 {
        v.push(crate::trf!("{t} {e}", t = t, e = if t == 1 { crate::tr("Tag") } else { crate::tr("Tage") }));
    }
    if h > 0 {
        v.push(format!("{h} h"));
    }
    if m > 0 {
        v.push(format!("{m} min"));
    }
    if s > 0 || v.is_empty() {
        v.push(format!("{s} s"));
    }
    format!("{sign}{}", v.join(" "))
}

/// Status text at the start of a background run (before its first report).
/// Set by the search thread when the model download failed; the UI thread then opens the dialog again.
static FACE_DOWNLOAD_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn report_start(status: &Arc<Mutex<String>>, ctx: &egui::Context, search: bool) {
    *status.lock().unwrap_or_else(|e| e.into_inner()) = if search { "Gesichter werden gesucht …" } else { "Namensvorschläge werden aktualisiert …" }.to_string();
    ctx.request_repaint();
}

#[cfg(test)]
mod completion_tests {
    use super::*;

    /// A capture time completed from the preview generation regroups the series (GX7 bracket split 20.11.2026);
    /// sizes or a camera alone do not.
    #[test]
    fn a_completed_capture_time_pokes_the_series() {
        let meta = |capture: Option<&str>| preview::Meta { width: Some(4592), height: Some(3448), capture: capture.map(str::to_string), camera: Some("Panasonic DMC-GX7".into()) };
        assert!(!completes_capture_times(&[(1, meta(None)), (2, meta(None))]));
        assert!(completes_capture_times(&[(1, meta(None)), (3, meta(Some("2017-11-24T08:41:29")))]));
        assert!(!completes_capture_times(&[]));
    }
}

/// The left part of the bottom bar of a special view (1.7): the place in `TEXT_STRONG`, the count dimmed, both cut short.
pub(crate) fn special_bar_text(ui: &mut egui::Ui, place: &str, count: &str) {
    let font = egui::FontId::proportional(lr::UI_SIZE);
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.add_space(8.0);
    let room = ui.available_width() - 8.0;
    let place_w = ui.painter().layout_no_wrap(place.to_string(), font.clone(), lr::TEXT_STRONG()).size().x;
    let place_room = place_w.min(room * 0.5).max(0.0) + 1.0;
    ui.allocate_ui_with_layout(egui::vec2(place_room, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add(egui::Label::new(egui::RichText::new(place).font(font.clone()).color(lr::TEXT_STRONG())).truncate());
    });
    let rest = room - place_room - 12.0;
    if rest > 20.0 && !count.is_empty() {
        ui.add_space(12.0);
        ui.allocate_ui_with_layout(egui::vec2(rest, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let r = ui.add(egui::Label::new(egui::RichText::new(count).font(font.clone()).color(lr::TEXT_DIM())).truncate());
            lr::hover_tip(ui, &r, count);
        });
    }
}

#[cfg(test)]
mod vector_round_tests {
    #[test]
    fn siglip_alone_still_gets_the_vector_round() {
        assert!(super::vector_round_needed(false, false, true), "only SigLIP installed: new photos must be read in");
        assert!(super::vector_round_needed(true, false, false));
        assert!(super::vector_round_needed(false, true, false));
        assert!(!super::vector_round_needed(false, false, false));
    }
}


/// Which metadata rows of a multiple selection show "‹verschieden›" (`LibraryView::meta_differing`).
#[derive(Clone, Debug, Default)]
pub(crate) struct MetaComparison {
    /// more than one photo compared (one photo: nothing differs)
    multiple: bool,
    /// rows every compared photo has
    common: HashSet<&'static str>,
    /// rows whose values differ between the photos that have them
    differing: HashSet<&'static str>,
}

impl MetaComparison {
    /// Does this row (label) show "‹verschieden›"?
    pub(crate) fn contains(&self, label: &str) -> bool {
        self.multiple && (self.differing.contains(label) || !self.common.contains(label))
    }
}

#[cfg(test)]
mod open_path_tests {
    use super::same_photo_path;

    /// GitHub 16: "View with graineo" from the Windows Explorer hands over `C:\Fotos\R\IMG_1.JPG`; the viewed row's
    /// path is `C:\Fotos\R/` + `IMG_1.JPG`. Both must name the same photo, others not.
    #[test]
    fn mixed_separators_match() {
        let target = library::path_key(r"C:\Fotos\R\IMG_1.JPG");
        assert!(same_photo_path(r"C:\Fotos\R/IMG_1.JPG", &target));
        assert!(!same_photo_path(r"C:\Fotos\R/IMG_2.JPG", &target));
        let mac = library::path_key("/Users/x/R/IMG_1.JPG");
        assert!(same_photo_path("/Users/x/R/IMG_1.JPG", &mac));
    }
}

/// Start screen: the last folders of "Zuletzt angesehen" as links under the tiles (only when there are any;
/// `recent_folders.rs`). Name as a link, the shortened path grey beside it; a folder whose drive is not connected
/// greyed with the reason as tooltip (a click still asks, and the app says why it cannot open).
fn recent_folder_links(ui: &mut egui::Ui) {
    let list = crate::recent_folders::entries();
    if list.is_empty() {
        return;
    }
    let ctx = ui.ctx().clone();
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        let g = lr::caps_spaced(ui.painter(), crate::tr("Zuletzt angesehen"), egui::FontId::proportional(lr::SUBHEAD_SIZE), lr::SUBHEAD_LABEL(), lr::SUBHEAD_SPACING);
        let (rect, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
        ui.painter().galley(rect.min, g, lr::SUBHEAD_LABEL());
    });
    ui.add_space(4.0);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    let rows: Vec<(String, String, bool)> = list
        .iter()
        .take(crate::recent_folders::START_SCREEN)
        .map(|p| (crate::recent_folders::name(p), crate::recent_folders::short_path(p), crate::recent_folders::reachable(p, &ctx)))
        .collect();
    // one column, centred as a block, the names flush left
    let width = rows
        .iter()
        .map(|(n, path, _)| ctx.fonts_mut(|f| f.layout_no_wrap(n.clone(), font.clone(), lr::TEXT()).size().x + 12.0 + f.layout_no_wrap(path.clone(), small.clone(), lr::TEXT()).size().x))
        .fold(0.0_f32, f32::max)
        .min(ui.available_width() - 40.0);
    for (i, (name, path, ok)) in rows.into_iter().enumerate() {
        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
            ui.spacing_mut().item_spacing.x = 12.0;
            let color = if ok { lr::BLUE_TEXT() } else { lr::CELL_DISABLED() };
            let r = lr::link_text(ui, egui::RichText::new(&name), color);
            ui.add(egui::Label::new(egui::RichText::new(&path).small().color(if ok { lr::TEXT_DIM() } else { lr::CELL_DISABLED() })).truncate());
            if ok {
                lr::hover_tip(ui, &r, &path);
            } else {
                lr::hover_tip(ui, &r, crate::recent_folders::offline_tip());
            }
            if r.clicked() {
                crate::recent_folders::request(i);
            }
        });
    }
}

#[cfg(test)]
mod narrow_source_row_tests {
    use super::*;

    #[test]
    fn label_and_count_stay_apart_at_test_widths() {
        for width in [200.0, 300.0] {
            let ctx = egui::Context::default();
            let mut left = 0.0;
            let out = crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| {
                ui.set_width(width);
                left = ui.cursor().left();
                LibraryView::special_row(ui, lr::Icon::FolderDashed, "Nicht in der Bibliothek", Some(999999), false, false);
            });
            let text: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.pos.x > left + 20.0 => Some(t),
                _ => None,
            }).collect();
            let count = text.iter().find(|t| t.galley.text().contains("999")).expect("count");
            let label = text.iter().find(|t| t.pos.x < count.pos.x).expect("source label");
            assert!(label.pos.x + label.galley.size().x + 4.0 <= count.pos.x, "label overlaps count at {width} pt");
        }
    }
}
