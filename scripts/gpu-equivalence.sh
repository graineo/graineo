#!/usr/bin/env bash
# Runs the GPU-vs-processor equivalence tests (every GpuStage: look chain 16 bit and wide, Sigma output, geometry,
# analysis, denoise, Quattro, Classic, rawdev Bayer/X-Trans incl. false colour, masks) on ONE chosen backend and
# writes a summary. Meant to run once before every release on a second backend (lavapipe on a Mac, DX12/Vulkan on
# Windows), where fma, rounding and shader-translation differences show up that Metal hides.
#
# Usage: scripts/gpu-equivalence.sh metal|lavapipe|vulkan|dx12 [extra cargo test args]
#
# TOPIQ-IAA on the card (library, aesthetic::topiq_gpu): GRAINEO_TOPIQ_NET=<topiq-iaa.safetensors> (the converted network
#   of the module), optional GRAINEO_TOPIQ_PHOTOS=<dir of person-free photos, at least 50>; without the network the test
#   is listed as skipped (no GPU skip).
# OneFormer scene classes on the card (library, oneformer_gpu): GRAINEO_TEST_ONEFORMER=<oneformer-ade20k-swin-tiny
#   .safetensors or the downloaded pytorch_model.bin>, optional GRAINEO_TEST_SCENE_PHOTOS=<dir of person-free photos>
#   (else a synthetic scene); without the network the test is listed as skipped (no GPU skip).
# Depth network on the card (segment, tests/depth_gpu_equivalence.rs): GRAINEO_TEST_DEPTH=<module folder "depth" with model.onnx>,
#   GRAINEO_TEST_DEPTH_PHOTOS=<dir of person-free PNG copies>; without them the test is listed as skipped (no GPU skip).
# Film grain without a film on the card (develop, free_grain_gpu.rs, part of the develop run, no data needed beyond the film
#   profiles of the build): free_grain::tests::card_equals_processor (by itself: full, crop, preview; size classes and one
#   size) and the "film grain" cases of look_chain_tests (whole look chain, 16 bit and wide); gpu_discard_grain (Metal only).
# Network block on the card (nn_gpu, tests/kernels.rs: every kernel against a processor reference, part of the main
#   run; needs no data).
# Neural denoising on the card (rawdev, tests/ai_denoise_gpu_equivalence.rs, part of the rawdev run):
#   GRAINEO_AI_DENOISE_NET=<model_linear.onnx> (module ai-denoise), optional GRAINEO_TEST_AI_PHOTOS=<raw>:<raw>… (person-free
#   RAWs, full resolution) and GRAINEO_TEST_AI_OUT=<dir> (100 % crops for the eye); without the network the test is
#   listed as skipped (no GPU skip).
# Focus stack on the card (focus, card_tests.rs: synthetic stacks, needs no data): every scene and method, large turned
#   frame, strips, small bindings, dropped work (Metal only), lost card, no room; aligning: sums, places, failures.
# Photos (optional, tests that need them fail as "skipped" without them):
#   GRAINEO_EQ_PHOTOS=<dir>   X3F → Merrill photos (SDQ_*/SDQH_*/DP?Q* → Quattro photos), *.png (16-bit developed bases) → look photos, first .RAF → GRAINEO_TEST_RAF
#   or set GRAINEO_TEST_LOOK_PHOTOS / GRAINEO_TEST_MERRILL_PHOTOS / GRAINEO_TEST_QUATTRO_PHOTOS / GRAINEO_TEST_RAF yourself.
# Build: CARGO_TARGET_DIR is honoured; set CARGO_PROFILE_RELEASE_* for a fast profile. CARGO_WRAPPER (e.g. a build
# lock script) is put in front of cargo when set. Output: $EQ_OUT (default: <tmp>/gpu-equivalence-<backend>).
#
# Windows (not tested yet), from Git Bash:  scripts/gpu-equivalence.sh dx12   (or vulkan)
# PowerShell equivalent:
#   $env:WGPU_BACKEND="dx12"; $env:GRAINEO_GPU_EQUIVALENCE="dx12"; $env:GRAINEO_DATA_DIR="$env:TEMP\graineo-eq";
#   cargo test --release -p pools -p photo_minify -p nn_gpu -p develop -p rawdev -p masks --features develop/spp-gpu -- --nocapture --test-threads=1 2>&1 | Tee-Object eq.log
#   then check eq.log: one "gpu-equivalence adapter:" line, no "FAILED", no "skipped".
set -u -o pipefail

backend="${1:-}"; shift || true
case "$backend" in
  metal)    wgpu=metal;  want=metal ;;
  lavapipe) wgpu=vulkan; want=vulkan; software=1 ;;
  vulkan)   wgpu=vulkan; want=vulkan ;;
  dx12)     wgpu=dx12;   want=dx12 ;;
  *) echo "usage: $0 metal|lavapipe|vulkan|dx12 [cargo test args]" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "$0")/.." && pwd)"
out="${EQ_OUT:-${TMPDIR:-/tmp}/gpu-equivalence-$backend}"
mkdir -p "$out/data"
log="$out/test.log"; summary="$out/summary.txt"

# the Merrill noise reduction on the card (develop's `spp-gpu`, as the app builds it): without it its equivalence
# test has nothing to compare and counts as skipped
features=(--features develop/spp-gpu)
export WGPU_BACKEND="$wgpu" GRAINEO_GPU_EQUIVALENCE="$want"
export GRAINEO_DATA_DIR="$out/data" GRAINEO_LIBRARY_SIDECARS=0 GRAINEO_LIBRARY_NO_SYNC=1
if [ "${software:-0}" = 1 ]; then
  [ "$(uname)" = Darwin ] || { echo "lavapipe: only set up for macOS here; use 'vulkan' with VK_DRIVER_FILES" >&2; exit 2; }
  brew_prefix="$(brew --prefix 2>/dev/null || echo /opt/homebrew)"
  icd="$(ls "$brew_prefix"/share/vulkan/icd.d/lvp_icd.*.json 2>/dev/null | head -1)"
  [ -n "$icd" ] || { echo "lavapipe not found: brew install mesa vulkan-loader" >&2; exit 2; }
  export VK_DRIVER_FILES="$icd" DYLD_FALLBACK_LIBRARY_PATH="$brew_prefix/lib" GRAINEO_GPU_ALLOW_SOFTWARE=1
  features+=(--features pools/vulkan-portability)
elif [ "$wgpu" = vulkan ] && [ "$(uname)" = Darwin ]; then
  features+=(--features pools/vulkan-portability)
fi

# a photo variable is only set when a matching file exists: an empty value would make the tests fail instead of
# skipping themselves; variables set by the caller win
set_photos() { # <variable> <colon-separated paths>
  [ -n "$2" ] && [ -z "${!1:-}" ] && export "$1=$2"
  return 0
}
if [ -n "${GRAINEO_EQ_PHOTOS:-}" ]; then
  all_x3f=$(ls "$GRAINEO_EQ_PHOTOS"/*.[xX]3[fF] 2>/dev/null)
  # Quattro files (sd Quattro SDQ_*, SDQH_*, dp Quattro DP?Q*) go to the Quattro tests, the rest to the Merrill tests
  quattro=$(printf '%s\n' "$all_x3f" | grep -E '/(SDQH?_|DP[0-3]Q)[^/]*$' | paste -sd: -)
  x3f=$(printf '%s\n' "$all_x3f" | grep -vE '/(SDQH?_|DP[0-3]Q)[^/]*$' | grep . | paste -sd: -)
  png=$(ls "$GRAINEO_EQ_PHOTOS"/*.png 2>/dev/null | paste -sd: -)   # look tests take developed 16-bit PNGs
  raf=$(ls "$GRAINEO_EQ_PHOTOS"/*.[rR][aA][fF] 2>/dev/null | head -1)
  set_photos GRAINEO_TEST_MERRILL_PHOTOS "$x3f"
  set_photos GRAINEO_TEST_MERRILL_FILE "${x3f%%:*}"
  set_photos GRAINEO_TEST_QUATTRO_PHOTOS "$quattro"
  set_photos GRAINEO_TEST_LOOK_PHOTOS "$png"
  set_photos GRAINEO_TEST_RAF "$raf"
fi

echo "backend $backend (WGPU_BACKEND=$wgpu), log $log"
start=$(date +%s)
cd "$root"
args=(--release -j "${JOBS:-4}" --no-fail-fast -p pools -p photo_minify -p nn_gpu -p develop -p rawdev -p masks ${features[@]+"${features[@]}"} "$@")
# build through the wrapper, run without it: a wrapper that is a shell script passes through /bin/bash, and macOS
# strips DYLD_* from protected binaries, so the test programs would not find the Vulkan loader
${CARGO_WRAPPER:-} cargo test "${args[@]}" --no-run >"$out/build.log" 2>&1 || { tail -30 "$out/build.log"; echo "build failed" >&2; exit 1; }
cargo test "${args[@]}" -- --nocapture --test-threads="${TEST_THREADS:-2}" >"$log" 2>&1
status=$?
# TOPIQ and OneFormer on the card (test programs of the library; the whole library test suite is not GPU work)
topiq=(--release -j "${JOBS:-4}" -p library --test topiq_gpu_equivalence --test oneformer_gpu_equivalence)
case " ${features[*]} " in *" pools/vulkan-portability "*) topiq+=(--features pools/vulkan-portability) ;; esac
${CARGO_WRAPPER:-} cargo test "${topiq[@]}" --no-run >>"$out/build.log" 2>&1 || { tail -30 "$out/build.log"; echo "build failed" >&2; exit 1; }
cargo test "${topiq[@]}" -- --nocapture --test-threads=1 >>"$log" 2>&1 || status=1
# depth network on the card (segment): Spearman, rank and raw differences against tract
depth=(--release -j "${JOBS:-4}" -p segment --test depth_gpu_equivalence)
case " ${features[*]} " in *" pools/vulkan-portability "*) depth+=(--features pools/vulkan-portability) ;; esac
${CARGO_WRAPPER:-} cargo test "${depth[@]}" --no-run >>"$out/build.log" 2>&1 || { tail -30 "$out/build.log"; echo "build failed" >&2; exit 1; }
cargo test "${depth[@]}" -- --nocapture --test-threads=1 >>"$log" 2>&1 || status=1
# focus stack (focus), aligning and merging: only the tests of the card, the others measure picture quality
focus=(--release -j "${JOBS:-4}" -p focus --lib)
case " ${features[*]} " in *" pools/vulkan-portability "*) focus+=(--features pools/vulkan-portability) ;; esac
${CARGO_WRAPPER:-} cargo test "${focus[@]}" --no-run >>"$out/build.log" 2>&1 || { tail -30 "$out/build.log"; echo "build failed" >&2; exit 1; }
cargo test "${focus[@]}" -- card_tests --nocapture --test-threads=1 >>"$log" 2>&1 || status=1
secs=$(( $(date +%s) - start ))

adapters=$(grep -h '^gpu-equivalence adapter:' "$log" | sort -u)
passed=$(grep -E '^test .* \.\.\. ok$' -c "$log")
failed=$(grep -E '^test .* \.\.\. FAILED$' "$log" | sed 's/^test //;s/ \.\.\. FAILED$//')
# skips of GPU tests are errors; other photo tests that lack their sample files are only listed
skip_all=$(grep -iE 'skipped' "$log" | grep -vE '^test .* \.\.\. ok$' | sort | uniq -c)
# (the processor-only Merrill comparison skips itself while `spp-gpu` is on: not a GPU test)
processor_only='feature spp-gpu on'
skipped=$(printf '%s\n' "$skip_all" | grep -v "$processor_only" | grep -iE 'graphics card|gpu|card|LOOK_PHOTOS|MERRILL_PHOTOS|QUATTRO_PHOTOS|TEST_RAF' || true)
other_skips=$(printf '%s\n' "$skip_all" | grep -v "$processor_only" | grep -viE 'graphics card|gpu|card|LOOK_PHOTOS|MERRILL_PHOTOS|QUATTRO_PHOTOS|TEST_RAF' | grep . || true)
other_skips=$(printf '%s\n%s\n' "$other_skips" "$(printf '%s\n' "$skip_all" | grep "$processor_only" || true)" | grep . || true)
# tests that do not apply to this device (e.g. Merrill card way on 128 MiB bindings): listed, not errors
not_applicable=$(grep -h 'not applicable' "$log" | sort | uniq -c || true)
nfail=$(printf '%s' "$failed" | grep -c . || true)
nskip=$(printf '%s' "$skipped" | grep -c . || true)
{
  echo "gpu equivalence  backend=$backend  $(date '+%Y-%m-%d %H:%M')  ${secs}s  cargo exit $status"
  echo "adapter(s):"; echo "${adapters:-  NONE}"
  echo "passed: $passed  failed: $nfail  skip messages: $nskip"
  [ -n "$failed" ] && { echo "--- failed"; echo "$failed"; }
  [ -n "$skipped" ] && { echo "--- skipped GPU tests (counted as errors)"; echo "$skipped"; }
  [ -n "$not_applicable" ] && { echo "--- not applicable on this device (info only)"; echo "$not_applicable"; }
  [ -n "$other_skips" ] && { echo "--- other tests without sample files (not GPU, info only)"; echo "$other_skips"; }
} | tee "$summary"

[ -n "$adapters" ] || { echo "ERROR: no device was opened on $backend" >&2; exit 1; }
[ "${software:-0}" = 0 ] || printf '%s' "$adapters" | grep -q 'type Cpu' || { echo "ERROR: lavapipe asked, but the adapter is not the software renderer" >&2; exit 1; }
[ "$(printf '%s\n' "$adapters" | wc -l)" -eq 1 ] || { echo "ERROR: more than one adapter" >&2; exit 1; }
[ "$status" -eq 0 ] && [ "$nfail" -eq 0 ] && [ "$nskip" -eq 0 ] && { echo "EQUIVALENCE PASSED"; exit 0; }
echo "EQUIVALENCE FAILED (see $summary)"; exit 1
