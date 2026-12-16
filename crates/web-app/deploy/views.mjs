// Page-view counter of the browser version: which requests count and what is kept of them. Pure functions (no I/O),
// used by worker.js and tested by views.test.mjs.
//
// Counted: a real page view = GET, status 200, text/html, a browser navigation (Sec-Fetch-Dest: document; a client
// without Fetch Metadata only if it is a Safari asking for text/html). The web app counts as "app opened" (path /app/,
// once per HTML request; what happens inside the app is never counted). Not counted: assets, packages, wasm, scripts,
// images, HEAD, redirects, 404, prefetch, bots and link-preview crawlers, an empty User-Agent, test runs (header
// x-graineo-smoke), visitors who send Do-Not-Track or Global-Privacy-Control.
// Kept (counter key): day (UTC), host, path (known pages only), country, device class, referrer class, language.
// Never kept: IP address, User-Agent, full URL or query, referrer URL, cookies, any identifier, time of day.

export const OTHER_PATH = '(other)';
export const SMOKE_HEADER = 'x-graineo-smoke';

// User-Agents of programs that are not people: bots, crawlers, link previews, scripts, monitors, headless browsers
const BOT = new RegExp([
  '(^|[^a-z])bot', '[a-z]bot[/;]', 'spider', 'crawl', 'slurp', 'facebookexternalhit', 'facebot', 'preview', 'headless', 'phantom',
  'lighthouse', 'pagespeed', 'curl', 'wget', 'python', 'node-fetch', 'undici', 'axios', 'go-http', 'java/', 'okhttp', 'libwww',
  'httpclient', 'monitor', 'uptime', 'pingdom', 'archive', 'embedly', 'slackbot', 'telegram', 'whatsapp', 'discord', 'skype',
  'vkshare', 'validator', 'analyzer', 'scrape', 'rss', 'feedly', 'wordpress', 'check_http', 'http_request',
].join('|'), 'i');

// Referrer classes by host. A small fixed list: only these names are ever kept, never another host. An entry ending in
// a dot (google.) matches that name with any country ending (google.de, www.google.co.uk).
const SEARCH = { 'google.': 'google', 'bing.com': 'bing', 'duckduckgo.com': 'duckduckgo', 'ecosia.org': 'ecosia', 'qwant.com': 'qwant',
  'startpage.com': 'startpage', 'search.brave.com': 'brave', 'yahoo.': 'yahoo', 'yandex.': 'yandex', 'baidu.com': 'baidu', 'kagi.com': 'kagi' };
const SOCIAL = { 'facebook.com': 'facebook', 'fb.com': 'facebook', 'instagram.com': 'instagram', 'reddit.com': 'reddit', 'twitter.com': 'x',
  't.co': 'x', 'x.com': 'x', 'linkedin.com': 'linkedin', 'lnkd.in': 'linkedin', 'youtube.com': 'youtube', 'youtu.be': 'youtube',
  'pinterest.': 'pinterest', 'threads.net': 'threads', 'bsky.app': 'bluesky', 'news.ycombinator.com': 'hackernews',
  'mastodon.social': 'mastodon', 'flickr.com': 'flickr' };

const LANGS = ['de', 'en', 'fr', 'es', 'ja'];

/**
 * The counter key of a request and its response, or null when this is not a page view to count.
 * `req`: { method, url, headers (anything with .get), country } – `country` from the connection (Cloudflare).
 * `res`: { status, headers }. `opts.pages`: the known page paths ('/', '/datenschutz', '/hilfe/erster-start', '/app/').
 * `opts.day`: UTC date (default: today).
 */
export function classify(req, res, { pages = [], day = utcDay() } = {}) {
  const h = (name) => req.headers.get(name) || '';
  if (req.method !== 'GET' || res.status !== 200) return null;
  if (!/^text\/html\b/i.test(res.headers.get('Content-Type') || '')) return null;
  if (h(SMOKE_HEADER)) return null;
  if (h('DNT') === '1' || h('Sec-GPC') === '1') return null;
  const ua = h('User-Agent');
  if (!ua || BOT.test(ua)) return null;
  if (/prefetch|prerender/i.test(h('Sec-Purpose') + ' ' + h('Purpose'))) return null;
  const dest = h('Sec-Fetch-Dest');
  if (dest) {
    if (dest !== 'document' || (h('Sec-Fetch-Mode') && h('Sec-Fetch-Mode') !== 'navigate')) return null;
  } else if (!/Safari\//.test(ua) || /Chrome|Chromium/.test(ua) || !/text\/html/i.test(h('Accept'))) {
    // no Fetch Metadata: only an older Safari asking for a page; any other client without it is a script
    return null;
  }
  let url;
  try { url = new URL(req.url); } catch (_) { return null; }
  const host = url.hostname.toLowerCase();
  if (!/^[a-z0-9.-]{1,64}$/.test(host)) return null;
  return {
    day, host, path: pagePath(url.pathname, pages), country: country(req.country || h('CF-IPCountry')),
    device: device(ua, h('Sec-CH-UA-Mobile')), source: source(h('Referer'), host), lang: language(h('Accept-Language')),
  };
}

/** Normalised page: no query or fragment (pathname only), kept old versions count as /app/, `.html` and a trailing
 *  slash are dropped; a page that is not in the list of known pages is '(other)'. */
export function pagePath(pathname, pages) {
  let p = pathname;
  if (/^\/app\/v\/[0-9A-Za-z._+-]+\/(index\.html)?$/.test(p) || p === '/app') p = '/app/';
  p = p.replace(/\.html$/, '').replace(/\/index$/, '/');
  if (p !== '/' && p !== '/app/') p = p.replace(/\/$/, '');
  return pages.includes(p) ? p : OTHER_PATH;
}

export function country(value) {
  const c = String(value || '').toUpperCase();
  return /^[A-Z]{2}$/.test(c) && c !== 'XX' && c !== 'T1' ? c : '??';
}

export function device(ua, chMobile) {
  if (/iPad|Tablet|PlayBook|Silk|Android(?!.*Mobile)/i.test(ua)) return 'tablet';
  if (chMobile === '?1' || /Mobi|iPhone|iPod|Android/i.test(ua)) return 'mobile';
  return 'desktop';
}

/** direct (no referrer) | same-site | other-site | search[:name] | social[:name]; only the fixed lists name a host. */
export function source(referer, ownHost) {
  if (!referer) return 'direct';
  let host;
  try { host = new URL(referer).hostname.toLowerCase().replace(/^www\./, ''); } catch (_) { return 'direct'; }
  const root = (x) => x.split('.').slice(-2).join('.');
  if (host === ownHost.replace(/^www\./, '') || root(host) === root(ownHost)) return 'same-site';
  for (const [map, kind] of [[SEARCH, 'search'], [SOCIAL, 'social']]) {
    for (const [needle, name] of Object.entries(map)) {
      const hit = needle.endsWith('.') ? host.startsWith(needle) || host.includes('.' + needle) : host === needle || host.endsWith('.' + needle);
      if (hit) return `${kind}:${name}`;
    }
  }
  return 'other-site';
}

export function language(acceptLanguage) {
  const first = String(acceptLanguage || '').split(',')[0].trim().slice(0, 2).toLowerCase();
  return LANGS.includes(first) ? first : 'other';
}

export function utcDay(date = new Date()) {
  return date.toISOString().slice(0, 10);
}

export const UPSERT = 'INSERT INTO views (day, host, path, country, device, source, lang, n) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1) '
  + 'ON CONFLICT (day, host, path, country, device, source, lang) DO UPDATE SET n = n + 1';

/** Failed counts since the Worker started (kept in memory only, shown nowhere). */
export const failures = { count: 0 };

/** Writes one page view into the D1 binding. Never throws: a failed count is dropped. */
export async function record(db, key) {
  try {
    await db.prepare(UPSERT).bind(key.day, key.host, key.path, key.country, key.device, key.source, key.lang).run();
  } catch (_) { failures.count++; }
}
