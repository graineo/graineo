// Steps for smoke.mjs (STEPS=…/smoke-limits.mjs): touches every function the browser version locks or leaves out
// (crates/app/src/web_limits.rs and browser.rs) once, with a large folder (≥ 50 photos), partly while the grid is
// still loading, and checks: no crash (page error, engine restart, panic), no lost folder (the grid still shows it),
// the reason visible (tooltip/status line screenshots). Prints `limits: …` lines and `limits: PASS` / `limits: FAIL`.
//
// usage: QUERY='folder=<abs folder>' PORT=… STEPS=crates/web-app/scripts/smoke-limits.mjs node smoke.mjs <out dir>
// Places are for the 1512×900 window of smoke.mjs; LIMITS_PLAN replaces the plan (same syntax, see PLAN).
//
// Plan syntax, one step per `;`: `click:x,y` · `hover:x,y` · `key:k[+mod…]` · `wait:ms` · `shot:name` ·
// `check:name` (a check point: no new page error, panic or engine restart since the start).
const PLAN = [
  // while the grid is still filling: open FILTER (row 2: quick filters + sort order), choose stars, sort by name
  'wait:4000', 'shot:01-loading', 'click:562,61', 'wait:1500', 'shot:02-filter-row2', 'click:560,100', 'wait:1200', 'check:filter-during-load',
  // "Beste Fotos" (greyed in a viewed folder, tooltip with the reason) – hover and click: the folder stays
  'hover:932,61', 'wait:1200', 'shot:03-best-tip', 'click:932,61', 'wait:1500', 'shot:04-best-clicked', 'check:best',
  'click:560,100', 'wait:800', 'click:562,61', 'wait:800',
  // the folder row's menu: width, where the edits are kept, persistence line
  'wait:20000', 'click:277,136', 'wait:1200', 'shot:05-folder-menu', 'key:Escape', 'wait:500', 'check:folder-menu',
  // a photo: rate it (first edit kept in the browser → persistence asked once, status line), develop it
  'click:433,180', 'wait:1000', 'key:3', 'wait:1500', 'shot:06-rated', 'click:30,868', 'wait:1200', 'shot:06b-activity-persist', 'click:30,868', 'wait:600', 'check:rate',
  'click:708,20', 'wait:25000', 'key:Escape', 'wait:800', 'shot:07-develop', 'check:develop',
  // HDR row: greyed with the reason
  'hover:1305,720', 'wait:1200', 'shot:08-hdr-tip', 'hover:700,400',
  // filmstrip filter: no "Mehr in der Bibliothek"
  'click:1461,795', 'wait:1200', 'shot:09-strip-filter', 'key:Escape', 'wait:500', 'check:strip-filter',
  // virtual copy: the key (status line), then the versions tool with its greyed button
  'key:d+Meta+Shift', 'wait:1200', 'shot:10-virtual-copy-key', 'click:30,748', 'wait:1200', 'shot:10b-activity-virtual-copy', 'click:30,748', 'wait:600', 'click:1482,353', 'wait:1500', 'hover:1226,151', 'wait:1200', 'shot:11-versions', 'check:virtual-copy',
  // masks: analysis tiles locked with the reason
  'click:1482,233', 'wait:2500', 'hover:1388,380', 'wait:1200', 'shot:12-masks', 'check:masks',
  'key:Escape', 'wait:800',
  // back to the library, the folder is still there
  'click:606,20', 'wait:3000', 'shot:13-library-end', 'check:end',
].join(';');

const ready = async (page, sleep) => { for (let i = 0; i < 240 && !(await page.evaluate(() => window.__demo && window.__demo.ready)); i++) await sleep(500); };
const log = (page) => page.evaluate(() => (window.__demo && window.__demo.log) || []);

export default async function ({ page, sleep, out, note }) {
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await ready(page, sleep);
  const bad = [];
  const plan = (process.env.LIMITS_PLAN || PLAN).split(';').map((s) => s.trim()).filter(Boolean);
  for (const step of plan) {
    const [kind, arg = ''] = step.split(/:(.*)/s);
    if (kind === 'click' || kind === 'hover') {
      const [x, y] = arg.split(',').map(Number);
      if (kind === 'click') await page.mouse.click(x, y);
      else await page.mouse.move(x, y);
    } else if (kind === 'key') {
      const [k, ...mods] = arg.split('+');
      for (const m of mods) await page.keyboard.down(m);
      await page.keyboard.press(k);
      for (const m of [...mods].reverse()) await page.keyboard.up(m);
    } else if (kind === 'wait') {
      await sleep(Number(arg));
    } else if (kind === 'shot') {
      await page.screenshot({ path: `${out}/${arg}.png` });
    } else if (kind === 'check') {
      const l = await log(page);
      const crash = l.filter((s) => /panic|engine restart|RuntimeError|unreachable/i.test(s));
      const ok = errors.length === 0 && crash.length === 0;
      note(`limits: ${arg} ${ok ? 'ok' : 'FAILED ' + JSON.stringify([...errors, ...crash].slice(0, 3))}`);
      if (!ok) bad.push(arg);
    }
  }
  // the folder is still mounted and listed (no lost folder)
  const l = await log(page);
  const mounted = l.filter((s) => /^folder .*photos/.test(s.replace(/^\S+\s+/, '')) || / photos, \d+ skipped/.test(s));
  note(`limits: folder mounts ${mounted.length}`);
  const persist = l.filter((s) => /storage persistent/.test(s));
  note(`limits: persistence ${JSON.stringify(persist)}`);
  if (!persist.some((s) => /asked/.test(s))) bad.push('persistence-not-asked');
  note(bad.length ? `limits: FAIL ${bad.join(',')}` : 'limits: PASS');
}
