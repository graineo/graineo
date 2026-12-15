//! DxO PhotoLab `.dop` sidecars (`<file with extension>.dop`, e.g. `_DSC0001.ARW.dop`).
//!
//! Content is a Lua table literal (seen in PhotoLab 10, format "21.0"):
//! `Sidecar = { Date, Software, Source = { CafId, Items = { {…}, {…} }, Uuid }, Version }`.
//! `Items[0]` is the master, further items are virtual copies (each with its own `Uuid`). Per item:
//! `Rating` 0–5; `ShouldProcess` 0 = pick, 1 = reject, 2 = none; `ColorLabel` one of
//! Red/Orange/Yellow/Green/Blue/Pink/Purple (missing = none); `Keywords` table; `Albums` string; `ShotDate`,
//! `CreationDate`. Only fields directly on the item count: `Label = "Red"` inside the HSL settings is **not** a
//! color label.
//!
//! **[unconfirmed]**: the form of `Keywords` entries (seen empty in real files; read as strings, `|` = hierarchy)
//! and of `Albums` with several albums (read as one album name).
//! Facts from minodisk/handpic `dop.rs` and fixtures (Apache-2.0), used as format description only.

use super::lua::{self, LuaValue};
use crate::files::{collect, ext_lower, read_text};
use crate::{label, leaf_keywords, time::CaptureTime, Error, Flag, ForeignCollection, CollectionKind, ForeignImport, ForeignPhoto, ForeignSource, Program, ReadOptions, Result, Storage, WarningCode};
use std::path::{Path, PathBuf};

/// `.dop` files above this size are refused (real ones are a few hundred KB at most).
pub const MAX_DOP: u64 = 32 * 1024 * 1024;

pub fn read(path: &Path, options: &ReadOptions) -> Result<ForeignImport> {
    let files = collect(path, options.recursive, &|p| ext_lower(p) == "dop")?;
    let single = path.is_file();
    let mut import = ForeignImport::new(ForeignSource { program: Program::DxoPhotoLab, version: None, catalog_id: None });
    for file in files {
        match read_file(&file, options, &mut import) {
            Ok(()) => {}
            Err(e) if single => return Err(e),
            Err(e) => {
                import.skipped.unreadable_files += 1;
                import.warn(WarningCode::UnreadableFile, e.to_string());
            }
        }
    }
    let mut albums: Vec<ForeignCollection> = Vec::new();
    for c in import.photos.iter().flat_map(|p| p.collections.iter()) {
        if !albums.contains(c) {
            albums.push(c.clone());
        }
    }
    albums.sort_by(|a, b| a.path.cmp(&b.path));
    import.collections = albums;
    Ok(import)
}

fn read_file(file: &Path, options: &ReadOptions, import: &mut ForeignImport) -> Result<()> {
    let text = read_text(file, MAX_DOP)?;
    let root = lua::parse(&text).map_err(|e| Error::malformed(file, e))?;
    let sidecar = root.field("Sidecar").ok_or_else(|| Error::malformed(file, "no Sidecar table"))?;
    let items = sidecar.field("Source").and_then(|s| s.field("Items")).map(|i| i.items()).unwrap_or_default();
    if items.is_empty() {
        return Err(Error::malformed(file, "no Source.Items"));
    }
    if import.source.version.is_none() {
        let software = sidecar.field("Software").and_then(LuaValue::as_str);
        let format = sidecar.field("Version").and_then(LuaValue::as_str);
        import.source.version = match (software, format) {
            (Some(s), Some(f)) => Some(format!("{s} (format {f})")),
            (Some(s), None) => Some(s.to_string()),
            (None, f) => f.map(|f| format!("format {f}")),
        };
    }
    // the photo: the .dop name minus ".dop"
    let photo_path: PathBuf = file.with_extension("");
    let online = photo_path.is_file();
    for (index, item) in items.iter().enumerate() {
        if index > 0 && !options.all_variants {
            import.skipped.other_variants += 1;
            continue;
        }
        let key = item.field("Uuid").and_then(LuaValue::as_str).map(str::to_string).unwrap_or_else(|| format!("{}#{index}", photo_path.display()));
        let mut photo = ForeignPhoto::new(import.source.clone(), key, photo_path.clone(), Storage::Sidecar);
        photo.online = online;
        photo.variant_index = Some(index as u32);
        photo.is_virtual_copy = index > 0;
        photo.rating = item.field("Rating").and_then(LuaValue::as_int).and_then(|r| match r {
            0..=5 => Some(r as u8),
            _ => {
                import.warn(WarningCode::ValueOutOfRange, format!("rating {r} ignored"));
                None
            }
        });
        photo.flag = match item.field("ShouldProcess").and_then(LuaValue::as_int) {
            Some(0) => Some(Flag::Pick),
            Some(1) => Some(Flag::Reject),
            Some(2) | None => None,
            Some(other) => {
                import.warn(WarningCode::ValueOutOfRange, format!("ShouldProcess {other} read as no flag"));
                None
            }
        };
        photo.label = item.field("ColorLabel").and_then(LuaValue::as_str).and_then(|t| label::from_text(Program::DxoPhotoLab, t));
        let words: Vec<Vec<String>> = item
            .field("Keywords")
            .map(|k| k.items())
            .unwrap_or_default()
            .into_iter()
            .filter_map(LuaValue::as_str)
            .map(|k| k.split('|').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
            .filter(|p| !p.is_empty())
            .collect();
        photo.keywords = leaf_keywords(words);
        if let Some(album) = item.field("Albums").and_then(LuaValue::as_str).map(str::trim).filter(|a| !a.is_empty()) {
            photo.collections.push(ForeignCollection { path: vec![album.to_string()], kind: CollectionKind::Album, rule: None });
            import.warn(WarningCode::Unconfirmed, "DxO Albums field read as one album name");
        }
        photo.capture_time = item.field("ShotDate").and_then(LuaValue::as_str).and_then(CaptureTime::parse);
        photo.caption = item.field("IPTC").and_then(|i| i.field("contentDescription")).and_then(LuaValue::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        import.photos.push(photo);
    }
    Ok(())
}
