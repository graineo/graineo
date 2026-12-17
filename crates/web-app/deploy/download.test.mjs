// Tests of the download links (download.mjs). Run: node --test crates/web-app/deploy/*.test.mjs
import assert from 'node:assert/strict';
import test from 'node:test';
import { downloadPoint, handleDownload, LIST_TTL_MS, pick, platformOf, RELEASES_PAGE, resetCache, versionOf } from './download.mjs';

const REL = 'https://github.com/graineo/graineo/releases/download/v1.10.0/';
const LIST = {
  version: '1.10.0', date: '2026-12-17',
  assets: {
    'macos-universal': { url: REL + 'graineo-1.10.0-macos-universal.zip', sha256: 'a', size: 1 },
    'windows-x64': { url: REL + 'graineo-1.10.0-windows-x64.zip', sha256: 'b', size: 2 },
    'linux-x86_64': { url: REL + 'graineo-1.10.0-linux-x86_64.tar.gz', sha256: 'c', size: 3 },
    'linux-aarch64': { url: REL + 'graineo-1.10.0-linux-aarch64.tar.gz', sha256: 'd', size: 4 },
  },
};
const jsonFetch = (list = LIST, calls = { n: 0 }) => async () => { calls.n++; return new Response(JSON.stringify(list), { status: 200 }); };
const req = (headers = {}, { method = 'GET', country = 'DE' } = {}) => {
  const r = new Request('https://graineo.app/download/macos', { method, headers });
  Object.defineProperty(r, 'cf', { value: { country, city: 'Somewhere', asn: 1 } });
  return r;
};
const stats = () => ({ points: [], writeDataPoint(p) { this.points.push(p); } });

test('platforms: the four known names, nothing else', () => {
  assert.equal(platformOf('/download/macos'), 'macos');
  assert.equal(platformOf('/download/linux-arm64/'), 'linux-arm64');
  for (const p of ['/download/', '/download/beos', '/download/macos/x', '/download/__proto__', '/download/constructor', '/download/MACOS']) assert.equal(platformOf(p), null, p);
});

test('pick: macOS gets the dmg of the same name, the others the listed file', () => {
  assert.deepEqual(pick(LIST, 'macos'), { url: REL + 'graineo-1.10.0-macos-universal.dmg', version: '1.10.0' });
  assert.equal(pick(LIST, 'windows').url, REL + 'graineo-1.10.0-windows-x64.zip');
  assert.equal(pick(LIST, 'linux-x86_64').url, REL + 'graineo-1.10.0-linux-x86_64.tar.gz');
  assert.equal(pick(LIST, 'linux-arm64').url, REL + 'graineo-1.10.0-linux-aarch64.tar.gz');
  // no .zip in the name: the URL stays as it is
  const odd = { assets: { 'macos-universal': { url: REL + 'graineo-1.10.0-macos.pkg' } } };
  assert.equal(pick(odd, 'macos').url, REL + 'graineo-1.10.0-macos.pkg');
});

test('pick: no open redirect, no garbage', () => {
  const at = (url) => ({ assets: { 'windows-x64': { url } } });
  for (const bad of [
    'https://evil.example/graineo/graineo/releases/download/v1/x.zip', 'http://github.com/graineo/graineo/releases/download/v1/x.zip',
    'https://github.com/other/repo/releases/download/v1/x.zip', 'https://github.com/graineo/graineo/archive/x.zip',
    'https://user:pw' + '@' + 'github.com/graineo/graineo/releases/download/v1/x.zip', 'https://github.com.evil.example/graineo/graineo/releases/download/v1/x.zip',
    'https://github.com/graineo/graineo/releases/download/../../x', 'javascript:alert(1)', '//evil.example/x', '', 5, null,
  ]) assert.equal(pick(at(bad), 'windows'), null, String(bad));
  for (const list of [null, undefined, 'x', [], {}, { assets: null }, { assets: {} }]) assert.equal(pick(list, 'windows'), null);
});

test('version: from the tag, else from the file name', () => {
  assert.equal(versionOf('/graineo/graineo/releases/download/v1.10.0/graineo-1.10.0-windows-x64.zip'), '1.10.0');
  assert.equal(versionOf('/graineo/graineo/releases/download/1.10.1-test.2/x'), '1.10.1-test.2');
  assert.equal(versionOf('/graineo/graineo/releases/download/latest/graineo-1.9.3-linux-x86_64.tar.gz'), '1.9.3');
  assert.equal(versionOf('/graineo/graineo/releases/download/latest/other.bin'), 'unknown');
});

test('a download: 302 to the file, headers, one anonymous data point', async () => {
  resetCache();
  const STATS = stats();
  const res = await handleDownload(req({ 'User-Agent': 'Mozilla/5.0', Referer: 'https://example.org/x', Cookie: 'a=b' }), { STATS, LATEST_FETCH: jsonFetch() }, 'macos');
  assert.equal(res.status, 302);
  assert.equal(res.headers.get('Location'), REL + 'graineo-1.10.0-macos-universal.dmg');
  assert.equal(res.headers.get('Cache-Control'), 'no-store');
  assert.equal(res.headers.get('Referrer-Policy'), 'no-referrer');
  assert.deepEqual(STATS.points, [{ indexes: ['app-download'], blobs: ['app-download', 'macos', '1.10.0', 'DE'], doubles: [1] }]);
  assert.ok(!/Mozilla|example\.org|Somewhere|a=b/.test(JSON.stringify(STATS.points)));
});

test('Do-Not-Track, Global-Privacy-Control, test runs and HEAD are not counted, the redirect still works', async () => {
  for (const [headers, method] of [[{ DNT: '1' }], [{ 'Sec-GPC': '1' }], [{ 'x-graineo-smoke': '1' }], [{}, 'HEAD']]) {
    resetCache();
    const STATS = stats();
    const res = await handleDownload(req(headers, { method }), { STATS, LATEST_FETCH: jsonFetch() }, 'windows');
    assert.equal(res.status, 302);
    assert.match(res.headers.get('Location'), /windows-x64\.zip$/);
    assert.equal(STATS.points.length, 0, JSON.stringify(headers) + method);
  }
  resetCache();
  const STATS = stats();
  await handleDownload(req({ DNT: '0' }), { STATS, LATEST_FETCH: jsonFetch() }, 'windows');
  assert.equal(STATS.points.length, 1);
});

test('fallback to the release page: fetch fails, bad status, invalid JSON, platform missing; nothing is counted', async () => {
  const noArm = { assets: { 'windows-x64': LIST.assets['windows-x64'] } };
  const cases = [
    ['linux-arm64', jsonFetch(noArm)],
    ['windows', async () => { throw new Error('offline'); }],
    ['windows', async () => new Response('Not Found', { status: 404 })],
    ['windows', async () => new Response('<html>', { status: 200 })],
  ];
  for (const [platform, LATEST_FETCH] of cases) {
    resetCache();
    const STATS = stats();
    const res = await handleDownload(req(), { STATS, LATEST_FETCH }, platform);
    assert.equal(res.status, 302);
    assert.equal(res.headers.get('Location'), RELEASES_PAGE);
    assert.equal(res.headers.get('Cache-Control'), 'no-store');
    assert.equal(STATS.points.length, 0);
  }
});

test('a failing counter never breaks the download; no counter binding is fine', async () => {
  resetCache();
  const res = await handleDownload(req(), { STATS: { writeDataPoint() { throw new Error('boom'); } }, LATEST_FETCH: jsonFetch() }, 'windows');
  assert.match(res.headers.get('Location'), /windows-x64\.zip$/);
  resetCache();
  assert.equal((await handleDownload(req(), { LATEST_FETCH: jsonFetch() }, 'windows')).status, 302);
});

test('the list is read once per ten minutes', async () => {
  resetCache();
  const calls = { n: 0 };
  const env = { LATEST_FETCH: jsonFetch(LIST, calls) };
  const t0 = 1_000_000;
  await handleDownload(req(), env, 'windows', { now: t0 });
  await handleDownload(req(), env, 'macos', { now: t0 + LIST_TTL_MS - 1 });
  assert.equal(calls.n, 1);
  await handleDownload(req(), env, 'macos', { now: t0 + LIST_TTL_MS + 1 });
  assert.equal(calls.n, 2);
});

test('data point: cleaned fields, unknown country', () => {
  assert.deepEqual(downloadPoint({ platform: 'macos', version: '1.10.0', country: undefined }).blobs, ['app-download', 'macos', '1.10.0', 'XX']);
  assert.deepEqual(downloadPoint({ platform: 'x y', version: '1 2/3', country: 'de' }).blobs, ['app-download', 'xy', '123', 'DE']);
});
