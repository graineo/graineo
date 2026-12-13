#!/bin/bash
# One command for graineo's browser version: builds both packages (the engine in the real release profile with
# wasm-opt, the interface in the fast profile), serves the page on 127.0.0.1 with COOP/COEP and opens it in Google
# Chrome. On the page you choose a folder yourself ("Ordner nur ansehen" → the browser's folder dialog). Nothing is
# reachable from the network; the page only reads the chosen folder, exports arrive as downloads.
#
# Test route without the folder dialog: http://127.0.0.1:<port>/?folder=<absolute path> lists and reads the image files at
# the top level of that local folder through the local server (read only, only from 127.0.0.1/localhost); in the app it
# is a chosen folder (/web/<id>/<name>). Example: …/?folder=/Users/me/Pictures/Sigma
#
# usage: demo.sh [--no-build | --delivery] [port]   (default port 8791, the next free one when taken)
#   --delivery  both packages as delivered (profile `web`, wasm-opt, film data on demand, `build.sh pack`: hashed
#               names, brotli/gzip, manifest.json) – slow (~25 min from scratch, brotli q11 alone ~5 min); the page
#               then loads exactly what a visitor would load
# env:   GRAINEO_WEB_TARGET  build folder (default: <checkout>-target next to the checkout; subfolders web-rel, web)
#        WASM_BINDGEN        wasm-bindgen CLI (default: the one in ../graineo-web-tools when present)
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../.." && pwd)
DEMO=$HERE/../demo
BUILD=1
[ "${1:-}" = --no-build ] && { BUILD=0; shift; }
[ "${1:-}" = --delivery ] && { BUILD=2; shift; }
PORT=${1:-8791}
TARGET=${GRAINEO_WEB_TARGET:-$ROOT-target}
TOOLS=$(dirname "$ROOT")/graineo-web-tools/wasm-bindgen-0.2.129-aarch64-apple-darwin/wasm-bindgen
[ -z "${WASM_BINDGEN:-}" ] && [ -x "$TOOLS" ] && export WASM_BINDGEN=$TOOLS

if [ $BUILD = 2 ]; then
  CARGO_TARGET_DIR=$TARGET/web-delivery WEB_PROFILE=web WEB_OPT=1 "$HERE/build.sh" engine ui pack
elif [ $BUILD = 1 ]; then
  rm -f "$DEMO/pkg/manifest.json" # the plain names of this build, not an earlier delivery build
  # engine: real release profile + wasm-opt (computing speed); cargo and wasm-opt only redo what changed
  CARGO_TARGET_DIR=$TARGET/web-rel WEB_OPT=1 "$HERE/build.sh" engine
  # interface: fast profile (no LTO, 16 codegen units) – it draws, it does not compute
  CARGO_PROFILE_RELEASE_STRIP=none CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
    CARGO_TARGET_DIR=$TARGET/web "$HERE/build.sh" ui
fi
for f in engine-worker.wasm engine-worker-simd.wasm graineo_bg.wasm graineo.js; do
  [ -f "$DEMO/pkg/$f" ] || { echo "missing $DEMO/pkg/$f – run without --no-build" >&2; exit 1; }
done

free_port() { python3 -c 'import socket,sys; s=socket.socket(); s.bind(("127.0.0.1", int(sys.argv[1]))); s.close()' "$1" 2>/dev/null; }
for _ in $(seq 20); do free_port "$PORT" && break; PORT=$((PORT + 1)); done
python3 "$DEMO/server.py" "$PORT" &
SERVER=$!
trap 'kill $SERVER 2>/dev/null' EXIT INT TERM
for _ in $(seq 50); do curl -s -o /dev/null "http://127.0.0.1:$PORT/" && break; sleep 0.1; done
URL="http://127.0.0.1:$PORT/"
open -a "Google Chrome" "$URL" 2>/dev/null || echo "open $URL in Google Chrome"
echo "graineo (browser): $URL – stop with ctrl-C"
wait $SERVER
