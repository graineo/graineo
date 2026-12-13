#!/bin/bash
# Builds the browser version into ../demo/pkg:
#   engine-worker.wasm           the computing core (binary engine-worker, wasm32-wasip1-threads, SIMD)
#   graineo.js + graineo_bg.wasm the interface (the app, wasm32-unknown-unknown, --no-default-features --features web)
# Every cargo run goes through the shared build lock; separate target subfolders per target (different rustflags).
#
# usage: build.sh [engine] [ui] [pack]   (default: engine ui)
#   pack  the delivery form in ../demo/pkg: every package under a name with its content hash, next to it .br and .gz
#         (precompressed for the server), the film data as single files (fetched on demand), manifest.json (names,
#         sizes raw/brotli/gzip; the start page reads it for the progress bar). Delivery rules: ../deploy/rules.mjs.
# env:   CARGO_TARGET_DIR   base folder (subfolders engine/, ui/), required
#        WEB_PROFILE        cargo profile (default release; the fast switches of AGENTS.md apply when set by the caller;
#                           delivery: `web`, see Cargo.toml)
#        WEB_OPT=1          run wasm-opt on both packages (engine: WEB_OPT_ENGINE, default -O3; interface:
#                           WEB_OPT_UI, default -O2) and drop the name sections
#        WEB_FILM_EMBED     1 = film data inside the engine package, 0 = not (the engine reads them from /film, which
#                           the page serves from pkg/film-<hash> after `pack`, io-worker.js); default 0 for the
#                           profile `web`, 1 otherwise
#        WEB_SIMD           engine variants to build (default: "relaxed simd"):
#                             relaxed  simd128 + relaxed-simd -> engine-worker.wasm (Chrome/Edge >= 114, Firefox)
#                             simd     simd128 only           -> engine-worker-simd.wasm (Safari and other engines
#                                      without Relaxed SIMD; probe.js picks it via WebAssembly.validate)
#        WASM_BINDGEN       wasm-bindgen CLI (exactly the version of the wasm-bindgen crate in Cargo.lock)
set -e
export LC_ALL=C
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../.." && pwd)
PKG=$HERE/../demo/pkg
: "${CARGO_TARGET_DIR:?set CARGO_TARGET_DIR}"
BASE=$CARGO_TARGET_DIR
PROFILE=${WEB_PROFILE:-release}
LOCK=${GRAINEO_BUILD_LOCK:-$HOME/Apps/baulock.sh}   # shared build lock of the development machine, if present
[ -x "$LOCK" ] || LOCK=
export PATH=~/.rustup/toolchains/stable-aarch64-apple-darwin/bin:/opt/homebrew/opt/llvm/bin:$PATH
BINDGEN=${WASM_BINDGEN:-wasm-bindgen}
PARTS=${*:-engine ui}
# film data: not embedded in the delivered packages (profile `web`: 14 MB that brotli cannot shrink; the engine reads
# them from /film, pack serves them); development builds keep them inside (no manifest, no /film). develop/build.rs
FILM_EMBED=${WEB_FILM_EMBED:-$([ "$PROFILE" = web ] && echo 0 || echo 1)}
[ "$FILM_EMBED" = 1 ] || export GRAINEO_FILM_EMBED=0
WASM_FEATURES="--enable-threads --enable-bulk-memory --enable-mutable-globals --enable-sign-ext \
  --enable-nontrapping-float-to-int --enable-simd --enable-multivalue --enable-reference-types"
# The engine's SIMD level, as the measured packages of phase 0: `graineo_wasm_fast_fma` selects the unfused
# multiply-add and the web SIMD forms of x3fuse (without it every `mul_add` is a software fma on wasm, ~10x slower).
BASE_FLAGS="-C target-feature=+simd128 -C link-arg=--max-memory=4294967296 --cfg graineo_wasm_fast_fma"
for v in ${WEB_SIMD:-relaxed simd}; do
  case $v in relaxed|simd) ;; *) echo "unknown WEB_SIMD variant $v" >&2; exit 2 ;; esac
done
mkdir -p "$PKG"

size_line() { # name file
  local raw br
  raw=$(wc -c < "$2"); br=$(brotli -c -q 9 "$2" | wc -c)
  awk -v n="$1" -v r="$raw" -v b="$br" 'BEGIN { printf "%s: %.1f MB raw, %.2f MB brotli\n", n, r / 1e6, b / 1e6 }'
}

for part in $PARTS; do
  case $part in
    engine)
      for v in ${WEB_SIMD:-relaxed simd}; do
        if [ "$v" = relaxed ]; then
          flags="$BASE_FLAGS -C target-feature=+relaxed-simd"; opt_feats=--enable-relaxed-simd; dir=engine; out=engine-worker.wasm
        else
          flags=$BASE_FLAGS; opt_feats=; dir=engine-simd; out=engine-worker-simd.wasm
        fi
        (cd "$ROOT" && CARGO_TARGET_DIR=$BASE/$dir \
           CARGO_TARGET_WASM32_WASIP1_THREADS_RUSTFLAGS="$flags" \
           $LOCK cargo build --profile "$PROFILE" -j 4 --target wasm32-wasip1-threads -p web-app --bin engine-worker)
        src=$BASE/$dir/wasm32-wasip1-threads/$PROFILE/engine-worker.wasm
        mark=$PKG/.$out.opt
        if [ "${WEB_OPT:-0}" = 1 ] && [ "$PKG/$out" -nt "$src" ] && [ "$mark" -nt "$src" ]; then
          echo "engine ($v): wasm-opt output up to date"
        elif [ "${WEB_OPT:-0}" = 1 ]; then
          # --strip-debug drops DWARF and the name section; the engine's panic hook prints Rust's own message and place
          wasm-opt ${WEB_OPT_ENGINE:--O3} --strip-debug --strip-producers $WASM_FEATURES $opt_feats "$src" -o "$PKG/$out"
          touch "$mark"
        else
          rm -f "$mark"
          cp "$src" "$PKG/$out"
        fi
        rm -f "$BASE"/$dir/wasm32-wasip1-threads/$PROFILE/deps/*.rcgu.o
        size_line "engine ($v)" "$PKG/$out"
      done
      rm -f "$PKG/.engine-opt" ;;
    ui)
      # In the profile `web` the interface is built for size (it draws; the computing core is the other package):
      # opt-level "s" halves its code against 3 (65 → 30 MB), the crates that work on pixels or wire frames in the
      # interface keep 3 (chosen by measuring the frame cost). Only for `web`; the fast
      # profile of AGENTS.md stays as the caller sets it.
      size=()
      [ "$PROFILE" = web ] && size=(--config 'profile.web.opt-level="s"' --config 'profile.web.package.serde_json.opt-level=3' \
        --config 'profile.web.package.engine.opt-level=3' --config 'profile.web.package.image.opt-level=3' \
        --config 'profile.web.package.develop.opt-level=3' --config 'profile.web.package.epaint.opt-level=3')
      (cd "$ROOT" && CARGO_TARGET_DIR=$BASE/ui $LOCK cargo build --profile "$PROFILE" -j 4 --target wasm32-unknown-unknown \
         -p graineo --no-default-features --features web "${size[@]}")
      "$BINDGEN" --target web --no-typescript --out-dir "$PKG" "$BASE/ui/wasm32-unknown-unknown/$PROFILE/graineo.wasm"
      if [ "${WEB_OPT:-0}" = 1 ]; then
        # wasm-bindgen's output is final; wasm-opt only shrinks and speeds it up (no import/export changes). Without the
        # name section a panic shows wasm-function[N] instead of Rust names: keep the unoptimized file for symbols.
        cp "$PKG/graineo_bg.wasm" "$BASE/ui/graineo_bg.symbols.wasm"
        wasm-opt ${WEB_OPT_UI:--O2} --strip-debug --strip-producers $WASM_FEATURES "$PKG/graineo_bg.wasm" -o "$PKG/graineo_bg.wasm.tmp"
        mv "$PKG/graineo_bg.wasm.tmp" "$PKG/graineo_bg.wasm"
      fi
      rm -f "$BASE"/ui/wasm32-unknown-unknown/$PROFILE/deps/*.rcgu.o
      size_line ui "$PKG/graineo_bg.wasm" ;;
    pack) "$HERE/pack.py" "$PKG" "$ROOT/third_party/spektrafilm-rs/data" ;;
    *) echo "unknown part $part" >&2; exit 2 ;;
  esac
done
