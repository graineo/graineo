//! Paging through images in the Develop module: what is shown right away and when the RAW is read.
//!
//! - The best stored preview appears at once (large preview/offline copy before the last developed view); the RAW
//!   is opened only after a short dwell ([`OPEN_DWELL`]) – paging on cancels it. A Sigma X3F waits for the dwell only
//!   while paging ([`Browse::paging`]); chosen on its own it opens at once. While paging fast ([`Browse::fast`]) no
//!   exact Sigma base starts.
//! - Neighbours are preloaded only after a dwell and never while the selected image is being opened; fast paging
//!   ([`fast`]) pauses it.
//! - Fingerprints: a stored preview remembers which settings (and which revision of the development) it shows. If it
//!   matches the current settings, it stays on screen until a slider is moved or the view is zoomed, so nothing jumps
//!   when the interactive image arrives (that one is still prepared in the background).
//! - After a longer dwell ([`FULL_DWELL`]) the full resolution is prepared in the background, so zooming is sharp at once.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use develop::{Settings, View};
use eframe::egui;

/// Dwell before the RAW of the selected image is opened (s).
/// (0 in tests: their clock stands still while they wait for the image to open)
pub const OPEN_DWELL: f64 = if cfg!(test) { 0.0 } else { 0.25 };
/// Dwell after the image is shown before neighbours are preloaded (s).
pub const PREFETCH_DWELL: f64 = 0.35;
/// Dwell after the image is shown before the full resolution is prepared (s), in the operating mode "Genau" (the
/// mode's plan decides, see `perf_mode::Plan::full_dwell`).
pub const FULL_DWELL: f64 = 1.5;
/// Large previews decoded ahead in the direction of travel.
pub const LARGE_AHEAD: isize = 3;

/// State of paging (part of the app).
#[derive(Default)]
pub struct Browse {
    /// image whose RAW is opened once the dwell is over (index, due time)
    pub open_due: Option<(usize, f64)>,
    /// times of the last image changes
    switches: VecDeque<f64>,
    /// full resolution is prepared for this image at this time
    pub full_due: Option<(usize, f64)>,
    /// a stored preview with matching fingerprint stays on screen: (index, texture, fingerprint)
    pub hold: Option<(usize, egui::TextureHandle, u64)>,
    /// image whose large previews ahead were last requested
    pub ahead_for: Option<(usize, isize)>,
    /// last logged view state (index, kind, texture) – for the measurements
    shown: Option<(usize, &'static str, egui::TextureId)>,
    /// image whose fingerprints were last logged (measurements)
    pub expected_logged: Option<usize>,
    /// image whose held-back camera picture was last logged (measurements)
    refused_logged: Option<usize>,
    /// fingerprint of the entry's settings, cached (index, settings, fingerprint)
    expected: Option<(usize, Settings, bool, u64)>,
}

impl Browse {
    /// Remember an image change.
    pub fn switched(&mut self, now: f64) {
        self.switches.push_back(now);
        while self.switches.len() > 8 {
            self.switches.pop_front();
        }
    }

    /// The image list was rebuilt: indices follow their photos (`map`: old → new index); what lost its photo is dropped.
    pub fn remap(&mut self, map: &dyn Fn(usize) -> Option<usize>) {
        self.open_due = self.open_due.and_then(|(i, t)| map(i).map(|n| (n, t)));
        self.full_due = self.full_due.and_then(|(i, t)| map(i).map(|n| (n, t)));
        self.hold = self.hold.take().and_then(|(i, t, fp)| map(i).map(|n| (n, t, fp)));
        self.ahead_for = None;
        self.shown = None;
        self.expected_logged = None;
        self.refused_logged = None;
        // the cached fingerprint was computed with the path of the photo at the old index
        self.expected = None;
    }

    /// Paging right now: the change before the last one was less than a second ago. A photo chosen on its own (first
    /// click, first key press after looking for a while) is not paging.
    pub fn paging(&self, now: f64) -> bool {
        self.switches.iter().rev().nth(1).is_some_and(|&t| now - t < 1.0)
    }

    /// Fast paging right now: more than two changes within the last second.
    pub fn fast(&self, now: f64) -> bool {
        self.switches.iter().filter(|&&t| now - t < 1.0).count() > 2
    }

    /// Fingerprint the entry's current settings should have (cached while they do not change).
    pub fn expected(&mut self, index: usize, settings: &Settings, stored: bool, path: &Path, copy: Option<&str>) -> u64 {
        if let Some((i, s, st, fp)) = &self.expected {
            if *i == index && *st == stored && s == settings {
                return *fp;
            }
        }
        let fp = expected(settings, stored, path, copy);
        self.expected = Some((index, settings.clone(), stored, fp));
        fp
    }

    /// Log once per photo why the camera picture was not shown for an edited photo (`GRAINEO_LOG`).
    pub fn log_stand_in_refused(&mut self, index: usize, image: i64, owner: u64, expected: u64, level: u32) {
        if engine::env::var_os("GRAINEO_LOG").is_some() && self.refused_logged != Some(index) {
            self.refused_logged = Some(index);
            engine::log(&format!("view {index}: edited, camera picture held back (level {level}): {}", stand_in_missing(image, owner, expected)));
        }
    }

    /// Log the view state when it changes (with `GRAINEO_LOG`: one line per visible change of the image).
    pub fn log_view(&mut self, index: usize, kind: &'static str, tex: egui::TextureId, since_select: Option<f64>) {
        let now = Some((index, kind, tex));
        if self.shown != now && engine::env::var_os("GRAINEO_LOG").is_some() {
            self.shown = now;
            engine::log(&format!("view {index}: {kind}{}", since_select.map(|t| format!(" after {:.0} ms", t * 1000.0)).unwrap_or_default()));
        }
    }
}

fn normalized(s: &Settings) -> Settings {
    Settings { view: View::Developed, ..s.clone() }
}

// Fingerprints of settings: one rule with the engine (`engine::fingerprint`).
use engine::fingerprint::{fnv, start_fp};
use engine::fingerprint::settings_fp;

/// Fingerprint the entry shows with these settings: an unedited photo (nothing stored) with the defaults or exactly the
/// initial values applied on opening gets the standard development – the same as its offline copy.
pub fn expected(settings: &Settings, stored: bool, path: &Path, copy: Option<&str>) -> u64 {
    if !stored && (normalized(settings) == normalized(&Settings::default()) || crate::raw_app::start_value(path, copy).is_some_and(|st| normalized(&st) == normalized(settings))) {
        return start_fp();
    }
    settings_fp(settings)
}

/// Camera start values per photo (path, virtual copy): what the first showing of an unedited photo set
/// (`camera_defaults::first_show`: preferences and the camera's default). Lightroom or sidecar values never come here.
static CAMERA_START: Mutex<Vec<(PathBuf, Option<String>, Settings)>> = Mutex::new(Vec::new());

/// The first showing gave an unedited photo these start values.
pub fn remember_camera_start(path: &Path, copy: Option<&str>, s: &Settings) {
    let mut v = CAMERA_START.lock().unwrap();
    v.retain(|(p, c, _)| !(p == path && c.as_deref() == copy));
    v.push((path.to_path_buf(), copy.map(str::to_string), s.clone()));
    if v.len() > 4096 {
        v.drain(..1024);
    }
}

fn camera_start(path: &Path, copy: Option<&str>) -> Option<Settings> {
    CAMERA_START.lock().unwrap().iter().find(|(p, c, _)| p == path && c.as_deref() == copy).map(|(_, _, s)| s.clone())
}

/// May the camera's own picture (embedded JPEG, preview store without a developed level) stand in for the photo?
pub fn camera_picture_allowed(settings: &Settings, path: &Path, copy: Option<&str>, failed: bool) -> bool {
    // the standard of a photo without own development (Quattro binning, the start look of older Foveon cameras)
    let mut standard = Settings::default();
    crate::binning_ui::apply_standard(path, &mut standard);
    camera_picture_fits(settings, &standard, camera_start(path, copy).as_ref(), failed)
}

/// The rule (tested): only when the settings in force are the camera's start – the photo's standard or exactly the
/// start values of the first showing – whether stored or not. Settings from Lightroom, a sidecar, sync, paste or Auto
/// differ: the camera's picture would flash up unedited. A photo that cannot be developed (`failed`) keeps it.
fn camera_picture_fits(settings: &Settings, standard: &Settings, camera_start: Option<&Settings>, failed: bool) -> bool {
    let n = normalized(settings);
    failed || n == normalized(&Settings::default()) || n == normalized(standard) || camera_start.is_some_and(|st| normalized(st) == n)
}

/// Why no developed picture could stand in for an edited photo (one line with `GRAINEO_LOG`, for evaluating cases).
pub fn stand_in_missing(image: i64, owner: u64, expected: u64) -> &'static str {
    if image <= 0 {
        return "opened from a folder (no stored view)";
    }
    match read(developed_name(image)) {
        None => "stored view missing, grid tile not developed",
        Some(s) if s.owner != Some(owner) => "stored view belongs to another photo",
        Some(s) if s.fp != expected => "stored view outdated (fingerprint differs), grid tile not developed",
        Some(_) => "stored view not readable, grid tile not developed",
    }
}

/// Does a development with these settings come out grey (black & white treatment, a black & white film, a black &
/// white camera look, saturation all the way down)? Toned results (sepia, colour paper) count as grey here too; the
/// stored view they left behind is not neutral, so [`may_stand_in`] rejects it – rather no stand-in than a wrong one.
pub fn grey_expected(s: &Settings) -> bool {
    let film_grey = s.film.is_active() && develop::film::stock(&s.film.stock).is_some_and(|f| f.monochrome);
    s.monochrome || film_grey || raw::looks::Look::is_monochrome_name(&s.raw.look) || s.saturation <= -0.999
}

/// Is a stored view grey: no colour beyond the noise of its JPEG coding? `pixels`: `channels` bytes per pixel, red,
/// green and blue first (RGB or RGBA). Looks at every 7th pixel.
pub fn looks_grey(pixels: &[u8], channels: usize) -> bool {
    let (mut sum, mut n) = (0u64, 0u64);
    for p in pixels.chunks_exact(channels.max(3)).step_by(7) {
        let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        sum += u64::from(hi - lo);
        n += 1;
    }
    n > 0 && sum <= 3 * n
}

/// May a stored view stand in while the photo loads? One made with exactly the current settings (`fresh`) always;
/// an outdated one only when it is of the same kind – grey for a grey development, coloured for a coloured one. A
/// photo switched to black & white elsewhere (several photos at once, a preset, pasted settings) otherwise flashed up
/// in its old colours until the development arrived.
pub fn may_stand_in(fresh: bool, view_grey: bool, wanted_grey: bool) -> bool {
    fresh || view_grey == wanted_grey
}

/// Fingerprint of the standard development (offline copy of an unedited photo).
pub fn standard() -> u64 {
    start_fp()
}

/// Where the fingerprint of a stored preview lives: the last developed view next to its JPEG
/// ([`crate::developed_cache`]), the large previews in the preview store (both are tidied together with what they belong to).
fn folder(name: &str) -> PathBuf {
    if name.starts_with("developed-") {
        library::preview::last_view_folder()
    } else {
        library::cache_folder().join("fingerprints")
    }
}

/// What a fingerprint file holds: the fingerprint and, for the last developed view of an image, which photo the view
/// shows ([`owner`]). Large previews are keyed by their path and carry no owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    fp: u64,
    owner: Option<u64>,
}

/// Fingerprints read so far (file name → value), valid for one place of the cache (the generation of
/// `sysdirs::cache_root`); writing updates the entry.
static CACHE: Mutex<(u64, Option<HashMap<String, Option<Stamp>>>)> = Mutex::new((0, None));

/// `"<fp>"` or `"<fp> <owner>"`, both 16 hex digits.
fn parse_stamp(text: &str) -> Option<Stamp> {
    let mut parts = text.split_whitespace();
    let fp = u64::from_str_radix(parts.next()?, 16).ok()?;
    let owner = match parts.next() {
        Some(o) => Some(u64::from_str_radix(o, 16).ok()?),
        None => None,
    };
    Some(Stamp { fp, owner })
}

fn format_stamp(s: Stamp) -> String {
    match s.owner {
        Some(o) => format!("{:016x} {o:016x}", s.fp),
        None => format!("{:016x}", s.fp),
    }
}

fn read(name: String) -> Option<Stamp> {
    let mut g = CACHE.lock().unwrap();
    let generation = sysdirs::cache_root::generation();
    if g.0 != generation {
        *g = (generation, None);
    }
    // a place that is not there is not looked at (a drive that hangs must not stop the interface); not remembered
    if !sysdirs::cache_root::readable() {
        return None;
    }
    let m = g.1.get_or_insert_with(HashMap::new);
    if let Some(v) = m.get(&name) {
        return *v;
    }
    let v = sysdirs::vfs::read_to_string(folder(&name).join(&name)).ok().and_then(|t| parse_stamp(&t));
    m.insert(name, v);
    v
}

fn write(name: String, stamp: Stamp) {
    let dir = folder(&name);
    // nothing is made at a place that is not there
    if sysdirs::cache_root::create_dir_all(&dir).is_err() {
        return;
    }
    let target = dir.join(&name);
    let part = target.with_extension("part");
    if sysdirs::vfs::write(&part, format_stamp(stamp)).is_ok() && sysdirs::vfs::rename(&part, &target).is_ok() {
        let mut g = CACHE.lock().unwrap();
        let generation = sysdirs::cache_root::generation();
        if g.0 != generation {
            *g = (generation, None);
        }
        g.1.get_or_insert_with(HashMap::new).insert(name, Some(stamp));
    }
}

fn developed_name(image: i64) -> String {
    format!("developed-{image}.fp")
}

fn large_name(path: &Path, level: u32) -> String {
    format!("large-{:016x}-{level}.fp", fnv(path.to_string_lossy().as_bytes()))
}

/// Which photo a stored developed view shows: its file path and, for a virtual copy, the copy's name. The view is
/// stored under the image ID, and the database gives the ID of a removed photo to the next one added (SQLite reuses
/// the highest free row ID): without this check a photo opened in Develop flashed up as the removed photo's last view
/// until its own development arrived.
pub fn owner(path: &Path, copy: Option<&str>) -> u64 {
    let mut bytes = path.to_string_lossy().into_owned().into_bytes();
    bytes.push(0);
    bytes.extend_from_slice(copy.unwrap_or("").as_bytes());
    fnv(&bytes)
}

/// Fingerprint of the last developed view of an image ([`crate::developed_cache`]), only if the view shows this photo
/// (`owner`, see [`owner`]). A view stored before 1.9 has no owner and is not used (stored again on the next render).
pub fn developed(image: i64, owner: u64) -> Option<u64> {
    read(developed_name(image)).filter(|s| s.owner == Some(owner)).map(|s| s.fp)
}

/// Is a developed view of the image stored at all (whichever photo it shows)?
pub fn has_developed(image: i64) -> bool {
    read(developed_name(image)).is_some()
}

pub fn set_developed(image: i64, owner: u64, fp: u64) {
    write(developed_name(image), Stamp { fp, owner: Some(owner) });
}

/// The stored developed view of fingerprint `before` is turned (`turn`, returns whether it worked): it then counts
/// for `after`, for the same photo. Nothing happens when no view with fingerprint `before` is stored.
pub fn turn_developed(image: i64, before: u64, after: u64, turn: impl FnOnce() -> bool) {
    if let Some(s) = read(developed_name(image)).filter(|s| s.fp == before) {
        if turn() {
            write(developed_name(image), Stamp { fp: after, owner: s.owner });
        }
    }
}

fn forget(name: String) {
    let _ = sysdirs::vfs::remove_file(folder(&name).join(&name));
    CACHE.lock().unwrap().1.get_or_insert_with(HashMap::new).insert(name, None);
}

/// The last developed view of an image was discarded: its fingerprint goes too.
pub fn forget_developed(image: i64) {
    forget(developed_name(image));
}

/// The large preview of a photo in this level was discarded: its fingerprint goes too.
pub fn forget_large(path: &Path, level: u32) {
    forget(large_name(path, level));
}

/// Fingerprint of the large preview (offline copy) of a photo in this level.
pub fn large(path: &Path, level: u32) -> Option<u64> {
    read(large_name(path, level)).map(|s| s.fp)
}

pub fn set_large(path: &Path, level: u32, fp: u64) {
    write(large_name(path, level), Stamp { fp, owner: None });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_picture_only_for_the_cameras_start() {
        let start = Settings { exposure: 0.3, highlight_neutralize: 0.5, ..Settings::default() };
        let edited = Settings { exposure: -1.5, ..Settings::default() };
        let quattro = Settings { binning: develop::Binning::Off, ..Settings::default() };
        let table: [(&str, &Settings, Option<&Settings>, bool, bool); 7] = [
            ("the photo's standard (Quattro binning)", &quattro, None, false, true),
            ("neutral, nothing stored", &Settings::default(), None, false, true),
            ("only the start values of the first showing (stored or not)", &start, Some(&start), false, true),
            ("stored and changed", &edited, Some(&start), false, false),
            ("from Lightroom or a sidecar, nothing stored", &edited, None, false, false),
            ("start values changed afterwards", &edited, Some(&start), false, false),
            ("edited, but cannot be developed", &edited, None, true, true),
        ];
        for (case, s, st, failed, want) in table {
            assert_eq!(camera_picture_fits(s, &quattro, st, failed), want, "{case}");
        }
    }

    /// Tester report (1.8.1): after removing folders, a photo opened in Develop showed a removed photo for about a
    /// second. The database had given the removed photo's image ID to the new one, and its last developed view (stored
    /// under the ID) stood in. A view stands in only for the photo it shows.
    #[test]
    fn a_view_stored_for_another_photo_under_the_same_id_does_not_stand_in() {
        let (image, legacy) = (7_340_001, 7_340_002);
        let red = owner(Path::new("/A/red.jpg"), None);
        let blue = owner(Path::new("/B/blue.jpg"), None);
        assert_ne!(red, owner(Path::new("/A/red.jpg"), Some("Kopie 1")), "a virtual copy is a photo of its own");
        set_developed(image, red, 0x11);
        assert_eq!(developed(image, red), Some(0x11));
        assert_eq!(developed(image, blue), None, "the ID now belongs to another photo");
        assert!(has_developed(image));
        // turning keeps the photo the view belongs to
        let mut turned = false;
        turn_developed(image, 0x11, 0x22, || {
            turned = true;
            true
        });
        assert!(turned);
        assert_eq!(developed(image, red), Some(0x22));
        turn_developed(image, 0x11, 0x33, || panic!("no view of this fingerprint"));
        // a view stored by 1.8.1 (fingerprint only) does not say whose it is: it stands in for no photo
        write(developed_name(legacy), Stamp { fp: 0x11, owner: None });
        CACHE.lock().unwrap().1.as_mut().unwrap().remove(&developed_name(legacy));
        assert_eq!(developed(legacy, red), None);
        assert!(has_developed(legacy));
        assert_eq!(parse_stamp("0000000000000011"), Some(Stamp { fp: 0x11, owner: None }));
        assert_eq!(parse_stamp(&format_stamp(Stamp { fp: 1, owner: Some(2) })), Some(Stamp { fp: 1, owner: Some(2) }));
        forget_developed(image);
        forget_developed(legacy);
    }

    /// The case reported: a colour shot switched to black & white elsewhere, its last developed view still in colour.
    #[test]
    fn outdated_colour_view_does_not_stand_in_for_black_and_white() {
        let s = Settings { monochrome: true, ..Settings::default() };
        let colour = [200u8, 120, 60].repeat(100);
        assert!(grey_expected(&s));
        assert!(!looks_grey(&colour, 3));
        assert!(!may_stand_in(false, looks_grey(&colour, 3), grey_expected(&s)));
        // the other way round as well: a grey view never stands in for colour
        let grey = [90u8, 90, 90].repeat(100);
        assert!(!may_stand_in(false, looks_grey(&grey, 3), grey_expected(&Settings::default())));
    }

    #[test]
    fn same_kind_or_current_stands_in() {
        let grey = [90u8, 91, 89].repeat(100);
        assert!(looks_grey(&grey, 3), "JPEG noise of one or two levels stays grey");
        assert!(may_stand_in(false, true, true));
        assert!(may_stand_in(false, false, false));
        // made with exactly these settings: always
        assert!(may_stand_in(true, false, true));
        assert!(!looks_grey(&[], 3), "an empty view is no grey one");
        // RGBA (texture pixels): the alpha byte does not count
        assert!(looks_grey(&[90u8, 90, 90, 255].repeat(50), 4));
        assert!(!looks_grey(&[200u8, 120, 60, 255].repeat(50), 4));
    }

    #[test]
    fn black_and_white_settings() {
        assert!(!grey_expected(&Settings::default()));
        let mut s = Settings::default();
        s.raw.look = "x100/acros-r".into();
        assert!(grey_expected(&s));
        s.raw.look = "x100/provia".into();
        assert!(!grey_expected(&s));
        assert!(grey_expected(&Settings { saturation: -1.0, ..Settings::default() }));
        if let Some(f) = develop::film::films().iter().find(|f| f.monochrome) {
            let mut s = Settings::default();
            s.film.active = true;
            s.film.stock = f.id.clone();
            assert!(grey_expected(&s));
            // switched off, the film does not count
            s.film.active = false;
            assert!(!grey_expected(&s));
        }
    }
}
