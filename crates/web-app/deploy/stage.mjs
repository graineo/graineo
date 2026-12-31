// Puts together what is uploaded to Cloudflare (Worker + static assets) from a packed build of the browser version
// (build.sh engine ui pack) and the site, and checks it against the delivery rules. Uploads nothing.
// One host: the site (--site) goes to public/, the web app (--demo) to public/app/.
//
// usage: node stage.mjs --out <dir> [--demo <dir>] [--site <dir>] [--keep-from <previous stage dir>] [--keep <n>]
//   --demo       the page folder with pkg/ (default: ../demo next to this folder); becomes public/app/
//   --site       the site folder (default: site-web-entwurf/ in the repository); only what belongs on the site is taken
//                (see SITE_* below), never notes, scripts or generator inputs
//   --out        stage folder (emptied first): public/ (static assets incl. _headers), worker/ (Worker modules),
//                wrangler.toml (from wrangler.toml.example unless a filled-in wrangler.toml lies next to this script),
//                stage.json (file list, sizes, checks)
//   --keep-from  the stage folder of the release now online: its app pages stay reachable under /app/v/<version>/ and
//                its hashed packages stay in /app/pkg/ (open tabs of that version still load films and languages on demand)
//   --keep       how many older versions to keep reachable (default 2)
//   No analytics script: page views are counted by the Worker (views.mjs). The stage makes sure that no file and no
//   Content-Security-Policy names the Cloudflare Web Analytics hosts (it is switched off in the dashboard).
// Exit status 1 if a check fails (errors); warnings are printed and recorded in stage.json.
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { csp, HASHED, HSTS, MAX_ASSET_BYTES, MAX_ASSET_FILES, PERMISSIONS_POLICY, siteCsp } from './rules.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const args = parseArgs(process.argv.slice(2));
const demo = path.resolve(args.demo || path.join(HERE, '../demo'));
if (!args.out) die('missing --out <dir>');
const out = path.resolve(args.out);
const site = path.resolve(args.site || path.join(HERE, '../../../site-web-entwurf'));
const keepFrom = args['keep-from'] ? path.resolve(args['keep-from']) : null;
const keep = Number(args.keep ?? 2);
// Cloudflare Web Analytics is switched off: no file and no policy of ours may name its hosts
const BEACON_ANY = /cloudflareinsights/i;
let impressumPlaceholder = false;
const PAGE_FILES = ['index.html', 'main.js', 'wheel-kind.js', 'probe.js', 'engine-worker.js', 'io-worker.js', 'ui-worker.js'];
// What of the site folder is delivered: the pages, the style and script of the site, fonts and images, the help pages
// with their scripts (search data suche*.js is generated from nav.json, which stays out).
const SITE_TOP = /^favicon\.ico$|^[a-z0-9-]+\.html$|^seite\.(css|js)$/;
// More languages (site-web-entwurf/sprachen.json, scripts/site-lang.py): the pages of a language live under its path
// prefix (en/ ...) with the same file names; its help search data (hilfe/suche*.js) is generated per language.
const SITE_LANGS = readJson(path.join(site, 'sprachen.json'))?.langs || {};
// only languages marked live (sprachen.json) are delivered: a language in translation stays off the site
const LANG_DIRS = Object.entries(SITE_LANGS).filter(([, l]) => l.prefix && l.live).map(([code, l]) => ({ code, dir: l.prefix.replace(/\/$/, '') }));
const SITE_DIRS = { fonts: /\.(woff2|txt)$/, img: /\.(jpg|png|svg)$/, hilfe: /^[a-z0-9-]+\.html$|^(hilfe\.(js|css)|suche(-text)?\.js)$/ };
// The articles (generated, German only) with their pictures and films; there is no folder while none is online.
if (fs.existsSync(path.join(site, 'artikel'))) SITE_DIRS.artikel = /^[a-z0-9-]+\.(html|webp|jpg|png|mp4|webm)$|^artikel\.(css|js)$|^feed\.xml$/;
const errors = [];
const warnings = [];
for (const { dir } of LANG_DIRS) SITE_DIRS[dir] = /^[a-z0-9-]+\.html$|^suche(-text)?\.js$/;

const manifest = readJson(path.join(demo, 'pkg/manifest.json'));
if (!manifest) die(`no ${path.join(demo, 'pkg/manifest.json')}: build with build.sh engine ui pack first`);

if (out === demo || out.startsWith(demo + path.sep)) die('--out must not be inside the page folder');
fs.rmSync(out, { recursive: true, force: true });
const pub = path.join(out, 'public');
const app = path.join(pub, 'app'); // the web app: https://graineo.app/app/
fs.mkdirSync(path.join(app, 'pkg'), { recursive: true });

// ---- the site (under /): only the listed kinds of files
copySite();

// ---- the app page and its scripts (revalidated on every visit)
for (const f of PAGE_FILES) copy(path.join(demo, f), path.join(app, f), true);

// ---- the packages: precompressed forms always, the raw form only where it fits the per-file limit
for (const key of ['engine', 'engineSimd', 'ui', 'uiJs']) {
  const e = manifest[key];
  if (!e) { errors.push(`manifest: package "${key}" missing (both engine forms, interface and its JS are needed)`); continue; }
  if (!HASHED.test('/app/pkg/' + e.file)) errors.push(`manifest: ${e.file} has no content hash`);
  const src = path.join(demo, 'pkg', e.file);
  for (const [ext, size] of [['.br', e.br], ['.gz', e.gz]]) {
    if (copy(src + ext, path.join(app, 'pkg', e.file + ext), true) && fs.statSync(src + ext).size !== size) {
      errors.push(`${e.file}${ext}: size differs from manifest (${fs.statSync(src + ext).size} ≠ ${size})`);
    }
  }
  if (e.raw <= MAX_ASSET_BYTES) copy(src, path.join(app, 'pkg', e.file), true);
  else warnings.push(`${e.file}: raw ${mb(e.raw)} > 25 MiB, uploaded only as .br/.gz (clients without br/gzip get 406)`);
}

// ---- on-demand data: film data and interface assets, raw + .br + .gz per file
const film = manifest.film;
if (!film) errors.push('manifest: film data missing');
else for (const [rel] of film.files) for (const ext of ['', '.br', '.gz']) {
  copy(path.join(demo, 'pkg', film.dir, rel + ext), path.join(app, 'pkg', film.dir, rel + ext), ext !== '.gz');
}
const assets = manifest.assets;
if (!assets) errors.push('manifest: interface assets missing');
else for (const rel of assets.files) for (const ext of ['', '.br', '.gz']) {
  copy(path.join(demo, 'pkg', assets.dir, rel + ext), path.join(app, 'pkg', assets.dir, rel + ext), ext !== '.gz');
}

// ---- manifest, source offer, licences (revalidated)
copy(path.join(demo, 'pkg/manifest.json'), path.join(app, 'pkg/manifest.json'), true);
if (!copy(path.join(demo, 'pkg/SOURCE.txt'), path.join(app, 'pkg/SOURCE.txt'), false)) {
  errors.push('pkg/SOURCE.txt missing: pack.py writes it (GPL-3.0: the corresponding source must be named)');
}
copyTree(path.join(demo, 'pkg/licenses'), path.join(app, 'pkg/licenses'));
for (const f of ['LICENSE', 'THIRD_PARTY.md', 'NOTICE-x3fuse-core.txt', 'GPL-3.0-spektrafilm-rs.txt', 'LGPL-2.1-rawler.txt']) {
  if (!fs.existsSync(path.join(app, 'pkg/licenses', f))) errors.push(`pkg/licenses/${f} missing`);
}
const source = manifest.source;
if (!source) errors.push('manifest.source missing (pack.py too old)');
else {
  if (/modified/.test(source.build || '')) warnings.push(`build ${source.build}: built from uncommitted changes – the published source may differ`);
  if (/-(test|dev)|\.fast/.test(source.version || '')) warnings.push(`version ${source.version} is a test version`);
  warnings.push(`source offer points to ${source.url} – that tag must exist publicly with crates/web-app before the stable release`);
}

// ---- Content-Security-Policy: the inline scripts of index.html by hash
const appIndex = path.join(app, 'index.html');
const page = fs.readFileSync(appIndex, 'utf8');
const inlineHashes = inlineScriptHashes(page);
const policies = { '/app/': csp(inlineHashes) };
// download counter (worker.js, rules.mjs statsPoint): the interface packages of this and the kept versions
const statsUi = manifest.ui ? ['/app/pkg/' + manifest.ui.file] : [];

// ---- older versions kept reachable
const kept = [];
if (keepFrom) carryOver(keepFrom);

// ---- pages (counted by the Worker) and the paths the Worker runs first for
const { pages, workerFirst } = pagePatterns();

// ---- generated files: _headers (static assets served without the Worker), Worker config, wrangler.toml
fs.writeFileSync(path.join(pub, '_headers'), headersFile(policies['/app/']));
const worker = path.join(out, 'worker');
fs.mkdirSync(worker);
for (const f of ['worker.js', 'rules.mjs', 'views.mjs', 'download.mjs']) fs.copyFileSync(path.join(HERE, f), path.join(worker, f));
fs.writeFileSync(path.join(worker, 'site-config.mjs'), siteConfig(policies, { version: source?.version || 'unknown', ui: statsUi }, pages));
copyTree(path.join(HERE, 'migrations'), path.join(out, 'migrations'));
const toml = fs.existsSync(path.join(HERE, 'wrangler.toml')) ? 'wrangler.toml' : 'wrangler.toml.example';
// the Worker runs first for the HTML pages too (to count page views): the pattern list is made from the staged files
fs.writeFileSync(path.join(out, 'wrangler.toml'), fs.readFileSync(path.join(HERE, toml), 'utf8').replace(/^run_worker_first\s*=\s*\[[^\]]*\]/gm, `run_worker_first = ${JSON.stringify(workerFirst)}`));
const tomlText = fs.readFileSync(path.join(out, 'wrangler.toml'), 'utf8');
// the anonymous download counter may be bound (STATS); the binding must be the counter only: no personal fields
if (/analytics_engine_datasets/.test(tomlText) && !/binding\s*=\s*"STATS"/.test(tomlText)) errors.push(`${toml}: an analytics binding other than the anonymous counter STATS`);
if (!/binding\s*=\s*"STATS"/.test(tomlText)) warnings.push(`${toml}: no STATS binding – the download counter is off (then the privacy notice should not mention it)`);
// page-view counter (D1, binding VIEWS): optional, then the Worker counts nothing; the binding must be that table only
if (/d1_databases/.test(tomlText) && !/binding\s*=\s*"VIEWS"/.test(tomlText)) errors.push(`${toml}: a D1 binding other than the page-view counter VIEWS`);
if (!/^\s*binding\s*=\s*"VIEWS"/m.test(tomlText)) warnings.push(`${toml}: no VIEWS binding – page views are not counted (then the privacy notice should not claim it)`);
if (workerFirst.length > 100) errors.push(`run_worker_first has ${workerFirst.length} patterns > 100 (Cloudflare limit)`);
if (!/run_worker_first\s*=\s*\[[^\]]*"\/app\/pkg\/\*"/.test(tomlText)) errors.push(`${toml}: run_worker_first does not name /app/pkg/*`);
if (toml.endsWith('.example')) warnings.push('wrangler.toml from the template (account of the login; a filled-in deploy/wrangler.toml would be used instead)');

// ---- checks over the whole upload
const files = walk(pub);
if (files.length > MAX_ASSET_FILES) errors.push(`${files.length} files > ${MAX_ASSET_FILES} (Workers free plan)`);
for (const f of files) {
  if (f.size > MAX_ASSET_BYTES) errors.push(`${f.rel}: ${mb(f.size)} > 25 MiB per file`);
  if (/(^|\/)\.|\.(map|opt)$|symbols/.test(f.rel)) errors.push(`${f.rel}: not meant for delivery`);
  if (/^app\/pkg\/(engine-worker|engine-worker-simd|graineo_bg|graineo)\.(wasm|js)$/.test(f.rel)) errors.push(`${f.rel}: plain package name`);
}
checkPage();
checkSite();

const firstVisit = (manifest.engine?.br || 0) + (manifest.ui?.br || 0) + (manifest.uiJs?.br || 0);
const report = {
  date: new Date().toISOString(), demo, source, impressumPlaceholder, firstVisitBr: firstVisit, kept,
  files: files.map((f) => [f.rel, f.size]), total: files.reduce((a, f) => a + f.size, 0), errors, warnings,
  csp: policies, webAnalytics: 'none (page views counted by the Worker)',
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
console.log(`  site: ${files.filter((f) => !f.rel.startsWith('app/') && !f.rel.startsWith('_')).length} files; app: ${files.filter((f) => f.rel.startsWith('app/')).length} files`);
console.log('  web analytics: none (page views are counted by the Worker; no policy names a Cloudflare analytics host)');
console.log(`  first visit (Relaxed SIMD engine + interface, br): ${mb(firstVisit)}`);
if (source) console.log(`  version ${source.version}, source ${source.url}, build ${source.build}`);
for (const k of kept) console.log(`  kept reachable: /app/v/${k}/`);
for (const w of warnings) console.log(`  warning: ${w}`);
for (const e of errors) console.log(`  ERROR: ${e}`);
console.log(errors.length ? `stage: ${errors.length} error(s)` : 'stage: checks passed');
process.exit(errors.length ? 1 : 0);

// ---------------------------------------------------------------- helpers

function checkPage() {
  const main = fs.readFileSync(path.join(app, 'main.js'), 'utf8');
  const probe = fs.readFileSync(path.join(app, 'probe.js'), 'utf8');
  // test routes and parameters read local folders, OPFS test files or another engine package: only from
  // 127.0.0.1/localhost. Every query parameter goes through testRoute (main.js) / testParam (probe.js).
  const gate = /const LOCAL = \[[^\]]*'127\.0\.0\.1'[^\]]*\]\.includes\(location\.hostname\);\s*const (testRoute|testParam) = \(name\) => \(LOCAL \? q\.get\(name\) : null\);/;
  for (const [name, text] of [['main.js', main], ['probe.js', probe]]) {
    if (!gate.test(text)) { errors.push(`${name}: query parameters not limited to 127.0.0.1/localhost (const LOCAL … testRoute/testParam)`); continue; }
    // the one other read: a log line telling that test routes are ignored on the host
    const rest = text.replace(gate, '').replace(/!LOCAL && \(q\.get\('test'\) \|\| q\.get\('folder'\)\)/, '');
    for (const m of rest.matchAll(/q\.get\('([^']*)'\)|q\.get\(/g)) errors.push(`${name}: ?${m[1] || '…'}= read without the localhost gate`);
  }
  if (/['"`]\/privacy\b/.test(page + main + probe)) warnings.push('the app page links /privacy: the privacy notice is /datenschutz (site)');
  // About window ("Licences and trademarks"): the link to the source of this very package (the page resolves the
  // token "source:" to manifest.source.url) and to the licence texts (pkg/licenses/…); the strings live in the
  // interface package (wasm) and in main.js
  // the raw file is not staged when it exceeds the per-file limit (only .br/.gz), so read it from the build folder
  const uiFile = manifest.ui && [path.join(app, 'pkg', manifest.ui.file), path.join(demo, 'pkg', manifest.ui.file)].find((f) => fs.existsSync(f));
  const uiWasm = uiFile ? fs.readFileSync(uiFile) : Buffer.alloc(0);
  if (!main.includes("'source:'")) warnings.push("main.js does not resolve the link token 'source:' (About window: source code of this version)");
  if (!uiWasm.includes('pkg/licenses/THIRD_PARTY.md') || !uiWasm.includes('source:')) {
    warnings.push('the interface package has no links to the source code and the licence texts in the About window (outdated build; rebuild before the release)');
  }
  if (!fs.existsSync(path.join(app, 'pkg/licenses/THIRD_PARTY.md'))) errors.push('pkg/licenses/THIRD_PARTY.md missing (target of the licence link)');
}

// The site: nothing may be loaded from another host (everything comes from graineo.app itself),
// the pages the app links to must exist, and nothing of the app's name space may be taken by the site.
function checkSite() {
  for (const f of files) {
    if (!/\.html$/.test(f.rel)) continue;
    const html = fs.readFileSync(f.full, 'utf8');
    const foreign = /<(script|link|img|iframe|video|audio|source|embed|object)\b[^>]*\b(src|href|data)\s*=\s*["']?(https?:)?\/\/[^"'\s>]+/gi;
    for (const m of html.matchAll(foreign)) {
      if (/<link\b[^>]*\brel=["']?(canonical|alternate)/i.test(m[0])) continue;
      errors.push(`${f.rel}: loads from another address: ${m[0].slice(0, 100)}`);
    }
    if (/@import|url\(\s*["']?https?:/i.test(html)) errors.push(`${f.rel}: loads a resource from another address (CSS)`);
    if (/<meta\b[^>]*\bdata-draft\b/i.test(html)) errors.push(`${f.rel}: is a draft (preview of the articles), not for the site`);
    if (BEACON_ANY.test(html)) errors.push(`${f.rel}: mentions the analytics host (Web Analytics is off: no page may carry its script)`);
  }
  // no delivered file (pages, scripts, workers, data) names the analytics host
  for (const f of files) {
    if (/\.html$/.test(f.rel) || /^_/.test(f.rel)) continue;
    if (!/\.(js|mjs|css|json|txt|md|svg)$/.test(f.rel)) continue;
    if (BEACON_ANY.test(fs.readFileSync(f.full, 'utf8'))) errors.push(`${f.rel}: mentions the analytics host`);
  }
  for (const [k, v] of Object.entries(policies)) {
    if (BEACON_ANY.test(v)) errors.push(`CSP of ${k}: names the analytics hosts (Web Analytics is off: the policy must not open them)`);
  }
  if (BEACON_ANY.test(fs.readFileSync(path.join(pub, '_headers'), 'utf8'))) errors.push('_headers: names the analytics hosts');
  for (const f of files.filter((x) => /\.css$/.test(x.rel))) {
    if (/@import|url\(\s*["']?(https?:)?\/\//i.test(fs.readFileSync(f.full, 'utf8'))) errors.push(`${f.rel}: loads a resource from another address`);
  }
  // legal notice: the draft still holds placeholders ({{NAME}} …); fine for a preview, not for the stable release
  for (const imp of files.filter((f) => /(^|\/)impressum\.html$/.test(f.rel))) {
    if (/\{\{[A-Z_]+\}\}/.test(fs.readFileSync(imp.full, 'utf8'))) {
      impressumPlaceholder = true;
      warnings.push(`${imp.rel}: placeholder (name, address and contact still open) – stable asks before uploading`);
    }
  }
  for (const need of ['index.html', 'datenschutz.html', 'impressum.html', 'hilfe.html', 'seite.css', 'seite.js', 'hilfe/hilfe.js', 'hilfe/suche.js', 'hilfe/suche-text.js']) {
    if (!files.some((f) => f.rel === need)) errors.push(`site: ${need} missing`);
  }
  // other languages: the same core pages, the search data, <html lang>, and every hreflang/canonical points to a page that exists
  const rels = new Set(files.map((f) => f.rel));
  const pageOfUrl = (u) => { const p = u.replace(/^https?:\/\/[^/]+/, '').replace(/^\//, ''); return p === '' || p.endsWith('/') ? p + 'index.html' : /\.xml$/.test(p) ? p : p + '.html'; };
  for (const { code, dir } of LANG_DIRS) {
    for (const need of ['index.html', 'datenschutz.html', 'impressum.html', 'hilfe.html', 'hilfe/suche.js', 'hilfe/suche-text.js']) {
      if (!rels.has(`${dir}/${need}`)) errors.push(`site: ${dir}/${need} missing (language ${code})`);
    }
  }
  for (const f of files.filter((x) => /\.html$/.test(x.rel))) {
    const html = fs.readFileSync(f.full, 'utf8');
    const own = LANG_DIRS.find(({ dir }) => f.rel.startsWith(dir + '/'));
    const want = own ? own.code : (readJson(path.join(site, 'sprachen.json'))?.default || 'de');
    if (LANG_DIRS.length && !new RegExp(`<html lang="${want}"`).test(html)) errors.push(`${f.rel}: <html lang> is not "${want}"`);
    for (const m of html.matchAll(/<link rel="(?:alternate|canonical)"[^>]*\bhref="([^"]+)"/g)) {
      if (!rels.has(pageOfUrl(m[1]))) errors.push(`${f.rel}: ${m[0].slice(0, 90)} points to a page that is not delivered`);
    }
  }
}

function carryOver(prev) {
  const prevPub = path.join(prev, 'public');
  const prevApp = path.join(prevPub, 'app');
  const prevManifest = readJson(path.join(prevApp, 'pkg/manifest.json'));
  if (!prevManifest) { errors.push(`--keep-from ${prev}: no public/app/pkg/manifest.json`); return; }
  const label = (prevManifest.source?.version || 'previous').replace(/[^0-9A-Za-z._+-]/g, '_');
  if (label === (source?.version || '')) {
    warnings.push(`--keep-from: previous version has the same number (${label}); not kept under /app/v/ (roll back with wrangler instead)`);
  } else {
    addVersion(label, prevApp, prevApp);
  }
  // the versions the previous release kept, newest first, up to --keep in all
  const prevReport = readJson(path.join(prev, 'stage.json'));
  for (const older of prevReport?.kept || []) {
    if (kept.length >= keep || kept.includes(older)) continue;
    addVersion(older, path.join(prevApp, 'v', older), prevApp);
  }
}

// /app/v/<label>/: the version's pages and its pkg/ files without hash; its hashed files join the shared /app/pkg/
function addVersion(label, from, prevApp) {
  if (kept.length >= keep || !fs.existsSync(path.join(from, 'index.html'))) return;
  const to = path.join(app, 'v', label);
  for (const f of PAGE_FILES) copy(path.join(from, f), path.join(to, f), true);
  for (const f of ['manifest.json', 'SOURCE.txt']) copy(path.join(from, 'pkg', f), path.join(to, 'pkg', f), false);
  copyTree(path.join(from, 'pkg/licenses'), path.join(to, 'pkg/licenses'));
  for (const f of walk(path.join(prevApp, 'pkg'))) {
    if (HASHED.test('/app/pkg/' + f.rel.replace(/\.(br|gz)$/, '')) && !fs.existsSync(path.join(app, 'pkg', f.rel))) copy(f.full, path.join(app, 'pkg', f.rel), true);
  }
  policies[`/app/v/${label}/`] = csp(inlineScriptHashes(fs.readFileSync(path.join(to, 'index.html'), 'utf8')));
  const ui = readJson(path.join(from, 'pkg/manifest.json'))?.ui?.file;
  if (ui && !statsUi.includes('/app/pkg/' + ui)) statsUi.push('/app/pkg/' + ui);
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
  // Only responses of the static assets themselves use this file (the site, the app page and its scripts); the app's
  // /app/pkg/* and /app/v/* go through the Worker, which sets the same headers from rules.mjs. Generated by stage.mjs –
  // do not edit. Cloudflare ADDS the headers of every matching block, so the two blocks share nothing: the first
  // (everything) carries what is true everywhere, the second only what is true for the app. No CSP and no COEP in the
  // first block (two CSPs would intersect, a repeated value would read "a, a").
  return [
    '# generated by stage.mjs from rules.mjs',
    '# everything: the site and the app',
    '/*',
    '  X-Content-Type-Options: nosniff',
    '  Referrer-Policy: no-referrer',
    `  Strict-Transport-Security: ${HSTS}`,
    `  Permissions-Policy: ${PERMISSIONS_POLICY}`,
    `  Content-Security-Policy: ${siteCsp()}`,
    '',
    '# the web app only: cross-origin isolation for the wasm threads, and its CSP',
    '/app/*',
    '  ! Content-Security-Policy', // detach the site's CSP of the first block; the app's own follows
    '  Cross-Origin-Opener-Policy: same-origin',
    '  Cross-Origin-Embedder-Policy: require-corp',
    '  Cross-Origin-Resource-Policy: same-origin',
    `  Content-Security-Policy: ${policy}`,
    '  ! Cache-Control',
    '  Cache-Control: no-cache',
    '',
  ].join('\n');
}

// The pages of the site and the app page as the URLs the visitor sees (auto-trailing-slash: /name for name.html), and the
// run_worker_first list: the Worker's own paths (packages, kept versions) and every page – but no asset next to a page
// (css, js, fonts, images stay served straight from the static assets, without a Worker request).
function pagePatterns() {
  const staged = walk(pub).map((f) => f.rel).filter((r) => !r.startsWith('app/v/'));
  const pages = [];
  const list = ['/app/pkg/*', '!/app/pkg/manifest.json', '!/app/pkg/SOURCE.txt', '!/app/pkg/licenses/*', '/app/v/*', '/download/*'];
  const dirs = new Map(); // folder of the site holding pages -> extensions of its other files
  for (const rel of staged) {
    const dir = path.posix.dirname(rel);
    if (dir === 'app' || dir.startsWith('app/')) { if (rel === 'app/index.html') pages.push('/app/'); continue; }
    if (rel === 'index.html') pages.push('/');
    else if (rel.endsWith('/index.html')) pages.push('/' + rel.slice(0, -11)); // the start page of a language: /en (the counter drops the slash)
    else if (rel.endsWith('.html')) pages.push('/' + rel.slice(0, -5));
    if (dir !== '.') dirs.set(dir, dirs.get(dir) || new Set());
    if (dir !== '.' && !rel.endsWith('.html')) dirs.get(dir).add(path.posix.extname(rel));
  }
  list.push('/', '/app/', ...pages.filter((p) => p !== '/' && p !== '/app/' && !p.slice(1).includes('/')));
  const withPages = [...dirs.keys()].filter((dir) => pages.some((p) => p.startsWith(`/${dir}/`))); // only folders with pages (hilfe/), not fonts/ or img/
  // a folder below another one with pages (en/hilfe under en) is covered by the outer pattern ("*" crosses slashes; a
  // rule that another makes redundant is an error in wrangler): its asset extensions are excluded at the outer one
  const outer = (dir) => withPages.find((o) => o !== dir && dir.startsWith(`${o}/`));
  for (const dir of dirs.keys()) { // folders without pages too (pictures and films of an article)
    const o = outer(dir);
    if (o) for (const e of dirs.get(dir)) dirs.get(o).add(e);
  }
  for (const dir of withPages) {
    if (outer(dir)) continue;
    list.push(`/${dir}/*`, ...[...dirs.get(dir)].sort().map((e) => `!/${dir}/*${e}`));
  }
  return { pages: pages.sort(), workerFirst: list };
}

function siteConfig(policies, stats, pages) {
  return `// generated by stage.mjs – Content-Security-Policy per version of the app page (inline scripts by hash); keys are
// path prefixes under /app/ (the current version at /app/, kept versions at /app/v/<label>/); the interface packages
// counted by the download counter and the version of this release (pages under /app/v/<label>/ count as <label>)
export const STATS = ${JSON.stringify(stats)};
// the pages the page-view counter knows by name (any other path is counted as '(other)')
export const PAGES = ${JSON.stringify(pages)};
const POLICIES = ${JSON.stringify(policies, null, 1)};
export function cspFor(path) {
  let best = '/app/';
  for (const prefix of Object.keys(POLICIES)) if (path.startsWith(prefix) && prefix.length > best.length) best = prefix;
  return POLICIES[best];
}
`;
}

// The site folder into public/, only the kinds of files of SITE_TOP / SITE_DIRS.
function copySite() {
  if (!fs.existsSync(path.join(site, 'index.html'))) { errors.push(`site folder ${site} has no index.html (--site)`); return; }
  for (const e of fs.readdirSync(site, { withFileTypes: true })) {
    if (e.isFile() && SITE_TOP.test(e.name)) copy(path.join(site, e.name), path.join(pub, e.name), true);
  }
  for (const [dir, re] of Object.entries(SITE_DIRS)) {
    const from = path.join(site, dir);
    if (!fs.existsSync(from)) { errors.push(`site: folder ${dir}/ missing`); continue; }
    for (const f of walk(from)) if (re.test(path.basename(f.rel))) copy(f.full, path.join(pub, dir, f.rel), true);
  }
  if (fs.existsSync(path.join(pub, 'app.html'))) errors.push('site: has an app.html: /app is reserved for the web app');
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
