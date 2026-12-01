//! Printer profiles (ICC) and soft proof. The page is converted from its RGB space into the printer's RGB space with a
//! chosen rendering intent (perceptual or relative colorimetric, optionally with black point compensation); the print
//! file then carries the printer profile, so the driver must not convert again ("application managed").
//!
//! The conversion is a 3D table over the page's encoded RGB ([`Lut`], 33 nodes per axis, trilinear), computed once per
//! choice with moxcms (BSD-3/Apache-2.0). Black point compensation follows the usual definition (the page's black
//! maps to the printer's black, white stays): with a page space whose black is 0 it is a linear scaling of the page's
//! linear RGB towards white by the printer's black luminance, applied before the profile conversion.
//!
//! The soft proof shows on screen what the printer can reproduce: page → printer → screen (sRGB), with the paper's
//! white and black (absolute colorimetric with the profile's media white, [`proof_for`]) when asked, and marks colours
//! that the round trip through the printer moves by more than [`GAMUT_DE`] (CIELAB ΔE 1976) as outside the printable
//! range.

use std::path::{Path, PathBuf};

use moxcms::{DataColorSpace, Layout as PixelLayout, ProfileClass, RenderingIntent, TransformOptions};
pub use moxcms::ColorProfile;

use crate::template::Intent;

/// Nodes per axis of the conversion table.
pub const NODES: usize = 33;
/// A colour moved by more than this (ΔE 1976) is outside the printable range.
pub const GAMUT_DE: f32 = 6.0;

/// A printer profile read from a file.
#[derive(Clone)]
pub struct PrinterProfile {
    pub path: PathBuf,
    /// description from the profile (else the file name)
    pub name: String,
    pub bytes: Vec<u8>,
    profile: ColorProfile,
}

impl std::fmt::Debug for PrinterProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrinterProfile").field("path", &self.path).field("name", &self.name).finish()
    }
}

impl PrinterProfile {
    /// Read an RGB profile (a printer profile or any other RGB output profile).
    pub fn load(path: &Path) -> Result<PrinterProfile, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut p = Self::from_bytes(&bytes, path)?;
        p.bytes = bytes;
        Ok(p)
    }

    fn from_bytes(bytes: &[u8], path: &Path) -> Result<PrinterProfile, String> {
        let profile = ColorProfile::new_from_slice(bytes).map_err(|e| format!("ICC: {e}"))?;
        if profile.color_space != DataColorSpace::Rgb {
            return Err("not an RGB profile".into());
        }
        let name = description(bytes).unwrap_or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        Ok(PrinterProfile { path: path.to_path_buf(), name, bytes: bytes.to_vec(), profile })
    }

    /// Is it a profile of a printer (device class "prtr")?
    pub fn is_printer(&self) -> bool {
        self.profile.profile_class == ProfileClass::OutputDevice
    }
}

/// The folders with the system's and the user's colour profiles.
pub fn profile_folders() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(target_os = "macos") {
        v.push(PathBuf::from("/Library/ColorSync/Profiles"));
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(h).join("Library/ColorSync/Profiles"));
        }
    } else if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        v.push(root.join("System32").join("spool").join("drivers").join("color"));
    } else {
        v.push(PathBuf::from("/usr/share/color/icc"));
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(h).join(".local/share/icc"));
        }
    }
    v
}

/// Folders holding the printer drivers' own profiles, searched more deeply ([`driver_profile_files`]): on the Mac the
/// driver packages under `/Library/Printers` (`…/ICCProfiles/*.profiles/Contents/Resources/*.icc`). Windows keeps them
/// in `spool/drivers/color` already ([`profile_folders`]).
pub fn driver_folders() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") { vec![PathBuf::from("/Library/Printers")] } else { Vec::new() }
}

/// How deep [`driver_profile_files`] descends below a driver folder.
pub const DRIVER_DEPTH: usize = 9;

/// The `.icc`/`.icm` files below `root` (at most `depth` folders deep, symbolic links not followed). Below a folder
/// named `ICCProfiles` everything is taken; elsewhere only folders are walked (drivers, filters and their resources
/// hold no profiles worth reading), so the walk stays small.
pub fn driver_profile_files(root: &Path, depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(root, depth, false, &mut out);
    out.sort();
    out
}

fn walk(dir: &Path, depth: usize, inside: bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(t) = e.file_type() else { continue };
        let p = e.path();
        if t.is_symlink() {
            continue;
        }
        if t.is_dir() {
            if depth > 0 {
                let here = inside || p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("ICCProfiles"));
                walk(&p, depth - 1, here, out);
            }
        } else if inside && is_icc(&p) {
            out.push(p);
        }
    }
}

fn is_icc(p: &Path) -> bool {
    p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("icc") || x.eq_ignore_ascii_case("icm"))
}

/// The printer model of a profile: what its description names before a paper word ("EPSON XP-8500 Premium Glossy" →
/// "EPSON XP-8500"), else the name of the driver's `*.profiles` bundle it lies in (`EP1906ND1.profiles` →
/// "EP1906ND1"). `None`: no model recognised.
pub fn model_of(path: &Path, name: &str) -> Option<String> {
    // the description names the model readably ("EPSON XP-8500 Premium Glossy"); the bundle only carries a code
    let lower = name.to_lowercase();
    if let Some(cut) = PAPER_WORDS.iter().filter_map(|w| lower.find(w)).min() {
        let model = name[..cut].trim().trim_end_matches(['-', '_']).trim();
        if !model.is_empty() {
            return Some(model.to_string());
        }
    }
    path.ancestors().find_map(|a| a.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".profiles")).filter(|s| !s.is_empty()).map(str::to_string))
}

/// Words that name a paper in a profile's description (the model stands before them).
const PAPER_WORDS: [&str; 16] = ["premium", "photo ", "photo paper", "photo quality", "photo glossy", "glossy", "semigloss", "luster", "lustre", "matte", "matt", "velvet", "fine art", "ultra", "plain", "standard"];

/// Keywords for the paper choice Glanz | Matt, best first.
const GLOSSY_KEYS: [&str; 6] = ["premium glossy", "photo glossy", "glossy", "semigloss", "luster", "lustre"];
const MATTE_KEYS: [&str; 5] = ["matte", "velvet fine art", "velvet", "fine art", "matt"];

/// The profile (index into `names`) that suits the paper: glossy → Premium/Photo Glossy, matte → Matte/Velvet Fine
/// Art, by simple keywords in the profile names. `None`: none fits.
pub fn pick_for_media(names: &[&str], glossy: bool) -> Option<usize> {
    let keys: &[&str] = if glossy { &GLOSSY_KEYS } else { &MATTE_KEYS };
    keys.iter().find_map(|k| names.iter().position(|n| n.to_lowercase().contains(k)))
}

/// Does the system's default printer `default` (a CUPS queue name like "EPSON_XP_8500_Series") stand for `model`?
pub fn printer_matches(default: &str, model: &str) -> bool {
    let norm = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    let (d, m) = (norm(default), norm(model));
    !m.is_empty() && d.contains(&m)
}

/// The system's default printer (CUPS, `lpstat -d`); `None` elsewhere or without one. Only reads names, never a queue.
pub fn default_printer() -> Option<String> {
    let text = lpstat("-d")?;
    let name = text.lines().next()?.split(':').nth(1)?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// The printers set up in the system (CUPS queue names, `lpstat -p`), the default one first. Only reads.
pub fn installed_printers() -> Vec<String> {
    let mut v: Vec<String> = lpstat("-p").map(|t| parse_lpstat_p(&t)).unwrap_or_default();
    if let Some(d) = default_printer() {
        if let Some(i) = v.iter().position(|p| *p == d) {
            let p = v.remove(i);
            v.insert(0, p);
        }
    }
    v
}

fn lpstat(arg: &str) -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    let out = std::process::Command::new("lpstat").arg(arg).env("LANG", "C").env("LC_ALL", "C").output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Queue names from the output of `lpstat -p`: the second word of each line that does not start with blanks
/// ("printer EPSON_XP_8500_Series is idle. …"; macOS writes it in the system language, „Drucker „…“ ist inaktiv“,
/// whatever `LANG` says), without quotes.
pub fn parse_lpstat_p(text: &str) -> Vec<String> {
    let quotes: &[char] = &['„', '“', '”', '"', '\'', '«', '»', '‚', '‘', '’', '「', '」', ';', ','];
    text.lines()
        .filter(|l| !l.starts_with(char::is_whitespace))
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|w| w.trim_matches(quotes).to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// A model or queue name as shown: the maker in normal writing ("EPSON XP-8500" → "Epson XP-8500"), underscores as
/// spaces and without a trailing "Series".
pub fn display_name(model: &str) -> String {
    let words: Vec<String> = model
        .replace('_', " ")
        .split_whitespace()
        .filter(|w| !w.eq_ignore_ascii_case("series"))
        .map(|w| {
            if w.len() > 3 && w.chars().all(|c| c.is_ascii_uppercase()) {
                let mut c = w.chars();
                c.next().map(|f| f.to_string() + &c.as_str().to_lowercase()).unwrap_or_default()
            } else {
                w.to_string()
            }
        })
        .collect();
    words.join(" ")
}

/// A profile of no particular printer (the drivers' generic ones, "EPSON IJ Printer 07", or a bundle code only):
/// listed under "Weitere".
pub fn generic_model(model: &str) -> bool {
    let l = model.to_lowercase();
    l.contains("ij printer") || l.starts_with("standard") || !model.contains(' ')
}

/// The paper part of profile `name` of `model` ("EPSON XP-8500 Premium Glossy" → "Premium Glossy").
pub fn paper_part<'a>(name: &'a str, model: &str) -> &'a str {
    name.get(model.len()..).filter(|_| name.to_lowercase().starts_with(&model.to_lowercase())).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(name)
}

/// The printer profiles (RGB, device class printer) in `folders` and one level below, sorted by name.
pub fn printer_profiles(folders: &[PathBuf]) -> Vec<PrinterProfile> {
    let mut out = Vec::new();
    let mut files = Vec::new();
    for f in folders {
        let Ok(rd) = std::fs::read_dir(f) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if let Ok(sub) = std::fs::read_dir(&p) {
                    files.extend(sub.flatten().map(|e| e.path()));
                }
            } else {
                files.push(p);
            }
        }
    }
    for d in driver_folders() {
        files.extend(driver_profile_files(&d, DRIVER_DEPTH));
    }
    for p in files {
        if !is_icc(&p) {
            continue;
        }
        // only the header and the tags are needed; profiles are small (a few hundred kB at most)
        if let Ok(pp) = PrinterProfile::load(&p) {
            if pp.is_printer() {
                out.push(pp);
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// The profile's description ("desc" tag, v2 text or v4 multi-localised).
fn description(b: &[u8]) -> Option<String> {
    let be32 = |o: usize| b.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize);
    let n = be32(128)?;
    for i in 0..n.min(200) {
        let t = 132 + i * 12;
        if b.get(t..t + 4)? != b"desc" {
            continue;
        }
        let (off, len) = (be32(t + 4)?, be32(t + 8)?);
        let d = b.get(off..off + len)?;
        let s = match d.get(0..4)? {
            b"desc" => {
                let l = u32::from_be_bytes(d.get(8..12)?.try_into().ok()?) as usize;
                String::from_utf8_lossy(d.get(12..12 + l)?).trim_end_matches('\0').to_string()
            }
            b"mluc" => {
                // first record: language, country, length, offset
                let so = 16usize;
                let l = u32::from_be_bytes(d.get(so + 4..so + 8)?.try_into().ok()?) as usize;
                let o = u32::from_be_bytes(d.get(so + 8..so + 12)?.try_into().ok()?) as usize;
                let u: Vec<u16> = d.get(o..o + l)?.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
                String::from_utf16_lossy(&u).trim_end_matches('\0').to_string()
            }
            _ => return None,
        };
        return Some(s.trim().to_string()).filter(|s| !s.is_empty());
    }
    None
}

fn intent(i: Intent) -> RenderingIntent {
    match i {
        Intent::Perceptual => RenderingIntent::Perceptual,
        Intent::Relative => RenderingIntent::RelativeColorimetric,
    }
}

/// Convert `rgb` (encoded, 0 … 1, interleaved) from `from` to `to` with `ri`.
fn convert(from: &ColorProfile, to: &ColorProfile, ri: RenderingIntent, rgb: &[f32]) -> Result<Vec<f32>, String> {
    let options = TransformOptions { rendering_intent: ri, ..TransformOptions::default() };
    let t = from.create_transform_f32(PixelLayout::Rgb, to, PixelLayout::Rgb, options).map_err(|e| format!("ICC: {e}"))?;
    let mut out = vec![0f32; rgb.len()];
    t.transform(rgb, &mut out).map_err(|e| format!("ICC: {e}"))?;
    Ok(out)
}

fn srgb_decode(x: f32) -> f32 {
    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

fn srgb_encode(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

fn de(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Luminance of the printer's black relative to its white (relative colorimetric), 0 … 1.
fn black_y(printer: &ColorProfile) -> Result<f32, String> {
    let c = convert(printer, &ColorProfile::new_srgb(), RenderingIntent::RelativeColorimetric, &[0.0, 0.0, 0.0])?;
    let [r, g, b] = [c[0], c[1], c[2]].map(srgb_decode);
    Ok((0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 0.5))
}

/// The table's input nodes (encoded RGB, red fastest).
fn nodes() -> Vec<f32> {
    let n = NODES;
    let mut v = Vec::with_capacity(n * n * n * 3);
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                v.extend([r, g, b].map(|k| k as f32 / (n - 1) as f32));
            }
        }
    }
    v
}

/// A 3D table over encoded RGB (0 … 1), [`NODES`] per axis, red fastest.
#[derive(Clone, Debug, PartialEq)]
pub struct Lut {
    pub data: Vec<[f32; 3]>,
}

impl Lut {
    /// Look up an encoded colour (trilinear).
    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let n = NODES;
        let m = (n - 1) as f32;
        let pos = c.map(|v| (v.clamp(0.0, 1.0) * m).min(m - 1e-4));
        let i = pos.map(|p| p.floor() as usize);
        let f = [pos[0] - i[0] as f32, pos[1] - i[1] as f32, pos[2] - i[2] as f32];
        let at = |r: usize, g: usize, b: usize| self.data[(b * n + g) * n + r];
        let mut out = [0f32; 3];
        for (db, wb) in [(0, 1.0 - f[2]), (1, f[2])] {
            for (dg, wg) in [(0, 1.0 - f[1]), (1, f[1])] {
                for (dr, wr) in [(0, 1.0 - f[0]), (1, f[0])] {
                    let w = wr * wg * wb;
                    if w > 0.0 {
                        let v = at(i[0] + dr, i[1] + dg, i[2] + db);
                        for k in 0..3 {
                            out[k] += w * v[k];
                        }
                    }
                }
            }
        }
        out
    }

    /// Convert 16-bit RGB in place.
    pub fn apply16(&self, data: &mut [u16]) {
        for px in data.chunks_exact_mut(3) {
            let o = self.apply([px[0], px[1], px[2]].map(|v| v as f32 / 65535.0));
            for k in 0..3 {
                px[k] = (o[k].clamp(0.0, 1.0) * 65535.0).round() as u16;
            }
        }
    }
}

/// Black point compensation of encoded page colours (`decode`/`encode`: the page space's transfer curve) towards
/// a printer black of luminance `y`: linear page RGB scaled towards white, so 0 becomes `y` and 1 stays 1.
fn compensate(rgb: &mut [f32], y: f32, decode: &dyn Fn(f32) -> f32, encode: &dyn Fn(f32) -> f32) {
    for v in rgb.iter_mut() {
        *v = encode(decode(*v) * (1.0 - y) + y);
    }
}

/// How the page goes to the printer: page profile → printer profile with `intent` and black point compensation.
pub fn printer_lut(page: &ColorProfile, decode: &dyn Fn(f32) -> f32, encode: &dyn Fn(f32) -> f32, printer: &PrinterProfile, ri: Intent, bpc: bool) -> Result<Lut, String> {
    let mut input = nodes();
    if bpc && ri == Intent::Relative {
        let y = black_y(&printer.profile)?;
        compensate(&mut input, y, decode, encode);
    }
    let out = convert(page, &printer.profile, intent(ri), &input)?;
    Ok(Lut { data: out.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect() })
}

/// The soft proof (encoded page colours in, encoded sRGB for the screen out) and the gamut marks.
#[derive(Clone, Debug)]
pub struct Proof {
    pub lut: Lut,
    /// per node: outside the printable range
    pub outside: Vec<bool>,
    /// the paper as shown (encoded sRGB), white without paper white simulation
    pub paper: [f32; 3],
}

impl Proof {
    /// Is the colour (encoded page colour) outside the printable range (nearest node)?
    pub fn is_outside(&self, c: [f32; 3]) -> bool {
        let m = (NODES - 1) as f32;
        let i = c.map(|v| (v.clamp(0.0, 1.0) * m).round() as usize);
        self.outside[(i[2] * NODES + i[1]) * NODES + i[0]]
    }

    /// Proof an 8-bit RGB image in place; `mark`: colours outside the printable range become magenta (the app's gamut
    /// warning colour).
    pub fn apply8(&self, rgb: &mut [u8], mark: bool) {
        for px in rgb.chunks_exact_mut(3) {
            let c = [px[0], px[1], px[2]].map(|v| v as f32 / 255.0);
            let o = if mark && self.is_outside(c) { [1.0, 0.0, 1.0] } else { self.lut.apply(c) };
            for k in 0..3 {
                px[k] = (o[k].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }

    /// Proof a 16-bit page (encoded page colours) for the screen: 8-bit sRGB, once plain and once with the colours
    /// outside the printable range in magenta (both from the same lookup).
    pub fn apply16_to8(&self, page: &[u16]) -> (Vec<u8>, Vec<u8>) {
        let mut plain = Vec::with_capacity(page.len());
        let mut marked = Vec::with_capacity(page.len());
        for px in page.chunks_exact(3) {
            let c = [px[0], px[1], px[2]].map(|v| v as f32 / 65535.0);
            let o = self.lut.apply(c).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            plain.extend_from_slice(&o);
            marked.extend_from_slice(&if self.is_outside(c) { [255, 0, 255] } else { o });
        }
        (plain, marked)
    }
}

/// Soft proof of screen images (sRGB) through the printer, see [`proof_for`].
pub fn proof(printer: &PrinterProfile, ri: Intent, bpc: bool, paper_white: bool) -> Result<Proof, String> {
    let srgb = ColorProfile::new_srgb();
    proof_for(&srgb, &srgb_decode, &srgb_encode, printer, ri, bpc, paper_white)
}

/// Soft proof of a page in the colour space `page` (a matrix-shaper RGB profile, `decode`/`encode` its transfer
/// curve): page → printer (`intent`, black point compensation, exactly as the print file) → screen (sRGB).
///
/// `paper_white`: absolute colorimetric from the printer to the screen, the paper's white and black as printed. moxcms
/// 0.8 only picks the colorimetric tables for the absolute intent and does not scale by the media white, so the step is
/// done here as the ICC specification defines it: the printer's colours relative to the PCS (D50) are taken to the
/// PCS by moxcms (relative colorimetric, printer → linear sRGB = a fixed matrix of the D50 PCS), each PCS colour is
/// scaled per component by media white / PCS white (XYZ_abs = XYZ_rel · mw / D50), and taken back to sRGB. The screen
/// shows its white for the PCS white, so the paper appears in its own (darker, tinted) white and its black.
/// Without it: relative colorimetric, the paper white shows as the screen's white.
pub fn proof_for(page: &ColorProfile, decode: &dyn Fn(f32) -> f32, encode: &dyn Fn(f32) -> f32, printer: &PrinterProfile, ri: Intent, bpc: bool, paper_white: bool) -> Result<Proof, String> {
    let srgb = ColorProfile::new_srgb();
    let to_printer = printer_lut(page, decode, encode, printer, ri, bpc)?;
    let printed: Vec<f32> = to_printer.data.iter().flat_map(|c| *c).collect();
    let mut shown = convert(&printer.profile, &srgb, RenderingIntent::RelativeColorimetric, &printed)?;
    let mut paper = [1.0f32; 3];
    if let Some(scale) = paper_white.then(|| absolute_scale(&printer.profile)).flatten() {
        let m = mat(&srgb);
        let mi = inverse(m).ok_or("sRGB matrix")?;
        let to_abs = |lin: [f32; 3]| mul(mi, mul_each(mul(m, lin), scale));
        for c in shown.chunks_exact_mut(3) {
            let lin = to_abs([c[0], c[1], c[2]].map(srgb_decode));
            for k in 0..3 {
                c[k] = srgb_encode(lin[k]);
            }
        }
        paper = to_abs([1.0; 3]).map(|v| v.clamp(0.0, 1.0));
    }
    // outside: the round trip page → printer → page (relative, no compensation) moves the colour noticeably (ΔE 1976
    // in CIELAB D50 of the page colour)
    let input = nodes();
    let rel = printer_lut(page, decode, encode, printer, Intent::Relative, false)?;
    let rel_flat: Vec<f32> = rel.data.iter().flat_map(|c| *c).collect();
    let back = convert(&printer.profile, page, RenderingIntent::RelativeColorimetric, &rel_flat)?;
    let pm = mat(page);
    let lab_page = |c: &[f32]| lab_d50(mul(pm, [c[0], c[1], c[2]].map(decode)));
    let outside = input.chunks_exact(3).zip(back.chunks_exact(3)).map(|(a, b)| de(lab_page(a), lab_page(b)) > GAMUT_DE).collect();
    Ok(Proof { lut: Lut { data: shown.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect() }, outside, paper: paper.map(srgb_encode) })
}

type M3 = [[f32; 3]; 3];

/// RGB (linear) → PCS XYZ (D50) of a matrix-shaper profile.
fn mat(p: &ColorProfile) -> M3 {
    p.colorant_matrix().v.map(|r| r.map(|x| x as f32))
}

fn mul(m: M3, v: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

fn mul_each(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

fn inverse(m: M3) -> Option<M3> {
    let [[a, b, c], [d, e, f], [g, h, i]] = m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-9 {
        return None;
    }
    let k = 1.0 / det;
    Some([[(e * i - f * h) * k, (c * h - b * i) * k, (b * f - c * e) * k], [(f * g - d * i) * k, (a * i - c * g) * k, (c * d - a * f) * k], [(d * h - e * g) * k, (b * g - a * h) * k, (a * e - b * d) * k]])
}

/// Media white / PCS white per component (the absolute colorimetric scaling), `None` without a usable media white.
fn absolute_scale(p: &ColorProfile) -> Option<[f32; 3]> {
    let m = p.media_white_point?;
    let w = p.white_point;
    let s = [m.x / w.x, m.y / w.y, m.z / w.z].map(|v| v as f32);
    s.iter().all(|v| v.is_finite() && *v > 0.05 && *v < 1.5).then_some(s)
}

/// CIELAB of a PCS colour (XYZ, D50).
fn lab_d50(xyz: [f32; 3]) -> [f32; 3] {
    let f = |t: f32| if t > 0.008_856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(xyz[0] / 0.9642), f(xyz[1]), f(xyz[2] / 0.8249));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// A synthetic printer profile (matrix shaper with sRGB primaries, gamma 2.2, device class printer, a slightly warm and
/// darker paper white), made in memory: for tests, never shipped as a printer's profile.
pub fn synthetic_printer_profile() -> Vec<u8> {
    let mut p = ColorProfile::new_srgb();
    p.cicp = None;
    p.profile_class = ProfileClass::OutputDevice;
    let curve = moxcms::ToneReprCurve::Parametric(vec![2.2]);
    p.red_trc = Some(curve.clone());
    p.green_trc = Some(curve.clone());
    p.blue_trc = Some(curve);
    p.media_white_point = Some(moxcms::Xyzd { x: 0.92, y: 0.94, z: 0.72 });
    p.encode().expect("profile encodes")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The synthetic printer profile; no profile file of a manufacturer is used.
    pub(crate) fn test_printer() -> PrinterProfile {
        PrinterProfile::from_bytes(&synthetic_printer_profile(), Path::new("test-printer.icc")).expect("profile")
    }

    #[test]
    fn known_colour_through_the_test_profile() {
        let printer = test_printer();
        assert!(printer.is_printer());
        let srgb = ColorProfile::new_srgb();
        let lut = printer_lut(&srgb, &srgb_decode, &srgb_encode, &printer, Intent::Relative, false).unwrap();
        // same primaries, other curve: the value is re-encoded from the sRGB curve to gamma 2.2
        let v = 0.5f32;
        let expect = srgb_decode(v).powf(1.0 / 2.2);
        let o = lut.apply([v, v, v]);
        for k in 0..3 {
            assert!((o[k] - expect).abs() < 0.004, "{o:?} vs {expect}");
        }
        // white and black stay
        let w = lut.apply([1.0; 3]);
        let b = lut.apply([0.0; 3]);
        assert!(w.iter().all(|x| (x - 1.0).abs() < 0.003) && b.iter().all(|x| x.abs() < 0.003), "{w:?} {b:?}");
        // 16 bit in place
        let mut px = [32768u16, 32768, 32768];
        lut.apply16(&mut px);
        assert!((px[0] as f32 / 65535.0 - expect).abs() < 0.004);
    }

    #[test]
    fn soft_proof_paper_white_and_gamut() {
        let printer = test_printer();
        let p = proof(&printer, Intent::Relative, false, false).unwrap();
        // same gamut as sRGB: nothing outside, white stays white
        assert!(p.outside.iter().all(|o| !o));
        let w = p.lut.apply([1.0; 3]);
        assert!(w.iter().all(|x| (x - 1.0).abs() < 0.01), "{w:?}");
        // paper white: the white becomes the paper's (darker, warmer)
        let pw = proof(&printer, Intent::Relative, false, true).unwrap();
        let w = pw.lut.apply([1.0; 3]);
        assert!(w[0] < 1.0 && w[2] < w[0], "{w:?}");
        for k in 0..3 {
            assert!((pw.paper[k] - w[k]).abs() < 0.01, "{:?} {w:?}", pw.paper);
        }
    }

    /// Paper white is absolute colorimetric: the page's white shows as the media white taken from the PCS to sRGB
    /// (XYZ · mw / D50), the same for an Adobe RGB page, and a mid grey is scaled by the same factors.
    #[test]
    fn paper_white_is_absolute_colorimetric() {
        let printer = test_printer();
        let srgb = ColorProfile::new_srgb();
        let mw = [0.92f32, 0.94, 0.72];
        let d50 = [srgb.white_point.x as f32, srgb.white_point.y as f32, srgb.white_point.z as f32];
        let m = mat(&srgb);
        let expect = mul(inverse(m).unwrap(), mul_each(mul(m, [1.0; 3]), [mw[0] / d50[0], mw[1] / d50[1], mw[2] / d50[2]])).map(srgb_encode);
        let pw = proof(&printer, Intent::Relative, false, true).unwrap();
        for k in 0..3 {
            assert!((pw.paper[k] - expect[k]).abs() < 0.004, "{:?} vs {expect:?}", pw.paper);
        }
        let adobe = {
            let mut p = ColorProfile::new_adobe_rgb();
            p.cicp = None;
            p
        };
        let dec = |x: f32| x.max(0.0).powf(2.199_218_8);
        let enc = |x: f32| x.clamp(0.0, 1.0).powf(1.0 / 2.199_218_8);
        let pa = proof_for(&adobe, &dec, &enc, &printer, Intent::Relative, false, true).unwrap();
        let w = pa.lut.apply([1.0; 3]);
        for k in 0..3 {
            assert!((w[k] - expect[k]).abs() < 0.01, "{w:?} vs {expect:?}");
        }
        // relative: white stays white; absolute: a grey keeps the ratio of the paper's white
        let rel = proof(&printer, Intent::Relative, false, false).unwrap();
        let g_rel = rel.lut.apply([0.5; 3]).map(srgb_decode);
        let g_abs = pw.lut.apply([0.5; 3]).map(srgb_decode);
        let w_abs = expect.map(srgb_decode);
        for k in 0..3 {
            assert!((g_abs[k] / g_rel[k] - w_abs[k]).abs() < 0.03, "{g_abs:?} {g_rel:?} {w_abs:?}");
        }
        // 16-bit page to the screen: plain and marked from the same lookup
        let (plain, marked) = pw.apply16_to8(&[65535, 65535, 65535, 0, 0, 0]);
        assert_eq!(plain, marked);
        assert!((plain[0] as f32 / 255.0 - expect[0]).abs() < 0.01);
    }

    #[test]
    fn narrow_printer_marks_saturated_colours() {
        let mut p = ColorProfile::new_srgb();
        p.cicp = None;
        p.profile_class = ProfileClass::OutputDevice;
        // primaries pulled halfway towards their mean: a printer with a smaller gamut than sRGB
        let (r, g, b) = (p.red_colorant, p.green_colorant, p.blue_colorant);
        let mix = |c: moxcms::Xyzd| moxcms::Xyzd { x: 0.5 * c.x + 0.5 * (r.x + g.x + b.x) / 3.0, y: 0.5 * c.y + 0.5 * (r.y + g.y + b.y) / 3.0, z: 0.5 * c.z + 0.5 * (r.z + g.z + b.z) / 3.0 };
        p.red_colorant = mix(r);
        p.green_colorant = mix(g);
        p.blue_colorant = mix(b);
        let narrow = PrinterProfile::from_bytes(&p.encode().unwrap(), Path::new("narrow.icc")).unwrap();
        let pr = proof(&narrow, Intent::Relative, false, false).unwrap();
        assert!(pr.is_outside([1.0, 0.0, 0.0]));
        assert!(!pr.is_outside([0.5, 0.5, 0.5]));
        let mut px = [255u8, 0, 0, 128, 128, 128];
        pr.apply8(&mut px, true);
        assert_eq!(&px[..3], &[255, 0, 255]);
        assert!((px[3] as i32 - 128).abs() <= 3);

    }

    /// QA aid: `GRAINEO_ICC_OUT=<file> cargo test -p print -- --ignored write_test_profiles` writes the synthetic
    /// printer profile and a narrow one (`<file>` with "-narrow" before the extension) for screenshots.
    #[test]
    #[ignore]
    fn write_test_profiles() {
        let Some(out) = std::env::var_os("GRAINEO_ICC_OUT").map(PathBuf::from) else { return };
        std::fs::write(&out, synthetic_printer_profile()).unwrap();
        let mut p = ColorProfile::new_from_slice(&synthetic_printer_profile()).unwrap();
        let (r, g, b) = (p.red_colorant, p.green_colorant, p.blue_colorant);
        let mix = |c: moxcms::Xyzd| moxcms::Xyzd { x: 0.6 * c.x + 0.4 * (r.x + g.x + b.x) / 3.0, y: 0.6 * c.y + 0.4 * (r.y + g.y + b.y) / 3.0, z: 0.6 * c.z + 0.4 * (r.z + g.z + b.z) / 3.0 };
        p.red_colorant = mix(r);
        p.green_colorant = mix(g);
        p.blue_colorant = mix(b);
        let stem = out.file_stem().unwrap().to_string_lossy().into_owned();
        std::fs::write(out.with_file_name(format!("{stem}-narrow.icc")), p.encode().unwrap()).unwrap();
    }
}

#[cfg(test)]
mod driver_tests {
    use super::*;

    #[test]
    fn driver_packages_are_found_and_named_by_model() {
        let root = std::env::temp_dir().join(format!("graineo-icc-drivers-{}", std::process::id()));
        let res = root.join("EPSON/InkjetPrinter2/ICCProfiles/XP-8500.profiles/Contents/Resources");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join("EPSON XP-8500 Premium Glossy.icc"), b"x").unwrap();
        std::fs::write(res.join("EPSON XP-8500 Velvet Fine Art.icm"), b"x").unwrap();
        std::fs::write(res.join("readme.txt"), b"x").unwrap();
        // outside an ICCProfiles folder: not taken
        std::fs::create_dir_all(root.join("EPSON/Filter")).unwrap();
        std::fs::write(root.join("EPSON/Filter/stray.icc"), b"x").unwrap();
        let files = driver_profile_files(&root, DRIVER_DEPTH);
        assert_eq!(files.len(), 2, "{files:?}");
        assert_eq!(model_of(&files[0], "EPSON XP-8500 Premium Glossy").as_deref(), Some("EPSON XP-8500"));
        assert_eq!(model_of(&files[0], "Custom").as_deref(), Some("XP-8500"), "else the bundle");
        assert!(driver_profile_files(&root, 2).is_empty(), "depth is limited");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn model_from_the_description() {
        assert_eq!(model_of(Path::new("/x/a.icc"), "EPSON XP-6100 Matte").as_deref(), Some("EPSON XP-6100"));
        assert_eq!(model_of(Path::new("/x/a.icc"), "Hahnemuehle"), None);
    }

    #[test]
    fn paper_choice_picks_the_profile() {
        let names = ["EPSON XP-8500 Plain Paper", "EPSON XP-8500 Velvet Fine Art", "EPSON XP-8500 Photo Glossy", "EPSON XP-8500 Premium Glossy", "EPSON XP-8500 Matte"];
        assert_eq!(pick_for_media(&names, true), Some(3), "Premium Glossy first");
        assert_eq!(pick_for_media(&names, false), Some(4), "Matte before Velvet");
        assert_eq!(pick_for_media(&["EPSON XP-970 Velvet Fine Art"], false), Some(0));
        assert_eq!(pick_for_media(&["Plain"], true), None);
    }

    #[test]
    fn names_as_shown() {
        assert_eq!(display_name("EPSON XP-8500"), "Epson XP-8500");
        assert_eq!(display_name("EPSON_XP_8500_Series"), "Epson XP 8500");
        assert_eq!(display_name("HP ENVY 6000"), "HP Envy 6000");
        assert!(generic_model("EPSON IJ Printer 07"));
        assert!(generic_model("Standard_07"));
        assert!(generic_model("EP1906ND1"));
        assert!(!generic_model("EPSON XP-8500"));
        assert_eq!(paper_part("EPSON XP-8500 Premium Glossy", "EPSON XP-8500"), "Premium Glossy");
        assert_eq!(paper_part("Hahnemuehle Photo Rag", "EPSON XP-8500"), "Hahnemuehle Photo Rag");
        assert_eq!(parse_lpstat_p("printer EPSON_XP_8500_Series is idle.  enabled since x\n\tReady\nprinter Brother is idle.\n"), vec!["EPSON_XP_8500_Series", "Brother"]);
        assert_eq!(parse_lpstat_p("Drucker \u{201e}EPSON_XP_15000_Series\u{201c} ist inaktiv; aktiviert seit Mon\n"), vec!["EPSON_XP_15000_Series"]);
    }

    #[test]
    fn default_printer_matches_the_model() {
        assert!(printer_matches("EPSON_XP_8500_Series", "XP-8500"));
        assert!(!printer_matches("EPSON_XP_8500_Series", "XP-6100"));
        assert!(!printer_matches("EPSON_XP_8500_Series", ""));
    }
}
