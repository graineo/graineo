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
    DescriptionWriter,
    Creator,
    CreatorJobTitle,
    Copyright,
    UsageTerms,
    Credit,
    Source,
    Instructions,
    JobId,
    DateCreated,
    Genre,
    SceneCodes,
    SubjectCodes,
    ContactAddress,
    ContactCity,
    ContactRegion,
    ContactPostalCode,
    ContactCountry,
    ContactPhone,
    ContactEmail,
    ContactUrl,
    Sublocation,
    City,
    State,
    Country,
    CountryCode,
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
    Contact,
    Location,
    Technique,
    CameraLens,
}

impl Group {
    pub const ALL: [Group; 6] = [Group::FileShot, Group::CreatorRights, Group::Contact, Group::Location, Group::Technique, Group::CameraLens];

    /// Display name (German translation key).
    pub fn label(self) -> &'static str {
        match self {
            Group::FileShot => "Datei & Aufnahme",
            Group::CreatorRights => "Urheber & Rechte",
            Group::Contact => "Kontakt des Urhebers",
            Group::Location => "Ort",
            Group::Technique => "Technik",
            Group::CameraLens => "Kamera & Objektiv",
        }
    }
}

/// Where the value of a field lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// computed from the library's columns or the opened file's details (name, exposure, size …)
    Library,
    /// a text read from the file (XMP/IPTC/EXIF), stored per file in the library (`file_text`)
    Text,
    /// a list of codes read from the file (scene and subject codes), stored like a text, shown joined by "; "
    List,
    /// an EXIF enumeration or number read from the file when shown (program, metering …), not stored
    Code,
}

/// Definition of a field.
#[derive(Clone, Copy, Debug)]
pub struct FieldDef {
    pub id: FieldId,
    /// key in `settings.json` and in the library (English)
    pub key: &'static str,
    /// display name (German translation key)
    pub label: &'static str,
    pub group: Group,
    /// where the value comes from, in reading order (technical names, searched and shown as tooltip)
    pub sources: &'static [&'static str],
    /// English name in the IPTC Photo Metadata Standard (or the usual English name); searched, shown in the tooltip
    pub standard: &'static str,
    /// other names the field is known by in other programs (searched)
    pub aliases: &'static [&'static str],
    pub kind: Kind,
    /// XMP property, read in this order before IPTC-IIM and EXIF (`ns:Name`; contact fields: the part of the
    /// struct `Iptc4xmpCore:CreatorContactInfo`)
    pub xmp: &'static [&'static str],
    /// IPTC-IIM dataset of record 2
    pub iim: Option<u8>,
    /// can be set in graineo (Info panel, `crate::text_fields`)
    pub editable: bool,
    /// a personal statement (contact, places, descriptive texts): leaves graineo on export only with the level that
    /// writes personal data (`ExportFields::personal`)
    pub personal: bool,
    /// a text of several lines (not offered for sorting)
    pub multiline: bool,
    /// shorter display name for the label column of the Info panel (German translation key; empty: `label`)
    pub short: &'static str,
}

impl FieldDef {
    const fn text(mut self, xmp: &'static [&'static str], iim: Option<u8>) -> Self {
        self.kind = Kind::Text;
        self.xmp = xmp;
        self.iim = iim;
        self
    }
    const fn list(mut self, xmp: &'static [&'static str], iim: Option<u8>) -> Self {
        self.kind = Kind::List;
        self.xmp = xmp;
        self.iim = iim;
        self
    }
    const fn code(mut self) -> Self {
        self.kind = Kind::Code;
        self
    }
    const fn edit(mut self) -> Self {
        self.editable = true;
        self
    }
    const fn personal(mut self) -> Self {
        self.personal = true;
        self
    }
    const fn lines(mut self) -> Self {
        self.multiline = true;
        self
    }
    const fn short(mut self, short: &'static str) -> Self {
        self.short = short;
        self
    }
    /// The name in the Info panel's label column (the chooser, sort menus and tooltips show `label`).
    pub fn panel_label(&self) -> &'static str {
        if self.short.is_empty() { self.label } else { self.short }
    }
    const fn std(mut self, standard: &'static str, aliases: &'static [&'static str]) -> Self {
        self.standard = standard;
        self.aliases = aliases;
        self
    }

    /// Offered in the sort menu: one-line texts the library stores (and the date created).
    pub fn sortable(&self) -> bool {
        self.kind == Kind::Text && !self.multiline
    }

    /// Stored per file in the library when the file is read (`crate::text_fields::store_read`).
    pub fn stored(&self) -> bool {
        matches!(self.kind, Kind::Text | Kind::List) && self.id != FieldId::Caption
    }

    /// Tooltip: English standard name and technical names.
    pub fn tooltip(&self) -> String {
        let tags = self.sources.join(" · ");
        if self.standard.is_empty() { tags } else { format!("{}\n{tags}", self.standard) }
    }

    /// Does the field match `needle` (already lower case)? Searched: the name as shown (`shown`, in the user's
    /// language), the German name, the IPTC standard name, the key, the technical names and the other names.
    pub fn matches(&self, shown: &str, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        let hit = |s: &str| s.to_lowercase().contains(needle);
        hit(shown) || hit(self.label) || hit(self.standard) || hit(self.key) || self.sources.iter().any(|s| hit(s)) || self.aliases.iter().any(|s| hit(s))
    }
}

const fn f(id: FieldId, key: &'static str, label: &'static str, group: Group, sources: &'static [&'static str]) -> FieldDef {
    FieldDef { id, key, label, group, sources, standard: "", aliases: &[], kind: Kind::Library, xmp: &[], iim: None, editable: false, personal: false, multiline: false, short: "" }
}

use FieldId as F;
use Group as G;

/// All fields, grouped, in the order "Alles" shows them.
pub const FIELDS: &[FieldDef] = &[
    f(F::FileName, "fileName", "Dateiname", G::FileShot, &["Library"]).std("File name", &["filename"]),
    f(F::CaptureTime, "captureTime", "Aufnahme", G::FileShot, &["EXIF DateTimeOriginal (0x9003)"]).std("Capture time", &["date taken", "shot"]),
    f(F::Camera, "camera", "Kamera", G::FileShot, &["EXIF Make (0x010F)", "EXIF Model (0x0110)"]).std("Camera", &["make", "model"]),
    f(F::Lens, "lens", "Objektiv", G::FileShot, &["EXIF LensModel (0xA434)"]).std("Lens", &[]),
    f(F::Exposure, "exposure", "Belichtung", G::FileShot, &["EXIF ExposureTime (0x829A)", "EXIF FNumber (0x829D)", "EXIF ISO (0x8827)", "EXIF FocalLength (0x920A)"]).std("Exposure", &["shutter", "aperture", "iso"]),
    f(F::ExposureBias, "exposureBias", "Korrektur", G::FileShot, &["EXIF ExposureBiasValue (0x9204)"]).std("Exposure bias", &["exposure compensation"]),
    f(F::Pixels, "pixels", "Maße", G::FileShot, &["Library"]).std("Dimensions", &["size", "resolution"]),
    f(F::Crop, "crop", "Ausschnitt", G::FileShot, &["Library"]).std("Cropped", &[]),
    f(F::FileSize, "fileSize", "Größe", G::FileShot, &["Library"]).std("File size", &[]),
    f(F::Format, "format", "Format", G::FileShot, &["Library"]).std("Format", &["file type"]),
    f(F::Folder, "folder", "Ordner", G::FileShot, &["Library"]).std("Folder", &["path", "directory"]),
    f(F::Title, "title", "Titel", G::CreatorRights, &["Library (Lightroom)", "XMP dc:title", "IPTC Object Name (2:05)"])
        .text(&["dc:title"], Some(5)).edit().personal().std("Title", &["Object Name"]),
    f(F::Caption, "caption", "Bildtext", G::CreatorRights, &["Library (Lightroom)"]).text(&[], None).edit().personal().lines().std("Caption", &["Caption/Abstract"]),
    f(F::Headline, "headline", "Überschrift", G::CreatorRights, &["XMP photoshop:Headline", "IPTC Headline (2:105)"])
        .text(&["photoshop:Headline"], Some(105)).edit().personal().std("Headline", &[]),
    f(F::Description, "description", "Beschreibung", G::CreatorRights, &["XMP dc:description", "IPTC Caption/Abstract (2:120)", "EXIF ImageDescription (0x010E)"])
        .text(&["dc:description"], Some(120)).edit().personal().lines().std("Description", &["Caption", "Caption/Abstract", "Image Description", "Bildbeschreibung"]),
    f(F::DescriptionWriter, "descriptionWriter", "Verfasser der Beschreibung", G::CreatorRights, &["XMP photoshop:CaptionWriter", "IPTC Writer/Editor (2:122)"])
        .text(&["photoshop:CaptionWriter"], Some(122)).edit().personal().std("Description Writer", &["Caption Writer", "Writer/Editor"]).short("Verfasser"),
    f(F::Creator, "creator", "Urheber", G::CreatorRights, &["XMP dc:creator", "IPTC By-line (2:80)", "EXIF Artist (0x013B)"])
        .text(&["dc:creator"], Some(80)).edit().std("Creator", &["Byline", "By-line", "Author", "Artist", "Photographer", "Fotograf"]),
    f(F::CreatorJobTitle, "creatorJobTitle", "Position des Urhebers", G::CreatorRights, &["XMP photoshop:AuthorsPosition", "IPTC By-line Title (2:85)"])
        .text(&["photoshop:AuthorsPosition"], Some(85)).edit().personal().std("Creator's Jobtitle", &["Job Title", "By-line Title", "Authors Position", "Berufsbezeichnung"]).short("Tätigkeit"),
    f(F::Copyright, "copyright", "Copyright", G::CreatorRights, &["Library (import)", "XMP dc:rights", "IPTC Copyright Notice (2:116)", "EXIF Copyright (0x8298)"])
        .text(&["dc:rights"], Some(116)).edit().std("Copyright Notice", &["Rights", "Urheberrecht"]),
    f(F::UsageTerms, "usageTerms", "Nutzung", G::CreatorRights, &["XMP xmpRights:UsageTerms"])
        .text(&["xmpRights:UsageTerms"], None).edit().std("Rights Usage Terms", &["Usage Terms", "Nutzungsbedingungen", "License"]).short("Lizenz"),
    f(F::Credit, "credit", "Credit", G::CreatorRights, &["XMP photoshop:Credit", "IPTC Credit (2:110)"])
        .text(&["photoshop:Credit"], Some(110)).edit().std("Credit Line", &["Provider", "Anbieter"]),
    f(F::Source, "source", "Quelle", G::CreatorRights, &["XMP photoshop:Source", "IPTC Source (2:115)"])
        .text(&["photoshop:Source"], Some(115)).edit().std("Source", &[]),
    f(F::Instructions, "instructions", "Anweisungen", G::CreatorRights, &["XMP photoshop:Instructions", "IPTC Special Instructions (2:40)"])
        .text(&["photoshop:Instructions"], Some(40)).edit().personal().std("Instructions", &["Special Instructions"]),
    f(F::JobId, "jobId", "Auftragskennung", G::CreatorRights, &["XMP photoshop:TransmissionReference", "IPTC Original Transmission Reference (2:103)"])
        .text(&["photoshop:TransmissionReference"], Some(103)).edit().personal().std("Job Id", &["Job Identifier", "Transmission Reference", "Auftrag"]).short("Auftrag"),
    f(F::DateCreated, "dateCreated", "Erstellungsdatum", G::CreatorRights, &["XMP photoshop:DateCreated", "IPTC Date Created (2:55) + Time Created (2:60)", "EXIF DateTimeOriginal (0x9003)"])
        .text(&["photoshop:DateCreated"], Some(55)).personal().std("Date Created", &["Created", "Erstellt"]).short("Erstellt"),
    f(F::Genre, "genre", "Genre", G::CreatorRights, &["XMP Iptc4xmpCore:IntellectualGenre", "IPTC Object Attribute Reference (2:04)"])
        .text(&["Iptc4xmpCore:IntellectualGenre"], Some(4)).edit().personal().std("Intellectual Genre", &["Object Attribute Reference"]),
    f(F::SceneCodes, "sceneCodes", "Szenencodes", G::CreatorRights, &["XMP Iptc4xmpCore:Scene"]).list(&["Iptc4xmpCore:Scene"], None).personal().std("IPTC Scene Code", &["Scene", "Szene"]).short("Szenen"),
    f(F::SubjectCodes, "subjectCodes", "Themencodes", G::CreatorRights, &["XMP Iptc4xmpCore:SubjectCode", "IPTC Subject Reference (2:12)"])
        .list(&["Iptc4xmpCore:SubjectCode"], Some(12)).personal().std("IPTC Subject Code", &["Subject Reference", "Subject", "Thema"]).short("Themen"),
    f(F::ContactAddress, "contactAddress", "Adresse", G::Contact, &["XMP Iptc4xmpCore:CreatorContactInfo/CiAdrExtadr"])
        .text(&["Iptc4xmpCore:CiAdrExtadr"], None).edit().personal().std("Address (Creator's Contact Info)", &["Street", "Straße", "CiAdrExtadr"]),
    f(F::ContactCity, "contactCity", "Ort (Kontakt)", G::Contact, &["XMP Iptc4xmpCore:CreatorContactInfo/CiAdrCity"])
        .text(&["Iptc4xmpCore:CiAdrCity"], None).edit().personal().std("City (Creator's Contact Info)", &["Contact City", "CiAdrCity"]).short("Kontakt-Ort"),
    f(F::ContactRegion, "contactRegion", "Bundesland (Kontakt)", G::Contact, &["XMP Iptc4xmpCore:CreatorContactInfo/CiAdrRegion"])
        .text(&["Iptc4xmpCore:CiAdrRegion"], None).edit().personal().std("State/Province (Creator's Contact Info)", &["Contact State", "Region", "CiAdrRegion"]).short("Kontakt-Reg."),
    f(F::ContactPostalCode, "contactPostalCode", "Postleitzahl", G::Contact, &["XMP Iptc4xmpCore:CreatorContactInfo/CiAdrPcode"])
        .text(&["Iptc4xmpCore:CiAdrPcode"], None).edit().personal().std("Postal Code (Creator's Contact Info)", &["ZIP", "PLZ", "CiAdrPcode"]),
    f(F::ContactCountry, "contactCountry", "Land (Kontakt)", G::Contact, &["XMP Iptc4xmpCore:CreatorContactInfo/CiAdrCtry"])
        .text(&["Iptc4xmpCore:CiAdrCtry"], None).edit().personal().std("Country (Creator's Contact Info)", &["Contact Country", "CiAdrCtry"]).short("Kontakt-Land"),
    f(F::ContactPhone, "contactPhone", "Telefon", G::Contact, &["XMP Iptc4xmpCore:CreatorContactInfo/CiTelWork"])
        .text(&["Iptc4xmpCore:CiTelWork"], None).edit().personal().std("Phone (Creator's Contact Info)", &["Telephone", "CiTelWork"]),
    f(F::ContactEmail, "contactEmail", "E-Mail", G::Contact, &["XMP Iptc4xmpCore:CreatorContactInfo/CiEmailWork"])
        .text(&["Iptc4xmpCore:CiEmailWork"], None).edit().personal().std("Email (Creator's Contact Info)", &["Mail", "CiEmailWork"]),
    f(F::ContactUrl, "contactUrl", "Website", G::Contact, &["XMP Iptc4xmpCore:CreatorContactInfo/CiUrlWork"])
        .text(&["Iptc4xmpCore:CiUrlWork"], None).edit().personal().std("Web URL (Creator's Contact Info)", &["URL", "Webseite", "Homepage", "CiUrlWork"]),
    f(F::Sublocation, "sublocation", "Ortsteil", G::Location, &["XMP Iptc4xmpCore:Location", "IPTC Sub-location (2:92)"])
        .text(&["Iptc4xmpCore:Location"], Some(92)).edit().personal().std("Sublocation", &["Sub-location", "Location"]),
    f(F::City, "city", "Stadt", G::Location, &["XMP photoshop:City", "IPTC City (2:90)"]).text(&["photoshop:City"], Some(90)).edit().personal().std("City", &[]),
    f(F::State, "state", "Bundesland", G::Location, &["XMP photoshop:State", "IPTC Province/State (2:95)"])
        .text(&["photoshop:State"], Some(95)).edit().personal().std("Province/State", &["State", "Province", "Region"]),
    f(F::Country, "country", "Land", G::Location, &["XMP photoshop:Country", "IPTC Country/Primary Location Name (2:101)"])
        .text(&["photoshop:Country"], Some(101)).edit().personal().std("Country", &["Country Name"]),
    f(F::CountryCode, "countryCode", "Ländercode", G::Location, &["XMP Iptc4xmpCore:CountryCode", "IPTC Country/Primary Location Code (2:100)"])
        .text(&["Iptc4xmpCore:CountryCode"], Some(100)).edit().personal().std("Country Code", &["ISO Country Code"]),
    f(F::Place, "place", "Ort", G::Location, &["GeoNames"]).std("Place (from GPS)", &[]),
    f(F::Gps, "gps", "GPS-Position", G::Location, &["Library (Lightroom)", "EXIF GPS"]).std("GPS position", &["coordinates", "Koordinaten"]),
    f(F::Program, "program", "Programm", G::Technique, &["EXIF ExposureProgram (0x8822)"]).code().std("Exposure program", &[]),
    f(F::Metering, "metering", "Messmethode", G::Technique, &["EXIF MeteringMode (0x9207)"]).code().std("Metering mode", &[]),
    f(F::Flash, "flash", "Blitz", G::Technique, &["EXIF Flash (0x9209)"]).code().std("Flash", &[]),
    f(F::WhiteBalance, "whiteBalance", "Weißabgleich", G::Technique, &["EXIF WhiteBalance (0xA403)"]).code().std("White balance", &[]).short("Weißabgl."),
    f(F::Focal35, "focal35", "Brennweite KB", G::Technique, &["EXIF FocalLengthIn35mmFilm (0xA405)"]).code().std("Focal length in 35 mm", &[]).short("KB-Brennweite"),
    f(F::CameraSerial, "cameraSerial", "Seriennummer", G::CameraLens, &["EXIF BodySerialNumber (0xA431)", "X3F CAMSERIAL"]).text(&[], None).std("Camera serial number", &["Body serial"]).short("Seriennr."),
    f(F::LensSerial, "lensSerial", "Seriennr. Objektiv", G::CameraLens, &["EXIF LensSerialNumber (0xA435)"]).text(&[], None).std("Lens serial number", &[]).short("Objektiv-Nr."),
    f(F::Firmware, "firmware", "Firmware", G::CameraLens, &["X3F FIRMVERS"]).std("Firmware", &[]),
    f(F::Software, "software", "Software", G::CameraLens, &["EXIF Software (0x0131)"]).text(&[], None).std("Software", &[]),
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
    /// the IPTC Core fields (since 1.9.1)
    Iptc,
    All,
    /// the user's own choice
    Custom,
}

impl Preset {
    pub const FIXED: [Preset; 5] = [Preset::Compact, Preset::Shooting, Preset::Rights, Preset::Iptc, Preset::All];

    pub fn key(self) -> &'static str {
        match self {
            Preset::Compact => "compact",
            Preset::Shooting => "shooting",
            Preset::Rights => "rights",
            Preset::Iptc => "iptc",
            Preset::All => "all",
            Preset::Custom => "custom",
        }
    }

    pub fn from_key(k: &str) -> Option<Preset> {
        [Preset::Compact, Preset::Shooting, Preset::Rights, Preset::Iptc, Preset::All, Preset::Custom].into_iter().find(|p| p.key() == k)
    }

    /// Display name (German translation key).
    pub fn label(self) -> &'static str {
        match self {
            Preset::Compact => "Kompakt",
            Preset::Shooting => "Aufnahme",
            Preset::Rights => "Urheber & Rechte",
            Preset::Iptc => "IPTC",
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
            Preset::Iptc => IPTC.to_vec(),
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
/// "IPTC": the IPTC Core fields the catalogue knows (keywords stand in their own section), in the order of the
/// standard's groups: content, rights, contact, image, location.
const IPTC: &[FieldId] = &[
    F::FileName, F::Headline, F::Description, F::DescriptionWriter, F::SubjectCodes,
    F::Title, F::DateCreated, F::Genre, F::SceneCodes, F::JobId, F::Instructions,
    F::Creator, F::CreatorJobTitle, F::Credit, F::Source, F::Copyright, F::UsageTerms,
    F::ContactAddress, F::ContactCity, F::ContactRegion, F::ContactPostalCode, F::ContactCountry, F::ContactPhone, F::ContactEmail, F::ContactUrl,
    F::Sublocation, F::City, F::State, F::Country, F::CountryCode,
];

/// The field with this English name of the standard or this technical name (`dc:creator`, `2:80`): tests and tools.
pub fn find(needle: &str) -> Vec<FieldId> {
    let n = needle.trim().to_lowercase();
    FIELDS.iter().filter(|d| d.matches(d.label, &n)).map(|d| d.id).collect()
}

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

#[cfg(test)]
mod iptc_tests {
    use super::*;
    use std::collections::HashSet;

    /// The catalogue knows every IPTC Core field except the keywords (their own section) with its XMP property and,
    /// where the standard names one, its IIM dataset.
    #[test]
    fn iptc_core_fields_and_their_tags() {
        let core: &[(FieldId, &str, Option<u8>)] = &[
            (F::Creator, "dc:creator", Some(80)),
            (F::CreatorJobTitle, "photoshop:AuthorsPosition", Some(85)),
            (F::ContactAddress, "Iptc4xmpCore:CiAdrExtadr", None),
            (F::ContactCity, "Iptc4xmpCore:CiAdrCity", None),
            (F::ContactRegion, "Iptc4xmpCore:CiAdrRegion", None),
            (F::ContactPostalCode, "Iptc4xmpCore:CiAdrPcode", None),
            (F::ContactCountry, "Iptc4xmpCore:CiAdrCtry", None),
            (F::ContactPhone, "Iptc4xmpCore:CiTelWork", None),
            (F::ContactEmail, "Iptc4xmpCore:CiEmailWork", None),
            (F::ContactUrl, "Iptc4xmpCore:CiUrlWork", None),
            (F::DateCreated, "photoshop:DateCreated", Some(55)),
            (F::Description, "dc:description", Some(120)),
            (F::DescriptionWriter, "photoshop:CaptionWriter", Some(122)),
            (F::Headline, "photoshop:Headline", Some(105)),
            (F::Genre, "Iptc4xmpCore:IntellectualGenre", Some(4)),
            (F::SceneCodes, "Iptc4xmpCore:Scene", None),
            (F::SubjectCodes, "Iptc4xmpCore:SubjectCode", Some(12)),
            (F::Sublocation, "Iptc4xmpCore:Location", Some(92)),
            (F::City, "photoshop:City", Some(90)),
            (F::State, "photoshop:State", Some(95)),
            (F::Country, "photoshop:Country", Some(101)),
            (F::CountryCode, "Iptc4xmpCore:CountryCode", Some(100)),
            (F::Title, "dc:title", Some(5)),
            (F::JobId, "photoshop:TransmissionReference", Some(103)),
            (F::Instructions, "photoshop:Instructions", Some(40)),
            (F::Credit, "photoshop:Credit", Some(110)),
            (F::Source, "photoshop:Source", Some(115)),
            (F::Copyright, "dc:rights", Some(116)),
            (F::UsageTerms, "xmpRights:UsageTerms", None),
        ];
        for (id, xmp, iim) in core {
            let d = def(*id);
            assert_eq!(d.xmp.first(), Some(xmp), "{}", d.key);
            assert_eq!(d.iim, *iim, "{}", d.key);
            assert!(!d.standard.is_empty(), "{}", d.key);
            assert!(Preset::Iptc.fields().contains(id), "{} missing in the set IPTC", d.key);
        }
    }

    #[test]
    fn flags_are_consistent() {
        for d in FIELDS {
            if d.editable {
                assert!(matches!(d.kind, Kind::Text), "{}: only texts are editable", d.key);
                assert!(d.id == F::Caption || !d.xmp.is_empty(), "{}: an editable field needs its XMP name", d.key);
            }
            if d.sortable() {
                assert!(d.stored() && !d.multiline, "{}", d.key);
            }
            // every technical name the reader uses is shown in the tooltip (and found by the search)
            for x in d.xmp {
                assert!(d.sources.iter().any(|s| s.contains(x.split(':').nth(1).unwrap_or(x))), "{}: {x} not in sources", d.key);
            }
        }
        assert!(!def(F::SceneCodes).sortable() && !def(F::Gps).sortable() && !def(F::Description).sortable());
        assert!(def(F::Title).sortable() && def(F::DateCreated).sortable() && def(F::ContactCity).sortable());
        // contact data are personal: they leave graineo on export only with the personal level
        for d in FIELDS.iter().filter(|d| d.group == Group::Contact) {
            assert!(d.personal, "{}", d.key);
        }
        assert!(!def(F::Creator).personal && !def(F::Copyright).personal);
        let keys: HashSet<_> = FIELDS.iter().map(|d| d.key).collect();
        assert_eq!(keys.len(), FIELDS.len());
    }

    /// The search finds a field by its German name, the IPTC name, the technical names and the other names.
    #[test]
    fn search_by_every_name() {
        let has = |q: &str, id: FieldId| assert!(find(q).contains(&id), "{q} should find {id:?}: {:?}", find(q));
        has("byline", F::Creator);
        has("By-line", F::Creator);
        has("dc:creator", F::Creator);
        has("2:80", F::Creator);
        has("artist", F::Creator);
        has("author", F::Creator);
        has("urheber", F::Creator);
        has("caption", F::Description);
        has("Caption/Abstract", F::Description);
        has("sublocation", F::Sublocation);
        has("Iptc4xmpCore:Location", F::Sublocation);
        has("job id", F::JobId);
        has("TransmissionReference", F::JobId);
        has("creator's jobtitle", F::CreatorJobTitle);
        has("berufsbezeichnung", F::CreatorJobTitle);
        has("e-mail", F::ContactEmail);
        has("CiEmailWork", F::ContactEmail);
        has("intellectual genre", F::Genre);
        has("0x013b", F::Creator);
        assert_eq!(find("").len(), FIELDS.len());
        assert!(find("gibtesnicht").is_empty());
    }
}
