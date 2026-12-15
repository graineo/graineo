// Checks a running delivery of the browser version against the delivery rules: the site under / (no isolation headers,
// help pages, privacy page) and the web app under /app/ (isolation headers, CSP, headers of the page, the manifest,
// every package in br/gzip/identity, film data and assets on demand, revalidation (304), HEAD, no POST). Optionally
// starts the app in a fresh headless Chrome profile (deleted afterwards) and waits for the interface.
//
// usage: node smoke.mjs <base url> [--browser] [--compare <url of demo/server.py>] [--out <dir for the screenshot>]
//                       [--stats <file>]
//   <base url>   the host, e.g. https://preview.graineo.app/ or http://127.0.0.1:8720/ (local-host.mjs); the app is
//                checked at <base url>app/
//   --browser    needs puppeteer-core (PUPPETEER_DIR) and Chrome (CHROME); checks crossOriginIsolated, no CSP
//                violation, interface ready; the page is opened without test routes
//   --compare    the same requests against the local demo server: differences in the delivery headers are listed
//   --stats      the data point file of local-host.mjs: the download counter wrote exactly one point per delivered
//                interface package (GET 200 under /app/pkg/) and nothing about the client (no IP, User-Agent, Referer, city, ASN)
//   Web Analytics: Cloudflare inserts its script at the edge ("Automatic setup"), so locally and in every stage no page
//   names the analytics hosts; the CSP of /app/ always allows them (script-src, connect-src) and the site has no CSP.
//   Against the real host the inserted script is NOT checked here.
// Exit status 1 if a check fails.
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { MAX_ASSET_BYTES, STATS_FIELDS } from './rules.mjs';

const argv = process.argv.slice(2);
const base = new URL(argv[0] || '');
const opt = (name) => { const i = argv.indexOf(name); return i > 0 ? argv[i + 1] : null; };
const browser = argv.includes('--browser');
const compare = opt('--compare');
const outDir = opt('--out');
const statsFile = opt('--stats');
const REFERER = 'https://example.org/referer-must-not-be-counted';
let failed = 0;
const ok = (cond, msg) => { if (!cond) failed++; console.log(`${cond ? '  ok  ' : '  FAIL'} ${msg}`); return cond; };

function request(url, { method = 'GET', headers = {} } = {}) {
  return new Promise((resolve, reject) => {
    const u = new URL(url);
    const lib = u.protocol === 'https:' ? https : http;
    const req = lib.request(u, { method, headers: { 'User-Agent': 'graineo-smoke', ...headers } }, (res) => {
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
  for (const h of ['cross-origin-opener-policy', 'cross-origin-embedder-policy', 'cross-origin-resource-policy', 'content-security-policy']) {
    ok(!r.headers[h], `${what}: no ${h} (the site needs no isolation) (${r.headers[h] || '-'})`);
  }
  ok(r.headers['x-content-type-options'] === 'nosniff', `${what}: nosniff`);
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
    ok(/Cloudflare Web Analytics/.test(html) && /ohne Cookies/.test(html), 'datenschutz: names Cloudflare Web Analytics (without cookies)');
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
ok(page.headers['x-content-type-options'] === 'nosniff' && page.headers['referrer-policy'] === 'no-referrer', '/app/: nosniff, no referrer, each once');
ok(media(page.headers['content-type']) === 'text/html', `/app/ text/html (${page.headers['content-type']})`);
ok(/no-cache/.test(page.headers['cache-control'] || ''), `/app/ Cache-Control no-cache (${page.headers['cache-control']})`);
const policy = page.headers['content-security-policy'] || '';
ok(/connect-src 'self'/.test(policy) && /'wasm-unsafe-eval'/.test(policy) && (policy.match(/default-src/g) || []).length === 1, "/app/ CSP (once) with connect-src 'self' and 'wasm-unsafe-eval'");
for (const f of ['main.js', 'probe.js', 'engine-worker.js', 'io-worker.js', 'ui-worker.js']) {
  const r = await request(atApp(f), { method: 'HEAD' });
  checked.push(['/app/' + f, '']);
  ok(r.status === 200 && /no-cache/.test(r.headers['cache-control'] || '') && media(r.headers['content-type']) === 'text/javascript',
    `app ${f}: 200, no-cache, text/javascript (${r.status}, ${r.headers['cache-control']}, ${r.headers['content-type']})`);
  isolation(r, 'app ' + f);
}
const helpInApp = await request(atApp('hilfe/hilfe.js'));
ok(helpInApp.status === 404, `app/hilfe/hilfe.js: the site's files are not in the app folder (${helpInApp.status})`);

// ---- Cloudflare Web Analytics (Automatic setup): nothing of ours names it; only the app CSP allows the two hosts
{
  const mentions = (t) => (t.match(/cloudflareinsights/gi) || []).length;
  const pages = [['/', home], ['/app/', page]];
  for (const p of ['datenschutz', 'impressum', 'hilfe', 'hilfe/erster-start', 'browser', 'funktionen']) pages.push([p, await request(at(p))]);
  for (const [name, r] of pages) ok(mentions(r.body.toString('utf8')) === 0, `${name}: does not name the analytics host (Cloudflare inserts the script)`);
  for (const f of ['main.js', 'probe.js', 'engine-worker.js', 'io-worker.js', 'ui-worker.js']) {
    const r = await request(atApp(f));
    ok(mentions(r.body.toString('utf8')) === 0, `app ${f}: does not name the analytics host`);
  }
  ok(/script-src[^;]*https:\/\/static\.cloudflareinsights\.com/.test(policy) && /connect-src[^;]*https:\/\/cloudflareinsights\.com/.test(policy), '/app/ CSP names the two analytics hosts');
  ok(!/https:\/\/(static\.)?cloudflareinsights\.com[^;]*(default-src|img-src|worker-src|style-src|font-src)/.test(policy), '/app/ CSP: the analytics hosts only in script-src and connect-src');
  ok(!/cloudflareinsights/.test(home.headers['content-security-policy'] || ''), '/: no CSP (the site has none)');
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
