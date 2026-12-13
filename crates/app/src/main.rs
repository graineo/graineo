// Windows: start as a GUI program without a console window (messages go to the trace log)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! graineo – user interface for developing Sigma Merrill RAWs.
//!
//! Layout: folder with thumbnails on the left, image in the middle (zoom, pixel inspector),
//! sliders, sensor explorer and export on the right. Heavy work runs in
//! background threads; the interface stays responsive meanwhile.
//!
//! Per image: thumbnail immediately → fast preview (≈ 0.35 s) → after a short
//! dwell, Sigma's exact base (≈ 2.6 s, "Refining …" bottom right).
//! Neighbouring images are preloaded, visited images are cached.

mod wait_reason;
mod escape_guard;
mod crop_format_menu;
mod crop_panel_ui;
mod crop_formats;
mod detail_kept;
mod work_step;
mod render_display;
mod system_notice;
mod auto_advance;
mod exposure_comp;
mod crop_bounds;
mod crop_format;
mod brush_wheel;
mod strip_marks;
mod label_names_ui;
mod filter_notice;
mod strip_filter;
mod favorites;
mod slider_registry;
mod slider_reveal;
mod guides_ui;
mod wide_angle_ui;
mod ui_overlap;
mod split_row;
mod edit_footer;
mod hist_readout;
mod raw_clip;
mod scope_pointer;
mod sections;
mod section_dock;
mod section_order_trace;
mod section_cycle;
mod section_solo;
mod section_fuzz;
mod rail_marks;
mod panel_zones;
mod float_backdrop;
mod assessment;
mod panel_memory;
mod camera_defaults;
mod chart_ui;
mod theme;
mod highlight_ui;
mod edit_marks;
mod detail_filter;
mod detail_graph;
mod detail_ui;
mod skin_ui;
mod glow_ui;
mod grading_color;
mod grading_shape;
mod grading_ui;
mod harmony_ui;
mod print_job;
mod print_dialog;
mod print_room;
mod slideshow;
mod camera_looks_ui;
mod learn_look_ui;
mod series_job;
mod style_scan;
mod support;
use engine::{preview_hold, spp_accept};
mod start_migration;
mod backup_view_ui;
mod workspace;
mod cell_label;
mod cell_info;
mod click_mods;
mod edge_peek;
mod sticky;
mod scroll_hold;

mod narrow_window;
mod default_app;
mod photo_state;
mod develop_guard;
/// What the zoomed view asks for at full resolution (crop, whole image, nothing) – testable without egui
mod detail_plan;
mod weak_rest;
mod filmstrip_layout;
mod large_preview;
mod stored_view;
mod browse;
mod view_folder;
mod test_delay;
mod open_request;
mod browser;
mod frame_watch;
mod ui_watchdog;
mod wake_trace;
mod surface_recovery;
mod grid_scroll_test;
mod grid_bench;
mod texture_budget;
mod edited_thumbs;
mod import_bench;
#[cfg(test)]
mod library_store_tests;
mod library_select;
mod grid_jump;
mod library_turn;
mod library_writer;
mod quit;
mod tool_rail;
mod mix_triangle;
mod file_dialog;
mod system;
mod dock_open;
mod align;
mod right_straighten;
mod darkroom;
use engine::log;
use info_bar::StripVisibility;
mod darkroom_loupe;
mod darkroom_extended;
mod darkroom_probe;
mod darkroom_curve;
mod darkroom_scan;
mod darkroom_lut;
mod darkroom_compare;
mod darkroom_contact;
mod path_check;
mod darkroom_layout;
mod darkroom_panel;
mod film_groups;
mod panel_buttons;
mod toolbar_plan;
mod photo_toolbar;
mod info_bar;
mod left_band;
mod left_spine;
mod darkroom_strip;
mod darkroom_zones;
mod darkroom_marker;
mod darkroom_recipes;
mod recipe_grid;
mod darkroom_border;
mod darkroom_shelf;
mod film_previews;
mod fill_prefetch;
mod darkroom_dodge;
mod media_library;
mod navigator;
mod zoom;
mod brand;
mod camf_view;
mod multi_edit;
mod multi_apply;
mod auto_multi;
mod auto_sync;
mod tone_eq_ui;
mod on_image;
mod photo_point;
mod color_adjust;
mod wb_adjust;
mod color_band;
mod ui_memory;
mod recent_folders;
mod panel_width;
mod hdr_output_ui;
mod menu;
mod paste;
mod settings_group;
mod display_color;
mod display_profile;
mod window_geometry;
mod help;
mod wb_picker;
mod photo_modes;
mod vectorscope;
// develop history of the open photo (steps, cursor, kept in the library)
mod history;
mod history_panel;
// ⌘Z / ⇧⌘Z: the most recent action of all kinds
mod undo_order;
#[cfg(test)]
mod jobs_app_tests;
#[cfg(test)]
mod jobs_deadlock_tests;
#[cfg(test)]
mod export_class_tests;
#[cfg(test)]
mod spp_key_match_tests;
mod lr;
mod presets;
mod process_ui;
mod raw_app;
mod ai_denoise_ui;
mod foveon_noise_ui;
mod hdr_auto;
mod hdr_paint;
mod merge_jobs;
mod hdr_batch;
mod rough_views;
mod hdr_live;
mod hdr_ui;
mod mask_list_ui;
mod mask_overlay;
mod mask_parts;
mod masks_ui;
mod mask_grading_ui;
mod mask_sample;
mod face_parts;
mod subject_ui;
mod depth_ui;
mod module_ask;
mod depth_band_ui;
mod hist_block;
mod histogram_pin;
mod tray_pin;
mod analysis_progress;
mod remove_ui;
mod prefs;
mod prefs_aesthetic;
// choice of the search model in stages, text model included (Settings → Search)
mod prefs_search_model;
mod apple_photos_ui;
#[cfg(target_os = "macos")]
mod photokit;
mod lens_app;
mod lens_assign;
mod lens_matching;
mod lens_room;
mod lens_wizard;
mod lens_grid_pdf;
mod face_frames;
mod focus_frame;
mod people_ui;
mod people_model;
mod video_ui;
mod film_profiles_ui;
mod camera_profiles_ui;
mod film_look;
mod compare_view;
// Photo comparison in the centre of the library and of Develop (state, drawing)
mod photo_compare;
mod photo_compare_ui;
mod apple_raw;
#[cfg(test)] mod ui_test;
#[cfg(test)] mod list_switch_test;
#[cfg(test)] mod virtual_copy_open_test;
mod autosave;
#[cfg(test)] mod unsaved_change_test;
#[cfg(test)] mod people_develop_test;
#[cfg(test)] mod grid_selection_test;
#[cfg(test)] mod crop_lines_test;
#[cfg(test)] mod guides_kind_test;
#[cfg(test)] mod view_folder_refresh_test;
#[cfg(test)] mod view_folder_delete_test;
#[cfg(test)] mod view_folder_add_test;
#[cfg(test)] mod multi_edit_load_test;
#[cfg(test)] mod section_drag_test;
#[cfg(test)] mod section_findings_test;
#[cfg(test)] mod section_scroll_test;
#[cfg(test)] mod section_head_test;
#[cfg(test)] mod section_registry_test;
#[cfg(test)] mod darkroom_esc_drag_test;
mod stress;
mod shortcuts;
// ⌘C: photos to the clipboard
mod photo_copy;
// Info panel: order and grouping of the rows
mod info_rows;
mod info_fields;
mod info_fields_window;
mod file_meta;
mod developed_cache;
mod preview_repair;
mod sigma_refresh;
mod photo_display;
mod proof;
mod sensor_raw;
mod sensor_ui;
mod delete;
mod dialog;
mod export_probe;

mod export_naming_ui;
mod export_pairs;
mod export_ui;
mod export_templates;
mod export_after;
mod test_matrix;
#[cfg(test)]
mod ui_style_lint;
mod rating;
mod sidecar;
mod retouch_ui;
mod activity;
mod activity_row;
mod bg_pause;
mod scoring_activity;
mod stack;
mod library_ui;
mod preview_maker;
mod upkeep;
mod semantic_ui;
mod lightroom_state;
mod move_folder_ui;
mod relink_ui;
#[cfg_attr(not(feature = "remote"), path = "remote_access_off.rs")]
mod remote_access;
mod library_filter;
mod keyword_export;
mod test_image;
mod update_ui;
mod binning_ui;
mod core_restart;
mod crash_log;
mod gpu_guard;
mod graphics_api;
mod graphics_trial;
mod gpu_adapter;
mod crossfade;
mod file_migration;
mod bug_report;
mod perf_measure;
mod perf_mode;
mod perf_report;
mod perf_text;
mod timing_log;

use crate::menu::i18n::DeComma as _;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use develop::export::{Engine, Format};
use develop::geometry::{self, Frame};
use develop::{Settings, View};
use eframe::egui;
use egui::{Color32, ColorImage, TextureHandle, TextureOptions};

use engine::jobs::{Job, JobResult, Worker};
use engine::docs::Loaded;

/// Expected duration of the SPP base (for the progress bar).
/// Initial value for the expected duration of the SPP base (GPU); learned afterwards
const SPP_EXPECTED_SECS: f64 = 1.3;
/// Delay on an image before the SPP base starts.
const SPP_DELAY_SECS: f64 = 0.12;
/// Preloads of neighbours up to this distance from the selected image keep running when switching
const PREFETCH_REACH: usize = 1;

/// Suggested export folder for photos in `dir`: `dir/export`, but never inside an Apple Photos library or another
/// program's package (photos from Apple Photos lie in `….photoslibrary/originals/…`) – then none is suggested.
/// Browser: the downloads folder (files written there reach the browser's downloads, `file_dialog::DOWNLOADS`).
fn export_default(dir: &std::path::Path) -> Option<PathBuf> {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let _ = dir;
        return Some(PathBuf::from(file_dialog::DOWNLOADS));
    }
    #[allow(unreachable_code)]
    let d = dir.join("export");
    library::write_target::check(&d).is_ok().then_some(d)
}

/// Browser build (web version): the app is started by the runner in the UI worker (phase 2: egui-wgpu on an
/// OffscreenCanvas, input from the JS shell), not by eframe's native event loop. Until the runner exists the program
/// only has to compile; `main` stays empty.
#[cfg(target_family = "wasm")]
fn main() {}

/// The browser runner (UI worker: OffscreenCanvas, input messages, engine over the wire).
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod web_runner;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod web_cells;
/// Files the browser build loads when needed (other languages, the Japanese font).
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod web_assets;

#[cfg(not(target_family = "wasm"))]
fn main() -> eframe::Result {
    // Crashes go to the trace log and, lastingly, to the crash log (on Windows there is no console window to show
    // them) – first of all, so a panic in any later step of the start leaves a trace
    crash_log::install();
    // only the app migrates the user's library (development tools refuse, `library::tool_guard`)
    library::tool_guard::mark_app();
    crash_log::start_note(&format!("start: {}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()));
    // the engine reads stored data, settings and finished images through the library
    rawdev::host::set(std::sync::Arc::new(library::engine_host::LibraryHost));
    // the planner's decisions the computing core needs while opening (`engine::plan_rules`)
    detail_plan::install_engine_rules();
    crate::apple_photos_ui::install_fetcher();
    // Windows: an update cut off in the middle leaves the program folder half exchanged – repaired before anything
    // uses it
    #[cfg(windows)]
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| Some((e.parent()?.to_path_buf(), e.file_name()?.to_string_lossy().to_string()))) {
        for line in library::update::windows_repair(&dir.0, &dir.1) {
            crash_log::start_note(&format!("repair: {line}"));
        }
    }
    // lensfun data: unpack and parse on a low-priority thread right away, never on the UI thread
    raw::lensfun::set_loader_setup(pools::platform::background_priority);
    // somebody waits for it (a photo of another camera opens): back to the priority of that work
    raw::lensfun::set_loader_boost(|| pools::platform::set_priority(pools::platform::Priority::UserInitiated));
    raw::lensfun::start_loading();
    // files written under German names by earlier versions get their English names (before anything reads or logs)
    file_migration::run();
    // DETAILS: the curve stays for installations from before 1.9.1, new ones start with the sliders only
    detail_graph::settle_curve_default();
    engine::threads::init();
    // neural denoising for Sigma bases (only acts when a photo's settings ask for it, see ai_denoise_ui.rs)
    rawdev::ai_denoise::install_sigma();
    // started again by "Sicherung ansehen" or "Zurück zur Bibliothek", after an update or after a lost graphics device: the
    // previous process ends first (before any GPU device exists here)
    let parent = library::backup_view::wait_for_parent();
    if let Some(note) = parent.note() {
        crash_log::start_note(&note);
    }
    single_instance_or_exit();
    // the previous process hung while ending but has let go of the library: still no GPU device before it is gone
    if let library::backup_view::ParentWait::StillRunning { pid } = parent {
        let again = library::backup_view::wait_for_pid(pid, std::time::Duration::from_secs(library::backup_view::WAIT_S));
        crash_log::start_note(&format!("after the library lock: {}", again.note().unwrap_or_default()));
    }
    crash_log::start_note("library lock held, opening the window");
    // Windows: graphics interface (setting, automatic fallback after a start that died in the driver), before any
    // GPU instance is created
    // a manual change of the interface on trial, or Shift held: decided before wgpu gets the interface
    graphics_trial::at_start();
    graphics_api::at_start();
    // graphics card chosen in the settings (window and every computing device), before any GPU device
    gpu_adapter::at_start();
    // the computer went down while graineo computed on the graphics card (blue screen): this run on the processor
    gpu_guard::at_start();
    let viewing = library::backup_view::active().is_some();
    if !viewing {
        // a restore from a backup chosen in the settings: before anything opens the library (shown in the library)
        library::backup::apply_pending_restore(&library::db_path());
        // the copy of a viewed backup (back from the view, or left after a crash during it)
        library::backup_view::cleanup();
    }
    // rasters of bitmap masks come from the library
    subject_ui::install_provider();
    // operating mode for slower computers: setting, stored measurements, system state (`perf_mode`)
    perf_mode::init();
    // background film computations (offline copies, thumbnails) stay out of the film gate while the user works
    pools::gate::FILM.set_hold_back(pools::foreground::busy);
    // Quick Look processes for video previews left over from an earlier run (they can hang for days)
    sysdirs::thread::spawn(|| {
        let n = library::video::cleanup_orphans();
        if n > 0 {
            log(&format!("video previews: {n} leftover qlmanage processes ended"));
        }
    });
    // Sigma bases of an earlier computing method (left after an update) leave the disk cache
    sysdirs::thread::spawn(|| {
        pools::foreground::wait(std::time::Duration::from_secs(30));
        let n = develop::diskcache::sweep_stale();
        if n > 0 {
            log(&format!("disk cache: {n} entries of an earlier computing method removed"));
        }
    });
    // An older library is converted on a helper thread while the window shows the progress (`start_migration`); the
    // work on the library starts after it
    // without the catalogue (`library::db::CATALOG`, build without `library-full`) there is no library to convert
    let catalog = !viewing && library::db::CATALOG;
    let migration = if catalog { start_migration::begin() } else { None };
    if migration.is_none() && catalog {
        start_library_background();
    }
    // Test hook: GRAINEO_WINDOW="1512x900" – fixed window size instead of maximised (e.g. 14-inch screen)
    let test_window: Option<[f32; 2]> = engine::env::var("GRAINEO_WINDOW").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some([w.trim().parse().ok()?, h.trim().parse().ok()?])
    });
    // the window as it was left (ui_memory.rs); nothing stored: the whole screen
    let remembered = if test_window.is_none() && !viewing { ui_memory::start_window() } else { None };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("graineo")
        .with_inner_size(test_window.or(remembered.map(|w| [w.w, w.h])).unwrap_or([1500.0, 950.0]))
        .with_min_inner_size([900.0, 600.0])
        // As in common photo apps: use the whole screen at startup (without fullscreen mode), unless the window was
        // left smaller
        .with_maximized(test_window.is_none() && remembered.is_none_or(|w| w.maximized));
    if let Some(w) = remembered {
        viewport = viewport.with_position([w.x, w.y]).with_fullscreen(w.fullscreen);
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_icon(eframe::icon_data::from_png_bytes(brand::ICON_PNG).unwrap_or_default()),
        wgpu_options: {
            let mut w = eframe::egui_wgpu::WgpuConfiguration::default();
            // an invalid or unconfigured surface gets a new one instead of skipping every frame (surface_recovery.rs)
            w.on_surface_status = std::sync::Arc::new(surface_recovery::on_status);
            // the chosen graphics card (setting "Grafikkarte"); unset: egui-wgpu's high-performance choice
            if let (Some(select), eframe::egui_wgpu::WgpuSetup::CreateNew(c)) = (gpu_adapter::window_selector(), &mut w.wgpu_setup) {
                c.native_adapter_selector = Some(select);
            }
            w
        },
        ..Default::default()
    };
    photo_display::prefer_float_surface();
    // files opened with graineo at launch arrive before the first frame (dock_open.rs)
    dock_open::install();
    // GRAINEO_WAKE_TRACE=1: eframe's frame scheduling into the log (diagnosis of a window that sleeps, wake_trace.rs)
    wake_trace::install();
    let result = eframe::run_native("graineo", options, Box::new(move |cc| Ok(start_migration::Start::new(cc, migration))));
    match &result {
        Ok(()) => crash_log::start_note("ended normally"),
        // no window (graphics driver, no OpenGL/Direct3D/Vulkan): without a console the error would vanish unseen
        Err(e) => {
            crash_log::start_note(&format!("window could not be created: {e}"));
            log(&format!("window could not be created: {e}"));
            crash_log::start_message(&crate::trf!("graineo konnte kein Fenster öffnen.\n\n{e}\n\nBitte die Datei start.log aus dem Protokollordner an die Entwickler schicken.", e = e.to_string()));
        }
    }
    result
}

/// The library is the main store: sidecars not read yet come in once in the background, the optional sidecars next
/// to the photos are written in the background (both at the lowest priority, stepping back while the user works)
/// (not while a backup is viewed: nothing there reads or writes next to the photos)
fn start_library_background() {
    library::sidecar_import::start_background_import(library::db_path(), || {
        pools::foreground::wait(std::time::Duration::from_secs(30));
    });
    // develop settings also as Camera Raw settings in the sidecars (option, `library::xmp_crs`): the mapping lives in rawdev
    library::xmp_crs::register(rawdev::crs_out::mapper);
    library::store::start_sidecar_writer(library::db_path(), || {
        pools::foreground::wait(std::time::Duration::from_secs(30));
    });
}

/// Only one graineo per library: a second start with the same data folder ends at once with a clear message
/// (`library::instance_lock`; the OS lock disappears with the process, so a crash leaves nothing blocking).
fn single_instance_or_exit() {
    // a restart (backup view, update) waits for the previous process; otherwise only a short grace period
    let patience = if std::env::var_os("GRAINEO_WAIT_PID").is_some() { 15 } else { 3 };
    let db = library::real_db_path();
    match library::instance_lock::acquire(&db, std::time::Duration::from_secs(patience)) {
        Ok(library::instance_lock::Outcome::Acquired) => {}
        Ok(library::instance_lock::Outcome::Busy(pid)) => {
            // not `log`: that would rotate the trace log of the instance already running
            eprintln!("second instance: library {} is in use by process {pid:?}, exiting", db.display());
            crash_log::start_note(&format!("second instance: library {} is in use by process {pid:?} (waited {patience} s), exiting", db.display()));
            // started with a folder or photo (Explorer menu "Mit graineo ansehen", "Open with"): the running graineo
            // shows it (open_requests), no message
            if let Some(p) = std::env::args().nth(1).map(PathBuf::from).filter(|p| p.exists()) {
                if library::instance_lock::hand_over(&db, &p).is_ok() {
                    crash_log::start_note(&format!("second instance: {} handed over to the running graineo", p.display()));
                    std::process::exit(0);
                }
            }
            // test and automatic runs (own data folder, a run that ends by itself, a screenshot run) never wait in a
            // message nobody will answer
            let unattended = ["GRAINEO_DATA_DIR", "GRAINEO_QUIT", "GRAINEO_SCREENSHOT"].iter().any(|v| engine::env::var_os(v).is_some());
            if unattended {
                std::process::exit(1);
            }
            let folder = db.parent().map(|p| p.display().to_string()).unwrap_or_default();
            let mut text = crate::trf!(
                "graineo läuft bereits mit dieser Bibliothek.\n\nZwei Fenster auf dieselbe Bibliothek könnten sich gegenseitig Änderungen überschreiben. Bitte das bereits geöffnete graineo verwenden.\n\nBibliothek: {folder}",
                folder = folder
            );
            // a graineo without a window (hung while quitting) is otherwise invisible: name the process to end
            if let Some(pid) = pid {
                let hint = if cfg!(windows) {
                    crate::trf!("Ist kein graineo-Fenster zu sehen, hängt ein früherer Start: im Task-Manager den Prozess graineo.exe (PID {pid}) beenden und graineo neu starten.", pid = pid)
                } else {
                    crate::trf!("Ist kein graineo-Fenster zu sehen, hängt ein früherer Start: in der Aktivitätsanzeige den Prozess graineo (PID {pid}) beenden und graineo neu starten.", pid = pid)
                };
                text = format!("{text}\n\n{hint}");
            }
            second_instance_note(&text, SECOND_INSTANCE_NOTE_S);
            std::process::exit(1);
        }
        // never block the first start because of a lock problem (e.g. a file system without locks)
        Err(e) => log(&format!("instance lock not available, starting anyway: {e}")),
    }
}

/// The note of a second start with the same library. It never keeps the process alive for long: the note closes by
/// itself after [`SECOND_INSTANCE_NOTE_S`] seconds when nobody answers it (it can lie behind other windows, and the
/// process waited there for minutes – QA 9), and the process ends either way.
#[cfg(target_os = "macos")]
fn second_instance_note(text: &str, seconds: f64) {
    use std::ffi::c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithBytes(alloc: *const c_void, bytes: *const u8, len: isize, encoding: u32, external: u8) -> *const c_void;
        fn CFRelease(cf: *const c_void);
        fn CFUserNotificationDisplayAlert(timeout: f64, flags: usize, icon: *const c_void, sound: *const c_void, localization: *const c_void, header: *const c_void, message: *const c_void, default_button: *const c_void, alternate: *const c_void, other: *const c_void, response: *mut usize) -> i32;
    }
    const UTF8: u32 = 0x0800_0100;
    /// kCFUserNotificationCautionAlertLevel
    const CAUTION: usize = 2;
    // SAFETY: plain CoreFoundation calls with strings created and released here; the alert call blocks until the
    // note is answered or the timeout has passed.
    unsafe {
        let cf = |s: &str| CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0);
        let (header, message) = (cf("graineo"), cf(text));
        let mut response = 0usize;
        CFUserNotificationDisplayAlert(seconds, CAUTION, std::ptr::null(), std::ptr::null(), std::ptr::null(), header, message, std::ptr::null(), std::ptr::null(), std::ptr::null(), &mut response);
        for s in [header, message] {
            if !s.is_null() {
                CFRelease(s);
            }
        }
    }
}

/// Other systems: the system's message box on a helper thread; the process ends when it is answered, at the latest
/// after [`SECOND_INSTANCE_NOTE_S`] seconds.
#[cfg(not(target_os = "macos"))]
fn second_instance_note(text: &str, seconds: f64) {
    let text = text.to_string();
    let (done, wait) = std::sync::mpsc::channel();
    sysdirs::thread::spawn(move || {
        // in front of other windows (Windows: without owner the box could open behind them and the start looked like
        // "nothing happens")
        crash_log::start_message(&text);
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(std::time::Duration::from_secs_f64(seconds));
}

/// How long the note of a second start stays without an answer.
const SECOND_INSTANCE_NOTE_S: f64 = 60.0;

#[cfg(all(test, target_os = "macos"))]
mod second_instance_tests {
    /// The note never keeps the process waiting beyond its time (run by hand: it shows a system note for two seconds).
    #[test]
    #[ignore]
    fn note_closes_by_itself() {
        let t = sysdirs::clock::Instant::now();
        super::second_instance_note("graineo test: this note closes by itself after two seconds.", 2.0);
        let s = t.elapsed().as_secs_f64();
        assert!((1.5..6.0).contains(&s), "returned after {s:.1} s");
    }
}

/// Message for an image whose file cannot be opened: a missing file and a disconnected drive
/// are different causes and are named separately.
/// Remember whether the opened photo is damaged and partly rescued (see `photo_state`); it opened, so it is not
/// "cannot be opened" any more.
fn note_damage(loaded: &Loaded) {
    let path = &loaded.path;
    photo_state::clear(path, photo_state::Kind::OpenFailed);
    match &loaded.damage {
        Some(d) => photo_state::set(path, photo_state::damaged(d)),
        None => photo_state::clear(path, photo_state::Kind::Damaged),
    }
}

/// Can a photo in this library state be developed: its file is there, or it is a merged photo (HDR) whose pixels come
/// from its sources and the cache (`library::merge`).
pub(crate) fn developable_state(state: u8) -> bool {
    state == 0 || state as i64 == library::merge::STATUS_VIRTUAL
}

pub(crate) fn state_message(state: u8) -> String {
    match state {
        1 => crate::tr("Datei fehlt – gelöscht oder verschoben").to_string(),
        2 => crate::tr("Original nicht erreichbar").to_string(),
        _ => crate::tr("Datei nicht erreichbar").to_string(),
    }
}

struct Entry {
    path: PathBuf,
    name: String,
    thumb: Option<TextureHandle>,
    settings: Settings,
    meta: engine::meta::Meta,
    /// Multiple selection in the filmstrip (⌘/⇧ click)
    selected: bool,
    /// virtual copy (name), otherwise the original
    copy: Option<String>,
    /// Non-Sigma RAW: own settings in the sidecar (otherwise defaults, e.g. from Lightroom)
    stored: bool,
    /// Library image ID (shared image source) and file ID (thumbnails)
    image: i64,
    file: i64,
    format: String,
    /// 0 present, 1 missing, 2 not connected
    state: u8,
    /// Settings already read from the sidecar (otherwise on demand, see `ensure_entry`)
    loaded: bool,
    /// Aspect ratio of the upright photo from the library's dimensions (width of the filmstrip cell)
    aspect: f32,
    /// `aspect` checked against the first thumbnail shown: the library's dimensions are only a first guess (they can
    /// be the sensor's, unrotated, without a known orientation, or ignore a crop), the thumbnail shows the real shape
    aspect_checked: bool,
}

impl Entry {
    /// A new entry of the shared image source (settings read on demand, `ensure_entry`).
    fn new(q: library_ui::SourceImage) -> Entry {
        let meta = engine::meta::Meta { rating: q.stars, flag: engine::meta::Flag::from_i8(q.flag), label: q.label };
        // a merged photo is shown without ".dng" (it is no file; the extension comes with the export)
        let shown = library::merge::shown_name(&q.name, q.state as i64);
        let name = match &q.copy {
            Some(k) => format!("{shown} · {k}"),
            None => shown,
        };
        Entry {
            path: q.path,
            name,
            thumb: None,
            settings: Settings::default(),
            meta,
            selected: false,
            copy: q.copy,
            stored: false,
            image: q.image,
            file: q.file,
            format: q.format,
            state: q.state,
            loaded: false,
            aspect: q.aspect.unwrap_or(filmstrip_layout::ASPECT_UNKNOWN),
            aspect_checked: false,
        }
    }
}

/// Settings as the sidecar keeps them (the view is not saved).
fn sidecar_settings(s: &Settings) -> Settings {
    Settings { view: develop::View::Developed, ..s.clone() }
}

/// Save an image's settings.
fn save_entry(e: &Entry) -> Result<(), String> {
    sidecar::save_entry(&e.path, e.copy.as_deref(), &e.settings, &e.meta)
}

/// The currently opened image.
struct Current {
    index: usize,
    /// the photo's image id: its stable identity (the index changes when the list is rebuilt)
    image: i64,
    loaded: Loaded,
    texture: Option<TextureHandle>,
    camera_jpeg: Option<TextureHandle>,
    /// Histogram of the developed preview image as shown (8 bit, R/G/B)
    out_hist: Option<[Vec<u32>; 3]>,
    /// The developed preview image as shown (upright, cropped): what the histogram, parade, waveform and vectorscope
    /// evaluate (engine::shown_pixels::ShownPixels)
    shown: Option<engine::shown_pixels::ShownPixels>,
    /// RGB parade or waveform of the preview image (only computed when shown)
    scope_tex: Option<TextureHandle>,
    /// RGB waveform for the header of the Develop panel (only computed when selected)
    wave_tex: Option<TextureHandle>,
    /// Clipping mask (highlights red, shadows blue) for the preview
    clip_tex: Option<TextureHandle>,
    /// Full resolution (tiled textures, image region x/y/w/h, settings): a crop around the visible part or – once
    /// rendered – the whole image, from which every zoom and pan is drawn until the settings change
    detail: Option<(DetailTex, [usize; 4], Settings)>,
    /// the sharp image of the pixels before a merged photo got new ones (`hdr_live.rs`): drawn below until `detail` is
    /// there again, so a change never shows the blurry preview at 100 %
    detail_prev: Option<(DetailTex, [usize; 4], Settings)>,
    /// weak computers: earlier crops of the same settings, drawn below `detail` (`detail_kept.rs`)
    detail_kept: detail_kept::Kept<DetailTex>,
    /// weak computers below 50 %: the large JPEG at half resolution (`detail_plan::Request::Half`), drawn below the
    /// crops at full resolution
    detail_half: Option<(DetailTex, Settings)>,
    /// 100 % view in the darkroom comparison: crop of the left side at full resolution
    detail_left: Option<(TextureHandle, [usize; 4], Settings)>,
    /// 100 % view: crop at full resolution for the preset or film currently hovered
    detail_hover: Option<(TextureHandle, [usize; 4], Settings)>,
    /// Grain loupe: enlarged crop (film grain rendered anew), kept apart from the whole image in `detail`
    detail_grain: Option<(DetailTex, [usize; 4], Settings)>,
    detail_grain_scale: usize,
    detail_left_scale: usize,
    /// The exact base of this photo has just arrived (time): the render that follows is faded in (crossfade.rs)
    fade_armed: Option<f64>,
    /// Running crossfade fast preview -> exact image (old texture below, new one fading in)
    fade: Option<crossfade::Fade>,
}

impl Current {
    /// The newest sharp image at factor 1: a crop or the whole image (`whole`). On a weak computer the previous crop of
    /// the same settings stays held (`detail_kept`); the whole image makes held crops needless.
    fn set_detail(&mut self, tex: DetailTex, region: [usize; 4], settings: Settings, whole: bool) {
        let old = self.detail.take().map(|(t, r, s)| detail_kept::Held { bytes: t.bytes, tex: t, region: r, settings: s });
        if whole {
            self.detail_kept.clear();
        } else {
            let keep = detail_plan::plan().class != detail_plan::Class::Strong;
            self.detail_kept.retire(old, region, &settings, keep);
        }
        self.detail = Some((tex, region, settings));
    }

    /// No sharp image of factor 1 any more (new pixels, another base).
    fn clear_detail(&mut self) {
        self.detail = None;
        self.detail_kept.clear();
        self.detail_half = None;
    }

    /// Sharp image for this enlargement: factor 1 is the whole image or its crop, above that the grain loupe.
    fn detail_for(&self, factor: usize) -> Option<&(DetailTex, [usize; 4], Settings)> {
        if factor <= 1 {
            self.detail.as_ref()
        } else {
            self.detail_grain.as_ref().filter(|_| self.detail_grain_scale == factor)
        }
    }
}

/// Width of the left panel (Library and Develop); 300 instead of 250 so that long folder names fit
use photo_toolbar::{PCT_W, STEPS_W};

/// Text of the zoom menu: only the percentage, also when the photo is fit (the fit button shows that).
fn zoom_label(fit: bool, fit_pct: f32, pct: f32) -> String {
    format!("{:.0} %", if fit { fit_pct } else { pct })
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Develop,
    Sensor,
    Export,
    /// Library (bibliothek_ui.rs): catalog, folders, collections, grid, loupe
    Library,
}

/// State of the refinement indicator at the bottom right of the image.
#[derive(Clone, Copy, PartialEq)]
enum Refine {
    None,
    /// Waiting for dwell or computing (since time)
    Working { since: f64 },
    /// Done (time) – "✓ SPP-exact" is shown briefly
    Done { at: f64 },
}

struct App {
    egui_ctx: egui::Context,
    worker: Worker<photo_display::Received>,
    folder: Option<PathBuf>,
    entries: Vec<Entry>,
    current: Option<Current>,
    loading: Option<usize>,
    /// Preloaded or recently visited images
    cache: Vec<(usize, Loaded)>,
    /// Cancel flag per preloaded neighbour: switching images only cancels preloads that are no longer near the new image
    prefetch_flags: Vec<(usize, engine::live::Cancel)>,
    /// Direction of the last step through the filmstrip (+1 forward, -1 back): neighbours are preloaded in this direction first
    nav_dir: isize,
    /// Last look at the memory pressure of the system (s, `mem_budget.rs`)
    pressure_checked: f64,
    prefetch_due: Option<f64>,
    tab: Tab,
    zoom: f32,
    /// Level a click / Z on the fitted photo goes to (`zoom::ClickLevel`).
    click_zoom: zoom::ClickLevel,
    pan: egui::Vec2,
    show_camera_jpeg: bool,
    /// Settings last rendered for, or currently being rendered
    rendered_for: Option<(usize, Settings)>,
    rendering: bool,
    preparing: bool,
    detail_pending: bool,
    /// after a failed crop job, do not request again until this time (egui time)
    detail_blocked_until: f64,
    /// Colour mode for which an SPP base is currently being computed
    spp_pending: Option<develop::SppKey>,
    /// The base delivered last for the photo on screen: a zoomed view never asks for it again while the engine does not
    /// report it installed (`spp_accept::Delivered`)
    spp_delivered: engine::spp_accept::Delivered,
    /// Photo for which the withheld fast preview was logged (once per wait)
    held_logged: Option<usize>,
    /// The last finished picture of a photo that is opened again with another size (binning): it stays on screen
    /// until the first render of the new session (see `preview_hold.rs`)
    kept_view: Option<(PathBuf, TextureHandle)>,
    /// Photo whose embedded camera picture stands in while its fast preview is withheld and nothing else is there
    /// (opened from a folder, no stored preview); see `preview_hold.rs`
    hold_jpeg: Option<usize>,
    /// SPP lens profile per file (name, `None` = none) – for "Lens corrections"
    lens_profiles: std::collections::HashMap<PathBuf, Option<String>>,
    spp_cancel: engine::live::Cancel,
    /// Time from which the SPP base for the current image is started
    spp_due: Option<f64>,
    /// `spp_due` waits for the settings to rest after a change that needs another base (this key, see `spp_accept.rs`)
    spp_settle: Option<develop::SppKey>,
    /// Early-started SPP base (index) whose counts still need to be applied
    spp_early: Option<usize>,
    spp_counts: Option<(usize, develop::SppKey, develop::Linear, f32)>,
    /// SPP base of the next image is being precomputed (index, cancel)
    spp_prefetching: Option<(usize, engine::live::Cancel)>,
    /// Fill Light map of the current preview computed ahead in the background
    fill_prefetch: fill_prefetch::FillPrefetch,
    spp_seconds: Option<f32>,
    refine: Refine,
    open_generation: engine::live::Counter,
    /// the photo shown now, for the engine (`Job::Release` leaves it alone)
    shown_doc: engine::live::Shown,
    /// Time of the last zoom/pan change
    view_changed_at: f64,
    /// Stress test of background processing (only with `GRAINEO_STRESS`)
    stress: Option<stress::Stress>,
    /// Time from slider change to image (test hook `GRAINEO_EDIT_LOG`, see `stress.rs`)
    edit_log: stress::EditLog,
    /// develop history (⌘Z / ⇧⌘Z move its cursor), see `history.rs`
    history: history::History,
    /// turns made in the library (⌘Z for all photos of one command, see `library_turn.rs`)
    turn_undo: library_turn::TurnUndo,
    turn_ops: u64,
    /// ⇧+arrow in the filmstrip: anchor and moving end (entry indices)
    strip_ext: Option<(usize, usize)>,
    /// filmstrip: the photo of the last single click and whether it was active before it (a double click on the photo
    /// that was already active closes its series)
    strip_click_was: Option<(i64, bool)>,
    /// Develop: the library changed its active photo for the strip (⌥←/→ into a series, S, ↩, a stack closed): open
    /// it once the new list is there; the value: keep the zoom
    strip_follow_lib: Option<bool>,
    /// filmstrip cells of the last frame: photo and left edge in the visible strip (a stack opened or closed stays
    /// where it stood)
    strip_seen: Vec<(i64, f32)>,
    /// bring this filmstrip cell into view (moving end of a ⇧+arrow selection)
    strip_follow: Option<usize>,
    /// Darkroom (dunkelkammer.rs)
    darkroom: darkroom::State,
    /// Last committed settings state (for undo)
    committed: Option<(usize, Settings)>,
    clipboard: Option<Settings>,
    /// Groups transferred on paste, and the copy dialog
    copy_groups: paste::Groups,
    copy_dialog: bool,
    /// "Copy settings …" from the context menu of a photo that is not open: its index (else the open photo)
    copy_from: Option<usize>,
    // View options
    presets: Vec<presets::Preset>,
    /// own presets deleted in this session: (time, place in the list, preset); ⌘Z puts the newest back
    preset_undo: Vec<(u64, usize, presets::Preset)>,
    new_preset_name: String,
    /// Confirmation dialog "Delete rejected" open
    confirm_delete: bool,
    /// Figures for the delete dialog (determined once on opening): photos, bytes, camera JPEGs
    delete_info: Option<(usize, u64, usize)>,
    /// Delete dialog: remove entries of missing files (on)
    delete_missing: bool,
    /// re-read the library after deleting
    delete_done_reload: bool,
    /// archive/restore finished: reset the current photo once the library is re-read
    reset_after_reload: bool,
    /// active after deleting: the photo to the right of the deleted ones (otherwise to the left)
    delete_neighbor: Option<i64>,
    /// virtual copy is being created in the background: source, open in single view, settings of the source
    copy_pending: Option<(i64, bool, Option<(Settings, engine::meta::Meta)>)>,
    /// Deleting the selection (Del): image IDs; `None` = "Delete rejected"
    delete_selection: Option<Vec<i64>>,
    /// Rail tool that opens as soon as the image has loaded
    tool_open: Option<workspace::ToolTab>,
    /// Images last counted by the export dialog (for its title)
    export_count: usize,
    /// Export: include the originals' HDR gain map
    export_gain_map: bool,
    /// Export format "Original": the files unchanged (verified copy), see `library::original_export`
    export_original: bool,
    /// … with their XMP sidecars (ratings, keywords, edits)
    export_original_sidecars: bool,
    /// which files of a RAW+JPEG pair go out (`export_pairs.rs`; every dialog starts with the shown version)
    export_pair: export_pairs::PairExport,
    /// Output colour space of the export (JPEG/TIFF only); default sRGB
    export_color_space: graineo_color::Space,
    /// Export options (bit depth, compression, linear working space, DNG extras); stored as `exportOptions`
    export_options: develop::export::Options,
    /// Export "as print": include the darkroom's paper and film border in the file
    export_as_print: bool,
    /// Limit the size on export (JPEG/TIFF) and to which size
    export_limit_size: bool,
    /// "2× hochrechnen" on export (finished images; excludes the size limit, `develop::upscale`)
    export_upscale: bool,
    export_resize: develop::resize::ResizeFilter,
    /// output sharpening of finished exports (stored as `exportSharpen`)
    export_sharpen: develop::output_sharpen::OutputSharpen,
    export_size: develop::export::OutputSize,
    delete_jpegs: bool,
    /// Before/after side by side (Y)
    compare: bool,
    show_before: bool,
    /// Left side of "Unedited | Current" (remembered for the session) and its list
    before: compare_view::BeforeChoice,
    /// Previews and crops of the comparison panes that do not show the current settings
    panes: compare_view::PaneTextures,
    /// pipeline comparison graineo | Apple in the sensor tray (macOS, apple_raw.rs)
    apple: apple_raw::AppleView,
    /// Look comparison (switch "Compare" in "Film & Look")
    look_compare: compare_view::LookCompare,
    /// the app's part of the photo comparison (crops at full resolution, view), photo_compare_ui.rs
    cmp: photo_compare_ui::CompareView,
    show_clipping: bool,
    /// Face frames in single view; cache: (image, time, faces)
    show_faces: bool,
    /// Focus area of the camera in single view (⇧F)
    show_focus: bool,
    /// Placeholder from the last developed view (image, texture, grey) and the last stored state
    developed_tex: Option<(i64, u64, egui::TextureHandle, bool)>,
    developed_stored: Option<(i64, Settings)>,
    /// thumbnails reduced in a helper thread, the newest request per image and a counter (see `thumb_from_render`)
    thumbs_done: Arc<Mutex<Vec<ThumbDone>>>,
    thumb_newest: HashMap<i64, u64>,
    /// newest request per image that stores the developed view
    thumb_store_newest: HashMap<i64, u64>,
    thumb_generation: u64,
    /// Paging through images: dwell before opening, preloading, fingerprints of stored previews (see [`browse`])
    browse: browse::Browse,
    /// Images currently being preloaded in the background (a click on one waits instead of reloading)
    preload_running: Vec<usize>,
    /// Grid selection: last preloaded image and cancel flag
    preload_image: Option<i64>,
    preload_cancel: engine::live::Cancel,
    faces_cache: Option<(i64, f64, Vec<library::people::FaceInfo>)>,
    /// Immediate face search for the shown photo if the background run has not reached it yet: image and result; images it already ran for
    faces_search: Option<(i64, std::sync::Arc<std::sync::Mutex<Option<Result<usize, String>>>>)>,
    faces_tried: std::collections::HashSet<i64>,
    faces_names: Vec<(i64, String)>,
    /// RGB parade or waveform in the Sensor module (remembered)
    scope: lr::Scope,
    /// Header of the Develop panel: 0 histogram, 1 RGB parade, 2 waveform, 3 vectorscope (remembered)
    dev_scope: u8,
    /// Info bar in the photo (info_bar.rs): 0 off, 1 one row, 2 two rows, 3 four rows (key I)
    info_level: u8,
    /// the level before the bar's arrow opened all rows (it goes back there when closed)
    info_level_before: u8,
    /// floating fields the info bar gives way to (stage 3 fills it each frame before the photo is drawn)
    pub(crate) info_bar_avoid: Vec<egui::Rect>,
    /// where the info bar was drawn last (screenshots, tests)
    info_bar_rect: Option<egui::Rect>,
    /// this frame's photo and image area for the info bar (set while the photo is drawn)
    info_bar_at: Option<(egui::Rect, egui::Rect)>,
    /// results of work: errors until closed, a short success for a few seconds (status in the title bar, activity.rs)
    notes: activity::Notes,
    /// running export: the photos and the failures so far (for the result and "Try again")
    export_items: Vec<PathBuf>,
    export_failures: Vec<(Option<PathBuf>, String)>,
    /// Individual panels as in common photo apps (F5 top, F6 filmstrip, F7 left, F8 right)
    show_top: bool,
    show_filmstrip: bool,
    /// left panel open, per view (`panel_memory.rs`; read and written through `left_open`/`set_left_open`)
    left: panel_memory::LeftPanel,
    /// the view the left panel was drawn for last (`left_follow_view`)
    left_drawn_view: Option<panel_memory::LeftView>,
    /// Narrow window: automatic collapse of a side panel (once per crossing)
    narrow: narrow_window::Auto,
    show_right: bool,
    /// Lights out (L): 0 = normal, 1 = dimmed, 2 = off
    lights: u8,
    /// former screen mode (⇧F, removed; stays 0): 0 = normal, 1 = fullscreen with panels, 2 = fullscreen without
    screen_mode: u8,
    /// Fullscreen preview (F): only the image on black; remembered state to return to
    preview_full: Option<(bool, bool, bool, bool, bool)>,
    /// Side panels as last written to the settings (`panel_memory.rs`); `None` = not remembered (tests)
    panels_saved: Option<panel_memory::Panels>,
    /// empty start: the right panel was checked once / is held closed until photos arrive (`panel_memory.rs`)
    right_empty_checked: bool,
    right_held_empty: bool,
    /// The rest of the interface as last written to the settings (`ui_memory.rs`); `None` = not remembered (tests)
    interface_saved: Option<ui_memory::State>,
    /// Side panel widths the user chose by dragging (`panel_width.rs`, kept in `interfaceState.panelWidths`)
    panel_widths: panel_width::Widths,
    /// The widths drawn in this frame: the chosen ones, narrowed in a small window (`panel_width::fit`)
    panel_now: panel_width::Widths,
    /// Image area in the loupe (for "Lights out")
    image_rect: Option<egui::Rect>,
    /// Preset preview in the navigator: requested settings and finished image
    hover_preset: Option<Settings>,
    /// Preset thumbnails (panel "Presets & History")
    preset_images: recipe_grid::Previews,
    hover_tex: Option<(Settings, TextureHandle)>,
    /// Preset last chosen by click ("category/name") – ↑/↓ moves on from there
    preset_cursor: Option<String>,
    /// Crop mode (R): edit the crop, state before opening (for Esc)
    crop_mode: Option<([f32; 4], f32, [f32; 2])>,
    /// Feedback from "Upright" (text, time) below the buttons
    upright_msg: Option<(String, f64)>,
    /// Show the perspective guide grid until (time)
    persp_grid_until: f64,
    /// "Straighten" tool in crop mode: draw a line in the image (start in the undistorted image)
    straighten: bool,
    straighten_from: Option<[f32; 2]>,
    /// Line is currently being dragged with the mouse button held (otherwise: first point set by click)
    straighten_drag: bool,
    /// straighten by dragging with the right mouse button in Develop (right_straighten.rs)
    right_line: right_straighten::RightLine,
    /// Tool in crop mode (icon row on the right)
    geo_tool: align::GeoTool,
    /// "Lines" tool: guided perspective (guides_ui.rs)
    guides_ui: guides_ui::GuidesUi,
    wide_ui: wide_angle_ui::WideUi,
    /// Guide lines over the crop
    crop_raster: align::Raster,
    /// Rotation in quarter turns when crop mode was opened (Cancel restores it)
    crop_rotate_start: Option<u8>,
    /// Aspect ratio lock (width/height); None = free
    crop_aspect: Option<f32>,
    /// How the remembered format lies on the photo and whether it is "Original" (crop_format.rs)
    crop_memory: crop_format::Memory,
    /// Photo (image id) whose state `crop_mode` holds: another photo shown while the tool is open takes its own
    crop_photo: Option<i64>,
    crop_drag: Option<CropDrag>,
    /// Toolbar below the image (T)
    show_toolbar: bool,
    /// Space between the left and right groups of the bar below the image (tests: never negative)
    toolbar_gap: f32,
    /// Measured widths of the bar groups (last frame), the width rule works with these
    toolbar_widths: std::collections::HashMap<&'static str, f32>,
    /// Zoom without the − / + buttons (they went into "MEHR")
    zoom_compact: bool,
    /// Very narrow bar: the zoom menu shows only the percentage
    zoom_narrow: bool,
    brand: brand::Brand,
    /// "Paste" from the develop column (executed after drawing)
    pending_paste: bool,
    menu: Option<menu::AppMenu>,
    /// Colour mixer tab: 0 hue, 1 saturation, 2 luminance
    hsl_tab: usize,
    /// Tone curve: selected channel (0 RGB, 1 red, 2 green, 3 blue)
    curve_channel: usize,
    /// Learned duration of the SPP base (moving average) for the progress bar
    spp_expected: f64,
    /// dwell before the exact base of the photo shown starts (s; operating mode, see `perf_mode`) – for the progress ring
    spp_wait: f64,
    /// the base key of the photo on screen when it was opened: a base slider moved since asks for the exact base on a
    /// weak computer (`detail_plan::base_sliders_changed`)
    spp_open_key: Option<(usize, develop::SppKey)>,
    /// How often the watchdog has already re-requested the base for the current image
    refine_retries: u8,
    /// Time the image was selected (for timing in the log)
    selected_at: Option<(usize, f64)>,
    /// What the sidecar holds per image (settings without the view, rating) as last read or written: leaving an
    /// unchanged image then touches no file (on the NAS each look at the sidecar took up to seconds in the UI thread)
    saved: HashMap<i64, (Settings, engine::meta::Meta)>,
    /// saving the open photo shortly after its last change (autosave.rs)
    autosave: autosave::AutoSave,
    /// Sidecars of the neighbours read ahead in the background (image, settings, rating, own settings present?)
    sidecars_ahead: Arc<Mutex<Vec<(i64, Settings, engine::meta::Meta, bool)>>>,
    /// images whose sidecar is being read ahead
    sidecars_pending: std::collections::HashSet<i64>,
    /// Time the current image was shown
    shown_at: f64,
    /// Zoom/loupe needs Sigma's base in the session (e.g. image from the cache)
    detail_wants_spp: Option<detail_plan::Extent>,
    /// a part of Sigma's base being computed on its own (weak computers zoomed in, `Job::SppWindow`): its key and
    /// rectangle
    spp_window_pending: Option<(develop::SppKey, [usize; 4], engine::live::Cancel)>,
    /// the parts of Sigma's base the computing core holds for the photo on screen (`JobResult::SppWindow`): photo, key,
    /// where (x, y, width, height of the whole base); a crop they serve renders without the whole base
    spp_parts: Vec<(engine::DocId, develop::SppKey, [usize; 4])>,
    /// how the view was last zoomed or moved, with the time of that change (`detail_plan::ZoomWay`); counts only while
    /// `view_changed_at` is still that time (every other change of the view is a gesture)
    view_way: Option<(detail_plan::ZoomWay, f64)>,
    /// Temporarily shown panels (top, filmstrip, left, right) and their position
    peek: [bool; 4],
    peeks: [edge_peek::Peek; 4],
    panel_rects: [Option<egui::Rect>; 4],
    /// the active symbol of the tool rail this frame 
    pub(crate) rail_active_rect: Option<egui::Rect>,
    /// Loupe (O) active and last mouse movement
    loupe: bool,
    loupe_moved_at: f64,
    /// Small previews per film, Sigma mode and look ("Film & Look", darkroom film shelf; film_previews.rs)
    film_previews: film_previews::FilmPreviews,
    profile_export: Option<film_profiles_ui::ExportCheck>,
    /// Write test of the export target running in the background (see `export_probe.rs`).
    export_probe: Option<export_probe::ExportProbe>,
    /// Rebuilds of the image list (state → old index → new index), used to map results of older jobs
    /// onto the current list (see `Worker::epoch`)
    list_remaps: Vec<(u64, HashMap<usize, usize>)>,
    /// A profile is being hovered in the profile browser (preview in the large image)
    film_hover: bool,
    /// time the pointer left the look tiles (the hover preview stays briefly, see film_look.rs)
    film_hover_left: Option<f64>,
    /// Show the profile browser instead of the Develop panel
    profile_browser: bool,
    profile_choice: film_look::State,
    /// Favourites in the profile browser (key "sigma:<mode>" or film ID), remembered
    favorites: std::collections::HashSet<String>,
    /// Horizontal position of the filmstrip (for the mouse wheel)
    strip_scroll: f32,
    /// Marks on the filmstrip thumbnails (switch in the strip header, `strip_marks.rs`)
    strip_info: bool,
    /// image of the filmstrip last scrolled into view
    /// Photo (image ID) the filmstrip was last aligned to; the ID rather than the position,
    /// so that a rebuild of the list (different position, same photo) does not jump again
    strip_active: Option<i64>,
    /// the compared photos and the list the filmstrip last brought into view for them (see `filmstrip`)
    strip_compared: u64,
    /// last seen source change of the library (filmstrip then goes to the start)
    strip_source: u64,
    /// Height of the filmstrip panel (dragged at its top edge, remembered as `filmstripHeight`)
    strip_height: f32,
    /// Cell positions of the filmstrip: (list version, entries, cell height bits) and the layout for it
    strip_layout: Option<((u64, usize, u32, bool), filmstrip_layout::Layout)>,
    /// Test hook: after loading, open crop, the About window or the preferences
    test_open: Option<&'static str>,
    /// the module Print (⌘P, `print_room.rs`)
    print_room: print_room::PrintRoom,
    /// the slideshow (⌘↩, `slideshow.rs`)
    slideshow: slideshow::Slideshow,
    /// Loupe magnification (1 = 100 %, 2 = 200 %, 4 = 400 %), scrolling switches
    loupe_scale: f32,
    /// Time of switching on/over (the hint fades out afterwards)
    loupe_hint_at: f64,
    /// accumulated scrolling until the next step
    loupe_scroll: f32,
    /// Tab key intercepted (Some(⇧)) before egui uses it to move focus
    tab_pressed: Option<bool>,
    show_shortcuts: bool,
    /// Zoom factor for 100 % and image size at "Fit" (for navigator and zoom steps)
    one_to_one: f32,
    fit_size: egui::Vec2,
    view_size: egui::Vec2,
    /// Values under the mouse pointer (for the line below the histogram)
    /// pointer on the photo: its place as fractions of the shown image (`hist_readout` shows the pixel's values)
    readout: Option<[f32; 2]>,
    /// the same place as fractions of the whole unturned, uncropped image, with the neighbourhood of 5 screen points
    /// (the view's pixel for the readout and the marks, the RAW clipping map raw_clip.rs; photo_point.rs)
    readout_src: Option<([f32; 2], [f32; 2])>,
    /// glide of the pointer marks in the display (scope_pointer.rs)
    scope_glide: crate::scope_pointer::Glide,
    /// White balance picker active (W)
    wb_picker: bool,
    /// size of its sample and the samples taken with ⇧-click
    wb_pick: wb_picker::State,
    /// Measurement tool active (M): drag a rectangle → statistics per layer
    measure: bool,
    measure_start: Option<egui::Pos2>,
    /// Measurement area (image index, rectangle in image pixels) and result
    measure_rect: Option<(usize, [usize; 4])>,
    stats: Option<(usize, [usize; 4], [develop::analysis::LayerStats; 3])>,
    layers_status: String,
    layers_flat: bool,
    camf: camf_view::CamfInspector,
    /// Sensor view for Bayer/X-Trans (analyses in the background)
    sensor_raw: sensor_raw::SensorRaw,
    /// Wide-gamut and HDR versions of the photo on screen (photo textures, see `photo_display.rs`)
    display: photo_display::State,
    /// HDR rendition of the open photo: preview gain map and overlay "Leuchtende Bereiche"
    hdr_out: hdr_output_ui::Preview,
    /// Videos in single view (own layer)
    video: video_ui::Player,
    video_view: Option<video_ui::View>,
    /// Whole image at full resolution being rendered for the current image (settings, state it was sent for: image
    /// change and edit generation, sent at)
    full_job: Option<(Settings, (usize, u64), f64)>,
    /// the rest of the zoomed photo on a weak computer on mains power (input, stop flag, quiet base)
    weak_rest: weak_rest::WeakRest,
    /// Edit generation of the shown photo: counted up on every change of its settings; crops and whole images carry
    /// the state they were sent for and compute nothing more once it has passed (`engine::jobs::EditStamp`)
    edit_generation: engine::live::Counter,
    /// Settings for which the whole image failed (do not request again)
    full_failed: Option<Settings>,
    /// Finished whole image that arrived during a zoom/pan: uploading its textures (≈ 250 MB at 50 MP) takes a few hundred
    /// ms on the UI thread and would freeze the gesture mid-way, so it waits until the view rests
    full_waiting: Option<FullWaiting>,
    /// Settings of the current image and since when they apply (the whole image is only rendered once they rest)
    detail_settings_since: Option<(Settings, f64)>,
    /// Zoomed view without a sharp image for the visible part since (for the log: time until sharp)
    detail_unsharp_since: Option<f64>,
    /// Loading spinner of the zoomed view: opacity and time of the last frame
    detail_spinner: (f32, f64),
    /// quiet spinners for "loading" (0) and Sigma refinement (1): (alpha, last frame, wanted since)
    quiet_spinners: [(f32, f64, Option<f64>); 2],
    /// Grid view (G) instead of loupe
    grid: bool,
    grid_size: f32,
    grid_cols: usize,
    export_format: Format,
    export_engine: Engine,
    export_dir: Option<PathBuf>,
    /// file names, subfolders and existing files of the export (last used, kept in the settings)
    export_naming: engine::export_names::Naming,
    export_names_ui: export_naming_ui::State,
    export_status: String,
    exporting: bool,
    /// Export dialog (⌘⇧E)
    show_export: bool,
    /// Scope: 0 this image/selection, 1 filtered, 2 all
    export_scope: usize,
    export_progress: (usize, usize),
    /// After the export: nothing, show the folder, or open the first file with a program (export_after.rs)
    export_after: export_after::AfterExport,
    /// the first file the running export wrote (for "open with")
    export_first_written: Option<PathBuf>,
    status: String,
    /// Import dialog (⌘⇧I)
    /// Library (own database, Lightroom import, preview cache)
    lib: library_ui::LibraryView,
    /// State of the library list that `entries` was built from (shared image source)
    source_version: u64,
    /// active image cannot be developed (JPEG, video, unreachable): thumbnail only
    not_developable: Option<usize>,
    /// active image is a Sigma file with damaged RAW data (subset of `not_developable`): the badge says so
    damaged: Option<usize>,
    /// zoom of the preview while the original is not reachable: (image, zoom relative to fitted, shift)
    offline_zoom: (i64, f32, egui::Vec2),
    /// Tab of the right panel (Info / Edit)
    tool_tab: workspace::ToolTab,
    navigation: media_library::Navigation,
    /// last scroll input came from a trackpad (not a mouse wheel); egui smooths wheel steps over several frames
    scroll_trackpad: bool,
    /// Multiple selection: settings of the active photo (image ID) when it became active (or since the last "Apply")
    multi_base: Option<(i64, Settings)>,
    /// "Apply to the selection" in the background (multi_edit.rs, multi_apply.rs)
    multi: multi_edit::Multi,
    /// the auto row for several selected photos (auto_multi.rs)
    auto_multi: auto_multi::AutoMulti,
    /// auto row: the automatic setting of the open photo sent to the engine and not answered yet (`Job::Auto`)
    auto_pending: Option<(engine::DocId, engine::auto::AutoTask)>,
    /// Key of the most recent job for new previews after a multi-image edit
    thumbnails_valid: engine::live::Counter,
    /// Photos whose preview should be re-rendered after a multi-image edit (image ID)
    thumbnails_pending: std::collections::BTreeSet<i64>,
    /// The one-off of `drop_rough_views_once` is done or not needed
    rough_views_checked: bool,
    /// last render result that arrived while dragging (index, settings, width, height, RGB): thumbnail/preview on release
    pending_thumb: Option<(usize, Settings, usize, usize, std::sync::Arc<Vec<u8>>)>,
    /// wide-gamut render still to start for the last result that arrived while dragging (index, settings): started on
    /// release – during a drag each step otherwise cost a second full render on the processor
    pending_wide: Option<(usize, Settings)>,
    /// not yet finished in the running job (carried over into a new job that replaces it)
    thumbnails_running: std::collections::BTreeSet<i64>,
    /// 90° turns in Develop whose render has not arrived yet: the large level is then turned, not developed again
    develop_turn: library_turn::DevelopTurn,
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        photo_display::init(cc);
        Self::new_in(&cc.egui_ctx)
    }

    /// The app on an egui context. Separate from [`App::new`] because the
    /// start screen (`start_migration`) builds the app only after the library has been converted.
    fn new_in(ctx: &egui::Context) -> Self {
        // merges an export, a print or zooming in needs take the same entrance as the merge jobs
        hdr_ui::install();
        if !cfg!(test) {
            dock_open::attach(ctx);
        }
        lr::apply_theme(ctx);
        prefs::apply_scale(ctx);
        theme::load(ctx);
        binning_ui::init();
        // model runs (click selection, depth, removal) answer a request of the user, who waits: the performance cores,
        // at most six (more do not pay off, the rest stays free)
        segment::runtime::set_threads(pools::platform::performance_cores().unwrap_or(4).clamp(1, 6));
        prefs::apply_gpu_setting(); // "Grafikkarte verwenden"
        prefs::apply_sigma_engine(); // "Sigma: genau"
        prefs::apply_hdr_default(); // "HDR-Leuchtkraft automatisch an"
        // Warm up the GPU paths (SPP noise reduction, other RAW formats: devices and shaders) so that even the first
        // image is refined quickly – after the setting is applied, one after another, from the start on (splash)
        if !cfg!(test) {
            gpu_guard::warm_up_later();
            // colour grading: tint tables in the background, never on the UI thread when the section first opens
            grading_color::start(ctx);
        }
        highlight_ui::apply_setting();
        // lens lookups of Sigma photos (camera, lens, profile source) never read files on the UI thread
        develop::lens::mark_no_file_io();
        {
            let ctx = ctx.clone();
            develop::lens::set_wake(move || ctx.request_repaint());
        }
        let worker = {
            let ctx = ctx.clone();
            Worker::new(move || ctx.request_repaint(), photo_display::received)
        };
        let mut app = Self {
            egui_ctx: ctx.clone(),
            worker,
            folder: None,
            entries: Vec::new(),
            current: None,
            loading: None,
            cache: Vec::new(),
            prefetch_flags: Vec::new(),
            nav_dir: 1,
            pressure_checked: 0.0,
            prefetch_due: None,
            tab: Tab::Library,
            zoom: 1.0,
            click_zoom: zoom::ClickLevel::default(),
            pan: egui::Vec2::ZERO,
            show_camera_jpeg: false,
            rendered_for: None,
            rendering: false,
            preparing: false,
            detail_pending: false,
            detail_blocked_until: 0.0,
            spp_pending: None,
            spp_delivered: Default::default(),
            kept_view: None,
            held_logged: None,
            hold_jpeg: None,
            lens_profiles: Default::default(),
            spp_due: None,
            spp_settle: None,
            spp_prefetching: None,
            fill_prefetch: Default::default(),
            stress: stress::Stress::from_env(),
            edit_log: stress::EditLog::from_env(),
            spp_early: None,
            spp_counts: None,
            spp_cancel: engine::live::Cancel::new(),
            spp_seconds: None,
            refine: Refine::None,
            open_generation: engine::live::Counter::new(0),
            shown_doc: Default::default(),
            view_changed_at: 0.0,
            history: history::History::default(),
            turn_undo: Default::default(),
            turn_ops: 0,
            strip_ext: None,
            strip_click_was: None,
            strip_follow_lib: None,
            strip_seen: Vec::new(),
            strip_follow: None,
            darkroom: darkroom::State::default(),
            committed: None,
            clipboard: None,
            copy_groups: paste::Groups::default(),
            copy_dialog: false,
            copy_from: None,
            presets: presets::load(),
            preset_undo: Vec::new(),
            new_preset_name: String::new(),
            confirm_delete: false,
            delete_info: None,
            delete_missing: true,
            delete_done_reload: false,
            reset_after_reload: false,
            delete_neighbor: None,
            copy_pending: None,
            delete_selection: None,
            tool_open: None,
            export_count: 1,
            export_gain_map: true,
            export_original: false,
            export_original_sidecars: true,
            export_pair: Default::default(),
            export_color_space: serde_json::from_value(library::settings::value("exportColorSpace")).unwrap_or_default(),
            export_options: serde_json::from_value(library::settings::value("exportOptions")).unwrap_or_default(),
            export_as_print: false,
            export_limit_size: library::settings::value("exportLimitSize").as_bool().unwrap_or(false),
            export_upscale: library::settings::value("exportUpscale").as_bool().unwrap_or(false),
            export_resize: library::settings::value("exportResize").as_str().and_then(develop::resize::ResizeFilter::from_key).unwrap_or_default(),
            export_sharpen: serde_json::from_value(library::settings::value("exportSharpen")).unwrap_or_default(),
            export_size: develop::export::OutputSize::from_json(library::settings::value("exportSize")).unwrap_or(develop::export::OutputSize::LongEdge(2048)),
            delete_jpegs: true,
            compare: false,
            show_before: false,
            before: Default::default(),
            panes: Default::default(),
            apple: Default::default(),
            look_compare: Default::default(),
            cmp: Default::default(),
            show_clipping: false,
            show_faces: engine::env::var_os("GRAINEO_FACES").is_some(),
            show_focus: engine::env::var_os("GRAINEO_FOCUS").is_some(),
            developed_tex: None,
            developed_stored: None,
            thumbs_done: Arc::default(),
            thumb_newest: HashMap::new(),
            thumb_store_newest: HashMap::new(),
            thumb_generation: 0,
            browse: browse::Browse::default(),
            preload_running: Vec::new(),
            preload_image: None,
            preload_cancel: engine::live::Cancel::new(),
            faces_cache: None,
            faces_search: None,
            faces_tried: Default::default(),
            faces_names: Vec::new(),
            scope: app_file("view.txt").and_then(|f| sysdirs::vfs::read_to_string(f).ok()).map(|s| lr::Scope::from_key(&s)).unwrap_or_default(),
            dev_scope: app_file("develop-view.txt")
                .and_then(|f| sysdirs::vfs::read_to_string(f).ok())
                .map_or(0, |s| match legacy_names::translate(legacy_names::app::DEVELOP_SCOPE, s.trim()) {
                    "parade" => 1,
                    "waveform" => 2,
                    "vectorscope" => 3,
                    _ => 0,
                }),
            info_level: 2,
            info_level_before: 0,
            info_bar_avoid: Vec::new(),
            info_bar_rect: None,
            info_bar_at: None,
            notes: activity::Notes::default(),
            export_items: Vec::new(),
            export_failures: Vec::new(),
            show_top: true,
            show_filmstrip: true,
            left: Default::default(),
            left_drawn_view: None,
            narrow: if cfg!(test) { narrow_window::Auto::used_up() } else { Default::default() },
            show_right: true,
            lights: 0,
            screen_mode: 0,
            preview_full: None,
            panels_saved: None,
            right_empty_checked: false,
            right_held_empty: false,
            interface_saved: None,
            panel_widths: Default::default(),
            panel_now: Default::default(),
            image_rect: None,
            tab_pressed: None,
            loupe: false,
            loupe_moved_at: 0.0,
            film_previews: Default::default(),
            profile_export: None,
            export_probe: None,
            list_remaps: Vec::new(),
            film_hover: false,
            film_hover_left: None,
            profile_browser: false,
            profile_choice: film_look::State::load(),
            favorites: film_look::load_favorites(),
            strip_scroll: 0.0,
            strip_info: strip_marks::remembered(),
            strip_active: None,
            strip_compared: 0,
            strip_source: 0,
            strip_height: library::settings::value("filmstripHeight").as_f64().map_or(filmstrip_layout::PANEL_DEFAULT, |h| (h as f32).clamp(filmstrip_layout::PANEL_MIN, filmstrip_layout::PANEL_MAX)),
            strip_layout: None,
            test_open: None,
            print_room: Default::default(),
            slideshow: Default::default(),
            loupe_scale: 1.0,
            loupe_hint_at: 0.0,
            loupe_scroll: 0.0,
            peek: [false; 4],
            peeks: Default::default(),
            panel_rects: [None; 4],
            rail_active_rect: None,
            spp_expected: SPP_EXPECTED_SECS,
            spp_wait: SPP_DELAY_SECS,
            spp_open_key: None,
            refine_retries: 0,
            selected_at: None,
            saved: HashMap::new(),
            autosave: Default::default(),
            sidecars_ahead: Arc::default(),
            sidecars_pending: std::collections::HashSet::new(),
            shown_at: 0.0,
            detail_wants_spp: None,
            spp_window_pending: None,
            spp_parts: Vec::new(),
            view_way: None,
            crop_mode: None,
            upright_msg: None,
            persp_grid_until: f64::NEG_INFINITY,
            straighten: false,
            straighten_from: None,
            straighten_drag: false,
            right_line: Default::default(),
            geo_tool: Default::default(),
            guides_ui: Default::default(),
            wide_ui: Default::default(),
            crop_raster: Default::default(),
            crop_rotate_start: None,
            show_toolbar: true,
            toolbar_gap: 0.0,
            toolbar_widths: Default::default(),
            zoom_compact: false,
            zoom_narrow: false,
            brand: brand::Brand::new(),
            pending_paste: false,
            menu: if cfg!(test) { None } else { menu::AppMenu::install(ctx) },
            hsl_tab: 1,
            curve_channel: 0,
            crop_aspect: None,
            crop_memory: Default::default(),
            crop_photo: None,
            crop_drag: None,
            hover_preset: None,
            preset_images: Default::default(),
            hover_tex: None,
            preset_cursor: None,
            show_shortcuts: false,
            one_to_one: 3.0,
            fit_size: egui::Vec2::ZERO,
            view_size: egui::Vec2::ZERO,
            readout: None,
            readout_src: None,
            scope_glide: Default::default(),
            wb_picker: false,
            wb_pick: wb_picker::State::default(),
            measure: false,
            measure_start: None,
            measure_rect: None,
            stats: None,
            layers_status: String::new(),
            layers_flat: false,
            camf: camf_view::CamfInspector::default(),
            sensor_raw: sensor_raw::SensorRaw::default(),
            display: photo_display::State::default(),
            hdr_out: hdr_output_ui::Preview::new(),
            video: video_ui::Player::default(),
            video_view: None,
            full_job: None,
            weak_rest: Default::default(),
            edit_generation: engine::live::Counter::new(0),
            full_failed: None,
            full_waiting: None,
            detail_settings_since: None,
            detail_unsharp_since: None,
            detail_spinner: (0.0, 0.0),
            quiet_spinners: [(0.0, 0.0, None); 2],
            grid: false,
            grid_size: 190.0,
            grid_cols: 1,
            export_format: Format::Jpeg { quality: 92 },
            export_engine: Engine::Spp,
            export_dir: None,
            export_naming: serde_json::from_value(library::settings::value("exportNaming")).unwrap_or_default(),
            export_names_ui: Default::default(),
            export_status: String::new(),
            exporting: false,
            show_export: false,
            export_scope: 0,
            export_progress: (0, 0),
            export_after: Default::default(),
            export_first_written: None,
            // the previous run ended with a crash: say so once and offer the report (details in the crash log)
            status: if crash_log::take_notice() {
                bug_report::open(true);
                crate::tr("Zuletzt unerwartet beendet – Hilfe → Fehler melden …").to_string()
            } else {
                String::new()
            },
            lib: library_ui::LibraryView::new(ctx),
            source_version: u64::MAX,
            not_developable: None,
            damaged: None,
            offline_zoom: (0, 1.0, egui::Vec2::ZERO),
            tool_tab: workspace::ToolTab::Info,
            navigation: media_library::Navigation::new(ctx.clone()),
            scroll_trackpad: false,
            multi_base: None,
            multi: Default::default(),
            auto_multi: Default::default(),
            auto_pending: None,
            thumbnails_valid: engine::live::Counter::new(0),
            thumbnails_pending: std::collections::BTreeSet::new(),
            rough_views_checked: false,
            pending_thumb: None,
            pending_wide: None,
            thumbnails_running: std::collections::BTreeSet::new(),
            develop_turn: Default::default(),
        };
        // Export defaults from the preferences (⌘, → Export)
        let ev = library::settings::value("export");
        if !ev.is_null() {
            app.export_format = match ev["format"].as_str() {
                Some("tiff") => Format::Tiff16,
                Some("dng") => Format::Dng,
                Some("jxl") => Format::JXL_DEFAULT,
                Some("webp") => Format::WEBP_DEFAULT,
                _ => Format::Jpeg { quality: ev["quality"].as_u64().unwrap_or(92).clamp(1, 100) as u8 },
            };
            app.export_engine = if ev["engine"] == "own" { Engine::Own } else { Engine::Spp };
        }
        app.export_after = export_after::AfterExport::load();
        // the export folder chosen last (a folder opened below suggests its own "export" folder instead)
        app.export_dir = library::settings::value("exportDir").as_str().filter(|d| !d.is_empty()).map(PathBuf::from).filter(|d| library::write_target::check(d).is_ok());
        // The image source is the library's (last chosen source). A folder or file
        // from the command line (test runs) is shown like ⌘O as "Browse folder".
        // Test hook GRAINEO_IMAGE=<path to a file> (as the scripts use it) behaves like that file on the command line;
        // GRAINEO_IMAGE=<number> stays the index in the filmstrip (below). Before 0.108 a path was silently ignored and
        // the develop view showed the last chosen photo.
        let image_path = engine::env::var("GRAINEO_IMAGE").ok().filter(|v| v.trim().parse::<usize>().is_err()).map(PathBuf::from).filter(|p| p.is_file());
        let arg = std::env::args().nth(1).map(PathBuf::from).filter(|p| p.exists()).or(image_path);
        if let Some(p) = arg {
            // before the window: listed at once, like before (the scripts and the first frame expect the photos)
            app.lib.view_list_now = true;
            app.open_path(p);
            app.lib.view_list_now = false;
        }
        app.sync_source(true);
        // Windows: an Explorer menu entry that starts another graineo.exe (the unzipped folder was moved) follows
        if library::platform::explorer_menu::AVAILABLE {
            let label = crate::tr(prefs::EXPLORER_MENU_LABEL).to_string();
            let _ = sysdirs::thread::Builder::new().name("explorer-menu".into()).spawn(move || library::platform::explorer_menu::renew(&label));
        }
        if !app.entries.is_empty() { app.status.clear(); }
        // Test hook: GRAINEO_IMAGE=<no. in filmstrip> activates this image
        let test_image = engine::env::var("GRAINEO_IMAGE").ok().and_then(|v| v.parse::<usize>().ok()).filter(|&i| i < app.entries.len());
        if let Some(i) = test_image {
            let b = app.entries[i].image;
            app.lib.set_active(b);
        }
        // Test hook: GRAINEO_SELECTION="0,2,3" selects these images in the filmstrip and in the grid of the library (after
        // GRAINEO_IMAGE, which would clear it); the main photo is GRAINEO_IMAGE if it is one of them, otherwise the first
        if let Ok(v) = engine::env::var("GRAINEO_SELECTION") {
            let chosen: Vec<usize> = v.split(',').filter_map(|t| t.trim().parse::<usize>().ok()).filter(|&i| i < app.entries.len()).collect();
            for &i in &chosen {
                app.entries[i].selected = true;
            }
            if let Some(&first) = chosen.first() {
                let main = test_image.filter(|i| chosen.contains(i)).unwrap_or(first);
                let images: Vec<i64> = chosen.iter().map(|&i| app.entries[i].image).collect();
                app.lib.set_selection(app.entries[main].image, &images);
            }
        }
        app.restore_panels();
        app.restore_interface();
        // Test hook (own data folder only): GRAINEO_LIGHTS=1|2 starts with the lights dimmed / off (screenshots of the
        // lights switch and its steps)
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            if let Some(l) = engine::env::var("GRAINEO_LIGHTS").ok().and_then(|v| v.parse::<u8>().ok()) {
                app.lights = l.min(2);
            }
            // GRAINEO_INFO_LEVEL=0…3: the info bar's level at the start (screenshots of its rows)
            if let Some(l) = engine::env::var("GRAINEO_INFO_LEVEL").ok().and_then(|v| v.parse::<u8>().ok()) {
                app.info_level = l.min(3);
            }
            // GRAINEO_PANELS="left=0,right=0": side panels closed at the start (the left spine, the rail alone)
            if let Ok(v) = engine::env::var("GRAINEO_PANELS") {
                for part in v.split(',') {
                    match part.trim() {
                        "left=0" => app.set_left_open(false),
                        "right=0" => app.show_right = false,
                        _ => {}
                    }
                }
                // a test start is not the user's choice: not written to the settings
                app.panels_changed_by_the_app();
            }
        }
        // Test hook: start with the Sensor module or grid (GRAINEO_TAB=sensor|film|grid|crop|about|prefs|zoom|library|develop|darkroom…)
        match engine::env::var("GRAINEO_TAB").as_deref() {
            Ok("sensor") => app.tab = Tab::Sensor,
            Ok("film" | "look") => { app.tab = Tab::Develop; app.tool_open = Some(workspace::ToolTab::FilmLook); app.profile_browser = true; app.profile_choice.area = film_look::Area::Look; }
            Ok("crop") => { app.tab = Tab::Develop; app.test_open = Some("crop"); }
            Ok("align") => { app.tab = Tab::Develop; app.test_open = Some("align"); }
            Ok("perspective") => { app.tab = Tab::Develop; app.test_open = Some("perspective"); }
            Ok("guides") => { app.tab = Tab::Develop; app.test_open = Some("guides"); }
            Ok("wide") => { app.tab = Tab::Develop; app.test_open = Some("wide"); }
            Ok("about") => app.brand.show_about(),
            Ok("prefs") => app.test_open = Some("prefs"),
            Ok(t) if t.starts_with("prefs:") => prefs::open_section(&t[6..]),
            Ok("zoom") => { app.tab = Tab::Develop; app.test_open = Some("zoom"); }
            Ok("print") => { app.tab = Tab::Develop; app.test_open = Some("print"); }
            Ok("grid") => app.grid = true,
            Ok("export") => app.show_export = true,
            Ok("library") => app.tab = Tab::Library,
            Ok("develop") => app.tab = Tab::Develop,
            Ok("darkroom") => {
                app.tab = Tab::Develop;
                app.darkroom.active = true;
                if let Ok(f) = engine::env::var("GRAINEO_DARKROOM_FILM") { app.darkroom.test_film(&f); }
                // with GRAINEO_ZOOM=<factor>: zoomed in as with GRAINEO_TAB=zoom (screenshots of the film shelf's crops)
                if engine::env::var_os("GRAINEO_ZOOM").is_some() { app.test_open = Some("zoom"); }
            }
            Ok("darkroom-compare") => {
                app.tab = Tab::Develop;
                app.darkroom.active = true;
                if let Ok(f) = engine::env::var("GRAINEO_DARKROOM_FILM") { app.darkroom.test_film(&f); }
                match engine::env::var("GRAINEO_DARKROOM_COMPARE") {
                    Ok(b) if !b.is_empty() => { app.darkroom.compare.without_film(); app.darkroom.compare.test_b = Some(b); }
                    _ => app.darkroom.compare.without_film(),
                }
            }
            Ok("darkroom-tools") if engine::env::var_os("GRAINEO_DATA_DIR").is_some() => {
                app.tab=Tab::Develop;app.darkroom.active=true;app.darkroom.advanced_open=Some(true);
                app.darkroom.probe_light.an=engine::env::var("GRAINEO_DARKROOM_TEST_PROBE").as_deref()==Ok("1");
                if let Ok(f)=engine::env::var("GRAINEO_DARKROOM_FILM"){app.darkroom.test_film(&f);}
            }
            Ok("darkroom-zones") => {
                app.tab = Tab::Develop;
                app.darkroom.active = true;
                app.darkroom.zones.an = true;
                if let Ok(f) = engine::env::var("GRAINEO_DARKROOM_FILM") { app.darkroom.test_film(&f); }
            }
            Ok("darkroom-border") => {
                app.darkroom.tool = darkroom_panel::Tool::Print;
                app.darkroom.test_scroll_border = true;
                app.tab = Tab::Develop;
                app.darkroom.active = true;
                app.darkroom.on_paper = engine::env::var("GRAINEO_DARKROOM_ON_PAPER").is_ok_and(|v| v == "1");
                if let Ok(f) = engine::env::var("GRAINEO_DARKROOM_FILM") { app.darkroom.test_film(&f); }
                if let Ok(r) = engine::env::var("GRAINEO_DARKROOM_BORDER") {
                    let v: Vec<f32> = r.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if v.len() >= 3 { app.darkroom.test_border(v[0], v[1], v[2]); }
                }
            }
            Ok("darkroom-dodge") => {
                app.darkroom.tool = darkroom_panel::Tool::Dodge;
                app.tab = Tab::Develop;
                app.darkroom.active = true;
                if let Ok(f) = engine::env::var("GRAINEO_DARKROOM_FILM") { app.darkroom.test_film(&f); }
                if let Ok(r) = engine::env::var("GRAINEO_DARKROOM_DODGE") {
                    let v: Vec<f32> = r.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if v.len() >= 2 { app.darkroom.test_dodge(v[0] as usize, v[1]); }
                }
            }
            Ok("darkroom-recipes") => {
                app.tab = Tab::Develop;
                app.darkroom.active = true;
                app.darkroom.recipes.opened = true;
                if let Ok(f) = engine::env::var("GRAINEO_DARKROOM_FILM") { app.darkroom.test_film(&f); }
            }
            Ok("darkroom-contact") => {
                app.tab = Tab::Develop;
                app.darkroom.active = true;
                app.contact_view(true);
                if let Ok(f) = engine::env::var("GRAINEO_DARKROOM_FILM") { app.darkroom.test_film(&f); }
            }
            Ok("darkroom-card") => { app.tab = Tab::Develop; app.darkroom.active = true; app.darkroom.test_card("fujifilm_acros_100_ii"); }
            Ok("darkroom-paper") => { app.tab = Tab::Develop; app.darkroom.active = true; app.darkroom.test_card("ilford_multigrade_fb_classic"); }
            Ok("info") => { app.tab = Tab::Develop; app.tool_tab = workspace::ToolTab::Info; }
            Ok("edit") => { app.tab = Tab::Develop; app.tool_tab = workspace::ToolTab::Edit; }
            Ok("filmlook") => { app.tab = Tab::Develop; app.tool_open = Some(workspace::ToolTab::FilmLook); }
            Ok("masks") => { app.tab = Tab::Develop; app.tool_open = Some(workspace::ToolTab::Masks); }
            Ok("retouch") => { app.tab = Tab::Develop; app.tool_open = Some(workspace::ToolTab::Retouch); }
            Ok("versions") => { app.tab = Tab::Develop; app.tool_open = Some(workspace::ToolTab::Versions); }
            Ok("merge") => { app.tab = Tab::Develop; app.tool_open = Some(workspace::ToolTab::Merge); }
            Ok("presets") => { app.tab = Tab::Develop; app.tool_open = Some(workspace::ToolTab::Presets); }
            Ok("loupe") => {
                app.tab = Tab::Library;
                app.lib.loupe = true;
            }
            // without test hook: last used module (Library or Develop)
            // (the app starts in the grid; "develop" in module.txt opens the last active photo in the single view – earlier this
            // value was saved but never applied, the app always started in the grid)
            // Never in unit tests: they share one data folder and this process-wide switch, so another test's
            // "develop" made a test's app leave the grid on its own (flaky `grid_preview_follows_the_edit`).
            _ if !cfg!(test) && std::env::args().nth(1).is_none() && file_migration::start_module().is_some_and(|m| m == "develop") => {
                // the filmstrip is filled only in the first frames: switch there (workspace::restore_view)
                workspace::RESTORE_SINGLE.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            _ => {}
        }
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            if engine::env::var("GRAINEO_DARKROOM_LEFT").as_deref() == Ok("1") {
                app.darkroom.tool = darkroom_panel::Tool::Negative;
            }
            if let Some(t) = engine::env::var("GRAINEO_DARKROOM_TOOL").ok().and_then(|v| darkroom_panel::Tool::from_key(&v)) {
                app.darkroom.tool = t;
            }
            app.darkroom.recipes.drawer = engine::env::var("GRAINEO_DARKROOM_DRAWER").is_ok_and(|v| v == "1");
        }
        if !app.in_grid() && engine::env::var("GRAINEO_TAB").as_deref() != Ok("info") {
            app.tool_tab = workspace::ToolTab::Edit;
        }
        app
    }

    /// Open folder (⌘O): shown in the library as a source ("Browse folder") –
    /// Develop always shows exactly the library's list.
    fn open_folder(&mut self, dir: PathBuf) {
        recent_folders::record(&dir);
        self.open_folder_inner(dir);
    }

    /// Folder `i` of "Zuletzt angesehen" (menu, start screen): opened like ⌘O, or a clear note when its drive is not
    /// connected (`recent_folders.rs`).
    fn open_recent(&mut self, i: usize) {
        match recent_folders::target(i) {
            Ok(dir) => {
                self.open_folder(dir);
            }
            Err((title, subject)) => self.notes.fault(activity::Fault { title, cause: recent_folders::offline_tip().into(), subject, reveal: None, retry: None }),
        }
    }

    /// A folder or photo from the command line or handed over by a second start: shown like ⌘O (a photo: its
    /// folder, the photo active).
    fn open_path(&mut self, p: PathBuf) {
        let o = open_request::classify(&p);
        self.open_classified(o);
    }

    /// Show a path whose kind is known (see `open_request`).
    fn open_classified(&mut self, o: open_request::Opened) {
        match o {
            open_request::Opened::Folder(p) => self.open_folder(p),
            open_request::Opened::Photo(dir, p) => {
                recent_folders::record(&dir);
                self.save_current();
                self.lib.browse_folder(&dir, Some(&p));
                self.export_dir = export_default(&dir);
                self.folder = Some(dir);
            }
            open_request::Opened::Missing(p) => log(&format!("open: not reachable: {}", p.display())),
        }
    }

    /// Paths handed over by a second start (`library::instance_lock::hand_over`): a quiet thread looks for the request
    /// file once a second and wakes the window only when there is one.
    fn open_requests(&mut self, ctx: &egui::Context) {
        static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        static WATCH: std::sync::Once = std::sync::Once::new();
        // a second program start hands its path over through a file (no second start in a browser: the page chooses
        // the folder, `open_request::push`)
        #[cfg(not(target_family = "wasm"))]
        WATCH.call_once(|| {
            let (ctx, file) = (ctx.clone(), library::instance_lock::request_path(&library::real_db_path()));
            let _ = sysdirs::thread::Builder::new().name("open-requests".into()).spawn(move || loop {
                sysdirs::thread::sleep(std::time::Duration::from_secs(1));
                if file.exists() && !WAITING.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    ctx.request_repaint();
                }
            });
        });
        // the browser page reported on its storage (web version, browser.rs)
        if let Some(t) = browser::take_notice() {
            self.status = t;
        }
        browser::clear_dialog(ctx);
        core_restart::banner(ctx);
        // what the path is was found out in the background (a hanging network drive must not freeze the window)
        for o in open_request::take() {
            let shown = !matches!(o, open_request::Opened::Missing(_));
            self.open_classified(o);
            if !shown {
                continue;
            }
            self.sync_source(true);
            self.to_grid();
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if !WAITING.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if let Some(p) = library::instance_lock::take_request(&library::real_db_path()) {
            log(&format!("open request from a second start: {}", p.display()));
            open_request::start(p, ctx);
        }
    }

    fn open_folder_inner(&mut self, dir: PathBuf) {
        self.save_current();
        self.lib.browse_folder(&dir, None);
        self.export_dir = export_default(&dir);
        self.folder = Some(dir);
        self.sync_source(true);
        if !self.entries.is_empty() { self.status.clear(); }
    }

    /// Read an entry's settings from the sidecar on demand.
    fn ensure_entry(&mut self, i: usize) {
        let opened = self.entries.get(i).is_some_and(|e| self.lib.rating_pending(e.image));
        let Some(e) = self.entries.get_mut(i) else { return };
        if e.loaded {
            return;
        }
        let (settings, meta, stored) = sidecar::load_entry(&e.path, e.copy.as_deref());
        self.apply_sidecar(i, settings, meta, stored, opened);
    }

    /// Settings and rating read from the sidecar into the entry (see [`Self::ensure_entry`]).
    fn apply_sidecar(&mut self, i: usize, settings: Settings, meta: engine::meta::Meta, stored: bool, opened: bool) {
        let Some(e) = self.entries.get_mut(i) else { return };
        self.saved.insert(e.image, (sidecar_settings(&settings), meta.clone()));
        e.settings = settings;
        rawdev::film_profiles::remember_reference(&mut e.settings);
        // Rating: the sidecar is the source of truth (the library is only an index) – unless
        // a rating that was just set is still being written
        if !opened && (stored || meta != engine::meta::Meta::default()) {
            e.meta = meta;
        }
        e.stored = stored;
        e.loaded = true;
    }

    /// Shared image source: filmstrip = visible list of the library, active image =
    /// active image of the library. `force`: rebuild the list even without a new state.
    fn sync_source(&mut self, force: bool) {
        let snapshot = self.lib.list_version();
        if force || snapshot != self.source_version {
            let _t = frame_watch::section("develop list");
            self.source_version = snapshot;
            // a change of the open photo not saved yet goes to the library before the list is rebuilt: the photo may
            // not be in the new list (filter, interim reload during a sync), and its entry is dropped with the old list
            self.save_if_unsaved();
            // "edited" marks of the photos not loaded in this session (read in the background)
            edit_marks::refresh(&self.egui_ctx);
            let list = self.lib.list();
            let alt = std::mem::take(&mut self.entries);
            let mut alt_pos: HashMap<i64, usize> = alt.iter().enumerate().map(|(i, e)| (e.image, i)).collect();
            let mut alt_entries: Vec<Option<Entry>> = alt.into_iter().map(Some).collect();
            let mut new_from_old: HashMap<usize, usize> = HashMap::new();
            self.entries = list
                .into_iter()
                .enumerate()
                .map(|(i, q)| {
                    let meta = engine::meta::Meta { rating: q.stars, flag: engine::meta::Flag::from_i8(q.flag), label: q.label };
                    // a merged photo is shown without ".dng" (it is no file; the extension comes with the export)
                    let shown = library::merge::shown_name(&q.name, q.state as i64);
                    let display = match &q.copy {
                        Some(k) => format!("{shown} · {k}"),
                        None => shown,
                    };
                    if let Some(old) = alt_pos.remove(&q.image).and_then(|k| {
                        new_from_old.insert(k, i);
                        alt_entries[k].take()
                    }) {
                        return Entry { meta: if old.loaded { old.meta } else { meta }, path: q.path, name: display, format: q.format, state: q.state, aspect: if old.aspect_checked { old.aspect } else { q.aspect.unwrap_or(old.aspect) }, ..old };
                    }
                    Entry::new(q)
                })
                .collect();
            // photos loaded in this session that left the list keep their "edited" mark for when they come back
            for e in alt_entries.iter().flatten().filter(|e| e.loaded) {
                edit_marks::note(e.file, e.copy.as_deref(), binning_ui::edited(&e.settings).then(|| e.settings.film.is_active()));
            }
            // Update indices (image, cache, history); discard what was lost
            let map = |i: usize| new_from_old.get(&i).copied();
            // Indices shifted or images dropped: new list state for running jobs
            if new_from_old.len() != alt_entries.len() || new_from_old.iter().any(|(a, n)| a != n) {
                let e = self.worker.epoch.fetch_add(1, Ordering::SeqCst);
                self.list_remaps.push((e, new_from_old.clone()));
                if self.list_remaps.len() > 64 {
                    self.list_remaps.remove(0);
                }
            }
            // what is loaded must belong to the photo of its new entry (same file), never only to the index
            let belongs = |entries: &[Entry], n: usize, l: &Loaded| entries.get(n).is_some_and(|e| e.path == l.path);
            if let Some(c) = self.current.take() {
                match map(c.index).filter(|&n| belongs(&self.entries, n, &c.loaded)) {
                    Some(n) => self.current = Some(Current { index: n, ..c }),
                    None => {
                        // Image is no longer in the list: settings stay saved
                        self.rendered_for = None;
                        self.display.clear();
                        self.hdr_out.clear();
                    }
                }
            }
            self.loading = self.loading.and_then(map);
            if self.loading.is_none() {
                self.open_generation.bump();
            }
            self.cache = std::mem::take(&mut self.cache).into_iter().filter_map(|(i, l)| map(i).filter(|&n| belongs(&self.entries, n, &l)).map(|n| (n, l))).collect();
            // everything else that refers to an image by its index follows it into the new list (or is dropped):
            // a preload still marked as running under an old index otherwise made a click on the photo now at that index
            // wait forever, and its cancel flag hit the wrong photo
            self.preload_running = std::mem::take(&mut self.preload_running).into_iter().filter_map(map).collect();
            self.prefetch_flags = std::mem::take(&mut self.prefetch_flags)
                .into_iter()
                .filter_map(|(i, flag)| match map(i) {
                    Some(n) => Some((n, flag)),
                    None => {
                        flag.cancel();
                        None
                    }
                })
                .collect();
            self.browse.remap(&map);
            self.pending_thumb = self.pending_thumb.take().and_then(|(i, s, w, h, rgb)| map(i).map(|n| (n, s, w, h, rgb)));
            self.pending_wide = self.pending_wide.take().and_then(|(i, s)| map(i).map(|n| (n, s)));
            self.not_developable = self.not_developable.and_then(map);
            self.damaged = self.damaged.and_then(map);
            self.committed = self.committed.take().and_then(|(i, s)| map(i).map(|n| (n, s)));
            self.rendered_for = self.rendered_for.take().and_then(|(i, s)| map(i).map(|n| (n, s)));
            self.panes.reset();
            self.film_previews.remap(&map);
            if let Some((_, cancel)) = self.spp_prefetching.take() {
                cancel.cancel();
            }
            self.spp_early = self.spp_early.and_then(map);
            self.spp_counts = None;
            self.selected_at = None;
            if self.export_dir.is_none() {
                self.export_dir = self.entries.first().and_then(|e| e.path.parent().and_then(export_default));
            }
        }
        // open the active image: in single view, in the grid for the "Edit" tab
        if self.tab != Tab::Library || (self.tool_tab.editing() && self.show_right) {
            if let Some(b) = self.lib.active_image() {
                let shown = self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable);
                if shown.is_none_or(|i| self.entries.get(i).is_none_or(|e| e.image != b)) {
                    if let Some(i) = self.entries.iter().position(|e| e.image == b) {
                        self.select(i, false);
                    }
                }
            } else if self.current.is_none() && self.loading.is_none() && !self.entries.is_empty() {
                self.select(0, false);
            }
        }
    }

    /// Switch image. `keep_view`: keep zoom and crop (⌥ + arrow).
    fn select(&mut self, index: usize, keep_view: bool) {
        if index >= self.entries.len() || self.loading == Some(index) || self.current.as_ref().is_some_and(|c| c.index == index) {
            return;
        }
        let _t = frame_watch::section("select");
        {
            let _t = frame_watch::section("select: save");
            self.save_current();
        }
        {
            let _t = frame_watch::section("select: sidecar");
            self.ensure_entry(index);
        }
        // shared image source: the library shows the same active image
        self.lib.set_active(self.entries[index].image);
        if !engine::image_kind::of(&self.entries[index].path).editable() || !developable_state(self.entries[index].state) {
            // not developable (JPEG, video …) or unreachable: thumbnail stays
            if let Some(old) = self.current.take() {
                self.cache.retain(|(i, _)| *i != old.index);
                self.cache.push((old.index, old.loaded));
            }
            self.loading = None;
            self.open_generation.bump();
            // the badge in the image says why (and a missing original is a condition of the photo, see
            // `photo_notices`) – no message
            self.status = String::new();
            self.not_developable = Some(index);
            return;
        }
        self.not_developable = None;
        self.damaged = None;
        if self.kept_view.as_ref().is_some_and(|(p, _)| *p != self.entries[index].path) {
            self.kept_view = None;
        }
        self.hold_jpeg = None;
        log(&format!("select {index}"));
        self.selected_at = Some((index, self.now()));
        self.browse.switched(self.now());
        pools::foreground::note_browsing();
        self.browse.open_due = None;
        self.browse.full_due = None;
        self.browse.hold = None;
        self.request_large_ahead(index);
        self.try_hold(index);
        // If exactly this image is currently being preloaded (e.g. on the first click in the grid), the click waits for it instead of reloading
        let waiting = self.preload_running.contains(&index);
        self.spp_cancel.cancel();
        if let Some((_, _, cancel)) = self.spp_window_pending.take() {
            cancel.cancel();
        }
        // preloads of the new image and its near neighbours keep running (they are needed next)
        self.cancel_prefetches(|n| n.abs_diff(index) <= PREFETCH_REACH);
        self.spp_pending = None;
        // early computation of the previous image is cancelled – never leave the flag set
        self.spp_early = None;
        self.spp_counts = None;
        self.spp_due = None;
        self.spp_settle = None;
        self.spp_seconds = None;
        self.spp_wait = SPP_DELAY_SECS;
        self.refine = Refine::None;
        self.refine_retries = 0;
        self.prefetch_due = None;
        self.detail_pending = false;
        self.cancel_full_job();
        self.full_failed = None;
        self.detail_unsharp_since = None;
        if !keep_view {
            self.zoom = 1.0;
            self.pan = egui::Vec2::ZERO;
        }
        // Previous image into the cache (without large full-resolution data)
        if let Some(old) = self.current.take() {
            // the engine releases its large data (never waiting for the session in the UI thread)
            self.shown_doc.clear();
            self.worker.send(Job::release(&old.loaded, &self.shown_doc));
            self.cache.retain(|(i, _)| *i != old.index);
            self.cache.push((old.index, old.loaded));
        }
        self.trim_cache(index);
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("engine docs: {} registered, {} cached", engine::docs::count(), self.cache.len());
        }
        self.open_generation.bump();
        self.weak_rest.photo_changed();
        // a preloaded photo with another binning (settings changed since) is opened again
        self.cache.retain(|(i, l)| *i != index || (binning_ui::fits(l, &self.entries[index].settings) && apple_raw::engine_fits(l, &self.entries[index].settings)));
        if let Some(pos) = self.cache.iter().position(|(i, _)| *i == index) {
            let (_, loaded) = self.cache.remove(pos);
            self.loading = None;
            self.show(index, loaded);
            return;
        }
        self.loading = Some(index);
        if waiting {
            self.status = crate::trf!("Lade {a} …", a = self.entries[index].name);
            return;
        }
        // the selected image is opened: nothing else reads RAWs meanwhile (preloads compete for processor and NAS)
        self.cancel_prefetches(|n| n == index);
        // Sigma X3F chosen on its own (not while paging): opened at once, as the user waits for exactly this photo
        // (measured: the dwell cost 0.25–0.4 s until the first picture, the stored preview of other formats hides it)
        if engine::image_kind::of(&self.entries[index].path) == engine::image_kind::ImageKind::Foveon && !self.browse.paging(self.now()) {
            self.start_open(index);
            return;
        }
        // paging (and every other format): the stored preview is on screen; the photo is opened only after a short
        // dwell (paging on cancels it), so paging past a photo reads and computes nothing for it
        self.status = crate::trf!("Lade {a} …", a = self.entries[index].name);
        self.browse.open_due = Some((index, self.now() + browse::OPEN_DWELL));
        self.egui_ctx.request_repaint_after(std::time::Duration::from_secs_f64(browse::OPEN_DWELL));
    }

    /// Open the selected image (after the dwell, see [`browse::OPEN_DWELL`]).
    fn start_open(&mut self, index: usize) {
        // the photo the user looks at now: only its Sigma base goes into the disk cache (if the user stays with it)
        develop::diskcache::set_current(&self.entries[index].path);
        // Start the SPP base immediately, in parallel with opening (rather than after opening) – unless the user is
        // paging fast (then it starts once they stay, see `schedule`) or the operating mode waits for a longer dwell
        self.spp_counts = None;
        self.spp_early = None;
        let now = self.now();
        // the GPU warm-up builds the paths of the first photo's format first
        gpu_guard::note_opened(engine::image_kind::of(&self.entries[index].path));
        // (not for Classic cameras: they open with the exact view, see `engine::jobs::classic_exact_preview`)
        if engine::image_kind::of(&self.entries[index].path) == engine::image_kind::ImageKind::Foveon {
            // camera and lens (default lens rules) read in the background, never on this thread
            develop::lens::prewarm(&self.entries[index].path);
        }
        // the planner decides whether the base comes with the opening (strong computers; `detail_plan::sigma_base`)
        if detail_plan::sigma_base(&detail_plan::plan(), &self.sigma_facts(index, false)) == detail_plan::BaseStart::WithOpening
            && engine::image_kind::of(&self.entries[index].path) == engine::image_kind::ImageKind::Foveon
            // the base key needs the lens rule of the photo: without it known yet the base starts after the dwell
            && self.entries[index].settings.lens_key_ready(&self.entries[index].path)
            && self.spp_prefetching.as_ref().is_none_or(|(i, _)| *i != index)
            && !develop::quattro::is_classic_cached(&self.entries[index].path)
            // the key needs the camera class: in the browser it is known only once the photo opened
            && develop::quattro::class_known(&self.entries[index].path)
        {
            if let Some((_, cancel)) = self.spp_prefetching.take() {
                cancel.cancel();
            }
            self.spp_cancel = engine::live::Cancel::new();
            let mode = self.entries[index].settings.spp_key(&self.entries[index].path);
            self.spp_pending = Some(mode.clone());
            self.spp_early = Some(index);
            self.refine = Refine::Working { since: self.now() - SPP_DELAY_SECS };
            self.worker.send(Job::Spp {
                index,
                path: self.entries[index].path.clone(),
                id: None,
                mode,
                cancel: self.spp_cancel.clone(),
                prefetch: false,
                only: None,
            });
        }
        let e = &self.entries[index];
        self.status = crate::trf!("Lade {a} …", a = e.name);
        self.worker.send(Job::Open {
            index,
            path: e.path.clone(),
            settings: e.settings.clone(),
            copy: e.copy.clone(),
            generation: engine::live::Generation::now(&self.open_generation),
        });
    }

    /// Memory shortage of the system: preloaded neighbours leave the cache (`mem_budget.rs`). Looks every 2 s; in
    /// normal operation nothing changes. The photo on screen with its whole image stays in every case.
    fn relieve_memory(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if now - self.pressure_checked < 2.0 {
            return;
        }
        self.pressure_checked = now;
        // test aid (own data folder only): GRAINEO_PRESSURE_TEST=<s> acts as critical memory pressure from s seconds on
        let simulated = engine::env::var_os("GRAINEO_DATA_DIR")
            .and_then(|_| engine::env::var("GRAINEO_PRESSURE_TEST").ok())
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|t| now >= *t)
            .map(|_| pools::platform::Pressure::Critical);
        let pressure = simulated.unwrap_or_else(pools::platform::memory_pressure);
        // models (click selection, depth, removal) unused for a while give their memory back (`segment::model_cache`)
        segment::model_cache::trim_idle();
        if pressure == pools::platform::Pressure::Normal {
            return;
        }
        let freed = segment::model_cache::relieve(pressure == pools::platform::Pressure::Critical);
        if freed > 0 {
            log(&format!("memory pressure {pressure:?}: models released (≈ {} MB)", freed >> 20));
        }
        // card buffers resting for a later job count towards the process on unified memory: the memory book gives back
        // those kept for work ahead and those unused for a few seconds at "warn", everything resting at "critical"
        // (`pools::gpu_ledger::relieve`; a buffer in use by the photo's current work is never taken)
        pools::gpu_ledger::relieve(if pressure == pools::platform::Pressure::Critical { pools::gpu_ledger::Relief::Critical } else { pools::gpu_ledger::Relief::Warn });
        // a Sigma base computed ahead (≈ 1 GB, minutes when the system swaps) gives way at once (QA 10, H-1)
        // – unless the user went to its photo meanwhile: then it is the base the view waits for
        let shown = self.current.as_ref().map(|c| c.index);
        if let Some((i, cancel)) = self.spp_prefetching.take_if(|(i, _)| Some(*i) != shown) {
            cancel.cancel();
            log(&format!("memory pressure {pressure:?}: Sigma base ahead of {i} cancelled"));
        }
        let Some(cur) = self.current.as_ref().map(|c| c.index) else { return };
        let cached: Vec<usize> = self.cache.iter().map(|(i, _)| *i).collect();
        let drop = engine::mem_budget::cache_to_drop(pressure, &cached, cur);
        if drop.is_empty() {
            return;
        }
        log(&format!("memory pressure {pressure:?}: {} preloaded photo(s) released", drop.len()));
        if pressure == pools::platform::Pressure::Critical {
            self.cancel_prefetches(|_| false);
        }
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cache).into_iter().partition(|(i, _)| drop.contains(i));
        self.cache = kept;
        for (_, l) in gone {
            self.worker.send(Job::release_and_forget(l, &self.shown_doc));
        }
    }

    /// Limit the cache to the nearest neighbours of the target.
    fn trim_cache(&mut self, target: usize) {
        // the photos of the comparison stay (photo_compare_ui.rs, at most four)
        let keep = self.cmp.pool.clone();
        let limit = detail_plan::plan().cache_limit.max(keep.len());
        while self.cache.len() > limit {
            let Some(far) = self
                .cache
                .iter()
                .enumerate()
                .filter(|(_, (i, _))| !keep.contains(i))
                .max_by_key(|(_, (i, _))| i.abs_diff(target))
                .map(|(pos, _)| pos)
            else {
                break;
            };
            self.cache.remove(far);
        }
    }

    /// Show a loaded image.
    fn show(&mut self, index: usize, loaded: Loaded) {
        let _t = frame_watch::section("show");
        if self.entries.get(index).is_none_or(|e| e.path != loaded.path) {
            log(&format!("show {index}: loaded photo {} does not belong to this entry, discarded", loaded.path.display()));
            return;
        }
        self.shown_doc.set(loaded.doc());
        // the wide-gamut/HDR layer still holds the previous photo: it must never lie over this one
        self.display.clear();
        self.hdr_out.clear();
        // damaged Sigma file, partly rescued: a condition of the photo (yellow line in the image info, mark in the
        // toolbar), not a message
        note_damage(&loaded);
        self.status = self.entries[index].name.clone();
        let foreign = loaded.facts.is_some();
        // Non-Sigma RAW without own settings: take the initial values from Lightroom
        if foreign && !self.entries[index].stored {
            // resolved by the engine for this entry (also a virtual copy, Upright from Lightroom)
            if let Some(lr_s) = loaded.lr_start.clone() {
                let e = &mut self.entries[index];
                if e.settings == Settings::default() {
                    e.settings = Settings { view: e.settings.view, ..lr_s.clone() };
                }
                raw_app::set_start_values(&e.path, e.copy.as_deref(), &lr_s);
                // the original keeps its initial values out of the sidecar (see `raw_app::save_settings`): leaving it
                // unchanged writes nothing, so the sidecar need not be read either
                let now = sidecar_settings(&e.settings);
                if e.copy.is_none() && raw_app::start_value(&e.path, None).is_some_and(|st| st == now) {
                    if let Some(b) = self.saved.get_mut(&e.image).filter(|(s, _)| *s == sidecar_settings(&Settings::default())) {
                        b.0 = now;
                    }
                }
            }
        }
        // first opening of an unedited photo: global start-value preferences and the camera default on top
        // (camera_defaults.rs; the file is read once, nothing waits here)
        {
            let e = &self.entries[index];
            if let Some(new) = crate::camera_defaults::first_show(&loaded, e.stored, e.loaded, e.copy.is_some(), &e.path, &e.settings) {
                let e = &mut self.entries[index];
                e.settings = new;
                e.stored = true;
            }
        }
        let has_spp = loaded.previews.spp.is_some();
        self.shown_at = self.now();
        if let Some((i, t)) = self.selected_at.filter(|(i, _)| *i == index) {
            log(&format!("time: {i} shown after {:.0} ms{}", (self.now() - t) * 1000.0, if has_spp { ", already exact" } else { "" }));
            timing_log::shown(&loaded, (self.now() - t) * 1000.0, has_spp);
        }
        self.current = Some(Current {
            index,
            image: self.entries[index].image,
            loaded,
            texture: None,
            camera_jpeg: None,
            out_hist: None,
            shown: None,
            scope_tex: None,
            wave_tex: None,
            clip_tex: None,
            detail: None,
            detail_prev: None,
            detail_kept: Default::default(),
            detail_half: None,
            detail_left: None,
            detail_hover: None,
            detail_grain: None,
            detail_grain_scale: 1,
            detail_left_scale: 1,
            fade_armed: None,
            fade: None,
        });
        self.panes.reset();
        self.look_compare.end();
        self.before.menu_open = false;
        self.rendered_for = None;
        self.committed = Some((index, Settings { view: View::Developed, ..self.entries[index].settings.clone() }));
        // the state "when opened" of the left side (compare_view.rs, `BeforeSource::Opened`): only the first time
        self.remember_opened(index);
        // the crop tool stays open on the next photo: it takes that photo's state for Esc and the remembered format
        // (a step of its own in the history)
        if self.crop_mode.is_some() && self.crop_photo != Some(self.entries[index].image) {
            self.crop_drag = None;
            self.crop_begin(index);
        }
        // the develop history of the photo and its neighbours comes from the library in the background
        let keys: Vec<history::Key> = (index.saturating_sub(1)..(index + 2).min(self.entries.len())).map(|i| self.history_key(i)).collect();
        self.history.request(keys);
        // already developed during preloading with the same settings: show immediately, without delay and without a change in appearance
        if let Some((vs, shown)) = self.current.as_mut().and_then(|c| c.loaded.prerendered.take()) {
            if vs == self.entries[index].settings {
                let ctx = self.egui_ctx.clone();
                self.apply_rendered(&ctx, index, vs, shown);
            }
        }
        let now = self.now();
        self.spp_open_key = Some((index, self.entries[index].settings.spp_key(&self.entries[index].path)));
        if has_spp {
            // SPP preview from the cache, or opened exact (Classic) – done; full resolution only when needed. The base
            // job started with the click is not needed any more.
            if self.spp_early == Some(index) {
                self.spp_cancel.cancel();
                self.spp_early = None;
                self.spp_pending = None;
                self.spp_counts = None;
            }
            photo_state::clear(&self.entries[index].path, photo_state::Kind::SigmaExact);
            self.refine = Refine::None;
            self.prefetch_due = Some(now + 0.3);
        } else if self.spp_early == Some(index) {
            // already running since the click; apply finished counts right away
            if let Some((i, mode, counts, seconds)) = self.spp_counts.take() {
                if i == index {
                    let loaded = &self.current.as_ref().unwrap().loaded;
                    if loaded.previews.sigma {
                        self.worker.send(Job::SppInstall { index, id: loaded.doc(), mode, counts, seconds });
                    }
                }
            }
        } else if self.spp_prefetching.as_ref().is_some_and(|(i, _)| *i == index) {
            // precomputation already running – do not restart, just wait
            self.spp_pending = Some(self.entries[index].settings.spp_key(&self.entries[index].path));
            self.refine = Refine::Working { since: now - SPP_DELAY_SECS };
        } else if develop::Session::uses_spp(&self.entries[index].settings) && !foreign {
            // the exact base when the planner says (`detail_plan::sigma_base`): after a dwell, or – a weak computer with
            // a preview fit to be shown – only when asked (zoom, base sliders, export); the fitted view then shows the
            // own preview, marked "Vorschau"
            let withheld = self.current.as_ref().is_some_and(|c| preview_hold::enabled() && preview_hold::rough_for(c.loaded.cal.as_ref()));
            let facts = self.sigma_facts(index, withheld);
            if facts.asked && engine::env::var_os("GRAINEO_LOG").is_some() {
                log(&format!("spp base {index}: asked by the settings ({:?})", self.entries[index].settings.spp_key(&self.entries[index].path)));
            }
            let dwell = match detail_plan::sigma_base(&detail_plan::plan(), &facts) {
                detail_plan::BaseStart::WithOpening => Some(0.0),
                detail_plan::BaseStart::After(d) => Some(d),
                detail_plan::BaseStart::WhenAsked => None,
            };
            match dwell {
                Some(dwell) => {
                    let wait = dwell.max(SPP_DELAY_SECS);
                    self.spp_due = Some(now + wait);
                    self.spp_wait = wait;
                    self.refine = Refine::Working { since: now };
                }
                None => {
                    log(&format!("spp base {index}: fitted view from the preview, base when asked ({})", perf_mode::tier_key()));
                    self.refine = Refine::None;
                    self.prefetch_due = Some(now + 0.3);
                }
            }
        } else {
            // non-Sigma RAW: preload the neighbours after a short dwell (never while paging fast, see `schedule`)
            self.prefetch_due = Some(now + if foreign { browse::PREFETCH_DWELL } else { 0.3 });
            // and prepare the full resolution once the image has been looked at for a moment – where the planner wants it
            // ahead at all (strong computers; `detail_plan::full_ahead_dwell`)
            if let Some(dwell) = detail_plan::full_ahead_dwell(&detail_plan::plan()).filter(|_| foreign) {
                let since = self.selected_at.filter(|(i, _)| *i == index).map_or(0.0, |(_, t)| now - t);
                self.browse.full_due = Some((index, now + (dwell - since).max(0.3)));
            }
        }
    }

    fn now(&self) -> f64 {
        self.egui_ctx.input(|i| i.time)
    }

    fn save_current(&mut self) {
        // stress test with slider changes: nothing is saved
        if self.stress.as_ref().is_some_and(|s| s.edits_enabled()) {
            return;
        }
        // the open photo by its image id, never only by an index of an older list
        if let Some(i) = self.current_entry() {
            let Some(e) = self.entries.get(i) else { return };
            if !e.loaded {
                return;
            }
            // nothing changed since the sidecar was read or written: no file access (other formats; Sigma as before)
            let now = (sidecar_settings(&e.settings), e.meta.clone());
            if engine::image_kind::of(&e.path) != engine::image_kind::ImageKind::Foveon && self.saved.get(&e.image) == Some(&now) {
                // already saved: only steps of the develop history may be waiting (a cursor move back and forth)
                library::store::send_history();
                return;
            }
            let image = e.image;
            match save_entry(e) {
                Ok(()) => {
                    self.saved.insert(image, now);
                    // the steps of the develop history follow the saved state
                    library::store::send_history();
                }
                Err(err) => {
                    self.saved.remove(&image);
                    self.status = crate::trf!("Einstellungen nicht gespeichert: {err}", err = err);
                }
            }
        }
    }

    fn settings(&self) -> Option<&Settings> {
        self.current.as_ref().map(|c| &self.entries[c.index].settings)
    }

    /// Take over the result of the preview development: textures, histogram, clipping, thumbnail, wide-gamut display. Also for an image
    /// already developed during preloading (see [`engine::docs::Loaded::prerendered`]).
    fn apply_rendered(&mut self, ctx: &egui::Context, index: usize, settings: Settings, shown: Box<engine::display_render::DisplayRender>) {
        let _t = frame_watch::section("apply render");
        // prepared on the worker (render_display.rs): only textures are uploaded here
        let engine::display_render::DisplayRender { width, height, rgb, image: img, clip, shown, hist, thumb } = *shown;
        let (img, clip, thumb) = (render_display::color_image(img), render_display::color_image(clip), thumb.map(render_display::color_image));
        // ⌥ on a slider with a grey picture of a step inside the pipeline (slider_reveal.rs): only the photo texture
        // takes it; histogram, scopes, ⌘C, grounds and the clipping mask keep the last real render
        let real = !develop::reveal::in_look(&settings);
        if real && self.darkroom.active && self.darkroom.zones.an && self.current.as_ref().is_some_and(|c| c.index == index) {
            self.darkroom.zones.remember(width, height, &rgb);
        }
        // the view of the open photo for ⌘C (photo_copy.rs) and the blurred copy for the grounds of floating surfaces
        // (float_backdrop.rs), off the frame
        if let Some(e) = self.entries.get(index).filter(|_| real && self.current.as_ref().is_some_and(|c| c.index == index)) {
            photo_copy::remember_view(e.image, e.copy.clone(), width, height, rgb.clone());
            float_backdrop::request(ctx, index, width, height, rgb.clone());
        }
        if let Some(c) = self.current.as_mut().filter(|c| c.index == index) {
            // histogram and scopes evaluate only what the photo shows: upright, straightened, cropped (the render holds
            // the whole unturned frame)
            if real {
                c.out_hist = Some(hist);
                // compute parade/waveform only in the Sensor module (a few ms)
                if self.tab == Tab::Sensor {
                    let img = lr::scope_image(&shown, self.scope);
                    match &mut c.scope_tex {
                        Some(t) => t.set(img, TextureOptions::LINEAR),
                        None => c.scope_tex = Some(ctx.load_texture("scope", img, TextureOptions::LINEAR)),
                    }
                } else {
                    c.scope_tex = None;
                }
                // parade, waveform or vectorscope in the header of the Develop panel: on a worker (histogram_pin::request)
                if self.tab == Tab::Develop && self.dev_scope > 0 {
                    histogram_pin::request(ctx, index, self.dev_scope, shown.clone());
                }
                c.shown = Some(shown);
                match &mut c.clip_tex {
                    Some(t) => t.set(clip, TextureOptions::NEAREST),
                    None => c.clip_tex = Some(ctx.load_texture("clip", clip, TextureOptions::NEAREST)),
                }
            }
            if engine::env::var_os("GRAINEO_LOG").is_some() {
                log(&format!("render {index} applied ({width}×{height})"));
            }
            // the render after the exact base arrived: new texture, the old one stays underneath for the crossfade;
            // never while a slider is dragged (live adjustment stays immediate)
            let now = ctx.input(|i| i.time);
            let armed = c.fade_armed.take().is_some_and(|t| now - t < crossfade::ARM_WINDOW) && !ctx.input(|i| i.pointer.any_down());
            c.fade = None;
            match (&mut c.texture, armed) {
                (Some(t), true) => {
                    let new = ctx.load_texture("preview", img, TextureOptions::LINEAR);
                    let old = std::mem::replace(t, new);
                    c.fade = crossfade::Fade::new(old, now);
                    ctx.request_repaint();
                }
                (Some(t), false) => t.set(img, TextureOptions::LINEAR),
                (None, _) => c.texture = Some(ctx.load_texture("preview", img, TextureOptions::LINEAR)),
            }
            // the first render of a photo opened again takes the place of the picture kept for it
            self.kept_view = None;
            self.hold_jpeg = None;
            // HDR rendition (photo with HDR on): its gain map computed from this preview in the background, then shown
            // as photo texture on an HDR display or as "Leuchtende Bereiche" (hdr_output_ui.rs)
            let hdr_auto = c.loaded.facts.as_ref().filter(|f| settings.hdr.effective(f.hdr_auto(), settings.film.is_active()).is_some()).map(|f| f.hdr_auto());
            match hdr_auto {
                // ⌥ on a slider: its picture only in the 8-bit texture (the HDR and wide versions of the last real
                // render belong to other settings and stay hidden, slider_reveal.rs)
                _ if !settings.reveal.is_off() => {}
                Some(auto) => self.hdr_out.request(&self.worker, index, c.loaded.doc(), auto, &settings, width, height, &rgb),
                None => {
                    self.hdr_out.clear();
                    // preserved gamut for displays with a wider colour space (Develop, without film; other formats and
                    // Sigma alike, once per settings state from the preview – zoom and pan compute nothing)
                    if photo_display::wide_active() && !settings.film.is_active() {
                        if let Some(job) = engine::jobs::wide_job(index, &c.loaded, &settings) {
                            if ctx.input(|i| i.pointer.any_down()) {
                                // a slider is being dragged: only for the last step, on release
                                self.pending_wide = Some((index, settings.clone()));
                            } else {
                                self.pending_wide = None;
                                self.worker.send(job);
                            }
                        }
                    }
                }
            }
            // The thumbnail shows the development, not just the camera JPEG. While a slider
            // is being dragged, only remember the last result and apply it on release: the last result
            // usually arrives while still dragging; nothing is computed afterwards (otherwise the preview would stay stale).
            if settings.view == View::Developed && !settings.tone_eq_mask && settings.reveal.is_off() {
                if ctx.input(|i| i.pointer.any_down()) {
                    // make it visible while dragging (display only, without saving)
                    if let Some(thumb) = thumb {
                        self.live_thumb(ctx, index, &settings, thumb);
                    }
                    self.pending_thumb = Some((index, settings.clone(), width, height, rgb));
                } else {
                    self.pending_thumb = None;
                    self.thumb_from_render(ctx, index, &settings, width, height, &rgb);
                }
            }
            self.rendered_for = Some((index, settings));
        }
    }

    /// While a slider is dragged: grid and filmstrip show the change right away (smaller, display
    /// only; saved on release via [`Self::thumb_from_render`]).
    fn live_thumb(&mut self, ctx: &egui::Context, index: usize, settings: &Settings, small: ColorImage) {
        let Some(c) = self.current.as_ref().filter(|c| c.index == index && self.entries.get(index).is_some_and(|e| e.path == c.loaded.path)) else { return };
        // (never the reference frame standing in for a merged photo that is not computed yet)
        if c.loaded.facts.as_ref().is_some_and(|d| d.stands_in()) {
            return;
        }
        // (never a render from a fast preview too rough to be shown, see `thumb_from_render`)
        if !preview_hold::render_keepable(&c.loaded, settings) {
            return;
        }
        if self.entries[index].copy.is_none() {
            let file = self.entries[index].file;
            self.lib.store_developed(ctx, file, color_image_to_rgb(&small), false, false);
        }
        match &mut self.entries[index].thumb {
            Some(t) => t.set(small, TextureOptions::LINEAR),
            None => self.entries[index].thumb = Some(ctx.load_texture(format!("thumb-{index}"), small, TextureOptions::LINEAR)),
        }
    }

    /// Thumbnail (filmstrip) and preview (grid, placeholder on opening) from a render result. The reductions run in a
    /// helper thread (three of them per render took a third of the UI thread while paging); the result is taken over
    /// in the next frame ([`Self::take_thumbs`]).
    fn thumb_from_render(&mut self, ctx: &egui::Context, index: usize, settings: &Settings, width: usize, height: usize, rgb: &[u8]) {
        // the render belongs to the current photo; it is only stored for the entry of that very photo
        if index >= self.entries.len() || self.current.as_ref().is_none_or(|c| c.index != index || c.loaded.path != self.entries[index].path) {
            return;
        }
        // A Sigma photo at high ISO rendered without its exact base (the base failed or was given up, or the
        // comparison switch shows the fast preview): that unreduced picture is never kept – no filmstrip thumbnail,
        // no grid tile, no placeholder for the next opening. What was there before stays (the camera's picture).
        if self.current.as_ref().is_some_and(|c| !preview_hold::render_keepable(&c.loaded, settings)) {
            log(&format!("render {index}: from the fast preview of a high-ISO photo, not kept as tile or placeholder"));
            return;
        }
        let image = self.entries[index].image;
        let mut job = ThumbJob { index, image, path: self.entries[index].path.clone(), generation: 0, frame: None, store: None, rgb: rgb.to_vec(), width, height };
        if let Some(c) = self.current.as_ref().filter(|c| c.index == index) {
            let [fw, fh] = c.loaded.full_size;
            job.frame = Some(Frame::from_settings(settings, fw, fh, c.loaded.cal.orientation));
            // a merged photo that is not computed yet shows its reference frame: that picture is never kept as the
            // photo's (placeholder for the next opening, grid preview) – the merge brings its own
            let stands_in = c.loaded.facts.as_ref().is_some_and(|d| d.stands_in());
            // remember the last seen development: placeholder for the next opening
            if !stands_in && self.developed_stored.as_ref().is_none_or(|(b, s)| *b != image || s != settings) {
                let e = &self.entries[index];
                let fingerprint = browse::expected(settings, e.stored, &e.path, e.copy.as_deref());
                job.store = Some((settings.clone(), fingerprint, e.copy.is_none()));
                self.developed_stored = Some((image, settings.clone()));
            }
        }
        self.thumb_generation += 1;
        job.generation = self.thumb_generation;
        self.thumb_newest.insert(image, job.generation);
        if job.store.is_some() {
            self.thumb_store_newest.insert(image, job.generation);
        }
        if cfg!(test) {
            // tests check the result right away
            let done = job.run();
            self.thumb_newest.remove(&image);
            self.thumb_store_newest.remove(&image);
            self.apply_thumb(ctx, done, true);
            return;
        }
        let out = self.thumbs_done.clone();
        let c = ctx.clone();
        sysdirs::thread::background("thumb", move || {
            let done = job.run();
            out.lock().unwrap().push(done);
            c.request_repaint();
        });
    }

    /// Thumbnails reduced in the helper thread: take them over (only the newest per image).
    fn take_thumbs(&mut self, ctx: &egui::Context) {
        let done = std::mem::take(&mut *self.thumbs_done.lock().unwrap());
        for d in done {
            let newest = self.thumb_newest.get(&d.image) == Some(&d.generation);
            if newest {
                self.thumb_newest.remove(&d.image);
            }
            // an overtaken result still stores its developed view if no newer one does (the newer one may only be the
            // thumbnail); the thumbnail is always the newest one
            let mut d = d;
            if self.thumb_store_newest.get(&d.image) == Some(&d.generation) {
                self.thumb_store_newest.remove(&d.image);
            } else {
                d.view = None;
            }
            if newest || d.view.is_some() {
                self.apply_thumb(ctx, d, newest);
            }
        }
    }

    fn apply_thumb(&mut self, ctx: &egui::Context, d: ThumbDone, thumb: bool) {
        let Some(index) = self.entries.get(d.index).filter(|e| e.image == d.image).map(|_| d.index).or_else(|| self.entries.iter().position(|e| e.image == d.image)) else { return };
        if self.entries[index].path != d.path {
            log(&format!("thumbnail of {} does not belong to entry {index}, discarded", d.path.display()));
            return;
        }
        if let Some((view, settings, fingerprint, own)) = d.view {
            // a render of another rotation than the photo has now (turned meanwhile, its previews were turned): stored
            // nowhere, it would lie over the turned previews
            let same_turn = (settings.rotate, settings.crop) == (self.entries[index].settings.rotate, self.entries[index].settings.crop);
            if same_turn {
                let owner = browse::owner(&self.entries[index].path, self.entries[index].copy.as_deref());
                developed_cache::store(d.image, owner, &view, fingerprint);
            }
            // grid and filmstrip also show the edit from now on (virtual copies share the file preview with the
            // original and are therefore left out; photos from "Browse folder" without a catalog ID only get the
            // display, nothing on disk)
            if let (true, true, Some(view_rgb)) = (own, same_turn, d.view_rgb) {
                let file = self.entries[index].file;
                // the large preview already shows this development: it stays (no new development at full resolution)
                let mut large_current = browse::large(&self.entries[index].path, library::preview::large()) == Some(fingerprint);
                // only turned in Develop since the large level was made: turned, not developed again
                if !large_current {
                    if let Some((before, quarters)) = self.develop_turn.take(d.image, fingerprint) {
                        let e = &self.entries[index];
                        let (cache, key) = (self.lib.preview_cache(), self.lib.preview_key(file));
                        if let (Some(cache), Some(key), true) = (cache, key, file > 0) {
                            large_current = library_turn::turn_large_after_develop(library_turn::LargeTurn { file, key, path: e.path.clone(), quarters, cache }, before, fingerprint);
                        }
                    }
                }
                self.lib.store_developed(ctx, file, view_rgb, file > 0, large_current);
                // the large level at full resolution, in the background once the edit rests
                let offline = self.lib.offline_developed(file);
                large_preview::schedule(file, &self.entries[index].path, &settings, fingerprint, offline);
            }
        }
        if !thumb {
            return;
        }
        match &mut self.entries[index].thumb {
            Some(t) => t.set(d.thumb, TextureOptions::LINEAR),
            None => self.entries[index].thumb = Some(ctx.load_texture(format!("thumb-{index}"), d.thumb, TextureOptions::LINEAR)),
        }
    }

    /// Whole image at full resolution → textures of the zoomed view (only for the current image with unchanged settings).
    fn apply_full(&mut self, ctx: &egui::Context, f: FullWaiting) {
        let FullWaiting { index, settings, width, height, rgb, half, seconds } = f;
        let max_side = ctx.input(|i| i.max_texture_side);
        if let Some(c) = self.current.as_mut().filter(|c| c.index == index && self.entries.get(index).is_some_and(|e| e.settings == settings)) {
            if width < c.loaded.full_size[0] || height < c.loaded.full_size[1] {
                // does not cover the image: crops stay in charge, no new attempt for these settings
                log(&format!("full resolution {index}: whole image {width}×{height} smaller than {:?}", c.loaded.full_size));
                self.full_failed = Some(settings);
                return;
            }
            let t = sysdirs::clock::Instant::now();
            let tex = DetailTex::new(ctx, "detail-full", width, height, &rgb, [0, 0, width, height], 1, max_side).with_coarse(ctx, half.0, half.1, &half.2, [0, 0, width, height], max_side);
            log(&format!(
                "full resolution {index}: whole image {width}×{height} rendered in {seconds:.2} s, {} tile(s), {:.0} MB textures, prepared in {:.0?}",
                tex.tiles.len(),
                tex.bytes as f64 / 1e6,
                t.elapsed()
            ));
            // HDR version of the whole image (gain map): the zoomed view must glow like the fitted one
            let src = hdr_output_ui::DetailSrc { index, settings: settings.clone(), region: [0, 0, width, height], w: width, h: height, rgb, full: c.loaded.full_size };
            if let Some((d, k)) = self.hdr_out.detail(src) {
                self.display.new_hdr_detail(ctx, d.index, d.settings, d.region, d.w, d.h, d.rgb, k, d.full);
            }
            c.set_detail(tex, [0, 0, width, height], settings, true);
            c.detail_prev = None;
        }
    }

    /// Does a result with this origin belong to the photo now at `index` (the current image or a preloaded one)?
    fn origin_fits(&self, index: usize, origin: &engine::docs::Origin) -> bool {
        let Some(e) = self.entries.get(index) else { return false };
        match origin {
            engine::docs::Origin::Path(p) => *p == e.path,
            engine::docs::Origin::Data(_) => {
                let current = self.current.as_ref().filter(|c| c.index == index).map(|c| &c.loaded);
                current.into_iter().chain(self.cache.iter().filter(|(i, _)| *i == index).map(|(_, l)| l)).any(|l| l.is_origin(origin) && l.path == e.path)
                    || (current.is_some() && self.before.binning_alt.is_origin(origin, &e.path))
            }
        }
    }

    fn handle_results(&mut self, ctx: &egui::Context) {
        let _t = frame_watch::section("results");
        self.take_sidecars_ahead();
        self.poll_export_probe();
        self.take_thumbs(ctx);
        self.take_turned_previews(ctx);
        // HDR crops converted in the background: next to the 8-bit crop of the same region and settings
        if let Some(r) = self.hdr_out.poll(&self.worker, ctx) {
            self.display.new_hdr_preview(ctx, r.index, r.settings, r.w, r.h, r.rgb, r.map.clone());
            // a crop or whole image that came before its map: now its HDR version (zoomed view glows too)
            if let Some(d) = r.detail {
                log(&format!("hdr detail {}: region {:?} waited for its map", d.index, d.region));
                self.display.new_hdr_detail(ctx, d.index, d.settings, d.region, d.w, d.h, d.rgb, r.map, d.full);
            }
        }
        for d in self.display.poll() {
            if let Some(c) = self.current.as_mut().filter(|c| c.index == d.index) {
                let held = c.detail.as_mut().filter(|(_, r, s)| *r == d.region && *s == d.settings).map(|(t, _, _)| t);
                if let Some(t) = held.or_else(|| c.detail_kept.find_mut(d.region, &d.settings).map(|h| &mut h.tex)) {
                    log(&format!("hdr detail {}: region {:?} {}×{} attached, peak gain {:.2}", d.index, d.region, d.size[0], d.size[1], d.peak));
                    t.hdr = Some(Box::new(DetailTex::from_photo(d.tiles, d.size, d.region, None)));
                }
            }
        }
        // a whole image held back during a zoom/pan gesture: take it over once the view rests
        if self.tab == Tab::Sensor { self.full_waiting = None; }
        if self.full_waiting.is_some() {
            if ctx.input(|i| i.time) - self.view_changed_at > FULL_UPLOAD_REST {
                if let Some(f) = self.full_waiting.take() {
                    log(&format!("full resolution {}: taken over after the view came to rest", f.index));
                    self.apply_full(ctx, f);
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
        while let Some((epoch, origin, received)) = self.worker.try_recv() {
            let photo_display::Received { result: mut r, tiles, half: half_tiles } = received;
            // Map the index onto the current list; image gone or too old → discard
            if let Some(ix) = r.index_mut() {
                let latest = self.worker.epoch.load(Ordering::SeqCst);
                if epoch < latest {
                    let mut stale = self.list_remaps.first().is_none_or(|(e, _)| *e > epoch);
                    for (e, map) in self.list_remaps.iter().filter(|(e, _)| *e >= epoch) {
                        match map.get(ix) {
                            Some(&n) => *ix = n,
                            None => {
                                stale = true;
                                break;
                            }
                        }
                        let _ = e;
                    }
                    if stale {
                        log(&format!("result of an old list state discarded ({epoch} < {latest})"));
                        // the comparison waits for this base: it asks again at once
                        if matches!(r, JobResult::SppReady { prefetch: true, .. } | JobResult::SppFailed { prefetch: true, .. }) {
                            self.compare_base_lost();
                        }
                        continue;
                    }
                }
            }
            // The result must belong to the photo now at its index (not only to the index): otherwise it is dropped;
            // results that end a waiting state still end it, without their content
            if let (Some(o), Some(ix)) = (origin.as_ref(), r.index_mut().map(|i| *i)) {
                if !self.origin_fits(ix, o) {
                    log(&format!("result for {ix} belongs to another photo ({o:?}), discarded"));
                    r = match r {
                        JobResult::Rendered { before: false, .. } => {
                            self.rendering = false;
                            continue;
                        }
                        JobResult::RegionRendered { index, .. } | JobResult::HalfRendered { index, .. } => JobResult::RegionFailed { index, superseded: false },
                        JobResult::FullRendered { index, settings, .. } | JobResult::DetailWide { index, settings, full: true, .. } => JobResult::FullFailed { index, settings, outdated: true, sent: engine::jobs::NO_STAMP },
                        JobResult::DetailWide { index, .. } => JobResult::RegionFailed { index, superseded: false },
                        JobResult::RenderFailed { before: false, .. } => {
                            self.rendering = false;
                            continue;
                        }
                        JobResult::SppReady { prefetch, .. } | JobResult::SppFailed { prefetch, .. } => {
                            if prefetch && self.weak_rest.take_base(ix) {
                                continue;
                            }
                            if prefetch && self.spp_prefetching.as_ref().is_some_and(|(i, _)| *i == ix) {
                                self.spp_prefetching = None;
                            }
                            if prefetch {
                                self.compare_base_lost();
                            }
                            continue;
                        }
                        JobResult::SppCounts { .. } => {
                            if self.spp_early.is_some_and(|i| i == ix) {
                                self.spp_early = None;
                                self.spp_pending = None;
                            }
                            continue;
                        }
                        JobResult::Prepared { .. } | JobResult::PrepareFailed { .. } => {
                            self.preparing = false;
                            continue;
                        }
                        r @ (JobResult::RegionFailed { .. } | JobResult::FullFailed { .. }) => r,
                        // a field of the comparison asks again
                        JobResult::HoverRendered { index, .. } => {
                            self.compare_develop_dropped(index);
                            continue;
                        }
                        _ => continue,
                    };
                }
            }
            match r {
                JobResult::Opened { index, loaded, prefetch } if self.entries.get(index).is_none_or(|e| e.path != loaded.path) => {
                    log(&format!("opened {index}: does not belong to this image ({}), discarded", loaded.path.display()));
                    let _ = prefetch;
                }
                JobResult::Opened { index, loaded, prefetch } => {
                    self.preload_running.retain(|i| *i != index);
                    log(&format!("opened {index} prefetch={prefetch} (loading {:?}): {}", self.loading, loaded.kind.name_key()));
                    // the condition of the file is known now (also when opened ahead): info panel and grid see it
                    note_damage(&loaded);
                    // the class of a Sigma photo as the engine read it: the base key names it without the interface
                    // reading the file (in the browser it cannot)
                    if loaded.previews.sigma {
                        develop::quattro::remember_class(&loaded.path, loaded.cal.model);
                    }
                    self.fill_wide_focal(index, &loaded);
                    if self.loading == Some(index) {
                        self.loading = None;
                        self.show(index, loaded);
                    } else if prefetch && (self.current.as_ref().is_some_and(|c| c.index != index) || self.cmp.pool.contains(&index)) {
                        if !self.cache.iter().any(|(i, _)| *i == index) {
                            self.cache.push((index, loaded));
                            let target = self.current.as_ref().map_or(index, |c| c.index);
                            self.trim_cache(target);
                        }
                        self.maybe_prefetch_spp();
                    }
                    self.prefetch_flags.retain(|(i, _)| *i != index);
                    // next neighbour (one preload at a time, nearest first)
                    if prefetch && self.loading.is_none() && self.prefetch_due.is_none() && self.spp_pending.is_none() && !self.browse.fast(ctx.input(|i| i.time)) && engine::env::var_os("GRAINEO_NO_PREFETCH").is_none() {
                        self.prefetch_neighbors();
                    }
                }
                JobResult::PrefetchFailed { index } => {
                    self.preload_running.retain(|i| *i != index);
                    self.prefetch_flags.retain(|(i, _)| *i != index);
                    // a click was waiting for it, now open normally
                    if self.loading == Some(index) {
                        self.loading = None;
                        self.select(index, false);
                    }
                }
                JobResult::OpenFailed { index, error } => {
                    // a message of the decoder: kept as it came, examined below and translated where shown
                    let error = error.untranslated();
                    log(&format!("open failed {index} ({}): {error}", self.entries.get(index).map_or_else(String::new, |e| e.path.display().to_string())));
                    if self.loading == Some(index) {
                        self.loading = None;
                        // like not editable: thumbnail stays, no retry per image (loop)
                        if let Some(old) = self.current.take() {
                            self.cache.retain(|(i, _)| *i != old.index);
                            self.cache.push((old.index, old.loaded));
                        }
                        self.not_developable = Some(index);
                        self.kept_view = None;
                        // damaged Sigma file: the badge says so, the camera's preview stays visible
                        self.damaged = engine::jobs::is_damaged(&error).then_some(index);
                    }
                    // a condition of the photo (the badge in the image and the yellow mark say so), not a message
                    if let Some(e) = self.entries.get(index) {
                        photo_state::set(&e.path, if engine::jobs::is_damaged(&error) { photo_state::unreadable(&error) } else { photo_state::open_failed(&error) });
                    }
                }
                JobResult::Prepared { index, developed, sensor, own_key } => {
                    self.preparing = false;
                    if let Some(c) = self.current.as_mut().filter(|c| c.index == index) {
                        c.loaded.update_previews(engine::docs::PreviewChange::Prepared { developed, sensor, own_key });
                        self.rendered_for = None;
                        self.panes.invalidate();
                    }
                }
                // the left side of comparisons comes from `HoverRender` (compare_view.rs)
                JobResult::Rendered { before: true, .. } => {}
                JobResult::RenderFailed { index, settings, before, outdated } => {
                    log(&format!("render {index}: not computed"));
                    if !before {
                        self.rendering = false;
                        // rendered from Sigma's exact base: the base is unusable for this photo. Without the fallback the
                        // photo kept the spinner for ever (at high ISO the fast preview waits for the base, and every
                        // new render crashed again): the base goes, the own pipeline's picture comes, the reason is said
                        let from_base = !outdated && self.current.as_ref().is_some_and(|c| {
                            c.index == index && settings.view == develop::View::Developed && c.loaded.previews.developed_is_spp(&settings)
                        });
                        if from_base {
                            if let Some(c) = self.current.as_mut() {
                                c.loaded.update_previews(engine::docs::PreviewChange::Spp(None));
                            }
                            self.rendered_for = None;
                            self.give_up_exact_base(index, crate::menu::i18n::de("Die genaue Foveon-Basis ließ sich nicht darstellen. graineo zeigt die eigene Entwicklung; beim nächsten Öffnen wird es erneut versucht."));
                            log(&format!("render {index}: exact base given up, own development shown"));
                        } else if !outdated && self.current.as_ref().is_some_and(|c| c.index == index) {
                            // no new attempt for these settings (the last image stays); the next change renders again
                            // (outdated: the previews moved on since sending, the new state renders again)
                            self.rendered_for = Some((index, settings));
                        }
                    }
                }
                JobResult::PrepareFailed { index, own_key } => {
                    self.preparing = false;
                    // the previews stay; marked as made for this noise state so that no loop of new attempts starts
                    if let Some(c) = self.current.as_mut().filter(|c| c.index == index) {
                        c.loaded.update_previews(engine::docs::PreviewChange::OwnKey(own_key));
                    }
                    log(&format!("prepare {index}: not computed"));
                }
                JobResult::AppleTimes { path, times } => {
                    for c in self.current.iter_mut().filter(|c| c.loaded.facts.as_ref().is_some_and(|f| f.path == path)) {
                        c.loaded.apple_times = Some(times);
                    }
                }
                JobResult::LensReport { path, report } => {
                    for c in self.current.iter_mut().filter(|c| c.loaded.path == path || c.loaded.facts.as_ref().is_some_and(|f| f.path == path)) {
                        c.loaded.lens_report = Some(report.clone());
                    }
                }
                JobResult::HdrPreview { done } => self.hdr_out.arrived(done.map(|d| *d)),
                JobResult::MergeBuilt { file, key, loaded, with_full } => self.merge_built(file, key, loaded.map(|l| *l), with_full),
                JobResult::MergePeek { base_key, i, settings_hash, image } => hdr_paint::peek_arrived(base_key, i, settings_hash, image),
                JobResult::MergePeekDetail { ticket, frame } => hdr_paint::peek_detail_arrived(ticket, frame),
                JobResult::MergeAutoTone { file, key, values } => hdr_auto::tune_arrived(file, key, values),
                JobResult::MergeFrames { base_key, n, crop, pics } => hdr_paint::frames_arrived(base_key, n, crop, pics),
                JobResult::MergeStatus(s) => hdr_paint::status_arrived(s),
                JobResult::MatchedLook { path, error } => {
                    for f in self.current.iter_mut().filter_map(|c| c.loaded.facts.as_mut()).filter(|f| f.path == path) {
                        f.matched_error = error.clone();
                    }
                }
                JobResult::ZoneHistogram { index, hist, map } => tone_eq_ui::store_hist(index, hist, map),
                JobResult::HueHistogram { index, key, hist } => color_band::arrived(index, *key, hist),
                JobResult::Rendered { index, settings, before: false, shown } => {
                    if let Some(c) = self.current.as_ref().filter(|c| c.index == index) {
                        raw_clip::rendered(&c.loaded);
                    }
                    let edit = self.edit_log.rendered(&settings);
                    if let Some((file_kind, at)) = edit {
                        log(&format!("time: edit {file_kind} rendered after {:.0} ms", stress::ms_since(at)));
                    }
                    self.rendering = false;
                    harmony_ui::observe(index, &settings, &shown.rgb);
                    self.apply_rendered(ctx, index, settings, shown);
                    // end to end: textures uploaded, the next frame shows the change (compares versions that do the
                    // display preparation in different places, worker or UI thread)
                    if let Some((file_kind, at)) = edit {
                        log(&format!("time: edit {file_kind} applied after {:.0} ms", stress::ms_since(at)));
                    }
                }
                JobResult::Wide { index, settings, region, .. } => {
                    let Some((tex, _)) = tiles.into_iter().next() else { continue };
                    // only accept if the 8-bit preview still belongs to the same settings (shown in its place)
                    if region.is_none() && self.current.as_ref().is_some_and(|c| c.index == index) && self.rendered_for.as_ref().is_some_and(|(i, s)| *i == index && *s == settings) {
                        self.display.set_wide_preview(index, settings, tex);
                    }
                }
                JobResult::DetailWide { index, settings, region, full, size, half, seconds, .. } => {
                    let half = half.zip(half_tiles).map(|((w, h, _), t)| (w, h, t));
                    if full {
                        if self.full_job.as_ref().is_some_and(|(s, _, _)| *s == settings) {
                            self.full_job = None;
                        }
                    } else {
                        self.detail_pending = false;
                    }
                    if full && self.tab == Tab::Sensor { continue; }
                    if self.entries.get(index).is_some_and(|e| e.settings != settings) && (full || !engine::sharp_hold::keep_outdated_crop(engine::sharp_hold::enabled(), 1)) {
                        // outdated (settings changed while it was computed): never shown, nothing kept – as with
                        // `RegionRendered`/`FullRendered` of the plain jobs
                        log(&format!("detail {index}: {} of old settings dropped (preserved gamut)", if full { "whole image" } else { "crop" }));
                        continue;
                    }
                    if let Some(c) = self.current.as_mut().filter(|c| c.index == index) {
                        // never replace the whole image of the same settings by a crop
                        if !full && c.detail.as_ref().is_some_and(|(_, r, ds)| *ds == settings && contains(*r, region)) {
                            continue;
                        }
                        let tex = DetailTex::from_photo(tiles, size, region, half);
                        log(&format!(
                            "{} {index}: {}×{} with preserved gamut in {seconds:.2} s, {} tile(s), {:.0} MB textures (photo textures in all {:.0} MB)",
                            if full { "full resolution" } else { "crop" },
                            size[0],
                            size[1],
                            tex.tiles.len(),
                            tex.bytes as f64 / 1e6,
                            photo_display::gpu_bytes() as f64 / 1e6
                        ));
                        c.set_detail(tex, region, settings, full);
                    }
                }
                JobResult::LutExported { result } => self.darkroom.lut.exported(ctx, result.map_err(|e| e.untranslated())),
                JobResult::ScanBounds { key,image,path,bounds } => {
                    if self.darkroom.scan.busy==Some(key){self.darkroom.scan.busy=None;}
                    if self.darkroom.scan.desired==Some(key) && self.darkroom_scan_key()==Some(key){
                        if let Some(i)=self.current.as_ref().map(|c|c.index).filter(|&i|self.entries[i].image==image && self.entries[i].path==path && self.entries[i].settings.film.scan_auto){
                            // not computed (crash): nothing taken over, no new attempt for this key
                            if let Some(bounds)=bounds{let f=&mut self.entries[i].settings.film;f.scan_black=bounds.0;f.scan_white=bounds.1;}
                            self.darkroom.scan.ready=Some(key);
                        }
                    }
                }
                JobResult::ToneCurve { key, data } => {
                    let k=&mut self.darkroom.curves;k.busy=false;
                    if k.desired.as_ref().is_some_and(|v|v.0==key){match data{Ok(v)=>{k.data=v;k.error=None;},Err(e)=>k.error=Some(e.untranslated())}k.ready=Some(key);}
                }
                JobResult::FilmProbe { key, image, seconds } => self.darkroom.probe_light.outcome(ctx,key,image.map_err(|e| e.untranslated()),seconds),
                JobResult::RegionFailed { index, superseded } if self.compare_region_failed(ctx, index, superseded) => {}
                JobResult::RegionFailed { superseded, .. } => {
                    self.detail_pending = false;
                    self.panes.detail_failed();
                    if !superseded {
                        // a real failure: pause before the next attempt (a superseded crop was simply replaced by a newer one)
                        self.detail_blocked_until = ctx.input(|i| i.time) + 3.0;
                        log("full-resolution crop not computed");
                    }
                }
                JobResult::FullFailed { index, settings, outdated, sent } => {
                    // only the job still awaited ends the waiting state; an outdated one (settings or image changed,
                    // list rebuilt) may be asked for again, a failed one not for these settings
                    if self.full_job.as_ref().is_some_and(|(s, st, _)| *s == settings && *st == sent) {
                        self.full_job = None;
                        if outdated {
                            log(&format!("full resolution {index}: whole image dropped (outdated)"));
                        } else {
                            self.full_failed = Some(settings);
                            log(&format!("full resolution {index}: whole image not computed"));
                        }
                    }
                }
                JobResult::FullRendered { index, settings, width, height, rgb, half, seconds } => {
                    if self.full_job.as_ref().is_some_and(|(s, _, _)| *s == settings) {
                        self.full_job = None;
                    }
                    if self.tab == Tab::Sensor { continue; }
                    let f = FullWaiting { index, settings, width, height, rgb, half, seconds };
                    if ctx.input(|i| i.time) - self.view_changed_at > FULL_UPLOAD_REST {
                        self.apply_full(ctx, f);
                    } else {
                        // the view is moving: upload later, otherwise the zoom stops for a moment
                        log(&format!("full resolution {index}: held back until the view rests"));
                        self.full_waiting = Some(f);
                        ctx.request_repaint_after(std::time::Duration::from_millis(50));
                    }
                }
                JobResult::HalfRendered { index, settings, width, height, rgb } => {
                    self.detail_pending = false;
                    if let Some(c) = self.current.as_mut().filter(|c| c.index == index && self.entries.get(index).is_some_and(|e| e.settings == settings)) {
                        let max_side = ctx.input(|i| i.max_texture_side);
                        let [fw, fh] = c.loaded.full_size;
                        log(&format!("detail {index}: half resolution {width}×{height}"));
                        c.detail_half = Some((DetailTex::scaled(ctx, "detail-half-view", width, height, &rgb, [0, 0, fw, fh], max_side), settings));
                    }
                }
                JobResult::RegionRendered { index, settings, region, width, height, rgb, .. } if self.compare_take_region(ctx, index, &settings, region, width, height, &rgb) => {}
                JobResult::RegionRendered { index, settings, region, width, height, rgb, factor } => {
                    self.detail_pending = false;
                    let is_left = self.darkroom.active && self.darkroom.compare.left_settings(&self.entries[index].settings).as_ref() == Some(&settings);
                    let is_hover = self.hover_preset.as_ref() == Some(&settings) && self.entries.get(index).is_some_and(|e| e.settings != settings);
                    if self.panes.wants_detail(&settings) && self.current.as_ref().is_some_and(|c| c.index == index) {
                        self.panes.accept_detail(ctx, settings, region, factor, ColorImage::from_rgb([width, height], &rgb));
                    } else if let Some(c) = self.current.as_mut().filter(|c| c.index == index && is_hover && !is_left) {
                        let img = ColorImage::from_rgb([width, height], &rgb);
                        c.detail_hover = Some((ctx.load_texture("detail-hover", img, DETAIL_OPTIONS), region, settings));
                    } else if let Some(c) = self.current.as_mut().filter(|c| c.index == index && is_left) {
                        let img = ColorImage::from_rgb([width, height], &rgb);
                        c.detail_left_scale = factor;
                        c.detail_left = Some((ctx.load_texture("detail-links", img, DETAIL_OPTIONS), region, settings));
                    } else if self.entries.get(index).is_some_and(|e| e.settings != settings) && !engine::sharp_hold::keep_outdated_crop(engine::sharp_hold::enabled(), factor) {
                        // outdated crop (settings changed while it was computed): never shown, nothing uploaded
                        log(&format!("detail {index}: crop of old settings dropped"));
                    } else if let Some(c) = self.current.as_mut().filter(|c| c.index == index) {
                        // never replace the whole image of the same settings by a crop
                        if factor == 1 && c.detail.as_ref().is_some_and(|(_, r, ds)| *ds == settings && contains(*r, region)) {
                            continue;
                        }
                        let max_side = ctx.input(|i| i.max_texture_side);
                        let mut tex = DetailTex::new(ctx, "detail", width, height, &rgb, region, factor, max_side);
                        if factor == 1 {
                            // half level for views below 100 % (`detail_filter`)
                            let (hw, hh, half) = photo_display::half_rgb8(width, height, &rgb);
                            tex = tex.with_coarse(ctx, hw, hh, &half, region, max_side);
                        }
                        // HDR version of the crop (gain map) as photo textures, if the image has one
                        if factor == 1 && self.entries[index].settings == settings {
                            let src = hdr_output_ui::DetailSrc { index, settings: settings.clone(), region, w: width, h: height, rgb, full: c.loaded.full_size };
                            if let Some((d, k)) = self.hdr_out.detail(src) {
                                self.display.new_hdr_detail(ctx, d.index, d.settings, d.region, d.w, d.h, d.rgb, k, d.full);
                            }
                        }
                        if factor > 1 {
                            // grain loupe in its own slot: the whole image stays in place
                            c.detail_grain_scale = factor;
                            c.detail_grain = Some((tex, region, settings));
                        } else {
                            c.set_detail(tex, region, settings, false);
                        }
                    }
                }
                JobResult::SppWindow { index, mode, rect, seconds } => {
                    if self.spp_window_pending.as_ref().is_some_and(|(k, _, _)| *k == mode) {
                        self.spp_window_pending = None;
                    }
                    if let (Some(r), Some(c)) = (rect, self.current.as_ref().filter(|c| c.index == index)) {
                        self.spp_parts.retain(|(d, _, _)| *d == c.loaded.doc());
                        self.spp_parts.push((c.loaded.doc(), mode.clone(), r));
                    }
                    match rect {
                        Some(r) => log(&format!("spp part {index} {r:?} ({:.1} MP) in {seconds:.2}s", (r[2] * r[3]) as f64 / 1e6)),
                        None => log(&format!("spp part {index} not computed")),
                    }
                    ctx.request_repaint();
                }
                JobResult::SppReady { index, mode, preview, seconds, prefetch } => {
                    if self.stress.as_mut().is_some_and(|s| s.drop_result()) {
                        log(&format!("stress: SppReady {index} discarded (fault simulation)"));
                        continue;
                    }
                    // made for the settings of the photo now? Otherwise it belongs to settings changed meanwhile and is
                    // never shown (see `spp_accept.rs`)
                    let wanted = self.entries.get(index).map(|e| e.settings.spp_key(&e.path));
                    let fits = wanted.as_ref().is_some_and(|w| spp_accept::arrival(&mode, w) == spp_accept::Arrival::Show);
                    // the whole base of the rest of a weak computer (`weak_rest`): installed quietly – the crops shown
                    // stay (they equal the same parts of it), no refinement indicator; of old settings: dropped
                    if prefetch && self.weak_rest.take_base(index) {
                        log(&format!("spp ready {index} in {seconds:.1}s: whole base for the rest{}", if fits { "" } else { " of old settings, dropped" }));
                        if let Some(c) = self.current.as_mut().filter(|c| c.index == index && fits) {
                            c.loaded.update_previews(engine::docs::PreviewChange::Spp(Some(preview)));
                        }
                        continue;
                    }
                    if prefetch {
                        if self.spp_prefetching.as_ref().is_some_and(|(i, _)| *i == index) {
                            self.spp_prefetching = None;
                        }
                        log(&format!("spp precomputed {index} in {seconds:.1}s"));
                        self.compare_base_done(index, false);
                        let is_current = self.current.as_ref().is_some_and(|c| c.index == index);
                        if !is_current {
                            if let Some((_, l)) = self.cache.iter_mut().find(|(i, _)| *i == index).filter(|_| fits) {
                                l.update_previews(engine::docs::PreviewChange::Spp(Some(preview)));
                            }
                            continue;
                        }
                    }
                    if self.spp_pending.as_ref() == Some(&mode) || prefetch {
                        self.spp_pending = None;
                    }
                    if self.spp_early == Some(index) {
                        self.spp_early = None;
                    }
                    if !fits && self.current.as_ref().is_some_and(|c| c.index == index) {
                        log(&format!("spp ready {index} in {seconds:.1}s: base of old settings dropped ({})", if mode.mono { "black & white" } else { "colour" }));
                        // the base for the settings now, unless it is on its way already
                        if self.spp_pending.as_ref() != wanted.as_ref() && self.spp_due.is_none() && develop::Session::uses_spp(&self.entries[index].settings) {
                            self.request_spp(index);
                        }
                        continue;
                    }
                    log(&format!("spp ready {index} in {seconds:.1}s ({})", if mode.mono { "black & white" } else { "colour" }));
                    if let Some(ms) = self.edit_log.exact(&mode) {
                        log(&format!("time: edit noise exact after {ms:.0} ms"));
                    }
                    self.spp_expected = 0.6 * self.spp_expected + 0.4 * seconds as f64;
                    if let Some(e) = self.entries.get(index) {
                        photo_state::clear(&e.path, photo_state::Kind::SigmaExact);
                    }
                    if let Some(c) = self.current.as_mut().filter(|c| c.index == index) {
                        c.loaded.update_previews(engine::docs::PreviewChange::Spp(Some(preview)));
                        c.clear_detail();
                        c.detail_grain = None;
                        c.detail_hover = None;
                        c.fade = None;
                        c.fade_armed = Some(ctx.input(|i| i.time));
                        self.panes.invalidate();
                        self.rendered_for = None;
                        self.spp_seconds = Some(seconds);
                        self.spp_delivered.note(c.loaded.doc(), &mode, ctx.input(|i| i.time));
                        if let Some((i, t)) = self.selected_at.filter(|(i, _)| *i == index) {
                            log(&format!("time: {i} exact after {:.0} ms", (ctx.input(|i| i.time) - t) * 1000.0));
                            timing_log::exact((ctx.input(|i| i.time) - t) * 1000.0);
                        }
                        self.refine = Refine::Done { at: ctx.input(|i| i.time) };
                        self.prefetch_due = Some(ctx.input(|i| i.time) + 0.3);
                    }
                }
                JobResult::SppCounts { index, mode, counts, seconds } => {
                    if self.spp_early != Some(index) {
                        continue;
                    }
                    // started with the click for settings changed meanwhile: not installed (the base for the settings now
                    // is on its way, see `spp_accept.rs`)
                    if self.entries.get(index).is_some_and(|e| spp_accept::arrival(&mode, &e.settings.spp_key(&e.path)) == spp_accept::Arrival::Outdated) {
                        log(&format!("spp counts {index}: base of old settings dropped"));
                        self.spp_early = None;
                        continue;
                    }
                    match self.current.as_ref().filter(|c| c.index == index) {
                        Some(c) => {
                            if c.loaded.previews.sigma {
                                self.worker.send(Job::SppInstall { index, id: c.loaded.doc(), mode, counts, seconds });
                            }
                        }
                        // Preview not opened yet: remember, show() applies it
                        None => self.spp_counts = Some((index, mode, counts, seconds)),
                    }
                }
                JobResult::SppFailed { index, error, prefetch } => {
                    let error = error.untranslated();
                    log(&format!("spp failed {index} ({}): {error}", self.entries.get(index).map_or_else(String::new, |e| e.path.display().to_string())));
                    if prefetch && self.weak_rest.take_base(index) {
                        continue;
                    }
                    if prefetch {
                        if self.spp_prefetching.as_ref().is_some_and(|(i, _)| *i == index) {
                            self.spp_prefetching = None;
                        }
                    }
                    // the comparison's field of this photo falls back to the fast preview (a cancelled base is no
                    // failure: it is asked for again)
                    self.compare_base_done(index, error != "abgebrochen");
                    if prefetch {
                        if self.current.as_ref().is_none_or(|c| c.index != index) {
                            continue;
                        }
                    }
                    self.spp_pending = None;
                    // a base computed ahead was stopped (`pools::abandon`) while the user went to its photo: ask for
                    // it again as the visible one instead of giving up on the exact base
                    if prefetch && error == "abgebrochen" && self.current.as_ref().is_some_and(|c| c.index == index) {
                        self.request_spp(index);
                        continue;
                    }
                    if self.spp_early == Some(index) {
                        self.spp_early = None;
                    }
                    if self.current.as_ref().is_some_and(|c| c.index == index) {
                        let rescued = self.current.as_ref().is_some_and(|c| c.loaded.damage.is_some());
                        // a condition of the photo (yellow line in the image info, mark in the toolbar), not a message
                        let detail = if rescued {
                            // the exact base needs intact data; the rescued part is developed by graineo itself
                            crate::menu::i18n::de("Die Datei ist beschädigt. Die volle Foveon-Verarbeitung braucht unversehrte Rohdaten; den geretteten Teil rechnet graineo selbst.").to_string()
                        } else if engine::jobs::is_damaged(&error) {
                            crate::menu::i18n::de("Datei beschädigt – graineo kann die Rohdaten nicht vollständig lesen. Gezeigt wird die Vorschau aus der Kamera.").to_string()
                        } else if error.contains("monochrome and sepia") {
                            crate::menu::i18n::de("Dieses Sigma-Foto ist in Schwarzweiß oder Sepia aufgenommen – dafür gibt es die Foveon-Basis nicht, graineo rechnet selbst.").to_string()
                        } else {
                            crate::menu::i18n::fill_de(crate::menu::i18n::de("graineo rechnet dieses Foto selbst. Ursache: {error}"), &[("error", &error)])
                        };
                        self.give_up_exact_base(index, &detail);
                    }
                }
                JobResult::CameraJpeg { index, width, height, rgb } => {
                    if let Some(c) = self.current.as_mut().filter(|c| c.index == index) {
                        let img = ColorImage::from_rgb([width, height], &rgb);
                        c.camera_jpeg = Some(ctx.load_texture("camera", img, TextureOptions::LINEAR));
                    }
                }
                JobResult::Stats { index, rect, stats } => {
                    self.stats = Some((index, rect, stats));
                }
                JobResult::Auto { index, task, before, outcome } => self.auto_done(index, task, before, outcome, ctx.input(|i| i.time)),
                JobResult::WbProbe { index, doc, stand, request, answer } => {
                    self.wb_pick.answered(doc, stand, request, answer);
                    self.wb_probe_click(index);
                }
                JobResult::Edges { index, segments } => self.guides_ui.edges_found(index, segments),
                JobResult::RawClip { path, map } => raw_clip::arrived(&path, map),
                // asked by the browser's runner over the link directly (web_runner::ask_film_catalog)
                JobResult::FilmCatalog { .. } => {}
                JobResult::AltOpened { ticket, result } => self.before.binning_alt.opened(ticket, result),
                JobResult::AutoFile { n, result } => self.auto_multi.file_done(n, result),
                JobResult::AutoFilesEnd => self.auto_multi.files_end(),
                JobResult::ChartScene { image, result, .. } => self.chart_scene_done(image, result.map_err(|e| show_text(&e))),
                JobResult::LayersExported { result } => {
                    self.layers_status = match result {
                        Ok(dir) => {
                            crate::system::open(&dir);
                            crate::trf!("Gespeichert in {a}", a = dir.display())
                        }
                        Err(e) => crate::trf!("Fehler: {e}", e = show_text(&e)),
                    };
                }
                JobResult::SceneDistribution { index, key, bins } => {
                    if self.current.as_ref().is_some_and(|c| c.index == index) {
                        self.darkroom.marker.outcome(key, bins);
                    }
                }
                JobResult::Contact { index, key, row, fields, end, target } => {
                    if target == engine::jobs::ContactTarget::Presets {
                        self.preset_images.outcome(ctx, key, fields, end);
                    } else if target == engine::jobs::ContactTarget::Recipes {
                        self.darkroom.recipes.images.outcome(ctx, key, fields, end);
                    } else if self.current.as_ref().is_some_and(|c| c.index == index) {
                        self.darkroom.contact.outcome(ctx, key, row, fields, end);
                    } else if end {
                        self.darkroom.contact.task_finished(key);
                    }
                }
                JobResult::Measured(m) => crate::perf_mode::record(m),
                // answers to the library generator's own jobs (`preview_maker.rs`), never sent through this worker
                JobResult::PreviewLoaded { .. } => {}
                JobResult::LargePreview { file, path, settings } => crate::large_preview::schedule(file, &path, &settings, engine::fingerprint::settings_fp(&settings), || false),
                JobResult::Thumbnail { image, file, rgb: (w, h, px) } => {
                    self.thumbnails_running.remove(&image);
                    // w = 0: the photo could not be rendered (its old preview stays)
                    if let Some(img) = image::RgbImage::from_raw(w as u32, h as u32, px).filter(|_| w > 0 && h > 0) {
                        self.lib.turned.clear(image);
                        // only a texture that exists is renewed (the filmstrip otherwise shows the library's preview,
                        // renewed below) – thousands of edited photos must not each get a texture of their own
                        if let Some(t) = self.entries.iter_mut().find(|e| e.image == image).and_then(|e| e.thumb.as_mut()) {
                            t.set(ColorImage::from_rgb([w, h], img.as_raw()), TextureOptions::LINEAR);
                        }
                        self.lib.store_developed(ctx, file, img, file > 0, false);
                    }
                    // the next part of the previews once this one is done
                    if self.thumbnails_running.is_empty() {
                        self.compute_thumbnails();
                    }
                }
                JobResult::Variants { index, key, images } => {
                    if self.current.as_ref().is_some_and(|c| c.index == index) {
                        self.darkroom.probe.outcome(ctx, key, images);
                    }
                }
                JobResult::FilmThumbs { index, key, thumbs, end, background } => {
                    self.film_previews.receive(ctx, index, key, thumbs, end, background);
                }
                JobResult::HoverSuperseded { index, settings } => {
                    if self.entries.get(index).is_some() && self.compare_settings_of(index) == settings {
                        self.compare_develop_dropped(index);
                    }
                    // replaced by a newer hover (the newest one is still on its way: `hover_preset` stays) or crashed
                    if self.stress.as_ref().is_some_and(|s| s.hover_enabled()) {
                        stress::HOVER_SUPERSEDED.fetch_add(1, Ordering::Relaxed);
                    }
                    if self.current.as_ref().is_some_and(|c| c.index == index) {
                        self.panes.forget_request(&settings);
                        self.darkroom.compare.forget_request(&settings);
                        if self.darkroom.recipes.hover_sent.as_ref().is_some_and(|(s, _)| *s == settings) {
                            self.darkroom.recipes.hover_sent = None;
                        }
                    }
                }
                JobResult::HoverRendered { index, settings, width, height, rgb } if self.compare_take_developed(ctx, index, &settings, width, height, &rgb) => {}
                JobResult::HoverRendered { index, settings, width, height, rgb } => {
                    if self.stress.as_ref().is_some_and(|s| s.hover_enabled()) {
                        stress::HOVER_RENDERED.fetch_add(1, Ordering::Relaxed);
                    }
                    let current = self.current.as_ref().is_some_and(|c| c.index == index);
                    if current && self.darkroom.compare.active() {
                        let img = ColorImage::from_rgb([width, height], &rgb);
                        self.darkroom.compare.set_texture(ctx, settings.clone(), img);
                    }
                    if current {
                        self.panes.accept_preview(ctx, &settings, ColorImage::from_rgb([width, height], &rgb));
                    }
                    if current && self.hover_preset.as_ref() == Some(&settings) {
                        let img = ColorImage::from_rgb([width, height], &rgb);
                        match &mut self.hover_tex {
                            Some((s, t)) => {
                                t.set(img, TextureOptions::LINEAR);
                                *s = settings;
                            }
                            None => self.hover_tex = Some((settings, ctx.load_texture("hover-preset", img, TextureOptions::LINEAR))),
                        }
                    }
                }
                JobResult::Camf { index, camf } => {
                    if self.camf.index == Some(index) {
                        match camf {
                            Ok(c) => self.camf.camf = Some(c),
                            Err(e) => self.camf.error = Some(e.untranslated()),
                        }
                    }
                }
                // one line of the export's diagnosis (`engine::export_diagnosis`) for `timings.log`
                JobResult::ExportTiming { line } => crate::timing_log::export(line),
                JobResult::ExportProgress { done, total, message, failed, written } => {
                    let message = show_text(&message);
                    self.export_progress = (done, total);
                    self.export_status = format!("{done}/{total} {message}");
                    if let Some(p) = failed {
                        self.export_failures.push((Some(p).filter(|p| !p.as_os_str().is_empty()), message.clone()));
                    }
                    self.export_note_written(written);
                    if done == total && self.exporting {
                        self.exporting = false;
                        // result in the status in the title bar: a short success, or an error that stays until closed
                        let failures = std::mem::take(&mut self.export_failures);
                        let photos = |n: usize| if n == 1 { crate::tr("1 Foto").to_string() } else { crate::trf!("{n} Fotos", n = n) };
                        let cancelled = engine::jobs::EXPORT_CANCEL.load(std::sync::atomic::Ordering::SeqCst);
                        let succeeded = !cancelled && failures.is_empty();
                        if cancelled {
                            self.notes.done(crate::trf!("Export {a}", a = crate::menu::i18n::tr_msg(&message)), ctx.input(|i| i.time));
                        } else if failures.is_empty() {
                            self.notes.done(crate::trf!("Export fertig · {a}", a = photos(total)), ctx.input(|i| i.time));
                        } else {
                            let all = failures.iter().any(|(p, _)| p.is_none()) || failures.len() >= total;
                            let title = if all { crate::tr("Export fehlgeschlagen").to_string() } else { crate::trf!("Export: {a} von {b} fehlgeschlagen", a = failures.len(), b = total) };
                            let retry: Vec<PathBuf> = if all { std::mem::take(&mut self.export_items) } else { failures.iter().filter_map(|(p, _)| p.clone()).collect() };
                            // the usual cause in one plain sentence, otherwise the first message
                            let denied = failures.iter().any(|(_, m)| m.contains("os error 13") || m.contains("os error 30") || m.contains("Permission denied"));
                            let cause = if denied {
                                crate::tr("Keine Schreibrechte im Zielordner.").to_string()
                            } else if failures.len() > 1 {
                                crate::trf!("{c} (und {n} weitere)", c = failures[0].1, n = failures.len() - 1)
                            } else {
                                failures[0].1.clone()
                            };
                            let dir = self.export_shown_dir();
                            self.notes.fault(activity::Fault {
                                title,
                                cause,
                                subject: dir.as_ref().map(|d| crate::trf!("{a} · Ziel: {d}", a = photos(failures.len()), d = d.display())).unwrap_or_default(),
                                // no waiting for the drive here: a folder known to be gone is not offered
                                reveal: dir.filter(|d| crate::path_check::peek(d, crate::path_check::Kind::Dir) != Some(false)),
                                retry: (!retry.is_empty()).then_some(activity::Retry::Export(retry)),
                            });
                        }
                        self.export_after_finished(ctx, succeeded);
                    }
                }
            }
        }
    }

    /// Re-render or re-denoise the preview when settings have changed;
    /// start the SPP base and preloading at the right time.
    fn schedule(&mut self, now: f64) {
        // the automatic operating mode switched: say so once in the title bar (never silently, see `perf_mode`)
        if let Some(st) = perf_mode::take_change() {
            self.notes.done(perf_mode::change_text(&st), now);
        }
        // binning switched: the photo has another size, open it again (see binning_ui.rs)
        self.binning_check();
        // engine of the raw stage switched (graineo ↔ Apple, other Apple version): open the photo again (apple_raw.rs)
        self.engine_check();
        // dwell over: open the selected image now
        if let Some((i, due)) = self.browse.open_due {
            if now >= due {
                self.browse.open_due = None;
                if self.loading == Some(i) {
                    self.start_open(i);
                }
            }
        }
        // full resolution of the current image in the background (only while it is looked at)
        if let Some((i, due)) = self.browse.full_due {
            if self.current.as_ref().is_none_or(|c| c.index != i) {
                self.browse.full_due = None;
            } else if now >= due && self.loading.is_none() && self.preload_running.is_empty() {
                self.browse.full_due = None;
                let c = self.current.as_ref().unwrap();
                // other formats: the engine decides whether it is worth it now (`engine::jobs::full_ahead_wanted`)
                if c.loaded.facts.is_some() && engine::env::var_os("GRAINEO_NO_FULL_AHEAD").is_none() {
                    let settings = self.entries[i].settings.clone();
                    // other formats: the planner decides with the view (`detail_plan::full_ahead_now`); the photo's own
                    // facts (full resolution there, a merge it would start, memory and card room by the measured need of
                    // this way) the engine checks where the document is (`engine::jobs::full_ahead_wanted`)
                    let facts = detail_plan::FullAheadFacts { full_ready: false, merge_needed: false, switched_off: false, sensor_view: self.tab == Tab::Sensor, room: &|| true };
                    if detail_plan::full_ahead_now(&detail_plan::plan(), &facts) {
                        self.worker.send(Job::PrepareFull { index: i, id: c.loaded.doc(), settings, generation: engine::live::Generation::now(&self.open_generation) });
                    }
                }
            }
        }
        // Watchdog: "Refining …" must never hang. If no computation is running for the current
        // image anymore (e.g. result discarded during fast switching), the
        // base is re-requested, or the indicator ends if the base is already there.
        if let (Refine::Working { since }, Some(c)) = (self.refine, self.current.as_ref()) {
            let idx = c.index;
            let in_flight = self.spp_pending.is_some()
                || self.spp_due.is_some()
                || self.spp_early == Some(idx)
                || self.spp_prefetching.as_ref().is_some_and(|(i, _)| *i == idx);
            // Time limit: whatever got lost – after this time at the latest it is
            // re-requested (at most twice), after that the fast preview stays.
            // counted from display (opening itself can take long on a busy Mac)
            let limit = SPP_DELAY_SECS + 4.0 * self.spp_expected + 15.0;
            let from = since.max(self.shown_at);
            if in_flight && self.loading.is_none() && now - from > limit && c.loaded.previews.spp.is_none() {
                log(&format!(
                    "watchdog: time limit {idx} after {:.1} s (pending {}, due {:?}, early {:?}, ahead {:?}, attempt {})",
                    now - from,
                    self.spp_pending.is_some(),
                    self.spp_due,
                    self.spp_early,
                    self.spp_prefetching.as_ref().map(|(i, _)| *i),
                    self.refine_retries
                ));
                self.spp_cancel.cancel();
                if let Some((_, cancel)) = self.spp_prefetching.take() {
                    cancel.cancel();
                }
                self.spp_pending = None;
                self.spp_due = None;
                self.spp_early = None;
                self.spp_counts = None;
                if self.refine_retries < 2 && develop::Session::uses_spp(&self.entries[idx].settings) {
                    self.refine_retries += 1;
                    self.refine = Refine::Working { since: now };
                    self.request_spp(idx);
                } else {
                    self.refine = Refine::None;
                    photo_state::set(&self.entries[idx].path, photo_state::sigma_exact(crate::menu::i18n::de("Die Berechnung hat zu lange gedauert. graineo zeigt die eigene Entwicklung; beim nächsten Öffnen wird es erneut versucht.")));
                }
            } else if !in_flight && now - since > 1.0 {
                if c.loaded.previews.spp.is_some() {
                    log(&format!("watchdog: refining {idx} ended (base present)"));
                    self.refine = Refine::None;
                } else if develop::Session::uses_spp(&self.entries[idx].settings) {
                    log(&format!("watchdog: SPP base {idx} re-requested"));
                    self.request_spp(idx);
                } else {
                    self.refine = Refine::None;
                }
            }
        }
        // Crop at full resolution is waiting for Sigma's base: request it if nothing is running
        // (for images from the cache usually a hit in the disk cache, ≈ 0.2 s)
        let wants = self.detail_wants_spp.take().filter(|_| self.loading.is_none());
        // a weak computer zoomed in: only the part of the base the crop needs (`detail_plan::stage_extent`)
        if let Some(detail_plan::Extent::Rect(rect)) = wants {
            self.request_spp_window(rect);
        } else if wants.is_some() {
            // zoomed while the operating mode still waits for the dwell: the user needs the exact base now
            if self.spp_due.is_some_and(|due| due > now) && self.spp_settle.is_none() {
                log("detail: dwell for the SPP base cut short (zoom)");
                self.spp_due = Some(now);
            }
            if let Some(idx) = self.current.as_ref().map(|c| c.index) {
                let busy = self.spp_pending.is_some() || self.spp_due.is_some() || self.spp_early == Some(idx) || self.spp_prefetching.as_ref().is_some_and(|(i, _)| *i == idx);
                if !busy && self.refine_retries < 2 && self.spp_may_ask_again(idx, now) {
                    log(&format!("detail: SPP base for {idx} requested"));
                    self.request_spp(idx);
                }
            }
        }
        // paging fast: no exact base yet (it would be cancelled again by the next photo); it starts once the user stays
        if self.spp_due.is_some_and(|due| now >= due) && self.spp_settle.is_none() && self.zoom <= 1.0 && self.browse.fast(now) {
            self.spp_due = Some(now + 0.2);
        }
        if let Some(due) = self.spp_due {
            if now >= due && self.loading.is_none() {
                self.spp_due = None;
                if let Some(k) = self.spp_settle.take() {
                    log(&format!("spp base: settings rested, base started ({})", if k.mono { "black & white" } else { "colour" }));
                }
                if let Some(i) = self.current.as_ref().map(|c| c.index) {
                    self.request_spp(i);
                }
            }
        }
        // the exact view waits for the dwell of the operating mode: the spinner's tooltip says why and how long
        let waiting = match (self.refine, self.spp_due, &self.spp_settle) {
            (Refine::Working { .. }, Some(due), None) if due > now && self.spp_wait > SPP_DELAY_SECS => {
                let st = perf_mode::status();
                Some(crate::trf!("{t}: genaue Ansicht in {n} s, beim Zoomen sofort ({c})", t = st.tier.name(), n = (due - now).ceil().max(1.0) as u32, c = st.cause.text()))
            }
            _ => None,
        };
        work_step::set_waiting(waiting);
        // Library: preload the clicked image immediately (see `preload_selection`)
        if self.in_grid() {
            let b = self.lib.active_image();
            if b != self.preload_image {
                self.preload_image = b;
                if let Some(i) = self.active_entry() {
                    self.preload_selection(i);
                }
            }
        }
        // paging fast: no preloading (it would only compete with the images actually looked at)
        if self.prefetch_due.is_some_and(|due| now >= due) && self.browse.fast(now) {
            self.prefetch_due = Some(now + 0.2);
        }
        if let Some(due) = self.prefetch_due {
            if now >= due && self.loading.is_none() && self.spp_pending.is_none() {
                self.prefetch_due = None;
                if engine::env::var_os("GRAINEO_NO_PREFETCH").is_none() {
                    self.prefetch_neighbors();
                    self.maybe_prefetch_spp();
                }
            }
        }
        let Some(c) = &self.current else { return };
        // neural denoising of the photo on screen: computed in the background, rendered again once it is there
        let ai = crate::ai_denoise_ui::step(&self.worker, c.loaded.handle.id(), c.loaded.facts.as_ref(), &self.entries[c.index].settings);
        if let Some(text) = ai.done {
            self.notes.done(text, now);
        }
        if ai.rerender {
            if let Some(c) = self.current.as_mut() {
                c.clear_detail();
                c.detail_grain = None;
                c.detail_hover = None;
            }
            self.panes.invalidate();
            self.rendered_for = None;
        }
        let Some(c) = &self.current else { return };
        let s = self.entries[c.index].settings.clone();
        self.edit_log.observe(c.index, &self.entries[c.index].path, &s);
        // Colour mode changed: recompute the SPP base (converted linearly until then)
        if develop::Session::uses_spp(&s) && c.loaded.previews.sigma {
            let index = c.index;
            let wanted = s.spp_key(&self.entries[index].path);
            // the base on screen cannot stand in for the new settings (colour ↔ black & white): the fast preview with
            // the new settings until their base is there, never the picture of the old ones (see `spp_accept.rs`)
            if let Some(k) = c.loaded.previews.spp.as_ref().and_then(|k| k.as_ref()).filter(|k| !spp_accept::stands_in(k, &wanted)) {
                log(&format!("spp base {index} ({}) does not fit the new settings: fast preview until the new base", if k.mono { "black & white" } else { "colour" }));
                if let Some(c) = self.current.as_mut() {
                    c.loaded.update_previews(engine::docs::PreviewChange::Spp(None));
                    c.clear_detail();
                    c.detail_grain = None;
                    c.detail_hover = None;
                }
                self.panes.invalidate();
                self.rendered_for = None;
                self.spp_settle = Some(wanted.clone());
                self.spp_due = None;
            }
            // a base still being computed for settings changed meanwhile: cancelled right away (it would compute for
            // nothing; finished anyway, it stays in the disk cache)
            if self.spp_pending.as_ref().is_some_and(|k| *k != wanted) {
                log(&format!("spp base {index}: settings changed while computing, old job cancelled"));
                self.spp_cancel.cancel();
                self.spp_pending = None;
                if self.spp_early == Some(index) {
                    self.spp_early = None;
                    self.spp_counts = None;
                }
                if let Some((_, cancel)) = self.spp_prefetching.take_if(|(i, _)| *i == index) {
                    cancel.cancel();
                }
                self.spp_settle.get_or_insert_with(|| wanted.clone());
                self.spp_due = None;
            }
            let Some(c) = &self.current else { return };
            let shown = c.loaded.previews.spp.clone().flatten();
            let now = self.now();
            match spp_accept::step(self.spp_pending.is_some(), shown.as_ref(), self.spp_settle.as_ref(), &wanted) {
                spp_accept::Step::Wait => {}
                spp_accept::Step::BackToShown => {
                    log(&format!("spp base {index}: settings back to the base shown, nothing started"));
                    self.spp_settle = None;
                    self.spp_due = None;
                }
                // start once the settings have rested (fast preview with the new settings until then), never for each
                // step of a quick back and forth
                spp_accept::Step::Settle => {
                    if self.spp_settle.as_ref() != Some(&wanted) || self.spp_due.is_none() {
                        self.spp_settle = Some(wanted);
                        self.spp_due = Some(now + spp_accept::SETTLE_SECS);
                        if matches!(self.refine, Refine::None | Refine::Done { .. }) {
                            self.refine = Refine::Working { since: now };
                        }
                    }
                }
                // Noise slider back to default, or image from memory without SPP
                // (no longer once the watchdog has given up on this image)
                spp_accept::Step::Plain => {
                    // (a weak computer keeps the fitted view on the preview until the base is asked for, `detail_plan`)
                    let withheld = preview_hold::enabled() && preview_hold::rough_for(c.loaded.cal.as_ref());
                    let wanted_now = detail_plan::sigma_base(&detail_plan::plan(), &self.sigma_facts(index, withheld)) != detail_plan::BaseStart::WhenAsked;
                    if wanted_now && self.spp_due.is_none() && matches!(self.refine, Refine::None) && self.refine_retries < 2 {
                        self.request_spp(index);
                        return;
                    }
                }
            }
        }
        let Some(c) = &self.current else { return };
        if self.preparing || self.rendering {
            return;
        }
        // high ISO without its exact base: the fast preview is too rough to be shown, the picture on screen stays
        // until the base is there (see `preview_hold.rs`)
        if self.holds_fast_preview(c, &s) {
            if self.held_logged != Some(c.index) {
                self.held_logged = Some(c.index);
                log(&format!("render {}: fast preview withheld (high ISO), waiting for the exact base", c.index));
            }
            return;
        }
        self.held_logged = None;
        let own_key = s.own_key(&c.loaded.path);
        if c.loaded.previews.sigma && c.loaded.previews.own_key != own_key && s.view == View::Developed {
            self.preparing = true;
            self.worker.send(Job::Prepare { index: c.index, id: c.loaded.doc(), settings: s, own_key });
            return;
        }
        // the tone equalizer graph is shown without a zone histogram of this photo: render once more to collect it
        if tone_eq_ui::needs_render(c.index) | harmony_ui::needs_render(c.index) {
            self.rendered_for = None;
        }
        // the colour band has no histogram of the colours before the mixer yet (color_band.rs)
        if color_band::needs_render(c.index) {
            self.rendered_for = None;
        }
        if self.rendered_for.as_ref() != Some(&(c.index, s.clone())) {
            if engine::env::var_os("GRAINEO_LOG").is_some() {
                let from = match c.loaded.previews.spp.as_ref().filter(|_| develop::Session::uses_spp(&s)).and_then(|k| k.as_ref()) {
                    Some(k) => format!("exact base ({})", if k.mono { "black & white" } else { "colour" }),
                    None => "fast preview".into(),
                };
                log(&format!("render {} sent ({}) from {from}", c.index, if s.monochrome { "black & white" } else { "colour" }));
            }
            self.rendering = true;
            // what the panels want collected with this render (tone equalizer graph, colour mixer band)
            let (zones, hues) = (tone_eq_ui::graph_wanted(), color_band::request(c.index, &s));
            self.worker.send(Job::Render {
                index: c.index,
                id: c.loaded.doc(),
                stand: c.loaded.previews.stand,
                settings: s,
                before: false,
                full_size: c.loaded.full_size,
                zones,
                hues,
                live_thumb: self.egui_ctx.input(|i| i.pointer.any_down()),
            });
        }
    }

    /// Is the render from the fast preview withheld for the photo on screen with these settings (high ISO, exact base
    /// on its way)? See `preview_hold.rs`.
    fn holds_fast_preview(&self, c: &Current, s: &Settings) -> bool {
        preview_hold::enabled() && c.loaded.previews.sigma && c.loaded.facts.is_none() && preview_hold::hold(preview_hold::Facts::of_loaded(&c.loaded).state(s, self.refine_retries >= 2))
    }

    /// Do pictures derived from the photo on screen (film and preset tiles, hover and comparison previews, contact
    /// rows) wait with these settings? They wait like the main picture while its fast preview is withheld: none of
    /// them is ever made from the rough data; each asks again in a later frame.
    pub(crate) fn derived_waits(&self, s: &Settings) -> bool {
        self.current.as_ref().is_some_and(|c| self.holds_fast_preview(c, s))
    }

    /// A wide-angle correction pasted, synchronised or applied by a preset onto a photo whose field of view was not
    /// known yet (`paste::merge` never copies it): take it from the photo's own file once it is open.
    fn fill_wide_focal(&mut self, index: usize, loaded: &engine::docs::Loaded) {
        let (Some(f), Some(e)) = (loaded.focal35, self.entries.get(index)) else { return };
        if e.settings.wide_angle.on && e.settings.wide_angle.focal35 <= 0.0 {
            let mut s = e.settings.clone();
            s.wide_angle.focal35 = f;
            self.set_settings(index, &s);
        }
    }

    /// Compute Sigma's exact base for the current image in the background.
    /// May the zoomed view ask for the base of the photo on screen (again)? Not when exactly this base was delivered and
    /// the engine still reports another one installed (`spp_accept::Delivered`: warned once, never a loop).
    fn spp_may_ask_again(&mut self, index: usize, now: f64) -> bool {
        let Some(c) = self.current.as_ref().filter(|c| c.index == index) else { return false };
        let wanted = self.entries[index].settings.spp_key(&self.entries[index].path);
        match self.spp_delivered.again(c.loaded.doc(), &wanted, c.loaded.previews.base.installed(), now) {
            engine::spp_accept::Again::Ask => true,
            engine::spp_accept::Again::Wait => false,
            engine::spp_accept::Again::Refuse { warn } => {
                if let Some(w) = warn {
                    log(&format!("warning: {w}"));
                }
                false
            }
        }
    }

    /// The exact base of the current photo `index` failed or cannot be used: no new attempt while the photo stays open
    /// (otherwise an endless loop "Refining …", e.g. for Sigma photos shot in black & white/sepia, for which the exact
    /// base does not exist); the fast preview is shown ([`preview_hold`]), `detail` names the reason as a condition of
    /// the photo (yellow line in the image info, mark in the toolbar).
    fn give_up_exact_base(&mut self, index: usize, detail: &str) {
        self.refine = Refine::None;
        self.refine_retries = 2;
        photo_state::set(&self.entries[index].path, photo_state::sigma_exact(detail));
    }

    /// What the planner needs to know about the exact base of photo `index` (`withheld`: its own preview is too rough
    /// to be shown, `preview_hold`).
    fn sigma_facts(&self, index: usize, withheld: bool) -> detail_plan::SigmaFacts {
        let e = &self.entries[index];
        let key = e.settings.spp_key(&e.path);
        let moved = self.spp_open_key.as_ref().is_some_and(|(i, k)| *i == index && detail_plan::base_sliders_changed(k, &key));
        detail_plan::SigmaFacts {
            uses_base: develop::Session::uses_spp(&e.settings) && engine::image_kind::of(&e.path) == engine::image_kind::ImageKind::Foveon,
            preview_withheld: withheld,
            asked: moved || detail_plan::preview_cannot_show(&key),
            paging_fast: self.browse.fast(self.now()),
            // (the key's camera class: Quattro or Classic; Classic opens with the exact view anyway)
            quattro: key.prepared,
            // zoomed in on a photo whose base can be computed in parts: the zoomed view asks for its parts itself
            zoomed_parts: self.zoom > 1.01 && self.current.as_ref().filter(|c| c.index == index).is_some_and(|c| self.stage_facts(c, &e.settings, c.loaded.full_size).part_possible),
        }
    }

    /// What the owner of the base / detail stage of the photo on screen says about computing a part of it
    /// (`detail_plan::stage_extent`): Sigma – a Merrill colour base whose settings need nothing of the whole image, not
    /// computed on the card; other formats – their detail stage (`rawdev::RawFacts::part_possible`).
    fn stage_facts(&self, c: &Current, settings: &Settings, full: [usize; 2]) -> detail_plan::StageFacts {
        let margin = rawdev::RawDoc::region_margin(settings, full);
        let path = &self.entries[c.index].path;
        let (part_possible, on_card) = match &c.loaded.facts {
            None if develop::Session::uses_spp(settings) => {
                let key = settings.spp_key(path);
                let possible = develop::spp::window_possible(path, &key) && !develop::session::needs_whole_base_for_parts(&settings.effective());
                (possible, key.engine == develop::SppEngine::Fast && pools::gpu_allowed())
            }
            Some(doc) => (doc.part_possible(settings), doc.detail_on_card),
            None => (false, false),
        };
        detail_plan::StageFacts { margin, part_possible, on_card }
    }

    /// A weak computer zoomed in: compute the part `rect` (x, y, width, height of the base) of the base the crop needs
    /// on its own (`Job::Spp` with `only`), unless one is on its way, the whole base is coming, or a part already held
    /// serves it.
    fn request_spp_window(&mut self, rect: [usize; 4]) {
        let Some(c) = self.current.as_ref() else { return };
        if c.loaded.facts.is_some() {
            return;
        }
        let id = c.loaded.doc();
        let index = c.index;
        let mode = self.entries[index].settings.spp_key(&self.entries[index].path);
        if self.spp_window_pending.as_ref().is_some_and(|(k, _, _)| *k == mode) || self.spp_pending.as_ref() == Some(&mode) || self.refine_retries >= 2 {
            return;
        }
        log(&format!("detail: part {rect:?} of the SPP base for {index} requested ({:.1} MP)", (rect[2] * rect[3]) as f64 / 1e6));
        let cancel = engine::live::Cancel::new();
        self.spp_window_pending = Some((mode.clone(), rect, cancel.clone()));
        self.worker.send(Job::Spp { index, path: self.entries[index].path.clone(), id: Some(id), mode, cancel, prefetch: false, only: Some(rect) });
    }

    fn request_spp(&mut self, index: usize) {
        let Some(c) = self.current.as_ref().filter(|c| c.index == index) else { return };
        if !c.loaded.previews.sigma {
            return;
        }
        let id = Some(c.loaded.doc());
        let mode = self.entries[index].settings.spp_key(&self.entries[index].path);
        self.spp_settle = None;
        self.spp_cancel.cancel();
        self.spp_cancel = engine::live::Cancel::new();
        self.cancel_prefetches(|_| false);
        if let Some((i, cancel)) = self.spp_prefetching.take() {
            if i != index {
                cancel.cancel();
            } else {
                // computed ahead and still running: wait for it (made for other settings, it is dropped on arrival and
                // asked for again)
                self.spp_prefetching = Some((i, cancel));
                self.spp_pending = Some(mode);
                return;
            }
        }
        self.spp_pending = Some(mode.clone());
        let since = match self.refine {
            Refine::Working { since } => since,
            _ => self.now(),
        };
        self.refine = Refine::Working { since };
        self.worker.send(Job::Spp {
            index,
            path: self.entries[index].path.clone(),
            id,
            mode,
            cancel: self.spp_cancel.clone(),
            prefetch: false,
            only: None,
        });
    }

    /// Precompute the SPP base of the next image as soon as the current one is done and the
    /// next one has been preloaded – when paging on, it is then SPP-exact immediately.
    fn maybe_prefetch_spp(&mut self) {
        if self.spp_prefetching.is_some() || self.spp_pending.is_some() || self.spp_due.is_some() {
            return;
        }
        // operating mode "Saving": nothing computed ahead (`perf_mode`)
        if !detail_plan::plan().base_ahead {
            return;
        }
        let Some(cur) = self.current.as_ref().map(|c| c.index) else { return };
        let vis = self.visible();
        let Some(next) = next_in_direction(&vis, cur, self.nav_dir) else { return };
        if !self.entries[next].loaded {
            return;
        }
        let settings = &self.entries[next].settings;
        if !develop::Session::uses_spp(settings) {
            return;
        }
        let Some((_, loaded)) = self.cache.iter().find(|(i, _)| *i == next) else { return };
        if loaded.previews.spp.is_some() {
            return;
        }
        if !loaded.previews.sigma {
            return;
        }
        let id = Some(loaded.doc());
        // a base with the neural denoising is not computed ahead (seconds of full load for a photo perhaps never
        // shown); it starts, with its progress in the title bar, when the photo is shown
        if settings.spp_key(&self.entries[next].path).ai > 0 {
            return;
        }
        let way = if settings.spp_key(&self.entries[next].path).prepared { pools::need::Way::Quattro } else { pools::need::Way::Merrill };
        let need = pools::need::full_resolution(way, pools::gpu_allowed(), (loaded.full_size[0] * loaded.full_size[1]) as u64);
        if !engine::mem_budget::room_ahead("Sigma base ahead", need.ram) {
            return;
        }
        let cancel = engine::live::Cancel::new();
        self.spp_prefetching = Some((next, cancel.clone()));
        log(&format!("spp precompute {next}"));
        self.worker.send(Job::Spp {
            index: next,
            path: self.entries[next].path.clone(),
            id,
            mode: settings.spp_key(&self.entries[next].path),
            cancel: cancel,
            prefetch: true,
            only: None,
        });
    }

    /// Selection in the grid (first click): load and fully develop the image in the background right away, so that the double click
    /// shows it without waiting and without a change in appearance.
    fn preload_selection(&mut self, n: usize) {
        if engine::env::var_os("GRAINEO_NO_PREFETCH").is_some() || n >= self.entries.len() {
            return;
        }
        // the preload of the previous selection is obsolete
        self.preload_cancel.cancel();
        self.preload_cancel = engine::live::Cancel::new();
        if self.cache.iter().any(|(c, _)| *c == n) || self.current.as_ref().is_some_and(|c| c.index == n) || self.preload_running.contains(&n) {
            return;
        }
        self.ensure_entry(n);
        let e = &self.entries[n];
        if engine::image_kind::of(&e.path).editable() && developable_state(e.state) {
            self.preload_running.push(n);
            self.worker.send(Job::Prefetch { index: n, path: e.path.clone(), settings: e.settings.clone(), copy: e.copy.clone(), cancel: self.preload_cancel.clone() });
        }
    }

    /// New cancel flag for preloading image `n`.
    fn prefetch_flag(&mut self, n: usize) -> engine::live::Cancel {
        let flag = engine::live::Cancel::new();
        self.prefetch_flags.retain(|(i, _)| *i != n);
        self.prefetch_flags.push((n, flag.clone()));
        flag
    }

    /// Cancel all preloads of neighbours except those for which `keep` holds.
    fn cancel_prefetches(&mut self, keep: impl Fn(usize) -> bool) {
        // the photos of the comparison keep loading
        let pool = self.cmp.pool.clone();
        self.prefetch_flags.retain(|(n, flag)| {
            let k = keep(*n) || pool.contains(n);
            if !k {
                flag.cancel();
            }
            k
        });
    }

    /// Preload neighbouring images: in the direction of travel one, then one behind. Only one preload
    /// at a time – the next one starts when the previous one has arrived (see `JobResult::Opened`),
    /// so the nearest neighbour is always ready first.
    fn prefetch_neighbors(&mut self) {
        let Some(i) = self.current.as_ref().map(|c| c.index) else { return };
        let d = self.nav_dir;
        // with the large previews decoded ahead one RAW in the direction of travel is enough (and the one behind; not
        // in the operating mode "Saving")
        let behind = detail_plan::plan().neighbours_behind;
        let order = [i as isize + d, i as isize - d];
        let order = &order[..if behind { 2 } else { 1 }];
        for n in order.iter().copied().filter(|&n| n >= 0 && (n as usize) < self.entries.len()).map(|n| n as usize) {
            if self.preload_running.contains(&n) {
                return; // one preload at a time; this one reports back and continues the chain
            }
            if !self.cache.iter().any(|(c, _)| *c == n) && engine::image_kind::of(&self.entries[n].path).editable() && developable_state(self.entries[n].state) {
                if !engine::mem_budget::room_ahead("preloading the neighbour", engine::mem_budget::OPEN_BYTES) {
                    return;
                }
                self.ensure_entry(n);
                self.preload_running.push(n);
                let cancel = self.prefetch_flag(n);
                self.worker.send(Job::Prefetch { index: n, path: self.entries[n].path.clone(), settings: self.entries[n].settings.clone(), copy: self.entries[n].copy.clone(), cancel: cancel });
                return;
            }
        }
    }

    /// The large preview of the selected image shows exactly its settings (fingerprint): keep it on screen when the
    /// image has loaded (see the hold in [`browse::Browse`]).
    /// Drop the whole-image job at full resolution (image or settings changed).
    fn cancel_full_job(&mut self) {
        // the job itself sees the image change (`open_generation`) and drops itself
        self.full_job = None;
    }

    fn try_hold(&mut self, index: usize) {
        let e = &self.entries[index];
        if e.copy.is_some() || engine::image_kind::of(&e.path) == engine::image_kind::ImageKind::Foveon {
            return;
        }
        let (path, image, stored, settings) = (e.path.clone(), e.image, e.stored, e.settings.clone());
        let expected = self.browse.expected(index, &settings, stored, &path, None);
        if browse::large(&path, library::preview::large()) != Some(expected) {
            return;
        }
        if let Some((t, true)) = self.lib.large_preview(image) {
            self.browse.hold = Some((index, t, expected));
        }
    }

    /// Read the sidecars of the next images in the direction of travel (and the one behind) in the background: on the
    /// NAS each read took up to seconds, and selecting an image read its sidecar in the UI thread.
    fn read_sidecars_ahead(&mut self, index: usize, d: isize) {
        let jobs: Vec<(i64, PathBuf, Option<String>)> = (1..=browse::LARGE_AHEAD)
            .map(|k| index as isize + k * d)
            .chain([index as isize - d])
            .filter(|&n| n >= 0 && (n as usize) < self.entries.len())
            .map(|n| &self.entries[n as usize])
            .filter(|e| !e.loaded && !self.sidecars_pending.contains(&e.image))
            .map(|e| (e.image, e.path.clone(), e.copy.clone()))
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.sidecars_pending.extend(jobs.iter().map(|j| j.0));
        let out = self.sidecars_ahead.clone();
        let ctx = self.egui_ctx.clone();
        sysdirs::thread::background("sidecars-ahead", move || {
            for (image, path, copy) in jobs {
                let (settings, meta, stored) = sidecar::load_entry(&path, copy.as_deref());
                out.lock().unwrap().push((image, settings, meta, stored));
            }
            ctx.request_repaint();
        });
    }

    /// Sidecars read ahead: into the entries not read yet.
    fn take_sidecars_ahead(&mut self) {
        let done = std::mem::take(&mut *self.sidecars_ahead.lock().unwrap());
        for (image, settings, meta, stored) in done {
            self.sidecars_pending.remove(&image);
            let Some(i) = self.entries.iter().position(|e| e.image == image && !e.loaded) else { continue };
            let opened = self.lib.rating_pending(image);
            self.apply_sidecar(i, settings, meta, stored, opened);
        }
    }

    /// Decode the large previews of this image and ahead in the direction of travel (and one behind), so that paging
    /// shows them at once.
    fn request_large_ahead(&mut self, index: usize) {
        let d = self.nav_dir;
        if self.browse.ahead_for == Some((index, d)) {
            return;
        }
        self.browse.ahead_for = Some((index, d));
        self.read_sidecars_ahead(index, d);
        let images: Vec<i64> = (0..=browse::LARGE_AHEAD)
            .map(|k| index as isize + k * d)
            .chain([index as isize - d])
            .filter(|&n| n >= 0 && (n as usize) < self.entries.len())
            .map(|n| &self.entries[n as usize])
            .filter(|e| e.copy.is_none())
            .map(|e| e.image)
            .collect();
        self.lib.prefetch_large(&images);
    }

    fn export(&mut self, indices: Vec<usize>) {
        // "next to the original": the folder of the first photo is checked for writing; each photo's own folder is
        // checked again in the job (the planned names are absolute there)
        let beside = self.export_naming.beside;
        let dir = if beside { indices.first().and_then(|&i| self.entries.get(i)).and_then(|e| e.path.parent().map(PathBuf::from)) } else { self.export_dir.clone() };
        let Some(dir) = dir else { return };
        // never into an Apple Photos library or another program's package (checked again right before writing)
        if let Err(e) = library::write_target::check(&dir) {
            self.notes.fault(activity::Fault { title: crate::tr("Export fehlgeschlagen").into(), cause: menu::i18n::tr_msg(&e).into_owned(), subject: dir.display().to_string(), reveal: None, retry: None });
            if !beside {
                self.export_dir = None;
            }
            return;
        }
        // writable? the message comes before the run, not as an error in the middle of it. The write test runs in
        // the background (a hanging network drive must not freeze the window); `poll_export_probe` goes on.
        if self.export_probe.is_some() {
            return;
        }
        self.exporting = true;
        engine::jobs::EXPORT_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
        self.export_status = crate::tr("Zielordner wird geprüft …").into();
        self.export_probe = Some(export_probe::ExportProbe::start(&self.egui_ctx, dir, indices));
    }

    /// Once per frame: the write test of the export target is done -> the export goes on (or is refused).
    fn poll_export_probe(&mut self) {
        let Some(p) = &self.export_probe else { return };
        if engine::jobs::EXPORT_CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
            self.export_probe = None;
            self.exporting = false;
            self.export_status = "Abgebrochen".into();
            return;
        }
        match p.poll() {
            export_probe::Poll::Waiting => {}
            export_probe::Poll::Failed(e) => {
                let dir = p.dir.clone();
                self.export_probe = None;
                self.exporting = false;
                self.export_status.clear();
                self.notes.fault(activity::Fault { title: crate::tr("Export fehlgeschlagen").into(), cause: menu::i18n::tr_msg(&e).into_owned(), subject: sysdirs::display_path(&dir), reveal: None, retry: None });
                if !self.export_naming.beside {
                    self.export_dir = None;
                }
            }
            export_probe::Poll::Ready => {
                let Some(p) = self.export_probe.take() else { return };
                self.exporting = false;
                self.export_status.clear();
                self.export_after_probe(p.indices, p.dir);
            }
        }
    }

    fn export_after_probe(&mut self, indices: Vec<usize>, dir: PathBuf) {
        // RAW+JPEG pairs: the files chosen in the dialog (export_pairs.rs); entries added for that go again afterwards
        let keep = self.entries.len();
        let indices = self.export_pair_items(indices);
        self.export_after_probe_with(indices, dir);
        self.entries.truncate(keep);
    }

    fn export_after_probe_with(&mut self, indices: Vec<usize>, dir: PathBuf) {
        self.save_current();
        // an export target inside a library folder (beside the original or elsewhere): each written file joins the
        // library, stacked with its original (`library::export_link`, in the export job)
        if self.export_original {
            // the files unchanged: every reachable photo (also finished images and videos), with the stacked camera JPEG
            let written = self.export_written(&indices);
            let names = self.export_job_names(&written);
            let items: Vec<(PathBuf, i64, Option<i64>)> = written
                .into_iter()
                .map(|i| {
                    let e = &self.entries[i];
                    (e.path.clone(), e.image, self.export_pair_companion(e.image))
                })
                .collect();
            self.export_items = items.iter().map(|(p, ..)| p.clone()).collect();
            self.export_failures.clear();
            self.export_first_written = None;
            self.exporting = true;
            engine::jobs::EXPORT_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
            self.export_status = crate::tr("Export startet …").into();
            self.worker.send(Job::ExportOriginal { items, dir, sidecars: self.export_original_sidecars, names });
            return;
        }
        for &i in &indices {
            self.ensure_entry(i);
        }
        let written = self.export_written(&indices);
        let names = self.export_job_names(&written);
        let items = written
            .into_iter()
            .map(|i| {
                let mut st = self.entries[i].settings.clone();
                // The size limit only applies to finished images (JPEG/TIFF), DNG stays at full resolution
                st.output_size = (self.export_limit_size && self.export_format.is_finished_image()).then_some(self.export_size);
                // "2× hochrechnen" (finished images): doubling excludes the size limit
                st.output_upscale = self.export_upscale && self.export_format.is_finished_image();
                if st.output_upscale {
                    st.output_size = None;
                }
                st.output_filter = self.export_resize;
                st.output_sharpen = if self.export_format.is_finished_image() { self.export_sharpen } else { Default::default() };
                engine::output::without_tone_eq_mask(&mut st);
                (self.entries[i].path.clone(), st, self.entries[i].image, self.entries[i].meta.clone())
            })
            .collect::<Vec<_>>();
        self.export_items = items.iter().map(|(p, ..)| p.clone()).collect();
        self.export_failures.clear();
        self.export_first_written = None;
        self.exporting = true;
        engine::jobs::EXPORT_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
        self.export_status = crate::tr("Look-Profile werden geprüft …").into();
        self.profile_export = Some(film_profiles_ui::ExportCheck::new(&self.egui_ctx, Job::Export { items, format: self.export_format, engine: self.export_engine, dir, gain_map: self.export_gain_map, allow_missing_profiles: false, as_print: self.export_as_print, color_space: self.export_color_space, options: self.export_options.clone(), names }));
    }

    /// Identity of entry `i` in the develop history.
    fn history_key(&self, i: usize) -> history::Key {
        history::Key { path: self.entries[i].path.clone(), copy: self.entries[i].copy.clone() }
    }

    /// Record settings changes as steps of the develop history as soon as no mouse button is pressed.
    fn track_history(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.current else {
            self.history.poll();
            return;
        };
        let index = c.index;
        let current = Settings { view: View::Developed, ..self.entries[index].settings.clone() };
        // a drag or a wheel swing of the tone equalizer's photo mode becomes one step once it ends
        if ctx.input(|i| i.pointer.any_down()) || tone_eq_ui::gesture_running() || color_adjust::gesture_running() || wb_adjust::gesture_running() {
            return;
        }
        // a removal being filled becomes one step with its fill (undo then never computes it again)
        if !remove_ui::settled(&current) {
            return;
        }
        let key = self.history_key(index);
        match &self.committed {
            Some((i, s)) if *i == index && *s != current => {
                let before = s.clone();
                // auto sync (auto_sync.rs): the step goes to all selected photos as one command
                if self.auto_sync_step(index, &before, &current) {
                    self.turn_undo.other_action();
                    self.committed = Some((index, current));
                    return;
                }
                let own = history::take_reset_gesture();
                if let Some(t) = self.history.record_with(&key, index, &before, &current, own) {
                    self.status = t;
                }
                self.lib.rating_not_recent();
                self.turn_undo.other_action();
                self.committed = Some((index, current));
            }
            // changed by a command that sets `committed` itself (several photos, rotation): a step of its own
            Some((i, s)) if *i == index => self.history.follow(&key, index, s),
            _ => self.committed = Some((index, current)),
        }
    }

    /// ⌘Z / ⇧⌘Z on the open photo: move the cursor of its develop history one step.
    fn undo(&mut self, redo: bool) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let key = self.history_key(index);
        let now = Settings { view: View::Developed, ..self.entries[index].settings.clone() };
        // a change not recorded yet (e.g. ⌘Z while typing in a field) becomes a step first
        if let Some((i, s)) = &self.committed {
            if *i == index && *s != now && remove_ui::settled(&now) {
                let before = s.clone();
                self.history.record(&key, index, &before, &now);
                self.committed = Some((index, now.clone()));
            }
        }
        let from = self.history.cursor_of(&key);
        if let Some(target) = self.history.undo(&key, index, &now, redo) {
            let view = self.entries[index].settings.view;
            self.entries[index].settings = Settings { view, ..target.clone() };
            self.committed = Some((index, target));
            // merged photo: strength and output of its recipe follow the step
            hdr_auto::history_moved(from);
        }
    }

    /// Apply copied groups to the current photo or all selected ones.
    fn paste_settings(&mut self) {
        let Some(src) = self.clipboard.clone() else { return };
        let groups = self.copy_groups;
        // every selected photo (grid: the selection, Develop: filmstrip selection + open photo); one ⌘Z for all
        let (targets, unreachable) = self.without_unreachable(self.selection());
        let pasted = src.clone();
        let cmd = history::Command::new(history::Hint::paste(history::clipboard_source().as_deref()));
        let n = self.settings_command(&targets, cmd, move |s| paste::merge(s, &pasted, &groups));
        if let Some(w) = rawdev::film_profiles::missing(&src) {
            self.status = crate::trf!("Eingefügt – {w}", w = w);
        } else if n > 1 {
            self.status = crate::trf!("In {n} Fotos eingefügt (⌘Z nimmt es zurück)", n = n);
        }
        if unreachable > 0 {
            self.status = crate::trf!("Eingefügt; {a} übersprungen: Original nicht erreichbar", a = unreachable);
        }
    }

    /// Split off the photos whose original is on an unreachable location (they keep their settings).
    /// Returns: (the others, number of unreachable ones).
    fn without_unreachable(&self, indices: Vec<usize>) -> (Vec<usize>, usize) {
        let (off, on): (Vec<usize>, Vec<usize>) = indices.into_iter().partition(|&i| self.entries.get(i).is_some_and(|e| e.state == 2));
        (on, off.len())
    }

    /// Copy: with ⌥ everything immediately, otherwise the selection dialog.
    fn copy_settings(&mut self, all: bool) {
        if self.current.is_none() {
            return;
        }
        if all {
            self.copy_groups = paste::Groups::all();
            self.clipboard = self.settings().cloned();
            history::copied_from(self.current.as_ref().map(|c| self.entries[c.index].name.clone()));
            if let Some(w) = self.clipboard.as_ref().and_then(rawdev::film_profiles::missing) { self.status = crate::trf!("Kopiert – {w}", w = w); }
        } else {
            self.copy_dialog = true;
        }
    }

    /// Hover preview (preset, film, look) to show in place of the current image: while a hover is going on, the last
    /// finished preview stays until the next one is rendered (no flash of the current state in between).
    fn hover_shown(&self) -> Option<&(Settings, TextureHandle)> {
        self.hover_tex.as_ref().filter(|_| self.hover_preset.is_some())
    }

    fn toggle_camera_jpeg(&mut self) {
        self.show_camera_jpeg = !self.show_camera_jpeg;
        if let Some(c) = &self.current {
            if self.show_camera_jpeg && c.camera_jpeg.is_none() {
                // the camera JPEG of a RAW+JPEG pair takes its RAW as the reference (library_pair_view.rs)
                let pair_raw = self.lib.pair_reference(self.entries[c.index].image);
                self.worker.send(Job::CameraJpeg { index: c.index, path: self.entries[c.index].path.clone(), pair_raw });
            }
        }
    }

    /// Fullscreen preview (F): only the image, on black, without panels.
    fn toggle_preview_full(&mut self, ctx: &egui::Context) {
        match self.preview_full.take() {
            Some((top, film, left, right, fullscreen)) => {
                (self.show_top, self.show_filmstrip, self.show_right) = (top, film, right);
                self.set_left_open(left);
                if !fullscreen {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                }
            }
            None => {
                self.preview_full = Some((self.show_top, self.show_filmstrip, self.left_open(), self.show_right, self.screen_mode > 0));
                (self.show_top, self.show_filmstrip, self.show_right) = (false, false, false);
                self.set_left_open(false);
                self.grid = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            }
        }
    }

    /// "Auto" (tone, ⌘U): determine the tone sliders from the preview – the same
    /// preview that is displayed. Undo works through the normal history.
    fn auto_tone_current(&mut self) {
        self.run_auto_task(engine::auto::AutoTask::Tone);
    }

    /// Execute a command from the Mac menu.
    fn run_cmd(&mut self, cmd: menu::Cmd, ctx: &egui::Context) {
        use menu::Cmd::*;
        // In the grid the photo list follows only on demand (see `update`)
        if self.in_grid() {
            self.sync_source(false);
        }
        if engine::env::var_os("GRAINEO_NATIVE_KEYS").is_some() {
            log(&format!("menu command: {cmd:?}"));
        }
        // the browser: desktop functions are refused with their reason (browser.rs; the menu shows them greyed)
        if let Some(why) = browser::refusal(cmd) {
            self.status = why;
            return;
        }
        let has = self.current.is_some();
        // the module Print only chooses what to print: deleting or removing from a collection does not belong there
        if self.print_room.open && matches!(cmd, TrashSelected | DeleteRejected | RemoveFromCollection) {
            return;
        }
        // the slideshow: ⌘↩ ends it, rating and undo act on its photo, anything else ends it first
        if self.slideshow.open {
            match cmd {
                Slideshow => {
                    self.close_slideshow(ctx);
                    return;
                }
                Pick | Reject | Unflag => {
                    let now = ctx.input(|i| i.time);
                    self.slideshow_rate(rating::Change::Flag(match cmd { Pick => 1, Reject => -1, _ => 0 }), now);
                    return;
                }
                Undo | Redo | Quit | Shortcuts => {}
                _ => self.close_slideshow(ctx),
            }
        }
        match cmd {
            Settings => {
                prefs::open();
                ctx.request_repaint();
            }
            CheckUpdates => update_ui::check_from_menu(ctx),
            UiLarger => prefs::step_scale(ctx, 1),
            UiSmaller => prefs::step_scale(ctx, -1),
            UiReset => prefs::step_scale(ctx, 0),
            ClearBrowserData => browser::ask_clear(),
            Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            OpenFolder => {
                file_dialog::folder(ctx, "ordner-oeffnen", |d| d);
            }
            OpenRecent(i) => self.open_recent(i as usize),
            ClearRecent => recent_folders::clear(),
            Import => self.lib.open_import(ctx),
            Lightroom => library_ui::request_lightroom(),
            Export => self.open_export(),
            VirtualCopy => self.create_virtual_copy(None),
            MergeHdr => self.open_hdr(),
            RereadMetadata => {
                let mut a = Vec::new();
                self.lib.reread_metadata(ctx, &mut a);
                self.library_actions(a);
            }
            // ⇧S and the menu entry: as the button "all series" wherever the filmstrip or the grid shows the list
            // (no switch to the grid); where it does nothing the status line says why
            StackToggleAll => {
                let a = self.lib.stack_menu_command(library_ui::StackMenu::ToggleAll);
                self.library_actions(a);
            }
            StackAcceptAll => {
                let a = self.lib.stack_menu_command(library_ui::StackMenu::AcceptAll);
                self.library_actions(a);
            }
            StackReview | StackGroup | StackDissolve => {
                // series and stacks live in the grid: from a single view the grid comes first
                if !self.in_grid() {
                    self.to_grid();
                }
                let c = match cmd {
                    StackReview => library_ui::StackMenu::Review,
                    StackGroup => library_ui::StackMenu::Group,
                    StackDissolve => library_ui::StackMenu::Dissolve,
                    _ => library_ui::StackMenu::ToggleAll,
                };
                let a = self.lib.stack_menu_command(c);
                self.library_actions(a);
            }
            DeleteRejected => self.confirm_delete = true,
            TrashSelected if !self.confirm_delete => self.request_delete(),
            TrashSelected => {}
            RemoveFromCollection => {
                if self.lib.removable_collection().is_some() {
                    let ids = self.delete_targets();
                    let a = self.lib.remove_from_collection_external(ids);
                    self.library_actions(a);
                } else {
                    self.status = crate::tr("Nur in einer Sammlung möglich").to_string();
                }
            }
            // ⌘Z / ⇧⌘Z: the most recent action of all kinds (undo_order.rs); the people view keeps its own
            Undo if self.in_grid() && people_ui::is_open() => people_ui::request(people_ui::Request::Undo),
            // while marking a spot to remove: ⌘Z takes back the last brush stroke
            Undo if remove_ui::undo_stroke(ctx) => {}
            Undo => self.undo_latest(),
            Redo if self.in_grid() && people_ui::is_open() => people_ui::request(people_ui::Request::Redo),
            Redo => self.redo_latest(),
            CopyPhoto => self.copy_photo_command(ctx),
            CopySettings => self.copy_settings(false),
            PasteSettings => self.paste_settings(),
            CopyMetadata => self.copy_metadata_command(),
            PasteMetadata => self.paste_metadata_command(),
            TransferSettings => self.transfer_command(),
            AutoTone => self.auto_tone_current(),
            ResetSettings => self.reset_command(),
            ApplyToAll => self.apply_to_all(),
            Crop if has => self.toggle_crop(true),
            RotateLeft => self.rotate_command(false),
            RotateRight => self.rotate_command(true),
            Pick | Reject | Unflag => {
                let f = match cmd {
                    Pick => 1,
                    Reject => -1,
                    _ => 0,
                };
                self.rate(rating::Change::Flag(f), false);
            }
            JumpToSelection => {
                if self.in_grid() {
                    self.lib.request_jump();
                }
            }
            Grid => self.to_grid(),
            Loupe | Develop => self.to_single_image(),
            Sensor => {
                self.to_single_image();
                self.tab = Tab::Sensor;
            }
            TabInfo => {
                self.tool_tab = workspace::ToolTab::Info;
                self.show_right = true;
            }
            TabEdit if self.in_people() => self.choose_tool(workspace::ToolTab::Edit),
            TabEdit => {
                self.tool_tab = workspace::ToolTab::Edit;
                self.show_right = true;
            }
            ShowInFinder => self.show_in_finder(),
            ShowInLibrary => self.show_in_folder(),
            SelectAll => {
                // in a text field: select the text; otherwise all photos of the view
                if ctx.egui_wants_keyboard_input() {
                    ctx.input_mut(|i| {
                        i.events.push(egui::Event::Key { key: egui::Key::A, physical_key: Some(egui::Key::A), pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
                    });
                } else if self.print_room.open {
                    // the module Print: all photos of its filmstrip
                    if !ctx.memory(|m| m.top_modal_layer().is_some()) {
                        self.print_select_all();
                    }
                } else if self.in_grid() && people_ui::is_open() {
                    people_ui::request(people_ui::Request::SelectAll);
                } else {
                    self.lib.select_all();
                }
            }
            SelectNone if self.in_grid() && people_ui::is_open() => people_ui::request(people_ui::Request::SelectNone),
            SelectNone if self.print_room.open => self.print_select_none(),
            SelectNone => {
                self.lib.clear_selection();
                self.entries.iter_mut().for_each(|e| e.selected = false);
                // the single views always keep their active photo
                if !self.in_grid() {
                    self.lib.keep_active();
                }
            }
            NewCollection => self.lib.ask_new_collection(library::manage::COLLECTION, None),
            NewSmartCollection => self.lib.ask_new_collection(library::manage::SMART, None),
            NewCollectionSet => self.lib.ask_new_collection(library::manage::SET, None),
            ManageImports => self.lib.ask_imports_external(),
            Activities => activity::toggle_list(),
            BackgroundPause => bg_pause::toggle(),
            ArrangeKeywords => {
                self.tab = Tab::Library;
                self.lib.open_arrange(None);
            }
            // in the module Print ⌘P is its main button
            Print if self.print_room.open => self.print_room_main_key(ctx),
            Print => self.open_print_room(None, None),
            ContactPrint => self.open_contact_print(),
            LensRoom => lens_assign::request(lens_assign::Request::Room),
            CameraLooks => camera_looks_ui::open(self.lib.learn_candidates(), self.current_learn_key()),
            Compare => {
                self.compare = !self.compare;
                self.end_look_compare();
            }
            Before => {
                self.show_before = !self.show_before;
                self.end_look_compare();
                self.show_camera_jpeg = false;
            }
            CameraJpeg => self.toggle_camera_jpeg(),
            Clipping => self.show_clipping = !self.show_clipping,
            Info => self.info_next(),
            Panels => self.toggle_panels(false),
            Lights => self.cycle_lights(),
            FullPreview => self.toggle_preview_full(ctx),
            Slideshow => self.open_slideshow(ctx),
            Loupe100 => {
                self.loupe = !self.loupe;
                self.loupe_hint_at = f64::NEG_INFINITY;
            }
            Shortcuts => self.show_shortcuts = !self.show_shortcuts,
            // Help → Show Logs: the logs folder in the Finder (trace log, crash log)
            ShowLogs => crash_log::show_folder(),
            // Help → Report a Problem: anonymised report, pre-filled issue in the browser
            ReportBug => bug_report::open(false),
            // Help → Create Performance Report: measures this computer, writes a local text file
            PerfReport => perf_report::open(),
            // Help → Support graineo …: only opens the browser, the app sends nothing
            Support => support::open(),
            About => self.brand.show_about(),
            // colour proof: display only – the layer draws again with another uniform, nothing is computed
            ProofToggle => {
                proof::toggle();
                ctx.request_repaint();
            }
            GamutWarning => {
                proof::toggle_warning();
                ctx.request_repaint();
            }
            Navigator => {
                navigator::toggle();
                ctx.request_repaint();
            }
            AutoAdvance => {
                auto_advance::toggle();
                ctx.request_repaint();
            }
            ProofFull | ProofSrgb | ProofP3 | ProofAdobe | ProofProPhoto => {
                if let Some(p) = cmd.proof() {
                    proof::set(p);
                }
                ctx.request_repaint();
            }
            _ => {}
        }
    }

    /// Apply the current image's settings to all photos in the folder (one ⌘Z; many photos in the background).
    fn apply_to_all(&mut self) {
        let Some(cur) = self.current.as_ref().map(|c| c.index) else { return };
        let s = develop::Settings { view: View::Developed, ..self.entries[cur].settings.clone() };
        let targets: Vec<usize> = (0..self.entries.len()).filter(|&i| i != cur && engine::image_kind::of(&self.entries[i].path).editable() && developable_state(self.entries[i].state)).collect();
        let cmd = history::Command::new(history::Hint::sync(&self.entries[cur].name, None));
        self.settings_command(&targets, cmd, move |_| s.clone());
    }

    /// Another photo mode (C, T, their buttons) was switched on: the white balance mode ends (photo_modes.rs).
    fn end_wb_if_asked(&mut self) {
        if photo_modes::take_end_wb() && self.wb_picker {
            self.wb_picker = false;
            log("white balance photo mode off (other photo mode on)");
        }
    }

    /// Does a photo mode (T, C, W) take the wheel now (a notched mouse wheel, not two fingers on a trackpad)?
    fn photo_mode_takes_wheel(&self) -> bool {
        (tone_eq_ui::adjust_on() || color_adjust::on() || self.wb_picker) && !self.scroll_trackpad
    }

    /// End the innermost view layer that Esc can take away (loupe, measuring field, before/after comparison,
    /// "before", camera JPEG). Returns its name, or None if none is on.
    fn end_view_layer(&mut self) -> Option<&'static str> {
        use escape_guard::ViewLayer;
        let flags = escape_guard::ViewFlags { loupe: self.loupe, measure: self.measure, compare: self.compare, before: self.show_before, camera_jpeg: self.show_camera_jpeg };
        let layer = ViewLayer::top(flags)?;
        match layer {
            ViewLayer::Loupe => self.loupe = false,
            ViewLayer::Measure => self.measure = false,
            ViewLayer::Compare => self.compare = false,
            ViewLayer::Before => self.show_before = false,
            ViewLayer::CameraJpeg => self.show_camera_jpeg = false,
        }
        Some(layer.name())
    }

    /// Keyboard shortcuts as in common photo apps (only when no input field has focus).
    fn shortcuts(&mut self, ctx: &egui::Context) {
        self.end_wb_if_asked();
        let typing = ctx.memory(|m| m.focused().is_some()) && ctx.egui_wants_keyboard_input();
        if typing {
            return;
        }
        // Esc that a text field, popup, "?" card or the filmstrip filter took (escape_guard.rs) ends nothing else
        if escape_guard::widget_took(ctx) {
            return;
        }
        self.darkroom_loupe_shortcuts(ctx);
        let (cmd, shift, alt) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift, i.modifiers.alt));
        let pressed = |k: egui::Key| ctx.input(|i| i.key_pressed(k));
        // Esc that ended the selection of a tone equalizer point (or arrives while the graph has the focus) does nothing else
        // Esc while a section or a favourite is dragged only cancels that drag (sections::interact, favorites.rs)
        if pressed(egui::Key::Escape) && (tone_eq_ui::took_escape() || tone_eq_ui::keyboard_focus(ctx) || crate::sections::interact::consumes_escape()) {
            return;
        }
        // the detail graph (detail_graph.rs): Esc ends the selection of its point first
        if pressed(egui::Key::Escape) && crate::detail_graph::keyboard_focus(ctx) {
            return;
        }
        // the colour band (color_band.rs): Esc ends its selection or its pipette first
        if pressed(egui::Key::Escape) && (color_band::took_escape() || color_band::keyboard_focus(ctx) || color_band::end_pick()) {
            return;
        }
        // the tone equalizer's photo mode: Esc ends it first; T switches it in Develop, whatever tool is open
        if pressed(egui::Key::Escape) && (tone_eq_ui::end_adjust() | color_adjust::end()) {
            return;
        }
        // auto sync on/off (auto_sync.rs)
        if shortcuts::pressed(ctx, auto_sync::SHORTCUT) && self.tab == Tab::Develop {
            auto_sync::toggle();
            ctx.request_repaint();
        }
        // colours on the photo (color_adjust.rs): C steps hue → saturation → luminance → off
        if shortcuts::pressed(ctx, color_adjust::SHORTCUT) && self.tab == Tab::Develop && !self.darkroom.active && !self.lib.compare_open() {
            if let Some(index) = self.current.as_ref().map(|c| c.index) {
                // one photo mode at a time: C while W or T is on switches straight over (photo_modes.rs)
                color_adjust::cycle(ctx, index);
                self.end_wb_if_asked();
            }
        }
        if shortcuts::pressed(ctx, tone_eq_ui::ADJUST_SHORTCUT) && self.tab == Tab::Develop && !self.darkroom.active && !self.lib.compare_open() {
            if let Some(index) = self.current.as_ref().map(|c| c.index) {
                // one photo mode at a time: T while W or C is on switches straight over (photo_modes.rs)
                tone_eq_ui::toggle_adjust(ctx, index);
                self.end_wb_if_asked();
            }
        }
        // "Stelle entfernen" while marking: ↩ starts, [ / ] brush size (remove_ui.rs)
        if remove_ui::keys(ctx) {
            return;
        }
        // Esc back to the grid – only if no tool needs Esc for itself (state before anything else)
        if pressed(egui::Key::Escape) && (masks_ui::finish(ctx) | remove_ui::finish(ctx)) {
            self.navigation.click.cancel();
            return;
        }
        // Esc first closes the list of the comparison's left side, then ends the look comparison (without a change)
        if pressed(egui::Key::Escape) && self.before.menu_open {
            self.before.menu_open = false;
            return;
        }
        if pressed(egui::Key::Escape) && self.look_compare.on {
            log("look comparison: ended with Esc");
            self.end_look_compare();
            return;
        }
        let tool_takes_esc = masks_ui::painting(ctx) || retouch_ui::has_selection(ctx) || self.crop_mode.is_some() || self.wb_picker || self.profile_browser || crate::sections::interact::consumes_escape();
        // Esc ends one view layer at a time, innermost first; its own key (O, M, Y, ⇧V, ⇧R) still toggles it
        if !tool_takes_esc && pressed(egui::Key::Escape) {
            if let Some(layer) = self.end_view_layer() {
                escape_guard::trace(layer);
                return;
            }
        }
        let esc_free = !tool_takes_esc && self.preview_full.is_none();
        // Esc only ever leaves the outermost temporary layer: first the app fullscreen (F), only
        // then (next Esc) the single view. Hidden panels (Tab/⇧Tab) stay as they are.
        if esc_free && pressed(egui::Key::Escape) {
            if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                self.screen_mode = 0;
                escape_guard::trace("app fullscreen");
            } else {
                self.to_grid();
                escape_guard::trace("single view → grid");
            }
            return;
        }
        // ←/→ and rating keys: in event order in `shortcuts_ordered` (wertung.rs);
        // here only if that did not take them (e.g. crop)
        let arrows_free = !tone_eq_ui::keyboard_focus(ctx) && !color_band::keyboard_focus(ctx) && !crate::detail_graph::keyboard_focus(ctx);
        if arrows_free && !cmd && pressed(egui::Key::ArrowRight) {
            self.step(true, alt);
        } else if arrows_free && !cmd && pressed(egui::Key::ArrowLeft) {
            self.step(false, alt);
        }
        if self.grid && !cmd && (pressed(egui::Key::ArrowDown) || pressed(egui::Key::ArrowUp)) {
            let down = pressed(egui::Key::ArrowDown);
            let vis = self.visible();
            if let Some(pos) = self.current.as_ref().and_then(|c| vis.iter().position(|&v| v == c.index)) {
                let target = if down { (pos + self.grid_cols).min(vis.len() - 1) } else { pos.saturating_sub(self.grid_cols) };
                if target != pos {
                    self.select(vis[target], false);
                }
            }
        }
        // Common shortcuts: G = grid, E/↩ = loupe, D = Develop
        // Workspace: G = grid (Esc below), E/I = tabs (tasten_arbeitsbereich), D = Edit
        if !cmd && !shift && pressed(egui::Key::G) {
            self.to_grid();
        }
        if !cmd && pressed(egui::Key::D) {
            self.tool_tab = workspace::ToolTab::Edit;
            self.show_right = true;
        }
        if cmd && pressed(egui::Key::Z) {
            if shift {
                self.redo_latest();
            } else if !remove_ui::undo_stroke(ctx) {
                self.undo_latest();
            }
        }
        if cmd && shift && pressed(egui::Key::C) {
            self.copy_settings(alt);
        }
        // ⇧⌘V / ⌥⇧⌘V / ⌥⇧⌘R / ⇧⌘R are menu shortcuts (paste, transfer, reset, rotate): handled as menu commands only
        if shortcuts::pressed(ctx, "overview") {
            self.show_shortcuts = !self.show_shortcuts;
        }
        if shortcuts::pressed(ctx, "export") { self.open_export(); }
        if shortcuts::pressed(ctx, "merge_hdr") { self.open_hdr(); }
        if self.current.is_some() && self.tab == Tab::Develop {
            if shortcuts::pressed(ctx, "snapshot") { self.take_snapshot(); }
            if shortcuts::pressed(ctx, "swap_sides") && self.compare_kind().is_some() { self.swap_sides(); }
        }
        if cmd && pressed(egui::Key::Backspace) {
            self.confirm_delete = true;
        }
        if cmd {
            return;
        }
        if shift && pressed(egui::Key::R) {
            self.toggle_camera_jpeg();
        }
        // Crop: R opens/applies, ↩ applies, Esc discards, X swaps the orientation
        if !shift && pressed(egui::Key::R) && self.current.is_some() {
            self.toggle_crop(true);
        }
        // A: straighten (draw a line along the horizon), also from within the image
        if !shift && pressed(egui::Key::A) && self.current.is_some() {
            self.open_geo_tool(align::GeoTool::Align);
        }
        // the filmstrip's stacks (library_series.rs): S opens / closes the active photo's stack, ↩ opens a collapsed
        // one (the keyboard's double click); ↩ does nothing else here outside the crop
        if self.crop_mode.is_none() && !self.lib.compare_open() {
            if shortcuts::pressed(ctx, "stack_toggle_single") {
                let a = self.lib.toggle_active_stack();
                self.library_actions(a);
                self.strip_follow_lib = Some(false);
            }
            if shortcuts::pressed(ctx, "stack_open_enter") && self.lib.enter_expand() {
                self.strip_follow_lib = Some(false);
            }
        }
        if self.crop_mode.is_some() {
            if pressed(egui::Key::Enter) {
                self.toggle_crop(true);
            } else if pressed(egui::Key::Escape) {
                if self.straighten_from.is_some() {
                    // first discard a started line, only then the crop mode
                    self.straighten_from = None;
                } else {
                    self.toggle_crop(false);
                }
            }
            if pressed(egui::Key::X) {
                if let Some(r) = self.crop_aspect {
                    self.set_crop_aspect(Some(1.0 / r));
                }
            }
        }
        if pressed(egui::Key::O) && self.current.is_some() {
            self.loupe = !self.loupe;
            self.loupe_hint_at = f64::NEG_INFINITY;
            self.grid = false;
        }
        if pressed(egui::Key::M) && self.current.is_some() {
            self.measure = !self.measure;
            self.tab = Tab::Sensor;
        }
        if pressed(egui::Key::W) && self.current.is_some() {
            // as C: temperature → tint → off (wb_adjust.rs)
            self.wb_picker = wb_adjust::cycle(self.wb_picker);
            if self.wb_picker {
                photo_modes::activated(photo_modes::Mode::WhiteBalance);
            }
            self.tab = Tab::Develop;
        }
        // size of the picker's sample (only while it is on)
        if self.wb_picker {
            if shortcuts::pressed(ctx, "eyedropper_smaller") {
                self.wb_pick.resize(false);
            }
            if shortcuts::pressed(ctx, "eyedropper_larger") || shortcuts::pressed(ctx, "eyedropper_larger_us") {
                self.wb_pick.resize(true);
            }
        }
        if !cmd && pressed(egui::Key::H) && self.current.is_some() {
            retouch_ui::toggle_overlays(ctx);
        }
        if shortcuts::pressed(ctx, shortcuts::RETOUCH) && self.current.is_some() {
            self.choose_tool(workspace::ToolTab::Retouch);
        }
        if shortcuts::pressed(ctx, "before") {
            self.show_before = !self.show_before;
            self.end_look_compare();
            self.show_camera_jpeg = false;
        }
        // V alone; ⇧V is before ↔ after
        if !shift && pressed(egui::Key::V) {
            if let Some(i) = self.current.as_ref().map(|c| c.index) {
                let s = &mut self.entries[i].settings;
                s.monochrome = !s.monochrome;
            }
        }
        if shortcuts::pressed(ctx, hdr_output_ui::SHORTCUT) {
            if self.toolbar_has_hdr() {
                self.toggle_hdr_view();
            }
        } else if pressed(egui::Key::J) {
            self.show_clipping = !self.show_clipping;
        }
        if shortcuts::pressed(ctx, "focus_frame") {
            self.toggle_focus();
        }
        if shortcuts::pressed(ctx, assessment::SHORTCUT) {
            assessment::set_on(!assessment::on());
        }
        // tone curve auto (curve_auto.rs), same as the buttons in the curve section: one press = one ⌘Z
        let auto_rgb = shortcuts::pressed(ctx, "curve_auto_rgb");
        if auto_rgb || shortcuts::pressed(ctx, "curve_auto_brightness") {
            self.tone_curve_auto(auto_rgb);
        }
        // ⇧⌘U: white balance automatic, as the "WB" button of the auto row under the histogram (hist_block.rs)
        if shortcuts::pressed(ctx, "wb_auto") {
            self.run_auto(engine::auto::Auto::WhiteBalance, ctx.input(|i| i.time));
        }

        // L (lights) is handled in every view: workspace.rs `workspace_shortcuts`
        // F (in `workspace_shortcuts`): the whole app fullscreen. Panels independently with Tab/⇧Tab;
        // Esc first leaves fullscreen, then the single view. (The former ⇧F screen modes are gone.)
        if self.preview_full.is_some() && pressed(egui::Key::Escape) {
            self.toggle_preview_full(ctx);
        }
        // Video in single view: space starts/pauses
        if pressed(egui::Key::Space) && self.not_developable.and_then(|i| self.entries.get(i)).is_some_and(|e| e.format == "VIDEO") {
            self.video.toggle_on();
        } else if (pressed(egui::Key::Z) || pressed(egui::Key::Space)) && !self.zoom_to_focus() {
            self.toggle_zoom();
        }
        // without ⌘: ⌘Y/⇧⌘Y belong to the colour proof
        if !cmd && pressed(egui::Key::Y) {
            self.compare = !self.compare;
            self.end_look_compare();
        }
        // Rating and flagging; with ⇧ then move to the next image
        // (not in crop mode – there X belongs to the orientation)
        if self.crop_mode.is_some() {
            return;
        }
        // ⇧T: toolbar (T alone is the tone equalizer's photo mode)
        if shortcuts::pressed(ctx, "toolbar") && !self.lib.compare_open() {
            self.show_toolbar = !self.show_toolbar;
        }
        // Rating and flagging: `shortcuts_ordered` (immediate, active image, event order)
        let _ = shift;
    }

    /// Images that pass the filter (order as in the folder).
    /// Images of the filmstrip: the library's whole list (filtering happens there).
    fn visible(&self) -> Vec<usize> {
        (0..self.entries.len()).collect()
    }

    /// Next/previous visible image.
    fn step(&mut self, forward: bool, keep_view: bool) {
        let vis = self.visible();
        // also from a non-developable or unreachable image to its neighbour
        let Some(cur) = self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable) else {
            if let Some(&first) = vis.first() {
                self.select(first, false);
            }
            return;
        };
        // After extending a selection, an ordinary arrow starts at its moving end.
        let extended_head = self.strip_ext.take().and_then(|(anchor, head)| {
            if anchor != cur { return None; }
            let (a, h) = (vis.iter().position(|&v| v == anchor)?, vis.iter().position(|&v| v == head)?);
            let expected: std::collections::HashSet<usize> = crate::library_select::span(a, h).map(|p| vis[p]).collect();
            let selected: std::collections::HashSet<usize> = vis.iter().copied().filter(|&i| self.entries[i].selected || i == cur).collect();
            (expected == selected).then_some(head)
        });
        let from = extended_head.unwrap_or(cur);
        let next = if forward { vis.iter().find(|&&i| i > from) } else { vis.iter().rev().find(|&&i| i < from) };
        self.nav_dir = if forward { 1 } else { -1 };
        if let Some(&n) = next {
            if extended_head.is_some() {
                self.entries.iter_mut().for_each(|e| e.selected = false);
                self.lib.set_selection(self.entries[n].image, &[self.entries[n].image]);
                self.strip_follow = Some(n);
            }
            self.select(n, keep_view);
        } else if let Some(head) = extended_head {
            self.entries.iter_mut().for_each(|e| e.selected = false);
            self.lib.set_selection(self.entries[head].image, &[self.entries[head].image]);
            self.strip_follow = Some(head);
            self.select(head, keep_view);
        }
    }

    /// Go to this photo of the filmstrip as a forward step would (auto advance after a rating).
    pub(crate) fn step_to(&mut self, n: usize) {
        if n >= self.entries.len() {
            return;
        }
        self.strip_ext = None;
        self.nav_dir = 1;
        self.select(n, false);
    }

    /// Develop: after a stack command the library may have another active photo (the cover of a closed stack, the
    /// member a ⌥ step went to): open it once the new list is in the strip.
    fn follow_lib_active(&mut self) {
        let Some(keep_view) = self.strip_follow_lib else { return };
        if self.lib.list_pending() {
            return;
        }
        self.strip_follow_lib = None;
        if self.in_grid() {
            return;
        }
        let Some(a) = self.lib.active_image() else { return };
        let now = self.loading.or(self.current.as_ref().map(|c| c.index)).and_then(|i| self.entries.get(i)).map(|e| e.image);
        if now == Some(a) {
            return;
        }
        if let Some(k) = self.entries.iter().position(|e| e.image == a) {
            self.entries.iter_mut().for_each(|e| e.selected = false);
            self.select(k, keep_view);
        }
    }

    /// Remember the last used module (Library or Develop) – for the next start.
    fn remember_module(&mut self) {
        let latest = if self.tab == Tab::Library { "library" } else { "develop" };
        thread_local!(static RECENT: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") });
        if RECENT.with(|z| z.get()) != latest {
            RECENT.with(|z| z.set(latest));
            if let Some(f) = app_file("module.txt") {
                let _ = sysdirs::vfs::write(f, latest);
            }
        }
    }

    /// Indices of the really selected photos (filmstrip and library grid), without the forcibly counted active one.
    pub(crate) fn chosen_entries(&self) -> Vec<usize> {
        let raster: std::collections::HashSet<i64> = self.lib.selection().into_iter().collect();
        (0..self.entries.len()).filter(|&i| self.entries[i].selected || raster.contains(&self.entries[i].image)).collect()
    }

    /// Indices of the selection (at least the current image).
    fn selection(&self) -> Vec<usize> {
        if self.in_grid() {
            let target = self.lib.target_images();
            return self.entries.iter().enumerate().filter_map(|(i, e)| target.contains(&e.image).then_some(i)).collect();
        }
        let mut v = self.chosen_entries();
        if let Some(c) = self.loading.or(self.not_developable).or(self.current.as_ref().map(|c| c.index)) {
            if !v.contains(&c) {
                v.push(c);
                v.sort();
            }
        }
        v
    }

    /// Camera focus area on/off.
    fn toggle_focus(&mut self) {
        self.show_focus = !self.show_focus;
        focus_frame::reset_status();
    }

    /// Z with the focus area shown: the remembered zoom level centred on the area the camera reports (false: no area, or zoomed in).
    fn zoom_to_focus(&mut self) -> bool {
        if !self.show_focus || self.zoom > 1.01 {
            return false;
        }
        let Some(path) = self.current.as_ref().and_then(|c| self.entries.get(c.index)).map(|e| e.path.clone()) else { return false };
        let Some(u) = focus_frame::target(&path, self.now()) else { return false };
        self.navigation.zoom.cancel();
        self.zoom = self.click_zoom_target();
        self.pan = egui::vec2((0.5 - u[0]) * self.fit_size.x, (0.5 - u[1]) * self.fit_size.y) * self.zoom;
        self.view_moved(detail_plan::ZoomWay::Key, self.now());
        true
    }

    /// The view was zoomed or moved by `way` at `now` (the detail planner asks for the crop at once when the way's end
    /// is known, `detail_plan::view_rest`).
    fn view_moved(&mut self, way: detail_plan::ZoomWay, now: f64) {
        self.view_changed_at = now;
        self.view_way = Some((way, now));
    }

    /// Zoom factor a click / Z on the fitted photo goes to: the remembered level (`zoom::ClickLevel`).
    pub(crate) fn click_zoom_target(&self) -> f32 {
        self.click_zoom.target(self.one_to_one, zoom::maximum_factor(self.tab == Tab::Sensor, self.darkroom.active))
    }

    /// Fit ↔ the remembered level (Z, space, the percentage in the toolbar).
    fn toggle_zoom(&mut self) {
        self.navigation.zoom.cancel();
        if self.zoom > 1.01 {
            self.zoom = 1.0;
        } else {
            self.zoom = self.click_zoom_target();
        }
        self.pan = egui::Vec2::ZERO;
        self.view_moved(detail_plan::ZoomWay::Key, self.now());
    }

    /// One step of the stress test (see `stress.rs`).
    fn stress_step(&mut self, ctx: &egui::Context) {
        let Some(st) = self.stress.as_mut() else { return };
        ctx.request_repaint();
        let now = ctx.input(|i| i.time);
        let cur = self.current.as_ref().map(|c| c.index);
        // zoom guard: is the whole image at full resolution in place for the current settings?
        let full_ready = self.current.as_ref().is_some_and(|c| {
            self.entries.get(c.index).is_some_and(|e| {
                c.detail.as_ref().is_some_and(|(_, r, ds)| *ds == e.settings && r[2] >= c.loaded.full_size[0] && r[3] >= c.loaded.full_size[1])
            })
        });
        let busy = matches!(self.refine, Refine::Working { .. }) || self.loading.is_some() || self.detail_pending || self.rendering || self.preparing || self.spp_pending.is_some();
        st.set_full_ready(full_ready && !busy);
        match st.step(now, cur, self.entries.len()) {
            stress::Action::Wait => {}
            stress::Action::ApplyMask => {
                if let Some(i) = cur {
                    self.entries[i].settings.local = masks::Document::from_json(
                        r#"{"version":2,"layers":[{"mask":{"type":"radial","center":[0.5,0.5],"radii":[0.45,0.45],"angle":0.0,"feather":0.5},"adjustments":{"exposure":0.5}}]}"#,
                    )
                    .ok();
                    log("stress: mask applied (radial, exposure +0.5)");
                }
            }
            stress::Action::Select(i) => {
                log(&format!("stress: select {i}"));
                self.select(i, false);
            }
            stress::Action::Zoom(z, [dx, dy]) => {
                self.zoom = z;
                self.pan = egui::vec2(dx, dy) * self.fit_size * z;
                self.view_changed_at = self.now();
            }
            stress::Action::Pan([dx, dy]) => {
                self.pan = egui::vec2(dx, dy) * self.fit_size * self.zoom;
                self.view_changed_at = self.now();
            }
            stress::Action::Fit => {
                self.zoom = 1.0;
                self.pan = egui::Vec2::ZERO;
                self.view_changed_at = self.now();
            }
            stress::Action::Edit(kind) => {
                if let Some(i) = cur {
                    let s = &mut self.entries[i].settings;
                    match kind {
                        stress::EditKind::Exposure(v) => s.exposure = v as f64,
                        stress::EditKind::NoiseStep(d) => s.nr_luma = (s.nr_luma + 0.25 * d as f64).clamp(develop::NR_OFF, 1.0),
                    }
                }
            }
            stress::Action::Hover(k) => {
                // like the pointer over the film list: hover preview of film k (settings differ per step)
                let films = develop::film::films();
                if let (Some(c), Some(f)) = (&self.current, films.get(k % films.len().max(1))) {
                    let mut h = self.entries[c.index].settings.clone();
                    h.film.active = true;
                    h.film.stock = f.id.clone();
                    h.exposure += 0.001 * (k + 1) as f64;
                    if self.hover_preset.as_ref() != Some(&h) {
                        stress::HOVER_SENT.fetch_add(1, Ordering::Relaxed);
                        self.worker.send(Job::HoverRender { index: c.index, id: c.loaded.previews.doc, stand: c.loaded.previews.stand, settings: h.clone(), supersede: true });
                        self.hover_preset = Some(h);
                        self.film_hover = true;
                    }
                }
            }
            stress::Action::Check { waited, timeout } => {
                let refining = matches!(self.refine, Refine::Working { .. });
                let busy = refining || self.loading.is_some() || self.detail_pending || self.rendering || self.preparing;
                if st.hover_enabled() {
                    // the storm ends when every sent preview has come back (rendered or superseded)
                    let open = stress::HOVER_SENT.load(Ordering::Relaxed) > stress::HOVER_RENDERED.load(Ordering::Relaxed) + stress::HOVER_SUPERSEDED.load(Ordering::Relaxed);
                    if open && !timeout {
                        return;
                    }
                    let line = stress::hover_report();
                    log(&line);
                    eprintln!("{line}");
                    if open {
                        eprintln!("STRESS HANGS after {waited:.1} s idle: hover previews missing");
                        std::process::exit(1);
                    }
                }
                if !busy || timeout {
                    let state = format!("current {a}, refining {refining}, loading {b}, detail {c}, render {d}, preparation {e}, spp_pending {f}, spp_due {g}, spp_early {h}, precompute {i}, SPP preview {j}", a = format!("{:?}", cur), refining = refining, b = format!("{:?}", self.loading), c = self.detail_pending, d = self.rendering, e = self.preparing, f = self.spp_pending.is_some(), g = format!("{:?}", self.spp_due), h = format!("{:?}", self.spp_early), i = format!("{:?}", self.spp_prefetching.as_ref().map(|(i, _)| *i)), j = self.current.as_ref().is_some_and(|c| c.loaded.previews.spp.is_some()));
                    // duplicate whole images, outdated jobs dropped, gates still held or awaited
                    let planning = engine::jobs::planning_report();
                    log(&planning);
                    eprintln!("{planning}");
                    if busy {
                        eprintln!("STRESS HANGS after {waited:.1} s idle: {state}");
                        std::process::exit(1);
                    }
                    if st.zoom_enabled() {
                        let line = stress::zoom_report();
                        log(&line);
                        eprintln!("{line}");
                    }
                    eprintln!("STRESS OK: idle after {waited:.1} s ({state})");
                    std::process::exit(0);
                }
            }
        }
    }

    /// Zoom percentages offered for the current view (only those above the fit).
    fn zoom_steps(&self) -> Vec<f32> {
        let fit_pct = 100.0 / self.one_to_one.max(1e-3);
        let zoom_steps: &[f32] = if self.tab == Tab::Sensor { &[25.0,50.0,100.0,200.0,400.0,800.0,1600.0,3200.0] } else if self.darkroom_active() { &[25.0,50.0,100.0,200.0,400.0,800.0,1200.0] } else { &[25.0,50.0,100.0,200.0,400.0] };
        zoom_steps.iter().copied().filter(|p| *p > fit_pct * 1.02).collect()
    }

    /// Image zoom one step in (`dir` > 0) or out (`dir` < 0, below the first step: fit); `dir` == 0: fit.
    /// Used by the − / + buttons of the toolbar and by ⌘+ / ⌘− / ⌘0.
    fn zoom_step(&mut self, dir: i32) {
        let o = self.one_to_one.max(1e-3);
        let pct = self.zoom / o * 100.0;
        let steps = self.zoom_steps();
        let target = match dir {
            0 => None,
            d if d < 0 => steps.iter().rev().copied().find(|p| *p < pct * 0.99),
            _ => match steps.iter().copied().find(|p| *p > pct * 1.01) {
                Some(p) => Some(p),
                None => return,
            },
        };
        match target {
            None => {
                self.set_zoom(1.0, detail_plan::ZoomWay::Key);
                self.pan = egui::Vec2::ZERO;
            }
            Some(p) => self.set_zoom((o * p / 100.0).max(1.0), detail_plan::ZoomWay::Key),
        }
    }

    /// ⌘+ / ⌘− / ⌘0 (Ctrl on Windows and Linux) zoom the photo in Develop and in the comparison; the darkroom keeps them
    /// for its grain loupe. ⇧⌘+ / ⇧⌘− / ⇧⌘0 change the UI size everywhere (`prefs::scale_shortcuts`).
    fn zoom_shortcuts(&mut self, ctx: &egui::Context) {
        use crate::shortcuts::pressed;
        if prefs::scale_shortcuts(ctx) || self.darkroom_active() || !(self.tab == Tab::Develop || self.compare_shown()) {
            return;
        }
        if pressed(ctx, "image_zoom_in") || pressed(ctx, "image_zoom_in_us") {
            self.zoom_step(1);
        } else if pressed(ctx, "image_zoom_out") {
            self.zoom_step(-1);
        } else if pressed(ctx, "image_zoom_fit") {
            self.zoom_step(0);
        }
    }

    fn set_zoom(&mut self, zoom: f32, way: detail_plan::ZoomWay) {
        self.navigation.zoom.cancel();
        let old = self.zoom;
        self.zoom = zoom.max(1.0);
        self.pan *= self.zoom / old;
        self.view_moved(way, self.now());
    }

    /// Navigator: thumbnail with crop frame; clicking/dragging moves the visible area.
    fn navigator(&mut self, ui: &mut egui::Ui) {
        // Fixed height so nothing jumps when switching images; while the preview loads,
        // the filmstrip thumbnail stands in its place.
        const H: f32 = 150.0;
        let w = ui.available_width();
        let pending = self.loading.and_then(|i| self.entries[i].thumb.clone());
        let hover = self.hover_shown().map(|(_, t)| t.clone());
        let pending = hover.or(pending);
        let tex = pending.or_else(|| self.current.as_ref().and_then(|c| c.texture.clone().or_else(|| self.entries[c.index].thumb.clone())));
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, H), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, lr::PANEL_DARK());
        let Some(tex) = tex else {
            self.zoom_presets(ui);
            return;
        };
        // The navigator shows the crop, in crop mode the whole image
        let (full, frame) = match self.current.as_ref().filter(|_| self.loading.is_none()) {
            Some(c) => {
                let [fw, fh] = c.loaded.full_size;
                let st = &self.entries[c.index].settings;
                let cam = c.loaded.cal.orientation;
                let f = if self.crop_mode.is_some() { Frame::full_settings(st, fw, fh, cam) } else { Frame::from_settings(st, fw, fh, cam) };
                ([0.0, 0.0, fw as f32, fh as f32], f)
            }
            None => {
                let t = tex.size_vec2();
                ([0.0, 0.0, t.x, t.y], Frame::full(t.x as usize, t.y as usize, 0))
            }
        };
        let s = egui::vec2(frame.w, frame.h);
        let size = s * (w / s.x).min(H / s.y);
        let img = egui::Rect::from_center_size(rect.center(), size);
        // the preview with preserved gamut / in HDR of the render shown, if this is its 8-bit preview
        let id = self.current.as_ref().filter(|c| self.loading.is_none() && c.texture.as_ref().is_some_and(|t| t.id() == tex.id())).and_then(|c| {
            let rendered = self.rendered_for.as_ref().filter(|(i, _)| *i == c.index).map(|(_, s)| s);
            self.display.preview_id(c.index, rendered)
        });
        paint_src_quad(&painter.with_clip_rect(img), id.map_or(tex.id(), |(id, _)| id), full, &frame, img, Color32::WHITE);
        if self.zoom > 1.01 && self.fit_size.x > 0.0 {
            let full = self.fit_size * self.zoom;
            let view = self.view_size.max(egui::Vec2::splat(1.0));
            let center = egui::vec2(0.5, 0.5) - self.pan / full;
            let half = (view / full) * 0.5;
            let r = egui::Rect::from_min_max(
                img.min + (center - half).clamp(egui::Vec2::ZERO, egui::Vec2::splat(1.0)) * img.size(),
                img.min + (center + half).clamp(egui::Vec2::ZERO, egui::Vec2::splat(1.0)) * img.size(),
            );
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.5, crate::lr::TEXT_STRONG()), egui::StrokeKind::Middle);
            if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
                let u = ((p - img.min) / img.size()).clamp(egui::Vec2::ZERO, egui::Vec2::splat(1.0));
                self.pan = (egui::vec2(0.5, 0.5) - u) * full;
                self.view_changed_at = self.now();
            }
        } else if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let u = ((p - img.min) / img.size()).clamp(egui::Vec2::ZERO, egui::Vec2::splat(1.0));
                self.zoom = self.click_zoom_target();
                self.pan = (egui::vec2(0.5, 0.5) - u) * self.fit_size * self.zoom;
                self.view_moved(detail_plan::ZoomWay::Navigator, self.now());
            }
        }
        self.zoom_presets(ui);
    }

    fn zoom_presets(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let steps = zoom::preset_steps(self.tab == Tab::Sensor);
        let mut sel = if self.zoom <= 1.01 {
            0
        } else {
            steps.iter().position(|f| (self.zoom - self.one_to_one * f).abs() < 0.01).map_or(usize::MAX, |p| p + 1)
        };
        let changed = if self.tab == Tab::Sensor {
            let first = lr::segmented(ui, &mut sel, &[(0, "Einpassen"), (1, "100 %"), (2, "200 %"), (3, "400 %")]);
            let second = lr::segmented(ui, &mut sel, &[(4, "800 %"), (5, "1600 %"), (6, "3200 %")]);
            first || second
        } else {
            lr::segmented(ui, &mut sel, &[(0, "Einpassen"), (1, "100 %"), (2, "200 %"), (3, "400 %")])
        };
        if changed {
            if sel == 0 {
                self.set_zoom(1.0, detail_plan::ZoomWay::Menu);
                self.pan = egui::Vec2::ZERO;
            } else {
                self.set_zoom(self.one_to_one * steps[sel - 1], detail_plan::ZoomWay::Menu);
            }
        }
    }
}

impl eframe::App for App {
    /// As in common photo apps, Tab belongs to the panels: the key is intercepted before egui
    /// uses it to jump through the controls (except when typing in a text field).
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        test_image::input(ctx, raw_input); // Test hook: GRAINEO_INPUT
        // before egui takes the focus away: Esc that belongs to a text field, popup, card or filter (escape_guard.rs)
        escape_guard::note(ctx, raw_input);
        section_fuzz::input(self, ctx, raw_input); // Test hook: GRAINEO_SECTION_FUZZ (monkey test of the sections)
        // ⇧ + wheel over a brush: its size or hardness, not zoom (brush_wheel.rs)
        brush_wheel::filter(ctx, raw_input);
        // a click counts with the modifier keys held at the press (⌘/⇧-click, ⇧-frame), see click_mods.rs
        click_mods::complete(raw_input);
        // the user is at work: background work stays at its usual pace (see `pools::foreground::idle`)
        // (moving the pointer with a button held counts too: dragging a slider)
        let dragging = ctx.input(|i| i.pointer.any_down());
        if raw_input.events.iter().any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. } | egui::Event::Text(_)) || (dragging && matches!(e, egui::Event::PointerMoved(_)))) {
            pools::foreground::note_input();
        }
        test_image::native_keys(ctx); // Test hook: GRAINEO_NATIVE_KEYS (macOS menu shortcuts)
        test_image::log_keys(raw_input);
        // Photos (or folders with photos) dropped on the window open the import; otherwise
        // looks (valid .cube LUTs, look profiles) are offered for the look list
        let dropped: Vec<PathBuf> = raw_input.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
        // the lens assistant (step "Aufnahmen") takes a drop for itself (lens_wizard.rs)
        if lens_wizard::take_dropped(&dropped) {
            raw_input.dropped_files.clear();
        }
        let dropped: Vec<PathBuf> = raw_input.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
        // dropped on the row "Beste Fotos": a folder of the library becomes its scope (never imported, library_best.rs)
        if !dropped.is_empty() && self.lib.best_take_drop(ctx, &dropped) {
            raw_input.dropped_files.clear();
        } else if let Some(id) = (!dropped.is_empty()).then(|| self.lib.collection_under_drop(ctx)).flatten() {
            self.lib.drop_files_on_collection(id, dropped.clone());
            raw_input.dropped_files.clear();
        } else if !dropped.is_empty() && self.lib.import_store(ctx, &dropped) {
            raw_input.dropped_files.clear();
        }
        // the rest: looks are checked in the background and added only after asking (never the settings by themselves)
        let rest: Vec<PathBuf> = raw_input.dropped_files.drain(..).map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
        film_profiles_ui::dropped(ctx, rest);
        // Rating keys that are later taken from the events must not
        // leave an old click job either.
        if raw_input.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })) {
            self.navigation.click.cancel();
            self.navigation.zoom.cancel();
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        // Tab never reaches egui (its focus would move to the next control): the panels take it, or the detail graph
        // while it has its own keyboard focus (next point)
        let to_panels = panels_take_tab(ctx);
        raw_input.events.retain(|e| match e {
            egui::Event::Key { key: egui::Key::Tab, pressed, modifiers, .. } => {
                if *pressed {
                    if to_panels {
                        self.tab_pressed = Some(modifiers.shift);
                    } else {
                        crate::detail_graph::hand_tab(modifiers.shift);
                    }
                }
                false
            }
            _ => true,
        });
    }

    /// Every pass of the event loop, also while the window is hidden (then eframe runs no frame): the UI watchdog sees
    /// that the loop is alive (`start_migration::Start::logic` does the same while a library is converted; normal
    /// starts hand eframe this `App` directly – until 1.9.1 the watchdog then never saw a pass and took an idle window
    /// for a hang, issues #19/#21).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ui_watchdog::beat(ctx);
        section_fuzz::beat(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame_ui(ui, Some(_frame))
    }

    fn on_exit(&mut self) {
        self.exit_ui()
    }
}

impl App {
    /// One frame of the interface (eframe's `ui`; the browser runner calls it without an eframe `Frame`).
    /// `frame`: eframe's window (`None` in the browser: no window of eframe, colour management and geometry are the
    /// browser's).
    pub(crate) fn frame_ui(&mut self, ui: &mut egui::Ui, frame: Option<&eframe::Frame>) {
        ui_watchdog::frame_begin(ui.ctx()); // a UI thread that stops answering is reported with its stack
        surface_recovery::frame_begin(); // the window draws again after skipped frames (log)
        frame_watch::begin(ui.ctx()); // Test hook: frame times with GRAINEO_FRAME_LOG
        frame_watch::repaint_causes(ui.ctx()); // Test hook: GRAINEO_REPAINT_LOG
        close_popups_when_focus_lost(ui.ctx());
        ui_watchdog::test_hang(ui.ctx()); // Test hook: GRAINEO_HANG_TEST
        ui_watchdog::test_watchdog(ui.ctx()); // Test hook: GRAINEO_WATCHDOG_TEST
        // automatic settings for a selection (auto_multi.rs): also in the library, where the edit tray is not drawn
        self.auto_selection_follow(ui.input(|i| i.time));
        // the background writer it hands its results to reports here too (the library draws no edit tray)
        if self.in_grid() {
            self.multi.ctx = Some(ui.ctx().clone());
            self.multi_messages();
        }
        theme::follow_system(ui.ctx()); // appearance "System": follow the OS theme live
        // remember the last level above fit the user settled on (wheel, pinch, presets, ⌘+/⌘−, keys)
        self.click_zoom.observe(self.zoom, self.one_to_one, zoom::view_busy(ui.ctx(), &self.navigation.zoom));
        // End-of-pass callbacks are kept by egui until the program ends: register them once, not every frame
        // (registered per frame they piled up – after an hour most of the UI thread went into calling them)
        static END_PASS: std::sync::Once = std::sync::Once::new();
        END_PASS.call_once(|| {
            ui.ctx().on_end_pass("i18n-audit", std::sync::Arc::new(|c| menu::i18n::audit_image(c)));
            ui.ctx().on_end_pass("zoom-test-frame", std::sync::Arc::new(|_| zoom_test_frame(false, 0.0)));
            ui.ctx().on_end_pass("frame-watch", std::sync::Arc::new(|_| frame_watch::end()));
            ui.ctx().on_end_pass("ui-watchdog", std::sync::Arc::new(|_| ui_watchdog::frame_end()));
        });
        zoom_test_frame(true, self.zoom); // Test hook: frame times with GRAINEO_ZOOM_TEST
        remote_access::frame(self, ui.ctx()); // browser access: start by setting, changes made in the browser
        self.open_requests(&ui.ctx().clone()); // a folder or photo handed over by a second start
        // the session gave up the card (lost again and again, also on the other adapter; a single loss opens a new
        // device unnoticed): tell the user once, the processor computes on
        develop::spp::sync_gpu_lost();
        if pools::take_gpu_lost_notice() {
            self.status = crate::tr("Grafikkarte wiederholt ausgefallen – graineo rechnet bis zum Neustart auf dem Prozessor (langsamer)").to_string();
        }
        // after a crash of the computer while the graphics card computed: say once that the processor computes now
        gpu_guard::show_notice(ui.ctx());
        // the previous start ended inside the graphics driver: say once that another interface is used now
        graphics_api::show_notice(ui.ctx());
        // after a manual change of the interface: keep it or go back (countdown)
        graphics_trial::show(ui.ctx());
        // the automatic chain ended at the software renderer: say so once in the title bar (no dialog), after the
        // start screen and once no error holds the status (e.g. "Zuletzt unerwartet beendet" after the lost device)
        let now = ui.input(|i| i.time);
        if now > 2.0 && self.notes.faults.is_empty() && graphics_api::software_active() && graphics_api::take_software_notice() {
            self.notes.done(graphics_api::software_notice_text(), now);
        }
        if now > 2.0 && self.notes.faults.is_empty() {
            if let Some(t) = graphics_trial::take_shift_notice() {
                self.notes.done(t, now);
            }
        }
        // narrow window: collapse a side panel once when the window falls below the threshold
        if self.preview_full.is_none() {
            let dark = self.darkroom_active();
            let (left, right) = if dark { (self.left.darkroom, self.darkroom_right_shown()) } else { (self.left_open(), self.show_right) };
            match self.narrow.step(ui.ctx().content_rect().width(), left, right) {
                Some(narrow_window::Side::Left) if dark => {
                    self.left.darkroom = false;
                    self.panels_changed_by_the_app();
                }
                Some(narrow_window::Side::Right) if dark => self.darkroom.right_closed = true,
                Some(narrow_window::Side::Left) => {
                    self.set_left_open(false);
                    self.panels_changed_by_the_app();
                }
                Some(narrow_window::Side::Right) => {
                    self.show_right = false;
                    self.panels_changed_by_the_app();
                }
                None => {}
            }
        }
        self.empty_start_panels(self.lib.empty_start());
        self.remember_panels(ui.ctx());
        self.remember_interface(ui.ctx());
        // closing while changes are still on their way into the library: wait visibly (quit.rs)
        {
            let pending = !self.lib.writes_finished() || library::store::saving() || library_turn::writing() || self.multi_busy() || subject_ui::storing();
            if self.turn_ops != self.lib.ops {
                // a move or another library operation came after the last turn: ⌘Z first undoes that
                self.turn_ops = self.lib.ops;
                self.turn_undo.other_action();
            }
            let ctx = ui.ctx().clone();
            let import = self.lib.import_quit_info();
            quit::hold_close(&ctx, pending, library::store::unsaved(), import, || self.save_current());
            // the open photo's change is saved shortly after it (not only when another photo opens or the app quits
            // through its own path: a quit from the Dock, a crash or a forced quit lost it, autosave.rs)
            self.autosave(&ctx);
        }
        // develop settings that could not be saved: visible, and tried again every half minute
        activity::watch_unsaved(&mut self.notes);
        // "open with" after an export that could not start the program (export_after.rs)
        export_after::collect_faults(&mut self.notes);
        // Results of the system dialogs (run on a helper thread, see dateidialog.rs)
        if let Some(dir) = file_dialog::fetch_one("ordner-oeffnen") {
            self.open_folder(dir);
        }
        recent_folders::test_fill();
        if let Some(i) = recent_folders::take_request() {
            self.open_recent(i);
        }
        // a write target in an Apple Photos library or another program's package was refused in the dialog
        if let Some((p, why)) = file_dialog::take_refused() {
            self.notes.fault(activity::Fault { title: crate::tr("Ziel nicht verwendet").into(), cause: menu::i18n::tr_msg(&why).into_owned(), subject: p.display().to_string(), reveal: None, retry: None });
        }
        self.darkroom_file_dialogs();
        self.tool_rail_follow();
        // Photos dropped on the app icon in the Dock ("Open with")
        let opened = dock_open::fetch();
        if !opened.is_empty() {
            let c = ui.ctx().clone();
            self.lib.import_store(&c, &opened);
            c.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if let Some(frame) = frame {
            display_color::apply(frame); // display is colour-managed (sRGB → monitor profile)
            window_geometry::check(frame, ui.ctx());
        }
        window_geometry::test_step(ui.ctx());
        photo_display::frame(frame, self.display.hdr_shown());
        self.video_view = None;
        // the hover preview ended: its image goes too (a new hover never starts with an old picture)
        if self.hover_preset.is_none() {
            self.hover_tex = None;
        }
        let ctx = ui.ctx().clone();
        if film_profiles_ui::frame(&ctx) | learn_look_ui::generation_changed(&ctx) {
            self.film_previews.forget();
            self.hover_preset = None; self.film_hover = false;
            self.rendered_for = None;
        }
        if let Some(current) = &self.current {
            if current.loaded.facts.is_some() { rawdev::film_profiles::remember_reference(&mut self.entries[current.index].settings); }
        }
        if let Some(export) = &mut self.profile_export {
            match export.step(&ctx) {
                film_profiles_ui::ExportStep::Waiting => {},
                film_profiles_ui::ExportStep::Aborted => { self.profile_export = None; self.exporting = false; self.export_status = "Abgebrochen".into(); },
                film_profiles_ui::ExportStep::Done(job) => { self.profile_export = None; self.export_status = crate::tr("Export startet …").into(); self.worker.send(job); },
            }
        }
        prefs::ui(&ctx); // Preferences (⌘,): disk cache
        self.lens_ui(&ctx); // lens assignment, assistant "Objektiv hinzufügen", window OBJEKTIVE
        self.chart_ui(&ctx); // "Farbtafel einmessen" (chart_ui.rs)
        ui_overlap::step(&ctx); // Test hook: GRAINEO_UI_OVERLAP=1
        test_image::step(&ctx); // Test hook: GRAINEO_SCREENSHOT
        test_image::keys(&ctx); // Test hook: GRAINEO_KEYS
        // Test hook: GRAINEO_FULL_PREVIEW=1 switches on the fullscreen preview (F) once after 5 s
        static PREVIEW_TEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if engine::env::var_os("GRAINEO_FULL_PREVIEW").is_some() && self.current.is_some() && ctx.input(|i| i.time) > 5.0 && !PREVIEW_TEST.swap(true, std::sync::atomic::Ordering::Relaxed) {
            self.toggle_preview_full(&ctx);
        }
        // Test hook: GRAINEO_SENSOR_VIEW=raw|top|middle|bottom|chroma|clipping (only with GRAINEO_DATA_DIR) shows this
        // sensor view once the image is open (screenshots of the sensor views)
        static SENSOR_VIEW_TEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && self.current.is_some() && !SENSOR_VIEW_TEST.load(std::sync::atomic::Ordering::Relaxed) {
            if let Ok(v) = engine::env::var("GRAINEO_SENSOR_VIEW") {
                let view = match v.as_str() {
                    "raw" => Some(View::RawComposite),
                    "top" => Some(View::Layer(2)),
                    "middle" => Some(View::Layer(1)),
                    "bottom" => Some(View::Layer(0)),
                    "chroma" => Some(View::Chroma),
                    "clipping" => Some(View::Clipping),
                    _ => None,
                };
                if let (Some(view), Some(i)) = (view, self.current.as_ref().map(|c| c.index)) {
                    SENSOR_VIEW_TEST.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.entries[i].settings.view = view;
                }
            }
        }
        // Splash window: ready as soon as the first image is shown or no folder is open
        let ready = self.in_grid() || self.entries.is_empty() || (self.current.is_some() && self.loading.is_none());
        let status = if self.entries.is_empty() { crate::tr("Bereit").to_string() } else { crate::tr("Lade Ordner …").to_string() };
        self.brand.splash(&ctx, ready, &status);
        self.handle_results(&ctx);
        self.after_core_restart();
        if let Some(c) = self.current.as_ref() {
            let base_pending = self.spp_pending.is_some() || self.spp_due.is_some() || self.spp_early == Some(c.index) || self.spp_counts.as_ref().is_some_and(|k| k.0 == c.index);
            if let Some(e) = self.entries.get(c.index) {
                if let Some(job) = self.fill_prefetch.update(&c.loaded, &e.settings, base_pending) {
                    self.worker.send(job);
                }
            }
        }
        // RAW clipping maps the display asked for (raw_clip.rs)
        for job in raw_clip::take_requests() {
            self.worker.send(job);
        }
        zoom::demo(self, &ctx);
        // Prepare the library per frame (grid: its keys too), then the shared image source
        self.test_sequence(&ctx);
        self.test_matrix(&ctx);
        // open dialog (egui modal): its keys belong to it alone
        // likewise the People view in the library: its keys (↩, ⌫, arrows, N …) belong to it
        // likewise "RAW+JPEG doppelt" (its list and review take arrows and space)
        let dialog_open = ctx.memory(|m| m.top_modal_layer().is_some()) || camera_looks_ui::is_open() || (self.in_grid() && (people_ui::is_open() || self.lib.pairs_view_open())) || self.print_room.open || self.slideshow.open;
        // Menu shortcuts that reach egui: on Windows always (the menu bar there only shows them), on the Mac when
        // AppKit did not match the key (e.g. punctuation on some keyboard layouts). A key the menu took never
        // reaches egui. Taken (consumed) before every other key handler, so nothing runs twice.
        let menu_keys = menu::shortcut_without_menu(&ctx);
        // A key in the grid (outside a text field) may act on the photo list: bring it up to date first
        if self.in_grid() && !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))) {
            self.sync_source(false);
        }
        self.sensor_raw_update(&ctx);
        self.apple_update(&ctx);
        if !dialog_open {
            // the comparison first: it takes the keys it handles (photo_compare_ui.rs)
            self.compare_keys(&ctx);
            self.compare_entry_keys(&ctx);
            self.sensor_shortcuts(&ctx);
            self.shortcuts_ordered(&ctx);
        } else if self.in_people() && !ctx.memory(|m| m.top_modal_layer().is_some()) {
            // the people view: stars, flags and labels act on the chosen face's photo
            self.shortcuts_ordered(&ctx);
        }
        let grid_shortcuts = self.in_grid() && !self.lib.import_open() && !ctx.egui_wants_keyboard_input() && !dialog_open;
        // ⇧S everywhere the grid or the filmstrip shows the list (grid, loupe, comparison, Develop, darkroom), as the
        // button "all series"; where it does nothing (view "Serien", no stacks) the status line says why
        if !self.lib.import_open() && !ctx.egui_wants_keyboard_input() && !dialog_open && shortcuts::pressed(&ctx, "stack_toggle_all") {
            let a = self.lib.stack_menu_command(library_ui::StackMenu::ToggleAll);
            self.library_actions(a);
        }
        self.lib.can_paste = self.clipboard.is_some();
        if !self.copy_dialog {
            self.copy_from = None;
        }
        let a = {
            let _t = frame_watch::section("library");
            self.lib.prepare(&ctx, grid_shortcuts)
        };
        self.library_actions(a);
        // the comparison wished for (button above the grid, N, context menu, series)
        self.compare_requests();
        // "Not in the library" is a list of folders, not photos: chosen in a single-image view it opens in the
        // library (otherwise the centre only said "no image open")
        if !self.in_grid() && self.lib.not_in_catalog_view() {
            self.to_grid();
        }
        self.workspace_shortcuts(&ctx);
        // In the grid the photo list of Develop/filmstrip (all photos shown: 100–800 ms with 66 000)
        // no longer follows every search result – it stalled typing and the fade-in. Keys, menu commands and actions
        // of the grid and leaving it (workspace.rs) bring it up to date first.
        // (with the Edit tool open in the grid the active photo is developed: there it follows as before)
        if !self.in_grid() || (self.tool_tab.editing() && self.show_right) || self.lib.compare_open() {
            self.sync_source(false);
        }
        self.follow_lib_active();
        self.restore_view();
        self.stress_step(&ctx);
        self.relieve_memory(&ctx);
        if self.current.is_some() && self.loading.is_none() {
            match self.test_open.take() {
                Some(t @ ("crop" | "align" | "perspective" | "guides" | "wide")) => {
                    self.toggle_crop(true);
                    self.set_geo_tool(match t {
                        "align" => align::GeoTool::Align,
                        "perspective" => align::GeoTool::Perspective,
                        "guides" => align::GeoTool::Guides,
                        "wide" => align::GeoTool::Wide,
                        _ => align::GeoTool::Crop,
                    });
                    // Test hook: GRAINEO_GUIDES="v:x0,y0,x1,y1;h:…" or "quad:…" sets guide lines (guides_ui.rs);
                    // GRAINEO_GUIDES_VIEW="whole,nomargins" chooses the crop and the margins view
                    if let Ok(v) = engine::env::var("GRAINEO_GUIDES") {
                        let view = engine::env::var("GRAINEO_GUIDES_VIEW").unwrap_or_default();
                        self.guides_ui.whole = view.contains("whole");
                        self.guides_ui.margins = !view.contains("nomargins");
                        let g = guides_ui::from_test_env(&v);
                        self.set_guides(g);
                    }
                    // Test hook: GRAINEO_WIDE_ANGLE="amount,direction(h|v|b),left,right,top,bottom[,focal35]" sets the wide-angle correction
                    if let (Ok(v), Some(c)) = (engine::env::var("GRAINEO_WIDE_ANGLE"), self.current.as_ref()) {
                        let ([fw, fh], cam, i) = (c.loaded.full_size, c.loaded.cal.orientation, c.index);
                        let exif = self.wide_ui.focal_of(&c.loaded);
                        let s = &mut self.entries[i].settings;
                        s.wide_angle = wide_angle_ui::from_test_env(&v, exif);
                        geometry::fit_crop(s, fw, fh, cam, self.guides_ui.whole);
                    }
                    // Test hook: GRAINEO_PERSP="vertical,horizontal[,angle]" sets the perspective
                    if let (Ok(v), Some(c)) = (engine::env::var("GRAINEO_PERSP"), self.current.as_ref()) {
                        let n: Vec<f32> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
                        let ([fw, fh], cam, i) = (c.loaded.full_size, c.loaded.cal.orientation, c.index);
                        geometry::set_transform(&mut self.entries[i].settings, n.get(2).copied().unwrap_or(0.0), n.first().copied().unwrap_or(0.0), n.get(1).copied().unwrap_or(0.0), fw, fh, cam);
                        self.persp_grid_until = f64::INFINITY;
                    }
                }
                Some("about") => self.brand.show_about(),
                Some("prefs") => prefs::open(),
                // Test hook: GRAINEO_TAB=print opens the module Print (GRAINEO_PRINT_TEMPLATE=<built-in name>, GRAINEO_PRINT_PAGE=<n>)
                Some("print") => {
                    let name = engine::env::var("GRAINEO_PRINT_TEMPLATE").ok();
                    self.open_print_room(None, name.as_deref());
                    self.print_room_test_hooks();
                    if let Some(p) = engine::env::var("GRAINEO_PRINT_PAGE").ok().and_then(|v| v.parse::<usize>().ok()) {
                        self.print_room.set_page(p.saturating_sub(1));
                    }
                }
                // Test hook: GRAINEO_ZOOM=<factor> magnifies beyond 100 % (e.g. 2 = 200 %)
                Some("zoom") if self.one_to_one > 1.0 => self.set_zoom(self.one_to_one * engine::env::var("GRAINEO_ZOOM").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0), detail_plan::ZoomWay::Key),
                Some("zoom") => self.test_open = Some("zoom"),
                _ => {}
            }
        }
        if std::mem::take(&mut self.pending_paste) {
            self.paste_settings();
        }
        let mut commands = self.menu.as_ref().map(|m| m.poll()).unwrap_or_default();
        commands.extend(menu_keys);
        for cmd in commands {
            self.run_cmd(cmd, &ctx);
        }
        self.zoom_shortcuts(&ctx);
        self.print_room_poll(&ctx);
        if !self.print_room.open {
            self.darkroom_shortcuts(&ctx);
        }
        self.darkroom_compare_update();
        self.darkroom_strip_update(&ctx);
        self.darkroom_contact_update(&ctx);
        self.darkroom_marker_update();
        // retouch circles: visible while the "Retouch" tool is open, mask outlines while "Masks" is open (H inverts)
        {
            let tool = (!self.in_grid() && self.show_right && !self.darkroom_active()).then(|| self.tool_rail_active());
            retouch_ui::set_panel_open(&ctx, tool == Some(workspace::ToolTab::Retouch), tool == Some(workspace::ToolTab::Masks));
            hdr_paint::set_open(&ctx, tool == Some(workspace::ToolTab::Merge) && self.merge_info().is_some());
        }
        // peeking at "before" (eye in the header of Edit, or the key left of 1 held): release, focus and view checked every frame
        let peek_allowed = self.tab == Tab::Develop && self.current.is_some() && !self.in_grid() && !self.darkroom_active() && !self.lib.import_open() && !dialog_open && !self.print_room.open && !self.slideshow.open;
        self.peek_update(&ctx, peek_allowed);
        // a click on a row of the left panel (last frame): to the grid of that source, before anything of Develop is drawn
        self.take_grid_request();
        if !self.lib.import_open() && self.tab != Tab::Library && !dialog_open {
            self.shortcuts(&ctx);
        }

        // 1.7: the window ground behind all surfaces (the gaps and the top bar show it). Painted on the background
        // layer, so it comes before everything else drawn there.
        if !self.slideshow.open && !self.print_room.open {
            lr::paint_window_ground(&ctx);
        }
        // the slideshow takes the whole window (Esc ends it)
        self.slideshow_autostart(&ctx);
        if self.slideshow.open {
            self.slideshow_ui(ui);
            return;
        }
        // the export dialog belongs to no module: drawn here once, before Print takes its own early return
        self.export_windows(&ctx);
        // the module Print (print_room.rs): its own top bar, panels and filmstrip
        if self.print_room.open {
            self.print_room_ui(ui);
            section_fuzz::observe(self, &ctx); // Test hook: GRAINEO_SECTION_FUZZ
            return;
        }
        // viewing a backup: fixed band at the very top (above everything, also in the darkroom)
        backup_view_ui::band(ui);
        let full = self.preview_full.is_some();
        // Edge strips as in common photo apps: a narrow strip with a triangle at each
        // edge shows and hides the panel by click; hovering a hidden
        // panel shows it temporarily until the mouse leaves it again.
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let darkroom = self.darkroom_active();
        let edges = !full && !darkroom;
        // floating fields and their blurred ground (section_dock.rs, float_backdrop.rs): a new frame
        section_dock::begin_frame(&ctx);
        // panels made of zones: the view whose arrangement is shown (none in the darkroom and the full preview)
        panel_zones::begin_frame((!full).then(|| if darkroom { panel_zones::View::Darkroom } else if self.in_grid() { panel_zones::View::Library } else { panel_zones::View::Develop }));
        float_backdrop::clear_mapping();
        // the top edge strip only while the top bar is hidden (it is the gap above the panels then)
        if edges && !self.show_top {
            let (show, peek) = (self.show_top, self.peek[0]);
            if edge_strip(ui, "edge-top", Edge::Top, show || peek) {
                self.show_top = !show;
                log("edge strip top toggled");
                self.peek[0] = false;
                self.peeks[0].reset();
            }
        }
        if darkroom {
            // same height as in Develop: narrow edge strip (without toggle) and the module bar in the
            // same panel as elsewhere – so nothing jumps when switching and the panels look the same everywhere
            // In the fullscreen preview (F) Develop has no edge strip either: the panel starts at the very top
            egui::Panel::top("top").show_separator_line(false).resizable(false).exact_size(lr::HEADER_H).frame(egui::Frame::new()).show(ui, |ui| self.top_bar(ui));
        } else if self.show_top || self.peek[0] {
            let r = egui::Panel::top("top").show_separator_line(false).resizable(false).exact_size(lr::HEADER_H).frame(egui::Frame::new()).show(ui, |ui| self.top_bar(ui)).response.rect;
            self.panel_rects[0] = Some(r);
        }
        // a folder only being viewed (⌘O): 1.7 the block "OFFENER ORDNER" at the top of the left panel (no band any more)
        // no status bar any more: image info in the image (I), messages and background work in the one status in the title bar,
        // export and shortcuts in the menu (File, Help)
        // update notice (overlay at the bottom right)
        if let Some(t) = update_ui::frame(ui.ctx(), self.message_bottom()) {
            self.status = t;
        }
        self.take_status(ui.ctx());
        self.remember_module();
        let raster = self.in_grid();
        // Filmstrip only in single view (in the grid the centre already shows all images); the comparison in the
        // library has it too (it is the selection)
        let StripVisibility { no_strip, shown: strip_shown, bar: strip_bar } = self.strip_visibility();
        if edges && !no_strip {
            let (show, peek) = (self.show_filmstrip, self.peek[1]);
            if edge_strip(ui, "edge-bottom", Edge::Bottom, show || peek) {
                self.show_filmstrip = !show;
                log("edge strip filmstrip toggled");
                self.peek[1] = false;
                self.peeks[1].reset();
            }
        }
        if darkroom && !full && !self.darkroom.image_only {
            if edge_strip(ui, "dk-edge-bottom", Edge::Bottom, self.show_filmstrip) {
                self.darkroom_toggle_part(darkroom::Part::Strip);
            }
        }
        let t_strip = lr::slide(&ctx, "filmstrip", strip_shown);
        // gap below the side panels: the filmstrip (its own gap above) or the bottom edge strip provide it, else the
        // panels keep one themselves
        let bottom_gap: i8 = if strip_shown || strip_bar || (edges && !no_strip) || (darkroom && !full && !self.darkroom.image_only) { 0 } else { lr::GAP_I };
        let strip_outer = egui::Margin { left: lr::GAP_I, right: lr::GAP_I, top: lr::GAP_I, bottom: 0 };
        // collapsed: a slim bar stays at the bottom with the way back (⌃, F6); the sliding strip never gets lower than
        // it, so collapsing and expanding glide without a jump
        let bar_h = if strip_bar { filmstrip_layout::COLLAPSED_H + lr::GAP } else { 0.0 };
        if !no_strip && t_strip > 0.001 && t_strip < 0.999 {
            egui::Panel::bottom("filmstrip-gleiten").show_separator_line(false).resizable(false).exact_size((self.strip_height * t_strip).max(bar_h)).frame(lr::surface(strip_outer, egui::Margin::ZERO)).show(ui, |_| {});
        } else if strip_bar && !strip_shown {
            let frame = lr::surface(strip_outer, egui::Margin { left: 6, right: 6, top: 4, bottom: 3 });
            egui::Panel::bottom("filmstrip-collapsed").show_separator_line(false).resizable(false).frame(frame).exact_size(bar_h).show(ui, |ui| self.filmstrip_collapsed(ui));
        } else if strip_shown {
            // Height adjustable by dragging the top edge, from a narrow row of photos (about 48 pt) to large
            // thumbnails; the height is remembered once the drag ends
            // own grip in the gap above the strip (as the side panels: short mark, no line over the whole width);
            // evaluated before the strip is laid out, from its fixed lower edge, so strip and mark move together
            let frame = lr::surface(strip_outer, egui::Margin { left: 6, right: 6, top: 4, bottom: 3 });
            if let Some(prev) = self.panel_rects[1] {
                if panel_width::strip_grip(&ctx, prev.bottom(), prev.x_range().shrink(lr::GAP), &mut self.strip_height) {
                    library::settings::set("filmstripHeight", serde_json::json!((self.strip_height * 2.0).round() / 2.0));
                }
            }
            let r = egui::Panel::bottom("filmstrip-fixed")
                .show_separator_line(false)
                .resizable(false)
                .frame(frame)
                .exact_size(self.strip_height)
                .show(ui, |ui| self.filmstrip(ui))
                .response
                .rect;
            self.panel_rects[1] = Some(r);
        }
        // Edge strips as in Develop: a click collapses and expands the left or right side of the darkroom
        let darkroom_edges = darkroom && !full && !self.darkroom.image_only;
        if edges {
            let (show, peek) = (self.left_open(), self.peek[2]);
            if edge_strip(ui, "edge-left", Edge::Left, show || peek) {
                self.set_left_open(!show);
                log("edge strip left toggled");
                self.peek[2] = false;
                self.peeks[2].reset();
            }
            let (show, peek) = (self.show_right, self.peek[3]);
            if edge_strip(ui, "edge-right", Edge::Right, show || peek) {
                self.show_right = !show;
                log("edge strip right toggled");
                self.peek[3] = false;
                self.peeks[3].reset();
            }
        }
        if darkroom_edges {
            if edge_strip(ui, "dk-edge-left", Edge::Left, self.left.darkroom) {
                self.darkroom_toggle_part(darkroom::Part::Left);
            }
            if edge_strip(ui, "dk-edge-right", Edge::Right, !self.darkroom.right_closed) {
                self.darkroom_toggle_part(darkroom::Part::Right);
            }
        }
        // Side panels with fixed bounds so they never push the image aside:
        // sources on the left, Info/Edit on the right
        // 1.7: panel widths – the ones dragged at the grips, narrowed in a small window (panel_width.rs)
        self.fit_panels(&ctx, darkroom, full);
        self.left_follow_view(&ctx);
        if !darkroom && !full && lr::slide(&ctx, "sources", self.left_open() || self.peek[2]) >= 0.999 {
            if let Some(r) = self.panel_rects[2] {
                let cap = self.panel_cap(&ctx, panel_width::Panel::Left);
                let y = egui::Rangef::new(r.top(), r.bottom() - bottom_gap as f32);
                self.panel_now.left = panel_width::grip(&ctx, panel_width::Panel::Left, r.left(), 1.0, y, &mut self.panel_widths.left, self.panel_now.left, cap);
            }
        }
        let sources_w = self.panel_now.left;
        // 1.7: the darkroom's panel of sections (darkroom_panel.rs)
        if darkroom {
            self.darkroom_panels(ui, bottom_gap);
        } else {
            self.darkroom.column_rects = [None, None];
        }
        self.darkroom.handle_rect = None;
        if darkroom && !self.darkroom.image_only {
            // handle and film-look strip form one surface above the photo (rounded as a whole, a gap below it)
            let strip_h = self.darkroom_strip_animated(&ctx);
            let strip = strip_h > 0.5;
            let r = lr::RADIUS_SURFACE as u8;
            let inner = egui::Margin::symmetric(8, 2);
            let handle = if strip {
                lr::surface(egui::Margin::ZERO, inner).corner_radius(egui::CornerRadius { nw: r, ne: r, sw: 0, se: 0 })
            } else {
                lr::surface(egui::Margin { bottom: lr::GAP_I, ..Default::default() }, inner)
            };
            let handle_h = darkroom_layout::HANDLE_H + if strip { 0.0 } else { lr::GAP };
            egui::Panel::top("dk-griff").show_separator_line(false).resizable(false).exact_size(handle_h).frame(handle).show(ui, |ui| self.darkroom_handle(ui));
            if strip {
                let looks = lr::surface(egui::Margin { bottom: lr::GAP_I, ..Default::default() }, inner).corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: r, se: r });
                egui::Panel::top("dk-filmlooks").show_separator_line(false).resizable(false).exact_size(strip_h + lr::GAP).frame(looks).show(ui, |ui| self.darkroom_look_strip(ui));
            }
        }
        let t_sources = lr::slide(&ctx, "sources", !darkroom && (self.left_open() || self.peek[2]));
        if !darkroom && t_sources > 0.001 {
            // 1.7: the left column holds one or two surfaces: the block "OFFENER ORDNER" while a folder is viewed, and the
            // library (BIBLIOTHEK, ORDNER, SAMMLUNGEN …), which then shrinks to its locked heading
            let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            let r = egui::Panel::left("quellen").show_separator_line(false).resizable(false).exact_size((sources_w + lr::GAP) * t_sources).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut collapse = false;
                lr::slid(ui, egui::vec2(sources_w, 0.0), true, |ui| {
                    // 1.7, panels made of zones (panel_zones.rs): the library is the home zone; further zones below it
                    // hold sections moved out of a tray (by default the history in Develop)
                    // 1.9: the title band on the window's ground (left_band.rs), the cards below it
                    let (band_collapse, below) = self.left_band(ui, "Quelle", t_sources >= 0.999, crate::left_band::TOP_DEVELOP, crate::left_band::HEIGHT);
                    collapse |= band_collapse;
                    let zones = panel_zones::layout(ui.ctx(), panel_zones::Side::Left, below);
                    for (i, z) in zones.iter().enumerate().skip(1) {
                        panel_zones::zone_surface(ui, panel_zones::Side::Left, i, *z);
                    }
                    panel_zones::register(panel_zones::Side::Left, 0, zones[0], zones[0], ui.layer_id());
                    let home = egui::UiBuilder::new().max_rect(zones[0]).layout(egui::Layout::top_down(egui::Align::Min));
                    ui.scope_builder(home, |ui| {
                    // 1.8 (user): while a folder is viewed the library stays open below its block (BIBLIOTHEK, ORDNER,
                    // SAMMLUNGEN as in the library), no longer folded to a locked heading
                    if self.lib.viewed_folder().is_some() {
                        lr::surface(egui::Margin { bottom: lr::GAP_I, ..Default::default() }, egui::Margin { left: 0, right: 0, top: 8, bottom: 12 }).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.lib.open_folder_block(ui);
                        });
                    }
                    {
                        let inner = egui::Margin { left: 6, right: 6, top: 6, bottom: 6 };
                        lr::surface(egui::Margin::ZERO, inner).show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            // without the catalogue the library's lists (BIBLIOTHEK, ORDNER, SAMMLUNGEN …) are empty
                            // by construction: only the viewed folder's block above
                            if library::db::CATALOG {
                                lr::bounded(ui, |ui| self.lib.sources(ui));
                            }
                        });
                    }
                    });
                });
                if collapse {
                    self.set_left_open(false);
                    self.peek[2] = false;
                    self.peeks[2].reset();
                }
                if std::mem::take(&mut self.lib.export_requested) {
                    self.open_export();
                }
                // taken at the start of the next frame (with the keys), not halfway through drawing Develop
                if self.lib.grid_requested.is_some() {
                    ui.ctx().request_repaint();
                }
            }).response.rect;
            self.panel_rects[2] = Some(r);
        } else if !darkroom && !full {
            // 1.7: the collapsed left panel as a narrow spine (design): the button that opens it, below it the folder
            // being viewed and the first sources of the library; a click opens the panel (the edge strip still peeks)
            let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            egui::Panel::left("sources-spine").show_separator_line(false).resizable(false).exact_size(lr::RAIL_W + lr::GAP).frame(lr::surface(outer, egui::Margin::symmetric(0, 8))).show(ui, |ui| {
                if self.left_spine(ui) {
                    self.set_left_open(true);
                }
            });
            // taken at the start of the next frame (with the keys), not halfway through drawing Develop
                if self.lib.grid_requested.is_some() {
                    ui.ctx().request_repaint();
                }
        }
        let t_tools = lr::slide(&ctx, "tools", !darkroom && (self.show_right || self.peek[3]));
        let mut right_w = self.right_panel_width();
        // 1.7: the tool rail stays when the tool panel is closed (a click on a tool opens it again); only the fullscreen
        // preview (F) and the darkroom have none. It is drawn first (far right); the panel lies left of it.
        self.rail_active_rect = None;
        if !darkroom && !full {
            let panel_open = t_tools >= 0.999;
            let r = lr::RADIUS_SURFACE as u8;
            // 1.8 (user 02.12.2026): the panel has no ground of its own, its sections are cards (sections/card.rs); the
            // rail is a surface of its own beside them, rounded all round
            let corners = egui::CornerRadius::same(r);
            // alone, the rail keeps the gap to the photo itself
            let outer = egui::Margin { left: if t_tools <= 0.001 { lr::GAP_I } else { 0 }, bottom: bottom_gap, ..Default::default() };
            let rail = egui::Panel::right("rechts-schiene").show_separator_line(false)
                .resizable(false)
                .exact_size(tool_rail::WIDTH + outer.left as f32)
                .frame(lr::surface(outer, egui::Margin::ZERO).corner_radius(corners))
                .show(ui, |ui| self.tool_rail(ui))
                .response
                .rect;
            let rail = egui::Rect::from_min_max(egui::pos2(rail.right() - tool_rail::WIDTH, rail.top()), egui::pos2(rail.right(), rail.bottom() - bottom_gap as f32));
            // the grip of the tool panel: in the gap between photo and panel (the rail stays where it is)
            if panel_open {
                let which = if self.in_grid() { panel_width::Panel::Info } else { panel_width::Panel::Edit };
                let cap = self.panel_cap(&ctx, which);
                let shown = self.panel_now.get(which);
                let now = panel_width::grip(&ctx, which, rail.left(), -1.0, rail.y_range(), self.panel_widths.get_mut(which), shown, cap);
                *self.panel_now.get_mut(which) = now;
                right_w = now;
            }
            if t_tools > 0.001 && t_tools < 0.999 {
                // while it glides only the frame moves; the panel content follows once it is in place
                // (the cards appear once it is in place: nothing but the ground glides)
                let outer = egui::Margin { left: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
                egui::Panel::right("rechts-gleiten").show_separator_line(false).resizable(false).exact_size((right_w + lr::GAP) * t_tools).frame(egui::Frame::new().outer_margin(outer)).show(ui, |_| {});
            } else if panel_open {
                let mut actions = Vec::new();
                let outer = egui::Margin { left: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
                // the cards reach the panel's edges; one card gap to the rail (the scroll bar lies in its own band
                // beside the cards)
                let inner = egui::Margin { right: crate::sections::card::gap().round() as i8, ..Default::default() };
                // where detached sections float: left of this panel, top-aligned (section_dock.rs)
                {
                    let content = ctx.content_rect();
                    let panel_left = rail.left() - right_w;
                    let top = rail.top();
                    // a field is as wide as this panel (its controls get the same room as here)
                    let w = right_w.max(lr::FLOAT_W);
                    let stack_x = panel_left - lr::GAP - w;
                    let photo_left = section_dock::photo_left().unwrap_or(content.left() + lr::GAP);
                    // never over the toolbar below the photo: the fields end one gap above it (it was hidden
                    // under two detached sections at 1280 pt)
                    let toolbar_on = (self.show_toolbar || self.compare_shown()) && !raster && (self.loading.is_some() || self.current.is_some() || self.not_developable.is_some());
                    let bottom = if toolbar_on { rail.bottom() - lr::TOOLBAR_H - lr::GAP } else { rail.bottom() };
                    // only over the photo area: a field never lies over the left panel (1.7.0 let it stay there)
                    let left = (photo_left + lr::GAP).max(content.left() + lr::GAP);
                    let bounds = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2((panel_left - lr::GAP).max(left + w), bottom));
                    section_dock::set_geometry(section_dock::Geometry { anchors: section_dock::Anchors { stack_x, top, photo_left, w }, bounds });
                }
                // 1.7, panels made of zones (panel_zones.rs): the tray is the home zone; further zones below it hold
                // sections moved out of a tray. With further zones each zone paints its own surface.
                let frame = egui::Frame::new().outer_margin(outer).inner_margin(inner);
                let p = egui::Panel::right("rechts").show_separator_line(false).resizable(false).exact_size(right_w + lr::GAP).frame(frame).show(ui, |ui| {
                    let full = ui.max_rect();
                    let zones = panel_zones::layout(ui.ctx(), panel_zones::Side::Right, full);
                    for (i, z) in zones.iter().enumerate().skip(1) {
                        panel_zones::register(panel_zones::Side::Right, i, *z, *z, ui.layer_id());
                    }
                    panel_zones::register(panel_zones::Side::Right, 0, zones[0], zones[0], ui.layer_id());
                    let home = egui::UiBuilder::new().max_rect(zones[0]).layout(egui::Layout::top_down(egui::Align::Min));
                    ui.scope_builder(home, |ui| actions = lr::bounded(ui, |ui| self.right_panel(ui)));
                }).response.rect;
                self.panel_rects[3] = Some(p.union(rail));
                self.library_actions(actions);
            }
        }
        // trays whose moved sections are on screen but which were not drawn (another tool, panel closed): drawn
        // invisibly, only those sections show; then the zones' own scrolling, lines and drop targets
        if !darkroom && !full {
            self.tray_passes(ui);
        }
        if !full {
            panel_zones::test_scroll_once(&ctx);
            panel_zones::end_frame(&ctx);
        }
        self.test_helpers(&ctx);
        self.multi_follow(&ctx);
        if self.pending_thumb.is_some() && !ctx.input(|i| i.pointer.any_down()) {
            if let Some((index, s, w, h, rgb)) = self.pending_thumb.take() {
                // only if it is still the current result
                if self.rendered_for.as_ref().is_some_and(|(i, r)| *i == index && *r == s) {
                    self.thumb_from_render(&ctx, index, &s, w, h, &rgb);
                }
            }
        }
        if self.pending_wide.is_some() && !ctx.input(|i| i.pointer.any_down()) {
            if let Some((index, s)) = self.pending_wide.take() {
                // only if it is still the current result of the image shown
                let job = self.current.as_ref().filter(|c| c.index == index).and_then(|c| engine::jobs::wide_job(index, &c.loaded, &s));
                if let Some(job) = job.filter(|_| self.rendered_for.as_ref().is_some_and(|(i, r)| *i == index && *r == s)) {
                    self.worker.send(job);
                }
            }
        }
        // Temporarily shown panels: dwell on the strip opens, a short grace period outside strip and panel closes
        // (state machine and zone in edge_peek.rs; independent of the gliding size of the panel)
        {
            let now = ctx.input(|i| i.time);
            let down = ctx.input(|i| i.pointer.any_down());
            let pinned = [self.show_top, self.show_filmstrip, self.left_open(), self.show_right];
            let extent = [self.panel_rects[0].map_or(90.0, |r| r.height()), self.strip_height, sources_w + lr::GAP, right_w + lr::GAP + tool_rail::WIDTH];
            for k in 0..4 {
                let strip = ctx.data_mut(|d| d.remove_temp::<Option<egui::Rect>>(egui::Id::new(("edge-rect", k)))).flatten();
                let (Some(strip), true) = (strip, edges) else {
                    self.peeks[k] = Default::default();
                    self.peek[k] = false;
                    continue;
                };
                let zone = edge_peek::zone(strip, k, extent[k], self.panel_rects[k]);
                let on_strip = pointer.is_some_and(|p| strip.contains(p));
                let in_zone = pointer.is_some_and(|p| zone.contains(p));
                let open = self.peeks[k].step(edge_peek::Input { now, on_strip, in_zone, pinned: pinned[k], pointer_down: down });
                self.peek[k] = open;
                if self.peeks[k].pending() {
                    ctx.request_repaint_after(std::time::Duration::from_millis(40));
                }
            }
        }
        // also while the image is still loading (or cannot be developed): the bar stays in its place, so the image area keeps
        // its height and the picture does not jump when the RAW arrives
        let toolbar_image = self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable);
        // the comparison has its tools in the same bar, in the library too (photo_compare_ui.rs)
        let comparing = self.compare_shown();
        // not under the open contact sheet: it covers the toolbar, whose controls would stay there hidden and overlapping
        let sheet_open = darkroom && self.darkroom.contact.an;
        if !sheet_open && ((comparing && !full) || (self.show_toolbar && !full && !raster && !(darkroom && self.darkroom.image_only) && toolbar_image.is_some())) {
            let outer = egui::Margin { top: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            // 1.7: exactly TOOLBAR_H over the full width of the photo area (photo_toolbar.rs), cells of 28 inside
            let h = lr::TOOLBAR_H + lr::GAP + bottom_gap as f32;
            egui::Panel::bottom("toolbar").show_separator_line(false).resizable(false).exact_size(h).frame(lr::surface(outer, egui::Margin::symmetric(4, 4))).show(ui, |ui| self.toolbar(ui));
        }
        // Sensor view (Bayer/X-Trans): operated in the "Sensor" tray of the tool rail, nothing above or below the image
        if raster {
            // hovered preset/film: the cell of the selected photo already shows the effect
            self.lib.hover_preview = self.current.as_ref().and_then(|c| {
                let (_, t) = self.hover_shown()?;
                Some((self.entries.get(c.index)?.image, t.clone()))
            });
            let mut actions = Vec::new();
            if self.lib.compare_open() && !self.in_people() {
                // the comparison instead of the grid (photo_compare_ui.rs)
                let r = egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(lr::IMAGE_BG()).inner_margin(egui::Margin::symmetric(8, 6))).show(ui, |ui| self.compare_center(ui)).response.rect;
                self.lib.lights_keep = Some(r);
            } else {
                // the filter block is a surface of its own at the top (library_ui.rs), the grid lies on the window ground
                let m = egui::Margin { bottom: bottom_gap, ..Default::default() };
                egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(lr::IMAGE_BG()).inner_margin(m)).show(ui, |ui| actions = self.lib.grid_center(ui));
            }
            self.library_actions(actions);
            let a = self.lib.after(&ctx);
            self.library_actions(a);
        } else {
            let a = self.lib.after(&ctx);
            self.library_actions(a);
        }
        let bg = if full { Color32::BLACK } else { lr::IMAGE_BG() };
        self.image_rect = None;
        let central = if raster {
            ctx.content_rect()
        } else if self.grid {
            egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(bg).inner_margin(8.0)).show(ui, |ui| self.grid_view(ui)).response.rect
        } else if self.compare_in_develop() && !full {
            // the comparison instead of the single image (photo_compare_ui.rs)
            egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(bg).inner_margin(egui::Margin::symmetric(8, 6))).show(ui, |ui| self.compare_center(ui)).response.rect
        } else {
            egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(bg)).show(ui, |ui| self.viewer_framed(ui)).response.rect
        };
        // the info bar in the photo, where the viewer placed it this frame (info_bar.rs); it keeps clear of the
        // floating fields drawn by the right panel
        section_dock::set_photo_left(central.left());
        self.info_bar_avoid = section_dock::field_rects();
        self.info_bar_rect = None;
        if let Some((photo, clip)) = self.info_bar_at.take() {
            self.info_bar(&ctx, photo, clip);
        }
        // the grounds of the floating surfaces, now that the photo is placed (float_backdrop.rs)
        float_backdrop::flush(&ctx);
        // Lights out (L): dim or blacken everything except the image
        panel_buttons::set_lights(self.lights);
        if self.lights > 0 {
            // library: the grid or its preview stays lit (library_ui.rs `grid_center`), elsewhere the photo
            let keep = if raster { self.lib.lights_keep.unwrap_or(central) } else { self.image_rect.map_or(central, |r| r.intersect(central)) };
            let screen = ctx.content_rect();
            // 1.7: black in every theme (`--lights-dim`, `--lights-off`); the lights switch stays above it
            let shade = if self.lights == 1 { lr::LIGHTS_DIM() } else { lr::LIGHTS_OFF() };
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("lights-out"));
            let p = ctx.layer_painter(layer);
            for r in [
                egui::Rect::from_min_max(screen.min, egui::pos2(screen.max.x, keep.min.y)),
                egui::Rect::from_min_max(egui::pos2(screen.min.x, keep.max.y), screen.max),
                egui::Rect::from_min_max(egui::pos2(screen.min.x, keep.min.y), egui::pos2(keep.min.x, keep.max.y)),
                egui::Rect::from_min_max(egui::pos2(keep.max.x, keep.min.y), egui::pos2(screen.max.x, keep.max.y)),
            ] {
                p.rect_filled(r, 0.0, shade);
            }
            // overlays on the photo that are no image information (floating fields, mini equalizer) fade out
            // themselves with the lights dimmed or off (sections::api floating fields, tone_eq_ui::mini)
        }
        // pale way-back button in the corner while the top bar is hidden or the lights are dimmed
        self.way_back_button(&ctx);
        let sheet_area = self.darkroom.column_rects.iter().flatten().chain(self.darkroom.handle_rect.iter()).fold(central, |a, b| a.union(*b));
        self.darkroom_contact_draw(&ctx, sheet_area);
        self.darkroom_drawer(&ctx);
        self.darkroom_card(&ctx);
        self.darkroom_light_points(&ctx);
        self.darkroom_scan_update();
        self.darkroom_lut_dialog(&ctx);
        self.darkroom_recipes_window(&ctx);
        let copy_source = self.copy_from.and_then(|i| self.entries.get(i)).map(|e| &e.settings).or(self.settings());
        let copy_warning = copy_source.and_then(rawdev::film_profiles::missing);
        self.settings_group_frame(&ctx);
        self.photo_copy_frame(&ctx);
        if self.copy_dialog && paste::dialog(&ctx, &mut self.copy_dialog, &mut self.copy_groups, copy_warning.as_deref()) {
            let from = self.copy_from.or(self.current.as_ref().map(|c| c.index));
            history::copied_from(from.and_then(|i| self.entries.get(i)).map(|e| e.name.clone()));
            self.clipboard = self.copy_from.take().and_then(|i| self.entries.get(i)).map(|e| e.settings.clone()).or_else(|| self.settings().cloned());
            self.status = self.clipboard.as_ref().and_then(rawdev::film_profiles::missing).map_or_else(|| crate::tr("Einstellungen kopiert – ⌘⇧V fügt sie ein").into(), |w| crate::trf!("Kopiert – {w}", w = w));
        }
        if self.camf.open {
            let name = self.camf.index.and_then(|i| self.entries.get(i)).map(|e| e.name.clone()).unwrap_or_default();
            self.camf.show(&ctx, &name);
        }
        let mut open = self.show_shortcuts;
        shortcuts::window(&ctx, &mut open);
        self.show_shortcuts = open;
        // "HDR zusammenfügen …": dialog, finished previews and results of the merge jobs (hdr_ui.rs)
        self.hdr_step(&ctx);
        if self.confirm_delete {
            self.delete_dialog(&ctx);
        } else {
            self.delete_info = None;
        }
        self.drop_rough_views_once();
        preview_repair::maybe_start(&self.lib);
        edited_thumbs::tick(&self.lib);
        if let Some(e) = raw::lensfun::take_load_error() {
            engine::log(&format!("lensfun: downloaded database unusable, using the built-in one: {e}"));
            self.status = crate::tr("Geladene lensfun-Daten fehlerhaft, mitgelieferte in Verwendung").to_string();
        }
        lens_matching::maybe_start(&self.lib);
        sigma_refresh::maybe_start(&self.lib);
        sigma_refresh::maybe_start_learned(&self.lib);
        camera_looks_ui::test_hook(|| self.lib.learn_candidates());
        camera_looks_ui::auto_learn();
        camera_looks_ui::show(&ctx);
        info_fields_window::show(&ctx);
        stack::test_helper();
        crash_log::test_panic(&ctx);
        crash_log::test_gpu_failures(&ctx);
        surface_recovery::test_surface_status(&ctx);
        crash_log::check_device_lost();
        graphics_api::frame_drawn();
        bug_report::frame(&ctx);
        perf_report::frame(&ctx);
        if stack::reload_needed() {
            self.lib.discard_all_textures();
        }
        // the library is re-read in the background: then open the current photo afresh (new paths/states)
        if self.reset_after_reload && !self.lib.reloading() {
            self.reset_after_reload = false;
            self.current = None;
            self.cache.clear();
            self.sync_source(true);
        }

        self.auto_sync_test_hook(&ctx);
        self.track_history(&ctx);
        self.history_test_hook();
        let now = ui.input(|i| i.time);
        self.schedule(now);
        if self.spp_due.is_some() || self.prefetch_due.is_some() || self.browse.open_due.is_some() || self.browse.full_due.is_some() || !matches!(self.refine, Refine::None) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        // Test mode: move to the next image automatically every N seconds (GRAINEO_AUTOTEST=seconds)
        if let Some(secs) = engine::env::var("GRAINEO_AUTOTEST").ok().and_then(|v| v.parse::<f64>().ok()) {
            if let Some(c) = self.current.as_ref().map(|c| c.index) {
                if self.loading.is_none() && !self.rendering && now - self.view_changed_at > secs && c + 1 < self.entries.len() {
                    self.view_changed_at = now;
                    self.select(c + 1, false);
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        let v = self.video_view.take();
        if let Some(frame) = frame {
            self.video.draw(frame, &ctx, v);
        }
        section_fuzz::observe(self, &ctx); // Test hook: GRAINEO_SECTION_FUZZ (what is on screen, end of the frame)
    }

    /// ⌘Q, Dock and closing the window: save, wait for pending library writes (window and ⌘Q show the wait before,
    /// see [`quit::hold_close`]; from the Dock up to [`quit::WRITES`]), then end within [`quit::LIMIT`] (with pending
    /// writes [`quit::WRITES_LIMIT`]) even if something hangs (see `quit.rs`).
    /// End of the program (eframe's `on_exit`).
    pub(crate) fn exit_ui(&mut self) {
        let t = sysdirs::clock::Instant::now();
        log("quit: start");
        // an orderly end: the start marker of this session goes (see gpu_guard)
        gpu_guard::at_quit();
        quit::start_guard();
        quit::test_hang();
        self.save_current();
        // a running import notes that graineo quits and goes on at the next start (it does not wait for its file)
        self.lib.import_quit();
        quit::ON_EXIT_WAITING.store(true, std::sync::atomic::Ordering::SeqCst);
        let written = quit::wait_until(quit::WRITES.saturating_sub(t.elapsed()), || self.lib.writes_finished() && !library::store::saving() && !subject_ui::storing());
        quit::ON_EXIT_WAITING.store(false, std::sync::atomic::Ordering::SeqCst);
        log(&format!("quit: saved after {} ms{}", t.elapsed().as_millis(), if written { "" } else { ", library writes still pending" }));
    }
}

impl App {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        // 1.7 top bar (40 pt, no surface of its own): logo, name, Import and Export on the left; the module tabs
        // centred in the window; the switches for side panels, full screen and lights on the right (left of them the
        // mark "Ohne Grafikkarte" while there is no graphics card, see graphics_api::badge). The left side is
        // clipped before the tabs in a narrow window instead of overlapping them.
        let full = ui.max_rect();
        // the tabs centred in the window; in a narrow window (a large UI size, long words in French) they move right
        // as far as the left group (logo, Import, Export, activity) needs, never under the switches on the right
        // widths of the last frame: tabs, the left group as narrow as it gets (logo only), the right group
        let widths_id = egui::Id::new("top-bar-widths");
        let [tabs_w, left_w, right_w]: [f32; 3] = ui.ctx().data(|d| d.get_temp(widths_id)).unwrap_or([0.0; 3]);
        let left_min = 16.0 + left_w.min(16.0 + 12.0 + 16.0 + 2.0 * (lr::HEADER_ICON_BUTTON + 6.0) + 12.0 + 28.0) + 16.0;
        let right_min = 8.0 + right_w + 16.0;
        let centre = ui.ctx().content_rect().center().x;
        let centre_x = centre.max(full.left() + left_min + tabs_w / 2.0).min((full.right() - right_min - tabs_w / 2.0).max(centre));
        let tabs = self.module_bar(ui, full, centre_x);
        let right_rect = egui::Rect::from_min_max(egui::pos2(tabs.right() + 16.0, full.top()), egui::pos2(full.right() - 8.0, full.bottom()));
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(right_rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
        right.set_clip_rect(right_rect.intersect(ui.clip_rect()));
        self.panel_buttons(&mut right);
        let right_used = right.min_rect().width();
        let left_rect = egui::Rect::from_min_max(egui::pos2(full.left() + 16.0, full.top()), egui::pos2(tabs.left() - 16.0, full.bottom()));
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(left_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        left.set_clip_rect(left_rect.intersect(ui.clip_rect()));
        {
            let ui = &mut left;
            ui.spacing_mut().item_spacing.x = 12.0;
            // Windows, Linux, web: the menu button left of the logo (no menu bar strip there)
            if menu::flyout_enabled() && self.menu.is_some() {
                menu::menu_button(ui);
            }
            // a narrow window (large UI size, small screen): the logo without its name, so Import, Export and the
            // activity symbol keep their place before the module tabs
            let name = brand::Brand::name_width(ui);
            let tools = 2.0 * (lr::HEADER_ICON_BUTTON + 6.0) + 12.0 + 28.0;
            let room = ui.available_width();
            let with_logo = room >= 16.0 + 16.0 + tools;
            self.brand.header(ui, with_logo, room >= 16.0 + 12.0 + name + 16.0 + tools);
            if with_logo {
                ui.add_space(16.0);
            }
            self.import_export_buttons(ui);
            // one status for all work (running, done, failed), right after Import/Export (fixed width, empty when idle)
            self.activity_status(ui);
            // opened from the people view: the way back to it, at a fixed place (also Esc, G, double click)
            if !self.in_grid() && self.lib.people_pending() {
                let b = ui.button(crate::tr("← Personen"));
                lr::tip_key(ui, &b, "Zurück zu Personen: dieselbe Person, dasselbe Gesicht", "grid_esc");
                if b.clicked() {
                    self.to_grid();
                }
            }
            // active colour proof or gamut warning: short note (no explanation, no gold; the ?-card is in the settings)
            if let Some(note) = proof::note() {
                ui.label(egui::RichText::new(note).color(lr::TEXT()));
            }
            // no file or folder name here: the filmstrip header and the info box already show it
        }
        let widths = [tabs.width(), left.min_rect().width(), right_used];
        if widths.iter().zip([tabs_w, left_w, right_w]).any(|(a, b)| (a - b).abs() > 0.5) {
            ui.ctx().data_mut(|d| d.insert_temp(widths_id, widths));
        }
        ui.allocate_rect(full, egui::Sense::hover());
    }

    /// Import and Export as borderless icon buttons of the top bar (they replace the text buttons at the bottom of the
    /// left panel): the same actions, the same locks with their reasons as tooltips.
    fn import_export_buttons(&mut self, ui: &mut egui::Ui) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // viewing a backup: importing is refused there, so the button is disabled, with the reason
            // without the catalogue (`library::db::CATALOG`) there is nothing to import into: no button
            if library::db::CATALOG {
                let can_import = library::backup_view::active().is_none();
                let r = lr::ghost_icon_button(ui, lr::Icon::TrayArrowDown, lr::HEADER_ICON_BUTTON, 20.0, false, can_import);
                if can_import {
                    lr::tip_key(ui, &r, "Importieren …", "import");
                } else {
                    lr::hover_tip(ui, &r, crate::tr("Gesperrt, solange du eine Sicherung ansiehst – erst zurück zur Bibliothek"));
                }
                if can_import && r.clicked() {
                    let ctx = ui.ctx().clone();
                    self.lib.open_import(&ctx);
                }
            }
            // nothing to export in an empty library: disabled, with the reason
            let can_export = self.lib.has_rows() || !self.entries.is_empty();
            let r = lr::ghost_icon_button(ui, lr::Icon::Export, lr::HEADER_ICON_BUTTON, 20.0, false, can_export);
            if can_export {
                lr::tip_key(ui, &r, "Exportieren …", "export");
            } else {
                lr::hover_tip(ui, &r, crate::tr("Noch keine Fotos zum Exportieren"));
            }
            if can_export && r.clicked() {
                self.open_export();
            }
        });
    }

    /// Left column: navigator and presets.
    fn left_panel_lists(&mut self, ui: &mut egui::Ui) {
        let mut apply: Option<Settings> = None;
        let mut delete: Option<usize> = None;
        let cur = self.settings().cloned();
        // ↑/↓ moves to the previous/next preset after one has been clicked
        let all: Vec<(String, presets::Preset)> = presets::presets_library()
            .into_iter()
            .flat_map(|c| c.presets.into_iter().map(move |p| (format!("{}/{}", c.name, p.name), p)))
            .chain(self.presets.iter().filter(|p| p.scope != presets::Scope::Film).map(|p| (format!("Eigene/{}", p.name), p.clone())))
            .collect();
        let typing = ui.ctx().egui_wants_keyboard_input() || tone_eq_ui::keyboard_focus(ui.ctx()) || crate::detail_graph::keyboard_focus(ui.ctx());
        let mut moved = false;
        if let (Some(key), false, false) = (self.preset_cursor.clone(), typing, self.grid) {
            let (up, down) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown)));
            if up || down {
                // only as long as the image still carries exactly this preset (afterwards changed by hand)
                let still = |pos: usize| cur.as_ref().is_some_and(|c| all[pos].1.apply(c) == *c);
                if let Some(pos) = all.iter().position(|(k, _)| *k == key).filter(|&p| still(p)) {
                    let next = if down { (pos + 1).min(all.len() - 1) } else { pos.saturating_sub(1) };
                    if next != pos {
                        if let Some(c) = &cur {
                            apply = Some(all[next].1.apply(c));
                            if let Some(i) = self.current.as_ref().map(|c| c.index) {
                                history::hint(i, history::Hint::preset(&all[next].1.name));
                            }
                        }
                        self.preset_cursor = Some(all[next].0.clone());
                        moved = true;
                    }
                }
            }
        }
        let mut clicked_key: Option<String> = None;
        let sigma = self.current.as_ref().is_some_and(|c| c.loaded.facts.is_none());
        self.update_preset_previews(ui.ctx(), sigma);
        // all presets of the library in fixed order (index = Quelle::Mitgeliefert), without film looks
        let lib: Vec<(&'static str, presets::Preset)> = presets::presets_library().into_iter().flat_map(|c| { let n = c.name; c.presets.into_iter().map(move |p| (n, p)) }).collect();
        let mut delete_own: Option<usize> = None;
        // Hovering a preset: effect immediately in the large image or in the grid cell of the selected photo
        let mut hovered_recipe: Option<darkroom_recipes::Source> = None;
        // Preset the image currently carries (for highlighting in the grid)
        let active: Option<darkroom_recipes::Source> = cur.as_ref().and_then(|c| {
            let neutral = |p: &presets::Preset| p.scope == presets::Scope::Toning && p.settings.grade_shadows[1] == 0.0 && p.settings.grade_highlights[1] == 0.0 && p.settings.grade_midtones[1] == 0.0;
            lib.iter().position(|(_, p)| !neutral(p) && p.apply(c) == *c).map(darkroom_recipes::Source::BuiltIn)
                .or_else(|| self.presets.iter().position(|p| p.scope != presets::Scope::Film && p.apply(c) == *c).map(darkroom_recipes::Source::Own))
        });
        crate::sections::Section::new("Vorgaben").show(ui, |ui| {
            let mut selected: Option<darkroom_recipes::Source> = None;
            let mut groups: Vec<&'static str> = Vec::new();
            for (n, _) in &lib {
                if !groups.contains(n) { groups.push(*n); }
            }
            for (gi, name) in groups.iter().enumerate() {
                let sigma_only = *name == "Foveon-Spezial";
                if sigma_only && !sigma { continue; }
                let count = lib.iter().filter(|(n, _)| n == name).count();
                lr::subsection(ui, name, count, true, |ui| {
                    if let Some((q, _)) = recipe_grid::raster(ui, &self.preset_images, &|e| e.group as usize == gi, active, 105.0, false, &mut hovered_recipe) {
                        selected = Some(q);
                    }
                });
            }
            let own_count = self.presets.iter().filter(|p| p.scope != presets::Scope::Film).count();
            lr::subsection(ui, "Eigene", own_count, true, |ui| {
                if own_count == 0 {
                    ui.label(egui::RichText::new(crate::tr("Noch keine – unten benennen und mit + speichern.")).small().color(lr::TEXT_DIM()));
                } else if let Some((q, _)) = recipe_grid::raster(ui, &self.preset_images, &|e| e.group == 99, active, 105.0, false, &mut hovered_recipe) {
                    selected = Some(q);
                }
                if let Some(darkroom_recipes::Source::Own(i)) = active {
                    if ui.button(crate::tr("VORGABE LÖSCHEN")).clicked() {
                        delete_own = Some(i);
                    }
                }
            });
            ui.horizontal(|ui| {
                let edit = crate::lr::edit_field(ui, egui::TextEdit::singleline(&mut self.new_preset_name).hint_text(crate::tr("Neue Vorgabe …")).desired_width(ui.available_width() - 40.0));
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let can = !self.new_preset_name.trim().is_empty() && self.current.is_some();
                let plus = ui.add_enabled(can, egui::Button::new("+"));
                lr::hover_tip(ui, &plus, crate::tr("Aktuelle Einstellungen als Vorgabe speichern (↩)"));
                if plus.clicked() || (can && enter) {
                    if let Some(s) = self.settings().cloned() {
                        self.presets.push(presets::Preset {
                            name: self.new_preset_name.trim().to_string(),
                            settings: presets::own_preset_settings(Settings { view: View::Developed, ..s }),
                            scope: presets::Scope::Look,
                            hint: crate::tr("Eigene Vorgabe").into(),
                        });
                        presets::save(&self.presets);
                        self.new_preset_name.clear();
                    }
                }
            });
            // a click applies the preset
            if let (Some(q), Some(c)) = (selected, cur.as_ref()) {
                let (key, preset) = match q {
                    darkroom_recipes::Source::BuiltIn(i) => lib.get(i).map(|(n, p)| (format!("{}/{}", n, p.name), p.clone())),
                    darkroom_recipes::Source::Own(i) => self.presets.get(i).map(|p| (format!("Eigene/{}", p.name), p.clone())),
                }.unzip();
                if let (Some(key), Some(p)) = (key, preset) {
                    apply = Some(p.apply(c));
                    clicked_key = Some(key);
                    if let Some(i) = self.current.as_ref().map(|c| c.index) {
                        history::hint(i, history::Hint::preset(&p.name));
                    }
                }
            }
        });
        let hovered: Option<Settings> = match (hovered_recipe, cur.as_ref()) {
            (Some(darkroom_recipes::Source::BuiltIn(i)), Some(c)) => lib.get(i).map(|(_, p)| p.apply(c)),
            (Some(darkroom_recipes::Source::Own(i)), Some(c)) => self.presets.get(i).map(|p| p.apply(c)),
            // a step hovered in the list "Verlauf" (last frame): its state as the preview
            _ => self.history.take_hover(),
        };
        if let Some(i) = delete_own {
            delete = Some(i);
        }
        // Request a preview as soon as another preset is hovered (never from a fast preview too rough to be shown)
        let hovered = hovered.filter(|h| !self.derived_waits(h));
        match hovered {
            Some(h) => {
                if self.hover_preset.as_ref() != Some(&h) {
                    if let Some(c) = &self.current {
                        self.worker.send(Job::HoverRender { index: c.index, id: c.loaded.previews.doc, stand: c.loaded.previews.stand, settings: h.clone(), supersede: true });
                    }
                    self.hover_preset = Some(h);
                }
            }
            None => {
                // If a film is being hovered (section "Film"), the preview belongs there
                if !self.film_hover {
                    self.hover_preset = None;
                }
            }
        }
        if let Some(k) = clicked_key {
            self.preset_cursor = Some(k);
        }
        if let Some(i) = delete {
            self.delete_own_preset(i);
        }
        if let (Some(s), Some(i)) = (apply, self.current.as_ref().map(|c| c.index)) {
            self.entries[i].settings = s;
            self.hover_preset = None;
        }
    }

    /// The collapsed filmstrip: its header alone (same height and layout, ⌃ in the place of ⌄), so toggling only
    /// shows or hides the thumbnails.
    fn filmstrip_collapsed(&mut self, ui: &mut egui::Ui) {
        let library = self.tab == Tab::Library;
        let n = self.entries.len();
        let sel = self.selection();
        let active = if library {
            self.lib.active_image().map(|b| self.lib.tile_for(b)).and_then(|b| self.entries.iter().position(|e| e.image == b))
        } else {
            self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable)
        };
        self.filmstrip_header(ui, library, n, &sel, active, true);
    }

    /// Header row of the filmstrip (source, count, selection, active photo; collapse, filter, series, info on the
    /// right). `collapsed`: the strip is folded away and this row alone stays, with ⌃ where ⌄ was.
    fn filmstrip_header(&mut self, ui: &mut egui::Ui, library: bool, n: usize, sel: &[usize], active: Option<usize>, collapsed: bool) {
        // Header: one compact row of fixed height (source, count, selection, active photo; filter on the right)
        let header_w = ui.available_width();
        ui.allocate_ui_with_layout(egui::vec2(header_w, filmstrip_layout::HEADER_H), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_min_size(egui::vec2(header_w, filmstrip_layout::HEADER_H));
            ui.set_max_height(filmstrip_layout::HEADER_H);
            // Filmstrip filter (on the right, with a funnel – unlike the flag below the
            // image, which changes the photo itself); the same filter as in the library
            ui.spacing_mut().item_spacing.x = 6.0;
            // 1.7: the filmstrip's own collapse button at the right end (the bottom edge strip brings it back)
            // collapsed (the header alone stays) the same place holds the way back
            let (icon, tip) = if collapsed { (lr::Icon::CaretUp, "Filmstreifen ausklappen") } else { (lr::Icon::CaretDown, "Filmstreifen einklappen") };
            let r = lr::ghost_icon_button(ui, icon, filmstrip_layout::HEADER_H.min(lr::ICON_BUTTON), lr::CHEVRON_GLYPH, false, true);
            lr::tip_key(ui, &r, tip, "f6");
            if r.clicked() {
                self.show_filmstrip = collapsed;
            }
            // 1.9.0: the funnel is a button (field with sort and filters above the strip, strip_filter.rs), left of it
            // the label and stars shortcuts and the three flag cells – all write the library's one filter state
            if let Some(strip_filter::Action::MoreInLibrary) = strip_filter::funnel(ui, &mut self.lib, filmstrip_layout::HEADER_H) {
                self.tab = Tab::Library;
                self.lib.open_filter_columns();
            }
            strip_filter::shortcuts(ui, &mut self.lib, filmstrip_layout::HEADER_H - 2.0);
            let f = self.lib.flag_filter();
            let cells = [
                (lr::Cell::Flag(1), f & 1 != 0, "Filter: markierte zeigen"),
                (lr::Cell::Flag(0), f & 2 != 0, "Filter: unmarkierte zeigen"),
                (lr::Cell::Flag(-1), f & 4 != 0, "Filter: abgelehnte zeigen"),
            ];
            if let Some(k) = lr::cell_group_sized(ui, "streifen-filter", &cells, 26.0, filmstrip_layout::HEADER_H - 2.0).0 {
                self.lib.toggle_flag_filter(k);
            }
            // expand / collapse all series (⇧S), the same button as above the grid (library_series.rs)
            if library_ui::series_all_button(ui, self.lib.series_all(), 26.0, filmstrip_layout::HEADER_H - 2.0) {
                self.lib.series_all_click();
            }
            if strip_marks::header_button(ui, self.strip_info, filmstrip_layout::HEADER_H - 2.0) {
                self.toggle_strip_info();
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().button_padding.y = 1.0;
                self.strip_header_left(ui, library, n, sel);
                if let Some(e) = active.and_then(|a| self.entries.get(a)) {
                    ui.add(egui::Label::new(egui::RichText::new(format!("/ {}", e.name)).small().color(lr::TEXT_DIM())).truncate());
                }
            });
        });
    }

    /// Switch "Infos im Filmstreifen" (header button, ⌥⌘I): marks on the thumbnails, remembered.
    pub(crate) fn toggle_strip_info(&mut self) {
        self.strip_info = !self.strip_info;
        strip_marks::remember(self.strip_info);
    }

    /// Left part of the filmstrip header: source, count, delete rejected, selection.
    fn strip_header_left(&mut self, ui: &mut egui::Ui, library: bool, n: usize, sel: &[usize]) {
        // The "Nicht in der Bibliothek" overview has folders, not photos of the list
        // a series compared as a whole: the strip holds only its members, its header says so ("Reihe · 8 Bilder")
        let title = self.compare_shown().then(|| self.lib.compare_series_word()).flatten().map_or_else(|| self.lib.source_title(), str::to_string);
        if let Some(t) = self.lib.not_in_catalog_strip() {
            ui.add(egui::Label::new(egui::RichText::new(t).small()).truncate());
        } else {
            // active filters stay visible in every module ("0 von 64 · Filter: Kamera ×"), not while a series is
            // compared as a whole (its members are shown whatever filters)
            let parts = if self.compare_shown() { Vec::new() } else { self.lib.filter_parts() };
            if filter_notice::strip_count(ui, &title, n, self.lib.source_total(), &parts, filmstrip_layout::HEADER_H) {
                self.lib.clear_filters();
            }
        }
        if let Some(t) = self.compare_strip_note() {
            ui.label(egui::RichText::new(t).small());
        } else if !library {
            let rejected = self.entries.iter().filter(|e| e.meta.flag == engine::meta::Flag::Reject).count();
            if rejected > 0 && n < 5000 && ui.small_button(crate::trf!("{rejected} abgelehnte löschen …", rejected = rejected)).clicked() {
                self.confirm_delete = true;
            }
            if sel.len() >= 2 && crate::lr::secondary_button_sized(ui, None, "Kontaktbogen …", 0.0, 20.0).clicked() {
                self.open_contact_print();
            }
            if sel.len() > 1 {
                ui.label(egui::RichText::new(crate::trf!("· {a} ausgewählt", a = sel.len())).small());
            }
        }
        // multiple selection: settings of the main photo onto the others (settings_group.rs), grid and Develop
        if sel.len() > 1 {
            let b = crate::lr::secondary_button_sized(ui, None, "Übertragen …", 0.0, 20.0);
            lr::tip_key(ui, &b, "Einstellungen vom Haupt-Foto auf die Auswahl übertragen", "sync_settings");
            if b.clicked() {
                self.open_transfer_dialog();
            }
            if !library && crate::lr::secondary_button_sized(ui, None, "Auswahl aufheben", 0.0, 20.0).clicked() {
                self.entries.iter_mut().for_each(|e| e.selected = false);
            }
        }
    }

    /// Filmstrip at the bottom: thumbnails with stars and flags, filter, selection, sync.
    /// Filmstrip: the visible list of the library (shared image source), the same in Library
    /// and Develop. Only the visible part is drawn; thumbnails come from the
    /// library's preview cache (edited images show their development).
    fn filmstrip(&mut self, ui: &mut egui::Ui) {
        let library = self.tab == Tab::Library;
        let n = self.entries.len();
        let sel = self.selection();
        let active = if library {
            // the active photo hidden in a collapsed stack: the stack's cell stands for it
            self.lib.active_image().map(|b| self.lib.tile_for(b)).and_then(|b| self.entries.iter().position(|e| e.image == b))
        } else {
            self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable)
        };
        self.filmstrip_header(ui, library, n, &sel, active, false);
        ui.add_space(2.0);
        let (cmd, shift) = { let m = click_mods::at_press(ui.ctx()); (m.command, m.shift) };
        let mut clicked: Option<usize> = None;
        // Cells as wide as the photo, their height from the filmstrip height; below a certain height only the photos
        // (no stars row). Positions as prefix sums, rebuilt only when the list or the height changes.
        let cells_h = (ui.available_height() - filmstrip_layout::SCROLLBAR).max(1.0);
        let key = (self.source_version, n, cells_h.to_bits(), self.strip_info);
        if self.strip_layout.as_ref().is_none_or(|(k, _)| *k != key) {
            let layout = filmstrip_layout::Layout::with_info(self.entries.iter().map(|e| e.aspect), cells_h, self.strip_info);
            self.strip_layout = Some((key, layout));
        }
        let Some((_, layout)) = self.strip_layout.take() else { return };
        let (thumb_h, meta_h) = (layout.thumb_h, layout.meta_h);
        // Mouse wheel over the filmstrip scrolls horizontally (trackpad swiping works anyway)
        let wheel = if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            ui.input_mut(|i| {
                let d = i.smooth_scroll_delta;
                if d.y != 0.0 && d.x.abs() < d.y.abs() {
                    i.smooth_scroll_delta = egui::Vec2::ZERO;
                    d.y
                } else {
                    0.0
                }
            })
        } else {
            0.0
        };
        let view_w = ui.available_width();
        let mut offset = self.strip_scroll;
        if wheel != 0.0 {
            offset = (offset - wheel).clamp(0.0, (layout.total() - view_w).max(0.0));
        }
        // Source changed (e.g. "All photos"): go to the start without scrolling, instead of jumping to the active
        // photo, which sits somewhere in the middle of the new list. Only when a photo is explicitly
        // to be shown (Show in folder) does it still jump to the photo.
        let mut jumped = false;
        if library && self.strip_source != self.lib.source_nr {
            self.strip_source = self.lib.source_nr;
            if !self.lib.open_to_active() {
                offset = 0.0;
                jumped = true;
                self.strip_active = active.map(|a| self.entries[a].image);
            }
        }
        // keep the active image in view (after switching), centred, never past the end of the strip; also after
        // a change of view (library ↔ Develop) or a new list, where the same photo can sit elsewhere
        let moved = filmstrip_layout::view_or_list_changed(ui.ctx(), library, self.source_version);
        // a stack opened or closed (double click, number, S, ⇧S, ↩, ⌥←/→): the stack stays where it stood in the
        // visible strip instead of the active photo being centred
        if moved && self.lib.take_strip_keep() {
            if let Some(a) = active {
                let image = self.entries[a].image;
                let key = self.lib.stack_key(image);
                let in_group = |b: i64| if key.is_some() { self.lib.stack_key(b) == key } else { b == image };
                let before = self.strip_seen.iter().filter(|(b, _)| in_group(*b)).map(|(_, x)| *x).reduce(f32::min);
                let now = self.entries.iter().position(|e| in_group(e.image));
                if let (Some(x), Some(i)) = (before, now) {
                    offset = filmstrip_layout::keep_at(&layout, i, x, view_w);
                    self.strip_active = Some(image);
                    jumped = true;
                }
            }
        }
        if let Some(a) = active {
            let image = self.entries[a].image;
            if self.strip_active != Some(image) || moved && !jumped {
                self.strip_active = Some(image);
                offset = layout.bring_into_view(a, offset, view_w);
                jumped = true;
            }
        }
        // comparing: after a new list (a series opened in the strip) the compared photos come into view together,
        // the middle one centred (QA: the 7th of seven was cut off at the edge)
        let images = if self.compare_shown() { self.lib.compare.as_ref().map(|c| c.images.clone()).unwrap_or_default() } else { Vec::new() };
        let compared_key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&images, self.source_version, n).hash(&mut h);
            h.finish()
        };
        if !images.is_empty() && compared_key != self.strip_compared {
            self.strip_compared = compared_key;
            let at: Vec<usize> = self.entries.iter().enumerate().filter(|(_, e)| images.contains(&e.image)).map(|(i, _)| i).collect();
            if let (Some(&a), Some(&b)) = (at.first(), at.last()) {
                let (left, right) = (layout.x(a), layout.x(b) + layout.width(b));
                if left < offset || right > offset + view_w {
                    // centre the span (when it is wider than the strip, its start stays in view)
                    let max = (layout.total() - view_w).max(0.0);
                    offset = ((left + right - view_w) / 2.0).min(left).clamp(0.0, max);
                    jumped = true;
                }
            }
        }
        // ⇧+arrow: the moving end of the selection stays in view
        if let Some(h) = self.strip_follow.take() {
            offset = layout.bring_into_view(h, offset, view_w);
            jumped = true;
        }
        // A jump goes exactly there: the scroll area keeps a coasting speed and the scroll range of the
        // last frame; a target past that old range (the list grew, e.g. from the library to Develop) was taken as
        // over-scrolling and sprang back slowly to the old end instead of to the photo. Fresh state, then the offset.
        if jumped {
            filmstrip_layout::forget_scroll_motion(ui.ctx());
        }
        let area = egui::ScrollArea::horizontal().id_salt(filmstrip_layout::AREA).auto_shrink([false; 2]).horizontal_scroll_offset(offset);
        let mut wanted: Vec<i64> = Vec::new();
        let mut context: Option<(usize, crate::library_ui::Menu)> = None;
        let mut quick_click: Option<usize> = None;
        let mut number_click: Option<i64> = None;
        let mut double: Option<usize> = None;
        let mut seen: Vec<(i64, f32)> = Vec::new();
        let mut number_hit = false;
        let mut menu_toggle: Option<i64> = None;
        // cells whose shape the first thumbnail corrects (unknown or rotated dimensions, crop): once per photo
        let mut checked: Vec<usize> = Vec::new();
        let mut learned: Vec<(usize, f32)> = Vec::new();
        let pad = filmstrip_layout::PAD;
        // with a multiple selection the unselected thumbnails recede a little (three steps: active, selected, receding)
        // while comparing in the library the strip shows the grid's selection (it is the comparison's source)
        let lib_sel: std::collections::HashSet<i64> = if library && self.compare_shown() { self.lib.target_images().into_iter().collect() } else { Default::default() };
        // the selection the strip head counts ("75 ausgewählt": the grid's selection, ⌘A, ⌘/⇧-clicks in the strip)
        let sel_set: std::collections::HashSet<usize> = sel.iter().copied().collect();
        let is_picked = |i: usize, e: &Entry| e.selected || lib_sel.contains(&e.image) || sel_set.contains(&i);
        let multi = self.entries.iter().enumerate().filter(|(i, e)| is_picked(*i, e)).count() >= 2;
        // the strip keeps its own band below the cells for the bar (filmstrip_layout::SCROLLBAR), no extra one
        ui.spacing_mut().scroll.floating_allocated_width = 0.0;
        // position display: a very faint track shows the whole strip, the handle (a little more visible than in lists,
        // since the band is only a few points high) the visible part; thin, widens under the pointer, no gold
        {
            let s = &mut ui.spacing_mut().scroll;
            s.floating_width = 3.0;
            s.dormant_background_opacity = 0.07;
            s.active_background_opacity = 0.10;
            s.interact_background_opacity = 0.14;
            s.dormant_handle_opacity = 0.40;
            s.active_handle_opacity = 0.55;
            s.interact_handle_opacity = 0.70;
        }
        let strip = area.show_viewport(ui, |ui, vp| {
            let h = ui.available_height();
            ui.set_min_size(egui::vec2(layout.total(), h));
            let origin = ui.min_rect().min;
            let cell_h = thumb_h + 2.0 * pad + meta_h;
            for i in layout.visible(vp.min.x, vp.max.x) {
                let r = egui::Rect::from_min_size(origin + egui::vec2(layout.x(i), 0.0), egui::vec2(layout.width(i), cell_h));
                let resp = ui.interact(r, ui.scope_id().with(("strip", i)), egui::Sense::click_and_drag());
                let e = &self.entries[i];
                seen.push((e.image, layout.x(i) - vp.min.x));
                let is_active = active == Some(i);
                let picked = is_picked(i, e);
                // three steps as in the grid cells: the active photo on ICON_BTN_ON with a strong ring, the other
                // selected photos on HOVER_FILL with a thin ring, the pointer over an unselected one a fainter ground
                // (`strip_cell_fill`); the ring keeps a gap to the photo, so it does not merge with the picture
                let fill = strip_cell_fill(is_active, picked && (multi || !is_active), resp.hovered());
                let recede = multi && !is_active && !picked && !resp.hovered();
                ui.painter().rect_filled(r, 0.0, fill);
                if is_active {
                    ui.painter().rect_stroke(r.expand(1.0), 0.0, egui::Stroke::new(1.5, crate::lr::TEXT_STRONG()), egui::StrokeKind::Inside);
                } else if picked {
                    ui.painter().rect_stroke(r, 0.0, egui::Stroke::new(1.0, crate::lr::STRIP_PICKED_RING()), egui::StrokeKind::Inside);
                    if self.strip_ext.is_some_and(|(anchor, head)| active == Some(anchor) && head == i) {
                        ui.painter().line_segment([r.left_bottom() + egui::vec2(3.0, -2.0), r.right_bottom() + egui::vec2(-3.0, -2.0)], egui::Stroke::new(2.0, crate::lr::gray(0xb0)));
                    }
                }
                let img_area = egui::Rect::from_min_size(r.min + egui::vec2(pad, pad), egui::vec2(r.width() - 2.0 * pad, thumb_h));
                let tex = e.thumb.clone().or_else(|| self.lib.thumbnail(e.file));
                let e = &self.entries[i];
                match tex {
                    Some(t) => {
                        // fitted into the cell (a crop can differ from the library's dimensions)
                        // a photo just turned shows the turn at once, until its re-rendered thumbnail arrives
                        let quarters = self.lib.turned.quarters(e.image);
                        let sz = library_turn::turned_size(t.size_vec2(), quarters);
                        if !e.aspect_checked && sz.x > 0.0 && sz.y > 0.0 {
                            checked.push(i);
                            // small differences come from rounding of the thumbnail size
                            if (sz.x / sz.y / e.aspect - 1.0).abs() > 0.03 {
                                learned.push((i, sz.x / sz.y));
                            }
                        }
                        let k = (img_area.width() / sz.x).min(img_area.height() / sz.y);
                        let ir = egui::Rect::from_center_size(img_area.center(), sz * k);
                        // rejected photos dimmed (translucent), as in the library
                        let tint = if e.meta.flag == engine::meta::Flag::Reject {
                            Color32::WHITE.gamma_multiply(if recede { 0.25 } else { 0.3 })
                        } else if e.state == 1 || e.state == 2 {
                            Color32::from_gray(if recede { 90 } else { 110 })
                        } else if recede {
                            Color32::from_gray(210)
                        } else {
                            Color32::WHITE
                        };
                        library_turn::paint_image(ui.painter(), t.id(), ir, quarters, tint);
                        // colour label: always a thin line below the photo (strip_marks.rs)
                        strip_marks::paint_label(ui.painter(), ir, e.meta.label);
                        // merged photo (HDR): the same mark as in the grid
                        if e.state as i64 == library::merge::STATUS_VIRTUAL && thumb_h >= 40.0 {
                            hdr_live::paint_mark(ui.painter(), ir);
                        }
                        // RAW+JPEG pair: its badge as in the grid (opened and switched there, library_pair_view.rs); a
                        // narrow cell with a series number keeps that corner for the number
                        let room = ir.width() >= 72.0 || self.lib.strip_mark(e.image).is_none();
                        if let Some(m) = self.lib.pair_mark(e.image).filter(|_| thumb_h >= 40.0 && room) {
                            library_ui::paint_pair_badge(ui.painter(), ir, m, false);
                        }
                        // a viewed folder: the library mark of a photo that is in the library, as in the grid
                        if thumb_h >= 40.0 && self.lib.in_library_mark(e.image) {
                            let m = library_ui::view_folder_library::paint_library_mark(ui.painter(), ir);
                            let tip = ui.interact(m, egui::Id::new(("streifen-bibliothek", e.image)), egui::Sense::hover());
                            lr::hover_tip(ui, &tip, library_ui::view_folder_library::mark_tip());
                        }
                        if resp.hovered() {
                            let m = strip_marks::Marks { rating: e.meta.rating, flag: e.meta.flag.as_i8(), label: e.meta.label, quick: self.lib.in_quick(e.image) };
                            let tip = strip_marks::tip(&e.name, m);
                            match library_ui::virtual_note(e.file, e.state as i64) {
                                Some(note) => lr::hover_tip(ui, &resp, &format!("{tip} · {note}")),
                                None => lr::hover_tip(ui, &resp, &tip),
                            }
                        }
                        // not loaded in this session: from the stored settings of the library (`edit_marks`)
                        let edited_film = if e.loaded { binning_ui::edited(&e.settings).then(|| e.settings.film.is_active()) } else { edit_marks::get(e.file, e.copy.as_deref()) };
                        let edited = thumb_h >= 64.0 && edited_film.is_some();
                        // the series number always sits at the same corner (3 pt from the cell edge); other marks in
                        // that corner (edited) stand above it
                        let strip_mark = if thumb_h >= 40.0 { self.lib.strip_mark(e.image) } else { None };
                        if edited {
                            let above = if strip_mark.is_some() { 21.0 } else { 0.0 };
                            lr::edit_badge_film(ui.painter(), ir.right_bottom() - egui::vec2(0.0, above), edited_film.unwrap_or(false));
                        }
                        // place in its series ("2/5"; collapsed "5"), as on the grid tile: in the comparison the members of
                        // the compared series stand open here, the number says which photo of the series it is
                        // From a cell height that leaves room for it the number is a button as on the grid tile (open /
                        // close; greyed with the reason while the comparison holds the series open); a click on it
                        // keeps the photo selected. Smaller cells only show it.
                        if thumb_h >= 40.0 {
                            if let Some(m) = strip_mark {
                                let button = thumb_h >= STRIP_NUMBER_BUTTON_H;
                                let corner = ir.right_bottom() - egui::vec2(3.0, 3.0);
                                let nr = library_ui::strip_number_rect(ui.painter(), corner, &m.text, button);
                                if button {
                                    // greyed: the click is taken all the same (it must not reach the cell and swap the
                                    // photo into a field of the comparison, QA 1.5.0-test.7)
                                    let nresp = ui.interact(nr, ui.scope_id().with(("strip-number", e.image)), egui::Sense::click());
                                    if nresp.clicked() || nresp.double_clicked() {
                                        number_hit = true;
                                    }
                                    library_ui::paint_strip_number(ui.painter(), nr, &m.text, m.usable && nresp.hovered(), !m.usable);
                                    lr::hover_tip(ui, &nresp, &m.tip);
                                    if m.usable && nresp.clicked() {
                                        number_click = Some(e.image);
                                    }
                                } else {
                                    library_ui::paint_strip_number(ui.painter(), nr, &m.text, false, false);
                                }
                            }
                        }
                        // quick collection: plaque at the top right, only when in it (hover offers an empty ring for adding);
                        // a click toggles it like the circle in the grid
                        // with the info bar the quick collection sits there instead (nothing twice)
                        if thumb_h >= 40.0 && !self.strip_info {
                            let inside = self.lib.in_quick(e.image);
                            let badge = ui.interact(lr::quick_badge_rect(ir), ui.scope_id().with(("strip-quick", e.image)), egui::Sense::click());
                            // a photo of a viewed folder: no ring to add (the quick collection cannot hold it), the reason on hover
                            let possible = self.lib.quick_possible(e.image);
                            if inside || (possible && (resp.hovered() || badge.hovered())) {
                                lr::quick_badge(ui.painter(), ir, inside, badge.hovered());
                            }
                            if possible {
                                lr::tip_key(ui, &badge, if inside { "Aus der Schnellsammlung entfernen" } else { "Zur Schnellsammlung hinzufügen" }, "quick");
                            } else {
                                lr::hover_tip(ui, &badge, crate::tr(library_ui::QUICK_REFUSED));
                            }
                            if badge.clicked() {
                                quick_click = Some(i);
                            }
                        }
                    }
                    None => {
                        wanted.push(e.image);
                        ui.painter().rect_filled(img_area, 0.0, crate::lr::gray(0x16));
                        ui.painter().text(img_area.center(), egui::Align2::CENTER_CENTER, &e.format, egui::FontId::proportional(10.0), crate::lr::gray(0x82));
                    }
                }
                // info bar below the photo (switch "Infos im Filmstreifen"): stars, flag, quick collection; its
                // symbol size grows with the strip (filmstrip_layout::bar_icon)
                if let Some(px) = filmstrip_layout::bar_icon(cells_h).filter(|_| self.strip_info && meta_h > filmstrip_layout::LABEL_BAND) {
                    let bar = egui::Rect::from_min_max(egui::pos2(r.left() + pad + 2.0, img_area.bottom() + filmstrip_layout::LABEL_BAND), egui::pos2(r.right() - pad - 2.0, img_area.bottom() + meta_h));
                    let m = strip_marks::Marks { rating: e.meta.rating, flag: e.meta.flag.as_i8(), label: e.meta.label, quick: self.lib.in_quick(e.image) };
                    let possible = self.lib.quick_possible(e.image);
                    let offer = possible && !m.quick && resp.hovered();
                    let qr = strip_marks::paint_bar(ui.painter(), bar, px, m, is_active || picked || resp.hovered(), offer);
                    // the quick symbol is a button as the plaque was (from 40 pt, where the plaque used to be one)
                    if let Some(qr) = qr.filter(|_| thumb_h >= 40.0) {
                        let q = ui.interact(qr.expand(2.0), ui.scope_id().with(("strip-quick-bar", e.image)), egui::Sense::click());
                        if possible {
                            lr::tip_key(ui, &q, if m.quick { "Aus der Schnellsammlung entfernen" } else { "Zur Schnellsammlung hinzufügen" }, "quick");
                        }
                        if q.clicked() && possible {
                            quick_click = Some(i);
                        }
                    }
                }
                // marks of the comparison (in it, reference, tournament)
                self.compare_strip_mark(ui.painter(), r, e.image);
                if resp.double_clicked() && !cmd && !shift {
                    double = Some(i);
                } else if resp.clicked() && !cmd && !shift {
                    self.strip_click_was = Some((e.image, is_active));
                }
                if resp.clicked() {
                    clicked = Some(i);
                }
                let present = e.state == 0;
                let (image, file) = (e.image, e.file);
                let small = thumb_h < STRIP_NUMBER_BUTTON_H;
                resp.context_menu(|ui| {
                    // a cell too small for the number button: open / close its stack first in the menu
                    if small && self.lib.strip_toggle_menu(ui, image) {
                        menu_toggle = Some(image);
                        ui.close();
                    }
                    if let Some(m) = self.lib.photo_menu_for(ui, image, present) {
                        context = Some((i, m));
                    }
                });
                // drag onto a collection on the left
                if resp.drag_started() {
                    let sel = self.selection();
                    let images: Vec<i64> = if sel.len() > 1 && sel.contains(&i) { sel.iter().map(|&k| self.entries[k].image).collect() } else { vec![image] };
                    resp.dnd_set_drag_payload(crate::library_ui::PhotoDrag { images, file });
                }
            }
        });
        filmstrip_layout::remember_area(ui.ctx(), strip.id);
        self.strip_seen = seen;
        let mut scroll = strip.state.clamped_offset().x;
        for i in checked {
            self.entries[i].aspect_checked = true;
        }
        if learned.is_empty() {
            self.strip_layout = Some((key, layout));
        } else {
            // new cell widths: keep the active photo (or the first visible one) where it is, so the strip does not move
            let visible = layout.visible(scroll, scroll + view_w);
            let anchor = active.filter(|a| visible.contains(a)).unwrap_or(visible.start);
            for &(i, a) in &learned {
                self.entries[i].aspect = a;
            }
            let new = filmstrip_layout::Layout::with_info(self.entries.iter().map(|e| e.aspect), cells_h, self.strip_info);
            scroll = (scroll + new.x(anchor) - layout.x(anchor)).clamp(0.0, (new.total() - view_w).max(0.0));
            self.strip_layout = Some((key, new));
            ui.ctx().request_repaint();
        }
        if let Some((i, m)) = context {
            self.photo_command(ui.ctx(), i, m);
        }
        self.strip_scroll = scroll;
        if let Some(i) = quick_click {
            // like the grid: on a selected photo the whole selection, otherwise only this photo
            let sel = self.selection();
            let target: Vec<i64> = if sel.len() > 1 && sel.contains(&i) { sel.iter().map(|&k| self.entries[k].image).collect() } else { vec![self.entries[i].image] };
            if let Some(t) = self.lib.quick_toggle(&target) {
                self.status = t;
            }
            clicked = None;
        }
        if number_hit {
            // a click on the number (also a greyed one) never reaches the cell
            clicked = None;
            double = None;
        }
        if let Some(image) = number_click.or(menu_toggle) {
            // the number is its own button: the photo selected stays (Develop: after closing, the cover opens)
            let actions = self.lib.strip_mark_click(image);
            self.library_actions(actions);
            self.strip_follow_lib = Some(false);
            clicked = None;
        }
        if !wanted.is_empty() && (!library || self.compare_shown()) {
            self.lib.request_thumbnails(&wanted);
        }
        if let Some(i) = double {
            // double click: a collapsed series opens; on the photo that was already
            // active its open series closes. The click before it has selected the photo already.
            let image = self.entries[i].image;
            let was_active = self.strip_click_was.is_some_and(|(b, a)| b == image && a);
            self.strip_click_was = None;
            if let Some(active) = self.lib.strip_double_click(image, was_active) {
                clicked = None;
                // Develop: the photo left in the strip (the cover after closing) is opened
                if !library && self.current.as_ref().is_none_or(|c| self.entries[c.index].image != active) {
                    if let Some(k) = self.entries.iter().position(|e| e.image == active) {
                        self.select(k, false);
                    }
                }
            }
        }
        if let Some(i) = clicked {
            if self.compare_strip_click(i, cmd, shift) {
                // the comparison took it (photo_compare_ui.rs)
            } else if library {
                self.lib.set_active(self.entries[i].image);
            } else {
                let vis = self.visible();
                let alt = ui.input(|i| i.modifiers.alt);
                self.click_entry(i, &vis, cmd, shift, alt);
            }
        }
    }

    /// Click on an image in filmstrip or grid: ⌘ = toggle selection,
    /// ⇧ = select range, otherwise open the image.
    fn click_entry(&mut self, i: usize, vis: &[usize], cmd: bool, shift: bool, alt: bool) {
        if cmd {
            let current = self.loading.or(self.current.as_ref().map(|c| c.index));
            let selected: Vec<usize> = vis.iter().copied().filter(|&v| self.entries[v].selected || Some(v) == current).collect();
            match cmd_click_on_active(i, current, &selected) {
                CmdClick::Toggle => {
                    self.entries[i].selected = !self.entries[i].selected;
                    if let Some(c) = current {
                        self.entries[c].selected = true;
                    }
                }
                // ⌘-click on the active photo of a multiple selection: it leaves the selection, the next selected one
                // becomes active (single views always keep an active photo)
                CmdClick::Next(n) => {
                    self.entries[i].selected = false;
                    self.entries[n].selected = true;
                    self.select(n, alt);
                }
                CmdClick::Nothing => {}
            }
        } else if shift {
            if let Some(c) = self.current.as_ref().map(|c| c.index) {
                let (a, b) = (c.min(i), c.max(i));
                for &v in vis {
                    if v >= a && v <= b {
                        self.entries[v].selected = true;
                    }
                }
            }
        } else {
            self.entries.iter_mut().for_each(|e| e.selected = false);
            self.select(i, alt);
        }
    }

    /// Grid view (G): cells with number, name, stars,
    /// flag; double click opens the loupe.
    fn grid_view(&mut self, ui: &mut egui::Ui) {
        let vis = self.visible();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::trf!("Raster · {a} von {b} Fotos", a = vis.len(), b = self.entries.len())).color(lr::TEXT_DIM()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().slider_width = 120.0;
                let r = crate::lr::slider_add(ui, egui::Slider::new(&mut self.grid_size, 120.0..=360.0).show_value(false));
                lr::hover_tip(ui, &r, crate::tr("Vorschaugröße"));
                ui.label(egui::RichText::new(crate::tr("Miniaturen")).small().color(lr::TEXT_DIM()));
                if lr::list_item(ui, crate::tr("Lupe (E)"), false).clicked() {
                    self.grid = false;
                }
            });
        });
        ui.add_space(4.0);
        let cell = self.grid_size;
        let cols = ((ui.available_width() / cell).floor() as usize).max(1);
        self.grid_cols = cols;
        let cell = ui.available_width() / cols as f32;
        let rows = vis.len().div_ceil(cols);
        let (cmd, shift, alt) = { let m = click_mods::at_press(ui.ctx()); (m.command, m.shift, m.alt) };
        let current = self.current.as_ref().map(|c| c.index).or(self.loading);
        let mut clicked = None;
        let mut open = None;
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show_rows(ui, cell, rows, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for col in 0..cols {
                        let Some(&i) = vis.get(row * cols + col) else { break };
                        let e = &self.entries[i];
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(cell, cell), egui::Sense::click());
                        let p = ui.painter();
                        let inner = rect.shrink(3.0);
                        let active = current == Some(i);
                        let fill = if active {
                            crate::lr::gray(0x4a)
                        } else if e.selected {
                            crate::lr::gray(0x34)
                        } else if resp.hovered() {
                            crate::lr::gray(0x26)
                        } else {
                            crate::lr::gray(0x1a)
                        };
                        p.rect_filled(inner, 0.0, fill);
                        // large, pale number at the top left
                        let n = vis.iter().position(|&v| v == i).unwrap_or(0) + 1;
                        p.text(inner.left_top() + egui::vec2(6.0, 2.0), egui::Align2::LEFT_TOP, n.to_string(), egui::FontId::proportional(cell * 0.16), crate::lr::gray(0x33));
                        let img_area = egui::Rect::from_min_max(inner.min + egui::vec2(10.0, 22.0), inner.max - egui::vec2(10.0, 30.0));
                        if let Some(t) = &e.thumb {
                            let s = t.size_vec2();
                            let k = (img_area.width() / s.x).min(img_area.height() / s.y);
                            let r = egui::Rect::from_center_size(img_area.center(), s * k);
                            p.rect_filled(r.expand(1.0), 0.0, crate::lr::gray(0x18));
                            p.image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        // stars, name and flag in fixed zones, never overlapping (`cell_label.rs`)
                        let bottom = inner.left_bottom() + egui::vec2(8.0, -8.0);
                        let zone_right = inner.right() - 8.0 - crate::cell_label::FLAG_W - crate::cell_label::GAP;
                        let mut name_left = bottom.x;
                        if let Some(stars) = crate::cell_label::stars(e.meta.rating, zone_right - bottom.x, &crate::cell_label::measurer(&p, 11.0)) {
                            let g = p.text(bottom, egui::Align2::LEFT_BOTTOM, stars, egui::FontId::proportional(11.0), if e.meta.rating > 0 { crate::lr::STAR_ON() } else { crate::lr::STAR_OFF() });
                            name_left = g.right() + crate::cell_label::GAP;
                        }
                        // flag: filled tick / cross
                        let f = match e.meta.flag {
                            engine::meta::Flag::Pick => 1,
                            engine::meta::Flag::Reject => -1,
                            engine::meta::Flag::None => 0,
                        };
                        if f != 0 {
                            lr::paint_flag(&p, inner.right_bottom() + egui::vec2(-15.0, -15.0), 15.0, f, true, crate::lr::gray(0xe8));
                        }
                        let edited_film = if e.loaded { binning_ui::edited(&e.settings).then(|| e.settings.film.is_active()) } else { edit_marks::get(e.file, e.copy.as_deref()) };
                        if let Some(film) = edited_film {
                            lr::edit_badge_film(&p, inner.right_top() + egui::vec2(-4.0, 22.0), film);
                        }
                        if resp.hovered() || active {
                            let measure = crate::cell_label::measurer(&p, 10.5);
                            let room = zone_right - name_left;
                            if room >= measure("a…b.JPG") {
                                let name = crate::cell_label::middle_with_extension(&e.name, room, &measure);
                                p.text(egui::pos2(name_left, bottom.y - 1.0), egui::Align2::LEFT_BOTTOM, name, egui::FontId::proportional(10.5), lr::TEXT_DIM());
                            }
                        }
                        if active && self.loading == Some(i) {
                            resp.scroll_to_me(None);
                        }
                        if resp.double_clicked() {
                            open = Some(i);
                        } else if resp.clicked() {
                            clicked = Some(i);
                        }
                    }
                });
            }
        });
        if let Some(i) = clicked {
            self.click_entry(i, &vis, cmd, shift, alt);
        }
        if let Some(i) = open {
            if current != Some(i) {
                self.select(i, false);
            }
            self.grid = false;
        }
    }

    /// Placeholder from the last developed view of this image (see [`developed_cache`]).
    /// Last developed view of an image as a texture, with whether it is grey ([`browse::looks_grey`]).
    /// `owner`: the photo ([`browse::owner`]) – a view stored under the same image ID for another photo is not used.
    fn developed_placeholder(&mut self, ctx: &egui::Context, image: i64, owner: u64) -> Option<(egui::TextureHandle, bool)> {
        if let Some((b, o, t, grey)) = &self.developed_tex {
            if *b == image && *o == owner {
                return Some((t.clone(), *grey));
            }
        }
        let view = developed_cache::load(image, owner)?;
        let grey = browse::looks_grey(view.as_raw(), 4);
        let t = ctx.load_texture(format!("entwickelt-{image}"), view, TextureOptions::LINEAR);
        self.developed_tex = Some((image, owner, t.clone(), grey));
        Some((t, grey))
    }

    /// Zoom of the preview of a photo whose original is not reachable: a click switches between fitted and the
    /// preview's own resolution (one preview pixel per screen pixel, never more), dragging moves it, a double click
    /// does the same as a click (1.7). Returns the image rectangle.
    #[allow(clippy::too_many_arguments)]
    fn offline_preview_zoom(&mut self, ui: &egui::Ui, resp: &egui::Response, avail: egui::Rect, fitted: egui::Rect, image: i64, s: egui::Vec2, fit: f32) -> egui::Rect {
        if self.offline_zoom.0 != image {
            self.offline_zoom = (image, 1.0, egui::Vec2::ZERO);
        }
        let ppp = ui.ctx().pixels_per_point();
        let z_max = (1.0 / (fit * ppp)).max(1.0);
        let generation = self.open_generation.get() as usize;
        let free = self.image_click_free(ui.ctx());
        let (_, mut zoom, mut pan) = self.offline_zoom;
        match self.navigation.click.answer(resp, generation, free, avail) {
            Some(media_library::Geste::Raster) => {
                // the first click of the double click had zoomed: back to the view before it
                if let Some((z, p)) = self.navigation.click.take_before() {
                    self.offline_zoom.1 = z;
                    self.offline_zoom.2 = p;
                }
                self.to_grid();
                return fitted;
            }
            Some(media_library::Geste::Zoom(p)) => {
                self.navigation.click.remember(zoom, pan);
                if zoom > 1.0 {
                    zoom = 1.0;
                    pan = egui::Vec2::ZERO;
                } else if z_max > 1.01 {
                    // the clicked point stays where it is
                    let uv = ((p - fitted.min) / fitted.size()).clamp(egui::Vec2::ZERO, egui::Vec2::splat(1.0));
                    let size = fitted.size() * z_max;
                    zoom = z_max;
                    pan = p - avail.center() + size * 0.5 - uv * size;
                }
            }
            None => {}
        }
        zoom = zoom.min(z_max);
        let size = s * fit * zoom;
        if zoom > 1.0 {
            if resp.dragged() {
                pan += resp.drag_delta();
            }
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
            }
        }
        let limit = ((size - avail.size()) * 0.5).max(egui::Vec2::ZERO);
        pan = pan.clamp(-limit, limit);
        self.offline_zoom = (image, zoom, pan);
        egui::Rect::from_center_size(avail.center() + pan, size)
    }

    /// The single photo, in Develop with the assessment frame when it is on (assessment.rs): grey surround, photo
    /// smaller, white frame around it. The panels around do not move.
    fn viewer_framed(&mut self, ui: &mut egui::Ui) {
        if self.tab != Tab::Develop || !assessment::on() || self.darkroom_active() {
            return self.viewer(ui);
        }
        let view = ui.available_rect_before_wrap();
        assessment::paint_ground(ui.painter(), view);
        let (inner, line) = assessment::inner(view, assessment::width());
        // the frame's place in the paint order is taken before the photo: hints and overlays of the photo modes
        // (W, T, C …) are painted after it and stay readable on top (GitHub 14: the W hint lay under the frame)
        let slot = ui.painter().add(egui::Shape::Noop);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        self.viewer(&mut child);
        ui.allocate_rect(view, egui::Sense::hover());
        if let Some(r) = self.image_rect {
            ui.painter().set(slot, assessment::frame_shape(r.intersect(inner), line));
        }
    }

    fn viewer(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(avail, egui::Sense::click_and_drag());
        let painter = ui.painter_at(avail);
        let full_uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        let now = ui.input(|i| i.time);

        // Placeholder: thumbnail of the selected image until the preview is ready
        let shown = self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable);
        let tex = match &self.current {
            Some(c) if self.loading.is_none() => {
                if self.show_camera_jpeg {
                    c.camera_jpeg.as_ref().or(c.texture.as_ref())
                } else if let Some((_, t)) = self.hover_shown() {
                    // preset hovered: effect directly in the large image
                    Some(t)
                } else {
                    // no render yet because the fast preview is withheld (`preview_hold.rs`): the last finished
                    // picture of this photo (opened again with another size), else the camera's embedded picture
                    // where nothing else can stand in
                    c.texture
                        .as_ref()
                        .or_else(|| self.kept_view.as_ref().filter(|(p, _)| *p == c.loaded.path).map(|(_, t)| t))
                        .or_else(|| c.camera_jpeg.as_ref().filter(|_| self.hold_jpeg == Some(c.index)))
                }
            }
            _ => None,
        };
        hover_test_log(self.current.as_ref().filter(|_| self.loading.is_none()).map(|c| match tex {
            Some(t) if c.texture.as_ref().is_some_and(|ct| ct.id() == t.id()) => "current".to_string(),
            Some(_) => self.hover_tex.as_ref().map_or("other".to_string(), |(s, _)| if s.film.is_active() { format!("hover {}", s.film.stock) } else { format!("hover look {}", s.raw.look) }),
            None => "none".to_string(),
        }));
        let Some(tex) = tex.cloned() else {
            // Original on an unreachable location: the preview can be zoomed up to its own resolution
            let offline = shown.filter(|_| self.loading.is_none()).and_then(|i| self.entries.get(i)).filter(|e| e.state == 2).map(|e| e.image);
            // A file that is still loading or unreachable can also be closed again.
            if offline.is_none() && shown.is_some() && resp.double_clicked_by(egui::PointerButton::Primary) && self.image_click_free(ui.ctx()) {
                self.to_grid();
                return;
            }
            if offline.is_none() {
                self.navigation.click.cancel();
            }
            let fallback_kind = shown.and_then(|i| {
                let (thumb, image) = (self.entries.get(i)?.thumb.clone(), self.entries[i].image);
                let e = &self.entries[i];
                // opened again with another size (binning): the last finished picture stays while the photo loads
                if let Some((_, t)) = self.kept_view.as_ref().filter(|(p, _)| *p == e.path) {
                    return Some((t.clone(), KEPT_VIEW));
                }
                let (path, copy, stored, settings) = (e.path.clone(), e.copy.clone(), e.stored, e.settings.clone());
                let expected = self.browse.expected(i, &settings, stored, &path, copy.as_deref());
                // the large preview (offline copy) first: it shows the development, sharp up to its level; virtual
                // copies share the file preview with the original, for them the last developed view of the copy itself
                let large = if copy.is_none() { self.lib.large_preview(image).filter(|(_, l)| *l).map(|(t, _)| t) } else { None };
                let large_fresh = large.is_some() && browse::large(&path, library::preview::large()) == Some(expected);
                if let Some(t) = large.clone().filter(|_| large_fresh) {
                    // it shows exactly the current settings: it stays on screen when the image has loaded
                    if self.loading == Some(i) && self.browse.hold.is_none() && engine::image_kind::of(&path) != engine::image_kind::ImageKind::Foveon {
                        self.browse.hold = Some((i, t.clone(), expected));
                    }
                    return Some((t, "large (current)"));
                }
                // An outdated view stands in only when it is of the same kind as the development that follows: a photo
                // switched to black & white elsewhere (several at once, a preset, pasted settings) must not flash up in
                // its old colours (nor the other way round)
                let loading = self.loading == Some(i);
                let wanted_grey = browse::grey_expected(&settings);
                let owner = browse::owner(&path, copy.as_deref());
                let developed_fresh = browse::developed(image, owner) == Some(expected);
                // while an image is loading: the view graineo last developed of it – it looks like the image that
                // follows (same development and crop); before an outdated large preview
                if loading && (large.is_none() || developed_fresh) {
                    if engine::env::var_os("GRAINEO_LOG").is_some() && self.browse.expected_logged != Some(i) {
                        self.browse.expected_logged = Some(i);
                        log(&format!("fingerprint {i}: large texture {}, expected {expected:016x}, large {:?}, developed {:?}, stored {stored}, grey wanted {wanted_grey}", large.is_some(), browse::large(&path, library::preview::large()).map(|v| format!("{v:016x}")), browse::developed(image, owner).map(|v| format!("{v:016x}"))));
                    }
                    if let Some((t, grey)) = self.developed_placeholder(ui.ctx(), image, owner) {
                        if browse::may_stand_in(developed_fresh, grey, wanted_grey) {
                            return Some((t, "developed"));
                        }
                    }
                }
                // an outdated large preview (developed again only a while after an edit) may show the other kind: while
                // the photo loads, the grid's preview stands in instead (it follows every edit at once)
                if let Some(t) = large.filter(|_| !loading) {
                    if engine::env::var_os("GRAINEO_LOG").is_some() && self.browse.expected_logged != Some(i) {
                        self.browse.expected_logged = Some(i);
                        log(&format!("fingerprint {i}: expected {expected:016x}, large {:?}, developed {:?}, stored {stored}", browse::large(&path, library::preview::large()).map(|v| format!("{v:016x}")), browse::developed(image, owner).map(|v| format!("{v:016x}"))));
                    }
                    return Some((t, "large"));
                }
                if let Some(t) = thumb {
                    return Some((t, "thumbnail"));
                }
                if let Some((t, _)) = self.developed_placeholder(ui.ctx(), image, owner).filter(|&(_, grey)| browse::may_stand_in(developed_fresh, grey, wanted_grey)) {
                    return Some((t, "developed"));
                }
                let small = if loading { self.lib.small_view(image) } else { self.lib.large_view(image) };
                small.map(|t| (t, "small"))
            });
            if let (Some(i), Some((t, kind))) = (shown, fallback_kind.as_ref()) {
                let since = self.selected_at.filter(|(s, _)| *s == i).map(|(_, t)| now - t);
                self.browse.log_view(i, kind, t.id(), since);
            }
            let kept = fallback_kind.as_ref().is_some_and(|(_, k)| *k == KEPT_VIEW);
            let fallback = fallback_kind.map(|(t, _)| t);
            // the fast preview is withheld and nothing can stand in (opened from a folder, no stored preview): ask
            // for the camera's embedded picture once; it is drawn like the photo (orientation, crop)
            if fallback.is_none() && self.loading.is_none() {
                if let Some(c) = self.current.as_ref().filter(|c| self.hold_jpeg != Some(c.index) && self.holds_fast_preview(c, &self.entries[c.index].settings)) {
                    let index = c.index;
                    self.hold_jpeg = Some(index);
                    if c.camera_jpeg.is_none() {
                        self.worker.send(Job::CameraJpeg { index, path: self.entries[index].path.clone(), pair_raw: None });
                    }
                }
            }
            // Video: Apple's player as a layer above the image area, our own control bar below it
            if let Some(e) = self.not_developable.filter(|_| self.loading.is_none()).and_then(|i| self.entries.get(i)).filter(|e| e.format == "VIDEO" && e.state == 0) {
                let path = e.path.clone();
                let image = egui::Rect::from_min_max(avail.min, egui::pos2(avail.max.x, avail.max.y - video_ui::BAR));
                let bar = egui::Rect::from_min_max(egui::pos2(avail.min.x, image.max.y), avail.max);
                if let Some(t) = fallback.as_ref() {
                    let s = t.size_vec2();
                    let fit = (image.width() / s.x).min(image.height() / s.y);
                    painter.image(t.id(), egui::Rect::from_center_size(image.center(), s * fit), full_uv, Color32::from_gray(200));
                }
                let free = !prefs::opened() && !ui.ctx().memory(|m| m.top_modal_layer().is_some()) && !ui.ctx().any_popup_open() && !egui::Popup::is_any_open(ui.ctx()) && !help::card_open(ui.ctx());
                if free {
                    self.video_view = Some(video_ui::View { rect: image, path: path.clone() });
                }
                if let Some(h) = self.video.hint() {
                    badge(&painter, image, &h, None);
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                } else if !self.video.ready_for(&path) {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                self.video.bar(ui, bar);
                return;
            }
            let now_t = ui.input(|i| i.time);
            let text = match self.not_developable.filter(|_| self.loading.is_none()).and_then(|i| self.entries.get(i)) {
                Some(_) if self.damaged.is_some() && self.damaged == self.not_developable => crate::tr("Datei beschädigt – Vorschau aus der Kamera").to_string(),
                Some(e) if e.state != 0 && self.lib.work_running() => crate::tr("Bibliothek wird gerade abgeglichen …").to_string(),
                Some(e) if e.state as i64 == library::merge::STATUS_VIRTUAL => photo_state::merged_open_error(&e.path).unwrap_or_else(|| state_message(e.state)),
                Some(e) if e.state != 0 => state_message(e.state),
                Some(e) => photo_state::unsupported_text(&e.path).unwrap_or_else(|| crate::trf!("{a} – lässt sich hier nicht entwickeln", a = e.format)),
                None => crate::tr("Wird geladen …").to_string(),
            };
            if offline.is_some() && fallback.is_none() {
                // no preview at all: no zoom, a double click still goes back
                if resp.double_clicked_by(egui::PointerButton::Primary) && self.image_click_free(ui.ctx()) {
                    self.to_grid();
                    return;
                }
                self.navigation.click.cancel();
            }
            match fallback {
                Some(thumb) => {
                    let s = thumb.size_vec2();
                    let fit = (avail.width() / s.x).min(avail.height() / s.y);
                    let mut rect = egui::Rect::from_center_size(avail.center(), s * fit);
                    if let Some(image) = offline {
                        rect = self.offline_preview_zoom(ui, &resp, avail, rect, image, s, fit);
                        if self.tab == Tab::Library {
                            return;
                        }
                    }
                    // a stand-in is dimmed; the photo's own last picture keeps its brightness (no flicker)
                    painter.image(thumb.id(), rect, full_uv, if kept { Color32::WHITE } else { Color32::from_gray(200) });
                    // the info bar is there right away, also while the photo is still loading
                    self.info_bar_at = Some((rect, avail));
                    let loading_only = self.not_developable.filter(|_| self.loading.is_none()).is_none();
                    if loading_only {
                        // still loading: the same quiet spinner as for full resolution, no words
                        quiet_spinner(&mut self.quiet_spinners[0], ui.ctx(), &painter, rect.intersect(avail), true, None, now_t);
                        if self.quiet_spinners[0].0 > 0.0 {
                            work_step::spinner_tip(ui, rect.intersect(avail));
                        }
                    } else {
                        // fixed place (bottom right of the view), also while zoomed
                        badge(&painter, if offline.is_some() { avail } else { rect.intersect(avail) }, &text, None);
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                None if shown.is_some() => {
                    self.info_bar_at = Some((avail, avail));
                    quiet_spinner(&mut self.quiet_spinners[0], ui.ctx(), &painter, avail, true, None, now_t);
                    if self.quiet_spinners[0].0 > 0.0 {
                        work_step::spinner_tip(ui, avail);
                    }
                }
                // the source has photos, the library's filters hide them all: say so, with the way out
                None if self.entries.is_empty() && self.lib.filters_hide_all() => {
                    if filter_notice::empty_state(ui, avail, self.lib.source_total(), &self.lib.filter_parts()) {
                        self.lib.clear_filters();
                    }
                }
                None => {
                    painter.text(avail.center(), egui::Align2::CENTER_CENTER, crate::tr("Kein Foto geöffnet"), egui::FontId::proportional(16.0), Color32::GRAY);
                }
            }
            return;
        };
        let click_free = self.image_click_free(ui.ctx());
        let generation = self.open_generation.get() as usize;
        // the preview with preserved gamut or in HDR of exactly the render shown (photo texture), else the 8-bit preview
        let wide_id = self.current.as_ref().filter(|c| c.texture.as_ref().is_some_and(|t| t.id() == tex.id())).and_then(|c| {
            let rendered = self.rendered_for.as_ref().filter(|(i, _)| *i == c.index).map(|(_, s)| s);
            self.display.preview_id(c.index, rendered)
        });
        if wide_id.is_some_and(|(_, hdr)| hdr) {
            photo_display::hdr_drawn();
        }
        let tex_id = wide_id.map_or(tex.id(), |(id, _)| id);
        // Faces of the image (briefly cached so that changes in "People" become visible soon)
        if let Some((face, name)) = face_frames::fetch() {
            self.lib.name_face(face, &name);
            self.faces_cache = None;
        }
        if let Some(face) = face_frames::fetch_discarded() {
            self.lib.discard_manual_face(face);
            self.faces_cache = None;
        }
        if let Some((face_rect, anchor)) = face_frames::fetch_frames() {
            let image = self.current.as_ref().and_then(|c| self.entries.get(c.index)).map(|e| e.image);
            if let Some(image) = image {
                // create in the background; the name field appears as soon as the face is registered
                self.lib.manual_face(image, face_rect, move |id| face_frames::new_name_field(id, anchor));
            }
        }
        if self.show_faces {
            let image = self.current.as_ref().and_then(|c| self.entries.get(c.index)).map(|e| e.image);
            if let Some(image) = image {
                // Not searched yet (the background run has not got this far): search this photo now and suggest names
                if let Some((b, res)) = &self.faces_search {
                    let done = res.lock().unwrap().take();
                    if let Some(r) = done {
                        let b = *b;
                        self.faces_search = None;
                        self.faces_cache = None;
                        if let Err(e) = r {
                            log(&format!("faces in photo {b}: {e}"));
                            // a condition of the photo, not a message
                            if let Some(en) = self.entries.iter().find(|en| en.image == b) {
                                photo_state::set(&en.path, photo_state::faces(&e));
                            }
                        }
                    }
                }
                if self.faces_search.is_none() && !self.faces_tried.contains(&image) && self.lib.faces_version(image) == 0 {
                    self.faces_tried.insert(image);
                    let res = std::sync::Arc::new(std::sync::Mutex::new(None));
                    self.faces_search = Some((image, res.clone()));
                    let c = ui.ctx().clone();
                    sysdirs::thread::spawn(move || {
                        let r = match library::db::Db::standard() {
                            Ok(db) => library::people::check_image(&db, image),
                            Err(e) => Err(e.to_string()),
                        };
                        *res.lock().unwrap() = Some(r);
                        c.request_repaint();
                    });
                }
                if self.faces_search.as_ref().is_some_and(|(b, _)| *b == image) {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                }
                if self.faces_cache.as_ref().is_none_or(|(b, t, _)| *b != image || now - *t > 3.0) {
                    self.faces_cache = Some((image, now, self.lib.faces_of(image)));
                    self.faces_names = self.lib.person_names();
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(3));
            }
        }
        // Comparisons: "Unedited | Current" (Y), the left side alone (⇧V, or while peeking) and the look comparison (compare_view.rs)
        if self.compare_view(ui, avail, &resp, &painter, generation, click_free) {
            return;
        }
        // fade over: release the old texture
        if let Some(c) = self.current.as_mut().filter(|c| c.fade.as_ref().is_some_and(|f| f.alpha(now).is_none())) {
            c.fade = None;
        }
        let c = self.current.as_ref().unwrap();
        // Crop (crop/straighten); in crop mode the whole image
        let [fw_px, fh_px] = c.loaded.full_size;
        let cam = c.loaded.cal.orientation;
        let frame = if self.crop_mode.is_some() {
            self.crop_view_frame(&self.entries[c.index].settings, [fw_px, fh_px], cam)
        } else {
            // a hovered preset or history step shows its own crop
            Frame::from_settings(self.hover_shown().map_or(&self.entries[c.index].settings, |(h, _)| h), fw_px, fh_px, cam)
        };
        let img_size = egui::vec2(frame.w, frame.h);
        // Darkroom: border and "On paper" need space around the photo
        let mut sheet = if self.darkroom_active() { self.darkroom_sheet(c.index) } else { None };
        let total = sheet.as_ref().map_or(img_size, |b| b.total(img_size));
        // crop mode: a margin around the photo, so the grips at its corners and edges never sit at the window edge
        let pad = if self.crop_mode.is_some() { 2.0 * CROP_MARGIN } else { 0.0 };
        let fit = ((avail.width() - pad).max(1.0) / total.x).min((avail.height() - pad).max(1.0) / total.y);

        // Zoom with mouse wheel / trackpad, pan by dragging, single click = fit or the remembered level
        let full_w = fw_px as f32;
        let one_to_one = frame.w / (img_size.x * fit) / ui.ctx().pixels_per_point();
        self.one_to_one = one_to_one;
        self.fit_size = img_size * fit;
        self.view_size = avail.size();
        let zoom_frame = (generation, self.fit_size, avail.size(), false);
        if let Some((z,p)) = self.navigation.zoom.step(now, zoom_frame, zoom::direct_gesture(ui.ctx(), click_free)) {
            self.zoom = z; self.pan = p; self.view_changed_at = now;
            // the animation reached its target (a click, a key): the view rests there at once – its crop was asked for
            // with the click already (planned for the target), only gestures need `detail_plan::SETTLED`
            if !self.navigation.zoom.active() {
                (self.view_changed_at, self.view_way) = (now, Some((detail_plan::ZoomWay::Click, now)));
            }
            zoom::log_lines(ui.ctx(), now, (z,p));
        }
        if let Some((z, p)) = zoom_test_step(self.zoom, self.pan, one_to_one) {
            (self.zoom, self.pan) = (z, p);
            self.view_changed_at = now;
        }
        if engine::env::var_os("GRAINEO_ZOOM_TEST").is_some() {
            // every frame (like a real gesture), so that zoom test ramps run smoothly and frame times can be measured
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }
        if self.crop_mode.is_some() {
            // Crop always fit
            self.zoom = 1.0;
            self.pan = egui::Vec2::ZERO;
        } else if resp.hovered() && self.loupe && self.zoom <= 1.05 && !self.show_camera_jpeg {
            // Loupe: scrolling/pinching switches 100 → 200 → 400 % (in steps)
            let (mut dy, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            if let Some(t) = zoom::scroll_source(ui.ctx()) {
                self.scroll_trackpad = t;
            }
            // a photo mode (T, C, W) takes the notched wheel: one notch changes its value, never also the loupe
            // (⌘ + wheel arrives as zoom and still steps the loupe)
            if self.photo_mode_takes_wheel() {
                dy = 0.0;
            }
            self.loupe_scroll += dy + (pinch - 1.0) * 400.0;
            if now - self.loupe_hint_at < 0.3 {
                // after a step wait briefly so that one swipe does not jump two steps
                self.loupe_scroll = 0.0;
            }
            let step = if self.loupe_scroll > 40.0 {
                2.0
            } else if self.loupe_scroll < -40.0 {
                0.5
            } else {
                1.0
            };
            if step != 1.0 {
                self.loupe_scroll = 0.0;
                let s = (self.loupe_scale * step).clamp(1.0, 4.0);
                if s != self.loupe_scale {
                    self.loupe_scale = s;
                    self.loupe_hint_at = now;
                }
            }
        } else if resp.hovered() {
            // Mac convention: pinching or ⌘ + scrolling (egui turns it into zoom_delta) and
            // ⌥ + scrolling zoom; two-finger swipe / mouse wheel pans the zoomed image
            let (mut pinch, mut swipe, alt) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.modifiers.alt));
            if let Some(t) = zoom::scroll_source(ui.ctx()) {
                self.scroll_trackpad = t;
            }
            // the tone equalizer's photo mode takes the notched mouse wheel (tone_eq_ui::photo_mode); two fingers on a
            // trackpad keep panning and zooming
            // ⌘ + wheel (egui turns it into zoom, the modes ignore it: on_image.rs) still zooms
            if self.photo_mode_takes_wheel() {
                swipe = egui::Vec2::ZERO;
                if !ui.input(|i| i.modifiers.command) {
                    pinch = 1.0;
                }
            }
            let mut factor = pinch;
            if matches!(self.tab, Tab::Develop | Tab::Sensor) {
                // Develop and sensor view (with and without darkroom): mouse wheel zooms; trackpad swipe pans once zoomed in
                // (fitted it does nothing); pinch and ⌘ + scrolling zoom around the fingers; pan by dragging
                let (f, p) = zoom::develop_gesture(pinch, swipe, self.scroll_trackpad, alt, self.zoom > 1.01);
                factor = f;
                if p != egui::Vec2::ZERO {
                    self.pan += p;
                    self.view_changed_at = now;
                }
            } else if alt {
                factor *= 1.0 + (swipe.y + swipe.x) * 0.002;
            } else if self.zoom > 1.01 && swipe != egui::Vec2::ZERO {
                self.pan += swipe;
                self.view_changed_at = now;
            }
            if factor != 1.0 {
                let old = self.zoom;
                self.zoom = (self.zoom * factor).clamp(1.0, one_to_one.max(1.0) * zoom::maximum_factor(self.tab == Tab::Sensor, self.darkroom.active));
                if let Some(m) = resp.hover_pos() {
                    let rel = m - (avail.center() + self.pan);
                    self.pan += rel - rel * (self.zoom / old);
                }
                self.view_changed_at = now;
            }
        }
        // Tools get all image gestures first. Navigation separates single and double click.
        // Darkroom comparison: a drag on the divider moves the line, not the image
        self.darkroom.compare.check_drag(&resp, avail);
        // A zoomed image can be panned: open hand on hover, closed hand while dragging
        if self.zoom > 1.01 && click_free && self.crop_mode.is_none() && !self.darkroom.compare.dragging {
            if resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) && click_free && !self.darkroom.compare.dragging {
            self.pan += resp.drag_delta();
            self.view_changed_at = now;
        }
        let hit = egui::Rect::from_center_size(avail.center() + self.pan, img_size * fit * self.zoom).intersect(avail);
        match self.navigation.click.answer(&resp, generation, click_free, hit) {
            Some(media_library::Geste::Raster) => {
                // the first click of the double click had zoomed: back to the view before it
                if let Some((z, p)) = self.navigation.click.take_before() {
                    self.navigation.zoom.cancel();
                    (self.zoom, self.pan) = (z, p);
                }
                self.to_grid();
                return;
            }
            Some(media_library::Geste::Zoom(m)) => {
                self.navigation.click.remember(self.zoom, self.pan);
                let target = if self.zoom > 1.01 { (1.0,egui::Vec2::ZERO) } else {
                    let z=self.click_zoom_target();
                    // a click on the camera's focus area: the remembered level centred on it
                    match focus_frame::hit(m, now).filter(|_| self.show_focus) {
                        Some(c) => (z, -(c-avail.center())*z),
                        None => { let rel=m-avail.center(); (z,rel-rel*z) }
                    }
                };
                (self.zoom,self.pan)=self.navigation.zoom.start(now,(self.zoom,self.pan),target,zoom_frame,zoom::reduced_motion());
                ui.ctx().request_repaint(); (self.view_changed_at, self.view_way) = (now, Some((detail_plan::ZoomWay::Click, now)));
            }
            None => {}
        }
        // fitted stays fitted: a gesture that ended just above "fit" goes back to it
        if zoom::settle_fit(&mut self.zoom, &mut self.pan, zoom::view_busy(ui.ctx(), &self.navigation.zoom)) {
            self.view_changed_at = now;
        }
        let size = img_size * fit * self.zoom;
        // Clamp panning: no empty border next to the image; if an axis fits entirely
        // in the window, it is centred (half a point of rounding counts as fitting).
        let excess = (size - avail.size()) * 0.5;
        self.pan.x = if excess.x > 0.5 { self.pan.x.clamp(-excess.x, excess.x) } else { 0.0 };
        self.pan.y = if excess.y > 0.5 { self.pan.y.clamp(-excess.y, excess.y) } else { 0.0 };
        let offset = sheet.as_ref().map_or(egui::Vec2::ZERO, |b| b.offset(img_size, fit * self.zoom));
        let rect = egui::Rect::from_center_size(avail.center() + self.pan + offset, size);
        // The view the detail planner plans for: the target of a running click or key zoom – its crop starts with the
        // click, not after the animation (B5 of 09.12.2026) –, else the view on screen.
        let plan_target = self.navigation.zoom.target();
        let (plan_zoom, plan_rect) = match plan_target {
            Some((z, p)) => {
                let size = img_size * fit * z;
                let excess = (size - avail.size()) * 0.5;
                let p = egui::vec2(if excess.x > 0.5 { p.x.clamp(-excess.x, excess.x) } else { 0.0 }, if excess.y > 0.5 { p.y.clamp(-excess.y, excess.y) } else { 0.0 });
                let offset = sheet.as_ref().map_or(egui::Vec2::ZERO, |b| b.offset(img_size, fit * z));
                (z, egui::Rect::from_center_size(avail.center() + p + offset, size))
            }
            None => (self.zoom, rect),
        };
        let full_src = [0.0, 0.0, fw_px as f32, fh_px as f32];
        let clipped = painter.with_clip_rect(rect.intersect(avail));
        let dim = self.crop_mode.is_some();
        if let Some(b) = &mut sheet {
            // the image info box keeps its place free of perforation and edge print
            b.free_zone = self.info_zone(ui.ctx(), rect, avail);
            b.background(&painter, avail, rect);
        }
        let tint = sheet.as_ref().map_or(Color32::WHITE, |b| b.tint());
        let image_tint = if dim { Color32::from_gray(85) } else { tint };
        // Stored preview with matching fingerprint: stays on screen until a slider moves or the view is zoomed (the
        // interactive image is ready underneath, but switching to it would only make the picture jump)
        let holding = match self.browse.hold.clone().filter(|(i, _, _)| *i == c.index) {
            Some((_, t, fp)) => {
                let e = &self.entries[c.index];
                let expected_now = self.browse.expected(c.index, &e.settings, e.stored, &e.path, e.copy.as_deref());
                let ts = t.size_vec2();
                let same_shape = ((ts.x / ts.y) / (rect.width() / rect.height()) - 1.0).abs() < 0.015;
                let plain = self.zoom <= 1.01 && self.crop_mode.is_none() && !self.compare && !self.show_before && !self.show_camera_jpeg && !self.darkroom.active && self.hover_tex.is_none() && sheet.is_none() && e.settings.view == View::Developed && !self.show_clipping;
                if fp == expected_now && same_shape && plain {
                    Some(t)
                } else {
                    log(&format!("hold {} released ({})", c.index, if fp != expected_now { "settings" } else if !same_shape { "shape" } else { "view" }));
                    None
                }
            }
            None => None,
        };
        if holding.is_none() && self.browse.hold.as_ref().is_some_and(|(i, _, _)| *i == c.index) {
            self.browse.hold = None;
        }
        // merged photo: a single exposure held down in the tool "Zusammenfügen" is shown instead (hdr_paint.rs)
        let peek = match self.merge_info() {
            Some(mi) => hdr_paint::peek_texture(ui.ctx(), &self.worker, c.loaded.doc(), &mi, &self.entries[c.index].settings),
            None => None,
        };
        let holding = holding.filter(|_| peek.is_none());
        // a crop over the edge of the photo (or "Whole" with margins): the area outside is grey as in the export
        if self.crop_mode.is_none() && !frame.inside() {
            clipped.rect_filled(rect, 0.0, Color32::from_gray(engine::display_render::OUTSIDE_GRAY));
        }
        match (holding.as_ref(), self.crop_mode.map(|_| Frame::from_settings(&self.entries[c.index].settings, fw_px, fh_px, c.loaded.cal.orientation).angle)) {
            (Some(t), _) => {
                clipped.image(t.id(), rect, full_uv, image_tint);
            }
            (None, Some(angle)) if angle.abs() > 0.001 => paint_src_quad_rotated(&painter.with_clip_rect(avail), tex_id, full_src, &frame, rect, image_tint, &ViewTransform::new(rect.center(), angle)),
            _ => {
                // crossfade fast preview -> exact image: the old picture below, the new one over it with rising alpha;
                // only in the plain fitted view of the current photo (not hover, camera JPEG or zoom)
                let fading = c.fade.as_ref().filter(|_| self.hover_tex.is_none() && !self.show_camera_jpeg && !self.show_before && !self.compare);
                match fading.and_then(|f| f.alpha(now).map(|a| (f, a))) {
                    Some((f, a)) => {
                        paint_src_quad(&clipped, f.old.id(), full_src, &frame, rect, image_tint);
                        paint_src_quad(&clipped, tex_id, full_src, &frame, rect, image_tint.gamma_multiply(a));
                        ui.ctx().request_repaint();
                    }
                    None => paint_src_quad(&clipped, peek.unwrap_or(tex_id), full_src, &frame, rect, image_tint),
                }
            }
        }
        if self.darkroom.active && self.tab == Tab::Develop {
            self.darkroom.compare.draw(&painter, avail, rect, full_src, &frame, &self.entries[c.index].settings, None, tint);
            self.darkroom.zones.draw(&painter, avail, rect, &frame, c.loaded.full_size, ui.input(|i| i.pointer.hover_pos()));
        }
        // zoomed (design): the photo fills the area between info bar and toolbar with the corners of a surface
        if self.zoom > 1.01 && self.crop_mode.is_none() && sheet.is_none() {
            lr::paint_corner_masks(&painter, rect.intersect(avail), lr::RADIUS_SURFACE, bg_of_view(self.preview_full.is_some()));
        }
        self.image_rect = Some(rect.intersect(avail));
        // the blurred ground of floating surfaces follows the photo exactly (zoom, pan, crop, rotation)
        float_backdrop::set_mapping(ui.ctx(), Some(float_backdrop::Mapping { index: c.index, frame, full: [fw_px as f32, fh_px as f32], photo: rect, visible: rect.intersect(avail) }));
        photo_display::note_image_rect(rect.intersect(avail), ui.ctx().pixels_per_point());
        if self.show_faces && self.crop_mode.is_none() && !self.show_camera_jpeg && !self.show_before {
            if let Some((_, _, faces)) = &self.faces_cache {
                let r = self.entries[c.index].settings.rotate % 4;
                face_frames::draw(ui, avail, rect, &frame, r, faces, &self.faces_names);
            }
            if self.faces_search.is_some() {
                badge(&painter, rect.intersect(avail), crate::tr("Gesichter werden gesucht …"), None);
            }
        }
        if self.show_focus && self.crop_mode.is_none() && !self.show_camera_jpeg {
            if let Some(status) = focus_frame::draw(ui, avail, rect, &frame, &self.entries[c.index].path) {
                badge(&painter, rect.intersect(avail), &status, None);
            }
        }
        let overlay_clip = self.show_clipping && !self.show_camera_jpeg && !self.show_before;

        // Detail at full resolution as soon as the preview is no longer sufficient when zooming
        let settings = &self.entries[c.index].settings;
        let photo_path = &self.entries[c.index].path;
        let preview_res = c.loaded.previews.developed_size[0] as f32 / full_w;
        // screen pixels per image pixel: `rect` is the crop frame (its width `frame.w` in image pixels, upright), not the whole
        // sensor width – with a crop or an upright portrait photo `rect.width() / full_w` would be too small. Used for the
        // moment the full resolution is needed, the grain loupe factor and drawing.
        let display_scale = rect.width() * ui.ctx().pixels_per_point() / frame.w.max(1.0);
        let screen_px_per_image_px = display_scale;
        let plan_scale = plan_rect.width() * ui.ctx().pixels_per_point() / frame.w.max(1.0);
        // Pipeline inspection stays with the preview (rather blurry than extra load)
        let detail_view = !self.show_camera_jpeg && self.crop_mode.is_none() && !settings.view.is_stage();
        let zoomed_in = detail_view && self.zoom > 1.05 && screen_px_per_image_px > preview_res * 1.1;
        // the same for the view planned for (the zoom target)
        let plan_zoomed_in = detail_view && plan_zoom > 1.05 && plan_scale > preview_res * 1.1;
        // merged photo, a single exposure held: its sharp crop (rendered ahead for every frame while the view rests)
        if zoomed_in {
            if let Some(mi) = self.merge_info() {
                let region = hdr_paint::visible_region(rect, avail, &frame, [fw_px, fh_px]);
                let resting = now - self.view_changed_at > 0.4 && !self.detail_pending;
                if let Some((t, r)) = hdr_paint::peek_detail(ui.ctx(), &self.worker, c.loaded.doc(), &mi, settings, region, [fw_px, fh_px], resting) {
                    paint_src_quad(&clipped, t, [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32], &frame, rect, image_tint);
                }
            }
        }
        let needs_detail = zoomed_in && peek.is_none();
        let plan_detail = plan_zoomed_in && peek.is_none();
        let mut detail_loading = false;
        // Full resolution only from Sigma's base if the image uses it: without it the
        // crop would have to re-render the whole image with our own processing – for seconds
        // under the session lock while the finished base waits for it. Until then the
        // zoomed preview stays (with the small loading spinner). Which base is installed is a state the engine
        // delivers with the previews (`Previews::base`), read without reaching into the session. `region`: a crop (a
        // part of the base computed on its own serves it, `spp_parts`, the rule of `Session::spp_ready_for`); `None`:
        // the whole image
        let spp_parts = &self.spp_parts;
        // what the whole image of these settings needs on top of what is there (`pools::need`, the one estimate); the
        // browser's interface holds no documents: there a whole image of another format counts as not prepared
        let whole_need = |c: &Current, settings: &Settings| match c.loaded.previews.foreign {
            true => engine::doc_query::whole_need(c.loaded.doc(), settings)
                .unwrap_or_else(|| pools::need::whole_image(pools::need::Way::Bayer { detail: true }, pools::gpu_allowed(), (c.loaded.full_size[0] * c.loaded.full_size[1]) as u64)),
            false => pools::need::whole_image(pools::need::Way::Merrill, pools::gpu_allowed(), (c.loaded.full_size[0] * c.loaded.full_size[1]) as u64),
        };
        let detail_ready = |c: &Current, settings: &Settings, region: Option<[usize; 4]>, gave_up: bool| {
            !c.loaded.previews.sigma
                || !develop::Session::uses_spp(settings)
                || gave_up
                || c.loaded.previews.base.fits(develop::session::spp_key_hash(&settings.spp_key(photo_path)))
                || region.is_some_and(|r| spp_parts.iter().any(|(d, k, at)| *d == c.loaded.doc() && develop::session::window_serves(k, *at, photo_path, settings, c.loaded.full_size, r)))
        };
        let gave_up = self.refine_retries >= 2;
        // Settings rest since …; a whole image for other settings is no longer wanted (never mix old and new settings)
        if self.detail_settings_since.as_ref().is_none_or(|(s, _)| s != settings) {
            self.detail_settings_since = Some((settings.clone(), now));
            // a new settings state: crops and the whole image of the old one compute nothing more
            self.edit_generation.bump();
        }
        if self.full_job.as_ref().is_some_and(|(s, _, _)| s != settings) {
            self.full_job = None;
        }

        if needs_detail || plan_detail {
            // visible part of the crop (of the view planned for) → bounding rectangle in the source image
            let vis = plan_rect.intersect(avail);
            self.sensor_raw.view_center = Some(avail.center());
            let to_src = |p: egui::Pos2| {
                let u = (p - plan_rect.min) / plan_rect.size();
                frame.to_src([u.x, u.y])
            };
            let pts = [vis.left_top(), vis.right_top(), vis.right_bottom(), vis.left_bottom()].map(to_src);
            let (x0, x1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
            let (y0, y1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
            let (x0, y0) = (x0.max(0.0).floor(), y0.max(0.0).floor());
            let (x1, y1) = (x1.min(fw_px as f32).ceil(), y1.min(fh_px as f32).ceil());
            let region = darkroom_loupe::source_region([x0,y0,x1,y1],[fw_px,fh_px]);
            let factor = darkroom_loupe::factor(plan_scale, 1.0, self.darkroom.active && self.darkroom.grain_check && settings.film.is_active(), develop::local::active(settings));
            // Hovered preset/film: effect in the zoomed image too, with its own crop at full resolution
            let hover_s: Option<Settings> = self.hover_shown().map(|(h, _)| h.clone()).filter(|h| h != settings);
            if !needs_detail {
                // zooming in from fit: nothing sharp to draw yet, only the crop to plan
            } else if let Some(hs) = &hover_s {
                if let Some((dtex, r, ds)) = &c.detail_hover {
                    if ds == hs {
                        let src = [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32];
                        paint_src_quad(&clipped, dtex.id(), src, &frame, rect, image_tint);
                    }
                }
            } else {
                // weak computers below 50 %: the half-resolution image, below every crop at full resolution
                if let Some((t, _)) = c.detail_half.as_ref().filter(|(_, hs)| hs == settings) {
                    t.paint(&clipped, &frame, rect, image_tint, display_scale);
                }
                // weak computers: the crops held for these settings below the newest one (`detail_kept`)
                for h in c.detail_kept.of(settings) {
                    h.tex.paint(&clipped, &frame, rect, image_tint, display_scale);
                }
                if let Some((dtex, _, ds)) = c.detail_prev.as_ref().filter(|(_, r, ds)| ds == settings && c.detail.as_ref().is_none_or(|(_, dr, dds)| dds != settings || !contains(*dr, *r))) {
                    if ds == settings {
                        dtex.paint(&clipped, &frame, rect, image_tint, display_scale);
                    }
                }
                if let Some((dtex, dr, ds)) = &c.detail {
                    // the last sharp image stays until one of the new settings is there (`sharp_hold`)
                    if ds == settings || engine::sharp_hold::hold(engine::sharp_hold::enabled(), false, contains(*dr, region), now < self.detail_blocked_until) {
                        dtex.paint(&clipped, &frame, rect, image_tint, display_scale);
                    }
                }
                if factor > 1 {
                    if let Some((dtex, _, ds)) = c.detail_for(factor) {
                        if ds == settings {
                            dtex.paint(&clipped, &frame, rect, image_tint, display_scale);
                        }
                    }
                }
            }
            // What to compute at full resolution (`detail_plan`): a crop around the visible part, the whole image once
            // per settings state (afterwards every zoom and pan draws from it), or nothing. Not the whole image for the
            // film grain loupe (enlarged crops, factor > 1) and gain-map HDR (its EDR layer works on crops).
            let mut stale = false;
            if plan_detail {
            let ready = |s: &Settings, r: Option<[usize; 4]>| detail_ready(c, s, r, gave_up);
            let plan = detail_plan::plan();
            // weak computers on mains power: the rest of the photo once the user rested (`weak_rest`)
            let settings_changed_at = self.detail_settings_since.as_ref().map_or(now, |(_, t)| *t);
            self.weak_rest.observe(weak_rest::input_now(ui.ctx()), self.view_changed_at.max(settings_changed_at), now);
            let rest_idle = self.weak_rest.idle(now);
            let rest_room = || {
                // what the whole image needs on top of what is there, plus Sigma's whole base where only parts are
                let mut need = whole_need(c, settings);
                if !c.loaded.previews.foreign && !detail_ready(c, settings, None, gave_up) {
                    let way = if settings.spp_key(photo_path).prepared { pools::need::Way::Quattro } else { pools::need::Way::Merrill };
                    let base = pools::need::full_resolution(way, pools::gpu_allowed(), (fw_px * fh_px) as u64);
                    need.ram += base.ram;
                    need.card += base.card;
                }
                let quiet = self.loading.is_none() && self.spp_pending.is_none() && self.spp_window_pending.is_none() && self.spp_prefetching.is_none() && !self.rendering;
                quiet && engine::mem_budget::room(pools::platform::memory_available_now(), need.ram) && pools::platform::memory_pressure() == pools::platform::Pressure::Normal && (need.card == 0 || pools::gpu_device::room(need.card))
            };
            let whole_after_crop = detail_plan::whole_after_crop(&plan, &detail_plan::RestFacts { idle: rest_idle, room: &rest_room });
            if let Some(due) = detail_plan::rest_due_in(&plan, rest_idle) {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(due + 0.05));
            }
            let kept: Vec<detail_plan::Have> = c.detail_kept.of(settings).map(|h| detail_plan::Have { region: h.region, settings: &h.settings }).collect();
            let decision = detail_plan::decide(&detail_plan::Facts {
                region,
                full: [fw_px, fh_px],
                factor,
                // a click zoom on its way: planned for its end; a jump with a known end: at once; a gesture: once it rested
                since_view_change: detail_plan::view_rest(
                    if plan_target.is_some() { Some(detail_plan::ZoomWay::Click) } else { self.view_way.filter(|(_, t)| *t == self.view_changed_at).map(|(w, _)| w) },
                    now - self.view_changed_at,
                ),
                settings_rest: self.detail_settings_since.as_ref().map_or(0.0, |(_, t)| now - t),
                tight_while_editing: engine::sharp_hold::enabled(),
                has_gain_map: c.loaded.facts.as_ref().is_some_and(|d| d.hdr_headroom.is_some()),
                // the browser's computing core (4 GB address space) computes only crops at full resolution: the whole
                // image next to the photo's base and preparation ran it out of memory
                allow_full: self.tab != Tab::Sensor && !pools::platform::memory_is_address_space(),
                whole_after_crop,
                settings,
                hover: hover_s.as_ref(),
                hover_is_preset: hover_s.is_some() && self.hover_preset == hover_s,
                class: plan.class,
                // the reach of the output stages between the base / detail stage and the crop
                stage: self.stage_facts(c, settings, [fw_px, fh_px]),
                kept: &kept,
                half_possible: c.loaded.previews.foreign && engine::doc_query::half_possible(c.loaded.doc()).unwrap_or(false),
                view_scale: plan_scale,
                half: c.detail_half.as_ref().map(|(_, s)| s),
                detail: c.detail_for(factor).map(|(_, r, s)| detail_plan::Have { region: *r, settings: s }),
                whole: c.detail.as_ref().map(|(_, r, s)| detail_plan::Have { region: *r, settings: s }),
                detail_hover: c.detail_hover.as_ref().map(|(_, r, s)| detail_plan::Have { region: *r, settings: s }),
                detail_pending: self.detail_pending,
                blocked: now < self.detail_blocked_until,
                full_job: self.full_job.as_ref().map(|(s, _, _)| s),
                full_waiting: self.full_waiting.is_some(),
                full_failed: self.full_failed.as_ref(),
                ready: &ready,
            });
            stale = decision.stale;
            detail_loading = stale;
            match decision.request {
                detail_plan::Request::Nothing => {}
                detail_plan::Request::WaitForSpp { stage } => {
                    self.detail_wants_spp = Some(stage);
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                detail_plan::Request::Later(s) => ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(s)),
                detail_plan::Request::Half => {
                    if c.loaded.previews.foreign {
                        self.detail_pending = true;
                        log(&format!("detail {}: half resolution (view {:.0} %, {:?})", c.index, plan_scale * 100.0, plan.class));
                        let edit = engine::jobs::EditStamp::current(&self.edit_generation);
                        let generation = engine::live::Generation::now(&self.open_generation);
                        self.worker.send(Job::RenderHalf { index: c.index, id: c.loaded.doc(), settings: settings.clone(), generation, edit });
                    }
                }
                detail_plan::Request::RestBase => {
                    if !self.weak_rest.base_pending() && self.refine_retries < 2 {
                        if c.loaded.previews.sigma {
                            let index = c.index;
                            let mode = settings.spp_key(photo_path);
                            log(&format!("detail {index}: whole SPP base for the rest (weak computer on mains power)"));
                            let cancel = self.weak_rest.start();
                            self.weak_rest.base_started(index);
                            self.worker.send(Job::Spp { index, id: Some(c.loaded.doc()), path: photo_path.to_path_buf(), mode, cancel, prefetch: true, only: None });
                        }
                    }
                }
                detail_plan::Request::Region { hover, region, stage } => {
                    self.detail_pending = true;
                    log(&format!("detail {}: crop {region:?} ({:.1} MP, {:?}), stage {stage:?}", c.index, (region[2] * region[3]) as f64 / 1e6, plan.class));
                    let (generation, edit) = (self.open_generation.get() as usize, engine::jobs::EditStamp::current(&self.edit_generation));
                    if hover {
                        // hover crops land in `detail_hover` (8 bit, `RegionRendered`), never as wide photo textures
                        let rs = hover_s.clone().unwrap_or_else(|| settings.clone());
                        self.worker.send(Job::RenderRegion { factor, index: c.index, id: c.loaded.doc(), settings: rs, region, generation: engine::live::Generation::at(generation, self.open_generation.clone()), edit, part: None });
                    } else {
                        // with preserved gamut where possible (`RenderDetailWide`), else the plain crop
                        let part = match stage { detail_plan::Extent::Rect(r) => Some(r), detail_plan::Extent::Whole => None };
                        self.worker.send(detail_job(c, settings, Some(region), factor, generation, self.open_generation.clone(), edit, part));
                    }
                }
                detail_plan::Request::Full { nearly_all, quiet } => {
                    let edit = engine::jobs::EditStamp::current(&self.edit_generation);
                    let edit = if quiet { edit.rest(self.weak_rest.start()) } else { edit };
                    let generation = self.open_generation.get() as usize;
                    self.full_job = Some((settings.clone(), edit.sent(generation), now));
                    log(&format!(
                        "full resolution {}: whole image requested {}",
                        c.index,
                        if nearly_all {
                            "(visible part is nearly all of it)"
                        } else if quiet {
                            "(weak computer on mains power, the rest while resting)"
                        } else {
                            "in the background"
                        }
                    ));
                    // with preserved gamut up to `WIDE_FULL_MAX_PIXELS` (`RenderDetailWide`), else the 8-bit whole image
                    self.worker.send(detail_job(c, settings, None, 1, generation, self.open_generation.clone(), edit, None));
                }
            }
            // log: time until the visible part is sharp
            match (stale, self.detail_unsharp_since) {
                (true, None) => {
                    self.detail_unsharp_since = Some(now);
                    log(&format!("detail {}: visible part not sharp yet (zoom {:.2})", c.index, self.zoom));
                }
                (false, Some(t)) => {
                    self.detail_unsharp_since = None;
                    log(&format!("detail {}: sharp after {:.0} ms", c.index, (now - t) * 1000.0));
                }
                _ => {}
            }
            }
            // Darkroom comparison at 100 %: re-render the left side at full resolution and lay it over the
            // detail image of the right side, so that the line and comparison do not disappear
            if needs_detail && self.darkroom.active && self.tab == Tab::Develop && self.darkroom.compare.active() {
                if let Some(ls) = self.darkroom.compare.left_settings(settings) {
                    let left_stale = c.detail_left.as_ref().is_none_or(|(_, r, ds)| c.detail_left_scale != factor || *ds != ls || *r != region && !contains(*r, region));
                    if left_stale && !stale && !self.detail_pending && now >= self.detail_blocked_until && now - self.view_changed_at > 0.25 {
                        self.detail_pending = true;
                        self.worker.send(Job::RenderRegion { factor, index: c.index, id: c.loaded.doc(), settings: ls.clone(), region, generation: engine::live::Generation::now(&self.open_generation), edit: engine::jobs::EditStamp::current(&self.edit_generation), part: None });
                    }
                    let left_detail = c.detail_left.as_ref().filter(|(_, _, ds)| *ds == ls).map(|(t, r, _)| (t.id(), [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32]));
                    self.darkroom.compare.draw(&painter, avail, rect, full_src, &frame, settings, left_detail, tint);
                }
            }
            if self.detail_pending {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
        } else {
            self.detail_unsharp_since = None;
            if now - self.view_changed_at < 0.3 {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
            // fitted and resting on a strong computer: the whole image at full resolution in the background, so that
            // a zoom finds it sharp (`detail_plan::idle_whole`)
            let plan = detail_plan::plan();
            if let Some(rest) = plan.idle_whole_rest.filter(|_| peek.is_none() && !self.darkroom.active) {
                let ready = |s: &Settings| match c.loaded.previews.foreign {
                    true => engine::doc_query::full_ready(c.loaded.doc(), s).unwrap_or(false),
                    false => detail_ready(c, s, None, gave_up),
                };
                // room in memory as such (not the pressure veto of work ahead: this is the photo on screen, B1 of 09.12.2026)
                // what the whole image needs on top of what is prepared (`pools::need`, the one estimate)
                let need = whole_need(c, settings);
                let room = || engine::mem_budget::room(pools::platform::memory_available_now(), need.ram) && pools::platform::memory_pressure() != pools::platform::Pressure::Critical && (need.card == 0 || pools::gpu_device::room(need.card));
                let facts = detail_plan::IdleFacts {
                    full: [fw_px, fh_px],
                    since_view_change: now - self.view_changed_at,
                    settings_rest: self.detail_settings_since.as_ref().map_or(0.0, |(_, t)| now - t),
                    // (the browser: see the planner above)
                    allow_full: self.tab != Tab::Sensor && !pools::platform::memory_is_address_space(),
                    has_gain_map: c.loaded.facts.as_ref().is_some_and(|d| d.hdr_headroom.is_some()),
                    hovering: self.hover_shown().is_some_and(|(h, _)| h != settings),
                    settings,
                    whole: c.detail.as_ref().map(|(_, r, s)| detail_plan::Have { region: *r, settings: s }),
                    detail_pending: self.detail_pending,
                    full_job: self.full_job.as_ref().map(|(s, _, _)| s),
                    full_waiting: self.full_waiting.is_some(),
                    full_failed: self.full_failed.as_ref(),
                    blocked: now < self.detail_blocked_until,
                    ready: &ready,
                    room: &room,
                };
                if detail_plan::idle_whole(&plan, &facts) {
                    let edit = engine::jobs::EditStamp::current(&self.edit_generation);
                    let generation = self.open_generation.get() as usize;
                    self.full_job = Some((settings.clone(), edit.sent(generation), now));
                    log(&format!("full resolution {}: whole image prepared while fitted (view resting)", c.index));
                    self.worker.send(detail_job(c, settings, None, 1, generation, self.open_generation.clone(), edit, None));
                } else if self.full_job.is_none() && now - self.view_changed_at < rest + 0.1 {
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(0.25));
                }
            }
        }

        // Wide gamut and HDR are part of the drawing above (photo textures, see `photo_display.rs`): fit, zoomed, loupe,
        // with tools and dialogs over the image – nothing to place separately
        let sdr_detail = c.detail.as_ref().filter(|(_, _, ds)| needs_detail && ds == settings);
        let view_kind = match (holding.is_some(), sdr_detail) {
            (true, _) => "large (held)",
            (false, Some((t, _, _))) if t.wide => "detail (wide)",
            (false, Some(_)) => "detail",
            (false, None) if wide_id.is_some_and(|(_, hdr)| hdr) => "hdr",
            (false, None) if wide_id.is_some() => "wide",
            (false, None) => "interactive",
        };
        {
            let since = self.selected_at.filter(|(s, _)| *s == c.index).map(|(_, t)| now - t);
            let id = holding.as_ref().map_or(tex.id(), |t| t.id());
            self.browse.log_view(c.index, view_kind, id, since);
        }

        if overlay_clip && !(self.tab == Tab::Sensor && self.sensor_raw.ready()) {
            if let Some(clip) = &c.clip_tex {
                paint_src_quad(&clipped, clip.id(), full_src, &frame, rect, Color32::WHITE);
            }
        }
        // "Leuchtende Bereiche": where the HDR rendition goes above SDR white (switched on without an HDR display,
        // and by itself while the slider "HDR-Leuchtkraft" is dragged)
        let glow_on = (self.hdr_out.show_glow && !self.hdr_edr()) || hdr_output_ui::dragging(ui.ctx());
        if glow_on && !self.show_camera_jpeg && !self.show_before && self.tab != Tab::Sensor {
            if let Some(id) = self.hdr_out.glow_texture(c.index) {
                paint_src_quad(&clipped, id, full_src, &frame, rect, Color32::WHITE);
            }
        }
        // Sensor view (Bayer/X-Trans): overlays, mosaic, demosaic crop, values at the pointer
        if self.tab == Tab::Sensor && c.loaded.facts.is_some() && self.sensor_raw.ready() && !self.show_camera_jpeg && !self.show_before {
            let vis = rect.intersect(avail);
            let to_src = |p: egui::Pos2| {
                let u = (p - rect.min) / rect.size();
                frame.to_src([u.x, u.y])
            };
            let pts = [vis.left_top(), vis.right_top(), vis.right_bottom(), vis.left_bottom()].map(to_src);
            let (x0, x1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
            let (y0, y1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
            let (x0, y0) = (x0.max(0.0), y0.max(0.0));
            let (x1, y1) = (x1.min(fw_px as f32), y1.min(fh_px as f32));
            let px_per_px = rect.width() * ui.ctx().pixels_per_point() / frame.w;
            let (fw, fh) = (fw_px as f32, fh_px as f32);
            let ctx2 = ui.ctx().clone();
            self.sensor_raw.overlay(&ctx2, fw, fh, [x0, y0, x1 - x0, y1 - y0], px_per_px, |t, src, tint| paint_src_quad(&clipped, t.id(), src, &frame, rect, tint));
            self.sensor_raw.paint_pixels(&clipped, [x0, y0, x1-x0, y1-y0], fw, fh, |p| {
                let u = frame.from_src(p);
                rect.min + egui::vec2(u[0], u[1]) * rect.size()
            });
            self.sensor_raw.set_hover(resp.hover_pos().filter(|p| vis.contains(*p)).map(to_src), fw, fh);
            if let (Some(pos), Some(tip)) = (resp.hover_pos().filter(|p| vis.contains(*p)), self.sensor_raw.pixel_tip()) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                self.sensor_raw.paint_hover_pixel(&clipped, fw, fh, |p| {
                    let u = frame.from_src(p);
                    rect.min + egui::vec2(u[0], u[1]) * rect.size()
                });
                // Reuse the image response so the tooltip never intercepts image gestures.
                let mut anchor = resp.clone();
                anchor.id = resp.id.with("sensor-pixel-tip");
                anchor.rect = egui::Rect::from_min_size(pos + egui::vec2(8.0, 8.0), egui::vec2(1.0, 1.0));
                lr::hover_tip(ui, &anchor, &tip);
            } else {
                ui.ctx().data_mut(|d| d.remove_temp::<f64>(resp.id.with("sensor-pixel-tip").with("tipp-start")));
            }
        }
        if self.tab == Tab::Sensor && c.loaded.facts.is_some() && !self.show_camera_jpeg && !self.show_before {
            let vis = rect.intersect(avail);
            let sensor_z = self.sensor_raw.zoom_image();
            let wanted = if self.sensor_raw.ready() && self.sensor_raw.an.contains(&sensor_raw::Overlay::Mosaic) && sensor_z < 3.99 { Some(8.0) } else if self.sensor_raw.ready() && sensor_z < 0.99 { Some(1.0) } else { None };
            let status = self.sensor_raw.paint_status(&ui.painter().with_clip_rect(vis), vis, if wanted.is_some() { 115.0 } else { 0.0 });
            if let (Some(factor), Some(status)) = (wanted, status) {
                let button = egui::Rect::from_min_size(egui::pos2(status.right() + 4.0, status.center().y - 11.0), egui::vec2(105.0, 22.0));
                if ui.put(button, egui::Button::new(crate::tr("Hineinzoomen"))).clicked() {
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("sensor-zoom-request"), factor));
                }
            }
        }

        // Loupe (O): square at the mouse pointer showing 100 % at full resolution –
        // the rest stays fit. While full resolution loads, a magnified preview.
        // also in the zoomed image: the loupe then magnifies beyond the current step
        if self.loupe && self.crop_mode.is_none() && !self.show_camera_jpeg {
            if let Some(m) = resp.hover_pos().filter(|p| rect.contains(*p)) {
                let ppp = ui.ctx().pixels_per_point();
                let half = 130.0; // points
                let u = (m - rect.min) / rect.size();
                // Image at 100 %: 1 image pixel = 1 screen pixel (× loupe step); if the image is already
                // magnified more, at least twice the size of the view
                let current_scale = (rect.width() * ppp / frame.w).max(1e-3);
                let scale = if current_scale * 1.5 > self.loupe_scale { (2f32).powf((current_scale * 2.0).log2().ceil()).min(16.0) } else { self.loupe_scale };
                let size100 = egui::vec2(frame.w, frame.h) / ppp * scale;
                let rect100 = egui::Rect::from_min_size(m - egui::vec2(u.x, u.y) * size100, size100);
                let lens = egui::Rect::from_center_size(m, egui::vec2(half * 2.0, half * 2.0)).intersect(avail.shrink(2.0));
                let lp = painter.with_clip_rect(lens);
                lp.rect_filled(lens, 0.0, Color32::BLACK);
                paint_src_quad(&lp, tex_id, full_src, &frame, rect100, Color32::WHITE);
                // required crop in the source image
                let p = frame.to_src([u.x, u.y]);
                // some margin for rotation, more with perspective (locally stretched up to ≈ 2×)
                let r = half * ppp * if frame.has_perspective() { 2.5 } else { 1.5 } / scale;
                let (x0, y0) = ((p[0] - r).max(0.0).floor(), (p[1] - r).max(0.0).floor());
                let (x1, y1) = ((p[0] + r).min(fw_px as f32).ceil(), (p[1] + r).min(fh_px as f32).ceil());
                let need = darkroom_loupe::source_region([x0,y0,x1,y1],[fw_px,fh_px]);
                let mut sharp = false;
                if let Some((dtex, dr, ds)) = &c.detail {
                    if ds == settings {
                        dtex.paint(&lp, &frame, rect100, tint, f32::INFINITY);
                        sharp = contains(*dr, need);
                    }
                }
                if !sharp && !self.detail_pending && now >= self.detail_blocked_until && now - self.loupe_moved_at > 0.08 && !detail_ready(c, settings, None, gave_up) {
                    self.detail_wants_spp = Some(detail_plan::Extent::Whole);
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                } else if !sharp && !self.detail_pending && now >= self.detail_blocked_until && now - self.loupe_moved_at > 0.08 {
                    self.detail_pending = true;
                    // generous region so that small mouse movements do not need a rebuild
                    let r2 = r * 2.0;
                    let (x0, y0) = ((p[0] - r2).max(0.0).floor(), (p[1] - r2).max(0.0).floor());
                    let (x1, y1) = ((p[0] + r2).min(fw_px as f32).ceil(), (p[1] + r2).min(fh_px as f32).ceil());
                    let region = darkroom_loupe::source_region([x0,y0,x1,y1],[fw_px,fh_px]);
                    self.worker.send(detail_job(c, settings, Some(region), 1, self.open_generation.get() as usize, self.open_generation.clone(), engine::jobs::EditStamp::current(&self.edit_generation), None));
                }
                if ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                    self.loupe_moved_at = now;
                }
                painter.rect_stroke(lens, 0.0, egui::Stroke::new(2.0, crate::lr::overlay(200)), egui::StrokeKind::Outside);
                painter.rect_stroke(lens.expand(2.0), 0.0, egui::Stroke::new(1.0, Color32::from_black_alpha(160)), egui::StrokeKind::Outside);
                // Step at the bottom left of the loupe, shortly after switching on also the hint
                let pill = |at: egui::Pos2, align: egui::Align2, text: &str, alpha: f32| {
                    let g = painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(11.5), Color32::from_white_alpha((235.0 * alpha) as u8));
                    let r = align.anchor_size(at, g.size());
                    painter.rect_filled(r.expand2(egui::vec2(6.0, 3.0)), 0.0, Color32::from_black_alpha((150.0 * alpha) as u8));
                    painter.galley(r.min, g, crate::lr::TEXT_STRONG());
                };
                pill(lens.left_bottom() + egui::vec2(10.0, -8.0), egui::Align2::LEFT_BOTTOM, &format!("{:.0} %", scale * 100.0), 1.0);
                if !sharp {
                    pill(lens.right_bottom() - egui::vec2(10.0, 8.0), egui::Align2::RIGHT_BOTTOM, crate::tr("lädt …"), 0.8);
                }
                if self.loupe_hint_at == f64::NEG_INFINITY {
                    self.loupe_hint_at = now;
                }
                let age = now - self.loupe_hint_at;
                if age < 3.5 {
                    let a = (1.0 - ((age - 2.5) / 1.0).clamp(0.0, 1.0)) as f32;
                    pill(lens.center_bottom() + egui::vec2(0.0, 12.0), egui::Align2::CENTER_TOP, crate::tr("Scrollen: 100 · 200 · 400 %   ·   Esc beendet (O)"), a);
                }
                ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            }
        }
        // 1.7: the info bar at the top left in the photo (info_bar.rs)
        self.info_bar_at = Some((rect, avail));

        // the photo is shown: the loading spinner fades out – unless the picture for the current settings is still being
        // computed (a slider change whose render takes long: nothing computes long without a sign, user 12.12.2026)
        let edit_pending = self.rendering || self.preparing;
        quiet_spinner(&mut self.quiet_spinners[0], ui.ctx(), &painter, rect.intersect(avail), edit_pending, None, now);
        // Full resolution still loading: a small, quiet spinner at the bottom left of the photo ([`spinner_spot`]) –
        // only after a longer wait (`work_step::show_after`),
        // faded in and out (the image getting sharper is the actual signal; short loads show nothing)
        let area = rect.intersect(avail);
        {
            let want = detail_loading && self.zoom > 1.05 && self.detail_unsharp_since.is_some_and(|t| now - t > work_step::show_after());
            let dt = (now - self.detail_spinner.1).clamp(0.0, 0.1) as f32;
            let a = (self.detail_spinner.0 + if want { dt / 0.25 } else { -dt / 0.2 }).clamp(0.0, 1.0);
            self.detail_spinner = (a, now);
            if a > 0.0 {
                spinner(&painter, spinner_spot(area, &spinner_avoid(ui.ctx())), 6.5, now, a, None);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
            } else if detail_loading && self.zoom > 1.05 {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
            // Test hook GRAINEO_SPINNER_TEST=1 (only with GRAINEO_DATA_DIR): the spinner on very light, mid-grey and
            // very dark patches and at its place on the image, for screenshots of its visibility and place
            if engine::env::var_os("GRAINEO_SPINNER_TEST").is_some() && engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
                for (i, g) in [250u8, 128, 8].into_iter().enumerate() {
                    let c = area.left_top() + egui::vec2(18.0 + 40.0 * (i as f32 + 1.0), 18.0);
                    painter.rect_filled(egui::Rect::from_center_size(c, egui::vec2(36.0, 36.0)), 0.0, crate::lr::gray(g));
                    spinner(&painter, c, 6.5, now, 1.0, None);
                }
                // and at its real place (bottom left, clear of the mini equalizer and floating fields)
                spinner(&painter, spinner_spot(area, &spinner_avoid(ui.ctx())), 6.5, now, 1.0, None);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
            }
        }
        if self.quiet_spinners[0].0 > 0.0 || self.quiet_spinners[1].0 > 0.0 || self.detail_spinner.0 > 0.0 {
            work_step::spinner_tip(ui, area);
        }
        // the AI tools of the Masks tray at work (subject, people, click selection, removal): hint at the top edge
        if let Some(e) = self.current.as_ref().and_then(|c| self.entries.get(c.index)) {
            analysis_progress::image_hint(ui, &painter, area, &e.path);
        }
        // Refinement indicator at the bottom right
        if self.show_camera_jpeg {
            let pair_jpeg = self.current.as_ref().is_some_and(|c| self.lib.is_pair_jpeg(self.entries[c.index].image));
            badge(&painter, area, if pair_jpeg { crate::tr("Referenz: RAW · Esc beendet (⇧R)") } else { crate::tr("Referenz: Kamera-JPEG · Esc beendet (⇧R)") }, None);
        } else if self.look_compare.on {
            badge(&painter, area, crate::tr("Looks zum Vergleichen anklicken (bis zu drei) · Esc beendet"), None);
        } else {
            match self.refine {
                Refine::Working { since } => {
                    // The delay before the start counts too; slower near the end (in case it takes longer)
                    let t = ((now - since) / (self.spp_wait.max(SPP_DELAY_SECS) + self.spp_expected)).max(0.0);
                    let p = (if t < 0.9 { t } else { 0.9 + 0.09 * (1.0 - (-(t - 0.9) * 4.0).exp()) }) as f32;
                    // quiet spinner with a progress ring instead of words; the dwell of a weak computer before the
                    // base starts is no wait of the photo (it shows its preview): only "Rechenanzeige: Immer" shows it
                    let dwelling = self.spp_due.is_some_and(|d| d > now) && work_step::indicator() == work_step::Indicator::Long;
                    quiet_spinner(&mut self.quiet_spinners[1], ui.ctx(), &painter, area, !dwelling, Some(p), now);
                }
                Refine::Done { at } => {
                    // done: the bar fills up and fades out quietly
                    let age = now - at;
                    if age < 0.35 {
                        quiet_spinner(&mut self.quiet_spinners[1], ui.ctx(), &painter, area, false, Some(1.0), now);
                        ui.ctx().request_repaint();
                    } else {
                        self.refine = Refine::None;
                    }
                }
                Refine::None => {}
            }
        }

        // Place of the mouse pointer → values in the display at the top of the tray (hist_readout.rs)
        self.readout = None;
        // the one way from a point on the photo to its pixels, for every probe and loupe below (photo_point.rs)
        let shown = photo_point::Shown::new(rect, frame);
        {
            // the colour band of the mixer marks the hue under the pointer; its pipette takes a click (color_band.rs)
            let plain = self.crop_mode.is_none() && !self.compare && !self.show_before && !self.show_camera_jpeg && !self.wb_picker && !self.measure;
            // (the view holds the whole unturned frame: the pointer goes through the photo's frame, photo_point.rs)
            let uv = resp.hover_pos().filter(|p| plain && rect.contains(*p)).map(|p| shown.src_uv(p));
            let e = &self.entries[c.index];
            let span = shown.src_span(crate::scope_pointer::SPAN_PT);
            color_band::photo_pointer(ui.ctx(), e.image, e.copy.as_deref(), uv, span, resp.clicked());
            if color_band::picking(ui.ctx()) {
                badge(&painter, avail, crate::tr("Farbmischer-Pipette: Farbe im Foto anklicken · Esc beendet"), None);
            }
        }
        // a press that began elsewhere (a section header dragged across the photo, a slider of a panel) belongs to
        // that control: the photo modes (T, C, W) neither draw at the pointer nor take its input until it is let go
        let foreign_press = ui.input(|i| i.pointer.any_down()) && !resp.is_pointer_button_down_on();
        let mut wb_loupe = None;
        if wb_adjust::test_due(ui.ctx()) {
            self.wb_picker = true;
            photo_modes::activated(photo_modes::Mode::WhiteBalance);
        }
        let (wb_index, wb_doc) = (c.index, c.loaded.facts.clone());
        // test aid: the stand-in pointer of GRAINEO_ONIMAGE_TEST (W mode screenshots)
        let wb_test = self.wb_picker.then(|| on_image::test_pointer(rect)).flatten();
        if let Some(pos) = wb_test.or(resp.hover_pos()).filter(|p| rect.contains(*p) && self.crop_mode.is_none() && !(foreign_press && self.wb_picker)) {
            let u = (pos - rect.min) / rect.size();
            // the sensor preview's size (its pixels stay in the engine: the sample is measured there, `Job::WbProbe`)
            let [sw, sh] = c.loaded.previews.sensor_size;
            if let Some((px, py)) = (sw > 0).then(|| shown.pixel(pos, sw, sh)).flatten() {
                self.readout = Some([u.x, u.y]);
                if self.wb_picker {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                    let index = c.index;
                    let s = &self.entries[index].settings;
                    self.wb_pick.follow(index);
                    let side = self.wb_pick.side();
                    // ⇧: this spot together with the samples taken before (⇧-click)
                    let shift = ui.input(|i| i.modifiers.shift);
                    let request = engine::wb_probe::Request { at: [px, py], side, levels: wb_picker::levels(&c.loaded), taken: self.wb_pick.taken.clone(), shift, white_balance: s.white_balance.clone(), color_mode: s.color_mode.clone() };
                    let key = wb_picker::Key { doc: c.loaded.doc(), stand: c.loaded.previews.stand, request };
                    if let Some(job) = self.wb_pick.ask(&key, index) {
                        self.worker.send(job);
                    }
                    if resp.clicked() {
                        // applied once this spot is measured (now when it is, else when its answer arrives)
                        self.wb_pick.click(key);
                        wb_picker::apply_click(&mut self.wb_pick, &c.loaded, index, &mut self.entries[index].settings);
                    }
                    // the loupe: magnified image around the pointer with the sampled square and what a click sets (the
                    // newest measurement of this photo; it follows the pointer within a frame or two)
                    // each preview pixel is one flat block: all four corners sample the texel's middle (sharp, no smoothing)
                    if let Some(answer) = self.wb_pick.shown(c.loaded.doc()) {
                        let probe = wb_picker::Probe { sample: answer.sample, outcome: wb_picker::outcome(&c.loaded, &answer), samples: answer.samples };
                        wb_loupe = Some(wb_picker::paint_loupe(&painter, avail, pos, (px, py), (sw, sh), shown.axes(), side, &probe, |lp, r, x, y| {
                            let uv = egui::pos2((x as f32 + 0.5) / sw as f32, (y as f32 + 0.5) / sh as f32);
                            let mut mesh = egui::Mesh::with_texture(tex_id);
                            mesh.add_rect_with_uv(r, egui::Rect::from_min_max(uv, uv), Color32::WHITE);
                            lp.add(egui::Shape::mesh(mesh));
                        }));
                    }
                }
            }
        }
        // right drag: straighten line (as in "Crop & straighten"); a right click without moving opens the menu
        let line_ok = self.image_click_free(ui.ctx())
            && !self.darkroom_active()
            && !self.show_camera_jpeg
            && self.hover_shown().is_none()
            && !(self.show_right && matches!(self.tool_rail_active(), workspace::ToolTab::Masks | workspace::ToolTab::Retouch | workspace::ToolTab::Merge));
        let line = self.right_line.update(ui, &resp, &painter, rect, &frame, line_ok);
        if let Some(angle) = line.angle {
            let index = c.index;
            let (fw, fh) = (fw_px, fh_px);
            let s = &mut self.entries[index].settings;
            let crop = Frame::from_settings(s, fw, fh, cam);
            // a crop showing the margins of its correction ("Whole") keeps them (crop_bounds.rs)
            let (c2, a2) = crop_bounds::constrain(Frame { angle, ..crop }, crop_bounds::bounds(&crop, crop_bounds::shows_margins(&crop), false)).to_settings();
            s.crop = c2;
            s.crop_angle = a2;
            self.upright_msg = Some((crate::trf!("Begradigt: {a2}°", a2 = format!("{:+.2}", a2).de_comma()), ui.input(|i| i.time)));
        }
        if !line.suppress_menu {
            resp.context_menu(|ui| self.image_context_menu(ui));
        }
        self.measure_overlay(ui, &resp, &painter, rect, &frame);
        if self.crop_mode.is_some() {
            self.crop_overlay(ui, &resp, &painter, rect, tex_id);
        }
        if self.wb_picker {
            let text = if wb_adjust::tint_step() {
                crate::tr("Tönung · Klick: neutral · Rad: ändern · Esc beendet")
            } else {
                crate::tr("Temperatur · Klick: neutral · Rad: ändern · W: Tönung · Esc beendet")
            };
            badge(&painter, avail, text, None);
            // white balance on the photo (wb_adjust.rs): wheel and drag change the temperature, after W again the tint
            let pointer = wb_test.or(resp.hover_pos().or(resp.interact_pointer_pos())).filter(|p| rect.contains(*p) && avail.contains(*p) && !foreign_press);
            wb_adjust::photo_mode(ui, &resp, &painter, avail, pointer, wb_loupe, wb_adjust::Kind::of(wb_doc.as_ref()), wb_index, &mut self.entries[wb_index].settings);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.wb_picker = false;
            }
        } else {
            self.wb_pick.taken.clear();
            self.wb_pick.image = None;
            wb_adjust::reset();
        }
        {
            // the pixel under the pointer for the tone equalizer graph (tone_eq_ui.rs): position in the whole image
            let plain = self.crop_mode.is_none() && !self.compare && !self.show_before && !self.show_camera_jpeg && !self.wb_picker;
            let at = resp.hover_pos().filter(|p| plain && !foreign_press && rect.contains(*p) && avail.contains(*p)).map(|p| shown.src_uv(p));
            // the neighbourhood of the spatial mean (scope_pointer::SPAN_PT screen points) in the same fractions
            let span = shown.src_span(crate::scope_pointer::SPAN_PT);
            // the same place for the readout of the display and its RAW clipping (histogram_pin.rs, raw_clip.rs): the
            // view and the clipping map hold the whole unturned frame, so the place is given in its fractions
            let probe_uv = match crate::hist_readout::test_pointer() {
                Some(crate::hist_readout::TestPointer::Photo(u, v)) => Some([u, v]),
                _ => self.readout,
            };
            self.readout_src = probe_uv.map(|[u, v]| (shown.src_uv(rect.min + egui::vec2(u, v) * rect.size()), span));
            let index = self.current.as_ref().unwrap().index;
            tone_eq_ui::photo_pointer(ui.ctx(), index, at, span);
            let pointer = resp.hover_pos().or(resp.interact_pointer_pos()).filter(|p| plain && !foreign_press && rect.contains(*p) && avail.contains(*p));
            // test aid: the stand-in pointer of GRAINEO_TONE_EQ_TEST also gets the ring (screenshots)
            let stand_in = tone_eq_ui::test_pointer().map(|uv| shown.screen_of(uv)).filter(|p| plain && avail.contains(*p));
            let pointer = stand_in.or(pointer);
            let alive = plain && self.tab == Tab::Develop && !self.darkroom.active && !self.measure && !self.loupe;
            tone_eq_ui::photo_mode(ui, &resp, &painter, avail, index, pointer, at, alive, &mut self.entries[index].settings);
            // colours on the photo (C, color_adjust.rs)
            let real = resp.hover_pos().or(resp.interact_pointer_pos()).filter(|p| plain && !foreign_press && rect.contains(*p) && avail.contains(*p));
            let foreign_photo = self.current.as_ref().is_some_and(|c| c.loaded.facts.is_some());
            let e = &mut self.entries[index];
            color_adjust::photo_mode(ui, &resp, &painter, avail, &shown, index, (e.image, e.copy.as_deref()), real, alive, foreign_photo, &mut e.settings);
        }
        if self.crop_mode.is_none() && !self.compare && !self.show_before && !self.show_camera_jpeg && !self.measure && !self.wb_picker {
            let index=self.current.as_ref().unwrap().index;
            masks_ui::overlay(ui,&resp,&painter,rect,&frame,[fw_px as f32,fh_px as f32],&mut self.entries[index].settings.local,index);
            { let view = crate::photo_copy::view_of(self.entries[index].image, self.entries[index].copy.as_deref()); let st = &mut self.entries[index].settings; retouch_ui::overlay(ui,&resp,&painter,rect,&frame,[fw_px as f32,fh_px as f32],&mut st.spots,&mut st.red_eyes,index,view); remove_ui::overlay(ui,&resp,&painter,rect,&frame,[fw_px as f32,fh_px as f32],&mut st.removals,index); }
            if let Some(mi) = self.merge_info() { hdr_paint::overlay(ui,&resp,&painter,rect,&frame,[fw_px as f32,fh_px as f32],&mi,avail); }
        }
        // Navigator: the whole photo small at the bottom right while it is larger than the view (navigator.rs)
        let nav = navigator::View { view: avail, image: rect, offset, allowed: self.crop_mode.is_none() && !self.darkroom_covers_image(), interactive: click_free };
        if let Some(pan) = navigator::show(ui, &nav, |p, r, tint| paint_src_quad(p, peek.unwrap_or(tex_id), full_src, &frame, r, tint)) {
            if pan != self.pan {
                self.pan = pan;
                self.view_changed_at = now;
                ui.ctx().request_repaint();
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        // Content never wider than the panel: overlong lines are clipped instead of widening the whole
        // panel (otherwise everything slides out to the left)
        // Test hook: GRAINEO_SIDEBAR_SCROLL=<points> also scrolls the Sensor tray (screenshots of the whole tray)
        let ready = self.current.is_some();
        // 1.8: sections as cards (sections/card.rs), the tray's scroll area as every tray's (sections::host)
        crate::sections::host::TrayHost::new(ui).max_width().test_scroll(ui, "controls", ready).show(ui, |ui| {
            match self.tab {
                Tab::Develop => self.develop_controls(ui, workspace::ToolTab::Edit),
                // the sensor's sections are a tray as well (section_dock.rs)
                Tab::Sensor => section_dock::scope(ui, "sensor", |ui| self.sensor_controls(ui)),
                Tab::Export => {
                    self.export_controls(ui, false);
                }
                Tab::Library => {}
            }
            ((), false)
        });
    }

    fn develop_controls(&mut self, ui: &mut egui::Ui, split: workspace::ToolTab) {
        if self.current.is_none() {
            ui.label(crate::tr("Kein Foto geöffnet"));
            return;
        }
        // Film & Look shows the selection right away (without an intermediate step with histogram and card)
        if split == workspace::ToolTab::FilmLook {
            self.profile_browser_ui(ui);
            return;
        }
        // the tray's sections can be re-sorted, moved into zones and detached (section_dock.rs)
        let panel = match split {
            workspace::ToolTab::Edit => "edit",
            workspace::ToolTab::Masks => "masks",
            workspace::ToolTab::Retouch => "retouch",
            _ => "other",
        };
        section_dock::scope(ui, panel, |ui| self.develop_sections(ui, split));
        // the metadata of the file are in the Info panel ("Aufnahmedetails"), not repeated here
    }

    /// The Edit tray (and the tools Masks and Retouch, whose content has no sections of the register): the display at
    /// the top, then the sections, handed to the tray's dispatch (`sections::dispatch`) and drawn in the user's order.
    fn develop_sections(&mut self, ui: &mut egui::Ui, split: workspace::ToolTab) {
        use workspace::ToolTab;
        if self.current.is_none() {
            return;
        }
        // Display at the top (histogram header with clipping triangles, shooting data and values under the mouse
        // pointer); above the scroll area when pinned (histogram_pin.rs)
        let hist_drag = self.histogram_display(ui);
        // the display is a card of its own, the look row and the treatment the next one (sections/card.rs)
        crate::sections::card::split(ui);
        // several photos selected in the grid: "Apply to n photos" right below the histogram
        self.multi_band_slot(ui);
        // Develop with several selected photos and auto sync on: say so (auto_sync.rs)
        self.auto_sync_band(ui);
        // Film & Look: profile cards and – for film – its fine sliders; in "Edit" only one line
        if split == ToolTab::Edit {
            self.profile_row(ui);
            // 1.7: colour or black & white as a fixed row right below the look (it decides which sections appear)
            if let Some(c) = &self.current {
                let s = &mut self.entries[c.index].settings;
                // the whole width; the name "Behandlung" lives on in the tooltips
                lr::segmented_full_with_tips(ui, &mut s.monochrome, &[(false, crate::tr("Farbe")), (true, crate::tr("Schwarzweiß"))], &["Behandlung: Farbe", "Behandlung: Schwarzweiß"]);
            }
        }
        let Some(c) = &self.current else { return };

        let facts = c.loaded.facts.clone();
        let doc_id = c.loaded.doc();
        let lens_report = c.loaded.lens_report.clone();
        let wb_shot = c.loaded.cal.wb_name.clone();
        let wb_names: Vec<String> = c.loaded.cal.wb_presets.clone();
        let index = c.index;
        let uses_spp = develop::Session::uses_spp(&self.entries[index].settings);
        // Sigma's sharpening needs the detail image of the SPP base (Merrill only)
        let sigma_sharp_ok = uses_spp && !c.loaded.cal.is_prepared();
        // compact "Auto" in the headers of white balance and tone curve: the function of the auto row (run_auto)
        let (wb_auto_tip, curve_auto_tip) = (self.auto_tip(engine::auto::Auto::WhiteBalance), self.auto_tip(engine::auto::Auto::Curve));
        let binning_cal = c.loaded.cal.clone();
        let camera = c.loaded.cal.camera.clone();
        let long_edge = c.loaded.full_size[0].max(c.loaded.full_size[1]) as f32;
        let binning_default = binning_ui::default_for(&binning_cal);
        // Lens correction as in SPP: Merrill only (SPP base), profile from the lens data used by SPP
        let lens_ok = !c.loaded.cal.is_prepared();
        let lens_path = self.entries[index].path.clone();
        let lens_profile = if lens_ok {
            self.lens_profiles.entry(lens_path.clone()).or_insert_with(|| develop::lens::profile_name(&lens_path)).clone()
        } else {
            None
        };
        // camera and lens for the lens assignment (own profiles); none for finished images (JPEG, HEIC …)
        let lens_ident = match &facts {
            Some(doc) if doc.finished => None,
            Some(doc) => Some(engine::lens_identity::Identity::new(doc.maker.clone(), doc.model.clone(), doc.lens.clone())),
            None => Some(engine::lens_identity::Identity::foveon(&c.loaded.cal.camera, &lens_path)),
        };
        let s = &mut self.entries[index].settings;
        if let Some((region, dx)) = hist_drag {
            let delta = region.slider_delta(dx as f64);
            let was_neutral = s.shadow == 0.0 && s.highlight == 0.0;
            if region != lr::HistRegion::Exposure && delta != 0.0 {
                develop::process::shadows_highlights_touched(s, was_neutral);
            }
            match region {
                lr::HistRegion::Shadows => s.shadow = (s.shadow + delta).clamp(-2.0, 2.0),
                lr::HistRegion::Exposure => s.exposure = (s.exposure + delta).clamp(-3.0, 3.0),
                lr::HistRegion::Highlights => s.highlight = (s.highlight + delta).clamp(-2.0, 2.0),
            }
        }
        // the neutral values of this photo's sliders and resets (finished images: without noise reduction)
        let d = crate::camera_defaults::neutral(facts.as_ref().is_some_and(|f| f.finished));
        if s.view != View::Developed {
            ui.colored_label(Color32::YELLOW, crate::tr("Sensoransicht aktiv – Regler wirken erst wieder in der Entwicklung."));
            if ui.button(crate::tr("Zur Entwicklung")).clicked() {
                s.view = View::Developed;
            }
        }

        if split == ToolTab::Masks {
            // the masks card (overlay row and list, pinned above the scroll area or here) and the rest (masks_ui.rs)
            self.masks_tray(ui, index);
            return;
        }
        if split == ToolTab::Retouch {
            let path = self.entries[index].path.clone();
            let s = &mut self.entries[index].settings;
            retouch_ui::panel(ui, &mut s.spots, &mut s.red_eyes, index);
            if let Some(i) = remove_ui::panel(ui, &mut s.removals, &path, index) {
                remove_ui::start(ui.ctx(), &path, s, i);
            }
            return;
        }
        // the sections in the order they are shown (sections::dispatch): each closure draws its section and what
        // belongs to it
        let mut tray = crate::sections::dispatch::Tray::<EditPass>::new();
        // slider favourites (favorites.rs): their own section, at the top by default
        tray.add(crate::favorites::TITLE, |ui, cx: &mut EditPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            crate::favorites::section(ui, s, facts.as_ref());
            // other cameras: the note about the initial values below it (it moves with it)
            if facts.is_some() {
                raw_app::lightroom_hint(ui, s);
            }
        });
        // 1.7 (reordered tray): white balance, tone, presence; no category bands (sections move freely)
        if let Some(doc) = &facts {
            // Non-Sigma RAW: own sections (Lightroom-compatible sliders)
            tray.add("Weißabgleich", |ui, cx: &mut EditPass| {
                let EditPass { app: this, auto } = cx;
                let s = &mut this.entries[index].settings;
                if raw_app::white_balance(ui, s, doc, &mut this.wb_picker, wb_auto_tip.clone()) {
                    *auto = Some(engine::auto::Auto::WhiteBalance);
                }
            });
            tray.add("Tonwert", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                if raw_app::tone(ui, s, doc) {
                    this.run_auto_task(engine::auto::AutoTask::Tone);
                }
            });
            tray.add("Präsenz", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                raw_app::presence(ui, s, doc);
            });
        } else {
            tray.add("Weißabgleich", |ui, cx: &mut EditPass| {
                let EditPass { app: this, auto } = cx;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
                use develop::settings::Section;
                let mut wb_picker = this.wb_picker;
                let wb_changed = !s.wb_is_default();
                // White balance: one drop-down list (as shot, camera presets) with the picker beside it; temperature and
                // tint folded under "Feineinstellung"
                let was = bp.off(Section::WhiteBalance);
                let mut off = was;
                let wb_summary = format!("{} · {}", signed2(s.wb_temp), signed2(s.wb_tint));
                let wb_head = crate::sections::Section::new("Weißabgleich").changed(wb_changed).switch(&mut off).auto(engine::auto::Auto::WhiteBalance, wb_auto_tip.clone()).show(ui, |ui| {
                    let label = |n: &str| -> &'static str { match n {
                        "Auto" => crate::tr("Automatisch"),
                        "AutoLSP" => crate::tr("Automatisch (natürlich)"),
                        "Sunlight" => crate::tr("Tageslicht"),
                        "Shade" => crate::tr("Schatten"),
                        "Overcast" => crate::tr("Bewölkt"),
                        "Incandescent" => crate::tr("Glühlampe"),
                        "Fluorescent" => crate::tr("Leuchtstofflampe"),
                        "Flash" => crate::tr("Blitz"),
                        "Custom" => crate::tr("Eigener Weißabgleich (Kamera)"),
                        _ => "",
                    } };
                    let icon = |n: &str| -> lr::Icon { match n {
                        "Auto" | "AutoLSP" => lr::Icon::Auto,
                        "Sunlight" => lr::Icon::Sun,
                        "Shade" => lr::Icon::Shade,
                        "Overcast" => lr::Icon::Cloud,
                        "Incandescent" => lr::Icon::Bulb,
                        "Fluorescent" => lr::Icon::Tube,
                        "Flash" => lr::Icon::Flash,
                        _ => lr::Icon::Custom,
                    } };
                    let custom = s.wb_mult != [1.0; 3];
                    let shot = crate::trf!("Wie Aufnahme ({a})", a = match label(&wb_shot) { "" => wb_shot.as_str(), l => l });
                    let mut items: Vec<(lr::Icon, &str)> = vec![(lr::Icon::Camera, shot.as_str())];
                    for n in &wb_names {
                        items.push((icon(n), match label(n) { "" => n.as_str(), l => l }));
                    }
                    let selected = if custom {
                        None
                    } else {
                        match &s.white_balance {
                            None => Some(0),
                            Some(n) => wb_names.iter().position(|m| m == n).map(|i| i + 1),
                        }
                    };
                    let (picked, picker) = lr::icon_select(ui, "wb", "", &items, selected, (lr::Icon::Picker, "Eigener"), lr::Icon::Picker, wb_picker, &lr::with_shortcut("Pipette: neutrale Bildstelle anklicken", "eyedropper"));
                    if picker {
                        wb_picker = !wb_picker;
                        if wb_picker {
                            photo_modes::activated(photo_modes::Mode::WhiteBalance);
                        }
                    }
                    if let Some(i) = picked {
                        s.white_balance = if i == 0 { None } else { Some(wb_names[i - 1].clone()) };
                        s.wb_mult = [1.0; 3];
                        wb_picker = false;
                    }
                    let fine = s.wb_temp != 0.0 || s.wb_tint != 0.0;
                    lr::fold_summary(ui, "wb-fine", "Feineinstellung", &wb_summary, fine, |ui| {
                        slider_registry::draw(ui, "white_balance.temperature", s, None);
                        slider_registry::draw(ui, "white_balance.tint", s, None);
                    });
                });
                let reset_wb = wb_head.reset;
                if wb_head.action {
                    *auto = Some(engine::auto::Auto::WhiteBalance);
                }
                section_switched(s, &mut bp, Section::WhiteBalance, was, off);
                this.wb_picker = wb_picker;
                if reset_wb {
                    s.white_balance = None;
                    s.wb_mult = d.wb_mult;
                    s.wb_temp = 0.0;
                    s.wb_tint = 0.0;
                }
                s.bypass = bp;
            });
            tray.add("Tonwert", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
                use develop::settings::Section;
                let tone_changed = s.exposure != d.exposure
                    || s.contrast != d.contrast
                    || s.highlight != d.highlight
                    || s.shadow != d.shadow
                    || s.fill_light != d.fill_light
                    || s.hdr != d.hdr;
                // Tone: "Automatisch" in the header (fixed place)
                let was = bp.off(Section::Tone);
                let mut off = was;
                let tone_head = crate::sections::Section::new("Tonwert").changed(tone_changed).switch(&mut off).auto(engine::auto::Auto::Tone, crate::sections::api::auto_tip(engine::auto::Auto::Tone, "Tonwert automatisch")).show(ui, |ui| {
                    // With film, the film curve replaces Sigma's tone curve: contrast, highlights, shadows have no effect
                    // (the register dims them, slider_registry.rs)
                    for id in ["tone.exposure", "tone.contrast", "tone.highlights", "tone.shadows", "tone.fill_light"] {
                        slider_registry::draw(ui, id, s, None);
                    }
                    // HDR rendition: gain map on export (the Foveon preview stays SDR); automatic with "HDR-Leuchtkraft automatisch an" (X3F always reaches past white)
                    hdr_output_ui::section(ui, s, develop::HdrOutput::default_on());
                });
                let reset_tone = tone_head.reset;
                section_switched(s, &mut bp, Section::Tone, was, off);
                if reset_tone {
                    s.exposure = d.exposure;
                    s.contrast = d.contrast;
                    s.highlight = d.highlight;
                    s.shadow = d.shadow;
                    s.fill_light = d.fill_light;
                    // the HDR row has no group heading of its own: the section header resets it
                    s.hdr = d.hdr;
                }
                s.bypass = bp;
                // "Automatisch": measured by the engine on the photo's previews (`Job::Auto`), as ⌘U
                if tone_head.action {
                    this.run_auto_task(engine::auto::AutoTask::Tone);
                }
            });
            tray.add("Präsenz", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
                use develop::settings::Section;
                let presence_changed = s.dehaze != d.dehaze || s.sky_protect != d.sky_protect || s.vibrance != d.vibrance || s.saturation != d.saturation;
                // Presence: a section of its own (1.7, below tone by default); its switch also
                // switches dehaze off. Clarity stands in "Details" since 1.8.
                let was = bp.off(Section::Presence);
                let mut off = was;
                let reset_presence = crate::sections::Section::new("Präsenz").changed(presence_changed).switch(&mut off).show(ui, |ui| {
                    for id in ["presence.dehaze", "presence.sky_protect", "presence.vibrance", "presence.saturation"] {
                        slider_registry::draw(ui, id, s, None);
                    }
                }).reset;
                section_switched(s, &mut bp, Section::Presence, was, off);

                if reset_presence {
                    s.dehaze = d.dehaze;
                    s.sky_protect = d.sky_protect;
                    s.vibrance = d.vibrance;
                    s.saturation = d.saturation;
                }
                s.bypass = bp;
            });
        }

        // Tone equalizer: exposure per brightness zone (all cameras), before the creative tone curve
        tray.add(tone_eq_ui::TITLE, |ui, cx: &mut EditPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            let mut bp = s.bypass;
            tone_eq_ui::section(ui, s, index, &mut bp.tone_eq);
            s.bypass = bp;
        });

        // Tone curve (point curve) on the output values
        tray.add("Gradationskurve", |ui, cx: &mut EditPass| {
            let EditPass { app: this, auto } = cx;
            let s = &mut this.entries[index].settings;
            let mut bp = s.bypass;
            let curve_changed = !s.tone_curve.is_identity() || s.tone_curve != d.tone_curve;
            let mut ch = this.curve_channel;
            let out_hist = this.current.as_ref().and_then(|c| c.out_hist.as_ref());
            let mut curve_task: Option<bool> = None;
            let curve_head = crate::sections::Section::new("Gradationskurve").default_open(engine::env::var_os("GRAINEO_CURVE_OPEN").is_some()).changed(curve_changed).switch(&mut bp.curve).auto(engine::auto::Auto::Curve, curve_auto_tip).show(ui, |ui| {
                // R1: the label in the row of the segments
                lr::labeled_segmented(ui, "Kanal", &mut ch, &[(0, "RGB"), (1, "Rot"), (2, "Grün"), (3, "Blau")], lr::SegRow { fill: true, ..lr::SegRow::DEFAULT });
                ui.add_space(4.0);
                lr::tone_curve(ui, &mut s.tone_curve, ch, out_hist);
                // automatic black and white point from the histogram (curve_auto.rs); one click = one ⌘Z
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(out_hist.is_some(), |ui| {
                        let a = lr::secondary_button(ui, None, "Auto (Helligkeit)");
                        lr::tip_key(ui, &a, crate::tr("Schwarz- und Weißpunkt aus dem Histogramm"), "curve_auto_brightness");
                        let b = lr::secondary_button(ui, None, "Auto (RGB)");
                        lr::tip_key(ui, &b, crate::tr("Je Kanal, gleicht Farbstiche aus"), "curve_auto_rgb");
                        // test aid (own data folder only): GRAINEO_CURVE_AUTO=brightness|rgb clicks the button once
                        let hook = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_CURVE_AUTO").ok());
                        static AUTO_HOOK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                        let hook = hook.filter(|_| out_hist.is_some() && !AUTO_HOOK.swap(true, Ordering::Relaxed));
                        if out_hist.is_some() {
                            if hook.as_deref() == Some("rgb") || b.clicked() {
                                curve_task = Some(true);
                            } else if hook.is_some() || a.clicked() {
                                curve_task = Some(false);
                            }
                        }
                    });
                });
            });
            let reset_curve = curve_head.reset;
            this.curve_channel = ch;
            if curve_head.action {
                *auto = Some(engine::auto::Auto::Curve);
            }
            if reset_curve {
                s.tone_curve = d.tone_curve.clone();
            }
            s.bypass = bp;
            // the curve's auto buttons run in the engine like the auto row (`Job::Auto`), one press = one ⌘Z
            if let Some(rgb) = curve_task {
                this.run_auto_task(engine::auto::AutoTask::Curve { rgb });
            }
        });

        // Blown highlights (formerly "Farbstiche"): Sigma's neutral highlights, highlight colour and detail; the
        // reconstruction of other RAWs. Collapsed by default; not for finished images (nothing to reconstruct).
        let recovery = facts.as_ref().is_some_and(|doc| doc.recovery_available());
        if facts.is_none() || recovery {
            tray.add("Ausgebrannte Lichter", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
            use develop::settings::Section;
            let dr = develop::settings::RawAdjust::default();
            let casts_changed = s.highlight_neutralize != d.highlight_neutralize
                || s.highlight_colour != d.highlight_colour
                || s.highlight_structure != d.highlight_structure
                || s.raw.highlight_recovery != dr.highlight_recovery;
            let was = bp.off(Section::Highlights);
            let mut off = was;
            let reset_casts = crate::sections::Section::new("Ausgebrannte Lichter").default_open(engine::env::var_os("GRAINEO_CASTS_OPEN").is_some()).changed(casts_changed).switch(&mut off).show(ui, |ui| {
                if recovery {
                    raw_app::recovery(ui, s, facts.as_ref().is_some_and(|doc| doc.sensor == raw::Sensor::Linear));
                } else {
                    slider_registry::draw(ui, "highlights.neutralize", s, None);
                    crate::highlight_ui::sliders(ui, s, &lens_path);
                }
            }).reset;
            section_switched(s, &mut bp, Section::Highlights, was, off);
            if reset_casts {
                s.highlight_neutralize = d.highlight_neutralize;
                s.highlight_colour = d.highlight_colour;
                s.highlight_structure = d.highlight_structure;
                s.raw.highlight_recovery = dr.highlight_recovery;
            }
                s.bypass = bp;
            });
        }

        let monochrome = self.entries[index].settings.monochrome;
        if !monochrome {
            tray.add("Farbmischer", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
                let hsl_changed = s.hsl.iter().flatten().any(|&v| v != 0.0) || s.hsl_width != d.hsl_width;
                // the colour photo mode (C) shows its property in the band
                let mut tab = color_adjust::band_tab().unwrap_or(this.hsl_tab);
                let reset_hsl = crate::sections::Section::new("Farbmischer").changed(hsl_changed).switch(&mut bp.mixer).show(ui, |ui| {
                    // 1.8: one colour band instead of eight sliders per property (color_band.rs)
                    let smooth = develop::process::smooth_mixer(s);
                    if color_band::show(ui, &mut s.hsl, &mut s.hsl_width, smooth, &mut tab, index) {
                        // touched in 1.8: a process-2 edit takes the soft ranges (process.rs)
                        develop::process::mixer_touched(s, facts.is_some());
                    }
                }).reset;
                this.hsl_tab = tab;
                if reset_hsl {
                    s.hsl = d.hsl;
                    s.hsl_width = d.hsl_width;
                }
                s.bypass = bp;
            });
            // skin tones right after the colour mixer (a section of its own)
            tray.add(crate::skin_ui::TITLE, |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
                skin_ui::section(ui, s, &d, &mut bp.skin);
                s.bypass = bp;
            });
            // colour harmony after the skin tones, before colour grading (see harmony_ui)
            tray.add(crate::harmony_ui::TITLE, |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
                harmony_ui::section(ui, s, index, &mut bp.harmony);
                s.bypass = bp;
            });
        } else if facts.is_some() {
            // Black & white mix of other cameras: a section of its own since 1.7, as with Sigma
            tray.add("S/W-Mischung", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
                raw_app::bw_mix(ui, s, &mut bp.bw_mix);
                s.bypass = bp;
            });
        } else {
            tray.add("S/W-Mischung", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
                let mix_changed = s.mix != d.mix;
                let reset_mix = crate::sections::Section::new("S/W-Mischung").changed(mix_changed).switch(&mut bp.bw_mix).show(ui, |ui| {
                    // Triangle as in SPP: one point sets all three shares (sum 1), snaps to corners, edge midpoints, centre and edges
                    mix_triangle::show(ui, &mut s.mix);
                    ui.add_space(4.0);
                    // As with Sigma, the three shares always sum to 1: one slider moves the other two along in their previous ratio
                    for id in ["bw_layer_mix.bottom", "bw_layer_mix.middle", "bw_layer_mix.top"] {
                        slider_registry::draw(ui, id, s, None);
                    }
                    // Filters as in front of black & white film, as colour dots (sum = without filter)
                    let filters: Vec<(String, String, [f32; 3])> = presets::library()
                        .into_iter()
                        .flat_map(|c| c.presets)
                        .filter(|p| p.scope == presets::Scope::Mix)
                        .map(|p| (p.name.clone(), p.hint.clone(), p.settings.mix))
                        .chain([("Nur oben".to_string(), "Nur die obere Schicht – wie orthochromatischer Film".to_string(), [0.0, 0.0, 1.0])])
                        .collect();
                    let chip = |name: &str| -> Color32 { match name {
                        n if n.starts_with("Gelb") => Color32::from_rgb(0xe6, 0xcf, 0x3a),
                        n if n.starts_with("Orange") => Color32::from_rgb(0xe4, 0x8a, 0x2e),
                        n if n.starts_with("Rot") => Color32::from_rgb(0xd9, 0x47, 0x3f),
                        n if n.starts_with("Grün") => Color32::from_rgb(0x4f, 0xbf, 0x5a),
                        n if n.starts_with("Blau") => Color32::from_rgb(0x3f, 0x73, 0xe0),
                        "Nur oben" => Color32::from_rgb(0x7f, 0x9c, 0xd8),
                        _ => crate::lr::gray(0x9a),
                    } };
                    let tips: Vec<String> = filters.iter().map(|(n, h, _)| if h.is_empty() { n.clone() } else { format!("{n}: {h}") }).collect();
                    let items: Vec<(Color32, &str)> = filters.iter().zip(&tips).map(|((n, _, _), t)| (chip(n), t.as_str())).collect();
                    let selected = filters.iter().position(|(_, _, m)| s.mix == *m);
                    ui.add_space(2.0);
                    lr::field_label(ui, crate::tr("Filter"));
                    if let Some(i) = lr::color_chips(ui, "bw-filter", &items, selected) {
                        s.mix = filters[i].2;
                    }
                }).reset;
                if reset_mix {
                    s.mix = d.mix;
                }
                s.bypass = bp;
            });
        }

        tray.add("Farbtonung", |ui, cx: &mut EditPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            let mut bp = s.bypass;
            let grade_changed = s.grade_shadows[1] > 0.0 || s.grade_midtones[1] > 0.0 || s.grade_highlights[1] > 0.0 || s.grade_global[1] > 0.0 || s.grade_balance != 0.0 || !s.grade_fine.is_default();
            // one shared circle with shapes (grading_ui), the three wheels via the menu ⋮
            let grade_head = crate::sections::Section::new("Farbtonung").default_open(crate::grading_ui::test_open()).changed(grade_changed).switch(&mut bp.grading).menu_entries(crate::grading_ui::menu_entries()).show(ui, |ui| {
                crate::grading_ui::body(ui, s, &d, index);
                if crate::grading_ui::circle_view() {
                    lr::subheading(ui, "Alle Bereiche");
                    slider_registry::draw(ui, "color_grading.balance", s, facts.as_ref());
                    crate::process_ui::grade_transition(ui, s);
                    if develop::process::modern(s) {
                        crate::process_ui::grade_fine_saturation(ui, &mut s.grade_fine);
                    }
                } else {
                    slider_registry::draw(ui, "color_grading.balance", s, facts.as_ref());
                    // process 2 only: brilliance and saturation per tonal range, transition of the masks (develop::color_balance)
                    if develop::process::modern(s) {
                        crate::process_ui::grade_fine(ui, &mut s.grade_fine);
                    }
                }
            });
            let reset_grade = grade_head.reset;
            crate::grading_ui::menu_chosen(grade_head.menu_entry);
            if reset_grade {
                s.grade_shadows = d.grade_shadows;
                s.grade_midtones = d.grade_midtones;
                s.grade_highlights = d.grade_highlights;
                s.grade_global = d.grade_global;
                s.grade_balance = 0.0;
                s.grade_fine = d.grade_fine;
            }
            s.bypass = bp;
        });

        tray.add("Effekte", |ui, cx: &mut EditPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            let mut bp = s.bypass;
            let fx_changed = s.fade != 0.0 || s.vignette != 0.0 || s.grain_amount != 0.0 || crate::glow_ui::glow_changed(s);
            let reset_fx = crate::sections::Section::new("Effekte").changed(fx_changed).switch(&mut bp.effects).show(ui, |ui| {
                // a single slider: no group of its own (R1), so it stands above the groups
                slider_registry::draw(ui, "effects.fade", s, facts.as_ref());
                // the groups each with a switch of their own (user 03.12.2026), shown when the group is adjusted or off
                let vignette_changed = s.vignette != 0.0 || s.vignette_mid != d.vignette_mid;
                let (reset_vignette, _) = lr::subheading_switch(ui, "Vignette", vignette_changed, &mut bp.vignette, |ui| {
                    slider_registry::draw(ui, "effects.vignette", s, facts.as_ref());
                    slider_registry::draw(ui, "effects.vignette_mid", s, facts.as_ref());
                });
                if reset_vignette {
                    s.vignette = 0.0;
                    s.vignette_mid = d.vignette_mid;
                }
                let grain_changed = s.grain_amount != 0.0 || s.grain_size != d.grain_size || s.grain_rough != d.grain_rough;
                let (reset_grain, _) = lr::subheading_switch(ui, "Korn", grain_changed, &mut bp.grain, |ui| {
                    for id in ["effects.grain", "effects.grain_size", "effects.grain_rough"] {
                        slider_registry::draw(ui, id, s, facts.as_ref());
                    }
                });
                if reset_grain {
                    s.grain_amount = 0.0;
                    s.grain_size = d.grain_size;
                    s.grain_rough = d.grain_rough;
                }
                // glow of bright areas (1.8, glow_ui.rs)
                let (reset_glow, _) = lr::subheading_switch(ui, "Leuchten", crate::glow_ui::glow_changed(s), &mut bp.glow, |ui| crate::glow_ui::glow(ui, s));
                if reset_glow {
                    s.glow = d.glow;
                }
            }).reset;
            s.bypass = bp;
            if reset_fx {
                s.fade = 0.0;
                s.vignette = 0.0;
                s.vignette_mid = d.vignette_mid;
                s.grain_amount = 0.0;
                s.grain_size = d.grain_size;
                s.grain_rough = d.grain_rough;
                s.glow = d.glow;
                // resetting the section switches its groups back on as well
                (bp.vignette, bp.grain, bp.glow) = (false, false, false);
                s.bypass = bp;
            }
            s.bypass = bp;
        });

        // Layer mixer: Foveon layers freely onto R/G/B instead of Sigma's colour matrix (colour only;
        // in black & white the B&W mix applies), see develop::layers. Operated like a
        // classic channel mixer: choose an output channel, shares of the three layers in %.
        // Off by default (mainly for infrared conversions), can be enabled
        // under Preferences → Develop; an image with a mix always shows it so that it can be reset.
        let layers_visible = { let s = &self.entries[index].settings; prefs::layer_mixer_on() || s.layer_matrix.is_some() || engine::env::var_os("GRAINEO_LAYERS_OPEN").is_some() };
        if !monochrome && facts.is_none() && layers_visible {
            tray.add("Schichtmischer", |ui, cx: &mut EditPass| {
                let this = &mut *cx.app;
                let s = &mut this.entries[index].settings;
                let mut bp = s.bypass;
            use develop::layers;
            let layers_changed = s.layer_matrix.is_some();
            let row_id = egui::Id::unique("schichtmischer-ausgabe");
            let mut row: usize = ui.ctx().data(|dm| dm.get_temp(row_id)).unwrap_or(0);
            let reset_layers = crate::sections::Section::new("Schichtmischer").default_open(engine::env::var_os("GRAINEO_LAYERS_OPEN").is_some()).changed(layers_changed).switch(&mut bp.layers).show(ui, |ui| {
                ui.add_space(2.0);
                let mut sel = layers::PRESETS.iter().position(|(_, m)| *m == s.layer_matrix).unwrap_or(usize::MAX);
                if lr::choice(ui, "Vorgabe", &mut sel, &[(0, crate::tr("Kamera")), (1, crate::tr("Identität")), (2, "IR NRG"), (3, "R↔B")], "") {
                    s.layer_matrix = layers::PRESETS[sel].1;
                }
                ui.add_space(4.0);
                let on = s.layer_matrix.is_some();
                ui.add_enabled_ui(on, |ui| {
                    lr::choice(ui, "Ausgabe", &mut row, &[(0, "Rot"), (1, crate::tr("Grün")), (2, "Blau")], "");
                    let mut m = s.layer_matrix.unwrap_or(layers::IDENTITY);
                    let mut changed = false;
                    for (i, label) in ["aus Unten", "aus Mitte", "aus Oben"].iter().enumerate() {
                        let mut v = (m[row][i] * 100.0).round() as f64;
                        let tip = crate::tr("Anteil dieser Schicht am gewählten Ausgabekanal in Prozent");
                        if lr::slider_gradient(ui, label, &mut v, -100.0..=200.0, (layers::IDENTITY[row][i] * 100.0) as f64, 1.0, tip, [lr::GRADIENT_RED, lr::GRADIENT_GREEN, lr::GRADIENT_BLUE][i]) {
                            m[row][i] = v as f32 / 100.0;
                            changed = true;
                        }
                    }
                    let sum = (m[row].iter().sum::<f32>() * 100.0).round();
                    ui.label(egui::RichText::new(crate::trf!("Summe {sum} %", sum = format!("{:.0}", sum))).small().color(if sum == 100.0 { lr::TEXT_DIM() } else { lr::STATE_WARN() }));
                    if changed && on {
                        s.layer_matrix = Some(m);
                    }
                });
            }).reset;
            ui.ctx().data_mut(|dm| dm.insert_temp(row_id, row));
            if reset_layers {
                s.layer_matrix = d.layer_matrix;
            }
                s.bypass = bp;
            });
        }

        tray.add("Objektivkorrekturen", |ui, cx: &mut EditPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            // Remove fringing (Lightroom: Lens Corrections → Manual), a subgroup of the
            // lens corrections; applies to all cameras on the finished image (develop::defringe)
            let fringe_changed = s.defringe_purple_amount != d.defringe_purple_amount
                || s.defringe_purple_hue != d.defringe_purple_hue
                || s.defringe_green_amount != d.defringe_green_amount
                || s.defringe_green_hue != d.defringe_green_hue;
            // Lens corrections as in SIGMA Photo Pro: for Foveon cameras only chromatic
            // aberration (lens profile or manual red/blue).
            // Applies in the SPP base (recomputation ≈ 3 s), hence fixed rows without jumps.
            let lens_changed = s.ca_mode != d.ca_mode || s.ca_profile != d.ca_profile || s.ca_red != d.ca_red || s.ca_blue != d.ca_blue
                || s.raw.lens != d.raw.lens || s.raw.lens_distortion != d.raw.lens_distortion || s.raw.lens_vignette != d.raw.lens_vignette || s.raw.lens_ca != d.raw.lens_ca || s.raw.lens_image != d.raw.lens_image || s.raw.lens_profile != d.raw.lens_profile
                || s.raw.lens_manual_distortion != d.raw.lens_manual_distortion || s.raw.lens_manual_ca_red != d.raw.lens_manual_ca_red || s.raw.lens_manual_ca_blue != d.raw.lens_manual_ca_blue;
            let mut lens_off = s.bypass.lens;
            let reset_lens = crate::sections::Section::new("Objektivkorrekturen").default_open(engine::env::var_os("GRAINEO_LENS_OPEN").is_some()).changed(lens_changed || fringe_changed).switch(&mut lens_off).show(ui, |ui| {
                if let Some(f) = &facts {
                    raw_app::lens(ui, s, f, lens_report.as_ref(), lens_ident.as_ref());
                } else {
                    use develop::lens::CaMode;
                    // Sigma: the same layout (lens, profile line, switch, fine adjustment folded)
                    let (line, tip, found) = if !lens_ok {
                        (crate::tr("Kein Profil gefunden").to_string(), crate::tr("Nur für Merrill-Kameras").to_string(), false)
                    } else if s.monochrome {
                        (format!("{}: {}", crate::tr("Profil"), crate::tr("aus")), crate::tr("In Monochrom keine Korrektur").to_string(), true)
                    } else {
                        match &lens_profile {
                            Some(name) => {
                                let kind = if s.ca_mode == CaMode::Manual { crate::tr("von Hand") } else { crate::tr("Sigma-Objektivdaten") };
                                (format!("{}: {kind}", crate::tr("Profil")), name.clone(), true)
                            }
                            None => (crate::tr("Kein Profil gefunden").to_string(), crate::tr("Sigma-Objektivdaten nicht gefunden").to_string(), false),
                        }
                    };
                    // distortion and vignetting from a lens profile (lensfun, Adobe, own; every Foveon camera, applied to the
                    // base: develop::lens::correct_base); off unless switched on or a profile is assigned
                    let geo_pin = match &lens_ident {
                        Some(id) => lensprof::assign::effective(&id.maker, &id.model, id.lens.as_deref(), s.raw.lens_profile.as_deref()),
                        None => s.raw.lens_profile.clone(),
                    };
                    let geo_src = develop::lens::geometry_source(&lens_path, &develop::lens::GeoKey { pin: geo_pin.clone(), distortion: 100, vignette: 100, ca: true });
                    let geo_on = s.lens_geo_key_at(&lens_path).is_some() && geo_src.is_some();
                    let (line, tip, found) = match &geo_src {
                        Some(src) => {
                            let hand = match lens_ident.as_ref().map(|id| lensprof::assign::source(&id.maker, &id.model, id.lens.as_deref(), s.raw.lens_profile.as_deref())) {
                                Some(lensprof::assign::Source::Photo(p)) if !p.is_empty() => format!(" · {}", crate::tr("von Hand")),
                                Some(lensprof::assign::Source::Rule(p)) if !p.is_empty() => format!(" · {}", crate::tr("Vorgabe")),
                                _ => String::new(),
                            };
                            let short = raw_app::parts_short(Some(src), Some(src));
                            let tip = if lens_ok { format!("{}\n{tip}", raw_app::parts_tip(Some(src), Some(src))) } else { raw_app::parts_tip(Some(src), Some(src)) };
                            (format!("{}: {short}{hand}", crate::tr("Profil")), tip, true)
                        }
                        None => (line, tip, found),
                    };
                    let sigma_lens = raw_app::lens_label("SIGMA", &camera, lens_ident.as_ref().and_then(|i| i.lens.as_deref()));
                    raw_app::lens_head(ui, &sigma_lens, &line, &tip, found, lens_ident.is_some());
                    let mut on = geo_on;
                    ui.add_enabled_ui(geo_src.is_some(), |ui| {
                        if lr::choice(ui, "Profil", &mut on, &[(false, "Aus"), (true, "An")], "") {
                            s.raw.lens_image = Some(on);
                        }
                    });
                    if lens_ok {
                        // Merrill: Sigma's own correction of the colour fringes (lateral chromatic aberration)
                        ui.add_enabled_ui(!s.monochrome, |ui| {
                            lr::choice(ui, "Korrektur", &mut s.ca_mode, &[(CaMode::Off, "Aus"), (CaMode::Profile, crate::tr("Profil")), (CaMode::Manual, "Manuell")], "");
                        });
                    } else {
                        ui.add_enabled_ui(geo_on, |ui| {
                            lr::switch_label(ui, &mut s.raw.lens_ca, "Farbquerfehler entfernen");
                        });
                    }
                    let rd = develop::settings::RawAdjust::default();
                    let fine_changed = s.ca_profile != d.ca_profile || s.ca_red != d.ca_red || s.ca_blue != d.ca_blue || s.raw.lens_distortion != rd.lens_distortion || s.raw.lens_vignette != rd.lens_vignette;
                    raw_app::fine_fold(ui, fine_changed, |ui| {
                        ui.add_enabled_ui(geo_on, |ui| {
                            slider_registry::draw(ui, "lens.distortion", s, None);
                            slider_registry::draw(ui, "lens.vignetting", s, None);
                        });
                        if !lens_ok {
                            return;
                        }
                        ui.add_enabled_ui(lens_ok && !s.monochrome, |ui| {
                        // the register dims "Stärke" unless "Profil", red and blue unless "Manuell" is chosen
                        for id in ["lens.ca_profile", "lens.ca_red", "lens.ca_blue"] {
                            slider_registry::draw(ui, id, s, None);
                        }
                        });
                    });
                    ui.add_space(4.0);
                }
                let purple = |v: f32| Color32::from(egui::ecolor::Hsva::new(develop::defringe::purple_hue_deg(v) / 360.0, 0.65, 0.85, 1.0));
                let green = |v: f32| Color32::from(egui::ecolor::Hsva::new(develop::defringe::green_hue_deg(v) / 360.0, 0.65, 0.8, 1.0));
                if lr::subheading(ui, "Violette Säume") {
                    s.defringe_purple_amount = d.defringe_purple_amount;
                    s.defringe_purple_hue = d.defringe_purple_hue;
                }
                slider_registry::draw(ui, "lens.defringe_purple", s, facts.as_ref());
                ui.add_enabled_ui(s.defringe_purple_amount > 0.0, |ui| {
                    lr::hue_range(ui, "Farbton", &mut s.defringe_purple_hue, d.defringe_purple_hue, develop::defringe::MIN_SPAN, purple, "Welche Farbtöne als violetter Saum gelten");
                });
                if lr::subheading(ui, "Grüne Säume") {
                    s.defringe_green_amount = d.defringe_green_amount;
                    s.defringe_green_hue = d.defringe_green_hue;
                }
                ui.push_id("defringe-green", |ui| {
                    slider_registry::draw(ui, "lens.defringe_green", s, facts.as_ref());
                    ui.add_enabled_ui(s.defringe_green_amount > 0.0, |ui| {
                        lr::hue_range(ui, "Farbton", &mut s.defringe_green_hue, d.defringe_green_hue, develop::defringe::MIN_SPAN, green, "Welche Farbtöne als grüner Saum gelten");
                    });
                });
            }).reset;
            s.bypass.lens = lens_off;
            if reset_lens {
                s.defringe_purple_amount = d.defringe_purple_amount;
                s.defringe_purple_hue = d.defringe_purple_hue;
                s.defringe_green_amount = d.defringe_green_amount;
                s.defringe_green_hue = d.defringe_green_hue;
                s.ca_mode = d.ca_mode;
                s.ca_profile = d.ca_profile;
                s.ca_red = d.ca_red;
                s.ca_blue = d.ca_blue;
                s.raw.lens = d.raw.lens;
                s.raw.lens_distortion = d.raw.lens_distortion;
                s.raw.lens_vignette = d.raw.lens_vignette;
                s.raw.lens_ca = d.raw.lens_ca;
                s.raw.lens_image = d.raw.lens_image;
                s.raw.lens_profile = d.raw.lens_profile.clone();
                s.raw.lens_manual_distortion = d.raw.lens_manual_distortion;
                s.raw.lens_manual_ca_red = d.raw.lens_manual_ca_red;
                s.raw.lens_manual_ca_blue = d.raw.lens_manual_ca_blue;
            }
        });

        // Details split in two sections (1.7): "Details" (until 1.7 "Schärfen", collapsed) and noise (open; with
        // Foveon the more frequent topic). Both have their own switch; an edit stored with the former "Details" switch
        // keeps it. Since 1.8 clarity and texture stand here, below the detail graph (raw_app::clarity_texture).
        tray.add("Details", |ui, cx: &mut EditPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            use develop::settings::Section;
            let raw_nr = facts.as_ref().map(|doc| doc.noise_possible);
            let sharpen_changed = s.sharpening_differs(&d) || s.clarity != d.clarity || s.raw.texture != d.raw.texture;
            let was = s.bypass.off(Section::Sharpening);
            let mut off = was;
            // detail graph (1.8, detail_graph.rs): clarity, texture, sharpening and the noise reduction as one curve over
            // detail sizes; the sliders stay below it and in their sections
            let graph_photo = crate::detail_graph::Photo {
                long_edge,
                sigma: raw_nr.is_none(),
                texture: raw_nr.is_some(),
                iso: match facts.as_ref() {
                    Some(doc) => doc.iso.map(|v| v as f32),
                    None => Some(binning_cal.iso as f32),
                },
                // as known now (a finished image's noise model follows a noise reduction); the browser: from the opening
                layers: facts.as_ref().and_then(|doc| engine::doc_query::noise_layers(doc_id).unwrap_or(doc.noise_layers)),
                // the noise points are dragged as the sliders of the section "Rauschen" are: not while it is off or locked
                noise_off: s.bypass.off(Section::Noise),
                nr_locked: match raw_nr {
                    Some(possible) => !possible,
                    None => !s.denoise || binning_ui::noise_sliders_locked(&binning_cal, &lens_path).is_some() || binning_ui::classic_noise_locked(binning_cal.model, binning_cal.iso),
                },
                bands_locked: s.monochrome,
            };
            let reset_sharpen = crate::sections::Section::new("Details").menu_block(crate::detail_graph::menu).changed(sharpen_changed).switch(&mut off).show(ui, |ui| {
                let curve = crate::detail_graph::show_curve();
                if curve {
                    crate::detail_graph::show(ui, s, &graph_photo);
                }
                if !curve || crate::detail_graph::show_sliders() {
                    raw_app::clarity_texture(ui, s, facts.as_ref());
                }
                let sharp_row = ui.add_enabled_ui(sigma_sharp_ok, |ui| {
                    if raw_nr.is_some() {
                        return;
                    }
                    slider_registry::draw(ui, "sharpening.foveon", s, None);
                });
                if !sigma_sharp_ok && raw_nr.is_none() {
                    // greyed out: say why (binning_ui.rs)
                    let r = ui.interact(sharp_row.response.rect, ui.id().with("sigma-sharpness-locked"), egui::Sense::hover());
                    // below the row, as every tooltip (QA 11; it names "Zusätzlich schärfen", which it covers only while hovered)
                    lr::hover_tip(ui, &r, binning_ui::sigma_sharpness_locked_tip(binning_cal.is_prepared()));
                }
                // 1.8 (user 02.12.2026): the graph is the control of clarity, texture and the amount of sharpening; their
                // sliders only on request (menu ⋮ "Regler zusätzlich zeigen")
                if !curve || crate::detail_graph::show_sliders() {
                    slider_registry::draw(ui, "sharpening.amount", s, facts.as_ref());
                }
                // the extras of the sharpening in a fold, closed by default; close under the sharpening slider and with
                // air below, so it reads as part of "Sharpening" and not as the head of "Lens Blur" (user 10.12.2026)
                ui.add_space(-6.0);
                crate::detail_graph::sharpen_fold(ui, s);
                ui.add_space(10.0);
                // remove lens blur (1.8, glow_ui.rs)
                crate::glow_ui::lens_deblur(ui, s);
            }).reset;
            raw_app::switch_section(s, Section::Sharpening, was, off);
            if reset_sharpen {
                s.clarity = d.clarity;
                s.raw.texture = d.raw.texture;
                s.sigma_sharpness = d.sigma_sharpness;
                s.sharpen = d.sharpen;
                s.sharpen_radius = d.sharpen_radius;
                s.sharpen_mask = d.sharpen_mask;
                s.sharpen_method = d.sharpen_method;
                s.sharpen_noise = d.sharpen_noise;
                s.lens_deblur = d.lens_deblur;
            }
        });

        tray.add("Rauschen", |ui, cx: &mut EditPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            use develop::settings::Section;
            let raw_nr = facts.as_ref().map(|doc| doc.noise_possible);
            let nr_changed = s.denoise != d.denoise || s.detail_fine != d.detail_fine || s.detail_structure != d.detail_structure || s.nr_luma != d.nr_luma || s.nr_chroma != d.nr_chroma || s.quattro_detail != d.quattro_detail || s.binning != binning_default
                || s.raw.nr_luma != d.raw.nr_luma || s.raw.nr_luma_detail != d.raw.nr_luma_detail || s.raw.nr_color != d.raw.nr_color || s.raw.nr_color_detail != d.raw.nr_color_detail || s.raw.false_color != d.raw.false_color || s.raw.ai_denoise != d.raw.ai_denoise
                || s.raw.foveon_noise != d.raw.foveon_noise || s.noise_brake != d.noise_brake;
            let was = s.bypass.off(Section::Noise);
            let mut off = was;
            let reset_nr = crate::sections::Section::new("Rauschen").changed(nr_changed).switch(&mut off).show(ui, |ui| {
                if let Some(possible) = raw_nr {
                    // marker of the path for the test matrix (test_matrix.rs; recorded only there)
                    lr::remember_section("Rauschminderung");
                    // finished images: no noise reduction of their own (already developed data), only the noise brake
                    if possible || !facts.as_ref().is_some_and(|doc| doc.finished) {
                        raw_app::noise(ui, s, possible, facts.as_ref().is_some_and(|d| d.xtrans()), facts.as_ref());
                    }
                } else {
                    // Sigma's "noise reduction" is also Sigma's detail level (base and detail layer,
                    // base sharpness) – switching it off therefore also removes the typical Merrill sharpness
                    lr::remember_section("Rauschen & Foveon-Detail");
                    // two band sliders instead of the switch (detail_ui.rs); photos stored with the switch off keep it
                    if !crate::detail_ui::sliders(ui, s) {
                        ui.horizontal(|ui| {
                            lr::switch_label(ui, &mut s.denoise, "Foveon-Detail");
                            help::info(ui, "sigma-detail", "Foveon-Detail", &help::SIGMA_DETAIL);
                        });
                    }
                    // Quattro: adjustable from capture ISO 400 on (full chain); below it the noise reduction runs in the
                    // preparation (see `binning_ui::noise_sliders_locked`). Greyed out, the stored values stay and still apply.
                    let locked = binning_ui::noise_sliders_locked(&binning_cal, &lens_path);
                    // Classic below ISO 400: no adjustable noise reduction in the processing (greyed out, with the reason)
                    let classic_low = binning_ui::classic_noise_locked(binning_cal.model, binning_cal.iso);
                    // method: Sigma's sliders ("Standard") or the extended reduction (foveon_noise_ui.rs); in colour only
                    let calibrated = develop::foveon_noise_model::for_photo(&lens_path);
                    let extended = !s.monochrome && s.denoise && calibrated.is_some() && crate::foveon_noise_ui::mode(ui, s);
                    let low_iso = calibrated.is_some_and(|(_, iso)| iso <= develop::foveon_wavelet::LOW_ISO);
                    let sliders = ui.add_enabled_ui(s.denoise && (extended || (locked.is_none() && !classic_low)), |ui| {
                        if extended {
                            let r = ui.add_enabled_ui(!low_iso, |ui| {
                                slider_registry::draw(ui, "noise.foveon_luma", s, None);
                                slider_registry::draw(ui, "noise.foveon_color", s, None);
                            });
                            if low_iso {
                                let r = ui.interact(r.response.rect, ui.id().with("foveon-noise-low"), egui::Sense::hover());
                                lr::hover_tip(ui, &r, crate::tr("Bis ISO 200 bleibt das Foto wie bei Klassisch"));
                            }
                        } else {
                            slider_registry::draw(ui, "noise.luminance", s, None);
                            slider_registry::draw(ui, "noise.color", s, None);
                        }
                    });
                    if !extended && (locked.is_some() || classic_low) {
                        let r = ui.interact(sliders.response.rect, ui.id().with("nr-locked"), egui::Sense::hover());
                        let tip = match locked {
                            Some(lock) if !classic_low => binning_ui::noise_locked_tip(lock, s.nr_luma != 0.5 || s.nr_chroma != 0.5),
                            _ => binning_ui::CLASSIC_NOISE_TIP,
                        };
                        lr::hover_tip(ui, &r, tip);
                    }
                    // Quattro: detail step of the chain from capture ISO 400 on (binning_ui.rs)
                    binning_ui::detail_slider(ui, &binning_cal, &lens_path, s);
                    // Quattro at high ISO: binning per photo (binning_ui.rs)
                    binning_ui::switch(ui, &binning_cal, s);
                    // neural denoising after Sigma's noise reduction (ai_denoise_ui.rs); not with the extended reduction
                    // (the two exclude each other, see `Settings::spp_key_class`)
                    if !extended {
                        crate::ai_denoise_ui::section_sigma(ui, s, &lens_path);
                    }
                }
                // Noise brake as the last row (1.7, formerly under Shadows): it acts only when brightening (Sigma: Fill
                // Light; other cameras: exposure, shadows, whites or Fill Light, rawdev::render::brake_active), dimmed until then
                let (lifted, hint) = if facts.is_some() {
                    (s.exposure > 0.0 || s.shadow > 0.0 || s.raw.whites > 0.0 || s.fill_light > 0.0, "Wie stark Rauschen beim Aufhellen mitwächst.")
                } else {
                    (s.fill_light > 0.0, "")
                };
                raw_app::noise_brake(ui, &mut s.noise_brake, lifted, hint);
            }).reset;
            raw_app::switch_section(s, Section::Noise, was, off);
            if reset_nr {
                s.denoise = d.denoise;
                s.detail_fine = d.detail_fine;
                s.detail_structure = d.detail_structure;
                s.nr_luma = d.nr_luma;
                s.nr_chroma = d.nr_chroma;
                s.quattro_detail = d.quattro_detail;
                s.binning = binning_default;
                s.raw.nr_luma = d.raw.nr_luma;
                s.raw.nr_luma_detail = d.raw.nr_luma_detail;
                s.raw.nr_color = d.raw.nr_color;
                s.raw.nr_color_detail = d.raw.nr_color_detail;
                s.raw.false_color = d.raw.false_color;
                s.raw.ai_denoise = d.raw.ai_denoise;
                s.raw.foveon_noise = d.raw.foveon_noise;
                s.raw.foveon_noise_kept = d.raw.foveon_noise_kept;
                s.noise_brake = d.noise_brake;
            }
        });
        let mut cx = EditPass { app: self, auto: None };
        tray.run(ui, &mut cx);
        let auto = cx.auto;
        if let Some(a) = auto {
            self.run_auto(a, ui.input(|i| i.time));
        }
    }

    /// Measurement area: drag a rectangle (with the tool active) and draw the current area.
    fn measure_overlay(&mut self, ui: &egui::Ui, resp: &egui::Response, painter: &egui::Painter, rect: egui::Rect, frame: &Frame) {
        let Some(c) = &self.current else { return };
        let (index, [fw, fh]) = (c.index, c.loaded.full_size);
        let to_img = |p: egui::Pos2| {
            let u = ((p - rect.min) / rect.size()).clamp(egui::Vec2::ZERO, egui::Vec2::splat(1.0));
            let q = frame.to_src([u.x, u.y]);
            [q[0].clamp(0.0, fw as f32 - 1.0) as usize, q[1].clamp(0.0, fh as f32 - 1.0) as usize]
        };
        let to_screen = |x: usize, y: usize| {
            let u = frame.from_src([x as f32, y as f32]);
            rect.min + egui::vec2(u[0], u[1]) * rect.size()
        };
        if self.measure {
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            if resp.drag_started() {
                self.measure_start = resp.interact_pointer_pos();
            }
            if let (Some(a), Some(b)) = (self.measure_start, resp.interact_pointer_pos()) {
                if resp.dragged() {
                    painter.rect_stroke(egui::Rect::from_two_pos(a, b), 0.0, egui::Stroke::new(1.5, lr::ACCENT()), egui::StrokeKind::Middle);
                }
                if resp.drag_stopped() {
                    let (p, q) = (to_img(a), to_img(b));
                    let (x, y) = (p[0].min(q[0]), p[1].min(q[1]));
                    let (w, h) = (p[0].abs_diff(q[0]).max(2), p[1].abs_diff(q[1]).max(2));
                    self.measure_rect = Some((index, [x, y, w, h]));
                    self.measure_start = None;
                    if c.loaded.previews.sigma {
                        self.worker.send(Job::Stats { index, id: c.loaded.doc(), rect: [x, y, w, h] });
                    }
                }
            }
            badge(painter, rect.intersect(ui.clip_rect()), crate::tr("Messfeld: Rechteck aufziehen · Esc beendet (M)"), None);
        }
        if let Some((i, [x, y, w, h])) = self.measure_rect {
            // only while the tool is active (the values stay in the sensor section)
            if i == index && self.measure && self.measure_start.is_none() {
                let pts = vec![to_screen(x, y), to_screen(x + w, y), to_screen(x + w, y + h), to_screen(x, y + h)];
                painter.add(egui::Shape::closed_line(pts.clone(), egui::Stroke::new(2.5, Color32::BLACK)));
                painter.add(egui::Shape::closed_line(pts, egui::Stroke::new(1.2, crate::lr::TEXT_STRONG())));
            }
        }
    }

    /// The open photo has HDR on (its preview has an HDR rendition; Sigma photos only on export).
    fn toolbar_has_hdr(&self) -> bool {
        self.current.as_ref().is_some_and(|c| {
            let s = &self.entries[c.index].settings;
            c.loaded.facts.as_ref().is_some_and(|d| s.hdr.effective(d.hdr_auto(), s.film.is_active()).is_some())
        })
    }

    /// The window can show HDR (EDR display and float surface).
    fn hdr_edr(&self) -> bool {
        // GRAINEO_EDR=0: behave as without an HDR display (screenshots of the overlay)
        self.display.hdr_possible == Some(true) && photo_display::float_surface() && engine::env::var("GRAINEO_EDR").as_deref() != Ok("0")
    }

    /// Sun button / shortcut: on an HDR display normal ↔ glowing, otherwise the overlay "Leuchtende Bereiche".
    fn toggle_hdr_view(&mut self) {
        if self.hdr_edr() {
            self.display.hdr_on = !self.display.hdr_on;
        } else {
            self.hdr_out.show_glow = !self.hdr_out.show_glow;
        }
    }

    fn toolbar_flag(&mut self, flag: engine::meta::Flag, wanted: engine::meta::Flag) {
        let f = if flag == wanted { engine::meta::Flag::None } else { wanted };
        self.rate(rating::Change::Flag(f.as_i8()), false);
    }

    /// "MEHR": the hidden groups, one function per row with symbol and name; switched-on toggles get a check mark.
    fn toolbar_more(&mut self, ui: &mut egui::Ui, i: usize, hidden: &[toolbar_plan::Group]) {
        use toolbar_plan::Group;
        let resp = lr::more_button(ui);
        // test aid (own data folder only): GRAINEO_TOOLBAR_MORE=<s> opens this menu after s seconds (screenshots)
        let test_open = engine::env::var_os("GRAINEO_DATA_DIR").is_some()
            && engine::env::var("GRAINEO_TOOLBAR_MORE").ok().and_then(|v| v.parse::<f64>().ok()).is_some_and(|s| ui.input(|i| i.time) >= s);
        // room above the button inside the window: a taller menu scrolls inside
        let max_height = resp.rect.top() - ui.ctx().content_rect().top() - 24.0;
        egui::Popup::menu(&resp).align(egui::RectAlign::TOP_START).open_memory(test_open.then_some(egui::containers::SetOpenCommand::Bool(true))).show(|ui| {
            lr::tool_menu(ui, max_height, |ui, menu| {
            // every entry shows its keyboard shortcut (issue #17), from the same table as the tooltips
            let item = |ui: &mut egui::Ui, icon: Option<lr::Icon>, swatch: Option<Color32>, name: &str, key: &str, on: bool| -> bool {
                menu.row(ui, icon, swatch, name, key, on)
            };
            let key = |id: &str| crate::shortcuts::display(id);
            let meta = self.entries[i].meta.clone();
            for g in hidden {
                match g {
                    Group::Flag => {
                        if item(ui, Some(lr::Icon::CheckCircle), None, crate::tr("Als Auswahl markieren"), &key("pick"), meta.flag == engine::meta::Flag::Pick) {
                            self.toolbar_flag(meta.flag, engine::meta::Flag::Pick);
                        }
                        if item(ui, Some(lr::Icon::XCircle), None, crate::tr("Als abgelehnt markieren"), &key("reject"), meta.flag == engine::meta::Flag::Reject) {
                            self.toolbar_flag(meta.flag, engine::meta::Flag::Reject);
                        }
                        // one switch per kind of rating (issue #9)
                        for k in auto_advance::Kind::ALL {
                            if item(ui, Some(lr::Icon::CaretRight), None, crate::tr(k.label()), "", auto_advance::enabled_for(k)) {
                                auto_advance::toggle_kind(k);
                            }
                        }
                    }
                    Group::Stars => {
                        for n in 1..=5u8 {
                            if item(ui, Some(lr::Icon::Star), None, &crate::trf!("{n} Sterne", n = n), &crate::shortcuts::display_index("stars", n as usize), meta.rating == n) {
                                self.rate(rating::Change::Stars(if meta.rating == n { 0 } else { n }), false);
                            }
                        }
                    }
                    Group::Labels => {
                        let names = crate::label_names_ui::tips(false);
                        for e in 1..=5u8 {
                            if item(ui, None, Some(lr::LABEL(e)), &names[e as usize - 1], &crate::shortcuts::display_index("label", e as usize - 1), meta.label == e) {
                                self.rate(rating::Change::Label(if meta.label == e { 0 } else { e }), false);
                            }
                        }
                    }
                    Group::Rotate => {
                        if item(ui, Some(lr::Icon::RotCcw), None, crate::tr("Nach links drehen"), &key("rotate_left"), false) {
                            self.rotate_image(false);
                        }
                        if item(ui, Some(lr::Icon::RotCw), None, crate::tr("Nach rechts drehen"), &key("rotate_right"), false) {
                            self.rotate_image(true);
                        }
                    }
                    Group::Overlays => {
                        if item(ui, Some(lr::Icon::ImageSquare), None, crate::tr("Beurteilungsrahmen"), &key("assessment_frame"), assessment::on()) {
                            assessment::set_on(!assessment::on());
                        }
                        if item(ui, Some(lr::Icon::Smiley), None, crate::tr("Gesichter anzeigen"), "", self.show_faces) {
                            self.show_faces = !self.show_faces;
                        }
                        if item(ui, Some(lr::Icon::Crosshair), None, crate::tr("Fokusfeld der Kamera zeigen"), &key("focus_frame"), self.show_focus) {
                            self.toggle_focus();
                        }
                        if item(ui, Some(lr::Icon::Warning), None, crate::tr("Clipping-Warnung"), &key("clipping"), self.show_clipping) {
                            self.show_clipping = !self.show_clipping;
                        }
                        let (label, on) = if self.hdr_edr() { ("HDR-Anzeige", self.display.hdr_on) } else { ("Leuchtende Bereiche", self.hdr_out.show_glow) };
                        if self.toolbar_has_hdr() && item(ui, Some(lr::Icon::Sun), None, crate::tr(label), &key("hdr_glow"), on) {
                            self.toggle_hdr_view();
                        }
                        if item(ui, Some(lr::Icon::Info), None, crate::tr("Infoleiste im Foto"), &key("info_overlay"), self.info_level > 0) {
                            self.info_next();
                        }
                    }
                    Group::Darkroom => self.darkroom_tools_menu(ui, &item),
                    Group::View => {
                        let comparing = self.compare || (self.darkroom_active() && self.darkroom.compare.mode != crate::darkroom_compare::Mode::Off);
                        if item(ui, Some(lr::Icon::SplitH), None, crate::tr("Vergleichen"), &key("compare"), comparing) {
                            if self.darkroom_active() {
                                self.darkroom_choose_view(1);
                            } else {
                                self.compare = !self.compare;
                                self.show_before = false;
                                self.end_look_compare();
                            }
                        }
                        if !self.darkroom_active() && item(ui, Some(lr::Icon::Before), None, crate::tr("Vorher"), &key("before"), self.show_before) {
                            self.show_before = !self.show_before;
                            self.compare = false;
                        }
                    }
                    Group::ZoomButtons => {
                        if item(ui, Some(lr::Icon::ZoomOut), None, crate::tr("Einpassen"), &key("zoom"), self.zoom <= 1.001) {
                            self.set_zoom(1.0, detail_plan::ZoomWay::Menu);
                            self.pan = egui::Vec2::ZERO;
                        }
                        if item(ui, Some(lr::Icon::ZoomIn), None, "100 %", "", (self.zoom - self.one_to_one).abs() < 0.01) {
                            self.set_zoom(self.one_to_one.max(1.0), detail_plan::ZoomWay::Menu);
                        }
                    }
                }
                ui.separator();
            }
            if develop::process::outdated(&self.entries[i].settings) {
                if item(ui, Some(lr::Icon::ArrowCircleUp), None, &crate::process_ui::update_label(), "", false) {
                    self.update_process_one(i);
                }
            }
            });
        });
    }

    /// Zoom in the toolbar: − / percent menu / + (as in x3fuse). The percentages
    /// refer to 100 % = 1 image pixel per screen pixel.
    fn zoom_menu(&mut self, ui: &mut egui::Ui) {
        let comparing = self.compare_shown();
        self.zoom_menu_in(ui, comparing);
    }

    /// The zoom group; `comparing`: the comparison's own toolbar draws it (it holds the comparison taken out of the
    /// library meanwhile, so `compare_shown()` would say no – QA 5: "100 %" while every field was being computed).
    pub(crate) fn zoom_menu_in(&mut self, ui: &mut egui::Ui, comparing: bool) {
        use lr::{Cell, CellOn};
        let o = self.one_to_one.max(1e-3);
        let pct = self.zoom / o * 100.0;
        let fit_pct = 100.0 / o;
        let steps = self.zoom_steps();
        let to = |app: &mut Self, p: Option<f32>| match p {
            None => {
                app.set_zoom(1.0, detail_plan::ZoomWay::Menu);
                app.pan = egui::Vec2::ZERO;
            }
            Some(p) => app.set_zoom((o * p / 100.0).max(1.0), detail_plan::ZoomWay::Menu),
        };
        // 1.7: fit, −, the percentage (a click: fit ↔ 100 % like Z; the arrow lists the steps), + – one group of a
        // fixed width at a fixed place, laid out left to right whatever the surrounding layout
        let compact = self.zoom_compact;
        let (group, _) = ui.allocate_exact_size(egui::vec2(photo_toolbar::zoom_group_width(compact), lr::BAR_CELL), egui::Sense::hover());
        let cell = |x: f32, w: f32| egui::Rect::from_min_size(egui::pos2(x, group.top()), egui::vec2(w, lr::BAR_CELL));
        let mut x = group.left();
        let fit_tip = lr::with_shortcut("Einpassen", "image_zoom_fit");
        let (out_tip, in_tip) = (lr::with_shortcut("Verkleinern", "image_zoom_out"), lr::with_shortcut("Vergrößern", "image_zoom_in"));
        let cells_at = |ui: &mut egui::Ui, x: f32, salt: &str, c: (Cell, bool, &str), style: CellOn| -> bool {
            ui.scope_builder(egui::UiBuilder::new().max_rect(cell(x, lr::BAR_CELL)), |ui| lr::bar_cells(ui, salt, &[c], &[], lr::BAR_CELL, style).0.is_some()).inner
        };
        if !compact {
            if cells_at(ui, x, "zoom-fit", (Cell::Symbol(lr::Icon::FrameCorners, lr::TEXT()), self.zoom <= 1.001, fit_tip.as_str()), CellOn::Fill) {
                self.zoom_step(0);
            }
            x += lr::BAR_CELL + lr::BAR_CELL_GAP;
            if cells_at(ui, x, "zoom-out", (Cell::Symbol(lr::Icon::ZoomOut, lr::TEXT()), false, out_tip.as_str()), CellOn::Fill) {
                self.zoom_step(-1);
            }
            x += lr::BAR_CELL + lr::BAR_CELL_GAP;
        }
        // the comparison: fitted, the focused field's own scale ("–" while it is being computed)
        let label = if comparing && self.zoom <= 1.001 { self.cmp.fit_pct.map_or_else(|| "– %".to_string(), |p| format!("{p:.0} %")) } else { zoom_label(self.zoom <= 1.001, fit_pct, pct) };
        let pct_rect = cell(x, PCT_W);
        let resp = ui.interact(pct_rect, ui.scope_id().with("zoom-pct"), egui::Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(pct_rect, lr::RADIUS_INNER, lr::HOVER_FILL());
        }
        let font = egui::TextStyle::Body.resolve(ui.style());
        ui.painter().text(pct_rect.center(), egui::Align2::CENTER_CENTER, &label, font, if resp.hovered() { lr::TEXT_STRONG() } else { lr::TEXT() });
        lr::hover_tip(ui, &resp, &lr::with_shortcut("Zoom umschalten", "zoom"));
        if resp.clicked() {
            if comparing {
                if self.zoom > 1.001 { to(self, None) } else { self.compare_zoom_key(None) }
            } else if !self.zoom_to_focus() {
                self.toggle_zoom();
            }
        }
        x += PCT_W;
        // the steps: a small arrow next to the percentage
        let steps_rect = cell(x, STEPS_W);
        let sresp = ui.interact(steps_rect, ui.scope_id().with("zoom-steps"), egui::Sense::click());
        if sresp.hovered() {
            ui.painter().rect_filled(steps_rect, lr::RADIUS_INNER, lr::HOVER_FILL());
        }
        lr::paint_icon(ui.painter(), egui::Rect::from_center_size(steps_rect.center(), egui::vec2(10.0, 10.0)), lr::Icon::CaretDown, if sresp.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
        lr::hover_tip(ui, &sresp, crate::tr("Zoomstufen"));
        egui::Popup::menu(&sresp).align(egui::RectAlign::TOP_END).show(|ui| {
            if ui.selectable_label(self.zoom <= 1.001, crate::trf!("Einpassen ({a} %)", a = format!("{fit_pct:.0}"))).clicked() {
                to(self, None);
            }
            for p in &steps {
                if ui.selectable_label((pct - p).abs() < 0.5, format!("{p:.0} %")).clicked() {
                    to(self, Some(*p));
                }
            }
        });
        x += STEPS_W + lr::BAR_CELL_GAP;
        if !compact && cells_at(ui, x, "zoom-in", (Cell::Symbol(lr::Icon::ZoomIn, lr::TEXT()), false, in_tip.as_str()), CellOn::Fill) {
            self.zoom_step(1);
        }
    }

    /// Crop mode: frame with rule-of-thirds grid and handles. Dragging inside moves, at corners
    /// and edges resizes, outside rotates.
    fn crop_overlay(&mut self, ui: &egui::Ui, resp: &egui::Response, painter: &egui::Painter, rect: egui::Rect, tex: egui::TextureId) {
        let Some(c) = &self.current else { return };
        let (index, [fw, fh]) = (c.index, c.loaded.full_size);
        let s = &self.entries[index].settings;
        let crop = Frame::from_settings(s, fw, fh, c.loaded.cal.orientation);
        let (ow, oh) = crop.oriented();
        // the view: the whole rectified image (with "show margins" the bounding box of the corrected photo)
        let full_view = Frame::full_settings(s, fw, fh, c.loaded.cal.orientation);
        let view_f = self.crop_view_frame(s, [fw, fh], c.loaded.cal.orientation);
        // uprighted image ↔ screen (the whole image is fit, rotated back by the fine angle: the frame stays level)
        let view_rect = ViewTransform::new(rect.center(), crop.angle);
        let scr0 = |p: [f32; 2]| {
            let u = view_f.from_ori(p);
            rect.min + egui::vec2(u[0], u[1]) * rect.size()
        };
        let scr = |p: [f32; 2]| view_rect.forward(scr0(p));
        let src = |q: egui::Pos2| {
            let u = (view_rect.back(q) - rect.min) / rect.size();
            view_f.to_ori([u.x, u.y])
        };
        let corners = crop.corners_ori().map(scr);
        // Crop bright over the darkened image (with perspective as a fine grid)
        let n = if crop.has_perspective() { 24 } else { 1 };
        let mut mesh = egui::Mesh::with_texture(tex);
        for j in 0..=n {
            for i in 0..=n {
                let u = [i as f32 / n as f32, j as f32 / n as f32];
                let q = crop.to_src(u);
                mesh.vertices.push(egui::epaint::Vertex { pos: scr(crop.to_ori(u)), uv: egui::pos2(q[0] / fw as f32, q[1] / fh as f32), color: Color32::WHITE });
            }
        }
        for j in 0..n {
            for i in 0..n {
                let a = (j * (n + 1) + i) as u32;
                let b = a + n as u32 + 1;
                mesh.add_triangle(a, a + 1, b + 1);
                mesh.add_triangle(a, b + 1, b);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
        let guide_view = guides_ui::View { scr: &scr, src: &src };
        // grey outside the photo: the margins of a correction, a view grown for a crop over the edge, and during a ⌘-drag
        // the part of the frame beyond the view (the view stays as it was until the release; crop_bounds.rs)
        if self.guides_ui.shows_margins(&full_view) || view_f != full_view || !crop.inside() {
            let reach = crop_bounds::view(view_f, &crop);
            let area = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|u| scr(reach.to_ori(u)));
            self.guides_ui.paint_margins(painter, &guide_view, &full_view, area);
        }
        let at = |u: [f32; 2]| scr(crop.to_ori(u));
        let now = ui.input(|i| i.time);
        if now < self.persp_grid_until || self.geo_tool == align::GeoTool::Perspective {
            // Guide grid while adjusting perspective/angle:
            // square cells over the whole crop, for comparison with edges in the image
            let nx = 12usize;
            let ny = ((nx as f32 * crop.h / crop.w).round() as usize).max(2);
            let stroke = egui::Stroke::new(1.0, crate::lr::overlay(70));
            for k in 1..nx {
                let t = k as f32 / nx as f32;
                painter.line_segment([at([t, 0.0]), at([t, 1.0])], stroke);
            }
            for k in 1..ny {
                let t = k as f32 / ny as f32;
                painter.line_segment([at([0.0, t]), at([1.0, t])], stroke);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            // selected grid (thirds, golden ratio, diagonals)
            for (a, b) in self.crop_raster.lines() {
                painter.line_segment([at(a), at(b)], egui::Stroke::new(1.0, crate::lr::overlay(90)));
            }
        }
        painter.add(egui::Shape::closed_line(corners.to_vec(), egui::Stroke::new(1.5, crate::lr::TEXT_STRONG())));
        let handles: [([f32; 2], [f32; 2]); 8] = [
            ([0.0, 0.0], [-1.0, -1.0]),
            ([1.0, 0.0], [1.0, -1.0]),
            ([1.0, 1.0], [1.0, 1.0]),
            ([0.0, 1.0], [-1.0, 1.0]),
            ([0.5, 0.0], [0.0, -1.0]),
            ([1.0, 0.5], [1.0, 0.0]),
            ([0.5, 1.0], [0.0, 1.0]),
            ([0.0, 0.5], [-1.0, 0.0]),
        ];
        // grip zones (screen points): a corner wins over an edge; an edge grips along its whole length
        let grip = |p: egui::Pos2| -> Option<[f32; 2]> {
            if let Some((_, side)) = handles[..4].iter().find(|(u, _)| at(*u).distance(p) < CROP_CORNER_GRIP) {
                return Some(*side);
            }
            let edges = [(0, 1, [0.0, -1.0]), (1, 2, [1.0, 0.0]), (2, 3, [0.0, 1.0]), (3, 0, [-1.0, 0.0])];
            edges.iter().find(|(a, b, _)| distance_to_segment(p, corners[*a], corners[*b]) < CROP_EDGE_GRIP).map(|e| e.2)
        };
        // Lines tool: an end point or corner of a guide lying on the frame wins over the frame's grip (crop_bounds.rs)
        let guides_tool = self.geo_tool == align::GeoTool::Guides;
        let (guide_busy, guides_now) = (self.guides_ui.dragging(), s.perspective_guides.clone());
        let frame_grip = |p: egui::Pos2| -> Option<[f32; 2]> {
            if guides_tool && (guide_busy || guides_ui::grip_at(&guide_view, &full_view, &guides_now, p)) {
                return None;
            }
            grip(p)
        };
        let hovered_grip = if self.crop_drag.is_none() { resp.hover_pos().and_then(frame_grip) } else { None };
        #[cfg(test)]
        {
            *crop_bounds::SCREEN_CORNERS.lock().unwrap() = Some(corners);
        }
        let active_grip = match self.crop_drag {
            Some(CropDrag::Resize { side, .. }) => Some(side),
            _ => hovered_grip,
        };
        // the grip under the pointer (or being dragged) is highlighted: a thicker edge, a larger corner
        if let Some([sx, sy]) = active_grip {
            if sx != 0.0 && sy != 0.0 {
                painter.rect_filled(egui::Rect::from_center_size(at([(sx + 1.0) / 2.0, (sy + 1.0) / 2.0]), egui::vec2(13.0, 13.0)), 0.0, crate::lr::TEXT_STRONG());
            } else {
                let (a, b) = if sx != 0.0 { let x = (sx + 1.0) / 2.0; ([x, 0.0], [x, 1.0]) } else { let y = (sy + 1.0) / 2.0; ([0.0, y], [1.0, y]) };
                painter.line_segment([at(a), at(b)], egui::Stroke::new(3.0, crate::lr::TEXT_STRONG()));
            }
        }
        for (u, side) in &handles {
            let corner = side[0] != 0.0 && side[1] != 0.0;
            let size = if corner { 9.0 } else { 7.0 };
            painter.rect_filled(egui::Rect::from_center_size(at(*u), egui::vec2(size, size)), 0.0, crate::lr::TEXT_STRONG());
        }

        // Lines tool: guide lines decide the perspective. Like in every tool, the frame's grips resize the crop
        // (pointer and highlight say so); everywhere else a press draws or moves a guide (crop_bounds.rs).
        if guides_tool {
            let press_on_frame = resp.drag_started() && ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()).and_then(frame_grip).is_some();
            let frame_owns = self.crop_drag.is_some() || press_on_frame || (hovered_grip.is_some() && !resp.dragged());
            let guides = s.perspective_guides.clone();
            let cam = c.loaded.cal.orientation;
            let doc = c.loaded.doc();
            let seg_base = Frame::full(fw, fh, geometry::quarters(s, cam));
            // edges of the developed preview, found by the engine (`Job::Edges`); snapping starts once they are there
            let worker = &self.worker;
            let new = self.guides_ui.overlay(ui, resp, frame_owns, painter, rect, &guide_view, &full_view, &guides, tex, [fw, fh], index, || worker.send(engine::jobs::Job::Edges { index, id: doc, base: seg_base }));
            if let Some(g) = new {
                self.set_guides(g);
            }
            if !frame_owns {
                return;
            }
        }

        // Straighten: place a line along the horizon or an edge → angle. Two clicks
        // or dragging; with ⌘ held also without the tool selected. On the handles
        // of the frame, moving/resizing still applies.
        let cmd = ui.input(|i| i.modifiers.command);
        // a press on a grip stays the grip's while the pointer leaves it (⌘ at a grip: over the edge, crop_bounds.rs)
        let pressed_on_grip = ui.input(|i| i.pointer.any_down().then(|| i.pointer.press_origin()).flatten()).and_then(frame_grip).is_some();
        let near_handle = hovered_grip.is_some() || pressed_on_grip;
        if !guides_tool && (self.straighten_from.is_some() || ((self.straighten || cmd) && self.crop_drag.is_none() && !near_handle)) {
            let text = if self.straighten_from.is_some() {
                crate::tr("Zweiten Punkt anklicken (oder Maustaste loslassen) · Esc verwirft")
            } else {
                crate::tr("Ausrichten: Punkt am Horizont oder an einer Kante anklicken, dann den zweiten (oder ziehen) · ↩ übernimmt · Esc verwirft")
            };
            badge(painter, rect, text, None);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            let mut just_set = false;
            if resp.drag_started() && self.straighten_from.is_none() {
                self.straighten_from = resp.interact_pointer_pos().map(src);
                self.straighten_drag = true;
                just_set = true;
            } else if resp.clicked() && self.straighten_from.is_none() {
                self.straighten_from = resp.interact_pointer_pos().map(src);
                self.straighten_drag = false;
                just_set = true;
            }
            if let (Some(a), Some(p)) = (self.straighten_from, resp.interact_pointer_pos().or(resp.hover_pos())) {
                let b = src(p);
                let long = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt() > 0.02 * ow.max(oh);
                let stroke = egui::Stroke::new(1.5, crate::lr::TEXT_STRONG());
                painter.line_segment([scr(a), p], egui::Stroke::new(3.5, Color32::from_black_alpha(120)));
                painter.line_segment([scr(a), p], stroke);
                painter.circle_filled(scr(a), 3.0, crate::lr::TEXT_STRONG());
                if long {
                    let w = align::line_angles(a, b);
                    let center = scr(a).lerp(p, 0.5) + egui::vec2(0.0, -12.0);
                    let g = painter.layout_no_wrap(format!("{w:+.1}°").de_comma(), egui::FontId::proportional(12.0), crate::lr::photo_chip_text());
                    painter.rect_filled(egui::Rect::from_center_size(center, g.size() + egui::vec2(8.0, 4.0)), 0.0, crate::lr::photo_chip_fill(false));
                    painter.galley(center - g.size() / 2.0, g, crate::lr::photo_chip_text());
                }
                let done = !just_set && ((self.straighten_drag && resp.drag_stopped()) || (!self.straighten_drag && (resp.clicked() || resp.drag_stopped())));
                if done && long {
                    // The angle is the slope of the line in the undistorted image (where the frame is unrotated)
                    let angle = align::line_angles(a, b);
                    let next = crop_bounds::constrain(Frame { angle, ..crop }, crop_bounds::bounds(&crop, self.guides_ui.whole, false));
                    let (c2, a2) = next.to_settings();
                    let s = &mut self.entries[index].settings;
                    s.crop = c2;
                    s.crop_angle = a2;
                    self.persp_grid_until = ui.input(|i| i.time) + 0.8;
                    self.upright_msg = Some((crate::trf!("Begradigt: {a2}°", a2 = format!("{:+.2}", a2).de_comma()), ui.input(|i| i.time)));
                    self.straighten_from = None;
                    self.straighten_drag = false;
                    self.straighten = false;
                } else if done {
                    // too short (e.g. almost the same spot twice): the line stays open until a sensible point comes
                    self.straighten_drag = false;
                }
                ui.ctx().request_repaint();
            }
            return;
        }

        // Interaction
        let hover = resp.hover_pos();
        let hit = |p: egui::Pos2| -> CropDrag {
            if let Some(side) = frame_grip(p) {
                return CropDrag::Resize { side, start: crop };
            }
            let l = crop.from_ori(src(p));
            if (0.0..=1.0).contains(&l[0]) && (0.0..=1.0).contains(&l[1]) {
                CropDrag::Move { start: crop, from: src(p) }
            } else {
                let m = scr([crop.cx, crop.cy]);
                CropDrag::Rotate { start: crop, from: [p.x, p.y], center: [m.x, m.y] }
            }
        };
        if let Some(p) = hover.filter(|_| self.crop_drag.is_none()) {
            let cursor = match hit(p) {
                CropDrag::Resize { side: [sx, sy], .. } if sx * sy > 0.0 => egui::CursorIcon::ResizeNwSe,
                CropDrag::Resize { side: [sx, sy], .. } if sx * sy < 0.0 => egui::CursorIcon::ResizeNeSw,
                CropDrag::Resize { side: [sx, _], .. } if sx != 0.0 => egui::CursorIcon::ResizeHorizontal,
                CropDrag::Resize { .. } => egui::CursorIcon::ResizeVertical,
                CropDrag::Move { .. } => egui::CursorIcon::Grab,
                CropDrag::Rotate { center, .. } => {
                    rotate_cursor(painter, p, egui::pos2(center[0], center[1]));
                    egui::CursorIcon::None
                }
            };
            ui.ctx().set_cursor_icon(cursor);
        }
        // double click into the crop: done (like Enter)
        if resp.double_clicked() && resp.interact_pointer_pos().is_some_and(|p| matches!(hit(p), CropDrag::Move { .. })) {
            self.toggle_crop(true);
            return;
        }
        if resp.drag_started() {
            // where the button went down decides, not where the pointer is once the drag registers (a few points later):
            // otherwise a grip pressed exactly at the corner was often missed
            let origin = ui.input(|i| i.pointer.press_origin());
            self.crop_drag = origin.or(resp.interact_pointer_pos()).map(hit);
        }
        if resp.drag_stopped() {
            self.crop_drag = None;
        }
        let (Some(drag), Some(p)) = (self.crop_drag, resp.interact_pointer_pos().filter(|_| resp.dragged())) else { return };
        // while dragging the pointer stays what it was on hover: the system resize pointer, the closed hand
        match drag {
            CropDrag::Resize { side: [sx, sy], .. } => ui.ctx().set_cursor_icon(match (sx, sy) {
                (x, y) if x * y > 0.0 => egui::CursorIcon::ResizeNwSe,
                (x, y) if x * y < 0.0 => egui::CursorIcon::ResizeNeSw,
                (x, _) if x != 0.0 => egui::CursorIcon::ResizeHorizontal,
                _ => egui::CursorIcon::ResizeVertical,
            }),
            CropDrag::Move { .. } => ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing),
            CropDrag::Rotate { .. } => {}
        }
        let q = src(p);
        // ⌘ (Ctrl) at a grip: over the edge of the photo; a crop already over it keeps its area (crop_bounds.rs)
        let beyond = matches!(drag, CropDrag::Resize { .. }) && ui.input(|i| i.modifiers.command);
        let bounds = crop_bounds::bounds(&drag.start(), self.guides_ui.whole, beyond);
        // ⌥ while resizing loosens a fixed ratio for this drag (the chosen format stays)
        let loose = matches!(drag, CropDrag::Resize { .. }) && ui.input(|i| i.modifiers.alt);
        let aspect = if loose { None } else { self.crop_aspect }.or_else(|| match drag {
            // Shift while resizing: aspect ratio is kept
            CropDrag::Resize { start, .. } if ui.input(|i| i.modifiers.shift) => Some(start.w / start.h),
            _ => None,
        });
        let mut new_format: Option<f32> = None;
        if let CropDrag::Rotate { center, .. } = drag {
            // While rotating, the frame stays level, with a fine grid and angle display
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            rotate_cursor(painter, p, egui::pos2(center[0], center[1]));
            self.persp_grid_until = ui.input(|i| i.time) + 0.4;
        }
        let next = match drag {
            // moving never changes size or format: up to the real edge of the image, then along it
            CropDrag::Move { start, from } => crop_bounds::moved(start, start.cx + q[0] - from[0], start.cy + q[1] - from[1], bounds),
            CropDrag::Rotate { start, from, center } => {
                // on screen around the centre of the frame: dragging clockwise rotates the image clockwise
                let center = egui::pos2(center[0], center[1]);
                let a0 = (from[1] - center.y).atan2(from[0] - center.x);
                let a1 = (p.y - center.y).atan2(p.x - center.x);
                let mut d = (a1 - a0).to_degrees();
                if d > 180.0 {
                    d -= 360.0;
                } else if d < -180.0 {
                    d += 360.0;
                }
                Frame { angle: (start.angle - d).clamp(-45.0, 45.0), ..start }
            }
            CropDrag::Resize { side: [sx, sy], start } => {
                // in the rotated frame: the opposite side/corner stays fixed
                let l = start.from_ori(q);
                let (lx, ly) = ((l[0] - 0.5) * start.w, (l[1] - 0.5) * start.h);
                let (fx, fy) = (-sx * start.w / 2.0, -sy * start.h / 2.0);
                let mut w = if sx != 0.0 { (sx * (lx - fx)).max(32.0) } else { start.w };
                let mut h = if sy != 0.0 { (sy * (ly - fy)).max(32.0) } else { start.h };
                if let Some(mut r) = aspect {
                    // fixed ratio: dragging a corner beyond the square flips between landscape and portrait
                    if self.crop_aspect.is_some() && !loose && sx != 0.0 && sy != 0.0 {
                        r = if w >= h { r.max(1.0 / r) } else { r.min(1.0 / r) };
                        new_format = Some(r);
                    }
                    if sx != 0.0 && (sy == 0.0 || w / r >= h) {
                        h = w / r;
                    } else {
                        w = h * r;
                    }
                }
                crop_bounds::limit_area(&start, [sx, sy], &mut w, &mut h);
                // new centre in the local frame, back to the source image
                let cxl = if sx != 0.0 { fx + sx * w / 2.0 } else { 0.0 };
                let cyl = if sy != 0.0 { fy + sy * h / 2.0 } else { 0.0 };
                let tmp = Frame { w: start.w, h: start.h, ..start };
                let center = tmp.to_ori([cxl / start.w + 0.5, cyl / start.h + 0.5]);
                Frame { cx: center[0], cy: center[1], w, h, ..start }
            }
        };
        // "Whole" (margins part of the result): the frame may cover the whole corrected image, with ⌘ more, else only
        // the photo
        let next = match drag {
            CropDrag::Move { .. } => next,
            CropDrag::Resize { .. } => crop_bounds::constrain_resize(next, bounds, aspect.is_some()),
            CropDrag::Rotate { .. } => crop_bounds::constrain(next, bounds),
        };
        let (crop, angle) = next.to_settings();
        let s = &mut self.entries[index].settings;
        s.crop = crop;
        s.crop_angle = angle;
        if let Some(r) = new_format.filter(|r| self.crop_aspect.is_some_and(|a| (a - r).abs() > 1e-4)) {
            self.crop_aspect = Some(r);
            self.crop_format_note();
        }
        if matches!(drag, CropDrag::Rotate { .. }) {
            let t = format!("{:+.1}°", angle).de_comma();
            let g = painter.layout_no_wrap(t, egui::FontId::proportional(12.0), crate::lr::photo_chip_text());
            let pos = p + egui::vec2(16.0, 14.0);
            painter.rect_filled(egui::Rect::from_min_size(pos - egui::vec2(4.0, 2.0), g.size() + egui::vec2(8.0, 4.0)), 0.0, crate::lr::photo_chip_fill(false));
            painter.galley(pos, g, crate::lr::photo_chip_text());
        }
    }

    /// Open/close crop mode (R). `keep = false` restores the previous crop.
    fn toggle_crop(&mut self, keep: bool) {
        let Some(i) = self.current.as_ref().map(|c| c.index) else { return };
        match self.crop_mode.take() {
            Some((crop, angle, [pv, ph])) => {
                if !keep {
                    let s = &mut self.entries[i].settings;
                    s.crop = crop;
                    s.crop_angle = angle;
                    s.perspective_v = pv;
                    s.perspective_h = ph;
                    if let Some(g) = self.guides_ui.saved.take() {
                        s.perspective_guides = g;
                    }
                    if let Some(w) = self.wide_ui.saved.take() {
                        s.wide_angle = w;
                    }
                    if let Some(r) = self.crop_rotate_start {
                        s.rotate = r;
                    }
                }
                self.crop_rotate_start = None;
                self.crop_photo = None;
            }
            None => {
                self.crop_begin(i);
                self.geo_tool = align::GeoTool::Crop;
                self.upright_msg = None;
                self.grid = false;
                self.tab = Tab::Develop;
            }
        }
        self.crop_drag = None;
        self.straighten = false;
        self.straighten_from = None;
        self.straighten_drag = false;
    }

    /// The crop tool takes photo `i`: its state for Esc/Cancel, then the remembered format (crop_format.rs).
    fn crop_begin(&mut self, i: usize) {
        let s = &self.entries[i].settings;
        self.crop_mode = Some((s.crop, s.crop_angle, [s.perspective_v, s.perspective_h]));
        self.guides_ui.saved = Some(s.perspective_guides.clone());
        self.wide_ui.saved = Some(s.wide_angle.clone());
        self.crop_rotate_start = Some(s.rotate);
        self.crop_photo = Some(self.entries[i].image);
        // a crop that shows the margins of its correction was made "Whole": open it in that mode, so the frame reaches
        // the same area as the first time (it used to be held on the photo then)
        if let Some(c) = self.current.as_ref().filter(|c| c.index == i) {
            let f = Frame::from_settings(&self.entries[i].settings, c.loaded.full_size[0], c.loaded.full_size[1], c.loaded.cal.orientation);
            if crop_bounds::margins_possible(&f) {
                self.guides_ui.whole = crop_bounds::shows_margins(&f);
            }
        }
        self.crop_format_apply();
    }

    /// Select a tool in crop mode; "Straighten" is immediately armed for the horizon line.
    /// New guide lines from the Lines tool (one step in the history): the crop follows ("largest rectangle" or "whole").
    fn set_guides(&mut self, g: develop::guides::Guides) {
        let Some(c) = &self.current else { return };
        let (i, [fw, fh], cam) = (c.index, c.loaded.full_size, c.loaded.cal.orientation);
        let (ow, oh) = Frame::full(fw, fh, geometry::quarters(&self.entries[i].settings, cam)).oriented();
        let msg = if g.is_off() {
            None
        } else {
            match develop::guides::solve(&g, ow, oh) {
                None => Some(crate::tr("Linien widersprechen sich")),
                Some(sol) if sol.limited => Some(crate::tr("Korrektur begrenzt")),
                _ => None,
            }
        };
        let now = self.now();
        self.guides_ui.msg = msg.map(|m| (m.to_string(), now));
        let s = &mut self.entries[i].settings;
        s.perspective_guides = g;
        geometry::fit_crop(s, fw, fh, cam, self.guides_ui.whole);
    }

    fn set_geo_tool(&mut self, tool: align::GeoTool) {
        self.geo_tool = tool;
        self.straighten = tool == align::GeoTool::Align;
        self.straighten_from = None;
        self.straighten_drag = false;
    }

    /// Open crop mode (if still closed) and select the tool.
    fn open_geo_tool(&mut self, tool: align::GeoTool) {
        if self.crop_mode.is_none() {
            self.toggle_crop(true);
        }
        if self.crop_mode.is_some() {
            self.set_geo_tool(tool);
        }
    }

    /// Rotate the image in 90° steps; the crop rotates with it.
    fn rotate_image(&mut self, clockwise: bool) {
        let Some(i) = self.current.as_ref().map(|c| c.index) else { return };
        let e = &self.entries[i];
        let before = browse::expected(&e.settings, e.stored, &e.path, e.copy.as_deref());
        // the crop turns with it (see `library_turn::turn_settings`)
        library_turn::turn_settings(&mut self.entries[i].settings, clockwise);
        let e = &self.entries[i];
        self.develop_turn.record(e.image, before, engine::fingerprint::settings_fp(&e.settings), if clockwise { 1 } else { 3 });
    }

    /// Upright the open photo in `mode` (buttons of the Align tool, "Persp." of the auto row under the histogram):
    /// lines found in the developed preview set angle and perspective. Returns the feedback, also shown under the
    /// buttons, and whether it was set.
    pub(crate) fn upright_current(&mut self, mode: develop::upright::Mode) {
        self.run_auto_task(engine::auto::AutoTask::Upright(mode));
    }

    /// Set the aspect ratio and adapt the crop to it (centre stays).
    fn set_crop_aspect(&mut self, aspect: Option<f32>) {
        self.crop_aspect = aspect;
        let Some(c) = &self.current else { return };
        let (i, [fw, fh]) = (c.index, c.loaded.full_size);
        let Some(r) = aspect else { return };
        let cam = c.loaded.cal.orientation;
        let f = Frame::from_settings(&self.entries[i].settings, fw, fh, cam);
        let area = f.w * f.h;
        let w = (area * r).sqrt();
        let f = crop_bounds::constrain(Frame { w, h: w / r, ..f }, crop_bounds::bounds(&f, self.guides_ui.whole, false));
        let (crop, angle) = f.to_settings();
        self.entries[i].settings.crop = crop;
        self.entries[i].settings.crop_angle = angle;
        self.crop_format_note();
    }

    /// Small previews of "Film & Look" (Sigma's colour modes, camera looks, films) for the current photo and settings
    /// state: returns the textures shown now and requests the `requested` ones that are missing (see film_previews.rs).
    fn profile_thumbs(&mut self, ui: &egui::Ui, requested: &[String]) -> HashMap<String, TextureHandle> {
        self.film_previews_request(ui, requested, &[])
    }

    /// Like [`Self::profile_thumbs`]; afterwards the tiles of `fill` are computed quietly in the background (darkroom
    /// film shelf: the rows not scrolled to yet).
    pub(crate) fn film_previews_request(&mut self, ui: &egui::Ui, requested: &[String], fill: &[String]) -> HashMap<String, TextureHandle> {
        let Some(c) = &self.current else { return HashMap::new() };
        let index = c.index;
        let settings = &self.entries[index].settings;
        let path = self.entries[index].path.clone();
        let key = film_previews::state_key(&path, settings);
        let now = ui.input(|i| i.time);
        // no tile from a fast preview too rough to be shown: nothing is asked for until the exact base is there
        let hold = self.holds_fast_preview(c, settings);
        let (requested, fill): (&[String], &[String]) = if hold { (&[], &[]) } else { (requested, fill) };
        let plan = self.film_previews.plan(index, &path, key, requested, fill, now);
        for (modes, background) in [(plan.front, false), (plan.back, true)] {
            if !modes.is_empty() {
                self.worker.send(Job::FilmThumbs { index, id: c.loaded.doc(), settings: settings.clone(), modes, latest: engine::live::Latest::new(key, self.film_previews.valid()), background });
            }
        }
        if plan.busy || hold {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.film_previews.shown()
    }

    /// Panel "Crop & Straighten": at the top the icon row of the tools (crop,
    /// straighten, perspective), below it the settings of the selected tool.
    fn crop_panel(&mut self, ui: &mut egui::Ui) {
        use align::GeoTool;
        let Some(c) = &self.current else { return };
        let (index, [fw, fh]) = (c.index, c.loaded.full_size);
        let cam = c.loaded.cal.orientation;
        let active = self.crop_mode.is_some();
        let s = &self.entries[index].settings;
        let changed = s.crop != Settings::default().crop || s.crop_angle != 0.0 || s.perspective_v != 0.0 || s.perspective_h != 0.0 || !s.perspective_guides.is_off() || s.wide_angle.is_active();
        let wide_exif = if self.crop_mode.is_some() && self.geo_tool == GeoTool::Wide { self.wide_ui.focal_of(&c.loaded) } else { None };
        let mut wide_state = std::mem::take(&mut self.wide_ui);
        let mut wide_change: Option<wide_angle_ui::Change> = None;
        let guides_on = !s.perspective_guides.is_off();
        let mut guides_new: Option<develop::guides::Guides> = None;
        let (mut g_margins, mut g_whole) = (self.guides_ui.margins, self.guides_ui.whole);
        // the kind ("Art") is read from the photo's guides, never kept apart (guides_ui::is_quad, issue #28)
        let mut g_quad = guides_ui::is_quad(&s.perspective_guides);
        let panel_now = ui.input(|i| i.time);
        let g_msg = self.guides_ui.msg.clone().filter(|(_, t)| panel_now - t < 6.0).map(|(m, _)| m);
        // a hint from the panel itself (a role switch that would make a third line of one direction)
        let mut g_note: Option<String> = None;
        let mut toggle = false;
        let mut cancel = false;
        let mut aspect: Option<Option<f32>> = None;
        // a format was picked: "Original" or not (crop_format.rs)
        let mut original_pick: Option<bool> = None;
        let mut reset = false;
        let mut angle = s.crop_angle as f64;
        let mut angle_changed = false;
        let mut pv = s.perspective_v as f64;
        let mut ph = s.perspective_h as f64;
        let mut persp_changed = false;
        let mut upright: Option<develop::upright::Mode> = None;
        // compact "Auto" of the Perspective tool: the function of the auto row (run_auto), its tooltip
        let persp_auto_tip = self.auto_tip(engine::auto::Auto::Perspective);
        let mut persp_auto = false;
        let straighten = self.straighten;
        let mut straighten_click = false;
        let mut straighten_free = false;
        let mut open_tool: Option<GeoTool> = None;
        let mut rotate90: Option<bool> = None;
        let mut raster = self.crop_raster;
        let tool = self.geo_tool;
        let now = ui.input(|i| i.time);
        let msg = self.upright_msg.clone().filter(|(_, t)| now - t < 6.0).map(|(m, _)| m);
        let (ow, oh) = Frame::full(fw, fh, geometry::quarters(s, cam)).oriented();
        let original = ow / oh;
        let current_aspect = self.crop_aspect;
        let original_on = self.crop_memory.original;
        let reset_hit = lr::panel(ui, |ui| {
            // 1. the tools as one strip (card of its own); a click opens a tool and shows its settings below
            let tools = [GeoTool::Crop, GeoTool::Align, GeoTool::Perspective, GeoTool::Guides, GeoTool::Wide];
            let items = [
                (lr::Icon::Crop, crate::tr("Freistellen"), crate::tr("Ausschnitt und Format (R)")),
                // "Ausrichten" alone means aligning exposures or fields elsewhere ("Align"); here it is the horizon
                (lr::Icon::Ruler, crate::menu::i18n::german_or("Ausrichten", crate::tr("Ausrichten (Horizont)")), crate::tr("Horizont begradigen (A)")),
                (lr::Icon::Perspective, crate::tr("Perspektive"), crate::tr("Stürzende Linien entzerren")),
                (lr::Icon::Pencil, crate::tr("Linien"), crate::tr("Perspektive mit Hilfslinien")),
                (lr::Icon::CornersOut, crate::tr("Weitwinkel"), crate::tr("Weitwinkel-Ausgleich: gedehnte Ränder stauchen")),
            ];
            let selected = active.then(|| tools.iter().position(|t| *t == tool)).flatten();
            if let Some(i) = crop_panel_ui::tool_strip(ui, "geo-tool", &items, selected) {
                open_tool = Some(tools[i]);
            }
            if !active {
                ui.data_mut(|d| d.remove::<GeoTool>(egui::Id::new("geo-tool-shown")));
                if changed {
                    let f = Frame::from_settings(s, fw, fh, cam);
                    let persp = if guides_on { crate::tr(" · Linien") } else if f.has_perspective() { crate::tr(" · Perspektive") } else { "" };
                    ui.add_space(lr::ROW_GAP);
                    ui.label(egui::RichText::new(format!("{:.0} × {:.0} px · {}°{persp}", f.w, f.h, format!("{:+.1}", f.angle).de_comma())).small().color(lr::TEXT_DIM()));
                }
                return;
            }
            // 2. the settings of the chosen tool, in groups (card of its own)
            crate::sections::card::split(ui);
            let settings_top = ui.cursor().top();
            // a Ui of its own: the first heading of the card is the first item there (no gap above it)
            ui.vertical(|ui| match tool {
                GeoTool::Wide => {
                    wide_change = wide_angle_ui::panel(ui, &mut wide_state, &s.wide_angle, wide_exif, (ow, oh), &mut g_whole);
                }
                GeoTool::Crop => {
                    // the crop: format (landscape/portrait and lock in the same row) and the grid shown inside it
                    if lr::subheading(ui, crate::tr("Zuschnitt")) {
                        aspect = Some(None);
                        original_pick = Some(false);
                        raster = align::Raster::default();
                    }
                    let landscape = current_aspect.map_or(original >= 1.0, |a| a >= 1.0);
                    let turn = |r: f32| if landscape || r == 1.0 { r } else { 1.0 / r };
                    let row = crop_format_menu::row(ui, current_aspect, original, original_on);
                    match row.pick {
                        Some(crop_format_menu::Pick::Preset { ratio, original }) => {
                            aspect = Some(ratio.map(turn));
                            original_pick = Some(original);
                        }
                        Some(crop_format_menu::Pick::Exact(r)) => {
                            aspect = Some(Some(r));
                            original_pick = Some(false);
                        }
                        None => {}
                    }
                    if row.flip {
                        if let Some(r) = current_aspect.or(Some(original)) {
                            aspect = Some(Some(1.0 / r));
                        }
                    }
                    if row.lock {
                        original_pick = Some(false);
                        aspect = Some(match current_aspect {
                            Some(_) => None,
                            None => {
                                let f = Frame::from_settings(s, fw, fh, cam);
                                Some(f.w / f.h)
                            }
                        });
                    }
                    crop_panel_ui::labeled_menu(ui, "Raster", "crop-raster", &mut raster, &align::Raster::ALL);
                    // rotating and straightening belong to cropping: angle, 90° turns, draw a line
                    if lr::subheading(ui, crate::tr("Drehung")) {
                        angle = 0.0;
                        angle_changed = true;
                    }
                    angle_changed |= lr::slider_hint(ui, "Winkel", &mut angle, -45.0..=45.0, 0.0, 0.05, "Winkel in Grad");
                    let r = crop_panel_ui::rotate_row(ui, Some(straighten));
                    rotate90 = r.turn;
                    straighten_free = r.line;
                }
                GeoTool::Align => {
                    // draw a line (two clicks or drag), or straighten automatically
                    use develop::upright::Mode;
                    let items = [
                        (lr::Icon::Ruler, crate::tr("Linie"), crate::tr("Linie am Horizont ziehen")),
                        (lr::Icon::Auto, crate::tr("Auto"), crate::tr("Automatisch aufrichten")),
                        (lr::Icon::ArrowsH, crate::tr("Waagerecht"), crate::tr("Nur den Winkel")),
                        (lr::Icon::ArrowsV, crate::tr("Senkrecht"), crate::tr("Winkel und stürzende Linien")),
                    ];
                    // Test hook: GRAINEO_UPRIGHT=auto|level|vertical runs that upright mode once (as its button would)
                    static UPRIGHT_TEST: std::sync::Once = std::sync::Once::new();
                    if let Ok(m) = engine::env::var("GRAINEO_UPRIGHT") {
                        UPRIGHT_TEST.call_once(|| upright = Some(match m.as_str() { "level" => Mode::Level, "vertical" => Mode::Vertical, _ => Mode::Auto }));
                    }
                    lr::subheading(ui, crate::tr("Aufrichten"));
                    match crop_panel_ui::tool_strip(ui, "upright", &items, straighten.then_some(0)) {
                        Some(0) => straighten_click = true,
                        Some(1) => upright = Some(Mode::Auto),
                        Some(2) => upright = Some(Mode::Level),
                        Some(3) => upright = Some(Mode::Vertical),
                        _ => {}
                    }
                    if lr::subheading(ui, crate::tr("Drehung")) {
                        angle = 0.0;
                        angle_changed = true;
                    }
                    angle_changed |= lr::slider_hint(ui, "Winkel", &mut angle, -45.0..=45.0, 0.0, 0.05, "Winkel in Grad");
                    rotate90 = crop_panel_ui::rotate_row(ui, None).turn;
                    // fixed line for the feedback of the upright buttons at the end of the card (no jumping)
                    crop_panel_ui::feedback_line(ui, msg.as_deref());
                }
                GeoTool::Perspective => {
                    // "Auto" at the right end of the group's heading (no row of its own: in a short panel the second
                    // slider stays in view); while guide lines decide the perspective, the sliders are locked (they
                    // cannot show a full homography)
                    let (reset, auto) = lr::subheading_with(ui, crate::tr("Stürzende Linien"), crop_panel_ui::AUTO_W, |ui| crop_panel_ui::auto_in_heading(ui, engine::auto::Auto::Perspective, &persp_auto_tip));
                    persp_auto = auto;
                    let (hint_v, hint_h) = if guides_on { ("Von Linien bestimmt", "Von Linien bestimmt") } else { ("Perspektive senkrecht: stürzende Linien", "Perspektive waagerecht") };
                    ui.add_enabled_ui(!guides_on, |ui| {
                        if reset && !guides_on {
                            (pv, ph) = (0.0, 0.0);
                            persp_changed = true;
                        }
                        persp_changed |= lr::slider_hint(ui, "Senkrecht", &mut pv, -1.0..=1.0, 0.0, 0.01, hint_v);
                        persp_changed |= lr::slider_hint(ui, "Waagerecht", &mut ph, -1.0..=1.0, 0.0, 0.01, hint_h);
                    });
                }
                GeoTool::Guides => {
                    let g = &s.perspective_guides;
                    // the lines (or the quadrilateral) drawn in the photo; resetting the group removes them
                    let head = if g_quad { crate::tr("Hilfslinien").to_string() } else { crate::trf!("Linien {n}/4", n = g.lines.len()) };
                    if lr::subheading(ui, &head) && guides_on {
                        guides_new = Some(develop::guides::Guides::default());
                    }
                    let opts = [(false, "Linien"), (true, "Viereck")];
                    if lr::labeled_segmented(ui, "Art", &mut g_quad, &opts, lr::SegRow { fill: true, ..lr::SegRow::DEFAULT }) {
                        let mut n = g.clone();
                        if g_quad {
                            n.lines.clear();
                            n.quad = Some(guides_ui::default_quad());
                        } else {
                            n.quad = None;
                        }
                        guides_new = Some(n);
                    }
                    if !g_quad {
                        for (k, l) in g.lines.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let role = match l.role {
                                    develop::guides::Role::Vertical => crate::tr("Senkrecht"),
                                    develop::guides::Role::Horizontal => crate::tr("Waagerecht"),
                                };
                                // the name as on the line in the photo (V1, V2, H1, H2: GitHub 30) in the label column,
                                // the role as a button in the value column
                                let name = guides_ui::line_name(&g.lines, k);
                                crop_panel_ui::row_label(ui, &name);
                                let r = ui.add(egui::Button::new(role).frame(false));
                                lr::hover_tip(ui, &r, crate::tr("Rolle wechseln"));
                                if r.clicked() {
                                    // never a third line of one direction: the hint below the list says why
                                    match guides_ui::toggled(g, k) {
                                        Ok(n) => guides_new = Some(n),
                                        Err(hint) => g_note = Some(hint),
                                    }
                                }
                                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), lr::CONTROL_H), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if lr::icon_button_hint(ui, lr::Icon::X, false, &crate::trf!("Linie {name} entfernen", name = name)) {
                                        let mut n = g.clone();
                                        n.lines.remove(k);
                                        guides_new = Some(n);
                                    }
                                });
                            });
                        }
                    }
                    if guides_on {
                        ui.add_space(lr::ROW_GAP);
                        if lr::secondary_button(ui, None, crate::tr("Linien löschen")).clicked() {
                            guides_new = Some(develop::guides::Guides::default());
                        }
                    }
                    // how strongly the lines straighten the photo
                    if lr::subheading(ui, crate::tr("Korrektur")) && guides_on {
                        guides_new = Some(develop::guides::Guides { amount: 1.0, aspect: 0.0, ..g.clone() });
                    }
                    ui.add_enabled_ui(guides_on, |ui| {
                        let mut amount = g.amount as f64 * 100.0;
                        if lr::slider_hint(ui, "Stärke", &mut amount, 0.0..=100.0, 100.0, 1.0, "") {
                            guides_new = Some(develop::guides::Guides { amount: (amount / 100.0) as f32, ..g.clone() });
                        }
                        let mut aspect = g.aspect as f64 * 100.0;
                        if lr::slider_hint(ui, "Seitenverhältnis", &mut aspect, -100.0..=100.0, 0.0, 1.0, "") {
                            guides_new = Some(develop::guides::Guides { aspect: (aspect / 100.0) as f32, ..g.clone() });
                        }
                    });
                    // what is shown and kept of the straightened photo
                    if lr::subheading(ui, crate::tr("Ansicht")) {
                        g_margins = true;
                        if g_whole {
                            g_whole = false;
                            if guides_on {
                                guides_new = Some(g.clone());
                            }
                        }
                    }
                    lr::switch_label(ui, &mut g_margins, crate::tr("Ränder zeigen"));
                    let opts = [(false, "Größtes Rechteck"), (true, "Ganz")];
                    if lr::labeled_segmented(ui, "Zuschnitt", &mut g_whole, &opts, lr::SegRow { fill: true, ..lr::SegRow::DEFAULT }) && guides_on {
                        guides_new = Some(g.clone());
                    }
                    // fixed line for the feedback at the end of the card (no jumping)
                    crop_panel_ui::feedback_line(ui, g_msg.as_deref());
                }
            });
            // 3. the footer (card of its own): 1.7: "Fertig" is the main button of this view (the export in the top
            // bar is a plain symbol now), "Abbrechen" a secondary one; resetting is the symbol in the panel's head
            let _ = &mut reset;
            crate::sections::card::split(ui);
            let foot = crop_panel_ui::footer(ui);
            cancel = foot.cancel;
            toggle = foot.done;
            // A short panel (large UI scale, small window) scrolls: when a tool is opened, bring its settings into
            // view, otherwise its lower sliders (e.g. the second perspective slider) stay hidden below the edge
            let shown_id = egui::Id::new("geo-tool-shown");
            if ui.data(|d| d.get_temp::<GeoTool>(shown_id)) != Some(tool) {
                ui.data_mut(|d| d.insert_temp(shown_id, tool));
                let r = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), settings_top..=ui.cursor().top());
                ui.scroll_to_rect(r, Some(egui::Align::BOTTOM));
            }
        });
        self.wide_ui = wide_state;
        if let Some(ch) = wide_change {
            let s = &mut self.entries[index].settings;
            s.wide_angle = ch.wide;
            if ch.refit {
                geometry::fit_crop(s, fw, fh, cam, g_whole);
            }
        }
        if reset || reset_hit {
            let d = Settings::default();
            let s = &mut self.entries[index].settings;
            s.wide_angle = Default::default();
            s.crop = d.crop;
            s.crop_angle = 0.0;
            s.perspective_v = 0.0;
            s.perspective_h = 0.0;
            s.perspective_guides = Default::default();
        }
        self.guides_ui.margins = g_margins;
        self.guides_ui.whole = g_whole;
        if let Some(note) = g_note {
            self.guides_ui.msg = Some((note, panel_now));
        }
        if persp_changed {
            let s = &mut self.entries[index].settings;
            let a = s.crop_angle;
            geometry::set_transform(s, a, pv as f32, ph as f32, fw, fh, cam);
            self.persp_grid_until = now + 0.8;
        }
        if straighten_free {
            self.straighten = !self.straighten;
            self.straighten_from = None;
            self.straighten_drag = false;
        }
        if straighten_click {
            self.geo_tool = GeoTool::Align;
            self.straighten = true;
            self.straighten_from = None;
            self.straighten_drag = false;
        }
        if let Some(mode) = upright {
            self.upright_current(mode);
        }
        if persp_auto {
            self.run_auto(engine::auto::Auto::Perspective, now);
        }
        if angle_changed {
            self.persp_grid_until = now + 0.8;
            let s = &self.entries[index].settings;
            let f = Frame::from_settings(s, fw, fh, cam);
            let f = crop_bounds::constrain(Frame { angle: angle as f32, ..f }, crop_bounds::bounds(&f, self.guides_ui.whole, false));
            let (crop, a) = f.to_settings();
            let s = &mut self.entries[index].settings;
            s.crop = crop;
            s.crop_angle = a;
        }
        if let Some(o) = original_pick {
            self.crop_memory.original = o;
        }
        if let Some(a) = aspect {
            self.set_crop_aspect(a);
        }
        self.crop_raster = raster;
        if let Some(cw) = rotate90 {
            self.rotate_image(cw);
            if let Some(r) = self.crop_aspect {
                self.set_crop_aspect(Some(1.0 / r));
            }
        }
        if let Some(t) = open_tool {
            if t != tool || !active {
                self.open_geo_tool(t);
            } else if t == GeoTool::Align {
                self.set_geo_tool(t);
            }
        }
        if let Some(g) = guides_new {
            self.set_guides(g);
        }
        if toggle {
            self.toggle_crop(true);
        }
        if cancel {
            self.toggle_crop(false);
        }
    }

    fn sensor_controls(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &self.current else {
            ui.label(crate::tr("Kein Foto geöffnet"));
            return;
        };
        let index = c.index;
        let path = self.entries[index].path.clone();
        let Some(session_id) = c.loaded.previews.sigma.then(|| c.loaded.doc()) else {
            if engine::image_kind::of(&path) == engine::image_kind::ImageKind::Raw {
                self.sensor_raw_sidebar(ui);
            } else {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(crate::tr("Die Sensor-Ansicht gibt es für RAW-Dateien (X3F, Bayer, X-Trans) – ein fertiges Bild hat kein Sensormosaik mehr.")).color(lr::TEXT_DIM()));
            }
            return;
        };
        let headroom = develop::analysis::ettr_headroom(&c.loaded.histograms);
        let hist = c.loaded.histograms.clone();
        let info = c.loaded.info.clone();
        let scope_tex = c.scope_tex.clone();
        // no parade/waveform yet (just switched to the Sensor module) → re-render once
        if scope_tex.is_none() && !self.rendering {
            self.rendered_for = None;
        }
        let scope = self.scope;
        let has_spp = c.loaded.previews.spp.is_some();
        let prepared = c.loaded.cal.is_prepared();
        let damaged = c.loaded.damage.is_some();
        // the sections in the order they are shown (sections::dispatch)
        let mut tray = crate::sections::dispatch::Tray::<SensorPass>::new();
        // the section "Pipeline" stays visible for Sigma/Foveon too (greyed out, only graineo), as for the other RAWs
        tray.add("Pipeline", |ui, cx: &mut SensorPass| cx.app.apple_section(ui));
        tray.add("Ansicht", |ui, cx: &mut SensorPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            crate::sections::Section::new("Ansicht").show(ui, |ui| {
                // One row of fixed height: `with_layout(right_to_left(Center))` would take the whole remaining height of the
                // sidebar (the "?" centred vertically in it) and push the list of views out of sight.
                // the "?" of the views is in the tray's head (R4, tool_rail::tool_header)
                // Test hook for screenshots: GRAINEO_SENSOR_VIEW=top|middle|bottom|raw[,rescued] selects a view once, a few
                // seconds after the start (when the photo's own settings have been read)
                static VIEW_ENV: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if ui.input(|i| i.time) > 4.0 && !VIEW_ENV.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    if let Ok(v) = engine::env::var("GRAINEO_SENSOR_VIEW") {
                        s.view = match v.split(',').next().unwrap_or("") {
                            "top" => View::Layer(2),
                            "middle" => View::Layer(1),
                            "bottom" => View::Layer(0),
                            "raw" => View::RawComposite,
                            _ => s.view,
                        };
                        s.view_rescue = v.contains("rescued");
                    }
                }
                for (v, label) in [
                    (View::Developed, crate::tr("Entwickeltes Bild")),
                    (View::Layer(2), crate::tr("Obere Schicht")),
                    (View::Layer(1), crate::tr("Mittlere Schicht")),
                    (View::Layer(0), crate::tr("Untere Schicht")),
                    (View::RawComposite, crate::tr("Alle drei roh als R/G/B")),
                    (View::Chroma, crate::tr("Farbanteil der Schichten")),
                    (View::Clipping, crate::tr("Raw-Clipping je Schicht")),
                ] {
                    if lr::list_item(ui, label, s.view == v).clicked() {
                        s.view = v;
                    }
                }
                ui.add_space(4.0);
                let mut ev = s.view_gain_ev as f64;
                if lr::slider_hint(ui, "Helligkeit", &mut ev, -2.0..=4.0, 1.0, 0.1, "Nur Anzeige der Sensoransichten, in Blendenstufen") {
                    s.view_gain_ev = ev as f32;
                }
                // damaged file: which rows of the shown layer were read, estimated or filled grey
                if damaged {
                    ui.add_space(4.0);
                    ui.add_enabled_ui(s.view != View::Developed && !s.view.is_stage(), |ui| {
                        lr::switch_label(ui, &mut s.view_rescue, "Gerettete Bereiche zeigen");
                        if s.view_rescue {
                            ui.horizontal(|ui| {
                                for (color, text) in [(Color32::from_rgb(0xe0, 0xc0, 0x40), crate::tr("geschätzt")), (crate::lr::gray(0x9a), crate::tr("grau gefüllt"))] {
                                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                                    ui.painter().rect_filled(r, 0.0, color);
                                    ui.label(egui::RichText::new(text).small().color(lr::TEXT_DIM()));
                                    ui.add_space(8.0);
                                }
                            });
                        }
                    });
                }
            });
        });

        tray.add("Verarbeitungsstufen", |ui, cx: &mut SensorPass| {
            let this = &mut *cx.app;
            let s = &mut this.entries[index].settings;
            crate::sections::Section::new("Verarbeitungsstufen").show(ui, |ui| {
                use develop::inspect::Stage;
                // Test hook for screenshots: GRAINEO_STAGE=<1…7>[d] selects a stage once (d = difference)
                static STAGE_ENV: std::sync::Once = std::sync::Once::new();
                STAGE_ENV.call_once(|| {
                    if let Ok(v) = engine::env::var("GRAINEO_STAGE") {
                        let n: usize = v.trim_end_matches('d').parse().unwrap_or(0);
                        if let Some(&stage) = n.checked_sub(1).and_then(|i| Stage::ALL.get(i)) {
                            s.view = View::Stage { stage, diff: v.ends_with('d'), gain: 3 };
                        }
                    }
                });
                let cur = match s.view {
                    View::Stage { stage, diff, gain } => Some((stage, diff, gain)),
                    _ => None,
                };
                let (diff, gain) = cur.map_or((false, 3), |(_, d, g)| (d, g));
                for st in Stage::ALL {
                    if lr::list_item(ui, crate::tr(st.label()), cur.is_some_and(|c| c.0 == st)).clicked() {
                        s.view = View::Stage { stage: st, diff: diff && st.diff_label().is_some(), gain };
                    }
                }
                ui.add_space(4.0);
                // after a click in the list the new stage applies (otherwise it would be
                // overwritten below with the previous one)
                let cur = match s.view {
                    View::Stage { stage, diff, gain } => Some((stage, diff, gain)),
                    _ => None,
                };
                // Fixed layout (toggle and sliders always in the same place, locked if needed),
                // so that nothing jumps when changing the stage
                let (stage, mut diff, gain) = cur.unwrap_or((Stage::Final, false, gain));
                let has_diff = cur.is_some() && stage.diff_label().is_some();
                let mut g = gain as f64;
                ui.add_enabled_ui(has_diff, |ui| {
                    lr::segmented(ui, &mut diff, &[(false, crate::tr("Stufe")), (true, crate::tr("Differenz"))]);
                    ui.add_space(2.0);
                    ui.add_enabled_ui(diff, |ui| {
                        lr::slider_hint(ui, "Verstärkung", &mut g, 0.0..=8.0, 3.0, 1.0, "Differenz × 2ⁿ (3 = × 8); grau = keine Änderung");
                    });
                });
                if cur.is_some() {
                    s.view = View::Stage { stage, diff: diff && has_diff, gain: g.round().clamp(0.0, 8.0) as u8 };
                    let text = if diff && has_diff { stage.diff_label().unwrap_or_default() } else { stage.explain() };
                    ui.label(egui::RichText::new(crate::tr(text)).small().color(lr::TEXT()));
                    let (note, exact) = develop::inspect::exactness(stage, has_spp, prepared);
                    let note = crate::tr(note);
                    let color = if exact { lr::STATE_OK() } else { lr::TEXT_DIM() };
                    ui.label(egui::RichText::new(if exact { format!("● {note}") } else { format!("○ {note}") }).small().color(color));
                } else {
                }
            });
        });

        tray.add("Parade & Waveform", |ui, cx: &mut SensorPass| {
            let scope = &mut cx.scope;
            crate::sections::Section::new("Parade & Waveform").show(ui, |ui| {
                lr::segmented(ui, scope, &lr::Scope::ALL.map(|m| (m, m.label())));
                ui.add_space(2.0);
                lr::scope_view(ui, scope_tex.as_ref(), *scope);
            });
        });

        tray.add("Rohhistogramm & Belichtung", |ui, cx: &mut SensorPass| {
            let this = &mut *cx.app;
            crate::sections::Section::new("Rohhistogramm & Belichtung").show(ui, |ui| {
                histogram(ui, &hist, 96.0, true);
                ui.add_space(2.0);
                ui.label(egui::RichText::new(crate::tr("Reserve bis Sättigung")).color(lr::TEXT_DIM()));
                // one value column with the rest of the tray (labels as wide as a field label)
                egui::Grid::new("ettr").num_columns(2).spacing([10.0, 2.0]).min_col_width(94.0).show(ui, |ui| {
                    for (c, name) in [(0, "unten"), (1, "Mitte"), (2, "oben")] {
                        let h = headroom[c];
                        let (text, color) = if h.is_nan() {
                            ("–".to_string(), lr::TEXT_DIM())
                        } else if h <= 0.05 {
                            (crate::tr("ausgebrannt").to_string(), lr::STATE_ERROR())
                        } else {
                            (format!("{h:+.1} EV"), if h < 0.5 { lr::STATE_WARN() } else { lr::TEXT() })
                        };
                        ui.label(egui::RichText::new(crate::tr(name)).color(lr::TEXT_DIM()));
                        ui.label(egui::RichText::new(text).color(color).monospace());
                        ui.end_row();
                    }
                });
            });
        });

        tray.add("Messfeld (Rauschen & SNR)", |ui, cx: &mut SensorPass| {
            let this = &mut *cx.app;
            let mut measure = this.measure;
            crate::sections::Section::new("Messfeld (Rauschen & SNR)").show(ui, |ui| {
                ui.horizontal(|ui| {
                    lr::toggle(ui, &mut measure, crate::tr("Messfeld aufziehen"));
                });
                match &this.stats {
                    Some((i, [_, _, w, h], st)) if *i == index => {
                        ui.label(egui::RichText::new(crate::trf!("{w} × {h} Pixel, Rohdaten nach Schwarzabzug (Sensoreinheiten)", w = w, h = h)).small().color(lr::TEXT_DIM()));
                        egui::Grid::new("stats").num_columns(6).striped(true).spacing([10.0, 2.0]).show(ui, |ui| {
                            for t in ["", crate::tr("Mittel"), crate::tr("Std."), crate::tr("Rauschen"), crate::tr("SNR"), crate::tr("Clip")] {
                                ui.label(egui::RichText::new(t).small().color(lr::TEXT_DIM()));
                            }
                            ui.end_row();
                            for (c, name) in [(2, "oben"), (1, "Mitte"), (0, "unten")] {
                                let l = &st[c];
                                ui.label(name);
                                ui.monospace(format!("{:.1}", l.mean));
                                ui.monospace(format!("{:.2}", l.std));
                                ui.monospace(format!("{:.2}", l.noise));
                                ui.monospace(if l.snr_db().is_nan() { "–".into() } else { format!("{:.1} dB", l.snr_db()) });
                                ui.monospace(format!("{:.1} %", l.clipped * 100.0));
                                ui.end_row();
                            }
                        });
                        if st[2].noise > 0.0 {
                            ui.label(
                                egui::RichText::new(crate::trf!("Rauschen unten/oben: × {a} · Mitte/oben: × {b}", a = format!("{:.2}", st[0].noise / st[2].noise), b = format!("{:.2}", st[1].noise / st[2].noise)))
                                .small()
                                .color(lr::TEXT_DIM()),
                            );
                        }
                        ui.label(
                            egui::RichText::new(crate::tr("„Rauschen“ = Differenz waagerechter Nachbarn / √2 – unabhängig von Verläufen im Feld. Für saubere Werte eine gleichmäßige Fläche messen."))
                                .small()
                                .color(lr::TEXT_DIM()),
                        );
                    }
                    _ => {
                        ui.label(egui::RichText::new(crate::tr("Noch kein Messfeld – z. B. Himmel oder eine graue Fläche aufziehen.")).small().color(lr::TEXT_DIM()));
                    }
                }
            });
            if measure != this.measure {
                this.measure = measure;
            }
        });

        tray.add("Kalibrierdaten (CAMF)", |ui, cx: &mut SensorPass| {
            let this = &mut *cx.app;
            crate::sections::Section::new("Kalibrierdaten (CAMF)").show(ui, |ui| {
                ui.label(
                    egui::RichText::new(crate::tr("Sigmas Werkskalibrierung in jeder Datei: Flat-Field-Karten, Farbmatrizen, Weißabgleich-Tabellen, Rauschmodelle, Defektpixel."))
                        .small()
                        .color(lr::TEXT_DIM()),
                );
                // Test hook: GRAINEO_CAMF=<entry> opens the inspector directly
                let auto = engine::env::var("GRAINEO_CAMF").ok().filter(|_| this.camf.index.is_none());
                if let Some(name) = &auto {
                    this.camf.select(name);
                }
                if ui.button(crate::tr("CAMF-Inspektor öffnen …")).clicked() || auto.is_some() {
                    this.camf.open = true;
                    if this.camf.index != Some(index) {
                        this.camf.index = Some(index);
                        this.camf.camf = None;
                        this.camf.error = None;
                        this.worker.send(Job::Camf { index, path: path.clone() });
                    }
                }
            });
        });

        tray.add("Schichten exportieren", |ui, cx: &mut SensorPass| {
            let this = &mut *cx.app;
            crate::sections::Section::new("Schichten exportieren").show(ui, |ui| {
                ui.label(
                    egui::RichText::new(crate::tr("Drei lineare 16-Bit-Graustufen-TIFFs (unten, Mitte, oben) in voller Auflösung – für eigene Mischungen, Analysen oder Astro-Stacking."))
                        .small()
                        .color(lr::TEXT_DIM()),
                );
                crate::lr::checkbox(ui, &mut this.layers_flat, crate::tr("Flat-Field anwenden (Spatial Gain + Farbschatten)"));
                if ui.button(crate::tr("Schichten speichern …")).clicked() {
                    let start = path.parent().unwrap_or(std::path::Path::new("/")).to_path_buf();
                    file_dialog::target_folder(ui.ctx(), "schichten-speichern", move |d| d.set_directory(start));
                }
                if let Some(dir) = file_dialog::fetch_one("schichten-speichern") {
                    this.layers_status = crate::tr("Wird gespeichert …").into();
                    this.worker.send(Job::ExportLayers { id: session_id, dir, flat_field: this.layers_flat });
                }
                if !this.layers_status.is_empty() {
                    ui.label(egui::RichText::new(crate::menu::i18n::tr_msg(&this.layers_status)).small());
                }
            });
        });

        tray.add("Aufnahme", |ui, _: &mut SensorPass| {
            crate::sections::Section::new("Aufnahme").show(ui, |ui| info_grid(ui, &info));
        });
        let mut cx = SensorPass { app: self, scope };
        tray.run(ui, &mut cx);
        let scope = cx.scope;
        if scope != self.scope {
            self.scope = scope;
            if let Some(f) = app_file("view.txt") {
                let _ = sysdirs::vfs::write(f, scope.key());
            }
            if let Some(c) = &mut self.current {
                c.scope_tex = None;
            }
            self.rendered_for = None;
        }
    }
}

/// File that holds the last opened folder.
/// Small file in the app folder under "Application Support" (folder is created).
fn app_file(name: &str) -> Option<PathBuf> {
    // same location as the library (test runs: GRAINEO_DATA_DIR)
    let dir = library::data_dir();
    let _ = sysdirs::vfs::create_dir_all(&dir);
    Some(dir.join(name))
}

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// Gap between the surfaces and the window edge (window ground, no surface of its own).
/// 1.7 (user, 29.11.2026): no triangle and no click any more – the panels are shown and hidden with the
/// buttons in the top bar and the module bar; only the distance to the window edge stays.
/// Always returns false (nothing to toggle); the callers keep their toggle code for the old behaviour.
fn edge_strip(ui: &mut egui::Ui, id: &str, edge: Edge, _shown: bool) -> bool {
    let frame = egui::Frame::new();
    let size = lr::GAP;
    let body = |_: &mut egui::Ui| false;
    match edge {
        Edge::Top => egui::Panel::top(id).show_separator_line(false).resizable(false).exact_size(size).frame(frame).show(ui, body).inner,
        Edge::Bottom => egui::Panel::bottom(id).show_separator_line(false).resizable(false).exact_size(size).frame(frame).show(ui, body).inner,
        Edge::Left => egui::Panel::left(id).show_separator_line(false).resizable(false).exact_size(size).frame(frame).show(ui, body).inner,
        Edge::Right => egui::Panel::right(id).show_separator_line(false).resizable(false).exact_size(size).frame(frame).show(ui, body).inner,
    }
}

/// Bounds of a layer share in the B&W mix.
const MIX_MIN: f32 = 0.0;
const MIX_MAX: f32 = 1.0;

/// Set layer share `i` to `v`; the other two take the remainder in their previous ratio, the sum stays 1.
fn set_mix(alt: [f32; 3], i: usize, v: f32) -> [f32; 3] {
    let v = v.clamp(MIX_MIN, MIX_MAX);
    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
    let rest = 1.0 - v;
    let so = alt[j] + alt[k];
    let mut nj = if so.abs() > 0.02 { alt[j] * rest / so } else { rest / 2.0 };
    nj = nj.clamp(MIX_MIN, MIX_MAX);
    let nk = (rest - nj).clamp(MIX_MIN, MIX_MAX);
    let nj = (rest - nk).clamp(MIX_MIN, MIX_MAX);
    let mut m = [0.0; 3];
    m[i] = v;
    m[j] = nj;
    m[k] = nk;
    m
}

/// Free space around the photo in crop mode (points per side).
const CROP_MARGIN: f32 = 22.0;
/// Grip radius of a crop corner (points).
const CROP_CORNER_GRIP: f32 = 20.0;
/// Grip distance of a crop edge (points, along its whole length).
const CROP_EDGE_GRIP: f32 = 9.0;

/// Distance of `p` from the segment `a`–`b` (screen points).
fn distance_to_segment(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// Ongoing crop gesture.
#[derive(Clone, Copy)]
enum CropDrag {
    Move { start: Frame, from: [f32; 2] },
    /// `from`/`center`: pointer start and frame centre on screen
    Rotate { start: Frame, from: [f32; 2], center: [f32; 2] },
    /// `side`: −1/0/+1 per axis (corner or edge)
    Resize { side: [f32; 2], start: Frame },
}

impl CropDrag {
    /// The crop when the drag started.
    fn start(&self) -> Frame {
        match self {
            CropDrag::Move { start, .. } | CropDrag::Rotate { start, .. } | CropDrag::Resize { start, .. } => *start,
        }
    }
}

/// Rotate cursor (arc with two arrowheads) at `p`, curved around the frame centre `center`.
fn rotate_cursor(painter: &egui::Painter, p: egui::Pos2, center: egui::Pos2) {
    // a small curved double arrow (about 16 pt) bulging away from the centre of the frame: a thin light line in a dark
    // contour, readable on any ground; drawn instead of the system pointer (egui has no rotation pointer)
    let away = (p - center).normalized();
    let away = if away.is_finite() && away.length() > 0.5 { away } else { egui::vec2(1.0, 0.0) };
    let a0 = away.y.atan2(away.x);
    let (radius, half) = (7.0, 1.05);
    let c = p - away * radius;
    let point = |t: f32| c + egui::vec2((a0 + t).cos(), (a0 + t).sin()) * radius;
    let arc: Vec<egui::Pos2> = (0..=16).map(|i| point(-half + 2.0 * half * i as f32 / 16.0)).collect();
    // arrow heads along the tangent at both ends
    let head = |end: egui::Pos2, before: egui::Pos2| {
        let r = (end - before).normalized();
        let n = egui::vec2(-r.y, r.x);
        vec![end + r * 3.5, end - r * 1.5 + n * 3.2, end - r * 1.5 - n * 3.2]
    };
    let (a, b) = (head(arc[0], arc[1]), head(arc[16], arc[15]));
    let (dark, light) = (Color32::from_black_alpha(200), Color32::from_gray(248));
    painter.add(egui::Shape::line(arc.clone(), egui::Stroke::new(3.2, dark)));
    for t in [&a, &b] {
        painter.add(egui::Shape::convex_polygon(t.clone(), dark, egui::Stroke::new(1.6, dark)));
    }
    painter.add(egui::Shape::line(arc, egui::Stroke::new(1.3, light)));
    for t in [a, b] {
        painter.add(egui::Shape::convex_polygon(t, light, egui::Stroke::NONE));
    }
}

/// Draws a texture showing the source rectangle `src` (x, y, w, h in source pixels)
/// as it appears in the crop `frame`, which is mapped onto `rect` (screen).
/// Test hook `GRAINEO_ZOOM_TEST="1@6,fit@9,2@10,pan:300:-120@11"` (only with `GRAINEO_DATA_DIR`): sets the zoom of the
/// single view after the given seconds – a number is a multiple of 100 %, `fit` fits the image, `pan:dx:dy` pans by points,
/// `report` logs zoom and pan –
/// for measuring zoom and pan sequences without mouse control. `ramp:<n>:<s>` zooms smoothly (every frame, like a
/// pinch or scroll gesture) to `n` × 100 % within `s` seconds. While the hook is active, frames slower than 25 ms
/// are logged ("zoom test frame"). Returns the new zoom and pan when a step is due.
fn zoom_test_step(zoom: f32, pan: egui::Vec2, one: f32) -> Option<(f32, egui::Vec2)> {
    type Ramp = (sysdirs::clock::Instant, f32, f32, f64);
    type Steps = (sysdirs::clock::Instant, Vec<(String, f64)>, Option<Ramp>);
    static STEPS: Mutex<Option<Steps>> = Mutex::new(None);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return None;
    }
    let spec = engine::env::var("GRAINEO_ZOOM_TEST").ok()?;
    let mut g = STEPS.lock().unwrap();
    let (start, list, ramp) = g.get_or_insert_with(|| {
        let list = spec.split(',').filter_map(|t| t.rsplit_once('@').and_then(|(k, s)| Some((k.trim().to_string(), s.trim().parse().ok()?)))).collect();
        (sysdirs::clock::Instant::now(), list, None)
    });
    let t = start.elapsed().as_secs_f64();
    if let Some((r0, from, to, dur)) = *ramp {
        let u = (r0.elapsed().as_secs_f64() / dur).clamp(0.0, 1.0) as f32;
        let z = (from.ln() + (to.ln() - from.ln()) * u).exp().max(1.0);
        if u >= 1.0 {
            *ramp = None;
            log(&format!("zoom test: ramp to {to:.3} done after {t:.2} s"));
        }
        return Some((z, pan * (z / zoom.max(1e-3))));
    }
    let pos = list.iter().position(|(_, s)| t >= *s)?;
    let (what, _) = list.remove(pos);
    log(&format!("zoom test: {what} after {t:.1} s"));
    let parts: Vec<&str> = what.split(':').collect();
    match parts.as_slice() {
        ["fit"] => Some((1.0, egui::Vec2::ZERO)),
        ["report"] => {
            log(&format!("zoom test: report zoom {zoom:.3} pan {:.1} {:.1}", pan.x, pan.y));
            None
        }
        ["pan", dx, dy] => Some((zoom, pan + egui::vec2(dx.parse().ok()?, dy.parse().ok()?))),
        ["ramp", n, s] => {
            *ramp = Some((sysdirs::clock::Instant::now(), zoom, (n.parse::<f32>().ok()? * one).max(1.0), s.parse().ok()?));
            None
        }
        [n] => Some(((n.parse::<f32>().ok()? * one).max(1.0), pan)),
        _ => None,
    }
}

/// Test hook (with `GRAINEO_ZOOM_TEST`): logs frames slower than 25 ms – gap since the previous frame start and the
/// share of the app's own frame code (the rest is painting, uploading textures and waiting for the display).
fn zoom_test_frame(begin: bool, zoom: f32) {
    type Last = (sysdirs::clock::Instant, f64);
    static LAST: Mutex<Option<Last>> = Mutex::new(None);
    if engine::env::var_os("GRAINEO_ZOOM_TEST").is_none() || engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let now = sysdirs::clock::Instant::now();
    let mut g = LAST.lock().unwrap();
    if begin {
        if let Some((prev, ui_ms)) = *g {
            let gap = (now - prev).as_secs_f64() * 1000.0;
            if gap > 25.0 {
                log(&format!("zoom test frame: {gap:.0} ms since the previous frame (its frame code {ui_ms:.0} ms), zoom {zoom:.3}"));
            }
        }
        *g = Some((now, 0.0));
    } else if let Some((b, _)) = *g {
        *g = Some((b, (now - b).as_secs_f64() * 1000.0));
    }
}

/// Seconds without zoom/pan before a finished whole image is uploaded (see `App::full_waiting`).
const FULL_UPLOAD_REST: f64 = 0.25;

/// Whole image at full resolution from the worker, not yet uploaded as textures.
struct FullWaiting {
    index: usize,
    settings: Settings,
    width: usize,
    height: usize,
    rgb: Vec<u8>,
    half: (usize, usize, Vec<u8>),
    seconds: f32,
}

/// Full-resolution image of the zoomed view, split into tiles no larger than the GPU allows (`max_texture_side`).
/// The whole image also carries a level at half the edge length for views below ~75 % (pyramid: less aliasing
/// than minifying the full level, a quarter of the texels).
/// Largest whole image (pixels) kept with preserved gamut at full resolution: 10 bytes per pixel with the half level
/// (≈ 450 MB of textures at 45 MP); larger images get the 8-bit whole image.
const WIDE_FULL_MAX_PIXELS: usize = 45_000_000;

/// The job for the sharp zoomed view: the whole image (`region = None`) or a crop; with preserved gamut where the
/// photo and its settings have it (and at 100 %: `factor` 1), else the 8-bit jobs.
/// `part`: only this part of the detail stage of another format (the planner's `detail_plan::Extent::Rect`).
fn detail_job(c: &Current, settings: &Settings, region: Option<[usize; 4]>, factor: usize, generation: usize, current: engine::live::Counter, edit: engine::jobs::EditStamp, part: Option<[usize; 4]>) -> Job {
    let [fw, fh] = c.loaded.full_size;
    let (index, id, settings) = (c.index, c.loaded.doc(), settings.clone());
    // HDR on: the 8-bit jobs, whose results get their HDR version from the preview's gain map (`hdr_output_ui::DetailSrc`);
    // the preserved-gamut tiles have none and the zoomed view would lose EDR (the preview does the same, see `wide_job`)
    let hdr = c.loaded.facts.as_ref().is_some_and(|f| settings.hdr.effective(f.hdr_auto(), settings.film.is_active()).is_some());
    let wide = !hdr && photo_display::wide_active() && factor == 1 && engine::jobs::wide_detail_possible(&c.loaded, &settings) && (region.is_some() || fw * fh <= WIDE_FULL_MAX_PIXELS);
    match region {
        _ if wide => Job::RenderDetailWide { index, id, settings, region, generation: engine::live::Generation::at(generation, current), edit, part },
        Some(region) => Job::RenderRegion { index, id, settings, region, factor, generation: engine::live::Generation::at(generation, current), edit, part },
        None => Job::RenderFull { index, id, settings, generation: engine::live::Generation::at(generation, current), edit },
    }
}

/// Crops shown zoomed in: pixels stay pixels when magnified, bilinear when reduced (nearest would skip texels).
const DETAIL_OPTIONS: TextureOptions = TextureOptions { magnification: egui::TextureFilter::Nearest, minification: egui::TextureFilter::Linear, ..TextureOptions::NEAREST };

/// Texture of a detail tile: 8 bit (egui, fallback without wgpu render state) or a photo texture (8 bit or with
/// preserved gamut / HDR, `photo_display.rs`) that also has a bilinear binding.
enum TileTex {
    Egui(TextureHandle),
    Photo(Arc<photo_display::PhotoTex>),
}

impl TileTex {
    /// `smooth`: bilinear magnification (photo textures; egui textures stay nearest)
    fn id(&self, smooth: bool) -> egui::TextureId {
        match self {
            TileTex::Egui(t) => t.id(),
            TileTex::Photo(t) if smooth => t.id_smooth(),
            TileTex::Photo(t) => t.id(),
        }
    }
}

struct DetailTex {
    /// texture and its part of the source image (x, y, w, h in image pixels)
    tiles: Vec<(TileTex, [f32; 4])>,
    /// texture pixels (width, height) of this level
    size: [usize; 2],
    /// texture pixels per image pixel of this level (crops of the grain loupe: > 1, half level: about 0.5)
    texel: f32,
    /// bytes of all levels
    bytes: usize,
    coarse: Option<Box<DetailTex>>,
    /// HDR version of the same crop (gain map), drawn instead while HDR is shown
    hdr: Option<Box<DetailTex>>,
    /// the tiles hold values beyond sRGB (photo textures)
    wide: bool,
}

impl DetailTex {
    /// `rgb` (`width`×`height`, 8 bit) shows `region` of the source image, `factor` texture pixels per image pixel.
    fn new(ctx: &egui::Context, name: &str, width: usize, height: usize, rgb: &[u8], region: [usize; 4], factor: usize, max_side: usize) -> Self {
        let f = factor.max(1) as f32;
        let to_src = |r: [usize; 4]| [region[0] as f32 + r[0] as f32 / f, region[1] as f32 + r[1] as f32 / f, r[2] as f32 / f, r[3] as f32 / f];
        // as photo textures with a nearest and a bilinear binding (`detail_filter`), else as egui textures
        if let Some(t) = photo_display::tiles_rgb8(width, height, rgb, max_side.min(photo_display::max_texture_side())) {
            let bytes = t.iter().map(|(t, _)| t.bytes()).sum();
            let tiles = t.into_iter().map(|(t, r)| (TileTex::Photo(t), to_src(r))).collect();
            return DetailTex { tiles, size: [width, height], texel: f, bytes, coarse: None, hdr: None, wide: false };
        }
        let edge = max_side.max(256);
        let mut tiles = Vec::new();
        for ty in (0..height).step_by(edge) {
            for tx in (0..width).step_by(edge) {
                let (tw, th) = ((width - tx).min(edge), (height - ty).min(edge));
                let img = if (tw, th) == (width, height) {
                    ColorImage::from_rgb([width, height], rgb)
                } else {
                    let mut part = Vec::with_capacity(tw * th * 3);
                    for y in ty..ty + th {
                        part.extend_from_slice(&rgb[(y * width + tx) * 3..(y * width + tx + tw) * 3]);
                    }
                    ColorImage::from_rgb([tw, th], &part)
                };
                tiles.push((TileTex::Egui(ctx.load_texture(name, img, DETAIL_OPTIONS)), to_src([tx, ty, tw, th])));
            }
        }
        DetailTex { tiles, size: [width, height], texel: f, bytes: width * height * 4, coarse: None, hdr: None, wide: false }
    }

    /// From photo textures (`photo_display::tiles`) of `region` (image pixels, at full resolution), optionally with the
    /// half level of the same region.
    fn from_photo(tiles: photo_display::Tiles, size: [usize; 2], region: [usize; 4], half: Option<(usize, usize, photo_display::Tiles)>) -> Self {
        let map = |tiles: photo_display::Tiles, (fx, fy): (f32, f32)| -> Vec<(TileTex, [f32; 4])> {
            tiles.into_iter().map(|(t, r)| (TileTex::Photo(t), [region[0] as f32 + r[0] as f32 * fx, region[1] as f32 + r[1] as f32 * fy, r[2] as f32 * fx, r[3] as f32 * fy])).collect()
        };
        let texel = |w: usize| w as f32 / region[2].max(1) as f32;
        let coarse = half.map(|(hw, hh, t)| {
            let bytes = t.iter().map(|(t, _)| t.bytes()).sum();
            Box::new(DetailTex { tiles: map(t, (region[2] as f32 / hw as f32, region[3] as f32 / hh as f32)), size: [hw, hh], texel: texel(hw), bytes, coarse: None, hdr: None, wide: true })
        });
        let bytes = tiles.iter().map(|(t, _)| t.bytes()).sum::<usize>() + coarse.as_ref().map_or(0, |c| c.bytes);
        DetailTex { tiles: map(tiles, (region[2] as f32 / size[0].max(1) as f32, region[3] as f32 / size[1].max(1) as f32)), size, texel: texel(size[0]), bytes, coarse, hdr: None, wide: true }
    }

    /// `rgb` (`width`×`height`, 8 bit) shows all of `region` (image pixels), reduced: fewer texture pixels than image
    /// pixels (the half level of a crop, the half-resolution view of a weak computer).
    fn scaled(ctx: &egui::Context, name: &str, width: usize, height: usize, rgb: &[u8], region: [usize; 4], max_side: usize) -> Self {
        let mut c = DetailTex::new(ctx, name, width, height, rgb, [0, 0, width, height], 1, max_side);
        // texture pixels → image pixels of `region`
        let (fx, fy) = (region[2] as f32 / width as f32, region[3] as f32 / height as f32);
        for (_, src) in &mut c.tiles {
            *src = [region[0] as f32 + src[0] * fx, region[1] as f32 + src[1] * fy, src[2] * fx, src[3] * fy];
        }
        c.texel = width as f32 / region[2].max(1) as f32;
        c
    }

    /// Add the level at half resolution (`rgb`: `width`×`height`) for the same region.
    fn with_coarse(mut self, ctx: &egui::Context, width: usize, height: usize, rgb: &[u8], region: [usize; 4], max_side: usize) -> Self {
        let c = DetailTex::scaled(ctx, "detail-half", width, height, rgb, region, max_side);
        self.bytes += c.bytes;
        self.coarse = Some(Box::new(c));
        self
    }

    fn size(&self) -> [usize; 2] {
        self.size
    }

    /// `scale`: screen pixels per image pixel. Full and half level are chosen, blended and filtered by
    /// `detail_filter::plan` (no aliasing in reduced views, exact pixels at 100 %).
    fn paint(&self, painter: &egui::Painter, frame: &Frame, rect: egui::Rect, tint: Color32, scale: f32) {
        if let Some(h) = self.hdr.as_ref().filter(|_| photo_display::hdr_frame()) {
            return h.paint(painter, frame, rect, tint, scale);
        }
        let transformed = frame.angle.abs() > 1e-4 || frame.has_perspective();
        let plan = detail_filter::plan(scale / self.texel.max(1e-6), self.coarse.is_some(), transformed);
        if plan.full {
            for (t, src) in &self.tiles {
                paint_src_quad(painter, t.id(plan.smooth), *src, frame, rect, tint);
            }
        }
        if let Some(c) = self.coarse.as_ref().filter(|_| plan.half > 0.0) {
            // the half level is always bilinear (it is a prefiltered reduction, never shown as pixels)
            let tint = if plan.full { tint.gamma_multiply(plan.half) } else { tint };
            for (t, src) in &c.tiles {
                paint_src_quad(painter, t.id(true), *src, frame, rect, tint);
            }
        }
    }
}

/// Kind of placeholder in the viewer: the last finished picture of the photo itself (see `App::kept_view`).
const KEPT_VIEW: &str = "kept";

/// Small loading spinner without text, `alpha` 0…1. Two-tone so it stays visible on any image: a very faint dark disc,
/// a dark halo (slightly wider) under the ring and the turning arc, the arc itself light.
/// Quiet spinner at the bottom left of the image area (state slot 0: loading, 1: Sigma refinement): appears only after
/// `work_step::show_after` of waiting, fades in and out; with `progress` the one circle fills up (from the top, clockwise)
/// instead of turning.
fn quiet_spinner(state: &mut (f32, f64, Option<f64>), ctx: &egui::Context, painter: &egui::Painter, area: egui::Rect, want: bool, progress: Option<f32>, now: f64) {
    {
        let (alpha, last, since) = *state;
        let since = if want { Some(since.unwrap_or(now)) } else { None };
        // only a longer wait shows it (`work_step::show_after`: 2 s, or 0.3 s with "Rechenanzeige: Immer")
        let show = want && since.is_some_and(|t| now - t > work_step::show_after());
        let dt = (now - last).clamp(0.0, 0.1) as f32;
        let a = (alpha + if show { dt / 0.25 } else { -dt / 0.2 }).clamp(0.0, 1.0);
        *state = (a, now, since);
        if a > 0.0 {
            let c = spinner_spot(area, &spinner_avoid(ctx));
            // one circle: it fills while a share is known, else it turns
            spinner(painter, c, 6.5, now, a, progress);
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else if want {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

/// Filmstrip cell height from which a series number is a button (smaller cells only show it).
const STRIP_NUMBER_BUTTON_H: f32 = 56.0;

/// Room a spinner takes with its progress ring (radius, points).
const SPINNER_REACH: f32 = 12.0;

/// What a loading spinner keeps clear of: the floating fields and the mini tone equalizer on the photo.
fn spinner_avoid(ctx: &egui::Context) -> Vec<egui::Rect> {
    let mut v = section_dock::field_rects();
    v.extend(tone_eq_ui::mini_rect(ctx));
    v
}

/// Centre of the loading spinner (1.7, user 29.11.2026): at the bottom left of the photo `area`, 6 pt from its edges
/// (the info bar sits at the top left). Something in the way (`avoid`: the mini equalizer, a floating field) moves it
/// up above that, 6 pt apart; if no place is free up there, it goes right of it. Never on top of either.
fn spinner_spot(area: egui::Rect, avoid: &[egui::Rect]) -> egui::Pos2 {
    let d = lr::GAP + SPINNER_REACH;
    let at = |c: egui::Pos2| egui::Rect::from_center_size(c, egui::vec2(2.0 * SPINNER_REACH, 2.0 * SPINNER_REACH));
    let hit = |c: egui::Pos2| avoid.iter().copied().find(|r| r.intersects(at(c)));
    let mut c = area.left_bottom() + egui::vec2(d, -d);
    // upwards past whatever is in the way
    for _ in 0..avoid.len() + 1 {
        match hit(c) {
            Some(r) => c.y = r.top() - d,
            None if c.y >= area.top() + d => return c,
            None => break,
        }
    }
    // no room above (or still covered): right of the things at the bottom left
    let mut c = area.left_bottom() + egui::vec2(d, -d);
    for _ in 0..avoid.len() + 1 {
        match hit(c) {
            Some(r) => c.x = r.right() + d,
            None => return c,
        }
    }
    c
}

#[cfg(test)]
mod spinner_spot_tests {
    use super::*;

    #[test]
    fn the_spinner_sits_bottom_left_and_gives_way() {
        let area = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 600.0));
        let free = spinner_spot(area, &[]);
        assert_eq!(free, egui::pos2(118.0, 632.0));
        // the mini equalizer at the bottom left (14 pt in, 200 × 96): the spinner goes above it
        let mini = egui::Rect::from_min_size(egui::pos2(114.0, 650.0 - 14.0 - 96.0), egui::vec2(200.0, 96.0));
        let c = spinner_spot(area, &[mini]);
        assert!(c.y + SPINNER_REACH <= mini.top() - lr::GAP + 0.01 && c.x == free.x, "{c:?}");
        // a field covering the whole left side: right of it
        let field = egui::Rect::from_min_max(egui::pos2(100.0, 50.0), egui::pos2(420.0, 650.0));
        let c = spinner_spot(area, &[field]);
        assert!(c.x - SPINNER_REACH >= field.right() + lr::GAP - 0.01 && c.y == free.y, "{c:?}");
    }
}

/// The loading circle: a turning arc, or with `progress` (0…1) an arc that fills from the top clockwise.
fn spinner(painter: &egui::Painter, center: egui::Pos2, radius: f32, now: f64, alpha: f32, progress: Option<f32>) {
    let dark = |a: f32| Color32::from_black_alpha((255.0 * a * alpha) as u8);
    let light = |a: f32| crate::lr::overlay((255.0 * a * alpha) as u8);
    painter.circle_filled(center, radius + 3.5, dark(0.20));
    painter.circle_stroke(center, radius, egui::Stroke::new(3.5, dark(0.35)));
    painter.circle_stroke(center, radius, egui::Stroke::new(2.0, light(0.18)));
    let (start, sweep) = match progress {
        // at least a short arc, so the circle never looks empty
        Some(p) => (-std::f32::consts::FRAC_PI_2, p.clamp(0.04, 1.0) * std::f32::consts::TAU),
        None => ((now * 5.0) as f32, std::f32::consts::PI * 0.6),
    };
    let points: Vec<egui::Pos2> = (0..=40).map(|i| {
        let t = start + i as f32 / 40.0 * sweep;
        center + egui::vec2(t.cos(), t.sin()) * radius
    }).collect();
    painter.add(egui::Shape::line(points.clone(), egui::Stroke::new(3.5, dark(0.35))));
    painter.add(egui::Shape::line(points, egui::Stroke::new(2.0, light(0.75))));
}

/// Visible region `r` with a margin of `share` of its size on every side, clamped to the image (`size`).
fn region_with_margin(r: [usize; 4], share: f32, size: [usize; 2]) -> [usize; 4] {
    let (mx, my) = ((r[2] as f32 * share) as usize, (r[3] as f32 * share) as usize);
    let (x0, y0) = (r[0].saturating_sub(mx), r[1].saturating_sub(my));
    let (x1, y1) = ((r[0] + r[2] + mx).min(size[0]), (r[1] + r[3] + my).min(size[1]));
    [x0, y0, x1.saturating_sub(x0).max(1), y1.saturating_sub(y0).max(1)]
}

/// Ground around the photo: black in the full screen preview, else the window ground.
fn bg_of_view(full: bool) -> Color32 {
    if full { Color32::BLACK } else { lr::IMAGE_BG() }
}

fn paint_src_quad(painter: &egui::Painter, tex: egui::TextureId, src: [f32; 4], frame: &Frame, rect: egui::Rect, tint: Color32) {
    let [x, y, w, h] = src;
    // Without perspective the mapping is affine: two triangles are exact. With perspective
    // (projective) a fine mesh, so the texture does not kink along the diagonals.
    let n = if frame.has_perspective() { 32 } else { 1 };
    let mut mesh = egui::Mesh::with_texture(tex);
    for j in 0..=n {
        for i in 0..=n {
            let (tu, tv) = (i as f32 / n as f32, j as f32 / n as f32);
            let u = frame.from_src([x + w * tu, y + h * tv]);
            mesh.vertices.push(egui::epaint::Vertex { pos: rect.min + egui::vec2(u[0], u[1]) * rect.size(), uv: egui::pos2(tu, tv), color: tint });
        }
    }
    for j in 0..n {
        for i in 0..n {
            let a = (j * (n + 1) + i) as u32;
            let b = a + n as u32 + 1;
            mesh.add_triangle(a, a + 1, b + 1);
            mesh.add_triangle(a, b + 1, b);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// View in crop mode: the whole image is rotated back by the fine angle around the centre of the image area, so that the
/// frame stays axis-aligned and the image rotates behind it. `forward`: image → screen, `back` the reverse.
#[derive(Clone, Copy)]
struct ViewTransform {
    center: egui::Pos2,
    s: f32,
    c: f32,
}

impl ViewTransform {
    fn new(center: egui::Pos2, angle_deg: f32) -> Self {
        let a = (-angle_deg).to_radians();
        Self { center, s: a.sin(), c: a.cos() }
    }
    fn forward(&self, p: egui::Pos2) -> egui::Pos2 {
        let d = p - self.center;
        self.center + egui::vec2(self.c * d.x - self.s * d.y, self.s * d.x + self.c * d.y)
    }
    fn back(&self, q: egui::Pos2) -> egui::Pos2 {
        let d = q - self.center;
        self.center + egui::vec2(self.c * d.x + self.s * d.y, -self.s * d.x + self.c * d.y)
    }
}

/// Like [`paint_src_quad`], but with the corners additionally rotated by the crop view.
fn paint_src_quad_rotated(painter: &egui::Painter, tex: egui::TextureId, src: [f32; 4], frame: &Frame, rect: egui::Rect, tint: Color32, view_rect: &ViewTransform) {
    let [x, y, w, h] = src;
    let n = if frame.has_perspective() { 32 } else { 1 };
    let mut mesh = egui::Mesh::with_texture(tex);
    for j in 0..=n {
        for i in 0..=n {
            let (tu, tv) = (i as f32 / n as f32, j as f32 / n as f32);
            let u = frame.from_src([x + w * tu, y + h * tv]);
            let pos = view_rect.forward(rect.min + egui::vec2(u[0], u[1]) * rect.size());
            mesh.vertices.push(egui::epaint::Vertex { pos, uv: egui::pos2(tu, tv), color: tint });
        }
    }
    for j in 0..n {
        for i in 0..n {
            let a = (j * (n + 1) + i) as u32;
            let b = a + n as u32 + 1;
            mesh.add_triangle(a, a + 1, b + 1);
            mesh.add_triangle(a, b + 1, b);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}


/// Reductions of a render result for the thumbnail and the stored previews (see `App::thumb_from_render`).
struct ThumbJob {
    index: usize,
    image: i64,
    /// file of the photo the render belongs to
    path: PathBuf,
    generation: u64,
    /// crop of the current image (otherwise the whole render is reduced)
    frame: Option<Frame>,
    /// store the developed view: settings, fingerprint, original (not a virtual copy)
    store: Option<(Settings, u64, bool)>,
    rgb: Vec<u8>,
    width: usize,
    height: usize,
}

struct ThumbDone {
    index: usize,
    image: i64,
    path: PathBuf,
    generation: u64,
    /// developed view (1280 px) with settings, fingerprint and whether it belongs to the original
    view: Option<(ColorImage, Settings, u64, bool)>,
    /// the view as RGB for the library's preview store (originals only)
    view_rgb: Option<image::RgbImage>,
    thumb: ColorImage,
}

impl ThumbJob {
    fn run(self) -> ThumbDone {
        let (rgb, w, h) = (&self.rgb, self.width, self.height);
        let view = match (&self.frame, self.store) {
            (Some(frame), Some((settings, fp, own))) => Some((render_display::color_image(engine::display_render::frame_thumb(rgb, w, h, frame, 1280)), settings, fp, own)),
            _ => None,
        };
        let view_rgb = view.as_ref().filter(|v| v.3).map(|v| color_image_to_rgb(&v.0));
        let thumb = match &self.frame {
            Some(frame) => engine::display_render::frame_thumb(rgb, w, h, frame, 400),
            None => engine::display_render::downscale_rgb(rgb, w, h, 400),
        };
        let thumb = render_display::color_image(thumb);
        ThumbDone { index: self.index, image: self.image, path: self.path, generation: self.generation, view, view_rgb, thumb }
    }
}

/// egui image → RGB image (for the library's preview store).
fn color_image_to_rgb(ci: &ColorImage) -> image::RgbImage {
    let [w, h] = ci.size;
    let raw: Vec<u8> = ci.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
    image::RgbImage::from_raw(w as u32, h as u32, raw).unwrap_or_default()
}


/// Subtle badge at the bottom right of the image area, optionally with a progress bar (0…1).
fn badge(painter: &egui::Painter, area: egui::Rect, text: &str, progress: Option<f32>) -> egui::Rect {
    badge_alpha(painter, area, text, progress, 1.0)
}

fn badge_alpha(painter: &egui::Painter, area: egui::Rect, text: &str, progress: Option<f32>, alpha: f32) -> egui::Rect {
    // light text on the fixed dark plaque in every theme (`overlay` is black in Light)
    let pad = egui::vec2(10.0, 6.0);
    // wrapped when it is wider than the photo area (a narrow window, a long hint): never cut off at the left edge
    let wrap = (area.width() - 24.0 - pad.x * 2.0).max(80.0);
    let galley = painter.layout(crate::menu::i18n::tr_msg(text).into_owned(), egui::FontId::proportional(crate::lr::UI_SIZE), Color32::from_white_alpha((235.0 * alpha) as u8), wrap);
    let bar = if progress.is_some() { 5.0 } else { 0.0 };
    let size = galley.size() + pad * 2.0 + egui::vec2(0.0, bar);
    let min = area.right_bottom() - size - egui::vec2(12.0, 12.0);
    let rect = egui::Rect::from_min_size(min, size);
    navigator::note_corner(painter.ctx(), rect);
    painter.rect_filled(rect, 0.0, Color32::from_black_alpha((165.0 * alpha) as u8));
    painter.galley(rect.min + pad, galley, crate::lr::TEXT_STRONG());
    if let Some(p) = progress {
        let track = egui::Rect::from_min_max(
            egui::pos2(rect.left() + pad.x, rect.bottom() - pad.y - 2.0),
            egui::pos2(rect.right() - pad.x, rect.bottom() - pad.y + 1.0),
        );
        painter.rect_filled(track, 0.0, Color32::from_white_alpha((50.0 * alpha) as u8));
        let done = egui::Rect::from_min_max(track.min, egui::pos2(track.left() + track.width() * p.clamp(0.0, 1.0), track.bottom()));
        painter.rect_filled(done, 0.0, Color32::from_rgba_unmultiplied(120, 170, 255, (230.0 * alpha) as u8));
    }
    rect
}

#[cfg(test)]
mod badge_tests {
    /// The hint of a photo mode (W: a long line) stays inside the photo area, wrapped (QA 1.8.0-test.4: cut off at the
    /// left edge of the photo at 1512 points).
    #[test]
    fn a_long_hint_wraps_inside_the_area() {
        let ctx = egui::Context::default();
        let text = "Weißabgleich · Temperatur: Klick neutral · Rad/Ziehen ändert, ⇧ fein · W: Tönung · ⇧-Klick weitere Probe · −/+ Größe · Esc beendet";
        let _ = crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| {
            let painter = ui.ctx().layer_painter(egui::LayerId::background());
            for w in [856.0, 560.0, 300.0] {
                let area = egui::Rect::from_min_size(egui::pos2(276.0, 46.0), egui::vec2(w, 700.0));
                let r = super::badge(&painter, area, text, None);
                assert!(r.left() >= area.left() && r.right() <= area.right(), "width {w}: {r:?} outside {area:?}");
            }
        });
    }
}

/// Result of the automatic upright for the status: angle, vertical and horizontal perspective in the number format of
/// the interface language ("-1,4° · senkrecht +0,12 …" in German).
#[cfg(test)]
mod upright_text_tests {
    use crate::menu::i18n::{locale::TestLanguage, Language};

    #[test]
    fn upright_text_uses_the_decimal_mark_of_the_language() {
        let _de = TestLanguage::set(Language::De);
        let t = super::show_text(&engine::auto::upright_text(-1.4, 0.12, -0.05, 17));
        assert!(t.starts_with("-1,4°"), "{t}");
        assert!(t.contains("+0,12") && t.contains("-0,05") && t.contains("17"), "{t}");
        assert!(!t.contains("1.4"), "{t}");
        drop(_de);
        let _en = TestLanguage::set(Language::En);
        let t = super::show_text(&engine::auto::upright_text(-1.4, 0.12, -0.05, 17));
        assert!(t.starts_with("-1.4°") && t.contains("+0.12"), "{t}");
    }
}


fn histogram(ui: &mut egui::Ui, h: &[Vec<u32>; 3], height: f32, sqrt: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let dark = crate::lr::theme() == crate::lr::Theme::Dark;
    painter.rect_filled(rect, 0.0, if dark { crate::lr::gray(20) } else { crate::lr::SCOPE_BG() });
    // Do not use the outermost bins (pure black/white) for scaling
    let max = h.iter().flat_map(|v| v[1..v.len() - 1].iter()).copied().max().unwrap_or(1).max(1) as f32;
    let colors = if dark {
        [
            Color32::from_rgba_unmultiplied(255, 80, 80, 150),
            Color32::from_rgba_unmultiplied(80, 255, 80, 150),
            Color32::from_rgba_unmultiplied(90, 140, 255, 150),
        ]
    } else {
        crate::lr::HIST_CHANNELS()
    };
    for (c, bins) in h.iter().enumerate() {
        let n = bins.len();
        let mut pts: Vec<egui::Pos2> = Vec::with_capacity(n + 2);
        pts.push(rect.left_bottom());
        for (i, &v) in bins.iter().enumerate() {
            let f = v as f32 / max;
            let f = if sqrt { f.sqrt() } else { f };
            let x = rect.left() + rect.width() * i as f32 / (n - 1) as f32;
            pts.push(egui::pos2(x, rect.bottom() - rect.height() * f.min(1.0)));
        }
        pts.push(rect.right_bottom());
        painter.add(egui::Shape::line(pts, egui::Stroke::new(1.3, colors[c])));
    }
    // Clipping hint: share of pure highlights/shadows
    let total: u32 = h[1].iter().sum::<u32>().max(1);
    let hi = h.iter().map(|v| v[v.len() - 1]).max().unwrap_or(0) as f32 / total as f32 * 100.0;
    if hi > 0.1 {
        painter.text(rect.right_top() + egui::vec2(-6.0, 4.0), egui::Align2::RIGHT_TOP, crate::trf!("Lichter {hi} %", hi = format!("{:.1}", hi)), egui::FontId::proportional(10.0), crate::lr::scope_gray(170));
    }
}

/// Is region `inner` (x, y, w, h) entirely inside `outer`?
fn contains(outer: [usize; 4], inner: [usize; 4]) -> bool {
    inner[0] >= outer[0] && inner[1] >= outer[1] && inner[0] + inner[2] <= outer[0] + outer[2] && inner[1] + inner[3] <= outer[1] + outer[3]
}


/// Trace log: with `GRAINEO_LOG` on stderr (complete), additionally in
/// `~/Library/Logs/graineo/run.log` (recreated at every start, at most ≈ 2 MB) – so that
/// a hang can be traced afterwards. The file on disk only contains file names,
/// no folder paths; detailed (full paths) only with `GRAINEO_LOG` or in the test data folder.
/// Test hook `GRAINEO_HOVER_TEST` (see `film_look::hover_test`): logs every change of what the large image shows
/// (current state or hover preview), with the time since the first call.
fn hover_test_log(shown: Option<String>) {
    static LAST: Mutex<Option<(sysdirs::clock::Instant, String)>> = Mutex::new(None);
    if engine::env::var_os("GRAINEO_HOVER_TEST").is_none() || engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Some(shown) = shown else { return };
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let start = g.as_ref().map_or_else(sysdirs::clock::Instant::now, |(t, _)| *t);
    if g.as_ref().is_none_or(|(_, s)| *s != shown) {
        log(&format!("hover test {:.3}s: image shows {shown}", start.elapsed().as_secs_f64()));
        *g = Some((start, shown));
    }
}

/// Does Tab go to the panels (Tab: side panels, ⇧Tab: all panels)? Not while a text field has the keyboard, nor
/// while the detail graph has its own keyboard focus: there Tab moves to the next point (until 1.8.0-test.5 it hid
/// the panels instead).
pub(crate) fn panels_take_tab(ctx: &egui::Context) -> bool {
    !ctx.egui_wants_keyboard_input() && !crate::detail_graph::keyboard_focus(ctx)
}

/// The window lost the focus (another app, Alt-Tab, ⌘-Tab): context menus and other popups close, as menus of the
/// system do. An open menu otherwise waited for the next click when coming back (forum report: the window did not
/// answer any more after Alt-Tab with the filmstrip menu open).
fn close_popups_when_focus_lost(ctx: &egui::Context) {
    static FOCUSED: AtomicBool = AtomicBool::new(true);
    let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
    if FOCUSED.swap(focused, Ordering::Relaxed) && !focused && (egui::Popup::is_any_open(ctx) || ctx.any_popup_open()) {
        egui::Popup::close_all(ctx);
        log("window lost the focus: open menus closed");
        ctx.request_repaint();
    }
}


/// Apply the automatic look to `s` (SPP preview if the settings use it).
/// A section switch of the Edit tray moved (`was` → `now`) while the tray works on the copy `bp` of the switches: apply it
/// to the settings (older stored switch fields kept where they still apply, `Settings::set_section_off`) and the copy.
/// What the sections of the Edit tray share while they are drawn (`App::develop_sections`, `sections::dispatch`):
/// the app, and an automatic function asked for in a header (run once the tray is drawn).
/// What the sections of the Sensor tray of a Sigma photo share while they are drawn (`App::sensor_controls`): the
/// app and the chosen scope (parade or waveform; stored once the tray is drawn).
struct SensorPass<'a> {
    app: &'a mut App,
    scope: lr::Scope,
}

struct EditPass<'a> {
    app: &'a mut App,
    auto: Option<engine::auto::Auto>,
}

fn section_switched(s: &mut Settings, bp: &mut develop::settings::Bypass, sec: develop::settings::Section, was: bool, now: bool) {
    if was != now {
        s.bypass = *bp;
        s.set_section_off(sec, now);
        *bp = s.bypass;
    }
}

/// A value −1 … +1 with sign and two places in the language of the interface (folded white balance of Sigma).
fn signed2(v: f32) -> String {
    let t = crate::menu::i18n::format::decimal(crate::menu::i18n::language(), (v as f64).abs(), 2);
    if v < 0.0 { format!("−{t}") } else { format!("+{t}") }
}

/// Shooting data as a two-column list (name dimmed, value on the right), values copyable.
fn info_grid(ui: &mut egui::Ui, info: &[(String, engine::text::Text)]) {
    for (k, v) in info {
        // other cameras: the exposure comes from rawdev with a decimal point ("f/7.1")
        // values of the computing core are texts (keys with arguments): translated here, nested parts on their own
        let v = if k == "Belichtung" { v.untranslated().de_comma() } else { show_text(v) };
        lr::kv_row(ui, crate::tr(k), &v, false);
    }
}

/// Display name of a Sigma colour mode (CAMF name → localised name or Sigma's spelling).
fn mode_label(m: &str) -> String {
    match m {
        "Standard" => "Standard",
        "Vivid" => crate::tr("Lebendig"),
        "Neutral" => "Neutral",
        "Portrait" => crate::tr("Porträt"),
        "Landscape" => crate::tr("Landschaft"),
        "Monochrome" => crate::tr("Monochrom"),
        "FCBlue" => "FOV Classic Blue",
        "FCYellow" => "FOV Classic Yellow",
        "SunsetRed" => "Sunset Red",
        "ForestGreen" => "Forest Green",
        "TealAndOrange" => "Teal & Orange",
        "" => crate::tr("Wie Aufnahme"),
        develop::settings::LINEAR_MODE => crate::tr("Linear (Szene)"),
        other => other,
    }
    .to_string()
}

/// The photo to precompute the Sigma base for: the next visible one in the direction of travel (`dir` > 0 forward,
/// otherwise backward), `None` at the edge. `visible` is in ascending order.
fn next_in_direction(visible: &[usize], current: usize, dir: isize) -> Option<usize> {
    if dir >= 0 {
        visible.iter().copied().find(|&i| i > current)
    } else {
        visible.iter().copied().rev().find(|&i| i < current)
    }
}

#[cfg(test)]
mod direction_tests {
    use super::next_in_direction;

    #[test]
    fn spp_prefetch_follows_direction() {
        let vis = [0, 2, 3, 7, 9];
        assert_eq!(next_in_direction(&vis, 3, 1), Some(7));
        assert_eq!(next_in_direction(&vis, 3, -1), Some(2));
        assert_eq!(next_in_direction(&vis, 4, 1), Some(7));
        assert_eq!(next_in_direction(&vis, 4, -1), Some(3));
        assert_eq!(next_in_direction(&vis, 9, 1), None);
        assert_eq!(next_in_direction(&vis, 0, -1), None);
        assert_eq!(next_in_direction(&[], 0, 1), None);
    }
}


/// Translate a template with values: `trf!("{n} Fotos", n = n)` (German like `format!`, English from `locales/en-ui.tsv`).
#[macro_export]
macro_rules! trf {
    ($t:literal $(, $k:ident = $v:expr)* $(,)?) => {
        $crate::menu::i18n::fill($crate::menu::i18n::tr($t), &[ $( (stringify!($k), &($v).to_string()) ),* ])
    };
}

/// Short form for display texts: `crate::tr("Deutsch")` (see `i18n/ui.rs`).
pub(crate) use menu::i18n::tr;

/// A text of the computing core (`engine::text`) translated for display: key through `tr`, then its arguments.
pub(crate) fn show_text(t: &engine::text::Text) -> String {
    use engine::text::Text;
    match t {
        Text::Key { key, args } => {
            // a plain value is translated like `trf!` does it (`menu::i18n::fill`), a nested text on its own
            let shown: Vec<String> = args
                .iter()
                .map(|(_, v)| match v {
                    Text::Message(m) => menu::i18n::fill("{v}", &[("v", m.as_str())]),
                    other => show_text(other),
                })
                .collect();
            let args: Vec<(&str, &str)> = args.iter().zip(&shown).map(|((k, _), v)| (k.as_ref(), v.as_str())).collect();
            menu::i18n::fill_names(tr(key), &args)
        }
        Text::Message(m) => menu::i18n::tr_msg(m).into_owned(),
        Text::Verbatim(s) => s.clone(),
        Text::Decimals(s) => menu::i18n::DeComma::de_comma(s.as_str()),
        Text::Number { value, digits } => menu::i18n::format::decimal(menu::i18n::language(), *value, *digits as usize),
        Text::Parts(p) => p.iter().map(show_text).collect(),
        Text::DateTime(iso) => crate::cell_info::capture_text(iso, menu::i18n::language()).unwrap_or_else(|| iso.clone()),
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;

    /// After cropping the histogram counts only the kept part: a photo black on the left, white on the right,
    /// cropped to its right half, has no black left.
    #[test]
    fn histogram_counts_only_the_cropped_part() {
        let (w, h) = (200usize, 100usize);
        let mut rgb = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in w / 2..w {
                rgb[(y * w + x) * 3..(y * w + x) * 3 + 3].fill(230);
            }
        }
        let whole = Frame::from_settings(&Settings::default(), 1200, 600, 0);
        let rgb = std::sync::Arc::new(rgb);
        let all = engine::display_render::shown_histogram(&engine::shown_pixels::ShownPixels::of(rgb.clone(), w, h, &whole));
        assert_eq!((all[0][0], all[0][230]), (100 * 100, 100 * 100));
        let s = Settings { crop: [0.775, 0.5, 0.45, 1.0], ..Settings::default() };
        let cropped = Frame::from_settings(&s, 1200, 600, 0);
        assert!(!cropped.is_identity());
        let part = engine::display_render::shown_histogram(&engine::shown_pixels::ShownPixels::of(rgb, w, h, &cropped));
        assert_eq!(part[0][0], 0, "no black after cropping to the white half");
        assert!(part[0][230] > 0);
    }

    /// Timing (`cargo test … scope_timing -- --ignored --nocapture`): per render of a 2.8-MP preview the work on the UI
    /// thread (old: histogram through the frame; new: the shown pixels once, histogram from them) and on the scope
    /// worker (old: the whole render; new: the shown pixels), for landscape, portrait and a straightened crop.
    #[test]
    #[ignore]
    fn scope_timing() {
        // the histogram of 1.8.0, verbatim, as the reference
        fn framed_histogram_180(rgb: &[u8], w: usize, h: usize, frame: &Frame) -> [Vec<u32>; 3] {
            let mut hist: [Vec<u32>; 3] = std::array::from_fn(|_| vec![0; 256]);
            let k = (w as f32 / frame.sw.max(1.0)).min(h as f32 / frame.sh.max(1.0));
            let (tw, th) = (((frame.w * k).round() as usize).max(1), ((frame.h * k).round() as usize).max(1));
            for y in 0..th {
                for x in 0..tw {
                    let p = frame.to_src([(x as f32 + 0.5) / tw as f32, (y as f32 + 0.5) / th as f32]);
                    if !(0.0..frame.sw).contains(&p[0]) || !(0.0..frame.sh).contains(&p[1]) {
                        continue;
                    }
                    let sx = ((p[0] / frame.sw * w as f32) as usize).min(w - 1);
                    let sy = ((p[1] / frame.sh * h as f32) as usize).min(h - 1);
                    let i = (sy * w + sx) * 3;
                    hist[0][rgb[i] as usize] += 1;
                    hist[1][rgb[i + 1] as usize] += 1;
                    hist[2][rgb[i + 2] as usize] += 1;
                }
            }
            hist
        }
        let (w, h) = (2048usize, 1365usize);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| ((i * 2654435761usize) >> 13) as u8).collect();
        let rgb = std::sync::Arc::new(rgb);
        let ms = |f: &mut dyn FnMut()| {
            let mut best = f64::MAX;
            for _ in 0..7 {
                let t = sysdirs::clock::Instant::now();
                f();
                best = best.min(t.elapsed().as_secs_f64() * 1e3);
            }
            best
        };
        let cases = [
            ("landscape", Settings::default(), 0u8),
            ("portrait (EXIF 6)", Settings::default(), 1),
            ("portrait, straightened crop", Settings { crop: [0.5, 0.5, 0.8, 0.8], crop_angle: 4.0, ..Settings::default() }, 1),
        ];
        for (name, s, cam) in cases {
            let frame = Frame::from_settings(&s, 6000, 4000, cam);
            let old_ui = ms(&mut || {
                std::hint::black_box(if frame.is_identity() {
                    // 1.8.0 without a frame: the plain per-channel count
                    let mut hist: [Vec<u32>; 3] = std::array::from_fn(|_| vec![0; 256]);
                    for p in rgb.chunks_exact(3) {
                        hist[0][p[0] as usize] += 1;
                        hist[1][p[1] as usize] += 1;
                        hist[2][p[2] as usize] += 1;
                    }
                    hist
                } else {
                    framed_histogram_180(&rgb, w, h, &frame)
                });
            });
            let new_ui = ms(&mut || {
                let px = engine::shown_pixels::ShownPixels::of(rgb.clone(), w, h, &frame);
                std::hint::black_box(engine::display_render::shown_histogram(&px));
            });
            let whole = engine::shown_pixels::ShownPixels::of(rgb.clone(), w, h, &Frame::full(w, h, 0));
            let shown = engine::shown_pixels::ShownPixels::of(rgb.clone(), w, h, &frame);
            for (kind, label) in [(2u8, "waveform"), (1, "parade"), (3, "vectorscope")] {
                let old_w = ms(&mut || {
                    std::hint::black_box(histogram_pin::scope_image(kind, &whole, 1));
                });
                let new_w = ms(&mut || {
                    std::hint::black_box(histogram_pin::scope_image(kind, &shown, 1));
                });
                println!("{name}: {label} worker old {old_w:.2} ms, new {new_w:.2} ms");
            }
            println!("{name}: UI thread old {old_ui:.2} ms, new {new_ui:.2} ms");
        }
    }

    #[test]
    fn tilted_frame_is_upright_in_crop_view() {
        let f = Frame { cx: 300.0, cy: 200.0, w: 400.0, h: 250.0, angle: 12.0, q: 0, sw: 800.0, sh: 500.0, pv: 0.0, ph: 0.0, hom: None, wide: None };
        let view_rect = ViewTransform::new(egui::pos2(400.0, 250.0), f.angle);
        let c = f.corners_ori().map(|p| view_rect.forward(egui::pos2(p[0], p[1])));
        assert!((c[0].y - c[1].y).abs() < 1e-3 && (c[3].y - c[2].y).abs() < 1e-3, "top/bottom horizontal: {c:?}");
        assert!((c[0].x - c[3].x).abs() < 1e-3 && (c[1].x - c[2].x).abs() < 1e-3, "left/right vertical: {c:?}");
        // and back
        let p = egui::pos2(123.0, 321.0);
        let q = view_rect.back(view_rect.forward(p));
        assert!((q - p).length() < 1e-3);
    }
}

#[cfg(test)]
mod mix_tests {
    use super::*;

    #[test]
    fn sum_stays_one() {
        let mut m = [0.33, 0.33, 0.34];
        for (i, v) in [(2, 0.97), (0, -0.5), (1, 1.4), (2, 0.0), (0, 1.0), (1, 0.5)] {
            m = set_mix(m, i, v);
            assert!((m.iter().sum::<f32>() - 1.0).abs() < 1e-4, "{m:?}");
            assert!(m.iter().all(|x| (MIX_MIN - 1e-4..=MIX_MAX + 1e-4).contains(x)), "{m:?}");
        }
    }
}

/// Windows: identifier (HWND) of the main window for the menu bar; none elsewhere.
/// Ground of a filmstrip cell: active photo [`lr::ICON_BTN_ON`], selected [`lr::HOVER_FILL`], pointer over an
/// unselected one [`lr::STRIP_HOVER`] (fainter than a selection, so hovering never reads as selecting), else nothing.
fn strip_cell_fill(active: bool, picked: bool, hovered: bool) -> Color32 {
    if active {
        lr::ICON_BTN_ON()
    } else if picked {
        lr::HOVER_FILL()
    } else if hovered {
        lr::STRIP_HOVER()
    } else {
        Color32::TRANSPARENT
    }
}

/// ⌘-click in a single view (filmstrip): what happens to the selection.
#[derive(Debug, PartialEq)]
enum CmdClick {
    /// a photo other than the active one: add to / remove from the selection
    Toggle,
    /// the active photo of a multiple selection: leaves it, this one becomes active
    Next(usize),
    /// the active photo as the only one: nothing (there is always an active photo)
    Nothing,
}

/// `selected`: the selected photos in display order, the active one included.
fn cmd_click_on_active(i: usize, current: Option<usize>, selected: &[usize]) -> CmdClick {
    if current != Some(i) {
        return CmdClick::Toggle;
    }
    let pos = selected.iter().position(|&v| v == i);
    let after = pos.and_then(|p| selected[p + 1..].first().copied());
    let before = pos.and_then(|p| selected[..p].last().copied());
    match after.or(before) {
        Some(n) => CmdClick::Next(n),
        None => CmdClick::Nothing,
    }
}

#[cfg(test)]
mod cmd_click_tests {
    use super::*;
    #[test]
    fn cmd_click_rules_of_the_single_views() {
        // another photo: toggle
        assert_eq!(cmd_click_on_active(3, Some(1), &[1]), CmdClick::Toggle);
        // the active one of several: the next selected becomes active, at the end the previous one
        assert_eq!(cmd_click_on_active(2, Some(2), &[1, 2, 5]), CmdClick::Next(5));
        assert_eq!(cmd_click_on_active(5, Some(5), &[1, 2, 5]), CmdClick::Next(2));
        // the only one: nothing
        assert_eq!(cmd_click_on_active(2, Some(2), &[2]), CmdClick::Nothing);
    }
}

/// The zoom percentage shows only the number, and the longest one ("1600 %") fits its fixed field (1.7 toolbar).
#[cfg(test)]
mod zoom_field_tests {
    use super::*;

    #[test]
    fn zoom_percentage_fits_its_field_at_every_step() {
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        for (fit, fit_pct, pct) in [(true, 23.0, 23.0), (true, 7.0, 7.0), (false, 23.0, 100.0), (false, 23.0, 400.0), (false, 23.0, 1600.0)] {
            let label = zoom_label(fit, fit_pct, pct);
            assert!(!label.contains(crate::tr("Einpassen")), "{label}");
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 200.0))), ..Default::default() };
            let _ = crate::ui_test::run(&ctx, input, |ui| {
                let text = ui.painter().layout_no_wrap(label.clone(), egui::TextStyle::Body.resolve(ui.style()), crate::lr::TEXT_STRONG()).size().x;
                assert!(text + 6.0 <= PCT_W, "{label} does not fit {PCT_W}");
            });
        }
    }
}
