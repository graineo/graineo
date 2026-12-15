// Steps for smoke.mjs (STEPS=…/smoke-keep.mjs, FILES=<one photo>): develop + rate + virtual copy, reload the page,
// open the same folder again and check that everything is still there (W1, "kept in the browser").
// Prints `keep: …` lines; `keep: PASS` / `keep: FAIL <why>` at the end.
// usage: PORT=… FILES=DP3M0454.X3F STEPS=crates/web-app/scripts/smoke-keep.mjs node smoke.mjs <out dir>
import fs from 'node:fs';
import path from 'node:path';

async function opfsSidecars(page) {
  return page.evaluate(async () => {
    const out = {};
    const walk = async (dir, rel) => {
      for await (const [name, h] of dir.entries()) {
        if (h.kind === 'directory') await walk(h, rel + name + '/');
        else out[rel + name] = await (await h.getFile()).text();
      }
    };
    try { await walk(await (await (await navigator.storage.getDirectory()).getDirectoryHandle('graineo')).getDirectoryHandle('sidecars'), ''); } catch (_) { /* none */ }
    return out;
  });
}
// places in a 1512×900 window (smoke.mjs): first grid cell, the header's "Entwickeln", "Bibliothek"
// and the folder row's menu (⋯) with its lines "Sicherung herunterladen (ZIP)" and "Sicherung wiederherstellen …"
const CELL = [433, 180], DEVELOP = [708, 20], LIBRARY = [606, 20];
const FOLDER_MENU = [277, 136];
const MENU_DOWNLOAD = (process.env.KEEP_MENU_DOWNLOAD || '375,251').split(',').map(Number);
const MENU_RESTORE = (process.env.KEEP_MENU_RESTORE || '372,274').split(',').map(Number);
const ready = async (page, sleep) => { for (let i = 0; i < 240 && !(await page.evaluate(() => window.__demo && window.__demo.ready)); i++) await sleep(500); };
const log = (page) => page.evaluate(() => (window.__demo && window.__demo.log) || []);

export default async function ({ page, sleep, out, note }) {
  const key = async (k, mods = []) => {
    for (const m of mods) await page.keyboard.down(m);
    await page.keyboard.press(k);
    for (const m of mods.reverse()) await page.keyboard.up(m);
    await sleep(700);
  };
  await ready(page, sleep);
  await sleep(Number(process.env.KEEP_MOUNT_S || 25) * 1000); // folder mounted, grid filled
  await page.screenshot({ path: `${out}/1-grid.png` });
  // select the first photo in the grid and rate it there, then develop it (module "Entwickeln" in the header)
  await page.mouse.click(CELL[0], CELL[1]);
  await sleep(1000);
  await key('3'); // 3 stars
  await key('p'); // pick
  await key('7'); // label yellow
  await page.mouse.click(DEVELOP[0], DEVELOP[1]);
  await sleep(Number(process.env.KEEP_OPEN_S || 30) * 1000);
  await key('u', ['Meta']); // auto tone: a development
  await sleep(8000);
  await key('Escape'); // a first-run hint may hold the keys
  await key('d', ['Meta', 'Shift']); // virtual copy
  await sleep(6000);
  await page.screenshot({ path: `${out}/2-edited.png` });
  const before = await opfsSidecars(page);
  note('keep: stored ' + JSON.stringify(Object.keys(before)));
  const errs = (await log(page)).filter((l) => /storage:|nicht gespeichert|Couldn/.test(l));
  note('keep: storage errors before reload ' + JSON.stringify(errs));
  // reload: the same test route mounts the same OPFS folder again (same handle → same storage key)
  await page.reload();
  await ready(page, sleep);
  await sleep(Number(process.env.KEEP_MOUNT_S || 25) * 1000);
  await page.mouse.click(LIBRARY[0], LIBRARY[1]);
  await sleep(4000);
  await page.mouse.click(CELL[0], CELL[1]);
  await sleep(2000);
  await page.screenshot({ path: `${out}/3-reloaded-grid.png` });
  await page.mouse.click(DEVELOP[0], DEVELOP[1]);
  await sleep(Number(process.env.KEEP_OPEN_S || 30) * 1000);
  await page.screenshot({ path: `${out}/4-reloaded-open.png` });
  const after = await opfsSidecars(page);
  const xmp = Object.values(after).join('\n');
  const checks = {
    rating: /xmp:Rating[=>"]+3/.test(xmp),
    develop: /DevelopSettings/.test(xmp),
    label: /xmp:Label/.test(xmp),
  };
  // virtual copies need the library: in "Ordner ansehen" (the browser's only way) the app refuses them, on the
  // desktop too; only reported here
  note('keep: virtual copy kept ' + /VirtualCopies/.test(xmp));
  note('keep: after reload ' + JSON.stringify(checks));

  // backup: download the ZIP from the folder's menu, lose the browser's copies, restore the ZIP
  const backup = {};
  if (process.env.KEEP_BACKUP !== '0') {
    await page.mouse.click(LIBRARY[0], LIBRARY[1]);
    await sleep(3000);
    await page.mouse.click(FOLDER_MENU[0], FOLDER_MENU[1]);
    await sleep(1500);
    await page.screenshot({ path: `${out}/5-folder-menu.png` });
    const dl = await page.target().createCDPSession();
    await dl.send('Browser.setDownloadBehavior', { behavior: 'allow', downloadPath: out }).catch(() => dl.send('Page.setDownloadBehavior', { behavior: 'allow', downloadPath: out }));
    await page.mouse.click(MENU_DOWNLOAD[0], MENU_DOWNLOAD[1]);
    await sleep(4000);
    const zipName = fs.readdirSync(out).find((n) => n.endsWith('-xmp.zip'));
    backup.downloaded = !!zipName;
    // what a browser clearing its site data does to the copies
    await page.evaluate(async () => { const d = await (await navigator.storage.getDirectory()).getDirectoryHandle('graineo'); await d.removeEntry('sidecars', { recursive: true }); });
    backup.cleared = Object.keys(await opfsSidecars(page)).length === 0;
    if (zipName) {
      await page.mouse.click(FOLDER_MENU[0], FOLDER_MENU[1]);
      await sleep(1500);
      const [chooser] = await Promise.all([page.waitForFileChooser({ timeout: 10000 }), page.mouse.click(MENU_RESTORE[0], MENU_RESTORE[1])]);
      await chooser.accept([path.join(out, zipName)]);
      await sleep(Number(process.env.KEEP_MOUNT_S || 25) * 1000);
      await page.screenshot({ path: `${out}/6-restored.png` });
      const restored = Object.values(await opfsSidecars(page)).join('\n');
      backup.restored = /xmp:Rating[=>"]+3/.test(restored) && /DevelopSettings/.test(restored);
      backup.reported = (await log(page)).some((l) => /restored \d+ sidecars/.test(l));
    }
    note('keep: backup ' + JSON.stringify(backup));
  }
  const bad = [...Object.entries(checks), ...Object.entries(backup)].filter(([, v]) => !v).map(([k]) => k);
  note(bad.length || errs.length ? `keep: FAIL ${bad.join(',')} ${errs.join(' | ')}` : 'keep: PASS');
}
