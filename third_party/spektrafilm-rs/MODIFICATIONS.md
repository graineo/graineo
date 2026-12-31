# Changes relative to spektrafilm-rs (GPL-3.0)

Source: https://github.com/turbasvin/spektrafilm-rs (Rust port of Andrea Volpato's
[spektrafilm](https://github.com/andreavolpato/spektrafilm)), commit see `UPSTREAM_COMMIT`
(`9dd59b0380194b93686aaa230a8bb9680aa270a4`, 2026-06-15). Licence unchanged GPL-3.0 (`LICENSE`),
origin and acknowledgements in the original `README.md`. According to their metadata the film profiles in
`data/profiles` are licensed under CC BY-SA 4.0 (© 2026 Andrea Volpato, attribution and link to
https://github.com/andreavolpato/spektrafilm required); curves, spectra and measurement data are unchanged. The only
addition is the field `info.card` (info card for the darkroom: German text by graineo, `origin: "spektrafilm"`); it is
not part of the original and, as part of the profile file, is likewise licensed under CC BY-SA 4.0. Embedded into
graineo (GPL-3.0-only) on 2026-10-27; used by `crates/develop/src/film.rs`.

## Taken over or left out

- Taken over: `crates/spektrafilm-{math,model,core,gpu}`, `crates/spektrafilm-shaders/wgsl`,
  `data/{profiles,luts,filters}` (≈ 24 MB), `LICENSE`, `README.md`.
- Left out: `spektrafilm-cli`, `spektrafilm-gui`, CUDA backend (`cuda_backend.rs`, shaders
  `cuda/`, feature `cuda-backend`, dependency `cudarc`), Metal shaders (`metal/`, unused),
  `examples/`, `scripts/`, `docs/`, `assets/`, test data, original `Cargo.lock`.
- `Cargo.toml` (workspace): only the four library crates; GUI/CLI dependencies
  (eframe, egui, clap, exr, tracing-subscriber, anyhow) removed.

## Code changes

1. **wgpu 24 → 31** (same as egui in the main project, no third wgpu version in the build; 30 → 31 on
   2026-12-10: `DeviceDescriptor::default_queue`):
   `spektrafilm-gpu/src/wgpu_backend.rs`: `InstanceDescriptor::new_without_display_handle()` +
   `Instance::new(desc)`; `RequestAdapterOptions::apply_limit_buckets`, `request_adapter`
   returns `Result`; `DeviceDescriptor` with `experimental_features`/`trace`, `request_device`
   without trace argument; `PipelineLayoutDescriptor::bind_group_layouts` as `&[Option<&_>]`,
   `immediate_size: 0` instead of `push_constant_ranges`; `device.poll(PollType::wait_indefinitely())`;
   `get_mapped_range{,_mut}()` returns `Result` (`expect`). Shaders unchanged except for item 3.
2. **CUDA removed**: `spektrafilm-gpu/src/lib.rs`: module `cuda_backend` and its selection in
   `select_backend` deleted (requesting `SPEKTRAFILM_BACKEND=cuda` only logs a warning).
3. **Grain fixed in place** (crop and full image show the same grain; GPU and CPU identical):
   - `spektrafilm-core/src/params.rs`: `GrainParams::origin: Option<[u32; 3]>` (x, y, full width;
     `#[serde(default)]`, `None` = original behaviour).
   - `spektrafilm-gpu/src/lib.rs`: `GrainGpuParams::origin`.
   - `spektrafilm-shaders/wgsl/grain.wgsl`: uniform extended with `origin_x/origin_y/full_width/width`,
     random stream from the position in the full image instead of the buffer index.
   - `spektrafilm-gpu/src/wgpu_backend.rs` (`build_grain_state`): fields filled in.
   - `spektrafilm-core/src/pipeline.rs`: `origin` from the parameters (otherwise `[0, 0, width]`).
   - `spektrafilm-model/src/grain.rs`: new function `apply_grain_hashed` (CPU port of the shader:
     PCG/SplitMix hash, normal approximation of Poisson and binomial).
   - `spektrafilm-core/src/stages/filming.rs`: uses `apply_grain_hashed` when `origin` is set
     (otherwise numpy MT19937 as before, for Python parity).
4. **Light sources "T" and "K75P"** (as in the original's `standard_illuminant`): `spektrafilm-math/src/spectral.rs`:
   `ILLUMINANT_INCANDESCENT_F64` ("T", colour-science `SDS_LIGHT_SOURCES['Incandescent']`, reference
   illuminant of Vision3 200T/500T) and `ILLUMINANT_K75P_F64` ("K75P", `['Kinoton 75P']`, viewing illuminant
   of the print films 2383/2393), 380–780 nm / 5 nm, mean 1; `illuminant_by_name{,_f64}` used by all
   `select_illuminant{,_f64}` (filming, pipeline incl. GPU viewing illuminant, scanning, colour reference).
   The port knew neither: "T" fell back to D55 (later graineo used Planck 3200 K, still a blue cast),
   "K75P" to D50.
5. **Warnings**: `#![allow(unused)]` at the top of the four `lib.rs` (unused helper functions of the
   original would otherwise fill every build of the main project with warnings).
6. **Validate shaders up front**: `spektrafilm-gpu/src/wgpu_backend.rs`: `WgpuBackend::new` compiles
   all shaders (`ALL_SHADERS`) inside a validation error scope. If one fails on the device
   (e.g. Windows/D3D12), `new` returns `None` and the CPU computes; previously the first
   compute job aborted with an uncaught wgpu error. A software renderer
   (`DeviceType::Cpu`, e.g. WARP in a Windows virtual machine) also counts as
   "no GPU": buffer mappings failed there, and the CPU computation is faster.

7. **TC LUT kept between calibrations**: `spektrafilm-core/src/pipeline.rs` (`TC_LUT_CACHE`, `tc_lut_key`):
   `Pipeline::new_with_spectral` keeps the computed TC LUT (spectra LUT × film sensitivity, window, input gamut
   compression) keyed by everything it is computed from. A new calibration with only other exposure or enlarger
   filtration (film sliders) no longer reads the spectra LUT and recomputes it. Pure cache: the LUT is
   bit-identical to a fresh computation.

8. **Sub-layer grain (port of upstream's experimental path) and grain size classes** (2026-11-13; since
   2026-11-14 graineo always uses one of the two – choice "even" = (A), "film" = (B) – and no longer the former
   single-size path for colour films; with neither switch set the port itself still computes as before):
   - Finding: upstream `model/grain.py::apply_grain` uses `apply_grain_to_density_layers` whenever
     `grain.sublayers_active` (upstream default `True`): every colour record is split into its sub-layers
     (`density_curves_layers` of the profile, fast/medium/slow), each with its own density share, crystal area
     (`particle_scale_layers`, default 2.0/1.0/0.5) and dye-cloud blur. The port read the parameters but only ran
     the single-size path (`n_sub_layers` copies with other seeds); so for colour films it differed from upstream
     Python, for B&W (profiles without sub-layer curves) not.
   - (A) Port of that path: `spektrafilm-model/src/grain.rs::apply_grain_to_density_layers` (exact, numpy
     MT19937 streams `seed = ch + 10·layer`, `interp_density_cmy_layers`, `add_micro_structure` with a position
     hash instead of numpy's generator – inactive above 0.6 µm pixels). Checked against upstream Python
     (`tests/grain_layers_parity.rs`, Portra 400 / Velvia 100, 64×48 px, same streams: mean |Δ| 2–3·10⁻⁵, max
     1.5–2.8·10⁻³ density). Grain fixed in place / GPU: `spektrafilm_gpu::GrainClasses::upstream_layers` (normal
     approximation per sub-layer, dye-cloud blur combined with the common blur; σ within 4–6 % of the exact
     path, test `hashed_sublayer_grain_has_upstream_statistics`). Switch: `GrainParams::use_sublayers` (new,
     default `false`) together with `sublayers_active`.
   - (B) graineo addition, `GrainParams::size_classes` (`GrainSizeClasses`, profile field
     `info.grain_size_classes`): crystal size classes also for B&W (single-hit model: speed ∝ area^κ, large
     crystals develop first; reversal films: they leave dye last), for colour films the sub-layer curves; per
     class its own blur (partly ∝ √area, `GRAIN_BLUR_FIXED_SHARE`), calibrated so that at D/Dmax = 0.5 strength
     and size equal the single-size model (keeps `grain_scale`). Profiles: `grain_size_classes` added to
     `fujifilm_acros_100_ii` (area spread 2), `kodak_trix_400` and `ilford_hp5_plus` (6), and estimated from the
     crystal type for `ilford_delta_100/400/3200`, `kodak_tmax_100/400/p3200` (tabular, 2), `ilford_fp4_plus`,
     `agfa_apx_100/400`, `kodak_doublex`, `ilford_ortho_plus`, `agfa_scala_200x` (5), `kodak_trix` (6); not part of
     upstream.
   - Shared: `spektrafilm-gpu/src/lib.rs` (`GrainClasses`, `GrainGpuParams::classes`, no longer `Copy`),
     shader `spektrafilm-shaders/wgsl/grain_classes.wgsl` (copy / class noise / add, table p → p_i),
     `wgpu_backend.rs` (`build_grain_classes_jobs`, `make_blur_job`), `spektrafilm-core/src/params.rs`,
     `profile.rs`, `stages/filming.rs` (`grain_classes`, `film_layer_count`), `pipeline.rs`.

9. **Size limit of the GPU backend** (2026-11-14): `spektrafilm-gpu/src/lib.rs` (`ComputeBackend::max_pixels`, default
   unlimited) and `wgpu_backend.rs` (`WgpuBackend::max_pixels`): the per-pixel shaders run one-dimensional dispatch
   grids with `@workgroup_size(1024)` and bind the whole image (3 × f32 per pixel) as one storage buffer, so the
   device limits cap the image size (65 535 × 1024 ≈ 67 MP on typical GPUs). Larger images (e.g. a 100-MP export)
   ended in an uncaught wgpu validation error ("dispatch group size … must be less or equal to 65535"); graineo now
   computes them on the CPU (`crates/develop/src/film.rs`). Test `graineo_limit_tests`.

10. **Graphics interface of the host** (2026-11-28): `wgpu_backend.rs` takes the backends from `WGPU_BACKEND` (set by
    graineo from its setting "graphics interface") and falls back to `Backends::PRIMARY`, so the film device uses the
    same interface as the window.

11. **FIR blur rows vectorized, run-time instruction set** (2026-11-28): `spektrafilm-math/src/gaussian.rs`,
    `fir_blur_1d`: the per-row work moved into `fir_row_horizontal` / `fir_row_vertical`, which run the kernel taps as
    the outer loop and the pixels as the inner loop (the borders of the horizontal pass keep the per-pixel loop). Each
    output still sums its taps in ascending order from zero, so the result is bit-identical. Both are marked
    `#[multiversion(targets("x86_64+avx2+fma"))]` (crate `multiversion`, MIT OR Apache-2.0): AVX2 on x86_64 chosen at
    run time. Test `fir_row_tests`. Later the same day the macro was replaced by a hand-written dispatch (new
    `simd.rs`: `#[target_feature(enable = "avx2,fma")]` wrapper chosen once per process) so that the test switch
    `GRAINEO_SIMD=base` can force the baseline; the dependency `multiversion` is gone.
12. **Graphics card chosen by the host program** (2026-11-28): `spektrafilm-gpu/src/wgpu_backend.rs`: new
    `set_adapter_pick` (a `fn(&[(name, vendor, device)]) -> Option<usize>` set once); `WgpuBackend::new` takes the
    adapter it picks among `enumerate_adapters`, otherwise `request_adapter` (high performance) as before.
13. **Film chain in one submit for small images** (2026-11-29): `spektrafilm-gpu/src/wgpu_backend.rs` (`SPLIT_SUBMIT_PIXELS`):
    the per-step submits of the resident chain (protection against the driver watchdog on slow GPUs) only from 1 MP on; hover previews,
    film tiles and the 16×16 neutral-balance probes go to the GPU in one command buffer (they spent most of their time in
    46 submits). Same kernels, same result. `GRAINEO_FILM_SUBMIT_EACH=1` splits always.
14. **Blur passes faster** (2026-11-29): `spektrafilm-shaders/wgsl/gaussian_blur_{h,v}.wgsl`: pixels whose kernel lies
    inside the image skip the reflection (integer modulo per tap); same taps, same order, same result.
    `wgpu_backend.rs`: new `blur_job` / `BlurJob::encode` used by halation, DIR couplers and unsharp mask: σ below 4 px
    as before (direct FIR in full resolution); larger σ on a grid reduced by k = ⌊σ/2⌋ (area mean with the existing
    `downsample_area` shader, FIR with σ_s = √(σ²/k² − 1/6), bilinear back with `upsample_bilinear`); the two small
    images live at the start of the stage's free scratch buffer and of its output buffer (no extra memory). Not
    bit-identical: on 12 full-resolution renderings (3 RAWs, 4 films incl. B&W, with grain fixed in place) ΔE00 mean
    ≤ 0.0011, 99.9 % ≤ 0.017, maximum ≤ 0.24 against the direct convolution. The glare blur is skipped when the glare
    field is constant (roughness 0, graineo's uniform veil): a normalised blur leaves a constant as it is.
    `GRAINEO_FILM_BLUR_EXACT=1` restores the direct convolution for every σ and the glare blur, and
    `GRAINEO_FILM_BLUR_REDUCE=<min σ>,<grid σ>` changes the limits (measurements).
15. **Scratch buffers shared by the stages** (2026-11-29): `wgpu_backend.rs` (`scratch_buffer`, `ScratchScope`):
    halation, camera/enlarger diffusion, lens blurs, DIR couplers, grain classes, glare and unsharp mask used to
    allocate two or three image-sized buffers each on every call; they run one after the other and use them only within
    their own passes, so they now share one set of three per chain (fewer allocations and first-touch page faults, lower
    peak memory). Same result.
16. **No BLAS library** (2026-12-04): the original computed the spectral integration with `cblas_dgemm` from
    Accelerate (macOS) or a system OpenBLAS (Linux, `blas-src`/`openblas-src`; Windows used a plain loop), so the Linux
    package needed `libopenblas` at run time. New `spektrafilm-math/src/gemm.rs` (`gemm::dgemm`, `BLayout`) is now the
    only matrix product: plain Rust, parallel over rows (rayon), every output summed in ascending `k` with fused
    multiply-add (aarch64 always, x86_64 with AVX2+FMA chosen at run time via `simd.rs`, otherwise unfused). Used by
    `spektrafilm-gpu/src/cpu_backend.rs` (`spectral_to_proj_tiled`, `scan_spectral_cpu`) and
    `spektrafilm-core/src/spectral_service.rs` (TC LUT); `dgemm_blas`/`dgemm_no_transpose` removed, the `cblas`,
    `blas-src`, `accelerate-src` and `openblas-src` dependencies are gone from both crates. `vforce.rs` links the
    Accelerate framework itself for `vvpow`. On Apple Silicon the result is bit-identical to the former Accelerate
    call (same summation order), so numpy parity on macOS is unchanged. Test `gemm::tests`.
17. **WebAssembly** (2026-12-03, probe of a browser version): wasm32 takes the plain Rust matrix product of item 16
    (no BLAS on any platform since then; until the merge of 16, wasm32 used the former Windows loop).
    The workspace `wgpu` dependency (`Cargo.toml`) takes wgpu's default features minus `webgpu` (same backends
    natively): the WebGPU backend's browser types are not `Send` in a wasm build with threads.
18. **Grain of a reduced render** (2026-12-28): `spektrafilm-gpu/src/lib.rs` (`GrainClasses::averaged_down`),
    `spektrafilm-core/src/params.rs` (`GrainParams::full_pixels`, `full_sharpening`), `stages/filming.rs`
    (`grain_classes`). A render smaller than the photo blurred the noise of its large pixels with σ/scale, which takes
    almost nothing away, and showed up to 1.5 times the grain of the full render averaged down. Blur and variance of
    each class now come from the autocovariance of the averaged noise, including the unsharp mask of the scan. Only for
    grain fixed in place; `full_pixels` = 1 (full resolution, original) is bit-identical, shaders unchanged.
19. **Bundled blurs** (2026-12-30): scatter, bounces and the diffusion of the DIR couplers are sums of Gaussians of one
    picture. `GaussianSum` (`wgpu_backend.rs`, `gaussian_sum_h/v.wgsl`, `upsample_add.wgsl`) computes two of them, each with
    its own sigma per channel, in one pair of passes, instead of one pair plus an addition per distinct sigma. Same
    kernels and weights, no additional buffers; sigmas on a reduced grid are added while enlarging. Bounces of a channel
    without halation are left out (they were multiplied by 0). The processor path is unchanged. Test `gaussian_sum_tests`.
20. **Film on the host's device** (2026-12-30): `spektrafilm-gpu/src/wgpu_backend.rs`. `WgpuBackend::on_device` builds the
    backend on a device of the host program (`new` opens its own as before and calls it), and `on_card` runs a film chain
    on an image that is on that device already and leaves the result there: no upload, no read back. Shaders and the chain
    itself unchanged. The wait for the read back goes in short steps, so that it does not hold the shared device.

Not changed: spectral computation, curves and measurement data of the profiles, calibration, parameter defaults.

## Film data: Kodachrome 25 and 64 recalibrated (2026-12-18)

`data/profiles/kodak_kodachrome_64.json` (spektrafilm profile) and `kodak_kodachrome_25.json` (graineo profile in
spektrafilm format), both CC BY-SA 4.0, noted in each file's `metadata.modifications`:

- `info.default_look.film_gamma = 1.25` (graineo field; ignored in "Datasheet" mode).
- Blue-layer density curve scaled (KR64 ×1.10 incl. the curve model amplitudes, KR25 ×1.15).
- Reason: compared with the characteristic curves of Kodak data sheet E-55 (06/2009, p. 4; digitised from the
  vector drawing) the profiles were too flat: D-max (net) 2.91/2.80/2.26 (R/G/B) against 3.50/3.26/3.13 in the
  sheet, the blue layer furthest off. Measured on a ColorChecker chart, slide scan: chroma 0.78 → 0.89 (KR64)
  and 0.79 → 0.91 (KR25) of the input, between Provia 100F (0.85) and Velvia 100 (1.01); grey stays neutral.
- Warmth and sky are not changed in the film data: the film's neutral balance compensates taking filters, so the
  tuned look of graineo (`crates/develop/src/film/color_tune.rs`, `cyan_warm_for`, not part of spektrafilm) turns
  weak cyan-green skies towards blue and warms the image slightly after the film; "Datasheet" mode leaves it out.

## Film data: cards without a typed taking filter (2026-12-28)

`info.card.tips` of 14 black-and-white profiles named a taking filter of the default look ("Grün (11), etwa 50 %")
that `info.default_look` no longer had. The sentence is removed from the data; graineo writes it from
`info.default_look` (`crates/develop/src/film/card.rs`, `look_filter`). No computed value changes.

## Error scopes catch failed shader translations (2026-12-30)

`crates/spektrafilm-gpu/src/wgpu_backend.rs`: the error scope around the pipelines also catches internal errors
(`wgpu::ErrorFilter::Internal`), which is what a failed shader translation under Direct3D is. No computed value changes.
