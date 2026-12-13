#!/bin/bash
# Checksum, time and ΔE00 per multiply-add group (x3f-sys `wasm_fma`): runs a measurement build
# (`--cfg graineo_wasm_fma_select`, wasm32-wasip1) under wasmtime once per group with only that group unfused,
# then with all unfused, and compares the full image with the native output of web-probe.
# usage: fma-groups.sh <web-probe.wasm> <native web-probe> <work dir with the photos> <photo> [groups…]
set -e
WASM=$1 NATIVE=$2 WORK=$3 PHOTO=$4; shift 4
GROUPS_=${*:-"none cr_offset float_front merrill bilateral residual denoise mono process output all"}
OUT=$WORK/out; mkdir -p "$OUT" "$WORK/data"
CW=$OUT/probe.cwasm
[ "$CW" -nt "$WASM" ] || wasmtime compile -o "$CW" "$WASM"
stem=${PHOTO%.*}
if [ ! -f "$OUT/$stem-full-native.ppm" ]; then
  GRAINEO_DATA_DIR=$WORK/data GRAINEO_NO_XMP=1 GRAINEO_GPU=0 GRAINEO_NO_DISK_CACHE=1 "$NATIVE" x3f "$WORK/$PHOTO" "$OUT" > "$OUT/$stem-native.txt"
fi
printf 'group\tbase ms\tfull ms\tspphash\tfull hash\tcompare full vs native\n'
for g in $GROUPS_; do
  wasmtime run --allow-precompiled -W max-memory-size=4294967296 --dir "$WORK::/w" \
    --env GRAINEO_DATA_DIR=/w/data --env GRAINEO_NO_XMP=1 --env GRAINEO_GPU=0 --env GRAINEO_NO_DISK_CACHE=1 \
    --env GRAINEO_WASM_UNFUSED=$g "$CW" x3f "/w/$PHOTO" /w/out > "$OUT/$stem-$g.txt"
  base=$(awk -F'\t' '$1=="STAGE"&&$2=="exact-base"{print $3}' "$OUT/$stem-$g.txt")
  full=$(awk -F'\t' '$1=="STAGE"&&$2=="full-image"{print $3}' "$OUT/$stem-$g.txt")
  h=$(awk -F'\t' '$1=="HASH"&&$2=="spphash"{print $3}' "$OUT/$stem-$g.txt")
  hf=$(awk -F'\t' '$1=="HASH"&&$2=="full"{print $3}' "$OUT/$stem-$g.txt")
  cmp=$("$NATIVE" compare "$OUT/$stem-full-native.ppm" "$OUT/$stem-full-wasm.ppm" | cut -f3-)
  printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$g" "$base" "$full" "$h" "$hf" "$cmp"
done
