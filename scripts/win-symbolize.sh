#!/bin/bash
# Resolve the addresses of a Windows crash or hang report ("graineo.exe+<offset>", see crash_log::address_text) to
# function names and source lines, with the unstripped program of the same release that scripts/bundle-windows.sh
# keeps in backups/windows-symbols/.
#   scripts/win-symbolize.sh backups/windows-symbols/graineo-1.9.1-windows-x64.exe crash.log
#   … | scripts/win-symbolize.sh <symbols.exe>          (report on stdin)
# Each line of the report is printed as it is; after a line with addresses of graineo.exe the resolved frames follow,
# indented ("→ function (file:line)", inlined frames included). Requires `brew install mingw-w64`.
set -euo pipefail
if [ $# -lt 1 ] || [ ! -f "$1" ]; then
  echo "usage: $0 <symbols.exe> [report]" >&2
  exit 2
fi
EXE=$1
REPORT=${2:-/dev/stdin}
BIN=$(brew --prefix mingw-w64 2>/dev/null)/bin
[ -x "$BIN/x86_64-w64-mingw32-addr2line" ] || BIN=$(brew --prefix)/bin
# offsets in the report are relative to the module; addr2line wants addresses with the image base of the file
BASE=$("$BIN/x86_64-w64-mingw32-objdump" -p "$EXE" | awk '/^ImageBase/ {print $2; exit}')
[ -n "$BASE" ] || { echo "no ImageBase in $EXE" >&2; exit 1; }
while IFS= read -r line || [ -n "$line" ]; do
  printf '%s\n' "$line"
  for off in $(printf '%s\n' "$line" | grep -oiE 'graineo\.exe\+0x[0-9a-f]+' | sed -E 's/.*\+0x//I'); do
    addr=$(printf '0x%x' $((16#$BASE + 16#$off)))
    "$BIN/x86_64-w64-mingw32-addr2line" -f -C -i -p -e "$EXE" "$addr" | sed 's/^/    → /'
  done
done < "$REPORT"
