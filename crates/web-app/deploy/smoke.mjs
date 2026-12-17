// Checks a running delivery of the browser version against the delivery rules: the site under / (no isolation headers,
// help pages, privacy page) and the web app under /app/ (isolation headers, CSP, headers of the page, the manifest,
// every package in br/gzip/identity, film data and assets on demand, revalidation (304), HEAD, no POST). Optionally
// starts the app in a fresh headless Chrome profile (deleted afterwards) and waits for the interface.
//
// usage: node smoke.mjs <base url> [--browser] [--compare <url of demo/server.py>] [--out <dir for the screenshot>]
//                       [--stats <file>] [--views <file>]
//   <base url>   the host, e.g. https://preview.graineo.app/ or http://127.0.0.1:8720/ (local-host.mjs); the app is
//                checked at <base url>app/
//   --browser    needs puppeteer-core (PUPPETEER_DIR) and Chrome (CHROME); checks crossOriginIsolated, no CSP
//                violation, interface ready; the page is opened without test routes
//   --compare    the same requests against the local demo server: differences in the delivery headers are listed
//   --stats      the data point file of local-host.mjs: the download counter wrote exactly one point per delivered
//                interface package (GET 200 under /app/pkg/) and nothing about the client (no IP, User-Agent, Referer, city, ASN)
//   --views      the SQLite file of local-host.mjs (page-view counter, D1 stand-in): browser-like requests (without the test
//                header) are counted as page views, everything else is not; nothing personal is in the table. Only with the
//                local stand-in: against a real host this would count into the real table.
//   Every request of this script carries the header x-graineo-smoke (the page-view counter ignores it), except the ones of
//   the counter check.
//   Web Analytics is switched off (page views are counted by the Worker): a page that carries an analytics script, or a
//   policy that names its hosts, is an ERROR. Against the real host this also catches a script Cloudflare still inserts
//   at the edge (then "Web Analytics" of the zone is not yet disabled in the dashboard).
// Exit status 1 if a check fails.
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { DatabaseSync } from 'node:sqlite';
import { MAX_ASSET_BYTES, STATS_FIELDS } from './rules.mjs';

const argv = process.argv.slice(2);
const base = new URL(argv[0] || '');
const opt = (name) => { const i = argv.indexOf(name); return i > 0 ? argv[i + 1] : null; };
const browser = argv.includes('--browser');
const compare = opt('--compare');
const outDir = opt('--out');
const statsFile = opt('--stats');
const viewsFile = opt('--views');
const REFERER = 'https://example.org/referer-must-not-be-counted';
let failed = 0;
const ok = (cond, msg) => { if (!cond) failed++; console.log(`${cond ? '  ok  ' : '  FAIL'} ${msg}`); return cond; };

function request(url, { method = 'GET', headers = {}, smoke = true } = {}) {
  return new Promise((resolve, reject) => {
    const u = new URL(url);
    const lib = u.protocol === 'https:' ? https : http;
    const req = lib.request(u, { method, headers: { 'User-Agent': 'graineo-smoke', ...(smoke ? { 'x-graineo-smoke': '1' } : {}), ...headers } }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }));
    });
    req.on('error', reject);
    req.end();
  });
}

const at = (p) => new URL(p.replace(/^\//, ''), base).href; // relative to the host
const appBase = new URL('app/', base);
const atApp = (p) => new URL(p.replace(/^\//, ''), appBase).href; // relative to the app
const isolation = (r, what) => {
  ok(r.headers['cross-origin-opener-policy'] === 'same-origin', `${what}: COOP same-origin`);
  ok(r.headers['cross-origin-embedder-policy'] === 'require-corp', `${what}: COEP require-corp`);
  ok(r.headers['cross-origin-resource-policy'] === 'same-origin', `${what}: CORP same-origin`);
};
const media = (v) => (v || '').split(';')[0].trim();
const noIsolation = (r, what) => {
  for (const h of ['cross-origin-opener-policy', 'cross-origin-embedder-policy', 'cross-origin-resource-policy']) {
    ok(!r.headers[h], `${what}: no ${h} (the site needs no isolation) (${r.headers[h] || '-'})`);
  }
  ok(r.headers['x-content-type-options'] === 'nosniff', `${what}: nosniff`);
  commonSecurity(r, what);
  const csp = r.headers['content-security-policy'] || '';
  ok((csp.match(/default-src/g) || []).length === 1 && /frame-ancestors 'none'/.test(csp) && /object-src 'none'/.test(csp) && !/wasm-unsafe-eval/.test(csp),
    `${what}: the site's own CSP (once, closed, not the app's) (${csp ? 'set' : '-'})`);
};
// HSTS and Permissions-Policy: on every response, site and app
const commonSecurity = (r, what) => {
  ok(/^max-age=\d{7,}; includeSubDomains$/.test(r.headers['strict-transport-security'] || ''), `${what}: HSTS (${r.headers['strict-transport-security'] || '-'})`);
  const pp = r.headers['permissions-policy'] || '';
  ok(/camera=\(\)/.test(pp) && /microphone=\(\)/.test(pp) && /geolocation=\(\)/.test(pp), `${what}: Permissions-Policy switches camera, microphone and geolocation off (${pp || '-'})`);
};
const checked = []; // [path under the app, accept-encoding] for --compare

console.log(`smoke: ${base.href} (site) and ${appBase.href} (app)`);

// ---- site under /: no isolation headers, help pages and search data, privacy page
const home = await request(at('/'), { headers: { 'Accept-Encoding': 'br, gzip' } });
ok(home.status === 200 && media(home.headers['content-type']) === 'text/html', `/ -> 200, text/html (${home.status}, ${home.headers['content-type']})`);
noIsolation(home, '/');
for (const [p, type] of [['seite.css', 'text/css'], ['seite.js', 'text/javascript'], ['fonts/syne-500.woff2', 'font/woff2'], ['img/icon.svg', 'image/svg+xml'],
  ['hilfe/hilfe.js', 'text/javascript'], ['hilfe/hilfe.css', 'text/css'], ['hilfe/suche.js', 'text/javascript'], ['hilfe/suche-text.js', 'text/javascript']]) {
  const r = await request(at(p), { method: 'HEAD' });
  ok(r.status === 200 && media(r.headers['content-type']) === type, `${p}: 200, ${type} (${r.status}, ${r.headers['content-type']})`);
  noIsolation(r, p);
}
for (const p of ['datenschutz', 'impressum', 'hilfe', 'hilfe/erster-start', 'browser', 'funktionen']) {
  const r = await request(at(p));
  ok(r.status === 200 && media(r.headers['content-type']) === 'text/html', `${p}: 200, text/html (${r.status})`);
  if (p === 'datenschutz' && r.status === 200) {
    const html = r.body.toString('utf8');
    ok(/Zählung/.test(html) && /ohne IP-Adressen/.test(html), 'datenschutz: names the anonymous count (no IP addresses)');
    // (a script inserted by Cloudflare at the edge is not part of the file and not checked here)
    ok(!/<script\b[^>]*\bsrc=["']?(?:https?:)?\/\/[^"'\s>]+/i.test(html), 'datenschutz: no foreign script in the file');
    ok(!/Cloudflare Web Analytics/.test(html), 'datenschutz: does not name Cloudflare Web Analytics (it is off)');
    ok(/Seitenaufrufe auf unserem eigenen Server/.test(html) && /kein Skript/.test(html), 'datenschutz: names the own page-view counter (own server, no script)');
  }
}
const helpJs = await request(at('hilfe/suche.js'));
ok(/HILFE_SUCHE/.test(helpJs.body.toString('utf8')), 'hilfe/suche.js: search data (window.HILFE_SUCHE)');
const redirect = await request(at('datenschutz.html'));
ok(redirect.status === 307 || redirect.status === 308 || redirect.status === 200, `datenschutz.html: redirect to /datenschutz or served (${redirect.status})`);
for (const p of ['privacy', 'app/privacy', 'hilfe/nav.json', '_headers', 'wrangler.toml', 'stage.json', 'worker/worker.js']) {
  const r = await request(at(p));
  ok(r.status === 404, `${p}: not served (${r.status})`);
}
const noSlash = await request(at('app'));
ok([301, 307, 308].includes(noSlash.status) && /\/app\/$/.test(noSlash.headers.location || ''), `/app -> /app/ (${noSlash.status} ${noSlash.headers.location || ''})`);

// ---- the app under /app/: isolation, CSP, no-cache
const page = await request(atApp('/'), { headers: { 'Accept-Encoding': 'br, gzip' } });
checked.push(['/app/', 'br, gzip']);
ok(page.status === 200, `/app/ -> 200 (${page.status})`);
isolation(page, '/app/');
commonSecurity(page, '/app/');
ok(page.headers['x-content-type-options'] === 'nosniff' && page.headers['referrer-policy'] === 'no-referrer', '/app/: nosniff, no referrer, each once');
ok(media(page.headers['content-type']) === 'text/html', `/app/ text/html (${page.headers['content-type']})`);
ok(/no-cache/.test(page.headers['cache-control'] || ''), `/app/ Cache-Control no-cache (${page.headers['cache-control']})`);
const policy = page.headers['content-security-policy'] || '';
ok(/connect-src 'self'/.test(policy) && /'wasm-unsafe-eval'/.test(policy) && (policy.match(/default-src/g) || []).length === 1, "/app/ CSP (once) with connect-src 'self' and 'wasm-unsafe-eval'");
for (const f of ['main.js', 'wheel-kind.js', 'probe.js', 'engine-worker.js', 'io-worker.js', 'ui-worker.js']) {
  const r = await request(atApp(f), { method: 'HEAD' });
  checked.push(['/app/' + f, '']);
  ok(r.status === 200 && /no-cache/.test(r.headers['cache-control'] || '') && media(r.headers['content-type']) === 'text/javascript',
    `app ${f}: 200, no-cache, text/javascript (${r.status}, ${r.headers['cache-control']}, ${r.headers['content-type']})`);
  isolation(r, 'app ' + f);
}
const helpInApp = await request(atApp('hilfe/hilfe.js'));
ok(helpInApp.status === 404, `app/hilfe/hilfe.js: the site's files are not in the app folder (${helpInApp.status})`);

// ---- no analytics script: nothing delivers it, no policy opens its hosts (a script inserted by Cloudflare at the edge shows up here)
{
  const mentions = (t) => (t.match(/cloudflareinsights|beacon\.min\.js|__CF\$cv\$params/gi) || []).length;
  const pages = [['/', home], ['/app/', page]];
  for (const p of ['datenschutz', 'impressum', 'hilfe', 'hilfe/erster-start', 'browser', 'funktionen']) pages.push([p, await request(at(p))]);
  for (const [name, r] of pages) ok(mentions(r.body.toString('utf8')) === 0, `${name}: no analytics script in the page`);
  for (const f of ['main.js', 'wheel-kind.js', 'probe.js', 'engine-worker.js', 'io-worker.js', 'ui-worker.js']) {
    const r = await request(atApp(f));
    ok(mentions(r.body.toString('utf8')) === 0, `app ${f}: no analytics script`);
  }
  const siteCsp = home.headers['content-security-policy'] || '';
  ok(!/cloudflareinsights/.test(policy) && !/cloudflareinsights/.test(siteCsp), "the CSPs of / and /app/ do not open an analytics host");
  // the site has its own policy (siteCsp in rules.mjs: no wasm/worker rights), never the app's
  ok(/default-src/.test(siteCsp) && !/wasm-unsafe-eval|worker-src/.test(siteCsp), '/: has the site CSP, not the app CSP');
}

// ---- manifest, source offer
const manRes = await request(atApp('pkg/manifest.json'));
checked.push(['/app/pkg/manifest.json', '']);
ok(manRes.status === 200 && /no-cache/.test(manRes.headers['cache-control'] || ''), `pkg/manifest.json: 200, no-cache (${manRes.headers['cache-control']})`);
const manifest = JSON.parse(manRes.body.toString('utf8'));
if (manRes.headers.etag) {
  const again = await request(atApp('pkg/manifest.json'), { headers: { 'If-None-Match': manRes.headers.etag } });
  ok(again.status === 304, `pkg/manifest.json revalidated: 304 (${again.status})`);
} else ok(false, 'pkg/manifest.json: no ETag');
const src = await request(atApp('pkg/SOURCE.txt'));
ok(src.status === 200 && /GNU General Public License/.test(src.body.toString()) && /https:\/\//.test(src.body.toString()), 'pkg/SOURCE.txt names licence and source address');
const lic = await request(atApp('pkg/licenses/LICENSE'), { method: 'HEAD' });
ok(lic.status === 200, `pkg/licenses/LICENSE: 200 (${lic.status})`);

// ---- packages
let uiDownloads = 0; // GET 200 of the interface package: each is one data point of the download counter
for (const key of ['engine', 'engineSimd', 'ui', 'uiJs']) {
  const e = manifest[key];
  if (!ok(!!e, `manifest.${key} present`)) continue;
  const p = 'pkg/' + e.file;
  const type = e.file.endsWith('.wasm') ? 'application/wasm' : 'text/javascript';
  for (const [accept, enc, size] of [['br, gzip, deflate', 'br', e.br], ['gzip, deflate', 'gzip', e.gz]]) {
    const r = await request(atApp(p), { headers: { 'Accept-Encoding': accept, Referer: REFERER } });
    if (key === 'ui' && r.status === 200) uiDownloads++;
    checked.push(['/app/' + p, accept]);
    ok(r.status === 200 && r.headers['content-encoding'] === enc && r.body.length === size,
      `${e.file} [${accept}]: ${enc}, ${size} bytes (${r.status}, ${r.headers['content-encoding']}, ${r.body.length})`);
    ok(media(r.headers['content-type']) === type, `${e.file}: Content-Type ${type} (${r.headers['content-type']})`);
    ok(/immutable/.test(r.headers['cache-control'] || '') && /max-age=31536000/.test(r.headers['cache-control'] || ''), `${e.file}: immutable, 1 year`);
    ok(/accept-encoding/i.test(r.headers.vary || ''), `${e.file}: Vary Accept-Encoding`);
    isolation(r, e.file);
    if (enc === 'br' && r.headers.etag) {
      const again = await request(atApp(p), { headers: { 'Accept-Encoding': accept, 'If-None-Match': r.headers.etag } });
      ok(again.status === 304, `${e.file} revalidated: 304 (${again.status})`);
    }
  }
  const head = await request(atApp(p), { method: 'HEAD', headers: { 'Accept-Encoding': 'br' } });
  ok(head.status === 200 && head.body.length === 0 && head.headers['content-encoding'] === 'br', `${e.file} HEAD: 200, no body`);
  const plain = await request(atApp(p), { headers: { 'Accept-Encoding': 'identity', Referer: REFERER } });
  if (key === 'ui' && plain.status === 200) uiDownloads++;
  if (e.raw > MAX_ASSET_BYTES) ok(plain.status === 406 || (plain.status === 200 && plain.body.length === e.raw), `${e.file} identity: 406 or raw (${plain.status})`);
  else ok(plain.status === 200 && plain.body.length === e.raw && !plain.headers['content-encoding'], `${e.file} identity: raw ${e.raw} bytes (${plain.status}, ${plain.body.length})`);
}

// ---- download counter (local stand-in only: the data points of the real host are in Cloudflare's dataset)
if (statsFile) {
  const points = fs.readFileSync(statsFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
  ok(points.length === uiDownloads, `counter: ${points.length} data point(s) for ${uiDownloads} delivered interface package(s) (304, HEAD, other files not counted)`);
  const version = manifest.source?.version;
  for (const [i, pt] of points.entries()) {
    const text = JSON.stringify(pt);
    ok(pt.blobs?.length === STATS_FIELDS.length && pt.indexes?.length === 1 && pt.indexes[0] === pt.blobs[0],
      `counter point ${i + 1}: ${STATS_FIELDS.map((f, j) => `${f}=${pt.blobs?.[j]}`).join(', ')}`);
    ok(!version || pt.blobs[0] === version, `counter point ${i + 1}: version of the manifest (${version})`);
    ok(/^[A-Z]{2}$/.test(pt.blobs[1]) && ['br', 'gzip', 'identity'].includes(pt.blobs[2]), `counter point ${i + 1}: country code and encoding`);
    ok(!/127\.0\.0\.1|::1|graineo-smoke|example\.org|referer|Standincity|64500|50\.1|FRA/i.test(text),
      `counter point ${i + 1}: no IP address, User-Agent, Referer, city, ASN, coordinates or data centre`);
  }
} else console.log('  (counter not checked: no --stats file; on Cloudflare see the Analytics Engine dataset)');

// ---- direct downloads of the desktop app (/download/<platform>: 302 to GitHub, counted anonymously)
{
  const RELEASES = 'https://github.com/graineo/graineo/releases/';
  const local = !!statsFile; // the local stand-in serves a made-up latest.json (9.9.9, no linux-aarch64)
  for (const [platform, want] of [['macos', '.dmg'], ['windows', '.zip'], ['linux-x86_64', '.tar.gz'], ['linux-arm64', null]]) {
    const r = await request(at('/download/' + platform), { headers: { Referer: REFERER } });
    const to = r.headers.location || '';
    ok(r.status === 302 && to.startsWith(RELEASES), `/download/${platform}: 302 to GitHub (${r.status} ${to})`);
    ok(r.headers['cache-control'] === 'no-store' && r.headers['referrer-policy'] === 'no-referrer', `/download/${platform}: no-store, no referrer`);
    if (local && want) ok(to === `${RELEASES}download/v9.9.9/graineo-9.9.9-${platform === 'macos' ? 'macos-universal' : platform === 'windows' ? 'windows-x64' : platform}${want}`, `/download/${platform}: the file of the list${platform === 'macos' ? ' (.dmg instead of .zip)' : ''}`);
    if (local && !want) ok(to === RELEASES + 'latest', `/download/${platform}: platform missing in the list -> release page`);
  }
  ok((await request(at('/download/beos'))).status === 404, '/download/<unknown platform>: 404');
  ok((await request(at('/download/'))).status === 404, '/download/: 404');
  ok((await request(at('/download/macos'), { method: 'HEAD' })).status === 302, '/download/macos HEAD: 302');
  ok((await request(at('/download/macos'), { method: 'POST' })).status === 405, '/download/macos POST: 405');
  if (local) {
    const count = () => fs.readFileSync(statsFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter((pt) => pt.blobs?.[0] === 'app-download');
    const before = count().length;
    await request(at('/download/windows'), { smoke: false, headers: { Referer: REFERER, DNT: '1' } });
    await request(at('/download/windows'), { smoke: false, headers: { Referer: REFERER, 'Sec-GPC': '1' } });
    await request(at('/download/linux-arm64'), { smoke: false });
    await request(at('/download/macos'), { smoke: false, method: 'HEAD' });
    ok(count().length === before, 'download counter: DNT, GPC, fallbacks, HEAD and test runs are not counted');
    await request(at('/download/windows'), { smoke: false, headers: { Referer: REFERER } });
    const pts = count();
    ok(pts.length === before + 1, `download counter: one data point for a download (${pts.length - before})`);
    const pt = pts[pts.length - 1];
    ok(JSON.stringify(pt.blobs) === JSON.stringify(['app-download', 'windows', '9.9.9', 'DE']), `download counter: kind, platform, version, country ${JSON.stringify(pt.blobs)}`);
    ok(!/127\.0\.0\.1|::1|graineo-smoke|example\.org|referer|Standincity|64500|50\.1|FRA/i.test(JSON.stringify(pt)), 'download counter: no IP address, User-Agent, Referer, city, ASN or data centre');
  }
}

// ---- page-view counter (local stand-in only: the real table is in D1 and is never touched by a smoke run)
if (viewsFile) {
  const db = new DatabaseSync(viewsFile, { readOnly: true });
  const total = () => db.prepare('SELECT COALESCE(SUM(n), 0) AS n FROM views').get().n;
  ok(total() === 0, `page views: none counted by the requests above (they carry x-graineo-smoke) (${total()})`);
  const CHROME = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
  const nav = { 'User-Agent': CHROME, 'Sec-Fetch-Dest': 'document', 'Sec-Fetch-Mode': 'navigate', Accept: 'text/html', 'Accept-Language': 'de-DE,de;q=0.9', 'Accept-Encoding': 'br, gzip' };
  const visit = (p, headers = {}, method = 'GET') => request(at(p), { smoke: false, method, headers: { ...nav, ...headers } });
  const rows = () => db.prepare('SELECT path, country, device, source, lang, n FROM views ORDER BY path').all().map((r) => ({ ...r }));
  // counted: two page views of the site, one of the app
  await visit('/', { Referer: 'https://www.google.de/search?q=x' });
  await visit('/datenschutz?utm_source=mail', { Referer: 'https://blog.example/mein/post?id=7' });
  await visit('/datenschutz');
  await visit('/app/');
  ok(total() === 4, `page views: 4 browser navigations counted (${total()})`);
  const byPath = Object.fromEntries(rows().map((r) => [r.path + ' ' + r.source, r.n]));
  ok(byPath['/ search:google'] === 1 && byPath['/datenschutz other-site'] === 1 && byPath['/datenschutz direct'] === 1 && byPath['/app/ direct'] === 1,
    `page views: path normalised (query gone), referrer classes ${JSON.stringify(byPath)}`);
  ok(rows().every((r) => r.country === 'DE' && r.device === 'desktop' && r.lang === 'de'), 'page views: country DE, device desktop, language de');
  // not counted
  const before = total();
  const skipped = [
    ['HEAD /', visit('/', {}, 'HEAD')],
    ['asset seite.css', visit('seite.css', { 'Sec-Fetch-Dest': 'style', Accept: 'text/css' })],
    ['asset hilfe.js', visit('hilfe/hilfe.js', { 'Sec-Fetch-Dest': 'script' })],
    ['app main.js', visit('app/main.js', { 'Sec-Fetch-Dest': 'script' })],
    ['app manifest', visit('app/pkg/manifest.json')],
    ['page with DNT', visit('/', { DNT: '1' })],
    ['page with GPC', visit('/', { 'Sec-GPC': '1' })],
    ['bot', visit('/', { 'User-Agent': 'Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)' })],
    ['curl', visit('/', { 'User-Agent': 'curl/8.4.0', 'Sec-Fetch-Dest': '', 'Sec-Fetch-Mode': '' })],
    ['no Sec-Fetch', visit('/', { 'Sec-Fetch-Dest': '', 'Sec-Fetch-Mode': '' })],
    ['iframe', visit('/', { 'Sec-Fetch-Dest': 'iframe' })],
    ['404 page', visit('/hilfe/gibt-es-nicht')],
    ['redirect /datenschutz.html', visit('/datenschutz.html')],
    ['redirect /app', visit('/app')],
    ['smoke header', request(at('/'), { headers: nav })],
  ];
  for (const [what, p] of skipped) await p;
  ok(total() === before, `page views: assets, HEAD, DNT/GPC, bots, scripts, iframes, 404, redirects and test runs are not counted (${total() - before} counted)`);
  // an unknown page that exists (no such page is delivered: 404) cannot be counted; a page not in the list would be (other)
  const text = JSON.stringify(db.prepare('SELECT * FROM views').all());
  ok(!/graineo-smoke|Mozilla|blog\.example|utm_source|google\.de|search\?q/i.test(text), 'page views: no User-Agent, IP address, query or referrer URL in the table (the host is the one address kept)');
  ok(db.prepare("SELECT COUNT(*) AS c FROM pragma_table_info('views')").get().c === 8, 'page views: the table has the eight counter columns and nothing else');
  db.close();
} else console.log('  (page views not checked: no --views file)');


// ---- on-demand data: first and largest film file, every asset
if (manifest.film) {
  const files = [...manifest.film.files].sort((a, b) => b[1] - a[1]);
  for (const [rel, size] of [manifest.film.files[0], files[0]]) {
    const p = `pkg/${manifest.film.dir}/${rel.split('/').map(encodeURIComponent).join('/')}`;
    const r = await request(atApp(p), { headers: { 'Accept-Encoding': 'br, gzip' } });
    checked.push(['/app/' + p, 'br, gzip']);
    ok(r.status === 200 && r.headers['content-encoding'] === 'br' && /immutable/.test(r.headers['cache-control'] || ''), `film ${rel} (${size} bytes raw): br, immutable (${r.status}, ${r.headers['content-encoding']})`);
  }
}
for (const rel of manifest.assets?.files || []) {
  const p = `pkg/${manifest.assets.dir}/${rel}`;
  const r = await request(atApp(p), { method: 'HEAD', headers: { 'Accept-Encoding': 'br, gzip' } });
  ok(r.status === 200 && /immutable/.test(r.headers['cache-control'] || ''), `asset ${rel}: 200, immutable (${r.status})`);
}

// ---- the origin takes no data; unknown names are 404; server-only test routes do not exist
const postPath = manifest.uiJs ? 'pkg/' + manifest.uiJs.file : 'pkg/manifest.json';
const post = await request(atApp(postPath), { method: 'POST' });
ok(post.status === 405, `POST ${postPath}: 405 (${post.status})`);
for (const p of ['pkg/graineo_bg.wasm', 'local/list?folder=/', 'w/x.jpg']) {
  const r = await request(atApp(p), { method: 'GET', headers: { 'Accept-Encoding': 'br' } });
  ok(r.status === 404 || r.status === 406, `${p}: not served (${r.status})`);
}

// ---- same requests against the local demo server
if (compare) {
  console.log(`compare with ${compare}`);
  const keys = ['cross-origin-opener-policy', 'cross-origin-embedder-policy', 'cross-origin-resource-policy', 'cache-control', 'content-type', 'content-encoding', 'vary'];
  for (const [p, accept] of checked) {
    const a = await request(at(p), { headers: accept ? { 'Accept-Encoding': accept } : {} });
    // demo/server.py serves the app at its root
    const b = await request(new URL(p.replace(/^\/app\//, ''), compare).href, { headers: accept ? { 'Accept-Encoding': accept } : {} });
    for (const k of keys) {
      let va = a.headers[k] || '', vb = b.headers[k] || '';
      if (k === 'content-type') { va = media(va); vb = media(vb); }
      if (k === 'vary') { va = va.toLowerCase(); vb = vb.toLowerCase(); }
      if (va !== vb) console.log(`  diff ${p} [${accept || '-'}] ${k}: host "${va}" / server.py "${vb}"`);
    }
    if (a.status !== b.status) console.log(`  diff ${p}: status ${a.status} / ${b.status}`);
  }
}

// ---- start in a browser
if (browser) {
  const puppeteer = createRequire(path.join(process.env.PUPPETEER_DIR || process.cwd(), 'x.js'))('puppeteer-core');
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'graineo-smoke-chrome-'));
  const b = await puppeteer.launch({
    executablePath: process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    headless: 'new', userDataDir: profile, protocolTimeout: 30000,
    args: ['--no-first-run', '--no-default-browser-check', '--disable-extensions', '--enable-unsafe-webgpu'],
    defaultViewport: { width: 1512, height: 900, deviceScaleFactor: 1 },
  });
  try {
    const pg = await b.newPage();
    const problems = [];
    pg.on('console', (m) => { if (/Content.Security.Policy|Refused to/i.test(m.text())) problems.push(m.text()); });
    pg.on('pageerror', (e) => problems.push('pageerror: ' + e.message));
    await pg.evaluateOnNewDocument(() => {
      window.__cspViolations = [];
      document.addEventListener('securitypolicyviolation', (e) => window.__cspViolations.push(`${e.violatedDirective} ${e.blockedURI}`));
    });
    const t0 = Date.now();
    await pg.goto(appBase.href, { timeout: 60000 }).catch((e) => problems.push('load: ' + e.message));
    let state = { isolated: false, ready: false, csp: [] };
    for (let i = 0; i < 120; i++) {
      state = await pg.evaluate(() => ({ isolated: self.crossOriginIsolated, ready: !!(window.__demo && window.__demo.ready), firstPaintMs: window.__demo && window.__demo.firstPaintMs, csp: window.__cspViolations || [] })).catch(() => state);
      if (state.ready) break;
      await new Promise((r) => setTimeout(r, 500));
    }
    // let the start screen fade out and the interface draw a few frames (late CSP reports land here too)
    if (state.ready) {
      await new Promise((r) => setTimeout(r, 3000));
      state.csp = await pg.evaluate(() => window.__cspViolations || []).catch(() => state.csp);
    }
    ok(state.isolated, 'browser: crossOriginIsolated under /app/ (SharedArrayBuffer available)');
    // the site on the same host is not isolated; its help page has a working search field
    const sitePg = await b.newPage();
    await sitePg.goto(at('/'), { timeout: 60000 }).catch((e) => problems.push('site load: ' + e.message));
    ok(!(await sitePg.evaluate(() => self.crossOriginIsolated)), 'browser: the site at / is not cross-origin isolated');
    const helpPg = await b.newPage();
    await helpPg.goto(at('hilfe'), { timeout: 60000 }).catch((e) => problems.push('help load: ' + e.message));
    const helpOk = await helpPg.evaluate(() => {
      const box = document.querySelector('[data-suche] input');
      return { hasBox: !!box, search: typeof window.HILFE_SUCHE };
    }).catch(() => ({}));
    ok(helpOk.hasBox && helpOk.search === 'object', `browser: /hilfe has a search field and search data (${JSON.stringify(helpOk)})`);
    ok(state.ready, `browser: interface ready (${((Date.now() - t0) / 1000).toFixed(1)} s, first paint ${state.firstPaintMs ? state.firstPaintMs.toFixed(0) + ' ms' : '-'})`);
    ok(state.csp.length === 0 && problems.length === 0, `browser: no CSP violation or page error${state.csp.length + problems.length ? ': ' + [...state.csp, ...problems].join(' | ') : ''}`);
    if (outDir) { fs.mkdirSync(outDir, { recursive: true }); await pg.screenshot({ path: path.join(outDir, 'smoke.png') }); }
  } finally {
    await b.close();
    fs.rmSync(profile, { recursive: true, force: true });
  }
}

console.log(failed ? `smoke: ${failed} check(s) failed` : 'smoke: all checks passed');
process.exit(failed ? 1 : 0);
