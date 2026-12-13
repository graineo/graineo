//! The seam between graineo's interface and its computing core (the web-version plan, phase 2): the live
//! values both sides share while a job runs ([`cell`], [`live`]) and the frames that carry jobs and results between
//! them when they run in two modules ([`frame`]). Nothing here knows the interface toolkit or the display.

pub mod auto;

pub mod binning_alt;
pub mod cell;
pub mod chart_scene;
pub mod curve_auto;
pub mod display_render;
pub mod doc_query;
pub mod docs;
pub mod env;
pub mod export_diagnosis;
mod export_job;
pub mod export_names;
pub mod fill_ahead;
pub mod film_tiles;
pub mod fingerprint;
pub mod frame;
pub mod hdr_frames;
pub mod hdr_preview;
pub mod hue_hist;
pub mod image_kind;
pub mod job_count;
pub mod jobs;
pub mod lens_identity;
pub mod link;
pub mod live;
pub mod log;
pub mod mem_budget;
pub mod merge_status;
pub mod meta;
pub mod output;
pub mod perf_probe;
pub mod plan_rules;
pub mod pixels;
pub mod preview_hold;
pub mod preview_maker;
pub mod raw_clip;
pub mod raw_open;
pub mod sharp_hold;
pub mod shown_pixels;
pub mod size_limit;
pub mod spp_accept;
pub mod spp_start;
pub mod switches;
pub mod text;
pub mod threads;
pub mod wb_probe;
pub mod wide;
pub mod wire;
pub mod work_step;

pub use live::DocId;
pub use log::log;
