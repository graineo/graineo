#!/bin/bash
# Builds the two WebAssembly packages of the web version (wasm32-wasip1-threads) and copies them next to the page in
# ../web, plus optionally the native web-probe for comparison:
#   web-probe-relaxed.wasm  simd128 + relaxed-simd (Chrome/Edge ≥ 114, Firefox; the page picks it when the engine
#                           validates a tiny relaxed-simd module)
#   web-probe-simd.wasm     simd128 only (fallback, e.g. Safari)
# Both with `--cfg graineo_wasm_fast_fma` (unfused multiply-add, x3f_sys::wasm_fma) and the `web` cargo profile
# (thin LTO, one codegen unit, no debug info, panic=abort), then `wasm-opt -O3` (binaryen) with the features of each
# package.
# Every cargo run goes through the shared build lock. Separate target folders per package, because the rustflags
# differ and would otherwise rebuild everything on each switch.
#
# usage: build-web.sh [relaxed] [simd] [native]          (default: relaxed simd)
# env:   CARGO_TARGET_DIR   base folder (subfolders relaxed/, simd/, native/), required
#        WEB_PROFILE        cargo profile for the wasm packages (default web; `release` = the desktop profile)
#        WEB_RUSTFLAGS      extra rustflags for both wasm packages (e.g. --cfg for measurement variants)
#        WEB_SUFFIX         appended to the file names (e.g. -noopt), to keep several variants side by side
#        WEB_OPT=0          skip wasm-opt
#        WEB_OPT_FLAGS      wasm-opt optimisation flags (default -O3)
set -e
export LC_ALL=C
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../.." && pwd)
WEB=$HERE/../web
: "${CARGO_TARGET_DIR:?set CARGO_TARGET_DIR}"
BASE=$CARGO_TARGET_DIR
PROFILE=${WEB_PROFILE:-web}
LOCK="${LOCK:-$HOME/Apps/baulock.sh}"
[ -x "$LOCK" ] || LOCK=
export PATH=~/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH
VARIANTS=${*:-relaxed simd}
COMMON="-C target-feature=+simd128 -C link-arg=--max-memory=4294967296 --cfg graineo_wasm_fast_fma ${WEB_RUSTFLAGS:-}"

for v in $VARIANTS; do
  case $v in
    native)
      (cd "$ROOT" && CARGO_TARGET_DIR=$BASE/native $LOCK cargo build --release -j 4 -p web-probe)
      rm -f "$BASE"/native/release/deps/*.rcgu.o
      echo "native: $BASE/native/release/web-probe"
      continue ;;
    relaxed) flags="$COMMON -C target-feature=+relaxed-simd"; feats="--enable-relaxed-simd" ;;
    simd) flags="$COMMON"; feats="" ;;
    *) echo "unknown variant $v" >&2; exit 2 ;;
  esac
  (cd "$ROOT" && CARGO_TARGET_DIR=$BASE/$v CARGO_TARGET_WASM32_WASIP1_THREADS_RUSTFLAGS="$flags" \
     $LOCK cargo build --profile "$PROFILE" -j 4 --target wasm32-wasip1-threads -p web-probe)
  src=$BASE/$v/wasm32-wasip1-threads/$PROFILE/web-probe.wasm
  dst=$WEB/web-probe-$v${WEB_SUFFIX:-}.wasm
  if [ "${WEB_OPT:-1}" = 1 ]; then
    # the features the Rust target emits (target_features section) plus the package's SIMD level
    wasm-opt ${WEB_OPT_FLAGS:--O3} --enable-threads --enable-bulk-memory --enable-mutable-globals --enable-sign-ext \
      --enable-nontrapping-float-to-int --enable-simd --enable-multivalue --enable-reference-types $feats \
      "$src" -o "$dst"
  else
    cp "$src" "$dst"
  fi
  raw=$(wc -c < "$dst"); br=0
  [ "${WEB_OPT:-1}" = 1 ] && br=$(brotli -c -q 11 "$dst" | wc -c)   # measurement builds (with debug info) skip it
  awk -v v="$v" -v d="$dst" -v r="$raw" -v b="$br" 'BEGIN { printf "%s: %s  %.1f MB raw, %.2f MB brotli\n", v, d, r / 1e6, b / 1e6 }'
done
