//! Replaces the embedded metadata of a finished JPEG *file* (the XMP packet in APP1 and the IPTC-IIM block in the
//! Photoshop resources of APP13) and nothing else. Pure bytes in, bytes out: no files, no platform code.
//!
//! This is the one place that changes a photo of the person (option "Metadaten in JPEG-Dateien schreiben", see
//! the project notes), so it refuses whenever it is not sure:
//! - Every byte outside the replaced segments stays as it is: EXIF (incl. MakerNote), ICC, JFIF, other APPn, COM, the
//!   image data and everything after the end of the image (see [`image_key`]).
//! - The only structure that depends on absolute positions is the Multi-Picture index (APP2 `MPF`): its size and
//!   offset fields are adjusted by exactly the number of bytes the replacement adds or removes; an index that is not
//!   consistent with the file is refused.
//! - A managed segment *before* the EXIF block, several XMP packets, an unreadable Photoshop block, a packet that does
//!   not fit into one segment (Extended XMP is never touched) and data after the end of the image of an unknown kind
//!   are refused ([`Refusal`]).
//! - The result is checked here once more: it parses, [`image_key`] is unchanged, and reading it gives what was put in.

use sha2::{Digest, Sha256};

/// One IPTC-IIM dataset: record, dataset number, bytes.
pub type Dataset = (u8, u8, Vec<u8>);

/// Why a file is not changed. The file stays as it is; the library shows the reason in one word ([`Refusal::word`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotJpeg,
    Truncated,
    /// a segment that cannot be parsed
    Malformed,
    NoScan,
    SeveralXmp,
    BadXmp,
    BadIrb,
    /// the packet or the Photoshop block does not fit into one segment
    TooLarge,
    /// data after the end of the image that is neither a Multi-Picture image nor a Google motion photo video
    TrailingData,
    /// the Multi-Picture index is not consistent with the file
    MpfOrder,
    /// the XMP or Photoshop segment is before the EXIF block: replacing it would move EXIF, whose offsets may be absolute
    ManagedBeforeExif,
    /// the file carries a content credential (C2PA/JUMBF in APP11): any change of the bytes would break its signature
    Signed,
    /// the check of the result failed (a programming error, never written)
    Internal,
}

impl Refusal {
    /// The reason in one word (German translation key; the library lists it per file).
    pub fn word(self) -> &'static str {
        match self {
            Refusal::NotJpeg => "kein JPEG",
            Refusal::Truncated | Refusal::Malformed | Refusal::NoScan => "beschädigt",
            Refusal::SeveralXmp | Refusal::BadXmp | Refusal::BadIrb | Refusal::MpfOrder | Refusal::ManagedBeforeExif => "ungewöhnlich",
            Refusal::TooLarge => "zu viele Metadaten",
            Refusal::TrailingData => "Zusatzdaten",
            Refusal::Signed => "signiert",
            Refusal::Internal => "Prüfung",
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Kinds of data after the end of the image that are accepted (Besitzerentscheidung E12: everything else refused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrailerKind {
    /// further images of a Multi-Picture file (the index is adjusted)
    Mpf,
    /// the video of a Google motion photo (the offsets count from the end of the file)
    GoogleMotionPhoto,
}
pub const ALLOW_TRAILER_KINDS: &[TrailerKind] = &[TrailerKind::Mpf, TrailerKind::GoogleMotionPhoto];

/// What a file carries of the two managed blocks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Embedded {
    /// the main XMP packet (Extended XMP is not included)
    pub xmp: Option<String>,
    /// the datasets of the IPTC-IIM resource (0x0404); `None`: the file has none
    pub iim: Option<Vec<Dataset>>,
    /// the IPTC digest resource (0x0425)
    pub digest: Option<[u8; 16]>,
}

pub const XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const EXT_XMP_ID: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const PS_ID: &[u8] = b"Photoshop 3.0\0";
const EXIF_ID: &[u8] = b"Exif\0\0";
const MPF_ID: &[u8] = b"MPF\0";
/// Largest XMP packet: a segment holds 65 533 bytes of payload, minus the identifier (29); a little less to be safe.
pub const MAX_XMP: usize = 65_502;
const IRB_IIM: u16 = 0x0404;
const IRB_DIGEST: u16 = 0x0425;
/// Largest file the writer looks at (the check reads it several times).
pub const MAX_FILE: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
struct Seg {
    marker: u8,
    start: usize,
    end: usize,
}

impl Seg {
    fn payload<'a>(&self, d: &'a [u8]) -> &'a [u8] {
        &d[self.start + 4..self.end]
    }
}

struct Layout {
    /// the segments before the first scan (SOS excluded)
    head: Vec<Seg>,
    /// the first byte after the end of the first image
    primary_end: usize,
}

fn u16be(d: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?]) as usize)
}

/// The header segments up to the first scan and the position of its marker. `Ok(None)`: `d` ends before the scan and is
/// not the whole file (`complete` false): more bytes are needed.
fn parse_head(d: &[u8], complete: bool) -> Result<Option<(Vec<Seg>, usize)>, Refusal> {
    if d.get(..3) != Some(&[0xFF, 0xD8, 0xFF]) {
        return Err(if d.len() < 3 && !complete { return Ok(None) } else { Refusal::NotJpeg });
    }
    let more = |d: &[u8], i: usize| -> Result<Option<(Vec<Seg>, usize)>, Refusal> {
        if !complete {
            Ok(None)
        } else {
            Err(if i >= d.len() { Refusal::Truncated } else { Refusal::Malformed })
        }
    };
    let mut head = Vec::new();
    let mut i = 2;
    // header segments up to the first scan
    loop {
        // fill bytes
        while d.get(i) == Some(&0xFF) && d.get(i + 1) == Some(&0xFF) {
            i += 1;
        }
        if d.get(i) != Some(&0xFF) {
            if i >= d.len() {
                return more(d, i);
            }
            return Err(Refusal::Malformed);
        }
        let Some(&m) = d.get(i + 1) else { return more(d, i + 1) };
        match m {
            0xD9 => return Err(Refusal::NoScan),
            0xD8 | 0x00 | 0x01 | 0xD0..=0xD7 => return Err(Refusal::Malformed),
            0xDA => break,
            _ => {}
        }
        let Some(len) = u16be(d, i + 2) else { return more(d, i + 2) };
        if len < 2 {
            return Err(Refusal::Malformed);
        }
        let end = i + 2 + len;
        if end > d.len() {
            return more(d, end);
        }
        head.push(Seg { marker: m, start: i, end });
        i = end;
    }
    Ok(Some((head, i)))
}

fn parse(d: &[u8]) -> Result<Layout, Refusal> {
    if d.len() > MAX_FILE {
        return Err(Refusal::TooLarge);
    }
    let (head, mut i) = parse_head(d, true)?.ok_or(Refusal::Truncated)?;
    // the scan(s) up to the end of the image
    let primary_end = loop {
        // here: a marker at i
        while d.get(i) == Some(&0xFF) && d.get(i + 1) == Some(&0xFF) {
            i += 1;
        }
        if d.get(i) != Some(&0xFF) {
            return Err(Refusal::Malformed);
        }
        let m = *d.get(i + 1).ok_or(Refusal::Truncated)?;
        if m == 0xD9 {
            break i + 2;
        }
        if m == 0xD8 || m == 0x00 || m == 0x01 || (0xD0..=0xD7).contains(&m) {
            return Err(Refusal::Malformed);
        }
        let len = u16be(d, i + 2).ok_or(Refusal::Truncated)?;
        if len < 2 || i + 2 + len > d.len() {
            return Err(if len < 2 { Refusal::Malformed } else { Refusal::Truncated });
        }
        // a packet or Photoshop block behind the first scan: not looked at by this writer, so a second one would be added
        let body = &d[i + 4..i + 2 + len];
        if (m == 0xE1 && body.starts_with(XMP_ID)) || (m == 0xED && body.starts_with(PS_ID)) {
            return Err(Refusal::SeveralXmp);
        }
        i += 2 + len;
        if m == 0xDA {
            // entropy-coded data up to the next marker that is not a stuffed byte or a restart
            loop {
                let Some(p) = d[i..].iter().position(|&b| b == 0xFF) else { return Err(Refusal::Truncated) };
                i += p;
                match d.get(i + 1) {
                    None => return Err(Refusal::Truncated),
                    Some(0x00) | Some(0xD0..=0xD7) => i += 2,
                    Some(0xFF) => i += 1,
                    Some(_) => break,
                }
            }
        }
    };
    Ok(Layout { head, primary_end })
}

/// The managed segments (XMP packets, Photoshop blocks) of the header.
fn managed(d: &[u8], head: &[Seg]) -> (Vec<Seg>, Vec<Seg>) {
    let (mut x, mut p) = (Vec::new(), Vec::new());
    for s in head {
        let pl = s.payload(d);
        if s.marker == 0xE1 && pl.starts_with(XMP_ID) {
            x.push(*s);
        } else if s.marker == 0xED && pl.starts_with(PS_ID) {
            p.push(*s);
        }
    }
    (x, p)
}

// ───────────────────────────────────────────────────────────────────────── Photoshop resources and IPTC-IIM

struct Irb<'a> {
    id: u16,
    /// the whole resource, with its padding
    raw: &'a [u8],
    data: &'a [u8],
}

fn irb_parse(p: &[u8]) -> Result<Vec<Irb<'_>>, Refusal> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < p.len() {
        if p.len() - i < 12 || &p[i..i + 4] != b"8BIM" {
            return Err(Refusal::BadIrb);
        }
        let id = u16::from_be_bytes([p[i + 4], p[i + 5]]);
        let mut name = 1 + p[i + 6] as usize;
        if name % 2 == 1 {
            name += 1;
        }
        let at = i + 6 + name;
        let size = p.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or(Refusal::BadIrb)?;
        let (ds, de) = (at + 4, (at + 4).checked_add(size).ok_or(Refusal::BadIrb)?);
        if de > p.len() {
            return Err(Refusal::BadIrb);
        }
        let end = (de + (size & 1)).min(p.len());
        v.push(Irb { id, raw: &p[i..end], data: &p[ds..de] });
        i = end;
    }
    Ok(v)
}

fn irb_make(id: u16, data: &[u8]) -> Vec<u8> {
    let mut v = b"8BIM".to_vec();
    v.extend_from_slice(&id.to_be_bytes());
    v.extend_from_slice(&[0, 0]);
    v.extend_from_slice(&(data.len() as u32).to_be_bytes());
    v.extend_from_slice(data);
    if data.len() % 2 == 1 {
        v.push(0);
    }
    v
}

/// The datasets of an IPTC-IIM block. Trailing zero bytes are ignored; anything else that is not a dataset of the
/// standard form (marker 0x1C, length below 32 768) is [`Refusal::BadIrb`].
pub fn iim_parse(b: &[u8]) -> Result<Vec<Dataset>, Refusal> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != 0x1C {
            if b[i..].iter().all(|&x| x == 0) {
                break;
            }
            return Err(Refusal::BadIrb);
        }
        let h = b.get(i + 1..i + 5).ok_or(Refusal::BadIrb)?;
        let len = u16::from_be_bytes([h[2], h[3]]) as usize;
        if len & 0x8000 != 0 {
            return Err(Refusal::BadIrb);
        }
        let data = b.get(i + 5..i + 5 + len).ok_or(Refusal::BadIrb)?;
        v.push((h[0], h[1], data.to_vec()));
        i += 5 + len;
    }
    Ok(v)
}

/// The IIM block of these datasets (each at most 32 767 bytes; longer ones are refused by the caller).
pub fn iim_encode(sets: &[Dataset]) -> Result<Vec<u8>, Refusal> {
    let mut v = Vec::new();
    for (r, d, data) in sets {
        if data.len() > 0x7FFF {
            return Err(Refusal::TooLarge);
        }
        v.extend_from_slice(&[0x1C, *r, *d]);
        v.extend_from_slice(&(data.len() as u16).to_be_bytes());
        v.extend_from_slice(data);
    }
    Ok(v)
}

/// The IPTC digest: MD5 of the IIM block.
pub fn iim_digest(block: &[u8]) -> [u8; 16] {
    md5::compute(block).0
}

// ───────────────────────────────────────────────────────────────────────── Multi-Picture index

struct Mpf {
    seg: Seg,
    big: bool,
    /// absolute position of the entries of the MP index (16 bytes each)
    entries: usize,
    n: usize,
    /// absolute position of the TIFF header (the base of the offsets)
    base: usize,
}

impl Mpf {
    fn u32(&self, d: &[u8], at: usize) -> Option<u32> {
        let b = d.get(at..at + 4)?;
        let a = [b[0], b[1], b[2], b[3]];
        Some(if self.big { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) })
    }
    fn put(&self, d: &mut [u8], at: usize, v: u32) {
        let b = if self.big { v.to_be_bytes() } else { v.to_le_bytes() };
        d[at..at + 4].copy_from_slice(&b);
    }
    fn size_at(&self, i: usize) -> usize {
        self.entries + 16 * i + 4
    }
    fn offset_at(&self, i: usize) -> usize {
        self.entries + 16 * i + 8
    }
}

fn find_mpf(d: &[u8], lay: &Layout) -> Result<Option<Mpf>, Refusal> {
    let mut found = lay.head.iter().filter(|s| s.marker == 0xE2 && s.payload(d).starts_with(MPF_ID));
    let Some(seg) = found.next().copied() else { return Ok(None) };
    if found.next().is_some() {
        return Err(Refusal::MpfOrder);
    }
    let base = seg.start + 4 + MPF_ID.len();
    let big = match d.get(base..base + 2) {
        Some(b"MM") => true,
        Some(b"II") => false,
        _ => return Err(Refusal::MpfOrder),
    };
    let mut m = Mpf { seg, big, entries: 0, n: 0, base };
    let rd16 = |at: usize| -> Option<usize> {
        let b = d.get(at..at + 2)?;
        Some(if big { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) } as usize)
    };
    let ifd = base + m.u32(d, base + 4).ok_or(Refusal::MpfOrder)? as usize;
    let count = rd16(ifd).ok_or(Refusal::MpfOrder)?;
    let mut entries = None;
    for k in 0..count {
        let e = ifd + 2 + 12 * k;
        if rd16(e) == Some(0xB002) {
            let (kind, cnt, val) = (rd16(e + 2).ok_or(Refusal::MpfOrder)?, m.u32(d, e + 4).ok_or(Refusal::MpfOrder)? as usize, m.u32(d, e + 8).ok_or(Refusal::MpfOrder)? as usize);
            if kind != 7 || cnt == 0 || cnt % 16 != 0 {
                return Err(Refusal::MpfOrder);
            }
            entries = Some((base + val, cnt / 16));
        }
    }
    let (at, n) = entries.ok_or(Refusal::MpfOrder)?;
    if at < seg.start + 4 || at + 16 * n > seg.end {
        return Err(Refusal::MpfOrder);
    }
    m.entries = at;
    m.n = n;
    // consistent with the file: the first image is the one before the second, its size field says so
    let size0 = m.u32(d, m.size_at(0)).ok_or(Refusal::MpfOrder)? as usize;
    if size0 != lay.primary_end || m.u32(d, m.offset_at(0)) != Some(0) {
        return Err(Refusal::MpfOrder);
    }
    for i in 1..n {
        let off = m.u32(d, m.offset_at(i)).ok_or(Refusal::MpfOrder)? as usize;
        let at = base.checked_add(off).ok_or(Refusal::MpfOrder)?;
        if at < lay.primary_end || d.get(at..at + 3) != Some(&[0xFF, 0xD8, 0xFF]) {
            return Err(Refusal::MpfOrder);
        }
    }
    Ok(Some(m))
}

// ───────────────────────────────────────────────────────────────────────── reading

/// A file looked at once: [`Parsed::embedded`], [`Parsed::rewrite`] and the comparison share the one pass over the image
/// data (which is most of the time for a 20 MB file).
pub struct Parsed<'a> {
    d: &'a [u8],
    lay: Layout,
}

impl<'a> Parsed<'a> {
    pub fn new(d: &'a [u8]) -> Result<Parsed<'a>, Refusal> {
        Ok(Parsed { d, lay: parse(d)? })
    }

    /// The managed blocks of the file.
    pub fn embedded(&self) -> Result<Embedded, Refusal> {
        embedded_of(self.d, &self.lay.head)
    }

    /// Every byte that a rewrite must not change, in order, as pieces of the file: all but the XMP packet and the
    /// Photoshop block (their place does not count), with the size and offset fields of a Multi-Picture index replaced by
    /// zeros (they follow the sizes).
    fn outside(&self) -> Vec<&'a [u8]> {
        const ZERO: &[u8] = &[0u8; 4];
        let d = self.d;
        let (xs, ps) = managed(d, &self.lay.head);
        let mpf = find_mpf(d, &self.lay).ok().flatten();
        let mut cut: Vec<(usize, usize)> = xs.iter().chain(ps.iter()).map(|s| (s.start, s.end)).collect();
        cut.sort_unstable();
        cut.push((d.len(), d.len()));
        let mut spots: Vec<usize> = mpf.iter().flat_map(|m| std::iter::once(m.size_at(0)).chain((1..m.n).map(|i| m.offset_at(i)))).collect();
        spots.sort_unstable();
        let mut out = Vec::new();
        let mut at = 0;
        for (s, e) in cut {
            // the gap [at, s) with the fields of the index inside it zeroed
            let mut from = at;
            for &f in spots.iter().filter(|f| **f >= at && **f + 4 <= s) {
                out.push(&d[from..f]);
                out.push(ZERO);
                from = f + 4;
            }
            out.push(&d[from..s.max(from)]);
            at = e;
        }
        out.retain(|p| !p.is_empty());
        out
    }

    /// SHA-256 of [`Self::outside`].
    pub fn key(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        for p in self.outside() {
            h.update(p);
        }
        h.finalize().into()
    }
}

fn embedded_of(d: &[u8], head: &[Seg]) -> Result<Embedded, Refusal> {
    let (xs, ps) = managed(d, head);
    if xs.len() > 1 {
        return Err(Refusal::SeveralXmp);
    }
    if ps.len() > 1 {
        return Err(Refusal::BadIrb);
    }
    let mut out = Embedded::default();
    if let Some(x) = xs.first() {
        out.xmp = Some(String::from_utf8(x.payload(d)[XMP_ID.len()..].to_vec()).map_err(|_| Refusal::BadXmp)?);
    }
    if let Some(p) = ps.first() {
        for r in irb_parse(&p.payload(d)[PS_ID.len()..])? {
            match r.id {
                IRB_IIM => out.iim = Some(iim_parse(r.data)?),
                IRB_DIGEST if r.data.len() == 16 => out.digest = Some(r.data.try_into().map_err(|_| Refusal::BadIrb)?),
                _ => {}
            }
        }
    }
    Ok(out)
}

/// The managed blocks from the first bytes of a file only (the header up to the first scan holds them): `Ok(None)` when
/// `head` ends before the scan and `complete` is false (read more). Lets the writer see that a file already says
/// everything without reading its image data. The rest of the file is not looked at: never a base for a rewrite.
pub fn read_head(head: &[u8], complete: bool) -> Result<Option<Embedded>, Refusal> {
    match parse_head(head, complete)? {
        Some((segs, _)) => embedded_of(head, &segs).map(Some),
        None => Ok(None),
    }
}

/// The managed blocks of a file.
pub fn read(d: &[u8]) -> Result<Embedded, Refusal> {
    Parsed::new(d)?.embedded()
}

/// SHA-256 over every byte that a rewrite must not change (see [`Parsed::outside`]).
pub fn image_key(d: &[u8]) -> Result<[u8; 32], Refusal> {
    Ok(Parsed::new(d)?.key())
}

/// Are the bytes of the two files outside their managed segments the same? (A comparison of the bytes themselves, no
/// hashing: a memory compare is five times faster than SHA-256.)
fn same_outside(a: &Parsed, b: &Parsed) -> bool {
    let (pa, pb) = (a.outside(), b.outside());
    let (mut i, mut j, mut x, mut y) = (0, 0, 0, 0);
    loop {
        let (ra, rb) = (pa.get(i).map(|p| &p[x..]), pb.get(j).map(|p| &p[y..]));
        match (ra, rb) {
            (None, None) => return true,
            (Some(ra), Some(rb)) => {
                let n = ra.len().min(rb.len());
                if ra[..n] != rb[..n] {
                    return false;
                }
                x += n;
                y += n;
                if x == pa[i].len() {
                    i += 1;
                    x = 0;
                }
                if y == pb[j].len() {
                    j += 1;
                    y = 0;
                }
            }
            _ => return false,
        }
    }
}

// ───────────────────────────────────────────────────────────────────────── rewriting

struct Edit {
    start: usize,
    end: usize,
    bytes: Vec<u8>,
}

fn segment(marker: u8, id: &[u8], payload: &[u8]) -> Result<Vec<u8>, Refusal> {
    let len = 2 + id.len() + payload.len();
    if len > 0xFFFF {
        return Err(Refusal::TooLarge);
    }
    let mut v = vec![0xFF, marker];
    v.extend_from_slice(&(len as u16).to_be_bytes());
    v.extend_from_slice(id);
    v.extend_from_slice(payload);
    Ok(v)
}

/// Does the Multi-Picture index account for everything after the end of the first image? Bytes of no image of the index
/// (other than zero padding) are data of an unknown kind (Besitzerentscheidung E12).
fn mpf_accounts_for_trailer(d: &[u8], lay: &Layout, m: &Mpf) -> bool {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for i in 1..m.n {
        let (Some(off), Some(size)) = (m.u32(d, m.offset_at(i)), m.u32(d, m.size_at(i))) else { return false };
        let Some(start) = m.base.checked_add(off as usize) else { return false };
        ranges.push((start, start.saturating_add(size as usize).min(d.len())));
    }
    ranges.sort_unstable();
    let mut at = lay.primary_end;
    for (s, e) in ranges {
        if s > at && d[at..s.min(d.len())].iter().any(|&b| b != 0) {
            return false;
        }
        at = at.max(e);
    }
    at >= d.len() || d[at..].iter().all(|&b| b == 0)
}

/// Is the data after the end of the image of a kind that is accepted?
fn trailer_ok(d: &[u8], lay: &Layout, mpf: Option<&Mpf>, xmp: Option<&str>) -> bool {
    if lay.primary_end >= d.len() {
        return true;
    }
    (ALLOW_TRAILER_KINDS.contains(&TrailerKind::Mpf) && mpf.is_some_and(|m| mpf_accounts_for_trailer(d, lay, m)))
        || (ALLOW_TRAILER_KINDS.contains(&TrailerKind::GoogleMotionPhoto) && xmp.is_some_and(|x| x.contains("GCamera:MicroVideo") || x.contains("Container:Directory")))
}

/// A content credential (C2PA manifest in a JUMBF box, APP11): its signature covers the bytes of the file.
fn has_content_credential(d: &[u8], lay: &Layout) -> bool {
    lay.head.iter().any(|s| {
        let p = s.payload(d);
        let first = &p[..p.len().min(64)];
        s.marker == 0xEB && (first.starts_with(b"JP") || first.windows(4).any(|w| w == b"jumb" || w == b"c2pa"))
    })
}

/// The file with `xmp` as its XMP packet and `iim` as its IPTC-IIM block (empty: none; a Photoshop block without other
/// resources goes away). Everything else is byte for byte as before, except the size and offset fields of a
/// Multi-Picture index, which follow. `Err`: not touched (see [`Refusal`]). The result is checked before it is returned.
pub fn rewrite(d: &[u8], xmp: &str, iim: &[Dataset]) -> Result<Vec<u8>, Refusal> {
    Parsed::new(d)?.rewrite(xmp, iim)
}

impl Parsed<'_> {
/// [`rewrite`] on a file that has been looked at already.
pub fn rewrite(&self, xmp: &str, iim: &[Dataset]) -> Result<Vec<u8>, Refusal> {
    let (d, lay) = (self.d, &self.lay);
    let (xs, ps) = managed(d, &lay.head);
    if xs.len() > 1 {
        return Err(Refusal::SeveralXmp);
    }
    if ps.len() > 1 {
        return Err(Refusal::BadIrb);
    }
    if xmp.len() > MAX_XMP || !xmp.is_char_boundary(xmp.len()) {
        return Err(Refusal::TooLarge);
    }
    let old_xmp = match xs.first() {
        Some(x) => Some(std::str::from_utf8(&x.payload(d)[XMP_ID.len()..]).map_err(|_| Refusal::BadXmp)?),
        None => None,
    };
    if has_content_credential(d, lay) {
        return Err(Refusal::Signed);
    }
    let mpf = find_mpf(d, lay)?;
    if !trailer_ok(d, lay, mpf.as_ref(), old_xmp) {
        return Err(Refusal::TrailingData);
    }
    // where the new segments go: behind the last JFIF/EXIF segment (never before EXIF)
    let exif_end = lay.head.iter().filter(|s| s.marker == 0xE1 && s.payload(d).starts_with(EXIF_ID)).map(|s| s.end).max();
    let exif_start = lay.head.iter().filter(|s| s.marker == 0xE1 && s.payload(d).starts_with(EXIF_ID)).map(|s| s.start).max();
    if let Some(es) = exif_start {
        if xs.iter().chain(ps.iter()).any(|s| s.start < es) {
            return Err(Refusal::ManagedBeforeExif);
        }
    }
    let insert_at = lay
        .head
        .iter()
        .filter(|s| (s.marker == 0xE0 && s.start == 2) || (s.marker == 0xE1 && s.payload(d).starts_with(EXIF_ID)))
        .map(|s| s.end)
        .max()
        .unwrap_or(2)
        .max(exif_end.unwrap_or(0));
    let mut edits: Vec<Edit> = Vec::new();
    // XMP
    let xmp_seg = segment(0xE1, XMP_ID, xmp.as_bytes())?;
    let xmp_pos = match xs.first() {
        Some(x) => {
            edits.push(Edit { start: x.start, end: x.end, bytes: xmp_seg });
            x.end
        }
        None => {
            edits.push(Edit { start: insert_at, end: insert_at, bytes: xmp_seg });
            insert_at
        }
    };
    // Photoshop resources
    match ps.first() {
        Some(p) => {
            let res = irb_parse(&p.payload(d)[PS_ID.len()..])?;
            let mut out: Vec<u8> = Vec::new();
            let (mut placed_iim, mut placed_digest) = (iim.is_empty(), iim.is_empty());
            let block = iim_encode(iim)?;
            // an IPTC block that stays as it is keeps its digest as it is (present or not): the digest says whether another
            // program changed the block, and that is not changed by us
            let iim_kept = !iim.is_empty() && res.iter().find(|r| r.id == IRB_IIM).is_some_and(|r| iim_parse(r.data).ok().as_deref() == Some(iim));
            if iim_kept {
                (placed_iim, placed_digest) = (true, true);
            }
            for r in &res {
                if r.id > IRB_IIM && !placed_iim {
                    out.extend(irb_make(IRB_IIM, &block));
                    placed_iim = true;
                }
                if r.id > IRB_DIGEST && !placed_digest {
                    out.extend(irb_make(IRB_DIGEST, &iim_digest(&block)));
                    placed_digest = true;
                }
                match r.id {
                    IRB_IIM | IRB_DIGEST if !iim_kept => {}
                    _ => out.extend_from_slice(r.raw),
                }
            }
            if !placed_iim {
                out.extend(irb_make(IRB_IIM, &block));
            }
            if !placed_digest {
                out.extend(irb_make(IRB_DIGEST, &iim_digest(&block)));
            }
            if out.is_empty() {
                edits.push(Edit { start: p.start, end: p.end, bytes: Vec::new() });
            } else {
                edits.push(Edit { start: p.start, end: p.end, bytes: segment(0xED, PS_ID, &out)? });
            }
        }
        None if !iim.is_empty() => {
            let block = iim_encode(iim)?;
            let mut out = irb_make(IRB_IIM, &block);
            out.extend(irb_make(IRB_DIGEST, &iim_digest(&block)));
            edits.push(Edit { start: xmp_pos, end: xmp_pos, bytes: segment(0xED, PS_ID, &out)? });
        }
        None => {}
    }
    edits.sort_by_key(|e| (e.start, e.end));
    // the Multi-Picture index follows the sizes
    if let Some(m) = &mpf {
        let delta = |before: bool| -> i64 { edits.iter().filter(|e| (e.start <= m.seg.start) == before).map(|e| e.bytes.len() as i64 - (e.end - e.start) as i64).sum() };
        let (before, after) = (delta(true), delta(false));
        let mut seg = d[m.seg.start..m.seg.end].to_vec();
        let shift = |v: u32, by: i64| -> Result<u32, Refusal> { u32::try_from(v as i64 + by).map_err(|_| Refusal::MpfOrder) };
        let at = |x: usize| x - m.seg.start;
        let s0 = shift(m.u32(d, m.size_at(0)).ok_or(Refusal::MpfOrder)?, before + after)?;
        m.put(&mut seg, at(m.size_at(0)), s0);
        for i in 1..m.n {
            let o = shift(m.u32(d, m.offset_at(i)).ok_or(Refusal::MpfOrder)?, after)?;
            m.put(&mut seg, at(m.offset_at(i)), o);
        }
        if edits.iter().any(|e| e.start < m.seg.end && e.end > m.seg.start) {
            return Err(Refusal::MpfOrder);
        }
        edits.push(Edit { start: m.seg.start, end: m.seg.end, bytes: seg });
        edits.sort_by_key(|e| (e.start, e.end));
    }
    let mut out = Vec::with_capacity(d.len() + 70_000);
    let mut at = 0;
    for e in &edits {
        if e.start < at {
            return Err(Refusal::Internal);
        }
        out.extend_from_slice(&d[at..e.start]);
        out.extend_from_slice(&e.bytes);
        at = e.end;
    }
    out.extend_from_slice(&d[at..]);
    check(self, &out, xmp, iim)?;
    Ok(out)
}
}

/// The result is what was asked for and everything else is unchanged.
fn check(old: &Parsed, new: &[u8], xmp: &str, iim: &[Dataset]) -> Result<(), Refusal> {
    let n = Parsed::new(new).map_err(|_| Refusal::Internal)?;
    if !same_outside(old, &n) {
        return Err(Refusal::Internal);
    }
    let r = n.embedded().map_err(|_| Refusal::Internal)?;
    let block = iim_encode(iim)?;
    let before = old.embedded().map_err(|_| Refusal::Internal)?;
    let iim_ok = if iim.is_empty() {
        r.iim.is_none() && r.digest.is_none()
    } else if before.iim.as_deref() == Some(iim) {
        r.iim.as_deref() == Some(iim) && r.digest == before.digest
    } else {
        r.iim.as_deref() == Some(iim) && r.digest == Some(iim_digest(&block))
    };
    if r.xmp.as_deref() != Some(xmp) || !iim_ok {
        return Err(Refusal::Internal);
    }
    // the extended packets and the rest of the structure are still there
    let ext = |p: &Parsed| p.lay.head.iter().filter(|s| s.marker == 0xE1 && s.payload(p.d).starts_with(EXT_XMP_ID)).count();
    let others = |p: &Parsed| p.lay.head.iter().filter(|s| !(s.marker == 0xE1 && s.payload(p.d).starts_with(XMP_ID)) && !(s.marker == 0xED && s.payload(p.d).starts_with(PS_ID))).count();
    if ext(old) != ext(&n) || others(old) != others(&n) || old.d.len() - old.lay.primary_end != new.len() - n.lay.primary_end {
        return Err(Refusal::Internal);
    }
    Ok(())
}

#[cfg(test)]
#[path = "jpeg_embed_tests.rs"]
mod tests;
