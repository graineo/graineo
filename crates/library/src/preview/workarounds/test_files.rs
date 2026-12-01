//! Small synthetic RAW containers for the expiry tests of the preview workarounds: just enough TIFF structure for
//! rawler and for our own readers, with a baseline JPEG as the embedded preview. Little endian throughout.

/// TIFF field types used here.
pub const SHORT: u16 = 3;
pub const LONG: u16 = 4;
pub const ASCII: u16 = 2;
pub const UNDEFINED: u16 = 7;

/// One IFD entry: tag, type and the raw value bytes (inline when 4 bytes or fewer, otherwise stored elsewhere).
pub struct Entry {
    pub tag: u16,
    pub kind: u16,
    pub count: u32,
    pub data: Vec<u8>,
}

pub fn short(tag: u16, v: u16) -> Entry {
    Entry { tag, kind: SHORT, count: 1, data: v.to_le_bytes().to_vec() }
}

pub fn shorts(tag: u16, v: &[u16]) -> Entry {
    Entry { tag, kind: SHORT, count: v.len() as u32, data: v.iter().flat_map(|x| x.to_le_bytes()).collect() }
}

pub fn long(tag: u16, v: u32) -> Entry {
    Entry { tag, kind: LONG, count: 1, data: v.to_le_bytes().to_vec() }
}

pub fn ascii(tag: u16, s: &str) -> Entry {
    let mut data = s.as_bytes().to_vec();
    data.push(0);
    Entry { tag, kind: ASCII, count: data.len() as u32, data }
}

pub fn bytes(tag: u16, data: &[u8]) -> Entry {
    Entry { tag, kind: UNDEFINED, count: data.len() as u32, data: data.to_vec() }
}

/// Growing file image: everything is appended, offsets are absolute file offsets.
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    /// Starts a file with the given 4-byte magic ("II*\0", "IIRO" …) and a placeholder for the IFD0 offset.
    pub fn new(magic: &[u8; 4]) -> Self {
        let mut buf = magic.to_vec();
        buf.extend_from_slice(&[0; 4]);
        Writer { buf }
    }

    fn align(&mut self) {
        if self.buf.len() % 2 == 1 {
            self.buf.push(0);
        }
    }

    /// Appends a blob and returns its offset.
    pub fn blob(&mut self, data: &[u8]) -> u32 {
        self.align();
        let at = self.buf.len() as u32;
        self.buf.extend_from_slice(data);
        at
    }

    /// Appends an IFD (entries sorted by tag, values that do not fit inline right after it); offsets inside values are
    /// relative to `base` (0 for plain TIFF, the maker note start for some maker notes). Returns the IFD offset.
    pub fn ifd(&mut self, mut entries: Vec<Entry>, base: u32) -> u32 {
        entries.sort_by_key(|e| e.tag);
        self.align();
        let at = self.buf.len();
        let n = entries.len();
        let mut extra = at + 2 + n * 12 + 4;
        let mut table = Vec::with_capacity(2 + n * 12 + 4);
        let mut tail = Vec::new();
        table.extend_from_slice(&(n as u16).to_le_bytes());
        for e in &entries {
            table.extend_from_slice(&e.tag.to_le_bytes());
            table.extend_from_slice(&e.kind.to_le_bytes());
            table.extend_from_slice(&e.count.to_le_bytes());
            if e.data.len() <= 4 {
                let mut v = e.data.clone();
                v.resize(4, 0);
                table.extend_from_slice(&v);
            } else {
                table.extend_from_slice(&((extra as u32) - base).to_le_bytes());
                tail.extend_from_slice(&e.data);
                if tail.len() % 2 == 1 {
                    tail.push(0);
                }
                extra = at + 2 + n * 12 + 4 + tail.len();
            }
        }
        table.extend_from_slice(&[0; 4]);
        self.buf.extend_from_slice(&table);
        self.buf.extend_from_slice(&tail);
        at as u32
    }

    /// Sets the IFD0 offset in the header.
    pub fn set_ifd0(&mut self, at: u32) {
        self.buf[4..8].copy_from_slice(&at.to_le_bytes());
    }
}

/// Test picture: color patches and a gradient, 8-bit RGB.
pub fn picture(w: u32, h: u32) -> image::RgbImage {
    image::RgbImage::from_fn(w, h, |x, y| match (x * 4 / w + 4 * (y * 3 / h)) % 5 {
        0 => image::Rgb([200, 40, 40]),
        1 => image::Rgb([40, 180, 60]),
        2 => image::Rgb([50, 70, 200]),
        3 => image::Rgb([128, 128, 128]),
        _ => image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 90]),
    })
}

/// Baseline JPEG of `img` (quality 92).
pub fn jpeg(img: &image::RgbImage) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92).encode_image(img).expect("JPEG encode");
    out
}

/// Mean absolute difference in 8-bit codes between two images of the same size; `None` when the sizes differ.
pub fn mean_difference(a: &image::RgbImage, b: &image::RgbImage) -> Option<f64> {
    if a.dimensions() != b.dimensions() {
        return None;
    }
    let sum: u64 = a.as_raw().iter().zip(b.as_raw()).map(|(&x, &y)| (x as i32 - y as i32).unsigned_abs() as u64).sum();
    Some(sum as f64 / a.as_raw().len().max(1) as f64)
}

/// Scratch folder of one test (removed by the caller).
pub fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("graineo-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch folder");
    dir
}

/// Preview through rawler alone (preview, full and thumbnail image as the library's fallback asks for them), from
/// the whole file: what [`super::super::raw_preview`] would show without the workaround.
pub fn rawler_preview(path: &std::path::Path, min: u32) -> Result<image::RgbImage, String> {
    let src = rawler::rawsource::RawSource::new(path).map_err(|e| e.to_string())?;
    super::super::from_source(&src, min).map(|(img, _)| img)
}

/// Preview through rawler from a source holding only the first `limit` bytes of the file (with the path attached),
/// as the library's fallback tries it before reading the whole file.
pub fn rawler_preview_from_start(path: &std::path::Path, limit: usize, min: u32) -> Result<image::RgbImage, String> {
    let (head, _) = super::super::read_header(path, limit).ok_or("unreadable")?;
    let src = rawler::rawsource::RawSource::new_from_shared_vec(std::sync::Arc::new(head)).with_path(path);
    super::super::from_source(&src, min).map(|(img, _)| img)
}

/// Fails with the removal note when rawler delivers the same preview as the workaround, otherwise reports the open gap.
pub fn expect_gap(workaround: &str, ours: &image::RgbImage, rawler: Result<image::RgbImage, String>) {
    match rawler {
        Ok(img) => match mean_difference(ours, &img) {
            Some(d) if d <= 1.0 => panic!(
                "workaround obsolete: remove {workaround} (rawler {} delivers the same preview, mean difference {d:.2} codes); update crates/raw/UPSTREAM-GAPS.md",
                RAWLER_VERSION
            ),
            d => eprintln!("upstream gap still open ({workaround}): rawler preview {}×{} differs ({d:?})", img.width(), img.height()),
        },
        Err(e) => eprintln!("upstream gap still open ({workaround}): rawler: {e}"),
    }
}

/// rawler version the workarounds were last checked against (Cargo.toml pins it exactly).
pub const RAWLER_VERSION: &str = "0.8.0";
