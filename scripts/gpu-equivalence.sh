#!/usr/bin/env bash
# Runs the GPU-vs-processor equivalence tests (every GpuStage: look chain 16 bit and wide, Sigma output, geometry,
# analysis, denoise, Quattro, Classic, rawdev Bayer/X-Trans incl. false colour, masks) on ONE chosen backend and
# writes a summary. Meant to run once before every release on a second backend (lavapipe on a Mac, DX12/Vulkan on
# Windows), where fma, rounding and shader-translation differences show up that Metal hides.
#
# Usage: scripts/gpu-equivalence.sh metal|lavapipe|vulkan|dx12 [extra cargo test args]
#
# Photos (optional, tests that need them fail as "skipped" without them):
#   GRAINEO_EQ_PHOTOS=<dir>   X3F → Merrill photos, *.png (16-bit developed bases) → look photos, first .RAF → GRAINEO_TEST_RAF
#   or set GRAINEO_TEST_LOOK_PHOTOS / GRAINEO_TEST_MERRILL_PHOTOS / GRAINEO_TEST_QUATTRO_PHOTOS / GRAINEO_TEST_RAF yourself.
# Build: CARGO_TARGET_DIR is honoured; set CARGO_PROFILE_RELEASE_* for a fast profile. CARGO_WRAPPER (e.g. a build
# lock script) is put in front of cargo when set. Output: $EQ_OUT (default: <tmp>/gpu-equivalence-<backend>).
#
# Windows (not tested yet), from Git Bash:  scripts/gpu-equivalence.sh dx12   (or vulkan)
# PowerShell equivalent:
#   $env:WGPU_BACKEND="dx12"; $env:GRAINEO_GPU_EQUIVALENCE="dx12"; $env:GRAINEO_DATA_DIR="$env:TEMP\graineo-eq";
#   cargo test --release -p pools -p develop -p rawdev -p masks --features develop/spp-gpu -- --nocapture --test-threads=1 2>&1 | Tee-Object eq.log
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

if [ -n "${GRAINEO_EQ_PHOTOS:-}" ]; then
  x3f=$(ls "$GRAINEO_EQ_PHOTOS"/*.[xX]3[fF] 2>/dev/null | paste -sd: -)
  png=$(ls "$GRAINEO_EQ_PHOTOS"/*.png 2>/dev/null | paste -sd: -)   # look tests take developed 16-bit PNGs
  raf=$(ls "$GRAINEO_EQ_PHOTOS"/*.[rR][aA][fF] 2>/dev/null | head -1)
  : "${GRAINEO_TEST_MERRILL_PHOTOS:=$x3f}" "${GRAINEO_TEST_LOOK_PHOTOS:=$png}" "${GRAINEO_TEST_RAF:=$raf}" "${GRAINEO_TEST_MERRILL_FILE:=${x3f%%:*}}"
  export GRAINEO_TEST_MERRILL_PHOTOS GRAINEO_TEST_LOOK_PHOTOS GRAINEO_TEST_RAF GRAINEO_TEST_MERRILL_FILE
fi

echo "backend $backend (WGPU_BACKEND=$wgpu), log $log"
start=$(date +%s)
cd "$root"
args=(--release -j "${JOBS:-4}" --no-fail-fast -p pools -p develop -p rawdev -p masks ${features[@]+"${features[@]}"} "$@")
# build through the wrapper, run without it: a wrapper that is a shell script passes through /bin/bash, and macOS
# strips DYLD_* from protected binaries, so the test programs would not find the Vulkan loader
${CARGO_WRAPPER:-} cargo test "${args[@]}" --no-run >"$out/build.log" 2>&1 || { tail -30 "$out/build.log"; echo "build failed" >&2; exit 1; }
cargo test "${args[@]}" -- --nocapture --test-threads="${TEST_THREADS:-2}" >"$log" 2>&1
status=$?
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
nfail=$(printf '%s' "$failed" | grep -c . || true)
nskip=$(printf '%s' "$skipped" | grep -c . || true)
{
  echo "gpu equivalence  backend=$backend  $(date '+%Y-%m-%d %H:%M')  ${secs}s  cargo exit $status"
  echo "adapter(s):"; echo "${adapters:-  NONE}"
  echo "passed: $passed  failed: $nfail  skip messages: $nskip"
  [ -n "$failed" ] && { echo "--- failed"; echo "$failed"; }
  [ -n "$skipped" ] && { echo "--- skipped GPU tests (counted as errors)"; echo "$skipped"; }
  [ -n "$other_skips" ] && { echo "--- other tests without sample files (not GPU, info only)"; echo "$other_skips"; }
} | tee "$summary"

[ -n "$adapters" ] || { echo "ERROR: no device was opened on $backend" >&2; exit 1; }
[ "${software:-0}" = 0 ] || printf '%s' "$adapters" | grep -q 'type Cpu' || { echo "ERROR: lavapipe asked, but the adapter is not the software renderer" >&2; exit 1; }
[ "$(printf '%s\n' "$adapters" | wc -l)" -eq 1 ] || { echo "ERROR: more than one adapter" >&2; exit 1; }
[ "$status" -eq 0 ] && [ "$nfail" -eq 0 ] && [ "$nskip" -eq 0 ] && { echo "EQUIVALENCE PASSED"; exit 0; }
echo "EQUIVALENCE FAILED (see $summary)"; exit 1
