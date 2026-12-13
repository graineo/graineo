// Puts together what is uploaded to Cloudflare (Worker + static assets) from a packed build of the browser version
// (build.sh engine ui pack) and checks it against the delivery rules. Uploads nothing.
//
// usage: node stage.mjs --out <dir> [--demo <dir>] [--keep-from <previous stage dir>] [--keep <n>]
//   --demo       the page folder with pkg/ (default: ../demo next to this folder)
//   --out        stage folder (emptied first): public/ (static assets incl. _headers), worker/ (Worker modules),
//                wrangler.toml (from wrangler.toml.example unless a filled-in wrangler.toml lies next to this script),
//                stage.json (file list, sizes, checks)
//   --keep-from  the stage folder of the release now online: its pages stay reachable under /v/<version>/ and its
//                hashed packages stay in /pkg/ (open tabs of that version still load films and languages on demand)
//   --keep       how many older versions to keep reachable (default 2)
// Exit status 1 if a check fails (errors); warnings are printed and recorded in stage.json.
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { csp, HASHED, MAX_ASSET_BYTES, MAX_ASSET_FILES } from './rules.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const args = parseArgs(process.argv.slice(2));
const demo = path.resolve(args.demo || path.join(HERE, '../demo'));
if (!args.out) die('missing --out <dir>');
const out = path.resolve(args.out);
const keepFrom = args['keep-from'] ? path.resolve(args['keep-from']) : null;
const keep = Number(args.keep ?? 2);
const PAGE_FILES = ['index.html', 'main.js', 'probe.js', 'engine-worker.js', 'io-worker.js', 'ui-worker.js'];
// pages of the site itself, only for the current version (not kept under /v/): /privacy (auto-trailing-slash)
const SITE_FILES = ['privacy.html'];
const errors = [];
const warnings = [];

const manifest = readJson(path.join(demo, 'pkg/manifest.json'));
if (!manifest) die(`no ${path.join(demo, 'pkg/manifest.json')}: build with build.sh engine ui pack first`);

if (out === demo || out.startsWith(demo + path.sep)) die('--out must not be inside the page folder');
fs.rmSync(out, { recursive: true, force: true });
const pub = path.join(out, 'public');
fs.mkdirSync(path.join(pub, 'pkg'), { recursive: true });

// ---- the page and its scripts (revalidated on every visit)
for (const f of PAGE_FILES) copy(path.join(demo, f), path.join(pub, f), true);
for (const f of SITE_FILES) copy(path.join(demo, f), path.join(pub, f), true);

// ---- the packages: precompressed forms always, the raw form only where it fits the per-file limit
for (const key of ['engine', 'engineSimd', 'ui', 'uiJs']) {
  const e = manifest[key];
  if (!e) { errors.push(`manifest: package "${key}" missing (both engine forms, interface and its JS are needed)`); continue; }
  if (!HASHED.test('/pkg/' + e.file)) errors.push(`manifest: ${e.file} has no content hash`);
  const src = path.join(demo, 'pkg', e.file);
  for (const [ext, size] of [['.br', e.br], ['.gz', e.gz]]) {
    if (copy(src + ext, path.join(pub, 'pkg', e.file + ext), true) && fs.statSync(src + ext).size !== size) {
      errors.push(`${e.file}${ext}: size differs from manifest (${fs.statSync(src + ext).size} ≠ ${size})`);
    }
  }
  if (e.raw <= MAX_ASSET_BYTES) copy(src, path.join(pub, 'pkg', e.file), true);
  else warnings.push(`${e.file}: raw ${mb(e.raw)} > 25 MiB, uploaded only as .br/.gz (clients without br/gzip get 406)`);
}

// ---- on-demand data: film data and interface assets, raw + .br + .gz per file
const film = manifest.film;
if (!film) errors.push('manifest: film data missing');
else for (const [rel] of film.files) for (const ext of ['', '.br', '.gz']) {
  copy(path.join(demo, 'pkg', film.dir, rel + ext), path.join(pub, 'pkg', film.dir, rel + ext), ext !== '.gz');
}
const assets = manifest.assets;
if (!assets) errors.push('manifest: interface assets missing');
else for (const rel of assets.files) for (const ext of ['', '.br', '.gz']) {
  copy(path.join(demo, 'pkg', assets.dir, rel + ext), path.join(pub, 'pkg', assets.dir, rel + ext), ext !== '.gz');
}

// ---- manifest, source offer, licences (revalidated)
copy(path.join(demo, 'pkg/manifest.json'), path.join(pub, 'pkg/manifest.json'), true);
if (!copy(path.join(demo, 'pkg/SOURCE.txt'), path.join(pub, 'pkg/SOURCE.txt'), false)) {
  errors.push('pkg/SOURCE.txt missing: pack.py writes it (GPL-3.0: the corresponding source must be named)');
}
copyTree(path.join(demo, 'pkg/licenses'), path.join(pub, 'pkg/licenses'));
for (const f of ['LICENSE', 'THIRD_PARTY.md', 'NOTICE-x3fuse-core.txt', 'GPL-3.0-spektrafilm-rs.txt', 'LGPL-2.1-rawler.txt']) {
  if (!fs.existsSync(path.join(pub, 'pkg/licenses', f))) errors.push(`pkg/licenses/${f} missing`);
}
const source = manifest.source;
if (!source) errors.push('manifest.source missing (pack.py too old)');
else {
  if (/modified/.test(source.build || '')) warnings.push(`build ${source.build}: built from uncommitted changes – the published source may differ`);
  if (/-(test|dev)|\.fast/.test(source.version || '')) warnings.push(`version ${source.version} is a test version`);
  warnings.push(`source offer points to ${source.url} – that tag must exist publicly with crates/web-app before the stable release`);
}

// ---- Content-Security-Policy: the inline scripts of index.html by hash
const page = fs.readFileSync(path.join(pub, 'index.html'), 'utf8');
const inlineHashes = inlineScriptHashes(page);
const policies = { '/': csp(inlineHashes) };
// download counter (worker.js, rules.mjs statsPoint): the interface packages of this and the kept versions
const statsUi = manifest.ui ? ['/pkg/' + manifest.ui.file] : [];

// ---- older versions kept reachable
const kept = [];
if (keepFrom) carryOver(keepFrom);

// ---- generated files: _headers (static assets served without the Worker), Worker config, wrangler.toml
fs.writeFileSync(path.join(pub, '_headers'), headersFile(policies['/']));
const worker = path.join(out, 'worker');
fs.mkdirSync(worker);
for (const f of ['worker.js', 'rules.mjs']) fs.copyFileSync(path.join(HERE, f), path.join(worker, f));
fs.writeFileSync(path.join(worker, 'site-config.mjs'), siteConfig(policies, { version: source?.version || 'unknown', ui: statsUi }));
const toml = fs.existsSync(path.join(HERE, 'wrangler.toml')) ? 'wrangler.toml' : 'wrangler.toml.example';
fs.copyFileSync(path.join(HERE, toml), path.join(out, 'wrangler.toml'));
if (!/binding\s*=\s*"STATS"/.test(fs.readFileSync(path.join(out, 'wrangler.toml'), 'utf8'))) {
  warnings.push(`${toml}: no STATS binding – the download counter is off (then the privacy notice should not mention it)`);
}
if (toml.endsWith('.example')) warnings.push('wrangler.toml from the template (account of the login; a filled-in deploy/wrangler.toml would be used instead)');

// ---- checks over the whole upload
const files = walk(pub);
if (files.length > MAX_ASSET_FILES) errors.push(`${files.length} files > ${MAX_ASSET_FILES} (Workers free plan)`);
for (const f of files) {
  if (f.size > MAX_ASSET_BYTES) errors.push(`${f.rel}: ${mb(f.size)} > 25 MiB per file`);
  if (/(^|\/)\.|\.(map|opt)$|symbols/.test(f.rel)) errors.push(`${f.rel}: not meant for delivery`);
  if (/^pkg\/(engine-worker|engine-worker-simd|graineo_bg|graineo)\.(wasm|js)$/.test(f.rel)) errors.push(`${f.rel}: plain package name`);
}
checkPage();
checkPrivacyPage();

const firstVisit = (manifest.engine?.br || 0) + (manifest.ui?.br || 0) + (manifest.uiJs?.br || 0);
const report = {
  date: new Date().toISOString(), demo, source, firstVisitBr: firstVisit, kept,
  files: files.map((f) => [f.rel, f.size]), total: files.reduce((a, f) => a + f.size, 0), errors, warnings,
  csp: policies,
};
fs.writeFileSync(path.join(out, 'stage.json'), JSON.stringify(report, null, 1));

console.log(`stage: ${out}`);
console.log(`  ${files.length} files, ${mb(report.total)} in public/ (largest: ${largest(files)})`);
for (const key of ['engine', 'engineSimd', 'ui', 'uiJs']) {
  const e = manifest[key];
  if (e) console.log(`  ${key.padEnd(10)} ${e.file.padEnd(40)} raw ${mb(e.raw).padStart(9)}  br ${mb(e.br).padStart(9)}  gz ${mb(e.gz).padStart(9)}`);
}
if (film) console.log(`  film       ${film.dir.padEnd(40)} ${film.files.length} files, br ${mb(film.br)} (on demand)`);
if (assets) console.log(`  assets     ${assets.dir.padEnd(40)} ${assets.files.length} files, br ${mb(assets.br)} (on demand)`);
console.log(`  first visit (Relaxed SIMD engine + interface, br): ${mb(firstVisit)}`);
if (source) console.log(`  version ${source.version}, source ${source.url}, build ${source.build}`);
for (const k of kept) console.log(`  kept reachable: /v/${k}/`);
for (const w of warnings) console.log(`  warning: ${w}`);
for (const e of errors) console.log(`  ERROR: ${e}`);
console.log(errors.length ? `stage: ${errors.length} error(s)` : 'stage: checks passed');
process.exit(errors.length ? 1 : 0);

// ---------------------------------------------------------------- helpers

function checkPage() {
  const main = fs.readFileSync(path.join(pub, 'main.js'), 'utf8');
  const probe = fs.readFileSync(path.join(pub, 'probe.js'), 'utf8');
  // test routes and parameters read local folders, OPFS test files or another engine package: only from
  // 127.0.0.1/localhost. Every query parameter goes through testRoute (main.js) / testParam (probe.js).
  const gate = /const LOCAL = \[[^\]]*'127\.0\.0\.1'[^\]]*\]\.includes\(location\.hostname\);\s*const (testRoute|testParam) = \(name\) => \(LOCAL \? q\.get\(name\) : null\);/;
  for (const [name, text] of [['main.js', main], ['probe.js', probe]]) {
    if (!gate.test(text)) { errors.push(`${name}: query parameters not limited to 127.0.0.1/localhost (const LOCAL … testRoute/testParam)`); continue; }
    // the one other read: a log line telling that test routes are ignored on the host
    const rest = text.replace(gate, '').replace(/!LOCAL && \(q\.get\('test'\) \|\| q\.get\('folder'\)\)/, '');
    for (const m of rest.matchAll(/q\.get\('([^']*)'\)|q\.get\(/g)) errors.push(`${name}: ?${m[1] || '…'}= read without the localhost gate`);
  }
  if (!/privacy/i.test(page + main + probe)) warnings.push('privacy.html is delivered (/privacy), but the page does not link it yet (start screen, About window)');
  if (!/SOURCE\.txt|licenses\//.test(page + main + probe)) warnings.push('the page does not link pkg/SOURCE.txt or the licences (the About window should)');
}

// The privacy notice of the browser version (/privacy): one self-contained page, English and German, no script and
// nothing loaded from anywhere (it is served with the same CSP and COEP as the app).
function checkPrivacyPage() {
  const file = path.join(pub, 'privacy.html');
  if (!fs.existsSync(file)) return; // copy() already reported it
  const html = fs.readFileSync(file, 'utf8');
  if (/<script\b/i.test(html)) errors.push('privacy.html: contains a script');
  if (/<(img|link|iframe|object|embed|audio|video|source)\b|\bsrc\s*=|@import|url\(/i.test(html)) errors.push('privacy.html: loads a resource (it must be self-contained)');
  if (/\son[a-z]+\s*=/i.test(html)) errors.push('privacy.html: inline event handler');
  for (const lang of ['en', 'de']) if (!new RegExp(`<section[^>]*\\blang="${lang}"`).test(html)) errors.push(`privacy.html: no section lang="${lang}"`);
  if (!/Analytics Engine|counts how often/i.test(html)) warnings.push('privacy.html does not mention the download counter');
}

function carryOver(prev) {
  const prevPub = path.join(prev, 'public');
  const prevManifest = readJson(path.join(prevPub, 'pkg/manifest.json'));
  if (!prevManifest) { errors.push(`--keep-from ${prev}: no public/pkg/manifest.json`); return; }
  const label = (prevManifest.source?.version || 'previous').replace(/[^0-9A-Za-z._+-]/g, '_');
  if (label === (source?.version || '')) {
    warnings.push(`--keep-from: previous version has the same number (${label}); not kept under /v/ (roll back with wrangler instead)`);
  } else {
    addVersion(label, prevPub, prevPub);
  }
  // the versions the previous release kept, newest first, up to --keep in all
  const prevReport = readJson(path.join(prev, 'stage.json'));
  for (const older of prevReport?.kept || []) {
    if (kept.length >= keep || kept.includes(older)) continue;
    addVersion(older, path.join(prevPub, 'v', older), prevPub);
  }
}

// /v/<label>/: the version's pages and its pkg/ files without hash; its hashed files join the shared /pkg/
function addVersion(label, from, prevPub) {
  if (kept.length >= keep || !fs.existsSync(path.join(from, 'index.html'))) return;
  const to = path.join(pub, 'v', label);
  for (const f of PAGE_FILES) copy(path.join(from, f), path.join(to, f), true);
  for (const f of ['manifest.json', 'SOURCE.txt']) copy(path.join(from, 'pkg', f), path.join(to, 'pkg', f), false);
  copyTree(path.join(from, 'pkg/licenses'), path.join(to, 'pkg/licenses'));
  for (const f of walk(path.join(prevPub, 'pkg'))) {
    if (HASHED.test('/pkg/' + f.rel.replace(/\.(br|gz)$/, '')) && !fs.existsSync(path.join(pub, 'pkg', f.rel))) copy(f.full, path.join(pub, 'pkg', f.rel), true);
  }
  const html = fs.readFileSync(path.join(to, 'index.html'), 'utf8');
  policies[`/v/${label}/`] = csp(inlineScriptHashes(html));
  const ui = readJson(path.join(from, 'pkg/manifest.json'))?.ui?.file;
  if (ui && !statsUi.includes('/pkg/' + ui)) statsUi.push('/pkg/' + ui);
  kept.push(label);
}

function inlineScriptHashes(html) {
  const out = [];
  for (const m of html.matchAll(/<script(?![^>]*\bsrc=)[^>]*>([\s\S]*?)<\/script>/gi)) {
    out.push('sha256-' + crypto.createHash('sha256').update(m[1], 'utf8').digest('base64'));
  }
  return out;
}

function headersFile(policy) {
  // Only responses of the static assets themselves use this file (/, page scripts); /pkg/* and /v/* go through the
  // Worker, which sets the same headers from rules.mjs. Generated by stage.mjs – do not edit.
  return [
    '# generated by stage.mjs from rules.mjs',
    '/*',
    '  Cross-Origin-Opener-Policy: same-origin',
    '  Cross-Origin-Embedder-Policy: require-corp',
    '  Cross-Origin-Resource-Policy: same-origin',
    '  X-Content-Type-Options: nosniff',
    '  Referrer-Policy: no-referrer',
    `  Content-Security-Policy: ${policy}`,
    '  ! Cache-Control',
    '  Cache-Control: no-cache',
    '',
  ].join('\n');
}

function siteConfig(policies, stats) {
  return `// generated by stage.mjs – Content-Security-Policy per page version (inline scripts by hash); the interface
// packages counted by the download counter and the version of this release (pages under /v/<label>/ count as <label>)
export const STATS = ${JSON.stringify(stats)};
const POLICIES = ${JSON.stringify(policies, null, 1)};
export function cspFor(path) {
  let best = '/';
  for (const prefix of Object.keys(POLICIES)) if (path.startsWith(prefix) && prefix.length > best.length) best = prefix;
  return POLICIES[best];
}
`;
}

function copy(from, to, required) {
  if (!fs.existsSync(from)) {
    if (required) errors.push(`missing: ${path.relative(demo, from) || from}`);
    return false;
  }
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.copyFileSync(from, to);
  return true;
}

function copyTree(from, to) {
  if (!fs.existsSync(from)) { errors.push(`missing: ${from}`); return; }
  for (const f of walk(from)) copy(f.full, path.join(to, f.rel), true);
}

function walk(dir) {
  const out = [];
  if (!fs.existsSync(dir)) return out;
  for (const e of fs.readdirSync(dir, { withFileTypes: true, recursive: true })) {
    if (!e.isFile()) continue;
    const full = path.join(e.parentPath, e.name);
    out.push({ full, rel: path.relative(dir, full).split(path.sep).join('/'), size: fs.statSync(full).size });
  }
  return out.sort((a, b) => a.rel.localeCompare(b.rel));
}

function largest(files) {
  const f = files.reduce((a, b) => (b.size > a.size ? b : a), { size: 0, rel: '-' });
  return `${f.rel} ${mb(f.size)}`;
}

function readJson(p) {
  try { return JSON.parse(fs.readFileSync(p, 'utf8')); } catch (_) { return null; }
}

function mb(n) {
  return `${(n / 1e6).toFixed(2)} MB`;
}

function parseArgs(list) {
  const o = {};
  for (let i = 0; i < list.length; i++) {
    if (!list[i].startsWith('--')) die(`unexpected argument ${list[i]}`);
    o[list[i].slice(2)] = list[i + 1];
    i++;
  }
  return o;
}

function die(msg) {
  console.error('stage: ' + msg);
  process.exit(2);
}
