//! Logic of the placeholder editor, without a window: the stored pattern text (`{YYYY}/{YYYY}-{MM}-{DD}` for import
//! subfolders, `{name}_{date}_{n:3}` for export names) split into text and marks and joined again, the offered
//! placeholders per kind, their value at an example photo, the resolved result and the checks shown below the field.
//!
//! The stored format does not change: import subfolders as [`library::folder_pattern`] reads them, export names and
//! folders as [`engine::export_names`] reads them. Anything that is not a known placeholder stays text.

use crate::lr::TokenGroup;
use engine::export_names as en;
use library::folder_pattern as fp;
use library::name_pattern as np;

/// What a pattern names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// subfolders of an import (`/` separates folders)
    ImportFolder,
    /// file name of an export (without extension)
    ExportName,
    /// subfolder of an export (`/` separates folders)
    ExportFolder,
    /// file name of an import or of a renamed photo (without extension, [`library::name_pattern`])
    PhotoName,
    /// text of the watermark of an export (any characters; `{c}`, `{year}`, `{creator}` …, see `watermark::text`)
    Watermark,
}

impl Kind {
    /// May the pattern make folders (`/` is a separator, not a replaced character)?
    pub fn folders(self) -> bool {
        !matches!(self, Kind::ExportName | Kind::PhotoName | Kind::Watermark)
    }
}

/// One offered placeholder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placeholder {
    /// as stored, e.g. `{YYYY}`, `{date:YYYYMMDD}`, `{n:3}`
    pub code: &'static str,
    /// name of the mark (German key)
    pub label: &'static str,
    pub group: TokenGroup,
}

const fn ph(code: &'static str, label: &'static str, group: TokenGroup) -> Placeholder {
    Placeholder { code, label, group }
}

const IMPORT: [Placeholder; 9] = [
    ph("{YYYY}", "Jahr", TokenGroup::Date),
    ph("{YY}", "Jahr kurz", TokenGroup::Date),
    ph("{MM}", "Monat", TokenGroup::Date),
    ph("{MMM}", "Monatsname", TokenGroup::Date),
    ph("{DD}", "Tag", TokenGroup::Date),
    ph("{Camera}", "Kamera", TokenGroup::Camera),
    ph("{Make}", "Hersteller", TokenGroup::Camera),
    ph("{Sensor}", "Sensor", TokenGroup::Camera),
    ph("{Serial}", "Seriennr.", TokenGroup::Camera),
];

const PHOTO_NAME: [Placeholder; 12] = [
    ph("{name}", "Originalname", TokenGroup::Name),
    ph("{YYYY}", "Jahr", TokenGroup::Date),
    ph("{YY}", "Jahr kurz", TokenGroup::Date),
    ph("{MM}", "Monat", TokenGroup::Date),
    ph("{MMM}", "Monatsname", TokenGroup::Date),
    ph("{DD}", "Tag", TokenGroup::Date),
    ph("{hhmmss}", "Uhrzeit", TokenGroup::Date),
    ph("{Camera}", "Kamera", TokenGroup::Camera),
    ph("{Make}", "Hersteller", TokenGroup::Camera),
    ph("{Sensor}", "Sensor", TokenGroup::Camera),
    ph("{Serial}", "Seriennr.", TokenGroup::Camera),
    ph("{n:3}", "Nummer", TokenGroup::Number),
];

const EXPORT: [Placeholder; 14] = [
    ph("{name}", "Originalname", TokenGroup::Name),
    ph("{title}", "Titel", TokenGroup::Name),
    ph("{mono}", "„_mono“ bei S/W", TokenGroup::Name),
    ph("{date}", "Datum", TokenGroup::Date),
    ph("{date:YYYYMMDD}", "Datum kompakt", TokenGroup::Date),
    ph("{date:YYYY}", "Jahr", TokenGroup::Date),
    ph("{date:YY}", "Jahr kurz", TokenGroup::Date),
    ph("{date:MM}", "Monat", TokenGroup::Date),
    ph("{date:DD}", "Tag", TokenGroup::Date),
    ph("{date:hhmmss}", "Uhrzeit", TokenGroup::Date),
    ph("{camera}", "Kamera", TokenGroup::Camera),
    ph("{n:3}", "Nummer", TokenGroup::Number),
    // only offered while the view shows chapters ([`chapters_offered`])
    ph("{chapter}", "Kapitel", TokenGroup::Name),
    ph("{chapter_no:2}", "Kapitelnummer", TokenGroup::Number),
];

/// Does the view show a collection with chapters (then the chapter placeholders are offered)? Published by the library.
static CHAPTERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_chapters_offered(on: bool) {
    CHAPTERS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Are the chapter placeholders offered in the palette?
pub fn chapters_offered() -> bool {
    CHAPTERS.load(std::sync::atomic::Ordering::Relaxed)
}

/// A placeholder of the chapters (offered only where the view has chapters).
pub fn is_chapter_placeholder(code: &str) -> bool {
    code.starts_with("{chapter")
}

const WATERMARK: [Placeholder; 8] = [
    ph("{c}", "©", TokenGroup::Name),
    ph("{year}", "Jahr", TokenGroup::Date),
    ph("{creator}", "Urheber", TokenGroup::Name),
    ph("{copyright}", "Copyright", TokenGroup::Name),
    ph("{name}", "Originalname", TokenGroup::Name),
    ph("{title}", "Titel", TokenGroup::Name),
    ph("{date}", "Datum", TokenGroup::Date),
    ph("{camera}", "Kamera", TokenGroup::Camera),
];

/// The placeholders offered for `kind`, in palette order.
pub fn catalog(kind: Kind) -> &'static [Placeholder] {
    match kind {
        Kind::ImportFolder => &IMPORT,
        Kind::PhotoName => &PHOTO_NAME,
        Kind::Watermark => &WATERMARK,
        Kind::ExportName | Kind::ExportFolder => &EXPORT,
    }
}

/// Is `code` (with braces) a placeholder of `kind`?
pub fn is_placeholder(kind: Kind, code: &str) -> bool {
    let Some(inner) = code.strip_prefix('{').and_then(|c| c.strip_suffix('}')) else { return false };
    match kind {
        Kind::Watermark => watermark::text::is_placeholder(code),
        Kind::PhotoName => np::is_placeholder(code),
        Kind::ImportFolder => fp::PLACEHOLDERS.contains(&code) || fp::CAMERA_PLACEHOLDERS.iter().any(|t| t.eq_ignore_ascii_case(code)),
        Kind::ExportName | Kind::ExportFolder => {
            let (key, arg) = match inner.split_once(':') {
                Some((k, a)) => (k.trim(), Some(a)),
                None => (inner.trim(), None),
            };
            match key {
                "name" | "mono" | "camera" | "title" | "chapter" => arg.is_none(),
                "date" => true,
                "n" | "chapter_no" => arg.is_none_or(|a| a.trim().parse::<usize>().is_ok()),
                _ => false,
            }
        }
    }
}

/// Mark of a stored placeholder: (label, group). A form not in the palette gets the label of its key (`{n:5}` →
/// "Nummer", `{date:YYYY-MM}` → "Datum").
pub fn describe(kind: Kind, code: &str) -> (&'static str, TokenGroup) {
    if let Some(p) = catalog(kind).iter().find(|p| p.code.eq_ignore_ascii_case(code)) {
        return (p.label, p.group);
    }
    let inner = code.trim_matches(['{', '}']);
    match inner.split(':').next().unwrap_or("") {
        "n" => ("Nummer", TokenGroup::Number),
        "chapter_no" => ("Kapitelnummer", TokenGroup::Number),
        "date" => ("Datum", TokenGroup::Date),
        _ => ("Platzhalter", TokenGroup::Name),
    }
}

/// A pattern as the editor holds it: texts and marks alternate, starting and ending with a text (which may be empty,
/// so the cursor has a place before, between and after the marks). `texts.len() == marks.len() + 1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub texts: Vec<String>,
    /// stored codes of the marks, e.g. `{YYYY}`
    pub marks: Vec<String>,
}

impl Pattern {
    /// Split stored text: every known placeholder becomes a mark, everything else (also an unknown `{word}`) is text.
    pub fn parse(kind: Kind, stored: &str) -> Pattern {
        let mut texts = vec![String::new()];
        let mut marks = Vec::new();
        let mut rest = stored;
        while let Some(open) = rest.find('{') {
            let Some(len) = rest[open..].find('}') else { break };
            let code = &rest[open..open + len + 1];
            let text = texts.last_mut().expect("never empty");
            text.push_str(&rest[..open]);
            if is_placeholder(kind, code) {
                marks.push(code.to_string());
                texts.push(String::new());
            } else {
                text.push_str(code);
            }
            rest = &rest[open + len + 1..];
        }
        texts.last_mut().expect("never empty").push_str(rest);
        Pattern { texts, marks }
    }

    /// The stored text.
    pub fn join(&self) -> String {
        let mut out = String::new();
        for (i, t) in self.texts.iter().enumerate() {
            out.push_str(t);
            if let Some(m) = self.marks.get(i) {
                out.push_str(m);
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty() && self.texts.iter().all(|t| t.trim().is_empty())
    }

    /// Insert the mark `code` into text `text` at character `at`; returns where the cursor goes (the text after it, at 0).
    pub fn insert(&mut self, text: usize, at: usize, code: &str) -> (usize, usize) {
        let text = text.min(self.texts.len() - 1);
        let t = &self.texts[text];
        let byte = t.char_indices().nth(at).map(|(i, _)| i).unwrap_or(t.len());
        let after = t[byte..].to_string();
        self.texts[text].truncate(byte);
        self.texts.insert(text + 1, after);
        self.marks.insert(text, code.to_string());
        (text + 1, 0)
    }

    /// Remove mark `i`; its texts join. Returns where the cursor goes (text, character).
    pub fn remove(&mut self, i: usize) -> (usize, usize) {
        if i >= self.marks.len() {
            return (self.texts.len() - 1, self.texts.last().map(|t| t.chars().count()).unwrap_or(0));
        }
        self.marks.remove(i);
        let after = self.texts.remove(i + 1);
        let at = self.texts[i].chars().count();
        self.texts[i].push_str(&after);
        (i, at)
    }

    /// Put `code` in place of mark `i`.
    pub fn replace(&mut self, i: usize, code: &str) {
        if let Some(m) = self.marks.get_mut(i) {
            *m = code.to_string();
        }
    }
}

/// Digits of a number mark (`{n}` = 1, `{n:3}` = 3); `None` for other marks.
pub fn number_digits(code: &str) -> Option<usize> {
    en::number_digits(code).or_else(|| np::number_digits(code))
}

/// A number mark with `digits` digits.
pub fn with_digits(digits: usize) -> String {
    format!("{{n:{}}}", digits.clamp(1, 9))
}

/// The marks offered in the menu "Ersetzen durch …" of mark `code`: the other placeholders of its group.
pub fn alternatives(kind: Kind, code: &str) -> Vec<Placeholder> {
    let (_, group) = describe(kind, code);
    catalog(kind).iter().filter(|p| p.group == group && !p.code.eq_ignore_ascii_case(code) && p.group != TokenGroup::Number).copied().collect()
}

/// An example photo: what the placeholders read from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
    /// file name with extension
    pub file: String,
    /// capture time `YYYY-MM-DDThh:mm:ss`
    pub capture: Option<String>,
    pub camera: fp::CameraVars,
    pub title: Option<String>,
    pub mono: bool,
    /// chapter (number, title) of the photo in the collection shown
    pub chapter: Option<(u32, String)>,
    /// creator and copyright notice of the photo (the watermark placeholders `{creator}`, `{copyright}`)
    pub creator: Option<String>,
    pub copyright: Option<String>,
}

impl Sample {
    fn day(&self) -> &str {
        self.capture.as_deref().and_then(|c| c.get(..10)).unwrap_or("")
    }
    fn stem(&self) -> &str {
        std::path::Path::new(&self.file).file_stem().and_then(|s| s.to_str()).unwrap_or(&self.file)
    }
    fn info(&self) -> en::Info {
        let known = self.camera.camera != library::camera_names::UNKNOWN;
        en::Info { stem: self.stem().into(), mono: self.mono, capture: self.capture.clone(), camera: known.then(|| self.camera.camera.clone()), title: self.title.clone(), chapter: self.chapter.as_ref().map(|c| c.1.clone()), chapter_no: self.chapter.as_ref().map(|c| c.0), folder: None, source_dir: None }
    }
    fn name_source(&self, number: u32) -> np::Photo<'_> {
        np::Photo { stem: self.stem(), capture: self.capture.as_deref(), camera: &self.camera, number: u64::from(number) }
    }
    /// Does the photo lack what `pattern` needs? (German reason key: "ohne Aufnahmedatum", "ohne Kameranamen")
    pub fn unusual(&self, kind: Kind, pattern: &str) -> Option<&'static str> {
        let p = pattern.to_ascii_lowercase();
        if kind == Kind::Watermark {
            return None;
        }
        let uses_date = match kind {
            Kind::ImportFolder => fp::PLACEHOLDERS.iter().any(|t| p.contains(&t.to_ascii_lowercase())),
            Kind::PhotoName => np::uses_date(pattern),
            _ => p.contains("{date"),
        };
        let uses_camera = match kind {
            Kind::ImportFolder => fp::uses_camera(pattern),
            Kind::PhotoName => np::uses_camera(pattern),
            _ => p.contains("{camera}"),
        };
        if uses_date && !self.capture.as_deref().is_some_and(|c| is_day(c.get(..10).unwrap_or(""))) {
            Some("ohne Aufnahmedatum")
        } else if uses_camera && self.camera.camera == library::camera_names::UNKNOWN {
            Some("ohne Kameranamen")
        } else {
            None
        }
    }
}

/// `YYYY-MM-DD`?
fn is_day(t: &str) -> bool {
    t.len() == 10 && t.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
}

/// Value of placeholder `code` at `sample` (palette: "Jahr 2026"); empty when the photo has none.
pub fn value_of(kind: Kind, code: &str, sample: &Sample) -> String {
    match kind {
        Kind::ImportFolder => fp::parts_for(code, sample.day(), &sample.camera).join("/"),
        // as a folder part: an empty value stays empty (a name would fall back to the original name)
        Kind::ExportName | Kind::ExportFolder => en::render_folder(code, &sample.info(), 1).to_string_lossy().into_owned(),
        Kind::PhotoName => np::value(code, &sample.name_source(1)).unwrap_or_default(),
        Kind::Watermark => watermark_text(code, sample),
    }
}

/// The watermark text `pattern` at `sample`.
fn watermark_text(pattern: &str, sample: &Sample) -> String {
    let stem = sample.stem().to_string();
    let known = sample.camera.camera != library::camera_names::UNKNOWN;
    let f = watermark::text::Fields {
        name: &stem,
        title: sample.title.as_deref(),
        capture: sample.capture.as_deref(),
        camera: known.then_some(sample.camera.camera.as_str()),
        creator: sample.creator.as_deref(),
        copyright: sample.copyright.as_deref(),
        keep_authors: false,
        current_year: current_year(),
    };
    watermark::text::fill(pattern, &f)
}

/// The current year (for `{year}` of a photo without a capture date).
pub fn current_year() -> i32 {
    // days since 1970 to the civil year (no date crate needed for a year)
    let secs = sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    (if mp < 10 { y } else { y + 1 }) as i32
}

/// The resolved result of `pattern` at `sample` (`number` = its `{n}`): import "2026/2026-12-14/DP3M0454.X3F" relative
/// to the target, export or photo name "DP3M0454_001" (without extension) or export folder "Export/2026".
pub fn resolve(kind: Kind, pattern: &str, sample: &Sample, number: u32) -> String {
    match kind {
        Kind::ImportFolder => {
            let folder = fp::parts_for(pattern, sample.day(), &sample.camera).join("/");
            if folder.is_empty() { sample.file.clone() } else { format!("{folder}/{}", sample.file) }
        }
        Kind::ExportName => en::render(pattern, &sample.info(), number),
        Kind::PhotoName => np::stem_for(pattern, &sample.name_source(number)),
        Kind::Watermark => watermark_text(pattern, sample),
        Kind::ExportFolder => en::render_folder(pattern, &sample.info(), number).to_string_lossy().replace('\\', "/"),
    }
}

/// A finding of the check line below the field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Issue {
    /// nothing left: "Fertig" is locked
    Empty,
    /// photos that would get a name another photo has already (a number is added)
    SameNames(usize),
    /// typed characters that are replaced (by `_`)
    Replaced(Vec<char>),
    /// `{word}` that is no placeholder (stays text)
    Unknown(Vec<String>),
}

impl Issue {
    /// Does the finding lock "Fertig"?
    pub fn blocks(&self) -> bool {
        matches!(self, Issue::Empty)
    }
}

/// Characters of typed text that a name or folder cannot hold.
fn forbidden(kind: Kind, c: char) -> bool {
    if kind == Kind::Watermark {
        return c.is_control();
    }
    matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() || (!kind.folders() && matches!(c, '/' | '\\'))
}

/// The checks of `pattern` over the photos `samples` (all of the import or export, or as many as known).
pub fn check(kind: Kind, pattern: &str, samples: &[Sample]) -> Vec<Issue> {
    let parsed = Pattern::parse(kind, pattern);
    if parsed.is_empty() {
        return vec![Issue::Empty];
    }
    let mut out = Vec::new();
    let mut bad: Vec<char> = parsed.texts.iter().flat_map(|t| t.chars()).filter(|c| forbidden(kind, *c)).collect();
    bad.dedup();
    let mut seen = Vec::new();
    for c in bad {
        if !seen.contains(&c) {
            seen.push(c);
        }
    }
    let unknown: Vec<String> = {
        let mut u = Vec::new();
        for t in &parsed.texts {
            let mut rest = t.as_str();
            while let Some(a) = rest.find('{') {
                let Some(b) = rest[a..].find('}') else { break };
                u.push(rest[a..a + b + 1].to_string());
                rest = &rest[a + b + 1..];
            }
        }
        u
    };
    // the same name for several photos (case-insensitive, as on macOS and Windows)
    if samples.len() > 1 {
        let mut names: Vec<String> = samples.iter().enumerate().map(|(i, s)| resolve(kind, pattern, s, i as u32 + 1).to_lowercase()).collect();
        if matches!(kind, Kind::ExportFolder | Kind::PhotoName | Kind::Watermark) {
            // a folder shared by several photos is normal, and so is the same watermark text; for photo names only a
            // few photos are known here (the batch rename counts the taken names itself)
            names.clear();
        }
        names.sort();
        let dup = names.windows(2).filter(|w| w[0] == w[1]).count();
        if dup > 0 {
            out.push(Issue::SameNames(dup));
        }
    }
    if !seen.is_empty() {
        out.push(Issue::Replaced(seen));
    }
    if !unknown.is_empty() {
        out.push(Issue::Unknown(unknown));
    }
    out
}

/// Up to three photos to show the result at: the first, the last and – if there is one – the first unusual one in
/// between (no capture date, unknown camera), with its reason.
pub fn examples<'a>(kind: Kind, pattern: &str, samples: &'a [Sample]) -> Vec<(&'a Sample, Option<&'static str>)> {
    let mut out: Vec<(&Sample, Option<&'static str>)> = Vec::new();
    let Some(first) = samples.first() else { return out };
    out.push((first, first.unusual(kind, pattern)));
    let last = samples.len() - 1;
    if let Some((_, s, why)) = samples.iter().enumerate().skip(1).take(last.saturating_sub(1)).find_map(|(i, s)| s.unusual(kind, pattern).map(|w| (i, s, w))) {
        out.push((s, Some(why)));
    }
    if last > 0 {
        out.push((&samples[last], samples[last].unusual(kind, pattern)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(name: &str) -> fp::CameraVars {
        fp::CameraVars { make: "SIGMA".into(), camera: name.into(), sensor: "Foveon".into(), serial: "9431".into() }
    }
    fn sample(file: &str, capture: Option<&str>, camera: &str) -> Sample {
        let camera = if camera.is_empty() { fp::CameraVars::unknown() } else { cam(camera) };
        Sample { file: file.into(), capture: capture.map(Into::into), camera, title: None, mono: false, chapter: None, creator: None, copyright: None }
    }

    #[test]
    fn parse_and_join_round_trip() {
        for (kind, s) in [
            (Kind::ImportFolder, "{YYYY}/{YYYY}-{MM}-{DD}"),
            (Kind::ImportFolder, "{sensor}/{Camera}/x{foo}y"),
            (Kind::ImportFolder, ""),
            (Kind::ImportFolder, "{"),
            (Kind::ExportName, "{name}_{date:YYYYMMDD}_{n:3}{mono}"),
            (Kind::ExportName, "a{b}c{n:x}{"),
            (Kind::ExportFolder, "Export/{date:YYYY}/{camera}"),
        ] {
            let p = Pattern::parse(kind, s);
            assert_eq!(p.texts.len(), p.marks.len() + 1);
            assert_eq!(p.join(), s, "{kind:?}");
        }
    }

    #[test]
    fn known_placeholders_become_marks_unknown_stay_text() {
        let p = Pattern::parse(Kind::ImportFolder, "{YYYY}/{camera}_{foo}");
        assert_eq!(p.marks, vec!["{YYYY}", "{camera}"]);
        assert_eq!(p.texts, vec!["", "/", "_{foo}"]);
        // the export names of the import placeholders are text there, and the other way round
        assert!(Pattern::parse(Kind::ExportName, "{YYYY}").marks.is_empty());
        assert!(Pattern::parse(Kind::ImportFolder, "{name}").marks.is_empty());
        assert_eq!(Pattern::parse(Kind::ExportName, "{n}{n:4}{n:x}").marks, vec!["{n}", "{n:4}"]);
    }

    #[test]
    fn insert_remove_replace() {
        let mut p = Pattern::parse(Kind::ImportFolder, "{YYYY}/ab");
        // insert {DD} between a and b
        assert_eq!(p.insert(1, 2, "{DD}"), (2, 0));
        assert_eq!(p.join(), "{YYYY}/a{DD}b");
        // characters, not bytes
        let mut q = Pattern::parse(Kind::ImportFolder, "äö");
        q.insert(0, 1, "{MM}");
        assert_eq!(q.join(), "ä{MM}ö");
        assert_eq!(p.remove(0), (0, 0));
        assert_eq!(p.join(), "/a{DD}b");
        p.replace(0, "{MMM}");
        assert_eq!(p.join(), "/a{MMM}b");
        assert_eq!(p.remove(0), (0, 2));
        assert_eq!(p.join(), "/ab");
    }

    #[test]
    fn labels_and_alternatives() {
        assert_eq!(describe(Kind::ImportFolder, "{camera}"), ("Kamera", TokenGroup::Camera));
        assert_eq!(describe(Kind::ExportName, "{n:5}"), ("Nummer", TokenGroup::Number));
        assert_eq!(describe(Kind::ExportName, "{date:YYYY-MM}"), ("Datum", TokenGroup::Date));
        let alt = alternatives(Kind::ImportFolder, "{DD}");
        assert!(alt.iter().all(|p| p.group == TokenGroup::Date) && alt.len() == 4);
        assert!(alternatives(Kind::ExportName, "{n:3}").is_empty());
        assert_eq!(number_digits("{n:4}"), Some(4));
        assert_eq!(with_digits(12), "{n:9}");
    }

    #[test]
    fn values_and_results() {
        let s = sample("DP3M0454.X3F", Some("2026-12-14T10:11:12"), "dp3 Merrill");
        assert_eq!(value_of(Kind::ImportFolder, "{YYYY}", &s), "2026");
        assert_eq!(value_of(Kind::ImportFolder, "{MMM}", &s), "Dec");
        assert_eq!(value_of(Kind::ImportFolder, "{Camera}", &s), "dp3 Merrill");
        assert_eq!(value_of(Kind::ExportName, "{date:hhmmss}", &s), "101112");
        assert_eq!(value_of(Kind::ExportName, "{n:3}", &s), "001");
        assert_eq!(resolve(Kind::ImportFolder, "{YYYY}/{YYYY}-{MM}-{DD}_{Camera}", &s, 1), "2026/2026-12-14_dp3 Merrill/DP3M0454.X3F");
        assert_eq!(resolve(Kind::ExportName, "{name}_{date}_{n:3}", &s, 2), "DP3M0454_2026-12-14_002");
        assert_eq!(resolve(Kind::ExportFolder, "Export/{date:YYYY}", &s, 1), "Export/2026");
    }

    #[test]
    fn checks() {
        let a = sample("A.JPG", Some("2026-12-14T10:00:00"), "X");
        let b = sample("B.JPG", Some("2026-12-14T11:00:00"), "X");
        assert_eq!(check(Kind::ExportName, "", &[a.clone()]), vec![Issue::Empty]);
        assert_eq!(check(Kind::ExportName, "  ", &[a.clone()]), vec![Issue::Empty]);
        assert!(check(Kind::ExportName, "", &[]).iter().any(Issue::blocks));
        // two photos, one date: the same name
        assert_eq!(check(Kind::ExportName, "{date}", &[a.clone(), b.clone()]), vec![Issue::SameNames(1)]);
        assert!(check(Kind::ExportName, "{date}_{n:3}", &[a.clone(), b.clone()]).is_empty());
        // import: folder + file name, different files never collide
        assert!(check(Kind::ImportFolder, "{YYYY}", &[a.clone(), b.clone()]).is_empty());
        // "/" is a separator in folders, replaced in names
        assert!(check(Kind::ImportFolder, "{YYYY}/x", &[a.clone()]).is_empty());
        assert_eq!(check(Kind::ExportName, "a/b:c/{name}", &[a.clone()]), vec![Issue::Replaced(vec!['/', ':'])]);
        assert_eq!(check(Kind::ImportFolder, "{YYYY}{foo}", &[a.clone()]), vec![Issue::Unknown(vec!["{foo}".into()])]);
        // export folders shared by photos are fine
        assert!(check(Kind::ExportFolder, "Export", &[a, b]).is_empty());
    }

    #[test]
    fn examples_first_last_and_unusual() {
        let s = vec![
            sample("1.X3F", Some("2026-12-12T10:00:00"), "dp3 Merrill"),
            sample("2.X3F", Some("2026-12-13T10:00:00"), "dp3 Merrill"),
            sample("3.JPG", Some("2026-12-14T10:00:00"), ""),
            sample("4.X3F", Some("2026-12-14T11:00:00"), "dp3 Merrill"),
        ];
        let e = examples(Kind::ImportFolder, "{YYYY}/{Camera}", &s);
        assert_eq!(e.iter().map(|(s, _)| s.file.as_str()).collect::<Vec<_>>(), vec!["1.X3F", "3.JPG", "4.X3F"]);
        assert_eq!(e[1].1, Some("ohne Kameranamen"));
        // without a camera placeholder nothing is unusual: first and last only
        assert_eq!(examples(Kind::ImportFolder, "{YYYY}", &s).len(), 2);
        assert_eq!(examples(Kind::ImportFolder, "{YYYY}", &s[..1]).len(), 1);
        let undated = sample("x.JPG", None, "X");
        assert_eq!(undated.unusual(Kind::ExportName, "{date}"), Some("ohne Aufnahmedatum"));
    }
}
