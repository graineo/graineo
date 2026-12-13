#!/bin/bash
# Fixed number of timing runs of web-probe (x3f) for several builds; output files <out>/<label>-<k>.txt, summary by
# summarize.py. Runner "native": the native binary; "wasmtime": a wasm32-wasip1 build; "chrome:<threads>": a
# wasm32-wasip1-threads build file next to the page in ../web (server.py must run on port 8765).
# usage: series.sh <runs> <out dir> <work dir> <photo> <label>=<runner>=<binary or wasm file> …
# env:   KIND=raw for other RAWs (default x3f)
set -e
KIND=${KIND:-x3f}
RUNS=$1 OUT=$2 WORK=$3 PHOTO=$4; shift 4
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$OUT"
for k in $(seq 1 "$RUNS"); do
  for spec in "$@"; do
    label=${spec%%=*}; rest=${spec#*=}; runner=${rest%%=*}; bin=${rest#*=}
    f=$OUT/$label-$k.txt
    case $runner in
      native) env GRAINEO_DATA_DIR="$WORK/data" GRAINEO_NO_XMP=1 GRAINEO_GPU=0 GRAINEO_NO_DISK_CACHE=1 X3F_SPP_TIMING=1 \
                "$bin" "$KIND" "$WORK/$PHOTO" > "$f" 2>&1 ;;
      wasmtime) wasmtime run -W max-memory-size=4294967296 --dir "$WORK::/w" --env GRAINEO_DATA_DIR=/w/data \
                  --env GRAINEO_NO_XMP=1 --env GRAINEO_GPU=0 --env GRAINEO_NO_DISK_CACHE=1 --env X3F_SPP_TIMING=1 \
                  "$bin" "$KIND" "/w/$PHOTO" > "$f" 2>&1 ;;
      chrome:*) n=${runner#chrome:}
                before=$(wc -c < "$HERE/../web/results.txt" 2>/dev/null || echo 0)
                "$HERE/../web/run-chrome.sh" "$KIND" "$PHOTO" "$n" "$bin" "X3F_SPP_TIMING=1;GRAINEO_X3F_DECODE_THREADS=$n"
                tail -c +$((before + 1)) "$HERE/../web/results.txt" > "$f" ;;
    esac
    echo "$label run $k: $(awk -F'\t' '$1=="STAGE"&&($2=="exact-base"||$2=="full-image"){printf "%s %s ms  ", $2, $3}' "$f") load $(sysctl -n vm.loadavg)"
  done
done
