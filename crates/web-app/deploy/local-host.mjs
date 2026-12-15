// Local stand-in of the Cloudflare setup for a stage folder (stage.mjs), on 127.0.0.1 only: runs the real worker.js
// in Node with an ASSETS binding that behaves like Workers static assets as far as the delivery depends on it
// (exact path match, index.html for "/", ETag + 304, default Cache-Control, `_headers` only on responses that do
// not come from the Worker, run_worker_first patterns from wrangler.toml). Not emulated: Cloudflare's own on-the-fly
// compression of the directly served text files, TLS, HTTP/2.
// "auto-trailing-slash": /name serves name.html, /name.html redirects to /name (307), as Cloudflare does.
//
// The stage has the site under / and the web app under /app/ (stage.mjs); the Worker runs first only for /app/pkg/* and
// /app/v/* (run_worker_first of wrangler.toml). `_headers` blocks all matching a path are added, like on Cloudflare.
//
// The download counter gets a stand-in STATS binding (Workers Analytics Engine): every data point the Worker writes
// is appended as one JSON line to the stats file, which smoke.mjs --stats reads. Requests carry a made-up `cf` object
// (country DE plus fields the counter must not take: city, ASN, coordinates) to show that only the country is kept.
//
// usage: node local-host.mjs <stage dir> [port] [--stats <file>]
//   port     default 8792
//   --stats  file for the counter's data points (default <stage dir>/local-stats.jsonl; emptied at start)
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { contentType } from './rules.mjs';

const argv = process.argv.slice(2);
const statsAt = argv.indexOf('--stats');
const statsFile = statsAt >= 0 ? path.resolve(argv.splice(statsAt, 2)[1]) : null;
const stage = path.resolve(argv[0] || '');
const port = Number(argv[1] || 8792);
const pub = path.join(stage, 'public');
if (!fs.existsSync(path.join(stage, 'worker/worker.js'))) {
  console.error('usage: node local-host.mjs <stage dir> [port]');
  process.exit(2);
}
const worker = (await import(pathToFileURL(path.join(stage, 'worker/worker.js')).href)).default;
const toml = fs.readFileSync(path.join(stage, 'wrangler.toml'), 'utf8');
const firstPatterns = JSON.parse((/run_worker_first\s*=\s*(\[[^\]]*\])/.exec(toml) || [, '[]'])[1]);
const headerRules = parseHeaders(fs.existsSync(path.join(pub, '_headers')) ? fs.readFileSync(path.join(pub, '_headers'), 'utf8') : '');
const etags = new Map();
const statsPath = statsFile || path.join(stage, 'local-stats.jsonl');
fs.writeFileSync(statsPath, '');
// stand-in of an Analytics Engine dataset binding: the same call, the same limits, data points into a file
const STATS = {
  writeDataPoint(point = {}) {
    const { blobs = [], doubles = [], indexes = [] } = point;
    if (blobs.length > 20 || doubles.length > 20 || indexes.length > 1) throw new Error('writeDataPoint: too many fields');
    if (indexes.some((i) => Buffer.byteLength(String(i)) > 96)) throw new Error('writeDataPoint: index > 96 bytes');
    fs.appendFileSync(statsPath, JSON.stringify(point) + '\n');
  },
};
const CF = { country: 'DE', city: 'Standincity', asn: 64500, latitude: '50.1', longitude: '8.6', colo: 'FRA' };

const ASSETS = {
  async fetch(req) {
    const url = new URL(req.url);
    let rel = decodeURIComponent(url.pathname);
    if (!rel.endsWith('/') && !isFile(path.join(pub, rel)) && isFile(path.join(pub, rel, 'index.html'))) {
      return new Response(null, { status: 307, headers: { Location: rel + '/' } }); // /app -> /app/
    }
    if (rel.endsWith('/')) rel += 'index.html';
    else if (/\.html$/.test(rel) && isFile(path.join(pub, rel))) {
      return new Response(null, { status: 307, headers: { Location: rel.endsWith('/index.html') ? rel.slice(0, -10) : rel.slice(0, -5) } });
    } else if (!isFile(path.join(pub, rel)) && isFile(path.join(pub, rel + '.html'))) rel += '.html';
    const file = path.join(pub, rel);
    if (!file.startsWith(pub + path.sep) || rel.split('/').includes('_headers') || !isFile(file)) {
      return new Response('Not found', { status: 404 });
    }
    const tag = etag(file);
    const headers = { ETag: tag, 'Content-Type': contentType(rel), 'Cache-Control': 'public, max-age=0, must-revalidate' };
    if (req.headers.get('If-None-Match') === tag) return new Response(null, { status: 304, headers });
    const data = fs.readFileSync(file);
    return new Response(data, { status: 200, headers: { ...headers, 'Content-Length': String(data.length) } });
  },
};

http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url, `http://127.0.0.1:${port}`);
    const request = new Request(url, { method: req.method, headers: req.headers });
    Object.defineProperty(request, 'cf', { value: CF });
    let response;
    const path0 = url.pathname;
    const workerFirst = firstPatterns.some((p) => !p.startsWith('!') && matches(p, path0))
      && !firstPatterns.some((p) => p.startsWith('!') && matches(p.slice(1), path0)); // negative patterns win
    if (workerFirst) {
      response = await worker.fetch(request, { ASSETS, STATS });
    } else if (req.method === 'GET' || req.method === 'HEAD') {
      response = await ASSETS.fetch(request);
      response = withHeaderRules(response, url.pathname);
      if (req.method === 'HEAD') response = new Response(null, { status: response.status, headers: response.headers });
    } else {
      response = withHeaderRules(new Response('Method not allowed', { status: 405 }), url.pathname);
    }
    const headers = {};
    response.headers.forEach((v, k) => { headers[k] = v; });
    res.writeHead(response.status, headers);
    if (response.body) {
      for await (const chunk of response.body) res.write(chunk);
    }
    res.end();
  } catch (e) {
    console.error(e);
    res.writeHead(500);
    res.end(String(e));
  }
}).listen(port, '127.0.0.1', () => console.log(`graineo web host stand-in: http://127.0.0.1:${port}/ (stage ${stage}, counter → ${statsPath})`));

function isFile(p) {
  try { return fs.statSync(p).isFile(); } catch (_) { return false; }
}

function etag(file) {
  if (!etags.has(file)) etags.set(file, `"${crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex').slice(0, 32)}"`);
  return etags.get(file);
}

// a run_worker_first or _headers pattern ("/pkg/*" style) against a path
function matches(pattern, p) {
  const re = new RegExp('^' + pattern.replace(/[.+?^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*') + '$');
  return re.test(p);
}

function parseHeaders(text) {
  const rules = [];
  let cur = null;
  for (const line of text.split('\n')) {
    if (!line.trim() || line.trim().startsWith('#')) continue;
    if (!/^\s/.test(line)) { cur = { pattern: line.trim(), set: [], detach: [] }; rules.push(cur); continue; }
    const t = line.trim();
    if (t.startsWith('!')) cur.detach.push(t.slice(1).trim());
    else { const i = t.indexOf(':'); cur.set.push([t.slice(0, i).trim(), t.slice(i + 1).trim()]); }
  }
  return rules;
}

function withHeaderRules(response, p) {
  const headers = new Headers(response.headers);
  for (const r of headerRules) {
    if (!matches(r.pattern, p)) continue;
    for (const d of r.detach) headers.delete(d);
    for (const [k, v] of r.set) {
      if (headers.has(k)) headers.set(k, headers.get(k) + ', ' + v); // Cloudflare joins repeated headers
      else headers.set(k, v);
    }
  }
  return new Response(response.body, { status: response.status, headers });
}
