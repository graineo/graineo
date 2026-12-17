#!/usr/bin/env bash
# Reads the page-view counter (D1 database graineo-views, binding VIEWS) and prints tables: views per day, pages (top 20),
# countries, devices, origin, languages, "app opened" per day. Read only (SELECT); there is no public endpoint.
#
#   stats.sh [--days N] [--host H] [--remote|--local] [--config FILE] [--persist-to DIR] [--sample]
#     --days N        the last N days including today (default 30)
#     --host H        only this host (graineo.app, preview.graineo.app); default all hosts
#     --remote        the real database in Cloudflare (default); uses the login of whoever runs it (wrangler login) and
#                     the D1 block of deploy/wrangler.toml (the filled-in copy of wrangler.toml.example, not committed)
#     --local         the local test database (default folder deploy/.local-d1, not committed); the migration is applied
#                     first (idempotent)
#     --config FILE   wrangler configuration with the D1 binding (default: deploy/wrangler.toml)
#     --persist-to D  folder of the local test database (--local)
#     --downloads     instead of the page views: the downloads of the desktop app (/download/<platform>, Analytics Engine dataset
#                     graineo_web, read through the SQL API): by platform and version, by country, per day. Needs
#                     CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN (token with Account Analytics: Read) in the environment.
#     --dataset D     with --downloads: dataset (default graineo_web; the preview channel counts into graineo_web_preview)
#     --sample        --local only: first fills the local database with made-up page views (test of this script)
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
die() { echo "stats: $*" >&2; exit 2; }
command -v node >/dev/null || die "node not found"
export WRANGLER_SEND_METRICS=false
wrangler() { if type -P wrangler >/dev/null; then "$(type -P wrangler)" "$@"; else npx --yes wrangler@4 "$@"; fi; }

days=30 host='' mode=remote config='' persist="$HERE/.local-d1" sample='' downloads='' dataset=graineo_web
while [ $# -gt 0 ]; do
  case "$1" in
    --days) days=${2:?--days needs a number}; shift 2 ;;
    --host) host=${2:?--host needs a name}; shift 2 ;;
    --remote) mode=remote; shift ;;
    --local) mode=local; shift ;;
    --config) config=${2:?--config needs a file}; shift 2 ;;
    --persist-to) persist=${2:?--persist-to needs a folder}; shift 2 ;;
    --sample) sample=1; shift ;;
    --downloads) downloads=1; shift ;;
    --dataset) dataset=${2:?--dataset needs a name}; shift 2 ;;
    -h|--help) sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown option $1 (see --help)" ;;
  esac
done
if [ -n "$downloads" ]; then
  command -v curl >/dev/null || die "curl not found"
  [ -n "${CLOUDFLARE_ACCOUNT_ID:-}" ] && [ -n "${CLOUDFLARE_API_TOKEN:-}" ] || die "--downloads needs CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN (Account Analytics: Read)"
  queries=$(node "$HERE/stats.mjs" downloads-sql --days "$days" --dataset "$dataset") || exit 2
  count=$(node -e 'console.log(JSON.parse(process.argv[1]).length)' "$queries")
  echo "app downloads, last $days day(s) (dataset $dataset)"; echo
  answers=()
  for i in $(seq 0 $((count - 1))); do
    q=$(node -e 'process.stdout.write(JSON.parse(process.argv[1])[Number(process.argv[2])])' "$queries" "$i")
    # the token goes through a config on stdin, not onto the command line (where `ps` would show it)
    a=$(printf 'header = "Authorization: Bearer %s"\n' "$CLOUDFLARE_API_TOKEN" | curl -sS --fail-with-body --config - \
        "https://api.cloudflare.com/client/v4/accounts/$CLOUDFLARE_ACCOUNT_ID/analytics_engine/sql" --data "$q") || { echo "$a" >&2; die "the SQL API call failed"; }
    # the API answers with pretty-printed JSON over several lines: one compact line per answer
    answers+=("$(printf '%s' "$a" | node -e 'process.stdout.write(JSON.stringify(JSON.parse(require("fs").readFileSync(0,"utf8"))))')")
  done
  printf '%s\n' "${answers[@]}" | node -e 'const l=require("fs").readFileSync(0,"utf8").split("\n").filter(Boolean).map((x)=>JSON.parse(x));process.stdout.write(JSON.stringify(l))' | node "$HERE/stats.mjs" downloads-format
  exit 0
fi
[ -z "$sample" ] || [ "$mode" = local ] || die "--sample works with --local only"
sql=$(node "$HERE/stats.mjs" sql --days "$days" ${host:+--host "$host"}) || exit 2

tmp=$(mktemp -d "${TMPDIR:-/tmp}/graineo-stats.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
if [ -z "$config" ]; then
  if [ -f "$HERE/wrangler.toml" ] && grep -q '^\[\[d1_databases\]\]' "$HERE/wrangler.toml"; then
    config=$HERE/wrangler.toml
  elif [ "$mode" = local ]; then
    # no filled-in configuration: a throw-away one for the local test database (the id is not used locally)
    config=$tmp/wrangler.toml
    printf 'name = "graineo-web"\ncompatibility_date = "2026-12-01"\n[[d1_databases]]\nbinding = "VIEWS"\ndatabase_name = "graineo-views"\ndatabase_id = "00000000-0000-0000-0000-000000000000"\nmigrations_dir = "%s"\n' "$HERE/migrations" > "$config"
  else
    die "no D1 block in deploy/wrangler.toml: copy wrangler.toml.example to wrangler.toml, enable the [[d1_databases]] block and fill in the id"
  fi
fi
[ -f "$config" ] || die "no such configuration: $config"
if [ "$mode" = remote ] && grep -q '<id printed by' "$config"; then die "$config still has the placeholder database id"; fi

args=(d1 execute graineo-views --config "$config")
if [ "$mode" = local ]; then
  args+=(--local --persist-to "$persist")
  wrangler d1 migrations apply graineo-views --config "$config" --local --persist-to "$persist" >/dev/null 2>&1 || die "could not apply the migration to the local database"
  if [ -n "$sample" ]; then
    node "$HERE/stats.mjs" sample > "$tmp/sample.sql"
    wrangler "${args[@]}" --file "$tmp/sample.sql" >/dev/null 2>&1 || die "could not insert the sample data"
  fi
else
  args+=(--remote)
fi
where=$mode; [ -z "$host" ] || where="$mode, host $host"
echo "page views, last $days day(s) ($where)"; echo
wrangler "${args[@]}" --json --command "$sql" 2>"$tmp/err" > "$tmp/out.json" || { cat "$tmp/err" >&2; cat "$tmp/out.json" >&2; die "wrangler failed"; }
node "$HERE/stats.mjs" format < "$tmp/out.json"
