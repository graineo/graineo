#!/bin/bash
# Builds crates/app/assets/fonts/DejaVuSans-Symbols.ttf: the symbols of the interface that neither IBM Plex nor the
# fonts built into egui have (stars, key symbols ⌘ ⌥ ⇧ ⌃, menu dots, triangles …), as a small subset of DejaVu Sans.
# The app puts it behind the system fonts in every font chain (lr.rs, load_fonts): on macOS and Windows the system
# fonts keep drawing these symbols, in the browser and on Linux (no system font loaded) this subset does.
#
# Usage: scripts/make-symbol-font.sh <DejaVuSans.ttf>   (DejaVu Fonts 2.37, https://dejavu-fonts.github.io)
# Needs pyftsubset (fonttools). When the interface gets a new symbol, add it to SYMBOLS and run the script again.
set -euo pipefail
cd "$(dirname "$0")/.."
SRC="${1:?path to DejaVuSans.ttf}"
OUT=crates/app/assets/fonts/DejaVuSans-Symbols.ttf
# keys, menus, marks, shapes; the first line is what the interface uses today, the second a few close relatives
SYMBOLS='‑ⁿ⇧∩≡⊘⋮⋯⌃⌘⌥⌫⏎␣▣▦△▶▸▾◀◂◉○●◠★☆⚙⚠✕✗⟦⟧'
SYMBOLS+='⇥⌦⎋⇪▴▲▼▿▹◂◃◆◇■□✓✔'
pyftsubset "$SRC" --text="$SYMBOLS" --output-file="$OUT" --layout-features='' --no-hinting --desubroutinize \
  --name-IDs='*' --notdef-outline
cp "$(dirname "$SRC")/../LICENSE" crates/app/assets/fonts/LICENSE-DejaVu.txt 2>/dev/null || true
ls -l "$OUT"
