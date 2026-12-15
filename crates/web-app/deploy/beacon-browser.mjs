// Browser test of the Cloudflare Web Analytics wiring (Automatic setup), without touching Cloudflare: Cloudflare inserts
// its script into HTML responses at the edge. Here a COPY of the stage gets the same insertion in every HTML page (the
// snippet as Cloudflare writes it, before </body>), headless Chrome loads the web app (/app/) and the site from the local
// stand-in (local-host.mjs), and the two Cloudflare hosts are mapped to a local mock (self-signed certificate, only for
// this Chrome profile). The mock answers like the real beacon host: the script with `Cross-Origin-Resource-Policy:
// cross-origin` + CORS `*` (checked against the live header on 15.12.2026), the report endpoint without any CORP header
// (the worst case for COEP). The stage itself is not changed.
//
// What this cannot show: whether Cloudflare inserts the script into responses of the Worker at all, and what the real
// endpoints answer. That is checked on the preview.
//
// usage: node beacon-browser.mjs <stage dir> [--runs <n>]     (needs PUPPETEER_DIR with puppeteer-core, Chrome, openssl)
//   Expects the script to load under /app/ and /, crossOriginIsolated still true under /app/, no CSP violation, the report
//   to arrive at the mock (the request leaves the page even if the response is blocked by COEP), and prints the time
//   until the interface is ready (median of n runs).
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const argv = process.argv.slice(2);
const stageSrc = path.resolve(argv[0] || '');
const runs = Number(argv[argv.indexOf('--runs') + 1] || 3);
let failed = 0;
const ok = (c, m) => { if (!c) failed++; console.log(`${c ? '  ok  ' : '  FAIL'} ${m}`); };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'graineo-beacon-'));
// the stand-in for the edge insertion: a copy of the stage, the snippet before </body> of every page
const stage = path.join(tmp, 'stage');
fs.cpSync(stageSrc, stage, { recursive: true });
const SNIPPET = `<script defer src='https://static.cloudflareinsights.com/beacon.min.js' data-cf-beacon='{"token": "test-not-a-real-token"}'></script>\n`;
let inserted = 0;
(function insert(dir) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) insert(p);
    else if (/\.html$/.test(e.name)) {
      const h = fs.readFileSync(p, 'utf8');
      const i = h.lastIndexOf('</body>');
      if (i >= 0) { fs.writeFileSync(p, h.slice(0, i) + SNIPPET + h.slice(i)); inserted++; }
    }
  }
})(path.join(stage, 'public'));
execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1', '-subj', '/CN=mock', '-addext',
  'subjectAltName=DNS:static.cloudflareinsights.com,DNS:cloudflareinsights.com', '-keyout', path.join(tmp, 'k.pem'), '-out', path.join(tmp, 'c.pem')], { stdio: 'ignore' });

const hits = []; // requests that reached the mock
const mock = https.createServer({ key: fs.readFileSync(path.join(tmp, 'k.pem')), cert: fs.readFileSync(path.join(tmp, 'c.pem')) }, (req, res) => {
  const host = req.headers.host.split(':')[0];
  let body = 0;
  req.on('data', (c) => (body += c.length));
  req.on('end', () => {
    hits.push(`${req.method} ${host}${req.url} ${body ? body + ' bytes' : ''}`.trim());
    if (host === 'static.cloudflareinsights.com' && req.url.startsWith('/beacon.min.js')) {
      res.writeHead(200, { 'Content-Type': 'text/javascript;charset=UTF-8', 'Access-Control-Allow-Origin': '*', 'Cross-Origin-Resource-Policy': 'cross-origin', 'Cache-Control': 'no-store' });
      res.end("navigator.sendBeacon('https://cloudflareinsights.com/cdn-cgi/rum', new Blob([JSON.stringify({ page: location.pathname })], { type: 'application/json' }));");
    } else if (req.method === 'OPTIONS') { // a JSON report needs a preflight; whether the real endpoint answers it like this is not known offline
      res.writeHead(204, { 'Access-Control-Allow-Origin': req.headers.origin || '*', 'Access-Control-Allow-Credentials': 'true', 'Access-Control-Allow-Headers': 'content-type', 'Access-Control-Allow-Methods': 'POST' });
      res.end();
    } else { res.writeHead(204, { 'Access-Control-Allow-Origin': req.headers.origin || '*', 'Access-Control-Allow-Credentials': 'true' }); res.end(); } // no CORP header: the worst case for COEP
  });
});
await new Promise((r) => mock.listen(0, '127.0.0.1', r));
const mockPort = mock.address().port;

const hostPort = 20000 + Math.floor(Math.random() * 20000);
const host = spawn('node', [path.join(HERE, 'local-host.mjs'), stage, String(hostPort), '--stats', path.join(tmp, 'stats.jsonl')], { stdio: 'ignore' });
for (let i = 0; i < 60; i++) { try { await new Promise((r, j) => http.get(`http://127.0.0.1:${hostPort}/`, (x) => { x.resume(); r(); }).on('error', j)); break; } catch { await new Promise((r) => setTimeout(r, 100)); } }

const puppeteer = createRequire(path.join(process.env.PUPPETEER_DIR || process.cwd(), 'x.js'))('puppeteer-core');
const b = await puppeteer.launch({
  executablePath: process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  headless: 'new', userDataDir: path.join(tmp, 'profile'), protocolTimeout: 30000,
  args: ['--no-first-run', '--disable-extensions', '--enable-unsafe-webgpu', '--ignore-certificate-errors',
    `--host-resolver-rules=MAP static.cloudflareinsights.com 127.0.0.1:${mockPort}, MAP cloudflareinsights.com 127.0.0.1:${mockPort}`],
  defaultViewport: { width: 1512, height: 900, deviceScaleFactor: 1 },
});
try {
  console.log(`beacon-browser: ${stage} (${inserted} pages with the inserted snippet), mock on :${mockPort}, host on :${hostPort}`);
  const times = [];
  let isolated = true, violations = [], blocked = [];
  for (let n = 0; n < runs; n++) {
    const pg = await (await b.createBrowserContext()).newPage();
    const problems = [];
    pg.on('console', (m) => { if (/Content.Security.Policy|Refused to|Cross-Origin|blocked/i.test(m.text())) problems.push(m.text()); });
    pg.on('requestfailed', (r) => { if (/cloudflareinsights/.test(r.url())) blocked.push(`${r.url()} ${r.failure()?.errorText}`); });
    await pg.evaluateOnNewDocument(() => {
      window.__v = [];
      document.addEventListener('securitypolicyviolation', (e) => window.__v.push(`${e.violatedDirective} ${e.blockedURI}`));
    });
    const t0 = Date.now();
    await pg.goto(`http://127.0.0.1:${hostPort}/app/`, { timeout: 60000 }).catch((e) => problems.push('load: ' + e.message));
    let s = { ready: false };
    for (let i = 0; i < 240 && !s.ready; i++) {
      s = await pg.evaluate(() => ({ ready: !!(window.__demo && window.__demo.ready), iso: self.crossOriginIsolated, v: window.__v })).catch(() => s);
      if (!s.ready) await new Promise((r) => setTimeout(r, 250));
    }
    times.push((Date.now() - t0) / 1000);
    isolated = isolated && s.iso === true;
    violations.push(...(s.v || []), ...problems);
    ok(s.ready, `run ${n + 1}: interface ready after ${times[n].toFixed(1)} s`);
    await pg.close();
  }
  ok(isolated, 'crossOriginIsolated stays true under /app/');
  ok(violations.length === 0, `no CSP/COEP violation reported${violations.length ? ': ' + [...new Set(violations)].join(' | ') : ''}`);
  const site = await (await b.createBrowserContext()).newPage();
  await site.goto(`http://127.0.0.1:${hostPort}/datenschutz`, { timeout: 60000 });
  await new Promise((r) => setTimeout(r, 1500));
  const scriptHits = hits.filter((h) => /beacon\.min\.js/.test(h)).length;
  const reportHits = hits.filter((h) => /cdn-cgi\/rum/.test(h)).length;
  ok(scriptHits >= runs + 1, `the beacon script was loaded by the app (${runs}x) and by the site (${scriptHits} requests)`);
  ok(reportHits >= runs + 1, `the report reached the mock from app and site (${reportHits} requests; blocked responses: ${blocked.length ? blocked.join(' | ') : 'none'})`);
  times.sort((a, c) => a - c);
  console.log(`  median start (ready): ${times[Math.floor(times.length / 2)].toFixed(2)} s over ${runs} runs`);
} finally {
  await b.close();
  host.kill();
  mock.close();
  fs.rmSync(tmp, { recursive: true, force: true });
}
console.log(failed ? `beacon-browser: ${failed} check(s) failed` : 'beacon-browser: all checks passed');
process.exit(failed ? 1 : 0);
