//! How many photos the pixel scorer computes at once ([`plan`]), and the workers that do it ([`Workers`], used by
//! [`super::pixels::score_files`]).
//!
//! Measured on an M1 Pro (docs/analyse-topiq-tempo-2026-12-11.md): one TOPIQ photo keeps the processor only partly
//! busy – with Accelerate only about 40 % of its time is in matrix products, the rest (attention per window, layer
//! norms, GELU) runs on one thread; the portable products of Windows and Linux scale to about 2 threads and stop
//! there. Several photos side by side use the cores far better. So:
//!
//! - **Background** (the quiet round): one photo at a time on the quiet pool, as before.
//! - **Foreground on the card:** two photos – one is read and prepared while the other computes on the card.
//! - **Foreground on the processor:** several photos at once with a share of the cores each ([`plan_for`]): all
//!   performance cores on a strong computer; half of them in the saving state (battery, Low Power Mode, heat) and on a
//!   weak computer; one photo while memory is short. Each photo in progress holds about 80 MB more; at most 5 % of the
//!   memory goes to photos in progress.
//! - The setting `aestheticParallel` (0 = automatic) fixes the number of photos for the processor.
//!
//! The values do not depend on the plan: every photo is computed by the same function, the matrix products split only
//! rows or columns, never the sums (see the tests).

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::image_vectors::Item;

/// The conditions of the computer the app knows (its performance mode, `app::perf_mode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    /// the weak class ("Sparsam", chosen or measured)
    pub weak: bool,
    /// a saving state: battery, Low Power Mode, heat
    pub saving: bool,
    /// memory was short within the last minute
    pub memory_short: bool,
}

static CONDITIONS: OnceLock<fn() -> Conditions> = OnceLock::new();

/// The app tells where the conditions come from (once at the start; without it: a strong computer on mains).
pub fn set_conditions(f: fn() -> Conditions) {
    let _ = CONDITIONS.set(f);
}

fn conditions() -> Conditions {
    CONDITIONS.get().map(|f| f()).unwrap_or_default()
}

/// Setting: photos at once on the processor (0 or missing: automatic).
pub const SETTING: &str = "aestheticParallel";

/// The number chosen in the settings (`None`: automatic).
pub fn chosen() -> Option<usize> {
    crate::settings::value(SETTING).as_u64().filter(|&n| n > 0).map(|n| n as usize)
}

pub fn set_chosen(n: Option<usize>) {
    crate::settings::set(SETTING, serde_json::json!(n.unwrap_or(0)));
}

/// Choices offered in the settings.
pub const CHOICES: [usize; 4] = [1, 2, 4, 8];

/// Photos in progress at once, and threads of the matrix products per photo (portable backend; Accelerate ignores it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub photos: usize,
    pub threads: usize,
}

/// Memory one photo in progress holds beyond the network (activations of the first stage, preview, input), bytes.
pub const BYTES_PER_PHOTO: u64 = 80 << 20;

/// The plan of a foreground run now (see the module text).
pub fn plan(on_card: bool) -> Plan {
    // the browser build starts no threads of its own
    if cfg!(target_family = "wasm") {
        return Plan { photos: 1, threads: 1 };
    }
    plan_for(on_card, pools::platform::foreground_threads(), pools::physical_memory(), conditions(), chosen(), cfg!(target_os = "macos"))
}

/// Automatic number of photos with Accelerate (macOS): measured on an M1 Pro 1 → 544 ms per photo, 2 → 467, 4 → 399,
/// 8 → 363 (the matrix units are shared by a cluster of cores); beyond 4 the gain is small for twice the memory and heat.
const ACCELERATE_PHOTOS: usize = 4;

/// [`plan`] with everything given (tests): `cores` = physical cores the app computes on, `memory` = physical memory.
/// `accelerate`: the products run on Accelerate (macOS), which shares its matrix units ([`ACCELERATE_PHOTOS`]).
pub fn plan_for(on_card: bool, cores: usize, memory: Option<u64>, c: Conditions, chosen: Option<usize>, accelerate: bool) -> Plan {
    if c.memory_short {
        return Plan { photos: 1, threads: cores.div_ceil(2).max(1) };
    }
    if on_card {
        return Plan { photos: 2, threads: 1 };
    }
    let usable = if c.saving || c.weak { (cores / 2).max(1) } else { cores.max(1) };
    // at most 5 % of the memory for photos in progress (a 16-GB computer: 10, an 8-GB one: 5)
    let by_memory = memory.map_or(4, |m| ((m / 20) / BYTES_PER_PHOTO).max(1) as usize);
    let auto = if accelerate { usable.min(ACCELERATE_PHOTOS) } else { usable };
    let photos = chosen.unwrap_or(auto).min(by_memory).max(1);
    Plan { photos, threads: (usable / photos).max(1) }
}

/// The plan of the quiet background round: one photo, on the calling thread (its quiet pool).
pub const QUIET: Plan = Plan { photos: 1, threads: 0 };

// ───────────────────────────────────────── expected time ("Bewerten" asks first when a run takes long)

/// Setting: time per photo measured in the last foreground runs on this computer, per engine
/// (`{"card": ms, "processor": ms, "processorPhotos": n}`).
const SPEED: &str = "aestheticSpeed";

/// Start values before the first run (ms per photo, network and preview, docs/analyse-topiq-tempo-2026-12-11.md):
/// the card (measured 0.21 s on an M1 Pro; a small discrete card of 2017 has about a third of its compute, plus
/// margin) and one photo on the processor with all threads (Accelerate on macOS 0.54–0.65 s; the portable products
/// 1.1–2 s on the same Mac with 8 threads, slower on older x86, so a cautious value).
const START_CARD_MS: f32 = 600.0;
#[cfg(target_os = "macos")]
const START_ONE_PHOTO_MS: f32 = 650.0;
#[cfg(not(target_os = "macos"))]
const START_ONE_PHOTO_MS: f32 = 3000.0;

/// Will a foreground run compute on the card (without building anything: the switch, the stage, a card that did not
/// fail to open)?
pub fn card_expected() -> bool {
    pools::gpu_allowed() && pools::exec::stage(pools::Stage::Aesthetic) && !pools::gpu_device::failed()
}

/// Expected time per photo of a foreground run now (ms): measured on this computer in an earlier run, else the start
/// values; the processor scaled by how many photos the plan computes at once.
pub fn ms_per_photo() -> f32 {
    let card = card_expected();
    let p = plan(card).photos as f32;
    let v = crate::settings::value(SPEED);
    if card {
        return v["card"].as_f64().map_or(START_CARD_MS, |m| m as f32);
    }
    // several photos at once gain far less than linearly (measured on an M1 Pro: Accelerate 4 photos 1.36 ×, the
    // portable products 8 photos à 1 thread 1.3–1.6 × one photo on all threads): about 12 % per further photo
    let speedup = |n: f32| 1.0 + 0.12 * (n - 1.0);
    match (v["processor"].as_f64(), v["processorPhotos"].as_f64()) {
        (Some(ms), Some(n)) if n > 0.0 => ms as f32 * speedup(n as f32) / speedup(p),
        _ => START_ONE_PHOTO_MS / speedup(p),
    }
}

/// A foreground run of `photos` photos took `elapsed`: remember the time per photo for the next estimate (runs of at
/// least 3 photos; the mean of the old and the new value, so one disturbed run does not swing it).
pub(crate) fn learn_speed(on_card: bool, plan: Plan, photos: usize, elapsed: Duration) {
    if photos < 3 {
        return;
    }
    let ms = elapsed.as_secs_f64() * 1e3 / photos as f64;
    let mut v = crate::settings::value(SPEED);
    if !v.is_object() {
        v = serde_json::json!({});
    }
    let key = if on_card { "card" } else { "processor" };
    let old = v[key].as_f64();
    let same_plan = on_card || v["processorPhotos"].as_u64() == Some(plan.photos as u64);
    v[key] = serde_json::json!(match old {
        Some(o) if same_plan => (o + ms) / 2.0,
        _ => ms,
    });
    if !on_card {
        v["processorPhotos"] = serde_json::json!(plan.photos);
    }
    crate::settings::set(SPEED, v);
}

/// What became of one photo.
pub(crate) struct Done {
    pub file: i64,
    /// the raw value; `None`: the preview could not be read
    pub value: Option<f32>,
    /// time spent on it (the background throttle pauses in proportion)
    pub took: Duration,
}

type Compute<'a> = dyn Fn(&Item) -> Option<f32> + Sync + 'a;

/// The workers of one run: `photos` threads take the photos handed in by [`Workers::put`] (one photo: computed on the
/// calling thread when handed in, exactly as before).
pub(crate) struct Workers<'a> {
    compute: &'a Compute<'a>,
    jobs: Option<SyncSender<(i64, Item)>>,
    results: Option<Receiver<Done>>,
}

impl<'a> Workers<'a> {
    /// Starts the workers of `plan` in `scope`; `compute` reads and scores one photo.
    pub fn start<'scope>(scope: &'scope sysdirs::thread::Scope<'scope, 'a>, plan: Plan, compute: &'a Compute<'a>) -> Workers<'a> {
        if plan.photos <= 1 {
            return Workers { compute, jobs: None, results: None };
        }
        let (jobs, rx) = mpsc::sync_channel::<(i64, Item)>(plan.photos);
        let rx = Arc::new(Mutex::new(rx));
        let (done, results) = mpsc::channel();
        for _ in 0..plan.photos {
            let (rx, done) = (rx.clone(), done.clone());
            scope.spawn(move || {
                // work the user started and waits for: the performance cores, as the thread that started the run
                pools::platform::set_priority(pools::platform::Priority::Utility);
                loop {
                    let job = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok((file, item)) = job else { break };
                    let t = Instant::now();
                    let value = compute(&item);
                    if done.send(Done { file, value, took: t.elapsed() }).is_err() {
                        break;
                    }
                }
            });
        }
        Workers { compute, jobs: Some(jobs), results: Some(results) }
    }

    /// Hands in a photo (waits while every worker is busy and the queue is full); returns the photos finished so far.
    pub fn put(&mut self, file: i64, item: Item) -> Vec<Done> {
        match (&self.jobs, &self.results) {
            (Some(jobs), Some(results)) => {
                let _ = jobs.send((file, item));
                results.try_iter().collect()
            }
            _ => {
                let t = Instant::now();
                let value = (self.compute)(&item);
                vec![Done { file, value, took: t.elapsed() }]
            }
        }
    }

    /// The photos finished so far (never waits).
    pub fn ready(&self) -> Vec<Done> {
        self.results.as_ref().map(|r| r.try_iter().collect()).unwrap_or_default()
    }

    /// No more photos: waits for the ones in progress and returns them.
    pub fn finish(mut self) -> Vec<Done> {
        drop(self.jobs.take());
        self.results.take().map(|r| r.iter().collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn plans() {
        let strong = Conditions::default();
        // processor, strong, 8 cores, 16 GB: one photo per core
        assert_eq!(plan_for(false, 8, Some(16 * GB), strong, None, false), Plan { photos: 8, threads: 1 });
        // saving state or weak: half of the cores
        assert_eq!(plan_for(false, 8, Some(16 * GB), Conditions { saving: true, ..strong }, None, false), Plan { photos: 4, threads: 1 });
        assert_eq!(plan_for(false, 8, Some(16 * GB), Conditions { weak: true, ..strong }, None, false), Plan { photos: 4, threads: 1 });
        // memory short: one photo
        assert_eq!(plan_for(false, 8, Some(16 * GB), Conditions { memory_short: true, ..strong }, None, false).photos, 1);
        // little memory: at most 5 % for photos in progress (4 GB → 2 photos)
        assert_eq!(plan_for(false, 8, Some(4 * GB), strong, None, false).photos, 2);
        // on the card: two photos, one thread each
        assert_eq!(plan_for(true, 8, Some(16 * GB), strong, None, false), Plan { photos: 2, threads: 1 });
        // chosen in the settings: that many photos, the cores shared among them
        assert_eq!(plan_for(false, 8, Some(16 * GB), strong, Some(2), false), Plan { photos: 2, threads: 4 });
        assert_eq!(plan_for(false, 4, Some(16 * GB), strong, Some(8), false), Plan { photos: 8, threads: 1 });
        // Accelerate: at most 4 photos automatically, more when chosen
        assert_eq!(plan_for(false, 10, Some(16 * GB), strong, None, true), Plan { photos: 4, threads: 2 });
        assert_eq!(plan_for(false, 10, Some(16 * GB), strong, Some(8), true).photos, 8);
        // a computer with two cores
        assert_eq!(plan_for(false, 2, Some(8 * GB), strong, None, false), Plan { photos: 2, threads: 1 });
    }

    #[test]
    fn workers_return_every_photo_once() {
        let compute = |it: &Item| Some(it.0 as f32 * 2.0);
        for photos in [1, 3] {
            let got = sysdirs::thread::scope(|sc| {
                let mut w = Workers::start(sc, Plan { photos, threads: 1 }, &compute);
                let mut got = Vec::new();
                for f in 0..20i64 {
                    got.extend(w.put(f, (f, std::path::PathBuf::new(), String::new(), 0, 0, None)));
                }
                got.extend(w.finish());
                got
            });
            let mut v: Vec<(i64, f32)> = got.iter().map(|d| (d.file, d.value.unwrap())).collect();
            v.sort_by_key(|x| x.0);
            assert_eq!(v, (0..20).map(|f| (f, f as f32 * 2.0)).collect::<Vec<_>>(), "{photos} photos");
        }
    }
}
