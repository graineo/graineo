//! graineo addition: every environment switch of the Merrill SPP path in one place.
//!
//! None of them chooses the way of computing (that is `SppEngine`, a parameter) or changes a result the application
//! shows; they are measuring aids for the developer tools (test overrides of the noise parameters are a parameter, `SppRequest::test_overrides`). Read on each use (the tools set some of
//! them while running).
//!
//! | Variable | Kind | Effect |
//! |---|---|---|
//! | `X3F_SPP_TIMING` | measurement | time of each stage of the base on stderr |
//! | `X3F_SPP_PARAMS` | measurement | the noise parameters of the photo on stderr |
//! | `X3F_SPP_GPU_PROFILE` | measurement | GPU time stamps per kernel of the noise reduction |
//! | `X3F_SPP_GPU_KERNELS` | measurement | with the profile: one line per kernel instead of per stage |
//! | `X3F_SPP_GPU_BATCH=<n>` | measurement | tiles per GPU batch (1…64, default 8) |
//! | `X3F_SPP_PREPARE_CARD=0` | comparison | fast way: despeckle and row offsets on the processor again (before 1.9.0 step 6c) |

fn set(name: &str) -> bool {
    std::env::var_os(name).is_some()
}

/// `X3F_SPP_PREPARE_CARD=0` switches the last preparation stages of the fast way on the card off (comparisons).
pub fn prepare_on_card() -> bool {
    std::env::var("X3F_SPP_PREPARE_CARD").as_deref() != Ok("0")
}

/// `X3F_SPP_TIMING`: time each stage of the base.
pub fn timing() -> bool {
    set("X3F_SPP_TIMING")
}

/// `X3F_SPP_PARAMS`: print the noise parameters.
pub fn params() -> bool {
    set("X3F_SPP_PARAMS")
}

/// `X3F_SPP_GPU_PROFILE`: GPU time stamps of the noise reduction.
pub fn gpu_profile() -> bool {
    set("X3F_SPP_GPU_PROFILE")
}

/// `X3F_SPP_GPU_KERNELS`: with the profile, one line per kernel.
pub fn gpu_kernels() -> bool {
    set("X3F_SPP_GPU_KERNELS")
}

/// `X3F_SPP_GPU_BATCH`: tiles per GPU batch, if set.
pub fn gpu_batch() -> Option<usize> {
    std::env::var("X3F_SPP_GPU_BATCH").ok().and_then(|v| v.parse().ok())
}
