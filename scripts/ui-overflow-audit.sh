#!/bin/bash
# Runs graineo over many views, languages, UI sizes and window sizes with GRAINEO_UI_OVERLAP and collects every
# "ui-overflow:" (content running out of its row, card or panel, Issue #35) and "ui-overlap:" line with a screenshot
# of each combination that has findings. Only with an own test folder (never the real library).
#
# Usage: IMG=<photo> [BIN=…] [OUT=…] [LANGS="de en fr es ja"] [SCALES="1 1.5 2"] [WINDOWS="default 1000x800"]
#        [MODE=1|tight] [SECS=8] [JOBS=2] [KEEP_SHOTS=1] scripts/ui-overflow-audit.sh [view ...]
# A view is a GRAINEO_TAB value, optionally with a dialog: "library@export" (GRAINEO_DIALOG=export).
# Extra environment for one view: "prefs:Objektive+GRAINEO_LENSFUN_TEST=loaded" (several: "view+A=1+B=2").
# "menu:<row path>" opens the in-window menu flyout at that path (GRAINEO_MENU_FLYOUT_OPEN, e.g. menu:1 = second main
# menu with its entries, menu:1,4 = its fifth row) with the shortcuts spelled as on Windows (GRAINEO_PC_KEYS=1).
# Result: $OUT/report.txt (one line per finding: language, size, window, view, line) and $OUT/<combination>.png
# (only of combinations with findings; KEEP_SHOTS=1 keeps all of them, to look at the views).
set -u
IMG=${IMG:?set IMG to the path of a photo (a copy, no people)}
BIN=${BIN:-$(dirname "$0")/../target/release/graineo}
OUT=${OUT:-/tmp/graineo-ui-overflow}
LANGS=${LANGS:-de en fr es ja}
SCALES=${SCALES:-1 1.5 2}
WINDOWS=${WINDOWS:-default 1000x800}
MODE=${MODE:-1}
SECS=${SECS:-8}
JOBS=${JOBS:-2}
PREFS="Allgemein Oberfläche Bibliothek Entwickeln Kamera-Standards Export Objektive Suche Module Speicher Looks Browser"
DEFAULT_VIEWS="library develop edit filmlook masks versions presets info sensor crop export about print
  darkroom darkroom-tools darkroom-dodge darkroom-border darkroom-recipes darkroom-paper
  library@export library@import library@lightroom library@delete library@shortcuts library@report-bug library@copy
  library@transfer library@new-collection library@smart library@remove-folder library@imports library@lenses
  library@lens-assign library@metadata-reread library@people"
for p in $PREFS; do DEFAULT_VIEWS="$DEFAULT_VIEWS prefs:$p"; done
DEFAULT_VIEWS="$DEFAULT_VIEWS prefs:Objektive+GRAINEO_LENSFUN_TEST=loaded library+GRAINEO_IMPORT_LIST_TEST=list@3"
for m in 0 1 2 3 4 5 6; do DEFAULT_VIEWS="$DEFAULT_VIEWS menu:$m"; done
VIEWS=${*:-$DEFAULT_VIEWS}
LENSFUN_DB=$(cd "$(dirname "$0")/.." && pwd)/crates/raw/data/lensfun-db.xml.gz
mkdir -p "$OUT"
: > "$OUT/report.txt"

# one run: language, scale, window, view
run() {
  local lang=$1 scale=$2 win=$3 view=$4 slot=$5
  local base=${view%%+*} extra="" tab dlg
  [ "$base" != "$view" ] && extra=${view#*+} && extra=${extra//+/ }
  tab=${base%@*}; dlg=""; [ "$tab" != "$base" ] && dlg=${base#*@}
  case "$tab" in menu:*) extra="GRAINEO_MENU_FLYOUT=1 GRAINEO_PC_KEYS=1 GRAINEO_MENU_FLYOUT_OPEN=${tab#menu:} $extra"; tab=library;; esac
  local name; name=$(printf '%s_%s_%s_%s' "$lang" "$scale" "$win" "$view" | tr '/:@+= ;,' '________')
  local d="$OUT/data/$name"
  rm -rf "$d"; mkdir -p "$d/logs"
  echo "{\"language\":\"$lang\"}" > "$d/settings.json"
  echo "$scale" > "$d/interface.txt"
  # the state "lensfun geladen": a downloaded database (a copy of the built-in one) in the data folder
  case "$extra" in *GRAINEO_LENSFUN_TEST*) mkdir -p "$d/lens-profiles"; cp "$LENSFUN_DB" "$d/lens-profiles/lensfun-db.xml.gz";; esac
  local winvar=()
  [ "$win" != default ] && winvar=(GRAINEO_WINDOW="$win")
  env GRAINEO_DATA_DIR="$d" GRAINEO_NO_XMP=1 GRAINEO_LIBRARY_NO_SYNC=1 GRAINEO_LIBRARY_SIDECARS=0 GRAINEO_NO_PHOTOKIT=1 \
    GRAINEO_NO_SPLASH=1 GRAINEO_TAB="$tab" GRAINEO_DIALOG="$dlg" GRAINEO_IMAGE="$IMG" GRAINEO_UI_OVERLAP="$MODE" \
    GRAINEO_SCREENSHOT="$OUT/$name.png@$SECS" GRAINEO_QUIT=$((SECS + 2)) GRAINEO_BACKGROUND_WINDOW_SLOT="$slot" \
    ${winvar[@]+"${winvar[@]}"} $extra "$BIN" > /dev/null 2> "$d/stderr.txt"
  # no screenshot: the window never drew that late (covered, crashed), so the run says nothing about the view
  if [ ! -s "$OUT/$name.png" ]; then
    echo "$lang	$scale	$win	$view	ui-audit: no screenshot (the view was not drawn; exit or crash: $(tail -1 "$d/stderr.txt" | cut -c1-160))" >> "$OUT/report.txt"
  elif grep -q "ui-overflow:\|ui-overlap:\|ui-tight:" "$d/stderr.txt"; then
    grep -h "ui-overflow:\|ui-overlap:\|ui-tight:" "$d/stderr.txt" | sed "s|^|$lang	$scale	$win	$view	|" >> "$OUT/report.txt"
  elif [ -z "${KEEP_SHOTS:-}" ]; then
    rm -f "$OUT/$name.png"
  fi
  rm -rf "$d"
  echo "done: $lang $scale $win $view"
}

n=0
for lang in $LANGS; do for scale in $SCALES; do for win in $WINDOWS; do for view in $VIEWS; do
  # each parallel run gets a place of its own with GRAINEO_BACKGROUND_WINDOW=1 (windows covering each other do not draw)
  run "$lang" "$scale" "$win" "$view" $((n % JOBS)) &
  n=$((n + 1))
  if [ $((n % JOBS)) -eq 0 ]; then wait; fi
done; done; done; done
wait
rm -rf "$OUT/data"
echo "findings: $(wc -l < "$OUT/report.txt") lines in $OUT/report.txt"
cut -f1-4 "$OUT/report.txt" | sort | uniq -c | sort -rn | head -40
