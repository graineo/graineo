#!/bin/bash
# Resolve the addresses of a Windows crash or hang report ("graineo.exe+<offset>", see crash_log::address_text) to
# function names and source lines, with the unstripped program of the same release that scripts/bundle-windows.sh
# keeps in backups/windows-symbols/graineo-<version>-windows-x64.exe.
#   scripts/win-symbolize.sh 1.11.1 report.txt
#   gh issue view 54 --json body -q .body | scripts/win-symbolize.sh 1.11.1 -
#   scripts/win-symbolize.sh backups/windows-symbols/graineo-1.9.1-windows-x64.exe crash.log     (file instead of version)
# The report is a file or "-" (standard input). Each line of the report is printed as it is; after a line with an
# address of graineo.exe the resolved frames follow, indented ("→ function at file:line", inlined frames included).
# Symbol files are looked up in $SYMBOLS_DIR, else backups/windows-symbols of this checkout or of the main checkout
# (a linked checkout has no backups folder of its own). Requires `brew install mingw-w64`.
set -euo pipefail
if [ $# -lt 2 ]; then
  echo "usage: $0 <version|symbols.exe> <report-file|->" >&2
  exit 2
fi
ARG=$1
REPORT=$2
if [ -f "$ARG" ]; then
  EXE=$ARG
else
  EXE=""
  COMMON=$(git rev-parse --git-common-dir 2>/dev/null || true)
  for d in "${SYMBOLS_DIR:-}" backups/windows-symbols "${COMMON:+$COMMON/../backups/windows-symbols}"; do
    if [ -n "$d" ] && [ -f "$d/graineo-$ARG-windows-x64.exe" ]; then
      EXE="$d/graineo-$ARG-windows-x64.exe"
      break
    fi
  done
  [ -n "$EXE" ] || { echo "no symbol file for version $ARG (graineo-$ARG-windows-x64.exe in backups/windows-symbols or \$SYMBOLS_DIR)" >&2; exit 1; }
fi
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
# standard input is read once
if [ "$REPORT" = "-" ]; then
  cat > "$TMP/report"
  REPORT="$TMP/report"
fi
[ -f "$REPORT" ] || { echo "no report: $REPORT" >&2; exit 2; }
BIN=$(brew --prefix mingw-w64 2>/dev/null || true)/bin
[ -x "$BIN/x86_64-w64-mingw32-addr2line" ] || BIN=$(brew --prefix)/bin
# offsets in the report are relative to the module; addr2line wants addresses with the image base of the file
# (awk without an early exit: under pipefail a closed pipe would end the script with status 141)
BASE=$("$BIN/x86_64-w64-mingw32-objdump" -p "$EXE" | awk '/^ImageBase/ && !done {print $2; done=1}')
[ -n "$BASE" ] || { echo "no ImageBase in $EXE" >&2; exit 1; }
BASE=$((16#${BASE#0x}))
# grep finds nothing in most lines: that is no error
offsets() { grep -oiE 'graineo\.exe\+0x[0-9a-f]+' | sed -E 's/.*\+0x//I' || true; }
# one addr2line run for all addresses (loading the debug information of the program takes a while): "-a" prints the
# address before each block of frames, the blocks are looked up per offset below
offsets < "$REPORT" | sort -u > "$TMP/offsets"
ADDRS=()
while IFS= read -r off; do
  ADDRS+=("$(printf '0x%x' $((BASE + 16#$off)))")
done < "$TMP/offsets"
: > "$TMP/frames"
if [ ${#ADDRS[@]} -gt 0 ]; then
  "$BIN/x86_64-w64-mingw32-addr2line" -a -f -C -i -e "$EXE" "${ADDRS[@]}" > "$TMP/frames"
fi
# frames of one address: the lines between its "0x…" header and the next one; function and position alternate
frames_of() {
  awk -v want="$(printf '0x%016x' $((BASE + 16#$1)))" '
    /^0x/ { on = (tolower($0) == tolower(want)); fn = ""; next }
    on { if (fn == "") { fn = $0 } else { print "    → " fn " at " $0; fn = "" } }' "$TMP/frames"
}
while IFS= read -r line || [ -n "$line" ]; do
  printf '%s\n' "$line"
  for off in $(printf '%s\n' "$line" | offsets); do
    frames_of "$off"
  done
done < "$REPORT"
