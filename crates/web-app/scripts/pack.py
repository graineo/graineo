#!/usr/bin/env python3
"""Delivery form of the browser version (build.sh pack): content-hashed names, precompressed copies, manifest.

usage: pack.py <pkg folder> <film data folder>      env PACK_BROTLI=<quality> (default 11; 9 is much faster for trials)

In <pkg>:
  engine-worker.<hash>.wasm, engine-worker-simd.<hash>.wasm, graineo_bg.<hash>.wasm, graineo.<hash>.js
      each with .br (brotli q11) and .gz (gzip -9) next to it – the server picks one by Accept-Encoding
  assets-<hash>/<path> files the interface loads when needed (other languages, Japanese font; src/web_assets.rs)
  film-<hash>/<path>   the spektrafilm data as single files (+ .br/.gz), fetched only when a film is used
  manifest.json        names and sizes (raw, br, gz) – the start page's progress bar and first-load note read it;
                       revalidated (Cache-Control: no-cache), like SOURCE.txt and licenses/; hashed names are immutable
  SOURCE.txt           version, licence and where the corresponding source of this build is published (GPL-3.0 § 6);
                       also as manifest.source
  licenses/            licence texts of graineo and of the components built into the packages (as the desktop bundles)
env for SOURCE.txt: PACK_SOURCE_URL (default: the public repository), PACK_SOURCE_REF (tag or commit of the published
source; default v<workspace version>)
Older hashed files of the same packages are removed (only this script's own outputs).
"""
import datetime
import gzip
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys

pkg, film_src = sys.argv[1], sys.argv[2]
# packages: (key, plain name built by build.sh, stem, suffix)
PARTS = [
    ('engine', 'engine-worker.wasm', 'engine-worker', '.wasm'),
    ('engineSimd', 'engine-worker-simd.wasm', 'engine-worker-simd', '.wasm'),
    ('ui', 'graineo_bg.wasm', 'graineo_bg', '.wasm'),
    ('uiJs', 'graineo.js', 'graineo', '.js'),
]
HASHED = re.compile(r'^(engine-worker|engine-worker-simd|graineo_bg|graineo)\.[0-9a-f]{12}\.(wasm|js)(\.br|\.gz)?$')


def digest(data):
    return hashlib.sha256(data).hexdigest()[:12]


def compress(path, data):
    """Writes path.br and path.gz (unless up to date) and returns their sizes."""
    br, gz = path + '.br', path + '.gz'
    if not (os.path.exists(br) and os.path.getmtime(br) >= os.path.getmtime(path)):
        subprocess.run(['brotli', '-f', '-q', os.environ.get('PACK_BROTLI', '11'), '-o', br, path], check=True)
    if not (os.path.exists(gz) and os.path.getmtime(gz) >= os.path.getmtime(path)):
        with open(gz, 'wb') as f:
            f.write(gzip.compress(data, 9, mtime=0))
    return os.path.getsize(br), os.path.getsize(gz)


def entry(name, data, br, gz):
    return {'file': name, 'raw': len(data), 'br': br, 'gz': gz}


manifest = {}
keep = set()
for key, plain, stem, suffix in PARTS:
    src = os.path.join(pkg, plain)
    if not os.path.exists(src):
        continue
    data = open(src, 'rb').read()
    name = f'{stem}.{digest(data)}{suffix}'
    out = os.path.join(pkg, name)
    if not os.path.exists(out):
        shutil.copyfile(src, out)
    br, gz = compress(out, data)
    manifest[key] = entry(name, data, br, gz)
    keep.update({name, name + '.br', name + '.gz'})

# film data: one folder named after the hash of all its files (immutable as a whole)
files = []
for root, _, names in os.walk(film_src):
    for n in names:
        if not n.startswith('.'):
            full = os.path.join(root, n)
            files.append((os.path.relpath(full, film_src).replace(os.sep, '/'), full))
files.sort()
h = hashlib.sha256()
for rel, full in files:
    h.update(rel.encode() + b'\0' + open(full, 'rb').read())
film_dir = f'film-{h.hexdigest()[:12]}'
film_out = os.path.join(pkg, film_dir)
film_list, film_br = [], 0
for rel, full in files:
    data = open(full, 'rb').read()
    out = os.path.join(film_out, rel)
    if not os.path.exists(out):
        os.makedirs(os.path.dirname(out), exist_ok=True)
        shutil.copyfile(full, out)
    br, _ = compress(out, data)
    film_br += br
    film_list.append([rel, len(data)])
manifest['film'] = {'dir': film_dir, 'files': film_list, 'raw': sum(s for _, s in film_list), 'br': film_br}
keep.add(film_dir)

# files the interface loads when needed (crates/app/src/web_assets.rs): the other languages, the Japanese font
app = os.path.join(os.path.dirname(os.path.abspath(__file__)), '../../app')
assets = [('locales/' + n, os.path.join(app, 'locales', n)) for n in ('ja-ui.tsv', 'fr-ui.tsv', 'es-ui.tsv')]
assets.append(('fonts/IBMPlexSansJP-Regular.ttf', os.path.join(app, 'assets/fonts/IBMPlexSansJP-Regular.ttf')))
h = hashlib.sha256()
for rel, full in assets:
    h.update(rel.encode() + b'\0' + open(full, 'rb').read())
assets_dir = f'assets-{h.hexdigest()[:12]}'
assets_br = 0
for rel, full in assets:
    data = open(full, 'rb').read()
    out = os.path.join(pkg, assets_dir, rel)
    if not os.path.exists(out):
        os.makedirs(os.path.dirname(out), exist_ok=True)
        shutil.copyfile(full, out)
    assets_br += compress(out, data)[0]
manifest['assets'] = {'dir': assets_dir, 'files': [rel for rel, _ in assets], 'br': assets_br}
keep.add(assets_dir)

# outputs of earlier runs of this script
for n in os.listdir(pkg):
    if n in keep:
        continue
    if HASHED.match(n):
        os.remove(os.path.join(pkg, n))
    elif re.fullmatch(r'(film|assets)-[0-9a-f]{12}', n):
        shutil.rmtree(os.path.join(pkg, n))

# GPL-3.0 § 6: whoever receives the packages (wasm + JS = object code) must be told where the corresponding source is.
# The build's own commit is recorded as a build id; the published source is named by its public tag or commit (the
# public repository has its own history, so a local commit id would not be found there).
root = os.path.normpath(os.path.join(app, '../..'))


def git(*args):
    try:
        return subprocess.run(['git', '-C', root, *args], capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return ''


version = ''
with open(os.path.join(root, 'Cargo.toml')) as f:
    m = re.search(r'^version\s*=\s*"([^"]+)"', f.read(), re.M)
    version = m.group(1) if m else ''
repo = os.environ.get('PACK_SOURCE_URL', 'https://github.com/graineo/graineo').rstrip('/')
ref = os.environ.get('PACK_SOURCE_REF', f'v{version}')
build = git('rev-parse', '--short=12', 'HEAD')
if build and git('status', '--porcelain', '--untracked-files=no'):
    build += '+modified'
source = {'version': version, 'url': f'{repo}/tree/{ref}', 'ref': ref, 'build': build,
          'date': datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%d')}
manifest['source'] = source
with open(os.path.join(pkg, 'SOURCE.txt'), 'w') as f:
    f.write(f"""graineo {version} – browser version

graineo is free software under the GNU General Public License, version 3 only (licenses/LICENSE).
The WebAssembly and JavaScript files of this page are built from the source published at:

  {source['url']}

This includes the browser crate (crates/web-app) with the page, its workers and the build scripts.
Components and their licences: licenses/THIRD_PARTY.md. Film data (spektrafilm, A. Volpato): CC BY-SA 4.0.

Build: {source['date']}, build id {build or 'unknown'}
""")

# licence texts that travel with the packages (the same set the desktop bundles carry, plus those of the vendored
# crates built into the browser packages)
lic_out = os.path.join(pkg, 'licenses')
shutil.rmtree(lic_out, ignore_errors=True)
os.makedirs(lic_out)
licenses = [('LICENSE', 'LICENSE'), ('THIRD_PARTY.md', 'THIRD_PARTY.md'),
            ('third_party/x3fuse-core/LICENSE', 'Apache-2.0-x3fuse-core.txt'),
            ('third_party/x3fuse-core/NOTICE', 'NOTICE-x3fuse-core.txt'),
            ('third_party/x3fuse-core/MODIFICATIONS.md', 'MODIFICATIONS-x3fuse-core.md'),
            ('third_party/spektrafilm-rs/LICENSE', 'GPL-3.0-spektrafilm-rs.txt'),
            ('third_party/egui-wgpu/LICENSE-MIT', 'MIT-egui-wgpu.txt'),
            ('third_party/eframe/LICENSE-MIT', 'MIT-eframe.txt'),
            ('third_party/wgpu-hal/LICENSE.MIT', 'MIT-wgpu-hal.txt')]
lic_dir = os.path.join(root, 'LICENSES')
if os.path.isdir(lic_dir):
    licenses += [(os.path.join('LICENSES', n), n) for n in sorted(os.listdir(lic_dir)) if not n.startswith('.')]
fonts = os.path.join(app, 'assets/fonts')
licenses += [(os.path.relpath(os.path.join(fonts, n), root), n) for n in sorted(os.listdir(fonts))
             if n.startswith('OFL-') or n.startswith('LICENSE-')]
for rel, name in licenses:
    src = os.path.join(root, rel)
    if os.path.exists(src):
        shutil.copyfile(src, os.path.join(lic_out, name))
    else:
        print(f'warning: licence file missing: {rel}', file=sys.stderr)

with open(os.path.join(pkg, 'manifest.json'), 'w') as f:
    json.dump(manifest, f, indent=1)
for key in ('engine', 'engineSimd', 'ui', 'uiJs'):
    if key in manifest:
        e = manifest[key]
        print(f"{key:10} {e['file']:40} {e['raw'] / 1e6:7.2f} MB raw  {e['br'] / 1e6:6.2f} MB br  {e['gz'] / 1e6:6.2f} MB gz")
print(f"assets     {assets_dir:40} {'':16}  {assets_br / 1e6:6.2f} MB br (on demand)")
print(f"film       {film_dir:40} {manifest['film']['raw'] / 1e6:7.2f} MB raw  {film_br / 1e6:6.2f} MB br (on demand)")
first = manifest.get('engine', {}).get('br', 0) + manifest.get('ui', {}).get('br', 0) + manifest.get('uiJs', {}).get('br', 0)
print(f"source     {source['url']}  (build {build})")
print(f'first visit (Relaxed SIMD engine + interface, brotli): {first / 1e6:.2f} MB')
