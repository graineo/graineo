//! Disk cache for Sigma's SPP base.
//!
//! The SPP base (x3fuse-core: preprocessing, noise reduction, colour matrix, ColorDQ)
//! costs ≈ 1 s per image. It depends only on the file, the colour mode and the noise sliders
//! ([`crate::SppKey`]), which makes it ideal for caching. When reopened, the
//! image is SPP-accurate after a fraction of a second.
//!
//! * Location: `~/Library/Caches/graineo/spp/`, one file per image and key.
//! * Content: the f32 values **bit-exact** (byte planes separated, losslessly packed with Deflate,
//!   CRC32 per block), plus Sigma's detail image "L" for the sharpness slider (i16, likewise
//!   packed and checked) and the sharpness base. On reading, key, size and checksums are verified;
//!   on any mismatch the file is discarded and recomputed.
//! * Key: path, file size, modification time, colour mode, noise sliders and the version of the
//!   computing method [`COMPUTE_PATH_VERSION`] (plus the file format [`MAGIC`]). Not the program
//!   itself: an update that leaves the computation unchanged keeps the cache; one that changes it
//!   counts the version up, and the old entries no longer count and are removed ([`sweep_stale`]).
//! * Limit: an internal share ([`SHARE_PERCENT`] of the base the app hands in with [`set_cache_base`]: the automatic
//!   value of the cache limit, whatever the user chose; at least [`SHARE_MIN_BYTES`]), not a setting and never shown.
//!   When it is full the oldest entries make room (LRU via the modification time, refreshed on every hit). The cache limit of
//!   the settings (`library::cache_limit`) trims the folder as well. A write never takes so much that less than
//!   [`MIN_FREE_BYTES`] remain free on the volume.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rayon::prelude::*;

use crate::{Linear, SppKey};

/// Version of the computing method of the base. Increase on every change that alters a stored base (x3fuse-core,
/// colour mode, noise reduction, Quattro/Classic preparation): entries of another version are never used and are
/// removed. Guard: the reference checksums of the Sigma development (`crates/graineo-dev/reference/sigma.txt`) carry
/// this version and a digest of their base checksums (`spphash` lines) in a header line; changed checksums without a new
/// version fail the test `reference_values_carry_the_compute_path_version` and `scripts/check.sh`. The checks compute
/// the reference way; a change to the graphics-card way that alters stored bases must count this up by itself.
///
/// History: 1.0 and earlier keyed on the program file (empty after every update); 9 = 1.0.1 (Quattro highlights
/// changed, so the bases of 1.0 must not be reused); 10 = Quattro highlights with the saturation level per layer
/// (sd Quattro H files with a digital gain per layer were yellow in blown areas); 11 = the same treatment on the
/// colour grid of the first noise reduction stage (version 10 left the full development yellow); 12 = merged SFD
/// bracket levelled to its base exposure (the stored base of an X3I carries the factor in its calibration); 13 = Quattro
/// capture ISO 400–3200 on the high-ISO path (outlier repair, first stage on the stored values, own brightness smoothing); 14 = Quattro high-ISO
/// path with the maker's outlier repair, grid brightness share and from ISO 6400 on as well; 15 = Quattro from capture ISO
/// 400 on through the full chain of the maker's software; 16 = log-domain residual gain and colour gate, highlight pixels from the same layer only; 17 = Classic highlights (clipping level of small clipped lights, later fade), SD9 coring and white balance exposure time; 18 = dp Quattro highlight pixels: own value corrected by the layer's response and kept within the neighbours' range ; 19 = dp Quattro highlight pixels back to the means of the same layer's neighbours (the calibrated replacement only by switch); 20 = the Quattro high-ISO chain written anew ([`crate::quattro_hi`]: same steps, other rounding; the image border is developed like the rest); 21 = merged SFD bracket (X3I): first stage at the level of the base exposure, layers stored scaled, clipped highlights of the exposures neutral at the measured saturation; sd Quattro H: grid cells with a clipped top pixel neutral; 22 = Quattro binned by 4 has the full binned width (was 4 pixels narrower than the session); 23 = Quattro detail steps away from the middle below ISO 800: the local contrast follows the step (bases stored with a detail step by version 22 differ); 24 = Classic at a reduced resolution with non-square pixels (SD9/SD10 MED) at the output size of the camera data (was the stored size, squeezed); 25 = that resampling with the maker's kernel and sample positions (was a triangle filter); 26 = DP Merrill at MED/LOW with FPNSuppression other than 1: black level from the maker's fixed dark-shield rectangle; 27 = Quattro: range filter of the first noise reduction stage with a vectorised exponential, local contrast below ISO 800 and on the high-ISO path in f32 (ΔE00 against version 26 below 0.001 on average); 28 = Merrill fast way: GPU shaders without loop counters (the high-ISO prefilter path rounds differently, ΔE00 against version 27 max 0.2 on single pixels); 29 = Merrill fast way: row offset fits over row moments (same acceptance decisions, row offsets within 0.001 counts). 30 = Quattro saturation level per layer only near the level of its digital gain (a pile-up of the scene in a file without digital gain had turned its highlights neutral, SDQ_0775), on dense scenes as a narrow peak, merged SFD brackets without a scene pile-up as their clip level. 31 = Merrill: column offset matching and pattern suppression of the residual run again in the noise reduction (stripe correction of the base).  32 = Quattro: the full chain and the noise sliders from capture ISO 100 on (was 400). 33 = Merrill and Quattro on the graphics card under Direct3D: loops the driver skipped without an error had left black or too bright bases (other cards and the reference unchanged).
pub const COMPUTE_PATH_VERSION: u32 = 33;
/// At least this much must remain free on the volume.
pub const MIN_FREE_BYTES: u64 = sysdirs::CACHE_MIN_FREE;
/// The stored bases may take this share of the cache base (internal; no setting, no display).
pub const SHARE_PERCENT: u64 = 40;
/// But at least this much, so that one large Quattro base fits (decimal GB, as the settings count).
pub const SHARE_MIN_BYTES: u64 = 2_000_000_000;
/// The base the share is taken from: the automatic value of the cache limit (10 % of the volume, 5 to 50 GB), always,
/// also when the user chose "Unbegrenzt". Until the app tells, the smallest automatic value.
static CACHE_BASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(5_000_000_000);

/// The app tells the cache base (bytes): the automatic cache limit of this volume.
pub fn set_cache_base(bytes: u64) {
    CACHE_BASE.store(bytes, std::sync::atomic::Ordering::Relaxed);
}

/// What the stored bases may take at most.
pub fn share_bytes() -> u64 {
    (CACHE_BASE.load(std::sync::atomic::Ordering::Relaxed) / 100 * SHARE_PERCENT).max(SHARE_MIN_BYTES)
}

const MAGIC: &[u8; 8] = b"X3FSPPC3";
const SUFFIX: &str = "sppc";
/// f32 values per block (4 MB raw)
const CHUNK: usize = 1 << 20;

/// Cache directory (`GRAINEO_CACHE_DIR` overrides it; with `GRAINEO_DATA_DIR` it is `<DATA>/cache/spp`).
pub fn dir() -> Option<PathBuf> {
    sysdirs::cache_root::try_dir(sysdirs::cache_root::CacheArea::Bases)
}

/// Test variables that change the base without being part of the key also bypass the cache.
const UNKEYED_TEST_VARS: [&str; 1] = ["GRAINEO_NO_DISK_CACHE"];

/// Developer switches of the Sigma development (measurements: another merge of an X3I bracket, single steps of the
/// Quattro chain on or off) change the base as well and are not part of the key: a run with one of them neither reads
/// nor writes the cache, so a measurement never leaves a deviating base behind for normal runs. Switches that only
/// log, time or choose the processor (the key names it) do not count.
const UNKEYED_SWITCH_PREFIXES: [&str; 3] = ["GRAINEO_QUATTRO_", "GRAINEO_X3I_", "GRAINEO_FW_"];
const HARMLESS_SWITCHES: [&str; 3] = ["GRAINEO_QUATTRO_LOG", "GRAINEO_QUATTRO_TIMING", "GRAINEO_QUATTRO_GPU"];

fn changes_the_base(name: &str) -> bool {
    UNKEYED_TEST_VARS.contains(&name) || (UNKEYED_SWITCH_PREFIXES.iter().any(|p| name.starts_with(p)) && !HARMLESS_SWITCHES.contains(&name))
}

fn disabled() -> bool {
    std::env::vars_os().any(|(k, _)| k.to_str().is_some_and(changes_the_base))
}

fn min_free() -> u64 {
    std::env::var("GRAINEO_CACHE_MIN_FREE_GB").ok().and_then(|s| s.parse::<u64>().ok()).map_or(MIN_FREE_BYTES, |g| g << 30)
}

fn mtime_ns(m: &sysdirs::vfs::Metadata) -> u128 {
    m.modified().ok().and_then(|t| t.duration_since(sysdirs::clock::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos())
}

/// Line of the key text that names the computing method; an entry without it (older version) never counts.
fn compute_line(version: u32) -> String {
    format!("compute={version}\n")
}

/// Full key text (also stored in the file header and compared on reading).
fn key_text(path: &Path, key: &SppKey) -> Option<String> {
    key_text_for(path, key, COMPUTE_PATH_VERSION)
}

/// [`key_text`] for a given version of the computing method (tests simulate other versions).
fn key_text_for(path: &Path, key: &SppKey, version: u32) -> Option<String> {
    // the way of computing; written as before (`gpu=true` = the fast way), so existing entries stay valid
    let gpu = key.engine == crate::spp::SppEngine::Fast;
    let path = sysdirs::vfs::canonicalize(path).ok()?;
    let m = sysdirs::vfs::metadata(&path).ok()?;
    // Append CA correction only if on, so existing entries stay valid.
    let ca = if key.ca.is_off() { String::new() } else { format!("ca={:?}\n", key.ca) };
    // Fixed mark of the computing method (part of the key format), so that an entry written by an older
    // version never counts as this one, even if the program identity were the same
    let ca = ca + "methods=graineo\n";
    // Binning setting other than automatic (Quattro at high ISO, see `quattro::binning_factor`)
    let ca = if key.binning.is_auto() { ca } else { ca + &format!("binning={:?}\n", key.binning) };
    // Variant of the development other than the standard (only then, so existing entries stay valid)
    // (only for Classic photos: the base keys of Merrill and Quattro stay as they were)
    // `variant_rev=2`: bases of the variant stored before the noise sliders carried the variant (they were the standard's
    // chain with the variant's output stage only) never count; the standard's entries are untouched.
    let ca = if key.variant.is_standard() || !crate::quattro::is_classic_cached(&path) { ca } else { ca + &format!("variant={:?}\nvariant_rev=2\n", key.variant) };
    // Test switch for the alternative Merrill parts (only when set, so existing entries stay valid)
    // (only the parts that act in the base; the others act in the output stage)
    let new: Vec<&str> = x3f_core::merrill_new::active_parts().into_iter().filter(|t| ["outliers", "ca", "noise"].contains(t)).collect();
    let ca = if new.is_empty() { ca } else { ca + &format!("merrill_new={}\n", new.join(",")) };
    // neural denoising after Sigma's noise reduction (only when on, so existing entries stay valid)
    let ca = if key.ai == 0 { ca } else { ca + &format!("ai={}\n", key.ai) };
    // joint wavelet denoising instead of Sigma's noise reduction (only when on, so existing entries stay valid)
    let ca = match key.wavelet {
        None => ca,
        Some([c, l]) => ca + &format!("wavelet=v{}:{c},{l}\n", crate::foveon_wavelet::VERSION),
    };
    // full chain of the maker's software for Quattro high ISO other than the default (only when set, so existing
    // entries stay valid)
    let full = crate::quattro::full_chain_enabled();
    let ca = if full == crate::quattro::FULL_CHAIN_DEFAULT { ca } else { ca + &format!("quattro_full={}\n", u8::from(full)) };
    // switches of the high-ISO chain other than the default (highlight-pixel replacement)
    let ca = ca + &crate::quattro_hi::cache_tag();
    // Quattro detail step away from the camera's setting (only then, so existing entries stay valid)
    let ca = if key.detail == 0 { ca } else { ca + &format!("detail={}\n", key.detail) };
    // revision of the fast way (2: Quattro's first stage below the high-ISO chain on the graphics card), so its
    // entries never mix with those of the earlier fast way
    let ca = if gpu { ca + "fast=2\n" } else { ca };
    // Foveon detail bands away from Sigma's detail (only then, so existing entries stay valid)
    let ca = if key.texture == crate::settings::TEXTURE_NEUTRAL { ca } else { ca + &format!("texture={},{}\n", key.texture[0], key.texture[1]) };
    // banding noise step (Merrill; only when off the middle, so existing entries stay valid)
    let ca = if key.banding == crate::settings::BANDING_MIDDLE { ca } else { ca + &format!("banding={}\n", key.banding) };
    // own highlight rebuild of Foveon layers (only when switched on, so existing entries stay valid)
    let ca = if crate::highlight_rebuild::enabled_for(key.prepared) {
        ca + &format!("foveon_hl={},{},{}\n", crate::highlight_rebuild::tag(), key.highlight.colour_milli, key.highlight.structure_milli)
    } else {
        ca
    };
    // highlight reconstruction of the older cameras (only when on, so existing entries stay valid)
    let ca = if crate::quattro::is_classic_cached(&path) && crate::highlight_rebuild::enabled_classic() { ca + &format!("classic_hl={}\n", crate::classic_highlights::REVISION) } else { ca };
    // Merrill files whose RAW header carries the older generation's type (some SD1 Merrill files): until this
    // check they counted as older generation, and a base stored then is wrong for them. Only these files get the
    // line, so the keys of all others stay as they were; COMPUTE_PATH_VERSION stays, since counting it up would
    // throw away every stored Foveon base for a handful of files.
    let ca = if x3f::read_raw_header(&path).is_some_and(|h| h.is_merrill_with_classic_type()) { ca + "gen=merrill-type3\n" } else { ca };
    Some(format!(
        "path={}\nsize={}\nmtime={}\nmode={:?}\nnr={:?}\ngpu={}\n{}",
        path.display(),
        m.len(),
        mtime_ns(&m),
        key.mode,
        key.nr,
        gpu,
        compute_line(version),
    ) + &ca)
}

fn hash64(s: &str) -> u64 {
    // FNV-1a: stable across Rust versions
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// File name: image part + key part, so that "how many images" can be counted.
fn file_for(path: &Path, text: &str) -> Option<PathBuf> {
    let canon = sysdirs::vfs::canonicalize(path).ok()?;
    Some(dir()?.join(format!("{:016x}-{:016x}.{SUFFIX}", hash64(&canon.to_string_lossy()), hash64(text))))
}

/// Small note next to the cache: whether the highlight rebuild ([`crate::highlight_rebuild`]) found rebuildable
/// highlights in a file and whether its sliders act there (one byte, `0` none, `1` rebuilt without sliders, `2`
/// rebuilt with sliders). A base read from the cache carries no preparation, so the sliders learn the state from here
/// instead of waiting for a preparation that never runs. Keyed by path, size, modification time, computing method and
/// rebuild variant; the cache limit ignores these few bytes (only `.sppc` counts).
fn highlight_note_file(path: &Path) -> Option<PathBuf> {
    let canon = sysdirs::vfs::canonicalize(path).ok()?;
    let m = sysdirs::vfs::metadata(&canon).ok()?;
    let text = format!("{}\n{}\n{}\n{}\n{}", canon.display(), m.len(), mtime_ns(&m), compute_line(COMPUTE_PATH_VERSION), crate::highlight_rebuild::tag());
    Some(dir()?.join("highlights").join(format!("{:016x}.hl", hash64(&text))))
}

/// Remember the highlight-rebuild state of `path` ([`highlight_note_file`]); nothing when the cache is bypassed.
pub fn store_highlight_note(path: &Path, state: u8) {
    if disabled() {
        return;
    }
    if let Some(f) = highlight_note_file(path) {
        if f.parent().is_some_and(|d| sysdirs::cache_root::create_dir_all(d).is_ok()) {
            let _ = sysdirs::vfs::write(&f, [b'0' + state.min(2)]);
        }
    }
}

/// The remembered highlight-rebuild state of `path` ([`highlight_note_file`]), if any.
pub fn highlight_note(path: &Path) -> Option<u8> {
    let f = highlight_note_file(path)?;
    let b = sysdirs::vfs::read(f).ok()?;
    b.first().and_then(|c| c.checked_sub(b'0')).filter(|v| *v <= 2)
}

/// File of a small note of the kind `kind` about a photo beside the cache, beside the highlight notes: valid for this file
/// (path, size, modification time), this way of computing, this highlight rebuild and this revision of the note.
fn note_file(path: &Path, kind: &str, revision: u32) -> Option<PathBuf> {
    let canon = sysdirs::vfs::canonicalize(path).ok()?;
    let m = sysdirs::vfs::metadata(&canon).ok()?;
    let text = format!("{}\n{}\n{}\n{}\n{}\n{kind}\n{revision}", canon.display(), m.len(), mtime_ns(&m), compute_line(COMPUTE_PATH_VERSION), crate::highlight_rebuild::tag());
    Some(dir()?.join("highlights").join(format!("{:016x}.{kind}", hash64(&text))))
}

/// Stores a note about the photo at `path` ([`note_file`]); nothing when the cache is bypassed.
pub(crate) fn store_note(path: &Path, kind: &str, revision: u32, bytes: &[u8]) {
    if disabled() {
        return;
    }
    if let Some(f) = note_file(path, kind, revision) {
        if f.parent().is_some_and(|d| sysdirs::cache_root::create_dir_all(d).is_ok()) {
            let _ = sysdirs::vfs::write(&f, bytes);
        }
    }
}

/// The stored note about the photo at `path` ([`store_note`]).
pub(crate) fn note(path: &Path, kind: &str, revision: u32) -> Option<Vec<u8>> {
    if disabled() {
        return None;
    }
    sysdirs::vfs::read(note_file(path, kind, revision)?).ok()
}

/// Test hook (only with `GRAINEO_DATA_DIR`): `GRAINEO_TEST_BASE_FAILS=<s>` – no exact base can be made from `s` seconds
/// after the first one was asked for (`0`: none at all). For what the views show then.
fn failing_for_a_test() -> bool {
    static FIRST: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();
    let first = *FIRST.get_or_init(sysdirs::clock::Instant::now);
    std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var("GRAINEO_TEST_BASE_FAILS").ok().and_then(|v| v.parse().ok()).is_some_and(|s: f32| first.elapsed().as_secs_f32() >= s)
}

/// SPP base from the cache or newly computed (and then stored).
/// Bit-exactly the same result as [`crate::spp::working_key`] with the same arguments.
pub fn working_key(path: &Path, key: &SppKey, cancel: &AtomicBool) -> Result<Linear, String> {
    if failing_for_a_test() {
        return Err("test: no exact base".into());
    }
    // the extended noise reduction: sliders without effect at this ISO are not part of the key (no entries with the
    // same content under several keys, see `foveon_wavelet::effective_key`)
    if key.wavelet.is_some() {
        let eff = crate::foveon_wavelet::effective_key(path, key);
        if eff != *key {
            return working_key(path, &eff, cancel);
        }
    }
    // lens profile (distortion, vignetting): a step on the stored base without it, not stored itself
    if let Some(g) = &key.lens {
        let plain = SppKey { lens: None, ..key.clone() };
        return working_key(path, &plain, cancel).map(|lin| crate::lens::correct_base(path, g, lin));
    }
    LAST_HIT.with(|h| h.set(false));
    // Grey bases (black and white the Sigma way) are cheap to compute and are not stored
    // a mix of the neural denoising (0 < ai < 100) is cheap from its two stored bases and is not stored itself
    let mix = key.ai > 0 && key.ai < 100;
    // Merrill with the highlight sliders away from the middle: a cheap step on the stored base, not stored itself
    let hl_step = !key.prepared && key.highlight.on && !key.highlight.is_default();
    let entry = if disabled() || key.mono || mix || hl_step { None } else { key_text(path, key).and_then(|t| Some((file_for(path, &t)?, t))) };
    if let Some((file, text)) = &entry {
        if let Some(lin) = load(file, text) {
            log(|| format!("Plattencache: Treffer {}", file.display()));
            LAST_HIT.with(|h| h.set(true));
            return Ok(lin);
        }
    }
    let errors = pools::gpu_errors();
    let lin = if key.wavelet.is_some() && key.ai == 0 {
        crate::foveon_wavelet::working(path, key, cancel, &|k| working_key(path, k, cancel))?
    } else if key.ai > 0 {
        crate::ai_denoise::working(path, key, cancel, &|k| working_key(path, k, cancel))?
    } else {
        crate::spp::working_key(path, key, cancel)?
    };
    // never stored nor handed out without pixels (also not from the neural denoising)
    lin.check_filled()?;
    // Stored only when no GPU error was counted meanwhile (also GPU work the driver discarded silently, see
    // `pools::gpu_errors`): the GPU paths then compute on the processor, but a base is kept on disk for good and
    // must never carry a stale GPU buffer, so a doubtful one is not stored (computed again next time).
    // a base with the neural denoising is kept by whoever computed it ([`crate::ai_denoise::Denoiser`])
    let entry = match entry {
        _ if key.ai > 0 => None,
        Some((file, _)) if pools::gpu_errors() != errors => {
            log(|| format!("disk cache: not stored, GPU error during the computation ({})", file.display()));
            None
        }
        entry => entry,
    };
    if let Some((file, text)) = entry {
        let detail_bytes = lin.detail.as_ref().map_or(0, |d| d.l.len() * 2);
        // also when cancelled after all: the computation finished (a cancel in time ends it with an error), the base is
        // valid under its key – after a quick change of settings and back it is then read instead of computed again
        // a bracket whose merge fell back to another method is not stored: the key would name it as the regular base
        if fits((lin.data.len() * 4 + detail_bytes) as u64) && !crate::sfd::fell_back(path) {
            // Store in the background: the preview should not wait for the disk. Only a photo the user stays with
            // ([`set_current`], [`DWELL`]): a base is ≈ 100 MB on disk, and storing every photo paged past or
            // computed ahead wrote gigabytes (seen: 8.7 GB in 16 minutes).
            let copy = lin.clone();
            let canon = sysdirs::vfs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let generation = PENDING.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            SAVING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            sysdirs::thread::Builder::new()
                .name("spp-cache".into())
                .spawn(move || {
                    let _done = SaveDone;
                    if !worth_storing(&canon, generation) {
                        log(|| format!("disk cache: not stored, photo not looked at ({})", canon.display()));
                        return;
                    }
                    let t = sysdirs::clock::Instant::now();
                    match store(&file, &text, &copy) {
                        Ok(n) => log(|| format!("disk cache: stored {:.0} MB in {:.0?}", n as f64 / 1e6, t.elapsed())),
                        Err(e) => log(|| format!("disk cache: not stored ({e})")),
                    }
                })
                .ok();
        }
    }
    Ok(lin)
}

thread_local! {
    /// Did the last [`working_key`] on this thread read its base from the cache?
    static LAST_HIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Did the last [`working_key`] on this thread come from the cache? For the app's self-measurement: a hit is no
/// computing time. Ask on the same thread right after the call.
pub fn last_was_hit() -> bool {
    LAST_HIT.with(|h| h.get())
}

/// Stores running in the background right now ([`wait_for_memory`]).
static SAVING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts a background store as finished on every way out of its thread.
struct SaveDone;

impl Drop for SaveDone {
    fn drop(&mut self) {
        SAVING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Measuring tools: wait (at most `max`) until the background stores of computed bases are done, so that a
/// second run finds them.
pub fn wait_for_memory(max: std::time::Duration) {
    let start = sysdirs::clock::Instant::now();
    while SAVING.load(std::sync::atomic::Ordering::SeqCst) > 0 && start.elapsed() < max {
        sysdirs::thread::sleep(std::time::Duration::from_millis(50));
    }
}

// ---------------------------------------------------------------------------------------
// Denoised images of the other formats (`rawdev::ai_denoise::store`): the same folder, file format and share.

/// Version of the computing method of the denoised images kept for other formats (raw stage, network, blending).
/// Increase on every change that alters one of them; entries of another version are removed ([`sweep_stale`]).
pub const DENOISED_VERSION: u32 = 1;

fn denoised_line() -> String {
    format!("compute=denoised{DENOISED_VERSION}\n")
}

/// Key text of a denoised image of `path` as it is on disk now; `stage` names what it was computed from (whole lines).
/// `None`: the file is not there.
pub fn denoised_key(path: &Path, stage: &str) -> Option<String> {
    let path = sysdirs::vfs::canonicalize(path).ok()?;
    let m = sysdirs::vfs::metadata(&path).ok()?;
    Some(format!("path={}\nsize={}\nmtime={}\n{}{stage}", path.display(), m.len(), mtime_ns(&m), denoised_line()))
}

/// Key text of the base of `key` ([`working_key`]).
pub fn base_key(path: &Path, key: &SppKey) -> Option<String> {
    key_text(path, key)
}

/// An image read back by [`kept_image`].
pub struct KeptImage {
    pub width: usize,
    pub height: usize,
    /// interleaved RGB
    pub data: Vec<f32>,
    /// what [`keep_image`] was given
    pub note: String,
}

/// Does the user look at this photo now ([`set_current`])?
pub fn is_current(path: &Path) -> bool {
    let canon = sysdirs::vfs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    CURRENT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(p, _)| *p == canon)
}

/// Is nothing read or written (measuring switches)?
pub fn bypassed() -> bool {
    disabled()
}

/// Keep an image under the key text `text`, with a `note` that is not part of the key. Bit-exact; replaces the entry.
/// `detail`: the detail image of a base ([`Linear::detail`]).
pub fn keep_image(path: &Path, text: &str, note: &str, width: usize, height: usize, data: &[f32], detail: Option<&crate::sharpness::SharpDetail>) -> std::io::Result<u64> {
    if disabled() {
        return Err(std::io::Error::other("cache bypassed"));
    }
    let file = file_for(path, text).ok_or_else(|| std::io::Error::other("no cache folder"))?;
    store_bytes(&file, (data.len() * 4) as u64, || serialize_image(&format!("{text}{note}"), width, height, data, detail))
}

/// The image kept under `text`; a damaged one is removed.
pub fn kept_image(path: &Path, text: &str) -> Option<KeptImage> {
    if disabled() {
        return None;
    }
    let (lin, note) = load_with(&file_for(path, text)?, |b| parse_noted(b, text))?;
    Some(KeptImage { width: lin.width, height: lin.height, data: lin.data, note })
}

/// Is an image kept under `text` (without reading it)?
pub fn has_image(path: &Path, text: &str) -> bool {
    !disabled() && file_for(path, text).is_some_and(|f| sysdirs::vfs::metadata(f).is_ok())
}

/// Remove the image kept under `text`.
pub fn forget_image(path: &Path, text: &str) {
    if let Some(f) = file_for(path, text) {
        let _ = sysdirs::vfs::remove_file(f);
    }
}

/// How long the user must stay with a photo before its computed base goes into the cache.
pub const DWELL: std::time::Duration = std::time::Duration::from_secs(3);
/// A base computed ahead is given up if its photo does not become the current one within this time.
const AHEAD_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// The photo the user looks at now (canonical path, since when); `None` until the app reports one – then every
/// computed base is stored as before (measuring tools, tests).
static CURRENT: std::sync::Mutex<Option<(PathBuf, sysdirs::clock::Instant)>> = std::sync::Mutex::new(None);
/// Counter of bases waiting to be stored (the newest one may wait without being current: it was just computed).
static PENDING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The app reports the photo the user looks at (opened in Develop, single view). Bases are stored only for a photo
/// that stays current for [`DWELL`].
pub fn set_current(path: &Path) {
    set_current_in(&CURRENT, path);
}

type Current = std::sync::Mutex<Option<(PathBuf, sysdirs::clock::Instant)>>;

fn set_current_in(current: &Current, path: &Path) {
    let canon = sysdirs::vfs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut g = current.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_none_or(|(p, _)| *p != canon) {
        *g = Some((canon, sysdirs::clock::Instant::now()));
    }
}

/// Wait until it is clear whether the base of `canon` is worth storing: yes when the photo has been current for
/// [`DWELL`] (also a photo computed ahead that the user then goes to); no when the user went on, or when a newer
/// base waits and this photo is not the current one, or after [`AHEAD_LIMIT`].
fn worth_storing(canon: &Path, generation: u64) -> bool {
    worth_storing_in(&CURRENT, &PENDING, canon, generation)
}

/// [`worth_storing`] with explicit state (tests use their own, since other tests compute bases in parallel and
/// count up [`PENDING`]).
fn worth_storing_in(current: &Current, pending: &std::sync::atomic::AtomicU64, canon: &Path, generation: u64) -> bool {
    let start = sysdirs::clock::Instant::now();
    loop {
        let current = current.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some((p, since)) = current else { return true };
        if p == canon {
            if since.elapsed() >= DWELL {
                return true;
            }
        } else if pending.load(std::sync::atomic::Ordering::SeqCst) != generation || start.elapsed() >= AHEAD_LIMIT {
            return false;
        }
        sysdirs::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn log(f: impl FnOnce() -> String) {
    if std::env::var_os("GRAINEO_LOG").is_some() {
        eprintln!("{}", f());
    }
}

// ---------------------------------------------------------------------------------------
// File format
//
//   MAGIC (8) | header length u32 | header (key text, UTF-8) | width u64 | height u64 |
//   block count u32 | per block: raw length u32 (values), packed length u32, CRC32 of the raw bytes u32
//   | block data … | detail image: present u8; if 1: base f32, scale f32, block count u32,
//   block table as above (values i16), block data (two byte planes, Deflate)
//
// Per block the four bytes of each f32 are split into planes. The two lower
// mantissa bytes are practically noise and stay unpacked (fast); the two upper ones
// (sign, exponent, high mantissa) are differenced against the pixel to the left (same channel,
// distance 3) and packed with Deflate (level 1). Lossless.

fn encode_block(c: &[f32]) -> Vec<u8> {
    let n = c.len();
    let sh = shuffle(c);
    let mut hi = sh[2 * n..].to_vec();
    for plane in hi.chunks_mut(n) {
        for i in (3..n).rev() {
            plane[i] = plane[i].wrapping_sub(plane[i - 3]);
        }
    }
    let mut out = sh[..2 * n].to_vec();
    let mut enc = flate2::write::DeflateEncoder::new(out.split_off(2 * n), flate2::Compression::fast());
    enc.write_all(&hi).unwrap();
    out.extend_from_slice(&enc.finish().unwrap());
    out
}

fn decode_block(src: &[u8], out: &mut [f32]) -> bool {
    let n = out.len();
    let Some(lo) = src.get(..2 * n) else { return false };
    let mut all = Vec::with_capacity(4 * n);
    all.extend_from_slice(lo);
    if flate2::read::DeflateDecoder::new(&src[2 * n..]).read_to_end(&mut all).is_err() || all.len() != 4 * n {
        return false;
    }
    for plane in all[2 * n..].chunks_mut(n) {
        for i in 3..n {
            plane[i] = plane[i].wrapping_add(plane[i - 3]);
        }
    }
    unshuffle(&all, out);
    true
}

fn shuffle(vals: &[f32]) -> Vec<u8> {
    let n = vals.len();
    let mut out = vec![0u8; n * 4];
    for (i, v) in vals.iter().enumerate() {
        let b = v.to_bits().to_le_bytes();
        out[i] = b[0];
        out[n + i] = b[1];
        out[2 * n + i] = b[2];
        out[3 * n + i] = b[3];
    }
    out
}

fn unshuffle(bytes: &[u8], out: &mut [f32]) {
    let n = out.len();
    for (i, o) in out.iter_mut().enumerate() {
        *o = f32::from_bits(u32::from_le_bytes([bytes[i], bytes[n + i], bytes[2 * n + i], bytes[3 * n + i]]));
    }
}

fn crc_of(vals: &[f32]) -> u32 {
    let mut h = crc32fast::Hasher::new();
    for v in vals {
        h.update(&v.to_bits().to_le_bytes());
    }
    h.finalize()
}

fn encode_l(c: &[i16]) -> Vec<u8> {
    let n = c.len();
    let mut planes = vec![0u8; 2 * n];
    for (i, v) in c.iter().enumerate() {
        let b = v.to_le_bytes();
        planes[i] = b[0];
        planes[n + i] = b[1];
    }
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(&planes).unwrap();
    enc.finish().unwrap()
}

fn decode_l(src: &[u8], out: &mut [i16]) -> bool {
    let n = out.len();
    let mut planes = Vec::with_capacity(2 * n);
    if flate2::read::DeflateDecoder::new(src).read_to_end(&mut planes).is_err() || planes.len() != 2 * n {
        return false;
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = i16::from_le_bytes([planes[i], planes[n + i]]);
    }
    true
}

fn crc_l(vals: &[i16]) -> u32 {
    let mut h = crc32fast::Hasher::new();
    for v in vals {
        h.update(&v.to_le_bytes());
    }
    h.finalize()
}

/// Complete file content (format above) for `lin` under the key text `text`.
fn serialize(text: &str, lin: &Linear) -> Vec<u8> {
    serialize_image(text, lin.width, lin.height, &lin.data, lin.detail.as_deref())
}

fn serialize_image(text: &str, width: usize, height: usize, data: &[f32], detail: Option<&crate::sharpness::SharpDetail>) -> Vec<u8> {
    let blocks: Vec<(u32, u32, Vec<u8>)> = data
        .par_chunks(CHUNK)
        .map(|c| {
            (c.len() as u32, crc_of(c), encode_block(c))
        })
        .collect();
    let mut buf = Vec::with_capacity(blocks.iter().map(|b| b.2.len()).sum::<usize>() + 4096);
    buf.extend_from_slice(MAGIC);
    buf.extend_from_slice(&(text.len() as u32).to_le_bytes());
    buf.extend_from_slice(text.as_bytes());
    buf.extend_from_slice(&(width as u64).to_le_bytes());
    buf.extend_from_slice(&(height as u64).to_le_bytes());
    buf.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    for (n, crc, data) in &blocks {
        buf.extend_from_slice(&n.to_le_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&crc.to_le_bytes());
    }
    // (each block is given back once it is copied: together with the buffer they were twice the file in memory)
    for (_, _, data) in blocks {
        buf.extend_from_slice(&data);
    }
    match detail {
        None => buf.push(0),
        Some(d) => {
            let lb: Vec<(u32, u32, Vec<u8>)> = d.l.par_chunks(CHUNK).map(|c| (c.len() as u32, crc_l(c), encode_l(c))).collect();
            buf.push(1);
            buf.extend_from_slice(&d.base.to_bits().to_le_bytes());
            buf.extend_from_slice(&d.scale.to_bits().to_le_bytes());
            buf.extend_from_slice(&(lb.len() as u32).to_le_bytes());
            for (n, crc, data) in &lb {
                buf.extend_from_slice(&n.to_le_bytes());
                buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
                buf.extend_from_slice(&crc.to_le_bytes());
            }
            for (_, _, data) in &lb {
                buf.extend_from_slice(data);
            }
        }
    }
    buf
}

fn store(file: &Path, text: &str, lin: &Linear) -> std::io::Result<u64> {
    let need_est = (lin.data.len() * 4 + lin.detail.as_ref().map_or(0, |d| d.l.len() * 2)) as u64;
    store_bytes(file, need_est, || serialize(text, lin))
}

/// Write one entry; `bytes` is made only when there is room for `need_est`.
fn store_bytes(file: &Path, need_est: u64, bytes: impl FnOnce() -> Vec<u8>) -> std::io::Result<u64> {
    let dir = file.parent().ok_or_else(|| std::io::Error::other("no directory"))?;
    // refused while the chosen place of the cache is missing: nothing is made below a mount point that is not there
    sysdirs::cache_root::create_dir_all(dir)?;
    // Make room first (incl. reserve for the new file), otherwise do not store at all.
    if !make_room(dir, need_est) {
        return Err(std::io::Error::other("not enough space"));
    }
    let buf = bytes();
    // Atomic: write under a temporary name first, then rename. The name is unique per write: two threads may
    // store the same base at once
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = file.with_extension(format!("tmp{}-{n}", sysdirs::process::id()));
    {
        let mut f = sysdirs::vfs::File::create(&tmp)?;
        f.write_all(&buf)?;
    }
    sysdirs::vfs::rename(&tmp, file)?;
    make_room(dir, 0);
    Ok(buf.len() as u64)
}

/// Size in bytes of the cache file for `lin` (without the key text in the header; writes nothing).
pub fn encoded_size(lin: &Linear) -> u64 {
    serialize("", lin).len() as u64
}

fn load(file: &Path, text: &str) -> Option<Linear> {
    // a base without pixels (an earlier version stored one when the photo was left during the Quattro chain) counts as
    // damaged
    load_with(file, |buf| parse(buf, text).filter(|l| l.check_filled().is_ok()))
}

fn load_with<T>(file: &Path, parse: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    let t = sysdirs::clock::Instant::now();
    let mut f = sysdirs::vfs::File::open(file).ok()?;
    let len = f.metadata().ok()?.len() as usize;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf).ok()?;
    let t_read = t.elapsed();
    let entry = parse(&buf);
    log(|| format!("disk cache: read {t_read:.0?}, unpacked+verified {:.0?}", t.elapsed() - t_read));
    if entry.is_none() {
        // Damaged or outdated: discard
        let _ = sysdirs::vfs::remove_file(file);
        return None;
    }
    // LRU: record access
    let _ = f.set_modified(sysdirs::clock::now());
    entry
}

fn parse(buf: &[u8], text: &str) -> Option<Linear> {
    parse_noted(buf, text).filter(|(_, note)| note.is_empty()).map(|(lin, _)| lin)
}

/// An entry and what its header says after the key text `text` ([`keep_image`]).
fn parse_noted(buf: &[u8], text: &str) -> Option<(Linear, String)> {
    let mut p = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = buf.get(p..p + n)?;
        p += n;
        Some(s)
    };
    if take(8)? != MAGIC {
        return None;
    }
    let hl = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    let note = String::from_utf8(take(hl)?.strip_prefix(text.as_bytes())?.to_vec()).ok()?;
    let width = u64::from_le_bytes(take(8)?.try_into().ok()?) as usize;
    let height = u64::from_le_bytes(take(8)?.try_into().ok()?) as usize;
    let nb = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    let mut table = Vec::with_capacity(nb);
    for _ in 0..nb {
        let e = take(12)?;
        let n = u32::from_le_bytes(e[0..4].try_into().ok()?) as usize;
        let len = u32::from_le_bytes(e[4..8].try_into().ok()?) as usize;
        let crc = u32::from_le_bytes(e[8..12].try_into().ok()?);
        table.push((n, len, crc));
    }
    let total: usize = table.iter().map(|t| t.0).sum();
    if total != width.checked_mul(height)?.checked_mul(3)? || table.iter().any(|t| t.0 > CHUNK) {
        return None;
    }
    // Output and input sections per block
    let mut data = vec![0f32; total];
    let mut jobs = Vec::with_capacity(nb);
    let mut rest: &mut [f32] = &mut data;
    let mut off = p;
    for &(n, len, crc) in &table {
        let (head, tail) = std::mem::take(&mut rest).split_at_mut(n);
        rest = tail;
        jobs.push((head, buf.get(off..off + len)?, crc));
        off += len;
    }
    let ok = jobs.into_par_iter().all(|(out, src, crc)| {
        decode_block(src, out) && crc_of(out) == crc
    });
    if !ok {
        return None;
    }
    let detail = parse_detail(buf.get(off..)?, width * height)?;
    Some((Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width, height, data, detail }, note))
}

/// Detail image section; outer `None` = damaged, inner = not present.
fn parse_detail(buf: &[u8], pixels: usize) -> Option<Option<std::sync::Arc<crate::sharpness::SharpDetail>>> {
    let mut p = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = buf.get(p..p + n)?;
        p += n;
        Some(s)
    };
    match take(1)?[0] {
        0 => return Some(None),
        1 => {}
        _ => return None,
    }
    let word = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
    let base = f32::from_bits(word(take(4)?));
    let scale = f32::from_bits(word(take(4)?));
    let nb = word(take(4)?) as usize;
    let mut table = Vec::with_capacity(nb);
    for _ in 0..nb {
        let e = take(12)?;
        table.push((word(&e[0..4]) as usize, word(&e[4..8]) as usize, word(&e[8..12])));
    }
    if table.iter().map(|t| t.0).sum::<usize>() != pixels || table.iter().any(|t| t.0 > CHUNK) {
        return None;
    }
    let mut l = vec![0i16; pixels];
    let mut jobs = Vec::with_capacity(nb);
    let mut rest: &mut [i16] = &mut l;
    let mut off = p;
    for &(n, len, crc) in &table {
        let (head, tail) = std::mem::take(&mut rest).split_at_mut(n);
        rest = tail;
        jobs.push((head, buf.get(off..off + len)?, crc));
        off += len;
    }
    let ok = jobs.into_par_iter().all(|(out, src, crc)| decode_l(src, out) && crc_l(out) == crc);
    ok.then(|| Some(std::sync::Arc::new(crate::sharpness::SharpDetail { l, base, scale })))
}

// ---------------------------------------------------------------------------------------
// Size, cleanup, statistics

fn entries(dir: &Path) -> Vec<(PathBuf, u64, sysdirs::clock::SystemTime)> {
    let Ok(rd) = sysdirs::vfs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(|e| {
        let e = e.ok()?;
        let p = e.path();
        if p.extension()? != SUFFIX {
            // dispose of leftover temporary files (older than 10 min)
            if p.extension().is_some_and(|x| x.to_string_lossy().starts_with("tmp")) {
                let old = e.metadata().ok()?.modified().ok()?.elapsed().ok()? > std::time::Duration::from_secs(600);
                if old {
                    let _ = sysdirs::vfs::remove_file(&p);
                }
            }
            return None;
        }
        let m = e.metadata().ok()?;
        Some((p, m.len(), m.modified().ok()?))
    })
    .collect()
}

/// Free space on the volume of `dir` (available to the user).
#[cfg(windows)]
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut avail_bytes: u64 = 0;
    // SAFETY: null-terminated UTF-16 path, output into a valid variable
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut avail_bytes, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(avail_bytes)
}

/// Free space on the volume of `dir` (available to the user).
#[cfg(unix)]
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid, null-terminated path and sufficiently large buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bavail as u64 * s.f_bsize as u64)
}

/// Free space unknown (WebAssembly): no disk cache.
#[cfg(not(any(unix, windows)))]
fn free_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// Allowed total size: the share ([`share_bytes`]), and after writing [`MIN_FREE_BYTES`] must still be free on the
/// volume. `used` = current size of the cache.
fn budget(dir: &Path, used: u64) -> u64 {
    budget_with(dir, used, share_bytes())
}

fn budget_with(dir: &Path, used: u64, share: u64) -> u64 {
    let free = free_bytes(dir).unwrap_or(0);
    share.min((free + used).saturating_sub(min_free()))
}

/// Delete the oldest entries until `extra` additional bytes fit into the budget.
/// `false` if even an empty cache is not enough.
fn make_room(dir: &Path, extra: u64) -> bool {
    make_room_with(dir, extra, share_bytes())
}

fn make_room_with(dir: &Path, extra: u64, share: u64) -> bool {
    let mut list = entries(dir);
    list.sort_by_key(|e| e.2);
    let mut used: u64 = list.iter().map(|e| e.1).sum();
    let budget = budget_with(dir, used, share);
    if extra > budget {
        return false;
    }
    for (p, len, _) in list {
        if used + extra <= budget {
            break;
        }
        if sysdirs::vfs::remove_file(&p).is_ok() {
            used -= len;
        }
    }
    true
}

/// Does an entry of this size fit into the budget at all (possibly after cleanup)?
fn fits(extra: u64) -> bool {
    let Some(d) = dir() else { return false };
    let used: u64 = entries(&d).iter().map(|e| e.1).sum();
    // Directory may not exist yet: measure free space at the nearest existing parent folder
    let probe = d.ancestors().find(|p| p.exists()).unwrap_or(&d).to_path_buf();
    budget(&probe, used) >= extra
}

/// Is the cache currently paused because the volume is too full?
pub fn paused() -> bool {
    !fits(200_000_000)
}

/// Cache usage: (bytes, number of images).
pub fn stats() -> (u64, usize) {
    let Some(d) = dir() else { return (0, 0) };
    let list = entries(&d);
    let images: std::collections::HashSet<String> = list
        .iter()
        .filter_map(|e| e.0.file_name()?.to_string_lossy().split('-').next().map(str::to_owned))
        .collect();
    (list.iter().map(|e| e.1).sum(), images.len())
}

/// Remove the entries of another computing method or file format (left by an earlier version after an update) and
/// leftover temporary files. Reads only the header of each file. Returns the number of removed entries.
pub fn sweep_stale() -> usize {
    dir().map_or(0, |d| sweep_stale_in(&d, COMPUTE_PATH_VERSION))
}

fn sweep_stale_in(dir: &Path, version: u32) -> usize {
    let mut removed = 0;
    for (p, _, _) in entries(dir) {
        if !written_by(&p, version) && sysdirs::vfs::remove_file(&p).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Was this cache file written in the current format by the computing method `version`? Reads only the header.
fn written_by(file: &Path, version: u32) -> bool {
    let Ok(mut f) = sysdirs::vfs::File::open(file) else { return false };
    let mut head = [0u8; 12];
    if f.read_exact(&mut head).is_err() || &head[..8] != MAGIC {
        return false;
    }
    let len = u32::from_le_bytes(head[8..12].try_into().unwrap()) as usize;
    if len > 1 << 16 {
        return false;
    }
    let mut text = vec![0u8; len];
    let current = [compute_line(version), denoised_line()];
    f.read_exact(&mut text).is_ok() && current.iter().any(|l| String::from_utf8_lossy(&text).contains(&format!("\n{l}")))
}

/// Clear the cache.
pub fn clear() {
    if let Some(d) = dir() {
        for (p, _, _) in entries(&d) {
            let _ = sysdirs::vfs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_photos_the_user_stays_with_are_stored() {
        // own state: other tests in this crate compute bases in parallel and count up the global PENDING
        static CUR: Current = std::sync::Mutex::new(None);
        static PEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        use std::sync::atomic::Ordering::SeqCst;
        let (a, b, c) = (PathBuf::from("/x/A.X3F"), PathBuf::from("/x/B.X3F"), PathBuf::from("/x/C.X3F"));
        // the current photo, looked at for the dwell time: stored
        set_current_in(&CUR, &a);
        let g = PEN.fetch_add(1, SeqCst) + 1;
        let t = sysdirs::clock::Instant::now();
        assert!(worth_storing_in(&CUR, &PEN, &a, g));
        assert!(t.elapsed() >= DWELL - std::time::Duration::from_millis(250));
        // computed ahead (B) while the user stays with A, then a newer one (C) waits: B is given up at once
        let gb = PEN.fetch_add(1, SeqCst) + 1;
        let _gc = PEN.fetch_add(1, SeqCst) + 1;
        assert!(!worth_storing_in(&CUR, &PEN, &b, gb));
        // computed ahead and then gone to: stored once the user stays there
        let gc = PEN.load(SeqCst);
        let c2 = c.clone();
        let h = sysdirs::thread::spawn(move || worth_storing_in(&CUR, &PEN, &c2, gc));
        sysdirs::thread::sleep(std::time::Duration::from_millis(500));
        set_current_in(&CUR, &c);
        assert!(h.join().unwrap());
    }

    /// The variant of the development is part of the cache key; the standard leaves the key as it was.
    #[test]
    fn the_variant_changes_the_key_but_the_standard_does_not() {
        let dir = sysdirs::temp_dir().join(format!("x3f-cache-vt-test-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let photo = dir.join("PHOTO.X3F");
        sysdirs::vfs::write(&photo, b"not a real photo, only its path, size and time count").unwrap();
        let photo = sysdirs::vfs::canonicalize(&photo).unwrap();
        // a Quattro photo: the variant never reaches the key text
        crate::quattro::remember_class(&photo, crate::calib::Model::DpQuattro);
        let quattro = SppKey { prepared: true, variant: crate::RenderVariant::Foveon2003, ..SppKey::default() };
        assert_eq!(key_text(&photo, &quattro).unwrap(), key_text(&photo, &SppKey { prepared: true, ..SppKey::default() }).unwrap());
        crate::quattro::remember_class(&photo, crate::calib::Model::Classic);
        let standard = SppKey { prepared: true, ..SppKey::default() };
        let y2003 = SppKey { variant: crate::RenderVariant::Foveon2003, ..standard.clone() };
        let (a, b) = (key_text(&photo, &standard).unwrap(), key_text(&photo, &y2003).unwrap());
        assert!(!a.contains("variant"), "{a}");
        assert!(b.contains("variant=Foveon2003"), "{b}");
        assert_ne!(file_for(&photo, &a), file_for(&photo, &b));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// Synthetic X3F with only a RAW image header (no PROP: the generation comes from the size).
    fn header_only_x3f(image_type: u32, format: u32, columns: u32, rows: u32) -> Vec<u8> {
        let mut d = b"FOVb".to_vec();
        d.extend_from_slice(&0x0003_0000u32.to_le_bytes());
        d.resize(64, 0);
        for v in [u32::from_le_bytes(*b"SECi"), 0x0002_0000, image_type, format, columns, rows, 0] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        let at = d.len() as u32;
        d.extend_from_slice(b"SECd");
        for v in [0x0002_0000u32, 1, 64, 28, u32::from_le_bytes(*b"IMA2"), at] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d
    }

    /// Only a Merrill file with the older generation's RAW type gets the extra key line; every other kind of file
    /// keeps its key.
    #[test]
    fn only_merrill_files_with_type_3_change_the_key() {
        let dir = sysdirs::temp_dir().join(format!("x3f-cache-gen-test-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for (name, t, f, c, r, marked) in [
            ("SD1_TYPE3.X3F", 3, 30, 4928, 3264, true),
            ("MERRILL.X3F", 1, 30, 4928, 3264, false),
            ("CLASSIC.X3F", 3, 30, 2688, 1792, false),
            ("SD9.X3F", 3, 6, 2304, 1531, false),
            ("QUATTRO.X3F", 1, 35, 5888, 3672, false),
        ] {
            let photo = dir.join(name);
            sysdirs::vfs::write(&photo, header_only_x3f(t, f, c, r)).unwrap();
            let key = key_text(&photo, &SppKey::default()).unwrap();
            assert_eq!(key.contains("gen=merrill-type3\n"), marked, "{name}: {key}");
            assert!(marked || !key.contains("gen="), "{name}: {key}");
        }
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// Small base with detail image for the cache tests.
    fn small_base() -> Linear {
        let (w, h) = (64usize, 8usize);
        let data: Vec<f32> = (0..w * h * 3).map(|i| (i % 977) as f32 * 0.5).collect();
        let detail = crate::sharpness::SharpDetail { l: (0..w * h).map(|i| (i % 300) as i16).collect(), base: 0.5, scale: 1.0 };
        Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data, detail: Some(std::sync::Arc::new(detail)) }
    }

    #[test]
    fn cache_survives_a_new_program_but_not_a_new_compute_path() {
        std::env::set_var("GRAINEO_CACHE_MIN_FREE_GB", "0");
        let dir = sysdirs::temp_dir().join(format!("x3f-cache-version-test-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let photo = dir.join("PHOTO.X3F");
        sysdirs::vfs::write(&photo, b"not a real photo, only its path, size and time count").unwrap();
        let key = SppKey::default();
        let text = key_text(&photo, &key).unwrap();
        assert!(text.contains(&compute_line(COMPUTE_PATH_VERSION)), "{text}");
        // nothing of the program itself in the key
        assert!(!text.contains("exe=") && !text.contains("app="), "{text}");
        let file = dir.join(file_for(&photo, &text).unwrap().file_name().unwrap());
        let lin = small_base();
        store(&file, &text, &lin).unwrap();

        // another program (update without a change of the computing method): its file lies elsewhere and has another
        // time – the key stays the same and the entry is used
        let exe = std::env::current_exe().unwrap();
        let other = dir.join("graineo-update");
        sysdirs::vfs::copy(&exe, &other).unwrap();
        sysdirs::vfs::File::options().write(true).open(&other).unwrap().set_modified(sysdirs::clock::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
        let output = sysdirs::process::Command::new(&other).args(["--exact", "diskcache::tests::print_key_text", "--nocapture"]).env("GRAINEO_KEY_TEXT_OF", &photo).output().unwrap();
        let printed = String::from_utf8_lossy(&output.stdout);
        let other_text = printed.split("KEY<").nth(1).and_then(|r| r.split(">KEY").next()).expect("key text printed by the other program");
        assert_eq!(other_text, text, "another program file must give the same key");
        let back = load(&file, other_text).expect("entry reused by the other program");
        assert!(back.data.iter().zip(&lin.data).all(|(a, b)| a.to_bits() == b.to_bits()));
        assert!(written_by(&file, COMPUTE_PATH_VERSION));
        assert_eq!(sweep_stale_in(&dir, COMPUTE_PATH_VERSION), 0);
        assert!(file.exists());

        // another computing method: another key (other file name), the old entry does not count …
        let newer = key_text_for(&photo, &key, COMPUTE_PATH_VERSION + 1).unwrap();
        assert_ne!(newer, text);
        assert_ne!(file_for(&photo, &newer), file_for(&photo, &text));
        assert!(!written_by(&file, COMPUTE_PATH_VERSION + 1));
        // … and the newer version removes it
        assert_eq!(sweep_stale_in(&dir, COMPUTE_PATH_VERSION + 1), 1);
        assert!(!file.exists());

        // entries of 1.0 (key with the program file, no compute line) and of an older format are removed as well
        let old_key = text.replace(&compute_line(COMPUTE_PATH_VERSION), "app=1.0.0\npipeline=8\nexe=123:456\n");
        let old_file = dir.join("0000000000000001-0000000000000002.sppc");
        store(&old_file, &old_key, &lin).unwrap();
        let mut bytes = sysdirs::vfs::read(&old_file).unwrap();
        let older_format = dir.join("0000000000000003-0000000000000004.sppc");
        bytes[..8].copy_from_slice(b"X3FSPPC2");
        sysdirs::vfs::write(&older_format, &bytes).unwrap();
        assert!(load(&old_file, &text).is_none());
        assert_eq!(sweep_stale_in(&dir, COMPUTE_PATH_VERSION), 1, "the 1.0 entry was already discarded by the failed load");
        assert!(!older_format.exists());
        let _ = sysdirs::vfs::remove_dir_all(dir);
    }

    /// Helper for [`cache_survives_a_new_program_but_not_a_new_compute_path`]: run from a copy of the test program, it
    /// prints the key text of the photo named in `GRAINEO_KEY_TEXT_OF`.
    #[test]
    fn print_key_text() {
        if let Some(p) = std::env::var_os("GRAINEO_KEY_TEXT_OF") {
            println!("KEY<{}>KEY", key_text(Path::new(&p), &SppKey::default()).unwrap());
        }
    }

    /// Digest of the checksums in the reference file (kind, file, checksum of every check line).
    fn reference_digest(text: &str) -> u64 {
        let lines: String = text
            .lines()
            .map(str::trim)
            // the bases only: color/mono lines also depend on the output stage, which is not stored
            .filter(|l| l.starts_with("spphash "))
            .map(|l| l.split_whitespace().take(3).collect::<Vec<_>>().join(" ") + "\n")
            .collect();
        hash64(&lines)
    }

    #[test]
    fn reference_values_carry_the_compute_path_version() {
        // Changed checksums of the Sigma development mean a changed base: the disk cache must not keep the old one.
        let text = include_str!("../../graineo-dev/reference/sigma.txt");
        let digest = reference_digest(text);
        let head = text.lines().find_map(|l| l.strip_prefix("# compute-path-version:")).expect("header line '# compute-path-version: <n> digest: <hex>' in sigma.txt");
        let mut words = head.split_whitespace();
        let version: u32 = words.next().and_then(|v| v.parse().ok()).expect("version number");
        let stored = words.nth(1).and_then(|d| u64::from_str_radix(d, 16).ok()).expect("digest");
        assert_eq!(
            stored, digest,
            "The reference checksums changed: increase COMPUTE_PATH_VERSION in crates/develop/src/diskcache.rs (now {COMPUTE_PATH_VERSION}) and write the header line of sigma.txt as '# compute-path-version: {} digest: {digest:016x}'",
            COMPUTE_PATH_VERSION + 1
        );
        assert_eq!(version, COMPUTE_PATH_VERSION, "header line of sigma.txt and COMPUTE_PATH_VERSION differ");
    }

    #[test]
    fn developer_switches_bypass_the_cache() {
        for v in ["GRAINEO_NO_DISK_CACHE", "GRAINEO_X3I_MERGE", "GRAINEO_QUATTRO_HIGHPATH", "GRAINEO_QUATTRO_RAWGRID", "GRAINEO_QUATTRO_HIGH6400", "GRAINEO_QUATTRO_FULL_ALL", "GRAINEO_QUATTRO_FULL_DUMP2"] {
            assert!(changes_the_base(v), "{v}");
        }
        for v in ["GRAINEO_QUATTRO_LOG", "GRAINEO_QUATTRO_TIMING", "GRAINEO_QUATTRO_GPU", "GRAINEO_DATA_DIR", "GRAINEO_LOG", "PATH"] {
            assert!(!changes_the_base(v), "{v}");
        }
    }

    #[test]
    fn the_share_is_40_percent_of_the_auto_base_and_at_least_2_gb() {
        assert_eq!(MIN_FREE_BYTES, 20 * (1 << 30));
        // the same threshold as the previews (one constant): the Sigma bases must not fill the disk up to a lower one
        assert_eq!(MIN_FREE_BYTES, sysdirs::CACHE_MIN_FREE);
        let before = CACHE_BASE.load(std::sync::atomic::Ordering::Relaxed);
        set_cache_base(50_000_000_000); // automatic limit of a large volume
        assert_eq!(share_bytes(), 20_000_000_000);
        set_cache_base(10_000_000_000);
        assert_eq!(share_bytes(), 4_000_000_000);
        // a small base: the minimum, so that a large Quattro base fits
        set_cache_base(1_000_000_000);
        assert_eq!(share_bytes(), SHARE_MIN_BYTES);
        set_cache_base(before);
    }

    /// The share is the only upper size; with the guard off, a cache beyond it makes room, the oldest first.
    #[test]
    fn a_full_share_pushes_out_the_oldest_entries() {
        std::env::set_var("GRAINEO_CACHE_MIN_FREE_GB", "0");
        let dir = sysdirs::temp_dir().join(format!("x3f-cache-share-test-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now();
        for (i, name) in ["old.sppc", "middle.sppc", "new.sppc"].iter().enumerate() {
            let f = dir.join(name);
            sysdirs::vfs::write(&f, vec![0u8; 1000]).unwrap();
            let t = now - std::time::Duration::from_secs(1000 - 100 * i as u64);
            std::fs::OpenOptions::new().write(true).open(&f).unwrap().set_modified(t).unwrap();
        }
        // 3000 bytes used, share 3500: room for 600 more only by pushing out the oldest one
        assert!(make_room_with(&dir, 600, 3500));
        assert!(!dir.join("old.sppc").exists() && dir.join("middle.sppc").exists() && dir.join("new.sppc").exists());
        // an entry larger than the share does not fit at all
        assert!(!make_room_with(&dir, 4000, 3500));
        // the free-space guard still applies below the share: nothing beyond free space plus what the cache holds
        let free = free_bytes(&dir).unwrap_or(0);
        assert!(budget_with(&dir, 0, u64::MAX) <= free);
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_bitexact() {
        let n = (CHUNK * 2 / 3 + 123) * 3;
        let mut x = 0x1234_5678u32;
        let data: Vec<f32> = (0..n)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                if i % 7 == 0 { f32::from_bits(x) } else { (x % 60000) as f32 * 0.37 }
            })
            .collect();
        let l: Vec<i16> = (0..n / 3).map(|i| (i as i16).wrapping_mul(7)).collect();
        let detail = crate::sharpness::SharpDetail { l, base: 0.8, scale: 1.0 };
        let lin = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: n / 3, height: 1, data, detail: Some(std::sync::Arc::new(detail)) };
        let dir = sysdirs::temp_dir().join(format!("x3f-cache-test-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let file = dir.join("a-b.sppc");
        // without space check: encode/decode directly
        let text = "k";
        let blocks: Vec<_> = lin.data.chunks(CHUNK).map(|c| { let s = shuffle(c); let mut o = vec![0f32; c.len()]; unshuffle(&s, &mut o); (c.to_vec(), o) }).collect();
        for (a, b) in blocks {
            assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
        }
        std::env::set_var("GRAINEO_CACHE_MIN_FREE_GB", "0");
        store(&file, text, &lin).unwrap();
        let back = load(&file, text).unwrap();
        assert_eq!(back.width, lin.width);
        assert!(back.data.iter().zip(&lin.data).all(|(x, y)| x.to_bits() == y.to_bits()));
        let (d0, d1) = (lin.detail.as_ref().unwrap(), back.detail.as_ref().unwrap());
        assert_eq!((d0.l.as_slice(), d0.base, d0.scale), (d1.l.as_slice(), d1.base, d1.scale));
        assert!(load(&file, "anders").is_none());
        let _ = sysdirs::vfs::remove_dir_all(dir);
    }

    /// A stored base without pixels (an earlier version stored one when the photo was left during the Quattro chain;
    /// every later opening then crashed in the output stage) is never handed out: it counts as damaged and is removed.
    #[test]
    fn an_empty_base_on_disk_is_never_loaded() {
        let dir = std::env::temp_dir().join(format!("x3f-cache-empty-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("e-f.sppc");
        let empty = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: 0, height: 0, data: Vec::new(), detail: None };
        std::env::set_var("GRAINEO_CACHE_MIN_FREE_GB", "0");
        store(&file, "k", &empty).unwrap();
        assert!(load(&file, "k").is_none());
        assert!(!file.exists(), "the empty entry is removed");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn encoded_size_matches_stored_file() {
        let (w, h) = (700usize, 20usize);
        let mut x = 0x9e37_79b9u32;
        let data: Vec<f32> = (0..w * h * 3)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x % 4000) as f32 * 0.25
            })
            .collect();
        let l: Vec<i16> = (0..w * h).map(|i| (i % 300) as i16).collect();
        let detail = crate::sharpness::SharpDetail { l, base: 0.5, scale: 1.0 };
        let lin = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data, detail: Some(std::sync::Arc::new(detail)) };
        let dir = sysdirs::temp_dir().join(format!("x3f-cache-size-test-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let file = dir.join("c-d.sppc");
        let text = "key-for-the-test";
        std::env::set_var("GRAINEO_CACHE_MIN_FREE_GB", "0");
        store(&file, text, &lin).unwrap();
        let on_disk = sysdirs::vfs::metadata(&file).unwrap().len();
        let est = encoded_size(&lin);
        let diff = on_disk.abs_diff(est);
        assert!(diff <= text.len() as u64 + 64, "file {on_disk}, estimated {est}");
        let _ = sysdirs::vfs::remove_dir_all(dir);
    }
}
