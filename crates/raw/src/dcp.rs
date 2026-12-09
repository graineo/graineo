//! Camera profiles in the DNG Camera Profile format (`.dcp`), read at run time from where they are installed, and the
//! profile tables of the DNG specification 1.7 (chapter 6, "Camera Profiles"): HueSatMap and LookTable. Own code
//! following the public specification; no profile is shipped or copied (rule: such files are only read when installed
//! locally). Idea of checking that the LookTable really acts: greycard ("A DCP's look table").
//!
//! Order (specification): camera → XYZ D50 (ForwardMatrix or ColorMatrix) → linear ProPhoto RGB → HueSatMap (interpolated
//! between the two illuminants like the matrices) → exposure → LookTable → tone curve. Both tables work in HSV of linear
//! ProPhoto: hue shift in degrees, saturation and value as factors, trilinear lookup (hue wraps), the value axis
//! optionally read through the sRGB curve (`…Encoding` = 1). The ProfileToneCurve is not applied (our own tone curve
//! stays), as are DefaultBlackRender and the embed policy.

use std::path::{Path, PathBuf};

use crate::color::{self, Calibration, M3};

/// One HSV table (HueSatMap or LookTable).
#[derive(Debug, Clone, PartialEq)]
pub struct HsvTable {
    pub hues: usize,
    pub sats: usize,
    pub vals: usize,
    /// (hue shift in degrees, saturation factor, value factor) for v, h, s (s fastest)
    pub data: Vec<[f32; 3]>,
    /// value axis through the sRGB curve
    pub srgb_values: bool,
}

/// A camera profile (from a DCP file).
#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub name: String,
    pub camera: String,
    /// matrices per illuminant (sorted by colour temperature, warmest first)
    pub calibration: Vec<Calibration>,
    /// HueSatMap per illuminant, in the order of `calibration` (one entry when both illuminants share it)
    pub hue_sat: Vec<HsvTable>,
    pub look: Option<HsvTable>,
    /// BaselineExposureOffset in EV (held within ±10)
    pub baseline_offset: f32,
}

const ILLUMINANT1: u16 = 50778;
const ILLUMINANT2: u16 = 50779;
const COLOR_MATRIX1: u16 = 50721;
const COLOR_MATRIX2: u16 = 50722;
const FORWARD_MATRIX1: u16 = 50964;
const FORWARD_MATRIX2: u16 = 50965;
const UNIQUE_CAMERA_MODEL: u16 = 50708;
const PROFILE_NAME: u16 = 50936;
const HSM_DIMS: u16 = 50937;
const HSM_DATA1: u16 = 50938;
const HSM_DATA2: u16 = 50939;
const LOOK_DIMS: u16 = 50981;
const LOOK_DATA: u16 = 50982;
const HSM_ENCODING: u16 = 51107;
const LOOK_ENCODING: u16 = 51108;
const BASELINE_OFFSET: u16 = 51109;

/// Raw IFD entry: type, count, bytes of the value.
struct Entry {
    typ: u16,
    count: usize,
    bytes: Vec<u8>,
}

fn type_size(t: u16) -> usize {
    match t {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        _ => 0,
    }
}

impl Entry {
    fn numbers(&self, le: bool) -> Vec<f64> {
        let u16_ = |b: &[u8]| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) };
        let u32_ = |b: &[u8]| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) };
        let sz = type_size(self.typ);
        (0..self.count)
            .filter_map(|i| {
                let b = self.bytes.get(i * sz..(i + 1) * sz)?;
                Some(match self.typ {
                    1 | 7 => b[0] as f64,
                    6 => b[0] as i8 as f64,
                    3 => u16_(b) as f64,
                    8 => u16_(b) as i16 as f64,
                    4 => u32_(b) as f64,
                    9 => u32_(b) as i32 as f64,
                    11 => f32::from_bits(u32_(b)) as f64,
                    5 | 10 => {
                        let (n, d) = (u32_(&b[0..4]), u32_(&b[4..8]));
                        let (n, d) = if self.typ == 10 { (n as i32 as f64, d as i32 as f64) } else { (n as f64, d as f64) };
                        if d == 0.0 {
                            return None;
                        }
                        n / d
                    }
                    12 => {
                        let a: [u8; 8] = b.try_into().ok()?;
                        if le { f64::from_le_bytes(a) } else { f64::from_be_bytes(a) }
                    }
                    _ => return None,
                })
            })
            .collect()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).trim_end_matches('\0').trim().to_string()
    }
}

/// Reads the first IFD of a DCP (or TIFF/DNG) file into tag → entry.
fn read_ifd(b: &[u8]) -> Option<(bool, std::collections::HashMap<u16, Entry>)> {
    let le = match b.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_ = |o: usize| b.get(o..o + 2).map(|x| if le { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) });
    let u32_ = |o: usize| b.get(o..o + 4).map(|x| if le { u32::from_le_bytes([x[0], x[1], x[2], x[3]]) } else { u32::from_be_bytes([x[0], x[1], x[2], x[3]]) });
    // DCP: magic 0x4352 ("RC"), TIFF/DNG: 42
    let magic = u16_(2)?;
    if magic != 0x4352 && magic != 42 {
        return None;
    }
    let ifd = u32_(4)? as usize;
    let n = u16_(ifd)? as usize;
    let mut map = std::collections::HashMap::new();
    for i in 0..n.min(4096) {
        let e = ifd + 2 + 12 * i;
        let (tag, typ, count) = (u16_(e)?, u16_(e + 2)?, u32_(e + 4)? as usize);
        let len = type_size(typ).checked_mul(count)?;
        if len == 0 || len > 64 << 20 {
            continue;
        }
        let bytes = if len <= 4 { b.get(e + 8..e + 8 + len)?.to_vec() } else { b.get(u32_(e + 8)? as usize..)?.get(..len)?.to_vec() };
        map.insert(tag, Entry { typ, count, bytes });
    }
    Some((le, map))
}

fn matrix3(v: &[f64]) -> Option<M3> {
    if v.len() < 9 || v.iter().take(9).any(|x| !x.is_finite()) {
        return None;
    }
    Some([[v[0] as f32, v[1] as f32, v[2] as f32], [v[3] as f32, v[4] as f32, v[5] as f32], [v[6] as f32, v[7] as f32, v[8] as f32]])
}

fn table(dims: &[f64], data: &[f64], srgb: bool) -> Option<HsvTable> {
    let (h, s, v) = (*dims.first()? as usize, *dims.get(1)? as usize, *dims.get(2).unwrap_or(&1.0) as usize);
    // a saturation axis needs two nodes; zero nodes on any axis is no table
    if h == 0 || s < 2 || v == 0 || h > 4096 || s > 4096 || v > 4096 || h.checked_mul(s).and_then(|n| n.checked_mul(v)).and_then(|n| n.checked_mul(3)) != Some(data.len()) {
        return None;
    }
    if data.iter().any(|x| !x.is_finite()) {
        return None;
    }
    let data = data.chunks_exact(3).map(|c| [c[0] as f32, c[1] as f32, c[2] as f32]).collect();
    Some(HsvTable { hues: h, sats: s, vals: v, data, srgb_values: srgb })
}

impl Profile {
    /// Reads a DCP file. None: not a profile, or without colour matrix.
    /// Only regular files up to [`MAX_FILE_BYTES`] are read (no devices, pipes or endless streams).
    pub fn load(path: &Path) -> Option<Profile> {
        Self::parse(&read_bounded(path)?)
    }

    pub fn parse(b: &[u8]) -> Option<Profile> {
        let (le, t) = read_ifd(b)?;
        let num = |tag| t.get(&tag).map(|e| e.numbers(le)).unwrap_or_default();
        let ill = |tag| num(tag).first().map(|v| *v as u16);
        let k1 = ill(ILLUMINANT1).and_then(color::kelvin_illuminant).unwrap_or(6504.0);
        let k2 = ill(ILLUMINANT2).and_then(color::kelvin_illuminant);
        let c1 = matrix3(&num(COLOR_MATRIX1))?;
        let mut cal = vec![(Calibration { kelvin: k1, color: c1, forward: matrix3(&num(FORWARD_MATRIX1)) }, HSM_DATA1)];
        if let (Some(k2), Some(c2)) = (k2, matrix3(&num(COLOR_MATRIX2))) {
            cal.push((Calibration { kelvin: k2, color: c2, forward: matrix3(&num(FORWARD_MATRIX2)) }, HSM_DATA2));
        }
        cal.sort_by(|a, b| a.0.kelvin.total_cmp(&b.0.kelvin));
        let hsm_srgb = num(HSM_ENCODING).first() == Some(&1.0);
        let dims = num(HSM_DIMS);
        let mut hue_sat: Vec<HsvTable> = cal.iter().filter_map(|(_, tag)| table(&dims, &num(*tag), hsm_srgb)).collect();
        // a map that does not read (or only one of two) is dropped whole: the matrices still render
        if hue_sat.len() != cal.len() {
            hue_sat.clear();
            if let Some(m) = table(&dims, &num(HSM_DATA1), hsm_srgb) {
                hue_sat.push(m);
            }
        }
        let look = table(&num(LOOK_DIMS), &num(LOOK_DATA), num(LOOK_ENCODING).first() == Some(&1.0));
        let offset = num(BASELINE_OFFSET).first().copied().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-10.0, 10.0) as f32;
        Some(Profile {
            name: t.get(&PROFILE_NAME).map(|e| e.text()).unwrap_or_default(),
            camera: t.get(&UNIQUE_CAMERA_MODEL).map(|e| e.text()).unwrap_or_default(),
            calibration: cal.into_iter().map(|(c, _)| c).collect(),
            hue_sat,
            look,
            baseline_offset: offset,
        })
    }

    /// HueSatMap for the weight `w` of the warmer illuminant ([`color::Color::weight`]).
    pub fn hue_sat_for(&self, w: f32) -> Option<HsvTable> {
        match self.hue_sat.as_slice() {
            [] => None,
            [m] => Some(m.clone()),
            [a, b, ..] => {
                let w = w.clamp(0.0, 1.0);
                let mut m = a.clone();
                for (o, (x, y)) in m.data.iter_mut().zip(a.data.iter().zip(&b.data)) {
                    *o = std::array::from_fn(|c| w * x[c] + (1.0 - w) * y[c]);
                }
                Some(m)
            }
        }
    }
}

/// Largest camera profile file read (real DCPs are well below 2 MB).
pub const MAX_FILE_BYTES: u64 = 8 << 20;

/// Reads a regular file of at most [`MAX_FILE_BYTES`]; None for anything else.
fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut b = Vec::with_capacity(meta.len() as usize);
    f.take(MAX_FILE_BYTES + 1).read_to_end(&mut b).ok()?;
    (b.len() as u64 <= MAX_FILE_BYTES).then_some(b)
}

/// The value stored in the settings (`cameraProfile`) for an installed profile: its file name only. It is resolved
/// against the profile folders on use ([`resolve`]), so settings from foreign sidecars or presets never name a path.
pub fn reference(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A stored reference as a plain `.dcp` file name, or None when it is not acceptable. Older settings stored the full
/// path: such a path is understood only when it lies inside one of the known profile `folders` (then its file
/// name counts); any other path (foreign, relative, UNC, with `..`) is rejected.
fn reference_name(stored: &str, folders: &[PathBuf]) -> Option<String> {
    let stored = stored.trim();
    let name = if stored.contains(['/', '\\']) {
        let p = Path::new(stored);
        let plain = p.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::RootDir | std::path::Component::Prefix(_)));
        if !p.is_absolute() || !plain || stored.starts_with("\\\\") || stored.starts_with("//") || !folders.iter().any(|d| p.starts_with(d)) {
            return None;
        }
        reference(p)
    } else {
        stored.to_string()
    };
    let ok = !name.is_empty() && !name.contains(['/', '\\', ':', '\0']) && name != ".." && is_dcp(Path::new(&name));
    ok.then_some(name)
}

/// The installed profile a stored reference names (see [`reference`]): searched by file name in the profile folders,
/// own folder first. None: not a valid reference or no such profile installed.
pub fn resolve(stored: &str) -> Option<PathBuf> {
    let folders: Vec<PathBuf> = profile_folders().into_iter().map(|(d, _)| d).collect();
    resolve_in(stored, &folders)
}

fn resolve_in(stored: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    let name = reference_name(stored, folders)?;
    folders.iter().flat_map(|d| dcp_files(d)).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == name))
}

/// Name of graineo's own folder of camera profiles inside its data folder (copies the user added).
pub const OWN_FOLDER: &str = "camera-profiles";

/// graineo's own folder of camera profiles: `<app data>/graineo/camera-profiles` (macOS `~/Library/Application
/// Support`, Windows `%APPDATA%`, Linux `~/.local/share`); test runs: `GRAINEO_DATA_DIR/camera-profiles`, a cargo test
/// program its own temp folder. May not exist yet.
pub fn own_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("GRAINEO_DATA_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(d).join(OWN_FOLDER));
    }
    if let Some(d) = sysdirs::test_program_dir() {
        return Some(d.join(OWN_FOLDER));
    }
    sysdirs::app_data_dir().map(|d| d.join(sysdirs::APP).join(OWN_FOLDER))
}

/// Where a folder of profiles comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// graineo's own folder ([`own_dir`]): any file name
    Own,
    /// Adobe's folders (DNG Converter, Camera Raw), read only
    Adobe,
    /// RawTherapee's `dcpprofiles` (Linux), read only
    RawTherapee,
}

/// Folders searched for camera profiles (recursively), own folder first. Foreign folders are only read.
pub fn profile_folders() -> Vec<(PathBuf, Source)> {
    let mut v: Vec<(PathBuf, Source)> = own_dir().into_iter().map(|d| (d, Source::Own)).collect();
    if cfg!(any(target_os = "macos", windows)) {
        for base in [sysdirs::system_data_dir(), sysdirs::app_data_dir()].into_iter().flatten() {
            v.push((base.join("Adobe/CameraRaw/CameraProfiles"), Source::Adobe));
        }
    }
    if cfg!(target_os = "linux") {
        // RawTherapee: the bundled profiles of the installation and the user's own (`<config>/RawTherapee/dcpprofiles`)
        for d in ["/usr/share/rawtherapee/dcpprofiles", "/usr/local/share/rawtherapee/dcpprofiles"] {
            v.push((PathBuf::from(d), Source::RawTherapee));
        }
        let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| sysdirs::home().map(|h| h.join(".config")));
        // RawTherapee scans `<data>/dcpprofiles` and `<rtdir>/dcpprofiles` (rtdir = `$XDG_CONFIG_HOME/RawTherapee`),
        // recursively; the Flatpak keeps its config under `~/.var/app/com.rawtherapee.RawTherapee/config`
        if let Some(c) = config {
            v.push((c.join("RawTherapee/dcpprofiles"), Source::RawTherapee));
        }
        if let Some(h) = sysdirs::home() {
            v.push((h.join(".var/app/com.rawtherapee.RawTherapee/config/RawTherapee/dcpprofiles"), Source::RawTherapee));
        }
    }
    v
}

fn is_dcp(p: &Path) -> bool {
    p.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("dcp"))
}

/// All `.dcp` files below `dir` (recursively, sorted).
fn dcp_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if is_dcp(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Display name of a profile: its ProfileName, else the file name (RawTherapee's profiles often carry none).
fn display_name(pr: &Profile, path: &Path) -> String {
    if pr.name.trim().is_empty() {
        path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string()
    } else {
        pr.name.clone()
    }
}

/// Installed profiles for a camera (`UniqueCameraModel` as in the profile, e.g. "Canon EOS R6"): (name, path), sorted.
/// Adobe and RawTherapee name their files after the camera, so only those files are read; own copies are all read.
pub fn installed_for(camera: &str) -> Vec<(String, PathBuf)> {
    let lower = camera.to_lowercase();
    let mut out = Vec::new();
    for (dir, source) in profile_folders() {
        for p in dcp_files(&dir) {
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if source != Source::Own && !stem.to_lowercase().starts_with(&lower) {
                continue;
            }
            if let Some(pr) = Profile::load(&p).filter(|pr| pr.camera.trim().eq_ignore_ascii_case(camera.trim())) {
                out.push((display_name(&pr, &p), p));
            }
        }
    }
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0 && std::fs::read(&a.1).ok() == std::fs::read(&b.1).ok());
    out
}

/// Profiles for a photo from its EXIF maker and model: tries "maker model" (Adobe's form, e.g. "Canon EOS R6"), then
/// the model alone (e.g. "X-T3" when the profile says so), then the maker in title case ("FUJIFILM" → "Fujifilm X-T3").
pub fn for_camera(maker: &str, model: &str) -> Vec<(String, PathBuf)> {
    let maker = maker.trim();
    let model = model.trim();
    let title: String = maker.chars().enumerate().map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }).collect();
    let mut tries = Vec::new();
    if !maker.is_empty() && !model.to_lowercase().starts_with(&maker.to_lowercase()) {
        tries.push(format!("{maker} {model}"));
        tries.push(format!("{title} {model}"));
    }
    tries.push(model.to_string());
    tries.dedup();
    tries.iter().map(|c| installed_for(c)).find(|v| !v.is_empty()).unwrap_or_default()
}

/// [`for_camera`] kept per camera until [`refresh`] (the profile browser asks every frame).
pub fn for_camera_cached(maker: &str, model: &str) -> Vec<(String, PathBuf)> {
    let key = format!("{maker}\u{1f}{model}");
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.entry(key).or_insert_with(|| for_camera(maker, model)).clone()
}

/// Forgets the cached lists (after the own folder changed).
pub fn refresh() {
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

static CACHE: std::sync::Mutex<std::collections::BTreeMap<String, Vec<(String, PathBuf)>>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// A profile in graineo's own folder.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnProfile {
    pub path: PathBuf,
    pub name: String,
    /// UniqueCameraModel
    pub camera: String,
}

/// The readable profiles in graineo's own folder, sorted by camera and name.
pub fn own_profiles() -> Vec<OwnProfile> {
    let Some(dir) = own_dir() else { return Vec::new() };
    let mut v: Vec<OwnProfile> = dcp_files(&dir)
        .into_iter()
        .filter_map(|p| Profile::load(&p).map(|pr| OwnProfile { name: display_name(&pr, &p), camera: pr.camera, path: p }))
        .collect();
    v.sort_by(|a, b| (a.camera.to_lowercase(), a.name.to_lowercase()).cmp(&(b.camera.to_lowercase(), b.name.to_lowercase())));
    v
}

/// Result of adding a file to the own folder.
#[derive(Debug, Clone, PartialEq)]
pub enum Added {
    /// copied: the new profile
    New(OwnProfile),
    /// the same bytes are already in the own folder: that profile
    Duplicate(OwnProfile),
}

/// Copies a camera profile into graineo's own folder after checking that it reads as a DCP with a camera model.
/// The source is only read. A file with the same content already there is reported, not copied again; a different
/// file of the same name gets a free name (" 2", " 3" …). Err: why the file is not usable.
pub fn add_own(src: &Path) -> Result<Added, String> {
    let bytes = std::fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let pr = Profile::parse(&bytes).ok_or_else(|| "not a readable camera profile (DCP)".to_string())?;
    if pr.camera.trim().is_empty() {
        return Err("camera profile without camera model".into());
    }
    let dir = own_dir().ok_or("no data folder")?;
    if let Some(same) = own_profiles().into_iter().find(|o| std::fs::read(&o.path).ok().as_deref() == Some(bytes.as_slice())) {
        return Ok(Added::Duplicate(same));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = src.file_stem().and_then(|s| s.to_str()).filter(|s| !s.trim().is_empty()).unwrap_or("profile");
    let mut target = dir.join(format!("{stem}.dcp"));
    let mut n = 2;
    while target.exists() {
        target = dir.join(format!("{stem} {n}.dcp"));
        n += 1;
    }
    let tmp = target.with_extension("dcp.part");
    std::fs::write(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, &target)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    refresh();
    Ok(Added::New(OwnProfile { name: display_name(&pr, &target), camera: pr.camera, path: target }))
}

/// Is `path` inside graineo's own folder (only those copies may be removed by the app)?
pub fn is_own(path: &Path) -> bool {
    own_dir().is_some_and(|d| path.starts_with(&d))
}

/// A minimal, synthetic DCP (identity ColorMatrix1 under D65, a flat HueSatMap shifting every hue by `hue_shift`
/// degrees): for tests and the QA command `graineo-dev dcp-make`; never derived from a real profile.
pub fn synthetic(camera: &str, name: &str, hue_shift: f32) -> Vec<u8> {
    let srat = |v: &[i32]| v.iter().flat_map(|x| [x.to_le_bytes(), 10000i32.to_le_bytes()].concat()).collect::<Vec<u8>>();
    let ascii = |t: &str| {
        let mut b = t.as_bytes().to_vec();
        b.push(0);
        b
    };
    let cam = ascii(camera);
    let pname = ascii(name);
    let entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
        (UNIQUE_CAMERA_MODEL, 2, cam.len() as u32, cam),
        (COLOR_MATRIX1, 10, 9, srat(&[10000, 0, 0, 0, 10000, 0, 0, 0, 10000])),
        (ILLUMINANT1, 3, 1, 21u16.to_le_bytes().to_vec()),
        (PROFILE_NAME, 2, pname.len() as u32, pname),
        (HSM_DIMS, 4, 3, [2u32, 2, 1].iter().flat_map(|v| v.to_le_bytes()).collect()),
        (HSM_DATA1, 11, 12, [[hue_shift, 1.0, 1.0]; 4].iter().flatten().flat_map(|v| v.to_le_bytes()).collect()),
    ];
    let mut b = b"IIRC".to_vec();
    b.extend(8u32.to_le_bytes());
    let n = entries.len();
    b.extend((n as u16).to_le_bytes());
    let mut data_off = 8 + 2 + 12 * n + 4;
    let mut tail: Vec<u8> = Vec::new();
    for (tag, typ, count, bytes) in &entries {
        b.extend(tag.to_le_bytes());
        b.extend(typ.to_le_bytes());
        b.extend(count.to_le_bytes());
        if bytes.len() <= 4 {
            let mut v = bytes.clone();
            v.resize(4, 0);
            b.extend(v);
        } else {
            b.extend((data_off as u32).to_le_bytes());
            data_off += bytes.len();
            tail.extend(bytes);
        }
    }
    b.extend(0u32.to_le_bytes());
    b.extend(tail);
    b
}

/// Linear ProPhoto RGB (D50) ↔ XYZ D50.
pub fn prophoto_to_xyz_d50() -> M3 {
    color::rgb_to_xyz([0.7347, 0.2653], [0.1596, 0.8404], [0.0366, 0.0001], color::D50_XY)
}

#[inline]
fn rgb_to_hsv(c: [f32; 3]) -> [f32; 3] {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let d = mx - mn;
    if mx <= 0.0 || d <= 0.0 {
        return [0.0, 0.0, mx];
    }
    let s = d / mx;
    let h = if mx == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if mx == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    [h, s, mx]
}

#[inline]
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(6.0);
    let i = (h.floor() as i32).clamp(0, 5);
    let f = h - i as f32;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

impl HsvTable {
    /// Trilinear lookup at hue `h` (0…6), saturation `s` (0…1) and value coordinate `v` (0…1, already encoded if the
    /// table asks for it); hue wraps, the other axes are held at their ends.
    #[inline]
    fn lookup(&self, h: f32, s: f32, v: f32) -> [f32; 3] {
        let hf = h * self.hues as f32 / 6.0;
        let h0 = (hf.floor() as isize).rem_euclid(self.hues as isize) as usize;
        let h1 = (h0 + 1) % self.hues;
        let fh = hf - hf.floor();
        let sf = (s.clamp(0.0, 1.0)) * (self.sats - 1) as f32;
        let s0 = (sf.floor() as usize).min(self.sats - 2);
        let fs = sf - s0 as f32;
        let (v0, v1, fv) = if self.vals > 1 {
            let vf = v.clamp(0.0, 1.0) * (self.vals - 1) as f32;
            let v0 = (vf.floor() as usize).min(self.vals - 2);
            (v0, v0 + 1, vf - v0 as f32)
        } else {
            (0, 0, 0.0)
        };
        let at = |vi: usize, hi: usize, si: usize| self.data[(vi * self.hues + hi) * self.sats + si];
        let mut o = [0f32; 3];
        for (vi, wv) in [(v0, 1.0 - fv), (v1, fv)] {
            if wv == 0.0 {
                continue;
            }
            for (hi, wh) in [(h0, 1.0 - fh), (h1, fh)] {
                for (si, ws) in [(s0, 1.0 - fs), (s0 + 1, fs)] {
                    let w = wv * wh * ws;
                    let e = at(vi, hi, si);
                    o[0] += w * e[0];
                    o[1] += w * e[1];
                    o[2] += w * e[2];
                }
            }
        }
        o
    }

    /// Applies the table to linear ProPhoto `c`. `read_scale`: factor on the value for the lookup only (the reading
    /// point of the LookTable lies at the profile's exposure, not the user's); the result keeps the pixel's own scale.
    /// Saturation is held at 1 where the table raises it (specification), lowering always lowers; values over 1 survive.
    #[inline]
    pub fn apply(&self, c: [f32; 3], read_scale: f32) -> [f32; 3] {
        let [h, s, v] = rgb_to_hsv(c);
        if v <= 0.0 {
            return c;
        }
        let vr = (v * read_scale).clamp(0.0, 1.0);
        let vc = if self.srgb_values { crate::srgb_oetf(vr) } else { vr };
        let [dh, ds, dv] = self.lookup(h, s, vc);
        let h2 = h + dh * (6.0 / 360.0);
        let s2 = if ds > 1.0 { (s * ds).min(s.max(1.0)) } else { s * ds.max(0.0) };
        hsv_to_rgb(h2, s2, v * dv.max(0.0))
    }
}

/// Stage of a profile in the working space of a development: converts working space ↔ linear ProPhoto and applies the
/// HueSatMap and the LookTable.
#[derive(Debug, Clone)]
pub struct Stage {
    ws_to_pp: M3,
    pp_to_ws: M3,
    hue_sat: Option<HsvTable>,
    look: Option<HsvTable>,
    /// value factor for reading the LookTable (2^(BaselineExposureOffset − user exposure))
    look_read: f32,
}

impl Stage {
    /// `ws_to_xyz_d65`: working space (linear, D65 white) → XYZ; `weight` of the warmer illuminant; `user_ev`: the
    /// user's exposure, left out of the LookTable's reading point; `with_look`: false = HueSatMap only.
    pub fn new(p: &Profile, ws_to_xyz_d65: &M3, weight: f32, user_ev: f32, with_look: bool) -> Option<Stage> {
        let ad = color::bradford(color::xy_to_xyz(color::D65_XY), color::xy_to_xyz(color::D50_XY));
        let ws_to_pp = color::mul(&color::inv(&prophoto_to_xyz_d50())?, &color::mul(&ad, ws_to_xyz_d65));
        let pp_to_ws = color::inv(&ws_to_pp)?;
        let hue_sat = p.hue_sat_for(weight);
        let look = if with_look { p.look.clone() } else { None };
        if hue_sat.is_none() && look.is_none() {
            return None;
        }
        Some(Stage { ws_to_pp, pp_to_ws, hue_sat, look, look_read: (p.baseline_offset - user_ev).clamp(-20.0, 20.0).exp2() })
    }

    #[inline]
    pub fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        let mut c = color::mulv(&self.ws_to_pp, v);
        if !c.iter().all(|x| x.is_finite()) {
            return v;
        }
        if let Some(m) = &self.hue_sat {
            c = m.apply(c, 1.0);
        }
        if let Some(l) = &self.look {
            c = l.apply(c, self.look_read);
        }
        color::mulv(&self.pp_to_ws, c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_resolve_only_inside_profile_folders() {
        let base = std::env::temp_dir().join(format!("graineo-dcp-ref-{}", std::process::id()));
        let own = base.join("own");
        let adobe = base.join("adobe/Canon EOS R6");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&adobe).unwrap();
        let outside = base.join("outside.dcp");
        std::fs::write(&outside, synthetic("Cam", "x", 0.0)).unwrap();
        let a = adobe.join("Canon EOS R6 Adobe Standard.dcp");
        std::fs::write(&a, synthetic("Canon EOS R6", "Adobe Standard", 0.0)).unwrap();
        let folders = vec![own.clone(), base.join("adobe")];
        assert_eq!(reference(&a), "Canon EOS R6 Adobe Standard.dcp");
        // the stored file name and an old full path inside a profile folder both resolve
        assert_eq!(resolve_in("Canon EOS R6 Adobe Standard.dcp", &folders), Some(a.clone()));
        assert_eq!(resolve_in(&a.to_string_lossy(), &folders), Some(a.clone()));
        // foreign, relative, traversing, UNC and device paths are rejected
        for bad in [
            outside.to_string_lossy().into_owned(),
            format!("{}/../outside.dcp", own.display()),
            "../outside.dcp".into(),
            "\\\\attacker.example\\share\\x.dcp".into(),
            "//attacker.example/share/x.dcp".into(),
            "C:\\x.dcp".into(),
            "/dev/zero".into(),
            "outside".into(),
            "".into(),
        ] {
            assert_eq!(resolve_in(&bad, &folders), None, "{bad}");
        }
        // only regular files, only up to the size limit
        assert!(Profile::load(Path::new("/dev/zero")).is_none());
        let big = base.join("big.dcp");
        std::fs::write(&big, vec![0u8; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert!(read_bounded(&big).is_none());
        assert!(read_bounded(&base).is_none());
        assert!(Profile::load(&a).is_some());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn identity(h: usize, s: usize, v: usize) -> HsvTable {
        HsvTable { hues: h, sats: s, vals: v, data: vec![[0.0, 1.0, 1.0]; h * s * v], srgb_values: true }
    }

    #[test]
    fn identity_table_leaves_colours() {
        let t = identity(90, 16, 16);
        for c in [[0.2f32, 0.5, 0.1], [0.9, 0.1, 0.3], [0.05, 0.05, 0.4], [1.5, 0.7, 0.2]] {
            let o = t.apply(c, 1.0);
            for k in 0..3 {
                assert!((o[k] - c[k]).abs() < 1e-5, "{c:?} → {o:?}");
            }
        }
    }

    #[test]
    fn hue_shift_and_value_scale_act() {
        let mut t = identity(6, 2, 1);
        for e in t.data.iter_mut() {
            *e = [60.0, 1.0, 0.5];
        }
        // red + 60° = yellow, half the value
        let o = t.apply([0.8, 0.0, 0.0], 1.0);
        assert!((o[0] - 0.4).abs() < 1e-5 && (o[1] - 0.4).abs() < 1e-5 && o[2].abs() < 1e-5, "{o:?}");
    }

    #[test]
    fn look_table_reads_value_axis() {
        // value axis: dark half untouched, bright half desaturated
        let mut t = identity(6, 2, 2);
        for h in 0..6 {
            for s in 0..2 {
                t.data[(6 + h) * 2 + s] = [0.0, 0.5, 1.0];
            }
        }
        t.srgb_values = false;
        let dark = t.apply([0.1, 0.05, 0.05], 1.0);
        let bright = t.apply([0.1, 0.05, 0.05], 10.0);
        let sat = |c: [f32; 3]| (c[0] - c[1].min(c[2])) / c[0];
        assert!(sat(bright) < sat(dark), "{dark:?} {bright:?}");
        // the reading scale does not change the pixel's own brightness
        assert!((bright[0] - 0.1).abs() < 1e-5);
    }

    #[test]
    fn parses_a_minimal_dcp() {
        // little-endian "IIRC" file with ColorMatrix1, illuminant and a 2×2×1 HueSatMap
        let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new();
        let srat = |v: &[i32]| v.iter().flat_map(|x| [x.to_le_bytes(), 10000i32.to_le_bytes()].concat()).collect::<Vec<u8>>();
        entries.push((ILLUMINANT1, 3, 1, 21u16.to_le_bytes().to_vec()));
        entries.push((COLOR_MATRIX1, 10, 9, srat(&[10000, 0, 0, 0, 10000, 0, 0, 0, 10000])));
        entries.push((HSM_DIMS, 4, 3, [2u32, 2, 1].iter().flat_map(|v| v.to_le_bytes()).collect()));
        entries.push((HSM_DATA1, 11, 12, [[5.0f32, 1.0, 1.0]; 4].iter().flatten().flat_map(|v| v.to_le_bytes()).collect()));
        entries.push((PROFILE_NAME, 2, 5, b"Test\0".to_vec()));
        let mut b = b"IIRC".to_vec();
        b.extend(8u32.to_le_bytes());
        let n = entries.len();
        b.extend((n as u16).to_le_bytes());
        let mut data_off = 8 + 2 + 12 * n + 4;
        let mut tail: Vec<u8> = Vec::new();
        for (tag, typ, count, bytes) in &entries {
            b.extend(tag.to_le_bytes());
            b.extend(typ.to_le_bytes());
            b.extend(count.to_le_bytes());
            if bytes.len() <= 4 {
                let mut v = bytes.clone();
                v.resize(4, 0);
                b.extend(v);
            } else {
                b.extend((data_off as u32).to_le_bytes());
                data_off += bytes.len();
                tail.extend(bytes);
            }
        }
        b.extend(0u32.to_le_bytes());
        b.extend(tail);
        let p = Profile::parse(&b).expect("parse");
        assert_eq!(p.name, "Test");
        assert_eq!(p.calibration.len(), 1);
        assert_eq!(p.hue_sat.len(), 1);
        assert_eq!(p.hue_sat[0].data[0], [5.0, 1.0, 1.0]);
        assert!(p.look.is_none());
    }

    #[test]
    fn synthetic_profile_reads_back() {
        let p = Profile::parse(&synthetic("Test Cam X1", "Test Warm", 5.0)).expect("parse");
        assert_eq!(p.camera, "Test Cam X1");
        assert_eq!(p.name, "Test Warm");
        assert_eq!(p.hue_sat[0].data[0], [5.0, 1.0, 1.0]);
    }

    #[test]
    fn own_folder_add_list_duplicate() {
        // cargo test programs get their own temp data folder (sysdirs::test_program_dir); use a unique camera
        let cam = format!("Synthetic Cam {}", std::process::id());
        let dir = std::env::temp_dir().join(format!("graineo-dcp-src-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("My Profile.dcp");
        std::fs::write(&src, synthetic(&cam, "Mine", 3.0)).unwrap();
        let Added::New(a) = add_own(&src).unwrap() else { panic!("expected new") };
        assert!(is_own(&a.path));
        assert_eq!(a.camera, cam);
        assert!(matches!(add_own(&src).unwrap(), Added::Duplicate(_)));
        // same name, other content: a free name
        std::fs::write(&src, synthetic(&cam, "Mine 2", 4.0)).unwrap();
        let Added::New(b) = add_own(&src).unwrap() else { panic!("expected new") };
        assert_ne!(a.path, b.path);
        assert_eq!(installed_for(&cam).len(), 2);
        assert!(own_profiles().iter().any(|o| o.name == "Mine"));
        let bad = dir.join("bad.dcp");
        std::fs::write(&bad, b"nope").unwrap();
        assert!(add_own(&bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&a.path);
        let _ = std::fs::remove_file(&b.path);
    }
}
