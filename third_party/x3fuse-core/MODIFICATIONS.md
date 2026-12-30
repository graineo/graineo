# Changes relative to x3fuse-core (Apache-2.0, section 4b)

The following was added for graineo (everything else unchanged; base version see UPSTREAM_COMMIT):

- `crates/x3f-sys/src/process/spp.rs`: new function `working`: SPP working image before the tone curve
  (same flow as `render` up to noise reduction).
- `crates/x3f-sys/src/process.rs`, `crates/x3f-sys/src/lib.rs`: public function `spp_working_image`.
- `crates/x3f-core/src/lib.rs`: method `Reader::spp_working_image`.
- `crates/x3f-sys/src/cr_offset.rs`: `run_patches_parallel`: patch adjustments in parallel, accumulation
  in the original order (bit-identical; CROC ≈ 1 s → 0.15 s).
- `crates/x3f-sys/src/float_front.rs`: despeckle detection in parallel per row, merging in
  raster order (bit-identical; ≈ 0.3 s → 0.05 s).
- `crates/x3f-sys/src/process/spp.rs`: optional timing via `X3F_SPP_TIMING`.

Bit-identity checked with `graineo-dev spphash` on the reference images.
- `crates/x3f-sys/src/float_front.rs`: highlight reconstruction: density map, donor statistics and
  PixelRepair in parallel (bit-identical; ≈ 0.36 s → 0.16 s).

### SPP noise reduction: profiling, CPU speed-up, GPU version (October 2026)

CPU path (default): result bit-identical, checked with `graineo-dev spphash` against the
reference values and `cargo test -p x3f-sys --lib` (245 tests):

- `crates/x3f-sys/src/spp_denoise/prof.rs` (new): per-stage timing of the tile stages when
  `X3F_SPP_TIMING` is set; measuring points in `pipeline.rs::process_tile`, wall-clock times and
  tile utilisation in `process/spp.rs::denoise_image`.
- `crates/x3f-sys/src/spp_denoise/residual.rs`: `sharpen` in parallel per row and directly
  in the image (≈ 105 → 10 ms).
- `crates/x3f-sys/src/spp_denoise/tiling.rs`: `TileLayout::source_of` (source pixel of every
  tile position as a pure function of the copy chain of `initialize`),
  `initialize_parallel` (≈ 64 → 30 ms) and `blend_pixel`/`blend_parallel` (blending per
  pixel; slower on the CPU than the serial `blend` and not used there, serves as the
  template for the GPU kernel). Tests `source_of_matches_initialize` and
  `blend_parallel_matches_blend` check bit-identity.
- `crates/x3f-sys/src/spp_denoise/pipeline.rs`: with `rcps_blending == 0`,
  `gen_residual_min_max_map` and `row_column_pattern_suppression` are skipped (the
  result is then exactly the unchanged residual; ≈ 12 % of the tile computation time).
  New read-only accessor `Pipeline::gpu_view` for the GPU version.
- `crates/x3f-sys/src/process/spp.rs`: diagnostic environment variables `X3F_SPP_PARAMS`
  (print noise parameters) and `X3F_SPP_TEST` (tests only: `rcps=…`, `rcpsthr=…`,
  `colormix=…`, `scale=…`, `nudge=…` override noise parameters for CPU and GPU alike).

GPU path (new Cargo feature `spp-gpu` in x3f-sys and x3f-core, uses the existing
wgpu 27 dependencies of the `gpu` feature):

- `crates/x3f-sys/src/spp_denoise/gpu.rs` and `gpu.wgsl` (new): `Pipeline::process_tile`,
  tile setup, blending and sharpening as a wgpu/WGSL compute pipeline (34 kernels).
  Not bit-identical (f32 instead of f64), PSNR against the CPU 112–123 dB on the test images.
  The prefilter path (`scale ≤ 0.54`, high ISO) is not implemented → falls back to the CPU.
- `crates/x3f-sys/src/process/spp.rs`: `denoise_dispatch` (GPU if requested and
  available, otherwise, or on any GPU error, CPU with the unchanged input image),
  `working(…, gpu)`; `render` uses the GPU with `X3F_SPP_GPU=1`.
- `crates/x3f-sys/src/process.rs`, `lib.rs`: `spp_working_image` selects the GPU with
  `X3F_SPP_GPU=1`; new `spp_working_image_with(…, gpu)`, `spp_last_used_gpu`,
  `spp_gpu_adapter`, `spp_gpu_release`.
- `crates/x3f-core/src/lib.rs`: `Reader::spp_working_image_gpu`, re-export of
  `spp_gpu_adapter`, `spp_gpu_release`, `spp_last_used_gpu`; `Cargo.toml`: feature `spp-gpu`.
- Changed files formatted with rustfmt.


## Table-driven TRUE decoder (2026-10-26)

- `crates/x3f-sys/src/entropy.rs`: `FastTrue` (lookup table built from the Huffman tree) and `FastBits` (bit reader with 64-bit lookahead) replace the bit-by-bit tree descent in `true_decode_one_color`, provided all codes are ≤ 16 bits long (otherwise the previous path).
- Result bit-identical (SPP base hashes unchanged: on the reference images; RAW decoding of a DP2M file 320 → 200 ms.

## Faster highlight reconstruction (2026-10-26)

- `crates/x3f-sys/src/float_front.rs`, `HighlightRestoration::restore`:
  - The dense map is now built from a centre map with a separable 5×5 dilation (horizontal, then vertical) instead of 25 re-evaluations per pixel.
  - The serial cleanup of the saturation marks skips empty areas in 8-byte steps; the raster order is preserved.
- Result bit-identical: reference images unchanged; SD1M sample unchanged.
- Run time of the step 157 → 65 ms.

## Handling of FPNSuppression (2026-10-26)

- `crates/x3f-sys/src/process/spp.rs`: the SPP pipeline rejected every file with `FPNSuppression ≠ 0`. Now only the values 3 and 7 are rejected; the other values are processed, so early DP1M/DP2M files (X3F 2.3, `FPNSuppression = 2`) open.

## XMP packet in the DNG (2026-10-26)

- `ProcessOptions::xmp_packet` (new, default `None`): if an XMP packet is passed, the DNG writer writes it as XMLPacket (tag 700) into IFD0 (`output/dng/mod.rs`). Lightroom/ACR thus picks up the development settings from graineo. Without the option the output is unchanged.

## SPP noise sliders luminance and colour (2026-10-26)

The middle position stays bit-identical; the reference images are unchanged.

- `crates/x3f-sys/src/spp_denoise/params.rs`:
  - New `NoiseSliders` (public as `x3f_sys::SppNoiseSliders`) and `NoiseParams::setup(…, NoiseSliders)`.
  - The luminance step selects the row for c0/c9/c11, plus the RCPS offset. The colour step selects the row for c2/c3/c7/c10/c12 as well as alpha/Locality/EdgeMapStrength/LocalMeanDecay.
  - Special rule for column 11 and a built-in step table in case the CAMF is missing.
  - `setup_neutral` calls `setup` with 0.5/0.5.
  - New test `slider_steps_follow_spp_rows`.
- `crates/x3f-sys/src/spp_denoise/pipeline.rs`:
  - `alpha_mix` (blend after the bilateral filter for `alpha ≠ 1`) in the tile path.
  - `valid_params` no longer requires `alpha == 1`, only a finite value. The test was adapted.
- `crates/x3f-sys/src/process/spp.rs`:
  - `noise_params(…, sliders)`, `working(…, sliders)`.
  - `alpha_mix` in the whole-image prefilter.
  - `X3F_SPP_TEST` additionally knows `alpha=` and `decay=`.
  - The test in `process/spp/prefilter_tests.rs` was adapted.
- `crates/x3f-sys/src/process.rs`, `lib.rs`: new `spp_working_image_sliders(…, gpu, sliders)`. `spp_working_image_with` calls it with the middle position.
- `crates/x3f-sys/src/spp_denoise/gpu.rs` and `gpu.wgsl`:
  - `Params.alpha` (instead of `pad1`) and `alpha_rest`; blending in the `bilateral` kernel.
  - `supports()` rejects `alpha ≠ 1` and `rcps_blending ≠ 0` for now; the CPU computes then.
- `crates/x3f-core/src/lib.rs`: `Reader::spp_working_image_sliders`, re-export `SppNoiseSliders`.

## Detail image for the sharpness slider (2026-10-26)

- `crates/x3f-sys/src/process/spp.rs`: `denoise_image` returns the detail image "L" (i16,
  whole image) instead of discarding it after sharpening; `denoise_dispatch` passes it
  through, `render` discards it. `working` returns the new struct `SppWorking` (counts,
  width, height, L cropped to the active area, `sharpen_base` = NoiseParams
  `sharpen_amount`). `X3F_SPP_TEST` additionally knows `sharpen=…` (sharpening amount, tests only).
- `crates/x3f-sys/src/spp_denoise/gpu.rs`: `denoise_image` also reads back the
  sharpening image buffer after the image (via the readback buffer, ≈ 3 ms) and returns it as i16.
- `crates/x3f-sys/src/process.rs`, `lib.rs`: new function `spp_working_image_detail`,
  re-export `SppWorking`; `spp_working_image_sliders` unchanged in its interface.
- `crates/x3f-core/src/lib.rs`: `Reader::spp_working_image_detail`, re-export `SppWorking`.
- Counts unchanged, bit-identical on the reference images.

### Correction of chromatic aberration as in SPP (October 2026)

- `crates/x3f-sys/src/spp_denoise/ca.rs` (new): `CaCorrection` (public as `SppCaCorrection`),
  `CaTransform::prepare` (preparation: range, safety brake) and `CaTransform::apply`
  (radial shift of red and blue), with tests.
- `crates/x3f-sys/src/spp_denoise/pipeline.rs`: `Pipeline::set_ca`/`has_ca`; `process_tile` has the
  new argument `origin` (tile position in the image). With a correction set, the shift replaces the
  copy after `apply_matrix_color_dq` (matching SPP's output); sharpening image and residual use the
  shifted image. Without a correction unchanged (bit-identical, `graineo-dev spphash`).
- `crates/x3f-sys/src/process/spp.rs`: `working(…, ca)`; tile origin passed to `process_tile`; with
  a correction, noise reduction runs on the CPU (the GPU path does not support it).
- `crates/x3f-sys/src/process.rs`, `lib.rs`: `spp_working_image_ca`; `spp_working_image_detail`
  calls it with `None`. `crates/x3f-core/src/lib.rs`: `Reader::spp_working_image_ca`, re-export
  `SppCaCorrection`.

### Noise slider step "Off" below SPP's minimum (October 2026)

- `crates/x3f-sys/src/spp_denoise/params.rs`: `NoiseSliders::OFF` (−0.25); every slider value < 0
  computes like step 0, additionally luminance "Off" → `mixing = 0` (output residual only from the
  unsmoothed image), colour "Off" → new field `NoiseParams::chroma_off`. Values ≥ 0 unchanged.
- `crates/x3f-sys/src/spp_denoise/pipeline.rs`: `Pipeline::restore_chroma`: with `chroma_off`
  the colour component from the unsmoothed tile (matrix, ColorDQ, CA like the
  base image) is inserted after the residual; the channel sum stays. Otherwise no additional step (bit-identical).
- `crates/x3f-sys/src/spp_denoise/gpu.rs`: `supports()` rejects `chroma_off` (CPU).
- `crates/x3f-sys/src/process/spp/image_tests.rs`: initialiser extended with `chroma_off`.

### Chroma BM3D on the SPP working image (prototype, October 2026)

- `crates/x3f-sys/src/denoise.rs`: `chroma_bm3d_rgb` and `ChromaBm3dInfo` (BM3D only on U/V of a
  linear RGB image, noise profile over brightness, GPU with CPU fallback); export in
  `x3f-sys/src/lib.rs`, re-export including `Control` in `x3f-core/src/lib.rs`.
- `crates/x3f-sys/src/denoise/bm3d.rs`: `stage_with` (block search on a separate plane) and
  `denoise_plane_matched`; `stage` calls `stage_with` with unchanged values (bit-identical).
- Only used via graineo-dev, not in the default path.


### Quattro: black reference as in SPP, separate luminance noise strength (October 2026)

- `crates/x3f-sys/src/process.rs`: new function `quattro_spp_black`. For dp Quattro and
  sd Quattro (not sd Quattro H), `preprocess_data_impl` and
  `color_mode_calibration` subtract the CAMF value `RawOffset` as the
  black level of all three layers instead of the DarkShield mean; the DarkShield areas are no
  longer measured for this. Background: at high ISO the
  shielded areas read up to ≈ 6 (dp, top layer) or ≈ 13–22 (sd Quattro) counts above
  `RawOffset`; subtracting the shield mean shifted the layers against each other (yellow-green
  or violet cast, crushed shadows). `X3F_QUATTRO_BLACK=shield` restores the old
  behaviour. Merrill, Classic and sd Quattro H unchanged.
  Exception sd Quattro above ISO 3200 (`quattro_black_levels`): there the image black rises
  (ISO 6400 ≈ +16/+8/+4 above `RawOffset`); black = `RawOffset + a·(DarkShield − RawOffset)`
  with `a = 0.85 · clamp(log2(CaptureISO/SensorISO) − 3, 0, 1)` (up to ISO 3200 a = 0,
  ISO 6400 a = 0.85). `X3F_QUATTRO_SDQ_MIX` replaces 0.85 for measurements.
- `crates/x3f-sys/src/denoise.rs`: `DenoiseOptions::luma_strength` (default 1.0 = previous
  behaviour): additional factor only on the luminance σ of the NLM/BM3D channels
  (`channel_strengths`), so that the Quattro preprocessing can denoise luminance less strongly than
  colour. `validate` checks 0.0–3.0.

Merrill bit-identity checked with `graineo-dev spphash` on the reference images.

### Merrill: multiscale chroma filter removed (November 2026)

- The experimental multiscale chroma filter before the SPP noise reduction (graineo setting „Rauschen: Erweitert“,
  `spp_denoise/multiscale.rs`, derived from an external noise method) has been removed again: the module, its call in
  `process/spp.rs` (`working`), the environment variables `X3F_SPP_MULTISCALE`, `X3F_SPP_MS_KEEP`, `X3F_SPP_MS_AXIS`
  and the field `NoiseSliders::multiscale`. Goal: SPP quality only.
- The remaining path is the one that was unchanged before: on the reference images.

### Merrill: very high estimated ISO no longer rejected (November 2026)

- `crates/x3f-sys/src/spp_denoise/params.rs` (`setup`): when the estimated ISO lies beyond the last row of
  `AdditionalISONoiseSettings`, the native reads past the table (undefined). Previously the file was rejected
  ("unsupported SPP noise calibration") and graineo fell back to its simpler own noise reduction. Now the last row
  is used. Seen on a DP3 Merrill at ISO 6400. Files within the table are bit-identical (spphash unchanged).

### Merrill: X3F version 3.1 (saved again by SPP) accepted (November 2026)

- `crates/x3f-sys/src/process.rs` (`merrill_count_scale`, Merrill process selection): version `0x0003_0001` is treated
  like `0x0003_0000`. SPP writes 3.1 when it saves adjustments and an extra preview into a Merrill file; the sensor
  data are unchanged. Checked: a 3.1 original gives the same `spphash` as a copy with only the version set to 3.0
  . Tests updated; reference files bit-identical.

- 2026-11-07 (graineo): `spp_denoise/gpu.rs`: no rayon parallel loops while the global GPU lock is held (`parallel_copy` and the readback conversion run on the calling thread). A parallel loop inside the lock let the waiting thread steal another job that wanted the same lock, which deadlocked when several developments ran at once. Results are bit-identical.

### Merrill: per-step alternative computations (November 2026)

New `SppVariants` (`crates/x3f-sys/src/spp_variants.rs`, re-exported in x3f-core): one switch per step of the
Merrill working image, chosen once per development. `SppVariants::NONE` (default) leaves every path unchanged;
on the reference images.

- `process.rs`: new `spp_working_image_variants(…, ca, variants)`; `spp_working_image_ca` calls it with `NONE`.
  New `merrill_prepare_float_variants`; `merrill_prepare_float` calls it with `NONE`.
- `process/spp.rs` (`working`): new argument `variants`; `pattern_off` sets `rcps_blending = 0` (the existing exact
  "off" path); the variants are handed to the pipeline (`Pipeline::set_variants`).
- `float_front.rs`: `ListedRepair::per_channel` and `Despeckle::per_channel` (`defects_per_channel`): the pixel is
  replaced as a whole, every channel only from the same channel of its good neighbours (average of the opposite
  pair with the smallest difference, otherwise the trimmed mean).
- `float_front/propagate.rs` (new, `highlights_own`): `HighlightRestoration::restore_own`, highlight
  reconstruction by colour propagation (idea after RawTherapee's "Color propagation", GPL-3.0; own code): clipped
  middle/top samples from the bottom layer times the layer ratio averaged over growing windows of the unclipped
  surroundings; then desaturation towards the bottom layer by brightness and a feathered clip mask.
- `spp_denoise/pipeline.rs`: `columns_off` skips the column offset matching; `residual_power` selects
  `*_residual_mixing_with` / `generate_sharp_l_with` in `residual.rs` with the log-domain scaling
  `spp_variants::power_tone` (`r^λ`, for negative amounts `1 + λ·ln r`) instead of the previous mapping.
  The previous public functions keep their signatures and call the new ones with `false`.
- `spp_denoise/gpu.rs`, `gpu.wgsl`: the same switches on the GPU (`Params.power` instead of `pad0`; column
  kernels skipped with `columns_off`), so the alternatives keep the GPU path where the default has it.

- 2026-11-09 (graineo): `spp_denoise/gpu.rs`, `gpu.wgsl`: the whole-image prefilter used at internal scale `<= 0.54` (high ISO) now also runs on the GPU: reduced image from the source (`resample_down`), new kernel `bilateral_image`, `edge_*` and `iir_*` with a parameter block for the reduced size (new fields `edge_border`, `lm_border`, borders 0 and 4 instead of 8), then new kernel `copy_prefiltered` extracts each tile like `copy_image_to_tile`, and `resample_up` continues as in the ordinary path. `supports` no longer excludes this scale. The CPU path is unchanged and remains the fallback; `alpha != 1`, RCPS and "colour off" still fall back to the CPU. Work buffers of the prefilter are separate and only exist while needed.
- 2026-11-09 (graineo): `spp_denoise/gpu.rs`: the CPU lock for RCPS is removed: RCPS runs on the GPU (not bit-exact: a mask bit flipped by f32 rounding shifts the scrambling up to the end of the tile; in the finished image only different noise, ΔE00 mean ≤ 0.012 over ISO 800–6400).

- 2026-11-09 (graineo): `process/spp.rs`: new `prepared` / `SppPrepared` (exported via `process.rs`
  `spp_prepared_image`, x3f-core `Reader::spp_prepared_image`): the steps of `working` up to and including the
  preprocessing (`merrill_prepare_float_variants`), cropped to the active area, without noise reduction, colour
  matrix or ColorDQ, plus the ISO factor and the estimated ISO of the noise parameters. Input of graineo's
  black-and-white path. Existing paths unchanged.

## Merrill Monochrome and FPN Suppression 1 from upstream PR #34 (2026-11-09)

Taken over from the open upstream pull request sagwaco/x3fuse-core#34 (branch `spp-monochrome-fpn`,
author Simone / GitHub `simopa`, commit `3f8331373d98c30a3f0b0f7653704e0abaaa1eed`, Apache-2.0),
adapted to the graineo changes above:

- New files as in the PR: `crates/x3f-sys/src/merrill_mono.rs`, `crates/x3f-sys/src/spp_denoise/mono.rs`,
  `spp_denoise/mono/{bcs,hist_bilateral,hn,sharpen_bnw}.rs`, test fixtures
  `tests/fixtures/{merrill-mono-output,spp-mono-*}-native.txt`; changes in `merrill.rs`, `process.rs`
  (`merrill_gain_parts`, `make_merrill_mono_render_luts`), `process/spp.rs` (`render_monochrome`,
  `header_monochrome`, `mono_noise_scaling`, `denoise_mode_supported`), `spp_denoise/residual.rs`
  (Despeckle3 threshold `(64 / (4096 / s))^3`), docs. The auxiliary scripts of the PR
  were not taken over.
- Adapted by hand (rejected hunks): `spp_denoise.rs` (module list), `process/spp.rs` `render`
  (monochrome dispatch; FPN gate via `denoise_mode_supported` in `render` and `working`, same
  behaviour as the earlier graineo change: only FPNSuppression 3 and 7 are rejected).
- graineo addition: `process/spp.rs` `mono_working`, `process.rs` `spp_mono_working_image`,
  `x3f-core` `Reader::spp_mono_working_image`: the monochrome working image (Stage2 + base
  sharpening, before the tone curve) of the active area with a selectable B/W mixer, the
  preprocessing variants (`SppVariants`) and the noise sliders (noise scaling × ratio of the colour
  path's noise scaling to its neutral value; neutral sliders = exactly the PR's render).
- Colour path unchanged on the reference images.

## Comment clean-up (November 2026)

- `float_front.rs`: the dense-map comment of the saturation map describes the step functionally only.
- Comments only; no code change.

## Comment clean-up: functional descriptions (November 2026)

- `crates/x3f-sys/src/merrill_mono.rs`, `crates/x3f-sys/src/merrill.rs`: comments reworded; they describe each
  step functionally (setup, tone-LUT generation, Stage4, 48-bit output row, crop/rotate rounding, gamma and
  tanh LUTs). Comments only; no code change, Merrill hashes unchanged.
- Second pass (same section): comments reworded to functional descriptions in
  `crates/x3f-sys/src/`: `cr_offset.rs`, `float_front.rs`, `float_front/repair.rs`, `process.rs`,
  `process/spp.rs`, `process/spp/image_tests.rs`, `process/spp/prefilter_tests.rs`, `spatial_gain.rs`,
  `spp_denoise.rs`, `spp_denoise/{params,pipeline,residual,tiling,pixmap,mono}.rs`,
  `spp_denoise/mono/{bcs,hist_bilateral,hn,sharpen_bnw}.rs`, `color_modes.rs`, `merrill.rs`,
  `merrill_mono.rs`, `merge_frame.rs`. Only constants and file-format values (float bit patterns,
  hashes, RNG seeds, header constants) remain as numeric literals. Comments only; no code change.
- December 2026: comments in the same files (and `x3f-spp-denoise`, `x3f-spp`, `x3f-base`) reworded once more to
  say what each step computes and which stored reference values it is checked against. Comments only; no code change.

## Quattro black level as in the reference processing (November 2026)

- `crates/x3f-sys/src/process.rs` `quattro_spp_black`: the sd Quattro H also subtracts the constant CAMF
  `RawOffset` (before: DarkShield mean); `quattro_black_levels`: the sd Quattro blend towards the DarkShield
  mean at ISO 6400 is switched off (`SDQ_SHIELD_MIX` 0.85 → 0; `X3F_QUATTRO_SDQ_MIX` still overrides it,
  `X3F_QUATTRO_BLACK=shield` still selects the original measurement). Measured against the reference
  exports: sd Quattro ISO 6400 ΔE00 9.1 → 5.5, sd Quattro H ISO 6400 8.1 → 6.3, ISO 100 unchanged (±0.03).

## Quattro top layer via `get_image` (November 2026)

- `crates/x3f-core/src/image.rs` `Reader::get_image_with_control`: `ColorEncoding::Qtop` passes a null
  levels pointer like `ColorEncoding::Unprocessed` (the native side returns the unprocessed top layer and
  rejects a levels pointer for both encodings, so `get_image`/`dump_tiff` with `Qtop` always failed).
  Used by graineo's "sensor layers" export. No effect on any other encoding.

## Neutral name for the pixel-repair pass (November 2026)

- The pass called "RepairPix" is now called
  "PixelRepair" everywhere: type `repair_pix_t` → `pixel_repair_t`, functions
  `repair_pix_init_defaults` / `repair_pix_apply_pixel` → `pixel_repair_init_defaults` /
  `pixel_repair_apply_pixel`, switches `X3F_REPAIR_PIX*` → `X3F_PIXEL_REPAIR*` (`_SAT`, `_THRESH`,
  `_DIVISOR`, `_ANCHOR_LO`, `_TRACE`, `_TRACE_R`, `_TRACE_C`), plus comments and docs
  (`crates/x3f-sys/src/{highlight,highlight_recovery,process,lib}.rs`, `crates/x3f-core`,
  `crates/x3f-cli`, `docs/`).
- The old `X3F_REPAIR_PIX*` environment variables are still read as an alias
  (`env_var_alias` in `highlight.rs` and `process.rs`); the new name takes precedence.
  No change to the computation: the Merrill hashes are unchanged.

## Floor for the intermediate bias (November 2026)

- `crates/x3f-sys/src/denoise.rs` `DenoiseOptions::min_intermediate_bias` (default 0 = upstream behaviour,
  validated 0…4096) and `crates/x3f-sys/src/process.rs` `preprocess_data_impl`: the intermediate bias (black of
  the integer intermediate buffers) is at least this value. graineo sets 2048 when it replaces the colour
  denoising of the Quattro preparation by its own noise reduction on the colour grid: without denoising, the
  noise of dark high-ISO regions can reach below the bias and be clipped at zero, which brightens the darks
  (measured with the high-ISO trial switch: sd Quattro ISO 6400 ΔL* +0.96 → +0.68 against the reference). No effect
  when the field is 0 (Merrill hashes unchanged).

## Sharpening image above ISO 1600 (November 2026)

- `crates/x3f-sys/src/spp_denoise/residual.rs` `generate_sharp_l_with` and `spp_denoise/gpu.wgsl`
  `sharp_l`: the weight of the residual in the sharpening image now uses `1 − clamp(ISO − 100, 0, 1500)/1500`
  so that the output matches the reference processing. Before, values above 1500 selected a
  factor of −100, which turned the residual deviation into strong pixel noise in the sharpening
  image; every Merrill colour file above ISO 1600 was grainy. Measured against SPP 6.8.2 exports
  (DP3 Merrill): ISO 3200 ΔE00 6.14 → 0.01, ISO 6400 6.05 → 0.02. ISO ≤ 1600 is unchanged (the
  clamp only differs above 1600): Merrill hashes unchanged.
- `crates/x3f-sys/src/process/spp.rs`: with `X3F_SPP_PARAMS` the ISO estimate inputs are printed as well;
  `X3F_SPP_TEST` additionally knows `aniso`, `mixing`, `strength`, `ns` and `intens` (noise parameters,
  tests only). No effect without these variables.

## Black and white without column matching (November 2026) – restored (December 2026)

**Restored 2026-12-20 (graineo):** the column matching of the grey plane runs again in the standard path
(`spp_denoise/mono/bcs.rs` and its call in `mono.rs`, as before the removal). The text below describes the state
that was in force from November to December 2026.

- `crates/x3f-sys/src/spp_variants.rs`: new flag `mono_columns_off`; `spp_denoise/mono.rs`
  (`MonoDenoiseArgs::skip_columns`) then skips the column matching of the grey plane, all other steps of the
  grey chain stay. `process/spp.rs` `mono_working` passes the flag; `render_monochrome` is unchanged.
  Default `false`: Merrill and black-and-white hashes unchanged.

## Steps removed in favour of an optional processing extension (November 2026) – restored (December 2026)

**Restored 2026-12-20 (graineo).** Restored in the standard path, without
any extension: the column offset matching (`match_col_offsets`, `directional_bilateral_rows`) and the pattern
suppression of the residual (`gen_residual_min_max_map`, `row_column_pattern_suppression`) in
`spp_denoise/residual.rs` and `pipeline.rs`, the column matching of the grey plane (`spp_denoise/mono/bcs.rs`,
`mono.rs`), and on the GPU the kernels `dbilateral`, `col_means`, `col_apply`, `mm_h`, `mm_v`, `rc_count`,
`rc_prefix`, `rc_rows`, `rc_cols`, `rc_blend`, `copy_mono` (`gpu.wgsl`) with their buffers and steps (`gpu.rs`). The
code is the state from before the removal (commit 729fdd730 and its predecessor), unchanged in its arithmetic; the
sequence in the tile is as before: smoothing, column matching, luminance diffusion / ratio, (texture bands),
pattern suppression, residual mixing. The defect, highlight and detail-scaling steps listed below stay as they are
(own way). The tests of these steps are back (they run only with `GRAINEO_PRIVATE_FIXTURES`, see below).

The following text describes the removal of November 2026:

The following steps were removed from this copy. Each call site now asks the optional processing extension of
the graineo tree (`crates/extension`, a C interface; module `src/ext.rs`) and otherwise runs the own way (or
leaves the step out):

- defective pixels: the estimate of a defective channel from the other channels of the pixel
  (`float_front.rs` `ListedRepair`) and the block-matching repair of the defect clusters (`float_front/repair.rs`,
  now `repair_bad_pixel_clusters_ext`). Own way: per-channel replacement and `fill_bad_pixel_clusters` (each
  channel only from the same channel of the good neighbours, filled from the outside in);
- highlights: the restoration from a donor ratio table (`float_front.rs` `HighlightRestoration::restore`, now
  `restore_ext`). Own way: `restore_own` (`float_front/propagate.rs`);
- noise reduction tiles: `match_col_offsets`/`directional_bilateral_rows`, `gen_residual_min_max_map`/
  `row_column_pattern_suppression` (`spp_denoise/residual.rs`) and the column matching of the grey plane
  (`spp_denoise/mono/bcs.rs`, file removed). Without the extension these steps are off;
- GPU: the kernels `dbilateral`, `col_means`, `col_apply`, `mm_h`, `mm_v`, `rc_count`, `rc_prefix`, `rc_rows`,
  `rc_cols`, `rc_blend` were removed from `spp_denoise/gpu.wgsl`. An extension may supply WGSL for these slots;
  `spp_denoise/gpu.rs` checks it (naga) and appends it to the module, otherwise the passes are not dispatched;
- the tests that compared these steps with native results and their fixtures are no longer part of this copy.
- `Cargo.toml`: the former feature for these steps is gone; `crates/x3f-sys` depends on `crates/extension` (path).
- 2026-11 (graineo): `float_front.rs` `BadPixelRecord` is `#[repr(C)]` (passed to the extension as three u16).

## GPU noise reduction for all slider steps, GPU offset correction (November 2026)

- 2026-11-12 (graineo): the GPU noise reduction (`spp_denoise/gpu.rs`, `gpu.wgsl`) now covers all
  parameter combinations; `supports()` only requires a finite `alpha`, and `process/spp.rs` `working`
  no longer forces the CPU when a CA correction is set.
  - Colour slider step 0/1 (`alpha ≠ 1`): the blend is removed from `dbilateral` (the column matching
    filters without it on the CPU, cause of the earlier deviation) and added to `bilateral_image` (whole-image
    prefilter, including its border).
  - CA correction: new kernel `ca_shift` (tile-local radial shift as `CaTransform::apply`, f32; values from
    the new `CaTransform::gpu_values`), after `matrix_dq`; `GpuView` carries the transform.
  - Colour slider "Off" (`chroma_off`): new kernels `copy_rgb` (keeps tile B after the column matching in the
    new buffer `raw`) and `restore_chroma` (as `Pipeline::restore_chroma`), B through `matrix_dq` and
    `ca_shift`.
  - The CPU path is unchanged (bit-exact; Merrill hashes unchanged).
- 2026-11-12 (graineo): `cr_offset.rs` (row offset correction of the Merrill preparation): on the GPU path of
  the SPP working image (`process/spp.rs` `working` with `gpu`, via the new thread-local switch
  `cr_offset::with_gpu`) the patch fits of all three sizes run on the GPU (new `spp_denoise/gpu_offset.wgsl`,
  `gpu::offset_fits`, one workgroup per patch, f32 reductions); accumulation and final application stay on the
  CPU in the documented order. Not bit-exact; a GPU error falls back to the unchanged CPU code. The CPU path
  (`gpu = false`, `prepared`, `mono_working`) is unchanged; Merrill hashes unchanged.
- 2026-11-13 (graineo): `float_front.rs`, own replacement of defective pixels (`defects_per_channel`, and always
  without the optional processing extension): listed records (`ListedRepair::replace_one`) replace only the
  channels marked in the record, each with the median of the same channel over the permitted neighbours; the
  other channels of the pixel stay unchanged (before: the whole pixel from the opposite pair); when the intact
  channels differ by more than 15 % from their neighbour median and the marked channels lie within their
  neighbours' range, the pixel is kept (the neighbour median would shift its colour). Despeckle hits
  (`Despeckle::replace_own`, new): only the marked channels, between the neighbour median and the neighbour
  extreme of the same channel (plus a quarter of the excess beyond the extreme), weighted by whether the unmarked
  layers of the pixel show a peak of the same sign in units of their detection threshold. The value never comes
  from another channel. Effect: fine textures (fabric, hair) keep their pixel-exact lines; measured against the
  reference computation, ΔE00 in textured areas clearly smaller at all ISO. The reference path and the Merrill
  hashes are unchanged.
- 2026-11-13 (graineo): `spp_variants.rs` (`power_tone`) and `spp_denoise/gpu.wgsl`: the log-domain scaling of the
  detail ratio is now `r^amount` for every amount (the first-order branch for negative amounts is removed; the
  amounts used are clamped to be non-negative, so it was never reached). Without the optional processing extension
  `residual_power` is always set (own way); the reference form stays selectable only with the extension. Merrill
  hashes of the reference path are unchanged.
- 2026-11-13 (graineo): the reference form of the detail scaling (ratio of the residual, weight of the sharpening
  image) is no longer part of this tree. `spp_denoise/residual.rs` (`color_residual_mixing_with`,
  `mono_residual_mixing_with`, `generate_sharp_l_with`) leaves the values unscaled when `residual_power` is not
  set and scales the finished map in one call, `ext::detail_scale` (new): the optional processing extension's
  function (`ExtensionV1::detail_scale`), without extension the own scaling `r^amount`. On the GPU
  (`spp_denoise/gpu.wgsl`, `gpu.rs` `shader_source`) `tone` and `sharp_l` call the helper functions
  `detail_ratio` / `detail_weight` (helper functions of the extension interface), taken from the extension's tile source
  when it defines them (signature checked with naga), otherwise the host's own scaling. Results of the reference
  path with the extension are bit-identical to before; the own path is unchanged.

## Optional processing extension removed: one way of computing (November 2026)

- 2026-11-13 (graineo): the interface to the optional processing extension is gone (graineo has only its own way of
  computing). Every step now runs the way it ran without an extension before; results are bit-identical to the
  previous build without an extension (Merrill, Quattro and the older Foveon cameras, checked with
  `scripts/check.sh` of the graineo tree).
  - `crates/x3f-sys/Cargo.toml`: no dependency on the extension crate; `src/ext.rs` removed.
  - `SppVariants` (`src/spp_variants.rs`) removed, together with `spp_working_image_variants` (x3f-sys, x3f-core) and
    `merrill_prepare_float_variants` (its body is now `merrill_prepare_float`). `spp_prepared_image` and
    `spp_mono_working_image` lose their `variants` argument. Each step keeps the own way: `ListedRepair` and
    `Despeckle` without `per_channel` (always the per-channel replacement), `repair_bad_pixel_clusters_ext` removed
    (always `fill_bad_pixel_clusters`), `HighlightRestoration::restore_ext` removed (always `restore_own`),
    `MonoDenoiseArgs::skip_columns` removed (no column matching of the grey plane).
  - `spp_denoise/pipeline.rs`: the call sites of the column offset matching and of the pattern suppression of the
    residual are removed (both were off without an extension); `Pipeline::set_variants`/`variants` and the order
    table for the extension (`permutation_u32`) are gone. `process/spp.rs` no longer sets `rcps_blending = 0` (the
    value is not read any more).
  - `spp_denoise/residual.rs`: `color_residual_mixing`, `mono_residual_mixing` and `generate_sharp_l` always scale in
    the log domain (`power_tone`, moved here from `spp_variants.rs`); the `*_with` variants are removed. Without an
    extension both forms gave the same values before.
  - `spp_denoise/gpu.rs`, `gpu.wgsl`: the module is `gpu.wgsl` alone (no appended extension source, no slot or
    signature checks); the entry points of the slots (`dbilateral`, `col_means`, `col_apply`, `mm_h`, `mm_v`,
    `rc_count`, `rc_prefix`, `rc_rows`, `rc_cols`, `rc_blend`) and `copy_mono` are no longer created or dispatched,
    the buffers `means` and `rcbuf` are gone; `tone` and `sharp_l` call `power_tone` directly. The fields of the
    parameter block that only those steps read (`rcps_*`, `perm_*`, `match_*`, `db_*`, `corr_radius`, `power`) stay
    in the block so that its layout is unchanged.

## Alternative Merrill parts behind a test switch (November 2026)

- 2026-11-13 (graineo): new module `src/merrill_new.rs` (re-exported by x3f-core as `merrill_new`): the environment
  variable `GRAINEO_MERRILL_NEW` (comma list: `outliers`, `highlights`, `ca`, `noise`, … or `all`) switches single
  parts to an alternative form for comparison. Without the variable every result is bit-identical to before.
  - `float_front.rs`, new `float_front/speckle_own.rs`: own outlier detection (`outliers`): per layer a noise model
    `σ² = a + b·v` fitted to the image itself (robust spread per level bin, after Foi et al. 2008), a sample is an
    outlier when it lies outside its eight neighbours and its distance to their median exceeds a multiple of
    `max(σ(median), neighbour spread)`. The replacement (`replace_own`) is unchanged; its evidence threshold uses the
    own model when the switch is on. `Despeckle` gains the fields `adjust` and `own`.
  - `float_front/propagate.rs`: step 1 (cleaning of the saturation map) moved into `clean_saturation`, shared with the
    new reconstruction; no change in results.
  - New `float_front/opposed.rs`: second own highlight reconstruction (`highlights`), "inpaint opposed" after darktable
    (GPL-3.0) plus a continuous saturation limit by the closeness of the layers to their clip level; `process.rs`
    chooses it with the switch.
  - `spp_denoise/ca.rs`: own radial form of the CA shift (`ca`); `spp_denoise/gpu.rs` leaves it to the CPU.
  - `spp_denoise/params.rs`: noise slider steps (`noise`): no built-in step table, detail strength per step as a
    power law of the luminance factor, no RCPS offset.
- 2026-11-15 (graineo): all names of this switch are English now (no behaviour change): module `merrill_neu` → `merrill_new`, `aktiv` → `active`,
  `aktive` → `active_parts`, `RANDTEILE`/`ALLE` → `EDGE_PARTS`/`ALL`, variable `GRAINEO_MERRILL_NEU` → `GRAINEO_MERRILL_NEW`; part names `schaerfe` →
  `sharpness`, `farbsaum` → `fringe`, `rausch` → `noise`, `ausreisser` → `outliers`, `lichter` → `highlights`, `randteile` → `edge_parts`, `alle` → `all`.
  The disk-cache key line `merrill_neu=…` is now `merrill_new=…` (only present while the test switch is on).


## Merrill highlight desaturation: brightness measure (November 2026)

- 2026-11-15 (graineo): `float_front/propagate.rs`, step 4 of the own highlight reconstruction (`desaturate`): the
  brightness that drives the desaturation weight is no longer the largest layer alone. New function
  `highlight_brightness`: `0.8 · largest + 0.2 · smallest layer` (grey part plus 80 % of the colour part), so that
  bright, strongly coloured pixels (red petals, coloured lights) keep their colour and only pixels that are bright as a
  whole turn neutral. Where a layer of the pixel itself is clipped (clip bits after cleaning the saturation map), the
  largest layer is used as before, because the colour there is only estimated. `desaturate` now receives the clip
  bits. Smoothstep width, the ¾ clip mask, the target (bottom layer) and the filling step are unchanged. Merrill only;
  results change only in bright coloured highlights.


## Merrill highlights: hook for an application reconstruction (November 2026)

- 2026-11-23 (graineo): `float_front.rs` gains `HighlightInput`, `HighlightHook`, `set_highlight_hook` (re-exported by
  `x3f-sys` and `x3f-core`). `float_front/propagate.rs` (`restore_own`): after cleaning the saturation map, a hook
  registered by the application may handle the highlights; when it returns `true`, the own steps 2–4 (filling,
  desaturation) are skipped. Without a registered hook, or when it returns `false`, every result is bit-identical to
  before.
- 2026-11-23 (graineo): Foveon detail bands. `spp_denoise/params.rs`: `NoiseSliders::texture` and
  `NoiseParams::texture` (fine, structure gains, `[1, 1]` = off). `spp_denoise/residual.rs`: `texture_bands`
  (log-domain split of the luminance residual with a separable binomial à-trous low-pass, recombined additively in the
  log domain). `spp_denoise/pipeline.rs`: called after `make_ratio` only when the gains differ from `[1, 1]`.
  `process/spp.rs` (`denoise_dispatch`): non-neutral gains use the CPU path. With `[1, 1]` every result is
  bit-identical to before.
- 2026-11-23 (graineo): Foveon detail bands on the GPU. `spp_denoise/gpu.wgsl`: kernels `tex_log`, `tex_h1`…`tex_v8`,
  `tex_combine` (same band split as `texture_bands`, per tile); `Params` gains `tex_on`, `tex_fine`, `tex_structure`.
  `spp_denoise/gpu.rs`: the kernels run after `osf_ratio` only when the gains differ from `[1, 1]`.
  `process/spp.rs` (`denoise_dispatch`): non-neutral gains no longer force the CPU path. With `[1, 1]` every result is
  bit-identical to before (the steps are not queued).


## Quattro white balance names (November 2026)

- 2026-11-25 (graineo): `meta.rs`, `x3f_get_wb`: the CAMF `WhiteBalance` codes 3 and 6 mapped to "Shadow" and
  "Florescent", which are not keys of the `WhiteBalanceGains` / `WhiteBalanceColorCorrections` lists ("Shade",
  "Fluorescent"); Quattro files shot with these presets had no gains and failed to develop. New `quattro_wb_name`
  with the list spelling; a code whose name is not in `WhiteBalanceGains` (e.g. ColorTemp) falls back to "Auto".
  Tests `quattro_wb_codes_use_camf_list_names`, `quattro_file_resolves_gains_for_every_preset` (`X3F_QUATTRO_FILE`).
- 2026-11-25 (graineo): `meta.rs`, `quattro_wb_name`: code 10 is AutoLSP (code 12 and above fall back to Auto), matching the camera's own numbering.

## GPU jobs bounded, lost device reported (November 2026)

- 2026-11-25 (graineo): `spp_denoise/gpu.rs` (`denoise_image`): one submit per batch of tiles and a separate submit
  for the whole-image prefilter instead of one command buffer for all tiles (≈ 150 ms on an M1 Pro for a Merrill),
  so no single job outlasts the driver's watchdog on a slow GPU. Same commands in the same order, results unchanged.
  `X3F_SPP_TIMING` also prints the longest batch submit.
- 2026-11-25 (graineo): `process.rs`: `GPU_DEVICE_LOST` and `gpu_device_lost()` (re-exported by `x3f-sys` and
  `x3f-core`), set by the device-lost callbacks in `denoise/gpu.rs` and `spp_denoise/gpu.rs` (not for a deliberately
  destroyed device), so the application can switch its other GPU paths off and tell the user.

## Header white balance without calibration (November 2026)

- 2026-11-26 (graineo): `meta.rs`, `x3f_get_wb`: a pre-Quattro header white balance with no gain in CAMF (e.g.
  "Monochrome", written into the header by a converter) made `prepare_scene_linear` fail with "missing white-balance
  calibration". The header name is kept when it resolves; otherwise PROP `WB_DESC`, then "Auto", each only if it
  resolves (before CAMF is loaded the header string is returned as before).

## Merrill dark shield at reduced resolution (November 2026)

- 2026-11-26 (graineo): `process.rs`, `merrill_dark_shield`: DP Merrill (CAMERAID 78) files at MED or LOW resolution
  with FPNSuppression other than 1 take the black level from a fixed top dark-shield rectangle (columns 64–4766 for
  MED, 64–2374 for LOW, rows 1608–1626) instead of CAMF `DarkShieldTop`, as the maker's software does. Used by the
  float front, the colour-mode sensor range and the Merrill render. HI files and other cameras are unchanged.

## Parallel entropy decoding (November 2026)

- 2026-11-27 (graineo): new crate `crates/x3f-entropy` (Apache-2.0, own code after published methods: Klein & Wiseman
  2003 and Dougall Johnson 2022 for splitting a prefix-coded stream and resynchronising, Blelloch 1993 prefix sums
  for joining the pieces). Decodes TRUE planes (Merrill, Quattro, Classic TRUE) and CAMF type 5 in pieces on a pool
  sized by purpose (foreground = performance cores, preloading = half, background = 2, sequential under high
  system load; `set_purpose_hook`, `with_purpose`, `with_threads`, `GRAINEO_X3F_DECODE_THREADS`;
  `GRAINEO_X3F_SEQUENTIAL=1` switches it off). Anything
  unusual (invalid code, value outside 16 bits, early end, no resynchronisation, cancellation) returns to the
  unchanged sequential code, so results and errors are bit-identical.
- `crates/x3f-sys/src/entropy.rs`: `true_decode` tries `true_decode_parallel` first; `huffman_decode` (format 6,
  SD9/SD10/SD14) decodes its independent rows in parallel (`huffman_rows_parallel`), sequentially again on any
  error; `camf_running_parallel` for CAMF type 5.
- `crates/x3f-sys/src/load.rs`, `decode_camf`: type 5 tries `camf_running_parallel` first.
- `crates/x3f-core/src/lib.rs`: `Reader::decoded_fingerprint` (hash of the decoded planes and CAMF, for checks).

## Run-time instruction set choice for the tone curve (November 2026)

- 2026-11-28 (graineo): `merrill.rs`: the two float32 De Casteljau loops of the tone curve call the new
  `de_casteljau`, marked `#[multiversion(targets("x86_64+avx2+fma"))]` (crate `multiversion`, MIT OR Apache-2.0):
  on x86_64 an AVX2+FMA version is chosen at run time. Same FMA evaluation order; `mul_add` rounds once in both
  versions, so the bits are unchanged (the baseline x86_64 build had to call the library `fmaf` for every step).
  aarch64 builds are unchanged. Test `simd_dispatch_tests` (x86_64 only).
- 2026-11-28 (graineo): the `multiversion` macro replaced by a hand-written dispatch (new `simd.rs`, AVX2+FMA wrapper
  via `#[target_feature]`, chosen once per process); test switch `GRAINEO_SIMD=base` forces the baseline. The
  dependency `multiversion` is removed.

## Graphics card chosen by the application (November 2026)

- 2026-11-28 (graineo): new `crates/x3f-sys/src/adapter_pick.rs` with `set_adapter_pick` (a
  `fn(&[(name, vendor, device)]) -> Option<usize>` set once, re-exported by `x3f-core`). The GPU contexts of
  `denoise/gpu.rs` and `spp_denoise/gpu.rs` take the adapter it picks among `enumerate_adapters`, otherwise
  `request_adapter` (high performance) as before. Results unchanged.

## Merrill base: faster preparation and decoding (November 2026)

- 2026-11-29 (graineo): new module `crates/x3f-entropy/src/lanes.rs` (moved from graineo's own X3F reader): TRUE planes
  decoded in groups of four interleaved pieces per thread after a speculative scan and resynchronisation (Huff0/FSE
  interleaved streams, Collet 2013–2015; Klein & Wiseman 2003). `crates/x3f-sys/src/entropy.rs`,
  `true_decode_parallel`: planes of the same size (Merrill) try it first (prefix codes of at most 8 bits, at least
  four decoding threads), then the split decoder, then the sequential one as before. Bit-identical (anything unusual
  falls back); the RAW decode of the base ≈ 220 → 80–120 ms.
- 2026-11-29 (graineo): `crates/x3f-sys/src/float_front/propagate.rs`, `clean_saturation`: written by rows in
  parallel with the count as a reduction, one read pass only when no sample is marked (before: a collected
  temporary and a serial pass over all samples). Bit-identical, test `clean_saturation_matches_the_sequential_form`.
- 2026-11-29 (graineo): `crates/x3f-sys/src/float_front.rs`, `Despeckle::detect_row`: the native detection evaluated
  on row slices without branches (same comparisons as `predicate`, which the own detection keeps using).
  Bit-identical, test `despeckle_rows_match_the_predicate`.
- 2026-11-29 (graineo): `raw_float`, `apply_gains`, `RadialShading::apply` (`float_front.rs`) and the copy of the
  active area at the end of `process/spp.rs::working` run by rows in parallel (every row on its own, same values).
- 2026-11-29 (graineo): `crates/x3f-sys/src/spp_denoise/gpu.rs`, `parallel_copy`: upload and readback copies above
  8 MB split over up to four scoped threads (not rayon, see the comment there); timing of the readback split into
  waiting/mapping and copying (`X3F_SPP_TIMING`).
- 2026-11-29 (graineo): `crates/x3f-sys/src/entropy.rs`, `camf_grid_fast`: CAMF type 4 (Merrill) decoded with the
  `FastTrue` table instead of the bit-by-bit tree descent, same values and packing; anything unusual takes the
  unchanged loop in `load.rs`, which reports the error. Merrill CAMF ≈ 22 → 10 ms, decoded bytes identical
  (`graineo-dev decode-bench` fingerprint).
- 2026-11-29 (graineo): `crates/x3f-sys/Cargo.toml`: wgpu 27 → 30 (the version of the rest of graineo; one wgpu in
  the program instead of two). API changes in `denoise/gpu.rs`, `denoise/bm3d_gpu.rs`, `spp_denoise/gpu.rs`,
  `adapter_pick.rs` (instance descriptor, adapter options, error scopes, fallible mapped ranges, write-only upload
  views); the NLM pipelines now share an explicit bind group layout (wgpu 30 keeps a derived layout exclusive to its
  pipeline). `cargo test -p x3f-sys --features spp-gpu --lib -- --include-ignored`: 280 passed on the GPU.
- 2026-11-30 (graineo): `crates/x3f-sys/src/load.rs`, `allocate_image`: image planes above 400 million pixels
  (`parse::MAX_PIXELS`, the same ceiling as graineo's image reader) are rejected as invalid data before allocating.
  `Input::read_alloc` was already bounded by the remaining section bytes and `MAX_ALLOCATION` (1 GiB); unchanged.

## `fopen` on WebAssembly (December 2026)

- 2026-12-03 (graineo, probe of a browser version): `crates/x3f-sys/src/sysabi.rs`: the wasm32 shim's `fopen`
  no longer always returns NULL. It reads the whole file (read modes only) through a file source the host program
  sets once (`set_file_source`, a `fn(&Path) -> Option<Vec<u8>>`), else `std::fs::read` (WASI), into the same
  in-memory cursor `fmemopen` uses. Path-based callers (`Reader::open`, `prepare_scene_linear`) thus work on wasm32
  without changes. Native builds are unchanged (the shim is wasm32 only).
- 2026-12-03 (graineo, probe of a browser version): `crates/x3f-sys/src/spp_denoise/pixmap.rs`, `Window::filter`
  (bilateral filter, the hot loop of the noise reduction): the three `mul_add` calls go through `fma64`/`fma32`.
  WebAssembly has no FMA instruction; the exact software fallback (`fma`/`fmaf` with `scalbn`) took about 77 % of the
  single-threaded wasm time. Only with `--cfg graineo_wasm_fast_fma` on wasm32 they are unfused (`f32` through an
  exact `f64` product); measured: same checksum of the base on two Merrill photos, 2.1× faster. Without the cfg, and
  on every native build, unchanged (`mul_add`); `Cargo.toml` declares the cfg for `check-cfg`.
- 2026-12-03 (graineo, probe of a browser version): `crates/x3f-sys/build.rs` sets `cfg(x3f_rayon)` natively and on
  wasm32 with the `atomics` target feature (threads); the rayon loops of `process/spp.rs` (SPP tiles),
  `spp_denoise/tiling.rs`, `spp_denoise/residual.rs`, `denoise.rs` and `denoise/bm3d.rs` use it instead of
  `not(target_arch = "wasm32")`, so a threaded wasm build runs them in parallel. Native builds and single-threaded
  wasm unchanged.
- 2026-12-04 (graineo, web version): new module `crates/x3f-sys/src/wasm_fma.rs`; every `mul_add` of the Merrill
  processing path (`cr_offset.rs`, `float_front.rs`, `merrill.rs`, `merrill_mono.rs`, `spp_denoise.rs` and its
  submodules, `process.rs`, `process/spp.rs`, `color_modes.rs`, `spatial_gain.rs`) calls the trait method `fma` of its
  group instead, re-exported by `x3f-core` as `wasm_fma`. Natively it is `mul_add` (bit-identical). On wasm32 with
  `--cfg graineo_wasm_fast_fma` it is unfused (`f64`: `a * b + c`; `f32` through an exact `f64` product; with the
  `relaxed-simd` target feature the relaxed multiply-add), `--cfg 'graineo_wasm_unfused="<group>"'` limits that to
  groups, `--cfg graineo_wasm_fma_select` chooses them at run time (measurement). Replaces `fma64`/`fma32` of
  `spp_denoise/pixmap.rs`.
- 2026-12-04 (graineo, web version): `crates/x3f-sys/build.rs` also sets `cfg(x3f_rayon)` for targets ending in
  `-threads` (wasm32-wasip1-threads does not list `atomics` in `CARGO_CFG_TARGET_FEATURE`; before this the SPP tiles
  ran sequentially in the threaded browser build).
- 2026-12-04 (graineo, web version): new module `crates/x3f-sys/src/web_simd/` (`bilateral.rs`, `cr_offset.rs`):
  SIMD forms of single stages for the WebAssembly packages only, compiled with `cfg(x3f_web_simd)`, which `build.rs`
  sets for wasm32 with `simd128` and `--cfg graineo_wasm_fast_fma` (never natively). The stage picks them in one place
  each: `spp_denoise/pixmap.rs` (`Window::filter`, which became `pub(crate)` with its fields; only with the
  `relaxed-simd` target feature; opt-out
  `--cfg graineo_wasm_scalar_bilateral`) and
  `cr_offset.rs` (`correct`). `cr_offset.rs` was split without changing its arithmetic: the per-patch body of
  `run_patches_parallel` is now `patch_contribution` (taking the fit as a function, natively the scalar
  `fit_statistics`), the ordered accumulation `accumulate`; `calculate_pinv`, `polynomial_basis` are `pub(crate)`.
  Native results unchanged (graineo `scripts/check.sh` "CHECK PASSED").
- 2026-12-05 (graineo, web version): `crates/x3f-sys/src/load.rs`, `load_raw_decoded`: frees through
  `crate::sysabi::free` like the rest of the file (natively `libc::free` itself), so the crate compiles for
  wasm32-unknown-unknown again.

## Merrill base: one decoder, kept preparation and tile stand (December 2026)

- 2026-12-04 (graineo): one entry for the SPP working image. `crates/x3f-sys/src/process.rs`: `spp_base(x3f,
  SppRequest, control)` replaces `spp_working_image`, `spp_working_image_with`, `spp_working_image_sliders`,
  `spp_working_image_detail`, `spp_working_image_ca`, `spp_mono_working_image` and `spp_prepared_image` (colour or
  monochrome, processor or graphics card, sliders, Foveon detail, CA correction in one request structure);
  `x3f-core` `Reader::spp_base` likewise replaces the seven methods. `SppPrepared` is gone (unused).
- 2026-12-04 (graineo): kept preparation. `process/spp.rs`: new `SppSource` (the preprocessed image of the whole
  sensor area before the noise reduction, made with the row offset fits on the processor or the graphics card) and
  `source()`/`spp_source()` (`Reader::spp_source`); `working` and `mono_working` take an optional source and then
  start from a copy of it instead of preparing again (size from the source; the RAW section is not needed then).
  Same arithmetic, bit-identical.
- 2026-12-04 (graineo): kept tile stand. `process/spp.rs`: new `SppTileCache`; `denoise_image` keeps the smoothed
  tile of every tile (after the bilateral filter, edge map and local mean, or the upsampled whole-image prefilter)
  and reuses it while `Pipeline::smoothing_key` (all parameters the smoothing reads) stays the same – the whole-image
  prefilter is then skipped as well. `spp_denoise/pipeline.rs`, `process_tile`: optional slot for the stand;
  `spp_denoise/pixmap.rs`: the border replication the bilateral filter does on its source moved into
  `replicate_border`, which a reused stand applies too. Processor path only; bit-identical.
- 2026-12-04 (graineo): `crates/x3f-sys/src/load.rs`, `load_raw_decoded` (`Reader::load_raw_with`): installs Merrill
  RAW planes decoded by the application instead of reading and decoding the RAW section again (other types, an
  already loaded section or a declining fill: nothing installed, the caller loads as before).

## Merrill base: ways of computing, GPU shaders (December 2026)

- 2026-12-05 (graineo): `crates/x3f-sys/src/spp_denoise/gpu.rs`: the shader modules of the SPP noise reduction and of
  the row offset fits are created with `create_shader_module_trusted` and `force_loop_bounding: false` (bounds checks
  stay on). Audit of all 40 loops of `gpu.wgsl` and `gpu_offset.wgsl` in the comment of `trusted_module`; the
  parameter blocks are checked against the limits that make every loop end (`Params::loops_end`,
  `OffsetParams::loops_end`) and refused otherwise (the processor computes). All pipelines, including the offset fits
  (formerly built anew on every call), are built once per device, in parallel threads.
- 2026-12-05 (graineo): way of computing as a parameter. `process/spp/stages.rs` (new): `SppEngine` (`Reference`,
  `Fast`) and the stage interface `TileDenoiser` (processor reference with the kept tile stand; graphics card with
  the reference as fallback); `cr_offset.rs`: `Fits` and `correct_with` replace the thread-local `ON_GPU`/`with_gpu`
  (`correct` unchanged, processor); `process.rs`: `merrill_prepare_float_with(…, fits)` (`merrill_prepare_float`
  unchanged). `SppRequest::gpu` and `spp_source(gpu)` become `engine`; `SppSource` remembers its engine. The global
  `LAST_USED_GPU`/`spp_last_used_gpu` and the switch `X3F_SPP_GPU` are gone: `SppWorking::used_gpu` reports what
  ran; `render` uses the processor reference. `denoise_dispatch` is replaced by `SppEngine::tiles`. The monochrome
  working image reads a kept preparation in place (one copy instead of two). Tile grid and halo as constants
  (`TILE_GRID`, `TILE_HALO`) shared by both noise reductions. Processor results bit-identical.
- 2026-12-05 (graineo): `crates/x3f-sys/src/spp_switches.rs` (new): every environment switch of the SPP path
  (`X3F_SPP_TIMING`, `X3F_SPP_PARAMS`, `X3F_SPP_GPU_PROFILE`, `X3F_SPP_GPU_KERNELS`, `X3F_SPP_GPU_BATCH`,
  `X3F_SPP_TEST`) read in one place; `spp_denoise/prof.rs` no longer caches `X3F_SPP_TIMING`.

## GPU work discarded without a wgpu error (December 2026)

- 2026-12-05 (graineo): `crates/x3f-sys/src/gpu_error_count.rs` (new, `set_gpu_error_count`, re-exported by
  `x3f-core`): the host program installs its GPU error count, which also counts command buffers the driver aborted
  silently (wgpu reports nothing then and the buffers keep old contents). `spp_denoise/gpu.rs`: `Context::begin_job`
  at the start of `denoise_image` and `offset_fits`; `Context::check` fails the job when the count moved, so the
  existing CPU fallbacks compute (noise reduction, row offset fits); `offset_fits` checks once more after its last
  mapping. `denoise_image` now copies the detail image "L" in the same submission as the image into its own readback
  buffer and checks both before `data` is overwritten (the contract "`data` only overwritten on success" held only
  while no failure could show after the image copy). `denoise/gpu.rs`, `with_gpu`: a job during which the count moved
  returns an error (CPU fallback of the NLM/BM3D paths). GPU arithmetic unchanged.

## Merrill fast way: row offset fits over moments (December 2026)

- 2026-12-05 (graineo): `crates/x3f-sys/src/cr_offset/moments.rs` (new): the patch fits of the row offset correction
  for the fast way (`Fits::Moments`, chosen by `SppEngine::Fast`): one pass per patch collects per patch row the sums
  `Σd`, `Σu·d`, `Σu²·d` and per patch the channel products in f64; coefficients, residual (co)variances and row means
  of the residual follow in closed form (`G⁻¹·Bᵀd`). Not bit-exact; on five Merrill files 0 of 96 370 acceptance
  decisions differ, final row offsets within 0.001 counts. `cr_offset.rs`: the reference fits return their patch
  results (`PatchFit`, `reference_fits`), which `accumulate` adds in the documented order (arithmetic and order
  unchanged, bit-identical); patch geometry in `worker_patches`; `row_offset` factored out of `final_apply`. The fits
  on the graphics card (`Fits::GraphicsCard`, `correct_gpu`, `spp_denoise/gpu_offset.wgsl`, `gpu::offset_fits` and
  its pipeline) are removed: the moments are faster than the upload, fits and processor sums together.
  `process/spp.rs`: `despeckle_strength` factored out of `source`.

## Merrill: vectorised bilateral filter (December 2026)

- 2026-12-05 (graineo): `crates/x3f-sys/src/spp_denoise/bilateral_simd.rs` (new): the RGB bilateral filter for runs of
  pixels with the same radius, four output pixels per NEON register on AArch64. `BilateralPrecision::Exact` keeps the
  per-pixel order and arithmetic (f64 distances, same fused multiply-adds, same index rounding, invalid neighbours
  selected away) and is bit-identical to the scalar filter (unit test against `Window::filter`, `check.sh`);
  `BilateralPrecision::Fast` computes distances in f32 with round-to-nearest table index (fast way only). Scalar
  fallback elsewhere. `pixmap.rs`: `walk_kernel_map_runs`, `precision` in `BilateralRgbParams`/`BilateralImageParams`,
  `Window` shared with the new module. `pipeline.rs`: `Pipeline::set_bilateral` (part of `smoothing_key`);
  `process/spp.rs` sets it from `SppEngine::bilateral`; `stages.rs`: `ReferenceTiles` renamed `ProcessorTiles`.
- graineo, 1.9.0: `float_front/propagate.rs` – `clean_saturation` and `feathered_mask` skip rows without camera
  marks / clipped pixels (same values; test `sparse_feathered_mask_matches_the_full_passes`). `float_front.rs` –
  `Despeckle::detect_four`: the native despeckle detection for four columns in NEON lanes (aarch64), same comparisons
  (`despeckle_rows_match_the_predicate`, `check.sh`).
- graineo, 1.9.0: the highlight hook is a parameter instead of a process-wide registration: `set_highlight_hook`
  removed; `merrill_prepare_float_with` takes `Option<HighlightHook>` and returns the hook's result in
  `MerrillPreparedFloat::highlight` (`HighlightCapture`, `HighlightWeight`); `restore_own` takes the hook and returns
  `(HighlightStats, HighlightCapture)`. `spp_source` / `Reader::spp_source` take the hook, `SppSource::highlight`
  returns its result, `SppRequest::highlight` serves a preparation computed without a kept source. The full SPP render
  (`spp::render`, `render_monochrome`) and the DNG trace run without the hook (x3fuse-core's own steps).
- graineo, 1.9.0: `X3F_SPP_TEST` removed; the noise parameter overrides are `SppRequest::test_overrides`
  (`spp::apply_test_overrides`, same keys).
- graineo, 1.9.0: new crate `crates/x3f-base` (Apache-2.0, same licence as the code it was taken from): `Control`,
  `Error`, `Result` (from `x3f-sys/src/control.rs`) and the denoise option types `DenoiseAlgorithm`, `NlmOptions`,
  `DenoiseOptions`, `DenoiseBackend` (from `x3f-sys/src/denoise.rs`), unchanged except that the `Control` fields and
  `Control::window` are public (hidden from the docs) so `x3f-sys` can still read them. `x3f-sys` re-exports
  everything under the old paths (`control.rs`, `denoise.rs`). Purely structural, results bit-identical.
- graineo, 1.9.0: new crate `crates/x3f-spp-denoise` (Apache-2.0): the former `x3f-sys/src/spp_denoise.rs` and
  `spp_denoise/*` moved unchanged in substance (`pub(crate)` → `pub`, paths adjusted, feature `spp-gpu` → `gpu`);
  `x3f-sys` uses it under its old module name (`pub(crate) use x3f_spp_denoise as spp_denoise`). Moved along as
  explicit public building blocks: `ColorDq` (from `merrill.rs`, re-exported there; the test checks the table length
  instead of the private mask), `TILE_GRID`/`TILE_HALO` (from `process/spp/stages.rs` to `tiling.rs`). Moved into
  `x3f-base`: `merrill_new`, `spp_switches`, `adapter_pick`, `gpu_error_count`, the lost-device flag
  (`GPU_DEVICE_LOST`, `gpu_device_lost`, formerly in `process.rs`), the test fixtures and `fnv1a_f32` (formerly in
  `lib.rs`/`float_front.rs`); `x3f-sys` re-exports them under the old paths. Results bit-identical.
- graineo, 1.9.0: `process/spp.rs` imports its building blocks explicitly instead of `use super::*` (nine helpers
  of `process.rs`, the bindgen types/CAMF accessors from the crate root; test-only names in the test modules).
  `denoise/gpu.rs` sets `x3f_base::GPU_DEVICE_LOST` directly. No behaviour change.
- graineo, 1.9.0: `scene.rs` – `prepare_scene_linear_with_raw`: `prepare_scene_linear` with a callback that gets the
  reader with its decoded RAW section before the preparation (single-frame files), so the application reads the
  stored values from the same decode instead of opening and decoding the file again. `prepare_scene_linear` calls it
  with an empty callback; results bit-identical.
- graineo, 1.9.0: new crate `crates/x3f-spp` (Apache-2.0): the Merrill SPP render, formerly
  `x3f-sys/src/process/spp.rs` with `spp/stages.rs` and its tests (now `x3f-spp/src/render.rs`, `render/*`), plus
  `SppRequest`, `spp_base` and `spp_source` (from `process.rs`, now `x3f-spp/src/lib.rs`). The switch of the SPP
  conversion moved out of `x3f-sys`'s `get_image_impl`: `x3f_spp::get_image_controlled` does the same checks in the
  same order (default denoise options, no RGB chroma LUT, `validate_mode`, colour mode) and renders; `x3f-core`
  (`image.rs`, the one conversion every output path uses) calls it when `spp_denoise` is set. `x3f-sys` rejects
  `spp_denoise` requests. The building blocks the render needs are public in `x3f-sys` under `x3f_sys::spp_blocks`
  (`merrill_prepare_float(_with)`, `MerrillPreparedFloat`, `merrill_exif`, `merrill_request_gain`,
  `merrill_gain_parts`, `color_mode_base_calibration`, the render tables, `camf_find_by_name`, `Fits`, …).
  `cr_offset/moments.rs` test: x3fuse-core's own despeckle strength instead of the SPP-calibrated one. Purely
  structural, results bit-identical (`check.sh`, spphash).

## Web version after the crate split of 1.9.0 (December 2026)

- graineo, web version (merge of 1.9.0 into the web branch): `wasm_fma` moved from `x3f-sys/src/wasm_fma.rs` to
  `x3f-base/src/wasm_fma.rs` (the crate under all SPP crates); `x3f-sys` and `x3f-spp-denoise` re-export it as
  `crate::wasm_fma`, `x3f-spp` uses `x3f_sys::wasm_fma`. The `mul_add` calls that 1.9.0 added on the Merrill path
  (`cr_offset.rs`, `cr_offset/moments.rs`, `x3f-spp-denoise/src/color_dq.rs`, the scalar path of `bilateral_simd.rs`)
  go through their group as well. Natively `mul_add` itself: bit-identical.
- graineo, web version: `x3f-spp-denoise/build.rs` and `x3f-spp/build.rs` set `cfg(x3f_rayon)` with the rule of
  `x3f-sys/build.rs` (natively always): the rayon loops that moved into these crates (`tiling.rs`, `residual.rs`,
  `render.rs`) carry that cfg, without the build scripts they would have run sequentially. `x3f-spp-denoise/build.rs`
  also sets `cfg(x3f_web_simd)` (wasm32 + simd128 + `graineo_wasm_fast_fma`, never natively).
- graineo, web version: `web_simd` moved to `x3f-spp-denoise/src/web_simd/` (only `bilateral.rs`; `pixmap::Window` and
  its fields are `pub(crate)` again, `Window::filter` picks the SIMD form with the `relaxed-simd` target feature).
  The web SIMD form of the chroma offset fits (`web_simd/cr_offset.rs`) was dropped: 1.9.0 rebuilt `cr_offset.rs`
  (`Fits`, `reference_fits`, `moments`), the old split it plugged into is gone. Open: port it or use the moments path.
- 2026-12-07, `x3f-entropy` (`lib.rs`, `lanes.rs`): wide lookup for the TRUE decoders. Besides the narrow prefix
  lookup (8 bits, or the table width), every 13-bit window whose prefix code and difference bits fit in 13 bits
  maps directly to (bits used, difference); other windows take the narrow lookup as before. Built from the narrow
  lookup, so results are bit-identical (`check.sh`, decode fingerprints). Idea: single-lookup TRUE decoding as
  described in the Foveon Lab release notes (v0.4.118, MIT); no code taken.
- graineo, 1.9.0: `x3f-spp-denoise/src/prof.rs` timing report printed in English.
- graineo, 1.9.0 (GPU step 6): the Merrill tile noise reduction on the host's graphics device. New
  `x3f-base/src/shared_device.rs` (`set_shared_device`, `SharedDevice`, re-exported by `x3f-sys`/`x3f-core`): the
  host installs its device; `x3f-spp-denoise/src/gpu.rs` `Context::new` then compiles its pipelines on it
  (`Context::on_device`, validation scopes instead of the own error/loss callbacks, which stay the host's) and
  otherwise opens its own device as before (`Context::own`). New in `gpu.rs`: `CardImage`/`upload_prepared` (the
  prepared sensor image kept on the card, once per photo), `denoise_kept` (noise reduction from it, copied on the
  card into the image buffer; returns only the active area, cropped by a small kernel `CROP_SHADER`, and on the
  host's device leaves the counts there, `Cropped::card`, three such buffers reused in turn), `denoise_image` and
  `denoise_kept` share one body (`run` with `Input`/`Output`); the image buffer gains `COPY_DST`. `x3f-spp`:
  `SppSource` keeps its card copy (`on_card`, `card_bytes`); `TileDenoiser::denoise_source` (GPU stage only;
  `X3F_SPP_KEPT_CARD=0` switches it off for comparisons) lets `render::working` skip the processor copy of a kept
  preparation; `SppWorking::resident` (`ResidentBase`) carries the counts on the card to the host. Same kernels,
  same order: results bit-identical with the previous GPU way (`graineo-dev sppgpu` with `GRAINEO_SPP_AGAINST`);
  the reference way is unchanged (`check.sh`).

- graineo (GPU-Umbau 6b): `x3f-spp-denoise/src/gpu.rs` – the whole-image readback buffer of the tile noise reduction is created on the first job that returns the whole image (`Buffers::readback` is a `OnceLock`); the resident way (cropped output on the card) never allocates it. Results unchanged (bit-identical).
- graineo, 1.9.0 (GPU step 7b): the NLM/BM3D noise reduction of the preparation (`x3f-sys/src/denoise/gpu.rs`) on
  the host's graphics device when it shares one (`x3f_base::shared_device`): `Gpu::new` builds its pipelines and
  buffers there (`Gpu::on_device`, setup checked in a validation scope; the host keeps its error and loss callbacks)
  and opens its own device as before otherwise. On the host's device a tile fails when the host's GPU error count
  (`x3f_base::gpu_error_count`) moved during it, so the processor computes instead. Same kernels: results unchanged.

- graineo (GPU-Umbau 6c): the last stages of the Merrill preparation of the fast way on the card. New
  `x3f-spp-denoise/src/gpu/prepare.rs` + `prepare.wgsl` (`PrepareJob`: upload after the highlight reconstruction,
  speckle detection with the native comparisons, replacement of groups of touching speckles in raster order, row sums
  of the moment fits in f32, subtraction of the row offsets, readback; kernels built in a validation scope and with the
  warm-up in `adapter()`, readback buffer kept until `release()`). New `x3f-sys/src/prepare_card.rs` (host side:
  sorting and grouping the marks, fallback to the processor where the card cannot). `cr_offset`: geometry checks
  factored out (`validate`), `Fits::Card`, `CardFits` (plan of the patches, fits from row sums); `moments`: `fit_patch`
  split into the sums and `fit_from_sums` (same arithmetic), `Plan`. `float_front::Despeckle`: `thresholds`,
  `is_native`, `scan_area`. `MerrillPreparedFloat::card` (`PreparedCard`), taken over by `SppSource`. `x3f-base`:
  switch `X3F_SPP_PREPARE_CARD=0` (comparison). Not bit-identical with the processor stages (the card divides and fuses
  differently): same marks, replaced values within 0.0005 counts, same offset decisions; the reference way is unchanged.

- graineo, 1.9.0 (shared queue, waiting and cancelling): `x3f-spp-denoise/src/gpu.rs`, `gpu/prepare.rs` – mappings
  waited until the device's queue was empty (`PollType::Wait` without a submission index until `is_queue_empty`); on
  the host's shared device other paths keep that queue busy, so the tile noise reduction waited behind all of them. Now
  `map_cancellable` waits for the mapping's own callback in steps of 2 ms (checking the cancel flag and the job's
  error state between them) and aborts a pending mapping on a cancel or failure. The tile batches keep at most two
  submits in flight (`BATCHES_IN_FLIGHT`, `wait_submission`): a cancelled job stops after them instead of leaving the
  whole photo queued. `unmap_if_requested`: after a cancelled readback the second readback buffer was unmapped
  without ever being mapped – a validation error that the host counted as a GPU error, so the next photo's job fell
  back to the processor. Same kernels and order: results unchanged.

- graineo, 1.9.0 (the host's turn for the card and its memory book): new `x3f-base/src/gpu_host.rs`
  (`set_gpu_host`, `GpuHost { turn, book }`, re-exported by `x3f-sys` and `x3f-core`). The callers of the GPU jobs take
  the host's turn **before** the job locks its own context, fixed lock order: host turn, then the crate's mutex
  (`x3f-spp/src/render/stages.rs`: `GpuTiles::denoise` and `denoise_source`, the latter also before the kept
  preparation's lock; `x3f-sys/src/prepare_card.rs`: `run`; `x3f-sys/src/denoise/gpu.rs`: `with_gpu`). Without the
  turn (the host's patience ran out) the job computes on the processor as after a GPU failure. A job does not give
  the card away midway (it holds its context's mutex for the whole job). Buffers kept on the card book their bytes in
  the host's book for as long as they live (`x3f-spp-denoise/src/gpu.rs`: `Buffers`, `PreBuffers`, the whole-image
  readback, the crop readbacks, `CardImage` as resident; `gpu/prepare.rs`: `READBACK`); results handed to the host
  (`Cropped::card`) are booked by the host. `x3f-base/src/shared_device.rs`: `installed`, `NO_HOST_DEVICE`: a host that
  installed its device but has none right now (no card, card switched off) no longer gets an own device of the noise
  reductions (`Context::new` in `x3f-spp-denoise/src/gpu.rs`, `Gpu::new` in `x3f-sys/src/denoise/gpu.rs`); such a
  refusal is not cached (`Context::get`, `with_gpu`). Without a host nothing changes. Same kernels and order: results
  unchanged.

- graineo, 1.9.1 (card memory with one clearing owner): `x3f-base/src/gpu_host.rs` – third hook `GpuHost::keep_result`
  (does the host read the noise reduction's result on the card?), re-exported unchanged. `x3f-spp-denoise/src/gpu.rs`:
  `read_crop` leaves the result on the card (`Cropped::card`, the three buffers used in turn) only for such a host;
  otherwise it crops the active area into the tile store, which holds nothing of the job after the blending (no
  buffer of its own; before, three results of ≈ 177 MB each stayed on the card unread and unbooked). `Context::used` (start of the newest job), `cached` (bytes of the cached work,
  prefilter and readback buffers and when they were used), `release_if_idle` (frees them unless a job runs,
  never waits), `results_on_card` (tests); `release` shares `drop_cached`. `x3f-sys/src/process.rs`: `spp_gpu_cached`,
  `spp_gpu_release_if_idle`, `spp_gpu_results_on_card`, re-exported by `x3f-sys` and `x3f-core`.
  `x3f-spp/src/render.rs`: `SppSource::release_card` (gives the preparation's copy on the card back; the next noise
  reduction uploads it again) and `card_bytes` returns `None` while a job uses it instead of waiting. Same kernels and
  order, the crop copies the same values: results unchanged.

- graineo, 1.9.1 (a part of the Merrill base on its own): `SppRequest::only` (x, y, width, height of the working
  image; `None` everywhere before). With it the processor tile noise reduction (`render.rs`: `denoise_image`, new last
  parameter `only` in image coordinates, passed through `working` and `stages::TileImage::only`) leaves out every tile
  whose blend reach (`TileLayout::influence`, new in `x3f-spp-denoise/src/tiling.rs`: core plus `blend_reach` = seam
  width + 1, test `blend_reach_bounds_the_tiles_read`) does not touch the part; everything else – preparation,
  prefilter, blend, sharpening, the order of the tiles – is unchanged, so the part equals the same part of the whole
  result bit for bit (graineo test `develop/tests/base_window.rs`) and the whole computation (`only = None`) is
  unchanged (`scripts/check.sh`). Values outside the part are unspecified. The card computes the whole image as before.

- graineo, 1.9.1 (a lost card is replaced): `x3f-base/src/shared_device.rs` – `SharedDevice::generation` (changes when
  the host opens a new device after a loss) and `generation()`. `x3f-spp-denoise/src/gpu.rs` (`Context::get`) and
  `x3f-sys/src/denoise/gpu.rs` (`GPU`) build their cached context again when the generation of the host's device
  changed, instead of using the replaced device for the rest of the session. Kernels, order and results unchanged.

- graineo, 10.12.2026 (wgpu 30 → 31): `crates/x3f-base`, `crates/x3f-sys`, `crates/x3f-spp-denoise` `Cargo.toml`: wgpu 31
  (the version of the rest of graineo). `x3f-spp-denoise/src/gpu.rs`: `Queue::submit` returns no index when the
  submission never reached the driver; the tile loop then ends with a GPU error (the host computes on the processor)
  instead of waiting for an index nothing would signal. Kernels, order and results unchanged.

- graineo, 1.9.2 (repaired pixels are no colour evidence): `x3f-sys/src/float_front.rs` – `HighlightInput::repaired`
  (pixels the camera's defect lists replace, `None` without the repair). `process.rs` marks them only when a highlight
  hook is set: the records of the primary, JPEG and detected lists with a channel mask, and the points of the packed
  clusters (`float_front/repair.rs`: `cluster_points`, the plan of `fill_bad_pixel_clusters` without touching the
  image). `propagate.rs`: `restore_own` hands the mask to the hook. Nothing else reads it: the reference path and its
  results are unchanged (`scripts/check.sh`).

- graineo, 12.12.2026 (binding limit of the kept image): `x3f-spp-denoise/src/gpu.rs` – `upload_prepared` also refuses
  an image larger than `max_storage_buffer_binding_size`, because the preparation and the cropping bind it whole. Before,
  only `max_buffer_size` was checked; on software renderers (lavapipe: 128 MiB bindings) a Merrill image raised
  "BindGroup … is invalid" and the job fell to the processor through GPU errors. Now the preparation runs on the
  processor without an error; devices with larger bindings (Metal) are unchanged.

- graineo, 21.12.2026 (banding slider wired): `x3f-spp-denoise/src/params.rs` – `NoiseSliders::banding` (0…1 in quarters,
  0.5 = middle), `NoiseParams::banding` (step 0…4), `BANDING_FILTER_SIZE` = {15, 21, 27, 33, 39} and
  `NoiseParams::banding_scale` = ISO factor × {0.625, 0.5, 0.375, 0.25, 0.125} (the column noise scale; before fixed to the
  middle values 27 / 0.375). `pipeline.rs` and `gpu.rs` take the window of the column offset matching from the step;
  `gpu.wgsl` – the row tile of `dbilateral` holds a border of 20 (was 16, so that the window 39 fits). `x3f-spp/src/render.rs`
  (`mono_working`) – the monochrome path takes window, scale and threshold index from the step. Middle position bit-identical
  (`scripts/check.sh`); card against processor: `develop/tests/merrill_gpu_equivalence.rs` (banding 0 and 1).

- graineo, 27.12.2026 (second highlight reconstruction removed): `x3f-sys/src/float_front/opposed.rs` and the part `highlights`
  of the test switch `GRAINEO_MERRILL_NEW` (`x3f-base/src/merrill_new.rs`, `x3f-sys/src/process.rs`) are gone; the host's
  highlight hook replaces them. `restore_own` and its results are unchanged (`scripts/check.sh`).

- graineo, 28.12.2026 (every clip mark for the highlight hook): `x3f-sys/src/float_front/propagate.rs` – `restore_own` runs
  the hook before `clean_saturation`; `HighlightInput::clipped` holds every mark of the camera, isolated ones included
  (a glint of one pixel is clipped, too; without its mark the cut value stayed as if it had been measured). Without a hook,
  or when it returns `None`, the own steps and their results are unchanged (`scripts/check.sh`).

- graineo, 30.12.2026 (black and too bright Merrill photos under Direct3D): `x3f-spp-denoise/src/gpu.wgsl` – no unsigned
  loops from `c - r` to `c + r` any more (`osf_ratio`, `apply_common` written out, `mm_h`, `mm_v` counted from 0): a
  Radeon R9 M370X under Direct3D 12 skipped them without an error. Same operations in the same order; Metal is
  bit-identical. `gpu.rs` – `plausible`: a result whose brightness has nothing to do with that of its input is refused
  and the processor computes. `x3f-base/src/error_scope.rs` (new): error scopes that also catch internal errors (a
  failed shader translation), used by every card path of the package.
