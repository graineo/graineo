//! Fonts of the watermark: the IBM Plex fonts (Sans, Sans Condensed, Serif, Mono; light, regular, bold, italic) that ship with the program (SIL OFL) and the fonts of the system (a
//! scan of the platform's font folders; the browser version has the shipped ones only).
//!
//! A font is stored by id: `plex-sans`, `plex-sans-condensed`, `plex-serif`, `plex-mono` or `system:<family>`. A system font that is gone later (another
//! computer) loads as `None`; the caller falls back to [`DEFAULT`] and says so.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use crate::spec::Style;

/// Id of the font a new watermark has.
pub const DEFAULT: &str = "plex-sans";
/// Prefix of the id of a system font.
pub const SYSTEM: &str = "system:";

/// Bytes of a shipped font in a cut (Plex Sans and Mono regular are the files of the interface).
fn shipped(id: &str, style: Style) -> Option<&'static [u8]> {
    macro_rules! f {
        ($n:literal) => {
            include_bytes!(concat!("../../app/assets/fonts/", $n, ".ttf")) as &'static [u8]
        };
    }
    Some(match (id, style) {
        ("plex-sans", Style::Light) => f!("IBMPlexSans-Light"),
        ("plex-sans", Style::Regular) => f!("IBMPlexSans-Regular"),
        ("plex-sans", Style::Bold) => f!("IBMPlexSans-Bold"),
        ("plex-sans", Style::Italic) => f!("IBMPlexSans-Italic"),
        ("plex-sans-condensed", Style::Light) => f!("IBMPlexSansCondensed-Light"),
        ("plex-sans-condensed", Style::Regular) => f!("IBMPlexSansCondensed-Regular"),
        ("plex-sans-condensed", Style::Bold) => f!("IBMPlexSansCondensed-Bold"),
        ("plex-sans-condensed", Style::Italic) => f!("IBMPlexSansCondensed-Italic"),
        ("plex-serif", Style::Light) => f!("IBMPlexSerif-Light"),
        ("plex-serif", Style::Regular) => f!("IBMPlexSerif-Regular"),
        ("plex-serif", Style::Bold) => f!("IBMPlexSerif-Bold"),
        ("plex-serif", Style::Italic) => f!("IBMPlexSerif-Italic"),
        ("plex-mono", Style::Light) => f!("IBMPlexMono-Light"),
        ("plex-mono", Style::Regular) => f!("IBMPlexMono-Regular"),
        ("plex-mono", Style::Bold) => f!("IBMPlexMono-Bold"),
        ("plex-mono", Style::Italic) => f!("IBMPlexMono-Italic"),
        _ => return None,
    })
}

/// The shipped fonts: (id, name shown). Every one has all four cuts.
pub const SHIPPED: [(&str, &str); 4] = [
    ("plex-sans", "IBM Plex Sans"),
    ("plex-sans-condensed", "IBM Plex Sans Condensed"),
    ("plex-serif", "IBM Plex Serif"),
    ("plex-mono", "IBM Plex Mono"),
];

/// A font of the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemFont {
    pub family: String,
    /// the regular file (any file of the family when it has no regular one)
    pub path: PathBuf,
    /// the files of the cuts the family has
    pub styles: Vec<(Style, PathBuf)>,
}

impl SystemFont {
    /// Does the family have cut `style` (the regular one always counts: it is what stands in)?
    pub fn has(&self, style: Style) -> bool {
        style == Style::Regular || self.styles.iter().any(|(s, _)| *s == style)
    }

    /// The file of `style`, the regular file when the family lacks it.
    fn file(&self, style: Style) -> &PathBuf {
        self.styles.iter().find(|(s, _)| *s == style).map(|(_, p)| p).unwrap_or(&self.path)
    }
}

/// The id of system font `family`.
pub fn system_id(family: &str) -> String {
    format!("{SYSTEM}{family}")
}

/// Name shown for font `id` (the family of a system font).
pub fn display_name(id: &str) -> String {
    if let Some(family) = id.strip_prefix(SYSTEM) {
        return family.to_string();
    }
    SHIPPED.iter().find(|(i, _)| *i == id).map(|(_, n)| n.to_string()).unwrap_or_else(|| id.to_string())
}

/// Does font `id` have cut `style`? Shipped fonts have all; a system font as scanned so far (true while the scan runs).
pub fn has_style(id: &str, style: Style) -> bool {
    match id.strip_prefix(SYSTEM) {
        None => true,
        Some(family) => match system_fonts() {
            None => true,
            Some(list) => list.iter().find(|f| f.family == family).is_none_or(|f| f.has(style)),
        },
    }
}

/// The bytes of font `id` in cut `style` (the regular cut when a system font lacks it); `None` for a system font that
/// cannot be found or read.
pub fn load(id: &str, style: Style) -> Option<Arc<Vec<u8>>> {
    match shipped(id, style) {
        Some(b) => Some(Arc::new(b.to_vec())),
        None => {
            let family = id.strip_prefix(SYSTEM)?;
            let font = system_fonts_blocking().iter().find(|f| f.family == family)?.clone();
            let bytes = std::fs::read(font.file(style)).ok()?;
            ab_glyph::FontRef::try_from_slice(&bytes).ok()?;
            Some(Arc::new(bytes))
        }
    }
}

static LIST: OnceLock<Mutex<Option<Arc<Vec<SystemFont>>>>> = OnceLock::new();

/// Start the scan of the system fonts on a helper thread (once); cheap to call again.
pub fn scan_in_background() {
    let cell = LIST.get_or_init(|| Mutex::new(None));
    {
        let mut g = cell.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() {
            return;
        }
        // a placeholder so only one thread scans
        *g = Some(Arc::new(Vec::new()));
    }
    let _ = std::thread::Builder::new().name("watermark-fonts".into()).spawn(|| {
        let list = Arc::new(scan());
        if let Some(cell) = LIST.get() {
            *cell.lock().unwrap_or_else(|e| e.into_inner()) = Some(list);
            READY.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
}

static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The scanned system fonts, sorted by family; `None` until the scan is done (it starts when asked).
pub fn system_fonts() -> Option<Arc<Vec<SystemFont>>> {
    // the browser version has no font folders: nothing to wait for
    if font_dirs().is_empty() {
        return Some(Arc::new(Vec::new()));
    }
    scan_in_background();
    if !READY.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    LIST.get()?.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// [`system_fonts`], scanning right here when the background scan is not done yet (the export needs the font now).
pub fn system_fonts_blocking() -> Arc<Vec<SystemFont>> {
    system_fonts().unwrap_or_else(|| Arc::new(scan()))
}

/// Folders the platform keeps its fonts in.
fn font_dirs() -> Vec<PathBuf> {
    #[cfg(target_arch = "wasm32")]
    {
        Vec::new()
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    {
        let mut v = vec![PathBuf::from("/System/Library/Fonts"), PathBuf::from("/Library/Fonts")];
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(h).join("Library/Fonts"));
        }
        v
    }
    #[cfg(all(not(target_arch = "wasm32"), windows))]
    {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        let mut v = vec![root.join("Fonts")];
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            v.push(PathBuf::from(l).join("Microsoft/Windows/Fonts"));
        }
        v
    }
    #[cfg(all(not(target_arch = "wasm32"), not(target_os = "macos"), not(windows)))]
    {
        let mut v = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(&h).join(".local/share/fonts"));
            v.push(PathBuf::from(h).join(".fonts"));
        }
        v
    }
}

/// Biggest font file the scan reads (names live somewhere inside; huge CJK collections are left out).
const MAX_FILE: u64 = 24 << 20;

fn files(dir: &std::path::Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            if depth < 4 {
                files(&p, depth + 1, out);
            }
        } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("ttf") || x.eq_ignore_ascii_case("otf")) {
            out.push(p);
        }
    }
}

/// (family, cut) of a font file, `None` when it cannot be read as one font; the cut is `None` for weights and shapes
/// the watermark does not offer (thin, black, bold italic …).
fn family_of(path: &std::path::Path) -> Option<(String, Option<Style>)> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let face = ttf_parser::Face::parse(&data, 0).ok()?;
    let mut family = None;
    for n in face.names() {
        if !n.is_unicode() {
            continue;
        }
        let Some(s) = n.to_string() else { continue };
        match n.name_id {
            ttf_parser::name_id::TYPOGRAPHIC_FAMILY => family = Some(s),
            ttf_parser::name_id::FAMILY if family.is_none() => family = Some(s),
            _ => {}
        }
    }
    let weight = face.weight().to_number();
    let style = match (face.is_italic() || face.is_oblique(), weight) {
        (false, 250..=350) => Some(Style::Light),
        (false, 351..=450) => Some(Style::Regular),
        (false, 651..=750) => Some(Style::Bold),
        (true, 351..=450) => Some(Style::Italic),
        _ => None,
    };
    let family = family?;
    (!family.starts_with('.')).then_some((family, style))
}

/// One entry per family with the files of its cuts.
fn scan() -> Vec<SystemFont> {
    let mut paths = Vec::new();
    for d in font_dirs() {
        files(&d, 0, &mut paths);
    }
    paths.sort();
    let mut by_family: std::collections::BTreeMap<String, (PathBuf, Vec<(Style, PathBuf)>)> = Default::default();
    for p in paths {
        let Some((family, style)) = family_of(&p) else { continue };
        let entry = by_family.entry(family).or_insert_with(|| (p.clone(), Vec::new()));
        if let Some(st) = style {
            if !entry.1.iter().any(|(s, _)| *s == st) {
                entry.1.push((st, p.clone()));
            }
            if st == Style::Regular {
                entry.0 = p;
            }
        }
    }
    by_family.into_iter().map(|(family, (path, styles))| SystemFont { family, path, styles }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_fonts_load_and_unknown_ones_do_not() {
        for (id, _) in SHIPPED {
            for style in Style::ALL {
                let b = load(id, style).expect(id);
                assert!(ab_glyph::FontRef::try_from_slice(&b).is_ok(), "{id} {style:?}");
            }
        }
        assert!(load("system:No Such Family 12345", Style::Regular).is_none());
        assert_eq!(display_name("system:Helvetica"), "Helvetica");
        assert_eq!(display_name("plex-mono"), "IBM Plex Mono");
        assert_eq!(display_name("plex-serif"), "IBM Plex Serif");
        assert_eq!(display_name("plex-sans-condensed"), "IBM Plex Sans Condensed");
        // the cuts are different files
        assert_ne!(load("plex-sans", Style::Light).unwrap(), load("plex-sans", Style::Bold).unwrap());
        assert!(has_style("plex-mono", Style::Italic));
    }
}
