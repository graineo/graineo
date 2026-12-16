// Tests of the page-view counter logic (views.mjs). Run: node --test crates/web-app/deploy/views.test.mjs
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import test from 'node:test';
import { classify, country, device, language, pagePath, record, source, failures, UPSERT } from './views.mjs';

const PAGES = ['/', '/datenschutz', '/hilfe', '/hilfe/erster-start', '/en', '/en/datenschutz', '/en/hilfe/erster-start', '/es', '/fr/datenschutz', '/ja/hilfe/erster-start', '/app/'];
const CHROME = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
const IPHONE = 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1';
const NAV = { 'User-Agent': CHROME, 'Sec-Fetch-Dest': 'document', 'Sec-Fetch-Mode': 'navigate', 'Accept-Language': 'de-DE,de;q=0.9', Accept: 'text/html' };

const req = (url, headers = {}, { method = 'GET', country: c = 'DE' } = {}) => ({ method, url, headers: new Headers(headers), country: c });
const res = (status = 200, type = 'text/html; charset=utf-8') => ({ status, headers: new Headers(type ? { 'Content-Type': type } : {}) });
const key = (r, s = res(), o = {}) => classify(r, s, { pages: PAGES, day: '2026-12-16', ...o });

test('a browser navigation to a page is counted with the whole key', () => {
  assert.deepEqual(key(req('https://graineo.app/datenschutz?utm=x#frag', { ...NAV, Referer: 'https://www.google.de/' })), {
    day: '2026-12-16', host: 'graineo.app', path: '/datenschutz', country: 'DE', device: 'desktop', source: 'search:google', lang: 'de',
  });
});

test('the web app counts as app opened, also from a kept old version', () => {
  assert.equal(key(req('https://graineo.app/app/', NAV)).path, '/app/');
  assert.equal(key(req('https://graineo.app/app/v/1.9.3/', NAV)).path, '/app/');
  assert.equal(key(req('https://preview.graineo.app/app/', NAV)).host, 'preview.graineo.app');
});

test('not counted: assets, scripts, wasm, images, API-like requests (type is not html)', () => {
  for (const type of ['text/javascript', 'application/wasm', 'image/png', 'text/css', 'application/json', 'font/woff2', null]) {
    assert.equal(key(req('https://graineo.app/seite.js', NAV), res(200, type)), null, String(type));
  }
});

test('not counted: HEAD, redirects, 404, 304, errors, other methods', () => {
  assert.equal(key(req('https://graineo.app/', NAV, { method: 'HEAD' })), null);
  for (const s of [301, 307, 308, 304, 404, 405, 406, 500]) assert.equal(key(req('https://graineo.app/', NAV), res(s)), null, String(s));
  assert.equal(key(req('https://graineo.app/', NAV, { method: 'POST' })), null);
});

test('not counted: bots, crawlers, link previews, scripts, monitors, empty User-Agent', () => {
  for (const ua of [
    'Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)', 'Mozilla/5.0 (compatible; bingbot/2.0)',
    'Mozilla/5.0 (compatible; AhrefsBot/7.0)', 'facebookexternalhit/1.1', 'Twitterbot/1.0', 'Slackbot-LinkExpanding 1.0', 'WhatsApp/2.23',
    'curl/8.4.0', 'Wget/1.21', 'python-requests/2.31', 'node-fetch/1.0', 'Go-http-client/2.0', 'UptimeRobot/2.0', 'Pingdom.com_bot',
    CHROME + ' HeadlessChrome/131', 'Mozilla/5.0 Chrome-Lighthouse', 'Mozilla/5.0 (compatible; YandexBot/3.0)', 'Baiduspider/2.0', 'Yahoo! Slurp',
    'Mozilla/5.0 (X11; Linux) SomeLinkPreview', '',
  ]) {
    assert.equal(key(req('https://graineo.app/', { ...NAV, 'User-Agent': ua })), null, ua);
  }
  // a phone brand with "bot" inside its name is a person
  assert.ok(key(req('https://graineo.app/', { ...NAV, 'User-Agent': 'Mozilla/5.0 (Linux; Android 13; CUBOT KingKong) AppleWebKit/537.36 Chrome/120 Mobile Safari/537.36' })));
});

test('not counted: Do-Not-Track, Global-Privacy-Control, test runs, prefetch', () => {
  assert.equal(key(req('https://graineo.app/', { ...NAV, DNT: '1' })), null);
  assert.equal(key(req('https://graineo.app/', { ...NAV, 'Sec-GPC': '1' })), null);
  assert.ok(key(req('https://graineo.app/', { ...NAV, DNT: '0' })));
  assert.equal(key(req('https://graineo.app/', { ...NAV, 'x-graineo-smoke': '1' })), null);
  assert.equal(key(req('https://graineo.app/', { ...NAV, 'Sec-Purpose': 'prefetch' })), null);
});

test('Fetch Metadata: only document navigations; without it only an older Safari asking for html', () => {
  const { 'Sec-Fetch-Dest': _d, 'Sec-Fetch-Mode': _m, ...bare } = NAV;
  assert.equal(key(req('https://graineo.app/', { ...NAV, 'Sec-Fetch-Dest': 'iframe' })), null);
  assert.equal(key(req('https://graineo.app/', { ...NAV, 'Sec-Fetch-Dest': 'empty' })), null);
  assert.equal(key(req('https://graineo.app/', { ...NAV, 'Sec-Fetch-Mode': 'cors' })), null);
  assert.equal(key(req('https://graineo.app/', bare)), null, 'Chrome UA without Fetch Metadata is a script');
  const safari = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/15.6 Safari/605.1.15';
  assert.ok(key(req('https://graineo.app/', { ...bare, 'User-Agent': safari })));
  assert.equal(key(req('https://graineo.app/', { ...bare, 'User-Agent': safari, Accept: 'image/png' })), null);
});

test('paths: query and fragment gone, .html and slash dropped, unknown pages are (other)', () => {
  assert.equal(pagePath('/', PAGES), '/');
  assert.equal(pagePath('/index.html', PAGES), '/');
  assert.equal(pagePath('/datenschutz.html', PAGES), '/datenschutz');
  assert.equal(pagePath('/hilfe/', PAGES), '/hilfe');
  assert.equal(pagePath('/hilfe/erster-start', PAGES), '/hilfe/erster-start');
  assert.equal(pagePath('/app', PAGES), '/app/');
  assert.equal(pagePath('/app/v/1.9.3/', PAGES), '/app/');
  // other languages: their pages are pages of their own (path prefix), the start page is /en
  assert.equal(pagePath('/en/', PAGES), '/en');
  assert.equal(pagePath('/en/index.html', PAGES), '/en');
  assert.equal(pagePath('/en/datenschutz.html', PAGES), '/en/datenschutz');
  assert.equal(pagePath('/en/hilfe/erster-start', PAGES), '/en/hilfe/erster-start');
  assert.equal(pagePath('/en/unbekannt', PAGES), '(other)');
  assert.equal(pagePath('/es/', PAGES), '/es');
  assert.equal(pagePath('/fr/datenschutz.html', PAGES), '/fr/datenschutz');
  assert.equal(pagePath('/ja/hilfe/erster-start', PAGES), '/ja/hilfe/erster-start');
  assert.equal(pagePath('/ja/unbekannt', PAGES), '(other)');
  for (const p of ['/hilfe/gibt-es-nicht', '/max.mustermann', '/wp-login.php', '/hilfe/erster-start/x', '/a/b/c']) assert.equal(pagePath(p, PAGES), '(other)', p);
  assert.equal(key(req('https://graineo.app/mein-name-12345', NAV)).path, '(other)');
});

test('referrer classes', () => {
  const s = (r) => source(r, 'graineo.app');
  assert.equal(s(''), 'direct');
  assert.equal(s('not a url'), 'direct');
  assert.equal(s('https://graineo.app/hilfe'), 'same-site');
  assert.equal(s('https://preview.graineo.app/'), 'same-site');
  assert.equal(s('https://www.google.de/search?q=raw+editor'), 'search:google');
  assert.equal(s('https://www.google.co.uk/'), 'search:google');
  assert.equal(s('https://duckduckgo.com/'), 'search:duckduckgo');
  assert.equal(s('https://www.bing.com/'), 'search:bing');
  assert.equal(s('https://old.reddit.com/r/photography/comments/abc'), 'social:reddit');
  assert.equal(s('https://t.co/xyz'), 'social:x');
  assert.equal(s('https://news.ycombinator.com/item?id=1'), 'social:hackernews');
  assert.equal(s('https://someones-blog.example/post'), 'other-site', 'an unknown host is never kept');
  assert.equal(s('https://notgoogle.example/'), 'other-site');
  assert.equal(s('https://evilgoogle.com/'), 'other-site');
});

test('countries, devices, languages', () => {
  assert.equal(country('de'), 'DE');
  for (const c of ['', undefined, 'XX', 'T1', 'DEU', '1', 'D']) assert.equal(country(c), '??', String(c));
  assert.equal(device(CHROME, '?0'), 'desktop');
  assert.equal(device(CHROME, '?1'), 'mobile');
  assert.equal(device(IPHONE, ''), 'mobile');
  assert.equal(device('Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X) AppleWebKit/605.1.15 Version/17.0 Mobile/15E148 Safari/604.1', ''), 'tablet');
  assert.equal(device('Mozilla/5.0 (Linux; Android 13; SM-X700) AppleWebKit/537.36 Chrome/120 Safari/537.36', '?0'), 'tablet');
  assert.equal(device('Mozilla/5.0 (Linux; Android 13; Pixel 7) AppleWebKit/537.36 Chrome/120 Mobile Safari/537.36', '?1'), 'mobile');
  assert.equal(language('de-DE,de;q=0.9,en;q=0.8'), 'de');
  assert.equal(language('EN-us'), 'en');
  assert.equal(language('ja'), 'ja');
  for (const l of ['', 'pt-BR', 'zh-CN', '*', undefined]) assert.equal(language(l), 'other', String(l));
});

test('the key holds nothing but the counter fields', () => {
  const k = key(req('https://graineo.app/?token=geheim', { ...NAV, Referer: 'https://blog.example/mein/pfad?x=1', 'CF-Connecting-IP': '203.0.113.7', Cookie: 'a=b' }));
  assert.deepEqual(Object.keys(k).sort(), ['country', 'day', 'device', 'host', 'lang', 'path', 'source']);
  const text = JSON.stringify(k);
  for (const secret of ['geheim', 'blog.example', '203.0.113.7', 'Mozilla', 'a=b']) assert.ok(!text.includes(secret), secret);
});

test('D1 upsert: one row per key, n counts up; a failing database never throws', async () => {
  const db = new DatabaseSync(':memory:');
  db.exec(fs.readFileSync(new URL('./migrations/0001_views.sql', import.meta.url), 'utf8'));
  const d1 = { prepare: (sql) => { const st = db.prepare(sql); return { bind: (...p) => ({ run: async () => st.run(...p) }) }; } };
  const k = key(req('https://graineo.app/', NAV));
  await record(d1, k); await record(d1, k); await record(d1, { ...k, country: 'FR' });
  assert.deepEqual(db.prepare('SELECT country, n FROM views ORDER BY country').all().map((r) => ({ ...r })), [{ country: 'DE', n: 2 }, { country: 'FR', n: 1 }]);
  const before = failures.count;
  await record({ prepare: () => { throw new Error('D1 down'); } }, k);
  await record({ prepare: () => ({ bind: () => ({ run: async () => { throw new Error('D1 down'); } }) }) }, k);
  assert.equal(failures.count, before + 2);
  assert.match(UPSERT, /ON CONFLICT/);
});
