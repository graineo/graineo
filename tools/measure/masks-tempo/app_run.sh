#!/bin/bash
# One run of the app on a photo with N masks and M heal spots; slider steps from a GRAINEO_SET_JSON file
# (gen_set.py), latency from GRAINEO_EDIT_LOG ("time: edit <kind> applied after <ms>").
# usage: PHOTO=<jpeg> ./app_run.sh <graineo binary> <label> <masks> <spots> <clarity 0|1> [VAR=value ...]
# Prints: median of the global steps ("exposure") and of the mask steps ("other"; the setup step left out).
# Own data folder only (GRAINEO_DATA_DIR); nothing of the real library is touched.
set -u
BIN=${1:?binary}; LABEL=${2:?label}; N=${3:?masks}; SP=${4:?spots}; CL=${5:?clarity}; shift 5
HERE=$(cd "$(dirname "$0")" && pwd); W=${WORK:-./work}; mkdir -p "$W"
PHOTO=${PHOTO:?set PHOTO to a photo (JPEG) that may be used}
D=$(mktemp -d "$W/data.XXXX")
Q=$(python3 -I "$HERE/gen_set.py" "$W/set-$LABEL.json" "$N" "$SP" "$CL" 5)
env GRAINEO_DATA_DIR="$D" GRAINEO_NO_XMP=1 GRAINEO_LIBRARY_NO_SYNC=1 GRAINEO_LIBRARY_SIDECARS=0 GRAINEO_NO_SPLASH=1 \
  GRAINEO_BACKGROUND_WINDOW=1 GRAINEO_NO_PHOTOKIT=1 GRAINEO_LOG=1 GRAINEO_EDIT_LOG=1 GRAINEO_TAB=develop \
  GRAINEO_IMAGE="$PHOTO" GRAINEO_SET_JSON="$W/set-$LABEL.json" GRAINEO_QUIT="${Q%.*}" "$@" \
  "$BIN" > "$W/app-$LABEL.log" 2>&1
rm -rf "$D"
python3 -I - "$W/app-$LABEL.log" "$LABEL" <<'P'
import re, sys, statistics
rows = []
for l in open(sys.argv[1], errors='ignore'):
    m = re.search(r'time: edit (\w+) (rendered|applied) after (\d+) ms', l)
    if m:
        rows.append((m.group(1), m.group(2), int(m.group(3))))
for k in ('exposure', 'other'):
    v = [r[2] for r in rows if r[0] == k and r[1] == 'applied']
    if k == 'other':
        v = v[1:]
    print(sys.argv[2], k, 'n=%d' % len(v), 'vals', v, 'median', statistics.median(v) if v else None, 'min', min(v) if v else None)
P
