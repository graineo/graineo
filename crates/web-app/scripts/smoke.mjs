// Smoke run of the browser version in a fresh, headless Chrome profile (deleted afterwards; the user's profile is
// never touched): load the page, wait for the interface, optionally mount test photos through OPFS
// (?test=opfs&files=…, server.py with a work folder), take screenshots, print the page log and console.
// PICKER=1: the photos are not mounted by the test route but chosen through the page's real folder dialog path – a stand-in
// for window.showDirectoryPicker (headless Chrome has no dialog) copies FILES into OPFS and returns that directory
// handle; the steps press the app's "choose folder" button themselves.
// Needs puppeteer-core (PUPPETEER_DIR). usage: node smoke.mjs <out dir> [seconds]   env PORT, FILES, PICKER, STEPS (JS file), CHROME_ARGS
import { createRequire } from 'node:module';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const puppeteer = createRequire(path.join(process.env.PUPPETEER_DIR || process.cwd(), 'x.js'))('puppeteer-core');
const out = process.argv[2];
const secs = Number(process.argv[3] || 20);
fs.mkdirSync(out, { recursive: true });
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'graineo-web-chrome-'));
const browser = await puppeteer.launch({
  executablePath: process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  headless: 'new', userDataDir: profile, protocolTimeout: 600000,
  // CHROME_ARGS: more switches, e.g. '--lang=ja' (interface language from the browser)
  args: ['--no-first-run', '--no-default-browser-check', '--disable-extensions', '--enable-unsafe-webgpu', ...(process.env.CHROME_ARGS || '').split(' ').filter(Boolean)],
  defaultViewport: { width: 1512, height: 900, deviceScaleFactor: 1 },
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const lines = [];
const note = (s) => { lines.push(s); console.log(s); };
browser.on('targetcreated', async (t) => {
  if (t.type() !== 'worker') return;
  const w = await t.worker().catch(() => null);
  if (w) w.on('console', (m) => note(`[worker] ${m.text()}`));
});
const page = await browser.newPage();
page.on('console', (m) => note(`[page] ${m.text()}`));
page.on('pageerror', (e) => note('pageerror: ' + e.message));
const extra = process.env.QUERY ? `&${process.env.QUERY}` : ''; // e.g. QUERY='env=X3F_SPP_TIMING=1'
const picker = process.env.PICKER === '1';
const files = (process.env.FILES && !picker ? `?log&test=opfs&files=${process.env.FILES}` : '?log') + extra;
if (picker) {
  // the stand-in of the browser's folder dialog: same API (a FileSystemDirectoryHandle), records each call and whether
  // it came with a user gesture (the real dialog refuses without one)
  await page.evaluateOnNewDocument((list) => {
    window.__pickerCalls = [];
    window.showDirectoryPicker = async (opts) => {
      const activation = !!(navigator.userActivation && navigator.userActivation.isActive);
      window.__pickerCalls.push({ opts, activation });
      // as Chrome's real dialog: refused without a recent user gesture
      if (!activation) throw new DOMException('Must be handling a user gesture to show a file picker.', 'SecurityError');
      const root = await navigator.storage.getDirectory();
      const dir = await root.getDirectoryHandle('graineo-picked', { create: true });
      for (const name of list) {
        let have = null;
        try { have = await (await dir.getFileHandle(name)).getFile(); } catch (_) { /* not yet copied */ }
        const resp = await fetch('/w/' + name);
        const size = Number(resp.headers.get('Content-Length'));
        if (have && have.size === size) { resp.body.cancel(); continue; }
        const w = await (await dir.getFileHandle(name, { create: true })).createWritable();
        await resp.body.pipeTo(w);
      }
      return dir;
    };
  }, (process.env.FILES || '').split(',').filter(Boolean));
}
const t0 = Date.now();
await page.goto(`http://127.0.0.1:${process.env.PORT || 8791}/${files}`);
const steps = process.env.STEPS ? (await import(path.resolve(process.env.STEPS))).default : null;
try {
  if (steps) await steps({ page, sleep, out, note });
  else await sleep(secs * 1000);
} catch (x) { note('steps: ' + x); }
await page.screenshot({ path: `${out}/end.png` });
note('demo: ' + JSON.stringify(await page.evaluate(() => window.__demo && { ready: window.__demo.ready, uiStartMs: window.__demo.uiStartMs, firstPaintMs: window.__demo.firstPaintMs, engineLoad: window.__demo.engineLoad, log: window.__demo.log })));
note(`total ${(Date.now() - t0) / 1000}s`);
await browser.close();
fs.rmSync(profile, { recursive: true, force: true });
