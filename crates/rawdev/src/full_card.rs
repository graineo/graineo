//! The detail stage at full resolution kept on the graphics card for one photo, with one clearing owner.
//!
//! The output kernels of later renderings of the same detail state (only output sliders moved, zoomed crops) run on
//! this stage instead of computing it again ([`crate::doc::RawDoc::full_developed`], `region_developed`). Two ways
//! leave it there:
//! - **with a copy on the processor:** the detail stage was computed on the card and read back
//!   (`gpu::detail_resident`), so the same values exist twice – ≈ 600 MB each for a 50-MP photo;
//! - **without:** the fused rendering from the mosaic (`gpu::full_mosaic`) has no processor copy.
//!
//! All kept stages are one owner in the device's memory book (`pools::gpu_ledger`). A stage with a processor copy is
//! given back after a while unused like any resting buffer and comes back by an upload of that copy
//! ([`FullCard::get_or_restore`]; the same floats, so the output is bit-identical). A stage without one would have
//! to be computed again: it stays while unused and goes only under memory pressure "critical", as work ahead under
//! "warn", or when another owner needs the room – the next rendering then computes it again.
//!
//! Only kept where the output runs on the card at all: a finished image (JPEG, HEIC …), an output on the processor or
//! no card keep nothing ([`crate::doc::RawDoc`] decides before calling [`FullCard::keep`]).

use std::sync::{Arc, Mutex, Weak};
use sysdirs::clock::Instant;

use crate::doc::DetailKey;
use crate::gpu::Resident;

struct Kept {
    key: DetailKey,
    stage: Arc<Resident>,
    used: Instant,
    /// kept by work ahead (full resolution prepared before the user zooms, a neighbour photo)
    ahead: bool,
    /// the same values are on the processor as well (an upload restores them)
    copy_on_processor: bool,
}

#[derive(Default)]
struct Slot {
    kept: Option<Kept>,
    /// the detail state last computed on the card and read back: a stage given back is restored only for it (an
    /// upload of a stage the processor computed would switch the output's way)
    computed_on_card: Option<DetailKey>,
}

/// The detail stage on the card of one photo.
#[derive(Default)]
pub(crate) struct FullCard {
    slot: Arc<Mutex<Slot>>,
}

fn lock(s: &Mutex<Slot>) -> std::sync::MutexGuard<'_, Slot> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

impl FullCard {
    /// Keeps `stage` (the detail state `key`, just computed on the card); `copy_on_processor`: its values were read
    /// back as well.
    pub(crate) fn keep(&self, key: DetailKey, stage: Resident, copy_on_processor: bool) {
        register(&self.slot);
        let mut s = lock(&self.slot);
        s.computed_on_card = copy_on_processor.then_some(key);
        s.kept = Some(Kept { key, stage: Arc::new(stage), used: Instant::now(), ahead: pools::card::ahead(), copy_on_processor });
    }

    /// The stage of `key` on the card, if it is there.
    pub(crate) fn get(&self, key: DetailKey) -> Option<Arc<Resident>> {
        let mut s = lock(&self.slot);
        let k = s.kept.as_mut().filter(|k| k.key == key)?;
        k.used = Instant::now();
        k.ahead &= pools::card::ahead();
        Some(k.stage.clone())
    }

    /// [`Self::get`], or – when the stage of `key` was computed on the card and given back since – uploaded again from
    /// its processor copy `px` (`w` × `h`), the same values.
    pub(crate) fn get_or_restore(&self, key: DetailKey, processor: Option<(&[[f32; 3]], usize, usize)>) -> Option<Arc<Resident>> {
        if let Some(r) = self.get(key) {
            return Some(r);
        }
        let (px, w, h) = processor?;
        if lock(&self.slot).computed_on_card != Some(key) {
            return None;
        }
        let t = Instant::now();
        let stage = crate::gpu::upload(px, w, h)?;
        if std::env::var_os("GRAINEO_LOG").is_some() {
            eprintln!("rawdev: full-resolution detail stage uploaded again to the card ({} MB) in {:.0?}", stage.bytes() >> 20, t.elapsed());
        }
        self.keep(key, stage, true);
        self.get(key)
    }

    /// Drops the stage (photo released).
    pub(crate) fn clear(&self) {
        lock(&self.slot).kept = None;
    }
}

/// All slots, for the owner.
fn slots() -> &'static Mutex<Vec<Weak<Mutex<Slot>>>> {
    static S: Mutex<Vec<Weak<Mutex<Slot>>>> = Mutex::new(Vec::new());
    &S
}

/// Lists the slot once and registers the owner with the shared device's book (when it is open).
fn register(slot: &Arc<Mutex<Slot>>) {
    {
        let mut all = slots().lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|w| w.strong_count() > 0);
        if !all.iter().any(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(slot))) {
            all.push(Arc::downgrade(slot));
        }
    }
    static OWNER: std::sync::OnceLock<Arc<dyn pools::gpu_ledger::Evict>> = std::sync::OnceLock::new();
    if OWNER.get().is_none() {
        if let Some(dev) = pools::gpu_device::opened() {
            OWNER.get_or_init(|| {
                let o: Arc<dyn pools::gpu_ledger::Evict> = Arc::new(Owner);
                dev.ledger.register("full-resolution detail stages (raw)", &o);
                o
            });
        }
    }
}

/// The kept stages of all photos as one owner in the memory book (id = the slot's address). Never waits for a lock.
struct Owner;

impl pools::gpu_ledger::Evict for Owner {
    fn resting(&self) -> Vec<pools::gpu_ledger::Resting> {
        let Ok(all) = slots().try_lock() else { return Vec::new() };
        all.iter()
            .filter_map(Weak::upgrade)
            .filter_map(|s| {
                let g = s.try_lock().ok()?;
                let k = g.kept.as_ref()?;
                Some(pools::gpu_ledger::Resting { id: Arc::as_ptr(&s) as u64, used: k.used, ahead: k.ahead, bytes: k.stage.bytes(), costly: !k.copy_on_processor })
            })
            .collect()
    }

    fn evict(&self, id: u64) -> u64 {
        let Ok(all) = slots().try_lock() else { return 0 };
        let Some(s) = all.iter().filter_map(Weak::upgrade).find(|s| Arc::as_ptr(s) as u64 == id) else { return 0 };
        let Ok(mut g) = s.try_lock() else { return 0 };
        g.kept.take().map_or(0, |k| k.stage.bytes())
    }
}
