//! Lens corrections as in SIGMA Photo Pro: correction of chromatic aberration (CA)
//! with a lens profile or manually; the only lens correction SPP offers for Foveon
//! cameras.
//!
//! Here: read lens profiles (`.lpi` from SPP's lens database, Huffman-coded text)
//! and choose the coefficients so that the result matches SPP.
//! The shift itself is computed by x3fuse-core in the tile pipeline of the SPP base
//! (`spp_denoise::ca`), at the same point in the pipeline as in SPP.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Mode of the CA correction (in SPP two mutually exclusive checkboxes "lens profile" and
/// "manual"; no "both").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CaMode {
    /// SPP default for Merrill files (the camera writes "off" into the file header)
    #[default]
    Off,
    Profile,
    Manual,
}

/// For the base key: mode and sliders in tenths (SPP step 0.1).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CaKey {
    pub mode: CaMode,
    /// Profile amount ×10 (0 … 20, default 10)
    pub profile: i8,
    /// Red/blue ×10 (−20 … 20)
    pub red: i8,
    pub blue: i8,
}

impl CaKey {
    pub fn is_off(&self) -> bool {
        self.mode == CaMode::Off
    }
}

/// Lens data of the shot, as used for profile selection.
#[derive(Clone, Debug, PartialEq)]
pub struct LensShot {
    /// PROP `LENSMODEL` (lens ID, e.g. "1004" = DP2 Merrill)
    pub id: String,
    /// PROP `FLENGTH` in mm
    pub focal: f32,
    /// PROP `APERTURE` (actual f-number, e.g. 2.82843)
    pub fnumber: f32,
    /// EXIF subject distance; Merrill X3F has no EXIF → 0 (same in SPP)
    pub distance: f32,
}

/// A profile: rows `FL FN FD R0 R1 R2 R3 B0 B1 B2 B3`.
#[derive(Clone, Debug, PartialEq)]
pub struct LensProfile {
    pub name: String,
    pub rows: Vec<ProfileRow>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileRow {
    pub fl: f32,
    pub fn_: f32,
    pub fd: f32,
    /// R0 R1 R2 R3 B0 B1 B2 B3
    pub k: [f64; 8],
}

/// Where SPP stores its lens database (first the user copy, then the program).
fn database_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("GRAINEO_LENS_DB") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(d) = sysdirs::app_data_dir() {
        dirs.push(d.join("SIGMA_PhotoPro6/.LensData/LensDatabase/Chromatic"));
    }
    dirs.push(PathBuf::from("/Applications/SIGMA_PhotoPro6.app/Contents/Resources/LensDatabase/Chromatic"));
    dirs
}

/// Profile for the lens ID from SPP's database (if SPP is installed).
pub fn find_profile(id: &str) -> Option<LensProfile> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    for dir in database_dirs() {
        if let Ok(data) = sysdirs::vfs::read(dir.join(format!("{id}.lpi"))) {
            if let Some(p) = decode_lpi(&data).and_then(|t| parse_profile(&t)) {
                return Some(p);
            }
        }
    }
    None
}

/// Decode a lens file: 256 codes from 0x70 (length = upper 5 bits, code = lower 27 bits),
/// data from 0x470 up to 32 bytes before the end, where the text length (u32) is stored.
pub fn decode_lpi(d: &[u8]) -> Option<String> {
    let n = d.len();
    if n < 0x490 + 4 {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    let mut codes = std::collections::HashMap::new();
    for s in 0..256 {
        let e = u32_at(0x70 + 4 * s);
        let len = e >> 27;
        if len > 0 {
            codes.insert((len, e & 0x7ff_ffff), s as u8);
        }
    }
    let out_len = u32_at(n - 0x20) as usize;
    if out_len == 0 || out_len > 1 << 20 {
        return None;
    }
    let mut out = Vec::with_capacity(out_len);
    let (mut acc, mut bits) = (0u32, 0u32);
    'outer: for &b in &d[0x470..n - 0x20] {
        for i in (0..8).rev() {
            acc = (acc << 1) | u32::from((b >> i) & 1);
            bits += 1;
            if let Some(&s) = codes.get(&(bits, acc)) {
                out.push(s);
                acc = 0;
                bits = 0;
                if out.len() == out_len {
                    break 'outer;
                }
            } else if bits > 27 {
                return None;
            }
        }
    }
    (out.len() == out_len).then(|| String::from_utf8_lossy(&out).into_owned())
}

/// Text of the lens file: 17 header lines (2 = name, 14 = count), then the rows.
pub fn parse_profile(text: &str) -> Option<LensProfile> {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let name = lines.get(1)?.trim().to_string();
    let count: usize = lines.get(13)?.trim().parse().ok()?;
    let mut rows = Vec::with_capacity(count.min(lines.len()));
    for line in lines.iter().skip(17).take(count) {
        let v: Vec<f64> = line.split_whitespace().take(11).map(atof).collect();
        if v.len() < 11 {
            // Incomplete rows are accepted too (as in SPP); the missing fields stay 0
            let mut w = v.clone();
            w.resize(11, 0.0);
            rows.push(row(&w));
        } else {
            rows.push(row(&v));
        }
    }
    Some(LensProfile { name, rows })
}

fn row(v: &[f64]) -> ProfileRow {
    ProfileRow { fl: v[0] as f32, fn_: v[1] as f32, fd: v[2] as f32, k: [v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10]] }
}

/// Leading number as with C `atof`, rest ignored, otherwise 0.
fn atof(s: &str) -> f64 {
    let end = s
        .char_indices()
        .take_while(|&(i, c)| c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0) || c == 'e' || c == 'E')
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    let mut t = &s[..end];
    while !t.is_empty() {
        if let Ok(v) = t.parse() {
            return v;
        }
        t = &t[..t.len() - 1];
    }
    0.0
}

/// Profile selection with a profile: coefficients in SPP format `[R0,G0,B0, R1,G1,B1, …]`.
///
/// - Same focal length: first row with the same aperture and distance ≥ shot, otherwise from
///   the largest aperture ≤ shot the first row with distance ≥ shot (no
///   interpolation over aperture and distance).
/// - Otherwise linear over focal length between the next smaller and next larger one
///   (each with the same aperture/distance selection; above: aperture < shot + 0.5). If that
///   gives implausible values (> 1.1) or one side is missing: the nearer end.
pub fn select_profile(p: &LensProfile, shot: &LensShot) -> [f64; 12] {
    let (lfl, lfn, lfd) = (shot.focal, shot.fnumber, shot.distance);
    let mut out = [0.0f64; 8];
    let mut exact = false;
    let (mut cand, mut cand_fn) = (false, 0.0f32);
    let (mut up, mut up_flag, mut up_fn, mut up_fl) = ([0.0f64; 8], false, 0.0f32, 0.0f32);
    let (mut lo, mut lo_flag, mut lo_fn, mut lo_fl) = ([0.0f64; 8], false, 0.0f32, 0.0f32);
    let mut last = [0.0f64; 8];
    for r in &p.rows {
        last = r.k;
        if r.fl == lfl {
            if lfn == r.fn_ && !(r.fd < lfd) {
                out = r.k;
                exact = true;
                break;
            }
            if r.fn_ <= lfn {
                cand = if cand_fn == r.fn_ { cand } else { false };
                if !cand && lfd <= r.fd {
                    out = r.k;
                    cand = true;
                    cand_fn = r.fn_;
                }
            }
        } else if lfl < r.fl {
            if r.fn_ == lfn || f64::from(r.fn_) < f64::from(lfn) + 0.5 {
                let keep = if up_fn == r.fn_ { up_flag } else { false };
                if up_fl == r.fl {
                    up_flag = keep;
                }
                if !up_flag && lfd <= r.fd {
                    up = r.k;
                    up_flag = true;
                    up_fn = r.fn_;
                    up_fl = r.fl;
                }
            }
        } else if !(lfn < r.fn_) {
            let keep = if lo_fn == r.fn_ { lo_flag } else { false };
            lo_flag = if lo_fl == r.fl { keep } else { false };
            if !lo_flag && lfd <= r.fd {
                lo = r.k;
                lo_flag = true;
                lo_fn = r.fn_;
                lo_fl = r.fl;
            }
        }
    }
    if !(cand || exact) {
        let d_up = up_fl - lfl;
        let d_lo = lfl - lo_fl;
        let (a_lo, a_up) = (d_lo.abs(), d_up.abs());
        let mut i = last; // without interpolation the last row read stays in effect (same result as SPP)
        if d_lo != 0.0 || d_up != 0.0 {
            let w_lo = f64::from(a_up / (a_lo + a_up));
            let w_up = f64::from(a_lo / (a_lo + a_up));
            for k in 0..8 {
                i[k] = up[k] * w_up + lo[k] * w_lo;
            }
        }
        let bad = i.iter().any(|&v| 1.1 < v) || a_lo + a_up == 0.0 || up_fl == 0.0 || lo_fl == 0.0;
        if bad {
            i = if a_up <= a_lo { up } else { lo };
        }
        out = i;
    }
    let k = out;
    [k[0], 0.0, k[4], k[1], 0.0, k[5], k[2], 0.0, k[6], k[3], 0.0, k[7]]
}

/// Alternative profile selection (test switch `GRAINEO_MERRILL_NEW=ca`): per focal length of the
/// profile the row with the f-number nearest to the shot (equal distance: the smaller one) and then the
/// smallest focus distance ≥ the shot's (else the largest); linear interpolation over the focal length
/// between the nearest focal lengths below and above (outside: the nearest one).
pub fn select_profile_own(p: &LensProfile, shot: &LensShot) -> [f64; 12] {
    let mut focals: Vec<f32> = p.rows.iter().map(|r| r.fl).collect();
    focals.sort_by(f32::total_cmp);
    focals.dedup();
    let pick = |fl: f32| -> Option<[f64; 8]> {
        let rows: Vec<&ProfileRow> = p.rows.iter().filter(|r| r.fl == fl).collect();
        let key = |r: &&ProfileRow| ((r.fn_ - shot.fnumber).abs(), r.fn_);
        let best = rows.iter().min_by(|a, b| key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal))?.fn_;
        let same: Vec<&&ProfileRow> = rows.iter().filter(|r| r.fn_ == best).collect();
        let row = same.iter().filter(|r| r.fd >= shot.distance).min_by(|a, b| a.fd.total_cmp(&b.fd)).or_else(|| same.iter().max_by(|a, b| a.fd.total_cmp(&b.fd)))?;
        Some(row.k)
    };
    let below = focals.iter().copied().filter(|&f| f <= shot.focal).last();
    let above = focals.iter().copied().find(|&f| f >= shot.focal);
    let k = match (below, above) {
        (Some(a), Some(b)) if a != b => match (pick(a), pick(b)) {
            (Some(ka), Some(kb)) => {
                let t = f64::from((shot.focal - a) / (b - a));
                std::array::from_fn(|i| ka[i] * (1.0 - t) + kb[i] * t)
            }
            (ka, kb) => ka.or(kb).unwrap_or_default(),
        },
        (Some(f), _) | (None, Some(f)) => pick(f).unwrap_or_default(),
        (None, None) => [0.0; 8],
    };
    [k[0], 0.0, k[4], k[1], 0.0, k[5], k[2], 0.0, k[6], k[3], 0.0, k[7]]
}

/// Profile selection without a profile (manual): only c0 = 1.0003 / 1 / 0.9997 according to the sign
/// of red or blue.
pub fn manual_coeffs(red: f32, blue: f32) -> [f64; 12] {
    let c0 = |v: f32| if 0.0 < v { 1.0003 } else if v < 0.0 { 0.9997 } else { 1.0 };
    let mut c = [0.0; 12];
    c[0] = c0(red);
    c[2] = c0(blue);
    c
}

/// Lens data of the shot from the PROP list (Merrill and older only).
pub fn shot_from_props(props: &x3f::PropList) -> Option<LensShot> {
    let id = props.get("LENSMODEL")?.trim().to_string();
    let num = |k: &str| props.get(k).map(|v| atof(v.trim()) as f32).unwrap_or(0.0);
    Some(LensShot { id, focal: num("FLENGTH"), fnumber: num("APERTURE"), distance: 0.0 })
}

/// Read the PROP list without loading the whole file (header, directory, PROP: a few KB).
pub fn read_props(path: &Path) -> Option<x3f::PropList> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = sysdirs::vfs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    let mut read_at = |off: u64, len: usize| -> Option<Vec<u8>> {
        if off.checked_add(len as u64)? > size || len > 4 << 20 {
            return None;
        }
        f.seek(SeekFrom::Start(off)).ok()?;
        let mut b = vec![0u8; len];
        f.read_exact(&mut b).ok()?;
        Some(b)
    };
    let le32 = |d: &[u8], o: usize| -> Option<u32> { Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?)) };
    if read_at(0, 4)? != b"FOVb" {
        return None;
    }
    let dir = u64::from(le32(&read_at(size.checked_sub(4)?, 4)?, 0)?);
    let head = read_at(dir, 12)?;
    if &head[0..4] != b"SECd" {
        return None;
    }
    let count = (le32(&head, 8)? as usize).min(1000);
    let table = read_at(dir + 12, count * 12)?;
    let i = (0..count).find(|i| &table[i * 12 + 8..i * 12 + 12] == b"PROP")?;
    let (off, len) = (le32(&table, i * 12)?, le32(&table, i * 12 + 4)?);
    x3f::PropList::parse(&read_at(off.into(), len as usize)?).ok()
}

/// Finished correction for x3fuse-core (`None` = off or no profile available).
pub fn correction(path: &Path, key: &CaKey) -> Option<x3f_core::SppCaCorrection> {
    let profile_scale = f32::from(key.profile) / 10.0;
    let red = f32::from(key.red) / 10.0;
    let blue = f32::from(key.blue) / 10.0;
    match key.mode {
        CaMode::Off => None,
        CaMode::Manual => Some(x3f_core::SppCaCorrection { profile: false, profile_scale, red, blue, coeffs: manual_coeffs(red, blue) }),
        CaMode::Profile => {
            let shot = shot_from_props(&read_props(path)?)?;
            let prof = find_profile(&shot.id)?;
            let coeffs = if x3f_core::merrill_new::active("ca") { select_profile_own(&prof, &shot) } else { select_profile(&prof, &shot) };
            Some(x3f_core::SppCaCorrection { profile: true, profile_scale, red, blue, coeffs })
        }
    }
}

/// Is there an SPP lens profile for this file? Returns the profile name (for the
/// UI; reads only a few KB).
pub fn profile_name(path: &Path) -> Option<String> {
    let shot = shot_from_props(&read_props(path)?)?;
    find_profile(&shot.id).map(|p| p.name)
}

// ---------------------------------------------------------------------------------------------
// Distortion and vignetting from a lens profile (lensfun, Adobe LCP, own profile), for every Foveon camera

/// Lens of a Sigma shot as the lens profiles see it.
#[derive(Clone, Debug, PartialEq)]
pub struct FoveonLens {
    /// camera model as the file names it ("SIGMA SD1 Merrill", "SIGMA sd Quattro")
    pub model: String,
    /// name of an interchangeable lens; `None` for the compact cameras (fixed lens) and lenses without data
    pub lens: Option<String>,
    pub focal: Option<f32>,
    pub aperture: Option<f32>,
}

/// Sigma's lens IDs (PROP `LENSMODEL` / MakerNote LensType of the SD cameras) with a known name. The IDs of the SA-mount
/// "Global Vision" lenses as written by the SD1 Merrill (8010 confirmed by a sample file with focal range 24–105 and
/// aperture range 4–22, 8015 by files with 24 mm and aperture range 1.4–16 – the only Sigma 24/1.4 with SA mount;
/// 8005 and 8009 as listed in ExifTool's Sigma lens table). Other IDs are named from the focal
/// and aperture range in the file ([`lens_from_props`]), which the fuzzy lensfun matching resolves just as well.
const SD_LENS_IDS: &[(&str, &str)] = &[("8005", "SIGMA 35mm F1.4 DG HSM | A"), ("8009", "SIGMA 18-35mm F1.8 DC HSM | A"), ("8010", "SIGMA 24-105mm F4 DG OS HSM | A"), ("8015", "SIGMA 24mm F1.4 DG HSM | A")];

/// Camera with an interchangeable lens (SD9 … SD1 Merrill, sd Quattro (H)); the DP compacts have a fixed lens.
fn interchangeable(model: &str) -> bool {
    model.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.len() >= 2 && w[..2].eq_ignore_ascii_case("sd"))
}

/// Lens name from the PROP list of a Merrill/Classic SD camera: a known lens ID, else "SIGMA 50-100mm F1.8" from the
/// focal and aperture range (`None` without a range).
pub fn lens_from_props(props: &x3f::PropList) -> Option<String> {
    let id = props.get("LENSMODEL").map(str::trim).unwrap_or("");
    if let Some((_, n)) = SD_LENS_IDS.iter().find(|(k, _)| k.eq_ignore_ascii_case(id)) {
        return Some(n.to_string());
    }
    let nums = |k: &str| -> Vec<f32> { props.get(k).map(|v| v.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter_map(|t| t.parse().ok()).collect()).unwrap_or_default() };
    let (f, a) = (nums("LENSFRANGE"), nums("LENSARANGE"));
    let (f0, a0) = (*f.first()?, *a.first()?);
    let f1 = f.get(1).copied().unwrap_or(f0);
    let focal = if f1 > f0 { format!("{f0}-{f1}mm") } else { format!("{f0}mm") };
    Some(format!("SIGMA {focal} F{a0}"))
}

/// Camera, lens, focal length and aperture of a Sigma X3F: from the PROP list (Merrill, Classic) or from the EXIF of
/// the embedded JPEG (Quattro: EXIF LensModel). Reads a few KB; cached per file.
pub fn foveon_lens(path: &Path) -> Option<FoveonLens> {
    if let Some(hit) = foveon_lens_cached(path) {
        return hit;
    }
    if no_file_io_here() {
        // the UI thread never reads the file (NAS): read in the background, unknown until then
        in_background(path.to_path_buf(), |p| drop(foveon_lens(&p)));
        return None;
    }
    let found = read_foveon_lens(path);
    LENS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(path.to_path_buf(), found.clone());
    found
}

static LENS_CACHE: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, Option<FoveonLens>>>> = std::sync::Mutex::new(None);

/// [`foveon_lens`] if already known (`None` = not read yet); never touches the file.
pub fn foveon_lens_cached(path: &Path) -> Option<Option<FoveonLens>> {
    LENS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(path).cloned())
}

/// Tests: camera and lens of a photo without reading a file.
#[cfg(test)]
pub(crate) fn seed_foveon_lens(path: &Path, id: Option<FoveonLens>) {
    LENS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(path.to_path_buf(), id);
}

/// Read camera and lens of a Sigma photo in the background (on opening), so that later lookups on the UI thread find
/// them cached ([`mark_no_file_io`]).
pub fn prewarm(path: &Path) {
    if foveon_lens_cached(path).is_none() {
        in_background(path.to_path_buf(), |p| drop(foveon_lens(&p)));
    }
}

thread_local! {
    static NO_FILE_IO: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Mark the calling thread (the UI thread) as one that never reads a photo file for lens lookups: [`foveon_lens`] and
/// [`geometry_source`] answer from their caches there and fill them in the background ([`set_wake`] is called when a
/// result arrives).
pub fn mark_no_file_io() {
    NO_FILE_IO.with(|c| c.set(true));
}

fn no_file_io_here() -> bool {
    NO_FILE_IO.with(|c| c.get())
}

static WAKE: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

/// Called after a background lookup finished (the app asks for a new frame).
pub fn set_wake(f: impl Fn() + Send + Sync + 'static) {
    let _ = WAKE.set(Box::new(f));
}

/// Run a lookup for `path` on a background thread, at most one per path at a time.
fn in_background(path: PathBuf, f: fn(PathBuf)) {
    static RUNNING: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    {
        let mut r = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if r.contains(&path) {
            return;
        }
        r.push(path.clone());
    }
    /// Takes the path out of `RUNNING` when the lookup ends, also when it panics (else that photo never got a new
    /// lookup in this session).
    struct Done(PathBuf);
    impl Drop for Done {
        fn drop(&mut self) {
            RUNNING.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| p != &self.0);
        }
    }
    let done = Done(path.clone());
    // natively a thread; the browser's interface module runs it after a frame (short: one file's properties)
    sysdirs::thread::background("lens-lookup", move || {
        let done = done;
        f(done.0.clone());
        drop(done);
        if let Some(w) = WAKE.get() {
            w();
        }
    });
}

fn read_foveon_lens(path: &Path) -> Option<FoveonLens> {
    if let Some(p) = read_props(path) {
        let model = p.get("CAMMODEL").map(|m| m.trim().to_string()).filter(|m| !m.is_empty())?;
        let num = |k: &str| p.get(k).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0);
        let lens = interchangeable(&model).then(|| lens_from_props(&p)).flatten();
        return Some(FoveonLens { model, lens, focal: num("FLENGTH"), aperture: num("APERTURE") });
    }
    let e = [true, false].into_iter().find_map(|large| x3f::exif::parse_jpeg_exif(&x3f::read_embedded_jpeg_up_to(path, large, 128 * 1024).ok()?))?;
    let model = e.model.as_deref().map(str::trim).filter(|m| !m.is_empty())?;
    let model = if model.to_ascii_uppercase().starts_with("SIGMA") { model.to_string() } else { format!("SIGMA {model}") };
    let lens = e.lens_model.as_deref().map(str::trim).filter(|l| !l.is_empty() && interchangeable(&model)).map(str::to_string);
    Some(FoveonLens { model, lens, focal: e.focal_length.map(|v| v as f32), aperture: e.f_number.map(|v| v as f32) })
}

/// What the base is corrected with ([`crate::SppKey::lens`]): the effective profile assignment (the photo's own or a
/// default rule: `"id@version"`, `"lensfun:…"`, `"lcp:…"`; `None` = automatic by lens name) and the strengths in percent.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct GeoKey {
    pub pin: Option<String>,
    pub distortion: u16,
    pub vignette: u16,
    /// lateral colour from the profile as well
    pub ca: bool,
}

/// The correction for a base of `w`×`h` (the whole image), with the profile source for the display; `None` when no
/// profile applies. Order as for other cameras: assigned profile, own profile, Adobe LCP, lensfun (here without the
/// strict crop-factor rule, see [`raw::lens::lensfun_name_loose`]).
pub fn geometry_correction(path: &Path, key: &GeoKey, w: usize, h: usize) -> Option<raw::lens::Correction> {
    let id = foveon_lens(path)?;
    // the photo's assignment, a default rule already resolved ([`crate::Settings::lens_geo_key_at`])
    let pin = key.pin.clone();
    if pin.as_deref() == Some("") {
        return None;
    }
    let o = |pinned: Option<String>| raw::lens::LensOptions {
        distortion: f32::from(key.distortion) / 100.0,
        vignette: f32::from(key.vignette) / 100.0,
        lateral_ca: key.ca,
        backup_enabled: false,
        pinned,
        ..Default::default()
    };
    let region = raw::Region { x: 0, y: 0, w, h };
    let input = raw::lens::LensInput { maker: "SIGMA", model: &id.model, format: "X3F", lens: id.lens.as_deref(), lens_db: None, focal_length: id.focal, aperture: id.aperture, distance: None, full: region, crop: region };
    let none = || None;
    let first = raw::lens::correction_for(&input, &raw::lens::Embedded::default(), &none, w, h, &o(pin.clone()));
    if first.is_some() || pin.is_some() {
        return first;
    }
    // automatic: lensfun with the looser crop rule
    let name = raw::lens::lensfun_name_loose("SIGMA", &id.model, id.lens.as_deref()?)?;
    raw::lens::correction_for(&input, &raw::lens::Embedded::default(), &none, w, h, &o(Some(format!("{}{name}", raw::lens::PIN_LENSFUN))))
}

/// Name of the profile [`geometry_correction`] would use (for the panel), without computing tables for the image.
pub fn geometry_source(path: &Path, key: &GeoKey) -> Option<String> {
    type Cache = std::collections::HashMap<(PathBuf, Option<String>), Option<String>>;
    static CACHE: std::sync::Mutex<Option<Cache>> = std::sync::Mutex::new(None);
    let k = (path.to_path_buf(), key.pin.clone());
    if let Some(hit) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&k).cloned()) {
        return hit;
    }
    if no_file_io_here() {
        // UI thread: LCP search, lensfun database and the file are read in the background; unknown until then
        static PENDING: std::sync::Mutex<Vec<(PathBuf, GeoKey)>> = std::sync::Mutex::new(Vec::new());
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((path.to_path_buf(), key.clone()));
        in_background(path.to_path_buf(), |p| {
            let keys: Vec<GeoKey> = {
                let mut q = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                let (mine, rest): (Vec<_>, Vec<_>) = q.drain(..).partition(|(x, _)| *x == p);
                *q = rest;
                mine.into_iter().map(|(_, k)| k).collect()
            };
            for k in keys {
                drop(geometry_source(&p, &k));
            }
        });
        return None;
    }
    let found = geometry_correction(path, &GeoKey { distortion: 100, vignette: 100, ca: true, ..key.clone() }, 64, 48).and_then(|c| c.geometry.as_ref().or(c.vignette.as_ref()).map(|p| p.source.clone()));
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(k, found.clone());
    found
}

/// Correct a base (counts of the whole image) for distortion and vignetting; the detail image of the sharpness slider
/// follows the geometry. Unchanged when no profile applies.
pub fn correct_base(path: &Path, key: &GeoKey, mut lin: crate::Linear) -> crate::Linear {
    let (w, h) = (lin.width, lin.height);
    let Some(c) = geometry_correction(path, key, w, h) else { return lin };
    let t = sysdirs::clock::Instant::now();
    // the card when it may and can (`geometry_gpu::Lens`), else the processor
    let stage = crate::geometry_gpu::Lens { correction: &c, grid: c.grid(crate::geometry_gpu::LENS_GRID_STEP) };
    let host = pools::HostImage { width: w as u32, height: h as u32, channels: 3, data: std::mem::take(&mut lin.data) };
    lin.data = pools::gpu_stage::run(&stage, &host).0.data;
    if let Some(d) = lin.detail.take() {
        let mut plane: Vec<f32> = d.l.iter().map(|&v| f32::from(v)).collect();
        if plane.len() == w * h {
            c.apply_plane(&mut plane, w, h);
            let l = plane.iter().map(|v| v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16).collect();
            lin.detail = Some(std::sync::Arc::new(crate::sharpness::SharpDetail { l, ..(*d).clone() }));
        } else {
            lin.detail = Some(d);
        }
    }
    eprintln!("lens profile on the Foveon base ({w}×{h}): {:.0?}", t.elapsed());
    lin
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dp2m() -> LensProfile {
        let mut rows = Vec::new();
        for (fn_, fds) in [(2.8f32, &[0.28f32, 0.35, 1.0][..]), (4.0, &[0.28, 1.0][..]), (8.0, &[0.35, 1.0][..])] {
            for &fd in fds {
                let k = [1.0 + f64::from(fn_) / 1000.0 + f64::from(fd) / 1e5, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
                rows.push(ProfileRow { fl: 30.0, fn_, fd, k });
            }
        }
        LensProfile { name: "Test".into(), rows }
    }

    #[test]
    fn selects_largest_fnumber_below_and_nearest_distance() {
        let p = dp2m();
        let c = select_profile(&p, &LensShot { id: "1004".into(), focal: 30.0, fnumber: 4.75683, distance: 0.0 });
        assert!((c[0] - (1.004 + 0.28 / 1e5)).abs() < 1e-9, "{}", c[0]);
        // f/8: smallest distance there 0.35
        let c = select_profile(&p, &LensShot { id: "1004".into(), focal: 30.0, fnumber: 11.0, distance: 0.0 });
        assert!((c[0] - (1.008 + 0.35 / 1e5)).abs() < 1e-9);
        // exact aperture
        let c = select_profile(&p, &LensShot { id: "1004".into(), focal: 30.0, fnumber: 2.8, distance: 0.5 });
        assert!((c[0] - (1.0028 + 1.0 / 1e5)).abs() < 1e-9);
    }

    #[test]
    fn interpolates_focal_length() {
        let mk = |fl: f32, v: f64| ProfileRow { fl, fn_: 4.0, fd: 1e12, k: [v, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0] };
        let p = LensProfile { name: "Zoom".into(), rows: vec![mk(10.0, 1.0), mk(20.0, 1.002)] };
        let c = select_profile(&p, &LensShot { id: "x".into(), focal: 12.5, fnumber: 4.0, distance: 0.0 });
        assert!((c[0] - 1.0005).abs() < 1e-7, "{}", c[0]);
    }

    #[test]
    fn manual_signs() {
        let c = manual_coeffs(0.5, -0.1);
        assert_eq!((c[0], c[2]), (1.0003, 0.9997));
        assert_eq!(manual_coeffs(0.0, 0.0)[0], 1.0);
    }

    #[test]
    fn sd_lens_names_from_props() {
        let props = |pairs: &[(&str, &str)]| x3f::PropList { pairs: pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
        assert_eq!(lens_from_props(&props(&[("LENSMODEL", "8010"), ("LENSFRANGE", "24 to 105")])).as_deref(), Some("SIGMA 24-105mm F4 DG OS HSM | A"));
        assert_eq!(lens_from_props(&props(&[("LENSMODEL", "8015"), ("LENSFRANGE", "24"), ("LENSARANGE", "1.4 to 16")])).as_deref(), Some("SIGMA 24mm F1.4 DG HSM | A"));
        // unknown ID: named from the ranges, which lensfun resolves
        assert_eq!(lens_from_props(&props(&[("LENSMODEL", "8123"), ("LENSFRANGE", "50 to 100"), ("LENSARANGE", "1.8 to 16")])).as_deref(), Some("SIGMA 50-100mm F1.8"));
        assert_eq!(lens_from_props(&props(&[("LENSFRANGE", "30"), ("LENSARANGE", "1.4 to 16")])).as_deref(), Some("SIGMA 30mm F1.4"));
        assert_eq!(lens_from_props(&props(&[("LENSMODEL", "FF00")])), None);
        assert!(interchangeable("SIGMA SD1 Merrill") && interchangeable("SIGMA sd Quattro H") && interchangeable("SIGMA SD15"));
        assert!(!interchangeable("SIGMA DP2 Merrill") && !interchangeable("SIGMA dp0 Quattro"));
    }

    /// With a real file (`GRAINEO_TEST_FOVEON_LENS=<X3F of an SD camera with a known lens>`, e.g. an sd Quattro with the
    /// 18-35mm F1.8 Art; skipped without it): the lens is recognised and a lensfun profile corrects distortion and
    /// vignetting of the base.
    #[test]
    fn real_file_gets_a_lens_profile() {
        let Some(p) = std::env::var_os("GRAINEO_TEST_FOVEON_LENS") else { return };
        let path = PathBuf::from(p);
        let id = foveon_lens(&path).expect("camera and lens");
        assert!(id.lens.is_some(), "{id:?}");
        let key = GeoKey { pin: None, distortion: 100, vignette: 100, ca: true };
        let c = geometry_correction(&path, &key, 600, 400).expect("profile");
        assert!(c.geometry.is_some() && c.vignette.is_some());
        assert!(geometry_source(&path, &key).is_some_and(|s| s.starts_with("lensfun")));
    }

    #[test]
    fn decodes_installed_profile() {
        // Only if SPP is installed (otherwise silently skipped)
        if let Some(p) = find_profile("1004") {
            assert_eq!(p.name, "SIGMA DP2 Merrill");
            assert_eq!(p.rows.len(), 27);
            assert_eq!(p.rows[0].fl, 30.0);
        }
    }
}
