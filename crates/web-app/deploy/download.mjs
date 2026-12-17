// Direct download links of the desktop app: GET /download/<platform> answers 302 to the file of the latest release on
// GitHub and counts the click anonymously. Pure functions plus one handler, used by worker.js and tested by
// download.test.mjs.
//
// The list of the latest release is the fixed address below (latest.json, published with the packages; fields
// assets["macos-universal" | "windows-x64" | "linux-x86_64" | "linux-aarch64"].url). It is read at most once per
// LIST_TTL_MS per Worker isolate (and cached at the edge for the same time); the redirect itself is decided on every
// request. Every failure (GitHub not reachable, platform missing, invalid list, a target outside the release downloads
// of the repository) answers 302 to the release page instead, so a link never dies.
//
// Counted (Workers Analytics Engine, binding STATS, one data point per redirect): kind, platform, version, country.
// Never kept: IP address, User-Agent, Referer, cookie, identifier. Not counted: HEAD, Do-Not-Track or
// Global-Privacy-Control senders, test runs (header x-graineo-smoke), fallbacks. The redirect itself always works.

export const RELEASES_PAGE = 'https://github.com/graineo/graineo/releases/latest';
export const LATEST_JSON = 'https://github.com/graineo/graineo/releases/latest/download/latest.json';
const DOWNLOAD_PREFIX = '/graineo/graineo/releases/download/';
export const KIND = 'app-download';
export const LIST_TTL_MS = 10 * 60 * 1000;
export const SMOKE_HEADER = 'x-graineo-smoke';

/** URL platform -> key in latest.json. */
export const PLATFORMS = {
  macos: 'macos-universal',
  windows: 'windows-x64',
  'linux-x86_64': 'linux-x86_64',
  'linux-arm64': 'linux-aarch64',
};

/** The platform of a request path (/download/macos), or null. */
export function platformOf(pathname) {
  const m = /^\/download\/([a-z0-9_-]+)\/?$/.exec(pathname);
  return m && Object.hasOwn(PLATFORMS, m[1]) ? m[1] : null;
}

/**
 * The file to hand out for `platform` from the parsed latest.json: { url, version } or null.
 * macos-universal is a .zip made for the updater; what a person wants is the .dmg of the same name, so the name is
 * rewritten (the release ships both under the same base name). The .zip stays the answer if the URL has no .zip.
 * Only https://github.com/graineo/graineo/releases/download/… is ever returned (no open redirect).
 */
export function pick(list, platform) {
  const key = PLATFORMS[platform];
  let url = key && list && typeof list === 'object' ? list.assets?.[key]?.url : null;
  if (typeof url !== 'string') return null;
  if (platform === 'macos') url = url.replace(/\.zip(?=$|\?)/, '.dmg');
  let u;
  try { u = new URL(url); } catch (_) { return null; }
  if (u.protocol !== 'https:' || u.host !== 'github.com' || u.username || u.password || !u.pathname.startsWith(DOWNLOAD_PREFIX)) return null;
  if (u.pathname.includes('..') || u.pathname.includes('//')) return null;
  return { url: u.href, version: versionOf(u.pathname) };
}

/** Version from the release tag in the path (…/download/v1.10.0/…) or from the file name (graineo-1.10.0-…). */
export function versionOf(pathname) {
  const tag = /\/releases\/download\/v?([0-9][0-9A-Za-z._+-]*)\//.exec(pathname);
  if (tag) return clean(tag[1], 32);
  const file = /graineo-v?([0-9]+\.[0-9]+\.[0-9]+[0-9A-Za-z.+-]*?)(?:-|\.(?:dmg|zip|tar|tgz|msi|exe))/.exec(pathname);
  return file ? clean(file[1], 32) : 'unknown';
}

const clean = (v, max) => String(v || '').replace(/[^0-9A-Za-z._+-]/g, '').slice(0, max);

/** The data point of one redirect. Index = kind (sampling key). Blobs: kind, platform, version, country. */
export function downloadPoint({ platform, version, country }) {
  return { indexes: [KIND], blobs: [KIND, clean(platform, 16), clean(version, 32) || 'unknown', clean(country, 2).toUpperCase() || 'XX'], doubles: [1] };
}

/** Whether this request is counted (the redirect happens either way). */
export function countable(request) {
  const h = (n) => request.headers.get(n) || '';
  return request.method === 'GET' && h('DNT') !== '1' && h('Sec-GPC') !== '1' && !h(SMOKE_HEADER);
}

// list cache of this isolate (isolates are short-lived; the edge cache of fetch covers the rest)
let cached = null;
export function resetCache() { cached = null; }

async function readList(fetchImpl, now) {
  if (cached && now < cached.until) return cached.list;
  const res = await fetchImpl(LATEST_JSON, { redirect: 'follow', headers: { Accept: 'application/json' }, cf: { cacheTtl: LIST_TTL_MS / 1000, cacheEverything: true } });
  if (!res.ok) throw new Error('latest.json: ' + res.status);
  const list = JSON.parse(await res.text());
  cached = { list, until: now + LIST_TTL_MS };
  return list;
}

const redirect = (location) => new Response(null, { status: 302, headers: { Location: location, 'Cache-Control': 'no-store', 'Referrer-Policy': 'no-referrer' } });

/**
 * The response for a /download/<platform> request: 302 to the file, 302 to the release page when anything fails.
 * `env.STATS` (optional) receives the data point; writeDataPoint does not wait for anything, so the answer is not slowed.
 * `env.LATEST_FETCH` (optional) replaces fetch (the local stand-in of local-host.mjs, tests); `opts.now` is for tests.
 */
export async function handleDownload(request, env, platform, { now = Date.now() } = {}) {
  let found = null;
  try {
    found = pick(await readList(env.LATEST_FETCH || fetch, now), platform);
  } catch (_) { /* fall back below */ }
  if (!found) return redirect(RELEASES_PAGE);
  if (env.STATS && countable(request)) {
    try {
      env.STATS.writeDataPoint(downloadPoint({ platform, version: found.version, country: request.cf?.country }));
    } catch (_) { /* the counter never breaks a download */ }
  }
  return redirect(found.url);
}
