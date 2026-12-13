// Delivery rules of the browser version: which headers every response gets. One source for the Worker (worker.js),
// the generated `_headers` of the static assets (stage.mjs), the local stand-in (local-host.mjs) and the checks
// (smoke.mjs). The local demo server (demo/server.py) follows the same rules.

// Names with a content hash (scripts/pack.py) never change: cached for a year. Everything else is revalidated.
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
 * accepts nothing (GET/HEAD only): photos cannot leave the computer.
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

/** Headers every response carries (cross-origin isolation for SharedArrayBuffer, i.e. the wasm threads). */
export function commonHeaders(cspValue) {
  return {
    'Cross-Origin-Opener-Policy': 'same-origin',
    'Cross-Origin-Embedder-Policy': 'require-corp',
    'Cross-Origin-Resource-Policy': 'same-origin',
    'X-Content-Type-Options': 'nosniff',
    'Referrer-Policy': 'no-referrer',
    ...(cspValue ? { 'Content-Security-Policy': cspValue } : {}),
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

/** Older versions kept reachable: /v/<label>/pkg/<hashed name> is the shared /pkg/<hashed name>. */
export function sharedPath(path) {
  const m = /^\/v\/[0-9A-Za-z._+-]+\/(pkg\/.+)$/.exec(path);
  return m && HASHED.test('/' + m[1]) ? '/' + m[1] : path;
}

// ---- download counter (Workers Analytics Engine, binding STATS in wrangler.toml)
// One data point per delivered copy of the interface package (manifest.ui): GET with status 200, i.e. the bytes went
// over the network – a first visit or a visit after the browser dropped its cache. Not counted: 304 (revalidation),
// HEAD, errors, and every other file (engine, films, languages). Nothing about the visitor is recorded: no IP
// address, no User-Agent, no Referer, no identifier or cookie. Analytics Engine adds the time of the data point.
// Fields, in this order:
export const STATS_FIELDS = ['version', 'country', 'encoding'];

/**
 * The data point for one download: `version` of the page (stage.json / manifest.source.version, or the /v/<label>/
 * it was loaded from), `country` (two-letter code Cloudflare derives from the connection, 'XX' when unknown),
 * `encoding` ('br', 'gzip' or 'identity'). Index = version (sampling key of Analytics Engine).
 */
export function statsPoint({ version, country, encoding }) {
  const clean = (v, max) => String(v || '').replace(/[^0-9A-Za-z._+-]/g, '').slice(0, max);
  const v = clean(version, 32) || 'unknown';
  return { indexes: [v], blobs: [v, clean(country, 2).toUpperCase() || 'XX', clean(encoding, 8) || 'identity'], doubles: [1] };
}
