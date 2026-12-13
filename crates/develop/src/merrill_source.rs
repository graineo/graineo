//! Merrill: the decoded and preprocessed sensor image of a photo, kept between computations of Sigma's base.
//!
//! Sigma's base (preparation, noise reduction, colour matrix, ColorDQ) is computed again for every change of the
//! noise sliders, the Foveon detail, the colour mode, the CA correction and the black-and-white mix. None of them
//! changes the preparation (black level, gains, defects, highlights, despeckle, row offsets): it depends only on the
//! file, on the way of computing ([`crate::spp::SppEngine`]: where the row offset fits run, see `x3f_core::SppSource`)
//! and on the switch of the own highlight rebuild. So it is computed once per photo and kept here; every base starts from a copy of it.
//!
//! - **One decoder per photo:** [`crate::Session`] decodes the RAW planes anyway (own reader). It hands them over
//!   ([`offer_raw`], with the original values of the few pixels its defect repair changed), and the preparation takes
//!   them instead of decoding the file a second time through x3fuse-core. Without an offer (graineo-dev, an export
//!   without a session) x3fuse-core decodes as before. Both decoders give the same planes (test
//!   `offered_planes_match_the_decoder`).
//! - **Tile stand of the processor path:** the noise reduction keeps its smoothed tiles (`x3f_core::SppTileCache`), so
//!   the luminance slider, the Foveon detail, the colour mode and the CA correction compute only the stages after the
//!   smoothing. Only for the photo used last.
//! - **Budget:** at most [`MAX_PHOTOS`] photos (on screen, preloaded, previous) and [`budget`] bytes together; the
//!   least recently used go first, the photo used last always stays.
//! - **On the card:** the noise reduction keeps a copy of a preparation on the graphics card (uploaded by its first
//!   noise reduction there, `x3f_core::SppSource`), so a later slider move starts there without an upload. These
//!   copies are one owner in the device's memory book ([`CardOwner`]): given back after a while unused, under memory
//!   pressure (those of photos computed ahead first) and when room is needed; the next noise reduction of the photo
//!   uploads it again (bit-identical).
//!
//! Results are bit-identical to computing everything anew (`scripts/check.sh`, tests in `tests/merrill_kept.rs`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Most photos kept at the same time (the one on screen, the preloaded next one, the previous one).
pub const MAX_PHOTOS: usize = 3;

/// Memory for kept preparations and tile stands together: a twentieth of the machine's memory, at least one Merrill
/// preparation (≈ 0.2 GB), at most 1 GB. 16 GB: 0.8 GB = three preparations and one tile stand.
pub fn budget() -> usize {
    let total = pools::physical_memory().unwrap_or(8 << 30) as usize;
    (total / 20).clamp(200 << 20, 1 << 30)
}

/// The kept preparation of one photo.
pub struct Prepared {
    /// with the weight of the own highlight rebuild ([`x3f_core::SppSource::highlight`], see
    /// [`crate::merrill_highlights`])
    pub source: x3f_core::SppSource,
}

type Done = Result<Arc<Prepared>, String>;

/// One photo for one way of computing: its preparation (computed once, shared) and its tile stand.
struct Entry {
    file: PathBuf,
    /// way of computing, own highlight rebuild on
    key: (crate::spp::SppEngine, bool),
    slot: pools::Shared<Done>,
    /// bytes of the finished preparation (0 while it is computed)
    prepared_bytes: AtomicUsize,
    tiles: Mutex<Option<x3f_core::SppTileCache>>,
    /// the finished preparation (for its copy on the card), when it was used last and whether by work ahead
    used: Mutex<Option<(std::sync::Weak<Prepared>, sysdirs::clock::Instant, bool)>>,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.prepared_bytes.load(Ordering::Relaxed) + self.tiles.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |t| t.bytes())
    }
}

fn cache() -> &'static Mutex<Vec<Arc<Entry>>> {
    static CACHE: Mutex<Vec<Arc<Entry>>> = Mutex::new(Vec::new());
    &CACHE
}

fn canonical(path: &Path) -> PathBuf {
    sysdirs::vfs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The cache entry of a photo for this way of computing (created if missing), now the most recently used.
fn entry(file: &Path, engine: crate::spp::SppEngine) -> Arc<Entry> {
    let key = (engine, crate::highlight_rebuild::enabled_merrill());
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    let e = match c.iter().position(|e| e.file == file && e.key == key) {
        Some(i) => c.remove(i),
        None => Arc::new(Entry { file: file.to_path_buf(), key, slot: pools::Shared::new(), prepared_bytes: AtomicUsize::new(0), tiles: Mutex::new(None), used: Mutex::new(None) }),
    };
    c.push(e.clone());
    trim(&mut c);
    e
}

/// Drops the least recently used entries beyond [`MAX_PHOTOS`] or the [`budget`]; the newest stays.
fn trim(c: &mut Vec<Arc<Entry>>) {
    while c.len() > MAX_PHOTOS {
        c.remove(0);
    }
    let budget = budget();
    while c.len() > 1 && c.iter().map(|e| e.bytes()).sum::<usize>() > budget {
        c.remove(0);
    }
}

/// Decoded RAW planes of a photo handed over by its session, with the original values of the pixels its defect repair
/// changed (index, value per plane; written back in reverse order).
struct Offer {
    file: PathBuf,
    raw: std::sync::Weak<x3f::RawImage>,
    restore: Arc<Vec<(usize, [u16; 3])>>,
}

fn offers() -> &'static Mutex<Vec<Offer>> {
    static OFFERS: Mutex<Vec<Offer>> = Mutex::new(Vec::new());
    &OFFERS
}

/// A session hands over its decoded planes for the preparation of the photo (see the module comment). Only a weak
/// reference is kept: the planes stay the session's (no copy, no memory beyond its life); a newer offer of the same
/// photo replaces the older.
pub fn offer_raw(path: &Path, raw: &Arc<x3f::RawImage>, restore: Vec<(usize, [u16; 3])>) {
    let file = canonical(path);
    let mut o = offers().lock().unwrap_or_else(|e| e.into_inner());
    o.retain(|x| x.file != file && x.raw.strong_count() > 0);
    o.push(Offer { file, raw: Arc::downgrade(raw), restore: Arc::new(restore) });
}

/// The offered planes of a photo, if any.
fn offered(file: &Path) -> Option<(Arc<x3f::RawImage>, Arc<Vec<(usize, [u16; 3])>>)> {
    let o = offers().lock().unwrap_or_else(|e| e.into_inner());
    o.iter().find(|x| x.file == file).and_then(|x| Some((x.raw.upgrade()?, x.restore.clone())))
}

/// Drops the kept preparation and tile stand of a photo (measurements: time the preparation again). A session's offer
/// stays (it belongs to the session).
pub fn forget(path: &Path) {
    let file = canonical(path);
    cache().lock().unwrap_or_else(|e| e.into_inner()).retain(|e| e.file != file);
}

/// Drops every kept preparation and tile stand (the highlight rebuild was switched).
pub fn forget_all() {
    cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The copies of the kept preparations on the graphics card as one owner in the device's memory book (id = the cache
/// entry's address). Never waits for a lock a job holds.
struct CardOwner;

impl CardOwner {
    /// Registers the owner with the shared device's book once it is open.
    fn register() {
        static OWNER: std::sync::OnceLock<Arc<dyn pools::gpu_ledger::Evict>> = std::sync::OnceLock::new();
        if OWNER.get().is_some() {
            return;
        }
        let Some(dev) = pools::gpu_device::opened() else { return };
        OWNER.get_or_init(|| {
            let o: Arc<dyn pools::gpu_ledger::Evict> = Arc::new(CardOwner);
            dev.ledger.register("Merrill preparations on the card", &o);
            o
        });
    }

    fn entries() -> Vec<Arc<Entry>> {
        cache().try_lock().map(|c| c.clone()).unwrap_or_default()
    }
}

impl pools::gpu_ledger::Evict for CardOwner {
    fn resting(&self) -> Vec<pools::gpu_ledger::Resting> {
        Self::entries()
            .iter()
            .filter_map(|e| {
                let used = e.used.try_lock().ok()?;
                let (prepared, at, ahead) = used.as_ref()?;
                let bytes = prepared.upgrade()?.source.card_bytes()?;
                (bytes > 0).then(|| pools::gpu_ledger::Resting { id: Arc::as_ptr(e) as u64, used: *at, ahead: *ahead, bytes: bytes as u64, costly: false })
            })
            .collect()
    }

    fn evict(&self, id: u64) -> u64 {
        let Some(e) = Self::entries().into_iter().find(|e| Arc::as_ptr(e) as u64 == id) else { return 0 };
        let prepared = e.used.try_lock().ok().and_then(|u| u.as_ref().and_then(|(p, _, _)| p.upgrade()));
        prepared.map_or(0, |p| p.source.release_card() as u64)
    }
}

/// The session that offered `raw` is closed: the copy of its photo's preparation on the card goes (never waits for a
/// job using it; the memory book takes it later then). No file system access (runs where a session is dropped).
pub fn release_card_of(raw: &Arc<x3f::RawImage>) {
    let file = {
        let o = offers().lock().unwrap_or_else(|e| e.into_inner());
        let Some(f) = o.iter().find(|x| std::ptr::eq(x.raw.as_ptr(), Arc::as_ptr(raw))).map(|x| x.file.clone()) else { return };
        f
    };
    for e in CardOwner::entries().iter().filter(|e| e.file == file) {
        if let Some(p) = e.used.try_lock().ok().and_then(|u| u.as_ref().and_then(|(p, _, _)| p.upgrade())) {
            p.source.release_card();
        }
    }
}

/// Bytes kept right now (preparations and tile stands), for measurements.
pub fn kept_bytes() -> usize {
    cache().lock().unwrap_or_else(|e| e.into_inner()).iter().map(|e| e.bytes()).sum()
}

/// Loads the RAW planes into `reader`: the session's offered ones (`true`), otherwise decoded by x3fuse-core.
fn load_raw(reader: &mut x3f_core::Reader, file: &Path) -> Result<bool, String> {
    if let Some((raw, restore)) = offered(file) {
        let filled = reader
            .load_raw_with(|data, columns, rows, stride| {
                if columns != raw.columns || rows != raw.rows || stride < columns * 3 || data.len() < rows * stride {
                    return false;
                }
                use rayon::prelude::*;
                data.par_chunks_mut(stride).take(rows).enumerate().for_each(|(y, row)| {
                    let at = y * columns;
                    for (x, p) in row[..columns * 3].chunks_exact_mut(3).enumerate() {
                        p[0] = raw.planes[0][at + x];
                        p[1] = raw.planes[1][at + x];
                        p[2] = raw.planes[2][at + x];
                    }
                });
                for &(i, v) in restore.iter().rev() {
                    let (y, x) = (i / columns, i % columns);
                    data[y * stride + 3 * x..y * stride + 3 * x + 3].copy_from_slice(&v);
                }
                true
            })
            .map_err(|e| e.to_string())?;
        if filled {
            return Ok(true);
        }
    }
    reader.load_raw().map_err(|e| e.to_string())?;
    Ok(false)
}

/// The kept preparation of a photo (see [`prepared`]) and its place for the tile stand.
pub struct Kept {
    pub prepared: Arc<Prepared>,
    /// Computed by this call (not taken from the cache or from another caller's computation)
    pub computed: bool,
    entry: Arc<Entry>,
}

impl Kept {
    /// The tile stand of the photo (empty when there is none yet); hand it back with [`Self::keep_tiles`].
    pub fn take_tiles(&self) -> x3f_core::SppTileCache {
        self.entry.tiles.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default()
    }

    /// Keeps the tile stand for this photo; the tile stands of all other photos are dropped (one at a time).
    pub fn keep_tiles(&self, tiles: x3f_core::SppTileCache) {
        let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
        for e in c.iter().filter(|e| !Arc::ptr_eq(e, &self.entry)) {
            *e.tiles.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        // still in the cache (not dropped meanwhile): keep it, newest place
        if let Some(i) = c.iter().position(|e| Arc::ptr_eq(e, &self.entry)) {
            *self.entry.tiles.lock().unwrap_or_else(|e| e.into_inner()) = Some(tiles);
            let e = c.remove(i);
            c.push(e);
            trim(&mut c);
        }
    }
}

/// The kept preparation of the photo for the way of computing `engine`, computed when missing – with `reader`, whose RAW section is loaded for it. A
/// cancelled or failed preparation is not kept; when another caller's computation was cancelled, this one computes
/// for itself.
pub fn prepared(path: &Path, reader: &mut x3f_core::Reader, engine: crate::spp::SppEngine, cancel: &AtomicBool) -> Result<Kept, String> {
    let file = canonical(path);
    for _ in 0..2 {
        let e = entry(&file, engine);
        let mut ran = false;
        let r = e.slot.get_or_compute(|| {
            ran = true;
            let t = sysdirs::clock::Instant::now();
            let from_session = load_raw(reader, &file)?;
            let t_raw = t.elapsed();
            let source = reader.spp_source(engine, Some(crate::merrill_highlights::hook), cancel).map_err(|err| err.to_string())?;
            if std::env::var_os("X3F_SPP_TIMING").is_some() {
                let raw = if from_session { "planes of the session" } else { "decoded" };
                eprintln!("SPP preparation kept for this photo: RAW {t_raw:.0?} ({raw}), total {:.0?}", t.elapsed());
            }
            e.prepared_bytes.store(source.bytes(), Ordering::Relaxed);
            Ok(Arc::new(Prepared { source }))
        });
        match r {
            Ok(prepared) => {
                *e.used.lock().unwrap_or_else(|e| e.into_inner()) = Some((Arc::downgrade(&prepared), sysdirs::clock::Instant::now(), pools::card::ahead()));
                CardOwner::register();
                trim(&mut cache().lock().unwrap_or_else(|e| e.into_inner()));
                return Ok(Kept { prepared, computed: ran, entry: e });
            }
            Err(err) => {
                cache().lock().unwrap_or_else(|e| e.into_inner()).retain(|x| !Arc::ptr_eq(x, &e));
                if ran || cancel.load(Ordering::SeqCst) {
                    return Err(err);
                }
            }
        }
    }
    Err("Merrill preparation failed".into())
}

#[cfg(test)]
mod tests {
    //! Run only when `GRAINEO_TEST_MERRILL_FILE` names a Merrill X3F (otherwise skipped).
    use super::*;

    fn file() -> Option<PathBuf> {
        let f = std::env::var_os("GRAINEO_TEST_MERRILL_FILE").map(PathBuf::from);
        if f.is_none() {
            eprintln!("GRAINEO_TEST_MERRILL_FILE not set, skipped");
        }
        f
    }

    fn hash(lin: &crate::Linear) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut eat = |b: &[u8]| {
            for &b in b {
                h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        for v in &lin.data {
            eat(&v.to_bits().to_le_bytes());
        }
        if let Some(d) = &lin.detail {
            for v in &d.l {
                eat(&v.to_le_bytes());
            }
        }
        h
    }

    /// The planes a session offers (own reader, defect repair undone) are exactly x3fuse-core's decode.
    #[test]
    fn offered_planes_match_the_decoder() {
        let Some(path) = file() else { return };
        let session = crate::Session::open(&path).unwrap();
        let open = || {
            let mut r = x3f_core::Reader::open(&path).unwrap();
            r.load_camf().unwrap();
            r
        };
        let mut decoded = open();
        decoded.load_raw().unwrap();
        let mut offered = open();
        let canon = canonical(&path);
        assert!(super::offered(&canon).is_some(), "no offer from the session");
        assert!(load_raw(&mut offered, &canon).unwrap(), "the offered planes were not taken");
        let (a, b) = (decoded.decoded_fingerprint().0, offered.decoded_fingerprint().0);
        assert!(a.is_some());
        assert_eq!(a, b);
        drop(session);
        // the session is gone: nothing offered any more
        assert!(super::offered(&canon).is_none());
    }

    /// Every base from the kept preparation and tile stand equals the base computed from nothing, in any order.
    #[test]
    fn kept_preparation_is_bit_identical() {
        let Some(path) = file() else { return };
        let cancel = AtomicBool::new(false);
        let k0 = crate::Settings::default().spp_key(&path);
        let manual = crate::lens::CaKey { mode: crate::lens::CaMode::Manual, profile: 10, red: 5, blue: -3 };
        let keys = [
            k0.clone(),
            crate::SppKey { nr: (k0.nr.0 + 1, k0.nr.1), ..k0.clone() },
            crate::SppKey { nr: (-1, k0.nr.1), ..k0.clone() },
            crate::SppKey { nr: (k0.nr.0, k0.nr.1 + 1), ..k0.clone() },
            crate::SppKey { nr: (k0.nr.0, -1), ..k0.clone() },
            crate::SppKey { texture: [130, 80], ..k0.clone() },
            crate::SppKey { mode: Some("Vivid".into()), ..k0.clone() },
            crate::SppKey { ca: manual, ..k0.clone() },
            crate::SppKey { mono: true, ..k0.clone() },
            k0.clone(),
        ];
        for engine in [crate::spp::SppEngine::Reference, crate::spp::SppEngine::Fast] {
            let keys: Vec<crate::SppKey> = keys.iter().map(|k| k.with_engine(engine)).collect();
            let fresh: Vec<u64> = keys
                .iter()
                .map(|k| {
                    forget(&path);
                    hash(&crate::spp::working_key(&path, k, &cancel).unwrap())
                })
                .collect();
            forget(&path);
            for (i, k) in keys.iter().enumerate() {
                let kept = hash(&crate::spp::working_key(&path, k, &cancel).unwrap());
                assert_eq!(kept, fresh[i], "key {k:?}");
            }
            assert!(kept_bytes() > 0);
        }
    }
}
