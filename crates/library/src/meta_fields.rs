//! Catalogue of the metadata fields the Info panel can show: one source for their identity, their English key (in
//! `settings.json`), their display name (a German translation key, translated where it is shown), their group and the
//! file tags the value is read from (shown as a tooltip and searched in the field chooser).
//!
//! Pure data and pure functions; formatting and drawing live in the app (`info_fields.rs`), reading the values from a
//! file in [`crate::meta_read`].

/// One field of the catalogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FieldId {
    FileName,
    CaptureTime,
    Camera,
    Lens,
    Exposure,
    ExposureBias,
    Pixels,
    Crop,
    FileSize,
    Format,
    Folder,
    Title,
    Caption,
    Headline,
    Description,
    Creator,
    Copyright,
    UsageTerms,
    Credit,
    Source,
    Instructions,
    City,
    State,
    Country,
    Place,
    Gps,
    Program,
    Metering,
    Flash,
    WhiteBalance,
    Focal35,
    CameraSerial,
    LensSerial,
    Firmware,
    Software,
}

/// Groups of the catalogue, in the order the field chooser lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    FileShot,
    CreatorRights,
    Location,
    Technique,
    CameraLens,
}

impl Group {
    pub const ALL: [Group; 5] = [Group::FileShot, Group::CreatorRights, Group::Location, Group::Technique, Group::CameraLens];

    /// Display name (German translation key).
    pub fn label(self) -> &'static str {
        match self {
            Group::FileShot => "Datei & Aufnahme",
            Group::CreatorRights => "Urheber & Rechte",
            Group::Location => "Ort",
            Group::Technique => "Technik",
            Group::CameraLens => "Kamera & Objektiv",
        }
    }
}

/// Definition of a field.
#[derive(Clone, Copy, Debug)]
pub struct FieldDef {
    pub id: FieldId,
    /// key in `settings.json` (English)
    pub key: &'static str,
    /// display name (German translation key)
    pub label: &'static str,
    pub group: Group,
    /// where the value comes from, in reading order (technical names, searched and shown as tooltip)
    pub sources: &'static [&'static str],
}

const fn f(id: FieldId, key: &'static str, label: &'static str, group: Group, sources: &'static [&'static str]) -> FieldDef {
    FieldDef { id, key, label, group, sources }
}

use FieldId as F;
use Group as G;

/// All fields, grouped, in the order "Alles" shows them.
pub const FIELDS: &[FieldDef] = &[
    f(F::FileName, "fileName", "Dateiname", G::FileShot, &["Library"]),
    f(F::CaptureTime, "captureTime", "Aufnahme", G::FileShot, &["EXIF DateTimeOriginal (0x9003)"]),
    f(F::Camera, "camera", "Kamera", G::FileShot, &["EXIF Make (0x010F)", "EXIF Model (0x0110)"]),
    f(F::Lens, "lens", "Objektiv", G::FileShot, &["EXIF LensModel (0xA434)"]),
    f(F::Exposure, "exposure", "Belichtung", G::FileShot, &["EXIF ExposureTime (0x829A)", "EXIF FNumber (0x829D)", "EXIF ISO (0x8827)", "EXIF FocalLength (0x920A)"]),
    f(F::ExposureBias, "exposureBias", "Korrektur", G::FileShot, &["EXIF ExposureBiasValue (0x9204)"]),
    f(F::Pixels, "pixels", "Maße", G::FileShot, &["Library"]),
    f(F::Crop, "crop", "Ausschnitt", G::FileShot, &["Library"]),
    f(F::FileSize, "fileSize", "Größe", G::FileShot, &["Library"]),
    f(F::Format, "format", "Format", G::FileShot, &["Library"]),
    f(F::Folder, "folder", "Ordner", G::FileShot, &["Library"]),
    f(F::Title, "title", "Titel", G::CreatorRights, &["Library (Lightroom)", "XMP dc:title", "IPTC Object Name (2:05)"]),
    f(F::Caption, "caption", "Bildtext", G::CreatorRights, &["Library (Lightroom)"]),
    f(F::Headline, "headline", "Überschrift", G::CreatorRights, &["XMP photoshop:Headline", "IPTC Headline (2:105)"]),
    f(F::Description, "description", "Beschreibung", G::CreatorRights, &["XMP dc:description", "IPTC Caption/Abstract (2:120)", "EXIF ImageDescription (0x010E)"]),
    f(F::Creator, "creator", "Urheber", G::CreatorRights, &["XMP dc:creator", "IPTC By-line (2:80)", "EXIF Artist (0x013B)"]),
    f(F::Copyright, "copyright", "Copyright", G::CreatorRights, &["Library (import)", "XMP dc:rights", "IPTC Copyright Notice (2:116)", "EXIF Copyright (0x8298)"]),
    f(F::UsageTerms, "usageTerms", "Nutzung", G::CreatorRights, &["XMP xmpRights:UsageTerms"]),
    f(F::Credit, "credit", "Credit", G::CreatorRights, &["XMP photoshop:Credit", "IPTC Credit (2:110)"]),
    f(F::Source, "source", "Quelle", G::CreatorRights, &["XMP photoshop:Source", "IPTC Source (2:115)"]),
    f(F::Instructions, "instructions", "Anweisungen", G::CreatorRights, &["XMP photoshop:Instructions", "IPTC Special Instructions (2:40)"]),
    f(F::City, "city", "Stadt", G::Location, &["XMP photoshop:City", "IPTC City (2:90)"]),
    f(F::State, "state", "Bundesland", G::Location, &["XMP photoshop:State", "IPTC Province/State (2:95)"]),
    f(F::Country, "country", "Land", G::Location, &["XMP photoshop:Country", "IPTC Country (2:101)"]),
    f(F::Place, "place", "Ort", G::Location, &["GeoNames"]),
    f(F::Gps, "gps", "GPS-Position", G::Location, &["Library (Lightroom)", "EXIF GPS"]),
    f(F::Program, "program", "Programm", G::Technique, &["EXIF ExposureProgram (0x8822)"]),
    f(F::Metering, "metering", "Messmethode", G::Technique, &["EXIF MeteringMode (0x9207)"]),
    f(F::Flash, "flash", "Blitz", G::Technique, &["EXIF Flash (0x9209)"]),
    f(F::WhiteBalance, "whiteBalance", "Weißabgleich", G::Technique, &["EXIF WhiteBalance (0xA403)"]),
    f(F::Focal35, "focal35", "Brennweite KB", G::Technique, &["EXIF FocalLengthIn35mmFilm (0xA405)"]),
    f(F::CameraSerial, "cameraSerial", "Seriennummer", G::CameraLens, &["EXIF BodySerialNumber (0xA431)", "X3F CAMSERIAL"]),
    f(F::LensSerial, "lensSerial", "Seriennr. Objektiv", G::CameraLens, &["EXIF LensSerialNumber (0xA435)"]),
    f(F::Firmware, "firmware", "Firmware", G::CameraLens, &["X3F FIRMVERS"]),
    f(F::Software, "software", "Software", G::CameraLens, &["EXIF Software (0x0131)"]),
];

/// The definition of a field.
pub fn def(id: FieldId) -> &'static FieldDef {
    FIELDS.iter().find(|d| d.id == id).expect("every field id is in the catalogue")
}

/// The field with this `settings.json` key.
pub fn by_key(key: &str) -> Option<FieldId> {
    FIELDS.iter().find(|d| d.key == key).map(|d| d.id)
}

/// The ready-made sets of the Info panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    Compact,
    Shooting,
    Rights,
    All,
    /// the user's own choice
    Custom,
}

impl Preset {
    pub const FIXED: [Preset; 4] = [Preset::Compact, Preset::Shooting, Preset::Rights, Preset::All];

    pub fn key(self) -> &'static str {
        match self {
            Preset::Compact => "compact",
            Preset::Shooting => "shooting",
            Preset::Rights => "rights",
            Preset::All => "all",
            Preset::Custom => "custom",
        }
    }

    pub fn from_key(k: &str) -> Option<Preset> {
        [Preset::Compact, Preset::Shooting, Preset::Rights, Preset::All, Preset::Custom].into_iter().find(|p| p.key() == k)
    }

    /// Display name (German translation key).
    pub fn label(self) -> &'static str {
        match self {
            Preset::Compact => "Kompakt",
            Preset::Shooting => "Aufnahme",
            Preset::Rights => "Urheber & Rechte",
            Preset::All => "Alles",
            Preset::Custom => "Eigene",
        }
    }

    /// The fields of a fixed set in display order (`Custom`: none, the user's list counts).
    pub fn fields(self) -> Vec<FieldId> {
        match self {
            Preset::Compact => COMPACT.to_vec(),
            Preset::Shooting => COMPACT.iter().chain(SHOOTING_EXTRA).copied().collect(),
            Preset::Rights => RIGHTS.to_vec(),
            Preset::All => FIELDS.iter().map(|d| d.id).collect(),
            Preset::Custom => Vec::new(),
        }
    }
}

/// "Kompakt": what METADATEN showed before the fields could be chosen, in the same order.
const COMPACT: &[FieldId] = &[
    F::FileName, F::CaptureTime, F::Camera, F::Lens, F::Exposure, F::ExposureBias, F::Pixels, F::Crop, F::FileSize, F::Format, F::Folder,
    F::Title, F::Caption, F::Gps, F::Place, F::Copyright,
];
const SHOOTING_EXTRA: &[FieldId] = &[F::Program, F::Metering, F::Flash, F::WhiteBalance, F::Focal35, F::CameraSerial, F::LensSerial, F::Firmware, F::Software];
const RIGHTS: &[FieldId] = &[
    F::FileName, F::CaptureTime, F::Title, F::Headline, F::Description, F::Creator, F::Copyright, F::UsageTerms, F::Credit, F::Source,
    F::City, F::State, F::Country, F::Place,
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_keys_and_labels_are_unique() {
        let ids: HashSet<_> = FIELDS.iter().map(|d| d.id).collect();
        let keys: HashSet<_> = FIELDS.iter().map(|d| d.key).collect();
        let labels: HashSet<_> = FIELDS.iter().map(|d| d.label).collect();
        assert_eq!(ids.len(), FIELDS.len());
        assert_eq!(keys.len(), FIELDS.len());
        assert_eq!(labels.len(), FIELDS.len());
        for d in FIELDS {
            assert_eq!(by_key(d.key), Some(d.id));
            assert_eq!(def(d.id).key, d.key);
            assert!(!d.sources.is_empty(), "{}", d.key);
        }
    }

    #[test]
    fn every_set_names_known_fields_once() {
        for p in Preset::FIXED {
            let list = p.fields();
            assert!(!list.is_empty());
            let set: HashSet<_> = list.iter().collect();
            assert_eq!(set.len(), list.len(), "{p:?} names a field twice");
            for id in &list {
                assert!(FIELDS.iter().any(|d| d.id == *id));
            }
            assert_eq!(Preset::from_key(p.key()), Some(p));
        }
        assert_eq!(Preset::All.fields().len(), FIELDS.len());
        // fields of a group stand together in the catalogue (the chooser lists them by group)
        let mut seen = Vec::new();
        for d in FIELDS {
            if seen.last() != Some(&d.group) {
                assert!(!seen.contains(&d.group), "group {:?} split", d.group);
                seen.push(d.group);
            }
        }
    }
}
