//! NX Studio sidecars: `NKSC_PARAM/<file with extension>.nksc` next to the photo.
//!
//! XMP with `mdat:rating`/`mdat:label` (or the older `nine:Rating`/`nine:Label`), and `ast:XMLPackets` holding
//! Base64-encoded XMP packets with `xmp:Rating`/`xmp:Label`. The top-level values win over the embedded packets.

use super::{keywords, NikonValues};
use crate::files::{collect, ext_lower, read_text};
use crate::generic_xmp::MAX_SIDECAR;
use crate::xmp::{XmpPacket, NS_NIKON_AST, NS_NIKON_SDC};
use crate::{Error, ForeignImport, ForeignPhoto, ForeignSource, Program, ReadOptions, Result, Storage, WarningCode};
use base64::Engine;
use std::path::{Path, PathBuf};

pub fn read(path: &Path, options: &ReadOptions) -> Result<ForeignImport> {
    let files = collect(path, options.recursive, &|p| ext_lower(p) == "nksc")?;
    let single = path.is_file();
    let mut import = ForeignImport::new(ForeignSource { program: Program::Nikon, version: None, catalog_id: None });
    for file in files {
        match read_values(&file, &mut import) {
            Ok((values, words)) => {
                let photo_path = photo_of(&file);
                let mut photo = ForeignPhoto::new(import.source.clone(), photo_path.to_string_lossy().into_owned(), photo_path, Storage::Sidecar);
                photo.value_sources.push(values.source("nksc"));
                apply(&mut photo, values);
                photo.keywords = words;
                import.photos.push(photo);
            }
            Err(e) if single => return Err(e),
            Err(e) => {
                import.skipped.unreadable_files += 1;
                import.warn(WarningCode::UnreadableFile, e.to_string());
            }
        }
    }
    Ok(import)
}

pub(crate) fn apply(photo: &mut ForeignPhoto, values: NikonValues) {
    photo.rating = values.rating;
    photo.flag = values.flag;
    photo.label = values.label.flatten();
}

/// The photo of a `.nksc`: `<dir>/NKSC_PARAM/X.NEF.nksc` → `<dir>/X.NEF`; elsewhere: same folder.
pub fn photo_of(nksc: &Path) -> PathBuf {
    let name = nksc.file_stem().map(|s| s.to_os_string()).unwrap_or_default();
    let dir = nksc.parent().unwrap_or(Path::new(""));
    let base = if dir.file_name().is_some_and(|d| d.eq_ignore_ascii_case("NKSC_PARAM")) { dir.parent().unwrap_or(dir) } else { dir };
    base.join(name)
}

/// The `.nksc` of a photo, if one exists.
pub fn sidecar_of(photo: &Path) -> Option<PathBuf> {
    let mut name = photo.file_name()?.to_os_string();
    name.push(".nksc");
    let p = photo.parent()?.join("NKSC_PARAM").join(name);
    p.is_file().then_some(p)
}

/// Rating/label of a `.nksc` (top-level values, then the embedded packets) and its keywords.
pub(crate) fn read_values(file: &Path, import: &mut ForeignImport) -> Result<(NikonValues, Vec<Vec<String>>)> {
    let text = read_text(file, MAX_SIDECAR)?;
    let packet = XmpPacket::parse(&text).map_err(|e| Error::malformed(file, e))?;
    if import.source.version.is_none() {
        let app = packet.text(NS_NIKON_SDC, "appname").or_else(|| packet.text(NS_NIKON_SDC, "AppName"));
        let ver = packet.text(NS_NIKON_SDC, "appversion").or_else(|| packet.text(NS_NIKON_SDC, "AppVersion"));
        import.source.version = match (app, ver) {
            (Some(a), Some(v)) => Some(format!("{a} {v}")),
            (a, v) => a.or(v).map(str::to_string),
        };
    }
    let mut values = NikonValues::from_packet(&packet, import);
    let mut words = keywords(&packet);
    for b64 in packet.list(NS_NIKON_AST, "XMLPackets") {
        let compact: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        match base64::engine::general_purpose::STANDARD.decode(compact.as_bytes()) {
            Ok(bytes) => match XmpPacket::from_bytes(&bytes) {
                Ok(p) => {
                    values = values.or(NikonValues::from_packet(&p, import));
                    if words.is_empty() {
                        words = keywords(&p);
                    }
                }
                Err(e) => import.warn(WarningCode::UnreadableFile, format!("{}: embedded packet: {e}", file.display())),
            },
            Err(_) => import.warn(WarningCode::UnreadableFile, format!("{}: XMLPackets is not Base64", file.display())),
        }
    }
    Ok((values, words))
}
