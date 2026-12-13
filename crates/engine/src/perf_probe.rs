//! Measuring the heavy jobs of the engine for the operating mode: a [`Probe`] around the work, the result as a
//! [`Measured`] sample the interface records (`perf_mode` of the app keeps the profile and chooses the tier).

use serde::{Deserialize, Serialize};

/// Measured kinds of work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Work {
    /// Sigma's exact base (`quattro`: the preprocessed chain of Quattro and Classic, otherwise Merrill), by the class of
    /// the file
    SigmaBase { quattro: bool },
    /// full resolution of another RAW
    RawFull { xtrans: bool },
}

/// One measured job: `seconds` of computing (without waiting at a gate); `skip` names why it is not comparable (cache
/// hit, part of the work done before); `foreign_load`: share of the processor other programs kept busy meanwhile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    pub work: Work,
    pub megapixels: f64,
    pub seconds: f64,
    pub gpu: bool,
    pub skip: Option<String>,
    pub foreign_load: Option<f64>,
}

/// Load of the computer while a job ran: processor ticks of the whole system and of the own process at the start.
pub struct Probe {
    start: sysdirs::clock::Instant,
    ticks: Option<(u64, u64)>,
    own: Option<f64>,
}

impl Probe {
    pub fn start() -> Probe {
        Probe { start: sysdirs::clock::Instant::now(), ticks: pools::platform::system_cpu_ticks(), own: pools::platform::cpu_seconds() }
    }

    /// Seconds since the start.
    pub fn seconds(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// Share of the whole processor other programs kept busy meanwhile (system busy minus the own process).
    pub fn foreign_load(&self) -> Option<f64> {
        let wall = self.seconds();
        let busy = self.ticks.zip(pools::platform::system_cpu_ticks()).and_then(|(a, b)| pools::platform::busy_share(a, b))?;
        let own = self.own.zip(pools::platform::cpu_seconds()).map(|(a, b)| b - a)?;
        let logical = sysdirs::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        (wall > 0.0).then(|| (busy - own / (wall * logical)).clamp(0.0, 1.0))
    }
}

/// Test hook `GRAINEO_PERF_SLOW=<factor>` (only with `GRAINEO_DATA_DIR`): a measured job takes this much longer (the
/// job waits the difference), to try the automatic choice without a slow computer.
pub fn simulate_slow(seconds: f64) {
    if crate::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    if let Some(f) = crate::env::var("GRAINEO_PERF_SLOW").ok().and_then(|v| v.parse::<f64>().ok()).filter(|f| *f > 1.0) {
        sysdirs::thread::sleep(std::time::Duration::from_secs_f64(seconds * (f - 1.0)));
    }
}

