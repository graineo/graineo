#!/usr/bin/env bash
# Dependency check before a release (advisory only, always exits 0, writes nothing).
#
#  1. Pinned versions in Cargo.lock vs. the newest release on crates.io
#  2. rawler/dnglab: commits on GitHub since the tag of the pinned version (dnglab
#     often fixes cameras without publishing a crate version)
#  3. Age of the bundled lensfun data vs. the newest lensfun change on GitHub
#
# Needs: curl, python3; optional: gh (otherwise unauthenticated GitHub API, 60 requests/hour).
# Usage: scripts/dependency-check.sh
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
UA="graineo-dependency-check"
export ROOT UA

python3 -I - <<'PY'
import datetime, json, os, re, shutil, subprocess, sys, time, urllib.request

root, ua = os.environ["ROOT"], os.environ["UA"]
PKGS = ["rawler", "wgpu", "naga", "egui", "eframe", "tract-core", "tract-onnx",
        "rusqlite", "image", "jxl-oxide", "rayon"]
notes = []


def get(url, headers=None):
    req = urllib.request.Request(url, headers={"User-Agent": ua, **(headers or {})})
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.load(r)


def gh(path):
    """GitHub API: gh if installed and logged in, else unauthenticated."""
    if shutil.which("gh"):
        p = subprocess.run(["gh", "api", path], capture_output=True, text=True)
        if p.returncode == 0:
            return json.loads(p.stdout)
    return get("https://api.github.com/" + path, {"Accept": "application/vnd.github+json"})


def day(s):
    return s[:10] if s else "?"


def parse_ver(v):
    return tuple(int(x) if x.isdigit() else 0 for x in re.split(r"[.+-]", v)[:3])


lock = open(os.path.join(root, "Cargo.lock"), encoding="utf-8").read()
pinned = {}
for m in re.finditer(r'\[\[package\]\]\nname = "([^"]+)"\nversion = "([^"]+)"', lock):
    pinned.setdefault(m.group(1), []).append(m.group(2))

print("1. crates.io (pinned in Cargo.lock vs. newest)")
print(f"   {'package':<12} {'pinned':<10} {'newest':<10} {'released':<11} status")
behind = []
for name in PKGS:
    vers = pinned.get(name)
    if not vers:
        print(f"   {name:<12} (not in Cargo.lock)")
        continue
    cur = max(vers, key=parse_ver)
    try:
        c = get(f"https://crates.io/api/v1/crates/{name}")
        newest = c["crate"]["max_stable_version"] or c["crate"]["max_version"]
        rel = next((v["created_at"] for v in c["versions"] if v["num"] == newest), "")
        status = "current" if parse_ver(cur) >= parse_ver(newest) else "NEWER AVAILABLE"
        if status != "current":
            behind.append(f"{name} {cur} -> {newest}")
        print(f"   {name:<12} {cur:<10} {newest:<10} {day(rel):<11} {status}")
    except Exception as e:  # network or API trouble: report, go on
        print(f"   {name:<12} {cur:<10} (query failed: {e})")
    time.sleep(1)

print("\n2. rawler / dnglab on GitHub")
rawler_far = False
try:
    ver = max(pinned["rawler"], key=parse_ver)
    cmp_ = gh(f"repos/dnglab/dnglab/compare/v{ver}...HEAD?per_page=1")
    ahead = cmp_["ahead_by"]
    # newest commits first (compare lists oldest first and cuts off long ranges)
    commits = list(reversed(gh("repos/dnglab/dnglab/commits?per_page=30")))
    last = commits[-1]["commit"]["committer"]["date"] if commits else ""
    print(f"   pinned rawler {ver}: dnglab main is {ahead} commits ahead of tag v{ver}, last commit {day(last)}")
    rawler_far = ahead >= 50
    pat = re.compile(r"\b(add|adds|added|support|camera|fix|fixes|fixed)\b", re.I)
    titles = [(day(c["commit"]["committer"]["date"]), c["commit"]["message"].splitlines()[0])
              for c in commits[-30:]]
    hits = [t for t in titles if pat.search(t[1])]
    print(f"   last 30 commit titles, filtered by add/support/camera/fix ({len(hits)} of {len(titles)}):")
    for d, t in hits:
        print(f"     {d}  {t[:100]}")
except Exception as e:
    print(f"   query failed: {e}")
    notes.append("dnglab query failed")

print("\n3. lensfun data")
lens_far = False
try:
    out = subprocess.run(["git", "-C", root, "log", "-1", "--format=%cs", "--",
                          "crates/raw/data/lensfun-db.xml.gz"], capture_output=True, text=True).stdout.strip()
    # date of the lensfun commit named in THIRD_PARTY.md (the data state), not of our commit
    tp = open(os.path.join(root, "THIRD_PARTY.md"), encoding="utf-8").read()
    m = re.search(r"lensfun.*?commit ([0-9a-f]{40}), (\d{4}-\d\d-\d\d)", tp)
    ours = m.group(2) if m else out
    latest = gh("repos/lensfun/lensfun/commits?path=data/db&per_page=1")[0]
    ld = day(latest["commit"]["committer"]["date"])
    age = (datetime.date.fromisoformat(ld) - datetime.date.fromisoformat(ours)).days
    print(f"   bundled state {ours}; newest data/db change at lensfun {ld} ({latest['sha'][:7]}); {age} days behind")
    lens_far = age > 30
    if lens_far:
        print("   NOTE: more than 30 days old -> scripts/lensfun-update.py")
except Exception as e:
    print(f"   query failed: {e}")
    notes.append("lensfun query failed")

parts = []
if rawler_far:
    parts.append("rawler: GitHub far ahead of the pinned version (tell the user)")
if lens_far:
    parts.append("lensfun data older than 30 days")
if behind:
    parts.append("newer on crates.io: " + ", ".join(behind))
parts += notes
print("\nResult: " + ("; ".join(parts) if parts else "nothing notable"))
PY
exit 0
