#!/bin/bash
# Checks of the web version (phase 1: one code base for desktop and browser). Desktop builds are not affected by any
# of this; run it next to the Windows check after changes to the engine crates or the app's platform code.
#
#   1. facades: files, time and threads only through sysdirs::{vfs, clock, thread} in the engine crates and the app
#      (clippy, only the lints disallowed_methods/disallowed_types, configured in each crate's clippy.toml)
#   2. engine for the browser: cargo check --target wasm32-unknown-unknown of the engine crates without default
#      features (no GPU compute paths, no library, no SQLite)
#   3. app for the browser: cargo check --target wasm32-unknown-unknown -p graineo --no-default-features
#      --features web (reports the error count)
#   4. hevc: no HEIC/HEVC decoder in the browser packages (patent pools): the
#      dependency trees of the interface (wasm32-unknown-unknown) and of the engine worker (wasm32-wasip1-threads) must
#      not contain heifer, libheif, x265, openh264 or other HEVC/H.264 decoder crates. No build, only cargo tree.
#
# usage: scripts/check-web.sh [facades|engine|app|hevc]...   (default: all four)
# env:   CARGO_TARGET_DIR (recommended: an own folder), LOCK (a wrapper that limits parallel cargo runs, optional)
#        CC_wasm32_unknown_unknown: a clang that knows wasm32 (Homebrew LLVM), only needed for C code in step 3
set -u
cd "$(dirname "$0")/.."
LOCK=${LOCK:-}
[ -z "$LOCK" ] && [ -x "$HOME/Apps/baulock.sh" ] && LOCK="$HOME/Apps/baulock.sh"
ENGINE=(-p sysdirs -p photo_meta -p pools -p nn_gpu -p graineo-color -p x3f -p develop -p raw -p rawdev -p masks -p lensprof -p retouch -p hdr -p legacy_names -p gainmap -p engine)
steps=("$@")
[ ${#steps[@]} -eq 0 ] && steps=(facades engine app hevc)
status=0
for step in "${steps[@]}"; do
    case $step in
    facades)
        echo "== facades (clippy)"
        $LOCK cargo clippy -j 4 "${ENGINE[@]}" --lib --bins -- -A clippy::all -A warnings \
            -D clippy::disallowed_methods -D clippy::disallowed_types || status=1
        # the app (a program without a library target; its tests are not checked, like the engine's)
        $LOCK cargo clippy -j 4 -p graineo --bins -- -A clippy::all -A warnings \
            -D clippy::disallowed_methods -D clippy::disallowed_types || status=1
        ;;
    engine)
        echo "== engine for wasm32-unknown-unknown"
        $LOCK cargo check -j 4 --target wasm32-unknown-unknown "${ENGINE[@]}" --no-default-features || status=1
        ;;
    app)
        echo "== app for wasm32-unknown-unknown (web features)"
        out=$(mktemp)
        $LOCK cargo check -j 4 --target wasm32-unknown-unknown -p graineo --no-default-features --features web \
            --message-format short >"$out" 2>&1
        rc=$?
        echo "errors: $(grep -cE ': error(\[|:)' "$out")"
        grep -E '^error: (could not compile|failed to run custom build)' "$out" | sort | uniq -c
        [ $rc -ne 0 ] && status=1
        rm -f "$out"
        ;;
    hevc)
        echo "== no HEIC/HEVC decoder in the browser packages"
        # crate names (as cargo tree prints them) of HEIF/HEVC/H.264 decoders and their bindings
        bad='^(heifer|libheif[-_a-z0-9]*|heif[-_a-z0-9]*|x265[-_a-z0-9]*|openh264[-_a-z0-9]*|[-_a-z0-9]*hevc[-_a-z0-9]*|[-_a-z0-9]*h265[-_a-z0-9]*|[-_a-z0-9]*h264[-_a-z0-9]*|ffmpeg[-_a-z0-9]*|libde265[-_a-z0-9]*|de265[-_a-z0-9]*) v'
        for tree in "wasm32-unknown-unknown -p graineo --no-default-features --features web" \
                    "wasm32-wasip1-threads -p web-app"; do
            # shellcheck disable=SC2086
            list=$(cargo tree --target $tree -e normal,build --prefix none --format '{p}' 2>&1) || { echo "$list" >&2; status=1; continue; }
            hits=$(echo "$list" | grep -E "$bad" | sort -u)
            if [ -n "$hits" ]; then
                echo "FAILED ($tree): HEIF/HEVC decoder in the tree:"; echo "$hits"
                status=1
            else
                echo "ok ($tree): $(echo "$list" | sort -u | wc -l | tr -d ' ') packages, none of them a HEIF/HEVC decoder"
            fi
        done
        ;;
    *) echo "unknown step: $step" >&2; exit 2 ;;
    esac
done
exit $status
