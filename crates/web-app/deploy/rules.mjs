// Delivery rules of the browser version: which headers every response gets. One source for the Worker (worker.js),
// the generated `_headers` of the static assets (stage.mjs), the local stand-in (local-host.mjs) and the checks
// (smoke.mjs). The local demo server (demo/server.py) follows the same rules.
//
// One host, two parts: the site (site-web-entwurf/) lives under `/`, the web app under `/app/` (APP_BASE). Only the
// app needs cross-origin isolation, so COOP/COEP/CORP and the CSP apply to `/app/*` only.

/** Path prefix of the web app on the host. */
export const APP_BASE = '/app/';

// Names with a content hash (scripts/pack.py) never change: cached for a year. Everything else is revalidated.
// (Not anchored to a folder: it matches /app/pkg/…, /app/v/<label>/pkg/… and nothing of the site.)
export const HASHED = /(\.[0-9a-f]{12}\.(wasm|js)$)|(\/(film|assets)-[0-9a-f]{12}\/)/;

// Packages and data under these names are uploaded precompressed (.br/.gz next to the name); the Worker picks one by
// Accept-Encoding (Workers static assets do not do that themselves).
export const PRECOMPRESSED = /(\.[0-9a-f]{12}\.(wasm|js)$)|(\/(film|assets)-[0-9a-f]{12}\/.+)/;

// Workers static assets: largest single file (https://developers.cloudflare.com/workers/platform/limits/)
export const MAX_ASSET_BYTES = 25 * 1024 * 1024;
// files per Worker version on the free plan (100 000 on the paid plan)
export const MAX_ASSET_FILES = 20000;

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.wasm': 'application/wasm', // required by WebAssembly.compileStreaming
  '.txt': 'text/plain; charset=utf-8',
  '.md': 'text/plain; charset=utf-8',
  '.tsv': 'text/tab-separated-values; charset=utf-8',
  '.csv': 'text/csv; charset=utf-8',
  '.ttf': 'font/ttf',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.css': 'text/css; charset=utf-8',
  '.woff2': 'font/woff2',
  '.ico': 'image/x-icon',
};

/** Content-Type of a path by its extension (the name without .br/.gz). */
export function contentType(path) {
  if (path.endsWith('/')) return TYPES['.html'];
  const m = /\.[A-Za-z0-9]+$/.exec(path.replace(/\.(br|gz)$/, ''));
  return (m && TYPES[m[0].toLowerCase()]) || 'application/octet-stream';
}

export function cacheControl(path) {
  return HASHED.test(path) ? 'public, max-age=31536000, immutable' : 'no-cache';
}

/**
 * Content-Security-Policy of the page. `inlineHashes`: 'sha256-…' sources of the inline scripts of index.html
 * (computed by stage.mjs). connect-src 'self' means the page can send to nobody but its own origin, and the origin
 * accepts nothing (GET/HEAD only): photos cannot leave the computer. No other host is named anywhere (the page views
 * are counted by the Worker, views.mjs, not by a script).
 */
export function csp(inlineHashes = []) {
  const inline = inlineHashes.map((h) => `'${h}'`).join(' ');
  return [
    "default-src 'self'",
    `script-src 'self' 'wasm-unsafe-eval'${inline ? ' ' + inline : ''}`,
    "worker-src 'self' blob:",
    "connect-src 'self'",
    "img-src 'self' blob: data:",
    "style-src 'self' 'unsafe-inline'",
    "font-src 'self' data:",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-ancestors 'none'",
  ].join('; ');
}

// Everywhere (site and app): HTTPS only for a year (also for subdomains), and no access to the sensors the pages never
// use. The Permissions-Policy lists only what is switched off; features the app needs (WebGPU, clipboard, fullscreen)
// are left alone.
export const HSTS = 'max-age=31536000; includeSubDomains';
export const PERMISSIONS_POLICY = 'camera=(), microphone=(), geolocation=(), payment=(), usb=(), interest-cohort=()';

/**
 * Content-Security-Policy of the site (everything outside /app/). The site's pages carry small inline scripts and
 * styles (theme before the first paint, comparison sliders), so script-src and style-src allow 'unsafe-inline'; the
 * rest is closed: only this origin, no plug-ins, no
 * framing, no forms, no other base address.
 */
export function siteCsp() {
  return [
    "default-src 'self'",
    `script-src 'self' 'unsafe-inline'`,
    "connect-src 'self'",
    "img-src 'self' data:",
    "style-src 'self' 'unsafe-inline'",
    "font-src 'self' data:",
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'none'",
    "frame-ancestors 'none'",
  ].join('; ');
}

/** True for the paths of the web app (`/app/…`): the only ones that get the isolation headers and the CSP. */
export function isAppPath(path) {
  return path.startsWith(APP_BASE);
}

/**
 * Headers of a response for `path`. Everywhere: nosniff, no referrer, HSTS and the Permissions-Policy. Under /app/ in
 * addition cross-origin isolation (SharedArrayBuffer, i.e. the wasm threads) and the app's CSP. The site (everything
 * else) gets its own, plainer CSP ([`siteCsp`]) and no isolation: it needs none.
 */
export function commonHeaders(cspValue, path) {
  return {
    'X-Content-Type-Options': 'nosniff',
    'Referrer-Policy': 'no-referrer',
    'Strict-Transport-Security': HSTS,
    'Permissions-Policy': PERMISSIONS_POLICY,
    ...(isAppPath(path)
      ? {
          'Cross-Origin-Opener-Policy': 'same-origin',
          'Cross-Origin-Embedder-Policy': 'require-corp',
          'Cross-Origin-Resource-Policy': 'same-origin',
          ...(cspValue ? { 'Content-Security-Policy': cspValue } : {}),
        }
      : { 'Content-Security-Policy': siteCsp() }),
  };
}

/** Encodings the client accepts, in the order the server prefers them: ['br', 'gzip'] or a part of it. */
export function acceptedEncodings(acceptEncoding) {
  const accepted = new Set();
  for (const part of (acceptEncoding || '').split(',')) {
    const [name, ...params] = part.trim().toLowerCase().split(';');
    const q = params.map((p) => p.trim()).find((p) => p.startsWith('q='));
    if (q && Number(q.slice(2)) === 0) continue;
    if (name === 'br' || name === 'gzip' || name === '*') accepted.add(name);
  }
  return [['br', 'br'], ['gzip', 'gzip']].filter(([n]) => accepted.has(n) || accepted.has('*')).map(([, e]) => e);
}

/** Older versions kept reachable: /app/v/<label>/pkg/<hashed name> is the shared /app/pkg/<hashed name>. */
export function sharedPath(path) {
  const m = /^\/app\/v\/[0-9A-Za-z._+-]+\/(pkg\/.+)$/.exec(path);
  return m && HASHED.test('/' + m[1]) ? APP_BASE + m[1] : path;
}

// ---- download counter (Workers Analytics Engine, binding STATS in wrangler.toml)
// One data point per delivered copy of the interface package (manifest.ui): GET with status 200, i.e. the bytes went
// over the network – a first visit or a visit after the browser dropped its cache. Not counted: 304 (revalidation),
// HEAD, errors, and every other file (engine, films, languages, the site). Nothing about the visitor is recorded: no IP
// address, no User-Agent, no Referer, no identifier or cookie. Analytics Engine adds the time of the data point.
// The counter is not shown anywhere on the site or in the app. Fields, in this order:
export const STATS_FIELDS = ['version', 'country', 'encoding'];

/**
 * The data point for one download: `version` of the page (stage.json / manifest.source.version, or the /app/v/<label>/
 * it was loaded from), `country` (two-letter code Cloudflare derives from the connection, 'XX' when unknown),
 * `encoding` ('br', 'gzip' or 'identity'). Index = version (sampling key of Analytics Engine).
 */
export function statsPoint({ version, country, encoding }) {
  const clean = (v, max) => String(v || '').replace(/[^0-9A-Za-z._+-]/g, '').slice(0, max);
  const v = clean(version, 32) || 'unknown';
  return { indexes: [v], blobs: [v, clean(country, 2).toUpperCase() || 'XX', clean(encoding, 8) || 'identity'], doubles: [1] };
}
