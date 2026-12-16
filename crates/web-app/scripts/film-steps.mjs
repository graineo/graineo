// Steps for smoke.mjs (STEPS=…/film-steps.mjs): Film & Look in the browser with the film data fetched on demand.
// Needs a delivery package (build.sh … pack: manifest.json with `film`) and a test folder with one photo (FILES=…, the
// first photo is opened). Checks and screenshots:
//   1. the Look panel lists the films (catalogue from the computing core)
//   2. choosing a film look fetches its data (io-worker `filmFetch` start/done) and changes the photo
//   3. choosing another look changes the photo again
//   4. QUERY=filmfail=luts (test route of the page): the spectral tables cannot be fetched; the interface says so and
//      offers "Erneut versuchen"; pressing it fetches them, choosing the look again applies it
// Coordinates are those of the default window (1512×900, panels as after a fresh start); exits non-zero on a failed check.
export default async ({ page, sleep, out, note }) => {
  const wait = async (fn, ms, what, arg) => {
    const t = Date.now();
    while (Date.now() - t < ms) { if (await page.evaluate(fn, arg)) return Date.now() - t; await sleep(200); }
    throw new Error('timeout ' + what);
  };
  let failed = 0;
  const check = (ok, what) => { note(`${ok ? 'ok  ' : 'FAIL'} ${what}`); if (!ok) failed++; };
  const photo = { x: 339, y: 119, width: 188, height: 125 }; // thumbnail of the first photo in the grid
  const grab = async () => Buffer.from(await page.screenshot({ clip: photo }));
  // mean colour saturation (max − min of r, g, b, 0…255) of a screenshot, decoded by the page itself
  const saturation = async (png) => page.evaluate(async (b64) => {
    const img = new Image();
    img.src = 'data:image/png;base64,' + b64;
    await img.decode();
    const c = new OffscreenCanvas(img.width, img.height);
    const g = c.getContext('2d');
    g.drawImage(img, 0, 0);
    const d = g.getImageData(0, 0, img.width, img.height).data;
    let sum = 0, lum = 0;
    for (let i = 0; i < d.length; i += 4) { sum += Math.max(d[i], d[i + 1], d[i + 2]) - Math.min(d[i], d[i + 1], d[i + 2]); lum += d[i + 1]; }
    // an empty or dark placeholder while the thumbnail is redrawn does not count as black and white
    return lum / (d.length / 4) < 30 ? 255 : sum / (d.length / 4);
  }, png.toString('base64'));
  // waits until the thumbnail's saturation passes the test (the first film looks of the list are black and white)
  const until = async (ok, secs) => { for (let i = 0; i < secs; i++) { const v = await saturation(await grab()); if (ok(v)) return v; await sleep(1000); } return null; };
  const shot = async (name) => page.screenshot({ path: `${out}/${name}.png`, clip: name.startsWith('photo') ? photo : undefined });
  const offline = /filmfail=/.test(process.env.QUERY || '');
  // the interface logs the catalogue to the console (`ui: film catalogue: N entries after … ms`)
  let catalogue = null;
  page.on('console', (m) => { const x = /film catalogue: (\d+) entries/.exec(m.text()); if (x) catalogue = Number(x[1]); });

  await wait(() => window.__demo && window.__demo.ready, 120000, 'ready');
  await wait(() => window.__demo.log.some((l) => l.includes(' folder ')), 120000, 'folder');
  await sleep(3000);
  // Library: first photo selected, Look panel of the right rail; its grid thumbnail shows the chosen look
  await page.mouse.click(432, 180);
  await sleep(3000);
  await page.mouse.click(1482, 187);
  await sleep(3000);
  await shot('1-look');
  for (let i = 0; i < 60 && catalogue === null; i++) await sleep(500);
  check(catalogue > 0, `film catalogue arrived in the interface (${catalogue} films and papers)`);

  const before = await grab();
  // the film looks below the camera group
  await page.mouse.move(1300, 600);
  await page.mouse.wheel({ deltaY: 500 });
  await sleep(1500);
  await shot('2-filmlooks');
  const t1 = Date.now();
  await page.mouse.click(1368, 345);
  await sleep(1500);
  await shot('3-loading');
  if (offline) {
    await wait(() => window.__demo.film.some((f) => f.state === 'failed'), 60000, 'film fetch failed');
    await sleep(1500);
    await shot('4-failed');
    // the note with its button sits above the look groups (darkroom::film_data_missing_hint); scroll up to it
    await page.mouse.move(1300, 600);
    await page.mouse.wheel({ deltaY: -2000 });
    await sleep(1000);
    await shot('5-failed-top');
    const retry = process.env.FILM_RETRY_AT && process.env.FILM_RETRY_AT.split(',').map(Number);
    if (!retry) { note('film: set FILM_RETRY_AT=x,y (the button in 5-failed-top.png) to press "Erneut versuchen"'); return; }
    await page.mouse.click(retry[0], retry[1]);
    await wait(() => window.__demo.film.some((f) => f.state === 'done' && f.file.startsWith('luts/')), 60000, 'retry fetched the tables');
    check(true, 'after "Erneut versuchen" the film data were fetched');
    await sleep(1000);
    await shot('6-after-retry');
    // choosing a film look now applies it
    const satBefore = await saturation(await grab());
    await page.mouse.move(1300, 600);
    await page.mouse.wheel({ deltaY: 500 });
    await sleep(1500);
    await shot('7-filmlooks-again');
    // another look than the one chosen while the data were missing (that one's result without film is kept)
    const at = (process.env.FILM_LOOK_AT || '1232,485').split(',').map(Number);
    await page.mouse.click(at[0], at[1]);
    const v = await until((x) => x < satBefore * 0.25, 180);
    check(v !== null, `after the retry the film look applies (saturation ${satBefore.toFixed(1)} → ${v && v.toFixed(1)})`);
    await shot('8-applied');
    if (failed) process.exitCode = 1;
    return;
  }
  await wait(() => window.__demo.film.some((f) => f.state === 'done' && f.file.startsWith('profiles/')), 120000, 'film profile fetched');
  const got = await page.evaluate(() => window.__demo.film.filter((f) => f.state === 'done'));
  check(true, `film data fetched on demand: ${got.length} files, ${(got.reduce((a, f) => a + f.size, 0) / 1e6).toFixed(1)} MB raw`);
  // the photo changes once the film render arrives
  const sat0 = await saturation(before);
  const sat1 = await until((v) => v < sat0 * 0.25, 180);
  check(sat1 !== null, `photo turned black and white after choosing a film look (saturation ${sat0.toFixed(1)} → ${sat1 && sat1.toFixed(1)}, ${((Date.now() - t1) / 1000).toFixed(1)} s)`);
  await sleep(3000);
  await shot('photo-look1');
  const look1 = await grab();
  const t2 = Date.now();
  await page.mouse.click(1232, 770);
  // the thumbnail may show the photo without film while the new look is computed: wait for a different black and white
  let again = null;
  for (let i = 0; i < 180 && again === null; i++) {
    await sleep(1000);
    const now = await grab();
    const v = await saturation(now);
    if (!now.equals(look1) && v < sat0 * 0.25) again = v;
  }
  check(again !== null, `another look applied: a different black and white rendering (${((Date.now() - t2) / 1000).toFixed(1)} s)`);
  await sleep(3000);
  await shot('photo-look2');
  await shot('5-end');
  note(`film checks: ${failed ? failed + ' failed' : 'all passed'}`);
  if (failed) process.exitCode = 1;
};
