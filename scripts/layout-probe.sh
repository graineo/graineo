#!/bin/bash
# Layout check: starts the app once per area (Photos grid, Photos single image, darkroom, print) with
# GRAINEO_LAYOUT_PROBE=1 and compares the left side (x, y and width of the rail and fach rectangles) of the last probe line of each area.
# The left side must be identical in all areas, so switching areas never makes it jump. The marks of the rail (`marks=`) are
# checked as well: exactly one mark: the block behind the open fach, or, with the left side closed, the stroke at the area point. A second run per area presses History (Photos single image: Look).
# usage: scripts/layout-probe.sh <graineo binary> <folder with copies of allowed photos> [extra env VAR=value ...]
set -u
BIN=${1:?binary}; PHOTOS=${2:?photo folder}; shift 2
EXTRA=("$@")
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
# the marks: area x (home fach | another fach opened by a click on its rail point)
check_marks() {  # name tab test-hook expected
    local d=$WORK/marks-$1; mkdir -p "$d/logs"
    local line
    line=$(env GRAINEO_DATA_DIR="$d" GRAINEO_NO_XMP=1 GRAINEO_LIBRARY_NO_SYNC=1 GRAINEO_LIBRARY_SIDECARS=0 GRAINEO_NO_PHOTOKIT=1 \
        GRAINEO_NO_SPLASH=1 GRAINEO_TAB=$2 GRAINEO_AREA_TEST="$3" GRAINEO_WINDOW=1512x950 GRAINEO_LAYOUT_PROBE=1 GRAINEO_QUIT=${PROBE_SECONDS:-8} \
        ${EXTRA[@]+"${EXTRA[@]}"} "$BIN" "$PHOTOS" 2>&1 >/dev/null | grep '^layout-probe' | tail -1 | tr ' ' '\n' | grep '^marks=')
    echo "$1 $line"
    [ "$line" = "marks=$4" ] || { echo "FAIL: marks of $1: $line (expected marks=$4)"; status=1; }
}
check_marks photos-grid library "none@99" "photos:block"
check_marks photos-grid-history library "history@4" "history:block"
check_marks photos-single develop "none@99" "photos:block"
check_marks photos-single-look develop "look@4" "filmLook:block"
check_marks darkroom darkroom "none@99" "darkroom:block"
check_marks darkroom-history darkroom "history@4" "history:block"
check_marks print print "none@99" "print:block"
check_marks print-history print "history@4" "history:block"
check_marks photos-grid-closed library "press-photos@4" "photos:stroke"
check_marks darkroom-closed darkroom "press-darkroom@4" "darkroom:stroke"
check_marks print-closed print "press-print@4" "print:stroke"
check_marks photos-single-look-closed develop "look@4;look@6" "photos:stroke"
rm -rf "$WORK"
[ $status = 0 ] && echo "LAYOUT PROBE PASSED"
exit $status
