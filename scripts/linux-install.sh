#!/bin/sh
# Installs the Linux build for the current user (no root needed):
#   program, graineo-dev, film data and licences -> ~/.local/share/graineo/app/
#   symlink ~/.local/bin/graineo, desktop entry and icon for the application menu.
# ./install.sh --uninstall removes exactly these files; photos, library, settings and caches are never touched.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
DATA=${XDG_DATA_HOME:-$HOME/.local/share}
APP="$DATA/graineo/app"
BIN="$HOME/.local/bin"
DESKTOP="$DATA/applications/graineo.desktop"
ICON="$DATA/icons/hicolor/1024x1024/apps/graineo.png"
# desktops whose icon theme does not list 1024 px (KDE Plasma) found no icon: the common size as well
ICON_SMALL="$DATA/icons/hicolor/256x256/apps/graineo.png"

refresh() {
  command -v update-desktop-database > /dev/null 2>&1 && update-desktop-database -q "$DATA/applications" || true
  command -v gtk-update-icon-cache > /dev/null 2>&1 && gtk-update-icon-cache -q -t "$DATA/icons/hicolor" 2> /dev/null || true
}

if [ "${1:-}" = "--uninstall" ]; then
  # only what install.sh created; the user data next to app/ (library, previews, settings ...) stay
  if [ -L "$BIN/graineo" ] && [ "$(readlink "$BIN/graineo")" = "$APP/graineo" ]; then rm -f "$BIN/graineo"; fi
  rm -f "$DESKTOP" "$ICON" "$ICON_SMALL"
  for f in graineo graineo-dev graineo.png graineo-256.png LICENSE README-linux.txt install.sh; do rm -f "$APP/$f"; done
  rm -rf "$APP/spektrafilm" "$APP/licenses" "$APP/lib"
  rmdir "$APP" 2> /dev/null || true
  refresh
  echo "graineo removed (your library and settings in $DATA/graineo were kept)."
  exit 0
fi

[ -x "$HERE/graineo" ] || { echo "install.sh: run it from the unpacked graineo folder" >&2; exit 1; }
mkdir -p "$APP" "$BIN" "$(dirname "$DESKTOP")" "$(dirname "$ICON")" "$(dirname "$ICON_SMALL")"
for f in graineo graineo-dev graineo.png graineo-256.png LICENSE README-linux.txt install.sh; do
  [ -e "$HERE/$f" ] && cp -f "$HERE/$f" "$APP/$f"
done
# lib/: shared libraries of earlier test builds (HEIC decoding is built in now), removed
rm -rf "$APP/spektrafilm" "$APP/licenses" "$APP/lib"
cp -R "$HERE/spektrafilm" "$HERE/licenses" "$APP/"
ln -sfn "$APP/graineo" "$BIN/graineo"
cp -f "$HERE/graineo.png" "$ICON"
if [ -e "$HERE/graineo-256.png" ]; then cp -f "$HERE/graineo-256.png" "$ICON_SMALL"; fi
# Exec value per the desktop entry spec: inside the quoted argument \ " ` $ get a backslash, then the string
# escaping doubles every backslash, and % becomes %%. awk takes the value from the environment (no escape
# processing, no sed metacharacters).
case "$APP" in *"
"*) echo "install.sh: the install path must not contain a line break" >&2; exit 1 ;; esac
EXEC_PATH=$(printf '%s' "$APP/graineo" | sed -e 's/\\/\\\\\\\\/g' -e 's/["`$]/\\\\&/g' -e 's/%/%%/g')
EXEC="\"$EXEC_PATH\" %F" awk '/^Exec=/ { print "Exec=" ENVIRON["EXEC"]; next } /^Icon=/ { print "Icon=graineo"; next } { print }' "$HERE/graineo.desktop" > "$DESKTOP"
refresh
echo "graineo installed in $APP"
echo "Start: graineo (from the application menu, or in a terminal if ~/.local/bin is in PATH)"
echo "Remove: $APP/install.sh --uninstall"
