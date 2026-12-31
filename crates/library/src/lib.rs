//! graineo's library.
//!
//! - [`db`]: own SQLite database (WAL) under `~/Library/Application Support/graineo/`,
//!   never on the NAS.
//! - [`lightroom`]: import from a Lightroom Classic catalog – the catalog is opened
//!   strictly read-only (`mode=ro`, `query_only`; `immutable=1` only with an empty WAL, see `lightroom.rs`).
//! - [`reconcile`]: database ↔ disk (missing files, unmounted volumes, new
//!   files, graineo sidecars).
//! - [`preview`]: thumbnail cache (JPEG, LRU, size limit, pauses when space is low).
//!
//! The photos themselves are never modified: reading uses `stat`, `read_dir` and read access;
//! writing only goes to the own database and the preview cache.

pub mod reconcile;
/// The foreground signal lives in `pools` (shared with the engine).
pub use pools::foreground;
pub mod header_pass;
pub mod upkeep;
pub mod write_priority;
pub mod housekeeping;
pub mod folder_model;
pub mod camera_names;
pub mod folder_pattern;
pub mod import_naming;
pub mod name_pattern;
pub mod batch_rename;
pub mod stem_index;
pub mod rename_watch;
pub mod held_folders;
pub mod metadata_copy;
pub mod metadata_template;
pub mod viewed_meta;
pub mod metadata_reread;
pub mod size_repair;
pub mod pairs;
pub mod overwritten;
pub mod pair_version;
pub mod apple_photos;
pub mod apple_originals;
pub mod apple_versions;
pub mod sidecar;
pub mod cache_location;
pub mod cache_move;
pub mod platform;
pub mod watch;
pub mod similar;
pub mod semantic_anchor;
pub mod image_vectors;
pub mod aesthetic;
pub mod embed_fields;
pub mod embed_writer;
pub mod files;
pub mod db;
pub mod id_sequence;
pub mod manage;
pub mod rule_rows;
pub mod rule_values;
pub mod collection_sequence;
pub mod collection_keep;
pub mod collection_exchange;
pub mod duplicates;
pub mod series;
pub mod series_days;
pub mod merge;
pub mod merge_stack;
pub mod engine_host;
pub mod export_link;
pub mod export_outputs;
pub mod export_pending;
pub mod series_quality;
pub mod duplicate_cleanup;
pub mod trash_batch;
pub mod trash_retry;
pub mod settings;
/// Colour labels live in `photo_meta` (shared with the engine).
pub use photo_meta::label;
pub mod label_names;
pub mod foreign_label_map;
pub mod foreign_sidecar;
pub mod foreign_store;
pub mod foreign_label_scan;
pub mod foreign_merge;
pub mod foreign_import;
pub mod foreign_place;
pub mod foreign_questions;
pub mod foreign_beside;
pub mod lens_use;
pub mod exif;
// the platform-independent header reader is shared with the engine (browser version): `photo_meta::exif_header`
pub use photo_meta::exif_header;
#[cfg(all(test, target_os = "macos"))]
mod exif_header_imageio_tests;
pub mod meta_fields;
pub mod meta_read;
pub mod meta_source;
#[cfg(test)]
mod meta_source_tests;
pub mod text_fields;
#[cfg(test)]
mod cleared_fields_tests;
#[cfg(test)]
mod fuzz_tests;
pub mod text_repair;
pub mod textmeta;
pub mod people;
pub mod face_index;
pub mod face_frame;
pub mod people_state;
pub mod apple_groups;
#[cfg_attr(not(target_os = "macos"), path = "imageio_fallback.rs")]
pub mod imageio;
pub mod imageio_common;
mod picture_file;
pub mod tiff_check;
#[cfg(feature = "heic")]
pub mod heif_lib;
// without the decoder (browser build): same interface, every HEIF file is an unknown format
#[cfg(not(feature = "heic"))]
#[path = "heif_lib_none.rs"]
pub mod heif_lib;
pub mod export_meta;
pub mod capture_detail;
pub mod card_import;
pub mod card_watch;
pub mod import_select;
pub mod import_tree;
pub mod import_source;
pub mod cameras;
pub mod camera_backend;
pub mod camera_browser;
#[cfg(target_os = "macos")]
pub mod camera_mac;
#[cfg(windows)]
pub mod camera_wpd;
#[cfg(target_os = "linux")]
pub mod camera_gphoto;
pub mod import_journal;
pub mod import_runs;
pub mod import_service;
pub mod import_steps;
pub mod import_overview;
pub mod import_template;
pub mod ai;
pub mod lightroom;
pub mod lr_develop;
pub mod lr_handover;
pub mod module;
pub mod network_trash;
pub mod not_in_catalog;
pub mod collection_file;
pub mod collection_order;
pub mod semantic;
pub mod linalg;
pub mod nn;
pub mod oneformer;
pub mod oneformer_gpu;
pub mod scene_classes;
pub mod pth;
// SigLIP 2 for the semantic search (stages "Ausgewogen" and "Beste Treffer")
pub mod sentencepiece;
pub mod siglip;
pub mod search_health;
pub mod search_selftest;
pub mod search_model;
pub mod xlmr;
pub mod semantic_backfill;
pub mod backup;
pub mod rebuild_carry;
pub mod backup_view;
pub mod search;
pub mod smart_counts;
pub mod search_fields;
pub mod sync;
pub mod keywords;
pub mod keyword_arrange;
pub mod keyword_rules;
pub mod keyword_suggest;
pub mod conn;
pub mod content_keywords;
pub mod safe_replace;
mod safe_replace_sys;
pub mod store;
pub mod develop_history;
pub mod develop_snapshot;
pub mod mask_raster;
pub mod sidecar_import;
pub mod location;
mod lock_priority;
pub mod countries;
pub mod geo;
pub mod places;
pub mod relocate;
pub mod photo_copy;
pub mod move_folder;
pub mod move_job;
pub mod relink;
pub mod xmp;
pub mod xmp_crs;
pub mod time_correction;
pub mod preview;
pub mod cache_limit;
pub mod storage_usage;
pub mod video;
pub mod write_target;
pub mod original_export;
pub mod update;
pub mod instance_lock;
pub mod tool_guard;

use std::path::{Path, PathBuf};

/// `~/Library/Application Support/<APP>` (like the other app files).
/// Name of the app (for folders under ~/Library), see [`sysdirs::APP`].
pub const APP: &str = sysdirs::APP;
/// Subfolder of the app next to the photos (`collections.json`, trash folder on network drives).
pub const SIDECAR_DIR: &str = ".graineo";
/// Own XMP namespace (English field names) and its prefix (since 0.103; the URI only names the namespace).
pub const XMP_NS: &str = "https://graineo.github.io/ns/1.0/";
pub const XMP_PREFIX: &str = "graineo";

/// Program name in XMP (`xmp:CreatorTool`): XMP with it counts as our own.
pub const XMP_TOOL: &str = "graineo";

/// Was this XMP text written by this program?
pub fn is_own_xmp(text: &str) -> bool {
    text.contains(&format!("xmp:CreatorTool=\"{XMP_TOOL}\""))
}

pub fn data_dir() -> PathBuf {
    // test runs: own data folder (never open the real library with a development build)
    if let Some(p) = std::env::var_os("GRAINEO_DATA_DIR") {
        return PathBuf::from(p);
    }
    if let Some(p) = test_binary_dir() {
        return p;
    }
    sysdirs::app_data_dir().unwrap_or_else(sysdirs::temp_dir).join(APP)
}

/// Safety net for runs without `GRAINEO_DATA_DIR`: a test program gets
/// its own empty folder in the temp directory and never opens the real library, previews or settings.
pub fn test_binary_dir() -> Option<PathBuf> {
    sysdirs::test_program_dir()
}

/// One-time switch to English names of files and folders the app created under German names (graineo 1.0 and
/// older): old location → new location, only if the new one is missing; nothing is deleted. The names are listed in
/// [`legacy_names::files`]. Repeatable: a second
/// call finds nothing to do. Returns: what was renamed (one line per entry).
pub fn migrate() -> Vec<String> {
    if std::env::var_os("GRAINEO_LIBRARY_DB").is_some() {
        return Vec::new(); // test run with its own library file: the data folder may be the real one
    }
    migrate_folders(&data_dir(), &cache_base())
}

/// [`migrate`] for the given data and cache folders.
pub fn migrate_folders(data: &Path, cache: &Path) -> Vec<String> {
    let mut v = Vec::new();
    let pairs = legacy_names::files::DATA.iter().map(|(o, n)| (data.join(o), data.join(n))).chain(legacy_names::files::CACHE.iter().map(|(o, n)| (cache.join(o), cache.join(n))));
    for (old, new) in pairs {
        if old.exists() && !new.exists() && std::fs::rename(&old, &new).is_ok() {
            v.push(format!("{} → {}", old.display(), new.display()));
        }
    }
    if settings::migrate_file(&data.join("settings.json")) {
        v.push(format!("{}: keys translated (old file kept as settings.json.before-1.0.1)", data.join("settings.json").display()));
    }
    // the run reports are translated by [`housekeeping`] in the background (once per installation)
    v
}

/// Default location of the database (can be overridden with `GRAINEO_LIBRARY_DB`, e.g. for tests).
pub fn db_path() -> PathBuf {
    // viewing a backup: everything works on its copy, never on the real library
    if let Some(v) = backup_view::active() {
        return v.copy.clone();
    }
    real_db_path()
}

/// The real library, also while a backup is viewed (only for restoring and taking over an edit).
pub fn real_db_path() -> PathBuf {
    std::env::var_os("GRAINEO_LIBRARY_DB").map(PathBuf::from).unwrap_or_else(|| data_dir().join("library.sqlite"))
}

/// Name of the preview folder: on macOS a package (the Finder shows it as a single file, the app declares the
/// type `graineopreviews` in its Info.plist), elsewhere a normal folder.
pub use sysdirs::cache_root::PREVIEW_FOLDER;

/// Default location of the preview cache (can be overridden with `GRAINEO_PREVIEW_DIR`).
pub fn cache_folder() -> PathBuf {
    sysdirs::cache_root::dir(sysdirs::cache_root::CacheArea::Previews)
}

fn cache_base() -> PathBuf {
    sysdirs::cache_root::root()
}

/// Previous location of the preview cache (`previews` next to the package), if it differs from the current one:
/// it is moved into the package once ([`preview::move_into`]).
pub fn legacy_cache_folder() -> Option<PathBuf> {
    sysdirs::cache_root::legacy_previews()
}

/// Identity of this library (`info.library_uid`, 128 random bits as hex), created on first request. A rebuilt
/// library gets a new one. The cache folder at a chosen place carries it, so by-ID parts of a cache are never used
/// with another library.
pub fn library_uid(db: &db::Db) -> String {
    if let Some(v) = db.info("library_uid").filter(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit())) {
        return v;
    }
    use std::hash::{BuildHasher, Hasher};
    // `RandomState` is seeded by the system's random source: two independent 64-bit words
    let word = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    let uid = format!("{:016x}{:016x}", word(), word());
    let _ = db.set_info("library_uid", &uid);
    uid
}

/// The Lightroom catalog chosen for the import (remembered in the library, `None` if none was chosen yet).
/// Only the import and the one-time handover ([`lr_handover`]) read it; nothing else depends on it.
pub fn lightroom_catalog(db: &db::Db) -> Option<PathBuf> {
    db.info("lightroom_catalog").filter(|s| !s.trim().is_empty()).map(PathBuf::from)
}

/// Comparable form of an absolute file path, for matching paths built in different ways (a root folder stored as
/// `D:\Fotos\Rep/` plus `R2.JPG` against `D:\Fotos\Rep\R2.JPG` from the file dialog): NFC, `\` as `/`, and on
/// Windows without regard to case (as the file system).
pub fn path_key(s: &str) -> String {
    let k = nfc(s).replace('\\', "/");
    if cfg!(windows) { k.to_lowercase() } else { k }
}

/// A path with `/` as the only separator (NFC, case kept): for cutting a folder's place relative to a root folder
/// when the root was stored with Windows separators (`D:\X\Rep/`).
pub fn slash_path(s: &str) -> String {
    nfc(s).replace('\\', "/")
}

/// Folder `inner` relative to folder `outer` (both absolute, any separators), in the stored form of `inner` (case kept,
/// ending in '/', '' when equal); `None` when `inner` does not lie at or below `outer`. Compares whole components
/// ([`path_key`]: case-insensitive on Windows), never cuts by byte length (a folded name may differ in length).
pub fn rel_below(outer: &str, inner: &str) -> Option<String> {
    let o = slash_path(outer);
    let i = slash_path(inner);
    let oc: Vec<&str> = o.split('/').filter(|c| !c.is_empty()).collect();
    let ic: Vec<&str> = i.split('/').filter(|c| !c.is_empty()).collect();
    if ic.len() < oc.len() || oc.iter().zip(&ic).any(|(a, b)| path_key(a) != path_key(b)) {
        return None;
    }
    Some(ic[oc.len()..].iter().map(|c| format!("{c}/")).collect())
}

/// Unicode NFC: Lightroom stores paths composed; depending on the source, macOS returns
/// decomposed umlauts (NFD). Always compare in this form.
pub fn nfc(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    if s.is_ascii() {
        return s.to_string();
    }
    s.nfc().collect()
}

pub use photo_meta::formats::{extension_format, format_from_extension, is_finished_image, is_finished_image_extension, is_raw, is_raw_extension, EXTENSIONS};

/// Unix seconds now.
pub fn now() -> i64 {
    sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Free space on the volume of `p` (bytes).
/// Size of the volume that holds `p` (or its nearest existing parent).
pub fn volume_size(p: &Path) -> Option<u64> {
    let q = p.ancestors().find(|q| q.exists())?;
    platform::total_bytes(q)
}

pub fn free(p: &Path) -> Option<u64> {
    let mut q = p.to_path_buf();
    while !q.exists() {
        q = q.parent()?.to_path_buf();
    }
    platform::free_bytes(&q)
}

#[cfg(test)]
mod test_safety {
    /// For tests that write or delete at the default places: ends them unless these lie in a folder of the test run.
    pub(crate) fn own_folders() {
        let own = super::test_binary_dir().expect("not a test program");
        for p in [super::data_dir(), super::cache_folder()] {
            assert!(p.starts_with(&own) || std::env::var_os("GRAINEO_DATA_DIR").is_some_and(|d| !d.is_empty() && p.starts_with(d)), "{}", p.display());
            assert!(!sysdirs::users_data_dir().is_some_and(|u| p.starts_with(u.join(super::APP))), "{}", p.display());
        }
    }

    /// A cargo test binary is recognised, so `data_dir()` never points at the real library during tests.
    #[test]
    fn test_binary_gets_own_folder() {
        let dir = super::test_binary_dir().expect("test binary not recognised");
        assert!(dir.starts_with(std::env::temp_dir()));
        if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
            assert_eq!(super::data_dir(), dir);
        }
    }
}

#[cfg(test)]
mod format_tests {
    use super::{format_from_extension, is_raw};

    /// Nikon RAWs: NEF and NRW (Coolpix) in any case are one format, a RAW.
    #[test]
    fn nikon_extensions_are_raw() {
        for name in ["DSC_0001.NEF", "dsc_0001.nef", "_DSC0070.Nef", "DSCN2039.NRW", "dscn2039.nrw"] {
            let f = format_from_extension(name);
            assert_eq!(f, Some("NEF"), "{name}");
            assert!(is_raw(f.unwrap()), "{name}");
        }
        assert_eq!(format_from_extension("DSC_0001.NEF.xmp"), None);
    }

    /// Every RAW extension the decoder reads is in the list and counts as RAW of the general path (X3F excepted),
    /// the finished formats are not RAW, and the list has no duplicates.
    #[test]
    fn one_list_for_all_formats() {
        use super::{extension_format, is_finished_image_extension, is_raw_extension, EXTENSIONS};
        for e in ["CR2", "cr3", "CRW", "raf", "DNG", "arw", "SRF", "sr2", "NEF", "nrw", "ORF", "ori", "RW2", "rwl", "raw", "PEF", "srw", "MRW", "erf", "3FR", "fff", "IIQ", "mos", "DCR", "kdc", "MEF"] {
            assert!(is_raw_extension(e), "{e}");
            assert!(!is_finished_image_extension(e), "{e}");
        }
        assert!(!is_raw_extension("x3f") && !is_raw_extension("x3i") && is_raw(extension_format("X3F").unwrap()));
        for e in ["jpg", "JPEG", "jpe", "heic", "HIF", "tif", "TIFF", "png"] {
            assert!(is_finished_image_extension(e) && !is_raw_extension(e), "{e}");
        }
        assert!(!is_raw_extension("psd") && !is_finished_image_extension("mov") && extension_format("xmp").is_none());
        let mut seen = std::collections::HashSet::new();
        assert!(EXTENSIONS.iter().all(|(e, _)| e.chars().all(|c| !c.is_ascii_uppercase()) && seen.insert(*e)));
    }
}
