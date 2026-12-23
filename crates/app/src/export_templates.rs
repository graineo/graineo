//! Export templates: naming rules (pattern, number, subfolder, existing files) plus format, colour space and size of
//! the export dialog, and what happens afterwards. One JSON file per template in `<data_dir>/export-templates/<slug>.json` (English keys, format id
//! and version), like the print templates. A broken file is skipped, never fatal.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use engine::export_names::Naming;

/// Format id of a template file.
pub const FORMAT: &str = "graineo-export-template";
pub const VERSION: u32 = 1;
/// Folder of the templates inside the data folder.
pub const FOLDER: &str = "export-templates";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub format: String,
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub naming: Naming,
    /// output format; `None`: the template leaves it as it is
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_format: Option<develop::export::Format>,
    /// export the originals unchanged
    #[serde(default)]
    pub original: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_space: Option<graineo_color::Space>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_size: Option<bool>,
    /// `develop::export::OutputSize` as stored in the settings (read with `OutputSize::from_json`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<serde_json::Value>,
    /// resampling filter key (`develop::resize::ResizeFilter::key`); `None`: the template leaves the choice as it is
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resize: Option<String>,
    /// "Limit file size" (`exportOptions.fileSizeLimit`); `None` (templates before 1.9): applied as off
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size_limit: Option<develop::size_fit::SizeLimit>,
    /// export folder; `None` (also every template of earlier versions): the template keeps the current folder
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// what happens after the export (`export_after::After`); `None` (templates before 1.9.3): left as it is
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<crate::export_after::After>,
    /// the program for "open with"; `None`: the current program stays
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_with: Option<String>,
    /// metadata level; `None` (templates before 1.9.4): left as it is
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<develop::export::Metadata>,
    /// write the location; `None` (templates before 1.9.4): left as it is
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gps: Option<bool>,
    /// quality of the Sigma development; `None` (templates before 1.9.4): left as it is
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<develop::export::Engine>,
    /// output sharpening; `None` (templates before 1.9.4): left as it is
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharpen: Option<develop::output_sharpen::OutputSharpen>,
    /// the watermark (a preset's values; the image lives in `<data>/watermarks/images`); `None` (templates before
    /// 1.12): off
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark: Option<watermark::Spec>,
}

impl Template {
    pub fn new(name: &str, naming: Naming) -> Template {
        Template { format: FORMAT.into(), version: VERSION, name: name.trim().to_string(), naming, file_format: None, original: false, color_space: None, limit_size: None, size: None, resize: None, file_size_limit: None, dir: None, after: None, open_with: None, metadata: None, gps: None, engine: None, sharpen: None, watermark: None }
    }

    pub fn from_json(text: &str) -> Result<Template, String> {
        let t: Template = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if t.format != FORMAT {
            return Err(format!("not an export template: {}", t.format));
        }
        if t.version > VERSION {
            return Err(format!("template version {} is newer than this program", t.version));
        }
        if t.name.trim().is_empty() {
            return Err("template without a name".into());
        }
        Ok(t)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("template serialises")
    }

    /// The resampling filter, if the template has one.
    pub fn resize_filter(&self) -> Option<develop::resize::ResizeFilter> {
        self.resize.as_deref().and_then(develop::resize::ResizeFilter::from_key)
    }

    /// The output size, if the template has one.
    pub fn output_size(&self) -> Option<develop::export::OutputSize> {
        self.size.clone().and_then(|v| develop::export::OutputSize::from_json(v).ok())
    }
}

/// Is the stored folder of a template there? Checked on a helper thread with a short wait, so a sleeping network
/// drive cannot freeze the window. The error is a German phrase for the message ("nicht erreichbar", …).
pub fn folder_reachable(dir: &Path) -> Result<(), &'static str> {
    folder_reachable_within(dir, std::time::Duration::from_millis(400))
}

fn folder_reachable_within(dir: &Path, wait: std::time::Duration) -> Result<(), &'static str> {
    // a relative folder (hand-edited file) would be taken relative to wherever the app was started
    if !dir.is_absolute() {
        return Err("ist kein erlaubtes Ziel");
    }
    library::write_target::check(dir).map_err(|_| "ist kein erlaubtes Ziel")?;
    let (tx, rx) = std::sync::mpsc::channel();
    let d = dir.to_path_buf();
    sysdirs::thread::Builder::new().name("export-template-folder".into()).spawn(move || {
        let _ = tx.send(d.is_dir());
    }).map_err(|_| "nicht erreichbar")?;
    match rx.recv_timeout(wait) {
        Ok(true) => Ok(()),
        Ok(false) => Err("nicht erreichbar"),
        Err(_) => Err("antwortet nicht"),
    }
}

pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER)
}

fn path_of(data_dir: &Path, name: &str) -> PathBuf {
    folder(data_dir).join(format!("{}.json", print::template::slug(name)))
}

/// The templates (sorted by name); unreadable or broken files are skipped.
pub fn load_all(data_dir: &Path) -> Vec<(PathBuf, Template)> {
    let mut ok = Vec::new();
    let dir = folder(data_dir);
    let Ok(names) = sysdirs::vfs::list_dir(&dir) else { return ok };
    for (name, is_dir) in names {
        let p = dir.join(name);
        if !is_dir && p.extension().is_some_and(|x| x == "json") && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            if let Ok(t) = sysdirs::vfs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| Template::from_json(&t)) {
                ok.push((p, t));
            }
        }
    }
    ok.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
    ok
}

/// The file a template named `name` would replace, if there is one ([`save`] replaces it, so the caller asks first).
pub fn existing(data_dir: &Path, name: &str) -> Option<PathBuf> {
    let p = path_of(data_dir, name);
    sysdirs::vfs::symlink_metadata(&p).is_ok().then_some(p)
}

/// Save a template under its name (unique side file, then rename: a crash never leaves half a template, no planted link is followed).
pub fn save(data_dir: &Path, t: &Template) -> std::io::Result<PathBuf> {
    let dir = folder(data_dir);
    sysdirs::vfs::create_dir_all(&dir)?;
    let path = path_of(data_dir, &t.name);
    library::files::write_atomic(&path, t.to_json().as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::export_names::{Collision, Subfolder};

    fn tmp() -> PathBuf {
        let d = sysdirs::temp_dir().join(format!("graineo-export-templates-{}-{}", sysdirs::process::id(), sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).unwrap().as_nanos()));
        sysdirs::vfs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    #[test]
    fn save_ignores_planted_link_at_old_side_name() {
        let d = tmp();
        let foreign = d.join("fremd.txt");
        std::fs::write(&foreign, b"fremd").unwrap();
        let t = Template::new("Planted", Naming::default());
        let dir = folder(&d);
        std::fs::create_dir_all(&dir).unwrap();
        let slug = print::template::slug(&t.name);
        std::os::unix::fs::symlink(&foreign, dir.join(format!(".{slug}.json.part"))).unwrap();
        let p = save(&d, &t).unwrap();
        assert_eq!(std::fs::read(&foreign).unwrap(), b"fremd");
        assert!(p.exists());
    }

    #[test]
    fn file_size_limit_and_webp_round_trip() {
        use develop::size_fit::{SizeLimit, SizeUnit};
        let d = tmp();
        let mut t = Template::new("Forum", Naming::default());
        t.file_format = Some(develop::export::Format::Webp { quality: 77, lossless: false });
        t.file_size_limit = Some(SizeLimit { on: true, amount: 500.0, unit: SizeUnit::Kb });
        let p = save(&d, &t).unwrap();
        assert!(sysdirs::vfs::read_to_string(&p).unwrap().contains("\"fileSizeLimit\""));
        assert_eq!(load_all(&d), vec![(p, t)]);
        // a template of 1.8 (no field) still loads
        let old = Template::from_json(&format!(r#"{{"format":"{FORMAT}","version":1,"name":"alt"}}"#)).unwrap();
        assert_eq!(old.file_size_limit, None);
    }

    /// "Danach" and the program travel with the template; a template of 1.9.2 leaves them as they are.
    #[test]
    fn after_export_round_trip() {
        use crate::export_after::After;
        let d = tmp();
        let mut t = Template::new("Diashow", Naming::default());
        t.after = Some(After::OpenWith);
        t.open_with = Some(r"C:\Program Files (x86)\FastStone Image Viewer\FSViewer.exe".into());
        let p = save(&d, &t).unwrap();
        let text = sysdirs::vfs::read_to_string(&p).unwrap();
        assert!(text.contains("\"after\": \"openWith\"") && text.contains("\"openWith\": "), "{text}");
        assert_eq!(load_all(&d), vec![(p, t)]);
        let old = Template::from_json(&format!(r#"{{"format":"{FORMAT}","version":1,"name":"alt","dir":"/x"}}"#)).unwrap();
        assert_eq!((old.after, old.open_with), (None, None));
    }

    #[test]
    fn save_load_replace_and_broken_files() {
        let d = tmp();
        assert!(load_all(&d).is_empty());
        let mut t = Template::new("Web klein", Naming { pattern: "{date}_{n:3}".into(), start: 1, subfolder: Subfolder::Date, collision: Collision::Skip, ..Default::default() });
        t.file_format = Some(develop::export::Format::Jpeg { quality: 80 });
        t.limit_size = Some(true);
        t.size = serde_json::to_value(develop::export::OutputSize::LongEdge(2048)).ok();
        let p = save(&d, &t).unwrap();
        assert_eq!(p, d.join("export-templates/web-klein.json"));
        let text = sysdirs::vfs::read_to_string(&p).unwrap();
        for key in ["\"naming\"", "\"pattern\"", "\"fileFormat\"", "\"limitSize\"", "\"collision\": \"skip\""] {
            assert!(text.contains(key), "{key} in {text}");
        }
        assert_eq!(load_all(&d), vec![(p.clone(), t.clone())]);
        assert_eq!(load_all(&d)[0].1.output_size(), Some(develop::export::OutputSize::LongEdge(2048)));
        assert_eq!(existing(&d, "web KLEIN"), Some(p.clone()));
        assert_eq!(load_all(&d)[0].1.file_size_limit, None, "a template without the field loads");
        // broken files, foreign formats and newer versions are skipped
        sysdirs::vfs::write(d.join("export-templates/kaputt.json"), "{ nicht json").unwrap();
        sysdirs::vfs::write(d.join("export-templates/fremd.json"), r#"{"format":"x","version":1,"name":"x"}"#).unwrap();
        sysdirs::vfs::write(d.join("export-templates/neu.json"), format!(r#"{{"format":"{FORMAT}","version":99,"name":"neu"}}"#)).unwrap();
        assert_eq!(load_all(&d).len(), 1);
        // a minimal file: everything else default
        sysdirs::vfs::write(d.join("export-templates/min.json"), format!(r#"{{"format":"{FORMAT}","version":1,"name":"Min"}}"#)).unwrap();
        let all = load_all(&d);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].1.naming, Naming::default());
        assert_eq!(all[0].1.dir, None, "a template of earlier versions keeps the current folder");
        sysdirs::vfs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn folder_target_and_custom_subfolder_round_trip() {
        let d = tmp();
        let naming = Naming { subfolder: Subfolder::Custom, subfolder_text: "Export/{date:YYYY}".into(), beside: true, ..Default::default() };
        let mut t = Template::new("Neben Original", naming);
        t.dir = Some("/Volumes/NAS/Export".into());
        let p = save(&d, &t).unwrap();
        let text = sysdirs::vfs::read_to_string(&p).unwrap();
        for key in ["\"dir\": \"/Volumes/NAS/Export\"", "\"beside\": true", "\"subfolderText\": \"Export/{date:YYYY}\"", "\"subfolder\": \"custom\""] {
            assert!(text.contains(key), "{key} in {text}");
        }
        assert_eq!(load_all(&d), vec![(p, t)]);
        sysdirs::vfs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn template_folder_check() {
        let d = tmp();
        assert_eq!(folder_reachable(&d), Ok(()));
        assert_eq!(folder_reachable(&d.join("fehlt")), Err("nicht erreichbar"));
        // hand-edited templates: relative folders and folders inside another program's library are refused
        assert_eq!(folder_reachable(Path::new(".")), Err("ist kein erlaubtes Ziel"));
        assert_eq!(folder_reachable(Path::new("../Export")), Err("ist kein erlaubtes Ziel"));
        assert_eq!(folder_reachable(&d.join("Photos Library.photoslibrary/originals")), Err("ist kein erlaubtes Ziel"));
        sysdirs::vfs::remove_dir_all(d).unwrap();
    }
}
