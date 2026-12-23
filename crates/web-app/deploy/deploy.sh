#!/usr/bin/env bash
# Delivery of the browser version to Cloudflare (Worker + static assets). See CHECKLIST.md before a real upload.
#
#   deploy.sh check [--out DIR] [--demo DIR] [--site DIR] [--keep-from DIR] [--browser] [--compare]
#       dry run, uploads nothing: puts the stage together (stage.mjs: file list, sizes, checks against the delivery
#       rules), serves it with the local stand-in (local-host.mjs, 127.0.0.1) and checks headers and packages
#       (smoke.mjs): the site under /, the app under /app/, including the download counter (a stand-in STATS binding;
#       data points in <out>/local-stats.jsonl) and the page-view counter (a stand-in VIEWS binding: a SQLite file
#       <out>/local-views.sqlite with the migration applied; smoke runs carry the header x-graineo-smoke and count nothing).
#       --browser also starts the page in headless Chrome (PUPPETEER_DIR); --compare checks the same
#       requests against demo/server.py. Default --out: a temporary folder (removed afterwards).
#       No analytics script: the checks fail if a file or a policy names the Cloudflare Web Analytics hosts, and a smoke
#       run against a real host fails while Cloudflare still inserts its script at the edge (disable "Web Analytics" of the
#       zone in the dashboard first; until then that check shows the edge insertion).
#   deploy.sh preview|stable --out DIR
#       uploads a checked stage folder with wrangler (preview: preview.graineo.app, stable: graineo.app). Asks before
#       uploading. Needs a Cloudflare login of the person running it (wrangler login); keep the stage folder: it is the
#       --keep-from of the next release.
#   deploy.sh smoke URL [--browser]
#       checks a delivery after uploading (headers, packages, start).
#   deploy.sh rollback preview|stable [VERSION_ID]
#       back to an earlier upload (wrangler rollback; without VERSION_ID wrangler offers the previous one).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
DEMO=$HERE/../demo
SITE=
cmd=${1:-}
shift || true

die() { echo "deploy: $*" >&2; exit 2; }
need_node() { command -v node >/dev/null || die "node not found"; }
wrangler() {
  export WRANGLER_SEND_METRICS=false
  if type -P wrangler >/dev/null; then "$(type -P wrangler)" "$@"; else npx --yes wrangler@4 "$@"; fi
}

case "$cmd" in
  check)
    need_node
    out='' keep='' browser='' compare='' tmp=''
    while [ $# -gt 0 ]; do
      case "$1" in
        --out) out=$2; shift 2 ;;
        --demo) DEMO=$2; shift 2 ;;
        --site) SITE=$2; shift 2 ;;
        --keep-from) keep=$2; shift 2 ;;
        --browser) browser=--browser; shift ;;
        --compare) compare=1; shift ;;
        *) die "unknown option $1" ;;
      esac
    done
    if [ -z "$out" ]; then tmp=$(mktemp -d "${TMPDIR:-/tmp}/graineo-stage.XXXXXX"); out=$tmp/stage; fi
    pids=()
    cleanup() { for p in "${pids[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null || true; done; if [ -n "$tmp" ]; then rm -rf "$tmp"; fi; }
    trap cleanup EXIT
    node "$HERE/stage.mjs" --out "$out" --demo "$DEMO" ${SITE:+--site "$SITE"} ${keep:+--keep-from "$keep"}
    port=$(( 20000 + RANDOM % 20000 ))
    stats=$out/local-stats.jsonl   # next to public/, never uploaded
    views=$out/local-views.sqlite   # page-view counter stand-in (D1), next to public/, never uploaded
    node "$HERE/local-host.mjs" "$out" "$port" --stats "$stats" --views "$views" & pids+=($!)
    cmp_args=()
    if [ -n "$compare" ]; then
      sport=$(( port + 1 ))
      python3 "$DEMO/server.py" "$sport" >/dev/null & pids+=($!)
      cmp_args=(--compare "http://127.0.0.1:$sport/")
    fi
    for _ in $(seq 50); do curl -s -o /dev/null "http://127.0.0.1:$port/" && break; sleep 0.1; done
    node "$HERE/smoke.mjs" "http://127.0.0.1:$port/" $browser ${cmp_args[@]+"${cmp_args[@]}"} --out "$out" --stats "$stats" --views "$views"
    echo "deploy check: stage and local delivery passed${tmp:+ (temporary stage removed)}"
    ;;

  preview|stable)
    out=''
    while [ $# -gt 0 ]; do
      case "$1" in
        --out) out=$2; shift 2 ;;
        *) die "unknown option $1" ;;
      esac
    done
    [ -n "$out" ] && [ -f "$out/stage.json" ] || die "run 'deploy.sh check --out DIR' first and pass the same --out"
    node -e 'const r=require(process.argv[1]); if (r.errors.length) { console.error(r.errors.join("\n")); process.exit(1) }' "$out/stage.json" \
      || die "the stage has errors"
    grep -q '^name = "graineo-web"' "$out/wrangler.toml" || die "wrangler.toml missing in the stage"
    env_args=(--env ''); target=https://graineo.app/   # '' = the top-level (stable) configuration
    [ "$cmd" = preview ] && { env_args=(--env preview); target=https://preview.graineo.app/; }
    echo "upload stage $out to $target ($cmd)?"
    node -e 'const r=require(process.argv[1]); console.log(`  version ${r.source.version}, ${r.files.length} files, source ${r.source.url}`); r.warnings.forEach((w)=>console.log("  warning: "+w))' "$out/stage.json"
    if [ "$cmd" = stable ] && node -e 'process.exit(require(process.argv[1]).impressumPlaceholder ? 0 : 1)' "$out/stage.json"; then
      echo "  The legal notice (impressum) is still a placeholder."
      read -r -p "Impressum noch Platzhalter, trotzdem? type 'placeholder' to continue: " ok
      [ "$ok" = placeholder ] || die "cancelled: fill in site-web-entwurf/impressum.html first"
    fi
    read -r -p "type 'upload' to continue: " answer
    [ "$answer" = upload ] || die "cancelled"
    (cd "$out" && wrangler deploy --dry-run ${env_args[@]+"${env_args[@]}"} >/dev/null) || die "wrangler rejects the configuration"
    (cd "$out" && wrangler deploy ${env_args[@]+"${env_args[@]}"})
    echo "uploaded; now: $0 smoke $target --browser"
    ;;

  smoke)
    need_node
    [ $# -ge 1 ] || die "usage: deploy.sh smoke URL [--browser]"
    node "$HERE/smoke.mjs" "$@"
    ;;

  rollback)
    which=${1:-}; version=${2:-}
    case "$which" in
      stable) (cd "$HERE" && wrangler rollback --name graineo-web ${version:+"$version"}) ;;
      preview) (cd "$HERE" && wrangler rollback --name graineo-web-preview ${version:+"$version"}) ;;
      *) die "usage: deploy.sh rollback preview|stable [VERSION_ID]" ;;
    esac
    ;;

  *)
    sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
    ;;
esac
