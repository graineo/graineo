#!/bin/bash
# One run of the browser probe in a fresh, headless Chrome profile (the user's profile is never touched); needs
# server.py running on port 8765. The output is appended to results.txt by the page; the profile is deleted after.
# usage: run-chrome.sh <x3f|raw> <file under the work folder> <threads> [<wasm file> [<env A=1;B=2>]]
HERE=$(cd "$(dirname "$0")" && pwd)
PROFILE=$(mktemp -d "${TMPDIR:-/tmp}/probe-chrome.XXXX")
n0=$(grep -c '^DONE\|^ERROR' "$HERE/results.txt" 2>/dev/null; true)
"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" --headless=new --user-data-dir="$PROFILE" --no-first-run \
  --no-default-browser-check --disable-extensions "http://127.0.0.1:8765/index.html?kind=$1&file=$2&threads=$3&wasm=${4:-auto}&env=${5:-}" >/dev/null 2>&1 &
pid=$!
for _ in $(seq 1 600); do
  n=$(grep -c '^DONE\|ERROR' "$HERE/results.txt" 2>/dev/null; true)
  [ "${n:-0}" -gt "${n0:-0}" ] && break
  sleep 1
done
kill $pid 2>/dev/null; sleep 2; kill -9 $pid 2>/dev/null
rm -rf "$PROFILE"
