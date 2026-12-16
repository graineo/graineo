#!/bin/bash
# Layout check: starts the app once per area (Photos grid, Photos single image, darkroom, print) with
# GRAINEO_LAYOUT_PROBE=1 and compares the left side (x, y and width of the rail and fach rectangles) of the last probe line of each area.
# The left side must be identical in all areas, so switching areas never makes it jump.
# usage: scripts/layout-probe.sh <graineo binary> <folder with copies of allowed photos> [extra env VAR=value ...]
set -u
BIN=${1:?binary}; PHOTOS=${2:?photo folder}; shift 2
WORK=$(mktemp -d)
status=0; ref=""
for tab in library develop darkroom print; do
    d=$WORK/$tab; mkdir -p "$d/logs"
    env GRAINEO_DATA_DIR="$d" GRAINEO_NO_XMP=1 GRAINEO_LIBRARY_NO_SYNC=1 GRAINEO_LIBRARY_SIDECARS=0 GRAINEO_NO_PHOTOKIT=1 \
        GRAINEO_NO_SPLASH=1 GRAINEO_TAB=$tab GRAINEO_WINDOW=1512x950 GRAINEO_LAYOUT_PROBE=1 GRAINEO_QUIT=${PROBE_SECONDS:-8} \
        "$@" "$BIN" "$PHOTOS" 2>&1 >/dev/null | grep '^layout-probe' | tail -1 > "$WORK/$tab.txt"
    line=$(cat "$WORK/$tab.txt"); echo "$line"
    # x, y and width only: the height depends on the filmstrip below (not in the Photos grid)
    left=$(echo "$line" | tr ' ' '\n' | grep -E '^(rail|fach)=' | awk -F'[=,]' '{printf "%s=%s,%s,%s ", $1, $2, $3, $4}')
    # the points of the left rail: the same keys in the same order at the same places in every area
    # (the task points at the foot sit at the rail's bottom, which depends on the filmstrip: their y is left out)
    left+=$(echo "$line" | tr ' ' '\n' | grep -E '^points=' | sed -E 's/(activity@[0-9]+),[0-9]+/\1/')
    if [ -z "$left" ]; then echo "FAIL: no rail/fach line for $tab"; status=1; continue; fi
    if [ -z "$ref" ]; then ref=$left; elif [ "$left" != "$ref" ]; then echo "FAIL: left side of $tab differs: $left (expected $ref)"; status=1; fi
done
rm -rf "$WORK"
[ $status = 0 ] && echo "LAYOUT PROBE PASSED"
exit $status
