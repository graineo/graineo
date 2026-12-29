//! Where the metadata of a photo come from when it is read into the library: which packets apply to a file, and which
//! of them wins per field group. One place for the rule; every reader asks it ([`crate::sidecar_import`] for the first
//! reading and "Begleitdateien einlesen", [`crate::meta_read`] for the texts, [`crate::metadata_reread`]).
//!
//! **Packets.** A file can carry its metadata in several places:
//! - its sidecar: `NAME.xmp` for a RAW (including DNG), `NAME.EXT.xmp` for everything else beside a RAW and, as a
//!   second form, for a RAW without `NAME.xmp` (darktable, Capture One) – [`sidecar_of`];
//! - itself: the XMP packet and the IPTC-IIM block embedded in JPEG, TIFF, DNG and PNG ([`embeds_metadata`]); Lightroom and
//!   Bridge write into the file there, not beside it.
//!
//! **Pairs.** A RAW and its camera JPEG ([`crate::pair_version`]) are one shot whose marks (stars, flag, label,
//! keywords) the RAW holds. Whichever of the two is read, the packets of *both* count, so the result does not depend on
//! which one is read first, or on the JPEG being added later.
//!
//! **Which wins** ([`resolve`], per group – rating with flag and label, keywords – and never mixed within a group):
//! the choice [`MetaSource`]: the newer packet ([`MetaSource::Newer`], the default), the one in the photo
//! ([`MetaSource::Photo`]) or the one in the XMP file ([`MetaSource::SidecarFile`]); the last two are a preference, not
//! an exclusion: a group the preferred side does not have comes from the other. The time of a packet is its own
//! `graineo:RatingTime`/`KeywordsTime`, else `xmp:MetadataDate`, else the modification time of the file it was read
//! from. A tie goes to the sidecar of the RAW, then the sidecar of the JPEG, then the embedded packets.
//!
//! **Known limits** (the mark "rating changed in graineo", `image_rating_own`, see [`crate::sync`]):
//! - It is cautiously too wide: `rebuild_carry`, `pairs` (cleanup of pairs), `pair_version::adopt_jpeg_marks`,
//!   `metadata_reread` (also its ⌘Z) and `foreign_beside` write ratings as changes of graineo, so "Foto" / "XMP-Datei"
//!   does not replace those ratings later.
//! - A library from 1.11.0 or before has no mark: a rating counts as the user's only while `changed = rating_time`
//!   (what a rating change leaves), so one followed by developing counts as taken from a file.
//! - A label removed in another program (no `xmp:Label` any more) leaves the label of the library standing: a file
//!   that does not say a part never clears it.
//!
//! Reading only: nothing is written to a photo, ever. What the result does to the library (a group is only taken over
//! when its time is not older than the library's state, so own changes in graineo stay) is the job of
//! [`crate::sync::reconcile_file_read`].
//!
//! **The choice of an import** is remembered until the first reading of its photos ([`remember`], table
//! `meta_source_pending`, keyed by the path because the files are entered and read in one step). Added without a schema
//! step (`IF NOT EXISTS`); older versions ignore the table. A choice for a photo that never came in (a duplicate that was
//! skipped, a cancelled import) stays unused and is dropped after a week by the next reading pass that finds the table not empty ([`pending_exists`]) or the next [`remember`].

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use crate::db::Db;
use crate::meta_fields::FieldId;
use crate::xmp::Values;

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Which source wins when a photo's metadata are read (import window under "Mehr …", "Begleitdateien einlesen …").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MetaSource {
    /// per group the packet changed last
    #[default]
    Newer,
    /// the packet inside the photo (embedded XMP/IPTC) first, the XMP file where the photo has nothing
    Photo,
    /// the XMP file first, the packet inside the photo where the file has nothing
    SidecarFile,
}

impl MetaSource {
    /// All choices, in the order of the segment of the import window (Neuere · Foto · XMP-Datei).
    pub const ALL: [MetaSource; 3] = [MetaSource::Newer, MetaSource::Photo, MetaSource::SidecarFile];

    /// The key in templates (`metaSource`) and settings.
    pub fn key(self) -> &'static str {
        match self {
            MetaSource::Newer => "newer",
            MetaSource::Photo => "photo",
            MetaSource::SidecarFile => "sidecar",
        }
    }

    /// The choice of a key; `None` for an unknown one (the caller takes the default).
    pub fn from_key(k: &str) -> Option<MetaSource> {
        MetaSource::ALL.into_iter().find(|m| m.key() == k.trim())
    }

    /// Rank of a packet under this choice (lower wins before the time is looked at).
    fn rank(self, embedded: bool) -> u8 {
        match (self, embedded) {
            (MetaSource::Newer, _) => 0,
            (MetaSource::Photo, true) | (MetaSource::SidecarFile, false) => 0,
            _ => 1,
        }
    }
}

/// Where a packet was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// an XMP file beside the photo
    Sidecar(PathBuf),
    /// the photo itself (embedded XMP/IPTC)
    Embedded(PathBuf),
}

impl Origin {
    pub fn is_embedded(&self) -> bool {
        matches!(self, Origin::Embedded(_))
    }
    pub fn path(&self) -> &Path {
        match self {
            Origin::Sidecar(p) | Origin::Embedded(p) => p,
        }
    }
}

/// The metadata one source holds for one file.
#[derive(Clone, Debug)]
pub struct Packet {
    pub origin: Origin,
    /// our fields as read ([`crate::xmp::read_text`], keywords of the IPTC-IIM block when the XMP has none); `None`: a
    /// sidecar that is not readable XMP (broken)
    pub values: Option<Values>,
    /// the text of a sidecar (for the readers of the develop settings and other fields of it)
    pub text: Option<String>,
    /// time of the rating group / the keywords group in Unix seconds (see the module text); 0: unknown
    pub rating_time: i64,
    pub keywords_time: i64,
    /// modification time of the file the packet was read from
    pub mtime: Option<i64>,
    /// title, description, creator, copyright of the packet (only where it has them), and with the value `""` every text
    /// the packet marks as emptied in graineo ([`crate::xmp::CLEARED`])
    pub texts: Vec<(FieldId, String)>,
}

/// The packets of a group of files (one photo, or a RAW with its camera JPEG), each with the file it belongs to.
#[derive(Debug, Default)]
pub struct Gathered {
    /// the file that holds the marks of the group (the RAW of a pair, else the file itself)
    pub owner: i64,
    /// in order of precedence for a tie: sidecar of the RAW, sidecar of the JPEG, embedded of the RAW, of the JPEG
    pub packets: Vec<(i64, Packet)>,
    /// the files of the group (the photo, and the other half of a pair)
    files: Vec<PathBuf>,
}

impl Gathered {
    /// The paths of the files of the group.
    pub fn files(&self) -> Vec<&Path> {
        self.files.iter().map(PathBuf::as_path).collect()
    }

    /// The sidecar packet of `file`.
    pub fn sidecar_of(&self, file: i64) -> Option<&Packet> {
        self.packets.iter().find(|(f, p)| *f == file && !p.origin.is_embedded()).map(|(_, p)| p)
    }

    /// Title, description, creator and copyright for the original image of the owner: the sidecars of the group and the
    /// packet embedded in the camera JPEG of a pair (the RAW has none of its own, a JPEG's own metadata fill it), the
    /// first statement per field. Of the owner's own embedded packet only the marks of emptied texts: a photo's embedded
    /// texts are read from the file anyway ([`crate::meta_read`]). A text emptied on the camera JPEG says nothing about
    /// the RAW.
    pub fn owner_texts(&self) -> Vec<(FieldId, String)> {
        let mut out: Vec<(FieldId, String)> = Vec::new();
        for (file, p) in &self.packets {
            let own = *file == self.owner;
            for (id, v) in &p.texts {
                let counts = if v.is_empty() { own } else { !(own && p.origin.is_embedded()) };
                if counts && !out.iter().any(|(k, _)| k == id) {
                    out.push((*id, v.clone()));
                }
            }
        }
        out
    }

    /// The texts of `file` itself, for the half of a pair that is not the owner: its sidecar's, and the marks of emptied
    /// texts embedded in it.
    pub fn texts_of_file(&self, file: i64) -> Vec<(FieldId, String)> {
        let mut out: Vec<(FieldId, String)> = Vec::new();
        for (_, p) in self.packets.iter().filter(|(f, _)| *f == file) {
            for (id, v) in &p.texts {
                if (v.is_empty() || !p.origin.is_embedded()) && !out.iter().any(|(k, _)| k == id) {
                    out.push((*id, v.clone()));
                }
            }
        }
        out
    }

    /// The marks of the group under `pref`.
    pub fn resolve(&self, pref: MetaSource) -> Resolved {
        let packets: Vec<&Packet> = self.packets.iter().map(|(_, p)| p).collect();
        resolve_refs(&packets, pref)
    }
}

/// The winning marks of a group.
#[derive(Clone, Debug, Default)]
pub struct Resolved {
    /// only the mark fields are set: stars, flag, label (+ text/unmapped), keywords, their times and `has_rating` /
    /// `has_keywords` (false: no packet has the group)
    pub values: Values,
    pub rating_from: Option<Origin>,
    pub keywords_from: Option<Origin>,
}

impl Resolved {
    pub fn is_empty(&self) -> bool {
        self.rating_from.is_none() && self.keywords_from.is_none()
    }

    /// `base` (the values of a sidecar: copies, capture time correction, texts …) with the marks of this result.
    pub fn over(&self, mut base: Values) -> Values {
        let v = &self.values;
        base.stars = v.stars;
        base.flag = v.flag;
        base.label = v.label;
        base.label_text = v.label_text.clone();
        base.label_unmapped = v.label_unmapped;
        base.has_rating = v.has_rating;
        base.has_stars = v.has_stars;
        base.has_flag = v.has_flag;
        base.has_label = v.has_label;
        base.rating_time = v.rating_time;
        base.keywords = v.keywords.clone();
        base.has_keywords = v.has_keywords;
        base.keyword_time = v.keyword_time;
        base
    }
}

/// Which packet wins per group among `packets` (in order of precedence for a tie) under `pref`.
pub fn resolve(packets: &[Packet], pref: MetaSource) -> Resolved {
    let refs: Vec<&Packet> = packets.iter().collect();
    resolve_refs(&refs, pref)
}

fn resolve_refs(packets: &[&Packet], pref: MetaSource) -> Resolved {
    fn best<'a>(packets: &[&'a Packet], pref: MetaSource, has: impl Fn(&Values) -> bool, time: impl Fn(&Packet) -> i64) -> Option<&'a Packet> {
        let mut best: Option<&Packet> = None;
        for &p in packets {
            if !p.values.as_ref().is_some_and(&has) {
                continue;
            }
            let better = match best {
                None => true,
                Some(b) => {
                    let (rp, rb) = (pref.rank(p.origin.is_embedded()), pref.rank(b.origin.is_embedded()));
                    rp < rb || (rp == rb && time(p) > time(b))
                }
            };
            if better {
                best = Some(p);
            }
        }
        best
    }
    let mut out = Resolved::default();
    if let Some(p) = best(packets, pref, |v| v.has_rating, |p| p.rating_time) {
        let v = p.values.as_ref().expect("a packet with a rating has values");
        out.values.stars = v.stars;
        out.values.flag = v.flag;
        out.values.label = v.label;
        out.values.label_text = v.label_text.clone();
        out.values.label_unmapped = v.label_unmapped;
        out.values.has_rating = true;
        out.values.has_stars = v.has_stars;
        out.values.has_flag = v.has_flag;
        out.values.has_label = v.has_label;
        out.values.rating_time = Some(p.rating_time).filter(|t| *t > 0);
        out.rating_from = Some(p.origin.clone());
    }
    if let Some(p) = best(packets, pref, |v| v.has_keywords, |p| p.keywords_time) {
        let v = p.values.as_ref().expect("a packet with keywords has values");
        out.values.keywords = v.keywords.clone();
        out.values.has_keywords = true;
        out.values.keyword_time = Some(p.keywords_time).filter(|t| *t > 0);
        out.keywords_from = Some(p.origin.clone());
    }
    out
}

// ─────────────────────────────────────────────── where the packets are

/// Formats whose file carries an XMP packet and IPTC-IIM block that [`crate::exif_header`] reads (JPEG APP1/APP13,
/// TIFF and DNG tags 700 and 0x83BB, PNG `iTXt`, XMP only). HEIC and PSD are not read yet; other RAWs only have a
/// sidecar. Reading only: which files graineo writes into is [`crate::embed_writer`]'s.
pub fn embeds_metadata(format: &str) -> bool {
    matches!(format, "JPG" | "TIFF" | "DNG" | "PNG")
}

/// The sidecar of a file that exists, by the one rule: `NAME.xmp` first, `NAME.EXT.xmp` when that is missing – never
/// both. A JPEG, TIFF or HEIC beside a RAW (`raw_beside`) only has `NAME.EXT.xmp`: `NAME.xmp` belongs to the RAW.
/// `exists` says whether a file is there (a folder listing, or the disk).
pub fn sidecar_of(path: &Path, format: &str, raw_beside: bool, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let stem_form = crate::xmp::path(path, format, raw_beside);
    std::iter::once(stem_form.clone()).chain(crate::sidecar::ext_form(path, &stem_form)).find(|p| exists(p))
}

/// [`sidecar_of`] on the disk, for a file whose folder is not listed: `NAME.xmp` of a non-RAW only counts when no RAW of
/// the same name is in the folder (looked up only then).
pub fn sidecar_on_disk(path: &Path, format: &str) -> Option<PathBuf> {
    let stem_form = crate::xmp::path(path, format, false);
    let ext_form = crate::sidecar::ext_form(path, &stem_form);
    if crate::is_raw(format) {
        return std::iter::once(stem_form).chain(ext_form).find(|p| p.is_file());
    }
    if let Some(e) = ext_form.as_ref().filter(|e| e.is_file()) {
        // `NAME.EXT.xmp` beside a RAW, or alone when there is no `NAME.xmp`
        if !stem_form.is_file() || raw_beside_cached(path, format) {
            return Some(e.clone());
        }
    }
    (stem_form.is_file() && !raw_beside_cached(path, format)).then_some(stem_form)
}

fn mtime_of(p: &Path) -> Option<i64> {
    // a time in the future (clock of a NAS ahead) is capped to now: it must not win over later changes in the library
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| (d.as_secs() as i64).min(crate::now()))
}

/// The four texts a packet's values carry, and every emptied one (`""`).
fn texts_of(w: &Values) -> Vec<(FieldId, String)> {
    let emptied = w.extra_texts.iter().filter(|(_, v)| v.is_empty()).filter_map(|(n, _)| Some((crate::text_fields::by_xmp_name(n)?, String::new())));
    [(FieldId::Title, &w.title), (FieldId::Description, &w.description), (FieldId::Creator, &w.creator), (FieldId::Copyright, &w.copyright)]
        .into_iter()
        .filter_map(|(id, v)| v.as_deref().map(|t| (id, t.trim().to_string())))
        .chain(emptied)
        .collect()
}

/// The packet of the sidecar `xp` (`None`: not there). A file that cannot be read as XMP gives a packet without values.
pub fn sidecar_packet(xp: &Path) -> Option<Packet> {
    let mtime = mtime_of(xp);
    let text = match crate::xmp::read_limited(xp) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(Packet { origin: Origin::Sidecar(xp.to_path_buf()), values: None, text: None, rating_time: mtime.unwrap_or(0), keywords_time: mtime.unwrap_or(0), mtime, texts: Vec::new() }),
    };
    let Some(values) = crate::xmp::read_text(&text) else {
        return Some(Packet { origin: Origin::Sidecar(xp.to_path_buf()), values: None, text: None, rating_time: mtime.unwrap_or(0), keywords_time: mtime.unwrap_or(0), mtime, texts: Vec::new() });
    };
    let stamped = crate::xmp::metadata_date(&text).map(|t| t.min(crate::now()));
    let time = |own: Option<i64>| own.or(stamped).or(mtime).unwrap_or(0);
    Some(Packet {
        origin: Origin::Sidecar(xp.to_path_buf()),
        rating_time: time(values.rating_time),
        keywords_time: time(values.keyword_time),
        texts: texts_of(&values),
        values: Some(values),
        text: Some(text),
        mtime,
    })
}

/// The packet embedded in the photo `path` (XMP and IPTC-IIM), `None` when the file carries nothing of ours.
pub fn embedded_packet(path: &Path) -> Option<Packet> {
    let h = crate::exif_header::read(path)?;
    embedded_from(path, &h, mtime_of(path))
}

/// [`embedded_packet`] from the header of a file read already: its XMP packet, its IPTC-IIM block and the marks of
/// its TIFF tags (rating 0x4746, the Windows "XP" title and keywords), in this order of precedence.
pub fn embedded_from(path: &Path, h: &crate::exif_header::Header, mtime: Option<i64>) -> Option<Packet> {
    let xml = h.xmp.as_deref().map(|x| String::from_utf8_lossy(x).into_owned());
    let mut values = xml.as_deref().and_then(crate::xmp::read_text);
    let iim = h.iptc.as_deref().map(iim_marks).unwrap_or_default();
    let tiff_rating = h.rating.filter(|r| *r > 0);
    if values.is_none() && iim.keywords.is_empty() && iim.texts.is_empty() && tiff_rating.is_none() && h.xp_keywords.is_empty() && h.texts.title.is_none() {
        return None;
    }
    let mut w = values.take().unwrap_or_default();
    // IPTC-IIM keywords only count when the XMP has none (the XMP knows the hierarchy, IIM is flat)
    if !w.has_keywords && !iim.keywords.is_empty() {
        w.keywords = iim.keywords;
        w.has_keywords = true;
    }
    if !w.has_keywords && !h.xp_keywords.is_empty() {
        w.keywords = h.xp_keywords.clone();
        w.has_keywords = true;
    }
    if let Some(stars) = tiff_rating.filter(|_| !w.has_stars) {
        (w.stars, w.has_stars, w.has_rating) = (stars, true, true);
    }
    let stamped = xml.as_deref().and_then(crate::xmp::metadata_date).map(|t| t.min(crate::now()));
    // "no stars" without a time is what a camera writes as its default (`xmp:Rating="0"`): no statement, so it never
    // clears what the library has; a rating program stamps its changes (`xmp:MetadataDate`)
    if w.has_stars && w.stars == 0 && w.flag == 0 && stamped.is_none() && w.rating_time.is_none() {
        w.has_stars = false;
        w.has_rating = w.has_label || w.has_flag;
    }
    let time = |own: Option<i64>| own.or(stamped).or(mtime).unwrap_or(0);
    let mut texts = texts_of(&w);
    for (id, v) in iim.texts.into_iter().chain(h.texts.title.clone().map(|t| (FieldId::Title, t))) {
        if !texts.iter().any(|(k, _)| *k == id) {
            texts.push((id, v));
        }
    }
    Some(Packet { origin: Origin::Embedded(path.to_path_buf()), rating_time: time(w.rating_time), keywords_time: time(w.keyword_time), values: Some(w), text: None, mtime, texts })
}

/// What the IPTC-IIM block says that we take over.
#[derive(Default)]
struct IimMarks {
    keywords: Vec<String>,
    texts: Vec<(FieldId, String)>,
}

/// Keywords (2:25, one per dataset) and the texts (2:05 title, 2:80 creator, 2:116 copyright, 2:120 description) of an
/// IPTC-IIM block. The character set comes from 1:90 (`ESC % G` = UTF-8); without it see below.
fn iim_marks(b: &[u8]) -> IimMarks {
    let mut out = IimMarks::default();
    let mut sets: Vec<(u8, u8, &[u8])> = Vec::new();
    let mut i = 0usize;
    while i + 5 <= b.len() && b[i] == 0x1C {
        let len = u16::from_be_bytes([b[i + 3], b[i + 4]]) as usize;
        if len & 0x8000 != 0 {
            break;
        }
        let Some(data) = b.get(i + 5..i + 5 + len) else { break };
        sets.push((b[i + 1], b[i + 2], data));
        i += 5 + len;
    }
    let utf8 = sets.iter().any(|(r, d, v)| *r == 1 && *d == 90 && v.starts_with(&[0x1B, 0x25, 0x47]));
    // without the mark: UTF-8 where the bytes are valid UTF-8 (many programs write it unmarked), else Latin-1,
    // as `meta_read::iptc_fields` reads the same block
    let text = |data: &[u8]| -> String {
        let t: String = if utf8 { String::from_utf8_lossy(data).into_owned() } else { crate::exif_header::decode_text(data) };
        t.trim_matches(char::from(0)).trim().to_string()
    };
    for (_, ds, data) in sets.iter().filter(|(r, ..)| *r == 2) {
        let t = text(data);
        if t.is_empty() {
            continue;
        }
        match ds {
            25 => {
                if !out.keywords.iter().any(|k| k.to_lowercase() == t.to_lowercase()) {
                    out.keywords.push(t);
                }
            }
            5 => out.texts.push((FieldId::Title, t)),
            80 => out.texts.push((FieldId::Creator, t)),
            116 => out.texts.push((FieldId::Copyright, t)),
            120 => out.texts.push((FieldId::Description, t)),
            _ => {}
        }
    }
    out
}

/// The packets of one file: its sidecar and, for a format that embeds metadata, the file itself. `raw_beside`: a RAW of
/// the same name lies in the folder; `exists` as for [`sidecar_of`].
pub fn packets_of(path: &Path, format: &str, raw_beside: bool, exists: &dyn Fn(&Path) -> bool) -> Vec<Packet> {
    let mut out = Vec::new();
    if let Some(p) = sidecar_of(path, format, raw_beside, exists).and_then(|xp| sidecar_packet(&xp)) {
        out.push(p);
    }
    if embeds_metadata(format) {
        out.extend(embedded_packet(path));
    }
    out
}

/// The packets of the group of `file`: the file itself, and for a RAW with a camera JPEG (or the JPEG of a pair) the
/// other half as well. `raw_beside`/`exists` as for [`packets_of`] (for the file; the partner is looked at by the pair
/// rule: a camera JPEG has a RAW beside it, a RAW has none).
pub fn gather(db: &Db, file: i64, path: &Path, format: &str, raw_beside: bool, exists: &dyn Fn(&Path) -> bool) -> Gathered {
    let owner = crate::pair_version::mark_owner_file(&db.conn, file);
    // the other halves: the RAW of a camera JPEG, the camera JPEGs of a RAW (all of them: `a.jpg` and `a.jpeg` may both
    // lie beside it, and the result must not depend on which one is read)
    let partners: Vec<i64> = if owner != file {
        std::iter::once(owner).chain(crate::pair_version::camera_jpeg_files(&db.conn, owner)).filter(|p| *p != file).collect()
    } else if crate::is_raw(format) {
        crate::pair_version::camera_jpeg_files(&db.conn, file)
    } else {
        Vec::new()
    };
    let mut sides: Vec<(i64, PathBuf, String, bool)> = vec![(file, path.to_path_buf(), format.to_string(), raw_beside)];
    for p in partners {
        if let Some(pp) = db.file_path(p) {
            let pf = db.conn.query_row("SELECT format FROM file WHERE id = ?1", [p], |r| r.get::<_, String>(0)).unwrap_or_default();
            let rb = !crate::is_raw(&pf);
            sides.push((p, pp, pf, rb));
        }
    }
    // the RAW first (it owns the marks and wins a tie)
    sides.sort_by_key(|(id, ..)| (*id != owner, *id));
    let files: Vec<PathBuf> = sides.iter().map(|(_, p, ..)| p.clone()).collect();
    let per_side: Vec<(i64, Vec<Packet>)> = sides.into_iter().map(|(id, p, fm, rb)| (id, packets_of(&p, &fm, rb, exists))).collect();
    // ties: sidecars before embedded packets, the RAW's before the JPEG's
    let mut packets = Vec::new();
    for embedded in [false, true] {
        for (id, ps) in &per_side {
            packets.extend(ps.iter().filter(|p| p.origin.is_embedded() == embedded).map(|p| (*id, p.clone())));
        }
    }
    Gathered { owner, packets, files }
}

// ─────────────────────────────────────────────── the choice of an import, until the first reading

/// Pending choices older than this many days are dropped (photos that never came in).
const PENDING_DAYS: i64 = 7;

fn key_of(p: &Path) -> String {
    crate::path_key(&p.to_string_lossy())
}

/// Remember the choice of an import for these photos (absolute paths) until they are read for the first time. Nothing is
/// stored for the default ([`MetaSource::Newer`]). Call it before the photos are entered in the library.
pub fn remember(conn: &Connection, paths: &[PathBuf], pref: MetaSource) -> R<()> {
    if pref == MetaSource::Newer || paths.is_empty() {
        return Ok(());
    }
    let now = crate::now();
    conn.execute("DELETE FROM meta_source_pending WHERE time < ?1", [now - PENDING_DAYS * 86_400]).map_err(f)?;
    let tx = conn.unchecked_transaction().map_err(f)?;
    {
        let mut st = tx.prepare_cached("INSERT INTO meta_source_pending(path, pref, time) VALUES(?1, ?2, ?3) ON CONFLICT(path) DO UPDATE SET pref = excluded.pref, time = excluded.time").map_err(f)?;
        for p in paths {
            st.execute(params![key_of(p), pref.key(), now]).map_err(f)?;
        }
    }
    tx.commit().map_err(f)
}

/// Is any choice of an import waiting? One look per block of files: with none (the usual case) the files are read
/// without asking the table for each of them.
pub(crate) fn pending_exists(conn: &Connection) -> bool {
    let any = |conn: &Connection| conn.query_row("SELECT EXISTS(SELECT 1 FROM meta_source_pending)", [], |r| r.get(0)).unwrap_or(false);
    if !any(conn) {
        return false;
    }
    // choices for photos that never came in (a skipped duplicate, a cancelled import) are dropped here, in every pass
    // that finds some, not only when the next import leaves one
    let _ = conn.execute("DELETE FROM meta_source_pending WHERE time < ?1", [crate::now() - PENDING_DAYS * 86_400]);
    any(conn)
}

/// The choice remembered for the first reading of the file `own`: its own, else that of the other half of its pair
/// (`others`). Only the file's own entry is used up ([`forget`]): the other half still finds its own when it is read, so
/// both halves of a pair are read under the same choice whichever comes first. The default when none was remembered.
pub(crate) fn pending_choice(conn: &Connection, own: &Path, others: &[&Path]) -> MetaSource {
    let get = |p: &Path| -> Option<MetaSource> { conn.query_row("SELECT pref FROM meta_source_pending WHERE path = ?1", [key_of(p)], |r| r.get::<_, String>(0)).ok().and_then(|k| MetaSource::from_key(&k)) };
    get(own).or_else(|| others.iter().filter(|p| **p != own).find_map(|p| get(p))).unwrap_or_default()
}

/// Use up the remembered choice of this photo (in the transaction that takes its reading over).
pub(crate) fn forget(conn: &Connection, path: &Path) {
    let _ = conn.execute("DELETE FROM meta_source_pending WHERE path = ?1", [key_of(path)]);
}

/// Folder listings for [`sidecar_on_disk`]: the stems of the RAWs of the folder last asked about, kept a few seconds (a
/// pass over a folder asks for each of its photos in turn; a listing per photo would be minutes for a large folder, and
/// far worse on a network drive).
static RAW_STEMS: std::sync::Mutex<Option<(PathBuf, sysdirs::clock::Instant, std::sync::Arc<std::collections::HashSet<String>>)>> = std::sync::Mutex::new(None);

fn raw_beside_cached(path: &Path, format: &str) -> bool {
    if crate::is_raw(format) {
        return false;
    }
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem().map(|s| s.to_string_lossy().to_lowercase())) else { return false };
    let hit = {
        let cache = RAW_STEMS.lock().unwrap_or_else(|e| e.into_inner());
        cache.as_ref().filter(|(d, at, _)| d == dir && at.elapsed() < std::time::Duration::from_secs(5)).map(|(_, _, s)| s.clone())
    };
    let stems = match hit {
        Some(s) => s,
        None => {
            // the folder is listed outside the lock (a network drive can take long): another thread meanwhile only lists
            // it too
            let s: std::collections::HashSet<String> = std::fs::read_dir(dir)
                .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).filter(|n| crate::format_from_extension(n).is_some_and(crate::is_raw)).filter_map(|n| Path::new(&n).file_stem().map(|s| s.to_string_lossy().to_lowercase())).collect())
                .unwrap_or_default();
            let s = std::sync::Arc::new(s);
            *RAW_STEMS.lock().unwrap_or_else(|e| e.into_inner()) = Some((dir.to_path_buf(), sysdirs::clock::Instant::now(), s.clone()));
            s
        }
    };
    stems.contains(&stem)
}

/// Does the library hold a remembered choice for this path (tests, diagnostics)?
pub fn pending_for(conn: &Connection, path: &Path) -> Option<MetaSource> {
    conn.query_row("SELECT pref FROM meta_source_pending WHERE path = ?1", [key_of(path)], |r| r.get::<_, String>(0)).ok().and_then(|k| MetaSource::from_key(&k))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(embedded: bool, rating: Option<(u8, i64)>, keywords: Option<(&[&str], i64)>) -> Packet {
        let mut v = Values::default();
        if let Some((s, _)) = rating {
            v.stars = s;
            v.has_rating = true;
        }
        if let Some((k, _)) = keywords {
            v.keywords = k.iter().map(|x| x.to_string()).collect();
            v.has_keywords = true;
        }
        let p = PathBuf::from(if embedded { "/x/a.jpg" } else { "/x/a.xmp" });
        Packet {
            origin: if embedded { Origin::Embedded(p) } else { Origin::Sidecar(p) },
            values: Some(v),
            text: None,
            rating_time: rating.map_or(0, |r| r.1),
            keywords_time: keywords.map_or(0, |k| k.1),
            mtime: None,
            texts: Vec::new(),
        }
    }

    #[test]
    fn keys_round_trip_and_unknown_is_none() {
        for m in MetaSource::ALL {
            assert_eq!(MetaSource::from_key(m.key()), Some(m));
        }
        assert_eq!(MetaSource::from_key("x"), None);
        assert_eq!(MetaSource::default(), MetaSource::Newer);
    }

    #[test]
    fn newer_photo_and_sidecar_choose_per_group() {
        // the sidecar is old and has a rating and keywords, the photo is newer with a rating only
        let ps = vec![packet(false, Some((2, 100)), Some((&["Alt"], 100))), packet(true, Some((4, 200)), None)];
        let r = resolve(&ps, MetaSource::Newer);
        assert_eq!(r.values.stars, 4, "the newer rating");
        assert_eq!(r.values.keywords, vec!["Alt".to_string()], "the group only the sidecar has");
        assert!(r.rating_from.as_ref().unwrap().is_embedded() && !r.keywords_from.as_ref().unwrap().is_embedded());
        assert_eq!(resolve(&ps, MetaSource::Photo).values.stars, 4);
        assert_eq!(resolve(&ps, MetaSource::SidecarFile).values.stars, 2, "the XMP file first although older");
        // a preference is no exclusion
        let only_photo = vec![packet(true, Some((5, 10)), None)];
        assert_eq!(resolve(&only_photo, MetaSource::SidecarFile).values.stars, 5);
        let only_side = vec![packet(false, Some((1, 10)), None)];
        assert_eq!(resolve(&only_side, MetaSource::Photo).values.stars, 1);
    }

    #[test]
    fn a_tie_goes_to_the_first_packet() {
        let ps = vec![packet(false, Some((2, 100)), None), packet(true, Some((4, 100)), None)];
        assert_eq!(resolve(&ps, MetaSource::Newer).values.stars, 2, "the sidecar comes first in the order");
    }

    #[test]
    fn iim_keywords_follow_the_character_set() {
        let mut b = vec![0x1C, 1, 90, 0, 3, 0x1B, b'%', b'G'];
        for k in ["Libelle", "Café"] {
            b.extend_from_slice(&[0x1C, 2, 25]);
            b.extend_from_slice(&(k.len() as u16).to_be_bytes());
            b.extend_from_slice(k.as_bytes());
        }
        assert_eq!(iim_marks(&b).keywords, vec!["Libelle".to_string(), "Café".to_string()]);
        // Latin-1 without 1:90: byte 0xE9 is é
        let mut l = vec![0x1C, 2, 25, 0, 4, b'C', b'a', b'f', 0xE9];
        l.extend_from_slice(&[0x1C, 2, 25, 0, 4, b'c', b'a', b'f', 0xE9]);
        assert_eq!(iim_marks(&l).keywords, vec!["Café".to_string()], "repeated keyword once");
    }

    #[test]
    fn iim_without_a_character_set_mark() {
        // valid UTF-8 without 1:90 is UTF-8 (written unmarked by many programs), anything else Latin-1
        let k = "Küste";
        let mut b = vec![0x1C, 2, 25];
        b.extend_from_slice(&(k.len() as u16).to_be_bytes());
        b.extend_from_slice(k.as_bytes());
        b.extend_from_slice(&[0x1C, 2, 80, 0, 4, b'J', 0xF6, b'r', b'g']);
        let m = iim_marks(&b);
        assert_eq!(m.keywords, vec!["Küste".to_string()]);
        assert_eq!(m.texts, vec![(FieldId::Creator, "Jörg".to_string())]);
    }

    /// Marks that stand only in TIFF tags (Windows rating and "XP" texts) are read; XMP wins where both speak.
    #[test]
    fn embedded_marks_from_tiff_tags() {
        use crate::exif_header::Header;
        let p = Path::new("a.jpg");
        let mut h = Header::default();
        assert!(embedded_from(p, &h, None).is_none(), "nothing there");
        h.rating = Some(0);
        assert!(embedded_from(p, &h, None).is_none(), "rating 0 says nothing");
        h.rating = Some(4);
        h.xp_keywords = vec!["sea".into(), "coast".into()];
        h.texts.title = Some("A title".into());
        let k = embedded_from(p, &h, Some(7)).unwrap();
        let v = k.values.as_ref().unwrap();
        assert_eq!((v.stars, v.has_stars, v.has_rating), (4, true, true));
        assert_eq!(v.keywords, vec!["sea".to_string(), "coast".to_string()]);
        assert!(k.texts.contains(&(FieldId::Title, "A title".to_string())));
        h.xmp = Some(br#"<x:xmpmeta><rdf:RDF><rdf:Description xmp:Rating="2" xmp:MetadataDate="2020-01-01T00:00:00Z"><dc:subject><rdf:Bag><rdf:li>harbour</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#.to_vec());
        let k = embedded_from(p, &h, Some(7)).unwrap();
        let v = k.values.as_ref().unwrap();
        assert_eq!((v.stars, v.keywords.clone()), (2, vec!["harbour".to_string()]));
    }

    #[test]
    fn iso_times_are_unix_seconds() {
        assert_eq!(crate::xmp::parse_iso_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(crate::xmp::parse_iso_time("2026-12-18T10:11:12+01:00"), crate::xmp::parse_iso_time("2026-12-18T09:11:12Z"));
        assert_eq!(crate::xmp::parse_iso_time("2000-03-01T00:00:00.5-02:00"), Some(951_868_800 + 7200));
        assert_eq!(crate::xmp::parse_iso_time("2000-03-01"), Some(951_868_800));
        assert_eq!(crate::xmp::parse_iso_time("nonsense"), None);
    }
}
