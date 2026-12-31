//! The library as the engine's host ([`photo_meta::host::Host`]): installed once at start by the app and
//! `graineo-dev` (`rawdev::host::set(Arc::new(LibraryHost))`), so the engine reads stored data, settings and finished
//! images through the library without depending on it.

use photo_meta::host::{CatalogEntry, Host, LightroomData, OriginalFile, RecipePaths};
use photo_meta::export_meta::ExportFields;
use photo_meta::image::{GainMap, HdrInfo, Mapping, Properties};
use photo_meta::merge::Recipe;
use std::path::{Path, PathBuf};

/// The library's implementation of the engine's host.
pub struct LibraryHost;

/// The library for the engine: its threads work on what the user ordered (exports, a photo being opened).
fn library_of_a_job() -> rusqlite::Result<crate::db::Db> {
    let _job = crate::conn::as_job();
    crate::db::Db::standard()
}

impl Host for LibraryHost {
    fn data_dir(&self) -> PathBuf {
        crate::data_dir()
    }
    fn looks_dir(&self) -> PathBuf {
        crate::data_dir().join(crate::backup::LOOKS_DIR)
    }
    fn other_library(&self) -> bool {
        crate::backup_view::active().is_some() || crate::db_path() != crate::real_db_path()
    }
    fn setting(&self, key: &str) -> serde_json::Value {
        crate::settings::value(key)
    }
    fn set_setting(&self, key: &str, value: serde_json::Value) {
        crate::settings::set(key, value)
    }
    fn ai_denoise_model(&self) -> Option<PathBuf> {
        let d = &crate::module::AI_DENOISE;
        (crate::module::status(d).0 == crate::module::Status::Installed).then(|| crate::module::folder(d).join(crate::module::AI_DENOISE_MODEL))
    }
    fn lightroom_for(&self, image: &Path, copy: Option<&str>) -> LightroomData {
        let l = crate::store::lightroom_for(image, copy);
        LightroomData { develop: l.develop, orientation: l.orientation }
    }
    fn sidecar_text(&self, image: &Path) -> Option<String> {
        crate::xmp::text(&crate::xmp::path_to(image))
    }
    fn catalog_entries(&self, catalog: &Path, image: &Path) -> Result<Vec<CatalogEntry>, String> {
        Ok(crate::lr_develop::read(catalog, image)?.into_iter().map(|e| CatalogEntry { copy: e.copy, text: e.text, orientation: e.orientation }).collect())
    }
    fn fixed_lens(&self, camera: &str) -> Option<&'static str> {
        crate::exif::fixed_lens(camera)
    }
    fn merge_recipe_for_path(&self, path: &Path) -> Option<(Recipe, Vec<PathBuf>, String)> {
        crate::merge::recipe_for_path(path)
    }
    fn merge_recipe_of_file(&self, file: i64) -> Option<RecipePaths> {
        crate::merge::recipe_of_file(file)
    }
    fn merge_keys_for(&self, file: i64, settings: &[&str]) -> Option<Vec<String>> {
        crate::merge::keys_for(file, settings)
    }
    fn merge_all_virtual(&self) -> Option<Vec<(i64, Vec<PathBuf>)>> {
        crate::merge::all_virtual()
    }
    fn is_finished_image_extension(&self, ext: &str) -> bool {
        crate::is_finished_image_extension(ext)
    }
    fn image_properties(&self, path: &Path) -> Option<Properties> {
        crate::imageio::properties(path)
    }
    fn image_linear_full(&self, path: &Path) -> Option<(usize, usize, Vec<[f32; 3]>, u32)> {
        crate::imageio::linear_full(path)
    }
    fn image_linear_full_from(&self, bytes: &[u8]) -> Option<(usize, usize, Vec<[f32; 3]>)> {
        crate::imageio::linear_full_from(bytes)
    }
    fn image_linear_reduced_from(&self, bytes: &[u8], min_edge: usize) -> Option<photo_meta::image::Reduced> {
        crate::imageio::linear_reduced_from(bytes, min_edge)
    }
    fn image_linear_scaled_from(&self, bytes: &[u8], scale: usize) -> Option<photo_meta::image::Reduced> {
        crate::imageio::linear_scaled_from(bytes, scale)
    }
    fn image_hdr_info(&self, path: &Path) -> Option<HdrInfo> {
        crate::imageio::hdr_info(path)
    }
    fn image_gain_map(&self, path: &Path) -> Option<GainMap> {
        crate::imageio::gain_map(path)
    }
    fn append_gain_map(&self, target: &Path, original: &Path, mapping: Option<&Mapping>, quality: f32) -> Result<bool, String> {
        crate::imageio::append_gain_map(target, original, mapping, quality)
    }
    fn write_atomic(&self, target: &Path, content: &[u8]) -> std::io::Result<()> {
        crate::files::write_atomic(target, content)
    }
    fn export_library_fields(&self, image: i64, original: &Path, f: &mut ExportFields) -> Result<(), String> {
        let db = library_of_a_job().ok();
        // creator, copyright (and with "Alles" title and description): graineo's value, else the original's – also for
        // photos of a viewed folder (GitHub #5)
        let texts = crate::text_fields::for_export(db.as_ref().map(|d| &*d.conn), image, original, f.personal);
        f.creator = texts.creator;
        f.copyright = texts.copyright;
        f.texts = texts.extra;
        if f.personal {
            f.title = texts.title;
            f.description = texts.description;
        }
        let Some(db) = db.filter(|_| image > 0 && f.personal) else { return Ok(()) };
        // leaves (and parent terms, as chosen), never people, nothing of a branch marked "never export"
        let (parents, hierarchy) = crate::keywords::export_choices();
        let (subject, paths) = crate::keywords::export_lists(&db.conn, image, parents).map_err(|e| e.to_string())?;
        f.keywords = subject;
        if hierarchy {
            f.hierarchy = paths;
        }
        Ok(())
    }
    fn label_xmp_text(&self, n: u8) -> String {
        crate::label_names::active().xmp_text(n).to_string()
    }
    fn write_export_metadata(&self, target: &Path, original: &Path, fields: &ExportFields) -> Result<String, String> {
        crate::export_meta::write(target, original, fields)
    }
    fn export_metadata_in_memory(&self, jpeg: &[u8], original: &Path, fields: &ExportFields) -> Option<Result<(Vec<u8>, String), String>> {
        crate::export_meta::jpeg_in_memory(jpeg, original, fields)
    }
    fn export_may_replace(&self, target: &Path, image: i64, beside: bool) -> bool {
        crate::export_link::may_replace(library_of_a_job().ok().as_ref(), target, image, beside)
    }
    fn export_note_output(&self, written: &Path) {
        crate::export_outputs::note(written);
    }
    fn export_take_in(&self, written: &Path, image: i64) -> Result<(), String> {
        if image <= 0 || crate::backup_view::active().is_some() {
            return Ok(());
        }
        crate::export_pending::note(written, image)
    }
    fn export_batch_ended(&self) -> Result<(), String> {
        if crate::backup_view::active().is_some() {
            return Ok(());
        }
        let Ok(db) = library_of_a_job() else { return Ok(()) };
        crate::export_pending::settle(&db).map(|_| ())
    }
    fn trash(&self, target: &Path) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        let local = |files: &[PathBuf]| crate::trash_retry::delete_all_text(files);
        #[cfg(target_family = "wasm")]
        let local = |_: &[PathBuf]| Err::<(), String>("no trash in the browser".into());
        let db = library_of_a_job().ok();
        let root_of = |p: &Path| db.as_ref().and_then(|d| crate::pairs::root_of(d, p));
        let targets = crate::trash_batch::Targets { local: &local, is_network: &crate::network_trash::is_network, root_of: &root_of, day: crate::card_import::today() };
        crate::trash_batch::dispose_all(&[target.to_path_buf()], &targets).map(|_| ())
    }
    fn has_own_develop(&self, path: &Path) -> bool {
        if let Some(loc) = crate::store::locate(path) {
            return crate::store::develop_at(path, Some(loc), None).map_or(true, |e| e.is_some());
        }
        crate::xmp::read_develop(&crate::xmp::path_to(path)).map_or(true, |e| e.is_some())
    }
    fn small_preview_edge(&self) -> u32 {
        crate::preview::small()
    }
    fn camera_preview(&self, path: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
        let format = crate::format_from_extension(&path.to_string_lossy()).unwrap_or("DNG");
        let (img, _) = crate::preview::load(path, format, max).ok()?;
        Some((img.width(), img.height(), img.into_raw()))
    }
    fn original_gone(&self, path: &Path) -> Option<u8> {
        // (merged photos and photos of Apple Photos are no files at their path; they say themselves what is missing)
        if crate::apple_photos::in_photos_library(path) || crate::merge::recipe_for_path(path).is_some() {
            return None;
        }
        crate::location::original_gone(path)
    }
    fn in_photos_library(&self, path: &Path) -> bool {
        crate::apple_photos::in_photos_library(path)
    }
    fn photo_file(&self, path: &Path) -> Result<PathBuf, String> {
        crate::apple_versions::file_of(path)
    }
    fn original_name(&self, image: i64) -> Option<String> {
        let file = library_of_a_job().ok()?.file_of(image)?;
        crate::apple_originals::original_name(file)
    }
    fn original_source(&self, path: &Path, image: i64) -> Result<OriginalFile, String> {
        let file = library_of_a_job().ok().and_then(|d| d.file_of(image));
        if !crate::apple_photos::in_photos_library(path) {
            return Ok(OriginalFile::of(path, file));
        }
        // Apple Photos: the original (from iCloud if necessary), named as in Apple Photos (IMG_1234)
        let p = crate::apple_originals::original(path)?;
        let mut s = OriginalFile::of(&p, file);
        if let Some(n) = file.and_then(crate::apple_originals::original_name) {
            let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
            let stem = Path::new(&n).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(n);
            s.name = if ext.is_empty() { stem } else { format!("{stem}.{ext}") };
        }
        Ok(s)
    }
    fn original_of_image(&self, image: i64) -> Option<OriginalFile> {
        let d = library_of_a_job().ok()?;
        let f = d.file_of(image)?;
        Some(OriginalFile::of(&d.file_path(f)?, Some(f)))
    }
    fn export_original(&self, photo: &OriginalFile, pair: Option<&OriginalFile>, dir: &Path, sidecars: bool) -> Result<Vec<PathBuf>, String> {
        crate::original_export::export(library_of_a_job().ok().as_ref(), photo, pair, dir, sidecars)
    }
    fn check_write_target(&self, dir: &Path) -> Result<(), String> {
        crate::write_target::check(dir)
    }
    fn is_reserved_path(&self, path: &Path) -> bool {
        crate::merge::is_virtual_path(path)
    }
    fn side_path(&self, target: &Path) -> std::io::Result<PathBuf> {
        crate::files::side_path(target)
    }
    fn rename_no_replace(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        crate::files::rename_no_replace(from, to)
    }
    fn remove_file(&self, path: &Path) -> std::io::Result<()> {
        crate::files::remove_file(path)
    }
    fn focal_length_35mm(&self, path: &Path) -> Option<u32> {
        crate::exif_header::read(path).and_then(|h| h.focal_length_35mm)
    }
    fn write_export(&self, target: &Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::io::BufWriter::new(crate::files::retry_while_busy(target, || sysdirs::vfs::File::create(target))?);
        f.write_all(bytes)?;
        f.flush()?;
        f.into_inner().map_err(|e| e.into_error())?.sync_all()
    }
    fn stored_preview(&self, key: u64) -> Option<(u32, u32, Vec<u8>)> {
        use crate::preview::store::Kind;
        // the store by image ID: the offline copy if there is one, else the small preview
        let store = crate::preview::standard_store();
        // (a photo of the library by its image ID; one outside it, a folder viewed without the library, by its stand-in)
        for image in store.image_of_key(key).into_iter().chain([crate::preview::store::stand_in_id(key)]) {
            if let Some((img, _)) = store.read(image, Kind::Offline).or_else(|| store.read(image, Kind::Small)) {
                return Some((img.width(), img.height(), img.into_raw()));
            }
        }
        let cache = crate::preview::Cache::standard();
        let img = cache.read(key, cache.levels_of(key).into_iter().max()?)?;
        Some((img.width(), img.height(), img.into_raw()))
    }
    fn preview_upright(&self, path: &Path, format: &str, max: u32, orientation: Option<i64>) -> Result<photo_meta::host::PreviewRead, String> {
        read_preview(path, format, max, orientation)
    }
}

/// A library preview as the generator makes it ([`crate::preview::load_upright`]), as plain data for the engine's
/// host (also the preview reader of the browser's engine worker, which has no library of its own).
pub fn read_preview(path: &Path, format: &str, max: u32, orientation: Option<i64>) -> Result<photo_meta::host::PreviewRead, String> {
    let (img, m) = crate::preview::load_upright(path, format, max, orientation)?;
    Ok(photo_meta::host::PreviewRead { width: img.width(), height: img.height(), rgb: img.into_raw(), photo_width: m.width, photo_height: m.height, capture: m.capture, camera: m.camera })
}
