//! Which program wrote what lies at a path.
//!
//! Recognition uses structure first (catalog package, `.dop`, `.nksc`, `NKSC_PARAM`, "NIKON APP" trailer), then XMP
//! namespaces, and the `xmp:CreatorTool` text only as a weak hint (it names the last writer, not the origin of every
//! value). A folder is looked at one level deep (plus `NKSC_PARAM`), with a cap on the number of entries.

use crate::files::{ext_lower, read_limited};
use crate::nikon::container::trailer_xmp;
use crate::xmp::{XmpPacket, NS_LR, NS_NIKON_AST, NS_NIKON_NINE, NS_PHOTOSHOP, NS_XMP};
use crate::SourceKind;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Confidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    pub kind: SourceKind,
    pub confidence: Confidence,
    /// Path to hand to [`crate::read`] for this kind.
    pub path: PathBuf,
    /// Number of matching files (1 for a catalog or single file).
    pub count: usize,
}

/// Entries of a folder looked at, at most.
const MAX_ENTRIES: usize = 20_000;
/// XMP bytes read for recognition.
const MAX_XMP_PEEK: u64 = 4 * 1024 * 1024;

/// Sources found at `path`, strongest first. Empty if nothing is recognized.
pub fn detect(path: &Path) -> Vec<Detected> {
    let mut found: Vec<Detected> = Vec::new();
    let Ok(meta) = fs::metadata(path) else { return found };
    let add = |found: &mut Vec<Detected>, kind, confidence, path: &Path| {
        match found.iter_mut().find(|d| d.kind == kind && d.path == path) {
            Some(d) => {
                d.count += 1;
                d.confidence = d.confidence.max(confidence);
            }
            None => found.push(Detected { kind, confidence, path: path.to_path_buf(), count: 1 }),
        }
    };
    if meta.is_file() {
        for (kind, conf) in detect_file(path) {
            add(&mut found, kind, conf, path);
        }
    } else if ext_lower(path) == "cocatalog" || has_catalog_db(path) {
        add(&mut found, SourceKind::CaptureOneCatalog, Confidence::High, path);
    } else {
        let mut entries: Vec<PathBuf> = fs::read_dir(path).into_iter().flatten().flatten().take(MAX_ENTRIES).map(|e| e.path()).collect();
        entries.sort();
        for entry in entries {
            let name = entry.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.starts_with('.') {
                continue;
            }
            if entry.is_dir() {
                if ext_lower(&entry) == "cocatalog" || has_catalog_db(&entry) {
                    add(&mut found, SourceKind::CaptureOneCatalog, Confidence::High, &entry);
                } else if name.eq_ignore_ascii_case("NKSC_PARAM") {
                    let n = fs::read_dir(&entry).into_iter().flatten().flatten().filter(|e| ext_lower(&e.path()) == "nksc").count();
                    for _ in 0..n {
                        add(&mut found, SourceKind::NikonSidecar, Confidence::High, path);
                    }
                }
                continue;
            }
            for (kind, conf) in detect_file(&entry) {
                // for a folder, the folder is what the reader gets; a catalog database keeps its own path
                let target = if kind == SourceKind::CaptureOneCatalog { entry.as_path() } else { path };
                add(&mut found, kind, conf, target);
            }
        }
    }
    found.sort_by(|a, b| b.confidence.cmp(&a.confidence).then(a.kind.cmp(&b.kind)));
    found
}

fn has_catalog_db(dir: &Path) -> bool {
    fs::read_dir(dir).into_iter().flatten().flatten().take(200).any(|e| ext_lower(&e.path()) == "cocatalogdb")
}

/// Kinds one file can be read as.
fn detect_file(path: &Path) -> Vec<(SourceKind, Confidence)> {
    let ext = ext_lower(path);
    match ext.as_str() {
        "cocatalogdb" => vec![(SourceKind::CaptureOneCatalog, Confidence::High)],
        "dop" => vec![(SourceKind::DxoDop, Confidence::High)],
        "nksc" => vec![(SourceKind::NikonSidecar, Confidence::High)],
        "xmp" => detect_xmp(path),
        "nef" | "nrw" | "jpg" | "jpeg" | "tif" | "tiff" => {
            let nikon_raw = ext == "nef" || ext == "nrw";
            if crate::nikon::nksc::sidecar_of(path).is_some() || matches!(trailer_xmp(path), Ok(Some(_))) {
                vec![(SourceKind::NikonEmbedded, Confidence::High)]
            } else if nikon_raw {
                vec![(SourceKind::NikonEmbedded, Confidence::Medium)]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn detect_xmp(path: &Path) -> Vec<(SourceKind, Confidence)> {
    let Ok(bytes) = read_limited(path, MAX_XMP_PEEK) else { return Vec::new() };
    let Ok(packet) = XmpPacket::from_bytes(&bytes) else { return Vec::new() };
    let mut out = vec![(SourceKind::GenericXmp, if packet.declares(NS_LR) { Confidence::High } else { Confidence::Medium })];
    let tool = packet.text(NS_XMP, "CreatorTool").unwrap_or("").to_lowercase();
    if packet.declares(NS_NIKON_NINE) || packet.declares(NS_NIKON_AST) || packet.declares(crate::nikon::NS_NIKON_MDAT) {
        out.push((SourceKind::NikonSidecar, Confidence::Medium));
    }
    // a .dop beside the photo of this sidecar is structural evidence for DxO
    let stem = path.with_extension("");
    let has_dop = path.parent().map(|dir| {
        let stem = stem.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        fs::read_dir(dir).into_iter().flatten().flatten().take(MAX_ENTRIES).any(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.ends_with(".dop") && (n.starts_with(&format!("{stem}.")) || n == format!("{stem}.dop"))
        })
    });
    if has_dop == Some(true) {
        out.push((SourceKind::DxoXmp, Confidence::High));
    } else if tool.contains("dxo") || tool.contains("photolab") {
        out.push((SourceKind::DxoXmp, Confidence::Low));
    }
    if tool.contains("capture one") {
        out.push((SourceKind::CaptureOneXmp, Confidence::Medium));
    } else if packet.get(NS_PHOTOSHOP, "Urgency").is_some() && packet.get(NS_XMP, "Label").is_none() {
        out.push((SourceKind::CaptureOneXmp, Confidence::Low));
    }
    out
}
