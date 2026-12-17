// Helper of stats.sh: the read-only queries over the page-view counter (D1 table `views`), the text tables for their
// result, and sample data for the local test database.
//
//   node stats.mjs sql [--days N] [--host H]   the SELECT statements, separated by ";" (one wrangler call runs them all)
//   node stats.mjs format < wrangler-json      prints the tables from the --json output of `wrangler d1 execute`
//   node stats.mjs sample [--days N]           INSERT statements with made-up page views (local test database only)
//   node stats.mjs downloads-sql [--days N] [--dataset D]   the SQL of the Analytics Engine API for the app downloads
//                                              (download.mjs: blob1 app-download, blob2 platform, blob3 version, blob4 country)
//   node stats.mjs downloads-format < api-json prints the tables from the answer of that API ({"data": [...]} per query)
import fs from 'node:fs';

export const TITLES = ['Views per day', 'Pages (top 20)', 'Countries (top 20)', 'Devices', 'Origin', 'Languages', 'App opened per day'];

/** The seven SELECT statements. `days` and `host` are validated: nothing else gets into the SQL text. */
export function queries({ days = 30, host = '' } = {}) {
  if (!Number.isInteger(days) || days < 1 || days > 3650) throw new Error('--days: a whole number from 1 to 3650');
  if (host && !/^[a-z0-9.-]{1,64}$/.test(host)) throw new Error('--host: a host name like graineo.app');
  const where = `WHERE day >= date('now', '-${days - 1} days')${host ? ` AND host = '${host}'` : ''}`;
  const top = (col, limit = '') => `SELECT ${col} AS ${col}, SUM(n) AS views FROM views ${where} GROUP BY ${col} ORDER BY views DESC, ${col}${limit}`;
  return [
    `SELECT day, SUM(n) AS views, SUM(CASE WHEN path = '/app/' THEN n ELSE 0 END) AS app_opened, SUM(CASE WHEN path <> '/app/' THEN n ELSE 0 END) AS pages FROM views ${where} GROUP BY day ORDER BY day DESC`,
    top('path', ' LIMIT 20'),
    top('country', ' LIMIT 20'),
    top('device'),
    top('source'),
    top('lang'),
    `SELECT day, SUM(n) AS app_opened FROM views ${where} AND path = '/app/' GROUP BY day ORDER BY day DESC`,
  ];
}

export const DOWNLOAD_TITLES = ['App downloads by platform and version', 'App downloads by country (top 20)', 'App downloads per day'];

/** The Analytics Engine SQL statements (one per call of the API) for the downloads of the desktop app. */
export function downloadQueries({ days = 30, dataset = 'graineo_web' } = {}) {
  if (!Number.isInteger(days) || days < 1 || days > 3650) throw new Error('--days: a whole number from 1 to 3650');
  if (!/^[a-z0-9_]{1,64}$/.test(dataset)) throw new Error('--dataset: a dataset name like graineo_web');
  const where = `WHERE blob1 = 'app-download' AND timestamp > NOW() - INTERVAL '${days}' DAY`;
  const sum = 'SUM(_sample_interval) AS downloads';
  return [
    `SELECT blob2 AS platform, blob3 AS version, ${sum} FROM ${dataset} ${where} GROUP BY platform, version ORDER BY downloads DESC, platform, version`,
    `SELECT blob4 AS country, ${sum} FROM ${dataset} ${where} GROUP BY country ORDER BY downloads DESC, country LIMIT 20`,
    `SELECT toDate(timestamp) AS day, ${sum} FROM ${dataset} ${where} GROUP BY day ORDER BY day DESC`,
  ];
}

/** The tables for the answers of the SQL API, one object ({data: [...]}) per statement. */
export function downloadFormat(answers) {
  return answers.map((a, i) => `${DOWNLOAD_TITLES[i] || 'Result ' + (i + 1)}\n${table((a.data || []).map((r) => ({ ...r, downloads: Number(r.downloads) })))}`).join('\n');
}

/** One result set as a text table (right-aligned numbers, a total row for the counters). */
export function table(rows, total = true) {
  if (!rows.length) return '  (no data)\n';
  const cols = Object.keys(rows[0]);
  const numeric = cols.filter((c) => rows.every((r) => typeof r[c] === 'number'));
  const data = rows.map((r) => cols.map((c) => String(r[c])));
  if (total && numeric.length) data.push(cols.map((c) => (numeric.includes(c) ? String(rows.reduce((a, r) => a + r[c], 0)) : c === cols[0] ? 'total' : '')));
  const width = cols.map((c, i) => Math.max(c.length, ...data.map((r) => r[i].length)));
  const line = (cells) => '  ' + cells.map((v, i) => (numeric.includes(cols[i]) ? v.padStart(width[i]) : v.padEnd(width[i]))).join('  ').trimEnd();
  const out = [line(cols), line(width.map((w) => '-'.repeat(w))), ...data.map(line)];
  if (total && numeric.length) out.splice(out.length - 1, 0, line(width.map((w) => '-'.repeat(w))));
  return out.join('\n') + '\n';
}

/** The tables for the `--json` output of `wrangler d1 execute` (one entry per statement). */
export function format(json) {
  const sets = Array.isArray(json) ? json : [json];
  return sets.map((s, i) => `${TITLES[i] || 'Result ' + (i + 1)}\n${table(s.results || [])}`).join('\n');
}

/** Made-up page views for the local test database (a fixed pseudo-random sequence, so the output is reproducible). */
export function sample({ days = 14 } = {}) {
  let seed = 7;
  const rnd = () => { seed = (seed * 1664525 + 1013904223) % 4294967296; return seed / 4294967296; };
  const pick = (list) => list[Math.floor(rnd() ** 1.6 * list.length)];
  const pages = ['/', '/', '/app/', '/app/', '/funktionen', '/hilfe', '/hilfe/erster-start', '/datenschutz', '/film', '/browser', '/sigma', '(other)'];
  const countries = ['DE', 'DE', 'US', 'AT', 'CH', 'FR', 'GB', 'JP', 'NL', '??'];
  const devices = ['desktop', 'desktop', 'mobile', 'tablet'];
  const sources = ['direct', 'direct', 'search:google', 'same-site', 'social:reddit', 'other-site', 'search:duckduckgo', 'social:x'];
  const langs = ['de', 'de', 'en', 'en', 'fr', 'es', 'ja', 'other'];
  const rows = new Map();
  for (let d = 0; d < days; d++) {
    const day = new Date(Date.now() - d * 864e5).toISOString().slice(0, 10);
    for (let i = 0; i < 60 + Math.floor(rnd() * 80); i++) {
      const host = rnd() < 0.85 ? 'graineo.app' : 'preview.graineo.app';
      const k = [day, host, pick(pages), pick(countries), pick(devices), pick(sources), pick(langs)];
      rows.set(k.join('\u0000'), (rows.get(k.join('\u0000')) || 0) + 1);
    }
  }
  return [...rows].map(([k, n]) => {
    const f = k.split('\u0000').map((v) => `'${v}'`);
    return `INSERT INTO views (day, host, path, country, device, source, lang, n) VALUES (${f.join(', ')}, ${n}) ON CONFLICT (day, host, path, country, device, source, lang) DO UPDATE SET n = n + ${n};`;
  }).join('\n');
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const [cmd, ...rest] = process.argv.slice(2);
  const opt = (name) => { const i = rest.indexOf(name); return i >= 0 ? rest[i + 1] : undefined; };
  try {
    if (cmd === 'sql') console.log(queries({ days: opt('--days') ? Number(opt('--days')) : 30, host: opt('--host') || '' }).join(';\n'));
    else if (cmd === 'format') process.stdout.write(format(JSON.parse(fs.readFileSync(0, 'utf8'))));
    else if (cmd === 'downloads-sql') console.log(JSON.stringify(downloadQueries({ days: opt('--days') ? Number(opt('--days')) : 30, dataset: opt('--dataset') || 'graineo_web' })));
    else if (cmd === 'downloads-format') process.stdout.write(downloadFormat(JSON.parse(fs.readFileSync(0, 'utf8'))));
    else if (cmd === 'sample') console.log(sample({ days: opt('--days') ? Number(opt('--days')) : 14 }));
    else { console.error('usage: node stats.mjs sql|format|sample|downloads-sql|downloads-format'); process.exit(2); }
  } catch (e) { console.error('stats: ' + e.message); process.exit(2); }
}
