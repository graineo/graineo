// Load time of the browser version over a throttled connection, in a fresh headless Chrome profile (deleted afterwards):
// first visit (empty cache) and second visit (same profile, from the HTTP and code cache). Throttling with the DevTools
// protocol (Network.emulateNetworkConditions, applies to the page's requests: both packages are fetched by the page).
// Prints one JSON line per visit: wall time until the start screen is gone (interface drew its first frame), the
// probe's load (fetch + compile), bytes over the network, decoded sizes.
// Needs puppeteer-core (PUPPETEER_DIR). usage: node load-measure.mjs <port> <Mbit/s, 0 = unthrottled> [rtt ms]
import { createRequire } from 'node:module';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const puppeteer = createRequire(path.join(process.env.PUPPETEER_DIR || process.cwd(), 'x.js'))('puppeteer-core');
const port = Number(process.argv[2] || 8791);
const mbit = Number(process.argv[3] || 0);
const rtt = Number(process.argv[4] || 40);
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'graineo-load-'));
const browser = await puppeteer.launch({
  executablePath: process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  headless: 'new', userDataDir: profile, protocolTimeout: 600000,
  args: ['--no-first-run', '--no-default-browser-check', '--disable-extensions', '--enable-unsafe-webgpu'],
  defaultViewport: { width: 1512, height: 900, deviceScaleFactor: 1 },
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function visit(label) {
  const page = await browser.newPage();
  const cdp = await page.createCDPSession();
  await cdp.send('Network.enable');
  if (mbit > 0) {
    const bps = (mbit * 1e6) / 8;
    await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: rtt, downloadThroughput: bps, uploadThroughput: bps / 5 });
  }
  const enc = new Map(), wire = new Map();
  cdp.on('Network.responseReceived', (e) => enc.set(e.requestId, { url: e.response.url, enc: e.response.headers['content-encoding'] || e.response.headers['Content-Encoding'] || '' }));
  cdp.on('Network.loadingFinished', (e) => wire.set(e.requestId, e.encodedDataLength));
  const t0 = Date.now();
  await page.goto(`http://127.0.0.1:${port}/`);
  let gone = null, midShot = false;
  for (let i = 0; i < 3000; i++) {
    // SHOT=<prefix>: the start screen 3 s after the start (progress bar, first-load note) and the end state
    if (process.env.SHOT && !midShot && Date.now() - t0 > 3000) { midShot = true; await page.screenshot({ path: `${process.env.SHOT}-${label}-loading.png` }); }
    const st = await page.evaluate(() => {
      const p = document.getElementById('probe');
      return { hidden: p.classList.contains('fade'), fatal: !!(window.__demo && window.__demo.fatal), text: p.innerText };
    });
    if (st.fatal) { gone = { fatal: true }; break; }
    if (st.hidden) { gone = { ms: Date.now() - t0 }; break; }
    await sleep(100);
  }
  const r = await page.evaluate(() => ({ load: window.__probeResult && window.__probeResult.load, firstPaintMs: window.__demo && window.__demo.firstPaintMs, uiStartMs: window.__demo && window.__demo.uiStartMs }));
  let bytes = 0;
  const big = [];
  for (const [id, n] of wire) {
    bytes += n;
    const e = enc.get(id);
    if (e && n > 100000) big.push(`${e.url.split('/').pop()} ${(n / 1e6).toFixed(2)} MB ${e.enc || 'identity'}`);
  }
  console.log(JSON.stringify({ visit: label, mbit, rtt, startScreenGoneMs: gone && gone.ms, fatal: gone && gone.fatal, probeLoadMs: r.load && Math.round(r.load.ms), wireMB: +(bytes / 1e6).toFixed(2), firstPaintMs: r.firstPaintMs && Math.round(r.firstPaintMs), uiStartMs: r.uiStartMs && Math.round(r.uiStartMs), big }));
  if (process.env.SHOT) await page.screenshot({ path: `${process.env.SHOT}-${label}.png` });
  await page.close();
}
try {
  await visit('first');
  await visit('second');
} finally {
  await browser.close();
  fs.rmSync(profile, { recursive: true, force: true });
}
