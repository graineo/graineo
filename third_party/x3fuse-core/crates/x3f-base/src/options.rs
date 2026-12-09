//! Denoise options carried by [`crate::Control`] (moved here from `x3f-sys`'s `denoise` module).

/// Denoising algorithm, independent of execution backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "lowercase")
)]
pub enum DenoiseAlgorithm {
    #[default]
    Nlm,
    Bm3d,
}

impl std::str::FromStr for DenoiseAlgorithm {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "nlm" => Ok(Self::Nlm),
            "bm3d" => Ok(Self::Bm3d),
            _ => Err("denoiser must be nlm or bm3d"),
        }
    }
}

/// Full, odd NLM window sizes in pixels. These tune the main pass; the
/// legacy low-frequency chroma pass retains its 21-pixel search window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, deny_unknown_fields, rename_all = "camelCase")
)]
pub struct NlmOptions {
    pub luma_patch: u8,
    pub chroma_patch: u8,
    pub luma_search: u8,
    pub chroma_search: u8,
}

impl NlmOptions {
    pub const DEFAULT: Self = Self {
        luma_patch: 3,
        chroma_patch: 3,
        luma_search: 11,
        chroma_search: 11,
    };
}
impl Default for NlmOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Sensor-space denoising. Defaults retain NLM's chroma-oriented Foveon
/// profile. `strength` multiplies the camera profile and intensity (0..10);
/// NLM windows do not affect BM3D's fixed 8x8 block profile.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, deny_unknown_fields, rename_all = "camelCase")
)]
pub struct DenoiseOptions {
    pub algorithm: DenoiseAlgorithm,
    pub luminance: bool,
    pub chroma: bool,
    pub strength: f32,
    pub nlm: NlmOptions,
    /// graineo: extra factor on the luminance sigma only (1.0 = upstream behaviour).
    /// Lets the Quattro preparation denoise luminance more gently than chroma.
    pub luma_strength: f32,
    /// graineo: smallest intermediate bias (black of the integer intermediate buffers) in
    /// intermediate units; 0 = upstream behaviour. Keeps the noise of undenoised high-ISO
    /// data from being clipped at zero (which biases dark regions upwards).
    pub min_intermediate_bias: f32,
}
impl DenoiseOptions {
    pub const DEFAULT: Self = Self {
        algorithm: DenoiseAlgorithm::Nlm,
        luminance: false,
        chroma: true,
        strength: 1.0,
        nlm: NlmOptions::DEFAULT,
        luma_strength: 1.0,
        min_intermediate_bias: 0.0,
    };

    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.strength.is_finite() || !(0.1..=3.0).contains(&self.strength) {
            return Err("denoise strength must be finite and between 0.1 and 3.0");
        }
        if !self.min_intermediate_bias.is_finite() || !(0.0..=4096.0).contains(&self.min_intermediate_bias) {
            return Err("minimum intermediate bias must be finite and between 0 and 4096");
        }
        if !self.luma_strength.is_finite() || !(0.0..=3.0).contains(&self.luma_strength) {
            return Err("luma strength must be finite and between 0.0 and 3.0");
        }
        for patch in [self.nlm.luma_patch, self.nlm.chroma_patch] {
            if !(1..=9).contains(&patch) || patch % 2 == 0 {
                return Err("NLM patch sizes must be odd, from 1 through 9");
            }
        }
        for search in [self.nlm.luma_search, self.nlm.chroma_search] {
            if !(1..=31).contains(&search) || search % 2 == 0 {
                return Err("NLM search sizes must be odd, from 1 through 31");
            }
        }
        Ok(())
    }
}
impl Default for DenoiseOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Execution preference for one conversion. `Auto` falls back to portable CPU
/// denoising; `Gpu` reports an error when acceleration cannot be used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DenoiseBackend {
    /// Try the native GPU backend, retry on CPU if unavailable or unsuccessful.
    #[default]
    Auto,
    /// Always use the portable Rust implementation, without initializing a GPU.
    Cpu,
    /// Require GPU execution; return an error instead of falling back to CPU.
    Gpu,
}

impl std::str::FromStr for DenoiseBackend {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "auto" => Ok(Self::Auto),
            "cpu" => Ok(Self::Cpu),
            "gpu" => Ok(Self::Gpu),
            _ => Err("denoise backend must be auto, cpu, or gpu"),
        }
    }
}
