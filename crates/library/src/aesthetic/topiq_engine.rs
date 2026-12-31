//! The TOPIQ scorer: one network ([`super::topiq`]), computed by the first engine that works – the graphics card
//! ([`super::topiq_gpu`]), else the processor (the reference).
//!
//! - [`Engine`]: one way to compute the network's distribution for a prepared input.
//! - [`TopiqScorer`] implements [`AestheticScorer`]: it tries its engines in order. An engine that fails is switched
//!   off for the rest of the scorer's life and the photo is computed by the next one, so no value is lost (a lost
//!   device, card memory running out, discarded work: the photo and every later one go to the processor).
//! - The card path is built on the first photo (asking for an estimate builds nothing). Once it is on the card, the
//!   processor's copy of the weights (≈ 490 MB) is dropped; the processor engine reads them again from the module
//!   file if the card fails later.
//! - "Grafikkarte verwenden" off, no usable card, too little card memory, `GRAINEO_AESTHETIC_GPU=0` or
//!   `GRAINEO_EXEC=reference`: the processor only.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::topiq::{self, TopiqIaa};
use super::topiq_gpu::TopiqGpu;
use super::{AestheticScorer, ScorerInput};

/// One way to compute the network.
pub trait Engine: Send + Sync {
    /// Name for the log and the measurements (`card`, `processor`).
    fn name(&self) -> &'static str;
    /// Distribution over the ratings 1–10 for a prepared input (`[3 × 384 × 384]`, [`TopiqIaa::prepare`]).
    fn distribution(&self, input: &[f32]) -> Result<Vec<f32>, String>;
}

/// The processor: the reference, always there. Holds the network, or the file to read it from again.
pub struct Cpu {
    file: Option<PathBuf>,
    net: Mutex<Option<Arc<TopiqIaa>>>,
}

impl Cpu {
    pub fn new(net: TopiqIaa, file: Option<PathBuf>) -> Cpu {
        Cpu { file, net: Mutex::new(Some(Arc::new(net))) }
    }

    /// The network (read again from the module file when it was dropped).
    fn net(&self) -> Result<Arc<TopiqIaa>, String> {
        let mut g = self.net.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = g.as_ref() {
            return Ok(n.clone());
        }
        let file = self.file.as_ref().ok_or("TOPIQ: the network is gone and no file to read it from")?;
        let n = Arc::new(TopiqIaa::load(file)?);
        *g = Some(n.clone());
        Ok(n)
    }

    /// Drop the weights while another engine computes (read again on demand); only when they can be read again.
    fn release(&self) {
        if self.file.is_some() {
            *self.net.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    fn with_net<R>(&self, f: impl FnOnce(&TopiqIaa) -> R) -> Result<R, String> {
        let net = self.net()?;
        Ok(f(&net))
    }
}

impl Engine for Cpu {
    fn name(&self) -> &'static str {
        "processor"
    }
    fn distribution(&self, input: &[f32]) -> Result<Vec<f32>, String> {
        Ok(self.net()?.distribution(input))
    }
}

impl Engine for TopiqGpu {
    fn name(&self) -> &'static str {
        "card"
    }
    fn distribution(&self, input: &[f32]) -> Result<Vec<f32>, String> {
        TopiqGpu::distribution(self, input).map_err(|e| format!("{e:?}"))
    }
}

/// The TOPIQ-IAA scorer with its engines.
pub struct TopiqScorer {
    cpu: Cpu,
    /// the card engine, built on the first photo (`None`: not usable on this machine now)
    card: OnceLock<Option<TopiqGpu>>,
    /// the card failed during this scorer's life
    card_failed: AtomicBool,
    /// try the card at all (off for the measurements of the processor and in tests)
    use_card: bool,
}

impl TopiqScorer {
    /// The scorer for the network `net` (read from `file`, so its weights can be dropped while the card computes).
    pub fn new(net: TopiqIaa, file: Option<PathBuf>, use_card: bool) -> TopiqScorer {
        TopiqScorer { cpu: Cpu::new(net, file), card: OnceLock::new(), card_failed: AtomicBool::new(false), use_card }
    }

    /// The scorer of the installed module (`None`: module not installed or file unreadable).
    pub fn installed() -> Option<TopiqScorer> {
        if !crate::module::usable(&crate::module::TOPIQ_IAA) {
            return None;
        }
        let file = crate::module::folder(&crate::module::TOPIQ_IAA).join(topiq::FILE);
        let net = TopiqIaa::load(&file).map_err(|e| eprintln!("aesthetic topiq: {e}")).ok()?;
        Some(TopiqScorer::new(net, Some(file), true))
    }

    /// The card engine if it is (still) in use; builds it on first use.
    fn card(&self) -> Option<&TopiqGpu> {
        if !self.use_card || self.card_failed.load(Ordering::Relaxed) {
            return None;
        }
        self.card
            .get_or_init(|| {
                let built = self.cpu.with_net(TopiqGpu::new).ok()?;
                match built {
                    Ok(g) => {
                        eprintln!("aesthetic topiq: computing on the graphics card ({} MB on the card)", g.bytes >> 20);
                        self.cpu.release();
                        Some(g)
                    }
                    Err(pools::GpuError::Unavailable) => None,
                    Err(e) => {
                        eprintln!("aesthetic topiq: the graphics card cannot be used, the processor computes: {e:?}");
                        None
                    }
                }
            })
            .as_ref()
    }

    /// Will the photos be computed on the card (builds the card engine when not done yet)? The scheduler of
    /// [`super::pixels`] plans its threads by it.
    pub fn on_card(&self) -> bool {
        self.card().is_some()
    }

    /// Distribution for a prepared input: the card, else the processor (a failing card is switched off for good).
    pub fn distribution(&self, input: &[f32]) -> Vec<f32> {
        if let Some(g) = self.card() {
            let mut failed = String::new();
            match pools::compute_path::on_card(pools::Stage::Aesthetic, || Engine::distribution(g, input).map_err(|e| failed = e).ok()) {
                Some(d) => return d,
                None => {
                    if !self.card_failed.swap(true, Ordering::Relaxed) {
                        eprintln!("aesthetic topiq: the graphics card failed, the processor computes from now on: {failed}");
                    }
                }
            }
        }
        let _step = pools::compute_path::on_processor(pools::Stage::Aesthetic, (!self.use_card).then_some(pools::compute_path::Cause::Planned("measured on the processor")));
        match self.cpu.distribution(input) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("aesthetic topiq: {e}");
                vec![f32::NAN; 10]
            }
        }
    }

    /// Score of one image (mean rating 1–10).
    pub fn score(&self, img: &image::RgbImage) -> f32 {
        topiq::mean_rating(&self.distribution(&TopiqIaa::prepare(img)))
    }
}

impl AestheticScorer for TopiqScorer {
    fn id(&self) -> String {
        topiq::ID.into()
    }
    fn version(&self) -> String {
        topiq::VERSION.into()
    }
    fn input(&self) -> ScorerInput {
        ScorerInput::Pixels { side: topiq::PREVIEW_SIDE }
    }
    fn score_pixels(&self, img: &[&image::RgbImage]) -> Vec<f32> {
        img.iter().map(|i| self.score(i)).collect()
    }
    fn on_card(&self) -> bool {
        TopiqScorer::on_card(self)
    }
}
